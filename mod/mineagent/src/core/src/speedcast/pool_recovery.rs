//! A distant, personally witnessed lava surface may be worth a second
//! viewpoint after retreat. Only ordinary dry waypoints leave this module.
use super::*;
use crate::path::{Move, MoveKind};

pub(super) struct Pool {
    seed: BlockPos,
    tick: u64,
    left: u8,
    attempts: u8,
    previous: Option<BlockPos>,
}

impl Pool {
    pub(super) fn remember(slot: &mut Option<Self>, s: &Snapshot, seed: BlockPos) {
        // Repeated observations of the same shore cannot replenish the
        // allowance or extend its lifetime on each planning handoff.
        if !s.integrated
            || slot.as_ref().is_some_and(|old| {
                old.seed.dist_sqr(seed) <= 16 * 16 && s.tick.saturating_sub(old.tick) < 1800
            })
        {
            return;
        }
        *slot = Some(Self {
            seed,
            tick: s.tick,
            left: 3,
            attempts: 0,
            previous: None,
        });
    }

    fn recent(&self, s: &Snapshot) -> bool {
        s.tick.checked_sub(self.tick).is_some_and(|age| age <= 600)
            && s.feet().dist_sqr(self.seed) <= 80 * 80
            && eligible_glance(s)
    }

    pub(super) fn visible_again(&self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        (self.recent(s)
            && source(w, self.seed, false)
            && air(w, self.seed.up())
            && (visible(s, w, self.seed) || far_surface(s, w, self.seed)))
        .then_some(self.seed)
    }

    pub(super) fn waypoint(&mut self, s: &Snapshot, w: &Survey<'_>) -> Option<BlockPos> {
        if !self.recent(s)
            || self.left == 0
            || self.attempts >= 6
            || s.tick <= self.tick
            || s.count("diamond_pickaxe") + s.count("netherite_pickaxe") == 0
            || s.count("water_bucket") == 0
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 16. * 16.
            })
        {
            return None;
        }
        if visible(s, w, self.seed) && !source(w, self.seed, false) {
            self.left = 0;
            return None;
        }
        let f = s.feet();
        let range = |p: BlockPos| {
            p.bottom_center()
                .sub(self.seed.bottom_center())
                .horizontal_length()
        };
        if range(f) < 16. || self.previous.is_some_and(|p| range(f) > range(p) + 3.) {
            return None;
        }
        self.attempts += 1;
        // Preserve room for subsequent visibility checks on failure.
        let budget = w
            .limit
            .saturating_sub(w.seen.borrow().len() + 3000)
            .min(1024);
        let view = Survey::new(w, budget);
        let mut ctx = PathContext::new(&view, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_water = false;
        ctx.max_fall = 1;
        let valid = |m: &Move| {
            matches!(
                m.kind,
                MoveKind::Traverse | MoveKind::Descend | MoveKind::Ascend
            ) && m.breaks.is_empty()
                && m.place.is_none()
        };
        let safe = |p: BlockPos| {
            solid(&view, p.down())
                && air(&view, p)
                && air(&view, p.up())
                && !s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(p.center()) < 16. * 16.
                })
                && DIR.iter().all(|&(a, b)| {
                    let side = p.offset(a, 0, b);
                    [side.down(), side, side.up()].into_iter().all(|q| {
                        view.block(q)
                            .is_some_and(|v| !v.dangerous && v.fluid == Fluid::None)
                    }) && (solid(&view, side.down())
                        || air(&view, side.down()) && solid(&view, side.down().down()))
                })
        };
        if !safe(f) {
            return None;
        }
        let mut from = f;
        let mut forward = Vec::new();
        let mut reverse = Vec::new();
        for _ in 0..12 {
            ctx.neighbours(from, &mut forward);
            forward.sort_by_key(|m| m.to.dist_sqr(self.seed));
            let Some(m) = forward.iter().find(|m| {
                if !valid(m)
                    || range(m.to) >= range(from)
                    || range(m.to) < 9.
                    || !safe(m.to)
                    || occupied(s, m.to)
                {
                    return false;
                }
                ctx.neighbours(m.to, &mut reverse);
                reverse.iter().any(|rev| rev.to == from && valid(rev))
            }) else {
                break;
            };
            from = m.to;
        }
        if range(f) - range(from) < 5.
            || view.denied.get()
            || self.previous.is_some_and(|p| range(from) + 3. > range(p))
        {
            return None;
        }
        self.left -= 1;
        self.previous = Some(from);
        Some(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn fixture() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.tick = 100;
        (s, sim.world)
    }

    #[test]
    fn failed_visible_cooling_route_survives_a_retreat_but_occluded_lava_never_arms_it() {
        for (a, b) in DIR {
            let (mut s, mut w) = fixture();
            let at = |n: i32, q: i32| BlockPos::new(a * n + b * q, 63, b * n - a * q);
            for n in 22..=28 {
                for q in -3..=3 {
                    w.set(at(n, q), "lava");
                }
            }
            for q in -64..=64 {
                for n in 14..=17 {
                    w.set(at(n, q), "water");
                }
            }
            let mut hidden = w.clone();
            for q in -4..=4 {
                for dy in 1..=3 {
                    hidden.set(at(6, q).offset(0, dy, 0), "stone");
                }
            }
            let mut policy = Speedcast::default();
            assert!(policy.survey_mining_bank(&s, &hidden, false).is_none());
            assert!(policy.survey.pool.is_none());
            assert!(policy.survey_mining_bank(&s, &w, false).is_none());
            assert!(policy.survey.pool.is_some(), "{:?}", policy.lava_report());
            s.pos = at(-8, 0).up().bottom_center();
            s.tick += 65;
            s.entities.push(EntityInfo {
                alive: true,
                hostile: true,
                pos: at(6, 0).up().bottom_center(),
                ..Default::default()
            });
            assert!(policy.survey_mining_bank(&s, &hidden, false).is_none());
            s.entities.clear();
            s.tick += 30;
            let p = policy.survey_mining_bank(&s, &hidden, false).unwrap();
            assert!(p.dist_sqr(at(25, 0)) < s.feet().dist_sqr(at(25, 0)));
            assert!(p.dist_sqr(s.feet()) <= 144);
            let report = policy.lava_report();
            assert_eq!(report.s("outcome"), Some("reacquire_pool"));
            assert!(report.get("bank").unwrap().is_null());
            assert!(report.i("reads").unwrap() <= LIMIT as i64);
            s.tick += 1;
            assert!(
                policy.survey_mining_bank(&s, &hidden, false).is_none(),
                "no replay of stalled leg"
            );
            s.pos = p.bottom_center();
            s.tick += 70;
            for q in -64..=64 {
                for n in 14..=17 {
                    w.set(at(n, q), "stone");
                }
            }
            let bank = policy.survey_mining_bank(&s, &w, false).unwrap();
            assert!(policy.survey.pool.is_none());
            s.pos = bank.bottom_center();
            assert_eq!(
                crate::portal::casting_hint(&s, &w).unwrap().s("operation"),
                Some("cool_pool")
            );
        }
    }

    #[test]
    fn remembered_bearing_is_bounded_and_never_authorizes_a_cut_or_fluid_crossing() {
        let (mut s, mut w) = fixture();
        let mut slot = None;
        let seed = BlockPos::new(60, 63, 0);
        w.set(seed, "lava");
        Pool::remember(&mut slot, &s, seed);
        s.tick += 10;
        for (q, id) in [
            (BlockPos::new(4, 63, 0), "lava"),
            (BlockPos::new(3, 64, 0), "stone"),
            (BlockPos::new(4, 63, 1), "water"),
        ] {
            let mut blocked = w.clone();
            blocked.set(q, id);
            blocked.set(q.up(), id);
            assert!(
                slot.as_mut()
                    .unwrap()
                    .waypoint(&s, &Survey::new(&blocked, LIMIT))
                    .is_none()
            );
        }
        for i in 1..=3 {
            let p = slot
                .as_mut()
                .unwrap()
                .waypoint(&s, &Survey::new(&w, LIMIT))
                .unwrap();
            assert_eq!(p, BlockPos::new(12 * i, 64, 0));
            s.pos = p.bottom_center();
            s.tick += 40;
            Pool::remember(&mut slot, &s, seed);
        }
        assert!(
            slot.as_mut()
                .unwrap()
                .waypoint(&s, &Survey::new(&w, LIMIT))
                .is_none()
        );
        s.tick = 701;
        assert!(!slot.as_ref().unwrap().recent(&s));
    }
}
