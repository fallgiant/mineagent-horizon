//! A single charged hit on a pursuing walker. Keep the escape heading,
//! including diagonals. Never steer toward a target to secure the hit.
use super::*;

impl Combat {
    pub(super) fn counter_runner(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        c: &mut Controls,
    ) -> bool {
        if !s.integrated
            || !s.in_world
            || !self.self_defense
            || self.paused
            || self.guard.is_some()
            || self.order.is_some()
            || !c.active
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || s.blocking
            || s.in_lava
            || s.in_water
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.inventory_pending
            || s.on_fire
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || c.jump
            || c.sneak
            || c.use_hold
            || c.use_click
            || c.attack_hold
            || c.attack_click
            || c.select.is_some()
            || !c.inventory.is_empty()
            || !c.actions.is_empty()
            || c.interact_entity.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.short_kind() == "player"
                    || e.fuse_lit
                    || (e.alive && e.hostile && !walker(e) && e.pos.distance_sqr(s.pos) < 256.)
            })
            || incoming_arrow(s, w).is_some()
        {
            return false;
        }
        let eye = s.eye();
        let Some(t) = s
            .entities
            .iter()
            .filter(|e| {
                walker(e)
                    && s.automatic_threat(e)
                    && e.health.is_none_or(|hp| hp > 0.)
                    && e.pos.is_finite()
                    && e.pos.distance_sqr(s.pos) < 25.
                    && line_of_sight(w, eye, e.eye())
            })
            .min_by(|a, b| {
                a.pos
                    .distance_sqr(s.pos)
                    .total_cmp(&b.pos.distance_sqr(s.pos))
            })
        else {
            return false;
        };
        let yaw = c.yaw.unwrap_or(s.yaw);
        let travel = view_vector(yaw, 0.)
            .scale(c.forward as f64)
            .add(view_vector(yaw - 90., 0.).scale(c.strafe as f64));
        if travel.length_sqr() < 0.5 || travel.dot(t.pos.sub(s.pos)) >= 0. {
            return false;
        }
        let Some(slot) = best_weapon_for(s, |id| id.ends_with("_sword") || id.ends_with("_axe"))
            .filter(|i| *i < 9)
        else {
            return false;
        };
        if slot != s.selected as usize {
            c.select = Some(slot as u8);
            return true;
        }
        let held = s.item(slot).unwrap().short();
        if !self.cadence.ready(
            s.millis,
            held,
            inventory::attack_speed(held),
            s.attack_strength >= 0.95,
            20.,
        ) {
            return false;
        }
        let bbox = t.aabb();
        let reach = if s.entity_reach > 0. {
            s.entity_reach.min(3.)
        } else {
            3.
        };
        let Some(aim) = hitbox_contact(&bbox, eye, reach, |p| {
            line_of_sight(w, eye, p) && clear_entity_ray(s, t.id, p)
        }) else {
            return false;
        };
        // Eight digital input headings. Only turn if the remapped ray
        // actually crosses this walker, with no intervening entity/block.
        let (goal, pitch) = look_angles(eye, aim);
        let snap = crate::geom::wrap_degrees(
            yaw + 45. * (crate::geom::wrap_degrees(goal - yaw) / 45.).round(),
        );
        let ray = view_vector(snap, pitch);
        let Some(d) = bbox.ray_hit(eye, ray).filter(|d| *d > 0. && *d <= reach) else {
            return false;
        };
        let hit = eye.add(ray.scale(d));
        if !line_of_sight(w, eye, hit) || !clear_entity_ray(s, t.id, hit) {
            return false;
        }
        let dir = travel.normalize();
        c.forward = dir.dot(view_vector(snap, 0.)).round() as f32;
        c.strafe = dir.dot(view_vector(snap - 90., 0.)).round() as f32;
        c.yaw = Some(snap);
        c.pitch = Some(pitch);
        c.sprint = false;
        c.attack_click = true;
        self.cadence.sent(s.millis);
        self.weapons.attacked(held.ends_with("_axe"));
        self.attacks += 1;
        self.last_swing_tick = Some(s.tick);
        self.state = "attack";
        true
    }
}
