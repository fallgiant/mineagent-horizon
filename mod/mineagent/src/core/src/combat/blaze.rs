//! Jump through an observed blaze volley without changing aim, attack or shield.
use super::*;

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
}

fn incoming(s: &Snapshot, w: &dyn BlockView) -> bool {
    // One moving shot is evidence for the following shots of the burst.
    // A stationary, departing or occluded projectile is not.
    s.entities.iter().any(|e| {
        if !e.alive || e.short_kind() != "small_fireball" || e.vel.length() < 0.06 {
            return false;
        }
        let delta = s.pos.add(Vec3::new(0., 0.95, 0.)).sub(e.pos);
        let along = delta.dot(e.vel.normalize());
        along > 0.
            && along < 20.
            && delta.length_sqr() - along * along < 5.
            && line_of_sight(w, s.eye(), e.pos)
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
    // Reflexes and mission escapes can preempt combat for a whole burn.
    // Count actual observations before arbitration, even on those ticks.
    pub(crate) fn observe_exposure(&mut self, s: &Snapshot) {
        self.volley.observe(s);
    }
}

impl Volley {
    pub(super) fn reset(&mut self) {
        self.last_seen = None;
        self.holding = false;
    }

    pub(super) fn status(&self) -> Json {
        Json::obj()
            .with("observedTicks", self.ticks)
            .with("burningTicks", self.fire_ticks)
            .with("hurtEvents", self.hits)
            .with("pressureTicks", self.pressure)
            .with("jumpStarts", self.takeoffs)
    }

    fn observe(&mut self, s: &Snapshot) {
        if !s.in_world {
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
        if incoming(s, w) {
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
