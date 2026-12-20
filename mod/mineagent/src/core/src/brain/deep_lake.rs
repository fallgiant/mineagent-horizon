//! Bounded probes from an existing mine or a spent surface search. Try the deep aquifer
//! horizon if we already have the tool and water for conventional cooling.
use super::{BlockPos, BlockView, Json, Snapshot, return_path::ReturnPath};
use crate::{
    blocks::{BlockInfo, Fluid},
    inventory,
    path::{Move, MoveKind, PathContext, cost},
};

use crate::progression::deep_meal::{self, BANK_Y, FLAT_LEGS, FLIGHT};
#[path = "deep_lake/cave.rs"]
mod cave;
const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

// Twelve distinct conventional surveys cover at least a dozen different
// banks. Do not charge retries from one cell or the optional speedcast legs.
const MISSES: usize = 12;
// Each replacement needs a new stretch of surveys plus time or displacement:
// a long idle pause at the mouth must never buy another descent.
const RELOCATE_TICKS: u64 = 60 * 20;
const NEW_MOUTH: i64 = 48 * 48;
const FRESH_SPAN: i64 = 160 * 160;
const OLD_TUNNEL: i64 = 16 * 16;
// Prove that a proposed surface stair can continue beyond its first
// handoff. Commit only the first flight, then recheck live terrain.
const OPENING_DEPTH: i32 = 2 * FLIGHT;
// vertical::up proves at most 128 blocks before committing four moves.
// Leave the entire return budget untouched by ordinary portal scaffolding.
const PILLAR: u32 = 128;
const SHAFT_CHECKS: usize = 8;
const MAX_MOUTH: i32 = BANK_Y + super::return_path::PROBE_CAPACITY as i32 - 1;

#[derive(Clone, Default)]
pub(super) struct Probe {
    pub(super) legs: u32,
    misses: Vec<BlockPos>,
    fresh_banks: Vec<BlockPos>,
    first_fresh: Option<u64>,
    retired_legs: u32,
    // Bucket exact columns by the largest exclusion radius. Only the
    // surrounding nine buckets can affect a candidate, even on long runs.
    retired_columns: std::collections::BTreeMap<(i32, i32), Vec<BlockPos>>,
    relocations: u32,
    rejected: Vec<BlockPos>,
    last_valley: Option<BlockPos>,
    departures: Vec<BlockPos>,
    mouth: Option<BlockPos>,
    flat: u32,
    look: cave::Look,
    lookout: Option<BlockPos>,
    first_gallery: u32,
    done: bool,
    end: Option<BlockPos>,
    flight_start: usize,
    starting_obsidian: u32,
    rejoins: u8,
    pocket_legs: [Option<u32>; 2],
    pub(super) rejoining: bool,
    columns: Vec<BlockPos>,
    exit_len: usize,
    shaft_checks: Vec<BlockPos>,
    approached_shaft: bool,
    meal_attempted: bool,
    shaft: bool,
    decision: &'static str,
    attempted: Option<(BlockPos, u64)>,
    failed_steps: Option<(BlockPos, Option<BlockPos>, u64)>,
    returned_to_stair: bool,
    witnessed_exit: Option<[BlockPos; 3]>,
}

fn authorized(stage: &Json) -> bool {
    stage.s("goal") == Some("credits")
        && stage.b("freshWorld") == Some(true)
        && ["allowBreak", "allowPlace", "surveyLakes", "explore"]
            .iter()
            .all(|k| stage.b(k) != Some(false))
}

// This is a preference between two existing policies, never an edit
// permit. Forecast only on real grounded mine handoffs. Each actual
// stair, shaft, bank approach and resource pickup is separately checked.
pub(super) fn funded_mine(
    s: &Snapshot,
    w: &dyn BlockView,
    stage: &Json,
    recent: &[BlockPos],
) -> bool {
    let p = s.feet();
    if !(-54..=-32).contains(&p.y)
        || !super::lava_survey::Survey::automatic(stage)
        || stage.b("fastStart") != Some(true)
        || !s.integrated
        || !s.in_world
        || s.dead
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || s.creative
        || !s.on_ground
        || !s.pos.is_finite()
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.screen_open
        || s.menu.is_some()
        || s.using_item
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.health < 18.
        || s.food < 18
        || s.damage_taken > 0.
        || s.hurt_time > 0
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 144.
        })
    {
        return false;
    }
    if [
        "diamond_pickaxe",
        "netherite_pickaxe",
        "obsidian",
        "blaze_rod",
        "blaze_powder",
        "ender_eye",
    ]
    .iter()
    .any(|id| s.count(id) > 0)
        || s.count("diamond") >= 3
        || s.count("water_bucket") == 0
        || s.count("bucket") == 0
        || s.count("crafting_table") == 0
        || crate::speedcast::igniter(s).is_none()
        || deep_meal::reserve(s) < 8
        || inventory::throwaway_count(s) < PILLAR
        || ![(38, 6), (37, 5)].into_iter().all(|(slot, points)| {
            s.item(slot).is_some_and(|it| {
                it.count > 0
                    && inventory::armor_slot(&it.id) == Some(slot)
                    && inventory::armor_points(&it.id) >= points
                    && it.durability_left().is_some_and(|n| n > 10)
            })
        })
        || !s.item(40).is_some_and(|it| {
            it.short() == "shield" && it.count > 0 && it.durability_left().is_some_and(|n| n > 10)
        })
    {
        return false;
    }
    let stock = || {
        s.inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|it| it.count > 0)
    };
    // Three cuts per tread plus a short gallery and the actual vein.
    let needed = 3 * (p.y + 52).max(0) as u32 + 32;
    if !stock()
        .any(|it| it.short() == "iron_pickaxe" && it.durability_left().is_some_and(|n| n >= needed))
        || !stock().any(|it| {
            (it.short().ends_with("_axe") || it.short().ends_with("_sword"))
                && inventory::attack_damage(it.short()) >= 6.
                && it.durability_left().is_some_and(|n| n > 10)
        })
        || s.count("stick") < 2
            && !stock().any(|it| {
                it.short().ends_with("_log") || it.short().ends_with("_planks") && it.count >= 2
            })
    {
        return false;
    }
    // A narrow vertical shaft need not have a roof. Its dry surrounding
    // rock is evidence of the mine, not proof of a return for a later probe.
    (deep_meal::mine_cover(w, p) || Probe::shaft_walls(w, p))
        && (super::return_path::safe(s, w, p)
            || super::vertical::gravel_branch(s, w, recent).is_some())
}

impl super::Campaign {
    // Only consider freeing space if the exact post-discard inventory
    // unlocks a real, dry continuation. Never commit the preview: the
    // live inventory and every movement are checked again after receipt.
    pub(in super::super) fn gallery_room(&self, after: &Snapshot, w: &dyn BlockView) -> bool {
        self.stages.get(self.index).is_some_and(|stage| {
            self.deep_lake.gallery_preview(after, w, stage, &self.trail)
                || self.deep_lake.descent_room(after, w, stage, &self.trail, self.heading)
        })
    }

    // Only hint at incoming material for an independently authorized
    // storage choice. Neither the preview nor the throw advances the probe.
    pub(in super::super) fn stair_materials(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<String>> {
        let stage = self.stages.get(self.index)?;
        let moves = self.deep_lake.descent_preview(s, w, stage, &self.trail, self.heading)?;
        moves.iter().flat_map(|m| &m.breaks).map(|p| w.block(*p).map(|b| b.id)).collect()
    }
}

impl Probe {
    pub(super) fn total_legs(&self) -> u32 {
        self.retired_legs + self.legs
    }

    pub(super) fn relocated(&self) -> bool {
        self.relocations > 0
    }

    fn old_site(&self, p: BlockPos, radius_sq: i64) -> bool {
        if self.retired_columns.is_empty() {
            return false;
        }
        let (x, z) = (p.x.div_euclid(48), p.z.div_euclid(48));
        (-1..=1).any(|dx| {
            (-1..=1).any(|dz| {
                self.retired_columns
                    .get(&(x + dx, z + dz))
                    .is_some_and(|points| {
                        points
                            .iter()
                            .any(|&q| super::horizontal_dist_sqr(p, q) < radius_sq)
                    })
            })
        })
    }

    // Called only on an actual conventional survey handoff after local
    // casting, mining and bank approaches yielded nothing. No status reads,
    // return walks, optional speedcast legs or repeated origins count.
    pub(super) fn survey(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) {
        let p = s.feet();
        if !self.done {
            self.missed_bank(p);
            return;
        }
        // Counting completed surface travel never authorizes a cut.
        // S26 crossed a valley and ridge, then became hungry before
        // the next valid mouth. A safe food stop must not erase travel.
        // Recheck equipment, reserve, ceiling and exit in direct().
        if (self.columns.is_empty() && self.rejected.is_empty())
            || p.y < 48
            || !authorized(stage)
            || stage.get("lakeSearchLegs").is_some()
            || !s.integrated
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || !s.in_world
            || s.creative
            || s.dead
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.screen_open
            || s.menu.is_some()
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.using_item
            || s.damage_taken > 0.
            || s.count("water_bucket") == 0
            || s.count("obsidian") >= 10
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || self
                .columns
                .iter()
                .chain(&self.rejected)
                .any(|&q| super::horizontal_dist_sqr(p, q) < NEW_MOUTH)
            || self.old_site(p, NEW_MOUTH)
            || self
                .fresh_banks
                .iter()
                .chain(&self.misses)
                .any(|&q| super::horizontal_dist_sqr(p, q) <= 36)
            || !super::return_path::surface_safe(s, w, p)
            || super::buried(w, p)
        {
            return;
        }
        let first = *self.first_fresh.get_or_insert(s.tick);
        if self.fresh_banks.len() + 1 == MISSES
            && s.tick.saturating_sub(first) < RELOCATE_TICKS
            && super::horizontal_dist_sqr(p, self.fresh_banks[0]) < FRESH_SPAN
        {
            return;
        }
        self.fresh_banks.push(p);
        if self.fresh_banks.len() == MISSES {
            // Keep every previous seam and blocked opening excluded. This
            // includes rounds where eight unsafe previews yielded no cuts.
            let mut retired_columns = std::mem::take(&mut self.retired_columns);
            for &q in self.columns.iter().chain(&self.rejected) {
                retired_columns
                    .entry((q.x.div_euclid(48), q.z.div_euclid(48)))
                    .or_default()
                    .push(q);
            }
            *self = Self {
                retired_legs: self.total_legs(),
                retired_columns,
                relocations: self.relocations + 1,
                misses: std::mem::take(&mut self.fresh_banks),
                attempted: Some((p, s.tick)),
                decision: "new_region",
                ..Self::default()
            };
        }
    }

    pub(super) fn missed_bank(&mut self, p: BlockPos) {
        if self.untried()
            && p.y >= 48
            && self.misses.len() < MISSES
            && !self
                .misses
                .iter()
                .any(|q| super::horizontal_dist_sqr(*q, p) <= 36)
        {
            self.misses.push(p);
        }
    }

    pub(super) fn opening_at(&self, p: BlockPos) -> bool {
        self.legs == 1 && !self.rejoining && self.mouth == Some(p)
    }

    pub(super) fn misses(&self) -> usize {
        self.misses.len()
    }

    fn surface_candidate(&self, s: &Snapshot, stage: &Json) -> bool {
        self.untried()
            && self.misses.len() == MISSES
            && !self.old_site(s.feet(), NEW_MOUTH)
            && authorized(stage)
            && stage.i("lakeSearchLegs").is_none()
            && deep_meal::equipped(s, 0)
            && !s.using_item
            && s.damage_taken <= 0.
            && !self
                .rejected
                .iter()
                .any(|p| super::horizontal_dist_sqr(*p, s.feet()) <= 36)
    }

    fn surface_ready(&self, s: &Snapshot, stage: &Json) -> bool {
        self.surface_candidate(s, stage) && deep_meal::reserve(s) >= 8
    }

    // After a real conventional survey, a missing cooked ration can
    // prevent both the first flight and the dry walk down from a ridge.
    pub(super) fn needs_surface_meal(&self, s: &Snapshot, stage: &Json) -> bool {
        s.feet().y >= 48 && self.surface_candidate(s, stage) && deep_meal::reserve(s) < 8
    }

    // After all distinct misses, preview the normal two-flight proof on
    // a copy. Only a real hunger receipt can enable movement on the next
    // handoff. Refused meals cannot be issued in an unbounded loop.
    pub(super) fn opening_meal(
        &mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json, heading: u32,
    ) -> Option<usize> {
        if self.meal_attempted || self.misses.len() != MISSES || !self.untried()
            || !(48..=MAX_MOUTH).contains(&s.feet().y) || s.food <= 14
        {
            return None;
        }
        let slot = deep_meal::travel_bite(s)?;
        let mut fed = s.clone();
        let meal = fed.inventory.get_mut(slot)?;
        let item = meal.as_mut()?;
        fed.food = (fed.food + item.nutrition).min(20);
        item.count = item.count.checked_sub(1)?;
        if item.count == 0 { *meal = None; }
        if !self.surface_ready(&fed, stage) || deep_meal::mine_cover(w, s.feet()) {
            return None;
        }
        let mut preview = self.clone();
        preview.direct(&fed, w, stage, &ReturnPath::default(), heading)?;
        if !preview.opening_at(s.feet()) { return None; }
        self.meal_attempted = true;
        Some(slot)
    }

    // Surveys above a spent stair cannot fund a replacement. A generic
    // frontier may follow the gallery for its entire length, then climb
    // a ridge outside the return budget. Walk away from its projection
    // before resuming surveys. These short prefixes earn no survey credit.
    fn leave_seam(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Vec<Move>> {
        use super::return_path::{dry_step, safe_heading};
        let start = s.feet();
        if !self.done
            || start.y < 48
            || self.departures.len() >= 10
            || self.departures.contains(&start)
            || !authorized(stage)
            || stage.get("lakeSearchLegs").is_some()
            || !deep_meal::equipped(s, 0)
            || deep_meal::reserve(s) < 8
            || s.using_item
            || s.damage_taken > 0.
        {
            return None;
        }
        if !self
            .columns
            .iter()
            .chain(&self.rejected)
            .any(|&p| super::horizontal_dist_sqr(p, start) < NEW_MOUTH)
            && !self.old_site(start, NEW_MOUTH)
        {
            return None;
        }
        // Compare the same set of columns for every candidate, including
        // older galleries within reach of this eight-step fan.
        let (bx, bz) = (start.x.div_euclid(48), start.z.div_euclid(48));
        let mut nearby: Vec<_> = self.columns.iter().chain(&self.rejected).copied().collect();
        for x in bx - 2..=bx + 2 {
            for z in bz - 2..=bz + 2 {
                if let Some(points) = self.retired_columns.get(&(x, z)) {
                    nearby.extend_from_slice(points);
                }
            }
        }
        nearby.retain(|&p| super::horizontal_dist_sqr(start, p) <= 56 * 56);
        let clearance = |p| {
            nearby
                .iter()
                .map(|&q| super::horizontal_dist_sqr(p, q))
                .min()
        };
        let initial = clearance(start)?;
        if initial >= NEW_MOUTH || super::buried(w, start) || !super::return_path::safe(s, w, start)
        {
            return None;
        }
        let mut best = None;
        let mut best_score = 0;
        for (i, &axis) in AXES.iter().enumerate() {
            for second in [axis, AXES[(i + 1) % 4]] {
                let mut from = start;
                let mut route = Vec::new();
                for step in 0..8 {
                    let (dx, dz) = if step % 2 == 0 { axis } else { second };
                    let flat = from.offset(dx, 0, dz);
                    let Some(m) = dry_step(s, w, from, flat, MoveKind::Traverse)
                        .or_else(|| dry_step(s, w, from, flat.down(), MoveKind::Descend))
                    else {
                        break;
                    };
                    let to = m.to;
                    let back = if to.y == from.y {
                        MoveKind::Traverse
                    } else {
                        MoveKind::Ascend
                    };
                    if to.y < 48 || dry_step(s, w, to, from, back).is_none() {
                        break;
                    }
                    route.push(m);
                    from = to;
                }
                if route.len() < 4 || super::buried(w, from) {
                    continue;
                }
                let far = clearance(from)?;
                if far <= initial {
                    continue;
                }
                // Reward escaping the exclusion radius first. Prefer a
                // lower route where two bearings make comparable progress.
                let gain = ((far as f64).sqrt() - (initial as f64).sqrt()).round() as i32;
                if gain < 3 {
                    continue;
                }
                let score = 32 * i32::from(far >= NEW_MOUTH) + gain + 2 * (start.y - from.y);
                if score > best_score && safe_heading(s, w, &route) {
                    best = Some(route);
                    best_score = score;
                }
            }
        }
        if best.is_some() {
            self.departures.push(start);
            self.decision = "leave_spent_seam";
        }
        best
    }

    // A high ridge would overrun the return trail before reaching the
    // target. Prefer a reversible, strictly lower landing over another
    // horizontal sweep. Keep the fan small and reject every unproved edge.
    pub(super) fn downhill(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Vec<Move>> {
        use super::return_path::dry_step;
        use std::collections::{BTreeSet, VecDeque};
        let start = s.feet();
        if self.done {
            return self.leave_seam(s, w, stage);
        }
        // A dry walk out of high country can reach a kitchen. Requiring
        // the entire cooked mining reserve even for this walk sends a
        // well-fed player with one ration and raw meat up the next ridge.
        // direct() still requires the full cooked reserve before digging.
        if start.y <= MAX_MOUTH
            || self.last_valley == Some(start)
            || !self.surface_candidate(s, stage)
            || !(deep_meal::reserve(s) >= 8
                || deep_meal::reserve(s) >= 6 && s.food == 20
                    && ["mutton", "beef", "porkchop", "rabbit"].iter().any(|id| s.count(id) > 0))
            || super::buried(w, start)
        {
            return None;
        }
        let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
        let mut seen = BTreeSet::from([start]);
        let mut best = None;
        let mut low = start.y;
        while let Some((from, path)) = queue.pop_front() {
            if path.len() >= 8 || seen.len() >= 64 {
                continue;
            }
            for (dx, dz) in AXES {
                for (dy, kind, reverse) in [
                    (-1, MoveKind::Descend, MoveKind::Ascend),
                    (0, MoveKind::Traverse, MoveKind::Traverse),
                ] {
                    let to = from.offset(dx, dy, dz);
                    if seen.contains(&to) || to.y < MAX_MOUTH {
                        continue;
                    }
                    let Some(step) = dry_step(s, w, from, to, kind) else {
                        continue;
                    };
                    if dry_step(s, w, to, from, reverse).is_none() {
                        continue;
                    }
                    seen.insert(to);
                    let mut next = path.clone();
                    next.push(step);
                    if to.y < low {
                        low = to.y;
                        best = Some(next.clone());
                    }
                    queue.push_back((to, next));
                }
            }
        }
        if best.is_some() {
            self.last_valley = Some(start);
        }
        best
    }

    pub(super) fn untried(&self) -> bool {
        !self.done && self.legs == 0
    }

    // A same-column descent deliberately leaves no walkable treads. Use
    // the actual pillar planner to prove an exit from a dry landing, and
    // re-check both the entire approach and the column at every handoff.
    // Never assume that mining the next flight will replenish supplies.
    fn shaft_return(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
        let base = self.columns.first().copied().unwrap_or_else(|| s.feet());
        // The ordinary budget includes five flat flights. Any extension
        // must fund the entire new bore *in addition* to the pillar.
        let extra = if self.flat >= FLAT_LEGS {
            self.gallery_limit().saturating_sub(self.flat) * 2 * FLIGHT as u32
        } else {
            0
        };
        if base.y > 0
            || base.y <= BANK_Y
            || stage.get("lakeSearchLegs").is_some()
            || !deep_meal::equipped_with_return(s, self.flat.min(FLAT_LEGS), PILLAR + extra)
            || s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| inventory::is_throwaway(&i.id))
                .map(|i| i.count)
                .sum::<u32>()
                < PILLAR + 16
            || !super::return_path::safe(s, w, s.feet())
        {
            return false;
        }
        if self.legs == 0 {
            if self.shaft_checks.len() >= SHAFT_CHECKS || self.shaft_checks.contains(&base) {
                return false;
            }
            self.shaft_checks.push(base);
        } else if self.columns.last() != Some(&s.feet()) {
            return false;
        }
        for pair in self.columns.windows(2).rev() {
            let (from, to) = (pair[1], pair[0]);
            let kind = match to.y - from.y {
                0 => MoveKind::Traverse,
                1 => MoveKind::Ascend,
                _ => return false,
            };
            if super::return_path::dry_step(s, w, from, to, kind).is_none() {
                return false;
            }
        }
        let mut arrival = s.clone();
        arrival.pos = base.bottom_center();
        // No target lets the normal pillar stop at any side gallery.
        // Put the target beyond our block budget so that only the open
        // surface check (Y >= 48 and five clear cells) can finish the proof.
        let beyond = base.offset(0, PILLAR as i32 + 1, 0);
        super::vertical::up(&arrival, w, Some(beyond)).is_some()
    }

    // Resume an interrupted flight only from a real landing. An ore
    // detour may follow the recorded exit back to that tread, but never
    // authorize a new cut, jump, or a search for the endpoint itself.
    fn resume(&mut self, s: &Snapshot, w: &dyn BlockView, trail: &ReturnPath) -> Option<Vec<Move>> {
        use super::return_path::{dry_step, safe};
        if self.rejoining || self.rejoins >= 2 || !safe(s, w, s.feet()) {
            return None;
        }
        let flight = self.columns.get(self.flight_start..)?;
        let index = |p| flight.iter().position(|&q| q == p && trail.recorded(q));
        let (i, walk) = if let Some(i) = index(s.feet()) {
            (i, Vec::new())
        } else {
            if s.count("obsidian") <= self.starting_obsidian {
                return None;
            }
            let mut path = trail.route(s, w)?;
            let (n, i) = path
                .iter()
                .take(6)
                .enumerate()
                .find_map(|(n, m)| Some((n, index(m.to)?)))?;
            path.truncate(n + 1);
            for m in &path {
                let back = match m.kind {
                    MoveKind::Ascend => MoveKind::Descend,
                    MoveKind::Descend => MoveKind::Ascend,
                    MoveKind::Traverse | MoveKind::Diagonal => m.kind,
                    _ => return None,
                };
                if !m.breaks.is_empty()
                    || m.place.is_some()
                    || !trail.recorded(m.from)
                    || dry_step(s, w, m.to, m.from, back).is_none()
                {
                    return None;
                }
            }
            (i, path)
        };
        // Abandon only the unwalked suffix. Neither the flight nor the
        // lateral allowance is refunded. The usual return proof runs
        // again at the actual landing before the next pick swing.
        self.end = Some(flight[i]);
        self.columns.truncate(self.flight_start + i + 1);
        self.rejoins += 1;
        self.rejoining = !walk.is_empty();
        Some(walk)
    }

    // The centre of a shaft deliberately lacks the rock ceiling used
    // to identify existing mines. Require a recorded landing, a narrow
    // air column, and a freshly proved pillar exit in its place.
    fn shaft_floor(w: &dyn BlockView, p: BlockPos, trail: &ReturnPath) -> bool {
        p.y <= 0
            && p.y > BANK_Y
            && trail.recorded(p)
            && Self::shaft_walls(w, p)
    }

    fn shaft_walls(w: &dyn BlockView, p: BlockPos) -> bool {
        (2..=8).all(|dy| {
            let q = p.offset(0, dy, 0);
            w.block(q).is_some_and(|b| b.is_air())
                && AXES
                    .iter()
                    .filter(|&&(x, z)| {
                        w.block(q.offset(x, 0, z)).is_some_and(|b| {
                            b.full()
                                && b.standable()
                                && !b.falls
                                && b.fluid == Fluid::None
                                && super::soil_or_rock(&b.id)
                        })
                    })
                    .take(2)
                    .count()
                    == 2
        })
    }

    pub(super) fn report(&self) -> Json {
        let Some((origin, tick)) = self.attempted else {
            return Json::Null;
        };
        Json::obj()
            .with("origin", origin.arr())
            .with("tick", tick)
            .with("decision", self.decision)
            .with("galleryLegs", self.flat)
            .with("caveLook", self.look.spent())
            .with("caveLookout", self.lookout.map(|p| p.arr()))
            .with("firstGalleryLegs", self.first_gallery)
            .with("rejoins", u32::from(self.rejoins))
            .with("stairReturn", self.returned_to_stair)
            .with("relocations", self.relocations)
            .with("freshSurveys", self.fresh_banks.len())
            .with("seamDepartures", self.departures.len())
            .with("unsafeOpenings", self.rejected.len())
    }

    // A short vertical shaft may end at a level ore pocket without a
    // reversible way up. When escaping it creates two *observed* dry
    // stairs, the lower tread can now pass the ordinary departure proof.
    // Never descend into an unvisited branch or refund a failed approach.
    fn revisit_stair(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
        heading: u32,
    ) -> Option<Vec<Move>> {
        use super::return_path::dry_step;
        let top = s.feet();
        if self.returned_to_stair
            || self.approached_shaft
            || !self.untried()
            || self.relocated()
            || stage.get("lakeSearchLegs").is_some()
            || !(BANK_Y + 3..=0).contains(&top.y)
            || !super::return_path::safe(s, w, top)
        {
            return None;
        }
        let adjacent = |a: BlockPos, b: BlockPos| a.y == b.y + 1 && a.dist_sqr(b) == 2;
        if self.failed_steps.is_some_and(|(mid, _, _)| mid == top) {
            return None;
        }
        let previous = self
            .failed_steps
            .filter(|&(mid, _, tick)| s.tick >= tick && s.tick - tick <= 300 && adjacent(top, mid));
        self.failed_steps = Some((top, previous.map(|v| v.0), s.tick));
        let (mid, Some(base), _) = previous? else {
            return None;
        };
        if !adjacent(mid, base) {
            return None;
        }
        let down = dry_step(s, w, top, mid, MoveKind::Descend)?;
        let last = dry_step(s, w, mid, base, MoveKind::Descend)?;
        dry_step(s, w, base, mid, MoveKind::Ascend)?;
        dry_step(s, w, mid, top, MoveKind::Ascend)?;
        self.returned_to_stair = true;
        let mut arrival = s.clone();
        arrival.pos = base.bottom_center();
        let mut preview = Self::default();
        let flight = preview.direct(&arrival, w, stage, trail, heading)?;
        if preview.shaft
            || flight.len() < FLIGHT as usize
            || flight
                .iter()
                .any(|m| [mid, top].iter().any(|p| p.x == m.to.x && p.z == m.to.z))
        {
            return None;
        }
        self.rejoining = true;
        // All three were grounded no-return observations on the climb.
        // A continuous descent can skip the middle grounded sample.
        self.witnessed_exit = Some([base, mid, top]);
        self.decision = "revisit_new_stair";
        Some(vec![down, last])
    }

    // A shortened descent can enter a pocket with no safe forward cut.
    // Try an observed tread just above it before abandoning the full mine.
    // Keep the spent branch in columns, so it is never a fresh heading.
    fn branch(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
        heading: u32,
    ) -> Option<Vec<Move>> {
        use super::return_path::dry_step;
        let last_len = self.columns.len().checked_sub(self.flight_start)?;
        // A newly loaded creeper well below the floor can invalidate an
        // otherwise complete flight. Do not ignore it, even behind rock.
        // Climb only recorded treads, far enough that a full descent in
        // *any* heading still ends outside the twelve-block exclusion.
        let lower_threat = self.decision == "threat";
        // Check each of the last six recorded treads in a deep pocket.
        // A single safe side seam can sit between two blocked landings.
        let deep_pocket = !lower_threat && self.legs >= 4;
        let mut clear_above = f64::NEG_INFINITY;
        if lower_threat {
            for e in s.entities.iter().filter(|e| e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) <= 144.)
            {
                if e.short_kind() != "creeper" || e.fuse_lit || e.targeting_me
                    || e.pos.y > s.pos.y - 8.
                {
                    return None;
                }
                clear_above = clear_above.max(e.pos.y + 12. + f64::from(FLIGHT));
            }
            if !clear_above.is_finite() {
                return None;
            }
        }
        // A pair of dry pocket detours early in a long surface stair
        // should not consume its only chance to bypass a later lower
        // creeper. Require four more recorded descent legs since the
        // second detour. This one extra ascent cannot renew the cut
        // budget or apply to another threat, pickup or blocked pocket.
        let reserve = lower_threat && self.rejoins == 2 && self.mouth.is_some()
            && matches!(self.pocket_legs, [Some(a), Some(b)] if a < b && self.legs.saturating_sub(b) >= 4);
        if self.flight_start == 0
            || self.shaft
            || self.legs < 2
            || self.flat > 0
            || self.rejoins >= 2 && !reserve
            || self.columns.last() != Some(&s.feet())
            || self.end != Some(s.feet())
            || !(1..=FLIGHT as usize).contains(&last_len)
            || (!lower_threat && !deep_pocket && last_len == FLIGHT as usize)
            || stage.get("lakeSearchLegs").is_some()
        {
            return None;
        }
        let mut path = trail.route(s, w)?;
        let mut arrival = s.clone();
        let mut preview = self.clone();
        let steps = if lower_threat { (2 * FLIGHT) as usize } else if deep_pocket { 6 } else { last_len };
        let mut previews = 0;
        for (i, m) in path.iter().take(steps.min(self.columns.len()-1)).enumerate() {
            if m.kind != MoveKind::Ascend
                || m.place.is_some()
                || !m.breaks.is_empty()
                || !trail.recorded(m.from)
                || !trail.recorded(m.to)
                || self.columns[self.columns.len() - 2 - i] != m.to
                || dry_step(s, w, m.to, m.from, MoveKind::Descend).is_none()
            {
                return None;
            }
            if f64::from(m.to.y) <= clear_above {
                continue;
            }
            if !deep_pocket && previews >= FLIGHT - 1 { return None; }
            previews += 1;
            // Validate a whole onward flight *and* a continuing ascent
            // from the proposed stance. This is a preview only. Real
            // gear, visibility and live block checks run again on arrival.
            arrival.pos = m.to.bottom_center();
            preview.done = false;
            preview.end = Some(m.to);
            let onward = preview.direct(&arrival, w, stage, trail, heading);
            if onward.as_ref().is_some_and(|v| v.len() == FLIGHT as usize) {
                self.end = Some(m.to);
                self.done = false;
                self.rejoining = true;
                if !lower_threat {
                    self.pocket_legs[self.rejoins as usize] = Some(self.legs);
                }
                self.rejoins += 1;
                self.decision = if lower_threat { "branch_above_creeper" } else { "branch_above_pocket" };
                path.truncate(i + 1);
                return Some(path);
            }
            // The unsuccessful preview may have proposed a shorter
            // flight. Never charge it, retain it, or move along it.
            preview.columns.truncate(self.columns.len());
            preview.legs = self.legs;
            preview.flight_start = self.flight_start;
        }
        None
    }

    pub(super) fn leg(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
        heading: u32,
    ) -> Option<Vec<Move>> {
        self.attempted = Some((s.feet(), s.tick));
        self.lookout = None;
        if let Some(walk) = self.cave_walk(s, w, stage, trail) {
            return Some(walk);
        }
        if self.done && self.look.active() {
            return None;
        }
        let direct = self.direct(s, w, stage, trail, heading);
        if direct.is_none() && matches!(self.decision, "leg_budget" | "no_safe_flight")
            && let Some(back) = self.gallery_return(s, w, stage, trail)
        {
            return Some(back);
        }
        if direct.is_none() && matches!(self.decision, "no_safe_flight" | "threat") && self.done {
            return self.branch(s, w, stage, trail, heading);
        }
        if self.decision == "no_return" {
            if let Some(moves) = self.revisit_stair(s,w,stage,trail,heading) {
                return Some(moves);
            }
        } else {
            self.failed_steps = None;
        }
        let start = s.feet();
        if direct.is_some()
            || !self.untried()
            || self.relocated()
            || self.approached_shaft
            || !(BANK_Y + 1..=0).contains(&start.y)
            || !authorized(stage)
            || stage.get("lakeSearchLegs").is_some()
            || self.shaft_checks.len() >= SHAFT_CHECKS
            || !deep_meal::equipped_with_return(s, 0, PILLAR)
            || deep_meal::reserve(s) < 8
            || s.using_item
            || s.damage_taken > 0.
            || !super::return_path::safe(s, w, start)
        {
            return direct;
        }
        // Mining diamonds moves the player sideways from the actual shaft.
        // Check one recorded base within four reversible dry steps. Preview
        // the complete shaft proof and first flight, but commit no cuts
        // until we have arrived and checked both again.
        use std::collections::{BTreeSet, VecDeque};
        let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
        let mut seen = BTreeSet::from([start]);
        while let Some((from, path)) = queue.pop_front() {
            for (dx, dz) in AXES {
                let to = from.offset(dx, 0, dz);
                if !seen.insert(to) {
                    continue;
                }
                let Some(m) = super::return_path::dry_step(s, w, from, to, MoveKind::Traverse)
                else {
                    continue;
                };
                if super::return_path::dry_step(s, w, to, from, MoveKind::Traverse).is_none() {
                    continue;
                }
                let mut moves = path.clone();
                moves.push(m);
                if !self.shaft_checks.contains(&to) && Self::shaft_floor(w, to, trail) {
                    self.approached_shaft = true;
                    let mut arrival = s.clone();
                    arrival.pos = to.bottom_center();
                    let mut preview = Self::default();
                    preview.direct(&arrival, w, stage, trail, heading)?;
                    if !preview.shaft {
                        return None;
                    }
                    self.rejoining = true;
                    self.decision = "revisit_shaft";
                    return Some(moves);
                }
                if moves.len() < 4 {
                    queue.push_back((to, moves));
                }
            }
        }
        None
    }

    // A higher mine departure can leave room for part of the long
    // gallery. Reserve the original stair and exit, including the mouth,
    // before counting whole flights. This is a ceiling only: gallery_spine
    // still checks every witnessed step and remaining capacity on each leg.
    fn gallery_limit(&self) -> u32 {
        let Some(origin) = self.columns.first() else { return FLAT_LEGS; };
        if origin.y <= BANK_Y { return FLAT_LEGS; }
        let reserved = 1 + self.exit_len.max(2) + origin.y.abs_diff(BANK_Y) as usize;
        let slots = super::return_path::CAPACITY.saturating_sub(reserved);
        (self.first_gallery + slots as u32 / FLIGHT as u32)
            .clamp(FLAT_LEGS, deep_meal::LONG_GALLERY)
    }

    // When the first bore ends early, the ordinary exit already walks
    // back to the stair. Stop at that exact junction once. This walk
    // grants no edits, no new flight allowance and no hint about which
    // way to dig. The next grounded observation rechecks the shortened
    // live tape, gear and visible bank before choosing another heading.
    fn gallery_return(
        &mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json, trail: &ReturnPath,
    ) -> Option<Vec<Move>> {
        if !self.done || self.first_gallery != 0 || self.rejoining || self.rejoins >= 2
            || self.mouth.is_some() || self.shaft || self.flat < FLAT_LEGS
            || !authorized(stage) || stage.b("fastStart") != Some(true)
            || stage.get("lakeSearchLegs").is_some() || self.end != Some(s.feet())
            || self.columns.last() != self.end.as_ref() || s.damage_taken > 0. || s.using_item
            || !deep_meal::gallery_ready(s, self.flat)
        {
            return None;
        }
        let origin = *self.columns.first()?;
        let descent = (origin.y - BANK_Y).max(0) as u32;
        if descent == 0 || self.legs >= descent.div_ceil(FLIGHT as u32).max(12) + deep_meal::LONG_GALLERY {
            return None;
        }
        let departure = self.columns.get(..=self.exit_len)?;
        if !trail.gallery_spine(s, w, departure, 0, self.witnessed_exit) { return None; }
        let mut path = trail.route(s, w)?;
        let steps = path.iter().take_while(|m| m.kind == MoveKind::Traverse).count();
        if steps == 0 || steps > (self.flat * FLIGHT as u32) as usize
            || path.get(steps)?.kind != MoveKind::Ascend
            || self.columns.len() <= self.exit_len + 1 + steps
        {
            return None;
        }
        path.truncate(steps);
        for (m, pair) in path.iter().zip(self.columns.windows(2).rev()) {
            if m.from != pair[1] || m.to != pair[0] || m.to.y != BANK_Y
                || !m.breaks.is_empty() || m.place.is_some() || !trail.recorded(m.to)
                || !trail.recorded(m.from)
            {
                return None;
            }
        }
        // Keep all old columns excluded. Only the active return tape
        // shortens when the player actually walks back over each tread.
        self.end = Some(path.last()?.to);
        self.first_gallery = self.flat;
        self.rejoins += 1;
        self.rejoining = true;
        self.done = false;
        self.decision = "return_gallery_junction";
        Some(path)
    }

    fn gallery_preview(&self, after: &Snapshot, w: &dyn BlockView, stage: &Json, trail: &ReturnPath) -> bool {
        if self.done || self.rejoining || self.mouth.is_some()
            || self.end != Some(after.feet()) || self.flat < FLAT_LEGS
            || self.flat >= self.gallery_limit() || stage.get("lakeSearchLegs").is_some()
            || !authorized(stage) || !deep_meal::gallery_ready(after, self.flat)
        {
            return false;
        }
        let mut test = self.clone();
        test.direct(after, w, stage, trail, 0).is_some_and(|moves|
            test.decision == "gallery" && !moves.is_empty())
    }

    fn descent_preview(
        &self, after: &Snapshot, w: &dyn BlockView, stage: &Json, trail: &ReturnPath, heading: u32,
    ) -> Option<Vec<Move>> {
        if self.done || self.rejoining || self.legs == 0 || self.flat != 0
            || self.end != Some(after.feet()) || after.feet().y <= BANK_Y
            || stage.get("lakeSearchLegs").is_some() || !authorized(stage)
        {
            return None;
        }
        let mut test = self.clone();
        let steps = test.direct(after, w, stage, trail, heading)?;
        (test.decision == "descend").then_some(steps)
    }

    // Between flights a single free slot is enough only if every
    // forthcoming drop fits its existing stack. Preview the actual cuts
    // before spending surplus. No route or permission is granted here.
    fn descent_room(
        &self, after: &Snapshot, w: &dyn BlockView, stage: &Json, trail: &ReturnPath, heading: u32,
    ) -> bool {
        let Some(steps) = self.descent_preview(after, w, stage, trail, heading) else {
            return false;
        };
        let mut room = std::collections::BTreeMap::<String, u32>::new();
        for p in steps.iter().flat_map(|m| &m.breaks) {
            let Some(b) = w.block(*p) else { return false; };
            let id = match b.id.as_str() {
                "stone" => "cobblestone",
                "deepslate" => "cobbled_deepslate",
                "dirt" | "tuff" | "granite" | "andesite" | "diorite" => b.id.as_str(),
                _ => return false,
            };
            let left = room.entry(id.to_owned()).or_insert_with(|| {
                after.inventory.iter().take(36).flatten()
                    .filter(|it| it.plain_stack && it.short() == id)
                    .map(|it| 64u32.saturating_sub(it.count)).sum()
            });
            if *left == 0 { return true; }
            *left -= 1;
        }
        false
    }

    fn direct(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
        heading: u32,
    ) -> Option<Vec<Move>> {
        self.decision = "spent";
        if self.done {
            return None;
        }
        let start = s.feet();
        // A replacement is surface-only. Passing under an overhang after
        // the last survey must not bypass its new-mouth and meal checks.
        let uncovered = self.legs == 0 && !deep_meal::mine_cover(w, start);
        let shaft_floor = uncovered && Self::shaft_floor(w,start,trail);
        let opening = self.legs == 0 && (self.relocated() || uncovered && !shaft_floor);
        if opening {
            self.decision = if start.y < 48 {
                "no_mine_cover"
            } else if start.y > MAX_MOUTH {
                "high_mouth"
            } else if self.misses.len() < MISSES {
                "bank_budget"
            } else if !authorized(stage) || stage.get("lakeSearchLegs").is_some() {
                "permission"
            } else if !deep_meal::equipped(s, 0) {
                "not_equipped"
            } else if deep_meal::reserve(s) < 8 {
                "rations"
            } else {
                "unsafe_mouth"
            };
            if !(48..=MAX_MOUTH).contains(&start.y)
                || !self.surface_ready(s, stage)
                || w.min_y() > BANK_Y - 2
                || !super::return_path::safe(s, w, start)
                || !(0..=6).all(|y| w.block(start.offset(0, y, 0)).is_some_and(|b| b.is_air()))
                || !w.block(start.down()).is_some_and(|b| {
                    b.full()
                        && !b.unsafe_floor
                        && !b.falls
                        && matches!(
                            b.id.as_str(),
                            "stone"
                                | "grass_block"
                                | "dirt"
                                | "coarse_dirt"
                                | "granite"
                                | "andesite"
                                | "diorite"
                        )
                })
            {
                return None;
            }
            self.mouth = Some(start);
            self.columns.push(start);
        }
        let surface = self.mouth.is_some();
        let limit = if surface {
            (super::return_path::PROBE_CAPACITY as u32).div_ceil(FLIGHT as u32) + 4
        } else {
            // Size the one-shot budget from the original departure. Do not
            // renew it at each handoff or let the estimate shrink on descent.
            let origin = self.columns.first().copied().unwrap_or(start);
            ((origin.y - BANK_Y).max(0) as u32)
                .div_ceil(FLIGHT as u32)
                .max(12)
        };
        let gallery_limit = self.gallery_limit();
        let extend = self.flat >= FLAT_LEGS
            && !surface
            && self.end == Some(start)
            && stage.get("lakeSearchLegs").is_none()
            && self.flat < gallery_limit
            && deep_meal::gallery_ready(s, self.flat);
        let budget = if extend {
            gallery_limit
        } else {
            FLAT_LEGS
        };
        let denied = if self.legs >= limit + budget || self.flat >= budget {
            "leg_budget"
        } else if w.min_y() > BANK_Y - 2 {
            "world_floor"
        } else if !authorized(stage) {
            "permission"
        } else if s.food < 18 {
            "hunger"
        } else if s.health < 18. || s.damage_taken > 0. {
            "damage"
        } else if !s.on_ground || s.using_item || s.screen_open || s.menu.is_some() {
            "busy"
        } else if !extend && !deep_meal::equipped(s, self.flat) {
            if s.count("water_bucket") == 0 {
                "no_water"
            } else if s.count("obsidian") == 0 && s.inventory.iter().take(36).all(Option::is_some) {
                "full_pack"
            } else if s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 144.
            }) {
                "threat"
            } else {
                "gear_or_state"
            }
        } else if deep_meal::reserve(s) < 8 {
            "rations"
        } else {
            ""
        };
        if !denied.is_empty() {
            self.decision = denied;
            self.done = self.legs > 0;
            return None;
        }
        // Only an interrupted committed flight spends the probe. A blocked
        // exit at the foot of the ore shaft must not disqualify the next
        // dry landing, or the first fully verified stair found later.
        self.done = self.legs > 0;
        if self.end.is_some_and(|end| end != start) {
            self.decision = "interrupted";
            let walk = self.resume(s, w, trail)?;
            if !walk.is_empty() {
                self.done = false;
                self.decision = "rejoin";
                return Some(walk);
            }
        }
        self.rejoining = false;
        if !opening {
            self.decision = "no_return";
            if extend {
                let remaining = (gallery_limit - self.flat) as usize * FLIGHT as usize;
                let departure = self.columns.get(..=self.exit_len)?;
                let recorded = if self.shaft {
                    trail.shaft_spine(s, &self.columns, remaining)
                } else {
                    trail.gallery_spine(s, w, departure, remaining, self.witnessed_exit)
                };
                if !recorded { return None; }
            }
            let exit = trail
                .route(s, w)
                .or_else(|| super::return_path::branch_ascent(s, w, &[]));
            let rising = !shaft_floor && exit
                .as_ref()
                .is_some_and(|moves| moves.last().is_some_and(|m| m.to.y > start.y));
            if self.legs > 0 {
                if !rising || self.shaft && !self.shaft_return(s, w, stage) {
                    return None;
                }
            } else {
                if !rising && !self.shaft_return(s, w, stage) {
                    return None;
                }
                self.shaft = !rising;
                let exit = exit.filter(|_| rising).unwrap_or_default();
                // Keep both the existing ascent and all planned new treads
                // inside the same observed return trail.
                let survey = (FLAT_LEGS as i32 * FLIGHT) as usize;
                self.decision = "trail_capacity";
                if (start.y - BANK_Y) as usize + exit.len() + survey >= super::return_path::CAPACITY
                {
                    return None;
                }
                self.columns.push(start);
                self.exit_len = exit.len();
                self.columns.extend(exit.iter().map(|m| m.to));
            }
        }
        let cost = |b: &BlockInfo| inventory::route_break_ticks(s, b);
        let mut ctx = PathContext::new(w, &cost);
        ctx.allow_place = false;
        ctx.allow_water = false;
        let descending = start.y > BANK_Y;
        let length = if descending {
            FLIGHT.min(start.y - BANK_Y)
        } else {
            FLIGHT
        };
        let preview = if opening { OPENING_DEPTH } else { length };
        // Preview the second flight on every uncapped descent. A four-step
        // bore into a pocket otherwise beats a continuing stair as soon as
        // the first heading clears. Never store the preview as executed
        // treads: the next handoff must validate the terrain again.
        let look_ahead = !opening && stage.get("lakeSearchLegs").is_none();
        let deep = look_ahead && start.y <= -32;
        let onward = if look_ahead && descending {
            (2 * FLIGHT).min(start.y - BANK_Y)
        } else {
            preview
        };
        let mut best = Vec::new();
        let mut best_rank = (None, 0);
        // Keep a successful heading across campaign handoffs. Turning on
        // every four-step segment soon runs the probe into its own stair.
        let bearing = self
            .columns
            .windows(2)
            .last()
            // The initial columns may describe the existing exit stair.
            // Only reuse the bearing of a flight we actually completed.
            // This also covers underground probes with a stair return.
            .filter(|pair| self.legs > 0 && pair[1] == start)
            .and_then(|pair| {
                AXES.iter()
                    .position(|&(x, z)| pair[0].x + x == start.x && pair[0].z + z == start.z)
            })
            .unwrap_or(heading as usize);
        for k in 0..4 {
            let (dx, dz) = AXES[(bearing + k) % 4];
            // Rank only air chambers within the remaining funded cuts.
            // A hint is worthless unless the ordinary dry-cut checks below
            // succeed for *every* intervening step. Only commit this flight.
            let hint = if deep && !descending {
                let left = (budget - self.flat).min(limit + budget - self.legs).min(FLAT_LEGS);
                cave::gallery_hint(w, start, dx, dz, FLIGHT * left as i32)
            } else if deep && start.y - length == BANK_Y
                && cave::window(w, start.offset(dx * length, -length, dz * length), dx, dz)
            {
                Some((length, (dx, dz)))
            } else {
                None
            };
            let window = hint.map(|(n, _)| n);
            // An equally long blind bore cannot beat the current bearing.
            if window.is_none() && best_rank.1 == onward {
                continue;
            }
            let mut moves = Vec::new();
            let mut from = start;
            for i in 0..onward.max(window.unwrap_or(0)) {
                let (x, z) = if i >= FLIGHT {
                    hint.map_or((dx, dz), |(_, axis)| axis)
                } else {
                    (dx, dz)
                };
                let to = from.offset(x, if descending { -1 } else { 0 }, z);
                if self.columns.iter().any(|p| p.x == to.x && p.z == to.z)
                    || self.old_site(to, OLD_TUNNEL)
                    || !w.block(to.down()).is_some_and(|b| {
                        b.full()
                            && b.standable()
                            && !b.unsafe_floor
                            && !b.avoid_break
                            && !b.falls
                            && !b.climbable
                            && b.fluid == Fluid::None
                    })
                    || s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.targeting_me || e.fuse_lit)
                            // Match deep_meal::equipped at the actual foot
                            // position. Every tread can become a handoff
                            // if the next cut is blocked or interrupted.
                            && e.pos.distance_sqr(to.bottom_center()) <= 144.
                    })
                {
                    break;
                }
                let Some(breaks) = cuts(&ctx, w, to, descending, self.mouth) else {
                    break;
                };
                moves.push(Move {
                    from,
                    to,
                    breaks,
                    place: None,
                    sprint: false,
                    kind: if descending {
                        MoveKind::Descend
                    } else {
                        MoveKind::Traverse
                    },
                    cost: cost::WALK_ONE_BLOCK + if descending { cost::fall_ticks(1.) } else { 0. },
                });
                from = to;
            }
            // Already-open aisles belong to cave_walk. Do not charge a
            // separate one-step flight for each cell of the same chamber.
            let reached = window.filter(|&n| {
                n <= moves.len() as i32 && moves[..n as usize].iter().any(|m| !m.breaks.is_empty())
            });
            let rank = (
                reached.map(std::cmp::Reverse),
                (moves.len() as i32).min(onward),
            );
            if rank > best_rank {
                if let Some(n) = reached {
                    // Stop at the first lookout. A lateral aperture can
                    // disappear again before the normal four-step stop.
                    moves.truncate(n as usize);
                }
                best = moves;
                best_rank = rank;
            }
            if (!deep || descending && start.y - length > BANK_Y)
                && best.len() == onward as usize
            {
                break;
            }
        }
        self.decision = "no_safe_flight";
        if opening && best.len() < preview as usize {
            // No safe continuation. Spend no cuts here and try a different
            // area instead of retrying this mouth after every handoff.
            self.mouth = None;
            self.columns.clear();
            self.rejected.push(start);
            self.done = self.rejected.len() >= 8;
            return None;
        }
        if best.is_empty() && self.legs == 0 {
            self.columns.clear();
            self.shaft = false;
            return None;
        }
        self.lookout = best_rank.0.and_then(|_| best.last().map(|m| m.to));
        best.truncate(length as usize);
        self.end = Some(best.last()?.to);
        self.starting_obsidian = s.count("obsidian");
        self.flight_start = self.columns.len();
        self.columns.extend(best.iter().map(|m| m.to));
        self.legs += 1;
        if !descending {
            self.flat += 1;
        }
        self.done = false;
        self.decision = if descending { "descend" } else { "gallery" };
        Some(best)
    }
}

// Ordinary dirt also forms lenses inside solid rock. Keep this distinct
// from the shallow soil exception: allow only the two lower cells of a
// descending cut, with intact natural rock over the *entire* opening and
// stable material on every face before mining. Never cut a gallery roof.
fn buried_dirt(w: &dyn BlockView, p: BlockPos, to: BlockPos) -> bool {
    let sealed = |q: BlockPos, rock_only: bool| {
        w.block(q).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.falls
                && !b.dangerous
                && !b.avoid_break
                && b.fluid == Fluid::None
                && (matches!(
                    b.id.as_str(),
                    "stone" | "deepslate" | "andesite" | "diorite" | "granite" | "tuff"
                ) || !rock_only && b.id == "dirt")
        })
    };
    p.y < to.y + 2
        && sealed(to.offset(0, 3, 0), true)
        && sealed(to.offset(0, 2, 0), true)
        && sealed(p.up(), false)
        && sealed(p.down(), false)
        && AXES.iter().all(|&(x, z)| sealed(p.offset(x, 0, z), false))
}

fn cuts(
    ctx: &PathContext<'_>,
    w: &dyn BlockView,
    to: BlockPos,
    descending: bool,
    mouth: Option<BlockPos>,
) -> Option<Vec<BlockPos>> {
    let mut breaks = Vec::new();
    for p in [to.up().up(), to.up(), to]
        .into_iter()
        .skip(usize::from(!descending))
    {
        let b = w.block(p)?;
        if b.fluid != Fluid::None
            || b.dangerous
            || b.climbable
            || b.falls
            || ctx.clear_cost(p) >= cost::INF
            || AXES.iter().any(|&(dx, dz)| {
                w.block(p.offset(dx, 0, dz))
                    .is_none_or(|n| n.fluid != Fluid::None || n.dangerous)
            })
        {
            return None;
        }
        if b.is_air() {
            continue;
        }
        let collar = mouth.is_some_and(|m| p.y >= m.y - 4 && p.y <= m.y && m.dist_sqr(p) <= 32);
        // Hills can carry a deeper soil layer. Keep the original exposed
        // collar narrow; below it only accept buried, solid ordinary dirt.
        let soil = collar && matches!(b.id.as_str(), "grass_block" | "dirt" | "coarse_dirt")
            || matches!(b.id.as_str(), "dirt" | "coarse_dirt")
                && mouth.is_some_and(|m| {
                    p.y >= m.y - OPENING_DEPTH
                        && p.y < m.y
                        && m.dist_sqr(p) <= 2 * i64::from(OPENING_DEPTH).pow(2)
                })
                && w.block(p.up()).is_some_and(|roof| {
                    roof.full()
                        && roof.standable()
                        && !roof.falls
                        && !roof.avoid_break
                        && roof.fluid == Fluid::None
                });
        let soil = soil || descending && b.id == "dirt" && buried_dirt(w, p, to);
        let exposed = w.block(p.up())?.is_air() && w.block(p.up().up())?.is_air();
        if b.avoid_break
            || (!soil
                && !matches!(
                    b.id.as_str(),
                    "stone" | "deepslate" | "tuff" | "granite" | "diorite" | "andesite"
                ))
            || (exposed
                && !(collar
                    && (3..=7).all(|dy| {
                        w.block(p.offset(0, dy, 0))
                            .is_some_and(|roof| roof.is_air())
                    })))
        {
            return None;
        } // never remove an existing open gallery's support
        breaks.push(p);
    }
    Some(breaks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn mine() -> (Snapshot, GridWorld, ReturnPath, Json) {
        mine_at(-12)
    }

    fn mine_at(y: i32) -> (Snapshot, GridWorld, ReturnPath, Json) {
        let f = BlockPos::new(0, y, 0);
        let mut sim = Sim::new(GridWorld::flat(), f.bottom_center());
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "cooked_chicken", 1);
        sim.give(3, "cooked_mutton", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut trail = ReturnPath::default();
        for n in (0..=6).rev() {
            let p = f.offset(-n, n, 0);
            for q in [p, p.up(), p.up().up()] {
                sim.world.set(q, "air");
            }
            s.pos = p.bottom_center();
            s.tick += 1;
            trail.observe(&s, &sim.world, true);
        }
        (
            s,
            sim.world,
            trail,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }

    fn surface(y: i32) -> (Snapshot, GridWorld, Probe, Json) {
        let (mut s, _, _, stage) = mine();
        let mut w = GridWorld::flat();
        w.ground = y;
        s.pos = BlockPos::new(0, y, 0).bottom_center();
        let mut probe = Probe::default();
        for i in 0..MISSES {
            probe.missed_bank(s.feet().offset(-8 * (i as i32 + 1), 0, 0));
        }
        (s, w, probe, stage)
    }

    #[test]
    fn opening_meal_requires_real_misses_safe_stair_and_fresh_hunger_receipt() {
        let (mut s, w, mut probe, stage) = surface(64);
        s.food = 17;
        s.inventory[3] = Some(crate::snapshot::Item::new("cooked_beef", 1));
        let trail = ReturnPath::default();
        let missed = probe.misses.pop().unwrap();
        assert_eq!(probe.opening_meal(&s, &w, &stage, 0), None);
        probe.missed_bank(missed);
        let mut unsafe_bank = w.clone();
        unsafe_bank.set(s.feet().down(), "sand");
        assert_eq!(probe.opening_meal(&s, &unsafe_bank, &stage, 0), None);
        for flag in ["freshWorld", "allowBreak", "allowPlace", "surveyLakes", "explore"] {
            assert_eq!(probe.opening_meal(&s, &w, &stage.clone().with(flag, false), 0), None);
        }
        assert_eq!(probe.opening_meal(&s, &w, &stage, 0), Some(2));
        assert_eq!(probe.opening_meal(&s, &w, &stage, 0), None);
        assert!(probe.untried());
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        s.food = 20;
        s.inventory[2] = None;
        assert_eq!(deep_meal::reserve(&s), 8);
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_some());
    }

    #[test]
    fn berry_bank_requires_a_real_meal_and_enough_food_after_departure() {
        for (id,count,food,ready) in [
            ("sweet_berries",6,16,true), ("sweet_berries",4,16,false),
            ("melon_slice",5,16,true), ("sweet_berries",6,15,false),
            ("carrot",4,15,true), ("spider_eye",6,16,false), ("chicken",6,16,false),
        ] {
            let (mut s,w,mut probe,stage) = surface(64);
            s.food = food;
            s.inventory[2] = Some(crate::snapshot::Item::new(id,count));
            s.inventory[3] = None;
            assert_eq!(probe.opening_meal(&s,&w,&stage,0).is_some(),ready,"{id} {count} {food}");
            assert!(!probe.surface_ready(&s,&stage));
            if ready {
                let meal = s.inventory[2].as_mut().unwrap();
                meal.count -= 1;
                s.food += meal.nutrition;
                assert!(probe.surface_ready(&s,&stage));
            }
        }
    }

    #[test]
    fn surface_cooking_needs_twelve_distinct_misses_and_actual_ration_debt() {
        for y in [64, MAX_MOUTH + 1] {
            let (mut s, _, mut probe, stage) = surface(y);
            assert!(!probe.needs_surface_meal(&s, &stage));
            s.inventory[3] = None;
            assert!(!probe.surface_ready(&s, &stage));
            assert!(probe.needs_surface_meal(&s, &stage));
            for a in [
                stage.clone().with("allowBreak", false),
                stage.clone().with("surveyLakes", false),
                stage.clone().with("lakeSearchLegs", 12),
                stage.clone().with("explore", false),
            ] {
                assert!(!probe.needs_surface_meal(&s, &a));
            }
            probe.misses.pop();
            assert!(!probe.needs_surface_meal(&s, &stage));
            probe.missed_bank(s.feet());
            probe.legs = 1;
            assert!(!probe.needs_surface_meal(&s, &stage));
        }
    }

    #[test]
    fn surface_bank_counter_ignores_retries_and_preserves_the_probe_until_funded() {
        let (mut s, w, _, stage) = surface(64);
        let mut p = Probe::default();
        let trail = ReturnPath::default();
        for i in 0..20 {
            p.missed_bank(s.feet().offset(i % 6, 0, 0));
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
            assert!(p.untried());
        }
        assert_eq!(p.misses(), 1);
        for i in 1..MISSES {
            p.missed_bank(s.feet().offset(8 * i as i32, 0, 0));
        }
        for bad in [
            stage.clone().with("lakeSearchLegs", 0),
            stage.clone().with("allowBreak", false),
            stage.clone().with("surveyLakes", false),
            stage.clone().with("freshWorld", false),
        ] {
            assert!(p.leg(&s, &w, &bad, &trail, 0).is_none());
        }
        s.food = 17;
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        s.food = 20;
        s.inventory[0].as_mut().unwrap().damage = 1300;
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        s.inventory[0].as_mut().unwrap().damage = 0;
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_some());
    }

    #[test]
    fn spent_gallery_rearms_after_hunt_only_on_a_new_ridge_with_a_cooked_receipt() {
        use crate::{agent::EventStore, snapshot::Item};
        let (mut s, w, _, stage) = surface(102);
        let mut p = Probe {
            done: true,
            columns: vec![s.feet().offset(0, -108, 0), s.feet().offset(0, -156, 0)],
            legs: 17,
            flat: FLAT_LEGS,
            ..Default::default()
        };
        // The original cut stair ended in a pillar. Surveys over it do
        // not entitle a well-fed player to repeat a sealed descent.
        for i in 0..MISSES {
            s.tick += 130;
            p.survey(&s, &w, &stage);
            assert!(p.fresh_banks.is_empty());
            s.pos = s
                .feet()
                .offset(0, 0, if i % 2 == 0 { 8 } else { -8 })
                .bottom_center();
        }
        for i in 0..MISSES {
            s.pos = BlockPos::new(64 + i as i32 * 12, 102, 0).bottom_center();
            s.tick += 130;
            p.survey(&s, &w, &stage);
        }
        assert!(p.relocated() && p.untried());
        // A single plank and two free slots. No room to require a new
        // log conversion. The second iron pick covers the handle reserve.
        for (i, (id, count)) in [
            ("diamond_pickaxe", 1),
            ("water_bucket", 1),
            ("iron_chestplate", 1),
            ("iron_leggings", 1),
            ("iron_boots", 1),
            ("iron_helmet", 1),
            ("stone_axe", 1),
            ("shield", 1),
            ("furnace", 1),
            ("mutton", 2),
            ("cherry_planks", 1),
            ("cherry_log", 3),
            ("bucket", 1),
            ("crafting_table", 1),
            ("flint_and_steel", 1),
            ("cooked_mutton", 1),
            ("iron_pickaxe", 1),
            ("leaf_litter", 1),
            ("gravel", 13),
            ("leather", 1),
            ("raw_copper", 12),
            ("dirt", 55),
            ("dirt", 11),
            ("andesite", 25),
            ("diorite", 50),
            ("granite", 63),
            ("cobbled_deepslate", 64),
            ("cobbled_deepslate", 64),
            ("cobbled_deepslate", 64),
            ("cobbled_deepslate", 3),
            ("cobblestone", 64),
            ("cobblestone", 64),
            ("cobblestone", 64),
            ("cobblestone", 61),
        ]
        .into_iter()
        .enumerate()
        {
            s.inventory[i] = Some(Item::new(id, count));
        }
        s.inventory[16].as_mut().unwrap().damage = 115;
        s.inventory[0].as_mut().unwrap().damage = 286;
        assert!(p.needs_surface_meal(&s, &stage));
        let args = stage
            .clone()
            .with("goal", "dragon")
            .with("creditsRun", true)
            .with("prepareSurfaceProbe", true)
            .with("prepareDeepMeal", true)
            .with("surveyLakes", false)
            .with("pinnedGather", true)
            .with("allowBreak", true)
            .with("allowPlace", true);
        let plan = crate::progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
        let next = plan.get("next").unwrap();
        assert_eq!(next.b("portalMeal"), Some(true), "{next}");
        let job = next.get("arguments").unwrap();
        assert_eq!(job.s("output"), Some("minecraft:cooked_mutton"));
        assert_eq!(job.i("count"), Some(1));
        let mut trail = ReturnPath::default();
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(p.decision, "rations");
        s.inventory[9].as_mut().unwrap().count -= 1;
        s.inventory[10] = None;
        s.inventory[15].as_mut().unwrap().count += 1;
        assert!(!p.needs_surface_meal(&s, &stage));
        let origin = s.feet();
        let flight = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert!(p.opening_at(origin));
        let mut w = w;
        trail.observe(&s, &w, true);
        trail.reserve_probe(origin);
        for m in flight {
            land(&mut s, &mut w, &mut trail, &m);
        }
        assert_eq!(trail.route(&s, &w).unwrap().last().unwrap().to, origin);
    }

    #[test]
    fn each_replacement_requires_fresh_surface_surveys_away_from_every_spent_stair() {
        let (mut s, mut w, mut p, stage) = surface(64);
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        for _ in 0..29 {
            for m in p.leg(&s, &w, &stage, &trail, 0).unwrap() {
                land(&mut s, &mut w, &mut trail, &m);
            }
        }
        assert_eq!(p.total_legs(), 29);
        let saved = s.inventory.clone();
        for slot in 4..36 {
            s.inventory[slot] = saved[0].clone();
        }
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert!(p.done);
        s.inventory = saved;
        // Even a surface landing far from the old mouth can sit right
        // above a spent gallery. Polling here never authorizes a new probe.
        for x in (0..120).step_by(8) {
            s.pos = BlockPos::new(x, 64, 10).bottom_center();
            s.tick += 120;
            p.survey(&s, &w, &stage);
        }
        assert!(p.fresh_banks.is_empty());
        s.pos = BlockPos::new(100, 64, 60).bottom_center();
        for _ in 0..24 {
            p.survey(&s, &w, &stage);
        }
        assert_eq!(p.fresh_banks.len(), 1);
        for i in 1..=MISSES {
            s.pos = BlockPos::new(100 - 8 * i as i32, 64, 60).bottom_center();
            s.tick += 50;
            p.survey(&s, &w, &stage);
        }
        assert_eq!(p.fresh_banks.len(), MISSES - 1);
        assert!(!p.relocated());
        s.tick += RELOCATE_TICKS;
        for blocked in ["allowBreak", "allowPlace", "explore", "freshWorld", "surveyLakes"] {
            p.survey(&s, &w, &stage.clone().with(blocked, false));
        }
        p.survey(&s, &w, &stage.clone().with("lakeSearchLegs", 100));
        assert!(!p.relocated());
        p.survey(&s, &w, &stage);
        assert!(p.relocated() && p.untried());
        assert_eq!(p.total_legs(), 29);
        let fresh = s.pos;
        // Nor can a cave, the old lip or a hungry handoff spend this ticket.
        for pos in [BlockPos::new(0, 64, 0), BlockPos::new(0, -10, 60)] {
            s.pos = pos.bottom_center();
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        }
        s.pos = fresh;
        s.inventory[3] = None;
        assert!(p.needs_surface_meal(&s, &stage));
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        s.inventory[3] = s.inventory[2].clone();
        let start = s.feet();
        let moves = p.leg(&s, &w, &stage, &trail, 3).unwrap();
        assert!(p.opening_at(start));
        trail.observe(&s, &w, true);
        trail.reserve_probe(start);
        for m in moves {
            land(&mut s, &mut w, &mut trail, &m);
        }
        assert!(trail.from_surface_probe());
        assert_eq!(trail.route(&s, &w).unwrap().last().unwrap().to, start);
        // Head straight toward the retired tunnel. Turn before re-entering
        // its exclusion zone and keep a verified reverse route on every leg.
        while let Some(moves) = p.leg(&s, &w, &stage, &trail, 3) {
            for m in moves {
                assert!(p.retired_columns.values().flatten().all(|&q| {
                    super::super::horizontal_dist_sqr(q, m.to) >= OLD_TUNNEL
                }));
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert!(trail.route(&s, &w).is_some());
        }
        assert_eq!(s.feet().y, BANK_Y);
        let spent = p.total_legs();
        assert!(spent > 29);
        for i in 0..MISSES {
            s.pos = BlockPos::new(i as i32 * 10, 64, 200).bottom_center();
            s.tick += 150;
            p.survey(&s, &w, &stage);
            if i + 1 < MISSES {
                assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
            }
        }
        assert_eq!(p.total_legs(), spent);
        assert_eq!(p.relocations, 2);
        assert!(p.untried());
        let third = s.pos;
        for old in [BlockPos::new(0, 64, 0), start] {
            s.pos = old.bottom_center();
            assert!(p.old_site(old, NEW_MOUTH));
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        }
        s.pos = third;
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_some());
        assert_eq!(p.total_legs(), spent + 1);
    }

    #[test]
    fn a_hungry_long_survey_rearms_but_never_authorizes_a_hungry_cut() {
        let (mut s, w, mut p, stage) = surface(64);
        let trail = ReturnPath::default();
        let previous = s.feet();
        p.columns.push(previous);
        p.legs = 5;
        p.done = true;
        s.food = 16;
        for i in 0..MISSES {
            s.tick += 60;
            s.pos = previous.offset(-120, 0, -16 * (i as i32)).bottom_center();
            p.survey(&s, &w, &stage);
        }
        assert!(p.untried() && p.relocated());
        assert_eq!(p.total_legs(), 5);
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        s.food = 20;
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_some());
        assert_eq!(p.total_legs(), 6);
    }

    #[test]
    fn eight_rejected_mouths_require_a_new_region_without_counting_a_fake_flight() {
        let (mut s, mut w, mut p, stage) = surface(64);
        let trail = ReturnPath::default();
        for i in 0..8 {
            s.pos = BlockPos::new(16 * i, 64, 0).bottom_center();
            for (x, z) in AXES {
                w.set(s.feet().offset(x, -2, z), "lava");
            }
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        }
        assert!(p.done && p.legs == 0);
        for i in 0..MISSES {
            s.tick += 130;
            s.pos = BlockPos::new(16 * i as i32, 64, 100).bottom_center();
            p.survey(&s, &w, &stage);
        }
        assert!(p.untried() && p.relocated());
        assert!(p.old_site(BlockPos::new(112, 64, 0), NEW_MOUTH));
        assert_eq!(p.total_legs(), 0);
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_some());
    }

    #[test]
    fn surface_probe_crosses_the_soil_once_and_preserves_an_observed_stair() {
        let (mut s, mut w, mut p, stage) = surface(64);
        for x in -5..=5 {
            for z in -5..=5 {
                w.set(BlockPos::new(x, 63, z), "grass_block");
                w.set(BlockPos::new(x, 62, z), "dirt");
            }
        }
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        for n in 0..30 {
            let path = p.leg(&s, &w, &stage, &trail, n).expect("a dry flight");
            for m in path {
                assert_eq!(m.kind, MoveKind::Descend);
                assert!(m.to.x > s.feet().x);
                for cut in m.breaks {
                    assert_ne!(cut, m.from.down());
                    w.set(cut, "air");
                    s.inventory[0].as_mut().unwrap().damage += 1;
                }
                s.pos = m.to.bottom_center();
                s.tick += 15;
                trail.observe(&s, &w, true);
            }
            assert!(trail.route(&s, &w).is_some());
        }
        assert_eq!(s.feet().y, BANK_Y);
        assert_eq!(p.legs, 30);
    }

    #[test]
    fn fifth_flight_crosses_a_buried_lens_and_preserves_the_stair() {
        // S26: at Y53, each new bearing started with dirt at foot level.
        // The next two treads had two layers of dirt under a stone roof.
        for (heading, (dx, dz)) in AXES.into_iter().enumerate() {
            let (mut s, mut w, mut probe, stage) = surface(73);
            let mut trail = ReturnPath::default();
            trail.observe(&s, &w, true);
            for _ in 0..5 {
                let moves = probe.leg(&s, &w, &stage, &trail, heading as u32).unwrap();
                for m in moves {
                    land(&mut s, &mut w, &mut trail, &m);
                }
            }
            let start = s.feet();
            assert_eq!(start.y, 53);
            for (x, z) in AXES {
                if (x, z) == (-dx, -dz) {
                    continue;
                }
                for k in 1..=3 {
                    let q = start.offset(k * x, -k, k * z);
                    w.set(q, "dirt");
                    if k > 1 {
                        w.set(q.up(), "dirt");
                    }
                    if k < 3 {
                        w.set(q.down(), "dirt");
                    }
                }
            }
            let moves = probe.leg(&s, &w, &stage, &trail, heading as u32).unwrap();
            assert_eq!(moves.len(), 4);
            assert_eq!(moves[3].to, start.offset(4 * dx, -4, 4 * dz));
            for m in moves {
                assert!(!m.breaks.contains(&m.from.down()));
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert_eq!(trail.route(&s, &w).unwrap().last().unwrap().to.y, 73);
        }
    }

    #[test]
    fn deep_lens_needs_dry_natural_sides_and_an_intact_rock_cap() {
        let (s, w, _, _) = mine();
        let to = s.feet().offset(1, -1, 0);
        let cost = |b: &BlockInfo| inventory::route_break_ticks(&s, b);
        for hazard in [
            "air",
            "water",
            "lava",
            "gravel",
            "oak_planks",
            "cobblestone",
            "chest",
        ] {
            for q in [to.offset(0, 3, 0), to.offset(0, 0, 1), to.down()] {
                let mut test = w.clone();
                test.set(to, "dirt");
                test.set(q, hazard);
                let ctx = PathContext::new(&test, &cost);
                assert!(
                    cuts(&ctx, &test, to, true, None).is_none(),
                    "{q:?} {hazard}"
                );
            }
        }
    }

    #[test]
    fn rolling_upland_probe_requires_full_tool_budget_and_verified_return() {
        let (mut s,w,mut probe,stage)=surface(94);
        let mut trail=ReturnPath::default();
        trail.observe(&s,&w,true);
        let mut worn=s.clone();
        let tool=worn.inventory.iter_mut().flatten().find(|i|i.short()=="diamond_pickaxe").unwrap();
        tool.damage=tool.max_damage-400;
        assert!(probe.clone().leg(&worn,&w,&stage,&trail,0).is_none());
        let moves=probe.leg(&s,&w,&stage,&trail,0).unwrap();
        assert!(probe.opening_at(s.feet()));
        assert_eq!(moves.len(),FLIGHT as usize);
        s.pos=moves.last().unwrap().to.bottom_center();
        assert!(probe.leg(&s,&w,&stage,&ReturnPath::default(),0).is_none());
    }

    #[test]
    fn highest_surface_probe_preserves_its_mouth_after_the_whole_lateral_budget() {
        let (mut s, mut w, mut p, stage) = surface(MAX_MOUTH);
        let top = s.feet();
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        while let Some(moves) = p.leg(&s, &w, &stage, &trail, 0) {
            if p.opening_at(s.feet()) {
                trail.reserve_probe(s.feet());
            }
            for m in moves {
                land(&mut s, &mut w, &mut trail, &m);
            }
        }
        assert_eq!((s.feet().y, p.flat), (BANK_Y, FLAT_LEGS));
        assert!(trail.from_surface_probe());
        let mut returned = 0;
        while s.feet() != top {
            let path = trail
                .route(&s, &w)
                .expect("must retain the original surface tread");
            assert!(!path.is_empty() && path.len() <= 24);
            let next = path[0].to;
            let support = next.down();
            let saved = w.state(support);
            w.set(support, "water");
            assert!(trail.route(&s, &w).is_none());
            w.set(support, &saved);
            for m in path {
                assert!(m.breaks.is_empty() && m.place.is_none());
                assert_eq!(m.from, s.feet());
                s.pos = m.to.bottom_center();
                s.tick += 10;
                returned += 1;
                assert!(returned <= MAX_MOUTH - BANK_Y + FLAT_LEGS as i32 * FLIGHT);
            }
        }
        assert_eq!(returned, MAX_MOUTH - BANK_Y + FLAT_LEGS as i32 * FLIGHT);
    }

    #[test]
    fn partial_obsidian_skips_a_shallow_dead_end_without_spending_a_probe() {
        let (mut s, mut w, mut p, stage) = surface(64);
        s.inventory[4] = Some(crate::snapshot::Item::new("obsidian", 3));
        let trail = ReturnPath::default();
        let start = s.feet();
        for (x, z) in AXES {
            w.set(start.offset(6 * x, -6, 6 * z), "lava");
        }
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!((p.legs, p.misses(), p.rejected.len()), (0, MISSES, 1));
        assert!(p.untried() && p.columns.is_empty() && p.mouth.is_none());
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(p.rejected.len(), 1);
        s.pos = start.offset(24, 0, 0).bottom_center();
        let moves = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_eq!(moves.len(), FLIGHT as usize);
        assert_eq!(p.columns.len(), 1 + FLIGHT as usize);
        assert_eq!(s.count("obsidian"), 3);
    }

    #[test]
    fn surface_probe_uses_a_covered_soil_seam_to_avoid_a_shallow_dead_end() {
        let (mut s, mut w, mut p, stage) = surface(64);
        let start = s.feet();
        // First bearing looks fine for five steps but runs into a void.
        w.set(start.offset(6, -7, 0), "air");
        for z in 1..=8 {
            for y in -6..0 {
                w.set(start.offset(0, y, z), "dirt");
            }
        }
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        let first = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_eq!(first.last().unwrap().to, start.offset(0, -4, 4));
        for m in first {
            for block in m.breaks {
                w.set(block, "air");
            }
            s.pos = m.to.bottom_center();
            s.tick += 8;
            trail.observe(&s, &w, true);
        }
        let second = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_eq!(second.last().unwrap().to, start.offset(0, -8, 8));
        assert!(second[0].breaks.contains(&start.offset(0, -5, 5)));
    }

    #[test]
    fn loaded_stair_keeps_room_for_both_rock_drops_before_the_next_flight() {
        use crate::{brain::Brain, snapshot::{InvOp, Item}};
        let (mut s, mut w, mut probe, stage) = surface(54);
        let stage = stage.with("discardSurplus", true);
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        for m in probe.leg(&s, &w, &stage, &trail, 0).unwrap() {
            land(&mut s, &mut w, &mut trail, &m);
        }
        let base = s.feet();
        w.set(base.offset(1, -1, 0), "andesite");
        s.inventory[4..35].fill(Some(Item::new("wooden_pickaxe", 1)));
        s.inventory[9..12].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[12] = Some(Item::new("cobblestone", 61));
        s.inventory[13..16].fill(Some(Item::new("cobbled_deepslate", 64)));
        s.inventory[17] = Some(Item::new("andesite", 64));
        s.inventory[18] = Some(Item::new("andesite", 5));
        s.inventory[19] = Some(Item::new("tuff", 36));

        let mut brain = Brain::new("test", "epoch".into());
        brain.call("agent.campaign_start", &stage, &s, &w);
        let campaign = brain.campaign.as_mut().unwrap();
        campaign.trail = trail;
        campaign.deep_lake = probe;
        let args = stage.with("creditsRun", true).with("pinnedGather", true).with("goal", "dragon");
        assert!(brain.pack_supplies(&args, &s, &w));
        (s.yaw, s.pitch) = brain.pending_look.take().unwrap();
        s.millis += 120;
        assert!(brain.pack_supplies(&args, &s, &w));
        assert_eq!(brain.pending_inventory.pop_front(), Some(InvOp::Throw { index: 19, all: true }));
        assert_eq!(brain.campaign.as_ref().unwrap().deep_lake.legs, 1);
    }

    #[test]
    fn surface_probe_rechecks_the_second_flight_when_ground_changes() {
        let (mut s, mut w, mut p, stage) = surface(64);
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        let first = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        for m in first {
            for block in m.breaks {
                w.set(block, "air");
            }
            s.pos = m.to.bottom_center();
            s.tick += 8;
            trail.observe(&s, &w, true);
        }
        for (x, z) in AXES {
            if x != -1 {
                w.set(s.feet().offset(x, -2, z), "lava");
            }
        }
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(p.legs, 1);
    }

    #[test]
    fn no_commit_to_a_flooded_or_unsupported_surface_collar() {
        for hazard in ["water", "lava", "gravel", "air", "chest"] {
            let (s, mut w, mut p, stage) = surface(64);
            for (x, z) in AXES {
                w.set(s.feet().offset(x, -2, z), hazard);
            }
            let trail = ReturnPath::default();
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none(), "{hazard}");
            assert_eq!(p.legs, 0);
            assert_eq!(p.rejected.len(), 1);
            for (x, z) in AXES {
                w.set(s.feet().offset(x, -2, z), "stone");
            }
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        }
    }

    #[test]
    fn spent_bank_leaves_the_gallery_downhill_before_surveying_again() {
        for (dx, dz) in AXES {
            let (mut s, mut w, mut p, stage) = surface(73);
            p.done = true;
            let f = s.feet();
            p.columns = (0..40).map(|n| f.offset(-dz * n, -n, dx * n)).collect();
            for n in 1..=8 {
                for depth in 1..=(n + 1) / 2 {
                    w.set(f.offset(dx * n, -depth, dz * n), "air");
                }
            }
            let route = p.downhill(&s, &w, &stage).unwrap();
            assert_eq!(route.last().unwrap().to, f.offset(8 * dx, -4, 8 * dz));
            assert_eq!(p.decision, "leave_spent_seam");
            assert!(
                route
                    .iter()
                    .all(|m| m.breaks.is_empty() && m.place.is_none())
            );
            assert!(
                p.downhill(&s, &w, &stage).is_none(),
                "do not retry a stalled prefix"
            );
            for m in route.iter().rev() {
                let kind = if m.from.y == m.to.y {
                    MoveKind::Traverse
                } else {
                    MoveKind::Ascend
                };
                assert!(super::super::return_path::dry_step(&s, &w, m.to, m.from, kind).is_some());
            }
            s.pos = route.last().unwrap().to.bottom_center();
            p.survey(&s, &w, &stage);
            assert!(p.fresh_banks.is_empty() && p.done && !p.relocated());
        }
    }

    #[test]
    fn spent_bank_avoids_retired_corridors_and_never_rearms_itself() {
        let (mut s, mut w, mut p, stage) = surface(64);
        let f = s.feet();
        p.done = true;
        p.columns = vec![f];
        // Going east would head back over another spent tunnel.
        p.retired_columns.insert((0, 0), vec![f.offset(8, -50, 0)]);
        for z in [-1, 1] {
            for x in -1..=1 {
                w.set(f.offset(x, 0, z), "stone");
            }
        }
        let capped = stage.clone().with("lakeSearchLegs", 12);
        assert!(p.downhill(&s, &w, &capped).is_none());
        assert!(
            p.downhill(&s, &w, &stage.clone().with("allowBreak", false))
                .is_none()
        );
        s.inventory[3] = None;
        assert!(p.downhill(&s, &w, &stage).is_none());
        s.inventory[3] = s.inventory[2].clone();
        w.set(f.offset(-3, 0, 0), "lava");
        assert!(p.downhill(&s, &w, &stage).is_none());
        w.set(f.offset(-3, 0, 0), "air");
        for n in 1..=6 {
            let route = p.downhill(&s, &w, &stage).unwrap();
            let end = route.last().unwrap().to;
            assert_eq!(end, f.offset(-8 * n, 0, 0));
            s.pos = end.bottom_center();
        }
        assert!(p.downhill(&s, &w, &stage).is_none());
        assert!(p.done && p.fresh_banks.is_empty() && !p.relocated());
    }

    #[test]
    fn high_bank_walk_with_one_ration_and_raw_meat_does_not_authorize_cuts() {
        let (mut s, mut w, mut p, stage) = surface(MAX_MOUTH + 1);
        let f = s.feet();
        w.set(f.offset(1, -1, 0), "air");
        s.inventory[2] = None;
        assert!(p.downhill(&s, &w, &stage).is_none());
        s.inventory[2] = Some(crate::snapshot::Item::new("mutton", 2));
        assert_eq!(deep_meal::reserve(&s), 6);
        let path = p.downhill(&s, &w, &stage).unwrap();
        assert_eq!(path.len(), 1);
        assert!(path[0].breaks.is_empty() && path[0].place.is_none());
        s.pos = path[0].to.bottom_center();
        assert!(!p.surface_ready(&s, &stage));
        assert!(p.needs_surface_meal(&s, &stage));
        assert!(p.leg(&s, &w, &stage, &ReturnPath::default(), 0).is_none());
    }

    #[test]
    fn high_bank_search_uses_reversible_dry_steps_instead_of_a_mountain_shaft() {
        let (s, mut w, mut p, stage) = surface(116);
        let trail = ReturnPath::default();
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert!(p.downhill(&s, &w, &stage).is_none());
        for x in 1..=5 {
            for dy in 1..=x {
                w.set(s.feet().offset(x, -dy, 0), "air");
            }
        }
        let path = p.downhill(&s, &w, &stage).unwrap();
        assert!(path.last().unwrap().to.y < s.feet().y);
        assert!(
            path.iter()
                .all(|m| m.breaks.is_empty() && m.place.is_none())
        );
        assert!(
            p.downhill(&s, &w, &stage).is_none(),
            "do not replay a stuck downhill prefix"
        );
        p.last_valley = None;
        w.set(s.feet().offset(1, -1, 0), "lava");
        assert!(p.downhill(&s, &w, &stage).is_none());
    }

    #[test]
    fn diamond_workshop_above_deepslate_extends_only_a_verified_mine() {
        for level in [-6, 4] {
            let (s, mut w, trail, stage) = mine_at(level);
            assert!(deep_meal::reserve(&s) >= 8);
            for path in [&trail, &ReturnPath::default()] {
                let mut probe = Probe::default();
                let moves = probe.leg(&s, &w, &stage, path, 0).unwrap();
                assert_eq!(moves.last().unwrap().to.y, level - FLIGHT);
                assert!(probe.mouth.is_none() && probe.misses() == 0);
                assert!(!moves.iter().any(|m| m.to.x < 0));
            }
            let mut denied = stage.clone();
            denied.set("allowBreak", false);
            assert!(Probe::default().leg(&s, &w, &denied, &trail, 0).is_none());
            let first = s.feet().offset(-1, 1, 0);
            w.set(first, "lava");
            assert!(Probe::default().leg(&s, &w, &stage, &trail, 0).is_none());
            w.set(first, "air");
            for dy in 2..=8 {
                w.set(s.feet().offset(0, dy, 0), "air");
            }
            assert!(Probe::default().leg(&s, &w, &stage, &trail, 0).is_none());
        }
    }

    #[test]
    fn mine_probe_keeps_the_observed_return_inside_the_trail_budget() {
        let (s, w, trail, stage) = mine_at(54);
        assert!(trail.route(&s, &w).is_some());
        assert!(deep_meal::mine_cover(&w, s.feet()));
        assert!(Probe::default().leg(&s, &w, &stage, &trail, 0).is_none());
    }

    #[test]
    fn deep_probe_finishes_at_the_bank_horizon_with_a_dry_way_out() {
        for level in [-12, -6, 4] {
            let (mut s, mut w, mut trail, mut stage) = mine_at(level);
            // An explicit survey cap always keeps the ordinary budget.
            stage.set("lakeSearchLegs", 50);
            let mut probe = Probe::default();
            let mut visited = vec![s.feet()];
            let mut cuts = 0;
            while let Some(moves) = probe.leg(&s, &w, &stage, &trail, 2) {
                assert!(moves.len() <= 4 && probe.legs <= 20);
                for m in moves {
                    assert_eq!(m.from, s.feet());
                    assert!(!visited.contains(&m.to));
                    assert!(m.to.y >= BANK_Y && m.to.y <= m.from.y);
                    for p in m.breaks {
                        assert!(!visited.iter().any(|q| q.down() == p));
                        w.set(p, "air");
                        cuts += 1;
                        s.inventory[0].as_mut().unwrap().damage += 1;
                    }
                    s.pos = m.to.bottom_center();
                    s.tick += 15;
                    trail.observe(&s, &w, true);
                    visited.push(m.to);
                }
                assert!(trail.route(&s, &w).is_some());
            }
            assert_eq!(s.feet().y, BANK_Y);
            assert_eq!(probe.flat, FLAT_LEGS);
            assert_eq!(cuts, (level - BANK_Y) * 3 + 20 * 2);
            assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        }
    }

    #[test]
    fn higher_mine_spends_only_the_gallery_that_fits_its_verified_return() {
        for axis in 0..4 {
            let (mut s, mut w, mut trail, stage) = mine_at(27);
            let mouth = s.feet();
            let mut probe = Probe::default();
            while probe.flat < FLAT_LEGS {
                let moves = probe.leg(&s,&w,&stage,&trail,axis).unwrap();
                for m in moves { land(&mut s,&mut w,&mut trail,&m); }
            }
            let cap = probe.gallery_limit();
            assert!(cap > FLAT_LEGS && cap < deep_meal::LONG_GALLERY);
            let reserved = probe.exit_len + 1 + 81;
            assert!(reserved + (cap * FLIGHT as u32) as usize <= super::super::return_path::CAPACITY);
            assert!(reserved + ((cap + 1) * FLIGHT as u32) as usize > super::super::return_path::CAPACITY);
            let mut explicit = stage.clone();
            explicit.set("lakeSearchLegs", 80);
            assert!(!probe.gallery_preview(&s,&w,&explicit,&trail));
            let mut wet = w.clone();
            wet.set(mouth, "water");
            assert!(!probe.gallery_preview(&s,&wet,&stage,&trail));
            let mut packed = s.clone();
            packed.inventory[4..35].fill(Some(crate::snapshot::Item::new("cobblestone",64)));
            assert!(!probe.gallery_preview(&packed,&w,&stage,&trail));
            packed.inventory[4] = None;
            assert!(probe.gallery_preview(&packed,&w,&stage,&trail));
            assert_eq!(probe.flat, FLAT_LEGS);
            for _ in FLAT_LEGS..cap {
                let moves = probe.leg(&s,&w,&stage,&trail,axis).unwrap();
                for m in moves { land(&mut s,&mut w,&mut trail,&m); }
                assert!(trail.route(&s,&w).is_some());
            }
            assert!(probe.leg(&s,&w,&stage,&trail,axis).is_none());
            assert_eq!(probe.decision,"leg_budget");
            assert_eq!(probe.flat,cap);
            assert!(trail.recorded(mouth));
        }
    }

    #[test]
    fn one_reversible_junction_turn_shares_the_original_flight_budget() {
        for fault in ["none", "dead_end", "wet", "blocked", "interrupted", "rations", "cap"] {
            let (mut s, mut w, mut trail, mut stage) = mine_at(27);
            stage.set("fastStart", true);
            let mut probe = Probe::default();
            let mut bank = None;
            while probe.flat < probe.gallery_limit() {
                if fault == "dead_end" && probe.flat == FLAT_LEGS {
                    for (dx,dz) in [(1,0),(0,1),(0,-1)] {
                        w.set(s.feet().offset(dx,0,dz),"calcite");
                    }
                    break;
                }
                if s.feet().y == BANK_Y && bank.is_none() { bank = Some(s.feet()); }
                let moves = probe.leg(&s,&w,&stage,&trail,0).unwrap();
                for m in moves { land(&mut s,&mut w,&mut trail,&m); }
            }
            let junction = bank.unwrap();
            let first = probe.flat;
            assert!(first < deep_meal::LONG_GALLERY);
            let blocked = s.feet().offset(-1,0,0);
            match fault {
                "wet" => w.set(blocked,"water"),
                "rations" => s.inventory[2] = None,
                "cap" => stage.set("lakeSearchLegs", 48),
                _ => (),
            }
            if matches!(fault, "wet" | "rations" | "cap") {
                assert!(probe.leg(&s,&w,&stage,&trail,0).is_none(),"{fault}");
                continue;
            }
            let back = probe.leg(&s,&w,&stage,&trail,0).unwrap();
            assert_eq!(probe.decision,"return_gallery_junction");
            assert_eq!(probe.flat,first);
            assert_eq!(back.last().unwrap().to,junction);
            for m in back {
                assert!(m.breaks.is_empty() && m.place.is_none() && m.kind==MoveKind::Traverse);
                land(&mut s,&mut w,&mut trail,&m);
                if fault == "interrupted" { break; }
            }
            if fault == "blocked" { w.set(junction.offset(-1,1,0),"lava"); }
            if matches!(fault, "blocked" | "interrupted") {
                assert!(probe.leg(&s,&w,&stage,&trail,0).is_none(),"{fault}");
                continue;
            }
            while let Some(moves) = probe.leg(&s,&w,&stage,&trail,0) {
                assert_eq!(probe.decision,"gallery");
                for m in moves {
                    assert_ne!(m.to.z,junction.z);
                    land(&mut s,&mut w,&mut trail,&m);
                }
                assert!(trail.route(&s,&w).is_some());
            }
            assert_eq!(probe.rejoins,1);
            assert_eq!(probe.flat,deep_meal::LONG_GALLERY);
            assert_eq!(probe.decision,"leg_budget");
        }
    }

    #[test]
    fn rotating_scout_headings_do_not_wind_an_underground_stair_into_itself() {
        // A normal campaign increments its heading on every handoff.
        // A four-way spiral shrank to flights 4,4,3,3,2,2,1,1 before
        // rejecting its own columns, still 30 blocks above the bank.
        for initial in 0..4 {
            let (mut s, mut w, mut trail, stage) = mine_at(-4);
            let mut probe = Probe::default();
            let mut direction = None;
            let mut depth = 0;
            while s.feet().y > BANK_Y {
                let heading = initial + probe.legs;
                let moves = probe.leg(&s, &w, &stage, &trail, heading).unwrap();
                assert_eq!(moves.len() as i32, FLIGHT.min(s.feet().y - BANK_Y));
                for m in moves {
                    let axis = (m.to.x - m.from.x, m.to.z - m.from.z);
                    assert_eq!(axis, *direction.get_or_insert(axis));
                    assert_eq!(m.to.y, m.from.y - 1);
                    s.inventory[0].as_mut().unwrap().damage += m.breaks.len() as u32;
                    land(&mut s, &mut w, &mut trail, &m);
                    depth += 1;
                }
                assert!(trail.route(&s, &w).is_some());
            }
            assert_eq!(depth, -4 - BANK_Y);
            assert_eq!(probe.rejoins, 0);
            assert!(!probe.shaft && probe.mouth.is_none());
        }
    }

    #[test]
    fn underground_stair_turns_away_from_a_new_hazard_then_keeps_the_safe_bearing() {
        let (mut s, mut w, mut trail, stage) = mine();
        let mut probe = Probe::default();
        for m in probe.leg(&s, &w, &stage, &trail, 0).unwrap() {
            land(&mut s, &mut w, &mut trail, &m);
        }
        let lava = s.feet().offset(3, -3, 0);
        w.set(lava, "lava");
        for heading in [0, 3] {
            let moves = probe.leg(&s, &w, &stage, &trail, heading).unwrap();
            assert_eq!(moves.len(), 4);
            for m in moves {
                assert_eq!(m.to, m.from.offset(0, -1, 1));
                assert!(!m.breaks.contains(&lava));
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert!(trail.route(&s, &w).is_some());
        }
    }

    #[test]
    fn recovered_pocket_surveys_straight_and_replays_every_tread_back_to_the_exit() {
        recovered_pocket(false);
    }

    #[test]
    fn airborne_rejoin_requires_the_exact_witnessed_stair_at_the_gallery_mouth() {
        recovered_pocket(true);
    }

    fn recovered_pocket(airborne: bool) {
        use crate::snapshot::Item;
        for (axis, (dx, dz)) in AXES.into_iter().enumerate() {
            let (mut s, _, _, stage) = mine_at(-6);
            let mut w = GridWorld::flat();
            let mut trail = ReturnPath::default();
            let mut probe = Probe::default();
            let base = s.feet();
            let mid = base.offset(-dx, 1, -dz);
            let top = mid.offset(-dx, 1, -dz);
            // Reproduce a two-step cut returning to a diamond pocket, not
            // an assumed portal to the surface or a fabricated trail.
            for q in [base, mid, top] {
                for y in 0..=2 {
                    w.set(q.offset(0, y, 0), "air");
                }
                s.tick += 40;
                s.pos = q.bottom_center();
                if q != top {
                    assert!(probe.leg(&s, &w, &stage, &trail, axis as u32).is_none());
                }
            }
            let down = probe.leg(&s, &w, &stage, &trail, axis as u32).unwrap();
            assert!(probe.returned_to_stair);
            trail.observe(&s, &w, true);
            for m in down {
                s.on_ground = !(airborne && m.to == mid);
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert_eq!(s.feet(), base);
            assert_eq!(trail.recorded(mid), !airborne);
            // Keep only the carried cooked mutton and three free slots.
            s.inventory[2] = Some(Item::new("cooked_mutton", 2));
            for slot in 3..33 {
                s.inventory[slot] = Some(Item::new("cobblestone", 64));
            }
            assert_eq!(deep_meal::reserve(&s), 12);
            let mut expected = vec![top, mid, base];
            let mut bank = None;
            for n in 0..24 {
                // Campaign re-evaluation between legs can leave recording
                // off briefly at the same observed position.
                trail.observe(&s, &w, false);
                if n == 12 {
                    bank = Some(s.feet());
                }
                if n == 17 {
                    assert_eq!(probe.flat, FLAT_LEGS);
                    if airborne {
                        for witness in [None, Some([base, mid, top.offset(1, 0, 0)])] {
                            let mut denied = probe.clone();
                            denied.witnessed_exit = witness;
                            assert!(denied.leg(&s, &w, &stage, &trail, 0).is_none());
                            assert_eq!(denied.decision, "no_return");
                        }
                    }
                    for reason in ["rations", "wear", "storage", "wet", "ceiling", "cap"] {
                        let mut denied = probe.clone();
                        let mut poor = s.clone();
                        let mut world = w.clone();
                        let mut args = stage.clone();
                        match reason {
                            "rations" => poor.inventory[2].as_mut().unwrap().count = 1,
                            "wear" => poor.inventory[0].as_mut().unwrap().damage = 1450,
                            "storage" => {
                                for slot in 33..35 {
                                    poor.inventory[slot] = Some(Item::new("dirt", 1));
                                }
                            }
                            "ceiling" => world.set(mid.up().up(), "stone"),
                            "wet" => world.set(mid, "water"),
                            _ => args.set("lakeSearchLegs", 30),
                        }
                        assert!(
                            denied.leg(&poor, &world, &args, &trail, 0).is_none(),
                            "{reason}"
                        );
                    }
                }
                let heading = if n <= 12 { axis as u32 } else { n % 4 };
                let moves = probe
                    .leg(&s, &w, &stage, &trail, heading)
                    .unwrap_or_else(|| panic!("leg {n} failed: {}", probe.decision));
                trail.observe(&s, &w, true);
                assert_eq!(moves.len(), 4);
                for m in moves {
                    if n >= 12 {
                        assert_eq!(m.to, m.from.offset(dx, 0, dz));
                    }
                    s.inventory[0].as_mut().unwrap().damage += m.breaks.len() as u32;
                    land(&mut s, &mut w, &mut trail, &m);
                    expected.push(m.to);
                }
            }
            assert_eq!(probe.flat, deep_meal::LONG_GALLERY);
            assert_eq!(s.feet(), bank.unwrap().offset(48 * dx, 0, 48 * dz));
            assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
            // The 48th landing still has a complete observed return.
            let mut flooded = w.clone();
            flooded.set(bank.unwrap(), "water");
            assert!(trail.route(&s, &flooded).is_none());
            while s.feet() != top {
                let back = if airborne && s.feet() == base {
                    assert!(deep_meal::mine_cover(&w, base));
                    super::super::return_path::branch_ascent(&s, &w, &[]).unwrap()
                } else {
                    trail.route(&s, &w).unwrap()
                };
                assert!(back.len() <= 52 && back.last().unwrap().to.y > s.feet().y);
                for m in back {
                    assert!(m.breaks.is_empty() && m.place.is_none());
                    assert_eq!(expected.pop(), Some(m.from));
                    land(&mut s, &mut w, &mut trail, &m);
                }
            }
            assert_eq!(expected, vec![top]);
        }
    }

    #[test]
    fn diamond_workbench_ledge_keeps_a_reversible_exit_through_the_ore_pocket() {
        let (mut s, mut w, mut trail, stage) = mine_at(-19);
        let join = s.feet();
        let origin = join.offset(1, 1, 0);
        for p in [origin, origin.up(), origin.up().up()] {
            w.set(p, "air");
        }
        s.pos = origin.bottom_center();
        s.tick += 40;
        trail.observe(&s, &w, false);
        let exit = trail.route(&s, &w).unwrap();
        assert_eq!(exit[0].to, join);
        assert_eq!(exit[0].kind, MoveKind::Descend);
        let mut probe = Probe::default();
        for i in 0..9 + deep_meal::LONG_GALLERY {
            if i == 9 + FLAT_LEGS {
                assert_eq!(s.feet().y, BANK_Y);
                for (point, block) in [
                    (join, "water"),
                    (join.up().up(), "stone"),
                    (join.offset(-2, 2, 0).down(), "air"),
                ] {
                    let mut changed = w.clone();
                    changed.set(point, block);
                    let mut denied = probe.clone();
                    assert!(denied.leg(&s, &changed, &stage, &trail, 0).is_none());
                    assert_eq!(denied.decision, "no_return");
                }
            }
            let moves = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            trail.observe(&s, &w, true);
            for m in moves {
                land(&mut s, &mut w, &mut trail, &m);
            }
        }
        assert_eq!(probe.flat, deep_meal::LONG_GALLERY);
        for _ in 0..5 {
            if s.feet() == origin { break; }
            let back = trail.route(&s, &w).unwrap();
            for m in back {
                assert!(m.breaks.is_empty() && m.place.is_none());
                land(&mut s, &mut w, &mut trail, &m);
            }
        }
        assert_eq!(s.feet(), origin);
        trail.observe(&s, &w, false);
        let back = trail.route(&s, &w).unwrap();
        assert_eq!(back.first().unwrap().to, join);
        assert_eq!(back.last().unwrap().to, exit.last().unwrap().to);
    }

    #[test]
    fn deep_probe_requires_supplies_authority_and_a_confirmed_exit() {
        let (s, w, trail, stage) = mine();
        let plan = |s: &Snapshot, stage: &Json| Probe::default().leg(s, &w, stage, &trail, 0);
        assert!(plan(&s, &stage).is_some());
        for key in [
            "allowBreak",
            "allowPlace",
            "freshWorld",
            "surveyLakes",
            "explore",
        ] {
            assert!(plan(&s, &stage.clone().with(key, false)).is_none());
        }
        assert!(
            Probe::default()
                .leg(&s, &w, &stage, &ReturnPath::default(), 0)
                .is_some()
        );
        let mut closed = w.clone();
        closed.set(s.feet().offset(-1, 1, 0), "stone");
        assert!(
            Probe::default()
                .leg(&s, &closed, &stage, &ReturnPath::default(), 0)
                .is_none()
        );
        let mut weak = s.clone();
        weak.inventory[0].as_mut().unwrap().damage = 1500;
        assert!(plan(&weak, &stage).is_none());
        for i in 0..=3 {
            let mut short = s.clone();
            short.inventory[i] = None;
            assert!(plan(&short, &stage).is_none());
        }
        let mut threatened = s.clone();
        threatened.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: s.pos,
            ..Default::default()
        });
        assert!(plan(&threatened, &stage).is_none());
        let mut probe = Probe::default();
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_some());
        assert!(
            probe.leg(&s, &w, &stage, &trail, 0).is_none(),
            "interrupted flight"
        );
    }

    #[test]
    fn deep_probe_keeps_support_and_rejects_floods_falls_and_gallery_floors() {
        for danger in ["water", "lava", "gravel", "air", "diamond_ore"] {
            let (s, mut w, trail, stage) = mine();
            for (dx, dz) in [(1, 0), (0, 1), (0, -1)] {
                let to = s.feet().offset(dx, -1, dz);
                match danger {
                    "water" | "lava" => w.set(to.offset(dx, 0, dz), danger),
                    "gravel" => w.set(to.up().up().up(), danger),
                    "air" => {
                        w.set(to.up(), "air");
                        w.set(to.up().up(), "air");
                    }
                    _ => w.set(to, danger),
                }
            }
            assert!(trail.route(&s, &w).is_some());
            assert!(
                Probe::default().leg(&s, &w, &stage, &trail, 0).is_none(),
                "{danger}"
            );
        }
    }

    fn shaft_mine() -> (Snapshot, GridWorld, ReturnPath, Json) {
        let (mut s, _, _, stage) = mine_at(-16);
        let mut w = GridWorld::flat();
        w.set(s.feet(), "air");
        w.set(s.feet().up(), "air");
        for (i, n) in [64, 64, 16].into_iter().enumerate() {
            s.inventory[4 + i] = Some(crate::snapshot::Item::new("cobblestone", n));
        }
        (s, w, ReturnPath::default(), stage)
    }

    #[test]
    fn diamond_side_pocket_rejoins_only_a_proven_open_shaft() {
        for (dx, dz) in AXES {
            for fault in [
                "ok",
                "unrecorded",
                "wet_cap",
                "gap",
                "change",
                "stock",
                "cap",
            ] {
                let (mut s, mut w, mut trail, mut stage) = shaft_mine();
                let base = s.feet().offset(0, 8, 0);
                let side = base.offset(dx * 2, 0, dz * 2);
                for i in 0..=28 {
                    w.set(base.offset(0, i, 0), "air");
                }
                for i in 1..=2 {
                    let p = base.offset(dx * i, 0, dz * i);
                    w.set(p, "air");
                    w.set(p.up(), "air");
                }
                // A first vertical escape from the craft cell is blocked.
                w.set(side.offset(0, 30, 0), "gravel");
                s.pos = base.bottom_center();
                if fault != "unrecorded" {
                    trail.observe(&s, &w, true);
                }
                s.pos = side.bottom_center();
                match fault {
                    "wet_cap" => w.set(base.offset(0, 36, 0), "water"),
                    "gap" => w.set(base.offset(dx, -1, dz), "air"),
                    "stock" => s.inventory[6].as_mut().unwrap().count -= 1,
                    "cap" => stage.set("lakeSearchLegs", 1),
                    _ => (),
                }
                let mut probe = Probe::default();
                let result = probe.leg(&s, &w, &stage, &trail, 0);
                if !matches!(fault, "ok" | "change") {
                    assert!(result.is_none(), "{fault}");
                    continue;
                }
                let approach = result.unwrap();
                assert_eq!(approach.len(), 2);
                assert!(probe.rejoining && probe.legs == 0);
                for m in approach {
                    assert_eq!(m.from, s.feet());
                    assert!(
                        m.kind == MoveKind::Traverse && m.breaks.is_empty() && m.place.is_none()
                    );
                    s.pos = m.to.bottom_center();
                    s.tick += 10;
                    trail.observe(&s, &w, true);
                }
                assert_eq!(s.feet(), base);
                if fault == "change" {
                    w.set(base.offset(0, 36, 0), "water");
                }
                let flight = probe.leg(&s, &w, &stage, &trail, 0);
                if fault == "change" {
                    assert!(flight.is_none());
                    continue;
                }
                assert_eq!(flight.unwrap().last().unwrap().to.y, base.y - FLIGHT);
                assert!(probe.shaft && !probe.rejoining && probe.legs == 1);
            }
        }
    }

    #[test]
    fn wet_first_shaft_does_not_spend_the_probe_on_a_dry_landing() {
        let (mut s, mut w, trail, stage) = shaft_mine();
        let mut p = Probe::default();
        // A single adjacent shelf provides a step-off but no ascent
        // out of the mine. It must not hide the blocked column above.
        w.set(s.feet().offset(1, 1, 0), "air");
        w.set(s.feet().offset(1, 2, 0), "air");
        assert!(super::super::vertical::up(&s, &w, None).is_some());
        w.set(BlockPos::new(0, 51, 0), "gravel");
        w.set(BlockPos::new(0, 62, 0), "water");
        for _ in 0..2 {
            assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
            assert!(p.untried());
        }
        assert_eq!(p.shaft_checks.len(), 1);
        let dry = s.feet().offset(3, 6, -3);
        w.set(dry, "air");
        w.set(dry.up(), "air");
        s.pos = dry.bottom_center();
        let steps = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert!(p.shaft && steps.len() == FLIGHT as usize);
        assert!(
            steps
                .iter()
                .all(|m| m.kind == MoveKind::Descend && m.place.is_none())
        );
    }

    #[test]
    fn failed_exit_can_later_use_a_real_stair_without_pillar_stock() {
        let (s, w, _, stage) = mine();
        let mut closed = w.clone();
        closed.set(s.feet().offset(-1, 1, 0), "stone");
        let mut p = Probe::default();
        let trail = ReturnPath::default();
        assert!(p.leg(&s, &closed, &stage, &trail, 0).is_none());
        assert!(p.untried());
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_some());
        assert!(!p.shaft);
    }

    #[test]
    fn shaft_needs_carried_blocks_and_wear_and_rechecks_the_whole_return() {
        for fault in ["ok", "stock", "wear", "water", "support", "interruption"] {
            let (mut s, mut w, mut trail, stage) = shaft_mine();
            let base = s.feet();
            let mut p = Probe::default();
            trail.observe(&s, &w, true);
            let steps = p.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in steps {
                for q in m.breaks {
                    w.set(q, "air");
                    s.inventory[0].as_mut().unwrap().damage += 1;
                }
                s.tick += 10;
                s.pos = m.to.bottom_center();
                trail.observe(&s, &w, true);
            }
            assert!(trail.route(&s, &w).is_some());
            match fault {
                "stock" => s.inventory[6].as_mut().unwrap().count -= 1,
                "wear" => s.inventory[0].as_mut().unwrap().damage = 1261,
                "water" => w.set(BlockPos::new(0, 62, 0), "water"),
                "support" => w.set(base.down(), "air"),
                "interruption" => s.pos = base.bottom_center(),
                _ => (),
            }
            let next = p.leg(&s, &w, &stage, &trail, 1);
            assert_eq!(next.is_some(), fault == "ok", "{fault}");
            if let Some(next) = next {
                assert_eq!(next[0].to, s.feet().offset(1, -1, 0));
            } else {
                assert!(p.done);
            }
        }
    }

    #[test]
    fn pillar_exit_funds_a_long_gallery_only_with_a_live_return() {
        let (mut s, mut w, mut trail, stage) = shaft_mine();
        let base = s.feet();
        let mut probe = Probe::default();
        trail.observe(&s, &w, true);
        while probe.flat < FLAT_LEGS {
            let steps = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in steps { land(&mut s, &mut w, &mut trail, &m); }
        }
        assert!(probe.shaft);
        assert_eq!(s.feet().y, BANK_Y);
        for fault in ["wear", "stock", "cap", "water", "broken", "missing"] {
            let mut sample = s.clone();
            let mut grid = w.clone();
            let mut plan = stage.clone();
            let empty = ReturnPath::default();
            match fault {
                "wear" => sample.inventory[0].as_mut().unwrap().damage = 1300,
                "stock" => sample.inventory[6].as_mut().unwrap().count -= 1,
                "cap" => plan.set("lakeSearchLegs", 50),
                "water" => grid.set(base.offset(0, 60, 0), "water"),
                "broken" => grid.set(probe.columns[2].down(), "air"),
                _ => (),
            }
            let tape = if fault == "missing" { &empty } else { &trail };
            assert!(!probe.gallery_preview(&sample, &grid, &plan, tape), "{fault}");
        }
        for _ in FLAT_LEGS..deep_meal::LONG_GALLERY {
            assert!(probe.gallery_preview(&s, &w, &stage, &trail));
            let moves = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in moves { land(&mut s, &mut w, &mut trail, &m); }
            assert!(trail.route(&s, &w).is_some());
        }
        assert_eq!(probe.flat, deep_meal::LONG_GALLERY);
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(probe.decision, "leg_budget");
    }

    #[test]
    fn spare_slot_is_protected_only_when_an_actual_flight_needs_it() {
        let (mut s, mut w, mut trail, stage) = mine();
        let mut probe = Probe::default();
        let first = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
        for m in first { land(&mut s, &mut w, &mut trail, &m); }
        let at = s.feet();
        let mut after = s.clone();
        after.inventory[4..34].fill(Some(crate::snapshot::Item::new("cobblestone", 64)));
        assert!(probe.descent_room(&after, &w, &stage, &trail, 0));
        after.inventory[4].as_mut().unwrap().count = 52;
        assert!(!probe.descent_room(&after, &w, &stage, &trail, 0));
        w.set(at.offset(1, -1, 0), "deepslate");
        assert!(probe.descent_room(&after, &w, &stage, &trail, 0));
        assert!(!probe.descent_room(&after, &w, &stage.clone().with("allowBreak", false), &trail, 0));
        after.hurt_time = 1;
        assert!(!probe.descent_room(&after, &w, &stage, &trail, 0));
        assert_eq!(probe.legs, 1, "previews spend no flight");
    }

    #[test]
    fn shaft_proof_respects_terrain_and_explicit_caps() {
        let (s, w, trail, stage) = shaft_mine();
        for denied in [
            stage.clone().with("lakeSearchLegs", 1),
            stage.clone().with("allowPlace", false),
        ] {
            assert!(Probe::default().leg(&s, &w, &denied, &trail, 0).is_none());
        }
        for id in ["gravel", "water", "lava", "diamond_ore"] {
            let mut blocked = w.clone();
            blocked.set(BlockPos::new(0, 50, 0), id);
            assert!(
                Probe::default()
                    .leg(&s, &blocked, &stage, &trail, 0)
                    .is_none(),
                "{id}"
            );
        }
    }

    fn land(s: &mut Snapshot, w: &mut GridWorld, trail: &mut ReturnPath, m: &Move) {
        assert_eq!(s.feet(), m.from);
        for &q in &m.breaks {
            w.set(q, "air");
        }
        s.tick += 10;
        s.pos = m.to.bottom_center();
        trail.observe(s, w, true);
    }

    // A dry two-high wall, then a full chamber, with optional lava beneath
    // the air. The air geometry is identical in both cases.
    fn chamber(w: &mut GridWorld, at: BlockPos, side: i32, floor: &str) -> BlockPos {
        for n in 1..=3 {
            for x in -1..=1 {
                for y in 0..=2 {
                    w.set(at.offset(x, y, side * n), "air");
                }
            }
        }
        let source = at.offset(0, -1, side * 2);
        w.set(source, floor);
        source
    }

    #[test]
    fn deep_gallery_stops_at_a_dry_window_and_only_then_can_see_the_pool() {
        for side in [-1, 1] {
            for floor in ["stone", "lava"] {
                let (mut s, mut w, mut trail, stage) = mine_at(BANK_Y);
                let mut probe = Probe::default();
                let bank = s.feet().offset(0, 0, side * 11);
                let source = chamber(&mut w, bank, side, floor);
                for length in [4, 4, 3] {
                    assert!(!crate::speedcast::Speedcast::visible_lava(&s, &w, source));
                    let moves = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
                    assert_eq!(moves.len(), length);
                    assert_eq!(probe.lookout, Some(bank));
                    for m in moves {
                        assert_eq!(m.to, m.from.offset(0, 0, side));
                        assert_eq!(m.kind, MoveKind::Traverse);
                        assert!(m.place.is_none() && !m.breaks.contains(&source));
                        land(&mut s, &mut w, &mut trail, &m);
                    }
                }
                assert_eq!(s.feet(), bank);
                assert_eq!(probe.flat, 3);
                assert_eq!(crate::speedcast::Speedcast::visible_lava(&s, &w, source), floor == "lava");
                let exit = trail.route(&s, &w).unwrap();
                assert!(exit.last().unwrap().to.y > BANK_Y);
                assert!(exit.iter().all(|m| m.place.is_none() && m.breaks.is_empty()));
            }
        }
    }

    #[test]
    fn deep_gallery_can_plan_a_turn_but_never_commits_it_before_arriving() {
        let (mut s, mut w, mut trail, stage) = mine_at(BANK_Y);
        let start = s.feet();
        let turn = start.offset(FLIGHT, 0, 0);
        let bank = turn.offset(0, 0, 7);
        chamber(&mut w, bank, 1, "lava");
        let mut p = Probe::default();
        let first = p.leg(&s, &w, &stage, &trail, 3).unwrap();
        assert_eq!(p.lookout, Some(bank));
        assert_eq!(p.end, Some(turn));
        assert_eq!(first.len(), FLIGHT as usize);
        for m in first {
            assert_eq!(m.to, m.from.offset(1, 0, 0));
            land(&mut s, &mut w, &mut trail, &m);
        }
        let mut preview = p.clone();
        let next = preview.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_eq!(next[0].to, turn.offset(0, 0, 1));
        w.set(turn.offset(0, 0, 2), "water");
        let revised = p.leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_ne!(revised[0].to, turn.offset(0, 0, 1));
        assert_eq!(p.flat, 2);
    }

    #[test]
    fn deep_window_requires_a_complete_dry_prefix_and_rechecks_every_handoff() {
        for hazard in ["water", "lava", "gravel", "bedrock"] {
            let (mut s, mut w, mut trail, stage) = mine_at(BANK_Y);
            let start = s.feet();
            let target = start.offset(0, 0, 12);
            chamber(&mut w, target, 1, "lava");
            let blocked = start.offset(0, 0, 7);
            w.set(blocked, hazard);
            let mut preview = Probe::default();
            let bypass = preview.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(bypass[0].to, start.offset(1, 0, 0), "{hazard}");
            assert_eq!(preview.lookout, None);
            w.set(blocked, "stone");
            let mut p = Probe::default();
            for m in p.leg(&s, &w, &stage, &trail, 0).unwrap() {
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert_eq!(p.lookout, Some(target));
            w.set(blocked, hazard);
            let revised = p.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(p.lookout, None);
            assert_ne!(revised[0].to.x, start.x);
            assert!(revised.iter().all(|m| !m.breaks.contains(&blocked)));
        }
    }

    #[test]
    fn deep_window_ignores_hidden_fluids_narrow_tunnels_and_unfunded_chambers() {
        for mode in ["sealed", "narrow", "cap", "far"] {
            let (s, mut w, trail, mut stage) = mine_at(BANK_Y);
            let start = s.feet();
            let wall = start.offset(0, 0, if mode == "far" { 21 } else { 10 });
            match mode {
                "sealed" => w.set(wall, "lava"),
                "narrow" => {
                    for n in 1..=5 {
                        for y in 0..=2 { w.set(wall.offset(0, y, n), "air"); }
                    }
                }
                _ => {
                    chamber(&mut w, wall, 1, "lava");
                    if mode == "cap" { stage.set("lakeSearchLegs", 7); }
                }
            }
            let mut probe = Probe::default();
            let moves = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(moves[0].to, start.offset(1, 0, 0), "{mode}");
            assert_eq!(probe.lookout, None, "{mode}");
        }
    }

    #[test]
    fn shallow_probe_ranks_beyond_the_handoff_but_rechecks_the_next_cut() {
        for depth in 5..=8 {
            let (mut s, mut w, mut trail, stage) = mine_at(-8);
            let origin = s.feet();
            w.set(origin.offset(depth, -depth - 1, 0), "air");
            let explicit = stage.clone().with("lakeSearchLegs", 1);
            let limited = Probe::default().leg(&s, &w, &explicit, &trail, 0).unwrap();
            assert_eq!(limited.last().unwrap().to, origin.offset(4, -4, 0));

            let mut probe = Probe::default();
            let flight = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(flight.len(), 4);
            assert_eq!(flight.last().unwrap().to, origin.offset(0, -4, 4));
            assert_eq!(probe.legs, 1);
            assert!(!probe.columns.contains(&origin.offset(0, -5, 5)));
            for m in flight {
                land(&mut s, &mut w, &mut trail, &m);
            }
            let flooded = s.feet().offset(0, -1, 1);
            w.set(flooded, "water");
            let next = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(next.len(), 4);
            assert!(next.iter().all(|m| m.to.z == s.feet().z && !m.breaks.contains(&flooded)));
        }
    }

    #[test]
    fn descent_stays_outside_the_next_probe_threat_radius() {
        for kind in ["minecraft:cave_spider", "minecraft:spider"] {
            let (mut s, mut w, mut trail, stage) = mine_at(-8);
            let origin = s.feet();
            // A legal departure, but the old straight landing would be
            // eleven blocks from the spider and immediately retire the mine.
            let mob = origin.offset(15, -4, 0).bottom_center();
            s.entities.push(EntityInfo {
                kind: kind.into(), alive: true, hostile: true, pos: mob,
                ..Default::default()
            });
            let mut probe = Probe::default();
            let flight = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(flight.last().unwrap().to, origin.offset(0, -4, 4));
            for m in flight {
                assert!(mob.distance_sqr(m.to.bottom_center()) > 144.);
                land(&mut s, &mut w, &mut trail, &m);
            }
            assert!(deep_meal::equipped(&s, 0));
            assert_eq!(probe.leg(&s, &w, &stage, &trail, 0).unwrap().len(), 4);
            s.entities[0].pos = s.feet().offset(1, 0, 0).bottom_center();
            assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
            assert_eq!(probe.decision, "threat");
        }
    }

    #[test]
    fn deep_stair_prefers_a_continuing_flight_before_entering_a_pocket() {
        let (s, mut w, trail, stage) = mine_at(-37);
        let start = s.feet();
        let pit = start.offset(5, -6, 0);
        w.set(pit, "air");
        let moves = Probe::default().leg(&s, &w, &stage, &trail, 0).unwrap();
        assert_eq!(moves.len(), FLIGHT as usize);
        assert_eq!(moves[0].to, start.offset(0, -1, 1));
        assert!(moves.iter().all(|m| m.kind == MoveKind::Descend && !m.breaks.contains(&pit)));
    }

    fn cavern(side: i32) -> (Snapshot, GridWorld, ReturnPath, Json, Probe) {
        let (mut s, mut w, mut trail, stage) = mine_at(BANK_Y + 4);
        let mut probe = Probe::default();
        for m in probe.leg(&s, &w, &stage, &trail, 0).unwrap() {
            land(&mut s, &mut w, &mut trail, &m);
        }
        assert_eq!(s.feet().y, BANK_Y);
        for n in 1..=6 {
            for x in -1..=1 {
                for y in 0..=2 {
                    w.set(s.feet().offset(x, y, side * n), "air");
                }
            }
        }
        (s, w, trail, stage, probe)
    }

    #[test]
    fn open_cavern_gets_one_reversible_look_without_spending_a_cut() {
        for side in [-1, 1] {
            let (mut s, mut w, mut trail, stage, mut p) = cavern(side);
            let origin = s.feet();
            let columns = p.columns.clone();
            for (decision, end) in [("cave_sightline", origin.offset(0, 0, side * 6)),
                                     ("return_cave", origin)] {
                let path = p.leg(&s, &w, &stage, &trail, 0).unwrap();
                assert_eq!(p.decision, decision);
                assert!(p.rejoining);
                assert_eq!(path.len(), 6);
                for m in path {
                    assert!(m.kind == MoveKind::Traverse && !m.sprint);
                    assert!(m.breaks.is_empty() && m.place.is_none());
                    land(&mut s, &mut w, &mut trail, &m);
                }
                assert_eq!(s.feet(), end);
                assert_eq!(p.columns, columns);
                assert_eq!((p.legs, p.flat), (1, 0));
            }
            assert!(trail.route(&s, &w).is_some());
            assert!(p.cave_walk(&s, &w, &stage, &trail).is_none());
            assert!(!p.rejoining);
            assert!(p.cave_walk(&s, &w, &stage, &trail).is_none());
        }
    }

    #[test]
    fn blocked_views_unsafe_shoulders_and_opt_outs_never_start_a_look() {
        for (x, y, block) in [(0, 1, "stone"), (1, -1, "air"), (-1, 0, "lava"),
                              (0, 2, "gravel")] {
            let (s, mut w, trail, stage, mut p) = cavern(1);
            w.set(s.feet().offset(x, y, 2), block);
            assert!(p.cave_walk(&s, &w, &stage, &trail).is_none());
            assert!(!p.look.spent());
        }
        let (s, mut w, trail, stage, mut p) = cavern(1);
        assert!(p.cave_walk(&s, &w, &stage.clone().with("explore", false), &trail).is_none());
        for n in 1..=6 {
            w.set(s.feet().offset(0, 2, n), "stone");
        }
        w.set(s.feet().offset(0, 3, 4), "lava");
        assert!(p.cave_walk(&s, &w, &stage, &trail).is_none());
    }

    #[test]
    fn cave_return_rechecks_recorded_prefix_and_never_digs_from_a_detour() {
        for flooded in [false, true] {
            let (mut s, mut w, mut trail, stage, mut p) = cavern(1);
            let start = s.feet();
            let path = p.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in &path[..3] {
                land(&mut s, &mut w, &mut trail, m);
            }
            if flooded { w.set(start.offset(0, 0, 1), "water"); }
            let back = p.leg(&s, &w, &stage, &trail, 0);
            if flooded {
                assert!(back.is_none() && p.done);
                assert_eq!(p.decision, "cave_interrupted");
            } else {
                let back = back.unwrap();
                assert_eq!(back.len(), 3);
                assert_eq!(back.last().unwrap().to, start);
            }
            assert_eq!((p.legs, p.flat), (1, 0));
        }
    }

    #[test]
    fn partial_progress_reuses_only_confirmed_treads_and_never_refunds_a_flight() {
        let (mut s, mut w, mut trail, stage) = mine();
        let mut p = Probe::default();
        for n in 0..3 {
            let flight = p.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(p.legs, n + 1);
            assert_eq!(p.rejoins as u32, n);
            assert!(!p.rejoining);
            assert_eq!(flight.len(), 4);
            land(&mut s, &mut w, &mut trail, &flight[0]);
        }
        assert!(p.leg(&s, &w, &stage, &trail, 0).is_none());
        assert!(p.done);
        assert_eq!(p.rejoins, 2);
        assert_eq!(p.legs, 3);
    }

    #[test]
    fn ore_detour_rejoins_only_with_inventory_gain_and_a_dry_recorded_reverse() {
        for fault in [
            "ok",
            "no_gain",
            "wet",
            "unseen",
            "second_interrupt",
            "lost_exit",
        ] {
            let (mut s, mut w, mut trail, stage) = mine();
            let mut p = Probe::default();
            let flight = p.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in &flight {
                land(&mut s, &mut w, &mut trail, m);
            }
            let end = s.feet();
            let side = end.offset(0, 0, 1);
            w.set(side, "air");
            w.set(side.up(), "air");
            s.pos = side.bottom_center();
            s.tick += 5;
            if fault != "unseen" {
                trail.observe(&s, &w, true);
            }
            if fault != "no_gain" {
                s.inventory[5] = Some(crate::snapshot::Item::new("obsidian", 3));
            }
            if fault == "wet" {
                w.set(end.down(), "water");
            }
            let walk = p.leg(&s, &w, &stage, &trail, 0);
            if matches!(fault, "no_gain" | "wet" | "unseen") {
                assert!(walk.is_none() && p.done, "{fault}");
                continue;
            }
            let walk = walk.unwrap();
            assert!(p.rejoining && p.legs == 1 && p.rejoins == 1);
            assert_eq!(walk.len(), 1);
            assert_eq!(walk[0].to, end);
            assert!(walk[0].breaks.is_empty() && walk[0].place.is_none());
            if fault != "second_interrupt" {
                land(&mut s, &mut w, &mut trail, &walk[0]);
            }
            if fault == "lost_exit" {
                w.set(flight[2].to.down(), "water");
            }
            let next = p.leg(&s, &w, &stage, &trail, 0);
            assert_eq!(next.is_some(), fault == "ok", "{fault}");
            if let Some(moves) = next {
                assert!(!p.rejoining && p.legs == 2 && p.rejoins == 1);
                assert_eq!(moves[0].from, end);
            } else {
                assert!(p.done);
            }
        }
    }

    #[test]
    fn newly_cut_return_stair_reopens_the_diamond_pocket_once() {
        for (dx, dz) in AXES {
            for fault in [
                "dry",
                "flood",
                "stale",
                "no_cuts",
                "changed",
                "explicit_cap",
            ] {
                let (mut s, _, _, mut stage) = mine_at(-10);
                let mut w = GridWorld::flat();
                let mut trail = ReturnPath::default();
                let mut probe = Probe::default();
                let base = s.feet();
                let mid = base.offset(dx, 1, dz);
                let top = mid.offset(dz, 1, -dx);
                if fault == "explicit_cap" {
                    stage.set("lakeSearchLegs", 20);
                }
                for p in [base, mid, top] {
                    for h in 0..3 {
                        w.set(p.offset(0, h, 0), "air");
                    }
                    s.pos = p.bottom_center();
                    s.tick += 40;
                    if p == top {
                        break;
                    }
                    assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
                    assert_eq!(probe.report().s("decision"), Some("no_return"));
                }
                match fault {
                    "flood" => w.set(base, "water"),
                    "stale" => s.tick += 301,
                    "no_cuts" => stage.set("allowBreak", false),
                    _ => (),
                }
                let approach = probe.leg(&s, &w, &stage, &trail, 0);
                if !matches!(fault, "dry" | "changed") {
                    assert!(approach.is_none(), "{fault}");
                    continue;
                }
                let moves = approach.unwrap();
                assert_eq!(probe.report().s("decision"), Some("revisit_new_stair"));
                assert_eq!(probe.legs, 0);
                assert!(probe.rejoining);
                assert_eq!(
                    moves.iter().map(|m| m.to).collect::<Vec<_>>(),
                    vec![mid, base]
                );
                trail.observe(&s, &w, true);
                for m in moves {
                    assert!(
                        m.breaks.is_empty() && m.place.is_none() && m.kind == MoveKind::Descend
                    );
                    s.tick += 8;
                    s.pos = m.to.bottom_center();
                    trail.observe(&s, &w, true);
                }
                if fault == "changed" {
                    w.set(mid, "lava");
                }
                let flight = probe.leg(&s, &w, &stage, &trail, 0);
                if fault == "changed" {
                    assert!(flight.is_none());
                    assert_eq!(probe.legs, 0);
                } else {
                    assert_eq!(flight.unwrap().last().unwrap().to.y, base.y - FLIGHT);
                    assert_eq!(probe.legs, 1);
                    assert_eq!(probe.report().s("decision"), Some("descend"));
                }
                assert!(probe.revisit_stair(&s, &w, &stage, &trail, 0).is_none());
            }
        }
    }

    #[test]
    fn probe_rejections_are_observed_without_replanning() {
        let (mut s, w, trail, stage) = mine();
        let mut probe = Probe::default();
        assert_eq!(probe.report(), Json::Null);
        s.food = 16;
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(probe.report().s("decision"), Some("hunger"));
        s.food = 20;
        s.inventory[3] = None;
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(probe.report().s("decision"), Some("rations"));
        s.inventory[1] = None;
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
        assert_eq!(probe.report().s("decision"), Some("no_water"));
        assert_eq!(probe.legs, 0);
    }

    #[test]
    fn lower_creeper_reuses_confirmed_stairs_only_with_a_safe_full_alternate_flight() {
        for case in ["dry", "lit", "targeting", "near", "no_trail", "limit", "changed"] {
            let (mut s, mut w, mut trail, stage) = mine();
            let mut p = Probe::default();
            for _ in 0..3 {
                let flight = p.leg(&s,&w,&stage,&trail,0).unwrap();
                assert_eq!(flight.len(),4);
                for m in flight { land(&mut s,&mut w,&mut trail,&m); }
            }
            let bottom = s.feet();
            let creeper = bottom.offset(-2, if case=="near" {-7} else {-9}, 1).bottom_center();
            s.entities.push(EntityInfo {
                kind:"minecraft:creeper".into(), alive:true, hostile:true,
                fuse_lit:case=="lit", targeting_me:case=="targeting", pos:creeper,
                ..Default::default()
            });
            if case=="no_trail" { trail=ReturnPath::default(); }
            if case=="limit" { p.rejoins=2; }
            let branch = p.leg(&s,&w,&stage,&trail,0);
            if !matches!(case,"dry"|"changed") {
                assert!(branch.is_none() && p.done,"{case}");
                continue;
            }
            let steps=branch.unwrap();
            assert_eq!(steps.len(),8);
            assert_eq!(p.decision,"branch_above_creeper");
            assert_eq!((p.legs,p.rejoins),(3,1));
            for m in steps {
                assert!(m.kind==MoveKind::Ascend && m.place.is_none() && m.breaks.is_empty());
                land(&mut s,&mut w,&mut trail,&m);
            }
            if case=="changed" { s.entities[0].pos=s.feet().offset(1,-3,0).bottom_center(); }
            let next=p.leg(&s,&w,&stage,&trail,0);
            if case=="changed" { assert!(next.is_none()); continue; }
            let flight=next.unwrap();
            assert_eq!(flight.len(),4);
            assert!(flight.iter().all(|m|m.to.z != bottom.z && m.to.bottom_center().distance_sqr(creeper)>144.));
            assert_eq!((p.legs,p.rejoins),(4,1));
        }
    }

    #[test]
    fn lower_creeper_after_two_early_pockets_can_use_one_final_recorded_landing() {
        let (mut s, mut w, mut probe, stage) = surface(48);
        let mut trail = ReturnPath::default();
        trail.observe(&s, &w, true);
        for _ in 0..8 {
            let flight = probe.leg(&s,&w,&stage,&trail,0).unwrap();
            if probe.opening_at(s.feet()) { trail.reserve_probe(s.feet()); }
            for m in flight { land(&mut s,&mut w,&mut trail,&m); }
        }
        let bottom = s.feet();
        assert_eq!(bottom.y,16);
        let creeper = bottom.offset(0,-10,6).bottom_center();
        s.entities.push(EntityInfo {
            kind:"minecraft:creeper".into(), alive:true, hostile:true, pos:creeper,
            ..Default::default()
        });
        // Recorded detour history is independent of the final eight
        // treads. Reuse the same live stair for the negative controls.
        probe.rejoins = 2;
        probe.pocket_legs = [Some(2), Some(4)];
        for mode in ["recent","pickup","used","targeting","missing","limited"] {
            let mut p = probe.clone();
            let mut sample = s.clone();
            let mut plan = stage.clone();
            let mut grid = w.clone();
            match mode {
                "recent" => p.pocket_legs[1] = Some(5),
                "pickup" => p.pocket_legs[0] = None,
                "used" => p.rejoins = 3,
                "targeting" => sample.entities[0].targeting_me = true,
                "missing" => grid.set(p.columns[p.columns.len()-3].down(),"water"),
                _ => plan.set("lakeSearchLegs",4),
            }
            assert!(p.leg(&sample,&grid,&plan,&trail,0).is_none(),"{mode}");
        }
        let steps = probe.leg(&s,&w,&stage,&trail,0).unwrap();
        assert_eq!((steps.len(),probe.legs,probe.rejoins),(7,8,3));
        assert_eq!(probe.decision,"branch_above_creeper");
        for m in steps {
            assert!(m.kind==MoveKind::Ascend && m.breaks.is_empty() && m.place.is_none());
            land(&mut s,&mut w,&mut trail,&m);
        }
        let flight=probe.leg(&s,&w,&stage,&trail,0).unwrap();
        assert_eq!(flight.len(),4);
        assert!(flight.iter().all(|m|m.to.bottom_center().distance_sqr(creeper)>144.));
        assert_eq!((probe.legs,probe.rejoins),(9,3));
    }

    #[test]
    fn a_deep_pocket_can_branch_before_the_last_flight_without_refunding_it() {
        for case in ["clear","missing_tread","sealed","changed","narrow"] {
            let (mut s,mut w,mut trail,stage)=mine();
            let mut probe=Probe::default();
            for _ in 0..5 {
                let flight=probe.leg(&s,&w,&stage,&trail,0).unwrap();
                assert_eq!(flight.len(),4);
                for m in flight {land(&mut s,&mut w,&mut trail,&m);}
            }
            let bottom=s.feet();
            w.set(bottom.offset(1,-2,0),"air");
            for k in 0..=if matches!(case, "sealed" | "narrow") {6} else {5} {
                if case=="narrow" && k==2 {continue;}
                for dz in [-1,1] {w.set(bottom.offset(-k,k-2,dz),"air");}
            }
            if case=="missing_tread" {w.set(bottom.offset(-4,3,0),"air");}
            let path=probe.leg(&s,&w,&stage,&trail,0);
            if matches!(case,"missing_tread"|"sealed") {
                assert!(path.is_none(),"{case}");
                continue;
            }
            let walk=path.unwrap();
            assert_eq!(walk.len(),if case=="narrow" {2} else {6});
            assert_eq!((probe.legs,probe.rejoins),(5,1));
            assert_eq!(probe.pocket_legs,[Some(5),None]);
            for m in walk {
                assert!(m.breaks.is_empty() && m.place.is_none() && m.kind==MoveKind::Ascend);
                land(&mut s,&mut w,&mut trail,&m);
            }
            if case=="changed" {
                for dz in [-1,1] { w.set(s.feet().offset(0,-2,dz),"lava"); }
            }
            let next=probe.leg(&s,&w,&stage,&trail,0);
            if case=="changed" {assert!(next.is_none());}
            else {
                assert_eq!(next.unwrap().len(),4);
                assert_eq!(probe.legs,6);
                assert!(probe.columns.contains(&bottom));
            }
        }
    }

    #[test]
    fn a_short_blocked_descent_branches_only_after_witnessed_dry_return_and_preview() {
        for fault in [
            "dry",
            "budget",
            "changed",
            "unrecorded",
            "cap",
            "low_food",
            "no_branch",
        ] {
            let (mut s, mut w, mut trail, stage) = mine();
            let mut probe = Probe::default();
            let first = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            for m in first {
                land(&mut s, &mut w, &mut trail, &m);
            }
            // Remove the fourth landing ahead and the two turns at the
            // first endpoint. Keep the way back clear throughout.
            let turn = s.feet();
            for (x, z) in [(4, 0), (0, 1), (0, -1)] {
                let k = x.max(1);
                w.set(turn.offset(x, -k - 1, z), "air");
            }
            let second = probe.leg(&s, &w, &stage, &trail, 0).unwrap();
            assert_eq!(second.len(), 3);
            for m in second {
                land(&mut s, &mut w, &mut trail, &m);
            }
            let bottom = s.feet();
            for dz in [-1, 1] {
                w.set(bottom.offset(0, -2, dz), "air");
            }
            let mut stage = stage;
            match fault {
                "budget" => probe.rejoins = 2,
                "unrecorded" => trail = ReturnPath::default(),
                "cap" => stage.set("lakeSearchLegs", 20),
                "low_food" => s.food = 15,
                "no_branch" => {
                    for k in 1..=2 {
                        for dz in [-1, 1] {
                            w.set(bottom.offset(-k, k - 2, dz), "air");
                        }
                    }
                }
                _ => (),
            }
            let attempt = probe.leg(&s, &w, &stage, &trail, 0);
            if !matches!(fault, "dry" | "changed") {
                assert!(attempt.is_none(), "{fault}");
                continue;
            }
            let steps = attempt.unwrap();
            assert_eq!(steps.len(), 1);
            assert!(
                steps[0].breaks.is_empty()
                    && steps[0].place.is_none()
                    && steps[0].kind == MoveKind::Ascend
            );
            assert!(probe.rejoining && probe.rejoins == 1 && probe.legs == 2);
            land(&mut s, &mut w, &mut trail, &steps[0]);
            if fault == "changed" {
                for dz in [-1, 1] {
                    w.set(s.feet().offset(0, -2, dz), "lava");
                }
            }
            let onward = probe.leg(&s, &w, &stage, &trail, 0);
            if fault == "changed" {
                assert!(onward.is_none());
            } else {
                let flight = onward.unwrap();
                assert_eq!(flight.len(), 4);
                assert!(
                    flight
                        .iter()
                        .all(|m| m.to.x == s.feet().x && m.to.z != s.feet().z)
                );
                assert!(probe.legs == 3 && probe.columns.contains(&bottom));
                for m in flight {
                    land(&mut s, &mut w, &mut trail, &m);
                }
                assert!(trail.route(&s, &w).is_some());
            }
        }
    }

    #[test]
    fn campaign_pins_the_probe_and_returns_on_interruption() {
        let (s, w, trail, stage) = mine();
        let mut b = super::super::Brain::new("qa", "session".into());
        b.call("agent.campaign_start", &stage, &s, &w);
        let mut c = b.campaign.take().unwrap();
        c.trail = trail;
        c.last = Json::obj();
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["obsidian", "lava"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("deep_lake_probe"));
        assert!(
            b.nav.segment_complete && b.nav.settings.allow_break && !b.nav.settings.allow_place
        );
        assert!(!b.nav.settings.allow_sprint && !b.nav.settings.allow_water);
        b.nav.stop();
        b.nav_task = None;
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
        assert!(!b.nav.settings.allow_break);
    }
}
