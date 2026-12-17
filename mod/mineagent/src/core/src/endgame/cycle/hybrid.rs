//! Optional crystal work during an extended holding pattern. Own each
//! individual use tick so approach, breath and bystanders can revoke a draw.
use super::*;
use crate::geom::view_vector;

#[derive(Default)]
pub(super) struct Hybrid {
    active: Option<Draw>,
    tried: Vec<i32>,
    next: u64,
    released: u32,
    last_release: Option<u64>,
    last_target: Option<i32>,
    cancelled: u32,
    pending: Option<Release>,
    observed_losses: u32,
}

struct Release {
    boss: i32,
    target: i32,
    pos: Vec3,
    stock: u32,
    first_absent: Option<u64>,
}

struct Draw {
    id: i32,
    uuid: String,
    pos: Vec3,
    slot: u8,
    cancel: u8,
    started: u64,
    seen: u64,
    hold: u32,
}

impl Hybrid {
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("attempts", self.tried.len())
            .with("drawing", self.active.is_some())
            .with("releaseRequests", self.released)
            .with("lastReleaseTick", self.last_release)
            .with("lastTarget", self.last_target)
            .with("cancelled", self.cancelled)
            .with("observedLosses", self.observed_losses)
    }

    // The ground iron trial used two arrows on two towers, then a
    // cancellation spent the last attempt. Buy at most three extra
    // distinct draws, only while well stocked. Never change the first
    // bed-only window, extend the landing deadline or report a kill.
    fn budget(&self, s: &Snapshot) -> usize {
        if crate::progression::ammo(s) < 64 {
            return 3;
        }
        3 + self.observed_losses.min(3) as usize
    }

    // A holding dragon strafes on losing a crystal. Look for that change
    // plus exactly one spent arrow and the sustained disappearance of the
    // aimed crystal from a still tracked cap. This is only a budget hint;
    // ordinary combat must still recheck every visible crystal.
    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        let Some(p) = self.pending.as_mut() else {
            return;
        };
        let Some(age) = self.last_release.and_then(|at| s.tick.checked_sub(at)) else {
            self.pending = None;
            return;
        };
        if age > 50
            || !matches!(s.dragon_phase, Some(0 | 1))
            || s.pos.distance(p.pos) > 52.
            || parts(s).is_none_or(|(h, _)| h.id != p.boss)
        {
            self.pending = None;
            return;
        }
        if age < 3
            || s.dragon_phase != Some(1)
            || crate::progression::ammo(s).checked_add(1) != Some(p.stock)
            || s.entities.iter().any(|e| {
                e.id == p.target
                    || e.short_kind() == "end_crystal" && e.pos.distance_sqr(p.pos) < 4.
            })
            || !w
                .block(p.pos.block().down())
                .is_some_and(|b| b.id == "bedrock")
        {
            p.first_absent = None;
            return;
        }
        if p.first_absent
            .is_some_and(|tick| tick.checked_add(1) == Some(s.tick))
        {
            self.observed_losses += 1;
            self.pending = None;
        } else {
            p.first_absent = Some(s.tick);
        }
    }

    pub(super) fn drawing(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn cancel(&mut self, s: &Snapshot) -> Option<Controls> {
        let draw = self.active.take()?;
        self.cancelled += 1;
        self.next = s.tick.saturating_add(100);
        // The adapter changes the held stack before releasing use.
        Some(Controls {
            active: true,
            select: (s.selected == draw.slot).then_some(draw.cancel),
            ..Controls::idle()
        })
    }

    fn safe(s: &Snapshot, w: &dyn BlockView) -> bool {
        s.dragon_phase == Some(0)
            && s.on_ground
            && s.health >= 18.
            && s.food >= 17
            && s.hurt_time == 0
            && s.damage_taken == 0.
            && !s.on_fire
            && !s.in_water
            && !s.eye_in_water
            && armored(s)
            && crate::progression::ammo(s) > 14
            && s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| colored_bed(i))
                .count()
                >= 5
            && s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| inventory::food_value(&i.id).is_some_and(|(n, _)| n >= 5))
                .map(|i| i.count)
                .sum::<u32>()
                >= 4
            && s.pos.horizontal_length() <= 26.
            && s.vel.is_finite()
            && s.vel.horizontal_length() < 0.4
            && dry(w, s.feet())
            && w.block(s.feet().down())
                .is_some_and(|b| b.id == "end_stone")
            && parts(s).is_some_and(|(h, _)| h.pos.distance(s.pos) > 24.)
            && !s.entities.iter().any(|e| {
                e.alive
                    && (!e.pos.is_finite()
                        || !e.vel.is_finite()
                        || e.short_kind() == "dragon_fireball"
                        || e.fuse_lit
                        || e.targeting_me)
            })
            && hazard(s, s.pos, 28.).is_none()
    }

    fn arc(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<(f32, f32)> {
        let cap = e.pos.block().down();
        if !e.alive
            || e.short_kind() != "end_crystal"
            || e.uuid.is_empty()
            || !(16.0..=48.).contains(&e.pos.distance(s.pos))
            || w.block(cap)?.id != "bedrock"
            || [(-2, -2), (-2, 2), (2, -2), (2, 2)]
                .into_iter()
                .any(|(x, z)| {
                    w.block(cap.offset(x, 0, z))
                        .is_none_or(|b| b.id == "iron_bars")
                })
            || s.entities
                .iter()
                .any(|p| (p.is_player || p.tamed || p.custom_named) && p.pos.distance(e.pos) < 14.)
        {
            return None;
        }
        let (yaw, pitch, flight) = bow_arc(w, s.eye(), e.pos)?;
        let view = view_vector(yaw, pitch);
        // A clear arc alone does not rule out angering an Enderman.
        for p in s
            .entities
            .iter()
            .filter(|p| p.alive && p.short_kind() == "enderman")
        {
            let d = p.pos.add(Vec3::new(0., 2.55, 0.)).sub(s.eye());
            if [d, d.add(p.vel.sub(s.vel))]
                .into_iter()
                .any(|v| v.length() - v.dot(view) < 0.06)
            {
                return None;
            }
        }
        let mut at = s.eye().sub(Vec3::new(0., 0.1, 0.));
        let mut velocity = view.scale(3.);
        for _ in 0..flight {
            let direction = velocity.normalize();
            if s.entities.iter().any(|p| {
                p.alive
                    && p.id != e.id
                    && p.aabb()
                        .ray_hit(at, direction)
                        .is_some_and(|d| d <= velocity.length())
            }) {
                return None;
            }
            at = at.add(velocity);
            velocity = velocity.scale(0.99).sub(Vec3::new(0., 0.05, 0.));
        }
        Some((yaw, pitch))
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if self.active.is_none() {
            if s.tick < self.next
                || self.tried.len() >= self.budget(s)
                || s.using_item
                || !Self::safe(s, w)
            {
                return None;
            }
            self.next = s.tick.saturating_add(20);
            let slot = (0..9u8).find(|&i| {
                s.item(i as usize).is_some_and(|it| {
                    it.short() == "bow"
                        && it.count > 0
                        && it.durability_left().is_none_or(|n| n > 14)
                })
            })?;
            let cancel =
                (0..9u8).find(|&i| s.item(i as usize).is_none_or(|it| it.short() != "bow"))?;
            let mut candidates: Vec<_> = s
                .entities
                .iter()
                .filter(|e| {
                    e.alive && e.short_kind() == "end_crystal" && !self.tried.contains(&e.id)
                })
                .collect();
            candidates.sort_by_key(|e| e.pos.distance_sqr(s.pos) as u64);
            let e = candidates
                .into_iter()
                .take(4)
                .find(|e| Self::arc(s, w, e).is_some())?;
            self.tried.push(e.id);
            self.last_target = Some(e.id);
            self.active = Some(Draw {
                id: e.id,
                uuid: e.uuid.clone(),
                pos: e.pos,
                slot,
                cancel,
                started: s.tick,
                seen: s.tick,
                hold: 0,
            });
            return Some(Controls {
                active: true,
                select: Some(slot),
                ..Controls::idle()
            });
        }
        let d = self.active.as_ref()?;
        if !Self::safe(s, w)
            || s.tick != d.seen.saturating_add(1)
            || s.tick.saturating_sub(d.started) > 34
            || s.selected != d.slot
            || s.held().is_none_or(|it| it.short() != "bow")
            || s.item(d.cancel as usize)
                .is_some_and(|it| it.short() == "bow")
        {
            return self.cancel(s);
        }
        let Some((yaw, pitch)) = s
            .entity(d.id)
            .filter(|e| e.uuid == d.uuid && e.pos == d.pos)
            .and_then(|e| Self::arc(s, w, e))
        else {
            return self.cancel(s);
        };
        let aligned = s.vel.horizontal_length() < 0.03
            && wrap_degrees(s.yaw - yaw).abs() <= 0.2
            && (s.pitch - pitch).abs() <= 0.2;
        if !aligned && d.hold > 0 {
            return self.cancel(s);
        }
        let d = self.active.as_mut()?;
        d.seen = s.tick;
        let mut input = Controls {
            active: true,
            yaw: Some(yaw),
            pitch: Some(pitch),
            ..Controls::idle()
        };
        if aligned {
            if d.hold < 22 {
                d.hold += 1;
                input.use_hold = true;
            } else {
                let stock = crate::progression::ammo(s);
                if stock >= 65 && self.observed_losses < 3 {
                    self.pending = Some(Release {
                        boss: parts(s)?.0.id,
                        target: d.id,
                        pos: d.pos,
                        stock,
                        first_absent: None,
                    });
                }
                self.released += 1;
                self.last_release = Some(s.tick);
                self.active = None;
                self.next = s.tick.saturating_add(200);
            }
        }
        Some(input)
    }
}
