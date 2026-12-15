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

fn scaffold_trial(destination: P) {
    let mut w = GridWorld::flat();
    w.ground = 62;
    w.set(p(0, 0).down(), "stone");
    let n = (destination.x.abs() + destination.z.abs() + destination.y - 64) as u32;
    let mut sim = Sim::new(w, p(0, 0).bottom_center());
    sim.give(0, "cobblestone", n + 2);
    let mut nav = Navigator::default();
    nav.start(Goal::Block(destination), NavSettings { max_fall: 0, scaffold_reserve: 2, max_nodes: 10000, ..walk_only_with_place() });
    for tick in 0..n * 17 {
        let c = nav.tick(&sim.snapshot(), &sim.world);
        if tick == 0 {
            assert!(nav.segment_complete, "{}", nav.status());
            if destination.x.abs() == destination.z.abs() && destination.x != 0 {
                assert!(nav.moves.iter().all(|m| (m.to.x.abs() - m.to.z.abs()).abs() <= 1), "{}", nav.status());
            }
        }
        sim.apply(&c);
        assert!(sim.pos.y >= 63.99, "fall {tick} {:?} {}", sim.pos, nav.status());
        if !nav.active() {
            break;
        }
    }
    assert_eq!(nav.state, NavState::Arrived, "{:?} {}", sim.pos, nav.status());
    assert_eq!(nav.blocks_placed, n as u64);
    assert_eq!(sim.placed, n as u64);
    assert_eq!(nav.replans, 1);
    let ticks_per_block = if destination.y > 64 { 12 } else { 9 };
    assert!(sim.tick <= (n * ticks_per_block) as u64, "slow route {} ticks for {n} blocks", sim.tick);
}
#[test]
fn fast_diagonal_bridges_all_quadrants() {
    for dx in [-1, 1] {
        for dz in [-1, 1] {
            scaffold_trial(p(8 * dx, 8 * dz));
        }
    }
}
#[test]
fn fast_straight_bridges_both_directions() {
    for dx in [-1, 1] {
        scaffold_trial(p(12 * dx, 0));
    }
}
#[test]
fn six_high_tower_with_reserve() {
    scaffold_trial(P::new(0, 70, 0));
}
#[test]
fn off_center_tower_sneaks_before_jumping() {
    let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.97, 64., 0.96));
    sim.give(0, "cobblestone", 3);
    let mut nav = Navigator::default();
    nav.start(Goal::YLevel(65), walk_only_with_place());
    let c = nav.tick(&sim.snapshot(), &sim.world);
    assert!(c.sneak && !c.jump && !c.use_click && c.forward > 0.);
}
#[test]
fn tower_refuses_slippery_or_interactive_basement() {
    for floor in ["blue_ice", "barrel", "oak_slab[type=bottom]"] {
        let mut w = GridWorld::flat();
        w.set(p(0, 0).down(), floor);
        let ctx = PathContext::new(&w, &bt);
        let mut choices = vec![];
        ctx.neighbours(p(0, 0), &mut choices);
        assert!(!choices.iter().any(|m| m.kind == MoveKind::Pillar), "{floor}");
    }
}
#[test]
fn immediate_primed_creeper_replan_once() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(12, 0)), walk_only());
    nav.tick(&sim.snapshot(), &sim.world);
    sim.entities.push(EntityInfo {
        alive: true,
        hostile: true,
        fuse_lit: true,
        kind: "creeper".into(),
        pos: p(5, 0).bottom_center(),
        ..Default::default()
    });
    for i in 1..=4 {
        sim.tick = i;
        nav.tick(&sim.snapshot(), &sim.world);
    }
    assert_eq!(nav.replans, 2);
    assert_eq!(nav.last_reason.as_deref(), Some("hostile_on_route"));
}
#[test]
fn approaching_mob_penalizes_intersection_without_erasing_current_risk() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    sim.entities.push(EntityInfo {
        alive: true,
        hostile: true,
        kind: "zombie".into(),
        pos: p(5, 4).bottom_center(),
        vel: Vec3::new(0., 0., -0.5),
        ..Default::default()
    });
    let dangers = super::policy::Danger::nearby(&sim.snapshot());
    let policy = Policy { mobs: &dangers, ..Default::default() };
    assert!(policy.risk(p(5, 0)) > 12. && policy.risk(p(5, 4)) > 12.);
    assert_eq!(policy.risk(p(5, -4)), 0.);
}

#[test]
fn sim_jumps_without_descending_into_the_gap() {
    for gap in 1..=3 {
        let mut w = GridWorld::flat();
        trench(&mut w, 1..=gap, -10..=10);
        let mut sim = Sim::new(w, p(-3, 0).bottom_center());
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(6, 0)), NavSettings { max_fall: 0, allow_parkour: true, allow_sprint: gap != 1, ..walk_only() });
        for _ in 0..100 {
            let c = nav.tick(&sim.snapshot(), &sim.world);
            sim.apply(&c);
            assert!(sim.pos.y >= 63.99, "gap {gap} {:?} {}", sim.pos, nav.status());
            if !nav.active() {
                break;
            }
        }
        assert_eq!(nav.state, NavState::Arrived, "gap {gap} {}", nav.status());
        assert_eq!(nav.replans, 1);
    }
}

#[test]
fn ladder_faces_wall_and_replans_on_missing_rung() {
    for dx in [-1, 1] {
        let mut w = GridWorld::flat();
        for y in 64..68 {
            w.set(P::new(0, y, 0), "ladder");
            w.set(P::new(dx, y, 0), "stone");
        }
        let mut sim = Sim::new(w, p(0, 0).bottom_center());
        let mut nav = Navigator::default();
        nav.start(Goal::Block(P::new(dx, 68, 0)), walk_only());
        let c = nav.tick(&sim.snapshot(), &sim.world);
        assert!(c.jump && c.yaw.unwrap().signum() == -dx as f32 && c.forward == 0.);
        sim.world.set(p(0, 0).up(), "air");
        let c = nav.tick(&sim.snapshot(), &sim.world);
        assert!(!c.jump && nav.last_reason.as_deref() == Some("terrain_changed"));
    }
}

#[test]
fn bridge_holds_position_on_stale_crosshair() {
    let mut w = GridWorld::flat();
    trench(&mut w, 1..=1, -4..=4);
    let mut sim = Sim::new(w, p(0, 0).bottom_center());
    sim.give(0, "cobblestone", 2);
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(1, 0)), walk_only_with_place());
    nav.tick(&sim.snapshot(), &sim.world);
    sim.pos.x = 1.15;
    sim.tick = 10;
    let mut s = sim.snapshot();
    s.crosshair = Some(crate::snapshot::Crosshair::Block { pos: p(0, 0).down(), face: [0, 1, 0] });
    let c = nav.tick(&s, &sim.world);
    assert!(c.sneak && !c.use_click && c.forward == 0.);
}

#[test]
fn revalidates_landing_clearance_and_sprint_before_launch() {
    for hazard in ["ceiling", "takeoff", "landing", "hunger", "lava"] {
        let mut world = GridWorld::flat();
        trench(&mut world, 1..=3, -10..=10);
        let mut sim = Sim::new(world, p(0, 0).bottom_center());
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(4, 0)), NavSettings { max_fall: 0, allow_parkour: true, ..walk_only() });
        nav.tick(&sim.snapshot(), &sim.world);
        assert_eq!(nav.moves[0].kind, MoveKind::Parkour);
        let mut s = sim.snapshot();
        s.yaw = -90.0;
        s.pos.x = 0.89;
        match hazard {
            "ceiling" => sim.world.set(P::new(2, 67, 0), "stone"),
            "takeoff" => sim.world.set(p(0, 0).down(), "air"),
            "landing" => sim.world.set(p(4, 0).down(), "air"),
            "hunger" => s.food = 6,
            "lava" => sim.world.set(p(2, 0).down(), "lava"),
            _ => unreachable!(),
        }
        let c = nav.tick(&s, &sim.world);
        assert!(c.sneak && !c.jump && !c.sprint && c.forward == 0.0, "{hazard}");
        assert_eq!(nav.last_reason.as_deref(), Some("terrain_changed"));
    }
}

#[test]
fn straight_back_strafe_has_no_sideways_component_and_falls_back_on_drift() {
    use crate::geom::{view_vector, wrap_degrees, yaw_of};
    use crate::snapshot::Controls;
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let mut w = GridWorld::flat();
        w.ground = 62;
        w.set(p(0, 0).down(), "stone");
        let mut sim = Sim::new(w, p(0, 0).bottom_center());
        sim.give(0, "cobblestone", 6);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(6 * x, 6 * z)), NavSettings { max_fall: 0, ..walk_only_with_place() });
        let mut s = sim.snapshot();
        let c = nav.tick(&s, &sim.world);
        let axis = Vec3::new(x as f64, 0., z as f64);
        let yaw = c.yaw.unwrap();
        assert_eq!(wrap_degrees(yaw - yaw_of(axis.scale(-1.))).abs(), 45.);
        assert_eq!(c.forward, -1.);
        assert_eq!(c.strafe, (x + z) as f32);
        let dir = view_vector(yaw, 0.).scale(-1.).add(view_vector(yaw - 90., 0.).scale(c.strafe as f64));
        assert!(dir.normalize().dot(axis) > 0.999);
        s.pos = s.pos.add(axis.scale(0.43));
        let mut edge = Controls::idle();
        assert!(!super::precision::bridge(&s, &nav.moves[0], &mut edge, true, None));
        assert!(edge.sneak && edge.strafe != 0.);
        s.pos = s.pos.add(Vec3::new(-axis.z, 0., axis.x).scale(0.25));
        let mut drift = Controls::idle();
        assert!(!super::precision::bridge(&s, &nav.moves[0], &mut drift, true, None));
        assert!(drift.sneak && drift.strafe == 0.);
    }
}

#[test]
fn rejected_bridge_clicks_keep_the_player_on_the_original_ledge() {
    let mut world = GridWorld::flat();
    world.ground = 62;
    world.set(p(0, 0).down(), "stone");
    for target in [p(6, 0), p(-6, 0), p(3, 3), p(-3, -3)] {
        let mut sim = Sim::new(world.clone(), p(0, 0).bottom_center());
        sim.give(0, "cobblestone", 6);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(target), NavSettings { max_fall: 0, ..walk_only_with_place() });
        let mut clicks = 0;
        for _ in 0..50 {
            let mut c = nav.tick(&sim.snapshot(), &sim.world);
            if c.use_click {
                assert!(c.sneak);
                clicks += 1;
                c.use_click = false;
            }
            sim.apply(&c);
            assert!(sim.pos.y >= 63.99);
        }
        assert!(clicks > 1);
        assert_eq!(nav.blocks_placed, 0);
        assert_eq!(nav.index, 0);
    }
}

#[test]
fn diagonal_lead_stays_inside_current_face_and_points_through_turn() {
    use crate::geom::view_vector;
    for z in [-1, 1] {
        let mut w = GridWorld::flat();
        w.ground = 62;
        w.set(p(0, 0).down(), "stone");
        let mut sim = Sim::new(w, p(0, 0).bottom_center());
        sim.give(0, "cobblestone", 8);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(4, 4 * z)), NavSettings { max_fall: 0, ..walk_only_with_place() });
        let c = nav.tick(&sim.snapshot(), &sim.world);
        let aim = view_vector(c.yaw.unwrap(), 0.).scale(-1.);
        let [first, second] = [&nav.moves[0], &nav.moves[1]];
        let along = first.to.bottom_center().sub(first.from.bottom_center());
        let next = second.to.bottom_center().sub(second.from.bottom_center());
        assert_eq!(along.dot(next), 0.);
        let side = aim.dot(next) * 0.72 / aim.dot(along);
        assert!(side > 0.0 && side < 0.25);
    }
}
