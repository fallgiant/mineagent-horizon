//! Short, verified surface crossings between empty pastures and fresh ground.
use super::*;
use crate::blocks::Fluid;

#[derive(Default)]
pub(super) struct Channel {
    path: Vec<BlockPos>,
    expires: u64,
    again: u64,
}

fn ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.creative
        && !s.dead
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        && s.health >= 14.
        && s.food >= 7
        && !s.on_fire
        && !s.in_lava
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && s.air >= s.max_air * 3 / 4
        && s.pos.is_finite()
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.using_item
        && !s.screen_open
        && s.menu.is_none()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.fuse_lit || e.targeting_me)
                    && e.pos.distance_sqr(s.pos) < 256.
        })
}

fn water(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }))
        && [p, p.up()]
            .into_iter()
            .all(|q| w.block(q).is_some_and(|b| b.is_air()))
        && w.block(p.down().down()).is_some_and(|b| {
            !b.dangerous
                && !b.unsafe_floor
                && (b.full()
                    || b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }))
        })
}

impl Channel {
    pub(super) fn start(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        past: &std::collections::VecDeque<(BlockPos, u64)>,
    ) -> Option<BlockPos> {
        if !ready(s)
            || !s.on_ground
            || s.in_water
            || s.eye_in_water
            || s.tick < self.again
            || past.len() < 5
            || !super::shore::landing(s, w, s.feet())
        {
            return None;
        }
        let f = s.feet();
        for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut route = vec![f];
            let mut wet = 0;
            for i in 1..=32 {
                let p = f.offset(x * i, 0, z * i);
                if water(w, p) {
                    wet += 1;
                    route.push(p);
                    continue;
                }
                if !super::shore::landing(s, w, p) {
                    break;
                }
                route.push(p);
                if wet == 0 {
                    if i >= 5 {
                        break;
                    }
                    continue;
                }
                if wet < 3
                    || past.iter().any(|(q, _)| q.dist_sqr(p) < 121)
                    || !(1..=3).all(|n| super::shore::landing(s, w, p.offset(n * x, 0, n * z)))
                    || !(0..=3).any(|n| {
                        w.block(p.offset(n * x, -1, n * z)).is_some_and(|b| {
                            matches!(b.id.as_str(), "grass_block" | "podzol" | "dirt")
                        })
                    })
                    || s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.fuse_lit || e.targeting_me)
                            && route.iter().any(|q| q.center().distance_sqr(e.pos) < 144.)
                    })
                {
                    break;
                }
                self.path = route;
                self.expires = s.tick + 360;
                self.again = s.tick + 1200;
                return Some(p);
            }
        }
        None
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let end = *self.path.last()?;
        let here = self
            .path
            .iter()
            .position(|p| p.x == s.feet().x && p.z == s.feet().z);
        if s.tick >= self.expires
            || !ready(s)
            || (s.pos.y - end.y as f64).abs() > 1.8
            || here.is_none()
            || !super::shore::landing(s, w, end)
            || s.on_ground && s.feet() == end && !s.in_water
            || self.path[here.unwrap_or(0)..]
                .iter()
                .any(|&p| !water(w, p) && !super::shore::landing(s, w, p))
        {
            self.path.clear();
            return None;
        }
        Some(super::shore::swim(s, w, Some(end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn empty_herd_crossing_rechecks_headroom_and_the_opposite_lip() {
        for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let mut s = sim.snapshot();
            s.integrated = true;
            let f = s.feet();
            let w = &mut sim.world;
            let past = (0..6)
                .map(|j| (f.offset(-j * x, 0, -j * z), j as u64))
                .collect();
            for i in 2..=15 {
                w.set(f.offset(i * x, -1, i * z), "water");
            }
            let mut c = Channel::default();
            let end = f.offset(16 * x, 0, 16 * z);
            w.set(end.down(), "grass_block");
            assert_eq!(c.start(&s, w, &past), Some(end));
            assert!(c.tick(&s, w).unwrap().forward > 0.);
            s.pos = f.offset(6 * x, 0, 6 * z).bottom_center();
            s.in_water = true;
            s.on_ground = false;
            assert!(c.tick(&s, w).unwrap().jump);
            w.set(f.offset(11 * x, 1, 11 * z), "stone");
            assert!(c.tick(&s, w).is_none());
            w.set(f.offset(11 * x, 1, 11 * z), "air");
            assert!(c.tick(&s, w).is_none());
            s.in_water = false;
            s.on_ground = true;
            s.pos = f.bottom_center();
            w.set(end.down(), "magma_block");
            assert_eq!(Channel::default().start(&s, w, &past), None);
        }
    }
}
