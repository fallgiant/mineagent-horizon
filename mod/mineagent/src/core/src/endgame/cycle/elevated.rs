//! Equipped solo End run. Gain two blocks at the inner stand, jump
//! to place on the cap, then land behind its two permanent upper blocks.
//! Never detonate in flight or accept a preexisting bed or support.
use super::*;

#[derive(Default)]
pub(super) struct Lift {
    started: Option<u64>,
    blocks: i32,
    pending: Option<(u64, u32)>,
    alignment_prep: Option<u64>,
    missed: u8,
    launch: Option<(u64, i32)>,
    airborne: bool,
    apex: u32,
    picked: u32,
    collisions: u32,
    fire_replacements: u32,
    fire_picks: u32,
    wing_holds: u32,
    early_sweep_use: bool,
    overhead_use: bool,
    sweep_tick: Option<u64>,
    impact_tick: Option<u64>,
    blocked_directions: Option<u32>,
    blocking_kind: Option<String>,
    braces: u32,
    rising_braces: u32,
    side_braces: u32,
    side_blast: Option<(u64, Vec3)>,
    preload_for: Option<u64>,
    preloads: u32,
    quick_returns: u32,
    displaced: Option<u64>,
    clear_since: Option<u64>,
    last_rejection: Option<&'static str>,
    failure: Option<&'static str>,
    exit: Option<Site>,
}

impl Lift {
    pub(super) fn bystander_nearby(&self) -> bool {
        self.started.is_none() && self.failure.is_none() && self.last_rejection == Some("near_enderman")
    }

    pub(super) fn can_start(&self) -> bool {
        self.started.is_none() && self.failure.is_none()
    }

    pub(super) fn lost_cap(&self) -> bool {
        self.failure == Some("lost_cap")
    }

    pub(super) fn active(&self) -> bool {
        self.started.is_some() && self.failure.is_none()
    }
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("started", self.started)
            .with("blocks", self.blocks)
            .with("missed", self.missed)
            .with("launch", self.launch.map(|p| p.0))
            .with("apexFrames", self.apex)
            .with("topPicks", self.picked)
            .with("entityConflicts", self.collisions)
            .with("fireReplacementAttempts", self.fire_replacements)
            .with("fireTopPicks", self.fire_picks)
            .with("wingHoldFrames", self.wing_holds)
            .with("earlySweepUse", self.early_sweep_use)
            .with("overheadUse", self.overhead_use)
            .with("blockedCapDirections", self.blocked_directions)
            .with("lastBlockingKind", self.blocking_kind.as_deref())
            .with("wingBraceFrames", self.braces)
            .with("risingBraceFrames", self.rising_braces)
            .with("sideBraceFrames", self.side_braces)
            .with("preloadRequests", self.preloads)
            .with("quickReturns", self.quick_returns)
            .with("displacedAt", self.displaced)
            .with("clearSince", self.clear_since)
            .with("lastRejection", self.last_rejection)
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

// Horizon dragon_contacts expands each wing four blocks sideways
// and four down. After a confirmed blast, do not jump through this zone
// just because the head itself is clear. A short projection may veto
// a retry, never authorize a click or replace the observed part boxes.
fn wing_over_jump(s: &Snapshot, head: i32, project: bool) -> bool {
    let jump = Aabb::entity(s.pos, 0.6, 1.8 + 1.26);
    [6, 7].into_iter().any(|offset| {
        let Some(wing) = head.checked_add(offset).and_then(|id| s.entity(id)) else {
            return false;
        };
        if !wing.alive || wing.short_kind() != "ender_dragon"
            || !(3.99..=4.01).contains(&wing.width) || !(1.99..=2.01).contains(&wing.height)
        { return false; }
        if !wing.pos.is_finite() || !wing.vel.is_finite() { return project; }
        let bounds = wing.aabb();
        let horizon = if project { 4 } else { 0 };
        (0..=horizon).any(|tick| {
            let shift = wing.vel.scale(tick as f64);
            Aabb::new(bounds.min.add(shift).sub(Vec3::new(4.,4.,4.)),
                bounds.max.add(shift).add(Vec3::new(4.,0.,4.))).intersects(&jump)
        })
    })
}

// During a fast turn the neck can be in range several ticks before the
// head. Wait for a close head pass, allowing a slight turning error at
// closest approach but refusing a rapidly receding pass.
fn close_pass(s: &Snapshot, site: Site) -> bool {
    let Some((head, neck)) = parts(s) else {
        return false;
    };
    let center = site.head.center();
    let now = head.pos.distance(center);
    let next = head.pos.add(head.vel).distance(center);
    if now <= 4.4 && next <= 3.55 && (s.dragon_phase != Some(3) || next <= now + 0.25) {
        return true;
    }
    // A slower turn can bottom out just outside the direct head band.
    // Require a descending, still closing head AND close neck through
    // the click. A fast receding sweep remains ineligible.
    s.dragon_phase == Some(3) && now <= 3.75 && next < now
        && head.vel.y < 0. && head.vel.length() < 0.9
        && neck.pos.distance(center) <= 3.3
        && neck.pos.add(neck.vel).distance(center) <= 3.3
}

fn cap_blocker(s: &Snapshot, head: BlockPos) -> Option<&EntityInfo> {
    s.entities.iter().find(|e| e.alive && e.pos.distance(head.center()) < 12.)
}

impl Cycle {
    // V138: a sixth, confirmed cap sat unused above a 14.45 HP dragon.
    // For a finisher only, estimate damage to the same observed HEAD.
    // Pinned Dragon::explosion_hits uses a 10-block diameter for beds.
    // Discount exposure by 20%, add 0.45 block of motion error, and
    // reserve two healing ticks. Never use predicted damage as a receipt.
    fn finishing_pass(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        if self.confirmed == 0 || self.confirmed != self.uses
            || self.spent.is_none_or(|q| q.head != site.head || q.foot != site.foot)
        { return false; }
        let Some((h,n)) = parts(s) else { return false; };
        let Some(hp) = h.health else { return false; };
        if self.boss != Some(h.id) || hp > 20. || n.health != Some(hp)
            || !(0.9..=1.1).contains(&h.height) || h.vel.length() > 1.2
        { return false; }
        let a = h.pos;
        let b = a.add(h.vel);
        let center = site.head.center();
        let far = a.distance(center).max(b.distance(center));
        if far > 5.25 || a.y.min(b.y) < center.y + 1. { return false; }
        let power = 0.8 * (1. - (far + 0.45)/10.);
        if (power*power + power)*35. + 1. < hp as f64 + 2. { return false; }
        Self::open_head_path(w, site, h)
    }

    // A low wing can dislodge us before the first close pass. The pinned
    // dragon_contacts suppresses pushes while the boss is hurt. On the
    // opening only, take an already visible, closing hit instead of waiting
    // for a tighter angle when a descending wing threatens the stand.
    fn sweep_pass(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        let Some((h,n)) = parts(s) else { return false; };
        let center = site.head.center();
        let closing = |p: &EntityInfo, range: f64| {
            let now = p.pos.distance(center);
            p.vel.y < 0. && p.vel.length() < 0.9 && now <= range
                && p.pos.add(p.vel).distance(center) < now
        };
        if s.dragon_phase != Some(3) || !(0.9..=1.1).contains(&h.height)
            || h.pos.add(h.vel).y < center.y + 1.
        { return false; }
        if !(closing(h,4.35) && closing(n,3.8)) {
            // In v149 the jaw crossed the cap at 1.80 blocks/tick, but
            // only 0.11 of that was away from the bed. The neck was still
            // closing. Bound both segments through the click and require
            // coherent motion. The same wing and exposure checks follow.
            let near = |p: &EntityInfo, now: f64, next: f64, outward: f64| {
                let d = p.pos.sub(center);
                (-0.4..-0.05).contains(&p.vel.y)
                    && d.length() <= now && d.add(p.vel).length() <= next
                    && d.dot(p.vel) <= outward * d.length()
                    && p.pos.add(p.vel).y >= center.y + 1.
            };
            if !(1.0..=1.9).contains(&h.vel.length())
                || !(0.9..=1.7).contains(&n.vel.length())
                || h.vel.dot(n.vel) < 0.95 * h.vel.length() * n.vel.length()
                || n.health != h.health
                || !near(h, 3.6, 4., 0.15) || !near(n, 2.9, 3.2, 0.)
            { return false; }
        }
        let threatened = [6,7].into_iter().any(|i| {
            let Some(wing) = h.id.checked_add(i).and_then(|id| s.entity(id)) else { return false; };
            if !wing.alive || wing.short_kind() != "ender_dragon" || !wing.vel.is_finite()
                || !(3.99..=4.01).contains(&wing.width) || !(1.99..=2.01).contains(&wing.height)
                || !(-0.4..-0.05).contains(&wing.vel.y)
            { return false; }
            let d = wing.pos.sub(s.pos);
            // Four blocks below the 4x2 wing box, including player width.
            d.x.abs() < 6.3 && d.z.abs() < 6.3 && d.y > 5.8 && d.y + wing.vel.y*12. <= 5.8
        });
        threatened && Self::open_head_path(w,site,h)
    }

    // A shallow vertical pass can miss the ordinary 3.55 projected
    // radius by a fraction of a block even as both parts descend over
    // the head of the bed. Require the full air prism, a coherent pair
    // and continuous horizontal overlap with a narrow column. No lead
    // beyond the click and no follow-up uses under this exception.
    fn overhead_pass(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        if s.dragon_phase != Some(3) || s.hurt_time != 0 || s.damage_taken != 0. {
            return false;
        }
        let Some((h,n)) = parts(s) else { return false; };
        if h.health != n.health || !(0.9..=1.1).contains(&h.height)
            || h.vel.dot(n.vel) < 0.95 * h.vel.length() * n.vel.length()
        { return false; }
        let closing = |e:&EntityInfo, now:f64, next:f64| {
            let offset = e.pos.sub(site.head.center());
            let future = offset.add(e.vel);
            (-0.25..=-0.05).contains(&e.vel.y) && e.vel.length() < 0.9
                && future.y >= 3. && offset.horizontal_length() <= 1.
                && future.horizontal_length() <= 1.
                && offset.length() <= now && future.length() <= next
                && future.length() < offset.length()
        };
        closing(h,3.85,3.75) && closing(n,4.,3.8) && Self::open_head_path(w,site,h)
    }

    fn open_head_path(w: &dyn BlockView, site: Site, h: &EntityInfo) -> bool {
        let a = h.pos;
        let b = a.add(h.vel);
        let center = site.head.center();
        // Every segment from the blast to either head box lies in this
        // small prism. Both verified halves disappear before the blast.
        let half = h.width * 0.5;
        let x0 = center.x.min(a.x.min(b.x)-half).floor() as i32;
        let x1 = center.x.max(a.x.max(b.x)+half).floor() as i32;
        let z0 = center.z.min(a.z.min(b.z)-half).floor() as i32;
        let z1 = center.z.max(a.z.max(b.z)+half).floor() as i32;
        let top = (a.y.max(b.y) + h.height).floor() as i32;
        (site.head.y..=top).all(|y| (x0..=x1).all(|x| (z0..=z1).all(|z| {
            let p = BlockPos::new(x,y,z);
            p == site.foot || p == site.head || w.block(p).is_some_and(|b| b.is_air())
        })))
    }

    // Rank candidate approaches using exactly the same geometry and
    // clearance as the final on-foot check. No edits before arrival.
    pub(super) fn lift_site(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        old: Site,
    ) -> Result<Site, &'static str> {
        let base = old.stand;
        let foot = BlockPos::new(0, base.y + 4, 0);
        let site = Site {
            stand: base.up().up(),
            foot,
            head: foot.offset(-base.x, 0, -base.z),
            facing: old.facing,
        };
        if s.health < 17. || s.food < 16 {
            return Err("low_reserves");
        }
        if s.count("cobblestone") < 2 {
            return Err("no_blocks");
        }
        if !Self::safe_site(s, w, old) {
            return Err("unsafe_base");
        }
        if !geometry(w, site, 0) {
            return Err("setup_geometry");
        }
        if !site.clear(w) {
            return Err("blocked_cap");
        }
        if self.descent.is_some_and(|t| s.tick.saturating_sub(t) > 64) {
            return Err("late_setup");
        }
        if let Some(e) = cap_blocker(s, site.head) {
            return Err(match e.short_kind() {
                "enderman" => "near_enderman",
                "ender_dragon" => "near_dragon",
                _ => "near_entity",
            });
        }
        Ok(site)
    }

    pub(super) fn try_lift(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !self.lift_requested
            || !solo(s, self.lab)
            || !self.lift.can_start()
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
        // A bystander vetoed the first descent frame. During an early
        // retry require positive flight evidence even if the blocker
        // disappears from the entity list. Never postpone a ground action.
        if s.dragon_phase == Some(3) && self.lift.bystander_nearby()
            && self.descent.is_some_and(|t| s.tick.saturating_sub(t) <= 64)
            && !self.high_approach(s)
        { return; }
        let site = match self.lift_site(s, w, old) {
            Ok(site) => site,
            Err(reason) => {
                // A moving mob may leave during the long approach phase.
                // Continue ordinary alignment, never wait in place or
                // start a jump until the entire exclusion zone is clear.
                self.lift.last_rejection = Some(reason);
                if matches!(reason, "near_entity" | "near_enderman" | "near_dragon") {
                    let head = BlockPos::new(-old.stand.x, old.stand.y + 4, -old.stand.z);
                    self.lift.blocking_kind = cap_blocker(s, head).map(|e| e.kind.clone());
                }
                if reason == "near_enderman" {
                    let foot = BlockPos::new(0, old.stand.y + 4, 0);
                    self.lift.blocked_directions = Some([(1,0),(-1,0),(0,1),(0,-1)]
                        .into_iter().filter(|&(x,z)| {
                            let head = foot.offset(x,0,z).center();
                            s.entities.iter().any(|e| e.alive && e.short_kind() == "enderman"
                                && e.pos.distance_sqr(head) < 144.)
                        }).count() as u32);
                }
                let transient = match s.dragon_phase {
                    Some(2) => matches!(reason, "near_entity" | "near_enderman" | "near_dragon"),
                    Some(3) => reason == "near_enderman"
                        && self.descent.is_some_and(|t| s.tick.checked_sub(t).is_some_and(|dt| dt < 64)),
                    _ => false,
                };
                if !transient { self.lift.failure = Some(reason); }
                return;
            }
        };
        self.lift.last_rejection = None;
        self.site = Some(site);
        self.lift.started = Some(s.tick);
    }

    // Knockback can separate us from a confirmed, unused cap just
    // before the approaching dragon removes it. Never retarget a live
    // bed from the ground. Require the intact pillar and two distinct
    // loaded observations of both cells empty before ordinary recovery.
    pub(super) fn observe_displaced_cap(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let (Some(site), Some(p)) = (self.site, self.placing.as_ref()) else { return false };
        if !self.lift_requested || !self.lift.active() || p.confirmed.is_none() || self.waiting
            || self.window_ended || self.lift.blocks != 2
        { return false; }
        // A first knockback frame can still overlap the support while
        // exceeding the stable-click limits. Send that frame to the same
        // read-only recovery as a full displacement before lift_tick can
        // terminate. In v153 the dragon destroyed the cap nine ticks later.
        let offset = site.stand.bottom_center().sub(s.pos).horizontal_length();
        let struck = s.dragon_phase == Some(3) && s.hurt_time > 0 && s.damage_taken > 0.
            && (offset > 0.16 || s.vel.horizontal_length() > 0.06);
        if self.lift.displaced.is_none() && offset <= 0.49 && !struck { return false; }
        let start = *self.lift.displaced.get_or_insert(s.tick);
        if s.tick.checked_sub(start).is_none_or(|age| age > 24)
            || s.count(&p.id) + 1 != p.count
        {
            self.stop("elevated_interrupted");
            return true;
        }
        self.status = Some("checking_displaced_cap");
        if !site.clear(w) || !w.block(site.foot.down()).is_some_and(|b| b.id == "bedrock") {
            self.lift.clear_since = None;
        } else if s.tick > *self.lift.clear_since.get_or_insert(s.tick) {
            // Preserve placed > uses. A lost bed is not a damage receipt.
            self.placing = None;
            self.leave_lift("lost_cap");
        }
        true
    }

    pub(super) fn awaiting_cap_loss(&self) -> bool {
        self.lift.active() && self.lift.displaced.is_some() && self.placing.is_some()
    }

    pub(super) fn leave_lift(&mut self, why: &'static str) {
        self.lift.failure = Some(why);
        if self.placing.is_some() {
            // No navigating back across an unverified live bed.
            self.stop("elevated_interrupted");
        } else {
            if self.lift.blocks == 2 && self.lift.pending.is_none() && !self.waiting {
                self.lift.exit = self.site;
            }
            self.site = None;
            self.spent = None;
            self.centers = 0;
            self.status = Some("corner_fallback");
        }
    }

    // Ordinary approach paths permit one-block descents. The verified
    // support is two blocks tall. Recheck its reserved side landing once
    // rather than waiting for knockback to dislodge us from the top.
    pub(super) fn lift_exit(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        use crate::path::{self, Goal, MoveKind, PathContext};
        let site = self.lift.exit.take()?;
        let base = site.stand.down().down();
        let exit = base.offset(base.x, 0, base.z);
        if !self.lift_requested || !solo(s, self.lab) || s.feet() != site.stand
            || !geometry(w, site, 2) || !dry(w, site.stand)
            || !w.block(exit.down()).is_some_and(|b| b.id == "bedrock")
            || s.hurt_time > 0 || s.damage_taken > 0. || threat_at(s, exit.bottom_center())
            || Endgame::cloud_blocks(s, s.pos, exit.bottom_center())
            || s.entities.iter().any(|e| e.alive && (0..=2).any(|dy|
                e.aabb().intersects(&Aabb::entity(exit.offset(0,dy,0).bottom_center(), 1., 1.8))))
        { return None; }
        let ctx = PathContext {
            max_fall: 2, allow_water: false, allow_sprint: false, allow_parkour: false,
            allow_place: false, allow_break: false, ..PathContext::new(w, &|_| None)
        };
        let route = path::plan(&ctx, site.stand, &Goal::Block(exit), 32);
        let [step] = route.moves.as_slice() else { return None; };
        if !route.complete || step.kind != MoveKind::Fall || step.to != exit
            || !step.breaks.is_empty() || step.place.is_some()
        { return None; }
        self.status = Some("leaving_support");
        let (tool, args) = travel(exit);
        Some((tool, args.with("maxFall", 2).with("allowSprint", false).with("cycleApproach", true)))
    }

    pub(super) fn lift_tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let site = self.site?;
        let base = site.stand.down().down();
        let elapsed = s.tick.saturating_sub(self.lift.started?);
        let delta = site.stand.bottom_center().sub(s.pos).horizontal();
        let age = s.tick.saturating_sub(self.use_tick);
        // A wing can shove the player outward just after a verified blast.
        // Catch the short descending hop while the feet still overlap the
        // support. Sneak enables Horizon's edge backoff on the way down.
        // Allow only the outward lane above the pre-verified side landing.
        let inward = site.outward();
        let radial = delta.dot(inward);
        let lateral = delta.sub(inward.scale(radial));
        // A late, descending wing in v146 pushed the player at blast+42.
        // Track the fresh hurt receipt separately from a projected sweep.
        // Require this dragon's observed wing over the player, not a future
        // position or a stale hurt animation. The impulse lasts a few ticks.
        if (39..=60).contains(&age) && s.dragon_phase == Some(3)
            && s.damage_taken > 0. && s.hurt_time > 0
            && self.boss.is_some_and(|id| wing_over_jump(s, id, false))
        {
            self.lift.impact_tick = Some(s.tick);
        }
        // A simultaneous hit and wing push (v155) can arrive with
        // positive vertical velocity. The next descending frame would
        // never run if that one frame triggered an unstable exit. Start
        // steering inward while the next tick's footprint still overlaps
        // the support. Edge backoff itself only applies on the descent.
        let outward_speed = -s.vel.dot(inward);
        let rising = age <= 4 && s.vel.y > 0. && s.vel.y <= 0.13
            && (s.damage_taken > 0. || s.hurt_time > 0)
            && (0.0..=0.49).contains(&radial) && outward_speed > 0.06
            && radial + outward_speed <= 0.75
            && lateral.sub(s.vel.horizontal().add(inward.scale(outward_speed))).length() < 0.15
            && self.boss.is_some_and(|id| wing_over_jump(s,id,false));
        // V159 stayed over the support but a perpendicular wing impulse
        // ended the attempt before the player could settle. There is no
        // verified landing to the side. Require both centers (present
        // and predicted) strictly on the support. Keep the correction
        // on the same axis and never carry it across another blast.
        let side_start = age <= 4 && (s.damage_taken > 0. || s.hurt_time > 0)
            && lateral.length() >= 0.07 && lateral.dot(s.vel) < 0.
            && self.boss.is_some_and(|id| wing_over_jump(s, id, false));
        let side_dir = if side_start {
            Some(lateral.normalize())
        } else {
            self.lift.side_blast.filter(|(t, _)| *t == self.use_tick).map(|(_, d)| d)
        };
        let side = side_dir.filter(|&d| age <= 14 && radial.abs() <= 0.10
            && outward_speed.abs() <= 0.025 && (radial + outward_speed).abs() <= 0.10
            && (0.07..=0.49).contains(&delta.dot(d))
            && (0.0..=0.49).contains(&delta.sub(s.vel).dot(d))
            && s.vel.horizontal_length() <= 0.14 && s.vel.y <= 0.13);
        let brace = self.lift.blocks == 2 && self.lift.launch.is_none()
            && self.placing.is_none() && !self.waiting
            && self.confirmed > 0 && self.confirmed == self.uses
            && self.spent.is_some_and(|old| old.foot == site.foot)
            // Past the ordinary window, require a recent blocked jump
            // or a newly observed hit on this same approach.
            && (age <= 24 || age <= 40 && self.lift.sweep_tick.is_some_and(|t|
                t > self.use_tick && s.tick.checked_sub(t).is_some_and(|d| d <= 5))
                || self.lift.impact_tick.is_some_and(|t|
                    t > self.use_tick && s.tick.checked_sub(t).is_some_and(|d| d <= 4)))
            && s.dragon_phase == Some(3)
            && (side.is_some() || lateral.length() < 0.15
                && (rising || (0.14..=0.77).contains(&radial) && (s.on_ground || s.vel.y <= 0.)))
            && (0.0..=0.20).contains(&(s.pos.y - site.stand.y as f64))
            && s.vel.horizontal_length() <= 0.30
            && w.block(base.offset(base.x, -1, base.z)).is_some_and(|b| b.id == "bedrock");
        if (!brace && delta.length() > 0.49)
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
            // Let approach/landing momentum settle before correcting or
            // jumping. A combined sneak + forward can still move at walking
            // speed on the first frame. Prime the pose, then use a single
            // short pulse and coast before aiming down. A small residual
            // velocity at takeoff otherwise misses the next support on
            // every apex and alternates sides until setup times out.
            if s.on_ground && s.vel.horizontal_length() > 0.004 {
                return Some(hold());
            }
            if s.on_ground && delta.length() > 0.115 {
                // The native snapshot may omit pose. As for a corner
                // pulse, require our own sneak request on the previous
                // tick. A missed tick must prime again, never walk.
                let primed = self.lift.alignment_prep.take()
                    .is_some_and(|t| t.checked_add(1) == Some(s.tick));
                if !primed {
                    self.lift.alignment_prep = Some(s.tick);
                }
                let (yaw, _) = look_angles(s.pos, site.stand.bottom_center());
                return Some(Controls {
                    yaw: Some(yaw),
                    sneak: true,
                    forward: if primed { 1. } else { 0. },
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
        if brace && (delta.length() > 0.16 || s.vel.horizontal_length() > 0.06) {
            self.status = Some("bracing_cap");
            self.lift.braces += 1;
            if rising { self.lift.rising_braces += 1; }
            let target = if let Some(d) = side {
                self.lift.side_blast = Some((self.use_tick, d));
                self.lift.side_braces += 1;
                s.pos.add(d)
            } else if rising { site.stand.bottom_center().add(inward.scale(0.2)) }
                else { site.stand.bottom_center() };
            let (yaw, _) = look_angles(s.pos, target);
            return Some(Controls {
                sneak: true,
                yaw: Some(yaw),
                forward: if s.vel.dot(side.unwrap_or(inward)) > 0.045 { 0. } else { 1. },
                ..hold()
            });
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
            // The supplied kit starts with just one hotbar bed. The native
            // inventory swap takes several frames and suppresses movement.
            // Spend that latency during the mandatory placement receipt
            // delay, once per bed, never during a clickable close pass.
            if s.tick.saturating_sub(t) < 3
                && s.dragon_phase == Some(3)
                && self.uses < 7
                && self.lift.preload_for != Some(p.tick)
                && s.selected < 9 && s.held().is_none()
                && !s.inventory.iter().take(9).flatten().any(colored_bed)
                && !close_pass(s, site)
                && let Some(index) = (9..36).find(|&i| s.item(i).is_some_and(colored_bed))
            {
                self.lift.preload_for = Some(p.tick);
                self.lift.preloads += 1;
                return Some(Controls {
                    inventory: vec![crate::snapshot::InvOp::Swap { index, hotbar: s.selected }],
                    ..hold()
                });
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
                && let Some((h, _)) = parts(s)
            {
                if !close_pass(s, site) && !self.finishing_pass(s,w,site) {
                    if self.uses != 0 { return Some(c); }
                    if Self::sweep_pass(s,w,site) {
                        self.lift.early_sweep_use = true;
                    } else if Self::overhead_pass(s,w,site) {
                        self.lift.overhead_use = true;
                    } else {
                        return Some(c);
                    }
                }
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
        // A verified explosion may leave fire on the permanent pillar.
        // A normal bed placement can replace it. Only reuse this exact
        // spent pair, with a fresh top pick at the intended cell or
        // its bedrock support. Never punch out a block or accept a
        // pre-existing fire on setup.
        let replace_fire = !site.clear(w);
        if self.lift.missed >= 3 || self.perched {
            self.leave_lift(if self.perched {
                "perched"
            } else {
                "miss_limit"
            });
            return None;
        }
        if replace_fire
            && !(self.confirmed > 0
                && self.confirmed == self.uses
                && self
                    .spent
                    .is_some_and(|old| old.foot == site.foot && old.head == site.head)
                && [site.foot, site.head]
                    .into_iter()
                    .all(|p| w.block(p).is_some_and(|b| b.is_air() || b.id == "fire")))
        {
            self.leave_lift("cap_unavailable");
            return None;
        }
        let i = bed(s)?;
        let select = interact::hold_item(s, &i.id).ok()?;
        if select.as_ref().is_some_and(|input| !input.inventory.is_empty()) {
            return select;
        }
        self.status = Some("tracking_cap");
        // The last input is still applied as the eyes rise. Hold a
        // single pitch through the apex to avoid chasing a moving top
        // face. The actual pick and the current ray must both agree.
        let at = site.foot.bottom_center();
        let (yaw, pitch) = look_angles(Vec3::new(s.pos.x, at.y + 0.75, s.pos.z), at);
        let mut c = Controls {
            yaw: Some(yaw),
            pitch: Some(pitch),
            ..hold()
        };
        c.select = select.as_ref().and_then(|input| input.select);
        if let Some((start, _)) = self.lift.launch {
            if !s.on_ground {
                self.lift.airborne = true;
            }
            if s.on_ground && self.lift.airborne {
                self.lift.missed += 1;
                self.lift.launch = None;
                self.lift.airborne = false;
                // Never queue a fourth jump on the third failed landing.
                return Some(c);
            }
            if s.tick.saturating_sub(start) > 16 {
                self.leave_lift("jump_timeout");
                return None;
            }
        }
        if s.dragon_phase != Some(3) || s.sneaking {
            return Some(c);
        }
        // At the first verified hit the head was 2.9 blocks away and
        // sweeping sideways at 1.6 blocks/tick. A five-tick straight-line
        // projection rejects this pass through the whole turn. Allow one
        // jump on the fresh receipt while still descending overhead. This
        // never authorizes an apex click, much less a second detonation.
        let returning = (1..=3).contains(&age)
            && self.phase == Some(3) && self.confirmed > 0 && self.confirmed == self.uses
            && self.spent.is_some_and(|q| q.foot == site.foot && q.head == site.head)
            && parts(s).is_some_and(|(h, _)| {
                self.boss == Some(h.id) && h.pos.distance(site.head.center()) <= 4.4
                    && h.pos.y >= site.head.center().y && h.vel.y <= 0.
            });
        if self.lift.launch.is_none()
            && s.on_ground
            && s.feet() == site.stand
            && site.survivable(s)
            && (returning || moving_parts(s, site, 10., 5.))
            && let Some((head, _)) = parts(s)
        {
            // The receipt jump itself lasts longer than dragon hurt_time.
            // In the supplied iron trial the wing floor passed at Y=66.0
            // to 66.7: clear standing (65.8), but caught our descending
            // head at 67.0 on blast+12. Recheck even on the first return,
            // including after the quick-return window expires. No extra
            // attempt or bed is spent while waiting on the dry support.
            if self.confirmed > 0 && wing_over_jump(s, head.id, true) {
                self.lift.last_rejection = Some("wing_sweep");
                self.lift.wing_holds += 1;
                self.lift.sweep_tick = Some(s.tick);
                return Some(c);
            }
            if returning {
                self.lift.quick_returns += 1;
            }
            self.lift.launch = Some((s.tick, head.id));
            self.lift.last_rejection = Some("below_apex");
            c.jump = true;
        } else if let Some((start, id)) = self.lift.launch
            && select.is_none()
            && !s.on_ground
            && (0.55..=0.95).contains(&(s.eye().y - at.y))
        {
            self.lift.apex += 1;
            // Trial 23: the flame at the spent foot intercepted every
            // apex pick. PlacementContext replaces clicked fire in place.
            // If it expires before dispatch the same ray must still land
            // inside the top face of the permanent bedrock underneath.
            let fire_pick = replace_fire
                && w.block(site.foot).is_some_and(|b| b.id == "fire")
                && matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot)
                && interact::reachable(s, site.foot);
            if fire_pick {
                let ray = crate::geom::view_vector(s.yaw, s.pitch);
                let t = (s.eye().y - at.y) / -ray.y;
                let point = s.eye().add(ray.scale(t));
                if !t.is_finite() || t <= 0. || !point.is_finite()
                    || (point.x - at.x).abs() >= 0.45 || (point.z - at.z).abs() >= 0.45
                {
                    self.lift.last_rejection = Some("fire_ray");
                    return Some(c);
                }
                self.lift.fire_picks += 1;
            } else if !matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
            {
                self.lift.last_rejection = Some("top_pick");
                return Some(c);
            }
            self.lift.picked += 1;
            if wrap_degrees(yaw - s.yaw).abs() >= 2.
                || (pitch - s.pitch).abs() >= 2.
                || !interact::reachable(s, site.foot.down())
            {
                self.lift.last_rejection = Some("aim");
                return Some(c);
            }
            // The head can turn away and back during the 12-tick jump.
            // Placement uses the bounded inbound launch receipt. Only
            // detonation requires a fresh converging trajectory.
            if s.tick.saturating_sub(start) > 11
                || !parts(s).is_some_and(|(h, n)| {
                    h.id == id
                        && [h, n]
                            .into_iter()
                            .any(|p| p.pos.distance(site.head.center()) <= 10.)
                })
            {
                self.lift.last_rejection = Some("lost_pass");
                return Some(c);
            }
            if s.entities.iter().any(|e| {
                e.alive
                    && [site.foot, site.head]
                        .into_iter()
                        .any(|p| e.aabb().intersects(&Aabb::block(p)))
            }) {
                self.lift.collisions += 1;
                self.lift.last_rejection = Some("occupied");
                return Some(c);
            }
            self.lift.launch = None;
            self.lift.airborne = false;
            self.lift.last_rejection = None;
            self.placing = Some(Placed {
                id: i.id.clone(),
                count: s.count(&i.id),
                tick: s.tick,
                confirmed: None,
            });
            if replace_fire {
                self.lift.fire_replacements += 1;
            }
            self.status = Some("placing_cap");
            c.use_click = true;
        }
        Some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_twenty_one_can_take_the_slow_close_turn_but_not_the_fast_exit() {
        let site = Site {
            stand: BlockPos::new(0, 64, 1), foot: BlockPos::new(0, 66, 0),
            head: BlockPos::new(0, 66, -1), facing: "north",
        };
        let mut s = Snapshot { dragon_phase: Some(3), ..Default::default() };
        // Trial 21 request tick 2232, observed before displacement.
        for (id, pos, vel) in [
            (229, Vec3::new(-1.904,68.558,1.419),Vec3::new(-0.440,-0.106,-0.627)),
            (230, Vec3::new(-0.915,68.675,1.330),Vec3::new(-0.420,-0.109,-0.517)),
        ] {
            s.entities.push(EntityInfo {
                id, pos, vel, kind: "minecraft:ender_dragon".into(),
                width: 1., alive: true, hostile: id == 229, health: Some(200.),
                ..Default::default()
            });
        }
        assert!(close_pass(&s, site));
        s.entities[1].vel = Vec3::new(-0.6,0.,0.7);
        assert!(!close_pass(&s, site));
        s.entities[0].vel = Vec3::new(-0.87,-0.17,1.53);
        assert!(!close_pass(&s, site));
    }

    #[test]
    fn cap_waits_for_a_close_head_pass_instead_of_a_distant_neck() {
        let site = Site {
            stand: BlockPos::new(0, 64, -1),
            foot: BlockPos::new(0, 66, 0),
            head: BlockPos::new(0, 66, 1),
            facing: "south",
        };
        let mut s = Snapshot {
            dragon_phase: Some(3),
            ..Default::default()
        };
        for i in 0..2 {
            s.entities.push(EntityInfo {
                id: 224 + i,
                kind: "minecraft:ender_dragon".into(),
                width: 1.,
                alive: true,
                hostile: i == 0,
                health: Some(200.),
                ..Default::default()
            });
        }
        // Relative positions and velocities around the first elevated pass.
        for (offset, v, should_use) in [
            (
                Vec3::new(3.94, 3.16, 0.15),
                Vec3::new(-1.57, -0.16, 0.93),
                false,
            ),
            (
                Vec3::new(0.55, 2.84, -0.21),
                Vec3::new(-1.60, -0.16, -0.27),
                true,
            ),
            (Vec3::new(1.1, 2.84, 0.), Vec3::new(1., 0., 0.), false),
        ] {
            for (i, e) in s.entities.iter_mut().enumerate() {
                e.pos = site
                    .head
                    .center()
                    .add(offset)
                    .sub(Vec3::new(i as f64, 0., 0.));
                e.vel = v;
            }
            assert_eq!(close_pass(&s, site), should_use);
        }
    }
}
