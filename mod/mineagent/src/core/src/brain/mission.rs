//! A bounded, evidence-driven run. Only the existing controllers own input.
//! Replan after each verified step, never after a click alone.
use super::*;

pub(super) struct Mission {
    args: Json,
    dimension: String,
    deadline: u64,
    step_deadline: u64,
    steps: u32,
    max_steps: u32,
    next_check: u64,
    next: Json,
    last_plan: Json,
    waypoints: VecDeque<BlockPos>,
    origin: BlockPos,
    patrol: bool,
    escape: Navigator,
    danger_until: u64,
    safety_since: Option<u64>,
    observed: Option<BlockPos>,
    prior_drops: Vec<i32>,
    before_gather: Option<(String, u32)>,
    failed_log_stance: Option<BlockPos>,
    job: Option<String>,
    phase: &'static str,
    safe_ticks: u32,
    pickup_until: Option<u64>,
    alcove: Option<(BlockPos, BlockPos)>,
    tried_split_cut: bool,
    split_origin: Option<BlockPos>,
}

impl Mission {
    // Snapshot item IDs while the pinned source is still present. An
    // unrelated stack thrown down a narrow shaft can stay next to the ore
    // throughout the pickup window. Never infer its contents from position.
    pub(super) fn observe_prior_drops(&mut self, s: &Snapshot, pin: BlockPos) {
        if self.observed != Some(pin) || self.before_gather.is_none() { return; }
        for e in &s.entities {
            if self.prior_drops.len() >= 16 { break; }
            if e.id > 0 && is_drop_near(e, &[pin]) && !self.prior_drops.contains(&e.id) {
                self.prior_drops.push(e.id);
            }
        }
    }

    pub(super) fn verified_prior_drops(&self, s: &Snapshot, w: &dyn BlockView,
        events: &EventStore, mined_at: &[BlockPos]) -> &[i32]
    {
        if self.prior_drops.is_empty() || self.dimension != s.dimension || self.phase != "gathering"
            || mined_at.len() != 1 || self.observed != Some(mined_at[0])
            || !self.before_gather.as_ref().is_some_and(|(id, n)| s.count(id) > *n)
            || !self.next.get("verify").and_then(Json::as_array).is_some_and(|tests|
                evaluate(s,w,events,tests).is_ok_and(|j| j.b("passed") == Some(true)))
        { return &[]; }
        &self.prior_drops
    }

    // Only pause a credits campaign's own idle planner. Do not interrupt
    // explicit missions, timed steps, pickups, or a committed escape.
    pub(super) fn can_pause_for_meal(&self, s: &Snapshot) -> bool {
        self.args.b("creditsRun") == Some(true)
            && self.args.b("freshWorld") == Some(true)
            && self.dimension == s.dimension
            && !self.expired(s)
            && matches!(self.phase, "planning" | "waiting_for_safety")
            && self.step_deadline == 0
            && self.job.is_none()
            && self.alcove.is_none()
            && self.pickup_until.is_none()
            && !self.escape.active()
    }

    pub(super) fn expired(&self, s: &Snapshot) -> bool {
        s.millis >= self.deadline || (self.step_deadline > 0 && s.millis >= self.step_deadline)
    }
    fn status(&self) -> Json {
        Json::obj()
            .with("active", true)
            .with("phase", self.phase)
            .with("goal", self.args.s("goal").unwrap_or("dragon"))
            .with("steps", self.steps)
            .with("maxSteps", self.max_steps)
            .with("next", self.next.clone())
            .with("lastPlanSnapshot", self.last_plan.clone())
            .with("origin", self.origin.arr())
            .with("remainingWaypoints", self.waypoints.len())
            .with("job", self.job.clone())
            .with("deadline", self.deadline)
    }
}

// Rotten flesh can inflict Hunger. Keep it outside the normal food table.
// Below sprint range, use the minimum needed for escape and hunting.
// Above sprint range a wounded night runner may need two bites before
// the next pursuit. Never spend the last portion short of regeneration.
fn night_ration(s: &Snapshot) -> bool {
    s.health > 4. && s.health <= 12. && (10..18).contains(&s.food)
        && matches!(s.day_time, Some(12000..23000)) && s.can_sleep_now == Some(true)
        && s.vehicle_id.is_none() && !s.eye_in_water && s.sleeping_head.is_none()
        && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit
            || matches!(e.short_kind(),"arrow"|"spectral_arrow"|"trident"|"small_fireball"|"fireball"))
            && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) <= 24.*24.))
}


fn emergency_ration(s: &Snapshot, args: &Json) -> Option<usize> {
    if args.s("goal") != Some("dragon") || args.b("freshWorld") != Some(true)
        || args.b("creditsRun") != Some(true) || !s.integrated || !s.in_world
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || s.creative || s.dead || !s.on_ground || s.in_water || s.in_lava || s.on_fire
        || s.gliding || s.vehicle.is_some() || s.screen_open || s.menu.is_some()
        || s.hurt_time > 0 || s.damage_taken > 0. || !s.health.is_finite() || s.health <= 0.
        || s.food >= 18 || (s.food > 6 && ((s.health > 4. && !night_ration(s)) || s.food + 4 * s.count("rotten_flesh").min(5) < 18))
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player"
            || e.alive && (e.hostile || e.fuse_lit || e.targeting_me || matches!(e.short_kind(),"arrow"|"trident"))
            && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos)<256.))
        || s.inventory.iter().flatten().any(|i| i.count>0 && i.short()!="chicken" && inventory::food_value(&i.id).is_some())
    { return None; }
    (0..36).find(|&i| s.item(i).is_some_and(|it| it.short()=="rotten_flesh" && it.count>0))
}

// The first bites after a hunt can restore sprint immediately. Once safe,
// cooking the last portion can be the difference between a long wounded
// search and regeneration. Never leave the current stance to seek supplies.
fn recovery_roast(s: &Snapshot, w: &dyn BlockView, args: &Json) -> Option<Json> {
    if args.s("goal") != Some("dragon") || args.b("creditsRun") != Some(true)
        || args.b("freshWorld") != Some(true) || args.b("allowBreak") != Some(true)
        || args.b("allowPlace") == Some(false) || !s.integrated || !s.in_world
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !(10..=14).contains(&s.food) || !(s.health > 0. && s.health <= 12.)
        || s.creative || s.dead || !s.on_ground || s.in_water || s.in_lava || s.on_fire
        || s.gliding || s.vehicle.is_some() || s.screen_open || s.menu.is_some()
        || s.using_item || s.blocking || s.hurt_time > 0 || s.damage_taken > 0.
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player"
            || e.alive && (e.hostile || e.fuse_lit || e.targeting_me || matches!(e.short_kind(),"arrow"|"trident"))
            && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos)<24.*24.))
    { return None; }
    let bag = s.inventory.get(..36)?;
    let mut food = bag.iter().flatten().filter(|i| i.count > 0 && i.short() != "chicken"
        && inventory::food_value(&i.id).is_some());
    let raw = food.next()?;
    if raw.count != 1 || food.next().is_some() || s.food + inventory::food_value(&raw.id)?.0 >= 18
        || !matches!(raw.short(), "beef"|"porkchop"|"mutton"|"salmon"|"cod"|"rabbit")
    { return None; }
    let cooked = format!("minecraft:cooked_{}", raw.short());
    if s.food + inventory::food_value(&cooked)?.0 < 18 || s.count("furnace") == 0
        || !bag.iter().flatten().any(|i| i.short().ends_with("_pickaxe")
            && i.durability_left().is_none_or(|n| n > 3))
        || bag.iter().filter(|i| i.is_none()).count() < 3
    { return None; }
    let fuel = crate::workshop::choose_fuel(s, &raw.id, 1)?;
    let burn = crate::workshop::burn_ticks(&fuel)?;
    if !bag.iter().flatten().any(|i| i.id == fuel && i.count * burn >= 200)
        || fuel == "minecraft:stick" && s.count("stick") < 4 && !bag.iter().flatten()
            .any(|i| i.short().ends_with("_log") || i.short().ends_with("_planks") && i.count >= 2)
    { return None; }
    crate::workshop::station_site(s, w, &[])?;
    let verify = Json::obj().with("kind","inventory").with("item", cooked.clone()).with("count",1);
    let job = Json::obj().with("input",raw.id.clone()).with("output",cooked).with("count",1)
        .with("fuel",fuel).with("privateFurnace",true).with("cleanupAfter",true);
    Some(Json::obj().with("stage","food").with("next",Json::obj().with("kind","smelt")
        .with("tool","furnace.smelt").with("arguments",job).with("verify",vec![verify])))
}

impl Brain {
    // One fresh attempt per Hunger window. Only the actual receipt of a
    // first bite permits a second, within six seconds and at higher hunger.
    fn ration_window(&self, s: &Snapshot) -> bool {
        if s.health <= 4. { return true; }
        let mut recent = self.events.events.iter().rev()
            .take_while(|e| s.millis.saturating_sub(e.at_ms) < 36_000)
            .filter(|e| matches!(e.kind.as_str(), "sprint_ration"|"night_ration"|"ate"));
        let Some(last) = recent.next() else { return true; };
        if last.kind != "ate" { return false; }
        let mut orders = recent.filter(|e| matches!(e.kind.as_str(), "sprint_ration"|"night_ration"));
        let Some(first) = orders.next() else { return true; };
        first.kind == "night_ration" && orders.next().is_none() && night_ration(s)
            && s.millis.saturating_sub(first.at_ms) <= 6000
            && last.data.f("food") == Some(s.food as f64)
            && first.data.f("food").is_some_and(|n| n < s.food as f64)
    }

    pub(super) fn holding_emergency_ration(&self, s: &Snapshot) -> bool {
        self.mission.as_ref().is_some_and(|m| m.phase=="emergency_ration"
            && emergency_ration(s,&m.args).is_some() && s.held().is_some_and(|i| i.short()=="rotten_flesh"))
    }

    fn urgent_meal(&mut self, s: &Snapshot, w: &dyn BlockView, args: &Json) {
        // A full bar from chicken preserves the steak for the next descent.
        // Keep normal emergency eating if no such complete meal is available.
        if args.b("creditsRun") == Some(true) && args.b("freshWorld") == Some(true)
            && args.b("prepareDeepMeal") == Some(true)
            && let Some(slot) = crate::progression::deep_meal::travel_bite(s)
        {
            self.begin_meal(s, slot);
        } else {
            self.call_inner("player.eat", &Json::obj(), s, w);
        }
    }


    pub(super) fn mission_status(&self) -> Json {
        self.mission
            .as_ref()
            .map(Mission::status)
            .unwrap_or_else(|| self.mission_result.clone())
    }
    pub(super) fn mission_start(&mut self, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Json {
        if self.mission.is_some()
            || self.jobs.running().is_some()
            || self.nav_task.is_some()
            || self.flight.as_ref().is_some_and(|f| !f.finished())
            || self.eating.is_some()
        {
            return err(
                "busy",
                "Finish or stop current work before starting a mission",
            );
        }
        if s.dead || s.screen_open {
            return err(
                "not_ready",
                "A living player in the world with menus closed is required",
            );
        }
        let patrol = a.s("goal") == Some("route");
        let mut waypoints = VecDeque::new();
        if patrol {
            let Some(list) = a.get("waypoints").and_then(Json::as_array) else {
                return err("invalid_arguments", "waypoints required");
            };
            if list.is_empty() || list.len() > 64 {
                return err("invalid_arguments", "Expected 1 to 64 waypoints");
            }
            for node in list {
                let Some(p) = pos_arg(node) else {
                    return err("invalid_arguments", "Each waypoint needs x,y,z");
                };
                if p.x.unsigned_abs() > 30_000_000
                    || p.z.unsigned_abs() > 30_000_000
                    || p.y < w.min_y()
                    || p.y >= w.max_y()
                {
                    return err("invalid_arguments", "Waypoint outside the world");
                }
                waypoints.push_back(p);
            }
        } else {
            let preview = crate::progression::plan(s, w, &self.events, a);
            if preview.get("error").is_some() {
                return preview;
            }
        }
        if a.b("returnHome") == Some(true) {
            waypoints.push_back(s.feet());
        }
        let mission = Mission {
            args: a.clone(),
            dimension: s.dimension.clone(),
            origin: s.feet(),
            patrol,
            waypoints,
            deadline: s.millis + a.i("seconds").unwrap_or(600).clamp(5, 86400) as u64 * 1000,
            steps: 0,
            max_steps: a.i("maxSteps").unwrap_or(64).clamp(1, 512) as u32,
            step_deadline: 0,
            next_check: 0,
            next: Json::Null,
            last_plan: Json::Null,
            escape: Navigator::default(),
            danger_until: 0,
            safety_since: None,
            observed: None,
            prior_drops: Vec::new(),
            before_gather: None,
            failed_log_stance: None,
            job: None,
            phase: "planning",
            safe_ticks: 0,
            pickup_until: None,
            alcove: None,
            tried_split_cut: false,
            split_origin: None,
        };
        let status = mission.status();
        self.mission = Some(mission);
        self.event("mission_started", status.clone());
        status
    }
    pub(super) fn end_mission(&mut self, why: &str, s: &Snapshot) {
        if let Some(m) = self.mission.take() {
            self.nav.stop();
            self.nav_task = None;
            if m.job.is_some() {
                self.cancel_work(s, why);
            }
            self.eating = None;
            self.mission_result = m
                .status()
                .with("active", false)
                .with("phase", why)
                .with("complete", why == "completed")
                .with("end", s.feet().arr());
            self.event("mission_ended", self.mission_result.clone());
        }
    }

    // Escapes own a separate route so an interrupted trip retains its destination.
    pub(super) fn mission_escape(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        self.workshop.observe_interruption(s, w);
        // The current target may be a spider, or already gone. Check the
        // whole scene before normal single-target combat or a meal resumes.
        if (self.mission.is_some() || self.campaign.is_some())
            && !self.workshop.busy() && !self.extra.paused && !self.extra.busy()
            && let Some(c) = self.combat.creeper_guard(s, w)
        {
            return Some(c);
        }
        if let Some(input) = self.pillar_refuge(s,w) { return Some(input); }
        // Yield this observation to ordinary combat before either short
        // mission retreats or longer campaign escapes can claim the input.
        if (self.mission.is_some() || self.campaign.is_some())
            && !self.workshop.busy() && !self.extra.paused && !self.extra.busy() && self.eating.is_none()
            && !self.escaping_pack(s)
            && self.combat.prepare_defense(s, w, self.mission.as_ref()
                .and_then(|m| m.args.f("retreatHealth")).unwrap_or(9.) as f32)
        {
            if let Some(m) = self.mission.as_mut() {
                m.escape.stop();
                m.safety_since = None;
            }
            return None;
        }
        if let Some(mut controls) = self.campaign_escape(s, w) {
            // Evasion owns movement before ordinary combat can see an arrow.
            // Keep its world-space path even when facing back to block.
            self.combat.guard_retreat(s, w, &mut controls);
            return Some(controls);
        }
        if let Some(controls) = self.approach_bite(s, w) {
            return Some(controls);
        }
        let m = self.mission.as_mut()?;
        if self.workshop.busy()
            || s.screen_open
            || self.combat.order.is_some()
            || s.dead
            || !s.in_world
            || s.dimension != m.dimension
            || m.expired(s)
        {
            return None;
        }
        // Burning at 11 HP just outside the melee radius can become a
        // lethal wait before the next volley. Keep the standoff while an
        // open line of fire remains, including during brief regeneration.
        let retreat = m.args.f("retreatHealth").unwrap_or(9.).clamp(1., 20.) as f32;
        let fleeing_volley = m.escape.active()
            && matches!(m.escape.goal,Some(Goal::RunAway {distance,..}) if distance>=18.);
        let watch_blazes = s.integrated && !s.creative
            && matches!(s.dimension.as_str(),"minecraft:the_nether"|"the_nether")
            && m.args.b("freshWorld")==Some(true)
            && matches!(m.args.s("goal"),Some("eyes"|"dragon"))
            && (fleeing_volley || s.health<=retreat.max(10.)
                || (s.health<=12. && (s.on_fire || s.hurt_time>0 || s.damage_taken>0.)));
        let quiet = crate::progression::quiet_zombified_group(s, &m.args);
        let mut volley = false;
        let mut threats = Vec::new();
        let mut close = false;
        let mut fuse = false;
        for e in &s.entities {
            if !e.hostile
                || crate::progression::neutral_piglin(s, e)
                || (quiet && e.short_kind() == "zombified_piglin")
                || !e.alive
                || e.is_player
                || e.short_kind() == "player"
                || !e.pos.is_finite()
                || e.health.is_some_and(|v| v <= 0.)
            {
                continue;
            }
            let d = e.pos.distance_sqr(s.pos);
            if watch_blazes && e.short_kind()=="blaze" && d < (if fleeing_volley { 18.*18. } else {16.*16.})
                && crate::combat::line_of_sight(w,s.eye(),e.eye())
            {
                volley=true;
                threats.push(e.pos.block());
                continue;
            }
            // A mob on a separate storey cannot keep resetting a low
            // health retreat through a solid ceiling. Preserve all close
            // contacts, active fuses and live damage responses.
            if (25.0..64.).contains(&d) && (e.pos.y - s.pos.y).abs() >= 3.
                && !e.fuse_lit && !e.targeting_me && s.hurt_time == 0 && s.damage_taken <= 0.
                && [0.25, 0.85].into_iter().all(|height| {
                    let aim = e.pos.add(Vec3::new(0., e.height as f64 * height, 0.));
                    let ray = aim.sub(s.eye());
                    (1..16).any(|i| w.block(s.eye().add(ray.scale(i as f64 / 16.)).block())
                        .is_some_and(|b| b.full() && !b.passable()))
                })
            { continue; }
            if d < 64. {
                close |= d < 25.;
                fuse |= e.fuse_lit;
                threats.push(e.pos.block());
            }
        }
        // The progression planner pauses for even one mob within five
        // blocks. Give transient contacts time to pass, then leave even if
        // healthy. Never convert a proximity report into an attack order.
        if !close || m.next.s("kind") != Some("escape") {
            m.safety_since = None;
        }
        let stalled = m
            .safety_since
            .is_some_and(|t| s.millis.saturating_sub(t) >= 1000);
        let urgent = fuse || volley || threats.len() >= 3 || s.health <= retreat;
        if threats.is_empty() && m.escape.active() && s.on_ground {
            m.escape.stop();
            m.next_check = s.millis;
        }
        if (urgent || stalled)
            && !threats.is_empty()
            && s.millis >= m.danger_until
            && (!m.escape.active() || urgent)
            && s.on_ground
            && !s.in_lava
            && !s.in_water
        {
            threats.sort_unstable_by_key(|p| p.dist_sqr(s.feet()));
            threats.truncate(12);
            m.escape.start(
                Goal::RunAway {
                    from: threats,
                    // A short retreat can actually fit inside a mine and
                    // clears the planner's danger radius without consuming
                    // the route or overwriting a pinned gathering target.
                    distance: if volley { 18. } else if urgent { 10. } else { 7. },
                },
                NavSettings {
                    allow_break: false,
                    allow_place: false,
                    allow_water: false,
                    allow_parkour: false,
                    allow_sprint: urgent && s.food > 6,
                    max_fall: 1,
                    max_nodes: 1800,
                    max_fruitless_replans: 2,
                    ..Default::default()
                },
            );
            m.danger_until = s.millis + 1200;
            m.phase = "escaping";
            m.safe_ticks = 0;
        }
        if m.escape.active() {
            if let Some((_, food, _)) = self.eating.as_mut() {
                *food = (*food).min(s.food);
            }
            let mut controls = m.escape.tick_escape(s, w);
            self.combat.guard_retreat(s, w, &mut controls);
            return Some(controls);
        }
        None
    }

    pub(super) fn mission_tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let mut m = self.mission.take()?;
        if m.next.s("kind") == Some("return_to_split") {
            if !m.expired(s) && s.dimension == m.dimension && s.millis < m.next_check
                && !self.campaign_work_unsafe(s) && !m.escape.active()
                && let Some(origin) = m.split_origin
                && let Some(input) = crate::workshop::split_return_step(s, w, origin)
            {
                self.mission = Some(m);
                return Some(input);
            }
            // Already centered, timed out, or no longer safe. Replan once
            // from actual terrain and stock without replaying the return.
            m.split_origin = None;
            m.next = Json::Null;
            m.next_check = 0;
            m.phase = "planning";
        }
        if let Some((origin, site)) = m.alcove {
            if s.dimension != m.dimension || s.feet() != origin || !s.on_ground
                || m.expired(s) || !safe_cut(s, w, site)
            {
                self.mission = Some(m);
                self.end_mission("worksite_changed", s);
                return Some(Controls::idle());
            }
            if let Some(t) = [site.up(), site]
                .into_iter()
                .find(|p| w.block(*p).is_some_and(|b| !b.is_air()))
            {
                // An optional cut loses priority immediately if the pair
                // no longer fits or the player needs to resume survival.
                if m.next.b("splitWorksite") == Some(true)
                    && (self.campaign_work_unsafe(s) || !split_cut_ready(s, w, site))
                {
                    m.alcove = None;
                    m.next = Json::Null;
                    m.step_deadline = 0;
                    self.mission = Some(m);
                    return Some(Controls::idle());
                }
                self.mission = Some(m);
                if s.screen_open {
                    return Some(Controls::idle());
                }
                let hit = crate::interact::exposed_hit(w, s.eye(), t);
                return Some(
                    hit.map_or_else(Controls::idle, |point| super::mining::aim(s, w, t, point)),
                );
            }
            m.alcove = None;
            m.next = Json::Null;
            m.step_deadline = 0;
            self.event(
                "mission_worksite_cleared",
                Json::obj().with("position", site.arr()),
            );
        }
        let result = self.advance(&mut m, s, w);
        self.mission = Some(m);
        if let Some(reason) = result {
            self.end_mission(reason, s);
        }
        None
    }
    fn retry_pickup(&mut self, s: &Snapshot, w: &dyn BlockView, p: BlockPos) {
        let Some(drop) = s.entities.iter()
            .filter(|d| is_drop_near(d, &[p]) && d.pos.distance_sqr(p.center()) <= 2.25
                && d.pos.distance_sqr(s.pos) < 25.)
            .min_by(|a,b| a.pos.distance_sqr(p.center()).total_cmp(&b.pos.distance_sqr(p.center())))
        else { return };
        let goal = pickup_position(w, drop.pos);
        if goal == s.feet() || w.block(goal.down()).is_none_or(|b| !b.standable() || b.falls)
            || [goal, goal.up()].into_iter().any(|q| {
                w.block(q).is_none_or(|b| !b.passable() || b.is_water())
            })
        {
            return;
        }
        self.nav.start(
            Goal::Block(goal),
            NavSettings {
                allow_break: false,
                allow_place: false,
                allow_water: false,
                allow_parkour: false,
                allow_sprint: false,
                max_fall: 1,
                max_nodes: 256,
                ..Default::default()
            },
        );
        self.nav_task = Some(NavTask::Goto);
    }

    fn advance(
        &mut self,
        m: &mut Mission,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<&'static str> {
        if s.millis >= m.deadline {
            return Some("timeout");
        }
        if s.dimension != m.dimension {
            return Some("dimension_changed");
        }
        if m.step_deadline > 0 && s.millis >= m.step_deadline {
            return Some("step_timeout");
        }
        // The route to a buried pin can use up the last qualifying pick
        // before the face is visible. Stop before navigate() can attack it
        // with a wooden spare. This is a supply change, not a bad source:
        // keep the vein eligible and replan without a pickup grace period.
        if m.args.b("pinnedGather") == Some(true)
            && m.next.s("kind") == Some("gather")
            && let Some(p) = m.observed
            && let Some(NavTask::Mine { target: Some(t), blocks, .. }) = &self.nav_task
            && *t == p
            && let Some(block) = w.block(p)
            && blocks.iter().any(|id| id.strip_prefix("minecraft:").unwrap_or(id) == block.id)
            && lost_harvest_tool(s, &block)
        {
            self.nav.stop();
            self.nav_task = None;
            self.mining.reset_progress();
            self.event("mission_harvest_tool_lost", m.next.clone());
            m.next = Json::Null;
            m.observed = None;
            m.next_check = 0;
            m.step_deadline = 0;
            m.safe_ticks = 0;
        }
        // A thrown stack can bounce off the tunnel face. Resume travel
        // promptly on an observed free slot, while retaining the normal
        // timeout if the operation was refused or the drop was recovered.
        if s.millis < m.next_check && m.phase == "packing"
            && let Some(slot) = m.next.i("discardSlot")
            && self.pending_inventory.is_empty() && s.on_ground
            && s.item(slot as usize).is_none()
        {
            m.next_check = 0;
        }
        if m.phase == "settling_iron" && (s.on_ground || s.in_water || s.in_lava || s.on_fire
            || s.hurt_time > 0 || s.damage_taken > 0. || s.fall_distance > 4.
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.))
        {
            m.next_check = 0;
        }
        if s.millis < m.next_check {
            return None;
        }
        if s.screen_open {
            m.next_check = s.millis + 200;
            return None;
        }
        if let Some(job) = m.job.as_ref() {
            // Maintenance is optional. Reconcile observed changes even if the job
            // stopped partway, then let the primary objective resume.
            if m.next.s("kind") != Some("packing")
                && self.jobs.get(job).is_none_or(|j| j.state != JobState::Completed)
            {
                // Only the failed mission's own private smelt can request
                // one cleanup. Never walk back into a fight, restart the
                // failed recipe or count cleanup as a verified smelt.
                if m.phase == "smelting" && self.campaign.is_some()
                    && m.args.b("freshWorld") == Some(true) && m.args.b("pinnedGather") == Some(true)
                    && m.args.b("allowBreak") == Some(true) && m.steps < m.max_steps
                    && self.workshop.interrupted_job(job)
                    && self.jobs.get(job).is_some_and(|j| j.state == JobState::Failed
                        && j.result.b("closedScreen") == Some(true)
                        && matches!(j.result.s("failure"), Some("workshop_interrupted_by_damage" | "workshop_interrupted_by_threat")))
                {
                    if self.campaign_work_unsafe(s) && s.food > 14 {
                        m.next_check = s.millis + 200;
                        return None;
                    }
                    if !self.campaign_work_unsafe(s) && self.workshop.recoverable(job,s,w) {
                        let args = Json::obj().with("recoverInterrupted", job.clone());
                        let id = format!("recover-{}-{}",s.tick,job);
                        let r = self.start_work("station.leave",&args,&id,s,w);
                        if r.get("error").is_none() && let Some(new_job) = r.s("id") {
                            m.job = Some(new_job.to_string());
                            m.next = Json::obj().with("kind","recover_furnace");
                            m.phase = "recovering_furnace";
                            m.steps += 1;
                            m.next_check = s.millis + 200;
                            m.step_deadline = s.millis + 20_000;
                            return None;
                        }
                    }
                }
                return Some("job_failed");
            }
            m.job = None;
        }
        if let Some(until) = m.pickup_until {
            let collected =
                m.next
                    .get("verify")
                    .and_then(Json::as_array)
                    .is_some_and(|conditions| {
                        evaluate(s, w, &self.events, conditions)
                            .is_ok_and(|j| j.b("passed") == Some(true))
                    });
            if collected || s.millis >= until {
                self.nav.stop();
                self.nav_task = None;
            }
        }
        if self.nav_task.is_some() {
            // Let an unfinished route resume once the food bar changes.
            if s.food <= 14
                && !Combat::exposed_to_bow(s, w)
                && s.inventory
                    .iter()
                    .flatten()
                    .any(|i| i.short() != "chicken" && inventory::food_value(&i.id).is_some())
            {
                self.urgent_meal(s, w, &m.args);
                m.phase = "eating";
                m.next_check = s.millis + 500;
            }
            return None;
        }
        if m.next.s("kind") == Some("travel") {
            if !matches!(self.nav.state, NavState::Arrived) {
                return Some("route_blocked");
            }
            if m.waypoints.front() != Some(&s.feet()) {
                return Some("missed_waypoint");
            }
            m.waypoints.pop_front();
        }
        let mut replanned = None;
        if let Some(conditions) = m.next.get("verify").and_then(Json::as_array) {
            if evaluate(s, w, &self.events, conditions)
                .map_or(true, |j| j.b("passed") != Some(true))
            {
                // A dry gravel pickup is a completed roll, not verified
                // flint. Skip only the missing-drop grace. A fresh plan must
                // still identify a different pin or yield to the campaign.
                let gravel_returned = m.next.i("gravelBefore").is_some_and(|before|
                    i64::from(s.count("gravel")) == before + 1)
                    && m.observed.is_some_and(|p| w.block(p).is_some_and(|b| b.is_air())
                        && !s.entities.iter().any(|e| is_drop_near(e, &[p])));
                // An earlier throw can fall back down the shaft while
                // mining. Keep the original inventory test and ore pin;
                // never count a missing ore block as a successful pickup.
                if m.next.s("kind") == Some("gather") && m.args.b("creditsRun") == Some(true)
                    && conditions.iter().any(|test| test.s("kind") == Some("inventory")
                        && test.s("item").is_some_and(|id| s.count(id) == 0))
                    && m.observed.is_some_and(|p| p.dist_sqr(s.feet()) <= 4
                        && w.block(p).is_some_and(|b| b.is_air()))
                    && !self.campaign_work_unsafe(s) && self.make_pickup_room(&m.args, s, w)
                {
                    m.next_check = s.millis + 50;
                    return None;
                }
                if m.safe_ticks < 8 && !gravel_returned {
                    m.safe_ticks += 1;
                    m.next_check = s.millis + 200;
                    return None;
                }
                if m.args.b("pinnedGather") != Some(true) || m.next.s("kind") != Some("gather") {
                    return Some("verification_failed");
                }
                let Some(p) = m.observed else {
                    return Some("verification_failed");
                };
                let Some(block) = w.block(p) else {
                    return Some("verification_failed");
                };
                if block.is_air() {
                    // The source vanished. Keep checking inventory after the
                    // ordinary pickup controller gives up, and allow one
                    // short dry approach to a late drop in the mined cell.
                    if !gravel_returned && m.pickup_until.is_none() {
                        m.pickup_until = Some(s.millis + 3000);
                        self.retry_pickup(s, w, p);
                        m.phase = "checking_pickup";
                        m.next_check = s.millis + 200;
                        return None;
                    }
                    if !gravel_returned && m.safe_ticks < 12 {
                        m.safe_ticks += 1;
                        m.next_check = s.millis + 200;
                        return None;
                    }
                } else if m
                    .next
                    .get("arguments")
                    .and_then(|a| a.get("blocks"))
                    .and_then(Json::as_array)
                    .is_some_and(|ids| {
                        ids.iter()
                            .filter_map(Json::as_str)
                            .any(|id| inventory::normalize(id) == inventory::normalize(&block.id))
                    })
                {
                    // A large tree may have more pins than the cooldown
                    // can hold. Two unchanged logs from the same stance are
                    // enough evidence to request a new approach. Keep the
                    // last pin for the campaign's alternate-face planner.
                    let timber = block.id.ends_with("_log") || block.id.ends_with("_stem");
                    self.mining.defer(s, p, block.id);
                    if timber && s.integrated && m.args.b("freshWorld") == Some(true)
                        && m.args.b("creditsRun") == Some(true) && m.args.b("explore") != Some(false)
                        && s.on_ground && !s.in_water && !s.in_lava
                        && m.failed_log_stance.replace(s.feet()) == Some(s.feet())
                    {
                        self.event("mission_gather_stalled", m.next.clone());
                        return Some("verification_failed");
                    }
                } else {
                    return Some("verification_failed");
                }
                // End the failed pin before selecting a new one. Never
                // substitute a block inside an active mining task or report
                // the old inventory condition as verified.
                let view = self.mining.survey(s, w);
                let alternative = crate::progression::plan(s, &view, &self.events, &m.args);
                let next = alternative.get("next");
                if !next.is_some_and(|n| {
                    n.s("kind") == Some("gather") && n.get("observedAt") != m.next.get("observedAt")
                }) {
                    return Some("verification_failed");
                }
                self.event("mission_gather_replanned", m.next.clone());
                replanned = Some(alternative);
            } else {
                m.failed_log_stance = None;
                self.event("mission_step_verified", m.next.clone());
                if let Some(origin) = m.split_origin.take()
                    && (m.next.b("secondFurnace") == Some(true) || split_pick(&m.next))
                    && m.steps < m.max_steps
                    && !self.campaign_work_unsafe(s) && !m.escape.active()
                    && crate::workshop::split_sites(s, w).is_none()
                    && crate::workshop::split_return_step(s, w, origin).is_some()
                {
                    let mut centered = s.clone();
                    centered.pos = origin.bottom_center();
                    let preview = crate::progression::plan(&centered, w, &self.events, &m.args);
                    // The worksite cuts may have worn out
                    // the stone pick. Return before replacing it so the next
                    // table pickup remains a single checked step away.
                    let replace = m.next.b("secondFurnace") == Some(true)
                        && m.max_steps.saturating_sub(m.steps) >= 2
                        && preview.get("next").is_some_and(split_pick);
                    if replace || preview.get("next").and_then(|n| n.b("splitFurnace")) == Some(true) {
                        m.split_origin = Some(origin);
                        m.tried_split_cut = true; // never excavate a new pair after coming back
                        m.next = Json::obj().with("kind", "return_to_split").with("position", origin.arr());
                        m.phase = "returning_to_furnaces";
                        m.step_deadline = 0;
                        m.next_check = s.millis + 1500;
                        m.safe_ticks = 0;
                        self.event("mission_split_return", m.next.clone());
                        return None;
                    }
                }
            }
        }
        m.pickup_until = None;
        m.next = Json::Null;
        m.safe_ticks = 0;
        m.step_deadline = 0;
        m.observed = None;
        if self.campaign.is_some() && !self.campaign_work_unsafe(s) && !s.using_item
            && self.pending_inventory.is_empty() && self.eating.is_none()
            && let Some(slot)=emergency_ration(s,&m.args)
            && !self.events.events.iter().rev().take_while(|e| s.millis.saturating_sub(e.at_ms) < 60_000)
                .any(|e| e.kind == "eat_failed")
            && self.ration_window(s)
            && (s.health <= 4. || s.food <= 6 || w.block(s.feet().down()).is_some_and(|b|
                b.full() && b.standable() && !b.dangerous && !b.unsafe_floor && !b.falls))
            && !Combat::exposed_to_bow(s,w)
            // Do not displace a close hunt, crop harvest or funded kitchen
            // action for a sprint refill. The old critical-health exception
            // retains priority. Preview only at an otherwise eligible bite.
            && (s.health <= 4. || (!crate::forage::Forage::default().close_prey(s,w)
                && crate::progression::plan(s,w,&self.events,&Json::obj().with("goal","food"))
                    .get("next").is_some_and(|step|step.s("tool").is_none() && step.s("kind")!=Some("harvest"))))
        {
            if s.health > 4. {
                // Cover the entire six-second use timeout plus Hunger's
                // thirty seconds, even if the player spent sprint immediately.
                self.event(if night_ration(s) { "night_ration" } else { "sprint_ration" },Json::obj().with("food",s.food));
            }
            self.begin_meal(s,slot);
            m.phase="emergency_ration";
            m.next_check=s.millis+500;
            return None;
        }
        let urgent = s.food <= 14 && m.args.s("goal") != Some("food");
        let roast = if urgent && self.campaign.is_some() && !self.campaign_work_unsafe(s)
            && !m.escape.active() && !Combat::exposed_to_bow(s, w)
            && s.millis >= self.workshop.smelt_after && self.pending_inventory.is_empty()
            && !self.events.events.iter().rev().take_while(|e| s.millis.saturating_sub(e.at_ms) < 60_000)
                .any(|e| e.kind == "recovery_roast")
        {
            recovery_roast(s, w, &m.args)
        } else { None };
        if urgent && roast.is_none()
            && !Combat::exposed_to_bow(s, w)
            && s.inventory
                .iter()
                .flatten()
                .any(|i| i.short() != "chicken" && inventory::food_value(&i.id).is_some())
        {
            self.urgent_meal(s, w, &m.args);
            m.phase = "eating";
            m.next_check = s.millis + 500;
            return None;
        }

        if m.args.b("pinnedGather") == Some(true)
            && (0..36).any(|i| {
                s.item(i).is_some_and(|it| {
                    inventory::armor_slot(&it.id).is_some_and(|slot| s.item(slot).is_none())
                        || (it.short() == "shield" && s.item(crate::snapshot::OFFHAND).is_none())
                })
            })
        {
            self.pending_inventory.extend(organize_plan(s));
            m.next_check = s.millis + 1500;
            m.phase = "equipping";
            return None;
        }
        // Yield only after verified work and any urgent meal or equipment
        // change. Never suspend a live mine, menu transaction or pickup.
        if m.args.b("creditsRun") == Some(true)
            && (replanned.is_none() || s.can_sleep_now == Some(true)
                || s.day_time.is_some_and(|t| t >= 10500))
            && self.campaign.as_mut().is_some_and(|c| c.pause_for_bed(s))
        {
            return Some("prepare_rest");
        }
        // Eating and equipping have priority. With no safe food left,
        // packing can still release one slot for the next food pickup.
        // A verified grid consumes two whole stacks. Resolve the same
        // pinned plan once before packing to avoid discarding a third.
        if replanned.is_none() && !urgent && !m.patrol && m.args.s("goal") == Some("dragon")
            && m.args.b("creditsRun") == Some(true) && m.args.b("pinnedGather") == Some(true)
            && s.count("diamond") == 3 && s.count("stick") == 2 && s.count("diamond_pickaxe") == 0
            && (0..36).all(|i| s.item(i).is_some())
        {
            let view = self.mining.survey(s, w);
            replanned = Some(crate::progression::plan(s, &view, &self.events, &m.args));
        }
        let packed_pick = !urgent && replanned.as_ref().and_then(|p| p.get("next"))
            .is_some_and(|n| n.b("packedCraft") == Some(true));
        if !packed_pick && !self.campaign_work_unsafe(s) && self.pack_supplies(&m.args, s, w) {
            m.phase = "packing";
            m.next = Json::obj().with("kind", "packing");
            if m.args.b("creditsRun") == Some(true) && s.feet().y < 48
                && let Some(InvOp::Throw { index, all: true }) = self.pending_inventory.front()
            {
                m.next.set("discardSlot", *index as u32);
            }
            m.job = self.jobs.running().map(|j| j.id.clone());
            m.next_check = s.millis + if self.pending_look.is_some() && m.job.is_none()
                && self.pending_inventory.is_empty() { 50 } else { 1500 };
            return None;
        }
        let mut travel = m.patrol;
        if !m.patrol || urgent {
            let food = Json::obj().with("goal", "food");
            // Fresh survival has its own hunger gate. Keep its pinned
            // observations so it can still secure a first log en route.
            let fresh = m.args.s("goal") == Some("dragon") && m.args.b("freshWorld") == Some(true)
                && s.food > 10 && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld");
            // An empty pack cannot be refilled by an Overworld crop
            // search on the central End island. Carried meals already
            // take priority above, including after a tracking gap.
            let arena = m.args.s("goal") == Some("dragon")
                && matches!(s.dimension.as_str(), "minecraft:the_end" | "the_end");
            // Preserve the Nether meal planner and its restricted furnace
            // permissions. The generic food goal looks for Overworld fuel.
            let args = if urgent && !fresh && !arena && !crate::progression::fresh_nether(s, &m.args) {
                &food
            } else {
                &m.args
            };
            let plan = if let Some(plan) = roast {
                // Keep normal job verification and station recovery. A failed
                // attempt must not block the next ordinary emergency bite.
                self.event("recovery_roast", plan.clone());
                plan
            } else if let Some(plan) = replanned.filter(|_| !urgent) {
                plan
            } else if args.b("pinnedGather") == Some(true) {
                let view = self.mining.survey(s, w);
                crate::progression::plan(s, &view, &self.events, args)
            } else {
                crate::progression::plan(s, w, &self.events, args)
            };
            m.last_plan = Json::obj()
                .with("tick", s.tick)
                .with("block", s.feet().arr())
                .with("onGround", s.on_ground)
                .with("inWater", s.in_water)
                .with("surveyLakes", args.b("surveyLakes"))
                .with("stage", plan.s("stage"));
            if plan.b("complete") == Some(true) {
                travel = true;
            } else {
                m.next = plan.get("next").cloned().unwrap_or(Json::Null);
                m.observed = m
                    .next
                    .get("observedAt")
                    .and_then(Json::as_array)
                    .filter(|a| a.len() == 3)
                    .map(|a| {
                        BlockPos::from_arr(std::array::from_fn(|i| {
                            a[i].as_i64().unwrap_or(0) as i32
                        }))
                    });
            }
        }
        if travel {
            let Some(&p) = m.waypoints.front() else {
                return Some("completed");
            };
            if m.steps >= m.max_steps {
                return Some("step_limit");
            }
            let goal = Goal::Block(p);
            self.nav.start(
                goal,
                NavSettings {
                    allow_place: m.args.b("allowPlace").unwrap_or(false),
                    allow_break: m.args.b("allowBreak").unwrap_or(false),
                    max_fall: 2,
                    allow_parkour: false,
                    ..Default::default()
                },
            );
            self.nav_task = Some(NavTask::Goto);
            m.next = Json::obj().with("kind", "travel").with("target", p.arr());
            m.phase = "travel";
        } else {
            if m.steps >= m.max_steps {
                return Some("step_limit");
            }
            // A failed flint roll can otherwise select another pin forever
            // while a vein remains visible. Yield only to an authorized,
            // ready campaign controller, before dispatching the next mine.
            if m.next.s("kind") == Some("gather")
                && m.next.b("forFlint") == Some(true)
                && s.food > 10
                && self.campaign.as_ref().is_some_and(|c| c.can_recycle(s, w, &m.next))
            {
                return Some("needs_assistance");
            }
            // The last pinned ore of a funded load can be mined during
            // the first cook. Never send a mining flag through public RPC.
            let mut overlap = None;
            let can_overlap = self.campaign.is_some() && m.args.s("goal") == Some("dragon")
                && m.args.b("freshWorld") == Some(true) && m.args.b("pinnedGather") == Some(true)
                && m.args.b("allowBreak") == Some(true)
                && m.args.b("allowPlace").unwrap_or(m.args.b("creditsRun") == Some(true));
            if can_overlap && m.next.b("finishIronLoad") == Some(true) && m.next.s("tool") == Some("baritone.mine")
                && let Some(p) = m.observed
                && let Some(smelt) = crate::workshop::iron_overlap(s, w, p)
            {
                m.next = smelt;
                overlap = Some(p);
            }
            if !s.on_ground && m.next.b("settleIron") == Some(true) && m.phase != "settling_iron" {
                // No movement, job or stale scout while landing. Replan
                // once, then allow the ordinary fallback even if airborne.
                // Armor has no fallback action in flight. Allow the
                // short drop to finish, waking on first grounded tick.
                let wait = if m.next.s("kind") == Some("settle") { 500 } else { 50 };
                m.phase = "settling_iron";
                m.next = Json::Null;
                m.next_check = s.millis.saturating_add(wait);
                return None;
            }
            let Some(tool) = m.next.s("tool") else {
                if m.next.s("kind") == Some("escape") {
                    m.phase = "waiting_for_safety";
                    m.safety_since.get_or_insert(s.millis);
                    m.next_check = s.millis + 500;
                    return None;
                }
                return Some("needs_assistance");
            };
            let args = m.next.get("arguments").cloned().unwrap_or(Json::obj());
            match tool {
                "baritone.mine" => {
                    let Some(p) = m.observed else {
                        return Some("unverified_source");
                    };
                    let blocks: Vec<_> = args
                        .get("blocks")
                        .and_then(Json::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(inventory::normalize))
                        .collect();
                    if !w.block(p).is_some_and(|b| {
                        blocks.contains(&inventory::normalize(&b.id)) && b.breakable()
                    }) {
                        return Some("source_changed");
                    }
                    if m.args.b("pinnedGather") == Some(true) && m.next.b("forFlint") == Some(true)
                        && blocks.as_slice() == ["minecraft:gravel"] && args.i("quantity") == Some(1)
                        && !s.entities.iter().any(|e| is_drop_near(e, &[p]))
                    {
                        m.next.set("gravelBefore", s.count("gravel"));
                    }
                    m.prior_drops.clear();
                    m.before_gather = None;
                    if m.args.b("pinnedGather") == Some(true) && m.next.s("kind") == Some("gather")
                        && let Some([test]) = m.next.get("verify").and_then(Json::as_array).map(|v| v.as_slice())
                        && test.s("kind") == Some("inventory")
                        && let Some(id) = test.s("item")
                        && test.i("count").is_some_and(|n| n > i64::from(s.count(id)))
                    {
                        m.before_gather = Some((id.to_string(), s.count(id)));
                        m.observe_prior_drops(s, p);
                    }
                    self.mining.reset_progress();
                    self.nav.start(
                        Goal::GetTo(p),
                        NavSettings {
                            allow_break: m.args.b("allowBreak").unwrap_or(false) && m.next.b("noTerrainEdits") != Some(true),
                            allow_place: m.args.b("allowPlace").unwrap_or(false) && m.next.b("noTerrainEdits") != Some(true),
                            allow_water: false,
                            allow_parkour: false,
                            ..Default::default()
                        },
                    );
                    self.nav_task = Some(NavTask::Mine {
                        blocks,
                        quantity: 1,
                        mined: 0,
                        target: Some(p),
                        mined_at: Vec::new(),
                        collecting: None,
                    });
                    m.phase = "gathering";
                }
                "crafting.craft" | "furnace.smelt" | "player.eat" => {
                    // Do not expose a wounded survivor to a long menu
                    // immediately after a melee attacker leaves view.
                    let recent_hit = tool == "furnace.smelt" && self.campaign.is_some()
                        && m.args.b("freshWorld") == Some(true) && args.b("privateFurnace") == Some(true)
                        && s.health < 12. && s.millis < self.workshop.smelt_after;
                    if Combat::exposed_to_bow(s, w)
                        || tool != "player.eat" && (recent_hit || self.campaign_work_unsafe(s)) {
                        // No job started, so discard its unissued verification
                        // conditions and replan with the next safe observation.
                        m.next = Json::Null;
                        m.phase = "recovering";
                        m.next_check = s.millis + 250;
                        return None;
                    }
                    if m.args.b("pinnedGather") == Some(true)
                        && m.args.b("allowBreak") == Some(true)
                        && let Some((site, optional)) = worksite(s, w, tool, &args)
                            .map(|p| (p, false))
                            .or_else(|| {
                                if tool != "furnace.smelt" { return None; }
                                let view = self.mining.survey(s, w);
                                split_worksite(s, &view, m, &self.events).map(|p| (p, true))
                            })
                    {
                        m.alcove = Some((s.feet(), site));
                        m.phase = "clearing_worksite";
                        m.next = Json::obj()
                            .with("kind", "clear_worksite")
                            .with("position", site.arr());
                        if optional {
                            m.tried_split_cut = true;
                            m.next.set("splitWorksite", true);
                        }
                        m.step_deadline = s.millis + 12000;
                        m.steps += 1;
                        return None;
                    }
                    let id = format!("mission-{}-{}-{}", s.tick, self.events.cursor(), m.steps);
                    let r = self.start_work(tool, &args, &id, s, w);
                    if r.get("error").is_some() {
                        m.next.set("failure", r);
                        return Some("job_rejected");
                    }
                    m.job = r.s("id").map(str::to_owned);
                    if let Some(p) = overlap {
                        self.workshop.mine_while_lit(p);
                    } else if can_overlap && tool == "furnace.smelt" && m.last_plan.s("stage") == Some("armor") {
                        self.workshop.stockpile_while_lit(s, w);
                    }
                    // Record the actual stance again, never the earlier
                    // prediction. Revalidate both sites and the paid split
                    // after the pick is in inventory and cleanup has ended.
                    if tool == "crafting.craft" && (m.next.b("secondFurnace") == Some(true)
                        || split_pick(&m.next) && m.args.b("fastStart") == Some(true)
                            && m.args.b("freshWorld") == Some(true) && m.args.b("splitFurnace") != Some(false)
                            && s.count("furnace") >= 2 && s.count("raw_iron") >= 5
                            && crate::workshop::split_sites(s, w).is_some())
                    {
                        m.split_origin = Some(s.feet());
                    }
                    m.phase = match tool {
                        "crafting.craft" => "crafting",
                        "furnace.smelt" => "smelting",
                        _ => "eating",
                    };
                }
                _ => return Some("needs_assistance"),
            }
        }
        m.steps += 1;
        m.next_check = s.millis + 200;
        m.step_deadline = s.millis
            + if m.phase == "smelting" {
                360_000
            } else {
                90_000
            };
        self.event("mission_step_started", m.next.clone());
        None
    }
}

// Match the planner's resource tiers against the tool the executor
// would actually hold now, including its durability reserve.
fn lost_harvest_tool(s: &Snapshot, block: &crate::blocks::BlockInfo) -> bool {
    let required = match block.id.as_str() {
        "iron_ore" | "deepslate_iron_ore" => 2,
        "diamond_ore" | "deepslate_diamond_ore" => 3,
        "obsidian" => 4,
        _ => return false,
    };
    let tier = match inventory::best_tool_for(s, block)
        .and_then(|i| s.item(i))
        .map(|i| i.short())
    {
        Some("stone_pickaxe" | "copper_pickaxe") => 2,
        Some("iron_pickaxe") => 3,
        Some("diamond_pickaxe" | "netherite_pickaxe") => 4,
        _ => 0,
    };
    tier < required
}

// An adjacent two-block niche lets the bot place, use and retrieve its station
// without losing the only dry standing position. Recheck both cells every tick.
fn safe_cut(s: &Snapshot, w: &dyn BlockView, site: BlockPos) -> bool {
    let f = s.feet();
    if s.dead || !s.on_ground || f.y != site.y
        || f.dist_sqr(site) != 1
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.health < 10.
        || s.entities
            .iter()
            .any(|e| e.alive && e.hostile && e.pos.distance_sqr(s.pos) < 36.)
    {
        return false;
    }
    // Recheck the ceiling even after the upper cell has become air.
    if w.block(site.up().up()).is_none_or(|b| b.falls || b.is_water() || b.is_lava()) {
        return false;
    }
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_water = false;
    [f.down(), site.down()].into_iter().all(|p| {
        w.block(p)
            .is_some_and(|b| b.full() && b.standable() && !b.falls && !b.unsafe_floor)
    }) && [site, site.up()].into_iter().all(|p| {
        w.block(p).is_some_and(|b| {
            b.is_air()
                || (!b.avoid_break
                    && matches!(
                        b.id.as_str(),
                        "dirt"
                            | "stone"
                            | "granite"
                            | "andesite"
                            | "diorite"
                            | "tuff"
                            | "deepslate"
                            | "grass_block"
                    )
                    && ctx.clear_cost(p) < crate::path::cost::INF)
        })
    })
}

// Preview only the two authorised cuts. The real placement still has to
// pass the same checks against observed blocks after mining.
struct ClearedSite<'a>(&'a dyn BlockView, BlockPos);

impl BlockView for ClearedSite<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        if p == self.1 || p == self.1.up() {
            Some(crate::blocks::BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
}

fn split_pick(next: &Json) -> bool {
    next.s("tool") == Some("crafting.craft")
        && next.get("arguments").and_then(|a| a.s("item")) == Some("minecraft:stone_pickaxe")
}

// A second furnace saves roughly forty seconds on a full iron batch.
// Only consider the cell opposite an already usable adjacent station.
// Reuse the real planner on a preview, never dispatch its speculative step.
fn split_worksite(s: &Snapshot, w: &dyn BlockView, m: &Mission, events: &EventStore) -> Option<BlockPos> {
    if m.tried_split_cut || m.args.s("goal") != Some("dragon")
        || m.args.b("pinnedGather") != Some(true) || m.args.b("allowBreak") != Some(true)
        || m.args.b("allowPlace") == Some(false) || m.args.b("splitFurnace") == Some(false)
        || m.args.b("fastStart") != Some(true) || m.args.b("freshWorld") != Some(true)
        || m.next.s("tool") != Some("furnace.smelt") || m.next.b("splitFurnace") == Some(true)
    { return None; }
    let a = m.next.get("arguments")?;
    // Shorter loads must already own both stations. The planner
    // below still verifies the exact split and private fuel budget.
    let count = a.i("count")?;
    if a.s("input") != Some("minecraft:raw_iron")
        || !(count == 8 || (5..=7).contains(&count) && s.count("furnace") >= 2)
        || !a.s("fuel")?.ends_with("_planks") || a.b("privateFurnace") != Some(true)
        || a.b("cleanupAfter") != Some(true)
    { return None; }
    let f = s.feet();
    let first = crate::workshop::station_site(s, w, &[])?;
    if first.y != f.y || first.dist_sqr(f) != 1 { return None; }
    let p = f.offset(f.x - first.x, 0, f.z - first.z);
    if !safe_cut(s, w, p) || !split_cut_ready(s, w, p) { return None; }
    let preview = crate::progression::plan(s, &ClearedSite(w, p), events, &m.args);
    let next = preview.get("next")?;
    let craft = next.b("secondFurnace") == Some(true);
    let remaining = m.max_steps.saturating_sub(m.steps);
    let required = if craft { 3 } else { 2 };
    (remaining >= required && (craft || next.b("splitFurnace") == Some(true))).then_some(p)
}

fn split_cut_ready(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let mut cuts = 0;
    let mut ticks = 0.;
    for q in [p.up(), p] {
        let Some(b) = w.block(q) else { return false; };
        if b.is_air() { continue; }
        if !matches!(b.id.as_str(), "stone" | "andesite" | "granite" | "diorite" | "deepslate" | "tuff")
            || cuts == 0 && crate::interact::exposed_hit(w, s.eye(), q).is_none()
        { return false; }
        let Some(cost) = inventory::best_break_ticks(s, &b) else { return false; };
        ticks += cost;
        cuts += 1;
    }
    // Budget the pickup slots and remaining pick uses before the first
    // swing so mining itself cannot consume the pair's safety reserve.
    cuts > 0 && ticks <= 80.
        && s.inventory.iter().take(36).filter(|it| it.is_none()).count() >= 4 + cuts
        && s.inventory.iter().take(36).flatten().any(|it| it.short().ends_with("_pickaxe")
            && it.count > 0 && it.durability_left().is_some_and(|n| n >= 6 + cuts as u32))
        && crate::workshop::split_sites(s, &ClearedSite(w, p)).is_some_and(|sites| sites.contains(&p))
}

fn worksite(s: &Snapshot, w: &dyn BlockView, tool: &str, args: &Json) -> Option<BlockPos> {
    let station = match tool {
        "furnace.smelt" => "furnace",
        "crafting.craft"
            if !crate::workshop::find_recipe(s, args.s("item")?)?.fits_2x2()
                && crate::interact::nearest_block(s, w, "crafting_table", 5).is_none() =>
        {
            "crafting_table"
        }
        _ => return None,
    };
    if !s.on_ground || s.count(station) == 0
        || crate::workshop::station_site(s, w, &[]).is_some()
        || crate::workshop::centered_site(s, w, &[]).is_some()
    {
        return None;
    }
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .map(|(x, z)| s.feet().offset(x, 0, z))
        .filter(|p| safe_cut(s, w, *p))
        .filter_map(|p| {
            let mut cells = [p.up(), p]
                .into_iter()
                .filter(|q| w.block(*q).is_some_and(|b| !b.is_air()));
            let first = cells.next()?;
            crate::interact::exposed_hit(w, s.eye(), first)?;
            let preview = ClearedSite(w, p);
            if crate::workshop::station_site(s, &preview, &[]) != Some(p)
                && crate::workshop::centered_site(s, &preview, &[]) != Some(p)
            {
                return None;
            }
            let mut ticks = 0.;
            for q in std::iter::once(first).chain(cells) {
                ticks += inventory::best_break_ticks(s, &w.block(q)?)?;
            }
            Some((ticks as u64, p))
        })
        .min()
        .map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn last_beef() -> (Snapshot, GridWorld, Json) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
        for (slot,id,n) in [(0,"stone_pickaxe",1),(1,"furnace",1),(2,"birch_log",3),
                           (3,"stick",2),(4,"beef",1),(5,"rotten_flesh",2)] {
            sim.give(slot,id,n);
        }
        let mut s=sim.snapshot();
        s.integrated=true;
        s.food=12;
        s.health=7.82;
        let args=Json::obj().with("goal","dragon").with("freshWorld",true)
            .with("pinnedGather",true).with("allowBreak",true).with("creditsRun",true);
        (s,sim.world,args)
    }

    #[test]
    fn last_beef_reaches_regeneration_without_a_second_hunt() {
        for mode in ["cook","retry","recent_hit","immediate"] {
            let (mut s,w,args)=last_beef();
            let mut b=Brain::new("trial","epoch".into());
            if mode=="immediate" {
                s.food=6;
                s.inventory[4].as_mut().unwrap().count=3;
            }
            b.call("agent.campaign_start",&Json::obj().with("goal","credits").with("freshWorld",true),&s,&w);
            b.mission_start(&args,&s,&w);
            if mode=="retry" { b.event("recovery_roast",Json::Null); }
            if mode=="recent_hit" { b.workshop.smelt_after=s.millis+5000; }
            b.mission_tick(&s,&w);
            if mode!="cook" {
                assert!(!b.workshop.busy() && b.eating.is_some(),"{mode}");
                continue;
            }
            let m=b.mission.as_ref().unwrap();
            assert!(b.workshop.busy() && b.eating.is_none());
            assert_eq!(m.phase,"smelting");
            let job=m.next.get("arguments").unwrap();
            assert_eq!(job.s("input"),Some("minecraft:beef"));
            assert_eq!(job.s("output"),Some("minecraft:cooked_beef"));
            assert_eq!(job.s("fuel"),Some("minecraft:stick"));
            assert_eq!(job.b("privateFurnace"),Some(true));
            assert_eq!(job.b("cleanupAfter"),Some(true));
            let conditions=m.next.get("verify").unwrap().as_array().unwrap();
            assert_eq!(evaluate(&s,&w,&b.events,conditions).unwrap().b("passed"),Some(false));
            s.inventory[4]=Some(crate::snapshot::Item::new("cooked_beef",1));
            assert_eq!(evaluate(&s,&w,&b.events,conditions).unwrap().b("passed"),Some(true));
        }
    }

    #[test]
    fn reserve_the_last_cut_only_on_a_quiet_funded_site() {
        use crate::snapshot::{Item, EntityInfo};
        for mode in ["danger","no_handles","tool","meal","low","unfunded","placement","public","blocked","pork","mutton"] {
            let (mut s,mut w,mut args)=last_beef();
            match mode {
                "danger" => s.entities.push(EntityInfo {id:2,kind:"minecraft:zombie".into(),hostile:true,
                    alive:true,pos:s.pos.add(Vec3::new(0.,0.,18.)),..Default::default()}),
                "no_handles" => s.inventory[2]=None,
                "tool" => s.inventory[0]=None,
                "meal" => s.inventory[9]=Some(Item::new("bread",1)),
                "low" => s.food=9,
                "unfunded" => s.inventory[3]=None,
                "placement" => args.set("allowPlace",false),
                "public" => s.integrated=false,
                "blocked" => for x in -4..=4 { for z in -4..=4 {
                    if x!=0 || z!=0 {for y in 0..=1 {w.set(s.feet().offset(x,y,z),"minecraft:stone");}}
                }},
                _ => s.inventory[4]=Some(Item::new(if mode=="pork" {"porkchop"} else {"mutton"},1)),
            }
            assert_eq!(recovery_roast(&s,&w,&args).is_some(),matches!(mode,"pork"|"mutton"),"{mode}");
        }
    }

    #[test]
    fn stranded_hunter_uses_a_single_emergency_bite_to_restore_sprint() {
        let mut sim = Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5));
        for (slot,id,n) in [(0,"wooden_pickaxe",1),(1,"stick",2),(2,"acacia_planks",3),
            (3,"rabbit_hide",1),(13,"rotten_flesh",2)] { sim.give(slot,id,n); }
        let mut s=sim.snapshot();
        s.integrated=true;
        s.health=14.4;
        s.food=5;
        let args=Json::obj().with("goal","dragon").with("freshWorld",true).with("creditsRun",true);
        let mut b=Brain::new("trial","epoch".into());
        b.call("agent.campaign_start",&Json::obj().with("goal","credits").with("freshWorld",true),&s,&sim.world);
        b.mission_start(&args,&s,&sim.world);
        b.mission_tick(&s,&sim.world);
        assert_eq!(b.mission_status().s("phase"),Some("emergency_ration"));
        assert!(b.eating.is_some());
        assert!(inventory::food_value("minecraft:rotten_flesh").is_none());
        assert!(b.events.events.iter().any(|e|e.kind=="sprint_ration"));
        for mode in ["cooldown", "close", "harvest"] {
            let mut r=s.clone();
            let mut w=sim.world.clone();
            let mut other=Brain::new("trial","epoch".into());
            match mode {
                "close"=>r.entities.push(crate::snapshot::EntityInfo {
                    id:2,kind:"rabbit".into(),uuid:"hare".into(),alive:true,health:Some(3.),
                    width:0.4,height:0.5,pos:r.pos.add(Vec3::new(2.,0.,0.)),..Default::default()}),
                "harvest"=>w.set(r.feet().offset(1,0,0),"melon"),
                _=>{}
            }
            other.call("agent.campaign_start",&Json::obj().with("goal","credits").with("freshWorld",true),&r,&w);
            other.mission_start(&args,&r,&w);
            if mode=="cooldown" { other.event("sprint_ration",Json::Null); }
            other.mission_tick(&r,&w);
            assert!(other.eating.is_none(),"{mode}");
        }
        for case in ["food","arrow","hurt","water","player","other","invalid"] {
            let mut r=s.clone();
            match case {
                "food"=>r.inventory[7]=Some(crate::snapshot::Item::new("rabbit",1)),
                "arrow"=>r.entities.push(crate::snapshot::EntityInfo {kind:"arrow".into(),alive:true,pos:r.pos,..Default::default()}),
                "hurt"=>r.hurt_time=1,
                "water"=>r.in_water=true,
                "player"=>r.entities.push(crate::snapshot::EntityInfo {is_player:true,..Default::default()}),
                "other"=>r.integrated=false,
                _=>r.health=f32::NAN,
            }
            assert_eq!(emergency_ration(&r,&args),None,"{case}");
        }
        s.inventory[13].as_mut().unwrap().count=1;
        for food in [0,2,5,6,7,9,14,18] {
            s.food=food;
            assert_eq!(emergency_ration(&s,&args),(food<=6).then_some(13),"{food}");
        }
    }

    #[test]
    fn wounded_night_forager_requires_a_clear_gap_and_one_real_receipt_per_bite() {
        let mut sim = Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5));
        sim.give(2,"rotten_flesh",5);
        let mut s = sim.snapshot();
        s.integrated=true;
        s.day_time=Some(20075);
        s.can_sleep_now=Some(true);
        s.health=11.5;
        s.food=13;
        s.millis=10000;
        let args=Json::obj().with("goal","dragon").with("freshWorld",true).with("creditsRun",true);
        for mode in ["day","unknown","short","phantom","fed","well"] {
            let mut r=s.clone();
            match mode {
                "day"=>r.day_time=Some(1000),
                "unknown"=>r.can_sleep_now=None,
                "short"=>r.inventory[2].as_mut().unwrap().count=1,
                "phantom"=>r.entities.push(crate::snapshot::EntityInfo {
                    alive:true,hostile:true,kind:"phantom".into(),pos:r.pos.add(Vec3::new(0.,19.,0.)),
                    ..Default::default()}),
                "fed"=>r.food=18,
                _=>r.health=13.,
            }
            assert_eq!(emergency_ration(&r,&args),None,"{mode}");
        }
        let mut b=Brain::new("trial","epoch".into());
        b.call("agent.campaign_start",&Json::obj().with("goal","credits").with("freshWorld",true),&s,&sim.world);
        b.mission_start(&args,&s,&sim.world);
        b.mission_tick(&s,&sim.world);
        assert!(b.eating.is_some() && !b.ration_window(&s));
        s.food=17;
        s.millis+=1700;
        assert!(!b.ration_window(&s));
        b.events.push("ate",s.millis,Json::obj().with("food",17));
        assert!(b.ration_window(&s));
        b.events.push("night_ration",s.millis,Json::obj().with("food",17));
        b.events.push("ate",s.millis+1700,Json::obj().with("food",17));
        s.millis+=1700;
        assert!(!b.ration_window(&s));
    }

    #[test]
    fn critical_ration_is_scoped_and_rechecked_for_each_bite() {
        let mut sim=Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5));
        sim.give(13,"rotten_flesh",2);
        let args=Json::obj().with("goal","dragon").with("freshWorld",true).with("creditsRun",true);
        let mut s=sim.snapshot();
        s.integrated=true;
        s.food=10;
        s.health=3.;
        assert_eq!(emergency_ration(&s,&args),Some(13));
        assert_eq!(emergency_ration(&s,&Json::obj()),None);
        let mut b=Brain::new("trial","epoch".into());
        assert!(b.call("player.eat",&Json::obj(),&s,&sim.world).get("error").is_some());
        s.inventory[13].as_mut().unwrap().count=1;
        assert_eq!(emergency_ration(&s,&args),None);
        s.food=14;
        assert_eq!(emergency_ration(&s,&args),Some(13));
        for case in 0..6 {
            let mut r=s.clone();
            match case {
                0=>r.food=18,
                1=>r.health=10.,
                2=>r.inventory[5]=Some(crate::snapshot::Item::new("bread",1)),
                3=>r.integrated=false,
                4=>r.hurt_time=3,
                _=>r.entities.push(crate::snapshot::EntityInfo {alive:true,hostile:true,pos:r.pos,..Default::default()}),
            }
            assert_eq!(emergency_ration(&r,&args),None,"{case}");
        }
    }

    #[test]
    fn urgent_meal_preserves_the_probe_only_when_it_still_fills_the_bar() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "cooked_chicken", 1);
        sim.give(3, "cooked_beef", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.food = 14;
        let args = Json::obj().with("creditsRun", true).with("freshWorld", true)
            .with("prepareDeepMeal", true);
        let slot = |state: &Snapshot, a: &Json| {
            let mut b = Brain::new("trial", "epoch".into());
            b.urgent_meal(state, &sim.world, a);
            b.eating.unwrap().2
        };
        assert_eq!(slot(&s, &args), Some(2));
        assert_eq!(slot(&s, &Json::obj()), Some(3));
        for flag in ["freshWorld", "creditsRun", "prepareDeepMeal"] {
            assert_eq!(slot(&s, &args.clone().with(flag, false)), Some(3));
        }
        s.food = 13;
        assert_eq!(slot(&s, &args), Some(3));
        s.food = 14;
        s.health = 17.;
        assert_eq!(slot(&s, &args), Some(3));
        s.health = 20.;
        s.inventory[1] = None;
        assert_eq!(slot(&s, &args), Some(3));
    }

    #[test]
    fn campaign_archer_escape_keeps_moving_under_guard_then_releases_to_sprint() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_pickaxe", 1);
        sim.give(38, "iron_chestplate", 1);
        sim.give(40, "shield", 1);
        let mut b = Brain::new("trial", "epoch".into());
        let args = Json::obj().with("goal", "credits").with("freshWorld", true);
        b.call("agent.campaign_start", &args, &sim.snapshot(), &sim.world);
        sim.entities.push(crate::snapshot::EntityInfo {
            id: 31, kind: "minecraft:skeleton".into(), height: 1.9, alive: true,
            hostile: true, pos: Vec3::new(0.5, 64., 9.5), using_item: Some(true),
            ..Default::default()
        });
        let mut moving_guard = false;
        let mut released = false;
        for tick in 0..40 {
            let mut s = sim.snapshot();
            s.integrated = true;
            // A pursuing shooter holds its separation across the opening volley.
            s.entities[0].pos = s.pos.add(Vec3::new(0., 0., 9.));
            s.entities[0].using_item = Some(tick < 15);
            let c = b.mission_escape(&s, &sim.world).unwrap_or_default();
            if c.use_hold {
                assert!(!c.sprint && !c.attack_click && !c.use_click);
                assert!(crate::geom::view_vector(c.yaw.unwrap(), 0.).z > 0.7);
                moving_guard |= c.moving();
            } else if tick > 25 && c.moving() {
                released = true;
            }
            sim.apply(&c);
        }
        assert!(moving_guard && released && sim.pos.z < 0.5, "{:?}", sim.pos);
    }

    fn interrupted_bite() -> (Brain, Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.food = 15;
        sim.give(0, "stone_pickaxe", 1);
        sim.give(1, "cooked_mutton", 2);
        sim.give(38, "iron_chestplate", 1);
        sim.give(40, "shield", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.selected = 1;
        s.pitch = -65.;
        let mut b = Brain::new("meal", "epoch".into());
        let args = Json::obj().with("goal", "credits").with("freshWorld", true);
        b.call("agent.campaign_start", &args, &s, &sim.world);
        let job = b.start_work("player.eat", &Json::obj(), "bite", &s, &sim.world);
        assert!(job.get("error").is_none());
        assert!(b.arbitrate(&s, &sim.world).use_hold);
        s.using_item = true;
        s.entities.push(crate::snapshot::EntityInfo {
            id: 61, kind: "minecraft:skeleton".into(), height: 1.9, alive: true,
            hostile: true, pos: Vec3::new(0.5, 64., 15.25), using_item: Some(true),
            ..Default::default()
        });
        (b, s, sim.world)
    }

    #[test]
    fn exposed_food_mission_defers_even_the_inventory_swap_until_clear() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.food = 15;
        sim.give(13, "cooked_mutton", 2);
        let mut s = sim.snapshot();
        s.entities.push(crate::snapshot::EntityInfo {
            id: 61, kind: "minecraft:skeleton".into(), height: 1.9, alive: true,
            hostile: true, pos: Vec3::new(0.5, 64., 15.25), using_item: Some(true),
            ..Default::default()
        });
        let mut b = Brain::new("meal", "epoch".into());
        b.mission_start(&Json::obj().with("goal", "food"), &s, &sim.world);
        b.mission_tick(&s, &sim.world);
        assert_eq!(b.mission_status().s("phase"), Some("recovering"));
        assert!(b.pending_inventory.is_empty() && b.eating.is_none() && b.jobs.running().is_none());
        s.entities.clear();
        s.millis += 300;
        b.mission_tick(&s, &sim.world);
        assert_eq!(b.mission_status().s("phase"), Some("eating"));
        assert!(!b.pending_inventory.is_empty() && b.eat_job.is_some());
    }

    #[test]
    fn bow_draw_releases_active_bite_before_shield_and_preserves_the_food_job() {
        let (mut b, mut s, w) = interrupted_bite();
        let job = b.eat_job.clone().unwrap();
        let first = b.arbitrate(&s, &w);
        assert!(!first.use_hold && !first.use_click && first.active);
        assert_eq!(first.select, Some(0));
        assert!(b.campaign_work_unsafe(&s));
        s.tick += 1;
        s.millis += 50;
        s.selected = 0;
        // The client still reports the previous active hand for one frame.
        assert!(!b.arbitrate(&s, &w).use_hold);
        s.tick += 1;
        s.millis += 50;
        s.using_item = false;
        let shield = b.arbitrate(&s, &w);
        assert!(shield.use_hold && !shield.use_click && !shield.sprint);
        assert!(crate::geom::view_vector(shield.yaw.unwrap(), 0.).z > 0.7);
        assert_eq!(b.eat_job.as_ref(), Some(&job));
        assert_eq!(s.food, 15);
    }

    #[test]
    fn incoming_arrow_without_shooter_suspends_bite_until_a_real_hunger_receipt() {
        let (mut b, mut s, w) = interrupted_bite();
        let id = b.eat_job.clone().unwrap();
        s.entities[0] = crate::snapshot::EntityInfo {
            id: 7, kind: "minecraft:arrow".into(), alive: true,
            pos: s.pos.add(Vec3::new(0., 1.5, 8.)), vel: Vec3::new(0., 0., -2.),
            ..Default::default()
        };
        let release = b.arbitrate(&s, &w);
        assert!(!release.use_hold && release.select == Some(0));
        s.selected = 0;
        s.using_item = false;
        s.food = 14;
        s.tick += 130;
        s.millis += 6500;
        assert!(b.arbitrate(&s, &w).use_hold);
        s.entities.clear();
        s.blocking = true;
        s.using_item = true;
        assert!(!b.arbitrate(&s, &w).use_hold);
        s.blocking = false;
        s.using_item = false;
        assert_eq!(b.arbitrate(&s, &w).select, Some(1));
        s.selected = 1;
        assert!(b.arbitrate(&s, &w).use_hold);
        assert!(b.eating.is_some());
        s.food = 20;
        b.arbitrate(&s, &w);
        assert!(b.eating.is_none());
        assert_eq!(b.jobs.get(&id).unwrap().state, JobState::Completed);
    }

    #[test]
    fn bow_behind_a_wall_or_idle_bow_does_not_pause_the_bite() {
        let (mut b, mut s, mut w) = interrupted_bite();
        w.set(BlockPos::new(0, 65, 5), "stone");
        assert!(!Combat::exposed_to_bow(&s, &w));
        assert!(b.arbitrate(&s, &w).use_hold);
        w.set(BlockPos::new(0, 65, 5), "air");
        s.entities[0].using_item = Some(false);
        assert!(!Combat::exposed_to_bow(&s, &w));
    }

    #[test]
    fn wounded_campaign_does_not_start_a_furnace_just_after_a_hit() {
        use crate::snapshot::Item;
        let sim=Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
        let mut s=sim.snapshot();
        let mut b=Brain::new("trial","epoch".into());
        s.health=8.1;
        s.inventory[0]=Some(Item::new("raw_iron",4));
        s.inventory[1]=Some(Item::new("furnace",1));
        s.inventory[2]=Some(Item::new("spruce_planks",1));
        let args=Json::obj().with("goal","iron").with("freshWorld",true);
        b.call("agent.campaign_start",&args,&s,&sim.world);
        b.mission_start(&args,&s,&sim.world);
        s.damage_taken=2.46;
        b.mission_escape(&s,&sim.world);
        s.damage_taken=0.;
        s.millis+=3000;
        b.mission_tick(&s,&sim.world);
        assert_eq!(b.mission_status().s("phase"),Some("recovering"));
        assert!(!b.workshop.busy());
        s.millis+=3100;
        b.mission_tick(&s,&sim.world);
        assert_eq!(b.mission_status().s("phase"),Some("smelting"));
    }

    fn waiting_mission() -> (Brain, Sim) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.health = 15.45;
        sim.food = 16;
        sim.entities.push(crate::snapshot::EntityInfo {
            id: 21,
            uuid: "hostile".into(),
            kind: "minecraft:zombie".into(),
            alive: true,
            hostile: true,
            health: Some(20.),
            width: 0.6,
            height: 1.9,
            pos: Vec3::new(3.5, 64., 0.5),
            ..Default::default()
        });
        let mut b = Brain::new("trial", "epoch".into());
        let args = Json::obj()
            .with("goal", "dragon")
            .with("pinnedGather", true)
            .with("allowBreak", true);
        b.mission_start(&args, &sim.snapshot(), &sim.world);
        b.mission_tick(&sim.snapshot(), &sim.world);
        assert_eq!(b.mission_status().s("phase"), Some("waiting_for_safety"));
        (b, sim)
    }

    #[test]
    fn angry_enderman_reclaims_input_from_an_active_escape_but_breath_does_not_allow_a_stand() {
        let (mut b, mut sim) = waiting_mission();
        for (slot, item) in [(0, "iron_sword"), (37, "iron_leggings"), (38, "iron_chestplate"), (40, "shield")] {
            sim.give(slot, item, 1);
        }
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_end".into();
        s.integrated = true;
        s.on_ground = true;
        s.health = 8.7;
        s.tick = 40;
        s.millis = 2000;
        s.entities[0].kind = "minecraft:enderman".into();
        s.entities[0].height = 2.9;
        b.mission.as_mut().unwrap().dimension = s.dimension.clone();
        // Mere proximity to an angry mob doesn't establish our attacker.
        assert!(b.mission_escape(&s, &sim.world).is_some());
        assert!(b.mission.as_ref().unwrap().escape.active());
        s.tick += 1;
        s.millis += 50;
        s.attacker = Some(21);
        assert!(b.mission_escape(&s, &sim.world).is_none());
        assert!(!b.mission.as_ref().unwrap().escape.active());
        assert!(b.combat.order.is_none());
        s.tick += 30;
        s.millis += 1500;
        s.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:area_effect_cloud".into(), id: 42, pos: s.pos, alive: true,
            ..Default::default()
        });
        assert!(b.mission_escape(&s, &sim.world).is_some());
    }

    #[test]
    fn shielded_iron_scout_beats_the_stalled_retreat_to_first_contact() {
        for (weapon, full) in [("stone_axe", false), ("iron_sword", true)] {
            let (mut b, mut sim) = waiting_mission();
            sim.give(0, weapon, 1);
            sim.give(38, "iron_chestplate", 1);
            sim.give(40, "shield", 1);
            if full {
                sim.give(36, "iron_boots", 1);
                sim.give(37, "iron_leggings", 1);
                sim.give(39, "iron_helmet", 1);
            }
            sim.tick = 40;
            let mut s = sim.snapshot();
            s.attack_strength = 1.;
            s.entities[0].pos.x = 5.;
            // Even if the planner's safety wait expired, close the gap
            // at ordinary speed rather than raising a shield out of range.
            b.mission.as_mut().unwrap().safety_since = Some(0);
            let advance = b.tick(&s, &sim.world);
            assert!(advance.forward > 0. && !advance.use_hold && !advance.jump);
            assert!(!b.mission.as_ref().unwrap().escape.active());
            s.tick += 1;
            s.millis += 50;
            s.entities[0].pos.x = 3.5;
            let hit = b.tick(&s, &sim.world);
            assert!(hit.attack_click && !hit.use_hold && !hit.jump && !hit.moving());
            assert!(b.combat.order.is_none());
            s.tick += 4;
            s.millis += 200;
            s.attack_strength = 0.2;
            let guard = b.tick(&s, &sim.world);
            assert!(guard.use_hold && !guard.attack_click);
        }
    }

    #[test]
    fn single_persistent_pocket_threat_releases_the_wait_without_a_fight() {
        let (mut b, mut sim) = waiting_mission();
        // A narrow dry mine, with a protected wall between the mob and us.
        for x in -10..=1 {
            for z in [-1, 1] {
                for y in 64..=65 {
                    sim.world.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        for y in 64..=65 {
            sim.world.set(BlockPos::new(1, y, 0), "stone");
        }
        let mut fled = false;
        for _ in 0..120 {
            let c = b.tick(&sim.snapshot(), &sim.world);
            if sim.tick < 20 {
                assert!(!c.moving());
            }
            assert!(!c.attack_click && !c.attack_hold && !c.use_click && !c.use_hold);
            fled |= c.moving();
            sim.apply(&c);
            if b.mission.is_none() {
                break;
            }
        }
        assert!(fled);
        assert!(sim.pos.x < -2.0, "{:?}", sim.pos);
        assert_eq!(sim.broken + sim.placed, 0);
        assert!(!b.mission_status().b("complete").unwrap());
        assert_eq!(b.mission_status().s("phase"), Some("needs_assistance"));
        assert_eq!(
            b.mission_status().get("next").unwrap().s("kind"),
            Some("scout")
        );
    }

    #[test]
    fn transient_contact_and_player_identity_never_authorize_mission_actions() {
        let (mut b, mut sim) = waiting_mission();
        sim.tick = 12;
        sim.entities.clear();
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_none());
        assert!(b.mission.as_ref().unwrap().safety_since.is_none());
        let (mut b, mut sim) = waiting_mission();
        sim.entities[0].is_player = true;
        sim.entities[0].fuse_lit = true;
        sim.tick = 50;
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_none());
        assert!(b.combat.order.is_none());
        sim.entities[0].is_player = false;
        sim.entities[0].kind = "minecraft:player".into();
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_none());
        assert!(b.combat.order.is_none());
    }

    #[test]
    fn a_distant_mob_above_a_solid_ceiling_does_not_pin_a_wounded_miner() {
        let (mut b,mut sim)=waiting_mission();
        sim.health=8.;
        sim.entities[0].pos=Vec3::new(3.5,70.,2.5);
        for x in -2..=4 { for z in -2..=4 {
            sim.world.set(BlockPos::new(x,67,z),"stone");
        }}
        assert!(b.mission_escape(&sim.snapshot(),&sim.world).is_none());
        sim.entities[0].fuse_lit=true;
        assert!(b.mission_escape(&sim.snapshot(),&sim.world).is_some());
    }

    #[test]
    fn ridge_creeper_preempts_a_spider_and_holds_through_a_short_observation_gap() {
        let (mut b, mut sim) = waiting_mission();
        sim.entities[0].kind = "minecraft:spider".into();
        sim.entities[0].pos = Vec3::new(3.9, 64., 0.5);
        let mut creeper = sim.entities[0].clone();
        creeper.id = 22;
        creeper.uuid = "second".into();
        creeper.kind = "minecraft:creeper".into();
        creeper.pos.x = 6.05;
        sim.entities.push(creeper);
        sim.give(12, "shield", 1);
        sim.give(0, "beef", 3);
        b.combat.order = Some(CombatOrder {
            request_id: None, target: TargetSpec::Entity("hostile".into()), continuous: false,
            started_ms: 0, deadline_ms: None, rounds: 0, kills: 0, allow_aerial: false,
        });
        let equip = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(matches!(equip.inventory.as_slice(), [crate::snapshot::InvOp::Swap { index: 12, hotbar: 40 }]));
        assert!(!equip.use_hold && !equip.attack_click);
        sim.inventory.swap(12, 40);
        sim.tick += 1;
        sim.entities[1].pos = Vec3::new(0.5, 64., 4.5);
        let release = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(!release.use_hold && !release.attack_click && !release.use_click);
        sim.selected = release.select.unwrap();
        sim.tick += 1;
        let guard = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(guard.use_hold && !guard.attack_click && !guard.sprint);
        assert!(guard.yaw.unwrap().abs() < 0.01);
        assert!(b.combat.order.is_some());
        sim.entities.clear();
        sim.tick += 8;
        let held = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(held.use_hold && !held.moving() && !held.attack_click);
        sim.tick += 1;
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn blocked_creeper_guard_never_retreats_over_a_cliff_or_replaces_a_totem() {
        let (mut b, mut sim) = waiting_mission();
        sim.entities[0].kind = "minecraft:creeper".into();
        sim.give(40, "shield", 1);
        for x in -2..=2 {
            for z in -2..=2 {
                if x != 0 || z != 0 {
                    sim.world.set(BlockPos::new(x, 63, z), "lava");
                }
            }
        }
        let guard = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(guard.use_hold && !guard.moving() && !guard.attack_click);
        let mut s = sim.snapshot();
        s.offhand_cooldown = true;
        assert!(b.combat.creeper_guard(&s, &sim.world).is_none());
        sim.inventory.swap(3, 40);
        sim.give(40, "totem_of_undying", 1);
        assert!(b.combat.creeper_guard(&sim.snapshot(), &sim.world).is_none());
        sim.world.blocks.clear();
        let run = b.combat.creeper_guard(&sim.snapshot(), &sim.world).unwrap();
        assert!(run.sprint && run.forward > 0. && run.inventory.is_empty() && !run.use_hold);
        for y in [64, 65] {
            sim.world.set(BlockPos::new(1, y, 0), "stone");
        }
        assert!(b.combat.creeper_guard(&sim.snapshot(), &sim.world).is_none());
        sim.entities[0].is_player = true;
        sim.world.blocks.clear();
        assert!(b.combat.creeper_guard(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn optional_armor_landing_wakes_early_and_rechecks_real_supplies() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 28., 0.5));
        sim.world.ground = 28;
        for (slot,id,n) in [(0,"iron_pickaxe",1), (1,"water_bucket",1), (2,"flint_and_steel",1),
            (3,"crafting_table",1), (4,"stone_axe",1), (5,"cooked_porkchop",2), (6,"cobblestone",64),
            (7,"furnace",1), (8,"oak_planks",2), (9,"stone_pickaxe",1), (10,"bucket",1),
            (11,"birch_planks",1), (12,"stick",2), (13,"leaf_litter",2), (14,"raw_iron",5),
            (36,"iron_boots",1), (37,"iron_leggings",1), (38,"iron_chestplate",1), (40,"shield",1)]
        {
            sim.give(slot,id,n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        s.on_ground = false;
        s.block_reach = 4.5;
        let mut b = Brain::new("trial", "epoch".into());
        let a = Json::obj().with("goal","dragon").with("pinnedGather",true)
            .with("allowBreak",true).with("allowPlace",true).with("freshWorld",true)
            .with("fastStart",true).with("surveyLakes",false).with("creditsRun",true);
        b.mission_start(&a,&s,&sim.world);
        for _ in 0..3 {
            b.mission_tick(&s,&sim.world);
            assert_eq!(b.mission_status().s("phase"),Some("settling_iron"));
            assert!(b.nav_task.is_none() && b.jobs.running().is_none());
            s.tick += 1;
            s.millis += 50;
        }
        s.on_ground = true;
        b.mission_tick(&s,&sim.world);
        let result = b.mission_status();
        assert_eq!(result.s("phase"),Some("needs_assistance"),"{result}");
        assert_eq!(result.get("next").unwrap().get("lookFor").unwrap().as_array().unwrap()[0].as_str(),
            Some("diamond_ore"),"{result}");
        assert!(b.jobs.running().is_none());
    }

    #[test]
    fn first_iron_load_rechecks_one_landing_instead_of_reversing_the_whole_mine() {
        for case in ["land", "airborne", "short_pick"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 38., 0.5));
            sim.world.ground = 38;
            for (i, (item, n)) in [("stone_pickaxe",1), ("stone_axe",1), ("cooked_mutton",2),
                ("crafting_table",1), ("furnace",2), ("oak_planks",1), ("cobblestone",89),
                ("wooden_pickaxe",1)].into_iter().enumerate()
            {
                sim.give(i, item, n);
            }
            sim.give(38, "iron_chestplate", 1);
            let mut s = sim.snapshot();
            s.integrated = true;
            s.on_ground = false;
            s.block_reach = 4.5;
            s.inventory[0].as_mut().unwrap().damage = if case == "short_pick" { 24 } else { 6 };
            let mut b = Brain::new("trial", "epoch".into());
            let a = Json::obj().with("goal","dragon").with("pinnedGather",true)
                .with("allowBreak",true).with("allowPlace",true).with("freshWorld",true)
                .with("fastStart",true).with("surveyLakes",true).with("creditsRun",true);
            b.mission_start(&a, &s, &sim.world);
            b.mission_tick(&s, &sim.world);
            if case != "short_pick" {
                assert_eq!(b.mission_status().s("phase"), Some("settling_iron"));
                assert!(b.nav_task.is_none() && b.jobs.running().is_none());
                s.millis += 50;
                s.tick += 1;
                s.on_ground = case == "land";
                b.mission_tick(&s, &sim.world);
            }
            let result = b.mission_status();
            assert_eq!(result.s("phase"), Some("needs_assistance"), "{case} {result}");
            let next = result.get("next").unwrap();
            let targets = next.get("lookFor").unwrap().as_array().unwrap();
            assert_eq!(targets[0].as_str(), Some(if case == "land" { "iron_ore" } else { "oak_log" }));
            assert_eq!(next.b("returnForHandles") == Some(true), case == "short_pick");
        }
    }

    #[test]
    fn urgent_nether_mission_keeps_the_funded_private_recovery_job() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (i, (item, count)) in [("chicken", 3), ("furnace", 2), ("wooden_pickaxe", 1),
            ("stick", 1), ("white_wool", 1), ("diamond_pickaxe", 1)].into_iter().enumerate()
        {
            sim.give(i, item, count);
        }
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.integrated = true;
        s.food = 10;
        s.health = 1.78;
        let mut b = Brain::new("trial", "epoch".into());
        let args = Json::obj().with("goal", "dragon").with("pinnedGather", true)
            .with("freshWorld", true).with("creditsRun", true)
            .with("allowBreak", true).with("allowPlace", true);
        b.mission_start(&args, &s, &sim.world);
        b.mission_tick(&s, &sim.world);
        let m = b.mission.as_ref().unwrap();
        assert_eq!(m.phase, "smelting");
        let job = m.next.get("arguments").unwrap();
        assert_eq!(job.b("netherChicken"), Some(true));
        assert_eq!(job.i("count"), Some(2));
    }

    #[test]
    fn low_health_nether_survey_responds_to_pressure_not_the_static_hostile_flag() {
        for case in ["quiet", "closing", "contact", "hit", "hurt_group", "attacker",
                     "target", "other_mob", "remote", "noncredits"] {
            let (mut b, sim) = waiting_mission();
            let mut s = sim.snapshot();
            s.integrated = case != "remote";
            s.dimension = "minecraft:the_nether".into();
            s.health = 1.78;
            s.food = 10;
            s.entities[0].kind = "minecraft:zombified_piglin".into();
            s.entities[0].pos.x = 5.42;
            let mut second = s.entities[0].clone();
            second.id += 1;
            second.pos.x = 7.33;
            s.entities.push(second);
            match case {
                "closing" => s.entities[1].vel.x = -0.13,
                "contact" => s.entities[0].pos.x = 4.4,
                "hit" => s.damage_taken = 1.,
                "hurt_group" => s.entities[1].hurt_time = 4,
                "attacker" => s.attacker = Some(s.entities[1].id),
                "target" => s.entities[1].targeting_me = true,
                "other_mob" => s.entities[0].kind = "minecraft:piglin_brute".into(),
                _ => {}
            }
            let m = b.mission.as_mut().unwrap();
            m.dimension = s.dimension.clone();
            m.args.set("freshWorld", true);
            m.args.set("creditsRun", case != "noncredits");
            let plan = crate::progression::plan(&s, &sim.world, &b.events, &m.args);
            assert_eq!(plan.get("next").and_then(|n| n.s("kind")) == Some("escape"),
                case != "quiet", "planner {case}");
            assert_eq!(b.mission_escape(&s, &sim.world).is_some(), case != "quiet", "{case}");
        }
    }

    #[test]
    fn low_nether_health_opens_a_real_gap_before_the_next_blaze_volley() {
        for case in ["burning","critical","healthy","wall","overworld","solo_tool"] {
            let (mut b,mut sim)=waiting_mission();
            let mut s=sim.snapshot();
            s.integrated=true;
            if case!="overworld" {s.dimension="minecraft:the_nether".into();}
            s.health=if case=="burning" {11.03} else if case=="healthy" {20.} else {9.03};
            s.on_fire=case=="burning";
            s.entities[0].kind="minecraft:blaze".into();
            s.entities[0].pos.x=if case=="burning" {6.2} else {13.5};
            if case=="wall" {
                for y in 64..=66 {sim.world.set(BlockPos::new(2,y,0),"nether_bricks");}
            }
            let m=b.mission.as_mut().unwrap();
            m.dimension=s.dimension.clone();
            m.args.set("freshWorld",case!="solo_tool");
            let needed=matches!(case,"burning"|"critical");
            assert_eq!(b.mission_escape(&s,&sim.world).is_some(),needed,"{case}");
            if needed {
                let nav=&b.mission.as_ref().unwrap().escape;
                assert!(matches!(nav.goal,Some(Goal::RunAway{distance,..}) if distance>=18.));
                assert!(!nav.settings.allow_break && !nav.settings.allow_place && !nav.settings.allow_water
                        && !nav.settings.allow_parkour && nav.settings.max_fall==1);
                s.on_fire=false;
                s.health=13.;
                s.entities[0].pos.x=15.5;
                assert!(b.mission_escape(&s,&sim.world).is_some());
                s.entities[0].pos.x=19.5;
                assert!(b.mission_escape(&s,&sim.world).is_none());
            }
        }
    }

    #[test]
    fn immediate_fuse_escape_preserves_existing_travel_and_terrain() {
        let (mut b, mut sim) = waiting_mission();
        sim.entities[0].kind = "minecraft:creeper".into();
        sim.entities[0].fuse_lit = true;
        let destination = BlockPos::new(12, 64, 0);
        b.nav
            .start(Goal::Block(destination), NavSettings::default());
        b.nav_task = Some(NavTask::Goto);
        let c = b.mission_escape(&sim.snapshot(), &sim.world).unwrap();
        assert!(!c.attack_hold && !c.attack_click);
        let route = &b.mission.as_ref().unwrap().escape;
        assert!(
            !route.settings.allow_water
                && !route.settings.allow_place
                && !route.settings.allow_break
                && !route.settings.allow_parkour
        );
        assert!(matches!(b.nav.goal,Some(Goal::Block(p)) if p==destination));
        sim.entities.clear();
        sim.tick = 1;
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_none());
        assert!(!b.mission.as_ref().unwrap().escape.active());
        assert!(matches!(b.nav_task, Some(NavTask::Goto)));
    }

    #[test]
    fn trapped_wait_retries_only_after_cooldown_and_never_crosses_fluids() {
        let (mut b, mut sim) = waiting_mission();
        for x in -1..=1 {
            for z in -1..=1 {
                if x == 0 && z == 0 {
                    continue;
                }
                sim.world.set(
                    BlockPos::new(x, 64, z),
                    if x < 0 { "water" } else { "lava" },
                );
            }
        }
        sim.tick = 20;
        for _ in 0..12 {
            let c = b
                .mission_escape(&sim.snapshot(), &sim.world)
                .unwrap_or_else(Controls::idle);
            assert!(!c.moving() && !c.attack_hold && !c.attack_click && !c.use_hold);
            sim.tick += 1;
        }
        assert!(matches!(
            b.mission.as_ref().unwrap().escape.state,
            NavState::Failed(_)
        ));
        sim.world.set(BlockPos::new(-1, 64, 0), "air");
        sim.tick = 45;
        assert!(b.mission_escape(&sim.snapshot(), &sim.world).is_some());
        assert!(b.mission.as_ref().unwrap().escape.active());
    }

    #[test]
    fn carried_gravel_preempts_a_fresh_pin_only_in_a_ready_campaign() {
        for (campaign, place, stock, steady, recycle) in [
            (true, true, 20, true, true),
            (true, true, 1, true, true),
            (false, true, 20, true, false),
            (true, false, 20, true, false),
            (true, true, 0, true, false),
            (true, true, 20, false, false),
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            if stock > 0 {
                sim.give(1, "gravel", stock);
            }
            sim.world.set(BlockPos::new(2, 64, 0), "gravel");
            let mut s = sim.snapshot();
            if !steady {
                s.vel.x = 0.3;
            }
            let mut b = Brain::new("test", "epoch".into());
            let args = Json::obj()
                .with("goal", "resource")
                .with("item", "flint")
                .with("pinnedGather", true)
                .with("allowPlace", place)
                .with("allowBreak", true);
            if campaign {
                let r = b.call("agent.campaign_start", &args, &s, &sim.world);
                assert_eq!(r.b("active"), Some(true), "{r}");
                b.campaign_tick(&s, &sim.world);
            } else {
                b.mission_start(&args, &s, &sim.world);
            }
            b.mission_tick(&s, &sim.world);
            assert_eq!(matches!(b.nav_task, Some(NavTask::Mine { .. })), !recycle,
                "campaign={campaign} place={place} stock={stock} steady={steady} status={}", b.mission_status());
            if recycle {
                assert_eq!(b.mission_status().s("phase"), Some("needs_assistance"));
                assert_eq!(b.mission_status().i("steps"), Some(0));
                s.tick += 10;
                s.millis += 500;
                b.campaign_tick(&s, &sim.world);
                assert_eq!(b.campaign_status(&s).s("phase"), Some("recycling_gravel"));
                assert_eq!(s.count("flint"), 0);
            }
        }
    }

    #[test]
    fn approach_wears_out_pick_without_sacrificing_or_deferring_the_ore() {
        for spare in ["wooden_pickaxe", "stone_pickaxe"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, "stone_pickaxe", 1);
            sim.give(1, spare, 1);
            let p = BlockPos::new(2, 64, 0);
            sim.world.set(p, "iron_ore");
            let args = Json::obj()
                .with("goal", "resource")
                .with("item", "raw_iron")
                .with("pinnedGather", true)
                .with("allowBreak", true);
            let mut b = Brain::new("test", "epoch".into());
            b.mission_start(&args, &sim.snapshot(), &sim.world);
            b.mission_tick(&sim.snapshot(), &sim.world);
            assert!(matches!(&b.nav_task,Some(NavTask::Mine { target: Some(t), .. }) if *t==p));
            let pick = sim.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - 1;
            sim.tick += 1;
            b.mission_tick(&sim.snapshot(), &sim.world);
            assert!(matches!(&b.nav_task,Some(NavTask::Mine { target: Some(t), .. }) if *t==p));
            sim.inventory[0] = None;
            sim.tick += 1; // The normal mission poll isn't due yet.
            let s = sim.snapshot();
            b.mission_tick(&s, &sim.world);
            let replanned = b
                .events
                .events
                .iter()
                .any(|e| e.kind == "mission_harvest_tool_lost");
            assert_eq!(replanned, spare == "wooden_pickaxe");
            assert_eq!(
                matches!(&b.nav_task,Some(NavTask::Mine {target:Some(t),..}) if *t==p),
                spare == "stone_pickaxe"
            );
            assert!(
                b.events
                    .events
                    .iter()
                    .all(|e| e.kind != "mission_step_verified")
            );
            assert!(
                b.mining
                    .survey(&s, &sim.world)
                    .block(p)
                    .unwrap()
                    .breakable()
            );
            assert_eq!(sim.world.state(p), "iron_ore");
        }
    }

    #[test]
    fn live_harvest_check_observes_the_selected_tier_and_ignores_non_targets() {
        for (id, pick, lost) in [
            ("deepslate_iron_ore", "copper_pickaxe", false),
            ("iron_ore", "wooden_pickaxe", true),
            ("deepslate_diamond_ore", "stone_pickaxe", true),
            ("diamond_ore", "iron_pickaxe", false),
            ("obsidian", "iron_pickaxe", true),
            ("obsidian", "diamond_pickaxe", false),
            ("acacia_log", "wooden_pickaxe", false),
            ("air", "wooden_pickaxe", false),
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, pick, 1);
            assert_eq!(
                lost_harvest_tool(&sim.snapshot(), &crate::blocks::classify(id)),
                lost,
                "{id} {pick}"
            );
        }
    }

    #[test]
    fn repeated_unbroken_logs_request_a_new_approach_without_claiming_progress() {
        for case in ["same", "moved", "ordinary", "no_exploration"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            for y in 64..=68 {
                sim.world.set(BlockPos::new(3, y, 0), "oak_log[axis=y]");
            }
            let mut s = sim.snapshot();
            s.integrated = true;
            s.block_reach = 4.5;
            let args = Json::obj().with("goal", "dragon").with("freshWorld", true)
                .with("pinnedGather", true).with("allowBreak", true)
                .with("creditsRun", case != "ordinary").with("explore", case != "no_exploration");
            let mut b = Brain::new("test", "epoch".into());
            b.mission_start(&args, &s, &sim.world);
            b.mission_tick(&s, &sim.world);
            let mut pins = Vec::new();
            for attempt in 0..2 {
                let m = b.mission.as_mut().unwrap();
                let p = m.observed.unwrap();
                assert!(!pins.contains(&p));
                pins.push(p);
                m.safe_ticks = 8;
                b.nav_task = None;
                b.nav.stop();
                s.tick += 60;
                s.millis += 3000;
                if case == "moved" && attempt == 1 {
                    s.pos.x += 1.;
                }
                b.mission_tick(&s, &sim.world);
            }
            assert_eq!(b.mission_status().s("phase") == Some("verification_failed"), case == "same", "{case}");
            assert!(!b.events.events.iter().any(|e| e.kind == "mission_step_verified"));
            if case == "same" {
                assert!(b.nav_task.is_none());
                assert_eq!(b.mission_status().get("next").unwrap().get("observedAt"),
                    Some(&Json::from(pins[1].arr())));
            }
        }
    }

    fn pinned_iron(extra: bool) -> (Brain, Sim, Json, BlockPos) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_pickaxe", 1);
        let first = BlockPos::new(2, 64, 0);
        sim.world.set(first, "iron_ore");
        if extra {
            sim.world.set(BlockPos::new(0, 64, 3), "iron_ore");
        }
        let args = Json::obj()
            .with("goal", "resource")
            .with("item", "raw_iron")
            .with("pinnedGather", true)
            .with("allowBreak", true);
        let mut brain = Brain::new("test", "epoch".into());
        brain.mission_start(&args, &sim.snapshot(), &sim.world);
        brain.mission_tick(&sim.snapshot(), &sim.world);
        assert_eq!(brain.mission.as_ref().unwrap().observed, Some(first));
        assert!(!brain.nav.settings.allow_water);
        // Simulate a finished navigation task and exhausted ordinary
        // verification grace, without injecting success or inventory.
        brain.nav_task = None;
        brain.nav.stop();
        brain.mission.as_mut().unwrap().safe_ticks = 8;
        sim.tick = 60;
        (brain, sim, args, first)
    }

    #[test]
    fn failed_pin_replans_another_verified_candidate_across_missions_then_expires() {
        let (mut brain, mut sim, args, first) = pinned_iron(true);
        let other = BlockPos::new(0, 64, 3);
        brain.mission_tick(&sim.snapshot(), &sim.world);
        assert_eq!(brain.mission.as_ref().unwrap().observed, Some(other));
        assert!(
            brain
                .events
                .events
                .iter()
                .all(|e| e.kind != "mission_step_verified")
        );
        assert_eq!(brain.mission.as_ref().unwrap().steps, 2);
        for (tick, expected) in [(80, other), (400, first)] {
            sim.tick = tick;
            let s = sim.snapshot();
            brain.end_mission("cancelled", &s);
            brain.mission_start(&args, &s, &sim.world);
            brain.mission_tick(&s, &sim.world);
            assert_eq!(brain.mission.as_ref().unwrap().observed, Some(expected));
        }
    }

    #[test]
    fn no_alternative_reports_failure_and_cooldown_preserves_terrain() {
        let (mut brain, sim, _, p) = pinned_iron(false);
        let s = sim.snapshot();
        brain.mission_tick(&s, &sim.world);
        assert_eq!(
            brain.mission_status().s("phase"),
            Some("verification_failed")
        );
        let muted = brain.mining.survey(&s, &sim.world).block(p).unwrap();
        assert!(muted.standable() && !muted.breakable());
        assert!(sim.world.block(p).unwrap().breakable());
        let mut changed = sim.world.clone();
        changed.set(p, "coal_ore");
        assert!(
            brain
                .mining
                .survey(&s, &changed)
                .block(p)
                .unwrap()
                .breakable()
        );
    }

    #[test]
    fn pinned_flint_roll_replans_on_exact_gravel_receipt_without_claiming_flint() {
        for mode in ["gravel", "missing", "ambiguous", "loose", "intact", "flint"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, "gravel", 3);
            let first = BlockPos::new(2, 64, 0);
            let second = BlockPos::new(0, 64, 3);
            sim.world.set(first, "gravel");
            sim.world.set(second, "gravel");
            let args = Json::obj().with("goal", "resource").with("item", "flint")
                .with("pinnedGather", true).with("allowBreak", true);
            let mut brain = Brain::new("test", "epoch".into());
            brain.mission_start(&args, &sim.snapshot(), &sim.world);
            brain.mission_tick(&sim.snapshot(), &sim.world);
            let m = brain.mission.as_ref().unwrap();
            assert_eq!(m.observed, Some(first));
            assert_eq!(m.next.i("gravelBefore"), Some(3));
            brain.nav_task = None;
            brain.nav.stop();
            sim.tick = 60;
            if mode != "intact" { sim.world.set(first, "air"); }
            match mode {
                "missing" => {}
                "flint" => sim.give(1, "flint", 1),
                "ambiguous" => sim.give(1, "gravel", 2),
                _ => sim.give(1, "gravel", 1),
            }
            if mode == "loose" {
                sim.entities.push(crate::snapshot::EntityInfo {
                    kind: "minecraft:item".into(), alive: true, pos: first.center(),
                    ..Default::default()
                });
            }
            brain.mission_tick(&sim.snapshot(), &sim.world);
            let verified = brain.events.events.iter().any(|e| e.kind == "mission_step_verified");
            assert_eq!(verified, mode == "flint", "{mode}");
            if mode == "flint" {
                assert_eq!(brain.mission_status().s("phase"), Some("completed"));
            } else {
                let m = brain.mission.as_ref().unwrap();
                if mode == "gravel" {
                    assert_eq!(m.observed, Some(second));
                    assert_eq!(m.next.i("gravelBefore"), Some(4));
                } else {
                    assert_eq!(m.observed, Some(first), "{mode}");
                    assert_eq!(m.safe_ticks, 1, "{mode}");
                }
            }
        }
    }

    #[test]
    fn pinned_pickup_ignores_only_verified_prebreak_piles_after_spawn_grace() {
        for case in ["verified", "missing", "new_drop", "unknown_id", "wrong_item", "wrong_pin"] {
            let (mut b, mut sim, _, pin) = pinned_iron(false);
            let old = crate::snapshot::EntityInfo {
                kind: "minecraft:item".into(),
                id: if case == "unknown_id" { 0 } else { 77 },
                alive: true,
                pos: sim.pos,
                ..Default::default()
            };
            sim.entities.push(old.clone());
            b.nav_task = Some(NavTask::Mine {
                blocks: vec!["minecraft:iron_ore".into()], quantity: 1, mined: 0,
                target: Some(pin), mined_at: Vec::new(), collecting: None,
            });
            b.navigate(&sim.snapshot(), &sim.world);
            sim.world.set(pin, "air");
            sim.tick += 1;
            b.navigate(&sim.snapshot(), &sim.world);
            if case == "wrong_pin" { b.mission.as_mut().unwrap().observed = Some(pin.up()); }
            if case == "new_drop" {
                sim.entities.push(crate::snapshot::EntityInfo { id: 78, pos: pin.bottom_center(), ..old });
            }
            if case != "missing" {
                sim.give(1, if case == "wrong_item" { "cobblestone" } else { "raw_iron" }, 1);
            }
            sim.tick += 1;
            b.navigate(&sim.snapshot(), &sim.world);
            assert!(b.nav_task.is_some(), "keep spawn grace for {case}");
            sim.tick += 13;
            b.navigate(&sim.snapshot(), &sim.world);
            assert_eq!(b.nav_task.is_none(), case == "verified", "{case}");
            if case == "verified" {
                b.mission_tick(&sim.snapshot(), &sim.world);
                assert_eq!(b.mission_status().s("phase"), Some("completed"));
                assert_eq!(b.events.events.iter().filter(|e| e.kind=="mission_step_verified").count(), 1);
            }
        }
    }

    #[test]
    fn delayed_pickup_verifies_before_another_pin_or_exploration() {
        let (mut brain, mut sim, _, p) = pinned_iron(true);
        sim.world.set(p, "air");
        sim.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:item".into(),
            alive: true,
            pos: p.bottom_center(),
            ..Default::default()
        });
        brain.mission_tick(&sim.snapshot(), &sim.world);
        assert_eq!(brain.mission_status().s("phase"), Some("checking_pickup"));
        assert!(matches!(brain.nav_task, Some(NavTask::Goto)));
        assert!(
            !brain.nav.settings.allow_break
                && !brain.nav.settings.allow_place
                && !brain.nav.settings.allow_water
        );
        sim.tick += 5;
        sim.give(1, "raw_iron", 1);
        brain.mission_tick(&sim.snapshot(), &sim.world);
        assert_eq!(brain.mission_status().s("phase"), Some("completed"));
        assert!(brain.nav_task.is_none());
        assert_eq!(
            brain
                .events
                .events
                .iter()
                .filter(|e| e.kind == "mission_step_verified")
                .count(),
            1
        );
    }

    #[test]
    fn missing_drop_replans_without_suppressing_the_next_ore() {
        let (mut brain, mut sim, _, p) = pinned_iron(true);
        sim.world.set(p, "air");
        for _ in 0..6 {
            brain.mission_tick(&sim.snapshot(), &sim.world);
            sim.tick += 5;
        }
        assert_eq!(brain.mission.as_ref().unwrap().observed, Some(BlockPos::new(0, 64, 3)));
        assert!(brain.events.events.iter().all(|e| e.kind != "mission_step_verified"));
        assert_eq!(sim.snapshot().count("raw_iron"), 0);
    }

    #[test]
    fn missing_drop_has_bounded_grace_and_never_counts_as_inventory() {
        let (mut brain, mut sim, _, p) = pinned_iron(false);
        sim.world.set(p, "air");
        for _ in 0..10 {
            brain.mission_tick(&sim.snapshot(), &sim.world);
            sim.tick += 5;
        }
        assert_eq!(
            brain.mission_status().s("phase"),
            Some("verification_failed")
        );
        assert!(
            brain
                .events
                .events
                .iter()
                .all(|e| e.kind != "mission_step_verified")
        );
    }

    #[test]
    fn pinned_mission_equips_shield_without_replacing_totem() {
        for totem in [false, true] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(14, "shield", 1);
            if totem {
                sim.give(crate::snapshot::OFFHAND, "totem_of_undying", 1);
            }
            let s = sim.snapshot();
            let mut brain = Brain::new("test", "epoch".into());
            let args = Json::obj()
                .with("goal", "dragon")
                .with("pinnedGather", true);
            brain.mission_start(&args, &s, &sim.world);
            brain.mission_tick(&s, &sim.world);
            assert_eq!(
                brain.pending_inventory.iter().any(|op| matches!(
                    op,
                    InvOp::Swap {
                        index: 14,
                        hotbar: 40
                    }
                )),
                !totem
            );
        }
    }

    #[test]
    fn failed_mission_keeps_job_id_for_inspection() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let s = sim.snapshot();
        let mut brain = Brain::new("test", "epoch".into());
        brain.mission_start(&Json::obj().with("goal", "dragon"), &s, &sim.world);
        brain.mission.as_mut().unwrap().job = Some("missing-job".into());
        brain.mission_tick(&s, &sim.world);
        assert_eq!(brain.mission_status().s("phase"), Some("job_failed"));
        assert_eq!(brain.mission_status().s("job"), Some("missing-job"));
    }

    fn pocket() -> Sim {
        let mut world = GridWorld::flat();
        world.ground = 70;
        let feet = BlockPos::new(0, 64, 0);
        world.set(feet, "air");
        world.set(feet.up(), "air");
        let mut sim = Sim::new(world, feet.bottom_center());
        sim.give(2, "furnace", 1);
        sim.give(0, "stone_pickaxe", 1);
        sim
    }

    fn iron_pocket() -> (Snapshot, GridWorld, Json, BlockPos) {
        let mut sim = pocket();
        for (i, item, n) in [(1, "stone_axe", 1), (3, "cooked_beef", 1), (4, "raw_iron", 8),
            (5, "birch_planks", 8), (6, "cobblestone", 24), (7, "crafting_table", 1),
            (8, "stick", 2), (crate::snapshot::OFFHAND, "shield", 1)]
        {
            sim.give(i, item, n);
        }
        let mut s = sim.snapshot();
        s.recipes = vec![crate::snapshot::RecipeInfo {
            id: "minecraft:furnace".into(), result: "minecraft:furnace".into(), result_count: 1,
            width: 3, height: 3, ingredients: vec![vec!["minecraft:cobblestone".into()]; 8],
        }].into();
        let first = s.feet().offset(1, 0, 0);
        let site = s.feet().offset(-1, 0, 0);
        for p in [first, first.up()] { sim.world.set(p, "air"); }
        for p in [site, site.up()] { sim.world.set(p, "andesite"); }
        let args = Json::obj().with("goal", "dragon").with("pinnedGather", true)
            .with("allowBreak", true).with("allowPlace", true).with("surveyLakes", true)
            .with("fastStart", true).with("freshWorld", true);
        (s, sim.world, args, site)
    }

    fn retrieved_second_furnace() -> (Brain, Snapshot, GridWorld, BlockPos) {
        let (mut s, mut w, args, p) = iron_pocket();
        let center = s.feet();
        for q in [p, p.up()] { w.set(q, "air"); }
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(&args, &s, &w);
        b.mission_tick(&s, &w);
        let m = b.mission.as_ref().unwrap();
        assert_eq!(m.split_origin, Some(center), "{}", m.status());
        let id = m.job.clone().unwrap();
        // Simulate the completed table cleanup that moved us onto its drop.
        b.workshop = Default::default();
        b.finish_work(&id, true, Json::obj());
        s.inventory[2].as_mut().unwrap().count = 2;
        s.inventory[6].as_mut().unwrap().count -= 8;
        s.pos = center.offset(1,0,0).bottom_center();
        s.millis += 300;
        (b, s, w, center)
    }

    #[test]
    fn split_return_rechecks_the_center_after_collecting_the_table() {
        let (mut b, mut s, w, center) = retrieved_second_furnace();
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
        let input = b.mission_tick(&s, &w).unwrap();
        assert!(input.forward > 0. && !input.jump && !input.sprint && !input.attack_hold && !input.use_click);
        assert!(b.jobs.running().is_none() && b.nav_task.is_none());
        s.pos = center.bottom_center();
        s.millis += 500;
        b.mission_tick(&s, &w);
        let status = b.mission_status();
        assert_eq!(status.s("phase"), Some("smelting"), "{status}");
        assert_eq!(status.get("next").unwrap().b("splitFurnace"), Some(true), "{status}");
        assert_eq!(status.i("steps"), Some(2));
    }

    #[test]
    fn split_return_rechecks_both_table_pickups_across_a_worn_pick_replacement() {
        use crate::snapshot::{Item, RecipeInfo};
        for obstructed in [false, true] {
            let (mut b, mut s, mut w, center) = retrieved_second_furnace();
            s.inventory[0].as_mut().unwrap().damage = 128;
            s.inventory[9] = Some(Item::new("wooden_pickaxe", 1));
            s.recipes = vec![RecipeInfo {
                id: "minecraft:stone_pickaxe".into(), result: "minecraft:stone_pickaxe".into(),
                result_count: 1, width: 3, height: 3,
                ingredients: ["cobblestone", "cobblestone", "cobblestone", "stick", "stick"]
                    .map(|id| vec![format!("minecraft:{id}")]).into(),
            }].into();
            b.mission_tick(&s, &w);
            assert_eq!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
            s.pos = center.bottom_center();
            s.millis += 500;
            b.mission_tick(&s, &w);
            let m = b.mission.as_ref().unwrap();
            assert!(split_pick(&m.next), "{}", m.status());
            assert_eq!(m.split_origin, Some(center));
            let id = m.job.clone().unwrap();
            b.workshop = Default::default();
            b.finish_work(&id, true, Json::obj());
            s.inventory[8] = None;
            s.inventory[6].as_mut().unwrap().count -= 3;
            s.inventory[10] = Some(Item::new("stone_pickaxe", 1));
            s.pos = center.offset(-1, 0, 0).bottom_center();
            s.millis += 500;
            if obstructed { w.set(center.offset(1, 0, 0), "water"); }
            b.mission_tick(&s, &w);
            if obstructed {
                assert_ne!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
                continue;
            }
            assert_eq!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
            s.pos = center.bottom_center();
            s.millis += 500;
            b.mission_tick(&s, &w);
            let status = b.mission_status();
            assert_eq!(status.get("next").unwrap().b("splitFurnace"), Some(true), "{status}");
            assert_eq!(status.i("steps"), Some(3));
        }
    }

    #[test]
    fn split_return_never_moves_without_verified_supply_or_through_changed_terrain() {
        let (mut b, mut s, w, center) = retrieved_second_furnace();
        for (p, id) in [(center, "water"), (center.down(),"air"), (s.feet().up(),"gravel"),
                        (center.offset(-1,0,0),"stone")] {
            let mut changed = w.clone();
            changed.set(p,id);
            assert!(crate::workshop::split_return_step(&s,&changed,center).is_none(), "{p:?} {id}");
        }
        let mut hurt = s.clone();
        hurt.hurt_time = 10;
        assert!(crate::workshop::split_return_step(&hurt,&w,center).is_none());
        s.inventory[2].as_mut().unwrap().count = 1;
        b.mission_tick(&s, &w);
        assert_ne!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
        assert!(b.jobs.running().is_none());
    }

    #[test]
    fn split_return_times_out_to_an_ordinary_smelt_without_looping() {
        let (mut b, mut s, w, _) = retrieved_second_furnace();
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("returning_to_furnaces"));
        s.millis += 1600;
        b.mission_tick(&s, &w);
        let status = b.mission_status();
        assert_eq!(status.s("phase"), Some("smelting"), "{status}");
        assert_ne!(status.get("next").unwrap().b("splitFurnace"), Some(true));
        assert!(b.mission.as_ref().unwrap().split_origin.is_none());
    }

    #[test]
    fn optional_iron_niche_replans_on_actual_clearance() {
        for stocked in [false, true] {
            let (mut s, mut w, args, p) = iron_pocket();
            if stocked {
                s.inventory[2].as_mut().unwrap().count = 2;
                w.set(p.up(), "air");
            }
            let mut b = Brain::new("test", "epoch".into());
            b.mission_start(&args, &s, &w);
            b.mission_tick(&s, &w);
            let status = b.mission_status();
            assert_eq!(status.s("phase"), Some("clearing_worksite"), "{status}");
            assert_eq!(b.mission.as_ref().unwrap().alcove, Some((s.feet(), p)));
            assert!(b.jobs.running().is_none());
            w.set(p.up(), "air");
            assert!(b.mission_tick(&s, &w).is_some());
            assert!(b.jobs.running().is_none());
            w.set(p, "air");
            b.mission_tick(&s, &w);
            let status = b.mission_status();
            let flag = if stocked { "splitFurnace" } else { "secondFurnace" };
            assert_eq!(status.get("next").unwrap().b(flag), Some(true), "{status}");
        }
    }

    #[test]
    fn shorter_iron_loads_only_open_a_pair_when_already_stocked() {
        for count in 5..=7 {
            for stocked in [false, true] {
                let (mut s, mut w, args, p) = iron_pocket();
                s.integrated = true;
                s.inventory[2].as_mut().unwrap().count = if stocked { 2 } else { 1 };
                s.inventory[4].as_mut().unwrap().count = count;
                s.inventory[9] = Some(crate::snapshot::Item::new("iron_ingot", 8 - count));
                let mut b = Brain::new("test", "epoch".into());
                b.mission_start(&args.with("creditsRun", true), &s, &w);
                b.mission_tick(&s, &w);
                let status = b.mission_status();
                if !stocked {
                    assert_eq!(status.s("phase"), Some("smelting"), "{status}");
                    continue;
                }
                assert_eq!(status.s("phase"), Some("clearing_worksite"), "{status}");
                w.set(p.up(), "air");
                w.set(p, "air");
                b.mission_tick(&s, &w);
                let status = b.mission_status();
                let next = status.get("next").unwrap();
                assert_eq!(next.b("splitFurnace"), Some(true), "{status}");
                assert_eq!(next.get("arguments").unwrap().i("count"), Some(count as i64));
            }
        }
    }

    #[test]
    fn optional_iron_niche_rejects_failed_previews_and_changed_conditions() {
        let (s, w, args, p) = iron_pocket();
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(&args, &s, &w);
        let m = b.mission.as_mut().unwrap();
        m.next = crate::progression::plan(&s, &w, &b.events, &args).get("next").unwrap().clone();
        assert_eq!(split_worksite(&s, &w, m, &b.events), Some(p));
        for flag in ["allowBreak", "allowPlace", "fastStart", "freshWorld", "splitFurnace"] {
            m.args = args.clone().with(flag, false);
            assert_eq!(split_worksite(&s, &w, m, &b.events), None, "{flag}");
        }
        m.args = args;
        for (pos, id) in [(p, "dirt"), (p, "iron_ore"), (p.up().up(), "gravel"),
                          (p.offset(-1, 0, 0), "water")] {
            let mut changed = w.clone();
            changed.set(pos, id);
            assert_eq!(split_worksite(&s, &changed, m, &b.events), None, "{id}");
        }
        let mut low = s.clone();
        low.inventory[6].as_mut().unwrap().count = 23;
        assert_eq!(split_worksite(&low, &w, m, &b.events), None);
        b.events.push("furnace_failed", 0, Json::obj().with("splitFurnace", true));
        assert_eq!(split_worksite(&s, &w, m, &b.events), None);
    }

    #[test]
    fn interrupted_iron_niche_falls_back_without_more_cuts() {
        let (mut s, w, args, _) = iron_pocket();
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(&args, &s, &w);
        b.mission_tick(&s, &w);
        assert!(b.mission.as_ref().unwrap().alcove.is_some());
        s.food = 17;
        assert!(!b.mission_tick(&s, &w).unwrap().attack_hold);
        s.food = 20;
        b.mission_tick(&s, &w);
        assert!(b.mission.as_ref().unwrap().alcove.is_none());
        assert_eq!(b.mission_status().s("phase"), Some("smelting"));
    }

    #[test]
    fn clears_only_the_two_station_cells() {
        let mut sim = pocket();
        let s = sim.snapshot();
        let site = worksite(&s, &sim.world, "furnace.smelt", &Json::obj()).unwrap();
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(&Json::obj().with("goal", "dragon"), &s, &sim.world);
        b.mission.as_mut().unwrap().alcove = Some((s.feet(), site));
        for _ in 0..130 {
            let Some(c) = b.mission_tick(&sim.snapshot(), &sim.world) else {
                break;
            };
            sim.apply(&c);
        }
        assert_eq!(sim.broken, 2);
        assert!(crate::workshop::station_site(&sim.snapshot(), &sim.world, &[]).is_some());
        assert_eq!(sim.snapshot().feet(), s.feet());
        assert!(sim.world.block(s.feet().down()).unwrap().standable());
    }

    #[test]
    fn prefers_fast_cut_and_rechecks_an_open_ceiling() {
        let mut sim = pocket();
        let s = sim.snapshot();
        let site = s.feet().offset(1, 0, 0);
        sim.world.set(site.up(), "air");
        assert_eq!(worksite(&s, &sim.world, "furnace.smelt", &Json::obj()), Some(site));
        sim.world.set(site.up().up(), "gravel");
        assert!(!safe_cut(&s, &sim.world, site));
        sim.world.set(site.up().up(), "stone");
        sim.world.set(site, "air");
        sim.pos.x = 0.95;
        let edge = sim.snapshot();
        assert!(crate::workshop::station_site(&edge, &sim.world, &[]).is_none());
        assert_eq!(worksite(&edge, &sim.world, "furnace.smelt", &Json::obj()), None);
    }

    #[test]
    fn rejects_flooding_ore_and_falling_roof() {
        let mut sim = pocket();
        let s = sim.snapshot();
        let site = s.feet().offset(1, 0, 0);
        assert!(safe_cut(&s, &sim.world, site));
        for (p, id) in [
            (site.up().up(), "gravel"),
            (site, "diamond_ore"),
            (site.offset(1, 0, 0), "lava"),
            (site.down(), "air"),
        ] {
            sim.world.set(p, id);
            assert!(!safe_cut(&s, &sim.world, site), "{id}");
            sim.world.set(p, "stone");
        }
    }
}
