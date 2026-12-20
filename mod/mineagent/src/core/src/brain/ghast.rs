//! Short, defensive interruptions for observed Nether fireballs. No pursuit.
use super::*;
use crate::combat::line_of_sight;
use crate::geom::{look_angles, view_vector};
use crate::snapshot::{Crosshair, EntityInfo};

pub(super) fn dry_wait(c: &Controls) -> bool {
    !c.moving()
        && !c.use_hold
        && !c.use_click
        && !c.attack_hold
        && !c.attack_click
        && c.select.is_none()
        && c.inventory.is_empty()
        && c.actions.is_empty()
        && c.interact_entity.is_none()
        && c.yaw.is_none()
        && c.pitch.is_none()
}

impl Brain {
    pub(super) fn ghast_defense(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if self.campaign.is_none()
            || !s.integrated
            || !s.in_world
            || s.creative
            || s.dead
            || !matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.sleeping_head.is_some()
            || !s.pos.is_finite()
            || !s.vel.is_finite()
            || !s.eye().is_finite()
            || s.screen_open
            || s.menu.is_some()
            || s.inventory_pending
            || self.pending_select.is_some()
            || self.pending_look.is_some()
            || !self.pending_inventory.is_empty()
            || self.workshop.busy()
            || self.extra.paused
            || self.extra.busy()
            || !self.combat.self_defense
            || self.combat.paused
            || self.combat.guard.is_some()
            || self.combat.order.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
        {
            return None;
        }

        let previous = self.ghast_track.take();
        let mut nearest = f64::INFINITY;
        let (e, vel, time) = s
            .entities
            .iter()
            .filter_map(|e| {
                if !e.alive
                    || e.short_kind() != "fireball"
                    || !e.pos.is_finite()
                    || !e.vel.is_finite()
                    || e.pos.distance_sqr(s.pos) > 32. * 32.
                {
                    return None;
                }
                // Some snapshots carry a projectile position but no velocity.
                // Never infer a shot from a stationary object or a reused id.
                let vel = if e.vel.length_sqr() < 0.0001 {
                    let distance = e.pos.distance_sqr(s.pos);
                    if distance < nearest {
                        nearest = distance;
                        self.ghast_track = Some((s.tick, e.id, e.pos));
                    }
                    let (tick, id, pos) = previous?;
                    if id != e.id || s.tick.checked_sub(tick) != Some(1) {
                        return None;
                    }
                    e.pos.sub(pos)
                } else {
                    e.vel
                };
                let speed = vel.length();
                if !(0.06..=3.).contains(&speed) {
                    return None;
                }
                let delta = s.pos.add(Vec3::new(0., 0.95, 0.)).sub(e.aabb().center());
                let along = delta.dot(vel.normalize());
                // Include close splash, but leave departing and crossing shots alone.
                let time = along / speed.max(1.);
                (time > 0.
                    && time <= 21.
                    && delta.length_sqr() - along * along < 2.75 * 2.75
                    && line_of_sight(w, s.eye(), e.aabb().center()))
                .then_some((e, vel, time))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))?;

        let (yaw, pitch) = look_angles(s.eye(), e.aabb().center());
        let mut c = Controls {
            active: true,
            yaw: Some(yaw),
            pitch: Some(pitch),
            ..Controls::idle()
        };
        if self.combat.shield_enabled
            && !s.offhand_cooldown
            && s.offhand().is_some_and(|it| {
                it.short() == "shield"
                    && it.count == 1
                    && it.durability_left().is_none_or(|n| n > 0)
            })
            && (time >= 5. || s.blocking || s.using_item && free_hand(s, s.selected as usize))
        {
            // Shield blocking uses horizontal facing. Look above work surfaces.
            // Release an interfering bite or axe and confirm the slot next tick.
            c.pitch = Some(-75.);
            if !s.blocking && !free_hand(s, s.selected as usize) {
                if let Some(slot) = (0..9).find(|&i| free_hand(s, i)) {
                    c.select = Some(slot as u8);
                    return Some(c);
                }
            } else {
                c.use_hold = s.blocking
                    || match &s.crosshair {
                        None => true,
                        Some(Crosshair::Block { pos, .. }) => {
                            s.pitch <= -70.
                                && w.block(*pos).is_some_and(|b| {
                                    matches!(
                                        b.id.as_str(),
                                        "netherrack"
                                            | "basalt"
                                            | "blackstone"
                                            | "nether_bricks"
                                            | "cobblestone"
                                    )
                                })
                        }
                        Some(Crosshair::Entity { .. }) => false,
                    };
                return Some(c);
            }
            c.pitch = Some(pitch);
        }

        // Click only on the native pick. Do not redirect a shot by changing
        // aim on its click tick, or strike a bystander on an earlier ray.
        if can_reflect(s, w, e, vel) {
            c.yaw = Some(s.yaw);
            c.pitch = Some(s.pitch);
            c.attack_click = true;
            return Some(c);
        }
        // Track the shot into reach if sidestepping would take us off a ledge.
        if time > 2. && s.vel.horizontal_length() < 0.34 && vel.horizontal_length() > 0.05 {
            let left = view_vector(yaw - 90., 0.);
            let miss = s.pos.sub(
                e.pos
                    .add(vel.scale(s.pos.sub(e.pos).dot(vel) / vel.length_sqr())),
            );
            let preferred = if miss.dot(left) < 0. { -1. } else { 1. };
            for side in [preferred, -preferred] {
                let dir = left.scale(side);
                if miss.dot(dir) >= -0.1 && dry_lane(s, w, dir) {
                    c.strafe = side as f32;
                    break;
                }
            }
        }
        Some(c)
    }
}

fn free_hand(s: &Snapshot, slot: usize) -> bool {
    s.item(slot).is_none_or(|it| {
        it.short().ends_with("_sword") || it.short().ends_with("_pickaxe") || it.short() == "stick"
    })
}

fn can_reflect(s: &Snapshot, w: &dyn BlockView, shot: &EntityInfo, vel: Vec3) -> bool {
    if s.blocking
        || s.using_item
        || !matches!(&s.crosshair,Some(Crosshair::Entity{id}) if *id==shot.id)
        || !s.entity_reach.is_finite()
        || s.entity_reach <= 0.
        || !s.yaw.is_finite()
        || !s.pitch.is_finite()
    {
        return false;
    }
    let dir = view_vector(s.yaw, s.pitch);
    if dir.dot(vel.normalize()) > -0.92
        || !shot
            .aabb()
            .ray_hit(s.eye(), dir)
            .is_some_and(|d| d <= s.entity_reach.min(3.))
        || !line_of_sight(w, shot.pos, shot.pos.add(dir.scale(7.)))
    {
        return false;
    }
    s.entities.iter().all(|e| {
        if !e.alive
            || std::ptr::eq(e, shot)
            || matches!(e.short_kind(), "item" | "experience_orb")
            || e.short_kind() == "ghast" && !e.tamed && !e.custom_named
        {
            return true;
        }
        // Reject neutral mobs, pets and other entities near the entire
        // visible return ray, including a margin for an early explosion.
        let along = e.pos.sub(shot.pos).dot(dir).max(0.);
        e.pos.is_finite() && e.aabb().distance_sqr(shot.pos.add(dir.scale(along))) > 36.
    })
}

fn dry_lane(s: &Snapshot, w: &dyn BlockView, dir: Vec3) -> bool {
    // Ground momentum is largest in the first few ticks of a turn.
    // Apply it before the rest of the dodge instead of interpolating
    // between endpoints and cutting a corner above a missing block.
    for i in 0..=14 {
        let center = s
            .pos
            .add(dir.scale(2.5 * i as f64 / 14.))
            .add(s.vel.horizontal().scale(i.min(3) as f64));
        for dx in [-0.32, 0.32] {
            for dz in [-0.32, 0.32] {
                let p = center.add(Vec3::new(dx, 0., dz)).block();
                if !w.block(p.down()).is_some_and(|b| {
                    b.full() && b.standable() && !b.dangerous && !b.unsafe_floor && !b.falls
                }) || ![p, p.up()]
                    .into_iter()
                    .all(|q| w.block(q).is_some_and(|b| b.is_air()))
                {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reflex::Hazard;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Item, OFFHAND};

    fn setup() -> (Brain, Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "stone_axe", 1);
        sim.give(OFFHAND, "shield", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.entity_reach = 3.;
        s.entities.push(EntityInfo {
            id: 213,
            kind: "minecraft:fireball".into(),
            alive: true,
            pos: s.eye().add(Vec3::new(0., -0.5, 14.)),
            vel: Vec3::new(0., 0., -1.25),
            width: 1.,
            height: 1.,
            ..Default::default()
        });
        let mut b = Brain::new("test", "epoch".into());
        let reply = b.campaign_start(&Json::obj().with("goal", "credits"), &s, &sim.world);
        assert_eq!(reply.b("active"), Some(true), "{reply}");
        (b, s, sim.world)
    }

    #[test]
    fn guard_tracks_a_descending_volley_through_dry_burn_and_shield_warmup() {
        // Relative observations five ticks apart from the Nether death.
        for burning in [false, true] {
            let (mut b, mut s, w) = setup();
            s.on_fire = burning;
            s.selected = 1;
            let observations = [
                Vec3::new(25.4, 9.78, 1.22),
                Vec3::new(18.57, 7.39, 0.9),
                Vec3::new(11.26, 4.84, 0.54),
                Vec3::new(3.58, 2.15, 0.18),
            ];
            for (n, pair) in observations.windows(2).enumerate() {
                let vel = pair[1].sub(pair[0]).scale(0.2);
                for t in 0..5 {
                    let elapsed = 5 * n + t;
                    s.entities[0].pos = s.pos.add(pair[0]).add(vel.scale(t as f64));
                    s.entities[0].vel = vel;
                    let c = b.arbitrate(&s, &w);
                    assert!(c.active && !c.moving() && !c.attack_click);
                    assert!(c.yaw.is_some_and(|a| (-95.0..-80.0).contains(&a)));
                    if elapsed == 0 {
                        assert_eq!(c.select, Some(0));
                        assert!(!c.use_hold);
                        s.selected = 0;
                    } else {
                        assert!(c.use_hold, "burning={burning}, tick={elapsed}");
                        s.using_item = true;
                        s.blocking = elapsed >= 6;
                    }
                    s.pitch = c.pitch.unwrap();
                    s.tick += 1;
                    s.millis += 50;
                }
            }
        }
    }

    #[test]
    fn only_confirmed_reachable_shots_with_a_clear_return_can_be_reflected() {
        let (mut b, mut s, mut w) = setup();
        s.inventory[OFFHAND] = None;
        s.entities[0].pos = s.eye().add(Vec3::new(0., -0.5, 2.5));
        let fire = |b: &mut Brain, s: &Snapshot, w: &GridWorld| {
            b.ghast_defense(s, w).unwrap().attack_click
        };
        assert!(!fire(&mut b, &s, &w));
        s.crosshair = Some(Crosshair::Entity { id: 999 });
        assert!(!fire(&mut b, &s, &w));
        s.crosshair = Some(Crosshair::Entity { id: 213 });
        assert!(fire(&mut b, &s, &w));
        s.entities.push(EntityInfo {
            id: 222,
            alive: true,
            kind: "piglin".into(),
            hostile: true,
            pos: s.pos.add(Vec3::new(2., 0., 9.)),
            ..Default::default()
        });
        assert!(!fire(&mut b, &s, &w));
        s.entities.pop();
        s.entities[0].pos.z += 2.;
        assert!(!fire(&mut b, &s, &w));
        s.entities[0].pos.z -= 2.;
        w.set(s.feet().offset(0, 1, 5), "netherrack");
        assert!(!fire(&mut b, &s, &w));
    }

    #[test]
    fn dodge_checks_both_sides_and_never_jumps_across_a_gap() {
        let (mut b, mut s, mut w) = setup();
        s.offhand_cooldown = true;
        let f = s.feet();
        w.set(f.offset(1, -1, 0), "air");
        let dodge = b.ghast_defense(&s, &w).unwrap();
        assert_eq!(dodge.strafe, -1.);
        w.set(f.offset(-1, 0, 0), "lava");
        let stopped = b.ghast_defense(&s, &w).unwrap();
        assert!(!stopped.moving() && !stopped.attack_click && !stopped.use_hold);
    }

    #[test]
    fn no_takeover_on_missing_evidence_multiplayer_or_inactive_campaign() {
        let (mut b, mut s, mut w) = setup();
        s.entities[0].vel = Vec3::ZERO;
        assert!(b.ghast_defense(&s, &w).is_none());
        s.tick += 1;
        assert!(b.ghast_defense(&s, &w).is_none());
        s.tick += 1;
        s.entities[0].pos.z -= 1.;
        assert!(b.ghast_defense(&s, &w).unwrap().use_hold);
        s.entities[0].vel = Vec3::new(0., 0., 1.);
        assert!(b.ghast_defense(&s, &w).is_none());
        s.entities[0].vel = Vec3::new(-1., 0., 0.);
        assert!(b.ghast_defense(&s, &w).is_none());
        s.entities[0].vel = Vec3::new(0., 0., -1.);
        let wall = s.feet().offset(0, 1, 3);
        w.set(wall, "stone");
        assert!(b.ghast_defense(&s, &w).is_none());
        w.set(wall, "air");
        s.integrated = false;
        assert!(b.ghast_defense(&s, &w).is_none());
        s.integrated = true;
        s.entities.push(EntityInfo {
            kind: "player".into(),
            ..Default::default()
        });
        assert!(b.ghast_defense(&s, &w).is_none());
        s.entities.pop();
        assert!(b.ghast_defense(&s, &w).is_some());
        b.campaign = None;
        assert!(b.ghast_defense(&s, &w).is_none());
    }

    #[test]
    fn lava_recovery_and_fall_rescue_keep_priority() {
        for falling in [false, true] {
            let (mut b, mut s, w) = setup();
            if falling {
                s.pos.y += 5.;
                s.on_ground = false;
                s.fall_distance = 5.;
                s.vel.y = -1.;
                s.inventory[2] = Some(Item::new("slime_block", 1));
            } else {
                s.in_lava = true;
            }
            s.on_fire = true;
            let _ = b.arbitrate(&s, &w);
            assert_eq!(
                b.reflexes.active,
                Some(if falling {
                    Hazard::Falling
                } else {
                    Hazard::Lava
                })
            );
            assert!(b.ghast_defense(&s, &w).is_none());
        }
    }
}
