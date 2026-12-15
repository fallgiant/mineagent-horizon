//! Supplied solo experiment. Gain two blocks at the inner stand, jump
//! to place on the cap, then land behind its two permanent upper blocks.
//! Never detonate in flight or accept a preexisting bed or support.
use super::*;

#[derive(Default)]
pub(super) struct Lift {
    started: Option<u64>,
    blocks: i32,
    pending: Option<(u64, u32)>,
    missed: u8,
    jumping: bool,
    failure: Option<&'static str>,
}

impl Lift {
    pub(super) fn active(&self) -> bool {
        self.started.is_some() && self.failure.is_none()
    }
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("started", self.started)
            .with("blocks", self.blocks)
            .with("missed", self.missed)
            .with("failure", self.failure)
    }
}

fn hold() -> Controls {
    Controls {
        active: true,
        ..Controls::idle()
    }
}

fn geometry(w: &dyn BlockView, site: Site, blocks: i32) -> bool {
    let base = site.stand.down().down();
    // A dry adjacent landing remains reachable by stepping off either
    // partial or finished support. Keep all adjacent blocks untouched.
    let exit = base.offset(base.x, 0, base.z);
    dry(w, exit)
        && (2..=4).all(|i| w.block(exit.offset(0, i, 0)).is_some_and(|b| b.is_air()))
        && w.block(base.down()).is_some_and(|b| b.id == "bedrock")
        && (0..2).all(|i| {
            w.block(base.offset(0, i, 0)).is_some_and(|b| {
                if i < blocks {
                    b.id == "cobblestone"
                } else {
                    b.is_air()
                }
            })
        })
        && (0..4).all(|i| {
            w.block(BlockPos::new(0, base.y + i, 0))
                .is_some_and(|b| b.id == "bedrock")
        })
        && (0..4).all(|i| {
            w.block(site.stand.offset(0, i, 0))
                .is_some_and(|b| b.is_air() || i == 0 && b.id == "wall_torch" && b.passable())
        })
}

fn moving_parts(s: &Snapshot, site: Site, reach: f64, lead: f64) -> bool {
    let Some((h, n)) = parts(s) else {
        return false;
    };
    [h, n].into_iter().any(|p| {
        let center = site.head.center();
        let d = p.pos.distance(center);
        let next = p.pos.add(p.vel.scale(lead)).distance(center);
        d <= reach + lead && next <= reach && (s.dragon_phase != Some(3) || next <= d + 0.1)
    })
}

impl Cycle {
    pub(super) fn try_lift(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !self.lab
            || !solo(s, true)
            || self.lift.started.is_some()
            || self.lift.failure.is_some()
            || self.uses != 0
            || self.placing.is_some()
            || self.sidestep.is_some()
            || !s.on_ground
            || !matches!(s.dragon_phase, Some(2 | 3))
        {
            return;
        }
        let Some(old) = self.site.filter(|q| q.corner() && q.stand == s.feet()) else {
            return;
        };
        let base = old.stand;
        let foot = BlockPos::new(0, base.y + 4, 0);
        let site = Site {
            stand: base.up().up(),
            foot,
            head: foot.offset(-base.x, 0, -base.z),
            facing: old.facing,
        };
        if s.health < 17.
            || s.food < 16
            || s.count("cobblestone") < 2
            || !Self::safe_site(s, w, old)
            || !geometry(w, site, 0)
            || !site.clear(w)
            || self.descent.is_some_and(|t| s.tick.saturating_sub(t) > 64)
            || s.entities
                .iter()
                .any(|e| e.alive && e.pos.distance(site.head.center()) < 12.)
        {
            self.lift.failure = Some("unsuitable");
            return;
        }
        self.site = Some(site);
        self.lift.started = Some(s.tick);
    }

    pub(super) fn leave_lift(&mut self, why: &'static str) {
        self.lift.failure = Some(why);
        if self.placing.is_some() {
            // No navigating back across an unverified live bed.
            self.stop("elevated_interrupted");
        } else {
            self.site = None;
            self.spent = None;
            self.centers = 0;
            self.status = Some("corner_fallback");
        }
    }

    pub(super) fn lift_tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let site = self.site?;
        let base = site.stand.down().down();
        let elapsed = s.tick.saturating_sub(self.lift.started?);
        let delta = site.stand.bottom_center().sub(s.pos).horizontal();
        let age = s.tick.saturating_sub(self.use_tick);
        if delta.length() > 0.49
            || s.pos.y < base.y as f64 - 0.02
            || s.pos.y > site.stand.y as f64 + 1.32
            || s.entities.iter().any(|e| {
                e.alive
                    && e.pos.distance(site.head.center()) < 12.
                    && (e.tamed || e.custom_named || e.is_player || e.short_kind() == "end_crystal")
            })
        {
            self.leave_lift("displaced");
            return None;
        }

        if let Some((tick, count)) = self.lift.pending {
            let p = base.offset(0, self.lift.blocks, 0);
            if w.block(p).is_some_and(|b| b.id == "cobblestone")
                && s.count("cobblestone") + 1 == count
            {
                self.lift.blocks += 1;
                self.lift.pending = None;
            } else if s.tick.saturating_sub(tick) > 8 {
                self.leave_lift("support_receipt");
                return None;
            } else {
                return Some(hold());
            }
        }
        if !geometry(w, site, self.lift.blocks) {
            self.leave_lift("geometry");
            return None;
        }
        if self.lift.blocks < 2 {
            if elapsed > 64
                || !site.clear(w)
                || s.entities
                    .iter()
                    .any(|e| e.alive && e.pos.distance(site.head.center()) < 9.)
                || !matches!(s.dragon_phase, Some(2 | 3))
            {
                self.leave_lift("setup_expired");
                return None;
            }
            self.status = Some("raising_support");
            if s.on_ground && delta.length() > 0.115 {
                let (yaw, _) = look_angles(s.pos, site.stand.bottom_center());
                return Some(Controls {
                    yaw: Some(yaw),
                    sneak: true,
                    forward: 1.,
                    ..hold()
                });
            }
            let Ok(select) = interact::hold_item(s, "cobblestone") else {
                self.leave_lift("no_blocks");
                return None;
            };
            if select.is_some() {
                return select;
            }
            let p = base.offset(0, self.lift.blocks, 0);
            let mut c = Controls {
                pitch: Some(90.),
                yaw: Some(s.yaw),
                ..hold()
            };
            if s.sneaking || delta.length() > 0.15 || s.vel.horizontal_length() > 0.015 {
                return Some(c);
            }
            let picked = matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==p.down());
            if !picked || !interact::reachable(s, p.down()) {
                return Some(c);
            }
            c.jump = s.on_ground && s.feet() == p;
            if !s.on_ground
                && s.pos.y >= p.y as f64 + 1.02
                && !s
                    .entities
                    .iter()
                    .any(|e| e.alive && e.aabb().intersects(&Aabb::block(p)))
            {
                c.use_click = true;
                self.lift.pending = Some((s.tick, s.count("cobblestone")));
            }
            return Some(c);
        }
        if delta.length() > 0.16 || s.vel.horizontal_length() > 0.06 {
            self.leave_lift("unstable");
            return None;
        }
        if let Some(p) = &self.placing {
            let Some(t) = p.confirmed else {
                return Some(hold());
            };
            if !site.matches(w, &p.id) || s.count(&p.id) + 1 != p.count {
                self.stop("changed_bed");
                return None;
            }
            // Aim just inside the near edge, above the stone's top.
            let at = site
                .foot
                .bottom_center()
                .sub(site.outward().scale(0.43))
                .add(Vec3::new(0., 0.43, 0.));
            let (yaw, pitch) = look_angles(s.eye(), at);
            let mut c = Controls {
                yaw: Some(yaw),
                pitch: Some(pitch),
                ..hold()
            };
            if s.tick.saturating_sub(t) >= 3
                && (self.uses == 0 || age >= 11)
                && !s.sneaking
                && site.survivable(s)
                && matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot)
                && interact::reachable(s, site.foot)
                && matches!(s.dragon_phase, Some(3 | 5..=7))
                && moving_parts(s, site, 5.6, 1.)
                && let Some((h, _)) = parts(s)
            {
                self.uses += 1;
                self.waiting = true;
                self.use_tick = s.tick;
                self.boss = Some(h.id);
                self.before = h.health;
                self.after = None;
                self.phase = s.dragon_phase;
                self.placing = None;
                self.status = Some("verifying");
                c.use_click = true;
            }
            return Some(c);
        }
        if !site.clear(w) || self.lift.missed >= 3 || self.perched {
            self.leave_lift("cap_unavailable");
            return None;
        }
        let i = bed(s)?;
        if let Some(input) = interact::hold_item(s, &i.id).ok()? {
            return Some(input);
        }
        self.status = Some("tracking_cap");
        let mut c = interact::place_on_floor(s, site.foot);
        c.sneak = false;
        c.use_click = false;
        if s.on_ground && self.lift.jumping {
            self.lift.missed += 1;
            self.lift.jumping = false;
        }
        if s.dragon_phase != Some(3) || s.sneaking {
            return Some(c);
        }
        if s.on_ground
            && s.feet() == site.stand
            && site.survivable(s)
            && moving_parts(s, site, 10., 5.)
        {
            self.lift.jumping = true;
            c.jump = true;
        } else if self.lift.jumping
            && !s.on_ground
            && s.eye().y > site.foot.y as f64 + 0.12
            && matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
            && c.yaw
                .is_some_and(|yaw| wrap_degrees(yaw - s.yaw).abs() < 2.)
            && interact::reachable(s, site.foot.down())
            && moving_parts(s, site, 9., 3.)
            && !s.entities.iter().any(|e| {
                e.alive
                    && [site.foot, site.head]
                        .into_iter()
                        .any(|p| e.aabb().intersects(&Aabb::block(p)))
            })
        {
            self.lift.jumping = false;
            self.placing = Some(Placed {
                id: i.id.clone(),
                count: s.count(&i.id),
                tick: s.tick,
                confirmed: None,
            });
            self.status = Some("placing_cap");
            c.use_click = true;
        }
        Some(c)
    }
}
