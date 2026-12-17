//! Return along observed gallery floors when a staircase or dogleg ends blind.
use super::*;

#[derive(Default)]
pub(super) struct Trail {
    floors: Vec<BlockPos>,
    surveyed: Vec<BlockPos>,
    returning: Option<(BlockPos, u64)>,
}

impl Trail {
    // The shared 24-entry visit queue holds only twelve room dispatches.
    // Keep actual survey origins separately: a goal that was never reached
    // is not evidence, and a retraced floor is still a known floor.
    pub(super) fn mark(&mut self, at: BlockPos) {
        if self.surveyed.len() < 192 && !self.surveyed.contains(&at) {
            self.surveyed.push(at);
        }
    }
    pub(super) fn known(&self, p: BlockPos) -> bool {
        self.surveyed
            .iter()
            .any(|q| p.y == q.y && p.dist_sqr(*q) < 9)
    }

    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("treads", self.floors.len())
            .with("surveyed", self.surveyed.len())
            .with("returning", self.returning.map(|(p, _)| p.arr()))
            .with("previous", self.floors.iter().rev().nth(1).map(|p| p.arr()))
    }

    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !s.on_ground || s.in_water || s.in_lava || s.vehicle.is_some() || !s.pos.is_finite() {
            return;
        }
        let f = s.feet();
        if self.returning.is_none() && self.floors.last() == Some(&f) {
            return;
        }
        if let Some((to, tick)) = self.returning {
            if f != to && s.tick >= tick && s.tick - tick < 140 {
                return;
            }
            self.returning = None;
        }
        if Endgame::room_cue(w, f) != Some(1) || w.block(f).is_none_or(|b| b.id.ends_with("_door"))
        {
            return;
        }
        // Erase loops only on a confirmed arrival. A route request may be
        // cut short by a closing door, a moving mob or a combat interruption.
        if let Some(i) = self.floors.iter().position(|&p| p == f) {
            self.floors.truncate(i + 1);
        } else {
            if self.floors.len() == 64 {
                self.floors.remove(0);
            }
            self.floors.push(f);
        }
    }

    pub(super) fn back(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if let Some((_, tick)) = self.returning {
            if s.tick >= tick && s.tick - tick < 140 {
                return None;
            }
            self.returning = None;
        }
        // Try an older tile first. A closed door or changed terrain can
        // make the near-side threshold the farthest safe stop.
        let end = self.floors.len() - usize::from(self.floors.last() == Some(&f));
        for i in [12, 8, 5, 3, 2, 1] {
            if i >= end && i != 12 {
                continue;
            }
            let Some(&to) = self.floors[..end].get(end.saturating_sub(i)) else {
                continue;
            };
            if f.dist_sqr(to) > 16 * 16 || Endgame::room_cue(w, to) != Some(1) {
                continue;
            }
            if let Some((tool, args)) = checked_leg(s, w, to, false, |route| {
                route.moves.len() <= 18
                    && route.moves.iter().all(|m| {
                        !s.entities.iter().any(|e| {
                            e.alive
                                && (e.hostile || e.targeting_me || e.fuse_lit)
                                && e.pos.distance_sqr(m.to.center()) < 16.
                        })
                    })
            }) {
                self.returning = Some((to, s.tick));
                return Some((tool, args.with("galleryReturn", true)));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;
    #[test]
    fn survey_memory_outlives_the_shared_queue_but_not_on_other_floors() {
        let mut trail = Trail::default();
        let first = BlockPos::new(0, 64, 0);
        for i in 0..40 {
            trail.mark(first.offset(4 * i, 0, 0));
        }
        assert!(trail.known(first.offset(1, 0, 1)));
        assert!(!trail.known(first.offset(0, 2, 0)));
        assert!(!trail.known(first.offset(0, 0, 4)));
    }

    #[test]
    fn uphill_dead_end_returns_only_on_verified_treads() {
        let mut w = GridWorld::flat();
        let mut s = Snapshot::default();
        s.on_ground = true;
        let mut trail = Trail::default();
        let start = BlockPos::new(0, 64, 0);
        for dx in 0..=6 {
            let f = start.offset(dx, dx, 0);
            for dy in 0..=dx {
                w.set(start.offset(dx, dy - 1, 0), "stone_bricks");
            }
            s.pos = f.bottom_center();
            trail.observe(&s, &w);
        }
        assert_eq!(trail.floors.len(), 7);
        let (_, step) = trail.back(&s, &w).unwrap();
        assert_eq!((step.i("x"), step.i("y")), (Some(0), Some(64)));
        for k in [
            "allowWater",
            "allowBreak",
            "allowPlace",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(step.b(k), Some(false));
        }
        assert!(trail.back(&s, &w).is_none());
        assert_eq!(trail.floors.len(), 7);
        s.pos = start.bottom_center();
        trail.observe(&s, &w);
        assert!(trail.back(&s, &w).is_none());
        assert_eq!(trail.floors, vec![start]);
    }
    #[test]
    fn blind_slab_spiral_descends_to_the_seen_corner() {
        let mut w = GridWorld::flat();
        let start = BlockPos::new(0, 64, 0);
        w.set(start.down(), "stone_bricks");
        for x in -1..=3 {
            for z in -1..=3 {
                for dy in 0..=5 {
                    w.set(start.offset(x, dy, z), "stone_bricks");
                }
            }
        }
        let mut s = Snapshot {
            on_ground: true,
            ..Default::default()
        };
        let mut trail = Trail::default();
        for (x, z, y, slab) in [
            (0, 0, 0, false),
            (0, 1, 1, true),
            (0, 2, 1, false),
            (1, 2, 2, true),
            (2, 2, 2, false),
        ] {
            let f = start.offset(x, y, z);
            if slab {
                w.set(f.down(), "smooth_stone_slab[type=bottom]");
            }
            for dy in 0..=3 {
                w.set(f.offset(0, dy, 0), "air");
            }
            if !slab {
                s.pos = f.bottom_center();
                trail.observe(&s, &w);
            }
        }
        assert_eq!(trail.floors.len(), 3);
        let (_, args) = trail.back(&s, &w).unwrap();
        assert_eq!(
            (args.i("x"), args.i("y"), args.i("z")),
            (Some(0), Some(64), Some(0))
        );
    }

    #[test]
    fn changed_or_unwitnessed_floor_cannot_authorize_a_return() {
        let mut w = GridWorld::flat();
        let mut s = Snapshot::default();
        s.on_ground = true;
        let mut trail = Trail::default();
        let start = BlockPos::new(0, 64, 0);
        w.set(start.down(), "stone_bricks");
        s.pos = start.offset(3, 0, 0).bottom_center();
        assert!(trail.back(&s, &w).is_none());
        s.pos = start.bottom_center();
        trail.observe(&s, &w);
        s.pos = start.offset(3, 0, 0).bottom_center();
        w.set(start, "water");
        assert!(trail.back(&s, &w).is_none());
    }
}
