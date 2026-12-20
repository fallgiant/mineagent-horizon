//! The brain: one per game instance. The adapter feeds it a `Snapshot` and a `BlockView` every
//! client tick and applies the returned `Controls`; tool calls arrive as (name, JSON arguments)
//! and are answered synchronously. Tool names are MineAgent's dotted names.
//!
//! Tick arbitration (highest first): survival reflexes, combat, the detached job lane (area
//! clearing), then navigation (goto/follow/mine). `agent.wait` is non-blocking here: it returns
//! events after a cursor at once, and the MCP server long-polls it.

mod authorization;
mod mission;
mod mining;
mod packing;
mod prospect;
mod ghast;
pub(crate) use prospect::cave_exposure;
mod reclaim;
mod shore;
mod channel;
mod island;
mod canopy;
mod campaign;
pub(crate) use campaign::bed_craft;
mod modules;
mod extra;
mod work;
mod overlay;
mod visual;
pub use overlay::OverlayLine;
use crate::workshop::Workshop;
use crate::flight::Flight;
use crate::agent::goals::Goals;
use crate::agent::watch::{evaluate, Watch};
use crate::agent::{iso, EventStore, JobState, Jobs};
use crate::blocks::BlockView;
use crate::chat::{addressed_command, parse_manual, ChatRouter, TrustConfig};
use crate::clear_area::ClearArea;
use crate::combat::policy::{assess, CombatConsent, ConsentChange};
use crate::combat::{Combat, CombatOrder, GuardOrder, TargetSpec, Trust};
use crate::discovery;
use crate::geom::{BlockPos, Vec3};
use crate::inventory::{self, organize_plan, readiness, Requirements};
use crate::json::Json;
use crate::path::executor::{NavSettings, NavState, Navigator};
use crate::path::Goal;
use crate::reflex::Reflexes;
use crate::snapshot::{ChatLine, Controls, InvOp, Snapshot};
use std::collections::VecDeque;

pub const VERSION: &str = concat!("mineagent-horizon ", env!("CARGO_PKG_VERSION"));

/// What the brain is navigating for.
#[derive(Clone, Debug)]
enum NavTask {
    Goto,
    Follow { player: String, distance: f64, last_goal: Option<BlockPos> },
    Mine {
        blocks: Vec<String>,
        quantity: u32,
        mined: u32,
        target: Option<BlockPos>,
        /// Blocks this task broke whose drops may still lie nearby.
        mined_at: Vec<BlockPos>,
        /// Collecting drops since (millis), and the drop's block it is walking to.
        collecting: Option<(u64, Option<BlockPos>)>,
    },
}

pub struct Brain {
    pub instance: String,
    pub trust: TrustConfig,
    pub events: EventStore,
    pub goals: Goals,
    pub jobs: Jobs,
    pub nav: Navigator,
    nav_task: Option<NavTask>,
    mining: mining::Search,
    packing: packing::Packing,
    pub combat: Combat,
    pub reflexes: Reflexes,
    pub consent: CombatConsent,
    pub chat: ChatRouter,
    pub watches: Vec<Watch>,
    modules:modules::Modules,
    campaign:Option<campaign::Campaign>,
    campaign_result:Json,
    loop_stopped:bool,
    extra:extra::Extra,
    mission:Option<mission::Mission>,
    mission_result:Json,
    workshop: Workshop,
    eat_job: Option<String>,
    flight: Option<Flight>,
    clear: Option<(String, ClearArea)>,
    trace: VecDeque<Json>,
    pending_inventory: VecDeque<InvOp>,
    idle_grid_since: Option<u64>,
    ghast_track: Option<(u64, i32, Vec3)>,
    ghast_ledge: Option<(u64, BlockPos)>,
    pending_chat: VecDeque<String>,
    last: Option<Snapshot>,
    watch_seq: u64,
    was_dead: bool,
    was_in_world: bool,
    /// Set when the persisted goal changed, so the adapter can save it.
    pub goals_dirty: bool,
    eating: Option<(u64, u32, Option<u8>)>,
    pending_select: Option<u8>,
    pending_look: Option<(f32, f32)>,
    pending_respawn: bool,
}

struct TrustView<'a>(&'a TrustConfig);
impl Trust for TrustView<'_> {
    fn trusted_player(&self, who: &str) -> bool {
        self.0.trusted(Some(who), Some(who))
    }
}

fn err(code: &str, message: impl Into<String>) -> Json {
    Json::obj().with("error", code).with("message", message.into())
}

fn pos_arg(a: &Json) -> Option<BlockPos> {
    if let Some(p) = a.get("pos").or(a.get("position")).and_then(Json::as_array) {
        if p.len() == 3 {
            return Some(BlockPos::new(p[0].as_f64()?.floor() as i32, p[1].as_f64()?.floor() as i32, p[2].as_f64()?.floor() as i32));
        }
    }
    Some(BlockPos::new(a.f("x")?.floor() as i32, a.f("y")?.floor() as i32, a.f("z")?.floor() as i32))
}

fn corner(a: &Json, key: &str) -> Option<BlockPos> {
    pos_arg(a.get(key)?)
}

/// Tool catalog: name, description, JSON schema properties (`name:type` pairs) and required keys.
const TOOLS: &[(&str, &str, &[&str], &[&str])] = &[
    ("game.get_state", "Player position, health, food, air, inventory summary, nearby entities, controller status.", &["entities:boolean"], &[]),
    ("mineagent.bridge_status", "Mod version, instance name, world state and which controllers are active.", &[], &[]),
    ("mineagent.game_speed", "Game speed (server tick rate; single player with cheats or operator). rate sets ticks per second (1-10000, 20 is normal), multiplier sets 20 x multiplier, action is up, down, reset, freeze, unfreeze, step (ticks), sprint (ticks) or query. In game: ] faster, [ slower, backslash normal.", &["rate:number", "multiplier:number", "action:string", "ticks:integer"], &[]),
    ("mineagent.incident_save", "Save the flight recorder's last 5 minutes (player, inputs, nearby entities and blocks, brain events, run settings) as an incident folder now. Also F9 in game. Returns its path.", &["reason:string", "note:string"], &[]),
    ("mineagent.recorder_status", "The flight recorder's memory use and the newest incident folders.", &["limit:integer"], &[]),
    ("agent.tools", "Discover tools by search words or exact name (compact, offset, limit).", &["search:string", "name:string", "compact:boolean", "offset:integer", "limit:integer"], &[]),
    ("agent.resume_loop", "Resume the event loop after a stop request. Cancelled jobs stay cancelled.", &[], &[]),
    ("agent.wait", "Events after a cursor (trusted chat, job/area/condition/danger decisions). Non-blocking in the mod; the MCP server long-polls.", &["after:integer", "all:boolean", "limit:integer"], &[]),
    ("agent.watch", "Register conditions to report as condition_met / condition_timeout events.", &["conditions:array", "timeoutSeconds:number"], &["conditions"]),
    ("agent.watch_cancel", "Cancel a watch by id.", &["id:string"], &["id"]),
    ("agent.verify", "Evaluate inventory/health/food/block/position/entity_defeated conditions now and return evidence.", &["conditions:array"], &["conditions"]),
    ("agent.goal_get", "The persistent goal, checklist and next step.", &[], &[]),
    ("agent.goal_set", "Set a goal with a success condition and optional custom execute steps.", &["objective:string", "successCriteria:string", "source:string", "checklist:array"], &["objective"]),
    ("agent.goal_step", "Update one checklist step (pending/in_progress/completed/failed/skipped) with evidence.", &["id:string", "status:string", "evidence:string"], &["id", "status"]),
    ("agent.goal_add_steps", "Insert preparation or execution steps.", &["steps:array"], &["steps"]),
    ("agent.goal_assess", "Record the requirement assessment (requirements, evidence, reasoning).", &["requirements:object", "evidence:object", "reasoning:string"], &["requirements"]),
    ("agent.goal_finish", "Finish the goal as completed/failed or clear it.", &["outcome:string", "summary:string", "clear:boolean"], &["outcome"]),
    ("agent.job_start", "Start tracked eating, crafting, smelting, station or area work with an idempotent requestId.", &["tool:string", "arguments:object", "requestId:string"], &["tool", "requestId"]),
    ("agent.job_get", "A job's state and result by id or requestId.", &["id:string"], &["id"]),
    ("agent.job_cancel", "Cancel a running job.", &["id:string"], &["id"]),
    ("agent.stop", "Stop everything: navigation, combat (including continuous orders), jobs and watches.", &["reason:string"], &[]),
    ("agent.survival_status", "Reflex state (lava, fire, suffocation, drowning, falling), air-loop guard and recent survival events.", &[], &[]),
    ("agent.campaign_start","Execute a survival goal or 1–128 sequential stages. Each stage has goal (route, resource, food, tools, iron, portal, eyes, dragon, credits), mission arguments and optional when conditions, stride and explore. Set allowParkour or allowSprint false to disable scouting jumps or sprints. endBeds enables optional bed supplies and dragon cycles in integrated solo survival. portalCamp permits setting a bed spawn near the Overworld portal on fresh solo credits runs with shelter and respawn enabled. Only observing the win screen after entering the End finishes credits. For credits or freshWorld stages, lakeSearchLegs caps total lake surveys (0–256). If omitted, the initial 48 legs reset once when both buckets and ignition are ready, up to 96 total. sightLimitedStronghold limits only End portal and frame discovery to line of sight.",&["goal:string","stages:array","speedcast:boolean","freshWorld:boolean","discardSurplus:boolean","fastStart:boolean","splitFurnace:boolean","endBeds:boolean","portalCamp:boolean","when:array","unless:array","failurePolicy:string","retryLimit:integer","autoRespawn:boolean","maxRespawns:integer","autoShelter:boolean","seconds:integer","maxAttempts:integer","item:string","count:integer","waypoints:array","stride:integer","allowBreak:boolean","allowPlace:boolean","allowParkour:boolean","allowSprint:boolean","explore:boolean","maxSteps:integer","eyeReserve:integer","returnHome:boolean","retreatHealth:number","lakeSearchLegs:integer","surveyLakes:boolean","sightLimitedStronghold:boolean"],&[]),
    ("agent.campaign_status","Inspect stage, current mission, recovery and credits evidence.",&[],&[]),
    ("agent.campaign_cancel","End the campaign and release its controllers.",&[],&[]),
    ("baritone.shelter","Build three defensive walls with a clear exit and optional roof.",&["block:string","roof:boolean","timeoutSeconds:integer"],&[]),
    ("agent.mission", "Run a bounded route or survival objective using observed evidence, safe escape and resource collection. Stops on missing capabilities. sightLimitedStronghold limits only End portal and frame discovery to line of sight.", &["goal:string","item:string","count:integer","waypoints:array","eyeReserve:integer","seconds:integer","maxSteps:integer","returnHome:boolean","allowBreak:boolean","allowPlace:boolean","retreatHealth:number","pinnedGather:boolean","freshWorld:boolean","fastStart:boolean","splitFurnace:boolean","speedcast:boolean","discardSurplus:boolean","surveyLakes:boolean","sightLimitedStronghold:boolean"], &["goal"]),
    ("agent.mission_status", "Active step, deadline, route and latest evidence or reason for stopping.", &[], &[]),
    ("agent.mission_cancel", "Cancel mission and its active step.", &[], &[]),
    ("agent.progression", "Plan one evidence-backed next step for dragon, tools, food, eyes, iron, portal or resource. sightLimitedStronghold limits only End portal and frame discovery to line of sight.", &["goal:string","item:string","count:integer","eyeReserve:integer","pinnedGather:boolean","allowBreak:boolean","allowPlace:boolean","freshWorld:boolean","fastStart:boolean","splitFurnace:boolean","speedcast:boolean","surveyLakes:boolean","sightLimitedStronghold:boolean"], &[]),
    ("combat.configure", "Choose legit or insane, and auto or an explicit style.", &["mode:string","style:string"], &[]),
    ("baritone.elytra", "Fly to a destination, monitoring clearance, available rockets and landing sites.", &["x:number","y:number","z:number","reserve:integer"], &["x","y","z"]),
    ("crafting.list_recipes", "List synchronized recipes with their ingredient options.", &["item:string","limit:integer"], &[]),
    ("crafting.craft", "Start a tracked crafting job.", &["item:string","count:integer","items:array","autoCraftingTable:boolean","cleanupPlacedTable:boolean","closeAfter:boolean","requestId:string"], &[]),
    ("crafting.get_status", "Get workshop progress and owned station state.", &[], &[]),
    ("crafting.cancel", "Cancel crafting.", &[], &[]),
    ("furnace.smelt", "Start a tracked smelt. With freshWorld, fastStart, privateFurnace and cleanupAfter, splitFurnace can divide eight raw iron across two supplied furnaces using six planks.", &["input:string","output:string","count:integer","fuel:string","privateFurnace:boolean","cleanupAfter:boolean","splitFurnace:boolean","fastStart:boolean","freshWorld:boolean","requestId:string"], &["input","output","count"]),
    ("furnace.cancel", "Cancel smelting.", &[], &[]),
    ("station.open", "Open a station or place one if needed.", &["station:string","radius:integer","placeIfNeeded:boolean","requestId:string"], &["station"]),
    ("station.leave", "Leave a station, optionally recovering owned equipment.", &["extract:boolean","breakOwned:boolean","requestId:string"], &[]),
    ("station.status", "Get the current station state and placement ledger.", &[], &[]),
    ("agent.trace_tail", "Recent controller decisions.", &["limit:integer"], &[]),
    ("agent.batch", "Run several tool calls in order; stops at the first error unless continueOnError.", &["calls:array", "continueOnError:boolean"], &["calls"]),
    ("baritone.goto", "Walk, mine, pillar, bridge and swim to a block (x,y,z), a column (x,z) or a Y level.", &["x:number", "y:number", "z:number", "radius:number", "allowBreak:boolean", "allowPlace:boolean","allowWater:boolean","maxFall:integer","avoidHostiles:boolean","scaffoldReserve:integer","allowParkour:boolean","allowSprint:boolean"], &[]),
    ("baritone.follow", "Follow a player by name, keeping a distance.", &["player:string", "distance:number"], &["player"]),
    ("baritone.mine", "Mine blocks of the given ids nearby (loaded area) until quantity are broken.", &["blocks:array", "quantity:integer", "allowBreak:boolean"], &["blocks"]),
    ("baritone.clear_area", "Clear a cuboid top-down with verified server evidence (detached job via agent.job_start).", &["from:object", "to:object", "timeoutSeconds:number"], &["from", "to"]),
    ("baritone.cancel", "Stop navigation, following and mining.", &[], &[]),
    ("baritone.get_status", "Navigator state, goal, path, replans, blocks broken/placed and the area clear status.", &[], &[]),
    ("combat.get_consent", "Target authorization: trust, consent required/granted, instruction.", &["player:string","uuid:string"], &[]),
    ("combat.start", "Fight a player by name (consent-gated for trusted targets).", &["mode:string","style:string","player:string", "continuous:boolean", "requestId:string", "allowAerial:boolean", "seconds:number"], &["player"]),
    ("combat.start_entity", "Fight an entity by UUID.", &["mode:string","style:string","uuid:string", "continuous:boolean", "requestId:string", "seconds:number"], &["uuid"]),
    ("combat.engage", "One call: consent check, readiness check and combat.start.", &["mode:string","style:string","player:string", "uuid:string", "continuous:boolean", "requestId:string", "requirements:object"], &[]),
    ("combat.stop", "Pause the current round; cancelContinuous:true ends a continuous order.", &["cancelContinuous:boolean", "reason:string"], &[]),
    ("combat.guard", "Guard a player: fight what threatens them.", &["player:string"], &["player"]),
    ("combat.self_defense", "Turn self-defense on or off.", &["enabled:boolean"], &["enabled"]),
    ("combat.get_status", "Combat order, target, state, attacks, crits, guard and self-defense.", &[], &[]),
    ("inventory.survival_readiness", "Tools, armor, food, free slots and items against requirements; nextActions.", &["requirements:object"], &[]),
    ("inventory.organize_survival", "Equip best armor, shield to offhand, hotbar order sword/axe/pickaxe/shovel/food/blocks/water.", &[], &[]),
    ("inventory.select", "Select a hotbar slot (0-8) or the best slot holding an item id.", &["slot:integer", "item:string"], &[]),
    ("player.eat", "Eat the best food now (held until the food bar changes).", &[], &[]),
    ("player.look", "Look at a point or set yaw/pitch.", &["x:number", "y:number", "z:number", "yaw:number", "pitch:number"], &[]),
    ("player.respawn", "Respawn from the death screen.", &[], &[]),
    ("chat.send", "Send a chat line (or /command); replyTo routes a private reply with /msg.", &["message:string", "replyTo:string"], &["message"]),
    ("world.inspect_movement", "Blocks around the player and whether each is passable/standable/dangerous.", &["radius:integer"], &[]),
];

pub fn catalog() -> Vec<Json> {
    TOOLS
        .iter().chain(crate::observations::TOOLS).chain(extra::TOOLS).chain(crate::utility::TOOLS).chain(crate::expedition::TOOLS).chain(crate::builder::TOOLS).chain(modules::TOOLS)
        .map(|(name, desc, props, required)| {
            let mut p = Json::obj();
            for prop in props.iter() {
                let (k, t) = prop.split_once(':').unwrap();
                p.set(k, Json::obj().with("type", t));
            }
            Json::obj()
                .with("name", *name)
                .with("description", *desc)
                .with(
                    "inputSchema",
                    Json::obj().with("type", "object").with("properties", p).with("required", required.iter().map(|s| Json::from(*s)).collect::<Vec<_>>()),
                )
        })
        .collect()
}

impl Brain {
    pub fn new(instance: &str, epoch: String) -> Self {
        Brain {
            instance: instance.to_string(),
            trust: TrustConfig::default(),
            events: EventStore::new(epoch),
            goals: Goals::default(),
            jobs: Jobs::default(),
            nav: Navigator::default(),
            nav_task: None,
            mining: Default::default(),
            combat: Combat::default(),
            reflexes: Reflexes::new(),
            consent: CombatConsent::default(),
            chat: ChatRouter::default(),
            watches: Vec::new(),
            modules:Default::default(),
            campaign:None,campaign_result:Json::obj().with("active",false).with("phase","idle").with("complete",false),
            loop_stopped:false,
            extra:extra::Extra::default(),
            mission:None,
            mission_result:Json::obj().with("active",false),
            workshop: Workshop::default(),
            eat_job: None,
            flight: None,
            clear: None,
            trace: VecDeque::new(),
            pending_inventory: VecDeque::new(),
            idle_grid_since: None,
            ghast_track: None,
            ghast_ledge: None,
            packing: Default::default(),
            pending_chat: VecDeque::new(),
            last: None,
            watch_seq: 0,
            was_dead: false,
            was_in_world: false,
            goals_dirty: false,
            eating: None,
            pending_select: None,
            pending_look: None,
            pending_respawn: false,
        }
    }

    fn now(&self) -> u64 {
        self.last.as_ref().map(|s| s.millis).unwrap_or(0)
    }

    fn trace(&mut self, kind: &str, data: Json) {
        let t = Json::obj().with("at", iso(self.now())).with("kind", kind).with("data", data);
        self.trace.push_back(t);
        while self.trace.len() > 200 {
            self.trace.pop_front();
        }
    }

    fn event(&mut self, kind: &str, data: Json) -> u64 {
        let now = self.now();
        self.trace(kind, data.clone());
        self.events.push(kind, now, data)
    }

    // ---------------------------------------------------------------- chat

    /// Feed one received chat line. Trusted direct commands run immediately; consent lines
    /// update grants; trusted conversation becomes a `chat` decision event.
    pub fn on_chat(&mut self, line: &ChatLine, world: &dyn BlockView) {
        let Some(s) = self.last.clone() else { return };
        let now = s.millis;
        let sender = line.sender_name.clone();
        let trusted = !line.system && self.trust.trusted(sender.as_deref(), line.sender_uuid.as_deref());
        let own = line.sender_uuid.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(&s.player_uuid));
        let body = line.text.trim();
        if !line.system && !own {
            match self.consent.chat(now, line.sender_uuid.as_deref(), &s.player_uuid, &s.player_name, trusted, false, body) {
                ConsentChange::Granted => {
                    self.event("combat_consent_granted", Json::obj().with("player", sender.clone()));
                    self.consent_alias(&sender);
                    return;
                }
                ConsentChange::Revoked => {
                    self.event("combat_consent_revoked", Json::obj().with("player", sender.clone()));
                    if let Some(n) = &sender {
                        self.consent.revoke(n);
                    }
                    return;
                }
                ConsentChange::Ignored => {}
            }
        }
        if trusted && !own && self.trust.direct_commands {
            if let Some(cmd) = addressed_command(body, &s.player_name, line.whisper) {
                if !self.chat.accept(now, sender.as_deref().unwrap_or("")) {
                    return;
                }
                let reply = self.direct_command(&cmd, &s, world);
                self.chat.reply(sender.as_deref(), line.whisper, &reply);
                self.event("direct_command", Json::obj().with("from", sender.clone()).with("command", cmd).with("reply", reply));
                return;
            }
        }
        let data = Json::obj()
            .with("from", sender.clone())
            .with("uuid", line.sender_uuid.clone())
            .with("message", body)
            .with("whisper", line.whisper)
            .with("system", line.system)
            .with("trusted", trusted)
            .with("agentAuthored", own)
            .with("replyContextId", sender.clone());
        self.event("chat", data);
    }

    /// Consent is keyed by UUID in the policy; the brain also accepts the player's name.
    fn consent_alias(&mut self, sender: &Option<String>) {
        if let (Some(name), Some(s)) = (sender, &self.last) {
            let now = s.millis;
            let _ = self.consent.chat(now, Some(name), &s.player_uuid, &s.player_name, true, false, &format!("!mineagent allow-combat {}", s.player_name));
        }
    }

    fn direct_command(&mut self, cmd: &str, s: &Snapshot, world: &dyn BlockView) -> String {
        let c = cmd.trim();
        if c.eq_ignore_ascii_case("help") {
            return "!mineagent <bot> <tool> key=value ... | status | stop. Tools: baritone.goto, baritone.follow, baritone.cancel, combat.start, combat.stop, player.eat, inventory.organize_survival".into();
        }
        if c.eq_ignore_ascii_case("status") {
            return format!(
                "hp {} food {} at {} nav {} combat {}",
                s.health,
                s.food,
                s.feet().short(),
                self.nav.status().s("state").unwrap_or("?"),
                self.combat.state
            );
        }
        if c.eq_ignore_ascii_case("stop") {
            self.loop_stopped=true;
            self.stop_all("direct command");
            return "stopped".into();
        }
        let c = c.strip_prefix("call ").unwrap_or(c);
        match parse_manual(c) {
            Ok((tool, args)) => {
                if tool == "agent.stop" || tool == "chat.send" || tool == "agent.batch" {
                    return format!("{tool} is not available from chat");
                }
                let r = self.call_inner(&tool, &args, s, world);
                let mut text = r.to_string();
                if text.len() > 200 {
                    text.truncate(200);
                    text.push('…');
                }
                text
            }
            Err(e) => e,
        }
    }

    // ---------------------------------------------------------------- tools

    /// Answer one tool call. The snapshot is the latest one the adapter built.
    pub fn call(&mut self, tool: &str, args: &Json, s: &Snapshot, world: &dyn BlockView) -> Json {
        if self.last.is_none() {
            self.last = Some(s.clone());
        }
        let r = self.call_inner(tool, args, s, world);
        if tool != "agent.wait" && tool != "game.get_state" && tool != "agent.trace_tail" {
            self.trace("tool", Json::obj().with("tool", tool).with("ok", r.get("error").is_none()));
        }
        r
    }

    fn begin_meal(&mut self, s: &Snapshot, slot: usize) {
        let (sel, ops) = inventory::hold(s, slot, inventory::staging_slot(s));
        self.pending_inventory.extend(ops);
        self.eating = Some((s.millis, s.food, sel));
    }

    fn call_inner(&mut self, tool: &str, a: &Json, s: &Snapshot, world: &dyn BlockView) -> Json {
        let now = s.millis;
        if let Some(result)=self.module_tool(tool,a){return result;}
        if tool=="agent.campaign_status"{return self.campaign_status(s);}
        if tool=="agent.campaign_cancel"{if self.campaign.is_some(){self.stop_all("cancelled");}return self.campaign_status(s);}
        let need_world = !matches!(
            tool,
            "agent.tools" | "agent.resume_loop" | "agent.wait" | "mineagent.bridge_status" | "agent.goal_get" | "agent.trace_tail" | "agent.job_get" | "agent.stop" | "game.get_state" | "agent.survival_status"
        );
        if need_world && !s.in_world {
            return err("not_in_world", "Join a world first");
        }
        if self.campaign.is_some() && matches!(tool,"baritone.goto"|"baritone.follow"|"baritone.elytra"|"baritone.mine"|"agent.job_start"|"agent.mission"|"baritone.build"|"baritone.farm"|"baritone.explore"){return err("campaign_busy","Cancel the active campaign first");}
        if self.extra.busy() && matches!(tool,"baritone.goto"|"baritone.follow"|"baritone.elytra"|"baritone.mine"|"agent.job_start"|"agent.mission"){return err("busy","Cancel the active controller first");}
        if self.mission.is_some() && matches!(tool,"baritone.goto"|"baritone.follow"|"baritone.elytra"|"baritone.mine"|"agent.job_start"|"crafting.craft"|"furnace.smelt"|"station.open"|"station.leave") {
            return err("mission_busy","Stop the mission before replacing its current work");
        }
        match tool {
            "game.get_state" => self.state_json(s, a.b("entities").unwrap_or(true)),
            "mineagent.bridge_status" => Json::obj()
                .with("version", VERSION)
                .with("instance", self.instance.as_str())
                .with("inWorld", s.in_world)
                .with("player", s.player_name.as_str())
                .with("epoch", self.events.epoch.as_str())
                .with("cursor", self.events.cursor())
                .with("tools", catalog().len()),
            "agent.tools" => discovery::discover(&catalog(), a),
            "agent.resume_loop" => {
                self.loop_stopped=false;
                Json::obj().with("loopState","continue")
            }
            "agent.wait" => {
                let after = a.i("after").map(|v| v.max(0) as u64).unwrap_or(self.events.cursor());
                let limit = a.i("limit").unwrap_or(32).clamp(1, 128) as usize;
                let (events, cursor) = self.events.since(after, a.b("all").unwrap_or(false), limit);
                let truncated = after > 0 && after < self.events.oldest().saturating_sub(1);
                Json::obj()
                    .with("epoch", self.events.epoch.as_str())
                    .with("cursor", cursor)
                    .with("events", events)
                    .with("loopState", if self.loop_stopped {"stop"} else {"continue"})
                    .with("truncated", truncated)
                    .with("decision", self.events.has_decision_after(after))
            }
            "agent.watch" => {
                let conditions = a.get("conditions").and_then(Json::as_array).cloned().unwrap_or_default();
                if let Err((code, m)) = evaluate(s, world, &self.events, &conditions) {
                    return err(&code, m);
                }
                self.watch_seq += 1;
                let id = format!("watch-{}", self.watch_seq);
                let secs = a.f("timeoutSeconds").unwrap_or(300.0).clamp(1.0, 86_400.0);
                self.watches.push(Watch { id: id.clone(), conditions, deadline_ms: now + (secs * 1000.0) as u64 });
                Json::obj().with("id", id).with("cursor", self.events.cursor())
            }
            "agent.watch_cancel" => {
                let id = a.s("id").unwrap_or("");
                let n = self.watches.len();
                self.watches.retain(|w| w.id != id);
                Json::obj().with("cancelled", n != self.watches.len())
            }
            "agent.verify" => {
                let conditions = a.get("conditions").and_then(Json::as_array).cloned().unwrap_or_default();
                match evaluate(s, world, &self.events, &conditions) {
                    Ok(j) => j,
                    Err((code, m)) => err(&code, m),
                }
            }
            "agent.goal_get" => self.goals.state(),
            "agent.goal_set" | "agent.goal_step" | "agent.goal_add_steps" | "agent.goal_assess" | "agent.goal_finish" => {
                let r = match tool {
                    "agent.goal_set" => self.goals.set(now, a.s("objective").unwrap_or(""), a.s("successCriteria"), a.s("source"), a.get("checklist")),
                    "agent.goal_step" => self.goals.update_step(now, a.s("id").unwrap_or(""), a.s("status").unwrap_or(""), a.s("evidence")),
                    "agent.goal_add_steps" => self.goals.add_steps(now, a.get("steps").unwrap_or(&Json::Null)),
                    "agent.goal_assess" => self.goals.assess(now, a.get("requirements").unwrap_or(&Json::Null), a.get("evidence").unwrap_or(&Json::obj()), a.s("reasoning").unwrap_or("")),
                    _ => self.goals.finish(now, a.s("outcome").unwrap_or(""), a.s("summary"), a.b("clear").unwrap_or(false)),
                };
                self.goals_dirty = true;
                r.unwrap_or_else(|e| err(e.code, e.message))
            }
            "agent.campaign_start"=>self.campaign_start(a,s,world),
            "baritone.shelter"=>match crate::shelter::plan(s,world,a) {
                Ok(args)=>self.call_inner("baritone.build",&args,s,world).with("plan",args),
                Err(reason)=>err("shelter_unavailable",reason)
            },
            "agent.mission"=>self.mission_start(a,s,world),
            "agent.mission_status"=>self.mission_status(),
            "agent.mission_cancel"=>{self.end_mission("cancelled",s);self.mission_status()}
            "agent.progression" => crate::progression::plan(s,world,&self.events,a),
            "crafting.list_recipes"|"crafting.craft"|"crafting.get_status"|"crafting.cancel"|"station.status"|"station.open"|"station.leave"|"furnace.smelt"|"furnace.cancel"=>self.work_tool(tool,a,s,world),
            "agent.job_start" => self.job_start(a, s,world),
            "agent.job_get" => match self.jobs.get(a.s("id").unwrap_or("")) {
                Some(j) => {
                    let mut out = j.to_json(false);
                    if j.state==JobState::Running && self.workshop.busy() {out.set("progress",self.workshop.status(s));}
                    if j.state == JobState::Running {
                        if let Some((_, c)) = &self.clear {
                            out.set("progress", c.status(now));
                        }
                    }
                    out
                }
                None => err("not_found", "No such job"),
            },
            "agent.job_cancel" => {
                let id = a.s("id").unwrap_or("").to_string();
                let Some(job) = self.jobs.get(&id).cloned() else { return err("not_found", "No such job") };
                if job.state != JobState::Running {
                    return job.to_json(false);
                }
                self.cancel_work(s,"cancelled");
                if let Some((jid, mut c)) = self.clear.take() {
                    c.cancel(now, "cancelled");
                    let result = c.finished.clone().unwrap_or(Json::Null);
                    self.jobs.finish(&jid, JobState::Cancelled, result);
                }
                self.event("job_cancelled", Json::obj().with("id", job.id.as_str()));
                self.jobs.get(&id).map(|j| j.to_json(false)).unwrap_or(Json::Null)
            }
            "agent.stop" => {
                self.loop_stopped=true;
                self.stop_all(a.s("reason").unwrap_or("agent.stop"));
                Json::obj().with("stopped", true)
            }
            "agent.survival_status" => {
                let mut st = self.reflexes.status();
                st.set("air", s.air);
                st.set("maxAir", s.max_air);
                st.set("health", s.health as f64);
                st.set("inLava", s.in_lava);
                st.set("onFire", s.on_fire);
                st.set("eyeInWater", s.eye_in_water);
                if let Some((_, c)) = &self.clear {
                    st.set("airLoops", c.air_loops);
                }
                st
            }
            "agent.trace_tail" => {
                let n = a.i("limit").unwrap_or(30).clamp(1, 200) as usize;
                let skip = self.trace.len().saturating_sub(n);
                Json::obj().with("entries", self.trace.iter().skip(skip).cloned().collect::<Vec<_>>())
            }
            "agent.batch" => {
                let calls = a.get("calls").and_then(Json::as_array).cloned().unwrap_or_default();
                if calls.is_empty() || calls.len() > 16 {
                    return err("invalid_arguments", "1 to 16 calls");
                }
                let keep_going = a.b("continueOnError").unwrap_or(false);
                let mut out = Vec::new();
                for c in calls {
                    let name = c.s("tool").or(c.s("name")).unwrap_or("").to_string();
                    if name == "agent.batch" || name == "agent.wait" {
                        out.push(err("invalid_arguments", "agent.batch cannot nest batch or wait"));
                        break;
                    }
                    let r = self.call_inner(&name, c.get("arguments").unwrap_or(&Json::obj()), s, world);
                    let failed = r.get("error").is_some();
                    out.push(Json::obj().with("tool", name).with("result", r));
                    if failed && !keep_going {
                        break;
                    }
                }
                Json::obj().with("results", out)
            }
            "baritone.elytra" => match Flight::start(s,a) {
                Ok(f)=>{let r=f.status();self.nav.stop();self.nav_task=None;self.flight=Some(f);r.with("started",true)}
                Err(m)=>err("flight_unavailable",m)
            },
            "baritone.goto" => {
                let goal = if let Some(p) = pos_arg(a) {
                    match a.f("radius") {
                        Some(r) if r > 0.0 => Goal::Near { pos: p, radius: r },
                        _ => Goal::Block(p),
                    }
                } else if let (Some(x), Some(z)) = (a.f("x"), a.f("z")) {
                    Goal::Xz { x: x.floor() as i32, z: z.floor() as i32 }
                } else if let Some(y) = a.f("y") {
                    Goal::YLevel(y.floor() as i32)
                } else {
                    return err("invalid_arguments", "Give x,y,z, x,z or y");
                };
                let settings = NavSettings { allow_break: a.b("allowBreak").unwrap_or(self.extra.settings.allow_break), allow_place: a.b("allowPlace").unwrap_or(self.extra.settings.allow_place),
                    allow_water:a.b("allowWater").unwrap_or(self.extra.settings.allow_water), max_fall:a.i("maxFall").unwrap_or(self.extra.settings.max_fall as i64).clamp(0,3) as i32,
                    avoid_hostiles:a.b("avoidHostiles").unwrap_or(self.extra.settings.avoid_hostiles), scaffold_reserve:a.i("scaffoldReserve").unwrap_or(self.extra.settings.scaffold_reserve as i64).clamp(0,2304) as u32,
                    allow_parkour:a.b("allowParkour").unwrap_or(self.extra.settings.allow_parkour), allow_sprint:a.b("allowSprint").unwrap_or(self.extra.settings.allow_sprint), ..NavSettings::default() };
                self.flight=None;
                self.nav.start(goal.clone(), settings);
                self.nav_task = Some(NavTask::Goto);
                self.event("navigation_started", Json::obj().with("goal", goal.to_json()));
                Json::obj().with("started", true).with("goal", goal.to_json())
            }
            "baritone.follow" => {
                let player = a.s("player").unwrap_or("").to_string();
                if player.is_empty() {
                    return err("invalid_arguments", "player is required");
                }
                self.flight=None;
                self.nav_task = Some(NavTask::Follow { player: player.clone(), distance: a.f("distance").unwrap_or(3.0).clamp(1.0, 32.0), last_goal: None });
                Json::obj().with("following", player)
            }
            "baritone.mine" => {
                let blocks: Vec<String> = a.get("blocks").and_then(Json::as_array).map(|v| v.iter().filter_map(|b| b.as_str()).map(inventory::normalize).collect()).unwrap_or_default();
                if blocks.is_empty() {
                    return err("invalid_arguments", "blocks: one or more block ids");
                }
                self.flight=None;
                self.nav.stop();
                self.mining = mining::Search::new(a.b("allowBreak").unwrap_or(self.extra.settings.allow_break));
                self.nav_task = Some(NavTask::Mine { blocks: blocks.clone(), quantity: a.i("quantity").unwrap_or(1).clamp(1, 4096) as u32, mined: 0, target: None, mined_at: Vec::new(), collecting: None });
                Json::obj().with("mining", blocks)
            }
            "baritone.clear_area" => err("use_job", "Start area clearing with agent.job_start {tool:\"baritone.clear_area\", arguments:{from,to}, requestId}"),
            "baritone.cancel" => {
                self.end_campaign("cancelled",s);
                self.extra.cancel();
                self.end_mission("cancelled",s);
                self.flight=None;
                self.nav.stop();
                self.nav_task = None;
                Json::obj().with("cancelled", true)
            }
            "baritone.get_status" => {
                let mut st = self.nav.status().with("paused",self.extra.paused);
                if let Some(e)=&self.extra.expedition {st.set("expedition",e.status()); if !e.finished(){st.set("task",e.status().s("tool").unwrap_or("expedition"));st.set("state","moving");}}
                if let Some(e)=&self.extra.builder {st.set("builder",e.status()); if !e.finished(){st.set("task","baritone.build");st.set("state","moving");}}
                if let Some(f)=&self.flight {st.set("flight",f.status());}
                st.set(
                    "task",
                    match &self.nav_task {
                        None => Json::Null,
                        Some(NavTask::Goto) => "goto".into(),
                        Some(NavTask::Follow { player, .. }) => Json::obj().with("follow", player.as_str()),
                        Some(NavTask::Mine { blocks, quantity, mined, .. }) => Json::obj().with("mine", blocks.clone()).with("quantity", *quantity).with("mined", *mined),
                    },
                );
                if let Some((_, c)) = &self.clear {
                    st.set("areaClear", c.status(now));
                }
                st
            }
            "combat.configure"=>self.combat.configure(a.s("mode"),a.s("style")).unwrap_or_else(|m|err("invalid_arguments",m)),
            "combat.get_consent" => {
                let player = a.s("player").unwrap_or("");
                let target=if let Some(id)=a.s("uuid"){TargetSpec::Entity(id.into())}else{TargetSpec::Player(player.into())};
                let auth=self.authorize_target(&target,s);
                Json::obj()
                    .with("player", player)
                    .with("targetTrusted", auth.target_trusted)
                    .with("consentRequired", auth.consent_required)
                    .with("consentGranted", auth.consent_granted)
                    .with("permittedByTrust", auth.permitted_by_trust)
                    .with("instruction", auth.instruction)
                    .with("grants", self.consent.remaining_seconds(now).into_iter().map(|(k, v)| Json::obj().with("player", k).with("seconds", v)).collect::<Vec<_>>())
            }
            "combat.start" | "combat.start_entity" | "combat.engage" => self.combat_start(tool, a, s),
            "combat.stop" => {
                let cancel = a.b("cancelContinuous").unwrap_or(false);
                self.combat.stop(cancel, a.s("reason").unwrap_or("combat.stop"));
                self.combat.status_json()
            }
            "combat.guard" => {
                let p = a.s("player").unwrap_or("").to_string();
                if !self.trust.trusted(Some(&p), None) {
                    return err("untrusted_ward", "Guard mode protects trusted players only");
                }
                self.combat.guard = Some(GuardOrder { ward: p.clone() });
                Json::obj().with("guarding", p)
            }
            "combat.self_defense" => {
                self.combat.self_defense = a.b("enabled").unwrap_or(true);
                Json::obj().with("selfDefense", self.combat.self_defense)
            }
            "combat.get_status" => {
                let mut status = self.combat.status_json();
                // Passive End diagnostics from the same client snapshot. The
                // scorer joins multipart IDs to the separately observed boss.
                if s.integrated && s.dimension == "minecraft:the_end" {
                    let eye = s.eye();
                    let parts = s.entities.iter()
                        .filter(|e| !e.is_player && e.short_kind() == "ender_dragon"
                            && e.pos.is_finite() && e.width > 0. && e.height > 0.)
                        .take(9)
                        .map(|e| Json::obj().with("id", e.id).with("pos", e.pos.arr())
                            .with("width", e.width).with("height", e.height)
                            .with("distance", e.aabb().distance_sqr(eye).sqrt()))
                        .collect::<Vec<_>>();
                    let picked = match &s.crosshair {
                        Some(crate::snapshot::Crosshair::Entity { id }) => Some(*id),
                        _ => None,
                    };
                    status.set("dragonContact", Json::obj().with("tick", s.tick)
                        .with("phase", s.dragon_phase).with("parts", parts)
                        .with("reach", if s.entity_reach > 0. { s.entity_reach } else { 3. })
                        .with("eye", eye.arr()).with("crosshairId", picked)
                        .with("held", s.held().map(|it| it.short()))
                        .with("strength", s.attack_strength).with("usingItem", s.using_item));
                }
                status
            }
            "inventory.survival_readiness" => readiness(s, &Requirements::from_json(a.get("requirements").unwrap_or(a))),
            "inventory.organize_survival" => {
                let ops = organize_plan(s);
                let n = ops.len();
                self.pending_inventory.extend(ops);
                Json::obj().with("queued", n).with("instruction", "Moves are applied over the next ticks; call inventory.survival_readiness to confirm.")
            }
            "inventory.select" => {
                let idx = if let Some(slot) = a.i("slot") {
                    if !(0..=8).contains(&slot) {
                        return err("invalid_arguments", "slot 0-8");
                    }
                    slot as usize
                } else if let Some(item) = a.s("item") {
                    let id = inventory::normalize(item);
                    match inventory::find(s, |i| inventory::normalize(&i.id) == id) {
                        Some(i) => i,
                        None => return err("not_found", format!("No {id} in the inventory")),
                    }
                } else {
                    return err("invalid_arguments", "slot or item");
                };
                let (sel, ops) = inventory::hold(s, idx, inventory::staging_slot(s));
                self.pending_inventory.extend(ops);
                if let Some(sel) = sel {
                    self.pending_select = Some(sel);
                }
                Json::obj().with("selected", sel.map(|v| v as i64).unwrap_or(s.selected as i64))
            }
            "player.eat" => {
                if s.food >= 20 && !s.creative {
                    return Json::obj().with("ate", false).with("reason", "food bar is full");
                }
                let best = (0..s.inventory.len()).filter_map(|i| s.item(i).filter(|it|it.short()!="chicken").and_then(|it| inventory::food_value(&it.id).map(|(n, _)| (i, n)))).max_by_key(|(_, n)| *n);
                let Some((i, _)) = best else { return err("no_food", "No food in the inventory") };
                self.begin_meal(s, i);
                Json::obj().with("eating", s.item(i).map(|it| it.id.clone()))
            }
            "player.look" => {
                let (yaw, pitch) = if let (Some(x), Some(y), Some(z)) = (a.f("x"), a.f("y"), a.f("z")) {
                    crate::geom::look_angles(s.eye(), Vec3::new(x, y, z))
                } else {
                    (a.f("yaw").unwrap_or(s.yaw as f64) as f32, a.f("pitch").unwrap_or(s.pitch as f64) as f32)
                };
                self.pending_look = Some((yaw, pitch));
                Json::obj().with("yaw", yaw as f64).with("pitch", pitch as f64)
            }
            "player.respawn" => {
                self.pending_respawn = true;
                Json::obj().with("respawn", s.dead)
            }
            "chat.send" => {
                let m = a.s("message").unwrap_or("").trim().to_string();
                if m.is_empty() || m.len() > 256 {
                    return err("invalid_arguments", "message: 1-256 characters");
                }
                match a.s("replyTo") {
                    Some(to) => self.chat.reply(Some(to), true, &m),
                    None => self.pending_chat.push_back(m),
                }
                Json::obj().with("queued", true)
            }
            "world.inspect_movement" => {
                let r = a.i("radius").unwrap_or(2).clamp(1, 4) as i32;
                let f = s.feet();
                let mut out = Vec::new();
                for dy in -2..=3 {
                    for dz in -r..=r {
                        for dx in -r..=r {
                            let p = f.offset(dx, dy, dz);
                            let Some(b) = world.block(p) else { continue };
                            if b.is_air() {
                                continue;
                            }
                            out.push(Json::obj().with("pos", p.arr()).with("block", b.id.as_str()).with("passable", b.passable()).with("standable", b.standable()).with("dangerous", b.dangerous));
                        }
                    }
                }
                Json::obj().with("feet", f.arr()).with("onGround", s.on_ground).with("blocks", out)
            }
            _ => {
                if let Some(r)=self.extra_tool(tool,a,s,world){return r;}
                if let Some(r)=crate::observations::query(tool,a,s,world,&self.events){return r;}
                let mut r = discovery::discover(&catalog(), &Json::obj().with("name", tool).with("compact", true));
                r.set("error", "unknown_tool");
                r.set("requested", tool);
                r
            }
        }
    }

    fn combat_start(&mut self, tool: &str, a: &Json, s: &Snapshot) -> Json {
        let now = s.millis;
        let target = if tool == "combat.start_entity" || (tool == "combat.engage" && a.s("uuid").is_some()) {
            match a.s("uuid") {
                Some(u) if !u.trim().is_empty() => TargetSpec::Entity(if u.len()==36 {u.replace('-',"")}else{u.to_string()}),
                _ => return err("invalid_arguments", "uuid is required"),
            }
        } else {
            match a.s("player") {
                Some(p) if !p.is_empty() => TargetSpec::Player(p.to_string()),
                _ => return err("invalid_arguments", "player is required"),
            }
        };
        let auth=self.authorize_target(&target,s);
        if !auth.permitted_by_trust {
            return err(if auth.consent_required {"consent_required"} else {"invalid_target"},auth.instruction).with("instruction",auth.instruction);
        }
        if tool == "combat.engage" {
            if let Some(req) = a.get("requirements") {
                let r = readiness(s, &Requirements::from_json(req));
                if r.b("ready") == Some(false) {
                    return Json::obj().with("error", "not_ready").with("readiness", r);
                }
            }
        }
        let request_id = a.s("requestId").map(str::to_string);
        if let (Some(id), Some(o)) = (&request_id, &self.combat.order) {
            if o.request_id.as_deref() == Some(id) {
                return self.combat.status_json().with("duplicate", true);
            }
        }
        if a.get("mode").is_some() || a.get("style").is_some() {
            if let Err(m)=self.combat.configure(a.s("mode"),a.s("style")){return err("invalid_arguments",m);}
        }
        let order = CombatOrder {
            request_id,
            target: target.clone(),
            continuous: a.b("continuous").unwrap_or(false),
            started_ms: now,
            deadline_ms: a.f("seconds").map(|v| now + (v.clamp(1.0, 86_400.0) * 1000.0) as u64),
            rounds: 0,
            kills: 0,
            allow_aerial: a.b("allowAerial").unwrap_or(true),
        };
        self.combat.start(order);
        let cursor = self.event("combat_started", Json::obj().with("target", target.to_json()));
        self.combat.status_json().with("afterEventId", cursor.saturating_sub(1)).with("epoch", self.events.epoch.as_str())
    }

    fn job_start(&mut self, a: &Json, s: &Snapshot,world:&dyn BlockView) -> Json {
        let tool = a.s("tool").unwrap_or("");
        let args = a.get("arguments").cloned().unwrap_or(Json::obj());
        let request_id = a.s("requestId").unwrap_or("");
        if tool != "baritone.clear_area" {
            return self.start_work(tool,&args,request_id,s,world);
        }
        let (Some(from), Some(to)) = (corner(&args, "from"), corner(&args, "to")) else {
            return err("invalid_arguments", "from and to: {x,y,z}");
        };
        match self.jobs.start(s.millis, tool, request_id, args.clone()) {
            Err((code, m)) => err(&code, m),
            Ok((job, false)) => job.to_json(false).with("duplicate", true),
            Ok((job, true)) => match ClearArea::start(s, from, to, args.f("timeoutSeconds").unwrap_or(1800.0).clamp(10.0, 86_400.0) as u64) {
                Ok(c) => {
                    self.nav.stop();
                    self.nav_task = None;
                    self.flight=None;
                self.clear = Some((job.id.clone(), c));
                    self.event("job_started", Json::obj().with("id", job.id.as_str()).with("tool", tool));
                    job.to_json(false)
                }
                Err(m) => {
                    self.jobs.finish(&job.id, JobState::Failed, err("invalid_arguments", m.clone()));
                    err("invalid_arguments", m)
                }
            },
        }
    }

    pub fn stop_all(&mut self, reason: &str) {
        self.ghast_track = None;
        self.ghast_ledge = None;
        self.nav.stop();
        self.nav_task = None;
        self.flight=None;
        self.pending_select=None;
        self.pending_look=None;
        self.pending_respawn=false;
        if let Some(s)=self.last.clone(){self.end_campaign(reason,&s);self.end_mission(reason,&s);self.cancel_work(&s,reason);}
        self.extra.cancel();
        self.combat.stop_all(reason);
        let now = self.now();
        if let Some((jid, mut c)) = self.clear.take() {
            c.cancel(now, reason);
            self.jobs.finish(&jid, JobState::Cancelled, c.finished.clone().unwrap_or(Json::Null));
        }
        self.watches.clear();
        self.pending_inventory.clear();
        self.packing = Default::default();
        self.eating = None;
        self.event("stopped", Json::obj().with("reason", reason));
    }

    pub fn state_json(&self, s: &Snapshot, entities: bool) -> Json {
        let inv: Vec<Json> = s
            .inventory
            .iter()
            .enumerate()
            .filter_map(|(i, it)| it.as_ref().map(|it| Json::obj().with("slot", i).with("item", it.id.as_str()).with("count", it.count)))
            .collect();
        let mut j = Json::obj()
            .with("instance", self.instance.as_str())
            .with("inWorld", s.in_world)
            .with("screen", s.screen.clone())
            .with("dimension", s.dimension.as_str())
            .with("player", s.player_name.as_str())
            .with("position", s.pos.arr())
            .with("block", s.feet().arr())
            .with("tick", s.tick)
            .with("yaw", s.yaw as f64)
            .with("pitch", s.pitch as f64)
            .with("usingItem", s.using_item)
            .with("blocking", s.blocking)
            .with("onGround", s.on_ground)
            .with("inWater", s.in_water)
            .with("eyeInWater", s.eye_in_water)
            .with("health", s.health as f64)
            .with("maxHealth", s.max_health as f64)
            .with("food", s.food)
            .with("saturation", s.saturation as f64)
            .with("air", s.air)
            .with("dead", s.dead)
            .with("creative", s.creative)
            .with("selected", s.selected)
            .with("inventory", inv)
            .with("navigation", self.nav.status().s("state").unwrap_or("idle"))
            .with("combat", self.combat.state)
            .with("survival", self.reflexes.active.map(|h| h.name()))
            .with("job", self.jobs.running().map(|j| j.to_json(true)))
            .with("cursor", self.events.cursor());
        if entities {
            let mut list: Vec<&crate::snapshot::EntityInfo> = s.entities.iter().collect();
            list.sort_by(|a, b| a.pos.distance_sqr(s.pos).partial_cmp(&b.pos.distance_sqr(s.pos)).unwrap());
            j.set("entities", list.into_iter().take(24).map(|e| e.to_json(s.pos)).collect::<Vec<_>>());
        }
        j
    }

    // ---------------------------------------------------------------- tick

    fn idle_inventory(&self, s: &Snapshot) -> bool {
        s.in_world && s.integrated && !s.dead && !s.creative && s.sleeping_head.is_none()
            && s.screen_open && s.screen.as_deref() == Some("inventory") && !s.inventory_pending
            && s.menu.as_ref().is_some_and(|m| m.kind == "inventory" && m.carried.is_none()
                && m.slots.get(..5).is_some_and(|slots| slots.iter().all(Option::is_none)))
            && self.campaign.as_ref().is_some_and(|c| c.retrying_fresh_credits())
            && !self.extra.paused && !self.extra.busy() && self.nav_task.is_none()
            && self.mission.is_none() && !self.workshop.busy() && self.jobs.running().is_none()
            && self.pending_inventory.is_empty() && self.pending_select.is_none()
            && self.pending_look.is_none() && self.combat.order.is_none() && self.eating.is_none()
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
    }

    /// One client tick. The adapter applies the returned controls (an inactive result means
    /// "leave the player's inputs alone").
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        let mut input = self.tick_input(s, world);
        self.combat.cancel_preempted_bow(s, &mut input);
        input
    }

    fn tick_input(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        self.combat.observe_exposure(s);
        self.last = Some(s.clone());
        self.campaign_tick(s,world);
        // An unattended survival client can be left in its own inventory
        // after the last queued click. Normal campaign replans wait for a
        // closed screen, so recover here before ordinary control arbitration.
        if self.idle_inventory(s) {
            let since = *self.idle_grid_since.get_or_insert(s.tick);
            if s.tick.saturating_sub(since) >= 30 {
                self.idle_grid_since = None;
                self.event("campaign_idle_inventory_closed", Json::obj().with("tick",s.tick));
                return Controls { actions: vec![crate::snapshot::Action::CloseScreen],
                    active: true, ..Controls::idle() };
            }
        } else {
            self.idle_grid_since = None;
        }
        let now = s.millis;
        if self.mission.as_ref().is_some_and(|m|m.expired(s)) { self.end_mission("timeout",s); }
        if s.in_world != self.was_in_world {
            if !s.in_world {self.stop_all("world_left");self.workshop=Workshop::default();self.consent.clear();}
            self.was_in_world = s.in_world;
            self.event(if s.in_world { "world_joined" } else { "world_left" }, Json::obj().with("dimension", s.dimension.as_str()));
        }
        if !s.in_world {
            return Controls::idle();
        }
        if s.dead != self.was_dead {
            self.was_dead = s.dead;
            if s.dead {
                if self.campaign.is_none(){ self.stop_all("death"); }
                self.event("danger_died", Json::obj().with("position", s.pos.arr()));
            }
        }
        // Watches.
        let mut fired = Vec::new();
        self.watches.retain(|w| match evaluate(s, world, &self.events, &w.conditions) {
            Ok(r) if r.b("passed") == Some(true) => {
                fired.push(("condition_met", w.id.clone(), r));
                false
            }
            _ if now >= w.deadline_ms => {
                fired.push(("condition_timeout", w.id.clone(), Json::Null));
                false
            }
            _ => true,
        });
        for (kind, id, r) in fired {
            self.event(kind, Json::obj().with("id", id).with("evidence", r));
        }

        // Sleep is a server-confirmed state. A pending route or queued
        // interact must not wake the player or repeat the bed click.
        if self.campaign.is_some() && s.sleeping_head.is_some() && !s.dead {
            return Controls::idle();
        }

        // A menu blocks defense. Flush stale queued inputs before the adapter
        // closes it, even if another controller would normally win arbitration.
        // On the closing acknowledgment, defend on this very observation.
        self.workshop.observe_threat(s, world);
        if !s.dead && self.workshop.emergency(s) {
            self.pending_inventory.clear();
            self.pending_select = None;
            self.pending_look = None;
            self.note_workshop_damage(s);
            let close = self.work_tick(s, world);
            if self.workshop.busy() || s.screen_open || s.menu.is_some() {
                return close;
            }
        }
        let mut c = self.arbitrate(s, world);

        // Queued one-shot actions ride along with whatever drives the player.
        // One-shot plans must be submitted together. The adapter paces clicks
        // across the open-menu and inventory synchronization ticks.
        if c.inventory.is_empty() && !self.pending_inventory.is_empty() && self.reflexes.active.is_none() {
            c.inventory.extend(self.pending_inventory.drain(..));
            c.active = true;
        }
        if c.inventory.is_empty() && let Some(sel) = self.pending_select.take() {
            c.select.get_or_insert(sel);
            c.active = true;
        }
        if let Some((yaw, pitch)) = self.pending_look.take() {
            c.yaw.get_or_insert(yaw);
            c.pitch.get_or_insert(pitch);
            c.active = true;
        }
        if std::mem::take(&mut self.pending_respawn) && s.dead {
            c.respawn = true;
            c.active = true;
        }
        if let Some(line) = self.pending_chat.pop_front().or_else(|| self.chat.next_line(now)) {
            c.chat.push(line);
            c.active = true;
        }
        // A distant blaze can keep firing while the campaign waits for
        // an observation. Do not take a tick from movement, eating, work,
        // a scheduled interaction or any other queued action.
        if !c.active && self.campaign.is_some() && self.nav_task.is_none()
            && !self.extra.paused && !self.extra.busy() && self.eating.is_none()
            && !self.workshop.busy() && self.reflexes.active.is_none()
        {
            self.combat.idle_blaze_guard(s, world, &mut c);
        }
        c
    }

    fn arbitrate(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        let now = s.millis;
        // Death evidence may be visible for just one tick while a reflex or
        // mission escape owns input. Record it without delaying that controller.
        if self.combat.observe_outcome(s) {
            for (kind, data) in std::mem::take(&mut self.combat.events) {
                self.event(&kind, data);
            }
        }
        // 1. Survival reflexes.
        let previous_refills = self.reflexes.refills;
        let reflex = if s.dead { None } else { self.reflexes.tick(s, world) };
        for (kind, data) in std::mem::take(&mut self.reflexes.events) {
            self.event(&kind, data);
        }
        if self.reflexes.refills > previous_refills {
            // An episode ended: count air refills against the work face (fleet air-loop guard).
            if let Some((_, c)) = &mut self.clear {
                if c.air_refilled(s) {
                    let st = c.status(now);
                    self.event("area_clear_air_loop", st);
                }
            }
        }
        // A large fireball can arrive during a campaign wait or while
        // burning. Only an otherwise empty dry burn may yield a reflex tick.
        if (reflex.is_none() || self.reflexes.active == Some(crate::reflex::Hazard::Fire)
            && reflex.as_ref().is_some_and(ghast::dry_wait))
            && let Some(c) = self.ghast_defense(s, world)
        {
            return c;
        }
        if let Some(mut c) = reflex {
            // Dry burning in the Nether can otherwise own every tick until
            // the next volley. Do not override an actual extinguish or exit.
            if self.reflexes.active == Some(crate::reflex::Hazard::Fire)
                && !self.extra.paused && self.pending_select.is_none()
            {
                self.combat.cover_dry_burn(s, world, &mut c);
            }
            return c;
        }
        if s.dead {
            return Controls::idle();
        }
        // Re-resolve the target on arrival and after revocation or expiry.
        if let Some(target)=self.combat.order.as_ref().map(|o|o.target.clone()) {
            if !self.authorize_target(&target,s).permitted_by_trust {
                self.combat.stop(true,"consent_required");
                self.event("combat_consent_lost",target.to_json());
            }
        }
        let escape = self.mission_escape(s, world);
        // A draw may begin during a bite, or an arrow may arrive after
        // the shooter disappears. Preserve the actual food receipt and
        // keep the same job across the escape. Never convert a pending
        // meal into a stationary Use while an archer has a shot.
        let pending_bite = self.eating.is_some_and(|(_, before, _)| s.food <= before)
            && (self.mission.is_some() || self.campaign.is_some())
            && self.mission.as_ref().is_none_or(|m| !m.expired(s))
            && self.combat.order.is_none() && self.combat.guard.is_none()
            && !self.extra.paused && !s.screen_open && s.menu.is_none();
        let exposed = pending_bite && Combat::exposed_to_bow(s, world);
        if pending_bite && (escape.is_some() || exposed)
            && let Some((since, before, _)) = self.eating.as_mut()
        {
            // Sprinting may lower hunger during a long escape. Time
            // spent dodging is not time spent attempting to eat.
            *since = now;
            *before = s.food;
        }
        if let Some(mut c) = escape {
            if exposed { self.combat.release_meal(s, &mut c); }
            return c;
        }
        if exposed {
            // No viable escape path, or an incoming projectile without
            // a visible shooter. The normal shield rules still apply.
            let mut c = Controls { active: true, ..Controls::idle() };
            self.combat.guard_retreat(s, world, &mut c);
            self.combat.release_meal(s, &mut c);
            if c.use_hold || c.select.is_some() || (s.using_item && !s.blocking) {
                return c;
            }
        }
        // 2. Combat.
        let combat = self.combat.tick(s, world, &TrustView(&self.trust));
        for (kind, data) in std::mem::take(&mut self.combat.events) {
            self.event(&kind, data);
        }
        if let Some(mut c) = combat {
            self.swim_from_pack(s, world, &mut c);
            if exposed { self.combat.release_meal(s, &mut c); }
            return c;
        }
        if exposed { return Controls::idle(); }
        // 3. Eating.
        if let Some((since, food, slot)) = self.eating {
            if s.food > food || now.saturating_sub(since) > 6000 {
                self.eating = None;
                if let Some(id)=self.eat_job.take(){self.finish_work(&id,s.food>food,Json::obj().with("ate",s.food>food).with("food",s.food));}
                self.event(if s.food > food { "ate" } else { "eat_failed" }, Json::obj().with("food", s.food));
                // Hunger may update one feed before the consumed stack. Let
                // the mission recheck its travel reserve on the next frame.
                if s.food > food && self.mission.is_some() {
                    return Controls::idle();
                }
            } else if s.blocking {
                // Release the offhand before reselecting the interrupted food.
                return Controls { active: true, ..Controls::idle() };
            } else if slot.is_some_and(|i| i != s.selected) {
                return Controls { select: slot, active: true, ..Controls::idle() };
            } else if !s.item(s.selected as usize).is_some_and(|it| inventory::food_value(&it.id).is_some())
                && !self.holding_emergency_ration(s) {
                // Wait for the staged inventory swap before using the main hand.
                return Controls { active: true, ..Controls::idle() };
            } else {
                // After smelting, use on the same crosshair opens the furnace again.
                // Aim above the work surface for one tick before pressing use.
                if s.pitch > -55.0 && !s.using_item {
                    return Controls { pitch:Some(-65.0),active:true,..Controls::idle() };
                }
                return Controls { pitch:Some(-65.0),use_hold: true, active: true, ..Controls::idle() };
            }
        }
        if self.workshop.busy(){return self.work_tick(s,world);}
        if self.extra.paused {return Controls::idle();}
        if let Some(c)=self.extra_tick(s,world){return c;}
        if let Some(f)=&mut self.flight {
            if !f.finished() {
                let c=f.tick(s,world);
                if f.finished(){let status=f.status();self.event("flight_ended",status);}
                return c;
            }
        }
        // 4. Detached job: area clearing.
        if let Some((jid, area)) = &mut self.clear {
            let ctl = area.tick(s, world, false);
            if let Some(result) = area.finished.clone() {
                let jid = jid.clone();
                self.clear = None;
                let ok = result.b("completed") == Some(true);
                self.jobs.finish(&jid, if ok { JobState::Completed } else { JobState::Failed }, result.clone());
                let phase = result.s("phase").unwrap_or("failed").to_string();
                self.event(&format!("area_clear_{phase}"), result.clone());
                self.event(if ok { "job_completed" } else { "job_failed" }, Json::obj().with("id", jid).with("result", result));
            } else if let Some(c) = ctl {
                return c;
            } else {
                return Controls::idle();
            }
        }
        if self.mission.is_some() {
            if let Some(c) = self.mission_tick(s,world) { return c; }
            if self.eating.is_some() || self.workshop.busy(){return Controls::idle();}
        }
        if self.campaign.is_none() && self.mission.is_none() && self.nav_task.is_none() && self.combat.order.is_none() {
            if let Some(c)=self.module_tick(s,world){return c;}
        }
        if let Some(c) = self.campaign.as_mut().and_then(|c| c.gold_controls(s,world)) {
            return c;
        }
        // 5. Navigation tasks.
        self.navigate(s, world)
    }

    fn navigate(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        let now = s.millis;
        match self.nav_task.clone() {
            None => Controls::idle(),
            Some(NavTask::Goto) => {
                let mut c = self.nav.tick(s, world);
                // Only pure walking turns. Never alter a mining face, bridge
                // aim, queued look, combat input or survival reflex.
                if self.campaign.is_some() && self.pending_look.is_none()
                    && self.nav.moves.get(self.nav.index).is_some_and(|m| m.place.is_none() && m.breaks.is_empty())
                {
                    crate::endgame::avoid_traversal_gaze(s, world, &mut c);
                }
                match &self.nav.state {
                    NavState::Arrived => {
                        self.nav_task = None;
                        self.event("navigation_arrived", Json::obj().with("position", s.feet().arr()));
                    }
                    NavState::Failed(why) => {
                        let why = why.clone();
                        self.nav_task = None;
                        self.event("navigation_failed", Json::obj().with("reason", why));
                    }
                    _ => {}
                }
                c
            }
            Some(NavTask::Follow { player, distance, last_goal }) => {
                let Some(e) = s.player_named(&player) else {
                    self.nav.stop();
                    return Controls::idle();
                };
                let target = e.pos.block();
                if e.pos.distance(s.pos) <= distance + 0.5 {
                    self.nav.stop();
                    let (yaw, pitch) = crate::geom::look_angles(s.eye(), e.eye());
                    return Controls { yaw: Some(yaw), pitch: Some(pitch), active: true, ..Controls::idle() };
                }
                if last_goal.is_none_or(|g| g.dist_sqr(target) > 4) || !self.nav.active() {
                    self.nav.start(Goal::Near { pos: target, radius: distance }, NavSettings { max_nodes: 20_000, ..NavSettings::default() });
                    self.nav_task = Some(NavTask::Follow { player, distance, last_goal: Some(target) });
                }
                self.nav.tick(s, world)
            }
            Some(NavTask::Mine { blocks, quantity, mut mined, target, mut mined_at, collecting }) => {
                if let Some(t) = target {
                    let Some(b) = world.block(t) else {
                        self.nav.stop();
                        self.nav_task = None;
                        self.event("mine_failed", Json::obj().with("reason", "target unloaded").with("mined", mined));
                        return Controls::idle();
                    };
                    if !blocks.iter().any(|id| id.strip_prefix("minecraft:").unwrap_or(id) == b.id) {
                        if !b.is_air() {
                            return self.reject_mine_target(t, "source changed");
                        }
                        mined += 1;
                        self.mining.reset_progress();
                        mined_at.push(t);
                        if mined_at.len() > 64 {
                            mined_at.remove(0);
                        }
                        self.event("block_mined", Json::obj().with("pos", t.arr()).with("mined", mined));
                        self.nav_task = Some(NavTask::Mine { blocks, quantity, mined, target: None, mined_at, collecting: None });
                        self.nav.stop();
                        return Controls::idle();
                    }
                    if let Some(mission) = &mut self.mission {
                        mission.observe_prior_drops(s, t);
                    }
                    return self.mine_block(s, world, t);
                }
                // Between targets and before finishing, pick up the drops of the blocks it broke,
                // as Baritone's mine process does: walk onto each item entity lying within 4
                // blocks of a mined block. Drops spawn a tick or two after the break, so the last
                // check waits 600 ms; collecting gives up after 15 s.
                let finishing = mined >= quantity;
                let (since, walking_to) = collecting.unwrap_or((now, None));
                // Keep the spawn grace and all newly observed drops. Only
                // a pinned, verified gain can exclude a pre-break pile.
                let ignore = self.mission.as_ref().filter(|_| finishing && quantity == 1)
                    .map_or(&[][..], |m| m.verified_prior_drops(s, world, &self.events, &mined_at));
                let drop = nearest_drop(s, &mined_at, ignore);
                let gave_up = now.saturating_sub(since) > 15_000;
                if let Some(d) = drop.filter(|_| !gave_up) {
                    // The item cell can be too low to stand in (a log under a
                    // canopy). Approach an open neighbor within pickup range.
                    let goal = pickup_position(world, d.pos);
                    let failed = walking_to == Some(goal) && matches!(self.nav.state, NavState::Failed(_));
                    if failed {
                        // Check failure before starting the same impossible route
                        // again. The child mission still verifies the actual drop.
                        self.nav.stop();
                        mined_at.retain(|m| m.center().distance(d.pos) > 4.0);
                        self.nav_task = Some(NavTask::Mine { blocks, quantity, mined, target: None, mined_at, collecting: Some((since, None)) });
                        return Controls::idle();
                    }
                    self.nav_task = Some(NavTask::Mine { blocks, quantity, mined, target: None, mined_at, collecting: Some((since, Some(goal))) });
                    if goal == s.feet() && s.on_ground {
                        self.nav.stop();
                        return mining::close_pickup(s, world, d.pos);
                    }
                    if walking_to != Some(goal) || !self.nav.active() {
                        self.nav.start(Goal::Block(goal), NavSettings {allow_break:false,allow_place:false,allow_water:false,allow_parkour:false,max_fall:1,..Default::default()});
                    }
                    return self.nav.tick(s, world);
                }
                if finishing {
                    if !gave_up && now.saturating_sub(since) < 600 {
                        self.nav.stop();
                        self.nav_task = Some(NavTask::Mine { blocks, quantity, mined, target: None, mined_at, collecting: Some((since, None)) });
                        return Controls::idle();
                    }
                    self.nav_task = None;
                    self.nav.stop();
                    let left = s.entities.iter().filter(|e| is_drop_near(e, &mined_at)).count();
                    self.event("mine_completed", Json::obj().with("mined", mined).with("dropsLeft", left as u64));
                    return Controls::idle();
                }
                if gave_up {
                    mined_at.clear();
                }
                match self.mining.nearest(world, s.feet(), &blocks) {
                    Some(p) => {
                        self.nav.start(Goal::GetTo(p), self.mining.settings.clone());
                        self.nav_task = Some(NavTask::Mine { blocks, quantity, mined, target: Some(p), mined_at, collecting: None });
                        self.mine_block(s, world, p)
                    }
                    None => {
                        self.nav_task = None;
                        self.event("mine_failed", Json::obj().with("reason", "no matching block in the loaded area").with("mined", mined).with("at", iso(now)));
                        Controls::idle()
                    }
                }
            }
        }
    }
}

fn pickup_position(world:&dyn BlockView, drop:Vec3)->BlockPos {
    let p=drop.block();
    let mut candidates=Vec::new();
    for dx in -1..=1 {
        for dz in -1..=1 {
            let q=p.offset(dx,0,dz);
            let offset=q.bottom_center().sub(drop);
            if offset.x.abs()<=1.5 && offset.z.abs()<=1.5
                && world.block(q.down()).is_some_and(|b|b.standable())
                && [q,q.up()].iter().all(|cell|world.block(*cell).is_some_and(|b|b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None)) {
                candidates.push(q);
            }
        }
    }
    candidates.into_iter().min_by(|a,b|a.bottom_center().distance_sqr(drop).total_cmp(&b.bottom_center().distance_sqr(drop))).unwrap_or(p)
}

/// A dropped item entity lying within 4 blocks of one of `mined_at`.
fn is_drop_near(e: &crate::snapshot::EntityInfo, mined_at: &[BlockPos]) -> bool {
    e.alive && e.kind == "minecraft:item" && mined_at.iter().any(|m| m.center().distance(e.pos) <= 4.0)
}

/// The nearest drop of the mined blocks within 24 blocks of the player.
fn nearest_drop<'a>(s: &'a Snapshot, mined_at: &[BlockPos], ignore: &[i32]) -> Option<&'a crate::snapshot::EntityInfo> {
    s.entities
        .iter()
        .filter(|e| is_drop_near(e, mined_at) && e.pos.distance(s.pos) <= 24.0 && !ignore.contains(&e.id))
        .min_by(|a, b| a.pos.distance(s.pos).total_cmp(&b.pos.distance(s.pos)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn brain() -> Brain {
        let mut b = Brain::new("test", "epoch-1".into());
        b.trust.trusted_usernames = vec!["Owner".into()];
        b
    }

    #[test]
    fn game_state_distinguishes_shield_warmup_from_observed_blocking() {
        let b = brain();
        let mut s = Snapshot::default();
        for (tick,using,blocking) in [(1,false,false),(2,true,false),(7,true,true)] {
            s.tick = tick;
            s.using_item = using;
            s.blocking = blocking;
            let row = b.state_json(&s, false);
            assert_eq!(row.i("tick"), Some(tick as i64));
            assert_eq!(row.b("usingItem"), Some(using));
            assert_eq!(row.b("blocking"), Some(blocking));
        }
    }

    #[test]
    fn combat_status_exposes_observed_dragon_boxes_only_in_local_end() {
        use crate::snapshot::{Crosshair, EntityInfo};
        let mut b = brain();
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0., 64., 0.));
        let mut s = sim.snapshot();
        s.eye_height = 1.62;
        s.crosshair = Some(Crosshair::Entity { id: 82 });
        s.entities = [(81, 1.), (82, 3.)].into_iter().map(|(id, size)| EntityInfo {
            id, kind: "minecraft:ender_dragon".into(), pos: Vec3::new(4., 65., 0.),
            width: size, height: size, ..Default::default()
        }).collect();
        for (local, dim) in [(true, "minecraft:overworld"), (false, "minecraft:the_end"),
                             (true, "minecraft:the_end")] {
            s.integrated = local;
            s.dimension = dim.into();
            let status = b.call("combat.get_status", &Json::obj(), &s, &sim.world);
            let contact = status.get("dragonContact");
            if !local || dim != "minecraft:the_end" {
                assert!(contact.is_none());
                continue;
            }
            let observed = contact.unwrap();
            assert_eq!(observed.i("crosshairId"), Some(82));
            let parts = observed.get("parts").unwrap().as_array().unwrap();
            assert_eq!(parts[0].f("distance"), Some(3.5));
            assert_eq!(parts[1].f("distance"), Some(2.5));
        }
    }

    #[test]
    fn survival_schemas_expose_settings_only_where_used() {
        let tools = catalog();
        for name in ["agent.campaign_start", "agent.mission", "agent.progression"] {
            let tool = tools.iter().find(|t| t.s("name") == Some(name)).unwrap();
            let props = tool.get("inputSchema").unwrap().get("properties").unwrap();
            let kind = |key: &str| props.get(key).and_then(|p| p.s("type"));
            for key in ["allowBreak", "allowPlace", "freshWorld", "fastStart", "speedcast",
                        "surveyLakes", "sightLimitedStronghold", "splitFurnace"] {
                assert_eq!(kind(key), Some("boolean"), "{name}.{key}");
            }
            let campaign = name == "agent.campaign_start";
            assert_eq!(kind("endBeds"), campaign.then_some("boolean"), "{name}");
            assert_eq!(kind("portalCamp"), campaign.then_some("boolean"), "{name}");
            assert_eq!(kind("suppliedBedCycle"), None);
            assert_eq!(kind("lakeSearchLegs"), campaign.then_some("integer"), "{name}");
            assert_eq!(kind("pinnedGather"), (!campaign).then_some("boolean"), "{name}");
            let executes = name != "agent.progression";
            for key in ["returnHome", "discardSurplus"] {
                assert_eq!(kind(key), executes.then_some("boolean"), "{name}.{key}");
            }
            assert_eq!(kind("retreatHealth"), executes.then_some("number"), "{name}");
        }
    }

    #[test]
    fn eating_selects_food_before_pressing_use() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.food = 12;
        sim.give(0, "minecraft:cobblestone", 4);
        sim.give(3, "minecraft:bread", 1);
        let mut b = brain();
        b.call("player.eat", &Json::obj(), &sim.snapshot(), &sim.world);
        let select = b.tick(&sim.snapshot(), &sim.world);
        assert_eq!(select.select, Some(3));
        assert!(!select.use_hold);
        sim.apply(&select);
        let aim=b.tick(&sim.snapshot(), &sim.world);
        assert!(!aim.use_hold && aim.pitch.is_some());
        sim.apply(&aim);
        assert!(b.tick(&sim.snapshot(), &sim.world).use_hold);
    }

    #[test]
    fn mission_rechecks_last_meal_after_hunger_updates_before_inventory() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "cooked_beef", 1);
        sim.give(1, "stone_pickaxe", 1);
        sim.give(2, "stick", 2);
        sim.give(3, "crafting_table", 1);
        sim.food = 14;
        let mut b = brain();
        let args = Json::obj().with("goal", "dragon").with("freshWorld", true)
            .with("pinnedGather", true).with("allowBreak", true).with("surveyLakes", false);
        b.call("agent.mission", &args, &sim.snapshot(), &sim.world);
        b.tick(&sim.snapshot(), &sim.world);
        assert!(b.eating.is_some());

        // The meal is complete but the inventory still reports one steak.
        sim.tick += 35;
        sim.food = 20;
        assert_eq!(b.tick(&sim.snapshot(), &sim.world), Controls::idle());
        assert!(b.eating.is_none() && b.mission.is_some() && b.nav_task.is_none());

        sim.tick += 1;
        sim.inventory[0] = None;
        b.tick(&sim.snapshot(), &sim.world);
        let status = b.mission_status();
        assert_eq!(status.get("next").unwrap().s("kind"), Some("forage"), "{status}");
        assert_eq!(b.events.events.iter().filter(|e| e.kind == "ate").count(), 1);
    }

    #[test]
    fn mining_matches_exact_ids_and_never_counts_an_unload() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let target = BlockPos::new(3, 64, 0);
        sim.world.set(target, "minecraft:cobblestone");
        let mut b = brain();
        b.call("baritone.mine", &Json::obj().with("blocks", vec!["cobblestone"]), &sim.snapshot(), &sim.world);
        b.tick(&sim.snapshot(), &sim.world);
        assert!(matches!(b.nav_task, Some(NavTask::Mine { target: Some(t), .. }) if t == target));
        sim.world.limit = 2;
        b.tick(&sim.snapshot(), &sim.world);
        assert!(b.events.events.iter().any(|e| e.kind == "mine_failed"));
        assert!(!b.events.events.iter().any(|e| e.kind == "block_mined"));
    }

    #[test]
    fn catalog_and_discovery() {
        let cat = catalog();
        assert!(cat.len() >= 40);
        let r = discovery::discover(&cat, &Json::obj().with("search", "stop fighting").with("compact", true));
        let names: Vec<&str> = r.get("tools").unwrap().as_array().unwrap().iter().filter_map(|t| t.s("name")).collect();
        assert!(names.contains(&"combat.stop"), "{r}");
    }

    #[test]
    fn goto_walks_to_the_goal() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let mut b = brain();
        let s = sim.snapshot();
        let r = b.call("baritone.goto", &Json::obj().with("x", 8).with("y", 64).with("z", 3), &s, &sim.world);
        assert!(r.get("error").is_none(), "{r}");
        for _ in 0..400 {
            let s = sim.snapshot();
            let c = b.tick(&s, &sim.world);
            sim.apply(&c);
        }
        assert_eq!(sim.snapshot().feet(), BlockPos::new(8, 64, 3));
        let w = b.call("agent.wait", &Json::obj().with("after", 0).with("all", true), &sim.snapshot(), &sim.world);
        let kinds: Vec<&str> = w.get("events").unwrap().as_array().unwrap().iter().filter_map(|e| e.s("type")).collect();
        assert!(kinds.contains(&"navigation_arrived"), "{w}");
    }

    #[test]
    fn trusted_direct_command_runs_and_untrusted_is_ignored() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let mut b = brain();
        let s = sim.snapshot();
        b.tick(&s, &sim.world);
        let name = s.player_name.clone();
        let line = |who: &str, text: String| ChatLine { sender_uuid: Some(format!("uuid-{who}")), sender_name: Some(who.into()), text, system: false, whisper: false };
        b.on_chat(&line("Stranger", format!("!mineagent {name} baritone.goto x=5 y=64 z=0")), &sim.world);
        assert!(!b.nav.active());
        b.on_chat(&line("Owner", format!("!mineagent {name} baritone.goto x=5 y=64 z=0")), &sim.world);
        assert!(b.nav.active());
        // The reply is queued and goes out within a second.
        let mut sent = Vec::new();
        for _ in 0..30 {
            let s = sim.snapshot();
            let c = b.tick(&s, &sim.world);
            sent.extend(c.chat.clone());
            sim.apply(&c);
        }
        assert!(!sent.is_empty());
    }

    #[test]
    fn trusted_target_needs_their_own_consent() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let mut b = brain();
        let s = sim.snapshot();
        b.tick(&s, &sim.world);
        let r = b.call("combat.start", &Json::obj().with("player", "Owner"), &s, &sim.world);
        assert_eq!(r.s("error"), Some("consent_required"), "{r}");
        let line = ChatLine { sender_uuid: Some("uuid-owner".into()), sender_name: Some("Owner".into()), text: format!("!mineagent allow-combat {}", s.player_name), system: false, whisper: false };
        b.on_chat(&line, &sim.world);
        let r = b.call("combat.start", &Json::obj().with("player", "Owner"), &s, &sim.world);
        assert!(r.get("error").is_none(), "{r}");
        let r = b.call("combat.start", &Json::obj().with("player", "Stranger"), &s, &sim.world);
        assert!(r.get("error").is_none(), "untrusted targets need no consent: {r}");
    }

    #[test]
    fn job_request_ids_are_idempotent() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let mut b = brain();
        let s = sim.snapshot();
        b.tick(&s, &sim.world);
        let args = Json::obj().with("from", Json::obj().with("x", 3).with("y", 64).with("z", 0)).with("to", Json::obj().with("x", 3).with("y", 64).with("z", 0));
        let call = Json::obj().with("tool", "baritone.clear_area").with("requestId", "r1").with("arguments", args.clone());
        let a = b.call("agent.job_start", &call, &s, &sim.world);
        let again = b.call("agent.job_start", &call, &s, &sim.world);
        assert_eq!(a.s("id"), again.s("id"));
        assert_eq!(again.b("duplicate"), Some(true));
        let other = Json::obj().with("tool", "baritone.clear_area").with("requestId", "r2").with("arguments", args);
        assert_eq!(b.call("agent.job_start", &other, &s, &sim.world).s("error"), Some("job_busy"));
    }
}
