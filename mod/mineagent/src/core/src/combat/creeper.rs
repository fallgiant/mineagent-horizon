//! Defensive inputs only. Current Horizon snapshots can omit fuse state.
//! Use a visible close approach independently of the active combat target.
use super::*;

#[derive(Default)]
pub(super) struct Watch {
    seen: Option<(u64, String, EntityInfo)>,
    swap_at: Option<u64>,
    approach_at: u64,
}

impl Combat {
    pub(crate) fn creeper_guard(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if !self.self_defense
            || self.paused
            || self.guard.is_some()
            || self
                .order
                .as_ref()
                .is_some_and(|o| matches!(o.target, TargetSpec::Player(_)))
            || !s.in_world
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || !s.pos.is_finite()
            || s.in_lava
            || s.in_water
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
        {
            self.blast = Watch::default();
            return None;
        }
        let visible = s
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.hostile
                    && !e.is_player
                    && e.short_kind() == "creeper"
                    && e.health.is_none_or(|hp| hp > 0.)
                    && e.pos.is_finite()
                    && e.pos.distance_sqr(s.pos) <= 36.
                    && (e.fuse_lit || line_of_sight(w, s.eye(), e.eye()))
            })
            .min_by_key(|e| (!e.fuse_lit, (e.pos.distance_sqr(s.pos) * 100.) as u32));
        if let Some(e) = visible {
            if self.blast.seen.as_ref().is_none_or(|(tick, dim, old)| {
                dim != &s.dimension
                    || old.id != e.id
                    || old.uuid != e.uuid
                    || !matches!(s.tick.checked_sub(*tick), Some(0..=8))
                    || old.pos.distance_sqr(s.pos) > 4.75 * 4.75
            }) {
                self.blast.approach_at = s.tick;
            }
            self.blast.seen = Some((s.tick, s.dimension.clone(), e.clone()));
        }
        let (tick, dim, threat) = self.blast.seen.as_ref()?;
        let d = threat.pos.distance_sqr(s.pos);
        // A short gap in observations must not release an already raised
        // shield for a bite of food. Never pursue or move on stale evidence.
        if visible.is_none()
            && (dim != &s.dimension
                || !matches!(s.tick.checked_sub(*tick), Some(0..=8))
                || d > 25.
                || s.entity(threat.id).is_some())
        {
            self.blast.seen = None;
            return None;
        }
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let usable = |it: &crate::snapshot::Item| {
            it.short() == "shield" && it.count > 0 && it.durability_left().is_none_or(|n| n > 0)
        };
        let shield = self.shield_enabled && !s.offhand_cooldown;
        let ready = shield && s.offhand().is_some_and(usable);
        // A visible but unreachable mob across a ledge must not pin
        // travel permanently. Always protect point-blank or lit threats.
        let close = threat.fuse_lit
            || d <= 3.5 * 3.5
            || (d <= 4.75 * 4.75 && s.tick.saturating_sub(self.blast.approach_at) < 60);
        if !ready
            && shield
            && visible.is_some()
            && !s.offhand().is_some_and(|i| i.short() == "totem_of_undying")
            && let Some(index) = inventory::find(s, usable)
        {
            if self
                .blast
                .swap_at
                .is_none_or(|t| s.tick.saturating_sub(t) >= 8)
            {
                self.blast.swap_at = Some(s.tick);
                c.inventory.push(InvOp::Swap {
                    index,
                    hotbar: OFFHAND as u8,
                });
            }
            if !close {
                return (!c.inventory.is_empty()).then_some(c);
            }
        }
        if !close {
            return None;
        }
        let yaw = look_angles(s.pos, threat.pos).0;
        if ready {
            // Avoid main-hand use (food, buckets, blocks) taking priority
            // over the shield. Wait for the new selection to be observed.
            c.yaw = Some(yaw);
            c.pitch = Some(-35.);
            let free = |slot| {
                s.item(slot).is_none_or(|it| {
                    let id = it.short();
                    id.ends_with("_sword") || id.ends_with("_pickaxe") || id == "stick"
                })
            };
            if free(s.selected as usize) || s.blocking {
                c.use_hold = true;
            } else if let Some(i) = (0..9).find(|&i| free(i)) {
                c.select = Some(i as u8);
            } else if let Some(i) =
                (0..9).find(|&i| s.item(i).is_some_and(|it| it.short().ends_with("_axe")))
            {
                if i == s.selected as usize {
                    c.use_hold = true;
                } else {
                    c.select = Some(i as u8);
                }
            }
            if visible.is_some() && s.on_ground && (c.use_hold || c.select.is_some()) {
                tactics::archer_lane(s, threat, w, &mut c, -1.);
            }
            if c.use_hold || c.select.is_some() {
                return Some(c);
            }
        }
        // No shield, on cooldown or still being equipped. Run directly
        // away on checked terrain without changing orders or attacking.
        if visible.is_some()
            && s.on_ground
            && (!threat.fuse_lit || self.order.is_some() || !c.inventory.is_empty())
        {
            c.yaw = Some(yaw + 180.);
            if tactics::archer_lane(s, threat, w, &mut c, 1.) {
                return Some(c);
            }
        }
        (!c.inventory.is_empty()).then_some(c)
    }
}
