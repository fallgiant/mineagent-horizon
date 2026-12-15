//! Minimal support layout. Pour the bottom pair against the natural floor
//! and stack each side directly on its last confirmed block. A single
//! upright with a crosspiece carries the water and supports the lintel.
use super::*;
use std::collections::HashMap;

#[derive(Default, Clone)]
pub(super) struct Layout {
    pub(super) reuse: HashMap<BlockPos, String>,
    pub(super) trim: HashMap<BlockPos, String>,
}
impl Site {
    pub(super) fn light_mould(&self) -> Vec<BlockPos> {
        let mut v = Vec::with_capacity(MIN_BLOCKS as usize);
        for y in 0..3 {
            for x in y..3 {
                v.push(self.p(x, y, 2))
            }
        }
        for y in 0..5 {
            v.push(self.p(2, y, 1))
        }
        for x in [1, 3] {
            v.push(self.p(x, 4, 1))
        }
        for x in [0, 3] {
            v.push(self.p(x, 0, 0))
        }
        for y in 0..2 {
            for x in [2, 1] {
                v.push(self.p(x, y, -2))
            }
        }
        v.push(self.p(1, 0, -3));
        v
    }

    fn layout(&self, w: &dyn BlockView, allow_break: bool) -> Option<Layout> {
        let mut layout = Layout::default();
        let mould = self.light_mould();
        for x in 0..=3 {
            let floor = self.p(x, -1, 0);
            if !natural(w, floor) {
                return None;
            }
        }
        for x in 0..=3 {
            for z in -2..=2 {
                let p = self.p(x, 0, z);
                if !natural(w, p.down()) {
                    return None;
                }
                for y in 0..=5 {
                    let q = p.offset(0, y, 0);
                    let b = w.block(q)?;
                    if b.is_air() {
                        continue;
                    }
                    if mould.contains(&q) && y < 3 && natural(w, q) {
                        layout.reuse.insert(q, b.id);
                        continue;
                    }
                    if allow_break
                        && mould.contains(&q)
                        && y == 0
                        && matches!(b.id.as_str(), "short_grass" | "fern" | "dead_bush")
                        && layout.trim.len() < 3
                    {
                        layout.trim.insert(q, b.id);
                        continue;
                    }
                    return None;
                }
            }
        }
        let step = self.p(1, 0, -3);
        if !natural(w, step.down()) || !air(w, step.up()) || !air(w, step.up().up()) {
            return None;
        }
        if natural(w, step) {
            layout.reuse.insert(step, w.block(step)?.id);
        } else if !air(w, step) {
            return None;
        }
        // No spilling over a farm, chest, camp or build along the two edges.
        for x in [-1, 4] {
            for z in -2..=1 {
                let p = self.p(x, 0, z);
                if !natural(w, p.down()) || !air(w, p.up()) || !(air(w, p) || natural(w, p)) {
                    return None;
                }
            }
        }
        Some(layout)
    }
}
fn natural(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.standable()
            && b.full()
            && !b.falls
            && b.fluid == Fluid::None
            && matches!(
                b.id.as_str(),
                "stone"
                    | "grass_block"
                    | "dirt"
                    | "coarse_dirt"
                    | "andesite"
                    | "granite"
                    | "diorite"
                    | "deepslate"
                    | "sandstone"
                    | "red_sandstone"
                    | "tuff"
                    | "clay"
                    | "podzol"
            )
    })
}

pub(super) fn select(
    s: &Snapshot,
    w: &dyn BlockView,
    bank: BlockPos,
    rear: (i32, i32),
    pool: &[BlockPos],
    allow_break: bool,
    checks: &mut usize,
) -> Option<Site> {
    let (a, b) = rear;
    for distance in [8, 9, 10] {
        // Falling water regains its full horizontal reach. A raised
        // shelf can drain straight through the bank into the remaining
        // lava, even when its edge is eight blocks behind the shore.
        // Prefer another rim or a lower terrace for this open layout.
        for y in [0, -1] {
            for shift in [-1, -2, 0, -3] {
                let base = bank.offset(distance * a + shift * b, y, distance * b - shift * a);
                let mut site = Site {
                    base,
                    bank,
                    rear,
                    pool: pool.to_vec(),
                    compact: false,
                    light: None,
                };
                if let Some(layout) = site.layout(w, allow_break) {
                    if throwaway_count(s) + (layout.reuse.len() as u32) < MIN_BLOCKS {
                        continue;
                    }
                    *checks += 1;
                    site.light = Some(layout);
                    if site.accessible(s, w) {
                        return Some(site);
                    }
                    return None;
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    fn lake() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for x in 2..=6 {
            for z in -2..=2 {
                sim.world.set(BlockPos::new(x, 63, z), "lava")
            }
        }
        for (n, (id, count)) in [
            ("cobblestone", 20),
            ("water_bucket", 1),
            ("bucket", 3),
            ("flint_and_steel", 1),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(n, id, count);
        }
        sim
    }
    #[test]
    fn use_natural_supports_but_reject_disappearing_or_changed_terrain() {
        let mut sim = lake();
        let site = choose(&sim.snapshot(), &sim.world).unwrap();
        let old = site.p(3, 0, 0);
        sim.world.set(old, "grass_block");
        sim.world.set(site.p(1, 0, -3), "dirt");
        sim.give(0, "cobblestone", 18);
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        assert_eq!(plan.i("blocksNeeded"), Some(18));
        let mut r = Speedcast::default();
        let (t, a) = r.start(&s, &sim.world, &plan).unwrap();
        assert_eq!(t, "baritone.build");
        assert_eq!(a.get("cells").unwrap().as_array().unwrap().len(), 18);
        sim.world.set(old, "crafting_table");
        assert!(r.resume(&s, &sim.world).is_none());
    }
    #[test]
    fn trim_only_named_wild_plants_on_a_required_support() {
        let mut sim = lake();
        let s = sim.snapshot();
        let site = choose(&s, &sim.world).unwrap();
        let q = site.p(0, 0, 0);
        sim.world.set(q, "short_grass");
        assert!(site.layout(&sim.world, false).is_none());
        let plan = hint_with_break(&s, &sim.world, true).unwrap();
        let mut r = Speedcast::default();
        assert!(r.start(&s, &sim.world, &plan).is_none());
        let (_, a) = r
            .start(&s, &sim.world, &plan.with("allowBreak", true))
            .unwrap();
        let cells = a.get("cells").unwrap().as_array().unwrap();
        assert_eq!(
            cells
                .iter()
                .filter(|j| j.s("replace") == Some("short_grass"))
                .count(),
            1
        );
        assert!(crate::builder::Builder::start("baritone.build", &a, &s, &sim.world).is_ok());
        for b in [
            "chest",
            "oak_planks",
            "glass",
            "crafting_table",
            "redstone_wire",
            "torch",
            "lava",
            "gravel",
        ] {
            sim.world.set(q, b);
            assert!(site.layout(&sim.world, true).is_none(), "{b}");
        }
    }
    #[test]
    fn avoids_runoff_into_remaining_sources_on_a_raised_shelf() {
        let mut sim = lake();
        for x in -12..=-4 {
            for z in -5..=5 {
                sim.world.set(BlockPos::new(x, 64, z), "stone");
            }
        }
        sim.world.set(BlockPos::new(-4, 65, 0), "andesite");
        let site = choose(&sim.snapshot(), &sim.world).unwrap();
        assert!(site.base.y <= site.bank.y);
        assert_ne!(site.rear, (-1, 0));
    }
    #[test]
    fn four_banks_with_uneven_ground_and_lean_inventory() {
        for (dx, dz) in DIR {
            let mut sim = lake();
            sim.world.blocks.clear();
            for depth in 14..=19 {
                for x in -3..=3 {
                    let p = BlockPos::new(depth * dx + dz * x, 63, depth * dz - dx * x);
                    sim.world.set(p, "lava");
                    sim.world.set(p.down(), "lava");
                }
            }
            for depth in 3..=10 {
                for x in -5..=5 {
                    sim.world.set(
                        BlockPos::new(depth * dx + dz * x, 64, depth * dz - dx * x),
                        "grass_block",
                    );
                }
            }
            let p = approach_bank(&sim.snapshot(), &sim.world);
            // At ground level the intervening rise obscures the pool.
            assert_eq!(p, None);
            sim.pos = BlockPos::new(3 * dx, 65, 3 * dz).bottom_center();
            let bank = approach_bank(&sim.snapshot(), &sim.world).unwrap();
            sim.pos = bank.bottom_center();
            let plan = hint(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(plan.b("lightMould"), Some(true));
            assert!(plan.i("blocksNeeded").unwrap() <= 20);
        }
    }
}
