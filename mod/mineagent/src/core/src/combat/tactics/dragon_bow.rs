//! Full-charge intercept for a flying dragon. Use observed parts only.
//! The pinned client launches at eye Y - 0.1 with shooter motion, then
//! applies drag and gravity after each segment. Spread remains random.
use super::*;

pub(crate) fn aim(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView) -> Option<Vec3> {
    if matches!(s.dragon_phase, Some(5..=7 | 9))
        || !t.alive
        || !t.pos.is_finite()
        || !t.vel.is_finite()
        || t.vel.length() >= 2.0
        || !s.vel.is_finite()
        || !clear_entity_ray(s, t.id, t.aabb().center())
        || !open(w, s.eye(), t.aabb().center())
    {
        return None;
    }
    let neck = dragon_neck(s, t);
    let part = neck.unwrap_or(t);
    if !part.vel.is_finite() || part.vel.length() >= 2.0 {
        return None;
    }
    // The neck has the same full damage as the head and a 3x3 hitbox.
    // For longer leads use a point between their centers, within the
    // neck, so small changes in pitch and yaw do not dominate the aim.
    let predict = |ticks: f64| {
        let n = part.aabb().center().add(part.vel.scale(ticks));
        let h = t.aabb().center().add(t.vel.scale(ticks));
        let offset = h.sub(n);
        n.add(
            offset
                .normalize()
                .scale((0.5 * offset.length()).min(0.75) * ((ticks - 6.) / 4.).clamp(0., 1.)),
        )
    };
    let origin = s.eye().sub(Vec3::new(0., 0.1, 0.));
    let inherited = if s.on_ground {
        s.vel.horizontal()
    } else {
        s.vel
    };
    // Solve the low arc using the exact displacement of each whole
    // tick plus a fraction of its last segment. Avoid extrapolating
    // indefinitely during sharp turns or flights away from the player.
    let displacement = |time: f64| {
        let whole = time.floor();
        let drag = 0.99_f64.powf(whole);
        let sum = (1. - drag) / 0.01 + (time - whole) * drag;
        let gravity = Vec3::new(0., 5. * (time - sum), 0.);
        let delta = predict(time)
            .sub(origin)
            .sub(inherited.scale(sum))
            .add(gravity);
        (delta, delta.length() - 3. * sum)
    };
    let mut hi = (1..=24)
        .map(f64::from)
        .find(|&time| displacement(time).1 <= 0.)?;
    let mut lo = hi - 1.;
    for _ in 0..10 {
        let mid = (hi + lo) * 0.5;
        if displacement(mid).1 > 0. {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let to = predict(hi);
    if s.dragon_phase == Some(3) && to.horizontal_length() < 12. && to.y < s.pos.y + 9. {
        return None;
    }
    let dir = displacement(hi).0.normalize();
    let mut velocity = dir.scale(3.).add(inherited);
    let mut at = origin;
    for tick in 0..hi.ceil() as u32 {
        let step = velocity.scale((hi - f64::from(tick)).min(1.));
        let end = at.add(step);
        let axis = step.normalize();
        if !open(w, at, end)
            || s.entities.iter().any(|e| {
                e.id != t.id
                    && !neck.is_some_and(|n| n.id == e.id)
                    && collidable(e)
                    && e.aabb()
                        .ray_hit(at, axis)
                        .is_some_and(|distance| distance <= step.length())
            })
        {
            return None;
        }
        at = end;
        velocity = velocity.scale(0.99).sub(Vec3::new(0., 0.05, 0.));
    }
    Some(s.eye().add(dir.scale(hi * 3.)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn fixture() -> (GridWorld, Snapshot) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "bow", 1);
        sim.give(1, "arrow", 32);
        let mut s = sim.snapshot();
        s.dragon_phase = Some(0);
        s.entities.push(EntityInfo {
            id: 227,
            kind: "minecraft:ender_dragon".into(),
            alive: true,
            hostile: true,
            pos: Vec3::new(0.5, 79., 35.5),
            width: 1.,
            height: 1.,
            ..Default::default()
        });
        s.entities.push(EntityInfo {
            id: 228,
            kind: "minecraft:ender_dragon".into(),
            alive: true,
            pos: Vec3::new(0.5, 79., 34.5),
            width: 3.,
            height: 3.,
            ..Default::default()
        });
        (sim.world, s)
    }

    #[test]
    fn flight_intercepts_moving_neck_with_drag_gravity_and_inherited_motion() {
        let (w, mut s) = fixture();
        for grounded in [true, false] {
            for speed in [-0.9, -0.4, 0.4, 0.9] {
                s.on_ground = grounded;
                s.vel = Vec3::new(-0.21, 0.22, 0.08);
                for e in &mut s.entities {
                    e.vel = Vec3::new(speed, -0.06, 0.4);
                }
                let target = aim(&s, &s.entities[0], &w).unwrap();
                let (yaw, pitch) = look_angles(s.eye(), target);
                let mut v = view_vector(yaw, pitch).scale(3.).add(if grounded {
                    s.vel.horizontal()
                } else {
                    s.vel
                });
                let mut p = s.eye().sub(Vec3::new(0., 0.1, 0.));
                let n = &s.entities[1];
                let mut hit = false;
                for tick in 0..24 {
                    // Independent per-tick ray against the moving box.
                    let relative = v.sub(n.vel);
                    let start = p.sub(n.vel.scale(tick as f64));
                    hit |= n
                        .aabb()
                        .ray_hit(start, relative.normalize())
                        .is_some_and(|d| d <= relative.length());
                    p = p.add(v);
                    v = v.scale(0.99).sub(Vec3::new(0., 0.05, 0.));
                }
                assert!(hit, "{grounded} {speed}");
            }
        }
    }

    #[test]
    fn curved_lane_is_rechecked_for_blocks_and_bystanders() {
        let (mut w, mut s) = fixture();
        let h = &s.entities[0];
        let shot = aim(&s, h, &w).unwrap();
        let mut p = s.eye().sub(Vec3::new(0., 0.1, 0.));
        let mut v = shot.sub(s.eye()).normalize().scale(3.);
        for _ in 0..6 {
            p = p.add(v);
            v = v.scale(0.99).sub(Vec3::new(0., 0.05, 0.));
        }
        w.set(p.block(), "obsidian");
        assert!(open(&w, s.eye(), h.aabb().center()));
        assert!(aim(&s, h, &w).is_none());
        w.set(p.block(), "air");
        s.entities.push(EntityInfo {
            id: 42,
            is_player: true,
            alive: true,
            width: 0.6,
            height: 1.8,
            pos: p,
            ..Default::default()
        });
        assert!(aim(&s, &s.entities[0], &w).is_none());
    }

    #[test]
    fn short_orders_release_once_and_cancel_on_perch_or_expiry() {
        let (w, mut s) = fixture();
        let mut tactics = Tactics {
            order_deadline: Some(2000),
            mode: Mode::Insane,
            ..Default::default()
        };
        let mut held = 0;
        for tick in 0..40 {
            s.tick = tick;
            s.millis = tick * 50;
            let input = tactics
                .special(&s, &s.entities[0], &w, false, false, true)
                .unwrap_or_default();
            held += u32::from(input.use_hold);
        }
        assert_eq!(held, 21);
        assert_eq!(tactics.releases, 1);
        assert!(tactics.draw.is_none());
        for phase in [0, 5, 6, 7, 9] {
            let mut t = Tactics {
                draw: Some((Bow, 0)),
                order_deadline: Some(if phase == 0 { 2000 } else { 3000 }),
                ..Default::default()
            };
            s.dragon_phase = Some(phase);
            let cancel = t
                .special(&s, &s.entities[0], &w, false, false, true)
                .unwrap();
            assert_ne!(cancel.select, Some(s.selected));
            assert!(cancel.select.is_some() && !cancel.use_hold && !cancel.use_click);
            assert_eq!(t.releases, 0);
            assert_eq!(t.action, "cancel_draw");
        }
    }
}
