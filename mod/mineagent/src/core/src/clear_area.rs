//! Managed area clearing (`baritone.clear_area`, fleet revision 2026-12-15): scan the loaded
//! cuboid, work top-down in two-level bands, narrow to one level and then one block on a
//! stall, end after 30 s without net progress, and complete only on verified clearance. Only
//! authoritative block updates feed `ClearanceEvidence`; predicted air never proves removal.
//! Builder recovery gets two bounded detours per confirmed break, and three unproductive air
//! refills at one work face within 30 s pause the builder and force a new plan.

use crate::blocks::BlockView;
use crate::geom::Vec3;

// The destination block itself is solid. Stop the ray when it first enters
// that cell, while still rejecting blockers and unknown cells before it.
pub(crate) fn visible_target(world: &dyn BlockView, eye: Vec3, target: BlockPos) -> bool {
    let delta = target.center().sub(eye);
    let steps = (delta.length() * 20.0).ceil().max(1.0) as i32;
    // Retain the original sample positions, including exact edge and
    // corner crossings. Consecutive samples in a cell share one read.
    let mut previous = None;
    for step in 0..=steps {
        let cell = eye.add(delta.scale(step as f64 / steps as f64)).block();
        if cell == target { return true; }
        if previous == Some(cell) { continue; }
        previous = Some(cell);
        if world.block(cell).is_none_or(|b| !b.passable()) { return false; }
    }
    false
}
use crate::fleet_policy::{Action, BuilderRecovery, ClearanceEvidence, ExcavationPlan};
use crate::geom::{look_angles, BlockPos};
use crate::inventory;
use crate::json::Json;
use crate::path::executor::{NavSettings, NavState, Navigator};
use crate::path::Goal;
use crate::snapshot::{Controls, Snapshot};
use std::collections::BTreeSet;

pub struct ClearArea {
    pub min: BlockPos,
    pub max: BlockPos,
    dx: i32,
    dz: i32,
    volume: usize,
    index: usize,
    initialized: bool,
    evidence: ClearanceEvidence,
    outstanding: BTreeSet<usize>,
    scanning: BTreeSet<usize>,
    plan: ExcavationPlan,
    pub recovery: BuilderRecovery,
    deadline_ms: u64,
    last_progress_ms: u64,
    initial: Option<usize>,
    best: usize,
    pub remaining: Option<usize>,
    highest: Option<usize>,
    highest_block: Option<String>,
    dimension: String,
    /// Authoritative breaks observed inside the area.
    pub confirmed: u64,
    target: Option<BlockPos>,
    nav: Navigator,
    builder_running: bool,
    blocked: bool,
    pub navigation_blocked: u32,
    pub hazard_blocked: BTreeSet<usize>,
    pub air_loops: u32,
    pub detours: u32,
    detour_side: i32,
    paused_until: u64,
    pub finished: Option<Json>,
}

impl ClearArea {
    pub fn start(s: &Snapshot, a: BlockPos, b: BlockPos, seconds: u64) -> Result<Self, String> {
        let min = BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
        let max = BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
        let size = |a: i32, b: i32| b as i128 - a as i128 + 1;
        let volume = size(min.x,max.x) * size(min.y,max.y) * size(min.z,max.z);
        if volume <= 0 || volume > 262_144 {
            return Err("area volume must be 1..262144 blocks".into());
        }
        let (dx, dz) = (max.x - min.x + 1, max.z - min.z + 1);
        Ok(ClearArea {
            min,
            max,
            dx,
            dz,
            volume: volume as usize,
            index: 0,
            initialized: false,
            evidence: ClearanceEvidence::default(),
            outstanding: BTreeSet::new(),
            scanning: BTreeSet::new(),
            plan: ExcavationPlan::new((dx * dz) as usize),
            recovery: BuilderRecovery::default(),
            deadline_ms: s.millis.saturating_add(seconds.saturating_mul(1000)),
            last_progress_ms: s.millis,
            initial: None,
            best: usize::MAX,
            remaining: None,
            highest: None,
            highest_block: None,
            dimension: s.dimension.clone(),
            confirmed: 0,
            target: None,
            nav: Navigator::default(),
            builder_running: false,
            blocked: false,
            navigation_blocked: 0,
            hazard_blocked: BTreeSet::new(),
            air_loops: 0,
            detours: 0,
            detour_side: 1,
            paused_until: 0,
            finished: None,
        })
    }

    pub fn pos(&self, i: usize) -> BlockPos {
        let i = i as i32;
        self.min.offset(i % self.dx, i / (self.dx * self.dz), (i / self.dx) % self.dz)
    }

    fn index_of(&self, p: BlockPos) -> Option<usize> {
        if p.x < self.min.x || p.x > self.max.x || p.y < self.min.y || p.y > self.max.y || p.z < self.min.z || p.z > self.max.z {
            return None;
        }
        Some(((p.y - self.min.y) * self.dx * self.dz + (p.z - self.min.z) * self.dx + p.x - self.min.x) as usize)
    }

    /// Feed an authoritative server block update (from the network, not prediction).
    pub fn observe(&mut self, p: BlockPos, air: bool) {
        if let Some(i) = self.index_of(p) {
            if self.evidence.observe(i, air) {
                self.confirmed += 1;
            }
        }
    }

    /// Call after an air refill completes (the reflex ends a drowning episode).
    pub fn air_refilled(&mut self, s: &Snapshot) -> bool {
        if self.recovery.water_loop(s.millis, self.confirmed, s.pos) {
            self.air_loops += 1;
            // Pause the builder and force a new plan; air rescue itself stays enabled.
            self.paused_until = s.millis + 2000;
            self.nav.stop();
            self.target = None;
            self.builder_running = false;
            return true;
        }
        false
    }

    pub fn status(&self, now_ms: u64) -> Json {
        let p = |i: Option<usize>| i.map(|i| self.pos(i).short());
        let initialized = self.initialized;
        Json::obj()
            .with("active", self.finished.is_none())
            .with("volume", self.volume)
            .with("scanning", !initialized)
            .with("initialRemaining", self.initial.map(|v| v as i64).unwrap_or(-1))
            .with("remaining", self.remaining.map(|v| v as i64).unwrap_or(-1))
            .with("highestOutstanding", p(self.highest))
            .with("block", self.highest_block.clone())
            .with("replans", self.plan.replans)
            .with("workingMin", if initialized { Json::from(self.pos(self.plan.first).short()) } else { Json::Null })
            .with("workingMax", if initialized { Json::from(self.pos(self.plan.last).short()) } else { Json::Null })
            .with("secondsSinceProgress", now_ms.saturating_sub(self.last_progress_ms) / 1000)
            .with("confirmedBreaks", self.confirmed)
            .with("navigationBlocked", self.navigation_blocked)
            .with("hazardBlocked", self.hazard_blocked.len())
            .with("airLoops", self.air_loops)
            .with("detours", self.detours)
            .with("target", self.target.map(|t| Json::from(t.arr())))
    }

    fn finish(&mut self, now_ms: u64, phase: &str, failure: Option<&str>) {
        let mut progress = self.status(now_ms);
        progress.set("active", false);
        let completed = phase == "completed";
        self.nav.stop();
        self.finished = Some(
            Json::obj()
                .with("phase", phase)
                .with("completed", completed)
                .with("verified", completed)
                .with("volume", self.volume)
                .with("failure", failure)
                .with(
                    "instruction",
                    if completed {
                        "Area is verified clear and this operation has ended. Continue the next goal step now; do not wait for area completion again."
                    } else {
                        "Area operation ended without verified clearance. Inspect the failure and choose a correction; do not wait for this operation again."
                    },
                )
                .with("areaClear", progress),
        );
    }

    pub fn cancel(&mut self, now_ms: u64, reason: &str) {
        if self.finished.is_none() {
            self.finish(now_ms, "cancelled", Some(reason));
        }
    }

    /// One tick. `held_by_survival` is true while a reflex owns the inputs.
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView, held_by_survival: bool) -> Option<Controls> {
        if self.finished.is_some() {
            return None;
        }
        let now = s.millis;
        if !s.in_world || s.dead || s.dimension != self.dimension {
            self.finish(now, "failed", Some("world_changed"));
            return None;
        }
        if now >= self.deadline_ms {
            self.finish(now, "failed", Some("timeout"));
            return None;
        }
        for (p, state) in &s.block_updates {
            let air = crate::blocks::classify(state).is_air();
            self.observe(*p, air);
        }
        // Incremental scan, 2048 cells per tick.
        let mut budget = 0;
        while budget < 2048 && self.index < self.volume {
            let p = self.pos(self.index);
            let Some(b) = world.block(p) else {
                self.finish(now, "failed", Some("area_not_loaded"));
                return None;
            };
            let air = b.is_air();
            if !self.initialized && !air {
                self.evidence.require(self.index);
            }
            if !self.evidence.cleared(self.index, air) {
                self.scanning.insert(self.index);
            }
            self.index += 1;
            budget += 1;
        }
        if self.index >= self.volume {
            self.index = 0;
            let mut outstanding = std::mem::take(&mut self.scanning);
            self.evidence.include_pending(&mut outstanding);
            // Blocks the builder cannot safely touch (lava next to them, unbreakable) stay
            // outstanding: they are reported, never silently counted as cleared.
            self.outstanding = outstanding;
            let remaining = self.outstanding.len();
            self.remaining = Some(remaining);
            if self.initial.is_none() {
                self.initial = Some(remaining);
            }
            if remaining < self.best {
                self.best = remaining;
                self.last_progress_ms = now;
            }
            self.highest = self.outstanding.last().copied();
            self.highest_block = self.highest.and_then(|i| world.block(self.pos(i))).map(|b| format!("minecraft:{}", b.id));
            if remaining == 0 {
                self.finish(now, "completed", None);
                return None;
            }
            if now - self.last_progress_ms >= 30_000 {
                self.finish(now, "failed", Some("no_confirmed_block_progress"));
                return None;
            }
            if !held_by_survival && now >= self.paused_until {
                match self.plan.scan(&self.outstanding, now, self.builder_running, self.blocked) {
                    Action::Stalled => {
                        let why = if self.builder_running { "no_confirmed_block_progress" } else { "builder_stopped_before_verified_clearance" };
                        self.finish(now, "failed", Some(why));
                        return None;
                    }
                    Action::Build | Action::Replan => {
                        self.initialized = true;
                        self.target = None;
                        self.nav.stop();
                        self.blocked = false;
                    }
                    Action::Complete => {
                        self.finish(now, "completed", None);
                        return None;
                    }
                    Action::Wait => {}
                }
            }
        }
        if !self.initialized || held_by_survival || now < self.paused_until {
            return None;
        }
        self.build(s, world)
    }

    /// The builder: mine the highest outstanding block of the working band, nearest first.
    fn build(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<Controls> {
        let now = s.millis;
        let (first, last) = (self.plan.first, self.plan.last);
        let safe = |p: BlockPos| {
            let Some(block) = world.block(p) else { return false };
            if block.is_air() || !block.breakable() {return false}
            if p == s.feet().down() && !world.block(p.down()).is_some_and(|b| b.standable()) {
                return false;
            }
            [p.up(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)]
                .iter().all(|q| world.block(*q).is_some_and(|b| !b.is_lava()))
        };
        if self.target.is_some_and(|t| !safe(t)) {
            self.target = None;
            self.nav.stop();
        }
        if self.recovery.break_confirmed(self.confirmed) {
            self.recovery.reset();
            self.blocked = false;
        }
        if self.target.is_none() {
            let eye = s.eye();
            let mut nearest = f64::INFINITY;
            for &i in self.outstanding.range(first..=last).rev() {
                let p = self.pos(i);
                if self.target.is_some_and(|t| p.y < t.y) { break; }
                if self.hazard_blocked.contains(&i) { continue; }
                if !safe(p) {
                    if world.block(p).is_some_and(|b| !b.is_air()) {self.hazard_blocked.insert(i);}
                    continue;
                }
                let distance = p.center().distance_sqr(eye);
                if distance < nearest {
                    self.target = Some(p);
                    nearest = distance;
                }
            }
        }
        let Some(t) = self.target else {
            self.builder_running = false;
            return None;
        };
        self.builder_running = true;
        let eye = s.eye();
        let reach = if s.block_reach > 0.0 { s.block_reach } else { 4.5 };
        if t.center().distance(eye) <= reach - 0.3 && visible_target(world, eye, t) {
            self.nav.stop();
            let mut c = Controls { active: true, ..Controls::idle() };
            if let Some(info) = world.block(t) {
                if let Some(i) = inventory::best_tool_for(s, &info) {
                    if i != s.selected as usize {
                        let (sel, ops) = inventory::hold(s, i, inventory::staging_slot(s));
                        c.select = sel;
                        c.inventory = ops;
                        return Some(c);
                    }
                }
            }
            let (yaw, pitch) = look_angles(eye, t.center());
            c.yaw = Some(yaw);
            c.pitch = Some(pitch);
            c.attack_hold = true;
            c.sneak = true;
            return Some(c);
        }
        // Walk to the block; on a blocked route, two bounded detours per confirmed break.
        if !self.nav.active() {
            if let NavState::Failed(_) = self.nav.state {
                self.navigation_blocked += 1;
                self.recovery.blocked(now, self.confirmed);
                self.blocked = true;
            }
            let goal = if self.recovery.pending && self.recovery.try_detour(now) {
                self.detours += 1;
                self.detour_side = -self.detour_side;
                let side = self.detour_side * 2;
                Goal::Near { pos: t.offset(side, 1, -side), radius: 1.5 }
            } else if self.recovery.pending && self.recovery.attempts >= 2 && !self.recovery.break_confirmed(self.confirmed) {
                // Out of detours: leave this block for the plan's narrowing to judge.
                if let Some(i) = self.index_of(t) {
                    self.hazard_blocked.insert(i);
                }
                self.target = None;
                self.recovery.reset();
                return None;
            } else {
                Goal::Near { pos: t.up(), radius: 3.0 }
            };
            self.nav.start(goal, NavSettings { allow_break: false, allow_place: false, max_nodes: 20_000, max_fruitless_replans: 3, ..NavSettings::default() });
        }
        if self.recovery.break_confirmed(self.confirmed) {
            self.recovery.reset();
            self.blocked = false;
        }
        Some(self.nav.tick(s, world))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn visibility_preserves_sampled_corners_and_reads_each_crossed_cell_once() {
        use std::cell::Cell;
        struct Ray {
            blocker: Option<BlockPos>,
            unloaded: bool,
            reads: Cell<usize>,
        }
        impl BlockView for Ray {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.reads.set(self.reads.get() + 1);
                if self.blocker == Some(p) {
                    return (!self.unloaded).then(|| crate::blocks::classify("stone"));
                }
                Some(crate::blocks::BlockInfo::air())
            }
        }
        let eye = Vec3::new(-0.5, 65.5, -0.5);
        let w = Ray { blocker: None, unloaded: false, reads: Cell::new(0) };
        assert!(visible_target(&w, eye, eye.block().offset(32, 0, 0)));
        assert_eq!(w.reads.get(), 32); // The original loop made 630 reads.
        for offset in [(4, 0, 4), (-4, -4, 4), (3, 1, -4), (0, 0, 0)] {
            let target = eye.block().offset(offset.0, offset.1, offset.2);
            let delta = target.center().sub(eye);
            let steps = (delta.length() * 20.).ceil().max(1.) as i32;
            let cells: Vec<_> = (0..=steps)
                .map(|i| eye.add(delta.scale(i as f64 / steps as f64)).block())
                .take_while(|&p| p != target).collect();
            for p in cells.iter().copied().chain([target, target.up(), target.down()]) {
                for unloaded in [true, false] {
                    let w = Ray { blocker: Some(p), unloaded, reads: Cell::new(0) };
                    assert_eq!(visible_target(&w, eye, target), !cells.contains(&p), "{p:?}");
                    assert!(w.reads.get() <= cells.iter().collect::<BTreeSet<_>>().len());
                }
            }
        }
    }

    fn run(sim: &mut Sim, area: &mut ClearArea, ticks: usize) {
        for _ in 0..ticks {
            let before: Vec<_> = (0..area.volume).map(|i| area.pos(i))
                .map(|p| (p, sim.world.state(p))).collect();
            let s = sim.snapshot();
            let c = area.tick(&s, &sim.world, false);
            sim.apply(&c.unwrap_or_default());
            let changed: Vec<(BlockPos, String)> = before.iter().filter(|(p, st)| sim.world.state(*p) != *st).map(|(p, _)| (*p, sim.world.state(*p))).collect();
            for (p, st) in changed {
                area.observe(p, st.ends_with("air"));
            }
            if area.finished.is_some() {
                break;
            }
        }
    }

    #[test]
    fn clears_a_small_area_top_down_with_verified_evidence() {
        let mut w = GridWorld::flat();
        // A 3x2x3 block of dirt on the ground next to the player.
        for x in 2..5 {
            for y in 64..66 {
                for z in 0..3 {
                    w.set(BlockPos::new(x, y, z), "minecraft:dirt");
                }
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 1.5));
        sim.give(0, "minecraft:diamond_shovel", 1);
        let s = sim.snapshot();
        let mut area = ClearArea::start(&s, BlockPos::new(2, 64, 0), BlockPos::new(4, 65, 2), 120).unwrap();
        run(&mut sim, &mut area, 4000);
        let done = area.finished.clone().expect("finished");
        assert_eq!(done.b("completed"), Some(true), "{done}");
        assert!(area.confirmed >= 18);
    }

    #[test]
    fn unreachable_bedrock_fails_with_diagnostic_not_false_completion() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(3, 64, 0), "minecraft:bedrock");
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        let s = sim.snapshot();
        let mut area = ClearArea::start(&s, BlockPos::new(3, 64, 0), BlockPos::new(3, 64, 0), 120).unwrap();
        // Accelerate the clock: no net progress for 30 s ends the job.
        for _ in 0..800 {
            let mut s = sim.snapshot();
            s.millis = sim.tick * 50 * 2;
            let c = area.tick(&s, &sim.world, false);
            sim.apply(&c.unwrap_or_default());
            if area.finished.is_some() {
                break;
            }
        }
        let done = area.finished.expect("finished");
        assert_eq!(done.b("completed"), Some(false));
        assert!(done.s("failure").is_some());
        assert_eq!(done.get("areaClear").unwrap().i("remaining"), Some(1));
    }

    #[test]
    fn air_loop_guard_pauses_builder() {
        let w = GridWorld::flat();
        let sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        let s = sim.snapshot();
        let mut area = ClearArea::start(&s, BlockPos::new(3, 64, 0), BlockPos::new(3, 64, 0), 120).unwrap();
        let mut s2 = s.clone();
        assert!(!area.air_refilled(&s2));
        s2.millis += 5000;
        assert!(!area.air_refilled(&s2));
        s2.millis += 5000;
        assert!(area.air_refilled(&s2), "third unproductive refill at one face");
        assert_eq!(area.air_loops, 1);
    }
}
