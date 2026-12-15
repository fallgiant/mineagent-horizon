//! Bounded A* with Baritone's partial-path selection: when the goal is not reached within the
//! node budget (or lies past loaded terrain) the best node by `h + g / coefficient` becomes the
//! end of a segment, and the executor re-plans from there.

use super::goals::Goal;
use super::moves::{Move, PathContext};
use crate::geom::BlockPos;
use crate::json::Json;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

#[derive(Clone, Debug)]
pub struct PlanResult {
    pub moves: Vec<Move>,
    /// The goal itself is reached at the end of the path.
    pub complete: bool,
    pub cost: f64,
    pub expanded: usize,
    /// Why planning stopped short (`budget`, `no_path`, `unloaded`...).
    pub reason: &'static str,
}

impl PlanResult {
    pub fn end(&self) -> Option<BlockPos> {
        self.moves.last().map(|m| m.to)
    }
    pub fn summary(&self) -> Json {
        Json::obj()
            .with("moves", self.moves.len())
            .with("complete", self.complete)
            .with("cost", (self.cost * 10.0).round() / 10.0)
            .with("expanded", self.expanded)
            .with("reason", self.reason)
            .with("end", self.end().map(|p| Json::from(p.arr())))
    }
}

#[derive(PartialEq)]
struct Open {
    f: f64,
    g: f64,
    pos: BlockPos,
}
impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        // Min-heap on f, then prefer larger g (deeper) on ties.
        o.f.partial_cmp(&self.f).unwrap_or(Ordering::Equal).then(self.g.partial_cmp(&o.g).unwrap_or(Ordering::Equal))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

struct Node {
    g: f64,
    parent: Option<(BlockPos, Move)>,
}

const COEFFICIENTS: [f64; 7] = [1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 10.0];
/// A partial path must make at least this much straight-line progress (Baritone's MIN_DIST_PATH).
const MIN_DIST: f64 = 5.0;

pub fn plan(ctx: &PathContext, start: BlockPos, goal: &Goal, max_nodes: usize) -> PlanResult {
    let mut open = BinaryHeap::new();
    let mut nodes: HashMap<BlockPos, Node> = HashMap::new();
    let h0 = goal.heuristic(start);
    nodes.insert(start, Node { g: 0.0, parent: None });
    open.push(Open { f: h0, g: 0.0, pos: start });
    let mut best: [(f64, Option<BlockPos>); 7] = [(f64::INFINITY, None); 7];
    let mut expanded = 0usize;
    let mut buf = Vec::with_capacity(32);
    while let Some(Open { g, pos, .. }) = open.pop() {
        let known = nodes.get(&pos).map(|n| n.g).unwrap_or(f64::INFINITY);
        if g > known + 1e-9 {
            continue;
        }
        if goal.is_in_goal(pos) {
            return finish(&nodes, start, pos, true, expanded, "complete");
        }
        expanded += 1;
        if expanded > max_nodes {
            break;
        }
        let h = goal.heuristic(pos);
        let dist = ((pos.dist_sqr(start)) as f64).sqrt();
        for (i, c) in COEFFICIENTS.iter().enumerate() {
            let score = h + g / c;
            if score < best[i].0 && (dist > MIN_DIST || best[i].1.is_none()) {
                best[i] = (score, Some(pos));
            }
        }
        let placed = nodes.get(&pos).and_then(|n| n.parent.as_ref()).and_then(|(_, m)| m.place);
        ctx.neighbours_after(pos, placed, &mut buf);
        for m in buf.drain(..) {
            let ng = g + m.cost;
            let to = m.to;
            if nodes.get(&to).is_none_or(|n| ng + 1e-9 < n.g) {
                nodes.insert(to, Node { g: ng, parent: Some((pos, m)) });
                open.push(Open { f: ng + goal.heuristic(to), g: ng, pos: to });
            }
        }
    }
    let reason = if expanded > max_nodes { "budget" } else { "no_path" };
    for (_, b) in best.iter() {
        if let Some(p) = b {
            if ((p.dist_sqr(start)) as f64).sqrt() > MIN_DIST {
                return finish(&nodes, start, *p, false, expanded, reason);
            }
        }
    }
    // Nothing far enough: still return the best short partial so a stuck bot can move.
    if let Some(p) = best[0].1.filter(|p| *p != start) {
        return finish(&nodes, start, p, false, expanded, reason);
    }
    PlanResult { moves: Vec::new(), complete: false, cost: 0.0, expanded, reason }
}

fn finish(nodes: &HashMap<BlockPos, Node>, start: BlockPos, end: BlockPos, complete: bool, expanded: usize, reason: &'static str) -> PlanResult {
    let mut moves = Vec::new();
    let mut at = end;
    let cost = nodes.get(&end).map(|n| n.g).unwrap_or(0.0);
    while at != start {
        let Some(Node { parent: Some((prev, m)), .. }) = nodes.get(&at) else { break };
        moves.push(m.clone());
        at = *prev;
    }
    moves.reverse();
    PlanResult { moves, complete, cost, expanded, reason }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{break_ticks, BlockInfo};
    use crate::sim::GridWorld as TestWorld;
    use crate::path::moves::MoveKind;

    fn bt(b: &BlockInfo) -> Option<f64> {
        break_ticks(b, "minecraft:diamond_pickaxe").map(|t| t as f64)
    }

    #[test]
    fn walks_flat_ground() {
        let w = TestWorld::flat();
        let ctx = PathContext::new(&w, &bt);
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(10, 64, 0)), 10_000);
        assert!(r.complete);
        assert_eq!(r.end(), Some(BlockPos::new(10, 64, 0)));
        assert!(r.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
    }

    #[test]
    fn climbs_a_step_and_mines_a_wall() {
        let mut w = TestWorld::flat();
        // A wall three high at x=3, z in -5..=5: either mine through or go around.
        for z in -5..=5 {
            for y in 64..67 {
                w.set(BlockPos::new(3, y, z), "minecraft:stone");
            }
        }
        let ctx = PathContext::new(&w, &bt);
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(6, 64, 0)), 20_000);
        assert!(r.complete, "{:?}", r.reason);
        assert!(r.moves.iter().any(|m| !m.breaks.is_empty()), "mines through a long wall");
        let mut no_break = PathContext::new(&w, &bt);
        no_break.allow_break = false;
        no_break.allow_place = false;
        let r2 = plan(&no_break, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(6, 64, 0)), 50_000);
        assert!(r2.complete, "goes around without breaking");
        assert!(r2.moves.iter().all(|m| m.breaks.is_empty()));
    }

    #[test]
    fn parkours_and_bridges_gaps() {
        let mut w = TestWorld::flat();
        // A 2-wide trench, 20 deep, across z: parkour (no breaking/placing).
        for z in -20..=20 {
            for y in 40..64 {
                w.set(BlockPos::new(2, y, z), "minecraft:air");
                w.set(BlockPos::new(3, y, z), "minecraft:air");
            }
        }
        let mut ctx = PathContext::new(&w, &bt);
        ctx.allow_place = false;
        ctx.allow_break = false;
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(6, 64, 0)), 20_000);
        assert!(r.complete);
        assert!(r.moves.iter().any(|m| m.kind == MoveKind::Parkour));
        // A 6-wide chasm cannot be jumped: bridge.
        let mut w2 = TestWorld::flat();
        for x in 2..8 {
            for z in -30..=30 {
                for y in 30..64 {
                    w2.set(BlockPos::new(x, y, z), "minecraft:air");
                }
            }
        }
        let mut ctx2 = PathContext::new(&w2, &bt);
        ctx2.allow_break = false;
        let r2 = plan(&ctx2, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(9, 64, 0)), 50_000);
        assert!(r2.complete, "{}", r2.reason);
        assert!(r2.moves.iter().any(|m| m.kind == MoveKind::Bridge));
    }

    #[test]
    fn pillars_up_and_mines_down() {
        let w = TestWorld::flat();
        let ctx = PathContext::new(&w, &bt);
        let up = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::YLevel(68), 20_000);
        assert!(up.complete);
        assert!(up.moves.iter().all(|m| m.kind == MoveKind::Pillar));
        let down = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::YLevel(60), 20_000);
        assert!(down.complete);
        assert!(down.moves.iter().all(|m| m.kind == MoveKind::Downward));
    }

    #[test]
    fn never_digs_into_lava() {
        let mut w = TestWorld::flat();
        w.set(BlockPos::new(0, 62, 0), "minecraft:lava");
        let mut ctx = PathContext::new(&w, &bt);
        ctx.allow_place = false;
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(0, 63, 0)), 5_000);
        // Breaking (0,63,0) would open onto lava below: refused, and no other way down here.
        assert!(!r.moves.iter().any(|m| m.breaks.contains(&BlockPos::new(0, 63, 0))));
    }

    #[test]
    fn falls_safely_and_into_water() {
        let mut w = TestWorld::flat();
        // A 10-deep pit at x=1 with water at the bottom.
        for y in 54..64 {
            w.set(BlockPos::new(1, y, 0), "minecraft:air");
        }
        w.set(BlockPos::new(1, 54, 0), "minecraft:water[level=0]");
        let mut ctx = PathContext::new(&w, &bt);
        ctx.allow_break = false;
        ctx.allow_place = false;
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(1, 54, 0)), 5_000);
        assert!(r.complete);
        assert_eq!(r.moves[0].kind, MoveKind::Fall);
        // Without water the same drop is refused.
        w.set(BlockPos::new(1, 54, 0), "minecraft:air");
        let ctx2 = PathContext { allow_break: false, allow_place: false, ..PathContext::new(&w, &bt) };
        let r2 = plan(&ctx2, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(1, 54, 0)), 5_000);
        assert!(!r2.complete);
    }

    #[test]
    fn segments_long_paths_beyond_loaded_terrain() {
        let mut w = TestWorld::flat();
        w.limit = 40;
        let ctx = PathContext::new(&w, &bt);
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Xz { x: 1000, z: 0 }, 20_000);
        assert!(!r.complete);
        let end = r.end().unwrap();
        assert!(end.x >= 30, "partial path heads toward the goal: {end:?}");
    }

    #[test]
    fn swims_through_water() {
        let mut w = TestWorld::flat();
        for x in 1..10 {
            for z in -10..=10 {
                w.set(BlockPos::new(x, 63, z), "minecraft:water[level=0]");
                w.set(BlockPos::new(x, 64, z), "minecraft:water[level=0]");
            }
        }
        let ctx = PathContext { allow_break: false, allow_place: false, ..PathContext::new(&w, &bt) };
        let r = plan(&ctx, BlockPos::new(0, 64, 0), &Goal::Block(BlockPos::new(11, 64, 0)), 20_000);
        assert!(r.complete, "{}", r.reason);
        assert!(r.moves.iter().any(|m| m.kind == MoveKind::Swim));
    }
}

