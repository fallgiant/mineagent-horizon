//! Opportunistic sheep shearing during idle Overworld handoffs.
//! No routing, attack, block interaction or inferred fleece receipt.
use super::*;
use crate::{
    blocks::Fluid,
    geom::{Vec3, look_angles, wrap_degrees, yaw_of},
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
pub(super) const TARGET: u32 = 6;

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
fn stocked(s: &Snapshot) -> bool {
    beds(s)
        + COLORS
            .iter()
            .map(|color| s.count(&format!("{color}_wool")) / 3)
            .sum::<u32>()
        >= TARGET
}

fn safe(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.creative
        && !s.dead
        && !s.screen_open
        && s.menu.is_none()
        && short(&s.dimension) == "overworld"
        && s.sleeping_head.is_none()
        && !s.gliding
        && s.on_ground
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.in_lava
        && !s.in_water
        && !s.eye_in_water
        && !s.on_fire
        && !s.using_item
        && !s.sprinting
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
    if from.block().y != to.block().y || d.length() > 3. {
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

fn eligible(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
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
        && e.pos.distance(s.pos) <= 2.75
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

fn room(s: &Snapshot) -> bool {
    s.inventory.iter().take(36).filter(|v| v.is_none()).count() >= 5 && !stocked(s)
}

// Never commission an iron trip for shears. Reserve missing bucket and
// ignition costs, a replacement pick and all early defensive equipment.
pub(super) fn craft(survey: &Survey<'_>, args: &Json, events: &EventStore) -> Option<Json> {
    let s = survey.s;
    if args.b("creditsRun") != Some(true)
        || args.b("freshWorld") != Some(true)
        || args.b("endBeds") == Some(false)
        || !survey.can_cast
        || s.count("shears") > 0
        || s.count("iron_ingot") < 5
        || !safe(s)
        || s.count("shield") == 0
        || s.count("iron_chestplate") + s.count("diamond_chestplate") == 0
        || survey.prepared_food() < TRAVEL_MINIMUM
        || !room(s)
        || s.count("iron_ingot")
            < 5 + if s.count("ender_eye") >= 12 {
                0
            } else {
                survey.lake_iron()
            }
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
        || !s.entities.iter().any(|e| eligible(s, survey.world, e))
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
    original: u8,
    moved: bool,
    clicked: Option<(u64, Vec3, u32)>,
    drops: Vec<i32>,
    first_gain: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Fleece {
    stop: Option<Stop>,
    tried: Vec<String>,
    clicks: u32,
    received: u32,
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
            || !safe(s)
        {
            if self.stop.take().is_some() {
                self.status = Some("interrupted");
            }
            return None;
        }
        if self.stop.is_none() {
            if self.tried.len() >= 12
                || s.tick < self.after
                || s.count("shears") == 0
                || !room(s)
                || s.vel.horizontal_length() > 0.1
                || s.selected > 8
                || s.inventory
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
            let e = s
                .entities
                .iter()
                .filter(|e| !self.tried.contains(&e.uuid) && eligible(s, w, e))
                .min_by(|a, b| {
                    a.pos
                        .distance_sqr(s.pos)
                        .total_cmp(&b.pos.distance_sqr(s.pos))
                })?;
            self.tried.push(e.uuid.clone());
            self.stop = Some(Stop {
                id: e.id,
                uuid: e.uuid.clone(),
                start: s.tick,
                origin: s.pos,
                original: s.selected,
                moved: false,
                clicked: None,
                drops: Vec::new(),
                first_gain: None,
            });
        }
        let a = self.stop.as_mut()?;
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        if let Some((tick, at, before)) = a.clicked {
            let gained = wool(s).saturating_sub(before);
            if (1..=3).contains(&gained) {
                // Separate wool entities can reach the player on adjacent
                // ticks. Keep the original inventory baseline until settled.
                let first = *a.first_gain.get_or_insert(s.tick);
                if gained < 3
                    && s.tick.saturating_sub(first) < 4
                    && s.tick.saturating_sub(tick) < 24
                {
                    self.status = Some("settling_wool");
                    return Some(c);
                }
                self.received += gained;
                return self.finish(s, "collected");
            }
            if s.tick.saturating_sub(tick) > 24 || s.pos.distance(a.origin) > 2.6 || gained > 3 {
                return self.finish(s, "unconfirmed");
            }
            // Vanilla can eject several separate stacks. Track only
            // the first small cluster. Never retarget a replacement ID.
            let drops: Vec<_> = s
                .entities
                .iter()
                .filter(|e| e.alive && e.short_kind() == "item" && e.pos.distance(at) < 1.75)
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
                if delta.length() > 0.9
                    && drop.pos.distance(a.origin) <= 2.75
                    && dry(w, s.pos, drop.pos)
                {
                    let yaw = yaw_of(delta);
                    c.yaw = Some(yaw);
                    if wrap_degrees(yaw - s.yaw).abs() < 8. && s.vel.horizontal_length() < 0.17 {
                        c.forward = 1.;
                    }
                }
            } else if a.drops.is_empty() && s.tick.saturating_sub(tick) > 6 {
                return self.finish(s, "no_drop");
            }
            return Some(c);
        }
        if s.tick.saturating_sub(a.start) > 14 || s.pos.distance(a.origin) > 0.35 {
            return self.finish(s, "expired");
        }
        let Some(e) = s
            .entity(a.id)
            .filter(|e| e.uuid == a.uuid && eligible(s, w, e))
        else {
            return self.finish(s, "lost_target");
        };
        let Some(slot) = s.inventory.iter().take(36).position(|it| {
            it.as_ref().is_some_and(|i| {
                i.short() == "shears" && i.count == 1 && i.durability_left().is_none_or(|n| n > 1)
            })
        }) else {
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
            && wrap_degrees(yaw - s.yaw).abs() < 2.
            && (pitch - s.pitch).abs() < 2.
            && matches!(s.crosshair,Some(Crosshair::Entity{id}) if id==a.id)
        {
            c.use_click = true;
            a.clicked = Some((s.tick, e.pos, wool(s)));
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
        events.push("mission_step_started", 0, job);
        assert!(check(&s, &events).is_none());
    }
}
