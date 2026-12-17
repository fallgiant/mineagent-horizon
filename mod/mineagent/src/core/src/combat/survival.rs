//! Short, local defenses for equipped survivors. No orders, terrain edits,
//! player selection or pursuit of remembered locations.
use super::*;
mod retreat_guard;

fn walker(e: &EntityInfo) -> bool {
    matches!(
        e.short_kind(),
        "zombie" | "zombie_villager" | "husk" | "drowned" | "spider"
    ) && !e
        .main_hand
        .as_deref()
        .is_some_and(|item| item.ends_with("trident"))
}

pub(crate) fn incoming(s: &Snapshot, w: &dyn BlockView) -> Option<i32> {
    detect(s, w, 5.5)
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
            let radius = if archer(e)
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
    // Only valid for the observation on which the mission yielded input.
    selected: Option<(u64, i32)>,
    attempt: Option<(i32, u64, Option<f32>)>,
}

impl Defense {
    pub(super) fn walker_this_tick(&self, s: &Snapshot) -> Option<i32> {
        let (tick, id) = self.selected?;
        let e = s.entity(id)?;
        (tick == s.tick && !e.is_player && walker(e) && s.automatic_threat(e)).then_some(id)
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
            || s.health <= retreat.max(10.)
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
        let Some(id) = detect(s, w, if prepared { 7. } else { 5.5 }) else {
            return false;
        };
        let Some(e) = s.entity(id) else {
            return false;
        };
        if (!walker(e) && !archer(e))
            || armor < 10 && !matches!(e.short_kind(), "zombie" | "husk" | "zombie_villager" | "spider")
            || e.fuse_lit
            || (e.pos.y - s.pos.y).abs() > 1.25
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
