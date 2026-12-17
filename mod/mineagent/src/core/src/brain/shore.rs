//! Surface and swim to a visible dry lip before resuming ground work.
use super::*;
use crate::blocks::Fluid;

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.passable() && !b.dangerous && b.fluid == Fluid::None)
}

pub(super) fn landing(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.dangerous
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && (!b.falls
                || w.block(p.down().down())
                    .is_some_and(|f| f.full() && f.standable()))
    }) && clear(w, p)
        && clear(w, p.up())
        && !s
            .entities
            .iter()
            .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 36.)
}

pub(super) fn bank(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let mut surface = s.feet();
    for _ in 0..10 {
        if !w.block(surface)?.is_water() {
            break;
        }
        surface = surface.up();
    }
    if !clear(w, surface) || !clear(w, surface.up()) {
        return None;
    }
    let mut best = None;
    for i in 0..48 {
        let (dz, dx) = (i as f64 * std::f64::consts::TAU / 48.).sin_cos();
        let mut prev = surface;
        for r in 1..=24 {
            let p = surface.offset(
                (dx * r as f64).round() as i32,
                0,
                (dz * r as f64).round() as i32,
            );
            if p == prev {
                continue;
            }
            if prev.x != p.x
                && prev.z != p.z
                && [
                    BlockPos::new(prev.x, p.y, p.z),
                    BlockPos::new(p.x, p.y, prev.z),
                ]
                .iter()
                .any(|&q| !clear(w, q) || !clear(w, q.up()))
            {
                break;
            }
            prev = p;
            if !clear(w, p) || !clear(w, p.up()) {
                break;
            }
            if w.block(p.down()).is_some_and(|b| b.is_water()) {
                continue;
            }
            if landing(s, w, p) {
                let d = p.dist_sqr(surface);
                if best.is_none_or(|(old, _)| d < old) {
                    best = Some((d, p));
                }
            }
            break;
        }
    }
    best.map(|(_, p)| p)
}

// A horizontal flow under a two-high ceiling pins a jumping swimmer.
// Move one cell against it only when the next column has both a breathing
// space and a verified side exit. Re-evaluate after every movement tick.
fn pocket_exit(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let f = s.feet();
    if !s.in_water || s.in_lava || s.air < s.max_air / 2 || !w.block(f)?.is_water() {
        return None;
    }
    let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    // The feet change cells 0.3 blocks before the whole body clears the
    // old roof. Keep swimming through that boundary against the current.
    let centered = f.bottom_center().sub(s.pos).horizontal_length() < 0.16;
    let open = clear(w, f.up().up());
    if open && centered {
        return None;
    }
    for &(x, z) in if open { &[(0, 0)][..] } else { &dirs[..] } {
        let q = f.offset(x, 0, z);
        if ![q, q.up()]
            .into_iter()
            .all(|p| w.block(p).is_some_and(|b| b.is_water() && !b.dangerous))
            || !clear(w, q.up().up())
            || !w
                .block(q.down())
                .is_some_and(|b| b.full() && b.standable() && !b.unsafe_floor)
        {
            continue;
        }
        if dirs
            .iter()
            .any(|&(dx, dz)| landing(s, w, q.up().offset(dx, 0, dz)))
        {
            return Some(q);
        }
    }
    None
}

pub(super) fn swim(s: &Snapshot, w: &dyn BlockView, at: Option<BlockPos>) -> Controls {
    let mut c = Controls {
        active: true,
        jump: s.in_water || s.eye_in_water,
        ..Controls::idle()
    };
    if at.is_none()
        && let Some(p) = pocket_exit(s, w)
    {
        c.yaw = Some(crate::geom::yaw_of(p.bottom_center().sub(s.pos)));
        c.pitch = Some(0.);
        c.forward = 1.;
        return c;
    }
    if let Some(p) = at.filter(|&q| landing(s, w, q)) {
        let to = p.bottom_center().sub(s.pos);
        if to.horizontal_length() > 0.25 && !s.eye_in_water {
            c.yaw = Some(crate::geom::yaw_of(to));
            c.pitch = Some(0.);
            c.forward = 1.;
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    #[test]
    fn escape_flow_under_ceiling_requires_breath_and_dry_turn() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.2, 0.5));
            let mut s = sim.snapshot();
            s.in_water = true;
            s.on_ground = false;
            let f = s.feet();
            let q = f.offset(x, 0, z);
            let ledge = q.up().offset(-z, 0, x);
            for p in [f, q, q.up()] {
                sim.world.set(p, "water");
            }
            for p in [f.up().up(), ledge.down()] {
                sim.world.set(p, "stone");
            }
            assert!(bank(&s, &sim.world).is_none());
            assert_eq!(pocket_exit(&s, &sim.world), Some(q));
            let mut crossing = s.clone();
            crossing.pos = s.pos.add(Vec3::new(x as f64 * 0.51, 0., z as f64 * 0.51));
            assert_eq!(pocket_exit(&crossing, &sim.world), Some(q));
            crossing.pos = q.bottom_center();
            assert_eq!(pocket_exit(&crossing, &sim.world), None);
            let c = swim(&s, &sim.world, None);
            assert!(c.jump && c.forward > 0. && c.yaw.is_some());
            s.air = 10;
            assert!(pocket_exit(&s, &sim.world).is_none());
            s.air = s.max_air;
            sim.world.set(ledge, "stone");
            assert!(pocket_exit(&s, &sim.world).is_none());
            sim.world.set(ledge, "air");
            sim.world.set(q.up().up(), "stone");
            assert!(pocket_exit(&s, &sim.world).is_none());
        }
    }

    #[test]
    fn surface_before_crossing_and_avoid_a_low_roof() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 61., 0.5));
        for x in -5..=3 {
            for z in -5..=5 {
                for y in 60..=63 {
                    sim.world.set(BlockPos::new(x, y, z), "water");
                }
            }
        }
        let mut s = sim.snapshot();
        s.eye_in_water = true;
        s.in_water = true;
        let p = bank(&s, &sim.world).unwrap();
        assert_eq!(p, BlockPos::new(4, 64, 0));
        let c = swim(&s, &sim.world, Some(p));
        assert!(c.jump && c.forward == 0.);
        s.eye_in_water = false;
        assert!(swim(&s, &sim.world, Some(p)).forward > 0.);
        sim.world.set(p, "lava");
        assert_eq!(swim(&s, &sim.world, Some(p)).forward, 0.);
        sim.world.set(BlockPos::new(0, 65, 0), "stone");
        assert!(bank(&s, &sim.world).is_none());
    }
}
