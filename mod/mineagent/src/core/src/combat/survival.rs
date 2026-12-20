//! Short, local defenses for equipped survivors. No orders, terrain edits,
//! player selection or pursuit of remembered locations.
use super::*;
mod retreat_guard;
mod counter;
mod ender_guard;
mod silverfish;

fn walker(e: &EntityInfo) -> bool {
    matches!(
        e.short_kind(),
        "zombie" | "zombie_villager" | "husk" | "drowned" | "spider"
    ) && !e
        .main_hand
        .as_deref()
        .is_some_and(|item| item.ends_with("trident"))
}

// A frame or low opening can hide the bowman's eye while leaving
// a charged torso hit available. Prove contact from this exact stance.
// A witness is valid for one observation and never authorizes pursuit.
fn archer_contact(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    if !archer(e)
        || !s.automatic_threat(e)
        || !s.integrated
        || !s.on_ground
        || !e.pos.is_finite()
        || e.pos.distance_sqr(s.pos) > 16.
        || !matches!(e.short_kind(), "skeleton" | "stray" | "parched" | "bogged")
        || s.health < 16.
        || s.food < 12
        || s.eye_in_water
        || s.entities
            .iter()
            .any(|other| other.is_player || other.short_kind() == "player")
        || !s
            .players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        || !s.held().is_some_and(|it| {
            (it.short().ends_with("_axe") || it.short().ends_with("_sword"))
                && it.durability_left().is_some_and(|d| d > 0)
                && e.health.is_some_and(|h| {
                    h > 0. && f64::from(h) <= 0.90 * inventory::attack_damage(&it.id)
                })
        })
        || !w.block(s.feet().down()).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.falls
                && !b.dangerous
                && !b.unsafe_floor
                && b.fluid == crate::blocks::Fluid::None
        })
        || ![s.feet(), s.feet().up()].into_iter().all(|q| {
            w.block(q)
                .is_some_and(|b| b.is_air() || b.id == "nether_portal")
        })
        || incoming_arrow(s, w).is_some()
    {
        return false;
    }
    let reach = if s.entity_reach > 0. {
        s.entity_reach.min(3.)
    } else {
        3.
    };
    hitbox_contact(&e.aabb(), s.eye(), reach, |p| {
        line_of_sight(w, s.eye(), p) && clear_entity_ray(s, e.id, p)
    })
    .is_some()
}

// A lone unarmed drowned can stay just below a one-block-wide beach.
// Hold the supported bank for contact, never path down to the mob.
fn shore_guard(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    let p = s.feet();
    e.short_kind() == "drowned" && walker(e) && e.using_item != Some(true)
        && s.integrated && s.on_ground && !s.eye_in_water && s.health >= 16. && s.food >= 12
        && s.hurt_time == 0 && s.damage_taken == 0. && s.vel.horizontal_length() < 0.18
        && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|t| t.is_player || t.short_kind() == "player"
            || t.alive && t.id != e.id && (t.hostile || t.targeting_me || t.fuse_lit)
                && t.pos.distance_sqr(s.pos) < 256.)
        && (0.25..=2.25).contains(&(s.pos.y - e.pos.y))
        && e.pos.sub(s.pos).horizontal_length() <= 3.6
        && [e.pos.block(), e.pos.block().up()].into_iter().any(|q|
            w.block(q).is_some_and(|b| b.is_water() && !b.dangerous))
        && [p, p.up()].into_iter().all(|q| w.block(q).is_some_and(|b|
            b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None))
        && w.block(p.down()).is_some_and(|b| b.full() && b.standable()
            && b.fluid == crate::blocks::Fluid::None && !b.id.ends_with("_ice") && b.id != "ice"
            && (!b.falls || w.block(p.down().down()).is_some_and(|base| base.full() && base.standable())))
        && incoming_arrow(s, w).is_none()
}

// Keep the shield facing an isolated walker while recovering a little
// room for the next axe swing. Check the whole swept player box, including
// coasting margin. Never trade a mob hit for a drop or a step into fluid.
pub(super) fn guarded_spacing(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, yaw: f32) -> bool {
    let offset = t.pos.sub(s.pos);
    let facing = view_vector(yaw, 0.);
    if archer(t) || !s.blocking
        || !s.on_ground
        || s.attack_strength >= 0.84
        || s.vel.horizontal_length() > 0.16
        || (s.pos.y - s.feet().y as f64).abs() > 0.01
        || offset.y.abs() > 0.65
        || offset.horizontal_length() > 2.25
        || offset.dot(facing) < 0.55
        || t.vel.dot(facing) > 0.04
    {
        return false;
    }
    let end = s.pos.sub(facing.scale(1.1));
    let min = Vec3::new(
        end.x.min(s.pos.x) - 0.31,
        s.pos.y,
        end.z.min(s.pos.z) - 0.31,
    )
    .block();
    let max = Vec3::new(
        end.x.max(s.pos.x) + 0.31,
        s.pos.y,
        end.z.max(s.pos.z) + 0.31,
    )
    .block();
    (min.x..=max.x).all(|x| {
        (min.z..=max.z).all(|z| {
            let p = BlockPos::new(x, min.y, z);
            w.block(p.down()).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && !b.falls
                    && b.fluid == crate::blocks::Fluid::None
                    && !b.id.ends_with("_leaves")
                    && !matches!(
                        b.id.as_str(),
                        "ice" | "packed_ice" | "blue_ice" | "frosted_ice" | "slime_block"
                    )
            }) && [p, p.up()]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| b.is_air()))
        })
    })
}

pub(crate) fn incoming(s: &Snapshot, w: &dyn BlockView) -> Option<i32> {
    detect(s, w, 5.5).or_else(|| incoming_arrow(s, w))
}

fn incoming_arrow(s: &Snapshot, w: &dyn BlockView) -> Option<i32> {
    // The bow drops before the arrow lands. Do not reopen a menu
    // during that gap even if the shooter has ducked behind a wall.
    s.entities.iter().find(|e| retreat_guard::arrow_time(s, e).is_some()
        && line_of_sight(w, s.eye(), e.pos)).map(|e| e.id)
}

impl Combat {
    // Called by the campaign after checking the current line of sight.
    pub(crate) fn drawing_bow(s: &Snapshot, e: &EntityInfo) -> bool {
        archer(e) && s.automatic_threat(e) && retreat_guard::drawing(e) == Some(true)
    }

    pub(crate) fn exposed_to_bow(s: &Snapshot, w: &dyn BlockView) -> bool {
        s.entities.iter().any(|e| Self::drawing_bow(s, e)
            && e.pos.distance_sqr(s.pos) < 16. * 16. && e.health.is_none_or(|hp| hp > 0.)
            && line_of_sight(w, s.eye(), e.eye())) || incoming_arrow(s, w).is_some()
    }
}

fn detect(s: &Snapshot, w: &dyn BlockView, walker_range: f64) -> Option<i32> {
    s.entities
        .iter()
        .filter(|e| {
            if !s.automatic_threat(e)
                || e.short_kind() == "player"
                || !e.pos.is_finite()
                || e.health.is_some_and(|h| !h.is_finite() || h <= 0.)
            {
                return false;
            }
            // A known idle skeleton beyond the close alert radius need
            // not repeatedly close the same furnace. Keep the existing
            // conservative radius for unknown metadata and direct aggro.
            let radius = if archer(e) && retreat_guard::drawing(e) == Some(false)
                && !e.targeting_me && s.attacker != Some(e.id)
            {
                10.
            } else if archer(e)
                || matches!(e.short_kind(), "blaze" | "witch" | "ghast")
                || e.main_hand
                    .as_deref()
                    .is_some_and(|item| item.ends_with("trident"))
            {
                16.
            } else if e.fuse_lit || e.targeting_me || s.attacker == Some(e.id) {
                8.
            } else if matches!(
                e.short_kind(),
                "zombie"
                    | "zombie_villager"
                    | "husk"
                    | "drowned"
                    | "creeper"
                    | "piglin_brute"
                    | "wither_skeleton"
                    | "cave_spider"
                    | "vindicator"
                    | "silverfish"
                    | "ravager"
                    | "magma_cube"
                    | "slime"
            ) || (e.short_kind() == "spider"
                && e.vel.dot(s.pos.sub(e.pos).horizontal().normalize()) > 0.04)
            {
                if walker(e) { walker_range } else { 5.5 }
            } else {
                return false;
            };
            e.pos.distance_sqr(s.pos) < radius * radius && line_of_sight(w, s.eye(), e.eye())
        })
        .min_by(|a, b| {
            a.pos
                .distance_sqr(s.pos)
                .total_cmp(&b.pos.distance_sqr(s.pos))
        })
        .map(|e| e.id)
}

#[derive(Default)]
pub(super) struct Defense {
    retreat: retreat_guard::Watch,
    ender: ender_guard::Watch,
    rim: silverfish::Watch,
    // Only valid for the observation on which the mission yielded input.
    selected: Option<(u64, i32)>,
    pub(super) hold_bank: bool,
    finish_archer: bool,
    attempt: Option<(i32, u64, Option<f32>)>,
    spider_swing: Option<(u64, i32, String, f32)>,
}

impl Defense {
    pub(super) fn struck_at(&mut self, tick: u64, e: &EntityInfo) {
        self.spider_swing = if e.short_kind() == "spider" && !e.uuid.is_empty() {
            e.health.filter(|hp| hp.is_finite() && *hp > 0.)
                .map(|hp| (tick, e.id, e.uuid.clone(), hp))
        } else {
            None
        };
    }

    // An approaching spider can stop or move away during knockback. Keep
    // guarding at melee range through one axe recharge only after seeing
    // its health fall. A click alone never authorizes this continuation.
    fn knocked_back_spider(&self, s: &Snapshot, w: &dyn BlockView) -> Option<i32> {
        let (tick, id, uuid, before) = self.spider_swing.as_ref()?;
        let age = s.tick.checked_sub(*tick)?;
        let e = s.entity(*id)?;
        ((1..=30).contains(&age)
            && !e.is_player && e.short_kind() == "spider" && &e.uuid == uuid
            && s.automatic_threat(e) && e.health.is_some_and(|hp| hp > 0. && hp < *before)
            && e.pos.is_finite() && e.pos.distance_sqr(s.pos) <= 3.5 * 3.5
            && line_of_sight(w, s.eye(), e.eye())).then_some(*id)
    }

    pub(super) fn walker_this_tick(&self, s: &Snapshot) -> Option<i32> {
        let (tick, id) = self.selected?;
        let e = s.entity(id)?;
        (tick == s.tick && !e.is_player && s.automatic_threat(e)
            && (walker(e) || self.finish_archer && archer(e) || self.hold_bank && matches!(e.short_kind(), "enderman" | "silverfish"))).then_some(id)
    }

    pub(super) fn take<'a>(&mut self, s: &'a Snapshot) -> Option<&'a EntityInfo> {
        let (tick, id) = self.selected.take()?;
        s.entity(id)
            .filter(|e| tick == s.tick && s.automatic_threat(e))
    }
}

impl Combat {
    pub(crate) fn prepare_defense(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        retreat: f32,
    ) -> bool {
        self.survival.selected = None;
        self.survival.finish_archer = false;
        self.survival.hold_bank = false;
        if !self.self_defense
            || self.order.is_some()
            || self.guard.is_some()
            || !s.in_world
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || s.vehicle.is_some()
            || s.gliding
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.fall_distance > 1.
        {
            return false;
        }
        if matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end" | "the_nether" | "minecraft:the_nether") {
            return self.prepare_ender_guard(s, w);
        }
        self.survival.ender = Default::default();
        if s.health <= retreat.max(10.)
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        {
            return false;
        }
        // A shield and an iron chestplate are often the entire first-night
        // kit. Waiting for leggings let a lone zombie reach the player
        // without so much as equipping the axe. Only count worn gear.
        let armor = inventory::armor_total(s);
        let shield = self.shield_enabled && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|d| d > 3)
            });
        let prepared = shield && s.food > 6 && s.health > 13. && s.item(38).is_some_and(|i| {
            i.count > 0 && inventory::armor_slot(&i.id) == Some(38)
                && inventory::armor_points(&i.id) >= 6 && i.durability_left().is_none_or(|d| d > 3)
        });
        if armor < 10 && !prepared {
            return false;
        }
        // Acquire before the first hit and retain the target through
        // knockback. Workshop interruption keeps its ordinary radius.
        if shield && armor>=14 && let Some(id) = self.survival.rim.guard(s,w) {
            self.survival.selected = Some((s.tick,id));
            self.survival.hold_bank = true;
            return true;
        }
        let can_finish=shield && armor>=10;
        let Some(id) = detect(s, w, if prepared { 7. } else { 5.5 })
            .or_else(|| self.survival.knocked_back_spider(s, w))
            .or_else(|| if can_finish {
                s.entities.iter().find(|e| archer_contact(s,w,e)).map(|e|e.id)
            } else {None}) else {
            return false;
        };
        let Some(e) = s.entity(id) else {
            return false;
        };
        let shore = prepared && shore_guard(s, w, e);
        if (!walker(e) && !archer(e))
            || armor < 10 && !shore && !matches!(e.short_kind(), "zombie" | "husk" | "zombie_villager" | "spider")
            || e.fuse_lit
            || !shore && (e.pos.y - s.pos.y).abs() > 1.25
            || e.pos.distance_sqr(s.pos) > 49.
            || s.entities.iter().any(|other| {
                other.id != id
                    && other.alive
                    && (other.is_player || other.fuse_lit || s.automatic_threat(other))
                    && (other.pos.distance_sqr(s.pos) < if archer(other) { 256. } else { 81. }
                        // Never extend the opening into another mob's reach.
                        || walker(e) && e.pos.distance_sqr(s.pos) >= 5.5 * 5.5
                            && other.pos.distance_sqr(e.pos) < 25.)
            })
            || best_weapon_for(s, |id| {
                (id.ends_with("_sword") || id.ends_with("_axe"))
                    && inventory::attack_damage(id) >= 5.
            })
            .is_none()
            || archer(e) && (s.health <= 13. || !shield)
        {
            return false;
        }
        // A gap or fence can permit eye contact but deny melee. Yield to
        // normal escape if the target takes no damage for six seconds.
        if let Some((prior, since, hp)) = self.survival.attempt
            && prior == id
            && s.millis.saturating_sub(since) < 12_000
            && !hp.zip(e.health).is_some_and(|(a, b)| b < a)
        {
            if s.millis.saturating_sub(since) >= 6_000 {
                return false;
            }
        } else {
            self.survival.attempt = Some((id, s.millis, e.health));
        }
        self.survival.selected = Some((s.tick, id));
        self.survival.hold_bank = shore;
        self.survival.finish_archer = can_finish && archer_contact(s,w,e);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Item;

    fn equipped() -> (Combat, Snapshot, GridWorld) {
        let w = GridWorld::flat();
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "iron_sword", 1);
        sim.give(37, "iron_leggings", 1);
        sim.give(38, "iron_chestplate", 1);
        let mut s = sim.snapshot();
        s.entities.push(EntityInfo {
            id: 123,
            hostile: true,
            alive: true,
            height: 1.9,
            width: 0.6,
            health: Some(20.),
            pos: Vec3::new(0.5, 64., 4.5),
            kind: "minecraft:zombie".into(),
            ..Default::default()
        });
        (Combat::default(), s, w)
    }

    #[test]
    fn distant_bow_metadata_distinguishes_missing_idle_draw_and_melee() {
        let (_, mut s, w) = equipped();
        s.entities[0].kind = "minecraft:parched".into();
        s.entities[0].pos.z = 14.5;
        assert_eq!(incoming(&s, &w), Some(123));
        assert!(!Combat::exposed_to_bow(&s, &w));
        s.entities[0].using_item = Some(false);
        assert_eq!(incoming(&s, &w), None);
        s.entities[0].targeting_me = true;
        assert_eq!(incoming(&s, &w), Some(123));
        s.entities[0].targeting_me = false;
        s.entities[0].using_item = Some(true);
        assert!(Combat::exposed_to_bow(&s, &w));
        s.entities[0].pos.z = 17.;
        assert!(!Combat::exposed_to_bow(&s, &w));
        s.entities[0].pos.z = 14.5;
        s.entities[0].main_hand = Some("minecraft:stone_sword".into());
        assert!(!Combat::exposed_to_bow(&s, &w));
        assert_eq!(incoming(&s, &w), None);
    }

    #[test]
    fn menu_stays_closed_for_an_incoming_arrow_only_while_exposed() {
        let (_, mut s, mut w) = equipped();
        s.entities[0].kind = "minecraft:arrow".into();
        s.entities[0].hostile = false;
        s.entities[0].pos = s.pos.add(Vec3::new(10., 1.5, 0.));
        s.entities[0].vel = Vec3::new(-1.6, 0., 0.);
        assert!(Combat::exposed_to_bow(&s, &w));
        assert_eq!(incoming(&s, &w), Some(123));
        let cover = s.feet().offset(3, 1, 0);
        w.set(cover, "stone");
        assert!(!Combat::exposed_to_bow(&s, &w));
        assert_eq!(incoming(&s, &w), None);
        w.set(cover, "air");
        for v in [0., 1.6] {
            s.entities[0].vel.x = v;
            assert!(!Combat::exposed_to_bow(&s, &w));
            assert_eq!(incoming(&s, &w), None);
        }
    }

    #[test]
    fn shielded_survivor_finishes_the_skeleton_on_the_portal_step_without_a_second_jump() {
        struct NoTrust;
        impl Trust for NoTrust {
            fn trusted_player(&self, _: &str) -> bool {
                false
            }
        }
        let (mut c, mut s, mut w) = equipped();
        s.integrated = true;
        s.food = 18;
        s.inventory[0] = Some(Item::new("stone_axe", 1));
        s.inventory[40] = Some(Item::new("shield", 1));
        s.entities[0].kind = "minecraft:skeleton".into();
        s.entities[0].pos = Vec3::new(0.5, 64., 2.25);
        s.entities[0].health = Some(6.5);
        s.pos.y += 1.;
        w.set(s.feet().down(), "obsidian");
        w.set(s.feet(), "nether_portal");
        w.set(s.feet().up(), "nether_portal");
        s.attack_strength = 1.;
        for tick in 1..=6 {
            s.tick = tick;
            s.millis = 50 * tick;
            assert!(c.prepare_defense(&s, &w, 9.));
            assert_eq!(c.survival.walker_this_tick(&s), Some(123));
            let ctrl = c.tick(&s, &w, &NoTrust).unwrap();
            assert!(!ctrl.jump && !ctrl.moving());
            if ctrl.attack_click {
                return;
            }
        }
        panic!("no charged follow-up");
    }

    #[test]
    fn single_hit_archer_contact_requires_real_health_visibility_and_shield() {
        let (mut c, mut s, mut w) = equipped();
        s.integrated = true;
        s.inventory[0] = Some(Item::new("stone_axe", 1));
        s.inventory[40] = Some(Item::new("shield", 1));
        s.entities[0].kind = "minecraft:skeleton".into();
        s.entities[0].pos.z = 3.31;
        s.entities[0].health = Some(6.5);
        let cover = s.feet().offset(0, 1, 2);
        w.set(cover, "obsidian");
        assert!(!line_of_sight(&w, s.eye(), s.entities[0].eye()));
        assert!(c.prepare_defense(&s, &w, 9.));
        assert_eq!(c.survival.walker_this_tick(&s), Some(123));
        w.set(cover.down(), "obsidian");
        assert!(!c.prepare_defense(&s, &w, 9.));
        w.set(cover.down(), "air");
        for hp in [None, Some(20.), Some(0.)] {
            s.entities[0].health = hp;
            assert!(!c.prepare_defense(&s, &w, 9.));
        }
        s.entities[0].health = Some(6.5);
        s.offhand_cooldown = true;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.offhand_cooldown = false;
        s.millis += 6100;
        assert!(!c.prepare_defense(&s, &w, 9.), "real timeout still wins");
    }

    #[test]
    fn geared_defense_uses_one_observation_and_requires_progress() {
        let (mut c, mut s, w) = equipped();
        assert!(c.prepare_defense(&s, &w, 9.));
        assert_eq!(c.survival.take(&s).unwrap().id, 123);
        assert!(c.survival.take(&s).is_none());
        s.millis += 6100;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.entities[0].health = Some(14.);
        assert!(c.prepare_defense(&s, &w, 9.));
        s.tick += 1;
        assert!(c.survival.take(&s).is_none());
        assert!(!c.prepare_defense(&s, &w, 20.));
        s.entities[0].kind = "minecraft:skeleton".into();
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.inventory[40] = Some(Item::new("shield", 1));
        assert!(c.prepare_defense(&s, &w, 9.));
    }

    #[test]
    fn early_iron_kit_intercepts_one_walker_without_widening_workshop_alerts() {
        let (mut c, mut s, w) = equipped();
        s.inventory[37] = None;
        s.inventory[40] = Some(Item::new("shield", 1));
        s.inventory[0] = Some(Item::new("stone_axe", 1));
        s.entities[0].pos.z = 6.95;
        for kind in ["zombie", "husk", "zombie_villager"] {
            s.entities[0].kind = kind.into();
            assert_eq!(incoming(&s, &w), None);
            assert!(c.prepare_defense(&s, &w, 9.));
        }
        let mut trailer = s.entities[0].clone();
        trailer.id += 1;
        trailer.pos.z += 4.;
        s.entities.push(trailer);
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.entities.pop();
        s.entities[0].kind = "skeleton".into();
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.entities[0].kind = "zombie".into();
        s.entities[0].pos.z = 4.;
        s.offhand_cooldown = true;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.offhand_cooldown = false;
        s.health = 13.;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.health = 20.;
        s.food = 6;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.food = 20;
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.inventory[0] = Some(Item::new("stone_axe", 1));
        let mut other = s.entities[0].clone();
        other.id += 1;
        s.entities.push(other);
        assert!(!c.prepare_defense(&s, &w, 9.));
    }

    #[test]
    fn damaged_spider_continuation_needs_the_same_close_visible_target_and_healthy_defender() {
        let (mut c, mut s, mut w) = equipped();
        let e = &mut s.entities[0];
        e.kind = "minecraft:spider".into();
        e.uuid = "spider1".into();
        e.pos.z = 3.;
        e.health = Some(16.);
        c.survival.struck_at(100, e);
        s.tick = 105;
        assert!(!c.prepare_defense(&s, &w, 9.)); // swing without damage
        s.entities[0].health = Some(7.);
        assert!(c.prepare_defense(&s, &w, 9.));
        assert!(incoming(&s, &w).is_none()); // no wider workshop alerts
        for reason in ["expired", "changed", "missing", "distant", "injured", "crowded", "dead"] {
            let mut shot = s.clone();
            match reason {
                "expired" => shot.tick = 131,
                "changed" => shot.entities[0].uuid = "other".into(),
                "missing" => shot.entities[0].health = None,
                "distant" => shot.entities[0].pos.z = 4.5,
                "injured" => shot.health = 9.,
                "crowded" => {
                    let mut second = shot.entities[0].clone();
                    second.id += 1;
                    shot.entities.push(second);
                }
                _ => shot.entities[0].health = Some(0.),
            }
            assert!(!c.prepare_defense(&shot, &w, 9.), "{reason}");
        }
        w.set(BlockPos::new(0, 65, 2), "stone");
        assert!(!c.prepare_defense(&s, &w, 9.));
    }

    #[test]
    fn armored_survivor_does_not_charge_a_pack_or_attack_through_cover() {
        let (mut c, mut s, mut w) = equipped();
        let mut second = s.entities[0].clone();
        second.id = 234;
        s.entities.push(second);
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.entities.pop();
        w.set(BlockPos::new(0, 65, 2), "stone");
        assert!(incoming(&s, &w).is_none());
        assert!(!c.prepare_defense(&s, &w, 9.));
        w.set(BlockPos::new(0, 65, 2), "air");
        for kind in ["player", "enderman", "zombified_piglin", "cow", "spider"] {
            s.entities[0].kind = kind.into();
            assert!(incoming(&s, &w).is_none(), "{kind}");
        }
        s.entities[0].targeting_me = true;
        assert!(c.prepare_defense(&s, &w, 9.));
        s.inventory[37] = None;
        assert!(!c.prepare_defense(&s, &w, 9.));
    }
}
