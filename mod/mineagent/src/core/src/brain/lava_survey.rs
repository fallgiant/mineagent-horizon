//! Bound repeated walks over the same valley during the default surface
//! lava search. This is separate from charging the campaign's leg budget.
use super::{
    BlockPos, BlockView, Json, Snapshot, VecDeque, buried, horizontal_dist_sqr, return_path,
};
use crate::path::{Move, MoveKind};

const HISTORY: usize = 48;
const REPEATS: u8 = 3;

#[derive(Default)]
pub(super) struct Survey {
    arrivals: VecDeque<BlockPos>,
    empty_banks: VecDeque<(u64, BlockPos)>,
    pending: Option<BlockPos>,
    repeated: u8,
    pub(super) exhausted: bool,
}

impl Survey {
    // Only the automatic policy may shorten a search. An explicit
    // number of legs still has its existing aggregate budget and stall
    // limits, and a requested survey does not inherit the default cutoff.
    pub(super) fn automatic(stage: &Json) -> bool {
        stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true)
            && stage.get("lakeSearchLegs").is_none()
            && stage.get("surveyLakes").is_none()
            && ["allowBreak", "allowPlace", "speedcast", "explore"]
                .iter()
                .all(|k| stage.b(k) != Some(false))
    }

    // Short river bends never leave the ordinary overlap radius. Record
    // actual empty observations, not destinations or the act of walking.
    // Even a source without a proven approach warrants another look.
    pub(super) fn sample(&mut self, tick: u64, at: BlockPos, empty: bool) {
        if !empty {
            self.empty_banks.clear();
            return;
        }
        self.empty_banks
            .retain(|&(t, _)| tick >= t && tick - t <= 2400);
        if self
            .empty_banks
            .back()
            .is_some_and(|&(_, p)| p.dist_sqr(at) < 16)
        {
            return;
        }
        if self.empty_banks.len() == 12 {
            self.empty_banks.pop_front();
        }
        self.empty_banks.push_back((tick, at));
    }

    fn near_bank(&self, p: BlockPos) -> bool {
        self.empty_banks
            .iter()
            .any(|&(_, q)| horizontal_dist_sqr(p, q) <= 25 && p.y.abs_diff(q.y) <= 4)
    }

    // Do not propose the midpoint of the same crossing as an escape.
    // This is only a route preference, never evidence that an intervening
    // point was observed or a reason to stop a fresh survey.
    fn clearance(&self, q: BlockPos) -> i64 {
        self.empty_banks
            .iter()
            .zip(self.empty_banks.iter().skip(1))
            .map(|(&(_, a), &(_, b))| {
                let x = i64::from(b.x - a.x);
                let z = i64::from(b.z - a.z);
                let span = x * x + z * z;
                let along = i64::from(q.x - a.x) * x + i64::from(q.z - a.z) * z;
                if span > 24 * 24 || span == 0 || along <= 0 || along >= span {
                    horizontal_dist_sqr(q, a).min(horizontal_dist_sqr(q, b))
                } else {
                    horizontal_dist_sqr(q, a) - along * along / span
                }
            })
            .min()
            .unwrap_or(0)
    }

    pub(super) fn boxed(&self, origin: BlockPos, goal: BlockPos) -> bool {
        if self.empty_banks.len() < 5 || !self.near_bank(goal) {
            return false;
        }
        // On small islands the only dry strip may be shorter than eight
        // blocks. Require three complete repeats of the same pair of empty
        // survey ends. A shore may have two usable stances a couple blocks
        // apart. Never veto an unvisited target just because it is close.
        if self.empty_banks.len() >= 7 {
            let mut history = self.empty_banks.iter().rev().map(|&(_, p)| p);
            if let (Some(a), Some(b)) = (history.next(), history.next()) {
                let near = |p: BlockPos, q: BlockPos| p.y == q.y && horizontal_dist_sqr(p, q) <= 4;
                if origin == a
                    && near(goal, b)
                    && self
                        .empty_banks
                        .iter()
                        .rev()
                        .take(7)
                        .any(|&(_, p)| p == goal)
                    && (16..64).contains(&horizontal_dist_sqr(a, b))
                    && a.y.abs_diff(b.y) <= 3
                    && history
                        .take(5)
                        .zip([a, b, a, b, a])
                        .all(|(p, q)| near(p, q))
                {
                    return true;
                }
            }
        }
        // Two returns, each separated by at least eight blocks of travel.
        // One ordinary out-and-back, a flat contour or steady short steps
        // cannot establish a loop.
        let mut left = false;
        let mut returns = 0;
        for &(_, q) in self.empty_banks.iter().rev().skip(1) {
            let dist = horizontal_dist_sqr(origin, q);
            if dist > 24 * 24 || origin.y.abs_diff(q.y) > 10 {
                break;
            }
            if dist >= 64 {
                left = true;
            } else if left && dist <= 16 && origin.y.abs_diff(q.y) <= 4 {
                left = false;
                returns += 1;
                if returns == 2 {
                    return true;
                }
            }
        }
        false
    }

    // Prefer a fresh shoulder over yet another crossing of the spent
    // corridor. A bounded flood can turn a corner even when A* was spent
    // checking the main route. All steps must work in both directions.
    pub(super) fn outlet(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        use MoveKind::{Ascend, Descend, Traverse};
        let origin = s.feet();
        let dry = |p: BlockPos| {
            return_path::surface_safe(s, w, p)
                && w.block(p.down())
                    .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("ice"))
                && w.block(p).is_some_and(|b| b.id != "snow")
                && !s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.fuse_lit || e.targeting_me)
                        && e.pos.distance_sqr(p.center()) < 100.
                })
        };
        if !dry(origin) {
            return None;
        }
        let mut seen = std::collections::BTreeSet::from([origin]);
        let mut queue = VecDeque::from([(origin, Vec::<Move>::new())]);
        let mut best = None;
        while let Some((p, path)) = queue.pop_front() {
            if path.len() >= 12 || seen.len() >= 128 {
                break;
            }
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for (dy, kind, back) in [
                    (0, Traverse, Traverse),
                    (1, Ascend, Descend),
                    (-1, Descend, Ascend),
                ] {
                    let q = p.offset(x, dy, z);
                    if q.y < 48 || seen.contains(&q) || !dry(q) {
                        continue;
                    }
                    let Some(m) = return_path::surface_step(s, w, p, q, kind) else {
                        continue;
                    };
                    if return_path::surface_step(s, w, q, p, back).is_none() {
                        continue;
                    }
                    seen.insert(q);
                    let mut moves = path.clone();
                    moves.push(m);
                    if !self.near_bank(q) && !buried(w, q) {
                        let radius = self.clearance(q);
                        let score = (radius, q.y, std::cmp::Reverse(moves.len()));
                        if radius >= 36 && best.as_ref().is_none_or(|(old, _)| score > *old) {
                            best = Some((score, moves.clone()));
                        }
                    }
                    queue.push_back((q, moves));
                    break;
                }
            }
        }
        best.map(|(_, path)| path)
    }

    // Adjacent 16-block legs overlap normally. Require an actual excursion
    // at least two strides away before calling a nearby endpoint a revisit.
    // Keep a distinct elevation band for cliffs and overlapping galleries.
    fn revisits(&self, p: BlockPos) -> bool {
        if self.arrivals.len() < 8 {
            return false;
        }
        let mut left = false;
        for (i, &q) in self.arrivals.iter().rev().enumerate() {
            let d = horizontal_dist_sqr(p, q);
            if i >= 3 && left && d <= 20 * 20 && p.y.abs_diff(q.y) <= 8 {
                return true;
            }
            left |= d >= 32 * 32;
        }
        false
    }

    // A broad valley can send the scout back down the other side of the
    // same river. Before the next repeat would end the search, check for
    // one reversible turn into unsurveyed ground. Charge it as an ordinary
    // leg. Never clear history or extend the caller's remaining allowance.
    pub(super) fn outbound(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        proposed: BlockPos,
        stride: usize,
    ) -> Option<Vec<Move>> {
        use MoveKind::{Ascend, Descend, Traverse};
        let start = s.feet();
        if self.exhausted
            || self.repeated < REPEATS
            || !self.revisits(proposed)
            || !s.integrated
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.health < 16.
            || s.food < 16
            || start.y < 48
            || buried(w, start)
            || s.using_item
            || s.gliding
            || s.vehicle.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
        {
            return None;
        }
        let dry = |p: BlockPos| {
            p.y >= 48
                && w.block(p.down())
                    .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("ice"))
                && w.block(p).is_some_and(|b| b.id != "snow")
                && !s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(p.center()) < 100.
                })
        };
        if !dry(start) || !return_path::surface_safe(s, w, start) {
            return None;
        }
        let fresh = |p: BlockPos| {
            self.arrivals
                .iter()
                .map(|&q| horizontal_dist_sqr(p, q))
                .min()
                .unwrap_or(0)
        };
        let mut best = None;
        // Alternating cardinal steps give a diagonal escape without any
        // corner clipping or jumping. At most 8 x 24 landings examined.
        for (dx, dz) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
        ] {
            let mut from = start;
            let mut moves = Vec::new();
            for i in 0..stride.min(24) {
                let (x, z) = if dx * dz == 0 {
                    (dx, dz)
                } else if i % 2 == 0 {
                    (dx, 0)
                } else {
                    (0, dz)
                };
                let Some(step) = [
                    (0, Traverse, Traverse),
                    (1, Ascend, Descend),
                    (-1, Descend, Ascend),
                ]
                .into_iter()
                .find_map(|(dy, kind, back)| {
                    let q = from.offset(x, dy, z);
                    if !dry(q) {
                        return None;
                    }
                    let m = return_path::surface_step(s, w, from, q, kind)?;
                    return_path::surface_step(s, w, q, from, back)?;
                    Some(m)
                }) else {
                    break;
                };
                from = step.to;
                moves.push(step);
                let distance = fresh(from);
                if distance < 12 * 12
                    || horizontal_dist_sqr(start, from) < 12 * 12
                    || self.near_bank(from)
                    || self.revisits(from)
                    || buried(w, from)
                {
                    continue;
                }
                let score = (distance, std::cmp::Reverse(moves.len()));
                if best.as_ref().is_none_or(|(prior, _)| score > *prior) {
                    best = Some((score, moves.clone()));
                }
            }
        }
        best.map(|(_, moves)| moves)
    }

    // Called after direct and remembered bank approaches have first refusal,
    // only for an otherwise chargeable blind surface leg. An outbound escape
    // is always allowed. Issuing a waypoint does not prove it was visited.
    pub(super) fn begin(&mut self, destination: BlockPos) -> bool {
        if self.exhausted || self.repeated >= REPEATS && self.revisits(destination) {
            self.exhausted = true;
            return false;
        }
        self.pending = Some(destination);
        true
    }

    pub(super) fn finish(&mut self, arrival: Option<BlockPos>) {
        let Some(goal) = self.pending.take() else {
            return;
        };
        let Some(p) = arrival else { return };
        if p.y < 48 || p.dist_sqr(goal) > 1 {
            return;
        }
        self.repeated = if self.revisits(p) {
            self.repeated.saturating_add(1)
        } else {
            0
        };
        if self.arrivals.len() == HISTORY {
            self.arrivals.pop_front();
        }
        self.arrivals.push_back(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, z: i32) -> BlockPos {
        BlockPos::new(x, 64, z)
    }

    fn loop_back() -> Survey {
        // Two parallel tracks separated by a resupply detour. Neither a
        // hypothetical goal nor the supply trip is a paid arrival.
        let mut s = Survey::default();
        for i in 0..10 {
            let p = at(i * 16, 0);
            assert!(s.begin(p));
            s.finish(Some(p));
        }
        for i in (2..=4).rev() {
            let p = at(i * 16, 18);
            assert!(s.begin(p));
            s.finish(Some(p));
        }
        assert_eq!(s.repeated, REPEATS);
        s
    }

    #[test]
    fn next_repeat_yields_but_a_verified_outbound_leg_can_break_the_loop() {
        let mut s = loop_back();
        assert!(!s.begin(at(16, 18)));
        assert!(s.exhausted);
        assert_eq!(s.arrivals.len(), 13);
        let mut s = loop_back();
        let escape = at(32, 34);
        assert!(s.begin(escape));
        s.finish(Some(escape));
        assert_eq!(s.repeated, 0);
        assert!(s.begin(at(16, 18)));
    }

    #[test]
    fn broad_river_return_turns_toward_fresh_land_only_on_a_verified_walk() {
        use crate::sim::{GridWorld, Sim};
        let mut survey = loop_back();
        let start = *survey.arrivals.back().unwrap();
        let proposed = at(16, 18);
        let mut sim = Sim::new(GridWorld::flat(), start.bottom_center());
        let mut s = sim.snapshot();
        s.integrated = true;
        assert!(survey.outbound(&s, &sim.world, proposed, 8).is_none());
        assert!(survey.outbound(&s, &sim.world, at(32, 40), 24).is_none());
        let moves = survey.outbound(&s, &sim.world, proposed, 24).unwrap();
        let end = moves.last().unwrap().to;
        assert!((12..=24).contains(&moves.len()));
        assert!(end.z > start.z && !survey.revisits(end));
        for m in &moves {
            assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
            assert!(
                return_path::surface_step(&s, &sim.world, m.to, m.from, MoveKind::Traverse)
                    .is_some()
            );
        }
        assert_eq!(survey.arrivals.len(), 13);
        assert!(survey.begin(end));
        survey.finish(None);
        assert_eq!(survey.repeated, REPEATS);
        for x in -5i32..=5 {
            for z in -5i32..=5 {
                if x.abs().max(z.abs()) == 5 {
                    sim.world.set(start.offset(x, -1, z), "water");
                }
            }
        }
        assert!(survey.outbound(&s, &sim.world, proposed, 24).is_none());
        assert!(!survey.begin(proposed));
        assert!(survey.exhausted);
    }

    #[test]
    fn interrupted_or_unrelated_arrivals_do_not_count_or_renew_the_search() {
        let mut s = loop_back();
        for arrival in [None, Some(at(17, 2)), Some(at(48, 39))] {
            assert!(s.begin(at(32, 34)));
            s.finish(arrival);
            s.finish(Some(at(32, 34)));
        }
        assert_eq!(s.repeated, REPEATS);
        assert_eq!(s.arrivals.len(), 13);
        assert!(s.begin(at(16, 18).offset(0, 10, 0)), "different ledge");
    }

    #[test]
    fn slow_forward_progress_never_counts_as_a_loop_and_memory_is_bounded() {
        let mut s = Survey::default();
        for i in 0..100 {
            let p = at(4 * i, 0);
            assert!(s.begin(p));
            s.finish(Some(p));
            assert_eq!(s.repeated, 0);
        }
        assert_eq!(s.arrivals.len(), HISTORY);
    }

    #[test]
    fn only_repeated_empty_return_trips_consume_the_short_loop_allowance() {
        let mut s = Survey::default();
        let a = BlockPos::new(-60, 65, -38);
        let b = BlockPos::new(-52, 67, -24);
        for (i, p) in [a, b, a, b, a].into_iter().enumerate() {
            s.sample(i as u64 * 120, p, true);
            assert_eq!(s.boxed(p, if p == a { b } else { a }), i == 4);
        }
        assert!(
            !s.boxed(a, a.offset(12, 0, 0)),
            "an outward proposal remains useful"
        );
        assert!(!s.boxed(a, b.offset(0, 6, 0)), "another elevation");
        s.sample(600, b, false);
        for (i, p) in [a, b, a, b].into_iter().enumerate() {
            s.sample(720 + i as u64 * 120, p, true);
            assert!(
                !s.boxed(p, if p == a { b } else { a }),
                "a source reset the circuit"
            );
        }
        s.sample(4200, a, true);
        assert!(!s.boxed(a, b));
        for i in 0..50 {
            let q = at(i * 4, 0);
            s.sample(4300 + i as u64 * 10, q, true);
            assert!(!s.boxed(q, q.offset(-4, 0, 0)));
        }
        assert_eq!(s.empty_banks.len(), 12);
    }

    #[test]
    fn narrow_island_refuses_a_fourth_identical_crossing_but_accepts_a_new_outlet() {
        for (dx, dz) in [(5, 0), (0, -5), (-4, 0), (0, 7)] {
            let mut survey = Survey::default();
            let a = at(0, 0);
            let b = at(dx, dz);
            for (i, p) in [a, b, a, b, a, b, a].into_iter().enumerate() {
                survey.sample(50 * i as u64, p, true);
                assert_eq!(survey.boxed(p, if p == a { b } else { a }), i == 6);
            }
            assert!(!survey.boxed(a, b.offset(1, 0, 1)));
            assert!(!survey.boxed(a, b.up()));
            survey.sample(355, b, false);
            assert!(!survey.boxed(a, b));
        }
    }

    #[test]
    fn two_same_height_stances_at_one_end_still_form_an_island_loop() {
        let mut survey = Survey::default();
        let a = at(0, 0);
        let b = at(0, 5);
        let c = at(-2, 5);
        for (i, p) in [a, b, a, c, a, b, a].into_iter().enumerate() {
            survey.sample(50 * i as u64, p, true);
        }
        assert!(survey.boxed(a, b));
        assert!(survey.boxed(a, c));
        assert!(!survey.boxed(a, at(-1, 5)));
        assert!(!survey.boxed(a, c.up()));
        survey.sample(350, at(-3, 5), true);
        assert!(!survey.boxed(at(-3, 5), a));
    }

    #[test]
    fn river_loop_finds_a_fresh_reversible_shoulder_or_stops_at_the_water() {
        use crate::sim::{GridWorld, Sim};
        let start = at(0, 0);
        let back = at(0, 16);
        let mut survey = Survey::default();
        for (i, p) in [start, back, start, back, start].into_iter().enumerate() {
            survey.sample(i as u64 * 120, p, true);
        }
        for dx in [-1, 1] {
            let mut w = GridWorld::flat();
            w.ground = 44;
            for z in 0..=16 {
                w.set(at(0, z).down(), "grass_block");
            }
            let s = Sim::new(w.clone(), start.bottom_center()).snapshot();
            for i in 1..=10 {
                let q = start.offset(dx * i, i.min(3), 0);
                w.set(q.down(), "stone");
                w.set(q, "leaf_litter");
            }
            let path =
                crate::path::with_tick_budget(std::time::Duration::ZERO, || survey.outlet(&s, &w))
                    .unwrap();
            assert!(path.len() <= 12 && path.last().unwrap().to.x * dx >= 6);
            for m in path {
                assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                assert!(return_path::surface_step(&s, &w, m.from, m.to, m.kind).is_some());
            }
            for id in ["water", "lava", "gravel", "powder_snow"] {
                w.set(start.offset(2 * dx, 1, 0), id);
                let path = survey.outlet(&s, &w);
                assert!(path.is_none(), "{id}: {path:?}");
            }
        }
    }

    #[test]
    fn automatic_cutoff_does_not_change_explicit_settings() {
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        assert!(Survey::automatic(&stage));
        for explicit in [
            stage.clone().with("lakeSearchLegs", 0),
            stage.clone().with("lakeSearchLegs", 128),
            stage.clone().with("surveyLakes", true),
            stage.clone().with("surveyLakes", false),
            stage.clone().with("allowBreak", false),
            stage.clone().with("speedcast", false),
            stage.clone().with("goal", "portal"),
        ] {
            assert!(!Survey::automatic(&explicit));
        }
    }
}
