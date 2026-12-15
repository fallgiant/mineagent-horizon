//! A single reversible doorway through the wall of a sealed arrival pocket.
//! Never delegate an edit to a pathfinder that could change the target.
use super::{BlockPos, BlockView, Endgame, Fluid, Json, Snapshot, Step, dry, nether_leg};
use crate::snapshot::{Controls, Crosshair};

const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

#[derive(Default)]
pub(super) struct Clearance {
    probe: Option<(u64, BlockPos)>,
    active: Option<Cut>,
    spent: bool,
    opened: Option<Cut>,
}

#[derive(Clone, Copy)]
struct Cut {
    from: BlockPos,
    gate: BlockPos,
    wall: BlockPos,
    exit: BlockPos,
    health: f32,
    until: u64,
    // Never recut replacements or a cell originally observed as air.
    remaining: [bool; 2],
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| matches!(b.id.as_str(), "air" | "cave_air") && b.fluid == Fluid::None)
}

fn stable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.standable() && b.full() && !b.falls && b.fluid == Fluid::None)
}

fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    stable(w, p)
        && DIRS.into_iter().chain([(0, 0)]).all(|(dx, dz)| {
            (-1..=2).all(|dy| {
                w.block(p.offset(dx, dy, dz)).is_some_and(|b| {
                    !b.dangerous
                        && !b.unsafe_floor
                        && !b.falls
                        && b.fluid == Fluid::None
                        && b.id != "void_air"
                })
            })
        })
}

// A small dry chamber can include both portal cells. If an existing path
// leads out of this pocket, leave it to ordinary navigation, even if that
// path was skipped by the radial exploration samples.
fn sealed(w: &dyn BlockView, from: BlockPos) -> bool {
    let mut seen = vec![from];
    let mut i = 0;
    while i < seen.len() {
        let p = seen[i];
        i += 1;
        for (x, z) in DIRS {
            for dy in [0, 1, -1] {
                let q = p.offset(x, dy, z);
                if seen.contains(&q)
                    || !(dry(w, q)
                        || (stable(w, q) && w.block(q).is_some_and(|b| b.id == "nether_portal")))
                {
                    continue;
                }
                if dy != 0 || q.dist_sqr(from) > 4 {
                    return false;
                }
                seen.push(q);
            }
        }
    }
    true
}

impl Cut {
    fn valid(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.from == s.feet()
            && s.tick <= self.until
            && s.health >= self.health
            && self.gate.y == self.from.y
            && self.gate.dist_sqr(self.from) <= 1
            && [self.gate, self.gate.up()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.id == "nether_portal"))
            && w.block(self.gate.down())
                .is_some_and(|b| b.id == "obsidian")
            && (dry(w, self.from)
                || ([self.from, self.from.up()]
                    .into_iter()
                    .all(|p| w.block(p).is_some_and(|b| b.id == "nether_portal"))
                    && w.block(self.from.down())
                        .is_some_and(|b| b.id == "obsidian")))
            && (self.wall.dist_sqr(self.from) == 1 || {
                let middle =
                    self.wall
                        .offset(self.wall.x - self.exit.x, 0, self.wall.z - self.exit.z);
                dry(w, middle) && safe(w, middle)
            })
            && [self.gate, self.from, self.wall, self.exit]
                .into_iter()
                .all(|p| safe(w, p))
            && dry(w, self.exit)
            && {
                let next =
                    self.exit
                        .offset(self.exit.x - self.wall.x, 0, self.exit.z - self.wall.z);
                dry(w, next) && safe(w, next)
            }
            && [self.wall.up(), self.wall]
                .into_iter()
                .enumerate()
                .all(|(i, p)| {
                    clear(w, p)
                        || (self.remaining[i]
                            && w.block(p)
                                .is_some_and(|b| b.id == "netherrack" && b.breakable()))
                })
    }
}

impl Clearance {
    pub(super) fn probe(&mut self, s: &Snapshot) {
        if !self.spent {
            self.probe = Some((s.tick, s.feet()));
        }
    }
    pub(super) fn exit(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let cut = self.opened.take()?;
        if !cut.valid(s, w) {
            return None;
        }
        nether_leg(s, w, cut.exit, false)
    }
}

impl Endgame {
    pub(crate) fn clearance_tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Controls> {
        let state = &mut self.clearance;
        let probe = state.probe.take();
        let previous = state.active.take();
        if previous.is_none() && probe.is_none() {
            return None;
        }
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || (stage.get("allowBreak").is_some() && stage.b("allowBreak") != Some(true))
            || stage.b("explore") == Some(false)
            || !s.in_world
            || !s.integrated
            || s.creative
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || !matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
            || !s.on_ground
            || s.vel.horizontal_length() > 0.06
            || s.health < 16.
            || s.food < 12
            || s.hurt_time > 0
            || s.on_fire
            || s.in_lava
            || s.in_water
            || s.using_item
            || s.vehicle.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| {
                e.is_player
                    || (e.alive
                        && (e.targeting_me
                            || (e.hostile && e.pos.distance_sqr(s.pos) < 24. * 24.)
                            || e.pos.distance_sqr(s.pos) < 4. * 4. && e.short_kind() != "item"))
            })
        {
            return None;
        }
        let slot = s.inventory.iter().take(9).position(|v| {
            v.as_ref().is_some_and(|i| {
                i.count == 1
                    && i.short().ends_with("_pickaxe")
                    && i.durability_left().is_some_and(|n| n > 5)
            })
        })?;
        let gate = self.return_portal?;
        let mut cut = if let Some(c) = previous {
            if gate != c.gate || !c.valid(s, w) {
                return None;
            }
            c
        } else {
            let (tick, from) = probe?;
            if state.spent || s.tick.abs_diff(tick) > 3 || from != s.feet() || !sealed(w, from) {
                return None;
            }
            let c = DIRS.into_iter().find_map(|(x, z)| {
                let near = from.offset(x, 0, z);
                let wall = if dry(w, near) {
                    near.offset(x, 0, z)
                } else {
                    near
                };
                let exit = wall.offset(x, 0, z);
                let remaining = [wall.up(), wall].map(|p| !clear(w, p));
                let cut = Cut {
                    from,
                    gate,
                    wall,
                    exit,
                    health: s.health,
                    until: s.tick + 60,
                    remaining,
                };
                (remaining.contains(&true)
                    && cut.valid(s, w)
                    && dry(w, exit.offset(x, 0, z))
                    && safe(w, exit.offset(x, 0, z)))
                .then_some(cut)
            })?;
            state.spent = true;
            c
        };
        let mut input = Controls {
            active: true,
            ..Controls::idle()
        };
        let mut target = None;
        for (i, p) in [cut.wall.up(), cut.wall].into_iter().enumerate() {
            if clear(w, p) {
                cut.remaining[i] = false;
            } else if target.is_none() {
                target = Some(p);
            }
        }
        let Some(p) = target else {
            state.opened = Some(cut);
            return Some(input);
        };
        if !sealed(w, cut.from) {
            return None;
        }
        let hit = crate::interact::exposed_hit(w, s.eye(), p)?;
        let (yaw, pitch) = crate::geom::look_angles(s.eye(), hit);
        input.yaw = Some(yaw);
        input.pitch = Some(pitch);
        if slot != s.selected as usize {
            input.select = Some(slot as u8);
        } else {
            input.attack_hold = matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==p);
        }
        state.active = Some(cut);
        Some(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim::GridWorld, snapshot::Item};
    fn pocket() -> (Endgame, Snapshot, GridWorld, Json, BlockPos) {
        let mut w = GridWorld::flat();
        let gate = BlockPos::new(0, 64, 0);
        w.set(gate.down(), "obsidian");
        for dy in 0..3 {
            w.set(gate.offset(0, dy, 0), "nether_portal");
            for (x, z) in DIRS {
                w.set(gate.offset(x, dy, z), "netherrack");
            }
        }
        let wall = gate.offset(1, 0, 0);
        let s = Snapshot {
            integrated: true,
            in_world: true,
            on_ground: true,
            health: 20.,
            food: 20,
            pos: gate.bottom_center(),
            dimension: "minecraft:the_nether".into(),
            inventory: vec![Some(Item::new("iron_pickaxe", 1))],
            crosshair: Some(Crosshair::Block {
                pos: wall.up(),
                face: [-1, 0, 0],
            }),
            ..Default::default()
        };
        let mut e = Endgame::default();
        e.return_portal = Some(gate);
        e.clearance.probe(&s);
        (
            e,
            s,
            w,
            Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("allowBreak", true),
            wall,
        )
    }

    #[test]
    fn cuts_only_observed_wall_then_uses_an_edit_free_exit() {
        let (mut e, mut s, mut w, a, p) = pocket();
        assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        w.set(p.up(), "air");
        assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        s.crosshair = Some(Crosshair::Block {
            pos: p,
            face: [-1, 0, 0],
        });
        assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        w.set(p, "air");
        assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        let (tool, args) = e.clearance.exit(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.i("x"), Some(2));
    }
    #[test]
    fn rejects_unsafe_changes_and_never_retargets() {
        for (delta, id) in [
            ((0, 1, 0), "obsidian"),
            ((0, 2, 0), "gravel"),
            ((0, 0, 1), "lava"),
            ((1, -1, 0), "air"),
            ((-1, 0, 0), "air"),
        ] {
            let (mut e, s, mut w, a, p) = pocket();
            assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            w.set(p.offset(delta.0, delta.1, delta.2), id);
            assert!(e.clearance_tick(&s, &w, &a).is_none());
            e.clearance.probe(&s);
            assert!(e.clearance_tick(&s, &w, &a).is_none());
        }
    }
    #[test]
    fn requires_sealed_fresh_solo_arrival_and_continuing_consent() {
        for case in 0..9 {
            let (mut e, mut s, mut w, mut a, p) = pocket();
            match case {
                0 => a.set("allowBreak", false),
                1 => a.set("freshWorld", false),
                2 => a.set("goal", "dragon"),
                3 => s.integrated = false,
                4 => s.players.push(("visitor".into(), String::new())),
                5 => {
                    w.set(p, "air");
                    w.set(p.up(), "air");
                }
                6 => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    s.health -= 1.;
                }
                7 => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    s.tick += 61;
                }
                _ => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    a.set("allowBreak", false);
                }
            }
            assert!(e.clearance_tick(&s, &w, &a).is_none(), "{case}");
        }
    }
}
