//! A solved column can be open sea. Leave the surface from stable land,
//! checking a single reversible stair at a time, never digging from a boat.
use super::*;
use crate::path::{self, Goal, PathContext};

// Each cut advances exactly one cardinal cell. A diagonal crossing can
// need substantially more work than the straight-line bearing suggests.
const BANK_RANGE: u32 = 160;
const MAX_STEPS: usize = 184; // allow a short inland setback and detours

fn horizontal_work(from: BlockPos, to: BlockPos) -> u32 {
    from.x.abs_diff(to.x).saturating_add(from.z.abs_diff(to.z))
}

pub(super) struct Approach {
    pub(super) surface: i32,
    origin: BlockPos,
    steps: usize,
    pending_cut: Option<(BlockPos, BlockPos, u64)>,
    pub(super) checked: Option<path::Move>,
    pub(super) dead_ends: Vec<BlockPos>,
    retreat: Option<(BlockPos, BlockPos, u64)>,
    retreats: u8,
    interrupted: u8,
    setback: Option<u64>,
    setbacks: u8,
}

// Keep a fixed offshore bearing between surveys. Re-selecting the nearest
// bank every tick can oscillate between two islands indefinitely.
pub(super) struct Landing {
    transit: bool,
    surface: i32,
    dest: Vec3,
    direction: Vec3,
    leg: Option<BlockPos>,
    bank: Option<BlockPos>,
    since: u64,
    progress: u64,
    previous: Vec3,
    rejected: Option<(BlockPos, u64)>,
}

fn headroom(w: &dyn BlockView, p: BlockPos) -> bool {
    [p, p.up()].into_iter().all(|q| {
        w.block(q).is_some_and(|b| {
            b.passable() && b.fluid == Fluid::None && !b.dangerous && !b.id.ends_with("_portal")
        })
    })
}

fn open_water(w: &dyn BlockView, p: BlockPos) -> bool {
    headroom(w, p)
        && w.block(p.down()).is_some_and(|b| {
            b.is_water() && b.passable() && b.id != "bubble_column" && !b.dangerous
        })
}

// Stop at the first real obstruction. A dry floor behind a cliff, a cave
// ceiling or a gap in the client's loaded terrain is not a landing.
fn sightline(
    s: &Snapshot,
    w: &dyn BlockView,
    from: BlockPos,
    dir: Vec3,
    n: i32,
) -> (Option<BlockPos>, Option<BlockPos>) {
    let mut prev = from;
    let mut leg = None;
    for r in 1..=n {
        let p = from.bottom_center().add(dir.scale(r as f64)).block();
        if p == prev {
            continue;
        }
        if p.x != prev.x
            && p.z != prev.z
            && [
                BlockPos::new(prev.x, p.y, p.z),
                BlockPos::new(p.x, p.y, prev.z),
            ]
            .iter()
            .any(|&q| !headroom(w, q))
        {
            break;
        }
        if s.entities.iter().any(|e| {
            e.alive
                && (e.targeting_me || e.hostile || e.fuse_lit)
                && e.pos.distance_sqr(p.center()) < 36.
        }) {
            break;
        }
        if !open_water(w, p) {
            if footing(w, p) && crate::combat::line_of_sight(w, s.eye(), p.center()) {
                return (Some(p), leg);
            }
            break;
        }
        if (3..=14).contains(&r) {
            leg = Some(p)
        }
        prev = p;
    }
    (None, leg)
}

fn on_surface(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && !s.in_lava
        && !s.gliding
        && s.pos.is_finite()
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
}

fn healthy(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && s.pos.is_finite()
        && s.on_ground
        && !s.in_water
        && !s.eye_in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.health >= 12.
        && s.food >= 10
        && s.max_air > 0
        && s.air >= s.max_air - 10
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 49.
        })
}

fn supported(w: &dyn BlockView, mut p: BlockPos) -> bool {
    for _ in 0..=8 {
        let Some(b) = w.block(p) else {
            return false;
        };
        if !b.full() || !b.standable() || b.fluid != Fluid::None {
            return false;
        }
        if !b.falls {
            return true;
        }
        if !matches!(b.id.as_str(), "sand" | "red_sand" | "gravel") {
            return false;
        }
        p = p.down();
    }
    false
}

fn footing(w: &dyn BlockView, p: BlockPos) -> bool {
    [p, p.up()].into_iter().all(|q| {
        w.block(q).is_some_and(|b| {
            b.passable() && !b.dangerous && b.fluid == Fluid::None && !b.id.ends_with("_portal")
        })
    }) && w.block(p.down()).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && (!b.falls || supported(w, p.down()))
    })
}

fn pick(s: &Snapshot, reserve: u32) -> bool {
    // Count usable wear across spare picks. Keep the room cutter's final
    // six uses on each tool, and never assume unknown durability is fresh.
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|it| {
            it.count > 0
                && matches!(
                    it.short(),
                    "stone_pickaxe"
                        | "copper_pickaxe"
                        | "iron_pickaxe"
                        | "diamond_pickaxe"
                        | "netherite_pickaxe"
                )
        })
        .map(|it| it.durability_left().unwrap_or(0).saturating_sub(6))
        .fold(0u32, u32::saturating_add)
        >= reserve.saturating_sub(6).max(1)
}

fn equipped(s: &Snapshot, dest: Vec3) -> bool {
    let distance = horizontal_work(s.feet(), dest.block());
    distance <= BANK_RANGE && pick(s, 3 * distance + 12)
}

// Verify the last actual tread without breaks or scaffolding. In particular,
// a newly blocked jump above a descent must stop further excavation.
fn can_return(w: &dyn BlockView, from: BlockPos, back: BlockPos) -> bool {
    if !footing(w, back)
        || horizontal_work(from, back) != 1
        || !(0..=1).contains(&(back.y - from.y))
    {
        return false;
    }
    back.y == from.y || headroom(w, from.up())
}

// Check the surface around the solved XZ, never use an inferred dungeon Y.
// Require a sizeable patch of open water and an actual shore on this side.
pub(crate) fn sea(s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<i32> {
    let delta = dest.sub(s.pos).horizontal();
    let d = delta.length();
    if !(1.0..=72.).contains(&d) || !healthy(s) || !equipped(s, dest) || !footing(w, s.feet()) {
        return None;
    }
    let p = BlockPos::new(dest.block().x, s.feet().y, dest.block().z);
    let open = |q: BlockPos| {
        w.block(q).is_some_and(|b| b.is_water())
            && w.block(q.up()).is_some_and(|b| b.is_air())
            && w.block(q.down()).is_some_and(|b| b.is_water())
    };
    let water = (-8..=0)
        .rev()
        .map(|y| p.offset(0, y, 0))
        .find(|&q| open(q))?;
    if [(4, 0), (-4, 0), (0, 4), (0, -4)]
        .into_iter()
        .filter(|&(x, z)| open(water.offset(x, 0, z)))
        .count()
        < 3
    {
        return None;
    }
    let dir = delta.normalize();
    (1..=12)
        .any(|i| {
            let q = s.pos.add(dir.scale(i as f64)).block();
            let q = BlockPos::new(q.x, water.y, q.z);
            w.block(q).is_some_and(|b| b.is_water())
                && w.block(q.up()).is_some_and(|b| b.is_air())
                && crate::combat::line_of_sight(w, s.eye(), q.up().center())
        })
        .then_some(water.y + 1)
}

// Sand may support a walk, but not a tunnel entrance. Step inland onto
// reachable stable footing before excavating. No bridges or water crossing.
fn inland(s: &Snapshot, w: &dyn BlockView, dest: Vec3, minimum: i32) -> Option<Step> {
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut goals = Vec::new();
    let dir = s.pos.sub(dest).horizontal().normalize();
    // A long sand spit can hide the stable ground along either flank.
    // Test a bounded fan inland, including raised grass terraces.
    for r in minimum..=18 {
        for side in [0., -2., 2., -5., 5., -9., 9.] {
            let q = s
                .pos
                .add(dir.scale(r as f64))
                .add(Vec3::new(dir.z * side, 0., -dir.x * side))
                .block();
            for y in [0, 1, -1, 2, 3, 4, 5] {
                let p = q.offset(0, y, 0);
                let work = horizontal_work(p, dest.block());
                if work <= BANK_RANGE
                    && dry(w, p)
                    && footing(w, p)
                    && pick(s, 3 * work + 12)
                    && w.block(p.down().down())
                        .is_some_and(|b| b.full() && b.standable() && !b.falls)
                {
                    goals.push(Goal::Block(p));
                    break;
                }
            }
        }
    }
    if goals.is_empty() {
        return None;
    }
    let route = path::plan(&ctx, s.feet(), &Goal::Any(goals), 320);
    if !route.complete
        || route.moves.len() > 26
        || route.moves.iter().any(|m| {
            !footing(w, m.to)
                || s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(m.to.center()) < 49.
                })
        })
    {
        return None;
    }
    let (tool, args) = travel(route.end()?);
    Some((tool, args.with("allowSprint", false)))
}

impl Endgame {
    pub(crate) fn surface_bank(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        let dest = self.approach_target()?;
        if !on_surface(s)
            || s.eye_in_water
            || (!s.in_water && (self.landing.is_none() || s.on_ground))
        {
            return None;
        }
        // A transit leg is not evidence of an ocean over the destination.
        // Hand back to the ordinary column survey as soon as we get close.
        if self.landing.as_ref().is_some_and(|l| l.transit)
            && dest.sub(s.pos).horizontal_length() <= 10.
        {
            self.landing = None;
        }
        let f = s.feet();
        let surface = [f, f.up(), f.up().up()]
            .into_iter()
            .find(|&p| open_water(w, p))?;
        if self.landing.is_none() {
            if dest.sub(s.pos).horizontal_length() > 10. {
                return None;
            }
            let origin = BlockPos::new(dest.block().x, surface.y, dest.block().z);
            if !open_water(w, origin)
                || [(4, 0), (-4, 0), (0, 4), (0, -4)]
                    .into_iter()
                    .filter(|&(x, z)| open_water(w, origin.offset(x, 0, z)))
                    .count()
                    < 3
            {
                return None;
            }
            let delta = dest.sub(s.pos).horizontal();
            self.landing = Some(Landing {
                transit: false,
                surface: surface.y,
                dest,
                direction: if delta.length() < 0.5 {
                    crate::geom::view_vector(s.yaw, 0.)
                } else {
                    delta.normalize()
                },
                leg: None,
                bank: None,
                since: s.tick,
                progress: s.tick,
                previous: s.pos,
                rejected: None,
            });
        }
        let l = self.landing.as_mut()?;
        if l.transit {
            return None;
        }
        l.leg = None;
        if l.dest.sub(dest).horizontal_length() > 1.
            || l.surface != surface.y
            || s.tick.saturating_sub(l.since) > 3000
            || horizontal_work(surface, dest.block()) > BANK_RANGE
        {
            return None;
        }
        if s.pos.sub(l.previous).horizontal_length() >= 1. {
            l.progress = s.tick;
            l.previous = s.pos;
        }
        let stalled = s.tick.saturating_sub(l.progress) > 65;
        if stalled {
            if let Some(bank) = l.bank.take() {
                l.rejected = Some((bank, s.tick + 220));
            }
            l.direction = Vec3::new(-l.direction.z, 0., l.direction.x);
            l.progress = s.tick;
        }
        if let Some(bank) = l.bank {
            let delta = bank.bottom_center().sub(surface.bottom_center());
            if delta.length() > 0.
                && sightline(
                    s,
                    w,
                    surface,
                    delta.normalize(),
                    delta.length().ceil() as i32 + 1,
                )
                .0 == Some(bank)
            {
                return Some(bank);
            }
            l.bank = None;
        }
        let mut best = None;
        for i in 0..64 {
            let (x, z) = (i as f64 * std::f64::consts::TAU / 64.).sin_cos();
            let dir = Vec3::new(x, 0., z);
            let Some(bank) = sightline(s, w, surface, dir, 80).0 else {
                continue;
            };
            let distance = horizontal_work(bank, dest.block());
            if distance > BANK_RANGE
                || l.rejected
                    .is_some_and(|(p, until)| s.tick < until && p.dist_sqr(bank) <= 36)
            {
                continue;
            }
            let score = bank.dist_sqr(surface) + if dry(w, bank) { 0 } else { 64 };
            if best.is_none_or(|(old, _)| score < old) {
                best = Some((score, bank));
            }
        }
        if let Some((_, bank)) = best {
            l.bank = Some(bank);
            return Some(bank);
        }
        for angle in [0., 45., -45., 90., -90.] {
            let dir = crate::geom::view_vector(crate::geom::yaw_of(l.direction) + angle, 0.);
            if let Some(p) = sightline(s, w, surface, dir, 14).1 {
                l.leg = Some(p);
                l.direction = dir;
                break;
            }
        }
        None
    }

    // An intermediate XZ can be hundreds of blocks offshore. Only steer
    // after the normal shore search failed, and never use a transit point
    // as a landing for the undersea staircase.
    fn swim_leg(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec3> {
        let dest = self.approach_target()?;
        let delta = dest.sub(s.pos).horizontal();
        let remaining = delta.length();
        if remaining <= 10.
            || !s.vehicle_observed
            || s.on_fire
            || s.health < 12.
            || s.food < 10
            || s.max_air <= 0
            || s.air < s.max_air / 2
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 49.
            })
        {
            return None;
        }
        let f = s.feet();
        let surface = [f, f.up(), f.up().up()]
            .into_iter()
            .find(|&p| open_water(w, p))?;
        let direction = delta.normalize();
        // Recheck a short, loaded corridor on every control tick. A fixed
        // forward heading cannot alternate between two lateral detours.
        let (bank, leg) = sightline(s, w, surface, direction, 6);
        if bank.is_some() || leg.is_none() {
            return None;
        }
        let l = self.landing.get_or_insert(Landing {
            transit: true,
            surface: surface.y,
            dest,
            direction,
            leg: None,
            bank: None,
            since: s.tick,
            progress: s.tick,
            previous: s.pos,
            rejected: None,
        });
        // Bobbing, lateral currents and backtracking do not reset the
        // watchdog. Actual progress (including a new overland leg) does.
        if dest.sub(l.previous).horizontal_length() - remaining >= 1. {
            l.progress = s.tick;
            l.previous = s.pos;
        }
        (s.tick.saturating_sub(l.progress) <= 65).then_some(direction)
    }

    pub(crate) fn surface_swim(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        bank: Option<BlockPos>,
    ) -> Option<crate::snapshot::Controls> {
        if !on_surface(s) || s.on_ground && !s.in_water && !s.eye_in_water {
            return None;
        }
        let transit = self.landing.as_ref().is_none_or(|l| l.transit);
        if transit {
            if bank.is_some() {
                self.landing = None;
                return None;
            }
            if (!s.in_water && !s.eye_in_water && self.landing.is_none())
                || self.approach_target()?.sub(s.pos).horizontal_length() <= 10.
            {
                return None;
            }
        }
        let mut c = crate::snapshot::Controls {
            active: true,
            jump: true,
            ..crate::snapshot::Controls::idle()
        };
        // Never dive to an inferred Y. Take a breath first even if the
        // previous survey had a direct line to shore.
        if s.eye_in_water || s.air < s.max_air / 2 {
            return Some(c);
        }
        if bank.is_some() {
            return None;
        }
        if transit {
            let dir = self.swim_leg(s, w)?;
            c.yaw = Some(crate::geom::yaw_of(dir));
            c.pitch = Some(0.);
            c.forward = 1.;
            return Some(c);
        }
        let l = self.landing.as_ref()?;
        let p = l.leg?;
        let delta = p.bottom_center().sub(s.pos).horizontal();
        if delta.length() > 0.6 && open_water(w, p) && s.tick.saturating_sub(l.since) <= 3000 {
            c.yaw = Some(crate::geom::yaw_of(delta));
            c.pitch = Some(0.);
            c.forward = 1.;
        }
        Some(c)
    }

    fn landed_surface(&self, s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<i32> {
        let l = self.landing.as_ref()?;
        (!l.transit
            && l.dest.sub(dest).horizontal_length() <= 1.
            && equipped(s, dest)
            && s.feet().y.abs_diff(l.surface) <= 2
            && footing(w, s.feet())
            && !s.in_water
            && s.on_ground)
            .then_some(l.surface)
    }

    pub(crate) fn shore_approach(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.solved_approach().is_some_and(|dest| {
            self.ocean.is_some()
                || self.landed_surface(s, w, dest).is_some()
                || sea(s, w, dest).is_some()
        })
    }

    pub(super) fn ocean_report(&self) -> Json {
        let a = self.ocean.as_ref();
        Json::obj()
            .with(
                "surface",
                a.map(|a| a.surface)
                    .or_else(|| self.landing.as_ref().map(|l| l.surface)),
            )
            .with(
                "bank",
                self.landing.as_ref().and_then(|l| l.bank).map(|p| p.arr()),
            )
            .with("entrance", a.map(|a| a.origin.arr()))
            .with(
                "pending",
                a.and_then(|a| a.pending_cut).map(|(_, q, _)| q.arr()),
            )
            .with("setbacks", a.map_or(0, |a| a.setbacks as u32))
            .with("interruptions", a.map_or(0, |a| a.interrupted as u32))
            .with("steps", a.map_or(0, |a| a.steps))
            .with("backtrack", a.and_then(|a| a.retreat).map(|(_, q, _)| q.arr()))
            .with("backtracks", a.map_or(0, |a| a.retreats as u32))
            .with("cuts", self.ocean_cuts + a.map_or(0, |a| a.dead_ends.len()))
            .with("roomSearch", self.room_search)
            .with("roomBudget", self.room_budget())
            .with("roomBranches", self.room_branches.len())
            .with("roomBudgetExhausted", self.room_search >= self.room_budget())
            .with("gallery", self.gallery.report())
    }

    // Only the exact dispatch frame may install the prevalidated edge.
    // A retry, knockback or deferred call needs a new terrain check.
    pub(crate) fn ocean_move(&self, s: &Snapshot, target: BlockPos) -> Option<path::Move> {
        let a = self.ocean.as_ref()?;
        let m = a.checked.as_ref()?;
        (a.pending_cut == Some((s.feet(), target, s.tick))
            && m.from == s.feet()
            && m.to == target
            && !m.breaks.contains(&m.from.down())
            && !m.breaks.contains(&m.to.down())
            && m.place.is_none())
            .then(|| m.clone())
    }

    pub(super) fn ocean_pending(&self, s: &Snapshot) -> bool {
        self.ocean.as_ref().is_some_and(|a| {
            a.retreat.is_some_and(|(_, _, t)| s.tick.saturating_sub(t) < 40)
                || (a.interrupted < 3 && a.pending_cut
                    .is_some_and(|(_, _, t)| s.tick.saturating_sub(t) < 120))
                || a.setbacks < 3 && a.setback.is_some_and(|t| s.tick.saturating_sub(t) < 120)
        })
    }

    // The eye solution points at an entrance column, not the only piece
    // of the structure. A shore tunnel may meet a dry side passage well
    // before that column. Require three consecutive visible masonry floors
    // and a verified walk. A wall, a lone brick or a buried room won't do.
    fn corridor_intercept(&mut self, s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<Step> {
        let f = s.feet();
        let a = self.ocean.as_ref()?;
        if a.surface - f.y < 9
            || dest.sub(s.pos).horizontal_length() > 128.
            || self.room_search != 0
            || !self.triangulated
            || !dry(w, f)
            || (self.sight_survey && self.survey.rays.is_empty())
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || (self.ocean_cuts > 0
                && self
                    .room_steps
                    .last()
                    .is_some_and(|&back| back == f || !can_return(w, f, back)))
        {
            return None;
        }
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let floor = |i| {
                let p = f.offset(i * x, 0, i * z);
                Self::room_cue(w, p) == Some(1)
                    && footing(w, p)
                    && stronghold_visible(s, w, p.down())
                    && !s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.targeting_me || e.fuse_lit)
                            && e.pos.distance_sqr(p.center()) < 36.
                    })
            };
            if !floor(1) || !floor(2) {
                continue;
            }
            let distance = if floor(3) {
                3
            } else if floor(0) {
                2
            } else {
                continue;
            };
            let target = f.offset(x * distance, 0, z * distance);
            if let Some(step) = self.room_leg(s, w, target, false) {
                self.ocean = None;
                self.room_search = 1;
                self.sight_corridor = true;
                self.room_target = None;
                self.visit(f);
                return Some(step);
            }
        }
        None
    }

    pub(super) fn sea_step(&mut self, s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<Step> {
        let f = s.feet();
        if !healthy(s) || !footing(w, f) || f.y <= w.min_y() + 8 {
            return None;
        }
        if let Some(step) = self.corridor_intercept(s, w, dest) {
            return Some(step);
        }
        if !pick(s, 10) {
            return None;
        }
        if self.ocean.is_none() {
            let surface = self
                .landed_surface(s, w, dest)
                .or_else(|| sea(s, w, dest))?;
            self.landing = None;
            self.ocean = Some(Approach {
                surface,
                origin: f,
                steps: 0,
                pending_cut: None,
                checked: None,
                dead_ends: Vec::new(),
                retreat: None,
                retreats: 0,
                interrupted: 0,
                setback: None,
                setbacks: 0,
            });
        }
        let a = self.ocean.as_mut()?;
        a.checked = None;
        // A return request is not an arrival. Only retire a branch after
        // seeing our feet on the previous dry tread, never at a nearby cell.
        if let Some((from, back, at)) = a.retreat {
            if self.ocean_cuts == 0 || self.room_steps.last() != Some(&back) {
                return None;
            }
            if f == back && dry(w, f) {
                self.room_steps.pop();
                self.ocean_cuts -= 1;
                a.dead_ends.push(from);
            } else if f != from || s.tick.saturating_sub(at) < 40 {
                return None;
            }
            a.retreat = None;
        }
        // room_cut records the departure cell when dispatching a goto.
        // If navigation was interrupted before moving, that cell isn't a
        // completed tread. Retire only our own outstanding dispatch. Its
        // attempt still counts against MAX_STEPS, and room_cut must recheck
        // every block from the new snapshot before it can issue another.
        if let Some((from, expected, at)) = a.pending_cut {
            if f != expected {
                if self.room_steps.last() != Some(&from)
                    || self.ocean_cuts == 0
                    || a.interrupted >= 3
                {
                    return None;
                }
                // A cancelled navigation or a slipped landing can leave
                // us on another dry block. Never start a new cut there.
                // Walk back without edits to the confirmed mouth or the
                // opened step. The original route is still authoritative.
                if f != from {
                    if s.tick.saturating_sub(at) < 12 {
                        return None;
                    }
                    let return_to = if dry(w, expected) && can_return(w, expected, from) {
                        expected
                    } else {
                        from
                    };
                    let step = checked_leg(s, w, return_to, false, |route| {
                        route.moves.len() <= 22
                            && route.moves.iter().all(|m| {
                                footing(w, m.to)
                                    && !s.entities.iter().any(|e| {
                                        e.alive
                                            && (e.hostile || e.fuse_lit || e.targeting_me)
                                            && e.pos.distance_sqr(m.to.center()) < 36.
                                    })
                            })
                    })?;
                    a.interrupted += 1;
                    a.pending_cut = Some((from, expected, s.tick));
                    return Some(step);
                }
                if s.tick.saturating_sub(at) < 120 {
                    return None;
                }
                self.room_steps.pop();
                self.ocean_cuts -= 1;
                a.interrupted += 1;
            }
            a.pending_cut = None;
        } else if self.room_steps.last() == Some(&f) {
            return None;
        }
        // After swimming ashore the player can still straddle the lip
        // while on_ground is true. Take a dry setback before the first
        // cut, instead of opening the edge while drifting over it.
        if self.ocean_cuts == 0
            && a.steps == 0
            && a.setbacks == 0
            && (s.vel.horizontal_length() > 0.04
                || s.pos.sub(f.bottom_center()).horizontal_length() > 0.30)
            && let Some(step) = inland(s, w, dest, 5)
        {
            a.setbacks += 1;
            a.setback = Some(s.tick);
            return Some(step);
        }
        if !dry(w, f) {
            // A cancelled walk on sand hasn't reached the tunnel mouth.
            // Retry only at the surface, never inside a cut or after a fall.
            if self.ocean_cuts != 0
                || f.y.abs_diff(a.surface) > 3
                || a.setbacks >= 3
                || horizontal_work(f, a.origin) > 26
                || a.setback.is_some_and(|at| s.tick.saturating_sub(at) < 120)
            {
                return None;
            }
            a.setbacks += 1;
            a.setback = Some(s.tick);
            return inland(s, w, dest, 2);
        }
        let depth = a.surface - f.y;
        let remaining = horizontal_work(f, dest.block());
        if a.steps >= MAX_STEPS
            || self.ocean_cuts >= MAX_STEPS
            || horizontal_work(a.origin, f) > MAX_STEPS as u32
            || remaining > (MAX_STEPS - a.steps) as u32 + 6
            || !pick(
                s,
                2 * remaining + remaining.min((44 - depth).max(0) as u32) + 12,
            )
            || (self.ocean_cuts > 0
                && self
                    .room_steps
                    .last()
                    .is_some_and(|&q| !can_return(w, f, q)))
        {
            return None;
        }
        // Level out on long crossings. A submerged ravine is not reason to
        // remove the ceiling. room_cut verifies the whole opening and support.
        let anchor = dest.block();
        let point = |y| BlockPos::new(anchor.x, y, anchor.z);
        let mut step = if depth < 32 {
            self.room_cut(s, w, point(f.y - 1))
        } else if depth < 44 && remaining >= 16 {
            // A distant dry crossing already budgets a third cut per
            // step to depth 44. Combine that descent with forward progress
            // instead of adding the same treads to the later room survey.
            // Keep a sideways descent only if the level route is blocked.
            let lower = self.room_cut(s, w, point(f.y - 1));
            if lower.is_some() && self.ocean.as_ref()?.checked.as_ref()
                .is_some_and(|m| horizontal_work(m.to, anchor) >= remaining)
            {
                // room_cut registered a candidate, not a dispatched edge.
                // Remove just its provisional origin before testing level.
                self.room_steps.pop();
                let checked = self.ocean.as_mut()?.checked.take();
                self.room_cut(s, w, point(f.y)).or_else(|| {
                    self.room_steps.push(f);
                    self.ocean.as_mut()?.checked = checked;
                    lower
                })
            } else {
                lower.or_else(|| self.room_cut(s, w, point(f.y)))
            }
        } else {
            self.room_cut(s, w, point(f.y)).or_else(|| {
                (depth < 44)
                    .then(|| self.room_cut(s, w, point(f.y - 1)))
                    .flatten()
            })
        };
        // A shallow shelf can block every descent while leaving a dry
        // lateral opening. Stay on this level for at most three steps,
        // retrying descent first each time. Never remove the last tread.
        if step.is_none() && (2..32).contains(&depth)
            && self.room_steps.iter().rev().take_while(|q| q.y == f.y).count() < 3
        {
            let mut sides = [(1, 0), (-1, 0), (0, 1), (0, -1)];
            sides.sort_by_key(|&(x, z)| f.offset(x, 0, z).dist_sqr(anchor));
            step = sides.into_iter().find_map(|(x, z)| {
                self.room_cut(s, w, f.offset(x, 0, z))
            });
        }
        if step.is_none() && depth <= 1 && self.ocean.as_ref()?.steps == 0 {
            // A solid one-cell lip can still have water beside every cut.
            // Try a single dry setback rather than walking back to sea.
            self.ocean.as_mut()?.steps += 1;
            return inland(s, w, dest, 2);
        }
        let a = self.ocean.as_mut()?;
        a.steps += 1;
        // No safe adjacent cut. Take one confirmed edge back without
        // editing, then try a different branch. Count even failed walks.
        if step.is_none() && self.ocean_cuts > 0 && a.retreats < 8 {
            let back = *self.room_steps.last()?;
            if !can_return(w, f, back) {
                return None;
            }
            let walk = checked_leg(s, w, back, false, |route| {
                route.moves.len() == 1
                    && !s.entities.iter().any(|e| {
                        e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
                            && e.pos.distance_sqr(back.center()) < 49.
                    })
            })?;
            a.retreat = Some((f, back, s.tick));
            a.retreats += 1;
            return Some(walk);
        }
        if let Some((_, args)) = &step {
            let expected = BlockPos::new(
                args.i("x")? as i32,
                args.i("y")? as i32,
                args.i("z")? as i32,
            );
            self.ocean_cuts += 1;
            a.pending_cut = Some((f, expected, s.tick));
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    #[test]
    fn gallery_report_distinguishes_exhaustion_from_a_blocked_search_slice() {
        let mut policy = Endgame::default();
        policy.sight_corridor = true;
        policy.room_branches.push(BlockPos::new(4, 60, 8));
        policy.room_search = policy.room_budget();
        let report = policy.ocean_report();
        assert_eq!(report.i("roomBranches"), Some(1));
        assert_eq!(report.i("roomSearch"), report.i("roomBudget"));
        assert_eq!(report.b("roomBudgetExhausted"), Some(true));
        policy.gallery.mark(BlockPos::new(0, 60, 8));
        assert_eq!(policy.ocean_report().b("roomBudgetExhausted"), Some(false));
    }

    fn beach() -> (Snapshot, GridWorld, Endgame, Json) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        let mut w = sim.world;
        for x in 1..=50 {
            for z in -6..=6 {
                for y in 60..=63 {
                    w.set(BlockPos::new(x, y, z), "water");
                }
            }
        }
        let policy = Endgame::solved_for_test(Vec3::new(40.5, 64., 0.5));
        let plan = Json::obj().with("kind", "locate").with("allowBreak", true);
        (s, w, policy, plan)
    }

    fn destination(args: &Json) -> BlockPos {
        BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        )
    }

    #[test]
    fn verified_dismount_routes_to_a_distinct_bank_then_stays_underground() {
        let (mut s, mut w, mut policy, plan) = beach();
        // A wide strait. No landing in the ordinary 24-block search.
        for x in 1..=96 {
            for z in -48..=48 {
                for y in 61..=63 {
                    w.set(BlockPos::new(x, y, z), "water");
                }
            }
        }
        s.pos = Vec3::new(38.5, 63.6, 0.5);
        s.on_ground = false;
        s.in_water = true;
        s.vehicle_id = Some(51);
        assert!(policy.surface_bank(&s, &w).is_none());
        s.vehicle_id = None;
        let bank = policy.surface_bank(&s, &w).unwrap();
        assert_eq!(bank, BlockPos::new(0, 64, 0));
        s.in_water = false; // bob above the fluid for one observation
        assert_eq!(policy.surface_bank(&s, &w), Some(bank));
        s.in_water = true;
        s.eye_in_water = true;
        s.air = 55;
        let c = policy.surface_swim(&s, &w, Some(bank)).unwrap();
        assert!(c.jump && c.forward == 0. && !c.sneak);
        assert!(policy.locate(&s, &w, &plan).is_none());
        s.air = s.max_air;
        s.eye_in_water = false;
        s.in_water = false;
        s.on_ground = true;
        s.pos = bank.bottom_center();
        assert!(policy.shore_approach(&s, &w));
        let (_, step) = policy.locate(&s, &w, &plan).unwrap();
        assert!(step.get("y").is_some());
        assert_eq!(step.b("allowWater"), Some(false));
        assert!(destination(&step).y < bank.y);
        assert!(policy.ocean.is_some() && policy.landing.is_none());
        assert_eq!(policy.destination, Some(Vec3::new(40.5, 64., 0.5)));
    }

    #[test]
    fn offshore_search_uses_loaded_surface_only_and_recovers_air_first() {
        let (mut s, mut w, mut policy, _) = beach();
        for x in 22..=58 {
            for z in -18..=18 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        // The entire visible square is water and the horizon is unloaded.
        struct Loaded(GridWorld);
        impl BlockView for Loaded {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                ((p.x - 40).abs() <= 18 && p.z.abs() <= 18)
                    .then(|| self.0.block(p))
                    .flatten()
            }
        }
        let w = Loaded(w);
        s.pos = Vec3::new(38.5, 63.6, 0.5);
        s.on_ground = false;
        s.in_water = true;
        assert!(policy.surface_bank(&s, &w).is_none());
        let c = policy.surface_swim(&s, &w, None).unwrap();
        assert!(c.jump && c.forward > 0. && !c.sneak && c.pitch == Some(0.));
        assert!(policy.landing.as_ref().unwrap().leg.unwrap().x <= 58);
        s.air = 55;
        assert_eq!(policy.surface_swim(&s, &w, None).unwrap().forward, 0.);
        s.air = s.max_air;
        s.tick += 3100;
        assert!(policy.surface_bank(&s, &w).is_none());
        assert!(policy.surface_swim(&s, &w, None).is_none());
        s.dead = true;
        policy.observe(&s, &w);
        assert!(policy.landing.is_none());
    }

    #[test]
    fn long_swim_advances_on_a_frozen_bearing_then_releases_the_column() {
        let (mut s, w, mut policy, _) = beach();
        s.vehicle_observed = true;
        s.on_ground = false;
        s.in_water = true;
        s.pos = Vec3::new(8.5, 63.5, 0.5);
        assert!(policy.surface_bank(&s, &w).is_none());
        let c = policy.surface_swim(&s, &w, None).unwrap();
        assert!(c.jump && c.forward > 0. && c.pitch == Some(0.));
        assert!(crate::geom::view_vector(c.yaw.unwrap(), 0.).x > 0.99);
        s.in_water = false;
        s.pos.y = 64.1;
        s.tick += 8;
        assert!(policy.surface_swim(&s, &w, None).unwrap().forward > 0.);
        s.in_water = true;
        s.pos.y = 63.5;
        for x in 9..30 {
            s.pos.x = x as f64 + 0.5;
            s.tick += 12;
            assert!(policy.surface_bank(&s, &w).is_none());
            assert!(policy.surface_swim(&s, &w, None).unwrap().forward > 0.);
        }
        s.pos.x = 31.5;
        let bank = policy.surface_bank(&s, &w).unwrap();
        assert!(!policy.landing.as_ref().unwrap().transit);
        assert!(policy.surface_swim(&s, &w, Some(bank)).is_none());
    }

    #[test]
    fn transit_requires_sight_air_and_progress_and_yields_to_shore() {
        let (mut s, mut w, _, _) = beach();
        let mut policy = Endgame::solved_for_test(Vec3::new(308.5, 64., 0.5));
        s.on_ground = false;
        s.in_water = true;
        s.pos = Vec3::new(8.5, 63.5, 0.5);
        s.vehicle_observed = true;
        let bank = BlockPos::new(0, 64, 0);
        assert!(policy.surface_swim(&s, &w, Some(bank)).is_none());
        assert!(Endgame::default().surface_swim(&s, &w, None).is_none());
        s.vehicle_id = Some(9);
        assert!(policy.surface_swim(&s, &w, None).is_none());
        s.vehicle_id = None;
        s.health = 8.;
        assert!(policy.surface_swim(&s, &w, None).is_none());
        s.health = 20.;
        s.air = 50;
        let c = policy.surface_swim(&s, &w, None).unwrap();
        assert!(c.jump && c.forward == 0.);
        s.air = s.max_air;
        w.limit = 10;
        assert!(policy.surface_swim(&s, &w, None).is_none());
        w.limit = 100;
        let obstacle = BlockPos::new(10, 64, 0);
        w.set(obstacle, "stone");
        assert!(policy.surface_swim(&s, &w, None).is_none());
        w.set(obstacle, "air");
        assert!(policy.surface_swim(&s, &w, None).unwrap().forward > 0.);
        s.tick += 66;
        s.pos.z += 2.;
        assert!(policy.surface_swim(&s, &w, None).is_none());
        s.pos.x += 2.;
        assert!(policy.surface_swim(&s, &w, None).unwrap().forward > 0.);
        assert!(policy.surface_swim(&s, &w, Some(bank)).is_none());
        assert!(policy.landing.is_none());
    }

    #[test]
    fn spare_pickaxes_contribute_only_their_verified_usable_wear() {
        let (mut s, w, policy, _) = beach();
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        s.inventory[0].as_mut().unwrap().damage = 50;
        assert!(!policy.shore_approach(&s, &w));
        s.inventory[1] = s.inventory[0].clone();
        assert!(policy.shore_approach(&s, &w));
        s.inventory[1].as_mut().unwrap().damage = 128;
        assert!(!policy.shore_approach(&s, &w));
    }

    #[test]
    fn distant_verified_bank_preserves_dry_return_and_room_budget() {
        let (mut s, mut w, _, plan) = beach();
        let target = Vec3::new(150.5, 64., 0.5);
        let mut policy = Endgame::solved_for_test(target);
        policy.sight_survey = true;
        policy.survey = Survey::with_test_ray(s.pos);
        for x in 1..=232 {
            for z in -81..=81 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        s.pos = Vec3::new(149.5, 63.6, 0.5);
        s.on_ground = false;
        s.in_water = true;
        assert!(policy.surface_bank(&s, &w).is_none());
        s.pos.x = 70.5;
        s.tick += 800;
        let bank = policy.surface_bank(&s, &w).unwrap();
        assert_eq!(bank, BlockPos::new(0, 64, 0));
        s.pos = bank.bottom_center();
        s.in_water = false;
        s.on_ground = true;
        assert!(
            !policy.shore_approach(&s, &w),
            "one iron pick would run out"
        );
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        assert!(policy.shore_approach(&s, &w));
        assert!(
            !equipped(&s, Vec3::new(120.5, 64., 80.5)),
            "diagonal exceeds work bound"
        );
        for _ in 0..=MAX_STEPS {
            let from = s.feet();
            let (tool, args) = policy.locate(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowWater"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let q = destination(&args);
            if policy.room_search > 0 {
                assert!(policy.ocean.is_none());
                assert!(policy.ocean_cuts > 128 && policy.ocean_cuts <= MAX_STEPS);
                assert_eq!(q.y, from.y - 1, "sight survey still has a descent budget");
                assert!(from.bottom_center().sub(target).horizontal_length() <= 6.);
                return;
            }
            for y in q.y..=from.y + 1 {
                let cut = BlockPos::new(q.x, y, q.z);
                let block = w.block(cut).unwrap();
                assert!(block.id == "stone" || block.is_air());
                if !block.is_air() {
                    s.inventory[0].as_mut().unwrap().damage += 1;
                    w.set(cut, "air");
                }
            }
            assert!(can_return(&w, q, from));
            s.pos = q.bottom_center();
            if policy.ocean_cuts == 1 {
                let pick = s.inventory[0].take();
                s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
                assert!(policy.sea_step(&s, &w, target).is_none());
                s.inventory[0] = pick;
                w.set(from, "water");
                assert!(policy.sea_step(&s, &w, target).is_none());
                w.set(from, "air");
            }
        }
        panic!("no bounded handoff to the room search");
    }

    #[test]
    fn long_crossing_combines_descent_with_progress_without_spending_extra_treads() {
        for (depth, remaining, fault, delta) in [
            (32, 25, "none", (1, -1)),
            (43, 16, "none", (1, -1)),
            (44, 18, "none", (1, 0)),
            (32, 10, "none", (1, 0)),
            (33, 18, "underfoot_void", (1, 0)),
            (33, 18, "blocked", (0, -1)),
        ] {
            let (mut s, mut w, mut policy, plan) = beach();
            let dest = policy.destination.unwrap();
            policy.locate(&s, &w, &plan).unwrap();
            let f = BlockPos::new(dest.block().x - remaining, 64 - depth, 0);
            let back = f.offset(-1, 0, 0);
            s.pos = f.bottom_center();
            for p in [f, back] {
                w.set(p, "air");
                w.set(p.up(), "air");
            }
            match fault {
                "underfoot_void" => w.set(f.offset(1, -2, 0), "air"),
                "blocked" => w.set(f.offset(1, 0, 0), "obsidian"),
                _ => {}
            }
            policy.room_steps = vec![back];
            policy.ocean_cuts = 1;
            policy.ocean.as_mut().unwrap().pending_cut = None;
            let (_, args) = policy.sea_step(&s, &w, dest).unwrap();
            let to = destination(&args);
            assert_eq!((to.x - f.x, to.y - f.y), delta, "{fault}");
            assert_eq!(policy.room_steps, vec![back, f]);
            assert_eq!(policy.ocean_cuts, 2);
            assert_eq!(policy.ocean.as_ref().unwrap().checked.as_ref().unwrap().to, to);
        }
    }

    #[test]
    fn shore_stair_preserves_seabed_and_rejoins_column_survey() {
        let (mut s, mut w, mut policy, plan) = beach();
        let anchor = policy.destination.unwrap();
        assert!(policy.shore_approach(&s, &w));
        let mut horizontal = false;
        for _ in 0..80 {
            let (tool, args) = policy.locate(&s, &w, &plan).unwrap();
            assert_eq!(policy.destination, Some(anchor));
            if policy.room_search > 0 {
                assert_eq!(tool, "game.get_state");
                assert!(horizontal);
                assert!(anchor.sub(s.pos).horizontal_length() <= 6.);
                assert!(policy.ocean.is_none());
                return;
            }
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowWater"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let from = s.feet();
            let p = destination(&args);
            assert_eq!((p.x - from.x).abs() + (p.z - from.z).abs(), 1);
            assert!((0..=1).contains(&(from.y - p.y)));
            horizontal |= from.y == p.y;
            for y in p.y..=from.y + 1 {
                let q = BlockPos::new(p.x, y, p.z);
                let b = w.block(q).unwrap();
                assert!(b.id == "stone" || b.is_air());
                assert!(!w.block(q.up()).unwrap().is_water());
                w.set(q, "air");
            }
            assert!(dry(&w, p) && dry(&w, from));
            s.pos = p.bottom_center();
        }
        panic!("did not return to room survey");
    }

    #[test]
    fn no_ocean_excavation_while_wet_exhausted_unloaded_or_unauthorized() {
        let (mut s, mut w, mut policy, plan) = beach();
        let (_, args) = policy
            .locate(&s, &w, &plan.clone().with("allowBreak", false))
            .unwrap();
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(policy.ocean.is_none());
        s.in_water = true;
        assert!(!policy.shore_approach(&s, &w));
        s.in_water = false;
        s.air = 100;
        assert!(!policy.shore_approach(&s, &w));
        s.air = 300;
        s.inventory[0].as_mut().unwrap().damage = 242;
        assert!(!policy.shore_approach(&s, &w));
        s.inventory[0].as_mut().unwrap().damage = 0;
        w.limit = 20;
        assert!(!policy.shore_approach(&s, &w));
        w.limit = 100;
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert!(policy.locate(&s, &w, &plan).is_none());
        let p = destination(&args);
        s.pos = p.bottom_center();
        w.set(p, "air");
        assert!(
            policy
                .locate(&s, &w, &plan.clone().with("allowBreak", false))
                .is_none()
        );
        s.eye_in_water = true;
        assert!(policy.locate(&s, &w, &plan).is_none());
    }

    #[test]
    fn exposed_dry_side_passage_wins_before_the_predicted_column_without_more_cuts() {
        let (mut s, mut w, mut policy, plan) = beach();
        let dest = policy.destination.unwrap();
        policy.sight_survey = true;
        policy.survey = Survey::with_test_ray(s.pos);
        policy.locate(&s, &w, &plan).unwrap();
        let f = BlockPos::new(15, 39, 0);
        let back = f.offset(-1, 0, 0);
        policy.room_steps = vec![back];
        policy.ocean_cuts = 1;
        s.pos = f.bottom_center();
        s.inventory[0] = None; // no further cuts are possible
        for p in [f, back] {
            w.set(p, "air");
            w.set(p.up(), "air");
        }
        for z in 1..=6 {
            let p = f.offset(0, 0, z);
            w.set(p, "air");
            w.set(p.up(), "air");
            w.set(
                p.down(),
                if z == 2 {
                    "infested_stone_bricks"
                } else {
                    "stone_bricks"
                },
            );
        }
        let middle = f.offset(0, 0, 2);
        for block in ["water", "lava", "stone"] {
            w.set(middle, block);
            assert!(policy.locate(&s, &w, &plan).is_none());
            assert!(policy.ocean.is_some());
        }
        w.set(middle, "air");
        w.set(middle.down(), "stone");
        assert!(policy.locate(&s, &w, &plan).is_none());
        w.set(middle.down(), "infested_stone_bricks");
        w.set(back, "water");
        assert!(policy.locate(&s, &w, &plan).is_none());
        w.set(back, "air");
        let (_, step) = policy.locate(&s, &w, &plan).unwrap();
        let entry = destination(&step);
        assert_eq!(entry, f.offset(0, 0, 3));
        assert_eq!(step.b("allowBreak"), Some(false));
        assert_eq!(step.b("allowWater"), Some(false));
        assert!(policy.ocean.is_none() && policy.sight_corridor);
        assert_eq!(policy.destination, Some(dest));
        assert!(policy.approach_target().is_none());
        s.pos = entry.bottom_center();
        let (_, walk) = policy.locate(&s, &w, &plan).unwrap();
        assert!(destination(&walk).z > entry.z);
        assert_eq!(walk.b("allowBreak"), Some(false));
        assert_eq!(policy.ocean_cuts, 1);
    }

    #[test]
    fn moving_landfall_takes_a_dry_setback_and_rejoins_after_a_missed_step() {
        let (mut s, mut w, mut policy, plan) = beach();
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        let plan = plan.with("freshWorld", true);
        // Grass over three layers of dirt, with the player still moving
        // inland about 0.38 blocks off center at the first dry observation.
        for x in -20..=0 {
            for z in -9..=9 {
                w.set(BlockPos::new(x, 63, z), "grass_block");
                for y in 60..=62 {
                    w.set(BlockPos::new(x, y, z), "dirt");
                }
            }
        }
        s.pos.x = 0.12;
        s.vel.x = -0.19;
        let (_, walk) = policy.locate(&s, &w, &plan).unwrap();
        let start = destination(&walk);
        assert!(start.x <= -5);
        assert_eq!(walk.b("allowBreak"), Some(false));
        assert_eq!(walk.b("allowWater"), Some(false));
        s.pos = start.bottom_center();
        s.vel.x = 0.;
        s.tick += 35;
        let (_, down) = policy.locate(&s, &w, &plan).unwrap();
        let next = destination(&down);
        assert_eq!(next.y, start.y - 1);
        assert_eq!(policy.ocean_report().i("cuts"), Some(1));
        assert_eq!(
            policy.ocean_report().get("pending"),
            Some(&Json::from(next.arr()))
        );
        s.tick += 10;
        assert_eq!(policy.locate(&s, &w, &plan).unwrap().0, "game.get_state");
        // A different dry square does not certify arrival at the cut.
        s.pos = start.offset(0, 0, 4).bottom_center();
        s.tick += 12;
        let (_, back) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&back), start);
        assert_eq!(back.b("allowBreak"), Some(false));
        assert_eq!(policy.room_steps, vec![start]);
        s.pos = start.bottom_center();
        s.tick += 121;
        let (_, retry) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&retry), next);
        assert_eq!(policy.ocean_report().i("cuts"), Some(1));
        assert_eq!(policy.ocean_report().i("interruptions"), Some(2));
        w.set(next, "air");
        s.pos = next.bottom_center();
        s.tick += 25;
        let (_, further) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&further).y, next.y - 1);
    }

    #[test]
    fn open_sea_beyond_a_loaded_stair_does_not_rearm_the_boat() {
        let (mut s, mut w, mut policy, plan) = beach();
        // A dry bank still faces enough water for a second crossing,
        // even without a hull or timber. The descent must own this leg.
        s.vehicle_observed = true;
        s.pos.x = -1.38;
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[1] = Some(Item::new("acacia_planks", 3));
        let dest = Vec3::new(46.5, 64., 0.5);
        policy.destination = Some(dest);
        for x in -3..=0 {
            w.set(BlockPos::new(x, 63, 0), "grass_block");
        }
        let boat = crate::boat::Boat::default();
        assert!(boat.wants(&s, &w, policy.approach_target().unwrap()));
        let plan = plan.with("freshWorld", true);
        let (tool, down) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        let tread = destination(&down);
        assert_eq!(tread.y, s.feet().y - 1);
        assert_eq!(down.b("allowBreak"), Some(true));
        assert!(boat.wants(&s, &w, dest));
        assert!(policy.approach_target().is_none());
        assert!(policy.shore_approach(&s, &w));
        assert_eq!(policy.destination, Some(dest));
        s.tick += 3;
        assert_eq!(policy.locate(&s, &w, &plan).unwrap().0, "game.get_state");
        w.set(tread, "air");
        s.pos = tread.bottom_center();
        s.tick += 30;
        let (_, second) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&second).y, tread.y - 1);
        assert_eq!(policy.ocean_report().i("interruptions"), Some(0));
        assert!(policy.approach_target().is_none());
    }

    fn natural_bank() -> (Sim, Endgame, Json) {
        // Translated central 9x9 of eye-cut4, feet through four blocks below.
        // Rows advance south, columns east. The water outside this patch is
        // synthetic, to exercise the competing long-crossing probe.
        let layers = [
            [
                ".........", ".........", ".........",
                "......tt.", ".........", ".........",
                ".........", ".........", ".........",
            ],
            [
                "wwwggggga", "wwwgggggg", "wwwgggggg",
                "wwwgggggg", "wwggggggg", "wwwuwwggg",
                "wwwwwwwwg", "wwwwwwwwg", "wwwwwwwww",
            ],
            [
                "wwdddddda", "wwddddddd", "wdddddddd",
                "wdddddddd", "ddddddddd", "wwwlddddd",
                "wwwwwdddd", "wwwwwwwdd", "wwwwwwwdd",
            ],
            [
                "wddddddda", "wdddddddd", "ddddddddd",
                "ddddddddd", "ddddddddd", "wwwdddddd",
                "wwwwddddd", "wwwwwwddd", "wwwwwwsdd",
            ],
            [
                "ddddddddd", "ddddddddd", "ddddddddd",
                "ddddddddd", "ddddddddd", "wuddddddd",
                "wwwwddddd", "wwwwwwddd", "wwwwwwddd",
            ],
        ];
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        for z in 5..=50 {
            for x in -26..=0 {
                for y in [-1, -2] {
                    w.set(f.offset(x, y, z), "water[level=0]");
                }
            }
        }
        for (depth, rows) in layers.iter().enumerate() {
            for (row, cells) in rows.iter().enumerate() {
                for (column, code) in cells.bytes().enumerate() {
                    let state = match code {
                        b'.' => "air",
                        b'g' => "grass_block[snowy=false]",
                        b't' => "short_grass",
                        b'w' => "water[level=0]",
                        b's' => "seagrass",
                        b'u' => "tall_seagrass[half=upper]",
                        b'l' => "tall_seagrass[half=lower]",
                        b'd' => "dirt",
                        b'a' => "sand",
                        _ => unreachable!(),
                    };
                    w.set(f.offset(column as i32 - 4, -(depth as i32), row as i32 - 4), state);
                }
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.624338, 64., 0.458394));
        sim.yaw = 172.608;
        sim.pitch = 65.494;
        sim.selected = 7;
        for (slot, id, n) in [
            (0, "ender_eye", 18), (1, "cooked_beef", 31), (2, "crafting_table", 1),
            (3, "diamond_pickaxe", 1), (4, "dirt", 1), (5, "leaf_litter", 1),
            (8, "acacia_planks", 3),
        ] {
            sim.give(slot, id, n);
        }
        let dest = f.offset(-20, 0, 44).bottom_center();
        let plan = Json::obj().with("kind", "locate").with("freshWorld", true)
            .with("allowBreak", true).with("allowPlace", true);
        (sim, Endgame::solved_for_test(dest), plan)
    }

    #[test]
    fn natural_bank_first_cut_avoids_submerged_grass_and_executes_the_dry_step() {
        let (mut sim, mut policy, plan) = natural_bank();
        let mut s = sim.snapshot();
        s.vehicle_observed = true;
        let f = s.feet();
        assert!(crate::boat::Boat::default().wants(&s, &sim.world, policy.destination.unwrap()));
        let (tool, args) = policy.locate(&s, &sim.world, &plan).unwrap();
        let tread = f.offset(0, -1, -1);
        assert_eq!(tool, "baritone.goto");
        assert_eq!(destination(&args), tread);
        assert_eq!(args.b("allowBreak"), Some(true));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert!(policy.approach_target().is_none());

        // Feed the command through the ordinary executor. Replacing the cell
        // with air or moving the player by hand would mask the stalled cut.
        let mut brain = crate::brain::Brain::new("qa", "bank".into());
        let reply = brain.call(&tool, &args, &s, &sim.world);
        assert_eq!(reply.b("started"), Some(true), "{reply}");
        for _ in 0..120 {
            let controls = brain.tick(&sim.snapshot(), &sim.world);
            sim.apply(&controls);
            let now = sim.snapshot();
            assert!(!now.in_water && !now.in_lava);
            assert!(sim.world.block(f.down()).unwrap().standable());
            if now.on_ground && now.feet() == tread {
                break;
            }
        }
        let landed = sim.snapshot();
        assert!(landed.on_ground && landed.feet() == tread, "{}", brain.nav.status());
        assert_eq!(sim.broken, 1);
        assert_eq!(sim.placed, 0);
        assert!(dry(&sim.world, tread) && can_return(&sim.world, tread, f));
        let (_, next) = policy.locate(&landed, &sim.world, &plan).unwrap();
        assert_eq!(destination(&next).y, tread.y - 1);
        assert_eq!(policy.ocean_report().i("interruptions"), Some(0));
    }

    // Recreate the four observed dry landings before the dirt/stone seam.
    fn fourth_landing() -> (Sim, Endgame, Json) {
        let (mut sim, mut policy, plan) = natural_bank();
        let f = sim.pos.block();
        for (dx, dy, dz) in [(0, -1, -1), (1, -2, -1), (2, -3, -1), (2, -4, 0)] {
            let s = sim.snapshot();
            let (_, args) = policy.locate(&s, &sim.world, &plan).unwrap();
            let to = f.offset(dx, dy, dz);
            assert_eq!(destination(&args), to);
            let m = policy.ocean_move(&s, to).unwrap();
            for p in m.breaks {
                sim.world.set(p, "air");
            }
            sim.pos = to.bottom_center();
            sim.tick += 70;
        }
        (sim, policy, plan)
    }

    #[test]
    fn dirt_over_stone_retains_the_whole_checked_edge_and_old_footing() {
        let (mut sim, mut policy, plan) = fourth_landing();
        let s = sim.snapshot();
        let from = s.feet();
        let (tool, args) = policy.locate(&s, &sim.world, &plan).unwrap();
        assert_eq!(args.b("oceanCut"), Some(true));
        let q = destination(&args);
        assert_eq!(q.y, from.y - 1);
        let edge = policy.ocean_move(&s, q).unwrap();
        assert_eq!(edge.breaks, vec![q.up().up(), q.up(), q]);
        assert_eq!(sim.world.block(q.up()).unwrap().id, "dirt");
        assert_eq!(sim.world.block(from.down()).unwrap().id, "stone");
        assert!(policy.ocean_move(&s, from.down()).is_none());
        let mut stale = s.clone();
        stale.tick += 1;
        assert!(policy.ocean_move(&stale, q).is_none());

        let mut brain = crate::brain::Brain::new("qa", "seam".into());
        assert_eq!(brain.call(&tool, &args, &s, &sim.world).b("started"), Some(true));
        brain.nav.moves = vec![edge];
        brain.nav.segment_complete = true;
        for _ in 0..180 {
            let controls = brain.tick(&sim.snapshot(), &sim.world);
            assert_eq!(brain.nav.replans, 0);
            sim.apply(&controls);
            let now = sim.snapshot();
            assert!(sim.world.block(from.down()).unwrap().standable());
            assert!(!now.in_water && !now.in_lava);
            if now.on_ground && now.feet() == q {
                break;
            }
        }
        assert_eq!(sim.broken, 3);
        assert_eq!(sim.snapshot().feet(), q);
        assert!(can_return(&sim.world, q, from));
    }

    #[test]
    fn blocked_descent_uses_bounded_level_steps_and_keeps_a_return_path() {
        let (mut sim, mut policy, plan) = fourth_landing();
        let f = sim.pos.block();
        // Safe to walk on, forbidden to excavate.
        for x in -5..=5 {
            for z in -5..=5 {
                sim.world.set(f.offset(x, -1, z), "obsidian");
            }
        }
        for _ in 0..3 {
            let s = sim.snapshot();
            let (_, args) = policy.locate(&s, &sim.world, &plan).unwrap();
            let q = destination(&args);
            assert_eq!(q.y, f.y);
            let edge = policy.ocean_move(&s, q).unwrap();
            for cut in edge.breaks {
                assert!(cut.y >= f.y);
                sim.world.set(cut, "air");
            }
            assert!(can_return(&sim.world, q, s.feet()));
            sim.pos = q.bottom_center();
            sim.tick += 50;
        }
        let last = sim.pos.block();
        let back = *policy.room_steps.last().unwrap();
        let (_, walk) = policy.locate(&sim.snapshot(), &sim.world, &plan).unwrap();
        assert_eq!(destination(&walk), back);
        for key in ["allowBreak", "allowPlace", "allowWater", "allowParkour", "allowSprint"] {
            assert_eq!(walk.b(key), Some(false));
        }
        assert_eq!(policy.ocean_cuts, 7);
        assert!(policy.ocean.as_ref().unwrap().dead_ends.is_empty());
        sim.tick += 5;
        assert_eq!(policy.locate(&sim.snapshot(), &sim.world, &plan).unwrap().0, "game.get_state");
        assert_eq!(policy.room_steps.last(), Some(&back));
        sim.pos = back.bottom_center();
        sim.tick += 10;
        // The obsidian shelf is still impassable here. Continue climbing
        // the confirmed trail rather than treating a second walk as a cut.
        let (_, second) = policy.locate(&sim.snapshot(), &sim.world, &plan).unwrap();
        assert_eq!(policy.ocean.as_ref().unwrap().dead_ends, [last]);
        assert_ne!(destination(&second), last);
        assert_eq!(Some(&destination(&second)), policy.room_steps.last());
        assert_eq!(second.b("allowBreak"), Some(false));
        assert_eq!(policy.ocean_report().i("backtracks"), Some(2));
        assert_eq!(policy.ocean_report().i("cuts"), Some(7));
    }

    #[test]
    fn natural_sand_shelf_backtracks_one_tread_then_descends_through_stone() {
        // Translated 7x5 section of eye-shelf6 from two below through four
        // above the tenth landing. The west and south faces border wet
        // sand, and cutting north would undermine a previous tread.
        let layers = [
            ["sssssss", "sssssss", "assssss", "aasssss", "wasddds"],
            ["sssssss", "assssss", "aasssss", "waassss", "wwaddds"],
            ["sssssss", "assssss", "aa.ssss", "waassss", "wwwdddd"],
            ["sssssss", "assssss", "wa..sss", "wwaasss", "wwwwddd"],
            ["ccsssss", "dds.sss", "wd..sss", "wwddddd", "wwwwwwd"],
            ["ccsssss", "wd..sss", "wwd.sss", "wwwdddd", "wwwwwww"],
            ["ds.ssss", "wd..sss", "wwdssss", "wwwdddd", "wwwwwww"],
        ];
        let (mut sim, mut policy, plan) = natural_bank();
        let f = sim.pos.block().offset(3, -10, 4);
        for (layer, rows) in layers.iter().enumerate() {
            for (row, cells) in rows.iter().enumerate() {
                for (col, code) in cells.bytes().enumerate() {
                    let state = match code {
                        b'.' => "air",
                        b's' => "stone",
                        b'w' => "water[level=0]",
                        b'd' => "dirt",
                        b'a' => "sand",
                        b'c' => "coal_ore",
                        _ => unreachable!(),
                    };
                    sim.world.set(f.offset(col as i32 - 2, layer as i32 - 2, row as i32 - 2), state);
                }
            }
        }
        let origin = sim.pos.block();
        let back = f.offset(1, 1, 0);
        policy.room_steps = vec![
            origin, f.offset(-2, 9, -5), f.offset(-1, 8, -5), f.offset(0, 7, -5),
            f.offset(0, 6, -4), f.offset(0, 5, -3), f.offset(0, 4, -2),
            f.offset(0, 3, -1), f.offset(1, 2, -1), back,
        ];
        policy.ocean_cuts = 10;
        policy.ocean = Some(Approach {
            surface: origin.y, origin, steps: 10, pending_cut: Some((back, f, 0)),
            checked: None, dead_ends: vec![], retreat: None, retreats: 0,
            interrupted: 0, setback: None, setbacks: 0,
        });
        sim.pos = f.bottom_center().add(Vec3::new(-0.2, 0., -0.1));
        sim.tick = 70;
        let (_, walk) = policy.locate(&sim.snapshot(), &sim.world, &plan).unwrap();
        assert_eq!(destination(&walk), back);
        assert_eq!(walk.b("allowBreak"), Some(false));
        sim.pos = back.bottom_center();
        sim.tick += 20;
        for dy in [0, -1] {
            let s = sim.snapshot();
            let (_, args) = policy.locate(&s, &sim.world, &plan).unwrap();
            let q = destination(&args);
            assert_eq!(q.y, f.y + dy);
            assert_ne!(q, f);
            let edge = policy.ocean_move(&s, q).unwrap();
            for cut in edge.breaks {
                assert_eq!(sim.world.block(cut).unwrap().id, "stone");
                sim.world.set(cut, "air");
            }
            assert!(can_return(&sim.world, q, s.feet()));
            sim.pos = q.bottom_center();
            sim.tick += 70;
        }
        assert_eq!(policy.ocean.as_ref().unwrap().dead_ends, [f]);
        assert_eq!(policy.ocean_report().i("backtracks"), Some(1));
    }

    #[test]
    fn dead_end_rechecks_the_return_and_bounds_unconfirmed_climbs() {
        let (mut sim, mut policy, plan) = fourth_landing();
        let f = sim.pos.block();
        let back = *policy.room_steps.last().unwrap();
        for (x, z) in [(-1, 0), (1, 0), (0, 1)] {
            sim.world.set(f.offset(x, 0, z), "obsidian");
        }
        for attempt in 1..=8 {
            let (tool, walk) = policy.locate(&sim.snapshot(), &sim.world, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(destination(&walk), back);
            assert_eq!(walk.b("allowBreak"), Some(false));
            assert_eq!(policy.ocean_report().i("backtracks"), Some(attempt));
            assert_eq!(policy.ocean_cuts, 4);
            sim.tick += 41;
            if attempt == 1 {
                sim.world.set(back, "water");
                assert!(policy.locate(&sim.snapshot(), &sim.world, &plan).is_none());
                sim.world.set(back, "air");
            }
        }
        assert!(policy.locate(&sim.snapshot(), &sim.world, &plan).is_none());
        assert!(policy.ocean.as_ref().unwrap().dead_ends.is_empty());
    }

    #[test]
    fn interrupted_cut_retries_are_delayed_and_charge_the_work_budget() {
        let (mut s, w, mut policy, plan) = beach();
        let (_, step) = policy.locate(&s, &w, &plan).unwrap();
        let expected = destination(&step);
        for retry in 1..=3 {
            s.tick += 119;
            assert!(policy.locate(&s, &w, &plan).is_none());
            s.tick += 1;
            let (_, step) = policy.locate(&s, &w, &plan).unwrap();
            assert_eq!(destination(&step), expected);
            assert_eq!(policy.ocean_cuts, 1);
            assert_eq!(policy.room_steps, vec![s.feet()]);
            assert_eq!(policy.ocean.as_ref().unwrap().steps, retry + 1);
        }
        s.tick += 1000;
        assert!(policy.locate(&s, &w, &plan).is_none());
        assert_eq!(policy.room_steps, vec![s.feet()]);
    }

    #[test]
    fn failed_second_tread_rechecks_the_actual_return_before_reissuing() {
        let (mut s, mut w, mut policy, plan) = beach();
        let from = s.feet();
        let (_, step) = policy.locate(&s, &w, &plan).unwrap();
        let q = destination(&step);
        for y in q.y..=from.y + 1 {
            w.set(BlockPos::new(q.x, y, q.z), "air");
        }
        s.pos = q.bottom_center();
        let (_, second) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(policy.room_steps, vec![from, q]);
        s.tick += 140;
        w.set(from, "water");
        assert!(policy.locate(&s, &w, &plan).is_none());
        assert_eq!(policy.room_steps, vec![from]);
        assert_eq!(policy.ocean_cuts, 1);
        w.set(from, "air");
        let (_, retry) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&retry), destination(&second));
        assert_eq!(policy.room_steps, vec![from, q]);
    }

    #[test]
    fn broad_beach_rechecks_a_cancelled_walk_and_never_digs_from_sand() {
        let (mut s, mut w, mut policy, plan) = beach();
        for x in -11..=0 {
            for z in -10..=10 {
                w.set(BlockPos::new(x, 63, z), "sand");
            }
        }
        let (_, first) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(first.b("allowBreak"), Some(false));
        assert_eq!(first.b("allowWater"), Some(false));
        let q = destination(&first);
        assert!(q.x <= -12 && dry(&w, q));
        assert!(policy.locate(&s, &w, &plan).is_none());
        s.tick += 140;
        w.set(q.down(), "sand");
        let (_, retry) = policy.locate(&s, &w, &plan).unwrap();
        let other = destination(&retry);
        assert_ne!(other, q);
        assert!(dry(&w, other));
        assert_eq!(retry.b("allowBreak"), Some(false));
        assert_eq!(policy.ocean_cuts, 0);
        s.pos = other.bottom_center();
        let (_, start) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(destination(&start).y, other.y - 1);
        assert_eq!(policy.ocean_cuts, 1);
    }

    #[test]
    fn stable_inland_start_required_on_sand_and_normal_route_for_a_pond() {
        let (s, mut w, mut policy, plan) = beach();
        w.set(s.feet().down(), "sand");
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(destination(&args).x < 0);
        let mut policy = Endgame::solved_for_test(policy.destination.unwrap());
        w.set(s.feet().down().down(), "air");
        assert!(!policy.shore_approach(&s, &w));
        w.set(s.feet().down(), "stone");
        for (x, z) in [(40, 4), (40, -4)] {
            w.set(BlockPos::new(x, 63, z), "stone");
        }
        assert!(!policy.shore_approach(&s, &w));
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert!(args.get("y").is_none());
    }
}
