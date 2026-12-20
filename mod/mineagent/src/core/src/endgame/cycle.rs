//! One scored window at the sealed End podium. No guessed beds, phase
//! timers or scripted hits: every click still goes through the client pick.
mod approach_arc;
mod elevated;
mod hybrid;
mod repeat;
mod ring;

use super::*;
use crate::{
    geom::{Aabb, look_angles, wrap_degrees},
    interact, inventory,
    snapshot::{Controls, Crosshair, EntityInfo, Item},
};

#[derive(Clone, Copy)]
struct Site {
    stand: BlockPos,
    foot: BlockPos,
    head: BlockPos,
    facing: &'static str,
}

impl Site {
    // A corner bed points away from the pillar. Its near edge is visible
    // around the pillar while the explosion center stays behind bedrock.
    fn corner(self) -> bool {
        self.foot.manhattan(self.stand) > 2
    }

    fn outward(self) -> Vec3 {
        self.head.center().sub(self.foot.center())
    }

    fn tangent(self) -> Vec3 {
        let p = self
            .foot
            .center()
            .sub(BlockPos::new(0, self.foot.y, 0).center());
        p.sub(self.outward().scale(2.)).scale(0.5)
    }

    fn target(self) -> Vec3 {
        let center = self.stand.bottom_center();
        if self.corner() {
            center
                .sub(self.outward().scale(0.40))
                .sub(self.tangent().scale(0.23))
        } else {
            center.add(self.outward().scale(0.19))
        }
    }

    // A second corner on this tile may have fire beside it from the
    // previous blast. Stay within the tile laterally, even at the far
    // edge of the alignment tolerance (0.165 + 0.033 + 0.30 < 0.5).
    fn mirror_target(self) -> Vec3 {
        self.stand
            .bottom_center()
            .sub(self.outward().scale(0.27))
            .sub(self.tangent().scale(0.165))
    }

    // Recoil can leave the back of the player overlapping a new flame
    // behind a spent corner. This target puts the whole box on one tile.
    fn inset_target(self) -> Vec3 {
        self.stand.bottom_center()
            .sub(self.outward().scale(0.17))
            .sub(self.tangent().scale(0.11))
    }

    fn inset_aim(self, height: f64) -> Vec3 {
        self.foot.bottom_center().add(Vec3::new(0.,height,0.))
            .sub(self.outward().scale(0.48))
            .add(self.tangent().scale(0.48))
    }

    fn clear_shift(self, w: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
        self.sweep(w, from, to, |_| false)
    }

    fn sweep(self, w: &dyn BlockView, from: Vec3, to: Vec3, occupied_fire: impl Fn(BlockPos) -> bool) -> bool {
        let lo = Vec3::new(
            from.x.min(to.x) - 0.3,
            self.stand.y as f64,
            from.z.min(to.z) - 0.3,
        )
        .block();
        let hi = Vec3::new(
            from.x.max(to.x) + 0.3,
            self.stand.y as f64,
            from.z.max(to.z) + 0.3,
        )
        .block();
        (lo.x..=hi.x).all(|x| {
            (lo.z..=hi.z).all(|z| {
                let p = BlockPos::new(x, self.stand.y, z);
                (dry(w, p) || occupied_fire(p))
                    && w.block(p.down()).is_some_and(|b| b.id == "bedrock")
            })
        })
    }

    fn aim(self, height: f64) -> Vec3 {
        let at = self.foot.bottom_center().add(Vec3::new(0., height, 0.));
        if self.corner() {
            at.sub(self.outward().scale(0.45))
                .add(self.tangent().scale(0.45))
        } else {
            at
        }
    }

    fn pillar(self) -> BlockPos {
        BlockPos::new(0, self.stand.y, 0)
    }

    fn cover(self) -> Aabb {
        if self.corner() {
            let base = Aabb::block(self.pillar());
            Aabb::new(base.min, base.max.add(Vec3::new(0., 1., 0.)))
        } else {
            Aabb::block(self.foot.down())
        }
    }

    fn covered(self, w: &dyn BlockView) -> bool {
        dry(w, self.stand)
            && (!self.corner()
                || [self.pillar(), self.pillar().up()]
                    .into_iter()
                    .all(|p| w.block(p).is_some_and(|b| b.id == "bedrock")))
            && [self.stand.down(), self.foot.down()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.id == "bedrock"))
    }

    fn clear(self, w: &dyn BlockView) -> bool {
        [self.foot, self.head]
            .into_iter()
            .all(|p| w.block(p).is_some_and(|b| b.is_air()))
    }

    fn matches(self, w: &dyn BlockView, id: &str) -> bool {
        [(self.foot, "foot"), (self.head, "head")]
            .into_iter()
            .all(|(p, part)| {
                let Some(state) = w.state_string(p) else {
                    return false;
                };
                let Some((block, props)) = state.trim_end_matches(']').split_once('[') else {
                    return false;
                };
                let has = |prop: &str| props.split(',').any(|v| v == prop);
                inventory::normalize(block) == id
                    && has(&format!("part={part}"))
                    && has(&format!("facing={}", self.facing))
                    && !has("occupied=true")
            })
    }

    // Pinned Horizon seen_percent_rays, using only permanent bedrock
    // for cover. Ignore enchantments and absorption in the safety margin.
    fn survivable(self, s: &Snapshot) -> bool {
        if s.feet() != self.stand
            || !s.on_ground
            || s.vel.horizontal_length() > 0.055
            || (s.pos.y - self.stand.y as f64).abs() > 0.03
        {
            return false;
        }
        let center = self.head.center();
        let cover = self.cover();
        let mut open = 0;
        for x in 0..3 {
            for y in 0..5 {
                for z in 0..3 {
                    let axis = |i: i32| -0.3 + 0.6 * i as f64 / 2.2 + (1. - 2. / 2.2) / 2.;
                    let sample = s.pos.add(Vec3::new(axis(x), 1.8 * y as f64 / 4.6, axis(z)));
                    let ray = center.sub(sample);
                    if cover
                        .ray_hit(sample, ray.normalize())
                        .is_none_or(|d| d >= ray.length())
                    {
                        open += 1;
                    }
                }
            }
        }
        // Five visible rays at the corner correspond to the outermost
        // horizontal sample only. Do not trade cover for easier aim.
        if self.corner() && open > 5 {
            return false;
        }
        let power = (1. - s.pos.distance(center) / 10.) * open as f64 / 45.;
        let raw =
            ((power * power + power) * 35. + 1.).ceil() * if s.difficulty >= 3 { 1.5 } else { 1. };
        let armor = inventory::armor_total(s) as f64;
        let tough = (36..=39)
            .filter_map(|i| s.item(i))
            .map(|i| {
                if i.short().starts_with("netherite_") {
                    3.
                } else if i.short().starts_with("diamond_") {
                    2.
                } else {
                    0.
                }
            })
            .sum::<f64>();
        let reduced = raw * (1. - (armor - raw / (2. + tough / 4.)).max(armor / 5.) / 25.);
        open <= 21 && s.health as f64 >= reduced + 5.
    }
}

fn bed(s: &Snapshot) -> Option<&Item> {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .find(|i| colored_bed(i))
}

fn colored_bed(i: &Item) -> bool {
    i.id.starts_with("minecraft:")
        && i.count == 1
        && matches!(
            i.short().strip_suffix("_bed"),
            Some(
                "white"
                    | "orange"
                    | "magenta"
                    | "light_blue"
                    | "yellow"
                    | "lime"
                    | "pink"
                    | "gray"
                    | "light_gray"
                    | "cyan"
                    | "purple"
                    | "blue"
                    | "brown"
                    | "green"
                    | "red"
                    | "black"
            )
        )
}

fn solo(s: &Snapshot, lab: bool) -> bool {
    s.in_world
        && !s.dead
        && !s.creative
        && s.integrated
        && (!lab || s.fleet_lab)
        && matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end")
        && s.pos.is_finite()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

fn kit(s: &Snapshot) -> bool {
    !s.using_item && armored(s)
}

fn armored(s: &Snapshot) -> bool {
    s.health >= 11.
        && s.food >= 12
        && !s.screen_open
        && s.menu.is_none()
        && !s.in_lava
        && !s.gliding
        && s.vehicle_id.is_none()
        && inventory::armor_total(s) >= 15
        && (36..=39).all(|n| {
            s.item(n).is_some_and(|i| {
                inventory::armor_slot(&i.id) == Some(n)
                    && i.durability_left().is_none_or(|d| d > 10)
            })
        })
}

fn equipped(s: &Snapshot) -> bool {
    kit(s) && !s.on_fire && !s.in_water && !s.eye_in_water
}

fn ready(s: &Snapshot) -> bool {
    equipped(s) && !threat(s)
}

fn threat(s: &Snapshot) -> bool {
    threat_at(s, s.pos)
}

fn threat_at(s: &Snapshot, pos: Vec3) -> bool {
    hazard(s, pos, 0.).is_some()
}

// The current danger checks also govern the next few ticks before a
// placement receipt. Never extrapolate a threat away from the player.
fn hazard(s: &Snapshot, pos: Vec3, horizon: f64) -> Option<&'static str> {
    s.entities.iter().filter(|e| e.alive).find_map(|e| {
        let (radius, kind) = match e.short_kind() {
            "dragon_fireball" => (28., "dragon_fireball"),
            "area_effect_cloud" => (9., "area_effect_cloud"),
            "ender_dragon" => return None,
            "enderman" if e.hostile => (9., "hostile_enderman"),
            _ if e.hostile => (9., "other_hostile"),
            _ => return None,
        };
        let offset = pos.sub(e.pos);
        let t = if horizon > 0. && e.vel.is_finite() && e.vel.length_sqr() > 0.0001 {
            (offset.dot(e.vel) / e.vel.length_sqr()).clamp(0., horizon)
        } else { 0. };
        (offset.length() < radius || t > 0. && offset.sub(e.vel.scale(t)).length() < radius)
            .then_some(kind)
    })
}

// Native adapter removes the root and marks only the first part hostile.
// Validate the companion neck so an untracked root can never supply timing.
fn parts(s: &Snapshot) -> Option<(&EntityInfo, &EntityInfo)> {
    let h = s
        .entities
        .iter()
        .find(|e| e.hostile && e.short_kind() == "ender_dragon")?;
    let n = s.entity(h.id.checked_add(1)?)?;
    ((0.9..=1.1).contains(&h.width)
        && n.short_kind() == "ender_dragon"
        && (0.6..=1.4).contains(&h.pos.distance(n.pos))
        && [h, n].iter().all(|e| {
            e.alive
                && !e.is_player
                && !e.custom_named
                && !e.tamed
                && e.pos.is_finite()
                && e.vel.is_finite()
                && e.vel.length() < 2.
                && e.health.is_some_and(|hp| hp > 0.)
        }))
    .then_some((h, n))
}

fn opportunity(s: &Snapshot, site: Site, place: bool) -> bool {
    if !matches!(s.dragon_phase, Some(3 | 5..=7)) {
        return false;
    }
    let Some((h, n)) = parts(s) else { return false };
    let center = site.head.center();
    let reach = if place { 6.0 } else { 4.2 };
    let frames = if place { 5. } else { 1. };
    [h, n].into_iter().any(|e| {
        let next = e.pos.add(e.vel.scale(frames));
        let d = e.pos.distance(center);
        // A high pass can enter the six-block placement sphere without
        // ever descending into use range. Wait until a real corner could
        // be ready within eight ticks, including placement confirmation.
        if place && site.corner() && s.dragon_phase == Some(3)
            && e.pos.y + e.vel.y.min(0.) * 8. > center.y + 4.2
        { return false; }
        if place && matches!(s.dragon_phase, Some(5 | 7)) && e.vel.length() < 0.1
            && next.distance(center) > 4.2
        { return false; }
        d <= reach + if place { 6. } else { 1. }
            && next.distance(center) <= reach
            && (s.dragon_phase != Some(3) || next.distance(center) <= d + 0.1)
    })
}

// On a diagonal pass the base centre can miss the use sphere while the
// near side of the jaw is already inside. Track one inset point on the
// actual head, never the much wider neck, through the click. This applies
// only to an already receipted bed on the first inbound pass.
fn inbound_jaw(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
    if !site.corner() || s.dragon_phase != Some(3) || s.hurt_time > 0 || s.damage_taken > 0. {
        return false;
    }
    let Some((head, _)) = parts(s) else { return false };
    if !(0.9..=1.1).contains(&head.height) || head.vel.y >= 0. {
        return false;
    }
    let center = site.head.center();
    let side = head.width * 0.5 - 0.05;
    let offset = center.sub(head.pos);
    let now = head.pos.add(Vec3::new(
        offset.x.clamp(-side, side), 0.05, offset.z.clamp(-side, side),
    ));
    let next = now.add(head.vel);
    let projected = head.pos.add(head.vel);
    let (now, next) = if now.distance(center) <= 4.2 && next.distance(center) < now.distance(center)
        && projected.distance(center) < head.pos.distance(center)
    {
        (now, next)
    } else {
        // On the last tick of a crossing, the centre can start leaving
        // the sphere while the trailing lower jaw stays inside throughout
        // the click. Use one fixed inset, not two different closest points.
        if head.pos.distance(center) > 4.2 || projected.distance(center) <= head.pos.distance(center)
        { return false; }
        let trailing = center.sub(projected);
        let inset = Vec3::new(trailing.x.clamp(-side, side), 0.05, trailing.z.clamp(-side, side));
        let a = head.pos.add(inset);
        let b = projected.add(inset);
        if a.distance(center) > 4.2 || b.distance(center) > 4.2 { return false; }
        (a, b)
    };
    clear_blast_line(w, site, now, next)
}

fn clear_blast_line(w: &dyn BlockView, site: Site, now: Vec3, next: Vec3) -> bool {
    let center = site.head.center();
    [now, next].into_iter().all(|point| {
        let ray = point.sub(center);
        ray.y > 1. && (1..=42).all(|i| {
            let p = center.add(ray.scale(i as f64 / 42.)).block();
            p == site.head || w.block(p).is_some_and(|b| b.is_air())
        })
    })
}

// A lateral sweep can turn away just outside the centre gate. Only on
// departure, when waiting cannot improve that pass, check one point a
// quarter block inside the three-block neck. Require a clear path to the
// jaw as well, and keep the same inset inside the sphere through the click.
fn departing_sweep(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
    if !site.corner() || s.dragon_phase != Some(3) || s.hurt_time > 0 || s.damage_taken > 0. {
        return false;
    }
    let Some((h, n)) = parts(s) else { return false };
    if h.health != n.health || !(0.9..=1.1).contains(&h.height)
        || !(2.99..=3.01).contains(&n.width) || !(2.99..=3.01).contains(&n.height)
    {
        return false;
    }
    let center = site.head.center();
    let leaving = |e: &EntityInfo| {
        let d = e.pos.distance(center);
        let next = e.pos.add(e.vel).distance(center);
        e.vel.y < 0. && d > 4.2 && next > d && next <= 5.2
    };
    if !leaving(h) || !leaving(n) {
        return false;
    }
    let delta = center.sub(n.pos);
    let side = n.width * 0.5 - 0.25;
    let now = n.pos.add(Vec3::new(
        delta.x.clamp(-side, side), 0.1, delta.z.clamp(-side, side),
    ));
    let next = now.add(n.vel);
    now.distance(center) <= 4.2 && next.distance(center) <= 4.2
        && clear_blast_line(w, site, now, next)
        && clear_blast_line(w, site, h.pos, h.pos.add(h.vel))
}

// A packet boundary can report zero velocities during a fast perch turn.
// Horizon place_dragon_parts puts the head and neck 6.5 and 5.5 blocks
// along the same axis. A short arc may veto placement, never trigger use.
#[derive(Clone, Copy)]
struct Scan {
    tick: u64,
    id: i32,
    axis: Vec3,
    pivot: Vec3,
}

impl Scan {
    fn read(s: &Snapshot) -> Option<Self> {
        if s.dragon_phase != Some(6) { return None; }
        let (h,n) = parts(s)?;
        let axis = h.pos.sub(n.pos).horizontal();
        if !(0.95..=1.02).contains(&axis.length()) { return None; }
        Some(Self { tick:s.tick, id:h.id, axis, pivot:h.pos.horizontal().sub(axis.scale(6.5)) })
    }
}

struct Placed {
    id: String,
    count: u32,
    tick: u64,
    confirmed: Option<u64>,
}

#[derive(Default)]
pub(super) struct Cycle {
    lab: bool,
    repeat: repeat::Recovery,
    lift: elevated::Lift,
    hybrid: hybrid::Hybrid,
    armed: Option<u64>,
    site: Option<Site>,
    spent: Option<Site>,
    sidestep: Option<(Site, u64)>,
    ring: Option<ring::Turn>,
    ring_aim: Option<BlockPos>,
    shifts: u8,
    corner_replacements: u8,
    staging_since: Option<u64>,
    arrived: Option<u64>,
    extended: bool,
    // Arrival tick deadline and observed head ID. This never holds controls.
    late_watch: Option<(u64, i32)>,
    late_started: bool,
    start: Option<u64>,
    descent: Option<u64>,
    perched: bool,
    first_perch: Option<(u64, i32)>,
    late_opening: Option<i32>,
    turn_opening: Option<(u64, i32, BlockPos)>,
    window_ended: bool,
    growl_since: Option<u64>,
    drained_at: Option<u64>,
    scan: [Option<Scan>; 4],
    scan_vetoes: u32,
    arc_placement: Option<u64>,
    turn_step: Option<(u64, Site, Step)>,
    turns: u8,
    lift_turn: bool,
    last_hazard: Option<(&'static str, u64)>,
    bed_hazard: Option<(&'static str, u64)>,
    // First confirmed cloud on the currently pending bed only. An
    // earlier bed's interruption cannot account for a later placement.
    bed_cloud: Option<u64>,
    done: bool,
    walks: u8,
    next_orbit_probe: u64,
    interrupted: u8,
    centers: u8,
    fine_prep: Option<u64>,
    lift_requested: bool,
    placing: Option<Placed>,
    waiting: bool,
    use_tick: u64,
    phase: Option<u8>,
    boss: Option<i32>,
    before: Option<f32>,
    after: Option<f32>,
    damage: f32,
    placed: u32,
    uses: u32,
    confirmed: u32,
    pre: u32,
    first: u32,
    failures: u32,
    status: Option<&'static str>,
}

impl Cycle {
    pub(super) fn report(&self) -> Json {
        self.repeat.report(self.window_report())
    }

    fn window_report(&self) -> Json {
        Json::obj()
            .with("status", self.status.unwrap_or("idle"))
            .with("terminal", self.done)
            .with("lateWatch", self.late_watch.is_some())
            .with("lateApproach", self.late_started)
            .with("perchSeen", self.perched)
            .with("lateOpening", self.late_opening.is_some())
            .with("turnOpeningTick", self.turn_opening.map(|(at, _, _)| at))
            .with("perchTick", self.first_perch.map(|(tick, _)| tick))
            .with("perchTurns", self.turns)
            .with("scanVetoes", self.scan_vetoes)
            .with("arcPlacementTick", self.arc_placement)
            .with("liftTurn", self.lift_turn)
            .with("lastHazard", self.last_hazard.map(|(reason, _)| reason))
            .with("lastHazardTick", self.last_hazard.map(|(_, tick)| tick))
            .with("firstBedHazard", self.bed_hazard.map(|(reason, _)| reason))
            .with("firstBedHazardTick", self.bed_hazard.map(|(_, tick)| tick))
            .with("firstBedCloudTick", self.bed_cloud)
            .with("elevated", self.lift.report())
            .with("hybrid", self.hybrid.report())
            .with("alignmentPulses", self.centers as u32)
            .with("approachWalks", self.walks)
            .with("hazardInterrupts", self.interrupted)
            .with("arrivalTick", self.arrived)
            .with("approachTick", self.start)
            .with("descentTick", self.descent)
            .with("extended", self.extended)
            .with("foot", self.site.map(|p| Json::from(p.foot.arr())))
            .with("head", self.site.map(|p| Json::from(p.head.arr())))
            .with("phase", self.phase.map(u32::from))
            .with("useTick", self.use_tick)
            .with("shifts", self.shifts)
            .with("cornerReplacementAttempts", self.corner_replacements)
            .with("placed", self.placed)
            .with("uses", self.uses)
            .with("confirmed", self.confirmed)
            .with("beforePerch", self.pre)
            .with("firstPerch", self.first)
            .with("bossBefore", self.before.map(f64::from))
            .with("bossAfter", self.after.map(f64::from))
            .with("bossDamage", self.damage as f64)
            .with("failures", self.failures)
    }

    fn stop(&mut self, reason: &'static str) {
        self.done = true;
        self.late_watch = None;
        self.status = Some(reason);
        self.armed = None;
        self.failures += 1;
    }

    // The first ground bed commits the player to one corner. During
    // the scan, do not use the larger placement sphere as evidence that
    // the same part will still be reachable after the receipt and aim.
    // For a high, descending pass preserve the wider opening whenever
    // some part of the jaw can actually enter range in the next 4-8 ticks.
    fn stranded_opening(&self, s: &Snapshot, site: Site) -> bool {
        if self.placed != 0 || self.uses != 0 || !site.corner() { return false; }
        let Some((h,n)) = parts(s) else { return true; };
        let center = site.head.center();
        match s.dragon_phase {
            // A stationary packet can straddle the landing transition.
            // No measured closing motion means no reason to commit early.
            Some(3) if h.vel.length() < 0.01 && n.vel.length() < 0.01
                && self.descent.is_some_and(|t| s.tick.saturating_sub(t) >= 200) =>
                !opportunity(s,site,false),
            Some(6) => ![h,n].into_iter().any(|e| {
                [1.,4.,5.].into_iter().all(|t| e.pos.add(e.vel.scale(t)).distance(center)<=4.2)
            }),
            Some(3) if h.pos.y > center.y + 4.2 && n.pos.y > center.y + 4.2 =>
                ![h,n].into_iter().any(|e| {
                    if !e.width.is_finite() { return false; }
                    let side = (e.width * 0.5 - 0.05).clamp(0.,1.45);
                    (4..=8).any(|t| {
                        let d = center.sub(e.pos.add(e.vel.scale(t as f64)));
                        let inset = Vec3::new(d.x.clamp(-side,side),0.,d.z.clamp(-side,side));
                        d.sub(inset).length() <= 4.2
                    })
                }),
            _ => false,
        }
    }

    fn scan_misses(&self, s: &Snapshot, site: Site) -> bool {
        if !site.corner() { return false; }
        let Some(now) = Scan::read(s) else { return false; };
        let Some(prev) = self.scan.iter().flatten().filter(|prev|
            prev.id == now.id && now.tick.checked_sub(prev.tick).is_some_and(|dt| (2..=3).contains(&dt))
                && prev.pivot.distance(now.pivot) <= 0.75
        ).min_by_key(|v| v.tick) else { return false; };
        let cross = prev.axis.x * now.axis.z - prev.axis.z * now.axis.x;
        let turn = cross.atan2(prev.axis.dot(now.axis)) / (now.tick - prev.tick) as f64;
        // A slow turn can strand the first bed as well as a replacement.
        if !(0.025..=0.55).contains(&turn.abs()) { return false; }
        let Some((h,n)) = parts(s) else { return false; };
        // Placement, receipt, three settled ticks and the use input.
        // Keep the same part in range through the first possible click.
        let near = |p: Vec3, radius: f64, age: f64| {
            let (sin,cos) = (turn*age).sin_cos();
            let q = Vec3::new(
                now.pivot.x + radius*(cos*now.axis.x - sin*now.axis.z),
                p.y,
                now.pivot.z + radius*(sin*now.axis.x + cos*now.axis.z),
            );
            q.distance(site.head.center()) <= 4.2
        };
        ![(h.pos,6.5),(n.pos,5.5)].into_iter()
            .any(|(p,r)| near(p,r,4.) && near(p,r,5.))
    }

    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if self.done {
            self.record_orbit(s);
            return;
        }
        if self.staging_since.is_none() {
            return;
        }
        if !solo(s, self.lab) {
            self.stop("lost_session");
            return;
        }
        if let Some((until, boss)) = self.late_watch
            && (s.tick > until || matches!(s.dragon_phase, Some(3..=7 | 9))
                || parts(s).is_some_and(|(h, _)| h.id != boss))
        {
            self.stop("landing_timeout");
            return;
        }
        self.hybrid.observe(s, w);
        if let Some(frame) = Scan::read(s) {
            self.scan[(s.tick % 4) as usize] = Some(frame);
        } else {
            self.scan = [None; 4];
        }
        if matches!(s.dragon_phase, Some(3 | 5..=7)) {
            self.descent.get_or_insert(s.tick);
        }
        if s.dragon_phase == Some(7) {
            self.growl_since.get_or_insert(s.tick);
        } else {
            self.growl_since = None;
        }
        // A pending use may straddle the landing or takeoff. Preserve
        // the click phase for attribution, but never reopen the first window.
        if matches!(s.dragon_phase, Some(5..=7)) {
            // A gap in the phase or a different dragon disqualifies the
            // extension permanently, without changing normal cycle timing.
            let boss = s
                .entities
                .iter()
                .find(|e| e.hostile && e.alive && e.short_kind() == "ender_dragon")
                .map(|e| e.id);
            if !self.perched {
                self.first_perch = boss.map(|id| (s.tick, id));
            } else if self.first_perch.map(|(_, id)| id) != boss {
                self.first_perch = None;
            }
            self.perched = true;
        } else if matches!(s.dragon_phase, Some(4 | 9))
            || self.perched && matches!(s.dragon_phase, Some(0..=3 | 8))
        {
            self.window_ended = true;
        } else if self.perched {
            self.first_perch = None;
        }
        if let Some(id) = self.late_opening
            && (self.uses == 0 || !self.perched)
            && (!matches!(s.dragon_phase, Some(3 | 6 | 7)) || self.window_ended
                || parts(s).is_none_or(|(h,n)| h.id != id || h.health != n.health))
        {
            self.late_opening = None;
        }
        if self.uses == 0 && self.turn_opening.is_some() && !self.turn_valid(s, s.tick) {
            self.turn_opening = None;
        }
        if self.observe_displaced_cap(s, w) { return; }
        if self.waiting && s.tick.checked_sub(self.use_tick).is_none_or(|age| age > 8) {
            self.stop("no_verified_hit");
            return;
        }
        if let Some(site) = self.site {
            if self.waiting {
                let hp = self
                    .boss
                    .and_then(|id| s.entity(id))
                    .filter(|e| e.short_kind() == "ender_dragon")
                    .and_then(|e| e.health);
                if let (Some(before), Some(after)) = (self.before, hp)
                    && after >= 0.
                    && after < before
                    && [site.foot, site.head]
                        .into_iter()
                        .all(|p| w.block(p).is_some_and(|b| b.is_air() || b.id == "fire"))
                {
                    self.after = Some(after);
                    self.damage += before - after;
                    self.confirmed += 1;
                    self.spent = Some(site);
                    self.centers = 0;
                    if self.phase == Some(3) {
                        self.pre += 1;
                    } else {
                        self.first += 1;
                    }
                    self.waiting = false;
                    self.status = Some("verified_hit");
                } else {
                    return;
                }
            }
            if let Some(p) = self.placing.as_mut() {
                let matches = site.matches(w, &p.id) && s.count(&p.id) + 1 == p.count;
                if p.confirmed.is_none() && matches {
                    p.confirmed = Some(s.tick);
                    // The dragon can still be descending as the original
                    // deadline passes. Only a late, already receipted corner
                    // bed may bridge that gap, never a fresh placement.
                    if self.placed == 0 && self.uses == 0 && !self.perched && site.corner()
                        && s.dragon_phase == Some(3) && !self.window_ended
                        && self.descent.is_some_and(|start| (320..=400).contains(&s.tick.saturating_sub(start)))
                        && let Some((h,n)) = parts(s) && h.health == n.health
                    {
                        self.late_opening = Some(h.id);
                    }
                    self.placed += 1;
                    self.status = Some("placed");
                } else if !matches && (p.confirmed.is_some() || s.tick.saturating_sub(p.tick) > 12)
                {
                    self.stop("lost_bed_receipt");
                }
            }
        }
        if self.window_ended && !self.done {
            self.done = true;
            self.status = Some("window_closed");
        }
    }

    // A checked two-step turn can start just before the descent deadline.
    // Finish only that opening, on the same fixed jaw, without another walk.
    fn turn_valid(&self, s: &Snapshot, tick: u64) -> bool {
        let Some((at, id, head)) = self.turn_opening else { return false; };
        tick.checked_sub(at).is_some_and(|dt| dt <= 60)
            && self.turns == 1 && self.confirmed == 0 && self.placed <= 1
            && self.site.is_some_and(|site| site.corner() && site.head == head && opportunity(s, site, false))
            && !self.window_ended && self.first_perch.is_some_and(|(_, boss)| boss == id)
            && matches!(s.dragon_phase, Some(7 | 5))
            && s.health >= 16. && s.hurt_time == 0 && s.damage_taken == 0.
            && self.bed_hazard.is_none() && hazard(s, s.pos, 5.).is_none()
            && parts(s).is_some_and(|(h, n)| h.id == id && h.health == n.health)
    }

    // A long descent can consume most of the first perch's scan and
    // breath interval. Allow at most 12 more seconds after a verified hit,
    // never more than 20 seconds from landing. Later hits cannot renew it.
    fn within_window(&self, s: &Snapshot, tick: u64) -> bool {
        let Some(start) = self.descent else {
            return true;
        };
        if tick.saturating_sub(start) <= 400 {
            return true;
        }
        if self.turn_opening.is_some() && self.uses == 0 {
            return self.turn_valid(s, tick);
        }
        // Four seconds at most to finish that opening, ending at the
        // first breath. Both bed halves, stock, aim, cover and range are
        // rechecked in tick(); a timeout cannot buy another bed.
        if let Some(id) = self.late_opening && self.uses == 0 {
            return self.placed == 1 && self.confirmed == 0 && !self.window_ended
                && self.placing.as_ref().is_some_and(|p| p.confirmed.is_some())
                && self.bed_hazard.is_none() && tick.saturating_sub(start) <= 480
                && (s.dragon_phase == Some(3) && !self.perched
                    || matches!(s.dragon_phase, Some(6 | 7))
                        && self.first_perch.is_some_and(|(_, boss)| boss == id))
                && parts(s).is_some_and(|(h,n)| h.id == id && h.health == n.health);
        }
        // A late opening can hit before +400 and leave a replacement
        // already confirmed when the timer expires. Preserve that pair
        // and the covered stance until the same boss lands. New placement
        // still requires the +4 preview, never granted by this branch.
        if let Some(id) = self.late_opening
            && !self.perched
            && tick == s.tick
            && tick.saturating_sub(start) <= 480
            && s.dragon_phase == Some(3)
            && self.boss == Some(id)
            && self.phase == Some(3)
            && self.pre > 0
            && self.pre == self.confirmed
            && self.uses == self.confirmed
            && match &self.placing {
                None => self.placed == self.confirmed,
                Some(p) => self.placed == self.confirmed + 1 && p.tick > self.use_tick
                    && p.confirmed.is_some_and(|receipt| receipt >= p.tick
                        && receipt <= start.saturating_add(400) && receipt <= s.tick),
            }
            && !self.waiting
            && !self.window_ended
            && self.after.is_some_and(|hp| hp > 0.)
            && self.bed_hazard.is_none()
            && self
                .site
                .is_some_and(|site| site.corner() && site.stand == s.feet())
            && parts(s).is_some_and(|(h, n)| h.id == id && h.health == n.health)
        {
            return true;
        }
        let Some((landed, boss)) = self.first_perch else {
            return false;
        };
        let landing_limit = if self.late_opening == Some(boss) { 480 } else { 400 };
        !self.window_ended
            && self.confirmed > 0
            && self.confirmed == self.uses
            && self.after.is_some_and(|hp| hp > 0.)
            && matches!(s.dragon_phase, Some(5..=7))
            && (start..=start.saturating_add(landing_limit)).contains(&landed)
            && tick.saturating_sub(start) <= 640
            && tick.saturating_sub(landed) <= 400
            && self.boss == Some(boss)
            && parts(s).is_some_and(|(head, _)| head.id == boss)
    }

    fn followup_range(&self, s: &Snapshot, site: Site, use_at: u64) -> bool {
        if self.descent.is_none_or(|t| use_at.saturating_sub(t) <= 400) {
            return true;
        }
        // Neither a projected flyby nor an earlier close pass is enough.
        // Check the same hitbox now and one tick ahead at both clicks.
        let center = site.head.center();
        parts(s).is_some_and(|(head, neck)| {
            Some(head.id) == self.boss.or(self.late_opening).or(self.turn_opening.map(|(_, id, _)| id))
                && [head, neck].into_iter().any(|e| {
                    e.pos.distance(center) <= 4.2 && e.pos.add(e.vel).distance(center) <= 4.2
                })
        })
    }

    fn safe_site(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        // After knockback all pillar routes may be blocked. The exposed
        // axial fallback cost an iron player ~10 HP before two immediate
        // dragon contacts. Its five-HP reserve cannot cover even one.
        // Recheck armor at the actual stance as well as when routing.
        (site.corner() || inventory::armor_total(s) >= 20)
            && site.covered(w)
            && !s.entities.iter().any(|e| {
                e.alive
                    && e.pos.distance(site.head.center()) <= 12.
                    && (e.tamed || e.custom_named || e.is_player || e.short_kind() == "end_crystal")
            })
    }

    // Only reclaim a position immediately after an observed hit on this
    // very bed. A verified floor below a single shallow water layer lets
    // the normal extinguish/pickup reflex finish without swimming uphill.
    // These inputs never click, jump or move into fire or water.
    fn reset(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let site = self.site?;
        let age = s.tick.checked_sub(self.use_tick)?;
        let spent = self.spent?;
        let mirrored =
            site.corner() && spent.corner() && spent.stand == site.stand && spent.foot != site.foot;
        if age > if mirrored { 52 } else { 36 }
            || self.uses + self.repeat.spent >= 8
            || self.confirmed != self.uses
            || (spent.foot != site.foot && !mirrored)
            || self.placing.is_some()
            || self.sidestep.is_some()
            || !kit(s)
            || s.eye_in_water
            || threat(s)
            || !matches!(s.dragon_phase, Some(3 | 5..=7))
            || !self.within_window(s, s.tick)
        {
            return None;
        }
        let mut here = s.feet();
        here.y = site.stand.y;
        if !(0.0..=1.1).contains(&(s.pos.y - here.y as f64))
            || here.manhattan(site.stand) > 1
            || ![here.down(), site.stand.down(), site.foot.down()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.id == "bedrock"))
            || !w
                .block(here.up())
                .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
        {
            return None;
        }
        let cell = w.block(here)?;
        let hold = Controls {
            active: true,
            ..Controls::idle()
        };
        if cell.is_water() || s.in_water {
            if !s.on_fire
                && s.air >= 200
                && (cell.is_water() || cell.is_air())
                && (s.count("bucket") > 0 || s.count("water_bucket") > 0)
            {
                self.drained_at = Some(s.tick);
                self.status = Some("draining");
                return Some(hold);
            }
            return None;
        }
        if s.on_fire || cell.id == "fire" {
            // Defense has priority over campaign inputs. Don't launch a
            // competing walk while the water-bucket reflex has a clear pour.
            if age <= (if mirrored { 36 } else { 12 })
                && s.count("water_bucket") > 0
                && (cell.id == "fire" || cell.is_air())
            {
                self.status = Some("extinguishing");
                return Some(hold);
            }
            return None;
        }
        if !dry(w, here) || !Self::safe_site(s, w, site) {
            return None;
        }
        if !s.on_ground || s.vel.horizontal_length() > 0.055 {
            self.status = Some("settling");
            return Some(hold);
        }
        if here != site.stand {
            if s.entities.iter().any(|e| {
                e.alive
                    && e.aabb()
                        .intersects(&Aabb::entity(site.stand.bottom_center(), 1., 1.8))
            }) {
                return None;
            }
            let (yaw, _) = look_angles(s.pos, site.stand.bottom_center());
            self.status = Some("returning");
            return Some(Controls {
                yaw: Some(yaw),
                forward: 1.,
                ..hold
            });
        }
        None
    }

    // Motion may only reduce an existing overlap on the same bedrock
    // tile. Both clicks still require the entire swept box to be dry.
    fn inset_after_blast(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        let Some(old) = self.spent else {
            return false;
        };
        let paired = old.foot != site.foot;
        let next_placed = self.placing.as_ref().is_some_and(|p| p.confirmed.is_some());
        let target = site.inset_target();
        let tangent = site.tangent();
        let flip = |p: BlockPos| p.offset(-4 * tangent.x as i32, 0, -4 * tangent.z as i32);
        // The previous pair may still be on fire after switching sides.
        // Accept only its exact reflection around this same pillar, and
        // only following a real hit, never an inferred replacement.
        if old.stand != site.stand
            || paired
                && (old.foot != flip(site.foot)
                    || old.head != flip(site.head)
                    || old.facing != site.facing
                    || self.placed != self.confirmed + if next_placed { 1 } else { 0 }
                    || self.shifts == 0)
        {
            return false;
        }
        let settled =
            paired && s.pos.distance(target) <= 0.022 && site.clear_shift(w, s.pos, target);
        if self.uses == 0
            || self.uses != self.confirmed
            || !settled && !s.tick.checked_sub(self.use_tick).is_some_and(|t| t <= 60)
            || !parts(s).is_some_and(|(head, _)| Some(head.id) == self.boss)
            || !matches!(s.dragon_phase, Some(3 | 5..=7))
            || s.feet() != site.stand
            || !s.on_ground
            || s.on_fire
            || !site.clear_shift(w, site.inset_target(), site.inset_target())
        {
            return false;
        }
        let offset = s.pos.sub(site.stand.bottom_center());
        let rear = site
            .stand
            .offset(-site.outward().x as i32, 0, -site.outward().z as i32);
        let lateral = offset.dot(tangent);
        let swept = Aabb::new(
            Vec3::new(
                s.pos.x.min(target.x) - 0.3,
                s.pos.y,
                s.pos.z.min(target.z) - 0.3,
            ),
            Vec3::new(
                s.pos.x.max(target.x) + 0.3,
                s.pos.y + 1.8,
                s.pos.z.max(target.z) + 0.3,
            ),
        );
        if !(-0.4..=0.).contains(&offset.dot(site.outward()))
            || (s.pos.y - target.y).abs() > 0.01
            || s.entities.iter().any(|e| e.alive && e.aabb().intersects(&swept))
        {
            return false;
        }
        let flame = |p: BlockPos| {
            w.block(p).is_some_and(|b| b.id == "fire")
                && w.block(p.up()).is_some_and(|b| b.is_air())
                && w.block(p.down()).is_some_and(|b| b.id == "bedrock")
        };
        if flame(rear) {
            return (lateral.abs() <= 0.2 || paired && (0.2..=0.27).contains(&lateral))
                && site.sweep(w, s.pos, target, |p| p == rear);
        }

        // The mirror target has only 0.035 blocks of lateral clearance
        // before aim error or recoil. Reserve the inset as soon as that
        // edge ignites. If recoil already grazes it, both the side and
        // rear diagonal can overlap the player's box. Only accept cells
        // *already* touched and retreat from the strip, never along it.
        let side = site.stand.offset(-tangent.x as i32, 0, -tangent.z as i32);
        let diagonal = rear.offset(-tangent.x as i32, 0, -tangent.z as i32);
        if self.placed != self.confirmed + u32::from(next_placed)
            || !(-0.22..=0.27).contains(&lateral)
            || !flame(side) || !dry(w, rear)
        {
            return false;
        }
        let occupied = Aabb::entity(s.pos, 0.6, 1.8);
        site.sweep(w, s.pos, target, |p| {
            self.placing.is_none() && lateral <= -0.2
                && (p == side || p == diagonal) && flame(p)
                && occupied.intersects(&Aabb::block(p))
                && target.sub(s.pos).dot(tangent) > 0.08
                && target.sub(s.pos).dot(site.outward()) >= 0.
        })
    }

    // A confirmed blast may leave fire at either end of the bed. Horizon's
    // PlacementContext replaces clicked fire in place and checks replaceability
    // at the head. Reuse only a recent hit by this same boss at this exact
    // corner while its jaw is still in range. Otherwise keep the mirror route.
    fn reclaim_corner(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        self.clear_spent_corner(s, w, site)
            && (opportunity(s, site, false) || self.closing_return(s, site))
    }

    // A spent foot can ignite while the jaw is still sweeping toward it.
    // Mirroring took about twenty ticks of the remaining pass in the mixed
    // iron trial. Treat fire like the cleared bed only when a tracked part
    // can remain in range for the actual receipt + cooldown window. This
    // forecasts placement only. The live click still requires opportunity().
    fn closing_return(&self, s: &Snapshot, site: Site) -> bool {
        let Some(age) = s.tick.checked_sub(self.use_tick) else { return false };
        if !(1..=10).contains(&age) || self.pre != 1 || self.confirmed != 1
            || self.perched || self.window_ended || self.shifts != 0
            || s.dragon_phase != Some(3) || s.health < 16.
            || !opportunity(s, site, true)
        {
            return false;
        }
        let Some((h, n)) = parts(s) else { return false };
        // Never extrapolate ten ticks across a turning pass. During the
        // initial placement lock only hold the aim on a near closing jaw.
        let until = (11 - age).clamp(4, 7);
        if self.boss != Some(h.id) || h.health != n.health
            || !self.within_window(s, s.tick.saturating_add(until + 1))
            || hazard(s, s.pos, (until + 1) as f64).is_some()
        {
            return false;
        }
        let center = site.head.center();
        [h, n].into_iter().any(|e| {
            let at = |t: u64| e.pos.add(e.vel.scale(t as f64)).distance(center);
            e.vel.y < 0. && at(0) <= 6. && at(until) <= 4.2 && at(until + 1) <= at(until)
        })
    }

    fn clear_spent_corner(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        site.corner()
            && self.confirmed > 0 && self.confirmed == self.uses
            && self.spent.is_some_and(|old| old.foot == site.foot && old.head == site.head)
            && s.tick.checked_sub(self.use_tick).is_some_and(|age| age <= 60)
            && parts(s).is_some_and(|(h, _)| self.boss == Some(h.id))
            && [site.foot, site.head].into_iter().all(|p| {
                w.block(p).is_some_and(|b| b.is_air() || b.id == "fire")
                    && !s.entities.iter().any(|e| e.alive && e.aabb().intersects(&Aabb::block(p)))
            })
    }

    // The diagonal pick can strike the side of a flame. Even if the flame
    // expires before the click the same ray must land inside the bedrock top.
    fn corner_fire_pick(s: &Snapshot, w: &dyn BlockView, site: Site) -> bool {
        if !matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos == site.foot)
            || !w.block(site.foot).is_some_and(|b| b.id == "fire")
            || !interact::reachable(s, site.foot)
        {
            return false;
        }
        let ray = crate::geom::view_vector(s.yaw, s.pitch);
        let at = site.foot.bottom_center();
        let t = (s.eye().y - at.y) / -ray.y;
        let hit = s.eye().add(ray.scale(t));
        t.is_finite() && t > 0. && hit.is_finite()
            && (hit.x - at.x).abs() < 0.49 && (hit.z - at.z).abs() < 0.49
    }

    // Fire can occupy either cell after a verified hit. Move across one
    // contiguous inner-ring tile only. Never attack fire, cross the rim,
    // replace terrain, or assume a bed at the new site belongs to us.
    fn alternate(&self, s: &Snapshot, w: &dyn BlockView, site: Site) -> Option<Site> {
        if self.spent?.foot != site.foot
            || self.shifts >= 2
            || s.tick.saturating_sub(self.use_tick) > 60
            || ![site.foot, site.head]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.is_air() || b.id == "fire"))
        {
            return None;
        }
        if site.corner() {
            // Mirror across the pillar while staying on the same inner
            // tile. Re-align to the new edge before issuing any click.
            let tangent = site.tangent();
            let shift = |p: BlockPos| p.offset(-4 * tangent.x as i32, 0, -4 * tangent.z as i32);
            let other = Site {
                foot: shift(site.foot),
                head: shift(site.head),
                ..site
            };
            return (other.clear(w)
                && Self::safe_site(s, w, other)
                && !s.entities.iter().any(|e| {
                    e.alive && e.aabb().intersects(&Aabb::entity(other.target(), 1., 1.8))
                }))
            .then_some(other);
        }
        let dx = site.foot.x - site.stand.x;
        let dz = site.foot.z - site.stand.z;
        [-1, 1]
            .into_iter()
            .map(|sign| {
                let shift = |p: BlockPos| p.offset(-dz * sign, 0, dx * sign);
                Site {
                    stand: shift(site.stand),
                    foot: shift(site.foot),
                    head: shift(site.head),
                    facing: site.facing,
                }
            })
            .filter(|&candidate| {
                Self::safe_site(s, w, candidate)
                    && candidate.clear(w)
                    && !s.entities.iter().any(|e| {
                        e.alive
                            && e.aabb().intersects(&Aabb::entity(
                                candidate.stand.bottom_center(),
                                1.,
                                1.8,
                            ))
                    })
            })
            .min_by_key(|q| {
                parts(s).map_or(0, |(h, _)| {
                    (q.head.center().distance_sqr(h.pos) * 100.) as u64
                })
            })
    }

    // Pinned Holding chooses LandingApproach with probability 1/(crystals+3)
    // after a completed path. Leave time for a natural landing even with
    // crystals intact, but never hold normal combat hostage to bad luck.
    pub(super) fn staging(&self, s: &Snapshot) -> bool {
        !self.done && self.late_watch.is_none()
            && (self.waiting || self.within_window(s, s.tick))
            && self.armed.is_some_and(|t| s.tick.saturating_sub(t) < 16)
            && solo(s, self.lab)
            && equipped(s)
            && self.staging_since.is_some()
            && (self.placing.is_some() || self.waiting || bed(s).is_some())
    }

    fn can_approach(&self, s: &Snapshot) -> bool {
        !self.done
            && (self.uses > 0 || self.turn_opening.is_none())
            && self.late_watch.is_none_or(|(until, boss)| {
                s.tick <= until && self.armed == Some(s.tick) && s.dragon_phase == Some(2)
                    && !self.perched && self.descent.is_none() && self.start.is_none()
                    && self.uses == 0 && self.placed == 0 && self.site.is_none()
                    && s.health >= 17. && s.food >= 16 && s.damage_taken == 0. && s.hurt_time == 0
                    && parts(s).is_some_and(|(h,n)| h.id == boss && h.health == n.health)
            })
            && self.within_window(s, s.tick)
            && !self.lift.active()
            && (!self.lift.lost_cap() || s.health >= 16. && s.hurt_time == 0 && s.damage_taken == 0.)
            && self.staging_since.is_some()
            && solo(s, self.lab)
            && ready(s)
            && s.on_ground
            && s.pos.horizontal_length() <= 38.
            && matches!(s.dragon_phase, Some(2 | 3 | 5..=7))
            && self.placing.is_none()
            && !self.waiting
            && bed(s).is_some()
            && self.sidestep.is_none()
    }

    // Ordinary orbit navigation suppresses cycle.tick. Probe from the
    // current snapshot without spending a walk or using stale armed ticks.
    pub(super) fn interrupt_orbit(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if s.tick < self.next_orbit_probe || self.walks >= 4 || !self.can_approach(s) {
            return false;
        }
        self.next_orbit_probe = s.tick.saturating_add(5);
        self.approach_plan(s, w).is_some()
    }

    pub(super) fn interrupted(&mut self) {
        self.turn_opening = None;
        // Reserve up to two new legs when an actual incoming hazard
        // interrupts a previously clear dispatch. Never retry indefinitely.
        if self.interrupted < 2 {
            self.walks = self.walks.saturating_sub(1);
        }
        self.interrupted = self.interrupted.saturating_add(1);
        self.status = Some("avoiding_hazard");
    }

    // A standard perch only tolerated two bed hits before the forced
    // takeoff (>50 sitting damage). In the supplied iron trial the first
    // descent frame vetoed the cap, yet the jaw was still forty blocks
    // above it 60 ticks later. Recheck the high part of this same descent.
    fn high_approach(&self, s: &Snapshot) -> bool {
        let Some(site) = self.site else { return false; };
        if s.dragon_phase != Some(3) || s.hurt_time != 0 || s.damage_taken != 0.
            || !self.descent.is_some_and(|t| s.tick.checked_sub(t).is_some_and(|dt| dt <= 64))
        { return false; }
        let Some((h,n)) = parts(s) else { return false; };
        let cap = site.stand.y as f64 + 4.5;
        h.health == n.health && [h,n].into_iter().all(|e| {
            (-0.25..=0.).contains(&e.vel.y)
                && e.pos.y + e.vel.y * 64. >= cap + 16.
        })
    }

    fn lift_turn_window(&self, s: &Snapshot) -> bool {
        s.dragon_phase == Some(2) || self.high_approach(s)
            && self.descent.is_some_and(|t| s.tick.saturating_sub(t) <= 40)
    }

    pub(super) fn approach(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !self.armed.is_some_and(|t| s.tick.saturating_sub(t) < 16) || !self.can_approach(s) {
            return None;
        }
        if let Some(step) = self.lift_exit(s, w) {
            return Some(step);
        }
        if self.walks >= 4 {
            self.status = Some("approach_budget");
            return None;
        }
        if let Some((_, site, step)) = self.turn_step.take().filter(|(at, _, _)| *at == s.tick)
            && (self.lift_turn_window(s) || s.dragon_phase == Some(7))
        {
            self.site = Some(site);
            self.spent = None;
            self.centers = 0;
            self.fine_prep = None;
            if s.dragon_phase != Some(7) {
                self.lift_turn = true;
            } else {
                self.turns += 1;
                if self.uses == 0 && self.placed == 0
                    && self.descent.is_some_and(|t| (320..=400).contains(&s.tick.saturating_sub(t)))
                    && let Some((_, id)) = self.first_perch
                {
                    self.turn_opening = Some((s.tick, id, site.head));
                    if !self.turn_valid(s, s.tick) {
                        self.turn_opening = None;
                    }
                }
            }
            self.walks += 1;
            self.status = Some("turning_corner");
            return Some(step);
        }
        let Some((site, (tool, args))) = self.approach_plan(s, w) else {
            self.status = Some("no_covered_route");
            return None;
        };
        // Accept only a fresh verified route in the normal arena planner.
        // No cancellation of existing combat, no waiting for an unavailable
        // route and no restoration of an already attempted bed window.
        if self.late_watch.take().is_some() {
            self.start = Some(s.tick);
            self.late_started = true;
        }
        self.site = Some(site);
        if tool == "baritone.goto" {
            self.walks += 1;
        }
        self.status = Some("approaching");
        Some((
            tool,
            args.with("allowSprint", true).with("cycleApproach", true),
        ))
    }

    // A clean blast can leave a perfectly clear bed footprint facing away
    // from the now stationary jaw. Prefer re-aiming across the same covered
    // tile to a walk. No inference from the last explosion about the new
    // target: require the observed part to stay in use range through alignment.
    fn growl_mirror(&self, s: &Snapshot, w: &dyn BlockView, old: Site) -> Option<Site> {
        if s.dragon_phase != Some(7) || self.confirmed == 0 || self.uses != self.confirmed
            || !old.corner() || self.shifts >= 2 || !self.can_approach(s)
            || s.tick.checked_sub(self.growl_since?)? > 18
            || !self.within_window(s, s.tick.saturating_add(20))
            || s.health < 16. || s.hurt_time != 0 || s.damage_taken != 0.
            || s.vel.horizontal_length() > 0.055 || !old.clear(w)
            || opportunity(s, old, false) || hazard(s, s.pos, 20.).is_some()
        { return None; }
        let (h,n) = parts(s)?;
        if self.boss != Some(h.id) || h.health != n.health
            || h.vel.length() > 0.1 || n.vel.length() > 0.1
        { return None; }
        let other = self.alternate(s, w, old)?;
        let target = other.mirror_target();
        (other.clear_shift(w, s.pos, target)
            && hazard(s, target, 20.).is_none()
            && [h,n].into_iter().any(|e| e.pos.distance(other.head.center()) <= 4.2
                && e.pos.add(e.vel.scale(20.)).distance(other.head.center()) <= 4.2)
            && !s.entities.iter().any(|e| e.alive && [other.foot,other.head].into_iter()
                .any(|p| e.aabb().intersects(&Aabb::block(p)))))
            .then_some(other)
    }

    // During a scan the jaw turns towards us. The following growl has
    // fixed facing for 41 ticks. Once per window, use its first few ticks
    // for a checked turn around the pillar if the current lane cannot hit.
    fn growl_turn(&self, s: &Snapshot, w: &dyn BlockView, old: Site) -> Option<(Site, Step)> {
        // A water recovery can consume the opening of the growl. Allow at
        // most six ticks of delay after verified drainage, never a fresh
        // walk at the end of a growl or in an approaching breath cloud.
        let age = s.tick.checked_sub(self.growl_since?)?;
        if age > 10 && (age > 16 || self.confirmed == 0 || self.boss.is_none()
            || !self.drained_at.is_some_and(|t| t >= self.use_tick
                && s.tick.checked_sub(t).is_some_and(|d| d <= 6))
            || !self.within_window(s, s.tick.saturating_add(24))
            || hazard(s, s.pos, 24.).is_some())
        { return None; }
        if self.turns != 0 || self.walks >= 4 || self.confirmed != self.uses
            || !old.corner() || !self.can_approach(s) || s.dragon_phase != Some(7)
            || s.health < 16. || s.hurt_time > 0
            || s.damage_taken > 0. || s.vel.horizontal_length() > 0.055 || opportunity(s,old,true)
        { return None; }
        let (h, n) = parts(s)?;
        if h.vel.length() > 0.1 || n.vel.length() > 0.1 || self.boss.is_some_and(|id| h.id != id) { return None; }
        self.adjacent_corner(s, w, old, false)
    }

    fn adjacent_corner(&self, s: &Snapshot, w: &dyn BlockView, old: Site, lift: bool) -> Option<(Site, Step)> {
        let center = old.pillar();
        // A scan can settle on the far side of the pillar. Preserve
        // adjacent lanes first. Cross all four tiles only for a still
        // unused opening, with time to walk, align and verify placement.
        let cross = !lift && self.placed == 0 && self.uses == 0 && self.turns == 0
            && self.placing.is_none() && self.bed_hazard.is_none() && !self.lift_requested
            && self.growl_since.is_some_and(|at| s.tick.checked_sub(at).is_some_and(|age| (1..=4).contains(&age)))
            && s.dragon_phase == Some(7) && !self.window_ended && s.health >= 17.
            && self.within_window(s, s.tick.saturating_add(36))
            && hazard(s, s.pos, 36.).is_none() && old.clear(w)
            && parts(s).is_some_and(|(h,n)| self.first_perch.is_some_and(|(_,id)| id == h.id)
                && h.health == n.health && h.vel.length() < 0.01 && n.vel.length() < 0.01);
        let mut directions = [(1,0,"east"),(-1,0,"west"),(0,1,"south"),(0,-1,"north")];
        directions.sort_by_key(|&(x,z,_)| x * old.stand.x + z * old.stand.z != 0);
        for (x, z, facing) in directions {
            let steps = match x * old.stand.x + z * old.stand.z {
                0 => 2,
                1 if cross || lift && s.dragon_phase == Some(2) => 4,
                _ => continue,
            };
            let stand = center.offset(-x, 0, -z);
            for sign in [-1, 1] {
                let foot = center.offset(2*(x-z*sign), 1, 2*(z+x*sign));
                let site = Site { stand, foot, head: foot.offset(x,0,z), facing };
                if !site.clear(w) || !Self::safe_site(s,w,site)
                    || (lift && self.lift_site(s,w,site).is_err())
                    || (!lift && !opportunity(s,site,false))
                    || (cross && steps == 4 && !parts(s).is_some_and(|(h,n)|
                        [h,n].into_iter().any(|e| e.pos.distance(site.head.center()) <= 4.2
                            && e.pos.add(e.vel.scale(36.)).distance(site.head.center()) <= 4.2)))
                    || s.entities.iter().any(|e| e.alive && [site.foot,site.head].into_iter()
                        .any(|p| e.aabb().intersects(&Aabb::block(p))))
                { continue; }
                let Some((tool, args)) = checked_leg(s,w,stand,false,|route| {
                    route.moves.len() == steps && route.moves.iter().all(|m|
                        m.from.manhattan(m.to) == 1 && m.to.y == old.stand.y
                        && w.block(m.to.down()).is_some_and(|b| b.id == "bedrock")
                        && hazard(s, m.to.bottom_center(), if cross && steps == 4 {36.} else {0.}).is_none()
                        && !Endgame::cloud_blocks(s, m.from.bottom_center(), m.to.bottom_center())
                        && !s.entities.iter().any(|e| e.alive && e.aabb()
                            .intersects(&Aabb::entity(m.to.bottom_center(),1.,1.8))))
                }) else { continue; };
                return Some((site,(tool,args.with("cycleApproach",true))));
            }
        }
        None
    }

    fn approach_plan(&self, s: &Snapshot, w: &dyn BlockView) -> Option<(Site, Step)> {
        // A prior blast can ignite the very top of the podium. Ground
        // corners never touch that cell, four blocks above the stance.
        // Never admit this for fresh, elevated or axial attempts. Still
        // check the actual route, stance and both bed cells for spread.
        let retry = self.repeat.prior_blast() && !self.lift_requested;
        let (y, burning) = (s.feet().y - 10..=s.feet().y + 10).find_map(|y| {
            if !(0..4).all(|d| {
                w.block(BlockPos::new(0, y + d, 0))
                    .is_some_and(|b| b.id == "bedrock")
            }) {
                return None;
            }
            let cap = w.block(BlockPos::new(0, y + 4, 0))?;
            let fire = retry && cap.id == "fire";
            (cap.is_air() || fire).then_some((y, fire))
        })?;
        let at = BlockPos::new(0, y, 0);
        let mut sites = Vec::new();
        // A short stack does not make an exposed blast cheaper. The supplied
        // three-bed iron arrival lost 11 HP on its first axial hit, then had
        // to disengage under the jaw. Prefer pillar cover even for one bed.
        let sustained = burning || inventory::armor_total(s) < 20 || self.site.is_some_and(Site::corner)
            || s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| colored_bed(i))
                .take(4)
                .count()
                >= 4;
        for (x, z, facing) in [
            (1, 0, "east"),
            (-1, 0, "west"),
            (0, 1, "south"),
            (0, -1, "north"),
        ] {
            if sustained {
                for sign in [-1, 1] {
                    let (u, v) = (-z * sign, x * sign);
                    let foot = at.offset(2 * (x + u), 1, 2 * (z + v));
                    let candidate = Site {
                        stand: at.offset(-x, 0, -z),
                        foot,
                        head: foot.offset(x, 0, z),
                        facing,
                    };
                    if candidate.clear(w) && Self::safe_site(s, w, candidate) {
                        sites.push(candidate);
                    }
                }
            }
            if burning {
                continue;
            }
            let site = Site {
                stand: at.offset(x * 2, 0, z * 2),
                foot: at.offset(x * 3, 1, z * 3),
                head: at.offset(x * 4, 1, z * 4),
                facing,
            };
            if site.clear(w) && Self::safe_site(s, w, site) {
                sites.push(site);
            }
        }
        let prioritize_lift = self.lift_requested
            && self.lift.can_start()
            && self.uses == 0
            && matches!(s.dragon_phase, Some(2 | 3));
        sites.sort_by_cached_key(|site| {
            (
                !site.corner(),
                prioritize_lift && site.corner() && self.lift_site(s, w, *site).is_err(),
                site.stand.dist_sqr(s.feet()),
            )
        });
        let mut checked = Vec::new();
        for site in sites {
            // Different corner orientations share a single stance. A
            // blocked stance or route must not consume the approach budget.
            if checked.contains(&site.stand) || threat_at(s, site.stand.bottom_center()) {
                continue;
            }
            checked.push(site.stand);
            let step = if site.stand == s.feet() {
                Some(observe())
            } else {
                checked_leg(s, w, site.stand, false, |route| {
                    route.moves.len() <= 48
                        && route.moves.iter().all(|m| {
                            !Endgame::cloud_blocks(s, m.from.bottom_center(), m.to.bottom_center())
                        })
                })
            };
            if let Some(step) = step {
                return Some((site, step));
            }
        }
        None
    }

    fn hybrid_window(&self, s: &Snapshot) -> bool {
        // A viable raised setup can finish before the first perch. Do not
        // spend arrows on an intact tower while that landing is still in
        // budget. No extension beyond the existing 4800-tick hard limit.
        if self.lift_requested && self.lift.can_start() && s.health >= 17. && s.food >= 16
            && s.count("cobblestone") >= 2
            && s.inventory.iter().take(36).flatten().filter(|i| colored_bed(i)).take(5).count() == 5
        {
            return false;
        }
        self.extended && self.arrived.is_some_and(|at|
            s.tick.checked_sub(at).is_some_and(|age| (2401..=4760).contains(&age)))
            && self.start.is_none() && self.descent.is_none() && !self.perched
            && !self.waiting && self.placing.is_none() && !self.lift.active()
            && s.dragon_phase == Some(0)
    }

    pub(super) fn tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Controls> {
        self.armed = None;
        let credits = stage.s("goal") == Some("credits");
        let supplied = stage.b("suppliedBedCycle") == Some(true);
        if !matches!(stage.s("goal"), Some("credits" | "dragon"))
            || !stage.b("allowPlace").unwrap_or(credits)
            || stage.b("endBeds") == Some(false)
            || !(supplied || stage.b("freshWorld") == Some(true))
            || !solo(s, supplied)
            || (self.start.is_some() || self.late_watch.is_some()) && self.lab != supplied
        {
            if self.done {
                self.repeat.disabled = true;
            } else if self.start.is_some() || self.late_watch.is_some() {
                self.stop("permission_lost");
            }
            return self.hybrid.cancel(s);
        }
        if self.done && !self.try_repeat(s, w) {
            return self.hybrid.cancel(s);
        }
        if self.repeat_lost(s) {
            self.stop("later_approach_lost");
            return None;
        }
        self.lab = supplied;
        // A live draw owns only the next input frame. Never wait out an
        // approach, a changed boss observation or the hard landing budget.
        if self.hybrid.drawing() {
            if !self.hybrid_window(s) {
                return self.hybrid.cancel(s);
            }
            return self.hybrid.tick(s, w);
        }
        let hold = || Controls {
            active: true,
            ..Controls::idle()
        };
        if self.waiting {
            return Some(hold());
        }
        if self.placing.is_none() && (bed(s).is_none() || self.uses + self.repeat.spent >= 8) {
            if self.uses > 0 {
                self.done = true;
                self.status = Some("exhausted");
            }
            return None;
        }
        // A low-health retreat already permits conventional fighting.
        // Do not let a meal silently restart bed work on a later poll.
        if self.confirmed > 0 && s.health < 11. && self.after.is_some_and(|hp| hp > 1.) {
            self.stop("post_hit_unsafe");
            return None;
        }
        // Five confirmed pre-perch blasts killed the supplied iron trial's
        // dragon. Try that route in an equipped fresh solo credits campaign.
        // Keep permission through the verified support and inventory losses,
        // but never grant a lab option to a fresh world or another goal.
        let elevated = self.repeat.spent == 0 && if supplied {
            stage.b("suppliedElevatedCycle") == Some(true)
        } else {
            credits && stage.b("freshWorld") == Some(true)
                && !s.fleet_lab && stage.get("suppliedElevatedCycle").is_none()
                && (self.lift_requested || s.count("cobblestone") >= 2
                    && s.inventory.iter().take(36).flatten()
                        .filter(|i| colored_bed(i)).take(5).count() == 5)
        };
        self.lift_requested = elevated;
        if self.lift.active() && !elevated {
            self.stop("elevation_permission_lost");
            return None;
        }
        if self.awaiting_cap_loss() {
            // Never hold the player in a cloud to wait for a receipt.
            if !ready(s) { return None; }
            self.armed = Some(s.tick);
            return Some(hold());
        }
        if !self.lift.active()
            && let Some(input) = self.reset(s, w)
        {
            self.armed = Some(s.tick);
            return Some(input);
        }
        if self.lift.active() && (!ready(s) || !matches!(s.dragon_phase, Some(2 | 3 | 5..=7))) {
            self.leave_lift("interrupted");
            return None;
        }
        if !equipped(s) {
            self.status = Some("unsafe");
            return None;
        }
        let staging = *self.staging_since.get_or_insert(s.tick);
        // Do not spend the landing wait crossing from the outer spawn
        // platform. Once inside, grant one extension only if we can afford
        // another orbit and still have a fighting reserve for fallback.
        if s.pos.horizontal_length() <= 26. && s.on_ground {
            self.arrived.get_or_insert(s.tick);
        }
        if self.start.is_none() {
            let waited = s.tick.saturating_sub(self.arrived.unwrap_or(staging));
            if waited > 2400 && !self.extended && self.late_watch.is_none() && self.arrived.is_some() {
                let meals: u32 = s
                    .inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .filter(|i| inventory::food_value(&i.id).is_some_and(|(n, _)| n >= 5))
                    .map(|i| i.count)
                    .sum();
                let beds = s
                    .inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .filter(|i| colored_bed(i))
                    .count();
                self.extended = s.health >= 17. && s.food >= 17 && beds >= 5 && meals >= 4;
            }
            if waited > if self.extended { 4800 } else { 2400 } {
                // The supplied cold iron trial saw its first approach 49s
                // after normal fallback began. Release all staging on time.
                // While conventional combat runs, allow the normal arena
                // poll to see one still-unattempted landing for up to 120s.
                // A small survival kit cannot fund a second waiting orbit.
                // Release the arena immediately, but let its regular planning
                // poll take an unattempted first approach for the next 120s.
                let until = if self.extended { 7200 } else { 4800 };
                if self.late_watch.is_none() && waited <= until
                    && (self.extended || s.health >= 17. && s.food >= 16
                        && s.inventory.iter().take(36).flatten().filter(|i| colored_bed(i)).take(2).count() == 2
                        && s.inventory.iter().take(36).flatten().any(|i| i.count > 0
                            && inventory::food_value(&i.id).is_some_and(|(n, _)| n >= 5)))
                    && self.descent.is_none() && !self.perched && self.site.is_none()
                    && self.uses == 0 && self.placed == 0 && self.walks == 0
                    && matches!(s.dragon_phase, Some(0 | 1))
                    && let Some((h,n)) = parts(s) && h.health == n.health
                    && let Some(at) = self.arrived
                {
                    self.late_watch = Some((at.saturating_add(until), h.id));
                }
                if let Some((until, _)) = self.late_watch
                    && s.tick <= until && !self.perched && self.descent.is_none()
                {
                    self.status = Some("landing_timeout");
                    if s.dragon_phase == Some(2) { self.armed = Some(s.tick); }
                    return None;
                }
                self.stop("landing_timeout");
                return None;
            }
        }
        self.armed = Some(s.tick);
        // LandingApproach may still circle distant towers for hundreds
        // of ticks. Count the actionable window from the actual descent.
        // A transient phase gap never resets either deadline.
        if self.descent.is_none() && self.start.is_some_and(|t| s.tick.saturating_sub(t) > 1200) {
            self.stop("approach_timeout");
            return None;
        }
        if matches!(s.dragon_phase, Some(3 | 5..=7)) {
            self.descent.get_or_insert(s.tick);
        }
        if !self.within_window(s, s.tick) {
            self.stop("budget");
            return None;
        }
        // A transient hazard takes priority over any staging action.
        if let Some(kind) = hazard(s, s.pos, 0.) {
            if let Some(p) = &self.placing {
                self.bed_hazard.get_or_insert((kind, s.tick));
                if kind == "area_effect_cloud" && p.confirmed.is_some()
                    && self.site.is_some_and(|site| s.feet() == site.stand)
                {
                    self.bed_cloud.get_or_insert(s.tick);
                }
            }
            self.last_hazard = Some((kind, s.tick));
            self.status = Some("avoiding_hazard");
            return None;
        }
        if !matches!(s.dragon_phase, Some(2 | 3 | 5..=7)) {
            self.status = Some("staging");
            if self.hybrid_window(s) && let Some(input) = self.hybrid.tick(s, w) {
                self.status = Some("hybrid_crystal");
                return Some(input);
            }
            return None;
        }
        self.start.get_or_insert(s.tick);
        if elevated {
            self.try_lift(s, w);
            if self.lift.active() {
                return self.lift_tick(s, w);
            }
        }
        if self.ring.is_some() {
            let input = self.ring_input(s,w);
            if input.is_none() {
                self.stop("interrupted_inner_turn");
            }
            return input;
        }
        if let Some((from, start)) = self.sidestep {
            let to = self.site?;
            if s.tick.saturating_sub(start) > 12
                || !s.on_ground
                || !Self::safe_site(s, w, from)
                || !Self::safe_site(s, w, to)
                || !to.clear(w)
                || s.entities.iter().any(|e| {
                    e.alive
                        && e.aabb()
                            .intersects(&Aabb::entity(to.stand.bottom_center(), 1., 1.8))
                })
            {
                self.stop("unsafe_shift");
                return None;
            }
            if s.feet() == from.stand {
                let (yaw, _) = look_angles(from.stand.center(), to.stand.center());
                return Some(Controls {
                    yaw: Some(yaw),
                    forward: 1.,
                    ..hold()
                });
            }
            if s.feet() != to.stand {
                self.stop("displaced");
                return None;
            }
            self.sidestep = None;
            self.centers = 0;
            return Some(hold());
        }
        let site = self.site?;
        if s.feet() != site.stand || !Self::safe_site(s, w, site) {
            return None;
        }
        // A bystander may have moved into the selected launch exclusion
        // zone during the walk. Revalidate a different corner once, while
        // the dragon is still distant. Never relax the original clearance.
        if elevated && !self.lift_turn && self.walks < 4 && site.corner()
            && self.lift_turn_window(s) && self.uses == 0 && self.can_approach(s)
            && self.lift.bystander_nearby() && s.hurt_time == 0 && s.damage_taken == 0.
            && let Some((other, step)) = self.adjacent_corner(s,w,site,true)
        {
            self.turn_step = Some((s.tick, other, step));
            return None;
        }
        if let Some(other) = self.growl_mirror(s, w, site) {
            self.site = Some(other);
            self.shifts += 1;
            self.centers = 0;
            self.fine_prep = None;
            self.status = Some("mirroring_jaw");
            return Some(hold());
        }
        // A small confirmed bed hit also sets the arena's recent-damage
        // marker. Yielding to general navigation here can turn a two-step
        // rotation into an eight-block retreat through the seated jaw.
        // Prefer the fully checked inner turn even on a fire-free route.
        if self.start_ring(s, w, site) {
            return self.ring_input(s, w);
        }
        if let Some((new_site, step)) = self.growl_turn(s, w, site) {
            self.turn_step = Some((s.tick, new_site, step));
            return None;
        }
        let primed = self
            .fine_prep
            .take()
            .is_some_and(|t| t.checked_add(1) == Some(s.tick));
        if !s.on_ground || s.vel.horizontal_length() > 0.055 || (s.sneaking && !primed) {
            return Some(hold());
        }
        // Navigation may stop on the rear edge of this block. Settle
        // against the rim before assessing cover at the measured position.
        let outward = site.outward();
        let inner = self.ring_aim == Some(site.foot);
        let mirror = site.corner() && (self.shifts > 0 || inner);
        let inset = inner || mirror && self.inset_after_blast(s,w,site);
        let target = if inset {
            site.inset_target()
        } else if mirror {
            site.mirror_target()
        } else {
            site.target()
        };
        let offset = target.sub(s.pos).horizontal();
        if site.corner() {
            if s.vel.horizontal_length() > 0.009 {
                return Some(hold());
            }
            let tolerance = if inset { 0.022 } else if mirror { 0.033 } else { 0.038 };
            let escaping_fire = inset && !inner && self.placing.is_none() && offset.length() > tolerance
                && (offset.dot(outward) > 0.025 || offset.dot(site.tangent()) > 0.08);
            if mirror && !escaping_fire && !site.clear_shift(w, s.pos, target) {
                self.stop("blocked_corner_shift");
                return None;
            }
            if offset.length() > tolerance {
                if self.centers >= 24 {
                    self.stop("corner_alignment");
                    return None;
                }
                self.status = Some(if inset { "inset_after_blast" } else { "aligning_corner" });
                let (yaw, _) = look_angles(s.pos, target);
                // A first simultaneous sneak + forward input can still
                // coast a full walking step. Establish sneak on a separate
                // tick before a fine pulse, then coast to rest and recheck.
                if (escaping_fire || offset.length() < 0.22) && !primed {
                    self.fine_prep = Some(s.tick);
                    return Some(Controls {
                        yaw: Some(yaw),
                        sneak: true,
                        ..hold()
                    });
                }
                self.centers += 1;
                return Some(Controls {
                    yaw: Some(yaw),
                    forward: 1.,
                    sneak: mirror || offset.length() < 0.22,
                    ..hold()
                });
            }
        } else if (offset.dot(outward) > 0.035 || offset.length() > 0.16) && self.centers < 10 {
            self.centers += 1;
            let (yaw, _) = look_angles(s.pos, target);
            return Some(Controls {
                yaw: Some(yaw),
                forward: 1.,
                ..hold()
            });
        }
        if s.sneaking || primed {
            return Some(hold());
        }
        if !site.survivable(s) {
            self.stop("exposure");
            return None;
        }
        // Swap and align during the boss's hurt period. The damage
        // cooldown applies to use, not the preparation of the next bed.
        if let Some(p) = &self.placing {
            let Some(t) = p.confirmed else {
                return Some(hold());
            };
            if !site.matches(w, &p.id) || s.count(&p.id) + 1 != p.count {
                self.stop("changed_bed");
                return None;
            }
            let (yaw, pitch) = look_angles(s.eye(), if inset { site.inset_aim(0.30) } else { site.aim(0.30) });
            let mut input = Controls {
                yaw: Some(yaw),
                pitch: Some(pitch),
                ..hold()
            };
            if s.tick.saturating_sub(t) >= 3
                && (self.uses == 0 || s.tick.saturating_sub(self.use_tick) >= 11)
                && (opportunity(s, site, false)
                    || self.uses == 0 && !self.perched && (inbound_jaw(s, w, site)
                        || self.placed == 1 && !self.window_ended && departing_sweep(s, w, site)))
                && self.followup_range(s, site, s.tick)
                && matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot)
                && interact::reachable(s, site.foot)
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
                self.bed_cloud = None;
                self.status = Some("verifying");
                input.use_click = true;
            }
            return Some(input);
        }
        let obstructed = !site.clear(w);
        let reuse = obstructed && self.reclaim_corner(s, w, site);
        if obstructed && !reuse {
            if let Some(to) = self.alternate(s, w, site) {
                self.status = Some("sidestep");
                self.shifts += 1;
                if site.corner() {
                    self.status = Some("mirror_corner");
                    self.centers = 0;
                } else {
                    self.sidestep = Some((site, s.tick));
                }
                self.site = Some(to);
                // A mirror changes the next bed, never the verified player
                // tile. Keep the original receipt through water recovery.
                if !site.corner() {
                    self.spent = None;
                }
                return Some(hold());
            }
            // The first perch scan rotates the jaw away for a few ticks.
            // Fire on our verified spent pair is not a permanent blockage.
            // Keep the same covered stance until the scan settles so that
            // growl_turn can recheck an adjacent route. No blind placement.
            // The first growl packet can still report the last scan velocity.
            // Give the jaw three ticks to settle before rejecting the turn.
            if (s.dragon_phase == Some(6) || s.dragon_phase == Some(7)
                && self.growl_since.is_some_and(|at| s.tick.saturating_sub(at) < 3))
                && self.turns == 0 && self.walks < 4
                && s.health >= 16. && self.clear_spent_corner(s, w, site)
            {
                self.status = Some("watching_perch_turn");
                return Some(hold());
            }
            self.stop("blocked");
            return None;
        }
        let i = bed(s)?;
        if self.uses > 0 && s.tick.saturating_sub(self.use_tick) < 4 {
            return Some(hold());
        }
        if let Some(input) = interact::hold_item(s, &i.id).ok()? {
            return Some(input);
        }
        let mut input = interact::place_on_floor(s, site.foot);
        if site.corner() {
            let (yaw, pitch) = look_angles(s.eye(), if inset { site.inset_aim(0.001) } else { site.aim(0.001) });
            input.yaw = Some(yaw);
            input.pitch = Some(pitch);
            input.use_click |= reuse && Self::corner_fire_pick(s, w, site);
            // Near a diagonal, even a small stale yaw can flip the head
            // onto the other axis. Require a settled pick before placing.
            input.use_click &=
                wrap_degrees(yaw - s.yaw).abs() < 0.75 && (pitch - s.pitch).abs() < 0.75;
        }
        input.sneak = false;
        let linear = opportunity(s, site, true);
        let arc = input.use_click && !linear && self.opening_arc(s, w, site);
        input.use_click &= input
            .yaw
            .is_some_and(|yaw| wrap_degrees(yaw - s.yaw).abs() < 4.)
            && interact::reachable(s, site.foot.down())
            && (linear || arc)
            // A placement receipt and three settled ticks must still fit.
            && self.within_window(s, s.tick.saturating_add(4))
            && self.followup_range(s, site, s.tick.saturating_add(4))
            && !s
                .entities
                .iter()
                .any(|e| e.alive && e.aabb().intersects(&Aabb::block(site.foot)));
        self.status = Some("tracking");
        if input.use_click && let Some(kind) = hazard(s, s.pos, 5.) {
            self.last_hazard = Some((kind, s.tick));
            self.status = Some("waiting_for_clearance");
            input.use_click = false;
        }
        // A scanning jaw can settle outside use range before a second
        // placement is confirmed. Don't lock the next bed to the old
        // corner on the wider placement radius alone. Keep the growl
        // turn available while the boss moves out of the first lane.
        if input.use_click && (self.stranded_opening(s, site) || self.scan_misses(s, site)
            || self.uses > 0 && site.corner() && s.dragon_phase == Some(6)
                && !opportunity(s, site, false))
        {
            self.scan_vetoes += 1;
            self.status = Some("watching_perch_turn");
            input.use_click = false;
        }
        if input.use_click {
            if arc { self.arc_placement = Some(s.tick); }
            if reuse {
                self.corner_replacements += 1;
            }
            self.placing = Some(Placed {
                id: i.id.clone(),
                count: s.count(&i.id),
                tick: s.tick,
                confirmed: None,
            });
            self.status = Some("placing");
        }
        Some(input)
    }
}

#[cfg(test)]
mod tests {
    mod timing;
    mod opening;
    mod hybrid_trials;
    mod repeat_perch;
    mod inset;
    mod ring_turn;
    use super::*;
    use crate::sim::GridWorld;

    fn fixture() -> (Snapshot, GridWorld, Json) {
        let mut w = GridWorld::flat();
        for y in 64..68 {
            w.set(BlockPos::new(0, y, 0), "bedrock");
        }
        for x in 1..=2 {
            w.set(BlockPos::new(x, 63, 0), "bedrock");
        }
        w.set(BlockPos::new(3, 64, 0), "bedrock");
        let mut s = Snapshot {
            in_world: true,
            integrated: true,
            fleet_lab: true,
            dimension: "minecraft:the_end".into(),
            tick: 50,
            health: 20.,
            food: 20,
            difficulty: 2,
            dragon_phase: Some(3),
            on_ground: true,
            pos: Vec3::new(2.69, 64., 0.5),
            yaw: -90.,
            inventory: vec![None; 41],
            crosshair: Some(Crosshair::Block {
                pos: BlockPos::new(3, 64, 0),
                face: interact::UP,
            }),
            ..Default::default()
        };
        s.inventory[0] = Some(Item::new("red_bed", 1));
        s.inventory[1] = Some(Item::new("red_bed", 1));
        for (i, suffix) in ["boots", "leggings", "chestplate", "helmet"]
            .iter()
            .enumerate()
        {
            s.inventory[36 + i] = Some(Item::new(&format!("diamond_{suffix}"), 1));
        }
        for k in 0..2 {
            s.entities.push(EntityInfo {
                id: 100 + k,
                kind: "minecraft:ender_dragon".into(),
                alive: true,
                hostile: k == 0,
                pos: Vec3::new(7. - k as f64, 67., 0.5),
                health: Some(200.),
                width: 1.,
                height: 1.,
                ..Default::default()
            });
        }
        let stage = Json::obj()
            .with("goal", "dragon")
            .with("allowPlace", true)
            .with("suppliedBedCycle", true);
        (s, w, stage)
    }

    fn place(s: &mut Snapshot, w: &mut GridWorld, stage: &Json) -> Cycle {
        let mut c = Cycle::default();
        assert!(c.tick(s, w, stage).is_none());
        assert!(c.approach(s, w).is_some());
        assert!(c.tick(s, w, stage).unwrap().use_click);
        let site = c.site.unwrap();
        w.set(site.foot, "red_bed[facing=east,part=foot,occupied=false]");
        w.set(site.head, "red_bed[facing=east,part=head,occupied=false]");
        s.tick += 1;
        c.observe(s, w);
        assert_eq!(c.placed, 0);
        s.inventory[0] = None;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot,
            face: [-1, 0, 0],
        });
        s.tick += 1;
        c.observe(s, w);
        assert_eq!(c.placed, 1);
        assert!(!c.tick(s, w, stage).unwrap().use_click);
        s.tick += 3;
        c
    }

    #[test]
    fn cycle_needs_integrated_solo_survival_and_explicit_authority() {
        let (s, w, stage) = fixture();
        for case in 0..10 {
            let mut s = s.clone();
            let mut stage = stage.clone();
            match case {
                0 => s.integrated = false,
                1 => s.fleet_lab = false,
                2 => s.creative = true,
                3 => s.players.push(("other".into(), "other".into())),
                4 => stage.set("allowPlace", false),
                5 => stage.set("suppliedBedCycle", false),
                6 => s.dimension = "minecraft:overworld".into(),
                7 => s.dragon_phase = None,
                8 => s.inventory[36] = None,
                _ => s.inventory[..2].fill(Some(Item::new("straw_bed", 1))),
            }
            let mut c = Cycle::default();
            assert!(c.tick(&s, &w, &stage).is_none());
            assert!(c.approach(&s, &w).is_none(), "{case}");
        }
        let mut c = Cycle::default();
        let fresh = Json::obj().with("goal", "credits").with("freshWorld", true);
        c.tick(&s, &w, &fresh);
        assert!(c.approach(&s, &w).is_some());
    }

    #[test]
    fn temporary_breath_never_spends_the_cycle_on_crystals() {
        let (mut s, w, stage) = fixture();
        s.dragon_phase = Some(0);
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        s.tick += 30;
        s.entities.push(EntityInfo {
            kind: "minecraft:area_effect_cloud".into(),
            pos: s.pos.add(Vec3::new(7., 0., 0.)),
            alive: true,
            ..Default::default()
        });
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.staging(&s));
        assert_eq!(c.status, Some("avoiding_hazard"));
        s.dragon_phase = Some(3);
        assert!(c.approach(&s, &w).is_none());
        s.entities.pop();
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.approach(&s, &w).is_some());
        s.tick += 401;
        c.tick(&s, &w, &stage);
        assert!(!c.staging(&s));
    }

    #[test]
    fn cycle_receipts_distinguish_inbound_and_perched_hits() {
        for phase in [3, 6] {
            let (mut s, mut w, stage) = fixture();
            let mut c = place(&mut s, &mut w, &stage);
            s.dragon_phase = Some(phase);
            c.observe(&s, &w);
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
            assert_eq!(c.confirmed, 0);
            let site = c.site.unwrap();
            w.set(site.head, "air");
            w.set(site.foot, "air");
            s.tick += 1;
            c.observe(&s, &w);
            assert_eq!(c.confirmed, 0);
            s.entities[0].health = Some(163.);
            s.tick += 1;
            c.observe(&s, &w);
            assert_eq!((c.damage, c.confirmed), (37., 1));
            assert_eq!(c.first, if phase == 6 { 1 } else { 0 });
            assert_eq!(c.pre, if phase == 3 { 1 } else { 0 });
            assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
            s.dragon_phase = Some(4);
            c.observe(&s, &w);
            assert!(c.tick(&s, &w, &stage).is_none());
        }
    }

    #[test]
    fn first_window_changes_while_waiting_never_rearm_a_second_perch() {
        let (mut s, mut w, stage) = fixture();
        let mut cycle = place(&mut s, &mut w, &stage);
        assert!(cycle.tick(&s, &w, &stage).unwrap().use_click);
        let site = cycle.site.unwrap();
        s.tick += 1;
        s.dragon_phase = Some(6);
        cycle.observe(&s, &w);
        assert!(cycle.perched && cycle.waiting);
        s.tick += 1;
        s.dragon_phase = Some(8); // Scanning can go directly to charging.
        cycle.observe(&s, &w);
        s.tick += 1;
        s.dragon_phase = None;
        s.entities[0].health = Some(170.);
        w.set(site.head, "air");
        w.set(site.foot, "air");
        cycle.observe(&s, &w);
        assert_eq!((cycle.pre, cycle.first, cycle.failures), (1, 0, 0));
        assert_eq!(cycle.status, Some("window_closed"));
        s.dragon_phase = Some(3);
        assert!(cycle.tick(&s, &w, &stage).is_none());
        assert!(!cycle.staging(&s));
    }

    #[test]
    fn delayed_unrelated_damage_cannot_verify_an_old_bed() {
        let (mut s, mut w, stage) = fixture();
        let mut cycle = place(&mut s, &mut w, &stage);
        assert!(cycle.tick(&s, &w, &stage).unwrap().use_click);
        let site = cycle.site.unwrap();
        s.tick += 9;
        s.entities[0].health = Some(170.);
        w.set(site.head, "air");
        w.set(site.foot, "air");
        cycle.observe(&s, &w);
        assert_eq!(cycle.status, Some("no_verified_hit"));
        assert_eq!((cycle.confirmed, cycle.damage), (0, 0.));
    }

    #[test]
    fn critical_post_hit_health_yields_to_conventional_recovery_permanently() {
        let (mut s, mut w, stage) = fixture();
        let mut cycle = place(&mut s, &mut w, &stage);
        assert!(cycle.tick(&s, &w, &stage).unwrap().use_click);
        let site = cycle.site.unwrap();
        s.tick += 1;
        s.health = 10.58;
        s.entities[0].health = Some(190.);
        w.set(site.head, "air");
        w.set(site.foot, "air");
        cycle.observe(&s, &w);
        assert!(cycle.tick(&s, &w, &stage).is_none());
        assert_eq!(cycle.status, Some("post_hit_unsafe"));
        assert_eq!((cycle.confirmed, cycle.failures), (1, 1));
        s.health = 20.;
        s.tick += 40;
        assert!(cycle.tick(&s, &w, &stage).is_none());
        assert!(!cycle.staging(&s));
        assert!(cycle.approach(&s, &w).is_none());
    }

    #[test]
    fn cycle_never_retries_an_unverified_blast_or_a_changed_bed() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 10;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!((c.uses, c.confirmed, c.failures), (1, 0, 1));
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        w.set(c.site.unwrap().head, "red_bed[facing=west,part=head]");
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.uses, 0);
    }

    #[test]
    fn cycle_rechecks_the_pick_trajectory_and_cover_before_use() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        let clean = s.clone();
        s.crosshair = None;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s = clean.clone();
        for e in &mut s.entities {
            e.vel = Vec3::new(1., 0., 0.);
        }
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s = clean.clone();
        s.entities[0].hostile = false;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s = clean.clone();
        s.health = 10.;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.uses, 0);
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        w.set(c.site.unwrap().foot.down(), "air");
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.uses, 0);
    }

    #[test]
    fn stocked_staging_circles_without_crystal_draws_then_times_out() {
        let (mut s, mut w, stage) = fixture();
        s.dragon_phase = Some(0);
        s.pos = Vec3::new(25.5, 64., 0.5);
        for x in 5..40 {
            for z in -15..=15 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        s.inventory[5] = Some(Item::new("bow", 1));
        s.inventory[6] = Some(Item::new("arrow", 64));
        s.entities.push(EntityInfo {
            kind: "minecraft:end_crystal".into(),
            id: 211,
            uuid: "211".into(),
            pos: Vec3::new(45.5, 78., 0.5),
            alive: true,
            ..Default::default()
        });
        let mut policy = Endgame::default();
        assert!(policy.cycle_tick(&s, &w, &stage).is_none());
        let plan = Json::obj().with("kind", "observe");
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(12));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(policy.shots.len(), 0);
        s.tick += 2401;
        policy.cycle_tick(&s, &w, &stage);
        assert_eq!(policy.cycle_report().s("status"), Some("landing_timeout"));
        assert_eq!(
            policy.arena(&s, &w, &plan).unwrap().0,
            "inventory.ensure_hotbar"
        );
    }

    #[test]
    fn approach_requires_a_dry_route_over_the_real_rim() {
        let (mut s, mut w, stage) = fixture();
        s.dragon_phase = Some(2);
        s.pos = Vec3::new(9.5, 64., 0.5);
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        let (tool, args) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(2));
        assert_eq!(args.i("y"), Some(64));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        s.integrated = false;
        assert!(c.approach(&s, &w).is_none());
        s.integrated = true;
        w.set(BlockPos::new(3, 64, 0), "end_stone");
        assert!(c.approach(&s, &w).is_none());
    }

    #[test]
    fn an_ample_kit_waits_for_landing_from_arrival_with_tracking_gaps() {
        let (mut s, w, stage) = fixture();
        let mut c = Cycle::default();
        s.pos = Vec3::new(99.5, 58., 0.5);
        s.inventory[2..8].fill(Some(Item::new("red_bed", 1)));
        s.inventory[8] = Some(Item::new("cooked_beef", 8));
        s.dragon_phase = None;
        c.tick(&s, &w, &stage);
        assert!(c.staging(&s));
        s.tick += 610;
        s.pos = Vec3::new(19.5, 65., 0.5);
        s.dragon_phase = Some(0);
        c.tick(&s, &w, &stage);
        assert_eq!(c.arrived, Some(s.tick));
        for elapsed in [1850, 700, 1200] {
            s.tick += elapsed;
            s.dragon_phase = None;
            c.observe(&s, &w);
            c.tick(&s, &w, &stage);
            assert!(c.staging(&s));
        }
        assert!(c.extended);
        s.tick += 1051;
        c.tick(&s, &w, &stage);
        assert!(!c.staging(&s));
        assert_eq!(c.status, Some("landing_timeout"));
    }

    #[test]
    fn a_blocked_head_forces_another_side_and_close_cover_before_placement() {
        let (mut s, mut w, stage) = fixture();
        // Natural podium with one side covered by the surrounding slope.
        w.set(BlockPos::new(4, 65, 0), "end_stone");
        w.set(BlockPos::new(0, 63, 2), "bedrock");
        w.set(BlockPos::new(0, 64, 3), "bedrock");
        s.pos = Vec3::new(0.5, 64., 2.5);
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        c.approach(&s, &w).unwrap();
        let site = c.site.unwrap();
        assert_eq!(site.facing, "south");
        let step = c.tick(&s, &w, &stage).unwrap();
        assert!(step.moving() && !step.use_click);
        s.health = 11.;
        assert!(!site.survivable(&s));
        s.pos.z += 0.19;
        assert!(site.survivable(&s));
    }

    #[test]
    fn resumed_orbit_avoids_the_last_injury_patch_without_permanent_blacklisting() {
        let (mut s, mut w, stage) = fixture();
        s.dragon_phase = Some(1);
        s.pos = Vec3::new(12.5, 64., 0.5);
        for x in -8..=20 {
            for z in -8..=20 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        let mut policy = Endgame::default();
        let hurt = BlockPos::new(12, 64, 8);
        policy.arena_hurt = Some((s.tick, hurt));
        s.tick += 1100;
        policy.cycle_tick(&s, &w, &stage);
        policy.sector = 1;
        let plan = Json::obj().with("kind", "observe");
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "game.get_state");
        assert!(args.get("x").is_none());
        assert_eq!(policy.sector, 2);
        s.tick += 1;
        policy.cycle_tick(&s, &w, &stage);
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("cycleOrbit"), Some(true));
        assert!(args.i("z").unwrap() < 0);
        s.tick += 500;
        policy.cycle_tick(&s, &w, &stage);
        policy.sector = 1;
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(hurt.x as i64));
        assert_eq!(args.i("z"), Some(hurt.z as i64));
        assert_eq!(args.b("cycleOrbit"), Some(true));
    }

    // The captured 11x11 podium, represented as just the three asymmetric
    // layers. Below them are two end-stone layers; above are four torches,
    // two more pillar blocks and air. No trial coordinates in route logic.
    fn podium() -> GridWorld {
        let mut w = GridWorld::flat();
        w.limit = 5;
        w.ground = 59;
        for x in -5..=5 {
            for z in -5..=5 {
                for y in 59..=60 {
                    w.set(BlockPos::new(x, y, z), "end_stone");
                }
            }
        }
        let layers = [
            [
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
                "SSSS###SSSS",
                "SSS#####SSS",
                "SSS#####SSS",
                "SSS#####SSS",
                "SSSS###SSSS",
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
            ],
            [
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
                "SSSS###SSSS",
                "SSS#...#SSS",
                "SS#.....#SS",
                "SS#..#..#SS",
                "SS#.....#SS",
                "SSS#...#SSS",
                "SSSS###SSSS",
                "SSSSSSSSSSS",
                "SSSSSSSSSSS",
            ],
            [
                ".......SSSS",
                ".......SSSS",
                "........SSS",
                "........SSS",
                ".........SS",
                ".....#...SS",
                ".........SS",
                "........SSS",
                "........SSS",
                "........SSS",
                "........SSS",
            ],
        ];
        for (i, rows) in layers.iter().enumerate() {
            for (z, row) in rows.iter().enumerate() {
                for (x, b) in row.bytes().enumerate() {
                    let id = match b {
                        b'#' => "bedrock",
                        b'S' => "end_stone",
                        _ => continue,
                    };
                    w.set(BlockPos::new(x as i32 - 5, 61 + i as i32, z as i32 - 5), id);
                }
            }
        }
        for y in 64..=65 {
            w.set(BlockPos::new(0, y, 0), "bedrock");
        }
        for (x, z) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            w.set(BlockPos::new(x, 64, z), "wall_torch");
        }
        w
    }

    fn pick(s: &mut Snapshot, w: &GridWorld, input: Controls) {
        let mut sim = crate::sim::Sim::new(w.clone(), s.pos);
        sim.yaw = input.yaw.unwrap();
        sim.pitch = input.pitch.unwrap();
        s.yaw = sim.yaw;
        s.pitch = sim.pitch;
        s.crosshair = sim.crosshair();
    }

    #[test]
    fn long_approach_does_not_spend_the_perch_window_on_the_asymmetric_podium() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let mut c = Cycle::default();
        s.tick = 822;
        s.dragon_phase = Some(2);
        s.pos = Vec3::new(0.5, 63., 5.5);
        c.tick(&s, &w, &stage);
        let (tool, args) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(
            (args.i("x"), args.i("y"), args.i("z")),
            (Some(0), Some(62), Some(2))
        );
        let site = c.site.unwrap();
        s.pos = Vec3::new(0.52686, 62., 2.699999988);
        s.tick += 90;
        let align = c.tick(&s, &w, &stage).unwrap();
        assert!(!align.use_click);
        pick(&mut s, &w, align);
        assert!(
            matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
        );
        s.tick = 1140;
        s.dragon_phase = Some(3);
        s.entities[0].pos = Vec3::new(-34., 83., 0.);
        s.entities[1].pos = Vec3::new(-35., 83., 0.);
        c.observe(&s, &w);
        s.tick = 1223;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        assert!(!c.done);
        // Actual phase 6 turn and phase 7 alignment, independently observed.
        s.tick = 1279;
        s.dragon_phase = Some(6);
        s.entities[0].pos = Vec3::new(1.965, 66.546, 0.188);
        s.entities[1].pos = Vec3::new(0.975, 66.636, 0.294);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 1;
        s.inventory[0] = None;
        w.set(site.foot, "red_bed[facing=south,part=foot]");
        w.set(site.head, "red_bed[facing=south,part=head]");
        c.observe(&s, &w);
        let align = c.tick(&s, &w, &stage).unwrap();
        pick(&mut s, &w, align);
        assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot));
        s.tick += 4;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick = 1349;
        s.dragon_phase = Some(7);
        s.entities[0].pos = Vec3::new(0.766, 65.079, 6.430);
        s.entities[1].pos = Vec3::new(0.668, 65.079, 5.434);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.uses, 1);
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.entities[0].health = Some(155.);
        s.entities[1].health = Some(155.);
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!(c.confirmed, 1);
        s.selected = 1;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 11;
        let again = c.tick(&s, &w, &stage).unwrap();
        assert!(!again.use_click);
        pick(&mut s, &w, again);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.confirmed, 1);
    }

    #[test]
    fn a_verified_burning_footprint_can_shift_only_to_an_intact_parallel_lane() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let original = c.site.unwrap();
        w.set(original.foot, "fire");
        w.set(original.head, "air");
        s.entities[0].health = Some(150.);
        s.tick += 1;
        c.observe(&s, &w);
        assert!(c.alternate(&s, &w, original).is_none());
        w.set(original.foot.down().offset(0, 0, 1), "bedrock");
        w.set(original.stand.down().offset(0, 0, 1), "bedrock");
        s.tick += 11;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        let to = c.site.unwrap();
        assert_eq!(to.stand, original.stand.offset(0, 0, 1));
        assert_eq!(c.shifts, 1);
        for _ in 0..5 {
            let input = c.tick(&s, &w, &stage).unwrap();
            assert!(!input.use_click && !input.attack_click && !input.attack_hold);
            let mut sim = crate::sim::Sim::new(w.clone(), s.pos);
            sim.apply(&input);
            s.pos = sim.pos;
            s.tick += 1;
            if c.sidestep.is_none() {
                break;
            }
        }
        assert_eq!(s.feet(), to.stand);
        assert!(c.sidestep.is_none());
        assert!(w.block(original.foot).unwrap().id == "fire");
        assert_eq!((c.confirmed, c.uses), (1, 1));
        assert!(c.alternate(&s, &w, original).is_none());
    }

    #[test]
    fn missing_dragon_tracking_cannot_extend_the_approach_deadline() {
        let (mut s, w, stage) = fixture();
        let mut c = Cycle::default();
        s.dragon_phase = Some(2);
        c.tick(&s, &w, &stage);
        s.tick += 1201;
        s.dragon_phase = None;
        c.tick(&s, &w, &stage);
        assert_eq!(c.status, Some("approach_timeout"));
        assert!(!c.staging(&s));
    }

    #[test]
    fn verified_hit_keeps_the_inner_tile_while_bucket_recovery_finishes() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        s.dragon_phase = Some(6);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let site = c.site.unwrap();
        w.set(site.foot, "air");
        w.set(site.head, "air");
        w.set(site.foot.offset(0, 0, -1), "fire");
        s.entities[0].health = Some(157.41583);
        s.entities[1].health = Some(157.41583);
        s.health = 14.748558;
        s.tick += 1;
        c.observe(&s, &w);
        s.inventory[6] = Some(Item::new("water_bucket", 1));
        s.air = 300;
        s.pos = Vec3::new(2.338, 64., 0.495);
        w.set(site.stand, "fire");
        let wait = c.tick(&s, &w, &stage).unwrap();
        assert_eq!(c.status, Some("extinguishing"));
        assert!(!wait.moving() && !wait.use_click);
        s.tick += 5;
        s.inventory[6] = Some(Item::new("bucket", 1));
        w.set(site.stand, "water[level=0]");
        s.in_water = true;
        let drain = c.tick(&s, &w, &stage).unwrap();
        assert!(!drain.moving() && !drain.use_click && !drain.jump && drain.select.is_none());
        assert_eq!(c.status, Some("draining"));
        s.eye_in_water = true;
        assert!(c.tick(&s, &w, &stage).is_none());
        s.eye_in_water = false;
        s.tick += 10;
        s.inventory[6] = Some(Item::new("water_bucket", 1));
        s.in_water = false;
        w.set(site.stand, "air");
        let reset = c.tick(&s, &w, &stage).unwrap();
        assert!(reset.forward > 0. && !reset.use_click);
        s.pos = Vec3::new(2.69, 64., 0.495);
        s.tick += 3;
        let select = c.tick(&s, &w, &stage).unwrap();
        assert_eq!(select.select, Some(1));
        assert_eq!((c.confirmed, c.uses, c.failures), (1, 1, 0));
        s.tick += 20;
        s.in_water = true;
        assert!(c.tick(&s, &w, &stage).is_none());
    }

    #[test]
    fn knockback_reset_is_one_supported_step_and_never_enters_a_cloud() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let site = c.site.unwrap();
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.entities[0].health = Some(157.);
        s.tick += 1;
        c.observe(&s, &w);
        let near = site.stand.offset(-1, 0, 0);
        s.pos = near.bottom_center();
        w.set(near.down(), "stone");
        assert!(c.tick(&s, &w, &stage).is_none());
        w.set(near.down(), "bedrock");
        s.vel = Vec3::new(-0.23, 0., 0.);
        assert!(!c.tick(&s, &w, &stage).unwrap().moving());
        s.vel = Vec3::ZERO;
        let back = c.tick(&s, &w, &stage).unwrap();
        assert!(back.forward > 0. && !back.jump && !back.use_click);
        s.entities.push(EntityInfo {
            kind: "minecraft:area_effect_cloud".into(),
            alive: true,
            pos: site.stand.center(),
            ..Default::default()
        });
        assert!(c.tick(&s, &w, &stage).is_none());
        s.entities.pop();
        w.set(site.stand, "fire");
        assert!(c.tick(&s, &w, &stage).is_none());
    }

    #[test]
    fn next_bed_can_be_placed_before_the_cooldown_but_use_waits() {
        let (mut s, mut w, stage) = fixture();
        let mut c = place(&mut s, &mut w, &stage);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let site = c.site.unwrap();
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.entities[0].health = Some(157.);
        s.tick += 1;
        c.observe(&s, &w);
        s.tick = c.use_tick + 4;
        let input = c.tick(&s, &w, &stage).unwrap();
        assert_eq!(input.select, Some(1));
        s.selected = 1;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot.down(),
            face: interact::UP,
        });
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.foot, "red_bed[facing=east,part=foot]");
        w.set(site.head, "red_bed[facing=east,part=head]");
        s.inventory[1] = None;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot,
            face: [-1, 0, 0],
        });
        s.tick += 1;
        c.observe(&s, &w);
        s.tick = c.use_tick + 10;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!((c.confirmed, c.uses, c.placed), (1, 2, 2));
    }

    #[test]
    fn short_iron_arrivals_prefer_pillar_cover_even_when_the_axial_site_is_closer() {
        for count in [1, 3] {
            let (mut s, _, stage) = fixture();
            let w = podium();
            s.pos = Vec3::new(0.5, 62., -1.7);
            for (n, part) in ["boots", "leggings", "chestplate", "helmet"].iter().enumerate() {
                s.inventory[36 + n] = Some(Item::new(&format!("iron_{part}"), 1));
            }
            s.inventory[0..9].fill(None);
            for i in 9..9 + count {
                s.inventory[i] = Some(Item::new("white_bed", 1));
            }
            let mut c = Cycle::default();
            c.tick(&s, &w, &stage);
            assert!(c.approach(&s, &w).is_some());
            assert!(c.site.unwrap().corner());
        }
    }

    #[test]
    fn blocked_pillar_never_routes_an_iron_survivor_to_the_exposed_outer_bed() {
        let (mut s, _, _) = fixture();
        let mut w = podium();
        s.pos = Vec3::new(0.5,62.,-1.7);
        for x in [-2,2] {
            for z in [-2,2] {
                w.set(BlockPos::new(x,63,z), "end_stone");
            }
        }
        let mut c = Cycle { uses:1, confirmed:1, ..Default::default() };
        let (outer, _) = c.approach_plan(&s, &w).unwrap();
        assert_eq!(outer.stand,s.feet());
        assert!(!outer.corner() && Cycle::safe_site(&s,&w,outer));
        c.site = Some(outer);
        for (n, part) in ["boots","leggings","chestplate","helmet"].iter().enumerate() {
            s.inventory[36+n] = Some(Item::new(&format!("iron_{part}"),1));
        }
        assert!(!Cycle::safe_site(&s,&w,outer));
        assert!(c.approach_plan(&s,&w).is_none());
        w.set(BlockPos::new(-2,63,2), "air");
        assert!(c.approach_plan(&s,&w).unwrap().0.corner());
    }

    #[test]
    fn six_bed_iron_kit_uses_pillar_cover_with_a_real_diagonal_pick() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        for i in 2..6 {
            s.inventory[i] = Some(Item::new("red_bed", 1));
        }
        for (n, part) in ["boots", "leggings", "chestplate", "helmet"]
            .iter()
            .enumerate()
        {
            s.inventory[36 + n] = Some(Item::new(&format!("iron_{part}"), 1));
        }
        s.pos = Vec3::new(1.5, 62., 0.5);
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        c.approach(&s, &w).unwrap();
        let site = c.site.unwrap();
        assert!(site.corner());
        assert_eq!(site.facing, "west");
        assert!(c.tick(&s, &w, &stage).unwrap().moving());
        s.pos = site.target();
        s.entities[0].pos = site.head.center().add(Vec3::new(0., 2., 0.));
        s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
        let align = c.tick(&s, &w, &stage).unwrap();
        assert!(!align.use_click);
        pick(&mut s, &w, align);
        assert!(
            matches!(s.crosshair, Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
        );
        assert!(wrap_degrees(s.yaw - 90.).abs() < 45.);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        s.inventory[0] = None;
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        s.tick += 1;
        c.observe(&s, &w);
        let align = c.tick(&s, &w, &stage).unwrap();
        pick(&mut s, &w, align);
        assert!(matches!(s.crosshair, Some(Crosshair::Block{pos,..}) if pos==site.foot));
        s.tick += 3;
        w.set(site.pillar().up(), "air");
        assert!(c.tick(&s, &w, &stage).is_none());
        w.set(site.pillar().up(), "bedrock");
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    }

    #[test]
    fn corner_cover_tolerates_alignment_error_on_all_eight_angles() {
        let (mut s, _, _) = fixture();
        let w = podium();
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for side in [-1, 1] {
                let foot = BlockPos::new(2 * (dx - dz * side), 63, 2 * (dz + dx * side));
                let site = Site {
                    stand: BlockPos::new(-dx, 62, -dz),
                    foot,
                    head: foot.offset(dx, 0, dz),
                    facing: "unused",
                };
                assert!(site.covered(&w));
                for step in 0..64 {
                    let t = (step % 32) as f64 * std::f64::consts::TAU / 32.;
                    s.pos = site
                        .target()
                        .add(Vec3::new(t.cos() * 0.038, 0., t.sin() * 0.038));
                    assert!(site.survivable(&s));
                    if step >= 32 {
                        s.pos = site.mirror_target().add(Vec3::new(
                            t.cos() * 0.033,
                            0.,
                            t.sin() * 0.033,
                        ));
                        assert!(site.survivable(&s));
                    }
                    let aim = site.aim(0.001);
                    let (yaw, pitch) = look_angles(s.eye(), aim);
                    pick(
                        &mut s,
                        &w,
                        Controls {
                            yaw: Some(yaw),
                            pitch: Some(pitch),
                            ..Controls::idle()
                        },
                    );
                    assert!(
                        matches!(s.crosshair, Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
                    );
                }
            }
        }
    }

    #[test]
    fn confirmed_double_hit_reuses_only_the_spent_corner_with_a_live_pick() {
        // Observed iron run: two hits, four beds left, the mirror blocked.
        let (mut s, _, stage) = fixture();
        let site = Site {
            stand: BlockPos::new(0, 62, -1),
            foot: BlockPos::new(2, 63, 2),
            head: BlockPos::new(2, 63, 3),
            facing: "south",
        };
        s.pos = Vec3::new(0.25797, 62., -0.92388);
        s.dragon_phase = Some(6);
        s.entities[0].pos = site.head.center().add(Vec3::new(0., 2., 0.));
        s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
        let mut w = podium();
        w.set(BlockPos::new(-2, 63, 2), "fire");
        w.set(site.foot, "fire");
        let mut c = Cycle {
            site: Some(site), spent: Some(site), uses: 2, confirmed: 2,
            use_tick: s.tick - 5, boss: Some(100), lab: true,
            ..Default::default()
        };
        assert!(c.reclaim_corner(&s, &w, site));
        c.confirmed = 1;
        assert!(!c.reclaim_corner(&s, &w, site));
        c.confirmed = 2;
        c.boss = Some(123);
        assert!(!c.reclaim_corner(&s, &w, site));
        c.boss = Some(100);
        w.set(site.head, "red_bed");
        assert!(!c.reclaim_corner(&s, &w, site));
        w.set(site.head, "fire");
        let align = c.tick(&s, &w, &stage).unwrap();
        assert!(!align.use_click);
        s.yaw = align.yaw.unwrap();
        s.pitch = align.pitch.unwrap();
        s.crosshair = Some(Crosshair::Block { pos: site.head, face: interact::UP });
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: [0, 0, -1] });
        s.pitch = 0.;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.pitch = align.pitch.unwrap();
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.corner_replacements, 1);
        assert_eq!(c.confirmed, 2);
        s.tick += 13;
        c.observe(&s, &w);
        assert_eq!(c.status, Some("lost_bed_receipt"));
    }

    #[test]
    fn closing_jaw_can_rearm_a_burning_corner_before_cooldown_but_never_pop_early() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(1, 62, 0),
            foot: BlockPos::new(-2, 63, 2),
            head: BlockPos::new(-3, 63, 2),
            facing: "west",
        };
        s.pos = site.target();
        s.tick = 2397;
        w.set(site.foot, "fire");
        let mut c = Cycle {
            lab: true, site: Some(site), spent: Some(site), uses: 1, confirmed: 1,
            pre: 1, use_tick: 2391, boss: Some(100), phase: Some(3),
            after: Some(180.), descent: Some(2094), ..Default::default()
        };
        for (i,e) in s.entities.iter_mut().enumerate() {
            e.pos = site.head.center().add(Vec3::new(2.8 + i as f64, 4., 1.1));
            e.vel = Vec3::new(-0.35, -0.10, -0.08);
            e.health = Some(180.);
        }
        assert!(!opportunity(&s, site, false));
        assert!(c.reclaim_corner(&s, &w, site));
        s.tick = c.use_tick + 3;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.shifts, 0);
        s.tick = c.use_tick + 6;
        assert!(c.alternate(&s, &w, site).is_some());
        let aim = c.tick(&s, &w, &stage).unwrap();
        assert!(!aim.use_click);
        s.pitch = aim.pitch.unwrap();
        s.yaw = aim.yaw.unwrap();
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: interact::UP });
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!((c.shifts, c.corner_replacements, c.uses), (0, 1, 1));
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        s.inventory[0] = None;
        s.tick += 1;
        c.observe(&s, &w);
        s.tick = c.use_tick + 11;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        for e in &mut s.entities {
            e.pos = e.pos.add(e.vel.scale(5.));
        }
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!((c.uses, c.confirmed), (2, 1));
    }

    #[test]
    fn return_forecast_rejects_transient_passes_and_tracking_loss() {
        let (mut s, _, _) = fixture();
        let site = Site {
            stand: BlockPos::new(1, 62, 0),
            foot: BlockPos::new(-2, 63, 2),
            head: BlockPos::new(-3, 63, 2),
            facing: "west",
        };
        let mut c = Cycle {
            pre: 1, confirmed: 1, boss: Some(100), use_tick: s.tick - 6,
            ..Default::default()
        };
        for (i, e) in s.entities.iter_mut().enumerate() {
            e.pos = site.head.center().add(Vec3::new(3. + i as f64, 4., 1.));
            e.vel = Vec3::new(-0.3, -0.1, -0.1);
        }
        assert!(c.closing_return(&s, site));
        for vel in [Vec3::ZERO, Vec3::new(0.3,-0.1,0.), Vec3::new(-1.5,-0.1,0.)] {
            for e in &mut s.entities { e.vel = vel; }
            assert!(!c.closing_return(&s, site));
        }
        for e in &mut s.entities { e.vel = Vec3::new(-0.3,-0.1,-0.1); }
        c.perched = true;
        assert!(!c.closing_return(&s, site));
        c.perched = false;
        c.boss = Some(103);
        assert!(!c.closing_return(&s, site));
        c.boss = Some(100);
        s.tick += 5;
        assert!(!c.closing_return(&s, site));
        s.tick -= 5;
        s.entities.pop();
        assert!(!c.closing_return(&s, site));
    }

    #[test]
    fn corner_fire_recovery_keeps_the_player_on_one_verified_tile() {
        let (mut s, _, _) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(1, 62, 0),
            foot: BlockPos::new(-2, 63, 2),
            head: BlockPos::new(-3, 63, 2),
            facing: "west",
        };
        s.pos = site.target();
        let mut c = Cycle {
            use_tick: s.tick,
            ..Default::default()
        };
        w.set(site.foot, "fire");
        assert!(c.alternate(&s, &w, site).is_none());
        c.spent = Some(site);
        let other = c.alternate(&s, &w, site).unwrap();
        assert_eq!(other.stand, site.stand);
        assert_eq!(other.head, BlockPos::new(-3, 63, -2));
        assert_eq!(other.target().block(), site.stand);
        w.set(other.head, "end_stone");
        assert!(c.alternate(&s, &w, site).is_none());
        w.set(other.head, "air");
        w.set(site.foot, "red_bed");
        assert!(c.alternate(&s, &w, site).is_none());
    }

    #[test]
    fn rotating_jaw_with_zero_packet_velocity_will_leave_before_a_settled_bed() {
        let (mut s, _, stage) = fixture();
        let w = podium();
        let site = Site {
            stand:BlockPos::new(0,62,-1), foot:BlockPos::new(2,63,2),
            head:BlockPos::new(2,63,3), facing:"south",
        };
        s.pos = site.target();
        s.dragon_phase = Some(6);
        let mut c = Cycle {
            lab:true, site:Some(site), staging_since:Some(2000),
            start:Some(2200), descent:Some(2300), ..Default::default()
        };
        // V138 observed positions three ticks apart. Instantaneous
        // velocities were both zero on the second packet.
        s.tick = 2481;
        s.entities[0].pos = Vec3::new(6.05765,65.21137,-1.29422);
        s.entities[1].pos = Vec3::new(5.13178,65.26675,-0.92045);
        c.observe(&s,&w);
        s.tick = 2484;
        s.entities[0].pos = Vec3::new(6.09899,65.23205,3.31416);
        s.entities[1].pos = Vec3::new(5.16426,65.28236,2.96242);
        c.observe(&s,&w);
        assert!(opportunity(&s,site,true));
        assert!(c.scan_misses(&s,site));
        let aim = c.tick(&s,&w,&stage).unwrap();
        pick(&mut s,&w,aim);
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        assert!(c.placing.is_none() && c.scan_vetoes > 0);
        s.tick += 4;
        c.observe(&s,&w);
        assert!(!c.scan_misses(&s,site));
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
    }

    #[test]
    fn spent_fire_during_perch_scan_preserves_a_checked_growl_turn() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let old = Site {
            stand:BlockPos::new(0,62,-1), foot:BlockPos::new(2,63,2),
            head:BlockPos::new(2,63,3), facing:"south",
        };
        // Supplied iron trial: the spent and mirrored pairs ignited on the first hit.
        w.set(old.foot,"fire");
        w.set(BlockPos::new(-2,63,3),"fire");
        s.pos = old.target();
        s.tick = 3210;
        s.dragon_phase = Some(6);
        s.entities[0].pos = Vec3::new(-4.4,65.2,5.1);
        s.entities[1].pos = Vec3::new(-3.7,65.2,4.4);
        let mut c = Cycle {
            lab:true, site:Some(old), spent:Some(old), uses:1, confirmed:1,
            boss:Some(100), use_tick:3202, staging_since:Some(2700),
            start:Some(2958), descent:Some(3027), ..Default::default()
        };
        c.observe(&s,&w);
        let idle = c.tick(&s,&w,&stage).unwrap();
        assert!(!idle.moving() && !idle.use_click && !c.done);
        assert_eq!(c.status,Some("watching_perch_turn"));
        w.set(old.head, "stone");
        assert!(!c.clear_spent_corner(&s,&w,old));
        w.set(old.head, "air");
        s.tick = 3263;
        assert!(!c.clear_spent_corner(&s,&w,old));
        s.tick = 3226;
        s.dragon_phase = Some(7);
        s.entities[0].pos = Vec3::new(-5.5,65.2,-3.2);
        s.entities[1].pos = Vec3::new(-4.7,65.2,-2.6);
        c.observe(&s,&w);
        assert!(c.tick(&s,&w,&stage).is_none());
        let (tool,args) = c.approach(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.b("allowBreak"),Some(false));
        assert_eq!(c.site.unwrap().stand,BlockPos::new(1,62,0));
        assert_eq!((c.turns,c.uses),(1,1));
    }

    #[test]
    fn first_perch_tracks_the_new_fixed_jaw_after_a_verified_corner_hit() {
        // Trial 17. A 43 HP hit just before the jaw rotated from west
        // to southeast. The original corner then faced away for 41 ticks.
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let old = Site {
            stand: BlockPos::new(1,62,0),
            foot: BlockPos::new(-2,63,2),
            head: BlockPos::new(-3,63,2),
            facing: "west",
        };
        s.pos = old.target();
        s.tick = 1718;
        s.dragon_phase = Some(7);
        s.entities[0].pos = Vec3::new(5.5,65.779,-4.3);
        s.entities[1].pos = Vec3::new(4.79,65.779,-3.60);
        s.entities[1].width = 3.;
        s.entities[1].height = 3.;
        for part in &mut s.entities { part.health = Some(159.); }
        let mut c = Cycle {
            lab: true, site: Some(old), spent: Some(old), uses: 1, confirmed: 1,
            boss: Some(100), use_tick: 1693, staging_since: Some(1200),
            start: Some(1400), descent: Some(1510), ..Default::default()
        };
        c.observe(&s, &w);
        assert!(!opportunity(&s,old,true));
        w.set(BlockPos::new(1,62,1),"fire");
        assert!(c.growl_turn(&s,&w,old).is_none());
        w.set(BlockPos::new(1,62,1),"air");
        s.tick += 11;
        assert!(c.growl_turn(&s,&w,old).is_none());
        c.drained_at = Some(s.tick - 2);
        assert!(c.growl_turn(&s,&w,old).is_some());
        s.tick += 6;
        c.drained_at = Some(s.tick - 1);
        assert!(c.growl_turn(&s,&w,old).is_none());
        c.drained_at = None;
        s.tick -= 17;
        assert!(c.tick(&s,&w,&stage).is_none());
        let (tool,args) = c.approach(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.b("allowSprint"),Some(false));
        let new = c.site.unwrap();
        assert_eq!(new.stand, BlockPos::new(0,62,1));
        assert!(opportunity(&s,new,false));
        assert_eq!((c.walks,c.turns,c.uses),(1,1,1));
        s.tick += 15;
        s.pos = new.target();
        s.crosshair = None;
        let aim = c.tick(&s,&w,&stage).unwrap();
        assert!(!aim.use_click);
        pick(&mut s,&w,aim);
        s.tick += 1;
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!(c.uses,1); // Placement still requires a new receipt.
    }

    #[test]
    fn clear_spent_lane_can_mirror_a_settled_jaw_without_a_blind_click() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let old = Site {
            stand: BlockPos::new(0,62,-1), foot: BlockPos::new(2,63,2),
            head: BlockPos::new(2,63,3), facing: "south",
        };
        s.pos = old.target();
        s.tick = 5381;
        s.dragon_phase = Some(7);
        s.entities[0].pos = Vec3::new(-4.4,65.2,5.1);
        s.entities[1].pos = Vec3::new(-3.7,65.2,4.4);
        let mut c = Cycle {
            lab:true, site:Some(old), spent:Some(old), uses:2, placed:2, confirmed:2,
            boss:Some(100), use_tick:5331, staging_since:Some(881),
            start:Some(5016), descent:Some(5093), growl_since:Some(5366),
            perched:true, first_perch:Some((5329,100)), ..Default::default()
        };
        assert!(!opportunity(&s,old,false));
        let other = c.growl_mirror(&s,&w,old).unwrap();
        assert_eq!(other.stand, old.stand);
        assert!(opportunity(&s,other,false));
        w.set(other.foot,"fire");
        assert!(c.growl_mirror(&s,&w,old).is_none());
        w.set(other.foot,"air");
        w.set(old.stand.offset(0,0,-1),"fire");
        assert!(c.growl_mirror(&s,&w,old).is_none());
        w.set(old.stand.offset(0,0,-1),"air");
        s.entities[0].vel.x = 0.2;
        assert!(c.growl_mirror(&s,&w,old).is_none());
        s.entities[0].vel.x = 0.;
        s.entities.push(EntityInfo {
            alive:true, kind:"minecraft:area_effect_cloud".into(),
            pos:s.pos, ..Default::default()
        });
        assert!(c.growl_mirror(&s,&w,old).is_none());
        s.entities.pop();
        s.tick += 4;
        assert!(c.growl_mirror(&s,&w,old).is_none());
        s.tick -= 4;
        let hold = c.tick(&s,&w,&stage).unwrap();
        assert!(!hold.use_click && !hold.moving());
        assert_eq!(c.site.unwrap().head,other.head);
        assert_eq!((c.uses,c.shifts,c.walks),(2,1,0));
        s.pos = other.mirror_target();
        s.tick += 10;
        s.crosshair = None;
        let aim = c.tick(&s,&w,&stage).unwrap();
        assert!(!aim.use_click);
        pick(&mut s,&w,aim);
        s.tick += 1;
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!((c.uses,c.confirmed,c.placed),(2,2,2));
    }

    #[test]
    fn verified_mirror_keeps_bucket_recovery_and_checks_the_whole_path() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(0, 62, 1),
            foot: BlockPos::new(-2, 63, -2),
            head: BlockPos::new(-2, 63, -3),
            facing: "north",
        };
        s.pos = site.target();
        s.tick = 1719;
        s.air = 300;
        s.inventory[6] = Some(Item::new("bucket", 1));
        let mut c = Cycle {
            site: Some(site),
            spent: Some(site),
            uses: 1,
            confirmed: 1,
            use_tick: 1712,
            lab: true,
            ..Default::default()
        };
        w.set(site.foot, "fire");
        assert!(!c.tick(&s, &w, &stage).unwrap().moving());
        let other = c.site.unwrap();
        assert_eq!(other.foot, BlockPos::new(2, 63, -2));
        let shift = c.tick(&s, &w, &stage).unwrap();
        assert!(shift.sneak && shift.moving() && !shift.use_click);
        s.tick = 1741;
        s.pos = Vec3::new(0.093, 62.035, 1.949);
        s.in_water = true;
        s.on_ground = false;
        w.set(site.stand, "water[level=0]");
        let wait = c.tick(&s, &w, &stage).unwrap();
        assert!(!wait.moving() && !wait.use_click && !wait.jump);
        assert_eq!(c.status, Some("draining"));
        s.tick = 1752;
        assert!(c.tick(&s, &w, &stage).is_some());
        s.in_water = false;
        s.on_ground = true;
        w.set(site.stand, "air");
        s.pos = other.mirror_target();
        w.set(BlockPos::new(-1, 62, 1), "fire");
        assert!(other.clear_shift(&w, s.pos, other.mirror_target()));
        assert!(!other.clear_shift(&w, s.pos, other.target()));
        w.set(BlockPos::new(0, 62, 2), "fire");
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("blocked_corner_shift"));
    }

    fn cap_fixture() -> (Cycle, Snapshot, GridWorld, Json) {
        let (mut s, _, stage) = fixture();
        let stage = stage.with("suppliedElevatedCycle", true);
        s.inventory[2..6].fill(Some(Item::new("red_bed", 1)));
        s.inventory[6] = Some(Item::new("cobblestone", 64));
        s.selected = 6;
        s.pos = Vec3::new(1.5, 62., 0.5);
        s.dragon_phase = Some(2);
        s.entities[0].pos = Vec3::new(25., 70., 0.);
        s.entities[1].pos = Vec3::new(26., 70., 0.);
        s.crosshair = None;
        let w = podium();
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        c.approach(&s, &w).unwrap();
        assert_eq!(c.site.unwrap().stand, s.feet());
        (c, s, w, stage)
    }

    #[test]
    fn trial_37_inbound_jaw_uses_only_a_confirmed_bed_with_a_clear_closing_lane() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(1,62,0), foot: BlockPos::new(-2,63,2),
            head: BlockPos::new(-3,63,2), facing: "west",
        };
        s.pos = Vec3::new(1.88899, 62., 0.27483);
        s.tick = 2271;
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: interact::UP });
        s.entities[0].pos = Vec3::new(-0.98063,67.48247,1.73605);
        s.entities[0].vel = Vec3::new(-0.63956,-0.07025,-0.493);
        s.entities[1].pos = Vec3::new(-0.06022,67.56942,1.35491);
        s.entities[1].vel = Vec3::new(-0.58307,-0.07382,-0.38748);
        let mut c = Cycle {
            lab: true, site: Some(site), start: Some(1994), descent: Some(2138),
            placing: Some(Placed {
                id: s.inventory[0].as_ref().unwrap().id.clone(), count: 2,
                tick: 2271, confirmed: None,
            }),
            ..Default::default()
        };
        s.inventory[0] = None;
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        assert!(!opportunity(&s,site,false));
        assert!(inbound_jaw(&s,&w,site));
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click, "missing receipt");
        s.tick = 2272;
        c.observe(&s,&w);
        s.tick = 2281;
        assert_eq!(c.placed,1);
        let clean = s.clone();
        s.entities[0].vel.x = 0.6;
        assert!(!inbound_jaw(&s,&w,site), "receding");
        s = clean.clone();
        for part in &mut s.entities { part.pos.y += 0.1; }
        assert!(!inbound_jaw(&s,&w,site), "outside the actual sphere");
        s = clean.clone();
        s.crosshair = None;
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        s = clean;
        w.set(site.head.up(), "end_stone");
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        w.set(site.head.up(), "air");
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!((c.uses,c.confirmed),(1,0));
        s.tick += 1;
        w.set(site.foot,"air");
        w.set(site.head,"air");
        c.observe(&s,&w);
        assert_eq!(c.confirmed,0, "lost blocks alone do not prove a hit");
        s.tick += 1;
        for part in &mut s.entities { part.health = Some(175.); }
        c.observe(&s,&w);
        assert_eq!((c.pre,c.confirmed),(1,1));
    }

    #[test]
    fn dragon15_departing_sweep_requires_a_receipted_bed_and_clear_neck_and_head() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(0, 62, 1),
            foot: BlockPos::new(-2, 63, -2),
            head: BlockPos::new(-2, 63, -3),
            facing: "north",
        };
        // Supplied cycle, observed sweep at tick 3015. The next sampled
        // head was already over six blocks away and settled opposite us.
        s.tick = 3009;
        s.pos = Vec3::new(0.70804, 62., 1.87968);
        s.entities[0].pos = Vec3::new(1.52924, 67.20415, -2.14563);
        s.entities[0].vel = Vec3::new(0.51064, -0.12041, 0.14966);
        s.entities[1].pos = Vec3::new(0.79262, 67.31122, -1.47786);
        s.entities[1].vel = Vec3::new(0.46007, -0.11961, 0.09979);
        s.entities[1].width = 3.;
        s.entities[1].height = 3.;
        for (i, kind) in ["boots", "leggings", "chestplate", "helmet"].iter().enumerate() {
            s.inventory[36 + i] = Some(Item::new(&format!("iron_{kind}"), 1));
        }
        let mut c = Cycle {
            lab: true,
            site: Some(site),
            start: Some(2348),
            descent: Some(2748),
            placing: Some(Placed {
                id: s.inventory[0].as_ref().unwrap().id.clone(),
                count: 2,
                tick: 3008,
                confirmed: None,
            }),
            ..Default::default()
        };
        s.inventory[0] = None;
        w.set(site.foot, "red_bed[facing=north,part=foot]");
        w.set(site.head, "red_bed[facing=north,part=head]");
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: interact::UP });
        assert!(!opportunity(&s, site, false));
        assert!(!inbound_jaw(&s, &w, site));
        assert!(departing_sweep(&s, &w, site));
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        c.observe(&s, &w);
        s.tick = 3015;
        for reason in ["ascending", "closing", "thin", "high", "hurt", "phase"] {
            let mut other = s.clone();
            match reason {
                "ascending" => other.entities[1].vel.y = 0.1,
                "closing" => other.entities[0].vel.x = -0.5,
                "thin" => other.entities[1].width = 1.,
                "high" => other.entities.iter_mut().for_each(|e| e.pos.y += 0.2),
                "hurt" => other.hurt_time = 1,
                _ => other.dragon_phase = Some(6),
            }
            assert!(!departing_sweep(&other, &w, site), "{reason}");
        }
        w.set(site.head.up(), "end_stone");
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.head.up(), "air");
        s.crosshair = None;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: interact::UP });
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!((c.uses, c.confirmed), (1, 0));
    }

    #[test]
    fn trailing_jaw_keeps_a_single_visible_point_in_range_through_the_click() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        let site = Site {
            stand: BlockPos::new(0,62,-1), foot: BlockPos::new(2,63,2),
            head: BlockPos::new(2,63,3), facing: "south",
        };
        // Supplied iron trial, first settled pick after the cap veto.
        s.tick = 5985;
        s.pos = Vec3::new(0.274187,62.,-0.921700);
        s.crosshair = Some(Crosshair::Block { pos: site.foot, face: interact::UP });
        s.entities[0].pos = Vec3::new(2.39218,66.80115,1.14308);
        s.entities[0].vel = Vec3::new(0.64517,-0.06387,-0.48879);
        s.entities[1].pos = Vec3::new(1.47155,66.88523,0.76184);
        s.entities[1].vel = Vec3::new(0.58866,-0.06785,-0.38328);
        let mut c = Cycle {
            lab:true, site:Some(site), start:Some(5281), descent:Some(5704),
            placing:Some(Placed { id:s.inventory[0].as_ref().unwrap().id.clone(),
                count:2, tick:5981, confirmed:Some(5982) }),
            ..Default::default()
        };
        s.inventory[0] = None;
        w.set(site.foot,"red_bed[facing=south,part=foot]");
        w.set(site.head,"red_bed[facing=south,part=head]");
        assert!(!opportunity(&s,site,false));
        assert!(inbound_jaw(&s,&w,site));
        s.entities[0].vel.z -= 0.5;
        assert!(!inbound_jaw(&s,&w,site));
        s.entities[0].vel.z += 0.5;
        w.set(site.head.up(),"end_stone");
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        w.set(site.head.up(),"air");
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!((c.uses,c.confirmed),(1,0));
    }

    #[test]
    fn high_pass_does_not_commit_a_corner_bed_before_the_head_can_descend() {
        // Trial 19 at tick 2790. Even a well-aimed five-tick projection
        // enters the placement sphere too high for the upcoming use.
        let (_, mut s, _, _) = cap_fixture();
        let site = Site {
            stand: BlockPos::new(1,62,0), foot: BlockPos::new(-2,63,2),
            head: BlockPos::new(-3,63,2), facing: "west",
        };
        s.dragon_phase = Some(3);
        s.entities[0].pos = Vec3::new(-0.064,69.291,-1.903);
        s.entities[0].vel = Vec3::new(-0.300,-0.116,0.486);
        s.entities[1].pos = Vec3::new(0.914,69.414,-1.738);
        s.entities[1].vel = Vec3::new(-0.281,-0.119,0.406);
        let head = &s.entities[0];
        assert!(head.pos.add(head.vel.scale(5.)).distance(site.head.center()) < 6.);
        assert!(!opportunity(&s,site,true));
        for p in &mut s.entities { p.pos.y -= 1.5; }
        assert!(opportunity(&s,site,true));
        s.dragon_phase = Some(7);
        for p in &mut s.entities { p.vel = Vec3::ZERO; }
        assert!(!opportunity(&s,site,true));
    }

    #[test]
    fn only_a_clear_opposite_cap_may_use_the_longer_prelanding_turn() {
        let (mut c, mut s, mut w, stage) = cap_fixture();
        let old = c.site.unwrap();
        let far = BlockPos::new(-1,62,0);
        s.entities.push(EntityInfo {
            kind: "minecraft:enderman".into(), id: 202, alive: true,
            pos: Vec3::new(-10.8,66.5,0.5), ..Default::default()
        });
        assert_eq!(c.lift_site(&s, &w, old).err(), Some("near_enderman"));
        // This captured podium has end stone at both eastern bed heads.
        // Preserve that negative control before modeling a clear east rim.
        assert!(c.adjacent_corner(&s, &w, old, true).is_none());
        w.set(BlockPos::new(3,63,-2), "air");
        s.dragon_phase = Some(7);
        assert!(c.adjacent_corner(&s, &w, old, true).is_none());
        s.dragon_phase = Some(2);
        for z in [-1, 1] { w.set(BlockPos::new(0,62,z), "fire"); }
        assert!(c.adjacent_corner(&s, &w, old, true).is_none());
        for z in [-1, 1] { w.set(BlockPos::new(0,62,z), "air"); }
        let (new, _) = c.adjacent_corner(&s, &w, old, true).unwrap();
        assert_eq!(new.stand, far);
        assert!(c.tick(&s, &w, &stage).is_none());
        let (tool, args) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowSprint"), Some(false));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(c.site.unwrap().stand, far);
        assert!(c.lift_turn);
        s.pos = far.bottom_center();
        s.entities.last_mut().unwrap().pos.x = -7.;
        s.tick += 18;
        c.tick(&s, &w, &stage);
        assert!(!c.lift.active());
        assert_eq!(c.lift.report().i("blockedCapDirections"), Some(4));
    }

    #[test]
    fn high_descent_rechecks_a_transient_cap_veto_without_delaying_ground_work() {
        for fault in ["clear", "occupied", "late", "low", "fast", "missing", "ground", "damage"] {
            let (mut c, mut s, mut w, stage) = cap_fixture();
            let old = c.site.unwrap();
            s.dragon_phase = Some(3);
            s.tick += 1;
            s.entities.push(EntityInfo {
                kind: "minecraft:enderman".into(), id: 202, alive: true,
                pos: Vec3::new(7.33,64.,2.33), ..Default::default()
            });
            c.tick(&s,&w,&stage);
            assert!(c.lift.bystander_nearby());
            assert_eq!(c.lift.report().i("blockedCapDirections"),Some(4));
            assert!(c.turn_step.is_none());
            if fault != "occupied" { s.entities.pop(); }
            // The supplied iron trial at descent +61. A second close
            // approach should remain possible only on observed clearance.
            s.tick += if fault == "late" { 65 } else { 61 };
            for (i,e) in s.entities.iter_mut().take(2).enumerate() {
                e.pos = Vec3::new(-0.7-i as f64,105.7,0.4);
                e.vel = Vec3::new(1.07,-0.16,0.03);
            }
            match fault {
                "low" => for e in &mut s.entities { e.pos.y=86.; },
                "fast" => s.entities[0].vel.y=-0.35,
                "missing" => { s.entities.pop(); }
                "ground" => w.set(old.stand.offset(0,5,0),"end_stone"),
                "damage" => s.hurt_time=4,
                _ => {}
            }
            c.tick(&s,&w,&stage);
            assert_eq!(c.lift.active(),fault=="clear","{fault}");
            assert_eq!((c.uses,c.confirmed),(0,0));
            if fault!="clear" { assert_eq!(c.site.unwrap().stand,old.stand); }
        }
    }

    #[test]
    fn early_descent_turn_leaves_time_for_arrival_and_rechecks_the_cap() {
        for age in [34,41] {
            let (mut c,mut s,w,stage)=cap_fixture();
            s.dragon_phase=Some(3);
            c.descent=Some(s.tick);
            s.tick+=age;
            for e in &mut s.entities { e.pos.y=109.; e.vel.y=-0.12; }
            s.entities.push(EntityInfo {
                kind:"minecraft:enderman".into(), id:202, alive:true,
                pos:Vec3::new(0.5,66.5,12.3), ..Default::default()
            });
            c.tick(&s,&w,&stage);
            if age==41 { assert!(c.turn_step.is_none()); continue; }
            assert!(c.turn_step.is_some());
            let (tool,args)=c.approach(&s,&w).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.b("allowSprint"),Some(false));
            assert!(c.lift_turn && !c.lift.active());
            assert_eq!(c.site.unwrap().stand,BlockPos::new(0,62,1));
            s.pos=c.site.unwrap().stand.bottom_center();
            s.tick+=16;
            s.entities.last_mut().unwrap().pos.z=9.;
            c.tick(&s,&w,&stage);
            assert!(!c.lift.active() && c.turn_step.is_none());
        }
    }

    #[test]
    fn a_new_bystander_can_prompt_one_checked_lift_turn_without_relaxing_clearance() {
        let (mut c, mut s, w, stage) = cap_fixture();
        s.entities.push(EntityInfo {
            kind: "minecraft:enderman".into(), id: 202, alive: true,
            pos: Vec3::new(0.5,66.5,12.3), ..Default::default()
        });
        let old = c.site.unwrap();
        assert_eq!(c.lift_site(&s,&w,old).err(), Some("near_enderman"));
        assert!(c.tick(&s,&w,&stage).is_none());
        let (tool,args) = c.approach(&s,&w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!(c.lift_turn && !c.lift.active());
        assert_eq!(args.b("allowSprint"), Some(false));
        let new = c.site.unwrap();
        assert_eq!(new.stand, BlockPos::new(0,62,1));
        assert!(c.lift_site(&s,&w,new).is_ok());
        s.pos = new.stand.bottom_center();
        s.tick += 16;
        c.tick(&s,&w,&stage);
        assert!(c.lift.active());
    }

    #[test]
    fn hostile_approach_during_placement_latency_defers_the_click_and_reports_why() {
        let (mut s, w, stage) = fixture();
        let mut c = Cycle::default();
        c.tick(&s,&w,&stage);
        c.approach(&s,&w).unwrap();
        s.entities.push(EntityInfo {
            kind: "minecraft:enderman".into(), id: 201, alive: true, hostile: true,
            pos: s.pos.add(Vec3::new(10.,0.,0.)), vel: Vec3::new(-0.3,0.,0.), ..Default::default()
        });
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        assert!(c.placing.is_none());
        assert_eq!(c.report().s("lastHazard"),Some("hostile_enderman"));
        assert_eq!(c.status,Some("waiting_for_clearance"));
        s.entities[2].vel = Vec3::new(0.3,0.,0.);
        s.tick += 1;
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        s.entities[2].pos = s.pos;
        c.tick(&s,&w,&stage);
        s.entities[2].kind = "minecraft:area_effect_cloud".into();
        s.tick += 1;
        c.tick(&s,&w,&stage);
        assert_eq!(c.report().s("firstBedHazard"),Some("hostile_enderman"));
        assert_eq!(c.report().s("lastHazard"),Some("area_effect_cloud"));
    }

    #[test]
    fn small_corner_pulses_settle_from_both_sides_of_the_observed_oscillation() {
        for start in [Vec3::new(0.687, 62., 1.790), Vec3::new(0.758, 62., 1.973)] {
            let (mut c, mut s, w, stage) = cap_fixture();
            let site = Site {
                stand: BlockPos::new(0, 62, 1),
                foot: BlockPos::new(-2, 63, -2),
                head: BlockPos::new(-2, 63, -3),
                facing: "north",
            };
            c.site = Some(site);
            s.pos = start;
            s.selected = 0;
            s.entities.push(EntityInfo {
                kind: "minecraft:enderman".into(),
                alive: true,
                pos: Vec3::new(7.33, 64., 2.33),
                ..Default::default()
            });
            let mut sim = crate::sim::Sim::new(w.clone(), s.pos);
            for _ in 0..12 {
                let mut input = c.tick(&s, &w, &stage).unwrap();
                assert!(!input.use_click && !input.jump);
                if c.status == Some("tracking") {
                    pick(&mut s, &w, input);
                    break;
                }
                // Reproduce a client which uses the previous pose for
                // speed. A combined first keypress would go 0.216 blocks.
                let sneak = input.sneak;
                input.sneak = s.sneaking;
                sim.apply(&input);
                s.sneaking = sneak;
                s.pos = sim.pos;
                s.tick += 1;
            }
            assert_eq!(c.status, Some("tracking"));
            assert!(
                matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down())
            );
            assert!(site.survivable(&s) && c.centers <= 2);
            assert_eq!(c.lift.report().s("lastRejection"), Some("near_enderman"));
            assert_eq!(c.lift.report().s("lastBlockingKind"), Some(s.entities.last().unwrap().kind.as_str()));
            assert!(!c.lift.active());
            s.entities.pop();
            s.tick += 1;
            c.tick(&s, &w, &stage);
            assert!(c.lift.active());
        }
    }

    #[test]
    fn supplied_lift_approaches_a_clear_side_without_relaxing_the_exit_check() {
        let (mut c, s, mut w, stage) = cap_fixture();
        let first = c.site.unwrap();
        w.set(first.stand.offset(0, 5, 0), "end_stone");
        assert_eq!(c.lift_site(&s, &w, first).err(), Some("setup_geometry"));
        let (tool, _) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        let alternative = c.site.unwrap();
        assert_ne!(alternative.stand, first.stand);
        assert!(c.lift_site(&s, &w, alternative).is_ok());
        let mut arrived = s.clone();
        arrived.pos = alternative.stand.bottom_center();
        w.set(
            alternative
                .stand
                .offset(alternative.stand.x, 0, alternative.stand.z),
            "fire",
        );
        c.tick(&arrived, &w, &stage);
        assert!(!c.lift.active());
        assert_eq!(c.lift.report().s("failure"), Some("setup_geometry"));
    }

    #[test]
    fn fresh_solo_credits_can_use_the_cap_but_a_short_kit_or_lab_override_cannot() {
        for cause in ["ready", "short", "blocks", "no_place", "no_beds", "lab", "flag", "player"] {
            let (_, mut s, w, _) = cap_fixture();
            let mut c = Cycle::default();
            let mut stage = Json::obj().with("goal", "credits").with("freshWorld", true);
            s.fleet_lab = false;
            s.inventory[5] = None;
            match cause {
                "short" => s.inventory[4] = None,
                "blocks" => s.inventory[6] = Some(Item::new("cobblestone", 1)),
                "no_place" => stage.set("allowPlace", false),
                "no_beds" => stage.set("endBeds", false),
                "lab" => s.fleet_lab = true,
                "flag" => stage.set("suppliedElevatedCycle", true),
                "player" => s.entities.push(EntityInfo { is_player: true, ..Default::default() }),
                _ => {}
            }
            c.tick(&s, &w, &stage);
            c.approach(&s, &w);
            c.tick(&s, &w, &stage);
            assert_eq!(c.lift.active(), cause == "ready", "{cause}");
            if cause == "ready" {
                s.inventory[4] = None;
                s.tick += 1;
                c.tick(&s, &w, &stage);
                assert!(c.lift_requested);
                stage.set("endBeds", false);
                assert!(c.tick(&s, &w, &stage).is_none());
                assert_eq!(c.status, Some("permission_lost"));
            }
        }
    }

    #[test]
    fn elevated_route_requires_explicit_lab_permission_clearance_and_a_safe_exit() {
        for cause in 0..6 {
            let (mut c, mut s, mut w, mut stage) = cap_fixture();
            let old = c.site.unwrap();
            match cause {
                0 => stage = stage.with("suppliedElevatedCycle", false),
                1 => {
                    stage = stage
                        .with("suppliedBedCycle", false)
                        .with("freshWorld", true)
                }
                2 => s.fleet_lab = false,
                3 => w.set(s.feet().offset(0, 5, 0), "stone"),
                4 => w.set(BlockPos::new(2, 62, 0), "fire"),
                _ => s.inventory[6] = None,
            }
            let input = c.tick(&s, &w, &stage);
            assert!(!c.lift.active());
            assert_eq!(old.foot, c.site.unwrap().foot);
            assert!(input.is_none_or(|v| !v.jump && !v.use_click));
        }
    }

    #[test]
    fn cap_alignment_settles_after_landing_before_a_second_vertical_jump() {
        // V143 bounced across centre five times at this lateral speed.
        for sign in [-1., 1.] {
            let (mut c, mut s, mut w, stage) = cap_fixture();
            let base = s.feet();
            let aim = c.tick(&s, &w, &stage).unwrap();
            pick(&mut s, &w, aim);
            assert!(c.tick(&s, &w, &stage).unwrap().jump);
            s.pos.y += 1.17;
            s.on_ground = false;
            s.tick += 5;
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
            w.set(base, "cobblestone");
            s.inventory[6] = Some(Item::new("cobblestone", 63));
            s.on_ground = true;
            s.crosshair = None;
            s.tick += 5;
            let center = base.up().bottom_center();
            s.pos = center.add(Vec3::new(0.117 * sign, 0., -0.129 * sign));
            s.vel = Vec3::new(0.004 * sign, -0.078, -0.004 * sign);
            let coast = c.tick(&s, &w, &stage).unwrap();
            assert!(!coast.moving() && !coast.jump && !coast.use_click);
            s.vel = Vec3::ZERO;
            s.tick += 1;
            let prime = c.tick(&s, &w, &stage).unwrap();
            assert!(prime.sneak && prime.forward == 0. && !prime.jump);
            if sign > 0. {
                // Unobserved pose and one skipped tick on the native client.
                s.tick += 2;
                let retry = c.tick(&s, &w, &stage).unwrap();
                assert!(retry.sneak && retry.forward == 0. && !retry.jump);
            } else {
                s.sneaking = true;
            }
            s.tick += 1;
            let pulse = c.tick(&s, &w, &stage).unwrap();
            assert!(pulse.sneak && pulse.forward > 0. && !pulse.jump);
            let toward = crate::geom::view_vector(pulse.yaw.unwrap(), 0.);
            s.pos = s.pos.add(toward.scale(0.09));
            s.vel = toward.scale(0.012);
            s.sneaking = false;
            s.crosshair = Some(Crosshair::Block {
                pos: base,
                face: interact::UP,
            });
            s.tick += 1;
            assert!(!c.tick(&s, &w, &stage).unwrap().jump);
            s.vel = Vec3::ZERO;
            s.tick += 1;
            assert!(c.tick(&s, &w, &stage).unwrap().jump);
            s.on_ground = false;
            s.pos.y += 1.17;
            s.tick += 5;
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        }
    }

    #[test]
    fn elevated_support_needs_real_inventory_and_block_receipts() {
        let (mut c, mut s, mut w, stage) = cap_fixture();
        let p = s.feet();
        let align = c.tick(&s, &w, &stage).unwrap();
        assert!(c.lift.active());
        pick(&mut s, &w, align);
        assert!(c.tick(&s, &w, &stage).unwrap().jump);
        s.pos.y += 1.17;
        s.on_ground = false;
        s.tick += 5;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(p, "cobblestone");
        s.tick += 2;
        let pending = c.tick(&s, &w, &stage).unwrap();
        assert!(!pending.jump && !pending.use_click);
        s.tick += 8;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(!c.lift.active() && c.site.is_none());
        assert_eq!(c.status, Some("corner_fallback"));
        s.pos.y = 63.;
        s.on_ground = true;
        assert!(c.approach(&s, &w).is_some());
        assert_ne!(c.site.unwrap().stand, p);
    }

    fn raised_ready() -> (Cycle, Snapshot, GridWorld, Json) {
        let (mut c, mut s, mut w, stage) = cap_fixture();
        for step in 0..2 {
            let p = s.feet();
            let align = c.tick(&s, &w, &stage).unwrap();
            pick(&mut s, &w, align);
            assert!(c.tick(&s, &w, &stage).unwrap().jump);
            s.pos.y += 1.17;
            s.on_ground = false;
            s.tick += 5;
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
            w.set(p, "cobblestone");
            s.inventory[6] = Some(Item::new("cobblestone", 63 - step));
            s.pos.y = p.y as f64 + 1.;
            s.on_ground = true;
            s.tick += 5;
            s.crosshair = None;
        }
        s.selected = 0;
        s.dragon_phase = Some(3);
        let site = c.site.unwrap();
        assert_eq!(site.foot, BlockPos::new(0, 66, 0));
        assert!(site.survivable(&s));
        s.entities[0].pos = site.head.center().add(Vec3::new(0., 3., 0.));
        s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
        (c, s, w, stage)
    }

    #[test]
    fn stale_ground_and_three_failed_picks_never_queue_an_extra_jump() {
        let (mut c, mut s, w, stage) = raised_ready();
        for n in 0..3 {
            assert!(c.tick(&s, &w, &stage).unwrap().jump);
            s.tick += 1;
            assert!(!c.tick(&s, &w, &stage).unwrap().jump);
            s.on_ground = false;
            s.pos.y = 65.17;
            s.tick += 4;
            let missed = c.tick(&s, &w, &stage).unwrap();
            assert!(!missed.use_click);
            assert_eq!(c.lift.report().s("lastRejection"), Some("top_pick"));
            s.on_ground = true;
            s.pos.y = 64.;
            s.tick += 7;
            assert!(!c.tick(&s, &w, &stage).unwrap().jump);
            assert_eq!(c.lift.report().i("missed"), Some(n + 1));
            s.tick += 1;
        }
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("corner_fallback"));
    }

    #[test]
    fn rebound_at_apex_permits_placement_only_with_the_same_clear_pass() {
        let (mut c, mut s, w, stage) = raised_ready();
        let site = c.site.unwrap();
        let launch = c.tick(&s, &w, &stage).unwrap();
        assert!(launch.jump);
        s.on_ground = false;
        s.pos.y = 65.18;
        s.tick += 5;
        pick(&mut s, &w, launch);
        for (k, e) in s.entities.iter_mut().enumerate() {
            e.pos = site.head.center().add(Vec3::new(0., 6.27 + k as f64, 0.));
            e.vel = Vec3::new(0., 0.48, 0.);
        }
        s.entities[0].id += 10;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.lift.report().s("lastRejection"), Some("lost_pass"));
        s.entities[0].id -= 10;
        s.entities.push(EntityInfo {
            kind: "minecraft:ender_dragon".into(),
            pos: site.foot.center(),
            alive: true,
            ..Default::default()
        });
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.lift.report().s("lastRejection"), Some("occupied"));
        s.entities.pop();
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.uses, 0);
    }

    fn raised_placed() -> (Cycle, Snapshot, GridWorld, Json) {
        let (mut c, mut s, mut w, stage) = raised_ready();
        let site = c.site.unwrap();
        let launch = c.tick(&s, &w, &stage).unwrap();
        assert!(launch.jump && !launch.use_click);
        s.pos.y += 1.17;
        s.on_ground = false;
        s.tick += 5;
        let align = c.tick(&s, &w, &stage).unwrap();
        assert!(!align.use_click);
        pick(&mut s, &w, align);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        s.inventory[0] = None;
        s.tick += 1;
        c.observe(&s, &w);
        s.tick += 3;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot,
            face: interact::UP,
        });
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.pos.y = 64.;
        s.on_ground = true;
        s.crosshair = None;
        let align = c.tick(&s, &w, &stage).unwrap();
        pick(&mut s, &w, align);
        assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot));
        (c, s, w, stage)
    }

    #[test]
    fn a_displaced_live_cap_must_clear_on_two_ticks_before_corner_recovery() {
        let (mut c, mut s, mut w, stage) = raised_placed();
        let site = c.site.unwrap();
        s.pos = Vec3::new(-1.5,62.,0.5);
        s.tick += 1;
        c.observe(&s, &w);
        assert!(c.awaiting_cap_loss());
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        assert!(c.approach(&s, &w).is_none());
        w.set(site.foot, "air");
        s.tick += 4;
        c.observe(&s, &w);
        assert!(c.awaiting_cap_loss());
        w.set(site.head, "air");
        s.tick += 3;
        c.observe(&s, &w);
        c.observe(&s, &w);
        assert!(c.awaiting_cap_loss());
        s.tick += 1;
        s.dragon_phase = Some(6);
        s.hurt_time = 2;
        c.observe(&s, &w);
        assert!(c.lift.lost_cap() && !c.done && c.placing.is_none());
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.approach(&s, &w).is_none());
        s.tick += 2;
        s.hurt_time = 0;
        c.tick(&s, &w, &stage);
        assert!(c.approach(&s, &w).is_some());
        assert!(c.site.is_some_and(Site::corner));
        assert_eq!((c.placed, c.uses, c.confirmed, c.damage), (1, 0, 0, 0.));
    }

    #[test]
    fn partial_wing_knockback_checks_two_empty_receipts_before_corner_recovery() {
        for offset in [0.12,0.47] {
            let (mut c,mut s,mut w,stage)=raised_placed();
            let site=c.site.unwrap();
            s.tick+=1;
            s.pos.x+=offset;
            s.damage_taken=2.5;
            s.hurt_time=10;
            s.vel=Vec3::new(0.18,-0.12,0.);
            c.observe(&s,&w);
            assert!(c.awaiting_cap_loss());
            let action=c.tick(&s,&w,&stage).unwrap();
            assert!(!action.use_click && !action.jump && action.forward==0.);
            assert!(c.approach(&s,&w).is_none());
            s.tick+=8;
            s.pos=Vec3::new(2.68,62.,0.52);
            s.damage_taken=0.;
            s.hurt_time=2;
            s.vel=Vec3::ZERO;
            c.observe(&s,&w);
            assert!(c.awaiting_cap_loss());
            for cell in [site.foot,site.head] { w.set(cell,"air"); }
            s.tick+=1;
            c.observe(&s,&w);
            c.observe(&s,&w);
            assert!(c.awaiting_cap_loss());
            s.tick+=1;
            c.observe(&s,&w);
            assert!(c.lift.lost_cap() && !c.done && c.placing.is_none());
            assert_eq!((c.placed,c.uses,c.confirmed,c.damage),(1,0,0,0.));
        }
    }

    #[test]
    fn a_displaced_live_cap_times_out_and_yields_to_breath() {
        let (mut c, mut s, w, stage) = raised_placed();
        s.pos = Vec3::new(-1.5,62.,0.5);
        s.entities.push(EntityInfo {
            kind: "minecraft:area_effect_cloud".into(), alive: true, pos: s.pos,
            ..Default::default()
        });
        s.tick += 1;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        s.tick += 25;
        c.observe(&s, &w);
        assert!(c.done && c.status == Some("elevated_interrupted"));
        assert_eq!(c.uses, 0);
    }

    fn raised_first_use() -> (Cycle, Snapshot, GridWorld, Json) {
        let (mut c, s, w, stage) = raised_placed();
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!((c.placed, c.uses), (1, 1));
        (c, s, w, stage)
    }

    #[test]
    fn a_descending_wing_can_advance_only_a_verified_opening_hit() {
        for case in ["sweep","ascending","out_of_lane","outbound","blocked","followup","no_pick"] {
            let (mut c, mut s, mut w, stage) = raised_placed();
            // V140 tick 4741, north stand rotated to the east. The next
            // sweep knocked the player off seven ticks after this sample.
            let turn = |x:f64,y:f64,z:f64| Vec3::new(1.-z,y,x);
            s.entities[0].pos = turn(2.56107,68.88598,-1.44891);
            s.entities[0].vel = Vec3::new(-0.51449,-0.12037,0.61873);
            s.entities[1].pos = turn(1.65428,69.01267,-1.04685);
            s.entities[1].vel = Vec3::new(-0.41311,-0.12338,0.56198);
            s.entities.push(EntityInfo {
                id:s.entities[0].id+6, kind:"minecraft:ender_dragon".into(),
                alive:true, width:4., height:2., pos:turn(-1.50911,71.09977,5.27824),
                vel:Vec3::new(-0.11168,-0.11631,-0.211), ..Default::default()
            });
            match case {
                "ascending" => s.entities.last_mut().unwrap().vel.y = 0.12,
                "out_of_lane" => s.entities.last_mut().unwrap().pos.x -= 2.,
                "outbound" => s.entities[0].vel.x *= -1.,
                "blocked" => w.set(c.site.unwrap().head.up(), "end_stone"),
                "followup" => { c.confirmed = 1; c.uses = 1; },
                "no_pick" => s.crosshair = None,
                _ => {}
            }
            let action = c.tick(&s,&w,&stage).unwrap();
            assert_eq!(action.use_click,case=="sweep","{case}");
            assert_eq!(c.lift.report().b("earlySweepUse"),Some(case=="sweep"));
        }
    }

    #[test]
    fn verified_overhead_opening_requires_both_parts_and_clear_covered_click() {
        for case in ["clear","hurt","ascending","fast","diverging","off_axis","late",
                     "changed_hp","blocked","no_pick","sneaking","followup","airborne"] {
            let (mut c,mut s,mut w,stage)=raised_placed();
            // v153 tick 5133 rotated from the south to the east stand.
            let center=c.site.unwrap().head.center();
            s.entities[0].pos=center.add(Vec3::new(-0.21374,3.67149,0.87948));
            s.entities[0].vel=Vec3::new(-0.57464,-0.10403,-0.52818);
            s.entities[1].pos=center.add(Vec3::new(0.72081,3.79304,0.54518));
            s.entities[1].vel=Vec3::new(-0.52258,-0.10808,-0.41950);
            match case {
                "hurt"=>s.hurt_time=1,
                "ascending"=>s.entities[1].vel.y=0.1,
                "fast"=>s.entities[0].vel.x=-1.2,
                "diverging"=>s.entities[1].vel.x=0.4,
                "off_axis"=>for e in &mut s.entities {e.pos.z+=0.25;},
                "late"=>s.dragon_phase=Some(6),
                "changed_hp"=>s.entities[1].health=Some(199.),
                "blocked"=>w.set(c.site.unwrap().head.up(),"end_stone"),
                "no_pick"=>s.crosshair=None,
                "sneaking"=>s.sneaking=true,
                "followup"=>{c.uses=1;c.confirmed=1;}
                "airborne"=>s.on_ground=false,
                _=>{}
            }
            let action=c.tick(&s,&w,&stage).unwrap();
            assert_eq!(action.use_click,case=="clear","{case}");
            assert_eq!(c.lift.report().b("overheadUse"),Some(case=="clear"));
            assert_eq!(c.lift.report().b("earlySweepUse"),Some(false));
        }
    }

    #[test]
    fn first_transverse_blast_requires_coherent_near_parts_and_wing_pressure() {
        for case in ["transverse", "receding", "neck_away", "diverging", "miss", "level",
                     "no_wing", "high", "blocked", "followup", "no_pick", "sneaking"] {
            let (mut c, mut s, mut w, stage) = raised_placed();
            // V149 bed+44, eight ticks before the observed shove.
            s.entities[0].pos = Vec3::new(2.36504, 68.40427, 0.33645);
            s.entities[0].vel = Vec3::new(0.33934, -0.16385, 1.75816);
            s.entities[1].pos = Vec3::new(1.37513, 68.54569, 0.32839);
            s.entities[1].vel = Vec3::new(0.26325, -0.16370, 1.46588);
            s.entities.push(EntityInfo {
                id: s.entities[0].id + 6, kind: "minecraft:ender_dragon".into(),
                alive: true, width: 4., height: 2., pos: Vec3::new(-4.106, 70.598, 4.784),
                vel: Vec3::new(-1.484, -0.13483, 0.20433), ..Default::default()
            });
            match case {
                "receding" => s.entities[0].vel.x += 0.1,
                "neck_away" => s.entities[1].vel.x += 0.1,
                "diverging" => s.entities[1].vel = Vec3::new(-0.4, -0.16370, -1.46588),
                "miss" => s.entities[0].vel.z += 0.1,
                "level" => s.entities[0].vel.y = 0.,
                "no_wing" => { s.entities.pop(); }
                "high" => s.entities.last_mut().unwrap().pos.y += 2.,
                "blocked" => w.set(c.site.unwrap().head.up(), "end_stone"),
                "followup" => { c.confirmed = 1; c.uses = 1; }
                "no_pick" => s.crosshair = None,
                "sneaking" => s.sneaking = true,
                _ => {}
            }
            let action = c.tick(&s, &w, &stage).unwrap();
            assert_eq!(action.use_click, case == "transverse", "{case}");
            assert_eq!(c.lift.report().b("earlySweepUse"), Some(case == "transverse"));
        }
    }

    #[test]
    fn last_bed_can_finish_a_wounded_dragon_only_on_a_clear_same_boss_pass() {
        for cause in ["clear", "stone", "stale", "healed", "fast", "airborne", "no_pick"] {
            let (mut c, mut s, mut w, stage) = raised_placed();
            let site = c.site.unwrap();
            // V138 raised iron replay, tick 1838. Five hits for 203.55
            // damage but 14.45 HP remaining due to crystal healing.
            s.entities[0].pos = Vec3::new(0.8642,70.1185,-2.6337);
            s.entities[1].pos = Vec3::new(0.2301,70.1434,-1.8609);
            c.uses = 5;
            c.confirmed = 5;
            c.placed = 6;
            c.spent = Some(site);
            c.boss = Some(s.entities[0].id);
            c.use_tick = s.tick - 28;
            for part in &mut s.entities { part.health = Some(14.45); }
            match cause {
                "stone" => w.set(site.head.up(), "end_stone"),
                "stale" => c.boss = Some(902),
                "healed" => for e in &mut s.entities { e.health = Some(20.); },
                "fast" => s.entities[0].vel.z = -1.,
                "airborne" => s.on_ground = false,
                "no_pick" => s.crosshair = None,
                _ => {}
            }
            assert_eq!(c.tick(&s,&w,&stage).unwrap().use_click, cause == "clear", "{cause}");
            assert_eq!(c.confirmed,5);
        }
    }

    #[test]
    fn raised_cap_is_placed_in_a_jump_but_used_only_after_landing_in_cover() {
        let (c, ..) = raised_first_use();
        assert!(c.waiting && c.lift.active());
    }

    #[test]
    fn verified_blast_braces_on_outward_wing_knockback_only_while_supported() {
        for cause in ["descending", "edge", "past", "side", "late", "fire"] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "air");
            w.set(site.head, "air");
            s.entities[0].health = Some(150.);
            s.tick += 2;
            c.observe(&s, &w);
            s.tick += 3;
            s.on_ground = false;
            // Observed after the second blast, rotated to the west-facing fixture.
            s.pos = site.stand.bottom_center().add(Vec3::new(0.31445, 0.04077, -0.00916));
            s.vel = Vec3::new(0.18663, -0.03844, -0.005);
            match cause {
                "edge" => s.pos.x += 0.42,
                "past" => s.pos.x += 0.50,
                "side" => s.pos.z += 0.38,
                "late" => s.tick += 30,
                "fire" => w.set(site.stand.offset(1, -2, 0), "fire"),
                _ => {}
            }
            let input = c.tick(&s, &w, &stage);
            if matches!(cause, "descending" | "edge") {
                let input = input.unwrap();
                assert!(input.sneak && input.forward > 0. && !input.use_click && !input.jump);
                assert!(crate::geom::view_vector(input.yaw.unwrap(), 0.).x < -0.95);
                assert_eq!(c.lift.report().i("wingBraceFrames"), Some(1));
                assert_eq!(c.uses, 1);
            } else {
                assert!(input.is_none());
                assert!(!c.lift.active());
            }
        }
    }

    #[test]
    fn rising_wing_recoil_starts_braking_before_the_descending_frame() {
        for cause in ["rising","center","side","late","fast","jump","no_damage","no_wing","fire","edge"] {
            let (mut c,mut s,mut w,stage)=raised_first_use();
            let site=c.site.unwrap();
            w.set(site.foot,"air");
            w.set(site.head,"air");
            s.entities[0].health=Some(160.125);
            s.tick+=2;
            c.observe(&s,&w);
            // V155 samples at +1 and +4 bracket the rising frame.
            // Reconstruct it from +4 using airborne drag and gravity.
            s.on_ground=false;
            s.pos=Vec3::new(1.745,64.000,0.517);
            s.vel=Vec3::new(0.241,0.04077,0.029);
            s.damage_taken=2.5;
            s.hurt_time=10;
            s.entities.push(EntityInfo {
                id:s.entities[0].id+6,kind:"minecraft:ender_dragon".into(),alive:true,
                width:4.,height:2.,pos:Vec3::new(-3.3,69.984,4.406),..Default::default()
            });
            match cause {
                "center"=>s.pos.x=1.585,
                "side"=>s.pos.z=0.63,
                "late"=>s.tick+=3,
                "fast"=>s.vel.x=0.33,
                "jump"=>s.vel.y=0.24,
                "no_damage"=>{ s.damage_taken=0.;s.hurt_time=0; }
                "no_wing"=>{s.entities.pop();}
                "fire"=>w.set(site.stand.offset(1,-2,0),"fire"),
                "edge"=>{s.pos.x=1.98;s.vel.x=0.28;}
                _=>{}
            }
            let action=c.tick(&s,&w,&stage);
            if !matches!(cause,"rising"|"center") {
                assert!(action.is_none() && !c.lift.active(),"{cause}");
                continue;
            }
            let action=action.unwrap();
            assert!(action.sneak && action.forward>0. && !action.use_click && !action.jump);
            assert!(crate::geom::view_vector(action.yaw.unwrap(),0.).x < -0.95);
            assert_eq!(c.lift.report().i("risingBraceFrames"),Some(1));
            s.tick+=2;
            s.pos=Vec3::new(2.206,64.002,0.572);
            s.vel=Vec3::new(0.2,-0.116,0.024);
            s.damage_taken=0.;
            let next=c.tick(&s,&w,&stage).unwrap();
            assert!(next.sneak && next.forward>0. && !next.use_click && !next.jump);
            assert_eq!(c.lift.report().i("wingBraceFrames"),Some(2));
            assert_eq!((c.uses,c.confirmed),(1,1));
        }
    }

    #[test]
    fn sideways_wing_recoil_must_remain_on_the_same_support() {
        for case in ["south", "north", "corner", "drift", "beyond", "fast",
                     "late", "unhurt", "no_wing", "returning", "fire", "jump"] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "air");
            w.set(site.head, "air");
            s.entities[0].health = Some(139.7366);
            s.tick += 3;
            c.observe(&s, &w);
            // V159 blast+3. The center landed over the block at +6,
            // then momentum carried the player past the edge.
            let sign = if case == "north" { -1. } else { 1. };
            s.pos = Vec3::new(1.51, 64.04, 0.5 + sign * 0.26);
            s.vel = Vec3::new(0., -0.04, sign * 0.08);
            s.on_ground = false;
            s.damage_taken = 2.5;
            s.hurt_time = 9;
            s.entities.push(EntityInfo {
                id: s.entities[0].id + 6, kind: "minecraft:ender_dragon".into(), alive: true,
                width: 4., height: 2., pos: Vec3::new(3., 69., 4.), ..Default::default()
            });
            match case {
                "corner" => s.pos.x = 1.88,
                "drift" => s.vel.x = -0.1,
                "beyond" => s.pos.z = 0.94,
                "fast" => s.vel.z = 0.19,
                "late" => s.tick += 3,
                "unhurt" => { s.damage_taken = 0.; s.hurt_time = 0; }
                "no_wing" => { s.entities.pop(); }
                "returning" => s.vel.z = -0.08,
                "fire" => w.set(site.stand.offset(1, -2, 0), "fire"),
                "jump" => s.vel.y = 0.24,
                _ => {}
            }
            let action = c.tick(&s, &w, &stage);
            if !matches!(case, "south" | "north") {
                assert!(action.is_none() && !c.lift.active(), "{case}");
                continue;
            }
            let a = action.unwrap();
            assert!(a.sneak && a.forward > 0. && !a.jump && !a.use_click);
            assert!(crate::geom::view_vector(a.yaw.unwrap(), 0.).z * sign < -0.99);
            s.tick += 3;
            s.pos = Vec3::new(1.51, 64., 0.5 + sign * 0.36);
            s.on_ground = true;
            s.vel.z = -sign * 0.06;
            s.hurt_time = 0;
            s.damage_taken = 0.;
            s.entities.pop();
            let coast = c.tick(&s, &w, &stage).unwrap();
            assert!(coast.sneak && coast.forward == 0. && !coast.use_click && !coast.jump);
            assert_eq!(c.lift.report().i("sideBraceFrames"), Some(2));
            s.tick += 1;
            s.pos.z = 0.5 - sign * 0.31;
            assert!(c.tick(&s, &w, &stage).is_none());
            assert!(!c.lift.active());
        }
    }

    #[test]
    fn only_a_recent_observed_sweep_extends_the_landing_brace() {
        for delay in [3, 6] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "air");
            w.set(site.head, "air");
            s.entities[0].health = Some(147.68);
            s.selected = 1;
            s.tick += 2;
            c.observe(&s,&w);
            s.tick += 30;
            // North stand rotated to the east stand used by this fixture.
            s.entities.push(EntityInfo {
                id: s.entities[0].id + 7, kind:"minecraft:ender_dragon".into(),
                pos:Vec3::new(-0.737,69.985,-1.91), alive:true, width:4., height:2.,
                ..Default::default()
            });
            assert!(!c.tick(&s,&w,&stage).unwrap().jump);
            assert_eq!(c.lift.report().i("wingHoldFrames"),Some(1));
            s.entities.pop();
            s.tick += delay;
            s.on_ground = false;
            s.pos = Vec3::new(2.03706,64.00233,0.38739);
            s.vel = Vec3::new(0.17217,-0.11607,-0.02023);
            let input = c.tick(&s,&w,&stage);
            if delay == 3 {
                let input = input.unwrap();
                assert!(input.sneak && input.forward > 0. && !input.jump && !input.use_click);
                assert!(c.lift.active());
            } else {
                assert!(input.is_none() && !c.lift.active());
            }
        }
    }

    #[test]
    fn late_wing_impact_braces_only_with_an_observed_wing_and_new_damage() {
        for cause in ["impact", "no_damage", "wrong_boss", "future", "invalid", "expired"] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "air");
            w.set(site.head, "air");
            s.entities[0].health = Some(145.63);
            s.tick += 2;
            c.observe(&s, &w);
            s.tick += 40;
            s.pos = Vec3::new(1.967, 64.041, 0.477);
            s.vel = Vec3::new(0.217, -0.038, -0.008);
            s.on_ground = false;
            s.damage_taken = 4.;
            s.hurt_time = 10;
            let mut wing = EntityInfo {
                id: s.entities[0].id + 6,
                kind: "minecraft:ender_dragon".into(),
                pos: Vec3::new(-2.1, 69.9, 4.8),
                alive: true, width: 4., height: 2.,
                ..Default::default()
            };
            match cause {
                "no_damage" => s.damage_taken = 0.,
                "wrong_boss" => wing.id += 20,
                "future" => {
                    wing.pos.y += 2.;
                    wing.vel.y = -1.;
                }
                "invalid" => wing.vel.y = f64::NAN,
                "expired" => s.tick += 20,
                _ => {}
            }
            s.entities.push(wing);
            let input = c.tick(&s, &w, &stage);
            if cause == "impact" {
                let i = input.unwrap();
                assert!(i.sneak && i.forward > 0. && !i.jump && !i.use_click);
                assert!(crate::geom::view_vector(i.yaw.unwrap(), 0.).x < -0.95);
                s.damage_taken = 0.;
                s.entities.pop();
                s.tick += 2;
                assert!(c.tick(&s, &w, &stage).unwrap().sneak);
                s.tick += 3;
                assert!(c.tick(&s, &w, &stage).is_none());
            } else {
                assert!(input.is_none() && !c.lift.active());
            }
        }
    }

    #[test]
    fn receipt_jump_waits_for_clearance_above_the_grounded_player() {
        for offset in [6, 7] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "air");
            w.set(site.head, "air");
            s.selected = 1;
            s.entities[0].health = Some(161.);
            // V129 at the first receipt, before a wing push at blast+12.
            s.entities.push(EntityInfo {
                id: s.entities[0].id + offset, kind: "minecraft:ender_dragon".into(),
                pos: Vec3::new(-0.29,69.972,-4.979), vel: Vec3::new(-0.182,-0.01,0.668),
                alive: true, width: 4., height: 2., ..Default::default()
            });
            s.tick += 2;
            c.observe(&s, &w);
            for _ in 0..4 {
                let input = c.tick(&s, &w, &stage).unwrap();
                assert!(!input.jump && !input.use_click);
                assert_eq!(c.lift.report().s("lastRejection"), Some("wing_sweep"));
                s.tick += 1;
            }
            assert_eq!(c.lift.report().i("missed"), Some(0));
            assert_eq!(c.lift.report().i("quickReturns"), Some(0));
            // Still overhead horizontally, but safely above a full jump.
            let wing = s.entities.last_mut().unwrap();
            wing.pos.y = 71.25;
            wing.vel.y = 0.;
            assert!(c.tick(&s, &w, &stage).unwrap().jump);
            assert_eq!(c.uses, 1);
        }
    }

    #[test]
    fn delayed_cap_retry_waits_under_cover_through_an_observed_wing_sweep() {
        let (mut c, mut s, mut w, stage) = raised_first_use();
        let site = c.site.unwrap();
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.entities[0].health = Some(142.44);
        s.selected = 1;
        s.tick += 2;
        c.observe(&s,&w);
        assert!(c.tick(&s,&w,&stage).unwrap().jump);
        s.on_ground = false;
        s.pos.y += 1.17;
        s.tick += 5;
        s.crosshair = None;
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        s.on_ground = true;
        s.pos.y = 64.;
        s.tick += 7;
        assert!(!c.tick(&s,&w,&stage).unwrap().jump);
        s.entities.push(EntityInfo {
            id: s.entities[0].id + 6, kind: "minecraft:ender_dragon".into(),
            pos: s.pos.add(Vec3::new(7.,6.7,0.)), vel: Vec3::new(-0.4,0.,0.),
            alive:true, width:4., height:2., ..Default::default()
        });
        s.tick += 1;
        let hold = c.tick(&s,&w,&stage).unwrap();
        assert!(!hold.jump && !hold.use_click);
        assert_eq!(c.lift.report().s("lastRejection"),Some("wing_sweep"));
        assert_eq!(c.lift.report().i("wingHoldFrames"),Some(1));
        s.entities.last_mut().unwrap().vel.x = 0.4;
        s.tick += 1;
        assert!(c.tick(&s,&w,&stage).unwrap().jump);
    }

    #[test]
    fn trial_23_reuses_a_spent_fire_pick_and_lands_before_the_next_inbound_pass() {
        let (mut c, mut s, mut w, stage) = raised_first_use();
        let site = c.site.unwrap();
        // Rotate the north-facing samples to the west-facing test podium.
        let point = |x: f64,y: f64,z: f64| Vec3::new(z,y,1.-x);
        s.pos = point(0.54,64.,1.5);
        let origin = s.tick;
        s.tick = origin + 3;
        s.health = 19.58;
        s.selected = 1;
        w.set(site.foot, "fire");
        w.set(site.head, "air");
        s.entities[0].pos = point(0.68,67.67,-2.25);
        s.entities[1].pos = point(-0.10,67.79,-1.63);
        s.entities[0].vel = Vec3::new(-0.236,-0.107,0.201);
        s.entities[1].vel = Vec3::new(-0.201,-0.112,0.174);
        for e in &mut s.entities { e.health = Some(142.44); }
        c.observe(&s,&w);
        let jump = c.tick(&s,&w,&stage).unwrap();
        assert!(jump.jump && !jump.use_click);
        s.yaw = jump.yaw.unwrap();
        s.pitch = jump.pitch.unwrap();
        s.on_ground = false;
        s.tick = origin + 7;
        s.pos.y = 65.0;
        s.entities[0].pos = point(1.59,67.85,-1.13);
        s.entities[1].pos = point(0.69,67.90,-0.70);
        for (pos, face) in [(site.head, interact::UP), (site.foot,[1,0,0])] {
            s.crosshair = Some(Crosshair::Block { pos, face });
            assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        }
        s.crosshair = Some(Crosshair::Block { pos:site.foot, face:interact::UP });
        s.pitch = 10.;
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!(c.lift.report().s("lastRejection"), Some("fire_ray"));
        s.pitch = jump.pitch.unwrap();
        w.set(site.foot, "air");
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        w.set(site.foot, "fire");
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        assert_eq!(c.lift.report().i("fireTopPicks"), Some(1));
        assert_eq!(c.lift.report().i("fireReplacementAttempts"), Some(1));
        w.set(site.foot,"red_bed[facing=west,part=foot]");
        w.set(site.head,"red_bed[facing=west,part=head]");
        s.inventory[1] = None;
        s.tick += 1;
        c.observe(&s,&w);
        assert_eq!(c.placed,2);
        s.tick = origin + 12;
        assert!(!c.tick(&s,&w,&stage).unwrap().use_click);
        s.tick = origin + 29;
        s.on_ground = true;
        s.pos.y = 64.;
        s.entities[0].pos = point(0.95,69.0,-5.88);
        s.entities[1].pos = point(1.67,69.06,-5.19);
        let align = c.tick(&s,&w,&stage).unwrap();
        assert!(!align.use_click && !align.jump);
        pick(&mut s,&w,align);
        s.tick = origin + 32;
        s.entities[0].pos = point(-0.38,68.77,-2.11);
        s.entities[1].pos = point(0.62,68.84,-2.08);
        s.entities[0].vel = Vec3::ZERO;
        s.entities[1].vel = Vec3::new(1.545,-0.116,0.321);
        assert!(c.tick(&s,&w,&stage).unwrap().use_click);
        // Two use requests are still only one observed damage receipt.
        assert_eq!((c.confirmed,c.uses),(1,2));
    }

    #[test]
    fn a_verified_cap_hit_can_replace_its_own_fire_through_a_fresh_top_pick() {
        let (mut c, mut s, mut w, stage) = raised_first_use();
        let site = c.site.unwrap();
        w.set(site.foot, "fire");
        w.set(site.head, "air");
        s.entities[0].health = Some(190.39);
        s.health = 19.58;
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!(c.confirmed, 1);
        s.selected = 1;
        let jump = c.tick(&s, &w, &stage).unwrap();
        assert!(jump.jump && !jump.use_click);
        s.on_ground = false;
        s.pos.y += 1.17;
        s.tick += 5;
        s.yaw = jump.yaw.unwrap();
        s.pitch = jump.pitch.unwrap();
        s.crosshair = None;
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot.down(),
            face: interact::UP,
        });
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.lift.report().i("fireReplacementAttempts"), Some(1));
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        s.inventory[1] = None;
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!(c.placed, 2);
        s.on_ground = true;
        s.pos.y = 64.;
        s.tick += 3;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot,
            face: interact::UP,
        });
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 2;
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.entities[0].health = Some(160.);
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!((c.pre, c.confirmed, c.uses), (2, 2, 2));
    }

    #[test]
    fn raised_cap_uses_the_receipt_delay_for_one_empty_slot_swap() {
        let (mut c, mut s, mut w, stage) = raised_ready();
        let site = c.site.unwrap();
        s.inventory[1..6].fill(None);
        s.inventory[13] = Some(Item::new("red_bed", 1));
        let launch = c.tick(&s, &w, &stage).unwrap();
        assert!(launch.jump);
        s.pos.y += 1.17;
        s.on_ground = false;
        s.tick += 5;
        pick(&mut s, &w, launch);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.foot, "red_bed[facing=west,part=foot]");
        w.set(site.head, "red_bed[facing=west,part=head]");
        s.inventory[0] = None;
        s.tick += 1;
        c.observe(&s, &w);
        // A live opportunity keeps the aim. Neither a nonempty slot nor
        // an unconfirmed inventory change can cause an accidental swap.
        assert!(c.tick(&s, &w, &stage).unwrap().inventory.is_empty());
        for e in &mut s.entities {
            e.pos.y += 3.;
        }
        s.inventory[0] = Some(Item::new("stone", 1));
        assert!(c.tick(&s, &w, &stage).unwrap().inventory.is_empty());
        s.inventory[0] = None;
        let swap = c.tick(&s, &w, &stage).unwrap();
        assert!(!swap.jump && !swap.use_click);
        assert_eq!(swap.inventory, vec![crate::snapshot::InvOp::Swap { index: 13, hotbar: 0 }]);
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).unwrap().inventory.is_empty());
        s.inventory.swap(0, 13);
        c.observe(&s, &w);
        assert_eq!((c.placed, c.uses), (1, 0));
        assert!(!c.done);
    }

    #[test]
    fn raised_trial_twelve_reclaims_the_turn_without_a_blind_apex_click() {
        for delay in [1, 5] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            w.set(site.foot, "fire");
            w.set(site.head, "air");
            s.tick += delay;
            // First damage receipt, rotated from a south to west bed.
            for (e, (offset, vel)) in s.entities.iter_mut().zip([
                ((0.210, 2.839, 0.549), (0.270, -0.159, -1.604)),
                ((1.155, 2.972, 0.850), (0.256, -0.158, -1.324)),
            ]) {
                e.health = Some(190.39);
                e.pos = site.head.center().add(Vec3::new(offset.0, offset.1, offset.2));
                e.vel = Vec3::new(vel.0, vel.1, vel.2);
            }
            c.observe(&s, &w);
            let launch = c.tick(&s, &w, &stage).unwrap();
            assert_eq!(launch.select, Some(1));
            assert_eq!(launch.jump, delay == 1);
            assert!(!launch.use_click);
            if launch.jump {
                s.tick += 5;
                s.pos.y += 1.17;
                s.on_ground = false;
                pick(&mut s, &w, launch);
                // Hotbar selection still unacknowledged.
                assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
                s.selected = 1;
                s.crosshair = None;
                assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
                s.crosshair = Some(Crosshair::Block { pos: site.foot.down(), face: interact::UP });
                assert!(c.tick(&s, &w, &stage).unwrap().use_click);
                assert_eq!(c.uses, 1);
            }
        }
    }

    #[test]
    fn cap_reuse_requires_a_verified_hit_and_never_replaces_a_solid() {
        for verified in [false, true] {
            let (mut c, mut s, mut w, stage) = if verified {
                raised_first_use()
            } else {
                raised_ready()
            };
            let site = c.site.unwrap();
            w.set(site.foot, "fire");
            w.set(site.head, "air");
            if verified {
                s.entities[0].health = Some(190.);
                s.tick += 1;
                c.observe(&s, &w);
                w.set(site.head, "end_stone");
            }
            assert!(c.tick(&s, &w, &stage).is_none());
            assert_eq!(c.lift.report().s("failure"), Some("cap_unavailable"));
        }
    }

    #[test]
    fn raised_hit_can_leave_the_verified_support_for_the_first_perch() {
        for blocked in [false, true] {
            let (mut c, mut s, mut w, stage) = raised_first_use();
            let site = c.site.unwrap();
            let base = site.stand.down().down();
            let exit = base.offset(base.x, 0, base.z);
            s.entities[0].health = Some(190.);
            s.dragon_phase = Some(6);
            s.tick += 1;
            w.set(site.foot, "air");
            w.set(site.head, "air");
            c.observe(&s, &w);
            assert_eq!(c.pre, 1);
            assert!(c.tick(&s, &w, &stage).is_none());
            assert_eq!(c.status, Some("corner_fallback"));
            if blocked {
                w.set(exit, "lava");
                assert!(c.lift_exit(&s, &w).is_none());
                continue;
            }
            let (tool, args) = c.approach(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("maxFall"), Some(2));
            assert_eq!(args.i("x"), Some(exit.x as i64));
            assert_eq!(args.i("y"), Some(exit.y as i64));
            assert_eq!(args.i("z"), Some(exit.z as i64));
            for key in ["allowBreak", "allowPlace", "allowParkour", "allowSprint", "allowWater"] {
                assert_eq!(args.b(key), Some(false));
            }
            assert!(c.lift_exit(&s, &w).is_none());
            s.pos = exit.bottom_center();
            s.tick += 12;
            c.tick(&s, &w, &stage);
            assert!(c.approach(&s, &w).is_some());
            assert_ne!(c.site.unwrap().stand, site.stand);
        }
    }

    #[test]
    fn a_lingering_podium_cloud_preserves_walks_until_a_clear_approach() {
        let (mut s, _, stage) = fixture();
        let mut w = podium();
        w.limit = 24;
        s.pos = Vec3::new(3.5, 63., 11.5);
        for x in -18..=18 {
            for z in 6..=18 {
                w.set(BlockPos::new(x, 62, z), "end_stone");
            }
        }
        s.inventory[2..6].fill(Some(Item::new("red_bed", 1)));
        s.entities.push(EntityInfo {
            id: 306,
            kind: "minecraft:area_effect_cloud".into(),
            pos: Vec3::new(-2.44, 63., 1.49),
            alive: true,
            width: 6.,
            ..Default::default()
        });
        let mut c = Cycle::default();
        for _ in 0..8 {
            s.tick += 8;
            c.tick(&s, &w, &stage);
            assert!(c.approach(&s, &w).is_none());
            assert!(!c.interrupt_orbit(&s, &w));
            assert_eq!(c.walks, 0);
        }
        assert_eq!(c.status, Some("no_covered_route"));
        s.entities.pop();
        s.tick += 20;
        assert!(c.interrupt_orbit(&s, &w));
        assert_eq!(c.walks, 0);
        c.tick(&s, &w, &stage);
        let (tool, args) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("cycleApproach"), Some(true));
        assert_eq!(c.walks, 1);
        for _ in 0..5 {
            c.interrupted();
            c.approach(&s, &w).unwrap();
        }
        assert_eq!(c.walks, 4);
        assert!(c.approach(&s, &w).is_none());
        assert_eq!(c.status, Some("approach_budget"));
    }

    #[test]
    fn a_cloud_across_the_path_blocks_a_clear_looking_destination() {
        let (mut s, mut w, stage) = fixture();
        w.limit = 30;
        s.pos = Vec3::new(24.5, 64., 0.5);
        s.entities.push(EntityInfo {
            id: 306,
            kind: "minecraft:area_effect_cloud".into(),
            pos: Vec3::new(13.5, 64., 0.5),
            alive: true,
            width: 6.,
            ..Default::default()
        });
        let mut c = Cycle::default();
        c.tick(&s, &w, &stage);
        assert!(ready(&s));
        assert!(!threat_at(&s, Vec3::new(2.5, 64., 0.5)));
        assert!(c.approach(&s, &w).is_none());
        assert_eq!(c.walks, 0);
    }
}
