//! A mineral survey can stop on the roof of a large cave. A target Y
//! alone gives no evidence of a landing, or even a safe first move.
//! Search the supported level shelf for one real stair instead.
use super::*;
use crate::blocks::Fluid;
use crate::path::{Move, MoveKind, cost};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

fn base(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.falls
            && !b.climbable
            && !b.avoid_break
            && !b.unsafe_floor
            && !b.dangerous
            && b.fluid == Fluid::None
            && !b.id.ends_with("_leaves")
    })
}

// Each column is independent of earlier cuts. Clear the head before
// the feet and only then break a tread above a verified lower floor.
fn edge(s: &Snapshot, ctx: &PathContext<'_>, from: BlockPos, to: BlockPos) -> Option<Move> {
    let w = ctx.world;
    let down = to.y < from.y;
    if !base(w, to.down())
        || cave_exposure(s, w, to)
        || s.entities.iter().any(|e| {
            e.alive && (e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(to.center()) < 100.
        })
        || !w
            .block(to.offset(0, if down { 3 } else { 2 }, 0))
            .is_some_and(|b| !b.falls && !b.dangerous && b.fluid == Fluid::None)
    {
        return None;
    }
    let mut breaks = vec![];
    let mut ticks = cost::WALK_ONE_BLOCK;
    for dy in (0..=if down { 2 } else { 1 }).rev() {
        let q = to.offset(0, dy, 0);
        let b = w.block(q)?;
        if b.dangerous || b.unsafe_floor || b.fluid != Fluid::None || !dry_sides(w, q) {
            return None;
        }
        if b.is_air() {
            continue;
        }
        if !matches!(
            b.id.as_str(),
            "stone"
                | "deepslate"
                | "andesite"
                | "diorite"
                | "granite"
                | "tuff"
                | "calcite"
                | "dirt"
                | "grass_block"
        ) || !b.breakable()
            || b.avoid_break
        {
            return None;
        }
        ticks += ctx.clear_cost(q);
        if ticks >= INF {
            return None;
        }
        breaks.push(q);
    }
    if down {
        ticks += cost::fall_ticks(1.);
    }
    Some(Move {
        from,
        to,
        breaks,
        place: None,
        sprint: false,
        cost: ticks,
        kind: if down {
            MoveKind::Descend
        } else {
            MoveKind::Traverse
        },
    })
}

// Charge only cuts still needed on this particular route. The mission
// replaces an ore pick at three uses. Keep one further use so it remains
// eligible for the next vein. The obsidian route cannot borrow a stone
// pick, because only marked diamond surveys use tunnel_pick.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::brain) enum Mineral {
    Iron,
    Diamond,
    Obsidian,
}

struct Budget {
    ore: u32,
    rock: u32,
}

impl Budget {
    fn read(s: &Snapshot, mineral: Mineral) -> Option<Self> {
        if mineral == Mineral::Iron {
            let uses = s
                .inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| {
                    i.count == 1
                        && matches!(
                            i.short(),
                            "stone_pickaxe"
                                | "copper_pickaxe"
                                | "iron_pickaxe"
                                | "diamond_pickaxe"
                                | "netherite_pickaxe"
                        )
                })
                .filter_map(|i| i.durability_left())
                .max()?;
            return Some(Self {
                ore: uses.checked_sub(4)?,
                rock: 0,
            });
        }
        let diamond = mineral == Mineral::Diamond;
        let stocked = || {
            s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|it| it.count == 1)
        };
        let left = stocked()
            .filter(|it| {
                matches!(
                    it.short(),
                    "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe"
                )
            })
            .filter_map(|it| it.durability_left())
            .max()?;
        if left < if diamond { 4 } else { 24 } {
            return None;
        }
        let rock = if diamond && crate::progression::deep_supply::conserve(s) {
            stocked()
                .filter(|it| {
                    it.short() == "stone_pickaxe" && it.plain_pick && it.enchantments.is_empty()
                })
                .map(|it| it.durability_left().unwrap_or(0).saturating_sub(3))
                .sum()
        } else {
            0
        };
        Some(Self {
            ore: left - 4,
            rock,
        })
    }

    fn funds<'a>(&self, w: &dyn BlockView, steps: impl Iterator<Item = &'a Move>) -> bool {
        // Eight cells can require at most seventeen cuts.
        if self.ore >= 17 {
            return true;
        }
        let mut ore = self.ore;
        let mut rock = self.rock;
        for p in steps.flat_map(|m| m.breaks.iter()) {
            let Some(b) = w.block(*p) else {
                return false;
            };
            if b.is_air() {
                continue;
            }
            if rock > 0
                && matches!(
                    b.id.as_str(),
                    "stone" | "deepslate" | "granite" | "andesite" | "diorite" | "tuff" | "calcite"
                )
            {
                rock -= 1;
            } else if ore > 0 {
                ore -= 1;
            } else {
                return false;
            }
        }
        true
    }
}

pub(in crate::brain) fn retain(
    s: &Snapshot,
    w: &dyn BlockView,
    m: &Move,
    mineral: Mineral,
) -> bool {
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    base(w, m.from.down())
        && !(m.breaks.contains(&s.feet().down()) && base(w, s.feet().down()))
        && edge(s, &ctx, m.from, m.to).is_some_and(|now| {
            now.breaks.iter().all(|p| m.breaks.contains(p))
                && (mineral == Mineral::Obsidian
                    || now.breaks.is_empty()
                    || !s.on_ground
                    || Budget::read(s, mineral).is_some_and(|b| b.funds(w, std::iter::once(&now))))
        })
}

pub(in crate::brain) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
    avoid: &[BlockPos],
    mineral: Mineral,
) -> Option<Vec<Move>> {
    search(s, w, recent, avoid, mineral, None)
}

// A resumed survey may have no history at an old fork. Only cross it
// towards a continuous mass of natural rock reaching below the old roof.
pub(in crate::brain) fn across_roof(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
    avoid: &[BlockPos],
    roof: BlockPos,
) -> Option<Vec<Move>> {
    search(s, w, recent, avoid, Mineral::Iron, Some(roof))
}

fn search(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
    avoid: &[BlockPos],
    mineral: Mineral,
    roof: Option<BlockPos>,
) -> Option<Vec<Move>> {
    let depth: i32 = match mineral {
        Mineral::Iron => 18,
        Mineral::Diamond => -52,
        Mineral::Obsidian => -48,
    };
    let f = s.feet();
    if f.y <= depth.max(w.min_y() + 6)
        || !s.integrated
        || !s.in_world
        || s.dead
        || s.screen_open
        || s.menu.is_some()
        || s.creative
        || s.gliding
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.vehicle.is_some()
        || s.food < 12
        || s.health < 12.
        || !base(w, f.down())
        // A nearby mob behind solid rock is common on cave roofs.
        // Test exposure at the start and after every proposed opening.
        || cave_exposure(s, w, f)
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || [f, f.up()]
            .into_iter()
            .any(|p| w.block(p).is_none_or(|b| !b.is_air()))
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 100.
        })
    {
        return None;
    }
    let budget = Budget::read(s, mineral)?;
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    let mut seams = Vec::new();
    if let Some(start) = roof {
        if !(2..=10).contains(&(f.y - start.y)) || !w.block(start.down().down())?.is_air() {
            return None;
        }
        for x in -8i32..=8 {
            let radius = 8 - x.abs();
            for z in -radius..=radius {
                let dest = f.offset(x, 0, z);
                if dest.dist_sqr(f) < 9 || avoid.contains(&dest) {
                    continue;
                }
                if (start.y - 2..=f.y - 2).all(|y| {
                    let p = BlockPos::new(dest.x, y, dest.z);
                    base(w, p)
                        && w.block(p).is_some_and(|b| {
                            matches!(
                                b.id.as_str(),
                                "stone"
                                    | "deepslate"
                                    | "granite"
                                    | "andesite"
                                    | "diorite"
                                    | "tuff"
                                    | "calcite"
                            )
                        })
                }) {
                    seams.push(dest);
                }
            }
        }
        if seams.is_empty() {
            return None;
        }
    }
    let mut queue = BinaryHeap::from([Reverse((0u32, 0usize, f))]);
    let mut paths: Vec<Vec<Move>> = vec![vec![]];
    let mut seen = HashSet::new();
    let mut best: Option<(u32, Vec<Move>)> = None;
    // Eight columns mean at most seventeen cuts. A route may turn on
    // the shelf but cannot descend through the floor of its own approach.
    while let Some(Reverse((ticks, index, at))) = queue.pop() {
        if seen.len() >= 64 || best.as_ref().is_some_and(|(score, _)| *score <= ticks) {
            break;
        }
        if !seen.insert(at) {
            continue;
        }
        for (dx, dz) in AXES {
            let q = at.offset(dx, 0, dz);
            if seen.contains(&q)
                || !seams.is_empty()
                    && !seams.iter().any(|p| {
                        (p.x - q.x).abs() + (p.z - q.z).abs() <= 7 - paths[index].len() as i32
                    })
                || avoid.contains(&q)
                || recent.contains(&q)
                || return_riser(w, at, dx, dz, recent)
                || return_hall(w, at, dx, dz, recent)
            {
                continue;
            }
            if (seams.is_empty() || seams.contains(&q))
                && recent.iter().all(|p| *p == f || p.dist_sqr(q.down()) > 4)
                && let Some(m) = edge(s, &ctx, at, q.down())
            {
                let score = ticks + m.cost.ceil() as u32;
                if best.as_ref().is_none_or(|(old, _)| score < *old)
                    && budget.funds(w, paths[index].iter().chain(std::iter::once(&m)))
                {
                    let mut path = paths[index].clone();
                    path.push(m);
                    best = Some((score, path));
                }
            }
            if paths[index].len() < 7
                && let Some(m) = edge(s, &ctx, at, q)
            {
                let mut path = paths[index].clone();
                queue.push(Reverse((ticks + m.cost.ceil() as u32, paths.len(), q)));
                path.push(m);
                paths.push(path);
            }
        }
    }
    best.map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn ledge() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 84., 0.5));
        sim.give(0, "iron_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        sim.world.set(s.feet().down(), "stone");
        (s, sim.world)
    }

    fn corridor(w: &mut GridWorld, p: BlockPos) {
        for q in [p.down(), p, p.up(), p.up().up()] {
            w.set(q, "stone");
        }
    }

    fn worn(name: &str, uses: u32) -> crate::snapshot::Item {
        let mut pick = crate::snapshot::Item::new(name, 1);
        pick.damage = pick.max_damage - uses;
        pick
    }

    #[test]
    fn iron_approach_uses_a_stone_pick_only_above_the_iron_layer() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=5 {
            corridor(&mut w, f.offset(i, 0, 0));
        }
        w.set(f.offset(5, -2, 0), "stone");
        s.inventory[0] = Some(worn("stone_pickaxe", 54));
        let path = route(&s, &w, &[f], &[], Mineral::Iron).unwrap();
        assert_eq!(path.last().unwrap().to, f.offset(5, -1, 0));
        assert!(route(&s, &w, &[f], &[], Mineral::Diamond).is_none());
        s.inventory[0] = Some(worn("stone_pickaxe", 4));
        assert!(!retain(&s, &w, &path[0], Mineral::Iron));
        assert!(route(&s, &w, &[f], &[], Mineral::Iron).is_none());
        s.inventory[0] = Some(worn("stone_pickaxe", 54));
        s.pos.y = 18.;
        assert!(route(&s, &w, &[], &[], Mineral::Iron).is_none());
    }

    #[test]
    fn stone_backed_shelf_counts_only_eligible_cuts_and_reserves_the_ore_pick() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=6 {
            corridor(&mut w, f.offset(i, 0, 0));
            w.set(f.offset(i, -2, 0), if i == 6 { "stone" } else { "gravel" });
        }
        s.inventory[0] = Some(worn("iron_pickaxe", 9));
        s.inventory[8] = Some(worn("stone_pickaxe", 25));
        s.selected = 8;
        let plan = |s: &Snapshot| route(s, &w, &[f], &[], Mineral::Diamond);
        let path = plan(&s).unwrap();
        assert_eq!(path.iter().map(|m| m.breaks.len()).sum::<usize>(), 13);
        assert!(route(&s, &w, &[f], &[], Mineral::Obsidian).is_none());
        s.food = 15;
        assert!(plan(&s).is_none());
        s.food = 20;
        s.inventory[8].as_mut().unwrap().plain_pick = false;
        assert!(plan(&s).is_none());
        // Five iron cuts and eight stone cuts are exactly sufficient.
        s.inventory[8] = Some(worn("stone_pickaxe", 11));
        assert!(plan(&s).is_some());
        s.inventory[8] = Some(worn("stone_pickaxe", 10));
        assert!(plan(&s).is_none());
        s.inventory[0] = Some(worn("iron_pickaxe", 4));
        assert!(retain(&s, &w, &path[0], Mineral::Diamond));
        s.inventory[8] = None;
        assert!(!retain(&s, &w, &path[0], Mineral::Diamond));
    }

    #[test]
    fn short_shelf_counts_actual_block_edits_instead_of_a_fixed_pick_threshold() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        let q = f.offset(1, 0, 0);
        corridor(&mut w, q);
        w.set(q.down().down(), "stone");
        s.inventory[0] = Some(worn("iron_pickaxe", 7));
        let path = route(&s, &w, &[f], &[], Mineral::Diamond).unwrap();
        assert_eq!(path[0].breaks.len(), 3);
        s.inventory[0] = Some(worn("iron_pickaxe", 6));
        assert!(route(&s, &w, &[f], &[], Mineral::Diamond).is_none());
        for p in [q.down(), q, q.up()] {
            w.set(p, "air");
        }
        s.inventory[0] = Some(worn("iron_pickaxe", 4));
        assert!(
            route(&s, &w, &[f], &[], Mineral::Diamond).unwrap()[0]
                .breaks
                .is_empty()
        );
        s.inventory[0] = Some(worn("iron_pickaxe", 3));
        assert!(route(&s, &w, &[f], &[], Mineral::Diamond).is_none());
    }

    #[test]
    fn shelf_turn_preserves_every_support_and_rechecks_changed_terrain() {
        for (x, z) in AXES {
            let (s, mut w) = ledge();
            let f = s.feet();
            let points: Vec<_> = (1..=4)
                .map(|i| f.offset(i * x, 0, i * z))
                .chain((1..=3).map(|j| f.offset(4 * x - j * z, 0, 4 * z + j * x)))
                .collect();
            for &q in &points {
                corridor(&mut w, q);
            }
            let end = points.last().unwrap().down();
            assert!(route(&s, &w, &[f], &[], Mineral::Diamond).is_none());
            w.set(end.down(), "stone");
            let moves = route(&s, &w, &[f], &[], Mineral::Diamond).unwrap();
            assert_eq!(moves.len(), points.len());
            assert_eq!(moves.last().unwrap().to, end);
            let mut traversed = vec![f.down()];
            for m in &moves {
                assert!(retain(&s, &w, m, Mineral::Diamond));
                assert!(m.place.is_none() && !m.sprint);
                assert!(m.breaks.iter().all(|q| !traversed.contains(q)));
                traversed.push(m.to.down());
            }
            assert!(route(&s, &w, &[f, points[3]], &[], Mineral::Diamond).is_none());
            for (cell, id) in [
                (points[2].down(), "air"),
                (points[2].up(), "gravel"),
                (points[2].offset(-z, 0, x), "water"),
                (points[2], "chest"),
                (points[2], "lava"),
            ] {
                let mut bad = w.clone();
                bad.set(cell, id);
                assert!(
                    !retain(&s, &bad, &moves[2], Mineral::Diamond),
                    "{cell:?} {id}"
                );
                assert!(
                    route(&s, &bad, &[f], &[], Mineral::Diamond).is_none(),
                    "{cell:?} {id}"
                );
            }
            w.set(end.down(), "air");
            assert!(!retain(&s, &w, moves.last().unwrap(), Mineral::Diamond));
        }
    }

    #[test]
    fn a_sealed_creeper_does_not_strand_the_miner_but_an_opening_cancels_the_cut() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=6 {
            corridor(&mut w, f.offset(i, 0, 0));
        }
        w.set(f.offset(6, -2, 0), "stone");
        for i in -2..=8 {
            for y in 0..=3 {
                w.set(f.offset(i, y, 1), "stone");
            }
        }
        s.entities.push(crate::snapshot::EntityInfo {
            alive: true,
            hostile: true,
            kind: "creeper".into(),
            height: 1.7,
            pos: f.offset(3, 0, 4).bottom_center(),
            ..Default::default()
        });
        let moves = route(&s, &w, &[f], &[], Mineral::Diamond).unwrap();
        assert!(retain(&s, &w, &moves[2], Mineral::Diamond));
        for y in 0..=2 {
            w.set(f.offset(3, y, 1), "air");
        }
        assert!(!retain(&s, &w, &moves[2], Mineral::Diamond));
        assert!(route(&s, &w, &[f], &[], Mineral::Diamond).is_none());
    }

    #[test]
    fn shelf_ranking_prefers_real_travel_cost_and_rejects_unsafe_departures() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=4 {
            corridor(&mut w, f.offset(i, 0, 0));
        }
        for i in 1..=6 {
            w.set(f.offset(0, -1, i), "stone");
        }
        for (x, z) in [(4, 0), (0, 6)] {
            w.set(f.offset(x, -2, z), "stone");
        }
        let plan = |s: &Snapshot, avoid: &[BlockPos]| route(s, &w, &[f], avoid, Mineral::Diamond);
        let open = f.offset(0, 0, 1);
        assert_eq!(plan(&s, &[]).unwrap()[0].to, open);
        let cut = f.offset(1, 0, 0);
        assert_eq!(plan(&s, &[open]).unwrap()[0].to, cut);
        assert!(plan(&s, &[open, cut]).is_none());
        s.hurt_time = 2;
        assert!(plan(&s, &[]).is_none());
        s.hurt_time = 0;
        s.inventory[0] = None;
        assert!(plan(&s, &[]).is_none());
    }
}
