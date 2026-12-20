//! Seek dry ground beyond the local survey when every reachable nearby
//! bearing has gone stale. Never treat the remembered gate path as a goal.
use super::*;
use crate::path::MoveKind;
use std::cell::Cell;
mod bend;
pub(super) use bend::Bend;

const READ_LIMIT: usize = 16_384;

pub(super) struct Probe<'a>(pub(super) &'a dyn BlockView, pub(super) Cell<usize>);
impl BlockView for Probe<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        let n = self.1.get();
        if n >= READ_LIMIT {
            return None;
        }
        self.1.set(n + 1);
        self.0.block(p)
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
}

// Require the whole route, even though checked_leg issues at most
// eighteen moves. A descent needs head clearance on the reverse jump.
// Never rely on a diagonal with an open corner over a pit.
pub(super) fn route(s: &Snapshot, w: &dyn BlockView, to: BlockPos) -> Option<(BlockPos, Step)> {
    if !open_turn(s, w, to) || piglin_exposure(s, to) || exposed(s, to) {
        return None;
    }
    let safe = |p: BlockPos| {
        dry(w, p)
            && protected_deck(w, p)
            && w.block(p.down())
                .is_some_and(|b| b.full() && !b.unsafe_floor && !b.dangerous)
            && !near_piglin(s, p, false)
            && !s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.fuse_lit || e.targeting_me || e.is_player)
                    && e.pos.distance_sqr(p.center()) < 64.
            })
    };
    let origin = travel_origin(s, w);
    if !safe(origin) {
        return None;
    }
    let step = checked_leg(s, w, to, false, |r| {
        if r.moves.len() > 36 {
            return false;
        }
        let dest = r.moves[r.moves.len().min(18) - 1].to;
        if dest.dist_sqr(to) >= origin.dist_sqr(to)
            || exposed(s, dest)
            || piglin_exposure(s, dest)
            || !open_turn(s, w, dest)
        {
            return false;
        }
        r.moves.iter().all(|m| {
            safe(m.to)
                && match m.kind {
                    MoveKind::Traverse => true,
                    MoveKind::Diagonal => {
                        safe(BlockPos::new(m.from.x, m.from.y, m.to.z))
                            && safe(BlockPos::new(m.to.x, m.to.y, m.from.z))
                    }
                    MoveKind::Descend | MoveKind::Ascend => {
                        let low = if m.from.y < m.to.y { m.from } else { m.to };
                        w.block(low.up().up()).is_some_and(|b| b.is_air())
                    }
                    _ => false,
                }
        })
    })?;
    let p = BlockPos::new(
        step.1.i("x")? as i32,
        step.1.i("y")? as i32,
        step.1.i("z")? as i32,
    );
    Some((p, step))
}

// A single step out of a depression may lead to a shelf many levels
// higher. The level grids cannot discover it, even on an unvisited route.
pub(in crate::endgame) fn notched(s: &Snapshot, w: &dyn BlockView, f: BlockPos) -> bool {
    let axes = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    shelf_ready(s)
        && dry(w, f)
        && w.block(f.up().up()).is_some_and(|b| b.is_air())
        && !axes.into_iter().any(|(x, z)| dry(w, f.offset(x, 0, z)))
        && axes.into_iter().any(|(x, z)| dry(w, f.offset(x, 1, z)))
}

fn shelf_ready(s: &Snapshot) -> bool {
    shelf_blocker(s).is_none()
}

fn shelf_blocker(s: &Snapshot) -> Option<&'static str> {
    if !s.integrated
        || !s.in_world
        || s.creative
        || s.dead
        || s.dimension.trim_start_matches("minecraft:") != "the_nether"
    {
        Some("world")
    } else if !s.on_ground || !s.pos.is_finite() || s.in_lava || s.in_water || s.on_fire {
        Some("footing")
    } else if !(s.health >= 14.) || s.food < 12 || s.hurt_time != 0 || s.damage_taken != 0. {
        Some("condition")
    } else if s.screen_open || s.using_item || s.vehicle.is_some() || s.vehicle_id.is_some() {
        Some("busy")
    } else if s
        .players
        .iter()
        .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player)
    {
        Some("not_solo")
    } else {
        None
    }
}

impl Coverage {
    // A pursuit can finish beyond two bends with every nearby tile already
    // visited. A blaze indicates the hunt is still local, but its coordinates
    // never choose the destination. Only return to masonry we walked on.
    fn revisit_deck(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        f: BlockPos,
    ) -> Option<(BlockPos, Step)> {
        if s.tick < self.deck_retry
            || masonry(w, f.down())
            || !s.entities.iter().any(|e| {
                e.alive
                    && !e.is_player
                    && !e.custom_named
                    && !e.tamed
                    && e.short_kind() == "blaze"
                    && e.health.is_none_or(|v| v > 0.)
                    && e.pos.distance_sqr(s.pos) <= 32. * 32.
            })
        {
            return None;
        }
        // Even a completely blocked return must leave the next probe's
        // entire read budget available for an ordinary frontier search.
        self.deck_retry = s.tick.saturating_add(160);
        let mut decks: Vec<_> = self
            .samples
            .iter()
            .rev()
            .copied()
            .filter(|&p| {
                (36..=24 * 24).contains(&p.dist_sqr(f))
                    && p.y.abs_diff(f.y) <= 3
                    && masonry(w, p.down())
                    && connected(w, p.down())
                    && dry(w, p)
                    && !exposed(s, p)
                    && !piglin_exposure(s, p)
            })
            .collect();
        decks.sort_by_key(|p| p.dist_sqr(f));
        for target in decks.into_iter().take(3) {
            if let Some((stop, step)) = route(s, w, target) {
                self.pending = (stop != target).then_some((stop, target, s.tick));
                self.deck_retry = s.tick.saturating_add(800);
                return Some((stop, step));
            }
        }
        None
    }

    // On a finite shelf all 4/8/14-block rays can fall inside prior visit
    // exclusions, with no 24-block frontier and no walls for alley_exit.
    // Return to an interior junction rather than clearing visit history or
    // relaxing hazard checks. Only called when *no* survey move survived.
    pub(in crate::endgame) fn shelf_turn(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<(BlockPos, Step)> {
        if let Some(reason) = shelf_blocker(s) {
            self.shelf_probe = Some((s.tick, reason));
            self.shelf_wait = None;
            return None;
        }
        let f = travel_origin(s, w);
        let Some((_, retry, phase)) = self.shelf_wait.filter(|(at, _, _)| *at == f) else {
            let first = if notched(s, w, f) { 4 } else { 0 };
            self.shelf_probe = Some((
                s.tick,
                if first == 4 {
                    "notch_wait"
                } else {
                    "grid_wait"
                },
            ));
            self.shelf_wait = Some((f, s.tick.saturating_add(24), first));
            return None;
        };
        if s.tick < retry {
            return None;
        }
        self.shelf_wait = Some((f, s.tick.saturating_add(80), (phase + 1) % 5));
        self.shelf_turns
            .retain(|&(_, t)| s.tick.checked_sub(t).is_some_and(|age| age < 1200));
        let probe = Probe(w, Cell::new(0));
        let w = &probe;
        // Once per rotation (first in a notch), spend one probe on
        // connected cardinal turns without relaxing diagonal clearance.
        if phase == 4 {
            let result = self.find_bend(s, w, f);
            if result.is_some() {
                self.shelf_probe = Some((s.tick, "bend_started"));
            } else if w.1.get() >= READ_LIMIT {
                self.shelf_probe = Some((s.tick, "read_limit"));
            }
            return result;
        }
        self.shelf_probe = Some((s.tick, "grid_miss"));
        let pad =
            |p: BlockPos| dry(w, p) && w.block(p.down()).is_some_and(|b| b.full() && !b.falls);
        let mut options = Vec::new();
        // Shift both axes across rejections so a narrow pad between
        // probes gets a turn without quadrupling the per-frame work.
        for x in (-12 + i32::from(phase % 2)..=12).step_by(2) {
            for z in (-12 + i32::from(phase / 2)..=12).step_by(2) {
                if !(25..=144).contains(&(x * x + z * z)) {
                    continue;
                }
                for y in [0, 1, -1, 2, -2] {
                    let p = f.offset(x, y, z);
                    if self.shelf_turns.iter().any(|&(q, _)| q.dist_sqr(p) < 25)
                        || !pad(p)
                        || exposed(s, p)
                        || piglin_exposure(s, p)
                    {
                        continue;
                    }
                    // Enough floor to stop after a turn. Prefer additional
                    // ways out over a longer trip to another precipice.
                    if !(-1..=1).all(|dx| (-1..=1).all(|dz| pad(p.offset(dx, 0, dz)))) {
                        continue;
                    }
                    let exits = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .into_iter()
                        .filter(|&(dx, dz)| pad(p.offset(2 * dx, 0, 2 * dz)))
                        .count();
                    if exits >= 3 {
                        let score = 160 * exits as i64 + f.dist_sqr(p) - 10 * i64::from(y.abs());
                        options.push((score, p));
                    }
                    break;
                }
            }
        }
        options.sort_unstable();
        let mut attempted = Vec::new();
        for (_, p) in options.into_iter().rev() {
            if attempted.iter().any(|&q| p.dist_sqr(q) < 9) {
                continue;
            }
            attempted.push(p);
            if let Some((stop, step)) = route(s, w, p).filter(|(stop, _)| *stop == p) {
                while self.shelf_turns.len() > 10 {
                    self.shelf_turns.pop_front();
                }
                self.shelf_turns.extend([(f, s.tick), (stop, s.tick)]);
                self.shelf_probe = Some((s.tick, "grid_route"));
                return Some((stop, step));
            }
            if attempted.len() >= 4 {
                break;
            }
        }
        None
    }

    pub(in crate::endgame) fn escape(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stale: bool,
        phase: u32,
    ) -> Option<(BlockPos, Step)> {
        let pending = self.pending.take();
        if let Some(bend) = self.bend.take() {
            let result = self.resume_bend(s, &Probe(w, Cell::new(0)), bend);
            self.shelf_probe = Some((
                s.tick,
                match (&result, &self.bend) {
                    (None, _) => "bend_invalidated",
                    (Some(_), None) => "final_leg",
                    _ => "bend_next",
                },
            ));
            return result;
        }
        if self.samples.len() < 6
            || !s.on_ground
            || s.health < 14.
            || s.food < 12
            || s.in_lava
            || s.on_fire
            || s.in_water
            || s.damage_taken > 0.
            || s.hurt_time > 0
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !stale && pending.is_none()
        {
            return None;
        }
        let probe = Probe(w, Cell::new(0));
        let w = &probe;
        let f = travel_origin(s, w);
        if let Some((stop, target, tick)) = pending
            && f == stop
            && s.tick.checked_sub(tick).is_some_and(|v| v <= 300)
        {
            // Interrupted travel, changed terrain and newly arrived patrols
            // cancel the continuation rather than steering on stale evidence.
            return route(s, w, target).filter(|(p, _)| *p == target);
        }
        if !stale
            || self
                .probe_tick
                .is_some_and(|t| s.tick.checked_sub(t).is_some_and(|age| age < 80))
        {
            return None;
        }
        self.probe_tick = Some(s.tick);
        if let Some(step) = self.revisit_deck(s, w, f) {
            return Some(step);
        }
        // A distant isolated ledge can win the novelty ranking on every
        // pass. Rotating the tie breaker alone never reaches a lower-ranked
        // corridor. Defer only approaches we actually checked from nearby.
        self.missed_frontiers
            .retain(|&(_, _, tick)| s.tick.checked_sub(tick).is_some_and(|dt| dt < 800));
        let mut options = Vec::new();
        for i in 0..16 {
            let angle = i as f64 * std::f64::consts::TAU / 16.;
            let (z, x) = angle.sin_cos();
            for r in [24., 30.] {
                let at = f.offset((x * r).round() as i32, 0, (z * r).round() as i32);
                for y in [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6, 7, -7, 8, -8] {
                    let p = at.offset(0, y, 0);
                    if !dry(w, p) {
                        continue;
                    }
                    if self
                        .missed_frontiers
                        .iter()
                        .any(|&(from, to, _)| from.dist_sqr(f) <= 36 && to.dist_sqr(p) <= 16)
                    {
                        continue;
                    }
                    let nearest = self.samples.iter().map(|q| q.dist_sqr(p)).min()?;
                    if nearest >= 100 && !exposed(s, p) && !piglin_exposure(s, p) {
                        let fresh = nearest.min(24 * 24);
                        let rank = fresh
                            - 12 * i64::from(y.abs())
                            - if open_bearing(w, f, angle) { 0 } else { 200 };
                        options.push((rank, (i + phase % 16) % 16, p));
                    }
                    break;
                }
            }
        }
        options.sort_unstable();
        for (_, _, target) in options.into_iter().rev().take(2) {
            if probe.1.get() >= READ_LIMIT {
                break;
            }
            if let Some((stop, step)) = route(s, w, target) {
                if stop != target {
                    self.pending = Some((stop, target, s.tick));
                }
                return Some((stop, step));
            }
            if self.missed_frontiers.len() >= 16 {
                self.missed_frontiers.pop_front();
            }
            self.missed_frontiers.push_back((f, target, s.tick));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    fn worn_lane(dx: i32, dz: i32) -> (Snapshot, GridWorld, Coverage) {
        let f = BlockPos::new(0, 64, 0);
        let mut w = GridWorld::flat();
        w.ground = 0;
        for x in -16..=34 {
            for z in -2..=2 {
                w.set(f.offset(x * dx - z * dz, -1, x * dz + z * dx), "netherrack");
            }
        }
        let sim = Sim::new(w, f.bottom_center());
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        let mut coverage = Coverage::default();
        for k in [-15, -10, -5, 0, 5, 10, 15, 10, 5, 0] {
            s.pos = f.offset(dx * k, 0, dz * k).bottom_center();
            coverage.record(&s, &sim.world);
        }
        (s, sim.world, coverage)
    }

    #[test]
    fn all_local_goals_spent_preserves_the_second_leg_to_new_terrain() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, -1), (0, 1)] {
            let (mut s, w, coverage) = worn_lane(dx, dz);
            let f = s.feet();
            let mut policy = Endgame {
                nether_coverage: coverage,
                ..Default::default()
            };
            for i in [-14, -8, -4, 4, 8, 14] {
                policy.visit(f.offset(i * dx, 0, i * dz));
            }
            assert!(policy.surface_leg(&s, &w, None).is_none());
            let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "baritone.goto");
            for k in [
                "allowBreak",
                "allowPlace",
                "allowParkour",
                "allowSprint",
                "allowWater",
            ] {
                assert_eq!(args.b(k), Some(false));
            }
            let (stop, target, _) = policy.nether_coverage.pending.unwrap();
            assert_eq!(stop, f.offset(dx * 18, 0, dz * 18));
            assert_eq!(target, f.offset(dx * 30, 0, dz * 30));
            s.pos = stop.bottom_center();
            s.tick += 100;
            let (dest, _) = policy.nether_coverage.escape(&s, &w, false, 2).unwrap();
            assert_eq!(dest, target);
            assert!(policy.nether_coverage.pending.is_none());
        }
    }

    #[test]
    fn isolated_islands_do_not_permanently_starve_a_connected_corridor() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, mut coverage) = worn_lane(dx, dz);
            let f = s.feet();
            // Both fresh islands outrank the far end of the surveyed
            // corridor. Neither has an onward route or even a second tile.
            for k in [-24, 24] {
                w.set(f.offset(k * dz, -1, k * dx), "netherrack");
            }
            assert!(coverage.escape(&s, &w, true, 1).is_none());
            assert_eq!(coverage.missed_frontiers.len(), 2);
            s.tick += 80;
            let (stop, _) = coverage
                .escape(&s, &w, true, 1)
                .expect("try the next bearing");
            assert_eq!(stop, f.offset(18 * dx, 0, 18 * dz));

            // A failed probe is not permanent coverage. Terrain can change.
            s.tick += 800;
            for k in [-24, 24] {
                w.set(f.offset(k * dz, -1, k * dx), "air");
            }
            assert!(coverage.escape(&s, &w, true, 1).is_some());
            assert!(coverage.missed_frontiers.is_empty());
        }
    }

    #[test]
    fn broken_return_or_a_new_patrol_cancels_the_remaining_route() {
        for issue in ["gap", "lava", "piglin", "interrupted", "late", "hurt"] {
            let (mut s, mut w, mut coverage) = worn_lane(1, 0);
            let (first, _) = coverage.escape(&s, &w, true, 1).unwrap();
            s.pos = first.bottom_center();
            s.tick += 100;
            match issue {
                "gap" => {
                    for z in -2..=2 {
                        w.set(first.offset(6, -1, z), "air");
                    }
                }
                "lava" => w.set(first.offset(12, 0, 0), "lava"),
                "piglin" => s.entities.push(EntityInfo {
                    alive: true,
                    hostile: true,
                    kind: "minecraft:piglin".into(),
                    pos: first.offset(14, 0, 0).bottom_center(),
                    ..Default::default()
                }),
                "interrupted" => s.pos = first.offset(-2, 0, 0).bottom_center(),
                "late" => s.tick += 301,
                _ => s.hurt_time = 3,
            }
            assert!(coverage.escape(&s, &w, false, 2).is_none(), "{issue}");
            assert!(coverage.pending.is_none());
        }
    }

    fn dogleg(dx: i32, dz: i32) -> (Snapshot, GridWorld, Coverage) {
        let (mut s, mut w, coverage) = worn_lane(dx, dz);
        let at = |x, y, z| s.feet().offset(x * dx - z * dz, y, x * dz + z * dx);
        for x in 13..=16 {
            for z in -2..=2 {
                w.set(at(x, -1, z), "nether_bricks");
            }
        }
        // The far blaze is behind the bends. No sight, attack or chase
        // authorization follows from deciding to revisit the old deck.
        for x in [3, 8] {
            for z in -2..=2 {
                if (x == 3 && z <= 0) || (x == 8 && z >= 0) {
                    for y in 0..=3 {
                        w.set(at(x, y, z), "basalt");
                    }
                }
            }
        }
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            kind: "minecraft:blaze".into(),
            pos: at(28, 0, 0).bottom_center(),
            ..Default::default()
        });
        (s, w, coverage)
    }

    #[test]
    fn stale_frontier_can_retrace_a_known_deck_around_opposed_bends() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, -1), (0, 1)] {
            let (mut s, w, mut coverage) = dogleg(dx, dz);
            assert!(coverage.escape(&s, &w, false, 0).is_none());
            let (dest, (tool, args)) = coverage.escape(&s, &w, true, 0).unwrap();
            assert_eq!(dest, s.feet().offset(15 * dx, 0, 15 * dz));
            assert_eq!(tool, "baritone.goto");
            for k in [
                "allowBreak",
                "allowPlace",
                "allowParkour",
                "allowSprint",
                "allowWater",
            ] {
                assert_eq!(args.b(k), Some(false));
            }
            s.tick += 100;
            assert!(coverage.revisit_deck(&s, &w, s.feet()).is_none());
        }
    }

    #[test]
    fn retrace_rejects_unknown_decks_changed_routes_and_ambushes() {
        for issue in ["unvisited", "removed", "lava", "hostile", "no_blaze"] {
            let (mut s, mut w, mut coverage) = dogleg(1, 0);
            let f = s.feet();
            match issue {
                "unvisited" => coverage.samples.retain(|p| p.x < 13),
                "removed" => w.set(f.offset(15, -1, 0), "air"),
                "lava" => {
                    for z in -2..=2 {
                        w.set(f.offset(6, -1, z), "lava");
                    }
                }
                "hostile" => s.entities[0].pos = f.offset(8, 0, -1).bottom_center(),
                _ => s.entities.clear(),
            }
            assert!(coverage.revisit_deck(&s, &w, f).is_none(), "{issue}");
        }
    }

    fn shelf(dx: i32, dz: i32) -> (Snapshot, GridWorld, Endgame) {
        let f = BlockPos::new(31, 64, -17);
        let at = |x, z| f.offset(x * dx - z * dz, 0, x * dz + z * dx);
        let mut w = GridWorld::flat();
        w.ground = 30;
        let mut e = Endgame::default();
        for x in 0..=8 {
            for z in 0..=8 {
                let p = at(x, z);
                w.set(p.down(), "netherrack");
                if x % 4 == 0 && z % 4 == 0 {
                    e.visit(p);
                    e.nether_coverage.samples.push_back(p);
                }
            }
        }
        // Fires block some of the return approaches but leave a dry
        // diagonal back into the shelf. The two other sides drop away.
        w.set(at(0, 3), "fire");
        w.set(at(1, 6), "fire");
        let mut s = Sim::new(w.clone(), f.bottom_center()).snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.integrated = true;
        (s, w, e)
    }

    #[test]
    fn spent_open_shelf_reaches_an_interior_junction_without_editing() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, w, mut e) = shelf(dx, dz);
            let f = s.feet();
            for phase in 0..12 {
                e.nether_bearing = phase;
                assert!(e.surface_leg(&s, &w, None).is_none());
            }
            assert!(alley_exit(&s, &w).is_none());
            assert_eq!(e.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
            s.tick += 24;
            let (tool, args) = e.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "baritone.goto");
            let stop = e.last_survey.unwrap();
            assert_eq!(args.i("x"), Some(stop.x.into()));
            assert_eq!(args.i("z"), Some(stop.z.into()));
            assert!(stop.dist_sqr(f) >= 25);
            for key in [
                "allowBreak",
                "allowPlace",
                "allowWater",
                "allowParkour",
                "allowSprint",
            ] {
                assert_eq!(args.b(key), Some(false));
            }
            assert!((-1..=1).all(|x| (-1..=1).all(|z| dry(&w, stop.offset(x, 0, z)))));
            assert_eq!(e.survey_origin, Some(f));
            s.pos = stop.bottom_center();
            s.tick += 80;
            assert!(e.nether_coverage.shelf_turn(&s, &w).is_none());
            s.tick += 24;
            if let Some((next, _)) = e.nether_coverage.shelf_turn(&s, &w) {
                assert!(next.dist_sqr(f) >= 25 && next.dist_sqr(stop) >= 25);
            }
        }
    }

    #[test]
    fn shelf_probe_shifts_after_a_miss_and_waits_before_rescanning() {
        let (mut s, _, mut e) = shelf(1, 0);
        let f = s.feet();
        let mut w = GridWorld::flat();
        w.ground = 30;
        for x in 0..=9 {
            let width = match x {
                7 => 2,
                6 | 8 => 1,
                _ => 0,
            };
            for z in -width..=width {
                w.set(f.offset(x, -1, z), "netherrack");
            }
        }
        let c = &mut e.nether_coverage;
        for t in [0, 24, 103] {
            s.tick = t;
            assert!(c.shelf_turn(&s, &w).is_none());
        }
        s.tick = 104;
        assert_eq!(c.shelf_turn(&s, &w).unwrap().0, f.offset(7, 0, 0));
    }

    #[test]
    fn shelf_rechecks_hazards_and_does_not_route_across_an_open_cut() {
        for issue in ["gap", "lava", "hurt", "player", "patrol", "changed_world"] {
            let (mut s, mut w, mut e) = shelf(1, 0);
            let c = &mut e.nether_coverage;
            assert!(c.shelf_turn(&s, &w).is_none());
            s.tick += 24;
            match issue {
                "gap" | "lava" => {
                    for k in 0..=8 {
                        for (x, z) in [(2, k), (k, 2)] {
                            w.set(
                                s.feet().offset(x, -1, z),
                                if issue == "gap" { "air" } else { "lava" },
                            );
                        }
                    }
                }
                "hurt" => s.hurt_time = 2,
                "player" => s.players.push(("guest".into(), "guest".into())),
                "patrol" => s.entities.push(EntityInfo {
                    pos: s.pos.add(Vec3::new(3., 0., 2.)),
                    alive: true,
                    hostile: true,
                    kind: "minecraft:piglin_brute".into(),
                    ..Default::default()
                }),
                _ => s.dimension = "minecraft:overworld".into(),
            }
            assert!(c.shelf_turn(&s, &w).is_none(), "{issue}");
        }
    }

    #[test]
    fn sealed_terrain_stays_within_budget_and_does_not_rescan_each_handoff() {
        struct Count<'a>(&'a GridWorld, Cell<usize>);
        impl BlockView for Count<'_> {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let (mut s, mut w, mut coverage) = worn_lane(1, 0);
        for z in -2..=2 {
            for y in 0..=3 {
                w.set(s.feet().offset(6, y, z), "blackstone");
            }
        }
        let view = Count(&w, Cell::new(0));
        assert!(coverage.escape(&s, &view, false, 4).is_none());
        assert_eq!(view.1.get(), 0);
        assert!(coverage.escape(&s, &view, true, 4).is_none());
        let n = view.1.get();
        assert!((1..=READ_LIMIT).contains(&n));
        s.tick += 30;
        assert!(coverage.escape(&s, &view, true, 5).is_none());
        assert!(view.1.get() <= n + 1);
    }
}
