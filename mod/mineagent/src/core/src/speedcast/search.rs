//! Short visual surveys on campaign decisions only. A distant sample is a
//! lead, never a block interaction or permission to enter a fluid.
use super::*;
use crate::{
    blocks::BlockInfo,
    path::{Goal, PathContext, plan},
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
};

#[path = "search_report.rs"]
mod search_report;
#[path = "pool_recovery.rs"]
mod pool_recovery;
use pool_recovery::Pool;
use search_report::{Scan, Totals};

const RADIUS: i32 = 32;
const LIMIT: usize = 12_000;
const GLANCE_READS: usize = 192;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    FillBucket,
    CoolEdge,
    CastOrCool,
    CastFrame,
    Departure,
}

impl Purpose {
    fn cooling(self) -> bool {
        matches!(self, Self::CoolEdge | Self::CastOrCool)
    }
}

// JNI level queries can dwarf path planning. Cache reads for this one
// decision only, and treat anything beyond the budget as unknown terrain.
struct Survey<'a> {
    world: &'a dyn BlockView,
    limit: usize,
    seen: RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
    denied: Cell<bool>,
    missing: Cell<usize>,
}
impl<'a> Survey<'a> {
    fn new(world: &'a dyn BlockView, limit: usize) -> Self {
        Self { world, limit, seen: RefCell::default(), denied: Cell::new(false), missing: Cell::new(0) }
    }
}
impl BlockView for Survey<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if let Some(b) = self.seen.borrow().get(&p) {
            return b.clone();
        }
        if self.seen.borrow().len() >= self.limit {
            self.denied.set(true);
            return None;
        }
        let b = self.world.block(p);
        if b.is_none() { self.missing.set(self.missing.get()+1); }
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
fn surface(w: &dyn BlockView, mut p: BlockPos, water: bool, lava_depth: u8) -> Option<BlockPos> {
    if w.block(p)?.is_air() {
        let depth = if water { 6 } else { lava_depth };
        for _ in 0..depth {
            p = p.down();
            if !w.block(p)?.is_air() {
                return Some(p);
            }
        }
        // From a hill the river can be well below the six local layers.
        // One extra probe at the Overworld waterline avoids tracing every
        // air column to bedrock. A lead still needs a visible, dry route.
        if water && (63..=88).contains(&p.y) {
            let shore = BlockPos::new(p.x, 62, p.z);
            if source(w, shore, true) && air(w, shore.up()) {
                return Some(shore);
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
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cover {
    Clear,
    EdgeOnly,
    CoolingOnly,
}

// A two-high gallery can support a verified water pour even though
// there is no room for a frame. Keep both standing cells and lateral
// footing dry. Solid cave walls may replace the usual open shoulders.
fn cooling_shelf(
    s: &Snapshot,
    w: &dyn BlockView,
    lip: BlockPos,
    (a, b): (i32, i32),
) -> Option<Cover> {
    if lip.y >= 48 || s.feet().y >= 48 || lip.y != s.feet().y {
        return None;
    }
    for p in [lip, lip.offset(a, 0, b)] {
        if !solid(w, p.down())
            || !air(w, p)
            || !air(w, p.up())
            || p != s.feet() && occupied(s, p)
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(p.bottom_center()) < 49.
            })
        {
            return None;
        }
        for side in [-1, 1] {
            let q = p.offset(side * b, 0, -side * a);
            if !solid(w, q.down())
                || !w.block(q).is_some_and(|block| {
                    block.fluid == Fluid::None
                        && !block.dangerous
                        && !block.falls
                        && (block.is_air() || block.full() && !block.unsafe_floor)
                })
            {
                return None;
            }
        }
    }
    Some(Cover::CoolingOnly)
}

fn clean_bank(s: &Snapshot, w: &dyn BlockView, p: BlockPos, d: (i32, i32)) -> Option<Cover> {
    let mut cover = Cover::Clear;
    for q in [p, p.offset(d.0, 0, d.1)] {
        if !solid(w, q.down()) || !air(w, q.up()) || !air(w, q.up().up())
            || q != s.feet() && occupied(s, q)
        {
            return None;
        }
        let b = w.block(q)?;
        if !b.is_air() {
            // The edge planner alone can validate a tiny vegetation trim.
            // The walk itself must remain safe without any terrain edits.
            if !matches!(b.id.as_str(), "short_grass" | "fern" | "leaf_litter")
                || !b.passable() || b.unsafe_floor || b.fluid != Fluid::None
            {
                return None;
            }
            cover = Cover::EdgeOnly;
        }
    }
    if s.entities
        .iter()
        .any(|e| e.alive && e.hostile && e.pos.distance(p.bottom_center()) < 7.)
    {
        return None;
    }
    // Avoid a single-block spit bounded by lava, unstable material or fire.
    [-1, 1].into_iter().all(|n| {
        let side = p.offset(n * d.1, 0, -n * d.0);
        solid(w, side.down())
            && w.block(side)
                .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
    }).then_some(cover)
}

// A bucket can reach over one strip of beach or down a raised river
// bank. Keep our feet on stable blocks and let the actual bucket ray
// verify reach from the proposed stance before dispatch.
fn water_stance(
    s: &Snapshot,
    w: &dyn BlockView,
    bank: BlockPos,
    a: i32,
    b: i32,
) -> Option<BlockPos> {
    let options = [bank, bank.up(), bank.down(), bank.offset(a, 0, b)];
    // Prefer a rock shelf behind a narrow beach. A wide beach is also a
    // usable water stop when every sand layer rests on known solid ground.
    [false, true].into_iter().find_map(|sand| {
        options.into_iter().find(|&at| {
            (if sand { Speedcast::supported_beach(w, at) } else { solid(w, at.down()) })
                && air(w, at)
                && air(w, at.up())
                && (at == s.feet() || !occupied(s, at))
                && !s
                    .entities
                    .iter()
                    .any(|e| e.alive && e.hostile && e.pos.distance(at.bottom_center()) < 7.)
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shore {
    Water,
    Lava,
    Rear,
}

#[cfg(test)]
fn dry_route(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<BlockPos> {
    checked_leg(s, w, p, Shore::Lava)
}

fn checked_leg(s: &Snapshot, w: &dyn BlockView, p: BlockPos, shore: Shore) -> Option<BlockPos> {
    let rear_row = shore == Shore::Rear;
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_place = false;
    ctx.allow_break = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    let safe = |to: BlockPos| {
        (solid(w, to.down()) || shore == Shore::Water && Speedcast::supported_beach(w, to))
            && !s.entities.iter().any(|e| {
                e.alive && e.hostile && e.pos.distance(to.bottom_center()) < 5.
            })
            && DIR.iter().all(|&(dx, dz)| {
                w.block(to.offset(dx, 0, dz))
                    .is_some_and(|b| !b.dangerous && !b.is_lava())
                    && (!rear_row || w.block(to.offset(dx, -1, dz))
                        .is_some_and(|b| !b.dangerous && !b.is_lava()))
            })
    };
    // A long, open downhill terrace fans out beyond the A* expansion
    // budget. For a previewed rim, prove a narrow approach using the same
    // movement rules all the way to the back row before releasing a leg.
    let direct = || -> Option<BlockPos> {
        use crate::path::MoveKind;
        let mut from = s.feet();
        let dx = (p.x - from.x).abs();
        let dz = (p.z - from.z).abs();
        if !(12..=72).contains(&dx.max(dz)) || dx.min(dz) > 4 || from.y <= p.y {
            return None;
        }
        let mut moves = Vec::new();
        let mut leg = p;
        let mut level_steps = 0;
        let mut flat = None;
        for i in 1..=dx + dz {
            let x_first = if dx < dz { from.x != p.x } else { from.z == p.z };
            let (x, z) = if x_first {
                ((p.x - from.x).signum(), 0)
            } else {
                (0, (p.z - from.z).signum())
            };
            ctx.neighbours(from, &mut moves);
            let prev = from;
            from = moves.iter().find(|m| {
                m.to.x == from.x + x && m.to.z == from.z + z
                    && matches!(m.kind, MoveKind::Traverse | MoveKind::Descend)
                    && m.breaks.is_empty() && m.place.is_none() && safe(m.to)
            })?.to;
            level_steps = if prev.y == from.y { level_steps + 1 } else { 0 };
            // A goal on the first cell after a drop can register before
            // ground contact. Prefer a tread with level entry and runout.
            if (25..=33).contains(&i) && level_steps >= 3 { flat = Some(prev); }
            if i == 32 { leg = from; }
        }
        (from == p).then_some(if dx + dz > 32 { flat.unwrap_or(leg) } else { p })
    };
    if rear_row && let Some(q) = direct() {
        return Some(q);
    }
    let path = plan(&ctx, s.feet(), &Goal::Block(p), 360);
    (path.complete && path.moves.len() <= 110 && path.moves.iter().all(|m| safe(m.to)))
        .then(|| path.moves.get(31).map_or(p, |step| step.to))
}

// One survey per decision, shared read budget for short and long ranges.
// Walk no more than 32 moves before checking line of sight and terrain again.
#[derive(Default)]
pub(super) struct Memory {
    lava: Totals,
    pool: Option<Pool>,
    lake_sample: Option<(u64, BlockPos, bool)>,
    limited_cast: Option<(u64, BlockPos)>,
    water: Totals,
    water_stop: Option<(u64, BlockPos)>,
    old_lanes: Lanes,
    sightings: VecDeque<Sighting>,
    glanced: Option<(BlockPos, u64)>,
    moving_glance: Option<(BlockPos, u64)>,
    last_rim_stop: Option<(BlockPos, u64)>,
    last: Option<(BlockPos, u64, bool, Option<BlockPos>)>,
    failed: VecDeque<(BlockPos, u64, bool)>,
    mining_frontier: crate::forage::Forage,
}

// Keep the visible source and the actual dry bank it led to. Never
// cache a path, a casting decision or a world read across observations.
#[derive(Clone, Copy)]
struct Sighting {
    seed: BlockPos,
    bank: BlockPos,
    outward: (i32, i32),
    tick: u64,
}

impl Sighting {
    fn current(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let (a, b) = self.outward;
        let connected = || {
            (0..4).any(|i| {
                let q = self.seed.offset(i * a, 0, i * b);
                q.offset(a, 1, b) == self.bank
                    && (0..=i).all(|j| {
                        let cell = self.seed.offset(j * a, 0, j * b);
                        source(w, cell, false) && air(w, cell.up())
                    })
            })
        };
        s.tick.checked_sub(self.tick).is_some_and(|age| age <= 1800)
            && s.feet().dist_sqr(self.seed) <= 80 * 80
            && connected()
            && clean_bank(s, w, self.bank, self.outward).is_some()
            && visible(s, w, self.seed)
            && crate::combat::line_of_sight(w, s.eye(), self.bank.center())
    }
}

fn eligible_glance(s: &Snapshot) -> bool {
    s.integrated
        && safe(s)
        && s.on_ground
        && s.food >= 16
        && s.health >= 16.
        && s.feet().y >= 48
        && !s.in_water
        && !s.gliding
        && !s.screen_open
        && s.vehicle.is_none()
        && s.menu.is_none()
        && s.damage_taken <= 0.
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

// Adjacent legs overlap by design. Penalize crossing an older survey or
// following it in parallel inside the local scan radius. Only consider the
// closest overlap, so a long stay in a confined area cannot dominate the
// route cost forever. A necessary retreat remains a valid candidate.
fn overlap(origin: BlockPos, end: BlockPos, surveys: &VecDeque<BlockPos>) -> f64 {
    let mut nearest = f64::from(RADIUS * RADIUS);
    for &q in surveys {
        if (q.y - end.y).abs() > 8 {
            continue;
        }
        let previous = q.bottom_center();
        let from = previous.sub(origin.bottom_center()).horizontal();
        if from.dot(from) < 18. * 18. {
            continue;
        }
        let to = previous.sub(end.bottom_center()).horizontal();
        nearest = nearest.min(to.dot(to));
    }
    (6. * (f64::from(RADIUS) - nearest.sqrt())).min(120.)
}

// Prefer a clear forward view once a full dry leg is possible. Each of
// three short eye-height rays ends at the first obstruction or unknown
// cell. Only geometry matters here, never the identity or location of a
// hidden source. At most 16 long endpoints x 12 cells, from the existing
// frontier cache before its local escape reserve is released.
fn outlook(w: &dyn BlockView, from: BlockPos, end: BlockPos) -> f64 {
    let dx = end.x - from.x;
    let dz = end.z - from.z;
    if end.y < 48 || dx*dx + dz*dz <= 12*12 {
        return 0.;
    }
    // Pick the nearest octant. Rays follow the next four full cells of
    // that lane and its two neighbors. Partial sight still has value.
    let x = if dx.abs()*5 < dz.abs()*2 { 0 } else { dx.signum() };
    let z = if dz.abs()*5 < dx.abs()*2 { 0 } else { dz.signum() };
    let mut blocked = 0;
    for side in [-1, 0, 1] {
        let a = (x - side*z).signum();
        let b = (z + side*x).signum();
        for n in 1..=4 {
            if !w.block(end.offset(a*n,1,b*n)).is_some_and(|cell|
                cell.collision == 0. && cell.fluid == Fluid::None && !cell.dangerous)
            {
                blocked += 5-n;
                break;
            }
        }
    }
    4. * f64::from(blocked)
}

// A sequence of locally fresh parallel tracks can still close a large
// loop. Rank prolonged searches by progress toward the nearest edge of
// the actual bank observations. Include the origin so an outbound leg
// at the edge scores zero. This is a preference only: a dead end still
// admits a verified dry retreat. No extra block reads or route searches.
fn lava_coverage(origin: BlockPos, end: BlockPos, surveys: &VecDeque<BlockPos>) -> f64 {
    let local = overlap(origin, end, surveys);
    if origin.y < 48 || surveys.len() < 10 {
        return local;
    }
    let mut extents = [0_f64; 8];
    let axes = |p: BlockPos| {
        let x = f64::from(p.x - origin.x);
        let z = f64::from(p.z - origin.z);
        let d = std::f64::consts::FRAC_1_SQRT_2;
        [
            x,
            -x,
            z,
            -z,
            (x + z) * d,
            (x - z) * d,
            (-x + z) * d,
            (-x - z) * d,
        ]
    };
    let mut count = 0;
    for &q in surveys {
        if q.y < 48 || (q.y - origin.y).abs() > 12 {
            continue;
        }
        count += 1;
        for (limit, distance) in extents.iter_mut().zip(axes(q)) {
            *limit = (*limit).max(distance);
        }
    }
    if count < 10 {
        return local;
    }
    // Subtract the current margin: even inside a wide valley,
    // closing the distance to a fresh lane beats circling in place.
    let margin = extents.into_iter().fold(f64::INFINITY, f64::min);
    let remaining = extents
        .into_iter()
        .zip(axes(end))
        .map(|(limit, step)| limit - step)
        .fold(f64::INFINITY, f64::min);
    let span = end
        .bottom_center()
        .sub(origin.bottom_center())
        .horizontal_length();
    local + 18. * (span + remaining - margin).clamp(0., 32.)
}

// High ridges can spend the distant survey budget tracing air columns
// down to the valley. After a truncated cast scan, favor a contour or
// gentle descent toward recently walked ground. Never score a block by
// hidden fluid data or reward descending below the known local floor.
// The cap matches one obstructed outlook, so a fresh lane still wins
// over backtracking to the valley. A necessary climb stays eligible.
fn ridge_cost(origin: BlockPos, end: BlockPos, trail: &VecDeque<BlockPos>) -> f64 {
    if origin.y < 48 || end.y < 48 {
        return 0.;
    }
    let low = trail.iter()
        .filter(|p| p.y >= 48 && origin.dist_sqr(**p) <= 80 * 80)
        .map(|p| p.y)
        .min().unwrap_or(origin.y);
    if low >= origin.y {
        return 0.;
    }
    // Four blocks down covers half the local eight-layer profile.
    // Keep a gradient even on taller ridges. Never prefer a pit.
    let floor = low.max(origin.y - 4);
    6. * f64::from((end.y - floor).abs().min(8))
}

// A long surface loop can return after the local 64-step trail has
// expired. Retain sparse, actual departure positions, never proposed
// destinations. Nothing here can authorize a move or suppress a real bank.
#[derive(Default)]
struct Lanes {
    points: VecDeque<(u64, BlockPos)>,
}

impl Lanes {
    fn record(&mut self, tick: u64, p: BlockPos) {
        if p.y < 48 || self.points.iter().any(|&(_, q)| p.dist_sqr(q) < 12 * 12) {
            return;
        }
        if self.points.len() == 256 {
            self.points.pop_front();
        }
        self.points.push_back((tick, p));
    }

    fn nearby(&mut self, tick: u64, p: BlockPos) -> Vec<BlockPos> {
        if self.points.back().is_some_and(|&(t, _)| t > tick) {
            self.points.clear();
        }
        if p.y < 48 || self.points.len() < 64 {
            return Vec::new();
        }
        // Only widely separated new departures append a point. A mine
        // trip or a loop on familiar ground can leave the last 24 points
        // unchanged for minutes. Age protects a fresh track even then,
        // without making those lanes invisible until we break the loop.
        self.points.iter().filter_map(|&(t, q)| {
            (tick.saturating_sub(t) >= 2400 && (p.y-q.y).abs() <= 16
                && p.dist_sqr(q) <= 112 * 112).then_some(q)
        }).collect()
    }
}

// Penalize the next endpoint and a short projection along the same
// bearing. A glancing departure can miss a stale track that a continued
// straight run would cross. Use only the nearest old survey at each
// distance so dense regions cannot accumulate an unbounded penalty.
fn old_lane_cost(origin: BlockPos, end: BlockPos, old: &[BlockPos]) -> f64 {
    if old.is_empty() { return 0.; }
    let ahead = end.offset(2*(end.x-origin.x),0,2*(end.z-origin.z));
    let (mut now,mut later) = (72*72,52*52);
    for &p in old {
        now = now.min(end.dist_sqr(p));
        later = later.min(ahead.dist_sqr(p));
    }
    18. * (72. - (now as f64).sqrt()) + 8. * (52. - (later as f64).sqrt())
}

// Above the valleys, a safe descent brings more of the waterline into
// survey range. Do not reward descending into a depression below it. This
// only ranks frontier legs after direct observations and saved banks fail.
// Keep the bonus bounded so a fresh contour can beat a surveyed switchback.
fn water_coverage(origin: BlockPos, end: BlockPos, surveys: &VecDeque<BlockPos>) -> f64 {
    let coverage = overlap(origin, end, surveys);
    // The local surface probe can already see six layers below the floor.
    if origin.y <= 69 {
        return coverage;
    }
    let drop = (origin.y - end.y.max(69)).clamp(0, 7);
    coverage + 16. * f64::from(7 - drop)
}

impl Speedcast {
    pub(crate) fn visible_lava(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
        source(w, p, false) && air(w, p.up()) && visible(s, w, p)
    }

    // Share the same bounded dune proof with the live bucket controller.
    // Never admit gravel, sand above a void, or a lava working platform.
    pub(crate) fn supported_beach(w: &dyn BlockView, at: BlockPos) -> bool {
        w.block(at.down()).is_some_and(|b| matches!(b.id.as_str(), "sand" | "red_sand"))
            && crate::forage::safe(w, at)
    }

    pub(crate) fn compact_stock(s: &Snapshot) -> bool {
        edge::stocked(s)
    }

    // A visible stream or a deep source is not a cooling opportunity.
    // Keep the current route until a potentially useful edge comes into view.
    pub(crate) fn mining_source(w: &dyn BlockView, p: BlockPos, water: bool) -> bool {
        source(w, p, water) && (water || (solid(w, p.down()) && air(w, p.up())))
    }

    // A lead for the reinforced edge policy, never a mining source.
    // Only the first submerged cell may be replaced, against a known
    // natural floor. A deeper or flowing column remains ineligible.
    pub(crate) fn backing_material(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<&'static str> {
        if p.y >= 0 || s.feet().y != p.y + 1 || !s.integrated
            || !source(w, p, false) || !source(w, p.down(), false)
            || !w.block(p.down().down()).is_some_and(|b| b.full() && b.standable()
                && !b.falls && !b.avoid_break && b.fluid == Fluid::None && matches!(b.id.as_str(),
                    "stone" | "deepslate" | "tuff" | "granite" | "diorite" | "andesite"))
            || !s.inventory.iter().take(36).flatten().any(|i|
                matches!(i.short(), "diamond_pickaxe" | "netherite_pickaxe")
                    && i.durability_left().is_some_and(|n| n >= 32))
        {
            return None;
        }
        ["cobbled_deepslate", "cobblestone"].into_iter().find(|&id| {
            s.inventory.iter().take(36).flatten()
                .any(|i| i.short() == id && i.count > 12 && i.plain_stack)
        })
    }

    // Use the dry frontier planner's bearing and recent terrain memory
    // independently of food trips. Herds must not pull a lake search back
    // to the same pasture. Preserve all threat signals for route checks.
    pub(crate) fn mining_frontier(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        heading: u32,
        span: f64,
        exit: Option<BlockPos>,
    ) -> Option<BlockPos> {
        let mut terrain = s.clone();
        terrain
            .entities
            .retain(|e| e.hostile || e.targeting_me || e.fuse_lit || e.is_player);
        let planner = &mut self.survey.mining_frontier;
        if s.count("water_bucket") > 0 {
            let old = self.survey.old_lanes.nearby(s.tick, s.feet());
            let limited = self.survey.limited_cast == Some((s.tick, s.feet()));
            let result = planner.view_frontier(&terrain, w, heading, span, exit,
                Some((&|from,p,trail| lava_coverage(from,p,trail) + old_lane_cost(from,p,&old)
                    + if limited { ridge_cost(from,p,trail) } else { 0. },
                    Some(outlook))));
            if result.is_some() {
                self.survey.old_lanes.record(s.tick, s.feet());
            }
            result
        } else {
            planner.scored_frontier(&terrain, w, heading, span, exit, Some(&water_coverage))
        }
    }

    // A diamond pick can harvest a shallow cooled edge even when a
    // lake is too small for a mould. Preview the actual bucket policy
    // from a dry stance before sending the player towards the source.
    pub(crate) fn mining_bank(s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
        Self::mining_bank_for(s, world, false)
    }

    pub(crate) fn funded_cast(s: &Snapshot) -> bool {
        s.food >= 16 && !s.gliding && s.damage_taken <= 0.
            && s.count("shield") > 0 && s.count("obsidian") < 10
            && s.count("blaze_rod") + s.count("blaze_powder") + s.count("ender_eye") == 0
            && crate::progression::deep_meal::reserve(s) >= 8 && edge::stocked(s)
    }

    // Once exploration ends only divert an ore scout for an actual compact
    // cast. No horizon sweep, ordinary mould, cooling or partial waypoint.
    // Departure validates both directions before pinning the dry walk.
    pub(crate) fn departure_rim(s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
        Self::glance_rim(s, world, Purpose::Departure, &VecDeque::new())
    }

    // A tree or lip can screen a pool from both endpoints of one dry
    // survey leg. Only brake for a visible, funded and reachable cast.
    // The ordinary handoff rechecks the actual stance before using a bucket.
    pub(crate) fn moving_rim(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
        if !eligible_glance(s)
            || !Self::funded_cast(s)
            || self
                .survey
                .moving_glance
                .is_some_and(|(p, t)| s.tick >= t && (s.tick - t < 20 || p.dist_sqr(s.feet()) < 36))
            || self.survey.last.is_some_and(|(p, t, water, _)| {
                !water && s.tick >= t && s.tick - t < 60 && p.dist_sqr(s.feet()) < 16
            })
        {
            return None;
        }
        self.survey.moving_glance = Some((s.feet(), s.tick));
        self.survey.failed.retain(|(_, until, _)| *until > s.tick);
        let bank = Self::glance_rim(s, world, Purpose::CastFrame, &self.survey.failed)?;
        if self.survey.last_rim_stop.is_some_and(|(p, t)| {
            s.tick
                .checked_sub(t)
                .is_some_and(|dt| dt < 400 && p.dist_sqr(bank) <= 100)
        }) {
            return None;
        }
        self.survey.last_rim_stop = Some((bank, s.tick));
        Some(bank)
    }

    fn glance_rim(
        s: &Snapshot,
        world: &dyn BlockView,
        purpose: Purpose,
        failed: &VecDeque<(BlockPos, u64, bool)>,
    ) -> Option<BlockPos> {
        let mut w = Survey::new(world, GLANCE_READS);
        let mut seeds = Vec::new();
        for r in [4i32, 8, 12, 16] {
            for (x, z) in DIR {
                for side in (-r..r).step_by(4) {
                    for dy in [-1, -2] {
                        let p = s.feet().offset(x * r - z * side, dy, z * r + x * side);
                        if source(&w, p, false) && visible(s, &w, p) {
                            seeds.push(p);
                        }
                    }
                }
            }
        }
        if seeds.is_empty() {
            return None;
        }
        // Only a line-of-sight hit may pay for the bounded rim preview.
        // Departure already checks the path separately. An interruption
        // needs room for the route proof here, inside the same bounded view.
        w.limit = if purpose == Purpose::Departure {
            2048
        } else {
            4096
        };
        let mut probes = 2;
        let (bank, _) = route(
            s,
            &w,
            purpose,
            (seeds, visible),
            failed,
            &mut probes,
            &mut Scan::default(),
        )?;
        if purpose == Purpose::CastFrame && bank == s.feet() {
            super::hint_with_break(s, &w, true)?;
        }
        Some(bank)
    }

    // A conventional obsidian survey already pays to locate nearby lava.
    // When a fresh run can still cast locally, inspect those same sources
    // before falling back to cooling. No extra survey or lake leg.
    pub(crate) fn mining_bank_for(
        s: &Snapshot, world: &dyn BlockView, allow_compact: bool,
    ) -> Option<BlockPos> {
        Self::survey_for(s, world, allow_compact, &mut Totals::default(), &mut None)
    }

    pub(crate) fn survey_mining_bank(&mut self, s: &Snapshot, w: &dyn BlockView, compact: bool) -> Option<BlockPos> {
        let log = if s.count("water_bucket") == 0 { &mut self.survey.water } else { &mut self.survey.lava };
        Self::survey_for(s, w, compact, log, &mut self.survey.pool)
    }

    pub(crate) fn water_report(&self) -> Json {
        self.survey.water.report()
    }

    pub(crate) fn lava_report(&self) -> Json {
        self.survey.lava.report()
    }

    fn survey_for(s: &Snapshot, world: &dyn BlockView, allow_compact: bool, log: &mut Totals, pool: &mut Option<Pool>) -> Option<BlockPos> {
        let water = s.count("water_bucket") == 0;
        if !safe(s) || !s.on_ground || s.in_water || s.screen_open {
            log.skip(s, "not_ready");
            return None;
        }
        if water && s.count("bucket") == 0 {
            log.skip(s, "no_empty_bucket");
            return None;
        }
        let purpose = if water {
            Purpose::FillBucket
        } else if allow_compact && Self::funded_cast(s)
        {
            Purpose::CastOrCool
        } else {
            Purpose::CoolEdge
        };
        survey(s, world, &VecDeque::new(), purpose, None, log, pool).0
            .filter(|r| r.0 != s.feet()).map(|r| r.1)
    }

    // Passive observations only at non-lake handoffs. At most 160 quick
    // floor probes per 8 blocks. A hit can spend the remaining read budget
    // tracing a short connected row and checking both sight lines.
    pub(crate) fn remember_bank(&mut self, s: &Snapshot, world: &dyn BlockView) {
        if !eligible_glance(s) {
            return;
        }
        let origin = s.feet();
        let m = &mut self.survey;
        if m.glanced
            .is_some_and(|(p, t)| s.tick >= t && (s.tick - t < 20 || p.dist_sqr(origin) < 64))
        {
            return;
        }
        m.glanced = Some((origin, s.tick));
        let w = &Survey::new(world, GLANCE_READS);
        for radius in [4, 8, 12, 16] {
            for side in (-radius..radius).step_by(4) {
                for (a, b) in DIR {
                    for y in [-1, -2] {
                        let seed = origin.offset(a * radius + b * side, y, b * radius - a * side);
                        if !source(w, seed, false)
                            || !air(w, seed.up())
                            || m.sightings.iter().any(|r| {
                                s.tick.checked_sub(r.tick).is_some_and(|t| t < 600)
                                    && r.seed.dist_sqr(seed) <= 16
                            })
                        {
                            continue;
                        }
                        for (dx, dz) in DIR {
                            for step in 1..=4 {
                                let q = seed.offset(step * dx, 0, step * dz);
                                if source(w, q, false) && air(w, q.up()) {
                                    continue;
                                }
                                let sight = Sighting {
                                    seed,
                                    bank: q.up(),
                                    outward: (dx, dz),
                                    tick: s.tick,
                                };
                                if sight.current(s, w) {
                                    m.sightings.retain(|r| r.seed.dist_sqr(seed) > 16);
                                    if m.sightings.len() >= 3 {
                                        m.sightings.pop_front();
                                    }
                                    m.sightings.push_back(sight);
                                    return;
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    // Only a completed local scan counts. A throttled or not-ready
    // handoff contributes no evidence about what the player saw.
    pub(crate) fn empty_lake_sample(&self, s: &Snapshot) -> Option<bool> {
        self.survey.lake_sample.and_then(|(t, p, empty)|
            (t == s.tick && p == s.feet()).then_some(empty))
    }

    pub(crate) fn at_water_bank(&self, s: &Snapshot) -> bool {
        self.survey.water_stop == Some((s.tick, s.feet()))
    }

    pub(crate) fn approach_bank(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        self.survey.water_stop = None;
        self.survey.lake_sample = None;
        self.survey.limited_cast = None;
        let water = s.count("water_bucket") == 0;
        if !safe(s) || !s.on_ground || s.in_water || s.screen_open || s.count("bucket") == 0 {
            if water { self.survey.water.skip(s, "not_ready"); }
            else { self.survey.lava.skip(s, "not_ready"); }
            return None;
        }
        let memory = &mut self.survey;
        if let Some((from, tick, kind, previous)) = memory.last {
            if s.tick < tick {
                *memory = Memory::default();
            } else if water == kind && from.dist_sqr(s.feet()) < 16 {
                if s.tick - tick < 60 {
                    if water { memory.water.skip(s, "throttled"); }
                    else { memory.lava.skip(s, "throttled"); }
                    return None;
                }
                // A failed approach must not keep stealing all 18 scout legs.
                if let Some(dest) = previous {
                    if memory.failed.len() >= 4 {
                        memory.failed.pop_front();
                    }
                    memory
                        .failed
                        .push_back((dest, s.tick.saturating_add(300), water));
                }
            }
        }
        memory.failed.retain(|(_, until, _)| *until > s.tick);
        let purpose = if water {
            Purpose::FillBucket
        } else {
            Purpose::CastFrame
        };
        let recalled = (!water
            && !memory.sightings.is_empty()
            && eligible_glance(s)
            && crate::progression::deep_meal::reserve(s) >= 8
            && igniter(s).is_some())
        .then_some(&memory.sightings);
        let log = if water { &mut memory.water } else { &mut memory.lava };
        let (route, empty, limited) = survey(s, w, &memory.failed, purpose, recalled, log, &mut None);
        if !water {
            memory.lake_sample = Some((s.tick, s.feet(), empty));
            if limited { memory.limited_cast = Some((s.tick, s.feet())); }
        }
        // A stationary water preview is a request to settle, not a failed walk.
        if water && route.is_some_and(|r| r.0 == s.feet()) {
            memory.water_stop = Some((s.tick, s.feet()));
        }
        let route = route.filter(|r| r.0 != s.feet());
        memory.last = Some((s.feet(), s.tick, water, route.map(|r| r.0)));
        route.map(|r| r.1)
    }
}

// The SDK exposes no numeric light map. A visible flame is useful as a
// bearing, but never sufficient evidence on its own (e.g. burning trees).
fn leads(s: &Snapshot, w: &dyn BlockView, water: bool) -> (Vec<BlockPos>, Option<i32>) {
    // Estimate a likely surface from already-paid local columns. Never
    // infer a source from it. Only the outer scan uses this prediction.
    let mut elevations = [0u16; 10];
    let f = s.feet();
    let mut fluids = vec![];
    let mut fire = vec![];
    for dx in (-RADIUS..=RADIUS).step_by(2) {
        for dz in (-RADIUS..=RADIUS).step_by(2) {
            if dx * dx + dz * dz > RADIUS * RADIUS {
                continue;
            }
            // From a ridge a visible valley can be more than nine blocks
            // below us. Continue only 80 open columns on a coarser grid,
            // stopping at the first obstruction. Worst-case open disk:
            // 797 * 9 + 80 * 9 = 7893 reads, leaving over 4000 for the
            // horizon and route checks. Avoid looking straight down cliffs.
            let valley = dx % 6 == 0 && dz % 6 == 0 && dx * dx + dz * dz >= 12 * 12;
            let depth = if valley { 17 } else { 8 };
            let Some(p) = surface(w, f.offset(dx, -1, dz), water, depth) else {
                continue;
            };
            if !water && let Some(count) = elevations.get_mut((f.y - p.y) as usize) {
                *count += 1;
            }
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
    // Require at least one eighth of the 797 local columns to agree.
    let level = elevations.into_iter().enumerate()
        .filter(|&(_, count)| count >= 100)
        .max_by_key(|&(_, count)| count)
        .map(|(depth, _)| f.y - depth as i32);
    (fluids, level)
}

#[cfg(test)]
pub(super) fn approach_bank(s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
    Speedcast::default().approach_bank(s, world)
}

// A five-wide surface pool fits entirely between the six-block valley
// rays. Reuse the first occupied height from each of those rays to sample
// adjacent columns which were still open at the ordinary depth limit.
// No new ray through a roof, route, or remembered observation is inferred.
// Only route() can accept a source, after checking sight and dry access.
fn valley_infill(s: &Snapshot, w: &Survey<'_>) -> Vec<BlockPos> {
    let f = s.feet();
    let mut candidates = Vec::new();
    let seen = w.seen.borrow();
    let open = |p| seen.get(&p).and_then(Option::as_ref).is_some_and(|b| b.is_air());
    for dx in (-30..=30).step_by(6) {
        for dz in (-30..=30).step_by(6) {
            if !(12 * 12..=RADIUS * RADIUS).contains(&(dx * dx + dz * dz)) {
                continue;
            }
            let anchor = f.offset(dx, -9, dz);
            if !open(anchor) {
                continue;
            }
            let mut floor = anchor;
            while floor.y > f.y - 18 && open(floor) {
                floor = floor.down();
            }
            let Some(block) = seen.get(&floor).and_then(Option::as_ref) else {
                continue;
            };
            if block.is_air() {
                // From a high ridge even the deepest ray can end in air.
                // Try one additional elevation near sea level, on the
                // original coarse ray only (at most 80 more samples).
                if (82..=89).contains(&f.y) {
                    candidates.push(BlockPos::new(anchor.x, 63, anchor.z));
                }
                continue;
            }
            for x in [-2, 0, 2] {
                for z in [-2, 0, 2] {
                    if (x != 0 || z != 0) && open(anchor.offset(x, 0, z)) {
                        candidates.push(floor.offset(x, 0, z));
                    }
                }
            }
        }
    }
    drop(seen);
    candidates.sort_unstable_by_key(|p| p.dist_sqr(f));
    let cap = (w.seen.borrow().len() + 640).min(LIMIT - 4000);
    let mut seeds = Vec::new();
    for p in candidates {
        if w.seen.borrow().len() >= cap {
            break;
        }
        if source(w, p, false) {
            seeds.push(p);
        }
    }
    seeds
}

// visible() accepts only strictly descending rays. A 3x3 solid floor
// and both complete rings enclose every such ray, including corner exits
// and an open shaft above the eyes. Use an opaque terrain allowlist rather
// than inferring opacity from collision alone (glass, slabs, leaves).
fn sealed_shaft(s: &Snapshot, w: &dyn BlockView) -> bool {
    let f = s.feet();
    if f.y >= 48 || !s.on_ground || (s.pos.y - f.y as f64).abs() > 0.01
        || s.eye().block() != f.up()
    {
        return false;
    }
    for dy in [1, 0, -1] {
        for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(b) = w.block(f.offset(dx, dy, dz)) else { return false };
                if dx == 0 && dz == 0 && dy >= 0 {
                    if !b.is_air() { return false; }
                } else if !b.full() || b.passable() || !matches!(b.id.as_str(),
                    "stone" | "deepslate" | "cobblestone" | "cobbled_deepslate" | "dirt"
                    | "andesite" | "diorite" | "granite" | "tuff" | "calcite" | "sandstone")
                {
                    return false;
                }
            }
        }
    }
    true
}

fn survey(
    s: &Snapshot,
    world: &dyn BlockView,
    failed: &VecDeque<(BlockPos, u64, bool)>,
    purpose: Purpose,
    recalled: Option<&VecDeque<Sighting>>,
    log: &mut Totals,
    pool: &mut Option<Pool>,
) -> (Option<(BlockPos, BlockPos)>, bool, bool) {
    let water = purpose == Purpose::FillBucket;
    let w = &Survey::new(world, LIMIT);
    let mut stats = Scan::default();
    if purpose.cooling() && sealed_shaft(s, w) {
        // Report the actual small local sample, never a horizon sweep.
        stats.reads = w.seen.borrow().len();
        log.finish(s, purpose, &stats, None);
        return (None, false, false);
    }
    let mut compact_probes = if purpose == Purpose::CastOrCool || purpose == Purpose::CastFrame && edge::stocked(s) { 2 } else { 0 };
    let (mut nearby, level) = leads(s, w, water);
    // Share the ordinary scan budget, failed-bank exclusions and full dry
    // route checks. A remembered point can fill gaps between survey rays.
    if let Some(sights) = recalled {
        for sight in sights {
            if !nearby.contains(&sight.seed) && sight.current(s,w) {
                nearby.insert(0,sight.seed);
            }
        }
    }
    // Recheck the witnessed surface first if still in view, even if the
    // new survey lattice happens to straddle it after a retreat.
    if purpose.cooling() && let Some(p) = pool.as_ref().and_then(|m| m.visible_again(s,w))
        && !nearby.contains(&p)
    {
        nearby.insert(0,p);
    }
    // A single row of shallow sources is useful with a diamond pick.
    // Even/even sampling misses every odd row or column. Interleave a
    // sparse offset lattice at floor height only, without consuming the
    // minimum budget for distant probes and routes on rugged ground.
    if purpose.cooling() && nearby.is_empty() {
        let f = s.feet();
        'rows: for x in (-RADIUS + 1..RADIUS).step_by(2) {
            for z in (-RADIUS + 1..RADIUS).step_by(2) {
                if x * x + z * z > RADIUS * RADIUS || (x + z) % 4 != 0 {
                    continue;
                }
                if w.seen.borrow().len() >= LIMIT - 4000 {
                    break 'rows;
                }
                let p = f.offset(x, -1, z);
                if source(w, p, false) {
                    nearby.push(p);
                }
            }
        }
        nearby.sort_by_key(|p| p.dist_sqr(f));
    }
    if !water && nearby.is_empty() && w.seen.borrow().len() < LIMIT - 4000 {
        nearby = valley_infill(s, w);
    }
    let recheck = !water && s.feet().y >= 48;
    let mut rays = Vec::new();
    if recheck { rays.extend(nearby.iter().copied().take(12)); }
    let mut result = route(s, w, purpose, (nearby, visible), failed, &mut compact_probes, &mut stats);
    if result.is_none() && purpose.cooling() && stats.reached == 0
        && let Some(at) = pool.as_mut().and_then(|m| m.waypoint(s,w))
    {
        stats.intermediate = true;
        result = Some((at,at));
    }
    if result.is_none() {
        if w.seen.borrow().len() > LIMIT - 4000 {
            stats.horizon_cut = true;
        } else {
            stats.horizon = true;
            let distant = horizon(s, w, purpose, level, &mut stats);
            if recheck { rays.extend(distant.iter().copied().take(12)); }
            result = route(s, w, purpose, (distant, visible), failed, &mut compact_probes, &mut stats);
        }
    }
    // Preserve the first pass and its entire route budget. A second
    // look never competes with an already-visible bank.
    if result.is_none() && stats.visible == 0 && !rays.is_empty() {
        let stop = w.seen.borrow().len() + 768;
        let mut strips = Vec::new();
        if let Some(p) = lateral_sight(s, w, &rays, &mut strips) {
            result = route(s,w,purpose,(vec![p], visible),failed,&mut compact_probes,&mut stats);
        } else if let Some(p) = grazing_sight(s, w, &rays, stop)
            .or_else(|| {
                // grazing_sight iterates in reverse. Lateral candidates
                // were collected from the back of the pool first.
                strips.reverse();
                grazing_sight(s, w, &strips, stop)
            })
        {
            result = route(s,w,purpose,(vec![p], far_surface),failed,&mut compact_probes,&mut stats);
        }
    }
    if purpose.cooling() {
        if result.is_some() && !stats.intermediate {
            *pool = None;
        } else if result.is_none() && stats.reached == 0 && stats.routes > 0
            && let Some(seed) = stats.witness
        {
            Pool::remember(pool, s, seed);
        }
    }
    stats.reads = w.seen.borrow().len();
    stats.denied = w.denied.get();
    stats.missing = w.missing.get();
    log.finish(s, purpose, &stats, result);
    let limited = purpose == Purpose::CastFrame && stats.horizon && stats.horizon_cut
        && !stats.denied && result.is_none() && stats.visible == 0;
    (result.filter(|r| water || r.0 != s.feet()), result.is_none() && !stats.denied && stats.seeds == 0, limited)
}

type SightCheck = fn(&Snapshot, &dyn BlockView, BlockPos) -> bool;

// On level ground a near lip can hide the centre of every source
// while leaving a strip of the last source visible. Trace to the same
// fluid height, staying one ray step inside its far edge. Never raise
// the endpoint above the lava or project a point beyond its block.
fn far_surface(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let center = p.bottom_center().add(Vec3::new(0., 0.88, 0.));
    let eye = s.eye();
    let d = center.sub(eye);
    if d.y >= 0. || d.horizontal_length() == 0. || !source(w,p,false) || !air(w,p.up()) {
        return false;
    }
    let end = center.add(Vec3::new(d.x,0.,d.z).scale(0.4 / d.horizontal_length()));
    end.block() == p && end.distance_sqr(eye) <= 80. * 80.
        && crate::combat::line_of_sight(w, eye, end)
}

fn grazing_sight(s: &Snapshot, w: &Survey<'_>, rays: &[BlockPos], stop: usize) -> Option<BlockPos> {
    // The cast and its normal bank route keep their full reserve. Reuse
    // sampled columns and share lateral sight's secondary read allowance.
    let cap = w.limit.min(LIMIT).saturating_sub(1800).min(stop);
    let allowance = cap.saturating_sub(w.seen.borrow().len());
    if allowance == 0 { return None; }
    let view = Survey::new(w, allowance);
    let f = s.feet();
    for &p in rays.iter().rev() {
        let depth = f.y - p.y;
        if (0..=18).contains(&depth)
            && (2..=depth.max(4)).all(|y| air(&view,p.offset(0,y,0)))
            && far_surface(s,&view,p)
        {
            return Some(p);
        }
        if view.denied.get() { break; }
    }
    None
}

// The three-block horizon grid extends a sample along its radius.
// A tree can mask every point on that line while the neighboring
// surface remains visible. Check either side of a continuous row,
// conservatively retaining the full vertical clearance requirement.
// Never return an occluded probe, a height guess or a stale bearing.
fn lateral_sight(
    s: &Snapshot,
    w: &Survey<'_>,
    rays: &[BlockPos],
    strips: &mut Vec<BlockPos>,
) -> Option<BlockPos> {
    let allowance = w.limit.min(LIMIT).saturating_sub(w.seen.borrow().len() + 1800).min(768);
    if allowance == 0 { return None; }
    let view = Survey::new(w, allowance);
    let f = s.feet();
    let mut tested = HashSet::new();
    // Start at the far side. At shallow viewing angles the near edge
    // of the lava is itself hidden behind the last solid bank block.
    for &seed in rays.iter().rev() {
        let (a,b) = if (seed.x-f.x).abs() >= (seed.z-f.z).abs() {(0,1)} else {(1,0)};
        for dir in [-1,1] {
            for i in 1..=2 {
                let p = seed.offset(a*dir*i,0,b*dir*i);
                if p.dist_sqr(f) > 80*80 || !source(&view,p,false) || !air(&view,p.up()) {break;}
                if !tested.insert(p) || rays.contains(&p) {continue;}
                let depth = f.y-p.y;
                if (0..=18).contains(&depth)
                    && (2..=depth.max(4)).all(|y| air(&view,p.offset(0,y,0)))
                {
                    if visible(s,&view,p) { return Some(p); }
                    // A trunk may mask the sampled row while the bank lip
                    // hides the neighbouring centres. Keep the first twelve
                    // open strips for the same bounded edge-ray pass.
                    if strips.len() < 12 { strips.push(p); }
                }
                if view.denied.get() {return None;}
            }
        }
    }
    None
}

// The nine-deep horizon cannot see even an unobstructed valley floor
// from a taller ridge. Estimate the level in each cardinal fan using
// only already-read six-grid columns. No material or source lookup here:
// independent height votes can change probe depth, never nominate a bank.
fn valley_levels(f: BlockPos, w: &Survey<'_>) -> [Option<i32>; 4] {
    let seen = w.seen.borrow();
    let mut votes = [[0u8; 9]; 4];
    for dx in (-30..=30).step_by(6) {
        for dz in (-30..=30).step_by(6) {
            if !(12 * 12..=RADIUS * RADIUS).contains(&(dx * dx + dz * dz)) {
                continue;
            }
            // These columns were extended only if the ordinary scan
            // ended in air. Never look past an unknown interval or roof.
            for depth in 9..=18 {
                let p = f.offset(dx, -depth, dz);
                let Some(b) = seen.get(&p).and_then(Option::as_ref) else { break; };
                if b.is_air() { continue; }
                if depth > 9 {
                    for (i, (a,b)) in DIR.into_iter().enumerate() {
                        if dx*a + dz*b >= (dx*b - dz*a).abs() {
                            votes[i][(depth-10) as usize] += 1;
                        }
                    }
                }
                break;
            }
        }
    }
    votes.map(|sector| sector.into_iter().enumerate()
        .filter(|&(_, n)| n >= 3)
        .max_by_key(|&(_, n)| n)
        .map(|(i,_)| f.y - 10 - i as i32))
}

// Sweep square rings in every cardinal direction, leaving at least a
// quarter of all reads for route validation. Source observations still
// need a clear eye ray. At grazing angles only the back of a pool is
// visible, so include its far edge among the candidate sight lines.
fn horizon(s: &Snapshot, w: &Survey<'_>, purpose: Purpose, level: Option<i32>, stats: &mut Scan) -> Vec<BlockPos> {
    let water = purpose == Purpose::FillBucket;
    // A three-wide pool between four-block grid lines can supply a whole
    // frame from its long bank. Keep the same read cap for both lava routes.
    let stride = if water { 4 } else { 3 };
    let f = s.feet();
    let mut leads = Vec::new();
    let mut seen = HashSet::new();
    // The lava annulus has 1876 columns (1880 staggered). From a Y71
    // ridge above Y63, eight reads each exhausted the budget at ring 39.
    // Keep full nearby profiles until we must reserve one read per later
    // column. If even that cannot fit, preserve every other ring instead.
    let valleys = if !water && level.is_none() {
        valley_levels(f, w)
    } else {
        [None; 4]
    };
    let mut remaining = 1880usize;
    let sparse = level.is_some() && w.seen.borrow().len() + remaining > LIMIT - 3000;
    for radius in (24..=80).step_by(stride).chain((!water).then_some(80)) {
        // Vary the lateral offset across cooling rings. Aligned probes
        // miss an entire two-wide channel between multiples of three.
        // Keep the same number of samples and the same radial limits.
        let stagger = if purpose.cooling() {
            (radius / 3) % 3
        } else {
            0
        };
        for side in (-radius..radius).step_by(stride) {
            let side = side + stagger;
            for (sector, (a, b)) in DIR.into_iter().enumerate() {
                if w.seen.borrow().len() >= LIMIT - 3000 {
                    stats.horizon_cut = true;
                    return leads;
                }
                let dx = a * radius + b * side;
                let dz = b * radius - a * side;
                if !(32 * 32 + 1..=80 * 80).contains(&(dx * dx + dz * dz)) {
                    continue;
                }
                remaining = remaining.saturating_sub(1);
                let thin = level.filter(|_| w.seen.borrow().len() + remaining + 9 > LIMIT - 3000);
                if thin.is_some() && sparse && radius % 6 != 0 && radius != 80 {
                    continue;
                }
                stats.horizon_columns += 1;
                stats.horizon_range_sq = stats.horizon_range_sq.max(dx * dx + dz * dz);
                if let Some(y) = thin {
                    stats.horizon_thin += 1;
                    let sample = BlockPos::new(f.x + dx, y, f.z + dz);
                    if !source(w, sample, false) {
                        continue;
                    }
                    // A buried source, unloaded interval or overhang
                    // cannot become a lead through a one-height probe.
                }
                // On a steep open slope the old full profiles exhausted
                // the sweep early. Keep the near-level test on *every*
                // column, then probe the voted floor instead of walking
                // through up to eight air cells. Retain interleaved full
                // profiles at intermediate heights while budget permits.
                let top = f.offset(dx, -1, dz);
                let mut depth = 8;
                let thin_valley = radius % 6 == 0
                    || w.seen.borrow().len() + remaining * 2 + 9 > LIMIT - 3000;
                if let Some(y) = valleys[sector]
                    && thin_valley
                    && w.block(top).is_some_and(|b| b.is_air())
                {
                    stats.horizon_thin += 1;
                    let low = BlockPos::new(top.x, y, top.z);
                    if w.seen.borrow().len() + 1 >= LIMIT - 3000 || !source(w,low,false) {
                        continue;
                    }
                    // A guessed height cannot authorize looking through
                    // an intervening roof or a missing column. Re-run the
                    // entire contiguous profile before emitting a lead.
                    depth = (top.y - low.y) as u8;
                    if w.seen.borrow().len() + depth as usize > LIMIT - 3000 {
                        stats.horizon_cut = true;
                        return leads;
                    }
                }
                let Some(p) = surface(w, top, water, depth) else {
                    continue;
                };
                if !source(w, p, water) || !seen.insert(p) {
                    continue;
                }
                leads.push(p);
                let mut edge = p;
                for _ in 0..5 {
                    let next = edge.offset(a, 0, b);
                    if next.dist_sqr(f) > 80 * 80 || !source(w, next, water) || !air(w, next.up()) {
                        break;
                    }
                    edge = next;
                }
                if seen.insert(edge) {
                    leads.push(edge);
                }
                if leads.len() >= 96 {
                    stats.capped = true;
                    return leads;
                }
            }
        }
    }
    leads
}

fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    purpose: Purpose,
    (seeds, sight): (Vec<BlockPos>, SightCheck),
    failed: &VecDeque<(BlockPos, u64, bool)>,
    compact_probes: &mut usize,
    stats: &mut Scan,
) -> Option<(BlockPos, BlockPos)> {
    let water = purpose == Purpose::FillBucket;
    let mut tried = HashSet::new();
    let mut banks: Vec<Bank> = vec![];
    let mut rims = Vec::new();
    let mut regions = 0;
    stats.seeds += seeds.len();
    stats.capped |= seeds.len() > 96;
    for seed in seeds.into_iter().take(96) {
        if tried.contains(&seed) { continue; }
        let in_sight = sight(s, w, seed);
        stats.seed(seed.dist_sqr(s.feet()), in_sight);
        if !in_sight { continue; }
        if regions == 5 {
            stats.capped = true;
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
                || (purpose == Purpose::CastFrame && !(2..=4).all(|y| air(w, p.offset(0, y, 0))))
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
                // A probe in the middle of a lake is still useful. Walk
                // the connected surface to its edge, including across deep
                // sources, but only cool lava with solid backing.
                let bank = q.up();
                let (at, cover) = match purpose {
                    Purpose::FillBucket => {
                        let Some(at) = water_stance(s, w, bank, a, b) else {
                            continue;
                        };
                        (at, Cover::Clear)
                    }
                    Purpose::CoolEdge | Purpose::CastOrCool if solid(w, p.down()) => {
                        let Some(cover) = clean_bank(s, w, bank, (a, b))
                            .or_else(|| cooling_shelf(s, w, bank, (a,b))) else { continue };
                        if cover == Cover::EdgeOnly && *compact_probes == 0 { continue; }
                        (bank.offset(a, 0, b), cover)
                    }
                    Purpose::CoolEdge | Purpose::CastOrCool
                        if Speedcast::backing_material(s, w, p).is_some()
                            && visible(s, w, p)
                            && cooling_shelf(s, w, bank, (a, b)).is_some() =>
                    {
                        // Only the adjacent dry lip offers a top-face
                        // pick on this floor. Recheck on arrival.
                        (bank, Cover::CoolingOnly)
                    }
                    Purpose::CastFrame | Purpose::Departure => {
                        let Some(cover) = clean_bank(s, w, bank, (a, b)) else { continue };
                        if cover == Cover::EdgeOnly && *compact_probes == 0 { continue; }
                        (bank, cover)
                    }
                    _ => continue,
                };
                let cost = s.feet().dist_sqr(at) + 4 * i64::from((s.feet().y - at.y).abs());
                candidates.push((cost, at, (a, b), cover));
            }
        }
        stats.largest = stats.largest.max(size);
        stats.capped |= size >= 96;
        stats.banks += candidates.len();
        if !candidates.is_empty() && (purpose != Purpose::CastFrame || size >= 10) {
            if purpose.cooling() && size >= 10 && seed.y >= 47 && s.feet().y >= 48
                && s.feet().dist_sqr(seed) >= 16 * 16 && stats.witness.is_none()
            {
                // The seed passed the actual eye ray above. Never retain a
                // connected edge, an occluded sample or a projected stance.
                stats.witness = Some(seed);
            }
            regions += 1;
            // Try at least one bank per pool before more expensive alternate
            // routes. A nearby ravine should not consume the whole search.
            candidates.sort_by_key(|v| v.0);
            // The nearest point on a lake need not be the centre of
            // a four-cell edge. Keep up to two distinct orientations
            // before the conventional position sampler drops them.
            // Six working cells plus nine donors suffice when the second
            // center can be salvaged. edge::hint proves the actual rays.
            if *compact_probes > 0 && size >= 15 {
                let mut faces = HashSet::new();
                for &(cost, stance, (a, b), cover) in &candidates {
                    if cover == Cover::CoolingOnly { continue; }
                    if faces.len() == 2 { break; }
                    // Cooling candidates already stand on the rear row.
                    let at = if purpose.cooling() { stance.offset(-a, 0, -b) } else { stance };
                    let back = at.offset(a, 0, b);
                    if faces.contains(&(a,b))
                        || failed.iter().any(|(p, _, kind)| !*kind && p.dist_sqr(back) <= 100)
                        || ![-1, 1, 2].into_iter().all(|i| source(w, at.offset(-a-b*i, -1, -b+a*i), false))
                        || !solid(w, at.offset(-a, -2, -b))
                    { continue; }
                    faces.insert((a,b));
                    // Rank the first viable orientation of every connected
                    // lake before any second face. Two cheap faces of one
                    // blocked pool must not spend both compact previews.
                    rims.push(((faces.len(), cost), at, back));
                }
            }
            // Do not leak an edge-only stance into the ordinary mould
            // fallback when the controller rejects a trim or runs out of probes.
            candidates.retain(|v| v.3 == Cover::Clear || purpose.cooling() && v.3 == Cover::CoolingOnly);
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
            for (rank, (cost, p, d, _)) in candidates.into_iter().take(6).enumerate() {
                banks.push((cost + rank as i64 * 2048, p, d));
            }
        }
    }
    // Preview from the rear dry row, never the lava lip. The compact
    // controller validates both centre floors, a continuous supply shore,
    // enough scoopable sources and the exact working volume. Only a route
    // to that same rim counts. Recheck the actual cast after arrival.
    rims.sort_by_key(|r| r.0);
    let mut grade_candidate = None;
    for (_, at, back) in rims {
        if *compact_probes == 0 { stats.capped = true; break; }
        *compact_probes -= 1;
        stats.compact += 1;
        let mut arrival = s.clone();
        arrival.pos = back.bottom_center();
        let preview = edge::hint(&arrival, w);
        if preview.is_none() && grade_candidate.is_none() && purpose != Purpose::Departure {
            grade_candidate = Some((at,back));
        }
        if preview.is_some_and(|h| h.get("observedAt") == Some(&Json::from(at.arr())))
        {
            if purpose == Purpose::Departure { return Some((back, back)); }
            stats.compact_valid += 1;
            stats.routes += 1;
            if let Some(leg) = checked_leg(s, w, back, Shore::Rear) {
                stats.reached += 1;
                return Some((back, leg));
            }
        }
    }
    if purpose == Purpose::Departure { return None; }
    // Keep all clean previews first. One rejected rim can qualify for
    // preparation, but this survey may only dispatch a dry walk to its rear.
    if let Some((at, back)) = grade_candidate {
        let mut arrival = s.clone();
        arrival.pos = back.bottom_center();
        if let Some(g) = super::grade::Grade::find(&arrival, w)
            && g.hint().get("observedAt") == Some(&Json::from(at.arr()))
        {
            stats.routes += 1;
            if let Some(leg) = checked_leg(s,w,back,Shore::Rear) {
                stats.reached += 1;
                return Some((back,leg));
            }
        }
    }
    banks.sort_by_key(|v| v.0);
    if water {
        // Several connected sources can nominate the same landing. Spend
        // the six route previews on distinct stances. Unlike lava casting,
        // the last step may be on a narrow beach with an obstructed ray.
        let mut distinct = HashSet::new();
        banks.retain(|b| distinct.insert(b.1));
        if banks.first().is_some_and(|v| v.1 == s.feet()) {
            stats.previews += 1;
            if crate::portal::casting_hint(s, w).is_some_and(|hint|
                hint.s("operation") == Some("fill_bucket")
                    && hint.get("stand") == Some(&Json::from(s.feet().arr())))
            {
                return Some((s.feet(), s.feet()));
            }
            banks.remove(0);
        }
    } else if banks.first().is_some_and(|v| v.1 == s.feet()) {
        return Some((s.feet(), s.feet()));
    }
    let before = banks.len();
    banks.retain(|bank| {
        !failed
            .iter()
            .any(|(p, _, kind)| water == *kind && p.dist_sqr(bank.1) <= 100)
    });
    stats.suppressed += before - banks.len();
    stats.capped |= banks.len() > 6;
    banks.into_iter().take(6).find_map(|bank| {
        stats.routes += 1;
        let leg = checked_leg(s, w, bank.1, if water { Shore::Water } else { Shore::Lava })?;
        stats.reached += 1;
        stats.previews += 1;
        let mut arrival = s.clone();
        arrival.pos = bank.1.bottom_center();
        if purpose == Purpose::CastFrame {
            site_from_banks(&arrival, w, vec![bank], false).map(|site| (site.bank, leg))
        } else {
            crate::portal::casting_hint(&arrival, w)
                .filter(|hint| hint.get("stand") == Some(&Json::from(bank.1.arr())))
                .map(|_| (bank.1, leg))
        }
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
    fn lava_outcomes_share_the_scan_and_keep_water_separate() {
        let mut sim = prep();
        let mut policy = Speedcast::default();
        assert!(policy.lava_report().is_null());
        let s = sim.snapshot();
        let counted = Survey::new(&sim.world, LIMIT+1);
        assert!(policy.approach_bank(&s, &counted).is_none());
        let blank = policy.lava_report();
        assert_eq!(policy.empty_lake_sample(&s), Some(true));
        assert_eq!(blank.s("outcome"), Some("no_sampled_source"));
        assert_eq!(blank.i("reads"), Some(counted.seen.borrow().len() as i64));
        assert_eq!(blank.b("horizon"), Some(true));
        assert!(policy.approach_bank(&s, &counted).is_none());
        assert_eq!(policy.lava_report().s("outcome"), Some("throttled"));
        assert_eq!(policy.empty_lake_sample(&s), None);
        sim.tick += 150;
        pond(&mut sim.world, (1, 0), 60, "lava");
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).is_some());
        let trace = policy.lava_report();
        assert_eq!(policy.empty_lake_sample(&sim.snapshot()), Some(false));
        assert_eq!(policy.empty_lake_sample(&s), None);
        assert_eq!(trace.s("outcome"), Some("approach"));
        assert_eq!(trace.i("sequence"), Some(3));
        assert_eq!(trace.i("largestOpenPool"), Some(25));
        assert!(trace.f("nearestVisible").unwrap() >= 60.);
        assert_eq!(trace.get("totals").unwrap().i("no_sampled_source"), Some(1));
        sim.give(1, "bucket", 1);
        policy.survey_mining_bank(&sim.snapshot(), &sim.world, false);
        assert_eq!(policy.lava_report(), trace);
        assert_eq!(policy.water_report().s("outcome"), Some("no_sampled_source"));
    }

    #[test]
    fn bucket_surveys_distinguish_dry_terrain_hidden_sources_and_reachable_water() {
        let mut sim = prep();
        sim.give(1, "bucket", 1);
        let mut policy = Speedcast::default();
        let w = Survey::new(&sim.world, LIMIT + 1);
        let s = sim.snapshot();
        assert!(policy.approach_bank(&s, &w).is_none());
        let blank = policy.water_report();
        assert_eq!(blank.s("mode"), Some("fill"));
        assert_eq!(blank.s("outcome"), Some("no_sampled_source"));
        assert_eq!(blank.i("reads"), Some(w.seen.borrow().len() as i64));
        let reads = w.seen.borrow().len();
        assert!(policy.approach_bank(&s, &w).is_none());
        assert_eq!(policy.water_report().s("outcome"), Some("throttled"));
        assert_eq!(w.seen.borrow().len(), reads);
        sim.tick += 100;
        pond(&mut sim.world, (1, 0), 20, "water");
        for z in -5..=5 {
            for y in 64..=67 { sim.world.set(BlockPos::new(10, y, z), "stone"); }
        }
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).is_none());
        let hidden = policy.water_report();
        assert!(hidden.i("seeds").unwrap() > 0);
        assert_eq!(hidden.s("outcome"), Some("no_visible_source"));
        sim.tick += 100;
        for z in -5..=5 {
            for y in 64..=67 { sim.world.set(BlockPos::new(10, y, z), "air"); }
        }
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).is_some());
        let clear = policy.water_report();
        assert_eq!(clear.s("outcome"), Some("approach"));
        assert!(clear.i("dryRoutes").unwrap() > 0);
        assert_eq!(clear.get("totals").unwrap().i("no_visible_source"), Some(1));
        assert!(policy.lava_report().is_null());
    }

    #[test]
    fn opaque_shafts_skip_blind_horizon_work_but_reprobe_every_opening() {
        let mut sim = prep();
        sim.pos.y = 12.;
        let s = sim.snapshot();
        let f = s.feet();
        sim.world.set(f, "air");
        sim.world.set(f.up(), "air");
        for i in 2..=52 {
            sim.world.set(f.offset(0, i, 0), "air");
        }
        let mut policy = Speedcast::default();
        let counted = Survey::new(&sim.world, LIMIT);
        assert!(policy.survey_mining_bank(&s, &counted, false).is_none());
        assert_eq!(counted.seen.borrow().len(), 27);
        let trace = policy.lava_report();
        assert_eq!(trace.i("reads"), Some(27));
        assert_eq!(trace.b("horizon"), Some(false));
        for dx in -1..=1 {
            for dz in -1..=1 {
                for dy in -1..=1 {
                    if dx == 0 && dz == 0 && dy >= 0 { continue; }
                    let p = f.offset(dx, dy, dz);
                    for id in ["air", "glass", "oak_leaves", "lava"] {
                        sim.world.set(p, id);
                        assert!(!sealed_shaft(&s, &sim.world), "{p:?} {id}");
                    }
                    sim.world.set(p, "stone");
                }
            }
        }
        sim.world.limit = 0;
        assert!(!sealed_shaft(&s, &sim.world));
        sim.world.limit = 100;
        // The same handoff after a gallery opens must really rerun the
        // full survey and find a reachable, visible cooling bank.
        sim.world.blocks.clear();
        sim.world.ground = f.y;
        for x in 8..13 {
            for z in -2..=2 {
                sim.world.set(f.offset(x,-1,z),"lava");
            }
        }
        assert!(policy.survey_mining_bank(&s, &sim.world, false).is_some());
        assert!(policy.lava_report().i("visibleSeeds").unwrap() > 0);
    }

    #[test]
    fn horizon_cut_and_denied_read_are_different_limits() {
        let sim = prep();
        let limited = Survey::new(&sim.world, 1);
        let p = sim.snapshot().feet();
        assert!(limited.block(p).is_some());
        assert!(limited.block(p).is_some() && !limited.denied.get());
        assert!(limited.block(p.up()).is_none() && limited.denied.get());
        let mut high = sim.snapshot();
        high.pos.y = 90.;
        let mut policy = Speedcast::default();
        assert!(policy.survey_mining_bank(&high, &sim.world, false).is_none());
        let trace = policy.lava_report();
        assert_eq!(trace.b("horizonBudgetStop"),Some(true));
        assert_eq!(trace.b("readDenied"),Some(false));
        assert!(trace.i("reads").unwrap() < LIMIT as i64);
    }

    #[test]
    fn visible_source_across_a_two_high_walled_gallery_has_a_dry_cooling_stance() {
        for (x, z) in DIR {
            let mut sim = prep();
            sim.pos.y = -54.;
            sim.give(4, "diamond_pickaxe", 1);
            let f = sim.snapshot().feet();
            for n in -2..=15 {
                let at = f.offset(n * x, 0, n * z);
                sim.world.set(at, "air");
                sim.world.set(at.up(), "air");
                if n >= 12 {
                    sim.world.set(at.down(), "lava");
                }
            }
            let s = sim.snapshot();
            let stand = f.offset(10 * x, 0, 10 * z);
            for compact in [false, true] {
                assert_eq!(
                    Speedcast::mining_bank_for(&s, &sim.world, compact),
                    Some(stand)
                );
            }
            assert!(Speedcast::default().approach_bank(&s, &sim.world).is_none());
            for (p, id) in [
                (stand.up(), "deepslate"),
                (stand.down(), "water"),
                (stand.offset(z, -1, -x), "lava"),
                (f.offset(4 * x, 1, 4 * z), "stone"),
                (f.offset(12 * x, -2, 12 * z), "lava"),
            ] {
                let mut w = sim.world.clone();
                w.set(p, id);
                assert_eq!(Speedcast::mining_bank(&s, &w), None, "{p:?}: {id}");
            }
        }
    }

    #[test]
    fn mining_bank_uses_a_shallow_edge_without_a_spare_bucket() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "water_bucket", 1);
        let p = BlockPos::new(16, 63, 0);
        sim.world.set(p, "lava");
        for dx in [-2, -1] {
            sim.world.set(p.offset(dx, 0, 0), "lava");
            sim.world.set(p.offset(dx, -1, 0), "lava");
        }
        let stance = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
        assert!(stance.dist_sqr(p) <= 5);
        sim.world.set(p.down(), "lava");
        assert_eq!(Speedcast::mining_bank(&sim.snapshot(), &sim.world), None);
        sim.world.set(p, "water");
        sim.give(0, "bucket", 1);
        assert!(Speedcast::mining_bank(&sim.snapshot(), &sim.world).is_some());
    }

    #[test]
    fn mining_survey_follows_interior_probes_to_an_unsampled_shore() {
        for fluid in ["water", "lava"] {
            let mut sim = prep();
            if fluid == "water" {
                sim.give(1, "bucket", 1);
            }
            // Only the middle cell lands on the two-block sampling grid.
            for x in 15..=17 {
                for z in -1..=1 {
                    sim.world.set(BlockPos::new(x, 63, z), fluid);
                }
            }
            sim.world.set(BlockPos::new(16, 62, 0), fluid);
            let at = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(
                at,
                BlockPos::new(if fluid == "water" { 14 } else { 13 }, 64, 0)
            );
            sim.pos = at.bottom_center();
            let hint = crate::portal::casting_hint(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(
                hint.s("operation"),
                Some(if fluid == "water" {
                    "fill_bucket"
                } else {
                    "cool_pool"
                })
            );
        }
    }

    #[test]
    fn water_search_prefers_accessible_valleys_but_never_steps_off_a_cliff() {
        for sign in [-1, 1] {
            for cliff in [false, true] {
                let mut sim = prep();
                sim.give(1, "bucket", 1);
                sim.pos.y = 102.;
                sim.world.ground = 102;
                // The only downhill leg heads across the contour. A straight
                // six-block drop has the same endpoint and no dry approach.
                for x in -24..=24 {
                    for z in 1..=24 {
                        let drop = if cliff { 6 } else { (z / 2).min(6) };
                        for y in 102 - drop..102 {
                            sim.world.set(BlockPos::new(x, y, sign * z), "air");
                        }
                    }
                }
                let p = Speedcast::default()
                    .mining_frontier(&sim.snapshot(), &sim.world, 0, 16., None)
                    .unwrap();
                if cliff {
                    assert_eq!(p.y, 102, "{p:?}");
                } else {
                    assert!(p.y <= 98 && p.z * sign > 0, "{p:?}");
                }
            }
        }
    }

    #[test]
    fn water_search_stops_rewarding_depth_at_waterline_and_respects_old_tracks() {
        let high = BlockPos::new(0, 110, 0);
        let low = BlockPos::new(0, 67, 0);
        let surveys = VecDeque::new();
        let descend = high.offset(16, -7, 0);
        let level = high.offset(-16, 0, 0);
        assert!(water_coverage(high, descend, &surveys) < water_coverage(high, level, &surveys));
        let old = VecDeque::from([descend.offset(4, 0, 0)]);
        assert!(water_coverage(high, descend, &old) > water_coverage(high, level, &old));
        assert_eq!(
            water_coverage(low, low.offset(16, -7, 0), &surveys),
            water_coverage(low, low.offset(16, 0, 0), &surveys)
        );
    }

    const VALLEY: [(i32, i32); 12] = [
        (-64, -64), (-32, -64), (0, -64), (32, -64),
        (64, -64), (64, -32), (64, 0), (64, 32),
        (16, 32), (-16, 32), (-64, 32), (-64, 0),
    ];

    #[test]
    fn repeated_valley_tracks_prefer_the_open_boundary_before_it_is_in_reach() {
        for sign in [-1, 1] {
            let mut sim = prep();
            let mut policy = Speedcast::default();
            // Broad loop, then a detour to its interior. The old track
            // straight ahead is outside the local radius. The near edge
            // already has some overlap, but opens onto fresh terrain.
            for (x, z) in VALLEY {
                sim.pos = BlockPos::new(x, 64, z * sign).bottom_center();
                sim.tick += 100;
                let _ = policy.mining_frontier(&sim.snapshot(), &sim.world, 0, 16., None);
            }
            sim.tick += 100;
            sim.pos = BlockPos::new(0, 64, 0).bottom_center();
            let dest = policy
                .mining_frontier(&sim.snapshot(), &sim.world, 0, 16., None)
                .unwrap();
            assert!(
                dest.z * sign >= 14,
                "stayed inside the swept valley: {dest:?}"
            );
        }
    }

    #[test]
    fn lava_boundary_uses_real_surface_observations_and_allows_retreat() {
        // Turn back into a previously crossed valley after a supply trip.
        let origin = BlockPos::new(0, 64, 0);
        let toward = origin.offset(0, 0, 16);
        let along = origin.offset(16, 0, 0);
        let mut trail = VecDeque::from(VALLEY.map(|(x, z)| origin.offset(x, 0, z)));
        assert!(overlap(origin, toward, &trail) > overlap(origin, along, &trail));
        assert!(lava_coverage(origin, toward, &trail) < lava_coverage(origin, along, &trail));
        assert!(lava_coverage(origin, origin.offset(0, 0, -16), &trail).is_finite());
        for q in trail.iter_mut().take(4) {
            q.y = 20;
        }
        assert_eq!(
            lava_coverage(origin, along, &trail),
            overlap(origin, along, &trail)
        );
    }

    #[test]
    fn limited_cast_prefers_known_lower_ground_without_penalizing_fresh_plateaus() {
        let high = BlockPos::new(0, 82, 0);
        for (x, z) in DIR {
            let down = high.offset(16*x, -3, 16*z);
            let level = high.offset(16*x, 0, 16*z);
            let up = high.offset(16*x, 3, 16*z);
            let mut trail = VecDeque::from([high, high.offset(0, -40, 0), high.offset(90, -8, 0)]);
            assert_eq!(ridge_cost(high, up, &trail), 0.);
            trail.push_back(high.offset(-32*x, -3, -32*z));
            assert_eq!(ridge_cost(high, down, &trail), 0.);
            assert!(ridge_cost(high, level, &trail) < ridge_cost(high, up, &trail));
            assert!(ridge_cost(high, down.down(), &trail) > 0.);
            assert!(ridge_cost(high, up.up(), &trail) <= 48.);
        }
    }

    #[test]
    fn limited_cast_applies_only_at_a_truncated_survey_origin() {
        let sim = prep();
        let mut policy = Speedcast::default();
        let mut s = sim.snapshot();
        assert!(policy.approach_bank(&s, &sim.world).is_none());
        assert!(policy.survey.limited_cast.is_none());
        s.pos.y = 90.;
        assert!(policy.approach_bank(&s, &sim.world).is_none());
        assert_eq!(policy.survey.limited_cast, Some((s.tick, s.feet())));
        assert!(policy.approach_bank(&s, &sim.world).is_none());
        assert!(policy.survey.limited_cast.is_none(), "throttled sample retained an old ranking");
    }

    #[test]
    fn old_lava_tracks_are_thinned_bounded_and_never_renewed_by_circling() {
        let mut history = Lanes::default();
        for i in 0..300 {
            let p = BlockPos::new(i*16,64,0);
            history.record(i as u64, p);
            history.record(i as u64, p.offset(5,0,3));
            history.record(i as u64, p.offset(0,-34,0));
        }
        assert_eq!(history.points.len(),256);
        let old = BlockPos::new(44*16,64,0);
        assert_eq!(history.points.front().unwrap().1,old);
        history.record(3000,old);
        assert!(history.nearby(3001,old).contains(&old));
        assert!(history.nearby(3001,old.offset(0,17,0)).is_empty());
        let latest = BlockPos::new(299*16,64,0);
        assert!(history.nearby(2600, latest).is_empty());
        assert!(!history.nearby(2698, latest).contains(&latest));
        assert!(history.nearby(2699, latest).contains(&latest));
        assert!(history.nearby(1,old).is_empty() && history.points.is_empty());
    }

    #[test]
    fn lookout_stops_at_occlusion_and_never_uses_hidden_source_identity() {
        for (x,z) in DIR {
            let mut sim = prep();
            let origin = sim.snapshot().feet();
            let end = origin.offset(16*x,0,16*z);
            let open = Survey::new(&sim.world, 13);
            assert_eq!(outlook(&open,origin,end),0.);
            assert_eq!(open.seen.borrow().len(),12);
            for side in -1..=1 {
                sim.world.set(end.offset(x+side*z,1,z-side*x),"stone");
            }
            for id in ["air","lava","water","stone"] {
                sim.world.set(end.offset(2*x,1,2*z),id);
                let blocked = Survey::new(&sim.world, 4);
                assert_eq!(outlook(&blocked,origin,end),48.);
                assert_eq!(blocked.seen.borrow().len(),3);
            }
            let unknown = Survey::new(&sim.world,0);
            assert_eq!(outlook(&unknown,origin,end),48.);
            assert_eq!(outlook(&unknown,origin,origin.offset(9*x,0,9*z)),0.);
        }
    }

    #[test]
    fn surface_lava_scout_picks_an_open_lane_over_a_blind_wall() {
        let mut sim = prep();
        let s = sim.snapshot();
        // The initial direction is +X. A wall beyond the endpoint does
        // not interfere with the dry approach, but blocks onward sight.
        for z in -24..=24 {
            for y in 64..=68 {
                sim.world.set(BlockPos::new(17,y,z),"stone");
            }
        }
        let mut policy = Speedcast::default();
        let counted = Survey::new(&sim.world,LIMIT+1);
        let p = policy.mining_frontier(&s,&counted,0,16.,None).unwrap();
        assert_eq!(outlook(&sim.world,s.feet(),p),0.,"{p:?}");
        assert!(p.x < 16 && p.dist_sqr(s.feet()) > 12*12,"{p:?}");
        assert!(!counted.denied.get() && counted.seen.borrow().len()<=LIMIT);
    }

    #[test]
    fn stale_short_loop_after_a_mine_trip_steers_to_fresh_ground() {
        for (dx,dz) in DIR {
            let mut sim = prep();
            let mut policy = Speedcast::default();
            let origin = sim.snapshot().feet();
            let old = origin.offset(dx*22,0,dz*22);
            let lanes = &mut policy.survey.old_lanes;
            // The last departure is close to this stance. Food
            // detours and mining have not added 24 new distant stations.
            for i in (0..64).rev() {
                lanes.record((63-i) as u64 * 60,old.offset(dx*i*16,0,dz*i*16));
            }
            let last = 63*60;
            assert!(lanes.nearby(last+1,origin).is_empty());
            for i in 1..=30 {
                lanes.record(last+100*i,old.offset(dz*3,0,dx*3));
            }
            assert_eq!(lanes.points.len(),64);
            sim.tick = last+3001;
            assert!(lanes.nearby(sim.tick,origin).contains(&old));
            let target = policy.mining_frontier(&sim.snapshot(),&sim.world,0,16.,None).unwrap();
            assert!(target.dist_sqr(old)>33*33,"{target:?} headed back to {old:?}");
        }
    }

    #[test]
    fn conventional_survey_leaves_a_long_loop_without_overriding_a_real_bank() {
        for (dx,dz) in DIR {
            let mut sim = prep();
            let mut policy = Speedcast::default();
            let origin = sim.snapshot().feet();
            // The start of an old sweep is now 27 blocks away. Its next
            // 130 stations pushed it far outside the short survey buffer.
            let start = origin.offset(dx*27,0,dz*27);
            for i in 0..=130 {
                policy.survey.old_lanes.record(i as u64*60,start.offset(dx*i*16,0,dz*i*16));
            }
            sim.tick = 10_000;
            let s = sim.snapshot();
            let target = policy.mining_frontier(&s,&sim.world,0,16.,None).unwrap();
            assert!(target.dist_sqr(start) > 38*38, "{target:?}");
            assert!(policy.mining_frontier(&s,&sim.world,0,16.,Some(origin.up())).is_none());
            pond(&mut sim.world,(dx,dz),22,"lava");
            assert_eq!(policy.approach_bank(&s,&sim.world),Some(origin.offset(dx*21,0,dz*21)));
        }
    }

    #[test]
    fn preferred_fresh_region_never_authorizes_a_cliff_crossing() {
        let mut sim = prep();
        let mut policy = Speedcast::default();
        for i in 0..100 {
            policy.survey.old_lanes.record(i as u64,BlockPos::new(24+16*i,64,0));
        }
        sim.tick = 6000;
        // The most attractive direction is west. Every approach across
        // that trench requires a forbidden drop, bridge or long detour.
        for z in -40..=40 {
            for y in 55..64 {
                for x in -8..=-2 {
                    sim.world.set(BlockPos::new(x,y,z),"air");
                }
            }
        }
        let target = policy.mining_frontier(&sim.snapshot(),&sim.world,0,16.,None).unwrap();
        assert!(target.x > -2, "{target:?}");
    }

    #[test]
    fn lava_survey_spreads_out_after_returning_alongside_an_old_track() {
        for sign in [-1, 1] {
            let mut sim = prep();
            let mut policy = Speedcast::default();
            for x in [0, 16, 32, 48] {
                sim.pos = BlockPos::new(x, 64, 0).bottom_center();
                sim.tick += 100;
                let p = policy
                    .mining_frontier(&sim.snapshot(), &sim.world, 0, 16., None)
                    .unwrap();
                assert!(p.x > x, "{p:?}");
            }
            // A supply detour returned us just outside forage's 24-block
            // overlap penalty. The whole parallel lane was already in view.
            sim.pos = BlockPos::new(0, 64, sign * 24).bottom_center();
            sim.tick += 300;
            let p = policy
                .mining_frontier(&sim.snapshot(), &sim.world, 0, 16., None)
                .unwrap();
            assert!(
                [0, 16, 32, 48]
                    .into_iter()
                    .all(|x| p.dist_sqr(BlockPos::new(x, 64, 0)) >= 32 * 32),
                "{p:?}"
            );
            assert_eq!(
                policy.mining_frontier(&sim.snapshot(), &sim.world, 0, 16., Some(p.up())),
                None
            );
        }
    }

    #[test]
    fn narrow_distant_lake_leads_to_a_verified_long_bank_cast() {
        let mut sim = prep();
        for x in 48..=56 {
            for z in 1..=3 {
                sim.world.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let mut policy = Speedcast::default();
        let leg = policy.approach_bank(&sim.snapshot(), &sim.world).unwrap();
        assert!(leg.x >= 30 && leg.x <= 32);
        sim.pos = leg.bottom_center();
        sim.tick += 150;
        let bank = policy.approach_bank(&sim.snapshot(), &sim.world).unwrap();
        sim.pos = bank.bottom_center();
        assert_eq!(
            hint(&sim.snapshot(), &sim.world).unwrap().s("kind"),
            Some("speedcast")
        );
    }

    #[test]
    fn narrow_distant_cooling_pool_between_four_block_grid_lines() {
        let mut sim = prep();
        sim.give(0, "diamond_pickaxe", 1);
        for x in 48..=56 {
            for z in 1..=3 {
                sim.world.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let leg = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
        assert!(leg.x >= 30 && leg.x <= 32);
        sim.pos = leg.bottom_center();
        let at = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
        sim.pos = at.bottom_center();
        let hint = crate::portal::casting_hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(hint.s("operation"), Some("cool_pool"));
    }

    #[test]
    fn conventional_search_finds_off_grid_cooling_channels_on_all_sides() {
        for (dx, dz) in DIR {
            for (start, width) in [(15, 1), (46, 2)] {
                let mut sim = prep();
                sim.give(0, "diamond_pickaxe", 1);
                // No empty bucket or igniter is needed to cool the edge.
                sim.inventory[3] = None;
                for r in start..start + 10 {
                    for side in 1..=width {
                        sim.world.set(
                            BlockPos::new(dx * r + dz * side, 63, dz * r - dx * side),
                            "lava",
                        );
                    }
                }
                let first = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
                sim.pos = first.bottom_center();
                if start > 32 {
                    let next = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
                    sim.pos = next.bottom_center();
                }
                let hint = crate::portal::casting_hint(&sim.snapshot(), &sim.world).unwrap();
                assert_eq!(hint.s("operation"), Some("cool_pool"));
                assert_eq!(hint.get("stand"), Some(&Json::from(sim.pos.block().arr())));
                sim.pos = Vec3::new(0.5, 64., 0.5);
                for side in -4..=4 {
                    for y in 64..=67 {
                        sim.world.set(
                            BlockPos::new(8 * dx + dz * side, y, 8 * dz - dx * side),
                            "stone",
                        );
                    }
                }
                assert!(Speedcast::mining_bank(&sim.snapshot(), &sim.world).is_none());
            }
        }
    }

    #[test]
    fn conventional_route_rechecks_distant_water_and_shallow_lava() {
        for fluid in ["water", "lava"] {
            let mut sim = prep();
            sim.give(
                0,
                if fluid == "water" {
                    "bucket"
                } else {
                    "water_bucket"
                },
                1,
            );
            sim.give(1, "diamond_pickaxe", 1);
            pond(&mut sim.world, (1, 0), 52, fluid);
            let first = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(first, BlockPos::new(32, 64, 0));
            sim.pos = first.bottom_center();
            assert!(Speedcast::mining_bank(&sim.snapshot(), &sim.world).is_some());
            sim.world.blocks.clear();
            assert!(Speedcast::mining_bank(&sim.snapshot(), &sim.world).is_none());
        }
    }

    #[test]
    fn fill_bucket_from_stable_ground_behind_a_beach() {
        let mut sim = prep();
        sim.give(1, "bucket", 1);
        pond(&mut sim.world, (1, 0), 16, "water");
        for z in -5..=5 {
            sim.world.set(BlockPos::new(15, 63, z), "sand");
        }
        let at = Speedcast::mining_bank(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(at, BlockPos::new(14, 64, 0));
        sim.pos = at.bottom_center();
        let hint = crate::portal::casting_hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(hint.get("stand"), Some(&Json::from(at.arr())));
    }

    #[test]
    fn broad_supported_beach_allows_water_approach_but_never_a_lava_site() {
        for d in DIR {
            let mut sim = prep();
            sim.give(1, "bucket", 1);
            // A wide three-layer beach with no nearby rock pickup stance.
            for x in -22..=22 {
                for z in -22..=22 {
                    for y in 61..=63 {
                        sim.world.set(BlockPos::new(x, y, z), "sand");
                    }
                }
            }
            pond(&mut sim.world, d, 16, "water");
            let s = sim.snapshot();
            let bank = approach_bank(&s, &sim.world).expect("supported sandy shore");
            assert_eq!(bank, BlockPos::new(15 * d.0, 64, 15 * d.1));
            assert!(checked_leg(&s, &sim.world, bank, Shore::Lava).is_none());
            assert!(checked_leg(&s, &sim.world, bank, Shore::Rear).is_none());
            sim.pos = bank.bottom_center();
            let hint = crate::portal::casting_hint(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(hint.get("stand"), Some(&Json::from(bank.arr())));
            for base in ["air", "water", "gravel", "oak_leaves"] {
                sim.world.set(bank.offset(0, -4, 0), base);
                assert!(!Speedcast::supported_beach(&sim.world, bank));
                assert!(checked_leg(&s, &sim.world, bank, Shore::Water).is_none());
            }
        }
    }

    #[test]
    fn lava_below_a_walkable_ridge_requires_open_sight_and_a_dry_descent() {
        for rise in [7, 8, 12] {
            let mut sim = prep();
            sim.pos.y += f64::from(rise);
            for x in 0..rise {
                for y in 64..64 + rise - x {
                    for z in -2..=2 {
                        sim.world.set(BlockPos::new(x, y, z), "stone");
                    }
                }
            }
            pond(&mut sim.world, (1, 0), 16, "lava");
            // The ramp can obstruct a frame on the nearest bank. A side
            // bank is valid if we can reach it and actually start casting.
            let mut arrival = sim.snapshot();
            let bank = approach_bank(&arrival, &sim.world).expect("visible castable bank");
            assert_eq!(dry_route(&arrival, &sim.world, bank), Some(bank));
            assert_eq!(bank.y, 64);
            assert!(DIR.iter().any(|&(x, z)| source(&sim.world, bank.offset(x, -1, z), false)));
            arrival.pos = bank.bottom_center();
            assert_eq!(hint(&arrival, &sim.world).unwrap().s("kind"), Some("speedcast"));
            // A wall across the sightline still hides the entire pool.
            for z in -4..=4 {
                for y in 64..=74 {
                    sim.world.set(BlockPos::new(10, y, z), "stone");
                }
            }
            assert!(approach_bank(&sim.snapshot(), &sim.world).is_none());
            // Removing the ramp leaves a visible but inaccessible cliff.
            sim.world.blocks.clear();
            sim.world.set(BlockPos::new(0, 63 + rise, 0), "stone");
            pond(&mut sim.world, (1, 0), 16, "lava");
            assert!(approach_bank(&sim.snapshot(), &sim.world).is_none());
        }
    }

    #[test]
    fn ore_scout_glance_only_expands_after_visible_lava() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let mut sim = compact_pool((0,1), 10);
        sim.give(5, "shield", 1);
        sim.give(6, "bread", 3);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut w = Count(sim.world, Cell::new(0));
        for y in 64..=66 { w.0.set(BlockPos::new(0,y,3), "stone"); }
        assert!(Speedcast::departure_rim(&s,&w).is_none());
        assert!((1..=GLANCE_READS).contains(&w.1.get()));
        for y in 64..=66 { w.0.set(BlockPos::new(0,y,3), "air"); }
        w.1.set(0);
        assert!(Speedcast::departure_rim(&s,&w).is_some());
        assert!(w.1.get() <= 2048);
    }

    #[test]
    fn funded_walk_brakes_once_for_a_visible_reachable_compact_cast() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let mut sim = compact_pool((0, 1), 10);
        sim.give(5, "shield", 1);
        sim.give(6, "bread", 3);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut world = Count(sim.world, Cell::new(0));
        let mut policy = Speedcast::default();
        for y in 64..=66 {
            world.0.set(BlockPos::new(0, y, 3), "stone");
        }
        assert!(policy.moving_rim(&s, &world).is_none());
        assert!((1..=GLANCE_READS).contains(&world.1.get()));
        for y in 64..=66 {
            world.0.set(BlockPos::new(0, y, 3), "air");
        }
        world.1.set(0);
        s.tick += 40;
        assert!(policy.moving_rim(&s, &world).is_none());
        assert_eq!(world.1.get(), 0, "no repeated scan from a stationary cell");
        let mut policy = Speedcast::default();
        let bank = policy.moving_rim(&s, &world).expect("verified cast");
        assert!(world.1.get() <= 4096);
        assert_eq!(bank, BlockPos::new(0, 64, 8));
        s.tick += 40;
        s.pos = Vec3::new(0.5, 64., 6.5);
        assert!(
            policy.moving_rim(&s, &world).is_none(),
            "do not interrupt twice for the same bank"
        );
        world.1.set(0);
        s.inventory[1] = None;
        assert!(Speedcast::default().moving_rim(&s, &world).is_none());
        assert_eq!(world.1.get(), 0);
    }

    #[test]
    fn passive_bank_glances_are_sparse_bounded_and_ignore_hidden_lava() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        for side in DIR {
            let mut sim = prep();
            pond(&mut sim.world, side, 10, "lava");
            let mut s = sim.snapshot();
            s.integrated = true;
            let mut world = Count(sim.world, Cell::new(0));
            let mut policy = Speedcast::default();
            policy.remember_bank(&s, &world);
            assert_eq!(policy.survey.sightings.len(), 1, "{side:?}");
            assert!(world.1.get() <= GLANCE_READS);
            world.1.set(0);
            s.tick += 80;
            policy.remember_bank(&s, &world);
            assert_eq!(world.1.get(), 0);
            for i in -4..=4 {
                for y in 64..68 {
                    world.0.set(
                        BlockPos::new(side.0 * 5 + side.1 * i, y, side.1 * 5 - side.0 * i),
                        "stone",
                    );
                }
            }
            assert!(!policy.survey.sightings[0].current(&s, &world));
            let mut hidden = Speedcast::default();
            hidden.remember_bank(&s, &world);
            assert!(hidden.survey.sightings.is_empty());
        }
    }

    #[test]
    fn visible_bank_between_ridge_probes_is_rechecked_after_a_food_trip() {
        let mut sim = prep();
        sim.give(5, "cooked_beef", 1);
        // The ordinary valley infill now finds this offset lake. Like the
        // food-trip lab, give the lake an overhang above the working area:
        // it blocks downward probes but leaves a clear view from the side.
        pond(&mut sim.world, (1, 0), 13, "lava");
        for x in 13..=17 {
            for z in -2..=2 {
                sim.world.set(BlockPos::new(x, 70, z), "stone");
            }
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        s.pos.x = 6.5;
        let mut policy = Speedcast::default();
        policy.remember_bank(&s, &sim.world);
        assert_eq!(policy.survey.sightings.len(), 1);
        let sight = policy.survey.sightings[0];
        for x in 0..12 {
            for y in 64..76 - x {
                for z in -2..=2 {
                    sim.world.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        s.pos = Vec3::new(0.5, 76., 0.5);
        s.tick += 80;
        assert!(sight.current(&s, &sim.world));
        let mut open = sim.world.clone();
        open.blocks.retain(|q, _| q.y != 70 || q.x < 13);
        assert!(approach_bank(&s, &open).is_some(), "ordinary downhill survey");
        assert!(approach_bank(&s, &sim.world).is_none(), "covered pool requires recall");
        for fault in ["hungry", "no_meal", "expired", "cliff", "cooled"] {
            let mut test = s.clone();
            let mut world = sim.world.clone();
            match fault {
                "hungry" => test.food = 15,
                "no_meal" => test.inventory[5] = None,
                "expired" => test.tick += 1800,
                "cliff" => world.blocks.retain(|q, _| q.y < 64 || q.x == 0 || q.x >= 13),
                _ => world.set(sight.seed, "obsidian"),
            }
            let mut recall = Speedcast::default();
            recall.survey.sightings.push_back(sight);
            assert!(recall.approach_bank(&test, &world).is_none(), "{fault}");
        }
        let bank = policy
            .approach_bank(&s, &sim.world)
            .expect("validated dry route");
        assert_eq!(bank.y, 64);
        assert_eq!(dry_route(&s, &sim.world, bank), Some(bank));
        s.pos = bank.bottom_center();
        assert!(hint(&s, &sim.world).is_some());
    }

    #[test]
    fn distant_hay_terrace_recalls_the_visible_edge_under_a_shelf() {
        let mut sim = compact_pool((0,1), 10);
        for (dy, end) in [2, -4, -11, -19, -27, -38].into_iter().enumerate() {
            for x in -11..=9 {
                for z in -46..=end {
                    sim.world.set(BlockPos::new(x, 64 + dy as i32, z), "stone");
                }
            }
        }
        for x in -2..=3 {
            for z in 10..=21 {
                sim.world.set(BlockPos::new(x,69,z), "stone");
            }
        }
        sim.pos.y = 65.;
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut policy = Speedcast::default();
        policy.remember_bank(&s, &sim.world);
        assert_eq!(policy.survey.sightings.len(), 1);
        let sight = policy.survey.sightings[0];
        sim.give(5,"bread",3);
        let mut loaded = sim.snapshot();
        loaded.integrated = true;
        loaded.tick += 300;
        loaded.pos = Vec3::new(1.5,70.,-40.5);
        assert!(sight.current(&loaded, &sim.world));
        assert!(approach_bank(&loaded, &sim.world).is_none());
        let rear = BlockPos::new(0,64,8);
        let mut arrival = loaded.clone();
        arrival.pos = rear.bottom_center();
        let preview = edge::preview(&arrival,&sim.world).expect("eligible rim");
        assert_eq!(preview.get("observedAt"), Some(&Json::from(rear.offset(0,0,1).arr())));
        assert!(checked_leg(&loaded,&sim.world,rear,Shore::Rear).is_some());
        let leg = policy.approach_bank(&loaded, &sim.world).expect("direct recall");
        assert!(leg.z >= -17 && leg.y < 70, "{leg:?}");
        for dz in -1..=1 {
            assert!(solid(&sim.world,leg.offset(0,-1,dz)) && air(&sim.world,leg.offset(0,0,dz)),
                "handoff must allow a grounded approach and runout: {leg:?}");
        }
        let mut landing = loaded.clone();
        landing.tick += 150;
        landing.pos = leg.bottom_center();
        // The remaining downhill segment also has a direct proof, even
        // when a separate lookup has spent this tick's A* allowance.
        let finish = crate::path::with_tick_budget(std::time::Duration::ZERO, ||
            policy.approach_bank(&landing,&sim.world));
        assert_eq!(finish,Some(rear));
        // An impassable cut after the first waypoint must reject the leg.
        for x in -100..=100 {
            for y in 60..=63 {
                sim.world.set(BlockPos::new(x,y,5),"air");
            }
        }
        assert!(sight.current(&loaded, &sim.world));
        assert!(checked_leg(&loaded,&sim.world,rear,Shore::Rear).is_none());
    }

    #[test]
    fn offset_valley_lake_requires_an_open_ray_and_reachable_bank() {
        let mut sim = prep();
        sim.pos.y = 76.;
        for x in 0..12 {
            for y in 64..76 - x {
                for z in -2..=2 {
                    sim.world.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        // No multiple of six in either interval. The original valley
        // pass sees ordinary stone beside the entire five-wide lake.
        for x in 19..=23 {
            for z in 1..=5 {
                sim.world.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let s = sim.snapshot();
        let world = Survey::new(&sim.world, LIMIT);
        assert!(leads(&s, &world, false).0.is_empty());
        let inner = world.seen.borrow().len();
        let seeds = valley_infill(&s, &world);
        assert!(seeds.iter().any(|&p| visible(&s, &world, p)));
        assert!(world.seen.borrow().len() <= inner + 640);
        let bank = approach_bank(&s, &sim.world).expect("visible offset lake");
        assert_eq!(bank.y, 64);
        assert_eq!(dry_route(&s, &sim.world, bank), Some(bank));

        for z in -4..=6 {
            for y in 64..=78 {
                sim.world.set(BlockPos::new(14, y, z), "stone");
            }
        }
        assert!(seeds.iter().all(|&p| !visible(&s, &sim.world, p)));
        assert!(approach_bank(&s, &sim.world).is_none());
    }

    #[test]
    fn high_ridge_infill_reserves_horizon_and_rejects_cliffs() {
        let mut sim = prep();
        sim.pos.y = 85.;
        sim.world.set(BlockPos::new(0, 84, 0), "stone");
        pond(&mut sim.world, (1, 0), 24, "lava");
        let s = sim.snapshot();
        let world = Survey::new(&sim.world, LIMIT);
        assert!(leads(&s, &world, false).0.is_empty());
        let inner = world.seen.borrow().len();
        let seeds = valley_infill(&s, &world);
        assert!(seeds.contains(&BlockPos::new(24, 63, 0)));
        assert!(world.seen.borrow().len() <= (inner + 80).min(LIMIT - 4000));
        assert!(approach_bank(&s, &sim.world).is_none());
    }

    #[test]
    fn outer_valley_probes_keep_visible_pools_and_recheck_the_whole_column() {
        for d in DIR {
            let mut sim = prep();
            sim.pos.y = 71.;
            sim.world.set(BlockPos::new(0, 70, 0), "stone");
            pond(&mut sim.world, d, 71, "lava");
            let s = sim.snapshot();
            let probe = |world: &GridWorld, adaptive: bool| {
                let w = Survey::new(world, LIMIT);
                let (near, level) = leads(&s, &w, false);
                assert!(near.is_empty());
                assert_eq!(level, Some(63));
                let mut stats = Scan::default();
                let seeds = horizon(&s, &w, Purpose::CastFrame, level.filter(|_| adaptive), &mut stats);
                assert!(!w.denied.get());
                if adaptive {
                    assert!(stats.horizon_thin > 0 && stats.horizon_range_sq >= 71 * 71);
                } else {
                    assert!(stats.horizon_cut && stats.horizon_range_sq < 71 * 71);
                }
                assert!(w.seen.borrow().len() <= LIMIT - 3000 + 9);
                seeds
            };
            assert!(probe(&sim.world, false).is_empty());
            let seeds = probe(&sim.world, true);
            assert!(seeds.iter().any(|&p| visible(&s, &sim.world, p)), "{d:?}");
            // Even a visible source does not authorize a drop from a pillar.
            assert!(approach_bank(&s, &sim.world).is_none());
            for z in 71..76 {
                for x in -2..=2 {
                    sim.world.set(BlockPos::new(d.0*z+d.1*x, 67, d.1*z-d.0*x), "stone");
                }
            }
            assert!(probe(&sim.world, true).is_empty());
        }
    }

    #[test]
    fn ridge_horizon_finds_a_dry_compact_approach_below_the_normal_profile() {
        for d in DIR {
            let mut sim = compact_pool(d, 42);
            sim.pos.y = 76.;
            let at = |r: i32, y: i32, side: i32| {
                BlockPos::new(r*d.0 + side*d.1, y, r*d.1 - side*d.0)
            };
            // Broad, walkable stairs down to a valley floor thirteen
            // blocks below the start. No part of the lake is local.
            for r in 0..12 {
                for side in -3..=3 {
                    for y in 64..76-r {
                        sim.world.set(at(r,y,side), "stone");
                    }
                }
            }
            let mut s = sim.snapshot();
            s.integrated = true;
            assert!(surface(&sim.world, at(42,75,0), false, 8).is_none());
            let mut policy = Speedcast::default();
            let leg = policy.approach_bank(&s,&sim.world).expect("dry valley approach");
            assert_eq!(leg, at(32,64,0), "{d:?}");
            let report = policy.lava_report();
            assert!(report.i("visibleSeeds").unwrap() > 0);
            assert!(report.i("reads").unwrap() <= LIMIT as i64);
            // A fresh observer needs a real continuous column, line of
            // sight, and an actual dry path even after a correct vote.
            let mut roof = sim.world.clone();
            for r in 42..48 {
                for side in -1..=2 {
                    roof.set(at(r,69,side), "stone");
                }
            }
            assert!(approach_bank(&s,&roof).is_none());
            let mut screen = sim.world.clone();
            for side in -3..=3 {
                for y in 64..78 {
                    screen.set(at(23,y,side),"stone");
                }
            }
            assert!(approach_bank(&s,&screen).is_none());
            let mut cliff = sim.world;
            for side in -3..=3 {
                for y in 64..76 {
                    cliff.set(at(1,y,side),"air");
                }
            }
            assert!(approach_bank(&s,&cliff).is_none());
        }
    }

    #[test]
    fn lower_valley_votes_keep_the_high_shelf_and_ignore_roofed_sources() {
        let mut sim = prep();
        sim.pos.y = 76.;
        sim.world.set(BlockPos::new(0,75,0), "stone");
        for x in 42..=46 {
            for z in -2..=2 {
                sim.world.set(BlockPos::new(x,75,z), "lava");
                sim.world.set(BlockPos::new(-x,63,z), "lava");
                sim.world.set(BlockPos::new(-x,68,z), "stone");
            }
        }
        let s = sim.snapshot();
        let w = Survey::new(&sim.world, LIMIT);
        let (near,level) = leads(&s,&w,false);
        assert!(near.is_empty() && level.is_none());
        let reads = w.seen.borrow().len();
        assert_eq!(valley_levels(s.feet(),&w), [Some(63); 4]);
        assert_eq!(reads, w.seen.borrow().len());
        let seeds = horizon(&s,&w,Purpose::CastFrame,level,&mut Scan::default());
        assert!(seeds.iter().any(|p| p.x == 42 && p.y == 75));
        assert!(seeds.iter().all(|p| p.x > 0));
        assert!(w.seen.borrow().len() <= LIMIT-3000);
    }

    #[test]
    fn downhill_lava_probe_keeps_outer_sweep_and_route_reserve() {
        let mut sim = prep();
        sim.pos.y = 90.;
        let s = sim.snapshot();
        let world = Survey::new(&sim.world, LIMIT);
        assert!(leads(&s, &world, false).0.is_empty());
        let inner = world.seen.borrow().len();
        assert_eq!(inner, 797 * 9 + 80 * 9);
        assert!(inner <= LIMIT - 4000);
        assert!(horizon(&s, &world, Purpose::CastFrame, None, &mut Scan::default()).is_empty());
        let total = world.seen.borrow().len();
        assert!(total > inner && total <= LIMIT - 3000);
    }

    #[test]
    fn waterline_below_hill_requires_sight_and_a_walkable_descent() {
        let mut sim = prep();
        sim.give(1, "bucket", 1);
        sim.pos = Vec3::new(0.5, 73., 0.5);
        sim.world.ground = 63;
        for x in 0..10 {
            for y in 63..73 - x {
                for z in -2..=2 {
                    sim.world.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        for x in 16..=20 {
            for z in -2..=2 {
                sim.world.set(BlockPos::new(x, 62, z), "water");
            }
        }
        let bank = BlockPos::new(15, 63, 0);
        assert_eq!(
            Speedcast::mining_bank(&sim.snapshot(), &sim.world),
            Some(bank)
        );
        assert_eq!(approach_bank(&sim.snapshot(), &sim.world), Some(bank));
        for z in -4..=4 {
            for y in 63..=74 {
                sim.world.set(BlockPos::new(8, y, z), "stone");
            }
        }
        assert_eq!(Speedcast::mining_bank(&sim.snapshot(), &sim.world), None);
    }

    fn compact_pool(d: (i32, i32), range: i32) -> Sim {
        let mut sim = prep();
        sim.give(2, "cobblestone", 12);
        sim.give(4, "dirt", 2);
        for z in range..range + 6 {
            for x in -1..=2 {
                sim.world.set(BlockPos::new(d.0*z + d.1*x, 63, d.1*z - d.0*x), "lava");
            }
        }
        sim
    }

    fn late_diamond_load(d: (i32,i32)) -> (Snapshot,GridWorld) {
        let mut sim = compact_pool(d,18);
        let at = |x,z| BlockPos::new(d.0*z + d.1*x, 63, d.1*z - d.0*x);
        // Two solid centre supports under an otherwise deep pool. Both
        // dry lip cells need the compact controller's exact grass trim.
        for x in -1..=2 {
            for z in 18..24 {
                if z!=18 || !(0..=1).contains(&x) {
                    sim.world.set(at(x,z).down(),"lava");
                }
            }
        }
        for x in 0..=1 { sim.world.set(at(x,17).up(), "short_grass"); }
        sim.give(2, "cobblestone", 33);
        sim.give(4, "dirt", 47);
        for slot in 5..=8 { sim.give(slot, "cobblestone",64); }
        for (i,(id,n)) in [("diamond_pickaxe",1),("stone_axe",1),("iron_chestplate",1),
            ("shield",1),("bread",3),("obsidian",3),("crafting_table",1),("furnace",1),
            ("iron_boots",1),("iron_leggings",1),("iron_helmet",1),("acacia_log",1),
            ("andesite",29),("cobbled_deepslate",37),("diorite",16),("granite",22),
            ("iron_pickaxe",1),("stone_pickaxe",1),("wooden_pickaxe",1),("gravel",11),
            ("cooked_chicken",1),("feather",2)].into_iter().enumerate()
        { sim.give(i+9,id,n); }
        let mut s = sim.snapshot();
        s.integrated = true;
        (s,sim.world)
    }

    #[test]
    fn spent_survey_can_route_to_a_compact_cast_before_cooling_individual_sources() {
        for (dx,dz) in DIR {
            let (mut s,w) = late_diamond_load((dx,dz));
            assert_eq!(s.count("cobblestone"),289);
            assert_eq!(s.inventory.iter().take(36).filter(|i|i.is_none()).count(),5);
            assert!(edge::stocked(&s));
            assert_eq!(Speedcast::mining_bank(&s,&w),None);
            let rear = BlockPos::new(16*dx,64,16*dz);
            assert_eq!(Speedcast::mining_bank_for(&s,&w,true),Some(rear));
            s.pos = rear.bottom_center();
            let args = Json::obj().with("goal","dragon").with("freshWorld",true)
                .with("fastStart",true).with("creditsRun",true).with("surveyLakes",false)
                .with("allowPlace",true).with("allowBreak",true).with("pinnedGather",true);
            let plan = crate::progression::plan(&s,&w,&crate::agent::EventStore::new("qa".into()),&args);
            let next = plan.get("next").unwrap().clone();
            assert_eq!(next.b("compactEdge"),Some(true),"{plan}");
            assert_eq!(next.s("plug"),Some("dirt"));
            let launch = next.with("allowPlace",true).with("allowBreak",true);
            assert!(Speedcast::default().start(&s,&w,&launch).is_some());
        }
    }

    #[test]
    fn compact_mining_preview_keeps_read_cap_support_and_cooling_fallback() {
        use std::cell::Cell;
        struct Count(GridWorld,Cell<usize>);
        impl BlockView for Count {
            fn block(&self,p:BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get()+1);
                self.0.block(p)
            }
        }
        let (mut s,world) = late_diamond_load((0,1));
        let mut w = Count(world,Cell::new(0));
        assert!(Speedcast::mining_bank_for(&s,&w,true).is_some());
        assert!(w.1.get()<=LIMIT);
        s.food=15;
        assert_eq!(Speedcast::mining_bank_for(&s,&w,true),None);
        s.food=20;
        w.0.set(BlockPos::new(1,62,18),"lava");
        // The second drain can cool a source, but the plug always needs
        // a solid support at the time of the first placement.
        assert!(Speedcast::mining_bank_for(&s,&w,true).is_some());
        w.0.set(BlockPos::new(0,62,18),"lava");
        assert_eq!(Speedcast::mining_bank_for(&s,&w,true),None);
        // Expose the backed source across a short deep channel. A single
        // flush source is hidden by the near bank at this grazing angle.
        for x in 14..=16 {
            w.0.set(BlockPos::new(x,63,0),"lava");
            if x < 16 { w.0.set(BlockPos::new(x,62,0),"lava"); }
        }
        let ordinary = Speedcast::mining_bank(&s,&w).unwrap();
        assert_eq!(Speedcast::mining_bank_for(&s,&w,true),Some(ordinary));
    }

    #[test]
    fn blocked_near_lake_cannot_starve_the_next_visible_compact_rim() {
        let mut sim = compact_pool((0, 1), 18);
        let mut s = sim.snapshot();
        s.integrated = true;
        // The ceiling clears the four-cell survey but blocks the fifth
        // cell required by the caster. Both nearby faces pass the survey.
        for x in -12..=-9 {
            for z in -1..=2 {
                sim.world.set(BlockPos::new(x, 63, z), "lava");
                sim.world.set(BlockPos::new(x, 68, z), "stone");
            }
        }
        let near = BlockPos::new(-10, 63, 0);
        let far = BlockPos::new(0, 63, 20);
        let rear = BlockPos::new(0, 64, 16);
        let probe = |seeds| {
            let mut remaining = 2;
            let route = route(&s, &sim.world, Purpose::CastFrame, (seeds, visible), &VecDeque::new(), &mut remaining, &mut Scan::default());
            (route, remaining)
        };
        assert_eq!(probe(vec![near]).1, 0, "a lone lake can still try its alternate face");
        assert_eq!(probe(vec![far]), (Some((rear, rear)), 1));
        for seeds in [vec![near, far], vec![far, near]] {
            assert_eq!(probe(seeds), (Some((rear, rear)), 0));
        }
        assert_eq!(approach_bank(&s, &sim.world), Some(rear));
    }

    #[test]
    fn only_walkable_low_vegetation_can_reach_the_compact_preview() {
        let mut sim = compact_pool((0, 1), 18);
        let s = sim.snapshot();
        let at = BlockPos::new(0, 64, 17);
        let rear = at.offset(0, 0, -1);
        let cover = |w: &GridWorld| clean_bank(&s, w, at, (0, -1));
        assert_eq!(cover(&sim.world), Some(Cover::Clear));
        for p in [at, rear] {
            for id in ["fern", "short_grass", "leaf_litter"] {
                sim.world.set(p, id);
                assert_eq!(cover(&sim.world), Some(Cover::EdgeOnly));
                assert_eq!(checked_leg(&s, &sim.world, rear, Shore::Rear), Some(rear));
            }
            for id in ["dead_bush", "tall_grass", "sweet_berry_bush", "water", "lava", "stone", "fire"] {
                sim.world.set(p, id);
                assert_eq!(cover(&sim.world), None, "{id}");
            }
            sim.world.set(p, "air");
            sim.world.set(p.up(), "fern");
            assert_eq!(cover(&sim.world), None);
            sim.world.set(p.up(), "air");
        }
    }

    #[test]
    fn a_distant_fifteen_source_lake_still_gets_a_verified_compact_preview() {
        for d in DIR {
            let mut sim = compact_pool(d, 18);
            let at = |x, z| BlockPos::new(d.0 * z + d.1 * x, 63, d.1 * z - d.0 * x);
            for x in -1..=2 {
                for z in 22..24 {
                    sim.world.set(at(x, z), "stone");
                }
            }
            sim.world.set(at(2, 21), "stone");
            let mut s = sim.snapshot();
            s.integrated = true;
            let rear = at(0, 16).up();
            assert_eq!(approach_bank(&s, &sim.world), Some(rear), "{d:?}");
            s.pos = rear.bottom_center();
            let plan = edge::hint(&s, &sim.world).unwrap();
            assert_eq!(plan.b("salvageRim"), Some(true));
            assert_eq!(plan.get("observedAt"), Some(&Json::from(at(0, 17).up().arr())));
        }
    }

    #[test]
    fn vegetated_rim_requires_the_live_edge_preview_before_approach() {
        for (dx, dz) in DIR {
            let mut sim = compact_pool((dx, dz), 18);
            let at = BlockPos::new(17*dx, 64, 17*dz);
            let rear = at.offset(-dx, 0, -dz);
            sim.world.set(at, "short_grass");
            sim.world.set(rear, "fern");
            let mut s = sim.snapshot();
            s.integrated = true;
            assert_eq!(approach_bank(&s, &sim.world), Some(rear));
            s.pos = rear.bottom_center();
            let preview = edge::hint(&s, &sim.world).unwrap();
            assert_eq!(preview.get("observedAt"), Some(&Json::from(at.arr())));
            assert_eq!(preview.get("trim").unwrap().as_array().unwrap().len(), 2);
            sim.world.set(at, "fire");
            assert!(checked_leg(&sim.snapshot(), &sim.world, rear, Shore::Rear).is_none());
        }
    }

    #[test]
    fn distant_compact_rim_uses_rear_row_across_a_dry_descent() {
        for d in DIR {
            let mut sim = compact_pool(d, 18);
            for x in -3..=3 {
                for z in -3..=3 {
                    sim.world.set(BlockPos::new(x,64,z), "stone");
                }
            }
            sim.pos.y += 1.;
            let mut s = sim.snapshot();
            s.integrated = true;
            let back = BlockPos::new(16*d.0,64,16*d.1);
            let mut policy = Speedcast::default();
            assert_eq!(policy.approach_bank(&s, &sim.world), Some(back), "{d:?}");
            assert!(policy.approach_bank(&s, &sim.world).is_none());
            s.pos = back.bottom_center();
            assert_eq!(edge::hint(&s, &sim.world).unwrap().b("compactEdge"), Some(true));
            assert!(policy.approach_bank(&s, &sim.world).is_none());
        }
    }

    #[test]
    fn a_tree_can_mask_the_sample_grid_without_hiding_the_whole_lake() {
        for d in DIR {
            let mut sim=compact_pool(d,42);
            let mut s=sim.snapshot();
            s.integrated=true;
            let at=|r,y,t| BlockPos::new(d.0*r+d.1*t,y,d.1*r-d.0*t);
            for y in 64..=68 {sim.world.set(at(25,y,0),"oak_log");}
            let view=Survey::new(&sim.world,LIMIT);
            let (near,level)=leads(&s,&view,false);
            assert!(near.is_empty());
            let rays=horizon(&s,&view,Purpose::CastFrame,level,&mut Scan::default());
            assert!(!rays.is_empty() && rays.iter().all(|&p| !visible(&s,&view,p)));
            let before=view.seen.borrow().len();
            let seed=lateral_sight(&s,&view,&rays,&mut Vec::new()).expect("visible strip beside the trunk");
            assert!(view.seen.borrow().len() <= before+768);
            assert!(visible(&s,&view,seed));
            let mut policy=Speedcast::default();
            let step=policy.approach_bank(&s,&sim.world);
            let report=policy.lava_report();
            assert!(report.i("visibleSeeds").unwrap()>0);
            assert!(report.i("routesTested").unwrap()>0);
            if let Some(q)=step {assert!(solid(&sim.world,q.down()));}
            assert_eq!(report.i("largestOpenPool"),Some(24));
            assert!(report.i("reads").unwrap()<=LIMIT as i64);
            for side in -3..=3 {
                for y in 64..=68 {sim.world.set(at(25,y,side),"oak_log");}
            }
            let sealed=Survey::new(&sim.world,LIMIT);
            assert!(lateral_sight(&s,&sealed,&rays,&mut Vec::new()).is_none());
            assert!(approach_bank(&s,&sim.world).is_none());
        }
    }

    #[test]
    fn grazing_lava_strip_has_a_real_ray_and_a_dry_route_in_all_rotations() {
        for d in DIR {
            let mut sim = prep();
            pond(&mut sim.world, d, 63, "lava");
            let s = sim.snapshot();
            let at = |r,y,t| BlockPos::new(d.0*r+d.1*t,y,d.1*r-d.0*t);
            // The centre ray reaches the lip below its top; the back
            // 0.4 of the same source clears it. No intervening edits.
            for r in 63..=67 {
                for t in -2..=2 {
                    assert!(!visible(&s,&sim.world,at(r,63,t)));
                }
            }
            let far = at(67,63,0);
            assert!(far_surface(&s,&sim.world,far));
            let reserved = Survey::new(&sim.world,1800);
            assert!(grazing_sight(&s,&reserved,&[far],768).is_none());
            assert!(reserved.seen.borrow().is_empty());
            let mut policy = Speedcast::default();
            let first = policy.approach_bank(&s,&sim.world);
            let trace = policy.lava_report();
            assert_eq!(first,Some(at(32,64,0)),"{d:?} {trace}");
            assert_eq!(trace.i("largestOpenPool"),Some(25));
            assert!(trace.i("reads").unwrap() <= LIMIT as i64);
            sim.pos = first.unwrap().bottom_center();
            sim.tick += 150;
            assert_eq!(policy.approach_bank(&sim.snapshot(),&sim.world),Some(at(62,64,0)));
            // Losing sight behind a wall invalidates the original search.
            for side in -3..=3 {
                for y in 64..=65 { sim.world.set(at(31,y,side),"stone"); }
            }
            assert!(!far_surface(&s,&sim.world,far));
            assert!(approach_bank(&s,&sim.world).is_none());
        }
    }

    #[test]
    fn a_bank_lip_and_a_trunk_require_a_grazing_ray_beside_the_sample_row() {
        for d in DIR {
            let mut sim = prep();
            pond(&mut sim.world, d, 63, "lava");
            let at = |r,y,t| BlockPos::new(d.0*r+d.1*t,y,d.1*r-d.0*t);
            let s = sim.snapshot();
            for y in 64..=66 { sim.world.set(at(45,y,0),"oak_log"); }
            let view = Survey::new(&sim.world,LIMIT);
            let (_, level) = leads(&s,&view,false);
            let rays = horizon(&s,&view,Purpose::CastFrame,level,&mut Scan::default());
            assert!(!rays.is_empty() && rays.iter().all(|&p| !visible(&s,&view,p)));
            let stop = view.seen.borrow().len()+768;
            let mut strips = Vec::new();
            assert_eq!(lateral_sight(&s,&view,&rays,&mut strips),None);
            assert_eq!(grazing_sight(&s,&view,&rays,stop),None);
            let p = grazing_sight(&s,&view,&strips,stop).expect("exposed back strip");
            assert!(!rays.contains(&p) && far_surface(&s,&view,p));
            assert!(view.seen.borrow().len() <= stop);
            let mut policy = Speedcast::default();
            let _ = policy.approach_bank(&s,&sim.world);
            let trace = policy.lava_report();
            assert_eq!(trace.i("largestOpenPool"),Some(25),"{d:?} {trace}");
            assert!(trace.i("routesTested").unwrap() > 0);
            assert!(trace.i("reads").unwrap() <= LIMIT as i64);
            for t in -2..=2 {
                for y in 64..=66 { sim.world.set(at(45,y,t),"oak_log"); }
            }
            let mut hidden = Speedcast::default();
            assert!(hidden.approach_bank(&s,&sim.world).is_none());
            assert_eq!(hidden.lava_report().i("visibleSeeds"),Some(0));
        }
    }

    #[test]
    fn lateral_sight_needs_real_open_sources_and_preserves_the_route_reserve() {
        let mut sim=compact_pool((1,0),42);
        let s=sim.snapshot();
        let rays=[BlockPos::new(47,63,0)];
        let reserve=Survey::new(&sim.world,1800);
        assert!(lateral_sight(&s,&reserve,&rays,&mut Vec::new()).is_none());
        assert!(reserve.seen.borrow().is_empty());
        // compact_pool((1,0),..) maps positive cross offsets toward
        // negative Z. Cover the actual row, including the second strip.
        let at = |y,side:i32| BlockPos::new(47,y,-side);
        let probe = |world: &GridWorld| lateral_sight(&s,&Survey::new(world,LIMIT),&rays,&mut Vec::new());
        assert!(probe(&sim.world).is_some());
        for side in -1..=2 {
            assert!(source(&sim.world,at(63,side),false));
            sim.world.set(at(66,side),"stone");
        }
        assert!(probe(&sim.world).is_none(),"roofed row");
        sim.world.set(at(66,2),"air");
        assert_eq!(probe(&sim.world),Some(at(63,2)),"only second strip is visible");
        for side in -1..=2 {
            sim.world.set(at(66,side),"air");
            sim.world.set(at(63,side),"lava[level=1]");
        }
        assert!(probe(&sim.world).is_none(),"flowing row");
    }

    #[test]
    fn compact_horizon_reuses_one_read_budget_then_rechecks_after_32_moves() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let sim = compact_pool((0, 1), 42);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut w = Count(sim.world, Cell::new(0));
        let mut policy = Speedcast::default();
        let step = policy.approach_bank(&s, &w).unwrap();
        assert!((30..=32).contains(&step.z), "{step:?}");
        let reads = w.1.get();
        assert!(reads <= LIMIT);
        assert!(policy.approach_bank(&s, &w).is_none());
        assert_eq!(w.1.get(), reads);
        s.pos = step.bottom_center();
        s.tick += 160;
        for x in -1..=2 {
            for z in 42..48 {
                w.0.set(BlockPos::new(x,63,z), "stone");
            }
        }
        assert!(policy.approach_bank(&s, &w).is_none());
        assert!(w.1.get() <= reads + LIMIT);
    }

    #[test]
    fn compact_survey_refuses_hidden_or_unreachable_edges_and_rechecks_the_kit() {
        for case in ["wall", "trench", "low_stock", "no_plug", "remote", "threat"] {
            let mut sim = compact_pool((0,1), 18);
            match case {
                "wall" => for x in -8..=8 {
                    for y in 64..=67 { sim.world.set(BlockPos::new(x,y,7), "stone"); }
                },
                "trench" => for x in -64..=64 {
                    for y in 58..=63 { sim.world.set(BlockPos::new(x,y,7), "air"); }
                },
                "low_stock" => sim.give(2, "cobblestone", 11),
                "no_plug" => sim.inventory[4] = None,
                "threat" => sim.entities.push(EntityInfo {
                    alive: true, hostile: true, pos: Vec3::new(0.5,64.,18.5), ..Default::default()
                }),
                _ => {}
            }
            let mut s = sim.snapshot();
            s.integrated = case != "remote";
            assert!(approach_bank(&s, &sim.world).is_none(), "{case}");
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
    fn current_bank_needs_a_live_bucket_ray_before_requesting_a_stop() {
        for d in DIR {
            let mut sim = prep();
            sim.give(1, "bucket", 1);
            pond(&mut sim.world, d, 1, "water");
            let mut s = sim.snapshot();
            let mut policy = Speedcast::default();
            assert_eq!(policy.approach_bank(&s, &sim.world), None);
            assert!(policy.at_water_bank(&s));
            assert_eq!(policy.water_report().s("outcome"), Some("at_bank"));
            assert_eq!(policy.survey_mining_bank(&s, &sim.world, false), None);
            s.tick += 1;
            assert!(!policy.at_water_bank(&s));
            s.block_reach = 0.5;
            let mut short = Speedcast::default();
            assert_eq!(short.approach_bank(&s, &sim.world), None);
            assert_ne!(short.water_report().s("outcome"), Some("at_bank"));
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
                if case == "distant" { 92 } else { 16 },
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
    fn visible_distant_lava_and_water_are_approached_in_bounded_dry_legs() {
        for dir in DIR {
            for kind in ["water", "lava"] {
                let mut sim = prep();
                if kind == "water" {
                    sim.give(1, "bucket", 1);
                }
                pond(&mut sim.world, dir, 60, kind);
                let mut policy = Speedcast::default();
                let p = policy
                    .approach_bank(&sim.snapshot(), &sim.world)
                    .unwrap_or_else(|| panic!("first {kind} {dir:?}"));
                assert_eq!(p, BlockPos::new(dir.0 * 32, 64, dir.1 * 32));
                sim.pos = p.bottom_center();
                sim.tick += 150;
                let q = policy.approach_bank(&sim.snapshot(), &sim.world).unwrap();
                assert_eq!(q, BlockPos::new(dir.0 * 59, 64, dir.1 * 59));
                sim.pos = q.bottom_center();
                sim.tick += 150;
                assert_eq!(policy.approach_bank(&sim.snapshot(), &sim.world), None);
            }
        }
    }

    #[test]
    fn far_and_diagonal_routes_require_fresh_clear_sight() {
        for (x, z) in [(24, 24), (-46, 39), (71, 0)] {
            let mut sim = prep();
            for a in x..x + 9 {
                for b in z..z + 9 {
                    sim.world.set(BlockPos::new(a, 63, b), "lava");
                }
            }
            let mut policy = Speedcast::default();
            let p = policy
                .approach_bank(&sim.snapshot(), &sim.world)
                .unwrap_or_else(|| panic!("no leg to {x} {z}"));
            let target = BlockPos::new(x + 4, 64, z + 4);
            assert!(p.dist_sqr(target) < sim.pos.block().dist_sqr(target));
            sim.pos = p.bottom_center();
            sim.world.blocks.clear();
            sim.tick += 150;
            assert!(policy.approach_bank(&sim.snapshot(), &sim.world).is_none());
        }
    }

    #[test]
    fn delayed_rescan_avoids_failed_shores_then_releases_them() {
        let mut sim = prep();
        pond(&mut sim.world, (1, 0), 45, "lava");
        pond(&mut sim.world, (-1, 0), 55, "lava");
        let mut policy = Speedcast::default();
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).unwrap().x > 0);
        sim.tick += 59;
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).is_none());
        sim.tick += 1;
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).unwrap().x < 0);
        sim.tick += 301;
        assert!(policy.approach_bank(&sim.snapshot(), &sim.world).unwrap().x > 0);
        // Changing the needed fluid invalidates the previous survey.
        sim.give(1, "bucket", 1);
        pond(&mut sim.world, (0, -1), 16, "water");
        assert_eq!(
            policy.approach_bank(&sim.snapshot(), &sim.world).unwrap().z,
            -15
        );
    }

    #[test]
    fn distant_sight_lines_and_waypoints_respect_hidden_and_unloaded_terrain() {
        let mut sim = prep();
        pond(&mut sim.world, (1, 0), 52, "lava");
        sim.world.limit = 47;
        assert!(approach_bank(&sim.snapshot(), &sim.world).is_none());
        sim.world.limit = 100;
        for z in -3..=3 {
            for y in 64..=67 {
                sim.world.set(BlockPos::new(36, y, z), "stone");
            }
        }
        assert!(approach_bank(&sim.snapshot(), &sim.world).is_none());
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
