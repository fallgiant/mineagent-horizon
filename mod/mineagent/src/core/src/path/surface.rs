//! Optional scouting shortcuts. A missed jump must leave a dry route
//! back out in single-block steps. Normal navigation and explicitly planned jumps use the
//! general movement rules instead.
use super::{Move, MoveKind};
use crate::{
    blocks::{BlockInfo, BlockView, Fluid},
    snapshot::Snapshot,
};

pub(crate) fn ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.on_ground
        && s.feet().y >= 48
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.damage_taken == 0.
        && s.hurt_time == 0
        && s.health >= 16.
        && s.food >= 16
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
}

pub(super) fn stable(b: &BlockInfo) -> bool {
    b.standable()
        && b.collision == 1.
        && b.fluid == Fluid::None
        && !b.falls
        && !b.id.ends_with("_leaves")
        && !matches!(
            b.id.as_str(),
            "slime_block" | "ice" | "blue_ice" | "packed_ice" | "soul_sand" | "honey_block"
        )
}

pub(super) fn open(b: &BlockInfo) -> bool {
    b.passable()
        && b.fluid == Fluid::None
        && !b.unsafe_floor
        && (b.is_air()
            || matches!(
                b.id.as_str(),
                "short_grass" | "tall_grass" | "fern" | "large_fern"
            ))
}

// Called during search and again before takeoff, never in mid-flight.
pub(super) fn clear(w: &dyn BlockView, m: &Move, max_fall: i32) -> bool {
    let x = m.to.x - m.from.x;
    let z = m.to.z - m.from.z;
    let width = x.abs() + z.abs();
    if m.kind != MoveKind::Parkour
        || !m.sprint
        || m.to.y != m.from.y
        || m.from.y < 48
        || (x != 0 && z != 0)
        || !(2..=3).contains(&width)
    {
        return false;
    }
    let (dx, dz) = (x.signum(), z.signum());
    // At most five rows with two shoulders each. Validate the entire
    // footprint before checking if a slip can be recovered without edits.
    let mut depths = [0_i32; 15];
    for i in 0..=width + 1 {
        let center = m.from.offset(i * dx, 0, i * dz);
        let gap = i > 0 && i < width;
        for side in [0, -1, 1] {
            let p = center.offset(side * dz, 0, -side * dx);
            let mut depth = 0;
            loop {
                let Some(b) = w.block(p.offset(0, -1 - depth, 0)) else {
                    return false;
                };
                if stable(&b) {
                    break;
                }
                if !open(&b) || depth >= max_fall.min(2) {
                    return false;
                }
                depth += 1;
            }
            if side == 0 && gap != (depth > 0) {
                return false;
            }
            depths[(3 * i + side + 1) as usize] = depth;
            let height = if side == 0 { 4 } else { 3 };
            if !(0..height).all(|h| w.block(p.offset(0, h, 0)).is_some_and(|b| open(&b))) {
                return false;
            }
        }
    }
    // Flood back from either bank, never relying on diagonal corner cuts,
    // digging a stair or any cells outside the inspected strip.
    let len = ((width + 2) * 3) as usize;
    let mut queue = [0usize; 15];
    let start = (3 * width + 1) as usize;
    queue[0] = start;
    // A slip may return to takeoff even if the two banks are disconnected.
    queue[1] = 1;
    let mut seen = (1u16 << start) | (1u16 << 1);
    let (mut head, mut tail) = (0, 2);
    while head < tail {
        let i = queue[head];
        head += 1;
        for j in [i.wrapping_sub(3), i + 3, i.wrapping_sub(1), i + 1] {
            if j >= len
                || seen & (1 << j) != 0
                || (i % 3).abs_diff(j % 3) > 1
                || depths[i].abs_diff(depths[j]) > 1
            {
                continue;
            }
            seen |= 1 << j;
            queue[tail] = j;
            tail += 1;
        }
    }
    tail == len
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::{BlockPos, Vec3},
        path::{
            Goal, PathContext,
            executor::{NavSettings, Navigator},
            plan,
        },
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn ditch(x: i32, z: i32, distance: i32) -> (GridWorld, BlockPos, BlockPos) {
        let mut w = GridWorld::flat();
        let origin = BlockPos::new(0, 64, 0);
        for i in 1..distance {
            for side in -6..=6 {
                w.set(origin.offset(x * i - z * side, -1, z * i + x * side), "air");
            }
        }
        (w, origin, origin.offset(x * distance, 0, z * distance))
    }
    fn context(w: &GridWorld) -> PathContext<'_> {
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_place = false;
        ctx.allow_break = false;
        ctx.allow_water = false;
        ctx.max_fall = 1;
        ctx.surface_parkour = true;
        ctx
    }

    #[test]
    fn short_dry_trenches_are_faster_by_jump_in_each_direction() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for distance in [2, 3] {
                let (w, origin, end) = ditch(x, z, distance);
                let mut ctx = context(&w);
                let fast = plan(&ctx, origin, &Goal::Block(end), 256);
                assert!(
                    fast.complete
                        && fast.moves.len() == 1
                        && fast.moves[0].kind == MoveKind::Parkour,
                    "{}",
                    fast.summary()
                );
                ctx.allow_parkour = false;
                let slow = plan(&ctx, origin, &Goal::Block(end), 256);
                assert!(slow.complete && slow.cost > fast.cost, "{}", slow.summary());
            }
        }
    }

    #[test]
    fn no_jump_over_unknown_deep_or_wet_cells_or_onto_bad_footing() {
        let (mut w, origin, end) = ditch(1, 0, 3);
        let jump = plan(&context(&w), origin, &Goal::Block(end), 256).moves[0].clone();
        assert_eq!(jump.kind, MoveKind::Parkour);
        for (x, y, z, id) in [
            (1, -2, 0, "air"),
            (2, -2, 0, "magma_block"),
            (2, -1, 0, "water"),
            (1, -1, 1, "lava"),
            (0, -1, 0, "ice"),
            (3, -1, 0, "sand"),
            (4, -1, 0, "air"),
            (2, 3, 0, "stone"),
            (3, 1, 1, "cactus"),
        ] {
            let mut changed = w.clone();
            changed.set(origin.offset(x, y, z), id);
            assert!(!context(&changed).valid_step(&jump), "{id} {x} {y} {z}");
        }
        w.limit = 3;
        assert!(!context(&w).valid_step(&jump));
        let (w, start, goal) = ditch(1, 0, 4);
        assert!(
            plan(&context(&w), start, &Goal::Block(goal), 256)
                .moves
                .iter()
                .all(|m| m.kind != MoveKind::Parkour)
        );
    }

    #[test]
    fn grassy_dip_needs_a_verified_stair_out_and_permission() {
        let (mut w, origin, end) = ditch(1, 0, 3);
        for side in -1..=1 {
            w.set(origin.offset(1, -2, side), "air");
            w.set(origin.offset(1, -1, side), "tall_grass");
            w.set(origin.offset(1, 0, side), "tall_grass");
            w.set(origin.offset(3, 0, side), "short_grass");
        }
        let mut ctx = context(&w);
        ctx.max_fall = 2;
        let route = plan(&ctx, origin, &Goal::Block(end), 256);
        assert!(
            route.complete && route.moves.len() == 1,
            "{}",
            route.summary()
        );
        let jump = &route.moves[0];
        assert_eq!(jump.kind, MoveKind::Parkour);
        assert!(!context(&w).valid_step(jump));
        for side in -1..=1 {
            w.set(origin.offset(2, -2, side), "air");
        }
        let mut blocked = context(&w);
        blocked.max_fall = 2;
        assert!(!blocked.valid_step(jump));
        assert!(
            plan(&blocked, origin, &Goal::Block(end), 256)
                .moves
                .iter()
                .all(
                    |m| (m.from != origin || m.kind != MoveKind::Parkour) && m.from.y - m.to.y <= 1
                )
        );
    }

    #[test]
    fn new_threat_before_takeoff_forces_a_ground_route() {
        let (w, origin, end) = ditch(1, 0, 3);
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        sim.give(38, "iron_chestplate", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut nav = Navigator::default();
        nav.start(
            Goal::Block(end),
            NavSettings {
                surface_parkour: true,
                allow_place: false,
                allow_break: false,
                allow_water: false,
                max_fall: 1,
                ..Default::default()
            },
        );
        nav.tick(&s, &sim.world);
        assert_eq!(nav.moves[0].kind, MoveKind::Parkour);
        s.entities.push(EntityInfo {
            kind: "zombie".into(),
            alive: true,
            hostile: true,
            pos: origin.offset(0, 0, 8).bottom_center(),
            ..Default::default()
        });
        s.tick += 1;
        assert!(!nav.tick(&s, &sim.world).jump);
        assert_eq!(nav.last_reason.as_deref(), Some("terrain_changed"));
        assert!(nav.moves.iter().all(|m| m.kind != MoveKind::Parkour));
    }
}
