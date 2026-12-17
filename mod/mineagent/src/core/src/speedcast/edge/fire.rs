//! A fire over the grass may go out by itself. Only observe it from the
//! rear bank. A projected clear cell is never passed to the live controller.
use super::*;

const LIMIT: u64 = 100;

struct Extinguished<'a>(&'a dyn BlockView, BlockPos);
impl BlockView for Extinguished<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        if p == self.1 {
            Some(crate::blocks::classify("air"))
        } else {
            self.0.block(p)
        }
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
}

pub(in crate::speedcast) struct Watch {
    rim: Rim,
    fire: BlockPos,
    since: u64,
    trim: Vec<(BlockPos, &'static str)>,
}

impl Watch {
    fn safe_rear(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let f = self.rim.p(1, 1, -2);
        if s.feet() != f
            || s.eye_in_water
            || s.damage_taken > 0.
            || s.food < 16
            || s.gliding
            || !self.rim.dry(w, 1, -2)
            || !s.vel.is_finite()
            || s.pos.add(s.vel.horizontal().scale(2.5)).block() != f
        {
            return false;
        }
        // Never idle if a second flame appears beside us or at the lip.
        for x in 0..4 {
            for z in -3..=-1 {
                for y in 1..=2 {
                    let p = self.rim.p(x, y, z);
                    if p != self.fire && w.block(p).is_none_or(|b| b.dangerous || b.is_lava()) {
                        return false;
                    }
                }
            }
        }
        true
    }

    pub(in crate::speedcast) fn new(s: &Snapshot, w: &dyn BlockView) -> Option<Self> {
        kit(s, false)?;
        for (dx, dz) in DIR {
            let rim = Rim {
                origin: s.feet().offset(2 * dx - dz, -1, 2 * dz + dx),
                inward: (dx, dz),
            };
            if !source(w, rim.p(1, 0, 0), false) {
                continue;
            }
            for x in 0..4 {
                let fire = rim.p(x, 2, -1);
                if !w.block(fire).is_some_and(|b| b.id == "fire") || plant(w, fire.down()).is_none()
                {
                    continue;
                }
                let mut watch = Self {
                    rim,
                    fire,
                    since: s.tick,
                    trim: Vec::new(),
                };
                if watch.safe_rear(s, w)
                    && let Some(plan) = rim.plan(s, &Extinguished(w, fire))
                {
                    watch.trim = plan.trim;
                    return Some(watch);
                }
            }
        }
        None
    }

    pub(in crate::speedcast) fn hint(&self) -> Json {
        Json::obj()
            .with("kind", "speedcast")
            .with("waitForShoreFire", self.fire.arr())
            .with("base", self.rim.origin.arr())
            .with("observedAt", self.rim.p(1, 1, -1).arr())
            .with("limitTicks", LIMIT)
    }

    pub(in crate::speedcast) fn report(&self, status: &str) -> Json {
        self.hint().with("status", status).with("since", self.since)
    }

    // Err ends the attempt. Ok(None) can only result in a passive observation.
    pub(in crate::speedcast) fn poll(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Result<Option<Run>, &'static str> {
        if s.tick
            .checked_sub(self.since)
            .is_none_or(|age| age >= LIMIT)
        {
            return Err("shoreFireTimeout");
        }
        if kit(s, false).is_none() || !self.safe_rear(s, w) {
            return Err("shoreFireUnsafe");
        }
        if w.block(self.fire).is_some_and(|b| b.id == "fire") {
            return Ok(None);
        }
        // A burnt plant can disappear. Never accept a new trim, new rim or
        // changed support just because the old flame is no longer visible.
        let actual = self.rim.plan(s, w).ok_or("shoreFireChanged")?;
        if !actual.trim.iter().all(|p| self.trim.contains(p)) {
            return Err("shoreFireChanged");
        }
        let plug = material(s).ok_or("shoreFireChanged")?;
        Ok(Some(Run::from_inspection(s, actual, plug)))
    }
}
