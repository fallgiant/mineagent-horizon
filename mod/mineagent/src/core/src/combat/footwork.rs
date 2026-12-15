//! Short-horizon movement for duels. The navigator still owns long paths.
use super::*;

#[derive(Default)]
pub(super) struct Motion {
    last: Option<(u64, Vec3, Option<f32>)>,
    velocity: Vec3,
    hurt_at: Option<u64>,
    close_out: bool,
    reset_at: Option<u64>,
    side: f32,
    until: u64,
}

impl Motion {
    // In multiplayer the interpolated position may be moving while the last
    // velocity packet still reads zero. Avoid extrapolating a teleport.
    pub fn observe(&mut self, tick: u64, t: &mut EntityInfo) {
        if !t.is_player {
            return;
        }
        let mut v = if t.vel.is_finite() { t.vel } else { Vec3::ZERO };
        if let Some((at, pos, hp)) = self.last {
            let dt = tick.saturating_sub(at);
            if dt == 0 {
                t.vel = self.velocity;
                return;
            }
            let delta = t.pos.sub(pos).scale(1. / dt as f64);
            if dt > 5 || !delta.is_finite() || delta.length() > 2.5 {
                *self = Self::default();
                v = Vec3::ZERO;
            } else {
                if hp.zip(t.health).is_some_and(|(a, b)| a > b) {
                    self.hurt_at = Some(tick);
                }
                let measured = if delta.horizontal_length() > 0.01 { delta } else { v };
                let weight = if measured.horizontal().dot(self.velocity.horizontal()) < 0. {
                    1.
                } else {
                    0.78
                };
                v = measured.scale(weight).add(self.velocity.scale(1. - weight));
                v.y = if delta.y.abs() > 0.005 { delta.y } else { t.vel.y };
                if !v.y.is_finite() {
                    v.y = 0.;
                }
            }
        }
        let speed = v.horizontal_length();
        if speed > 0.65 {
            v = v.horizontal().scale(0.65 / speed).add(Vec3::new(0., v.y, 0.));
        }
        self.velocity = v;
        self.last = Some((tick, t.pos, t.health));
        t.vel = v;
    }

    // A mirrored duel cannot progress if both players back away at the
    // same HP threshold. Only a specific fight order permits recommitting.
    // When the server hides other players' health, take a short reset first.
    pub fn withdraw(&mut self, s: &Snapshot, t: &EntityInfo, ordered: bool, can_heal: bool, meal: bool) -> bool {
        self.close_out = false;
        // The caller revalidates the short forage order and footing on
        // every tick and holds still instead of following a fleeing mob.
        if s.health > 6. || (meal && ordered && !can_heal && !t.is_player && !t.hostile) {
            self.reset_at = None;
            return false;
        }
        if !ordered
            || !t.is_player
            || can_heal
            || s.entities
                .iter()
                .any(|e| e.alive && e.id != t.id && (e.hostile || e.fuse_lit || e.targeting_me) && e.pos.distance_sqr(s.pos) < 36.)
        {
            self.reset_at = None;
            return true;
        }
        let at = *self.reset_at.get_or_insert(s.tick);
        let elapsed = s.tick.saturating_sub(at);
        self.close_out = match t.health {
            Some(hp) => {
                // A modest deficit against an immobilized opponent used to
                // bounce forever across the six-block retreat threshold.
                // Reset first, then re-engage a lone target on a full charge.
                let deficit = hp - (s.health + s.absorption);
                // A large deficit still needs a bounded reset in an
                // explicitly ordered duel with no healing. Otherwise a
                // slower pursuer and a retreating player hover at six
                // blocks indefinitely. Wait through knockback and recharge.
                let reset = if deficit <= 4.5 { 28 } else { 44 };
                deficit <= 1.5 || (elapsed >= reset && s.hurt_time == 0
                    && s.attack_strength >= 0.95 && s.on_ground)
            }
            None => elapsed >= 18,
        };
        !self.close_out
    }

    pub fn pressing(&self, tick: u64) -> bool {
        self.hurt_at.is_some_and(|at| tick.saturating_sub(at) < 7)
    }

    pub fn steer(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, c: &mut Controls, mode: Mode, retreat: bool) -> &'static str {
        let yaw = c.yaw.unwrap_or(s.yaw);
        let front = view_vector(yaw, 0.);
        let left = view_vector(yaw - 90., 0.);
        let gap = t.pos.sub(s.pos).horizontal();
        let side_speed = t.vel.dot(left);
        let ranged = t.main_hand.as_deref().is_some_and(|i| i.ends_with("bow") || i.ends_with("trident"));
        let descending = diving(s, t);
        // A charged fighter must be able to cross the reach boundary even
        // below half health. Otherwise two shield users circle at 3.5 forever.
        let exposed = s.attack_strength < 0.86 && (s.hurt_time > 0 || s.health + s.absorption < 10.);
        let press = self.pressing(s.tick) || t.hurt_time > 0 || ranged;
        let charging = s.attack_strength < 0.72 && !press;
        let aggressive = mode == Mode::Insane;
        let horizon = if aggressive { 3. } else { 4. };
        let reach = if s.entity_reach > 0. { s.entity_reach.min(4.) } else { 3. };
        let drawing = c.use_hold && s.held().is_some_and(|i| matches!(i.short(), "bow" | "crossbow" | "trident"));
        let ideal = if drawing && !retreat && !descending {
            gap.length().clamp(8., 20.)
        } else if retreat || descending {
            6.5
        } else if (self.close_out || s.offhand().is_some_and(|i| i.short() == "shield")) && s.attack_strength >= 0.86 {
            reach - 0.65
        } else if t.blocking {
            reach - 0.85
        } else if charging || exposed {
            reach + 0.43
        } else if press {
            reach - 0.62
        } else {
            reach - if aggressive { 0.32 } else { 0.16 }
        };
        let predicted = gap.add(t.vel.horizontal().scale(horizon)).sub(s.vel.horizontal().scale(0.65));
        let closing = t.vel.dot(gap.normalize()) < -0.13;
        // Direction changes follow the opponent's cuts, damage and the
        // available space. Hold a side briefly to avoid left/right chatter.
        if self.side == 0. || s.tick >= self.until {
            self.side = if self.side == 0. { 1. } else { -self.side };
            self.until = s.tick + if aggressive { 8 } else { 15 };
        }
        let preference = if side_speed.abs() > 0.09 {
            side_speed.signum() as f32 * if descending || charging || retreat { -1. } else { 1. }
        } else {
            self.side
        };
        let sweep = t.blocking || ranged || descending || drawing;
        // Concede sideways speed to a fleeing player only if our forward
        // component can still close. A diagonal sprint loses nearly 30% of
        // its forward speed. Match cuts, but don't orbit outside reach.
        let radial = gap.normalize();
        let running = t.vel.dot(radial) > 0.13;
        let intercept = !retreat && !descending && !drawing && gap.length() > reach + 0.25
            && (running || press || s.attack_strength >= 0.86);
        // A 1.36-block sprint probe can reject the last half-block into
        // reach when the target is surrounded by webs. Approach on foot
        // with a fresh, shorter swept check, or commit to a safe flank.
        let web_pressure = !retreat && !descending && !drawing && !c.attack_click
            && !c.jump && s.on_ground && gap.length() > reach + 0.25 && gap.length() < reach + 2.
            && front.dot(radial) > 0.9 && [0.6, 1., 1.36, 1.75].into_iter().any(|d| {
                let p = s.pos.add(radial.scale(d)).block();
                [p, p.up()].into_iter().any(|q| w.block(q).is_some_and(|b| b.id == "cobweb"))
            });
        if web_pressure {
            self.until = s.tick + 10;
        }
        let advance = predicted.normalize();
        let travel = if c.use_hold {
            0.39
        } else if aggressive {
            0.77
        } else {
            0.89
        };
        let mut best = (f64::NEG_INFINITY, 0., 0.);
        for (f, l) in INPUTS {
            if c.attack_click && f > 0. {
                continue;
            }
            let dir = front.scale(f as f64).add(left.scale(l as f64)).normalize();
            if (retreat || descending) && dir.dot(gap) > 0.001 {
                continue;
            }
            let step = dir.scale(travel);
            let distance = predicted.sub(step).length();
            let mut score = -(distance - ideal).abs() * 3.8;
            if retreat || descending {
                score = distance * 4.;
            }
            if distance < 1.6 {
                score -= (1.6 - distance) * 5.;
            }
            if l != 0. {
                score += if sweep {
                    2.0
                } else if gap.length() < 5. {
                    0.88
                } else {
                    0.24
                };
                if preference == l {
                    score += if side_speed.abs() > 0.09 { 1.05 } else { 0.35 };
                }
            }
            if intercept {
                let urgency = if running { 5.5 } else { 2.8 };
                score += dir.dot(advance) * urgency;
            }
            if web_pressure {
                if f > 0. {
                    score += dir.dot(radial) * 3.;
                } else if f == 0. && l != 0. {
                    score += if l == self.side { 2.5 } else { 1. };
                }
            }
            if charging && closing && f < 0. {
                score += 0.65;
            }
            if descending && l != 0. {
                score += 1.2;
            }
            // Don't strafe into a second attacker, a bystander or a lit fuse.
            for e in s
                .entities
                .iter()
                .filter(|e| e.id != t.id && e.alive && (e.hostile || e.is_player || e.fuse_lit) && e.pos.distance_sqr(s.pos) < 49.)
            {
                let dist = e.pos.add(e.vel.scale(2.)).distance(s.pos.add(step));
                score -= (if e.fuse_lit { 6. - dist } else { 2.3 - dist }).max(0.) * if e.fuse_lit { 8. } else { 4. };
            }
            if score <= best.0 {
                continue;
            }
            if (f != 0. || l != 0.) && !lane(w, s, dir)
                && !(web_pressure && f > 0. && l == 0. && s.vel.horizontal_length() < 0.24
                    && swept_lane(w, s, dir, [0.25, 0.52, 0.82])) {
                continue;
            }
            best = (score, f, l);
        }
        c.forward = best.1;
        c.strafe = best.2;
        c.sprint = !web_pressure && c.forward > 0. && !c.jump && s.on_ground && s.food > 6 && !c.use_hold
            && (gap.length() > 3.4 || (running || press) && gap.length() > reach - 0.45);
        if c.strafe != 0. && c.strafe != self.side {
            self.side = c.strafe;
            self.until = s.tick + if aggressive { 6 } else { 10 };
        }
        if c.strafe == 0. && c.forward == 0. {
            "hold_range"
        } else if descending {
            "evade_dive"
        } else if retreat {
            "withdrawing"
        } else if drawing {
            "kite"
        } else if web_pressure {
            if c.forward > 0. { "web_pressure" } else { "web_flank" }
        } else if c.forward < 0. {
            "spacing"
        } else if t.blocking && c.strafe != 0. {
            "flanking"
        } else if c.forward > 0. && press {
            "pressure"
        } else if c.forward > 0. {
            "closing"
        } else {
            "orbiting"
        }
    }
}

pub(super) fn diving(s: &Snapshot, t: &EntityInfo) -> bool {
    t.is_player && t.vel.y < -0.24 && t.pos.y - s.pos.y > 0.8 && t.pos.sub(s.pos).horizontal_length() < 4.2
}

const INPUTS: [(f32, f32); 9] = [
    (0., 0.),
    (0., 1.),
    (0., -1.),
    (1., 1.),
    (1., -1.),
    (-1., 1.),
    (-1., -1.),
    (1., 0.),
    (-1., 0.),
];

// Check the swept footprint, including the landing when already jumping.
// Fail closed on unloaded chunks, ledges and snaring blocks.
fn lane(w: &dyn BlockView, s: &Snapshot, dir: Vec3) -> bool {
    swept_lane(w, s, dir, [0.34, 0.83, 1.36])
}

fn swept_lane(w: &dyn BlockView, s: &Snapshot, dir: Vec3, distances: [f64; 3]) -> bool {
    if s.gliding || s.in_water {
        return false;
    }
    let side = Vec3::new(-dir.z, 0., dir.x);
    let mut seen = [BlockPos::default(); 9];
    let mut used = 0;
    for d in distances {
        let center = s.pos.add(dir.scale(d));
        for a in [-0.3, 0., 0.3] {
            let p = center.add(side.scale(a)).block();
            if seen[..used].contains(&p) {
                continue;
            }
            seen[used] = p;
            used += 1;
            if ![p, p.up()]
                .iter()
                .all(|q| w.block(*q).is_some_and(|b| b.passable() && b.id != "cobweb" && !b.is_water()))
            {
                return false;
            }
            let mut floor = p.down();
            let mut supported = false;
            for _ in 0..if s.on_ground { 1 } else { 3 } {
                let Some(b) = w.block(floor) else {
                    return false;
                };
                if b.standable() {
                    supported = true;
                    break;
                }
                if !b.passable() || b.id == "cobweb" || b.is_water() {
                    return false;
                }
                floor = floor.down();
            }
            if !supported {
                return false;
            }
        }
    }
    true
}

pub(super) fn dodge(s: &Snapshot, w: &dyn BlockView, yaw: f32, threat: &EntityInfo, eta: f64) -> (f32, f32) {
    let front = view_vector(yaw, 0.);
    let left = view_vector(yaw - 90., 0.);
    let ray = threat.vel.horizontal().normalize();
    let offset = s.pos.sub(threat.pos).horizontal().add(s.vel.horizontal().scale(eta.min(1.5)));
    let mut best = (f64::NEG_INFINITY, 0., 0.);
    for (f, l) in INPUTS {
        if f == 0. && l == 0. {
            continue;
        }
        let dir = front.scale(f as f64).add(left.scale(l as f64)).normalize();
        let projected = offset.add(dir.scale((eta * 0.2).clamp(0.2, 1.2)));
        let score = projected.sub(ray.scale(projected.dot(ray))).length() + dir.dot(s.vel.horizontal()) * 0.3;
        if score > best.0 && lane(w, s, dir) {
            best = (score, f, l);
        }
    }
    (best.1, best.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn duel(gap: f64) -> (Snapshot, EntityInfo, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.on_ground = true;
        s.entity_reach = 3.;
        s.attack_strength = 1.;
        let t = EntityInfo {
            id: 9,
            is_player: true,
            health: Some(20.),
            alive: true,
            pos: s.pos.add(Vec3::new(0., 0., gap)),
            ..Default::default()
        };
        (s, t, sim.world)
    }

    fn choose(s: &Snapshot, t: &EntityInfo, w: &GridWorld, m: Mode) -> Controls {
        let mut c = Controls::default();
        Motion::default().steer(s, t, w, &mut c, m, false);
        c
    }

    #[test]
    fn packet_motion_reversals_damage_and_teleports() {
        let (_, mut t, _) = duel(3.);
        let mut motion = Motion::default();
        motion.observe(10, &mut t);
        t.pos.x += 0.32;
        t.health = Some(15.);
        motion.observe(12, &mut t);
        assert!(t.vel.x > 0.1 && t.vel.x < 0.17);
        assert!(motion.pressing(14) && !motion.pressing(19));
        t.pos.x -= 0.22;
        motion.observe(13, &mut t);
        assert!((t.vel.x + 0.22).abs() < 0.01);
        t.pos.z += 30.;
        motion.observe(14, &mut t);
        assert_eq!(t.vel, Vec3::ZERO);
        assert!(!motion.pressing(14));
        t.vel = Vec3::new(6., 0., 0.);
        motion.observe(30, &mut t);
        assert_eq!(t.vel, Vec3::ZERO);
    }

    #[test]
    fn predicts_charge_and_flight_from_same_initial_distance() {
        for m in [Mode::Legit, Mode::Insane] {
            let (mut s, mut t, w) = duel(2.9);
            t.vel.z = 0.28;
            let chase = choose(&s, &t, &w, m);
            assert!(chase.forward > 0.);
            t.vel.z = -0.25;
            s.attack_strength = 0.32;
            let space = choose(&s, &t, &w, m);
            assert!(space.forward < 0. && !space.sprint);
            t.vel = Vec3::ZERO;
            let reset = choose(&s, &t, &w, m);
            t.hurt_time = 6;
            let punish = choose(&s, &t, &w, m);
            assert!(punish.forward > reset.forward);
        }
    }

    #[test]
    fn sprint_pursuit_closes_on_straight_retreat_and_respects_unsafe_lanes() {
        for mode in [Mode::Legit, Mode::Insane] {
            let (mut s, mut t, mut w) = duel(3.7);
            t.vel.z = 0.275;
            let c = choose(&s, &t, &w, mode);
            assert!(c.sprint && c.forward > 0. && c.strafe == 0.);
            s.food = 6;
            assert!(!choose(&s, &t, &w, mode).sprint);
            s.food = 20;
            w.set(BlockPos::new(0, 63, 1), "lava");
            let c = choose(&s, &t, &w, mode);
            assert!(c.forward <= 0. || c.strafe != 0.);
        }
    }

    #[test]
    fn walks_up_to_web_edge_then_flanks_without_reversing_or_stepping_into_lava() {
        for mode in [Mode::Legit, Mode::Insane] {
            let (mut s, mut t, mut w) = duel(3.8);
            s.pos.z = 0.8;
            t.pos.z += 0.3;
            w.set(BlockPos::new(0, 64, 2), "cobweb");
            let c = choose(&s, &t, &w, mode);
            assert!(c.forward > 0. && c.strafe == 0. && !c.sprint);
            s.pos.z += 0.5;
            t.pos.z += 0.5;
            let mut motion = Motion::default();
            for tick in 0..24 {
                s.tick = tick;
                let mut c = Controls::default();
                assert_eq!(motion.steer(&s, &t, &w, &mut c, mode, false), "web_flank");
                assert!(c.strafe > 0. && c.forward == 0.);
            }
            w.set(BlockPos::new(1, 63, 1), "lava");
            let mut c = Controls::default();
            motion.steer(&s, &t, &w, &mut c, mode, false);
            assert!(c.strafe < 0.);
        }
    }

    #[test]
    fn intercepts_lateral_cuts_and_sidesteps_dives() {
        for m in [Mode::Legit, Mode::Insane] {
            let (s, mut t, w) = duel(3.);
            for dir in [-1., 1.] {
                t.vel.x = dir * 0.22;
                assert_eq!(choose(&s, &t, &w, m).strafe, dir as f32);
            }
            t.vel.y = -0.8;
            t.pos.y += 2.;
            let c = choose(&s, &t, &w, m);
            assert!(c.forward <= 0. && c.strafe < 0. && !c.sprint);
        }
    }

    #[test]
    fn avoids_web_fire_water_walls_unloaded_and_void_on_flank() {
        for m in [Mode::Legit, Mode::Insane] {
            let (s, mut t, mut w) = duel(2.4);
            t.blocking = true;
            assert!(choose(&s, &t, &w, m).strafe > 0.);
            for block in ["cobweb", "water", "fire", "stone", "lava"] {
                for z in -2..=2 {
                    w.set(BlockPos::new(1, 64, z), block);
                }
                assert!(choose(&s, &t, &w, m).strafe < 0., "{block}");
            }
            for z in -2..=2 {
                w.set(BlockPos::new(1, 64, z), "air");
                w.set(BlockPos::new(1, 63, z), "air");
            }
            assert!(choose(&s, &t, &w, m).strafe < 0.);
            w.limit = 0;
            let c = choose(&s, &t, &w, m);
            assert_eq!((c.forward, c.strafe), (0., 0.));
        }
    }

    #[test]
    fn checks_landing_and_secondary_attackers() {
        for m in [Mode::Legit, Mode::Insane] {
            let (mut s, t, mut w) = duel(2.8);
            let mut other = t.clone();
            other.id = 10;
            other.pos = s.pos.add(Vec3::new(1., 0., 0.));
            s.entities.push(other);
            assert!(choose(&s, &t, &w, m).strafe < 0.);
            s.entities.clear();
            s.pos.y += 1.2;
            s.on_ground = false;
            assert!(choose(&s, &t, &w, m).strafe > 0.);
            for z in -2..=2 {
                w.set(BlockPos::new(1, 63, z), "magma_block");
            }
            assert!(choose(&s, &t, &w, m).strafe < 0.);
        }
    }

    #[test]
    fn projectile_evasion_uses_trajectory_during_turn_and_checks_landing() {
        let (s, mut arrow, mut w) = duel(5.);
        arrow.vel = Vec3::new(0., 0., -1.);
        arrow.pos.x += 0.2;
        assert_eq!(dodge(&s, &w, 0., &arrow, 5.), (0., -1.));
        assert_eq!(dodge(&s, &w, 90., &arrow, 5.), (1., 0.));
        for z in -2..=2 {
            w.set(BlockPos::new(-1, 64, z), "fire");
        }
        assert_eq!(dodge(&s, &w, 0., &arrow, 5.), (0., 1.));
        w.limit = 0;
        assert_eq!(dodge(&s, &w, 0., &arrow, 5.), (0., 0.));
    }

    #[test]
    fn sustained_orbit_changes_direction_on_mode_specific_cadence() {
        let (mut s, t, w) = duel(2.8);
        let mut modes = Vec::new();
        for m in [Mode::Legit, Mode::Insane] {
            let mut motion = Motion::default();
            let mut changes = 0;
            let mut last = 0.;
            for tick in 0..40 {
                s.tick = tick;
                let mut c = Controls::default();
                motion.steer(&s, &t, &w, &mut c, m, false);
                assert_ne!(c.strafe, 0.);
                if c.strafe != last {
                    changes += 1;
                }
                last = c.strafe;
            }
            modes.push(changes);
        }
        assert!(modes[0] >= 2 && modes[1] > modes[0]);
    }
}
