//! A visual sweep for usable wood. A canopy can guide a walk, but never
//! authorizes gathering a block or assumes the trunk underneath exists.
use super::*;
use crate::path::{self, Goal};

/// Java 26.3 has three leaf colors for the same poplar trunk.
pub(crate) fn canopy_matches(log: &str, leaves: &str) -> bool {
    let log = log.strip_prefix("minecraft:").unwrap_or(log);
    let leaves = leaves.strip_prefix("minecraft:").unwrap_or(leaves);
    if log == "poplar_log" {
        return matches!(
            leaves,
            "orange_poplar_leaves" | "red_poplar_leaves" | "yellow_poplar_leaves"
        );
    }
    log.strip_suffix("_log")
        .is_some_and(|wood| leaves.strip_suffix("_leaves") == Some(wood))
}

// A level timber sighting behind a cliff face is a poor first use of
// the shared path budget. This is only a ranking hint. The route still
// needs a complete dry plan, including diagonal clearance and threats.
fn level_lane(w: &dyn BlockView, start: BlockPos, log: BlockPos) -> bool {
    if !(start.y..=start.y + 2).contains(&log.y)
        || !w.block(log).is_some_and(|b| b.id.ends_with("_log"))
    {
        return false;
    }
    let dx = log.x - start.x;
    let dz = log.z - start.z;
    let steps = dx.abs().max(dz.abs());
    steps > 2
        && (1..steps).all(|i| {
            let q = start.offset(
                (dx as f64 * i as f64 / steps as f64).round() as i32,
                0,
                (dz as f64 * i as f64 / steps as f64).round() as i32,
            );
            [q, q.up()].into_iter().any(|t| {
                safe(w, t)
                    && w.block(t.down())
                        .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("_log"))
            })
        })
}

// A one-block trunk at 48 blocks subtends less than a third of the
// normal ray spacing. If the broad sweep found only uncertain approaches,
// concentrate a second pass at eye height. Include fixed bearings so a
// narrow target does not depend on the handoff tick. At most 240 x 56
// samples, eight full checks, and no additional A* calls.
fn level_trunk(s: &Snapshot, w: &dyn BlockView, logs: &[&str]) -> Option<BlockPos> {
    let eye = s.eye();
    let mut hits = Vec::new();
    for i in 0..240 {
        let angle = i as f64 * std::f64::consts::TAU / 240.;
        let step = Vec3::new(angle.cos(), 0., angle.sin());
        for r in 1..=56 {
            let p = eye.add(step.scale(r as f64)).block();
            let Some(b) = w.block(p) else { break };
            if b.passable() {
                continue;
            }
            if b.id.ends_with("_log")
                && logs
                    .iter()
                    .any(|id| id.trim_start_matches("minecraft:") == b.id)
                && !near_threat(s, p.center())
            {
                hits.push(p);
            }
            break;
        }
    }
    hits.sort_by_key(|p| p.dist_sqr(s.feet()));
    let mut checked = Vec::new();
    for p in hits {
        if checked.contains(&p) {
            continue;
        }
        if level_lane(w, s.feet(), p) && crate::clear_area::visible_target(w, eye, p) {
            return Some(p);
        }
        checked.push(p);
        if checked.len() == 8 {
            break;
        }
    }
    None
}

fn sightings(s: &Snapshot, w: &dyn BlockView, logs: &[&str]) -> Vec<BlockPos> {
    let mut hits = Vec::new();
    let eye = s.eye();
    // Stagger samples on successive surveys so narrow trunks between rays
    // aren't permanently missed. Keep cardinal rays for straight approaches.
    for i in 0..80 {
        let phase = if i % 20 == 0 {
            0.
        } else {
            (s.tick % 7) as f64 / 7.
        };
        let angle = (i as f64 + phase) * std::f64::consts::TAU / 80.;
        for slope in [0., 0.12, -0.12, 0.27, -0.35, 0.55, -0.65] {
            let step = Vec3::new(angle.cos(), slope, angle.sin());
            for r in 1..=56 {
                let p = eye.add(step.scale(r as f64)).block();
                let Some(b) = w.block(p) else { break };
                if b.passable() {
                    continue;
                }
                let trunk = b.id.ends_with("_log")
                    && logs
                        .iter()
                        .any(|id| id.trim_start_matches("minecraft:") == b.id);
                let canopy =
                    b.id.ends_with("_leaves") && logs.iter().any(|log| canopy_matches(log, &b.id));
                if (trunk || canopy) && !near_threat(s, p.center()) {
                    hits.push((p.dist_sqr(s.feet()) + if trunk { 0 } else { 100 }, p));
                }
                break;
            }
        }
    }
    hits.sort_by_key(|h| h.0);
    hits.dedup();
    // Sampling can skip a thin obstruction. Confirm visibility before using
    // the bearing and avoid spending all path attempts on one crown.
    let mut seen = Vec::new();
    for (_, p) in hits.into_iter().take(24) {
        if seen.iter().all(|q: &BlockPos| q.dist_sqr(p) > 36)
            && crate::clear_area::visible_target(w, eye, p)
        {
            seen.push(p);
            if seen.len() == 3 {
                break;
            }
        }
    }
    let start = s.feet();
    if let Some(i) = seen.iter().position(|&p| level_lane(w, start, p)) {
        seen.swap(0, i);
    } else if (!seen.is_empty()
        || s.integrated
            && s.inventory.iter().take(36).flatten().all(|i| i.count == 0)
            && w.block(start.down())
                .is_some_and(|b| matches!(b.id.as_str(), "grass_block" | "dirt")))
        && let Some(p) = level_trunk(s, w, logs)
    {
        seen.retain(|q| q.dist_sqr(p) > 36);
        seen.insert(0, p);
        seen.truncate(3);
    }
    seen
}

#[derive(Default)]
pub(super) struct Memory {
    probe: Option<u64>,
    logs: Vec<Witness>,
    empty: std::collections::VecDeque<(BlockPos, u64)>,
    pub(super) empty_dunes: std::collections::VecDeque<(u64, BlockPos)>,
}

struct Witness {
    log: BlockPos,
    id: String,
    stance: BlockPos,
    tick: u64,
    legs: u8,
    previous: Option<BlockPos>,
    failed: Option<u64>,
}

impl Forage {
    /// Keep only observations, never a pending pursuit, pickup or movement
    /// order. Do not reset witness age or restore spent route attempts.
    pub(crate) fn reset_after_death(&mut self, s: &Snapshot, enabled: bool) {
        let mut next = Self::default();
        if enabled
            && s.dead
            && s.in_world
            && s.integrated
            && !s.creative
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s
                .entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
        {
            next.timber.logs = std::mem::take(&mut self.timber.logs);
            next.timber.empty = std::mem::take(&mut self.timber.empty);
        }
        *self = next;
    }

    /// A short anti-stall history misses loops around a whole treeless plain.
    /// Record actual empty survey origins only. Rank headings, never goals:
    /// the normal dry walk still checks all footing, threats and permissions.
    pub(crate) fn timber_bearing(&mut self, s: &Snapshot, bearing: f64, span: f64) -> f64 {
        let origin = s.feet();
        let empty = &mut self.timber.empty;
        empty.retain(|&(q, t)| {
            s.tick.checked_sub(t).is_some_and(|age| age < 24_000) && origin.dist_sqr(q) > 36
        });
        if empty.len() >= 96 {
            empty.pop_front();
        }
        empty.push_back((origin, s.tick));
        if empty.len() < 6 {
            return bearing;
        }
        let radius = span.clamp(8., 24.);
        let score = |angle: f64| {
            let (sin, cos) = angle.sin_cos();
            let clearance = |distance: f64| {
                let end = origin.offset(
                    (distance * cos).round() as i32,
                    0,
                    (distance * sin).round() as i32,
                );
                empty
                    .iter()
                    .filter(|(p, _)| p.y.abs_diff(origin.y) <= 12 && *p != origin)
                    .map(|(p, _)| {
                        let dx = i64::from(p.x) - i64::from(end.x);
                        let dz = i64::from(p.z) - i64::from(end.z);
                        dx * dx + dz * dz
                    })
                    .min()
                    .unwrap_or(1024)
            };
            // Don't turn on an ordinary clean leg. Break ties in favor of
            // continuity; a crowded next leg outweighs a speculative horizon.
            clearance(radius).min(225) * 4 + clearance(2. * radius).min(625)
        };
        let mut best = (score(bearing), bearing);
        if best.0 < 1200 {
            for turn in [0.8, -0.8, 1.6, -1.6, 2.4, -2.4, std::f64::consts::PI] {
                let candidate = score(bearing + turn);
                if candidate > best.0 + 50 {
                    best = (candidate, bearing + turn);
                }
            }
        }
        best.1
    }

    /// Keep a handful of actual harvest positions, including the newly exposed
    /// log above a partially cut trunk. Never infer timber from leaves.
    pub(crate) fn observe_timber(&mut self, s: &Snapshot, w: &dyn BlockView) {
        let mem = &mut self.timber;
        if !s.in_world
            || s.dead
            || mem.probe.is_some_and(|t| s.tick < t)
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        {
            *mem = Memory::default();
            return;
        }
        if mem.probe.is_some_and(|t| s.tick - t < 8) || !s.on_ground || s.vehicle_id.is_some() {
            return;
        }
        mem.probe = Some(s.tick);
        let stance = s.feet();
        if stance.y < 48
            || !can_survey(s, w, None)
            || near_threat(s, s.pos)
            || !w
                .block(stance.down())
                .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("_log"))
        {
            return;
        }
        for x in -1..=1 {
            for z in -1..=1 {
                for y in 0..=5 {
                    let log = stance.offset(x, y, z);
                    let Some(b) = w.block(log) else { continue };
                    if !b.id.ends_with("_log")
                        || b.id.starts_with("stripped_")
                        || interact::exposed_hit(w, s.eye(), log).is_none()
                    {
                        continue;
                    }
                    mem.logs
                        .retain(|old| old.log.x != log.x || old.log.z != log.z);
                    if mem.logs.len() == 6 {
                        mem.logs.remove(0);
                    }
                    mem.logs.push(Witness {
                        log,
                        id: b.id,
                        stance,
                        tick: s.tick,
                        legs: 0,
                        previous: None,
                        failed: None,
                    });
                    break;
                }
            }
        }
    }

    /// Return a dry Goal::Block waypoint toward a visible requested tree.
    /// Pass the campaign's normalized lookFor IDs. None leaves exploration
    /// to the caller, including when the only tree is across a river.
    pub(crate) fn tree_waypoint(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        logs: &[&str],
        span: f64,
        exit: Option<BlockPos>,
    ) -> Option<BlockPos> {
        self.tree_route(s, w, logs, span, exit).map(|(q, _)| q)
    }

    /// Return the checked prefix with the waypoint. A long search can
    /// consume the tick's entire planning slice; never require another
    /// A* pass to reconstruct an already verified, edit-free dry walk.
    pub(crate) fn tree_route(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        logs: &[&str],
        span: f64,
        exit: Option<BlockPos>,
    ) -> Option<(BlockPos, Vec<crate::path::Move>)> {
        if !can_survey(s, w, exit) || !logs.iter().any(|id| id.ends_with("_log")) {
            return None;
        }
        let origin = s.feet();
        let ctx = dry_context(w);
        // Compare full route costs, not straight-line distances. A nearby
        // canopy on the wrong side of a ravine can be an expensive detour.
        let mut candidates = Vec::new();
        for p in sightings(s, w, logs) {
            // Search for ground beside the sighting, never for a path onto
            // the trunk itself. Include the downhill side of tall canopies.
            let mut stands = Vec::new();
            for (x, z) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (2, 0),
                (-2, 0),
                (0, 2),
                (0, -2),
            ] {
                for y in (-10..=1).rev() {
                    let q = p.offset(x, y, z);
                    if safe(w, q)
                        && w.block(q.down())
                            .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("_log"))
                        && !near_threat(s, q.center())
                    {
                        stands.push(Goal::Block(q));
                        break;
                    }
                }
            }
            if stands.is_empty() {
                continue;
            }
            let canopy = w.block(p).is_some_and(|b| b.id.ends_with("_leaves"));
            candidates.push((p, Goal::Any(stands), canopy, None));
        }
        // Recheck only witnessed coordinates. A stale, unloaded or occluded
        // remnant cannot justify a return trip. At most one extra path search.
        self.timber.logs.retain(|t| {
            s.tick >= t.tick
                && s.tick - t.tick <= 12_000
                && t.legs < 8
                && w.block(t.log).is_some_and(|b| b.id == t.id)
        });
        let eye = s.eye().sub(s.pos);
        if let Some((i, t)) = self
            .timber
            .logs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                let d = t.stance.dist_sqr(origin);
                (16..=96 * 96).contains(&d)
                    && t.previous.is_none_or(|prev| d < t.stance.dist_sqr(prev))
                    && logs
                        .iter()
                        .any(|id| id.trim_start_matches("minecraft:") == t.id)
                    && safe(w, t.stance)
                    && !near_threat(s, t.log.center())
                    && interact::exposed_hit(w, t.stance.bottom_center().add(eye), t.log).is_some()
            })
            // One flooded approach must not consume the sole path probe
            // every leg when a second witnessed stance is still usable.
            .min_by_key(|(_, t)| {
                (
                    t.failed.is_some_and(|t| s.tick.saturating_sub(t) < 200),
                    t.stance.dist_sqr(origin),
                )
            })
        {
            candidates.push((t.log, Goal::Block(t.stance), false, Some(i)));
        }
        let mut best = None;
        for (p, goal, canopy, remembered) in candidates {
            // Preserve time to execute a proven approach. Do not spend
            // another 800 nodes chasing a crown whose every stance is
            // several floors below this plateau.
            if best.is_some()
                && matches!(&goal, Goal::Any(stands)
                if stands.iter().all(|g| matches!(g, Goal::Block(q) if q.y < origin.y - 3)))
            {
                continue;
            }
            let mut route = path::plan(
                &ctx,
                origin,
                &goal,
                if remembered.is_some() { 1600 } else { 800 },
            );
            if !safe_route(s, w, &route) {
                if let Some(i) = remembered {
                    self.timber.logs[i].failed = Some(s.tick);
                }
                continue;
            }
            if let Some((index, q)) = route
                .moves
                .iter()
                .map(|m| m.to)
                .enumerate()
                .take_while(|(_, q)| {
                    // Campaign surface walks reject a whole path if any tread
                    // is more than three below its start. Re-survey on the
                    // way down instead of replacing a good trail with a turn.
                    q.y >= origin.y - 3
                        && q.bottom_center()
                            .sub(origin.bottom_center())
                            .horizontal_length()
                            <= span.min(16.5)
                })
                .last()
                && q.dist_sqr(p) < origin.dist_sqr(p)
                && !(self.survey_dimension == s.dimension
                    && (self.last_choice == Some(q)
                        || self
                            .surveys
                            .iter()
                            .rev()
                            .take(3)
                            .any(|old| old.dist_sqr(q) <= 1)))
            {
                // Ten blocks' worth of uncertainty for foliage alone, in ticks.
                let cost = route.cost + if canopy { 36. } else { 0. };
                if best.as_ref().is_none_or(|(old, _, _, _)| cost < *old) {
                    route.moves.truncate(index + 1);
                    best = Some((cost, q, remembered, route.moves));
                }
            }
        }
        // Only mark an actual unsuccessful first-wood survey. A full pack,
        // a later resupply, or a food order must keep ordinary priorities.
        let misses = &mut self.timber.empty_dunes;
        if best.is_none()
            && self.allow_kitchen
            && s.integrated
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.health >= 16.
            && s.food >= 16
            && s.inventory.iter().take(36).flatten().all(|i| i.count == 0)
            && w.block(origin.down()).is_some_and(|b| {
                sand(&b.id) || matches!(b.id.as_str(), "sandstone" | "red_sandstone")
            })
        {
            misses.retain(|&(t, _)| s.tick >= t && s.tick - t < 2400);
            if let Some((tick, p)) = misses.back_mut()
                && p.dist_sqr(origin) < 25
            {
                *tick = s.tick;
            } else {
                if misses.len() == 20 {
                    misses.pop_front();
                }
                misses.push_back((s.tick, origin));
            }
        } else {
            misses.clear();
        }
        let (_, q, remembered, moves) = best?;
        if let Some(i) = remembered {
            let t = &mut self.timber.logs[i];
            t.previous = Some(origin);
            t.failed = None;
            t.legs += 1;
        }
        self.record_survey(s);
        self.last_choice = Some(q);
        Some((q, moves))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn colored_poplar_crowns_are_specific_to_the_requested_species() {
        for leaves in [
            "red_poplar_leaves",
            "orange_poplar_leaves",
            "yellow_poplar_leaves",
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.world.set(BlockPos::new(28, 68, 0), leaves);
            let s = sim.snapshot();
            let mut f = Forage::default();
            assert!(
                f.tree_waypoint(&s, &sim.world, &["oak_log", "spruce_log"], 16., None)
                    .is_none()
            );
            assert!(
                f.tree_waypoint(&s, &sim.world, &["minecraft:poplar_log"], 16., None)
                    .is_some_and(|p| p.x >= 14)
            );
        }
        assert!(!canopy_matches("poplar_log", "blue_poplar_leaves"));
        assert!(!canopy_matches("poplar_log", "poplar_leaves"));
        assert!(canopy_matches("spruce_log", "spruce_leaves"));
    }

    #[test]
    fn snowy_downhill_approach_resurveys_before_the_surface_drop_limit() {
        for wood in ["spruce", "poplar"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 70., 0.5));
            let log = format!("{wood}_log");
            for x in -5i32..=18 {
                let level = 70 - (x.max(0) / 2).min(6);
                for z in -7..=7 {
                    for y in 64..level {
                        sim.world.set(BlockPos::new(x, y, z), "dirt");
                    }
                    sim.world.set(BlockPos::new(x, level, z), "snow[layers=1]");
                }
            }
            for y in 64..=72 {
                sim.world.set(BlockPos::new(14, y, 0), &log);
            }
            let mut s = sim.snapshot();
            let mut f = Forage::default();
            for _ in 0..2 {
                let q = f
                    .tree_waypoint(&s, &sim.world, &[log.as_str()], 16., None)
                    .unwrap();
                assert!(q.x > s.feet().x && q.y >= s.feet().y - 3 && safe(&sim.world, q));
                s.pos = q.bottom_center();
            }
            assert!(s.feet().x >= 12);
            assert!(
                f.tree_waypoint(&s, &sim.world, &[log.as_str()], 16., None)
                    .is_none()
            );
        }
    }

    #[test]
    fn a_witnessed_overhead_log_guides_a_dry_return_after_mining() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let p = BlockPos::new(0, 67, 0);
        sim.world.set(p, "oak_log");
        let mut s = sim.snapshot();
        let mut f = Forage::default();
        f.observe_timber(&s, &sim.world);
        s.tick += 5300;
        s.pos = Vec3::new(73.5, 64., 0.5);
        let route = |f: &mut Forage, s: &Snapshot, w: &GridWorld| {
            f.tree_waypoint(s, w, &["minecraft:oak_log"], 16., None)
        };
        assert_eq!(route(&mut Forage::default(), &s, &sim.world), None);
        assert_eq!(
            f.tree_waypoint(&s, &sim.world, &["spruce_log"], 16., None),
            None
        );
        let mut flooded = sim.world.clone();
        flooded.limit = 80;
        for z in -80..=80 {
            flooded.set(BlockPos::new(39, 63, z), "water");
        }
        assert_eq!(route(&mut f, &s, &flooded), None);
        let q = route(&mut f, &s, &sim.world).unwrap();
        assert!((57..73).contains(&q.x));
        assert_eq!(route(&mut f, &s, &sim.world), None);
        s.pos = q.bottom_center();
        assert!(route(&mut f, &s, &sim.world).is_some_and(|leg| leg.x < q.x));
    }

    #[test]
    fn respawn_preserves_only_eligible_unspent_timber_observations() {
        for case in [
            "alive_log",
            "spent",
            "expired",
            "disabled",
            "remote",
            "blocked",
            "wrong_dimension",
            "exhausted",
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(70.5, 64., 0.5));
            let p = BlockPos::new(70, 67, 0);
            sim.world.set(p, "oak_log");
            let mut s = sim.snapshot();
            let mut f = Forage::default();
            s.integrated = case != "remote";
            f.observe_timber(&s, &sim.world);
            f.last_choice = Some(s.feet());
            if case == "exhausted" {
                f.timber.logs[0].legs = 8;
            }
            if case == "wrong_dimension" {
                s.dimension = "the_nether".into();
            }
            s.dead = true;
            s.tick += 11800;
            f.reset_after_death(&s, case != "disabled");
            assert!(f.last_choice.is_none());
            s.dead = false;
            s.dimension = "overworld".into();
            s.pos = Vec3::new(0.5, 64., 0.5);
            match case {
                "spent" => sim.world.set(p, "air"),
                "expired" => s.tick += 201,
                "blocked" => sim.world.set(p.down(), "stone"),
                _ => {}
            }
            let q = f.tree_waypoint(&s, &sim.world, &["oak_log"], 16., None);
            assert_eq!(q.is_some(), case == "alive_log", "{case}");
            if let Some(q) = q {
                assert!(q.x > 8);
                assert!(
                    f.tree_waypoint(&s, &sim.world, &["oak_log"], 16., None)
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn a_blocked_remnant_yields_the_next_probe_to_another_verified_trunk() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(70.5, 64., 0.5));
        let mut s = sim.snapshot();
        let mut f = Forage::default();
        for x in [70, -75] {
            s.pos.x = f64::from(x) + 0.5;
            sim.world.set(BlockPos::new(x, 67, 0), "oak_log");
            s.tick += 10;
            f.observe_timber(&s, &sim.world);
        }
        s.pos.x = 0.5;
        sim.world.limit = 80;
        for z in -80..=80 {
            sim.world.set(BlockPos::new(35, 63, z), "water");
        }
        assert!(
            f.tree_waypoint(&s, &sim.world, &["oak_log"], 16., None)
                .is_none()
        );
        s.tick += 50;
        assert!(
            f.tree_waypoint(&s, &sim.world, &["oak_log"], 16., None)
                .is_some_and(|q| q.x < 0)
        );
    }

    #[test]
    fn empty_surveys_outlive_one_respawn_without_forcing_a_permanent_turn() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)).snapshot();
            let mut f = Forage::default();
            s.integrated = true;
            let bearing = f64::from(z).atan2(f64::from(x));
            let start = s.feet();
            for i in 1..=6 {
                s.pos = start.offset(x * i * 16, 0, z * i * 16).bottom_center();
                assert_eq!(f.timber_bearing(&s, bearing, 16.), bearing);
                s.tick += 200;
            }
            s.dead = true;
            f.reset_after_death(&s, true);
            s.dead = false;
            s.pos = start.bottom_center();
            assert_ne!(f.timber_bearing(&s, bearing, 16.), bearing);
            s.tick += 24001;
            assert_eq!(f.timber_bearing(&s, bearing, 16.), bearing);
            for i in 1..=125 {
                s.pos = start.offset(x * i * 16, 0, z * i * 16).bottom_center();
                f.timber_bearing(&s, bearing, 16.);
            }
            assert_eq!(f.timber.empty.len(), 96);
        }
    }

    #[test]
    fn spent_occluded_or_expired_trunks_do_not_pull_the_scout_back() {
        for case in ["spent", "occluded", "expired", "death", "unloaded"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(70.5, 64., 0.5));
            let p = BlockPos::new(70, 68, 0);
            sim.world.set(p, "oak_log");
            let mut s = sim.snapshot();
            let mut f = Forage::default();
            f.observe_timber(&s, &sim.world);
            assert_eq!(f.timber.logs.len(), 1);
            s.pos = Vec3::new(0.5, 64., 0.5);
            match case {
                "spent" => sim.world.set(p, "air"),
                "occluded" => sim.world.set(p.down(), "stone"),
                "expired" => s.tick += 12_001,
                "death" => {
                    s.dead = true;
                    f.observe_timber(&s, &sim.world);
                    s.dead = false;
                }
                _ => sim.world.limit = 60,
            }
            assert_eq!(
                f.tree_waypoint(&s, &sim.world, &["oak_log"], 16., None),
                None,
                "{case}"
            );
        }
    }

    #[test]
    fn narrow_trunk_across_a_plateau_beats_three_trees_below_the_cliff() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 72., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        let w = &mut sim.world;
        for x in -13..=45 {
            for z in -13..=32 {
                w.set(BlockPos::new(x, 71, z), "grass_block");
            }
        }
        // A single trunk at the offset of the elevated oak replay.
        // A low rise crosses the line of sight below eye height.
        for y in 72..=77 {
            w.set(BlockPos::new(39, y, 27), "oak_log");
        }
        for x in 28..=32 {
            for z in 19..=22 {
                w.set(BlockPos::new(x, 72, z), "grass_block");
            }
        }
        // Each is visible and has a dry harvest site eight below.
        for (x, z) in [(-18, 0), (0, -18), (-18, -18)] {
            for y in 64..=74 {
                w.set(BlockPos::new(x, y, z), "oak_log");
            }
        }
        for tick in 0..7 {
            s.tick = tick;
            let goals = sightings(&s, w, &["oak_log"]);
            assert!(goals.len() <= 3);
            assert!(
                matches!(goals.first(), Some(p) if p.x==39 && p.z==27),
                "{tick}: {goals:?}"
            );
        }
        let choice = Forage::default()
            .tree_waypoint(&s, w, &["oak_log"], 16., None)
            .unwrap();
        assert!(choice.x > 0 && choice.z > 0 && choice.y == 72, "{choice:?}");
        // Neither a thin occluder nor a missing approach is authorization
        // to guide toward an unconfirmed far log.
        for z in 0..=30 {
            w.set(BlockPos::new(15, 73, z), "stone");
        }
        assert!(level_trunk(&s, w, &["oak_log"]).is_none());
        for z in 0..=30 {
            w.set(BlockPos::new(15, 73, z), "air");
            w.set(BlockPos::new(15, 71, z), "water");
        }
        assert!(level_trunk(&s, w, &["oak_log"]).is_none());
    }

    #[test]
    fn shorter_dry_walk_beats_nearer_trunk_across_a_river_bend() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for y in 64..=67 {
            sim.world.set(BlockPos::new(9, y, 0), "oak_log");
            sim.world.set(BlockPos::new(0, y, -14), "oak_log");
        }
        for z in -9..=9 {
            sim.world.set(BlockPos::new(4, 63, z), "water");
        }
        let q = Forage::default()
            .tree_waypoint(&sim.snapshot(), &sim.world, &["oak_log"], 16., None)
            .unwrap();
        assert_eq!(q, BlockPos::new(0, 64, -12));
    }
}

#[cfg(test)]
mod survey_regression;
