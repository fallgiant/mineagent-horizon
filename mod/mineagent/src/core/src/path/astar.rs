//! Bounded A* with Baritone's partial-path selection: when the goal is not reached within the
//! node budget (or lies past loaded terrain) the best node by `h + g / coefficient` becomes the
//! end of a segment, and the executor re-plans from there.

use super::goals::Goal;
use super::policy::{Policy, SearchWorld};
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
            .with("jumps", self.moves.iter().filter(|m| m.kind == super::MoveKind::Parkour).count())
            .with("climbs", self.moves.iter().filter(|m| m.kind == super::MoveKind::Climb).count())
            .with("pillars", self.moves.iter().filter(|m| m.kind == super::MoveKind::Pillar).count())
            .with("complete", self.complete)
            .with("scaffoldPath", self.moves.iter().filter_map(|m| m.place.map(|p| p.arr())).take(64).collect::<Vec<_>>())
            .with("scaffolds", self.moves.iter().filter(|m| m.place.is_some()).count())
            .with("digCells", self.moves.iter().map(|m| m.breaks.len()).sum::<usize>())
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
    index: usize,
}
impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        // Min-heap on f, then prefer larger g (deeper) on ties.
        o.f.partial_cmp(&self.f).unwrap_or(Ordering::Equal).then(self.g.partial_cmp(&o.g).unwrap_or(Ordering::Equal)).then(o.index.cmp(&self.index))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

// Keep alternative arrivals when the cheaper route uses more resources.
// Immutable parent indices avoid a later relaxation rewriting the history of
// a descendant that was planned with a different scaffold or air budget.
struct Node {
    pos: BlockPos,
    g: f64,
    parent: Option<(usize, Move)>,
    placed: u32,
    breath: i32,
    dominated: bool,
}

const COEFFICIENTS: [f64; 7] = [1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 10.0];
const MIN_DIST_SQR: i64 = 25;

pub fn plan(ctx: &PathContext, start: BlockPos, goal: &Goal, max_nodes: usize) -> PlanResult {
    plan_with(ctx, start, goal, max_nodes, &Policy::default())
}

pub(super) fn plan_with(
    ctx: &PathContext,
    start: BlockPos,
    goal: &Goal,
    max_nodes: usize,
    policy: &Policy,
) -> PlanResult {
    if goal.is_in_goal(start) {
        return PlanResult {
            moves: Vec::new(),
            complete: true,
            cost: 0.,
            expanded: 0,
            reason: "complete",
        };
    }
    super::budget::measure(|deadline| {
        if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            return PlanResult {
                moves: Vec::new(),
                complete: false,
                cost: 0.,
                expanded: 0,
                reason: "time_budget",
            };
        }
        let mut search = Search::new(start, goal, policy);
        search
            .advance(ctx, goal, max_nodes, policy, || {
                deadline.is_some_and(|d| std::time::Instant::now() >= d)
            })
            .unwrap_or_else(|| search.partial(goal, "time_budget"))
    })
}

// Preserve only owned frontier data between slices. Terrain reads, tool costs
// and policy borrow the current snapshot anew, and the executor validates
// every selected step against the live world before acting.
pub(super) struct Search {
    open: BinaryHeap<Open>,
    labels: HashMap<BlockPos, Vec<usize>>,
    nodes: Vec<Node>,
    best: [(f64, Option<usize>); COEFFICIENTS.len()],
    short: (f64, Option<usize>),
    pub expanded: usize,
}

impl Search {
    pub fn new(start: BlockPos, goal: &Goal, policy: &Policy) -> Self {
        let mut open = BinaryHeap::new();
        let mut labels: HashMap<BlockPos, Vec<usize>> = HashMap::new();
        let h0 = goal.heuristic(start);
        let nodes = vec![Node {
            pos: start,
            g: 0.0,
            parent: None,
            placed: 0,
            breath: policy.breath.map_or(0, |(b, _)| b),
            dominated: false,
        }];
        labels.insert(start, vec![0]);
        open.push(Open {
            f: h0,
            g: 0.0,
            index: 0,
        });

        Self {
            open,
            labels,
            nodes,
            best: [(h0, None); COEFFICIENTS.len()],
            short: (h0, None),
            expanded: 0,
        }
    }

    pub fn advance(
        &mut self,
        ctx: &PathContext,
        goal: &Goal,
        max_nodes: usize,
        policy: &Policy,
        mut expired: impl FnMut() -> bool,
    ) -> Option<PlanResult> {
        let Self {
            open,
            labels,
            nodes,
            best,
            short,
            expanded,
        } = self;
        let start = nodes[0].pos;
        let world = SearchWorld {
            source: ctx.world,
            cells: Default::default(),
        };
        let ctx = PathContext {
            world: &world,
            ..ctx.clone()
        };
        let mut buf = Vec::with_capacity(32);
        let mut reason = "no_path";
        while !open.is_empty() {
            // Yield *before* removing a node. No partially expanded node or
            // borrowed host world escapes the current tick.
            if expired() {
                return None;
            }
            let Open { g, index, .. } = open.pop().unwrap();
            let node = &nodes[index];
            if node.dominated {
                continue;
            }
            let pos = node.pos;
            if goal.is_in_goal(pos) {
                return Some(finish(nodes, index, true, *expanded, "complete"));
            }
            let h = goal.heuristic(pos);
            if pos.dist_sqr(start) > MIN_DIST_SQR {
                for (i, c) in COEFFICIENTS.iter().enumerate() {
                    let score = h + g / c;
                    if score < best[i].0 {
                        best[i] = (score, Some(index));
                    }
                }
            } else if h < short.0 {
                *short = (h, Some(index));
            }
            if *expanded >= max_nodes {
                reason = "budget";
                break;
            }
            *expanded += 1;
            let support = node.parent.as_ref().and_then(|(_, m)| m.place);
            // Alternating perpendicular supports let the player cut across
            // the inside of each corner while keeping a clickable side face.
            let last_bridge = node
                .parent
                .as_ref()
                .and_then(|(_, m)| (m.kind == super::MoveKind::Bridge).then_some(m.from));
            let (placed, air) = (node.placed, node.breath);
            ctx.neighbours_after(pos, support, &mut buf);
            for mut m in buf.drain(..) {
                let used = placed + u32::from(m.place.is_some());
                if used > ctx.throwaway || policy.denied(&m) {
                    continue;
                }
                let Some(breath) = policy.remaining_air(&world, &m, air) else {
                    continue;
                };
                let to = m.to;
                if m.kind == super::MoveKind::Bridge
                    && last_bridge.is_some_and(|from| from.x != to.x && from.z != to.z)
                {
                    m.cost -= 1.5;
                }
                m.cost += policy.risk(to);
                let ng = g + m.cost;
                let at = labels.entry(to).or_default();
                if at.iter().any(|&i| {
                    let n = &nodes[i];
                    n.g <= ng + 1e-9 && n.placed <= used && n.breath >= breath
                }) {
                    continue;
                }
                at.retain(|&i| {
                    let n = &mut nodes[i];
                    n.dominated = ng <= n.g && used <= n.placed && breath >= n.breath;
                    !n.dominated
                });
                let next = nodes.len();
                at.push(next);
                nodes.push(Node {
                    pos: to,
                    g: ng,
                    parent: Some((index, m)),
                    placed: used,
                    breath,
                    dominated: false,
                });
                open.push(Open {
                    f: ng + goal.heuristic(to),
                    g: ng,
                    index: next,
                });
            }
        }

        Some(self.partial(goal, reason))
    }

    pub fn partial(&self, goal: &Goal, reason: &'static str) -> PlanResult {
        let nodes = &self.nodes;
        let (best, short, expanded) = (&self.best, self.short, self.expanded);
        // A loaded corner can be farther from the start yet farther from the
        // destination than a short straight route to the boundary.
        if let Some(index) = best
            .iter()
            .filter_map(|(_, index)| *index)
            .find(|&i| goal.heuristic(nodes[i].pos) < short.0)
            .or(short.1)
        {
            return finish(nodes, index, false, expanded, reason);
        }
        PlanResult {
            moves: Vec::new(),
            complete: false,
            cost: 0.0,
            expanded,
            reason,
        }
    }
}

fn finish(nodes: &[Node], mut at: usize, complete: bool, expanded: usize, reason: &'static str) -> PlanResult {
    let mut moves = Vec::new();
    let cost = nodes[at].g;
    while let Some((prev, m)) = &nodes[at].parent {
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
    fn serial_slices_match_uninterrupted_search_without_restarting() {
        let w = TestWorld::flat();
        let ctx = PathContext::new(&w, &bt);
        let start = BlockPos::new(0, 64, 0);
        let goal = Goal::Block(start.offset(31, 0, 7));
        let full = plan(&ctx, start, &goal, 3000);
        assert!(full.complete);
        let policy = Policy::default();
        let mut search = Search::new(start, &goal, &policy);
        for slice in 0..=full.expanded+1 {
            let mut polls = 0;
            if let Some(result) = search.advance(&ctx, &goal, 3000, &policy, || {
                polls += 1;
                polls > 3
            }) {
                assert!(slice > 0);
                assert_eq!(result.expanded, full.expanded);
                assert_eq!(result.moves, full.moves);
                assert_eq!(result.cost, full.cost);
                return;
            }
            if slice == 3 {
                let partial = search.partial(&goal, "time_budget");
                assert!(!partial.complete && !partial.moves.is_empty());
            }
        }
        panic!("incremental planner did not finish");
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

