//! A fast turn can bring a descending jaw across the podium before a
//! straight-line placement prediction catches up. Only pre-arm the bed.
//! The live use still requires its own receipt, aim, range and cooldown.
use super::*;

impl Cycle {
    pub(super) fn opening_arc(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        if self.placed != 0
            || self.uses != 0
            || self.repeat.spent != 0
            || self.perched
            || self.window_ended
            || !site.corner()
            || s.dragon_phase != Some(3)
            || s.health < 16.
            || s.hurt_time != 0
            || s.damage_taken > 0.
            || !self.within_window(s, s.tick.saturating_add(7))
            || hazard(s, s.pos, 7.).is_some()
        {
            return false;
        }
        let Some((h, n)) = parts(s) else { return false };
        let Some(body) = n.id.checked_add(1).and_then(|id| s.entity(id)) else {
            return false;
        };
        let center = site.head.center();
        if !body.alive
            || body.short_kind() != "ender_dragon"
            || !body.pos.is_finite()
            || !body.vel.is_finite()
            || h.health != n.health
            || body.health != h.health
            || !(0.9..=1.1).contains(&h.height)
            || !(2.99..=3.01).contains(&n.width)
            || !(2.99..=3.01).contains(&n.height)
            || h.vel.y >= 0.
            || n.vel.y >= 0.
            || !(1.5..=4.2).contains(&(n.pos.y - center.y))
            || n.pos.distance(center) > 12.
        {
            return false;
        }

        // Head, neck and body are respectively 6.5, 5.5 and 0.5 blocks
        // from the same pivot. Verify the independently reported body
        // and motion before projecting the pivot and rotating the neck.
        let axis = h.pos.sub(n.pos).horizontal();
        let change = h.vel.sub(n.vel).horizontal();
        let radius = axis.length_sqr();
        if !(0.95..=1.02).contains(&radius)
            || axis.dot(change).abs() > 0.08
            || n.pos.sub(body.pos).horizontal().distance(axis.scale(5.)) > 0.15
            || n.vel.sub(body.vel).horizontal().distance(change.scale(5.)) > 0.08
        {
            return false;
        }
        let turn = (axis.x * change.z - axis.z * change.x) / radius;
        if !(0.08..=0.35).contains(&turn.abs()) {
            return false;
        }
        let pivot = n.pos.sub(axis.scale(5.5));
        let drift = n.vel.sub(change.scale(5.5));
        if drift.horizontal_length() > 0.8 {
            return false;
        }
        let at = |t: f64| {
            let (sin, cos) = (turn * t).sin_cos();
            let rotated = Vec3::new(axis.x * cos - axis.z * sin, 0., axis.x * sin + axis.z * cos);
            pivot.add(drift.scale(t)).add(rotated.scale(5.5))
        };
        let d5 = at(5.).distance(center);
        let a = at(6.);
        let b = at(7.);
        // Retain the normal five-tick placement radius and require two
        // consecutive in-range, unobstructed points after settling.
        d5 <= 6.
            && d5 <= n.pos.distance(center)
            && a.distance(center) <= 4.2
            && b.distance(center) <= 4.2
            && clear_blast_line(w, site, a, b)
    }
}
