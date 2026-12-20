//! Invert confirmed mine steps only. Campaign decides when to record, when
//! to return and what to do if a changed tread interrupts the route.
use crate::blocks::{BlockView, Fluid};
use crate::geom::BlockPos;
use crate::path::{Move, MoveKind, cost};
use crate::snapshot::Snapshot;
use crate::progression::deep_meal::{BANK_Y, FLIGHT, LONG_GALLERY};
use std::collections::{BTreeSet, VecDeque};

pub(super) const CAPACITY: usize = 128;
// Store the maximum lateral probe separately from the vertical budget.
// Increasing CAPACITY itself would raise the permitted mouth by the same
// number of blocks and recreate the shortfall.
// A surface probe reserves a longer stair from rolling uplands. This
// does not extend shaft limits or ordinary exploration memory.
pub(super) const PROBE_CAPACITY: usize = CAPACITY + 32;
const SURFACE_CAPACITY: usize = PROBE_CAPACITY
    + crate::progression::deep_meal::FLAT_LEGS as usize * crate::progression::deep_meal::FLIGHT as usize;
const LEG: usize = 24;
const SEGMENTS: usize = 4;
const MIN_FLIGHT: i32 = 3;
const CONNECT: usize = 10;
const MAX_CELLS: usize = 80;
const FOOTPRINT: usize = 192;
const DETOUR_LIMIT: usize = 56;
const MAX_DIP: i32 = 6;
const GAIN: i32 = 5;

#[derive(Default)]
pub(super) struct ReturnPath {
    dimension: String,
    tick: u64,
    last_ground: Option<u64>,
    trail: VecDeque<BlockPos>,
    surface_mouth: Option<BlockPos>,
    stairs: VecDeque<VecDeque<BlockPos>>,
    // Preserve individual confirmed landings even when a side trip,
    // reverse climb or workstation interrupts an otherwise useful gallery.
    footprint: VecDeque<BlockPos>,
    // A forced retreat can descend a dozen levels without touching
    // the original mine. Keep this separate from outbound stair history.
    egress: VecDeque<BlockPos>,
    egress_tick: u64,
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

pub(super) fn safe(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    tread(w, p) && dry_surroundings(s, w, p)
}

// A reversible, edit-free surface walk cannot undermine its own floor.
// Use the same bounded load-path proof as the long-range survey. Never
// authorize a dig, underground return or emergency retreat on this basis.
pub(super) fn surface_safe(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let Some(floor) = w.block(p.down()) else { return false; };
    // Village piers are dry even if the block below the path is water.
    // Keep the full-block requirement for mining and escape shafts.
    if crate::forage::village_path(&floor) {
        return clear(w,p) && clear(w,p.up()) && dry_surroundings(s,w,p);
    }
    if !floor.falls {
        return safe(s, w, p);
    }
    p.y >= 48 && matches!(floor.id.as_str(), "sand" | "red_sand")
        && crate::forage::safe(w, p) && clear(w, p) && clear(w, p.up())
        && dry_surroundings(s, w, p)
}

fn dry_surroundings(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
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
    pub(super) fn reserve_probe(&mut self, mouth: BlockPos) {
        if self.trail.back() == Some(&mouth) {
            self.surface_mouth = Some(mouth);
        }
    }

    pub(super) fn from_surface_probe(&self) -> bool {
        self.surface_mouth.is_some()
    }

    /// Call every campaign tick. Only a mining leg may extend the trail.
    /// Short airborne intervals during ordinary descents have no confirmed
    /// tread. Never invent one by interpolating between observations.
    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView, mining: bool) {
        if !s.in_world || s.dead || s.creative || s.health <= 0. || s.dimension != self.dimension
            || s.tick < self.tick || !s.pos.is_finite() || s.gliding || s.vehicle.is_some()
            || s.vehicle_id.is_some()
        {
            self.trail.clear();
            self.surface_mouth = None;
            self.stairs.clear();
            self.footprint.clear();
            self.egress.clear();
            self.last_ground = None;
            self.dimension.clone_from(&s.dimension);
        }
        self.tick = s.tick;
        if !mining {
            self.last_ground = None;
            return;
        }
        self.egress.clear();
        if !grounded(s) { return; }
        let p = s.feet();
        if self.trail.back() == Some(&p) {
            self.last_ground = Some(s.tick);
            return;
        }
        if !tread(w, p) { return; }
        if let Some(i) = self.footprint.iter().position(|&old| old == p) {
            self.footprint.remove(i);
        }
        if self.footprint.len() == FOOTPRINT { self.footprint.pop_front(); }
        self.footprint.push_back(p);
        if let Some(index) = self.trail.iter().rposition(|&old| old == p) {
            // A side trip ended on a known landing. Erase the loop.
            self.trail.truncate(index + 1);
        } else {
            if self.last_ground.is_none_or(|t| s.tick.saturating_sub(t) > 20)
                || self.trail.back().is_none_or(|&old| reverse_kind(p, old).is_none())
            {
                self.surface_mouth = None;
                // An ore pocket, workstation or tool change can move the
                // player off the last tread. Preserve a substantial stair
                // independently. Never infer an edge across that gap.
                if self.trail.front().zip(self.trail.back()).is_some_and(|(a,b)| a.y-b.y >= MIN_FLIGHT) {
                    if self.stairs.len() == SEGMENTS { self.stairs.pop_front(); }
                    self.stairs.push_back(std::mem::take(&mut self.trail));
                } else {
                    self.trail.clear();
                }
            }
            // History preceding the mouth can expire normally. Only
            // extend the deque when the next eviction would lose the
            // confirmed mouth itself. A longer detour still has a hard cap.
            if self.trail.len() >= CAPACITY {
                if self.trail.len() >= SURFACE_CAPACITY { self.surface_mouth = None; }
                if self.trail.front().copied() != self.surface_mouth {
                    while self.trail.len() >= CAPACITY { self.trail.pop_front(); }
                }
            }
            self.trail.push_back(p);
        }
        self.last_ground = Some(s.tick);
    }

    // Record only actual dry, grounded landings. Missing landings,
    // same-column shafts and interrupted jobs are never walkable edges.
    pub(super) fn observe_egress(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !grounded(s) || self.dimension != s.dimension || s.screen_open || s.menu.is_some() {
            return;
        }
        let p = s.feet();
        if s.tick < self.egress_tick || s.tick - self.egress_tick > 20 {
            self.egress.clear();
        }
        if self.egress.back() == Some(&p) {
            self.egress_tick = s.tick;
            return;
        }
        if !tread(w, p) { return; }
        self.egress_tick = s.tick;
        if let Some(i) = self.egress.iter().rposition(|&q| q == p) {
            self.egress.truncate(i + 1);
            return;
        }
        if self.egress.back().is_some_and(|&q| reverse_kind(p, q).is_none()) {
            self.egress.clear();
        }
        if self.egress.len() == DETOUR_LIMIT { self.egress.pop_front(); }
        self.egress.push_back(p);
    }

    fn recent_egress(&self, s: &Snapshot) -> bool {
        self.egress.back() == Some(&s.feet()) && s.tick >= self.egress_tick
            && s.tick - self.egress_tick <= 200
    }

    // A level step around a corner can leave the archer with no shot.
    // Only use a short, contiguous, observed route to real cover. A
    // failed check hands control straight back to ordinary defense.
    fn cover(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        if !self.recent_egress(s) || !exposed(s, w, s.feet()) { return None; }
        let mut moves = Vec::new();
        let mut from = s.feet();
        for &to in self.egress.iter().rev().skip(1).take(6) {
            let kind = reverse_kind(from, to)?;
            moves.push(dry_step(s, w, from, to, kind)?);
            if !exposed(s, w, to) { return Some(moves); }
            if closes_on_threat(s, from, to) { return None; }
            from = to;
        }
        None
    }

    // During a cave breach prefer the known stair. The usual
    // connectors may dip into the very gallery we are trying to avoid.
    pub(super) fn retreat(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        if !grounded(s) || s.tick < self.tick || s.dimension != self.dimension
            || !tread(w,s.feet()) { return None; }
        std::iter::once(&self.trail).chain(self.stairs.iter().rev())
            .filter_map(|t| replay(s,w,t,s.feet(),10))
            .filter(|ms| safe_heading(s, w, ms))
            .max_by_key(|ms| ms.last().unwrap().to.y)
            .or_else(|| self.cover(s, w))
            .or_else(|| walker_flank(s, w))
    }

    pub(super) fn recorded(&self, p: BlockPos) -> bool {
        self.footprint.contains(&p)
    }

    // A pillar exit has no upward stair above the base. Check that the
    // complete approach is still the exact suffix of the observed tape.
    // The caller separately rechecks every tread and the pillar itself.
    pub(super) fn shaft_spine(&self, s: &Snapshot, columns: &[BlockPos], remaining: usize) -> bool {
        self.dimension == s.dimension && self.tick <= s.tick && self.surface_mouth.is_none()
            && columns.last() == Some(&s.feet()) && columns.len() + remaining <= CAPACITY
            && self.trail.iter().rev().take(columns.len()).eq(columns.iter().rev())
    }

    // The new cuts must not evict any of the original mine exit. Revalidate
    // the complete observed spine, including the two treads over the mouth
    // after a diamond pocket rejoin. Never splice across a gap or side job.
    pub(super) fn gallery_spine(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        departure: &[BlockPos],
        remaining: usize,
        witnessed_exit: Option<[BlockPos; 3]>,
    ) -> bool {
        let Some(&origin) = departure.first() else { return false; };
        if self.trail.back() != Some(&s.feet())
            || self.dimension != s.dimension
            || self.tick > s.tick
            || self.surface_mouth.is_some()
            || !safe(s, w, s.feet())
        {
            return false;
        }
        let mut from = s.feet();
        let mut found = false;
        for (index, &to) in self.trail.iter().rev().enumerate().skip(1) {
            if index + remaining >= CAPACITY || to.y < from.y {
                return false;
            }
            let Some(kind) = reverse_kind(from, to) else {
                return false;
            };
            if dry_step(s, w, from, to, kind).is_none() {
                return false;
            }
            if found && to.y >= origin.y + 2 {
                return true;
            }
            // A short rejoin can land directly at the base without a
            // grounded sample in the middle. Require the exact earlier
            // climb and departure, plus a fresh, reversible branch_ascent
            // from that same base. Never patch a gap deeper in the mine.
            if to == origin && index + remaining + 2 < CAPACITY
                && let Some(path) = witnessed_exit
                && departure == path.as_slice()
                && crate::progression::deep_meal::mine_cover(w, origin)
                && path.windows(2).all(|pair| {
                    let (a, b) = (pair[0], pair[1]);
                    reverse_kind(a, b) == Some(MoveKind::Ascend)
                        && dry_step(s, w, a, b, MoveKind::Ascend).is_some()
                        && dry_step(s, w, b, a, MoveKind::Descend).is_some()
                        && !fork(w, b)
                })
            {
                return true;
            }
            found |= to == origin;
            from = to;
        }
        // A workstation on a one-block ledge starts a new tape. Only
        // reconnect at that exact mouth, never across a missing mine step.
        found && from == origin
            && self.trail.len() + remaining + departure.len() - 1 <= CAPACITY
            && self.pocket_exit(s, w, departure)
    }

    // Recheck the short connector chosen by nearby() at departure, including
    // the exact archived stair tail. No search or new cuts at this handoff.
    fn pocket_exit(&self, s: &Snapshot, w: &dyn BlockView, path: &[BlockPos]) -> bool {
        if path.len() < 4 || path.len() > LEG + 1 { return false; }
        let start = path[0];
        let end = path[path.len() - 1];
        if end.y < start.y + 2 || !path.iter().any(|p| p.y < start.y)
            || !self.stairs.iter().any(|flight| {
                (1..=CONNECT.min(path.len() - 3)).any(|i| {
                    let join = path[i];
                    end.y >= join.y + 2 && flight.iter().rposition(|&p| p == join)
                        .is_some_and(|k| flight.range(..=k).rev().take(path.len() - i)
                            .eq(path[i..].iter()))
                })
            })
        {
            return false;
        }
        let mut dipped = false;
        for (index, pair) in path.windows(2).enumerate() {
            let (from, to) = (pair[0], pair[1]);
            if path[..=index].contains(&to) { return false; }
            let kind = if to.y < from.y {
                if dipped || to.y != start.y - 1 || reverse_kind(to, from) != Some(MoveKind::Ascend) {
                    return false;
                }
                dipped = true;
                MoveKind::Descend
            } else if let Some(kind) = reverse_kind(from, to) {
                kind
            } else {
                return false;
            };
            // dry_step verifies the lower tread's third air cell in
            // either direction. All prior treads already passed safe().
            if dry_step(s, w, from, to, kind).is_none() { return false; }
        }
        true
    }

    // Only the return phase may look for a new connection. Recording
    // never links observations separated by a job, tick gap or detour.
    pub(super) fn route(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        if !grounded(s) || s.screen_open || s.menu.is_some() || s.tick < self.tick
            || s.dimension != self.dimension || !safe(s, w, s.feet()) { return None; }
        let start = s.feet();
        if let Some(moves) = stair_replay(s, w, &self.trail, start) {
            return Some(moves);
        }
        if self.last_ground.is_some() { return None; }
        for trail in self.stairs.iter().rev() {
            if let Some(moves) = stair_replay(s,w,trail,start) { return Some(moves); }
        }

        // After a downhill evasion climb the verified steps before
        // attempting a wider search. A flat reversal alone is not progress.
        if self.recent_egress(s)
            && let Some(moves) = replay(s, w, &self.egress, start, LEG)
            && moves.iter().take(2).all(|m| !exposed(s, w, m.to))
        {
            return Some(moves);
        }
        self.nearby(s,w).or_else(|| self.gallery(s,w))
    }

    fn nearby(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        let start = s.feet();
        // Bound the search to known nearby stairs. No XZ-only goals,
        // unobserved elevated endpoints, jumps across holes or new cuts.
        let trails = std::iter::once(&self.trail).chain(self.stairs.iter().rev())
            .filter(|trail| trail.front().is_some_and(|top| top.y >= start.y+2)
                && trail.iter().skip(1).any(|p| p.y >= start.y-1
                    && (p.x-start.x).abs() + (p.z-start.z).abs() <= CONNECT as i32
                    && p.y <= start.y+CONNECT as i32))
            .collect::<Vec<_>>();
        if trails.is_empty() { return None; }
        let mut queue = VecDeque::from([(start,Vec::<Move>::new())]);
        let mut seen = BTreeSet::from([start]);
        while let Some((from, prefix)) = queue.pop_front() {
            if from != start {
                for &trail in &trails {
                    if let Some(tail) = replay(s,w,trail,from,LEG-prefix.len())
                        && tail.last().is_some_and(|m| m.to.y >= start.y+2 && m.to.y >= from.y+2)
                        && !tail.iter().any(|m|prefix.iter().any(|p|p.from==m.to))
                    {
                        let mut moves = prefix;
                        moves.extend(tail);
                        return Some(moves);
                    }
                }
            }
            if prefix.len() >= CONNECT || seen.len() >= MAX_CELLS { continue; }
            for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                for y in [1,0,-1] {
                    let to = from.offset(x,y,z);
                    if seen.len() >= MAX_CELLS || seen.contains(&to) || to.y < start.y-1 { continue; }
                    let kind = if y == -1 { MoveKind::Descend } else if y == 0 { MoveKind::Traverse } else { MoveKind::Ascend };
                    if let Some(m) = dry_step(s,w,from,to,kind) {
                        seen.insert(to);
                        let mut next = prefix.clone();
                        next.push(m);
                        queue.push_back((to,next));
                        break;
                    }
                }
            }
        }
        None
    }

    // A seam above an old junction can put an entire earlier flight
    // outside the short connector's elevation and distance bounds. Only
    // accept the dip if the full route back up an observed flight is
    // available now. Never dispatch a downhill prefix on its own.
    fn gallery(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        let start = s.feet();
        if !self.footprint.contains(&start) { return None; }
        let goals = self.stairs.iter().chain([&self.trail])
            .filter(|flight| flight.front().zip(flight.back())
                .is_some_and(|(top,base)| top.y - base.y >= MIN_FLIGHT))
            .flatten().filter(|p| p.y >= start.y + GAIN).copied().collect::<BTreeSet<_>>();
        if goals.is_empty() { return None; }
        let known = self.footprint.iter().copied().collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::from([start]);
        let mut queue = VecDeque::from([(start,Vec::<Move>::new())]);
        while let Some((from,prefix)) = queue.pop_front() {
            if prefix.len() == DETOUR_LIMIT { continue; }
            for dy in [1,0,-1] {
                let kind = match dy {
                    1 => MoveKind::Ascend,
                    0 => MoveKind::Traverse,
                    _ => MoveKind::Descend,
                };
                for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                    let to = from.offset(x,dy,z);
                    if to.y < start.y - MAX_DIP || seen.contains(&to) || !known.contains(&to) {
                        continue;
                    }
                    let Some(m) = dry_step(s,w,from,to,kind) else { continue };
                    seen.insert(to);
                    let mut moves = prefix.clone();
                    moves.push(m);
                    if goals.contains(&to) { return Some(moves); }
                    queue.push_back((to,moves));
                }
            }
        }
        None
    }
}

// The ordinary return leg must end higher than it starts. Extend it
// *only* to cross a witnessed, contiguous bank-level floor to its stair.
// An interruption cannot turn a partial or level reversal into an exit.
fn stair_replay(
    s: &Snapshot,
    w: &dyn BlockView,
    trail: &VecDeque<BlockPos>,
    start: BlockPos,
) -> Option<Vec<Move>> {
    let mut limit = LEG;
    if start.y == BANK_Y
        && let Some(i) = trail.iter().rposition(|&p| p == start)
    {
        let flat = trail.range(..i).rev().take_while(|p| p.y == BANK_Y).count();
        if flat < i
            && flat >= LEG
            && flat <= (LONG_GALLERY as usize * FLIGHT as usize)
            && trail.get(i - flat - 1).is_some_and(|p| p.y == BANK_Y + 1)
        {
            limit = flat + FLIGHT as usize;
        }
    }
    replay(s, w, trail, start, limit)
}

fn replay(s:&Snapshot,w:&dyn BlockView,trail:&VecDeque<BlockPos>,start:BlockPos,limit:usize)->Option<Vec<Move>> {
    let end=trail.iter().rposition(|&p|p==start)?;
    let mut moves=Vec::with_capacity(end.min(limit));
    let mut from=start;
    for &to in trail.range(..end).rev().take(limit) {
        let Some(kind)=reverse_kind(from,to) else {break};
        let Some(m)=dry_step(s,w,from,to,kind) else {break};
        moves.push(m);
        from=to;
    }
    (from.y>start.y).then_some(moves)
}

// LOS samples every tenth of a block. Reuse consecutive voxel reads
// within this single probe and refuse uncertain routes in crowded caves.
pub(super) fn exposed(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    use crate::blocks::BlockInfo;
    use std::cell::{Cell, RefCell};
    struct Probe<'a> {
        w: &'a dyn BlockView,
        reads: Cell<usize>,
        last: RefCell<Option<(BlockPos, Option<BlockInfo>)>>,
    }
    impl BlockView for Probe<'_> {
        fn block(&self, p: BlockPos) -> Option<BlockInfo> {
            if let Some((q, b)) = &*self.last.borrow() && p == *q {
                return b.clone();
            }
            let n = self.reads.get();
            self.reads.set(n + 1);
            if n >= 64 { return None; }
            let b = self.w.block(p);
            self.last.replace(Some((p, b.clone())));
            b
        }
    }
    let probe = Probe { w, reads: Cell::new(0), last: RefCell::new(None) };
    super::super::prospect::cave_exposure(s, &probe, p) || probe.reads.get() > 64
}

// A vertical dig has no stair to reverse. A walker pacing just inside
// the exposure radius can otherwise cancel the same first cut on every
// retry. Take only a fully observed level lane, never a new descent.
fn walker_flank(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    let start = s.feet();
    if !s.integrated || start.y >= 48 || s.health < 12. || s.food <= 6
        || s.hurt_time > 0 || s.damage_taken > 0. || s.screen_open || s.menu.is_some()
        || s.using_item || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
    {
        return None;
    }
    let mut threats = s.entities.iter().filter(|e| e.alive
        && (e.hostile || e.targeting_me || e.fuse_lit || matches!(e.short_kind(), "arrow" | "trident"))
        && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) <= 24.*24.));
    let walker = threats.next()?;
    if threats.next().is_some() || !walker.hostile || walker.fuse_lit
        || !matches!(walker.short_kind(), "zombie" | "husk" | "zombie_villager")
        || !(6.0..8.0).contains(&walker.pos.distance(s.pos))
        || (walker.pos.y-s.pos.y).abs() > 1.
        || !safe(s,w,start) || !exposed(s,w,start)
        || !crate::combat::line_of_sight(w,s.eye(),walker.eye())
    {
        return None;
    }
    let gap = |p: BlockPos| p.bottom_center().distance(walker.pos);
    let mut best = None;
    let mut clearance = 9.;
    for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
        let mut moves = Vec::new();
        let mut from = start;
        for _ in 0..4 {
            let to = from.offset(x,0,z);
            if gap(to) < gap(from) + 0.25 || gap(to) < s.pos.distance(walker.pos)
                || ![to.offset(z,0,x),to.offset(-z,0,-x)].into_iter().all(|p|
                    w.block(p.down()).is_some_and(|b| b.standable() && !b.falls && b.fluid == Fluid::None))
            {
                break;
            }
            let Some(step) = dry_step(s,w,from,to,MoveKind::Traverse) else {break};
            moves.push(step);
            from = to;
        }
        // Level traverses are symmetric. Every cell including the origin
        // passed safe(), so all reverse steps are available as well.
        if moves.len() >= 2 && gap(from) > clearance && !exposed(s,w,from)
            && safe_heading(s,w,&moves)
        {
            clearance = gap(from);
            best = Some(moves);
        }
    }
    best
}

fn closes_on_threat(s: &Snapshot, from: BlockPos, to: BlockPos) -> bool {
    s.entities.iter().any(|e| e.alive && e.hostile && !e.is_player
        && e.pos.distance_sqr(to.center()) < 16. * 16.
        && e.pos.distance_sqr(to.center()) < e.pos.distance_sqr(from.center()))
}

// Allow climbing away through the last exposed steps, but never
// walk out of cover or approach a shooter on an old retreat.
pub(super) fn safe_heading(s: &Snapshot, w: &dyn BlockView, moves: &[Move]) -> bool {
    let mut visible = exposed(s, w, s.feet());
    for m in moves.iter().take(2) {
        let next = exposed(s, w, m.to);
        if next && (!visible || closes_on_threat(s, m.from, m.to)) { return false; }
        visible = next;
    }
    true
}

pub(super) fn still_safe(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    m.breaks.is_empty() && m.place.is_none() && reverse_kind(m.from,m.to)==Some(m.kind)
        && dry_step(s,w,m.from,m.to,m.kind).is_some()
}

pub(super) fn dry_step(s:&Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
    safe(s,w,to).then(|| checked_step(s,w,from,to,kind)).flatten()
}

pub(super) fn surface_step(s:&Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
    if !matches!(kind, MoveKind::Traverse | MoveKind::Ascend | MoveKind::Descend)
        || !surface_safe(s,w,to) { return None; }
    if !crate::forage::survey_transition(w,from,to) { return None; }
    checked_step(s,w,from,to,kind)
}

fn checked_step(s:&Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
    let cost=match kind {
        MoveKind::Ascend if clear(w,from.up().up()) => cost::WALK_ONE_BLOCK+cost::jump_one_block(),
        MoveKind::Descend if clear(w,to.up().up()) => cost::WALK_ONE_BLOCK+cost::fall_ticks(1.),
        MoveKind::Diagonal if safe(s,w,BlockPos::new(from.x,from.y,to.z))
            && safe(s,w,BlockPos::new(to.x,from.y,from.z)) => cost::WALK_ONE_BLOCK*std::f64::consts::SQRT_2,
        MoveKind::Traverse => cost::WALK_ONE_BLOCK,
        _ => return None,
    };
    Some(Move { from,to,kind,cost,breaks:Vec::new(),place:None,sprint:false })
}

// A resumed campaign can have no history at a fork. Two open downward
// stair treads identify an old branching point even in that case.
fn fork(w: &dyn BlockView, p: BlockPos) -> bool {
    [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().filter(|&(dx, dz)| {
        let q = p.offset(dx, -1, dz);
        tread(w, q) && clear(w, q.up().up())
    }).take(2).count() == 2
}

// Reconstruct a short ascent from loaded geometry. Old landings may
// connect two flights, but are never survey destinations. Never descend
// into a sibling shaft. The visited set also bounds flat landing loops.
pub(super) fn branch_ascent(s: &Snapshot, w: &dyn BlockView, recent: &[BlockPos]) -> Option<Vec<Move>> {
    ascend_to(s, w, false, |prefix| {
        let to = prefix.last()?.to;
        recent.iter().all(|p| p.dist_sqr(to) > 4).then(Vec::new)
    })
}

// Short sideways flights can cover every stair landing with the recent
// survey exclusion radius. A spent landing may be crossed, but only as
// part of a pinned route to a *new* branch. Never send navigation back
// up just to rediscover the same blocked bottom.
pub(super) fn shelf_branch(
    mineral: crate::brain::prospect::shelf::Mineral,
    s: &Snapshot, w: &dyn BlockView, recent: &[BlockPos], avoid: &[BlockPos],
) -> Option<Vec<Move>> {
    use crate::brain::prospect::shelf;
    let mut probes = 0;
    let thin_roof = mineral == shelf::Mineral::Iron
        && w.block(s.feet().down().down()).is_some_and(|b| b.is_air());
    ascend_to(s, w, thin_roof, |prefix| {
        let at = prefix.last()?.to;
        let spent = recent.iter().any(|p| p.dist_sqr(at) <= 4);
        if probes >= 3 || !spent && !thin_roof
            || avoid.iter().any(|q| q.x == prefix[0].to.x && q.z == prefix[0].to.z)
            || prefix.iter().any(|m| exposed(s, w, m.to)
                || dry_step(s, w, m.to, m.from, if m.kind == MoveKind::Ascend {
                    MoveKind::Descend
                } else {
                    MoveKind::Traverse
                }).is_none())
        {
            return None;
        }
        probes += 1;
        // A riser or old shaft can lie above the survey plane. Project
        // the exclusions onto that plane so no cut can remove its support.
        let mut blocked: Vec<_> = prefix.iter().map(|m| &m.from)
            .chain(recent).chain(avoid)
            .map(|q| BlockPos::new(q.x, at.y, q.z)).collect();
        let mut arrival = s.clone();
        arrival.pos = at.bottom_center();
        let branch = if thin_roof && (!spent || prefix.iter().any(|m| fork(w, m.to) || fork(w, m.from))) {
            // The fork is safe to cross on a pinned reversible walk, never
            // a destination by itself. Don't drill into a sibling staircase.
            for from in prefix.iter().map(|m| m.to).chain([s.feet()]) {
                for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                    let side = from.offset(x,-1,z);
                    if tread(w, side) && clear(w, side.up().up()) {
                        blocked.push(BlockPos::new(side.x, at.y, side.z));
                    }
                }
            }
            if prefix.iter().any(|m| !shelf::retain(s,w,m,mineral)) { return None; }
            shelf::across_roof(&arrival, w, recent, &blocked, s.feet())?
        } else {
            shelf::route(&arrival, w, recent, &blocked, mineral)?
        };
        let end = branch.last()?;
        (end.kind == MoveKind::Descend && !end.breaks.is_empty()
            && end.to.y > s.feet().y).then_some(branch)
    })
}

fn ascend_to(
    s: &Snapshot, w: &dyn BlockView, cross_forks: bool,
    mut continuation: impl FnMut(&[Move]) -> Option<Vec<Move>>,
) -> Option<Vec<Move>> {
    let start = s.feet();
    if !grounded(s) || s.screen_open || s.menu.is_some() || !safe(s, w, start) {
        return None;
    }
    let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
    let mut seen = BTreeSet::from([start]);
    while let Some((from, prefix)) = queue.pop_front() {
        if prefix.len() >= 10 { continue; }
        for dy in [1, 0] {
            // Permit short level connections, never a general cave search.
            if dy == 0 && prefix.len() as i32 - (from.y - start.y) >= 3 { continue; }
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = from.offset(dx, dy, dz);
                if seen.len() >= 48 || seen.contains(&to) { continue; }
                let kind = if dy == 1 { MoveKind::Ascend } else { MoveKind::Traverse };
                let Some(step) = dry_step(s, w, from, to, kind) else { continue };
                seen.insert(to);
                let mut moves = prefix.clone();
                moves.push(step);
                if dy == 1 && to.y >= start.y + 2
                    && (cross_forks || !fork(w, to) && !fork(w, from))
                    && let Some(branch) = continuation(&moves)
                {
                    moves.extend(branch);
                    return Some(moves);
                }
                queue.push_back((to, moves));
            }
        }
    }
    None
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
    fn resumed_iron_scout_crosses_a_fork_only_to_a_thick_supported_column() {
        use crate::brain::prospect::shelf::{self, Mineral};
        // Cropped roof survey, rotated around the last standing cell.
        // Its two lower stairs share one landing. The only solid column
        // reaching below the unsupported roof is across an upper gallery.
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let f = BlockPos::new(-12, 84, 9);
            let at = |x,y,z| f.offset(x*dx - z*dz, y, x*dz + z*dx);
            let mut w = GridWorld::flat();
            for (y,layer) in [
                ".......... #......... #......... #......... #......... .....v.... ..........",
                "#......... #.....#### ##...##### ##...##### ##...####. ##...vv... ###.......",
                "##..###### ##..###### ##.######. ##.###.### #######.## ########## #########.",
                "########## #####.###. ##.######. ######..## #######.## ########## ##########",
                "#########. #####..##. #######.#. ######..## #######.## ########## ##########",
                "#########. #####...#. #######.#G #######.#G ########## ########## ##########",
                "#######.#. ######..#G #######.GG ########GG #########G ########## #########d",
                "#######.#G #######.GG ########GG ########GG #########G ########## ########dd",
            ].iter().enumerate() {
                for (z,row) in layer.split_whitespace().enumerate() {
                    for (x,cell) in row.bytes().enumerate() {
                        let block = match cell {
                            b'.'=>"air", b'#'=>"stone", b'v'=>"vine", b'G'=>"granite",
                            b'd'=>"dirt", _=>unreachable!(),
                        };
                        w.set(at(x as i32-7,y as i32-2,z as i32-4),block);
                    }
                }
            }
            let mut sim = Sim::new(w.clone(),f.bottom_center());
            sim.give(0,"stone_pickaxe",1);
            let mut s = sim.snapshot();
            s.integrated = true;
            let pick = s.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - 51;
            assert!(fork(&w,at(0,1,-1)));
            assert!(branch_ascent(&s,&w,&[f]).is_none());
            assert!(shelf::route(&s,&w,&[f],&[],Mineral::Iron).is_none());
            let exit = |s:&Snapshot,w:&GridWorld| shelf_branch(Mineral::Iron,s,w,&[f],&[]);
            let route = exit(&s,&w).expect("branch from a cold start");
            let end = route.last().unwrap();
            assert_eq!(end.kind, MoveKind::Descend);
            assert!(end.to.y > f.y && !end.breaks.is_empty());
            assert_eq!((end.to.x-f.x)*dx + (end.to.z-f.z)*dz, -7);
            assert!(shelf_branch(Mineral::Iron,&s,&w,&[f],&[route[0].to]).is_none());
            assert!(shelf_branch(Mineral::Diamond,&s,&w,&[f],&[]).is_none());
            let mut hollow = w.clone();
            for z in -3..=0 { hollow.set(at(-7,-2,z),"air"); }
            assert!(exit(&s,&hollow).is_none());
            for (cell,id) in [(f.up().up(),"stone"),(at(0,1,-1),"water"),(at(0,0,-1),"gravel")] {
                let mut bad = w.clone();
                bad.set(cell,id);
                assert!(exit(&s,&bad).is_none());
            }
            let mut poor = s.clone();
            let pick = poor.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - 5;
            assert!(exit(&poor,&w).is_none());
            let mut supports = vec![f.down(),at(-1,-1,-1)];
            for m in route {
                assert_eq!(s.feet(),m.from);
                assert!(shelf::retain(&s,&w,&m,Mineral::Iron));
                if m.kind == MoveKind::Ascend { assert!(still_safe(&s,&w,&m)); }
                assert!(m.place.is_none() && !m.sprint);
                for p in m.breaks {
                    assert!(!supports.contains(&p));
                    w.set(p,"air");
                }
                supports.push(m.to.down());
                s.pos = m.to.bottom_center();
            }
        }
    }

    #[test]
    fn retreat_crosses_an_old_fork_and_turns_above_a_sealed_aquifer() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for flat in [0, 1, 2] {
                let mut w = GridWorld::flat();
                let f = BlockPos::new(0, 50, 0);
                let at = |x, y, z| f.offset(dx*x - dz*z, y, dz*x + dx*z);
                let fork = at(2, 2, 0);
                let old = at(2, 0, -2);
                let mut open = |p: BlockPos| {
                    for y in 0..=2 { w.set(p.offset(0, y, 0), "air"); }
                    w.set(BlockPos::new(p.x, f.y-2, p.z), "water");
                };
                for i in 0..=2 {
                    open(at(i, i, 0));
                    open(at(2, i, i-2));
                }
                for i in 1..=flat { open(at(2, 2, i)); }
                for i in 1..=4 { open(at(2, 2+i, flat+i)); }
                let s = Sim::new(w.clone(), f.bottom_center()).snapshot();
                for history in [vec![old, fork, f], vec![f]] {
                    let route = branch_ascent(&s, &w, &history).unwrap();
                    assert_eq!(route[1].to, fork);
                    assert!(route.last().unwrap().to.y >= f.y+3);
                    assert!(route.iter().all(|m| m.to != old && m.to.y >= m.from.y
                        && m.breaks.is_empty() && m.place.is_none() && !m.sprint));
                    let mut visited = BTreeSet::from([f]);
                    assert!(route.iter().all(|m| visited.insert(m.to)));
                }
                for (p, block) in [(fork.up(), "water"), (fork.down(), "gravel"),
                    (at(1,3,0), "stone"), (at(2,3,flat+1), "lava")] {
                    let mut blocked = w.clone();
                    blocked.set(p, block);
                    assert!(branch_ascent(&s, &blocked, &[old, fork, f]).is_none(), "{p:?} {block}");
                }
            }
        }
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

    // A furnace pickup moves one cell. The next stair starts on that
    // new footing, and the ore pickup at its foot ends in a side alcove.
    fn interrupted() -> (GridWorld, Snapshot, ReturnPath, Vec<BlockPos>) {
        let (mut w,mut s,mut path,cells)=mine();
        let old=s.feet();
        path.observe(&s,&w,false);
        s.tick += 1000;
        for i in 0..=3 {
            let p=old.offset(1+i,-i,0);
            for dy in 0..=2 { w.set(p.offset(0,dy,0),"air"); }
            record(&mut path,&mut s,&w,p);
        }
        let bottom=s.feet();
        path.observe(&s,&w,false);
        for i in 1..=2 {
            let p=bottom.offset(0,0,i);
            w.set(p,"air");
            w.set(p.up(),"air");
            record(&mut path,&mut s,&w,p);
        }
        path.observe(&s,&w,false);
        (w,s,path,cells)
    }

    #[test]
    fn side_pickup_rejoins_two_confirmed_flights_after_workshop_interruptions() {
        let (w,mut s,path,cells)=interrupted();
        assert_eq!(path.stairs.len(),2);
        let mut prev=s.feet();
        let mut replayed=Vec::new();
        for _ in 0..2 {
            let moves=path.route(&s,&w).expect("reconnect to previous flight");
            assert!(moves.len()<=LEG);
            for m in moves {
                assert_eq!(m.from,prev);
                assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                assert!(safe(&s,&w,m.to));
                prev=m.to;
                replayed.push(prev);
            }
            s.pos=prev.bottom_center();
        }
        assert_eq!(prev,cells[0]);
        assert!(replayed.ends_with(&cells.iter().copied().rev().collect::<Vec<_>>()));
        assert!(path.route(&s,&w).is_none());
    }

    #[test]
    fn reconnect_refuses_wet_unloaded_blocked_or_threatened_aisles() {
        let (w,mut s,path,_)=interrupted();
        let p=s.feet().offset(0,0,-1);
        for (at,block) in [(p,"water"),(p.up(),"lava"),(p,"stone"),(p.down(),"air"),
            (p.down(),"gravel"),(p.down(),"magma_block"),(p.up(),"stone")] {
            let mut changed=w.clone();
            changed.set(at,block);
            // The flat fixture has solid stone below. Removing just the
            // floor still permits a supported one-block dip and climb.
            if block == "air" { changed.set(at.down(),"air"); }
            assert!(path.route(&s,&changed).is_none(),"{at:?} {block}");
        }
        let mut dip=w.clone();
        dip.set(p.down(),"air");
        let steps=path.route(&s,&dip).expect("supported one-step dip");
        assert_eq!(steps[0].to,p.down());
        assert!(steps.iter().all(|m|safe(&s,&dip,m.to)));
        let mut unloaded=w.clone();
        unloaded.limit=1;
        assert!(path.route(&s,&unloaded).is_none());
        let q=s.feet().offset(-7,2,-2);
        s.entities.push(EntityInfo{alive:true,hostile:true,pos:q.center(),..Default::default()});
        assert!(path.route(&s,&w).is_none());
    }

    #[test]
    fn a_distant_or_invalidated_archive_never_authorizes_an_unrelated_ascent() {
        let (mut w,mut s,mut path,_)=interrupted();
        let start=s.feet();
        for i in 1..=CONNECT as i32+1 {
            let p=start.offset(0,0,i);
            w.set(p,"air");
            w.set(p.up(),"air");
            s.pos=p.bottom_center();
        }
        assert!(path.route(&s,&w).is_none());
        s.pos=start.bottom_center();
        assert!(path.route(&s,&w).is_some());
        s.dead=true;
        path.observe(&s,&w,false);
        s.dead=false;
        assert!(path.stairs.is_empty());
        assert!(path.route(&s,&w).is_none());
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

    // A new diamond stair starts above the previous gallery. At the top
    // of that new stair the direct return path has ended. Reaching the
    // original surface flight requires giving up five levels first.
    fn raised_gallery(length: i32) -> (GridWorld, Snapshot, ReturnPath, BlockPos) {
        let (mut w, mut s, mut path, _) = mine();
        let bottom = s.feet();
        for i in 1..=length + 5 {
            let p = bottom.offset(i, (i - length).max(0), 0);
            for dy in 0..=2 { w.set(p.offset(0, dy, 0), "air"); }
            if i == length / 2 { path.observe(&s, &w, false); }
            record(&mut path, &mut s, &w, p);
        }
        let landing = s.feet();
        for i in 1..=6 {
            let p = landing.offset(0, -i, i);
            for dy in 0..=2 { w.set(p.offset(0, dy, 0), "air"); }
            record(&mut path, &mut s, &w, p);
        }
        path.observe(&s, &w, false);
        assert_eq!(path.route(&s, &w).unwrap().last().unwrap().to, landing);
        s.pos = landing.bottom_center();
        (w, s, path, bottom.offset(length / 2, 0, 0))
    }

    #[test]
    fn gallery_returns_to_an_older_stair_only_with_a_proven_net_climb() {
        let (w, s, path, midpoint) = raised_gallery(24);
        let moves = path.route(&s, &w).unwrap();
        assert!(moves.len() > LEG && moves.len() <= DETOUR_LIMIT);
        assert_eq!(moves.iter().map(|m| m.to.y).min(), Some(s.feet().y - 5));
        assert!(moves.iter().any(|m| m.to == midpoint));
        assert!(moves.last().unwrap().to.y >= s.feet().y + GAIN);
        assert!(moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none() && !m.sprint
            && path.footprint.contains(&m.to) && safe(&s, &w, m.to)));
        let (w, s, path, _) = raised_gallery(48);
        assert!(path.route(&s, &w).is_none());
    }

    #[test]
    fn gallery_refuses_stale_or_partial_evidence_before_going_down() {
        let (w, mut s, mut path, mid) = raised_gallery(24);
        for (p, id) in [(mid,"lava"), (mid.down(),"gravel"), (mid.up(),"stone"),
            (mid.down(),"air"), (s.feet().offset(-1,1,0),"stone")] {
            let mut changed = w.clone();
            changed.set(p,id);
            assert!(path.route(&s, &changed).is_none(), "{p:?} {id}");
        }
        s.entities.push(EntityInfo {alive:true,hostile:true,pos:mid.center(),..Default::default()});
        assert!(path.route(&s,&w).is_none());
        s.entities.clear();
        path.footprint.retain(|&p| p != mid);
        assert!(path.route(&s,&w).is_none());
        s.dead = true;
        path.observe(&s,&w,false);
        assert!(path.footprint.is_empty());
    }

    #[test]
    fn forced_descent_retraces_confirmed_landings_only_and_preserves_the_mine() {
        let (mut w, mut s, mut path, cells) = mine();
        let bottom = s.feet();
        for i in 0..=12 {
            let p = bottom.offset(i, -i, 0);
            for dy in 0..=2 { w.set(p.offset(0, dy, 0), "air"); }
            s.tick += 5;
            s.pos = p.bottom_center();
            path.observe(&s, &w, false);
            path.observe_egress(&s, &w);
        }
        assert_eq!(path.trail.back(), Some(&bottom));
        let steps = path.route(&s, &w).unwrap();
        assert_eq!(steps.len(), 12);
        assert!(steps.iter().all(|m| still_safe(&s, &w, m)));
        assert_eq!(steps.last().unwrap().to, bottom);
        let mut changed = w.clone();
        changed.set(steps[0].to.down(), "lava");
        assert!(path.route(&s, &changed).is_none());
        s.tick += 201;
        assert!(path.route(&s, &w).is_none());
        s.pos = bottom.bottom_center();
        assert_eq!(path.route(&s, &w).unwrap().last().unwrap().to, cells[0]);
        path.observe_egress(&s, &w);
        assert_eq!(path.egress.len(), 1);
    }

    #[test]
    fn egress_never_bridges_a_shaft_or_reverses_a_flat_leg_without_cover() {
        let mut w = GridWorld::flat();
        let top = BlockPos::new(0, 64, 0);
        let mut s = Sim::new(w.clone(), top.bottom_center()).snapshot();
        let mut path = ReturnPath::default();
        for i in 0..=70 {
            s.pos = top.offset(i, 0, 0).bottom_center();
            s.tick += 4;
            path.observe(&s, &w, false);
            path.observe_egress(&s, &w);
        }
        assert_eq!(path.egress.len(), DETOUR_LIMIT);
        assert!(path.route(&s, &w).is_none());
        let p = s.feet().offset(0, -4, 0);
        for dy in 0..4 { w.set(p.offset(0, dy, 0), "air"); }
        s.pos = p.bottom_center();
        path.observe_egress(&s, &w);
        assert_eq!(path.egress.len(), 1);
        assert!(path.route(&s, &w).is_none());
        s.dead = true;
        path.observe(&s, &w, false);
        assert!(path.egress.is_empty());
    }

    #[test]
    fn exposed_shaft_mouth_can_leave_a_lone_pacing_walker_without_cutting() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let p = BlockPos::new(0,13,0);
            let mut w = GridWorld::flat();
            w.ground = p.y;
            let mut s = Sim::new(w.clone(), p.bottom_center()).snapshot();
            s.integrated = true;
            let mut path = ReturnPath::default();
            record(&mut path,&mut s,&w,p);
            let actor = p.offset(-6*dx+4*dz,0,-6*dz+4*dx).bottom_center();
            s.entities.push(EntityInfo { alive:true, hostile:true, kind:"zombie".into(),
                pos:actor, height:1.9, ..Default::default() });
            let moves = path.retreat(&s,&w).unwrap();
            assert_eq!(moves.last().unwrap().to,p.offset(4*dx,0,4*dz));
            for m in &moves {
                assert!(m.to.center().distance(actor)>m.from.center().distance(actor)
                    && still_safe(&s,&w,m) && dry_step(&s,&w,m.to,m.from,MoveKind::Traverse).is_some());
            }
            w.set(moves[1].to.down(),"minecraft:lava");
            assert!(!still_safe(&s,&w,&moves[1]));
        }
    }

    #[test]
    fn walker_flank_rejects_concealment_crossfire_and_unstable_routes() {
        for mode in ["hidden","close","remote","hurt","shooter","pack","pit","wet","roof","edge"] {
            let p = BlockPos::new(0,13,0);
            let mut w = GridWorld::flat();
            w.ground = p.y;
            let mut s = Sim::new(w.clone(),p.bottom_center()).snapshot();
            s.integrated = true;
            s.entities.push(EntityInfo {alive:true,hostile:true,kind:"zombie".into(),
                height:1.9,pos:p.offset(-7,0,0).bottom_center(),..Default::default()});
            match mode {
                "hidden" => w.set(p.offset(-3,1,0),"minecraft:stone"),
                "close" => s.entities[0].pos=p.offset(-5,0,0).bottom_center(),
                "remote" => s.integrated=false,
                "hurt" => s.hurt_time=2,
                "shooter" => s.entities[0].kind="skeleton".into(),
                "pack" => s.entities.push(s.entities[0].clone()),
                "pit" => w.set(p.offset(2,-1,0),"minecraft:air"),
                "wet" => w.set(p.offset(2,0,0),"minecraft:water"),
                "roof" => w.set(p.offset(2,1,0),"minecraft:stone"),
                _ => w.set(p.offset(2,-1,1),"minecraft:air"),
            }
            assert!(walker_flank(&s,&w).is_none(),"{mode}");
        }
    }

    #[test]
    fn exposure_reads_are_capped_and_uncertain_routes_are_rejected() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let mut w = GridWorld::flat();
        let p = BlockPos::new(0, 64, 0);
        let mut s = Sim::new(w.clone(), p.bottom_center()).snapshot();
        w.set(p.offset(9, 1, 0), "stone");
        let w = Count(w, Cell::new(0));
        s.entities.push(EntityInfo { hostile: true, alive: true, kind: "skeleton".into(),
            pos: p.offset(12, 0, 0).bottom_center(), height: 1.9, ..Default::default() });
        assert!(!exposed(&s, &w, p));
        assert!(w.1.get() <= 10);
        w.1.set(0);
        s.entities.resize(32, s.entities[0].clone());
        assert!(exposed(&s, &w, p));
        assert_eq!(w.1.get(), 64);
    }

    #[test]
    fn surface_reserve_is_finite_and_requires_an_observed_mouth() {
        let w = GridWorld::flat();
        let top = BlockPos::new(0, 64, 0);
        let mut s = Sim::new(w.clone(), top.bottom_center()).snapshot();
        let mut path = ReturnPath::default();
        path.reserve_probe(top);
        assert!(!path.from_surface_probe());
        for n in -6..SURFACE_CAPACITY as i32 {
            record(&mut path, &mut s, &w, top.offset(n, 0, 0));
            if n == 0 { path.reserve_probe(top); }
            assert!(path.trail.len() <= SURFACE_CAPACITY);
        }
        assert_eq!(path.trail.front(), Some(&top));
        assert_eq!(path.trail.len(), SURFACE_CAPACITY);
        record(&mut path, &mut s, &w, top.offset(SURFACE_CAPACITY as i32, 0, 0));
        assert!(!path.from_surface_probe());
        assert_eq!(path.trail.len(), CAPACITY);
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
        for i in 160..240 {
            let p = top.offset(0, -(i / 2), i);
            for dy in 0..=2 { w.set(p.offset(0, dy, 0), "air"); }
            record(&mut path, &mut s, &w, p);
        }
        assert_eq!(path.footprint.len(), FOOTPRINT);
        assert!(!path.footprint.contains(&top));
    }
}
