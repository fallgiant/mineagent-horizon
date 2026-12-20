//! Running a short radial escape from a teleporting attacker can forfeit
//! every shield release. Intercept one confirmed pursuer from solid ground.
use super::*;

#[derive(Default)]
pub(super) struct Watch {
    contact: Option<(i32, String, u64)>,
    progress: Option<(i32, f32, u64)>,
}

impl Combat {
    pub(super) fn prepare_ender_guard(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if !s.integrated
            || !self.shield_enabled
            || !s.pos.is_finite()
            || s.health <= 0.
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            return false;
        }
        // In the End the hostility bit carries anger. In a warped forest
        // the type alone says nothing, so automatic_threat also requires
        // attribution from the current frame even after a recent hit.
        let watch = &mut self.survival.ender;
        let Some(t) = s.entities.iter().find(|e| {
            e.short_kind() == "enderman"
                && s.automatic_threat(e)
                && !e.uuid.is_empty()
                && e.health.is_some_and(|hp| hp.is_finite() && hp > 0.)
                && e.pos.is_finite()
                && (e.targeting_me
                    || s.attacker == Some(e.id)
                    || watch.contact.as_ref().is_some_and(|(id, uuid, at)| {
                        *id == e.id
                            && *uuid == e.uuid
                            && s.tick.checked_sub(*at).is_some_and(|age| age <= 100)
                    }))
        }) else {
            *watch = Watch::default();
            return false;
        };
        if t.targeting_me || s.attacker == Some(t.id) {
            watch.contact = Some((t.id, t.uuid.clone(), s.tick));
        }
        let p = s.feet();
        let nether = matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether");
        let safe = |q: BlockPos| {
            w.block(q.down()).is_some_and(|b| b.full() && b.standable()
                && !b.falls && b.fluid == crate::blocks::Fluid::None)
                && [q, q.up()].into_iter().all(|a| w.block(a).is_some_and(|b| b.is_air()))
        };
        if !s.on_ground
            || t.pos.distance_sqr(s.pos) > 4.5 * 4.5
            || (t.pos.y - s.pos.y).abs() > 1.
            || s.offhand_cooldown
            || inventory::armor_total(s) < 10
            || !(0..36).chain([OFFHAND]).any(|i| {
                s.item(i).is_some_and(|it| {
                    it.short() == "shield"
                        && it.count > 0
                        && it.durability_left().is_some_and(|d| d > 10)
                })
            })
            || best_weapon_for(s, |id| {
                (id.ends_with("_sword") || id.ends_with("_axe"))
                    && inventory::attack_damage(id) >= 5.
            })
            .is_none()
            || !line_of_sight(w, s.eye(), t.pos.add(Vec3::new(0., 1., 0.)))
            || ![(0, 0), (0, 1), (0, -1), (1, 0), (-1, 0)]
                .into_iter()
                .all(|(x, z)| {
                    let q = p.offset(x, 0, z);
                    // A warped hillside need not be a flat arena. Keep
                    // the current footing strict. Only permit a dry step
                    // either way beside it, with full knockback clearance.
                    safe(q) || nether && q != p && (safe(q.up())
                        || safe(q.down()) && w.block(q.up()).is_some_and(|b| b.is_air()))
                })
            || s.entities.iter().any(|e| {
                if e.id == t.id || !e.alive {
                    return false;
                }
                let gap = e.pos.sub(s.pos);
                match e.short_kind() {
                    "area_effect_cloud" => {
                        gap.y.abs() <= 2.5
                            && gap.horizontal_length() <= (e.width * 0.5).clamp(3., 7.) + 2.5
                    }
                    "dragon_fireball" => gap.length_sqr() <= 32. * 32.,
                    "ender_dragon" => gap.length_sqr() <= 12. * 12.,
                    _ => {
                        (e.fuse_lit || e.targeting_me || s.automatic_threat(e))
                            && gap.length_sqr() <= 10. * 10.
                    }
                }
            })
        {
            return false;
        }
        // A fence, block or entity can deny every contact. No click or
        // repeated incoming hit extends the window without observed damage.
        let hp = t.health.unwrap();
        if let Some((id, before, at)) = watch.progress
            && id == t.id
            && hp >= before
        {
            if s.tick.saturating_sub(at) >= 50 {
                return false;
            }
        } else {
            watch.progress = Some((t.id, hp, s.tick));
        }
        self.survival.selected = Some((s.tick, t.id));
        self.survival.hold_bank = true;
        true
    }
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
    fn iron() -> (Combat, Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (i, id) in [
            (0, "iron_sword"),
            (8, "shield"),
            (36, "iron_boots"),
            (37, "iron_leggings"),
            (38, "iron_chestplate"),
            (39, "iron_helmet"),
        ] {
            sim.give(i, id, 1);
        }
        let mut s = sim.snapshot();
        s.on_ground = true;
        s.integrated = true;
        s.dimension = "minecraft:the_end".into();
        s.health = 8.7;
        s.attacker = Some(23);
        s.entities.push(EntityInfo {
            id: 23,
            uuid: "23".into(),
            kind: "minecraft:enderman".into(),
            alive: true,
            hostile: true,
            width: 0.6,
            height: 2.9,
            health: Some(40.),
            pos: s.pos.add(Vec3::new(0., 0., 2.4)),
            ..Default::default()
        });
        (Combat::default(), s, sim.world)
    }

    #[test]
    fn cold_iron_kit_guards_and_hits_through_low_health_without_chasing() {
        let (mut combat, mut s, w) = iron();
        assert!(combat.prepare_defense(&s, &w, 9.));
        let equip = combat.tick(&s, &w, &NoTrust).unwrap();
        assert!(!equip.inventory.is_empty() && !equip.moving());
        s.inventory.swap(8, OFFHAND);
        s.attacker = None;
        s.health = 5.9;
        let mut strikes = 0;
        let mut last = None;
        let mut guard = false;
        for tick in 1u64..=44 {
            s.tick = tick;
            s.millis = tick * 50;
            s.attack_strength = last.map_or(1., |at| ((tick - at) as f32 / 13.).min(1.));
            assert!(combat.prepare_defense(&s, &w, 9.), "lost contact at {tick}");
            let c = combat.tick(&s, &w, &NoTrust).unwrap();
            assert!(c.sneak && !c.jump && !c.moving() && !c.sprint);
            if c.attack_click {
                assert!(!c.use_hold);
                last = Some(tick);
                strikes += 1;
                *s.entities[0].health.as_mut().unwrap() -= 6.;
            }
            s.blocking = c.use_hold;
            s.using_item = c.use_hold;
            guard |= c.use_hold;
        }
        assert!(guard && strikes >= 2, "guard={guard} strikes={strikes}");
    }

    #[test]
    fn nether_guard_handles_dry_steps_and_releases_when_contact_ends() {
        let (mut c, mut s, mut w) = iron();
        s.dimension = "minecraft:the_nether".into();
        s.inventory.swap(8, OFFHAND);
        s.inventory[0] = Some(crate::snapshot::Item::new("stone_axe", 1));
        s.inventory[7] = Some(crate::snapshot::Item::new("flint_and_steel", 1));
        s.selected = 7;
        let f = s.feet();
        let low = f.offset(-1, -1, 0);
        w.set(low, "air");
        w.set(low.down(), "netherrack");
        w.set(f.offset(1, 0, 0), "netherrack");
        w.set(f.offset(0, 0, -1), "netherrack");
        let mut bystander = s.entities[0].clone();
        bystander.id = 24;
        bystander.uuid = "24".into();
        bystander.pos.x += 3.;
        s.entities.push(bystander);
        assert!(c.prepare_defense(&s, &w, 9.));
        let controls = c.tick(&s, &w, &NoTrust).unwrap();
        assert!(controls.sneak && !controls.moving() && !controls.use_hold);
        s.attacker = None;
        s.tick += 1;
        assert!(!c.prepare_defense(&s, &w, 9.));
        c.defense = Some((23, s.millis + 1000));
        assert!(c.choose_target(&s, &NoTrust).is_none());
        s.attacker = Some(23);
        for bad in ["air", "lava", "magma_block", "gravel"] {
            w.set(low.down(), bad);
            assert!(!c.prepare_defense(&s, &w, 9.), "{bad}");
        }
    }

    #[test]
    fn require_active_aggression_and_yield_to_dragon_hazards_or_no_progress() {
        for reason in [
            "neutral", "unknown", "pack", "cloud", "fireball", "dragon", "edge", "player",
            "depleted", "teleport", "stall",
        ] {
            let (mut c, mut s, mut w) = iron();
            match reason {
                "neutral" => s.entities[0].hostile = false,
                "unknown" => s.attacker = None,
                "edge" => w.set(s.feet().offset(1, -1, 0), "air"),
                "depleted" => s.inventory[8] = None,
                "teleport" => s.entities[0].pos.z += 5.,
                "stall" => {
                    assert!(c.prepare_defense(&s, &w, 9.));
                    s.tick += 50;
                }
                _ => {
                    let mut e = s.entities[0].clone();
                    e.id = 24;
                    e.uuid = "24".into();
                    e.kind = match reason {
                        "cloud" => "area_effect_cloud",
                        "dragon" => "ender_dragon",
                        "fireball" => "dragon_fireball",
                        "player" => "player",
                        _ => "enderman",
                    }
                    .into();
                    e.is_player = reason == "player";
                    e.hostile = reason == "pack";
                    s.entities.push(e);
                }
            }
            assert!(!c.prepare_defense(&s, &w, 9.), "{reason}");
        }
    }

    #[test]
    fn renewed_anger_requires_a_fresh_attacker_after_the_mob_calms() {
        let (mut c, mut s, w) = iron();
        assert!(c.prepare_defense(&s, &w, 9.));
        s.tick += 1;
        s.entities[0].hostile = false;
        assert!(!c.prepare_defense(&s, &w, 9.));
        c.defense = Some((23, s.millis + 1000));
        assert!(c.choose_target(&s, &NoTrust).is_none());
        s.attacker = None;
        s.entities[0].hostile = true;
        assert!(!c.prepare_defense(&s, &w, 9.));
        s.entities[0].targeting_me = true;
        assert!(c.prepare_defense(&s, &w, 9.));
    }
}
