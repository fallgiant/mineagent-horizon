//! Jump through an observed blaze volley without changing aim, attack or shield.
use super::*;

#[derive(Default)]
pub(super) struct Volley {
    last_seen: Option<u64>,
    holding: bool,
    previous: Option<(u64, u32)>,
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

impl Volley {
    pub(super) fn reset(&mut self) {
        self.last_seen = None;
        self.holding = false;
    }

    pub(super) fn status(&self) -> Json {
        Json::obj()
            .with("combatTicks", self.ticks)
            .with("burningTicks", self.fire_ticks)
            .with("hurtEvents", self.hits)
            .with("pressureTicks", self.pressure)
            .with("jumpStarts", self.takeoffs)
    }

    pub(super) fn apply(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        if self.previous.is_some_and(|(tick, _)| s.tick == tick) {
            return;
        }
        let old_hurt = match self.previous {
            Some((tick, hurt)) if tick + 1 == s.tick => hurt,
            _ => {
                self.reset();
                0
            }
        };
        self.previous = Some((s.tick, s.hurt_time));
        self.ticks += 1;
        self.fire_ticks += u64::from(s.on_fire);
        self.hits += u64::from(s.hurt_time > old_hurt);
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
