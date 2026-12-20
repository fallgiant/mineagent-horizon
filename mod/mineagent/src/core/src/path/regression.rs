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

// A warped-forest cliff had one nylium tile topped by sprouts. An
// imaginary step here launches the player beyond the last solid block.
#[test]
fn nether_cliff_foliage_keeps_the_last_move_level_and_crouched() {
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for plant in ["nether_sprouts", "warped_fungus", "crimson_fungus", "twisting_vines_plant"] {
            let mut w = GridWorld::flat();
            w.ground = 0;
            let from = p(0, 0);
            let to = from.offset(dx, 0, dz);
            w.set(from.down(), "warped_nylium");
            w.set(to.down(), "warped_nylium");
            w.set(to, plant);
            w.set(to.offset(dx, -32, dz), "lava");
            let ctx = PathContext { allow_break:false, allow_place:false, allow_parkour:false,
                allow_sprint:false, allow_water:false, ..PathContext::new(&w, &bt) };
            let mut neighbours = Vec::new();
            ctx.neighbours(from, &mut neighbours);
            assert!(!neighbours.iter().any(|m| m.to == to.up()), "{plant}");
            let route = plan(&ctx, from, &Goal::Block(to), 64);
            assert!(route.complete && route.moves.len() == 1, "{plant}");
            assert_eq!(route.moves[0].kind, MoveKind::Traverse);
            let sim = Sim::new(w, from.bottom_center());
            let mut s = sim.snapshot();
            s.dimension = "minecraft:the_nether".into();
            s.yaw = crate::geom::yaw_of(to.bottom_center().sub(s.pos));
            let mut nav = Navigator::default();
            nav.start(Goal::Block(to), walk_only());
            let c = nav.tick(&s, &sim.world);
            assert!(c.sneak && c.forward > 0. && !c.jump && !c.sprint, "{plant}");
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
fn narrow_parkour_landing_corrects_predicted_drift_while_coasting_or_braking() {
    use crate::geom::{view_vector, yaw_of};
    use crate::snapshot::Controls;

    let mut s = Sim::new(GridWorld::flat(), p(0, 0).bottom_center()).snapshot();
    s.on_ground = false;
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let m = super::Move {
            from: p(0, 0), to: p(3 * x, 3 * z), kind: MoveKind::Parkour,
            cost: 0., breaks: Vec::new(), place: None, sprint: true,
        };
        let axis = Vec3::new(x as f64, 0., z as f64);
        s.yaw = yaw_of(axis);
        for side in [-1., 1.] {
            let outward = Vec3::new(-axis.z, 0., axis.x).scale(side);
            let approach = m.to.bottom_center().sub(axis.scale(0.5)).add(Vec3::new(0., 1., 0.));
            // Four ticks to touchdown. The same offset can be safe or
            // carry us into the wall depending on transverse velocity.
            for (speed, forward) in [(0.20, 0.), (0.32, -1.)] {
                s.pos = approach.add(outward.scale(0.12));
                for drift in [0.06, -0.06] {
                    s.vel = axis.scale(speed).add(outward.scale(drift)).add(Vec3::new(0., -0.15, 0.));
                    let mut c = Controls::idle();
                    super::precision::jump(&s, &m, &mut c);
                    assert_eq!(c.forward, forward);
                    assert!(!c.sprint);
                    let correction = view_vector(c.yaw.unwrap() - 90., 0.).scale(c.strafe as f64);
                    if drift > 0. {
                        assert!(correction.dot(outward) < -0.999);
                    } else {
                        assert_eq!(c.strafe, 0.);
                    }
                }
            }
        }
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
        assert!(!super::precision::bridge(&s, &nav.moves[0], &mut edge, true));
        assert!(edge.sneak && edge.strafe != 0.);
        s.pos = s.pos.add(Vec3::new(-axis.z, 0., axis.x).scale(0.25));
        let mut drift = Controls::idle();
        assert!(!super::precision::bridge(&s, &nav.moves[0], &mut drift, true));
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

fn sky_lane() -> (Sim, NavSettings) {
    let mut w = GridWorld::flat();
    w.ground = 62;
    w.set(p(0, 0).down(), "stone");
    let sim = Sim::new(w, p(0, 0).bottom_center());
    let settings = NavSettings {
        max_fall: 0,
        max_nodes: 40_000,
        scaffold_reserve: 2,
        // Keep the test at one level so search time tests the horizontal
        // route, rather than enumerating all possible towers.
        no_break: vec![Region::new(P::new(-100, 64, -100), P::new(100, 320, 100))],
        ..walk_only_with_place()
    };
    (sim, settings)
}

#[test]
fn sixty_four_scaffolds_in_eight_directions_with_jitter_and_dropped_clicks() {
    for (dx, dz) in [(64, 0), (-64, 0), (0, 64), (0, -64), (32, 32), (32, -32), (-32, 32), (-32, -32)] {
        let (mut sim, settings) = sky_lane();
        sim.give(0, "cobblestone", 7);
        sim.give(10, "cobblestone", 59);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(p(dx, dz)), settings);
        let mut pending: Option<(u64, P, usize)> = None;
        let mut requests = 0;
        let mut ignored = 0;
        for _ in 0..2500 {
            if let Some((due, target, slot)) = pending
                && sim.tick >= due
            {
                assert!(sim.world.block(target).unwrap().is_air());
                sim.world.set(target, "cobblestone");
                let stack = sim.inventory[slot].as_mut().unwrap();
                stack.count -= 1;
                if stack.count == 0 {
                    sim.inventory[slot] = None;
                }
                pending = None;
                sim.placed += 1;
            }
            let s = sim.snapshot();
            let mut c = nav.tick(&s, &sim.world);
            if c.use_click {
                let m = &nav.moves[nav.index];
                assert_eq!(m.kind, MoveKind::Bridge);
                let target = m.place.unwrap();
                assert!(c.sneak);
                assert!(matches!(s.crosshair,Some(crate::snapshot::Crosshair::Block{pos,face})
                    if pos==m.from.down() && pos.offset(face[0],face[1],face[2])==target));
                // Simulate a server that sends inventory and block changes
                // together after a variable delay. Coalesce duplicate clicks.
                c.use_click = false;
                if let Some((_, queued, _)) = pending {
                    assert_eq!(target, queued);
                    ignored += 1;
                } else {
                    requests += 1;
                    if requests % 7 != 0 {
                        let delay = [1, 2, 4, 7, 11, 17][sim.placed as usize % 6];
                        pending = Some((sim.tick + delay, target, sim.selected as usize));
                    }
                }
            }
            sim.apply(&c);
            assert!(sim.on_ground && sim.pos.y >= 63.99, "{dx},{dz} fell at {:?}", sim.pos);
            if !nav.active() {
                break;
            }
        }
        assert_eq!(nav.state, NavState::Arrived, "{dx},{dz} {}", nav.status());
        assert_eq!(nav.blocks_placed, 64);
        assert_eq!(sim.placed, 64);
        assert_eq!(sim.snapshot().count("cobblestone"), 2);
        assert!(ignored > 0 && requests > 64 && pending.is_none());
    }
}

#[test]
fn loses_half_the_supply_stops_at_reserve_then_completes_after_refill() {
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let (mut sim, settings) = sky_lane();
        sim.give(0, "cobblestone", 18);
        let mut nav = Navigator::default();
        let goal = Goal::Block(p(16 * x, 16 * z));
        for replenish in [false, true] {
            if replenish {
                sim.give(0, "cobblestone", 10);
            }
            nav.start(goal.clone(), settings.clone());
            let mut withdrew = false;
            for _ in 0..400 {
                if !replenish && !withdrew && sim.placed >= 2 {
                    sim.inventory[0].as_mut().unwrap().count -= 8;
                    withdrew = true;
                }
                let c = nav.tick(&sim.snapshot(), &sim.world);
                sim.apply(&c);
                assert!(sim.on_ground && sim.pos.y >= 63.99);
                if !nav.active() {
                    break;
                }
            }
            assert_eq!(nav.blocks_placed, 8, "{}", nav.status());
            assert_eq!(sim.snapshot().count("cobblestone"), 2);
            if replenish {
                assert_eq!(nav.state, NavState::Arrived);
            } else {
                assert!(matches!(nav.state, NavState::Failed(_)));
                assert_eq!(sim.snapshot().feet(), p(8 * x, 8 * z));
            }
        }
    }
}

#[test]
fn enclosed_scout_respects_no_break_and_can_climb_out_with_permission() {
    let start = P::new(798, 74, 754);
    for allow_break in [false, true] {
        let mut w = GridWorld::flat();
        w.ground = 76;
        w.set(start, "air");
        w.set(start.up(), "air");
        let mut sim = Sim::new(w, start.bottom_center().add(Vec3::new(0.2, 0., 0.)));
        sim.give(1, "wooden_pickaxe", 1);
        let mut nav = Navigator::default();
        let end = start.offset(2, 2, 0);
        nav.start(Goal::Block(end), NavSettings {
            allow_break, max_fall: 1, allow_water: false, max_fruitless_replans: 3,
            ..walk_only()
        });
        for _ in 0..300 {
            let c = nav.tick(&sim.snapshot(), &sim.world);
            if !allow_break {
                assert!(!c.attack_hold && !c.attack_click);
            }
            sim.apply(&c);
            if !nav.active() { break; }
        }
        if allow_break {
            assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
            assert_eq!(sim.broken, 1);
            assert!(sim.world.block(start.down()).unwrap().standable());
        } else {
            assert!(matches!(nav.state, NavState::Failed(_)));
            assert_eq!(sim.broken, 0);
        }
    }
}

#[test]
fn ascent_cuts_a_tunnel_from_the_wall_edge_without_mining_a_tread() {
    let start = P::new(798, 74, 754);
    let mut w = GridWorld::flat();
    w.ground = 79;
    w.set(start, "air");
    w.set(start.up(), "air");
    let mut sim = Sim::new(w, start.bottom_center().add(Vec3::new(0.2, 0., 0.)));
    sim.give(1, "wooden_pickaxe", 1);
    let mut nav = Navigator::default();
    let end = start.offset(1, 1, 0);
    nav.start(Goal::Block(end), NavSettings { allow_break: true, max_fall: 1, allow_water: false, ..walk_only() });
    for _ in 0..200 {
        let c = nav.tick(&sim.snapshot(), &sim.world);
        sim.apply(&c);
        if !nav.active() { break; }
    }
    assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
    assert_eq!(nav.replans, 1);
    assert_eq!(sim.broken, 3);
    assert!(sim.world.block(start.down()).unwrap().standable());
    assert!(sim.world.block(end.down()).unwrap().standable());
}

// Express each course in forward/right coordinates so every heading runs at
// both origins, including negative cells where truncation differs from floor.
fn movement_courses() -> impl Iterator<Item = impl Fn(i32, i32) -> P> {
    [p(-17, 11), p(13, -19)].into_iter().flat_map(|origin| {
        [(1, 0), (0, 1), (-1, 0), (0, -1)].into_iter().map(move |(dx, dz)| {
            move |forward, right| origin.offset(dx * forward - dz * right, 0, dz * forward + dx * right)
        })
    })
}

fn equipped_walker(start: P, end: P) -> (Sim, Navigator) {
    let mut sim = Sim::new(GridWorld::flat(), start.bottom_center());
    // Both edits would be affordable if a replan lost the movement restrictions.
    sim.give(0, "diamond_pickaxe", 1);
    sim.give(1, "cobblestone", 32);
    let mut nav = Navigator::default();
    nav.start(Goal::Block(end), NavSettings { max_fruitless_replans: 3, ..walk_only() });
    (sim, nav)
}

fn walk_without_edits(sim: &Sim, nav: &mut Navigator) -> crate::snapshot::Controls {
    let c = nav.tick(&sim.snapshot(), &sim.world);
    assert!(!c.attack_hold && !c.attack_click && !c.use_hold && !c.use_click, "{}", nav.status());
    assert!(nav.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()), "{}", nav.status());
    c
}

// Two dry galleries end directly below a solid surface. The optional side
// passage climbs one block every two cells, away from both gallery roofs.
fn stacked_galleries(cell: &impl Fn(i32, i32) -> P, ramp: bool) -> GridWorld {
    let mut world = GridWorld::flat();
    for forward in 0..=26 {
        for depth in [6, 12] {
            let feet = cell(forward, 0).offset(0, -depth, 0);
            world.set(feet, "air");
            world.set(feet.up(), "air");
        }
    }
    if ramp {
        for right in 1..=3 {
            let feet = cell(0, right).offset(0, -12, 0);
            world.set(feet, "air");
            world.set(feet.up(), "air");
        }
        for forward in 0..=24 {
            let feet = cell(forward, 3).offset(0, forward / 2 - 12, 0);
            for y in 0..4 {
                world.set(feet.offset(0, y, 0), "air");
            }
        }
    }
    world
}

#[test]
fn surface_route_climbs_the_side_ramp_instead_of_finishing_in_a_lower_gallery() {
    for cell in movement_courses() {
        let surface = cell(26, 0);
        let start = cell(0, 0).offset(0, -12, 0);
        let deep = surface.offset(0, -12, 0);
        let world = stacked_galleries(&cell, true);
        let ctx = PathContext {
            allow_break: false, allow_place: false, allow_parkour: false, allow_water: false,
            max_fall: 0, ..PathContext::new(&world, &bt)
        };
        let column = plan(&ctx, start, &Goal::Xz { x: surface.x, z: surface.z }, 400);
        let exact = plan(&ctx, start, &Goal::Block(surface), 400);
        assert!(column.complete && exact.complete, "{} / {}", column.summary(), exact.summary());
        assert_eq!(column.end(), Some(deep));
        assert_eq!(exact.end(), Some(surface));
        assert!(exact.moves.iter().any(|m| m.to == cell(12, 3).offset(0, -6, 0)));
        assert_eq!(exact.moves.iter().filter(|m| m.kind == MoveKind::Ascend).count(), 12);
        assert!(exact.moves.iter().all(|m| m.to != deep && m.to != surface.offset(0, -6, 0)));
        assert!(column.moves.iter().chain(&exact.moves).all(|m| m.breaks.is_empty() && m.place.is_none()));
    }
}

#[test]
fn switching_from_xz_to_a_sealed_surface_never_reports_underground_arrival() {
    for cell in movement_courses() {
        let surface = cell(26, 0);
        for depth in [6, 12] {
            let start = cell(0, 0).offset(0, -depth, 0);
            let deep = surface.offset(0, -depth, 0);
            let (mut sim, mut nav) = equipped_walker(start, surface);
            sim.world = stacked_galleries(&cell, false);
            nav.start(Goal::Xz { x: surface.x, z: surface.z }, walk_only());
            for _ in 0..180 {
                let c = walk_without_edits(&sim, &mut nav);
                sim.apply(&c);
                if !nav.active() { break; }
            }
            assert_eq!(nav.state, NavState::Arrived, "deep={deep:?} {}", nav.status());
            assert_eq!(sim.snapshot().feet(), deep);
            nav.start(Goal::Block(surface), walk_only());
            for _ in 0..60 {
                let c = walk_without_edits(&sim, &mut nav);
                sim.apply(&c);
                assert_eq!(sim.snapshot().feet(), deep);
                if !nav.active() { break; }
            }
            assert!(matches!(nav.state, NavState::Failed(_)), "surface={surface:?} {}", nav.status());
            assert_eq!((sim.broken, sim.placed), (0, 0));
        }
    }
}

#[test]
fn new_wall_forces_a_walk_only_detour_in_every_heading() {
    for cell in movement_courses() {
        let end = cell(7, 0);
        let (mut sim, mut nav) = equipped_walker(cell(0, 0), end);
        let first = walk_without_edits(&sim, &mut nav);
        assert!(nav.segment_complete && nav.moves.iter().any(|m| m.to == cell(3, 0)));
        sim.apply(&first);

        // Close the planned crossing while the player is already moving.
        for right in -4..=1 {
            let b = cell(3, right);
            sim.world.set(b, "stone");
            sim.world.set(b.up(), "stone");
        }
        let mut crossed = false;
        for _ in 0..240 {
            let c = walk_without_edits(&sim, &mut nav);
            sim.apply(&c);
            let feet = sim.snapshot().feet();
            // The perpendicular bisector of these cells is the wall's row.
            if feet.manhattan(cell(2, 0)) == feet.manhattan(cell(4, 0)) {
                assert!(!(-4..=1).any(|right| feet == cell(3, right)));
                crossed = true;
            }
            if !nav.active() { break; }
        }
        assert_eq!(nav.state, NavState::Arrived, "end={end:?} {}", nav.status());
        assert_eq!(sim.snapshot().feet(), end);
        assert!(crossed && nav.replans > 1, "end={end:?} {}", nav.status());
        assert_eq!((sim.broken, sim.placed), (0, 0));
    }
}

#[test]
fn repeated_movement_rejection_exhausts_the_walk_only_retry_budget() {
    for cell in movement_courses() {
        let (mut sim, mut nav) = equipped_walker(cell(0, 0), cell(6, 0));
        let mut attempted = false;
        for tick in 0..360 {
            // Reject displacement only. The client still turns before pressing
            // forward, including when the course starts behind the player.
            sim.tick = tick;
            nav.start(Goal::Block(cell(6, 0)), nav.settings.clone());
            let c = walk_without_edits(&sim, &mut nav);
            if let Some(yaw) = c.yaw { sim.yaw = yaw; }
            if let Some(pitch) = c.pitch { sim.pitch = pitch.clamp(-90., 90.); }
            attempted |= c.forward != 0.0 || c.strafe != 0.0;
            if !nav.active() { break; }
        }
        assert!(attempted && nav.replans > 1, "{}", nav.status());
        assert_eq!(nav.state, NavState::Failed("no_progress:blocked_move".into()), "{}", nav.status());
        let idle = walk_without_edits(&sim, &mut nav);
        assert!(!idle.active);
    }
}

#[test]
fn isolated_walker_cannot_bridge_out_after_the_route_disappears() {
    for cell in movement_courses() {
        let start = cell(0, 0);
        let (mut sim, mut nav) = equipped_walker(start, cell(4, 0));
        walk_without_edits(&sim, &mut nav);
        assert!(nav.segment_complete && nav.moves[0].to == cell(1, 0));
        for forward in -1..=1 {
            for right in -1..=1 {
                let b = cell(forward, right);
                if b != start {
                    trench(&mut sim.world, b.x..=b.x, b.z..=b.z);
                }
            }
        }
        sim.tick += 1;
        for _ in 0..60 {
            let c = walk_without_edits(&sim, &mut nav);
            sim.apply(&c);
            assert_eq!(sim.snapshot().feet(), start);
            if !nav.active() { break; }
        }
        assert!(matches!(nav.state, NavState::Failed(_)), "{}", nav.status());
        assert_eq!((sim.broken, sim.placed), (0, 0));
    }
}

#[test]
fn alternating_server_corrections_cannot_renew_a_complete_route_forever() {
    for cell in movement_courses() {
        let (mut sim, mut nav) = equipped_walker(cell(0, 0), cell(7, 0));
        // Both supported positions have the same distance to the goal and a
        // complete route. Each correction lands well outside the other route.
        for tick in 0..10 {
            sim.tick = tick;
            sim.pos = cell(0, if tick % 2 == 0 { -3 } else { 3 }).bottom_center();
            walk_without_edits(&sim, &mut nav);
            assert!(nav.segment_complete, "{}", nav.status());
            if !nav.active() { break; }
        }
        assert_eq!(nav.state, NavState::Failed("no_progress:oscillating".into()), "{}", nav.status());
    }
}

#[test]
fn exhausted_scope_yields_without_world_reads_and_recovers_afterwards() {
    struct Deny;
    impl crate::blocks::BlockView for Deny {
        fn block(&self, _: P) -> Option<BlockInfo> {
            panic!("read after budget exhausted")
        }
    }
    let goal = Goal::Block(p(5, 0));
    super::with_tick_budget(std::time::Duration::ZERO, || {
        let ctx = PathContext::new(&Deny, &bt);
        for _ in 0..3 {
            let r = plan(&ctx, p(0, 0), &goal, 400);
            assert!(!r.complete && r.moves.is_empty() && r.reason == "time_budget");
        }
        super::with_tick_budget(std::time::Duration::from_secs(1), || {
            assert!(!plan(&ctx, p(0, 0), &goal, 400).complete);
        });
    });
    assert!(plan(&PathContext::new(&GridWorld::flat(), &bt), p(0, 0), &goal, 400).complete);
}

#[test]
fn suspended_navigation_brakes_revalidates_and_only_counts_finished_plans() {
    let mut sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    nav.start(Goal::Block(p(5, 0)), walk_only());
    for i in 0..3 {
        sim.tick += 1;
        let c = super::with_tick_budget(std::time::Duration::ZERO, || nav.tick(&sim.snapshot(), &sim.world));
        assert!(c.sneak && c.forward == 0. && !c.attack_hold && !c.use_click);
        assert_eq!(nav.replans, 0);
        assert_eq!(nav.status().b("planning"), Some(true), "slice {i}");
    }
    sim.world.set(p(1, 0), "lava");
    sim.tick += 1;
    nav.tick(&sim.snapshot(), &sim.world);
    assert_eq!(nav.replans, 1);
    assert_eq!(nav.status().b("planning"), Some(false));
    assert!(!nav.moves.iter().any(|m| m.to == p(1, 0)));
    assert_eq!(nav.last_plan.as_ref().unwrap().i("slices"), Some(4));
}

#[test]
fn changing_the_goal_or_cancelling_discards_queued_search() {
    let sim = Sim::new(GridWorld::flat(), p(0, 0).bottom_center());
    let mut nav = Navigator::default();
    let pause = |n: &mut Navigator| {
        super::with_tick_budget(std::time::Duration::ZERO, || n.tick(&sim.snapshot(), &sim.world));
        assert_eq!(n.status().b("planning"), Some(true));
    };
    nav.start(Goal::Block(p(8, 0)), walk_only());
    pause(&mut nav);
    nav.stop();
    assert_eq!(nav.status().b("planning"), Some(false));
    nav.start(Goal::Block(p(8, 0)), walk_only());
    pause(&mut nav);
    nav.start(Goal::Block(p(-4, 0)), walk_only());
    nav.tick(&sim.snapshot(), &sim.world);
    assert_eq!(nav.moves.last().unwrap().to, p(-4, 0));
    assert_eq!(nav.last_plan.as_ref().unwrap().i("slices"), Some(1));
}
