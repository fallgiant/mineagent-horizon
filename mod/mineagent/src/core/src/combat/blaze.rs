//! Dodge in combat and cover stationary waits between campaign actions.
use super::*;
mod burn;
mod bow;

#[derive(Default)]
pub(super) struct Volley {
    last_seen: Option<u64>,
    holding: bool,
    previous: Option<(u64, f32)>,
    previous_input: Option<u64>,
    ticks: u64,
    fire_ticks: u64,
    hits: u64,
    takeoffs: u64,
    pressure: u64,
    idle_watch: Option<(i32, u64)>,
    guard_request: Option<(u64, u8)>,
    idle_blocks: u64,
    burn: burn::Escape,
    hunt: bow::HuntBow,
}

fn incoming(s: &Snapshot, w: &dyn BlockView) -> Option<Vec3> {
    // One moving shot is evidence for the following shots of the burst.
    // A stationary, departing or occluded projectile is not.
    s.entities.iter().find_map(|e| {
        if !e.alive || e.short_kind() != "small_fireball" || e.vel.length() < 0.06 {
            return None;
        }
        let delta = s.pos.add(Vec3::new(0., 0.95, 0.)).sub(e.pos);
        let along = delta.dot(e.vel.normalize());
        (along > 0.
            && along < 20.
            && delta.length_sqr() - along * along < 5.
            && line_of_sight(w, s.eye(), e.pos))
        .then_some(e.pos)
    })
}

fn safe_jump(s: &Snapshot, w: &dyn BlockView, c: &Controls) -> bool {
    if !s.on_ground || !s.vel.is_finite() || s.vel.horizontal_length() > 0.34 {
        return false;
    }
    let yaw = c.yaw.unwrap_or(s.yaw);
    let input = view_vector(yaw, 0.)
        .scale(c.forward as f64)
        .add(view_vector(yaw - 90., 0.).scale(c.strafe as f64))
        .normalize();
    // Sweep a conservative landing corridor, including existing lateral
    // momentum. No blind jumps over unloaded cells, ledges or fire.
    let travel = input
        .scale(if c.sprint { 3.8 } else { 2.3 })
        .add(s.vel.horizontal().scale(5.));
    let steps = (travel.length() * 2.5).ceil().max(1.) as usize;
    for i in 0..=steps {
        let center = s.pos.add(travel.scale(i as f64 / steps as f64));
        for dx in [-0.31, 0.31] {
            for dz in [-0.31, 0.31] {
                let p = center.add(Vec3::new(dx, 0., dz)).block();
                if !w.block(p.down()).is_some_and(|b| b.full() && b.standable())
                    || !(0..4).all(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| b.is_air()))
                {
                    return false;
                }
            }
        }
    }
    true
}

impl Combat {
    // This is a last-priority guard. Do not make a distant shooter a
    // pursuit target, particularly across a lava channel. A visible blaze
    // may have fired before its projectile entered the entity feed.
    pub(crate) fn idle_blaze_guard(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        if c.active
            || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            || !self.self_defense
            || !self.shield_enabled
            || self.paused
            || self.order.is_some()
            || self.guard.is_some()
            || !s.integrated
            || !s.in_world
            || s.dead
            || s.creative
            || !s.on_ground
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.inventory_pending
            || s.screen_open
            || s.menu.is_some()
            // Use becomes true before the shield becomes blocking. A
            // one-frame release here restarts the full warmup indefinitely.
            // Continue only our own immediately preceding, same-slot use.
            || s.using_item && !s.blocking && !self.volley.guard_request.is_some_and(|(at,slot)|
                s.tick.checked_sub(at) == Some(1) && slot == s.selected
                    && s.held().is_none_or(|it| it.short().ends_with("_sword")
                        || it.short().ends_with("_pickaxe") || it.short()=="stick"))
            || s.offhand_cooldown
            || !s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|d| d > 0)
            })
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
        {
            return;
        }
        let Some(blaze) = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == "blaze"
                    && e.alive
                    && e.health.is_none_or(|hp| hp > 0.)
                    && e.pos.is_finite()
                    // Knockback into a trench releases pursuit while a
                    // close blaze can still fire across the gap. Do not
                    // wait for a projectile inside shield warmup range.
                    && (9.0..=48. * 48.).contains(&e.pos.distance_sqr(s.pos))
            })
            .min_by_key(|e| {
                (
                    s.attacker != Some(e.id) && !e.targeting_me,
                    e.pos.block().dist_sqr(s.feet()),
                )
            })
        else {
            return;
        };
        let shot = incoming(s, w);
        let aim = shot.unwrap_or_else(|| blaze.eye());
        if !aim.is_finite()
            || shot.is_none() && !crate::clear_area::visible_target(w, s.eye(), aim.block())
        {
            return;
        }
        // Cover the opening and any observed burst. Leave a ten-tick
        // release window for idle work that requires a lowered shield.
        // Real incoming fire always renews the full window.
        let age = self
            .volley
            .idle_watch
            .filter(|(id, _)| *id == blaze.id)
            .and_then(|(_, t)| s.tick.checked_sub(t));
        if age.is_none_or(|dt| dt >= 70) || shot.is_some() {
            self.volley.idle_watch = Some((blaze.id, s.tick));
        } else if age.is_some_and(|dt| dt >= 60)
            && blaze.pos.distance_sqr(s.pos) >= 36. && s.health > 10.
        {
            return;
        }
        self.cover_wait(s, w, c, aim);
    }

    fn cover_wait(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls, aim: Vec3) {
        // An axe can strip logs, but this guard only uses the offhand
        // against air or the checked inert ceiling blocks below.
        let axe = self.order.as_ref().and_then(|o|o.request_id.as_deref())
            .is_some_and(|id|id.starts_with(crate::endgame::HUNT_BOW))
            && s.held().is_some_and(|it|it.short().ends_with("_axe"));
        if !axe && !Self::guard_hand(s, c) {
            c.active = c.select.is_some();
            return;
        }
        c.active = true;
        c.yaw = Some(look_angles(s.eye(), aim).0);
        // Shield direction is horizontal. Keep Use off nearby merchants
        // or workstations and allow a fresh aim observation before raising.
        c.pitch = Some(-75.);
        if !s.blocking && s.crosshair.is_some() {
            // In a tunnel the raised view can still hit the ceiling.
            // Never start Use against an entity, container or switch.
            let Some(crate::snapshot::Crosshair::Block { pos, .. }) = s.crosshair.as_ref() else {
                return;
            };
            if s.pitch > -70.
                || !w.block(*pos).is_some_and(|b| {
                    matches!(
                        b.id.as_str(),
                        "netherrack"
                            | "nether_bricks"
                            | "blackstone"
                            | "basalt"
                            | "cobblestone"
                            | "shroomlight"
                            | "polished_blackstone_bricks"
                            | "soul_soil"
                    )
                })
            {
                return;
            }
        }
        c.use_hold = true;
        self.last_block_tick = Some(s.tick);
        self.volley.guard_request = Some((s.tick, s.selected));
        self.volley.idle_blocks += 1;
    }

    // Reflexes and mission escapes can preempt combat for a whole burn.
    // Count actual observations before arbitration, even on those ticks.
    pub(crate) fn observe_exposure(&mut self, s: &Snapshot) {
        self.volley.observe(s);
    }
}

impl Volley {
    pub(super) fn reset(&mut self) {
        self.last_seen = None;
        self.idle_watch = None;
        self.guard_request = None;
        self.holding = false;
    }

    pub(super) fn status(&self) -> Json {
        Json::obj()
            .with("observedTicks", self.ticks)
            .with("burningTicks", self.fire_ticks)
            .with("hurtEvents", self.hits)
            .with("pressureTicks", self.pressure)
            .with("idleGuardTicks", self.idle_blocks)
            .with("jumpStarts", self.takeoffs)
    }

    fn observe(&mut self, s: &Snapshot) {
        if !s.in_world {
            self.burn = Default::default();
            self.previous = None;
            self.reset();
            return;
        }
        if self.previous.is_some_and(|(tick, _)| s.tick == tick) {
            return;
        }
        let hp = s.health + s.absorption;
        let old_hp = match self.previous {
            Some((tick, last)) if s.tick.saturating_sub(tick) == 1 => last,
            _ => {
                self.reset();
                hp
            }
        };
        if !s.on_fire || s.dead || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether") {
            self.burn = Default::default();
        }
        self.previous = Some((s.tick, hp));
        self.ticks += 1;
        self.fire_ticks += u64::from(s.on_fire);
        self.hits += u64::from(hp < old_hp);
    }

    pub(super) fn apply(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        if self
            .previous_input
            .is_none_or(|tick| s.tick.saturating_sub(tick) != 1)
        {
            self.reset();
        }
        self.previous_input = Some(s.tick);
        if !c.active
            || c.sneak
            || c.attack_hold
            || c.use_click
            || s.screen_open
            || s.dead
            || s.in_water
            || s.in_lava
            || s.gliding
            || s.vehicle.is_some()
            || !s.entities.iter().any(|e| {
                e.alive && e.short_kind() == "blaze" && e.pos.distance_sqr(s.pos) < 24. * 24.
            })
        {
            self.reset();
            return;
        }
        if incoming(s, w).is_some() {
            self.last_seen = Some(s.tick);
        }
        if !self
            .last_seen
            .is_some_and(|at| s.tick.saturating_sub(at) <= 16)
        {
            self.holding = false;
            return;
        }
        self.pressure += 1;
        if s.on_ground {
            self.holding = !c.jump && safe_jump(s, w, c);
            self.takeoffs += u64::from(self.holding);
        }
        c.jump |= self.holding;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn arena() -> (Snapshot, GridWorld, Controls) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.tick = 1;
        s.on_ground = true;
        s.entities = vec![
            EntityInfo {
                alive: true,
                kind: "minecraft:blaze".into(),
                pos: Vec3::new(0.5, 65., 9.),
                ..Default::default()
            },
            EntityInfo {
                alive: true,
                kind: "minecraft:small_fireball".into(),
                pos: Vec3::new(0.5, 65., 6.),
                vel: Vec3::new(0., 0., -0.55),
                ..Default::default()
            },
        ];
        let c = Controls {
            active: true,
            yaw: Some(0.),
            forward: 1.,
            use_hold: true,
            ..Default::default()
        };
        (s, sim.world, c)
    }

    fn wait_fixture() -> (Combat, Snapshot, GridWorld) {
        let (mut s, w, _) = arena();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.inventory[OFFHAND] = Some(crate::snapshot::Item::new("shield", 1));
        s.inventory[0] = Some(crate::snapshot::Item::new("iron_sword", 1));
        s.entities[0].pos = Vec3::new(0.5, 65., -32.5);
        s.entities[0].id = 41;
        s.entities.truncate(1);
        (Combat::default(), s, w)
    }

    #[test]
    fn idle_blaze_shield_owns_continuous_warmup_only_on_the_observed_free_hand() {
        for mode in ["warmup","new_slot","food","gap","cooldown"] {
            let (mut combat,mut s,w)=wait_fixture();
            s.entities[0].pos=s.pos.add(Vec3::new(1.66,1.4,6.13));
            for age in 0..=8 {
                s.tick+=1;
                s.using_item=age>0;
                s.blocking=age>=6;
                if age==3 {
                    match mode {
                        "new_slot"=>s.selected=1,
                        "food"=>s.inventory[0]=Some(crate::snapshot::Item::new("cooked_beef",1)),
                        "gap"=>s.tick+=1,
                        "cooldown"=>s.offhand_cooldown=true,
                        _=>{}
                    }
                }
                let mut input=Controls::idle();
                combat.idle_blaze_guard(&s,&w,&mut input);
                if age==3 && mode!="warmup" {
                    assert!(!input.active && !input.use_hold,"{mode}");
                    break;
                }
                assert!(input.use_hold && !input.moving(),"{mode} tick {age}");
            }
        }
    }

    #[test]
    fn unclaimed_close_volley_keeps_guard_at_the_lip_instead_of_pursuing() {
        for (range, health) in [(4.3, 13.3), (18., 6.6)] {
            let (mut combat, mut s, w) = wait_fixture();
            s.health = health;
            s.entities[0].pos = s.pos.add(Vec3::new(0., 0., range));
            for age in 0..=150 {
                s.tick += 1;
                s.using_item = age > 0;
                s.blocking = age >= 6;
                let mut c = Controls::idle();
                combat.idle_blaze_guard(&s, &w, &mut c);
                assert!(c.use_hold && !c.attack_click && !c.moving(), "{range} tick {age}");
            }
            s.tick += 1;
            let mut c = Controls { active: true, forward: 1., sprint: true, ..Controls::idle() };
            combat.idle_blaze_guard(&s, &w, &mut c);
            assert!(c.sprint && !c.use_hold && c.yaw.is_none());
        }
    }

    #[test]
    fn distant_blaze_covers_a_wait_without_chasing_and_releases_between_bursts() {
        let (mut combat, mut s, w) = wait_fixture();
        let mut input = Controls::idle();
        combat.idle_blaze_guard(&s, &w, &mut input);
        assert!(input.active && input.use_hold && !input.moving() && !input.attack_click);
        assert!(input.yaw.unwrap().abs() > 179.);
        assert!(combat.order.is_none() && combat.defense.is_none());
        s.tick += 60;
        let mut release = Controls::idle();
        combat.idle_blaze_guard(&s, &w, &mut release);
        assert!(!release.active);
        // An approaching fireball, even from the opposite direction,
        // takes precedence over the observed caster and the release gap.
        s.entities.push(arena().0.entities[1].clone());
        combat.idle_blaze_guard(&s, &w, &mut release);
        assert!(release.use_hold && release.yaw.unwrap().abs() < 1.);
        s.entities.truncate(1);
        s.tick += 1;
        let mut retreat = Controls {
            active: true,
            forward: 1.,
            sprint: true,
            ..Default::default()
        };
        combat.idle_blaze_guard(&s, &w, &mut retreat);
        assert!(retreat.sprint && !retreat.use_hold && retreat.yaw.is_none());
    }

    #[test]
    fn distant_guard_requires_an_exposed_solo_wait_and_an_available_shield() {
        for case in [
            "wall",
            "menu",
            "meal",
            "player",
            "cooldown",
            "other_world",
            "food_in_hand",
        ] {
            let (mut combat, mut s, mut w) = wait_fixture();
            match case {
                "wall" => {
                    for y in 64..=67 {
                        w.set(BlockPos::new(0, y, -8), "netherrack");
                    }
                }
                "menu" => s.screen_open = true,
                "meal" => s.using_item = true,
                "player" => s.entities[0].is_player = true,
                "cooldown" => s.offhand_cooldown = true,
                "other_world" => s.dimension = "overworld".into(),
                _ => s.inventory[0] = Some(crate::snapshot::Item::new("cooked_beef", 1)),
            }
            let mut input = Controls::idle();
            combat.idle_blaze_guard(&s, &w, &mut input);
            assert!(!input.use_hold && !input.moving(), "{case}");
            assert_eq!(input.select.is_some(), case == "food_in_hand");
        }
    }

    #[test]
    fn keeps_shield_and_rechecks_every_takeoff_until_volley_expires() {
        let (mut s, w, c) = arena();
        let mut v = Volley::default();
        for tick in 1..=20 {
            let mut input = c.clone();
            s.tick = tick;
            s.on_ground = tick == 1 || tick == 13;
            v.apply(&s, &w, &mut input);
            assert_eq!(input.jump, tick <= 17);
            assert!(input.use_hold);
            assert_eq!(input.yaw, c.yaw);
            s.entities.truncate(1);
        }
        assert_eq!(v.takeoffs, 2);
        assert_eq!(v.pressure, 17);
    }

    #[test]
    fn rejects_ledge_lava_fire_head_collision_and_unsafe_landing() {
        for (y, id) in [
            (63, "air"),
            (63, "lava"),
            (64, "fire"),
            (66, "stone"),
            (67, "stone"),
        ] {
            let (s, mut w, mut c) = arena();
            w.set(BlockPos::new(0, y, 2), id);
            Volley::default().apply(&s, &w, &mut c);
            assert!(!c.jump, "{y} {id}");
        }
        let (mut s, mut w, mut c) = arena();
        let mut v = Volley::default();
        v.apply(&s, &w, &mut c);
        assert!(c.jump);
        s.tick += 1;
        c.jump = false;
        w.set(BlockPos::new(0, 63, 2), "air");
        v.apply(&s, &w, &mut c);
        assert!(!c.jump);
    }

    #[test]
    fn ignores_departing_shots_other_projectiles_and_stale_pressure() {
        for case in 0..6 {
            let (mut s, mut w, mut c) = arena();
            match case {
                0 => s.entities[1].vel.z = 0.1,
                1 => s.entities[1].kind = "arrow".into(),
                2 => s.entities[1].pos.x = 8.,
                3 => {
                    s.entities.remove(0);
                }
                4 => w.set(BlockPos::new(0, 65, 4), "stone"),
                _ => c.sneak = true,
            }
            Volley::default().apply(&s, &w, &mut c);
            assert!(!c.jump, "{case}");
        }
        let (mut s, w, mut c) = arena();
        let mut v = Volley::default();
        v.apply(&s, &w, &mut c);
        s.entities.truncate(1);
        s.tick += 2;
        c.jump = false;
        v.apply(&s, &w, &mut c);
        assert!(!c.jump);
    }

    #[test]
    fn counts_health_losses_and_burn_ticks_once_per_snapshot() {
        let (mut s, _, _) = arena();
        let mut v = Volley::default();
        for (i, hp) in [20, 16, 16, 17, 12, 12].into_iter().enumerate() {
            s.tick = i as u64;
            s.health = hp as f32;
            s.on_fire = i >= 2;
            v.observe(&s);
            v.observe(&s);
        }
        assert_eq!((v.hits, v.fire_ticks, v.ticks), (2, 4, 6));
    }
}
