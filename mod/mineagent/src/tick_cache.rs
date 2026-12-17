//! A single immutable brain pass can ask for the same foot, head and
//! support cells thousands of times. Keep only loaded states. The host may
//! change between callbacks, including while the simulation tick is paused.
use mineagent_core::geom::BlockPos;
use std::cell::Cell;

const SLOTS: usize = 16 * 16 * 16;

pub(super) struct TickCache<T: Copy> {
    entries: Box<[Cell<Option<(u32, BlockPos, T)>>]>,
    generation: u32,
}

impl<T: Copy> Default for TickCache<T> {
    fn default() -> Self {
        Self {
            entries: vec![Cell::new(None); SLOTS].into_boxed_slice(),
            generation: 0,
        }
    }
}

impl<T: Copy> TickCache<T> {
    /// Call once per callback, independent of game time or world identity.
    pub(super) fn begin(&mut self) -> &Self {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.entries.fill(Cell::new(None));
        }
        self
    }

    #[inline]
    pub(super) fn read(&self, p: BlockPos, fetch: impl FnOnce() -> Option<T>) -> Option<T> {
        // One slot per cell within any 16³ neighborhood, including across
        // chunk boundaries. Distant collisions evict, never alias.
        let i = (p.x & 15) | ((p.z & 15) << 4) | ((p.y & 15) << 8);
        let slot = &self.entries[i as usize];
        if let Some((generation, key, state)) = slot.get()
            && generation == self.generation
            && key == p
        {
            return Some(state);
        }
        let state = fetch()?;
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
        for q in [p.offset(16, 0, 0), p.offset(0, 16, 0), p.offset(0, 0, -16)] {
            assert_eq!(view.read(q, || Some(9)), Some(9));
            assert_eq!(view.read(p, || Some(7)), Some(7));
        }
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
