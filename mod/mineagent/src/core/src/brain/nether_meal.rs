//! Recover regeneration during a passive Nether poll, never during an offer,
//! pursuit, or active volley. Recheck the entire gap until hunger increases.
use super::*;

#[derive(Default)]
pub(super) struct Window {
    caster: Option<i32>,
    shots: [(i32, u64); 3],
    count: usize,
    bite: Option<(u64, u64, u32)>, // start tick, meal clock and initial hunger
    retry: u64,
}

impl Window {
    // A shooter can remain visible across a lava cut for minutes. Only a
    // full burst from the same distant, isolated shooter buys a short gap.
    // Mere absence of fireballs is not a shot timer.
    fn clear(&mut self, s: &Snapshot) -> bool {
        let mut caster = None;
        let mut blocked = false;
        for e in s
            .entities
            .iter()
            .filter(|e| e.alive && e.health != Some(0.))
        {
            let d = e.pos.distance_sqr(s.pos);
            if e.is_player || !d.is_finite() {
                return false;
            }
            if d > 48. * 48. {
                continue;
            }
            match e.short_kind() {
                "blaze" => {
                    if d < 15. * 15. || caster.replace(e).is_some() {
                        self.caster = None;
                        return false;
                    }
                }
                "small_fireball" => blocked = true,
                "fireball" | "arrow" | "spectral_arrow" | "trident" | "wither_skull" | "ghast" => {
                    return false;
                }
                _ if e.targeting_me || e.fuse_lit || e.hostile && d < 24. * 24. => return false,
                _ => {}
            }
        }
        if self.caster != caster.map(|e| e.id) {
            self.caster = caster.map(|e| e.id);
            self.count = 0;
        }
        let Some(e) = caster else {
            return !blocked;
        };
        if blocked {
            for shot in s.entities.iter().filter(|p| {
                p.alive
                    && p.short_kind() == "small_fireball"
                    && p.pos.distance_sqr(e.eye()) <= 36.
                    && p.vel.is_finite()
                    && p.vel.dot(s.pos.sub(p.pos)) > 0.
            }) {
                if self.shots[..self.count]
                    .iter()
                    .any(|&(id, _)| id == shot.id)
                {
                    continue;
                }
                if self.count == 3 || self.count > 0 && s.tick.saturating_sub(self.shots[0].1) > 20
                {
                    self.count = 0;
                }
                self.shots[self.count] = (shot.id, s.tick);
                self.count += 1;
            }
            return false;
        }
        self.count == 3
            && self.shots[2].1.saturating_sub(self.shots[0].1) >= 8
            && s.tick
                .checked_sub(self.shots[2].1)
                .is_some_and(|age| (12..=if self.bite.is_some() { 110 } else { 65 }).contains(&age))
            && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|n| n > 0)
            })
    }
}

impl Brain {
    pub(super) fn nether_wait_meal(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView) {
        let stage = &c.stages[c.index];
        let gap = &mut c.nether_meal;
        if !s.in_world
            || s.dead
            || !s.integrated
            || s.creative
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || stage.b("freshWorld") != Some(true)
            || !matches!(stage.s("goal"), Some("eyes" | "dragon" | "credits"))
        {
            *gap = Window::default();
            return;
        }
        let quiet = gap.clear(s);
        let idle = quiet
            && c.phase == "endgame"
            && !c.awaiting
            && c.last.s("action") == Some("game.get_state")
            && matches!(
                c.last.get("next").and_then(|n| n.s("kind")),
                Some("fortress" | "pearls")
            )
            && c.last.s("strategy").is_none()
            && !c.barter.active()
            && !c.evade.active()
            && c.gold_pin.is_none()
            && !c.reclaim.active()
            && c.entry.is_none()
            && self.nav_task.is_none()
            && self.mission.is_none()
            && !self.combat.engaged()
            && self.combat.order.is_none()
            && !self.extra.busy()
            && !self.extra.paused
            && self.jobs.running().is_none()
            && self.clear.is_none()
            && !self.workshop.busy()
            && self.reflexes.active.is_none()
            && self.eat_job.is_none()
            && !s.screen_open
            && s.menu.is_none()
            && s.on_ground
            && !s.on_fire
            && s.hurt_time == 0
            && s.damage_taken == 0.
            && !s.in_lava
            && !s.in_water
            && s.vehicle.is_none()
            && s.vehicle_id.is_none()
            && s.vel.horizontal_length() < 0.06
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && retreat_meal::dry(w, s.feet());
        if let Some((start, clock, food)) = gap.bite {
            if s.food > food || !self.eating.is_some_and(|(t, f, _)| t == clock && f == food) {
                gap.bite = None;
            } else if !idle || s.tick.saturating_sub(start) > 45 {
                gap.bite = None;
                self.eating = None;
                let mut release = Controls::idle();
                self.combat.release_meal(s, &mut release);
                if self.pending_select.is_none() {
                    self.pending_select = release.select;
                }
                c.next = s.millis.saturating_add(100);
                self.event("nether_meal_interrupted", Json::obj().with("food", s.food));
            }
            return;
        }
        if !idle
            || s.food >= 18
            || s.health >= 18.
            || s.tick < gap.retry
            || s.inventory_pending
            || s.using_item && !s.blocking
            || self.eating.is_some()
            || !self.pending_inventory.is_empty()
            || self.pending_select.is_some()
            || self.pending_look.is_some()
            || gap.caster.is_some() && (!self.combat.self_defense || !self.combat.shield_enabled)
        {
            return;
        }
        let slot = s
            .inventory
            .iter()
            .take(36)
            .enumerate()
            .filter_map(|(i, item)| {
                let item = item.as_ref()?;
                if item.count == 0
                    || !matches!(
                        item.short(),
                        "bread"
                            | "baked_potato"
                            | "golden_carrot"
                            | "cooked_beef"
                            | "cooked_chicken"
                            | "cooked_porkchop"
                            | "cooked_mutton"
                            | "cooked_cod"
                            | "cooked_salmon"
                            | "cooked_rabbit"
                    )
                {
                    return None;
                }
                let (n, sat) = inventory::food_value(&item.id)?;
                Some(((s.food + n >= 20, i < 9, (sat * 10.) as u32), i))
            })
            .max_by_key(|&(score, _)| score);
        if let Some((_, slot)) = slot {
            self.stage_gap_meal(s, slot, "nether_wait_meal");
            gap.retry = s.tick.saturating_add(60);
            if self.eating.is_some() {
                gap.bite = Some((s.tick, s.millis, s.food));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item, OFFHAND};

    fn waiting(kind: &str) -> (Brain, Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut b = Brain::new("qa", "session".into());
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.health = 10.6;
        s.food = 17;
        s.saturation = 0.;
        s.millis = 10000;
        s.inventory[3] = Some(Item::new("cooked_beef", 12));
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        let args = Json::obj().with("goal", "eyes").with("freshWorld", true);
        let r = b.call("agent.campaign_start", &args, &s, &sim.world);
        assert_eq!(r.b("active"), Some(true), "{r}");
        let c = b.campaign.as_mut().unwrap();
        c.phase = "endgame";
        c.next = 30000;
        c.last = Json::obj()
            .with("action", "game.get_state")
            .with("next", Json::obj().with("kind", kind));
        (b, s, sim.world)
    }

    fn volley(b: &mut Brain, s: &mut Snapshot, w: &GridWorld, n: usize) {
        let caster = s.pos.add(Vec3::new(18., 0., 0.));
        s.entities.push(EntityInfo {
            id: 41,
            alive: true,
            hostile: true,
            kind: "minecraft:blaze".into(),
            pos: caster,
            height: 1.8,
            ..Default::default()
        });
        for i in 0..n {
            s.tick = 100 + 6 * i as u64;
            s.entities.push(EntityInfo {
                id: 63 + i as i32,
                alive: true,
                kind: "minecraft:small_fireball".into(),
                pos: caster.add(Vec3::new(-1., 1.4, 0.)),
                vel: Vec3::new(-0.35, 0., 0.),
                ..Default::default()
            });
            b.campaign_tick(s, w);
            assert!(b.eating.is_none());
        }
        s.entities.truncate(1);
        s.tick = 137;
    }

    #[test]
    fn healing_requires_clear_gap_and_stops_immediately_on_new_contact() {
        for case in [
            "unknown",
            "partial",
            "fresh",
            "late",
            "no_shield",
            "close",
            "extra",
            "burn",
            "hit",
        ] {
            let (mut b, mut s, w) = waiting("fortress");
            volley(
                &mut b,
                &mut s,
                &w,
                match case {
                    "unknown" => 0,
                    "partial" => 2,
                    _ => 3,
                },
            );
            match case {
                "late" => s.tick = 178,
                "fresh" => s.tick = 118,
                "no_shield" => s.inventory[OFFHAND] = None,
                "close" => s.entities[0].pos.x = 10.,
                "extra" => {
                    let mut extra = s.entities[0].clone();
                    extra.id += 1;
                    s.entities.push(extra);
                }
                "burn" => s.on_fire = true,
                "hit" => s.hurt_time = 1,
                _ => {}
            }
            b.campaign_tick(&s, &w);
            assert!(b.eating.is_none(), "{case}");
        }
        let (mut b, mut s, w) = waiting("fortress");
        volley(&mut b, &mut s, &w, 3);
        s.blocking = true;
        b.campaign_tick(&s, &w);
        assert_eq!(b.eating, Some((s.millis, 17, Some(3))));
        s.blocking = false;
        s.using_item = true;
        s.selected = 3;
        s.tick += 1;
        s.entities.push(EntityInfo {
            id: 79,
            alive: true,
            kind: "minecraft:small_fireball".into(),
            pos: s.pos.add(Vec3::new(6., 1., 0.)),
            ..Default::default()
        });
        b.campaign_tick(&s, &w);
        assert!(b.eating.is_none());
        assert_ne!(b.pending_select, None);
        assert_eq!(s.count("cooked_beef"), 12);
    }

    #[test]
    fn quiet_pearls_wait_leaves_food_receipt_to_the_normal_controller() {
        let (mut b, mut s, w) = waiting("pearls");
        b.campaign_tick(&s, &w);
        assert_eq!(b.eating, Some((s.millis, 17, Some(3))));
        s.food = 20;
        s.tick += 33;
        b.tick(&s, &w);
        assert!(b.eating.is_none());
        assert!(b.events.events.iter().any(|e| e.kind == "ate"));
    }

    #[test]
    fn a_burn_retreat_replans_only_uncommitted_supply_walks() {
        for (kind, strategy, burn, cancel) in [
            ("pearls", None, true, true),
            ("fortress", None, true, true),
            ("fortress", None, false, false),
            ("return", None, true, false),
            ("pearls", Some("return_for_food"), true, false),
        ] {
            let (mut b, mut s, w) = waiting(kind);
            s.on_fire = true;
            b.combat.state = if burn { "burn_retreat" } else { "burn_guard" };
            let c = b.campaign.as_mut().unwrap();
            c.last.set("action", "baritone.goto");
            if let Some(tag) = strategy {
                c.last.set("strategy", tag);
            }
            b.nav.start(
                Goal::Block(s.feet().offset(4, 0, 0)),
                NavSettings::default(),
            );
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), cancel, "{kind} {strategy:?} {burn}");
            assert!(b.eating.is_none());
        }
    }
}
