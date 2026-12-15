use super::*;
use crate::{expedition::Expedition, snapshot::Crosshair, utility};
#[rustfmt::skip]
pub(super) const TOOLS:&[(&str,&str,&[&str],&[&str])]=&[
("baritone.pause","Pause travel and extraction. Hazard recovery and defence remain enabled.",&[],&[]),
("baritone.resume","Resume navigation and extraction.",&[],&[]),
("baritone.settings","Read travel defaults. Named overrides on goto apply to that route only.",&["filter:string"],&[]),
("baritone.set_setting","Change a route default for subsequent goto calls.",&["name:string","value:string"],&["name","value"]),
("baritone.reset_setting","Reset a route default by name.",&["name:string"],&["name"]),
("baritone.command","Run goto X Y Z, goto X Z, mine ID [count], explore, pause, resume or cancel.",&["command:string"],&["command"]),
("events.poll","Read retained events after the cursor, without blocking the game thread.",&["afterId:integer","limit:integer"],&[]),
("player.set_input","Issue a short manual input while idle. Use combat tools for attacks.",&["forward:boolean","back:boolean","left:boolean","right:boolean","jump:boolean","sneak:boolean","sprint:boolean","use:boolean","ticks:integer"],&[]),
("player.stop_input","Release manual inputs.",&[],&[]),
("player.use_item","Use the main hand once.",&["hand:string"],&[]),
("player.use_item_for","Hold use on an already selected main-hand item for a bounded time.",&["item:string","ticks:integer","hand:string"],&["ticks"]),
("player.interact_crosshair","Interact with the targeted block or entity using the main hand.",&["action:string","hand:string"],&[]),
("player.attack_entity","Create an exact-target order after normal trust and consent checks.",&["entityId:integer"],&["entityId"]),
("player.cancel_eat","Cancel the current eating operation.",&[],&[]),
("crafting.open_table","Open a nearby table or place one.",&["radius:integer","placeIfNeeded:boolean"],&[]),
("station.cancel","Cancel a running station job.",&[],&[]),
("station.get_status","Station job and placed station ownership.",&[],&[]),
("food.gather","Acquire and prepare food, then verify hunger and reserves.",&[],&[]),
("food.get_status","Food stocks and next verified provision step.",&[],&[]),
("food.cancel","Stop a food gathering mission.",&[],&[]),
("travel.aerial_start","Start elytra travel to explicit coordinates.",&["x:number","y:number","z:number","reserve:integer"],&["x","z"]),
("travel.aerial_stop","Stop elytra flight control.",&[],&[]),
("travel.aerial_status","Report travel phase, landing target and reserve.",&[],&[]),
("combat.get_entity_status","Read current combat and target status.",&[],&[]),
("combat.stop_entity","End current entity order including repeated attempts.",&[],&[]),
];
#[derive(Default)]
pub(super) struct Extra {
    pub paused: bool,
    pub settings: NavSettings,
    pub builder: Option<crate::builder::Builder>,
    pub expedition: Option<Expedition>,
    pub input: Option<(Controls, u64, Option<String>)>,
    pub prepare: Option<(String, Json, u64)>,
}
impl Extra {
    pub fn busy(&self) -> bool {
        self.builder.as_ref().is_some_and(|e| !e.finished())
            || self.expedition.as_ref().is_some_and(|e| !e.finished())
            || self.input.is_some()
            || self.prepare.is_some()
    }
    pub fn cancel(&mut self) {
        self.builder = None;
        self.expedition = None;
        self.input = None;
        self.prepare = None;
        self.paused = false;
    }
}
fn settings(n: &NavSettings) -> Json {
    Json::obj()
        .with("allowBreak", n.allow_break)
        .with("allowPlace", n.allow_place)
        .with("allowSprint", n.allow_sprint)
        .with("allowParkour", n.allow_parkour)
        .with("allowWater", n.allow_water)
        .with("avoidHostiles", n.avoid_hostiles)
        .with("maxFall", n.max_fall)
        .with("scaffoldReserve", n.scaffold_reserve)
}
impl Brain {
    pub(super) fn extra_tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if let Some((c, until, item)) = &self.extra.input {
            if s.tick < *until
                && item
                    .as_ref()
                    .is_none_or(|id| s.held().is_some_and(|it| &it.id == id))
            {
                return Some(c.clone());
            }
            self.extra.input = None;
        }
        if let Some((tool, args, until)) = self.extra.prepare.take() {
            if s.tick > until {
                self.event("action_failed", err("timeout", tool));
                return Some(Controls::idle());
            }
            let (reply, c) = utility::command(&tool, &args, s, w)?;
            if reply.b("retry") == Some(true) {
                self.extra.prepare = Some((tool, args, until));
            } else {
                self.event(
                    if reply.get("error").is_some() {
                        "action_failed"
                    } else {
                        "action_submitted"
                    },
                    reply,
                );
            }
            return Some(c);
        }
        if let Some(e) = &mut self.extra.builder {
            if !e.finished() {
                let c = e.tick(s, w);
                if e.finished() {
                    let r = e.status();
                    self.event("builder_ended", r);
                }
                return Some(c);
            }
        }
        if let Some(e) = &mut self.extra.expedition {
            if !e.finished() {
                let c = e.tick(s, w);
                if e.finished() {
                    let r = e.status();
                    self.event("expedition_ended", r);
                }
                return Some(c);
            }
        }
        None
    }
    fn route_command(&mut self, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Json {
        let words: Vec<_> = a
            .s("command")
            .unwrap_or("")
            .trim()
            .trim_start_matches('#')
            .split_whitespace()
            .collect();
        match words.as_slice() {
            ["goto", ..] if words.len() == 3 || words.len() == 4 => {
                let Ok(v) = words[1..]
                    .iter()
                    .map(|v| v.parse::<i32>())
                    .collect::<Result<Vec<_>, _>>()
                else {
                    return err("invalid_arguments", "integer coordinates required");
                };
                if v.iter().any(|a| a.unsigned_abs() > 30_000_000) {
                    return err("invalid_arguments", "outside world");
                }
                let mut r = Json::obj().with("x", v[0]).with("z", v[v.len() - 1]);
                if v.len() == 3 {
                    r.set("y", v[1]);
                }
                self.call_inner("baritone.goto", &r, s, w)
            }
            ["mine", id] | ["mine", id, _] => {
                let Ok(n) = words.get(2).unwrap_or(&"1").parse::<u32>() else {
                    return err("invalid_arguments", "quantity required");
                };
                self.call_inner(
                    "baritone.mine",
                    &Json::obj().with("blocks", vec![*id]).with("quantity", n),
                    s,
                    w,
                )
            }
            [name @ ("pause" | "resume" | "cancel" | "explore")] => {
                self.call_inner(&format!("baritone.{name}"), &Json::obj(), s, w)
            }
            _ => err(
                "unsupported_command",
                "Use goto, mine, explore, pause, resume or cancel",
            ),
        }
    }
    pub(super) fn extra_tool(
        &mut self,
        t: &str,
        a: &Json,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<Json> {
        let idle = !self.extra.busy()
            && self.mission.is_none()
            && self.jobs.running().is_none()
            && self.nav_task.is_none()
            && !self.combat.engaged()
            && self.eating.is_none()
            && !self.flight.as_ref().is_some_and(|f| !f.finished())
            && self.pending_inventory.is_empty()
            && self.reflexes.active.is_none()
            && !s.dead;
        let busy = || err("busy", "Wait for the active action or stop it first");
        Some(match t {
            "events.poll" => self.call_inner(
                "agent.wait",
                &Json::obj()
                    .with("after", a.i("afterId").unwrap_or(0))
                    .with("all", true)
                    .with("limit", a.i("limit").unwrap_or(32)),
                s,
                w,
            ),
            "combat.get_entity_status" => self.combat.status_json(),
            "combat.stop_entity" => {
                self.combat.stop(true, "stop_entity");
                self.combat.status_json()
            }
            "player.attack_entity" => {
                let Some(e) = a
                    .i("entityId")
                    .and_then(|v| i32::try_from(v).ok())
                    .and_then(|id| s.entity(id))
                else {
                    return Some(err("not_found", "No such loaded entity"));
                };
                self.combat_start(
                    "combat.start_entity",
                    &Json::obj().with("uuid", e.uuid.clone()),
                    s,
                )
            }
            "food.gather" => self.mission_start(&Json::obj().with("goal", "food"), s, w),
            "food.get_status" => {
                crate::progression::plan(s, w, &self.events, &Json::obj().with("goal", "food"))
                    .with("mission", self.mission_status())
            }
            "food.cancel" => {
                if self.mission_status().s("goal") == Some("food") {
                    self.end_mission("cancelled", s);
                }
                self.mission_status()
            }
            "travel.aerial_status" => self
                .flight
                .as_ref()
                .map(|f| f.status())
                .unwrap_or(Json::obj().with("active", false)),
            "travel.aerial_start" => self.call_inner(
                "baritone.elytra",
                &a.clone().with("y", a.f("y").unwrap_or(s.pos.y)),
                s,
                w,
            ),
            "travel.aerial_stop" => {
                self.flight = None;
                Json::obj().with("stopped", true)
            }
            "crafting.open_table" => self.call_inner(
                "station.open",
                &a.clone().with("station", "crafting_table"),
                s,
                w,
            ),
            "station.get_status" => self.workshop.status(s),
            "station.cancel" | "player.cancel_eat" => {
                if let Some(j) = self.jobs.running().filter(|j| {
                    if t == "station.cancel" {
                        j.tool.starts_with("station.")
                    } else {
                        j.tool == "player.eat"
                    }
                }) {
                    self.call_inner(
                        "agent.job_cancel",
                        &Json::obj().with("id", j.id.clone()),
                        s,
                        w,
                    )
                } else {
                    Json::obj().with(
                        "cancelled",
                        t == "player.cancel_eat" && self.eating.take().is_some(),
                    )
                }
            }
            "baritone.command" => self.route_command(a, s, w),
            "baritone.pause" | "baritone.resume" => {
                self.extra.paused = t == "baritone.pause";
                Json::obj().with("paused", self.extra.paused)
            }
            "baritone.settings" => settings(&self.extra.settings),
            "baritone.set_setting" | "baritone.reset_setting" => {
                let k = a.s("name").unwrap_or("");
                let defaults = settings(&NavSettings::default());
                let Some(d) = defaults.get(k) else {
                    return Some(err("unknown_setting", k));
                };
                let v = if t == "baritone.reset_setting" {
                    d.clone()
                } else {
                    a.get("value")
                        .map(|v| {
                            v.as_str()
                                .and_then(|v| Json::parse(v).ok())
                                .unwrap_or(v.clone())
                        })
                        .unwrap_or(Json::Null)
                };
                let n = &mut self.extra.settings;
                match (k, v.as_bool(), v.as_i64()) {
                    ("allowBreak", Some(b), _) => n.allow_break = b,
                    ("allowPlace", Some(b), _) => n.allow_place = b,
                    ("allowWater", Some(b), _) => n.allow_water = b,
                    ("avoidHostiles", Some(b), _) => n.avoid_hostiles = b,
                    ("allowSprint", Some(b), _) => n.allow_sprint = b,
                    ("allowParkour", Some(b), _) => n.allow_parkour = b,
                    ("maxFall", _, Some(x @ 0..=3)) => n.max_fall = x as i32,
                    ("scaffoldReserve", _, Some(x @ 0..=2304)) => n.scaffold_reserve = x as u32,
                    _ => return Some(err("invalid_arguments", "invalid setting value")),
                }
                settings(n)
            }
            "player.stop_input" => {
                self.extra.input = None;
                self.extra.prepare = None;
                Json::obj().with("stopped", true)
            }
            "player.set_input"
            | "player.use_item"
            | "player.use_item_for"
            | "player.interact_crosshair" => {
                if !idle || s.screen_open {
                    return Some(busy());
                }
                if a.b("attack") == Some(true)
                    || a.s("action")
                        .is_some_and(|v| !matches!(v, "use" | "interact"))
                    || a.s("hand")
                        .is_some_and(|v| !matches!(v, "main" | "main_hand"))
                {
                    return Some(err(
                        "unsupported_input",
                        "Use main-hand interaction or a validated combat order",
                    ));
                }
                let ticks = a.i("ticks").unwrap_or(1).clamp(1, 200) as u64;
                let item = a.s("item").map(inventory::normalize);
                if item
                    .as_ref()
                    .is_some_and(|id| s.held().is_none_or(|it| &it.id != id))
                {
                    return Some(err("wrong_item", "Select the requested item first"));
                }
                let key = |k| a.b(k) == Some(true);
                let mut c = Controls {
                    active: true,
                    ..Default::default()
                };
                let duration = match t {
                    "player.set_input" => {
                        c.forward = (key("forward") as i8 - key("back") as i8) as f32;
                        c.strafe = (key("left") as i8 - key("right") as i8) as f32;
                        c.jump = key("jump");
                        c.sprint = key("sprint");
                        c.sneak = key("sneak");
                        c.use_hold = key("use");
                        ticks
                    }
                    "player.use_item_for" => {
                        c.use_hold = true;
                        ticks
                    }
                    _ => {
                        if t == "player.interact_crosshair"
                            && !matches!(
                                s.crosshair,
                                Some(Crosshair::Block { .. } | Crosshair::Entity { .. })
                            )
                        {
                            return Some(err("miss", "Aim at a block or entity"));
                        }
                        c.use_click = true;
                        1
                    }
                };
                self.extra.input = Some((c, s.tick + duration, item));
                Json::obj().with("queued", true).with("ticks", duration)
            }
            _ if crate::builder::TOOLS.iter().any(|v| v.0 == t) => {
                if !idle {
                    return Some(busy());
                }
                match crate::builder::Builder::start(t, a, s, w) {
                    Ok(e) => {
                        let r = e.status();
                        self.extra.builder = Some(e);
                        self.extra.paused = false;
                        r.with("started", true)
                    }
                    Err(reason) => err("invalid_arguments", reason),
                }
            }
            _ if crate::expedition::TOOLS.iter().any(|v| v.0 == t) => {
                if !idle {
                    return Some(busy());
                }
                match Expedition::start(t, a, s, w) {
                    Ok(e) => {
                        let r = e.status();
                        self.extra.expedition = Some(e);
                        self.extra.paused = false;
                        r.with("started", true)
                    }
                    Err(reason) => err("invalid_arguments", reason),
                }
            }
            _ => {
                let (response, c) = utility::command(t, a, s, w)?;
                if !idle {
                    return Some(busy());
                }
                if response.b("retry") == Some(true) {
                    self.extra.prepare = Some((t.into(), a.clone(), s.tick + 12));
                } else if c.active {
                    self.extra.input = Some((c, s.tick + 1, None));
                }
                response
            }
        })
    }
}
