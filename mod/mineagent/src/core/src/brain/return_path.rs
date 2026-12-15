//! Invert confirmed mine steps only. Campaign decides when to record, when
//! to return and what to do if a changed tread interrupts the route.
use crate::blocks::{BlockView, Fluid};
use crate::geom::BlockPos;
use crate::path::{Move, MoveKind, cost};
use crate::snapshot::Snapshot;
use std::collections::VecDeque;

const CAPACITY: usize = 128;
const LEG: usize = 24;

#[derive(Default)]
pub(super) struct ReturnPath {
    dimension: String,
    tick: u64,
    last_ground: Option<u64>,
    trail: VecDeque<BlockPos>,
}

fn grounded(s: &Snapshot) -> bool {
    s.in_world && !s.dead && !s.creative && s.health > 0. && s.on_ground
        && !s.in_water && !s.in_lava && !s.on_fire && !s.gliding
        && s.vehicle.is_none() && s.vehicle_id.is_none() && s.pos.is_finite()
        && (s.pos.y - s.feet().y as f64).abs() < 0.05
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.passable() && !b.climbable && b.fluid == Fluid::None)
}

fn tread(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| b.full() && b.standable() && !b.falls
        && !b.climbable && b.fluid == Fluid::None) && clear(w, p) && clear(w, p.up())
}

fn safe(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    tread(w, p)
        && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(p.center()) < 36.)
        && [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().all(|(x, z)| {
            [0, 1].into_iter().all(|y| w.block(p.offset(x, y, z))
                .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None))
        })
}

fn reverse_kind(from: BlockPos, to: BlockPos) -> Option<MoveKind> {
    match ((to.x - from.x).abs(), (to.z - from.z).abs(), to.y - from.y) {
        (0, 1, 1) | (1, 0, 1) => Some(MoveKind::Ascend),
        (0, 1, 0) | (1, 0, 0) => Some(MoveKind::Traverse),
        (1, 1, 0) => Some(MoveKind::Diagonal),
        _ => None,
    }
}

impl ReturnPath {
    /// Call every campaign tick. Only a mining leg may extend the trail.
    /// Short airborne intervals during ordinary descents have no confirmed
    /// tread. Never invent one by interpolating between observations.
    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView, mining: bool) {
        if !s.in_world || s.dead || s.creative || s.health <= 0. || s.dimension != self.dimension
            || s.tick < self.tick || !s.pos.is_finite() || s.gliding || s.vehicle.is_some()
            || s.vehicle_id.is_some()
        {
            self.trail.clear();
            self.last_ground = None;
            self.dimension.clone_from(&s.dimension);
        }
        self.tick = s.tick;
        if !mining {
            self.last_ground = None;
            return;
        }
        if !grounded(s) { return; }
        let p = s.feet();
        if self.trail.back() == Some(&p) {
            self.last_ground = Some(s.tick);
            return;
        }
        if !tread(w, p) { return; }
        if let Some(index) = self.trail.iter().rposition(|&old| old == p) {
            // A side trip ended on a known landing. Erase the loop.
            self.trail.truncate(index + 1);
        } else {
            if self.last_ground.is_none_or(|t| s.tick.saturating_sub(t) > 20)
                || self.trail.back().is_none_or(|&old| reverse_kind(p, old).is_none())
            {
                self.trail.clear();
            }
            if self.trail.len() == CAPACITY { self.trail.pop_front(); }
            self.trail.push_back(p);
        }
        self.last_ground = Some(s.tick);
    }

    /// Return a bounded, edit-free prefix that gains elevation. Never skip
    /// across a missing step or chase a higher but unrelated cave branch.
    pub(super) fn route(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        if !grounded(s) || s.screen_open || s.tick < self.tick || s.dimension != self.dimension {
            return None;
        }
        let mut from = s.feet();
        let end = self.trail.iter().rposition(|&p| p == from)?;
        if end == 0 || !safe(s, w, from) { return None; }
        let mut moves = Vec::with_capacity(end.min(LEG));
        for &to in self.trail.range(..end).rev().take(LEG) {
            let Some(kind) = reverse_kind(from, to) else { break };
            if !safe(s, w, to) { break; }
            let cost = match kind {
                MoveKind::Ascend => {
                    if !clear(w, from.up().up()) { break; }
                    cost::WALK_ONE_BLOCK + cost::jump_one_block()
                }
                MoveKind::Diagonal => {
                    if !tread(w, BlockPos::new(from.x, from.y, to.z))
                        || !tread(w, BlockPos::new(to.x, from.y, from.z)) { break; }
                    cost::WALK_ONE_BLOCK * std::f64::consts::SQRT_2
                }
                _ => cost::WALK_ONE_BLOCK,
            };
            moves.push(Move { from, to, kind, cost, breaks: Vec::new(), place: None, sprint: false });
            from = to;
        }
        (from.y > s.feet().y).then_some(moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    fn record(path: &mut ReturnPath, s: &mut Snapshot, w: &GridWorld, p: BlockPos) {
        s.tick += 4;
        s.pos = p.bottom_center();
        path.observe(s, w, true);
    }

    // Descend from the surface, turn on a landing, and finish in a two-high
    // prospecting corridor. Only the lower end of each rise needs a high roof.
    fn mine() -> (GridWorld, Snapshot, ReturnPath, Vec<BlockPos>) {
        let mut w = GridWorld::flat();
        let top = BlockPos::new(-15, 64, 6);
        let mut cells = vec![top];
        for i in 1..=5 { cells.push(top.offset(i, -i, 0)); }
        cells.push(top.offset(6, -5, 0));
        for i in 1..=5 { cells.push(top.offset(6, -5-i, i)); }
        cells.push(top.offset(7, -10, 5));
        let mut path = ReturnPath::default();
        let mut s = Sim::new(w.clone(), top.bottom_center()).snapshot();
        for (i, &p) in cells.iter().enumerate() {
            w.set(p, "air");
            w.set(p.up(), "air");
            if i > 0 && cells[i - 1].y > p.y {
                w.set(p.up().up(), "air");
                s.tick += 1;
                s.on_ground = false;
                s.pos = p.up().bottom_center();
                path.observe(&s, &w, true);
                s.on_ground = true;
            }
            record(&mut path, &mut s, &w, p);
        }
        (w, s, path, cells)
    }

    #[test]
    fn a_higher_new_branch_cannot_replace_the_observed_stair() {
        let (mut w, mut s, mut path, cells) = mine();
        let bottom = s.feet();
        for i in 1..=12 {
            let q = bottom.offset(i, i, 0);
            w.set(q.down(), "stone");
            for dy in 0..=2 { w.set(q.offset(0, dy, 0), "air"); }
        }
        w.set(bottom.up().up(), "air");
        path.observe(&s, &w, false);
        let moves = path.route(&s, &w).unwrap();
        assert_eq!(moves.len(), cells.len()-1);
        for (m, pair) in moves.iter().zip(cells.windows(2).rev()) {
            assert_eq!((m.from, m.to), (pair[1], pair[0]));
            assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
        }
        // Replan halfway back without recording the climb as new mining.
        s.pos = cells[6].bottom_center();
        assert_eq!(path.route(&s, &w).unwrap().len(), 6);
    }

    #[test]
    fn damaged_stair_stops_at_last_confirmed_landing() {
        for change in ["air", "water", "lava", "gravel", "magma_block", "stone_slab[type=bottom]"] {
            let (mut w, s, path, cells) = mine();
            w.set(cells[4].down(), change);
            let moves = path.route(&s, &w).unwrap();
            // A fluid or hot wall also rules out the adjacent stance.
            let stop = if matches!(change, "water" | "lava" | "magma_block") { 6 } else { 5 };
            assert_eq!(moves.last().unwrap().to, cells[stop], "{change}");
            assert!(moves.iter().all(|m| m.to != cells[4]));
        }
    }

    #[test]
    fn headroom_threat_and_missing_floor_prevent_departure() {
        let (mut w, mut s, path, cells) = mine();
        w.set(cells[11].up().up(), "stone");
        assert!(path.route(&s, &w).is_none());
        w.set(cells[11].up().up(), "air");
        s.entities.push(EntityInfo { alive: true, hostile: true, pos: cells[10].center(), ..Default::default() });
        assert!(path.route(&s, &w).is_none());
        s.entities.clear();
        w.set(s.feet().down(), "air");
        assert!(path.route(&s, &w).is_none());
    }

    #[test]
    fn never_connect_unobserved_or_unauthorized_motion() {
        let (mut w, mut s, mut path, _) = mine();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "air");
        w.set(p.up(), "air");
        path.observe(&s, &w, false);
        record(&mut path, &mut s, &w, p);
        assert!(path.route(&s, &w).is_none());
        let (w, mut s, mut path, cells) = mine();
        s.tick += 1;
        s.dead = true;
        path.observe(&s, &w, false);
        s.dead = false;
        record(&mut path, &mut s, &w, cells[11]);
        assert!(path.route(&s, &w).is_none());
        let (w, mut s, mut path, _) = mine();
        s.dimension = "minecraft:the_nether".into();
        path.observe(&s, &w, true);
        assert!(path.route(&s, &w).is_none());
    }

    #[test]
    fn observation_gaps_and_tick_rollback_cannot_join_two_trails() {
        for delay in [0, 30] {
            let (mut w, mut s, mut path, _) = mine();
            let next = s.feet().offset(1, -1, 0);
            for dy in 0..=2 { w.set(next.offset(0, dy, 0), "air"); }
            s.tick = if delay == 0 { 0 } else { s.tick + delay };
            record(&mut path, &mut s, &w, next);
            assert!(path.route(&s, &w).is_none());
        }
    }

    #[test]
    fn diagonal_return_needs_both_clear_supported_corners() {
        let (mut w, mut s, mut path, _) = mine();
        let from = s.feet();
        let next = from.offset(1, 0, 1);
        let side = from.offset(0, 0, 1);
        for p in [next, side, from.offset(1, 0, 0)] {
            w.set(p, "air");
            w.set(p.up(), "air");
        }
        record(&mut path, &mut s, &w, next);
        assert_eq!(path.route(&s, &w).unwrap()[0].kind, MoveKind::Diagonal);
        w.set(side.down(), "air");
        assert!(path.route(&s, &w).is_none());
    }

    #[test]
    fn memory_and_return_distance_are_bounded() {
        let mut w = GridWorld::flat();
        let top = BlockPos::new(5, 64, 0);
        let mut s = Sim::new(w.clone(), top.bottom_center()).snapshot();
        let mut path = ReturnPath::default();
        for i in 0..160 {
            let p = top.offset(0, -(i / 2), i);
            for dy in 0..=2 { w.set(p.offset(0, dy, 0), "air"); }
            record(&mut path, &mut s, &w, p);
        }
        assert_eq!(path.trail.len(), CAPACITY);
        assert_eq!(path.route(&s, &w).unwrap().len(), LEG);
    }
}
