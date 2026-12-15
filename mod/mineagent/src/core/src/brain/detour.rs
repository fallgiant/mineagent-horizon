//! Short-lived memory of where autonomous legs actually handed back control.
//! Navigator::start clears its own history, and successive surveys can change
//! both strategy and destination without the player leaving the same pocket.
use super::*;
use crate::path::{Move, MoveKind, PathContext};
use std::collections::HashSet;

const WINDOW_MS: u64 = 45_000;
const HISTORY: usize = 8;

#[derive(Default)]
pub(super) struct Memory {
    dimension: String,
    starts: VecDeque<(u64, BlockPos)>,
    attempts: VecDeque<Attempt>,
}

struct Attempt {
    at: u64,
    from: BlockPos,
    first: BlockPos,
    waypoint: BlockPos,
}

impl Memory {
    /// Called once after starting a fresh, unscripted scout leg. Only the
    /// initial moves are supplied here. The executor still checks every move
    /// and replans to the original goal when this segment runs out.
    pub(super) fn prepare(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        nav: &mut Navigator,
    ) -> Option<BlockPos> {
        if self.dimension != s.dimension || self.starts.back().is_some_and(|&(t, _)| t > s.millis) {
            *self = Self {
                dimension: s.dimension.clone(),
                ..Default::default()
            };
        }
        if !nav.active()
            || !nav.moves.is_empty()
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.dead
            || !s.in_world
        {
            return None;
        }
        let start = crate::path::executor::standing_pos(s, w);
        let goal = nav.goal.as_ref()?;
        let (x, z) = match goal {
            Goal::Block(p) | Goal::GetTo(p) | Goal::Near { pos: p, .. } => (p.x, p.z),
            Goal::Xz { x, z } => (*x, *z),
            _ => return None,
        };
        if goal.is_in_goal(start) {
            return None;
        }
        self.starts
            .retain(|&(t, _)| s.millis.saturating_sub(t) < WINDOW_MS);
        self.attempts
            .retain(|a| s.millis.saturating_sub(a.at) < WINDOW_MS);
        // Skip the immediately preceding sample. A,A alone may be a
        // single interruption. A,A,A and A,B,A both show no net travel.
        let repeated = self.starts.iter().rev().skip(1).any(|&(_, p)| p == start);
        if self.starts.len() == HISTORY {
            self.starts.pop_front();
        }
        self.starts.push_back((s.millis, start));
        if !repeated || !footing(w, start) {
            return None;
        }
        let dx = f64::from(x - start.x);
        let dz = f64::from(z - start.z);
        let distance = dx.hypot(dz);
        if distance < 2. {
            return None;
        }
        let (turn, moves) = self.route(s, w, nav, start, dx / distance, dz / distance)?;
        if self.attempts.len() == HISTORY {
            self.attempts.pop_front();
        }
        self.attempts.push_back(Attempt {
            at: s.millis,
            from: start,
            first: moves[0].to,
            waypoint: turn,
        });
        nav.settings.allow_break = false;
        nav.settings.allow_place = false;
        nav.settings.allow_parkour = false;
        nav.settings.allow_water = false;
        nav.settings.allow_sprint = false;
        nav.settings.max_fall = nav.settings.max_fall.min(1);
        nav.settings.avoid_hostiles = true;
        nav.segment_complete = goal.is_in_goal(moves.last()?.to);
        nav.moves = moves;
        Some(turn)
    }

    fn route(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        nav: &Navigator,
        start: BlockPos,
        dx: f64,
        dz: f64,
    ) -> Option<(BlockPos, Vec<Move>)> {
        let goal = nav.goal.as_ref()?;
        let sideways =
            |p: BlockPos| (dx * f64::from(p.z - start.z) - dz * f64::from(p.x - start.x)).abs();
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.max_fall = nav.settings.max_fall.min(1);
        ctx.max_fall_water = 0;
        // Cardinal steps keep even the swept path over verified support.
        // Charge adjacent hazards above the cutoff for any ordinary step.
        ctx.hazard_penalty = crate::path::cost::INF;
        let safe = |m: &Move| {
            matches!(
                m.kind,
                MoveKind::Traverse | MoveKind::Ascend | MoveKind::Descend
            ) && m.cost < crate::path::cost::INF
                && footing(w, m.to)
                && !s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(m.to.center()) < 25.
                })
        };
        let mut seen = HashSet::from([start]);
        let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
        let mut steps = Vec::new();
        // Keep the search local even on open ground. Require two additional
        // goal-directed steps beyond the turn, or actual arrival. A dry tile
        // at the end of a cul-de-sac is not an alternate approach.
        for _ in 0..128 {
            let (p, path) = queue.pop_front()?;
            ctx.neighbours(p, &mut steps);
            for m in steps.drain(..) {
                let q = m.to;
                if seen.contains(&q)
                    || !safe(&m)
                    || self.starts.iter().any(|&(_, old)| old == q)
                    || (path.is_empty()
                        && (sideways(q) < 0.5
                            || self
                                .attempts
                                .iter()
                                .any(|a| a.from == start && a.first == q)))
                {
                    continue;
                }
                seen.insert(q);
                let mut next = path.clone();
                next.push(m);
                let arrived = goal.is_in_goal(q);
                let n = next.len();
                if n >= 3 {
                    let turn = next[n - 3].to;
                    let mid = next[n - 2].to;
                    if sideways(turn) >= 0.6
                        && goal.heuristic(turn) < goal.heuristic(start)
                        && goal.heuristic(mid) < goal.heuristic(turn)
                        && (arrived || goal.heuristic(q) < goal.heuristic(mid))
                        && !self.attempts.iter().any(|a| a.waypoint.dist_sqr(turn) < 4)
                    {
                        return Some((turn, next));
                    }
                }
                if !arrived && n < 9 {
                    queue.push_back((q, next));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn leg(mem: &mut Memory, sim: &Sim, nav: &mut Navigator, goal: Goal) -> Option<BlockPos> {
        nav.start(goal, NavSettings::default());
        mem.prepare(&sim.snapshot(), &sim.world, nav)
    }

    #[test]
    fn across_resets_try_distinct_dry_sides_then_forget() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(12.5, 64., -9.5));
        let start = sim.snapshot().feet();
        let goal = Goal::Block(start.offset(24, 0, 0));
        let mut mem = Memory::default();
        let mut nav = Navigator::default();
        let attempt =
            |mem: &mut Memory, sim: &Sim, nav: &mut Navigator| leg(mem, sim, nav, goal.clone());
        for _ in 0..2 {
            assert_eq!(attempt(&mut mem, &sim, &mut nav), None);
        }
        let a = attempt(&mut mem, &sim, &mut nav).unwrap();
        assert_eq!(nav.goal.as_ref(), Some(&goal));
        assert!(!nav.segment_complete && !nav.settings.allow_break && !nav.settings.allow_place);
        assert!(
            nav.moves
                .iter()
                .all(|m| m.breaks.is_empty() && m.place.is_none() && footing(&sim.world, m.to))
        );
        assert!(goal.heuristic(a) < goal.heuristic(start));
        assert_eq!(nav.moves[nav.moves.len() - 3].to, a);
        assert!(goal.heuristic(nav.moves.last().unwrap().to) < goal.heuristic(a));
        let first = nav.moves[0].to;
        let b = attempt(&mut mem, &sim, &mut nav).unwrap();
        assert_ne!(first, nav.moves[0].to);
        assert_ne!(a, b);
        assert_eq!(attempt(&mut mem, &sim, &mut nav), None);
        sim.tick += WINDOW_MS / 50 + 1;
        for _ in 0..2 {
            assert_eq!(attempt(&mut mem, &sim, &mut nav), None);
        }
        assert_eq!(attempt(&mut mem, &sim, &mut nav), Some(a));
    }

    #[test]
    fn oscillating_surveys_can_change_goal_without_erasing_memory() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(-18.5, 64., 6.5));
        let a = sim.snapshot().feet();
        let b = a.offset(1, 0, 0);
        let mut mem = Memory::default();
        let mut nav = Navigator::default();
        assert_eq!(leg(&mut mem, &sim, &mut nav, Goal::Block(b)), None);
        sim.pos = b.bottom_center();
        assert_eq!(leg(&mut mem, &sim, &mut nav, Goal::Block(a)), None);
        sim.pos = a.bottom_center();
        let goal = Goal::Xz {
            x: a.x,
            z: a.z - 20,
        };
        assert!(leg(&mut mem, &sim, &mut nav, goal.clone()).is_some());
        assert!(nav.moves.iter().all(|m| m.to != b));
        assert_eq!(nav.goal, Some(goal));
    }

    #[test]
    fn no_detour_into_a_dry_dead_end_or_an_unsafe_exit() {
        for hazard in ["water", "lava", "gravel", "air"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let a = sim.snapshot().feet();
            sim.world.ground = 0;
            for (x, z) in [(0, 0), (0, 1), (1, 1), (2, 1), (1, -1), (2, -1), (3, -1)] {
                sim.world.set(a.offset(x, -1, z), "stone");
            }
            sim.world.set(a.offset(0, -1, -1), hazard);
            let mut mem = Memory::default();
            let mut nav = Navigator::default();
            for _ in 0..3 {
                assert_eq!(
                    leg(&mut mem, &sim, &mut nav, Goal::Block(a.offset(12, 0, 0))),
                    None
                );
                assert!(nav.moves.is_empty());
            }
        }
    }

    #[test]
    fn advancing_handoffs_stay_bounded_and_dimension_changes_clear_history() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut mem = Memory::default();
        let mut nav = Navigator::default();
        let goal = Goal::Xz { x: 60, z: 0 };
        for _ in 0..HISTORY * 2 {
            sim.pos.x += 1.;
            assert_eq!(leg(&mut mem, &sim, &mut nav, goal.clone()), None);
        }
        assert_eq!(mem.starts.len(), HISTORY);
        assert_eq!(leg(&mut mem, &sim, &mut nav, goal.clone()), None);
        let mut s = sim.snapshot();
        s.dimension = "another_world".into();
        nav.start(goal, NavSettings::default());
        assert_eq!(mem.prepare(&s, &sim.world, &mut nav), None);
        assert_eq!(mem.starts.len(), 1);
    }
}
