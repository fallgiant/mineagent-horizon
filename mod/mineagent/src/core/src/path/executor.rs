//! Turns a planned path into per-tick vanilla inputs: look, walk, sprint, jump, sneak, mine the
//! blocks in the way with the best tool, and place scaffolding for bridges and pillars. It
//! watches its own progress, re-plans when knocked off the path or stuck, and continues
//! segment by segment until the goal is reached.

use super::astar::Search;
use super::policy::{Danger, FailedEdge, Policy};
use super::goals::Goal;
use super::moves::{Move, MoveKind, PathContext, Region};
use crate::blocks::{BlockInfo, BlockView};
use crate::geom::{approach_angle, look_angles, yaw_of, BlockPos, Vec3};
use crate::inventory;
use crate::json::Json;
use crate::snapshot::{Controls, Crosshair, Snapshot};

#[derive(Clone, Debug, PartialEq)]
pub enum NavState {
    Idle,
    Moving,
    Arrived,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavSettings {
    pub allow_break: bool,
    pub allow_place: bool,
    pub allow_parkour: bool,
    pub surface_parkour: bool,
    pub allow_sprint: bool,
    pub allow_water: bool,
    /// Maximum permitted dry drop in blocks. Capped at three.
    pub max_fall: i32,
    /// Cost routes near hostile mobs more heavily, especially at low health.
    pub avoid_hostiles: bool,
    /// Leave at least this many throwaway blocks for emergency shelter.
    pub scaffold_reserve: u32,
    pub max_nodes: usize,
    pub no_break: Vec<Region>,
    /// Give up after this many re-plans without getting closer.
    pub max_fruitless_replans: u32,
}

impl Default for NavSettings {
    fn default() -> Self {
        NavSettings {
            allow_break: true,
            allow_place: true,
            allow_parkour: true,
            surface_parkour: false,
            allow_sprint: true,
            allow_water: true,
            max_fall: 3,
            avoid_hostiles: true,
            scaffold_reserve: 0,
            max_nodes: 40_000,
            no_break: Vec::new(),
            max_fruitless_replans: 6,
        }
    }
}

struct Pending {
    start: BlockPos,
    goal: Goal,
    reason: &'static str,
    search: Search,
    slices: u32,
    scaffold: u32,
    sprint: bool,
    parkour: bool,
    breath: Option<(i32, i32)>,
}

pub struct Navigator {
    pending_search: Option<Box<Pending>>,
    pub goal: Option<Goal>,
    pub settings: NavSettings,
    pub state: NavState,
    pub moves: Vec<Move>,
    pub index: usize,
    pub segment_complete: bool,
    pub replans: u32,
    fruitless: u32,
    // Supported replan origins since the best actual approach to the goal.
    best_h: f64,
    recent_origins: Vec<BlockPos>,
    empty_at: Option<(BlockPos, &'static str)>,
    progress_tick: u64,
    last_dist: f64,
    pub last_plan: Option<Json>,
    place_attempt_tick: u64,
    // Target changes seen after an input. These are navigation telemetry only.
    // Area completion and station ownership require independent server evidence.
    pending_block: Option<Phase>,
    pub blocks_broken: u64,
    pub blocks_placed: u64,
    bridge_left_ticks: u64,
    bridge_right_ticks: u64,
    pub last_reason: Option<String>,
    failed_edges: Vec<FailedEdge>,
    planned_danger: Vec<Danger>,
    planned_at: u64,
    dimension: Option<String>,
    return_cut: bool,
    diamond_survey: bool,
    probe_iron: Option<(usize, u32)>,
}

impl Default for Navigator {
    fn default() -> Self {
        Navigator {
            pending_search: None,
            goal: None,
            settings: NavSettings::default(),
            state: NavState::Idle,
            moves: Vec::new(),
            index: 0,
            segment_complete: false,
            replans: 0,
            fruitless: 0,
            best_h: f64::INFINITY,
            recent_origins: Vec::new(),
            empty_at: None,
            progress_tick: 0,
            last_dist: f64::INFINITY,
            last_plan: None,
            place_attempt_tick: 0,
            pending_block: None,
            blocks_broken: 0,
            blocks_placed: 0,
            bridge_left_ticks: 0,
            bridge_right_ticks: 0,
            last_reason: None,
            failed_edges: Vec::new(),
            planned_danger: Vec::new(),
            planned_at: 0,
            dimension: None,
            return_cut: false,
            diamond_survey: false,
            probe_iron: None,
        }
    }
}

/// How the executor wants to deal with the current move this tick.
#[derive(Clone, Copy)]
enum Phase {
    Break(BlockPos),
    Place(BlockPos),
    Walk,
}

impl Navigator {
    pub fn start(&mut self, goal: Goal, settings: NavSettings) {
        self.return_cut = false;
        self.diamond_survey = false;
        self.probe_iron = None;
        // Refreshing the same active request must not restart the watchdog.
        if self.active() && self.goal.as_ref() == Some(&goal) && self.settings == settings {
            return;
        }
        *self = Navigator { goal: Some(goal), settings, state: NavState::Moving, ..Default::default() };
    }
    pub fn stop(&mut self) {
        self.return_cut = false;
        self.diamond_survey = false;
        self.probe_iron = None;
        self.pending_block = None;
        self.pending_search = None;
        self.goal = None;
        self.moves.clear();
        self.state = NavState::Idle;
    }
    pub fn active(&self) -> bool {
        self.state == NavState::Moving
    }

    pub fn status(&self) -> Json {
        let state = match &self.state {
            NavState::Idle => "idle".to_string(),
            NavState::Moving => "moving".into(),
            NavState::Arrived => "arrived".into(),
            NavState::Failed(r) => format!("failed:{r}"),
        };
        Json::obj()
            .with("state", state)
            .with("goal", self.goal.as_ref().map(Goal::to_json))
            .with("pathLength", self.moves.len())
            .with("index", self.index)
            .with("segmentComplete", self.segment_complete)
            .with("replans", self.replans)
            .with("fruitlessReplans", self.fruitless)
            .with("avoidedEdges", self.failed_edges.len())
            .with("nearbyThreats", self.planned_danger.len())
            .with("scaffoldReserve", self.settings.scaffold_reserve)
            .with("allowBreak", self.settings.allow_break)
            .with("allowPlace", self.settings.allow_place)
            .with("allowWater", self.settings.allow_water)
            .with("allowParkour", self.settings.allow_parkour)
            .with("surfaceParkour", self.settings.surface_parkour)
            .with("maxFall", self.settings.max_fall.clamp(0,3))
            .with("avoidHostiles", self.settings.avoid_hostiles)
            .with("blocksBroken", self.blocks_broken)
            .with("blocksPlaced", self.blocks_placed)
            .with("bridgeLeftTicks", self.bridge_left_ticks)
            .with("bridgeRightTicks", self.bridge_right_ticks)
            .with("next", self.moves.get(self.index).map(|m| Json::obj().with("kind", m.kind.name()).with("to", m.to.arr())))
            .with("planning", self.pending_search.is_some())
            .with("searchExpanded", self.pending_search.as_ref().map(|p| p.search.expanded))
            .with("lastPlan", self.last_plan.clone())
            .with("lastReason", self.last_reason.clone())
    }

    // A sneaking player's center can cross into the next cell while the
    // collision box still rests on the previous ledge. Keep the bridge move
    // active until its destination actually has a floor.
    fn supported_position(&self, s: &Snapshot, world: &dyn BlockView) -> BlockPos {
        let feet = standing_pos(s, world);
        if let Some(m) = self.moves.get(self.index) {
            // The host can still report ground contact on the first frame
            // after a support breaks. Crossing the next block boundary on
            // that frame is not a landing, even at the final goal.
            if m.kind == MoveKind::Downward && feet == m.to && s.on_ground
                && !s.in_water && s.pos.y - m.to.y as f64 >= 0.01
            {
                return m.from;
            }
            if m.kind == MoveKind::Bridge && feet == m.to && s.on_ground
                && !world.block(feet.down()).is_some_and(|b| b.standable())
            {
                return m.from;
            }
        }
        feet
    }

    fn context<'a>(&self, s: &Snapshot, world: &'a dyn BlockView,
        bt: &'a dyn Fn(&BlockInfo) -> Option<f64>) -> PathContext<'a> {
        let mut ctx = PathContext::new(world, bt);
        ctx.allow_break = self.settings.allow_break;
        ctx.allow_place = self.settings.allow_place;
        ctx.surface_parkour = self.settings.surface_parkour;
        ctx.allow_parkour = self.settings.allow_parkour && (!ctx.surface_parkour
            || self.settings.allow_sprint && self.settings.max_fall >= 1 && super::surface::ready(s));
        ctx.allow_sprint = self.settings.allow_sprint && s.food > 6;
        ctx.allow_water = self.settings.allow_water;
        ctx.max_fall = self.settings.max_fall.clamp(0,3);
        ctx.throwaway = if self.settings.allow_place {
            inventory::throwaway_count(s).saturating_sub(self.settings.scaffold_reserve)
        } else { 0 };
        ctx.no_break = self.settings.no_break.clone();
        ctx
    }

    fn replan(&mut self, s: &Snapshot, world: &dyn BlockView, reason: &'static str) {
        self.return_cut = false;
        let Some(goal) = self.goal.clone() else { return };
        let start = self.supported_position(s, world);
        self.failed_edges.retain(|e| e.until > s.tick);
        if self.pending_search.is_none() && reason == "stuck" && let Some(m) = self.moves.get(self.index) {
            // Direction- and move-specific: a failed jump doesn't prohibit
            // bridging the same gap or approaching it from another side.
            if self.failed_edges.len() >= 16 { self.failed_edges.remove(0); }
            self.failed_edges.push(FailedEdge {
                from: m.from, to: m.to, kind: m.kind, until: s.tick.saturating_add(200)
            });
        }
        let bt = |b: &BlockInfo| inventory::route_break_ticks(s, b);
        let ctx = self.context(s, world, &bt);
        let reserve = s.max_air * 2 / 5;
        let breath = (s.max_air > 0 && !s.creative).then_some(((s.air - reserve).max(0), s.max_air - reserve));
        let resume = self.pending_search.take().filter(|p| p.start == start && p.goal == goal
            && p.scaffold == ctx.throwaway && p.sprint == ctx.allow_sprint && p.parkour == ctx.allow_parkour && p.breath == breath);
        if resume.is_none() {
            self.planned_at = s.tick;
            self.planned_danger = if self.settings.avoid_hostiles { Danger::nearby(s) } else { Vec::new() };
        }
        let policy = Policy { failed: &self.failed_edges, mobs: &self.planned_danger, breath };
        let mut pending = resume.unwrap_or_else(|| Box::new(Pending {
            start, goal: goal.clone(), reason, slices: 0, search: Search::new(start, &goal, &policy),
            scaffold: ctx.throwaway, sprint: ctx.allow_sprint, parkour: ctx.allow_parkour, breath,
        }));
        let reason = pending.reason;
        pending.slices += 1;
        let result = super::budget::measure(|deadline| {
            pending.search.advance(&ctx, &goal, self.settings.max_nodes, &policy,
                || deadline.is_some_and(|d| std::time::Instant::now() >= d))
        });
        // Start walking a useful partial segment after four slices. Allow
        // extra time to round a wall, but never wait indefinitely for a path.
        let result = match result {
            Some(result) => result,
            None => {
                let partial = (pending.slices >= 4).then(|| pending.search.partial(&goal, "time_budget"));
                if let Some(segment) = partial.filter(|r| pending.slices >= 20 || r.moves.len() >= 5) {
                    segment
                } else {
                    self.pending_search = Some(pending);
                    return;
                }
            }
        };
        self.replans += 1;
        self.last_reason = Some(reason.to_string());
        self.last_plan = Some(result.summary().with("slices", pending.slices).with("searchReason", result.reason).with("reason", reason).with("start", start.arr()));
        // A freshly planned complete path always has h=0, even if its first
        // step is impossible. Credit only positions we actually reached.
        let supported = s.on_ground || s.in_water;
        let h = goal.heuristic(start);
        if supported && h + 1e-6 < self.best_h {
            self.best_h = h;
            self.fruitless = 0;
            self.recent_origins.clear();
        } else if self.replans > 1 {
            self.fruitless = self.fruitless.saturating_add(1);
        }
        let oscillating = supported && self.recent_origins.last() != Some(&start)
            && self.recent_origins.contains(&start);
        if supported && self.recent_origins.last() != Some(&start) {
            if self.recent_origins.len() >= 16 { self.recent_origins.remove(0); }
            self.recent_origins.push(start);
        }
        let limit = self.settings.max_fruitless_replans;
        if result.moves.is_empty() {
            if goal.is_in_goal(start) && supported {
                self.state = NavState::Arrived;
            } else if (self.replans > 1 || supported) && self.fruitless >= limit
                || (supported && self.empty_at == Some((start, result.reason)))
            {
                let cause = if result.reason == "no_path" { "exhausted" } else { result.reason };
                self.state = NavState::Failed(format!("no_path:{cause}"));
            }
        } else if self.fruitless > limit {
            let cause = if oscillating {
                "oscillating"
            } else if reason == "stuck" && let Some(m) = self.moves.get(self.index) {
                match self.phase(m, world) {
                    Phase::Break(_) => "blocked_break",
                    Phase::Place(_) => "blocked_place",
                    Phase::Walk => "blocked_move",
                }
            } else {
                reason
            };
            self.state = NavState::Failed(format!("no_progress:{cause}"));
        }
        self.empty_at = result.moves.is_empty().then_some((start, result.reason));
        self.pending_block = None;
        self.moves = result.moves;
        self.segment_complete = result.complete;
        self.index = 0;
        self.progress_tick = s.tick;
        self.last_dist = f64::INFINITY;
    }

    // Never count a click alone, an unrelated change, or a cell unloading.
    fn observe_block(&mut self, s: &Snapshot, world: &dyn BlockView) {
        let Some(phase) = self.pending_block else { return };
        let target = match phase {
            Phase::Break(p) | Phase::Place(p) => p,
            Phase::Walk => return,
        };
        let Some(block) = world.block(target) else {
            self.pending_block = None;
            return;
        };
        // A correction in the latest update wins over a stale local prediction.
        let update = s.block_updates.iter().rev().find(|(p, _)| *p == target)
            .map(|(_, state)| crate::blocks::classify(state));
        let matches_target = |b: &BlockInfo| match phase {
            Phase::Break(_) => b.is_air(),
            Phase::Place(_) => b.standable(),
            Phase::Walk => false,
        };
        if update.as_ref().is_some_and(|b| !matches_target(b)) {
            self.pending_block = None;
            return;
        }
        if !matches_target(&block) { return; }
        match phase {
            Phase::Break(_) => self.blocks_broken += 1,
            Phase::Place(_) => self.blocks_placed += 1,
            Phase::Walk => unreachable!(),
        }
        self.pending_block = None;
        self.progress_tick = s.tick;
    }

    /// One tick of navigation. Returns the inputs to apply (inactive when idle or finished).
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        self.drive(s, world, false)
    }

    pub(crate) fn tick_escape(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        self.drive(s, world, true)
    }

    fn drive(&mut self, s: &Snapshot, world: &dyn BlockView, escape: bool) -> Controls {
        if self.state != NavState::Moving {
            return Controls::idle();
        }
        // Never continue a route into another world or across respawn.
        let initial_dimension = self.dimension.get_or_insert_with(|| s.dimension.clone());
        if !s.in_world || s.dead || *initial_dimension != s.dimension {
            self.stop();
            self.state = NavState::Failed("world_changed".into());
            return Controls::idle();
        }
        self.observe_block(s, world);
        let Some(goal) = self.goal.clone() else {
            self.state = NavState::Idle;
            return Controls::idle();
        };
        let feet = self.supported_position(s, world);
        if goal.is_in_goal(feet) && (s.on_ground || s.in_water) {
            self.state = NavState::Arrived;
            self.pending_search = None;
            self.moves.clear();
            return Controls::idle();
        }
        if self.pending_search.is_some() || self.index >= self.moves.len() {
            // An airborne start can be inside the goal or above a gap.
            // Wait for a landing before retrying an empty search.
            if self.empty_at.is_some() && !s.on_ground && !s.in_water
                && s.tick.saturating_sub(self.planned_at) < 60
            {
                return Controls::idle();
            }
            let replacing = self.pending_search.as_ref().is_some_and(|p|
                !matches!(p.reason, "empty_path" | "start" | "segment_end"));
            let reason = if self.empty_at.is_some() { "empty_path" }
                else if self.moves.is_empty() { "start" } else { "segment_end" };
            self.replan(s, world, reason);
            if self.pending_search.is_some() {
                // Do not execute the rejected route while its replacement
                // is incomplete. Brake at ledges and surface in water.
                return Controls { active: true, sneak: s.on_ground && !s.in_water, jump: s.in_water, ..Controls::idle() };
            }
            // A delayed replacement needs the same campaign safety handoff as
            // a synchronous replan before issuing a new dig or placement.
            if replacing || self.state != NavState::Moving || self.moves.is_empty() {
                return Controls::idle();
            }
        }
        // Advance past moves we already completed (or skipped by falling/sprinting ahead).
        for i in self.index..self.moves.len().min(self.index + 6) {
            if self.moves[i].to == feet && (s.on_ground || s.in_water || self.moves[i].kind == MoveKind::Climb) {
                self.pending_block = None;
                self.index = i + 1;
                self.progress_tick = s.tick;
                self.last_dist = f64::INFINITY;
            }
        }
        if self.index >= self.moves.len() {
            return self.drive(s, world, escape);
        }
        let m = self.moves[self.index].clone();
        let bt = |b: &BlockInfo| inventory::route_break_ticks(s, b);
        let ctx = self.context(s, world, &bt);
        // Recheck before a commitment. A mid-air parkour or fall cannot be
        // safely cancelled, but ground movement and digging can be stopped.
        let committed = !s.on_ground && matches!(m.kind, MoveKind::Fall | MoveKind::Parkour | MoveKind::Descend);
        if !committed && !ctx.valid_step(&m) {
            self.replan(s, world, "terrain_changed");
            return Controls { active: true, sneak: s.on_ground, ..Controls::idle() };
        }
        if self.settings.avoid_hostiles && s.on_ground && ((s.tick.saturating_sub(self.planned_at) >= 15 && s.tick % 5 == 0)
            || s.entities.iter().any(|e| e.fuse_lit && e.hostile && e.alive)) && !s.entities.is_empty() && !matches!(m.kind, MoveKind::Bridge | MoveKind::Pillar)
        {
            let mobs = Danger::nearby(s);
            let old = Policy { mobs: &self.planned_danger, ..Default::default() };
            let new = Policy { mobs: &mobs, ..Default::default() };
            if self.moves[self.index..].iter().take(5).any(|step| new.risk(step.to) > old.risk(step.to) + 12.0) {
                self.replan(s, world, "hostile_on_route");
                return Controls { active: true, sneak: true, ..Controls::idle() };
            }
        }
        // Off the path: neither at the move's start, its end, nor between them.
        let near_from = horiz_dist(s.pos, m.from) < 1.6 && (s.pos.y - m.from.y as f64).abs() < 2.5;
        let near_to = horiz_dist(s.pos, m.to) < 1.6 && (s.pos.y - m.to.y as f64).abs() < 3.5;
        if !near_from && !near_to && !(matches!(m.kind, MoveKind::Fall | MoveKind::Parkour) && !s.on_ground) {
            self.replan(s, world, "off_path");
            return Controls { active: true, ..Controls::idle() };
        }
        // Progress watchdog (3 s without getting closer to the current move's end).
        let d = s.pos.distance(m.to.bottom_center());
        if d + 0.05 < self.last_dist {
            self.last_dist = d;
            self.progress_tick = s.tick;
        }
        // Hard blocks can legitimately take longer than three seconds. Allow the
        // estimated break time plus the normal grace period, without renewing it
        // on each attack or placement attempt.
        let phase = self.phase(&m, world);
        let dig_ticks = match phase {
            Phase::Break(p) => world.block(p)
                .and_then(|b| inventory::best_break_ticks(s, &b))
                .unwrap_or(0.0).clamp(0.0, 540.0) as u64,
            _ => 0,
        };
        if s.tick.saturating_sub(self.progress_tick) > 60 + dig_ticks {
            self.replan(s, world, "stuck");
            return Controls { active: true, ..Controls::idle() };
        }
        let mut c = Controls { active: true, ..Controls::idle() };
        match phase {
            Phase::Break(b) if m.kind == MoveKind::Downward => {
                // A player straddling two blocks can mine the target yet
                // stay perched on its neighbour. Move to the middle first.
                let correction = m.from.bottom_center().sub(s.pos);
                c.sneak = s.on_ground;
                if s.on_ground && feet == m.from && b == feet.down()
                    && (s.pos.y - m.from.y as f64).abs() < 0.01
                {
                    if correction.horizontal_length() > 0.16 {
                        c.yaw = Some(yaw_of(correction));
                        c.forward = 1.;
                    } else if s.vel.horizontal_length() < 0.035 {
                        self.mine(s, world, b, &mut c);
                    }
                }
            }
            Phase::Break(b) => self.mine(s, world, b, &mut c),
            Phase::Place(p) => self.place(s, world, &m, p, &mut c),
            Phase::Walk => {
                walk(s, world, &m, &mut c, escape);
                // A pinned surface walk can have been priced before the
                // campaign's sprint preference was applied.
                if matches!(m.kind, MoveKind::Traverse | MoveKind::Diagonal) && !self.settings.allow_sprint {
                    c.sprint = false;
                } else if !escape && m.kind == MoveKind::Traverse && m.sprint
                    && !c.sprint && !c.sneak && !c.jump && c.forward > 0.
                    && !goal.is_in_goal(m.to)
                    && let Some(next) = self.moves.get(self.index + 1)
                {
                    c.sprint = straight_run(s, world, &m, next);
                }
            }
        }
        c
    }

    fn phase(&self, m: &Move, world: &dyn BlockView) -> Phase {
        for b in &m.breaks {
            if world.block(*b).is_some_and(|bi| !bi.passable() && !bi.is_water()) {
                return Phase::Break(*b);
            }
        }
        if let Some(p) = m.place {
            if !world.block(p).is_some_and(|bi| bi.standable()) {
                return Phase::Place(p);
            }
        }
        Phase::Walk
    }

    // Only campaign's single pinned exit step can opt in. Never carry
    // this exception to a replan, even when it keeps the same goal.
    pub(crate) fn mark_return_cut(&mut self) {
        self.return_cut = true;
    }

    fn last_return_pick(&self, s: &Snapshot, p: BlockPos, block: &BlockInfo) -> Option<usize> {
        if !self.return_cut || !s.integrated || !s.in_world || s.dead || s.creative
            || !matches!(s.dimension.as_str(),"overworld"|"minecraft:overworld")
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.screen_open
            || s.players.iter().any(|(id,_)|id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e|e.is_player || e.short_kind()=="player")
            || !self.settings.allow_break || self.index!=0 || self.moves.len()!=1
            || !matches!(block.id.as_str(),"stone"|"deepslate"|"granite"|"andesite"|"diorite"|"tuff"|"cobblestone"|"cobbled_deepslate")
        {return None;}
        let m=&self.moves[0];
        if m.from!=s.feet() || !matches!(m.kind,MoveKind::Ascend|MoveKind::Traverse)
            || m.to.y<m.from.y || !m.breaks.contains(&p) || m.place.is_some()
            || p==m.from.down() || p==m.to.down() || self.goal!=Some(Goal::Block(m.to))
        {return None;}
        // Spend replaceable picks only after normal selection found no
        // working tool. Never spend the iron pick needed for the next ore.
        let backup=s.inventory.iter().take(36).enumerate().filter_map(|(i,slot)|{
            let it=slot.as_ref()?;
            (matches!(it.short(),"stone_pickaxe"|"wooden_pickaxe") && it.count==1
                && it.plain_pick && it.enchantments.is_empty() && matches!(it.durability_left(),Some(1..=3)))
                .then_some((it.short()=="wooden_pickaxe",i!=s.selected as usize,i))
        }).min();
        if let Some((_,_,i)) = backup { return Some(i); }
        // A final pick can break mid-step. Protect a newly selected
        // precious tool before allowing the ordinary hand fallback.
        if s.held()?.max_damage==0 {return None;}
        (0..36).find(|&i|s.item(i).is_none_or(|it|it.max_damage==0))
    }

    pub(crate) fn mark_diamond_survey(&mut self) {
        self.diamond_survey = true;
    }

    pub(crate) fn mark_lake_stair(&mut self, s: &Snapshot) {
        self.probe_iron = crate::progression::deep_meal::probe_iron(s);
    }

    fn lake_pick(&self, s: &Snapshot, block: &BlockInfo, p: BlockPos) -> Option<usize> {
        let (slot, floor) = self.probe_iron?;
        let m = self.moves.get(self.index)?;
        (self.settings.allow_break && self.replans == 0
            && m.kind == MoveKind::Descend && m.from.y > 0 && m.breaks.contains(&p)
            && matches!(block.id.as_str(), "stone" | "deepslate" | "tuff" | "granite" | "diorite" | "andesite")
            && crate::progression::deep_meal::iron_left(s, slot)? > floor)
            .then_some(slot)
    }

    fn tunnel_pick(&self, s: &Snapshot, block: &BlockInfo) -> Option<usize> {
        if !self.diamond_survey || !self.settings.allow_break
            || !matches!(block.id.as_str(), "stone" | "deepslate" | "granite" | "andesite" | "diorite" | "tuff" | "calcite")
            || !crate::progression::deep_supply::conserve(s)
        { return None; }
        // When a deep survey is short of space, finish a plain stone
        // pick on ordinary rock. conserve() already verified a working
        // higher tier pick, so a broken tool cannot strand the next cut.
        let packed = s.inventory.iter().take(36).flatten().count() >= 34;
        s.inventory.iter().take(36).enumerate().filter_map(|(slot, item)| {
            let pick = item.as_ref()?;
            let left = pick.durability_left()?;
            let finish = packed && (1..=3).contains(&left);
            (pick.short() == "stone_pickaxe" && pick.count == 1 && (finish || left > 3)
                && pick.plain_pick && pick.enchantments.is_empty())
                .then_some((!finish, slot != s.selected as usize, left, slot))
        }).min().map(|(_, _, _, slot)| slot)
    }

    // A ray to the next tread can hit grass within our own cell before
    // reaching the cover above that tread. Only trim the observed blocker,
    // never the floor below our feet or a plant in an adjacent column.
    fn stair_trim(&self, s: &Snapshot, w: &dyn BlockView, b: BlockPos, hit: Vec3, p: BlockPos) -> bool {
        let Some(m) = self.moves.get(self.index) else { return false };
        let protected = |q| self.settings.no_break.iter().any(|r| r.contains(q));
        if !self.settings.allow_break || m.kind != MoveKind::Descend || m.to != b
            || !m.breaks.contains(&b) || m.from != s.feet() || m.from.y != b.y + 1
            || m.from.dist_sqr(b) != 2 || !s.on_ground || s.in_water || s.in_lava || s.on_fire
            || protected(b) || protected(p)
            || !w.block(b).is_some_and(|v| v.breakable() && !v.passable() && !v.dangerous)
        { return false; }
        let Some(plant) = w.block(p).filter(|v| v.breakable() && v.passable()) else { return false };
        if p == b.up() && (matches!(plant.id.as_str(),"leaf_litter"|"wildflowers"|"pink_petals")
            || plant.id == "snow" && matches!(w.state_string(p).as_deref(),
                Some("minecraft:snow[layers=1]" | "snow[layers=1]")))
        { return true; }
        let root = if p == m.from || p == m.from.up() { m.from }
            else if p == b.up() || p == b.up().up() { b.up() }
            else { return false };
        // A stale crosshair during a turn is not evidence that this plant
        // blocks the commanded ray. Check the actual segment to the cut.
        let ray = hit.sub(s.eye()).normalize();
        if crate::geom::view_vector(s.yaw, s.pitch).dot(ray) < 0.999
            || !crate::geom::Aabb::block(p).ray_hit(s.eye(),ray)
                .is_some_and(|t| t < s.eye().distance(hit))
        {
            return false;
        }
        if matches!(plant.id.as_str(), "short_grass" | "fern") {
            return p == root;
        }
        if !matches!(plant.id.as_str(), "tall_grass" | "large_fern") { return false; }
        // Breaking either half also removes the other. Validate the pair
        // and enforce both protection regions, even for an upper hit.
        [(root,"lower"), (root.up(),"upper")].into_iter().all(|(q,half)|
            !protected(q) && w.block(q).is_some_and(|v| v.id == plant.id && v.breakable() && v.passable())
                && w.state_string(q).is_some_and(|state|
                    state.strip_prefix("minecraft:").unwrap_or(&state) == format!("{}[half={half}]",plant.id)))
    }

    fn mine(&mut self, s: &Snapshot, world: &dyn BlockView, b: BlockPos, c: &mut Controls) {
        let info = world.block(b).unwrap_or_else(BlockInfo::air);
        if let Some(i) = self.tunnel_pick(s, &info)
            .or_else(|| self.lake_pick(s, &info, b))
            .or_else(|| inventory::best_tool_for(s, &info))
            .or_else(|| self.last_return_pick(s,b,&info)) {
            let (sel, ops) = inventory::hold(s, i, inventory::staging_slot(s));
            if sel != Some(s.selected) || !ops.is_empty() {
                c.select = sel;
                c.inventory = ops;
                // On returning shafts the previous click was aimed straight
                // down. Turn to the exposed ceiling during the hotbar change.
                // Never attack until the next tick rechecks tool and terrain.
                if i < 9 && s.on_ground && !s.in_water && !s.in_lava && !s.screen_open
                    && self.moves.get(self.index).is_some_and(|m| m.kind == MoveKind::Pillar
                        && m.from == s.feet() && b == m.to.up() && m.breaks.contains(&b))
                    && let Some(hit) = crate::interact::exposed_hit(world, s.eye(), b)
                {
                    let (yaw, pitch) = look_angles(s.eye(), hit);
                    c.yaw = Some(yaw);
                    c.pitch = Some(pitch);
                    c.sneak = true;
                }
                return;
            }
        } else if self.return_cut && s.held().is_some_and(|it| it.max_damage > 0) {
            // No confirmed bare hand or safe swap available for this cut.
            return;
        }
        // A stair cut can expose just the top of the next block. Never
        // swing through the supporting tread to reach its hidden center.
        c.sneak = !s.in_water;
        let Some(hit) = crate::interact::exposed_hit(world, s.eye(), b) else { return };
        let (yaw, pitch) = look_angles(s.eye(), hit);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        // A host crosshair sample may still point at the previous block
        // while the view turns. In particular never mine our own support
        // when aiming at the next step of a downwards staircase.
        if let Some(Crosshair::Block { pos, .. }) = s.crosshair
            && pos != b && self.stair_trim(s, world, b, hit, pos)
        {
            // Hold the exact observed aim for this tick. Turning and
            // swinging together can switch to the next cell mid-action.
            c.yaw = Some(s.yaw);
            c.pitch = Some(s.pitch);
            c.attack_hold = true;
            self.pending_block = Some(Phase::Break(pos));
            return;
        }
        if s.crosshair.is_none() && self.moves.get(self.index).is_some_and(|m|
            m.kind == MoveKind::Descend && m.to == b && [m.from, m.from.up(), b.up(), b.up().up()]
                .into_iter().any(|p| world.block(p).is_none_or(|v| !v.is_air())))
        {
            return;
        }
        if matches!(s.crosshair, Some(Crosshair::Block {pos, ..}) if pos != b)
            || matches!(s.crosshair, Some(Crosshair::Entity {..})) {
            return;
        }
        c.attack_hold = true;
        self.pending_block = Some(Phase::Break(b));
    }

    fn place(&mut self, s: &Snapshot, world: &dyn BlockView, m: &Move, p: BlockPos, c: &mut Controls) {
        // Keep the ledge locked even while changing slots or replanning.
        c.sneak = m.kind == MoveKind::Bridge;
        // Hold a scaffold block.
        let Some(i) = inventory::find(s, |it| inventory::is_throwaway(&it.id)) else {
            self.replan(s, world, "no_scaffold");
            return;
        };
        if i != s.selected as usize {
            let (sel, ops) = inventory::hold(s, i, inventory::staging_slot(s));
            c.select = sel;
            c.inventory = ops;
            // A centered tower jump needs no held item until its apex.
            // Overlap launch with a plain hotbar selection only. If the
            // change fails, the next tick must still resolve it before use.
            if m.kind == MoveKind::Pillar && i < 9 && s.on_ground && s.feet() == p
                && !s.in_water && !s.in_lava && !s.screen_open && s.menu.is_none()
                && !s.using_item && s.pos.sub(p.bottom_center()).length() <= 0.16
                && s.vel.horizontal_length() < 0.035
                && world.block(m.to.up()).is_some_and(|b| b.is_air())
            {
                c.pitch = Some(90.);
                c.jump = true;
            }
            return;
        }
        match m.kind {
            MoveKind::Pillar => {
                // Look straight down, jump, place under the feet near the jump's peak.
                let correction = p.bottom_center().sub(s.pos);
                c.pitch = Some(90.0);
                // Leave room for the 0.3-block half-width and a little drift.
                // A larger offset can clip the cap beside a one-wide shaft.
                if s.on_ground && (correction.horizontal_length() > 0.16 || s.vel.horizontal_length() > 0.075) {
                    c.sneak = true;
                    if correction.horizontal_length() > 0.16 {
                        c.yaw = Some(yaw_of(correction));
                        c.forward = 1.0;
                    }
                    return;
                }
                if correction.horizontal_length() > 0.42 { return; }
                c.yaw = Some(s.yaw);
                c.jump = true;
                if !s.on_ground && s.pos.y >= p.y as f64 + 1.02 && s.tick > self.place_attempt_tick + 3
                    && matches!(s.crosshair, Some(Crosshair::Block {pos, face:[0,1,0]}) if pos == p.down()) {
                    c.use_click = true;
                    self.place_attempt_tick = s.tick;
                    self.pending_block = Some(Phase::Place(p));
                }
            }
            MoveKind::Bridge => {
                // Only use diagonal keys on a straight run. Retain the
                // face-center approach if drift or a missed click stalls it.
                let parallel = |n: &Move| n.kind == MoveKind::Bridge && n.to.x - n.from.x == m.to.x - m.from.x
                    && n.to.z - n.from.z == m.to.z - m.from.z;
                let straight = (self.moves.get(self.index+1).is_some_and(parallel)
                    || self.index > 0 && parallel(&self.moves[self.index-1]))
                    && s.tick.saturating_sub(self.progress_tick) < 12;
                let ready = super::precision::bridge(s, m, c, straight);
                if c.strafe > 0.0 { self.bridge_left_ticks += 1; }
                if c.strafe < 0.0 { self.bridge_right_ticks += 1; }
                if ready && s.tick > self.place_attempt_tick + 3 {
                    c.use_click = true;
                    self.place_attempt_tick = s.tick;
                    self.pending_block = Some(Phase::Place(p));
                }
            }
            _ => {
                // Place onto the top of the block below the target (ascend with scaffold).
                let support = [p.down(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)]
                    .into_iter()
                    .find(|q| world.block(*q).is_some_and(|b| b.full()));
                let Some(q) = support else {
                    self.replan(s, world, "no_support");
                    return;
                };
                let face = q.center().add(Vec3::new((p.x - q.x) as f64, (p.y - q.y) as f64, (p.z - q.z) as f64).scale(0.5));
                let (yaw, pitch) = look_angles(s.eye(), face);
                c.yaw = Some(yaw);
                c.pitch = Some(pitch);
                c.sneak = true;
                if s.tick > self.place_attempt_tick + 4 {
                    c.use_click = true;
                    self.place_attempt_tick = s.tick;
                    self.pending_block = Some(Phase::Place(p));
                }
            }
        }
    }
}

fn horiz_dist(p: Vec3, b: BlockPos) -> f64 {
    p.sub(b.bottom_center()).horizontal_length()
}

/// The block the player counts as standing in: feet cell, unless that is a solid block we
/// are standing on top of (slabs, path blocks).
pub fn standing_pos(s: &Snapshot, world: &dyn BlockView) -> BlockPos {
    let f = s.feet();
    if world.block(f).is_some_and(|b| {
        (b.collision > 0.0 && !b.passable() && b.collision < 1.0 && s.pos.y - f.y as f64 > 0.0)
            || on_lower_stair(s, world, &b)
    }) {
        return f.up();
    }
    f
}

// The host returns a stair's maximum collision height, including its
// upper half. A grounded half-height observation on a bottom stair is
// still the surface of that block. Do not infer it from Y alone.
pub(crate) fn on_lower_stair(s: &Snapshot, world: &dyn BlockView, b: &BlockInfo) -> bool {
    b.id.ends_with("_stairs") && b.standable() && !b.falls && b.fluid == crate::blocks::Fluid::None
        && s.on_ground && !s.in_water && !s.in_lava
        && (s.pos.y - s.feet().y as f64 - 0.5).abs() < 0.001
        && world.state_string(s.feet()).is_some_and(|state|
            state.split(['[', ',', ']']).any(|prop| prop == "half=bottom"))
}

// walk() normally releases sprint within a block of each move's center.
// On an unbroken straight run that is still a full stride from the actual
// braking point. Check both treads and shoulders again before carrying speed.
fn straight_run(s: &Snapshot, world: &dyn BlockView, m: &Move, next: &Move) -> bool {
    let dx = m.to.x - m.from.x;
    let dz = m.to.z - m.from.z;
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.food < 16 || s.using_item
        || s.hurt_time > 0 || s.gliding || s.vehicle.is_some() || s.vehicle_id.is_some()
        || s.feet() != m.from || (s.pos.y - m.from.y as f64).abs() > 0.01
        || m.from.y != m.to.y || dx.abs() + dz.abs() != 1 || !m.breaks.is_empty() || m.place.is_some()
        || next.from != m.to || next.to != m.to.offset(dx, 0, dz) || !next.sprint
        || next.kind != MoveKind::Traverse || !next.breaks.is_empty() || next.place.is_some()
    {
        return false;
    }
    let axis = Vec3::new(dx as f64, 0., dz as f64);
    let side = Vec3::new(dz as f64, 0., -axis.x);
    if crate::geom::wrap_degrees(s.yaw - yaw_of(axis)).abs() > 10.
        || s.vel.dot(side).abs() > 0.045 || s.vel.horizontal_length() > 0.32
        || s.pos.sub(m.from.bottom_center()).dot(side).abs() > 0.12
    {
        return false;
    }
    [m.from, m.to, next.to].into_iter().all(|p| {
        [-1, 0, 1].into_iter().all(|offset| {
            let q = p.offset(dz * offset, 0, -dx * offset);
            world.block(q.down()).is_some_and(|b| super::surface::stable(&b))
                && [q, q.up()].into_iter().all(|b| world.block(b).is_some_and(|v| super::surface::open(&v)))
        })
    })
}

// Check beyond the landing and on either shoulder. A submerged bottom
// is not a safe runout, even when the lava itself is only one block deep.
fn exposed_ascent(world: &dyn BlockView, m: &Move) -> bool {
    let dx = m.to.x - m.from.x;
    let dz = m.to.z - m.from.z;
    [(dx, dz), (-dz, dx), (dz, -dx)].into_iter().any(|(x, z)| {
        for depth in 1..=3 {
            let Some(b) = world.block(m.to.offset(x, -depth, z)) else { return true; };
            if b.dangerous || b.unsafe_floor || b.is_lava() { return true; }
            if b.standable() { return false; }
        }
        true
    })
}

fn walk(s: &Snapshot, world: &dyn BlockView, m: &Move, c: &mut Controls, escape: bool) {
    let target = m.to.bottom_center();
    let to = target.sub(s.pos);
    let horizontal = to.horizontal_length();
    let want_yaw = if horizontal > 0.05 { yaw_of(to) } else { s.yaw };
    // Retreat may face a shield backwards after navigation. Waiting for
    // camera alignment there would turn partway, face the attacker again
    // and never walk. Issue the checked ground leg in world space first.
    let direct = escape && matches!(m.kind, MoveKind::Traverse | MoveKind::Diagonal
        | MoveKind::Ascend | MoveKind::Descend | MoveKind::Fall);
    c.yaw = Some(if direct { want_yaw } else { approach_angle(s.yaw, want_yaw, 35.0) });
    c.pitch = Some(if m.kind == MoveKind::Downward { 90.0 } else { 15.0 });
    let aligned = direct || (crate::geom::wrap_degrees(want_yaw - s.yaw)).abs() < 45.0;
    if horizontal > 0.15 {
        // Rotate in place before committing. Fractional forward input is
        // still a full key press on a digital keyboard.
        c.forward = if aligned { 1.0 } else { 0.0 };
    }
    c.sprint = m.sprint && aligned && horizontal > 1.0 && s.food > 6 && !s.in_water;
    match m.kind {
        MoveKind::Ascend => {
            c.jump = s.on_ground && aligned && horizontal < 1.3 || s.in_water
                || world.block(m.from).is_some_and(|b| b.climbable);
            // The sprint impulse can persist into a one-block ascent even
            // when the route disabled sprint. Aiming back at the landing
            // after passing its center leaves too little time to brake.
            if matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
                && !s.in_water && !s.in_lava && m.to.y == m.from.y + 1
                && (s.on_ground && c.jump && s.sprinting || !s.on_ground && s.pos.y >= target.y)
                && exposed_ascent(world, m)
            {
                if s.on_ground {
                    c.jump = false;
                    c.sneak = true;
                    c.forward = 0.;
                    c.sprint = false;
                } else {
                    // Only after clearing the lip. Earlier braking can
                    // strand a normal walk jump against the vertical face.
                    super::precision::jump(s, m, c);
                }
            }
        }
        MoveKind::Parkour => super::precision::jump(s, m, c),
        MoveKind::Pillar => c.forward = 0.0,
        MoveKind::Swim => {
            if m.to.y >= m.from.y || s.eye_in_water && s.air < s.max_air / 2 {
                c.jump = true;
            } else {
                c.sneak = true;
            }
        }
        MoveKind::Climb => super::precision::climb(s, world, m, c),
        MoveKind::Downward => {
            c.forward = 0.0;
        }
        _ => {
            // Bump over small obstacles (stairs/slabs) and keep afloat.
            let ahead = m.to;
            if s.on_ground && world.block(ahead).is_some_and(|b| b.collision > 0.0 && b.collision <= 1.0 && !b.passable()) && horizontal < 1.2 {
                c.jump = true;
            }
            if s.in_water {
                c.jump = true;
            }
        }
    }
    // With digital controls the player carries momentum into turns. A
    // valid one-block traverse can still overshoot a cliff or tree canopy.
    // Crouching affects only level walking, never a planned gap or descent.
    if s.on_ground && !s.in_water && matches!(m.kind, MoveKind::Traverse | MoveKind::Diagonal) {
        let dx = (m.to.x - m.from.x).signum();
        let dz = (m.to.z - m.from.z).signum();
        let exposed = |p: BlockPos| {
            (1..=3).all(|drop| world.block(p.offset(0, -drop, 0))
                .is_none_or(|b| !b.standable() || b.dangerous))
        };
        if exposed(m.to.offset(dx, 0, dz))
            || (s.vel.horizontal_length() > 0.08
                && exposed(s.pos.add(s.vel.horizontal().scale(3.)).block()))
        {
            c.sprint = false;
            c.sneak = true;
            if !aligned { c.forward = 0.; }
        }
    }
    if horizontal < 0.15 && matches!(m.kind, MoveKind::Traverse | MoveKind::Diagonal) {
        c.forward = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn bridge_needs_a_side_face_and_a_real_floor() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:cobblestone", 12);
        let goal = BlockPos::new(1, 64, 0);
        for y in 45..64 { sim.world.set(BlockPos::new(1, y, 0), "minecraft:air"); }
        let mut nav = Navigator::default();
        nav.start(Goal::Block(goal), NavSettings {allow_parkour:false, ..Default::default()});
        sim.tick = 10;
        sim.pos.x = 0.97;
        let before = nav.tick(&sim.snapshot(), &sim.world);
        assert!(before.sneak && before.forward < 0.0 && !before.use_click);
        sim.pos.x = 1.15;
        let mut aimed = sim.snapshot();
        aimed.crosshair = Some(Crosshair::Block { pos: BlockPos::new(0, 63, 0), face: [1,0,0] });
        let beyond = nav.tick(&aimed, &sim.world);
        assert!(beyond.sneak && beyond.use_click);
        assert!(nav.active());
        sim.world.set(goal.down(), "minecraft:cobblestone");
        nav.tick(&sim.snapshot(), &sim.world);
        assert_eq!(nav.state, NavState::Arrived);
    }

    #[test]
    fn only_escape_can_walk_backwards_immediately_and_still_brakes_at_a_cliff() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.9));
        let mut s = sim.snapshot();
        s.yaw = 0.;
        let m = Move { from:s.feet(), to:s.feet().offset(0,0,-1), kind:MoveKind::Traverse,
            breaks:vec![], cost:1., sprint:true, place:None };
        for y in 1..=4 { sim.world.set(m.to.offset(0,-y,-1), "air"); }
        let mut ordinary = Controls::idle();
        walk(&s, &sim.world, &m, &mut ordinary, false);
        assert_eq!(ordinary.forward, 0.);
        let mut escape = Controls::idle();
        walk(&s, &sim.world, &m, &mut escape, true);
        assert!(escape.forward > 0. && escape.sneak && !escape.sprint);
        assert!(crate::geom::view_vector(escape.yaw.unwrap(), 0.).z < -0.99);
    }

    #[test]
    fn exposed_nether_ascent_sheds_sprint_and_brakes_before_the_edge() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for side in [false, true] {
                let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
                let mut s = sim.snapshot();
                s.dimension = "minecraft:the_nether".into();
                let axis = Vec3::new(dx as f64, 0., dz as f64);
                s.yaw = yaw_of(axis);
                s.sprinting = true;
                let m = Move { from:s.feet(), to:s.feet().offset(dx,1,dz), kind:MoveKind::Ascend,
                    breaks:vec![], cost:1., sprint:false, place:None };
                sim.world.set(m.to.down(), "warped_nylium");
                let input = |s: &Snapshot, w: &GridWorld| {
                    let mut c = Controls::idle();
                    walk(s, w, &m, &mut c, false);
                    c
                };
                assert!(input(&s, &sim.world).jump);
                if side {
                    sim.world.set(m.to.offset(-dz,-1,dx), "lava");
                } else {
                    for h in 1..=4 { sim.world.set(m.to.offset(dx,-h,dz), "air"); }
                }
                let stop = input(&s, &sim.world);
                assert!(stop.sneak && !stop.jump && !stop.moving());
                s.sprinting = false;
                assert!(input(&s, &sim.world).jump);
                s.on_ground = false;
                s.pos = m.to.bottom_center().sub(axis.scale(0.25)).add(Vec3::new(0.,0.15,0.));
                s.vel = axis.scale(0.24).add(Vec3::new(0.,0.14,0.));
                let brake = input(&s, &sim.world);
                assert!(brake.forward < 0. && !brake.sprint && !brake.jump);
                s.vel = axis.scale(0.01);
                assert!(input(&s, &sim.world).forward > 0.);
            }
        }
    }

    #[test]
    fn traverse_brakes_before_cliff_but_keeps_speed_on_level_ground() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.1, 64., 0.5));
        let mut s = sim.snapshot();
        s.yaw = -90.;
        let m = Move { from:s.feet(), to:s.feet().offset(1,0,0), kind:MoveKind::Traverse,
            breaks:vec![], cost:1., sprint:true, place:None };
        let mut c = Controls::idle();
        walk(&s,&sim.world,&m,&mut c,false);
        assert!(c.sprint && !c.sneak);
        for y in 1..=4 {
            sim.world.set(m.to.offset(1,-y,0), "air");
        }
        let mut c = Controls::idle();
        walk(&s,&sim.world,&m,&mut c,false);
        assert!(!c.sprint && c.sneak && c.forward > 0.);
    }

    #[test]
    fn only_pinned_upper_lake_cuts_use_the_reserved_iron() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 68., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(2, "iron_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let diamond = s.inventory[0].as_mut().unwrap();
        diamond.damage = diamond.max_damage - 469;
        let from = s.feet();
        let to = from.offset(1,-1,0);
        sim.world.set(to, "stone");
        let rock = crate::blocks::classify("stone");
        assert_eq!(inventory::best_tool_for(&s, &rock), Some(0));
        let mut nav = Navigator::default();
        nav.start(Goal::Block(to), NavSettings::default());
        nav.moves.push(Move { from, to, kind: MoveKind::Descend, cost: 1.,
            breaks: vec![to], place: None, sprint: false });
        assert_eq!(nav.lake_pick(&s, &rock, to), None);
        nav.mark_lake_stair(&s);
        let mut c = Controls::default();
        nav.mine(&s, &sim.world, to, &mut c);
        assert_eq!(c.select, Some(2));
        assert_eq!(nav.lake_pick(&s, &rock, to.up()), None);
        assert_eq!(nav.lake_pick(&s, &crate::blocks::classify("diamond_ore"), to), None);
        s.inventory[2].as_mut().unwrap().damage += 33;
        assert_eq!(nav.lake_pick(&s, &rock, to), None);
        s.inventory[2].as_mut().unwrap().damage -= 1;
        assert_eq!(nav.lake_pick(&s, &rock, to), Some(2));
        nav.replans = 1;
        assert_eq!(nav.lake_pick(&s, &rock, to), None);
        nav.replans = 0;
        nav.start(Goal::Block(to), NavSettings::default());
        assert_eq!(nav.lake_pick(&s, &rock, to), None);
    }

    #[test]
    fn deep_survey_reserves_iron_for_diamonds_and_leaves_worn_tools_alone() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, -21., 0.5));
        sim.give(2, "iron_pickaxe", 1);
        sim.give(14, "stone_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.on_ground = true;
        let rock = crate::blocks::classify("deepslate");
        let mut nav = Navigator::default();
        nav.start(Goal::Block(s.feet().offset(4,-4,0)), NavSettings::default());
        nav.mark_diamond_survey();
        assert_eq!(nav.tunnel_pick(&s,&rock),None, "fresh iron covers depth");
        let iron = s.inventory[2].as_mut().unwrap();
        iron.damage = iron.max_damage - 72;
        assert_eq!(inventory::best_tool_for(&s,&rock),Some(2));
        assert_eq!(nav.tunnel_pick(&s,&rock),Some(14));
        assert_eq!(nav.tunnel_pick(&s,&crate::blocks::classify("deepslate_diamond_ore")),None);
        for id in ["obsidian","iron_ore","gravel","dirt"] {
            assert_eq!(nav.tunnel_pick(&s,&crate::blocks::classify(id)),None);
        }
        let stone = s.inventory[14].as_mut().unwrap();
        stone.damage = stone.max_damage-3;
        assert_eq!(nav.tunnel_pick(&s,&rock),None);
        s.inventory[14].as_mut().unwrap().damage = 0;
        nav.start(Goal::Block(s.feet().offset(1,0,0)),NavSettings::default());
        assert_eq!(nav.tunnel_pick(&s,&rock),None);
    }

    #[test]
    fn packed_survey_finishes_plain_stone_on_rock_only_with_a_backup() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, -21., 0.5));
        for i in 0..34 {
            sim.give(i, "cobblestone", 64);
        }
        sim.give(2, "iron_pickaxe", 1);
        sim.give(14, "stone_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.on_ground = true;
        let mut nav = Navigator::default();
        nav.start(Goal::Block(s.feet().offset(4,-4,0)), NavSettings::default());
        nav.mark_diamond_survey();
        let rock = crate::blocks::classify("deepslate");
        let iron = s.inventory[2].as_mut().unwrap();
        iron.damage = iron.max_damage - 72;
        for left in 1..=3 {
            let stone = s.inventory[14].as_mut().unwrap();
            stone.damage = stone.max_damage - left;
            assert_eq!(nav.tunnel_pick(&s, &rock), Some(14));
            assert_eq!(nav.tunnel_pick(&s, &crate::blocks::classify("diamond_ore")), None);
        }
        s.inventory[14].as_mut().unwrap().plain_pick = false;
        assert_eq!(nav.tunnel_pick(&s, &rock), None);
        s.inventory[14].as_mut().unwrap().plain_pick = true;
        let iron = s.inventory[2].as_mut().unwrap();
        iron.damage = iron.max_damage - 3;
        assert_eq!(nav.tunnel_pick(&s, &rock), None);
    }

    #[test]
    fn pinned_return_fallback_excludes_iron_and_custom_picks() {
        let mut sim=Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
        for (slot,id,left) in [(2,"iron_pickaxe",3),(8,"wooden_pickaxe",2),(14,"stone_pickaxe",3)] {
            sim.give(slot,id,1);
            let pick=sim.inventory[slot].as_mut().unwrap();
            pick.damage=pick.max_damage-left;
        }
        let mut s=sim.snapshot();
        s.integrated=true;
        let f=s.feet();
        let to=f.offset(1,1,0);
        let p=to.up();
        let mut nav=Navigator::default();
        nav.start(Goal::Block(to),NavSettings::default());
        nav.moves=vec![Move{from:f,to,kind:MoveKind::Ascend,breaks:vec![p],place:None,cost:1.,sprint:false}];
        let rock=crate::blocks::classify("stone");
        assert_eq!(inventory::best_tool_for(&s,&rock),Some(2));
        assert_eq!(nav.last_return_pick(&s,p,&rock),None);
        nav.mark_return_cut();
        assert_eq!(nav.last_return_pick(&s,p,&rock),Some(14));
        assert_eq!(nav.last_return_pick(&s,p,&crate::blocks::classify("iron_ore")),None);
        assert_eq!(nav.last_return_pick(&s,to,&rock),None);
        // Native stacks with a custom name or another override must be
        // spared even when the adapter does not enumerate enchantments.
        s.inventory[14].as_mut().unwrap().plain_pick=false;
        assert_eq!(nav.last_return_pick(&s,p,&rock),Some(8));
        s.inventory[14].as_mut().unwrap().plain_pick=true;
        s.inventory[14].as_mut().unwrap().enchantments.push(("unbreaking".into(),1));
        assert_eq!(nav.last_return_pick(&s,p,&rock),Some(8));
        s.inventory[8]=None;
        s.selected=2;
        assert_eq!(nav.last_return_pick(&s,p,&rock),Some(0));
        for i in 0..9 { s.inventory[i]=s.inventory[2].clone(); }
        assert_eq!(nav.last_return_pick(&s,p,&rock),Some(9));
        s.integrated=false;
        assert_eq!(nav.last_return_pick(&s,p,&rock),None);
        s.integrated=true;
        nav.start(Goal::Block(to), NavSettings::default());
        assert_eq!(nav.last_return_pick(&s,p,&rock),None);
    }

    fn straight_lane(dx: i32, dz: i32, length: i32) -> (Sim, Navigator) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.yaw = yaw_of(Vec3::new(dx as f64, 0., dz as f64));
        let start = sim.pos.block();
        let mut nav = Navigator::default();
        nav.start(Goal::Block(start.offset(dx * length, 0, dz * length)), NavSettings::default());
        nav.moves = (0..length).map(|i| {
            let from = start.offset(dx * i, 0, dz * i);
            Move { from, to: from.offset(dx, 0, dz), kind: MoveKind::Traverse, cost: 1.,
                sprint: true, breaks: vec![], place: None }
        }).collect();
        nav.segment_complete = true;
        (sim, nav)
    }

    #[test]
    fn flat_run_saves_ticks_over_per_cell_braking_in_all_directions() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut sim, mut nav) = straight_lane(dx, dz, 16);
            let (mut reference, baseline) = straight_lane(dx, dz, 16);
            for m in &baseline.moves {
                for _ in 0..10 {
                    if reference.pos.block() == m.to { break; }
                    let mut c = Controls::idle();
                    walk(&reference.snapshot(), &reference.world, m, &mut c, false);
                    reference.apply(&c);
                }
                assert_eq!(reference.pos.block(), m.to);
            }
            let end = reference.pos.block();
            while sim.pos.block() != end && sim.tick < 100 {
                let s = sim.snapshot();
                let c = nav.tick(&s, &sim.world);
                assert!(!c.jump && !c.sneak && !c.use_click && !c.attack_hold);
                if s.feet() == baseline.moves.last().unwrap().from
                    && s.pos.distance(end.bottom_center()) <= 1.
                {
                    assert!(!c.sprint);
                }
                sim.apply(&c);
            }
            assert_eq!(sim.pos.block(), end);
            assert_eq!(nav.replans, 0);
            assert!(sim.tick + 4 <= reference.tick, "{} vs {}", sim.tick, reference.tick);
        }
    }

    #[test]
    fn sprint_carry_respects_live_tread_turns_and_opt_outs() {
        for case in ["straight", "grass", "gap", "water", "lava", "ceiling", "shoulder",
            "ice", "turn", "jump", "bridge", "edit", "hungry", "drift", "opt_out", "slow", "end"]
        {
            let (mut sim, mut nav) = straight_lane(1, 0, 3);
            let p = nav.moves[1].to;
            match case {
                "grass" => sim.world.set(p, "short_grass"),
                "gap" => sim.world.set(p.down(), "air"),
                "water" => sim.world.set(p, "water"),
                "lava" => sim.world.set(p.offset(0, 0, 1), "lava"),
                "ceiling" => sim.world.set(p.up(), "stone"),
                "shoulder" => sim.world.set(p.offset(0, -1, -1), "air"),
                "ice" => sim.world.set(p.down(), "ice"),
                "turn" => nav.moves[1].to = p.offset(-1, 0, 1),
                "jump" => nav.moves[1].kind = MoveKind::Parkour,
                "bridge" => nav.moves[1].kind = MoveKind::Bridge,
                "edit" => nav.moves[1].breaks.push(p),
                "hungry" => sim.food = 15,
                "drift" => sim.vel.z = 0.09,
                "opt_out" => { nav.settings.allow_sprint = false; sim.pos.x = 0.1; }
                "slow" => nav.moves[1].sprint = false,
                "end" => nav.goal = Some(Goal::Block(nav.moves[0].to)),
                _ => {}
            }
            let c = nav.tick(&sim.snapshot(), &sim.world);
            assert_eq!(c.sprint, matches!(case, "straight" | "grass"), "{case}");
            assert!(!c.jump && c.forward > 0., "{case}");
        }
    }

    #[test]
    fn walks_to_goal_in_simulation() {
        let w = GridWorld::flat();
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        let mut nav = Navigator::default();
        nav.start(Goal::Block(BlockPos::new(12, 64, 5)), NavSettings::default());
        for _ in 0..400 {
            let snap = sim.snapshot();
            let c = nav.tick(&snap, &sim.world);
            sim.apply(&c);
            if nav.state == NavState::Arrived {
                break;
            }
        }
        assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
    }

    #[test]
    fn mines_through_wall_in_simulation() {
        let mut w = GridWorld::flat();
        for z in -30..=30 {
            for y in 64..70 {
                w.set(BlockPos::new(4, y, z), "minecraft:stone");
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:diamond_pickaxe", 1);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(BlockPos::new(8, 64, 0)), NavSettings::default());
        for _ in 0..1200 {
            let snap = sim.snapshot();
            let c = nav.tick(&snap, &sim.world);
            sim.apply(&c);
            if nav.state != NavState::Moving {
                break;
            }
        }
        assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
        assert!(nav.blocks_broken > 0 && nav.blocks_broken <= sim.broken);
    }

    #[test]
    fn shaft_hotbar_handoffs_overlap_aim_and_takeoff_but_never_click() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(1, "diamond_pickaxe", 1);
        sim.give(2, "cobblestone", 8);
        let mut s = sim.snapshot();
        s.selected = 2;
        s.on_ground = true;
        let from = s.feet();
        let head = from.up().up();
        sim.world.set(head, "stone");
        let mut nav = Navigator::default();
        nav.start(Goal::Block(from.up()), NavSettings::default());
        nav.moves.push(Move { from, to: from.up(), kind: MoveKind::Pillar, cost: 12.,
            breaks: vec![head], place: Some(from), sprint: false });
        let c = nav.tick(&s, &sim.world);
        assert_eq!(c.select, Some(1));
        assert!(c.pitch.is_some_and(|v| v < -80.) && !c.jump && !c.attack_hold && !c.use_click);
        sim.world.set(head, "air");
        s.selected = 1;
        let c = nav.tick(&s, &sim.world);
        assert_eq!(c.select, Some(2));
        assert!(c.jump && c.pitch == Some(90.) && !c.use_click && !c.attack_hold);
        for case in ["airborne", "drift", "offset", "menu_swap"] {
            let mut changed = s.clone();
            match case {
                "airborne" => changed.on_ground = false,
                "drift" => changed.vel.x = 0.1,
                "offset" => changed.pos.z += 0.25,
                _ => changed.inventory.swap(2, 15),
            }
            let c = nav.tick(&changed, &sim.world);
            assert!(!c.jump && !c.use_click && !c.attack_hold, "{case}");
        }
    }

    #[test]
    fn pillars_up_in_simulation() {
        let w = GridWorld::flat();
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        sim.give(1, "minecraft:cobblestone", 32);
        let mut nav = Navigator::default();
        nav.start(Goal::YLevel(67), NavSettings::default());
        for _ in 0..600 {
            let snap = sim.snapshot();
            let c = nav.tick(&snap, &sim.world);
            sim.apply(&c);
            if nav.state != NavState::Moving {
                break;
            }
        }
        assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
        assert!(sim.placed >= 3);
        assert_eq!(nav.blocks_placed, sim.placed);
    }

    #[test]
    fn repeated_empty_search_stops_and_changed_permissions_can_retry() {
        let mut world = GridWorld::flat();
        world.limit = 1;
        let mut sim = Sim::new(world, Vec3::new(0.5, 64., 0.5));
        let goal = Goal::Block(sim.snapshot().feet().down());
        let mut nav = Navigator::default();
        for _ in 0..2 {
            nav.start(goal.clone(), NavSettings { allow_break: false, ..Default::default() });
            assert!(!nav.tick(&sim.snapshot(), &sim.world).active);
            sim.tick += 1;
        }
        assert_eq!(nav.state, NavState::Failed("no_path:exhausted".into()));
        assert_eq!(nav.last_reason.as_deref(), Some("empty_path"));
        nav.start(goal, NavSettings::default());
        nav.tick(&sim.snapshot(), &sim.world);
        assert!(nav.active() && nav.moves.first().is_some_and(|m| m.kind == MoveKind::Downward),
            "retry after enabling digging: {}", nav.status());
    }

    #[test]
    fn refreshing_a_blocked_walk_cannot_renew_the_timeout() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut nav = Navigator::default();
        let goal = Goal::Block(sim.snapshot().feet().offset(8, 0, 0));
        for tick in 0..150 {
            sim.tick = tick;
            nav.start(goal.clone(), NavSettings { max_fruitless_replans: 1, ..Default::default() });
            nav.tick(&sim.snapshot(), &sim.world);
            if !nav.active() { break; }
        }
        assert_eq!(nav.state, NavState::Failed("no_progress:blocked_move".into()));
        assert_eq!(nav.replans, 3);
    }

    #[test]
    fn repeated_knockbacks_are_distinct_from_advancing_replans() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let start = sim.snapshot().feet();
        let mut nav = Navigator::default();
        nav.start(Goal::Block(start.offset(12, 0, 0)), NavSettings {
            max_fruitless_replans: 1, ..Default::default()
        });
        for (x, z) in [(0, 0), (2, 4), (4, 0), (6, 4), (8, 0)] {
            sim.pos = start.offset(x, 0, z).bottom_center();
            nav.tick(&sim.snapshot(), &sim.world);
            assert!(nav.active(), "{}", nav.status());
            assert_eq!(nav.fruitless, 0);
        }
        for z in [4, 0] {
            sim.pos = start.offset(8, 0, z).bottom_center();
            nav.tick(&sim.snapshot(), &sim.world);
        }
        assert_eq!(nav.state, NavState::Failed("no_progress:oscillating".into()));
    }

    #[test]
    fn slow_walk_and_hand_cut_keep_their_progress_allowance() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut nav = Navigator::default();
        nav.start(Goal::Block(sim.snapshot().feet().offset(1, 0, 0)), NavSettings::default());
        for tick in 0..=250 {
            sim.tick = tick;
            sim.pos.x = 0.5 + tick as f64 / 500.;
            nav.tick(&sim.snapshot(), &sim.world);
        }
        assert_eq!(nav.state, NavState::Arrived);
        assert_eq!(nav.replans, 1);

        nav.start(Goal::Block(sim.snapshot().feet().down()), NavSettings::default());
        nav.tick(&sim.snapshot(), &sim.world);
        sim.tick += 120;
        nav.tick(&sim.snapshot(), &sim.world);
        assert!(nav.active() && nav.replans == 1, "{}", nav.status());
    }

    #[test]
    fn airborne_goal_waits_for_landing_without_repeating_searches() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.2, 0.5));
        sim.on_ground = false;
        let mut nav = Navigator::default();
        nav.start(Goal::Block(sim.snapshot().feet()), NavSettings::default());
        for tick in 0..10 {
            sim.tick = tick;
            nav.tick(&sim.snapshot(), &sim.world);
            assert!(nav.active());
        }
        assert_eq!(nav.replans, 1);
        sim.on_ground = true;
        sim.pos.y = 64.;
        nav.tick(&sim.snapshot(), &sim.world);
        assert_eq!(nav.state, NavState::Arrived);
    }

    #[test]
    fn rejected_breaks_cannot_keep_a_job_alive() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:diamond_pickaxe", 1);
        let mut nav = Navigator::default();
        nav.start(Goal::Block(BlockPos::new(0, 63, 0)), NavSettings {
            max_fruitless_replans: 1, ..NavSettings::default()
        });
        let mut attacks = 0;
        for tick in 0..250 {
            // The player stays put, the server never removes the target.
            sim.tick = tick;
            let c = nav.tick(&sim.snapshot(), &sim.world);
            if c.attack_hold { attacks += 1; }
            if !nav.active() { break; }
        }
        assert!(attacks > 0);
        assert!(matches!(nav.state, NavState::Failed(_)), "{}", nav.status());
        assert_eq!(nav.blocks_broken, 0);
    }

    #[test]
    fn denied_pillar_clicks_are_not_placements() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:cobblestone", 32);
        let mut nav = Navigator::default();
        nav.start(Goal::YLevel(65), NavSettings {
            max_fruitless_replans: 1, ..NavSettings::default()
        });
        let mut attempts = 0;
        for _ in 0..400 {
            let mut c = nav.tick(&sim.snapshot(), &sim.world);
            if c.use_click { attempts += 1; }
            c.use_click = false; // server rejects placement, jumping still works
            sim.apply(&c);
            if !nav.active() { break; }
        }
        assert!(attempts > 0);
        assert_eq!(nav.blocks_placed, 0);
        assert!(matches!(nav.state, NavState::Failed(_)), "{}", nav.status());
    }

    #[test]
    fn only_permitted_ground_cover_above_a_planned_cut_can_be_removed() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut snap = sim.snapshot();
        let b = snap.feet().offset(1, -1, 0);
        let mut nav = Navigator::default();
        nav.settings.allow_break = true;
        nav.moves.push(Move { from: snap.feet(), to: b, kind: MoveKind::Descend,
            breaks: vec![b], cost: 1., sprint: false, place: None });
        for (id, allowed, protected, expected) in [
            ("leaf_litter", true, false, true), ("wildflowers", true, false, true),
            ("wheat", true, false, false), ("fern", false, false, false),
            ("leaf_litter", true, true, false),
            ("minecraft:snow[layers=1]", true, false, true),
            ("snow[layers=1]", true, true, false),
            ("snow[layers=1]", false, false, false),
            ("snow[layers=2]", true, false, false),
            ("snow", true, false, false),
            ("powder_snow", true, false, false),
        ] {
            sim.world.set(b.up(), id);
            nav.settings.allow_break = allowed;
            nav.settings.no_break = if protected { vec![Region::new(b.up(),b.up())] } else { vec![] };
            snap.crosshair = Some(Crosshair::Block { pos: b.up(), face: [0,1,0] });
            let mut c = Controls::idle();
            nav.mine(&snap, &sim.world, b, &mut c);
            assert_eq!(c.attack_hold, expected, "{id} {allowed} {protected}");
        }
    }

    #[test]
    fn grass_at_origin_and_on_next_tread_requires_a_fresh_hit_for_each_cut() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
            let mut s = sim.snapshot();
            let from = s.feet();
            let b = from.offset(dx,-1,dz);
            for p in [from,b.up()] {
                sim.world.set(p,"minecraft:short_grass");
                sim.world.set(p.down(),"minecraft:grass_block[snowy=false]");
            }
            let mut nav = Navigator::default();
            nav.start(Goal::Block(b), NavSettings { allow_break:true, ..Default::default() });
            nav.moves.push(Move { from, to:b, kind:MoveKind::Descend, breaks:vec![b],
                cost:1., sprint:false, place:None });
            let aim = |pos| Some(Crosshair::Block { pos, face:[0,1,0] });
            s.crosshair = None;
            let c = nav.tick(&s,&sim.world);
            assert!(!c.attack_hold);
            (s.yaw,s.pitch) = (c.yaw.unwrap(),c.pitch.unwrap());
            for p in [from,b.up(),b] {
                s.tick += 1;
                s.crosshair = aim(p);
                assert!(nav.tick(&s,&sim.world).attack_hold,"{p:?}");
                assert!(matches!(nav.pending_block,Some(Phase::Break(q)) if q==p));
                sim.world.set(p,"air");
                if p != b {
                    s.tick += 1;
                    assert!(!nav.tick(&s,&sim.world).attack_hold,"stale plant hit");
                }
            }
            assert_eq!(sim.world.block(from.down()).unwrap().id,"grass_block");
        }
    }

    #[test]
    fn tall_grass_checks_both_halves_and_protection_even_on_an_upper_hit() {
        for offset in [0.5,0.9] {
            let mut sim = Sim::new(GridWorld::flat(),Vec3::new(offset,64.,0.5));
            let mut s = sim.snapshot();
            let from = s.feet();
            let b = from.offset(1,-1,0);
            let low = b.up();
            let high = low.up();
            let mut n = Navigator::default();
            n.moves.push(Move { from, to:b, kind:MoveKind::Descend, breaks:vec![b],
                cost:1., sprint:false, place:None });
            sim.world.set(low,"minecraft:tall_grass[half=lower]");
            sim.world.set(high,"minecraft:tall_grass[half=upper]");
            let hit = crate::interact::exposed_hit(&sim.world,s.eye(),b).unwrap();
            (s.yaw,s.pitch) = look_angles(s.eye(),hit);
            let p = if offset == 0.9 { high } else { low };
            s.crosshair = Some(Crosshair::Block { pos:p, face:[0,1,0] });
            let swings = |n:&mut Navigator,w:&GridWorld| {
                let mut c = Controls::idle();
                n.mine(&s,w,b,&mut c);
                c.attack_hold
            };
            n.settings.allow_break = false;
            assert!(!swings(&mut n,&sim.world));
            n.settings.allow_break = true;
            for q in [b, low, high] {
                n.settings.no_break = vec![Region::new(q,q)];
                assert!(!swings(&mut n,&sim.world));
            }
            n.settings.no_break.clear();
            assert!(swings(&mut n,&sim.world));
            for bad in ["air","wheat","tall_grass","tall_grass[half=lower]","large_fern[half=upper]","lava"] {
                sim.world.set(high,bad);
                assert!(!swings(&mut n,&sim.world),"{bad}");
            }
        }
    }

    #[test]
    fn snowy_stair_clears_only_intercepting_layer_then_retargets_grass() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            // Off-centre stance on an unbroken snowfield as in series 8.
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.357, 64., 0.5));
            let mut s = sim.snapshot();
            let from = s.feet();
            let b = from.offset(dx,-1,dz);
            for base in [from.down(), b] {
                sim.world.set(base, "minecraft:grass_block[snowy=true]");
                sim.world.set(base.up(), "minecraft:snow[layers=1]");
            }
            let mut n = Navigator::default();
            n.start(Goal::Block(b), NavSettings { allow_break: true, ..Default::default() });
            n.moves.push(Move { from, to:b, kind: MoveKind::Descend, breaks:vec![b],
                cost:1., sprint:false, place:None });
            let aim = |pos| Some(Crosshair::Block { pos, face:[0,1,0] });
            for wrong in [from, from.down(), b.up().offset(dx,0,dz)] {
                s.crosshair = aim(wrong);
                assert!(!n.tick(&s,&sim.world).attack_hold);
                s.tick += 1;
            }
            s.crosshair = aim(b.up());
            n.settings.no_break = vec![Region::new(b,b)];
            let mut denied = Controls::idle();
            n.mine(&s, &sim.world, b, &mut denied);
            assert!(!denied.attack_hold);
            s.tick += 1;
            n.settings.no_break.clear();
            assert!(n.tick(&s,&sim.world).attack_hold);
            assert!(matches!(n.pending_block,Some(Phase::Break(q)) if q==b.up()));
            s.tick += 1;
            assert!(n.tick(&s,&sim.world).attack_hold);
            assert_eq!(n.blocks_broken,0);
            sim.world.set(b.up(),"air");
            s.tick += 1;
            assert!(!n.tick(&s,&sim.world).attack_hold, "stale crosshair");
            assert_eq!(n.blocks_broken,1);
            s.crosshair = aim(b);
            s.tick += 1;
            assert!(n.tick(&s,&sim.world).attack_hold);
            assert!(matches!(n.pending_block,Some(Phase::Break(q)) if q==b));
            sim.world.set(b,"air");
            s.tick += 1;
            s.yaw = yaw_of(b.bottom_center().sub(s.pos));
            let step = n.tick(&s,&sim.world);
            assert_eq!(n.blocks_broken,2);
            assert!(!step.attack_hold && step.moving());
        }
    }

    #[test]
    fn corrected_air_does_not_count_as_a_break() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let mut s = sim.snapshot();
        let p = BlockPos::new(1, 64, 0);
        let mut nav = Navigator::default();
        nav.pending_block = Some(Phase::Break(p));
        s.block_updates = vec![(p, "minecraft:air".into()), (p, "minecraft:stone".into())];
        nav.observe_block(&s, &sim.world);
        s.block_updates.clear();
        nav.observe_block(&s, &sim.world);
        assert_eq!(nav.blocks_broken, 0);
    }

}
