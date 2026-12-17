//! Optional scouting shortcuts. A missed jump must leave a dry one-step
//! climb back out. Normal navigation and explicitly planned jumps use the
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

fn stable(b: &BlockInfo) -> bool {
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

// Called during search and again before takeoff, never in mid-flight.
pub(super) fn clear(w: &dyn BlockView, m: &Move) -> bool {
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
    for i in 0..=width + 1 {
        let center = m.from.offset(i * dx, 0, i * dz);
        let gap = i > 0 && i < width;
        for side in [0, -1, 1] {
            let p = center.offset(side * dz, 0, -side * dx);
            let Some(b) = w.block(p.down()) else {
                return false;
            };
            if side == 0 && gap != b.is_air() {
                return false;
            }
            if b.is_air() {
                if !w.block(p.down().down()).is_some_and(|v| stable(&v)) {
                    return false;
                }
            } else if !stable(&b) {
                return false;
            }
            let height = if side == 0 { 4 } else { 3 };
            if !(0..height).all(|h| w.block(p.offset(0, h, 0)).is_some_and(|b| b.is_air())) {
                return false;
            }
        }
    }
    true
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
