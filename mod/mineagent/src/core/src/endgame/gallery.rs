//! Return along observed gallery floors when a staircase or dogleg ends blind.
use super::*;

// Ordinary room legs outlast a button pulse. Only the dedicated
// crossing controller can treat an open iron door as a route.
pub(super) fn steady_tread(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.id != "iron_door")
}

// A room endpoint can be clear while the opening moves turn straight
// back into a pack we just outran. Test the actual path, not a radius
// around the destination. Walls veto exposure and an outward route
// stays available even inside the ordinary safety margin.
pub(super) fn runs_into_pack(
    s: &Snapshot,
    w: &dyn BlockView,
    route: &crate::path::PlanResult,
) -> bool {
    let mut fish = 0;
    let mut closing = false;
    let here = s.feet().bottom_center();
    for e in &s.entities {
        if !e.alive
            || !e.hostile
            || e.health.is_some_and(|hp| hp <= 0.)
            || !matches!(e.short_kind(), "silverfish" | "creeper")
            || (e.pos.y - s.pos.y).abs() > 2.5
            || e.pos.distance_sqr(s.pos) > 100.
        {
            continue;
        }
        let creeper = e.short_kind() == "creeper";
        let start = here.distance_sqr(e.pos).sqrt();
        let margin = if creeper { 4.5_f64 } else { 4.0_f64 };
        let unsafe_turn = route.moves.iter().take(5).any(|m| {
            let landing = m.to.bottom_center();
            let d = landing.distance_sqr(e.pos);
            d < margin.powi(2)
                && d.sqrt() + 0.5 < start
                && crate::combat::line_of_sight(w, landing.add(Vec3::new(0., 1.62, 0.)), e.eye())
        });
        if creeper {
            if unsafe_turn {
                return true;
            }
        } else {
            if unsafe_turn || (fish < 2 && crate::combat::line_of_sight(w, s.eye(), e.eye())) {
                fish += 1;
            }
            closing |= unsafe_turn;
            if closing && fish >= 2 {
                return true;
            }
        }
    }
    false
}

// Straight stronghold stairs use cobblestone, distinct from the spiral.
// Recognize only their centerline between two masonry walls. The ordinary
// sight ray and complete route remain mandatory before dispatch.
pub(super) fn stair_center(w: &dyn BlockView, p: BlockPos) -> bool {
    dry(w, p)
        && [(1, 0), (0, 1)].into_iter().any(|(x, z)| {
            [-1, 1].into_iter().all(|k| {
                let side = p.offset(k * x, 0, k * z);
                w.block(side.down())
                    .is_some_and(|b| b.id == "cobblestone_stairs" && b.fluid == Fluid::None)
                    && w.block(side.offset(k * x, 0, k * z)).is_some_and(|b| {
                        matches!(
                            b.id.strip_prefix("infested_").unwrap_or(&b.id),
                            "stone_bricks" | "cracked_stone_bricks" | "mossy_stone_bricks"
                        )
                    })
            })
        })
}

// Only compare observed destinations. A two-high divider vetoes
// proximity across adjacent aisles, but never creates a destination.
// Unknown blocks and partial walls leave the original radius intact.
pub(super) fn nearby(w: &dyn BlockView, a: BlockPos, b: BlockPos) -> bool {
    let d = a.dist_sqr(b);
    if d >= 9 {
        return false;
    }
    if d < 4 || a.y != b.y {
        return true;
    }
    let wall = |p: BlockPos| {
        [p, p.up()].into_iter().all(|q| {
            w.block(q)
                .is_some_and(|v| !v.passable() && v.collision >= 1.)
        })
    };
    let dx = b.x - a.x;
    let dz = b.z - a.z;
    // Difference of (2,1) has two equally close intermediate cells.
    // Treat it as separated only if neither is open.
    !wall(a.offset(dx / 2, 0, dz / 2)) || d == 5 && !wall(b.offset(-dx / 2, 0, -dz / 2))
}

// A long branch can cross many more tiles than the recent-visit queue
// can hold. Keep one confirmed tread and survey per potential handoff;
// route validation still considers at most the last twelve treads.
const BASE_SEARCH: usize = 192;
const REGION_LIMIT: usize = 48;
const REGION_CREDIT: usize = 4;
const HISTORY_LIMIT: usize = BASE_SEARCH + REGION_LIMIT * REGION_CREDIT;

#[derive(Default)]
pub(super) struct Trail {
    floors: Vec<BlockPos>,
    walked: std::collections::VecDeque<BlockPos>,
    surveyed: Vec<BlockPos>,
    regions: Vec<BlockPos>,
    returning: Option<(BlockPos, u64)>,
    failed: Option<(BlockPos, u64, usize)>,
    pub(super) limited: bool,
    slab_peek: Option<(BlockPos, u64)>,
    last_short: Option<(BlockPos, u64)>,
    short_origin: Option<BlockPos>,
    short_receipts: std::collections::VecDeque<(BlockPos, BlockPos, u64)>,
    cut_short: bool,
    last_fork: Option<usize>,
    fork_turns: usize,
    open_exits: Vec<BlockPos>,
    repeated: std::collections::VecDeque<BlockPos>,
    loop_exits: usize,
    loop_checked: bool,
    reconnect: Option<(BlockPos, BlockPos, u8)>,
    rejoined: Vec<(BlockPos, BlockPos)>,
}

impl Trail {
    // The shared 24-entry visit queue holds only twelve room dispatches.
    // Keep actual survey origins separately: a goal that was never reached
    // is not evidence, and a retraced floor is still a known floor.
    pub(super) fn mark(&mut self, at: BlockPos) {
        if self.surveyed.len() < HISTORY_LIMIT && !self.surveyed.contains(&at) {
            self.surveyed.push(at);
            self.repeated.clear();
            // Credit a region only on physical survey. Neither button
            // retries nor walking the same corridor can renew the budget.
            if self.regions.len() < REGION_LIMIT
                && !self.regions.iter().any(|p| p.dist_sqr(at) < 36)
            {
                self.regions.push(at);
            }
        }
        // Ignore in-place look, click and wait actions. A new survey clears
        // the window even when it did not earn another region credit.
        if self.repeated.back() != Some(&at) {
            if self.repeated.len() >= 6 {
                self.repeated.pop_front();
            }
            self.repeated.push_back(at);
            self.loop_checked = false;
        }
    }

    // At a blind threshold a successful return can be followed by a
    // one-tread retry that re-arms the very same door from the other side.
    // Require a compact circuit with two recurring stations. A single
    // out-and-back, an ordinary retrace or a turn in place does not count.
    pub(super) fn break_loop(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        branches: &mut Vec<BlockPos>,
        survey: usize,
    ) -> Option<Step> {
        let f = s.feet();
        if self.loop_checked
            || self.repeated.len() < 6
            || self.repeated.back() != Some(&f)
            || self.repeated.iter().any(|p| p.dist_sqr(f) > 36)
            || self.returning.is_some()
            || self.floors.last() != Some(&f)
        {
            return None;
        }
        let repeats = |p: &BlockPos| self.repeated.iter().filter(|q| *q == p).count() >= 2;
        if !repeats(&f) || !self.repeated.iter().any(|p| *p != f && repeats(p)) {
            return None;
        }

        // Never consume another planning slice while the normal retry
        // is waiting on the same tile, including the blind side.
        self.loop_checked = true;
        // Spend at most one path attempt on an unwalked witness. A failed
        // approach rotates behind the other exits as for a normal fork.
        if let Some((i, _)) = branches.iter().enumerate().find(|&(_, &q)| {
            f.dist_sqr(q) <= 18 * 18
                && !self.walked_near(w, q)
                && !self.known(w, q)
                && self.repeated.iter().all(|p| p.dist_sqr(q) >= 9)
        }) && let Some((tool, args)) = self.try_fork(s, w, branches, i, survey) {
            self.repeated.clear();
            self.loop_exits += 1;
            self.failed = None;
            return Some((tool, args.with("galleryLoopExit", true)));
        }

        // From the reachable side of the threshold, rejoin an older
        // witnessed aisle outside the loop. Use the ordinary complete,
        // dry branch check, which also rejects a fading iron door pulse.
        let q = self.floors.iter().rev().take(12).rev().copied().find(|&q| {
            f.dist_sqr(q) <= 16 * 16
                && self.repeated.iter().all(|p| p.dist_sqr(q) >= 16)
                && Endgame::room_cue(w, q) == Some(1)
        })?;
        let (tool, args) = branch_leg(s, w, q)?;
        self.repeated.clear();
        self.loop_exits += 1;
        self.failed = None;
        self.short_origin = None;
        self.last_short = None;
        self.returning = Some((q, s.tick));
        Some((tool, args.with("galleryReturn", true).with("galleryLoopExit", true)))
    }
    // Wide, branching structures spend multiple handoffs looking, opening
    // and passing each door. Fund at most four more per new six-block
    // region, with no extension for blind roof or column searches.
    pub(super) fn search_budget(&self, corridor: bool) -> usize {
        if corridor {
            BASE_SEARCH + REGION_CREDIT * self.regions.len()
        } else {
            BASE_SEARCH
        }
    }

    pub(super) fn known(&self, w: &dyn BlockView, p: BlockPos) -> bool {
        self.surveyed.iter().any(|q| p.y == q.y && nearby(w, p, *q))
    }

    // A ten-block walk through a hall usually produces a survey only at
    // its ends. The middle remains a legal return path, but it is a poor
    // first choice when a visibly fresh branch is also reachable. Never
    // let one floor discredit a gallery directly above or below it.
    pub(super) fn walked_near(&self, w: &dyn BlockView, p: BlockPos) -> bool {
        self.walked
            .iter()
            .rev()
            .any(|q| q.y == p.y && q.dist_sqr(p) <= 4 && nearby(w, p, *q))
    }

    // A short side door should not always win over a broad gallery.
    // Require another observed patch near the destination and continuous
    // level masonry. Unseen or disconnected floor beyond a broken wall
    // cannot justify a detour, jump, or a route through the last doorway.
    pub(super) fn open_span(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        door: BlockPos,
        seen: &[(u8, std::cmp::Reverse<i64>, BlockPos)],
    ) -> Option<(BlockPos, Step)> {
        let f = s.feet();
        if self.open_exits.len() >= 16
            || self.open_exits.contains(&door)
            || s.hurt_time > 0
            || s.health < 12.
            || s.using_item
            || s.screen_open
            || s.menu.is_some()
        {
            return None;
        }
        let mut tried = 0;
        for &(priority, _, q) in seen.iter().take(16) {
            if priority != 1
                || q.y != f.y
                || f.dist_sqr(q) < 49
                || self.walked_near(w, q)
                || q.dist_sqr(door) <= f.dist_sqr(door)
                || !seen.iter().any(|&(v, _, p)| {
                    v == 1 && p.y == q.y && (1..=8).contains(&p.dist_sqr(q)) && p.dist_sqr(f) >= 25
                })
            {
                continue;
            }
            tried += 1;
            if let Some((tool, args)) = checked_leg(s, w, q, false, |r| {
                r.moves.len() <= 15
                    && !runs_into_pack(s, w, r)
                    && r.moves.iter().all(|m| {
                        m.to.y == f.y
                            && m.to != door
                            && Endgame::room_cue(w, m.to) == Some(1)
                            && w.block(m.to).is_some_and(|b| !b.id.ends_with("_door"))
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.fuse_lit || e.targeting_me)
                                    && e.pos.distance_sqr(m.to.center()) < 49.
                            })
                    })
            }) {
                self.open_exits.push(door);
                return Some((q, (tool, args.with("openGallery", true))));
            }
            if tried >= 2 {
                break;
            }
        }
        None
    }

    // An open hall can provide a new visible floor on every leg, starving
    // the other wings indefinitely. Give one older witness a turn before it
    // goes out of leg range, or before walking over known ground again.
    // Never split a fresh local run just to visit a neighbouring floor tile.
    pub(super) fn due_fork(
        &self,
        w: &dyn BlockView,
        branches: &[BlockPos],
        at: BlockPos,
        next: BlockPos,
        survey: usize,
    ) -> Option<usize> {
        if self.last_fork.is_some_and(|n| survey.saturating_sub(n) < 4) {
            return None;
        }
        let stale = self.walked_near(w, next);
        branches.iter().position(|&p| {
            let distance = at.dist_sqr(p);
            (6 * 6..=18 * 18).contains(&distance)
                && !self.walked_near(w, p)
                && !self.known(w, p)
                && p.dist_sqr(next) > if stale { distance } else { 18 * 18 }
        })
    }

    pub(super) fn try_fork(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        branches: &mut Vec<BlockPos>,
        i: usize,
        survey: usize,
    ) -> Option<Step> {
        let q = branches.remove(i);
        if Endgame::room_cue(w, q) != Some(1) {
            return None;
        }
        self.last_fork = Some(survey);
        if let Some(step) = branch_leg(s, w, q) {
            self.fork_turns += 1;
            return Some(step);
        }
        // A closed door or path budget can change on the next turn.
        branches.push(q);
        None
    }

    // Loop erasure at a junction can reduce the return path to a
    // single tread even with many remembered wings beyond one leg.
    // Use real floor contacts as stepping stones, never a guessed
    // bearing or an incomplete route. A second leg requires arrival.
    pub(super) fn rejoin(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        branches: &[BlockPos],
    ) -> Option<Step> {
        let f = s.feet();
        let continuation = self.reconnect.take().filter(|&(at, _, _)| at == f);
        if (continuation.is_none() && (self.floors.len() > 1 || self.retries(s) == 0))
            || self.floors.last() != Some(&f)
            || self.returning.is_some()
            || self.rejoined.len() >= 16
            || s.health < 12. || s.hurt_time > 0 || s.using_item || s.menu.is_some() || s.screen_open
        {
            return None;
        }

        let mut choices = Vec::new();
        for &wing in branches {
            let distance = f.dist_sqr(wing);
            if !(9..=64 * 64).contains(&distance)
                || self.rejoined.contains(&(f,wing))
                || self.walked_near(w, wing)
                || self.known(w, wing)
                || Endgame::room_cue(w, wing) != Some(1)
            {
                continue;
            }
            let follow = continuation.is_some_and(|(_, prior, _)| prior == wing);
            // Prefer the closest untried wing, then keep advancing on the
            // same one through an older, already explored aisle.
            choices.push((!follow, distance, wing));
        }
        choices.sort_by_key(|&(other, d, _)| (other, d));
        if continuation.is_none() && !choices.is_empty() {
            // The ordinary branch loop already tried near witnesses at
            // this dead end. Do not keep spending both attempts on them.
            choices.sort_by_key(|&(_, d, _)| d <= 18 * 18);
            let offset = self.retries(s).saturating_sub(1) % choices.len();
            choices.rotate_left(offset);
        }
        let mut attempts = 0;
        for (other, distance, wing) in choices {
            let left = if other { 4 } else { continuation?.2 };
            let stops: Vec<_> = if distance <= 18 * 18 {
                vec![wing]
            } else {
                if left == 0 { continue; }
                let mut candidates: Vec<_> = self.walked.iter().copied().filter(|&p| {
                    (16..=14 * 14).contains(&p.dist_sqr(f))
                        && p.dist_sqr(wing) + 7 * 7 < distance
                        && !self.rejoined.contains(&(p, wing))
                }).collect();
                candidates.sort_by_key(|p| p.dist_sqr(wing));
                let Some(&best) = candidates.first() else { continue };
                // An old corner might be behind a closed door. Prefer a
                // separate shorter stop for the second attempt.
                std::iter::once(best).chain(
                    candidates.iter().copied().find(|p| p.dist_sqr(best) >= 16)
                ).collect()
            };
            for stop in stops {
                if Endgame::room_cue(w, stop) != Some(1) { continue; }
                let step = branch_leg(s, w, stop);
                attempts += 1;
                if let Some((tool, args)) = step {
                    self.rejoined.push((f,wing));
                    if stop != wing {
                        self.reconnect = Some((stop, wing, left - 1));
                    }
                    self.failed = None;
                    return Some((tool, args.with("galleryRejoin", true)));
                }
                if attempts == 2 { return None; }
            }
        }
        None
    }

    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("treads", self.floors.len())
            .with("forkTurns", self.fork_turns)
            .with("loopExits", self.loop_exits)
            .with("branchRejoins", self.rejoined.len())
            .with("openExits", self.open_exits.len())
            .with("surveyed", self.surveyed.len())
            .with("regions", self.regions.len())
            .with("failedSurveys", self.failed.map_or(0, |(_, _, n)| n))
            .with("searchLimited", self.limited)
            .with("returning", self.returning.map(|(p, _)| p.arr()))
            .with("previous", self.floors.iter().rev().nth(1).map(|p| p.arr()))
    }

    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !s.on_ground || s.in_water || s.in_lava || s.vehicle.is_some() || !s.pos.is_finite() {
            return;
        }
        let f = s.feet();
        if self.retries(s) == 0 {
            self.failed = None;
        }
        if self.returning.is_none() && self.floors.last() == Some(&f) {
            return;
        }
        if let Some((to, tick)) = self.returning {
            if f != to && s.tick >= tick && s.tick - tick < 140 {
                return;
            }
            if let Some(from) = self.short_origin.take()
                && f == to
                && s.tick.checked_sub(tick).is_some_and(|dt| dt < 140)
                && self.last_short == Some((to, tick))
                && Endgame::room_cue(w, to) == Some(1)
            {
                if self.short_receipts.len() >= 16 {
                    self.short_receipts.pop_front();
                }
                self.short_receipts.push_back((from, to, s.tick));
            }
            self.returning = None;
        }
        if Endgame::room_cue(w, f) != Some(1) || w.block(f).is_none_or(|b| b.id.ends_with("_door"))
        {
            return;
        }
        // Retain actual contacts independently of the loop-erased return
        // path. This memory ranks choices only. It cannot authorize a walk,
        // suppress a portal cue, or grant more exploration budget.
        if self.walked.len() >= HISTORY_LIMIT {
            self.walked.pop_front();
        }
        self.walked.push_back(f);
        // Erase loops only on a confirmed arrival. A route request may be
        // cut short by a closing door, a moving mob or a combat interruption.
        if let Some(i) = self.floors.iter().position(|&p| p == f) {
            self.floors.truncate(i + 1);
        } else {
            if self.floors.len() == HISTORY_LIMIT {
                self.floors.remove(0);
            }
            self.floors.push(f);
        }
    }

    pub(super) fn retries(&self, s: &Snapshot) -> usize {
        self.failed
            .filter(|&(f, t, _)| f == s.feet() && s.tick >= t && s.tick - t <= 100)
            .map_or(0, |(_, _, n)| n)
    }

    // Only the initial miss with a witnessed way back gets a fresh
    // handoff. Two confirmed short returns also demonstrate a backtrack
    // even if a search outside room_leg consumed the slice. Avoid the
    // ordinary campaign failure delay at every tread on the way out.
    pub(super) fn defer_retrace(&self, s: &Snapshot) -> bool {
        (self.limited || self.consecutive_returns(s))
            && self.returning.is_none()
            && self.failed == Some((s.feet(), s.tick, 1))
            && self.floors.len() >= 2
            && self.floors.last() == Some(&s.feet())
    }

    pub(super) fn exhausted(&mut self, s: &Snapshot) {
        if self.returning.is_none() {
            self.cut_short = self.limited;
            self.failed = Some((s.feet(), s.tick, self.retries(s) + 1));
        }
    }

    pub(super) fn back(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.retrace(s, w, false)
    }

    // Planning into a sealed branch can exhaust the shared path budget
    // outside room_leg. Such failures do not set "limited". Two joined,
    // recent returns also prove the pattern without guessing which search
    // ran out of time. An unacknowledged target cannot contribute.
    fn consecutive_returns(&self, s: &Snapshot) -> bool {
        let mut receipts = self.short_receipts.iter().rev();
        let Some(&(via, to, at)) = receipts.next() else {
            return false;
        };
        let Some(&(start, prior, then)) = receipts.next() else {
            return false;
        };
        to == s.feet()
            && via == prior
            && start != to
            && at > then
            && at - then <= 140
            && s.tick.checked_sub(at).is_some_and(|age| age <= 100)
    }

    // Repeated unsuccessful searches across the same chasm cost a fresh
    // retry at every tread. Bundle at most four contiguous, witnessed flat
    // steps after actually arriving on the last short return. Stop at
    // junctions so a new sight scan still runs there.
    fn short_span(&self, s: &Snapshot, w: &dyn BlockView, end: usize) -> usize {
        let mut from = s.feet();
        if !(self.cut_short || self.consecutive_returns(s))
            || self.retries(s) == 0
            || self.floors.last() != Some(&from)
            || !self
                .last_short
                .is_some_and(|(p, t)| p == from && s.tick.checked_sub(t).is_some_and(|d| d <= 140))
        {
            return 1;
        }
        let mut span = 0;
        for &p in self.floors[..end].iter().rev().take(4) {
            if p.y != from.y
                || !(1..=2).contains(&from.dist_sqr(p))
                || Endgame::room_cue(w, p) != Some(1)
                || !stronghold_visible(s, w, p.down())
            {
                break;
            }
            span += 1;
            // Hidden structure can veto skipping a survey, never supply
            // a target. Also catch a stair or doorway beside a known floor.
            if [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(x, z)| {
                let q = p.offset(x, 0, z);
                w.block(q).is_none_or(|b| b.id.ends_with("_door"))
                    || [-1, 0, 1].into_iter().any(|dy| {
                        let side = q.offset(0, dy, 0);
                        match Endgame::room_cue(w, side) {
                            Some(0) => true,
                            Some(1) => !self.known(w, side) && !self.floors.contains(&side),
                            _ => false,
                        }
                    })
            }) {
                break;
            }
            from = p;
        }
        span.max(1)
    }

    // A spiral's next landing is often inside both exclusion radii
    // although it is on a different level. Require a seen smooth half
    // step and an unvisited full tread immediately below, with no edits
    // or detours. Do not reverse back down a flight we just climbed.
    pub(super) fn spiral_down(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if self.returning.is_some() || !dry(w, f) {
            return None;
        }
        let slab = |p: BlockPos| {
            w.block(p.down()).is_some_and(|b| {
                b.id == "smooth_stone_slab" && b.collision == 0.5 && b.fluid == Fluid::None
            })
        };
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1), (0, 0)] {
            let mid = f.offset(x, 0, z);
            if !slab(mid)
                || !dry(w, mid)
                || !stronghold_visible(s, w, mid.down())
                || (mid != f && Endgame::room_cue(w, f) != Some(1))
            {
                continue;
            }
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let q = mid.offset(dx, -1, dz);
                if q == f.down()
                    || self.floors.contains(&q)
                    || self.surveyed.contains(&q)
                    || Endgame::room_cue(w, q) != Some(1)
                    || !w
                        .block(q.down())
                        .is_some_and(|b| b.full() && b.id.ends_with("stone_bricks"))
                    // From an off-centre door exit the first half slab can
                    // hide both centre rays. Require a real, unobstructed
                    // ray to the same landing, even at the exposed edge.
                    || (!stronghold_visible(s, w, q.down())
                        && crate::interact::exposed_hit(w, s.eye(), q.down()).is_none())
                    || ![mid, q].into_iter().all(|p| {
                        w.block(p).is_some_and(|b| b.is_air())
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.fuse_lit || e.targeting_me)
                                    && e.pos.distance_sqr(p.center()) < 16.
                            })
                    })
                {
                    continue;
                }
                if let Some((tool, args)) = checked_leg(s, w, q, false, |r| {
                    (mid == f && r.moves.len() == 1 || r.moves.len() == 2 && r.moves[0].to == mid)
                        && r.moves.last().is_some_and(|m| m.from == mid && m.to == q)
                }) {
                    self.returning = Some((q, s.tick));
                    return Some((tool, args.with("gallerySpiral", true)));
                }
            }
        }
        None
    }

    // Looking down the straight staircase often reveals just the next
    // tread. A whole survey radius at the same elevation is too coarse.
    pub(super) fn stair_step(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if self.returning.is_some() || Endgame::room_cue(w, f) != Some(1) {
            return None;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for dy in [-1, 0] {
                let q = f.offset(dx, dy, dz);
                if !w
                    .block(q.down())
                    .is_some_and(|b| b.id == "cobblestone_stairs")
                    || !stair_center(w, q)
                    || !stronghold_visible(s, w, q.down())
                    || self.surveyed.contains(&q)
                    || self.floors.contains(&q)
                    || s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.fuse_lit || e.targeting_me)
                            && e.pos.distance_sqr(q.center()) < 16.
                    })
                {
                    continue;
                }
                if let Some((tool, args)) = checked_leg(s, w, q, false, |r| r.moves.len() == 1) {
                    self.returning = Some((q, s.tick));
                    return Some((tool, args.with("galleryStair", true)));
                }
            }
        }
        None
    }

    // The near rail can occlude the first descending tread. Recenter
    // through a seen two-high gap, then inspect from that exact floor.
    pub(super) fn barred_gap(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if self.returning.is_some() || Endgame::room_cue(w, f) != Some(1) {
            return None;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for side in [0, -1, 1] {
                let mid = f.offset(side * dz, 0, side * dx);
                let gap = mid.offset(dx, 0, dz);
                if self.surveyed.contains(&gap)
                    || self.floors.contains(&gap)
                    || !w.block(gap.up().up()).is_some_and(|b| b.id == "iron_bars")
                    || ![-1, 1].into_iter().all(|k| {
                        w.block(gap.offset(k * dz, 0, k * dx))
                            .is_some_and(|b| b.id == "iron_bars")
                    })
                    || ![mid, gap].into_iter().all(|q| {
                        Endgame::room_cue(w, q) == Some(1)
                            && w.block(q).is_some_and(|b| b.is_air())
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.fuse_lit || e.targeting_me)
                                    && e.pos.distance_sqr(q.center()) < 16.
                            })
                    })
                {
                    continue;
                }
                let to = if side == 0 { gap } else { mid };
                let rail = if side == 0 {
                    gap.up().up()
                } else {
                    f.offset(dx, 1, dz)
                };
                if !stronghold_visible(s, w, to.down()) || !stronghold_visible(s, w, rail) {
                    continue;
                }
                if let Some((tool, args)) = checked_leg(s, w, to, false, |r| {
                    r.moves.len() == 1 && r.moves[0].to == to
                }) {
                    self.returning = Some((to, s.tick));
                    return Some((tool, args.with("galleryBarGap", true)));
                }
            }
        }
        None
    }

    // A row of half-slabs beside a chest can mask every new floor ray.
    // The first dry side tile is too close for the ordinary survey, but
    // permits a fresh view along the aisle. Move only to the visible tile.
    pub(super) fn around_slab(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if Endgame::room_cue(w, f) != Some(1)
            || self.returning.is_some()
            || self
                .slab_peek
                .is_some_and(|(q, t)| q == f && s.tick.saturating_sub(t) < 100)
        {
            return None;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let slab = f.offset(dx, 0, dz);
            if !w.block(slab).is_some_and(|b| {
                b.id == "stone_brick_slab" && b.collision == 0.5 && b.fluid == Fluid::None
            }) || !stronghold_visible(s, w, slab)
            {
                continue;
            }
            for sign in [-1, 1] {
                let to = f.offset(dz * sign, 0, dx * sign);
                if self.surveyed.contains(&to)
                    || self.floors.contains(&to)
                    || !stronghold_visible(s, w, to.down())
                    || !(0..=1).all(|i| {
                        let q = to.offset(i * dx, 0, i * dz);
                        Endgame::room_cue(w, q) == Some(1)
                            && w.block(q.down()).is_some_and(|b| b.full())
                            && w.block(q).is_some_and(|b| !b.id.ends_with("_door"))
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.targeting_me || e.fuse_lit)
                                    && e.pos.distance_sqr(q.center()) < 16.
                            })
                    })
                {
                    continue;
                }
                if let Some((tool, args)) = checked_leg(s, w, to, false, |r| r.moves.len() == 1) {
                    self.slab_peek = Some((f, s.tick));
                    return Some((tool, args.with("gallerySlabPeek", true)));
                }
            }
        }
        None
    }

    // A grounded bottom slab occupies the floored feet cell. Surveying
    // from that cell would fail the normal dry-room gate. Recover only
    // onto a directly adjacent full tread we stood on before this step.
    pub(super) fn off_slab(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        use crate::path::{self, Goal, PathContext};
        let f = s.feet();
        let from = path::executor::standing_pos(s, w);
        let to = *self.floors.last()?;
        if from != f.up()
            || (s.pos.y - f.y as f64 - 0.5).abs() > 0.01
            || !w.block(f).is_some_and(|b| {
                matches!(b.id.as_str(), "smooth_stone_slab" | "stone_brick_slab")
                    && b.collision == 0.5
            })
            || !dry(w, from)
            || (to.y != f.y && to.y != from.y)
            || (to.x - f.x).abs() + (to.z - f.z).abs() != 1
            || Endgame::room_cue(w, to) != Some(1)
            || !w.block(to.down()).is_some_and(|b| b.collision == 1.)
            || w.block(to).is_none_or(|b| b.id.ends_with("_door"))
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(to.center()) < 16.
            })
            || self
                .returning
                .is_some_and(|(_, t)| s.tick.checked_sub(t).is_some_and(|dt| dt < 40))
        {
            return None;
        }
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.max_fall = 1;
        let route = path::plan(&ctx, from, &Goal::Block(to), 24);
        if !route.complete
            || route.moves.len() != 1
            || !route.moves[0].breaks.is_empty()
            || route.moves[0].place.is_some()
        {
            return None;
        }
        self.returning = Some((to, s.tick));
        let (tool, args) = travel(to);
        Some((
            tool,
            args.with("allowSprint", false)
                .with("gallerySlabReturn", true),
        ))
    }

    // An escape can append the same approach all over again. After an
    // actual short return and a later reversal, prefer a nearby witnessed
    // landing around the turn instead of replaying the same corridor.
    fn alternate(&mut self, s: &Snapshot, w: &dyn BlockView, end: usize) -> Option<Step> {
        let f = s.feet();
        let next = *self.floors[..end].last()?;
        if next.y != f.y
            || self.floors.last() != Some(&f)
            || !self.short_receipts.iter().any(|&(a, b, t)| {
                a == f && b == next && s.tick.checked_sub(t).is_some_and(|dt| dt <= 400)
            })
        {
            return None;
        }
        let dx = next.x - f.x;
        let dz = next.z - f.z;
        let mut attempts = 0;
        for &q in self.floors[..end].iter().rev().take(11).skip(3).rev() {
            if q.y != f.y
                || f.dist_sqr(q) > 64
                || Endgame::room_cue(w, q) != Some(1)
                || ((q.x - f.x) * dz - (q.z - f.z) * dx).abs() < 2
            {
                continue;
            }
            attempts += 1;
            if let Some((tool, args)) = checked_leg(s, w, q, false, |route| {
                route.moves.len() <= 8
                    && !runs_into_pack(s, w, route)
                    && route.moves.iter().all(|m| {
                        m.to.y == f.y
                            && Endgame::room_cue(w, m.to) == Some(1)
                            && w.block(m.to).is_some_and(|b| !b.id.ends_with("_door"))
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.targeting_me || e.fuse_lit)
                                    && e.pos.distance_sqr(m.to.center()) < 16.
                            })
                    })
            }) {
                self.last_short = None;
                self.short_origin = None;
                self.failed = None;
                self.returning = Some((q, s.tick));
                return Some((
                    tool,
                    args.with("galleryReturn", true)
                        .with("galleryAlternate", true),
                ));
            }
            if attempts >= 2 {
                break;
            }
        }
        None
    }

    pub(super) fn retrace(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        nearest: bool,
    ) -> Option<Step> {
        let f = s.feet();
        if let Some((_, tick)) = self.returning {
            if s.tick >= tick && s.tick - tick < 140 {
                return None;
            }
            self.returning = None;
        }
        // Try an older tile first. A closed door or changed terrain can
        // make the near-side threshold the farthest safe stop.
        let end = self.floors.len() - usize::from(self.floors.last() == Some(&f));
        if nearest
            && self.cut_short
            && self.retries(s) > 0
            && let Some(step) = self.alternate(s, w, end)
        {
            return Some(step);
        }
        let order = if nearest {
            [1, 2, 3, 5, 8, 12]
        } else {
            [12, 8, 5, 3, 2, 1]
        };
        let span = if nearest {
            self.short_span(s, w, end)
        } else {
            1
        };
        for i in (span > 1).then_some(span).into_iter().chain(order) {
            if i >= end && i != 12 && i != span {
                continue;
            }
            let Some(&to) = self.floors[..end].get(end.saturating_sub(i)) else {
                continue;
            };
            if f.dist_sqr(to) > 16 * 16 || Endgame::room_cue(w, to) != Some(1) {
                continue;
            }
            if let Some((tool, args)) = checked_leg(s, w, to, false, |route| {
                route.moves.len() <= 18
                    && !runs_into_pack(s, w, route)
                    && (span == 1 || i != span || {
                        // A diagonal may elide one or more corners in a
                        // zigzag. Require an ordered subsequence of the
                        // same rechecked span, never a parallel aisle.
                        let mut treads = self.floors[..end].iter().rev().take(span);
                        route.moves.iter().all(|m| {
                            treads.any(|p| *p == m.to)
                                && (m.from.x == m.to.x
                                    || m.from.z == m.to.z
                                    || route.moves.len() == span
                                    || [
                                        BlockPos::new(m.from.x, m.from.y, m.to.z),
                                        BlockPos::new(m.to.x, m.from.y, m.from.z),
                                    ]
                                    .into_iter()
                                    .all(|p| dry(w, p) && steady_tread(w, p)))
                        })
                    })
                    && route.moves.iter().all(|m| {
                        steady_tread(w, m.to)
                            && !s.entities.iter().any(|e| {
                                e.alive
                                    && (e.hostile || e.targeting_me || e.fuse_lit)
                                    && e.pos.distance_sqr(m.to.center()) < 16.
                            })
                    })
            }) {
                self.last_short = (nearest && self.retries(s) > 0).then_some((to, s.tick));
                self.short_origin = self.last_short.map(|_| f);
                self.failed = None;
                self.returning = Some((to, s.tick));
                return Some((tool, args.with("galleryReturn", true)));
            }
        }
        None
    }
}

pub(super) fn branch_leg(s: &Snapshot, w: &dyn BlockView, q: BlockPos) -> Option<Step> {
    checked_leg(s, w, q, false, |route| {
        route.moves.len() <= 18
            && !runs_into_pack(s, w, route)
            && route.moves.iter().all(|m| {
                steady_tread(w, m.to)
                    && !s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.targeting_me || e.fuse_lit)
                            && e.pos.distance_sqr(m.to.center()) < 16.
                    })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;
    #[test]
    fn a_mineshaft_rail_is_walkable_but_is_not_a_support_or_a_dry_waterlogged_exit() {
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        let s = Snapshot { pos: f.bottom_center(), on_ground: true, ..Default::default() };
        for x in 0..=5 {
            w.set(f.offset(x, -1, 0), "stone_bricks");
        }
        for id in ["rail", "powered_rail", "detector_rail", "activator_rail"] {
            w.set(f, &format!("minecraft:{id}[shape=north_south,waterlogged=false]"));
            assert!(dry(&w, f), "{id}");
            assert!(!dry(&w, f.up()));
            assert!(branch_leg(&s, &w, f.offset(5, 0, 0)).is_some());
            w.set(f, &format!("minecraft:{id}[shape=east_west,waterlogged=true]"));
            assert!(!dry(&w, f));
        }
    }

    #[test]
    fn survey_budget_only_rewards_distinct_observed_regions_and_stays_bounded() {
        let mut trail = Trail::default();
        let f = BlockPos::new(0, 64, 0);
        assert_eq!(trail.search_budget(true), 192);
        for i in 0..500 {
            trail.mark(f.offset(i % 6, 0, 0));
        }
        assert_eq!(trail.search_budget(true), 196);
        trail.mark(f.offset(0, -6, 0));
        assert_eq!(trail.search_budget(true), 200);
        for i in 1..=200 {
            trail.mark(f.offset(i * 6, 0, 0));
        }
        assert_eq!(trail.search_budget(true), 384);
        assert_eq!(trail.search_budget(false), 192);
    }

    #[test]
    fn room_walk_does_not_reverse_into_pursuers_or_a_visible_creeper() {
        use crate::snapshot::EntityInfo;
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        let to = f.offset(9, 0, 0);
        let away = f.offset(-5, 0, 0);
        for x in -5..=9 {
            w.set(f.offset(x, -1, 0), "stone_bricks");
        }
        let mut s = Snapshot {
            on_ground: true,
            pos: f.bottom_center(),
            ..Default::default()
        };
        let enemy = |id: i32, kind: &str, x: i32, z: i32| EntityInfo {
            id,
            kind: format!("minecraft:{kind}"),
            hostile: true,
            alive: true,
            height: 0.3,
            pos: f.offset(x, 0, z).bottom_center(),
            ..Default::default()
        };
        let walk = |s: &Snapshot, w: &GridWorld, p| {
            Endgame {
                sight_corridor: true,
                ..Default::default()
            }
            .room_leg(s, w, p, false)
        };
        s.entities.push(enemy(1, "silverfish", 6, 0));
        assert!(walk(&s, &w, to).is_some());
        s.entities.push(enemy(2, "silverfish", 7, 1));
        assert!(walk(&s, &w, to).is_none());
        assert!(walk(&s, &w, away).is_some());
        s.entities = vec![enemy(3, "creeper", 6, 2)];
        assert!(walk(&s, &w, to).is_none());
        for x in 0..=9 {
            for y in 0..=1 {
                w.set(f.offset(x, y, 1), "stone_bricks");
            }
        }
        assert!(walk(&s, &w, to).is_some());
    }

    #[test]
    fn slab_aisle_uses_a_witnessed_side_tread_then_resurveys_from_there() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(0, 64, 0);
            let side = f.offset(dz, 0, dx);
            let mut s = Snapshot {
                on_ground: true,
                pos: f.bottom_center(),
                ..Default::default()
            };
            for i in 0..=5 {
                for start in [f, side] {
                    w.set(start.offset(i * dx, -1, i * dz), "stone_bricks");
                }
                if (1..=3).contains(&i) {
                    w.set(
                        f.offset(i * dx, 0, i * dz),
                        "stone_brick_slab[type=bottom,waterlogged=false]",
                    );
                }
            }
            let mut trail = Trail::default();
            trail.mark(f);
            assert!(trail.known(&w, side));
            w.set(side, "water");
            assert!(trail.around_slab(&s, &w).is_none());
            w.set(side, "air");
            w.set(side.offset(dx, 0, dz), "lava");
            assert!(trail.around_slab(&s, &w).is_none());
            w.set(side.offset(dx, 0, dz), "air");
            let (tool, args) = trail.around_slab(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("x"), Some(side.x.into()));
            assert_eq!(args.i("z"), Some(side.z.into()));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert!(trail.around_slab(&s, &w).is_none());
            s.pos = side.bottom_center();
            let mut policy = Endgame {
                gallery: trail,
                sight_corridor: true,
                ..Default::default()
            };
            let (_, goal) = policy.sight_room(&s, &w, false).unwrap();
            let forward = goal.i("x").unwrap() * dx as i64 + goal.i("z").unwrap() * dz as i64;
            assert_eq!(forward, 5);
        }
    }

    #[test]
    fn barred_gap_reveals_only_a_dry_brick_lined_stair() {
        let mut w = GridWorld::flat();
        let gap = BlockPos::new(0, 64, 0);
        let mut s = Snapshot {
            on_ground: true,
            pos: gap.offset(-1, 0, -1).bottom_center(),
            ..Default::default()
        };
        for x in -1..=1 {
            w.set(gap.offset(x, -1, -1), "stone_bricks");
            w.set(gap.offset(x, -1, 0), "stone_bricks");
            for y in 0..=2 {
                if x != 0 || y == 2 {
                    w.set(gap.offset(x, y, 0), "iron_bars");
                }
            }
        }
        let mut trail = Trail::default();
        w.set(gap, "iron_bars");
        assert!(trail.barred_gap(&s, &w).is_none());
        w.set(gap, "air");
        let (_, align) = trail.barred_gap(&s, &w).unwrap();
        assert_eq!(align.i("x"), Some(0));
        assert_eq!(align.i("z"), Some(-1));
        s.pos = gap.offset(0, 0, -1).bottom_center();
        trail.observe(&s, &w);
        let (_, args) = trail.barred_gap(&s, &w).unwrap();
        assert_eq!(args.b("galleryBarGap"), Some(true));
        assert_eq!(args.b("allowBreak"), Some(false));
        s.pos = gap.bottom_center();
        trail.observe(&s, &w);
        let mut policy = Endgame {
            gallery: trail,
            sight_corridor: true,
            ..Default::default()
        };
        for i in 0..4 {
            let p = gap.offset(0, -i, 1 + i);
            for x in -1..=1 {
                w.set(
                    p.offset(x, -1, 0),
                    "cobblestone_stairs[facing=north,half=bottom,shape=straight,waterlogged=false]",
                );
                w.set(p.offset(x, 0, 0), "air");
                w.set(p.offset(x, 1, 0), "air");
                w.set(p.offset(x, 2, 0), "air");
            }
            assert_eq!(Endgame::room_cue(&w, p), None);
            for x in [-2, 2] {
                for y in 0..=5 {
                    w.set(p.offset(x, y, 0), "stone_bricks");
                }
            }
            assert_eq!(Endgame::room_cue(&w, p), Some(1));
        }
        let (_, mut goal) = policy.sight_room(&s, &w, false).unwrap();
        if goal.i("y") == Some(64) {
            assert_eq!(goal.i("z"), Some(1));
            s.pos = gap.offset(0, 0, 1).bottom_center();
            policy.gallery.observe(&s, &w);
            goal = policy.sight_room(&s, &w, false).unwrap().1;
        }
        assert!(goal.i("y").unwrap() < 64, "{goal:?}");
        assert_eq!(goal.b("allowBreak"), Some(false));
        assert_eq!(goal.i("maxFall"), Some(1));
    }

    #[test]
    fn walk_through_a_hall_prefers_an_unseen_turn_even_after_loop_erasure() {
        let f = BlockPos::new(0, 64, 0);
        for (x, z) in [(1, 0), (-1, 0), (0, -1), (0, 1)] {
            for outcome in ["fresh", "blocked", "portal"] {
                let mut policy = Endgame {
                    sight_corridor: true,
                    ..Default::default()
                };
                let mut s = Snapshot {
                    on_ground: true,
                    ..Default::default()
                };
                let mut w = GridWorld::flat();
                let hall = |i| f.offset(i * x, 0, i * z);
                let turn = f.offset(-5 * z, 0, 5 * x);
                for i in 0..=10 {
                    w.set(hall(i).down(), "stone_bricks");
                }
                w.set(turn.down(), "stone_bricks");
                for i in (0..=10).chain((0..10).rev()) {
                    s.pos = hall(i).bottom_center();
                    policy.gallery.observe(&s, &w);
                }
                assert_eq!(policy.gallery.floors, vec![f]);
                assert!(policy.gallery.walked_near(&w, hall(9)));
                assert!(!policy.gallery.walked_near(&w, hall(9).down()));
                assert!(!policy.gallery.known(&w, hall(9)));
                if outcome == "blocked" {
                    w.set(turn.down(), "lava");
                } else if outcome == "portal" {
                    w.set(hall(9).down(), "end_portal_frame");
                }
                let (tool, args) = policy.sight_room(&s, &w, false).unwrap();
                assert_eq!(tool, "baritone.goto");
                let target = BlockPos::new(
                    args.i("x").unwrap() as i32,
                    args.i("y").unwrap() as i32,
                    args.i("z").unwrap() as i32,
                );
                assert_eq!(
                    target,
                    match outcome {
                        "fresh" => turn,
                        "blocked" => hall(10),
                        _ => hall(9),
                    },
                    "{outcome}"
                );
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
            }
        }
    }

    #[test]
    fn an_observed_parallel_aisle_keeps_its_turn_across_a_wall() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            let mut trail = Trail::default();
            let f = BlockPos::new(0, 64, 0);
            let next = f.offset(10 * dx, 0, 10 * dz);
            let fork = f.offset(-10 * dx, 0, -10 * dz);
            let old = fork.offset(-2 * dz, 0, 2 * dx);
            let middle = fork.offset(-dz, 0, dx);
            trail.mark(old);
            trail.walked.push_back(old);
            for q in [old, fork, next] {
                w.set(q.down(), "stone_bricks");
            }
            assert!(trail.known(&w, fork) && trail.walked_near(&w, fork));
            w.set(middle, "stone_bricks");
            assert!(trail.known(&w, fork));
            w.set(middle.up(), "stone_bricks");
            assert!(!trail.known(&w, fork) && !trail.walked_near(&w, fork));
            assert_eq!(trail.due_fork(&w, &[fork], f, next, 1), Some(0));
            let side = fork.offset(dx, 0, dz);
            assert!(nearby(&w, old, side));
            for h in 0..=1 {
                w.set(middle.offset(dx, h, dz), "stone_bricks");
            }
            assert!(!nearby(&w, old, side));
            assert!(!nearby(&w, side, old));
            assert!(trail.known(&w, old) && trail.walked_near(&w, old));
        }
    }

    #[test]
    fn repeated_threshold_chooses_a_witnessed_fork_or_an_older_dry_aisle() {
        let at = BlockPos::new(0, 64, 0);
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let p = |i| at.offset(dx * i, 0, dz * i);
            for case in ["fork", "back", "wet", "new", "first", "clicks"] {
                let s = Snapshot {
                    pos: at.bottom_center(),
                    on_ground: true,
                    ..Default::default()
                };
                let mut w = GridWorld::flat();
                let mut trail = Trail::default();
                for i in -8..=3 {
                    w.set(p(i).down(), "stone_bricks");
                    if i <= 0 {
                        trail.floors.push(p(i));
                        trail.walked.push_back(p(i));
                    }
                    trail.mark(p(i));
                }
                let fork = at.offset(-5 * dz, 0, 5 * dx);
                w.set(fork.down(), "mossy_stone_bricks");
                let mut branches = vec![fork];
                // Alternating threshold and alignment tiles, separated
                // by one iron door. Only the near side has the old aisle.
                let budget = trail.search_budget(true);
                trail.repeated.clear();
                for i in [3, 2, -1, 0, 3, 2, -1, 0] {
                    trail.mark(p(i));
                    if case == "first" && i == 0 {
                        break;
                    }
                }
                match case {
                    "wet" => {
                        w.set(fork, "water");
                        for i in -8..=-3 {
                            w.set(p(i), "water");
                        }
                    }
                    "back" => trail.walked.push_back(fork),
                    "new" => {
                        trail.mark(at.offset(dz, 0, -dx));
                        trail.mark(at);
                    }
                    "clicks" => {
                        trail.repeated.clear();
                        for _ in 0..12 {
                            trail.mark(at);
                        }
                    }
                    _ => {}
                }
                let result = trail.break_loop(&s, &w, &mut branches, 20);
                assert_eq!(trail.search_budget(true), budget);
                if matches!(case, "fork" | "back") {
                    let (_, args) = result.unwrap();
                    let to = if case == "fork" { fork } else { p(-8) };
                    assert_eq!(args.i("x"), Some(to.x as i64));
                    assert_eq!(args.i("z"), Some(to.z as i64));
                    assert_eq!(args.b("allowBreak"), Some(false));
                    assert_eq!(args.b("allowPlace"), Some(false));
                    assert_eq!(args.b("galleryLoopExit"), Some(true));
                    assert_eq!(trail.returning.is_some(), case == "back");
                    assert_eq!(trail.floors.last(), Some(&at));
                    assert!(trail.break_loop(&s, &w, &mut branches, 21).is_none());
                } else {
                    assert!(result.is_none(), "{case}");
                    assert_eq!(trail.loop_exits, 0);
                }
            }
        }
    }

    #[test]
    fn a_long_fresh_hall_cannot_strand_an_older_reachable_exit() {
        let at = BlockPos::new(0, 64, 0);
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for case in ["fork", "taken", "wet", "frame", "cooldown"] {
                let mut w = GridWorld::flat();
                let s = Snapshot {
                    pos: at.bottom_center(),
                    on_ground: true,
                    ..Default::default()
                };
                let forward = at.offset(10 * dx, 0, 10 * dz);
                let old = at.offset(-12 * dx, 0, -12 * dz);
                let mut policy = Endgame {
                    sight_corridor: true,
                    room_branches: vec![old],
                    ..Default::default()
                };
                w.set(at.down(), "stone_bricks");
                w.set(forward.down(), "stone_bricks");
                w.set(old.down(), "mossy_stone_bricks");
                match case {
                    "taken" => policy.gallery.walked.push_back(old),
                    "wet" => w.set(old, "water"),
                    "frame" => w.set(forward.down(), "end_portal_frame"),
                    "cooldown" => policy.gallery.last_fork = Some(0),
                    _ => {}
                }
                let (_, goal) = policy.sight_room(&s, &w, false).unwrap();
                let to = if case == "fork" { old } else { forward };
                assert_eq!(goal.i("x"), Some(to.x as i64), "{case}");
                assert_eq!(goal.i("z"), Some(to.z as i64), "{case}");
                assert_eq!(goal.b("allowBreak"), Some(false));
                assert_eq!(goal.b("allowPlace"), Some(false));
                assert_eq!(policy.gallery.fork_turns, usize::from(case == "fork"));
                if case == "fork" {
                    assert_eq!(policy.room_branches, vec![forward]);
                }
            }
        }
    }

    #[test]
    fn a_deferred_fork_rotates_without_claiming_a_visit_or_forgetting_the_exit() {
        let at = BlockPos::new(0, 64, 0);
        let mut w = GridWorld::flat();
        let s = Snapshot {
            pos: at.bottom_center(),
            on_ground: true,
            ..Default::default()
        };
        let next = at.offset(10, 0, 0);
        let older = at.offset(-12, 0, 1);
        let recent = at.offset(-10, 0, -3);
        let mut branches = vec![older, recent];
        let mut trail = Trail::default();
        w.set(older.down(), "stone_bricks");
        assert_eq!(trail.due_fork(&w, &branches, at, next, 4), Some(0));
        let miss = crate::path::with_tick_budget(std::time::Duration::ZERO, || {
            trail.try_fork(&s, &w, &mut branches, 0, 4)
        });
        assert!(miss.is_none());
        assert_eq!(branches, vec![recent, older]);
        assert!(!trail.known(&w, older));
        assert_eq!(trail.due_fork(&w, &branches, at, next, 7), None);
        assert_eq!(trail.due_fork(&w, &branches, at, next, 8), Some(0));
        assert_eq!(
            trail.due_fork(&w, &branches, at, at.offset(4, 0, 0), 8),
            None
        );
    }

    #[test]
    fn open_span_requires_two_seen_tiles_safe_masonry_and_a_new_exit() {
        let f = BlockPos::new(0, 64, 0);
        let s = Snapshot {
            on_ground: true,
            pos: f.bottom_center(),
            health: 20.,
            ..Default::default()
        };
        let door = f.offset(-1, 0, 0);
        let mut w = GridWorld::flat();
        for x in 0..=10 {
            w.set(f.offset(x, -1, 0), "stone_bricks");
        }
        let visible = [10, 9].map(|x| (1, std::cmp::Reverse(i64::from(x * x)), f.offset(x, 0, 0)));
        let mut trail = Trail::default();
        assert!(trail.open_span(&s, &w, door, &visible[..1]).is_none());
        for bad in ["water", "lava", "stone"] {
            w.set(f.offset(4, -1, 0), bad);
            assert!(trail.open_span(&s, &w, door, &visible).is_none(), "{bad}");
        }
        w.set(f.offset(4, -1, 0), "stone_bricks");
        let mut threat = s.clone();
        threat.entities.push(crate::snapshot::EntityInfo {
            hostile: true,
            alive: true,
            pos: f.offset(6, 0, 0).center(),
            ..Default::default()
        });
        assert!(trail.open_span(&threat, &w, door, &visible).is_none());
        assert!(trail.open_span(&s, &w, door, &visible).is_some());
        assert!(
            trail.open_span(&s, &w, door, &visible).is_none(),
            "already checked this door"
        );
    }

    #[test]
    fn survey_memory_outlives_the_shared_queue_but_not_on_other_floors() {
        let mut trail = Trail::default();
        let w = GridWorld::flat();
        let first = BlockPos::new(0, 64, 0);
        for i in 0..40 {
            trail.mark(first.offset(4 * i, 0, 0));
        }
        assert!(trail.known(&w, first.offset(1, 0, 1)));
        assert!(!trail.known(&w, first.offset(0, 2, 0)));
        assert!(!trail.known(&w, first.offset(0, 0, 4)));
    }

    #[test]
    fn long_lower_branch_keeps_the_route_before_the_stair_landing() {
        for (x, z) in [(1, 0), (0, -1)] {
            let mut w = GridWorld::flat();
            let mut trail = Trail::default();
            let mut s = Snapshot {
                on_ground: true,
                ..Default::default()
            };
            let landing = BlockPos::new(0, 70, 0);
            let at = |i: i32| landing.offset(i * x, -i.clamp(0, 6), i * z);
            for i in -46..=72 {
                w.set(at(i).down(), "stone_bricks");
                s.pos = at(i).bottom_center();
                trail.observe(&s, &w);
            }
            for i in (0..72).rev() {
                s.pos = at(i).bottom_center();
                trail.observe(&s, &w);
            }
            assert_eq!(trail.floors.len(), 47);
            assert_eq!(trail.floors.last(), Some(&landing));
            let (_, step) = trail.back(&s, &w).unwrap();
            assert_eq!(step.b("galleryReturn"), Some(true));
            assert_eq!(step.b("allowBreak"), Some(false));
            assert_eq!(trail.returning, Some((at(-12), s.tick)));
        }
    }

    #[test]
    fn trail_memory_is_bounded_even_during_long_uninterrupted_walks() {
        let mut w = GridWorld::flat();
        let mut trail = Trail::default();
        let mut s = Snapshot {
            on_ground: true,
            ..Default::default()
        };
        for i in 0..HISTORY_LIMIT + 5 {
            let p = BlockPos::new(i as i32, 64, 0);
            w.set(p.down(), "stone_bricks");
            s.pos = p.bottom_center();
            trail.observe(&s, &w);
            trail.mark(p);
        }
        assert_eq!(trail.surveyed.len(), HISTORY_LIMIT);
        assert_eq!(trail.floors.len(), HISTORY_LIMIT);
        assert_eq!(trail.walked.len(), HISTORY_LIMIT);
        assert!(!trail.walked_near(&w, BlockPos::new(0, 64, 0)));
        assert_eq!(trail.floors[0], BlockPos::new(5, 64, 0));
    }

    #[test]
    fn uphill_dead_end_returns_only_on_verified_treads() {
        let mut w = GridWorld::flat();
        let mut s = Snapshot::default();
        s.on_ground = true;
        let mut trail = Trail::default();
        let start = BlockPos::new(0, 64, 0);
        for dx in 0..=6 {
            let f = start.offset(dx, dx, 0);
            for dy in 0..=dx {
                w.set(start.offset(dx, dy - 1, 0), "stone_bricks");
            }
            s.pos = f.bottom_center();
            trail.observe(&s, &w);
        }
        assert_eq!(trail.floors.len(), 7);
        let (_, step) = trail.back(&s, &w).unwrap();
        assert_eq!((step.i("x"), step.i("y")), (Some(0), Some(64)));
        for k in [
            "allowWater",
            "allowBreak",
            "allowPlace",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(step.b(k), Some(false));
        }
        assert!(trail.back(&s, &w).is_none());
        assert_eq!(trail.floors.len(), 7);
        s.pos = start.bottom_center();
        trail.observe(&s, &w);
        assert!(trail.back(&s, &w).is_none());
        assert_eq!(trail.floors, vec![start]);
    }
    #[test]
    fn descending_spiral_takes_the_seen_near_corner_before_an_old_upper_floor() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(0, 64, 0);
            let mid = f.offset(x, 0, z);
            let lower = mid.offset(z, -1, -x);
            w.set(f.down(), "stone_bricks");
            w.set(
                mid.down(),
                "smooth_stone_slab[type=bottom,waterlogged=false]",
            );
            w.set(lower, "air");
            w.set(lower.down(), "cracked_stone_bricks");
            // Face the right-angle turn from the forward edge of the landing.
            let mut s = Snapshot {
                pos: f
                    .bottom_center()
                    .add(Vec3::new(0.25 * x as f64, 0., 0.25 * z as f64)),
                on_ground: true,
                ..Default::default()
            };
            let mut policy = Endgame {
                sight_corridor: true,
                ..Default::default()
            };
            policy.gallery.observe(&s, &w);
            policy.visit(f);
            w.set(lower, "water");
            assert!(policy.gallery.spiral_down(&s, &w).is_none());
            w.set(lower, "air");
            w.set(lower.down(), "air");
            assert!(policy.gallery.spiral_down(&s, &w).is_none());
            w.set(lower.down(), "cracked_stone_bricks");
            // The adjacent diagonal is a drop, not a diagonal shortcut.
            for i in -4..=0 {
                w.set(f.offset(z, i, -x), "air");
            }
            let (_, args) = policy.sight_room(&s, &w, false).unwrap();
            assert_eq!(args.b("gallerySpiral"), Some(true));
            assert_eq!(args.i("y"), Some(63));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert_eq!(args.i("maxFall"), Some(1));
            s.pos = lower.bottom_center();
            policy.gallery.observe(&s, &w);
            policy.gallery.mark(lower);
            s.pos = mid.bottom_center();
            assert!(policy.gallery.spiral_down(&s, &w).is_none());
        }
    }

    #[test]
    fn off_center_threshold_checks_the_visible_edge_of_the_lower_spiral() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(0, 64, 0);
            let mid = f.offset(x, 0, z);
            let lower = mid.offset(z, -1, -x);
            w.set(f.down(), "stone_bricks");
            w.set(
                mid.down(),
                "smooth_stone_slab[type=bottom,waterlogged=false]",
            );
            w.set(lower, "air");
            w.set(lower.down(), "stone_bricks");
            for h in -4..=0 {
                w.set(f.offset(z, h, -x), "air");
            }
            let s = Snapshot {
                pos: f
                    .bottom_center()
                    .add(Vec3::new(-0.414 * z as f64, 0., 0.414 * x as f64)),
                on_ground: true,
                ..Default::default()
            };
            let mut policy = Endgame::default();
            policy.gallery.observe(&s, &w);
            assert!(stronghold_visible(&s, &w, mid.down()));
            assert!(!stronghold_visible(&s, &w, lower.down()));
            w.set(lower, "lava");
            assert!(policy.gallery.spiral_down(&s, &w).is_none());
            w.set(lower, "air");
            let (_, args) = policy.gallery.spiral_down(&s, &w).unwrap();
            assert_eq!(args.b("gallerySpiral"), Some(true));
            assert_eq!(args.i("y"), Some(63));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
        }
    }

    #[test]
    fn blind_slab_spiral_descends_to_the_seen_corner() {
        let mut w = GridWorld::flat();
        let start = BlockPos::new(0, 64, 0);
        w.set(start.down(), "stone_bricks");
        for x in -1..=3 {
            for z in -1..=3 {
                for dy in 0..=5 {
                    w.set(start.offset(x, dy, z), "stone_bricks");
                }
            }
        }
        let mut s = Snapshot {
            on_ground: true,
            ..Default::default()
        };
        let mut trail = Trail::default();
        for (x, z, y, slab) in [
            (0, 0, 0, false),
            (0, 1, 1, true),
            (0, 2, 1, false),
            (1, 2, 2, true),
            (2, 2, 2, false),
        ] {
            let f = start.offset(x, y, z);
            if slab {
                w.set(f.down(), "smooth_stone_slab[type=bottom]");
            }
            for dy in 0..=3 {
                w.set(f.offset(0, dy, 0), "air");
            }
            if !slab {
                s.pos = f.bottom_center();
                trail.observe(&s, &w);
            }
        }
        assert_eq!(trail.floors.len(), 3);
        let (_, args) = trail.back(&s, &w).unwrap();
        assert_eq!(
            (args.i("x"), args.i("y"), args.i("z")),
            (Some(0), Some(64), Some(0))
        );
    }

    #[test]
    fn ordinary_survey_must_not_bounce_through_a_fading_button_pulse() {
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        let to = f.offset(0, 0, -3);
        let door = f.offset(0, 0, -1);
        for z in -5..=1 {
            w.set(f.offset(0, -1, z), "stone_bricks");
            for x in [-1, 1] {
                for y in 0..=2 {
                    w.set(f.offset(x, y, z), "stone_bricks");
                }
            }
        }
        let mut s = Snapshot {
            on_ground: true,
            pos: to.bottom_center(),
            ..Default::default()
        };
        let mut policy = Endgame::default();
        policy.gallery.observe(&s, &w);
        s.pos = f.bottom_center();
        policy.gallery.observe(&s, &w);
        for (kind, allowed) in [("iron_door", false), ("oak_door", true)] {
            w.set(door, &format!("{kind}[half=lower,facing=north,open=true]"));
            w.set(
                door.up(),
                &format!("{kind}[half=upper,facing=north,open=true]"),
            );
            assert_eq!(policy.room_leg(&s, &w, to, false).is_some(), allowed);
            assert_eq!(policy.gallery.back(&s, &w).is_some(), allowed);
        }
    }

    #[test]
    fn interrupted_bottom_slab_recovers_only_to_a_confirmed_full_tread() {
        for case in [
            "down",
            "jamb",
            "up",
            "airborne",
            "water",
            "wet_step",
            "unknown",
            "wrong_height",
            "head",
            "changed",
        ] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(0, 64, 0);
            let to = f.offset(0, i32::from(case == "up"), -1);
            w.set(f, "smooth_stone_slab[type=bottom,waterlogged=false]");
            w.set(to.down(), "stone_bricks");
            w.set(f.offset(0, 3, 0), "mossy_stone_bricks");
            let mut s = Snapshot {
                on_ground: true,
                pos: to.bottom_center(),
                tick: 48,
                ..Default::default()
            };
            let mut policy = Endgame {
                sight_corridor: true,
                ..Default::default()
            };
            if case != "unknown" {
                policy.gallery.observe(&s, &w);
            }
            s.pos = f.bottom_center().add(Vec3::new(0., 0.5, 0.2));
            match case {
                "jamb" => {
                    w.set(f, "stone_brick_slab[type=bottom,waterlogged=false]");
                    w.set(f.up(), "stone_button[face=wall,facing=south,powered=false]");
                }
                "airborne" => s.on_ground = false,
                "water" => w.set(f, "smooth_stone_slab[type=bottom,waterlogged=true]"),
                "wet_step" => w.set(to, "water"),
                "wrong_height" => s.pos.y += 0.25,
                "head" => w.set(f.up().up(), "stone_bricks"),
                "changed" => w.set(to.down(), "air"),
                _ => {}
            }
            let step = policy.sight_room(&s, &w, false);
            if matches!(case, "down" | "up" | "jamb") {
                let (tool, args) = step.unwrap();
                assert_eq!(tool, "baritone.goto");
                assert_eq!(args.b("gallerySlabReturn"), Some(true));
                assert_eq!(args.i("y"), Some(to.y.into()));
                for k in [
                    "allowBreak",
                    "allowPlace",
                    "allowSprint",
                    "allowWater",
                    "allowParkour",
                ] {
                    assert_eq!(args.b(k), Some(false));
                }
                assert!(policy.sight_room(&s, &w, false).is_none());
                assert_eq!(policy.room_search, 1);
            } else {
                assert!(step.is_none(), "{case}");
                assert_eq!(policy.room_search, 0);
            }
        }
    }

    #[test]
    fn changed_or_unwitnessed_floor_cannot_authorize_a_return() {
        let mut w = GridWorld::flat();
        let mut s = Snapshot::default();
        s.on_ground = true;
        let mut trail = Trail::default();
        let start = BlockPos::new(0, 64, 0);
        w.set(start.down(), "stone_bricks");
        s.pos = start.offset(3, 0, 0).bottom_center();
        assert!(trail.back(&s, &w).is_none());
        s.pos = start.bottom_center();
        trail.observe(&s, &w);
        s.pos = start.offset(3, 0, 0).bottom_center();
        w.set(start, "water");
        assert!(trail.back(&s, &w).is_none());
    }

    #[test]
    fn exhausted_chasm_scan_preserves_next_slice_for_the_dry_mineshaft_return() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(5, 64, -4);
            let at = |x, y, z| f.offset(dx * x - dz * z, y, dz * x + dx * z);
            // Three unsupported rows separate visible masonry. The back
            // corridor narrows to a single clear tile under a wooden beam.
            for x in -10..=10 {
                for z in -3..=-1 {
                    for y in -4..=-1 {
                        w.set(at(x, y, z), "air");
                    }
                }
                w.set(at(x, -1, -4), "stone_bricks");
            }
            for x in -1..=1 {
                w.set(at(x, -1, 0), "stone_bricks");
                w.set(at(x, 2, 2), "oak_planks");
            }
            for y in 0..=1 {
                w.set(at(-1, y, 2), "oak_fence");
                w.set(at(1, y, 2), "stone_bricks");
            }
            let near = at(1, 0, 4);
            let far = at(1, 0, 6);
            let mut s = Snapshot {
                on_ground: true,
                tick: 50,
                health: 20.,
                food: 19,
                ..Default::default()
            };
            let mut policy = Endgame {
                sight_corridor: true,
                ..Default::default()
            };
            for tile in [far, near, f] {
                w.set(tile.down(), "mossy_stone_bricks");
                s.pos = tile.bottom_center();
                policy.gallery.observe(&s, &w);
            }
            assert_eq!(policy.gallery.floors, vec![far, near, f]);
            let missed = crate::path::with_tick_budget(std::time::Duration::ZERO, || {
                policy.sight_room(&s, &w, false)
            });
            assert!(missed.is_none());
            assert!(policy.gallery.limited);
            assert!(policy.gallery.defer_retrace(&s));
            s.tick += 10;
            assert!(!policy.gallery.defer_retrace(&s));
            assert_eq!(policy.gallery.retries(&s), 1);
            let (_, a) = policy.sight_room(&s, &w, false).unwrap();
            assert_eq!(a.b("galleryReturn"), Some(true));
            assert_eq!(
                (a.i("x"), a.i("z")),
                (Some(near.x.into()), Some(near.z.into()))
            );
            assert_eq!(a.i("maxFall"), Some(1));
            for k in [
                "allowWater",
                "allowBreak",
                "allowPlace",
                "allowParkour",
                "allowSprint",
            ] {
                assert_eq!(a.b(k), Some(false));
            }
            assert_eq!(policy.gallery.retries(&s), 0);
        }
    }

    #[test]
    fn reversed_chasm_approach_rejoins_a_witnessed_side_corridor_only_after_receipt() {
        for case in ["reversed", "stale", "wet", "interrupted", "not_limited"] {
            let mut w = GridWorld::flat();
            let f = BlockPos::new(0, 64, 0);
            let mut s = Snapshot {
                on_ground: true,
                pos: f.bottom_center(),
                tick: 20,
                ..Default::default()
            };
            let mut t = Trail::default();
            for x in -4..=0 {
                for z in -4..=0 {
                    w.set(f.offset(x, -1, z), "stone_bricks");
                }
            }
            for x in -4..0 {
                t.floors.push(f.offset(x, 0, -4));
            }
            for z in -4..=0 {
                t.floors.push(f.offset(0, 0, z));
            }
            t.limited = true;
            t.exhausted(&s);
            let (_, first) = t.retrace(&s, &w, true).unwrap();
            assert_eq!(first.i("z"), Some(-1));
            assert_eq!(first.i("x"), Some(0));
            s.tick += 10;
            if case == "interrupted" {
                s.tick += 140;
            } else {
                s.pos = f.offset(0, 0, -1).bottom_center();
            }
            t.observe(&s, &w);
            s.pos = f.bottom_center();
            s.tick += if case == "stale" { 401 } else { 120 };
            t.observe(&s, &w);
            if case == "wet" {
                for x in -4..=-2 {
                    w.set(f.offset(x, 0, -4), "water");
                }
            }
            t.limited = case != "not_limited";
            t.exhausted(&s);
            let (_, args) = t.retrace(&s, &w, true).unwrap();
            if case == "reversed" {
                assert_eq!(args.b("galleryAlternate"), Some(true));
                assert_eq!(args.i("x"), Some(-4));
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
            } else {
                assert_eq!(args.i("x"), Some(0), "{case}");
                assert_eq!(args.i("z"), Some(-1), "{case}");
            }
        }
    }

    #[test]
    fn erased_return_trail_rejoins_distant_unwalked_wing_via_confirmed_landings() {
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let at = BlockPos::new(0,64,0);
            let p = |n| at.offset(dx*n,0,dz*n);
            let mut w = GridWorld::flat();
            let mut s = Snapshot {
                pos: at.bottom_center(), on_ground: true, tick: 15, health: 20.,
                ..Default::default()
            };
            let mut policy = Endgame {
                sight_corridor: true, room_branches: vec![p(36)], ..Default::default()
            };
            for n in [0,12,24,36] {
                w.set(p(n).down(),"cracked_stone_bricks");
            }
            for n in [0,12,24,12,0] {
                s.pos = p(n).bottom_center();
                policy.gallery.observe(&s,&w);
                policy.gallery.mark(p(n));
                s.tick+=10;
            }
            assert_eq!(policy.gallery.floors,vec![at]);
            let budget = policy.room_budget();
            assert!(policy.sight_room(&s,&w,false).is_none());
            for n in [12,24,36] {
                let (_,args) = policy.sight_room(&s,&w,false).unwrap();
                assert_eq!(args.b("galleryRejoin"),Some(true));
                assert_eq!(args.i("x"),Some(p(n).x as i64));
                assert_eq!(args.i("z"),Some(p(n).z as i64));
                assert_eq!(args.b("allowBreak"),Some(false));
                assert_eq!(args.b("allowPlace"),Some(false));
                assert_eq!(policy.room_branches,vec![p(36)]);
                assert_eq!(policy.room_budget(),budget);
                s.pos=p(n).bottom_center();
                s.tick+=60;
                policy.gallery.observe(&s,&w);
            }
        }
    }

    #[test]
    fn rejoin_rejects_unwitnessed_or_changed_routes_and_does_not_repeat_failed_requests() {
        let f=BlockPos::new(0,64,0);
        let mid=f.offset(11,0,0);
        let wing=f.offset(25,0,0);
        for case in ["missing", "wet", "lost", "mobs", "interrupted", "known"] {
            let mut w=GridWorld::flat();
            for p in [f,mid,wing] {w.set(p.down(),"stone_bricks");}
            let mut s=Snapshot {pos:f.bottom_center(),health:20.,on_ground:true,..Default::default()};
            let mut trail=Trail::default();
            trail.observe(&s,&w);
            trail.mark(f);
            trail.exhausted(&s);
            if case!="missing" {trail.walked.push_back(mid);}
            match case {
                "wet"=>w.set(mid,"water"),
                "lost"=>w.set(wing.down(),"air"),
                "mobs"=>s.entities.push(crate::snapshot::EntityInfo {
                    hostile:true,alive:true,pos:mid.bottom_center(),kind:"minecraft:zombie".into(),
                    ..Default::default()
                }),
                "known"=>trail.mark(wing),
                "interrupted"=>{
                    assert!(trail.rejoin(&s,&w,&[wing]).is_some());
                    trail.exhausted(&s);
                },
                _=>{}
            }
            assert!(trail.rejoin(&s,&w,&[wing]).is_none(),"{case}");
        }
    }

    #[test]
    fn a_prior_fork_survives_distance_and_budget_vetoes_but_not_a_lost_floor() {
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        let mut s = Snapshot {
            pos: f.bottom_center(),
            on_ground: true,
            tick: 12,
            ..Default::default()
        };
        let branch = f.offset(19, 0, 0);
        w.set(f.down(), "stone_bricks");
        w.set(branch.down(), "cracked_stone_bricks");
        let mut policy = Endgame {
            sight_corridor: true,
            room_branches: vec![branch],
            ..Default::default()
        };
        assert!(policy.sight_room(&s, &w, false).is_none());
        assert_eq!(policy.room_branches, vec![branch]);
        s.pos = f.offset(5, 0, 0).bottom_center();
        w.set(f.down(), "stone");
        s.tick += 30;
        let miss = crate::path::with_tick_budget(std::time::Duration::ZERO, || {
            policy.sight_room(&s, &w, false)
        });
        assert!(miss.is_none());
        assert_eq!(policy.room_branches, vec![branch]);
        s.tick += 1;
        let (_, args) = policy.sight_room(&s, &w, false).unwrap();
        assert_eq!(args.i("x"), Some(19));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(policy.room_branches.is_empty());
        let mut lost = Endgame {
            sight_corridor: true,
            room_branches: vec![branch],
            ..Default::default()
        };
        w.set(f.down(), "stone");
        w.set(branch.down(), "lava");
        assert!(lost.sight_room(&s, &w, false).is_none());
        assert!(lost.room_branches.is_empty());
    }

    #[test]
    fn fresh_retrace_handoff_requires_evidence_and_cannot_repeat_when_stranded() {
        let s = Snapshot {
            on_ground: true,
            tick: 31,
            ..Default::default()
        };
        let mut trail = Trail::default();
        let f = s.feet();
        trail.floors.push(f);
        trail.exhausted(&s);
        assert!(!trail.defer_retrace(&s));
        trail.limited = true;
        assert!(!trail.defer_retrace(&s));
        trail.floors.insert(0, f.offset(1, 0, 0));
        assert!(trail.defer_retrace(&s));
        trail.exhausted(&s);
        assert!(!trail.defer_retrace(&s));
    }

    #[test]
    fn repeated_chasm_budget_returns_stop_at_unseen_turns_and_changed_treads() {
        for case in [
            "straight",
            "door",
            "side",
            "stair",
            "wet",
            "timeout",
            "not_limited",
        ] {
            let mut trail = Trail::default();
            let mut s = Snapshot {
                tick: 1,
                on_ground: true,
                ..Default::default()
            };
            let mut w = GridWorld::flat();
            let at = |x| BlockPos::new(x, 64, 0);
            for x in 0..=7 {
                w.set(at(x).down(), "stone_bricks");
                s.pos = at(x).bottom_center();
                trail.observe(&s, &w);
            }
            trail.limited = true;
            trail.exhausted(&s);
            s.tick += 40;
            let (_, first) = trail.retrace(&s, &w, true).unwrap();
            assert_eq!(first.i("x"), Some(6));
            s.pos = at(6).bottom_center();
            s.tick += 6;
            trail.observe(&s, &w);
            match case {
                "door" => w.set(at(4).offset(0, 0, 1), "iron_door"),
                "side" => w.set(at(4).offset(0, -1, 1), "stone_bricks"),
                "stair" => w.set(at(4).offset(0, 0, 1), "stone_bricks"),
                "wet" => w.set(at(4), "water"),
                "timeout" => s.tick += 150,
                "not_limited" => trail.limited = false,
                _ => {}
            }
            trail.exhausted(&s);
            s.tick += 40;
            let (_, next) = trail.retrace(&s, &w, true).unwrap();
            let expected = match case {
                "straight" => 2,
                "door" | "side" | "stair" => 4,
                _ => 5,
            };
            assert_eq!(next.i("x"), Some(expected), "{case}");
            assert_eq!(next.b("allowBreak"), Some(false));
            assert_eq!(next.b("allowPlace"), Some(false));
        }
    }

    #[test]
    fn repeated_ordinary_exhaustion_batches_only_confirmed_flat_returns() {
        for case in ["straight", "door", "gap", "old", "blocked", "disjoint"] {
            let mut trail = Trail::default();
            let mut s = Snapshot {
                tick: 1,
                on_ground: true,
                ..Default::default()
            };
            let mut w = GridWorld::flat();
            let at = |x| BlockPos::new(x, 64, 0);
            for x in 0..=10 {
                w.set(at(x).down(), "stone_bricks");
                s.pos = at(x).bottom_center();
                trail.observe(&s, &w);
            }
            for x in [9, 8] {
                trail.exhausted(&s);
                s.tick += 40;
                let (_, step) = trail.retrace(&s, &w, true).unwrap();
                assert_eq!(step.i("x"), Some(x.into()));
                s.pos = at(x).bottom_center();
                s.tick += 7;
                trail.observe(&s, &w);
            }
            match case {
                "door" => w.set(at(6).offset(0, 0, 1), "oak_door"),
                "gap" => w.set(at(6).down(), "air"),
                "old" => s.tick += 150,
                "blocked" => w.set(at(6), "water"),
                "disjoint" => trail.short_receipts[0].1 = at(2),
                _ => {}
            }
            trail.exhausted(&s);
            s.tick += 40;
            let (_, step) = trail.retrace(&s, &w, true).unwrap();
            let expected = match case {
                "straight" => 4,
                "door" => 6,
                _ => 7,
            };
            assert_eq!(step.i("x"), Some(expected), "{case}");
            assert_eq!(step.b("allowBreak"), Some(false));
            assert_eq!(step.b("allowPlace"), Some(false));
            assert_eq!(step.b("allowWater"), Some(false));
            assert_eq!(trail.floors.last(), Some(&at(8)));
        }
    }

    #[test]
    fn confirmed_return_chain_gets_one_immediate_retry_without_a_budget_flag() {
        let at = |x| BlockPos::new(x, 64, 0);
        let s = Snapshot {
            pos: at(1).bottom_center(),
            tick: 80,
            on_ground: true,
            ..Default::default()
        };
        let mut trail = Trail::default();
        trail.floors.extend([at(0), at(1)]);
        trail.exhausted(&s);
        trail.short_receipts.push_back((at(3), at(2), 30));
        assert!(!trail.defer_retrace(&s));
        trail.short_receipts.push_back((at(2), at(1), 75));
        assert!(trail.defer_retrace(&s));
        trail.exhausted(&s);
        assert!(!trail.defer_retrace(&s));
    }

    #[test]
    fn witnessed_zigzag_accepts_a_shorter_diagonal_but_never_a_parallel_aisle() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for off_path in [false, true] {
                let mut w = GridWorld::flat();
                let mut trail = Trail::default();
                let mut s = Snapshot {
                    on_ground: true,
                    tick: 90,
                    ..Default::default()
                };
                let at = |x, z| BlockPos::new(dx * x - dz * z, 64, dz * x + dx * z);
                let here = at(0, 0);
                // The shortest path goes through (1,1). On the second
                // layout it is clear but was never on the inbound trail.
                let corner = if off_path { at(2, 0) } else { at(1, 1) };
                let far = at(2, 2);
                for cell in [far, at(2, 1), corner, at(1, 0), here] {
                    s.pos = cell.bottom_center();
                    w.set(cell.down(), "stone_bricks");
                    trail.observe(&s, &w);
                }
                trail.last_short = Some((here, 70));
                trail.limited = true;
                trail.exhausted(&s);
                assert_eq!(trail.short_span(&s, &w, 4), 4);
                let (_, args) = trail.retrace(&s, &w, true).unwrap();
                let target = if off_path { at(1, 0) } else { far };
                assert_eq!(args.i("x"), Some(target.x.into()));
                assert_eq!(args.i("z"), Some(target.z.into()));
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
                assert_eq!(trail.floors.len(), 5);
            }
        }
    }

    #[test]
    fn failed_survey_does_not_license_flooded_treads_or_follow_the_player() {
        let mut w = GridWorld::flat();
        let mut trail = Trail::default();
        let mut s = Snapshot {
            on_ground: true,
            tick: 27,
            ..Default::default()
        };
        let tile = BlockPos::new(0, 64, 0);
        w.set(tile.down(), "stone_bricks");
        s.pos = tile.bottom_center();
        trail.observe(&s, &w);
        s.pos = tile.offset(0, 0, 4).bottom_center();
        trail.exhausted(&s);
        w.set(tile, "water");
        assert!(trail.retrace(&s, &w, true).is_none());
        s.tick += 101;
        assert_eq!(trail.retries(&s), 0);
        trail.exhausted(&s);
        s.pos = tile.offset(0, 0, 3).bottom_center();
        trail.observe(&s, &w);
        assert!(trail.failed.is_none());
    }
}
