//! A checked, stationary volley. No inference of a release from elapsed
//! time or target damage: only count a newly consumed ordinary arrow.
use super::*;
use crate::endgame::{HUNT_BOW, blaze_can_watch, blaze_kit, blaze_route};

#[derive(Default)]
pub(super) struct HuntBow {
    order: Option<(u64, i32)>,
    guard: Option<u8>,
    draw: Option<Draw>,
    release: Option<(u64, u32)>,
    next: u64,
    spent: u8,
    swapped: bool,
    cover: u64,
}
#[derive(Clone, Copy)]
struct Draw {
    tick: u64,
    slot: u8,
    cancel: u8,
    held: u8,
    stock: u32,
}

fn stop_slot(s: &Snapshot, d: Draw) -> Option<u8> {
    (s.selected == d.slot && s.held().is_some_and(|i| i.short() == "bow")).then(|| {
        if s.item(d.cancel as usize).is_none_or(|i| i.short() != "bow") {
            d.cancel
        } else {
            (d.slot + 1) % 9
        }
    })
}
impl Combat {
    // A target death, a reflex or a replaced order can bypass decide().
    // Switch stacks before the adapter lifts Use on an interrupted draw.
    pub(crate) fn cancel_preempted_bow(&mut self, s: &Snapshot, c: &mut Controls) {
        if let Some(d) = self.volley.hunt.draw
            && (d.tick != s.tick || !c.use_hold || c.select.is_some() || !c.inventory.is_empty())
        {
            self.volley.hunt.draw = None;
            if s.in_world
                && !s.dead
                && let Some(slot) = stop_slot(s, d)
            {
                c.select.get_or_insert(slot);
                c.active = true;
                c.use_hold = false;
            }
        }
    }

    pub(in crate::combat) fn bow_hunt_tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        e: Option<&EntityInfo>,
    ) -> Option<Controls> {
        self.nav.stop();
        let Some(e) = e.filter(|e| {
            self.order.as_ref().is_some_and(|o| {
                !o.continuous
                    && !o.allow_aerial
                    && !self.paused
                    && o.target.matches(e)
                    && o.request_id == Some(format!("{HUNT_BOW}{}-{}", e.id, o.started_ms))
                    && o.deadline_ms == o.started_ms.checked_add(9000)
            }) && self.shield_enabled
                && self.self_defense
        }) else {
            return Some(self.end_hunt_draw(s, "blaze_target_changed"));
        };
        let order = self.order.as_ref()?;
        if self.volley.hunt.order != Some((order.started_ms, e.id)) {
            self.volley.hunt = HuntBow {
                order: Some((order.started_ms, e.id)),
                ..Default::default()
            };
        }
        let remaining = order.deadline_ms?.saturating_sub(s.millis);
        self.target_id = Some(e.id);
        self.movement = "blaze_overwatch";
        self.tactics.active = Style::Bow;
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let stock = s.count("arrow");
        let h = &mut self.volley.hunt;
        if let Some((t, before)) = h.release {
            if s.tick > t && s.tick - t <= 8 && stock + 1 == before {
                h.release = None;
                h.spent += 1;
                self.tactics.releases += 1;
                self.events.push((
                    "blaze_arrow_spent".into(),
                    Json::obj().with("targetId", e.id).with("stock", stock),
                ));
            } else if s.tick.saturating_sub(t) > 8 || stock != before {
                return Some(self.end_hunt_draw(s, "blaze_shot_unverified"));
            }
        }
        if h.spent >= 3 || stock == 0 || remaining < 150 || !s.in_world || s.dead {
            return Some(self.end_hunt_draw(s, "blaze_volley_complete"));
        }
        if s.inventory_pending && h.swapped && h.draw.is_none() {
            return Some(c);
        }
        let Some((bow, guard)) = blaze_kit(s) else {
            return Some(self.end_hunt_draw(s, "blaze_kit_changed"));
        };
        h.guard = Some(guard);
        let shot = super::incoming(s, w);
        if !blaze_route(s, w, e, false) {
            // Hits knock a hovering blaze out of the firing envelope.
            // Guard briefly through recoil and an incoming burst, but
            // never start a draw until the real route is clear again.
            if h.draw.is_some()
                || h.spent == 0
                || h.release.is_some()
                || s.tick >= h.next.saturating_add(42)
                || s.tick >= h.next.saturating_add(16) && shot.is_none() && s.tick >= h.cover
                || !blaze_can_watch(s, w, e)
            {
                return Some(self.end_hunt_draw(s, "blaze_lane_changed"));
            }
            h.cover = h.cover.max(h.next.saturating_add(16));
        }
        if shot.is_some() {
            h.cover = h.cover.max(s.tick.saturating_add(14));
        }
        if s.tick < h.cover {
            self.state = "blaze_volley_guard";
            if let Some(draw) = h.draw.take() {
                c.select = stop_slot(s, draw);
            } else if s.selected != guard {
                c.select = Some(guard);
            } else {
                self.cover_wait(s, w, &mut c, shot.unwrap_or_else(|| e.eye()));
            }
            return Some(c);
        }
        if h.release.is_some() || s.tick < h.next {
            return Some(c);
        }
        if (h.draw.is_none() && remaining < 1450) || s.blocking || s.using_item && h.draw.is_none()
        {
            if remaining < 1450 {
                return Some(self.end_hunt_draw(s, "blaze_draw_budget"));
            }
            return Some(c);
        }
        if let Some(d) = h.draw
            && (d.tick.checked_add(1) != Some(s.tick)
                || d.stock != stock
                || d.slot != s.selected
                || d.cancel != guard
                || d.slot as usize != bow
                || d.held > 30)
        {
            return Some(self.end_hunt_draw(s, "blaze_draw_interrupted"));
        }
        if bow != s.selected as usize {
            self.state = "blaze_bow_equip";
            if bow >= 9 && h.swapped {
                return Some(self.end_hunt_draw(s, "blaze_swap_unverified"));
            }
            let mut slot = inventory::staging_slot(s);
            if slot == guard {
                slot = (slot + 1) % 9;
            }
            (c.select, c.inventory) = inventory::hold(s, bow, slot);
            h.swapped = bow >= 9;
            return Some(c);
        }
        let Some(aim) = blaze_aim(s, e, w) else {
            return Some(self.end_hunt_draw(s, "blaze_arc_changed"));
        };
        let (yaw, pitch) = look_angles(s.eye(), aim);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        let aligned = crate::geom::wrap_degrees(s.yaw - yaw).abs() <= 0.45
            && (s.pitch - pitch).abs() <= 0.45
            && s.vel.horizontal_length() < 0.035;
        if !aligned && h.draw.is_none() {
            self.state = "blaze_bow_aim";
            return Some(c);
        }
        let d = h.draw.get_or_insert(Draw {
            tick: s.tick,
            slot: s.selected,
            cancel: guard,
            held: 0,
            stock,
        });
        d.tick = s.tick;
        if d.held < 22 || !aligned {
            self.state = "blaze_bow_draw";
            c.use_hold = true;
            d.held += 1;
        } else {
            if !blaze_route(s, w, e, true) {
                return Some(self.end_hunt_draw(s, "blaze_pickup_blocked"));
            }
            h.draw = None;
            h.release = Some((s.tick, stock));
            h.next = s.tick.saturating_add(10);
            self.state = "blaze_bow_receipt";
        }
        Some(c)
    }

    fn end_hunt_draw(&mut self, s: &Snapshot, reason: &str) -> Controls {
        let select = self
            .volley
            .hunt
            .draw
            .take()
            .and_then(|d| stop_slot(s, d))
            .or_else(|| {
                s.held()
                    .is_some_and(|i| i.short() == "bow")
                    .then_some(self.volley.hunt.guard)
                    .flatten()
                    .filter(|&slot| s.item(slot as usize).is_none_or(|i| i.short() != "bow"))
            });
        self.stop(true, reason);
        Controls {
            active: true,
            select,
            ..Controls::idle()
        }
    }
}
