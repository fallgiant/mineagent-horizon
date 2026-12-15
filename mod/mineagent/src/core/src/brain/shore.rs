//! Surface and swim to a visible dry lip before resuming ground work.
use super::*;
use crate::blocks::Fluid;

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.passable() && !b.dangerous && b.fluid == Fluid::None)
}

fn landing(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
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

pub(super) fn swim(s: &Snapshot, w: &dyn BlockView, at: Option<BlockPos>) -> Controls {
    let mut c = Controls {
        active: true,
        jump: s.in_water || s.eye_in_water,
        ..Controls::idle()
    };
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
