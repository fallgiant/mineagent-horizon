//! Planner and executor regressions. These tests deliberately mutate the world
//! between calls; a route valid on the first tick may be deadly on the next.
use super::astar::plan_with;
use super::executor::{NavSettings, NavState, Navigator, standing_pos};
use super::moves::Region;
use super::policy::Policy;
use super::{Goal, MoveKind, PathContext, plan};
use crate::blocks::{BlockInfo, BlockView};
use crate::geom::{BlockPos as P, Vec3};
use crate::sim::{GridWorld, Sim};
use crate::snapshot::EntityInfo;

fn p(x: i32, z: i32) -> P {
    P::new(x, 64, z)
}
fn bt(_: &BlockInfo) -> Option<f64> {
    Some(8.0)
}
fn walk_only() -> NavSettings {
    NavSettings { allow_break: false, allow_place: false, allow_parkour: false, max_nodes: 400, ..NavSettings::default() }
}
fn trench(w: &mut GridWorld, xs: std::ops::RangeInclusive<i32>, zs: std::ops::RangeInclusive<i32>) {
    for x in xs {
        for z in zs.clone() {
            for y in 50..64 {
                w.set(P::new(x, y, z), "air");
            }
        }
    }
}

#[test]
fn bridge_length_is_limited_by_inventory() {
    let mut w = GridWorld::flat();
    w.limit = 5;
    trench(&mut w, 1..=3, -5..=5);
    for count in 0..=4 {
        let ctx = PathContext { allow_break: false, allow_parkour: false, throwaway: count, ..PathContext::new(&w, &bt) };
        let r = plan(&ctx, p(0, 0), &Goal::Block(p(4, 0)), 400);
        assert_eq!(r.complete, count >= 3, "count={count} {}", r.summary());
        assert!(r.moves.iter().filter(|m| m.place.is_some()).count() <= count as usize);
    }
}

#[test]
fn takes_the_longer_first_detour_to_save_the_final_scaffold() {
    let mut w = GridWorld::flat();
    w.limit = 10;
    // First gap has a detour at z=9. Second gap requires the one carried block.
    trench(&mut w, 2..=2, -10..=8);
    trench(&mut w, 7..=7, -10..=10);
    let ctx = PathContext { allow_break: false, allow_parkour: false, throwaway: 1, ..PathContext::new(&w, &bt) };
    let r = plan(&ctx, p(0, 0), &Goal::Block(p(9, 0)), 4000);
    assert!(r.complete, "{}", r.summary());
    assert!(r.moves.iter().any(|m| m.to.z == 9));
    assert_eq!(r.moves.iter().filter_map(|m| m.place.map(|p| p.x)).collect::<Vec<_>>(), [7]);
}

#[test]
fn reserve_stops_placement_when_inventory_changes() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    sim.give(0, "dirt", 2);
    let mut nav = Navigator::default();
    nav.start(Goal::YLevel(65), NavSettings { scaffold_reserve: 1, ..walk_only_with_place() });
    assert!(nav.tick(&sim.snapshot(), &sim.world).jump);
    sim.give(0, "dirt", 1);
    let c = nav.tick(&sim.snapshot(), &sim.world);
    assert!(!c.jump && !c.use_click);
    assert_eq!(nav.last_reason.as_deref(), Some("terrain_changed"));
}
fn walk_only_with_place() -> NavSettings {
    NavSettings { allow_place: true, ..walk_only() }
}

#[test]
fn dry_routes_dont_use_water_landings() {
    let mut w = GridWorld::flat();
    trench(&mut w, 1..=1, 0..=0);
    let pool = P::new(1, 54, 0);
    w.set(pool, "water");
    let ctx = PathContext { allow_water: false, allow_place: false, allow_break: false, ..PathContext::new(&w, &bt) };
    let r = plan(&ctx, p(0, 0), &Goal::Block(pool), 250);
    assert!(!r.complete);
    assert!(!r.moves.iter().any(|m| m.to == pool));
}

#[test]
fn dry_drop_limit_honored() {
    let mut w = GridWorld::flat();
    w.set(p(1, 0).down(), "air");
    w.set(p(1, 0).down().down(), "air");
    for limit in [0, 1, 2, 3] {
        let ctx = PathContext { max_fall: limit, allow_place: false, allow_break: false, ..PathContext::new(&w, &bt) };
        let r = plan(&ctx, p(0, 0), &Goal::Block(p(1, 0).down().down()), 250);
        assert_eq!(r.complete, limit >= 2);
    }
}

#[test]
fn underwater_route_needs_enough_breath() {
    let mut w = GridWorld::flat();
    w.limit = 6;
    for x in -6..=6 {
        for z in -6..=6 {
            for y in 64..=65 {
                w.set(P::new(x, y, z), "water");
            }
            w.set(P::new(x, 66, z), "bedrock");
        }
    }
    let ctx = PathContext { allow_place: false, allow_break: false, ..PathContext::new(&w, &bt) };
    for (air, complete) in [(0, false), (12, false), (100, true)] {
        let r = plan_with(&ctx, p(0, 0), &Goal::Block(p(5, 0)), 500, &Policy { breath: Some((air, 180)), ..Default::default() });
        assert_eq!(r.complete, complete, "air={air} {}", r.summary());
    }
    // A shaft straight to the surface stays reachable even during air rescue.
    w.set(P::new(0, 66, 0), "air");
    let ctx = PathContext { allow_place: false, allow_break: false, ..PathContext::new(&w, &bt) };
    assert!(
        plan_with(&ctx, p(0, 0), &Goal::Block(p(0, 0).up()), 100, &Policy { breath: Some((0, 180)), ..Default::default() }).complete
    );
}

#[test]
fn floor_disappears_after_planning() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(6, 0)), walk_only());
    nav.tick(&sim.snapshot(), &sim.world);
    assert_eq!(nav.moves[0].to, p(1, 0));
    trench(&mut sim.world, 1..=1, 0..=0);
    sim.tick += 1;
    let stop = nav.tick(&sim.snapshot(), &sim.world);
    assert_eq!(nav.last_reason.as_deref(), Some("terrain_changed"));
    assert!(stop.sneak && stop.forward == 0.0 && !stop.attack_hold);
    assert!(!nav.moves.iter().any(|m| m.to == p(1, 0)));
    for _ in 0..180 {
        let c = nav.tick(&sim.snapshot(), &sim.world);
        sim.apply(&c);
        assert!(sim.pos.y > 63.9);
        if !nav.active() {
            break;
        }
    }
    assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
}

#[test]
fn new_lava_over_dig_stops_before_swinging() {
    let mut w = GridWorld::flat();
    w.set(p(1, 0), "stone");
    w.set(p(1, 0).up(), "stone");
    let mut sim = Sim::new(w, p(0, 0).bottom_center());
    sim.give(0, "diamond_pickaxe", 1);
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(1, 0)), NavSettings { allow_break: true, ..walk_only() });
    nav.tick(&sim.snapshot(), &sim.world);
    assert!(nav.moves[0].breaks.contains(&p(1, 0).up()));
    sim.world.set(p(1, 0).up().up(), "lava");
    let c = nav.tick(&sim.snapshot(), &sim.world);
    assert!(!c.attack_hold && !c.attack_click);
    assert_eq!(nav.last_reason.as_deref(), Some("terrain_changed"));
}

#[test]
fn blocked_move_replans_around_invisible_collision() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(6, 0)), walk_only());
    nav.tick(&sim.snapshot(), &sim.world);
    let rejected = nav.moves[0].to;
    sim.tick = 65;
    nav.tick(&sim.snapshot(), &sim.world);
    assert_eq!(nav.last_reason.as_deref(), Some("stuck"));
    assert_eq!(nav.status().i("avoidedEdges"), Some(1));
    assert_ne!(nav.moves[0].to, rejected);
    for _ in 0..180 {
        let c = nav.tick(&sim.snapshot(), &sim.world);
        sim.apply(&c);
        if !nav.active() {
            break;
        }
    }
    assert_eq!(nav.state, NavState::Arrived);
}

#[test]
fn replans_for_an_approaching_creeper_with_opt_out() {
    for avoid in [true, false] {
        let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(12, 0)), NavSettings { avoid_hostiles: avoid, ..walk_only() });
        nav.tick(&sim.snapshot(), &sim.world);
        sim.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            kind: "minecraft:creeper".into(),
            pos: p(5, 0).bottom_center(),
            ..Default::default()
        });
        sim.tick = 15;
        nav.tick(&sim.snapshot(), &sim.world);
        assert_eq!(nav.last_reason.as_deref() == Some("hostile_on_route"), avoid);
        assert_eq!(nav.moves.iter().all(|m| m.to.dist_sqr(p(5, 0)) > 4), avoid);
        assert!(nav.segment_complete);
    }
}

#[test]
fn changed_dimension_invalidates_route() {
    let sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(8, 0)), walk_only());
    nav.tick(&sim.snapshot(), &sim.world);
    let mut s = sim.snapshot();
    s.dimension = "minecraft:the_nether".into();
    let c = nav.tick(&s, &sim.world);
    assert!(!c.active && nav.moves.is_empty());
    assert_eq!(nav.state, NavState::Failed("world_changed".into()));
}

#[test]
fn ascending_gap_jump_requires_space_and_sprint() {
    let mut w = GridWorld::flat();
    trench(&mut w, 1..=1, 0..=0);
    w.set(p(2, 0), "stone");
    let jump = |w: &GridWorld, sprint| {
        let ctx = PathContext { allow_sprint: sprint, allow_break: false, allow_place: false, ..PathContext::new(w, &bt) };
        let mut moves = Vec::new();
        ctx.neighbours(p(0, 0), &mut moves);
        moves.iter().any(|m| m.to == p(2, 0).up() && m.kind == MoveKind::Parkour && ctx.valid_step(m))
    };
    assert!(jump(&w, true));
    assert!(!jump(&w, false));
    w.set(p(1, 0).offset(0, 3, 0), "stone");
    assert!(!jump(&w, true));
    w.set(p(1, 0).offset(0, 3, 0), "air");
    w.set(p(1, 0).down(), "lava");
    assert!(!jump(&w, true));
}

#[test]
fn bottom_slabs_and_paths_report_the_supported_feet_cell() {
    for (id, y) in [("oak_slab[type=bottom]", 63.5), ("dirt_path", 63.9375), ("soul_sand", 63.875)] {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, y, 0.5));
        sim.world.set(p(0, 0).down(), id);
        assert_eq!(standing_pos(&sim.snapshot(), &sim.world), p(0, 0));
    }
}

#[test]
fn ceiling_gravel_and_protected_corners_block_unsafe_breaks() {
    let mut w = GridWorld::flat();
    w.set(p(1, 0), "stone");
    w.set(p(1, 0).up(), "gravel");
    w.set(p(2, 0), "stone");
    let ctx = PathContext { no_break: vec![Region::new(p(3, 0).up(), p(2, 0))], ..PathContext::new(&w, &bt) };
    for cell in [p(1, 0), p(2, 0)] {
        assert!(ctx.clear_cost(cell) >= super::cost::INF);
    }
}

#[test]
fn short_unloaded_segments_and_budgets_make_real_progress() {
    let mut w = GridWorld::flat();
    w.limit = 4;
    let ctx = PathContext { allow_break: false, allow_place: false, ..PathContext::new(&w, &bt) };
    let r = plan(&ctx, p(0, 0), &Goal::Block(p(60, 0)), 500);
    assert_eq!(r.end(), Some(p(4, 0)));
    assert!(!r.complete);
    let small = plan(&ctx, p(0, 0), &Goal::Block(p(60, 0)), 2);
    assert_eq!(small.expanded, 2);
    assert_eq!(small.reason, "budget");
    assert_eq!(small.end(), Some(p(2, 0)));
}

#[test]
fn host_lookup_cache_is_per_search_including_unloaded_cells() {
    struct Count(std::cell::RefCell<std::collections::HashMap<P, u32>>);
    impl BlockView for Count {
        fn block(&self, p: P) -> Option<BlockInfo> {
            *self.0.borrow_mut().entry(p).or_default() += 1;
            if p.x.abs() > 4 || p.z.abs() > 4 {
                return None;
            }
            Some(crate::blocks::classify(if p.y < 64 { "stone" } else { "air" }))
        }
    }
    let w = Count(Default::default());
    let ctx = PathContext { allow_break: false, allow_place: false, ..PathContext::new(&w, &bt) };
    for i in 1..=2 {
        let _ = plan(&ctx, p(0, 0), &Goal::Block(p(9, 0)), 150);
        assert!(w.0.borrow().values().all(|&n| n == i));
    }
}

#[test]
fn cuts_an_adjacent_staircase_without_undermining_the_origin() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    sim.give(0, "diamond_pickaxe", 1);
    let mut nav = Navigator::default();
    let goal = p(3, 0).offset(0, -3, 0);
    // Existing tunnel with a one-block obstruction at each stair.
    // Constrain the ceiling so tunnelling straight down at the far end
    // cannot bypass the staircase.
    for x in 1..=3 {
        let step = p(x, 0).offset(0, -x, 0);
        sim.world.set(step.up(), "air");
        sim.world.set(step.up().up(), "air");
        sim.world.set(step.offset(0, 3, 0), "bedrock");
    }
    nav.start(
        Goal::Block(goal),
        NavSettings { allow_break: true, no_break: vec![Region::new(p(0, 0).down(), p(0, 0).offset(0, -3, 0))], ..walk_only() },
    );
    let mut dug_adjacent = false;
    for _ in 0..500 {
        let c = nav.tick(&sim.snapshot(), &sim.world);
        if c.attack_hold && nav.moves.get(nav.index).is_some_and(|m| m.kind == MoveKind::Descend) {
            dug_adjacent = true;
        }
        sim.apply(&c);
        assert!(sim.world.block(p(0, 0).down()).unwrap().standable());
        if !nav.active() {
            break;
        }
    }
    assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
    assert!(dug_adjacent && sim.broken >= 3);
    for x in 1..=3 {
        let step = p(x, 0).offset(0, -x, 0);
        assert!(sim.world.block(step).unwrap().is_air(), "{step:?}");
        assert!(sim.world.block(step.down()).unwrap().standable(), "{step:?}");
    }
}

#[test]
fn no_dry_drop_disables_even_mining_underfoot() {
    let w = GridWorld::flat();
    let ctx = PathContext { max_fall: 0, ..PathContext::new(&w, &bt) };
    let mut moves = Vec::new();
    ctx.neighbours(p(0, 0), &mut moves);
    assert!(moves.iter().all(|m| m.to.y >= 64));
}
