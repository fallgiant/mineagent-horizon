//! Opportunistic sheep shearing during idle Overworld handoffs.
//! Short flat approaches only. No attacks, edits or inferred fleece receipt.
use super::*;
use crate::{
    blocks::Fluid,
    geom::{Vec3, look_angles, view_vector, wrap_degrees, yaw_of},
    snapshot::{Controls, Crosshair, EntityInfo, InvOp},
};

const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];
pub(crate) const TARGET: u32 = 6;

fn wool(s: &Snapshot) -> u32 {
    COLORS
        .iter()
        .map(|color| s.count(&format!("{color}_wool")))
        .sum()
}
pub(super) fn beds(s: &Snapshot) -> u32 {
    COLORS
        .iter()
        .map(|color| s.count(&format!("{color}_bed")))
        .sum()
}
pub(crate) fn stocked(s: &Snapshot) -> bool {
    beds(s)
        + COLORS
            .iter()
            .map(|color| s.count(&format!("{color}_wool")) / 3)
            .sum::<u32>()
        >= TARGET
}

fn safe(s: &Snapshot) -> bool {
    safe_context(s) && s.on_ground && !s.using_item && !s.sprinting
}

fn safe_context(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.creative
        && !s.dead
        && !s.screen_open
        && s.menu.is_none()
        && short(&s.dimension) == "overworld"
        && s.sleeping_head.is_none()
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.in_lava
        && !s.in_water
        && !s.eye_in_water
        && !s.on_fire
        && s.health >= 18.
        && s.food >= 18
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && s.pos.is_finite()
        && s.vel.is_finite()
        && s.yaw.is_finite()
        && s.pitch.is_finite()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (!e.pos.is_finite()
                        || (e.hostile
                            || e.targeting_me
                            || e.fuse_lit
                            || matches!(
                                e.short_kind(),
                                "arrow" | "fireball" | "small_fireball" | "trident"
                            ))
                            && e.pos.distance_sqr(s.pos) < 256.)
        })
}

fn dry(w: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
    let d = to.sub(from);
    if from.block().y != to.block().y || d.length() > 4.75 {
        return false;
    }
    let steps = (d.length() * 4.).ceil().max(1.) as i32;
    (0..=steps).all(|i| {
        let q = from.add(d.scale(i as f64 / steps as f64)).block();
        [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                let p = q.offset(x, 0, z);
                w.block(p.down()).is_some_and(|b| {
                    b.full()
                        && b.standable()
                        && !b.falls
                        && !b.dangerous
                        && !b.unsafe_floor
                        && b.fluid == Fluid::None
                        && !b.id.ends_with("ice")
                        && b.id != "slime_block"
                }) && [p, p.up()].into_iter().all(|v| {
                    w.block(v).is_some_and(|b| {
                        b.passable()
                            && !b.climbable
                            && !b.dangerous
                            && b.fluid == Fluid::None
                            && !matches!(
                                b.id.as_str(),
                                "nether_portal" | "end_portal" | "sweet_berry_bush" | "powder_snow"
                            )
                    })
                })
            })
    })
}

fn eligible(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo, range: f64) -> bool {
    e.alive
        && e.kind == "minecraft:sheep"
        && e.id > 0
        && !e.uuid.is_empty()
        && !e.hostile
        && !e.is_player
        && !e.tamed
        && !e.custom_named
        && !e.targeting_me
        && e.name
            .as_deref()
            .is_none_or(|n| n.eq_ignore_ascii_case("sheep") || n == e.kind)
        && (0.85..=1.1).contains(&e.width)
        && (1.2..=1.7).contains(&e.height)
        && e.pos.distance(s.pos) <= range
        && s.entity_reach >= 2.75
        && !s.entities.iter().any(|other| {
            !std::ptr::eq(e, other)
                && (other.id == e.id
                    || other.uuid == e.uuid
                    || other.alive
                        && (other.tamed || other.custom_named || other.short_kind() == "item")
                        && other.pos.distance_sqr(e.pos) < 9.)
        })
        && crate::combat::line_of_sight(w, s.eye(), e.eye())
        && dry(w, s.pos, e.pos)
}

// A lone animal must already be in reach. For a visible flock permit
// a short straight approach, never a navigation task or a moving chase.
fn opportunity<'a>(
    s: &'a Snapshot,
    w: &dyn BlockView,
    tried: &[String],
    follow: bool,
) -> Option<&'a EntityInfo> {
    let mut nearest: Option<&EntityInfo> = None;
    let mut count = 0;
    for e in s
        .entities
        .iter()
        .filter(|e| e.short_kind() == "sheep" && e.pos.distance_sqr(s.pos) <= 4.75 * 4.75)
        .take(8)
    {
        if tried.contains(&e.uuid) || !eligible(s, w, e, 4.75) {
            continue;
        }
        count += 1;
        if nearest.is_none_or(|other| e.pos.distance_sqr(s.pos) < other.pos.distance_sqr(s.pos)) {
            nearest = Some(e);
        }
    }
    nearest.filter(|e| count > 1 || e.pos.distance(s.pos) <= if follow { 4. } else { 2.75 })
}

fn shears_slot(s: &Snapshot) -> Option<usize> {
    s.inventory.iter().take(36).position(|it| {
        it.as_ref().is_some_and(|i| {
            i.short() == "shears" && i.count == 1 && i.durability_left().is_none_or(|n| n > 1)
        })
    })
}

fn room(s: &Snapshot) -> bool {
    s.inventory.iter().take(36).filter(|v| v.is_none()).count() >= 5 && !stocked(s)
}

// Never commission an iron trip for shears. Reserve missing bucket and
// ignition costs, a replacement pick and all early defensive equipment.
pub(super) fn craft(survey: &Survey<'_>, args: &Json, events: &EventStore) -> Option<Json> {
    supply(survey, args, events, false)
}

// The food planner already preferred any ready meal, armor craft or
// gather. Use this handoff only before the first chestplate, with no
// need for another iron search just to pay for shears.
pub(super) fn hunt_supply(survey: &Survey<'_>, args: &Json, events: &EventStore) -> Option<Json> {
    let s = survey.s;
    let usable = |id: &str, left| {
        s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short() == id && i.durability_left().is_some_and(|n| n >= left))
    };
    if !survey.fast_start
        || !survey.survey_lakes
        || !safe(s)
        || s.health < 20.
        || s.food != 20
        || s.feet().y < 48
        || !(4..8).contains(&s.count("iron_ingot"))
        || s.count("raw_iron") > 0
        || s.count("iron_chestplate") + s.count("diamond_chestplate") > 0
        || s.count("bucket") + s.count("water_bucket") + s.count("flint_and_steel") > 0
        || !usable("stone_pickaxe", 32)
        || !usable("stone_axe", 12)
        || s.count("crafting_table") == 0
        || s.count("furnace") == 0
        || !survey.stock.iter().any(|(id, count)| {
            *count > 0
                && workshop::automatic_fuel(id, "minecraft:mutton")
                && workshop::burn_ticks(id).is_some_and(|n| n >= 200)
        })
        || s.entities
            .iter()
            .filter(|e| e.short_kind() == "sheep" && e.pos.distance_sqr(s.pos) <= 4.75 * 4.75)
            .take(8)
            .filter(|e| eligible(s, survey.world, e, 4.75))
            .take(2)
            .count()
            < 2
    {
        return None;
    }
    let step = supply(survey, args, events, true)?;
    // Use actual displacement while the shears are crafted. Client mob
    // velocity can be zero while interpolated entity positions are changing.
    let flock: Vec<_> = s
        .entities
        .iter()
        .filter(|e| e.short_kind() == "sheep" && e.pos.distance(s.pos) <= 4.75)
        .take(8)
        .filter(|e| eligible(s, survey.world, e, 4.75))
        .map(|e| {
            Json::obj()
                .with("id", e.id)
                .with("uuid", e.uuid.as_str())
                .with("range", e.pos.distance(s.pos))
        })
        .collect();
    Some(step.with("huntShears", true).with("flock", flock))
}

fn supply(survey: &Survey<'_>, args: &Json, events: &EventStore, hunt: bool) -> Option<Json> {
    let s = survey.s;
    // A working iron-tier pick already covers the conventional fallback.
    // Keep the entire replacement budget if durability is low or unknown.
    let pick = s.inventory.iter().take(36).flatten().any(|it| {
        it.count > 0 && pick_tier(it.short()) >= 3 && it.durability_left().is_some_and(|n| n >= 128)
    });
    let iron = 2 + if pick { 0 } else { 3 };
    if args.b("creditsRun") != Some(true)
        || args.b("freshWorld") != Some(true)
        || args.b("endBeds") == Some(false)
        || !survey.can_cast
        || s.count("shears") > 0
        || !safe(s)
        || !room(s)
        || !hunt
            && (s.count("shield") == 0
                || s.count("iron_chestplate") + s.count("diamond_chestplate") == 0
                || survey.prepared_food() < TRAVEL_MINIMUM
                || s.count("iron_ingot")
                    < iron
                        + if s.count("ender_eye") >= 12 {
                            0
                        } else {
                            survey.lake_iron()
                        })
        || events
            .events
            .iter()
            .rev()
            .take_while(|e| !matches!(e.kind.as_str(), "world_left" | "world_joined"))
            .any(|e| {
                e.data.b("shearSupply") == Some(true)
                    || e.data
                        .get("next")
                        .is_some_and(|n| n.b("shearSupply") == Some(true))
            })
    {
        return None;
    }
    let r = workshop::find_recipe(s, "shears")?;
    if !r.fits_2x2()
        || r.result_count != 1
        || r.ingredients.len() != 2
        || !r
            .ingredients
            .iter()
            .all(|v| v.len() == 1 && short(&v[0]) == "iron_ingot")
        || !workshop::can_craft(r, &survey.stock)
        || opportunity(s, survey.world, &[], false).is_none()
    {
        return None;
    }
    Some(
        gain(
            "craft",
            "Use two spare ingots for nearby wool.",
            "crafting.craft",
            Json::obj()
                .with("item", "minecraft:shears")
                .with("count", 1)
                .with("recipeId", r.id.as_str())
                .with("autoCraftingTable", false)
                .with("closeAfter", true),
            "shears",
            1,
        )
        .with("shearSupply", true),
    )
}

struct Stop {
    id: i32,
    uuid: String,
    start: u64,
    origin: Vec3,
    approach: Option<Vec3>,
    original: u8,
    moved: bool,
    clicked: Option<(u64, Vec3, u32)>,
    drops: Vec<i32>,
    first_gain: Option<u64>,
    pause_since: Option<u64>,
    hunt: bool,
    intercept: bool,
}

// Only the initial cluster may establish identity. Once pinned, a stack
// can travel outside its spawn sphere in flight or while settling.
fn tracked_drop(e: &EntityInfo, at: Vec3, ids: &[i32]) -> bool {
    e.alive
        && e.short_kind() == "item"
        && e.pos.is_finite()
        && (e.pos.distance(at) < 1.75
            || ids.contains(&e.id)
                && e.pos.sub(at).horizontal_length() <= 2.25
                && (e.pos.y - at.y).abs() <= 2.25)
}

#[derive(Default)]
pub(crate) struct Fleece {
    stop: Option<Stop>,
    tried: Vec<String>,
    clicks: u32,
    received: u32,
    hunt_stop: Option<(u64, Vec3)>,
    receding: Option<(i32, String)>,
    receipts: Vec<Json>,
    last_drop: Option<Json>,
    after: u64,
    status: Option<&'static str>,
}

impl Fleece {
    pub(crate) fn report(&self) -> Json {
        Json::obj()
            .with("status", self.status.unwrap_or("idle"))
            .with("attempts", self.tried.len() as u32)
            .with("clicks", self.clicks)
            .with("woolGained", self.received)
            .with("receipts", self.receipts.clone())
            .with("lastDrop", self.last_drop.clone().unwrap_or(Json::Null))
    }
    fn finish(&mut self, s: &Snapshot, status: &'static str) -> Option<Controls> {
        self.status = Some(status);
        self.after = s.tick.saturating_add(10);
        let a = self.stop.take()?;
        (a.original != s.selected
            && a.original < 9
            && s.held().is_some_and(|i| i.short() == "shears"))
        .then_some(Controls {
            active: true,
            select: Some(a.original),
            ..Controls::idle()
        })
    }
    pub(crate) fn campaign_tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        events: &EventStore,
    ) -> Option<Controls> {
        // Only a verified craft for this hunt can briefly preempt food.
        // The receipt's timestamp is absolute, never renewed by a pickup.
        if self.hunt_stop.is_none()
            && shears_slot(s).is_some()
            && let Some(receipt) = events
                .events
                .iter()
                .rev()
                .take(32)
                .take_while(|e| {
                    !matches!(e.kind.as_str(), "world_left" | "world_joined")
                        && s.millis.saturating_sub(e.at_ms) < 5_000
                })
                .find(|e| e.kind == "mission_step_verified" && e.data.b("huntShears") == Some(true))
        {
            self.hunt_stop = Some((receipt.at_ms, s.pos));
            self.receding = receipt
                .data
                .get("flock")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(|seen| {
                    let e = s.entity(i32::try_from(seen.i("id")?).ok()?)?;
                    let gain = e.pos.distance(s.pos) - seen.f("range")?;
                    (seen.s("uuid") == Some(e.uuid.as_str())
                        && (0.18..=1.75).contains(&gain)
                        && eligible(s, w, e, 4.75))
                    .then_some((gain, e))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, e)| (e.id, e.uuid.clone()));
        }
        self.tick(s, w, stage)
    }
    pub(crate) fn tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Controls> {
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("endBeds") == Some(false)
            || !stage.b("allowBreak").unwrap_or(true)
            || !stage.b("allowPlace").unwrap_or(true)
            || !safe_context(s)
        {
            if self.stop.take().is_some() {
                self.status = Some("interrupted");
            }
            return None;
        }
        // A fresh forward tap to close on ejected wool can latch sprint
        // after the approach. Release all input while it clears, without
        // yielding to crafting or forgetting the click. Never extend a
        // pickup window, chase a falling player, or defer real danger.
        let closing = self
            .stop
            .as_ref()
            .is_some_and(|a| a.intercept && a.approach.is_some());
        if !s.on_ground || s.using_item || (s.sprinting && !closing) {
            let a = self.stop.as_mut()?;
            if let Some((tick, _, _)) = a.clicked
                && (tick..tick.saturating_add(24)).contains(&s.tick)
                && s.pos.distance(a.origin) <= 2.6
                && (s.pos.y - a.origin.y).abs() < 0.075
                && s.vel.y.abs() < 0.13
                && dry(w, s.pos, s.pos)
                && s.tick.saturating_sub(*a.pause_since.get_or_insert(s.tick)) < 3
            {
                self.status = Some(if s.sprinting {
                    "braking_sprint"
                } else if s.using_item {
                    "releasing_use"
                } else {
                    "checking_footing"
                });
                return Some(Controls {
                    active: true,
                    ..Controls::idle()
                });
            }
            self.stop = None;
            self.status = Some("interrupted_motion");
            return None;
        }
        let follow = self.status == Some("collected") && s.tick.saturating_sub(self.after) <= 4;
        let hunt = self.hunt_stop.filter(|&(start, origin)| {
            s.food == 20
                && s.health >= 20.
                && s.millis.checked_sub(start).is_some_and(|dt| dt < 5_000)
                && s.pos.distance(origin) <= if self.receding.is_some() { 5.75 } else { 4.75 }
        });
        if self.hunt_stop.is_some()
            && hunt.is_none()
            && self.stop.as_ref().is_some_and(|stop| stop.hunt)
        {
            return self.finish(s, "hunt_expired");
        }
        if self.stop.is_none() {
            // Inertia after a pickup can last longer than the hotbar
            // restore. Recheck the nearby flock for at most four ticks.
            if self.status == Some("collected")
                && s.tick >= self.after
                && s.tick - self.after < 4
                && s.vel.horizontal_length() > 0.1
                && self.tried.len() < 12
                && room(s)
                && shears_slot(s).is_some()
                && opportunity(s, w, &self.tried, follow).is_some()
            {
                return Some(Controls {
                    active: true,
                    ..Controls::idle()
                });
            }
            if self.tried.len() >= 12
                || s.tick < self.after
                || shears_slot(s).is_none()
                || !room(s)
                || s.vel.horizontal_length() > 0.1
                || s.selected > 8
                || (hunt.is_none() || self.tried.len() >= 3)
                    && s.inventory
                        .iter()
                        .take(36)
                        .flatten()
                        .filter(|it| it.short() != "chicken")
                        .filter_map(|it| food_value(&it.id).map(|v| v.0 * it.count))
                        .sum::<u32>()
                        < TRAVEL_MINIMUM
            {
                return None;
            }
            let nearest = opportunity(s, w, &self.tried, follow)?;
            let moving = self.receding.as_ref().and_then(|(id, uuid)| {
                s.entity(*id).filter(|e| {
                    hunt.is_some()
                        && self.tried.is_empty()
                        && &e.uuid == uuid
                        && e.pos.distance(s.pos) <= nearest.pos.distance(s.pos) + 1.5
                        && eligible(s, w, e, 4.75)
                })
            });
            let e = moving.unwrap_or(nearest);
            if hunt.is_some_and(|(_, origin)| e.pos.distance(origin) > 4.75) {
                return None;
            }
            self.tried.push(e.uuid.clone());
            self.stop = Some(Stop {
                id: e.id,
                uuid: e.uuid.clone(),
                start: s.tick,
                origin: s.pos,
                approach: (e.pos.distance(s.pos) > 2.75
                    || self.received > 0 && e.pos.distance(s.pos) > 1.65)
                    .then_some(e.pos),
                original: s.selected,
                moved: false,
                clicked: None,
                drops: Vec::new(),
                first_gain: None,
                pause_since: None,
                hunt: hunt.is_some(),
                intercept: moving.is_some(),
            });
        }
        let a = self.stop.as_mut()?;
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        if let Some((tick, at, before)) = a.clicked {
            a.pause_since = None;
            if s.tick == tick {
                return Some(c);
            }
            if s.tick < tick || s.tick - tick > 24 || s.pos.distance(a.origin) > 2.6 {
                return self.finish(s, "unconfirmed");
            }
            let gained = wool(s).saturating_sub(before);
            if (1..=3).contains(&gained) {
                // Separate wool entities can reach the player on adjacent
                // ticks. Keep the original inventory baseline until settled.
                let first = *a.first_gain.get_or_insert(s.tick);
                let outstanding = s
                    .entities
                    .iter()
                    .any(|e| a.drops.contains(&e.id) && tracked_drop(e, at, &a.drops));
                if gained < 3
                    && !outstanding
                    && s.tick.saturating_sub(first) < 4
                    && s.tick.saturating_sub(tick) < 24
                {
                    self.status = Some("settling_wool");
                    return Some(c);
                }
                if !outstanding || s.tick.saturating_sub(tick) >= 24 || gained == 3 {
                    // A monitor can miss the entire interval between one
                    // confirmed pickup and the next click. Retain the observed
                    // inventory baselines, never a count inferred from shears.
                    self.receipts.push(
                        Json::obj()
                            .with("id", a.id)
                            .with("uuid", a.uuid.clone())
                            .with("clickTick", tick)
                            .with("pickupTick", first)
                            .with("settledTick", s.tick)
                            .with("woolBefore", before)
                            .with("woolAfter", before + gained)
                            .with("position", a.origin.block().arr()),
                    );
                    self.received += gained;
                    let restore = self.finish(s, "collected");
                    // A campaign can issue a long walk immediately after a
                    // handoff. Give a second sheep already in reach a chance
                    // before that walk, without waiting for a herd to arrive.
                    if self.tried.len() < 12
                        && room(s)
                        && opportunity(s, w, &self.tried, true).is_some()
                    {
                        self.after = s.tick;
                        return Some(restore.unwrap_or(c));
                    }
                    return restore;
                }
            }
            if gained > 3 {
                return self.finish(s, "unconfirmed");
            }
            // Vanilla can eject several separate stacks. Track only
            // the first small cluster. Never retarget a replacement ID.
            let drops: Vec<_> = s
                .entities
                .iter()
                .filter(|e| tracked_drop(e, at, &a.drops))
                .take(4)
                .collect();
            if let Some(drop) = drops.iter().min_by(|a, b| {
                a.pos
                    .distance_sqr(s.pos)
                    .total_cmp(&b.pos.distance_sqr(s.pos))
            }) {
                if drops.len() > 3
                    || drops.iter().any(|e| e.id <= 0)
                    || a.drops.is_empty() && s.tick.saturating_sub(tick) > 6
                    || !a.drops.is_empty() && drops.iter().any(|e| !a.drops.contains(&e.id))
                {
                    return self.finish(s, "ambiguous_drop");
                }
                if a.drops.is_empty() {
                    a.drops.extend(drops.iter().map(|e| e.id));
                }
                let delta = drop.pos.sub(s.pos).horizontal();
                // Ejected wool can still be airborne. Validate the flat
                // ground under it, never steer up a slope or into a pit.
                let landing = Vec3::new(drop.pos.x, s.pos.y, drop.pos.z);
                // Inventory pickup has a radius. The item itself can land
                // beyond our allowed displacement while the near side can
                // still be reached. Preserve the 2.6-block travel limit,
                // including a margin for the last step and braking.
                let distance = delta.length();
                let intercept = landing.sub(delta.normalize().scale(0.85));
                let action = if distance <= 0.7 {
                    "waiting_pickup"
                } else if distance > 3.5
                    || intercept.distance(a.origin) > 2.45
                    || s.pos.distance(a.origin) >= 2.30
                {
                    "drop_out_of_range"
                } else if !(0.0..=2.0).contains(&(drop.pos.y - s.pos.y)) || !dry(w, s.pos, landing)
                {
                    "unsafe_drop"
                } else {
                    let yaw = yaw_of(delta);
                    c.yaw = Some(yaw);
                    if wrap_degrees(yaw - s.yaw).abs() < 8. && s.vel.horizontal_length() < 0.17 {
                        c.forward = 1.;
                    }
                    "closing_drop"
                };
                self.status = Some(action);
                self.last_drop = Some(
                    Json::obj()
                        .with("id", drop.id)
                        .with("tick", s.tick)
                        .with("age", s.tick - tick)
                        .with("distance", distance)
                        .with("action", action)
                        .with("fromClick", landing.distance(a.origin))
                        .with("moved", s.pos.distance(a.origin))
                        .with("height", drop.pos.y - s.pos.y)
                        .with("walking", c.forward > 0.),
                );
            } else if a.drops.is_empty() && s.tick.saturating_sub(tick) > 6 {
                return self.finish(s, "no_drop");
            } else if !a.drops.is_empty() {
                self.status = Some("awaiting_pickup_receipt");
            }
            return Some(c);
        }
        if let Some(at) = a.approach {
            let Some(e) = s.entity(a.id).filter(|e| {
                e.uuid == a.uuid
                    && eligible(s, w, e, 4.75)
                    && (e.pos.distance(at) <= 0.6
                        || e.pos.distance(s.pos) <= 2.75
                        || a.intercept
                            && e.pos.distance(at) <= 2.4
                            && e.pos.distance(s.pos) <= a.origin.distance(at) + 0.25)
            }) else {
                return self.finish(s, "lost_target");
            };
            if shears_slot(s).is_none()
                || s.tick.saturating_sub(a.start) >= 22
                || s.pos.distance(a.origin) > if a.intercept { 4.25 } else { 2.85 }
            {
                return self.finish(s, "approach_expired");
            }
            let delta = e.pos.sub(s.pos).horizontal();
            // Closing the extra block before shearing keeps the ejected
            // wool near pickup range. If the sheep moved into reach on
            // its own, stop immediately instead of following the motion.
            if a.intercept
                && self.status != Some("braking_intercept")
                && delta.length() > 2.1
                && s.pos.distance(a.origin) < 3.9
            {
                // Close only on the verified flat corridor. Brake in reach;
                // no sprint through a click, chase renewal or horizon change.
                let yaw = yaw_of(delta);
                c.yaw = Some(yaw);
                if wrap_degrees(yaw - s.yaw).abs() < 8. {
                    c.forward = 1.;
                    c.sprint = true;
                }
                self.status = Some("intercepting_flock");
                return Some(c);
            }
            if !a.intercept
                && delta.length() > 1.5
                && e.pos.distance(at) <= 0.6
                && s.pos.distance(a.origin) < 2.5
            {
                let yaw = yaw_of(delta);
                c.yaw = Some(yaw);
                if wrap_degrees(yaw - s.yaw).abs() < 8. && s.vel.horizontal_length() < 0.22 {
                    c.forward = 1.;
                }
                self.status = Some("approaching_flock");
                return Some(c);
            }
            if s.sprinting || s.vel.horizontal_length() > 0.08 {
                if a.intercept {
                    self.status = Some("braking_intercept");
                }
                return Some(c);
            }
            a.approach = None;
            a.start = s.tick;
            a.origin = s.pos;
        }
        if s.pos.distance(a.origin) > 0.35 {
            return self.finish(s, "displaced_while_aiming");
        }
        if s.tick.saturating_sub(a.start) > 14 {
            let reason = if !matches!(s.crosshair, Some(Crosshair::Entity { id }) if id == a.id) {
                "crosshair_expired"
            } else if shears_slot(s) != Some(s.selected as usize) {
                "equip_expired"
            } else {
                "aim_expired"
            };
            return self.finish(s, reason);
        }
        let Some(e) = s
            .entity(a.id)
            .filter(|e| e.uuid == a.uuid && eligible(s, w, e, 2.75))
        else {
            return self.finish(s, "lost_target");
        };
        let Some(slot) = shears_slot(s) else {
            return self.finish(s, "no_shears");
        };
        if slot >= 9 {
            if !a.moved {
                let Some(hotbar) = (0..9)
                    .filter(|&n| n != a.original as usize)
                    .find(|&n| s.item(n).is_none_or(|i| is_throwaway(&i.id)))
                else {
                    return self.finish(s, "no_hotbar");
                };
                a.moved = true;
                c.inventory.push(InvOp::Swap {
                    index: slot,
                    hotbar: hotbar as u8,
                });
            }
            self.status = Some("equipping");
            return Some(c);
        }
        let (yaw, pitch) = look_angles(s.eye(), e.pos.add(Vec3::new(0., e.height * 0.6, 0.)));
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        self.status = Some("aiming");
        if s.selected != slot as u8 {
            c.select = Some(slot as u8);
        } else if s.tick > a.start
            && matches!(s.crosshair,Some(Crosshair::Entity{id}) if id==a.id)
            && s.yaw.is_finite()
            && s.pitch.is_finite()
            && e.aabb()
                .ray_hit(s.eye(), view_vector(s.yaw, s.pitch))
                .is_some_and(|distance| distance <= s.entity_reach)
        {
            // A close sheep can move several degrees per tick while
            // remaining under the cursor. Keep the verified ray through
            // the click instead of rotating onto an unverified one.
            c.yaw = Some(s.yaw);
            c.pitch = Some(s.pitch);
            c.use_click = true;
            a.clicked = Some((s.tick, e.pos, wool(s)));
            self.last_drop = None;
            self.clicks += 1;
            self.status = Some("awaiting_wool");
        }
        Some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::{Item, RecipeInfo},
    };

    fn field() -> (Snapshot, GridWorld, Json) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.entity_reach = 3.;
        s.health = 20.;
        s.food = 20;
        s.selected = 0;
        s.inventory[0] = Some(Item::new("shears", 1));
        s.inventory[1] = Some(Item::new("cooked_beef", 2));
        s.entities = vec![EntityInfo {
            id: 12,
            uuid: "sheep-12".into(),
            kind: "minecraft:sheep".into(),
            alive: true,
            width: 0.9,
            height: 1.3,
            pos: Vec3::new(2.5, 64., 0.5),
            ..Default::default()
        }];
        (
            s,
            sim.world,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }
    #[test]
    fn shearing_requires_actual_crosshair_then_counts_only_wool_gains() {
        let (mut s, w, a) = field();
        let mut f = Fleece::default();
        let aim = f.tick(&s, &w, &a).unwrap();
        assert!(!aim.use_click && !aim.attack_click);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.tick += 1;
        s.crosshair = Some(Crosshair::Entity { id: 11 });
        assert!(!f.tick(&s, &w, &a).unwrap().use_click);
        s.tick += 1;
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        let click = f.tick(&s, &w, &a).unwrap();
        assert!(click.use_click && !click.attack_click && !click.moving());
        let at = s.entities[0].pos;
        for id in [51, 52] {
            s.entities.push(EntityInfo {
                id,
                alive: true,
                kind: "minecraft:item".into(),
                pos: at,
                ..Default::default()
            });
        }
        s.tick += 1;
        let collect = f.tick(&s, &w, &a).unwrap();
        assert!(collect.forward > 0. && !collect.use_click && !collect.attack_click);
        assert_eq!(f.report().i("woolGained"), Some(0));
        s.tick += 10;
        s.entities.truncate(1);
        s.inventory[2] = Some(Item::new("gray_wool", 1));
        assert!(
            f.tick(&s, &w, &a)
                .is_some_and(|c| !c.moving() && !c.use_click)
        );
        s.tick += 1;
        s.inventory[2] = Some(Item::new("gray_wool", 2));
        assert!(
            f.tick(&s, &w, &a)
                .is_some_and(|c| !c.moving() && !c.use_click)
        );
        s.tick += 3;
        assert!(f.tick(&s, &w, &a).is_none());
        assert_eq!(f.report().i("woolGained"), Some(2));
        s.tick += 100;
        assert!(f.tick(&s, &w, &a).is_none());
        assert_eq!(f.clicks, 1);
    }
    #[test]
    fn close_moving_sheep_needs_a_current_hit_not_a_stationary_center() {
        let (mut s, w, a) = field();
        let mut f = Fleece::default();
        s.entities[0].pos.x = s.pos.x + 1.1;
        let aim = f.tick(&s, &w, &a).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        // A stale ID alone cannot justify clicking if the animal moved
        // outside the actual ray between feed and inventory snapshots.
        s.tick += 1;
        s.entities[0].pos.z += 0.6;
        assert!(!f.tick(&s, &w, &a).unwrap().use_click);
        s.tick += 1;
        s.entities[0].pos.z = s.pos.z + 0.13;
        let center = yaw_of(s.entities[0].pos.sub(s.pos));
        assert!(wrap_degrees(center - s.yaw).abs() > 2.);
        let click = f.tick(&s, &w, &a).unwrap();
        assert!(click.use_click && !click.attack_click && !click.moving());
        assert_eq!((click.yaw, click.pitch), (Some(s.yaw), Some(s.pitch)));
        assert_eq!(f.clicks, 1);
        assert!(f.receipts.is_empty());
    }

    #[test]
    fn no_fleece_means_one_attempt_and_no_chase() {
        let (mut s, w, a) = field();
        let mut f = Fleece::default();
        let aim = f.tick(&s, &w, &a).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().use_click);
        s.tick += 7;
        assert!(f.tick(&s, &w, &a).is_none());
        assert_eq!(f.status, Some("no_drop"));
        s.tick += 200;
        assert!(f.tick(&s, &w, &a).is_none());
        assert_eq!(f.received, 0);
    }
    #[test]
    fn no_shearing_on_unsafe_or_unapproved_routes() {
        for why in [
            "online", "named", "pet", "baby", "player", "edge", "disabled", "optout", "far",
            "reserve", "hurt", "food",
        ] {
            let (mut s, mut w, mut a) = field();
            match why {
                "online" => s.integrated = false,
                "named" => s.entities[0].custom_named = true,
                "pet" => s.entities[0].tamed = true,
                "baby" => s.entities[0].height = 0.9,
                "player" => s.entities.push(EntityInfo {
                    is_player: true,
                    ..Default::default()
                }),
                "edge" => w.set(BlockPos::new(1, 63, 0), "water"),
                "disabled" => a.set("freshWorld", false),
                "optout" => a.set("endBeds", false),
                "far" => s.entities[0].pos.x += 1.,
                "reserve" => s.inventory[2] = Some(Item::new("blue_wool", 18)),
                "hurt" => s.hurt_time = 2,
                _ => s.food = 15,
            }
            assert!(Fleece::default().tick(&s, &w, &a).is_none(), "{why}");
        }
    }
    fn flock() -> (Snapshot, GridWorld, Json) {
        let (mut s, w, a) = field();
        s.entities[0].pos.x = 4.5;
        let mut other = s.entities[0].clone();
        other.pos.z += 1.;
        other.id = 13;
        other.uuid = "sheep-13".into();
        s.entities.push(other);
        (s, w, a)
    }

    #[test]
    fn dry_flock_approach_stops_short_and_rechecks_for_next_wool() {
        let (mut s, w, a) = flock();
        let mut f = Fleece::default();
        let turn = f.tick(&s, &w, &a).unwrap();
        assert!(!turn.use_click);
        s.yaw = turn.yaw.unwrap();
        s.tick += 1;
        let walk = f.tick(&s, &w, &a).unwrap();
        assert!(walk.forward > 0. && !walk.use_click && !walk.attack_click);
        s.pos.x += 2.6;
        s.tick += 10;
        let aim = f.tick(&s, &w, &a).unwrap();
        assert!(!aim.moving() && !aim.use_click);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().use_click);
        s.inventory[2] = Some(Item::new("white_wool", 3));
        s.tick += 10;
        assert!(!f.tick(&s, &w, &a).unwrap().use_click);
        s.tick += 1;
        let follow = f.tick(&s, &w, &a).unwrap();
        assert!(!follow.use_click && !follow.moving());
        assert_eq!(f.stop.as_ref().unwrap().id, 13);
        assert_eq!(f.received, 3);
        assert_eq!(f.receipts[0].i("woolBefore"), Some(0));
        assert_eq!(f.receipts[0].i("woolAfter"), Some(3));
        assert_eq!(f.receipts[0].s("uuid"), Some("sheep-12"));
    }

    #[test]
    fn a_sheep_walking_into_reach_stops_approach_instead_of_losing_the_flock() {
        let (mut s, w, a) = flock();
        let mut f = Fleece::default();
        s.yaw = f.tick(&s, &w, &a).unwrap().yaw.unwrap();
        s.tick += 3;
        s.entities[0].pos.x -= 1.5;
        let aim = f.tick(&s, &w, &a).unwrap();
        assert!(!aim.moving() && !aim.use_click);
        assert_eq!(f.status, Some("aiming"));
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().use_click);
    }

    #[test]
    fn split_airborne_drops_use_dry_landing_and_require_inventory_confirmation() {
        let (mut s, mut w, a) = field();
        let mut f = Fleece::default();
        let aim = f.tick(&s, &w, &a).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().use_click);
        s.entities.push(EntityInfo {
            id: 57,
            alive: true,
            kind: "minecraft:item".into(),
            pos: Vec3::new(2.5, 65.2, 0.5),
            ..Default::default()
        });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().forward > 0.);
        w.set(BlockPos::new(2, 63, 0), "water");
        s.inventory[2] = Some(Item::new("white_wool", 1));
        s.tick += 5;
        assert!(!f.tick(&s, &w, &a).unwrap().moving());
        assert!(f.receipts.is_empty());
        s.entities.pop();
        s.inventory[2] = Some(Item::new("white_wool", 2));
        s.tick += 5;
        f.tick(&s, &w, &a);
        assert_eq!(f.receipts.len(), 1);
        assert_eq!(f.receipts[0].i("woolAfter"), Some(2));
    }

    fn clicked_flock() -> (Fleece, Snapshot, GridWorld, Json) {
        let (mut s, w, a) = flock();
        s.pos.x += 2.5;
        s.inventory[2] = Some(Item::new("white_wool", 4));
        let mut f = Fleece::default();
        let aim = f.tick(&s, &w, &a).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &a).unwrap().use_click);
        (f, s, w, a)
    }

    #[test]
    fn pinned_wool_can_drift_beyond_the_spawn_sphere_without_extending_travel() {
        for outcome in ["pickup", "lost", "replacement", "pit", "too_far"] {
            let (mut f, mut s, mut w, a) = clicked_flock();
            let origin = s.pos;
            s.entities.push(EntityInfo {
                id: 57,
                alive: true,
                kind: "minecraft:item".into(),
                pos: origin.add(Vec3::new(3., 0.5, 0.)),
                ..Default::default()
            });
            s.tick += 1;
            let approach = f.tick(&s, &w, &a).unwrap();
            assert!(approach.forward > 0. && !approach.use_click);
            assert!(f.receipts.is_empty());
            s.tick += 4;
            s.pos.x += 0.6;
            let drop = s.entities.last_mut().unwrap();
            drop.pos = origin.add(Vec3::new(3.15, 1.25, 0.));
            match outcome {
                "pit" => w.set(drop.pos.block().offset(0, -2, 0), "water"),
                "too_far" => drop.pos.x += 0.4,
                "replacement" => drop.id = 58,
                _ => (),
            }
            let step = f.tick(&s, &w, &a).unwrap();
            assert_eq!(
                step.forward > 0.,
                matches!(outcome, "pickup" | "lost"),
                "{outcome}"
            );
            assert!(f.receipts.is_empty());
            s.entities.pop();
            s.tick += 9;
            s.pos.x = origin.x + 2.25;
            if outcome == "pickup" {
                s.inventory[2] = Some(Item::new("white_wool", 7));
                f.tick(&s, &w, &a);
                assert_eq!(f.receipts.len(), 1);
                assert_eq!(f.received, 3);
            } else {
                assert!(!f.tick(&s, &w, &a).unwrap().moving());
                s.tick += 12;
                s.inventory[2] = Some(Item::new("white_wool", 7));
                assert!(f.tick(&s, &w, &a).is_none());
                assert!(f.receipts.is_empty());
            }
        }
    }

    #[test]
    fn brief_post_click_motion_preserves_receipt_and_next_sheep() {
        for kind in ["sprint", "use", "ground"] {
            let (mut f, mut s, w, a) = clicked_flock();
            let click = s.tick;
            s.tick += 1;
            s.sprinting = kind == "sprint";
            s.using_item = kind == "use";
            s.on_ground = kind != "ground";
            let pause = f.tick(&s, &w, &a).unwrap();
            assert!(pause.active && !pause.moving() && !pause.use_click && !pause.attack_click);
            assert_eq!(f.received, 0);
            s.sprinting = false;
            s.using_item = false;
            s.on_ground = true;
            s.tick += 1;
            s.entities.push(EntityInfo {
                id: 57,
                alive: true,
                kind: "minecraft:item".into(),
                pos: Vec3::new(4.5, 65.1, 0.5),
                ..Default::default()
            });
            assert!(!f.tick(&s, &w, &a).unwrap().use_click);
            s.tick += 9;
            s.entities.pop();
            s.inventory[2] = Some(Item::new("white_wool", 7));
            assert!(!f.tick(&s, &w, &a).unwrap().use_click);
            s.vel.x = 0.12;
            s.tick += 1;
            assert!(!f.tick(&s, &w, &a).unwrap().moving());
            s.vel.x = 0.;
            s.tick += 1;
            assert!(f.tick(&s, &w, &a).is_some());
            assert_eq!(f.stop.as_ref().unwrap().id, 13);
            assert_eq!(f.clicks, 1);
            assert_eq!(f.receipts.len(), 1);
            assert_eq!(f.receipts[0].i("clickTick"), Some(click as i64));
            assert_eq!(f.receipts[0].i("woolBefore"), Some(4));
            assert_eq!(f.received, 3);
        }
    }

    #[test]
    fn no_receipt_for_expired_unsafe_or_persistent_interruptions() {
        for why in [
            "late",
            "hurt",
            "moved",
            "wet",
            "airborne",
            "persistent",
            "optout",
        ] {
            let (mut f, mut s, mut w, mut a) = clicked_flock();
            s.tick += 1;
            s.sprinting = true;
            assert!(f.tick(&s, &w, &a).is_some());
            s.tick += 1;
            s.inventory[2] = Some(Item::new("white_wool", 5));
            match why {
                "late" => {
                    s.tick += 24;
                    s.sprinting = false;
                }
                "hurt" => s.hurt_time = 2,
                "moved" => s.pos.x += 3.,
                "wet" => w.set(s.feet().down(), "water"),
                "airborne" => s.pos.y += 0.25,
                "persistent" => s.tick += 2,
                _ => a.set("endBeds", false),
            }
            assert!(f.tick(&s, &w, &a).is_none(), "{why}");
            assert!(
                f.stop.is_none() && f.receipts.is_empty() && f.received == 0,
                "{why}"
            );
            assert_eq!(f.clicks, 1);
        }
    }

    #[test]
    fn no_approach_after_hazard_movement_or_missing_shears() {
        for why in ["liquid", "chase", "timeout", "tool", "threat"] {
            let (mut s, mut w, a) = flock();
            let mut f = Fleece::default();
            s.yaw = f.tick(&s, &w, &a).unwrap().yaw.unwrap();
            s.tick += 1;
            match why {
                "liquid" => w.set(BlockPos::new(1, 63, 0), "water"),
                "chase" => s.entities[0].pos.x += 0.7,
                "timeout" => s.tick += 25,
                "tool" => s.inventory[0] = None,
                _ => s.entities[1].hostile = true,
            }
            assert!(f.tick(&s, &w, &a).is_none(), "{why}");
            assert!(f.stop.is_none());
            assert_eq!(f.clicks, 0);
        }
    }

    fn hunt_kit() -> (Snapshot, GridWorld, Json) {
        let (mut s, w, _) = flock();
        s.entities[0].pos.x = 2.5;
        for (i, (id, n)) in [
            ("iron_ingot", 4),
            ("spruce_planks", 1),
            ("stone_axe", 1),
            ("stone_pickaxe", 1),
            ("furnace", 1),
            ("crafting_table", 1),
        ]
        .into_iter()
        .enumerate()
        {
            s.inventory[i] = Some(Item::new(id, n));
        }
        s.recipes = vec![RecipeInfo {
            id: normalize("shears"),
            result: normalize("shears"),
            result_count: 1,
            width: 2,
            height: 2,
            ingredients: vec![vec![normalize("iron_ingot")]; 2],
        }]
        .into();
        let a = Json::obj()
            .with("goal", "dragon")
            .with("creditsRun", true)
            .with("freshWorld", true)
            .with("fastStart", true)
            .with("surveyLakes", true)
            .with("allowBreak", true)
            .with("allowPlace", true)
            .with("pinnedGather", true);
        (s, w, a)
    }

    #[test]
    fn full_bar_food_search_can_invest_once_in_a_verified_local_flock() {
        let (s, w, a) = hunt_kit();
        let mut events = EventStore::new("hunt".into());
        let plan =
            |s: &Snapshot, a: &Json, events: &EventStore| super::super::plan(s, &w, events, a);
        let p = plan(&s, &a, &events);
        let next = p.get("next").unwrap();
        assert_eq!(next.b("huntShears"), Some(true), "{p}");
        assert_eq!(
            next.get("arguments").unwrap().s("item"),
            Some("minecraft:shears")
        );
        for flag in [
            "endBeds",
            "creditsRun",
            "fastStart",
            "freshWorld",
            "allowBreak",
            "allowPlace",
        ] {
            assert_ne!(
                plan(&s, &a.clone().with(flag, false), &events)
                    .get("next")
                    .and_then(|n| n.b("huntShears")),
                Some(true),
                "{flag}"
            );
        }
        for guard in [
            "iron", "food", "health", "fuel", "tool", "gear", "lone", "named", "stock",
        ] {
            let mut t = s.clone();
            match guard {
                "iron" => t.inventory[0] = Some(Item::new("iron_ingot", 3)),
                "food" => t.food = 19,
                "health" => t.health = 19.,
                "fuel" => t.inventory[1] = None,
                "tool" => t.inventory[3].as_mut().unwrap().damage = 115,
                "gear" => t.inventory[6] = Some(Item::new("iron_chestplate", 1)),
                "lone" => t.entities.truncate(1),
                "named" => t.entities[1].custom_named = true,
                _ => t.inventory[6] = Some(Item::new("black_wool", 18)),
            }
            assert_ne!(
                plan(&t, &a, &events)
                    .get("next")
                    .and_then(|n| n.b("huntShears")),
                Some(true),
                "{guard}"
            );
        }
        events.push("mission_step_started", 0, next.clone());
        assert_ne!(
            plan(&s, &a, &events)
                .get("next")
                .and_then(|n| n.b("huntShears")),
            Some(true)
        );
    }

    #[test]
    fn craft_motion_prioritizes_departing_sheep_then_returns_to_stationary_partner() {
        let (mut s, w, args) = hunt_kit();
        s.entities[0].pos = Vec3::new(3.75, 64., -0.1);
        s.entities[1].pos = Vec3::new(3.75, 64., 1.1);
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        let mut events = EventStore::new("hunt".into());
        let plan = super::super::plan(&s, &w, &events, &args);
        let job = plan.get("next").unwrap().clone();
        assert_eq!(job.get("flock").unwrap().as_array().unwrap().len(), 2);
        events.push("mission_step_verified", 0, job);
        s.inventory[0] = Some(Item::new("shears", 1));
        s.inventory[6] = Some(Item::new("iron_ingot", 2));
        s.entities[1].pos = Vec3::new(4.5, 64., 2.38);
        let mut f = Fleece::default();
        s.yaw = f
            .campaign_tick(&s, &w, &stage, &events)
            .unwrap()
            .yaw
            .unwrap();
        assert_eq!(f.stop.as_ref().unwrap().id, 13);
        s.tick += 1;
        let close = f.tick(&s, &w, &stage).unwrap();
        assert!(close.sprint && close.forward > 0. && !close.use_click);
        s.tick += 8;
        s.sprinting = true;
        s.pos = Vec3::new(2.5, 64., 1.5);
        s.entities[1].pos = Vec3::new(5.1, 64., 3.);
        assert!(f.tick(&s, &w, &stage).unwrap().sprint);
        s.tick += 6;
        s.pos = Vec3::new(4., 64., 2.5);
        s.entities[1].pos = Vec3::new(5.6, 64., 3.5);
        let brake = f.tick(&s, &w, &stage).unwrap();
        assert!(!brake.sprint && !brake.moving() && !brake.use_click);
        s.sprinting = false;
        s.tick += 1;
        let aim = f.tick(&s, &w, &stage).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 13 });
        s.tick += 1;
        assert!(f.tick(&s, &w, &stage).unwrap().use_click);
        s.inventory[7] = Some(Item::new("white_wool", 3));
        s.tick += 8;
        assert!(!f.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 1;
        assert!(!f.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(f.stop.as_ref().unwrap().id, 12);
        assert_eq!(f.tried, ["sheep-13", "sheep-12"]);
        assert_eq!(f.receipts.len(), 1);
    }

    #[test]
    fn receipt_opens_one_bounded_flock_stop_even_without_a_food_reserve() {
        let (mut s, w, _) = hunt_kit();
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        s.inventory[0] = Some(Item::new("shears", 1));
        s.inventory[6] = Some(Item::new("iron_ingot", 2));
        s.entities[1].pos.x = 4.;
        let mut events = EventStore::new("hunt".into());
        let receipt = Json::obj().with("huntShears", true);
        let mut f = Fleece::default();
        events.push("mission_step_started", 0, receipt.clone());
        assert!(f.campaign_tick(&s, &w, &stage, &events).is_none());
        events.push("mission_step_verified", 0, receipt);
        let aim = f.campaign_tick(&s, &w, &stage, &events).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 12 });
        s.tick = 1;
        s.millis = 50;
        assert!(f.campaign_tick(&s, &w, &stage, &events).unwrap().use_click);
        s.tick = 10;
        s.millis = 500;
        s.inventory[7] = Some(Item::new("white_wool", 3));
        assert!(!f.campaign_tick(&s, &w, &stage, &events).unwrap().use_click);
        s.tick = 11;
        s.millis = 550;
        assert!(!f.campaign_tick(&s, &w, &stage, &events).unwrap().use_click);
        assert_eq!(f.stop.as_ref().unwrap().id, 13);
        assert_eq!(f.tried, ["sheep-12", "sheep-13"]);
        s.tick = 100;
        s.millis = 5000;
        assert!(f.campaign_tick(&s, &w, &stage, &events).is_none());
        assert!(f.stop.is_none());
        assert_eq!(f.clicks, 1);
        assert_eq!(f.received, 3);
    }

    #[test]
    fn spare_iron_only_after_defense_portal_and_pick_reserves() {
        let (mut s, w, a) = field();
        let a = a.with("creditsRun", true);
        s.inventory[0] = Some(Item::new("iron_ingot", 12));
        s.inventory[2] = Some(Item::new("shield", 1));
        s.inventory[3] = Some(Item::new("iron_chestplate", 1));
        s.recipes = vec![RecipeInfo {
            id: normalize("shears"),
            result: normalize("shears"),
            result_count: 1,
            width: 2,
            height: 2,
            ingredients: vec![vec![normalize("iron_ingot")]; 2],
        }]
        .into();
        let mut events = EventStore::new("wool".into());
        let check = |s: &Snapshot, events: &EventStore| {
            let mut survey = Survey::new(s, &w);
            survey.can_cast = true;
            craft(&survey, &a, events)
        };
        let job = check(&s, &events).unwrap();
        assert_eq!(
            job.get("arguments").unwrap().s("item"),
            Some("minecraft:shears")
        );
        s.inventory[0] = Some(Item::new("iron_ingot", 11));
        assert!(check(&s, &events).is_none());
        s.inventory[4] = Some(Item::new("bucket", 2));
        assert!(check(&s, &events).is_some());
        s.inventory[0] = Some(Item::new("iron_ingot", 3));
        s.inventory[5] = Some(Item::new("iron_pickaxe", 1));
        assert!(check(&s, &events).is_some());
        s.inventory[5].as_mut().unwrap().damage = 180;
        assert!(check(&s, &events).is_none());
        s.inventory[5].as_mut().unwrap().damage = 0;
        s.inventory[0] = Some(Item::new("iron_ingot", 2));
        assert!(check(&s, &events).is_none());
        s.inventory[6] = Some(Item::new("flint_and_steel", 1));
        assert!(check(&s, &events).is_some());
        events.push("mission_step_started", 0, job);
        assert!(check(&s, &events).is_none());
    }
}
