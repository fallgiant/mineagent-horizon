//! Short, reversible Enderman diversions from fresh-world trading.
use super::*;
use crate::{
    inventory,
    snapshot::{EntityInfo, Item},
};

pub(crate) fn opportunity<'a>(s: &'a Snapshot, w: &dyn BlockView) -> Option<&'a EntityInfo> {
    if !s.integrated
        || !s.in_world
        || s.dead
        || s.creative
        || !s.on_ground
        || s.screen_open
        || !matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
        || s.food < 16
        || s.health < 18.
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.vehicle_id.is_some()
        || s.vehicle.is_some()
        || s.using_item
        || s.on_fire
        || s.in_lava
        || s.in_water
        || !s.pos.is_finite()
        || !s
            .players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
        || !s
            .offhand()
            .is_some_and(|i| i.short() == "shield" && i.durability_left().is_none_or(|v| v > 8))
        || !(0..9).filter_map(|j| s.item(j)).any(|i| {
            inventory::is_weapon(&i.id)
                && inventory::attack_damage(&i.id) >= 6.
                && i.durability_left().is_none_or(|v| v >= 10)
        })
        || (36..40)
            .filter_map(|j| s.item(j))
            .filter(|it| it.durability_left().is_none_or(|v| v > 4))
            .map(|i| inventory::armor_points(&i.id))
            .sum::<u32>()
            < 12
        || !crate::workshop::can_accept(s, &Item::new("ender_pearl", 1))
    {
        return None;
    }
    let target = s
        .entities
        .iter()
        .filter(|e| {
            e.alive
                && e.short_kind() == "enderman"
                && !e.is_player
                && !e.tamed
                && !e.custom_named
                && e.health.is_none_or(|h| h > 0.)
                && !e.uuid.trim().is_empty()
                && e.pos.is_finite()
                && e.pos.distance_sqr(s.pos) <= 18. * 18.
                && e.pos.block().y == s.feet().y
        })
        .min_by_key(|e| e.pos.block().dist_sqr(s.feet()))?;
    let d = target.pos.sub(s.pos);
    if s.entities.iter().any(|e| {
        if !e.alive || e.id == target.id {
            return false;
        }
        if crate::progression::neutral_piglin(s, e) {
            // A friendly merchant beside or behind us is safe. Never swing
            // through one or pass it on a narrow line to the target.
            let t = (e.pos.sub(s.pos).dot(d) / d.dot(d).max(0.01)).clamp(0., 1.);
            return e.pos.distance_sqr(s.pos.add(d.scale(t))) < 2.25;
        }
        let radius = match e.short_kind() {
            "ghast" | "blaze" => 24.,
            "hoglin" | "zoglin" | "piglin_brute" => 16.,
            "enderman" | "piglin" | "zombified_piglin" => 12.,
            _ if e.hostile || e.targeting_me || e.fuse_lit => 12.,
            _ => return false,
        };
        e.pos.distance(s.pos) <= radius || e.pos.distance(target.pos) <= radius
    }) || !crate::combat::line_of_sight(w, s.eye(), target.eye())
    {
        return None;
    }
    // Reversible flat corridor, with room to strafe and no drop at either
    // shoulder. Keep the probe bounded even if a crowd is visible.
    let n = (d.length() * 2.).ceil().max(1.) as i32;
    let mut previous = None;
    for i in 0..=n {
        let p = s.pos.add(d.scale(i as f64 / n as f64)).block();
        if previous == Some(p) {
            continue;
        }
        previous = Some(p);
        for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
            let q = p.offset(x, 0, z);
            if !w.block(q.down()).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && !b.falls
                    && !b.dangerous
                    && !b.unsafe_floor
                    && b.fluid == Fluid::None
            }) || [q, q.up()].iter().any(|p| {
                w.block(*p).is_none_or(|b| {
                    b.dangerous
                        || !b.passable()
                        || b.fluid != Fluid::None
                        || matches!(b.id.as_str(), "nether_portal" | "end_portal")
                })
            }) {
                return None;
            }
        }
    }
    Some(target)
}

impl Endgame {
    pub(crate) fn pearl_opportunity(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        // Finish collecting this hunt's drops before resuming purchases.
        if let Some(h) = self
            .hunt
            .as_mut()
            .filter(|h| h.kind == "enderman" && h.dimension == s.dimension)
        {
            if let Some(step) = h.pickup(s, w) {
                return Some(step);
            }
            if s.entity_by_uuid(&h.uuid)
                .is_some_and(|e| e.alive && e.health != Some(0.))
            {
                self.cooldown = Some((h.uuid.clone(), s.tick.saturating_add(600)));
            }
            self.hunt = None;
        }
        let e = opportunity(s, w)?;
        if self
            .cooldown
            .as_ref()
            .is_some_and(|(uuid, until)| uuid == &e.uuid && s.tick < *until)
        {
            return None;
        }
        if e.pos.distance(s.pos) > 12. {
            let p = e
                .pos
                .add(s.pos.sub(e.pos).horizontal().normalize().scale(6.))
                .block();
            if self.visited.iter().any(|q| p.dist_sqr(*q) < 9) {
                return None;
            }
            let step = nether_leg(s, w, p, false)?;
            self.visit(p);
            return Some(step);
        }
        if !safe_chase(s, w, e) {
            return None;
        }
        let step = fight(s, "enderman", Some(&e.uuid), None)?;
        self.record_hunt(s, "enderman", &step)?;
        Some(step)
    }
}
