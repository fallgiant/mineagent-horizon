//! A single immutable brain pass can ask for the same foot, head and
//! support cells thousands of times. Keep only loaded states. The host may
//! change between callbacks, including while the simulation tick is paused.
use mineagent_core::geom::BlockPos;
use std::cell::Cell;

// Preserve a complete 16-high vertical window while keeping opposite
// sides of a 16-block survey ring from evicting each other on every pass.
const SLOTS: usize = 32 * 32 * 16;

#[derive(Default)]
struct Counters {
    hits: Cell<u64>,
    fetches: Cell<u64>,
    unknown: Cell<u64>,
    evictions: Cell<u64>,
}

pub(super) struct TickCache<T: Copy> {
    entries: Box<[Cell<Option<(u32, BlockPos, T)>>]>,
    generation: u32,
    counts: Counters,
}

impl<T: Copy> Default for TickCache<T> {
    fn default() -> Self {
        Self {
            entries: vec![Cell::new(None); SLOTS].into_boxed_slice(),
            generation: 0,
            counts: Counters::default(),
        }
    }
}

impl<T: Copy> TickCache<T> {
    /// Call once per callback, independent of game time or world identity.
    pub(super) fn begin(&mut self) -> &Self {
        self.counts = Counters::default();
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.entries.fill(Cell::new(None));
        }
        self
    }

    // Build JSON only for a peak or overrun. No timestamps, allocation
    // or synchronization on individual block reads.
    pub(super) fn report(&self) -> mineagent_core::Json {
        mineagent_core::Json::obj()
            .with("hits", self.counts.hits.get())
            .with("fetches", self.counts.fetches.get())
            .with("unknown", self.counts.unknown.get())
            .with("evictions", self.counts.evictions.get())
    }

    #[inline]
    pub(super) fn read(&self, p: BlockPos, fetch: impl FnOnce() -> Option<T>) -> Option<T> {
        let i = (p.x & 31) | ((p.z & 31) << 5) | ((p.y & 15) << 10);
        let slot = &self.entries[i as usize];
        let mut occupied = false;
        if let Some((generation, key, state)) = slot.get()
            && generation == self.generation
        {
            if key == p {
                self.counts.hits.set(self.counts.hits.get() + 1);
                return Some(state);
            }
            occupied = true;
        }
        self.counts.fetches.set(self.counts.fetches.get() + 1);
        let Some(state) = fetch() else {
            self.counts.unknown.set(self.counts.unknown.get() + 1);
            return None;
        };
        if occupied {
            self.counts.evictions.set(self.counts.evictions.get() + 1);
        }
        slot.set(Some((self.generation, p, state)));
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_progression_and_route_probes_read_each_loaded_cell_once() {
        let mut cache = TickCache::default();
        let view = cache.begin();
        let mut probes = 0;
        let mut reads = 0;
        let origin = BlockPos::new(-17, 64, -1);
        let mut query = |p: BlockPos| {
            probes += 1;
            let state = view.read(p, || {
                reads += 1;
                Some((p.x, p.y, p.z))
            });
            assert_eq!(state, Some((p.x, p.y, p.z)));
        };
        for y in -6..=6 {
            for z in -6..=6 {
                for x in -6..=6 {
                    query(origin.offset(x, y, z));
                }
            }
        }
        // Re-check the same terrain from each side, as a navigator does
        // while considering branch candidates around a mining stance.
        for x in -5..=5 {
            for z in -5..=5 {
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    for dy in -1..=1 {
                        query(origin.offset(x + dx, dy, z + dz));
                    }
                }
            }
        }
        assert_eq!(probes, 3649);
        assert_eq!(reads, 2197);
    }

    #[test]
    fn collisions_and_unknowns_never_infer_a_state() {
        let mut cache = TickCache::default();
        let view = cache.begin();
        let p = BlockPos::new(-1, -32, 16);
        assert_eq!(view.read(p, || None), None);
        assert_eq!(view.read(p, || Some(7)), Some(7));
        for q in [p.offset(32, 0, 0), p.offset(0, 16, 0), p.offset(0, 0, -32)] {
            assert_eq!(view.read(q, || Some(9)), Some(9));
            assert_eq!(view.read(p, || Some(7)), Some(7));
        }
    }

    #[test]
    fn broad_survey_and_return_share_loaded_states_for_one_pass_only() {
        let mut cache = TickCache::default();
        let view = cache.begin();
        let p = BlockPos::new(-8, 71, -8);
        for _ in 0..3 {
            for x in -15..=15 {
                for z in -15..=15 {
                    for y in -1..=1 {
                        let q = p.offset(x, y, z);
                        assert_eq!(view.read(q, || Some(q)), Some(q));
                    }
                }
            }
        }
        let report = view.report();
        assert_eq!(report.i("fetches"), Some(2883));
        assert_eq!(report.i("hits"), Some(5766));
        assert_eq!(report.i("evictions"), Some(0));
        let collision = p.offset(32, 0, 0);
        assert_eq!(view.read(collision, || None), None);
        assert_eq!(
            view.read(p, || panic!("unloaded cell evicted a known state")),
            Some(p)
        );
        assert_eq!(view.read(collision, || Some(collision)), Some(collision));
        let report = view.report();
        assert_eq!(report.i("unknown"), Some(1));
        assert_eq!(report.i("fetches"), Some(2885));
        assert_eq!(report.i("evictions"), Some(1));
        let new_view = cache.begin();
        for name in ["hits", "fetches", "unknown", "evictions"] {
            assert_eq!(new_view.report().i(name), Some(0));
        }
        assert_eq!(new_view.read(p, || None), None);
    }

    #[test]
    fn replacement_unload_and_generation_wrap_discard_every_old_prediction() {
        let mut cache = TickCache::default();
        let p = BlockPos::new(0, 64, 0);
        assert_eq!(cache.begin().read(p, || Some(1)), Some(1));
        assert_eq!(cache.begin().read(p, || Some(2)), Some(2));
        assert_eq!(cache.begin().read(p, || None), None);
        cache.generation = 0;
        assert_eq!(cache.read(p, || Some(3)), Some(3));
        cache.generation = u32::MAX;
        assert_eq!(cache.begin().read(p, || Some(4)), Some(4));
    }
}
