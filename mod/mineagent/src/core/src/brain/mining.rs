use super::*;
use crate::interact::exposed_hit;
use crate::path::moves::Region;
use crate::snapshot::Crosshair;
use std::collections::HashSet;

// Standalone searches can skip inaccessible blocks. Missions supply their own
// navigator settings and a single observed block that must never be replaced.
#[derive(Default)]
pub(super) struct Search {
    pub(super) settings: NavSettings,
    pub(super) rejected: HashSet<BlockPos>,
    missed_pick: Option<(BlockPos, u8)>,
}

impl Search {
    pub(super) fn new(allow_break: bool) -> Self {
        Self {
            settings: NavSettings {
                allow_break,
                allow_place: false,
                allow_parkour: false,
                ..Default::default()
            },
            rejected: HashSet::new(),
            missed_pick: None,
        }
    }
}

fn stances(world: &dyn BlockView, t: BlockPos, allow_break: bool) -> Vec<Goal> {
    let mut open = Vec::new();
    let mut dig = Vec::new();
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
        for y in -3..=2 {
            let p = t.offset(x, y, z);
            if !world.block(p.down()).is_some_and(|b| b.standable()) {
                continue;
            }
            let (Some(feet), Some(head)) = (world.block(p), world.block(p.up())) else {
                continue;
            };
            if feet.passable() && head.passable() {
                let eye = p.bottom_center().add(Vec3::new(0., 1.62, 0.));
                if exposed_hit(world, eye, t).is_some() {
                    open.push(Goal::Block(p));
                }
            } else if allow_break
                && y == 0
                && (x == 0 || z == 0)
                && [feet, head]
                    .iter()
                    .all(|b| b.passable() || (b.breakable() && !b.dangerous))
            {
                // A covered block can be exposed by clearing the two cells
                // beside it. The path planner checks the actual break costs.
                dig.push(Goal::Block(p));
            }
        }
    }
    if open.is_empty() { dig } else { open }
}

pub(super) fn aim(s: &Snapshot, world: &dyn BlockView, t: BlockPos, hit: Vec3) -> Controls {
    let mut c = Controls {
        active: true,
        ..Controls::idle()
    };
    if let Some(i) = world.block(t).and_then(|b| inventory::best_tool_for(s, &b))
        && i != s.selected as usize
    {
        (c.select, c.inventory) = inventory::hold(s, i, inventory::staging_slot(s));
        return c;
    }
    let (yaw, pitch) = crate::geom::look_angles(s.eye(), hit);
    c.yaw = Some(yaw);
    c.pitch = Some(pitch);
    c.attack_hold = matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos == t);
    c
}

impl Brain {
    pub(super) fn reject_mine_target(&mut self, t: BlockPos, reason: &str) -> Controls {
        self.nav.stop();
        self.trace(
            "mine_target_unreachable",
            Json::obj().with("pos", t.arr()).with("reason", reason),
        );
        if let Some(NavTask::Mine { target, mined, .. }) = &mut self.nav_task {
            if self.mission.is_none() && self.mining.rejected.len() < 32 {
                self.mining.rejected.insert(t);
                *target = None;
            } else {
                let count = *mined;
                self.nav_task = None;
                self.event(
                    "mine_failed",
                    Json::obj()
                        .with("pos", t.arr())
                        .with("reason", reason)
                        .with("mined", count),
                );
            }
        }
        Controls::idle()
    }

    pub(super) fn mine_block(&mut self, s: &Snapshot, world: &dyn BlockView, t: BlockPos) -> Controls {
        let support = s.feet().down();
        if s.on_ground
            && support != t
            && world.block(support).is_some_and(|b| b.standable())
            && let Some(hit) = exposed_hit(world, s.eye(), t)
        {
            self.nav.stop();
            let controls = aim(s, world, t, hit);
            if controls.attack_hold || controls.pitch.is_none() {
                self.mining.missed_pick = None;
            } else {
                // The client uses actual selection shapes. A shape, entity or
                // stale block may still disagree with the grid ray. Do not
                // spend the entire mission deadline staring at a blocked face.
                let misses = match self.mining.missed_pick {
                    Some((p, n)) if p == t => n + 1,
                    _ => 1,
                };
                if misses >= 20 {
                    self.mining.missed_pick = None;
                    return self.reject_mine_target(t, "crosshair did not acquire mining target");
                }
                self.mining.missed_pick = Some((t, misses));
            }
            return controls;
        }
        self.mining.missed_pick = None;
        // If the route descends twice into the same column, clear the
        // lower cell from the ledge before it becomes our support.
        if self.nav.active()
            && self.nav.settings.allow_break
            && s.on_ground
            && let Some(step) = self.nav.moves.get(self.nav.index)
            && let Some(next) = self.nav.moves.get(self.nav.index + 1)
            && next.kind == crate::path::MoveKind::Downward
            && next.to == step.to.down()
            && s.feet().y - next.to.y <= self.nav.settings.max_fall
            && world.block(next.to.down()).is_some_and(|b| b.standable())
            && next.to != support
            && next.to != t
            && next.breaks.contains(&next.to)
            && world.block(step.to).is_some_and(|b| b.passable())
            && world
                .block(next.to)
                .is_some_and(|b| !b.passable() && b.breakable() && !b.dangerous)
            && let Some(hit) = exposed_hit(world, s.eye(), next.to)
        {
            return aim(s, world, next.to, hit);
        }
        if let NavState::Failed(reason) = self.nav.state.clone() {
            return self.reject_mine_target(t, &reason);
        }
        // Replace GetTo before its first tick, including mission starts.
        // GetTo accepts standing directly on top of the target.
        if !self.nav.active() || matches!(self.nav.goal, Some(Goal::GetTo(_))) {
            let mut settings = self.nav.settings.clone();
            let mut goals = match self.nav.goal.take() {
                Some(Goal::Any(previous)) => previous,
                _ => stances(world, t, settings.allow_break),
            };
            goals.retain(|g| !g.is_in_goal(s.feet()));
            if goals.is_empty() {
                return self.reject_mine_target(t, "no safe mining stance");
            }
            for p in [t, support] {
                let region = Region::new(p, p);
                if !settings.no_break.contains(&region) {
                    settings.no_break.push(region);
                }
            }
            self.nav.start(Goal::Any(goals), settings);
        }
        let c = self.nav.tick(s, world);
        if c.attack_hold
            && self
                .nav
                .moves
                .get(self.nav.index)
                .is_some_and(|m| m.breaks.contains(&support))
        {
            return self.reject_mine_target(t, "route would break support");
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn start(sim: &Sim, id: &str, allow_break: bool) -> Brain {
        let mut b = Brain::new("test", "epoch".into());
        b.call(
            "baritone.mine",
            &Json::obj().with("blocks", vec![id]).with("allowBreak", allow_break),
            &sim.snapshot(),
            &sim.world,
        );
        b
    }

    fn run(b: &mut Brain, sim: &mut Sim, t: BlockPos) {
        for _ in 0..240 {
            let s = sim.snapshot();
            let support = s.feet().down();
            let before = sim.world.state(support);
            let c = b.navigate(&s, &sim.world);
            if c.attack_hold {
                assert_ne!(support, t);
                assert!(matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos == t));
            }
            sim.apply(&c);
            assert_eq!(sim.world.state(support), before);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert!(sim.world.block(t).unwrap().is_air(), "{:?} {}", sim.pos, b.nav.status());
        assert_eq!(sim.broken, 1);
        assert!(b.events.events.iter().any(|e| e.kind == "mine_completed"));
    }

    #[test]
    fn stuck_crosshair_times_out_without_swinging_at_the_wrong_block() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.42));
        let t = BlockPos::new(0, 64, 1);
        sim.world.set(t, "oak_log");
        sim.world.set(t.up(), "dirt");
        let mut b = start(&sim, "oak_log", false);
        let mut s = sim.snapshot();
        s.crosshair = Some(Crosshair::Block {
            pos: t.up(),
            face: [0, 0, -1],
        });
        for _ in 0..20 {
            s.tick += 1;
            let controls = b.navigate(&s, &sim.world);
            assert!(!controls.attack_hold && !controls.attack_click);
        }
        assert!(b.mining.rejected.contains(&t));
    }

    #[test]
    fn steps_off_surface_stone_before_attacking() {
        let mut w = GridWorld::flat();
        w.ground = 86;
        let t = BlockPos::new(811, 85, 796);
        let mut sim = Sim::new(w, Vec3::new(811.3, 86., 796.5));
        sim.give(2, "minecraft:stone_pickaxe", 1);
        let mut b = start(&sim, "stone", false);
        run(&mut b, &mut sim, t);
    }

    #[test]
    fn steps_down_and_aims_at_exposed_log_side_under_cover() {
        let mut w = GridWorld::flat();
        w.ground = 74;
        let t = BlockPos::new(98, 74, -191);
        w.set(t, "oak_log");
        w.set(t.up(), "dirt");
        let mut sim = Sim::new(w, Vec3::new(98.57, 76., -190.66));
        sim.give(0, "minecraft:stone_axe", 1);
        let mut b = start(&sim, "oak_log", false);
        run(&mut b, &mut sim, t);
        assert_eq!(sim.world.state(t.up()), "dirt");
    }

    #[test]
    fn skips_sealed_target_without_reselecting_it() {
        let mut w = GridWorld::flat();
        let buried = BlockPos::new(0, 62, 0);
        let other = BlockPos::new(3, 64, 0);
        w.set(buried, "oak_log");
        w.set(other, "oak_log");
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        let mut b = start(&sim, "oak_log", false);
        run(&mut b, &mut sim, other);
        assert!(b.mining.rejected.contains(&buried));
    }

    #[test]
    fn pinned_mission_does_not_substitute_a_different_log() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 62, 0);
        w.set(t, "oak_log");
        w.set(BlockPos::new(2, 64, 0), "oak_log");
        let sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        let mut b = Brain::new("test", "epoch".into());
        let s = sim.snapshot();
        b.mission_start(
            &Json::obj()
                .with("goal", "route")
                .with("waypoints", vec![Json::obj().with("pos", t.arr())]),
            &s,
            &sim.world,
        );
        assert!(b.mission.is_some());
        b.nav.start(
            Goal::GetTo(t),
            NavSettings {
                allow_break: false,
                ..Default::default()
            },
        );
        b.nav_task = Some(NavTask::Mine {
            blocks: vec!["minecraft:oak_log".into()],
            quantity: 1,
            mined: 0,
            target: Some(t),
            mined_at: vec![],
            collecting: None,
        });
        assert!(!b.navigate(&s, &sim.world).attack_hold);
        assert!(b.nav_task.is_none());
        assert!(b.events.events.iter().any(|e| e.kind == "mine_failed"));
    }

    #[test]
    fn permitted_dig_exposes_a_buried_target_from_the_side() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 62, 0);
        w.set(t, "oak_log");
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        sim.give(0, "minecraft:stone_pickaxe", 1);
        sim.give(1, "minecraft:stone_axe", 1);
        let mut b = start(&sim, "oak_log", true);
        for _ in 0..350 {
            let s = sim.snapshot();
            let support = s.feet().down();
            let before = sim.world.state(support);
            let c = b.navigate(&s, &sim.world);
            sim.apply(&c);
            assert_eq!(sim.world.state(support), before);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert!(
            sim.world.block(t).unwrap().is_air(),
            "{:?} {} {:?}",
            sim.pos,
            b.nav.status(),
            b.mining.rejected
        );
    }
}
