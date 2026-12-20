use super::*;
use crate::interact::{clear_pick_in_reach, exposed_hit};
use crate::progression::obsidian;
use crate::path::moves::Region;
use crate::snapshot::Crosshair;
use std::collections::HashSet;

// Standalone searches can skip inaccessible blocks. Missions supply their own
// navigator settings and a single observed block that must never be replaced.
#[derive(Default)]
pub(super) struct Search {
    pub(super) settings: NavSettings,
    pub(super) rejected: HashSet<BlockPos>,
    missed_pick: Option<(BlockPos, u8)>,
    approach: Option<Approach>,
    deferred: VecDeque<Deferred>,
}

// Failed pins retain their real collision and state. A blocked row is
// specific to the stance, so moving off that tile reopens the crop.
struct Deferred {
    stance: BlockPos,
    pos: BlockPos,
    id: String,
    dimension: String,
    until: u64,
}

pub(super) struct Survey<'a> {
    world: &'a dyn BlockView,
    deferred: &'a VecDeque<Deferred>,
    blocked_row: Option<(BlockPos, &'a str)>,
}

impl BlockView for Survey<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        let mut b = self.world.block(p)?;
        if self.deferred.iter().any(|d| d.pos == p && d.id == b.id)
            || self.blocked_row.is_some_and(|(f, id)| b.id == id && f.dist_sqr(p) <= 25)
        {
            b.avoid_break = true;
        }
        Some(b)
    }
    fn min_y(&self) -> i32 {
        self.world.min_y()
    }
    fn max_y(&self) -> i32 {
        self.world.max_y()
    }
    fn state_string(&self, p: BlockPos) -> Option<String> {
        self.world.state_string(p)
    }
}

struct Approach {
    target: BlockPos,
    best: i64,
    remaining: u64,
}

impl Search {
    // Expand from the player. A later shell cannot win once its minimum
    // squared distance exceeds the current best. Preserve y/z/x tie order.
    pub(super) fn nearest(&self, w: &dyn BlockView, origin: BlockPos, blocks: &[String]) -> Option<BlockPos> {
        let mut best = None;
        let mut inner = -1;
        for r in [1_i32, 3, 7, 12, 18, 24] {
            let h = r.min(12);
            for y in -h..=h {
                for z in -r..=r {
                    for x in -r..=r {
                        if x.abs().max(y.abs()).max(z.abs()) <= inner { continue; }
                        let key = (x*x + y*y + z*z, y, z, x);
                        if best.is_some_and(|b| b <= key) { continue; }
                        let p = origin.offset(x, y, z);
                        if !self.rejected.contains(&p) && let Some(b) = w.block(p)
                            && b.breakable() && !b.dangerous
                            && blocks.iter().any(|id| id.strip_prefix("minecraft:").unwrap_or(id) == b.id)
                        {
                            best = Some(key);
                        }
                    }
                }
            }
            if best.is_some_and(|(d, ..)| d < (r+1)*(r+1)) { break; }
            inner = r;
        }
        best.map(|(_, y, z, x)| origin.offset(x, y, z))
    }

    pub(super) fn new(allow_break: bool) -> Self {
        Self {
            settings: NavSettings {
                allow_break,
                allow_place: false,
                allow_water: false,
                allow_parkour: false,
                ..Default::default()
            },
            rejected: HashSet::new(),
            missed_pick: None,
            approach: None,
            deferred: VecDeque::new(),
        }
    }

    pub(super) fn defer(&mut self, s: &Snapshot, pos: BlockPos, id: String) {
        self.deferred.retain(|d| d.pos != pos);
        if self.deferred.len() >= 12 {
            self.deferred.pop_front();
        }
        self.deferred.push_back(Deferred {
            stance: s.feet(),
            pos,
            id,
            dimension: s.dimension.clone(),
            until: s.millis.saturating_add(15_000),
        });
    }

    pub(super) fn survey<'a>(&'a mut self, s: &Snapshot, world: &'a dyn BlockView) -> Survey<'a> {
        self.deferred.retain(|d| {
            d.until > s.millis
                && d.dimension == s.dimension
                && (d.stance == s.feet() || !field_crop(&d.id))
                && world.block(d.pos).is_some_and(|b| d.id == b.id)
        });
        // Seven distinct pins in a village row outlasted the per-pin
        // cooldown. After three local failures from the same tile, let
        // the planner move on instead of cycling through the whole row.
        let f = s.feet();
        let blocked_row = self.deferred.iter().rev().find(|last| {
            field_crop(&last.id) && self.deferred.iter().filter(|d|
                d.id == last.id && d.stance == f && f.dist_sqr(d.pos) <= 25
            ).take(3).count() == 3
        }).map(|last| (f, last.id.as_str()));
        Survey {
            world,
            deferred: &self.deferred,
            blocked_row,
        }
    }

    // Count only navigation ticks actually spent on this target. Walking
    // back and forth under a canopy, tool changes and individual crosshair
    // hits do not constitute progress. Reserve time for slow legitimate digs.
    fn stalled(&mut self, s: &Snapshot, world: &dyn BlockView, target: BlockPos) -> bool {
        let distance = s.feet().dist_sqr(target);
        if self
            .approach
            .as_ref()
            .is_none_or(|a| a.target != target || distance < a.best)
        {
            let ticks = world
                .block(target)
                .and_then(|b| inventory::best_break_ticks(s, &b))
                .unwrap_or(0.);
            self.approach = Some(Approach {
                target,
                best: distance,
                remaining: 120 + ticks.ceil().clamp(0., 600.) as u64,
            });
        }
        let Some(a) = self.approach.as_mut() else { return false };
        a.remaining = a.remaining.saturating_sub(1);
        a.remaining == 0
    }

    pub(super) fn reset_progress(&mut self) {
        self.approach = None;
        self.missed_pick = None;
    }
}

/// Navigation declares arrival as soon as the player crosses a cell
/// boundary. A drop under a one-block roof can still be out of range at
/// that point. Approach the lip while keeping the player's box on land.
pub(super) fn close_pickup(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Controls {
    let p = s.feet();
    if !s.on_ground
        || !drop.is_finite()
        || !w.block(p.down()).is_some_and(|b| b.standable())
        || [p, p.up()].iter().any(|q| {
            w.block(*q)
                .is_none_or(|b| !b.passable() || b.fluid != crate::blocks::Fluid::None)
        })
    {
        return Controls::idle();
    }
    let center = p.bottom_center();
    let delta = drop.sub(center);
    let point = center.add(Vec3::new(delta.x.clamp(-0.18, 0.18), 0., delta.z.clamp(-0.18, 0.18)));
    let to = point.sub(s.pos).horizontal();
    if to.length() < 0.04 {
        return Controls::idle();
    }
    Controls {
        active: true,
        yaw: Some(crate::geom::yaw_of(to)),
        sneak: true,
        forward: 1.,
        ..Controls::idle()
    }
}

// Match the dry planner's liquid and falling-column veto even when a
// visible target or a lower stair tread bypasses PathContext::clear_cost.
// The block below cannot flow uphill. Unknown inward faces fail closed.
fn dry_cut(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.breakable() && !b.dangerous)
        && [
            p.up(),
            p.offset(1, 0, 0),
            p.offset(-1, 0, 0),
            p.offset(0, 0, 1),
            p.offset(0, 0, -1),
        ]
        .into_iter()
        .all(|q| {
            w.block(q)
                .is_some_and(|b| b.fluid == crate::blocks::Fluid::None && (q != p.up() || !b.falls))
        })
}

// A downward ray can reach an ore through a one-block slit. Pickup
// navigation allows no edits, so open the same head cell that traverse_family
// needs to step off the ledge and ascend needs to return to it. Keep the ore
// pinned until the actual world confirms clearance.
fn ore_step(
    w: &dyn BlockView,
    p: BlockPos,
    t: BlockPos,
    settings: &NavSettings,
) -> Result<Option<BlockPos>, &'static str> {
    if p.y != t.y + 1
        || (p.x - t.x).abs() + (p.z - t.z).abs() != 1
        || !w.block(t).is_some_and(|b| b.id.ends_with("_ore"))
    {
        return Ok(None);
    }
    let open = |q| {
        w.block(q)
            .is_some_and(|b| b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
    };
    if !open(t.up())
        || !w.block(t.down()).is_some_and(|b| {
            b.standable()
                && b.collision <= 1.
                && !b.unsafe_floor
                && !b.falls
                && b.fluid == crate::blocks::Fluid::None
        })
    {
        return Err("unsafe ore pickup step");
    }
    let head = t.up().up();
    if open(head) {
        return Ok(None);
    }
    if settings.allow_break
        && !settings.no_break.iter().any(|r| r.contains(head))
        && w.block(head).is_some_and(|b| {
            matches!(
                b.id.as_str(),
                "stone" | "andesite" | "granite" | "diorite" | "tuff" | "deepslate" | "netherrack"
            )
        })
        && dry_cut(w, head)
    {
        Ok(Some(head))
    } else {
        Err("blocked ore pickup step")
    }
}

fn stances(world: &dyn BlockView, t: BlockPos, allow_break: bool) -> Vec<Goal> {
    let mut open = Vec::new();
    let mut dig = Vec::new();
    // The open trunk column beneath a high log can be the only stance
    // with a sightline when leaves surround the tree on every side.
    if world
        .block(t)
        .is_some_and(|b| b.id.ends_with("_log") || b.id.ends_with("_stem"))
        && world
            .block(t.up())
            .is_some_and(|b| !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
    {
        for dy in 2..=5 {
            let p = t.offset(0, -dy, 0);
            if world.block(p.down()).is_some_and(|b| b.standable())
                && [p, p.up()].iter().all(|q| {
                    world
                        .block(*q)
                        .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None)
                })
                && exposed_hit(world, p.bottom_center().add(Vec3::new(0., 1.62, 0.)), t).is_some()
            {
                open.push(Goal::Block(p));
            }
        }
    }
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
        for y in -3..=2 {
            let p = t.offset(x, y, z);
            if !world.block(p.down()).is_some_and(|b| b.standable()) {
                continue;
            }
            let (Some(feet), Some(head)) = (world.block(p), world.block(p.up())) else {
                continue;
            };
            if feet.is_water() || head.is_water() {
                continue;
            }
            if feet.passable() && head.passable() {
                let eye = p.bottom_center().add(Vec3::new(0., 1.62, 0.));
                if exposed_hit(world, eye, t).is_some() {
                    open.push(Goal::Block(p));
                }
            } else if allow_break
                && y == 0
                && (x == 0 || z == 0)
                && (feet.passable() || dry_cut(world, p))
                && (head.passable() || dry_cut(world, p.up()))
            {
                // A covered block can be exposed by clearing the two cells
                // beside it. The path planner checks the actual break costs.
                dig.push(Goal::Block(p));
            }
        }
    }
    if open.is_empty() { dig } else { open }
}

// A ray down a hollow trunk or quarry does not prove we can collect
// the drop. Pickup navigation permits only a one-block descent. Keep
// a dry side exit at item height or verify a reversible step into the cut.
fn pickup_reach(w: &dyn BlockView, t: BlockPos, p: BlockPos) -> bool {
    let open = |q| w.block(q).is_some_and(|b| {
        b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None
    });
    let stable = |q| w.block(q).is_some_and(|b| {
        b.standable() && !b.unsafe_floor && !b.falls && b.fluid == crate::blocks::Fluid::None
    });
    (p.x - t.x).abs() + (p.z - t.z).abs() == 1
        && stable(t.down()) && stable(p.down())
        && (p.y == t.y || (p.y == t.y + 1 && open(t.up()) && open(t.up().up()) && open(p.up().up())))
}

fn pickup_stances(w: &dyn BlockView, t: BlockPos, allow_break: bool) -> Vec<Goal> {
    let mut open = stances(w, t, false);
    open.retain(|g| matches!(g, Goal::Block(p) if pickup_reach(w, t, *p)));
    if !open.is_empty() || !allow_break {
        return open;
    }
    // At a root surrounded by soil, a single authorized side cut can
    // create the missing tread. Never remove the current support.
    for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
        let q = t.offset(x,1,z);
        if pickup_reach(w,t,q)
            && w.block(q).is_some_and(|b| matches!(b.id.as_str(),
                "dirt" | "grass_block" | "coarse_dirt" | "podzol" | "rooted_dirt" | "stone"))
            && dry_cut(w,q)
            && w.block(q.up()).is_some_and(|b| b.passable() && !b.dangerous)
        {
            open.push(Goal::Block(q));
        }
    }
    open
}

// The first stone may be the floor of a narrow stair. If all visible
// ledges are too high, allow the route planner to price a side pocket
// level with the drop. Only plain, dry cover may be removed, never the
// target or current support. Recheck the actual stance before the swing.
fn quarry_stances(w: &dyn BlockView, t: BlockPos, settings: &NavSettings) -> Vec<Goal> {
    let mut goals = pickup_stances(w, t, settings.allow_break);
    if goals.is_empty() && settings.allow_break {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let side = t.offset(dx,0,dz);
            if pickup_reach(w,t,side) && [side,side.up()].into_iter().all(|q| {
                w.block(q).is_some_and(|b| !b.dangerous && b.fluid == crate::blocks::Fluid::None
                    && (b.passable() || (matches!(b.id.as_str(), "stone" | "dirt" | "andesite"
                        | "granite" | "diorite" | "deepslate" | "tuff" | "grass_block")
                        && !settings.no_break.iter().any(|r| r.contains(q)) && dry_cut(w,q))))
            }) {
                goals.push(Goal::Block(side));
            }
        }
    }
    goals
}

// A passable plant can contain the eye and win every client pick while
// the coarse exposure ray sees straight through it. Step out on the same
// level without harvesting the plant or changing the pinned tree. Each
// attempt must strictly reduce distance, so this cannot orbit the trunk.
fn timber_sidestep(s: &Snapshot, w: &dyn BlockView, t: BlockPos) -> Option<BlockPos> {
    let f = s.feet();
    let Some(Crosshair::Block { pos, .. }) = s.crosshair else { return None };
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire || t.y < f.y
        || (pos != f && pos != f.up())
        || !w.block(pos).is_some_and(|b| b.passable() && matches!(b.id.as_str(),
            "short_grass" | "tall_grass" | "fern" | "large_fern"))
        || !w.block(t).is_some_and(|b| b.id.ends_with("_log") || b.id.ends_with("_stem"))
    {
        return None;
    }
    [(1,0),(-1,0),(0,1),(0,-1)].into_iter()
        .map(|(x,z)| f.offset(x,0,z))
        .filter(|&p| p.dist_sqr(t) < f.dist_sqr(t)
            && w.block(p.down()).is_some_and(|b| b.full() && b.standable() && !b.unsafe_floor
                && !b.falls && b.fluid == crate::blocks::Fluid::None)
            && [p,p.up()].into_iter().all(|q| w.block(q).is_some_and(|b| b.is_air()))
            && !s.entities.iter().any(|e| e.alive && e.short_kind() != "item"
                && crate::geom::Aabb::entity(p.bottom_center(),0.6,1.8).intersects(&e.aabb()))
            && exposed_hit(w, p.bottom_center().add(Vec3::new(0.,1.62,0.)), t).is_some())
        .min_by_key(|p| p.dist_sqr(t))
}

fn field_crop(id: &str) -> bool {
    matches!(id, "wheat" | "carrots" | "potatoes" | "beetroots" | "melon" | "hay_block")
}

// Aim above the nearer row for full-height produce. Keep short plants
// inside their selection shape. The live pick must still match the pin.
fn field_aim(w: &dyn BlockView, eye: Vec3, t: BlockPos) -> Option<Vec3> {
    let h = match w.block(t)?.id.as_str() {
        "wheat" if w.state_string(t)?.contains("age=7") => 0.9,
        "melon" | "hay_block" => 0.9,
        "carrots" | "potatoes" | "beetroots" => 0.4,
        _ => return None,
    };
    let hit = t.bottom_center().add(Vec3::new(0., h, 0.));
    clear_pick_in_reach(w, eye, t, hit, 4.2).then_some(hit)
}

// Tall grass can fill the eye cell; a nearer crop can also intercept the
// centre ray. Walk up to three level cells to a clear, closer picking
// stance. Do not jump on farmland, break the obstruction or change pins.
fn field_sidestep(s: &Snapshot, w: &dyn BlockView, t: BlockPos) -> Option<BlockPos> {
    let f = s.feet();
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire || f.y != t.y
        || !w.block(t).is_some_and(|b| field_crop(&b.id) && b.breakable())
        || !w.block(t.up()).is_some_and(|b| b.is_air())
    {
        return None;
    }
    let plant = |p| w.block(p).is_some_and(|b| b.passable() && (field_crop(&b.id)
        || matches!(b.id.as_str(), "short_grass" | "tall_grass" | "fern" | "large_fern")));
    if !plant(s.eye().block())
        && !matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos != t && plant(pos))
    {
        return None;
    }
    let mut best = None;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for n in 1..=3 {
            let p = f.offset(dx * n, 0, dz * n);
            if p == t || !w.block(p.down()).is_some_and(|b| b.full() && b.standable()
                && !b.falls && b.fluid == crate::blocks::Fluid::None)
                || ![p, p.up()].into_iter().all(|q| w.block(q).is_some_and(|b|
                    b.passable() && b.fluid == crate::blocks::Fluid::None))
                || s.entities.iter().any(|e| e.alive && e.short_kind() != "item"
                    && crate::geom::Aabb::entity(p.bottom_center(), 0.6, 1.8).intersects(&e.aabb()))
            {
                break;
            }
            let distance = p.dist_sqr(t);
            let eye = p.bottom_center().add(Vec3::new(0., 1.62, 0.));
            if distance <= 5 && distance < f.dist_sqr(t)
                && w.block(p).is_some_and(|b| b.is_air())
                && (p.x.min(t.x)..=p.x.max(t.x)).all(|x| (p.z.min(t.z)..=p.z.max(t.z)).all(|z|
                    w.block(BlockPos::new(x, p.y + 1, z)).is_some_and(|b| b.is_air())))
                && field_aim(w, eye, t).is_some_and(|hit| distance <= 2 || hit.y > t.y as f64 + 0.8)
            {
                let key = (distance, n, p);
                if best.is_none_or(|old| key < old) { best = Some(key); }
            }
        }
    }
    best.map(|(_, _, p)| p)
}

pub(super) fn aim(s: &Snapshot, world: &dyn BlockView, t: BlockPos, hit: Vec3) -> Controls {
    let mut c = Controls {
        active: true,
        ..Controls::idle()
    };
    if let Some(i) = world.block(t).and_then(|b| inventory::best_tool_for(s, &b))
        && i != s.selected as usize
    {
        (c.select, c.inventory) = inventory::hold(s, i, inventory::staging_slot(s));
        return c;
    }
    let (yaw, pitch) = crate::geom::look_angles(s.eye(), hit);
    c.yaw = Some(yaw);
    c.pitch = Some(pitch);
    c.attack_hold = matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos == t);
    c
}

impl Brain {
    pub(super) fn reject_mine_target(&mut self, t: BlockPos, reason: &str) -> Controls {
        self.nav.stop();
        self.mining.reset_progress();
        self.trace(
            "mine_target_unreachable",
            Json::obj().with("pos", t.arr()).with("reason", reason),
        );
        if let Some(NavTask::Mine { target, mined, .. }) = &mut self.nav_task {
            if self.mission.is_none() && self.mining.rejected.len() < 32 {
                self.mining.rejected.insert(t);
                *target = None;
            } else {
                let count = *mined;
                self.nav_task = None;
                self.event(
                    "mine_failed",
                    Json::obj()
                        .with("pos", t.arr())
                        .with("reason", reason)
                        .with("mined", count),
                );
            }
        }
        Controls::idle()
    }

    pub(super) fn mine_block(&mut self, s: &Snapshot, world: &dyn BlockView, t: BlockPos) -> Controls {
        let support = s.feet().down();
        if s.in_water || s.eye_in_water || s.in_lava || !dry_cut(world, t) {
            return self.reject_mine_target(t, "unsafe or unobserved mining face");
        }
        if self.mining.stalled(s, world, t) {
            return self.reject_mine_target(t, "mining approach made no progress");
        }
        // A moving eye can see through a one-tick gap in the leaves. Let
        // the chosen stance finish instead of stopping and restarting a path.
        let walking_to_stance = self.nav.active() && matches!(self.nav.goal, Some(Goal::Any(_)));
        let low = self.mission.is_some() && t.y < s.feet().y;
        let block = low.then(|| world.block(t)).flatten();
        let low_timber = block.as_ref().is_some_and(|b| b.id.ends_with("_log") || b.id.ends_with("_stem"));
        let low_stone = block.is_some_and(|b| matches!(b.id.as_str(),
            "stone" | "cobblestone" | "deepslate" | "cobbled_deepslate" | "blackstone"));
        // Water or a neighboring dig can expose lava during the long
        // break animation. Never rely on the original survey alone.
        let cooled = self.mission.is_some() && world.block(t).is_some_and(|b| b.id == "obsidian");
        if cooled && !obsidian::safe(world, t) {
            return self.reject_mine_target(t, "obsidian lost its dry pickup floor");
        }
        let needs_step = low_timber || low_stone;
        let at_stance = if cooled { obsidian::stance(world,t,s.feet()) }
            else { !needs_step || pickup_reach(world,t,s.feet()) };
        // Arrival is cell-based. On the last stair we can be beside the
        // pinned face for several ticks before ground contact. Don't discard
        // that sole stance as already tried. Recheck the actual ray and
        // support on landing; stalled() above still bounds the wait.
        if !s.on_ground && s.vel.y <= 0. && at_stance {
            let feet = s.feet();
            let settling_beside_face = feet.y == t.y && feet.dist_sqr(t) == 1
                && world.block(support).is_some_and(|b| b.full() && b.standable()
                    && !b.unsafe_floor && b.fluid == crate::blocks::Fluid::None)
                && exposed_hit(world, Vec3::new(s.pos.x, feet.y as f64 + 1.62, s.pos.z), t).is_some();
            if low_stone || cooled || settling_beside_face {
                return Controls::idle();
            }
        }
        if !walking_to_stance
            && at_stance
            && s.on_ground
            && support != t
            && world.block(support).is_some_and(|b| b.standable())
            && let Some(hit) = exposed_hit(world, s.eye(), t)
        {
            self.nav.stop();
            let (face, hit) = if self.mission.is_some() {
                match ore_step(world, s.feet(), t, &self.nav.settings) {
                    Ok(Some(head)) => {
                        let Some(look) = exposed_hit(world, s.eye(), head) else {
                            return self.reject_mine_target(t, "ore step headroom out of reach");
                        };
                        (head, look)
                    }
                    Ok(None) => (t, hit),
                    Err(reason) => return self.reject_mine_target(t, reason),
                }
            } else {
                (t, hit)
            };
            let hit = field_aim(world, s.eye(), face).unwrap_or(hit);
            let controls = aim(s, world, face, hit);
            if controls.attack_hold || controls.pitch.is_none() {
                self.mining.missed_pick = None;
            } else {
                // The client uses actual selection shapes. A shape, entity or
                // stale block may still disagree with the grid ray. Do not
                // spend the entire mission deadline staring at a blocked face.
                let misses = match self.mining.missed_pick {
                    Some((p, n)) if p == face => n + 1,
                    _ => 1,
                };
                if misses == 2 && face == t
                    && let Some((stand, event)) = timber_sidestep(s, world, t)
                        .map(|p| (p, "timber_pick_obstructed"))
                        .or_else(|| field_sidestep(s, world, t).map(|p| (p, "field_pick_obstructed")))
                {
                    let settings = NavSettings {
                        allow_break: false, allow_place: false, allow_parkour: false,
                        allow_water: false, allow_sprint: false, max_fall: 0,
                        ..self.nav.settings.clone()
                    };
                    self.mining.missed_pick = None;
                    self.nav.start(Goal::Any(vec![Goal::Block(stand)]), settings);
                    self.trace(event, Json::obj()
                        .with("target",t.arr()).with("stand",stand.arr()));
                    return self.nav.tick(s, world);
                }
                if misses >= 20 {
                    self.mining.missed_pick = None;
                    return self.reject_mine_target(t, "crosshair did not acquire mining target");
                }
                self.mining.missed_pick = Some((face, misses));
            }
            return controls;
        }
        self.mining.missed_pick = None;
        // If the route descends twice into the same column, clear the
        // lower cell from the ledge before it becomes our support.
        if self.nav.active()
            && self.nav.settings.allow_break
            && s.on_ground
            && let Some(step) = self.nav.moves.get(self.nav.index)
            && let Some(next) = self.nav.moves.get(self.nav.index + 1)
            && next.kind == crate::path::MoveKind::Downward
            && next.to == step.to.down()
            && s.feet().y - next.to.y <= self.nav.settings.max_fall
            && world.block(next.to.down()).is_some_and(|b| b.standable())
            && next.to != support
            && next.to != t
            && next.breaks.contains(&next.to)
            && world.block(step.to).is_some_and(|b| b.passable())
            && world.block(next.to).is_some_and(|b| !b.passable())
            && dry_cut(world, next.to)
            && let Some(hit) = exposed_hit(world, s.eye(), next.to)
        {
            return aim(s, world, next.to, hit);
        }
        if let NavState::Failed(reason) = self.nav.state.clone() {
            return self.reject_mine_target(t, &reason);
        }
        // Replace GetTo before its first tick, including mission starts.
        // GetTo accepts standing directly on top of the target.
        if !self.nav.active() || matches!(self.nav.goal, Some(Goal::GetTo(_))) {
            let mut settings = self.nav.settings.clone();
            let mut goals = match self.nav.goal.take() {
                Some(Goal::Any(previous)) => previous,
                _ if cooled => obsidian::goals(world, t),
                _ if low_stone => quarry_stances(world, t, &settings),
                _ if low_timber => pickup_stances(world, t, settings.allow_break),
                _ => stances(world, t, settings.allow_break),
            };
            if cooled {
                settings.allow_break = false;
                settings.allow_place = false;
                settings.allow_sprint = false;
                settings.max_fall = 1;
                goals.retain(|g| matches!(g, Goal::Block(p) if obsidian::stance(world,t,*p)));
            }
            if needs_step {
                settings.max_fall = 1;
                settings.allow_place = false;
                goals.retain(|g| matches!(g, Goal::Block(p) if pickup_reach(world, t, *p)));
            }
            goals.retain(|g| !g.is_in_goal(s.feet()));
            if goals.is_empty() {
                return self.reject_mine_target(t, "no safe mining stance");
            }
            for p in [t, support] {
                let region = Region::new(p, p);
                if !settings.no_break.contains(&region) {
                    settings.no_break.push(region);
                }
            }
            self.nav.start(Goal::Any(goals), settings);
        }
        let mut c = self.nav.tick(s, world);
        if c.attack_hold {
            // A route can outlive a fluid update. Check the actual picked
            // block too, including cover intercepted above a stair tread.
            let Some(Crosshair::Block { pos, .. }) = s.crosshair else {
                c.attack_hold = false;
                return c;
            };
            if pos == support || pos == t || !dry_cut(world, pos)
                || self.nav.moves.get(self.nav.index).is_none_or(|m| m.breaks.contains(&support))
            {
                return self.reject_mine_target(t, "unsafe approach cut or support");
            }
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn nearest_stops_locally_and_preserves_ties_across_shells() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<u32>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get()+1);
                self.0.block(p)
            }
        }
        let mut w = Count(GridWorld::flat(), Cell::new(0));
        let mut search = Search::default();
        let f = BlockPos::new(0, 80, 0);
        let ids = ["minecraft:iron_ore".to_owned()];
        let local = f.offset(1, 0, 0);
        let corner = f.offset(3, 3, 0);
        let tie = f.offset(1, -4, 1);
        let far = f.offset(-24, -12, 24);
        for p in [local, corner, tie, far] { w.0.set(p, "iron_ore"); }
        assert_eq!(search.nearest(&w, f, &ids), Some(local));
        assert!(w.1.get() <= 27);
        search.rejected.insert(local);
        assert_eq!(search.nearest(&w, f, &ids), Some(tie));
        search.rejected.extend([tie, corner]);
        assert_eq!(search.nearest(&w, f, &ids), Some(far));
    }

    fn start(sim: &Sim, id: &str, allow_break: bool) -> Brain {
        let mut b = Brain::new("test", "epoch".into());
        b.call(
            "baritone.mine",
            &Json::obj().with("blocks", vec![id]).with("allowBreak", allow_break),
            &sim.snapshot(),
            &sim.world,
        );
        b
    }

    fn run(b: &mut Brain, sim: &mut Sim, t: BlockPos) {
        for _ in 0..240 {
            let s = sim.snapshot();
            let support = s.feet().down();
            let before = sim.world.state(support);
            let c = b.navigate(&s, &sim.world);
            if c.attack_hold {
                assert_ne!(support, t);
                assert!(matches!(s.crosshair, Some(Crosshair::Block { pos, .. }) if pos == t));
            }
            sim.apply(&c);
            assert_eq!(sim.world.state(support), before);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert!(sim.world.block(t).unwrap().is_air(), "{:?} {}", sim.pos, b.nav.status());
        assert_eq!(sim.broken, 1);
        assert!(b.events.events.iter().any(|e| e.kind == "mine_completed"));
    }

    #[test]
    fn mission_steps_off_the_final_obsidian_and_stops_on_substrate_change() {
        let mut sim = Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5));
        let t = sim.snapshot().feet().down();
        sim.world.set(t,"obsidian");
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "obsidian", 9);
        let mut b = Brain::new("test","epoch".into());
        let args = Json::obj().with("goal","resource").with("item","obsidian")
            .with("count",10).with("allowBreak",true).with("allowPlace",true).with("pinnedGather",true);
        let s=sim.snapshot();
        b.mission_start(&args,&s,&sim.world);
        b.mission_tick(&s,&sim.world);
        assert!(matches!(b.nav_task,Some(NavTask::Mine{target:Some(p),..}) if p==t));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        for _ in 0..100 {
            let s=sim.snapshot();
            let c=b.navigate(&s,&sim.world);
            if c.attack_hold {
                assert_ne!(s.feet().down(),t);
                assert!(matches!(s.crosshair,Some(Crosshair::Block {pos,..}) if pos==t));
                sim.apply(&c);
                sim.world.set(t.down(),"lava");
                assert!(!b.navigate(&sim.snapshot(),&sim.world).attack_hold);
                assert!(b.nav_task.is_none());
                assert_eq!(sim.broken,0);
                return;
            }
            sim.apply(&c);
        }
        panic!("no dry side approach at {:?} {}",sim.pos,b.nav.status());
    }

    #[test]
    fn visible_ore_stops_on_live_liquid_or_falling_roof_update() {
        for (hazard, shift) in [
            ("water", (1, 0, 0)),
            ("water[level=1]", (0, 1, 0)),
            ("oak_stairs[waterlogged=true]", (0, 0, -1)),
            ("lava", (0, 0, 1)),
            ("gravel", (0, 1, 0)),
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let t = BlockPos::new(2, 64, 0);
            sim.world.set(t, "iron_ore");
            sim.give(0, "stone_pickaxe", 1);
            let mut b = start(&sim, "iron_ore", true);
            let mut s = sim.snapshot();
            s.crosshair = Some(Crosshair::Block {
                pos: t,
                face: [-1, 0, 0],
            });
            assert!(b.navigate(&s, &sim.world).attack_hold);
            sim.world.set(t.offset(shift.0, shift.1, shift.2), hazard);
            s.tick += 1;
            assert!(!b.navigate(&s, &sim.world).attack_hold, "{hazard}");
            assert!(b.mining.rejected.contains(&t));
            assert_eq!(sim.world.state(t), "iron_ore");
        }
    }

    #[test]
    fn dry_search_skips_flooded_source_and_still_mines_exposed_ore() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let wet = BlockPos::new(1, 64, 0);
        let dry = BlockPos::new(0, 64, 3);
        sim.world.set(wet, "iron_ore");
        sim.world.set(wet.up(), "water");
        sim.world.set(dry, "iron_ore");
        sim.give(0, "stone_pickaxe", 1);
        let mut b = start(&sim, "iron_ore", true);
        assert!(!b.mining.settings.allow_water);
        run(&mut b, &mut sim, dry);
        assert_eq!(sim.world.state(wet), "iron_ore");
    }

    #[test]
    fn preclear_of_a_lower_stair_rechecks_the_aquifer_even_before_walking() {
        use crate::path::{Move, MoveKind};
        for flooded in [false, true] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let f = sim.pos.block();
            let upper = f.offset(1, 0, 0);
            let lower = upper.down();
            let t = f.offset(4, -2, 0);
            sim.world.set(t, "iron_ore");
            if flooded {
                sim.world.set(lower.offset(0, 0, 1), "water");
            }
            sim.give(0, "stone_pickaxe", 1);
            let mut b = start(&sim, "iron_ore", true);
            b.nav.start(
                Goal::Any(vec![Goal::Block(t.up())]),
                b.mining.settings.clone(),
            );
            b.nav.moves = vec![
                Move {
                    from: f,
                    to: upper,
                    kind: MoveKind::Traverse,
                    breaks: vec![],
                    cost: 1.,
                    place: None,
                    sprint: false,
                },
                Move {
                    from: upper,
                    to: lower,
                    kind: MoveKind::Downward,
                    breaks: vec![lower],
                    cost: 1.,
                    place: None,
                    sprint: false,
                },
            ];
            let mut s = sim.snapshot();
            s.crosshair = Some(Crosshair::Block {
                pos: lower,
                face: [0, 1, 0],
            });
            let c = b.mine_block(&s, &sim.world, t);
            assert_eq!(c.attack_hold, !flooded);
            assert_eq!(sim.broken, 0);
        }
    }

    #[test]
    fn tall_grass_inside_the_eye_moves_to_dry_ground_before_cutting_the_same_tree() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let f = BlockPos::new(0,64,0);
            let t = f.offset(dx*4,0,dz*4);
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(
                0.5-0.228*dx as f64,64.,0.5-0.228*dz as f64));
            sim.world.set(f,"minecraft:tall_grass[half=lower]");
            sim.world.set(f.up(),"minecraft:tall_grass[half=upper]");
            for y in 0..=4 {
                sim.world.set(t.offset(0,y,0),"minecraft:oak_log[axis=y]");
            }
            let mut b = start(&sim,"oak_log",false);
            for _ in 0..2 {
                let mut s = sim.snapshot();
                // The coarse simulation ignores selection shapes of plants.
                // Reproduce the observed upper-half pick inside tall grass.
                s.crosshair = Some(Crosshair::Block {pos:f.up(),face:[-dx,0,-dz]});
                let c = b.navigate(&s,&sim.world);
                assert!(!c.attack_hold && !c.attack_click && !c.use_click);
                sim.apply(&c);
            }
            assert!(b.nav.goal.as_ref().is_some_and(|g| g.is_in_goal(f.offset(dx,0,dz))));
            assert!(!b.nav.settings.allow_place && !b.nav.settings.allow_break);
            run(&mut b,&mut sim,t);
            assert_eq!(sim.world.block(f.up()).unwrap().id,"tall_grass");
            assert_eq!(sim.world.block(t.up()).unwrap().id,"oak_log");
        }
    }

    #[test]
    fn timber_sidestep_requires_a_real_grass_pick_and_open_safe_lane() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
        let f = sim.pos.block();
        let t = f.offset(4,1,0);
        let stand = f.offset(1,0,0);
        sim.world.set(t,"oak_log");
        sim.world.set(f.up(),"tall_grass[half=upper]");
        let mut s = sim.snapshot();
        s.crosshair = None;
        assert_eq!(timber_sidestep(&s,&sim.world,t),None);
        s.crosshair = Some(Crosshair::Block {pos:f.up(),face:[-1,0,0]});
        assert_eq!(timber_sidestep(&s,&sim.world,t),Some(stand));
        for (p,id) in [(stand,"water"),(stand.up(),"oak_leaves"),(stand.down(),"lava"),
                       (stand.down(),"air"),(stand.down(),"gravel"),(t,"diamond_ore"),
                       (f.up(),"wheat"),(stand.offset(1,1,0),"stone")] {
            let mut world = sim.world.clone();
            world.set(p,id);
            assert_eq!(timber_sidestep(&s,&world,t),None,"{id}");
        }
    }

    #[test]
    fn field_pick_leaves_tall_grass_for_the_same_wheat_pin_in_every_rotation() {
        // B6 sat inside both grass halves with a short grass buffer
        // between it and a bare tile on the edge of the wheat row.
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let f = sim.pos.block();
            let stand = f.offset(2 * dx, 0, 2 * dz);
            let t = stand.offset(dz, 0, -dx);
            sim.world.set(f, "tall_grass[half=lower]");
            sim.world.set(f.up(), "tall_grass[half=upper]");
            sim.world.set(f.offset(dx, 0, dz), "short_grass");
            sim.world.set(t, "wheat[age=7]");
            sim.world.set(t.down(), "farmland[moisture=7]");
            let mut b = start(&sim, "wheat", false);
            for _ in 0..2 {
                let mut s = sim.snapshot();
                s.crosshair = Some(Crosshair::Block { pos: f.up(), face: [0, 1, 0] });
                let c = b.navigate(&s, &sim.world);
                assert!(!c.attack_hold && !c.jump && !c.use_click);
                sim.apply(&c);
            }
            assert!(b.nav.goal.as_ref().is_some_and(|g| g.is_in_goal(stand)));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert!(matches!(b.nav_task, Some(NavTask::Mine { target: Some(p), .. }) if p == t));
            // Sim's solid-block ray ignores plants. Replay a client pick
            // on the target only once navigation reaches the open tile.
            let mut swung = false;
            for _ in 0..40 {
                let mut s = sim.snapshot();
                let clear = s.feet() == stand;
                let pos = if clear { t } else { f.up() };
                s.crosshair = Some(Crosshair::Block { pos, face: [0, 1, 0] });
                let c = b.navigate(&s, &sim.world);
                assert!(!c.jump && !c.attack_click && !c.use_click);
                if c.attack_hold {
                    assert!(clear);
                    swung = true;
                    break;
                }
                sim.apply(&c);
            }
            assert!(swung, "did not reacquire wheat from {stand:?}");
            assert_eq!(sim.broken, 0);
        }
    }

    #[test]
    fn field_pick_rejects_unsafe_lanes_and_keeps_crop_height_in_shape() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let f = sim.pos.block();
        let stand = f.offset(-2, 0, 0);
        let lane = f.offset(-1, 0, 0);
        let t = stand.offset(-2, 0, 0);
        sim.world.set(f.up(), "tall_grass[half=upper]");
        sim.world.set(lane, "short_grass");
        sim.world.set(t, "wheat[age=7]");
        sim.world.set(t.offset(1, 0, 0), "wheat[age=7]");
        let s = sim.snapshot();
        assert_eq!(field_sidestep(&s, &sim.world, t), Some(stand));
        for (p, id) in [(lane, "water"), (lane.down(), "air"), (lane.down(), "gravel"),
            (stand, "lava"), (stand.up(), "stone"), (stand.down(), "farmland"),
            (t, "oak_log"), (t.offset(1, 1, 0), "tall_grass[half=upper]")]
        {
            let mut w = sim.world.clone();
            w.set(p, id);
            assert_eq!(field_sidestep(&s, &w, t), None, "{id}");
        }
        let eye = stand.bottom_center().add(Vec3::new(0., 1.62, 0.));
        for (id, height) in [("wheat[age=7]", 0.9), ("potatoes[age=7]", 0.4),
            ("carrots[age=7]", 0.4), ("beetroots[age=3]", 0.4)]
        {
            sim.world.set(t, id);
            assert_eq!(field_aim(&sim.world, eye, t).unwrap().y, t.y as f64 + height);
        }
    }

    #[test]
    fn field_retries_exhaust_the_local_row_then_reopen_after_movement_or_expiry() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        let f = s.feet();
        let mut search = Search::default();
        let next = f.offset(4, 0, 1);
        let other = f.offset(3, 0, 2);
        let far = f.offset(7, 0, 0);
        sim.world.set(next, "wheat[age=7]");
        sim.world.set(other, "carrots[age=7]");
        sim.world.set(far, "wheat[age=7]");
        for n in 1..=3 {
            let pin = f.offset(n, 0, 1);
            sim.world.set(pin, "wheat[age=7]");
            search.defer(&s, pin, "wheat".into());
            s.millis += 2600;
            let view = search.survey(&s, &sim.world);
            assert_eq!(view.block(next).unwrap().avoid_break, n == 3);
            assert!(!view.block(other).unwrap().avoid_break);
            assert!(!view.block(far).unwrap().avoid_break);
            assert!(sim.world.block(next).unwrap().breakable());
        }
        let stone = f.down();
        search.defer(&s, stone, "stone".into());
        assert!(search.survey(&s, &sim.world).block(next).unwrap().avoid_break);
        s.pos.x += 1.;
        let view = search.survey(&s, &sim.world);
        assert!(!view.block(next).unwrap().avoid_break);
        assert!(view.block(stone).unwrap().avoid_break);
        search.defer(&s, next, "wheat".into());
        s.millis += 15_000;
        assert!(search.survey(&s, &sim.world).block(next).unwrap().breakable());
    }

    #[test]
    fn stuck_crosshair_times_out_without_swinging_at_the_wrong_block() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.42));
        let t = BlockPos::new(0, 64, 1);
        sim.world.set(t, "oak_log");
        sim.world.set(t.up(), "dirt");
        let mut b = start(&sim, "oak_log", false);
        let mut s = sim.snapshot();
        s.crosshair = Some(Crosshair::Block {
            pos: t.up(),
            face: [0, 0, -1],
        });
        for _ in 0..20 {
            s.tick += 1;
            let controls = b.navigate(&s, &sim.world);
            assert!(!controls.attack_hold && !controls.attack_click);
        }
        assert!(b.mining.rejected.contains(&t));
    }

    #[test]
    fn canopy_log_reached_from_empty_trunk_column() {
        let mut w = GridWorld::flat();
        let target = BlockPos::new(0, 67, 0);
        for dx in -1..=1 {
            for dz in -1..=1 {
                w.set(target.offset(dx, -1, dz), "spruce_leaves");
            }
        }
        w.set(target.down(), "air");
        w.set(target, "spruce_log");
        let mut sim = Sim::new(w, Vec3::new(2.5, 64., 1.5));
        let mut b = start(&sim, "spruce_log", false);
        run(&mut b, &mut sim, target);
        assert_eq!(sim.broken, 1);
    }

    #[test]
    fn repeated_transient_picks_cannot_reset_a_stalled_approach() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let t = BlockPos::new(1, 64, 0);
        sim.world.set(t, "oak_log");
        let mut b = start(&sim, "oak_log", false);
        for tick in 0..230 {
            let mut s = sim.snapshot();
            s.tick = tick;
            if tick % 3 == 0 {
                s.crosshair = Some(Crosshair::Block {
                    pos: t,
                    face: [-1, 0, 0],
                });
            }
            b.navigate(&s, &sim.world);
            if b.mining.rejected.contains(&t) {
                return;
            }
        }
        panic!("stalled target retained");
    }

    #[test]
    fn failed_pickup_route_is_not_reset_before_failure_is_seen() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let t = BlockPos::new(2, 64, 0);
        sim.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:item".into(),
            alive: true,
            pos: t.bottom_center(),
            ..Default::default()
        });
        let mut b = Brain::new("test", "epoch".into());
        b.nav_task = Some(NavTask::Mine {
            blocks: vec!["minecraft:stone".into()],
            quantity: 1,
            mined: 1,
            target: None,
            mined_at: vec![t],
            collecting: Some((0, Some(t))),
        });
        b.nav.state = NavState::Failed("no_path".into());
        let mut s = sim.snapshot();
        s.millis = 1000;
        b.navigate(&s, &sim.world);
        assert!(!b.nav.active());
        b.navigate(&s, &sim.world);
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn far_drop_under_low_packed_ice_is_picked_from_the_last_open_cell() {
        let mut w = GridWorld::flat();
        w.ground = 135;
        let t = BlockPos::new(22, 135, -15);
        let edge = t.offset(0, 0, 1);
        for dx in -1..=1 {
            for dz in -1..=1 {
                if (dx, dz) != (0, 1) {
                    w.set(t.offset(dx, 1, dz), "packed_ice");
                }
            }
        }
        let drop = Vec3::new(22.5, 135., -14.89);
        assert_eq!(pickup_position(&w, drop), edge);
        let mut sim = Sim::new(w, Vec3::new(22.5, 135., -13.04));
        for _ in 0..15 {
            let c = close_pickup(&sim.snapshot(), &sim.world, drop);
            assert!(!c.attack_hold && !c.jump);
            sim.apply(&c);
            assert_eq!(sim.snapshot().feet(), edge);
        }
        assert!((sim.pos.z - drop.z).abs() < 1.3, "{:?}", sim.pos);
    }

    #[test]
    fn steps_off_surface_stone_before_attacking() {
        let mut w = GridWorld::flat();
        w.ground = 86;
        let t = BlockPos::new(811, 85, 796);
        let mut sim = Sim::new(w, Vec3::new(811.3, 86., 796.5));
        sim.give(2, "minecraft:stone_pickaxe", 1);
        let mut b = start(&sim, "stone", false);
        run(&mut b, &mut sim, t);
    }

    #[test]
    fn steps_down_and_aims_at_exposed_log_side_under_cover() {
        let mut w = GridWorld::flat();
        w.ground = 74;
        let t = BlockPos::new(98, 74, -191);
        w.set(t, "oak_log");
        w.set(t.up(), "dirt");
        let mut sim = Sim::new(w, Vec3::new(98.57, 76., -190.66));
        sim.give(0, "minecraft:stone_axe", 1);
        let mut b = start(&sim, "oak_log", false);
        run(&mut b, &mut sim, t);
        assert_eq!(sim.world.state(t.up()), "dirt");
    }

    #[test]
    fn skips_sealed_target_without_reselecting_it() {
        let mut w = GridWorld::flat();
        let buried = BlockPos::new(0, 62, 0);
        let other = BlockPos::new(3, 64, 0);
        w.set(buried, "oak_log");
        w.set(other, "oak_log");
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        let mut b = start(&sim, "oak_log", false);
        run(&mut b, &mut sim, other);
        assert!(b.mining.rejected.contains(&buried));
    }

    #[test]
    fn pinned_ore_opens_the_pickup_step_before_breaking_the_vein() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.31, 64., 0.5));
        let t = BlockPos::new(-1, 63, 0);
        let head = t.up().up();
        sim.world.set(t, "iron_ore");
        sim.world.set(head, "stone");
        sim.world.set(head.up(), "andesite");
        sim.give(0, "stone_pickaxe", 1);
        let mut s = sim.snapshot();
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(
            &Json::obj()
                .with("goal", "route")
                .with("waypoints", vec![Json::obj().with("pos", t.arr())]),
            &s,
            &sim.world,
        );
        assert!(b.mission.is_some());
        b.nav.start(
            Goal::GetTo(t),
            NavSettings {
                allow_break: true,
                ..Default::default()
            },
        );
        s.crosshair = Some(Crosshair::Block {
            pos: t,
            face: [0, 1, 0],
        });
        assert!(exposed_hit(&sim.world, s.eye(), t).is_some());
        assert!(!b.mine_block(&s, &sim.world, t).attack_hold);
        s.crosshair = Some(Crosshair::Block {
            pos: head,
            face: [1, 0, 0],
        });
        assert!(b.mine_block(&s, &sim.world, t).attack_hold);
        sim.world.set(head, "air");
        assert!(!b.mine_block(&s, &sim.world, t).attack_hold);
        s.crosshair = Some(Crosshair::Block {
            pos: t,
            face: [0, 1, 0],
        });
        assert!(b.mine_block(&s, &sim.world, t).attack_hold);
    }

    #[test]
    fn ore_step_respects_protection_and_rechecks_live_hazards() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            let p = BlockPos::new(0, 64, 0);
            let t = p.offset(x, -1, z);
            let head = t.up().up();
            w.set(t, "deepslate_iron_ore");
            w.set(head, "deepslate");
            let mut settings = NavSettings {
                allow_break: false,
                ..Default::default()
            };
            assert!(ore_step(&w, p, t, &settings).is_err());
            settings.allow_break = true;
            settings.no_break.push(Region::new(head, head));
            assert!(ore_step(&w, p, t, &settings).is_err());
            settings.no_break.clear();
            assert_eq!(ore_step(&w, p, t, &settings), Ok(Some(head)));
            for hazard in ["water", "gravel", "lava"] {
                w.set(head.up(), hazard);
                assert!(ore_step(&w, p, t, &settings).is_err());
            }
            w.set(head.up(), "air");
            w.set(head, "furnace");
            assert!(ore_step(&w, p, t, &settings).is_err());
            w.set(head, "air");
            assert_eq!(ore_step(&w, p, t, &settings), Ok(None));
            w.set(t.down(), "air");
            assert!(ore_step(&w, p, t, &settings).is_err());
        }
    }

    #[test]
    fn quarry_pin_needs_a_reversible_pickup_before_breaking_from_above() {
        for depth in [2,3] {
            let mut w = GridWorld::flat();
            let t = BlockPos::new(0,64-depth,0);
            for y in t.y+1..64 { w.set(BlockPos::new(0,y,0),"air"); }
            let mut sim = Sim::new(w, Vec3::new(1.3,64.,0.5));
            sim.give(0,"minecraft:stone_pickaxe",1);
            let mut s = sim.snapshot();
            s.crosshair = Some(Crosshair::Block { pos:t, face:[0,1,0] });
            assert!(exposed_hit(&sim.world,s.eye(),t).is_some());
            let mut b = Brain::new("test", "epoch".into());
            b.mission_start(
                &Json::obj().with("goal","route").with("waypoints",vec![Json::obj().with("pos",t.arr())]),
                &s,&sim.world,
            );
            assert!(b.mission.is_some());
            let settings = NavSettings { allow_break:false, ..Default::default() };
            assert!(quarry_stances(&sim.world,t,&settings).is_empty());
            b.nav.start(Goal::GetTo(t),settings);
            assert!(!b.mine_block(&s,&sim.world,t).attack_hold);
            let side = t.offset(-1,1,0);
            for y in side.y..64 { sim.world.set(BlockPos::new(-1,y,0),"air"); }
            if depth == 3 { sim.world.set(BlockPos::new(-1,63,1),"air"); }
            b.nav.start(Goal::GetTo(t),NavSettings { allow_break:false, ..Default::default() });
            assert!(!b.mine_block(&s,&sim.world,t).attack_hold);
            assert!(matches!(&b.nav.goal,Some(Goal::Any(goals)) if goals.iter().any(|g| g.is_in_goal(side))));
            b.nav.stop();
            s.pos = side.bottom_center();
            assert!(b.mine_block(&s,&sim.world,t).attack_hold);
            sim.world.set(t.down(),"air");
            assert!(!b.mine_block(&s,&sim.world,t).attack_hold);
        }
    }

    #[test]
    fn stair_landing_preserves_the_only_adjacent_gravel_face_in_each_direction() {
        let side = BlockPos::new(-7, 64, 3);
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let t = side.offset(dx, 0, dz);
            let mut w = GridWorld::flat();
            w.ground = 67;
            for dy in 0..3 {
                w.set(side.offset(0, dy, 0), "air");
            }
            w.set(t, "gravel");
            w.set(t.down(), "gravel");
            w.set(t.up(), "dirt");
            w.set(t.up().up(), "grass_block");
            let goals = stances(&w, t, false);
            assert_eq!(goals.len(), 1);
            assert!(goals[0].is_in_goal(side));
            let pos = side.bottom_center().add(Vec3::new(dx as f64 * 0.2, 0., dz as f64 * 0.2));
            let sim = Sim::new(w, pos);
            let mut b = start(&sim, "minecraft:gravel", false);
            b.nav.start(Goal::GetTo(t), NavSettings::default());
            let mut s = sim.snapshot();
            s.on_ground = false;
            s.vel.y = -0.26;
            s.crosshair = Some(Crosshair::Block { pos: t, face: [0,1,0] });
            for h in [0.76, 0.42, 0.04] {
                s.pos.y = pos.y + h;
                let c = b.mine_block(&s, &sim.world, t);
                assert!(!c.attack_hold && c.forward == 0.);
                assert!(b.mining.rejected.is_empty());
                assert!(matches!(b.nav.goal, Some(Goal::GetTo(p)) if p == t));
            }
            s.pos = pos;
            s.on_ground = true;
            assert!(b.mine_block(&s, &sim.world, t).attack_hold);
            // A flood between arrival and contact still vetoes the swing.
            let mut wet = sim.world.clone();
            wet.set(t.offset(dz, 0, -dx), "water");
            assert!(!b.mine_block(&s, &wet, t).attack_hold);
            assert!(b.mining.rejected.contains(&t));
        }
    }

    #[test]
    fn quarry_descent_keeps_the_only_stance_until_actual_ground_contact() {
        let t = BlockPos::new(-32,124,0);
        let side = t.offset(0,1,1);
        let mut w = GridWorld::flat();
        w.ground = 124;
        w.set(t,"stone");
        w.set(side.down(),"smooth_stone");
        for (dx,dz) in [(1,0),(-1,0),(0,-1)] {
            for dy in 0..3 { w.set(t.offset(dx,dy,dz),"smooth_stone"); }
        }
        let mut sim = Sim::new(w,Vec3::new(-30.5,127.,0.5));
        sim.give(0,"minecraft:stone_pickaxe",1);
        let mut s = sim.snapshot();
        let mut b = Brain::new("test","epoch".into());
        b.mission_start(&Json::obj().with("goal","resource").with("item","cobblestone")
            .with("count",1).with("allowBreak",true).with("pinnedGather",true),&s,&sim.world);
        assert!(b.mission.is_some());
        let goals = quarry_stances(&sim.world,t,&NavSettings::default());
        assert_eq!(goals.len(),1);
        assert!(goals[0].is_in_goal(side));
        b.nav.start(Goal::Any(goals),NavSettings::default());
        s.pos = Vec3::new(-31.75,125.23,1.33);
        s.vel.y = -0.22;
        s.on_ground = false;
        s.crosshair = Some(Crosshair::Block {pos:t,face:[0,1,0]});
        for state in [NavState::Moving,NavState::Arrived] {
            b.nav.state = state;
            let c = b.mine_block(&s,&sim.world,t);
            assert!(!c.attack_hold && c.forward == 0.);
            assert!(b.nav.goal.as_ref().is_some_and(|g| g.is_in_goal(side)));
        }
        s.pos = Vec3::new(-31.95,125.,1.3);
        s.on_ground = true;
        assert!(b.mine_block(&s,&sim.world,t).attack_hold);
    }

    #[test]
    fn quarry_side_pocket_checks_permission_protection_and_fluid() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0,61,0);
        let side = t.offset(1,0,0);
        let mut settings = NavSettings { allow_break:false, ..Default::default() };
        let allowed = |w: &GridWorld, settings: &NavSettings|
            quarry_stances(w,t,settings).iter().any(|g| g.is_in_goal(side));
        assert!(!allowed(&w,&settings));
        settings.allow_break = true;
        assert!(allowed(&w,&settings));
        settings.no_break.push(Region::new(side,side));
        assert!(!allowed(&w,&settings));
        settings.no_break.clear();
        w.set(side.offset(1,0,0),"water");
        assert!(!allowed(&w,&settings));
    }

    #[test]
    fn pin_at_the_bottom_of_a_trunk_needs_a_collectable_side_step() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 62, 0);
        w.set(t, "spruce_log");
        w.set(t.up(), "air");
        let mut sim = Sim::new(w, Vec3::new(1.3, 64., 0.5));
        let mut s = sim.snapshot();
        s.crosshair = Some(Crosshair::Block { pos:t, face:[0,1,0] });
        assert!(exposed_hit(&sim.world, s.eye(), t).is_some());
        assert!(pickup_stances(&sim.world,t,false).is_empty());
        let mut b = Brain::new("test", "epoch".into());
        b.mission_start(
            &Json::obj().with("goal","route").with("waypoints",vec![Json::obj().with("pos", t.arr())]),
            &s, &sim.world,
        );
        assert!(b.mission.is_some());
        b.nav.start(Goal::GetTo(t),NavSettings { allow_break:false, ..Default::default() });
        assert!(!b.mine_block(&s, &sim.world, t).attack_hold);
        assert_eq!(sim.world.state(t), "spruce_log");

        // A lower shelf on the opposite side of the trunk makes a real
        // collection route. Recheck the cut when the player reaches it.
        let side = t.offset(-1,1,0);
        sim.world.set(side,"air");
        let goals = pickup_stances(&sim.world,t,false);
        assert_eq!(goals.len(),1);
        assert!(goals[0].is_in_goal(side));
        b.nav.start(Goal::GetTo(t),NavSettings { allow_break:false, ..Default::default() });
        assert!(!b.mine_block(&s, &sim.world,t).attack_hold);
        assert!(matches!(&b.nav.goal,Some(Goal::Any(goals)) if goals.iter().any(|g|g.is_in_goal(side))));
        b.nav.stop();
        s.pos = side.bottom_center();
        assert!(b.mine_block(&s,&sim.world,t).attack_hold);
        sim.world.set(t.offset(0,0,1),"water");
        assert!(!b.mine_block(&s,&sim.world,t).attack_hold);
    }

    #[test]
    fn underfoot_timber_notch_requires_permission_and_a_dry_column() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0,62,0);
        w.set(t, "spruce_log");
        w.set(t.up(),"air");
        let side = t.offset(1,1,0);
        w.set(side,"podzol");
        assert!(pickup_stances(&w,t,false).is_empty());
        assert!(pickup_stances(&w,t,true).iter().any(|g|g.is_in_goal(side)));
        w.set(side.offset(1,0,0),"water");
        assert!(pickup_stances(&w,t,true).iter().all(|g|!g.is_in_goal(side)));
        w.set(side.offset(1,0,0),"stone");
        w.set(t.down(),"lava");
        assert!(pickup_stances(&w,t,true).is_empty());
    }

    #[test]
    fn pinned_mission_does_not_substitute_a_different_log() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 62, 0);
        w.set(t, "oak_log");
        w.set(BlockPos::new(2, 64, 0), "oak_log");
        let sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        let mut b = Brain::new("test", "epoch".into());
        let s = sim.snapshot();
        b.mission_start(
            &Json::obj()
                .with("goal", "route")
                .with("waypoints", vec![Json::obj().with("pos", t.arr())]),
            &s,
            &sim.world,
        );
        assert!(b.mission.is_some());
        b.nav.start(
            Goal::GetTo(t),
            NavSettings {
                allow_break: false,
                ..Default::default()
            },
        );
        b.nav_task = Some(NavTask::Mine {
            blocks: vec!["minecraft:oak_log".into()],
            quantity: 1,
            mined: 0,
            target: Some(t),
            mined_at: vec![],
            collecting: None,
        });
        assert!(!b.navigate(&s, &sim.world).attack_hold);
        assert!(b.nav_task.is_none());
        assert!(b.events.events.iter().any(|e| e.kind == "mine_failed"));
    }

    #[test]
    fn permitted_dig_exposes_a_buried_target_from_the_side() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 62, 0);
        w.set(t, "oak_log");
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        sim.give(0, "minecraft:stone_pickaxe", 1);
        sim.give(1, "minecraft:stone_axe", 1);
        let mut b = start(&sim, "oak_log", true);
        for _ in 0..350 {
            let s = sim.snapshot();
            let support = s.feet().down();
            let before = sim.world.state(support);
            let c = b.navigate(&s, &sim.world);
            sim.apply(&c);
            assert_eq!(sim.world.state(support), before);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert!(
            sim.world.block(t).unwrap().is_air(),
            "{:?} {} {:?}",
            sim.pos,
            b.nav.status(),
            b.mining.rejected
        );
    }
}
