//! A long obsidian dig must leave a dry drop cell we can enter and leave.
//! The same proof is used by the survey and by the live pinned miner.
use crate::{
    blocks::{BlockView, Fluid},
    geom::{BlockPos, Vec3},
    interact,
    path::{self, Goal, PathContext},
    snapshot::Snapshot,
};

fn support(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
}

fn open(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.passable() && !b.climbable && b.fluid == Fluid::None)
}

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

pub(crate) fn safe(w: &dyn BlockView, t: BlockPos) -> bool {
    support(w, t.down())
        && open(w, t.up())
        && SIDES.into_iter().all(|(x, z)| {
            w.block(t.offset(x, 0, z))
                .is_some_and(|b| !b.dangerous && !b.unsafe_floor && b.fluid == Fluid::None)
        })
}

pub(crate) fn stance(w: &dyn BlockView, t: BlockPos, p: BlockPos) -> bool {
    (p.x - t.x).abs() + (p.z - t.z).abs() == 1
        && (p.y == t.y || p.y == t.y + 1 && open(w, t.up().up()))
        && support(w, p.down())
        && open(w, p)
        && open(w, p.up())
        && SIDES.into_iter().all(|(x, z)| {
            w.block(p.offset(x, 0, z))
                .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None)
        })
}

pub(crate) fn goals(w: &dyn BlockView, t: BlockPos) -> Vec<Goal> {
    let mut goals = Vec::new();
    for (dx, dz) in SIDES {
        for dy in 0..=1 {
            let p = t.offset(dx, dy, dz);
            if stance(w, t, p)
                && interact::exposed_hit(w, p.bottom_center().add(Vec3::new(0., 1.62, 0.)), t)
                    .is_some()
            {
                goals.push(Goal::Block(p));
            }
        }
    }
    goals
}

pub(super) fn reachable(s: &Snapshot, w: &dyn BlockView, t: BlockPos) -> bool {
    if !s.on_ground || s.in_water || s.in_lava || !safe(w, t) {
        return false;
    }
    if stance(w, t, s.feet()) && interact::exposed_hit(w, s.eye(), t).is_some() {
        return true;
    }
    let stances = goals(w, t);
    if stances.is_empty() {
        return false;
    }
    dry_plan(w, s.feet(), stances, 144).complete
}

fn dry_plan(
    w: &dyn BlockView,
    start: BlockPos,
    stances: Vec<Goal>,
    budget: usize,
) -> path::PlanResult {
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    path::plan(&ctx, start, &Goal::Any(stances), budget)
}

// A retreat can strand us outside even the extended shore survey. Only
// return to a pin already issued by the planner, never infer a new vein.
pub(crate) fn rejoin(s: &Snapshot, w: &dyn BlockView, t: BlockPos) -> Option<Vec<path::Move>> {
    if !survey_ready(s)
        || !(1..10).contains(&s.count("obsidian"))
        || s.count("diamond_pickaxe") + s.count("netherite_pickaxe") == 0
        || !(37..=40 * 40).contains(&t.dist_sqr(s.feet()))
        || !w
            .block(t)
            .is_some_and(|b| b.id == "obsidian" && b.breakable())
        || !free_edge(w, t)
        || contested(s, t)
    {
        return None;
    }
    let stances = goals(w, t);
    if stances.is_empty() {
        return None;
    }
    let plan = dry_plan(w, s.feet(), stances, 384);
    (plan.complete && (1..=48).contains(&plan.moves.len())).then_some(plan.moves)
}

fn contested(s: &Snapshot, t: BlockPos) -> bool {
    s.entities.iter().any(|e| {
        e.alive
            && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(t.center()) < 16. * 16.
    })
}

fn free_edge(w: &dyn BlockView, p: BlockPos) -> bool {
    safe(w, p)
        && SIDES.iter().all(|&(x, z)| {
            // Exclude both a frame base next to a pillar and the first
            // pillar block next to its base when viewed from higher ground.
            [-1, 1].into_iter().all(|dy| {
                w.block(p.offset(x, dy, z))
                    .is_some_and(|b| !matches!(b.id.as_str(), "nether_portal" | "obsidian"))
            })
        })
}

fn survey_ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && s.vehicle.is_none()
        && !s.gliding
        && s.health >= 14.
        && s.food >= 12
        && !s
            .players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 16. * 16.
        })
}

// Only the two possible shoreline levels just beyond the six-block
// survey. Use a ray to the top face (a centre ray clips the near lip).
pub(super) fn fringe(s: &Snapshot, w: &dyn BlockView) -> Vec<BlockPos> {
    let f = s.feet();
    // On the surface, only extend an existing harvest. A random portal
    // ruin is not evidence of a nearby cooling operation.
    if !survey_ready(s) || (f.y > -8 && !(1..10).contains(&s.count("obsidian"))) {
        return Vec::new();
    }
    // One chunk along either shore. Bound the expensive checks even on
    // an entirely cooled flat, where most cells can have lava below.
    const RADIUS: i32 = 16;
    let mut found = Vec::new();
    for dx in -RADIUS..=RADIUS {
        for dz in -RADIUS..=RADIUS {
            for dy in [-1, 0] {
                let p = f.offset(dx, dy, dz);
                if (37..=i64::from(RADIUS * RADIUS)).contains(&f.dist_sqr(p))
                    && w.block(p).is_some_and(|b| b.id == "obsidian" && b.breakable())
                {
                    found.push(p);
                }
            }
        }
    }
    found.sort_by_key(|p| f.dist_sqr(*p));
    found
        .into_iter()
        .take(96)
        .filter(|&p| free_edge(w, p))
        .take(8)
        .filter(|&p| !contested(s, p))
        .filter(|p| {
            crate::combat::line_of_sight(
                w,
                s.eye(),
                p.up().bottom_center().add(Vec3::new(0., 0.01, 0.)),
            )
        })
        .take(4)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn ten_cooled_edges_remain_collectable_as_the_bank_recedes() {
        let mut w = GridWorld::flat();
        w.ground = -54;
        let mut sim = Sim::new(w, Vec3::new(0.5, -54., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        let mut targets = Vec::new();
        for x in 2..=3 {
            for z in -2..=2 {
                let p = BlockPos::new(x, -55, z);
                sim.world.set(p, "obsidian");
                targets.push(p);
            }
        }
        for count in 1..=10 {
            let s = sim.snapshot();
            let mut survey = super::super::Survey::new(&s, &sim.world);
            survey.pinned = true;
            survey.dig = true;
            let step = survey.need("obsidian", 10);
            assert_eq!(step.b("noTerrainEdits"), Some(true), "{step}");
            let i = targets
                .iter()
                .position(|p| step.get("observedAt") == Some(&crate::Json::from(p.arr())))
                .unwrap();
            let t = targets.remove(i);
            assert!(reachable(&s, &sim.world, t));
            // Replay an observed harvest and pickup on the next survey.
            sim.world.set(t, "air");
            sim.pos = t.bottom_center();
            sim.give(2, "obsidian", count);
        }
        assert_eq!(sim.snapshot().count("obsidian"), 10);
    }

    #[test]
    fn partial_surface_harvest_checks_the_next_visible_dry_edge() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let t = sim.snapshot().feet().offset(10, -1, 0);
        sim.world.set(t, "obsidian");
        sim.give(0, "diamond_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        assert!(fringe(&s, &sim.world).is_empty());
        sim.give(1, "obsidian", 1);
        s.inventory = sim.snapshot().inventory;
        assert_eq!(fringe(&s, &sim.world), vec![t]);
        let mut survey = super::super::Survey::new(&s, &sim.world);
        survey.pinned = true;
        survey.dig = true;
        survey.can_cast = true;
        let step = survey.portal();
        assert_eq!(
            step.get("observedAt"),
            Some(&crate::Json::from(t.arr())),
            "{step}"
        );
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        sim.world.set(t.offset(1, 1, 0), "obsidian");
        assert!(fringe(&s, &sim.world).is_empty());
        sim.world.set(t.offset(1, 1, 0), "air");
        sim.world.set(t.down(), "lava");
        assert!(fringe(&s, &sim.world).is_empty());
    }

    #[test]
    fn finish_a_visible_shore_before_leaving_a_partial_harvest() {
        let mut w = GridWorld::flat();
        w.ground = -54;
        let t = BlockPos::new(8, -55, 0);
        w.set(t, "obsidian");
        let mut sim = Sim::new(w, Vec3::new(0.5, -54., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "obsidian", 9);
        let mut s = sim.snapshot();
        s.integrated = true;
        let plan = |w: &GridWorld| {
            let mut survey = super::super::Survey::new(&s, w);
            survey.pinned = true;
            survey.dig = true;
            survey.can_cast = true;
            survey.portal()
        };
        let step = plan(&sim.world);
        assert_eq!(
            step.get("observedAt"),
            Some(&crate::Json::from(t.arr())),
            "{step}"
        );
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        sim.world.set(t.down(), "lava");
        assert_eq!(plan(&sim.world).s("kind"), Some("scout"));
        sim.world.set(t.down(), "stone");
        for dy in 0..=2 {
            sim.world.set(s.feet().offset(4, dy, 0), "stone");
        }
        assert_eq!(plan(&sim.world).s("kind"), Some("scout"));
    }

    #[test]
    fn unsafe_local_crust_cannot_hide_the_first_or_last_pickup_on_a_long_bank() {
        for (dx, dz) in SIDES {
            let mut w = GridWorld::flat();
            w.ground = -54;
            let f = BlockPos::new(0, -54, 0);
            // One continuous strip cooled over deep lava. Only its far end
            // rests on stone. The dry parallel bank is available for travel.
            let cell = |i| f.offset(i * dx, -1, i * dz);
            for i in 2..=13 {
                w.set(cell(i), "obsidian");
                if i != 13 {
                    w.set(cell(i).down(), "lava");
                }
            }
            let mut sim = Sim::new(w, f.bottom_center());
            sim.give(0, "diamond_pickaxe", 1);
            sim.give(1, "water_bucket", 1);
            for count in [0, 9] {
                if count > 0 {
                    sim.give(2, "obsidian", count);
                }
                let mut s = sim.snapshot();
                s.integrated = true;
                let plan = |world: &GridWorld| {
                    let mut survey = super::super::Survey::new(&s, world);
                    survey.pinned = true;
                    survey.dig = true;
                    survey.can_cast = true;
                    survey.portal()
                };
                let step = plan(&sim.world);
                assert_eq!(step.s("kind"), Some("gather"), "{step}");
                assert_eq!(step.get("observedAt"), Some(&crate::Json::from(cell(13).arr())));
                assert_eq!(step.b("noTerrainEdits"), Some(true));
                sim.world.set(cell(13).down(), "lava");
                assert_eq!(plan(&sim.world).s("kind"), Some("scout"));
                sim.world.set(cell(13).down(), "stone");
            }
        }
    }

    #[test]
    fn deep_fringe_bounds_reads_on_a_solid_or_flooded_obsidian_field() {
        use std::cell::Cell;
        struct Counter(GridWorld, Cell<usize>);
        impl BlockView for Counter {
            fn block(&self, pos: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(pos)
            }
        }
        let f = BlockPos::new(0, -54, 0);
        let mut s = Sim::new(GridWorld::flat(), f.bottom_center()).snapshot();
        s.integrated = true;
        for floor in ["stone", "lava"] {
            let mut w = GridWorld::flat();
            w.ground = -54;
            for x in -16..=16 {
                for z in -16..=16 {
                    w.set(f.offset(x, -1, z), "obsidian");
                    w.set(f.offset(x, -2, z), floor);
                }
            }
            let view = Counter(w, Cell::new(0));
            let candidates = fringe(&s, &view);
            assert_eq!(candidates.is_empty(), floor == "lava");
            assert!(candidates.len() <= 4 && view.1.get() <= 4000);
        }
    }

    #[test]
    fn an_open_ray_alone_does_not_prove_a_reversible_pickup() {
        let t = BlockPos::new(1, 61, 0);
        let mut w = GridWorld::flat();
        w.set(t, "obsidian");
        w.set(t.up(), "air");
        w.set(t.up().up(), "air");
        let sim = Sim::new(w, Vec3::new(0.9, 64., 0.5));
        let s = sim.snapshot();
        assert!(interact::exposed_hit(&sim.world, s.eye(), t).is_some());
        assert!(!reachable(&s, &sim.world, t));
    }
}
