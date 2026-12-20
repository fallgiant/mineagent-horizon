//! Melee combat with vanilla inputs: exact-target orders (single or continuous), guard mode,
//! self-defense, shield and axe timing, critical hits, reach-aware aiming, adaptive pursuit
//! (direct footwork near the target, the navigator for distance, terrain and caves), totem
//! hysteresis and in-fight recovery. Trust and consent are checked before any order starts.

mod blaze;
mod creeper;
mod enderman;
mod footwork;
mod survival;
pub(crate) use survival::incoming;
pub mod policy;
mod tactics;
pub(crate) use tactics::dragon_bow::aim as blaze_aim;
use tactics::{Mode, Style, Tactics, clear_entity_ray, safe_step};

use crate::blocks::BlockView;
use crate::geom::{BlockPos, Vec3, look_angles, view_vector};
use crate::inventory;
use crate::json::Json;
use crate::path::Goal;
use crate::path::executor::{NavSettings, Navigator};
use crate::snapshot::{Controls, EntityInfo, InvOp, OFFHAND, Snapshot};
use policy::*;

#[derive(Clone, Debug, PartialEq)]
pub enum TargetSpec {
    Player(String),
    Entity(String),
}

// The adapter may omit the mob's equipped item. A known melee weapon
// rules out the ranged approach even for a skeleton.
fn archer(e: &EntityInfo) -> bool {
    !e.is_player && matches!(e.short_kind(), "skeleton" | "stray" | "bogged" | "pillager" | "parched")
        && e.main_hand.as_deref().is_none_or(|id| id.ends_with("bow") || id.ends_with("air"))
}

fn pursuit_settings(s: &Snapshot, player: bool) -> NavSettings {
    let nether = matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether");
    NavSettings {
        allow_break: false,
        allow_place: false,
        allow_parkour: !nether && player,
        max_fall: if nether { 1 } else { 3 },
        max_nodes: if player { 4000 } else { 900 },
        max_fruitless_replans: 2,
        ..Default::default()
    }
}

impl TargetSpec {
    pub fn matches(&self, e: &EntityInfo) -> bool {
        match self {
            TargetSpec::Player(name) => e.is_player && e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)),
            TargetSpec::Entity(uuid) => e.uuid.eq_ignore_ascii_case(uuid),
        }
    }
    pub fn to_json(&self) -> Json {
        match self {
            TargetSpec::Player(n) => Json::obj().with("player", n.as_str()),
            TargetSpec::Entity(u) => Json::obj().with("entity", u.as_str()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CombatOrder {
    pub request_id: Option<String>,
    pub target: TargetSpec,
    /// Explicit repeat order: survives deaths, reconnects and recovery until cancelled.
    pub continuous: bool,
    pub started_ms: u64,
    pub deadline_ms: Option<u64>,
    pub rounds: u32,
    pub kills: u32,
    pub allow_aerial: bool,
}

#[derive(Clone, Debug)]
pub struct GuardOrder {
    pub ward: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Crit {
    None,
    Rising { since: u64 },
}

// A network ID alone can be reused. Keep evidence only for an uninterrupted
// sighting of one living target during the current order.
struct Life {
    id: i32,
    uuid: String,
    kind: String,
    dimension: String,
    health: f32,
}

impl Life {
    fn matches(&self, s: &Snapshot, target: &EntityInfo) -> bool {
        self.id == target.id && self.uuid == target.uuid && self.kind == target.kind && self.dimension == s.dimension
    }
}

// The client HUD and single-player melee use different tickers. A full
// HUD reading on the first snapshot after a swap can still be the old
// hand. Time the new weapon from its first observed appearance, and leave
// two ticks of full HUD charge for the local melee counter to catch up.
#[derive(Default)]
struct MealCharge {
    hand: Option<String>,
    switched: Option<(u64, u64)>,
    full: Option<u64>,
}

impl MealCharge {
    fn ready(&mut self, s: &Snapshot) -> bool {
        let held = s.held().map_or("minecraft:air", |i| i.id.as_str());
        if self.hand.as_deref() != Some(held) {
            if self.hand.is_some() {
                self.switched = Some((s.tick, s.millis));
            }
            self.hand = Some(held.to_owned());
            self.full = None;
        }
        if s.attack_strength != 1. || !s.attack_delay.is_finite() {
            self.full = None;
            return false;
        }
        let since = *self.full.get_or_insert(s.tick);
        s.tick.saturating_sub(since) >= 2 && self.switched.is_none_or(|(tick, ms)| {
            let ticks = (20. / inventory::attack_speed(held)).max(s.attack_delay as f64).ceil() as u64;
            s.tick.saturating_sub(tick) >= ticks && s.millis.saturating_sub(ms) >= ticks.saturating_mul(50)
        })
    }
}

pub struct Combat {
    pub order: Option<CombatOrder>,
    /// A paused round (`combat.stop({})`) keeps a continuous order for later.
    pub paused: bool,
    pub guard: Option<GuardOrder>,
    pub self_defense: bool,
    pub shield_enabled: bool,
    defense: Option<(i32, u64)>,
    survival: survival::Defense,
    cadence: AttackCadence,
    meal_charge: MealCharge,
    weapons: ShieldWeaponCycle,
    totem: TotemPolicy,
    crit: Crit,
    lowered_at: u64,
    was_blocking: bool,
    sword_probe: Option<(u64, Option<f32>)>,
    pub attacks: u64,
    pub crits: u64,
    pub target_id: Option<i32>,
    target_last_seen: Option<(u64, Vec3)>,
    life: Option<Life>,
    pub state: &'static str,
    pub movement: &'static str,
    pub events: Vec<(String, Json)>,
    nav: Navigator,
    nav_goal_at: Option<(u64, BlockPos)>,
    volley: blaze::Volley,
    blast: creeper::Watch,
    cover: enderman::Cover,
    motion: footwork::Motion,
    w_tap: u8,
    tactics: Tactics,
    last_block_tick: Option<u64>,
    last_swing_tick: Option<u64>,
}

impl Default for Combat {
    fn default() -> Self {
        Combat {
            order: None,
            paused: false,
            guard: None,
            self_defense: true,
            shield_enabled: true,
            defense: None,
            survival: Default::default(),
            cadence: AttackCadence::default(),
            meal_charge: MealCharge::default(),
            weapons: ShieldWeaponCycle::default(),
            totem: TotemPolicy::default(),
            crit: Crit::None,
            lowered_at: 0,
            was_blocking: false,
            sword_probe: None,
            attacks: 0,
            crits: 0,
            target_id: None,
            target_last_seen: None,
            life: None,
            state: "idle",
            movement: "idle",
            events: Vec::new(),
            nav: Navigator::default(),
            nav_goal_at: None,
            volley: Default::default(),
            blast: Default::default(),
            cover: Default::default(),
            motion: Default::default(),
            w_tap: 0,
            tactics: Tactics::default(),
            last_block_tick: None,
            last_swing_tick: None,
        }
    }
}

/// What the brain knows about trust when combat needs it.
pub trait Trust {
    fn trusted_player(&self, name_or_uuid: &str) -> bool;
}

impl Combat {
    pub fn engaged(&self) -> bool {
        (self.order.is_some() && !self.paused) || self.guard.is_some() || self.defense.is_some()
    }

    pub fn start(&mut self, order: CombatOrder) {
        self.life = None;
        self.order = Some(order);
        self.paused = false;
        self.reset_round();
        self.events.push(("combat_started".into(), self.status_json()));
    }

    /// `combat.stop`: pause the round; `cancel_continuous` drops the order entirely.
    pub fn stop(&mut self, cancel_continuous: bool, reason: &str) {
        self.life = None;
        let continuous = self.order.as_ref().is_some_and(|o| o.continuous);
        if cancel_continuous || !continuous || !continuous_retains(reason) {
            if self.order.take().is_some() {
                self.events.push((
                    "combat_stopped".into(),
                    Json::obj().with("reason", reason).with("continuousCancelled", true),
                ));
            }
            self.paused = false;
        } else {
            self.paused = true;
            self.events.push((
                "combat_paused".into(),
                Json::obj().with("reason", reason).with("continuousRetained", true),
            ));
        }
        self.reset_round();
    }

    pub fn stop_all(&mut self, reason: &str) {
        self.stop(true, reason);
        self.guard = None;
        self.defense = None;
        self.survival = Default::default();
    }

    fn reset_round(&mut self) {
        self.volley.reset();
        self.cover = Default::default();
        self.cadence.reset();
        self.weapons.reset();
        self.tactics.reset();
        self.motion = Default::default();
        self.meal_charge = MealCharge::default();
        self.was_blocking = false;
        self.sword_probe = None;
        self.lowered_at = 0;
        self.w_tap = 0;
        self.crit = Crit::None;
        self.target_id = None;
        self.target_last_seen = None;
        self.nav.stop();
        self.nav_goal_at = None;
        self.state = "idle";
        self.movement = "idle";
    }

    pub fn status_json(&self) -> Json {
        let order = self.order.as_ref().map(|o| {
            Json::obj()
                .with("target", o.target.to_json())
                .with("continuous", o.continuous)
                .with("rounds", o.rounds)
                .with("kills", o.kills)
                .with("requestId", o.request_id.clone())
        });
        self.tactics.status(
            Json::obj()
                .with("active", self.engaged())
                .with("order", order)
                .with("paused", self.paused)
                .with("guard", self.guard.as_ref().map(|g| Json::obj().with("ward", g.ward.as_str())))
                .with("selfDefense", self.defense.map(|(id, _)| Json::obj().with("attacker", id)))
                .with("targetId", self.target_id)
                .with("attackState", self.state)
                .with("movementState", self.movement)
                .with("blazeDefense", self.volley.status())
                .with("attacks", self.attacks)
                .with("crits", self.crits)
                .with("pursuit", self.nav.status()),
        )
    }

    /// Pick the entity to fight this tick (order, then guard, then self-defense).
    fn choose_target<'a>(&mut self, s: &'a Snapshot, trust: &dyn Trust) -> Option<&'a EntityInfo> {
        if let (Some(order), false) = (&self.order, self.paused) {
            if let Some(e) = s.entities.iter().find(|e| order.target.matches(e) && e.alive) {
                return Some(e);
            }
            return None;
        }
        if let Some(guard) = &self.guard {
            if let Some(ward) = s.player_named(&guard.ward) {
                let me = s.pos;
                let best = s
                    .entities
                    .iter()
                    .filter(|e| s.automatic_threat(e))
                    .map(|e| {
                        (
                            guard_score(e.pos.distance(ward.pos), e.pos.distance(me), e.fuse_lit, e.targeting_me),
                            e,
                        )
                    })
                    .filter(|(sc, _)| sc.is_finite())
                    .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
                if let Some((_, e)) = best {
                    return Some(e);
                }
            }
        }
        if self.self_defense {
            if let Some(e) = self.survival.take(s) { return Some(e); }
            // Retain a recent attacker for 10 s; never auto-fight trusted players.
            if let Some(a) = s.attacker {
                if let Some(e) = s.entity(a) {
                    let trusted = protected(e, trust);
                    if !trusted {
                        self.defense = Some((a, s.millis + 10_000));
                    }
                }
            }
            if let Some((id, until)) = self.defense {
                if s.millis > until {
                    self.defense = None;
                } else if let Some(e) = s
                    .entity(id)
                    .filter(|e| e.alive && !protected(e, trust) && e.pos.distance(s.pos) < 16.0
                        && (e.short_kind() != "enderman" || !matches!(s.dimension.as_str(),
                            "the_end" | "minecraft:the_end" | "the_nether" | "minecraft:the_nether")
                            || s.automatic_threat(e)))
                {
                    return Some(e);
                } else {
                    self.defense = None;
                }
            }
            return s
                .entities
                .iter()
                .filter(|e| e.hostile && e.alive && !e.is_player && (e.targeting_me || e.fuse_lit) && e.pos.distance(s.pos) < 5.0)
                .min_by(|a, b| a.pos.distance(s.pos).partial_cmp(&b.pos.distance(s.pos)).unwrap());
        }
        None
    }

    /// One combat tick. Returns None when there is nothing to fight (other controllers run).
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView, trust: &dyn Trust) -> Option<Controls> {
        let previous = self.tactics.action;
        let shoreline = self.order.as_ref().and_then(|o|o.request_id.as_deref())
            .is_some_and(|id|id.starts_with(crate::forage::fish::SHORE) || id.starts_with(crate::endgame::BLAZE_BANK) || id.starts_with(crate::endgame::HUNT_BOW));
        let hold_bank = self.survival.hold_bank && self.order.is_none() && self.guard.is_none()
            && self.survival.walker_this_tick(s).is_some();
        let rim = hold_bank && self.survival.walker_this_tick(s)
            .and_then(|id|s.entity(id)).is_some_and(|e|e.short_kind()=="silverfish");
        let ender = hold_bank && self.survival.walker_this_tick(s)
            .and_then(|id|s.entity(id)).is_some_and(|e|e.short_kind()=="enderman");
        let mut c = self.decide(s, world, trust)?;
        if hold_bank {
            // The survival controller approved a stationary interception only.
            // Suppress chase, jump and strafe on every exit from decide(),
            // including hotbar swaps and the tick after knockback.
            self.nav.stop();
            self.w_tap = 0;
            self.movement = if rim { "guard_portal" }
                else if ender { "guard_enderman" }
                else { "guard_shore" };
            // A selected eye or flint and steel consumes Use before the
            // shield. Wait for a confirmed melee slot before blocking.
            if (rim || ender) && !s.held().is_some_and(|it|it.short().ends_with("_sword") || it.short().ends_with("_axe")) {
                c.use_hold = false;
            }
            c.forward = 0.;
            c.strafe = 0.;
            c.jump = false;
            c.sprint = false;
            c.sneak = true;
        } else if !shoreline { self.volley.apply(s, world, &mut c); }
        // Log input and observed flight separately from damage and victory.
        // A short technique can begin and end between two status requests.
        if c.attack_click
            || c.use_click
            || (self.tactics.action != previous
                && matches!(
                    self.tactics.action,
                    "glide_intercept" | "open_wings" | "release" | "projectile_dodge" | "recover" | "cut_web"
                ))
        {
            self.events.push((
                "combat_technique".into(),
                Json::obj()
                    .with("targetId", self.target_id)
                    .with("style", self.tactics.active.name())
                    .with("action", self.tactics.action)
                    .with("held", s.held().map(|i| i.id.clone()))
                    .with("gliding", s.gliding)
                    .with("fallDistance", s.fall_distance)
                    .with("attack", c.attack_click)
                    .with("use", c.use_click),
            ));
        }
        if c.attack_click {
            self.last_swing_tick = Some(s.tick);
        }
        if c.use_hold && s.offhand().is_some_and(|i| i.short() == "shield") && self.tactics.active == Style::Shield {
            if self.last_swing_tick.is_some_and(|at| s.tick.saturating_sub(at) < 2) {
                c.use_hold = false;
            } else {
                self.last_block_tick = Some(s.tick);
            }
        }
        Some(c)
    }

    fn decide(&mut self, s: &Snapshot, world: &dyn BlockView, trust: &dyn Trust) -> Option<Controls> {
        if self.order.as_ref().and_then(|o| o.deadline_ms).is_some_and(|d| s.millis >= d) {
            self.stop(true, "deadline");
            return None;
        }
        if s.dead || !s.in_world {
            self.life = None;
            if let Some(o) = &self.order {
                if !o.continuous {
                    // Single fights never restart after death.
                    self.order = None;
                    self.events.push(("combat_ended".into(), Json::obj().with("reason", "bot_died")));
                }
            }
            self.reset_round();
            return None;
        }
        // Direct simulator users call Combat::tick without Brain arbitration.
        if self.observe_outcome(s) {
            return None;
        }
        let interceptor = self.survival.walker_this_tick(s);
        let target = self.choose_target(s, trust).cloned();
        if self.order.as_ref().and_then(|o|o.request_id.as_deref())
            .is_some_and(|id|id.starts_with(crate::endgame::HUNT_BOW))
        {
            return self.bow_hunt_tick(s,world,target.as_ref());
        }
        if let Some(o)=self.order.as_ref()
            && o.request_id.as_deref().is_some_and(|id|id.starts_with(crate::forage::rabbit::SPRINT))
            && (self.paused || o.continuous || o.allow_aerial || self.tactics.style!=Style::Sword
                || self.tactics.mode!=Mode::Legit || o.deadline_ms!=o.started_ms.checked_add(3000)
                || target.as_ref().is_none_or(|e|!o.target.matches(e)
                    || !crate::forage::rabbit::sprint_lane(s,world,e)))
        {
            self.stop(true,"rabbit_run_changed");
            return None;
        }
        if let Some(o)=self.order.as_ref()
            && o.request_id.as_deref().is_some_and(|id|id.starts_with(crate::endgame::BLAZE_BANK))
        {
            let valid=target.as_ref().filter(|e| !self.paused && self.self_defense && self.shield_enabled
                && !o.allow_aerial && !o.continuous && o.target.matches(e)
                && o.request_id==Some(format!("{}{}-{}",crate::endgame::BLAZE_BANK,e.id,o.started_ms))
                && o.deadline_ms==o.started_ms.checked_add(8000) && crate::endgame::blaze_bank(s,world,e));
            self.nav.stop();
            let Some(e)=valid else {
                self.stop(true,"blaze_bank_changed");
                return None;
            };
            self.target_id=Some(e.id);
            return Some(self.bank_counter(s,world,e));
        }
        if let Some(o)=self.order.as_ref()
            && o.request_id.as_deref().is_some_and(|id|id.starts_with(crate::forage::fish::SHORE))
        {
            let control = target.as_ref().filter(|e| !self.paused && !o.allow_aerial && !o.continuous
                && self.tactics.style==Style::Sword && self.tactics.mode==Mode::Legit
                && o.request_id==Some(format!("{}{}-{}",crate::forage::fish::SHORE,e.id,o.started_ms))
                && o.deadline_ms==o.started_ms.checked_add(2000) && o.target.matches(e))
                .and_then(|e| crate::forage::fish::controls(s,world,e));
            self.nav.stop();
            let Some(c)=control else {
                self.stop(true,"shore_changed");
                return None;
            };
            self.movement="forage_hold";
            self.target_id=target.as_ref().map(|e|e.id);
            if c.attack_click { self.attacks+=1; }
            return Some(c);
        }
        // A hungry, wounded survivor may take a stationary meal opportunity.
        // Never turn this into a pursuit or use the last known position.
        let meal = self.order.as_ref().is_some_and(|o|
            o.request_id.as_deref().is_some_and(|id| id.starts_with(crate::forage::EMERGENCY_MEAL)));
        if meal && !(self.tactics.style == Style::Sword && self.tactics.mode == Mode::Legit
            && self.order.as_ref().is_some_and(|o| !self.paused && !o.allow_aerial && !o.continuous
                && o.request_id == Some(format!("{}{}", crate::forage::EMERGENCY_MEAL, o.started_ms))
                && o.deadline_ms == o.started_ms.checked_add(2000)
                && target.as_ref().is_some_and(|e| o.target.matches(e)
                    && crate::forage::emergency_in_reach(s, world, e))))
        {
            self.stop(true, "forage_changed");
            return None;
        }
        let Some(mut target) = target else {
            return self.lost_target(s, world);
        };
        if target.health.is_some_and(|hp| !hp.is_finite() || hp <= 0.0) {
            return self.lost_target(s, world);
        }
        // A teleported Enderman may still be tracked through an entire
        // fortress floor. Return a single hunt to the survival planner rather
        // than digging toward the new ID position or ignoring nearby fire.
        if target.short_kind() == "enderman" && !target.is_player
            && self.order.as_ref().is_some_and(|o| !o.continuous && o.target.matches(&target))
            && ((target.pos.y - s.pos.y).abs() > 6.
                || target.pos.distance(s.pos) > 30.
                || (target.pos.distance(s.pos) > 5. && s.entities.iter().any(|e| e.id != target.id
                    && e.alive && !e.is_player && e.hostile && e.pos.distance_sqr(s.pos) < 36.)))
        {
            self.stop(true,"enderman_relocated");
            return None;
        }
        if self.target_id != Some(target.id) {
            self.reset_round();
            self.target_id = Some(target.id);
            self.cadence.reset();
        }
        self.motion.observe(s.tick, &mut target);
        self.target_last_seen = Some((s.millis, target.pos));
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let explicit = self.order.as_ref().is_some_and(|o| !self.paused && o.target.matches(&target));
        // Hunt common food animals directly. This changes only the execution
        // of an existing order, never the set of allowed targets.
        let hunting = explicit && !target.is_player && !target.hostile && !target.targeting_me
            && !target.fuse_lit && matches!(target.short_kind(), "pig" | "cow" | "sheep" | "rabbit" | "chicken" | "mooshroom");
        let witch = !target.is_player && target.short_kind() == "witch";
        // A witch a few blocks down a cliff can throw through the gap
        // while a melee approach circles above her. Escape on our own
        // elevation instead of slowing to shield against splash damage.
        if witch && !s.gliding && !s.in_water && !s.in_lava && s.vehicle.is_none() {
            let gap = target.pos.sub(s.pos);
            let high = gap.y.abs() > 1.6;
            let threatened = gap.horizontal_length() < 16.
                && (self.state == "evading_witch" || s.attacker == Some(target.id)
                    || line_of_sight(world, s.eye(), target.eye()));
            if threatened && (s.health <= 12. || (!explicit && (high || gap.horizontal_length() > 3.))) {
                return Some(self.evade_witch(s, world, &target));
            }
        }
        if self.state == "evading_witch" {
            self.nav.stop();
            self.nav_goal_at = None;
            self.state = "tracking";
        }
        let shooter = archer(&target);
        let braced = interceptor == Some(target.id) && self.survival.hold_bank
            && target.short_kind() == "enderman";
        if !hunting { self.totem_and_shield(s, &mut c, shooter || braced); }
        if !c.inventory.is_empty() {
            return Some(c);
        }
        // A held meal consumes Use before the offhand gets it. Release it
        // before asking either the projectile or melee controller to guard.
        if shooter && self.shield_enabled && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| i.short() == "shield")
            && s.held().is_some_and(|i| inventory::food_value(&i.id).is_some())
            && target.pos.distance_sqr(s.pos) <= 16. * 16.
            && line_of_sight(world, s.eye(), target.eye())
            && let Some(slot) = best_weapon(s).or_else(|| (0..9).find(|&i| s.item(i).is_none()))
                .or_else(|| (0..9).find(|&i| s.item(i).is_some_and(|it| it.short().ends_with("_pickaxe") || it.short() == "stick")))
        {
            (c.select, c.inventory) = inventory::hold(s, slot, inventory::staging_slot(s));
            self.state = "equipping";
            return Some(c);
        }
        let allow_aerial = self.order.as_ref().is_some_and(|o| o.allow_aerial);
        self.tactics.order_deadline = self.order.as_ref().and_then(|o| o.deadline_ms);
        let rim_guard = interceptor == Some(target.id) && self.survival.hold_bank && target.short_kind()=="silverfish";
        if !rim_guard && !hunting && !meal && let Some(mut special) = self.tactics.special(s, &target, world, allow_aerial, self.shield_enabled, explicit) {
            if self.tactics.action == "crystal_uncertain" {
                self.stop_all("crystal_uncertain");
                return Some(Controls::idle());
            }
            self.state = self.tactics.action;
            self.movement = if s.gliding { "aerial" } else { "positioning" };
            let recovering = matches!(self.tactics.action, "prepare_food" | "recover");
            if target.is_player && !s.gliding && !s.in_water
                && (recovering || (special.use_hold && self.tactics.action == "draw") || self.tactics.action == "loaded_approach")
            {
                self.movement = self.motion.steer(s, &target, world, &mut special, self.tactics.mode, recovering);
            }
            self.crit = Crit::None;
            self.nav.stop();
            return Some(special);
        }
        // A shielded close interceptor on a checked End platform must
        // finish its charge even below the ordinary withdrawal threshold.
        let withdraw = !rim_guard && !hunting && !braced && self
            .motion
            .withdraw(s, &target, explicit, s.health <= 6. && Tactics::meal_slot(s).is_some(), meal);
        // A closing walker can cross the last block during a shield
        // release plus a critical jump. Use the first charged contact.
        // This signal belongs to this tick's solo survival defense only.
        let intercept = interceptor == Some(target.id) && !target.is_player && !withdraw
            && self.order.is_none() && self.guard.is_none();
        let eye = s.eye();
        let reach = if s.entity_reach > 0.0 { s.entity_reach } else { 3.0 };
        let dragon = !target.is_player && target.short_kind() == "ender_dragon";
        let neck = if dragon { tactics::dragon_neck(s, &target) } else { None };
        let visible = |p: Vec3| line_of_sight(world, eye, p) && clear_entity_ray(s, target.id, p);
        // The client rays against each part separately. Both head and neck
        // take full damage, but the head alone can be outside reach for an
        // entire perch. Keep target identity and damage receipts on the head.
        let mut bbox = target.aabb();
        let mut contact = hitbox_contact(&bbox, eye, reach, visible);
        if contact.is_none() && let Some(n) = neck
            && let Some(point) = hitbox_contact(&n.aabb(), eye, reach, visible)
        {
            bbox = n.aabb();
            contact = Some(point);
        }
        let center = bbox.center();
        let distance = eye.distance(bbox.clamp(eye));
        // Lead laterally within the current visible box. Never swing at a
        // predicted position beyond the server's present reach.
        let aim = if target.is_player {
            // At maximum reach the box center is often outside the sphere.
            // Keep a margin inside the leading edge to avoid grazing misses
            // and shorten the lead until the point is actually reachable.
            let lead = target.vel.horizontal().scale(0.85);
            let margin = bbox.size().scale(0.38);
            let lateral = Vec3::new(lead.x.clamp(-margin.x, margin.x), 0., lead.z.clamp(-margin.z, margin.z));
            if let Some(hit) = contact {
                [1., 0.5, 0.2, 0.06].into_iter()
                    .map(|k| hit.add(center.add(lateral).sub(hit).scale(k)))
                    .find(|p| eye.distance(*p) <= reach && visible(*p))
                    .unwrap_or(hit)
            } else {
                center.add(lead)
            }
        } else if (dragon || intercept) && let Some(point) = contact {
            // Move off a grazing edge only within the current visible box.
            [1.,0.5,0.2,0.05].into_iter()
                .map(|f|point.add(center.sub(point).scale(f)))
                .find(|p|eye.distance(*p)<=reach && visible(*p)).unwrap_or(point)
        } else {
            contact.unwrap_or(center)
        };
        let aligned = enderman::aim(&self.tactics, s, world, &target, &mut c, aim, reach);
        // Overlap the bounded camera turn with weapon recharge. Keep the
        // original two-second emergency contract and recheck the shelf each
        // tick. Against a near-lethal target avoid a weaker sword opener.
        let meal_ready = !hunting || self.meal_charge.ready(s);
        let meal_weapon = if hunting {
            let lethal = target.health.and_then(|hp| best_weapon_for(s, |id| {
                (id.ends_with("_sword") || id.ends_with("_axe"))
                    && inventory::attack_damage(id) >= hp as f64
            }));
            let slot = lethal.or_else(|| self.tactics.preferred(s, false)).or_else(|| best_weapon(s));
            if let Some(w) = slot.filter(|&i| i != s.selected as usize) {
                (c.select, c.inventory) = inventory::hold(s, w, 1);
                self.state = "equipping";
                self.movement = if meal { "forage_hold" } else { "hunt" };
                return Some(c);
            }
            slot
        } else {
            None
        };
        if !aligned {
            self.state = "tracking";
            self.movement = "turning";
            if dragon && let Some(slot) = self.tactics.preferred(s,false).or_else(||best_weapon(s))
                && slot != s.selected as usize {
                (c.select,c.inventory) = inventory::hold(s,slot,1);
                self.state = "equipping";
            }
            c.use_hold = !dragon && !hunting && !meal && self.shield_enabled && s.offhand().is_some_and(|i| i.short() == "shield") && !s.offhand_cooldown;
            // Keep the bounded camera turn, but begin closing on a checked
            // diagonal immediately instead of giving away the opening stride.
            let approach = explicit && distance < 11. && distance >= 5.
                && direct_chase(distance, line_of_sight(world, eye, target.eye()), target.pos.y - s.pos.y)
                && !withdraw && s.on_ground;
            if target.is_player && (distance < 5. || approach) && !s.gliding && !s.in_water {
                self.movement = self.motion.steer(s, &target, world, &mut c, self.tactics.mode, withdraw);
                if approach {
                    let facing = view_vector(c.yaw.unwrap_or(s.yaw), 0.);
                    let left = Vec3::new(facing.z, 0., -facing.x);
                    let input = facing.scale(c.forward as f64).add(left.scale(c.strafe as f64));
                    if input.dot(target.pos.sub(s.pos)) <= 0. {
                        c.forward = 0.;
                        c.strafe = 0.;
                        c.sprint = false;
                    }
                } else {
                    c.sprint = false;
                }
            }
            return Some(c);
        }

        // Weapon choice: axe against a raised shield, else the strongest sword/axe.
        let axe = best_weapon_for(s, |id| id.ends_with("_axe"));
        // A remote player can have no public blocking/health reading. A
        // sword hit with no damage feedback warrants one axe attempt, never
        // a claim that the shield broke. Cancel on positive damage evidence.
        if let Some((at, hp)) = self.sword_probe {
            if target.hurt_time > 0 || hp.zip(target.health).is_some_and(|(old, h)| h < old) || s.tick.saturating_sub(at) > 60 {
                self.sword_probe = None;
            }
        }
        let probe = self.tactics.style == Style::Auto
            && target.is_player
            && axe.is_some()
            && self.sword_probe.is_some_and(|(at, _)| s.tick.saturating_sub(at) >= 6);
        let want_axe = self.weapons.axe(s.millis, target.blocking, axe.is_some()) || probe;
        let weapon = if rim_guard {
            best_weapon_for(s, |id|id.ends_with("_sword") && inventory::attack_damage(id)>=6.)
                .or_else(||best_weapon_for(s, |id|id.ends_with("_axe") && inventory::attack_damage(id)>=6.))
        } else { meal_weapon.or_else(|| self.tactics.preferred(s, want_axe)).or_else(|| best_weapon(s)) };
        self.tactics.active = match weapon.and_then(|i| s.item(i)).map(|i| i.short()) {
            Some("mace") => Style::Mace,
            Some("trident") => Style::Trident,
            Some(id) if id.ends_with("_axe") => Style::Axe,
            Some(id) if id.ends_with("_sword") => Style::Sword,
            _ => Style::Auto,
        };
        if let Some(w) = weapon {
            if w != s.selected as usize {
                let (sel, ops) = inventory::hold(s, w, 1);
                c.select = sel;
                c.inventory = ops;
                self.state = "equipping";
                return Some(c);
            }
        }
        let held = s.held().map(|i| i.id.clone()).unwrap_or_else(|| "minecraft:air".into());
        let charged = meal_ready && s.attack_strength >= 0.95;
        let cadence_ok = self.cadence.ready(s.millis, &held, inventory::attack_speed(&held), charged, 20.0);
        // Recheck the final bounded turn, including any gaze correction,
        // with the client's actual part boxes and ordinary reach.
        let in_reach = contact.is_some() && (!dragon || c.yaw.zip(c.pitch).is_some_and(|(yaw,pitch)| {
            let dir = view_vector(yaw,pitch);
            [Some(&target),neck].into_iter().flatten().any(|part|
                part.aabb().ray_hit(eye,dir).is_some_and(|d| d<=reach && visible(eye.add(dir.scale(d)))))
        }));
        // A wind-charge launch resets main-hand recharge. Waiting for a full
        // mace charge can lose the entire smash window, which is determined
        // by fall distance. Permit one descending attempt before touchdown.
        let smash = held == "minecraft:mace"
            && s.vel.y < -0.05
            && !s.on_ground
            && !s.gliding
            && s.fall_distance > 1.5
            && self.last_swing_tick.is_none_or(|t| s.tick.saturating_sub(t) > 10);
        let rising_mace = held == "minecraft:mace" && !s.on_ground && s.vel.y > 0. && self.crit == Crit::None;
        let ready = (cadence_ok || smash) && in_reach && !rising_mace && !(s.using_item && !s.blocking);
        let shield_available = !hunting && self.shield_enabled && s.offhand().is_some_and(|i| i.short() == "shield") && !s.offhand_cooldown;

        // The integrated client consumes release-use before processing a click,
        // swallowing attacks when both arrive together. Leave an entire input
        // tick between lowering the shield and spending the charged swing.
        let poised = (target.is_player || intercept) && distance <= reach + 1.2 && !withdraw;
        if cadence_ok && (in_reach || poised) && shield_available && self.last_block_tick.is_some_and(|at| s.tick.saturating_sub(at) < 3) {
            self.tactics.action = "lower_shield";
            self.state = "lowering_shield";
            self.movement = "hold_range";
            if target.is_player && !s.gliding && !s.in_water {
                self.movement = self.motion.steer(s, &target, world, &mut c, self.tactics.mode, withdraw);
            }
            return Some(c);
        }

        // Track the target lowering its shield (an opening).
        if self.was_blocking && !target.blocking {
            self.lowered_at = s.millis;
        }
        self.was_blocking = target.blocking;

        // Critical hits: jump when charged and close, strike on the way down.
        let mut attack_now = false;
        let covered = self.cover.update(s, world, &target);
        // Horizon attack_dragon treats parts as non-living. Jumping cannot crit.
        let crit_ok = !intercept && !hunting && !dragon && !covered && self.tactics.style != Style::Shield
            && !self.tactics.webbed()
            && !(target.is_player && (shield_available || (self.lowered_at != 0 && s.millis.saturating_sub(self.lowered_at) < 900)))
            && !s.in_water
            && !s.gliding
            && !target.blocking
            && s.vehicle.is_none()
            && head_clear(world, s)
            && !(target.is_player
                && (self.motion.pressing(s.tick)
                    // A jump delays the first hit by about six ticks. Take
                    // the charged strike when either player is rushing, or
                    // when a lateral cut is about to leave the contact cone.
                    || target.vel.horizontal_length() > 0.09
                    || s.vel.dot(target.pos.sub(s.pos).horizontal().normalize()) > 0.13
                    || s.hurt_time > 0
                    || target.vel.y < -0.18
                    || target.health.is_some_and(|hp| hp <= inventory::attack_damage(&held) as f32)))
            && !target.fuse_lit
            && target.short_kind() != "creeper"
            && s.health > 6.0
            && !(self.tactics.mode == Mode::Insane
                && (distance > reach - 0.35
                    || s.health < 10.
                    || target.health.is_some_and(|h| h <= inventory::attack_damage(&held) as f32)));
        match self.crit {
            Crit::None => {
                let pre_jump = self.tactics.mode == Mode::Insane
                    && in_reach
                    && !shield_available
                    && self.last_swing_tick.is_some_and(|last| {
                        let cooldown = (20. / inventory::attack_speed(&held)).ceil() as u64;
                        let elapsed = s.tick.saturating_sub(last);
                        elapsed < cooldown && elapsed + 6 >= cooldown
                    });
                if (ready || pre_jump) && crit_ok && s.on_ground && distance <= reach - 0.2 && !want_axe {
                    self.crit = Crit::Rising { since: s.tick };
                    c.jump = true;
                    c.sprint = false;
                    self.state = "crit_jump";
                } else if ready {
                    attack_now = true;
                }
            }
            Crit::Rising { since } => {
                c.sprint = false;
                if s.on_ground && s.tick > since + 1 {
                    self.crit = Crit::None; // landed without a window: plain hit next
                    attack_now = ready;
                } else if !s.on_ground && s.vel.y < -0.08 && ready {
                    attack_now = true;
                    self.crits += 1;
                    self.crit = Crit::None;
                } else if s.tick > since + 14 || !in_reach && distance > reach + 0.5 {
                    self.crit = Crit::None;
                }
            }
        }
        let blocking_range = if shooter {
            16.0
        } else if self.tactics.style == Style::Shield || matches!(target.short_kind(), "skeleton" | "stray" | "pillager") {
            12.0
        } else {
            4.5
        };
        // Drop our own guard ahead of the final step. Holding use until
        // contact cuts walking speed and repeatedly re-arms the release delay.
        // Advance during the reload after an observed arrow passes. A new
        // incoming projectile still preempts movement in tactics.special.
        let impact = self.tactics.incoming_at;
        let reloading = impact.is_some_and(|t| (2..=16).contains(&s.tick.saturating_sub(t)));
        // Pursue a retreat after a melee exchange even if no projectile
        // crossed our collision box. A visible ranged weapon or imminent
        // impact still takes priority. Stop sprinting before contact.
        let pursuit = self.last_swing_tick.is_some_and(|at| (4..=32).contains(&s.tick.saturating_sub(at)))
            && impact.is_none_or(|t| s.tick > t.saturating_add(1))
            && !target.main_hand.as_deref().is_some_and(|i| i.ends_with("bow") || i.ends_with("trident"))
            && distance < 8. && target.vel.dot(target.pos.sub(s.pos).horizontal().normalize()) > 0.05;
        // Briefly close after the predicted arrow crossing. Wait past
        // impact, and keep the shield up around a second shooter or when
        // hurt. Incoming projectiles preempt this in tactics.special.
        let archer_window = shooter && !withdraw && s.health >= 10. && s.hurt_time == 0
            && distance > 4. && distance < 12.
            && impact.is_some_and(|t| (3..=11).contains(&s.tick.saturating_sub(t)))
            && !s.entities.iter().any(|e| e.alive && e.id != target.id
                && (e.hostile || e.is_player || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) <= 16. * 16.);
        let advance = target.is_player && self.tactics.style == Style::Shield
            && distance > 4. && distance < 12. && !withdraw && s.health >= 10.
            && (reloading || pursuit);
        // Overlap release latency with the end of sword recharge. Against
        // visible melee equipment, close at full speed before the first
        // exchange too. Keep guarding unknown hands and pending impacts.
        let melee = target.main_hand.as_deref().is_some_and(|id| id.ends_with("_axe") || id.ends_with("_sword"));
        let approach = (target.is_player && melee || intercept) && !withdraw && distance > reach + 1.2
            && impact.is_none_or(|at| s.tick > at.saturating_add(1));
        // The first observation of an already charged axe still owes the
        // cadence tracker a tick. Don't start a three-tick shield cycle
        // just before contact. Cover the long part of the recharge.
        // At normal axe speed release two ticks before a charged
        // interception. This leaves the full input gap after the last
        // blocking tick, while an already close attacker still sees guard.
        let release_axe = intercept && held.ends_with("_axe") && distance > 2.
            && s.attack_strength >= 0.95 - (inventory::attack_speed(&held) * 0.1) as f32;
        let winding_up = poised && impact.is_none_or(|at| s.tick > at.saturating_add(1))
            && (held.ends_with("_sword") && s.attack_strength >= 0.8 && self.last_swing_tick.is_some()
                || intercept && (s.attack_strength >= 0.93 || release_axe)
                    && self.last_swing_tick.is_none_or(|t| s.tick.saturating_sub(t) >= 3));
        let guard_now = !dragon && !meal && shield_available && !witch && !archer_window && !advance && !approach && !winding_up && !(poised && cadence_ok && !attack_now);
        match shield_cycle(distance <= blocking_range, guard_now, s.blocking, attack_now) {
            ShieldAction::ReleaseAndAttack | ShieldAction::Attack => {
                c.use_hold = false;
                c.attack_click = true;
                if intercept {
                    self.survival.struck_at(s.tick, &target);
                }
                self.cadence.sent(s.millis);
                self.weapons.attacked(held.ends_with("_axe"));
                self.sword_probe = (target.is_player
                    && self.tactics.style == Style::Auto
                    && held.ends_with("_sword")
                    && axe.is_some()
                    && (target.health.is_some() || shield_available))
                    .then_some((s.tick, target.health));
                self.attacks += 1;
                self.state = if self.crit == Crit::None && !s.on_ground {
                    "crit"
                } else {
                    "attack"
                };
                self.w_tap = if self.tactics.mode == Mode::Insane { 1 } else { 2 };
                self.tactics.action = if smash {
                    "smash"
                } else if probe && !target.blocking {
                    "axe_probe"
                } else if want_axe {
                    "shield_break"
                } else {
                    "strike"
                };
            }
            ShieldAction::Block => {
                c.use_hold = !matches!(self.crit, Crit::Rising { .. });
                self.state = if !in_reach { "closing_range" } else { "recharging" };
            }
            ShieldAction::Wait => {
                self.state = if !in_reach { "closing_range" } else { "recharging" };
            }
        }

        if c.use_hold {
            self.tactics.active = Style::Shield;
            self.tactics.action = "block";
        }
        if interceptor == Some(target.id) && self.survival.hold_bank {
            // Never ask the navigator for an underwater approach.
            return Some(c);
        }
        if hunting && !meal && in_reach {
            // Hold the charged contact instead of backing up, jumping or
            // knocking the animal farther away with a sprint hit.
            self.nav.stop();
            self.movement = "hunt";
            self.w_tap = 0;
            return Some(c);
        }
        // Equipping a stone axe costs 25 ticks. A full sprint straight to
        // contact spends the reach advantage before the opener can land.
        // Budget the mob's advance during recharge and our residual slide.
        // Recompute every frame, including after knockback or a missed hit.
        if intercept && !in_reach && s.on_ground && held.ends_with("_axe")
            && s.attack_strength < 0.95
        {
            let toward = target.pos.sub(s.pos).horizontal().normalize();
            let closing = (-target.vel.dot(toward)).clamp(0.115, 0.23);
            let coast = s.vel.dot(toward).clamp(0., 0.35) * 1.3;
            let remaining = ((0.95 - s.attack_strength) as f64 * 20.
                / inventory::attack_speed(&held)).ceil();
            if distance <= reach + closing * remaining + coast + 0.20 {
                self.nav.stop();
                self.movement = "hold_range";
                self.w_tap = 0;
                return Some(c);
            }
        }
        if intercept && in_reach {
            // Stop closing into the mob's reach while the client settles
            // the swing. Shield use during recharge remains available.
            self.nav.stop();
            if held.ends_with("_axe") && c.use_hold && !c.attack_click
                && self.last_swing_tick.is_none_or(|at| s.tick.saturating_sub(at) >= 2)
                && survival::guarded_spacing(s, &target, world, c.yaw.unwrap_or(s.yaw))
            {
                c.forward = -1.;
                c.sprint = false;
                self.movement = "guarded_spacing";
            } else {
                self.movement = "hold_range";
            }
            self.w_tap = 0;
            return Some(c);
        }
        if dragon && in_reach && !withdraw {
            // Do not let a pursuit dig replace the charged swing or turn
            // away from an already reachable head/neck during recharge.
            self.nav.stop();
            self.movement = "hold_range";
            return Some(c);
        }
        if covered {
            self.nav.stop();
            self.cover.steer(s, &mut c);
            self.movement = "low_cover";
            return Some(c);
        }
        if meal {
            self.nav.stop();
            self.movement = "forage_hold";
            return Some(c);
        }
        // Movement: retreat from lit creepers and at low health; direct footwork when close
        // and visible; the navigator for distance, height and caves.
        let separation = s.pos.horizontal().distance(target.pos.horizontal());
        let height = target.pos.y - s.pos.y;
        let spacing = pursuit_spacing(reach, target.is_player);
        let retreat =
            target.fuse_lit || (target.short_kind() == "creeper" && separation < 3.25 && !attack_now) || (withdraw && separation < 6.0);
        let chase = direct_chase(separation, line_of_sight(world, eye, target.eye()), height);
        let archer_approach = shooter && chase && separation <= 16. && separation > reach
            && !s.in_water && !s.gliding && !c.attack_click && !c.jump && s.on_ground;
        if archer_approach {
            let forward = if withdraw { -1. } else { 1. };
            if tactics::archer_lane(s, &target, world, &mut c, forward) {
                self.nav.stop();
                self.movement = if withdraw { "guarded_retreat" } else { "archer_approach" };
                return Some(c);
            }
            // If all lanes are blocked use the navigator for approach.
            // A failed retreat must never turn into a forward chase.
            if withdraw {
                self.nav.stop();
                self.movement = "hold_range";
                return Some(c);
            }
        }
        if target.is_player && !s.in_water && !s.gliding && (retreat || footwork::diving(s, &target) || (chase && separation < 12.)) {
            self.nav.stop();
            if retreat || footwork::diving(s, &target) {
                c.use_hold = shield_available && !c.attack_click;
            }
            self.movement = self.motion.steer(s, &target, world, &mut c, self.tactics.mode, retreat);
            if self.w_tap > 0 {
                self.w_tap -= 1;
                c.sprint = false;
                if c.forward > 0. {
                    c.forward = 0.;
                    c.strafe = 0.;
                }
            }
            return Some(c);
        } else if retreat {
            self.movement = "withdrawing";
            c.forward = -1.0;
            c.use_hold = shield_available && !c.attack_click;
        } else if hunting && chase && separation < 12. && separation > 1. {
            self.nav.stop();
            self.movement = "closing";
            c.forward = 1.;
            c.sprint = separation > 4. && s.food > 6;
            c.jump = s.in_water;
        } else if !hunting && chase && separation < 12.0 && !archer_approach {
            self.nav.stop();
            self.movement = if separation > spacing + 0.4 {
                "closing"
            } else if separation < 1.5 {
                "spacing"
            } else {
                "orbiting"
            };
            c.forward = if separation > spacing + 0.4 {
                1.0
            } else if separation < 1.5 {
                -1.0
            } else {
                0.0
            };
            if separation > 4.0 && !matches!(self.crit, Crit::Rising { .. }) && s.food > 6 {
                c.sprint = true;
            }
            // W-tap after a hit restores sprint knockback on the next.
            if self.w_tap > 0 {
                self.w_tap -= 1;
                c.forward = 0.0;
                c.sprint = false;
            }
            if s.in_water {
                c.jump = true;
            }
        } else if in_reach || s.gliding || (s.vel.y < 0. && s.fall_distance > 1. && self.tactics.active == Style::Mace && separation < 3.) {
            self.movement = "intercept";
            if separation > 1.8 {
                c.forward = 1.
            }
        } else {
            self.movement = "pursuing";
            let goal_pos = target.pos.block();
            let replan = self
                .nav_goal_at
                .is_none_or(|(at, p)| s.millis - at > 1500 && p.dist_sqr(goal_pos) > 4 || !self.nav.active());
            if replan {
                let settings = NavSettings {
                    avoid_hostiles: false,
                    ..pursuit_settings(s, target.is_player)
                };
                self.nav.start(
                    Goal::Near {
                        pos: goal_pos,
                        radius: 2.0,
                    },
                    settings,
                );
                self.nav_goal_at = Some((s.millis, goal_pos));
            }
            let nc = self.nav.tick(s, world);
            c.forward = nc.forward;
            c.strafe = nc.strafe;
            c.jump |= nc.jump;
            c.sneak = nc.sneak;
            c.sprint = nc.sprint;
            // A dig aimed through the target lands on the target instead, and each re-press of
            // the held key is an uncharged hit: hold off and leave the swing to the cadence.
            let dig_hits_target = !dragon && nc.attack_hold
                && nc
                    .yaw
                    .zip(nc.pitch)
                    .is_some_and(|(y, p)| bbox.ray_hit(eye, view_vector(y, p)).is_some_and(|d| d <= reach));
            if dig_hits_target {
                c.yaw = nc.yaw;
                c.pitch = nc.pitch;
                if !c.attack_click && cadence_ok && charged && clear_entity_ray(s, target.id, aim) && line_of_sight(world, eye, aim) {
                    c.attack_click = true;
                    self.cadence.sent(s.millis);
                    self.attacks += 1;
                    self.state = "attack";
                }
                return Some(c);
            }
            if nc.attack_hold || nc.use_click || !nc.inventory.is_empty() {
                // The navigator needs the hands (digging or bridging toward the target).
                return Some(Controls { active: true, ..nc });
            }
            if !in_reach {
                c.yaw = nc.yaw.or(c.yaw);
                c.pitch = nc.pitch.or(c.pitch);
            }
            if shooter && c.use_hold {
                c.sprint = false;
            }
        }
        if matches!(self.movement, "withdrawing" | "orbiting" | "closing" | "spacing" | "intercept") {
            let yaw = c.yaw.unwrap_or(s.yaw);
            if (c.forward != 0.0 || c.strafe != 0.0) && !safe_step(world, s, yaw, c.forward, c.strafe) {
                c.sprint = false;
                c.forward = 0.;
                c.strafe = [1., -1.].into_iter().find(|d| safe_step(world, s, yaw, 0., *d)).unwrap_or(0.);
                self.movement = "avoid_edge";
            }
        }
        Some(c)
    }

    fn evade_witch(&mut self, s: &Snapshot, world: &dyn BlockView, target: &EntityInfo) -> Controls {
        let at = target.pos.block();
        let starting = self.state != "evading_witch";
        if starting {
            self.nav.stop();
            self.nav_goal_at = None;
            self.crit = Crit::None;
            self.tactics.reset();
        }
        self.state = "evading_witch";
        self.movement = "withdraw_splash";
        let mut c = Controls { active: true, ..Controls::idle() };
        // The offhand shield cannot stop this damage, but a carried totem
        // still takes priority at low health.
        if s.health <= 12. && !s.offhand().is_some_and(|it| it.short() == "totem_of_undying")
            && let Some(i) = inventory::find(s, |it| it.short() == "totem_of_undying")
        {
            c.inventory.push(InvOp::Swap { index: i, hotbar: 40 });
            return c;
        }
        if starting || self.nav_goal_at.is_none_or(|(time, old)| {
            s.millis.saturating_sub(time) >= 500 && (!self.nav.active() || old.dist_sqr(at) >= 9)
        }) {
            let mut from = vec![at];
            from.extend(s.entities.iter().filter(|e| {
                e.id != target.id && e.alive && !e.is_player && (e.hostile || e.fuse_lit)
                    && e.pos.is_finite() && e.pos.distance_sqr(s.pos) < 64.
            }).take(6).map(|e| e.pos.block()));
            self.nav.start(Goal::RunAway { from, distance: 17. }, NavSettings {
                allow_break: false, allow_place: false, allow_water: false, allow_parkour: false,
                allow_sprint: s.food > 6, max_fall: 1, max_nodes: 1200, max_fruitless_replans: 2,
                ..NavSettings::default()
            });
            self.nav_goal_at = Some((s.millis, at));
        }
        if self.nav.active() {
            let step = self.nav.tick(s, world);
            if self.nav.active() {
                return step;
            }
        }
        // If boxed in, try a short safe sideways exit without digging.
        if s.on_ground {
            c.yaw = Some(look_angles(target.pos, s.pos).0);
            tactics::archer_lane(s, target, world, &mut c, 1.);
        }
        c
    }

    fn totem_and_shield(&mut self, s: &Snapshot, c: &mut Controls, shooter: bool) {
        let danger = s
            .entities
            .iter()
            .any(|e| e.fuse_lit && e.pos.distance(s.pos) < 7.0 || e.short_kind() == "end_crystal" && e.pos.distance(s.pos) < 8.0);
        let owned = s.offhand().is_some_and(|i| i.short() == "totem_of_undying");
        let want_totem = self.tactics.style == Style::Crystal || self.totem.choose(s.millis, s.health as f64, danger, owned);
        if want_totem && !owned {
            if let Some(t) = inventory::find(s, |i| i.short() == "totem_of_undying").filter(|i| *i != OFFHAND) {
                c.inventory.push(InvOp::Swap { index: t, hotbar: 40 });
                return;
            }
        }
        // Low HP requests a totem. If none exists, a carried shield is
        // still useful against an archer. Never evict an equipped totem.
        if (!want_totem || (shooter && !owned)) && self.shield_enabled && !s.offhand().is_some_and(|i| i.short() == "shield") {
            if let Some(sh) =
                inventory::find(s, |i| i.short() == "shield" && i.durability_left().unwrap_or(0) > 10).filter(|i| *i != OFFHAND)
            {
                c.inventory.push(InvOp::Swap { index: sh, hotbar: 40 });
            }
        }
    }

    /// Observe a terminal health transition even while fire escape or another
    /// higher-priority controller owns input. Never act on the player here.
    /// Returns true only when a new receipt was emitted.
    pub fn observe_outcome(&mut self, s: &Snapshot) -> bool {
        let Some(order) = self.order.as_mut() else { return false };
        if self.paused || !s.in_world || s.dead || order.deadline_ms.is_some_and(|d| s.millis >= d) {
            self.life = None;
            return false;
        }
        let Some(target) = s.entities.iter().find(|e| order.target.matches(e)) else {
            // A despawn, unload or out-of-range target cannot prove a death.
            self.life = None;
            return false;
        };
        if self.life.as_ref().is_some_and(|life| !life.matches(s, target)) {
            self.life = None;
        }
        if target.alive && let Some(health) = target.health.filter(|hp| hp.is_finite() && *hp > 0.0) {
            if let Some(life) = &mut self.life {
                life.health = health;
            } else {
                self.life = Some(Life {
                    id: target.id,
                    uuid: target.uuid.clone(),
                    kind: target.kind.clone(),
                    dimension: s.dimension.clone(),
                    health,
                });
            }
            return false;
        }
        // A missing health read or alive=false alone is not a kill signal.
        // The native feed normalizes a confirmed death animation to zero HP.
        if target.health != Some(0.0) { return false; }
        let Some(life) = self.life.take() else { return false };
        let mut info = Json::obj()
            .with("target", target.to_json(s.pos))
            .with("healthBefore", life.health)
            .with("attacks", self.attacks);
        order.kills += 1;
        order.rounds += 1;
        if order.continuous {
            info.set("continuousRetained", true);
        } else {
            self.order = None;
        }
        self.events.push(("target_defeated".into(), info));
        self.reset_round();
        true
    }

    fn lost_target(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<Controls> {
        if self.state == "evading_witch" {
            self.nav.stop();
            self.nav_goal_at = None;
        }
        let Some(order) = self.order.clone().filter(|_| !self.paused) else {
            self.state = "idle";
            self.tactics.reset();
            self.motion = Default::default();
            self.target_id = None;
            return None;
        };
        // Head for the last known position; continuous orders wait for a respawn there.
        let Some((seen, pos)) = self.target_last_seen else {
            self.state = "searching";
            return None;
        };
        let age = s.millis.saturating_sub(seen);
        if !order.continuous && age > 30_000 {
            self.order = None;
            self.events.push(("combat_ended".into(), Json::obj().with("reason", "target_lost")));
            self.reset_round();
            return None;
        }
        // Preserve the last-seen timestamp for order expiry without
        // navigating back into the danger we just left.
        if matches!(self.state, "evading_witch" | "lost_witch") {
            self.state = "lost_witch";
            return None;
        }
        if s.pos.distance(pos) > 3.0 && age < 20_000 {
            if !self.nav.active() {
                self.nav.start(
                    Goal::Near {
                        pos: pos.block(),
                        radius: 2.0,
                    },
                    pursuit_settings(s, matches!(order.target, TargetSpec::Player(_))),
                );
            }
            self.state = "pursuing_last_known";
            let c = self.nav.tick(s, world);
            return Some(c);
        }
        self.tactics.reset();
        self.motion = Default::default();
        self.state = "awaiting_target";
        None
    }
}

fn protected(e: &EntityInfo, trust: &dyn Trust) -> bool {
    e.tamed || (e.is_player && (trust.trusted_player(&e.uuid) || e.name.as_deref().is_some_and(|n| trust.trusted_player(n))))
}

fn best_weapon(s: &Snapshot) -> Option<usize> {
    best_weapon_for(s, |_| true)
}

fn best_weapon_for(s: &Snapshot, allowed: impl Fn(&str) -> bool) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for i in 0..36 {
        let Some(item) = s.item(i) else { continue };
        if !allowed(item.short()) || !inventory::is_weapon(&item.id) || item.durability_left().is_some_and(|d| d <= 2) {
            continue;
        }
        // Damage per second, favoring swords' faster cadence slightly.
        let dps = inventory::attack_damage(&item.id) * inventory::attack_speed(&item.id).min(1.6) + item.enchant("sharpness") as f64;
        if best.is_none_or(|(_, b)| dps > b) {
            best = Some((i, dps));
        }
    }
    best.map(|(i, _)| i)
}

/// No solid block between two points (sampled every 0.1 block).
pub fn line_of_sight(world: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
    let d = to.sub(from);
    let len = d.length();
    let steps = (len / 0.1).ceil().max(1.0) as i32;
    for i in 1..steps {
        let p = from.add(d.scale(i as f64 / steps as f64)).block();
        if world.block(p).is_none_or(|b| b.collision >= 0.5 && !b.passable()) {
            return false;
        }
    }
    true
}

fn head_clear(world: &dyn BlockView, s: &Snapshot) -> bool {
    let above = s.pos.add(Vec3::new(0.0, 2.2, 0.0)).block();
    world.block(above).is_some_and(|b| b.passable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    struct NoTrust;
    impl Trust for NoTrust {
        fn trusted_player(&self, _: &str) -> bool {
            false
        }
    }

    fn zombie(id: i32, pos: Vec3) -> EntityInfo {
        EntityInfo {
            id,
            uuid: format!("z-{id}"),
            kind: "minecraft:zombie".into(),
            pos,
            width: 0.6,
            height: 1.95,
            health: Some(20.0),
            alive: true,
            hostile: true,
            targeting_me: true,
            ..Default::default()
        }
    }

    fn receipt_fixture(continuous: bool) -> (Combat, Snapshot) {
        let mut combat = Combat::default();
        combat.start(CombatOrder {
            request_id: None,
            target: TargetSpec::Entity("z-7".into()),
            continuous,
            started_ms: 0,
            deadline_ms: Some(30_000),
            rounds: 0,
            kills: 0,
            allow_aerial: false,
        });
        let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.entities.push(zombie(7, Vec3::new(2.5, 64., 0.5)));
        (combat, s)
    }

    #[test]
    fn ordinary_hunt_faces_the_animal_and_never_blocks_or_backs_away() {
        for kind in ["sheep", "cow", "chicken", "pig", "rabbit"] {
            let (mut combat,mut s)=receipt_fixture(false);
            let w=GridWorld::flat();
            s.inventory[0]=Some(crate::snapshot::Item::new("iron_sword",1));
            s.inventory[40]=Some(crate::snapshot::Item::new("shield",1));
            s.yaw=90.;
            s.entities[0]=EntityInfo {id:7, uuid:"z-7".into(),alive:true, kind:kind.into(),
                pos:Vec3::new(1.5,64.,0.5),width:0.9,height:1.3,..Default::default()};
            s.attack_strength=1.;
            for t in 0..4 {
                s.tick=t;
                s.millis=50*t;
                let c=combat.tick(&s,&w,&NoTrust).unwrap();
                assert!(!c.jump && !c.moving() && !c.use_hold && !c.use_click,"{kind}: {c:?}");
                assert!((c.yaw.unwrap()+90.).abs()<0.1);
            }
            assert_eq!(combat.attacks,1);
            s.entities[0].pos.x+=4.;
            let c=combat.tick(&s,&w,&NoTrust).unwrap();
            assert!(c.forward>0. && !c.use_hold && !c.attack_click);
        }
    }

    #[test]
    fn shoreline_combat_cannot_chase_a_fish_or_switch_targets() {
        let (mut combat,mut s)=receipt_fixture(false);
        let mut w=GridWorld::flat();
        s.integrated=true;
        s.food=8;
        s.inventory[0]=Some(crate::snapshot::Item::new("stone_axe",1));
        s.entities[0]=EntityInfo {id:7,uuid:"z-7".into(),kind:"cod".into(),alive:true,
            pos:Vec3::new(1.45,63.55,0.5),width:0.5,height:0.3,health:Some(3.),..Default::default()};
        w.set(s.feet().offset(1,-1,0),"water[level=0]");
        let mut forage=crate::forage::Forage::default();
        forage.allow_kitchen=true;
        let (_,args)=forage.next(&s,&w).unwrap();
        let order=combat.order.as_mut().unwrap();
        order.request_id=Some(args.s("requestId").unwrap().into());
        order.deadline_ms=Some(2000);
        combat.configure(Some("legit"),Some("sword")).unwrap();
        let c=combat.tick(&s,&w,&NoTrust).unwrap();
        assert!(!c.jump && !c.sprint && !c.attack_click && c.forward==0. && c.strafe==0.);
        s.entities[0].pos.x=2.2;
        assert!(combat.tick(&s,&w,&NoTrust).is_none());
        assert!(combat.order.is_none());
    }

    #[test]
    fn short_rabbit_sprint_rechecks_target_ground_and_threats_each_tick() {
        for fault in 0..4 {
            let (mut combat,mut s)=receipt_fixture(false);
            let mut w=GridWorld::flat();
            s.integrated=true;
            s.food=10;
            s.yaw=-90.;
            s.entities[0]=EntityInfo {id:7,uuid:"z-7".into(),kind:"rabbit".into(),alive:true,
                pos:Vec3::new(6.24,64.,0.5),width:0.4,height:0.5,health:Some(3.),..Default::default()};
            let mut forage=crate::forage::Forage::default();
            forage.allow_rabbit_sprint=true;
            let (_,args)=forage.next(&s,&w).unwrap();
            let order=combat.order.as_mut().unwrap();
            order.request_id=Some(args.s("requestId").unwrap().into());
            order.deadline_ms=Some(3000);
            combat.configure(Some("legit"),Some("sword")).unwrap();
            let mut sprint=false;
            for _ in 0..8 {
                let c=combat.tick(&s,&w,&NoTrust).unwrap();
                assert!(!c.jump && !c.use_hold && !c.attack_click);
                s.yaw=c.yaw.unwrap_or(s.yaw);
                s.pitch=c.pitch.unwrap_or(s.pitch);
                s.tick+=1;
                s.millis+=50;
                if c.sprint && c.forward>0. {sprint=true;break;}
            }
            assert!(sprint);
            match fault {
                0=>w.set(s.feet().offset(3,-1,1),"lava"),
                1=>s.entities.push(zombie(9,s.pos.add(Vec3::new(6.,0.,3.)))),
                2=>s.entities[0].custom_named=true,
                _=>s.entities[0].pos.x+=8.,
            }
            assert!(combat.tick(&s,&w,&NoTrust).is_none());
            assert!(combat.order.is_none());
        }
    }

    #[test]
    fn emergency_forage_holds_still_and_stops_before_unverified_pursuit() {
        let (mut combat, mut s) = receipt_fixture(false);
        let mut w = GridWorld::flat();
        s.health = 5.41;
        s.food = 11;
        s.entities[0] = EntityInfo {
            id: 7, uuid: "z-7".into(), kind: "minecraft:sheep".into(), alive: true,
            width: 0.9, height: 1.3, pos: Vec3::new(2.5, 64., 0.5), ..Default::default()
        };
        let mut food = crate::forage::Forage::default();
        food.allow_kitchen = true;
        let (_, args) = food.next(&s, &w).unwrap();
        let order = combat.order.as_mut().unwrap();
        order.request_id = Some(args.s("requestId").unwrap().into());
        order.deadline_ms = Some(2000);
        combat.configure(Some("legit"), Some("sword")).unwrap();
        let mut struck = false;
        for _ in 0..20 {
            let c = combat.tick(&s, &w, &NoTrust).unwrap();
            assert!(!c.moving() && !c.jump && !c.use_hold);
            s.yaw = c.yaw.unwrap_or(s.yaw);
            s.pitch = c.pitch.unwrap_or(s.pitch);
            s.tick += 1;
            s.millis += 50;
            if c.attack_click { struck = true; break; }
        }
        assert!(struck);
        w.set(s.feet().offset(1, -1, 0), "air");
        assert!(combat.tick(&s, &w, &NoTrust).is_none());
        assert!(combat.order.is_none());
    }

    #[test]
    fn emergency_axe_overlaps_turn_but_waits_for_observed_full_charge() {
        let (mut combat, mut s) = receipt_fixture(false);
        let w = GridWorld::flat();
        s.health = 5.4;
        s.food = 10;
        s.yaw = 90.;
        s.inventory[0] = Some(crate::snapshot::Item::new("stone_sword", 1));
        s.inventory[1] = Some(crate::snapshot::Item::new("stone_axe", 1));
        s.entities[0] = EntityInfo {
            id: 7, uuid: "z-7".into(), kind: "minecraft:sheep".into(), alive: true,
            width: 0.9, height: 1.3, health: Some(8.), pos: Vec3::new(2.5, 64., 0.5),
            ..Default::default()
        };
        let mut food = crate::forage::Forage::default();
        food.allow_kitchen = true;
        let (_, args) = food.next(&s, &w).unwrap();
        let order = combat.order.as_mut().unwrap();
        order.request_id = Some(args.s("requestId").unwrap().into());
        order.deadline_ms = Some(2000);
        combat.configure(Some("legit"), Some("sword")).unwrap();
        let equip = combat.tick(&s, &w, &NoTrust).unwrap();
        assert_eq!(equip.select, Some(1));
        assert!(!equip.attack_click && !equip.moving());
        s.selected = 1;
        s.attack_delay = 25.;
        for tick in 1..40 {
            s.tick = tick;
            s.millis = tick * 50;
            // Stale full-strength indicator on equip, then a scale of .96
            // at tick 25. In the live sample the latter left 0.368 health.
            s.attack_strength = if tick == 1 { 1. } else { ((tick-1) as f32 / 25.).min(1.) };
            let c = combat.tick(&s, &w, &NoTrust).unwrap();
            assert!(!c.moving() && !c.jump && !c.use_hold && c.select.is_none());
            if c.attack_click {
                assert!(tick >= 28 && tick < 40);
                assert_eq!(s.attack_strength, 1.);
                return;
            }
            s.yaw = c.yaw.unwrap_or(s.yaw);
            s.pitch = c.pitch.unwrap_or(s.pitch);
        }
        panic!("missed the stationary meal window");
    }

    #[test]
    fn stale_full_hud_after_item_change_cannot_skip_either_clock() {
        let (_, mut s) = receipt_fixture(false);
        let mut charge = MealCharge::default();
        assert!(!charge.ready(&s));
        s.tick = 2;
        s.millis = 100;
        assert!(charge.ready(&s));
        s.inventory[0] = Some(crate::snapshot::Item::new("stone_axe", 1));
        s.attack_delay = 25.;
        assert!(!charge.ready(&s));
        s.tick = 27;
        s.millis = 1349;
        assert!(!charge.ready(&s));
        s.millis = 1350;
        assert!(charge.ready(&s));
        s.inventory[0] = Some(crate::snapshot::Item::new("iron_axe", 1));
        s.attack_delay = 20. / 0.9;
        assert!(!charge.ready(&s));
        s.tick += 22;
        s.millis += 1200;
        assert!(!charge.ready(&s));
        s.tick += 1;
        assert!(charge.ready(&s));
        s.attack_strength = 0.96;
        assert!(!charge.ready(&s));
    }

    #[test]
    fn abandon_a_teleported_hunt_before_pathing_into_a_fortress_floor() {
        let (mut combat, mut s) = receipt_fixture(false);
        s.dimension = "minecraft:the_nether".into();
        s.entities[0].kind = "minecraft:enderman".into();
        let w = GridWorld::flat();
        let _ = combat.tick(&s,&w,&NoTrust);
        assert!(combat.order.is_some());
        s.tick += 1;
        s.entities[0].pos.y -= 34.;
        let mut blaze = zombie(8, s.pos.add(Vec3::new(5.,0.,0.)));
        blaze.kind = "minecraft:blaze".into();
        s.entities.push(blaze);
        let c = combat.tick(&s,&w,&NoTrust);
        assert!(c.is_none_or(|c| !c.attack_hold && !c.use_click));
        assert!(combat.order.is_none() && !combat.nav.active());
        assert!(!combat.events.iter().any(|(name,_)| name=="target_defeated"));
        let settings = pursuit_settings(&s,false);
        assert!(!settings.allow_break && !settings.allow_place && !settings.allow_parkour);
        assert!(settings.max_nodes <= 900);
    }

    #[test]
    fn fire_reflex_keeps_input_and_does_not_lose_one_tick_death_evidence() {
        let (_, mut s) = receipt_fixture(false);
        let mut brain = crate::brain::Brain::new("qa", "fight-session".into());
        let world = GridWorld::flat();
        let started = brain.call("combat.start_entity",
            &Json::obj().with("uuid", "z-7").with("mode", "insane").with("style", "fire"),
            &s, &world);
        assert_eq!(started.b("active"), Some(true));
        let cursor = started.i("afterEventId").unwrap();
        brain.tick(&s, &world);
        s.on_fire = true;
        s.tick += 1;
        s.millis += 450;
        s.entities[0].health = Some(0.884);
        brain.tick(&s, &world);
        // A particularly busy frame only exposes the terminal health once.
        s.tick += 1;
        s.millis += 850;
        s.entities[0].alive = false;
        s.entities[0].health = Some(0.);
        let controls = brain.tick(&s, &world);
        assert!(brain.reflexes.active.is_some() && !controls.attack_click);
        assert!(brain.combat.order.is_none());
        s.entities.clear();
        s.tick += 1;
        s.millis += 400;
        brain.tick(&s, &world);
        let receipts: Vec<_> = brain.events.events.iter().filter(|e| e.kind == "target_defeated").collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].data.f("healthBefore"), Some(0.884_f32 as f64));
        let condition = Json::obj().with("kind", "entity_defeated").with("uuid", "z-7")
            .with("epoch", "fight-session").with("afterEventId", cursor);
        let proof = brain.call("agent.verify", &Json::obj().with("conditions", vec![condition]), &s, &world);
        assert_eq!(proof.b("passed"), Some(true));
    }

    #[test]
    fn no_defeat_when_an_entity_despawns_or_identity_changes() {
        for case in ["missing", "unknown_hp", "positive_hp", "new_id", "new_uuid", "new_kind",
                     "dimension", "expired", "never_alive", "returned_dead", "cancelled", "bot_dead"] {
            let (mut combat, mut s) = receipt_fixture(false);
            let world = GridWorld::flat();
            if case != "never_alive" {
                combat.tick(&s, &world, &NoTrust);
            }
            s.entities[0].alive = false;
            s.entities[0].health = Some(0.);
            match case {
                "missing" => s.entities.clear(),
                "unknown_hp" => s.entities[0].health = None,
                "positive_hp" => s.entities[0].health = Some(10.),
                "new_id" => s.entities[0].id = 8,
                "new_uuid" => s.entities[0].uuid = "someone-else".into(),
                "new_kind" => s.entities[0].kind = "minecraft:pig".into(),
                "dimension" => s.dimension = "minecraft:the_nether".into(),
                "expired" => s.millis = 30_000,
                "returned_dead" => {
                    let removed = s.entities.pop().unwrap();
                    combat.tick(&s, &world, &NoTrust);
                    s.entities.push(removed);
                }
                "cancelled" => combat.stop(true, "cancel"),
                "bot_dead" => s.dead = true,
                _ => {}
            }
            combat.tick(&s, &world, &NoTrust);
            assert!(!combat.events.iter().any(|(name, _)| name == "target_defeated"), "{case}");
        }
    }

    #[test]
    fn continuous_rounds_count_once_per_positive_to_zero_transition() {
        let (mut combat, mut s) = receipt_fixture(true);
        for round in 1..=2 {
            s.entities[0].alive = true;
            s.entities[0].health = Some(20.);
            assert!(!combat.observe_outcome(&s));
            s.entities[0].alive = false;
            s.entities[0].health = Some(0.);
            assert!(combat.observe_outcome(&s));
            for _ in 0..20 {
                assert!(!combat.observe_outcome(&s));
            }
            assert_eq!(combat.order.as_ref().unwrap().kills, round);
        }
        assert_eq!(combat.events.iter().filter(|(name, _)| name == "target_defeated").count(), 2);
    }

    fn dragon_contact_fixture(head_z: f64) -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
        sim.give(0,"iron_sword",1);
        sim.give(40,"shield",1);
        let head = EntityInfo {
            id:227,uuid:"227".into(),kind:"minecraft:ender_dragon".into(),hostile:true,alive:true,
            width:1.,height:1.,health:Some(200.),pos:Vec3::new(0.5,65.,head_z),..Default::default()
        };
        let neck = EntityInfo {
            id:228,uuid:"228".into(),hostile:false,width:3.,height:3.,
            pos:head.pos.sub(Vec3::new(0.,0.,1.)),..head.clone()
        };
        sim.entities = vec![head,neck];
        sim
    }

    #[test]
    fn one_second_head_order_lands_a_charged_neck_hit_without_jumping() {
        for mode in ["legit","insane"] {
            let mut sim = dragon_contact_fixture(5.5);
            let mut b = crate::brain::Brain::new("qa","neck".into());
            let snapshot = |sim:&Sim| Snapshot {dimension:"minecraft:the_end".into(),
                integrated:true,dragon_phase:Some(5),..sim.snapshot()};
            let s = snapshot(&sim);
            assert!(s.entities[0].aabb().distance_sqr(s.eye())>9.);
            let order = Json::obj().with("uuid","227").with("style","sword").with("mode",mode)
                .with("seconds",1).with("allowAerial",false);
            assert_eq!(b.call("combat.start_entity",&order,&s,&sim.world).b("active"),Some(true));
            for _ in 0..6 {
                let c = b.tick(&snapshot(&sim),&sim.world);
                assert!(!c.jump && !c.moving() && !c.use_hold);
                sim.apply(&c);
                if !sim.attacks.is_empty() { break; }
            }
            assert_eq!(sim.attacks.first().map(|hit|hit.1),Some(Some(228)),"{mode}");
            assert_eq!(b.combat.target_id,Some(227));
            assert_eq!(b.combat.crits,0);
        }
    }

    #[test]
    fn no_dragon_fallback_through_a_wall_or_unverified_second_entity() {
        for case in ["wall","player","wrong_id","wrong_box","detached","bystander"] {
            let mut sim = dragon_contact_fixture(5.5);
            match case {
                "wall" => for x in -2..=2 {for y in 64..=68 {sim.world.set(BlockPos::new(x,y,2),"stone");}},
                "player" => sim.entities[1].is_player=true,
                "wrong_id" => sim.entities[1].id+=1,
                "wrong_box" => sim.entities[1].width=4.,
                "detached" => sim.entities[1].pos.z-=1.,
                _ => sim.entities.push(EntityInfo {id:44,width:4.,height:4.,hostile:false,
                    kind:"minecraft:cow".into(),alive:true,pos:Vec3::new(0.5,64.,2.7),..Default::default()}),
            }
            let (mut combat,_) = receipt_fixture(false);
            combat.order.as_mut().unwrap().target=TargetSpec::Entity("227".into());
            let mut s=sim.snapshot();
            for _ in 0..8 {
                let c=combat.tick(&s,&sim.world,&NoTrust).unwrap_or_default();
                assert!(!c.attack_click && !c.attack_hold,"{case}");
                s.yaw=c.yaw.unwrap_or(s.yaw);
                s.pitch=c.pitch.unwrap_or(s.pitch);
                s.tick+=1;
                s.millis+=50;
            }
        }
    }

    #[test]
    fn a_reachable_dragon_head_cannot_trigger_a_critical_jump() {
        let mut sim=dragon_contact_fixture(3.);
        sim.entities.truncate(1);
        let (mut combat,_) = receipt_fixture(false);
        combat.order.as_mut().unwrap().target=TargetSpec::Entity("227".into());
        for _ in 0..6 {
            let c=combat.tick(&sim.snapshot(),&sim.world,&NoTrust).unwrap();
            assert!(!c.jump);
            sim.apply(&c);
            if !sim.attacks.is_empty(){break;}
        }
        assert_eq!(sim.attacks.first().map(|hit|hit.1),Some(Some(227)));
    }

    #[test]
    fn lone_drowned_can_be_intercepted_without_stepping_into_water() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_axe", 1);
        sim.give(38, "iron_chestplate", 1);
        sim.give(40, "shield", 1);
        sim.world.set(BlockPos::new(0, 63, 0), "sand");
        for z in 1..=4 {
            for y in 62..=63 {
                sim.world.set(BlockPos::new(0, y, z), "water");
            }
        }
        let mut mob = zombie(91, Vec3::new(0.5, 62., 3.9));
        mob.kind = "drowned".into();
        sim.entities.push(mob);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut combat = Combat::default();
        assert!(combat.prepare_defense(&s, &sim.world, 9.));
        let wait = combat.tick(&s, &sim.world, &NoTrust).unwrap();
        assert!(wait.sneak && !wait.moving() && !wait.sprint && !wait.attack_click);
        s.entities[0].pos.z = 2.6;
        let mut struck = false;
        for _ in 0..8 {
            s.tick += 1;
            s.millis += 50;
            assert!(combat.prepare_defense(&s, &sim.world, 9.));
            let c = combat.tick(&s, &sim.world, &NoTrust).unwrap();
            assert!(c.sneak && !c.moving() && !c.sprint);
            if c.attack_click {
                struck = true;
                break;
            }
        }
        assert!(struck);
        for hazard in ["trident", "pack", "wet", "falling", "injury", "too_deep", "no_progress"] {
            let mut bad = s.clone();
            let mut w = sim.world.clone();
            match hazard {
                "trident" => bad.entities[0].main_hand = Some("minecraft:trident".into()),
                "pack" => bad.entities.push(zombie(92, Vec3::new(0.5, 64., 9.))),
                "wet" => bad.in_water = true,
                "falling" => w.set(s.feet().down().down(), "air"),
                "injury" => bad.hurt_time = 1,
                "too_deep" => bad.entities[0].pos.y -= 1.,
                _ => bad.millis = 6_500,
            }
            assert!(!combat.prepare_defense(&bad, &w, 9.), "{hazard}");
        }
    }

    #[test]
    fn newly_equipped_axe_closes_without_exposing_the_shield_release() {
        for step in [0.105, 0.125] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, "stone_axe", 1);
            sim.give(38, "iron_chestplate", 1);
            sim.give(40, "shield", 1);
            sim.attack_strength_ticks = 0;
            sim.tick = 300;
            sim.entities.push(zombie(46, Vec3::new(0.5, 64., 7.1)));
            let mut combat = Combat::default();
            let mut guarded = false;
            for tick in 0..34 {
                let s = sim.snapshot();
                assert!(combat.prepare_defense(&s, &sim.world, 9.));
                let input = combat.tick(&s, &sim.world, &NoTrust).unwrap();
                assert!(!input.jump && input.forward >= 0.);
                guarded |= input.use_hold;
                let gap = s.pos.distance(s.entities[0].pos);
                assert!(gap > 2.35, "gave away the first hit at tick {tick}: {gap}");
                sim.apply(&input);
                if input.attack_click {
                    assert!(guarded && s.attack_strength >= 0.95 && !input.use_hold);
                    assert!(combat.last_block_tick.is_some_and(|t| s.tick-t >= 3));
                    assert_eq!(sim.attacks.last().unwrap().1, Some(46));
                    assert!(s.pos.z > 1.0, "no deliberate approach");
                    break;
                }
                sim.entities[0].pos.z -= step;
            }
            assert_eq!(sim.attacks.len(), 1);
        }
    }

    #[test]
    fn spider_knockback_does_not_drop_the_guard_during_axe_recharge() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_axe", 1);
        sim.give(38, "iron_chestplate", 1);
        sim.give(40, "shield", 1);
        sim.tick = 300;
        sim.entities.push(EntityInfo {
            kind: "minecraft:spider".into(), health: Some(16.), height: 0.9, width: 1.4,
            targeting_me: false, vel: Vec3::new(0., 0., -0.18),
            ..zombie(46, Vec3::new(0.5, 64., 3.))
        });
        let mut combat = Combat::default();
        let mut s = sim.snapshot();
        for _ in 0..8 {
            assert!(combat.prepare_defense(&s, &sim.world, 9.));
            let input = combat.tick(&s, &sim.world, &NoTrust).unwrap();
            if input.attack_click { break; }
            s.yaw = input.yaw.unwrap_or(s.yaw);
            s.pitch = input.pitch.unwrap_or(s.pitch);
            s.tick += 1;
            s.millis += 50;
        }
        assert_eq!(combat.last_swing_tick, Some(s.tick));
        s.tick += 4;
        s.millis += 200;
        s.attack_strength = 0.16;
        s.entities[0].vel.z = 0.18;
        s.entities[0].pos = s.pos.add(Vec3::new(0., 0.7, 2.15));
        s.entities[0].health = Some(7.);
        assert!(combat.prepare_defense(&s, &sim.world, 9.));
        let input = combat.tick(&s, &sim.world, &NoTrust).unwrap();
        assert!(input.use_hold && !input.attack_click && !input.jump && !input.sprint);
        assert_eq!(combat.state, "recharging");
    }

    #[test]
    fn shielded_axe_recharge_creates_room_only_on_an_open_level_lane() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, "stone_axe", 1);
            sim.give(38, "iron_chestplate", 1);
            sim.give(40, "shield", 1);
            sim.tick = 300;
            sim.entities.push(zombie(
                46,
                sim.pos.add(Vec3::new(1.8 * dx as f64, 0., 1.8 * dz as f64)),
            ));
            let mut s = sim.snapshot();
            s.attack_strength = 0.43;
            s.blocking = true;
            s.using_item = true;
            s.yaw = crate::geom::look_angles(s.eye(), s.entities[0].eye()).0;
            let defend = |s: &Snapshot, w: &GridWorld| {
                let mut combat = Combat::default();
                assert!(combat.prepare_defense(s, w, 9.));
                let input = combat.tick(s, w, &NoTrust).unwrap();
                assert!(input.use_hold && !input.attack_click && !input.jump && !input.sprint);
                input.forward
            };
            assert_eq!(defend(&s, &sim.world), -1.);
            let behind = s.feet().offset(-dx, 0, -dz);
            for (cell, id) in [
                (behind.down(), "air"),
                (behind.down(), "ice"),
                (behind, "lava"),
                (behind, "water"),
                (behind.up(), "stone"),
                (behind, "cobweb"),
            ] {
                let mut w = sim.world.clone();
                w.set(cell, id);
                assert_eq!(defend(&s, &w), 0., "{id}");
            }
            s.attack_strength = 0.88;
            assert_eq!(defend(&s, &sim.world), 0.);
            s.attack_strength = 0.43;
            s.entities[0].pos = sim.pos.add(Vec3::new(2.6 * dx as f64, 0., 2.6 * dz as f64));
            assert_eq!(defend(&s, &sim.world), 0.);
        }
    }

    #[test]
    fn proactive_walker_defense_releases_early_and_hits_without_a_jump() {
        for side in [-1., 1.] {
            for shield in [true, false] {
                let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
                sim.give(0, "iron_sword", 1);
                sim.give(37, "iron_leggings", 1);
                sim.give(38, "iron_chestplate", 1);
                if shield { sim.give(40, "shield", 1); }
                sim.entities.push(zombie(46, Vec3::new(0.5 + side, 64., 5.2)));
                let mut combat = Combat::default();
                let mut hit = false;
                for i in 0..24 {
                    let mut s = sim.snapshot();
                    s.attack_strength = 1.;
                    s.entity_reach = 3.;
                    s.tick = 300 + i;
                    s.millis = s.tick * 50;
                    let pos = Vec3::new(0.5 + side * 0.85, 64., 5.2 - 0.115 * i as f64);
                    s.entities[0].pos = pos;
                    sim.entities[0].pos = pos;
                    assert!(combat.prepare_defense(&s, &sim.world, 9.));
                    let input = combat.tick(&s, &sim.world, &NoTrust).unwrap();
                    assert!(!input.jump, "lost the charged opener at tick {i}");
                    if input.attack_click {
                        assert!(!input.use_hold && !input.moving());
                        assert!(pos.distance(s.pos) > 2.8, "late strike {i}");
                        assert!(combat.last_block_tick.is_none_or(|t| s.tick-t >= 3));
                        sim.apply(&input);
                        assert_eq!(sim.attacks.last().unwrap().1, Some(46));
                        hit = true;
                        break;
                    }
                    // Prescribed approach isolates aim and shield timing.
                    sim.blocking = input.use_hold;
                }
                assert!(hit);
            }
        }
    }

    #[test]
    fn exact_target_crits_and_attacks_with_cadence() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:diamond_sword", 1);
        sim.give(40, "minecraft:shield", 1);
        sim.entities.push(zombie(7, Vec3::new(0.5, 64.0, 3.2)));
        let mut combat = Combat::default();
        combat.start(CombatOrder {
            request_id: None,
            target: TargetSpec::Entity("z-7".into()),
            continuous: false,
            started_ms: 0,
            deadline_ms: None,
            rounds: 0,
            kills: 0,
            allow_aerial: false,
        });
        for _ in 0..200 {
            let s = sim.snapshot();
            let c = combat.tick(&s, &sim.world, &NoTrust).unwrap_or_default();
            sim.apply(&c);
        }
        assert!(sim.attacks.len() >= 8, "attacks {}", sim.attacks.len());
        // Attacks never come faster than the sword's 12.5-tick recharge.
        for w in sim.attacks.windows(2) {
            assert!(w[1].0 - w[0].0 >= 12, "{:?}", sim.attacks);
        }
        assert!(combat.crits > 0, "jumps for critical hits");
        assert!(
            sim.attacks.iter().filter(|(_, t)| *t == Some(7)).count() >= 4,
            "hits land on the target"
        );
    }

    #[test]
    fn axe_against_raised_shield() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:diamond_sword", 1);
        sim.give(3, "minecraft:diamond_axe", 1);
        let mut z = zombie(9, Vec3::new(0.5, 64.0, 2.8));
        z.kind = "minecraft:player".into();
        z.is_player = true;
        z.name = Some("Bob".into());
        z.blocking = true;
        sim.entities.push(z);
        let mut combat = Combat::default();
        combat.start(CombatOrder {
            request_id: None,
            target: TargetSpec::Player("Bob".into()),
            continuous: true,
            started_ms: 0,
            deadline_ms: None,
            rounds: 0,
            kills: 0,
            allow_aerial: false,
        });
        for _ in 0..40 {
            let s = sim.snapshot();
            let c = combat.tick(&s, &sim.world, &NoTrust).unwrap_or_default();
            sim.apply(&c);
        }
        assert_eq!(sim.selected, 3, "holds the axe against a blocking target");
        assert!(!sim.attacks.is_empty());
    }

    #[test]
    fn continuous_order_survives_pause_and_kill() {
        let mut combat = Combat::default();
        combat.start(CombatOrder {
            request_id: None,
            target: TargetSpec::Player("Bob".into()),
            continuous: true,
            started_ms: 0,
            deadline_ms: None,
            rounds: 0,
            kills: 0,
            allow_aerial: false,
        });
        combat.stop(false, "round_pause");
        assert!(combat.order.is_some() && combat.paused);
        combat.stop(true, "explicit_stop");
        assert!(combat.order.is_none());
    }

    #[test]
    fn guard_picks_threat_near_ward() {
        let mut s = Snapshot {
            pos: Vec3::new(0.0, 64.0, 0.0),
            millis: 1000,
            ..Default::default()
        };
        let mut ward = zombie(1, Vec3::new(2.0, 64.0, 0.0));
        ward.is_player = true;
        ward.hostile = false;
        ward.name = Some("Buddy".into());
        s.entities.push(ward);
        let mut z = zombie(2, Vec3::new(4.0, 64.0, 0.0));
        z.targeting_me = true;
        s.entities.push(z);
        s.entities.push(zombie(3, Vec3::new(30.0, 64.0, 0.0)));
        let mut neutral = zombie(4, s.entities[0].pos);
        neutral.kind = "minecraft:zombified_piglin".into();
        neutral.targeting_me = false;
        s.entities.push(neutral);
        let mut combat = Combat::default();
        combat.self_defense = false;
        combat.guard = Some(GuardOrder { ward: "Buddy".into() });
        assert_eq!(combat.choose_target(&s, &NoTrust).map(|e| e.id), Some(2));
    }
}
