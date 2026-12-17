//! Fight a tall pursuer from nearby low terrain. No terrain edits or new targets.
use super::*;

fn enderman(e: &EntityInfo) -> bool {
    !e.is_player && e.alive && e.short_kind() == "enderman"
}

// Check the bounded camera turn, including intermediate directions. A neutral
// Enderman beside a different opponent can otherwise be provoked mid-turn.
fn risks_gaze(s: &Snapshot, w: &dyn BlockView, c: &Controls, target: i32) -> bool {
    let dir = view_vector(c.yaw.unwrap_or(s.yaw), c.pitch.unwrap_or(s.pitch));
    s.entities.iter().any(|e| {
        if !enderman(e) || e.id == target || e.targeting_me || s.attacker == Some(e.id) {
            return false;
        }
        let head = e.pos.add(Vec3::new(0., 2.55, 0.));
        let delta = head.sub(s.eye());
        let along = dir.dot(delta);
        along > 0.
            && along < 48.
            && delta.length_sqr() - along * along < 0.06 * along + 0.02
            && line_of_sight(w, s.eye(), head)
    })
}

pub(super) fn aim(
    tactics: &Tactics,
    s: &Snapshot,
    w: &dyn BlockView,
    target: &EntityInfo,
    c: &mut Controls,
    point: Vec3,
    reach: f64,
) -> bool {
    // The player profile limits PvP turns. Mobs can be tracked immediately
    // but still require the same visibility, gaze and reach checks.
    let track = |c: &mut Controls, p| {
        if target.is_player || target.short_kind() == "player" {
            return tactics.aim(s, c, p);
        }
        let (yaw, pitch) = look_angles(s.eye(), p);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        true
    };
    let aligned = track(c, point);
    if !risks_gaze(s, w, c, target.id) {
        return aligned;
    }
    // Try a real, visible lower point on the same target. Never spend a
    // swing on an unrelated entity or a direction chosen just for avoidance.
    let bbox = target.aabb();
    let low = bbox.clamp(target.pos.add(Vec3::new(0., 0.55, 0.)));
    let aligned = track(c, low);
    if !risks_gaze(s, w, c, target.id) {
        // Outside melee range there is no attack to veto. Keep advancing
        // while looking low instead of blocking the pursuit controller.
        if s.eye().distance(bbox.clamp(s.eye())) > reach {
            return aligned;
        }
        return aligned
            && bbox
                .ray_hit(s.eye(), low.sub(s.eye()).normalize())
                .is_some_and(|d| d <= reach)
            && line_of_sight(w, s.eye(), low)
            && clear_entity_ray(s, target.id, low);
    }
    let tilt = if tactics.mode == Mode::Legit {
        24.
    } else {
        90.
    };
    c.pitch = Some((s.pitch + tilt).clamp(-90., 90.));
    false
}

fn open(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| b.standable() && b.full())
        && [p, p.up()]
            .iter()
            .all(|q| w.block(*q).is_some_and(|b| b.is_air()))
}

fn roof(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.offset(0, 2, 0))
        .is_some_and(|b| b.full() && !b.dangerous && !b.falls)
}

fn corridor(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let goal = p.center().sub(Vec3::new(0., 0.5, 0.));
    let d = goal.sub(s.pos);
    let n = (d.length() * 4.).ceil().max(1.) as usize;
    (0..=n).all(|i| {
        let at = s.pos.add(d.scale(i as f64 / n as f64));
        [-0.31, 0.31].into_iter().all(|x| {
            [-0.31, 0.31]
                .into_iter()
                .all(|z| open(w, at.add(Vec3::new(x, 0., z)).block()))
        })
    })
}

fn shelter(s: &Snapshot, w: &dyn BlockView, target: &EntityInfo, p: BlockPos) -> bool {
    if !roof(w, p) || !open(w, p) {
        return false;
    }
    // A lone overhang still leaves us within melee reach on every side.
    // Require a second roof cell toward the attacker and a clear attack lane.
    let delta = target.pos.sub(p.center()).horizontal();
    let front = p.offset(
        if delta.x.abs() >= delta.z.abs() {
            delta.x.signum() as i32
        } else {
            0
        },
        0,
        if delta.z.abs() > delta.x.abs() {
            delta.z.signum() as i32
        } else {
            0
        },
    );
    if delta.length() < 1.15
        || delta.length() > 8.
        || !roof(w, front)
        || !open(w, front)
        || s.entities
            .iter()
            .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 1.)
    {
        return false;
    }
    let eye = p.center().add(Vec3::new(0., 1.12, 0.));
    line_of_sight(w, eye, target.pos.add(Vec3::new(0., 1., 0.))) && corridor(s, w, p)
}

#[derive(Default)]
pub(super) struct Cover {
    anchor: Option<BlockPos>,
    scan_after: u64,
    deadline: Option<u64>,
}

impl Cover {
    pub(super) fn update(&mut self, s: &Snapshot, w: &dyn BlockView, target: &EntityInfo) -> bool {
        if !enderman(target)
            || s.in_water
            || s.gliding
            || s.in_lava
            || s.vehicle.is_some()
            || (target.pos.y - s.pos.y).abs() > 1.
            || target.pos.distance(s.pos) > 8.
            || !(s.attacker == Some(target.id)
                || target.targeting_me
                || target.health.is_some_and(|hp| hp < 40.))
        {
            self.anchor = None;
            return false;
        }
        if !s.on_ground {
            return false;
        }
        if target.pos.distance(s.pos) < 3.2 {
            self.deadline = Some(s.tick + 40);
        } else if self.deadline.is_some_and(|t| s.tick >= t) {
            self.anchor = None;
            return false;
        }
        if self
            .anchor
            .is_some_and(|p| p.dist_sqr(s.feet()) <= 16 && shelter(s, w, target, p))
        {
            return true;
        }
        self.anchor = None;
        if s.tick < self.scan_after {
            return false;
        }
        self.scan_after = s.tick + 8;
        let origin = s.feet();
        // Search outward, with a hard cap of 49 roof probes every eight ticks.
        for radius in 0i32..=3 {
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    if dx.abs().max(dz.abs()) != radius || dx * dx + dz * dz > 10 {
                        continue;
                    }
                    let p = origin.offset(dx, 0, dz);
                    if shelter(s, w, target, p) {
                        self.anchor = Some(p);
                        self.deadline.get_or_insert(s.tick + 40);
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn steer(&self, s: &Snapshot, c: &mut Controls) {
        let Some(p) = self.anchor else { return };
        let delta = p.center().sub(s.pos).horizontal();
        let dir = if delta.length() < 0.2 {
            Vec3::ZERO
        } else {
            delta.normalize()
        };
        let yaw = c.yaw.unwrap_or(s.yaw);
        c.forward = dir.dot(view_vector(yaw, 0.)) as f32;
        c.strafe = dir.dot(view_vector(yaw - 90., 0.)) as f32;
        c.sprint = false;
        c.jump = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn cave() -> (Snapshot, GridWorld, EntityInfo) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for z in -2..=-1 {
            sim.world.set(BlockPos::new(0, 66, z), "stone");
        }
        let mut s = sim.snapshot();
        s.on_ground = true;
        let target = EntityInfo {
            id: 7,
            uuid: "e7".into(),
            alive: true,
            hostile: true,
            kind: "minecraft:enderman".into(),
            pos: Vec3::new(0.5, 64., 2.6),
            height: 2.9,
            width: 0.6,
            health: Some(34.),
            ..Default::default()
        };
        s.entities = vec![target.clone()];
        (s, sim.world, target)
    }

    #[test]
    fn backs_into_cover_holds_position_and_keeps_attacking() {
        let (mut s, w, mut e) = cave();
        let mut cover = Cover::default();
        let mut c = Controls {
            attack_click: true,
            jump: true,
            ..Controls::default()
        };
        assert!(cover.update(&s, &w, &e));
        cover.steer(&s, &mut c);
        assert_eq!(c.forward, -1.);
        assert!(c.attack_click && !c.jump);
        s.tick += 1;
        s.pos.z = -1.5;
        e.pos.z = 0.8;
        assert!(cover.update(&s, &w, &e));
        cover.steer(&s, &mut c);
        assert!(!c.moving());
        assert!(c.attack_click);
        s.tick += 42;
        e.pos.z = 4.;
        assert!(
            !cover.update(&s, &w, &e),
            "resume pursuit after bounded wait"
        );
    }

    #[test]
    fn avoids_a_lone_cap_danger_gaps_and_blocked_exit() {
        for (y, z, kind) in [
            (66, -1, "air"),
            (63, -1, "lava"),
            (63, -1, "air"),
            (64, -1, "fire"),
            (65, -1, "stone"),
        ] {
            let (s, mut w, e) = cave();
            w.set(BlockPos::new(0, y, z), kind);
            assert!(!Cover::default().update(&s, &w, &e), "{kind}");
        }
        let (s, mut w, e) = cave();
        w.limit = 1;
        assert!(!Cover::default().update(&s, &w, &e));
    }

    #[test]
    fn no_retreat_from_untouched_neutral_or_ordinary_mob() {
        let (s, w, mut e) = cave();
        e.health = Some(40.);
        assert!(!Cover::default().update(&s, &w, &e));
        e.targeting_me = true;
        assert!(Cover::default().update(&s, &w, &e));
        e.kind = "minecraft:zombie".into();
        assert!(!Cover::default().update(&s, &w, &e));
    }

    #[test]
    fn redirects_away_from_neutral_eyes_but_preserves_target_and_pursuit() {
        let (mut s, w, mut t) = cave();
        let mut bystander = t.clone();
        bystander.id = 8;
        bystander.pos.z = 18.;
        bystander.health = Some(40.);
        s.entities.push(bystander);
        for mode in [Mode::Insane, Mode::Legit] {
            let mut tactics = Tactics::default();
            tactics.mode = mode;
            for distance in [2.9, 7.] {
                t.pos.z = s.pos.z + distance;
                let mut c = Controls::default();
                let point = t.pos.add(Vec3::new(0., 1.62, 0.));
                assert!(risks_gaze(&s, &w, &c, t.id));
                assert!(aim(&tactics, &s, &w, &t, &mut c, point, 3.));
                assert!(!risks_gaze(&s, &w, &c, t.id));
                assert!(c.pitch.unwrap() > 0.);
            }
        }
        s.entities[1].targeting_me = true;
        assert!(!risks_gaze(&s, &w, &Controls::default(), t.id));
    }
}
