//! Short visual surveys on campaign decisions only. A distant sample is a
//! lead, never a block interaction or permission to enter a fluid.
use super::*;
use crate::{
    blocks::BlockInfo,
    path::{Goal, PathContext, plan},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
};

const RADIUS: i32 = 32;
const LIMIT: usize = 12_000;

// JNI level queries can dwarf path planning. Cache reads for this one
// decision only, and treat anything beyond the budget as unknown terrain.
struct Survey<'a> {
    world: &'a dyn BlockView,
    seen: RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
}
impl BlockView for Survey<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if let Some(b) = self.seen.borrow().get(&p) {
            return b.clone();
        }
        if self.seen.borrow().len() >= LIMIT {
            return None;
        }
        let b = self.world.block(p);
        self.seen.borrow_mut().insert(p, b.clone());
        b
    }
    fn min_y(&self) -> i32 {
        self.world.min_y()
    }
    fn max_y(&self) -> i32 {
        self.world.max_y()
    }
}

// Follow the visible terrain surface instead of probing layers underneath
// roofs. Local water or lava may be slightly above or below the player.
fn surface(w: &dyn BlockView, mut p: BlockPos) -> Option<BlockPos> {
    if w.block(p)?.is_air() {
        for _ in 0..6 {
            p = p.down();
            if !w.block(p)?.is_air() {
                return Some(p);
            }
        }
    } else {
        for _ in 0..5 {
            if w.block(p.up())?.is_air() {
                return Some(p);
            }
            p = p.up();
        }
    }
    None
}

fn visible(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let at = p.bottom_center().add(Vec3::new(0., 0.88, 0.));
    let eye = s.eye();
    if eye.y <= at.y {
        return false;
    }
    crate::combat::line_of_sight(w, eye, at)
}
fn clean_bank(s: &Snapshot, w: &dyn BlockView, p: BlockPos, d: (i32, i32)) -> bool {
    let back = p.offset(d.0, 0, d.1);
    if ![p, back].into_iter().all(|q| {
        solid(w, q.down())
            && air(w, q)
            && air(w, q.up())
            && air(w, q.up().up())
            && (q == s.feet() || !occupied(s, q))
    }) {
        return false;
    }
    if s.entities
        .iter()
        .any(|e| e.alive && e.hostile && e.pos.distance(p.bottom_center()) < 7.)
    {
        return false;
    }
    // Avoid a single-block spit bounded by lava, unstable material or fire.
    [-1, 1].into_iter().all(|n| {
        let side = p.offset(n * d.1, 0, -n * d.0);
        solid(w, side.down())
            && w.block(side)
                .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
    })
}

fn dry_route(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_place = false;
    ctx.allow_break = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    let path = plan(&ctx, s.feet(), &Goal::Block(p), 360);
    path.complete
        && path.moves.len() <= 44
        && path.moves.iter().all(|m| {
            solid(w, m.to.down())
                && !s
                    .entities
                    .iter()
                    .any(|e| e.alive && e.hostile && e.pos.distance(m.to.bottom_center()) < 5.)
                && DIR.iter().all(|&(dx, dz)| {
                    w.block(m.to.offset(dx, 0, dz))
                        .is_some_and(|b| !b.dangerous && !b.is_lava())
                })
        })
}

// The SDK exposes no numeric light map. A visible flame is useful as a
// bearing, but never sufficient evidence on its own (e.g. burning trees).
fn leads(s: &Snapshot, w: &dyn BlockView, water: bool) -> Vec<BlockPos> {
    let f = s.feet();
    let mut fluids = vec![];
    let mut fire = vec![];
    for dx in (-RADIUS..=RADIUS).step_by(2) {
        for dz in (-RADIUS..=RADIUS).step_by(2) {
            if dx * dx + dz * dz > RADIUS * RADIUS {
                continue;
            }
            let Some(p) = surface(w, f.offset(dx, -1, dz)) else {
                continue;
            };
            if source(w, p, water) {
                fluids.push(p);
            } else if !water
                && fire.len() < 8
                && w.block(p).is_some_and(|b| b.id == "fire")
                && visible(s, w, p)
            {
                fire.push(p)
            }
        }
    }
    for p in fire {
        for x in -3..=3 {
            for z in -3..=3 {
                let q = p.offset(x, -1, z);
                if source(w, q, water) && air(w, q.up()) {
                    fluids.push(q)
                }
            }
        }
    }
    fluids.sort_by_key(|p| p.dist_sqr(f));
    fluids.dedup();
    fluids
}

pub(crate) fn approach_bank(s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
    if !safe(s) || s.screen_open || !s.on_ground || s.in_water || s.count("bucket") == 0 {
        return None;
    }
    let water = s.count("water_bucket") == 0;
    let w = &Survey {
        world,
        seen: RefCell::new(HashMap::new()),
    };
    let mut tried = HashSet::new();
    let mut banks: Vec<Bank> = vec![];
    let mut regions = 0;
    for seed in leads(s, w, water).into_iter().take(96) {
        if tried.contains(&seed) || !visible(s, w, seed) {
            continue;
        }
        if regions == 5 {
            break;
        }
        let mut queue = VecDeque::from([seed]);
        let mut candidates = vec![];
        let mut size = 0;
        while let Some(p) = queue.pop_front() {
            if size >= 96
                || !tried.insert(p)
                || !source(w, p, water)
                || !air(w, p.up())
                || !air(w, p.offset(0, 2, 0))
                || !air(w, p.offset(0, 3, 0))
                || !air(w, p.offset(0, 4, 0))
            {
                continue;
            }
            size += 1;
            for (a, b) in DIR {
                let q = p.offset(a, 0, b);
                if source(w, q, water) {
                    queue.push_back(q);
                    continue;
                }
                let bank = q.up();
                if clean_bank(s, w, bank, (a, b)) {
                    let cost = s.feet().dist_sqr(bank) + 4 * i64::from((s.feet().y - bank.y).abs());
                    candidates.push((cost, bank, (a, b)));
                }
            }
        }
        if water || size >= 10 {
            regions += 1;
            // Try at least one bank per pool before more expensive alternate
            // routes. A nearby ravine should not consume the whole search.
            candidates.sort_by_key(|v| v.0);
            // The nearest six cells can all lie on one unusable slope.
            // Try another side before repeating a failed orientation.
            if !water {
                let mut faces = HashSet::new();
                let mut alternate = vec![];
                candidates.retain(|&v| {
                    if faces.insert(v.2) {
                        true
                    } else {
                        alternate.push(v);
                        false
                    }
                });
                candidates.extend(alternate);
            }
            for (rank, (cost, p, d)) in candidates.into_iter().take(6).enumerate() {
                banks.push((cost + rank as i64 * 2048, p, d));
            }
        }
    }
    banks.sort_by_key(|v| v.0);
    if banks.first().is_some_and(|v| v.1 == s.feet()) {
        return None;
    }
    if water {
        return banks
            .into_iter()
            .take(5)
            .map(|v| v.1)
            .find(|&p| dry_route(s, w, p));
    }
    banks.into_iter().take(6).find_map(|bank| {
        if !dry_route(s, w, bank.1) {
            return None;
        }
        site_from_banks(s, w, vec![bank], false).map(|site| site.bank)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };
    fn prep() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (i, (id, n)) in [
            ("bucket", 1),
            ("water_bucket", 1),
            ("cobblestone", 40),
            ("flint_and_steel", 1),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(i, id, n)
        }
        sim
    }
    fn pond(w: &mut GridWorld, d: (i32, i32), range: i32, id: &str) {
        for z in range..range + 5 {
            for x in -2..=2 {
                w.set(BlockPos::new(d.0 * z + d.1 * x, 63, d.1 * z - d.0 * x), id);
            }
        }
    }
    #[test]
    fn distant_cardinal_banks_lead_to_the_local_casting_planner() {
        for d in DIR {
            for range in [12, 19, 26] {
                let mut sim = prep();
                pond(&mut sim.world, d, range, "lava");
                let p = approach_bank(&sim.snapshot(), &sim.world)
                    .unwrap_or_else(|| panic!("{d:?} at {range}"));
                assert_eq!(p, BlockPos::new(d.0 * (range - 1), 64, d.1 * (range - 1)));
                sim.pos = p.bottom_center();
                assert!(approach_bank(&sim.snapshot(), &sim.world).is_none());
                assert_eq!(
                    hint(&sim.snapshot(), &sim.world).unwrap().s("kind"),
                    Some("speedcast")
                );
            }
        }
    }
    #[test]
    fn empty_buckets_prioritize_water_and_prepared_ones_lava() {
        let mut sim = prep();
        pond(&mut sim.world, (1, 0), 14, "water");
        pond(&mut sim.world, (0, 1), 18, "lava");
        sim.give(1, "bucket", 1);
        assert_eq!(
            approach_bank(&sim.snapshot(), &sim.world),
            Some(BlockPos::new(13, 64, 0))
        );
        sim.give(1, "water_bucket", 1);
        assert_eq!(
            approach_bank(&sim.snapshot(), &sim.world),
            Some(BlockPos::new(0, 64, 17))
        );
    }
    #[test]
    fn no_scan_through_walls_roofs_or_unloaded_chunks() {
        for case in [
            "wall",
            "low_roof",
            "unloaded",
            "distant",
            "fire_only",
            "flowing",
        ] {
            let mut sim = prep();
            pond(
                &mut sim.world,
                (1, 0),
                if case == "distant" { 42 } else { 16 },
                if case == "flowing" {
                    "lava[level=3]"
                } else {
                    "lava"
                },
            );
            match case {
                "wall" => {
                    for z in -8..=8 {
                        for y in 64..=67 {
                            sim.world.set(BlockPos::new(7, y, z), "stone")
                        }
                    }
                }
                "low_roof" => {
                    for z in -2..=2 {
                        for x in 16..=20 {
                            sim.world.set(BlockPos::new(x, 66, z), "stone")
                        }
                    }
                }
                "unloaded" => sim.world.limit = 12,
                "fire_only" => {
                    sim.world.blocks.clear();
                    sim.world.set(BlockPos::new(12, 64, 0), "fire")
                }
                _ => (),
            }
            assert_eq!(approach_bank(&sim.snapshot(), &sim.world), None, "{case}");
        }
    }
    #[test]
    fn rejects_unsafe_or_obstructed_edges_and_finds_a_second_pool() {
        for case in ["threat", "ravine", "cramped", "magma", "tiny"] {
            let mut sim = prep();
            pond(&mut sim.world, (1, 0), 12, "lava");
            match case {
                "threat" => sim.entities.push(EntityInfo {
                    alive: true,
                    hostile: true,
                    pos: Vec3::new(14.5, 64., 0.5),
                    ..Default::default()
                }),
                "ravine" => {
                    for z in -40..=40 {
                        for y in 54..64 {
                            sim.world.set(BlockPos::new(6, y, z), "air")
                        }
                    }
                }
                "cramped" => {
                    for z in -10..=10 {
                        for x in 3..=27 {
                            sim.world.set(BlockPos::new(x, 67, z), "stone")
                        }
                    }
                }
                "magma" => {
                    for z in -4..=4 {
                        for x in 10..=18 {
                            let p = BlockPos::new(x, 63, z);
                            if !source(&sim.world, p, false) {
                                sim.world.set(p, "magma_block")
                            }
                        }
                    }
                }
                _ => {
                    sim.world.blocks.clear();
                    sim.world.set(BlockPos::new(12, 63, 0), "lava")
                }
            }
            assert_eq!(approach_bank(&sim.snapshot(), &sim.world), None, "{case}");
            pond(&mut sim.world, (-1, 0), 22, "lava");
            assert_eq!(
                approach_bank(&sim.snapshot(), &sim.world),
                Some(BlockPos::new(-21, 64, 0)),
                "{case}"
            );
        }
    }

    #[test]
    fn survey_stops_at_a_fixed_number_of_reads() {
        use std::cell::Cell;
        struct Counting(Cell<usize>);
        impl BlockView for Counting {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.0.set(self.0.get() + 1);
                Some(crate::blocks::classify(if p.y <= 63 {
                    "water"
                } else {
                    "air"
                }))
            }
        }
        let world = Counting(Cell::new(0));
        let mut sim = prep();
        sim.give(1, "bucket", 1);
        assert!(approach_bank(&sim.snapshot(), &world).is_none());
        assert!(world.0.get() <= LIMIT);
    }
}
