//! Late-game actions from the dragon planner's next step and client observations.
//! Keep one instance per mission. A tool request is never evidence of success.
pub(crate) mod clearance;
mod cycle;
mod doors;
mod fortress;
pub(crate) use fortress::ranged::{HUNT_BOW, kit as blaze_kit, can_watch as blaze_can_watch, recoil_clear as blaze_recoil_clear, route as blaze_route};
pub(crate) use fortress::farm::trench::{BANK as BLAZE_BANK, stationary as blaze_bank};
mod gallery;
pub(crate) use fortress::outbound_leg;
mod food_return;
pub(crate) mod ocean;
pub(crate) mod pearls;
mod triangulation;
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{BlockPos, Vec3},
    snapshot::Snapshot,
};
use triangulation::{Baseline, Flight, Survey};

type Step = (String, Json);

// Horizon's stare cone is distance - view.dot(delta) < 0.025.
// Include a small margin for the client eye estimate and one tick of
// relative motion. Pitch alone leaves ground steering and jumps unchanged.
pub(crate) fn avoid_traversal_gaze(s: &Snapshot, w: &dyn BlockView, c: &mut crate::snapshot::Controls) {
    let nether = matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether");
    if !(nether || matches!(s.dimension.as_str(), "minecraft:the_end" | "the_end"))
        || !c.active || s.dead || s.creative || s.gliding || s.in_water || s.in_lava
        || s.vehicle.is_some() || s.using_item || s.screen_open
        || c.attack_click || c.attack_hold || c.use_click || c.use_hold || c.interact_entity.is_some()
        || !c.inventory.is_empty() || !c.actions.is_empty()
    { return; }
    // The adapter retains an omitted axis. A yaw-only landing correction
    // or a coast with the previous pitch can still cross an Enderman's eyes.
    let yaw = c.yaw.unwrap_or(s.yaw);
    let pitch = c.pitch.unwrap_or(s.pitch);
    let eye = s.eye();
    let risky = |angle| {
        let view = crate::geom::view_vector(yaw, angle);
        s.entities.iter().any(|e| {
            if e.is_player || !e.alive || e.short_kind() != "enderman"
                || e.pos.distance_sqr(s.pos) > 68. * 68.
            { return false; }
            let head = e.pos.add(Vec3::new(0.,2.55,0.));
            let d = head.sub(eye);
            let conflict = |delta: Vec3| {
                let along = delta.dot(view);
                along > 0. && delta.length() - along < 0.05
            };
            // A descending turn may uncover the head before another
            // observation. Don't require the previous frame's clear ray in
            // warped forests. This only changes walking pitch, never aim.
            (conflict(d) || conflict(d.add(e.vel.sub(s.vel))))
                && (nether || crate::combat::line_of_sight(w, eye, head))
        })
    };
    if risky(pitch) {
        // A second mob may be down a slope. Check every candidate before
        // changing the view instead of unconditionally aiming at the ground.
        if let Some(clear) = [36., 55., 75., 88., -55.].into_iter().find(|&p| !risky(p)) {
            c.pitch = Some(clear);
        }
    }
}

fn xyz(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}

fn position(j: &Json) -> Option<BlockPos> {
    let [x, y, z] = j.as_array()?.as_slice() else {
        return None;
    };
    Some(BlockPos::new(
        x.as_i64()?.try_into().ok()?,
        y.as_i64()?.try_into().ok()?,
        z.as_i64()?.try_into().ok()?,
    ))
}

fn approach(p: BlockPos, radius: f64) -> Step {
    ("baritone.goto".into(), xyz(p).with("radius", radius))
}

fn observe() -> Step {
    ("game.get_state".into(), Json::obj())
}

fn ready_eye(s: &Snapshot) -> Option<Step> {
    (!s.held()
        .is_some_and(|i| i.short() == "ender_eye" && i.count > 0))
    .then(|| {
        (
            "inventory.ensure_hotbar".into(),
            Json::obj().with("item", "ender_eye"),
        )
    })
}

fn portal_near(s: &Snapshot, w: &dyn BlockView, id: &str, radius: i32) -> Option<BlockPos> {
    portal_near_cell(s.feet(), w, id, radius)
}

fn portal_near_cell(f: BlockPos, w: &dyn BlockView, id: &str, radius: i32) -> Option<BlockPos> {
    let mut best = None;
    let mut distance = i64::MAX;
    for y in -6..=6 {
        for x in -radius..=radius {
            for z in -radius..=radius {
                let p = f.offset(x, y, z);
                let d = f.dist_sqr(p);
                if d < distance && w.block(p).is_some_and(|b| b.id == id) {
                    best = Some(p);
                    distance = d;
                }
            }
        }
    }
    best
}

// The combat orbit extends beyond the player-centred search. Check the
// loaded fountain columns directly, including after a knockback up a slope.
// Never walk to a predicted portal or grant credit for merely finding one.
fn arena_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
    let f = s.feet();
    let mut exit = None;
    if s.pos.horizontal_length() <= 36. {
        for x in -4..=4 {
            for z in -4..=4 {
                for dy in -12..=12 {
                    let p = BlockPos::new(x, f.y + dy, z);
                    if w.block(p).is_some_and(|b| b.id == "end_portal")
                        && exit.is_none_or(|q| f.dist_sqr(p) < f.dist_sqr(q))
                    {
                        exit = Some(p);
                    }
                }
            }
        }
    }
    let p = exit.or_else(|| portal_near(s, w, "end_portal", 16))?;
    let (tool, args) = enter(s, w, p, "end_portal")?;
    if tool == "baritone.goto" {
        return Some((
            tool,
            args.with("allowBreak", false).with("allowPlace", false),
        ));
    }
    Some((tool, args))
}

fn enter(s: &Snapshot, w: &dyn BlockView, p: BlockPos, id: &str) -> Option<Step> {
    if w.block(p)?.id != id {
        return None;
    }
    // Nearest-cell observation from the builder's scaffold often picks
    // the top of a lit gate. It has no floor and the obsidian lintel
    // blocks standing headroom. Resolve the whole column before routing.
    if id == "nether_portal" {
        if w.block(s.feet()).is_some_and(|b| b.id == id) {
            return Some(observe());
        }
        let floor = portal_floor(w,p);
        if floor != p {
            if !s.on_ground { return Some(observe()); }
            return [(0,0),(1,0),(-1,0),(0,1),(0,-1)].into_iter().find_map(|(dx,dz)| {
                let q = floor.offset(dx,0,dz);
                if !w.block(q).is_some_and(|b| b.id == id)
                    || !w.block(q.up()).is_some_and(|b| b.id == id)
                    || !w.block(q.down()).is_some_and(|b| b.id == "obsidian")
                { return None; }
                nether_leg(s,w,q,true)
            });
        }
    }
    // Walk into the aperture only on the final approach. Stay put during transit.
    let delta = p.center().sub(s.pos);
    if s.feet() == p {
        return Some(observe());
    }
    if delta.horizontal_length() <= 2.25 && delta.y.abs() <= 1.6 {
        return Some(("walk".into(), xyz(p)));
    }
    Some(approach(p, 1.75))
}

fn fight(s: &Snapshot, kind: &str, uuid: Option<&str>, skip: Option<&str>) -> Option<Step> {
    let target = s
        .entities
        .iter()
        .filter(|e| {
            e.short_kind() == kind
                && skip != Some(e.uuid.as_str())
                && !e.is_player
                && !e.tamed
                && !e.custom_named
                && e.pos.is_finite()
                && e.alive
                && e.health.is_none_or(|h| h > 0.)
                && !e.uuid.trim().is_empty()
                && uuid.is_none_or(|u| u == e.uuid)
        })
        .min_by(|a, b| {
            a.pos
                .distance_sqr(s.pos)
                .total_cmp(&b.pos.distance_sqr(s.pos))
        })?;
    let mut args = Json::obj()
        .with("uuid", target.uuid.as_str())
        .with("continuous", false)
        .with("seconds", if kind == "ender_dragon" { 45 } else { 24 });
    if kind == "ender_dragon" { args.set("allowAerial", false); }
    Some(("combat.start_entity".into(), args))
}

/// Conservative geometric visibility for the opt-in stronghold policy.
/// Use the same loaded-cell occlusion checks as block interaction, including
/// an exposed top face when the centre is hidden by the rest of a floor.
pub(crate) fn stronghold_visible(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let eye = s.eye();
    let center = p.center();
    if !eye.is_finite() || eye.distance_sqr(center) > 24. * 24. || w.block(p).is_none() {
        return false;
    }
    crate::interact::clear_pick_in_reach(w, eye, p, center, 24.)
        || (eye.y > p.y as f64 + 1.
            && crate::interact::clear_pick_in_reach(
                w,
                eye,
                p,
                center.add(Vec3::new(0., 0.499, 0.)),
                24.,
            ))
}

// A frame without an eye is shorter than one full block. The adapter's
// floored feet can be inside that frame even when the player stands on it.
fn portal_feet(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    if !s.on_ground
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.vehicle.is_some()
        || !s.pos.is_finite()
    {
        return None;
    }
    let mut f = s.feet();
    if s.pos.y - f.y as f64 >= 0.8 && w.block(f)?.id == "end_portal_frame" {
        f = f.up();
    }
    dry(w, f).then_some(f)
}

// The aperture can have lava immediately below it. Pathfind only to
// supported perches, never into the aperture or across the unfinished ring.
fn portal_walk(s: &Snapshot, w: &dyn BlockView, mut stops: Vec<BlockPos>) -> Option<Step> {
    use crate::path::{self, Goal, PathContext};
    let f = portal_feet(s, w)?;
    stops.sort_unstable();
    stops.dedup();
    let goals: Vec<_> = stops
        .into_iter()
        .filter(|&p| p != f && dry(w, p))
        .map(Goal::Block)
        .collect();
    if goals.is_empty() {
        return None;
    }
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    let route = path::plan(&ctx, f, &Goal::Any(goals), 640);
    if !route.complete
        || route.moves.iter().any(|m| {
            !dry(w, m.to)
                || !m.breaks.is_empty()
                || m.place.is_some()
                || (m.to.y - m.from.y).abs() > 1
                || s.entities
                    .iter()
                    .any(|e| e.alive && e.hostile && e.pos.distance_sqr(m.to.center()) < 4.)
        })
    {
        return None;
    }
    let (tool, args) = travel(route.end()?);
    Some((tool, args.with("allowSprint", false)))
}

// Horizon tests End portal contact between 6/16 and 12/16 above the
// cell base. A player's centre may already project into the aperture
// while the outer edge of the hitbox still rests on a 13/16 frame.
pub(crate) fn portal_overhang(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let f = s.feet();
    if !s.on_ground || !s.pos.is_finite() || s.on_fire || s.in_water || s.in_lava
        || s.vehicle.is_some() || s.gliding || s.screen_open || s.menu.is_some()
        || f.x != p.x || f.z != p.z || !(0.8..=1.001).contains(&(s.pos.y - p.y as f64))
        || !w.block(p).is_some_and(|b| b.id == "end_portal")
        || ![p.up(), p.up().up()].into_iter().all(|q| w.block(q).is_some_and(|b|
            b.passable() && !b.dangerous && b.fluid == Fluid::None))
    {
        return false;
    }
    let delta = s.pos.sub(p.center());
    [(1,0), (-1,0), (0,1), (0,-1)].into_iter().any(|(dx, dz)| {
        delta.x * dx as f64 + delta.z * dz as f64 >= 0.2 - 1e-6
            && w.block(p.offset(dx, 0, dz)).is_some_and(|b| b.id == "end_portal_frame")
    })
}

fn step_into_end(p: BlockPos) -> Step {
    ("walk".into(), xyz(p).with("enterEnd", true).with("allowBreak", false).with("allowPlace", false))
}

fn portal_entry(s: &Snapshot, w: &dyn BlockView, anchor: BlockPos, sight: bool) -> Option<Step> {
    if w.block(anchor)?.id != "end_portal" || (sight && !stronghold_visible(s, w, anchor)) {
        return None;
    }
    let under = BlockPos::new(s.feet().x, anchor.y, s.feet().z);
    if (under.x - anchor.x).abs() <= 2 && (under.z - anchor.z).abs() <= 2
        && portal_overhang(s, w, under) && (!sight || stronghold_visible(s, w, under))
    {
        return Some(step_into_end(under));
    }
    if w.block(s.feet()).is_some_and(|b| b.id == "end_portal") {
        return Some(observe());
    }
    let f = portal_feet(s, w)?;
    let mut stops = Vec::new();
    for dx in -2..=2 {
        for dz in -2..=2 {
            let p = anchor.offset(dx, 0, dz);
            if !w.block(p).is_some_and(|b| b.id == "end_portal")
                || (sight && !stronghold_visible(s, w, p))
                || !w
                    .block(p.up())
                    .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
            {
                continue;
            }
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for y in 0..=1 {
                    let q = p.offset(x, y, z);
                    if y == 1
                        && !w
                            .block(p.up().up())
                            .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
                    {
                        continue;
                    }
                    if q == f {
                        return Some(step_into_end(p));
                    }
                    stops.push(q);
                }
            }
        }
    }
    portal_walk(s, w, stops)
}

fn socket_args(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Json> {
    // Utility aims at a unit cube's face centre. An empty frame is only
    // 13/16 high, so a grazing top ray can sail over the far edge. Ask
    // for a reachable side or change stance rather than retry that ray.
    // A ray aimed at the unit-cube top can actually pick the frame's
    // side. Accept that live face only if utility would click that exact
    // socket now, including its independent reach and visibility checks.
    if let Some(crate::snapshot::Crosshair::Block { pos, face }) = &s.crosshair
        && *pos == p
        && let Some(side) = match *face {
            [0, 1, 0] => Some("up"),
            [0, -1, 0] => Some("down"),
            [1, 0, 0] => Some("east"),
            [-1, 0, 0] => Some("west"),
            [0, 0, 1] => Some("south"),
            [0, 0, -1] => Some("north"),
            _ => None,
        }
    {
        let args = xyz(p).with("face", side);
        if crate::utility::command("world.use_block", &args, s, w).is_some_and(|(_, c)| c.use_click) {
            return Some(args);
        }
    }
    let eye = s.eye();
    let offset = eye.sub(p.center());
    let rise = offset.y - 0.501;
    let top_hits = rise > 0. && offset.x.abs().max(offset.z.abs()) * 0.1885 < 0.49 * rise;
    for face in ["up", "north", "south", "west", "east", "down"] {
        if face == "up" && !top_hits {
            continue;
        }
        let args = xyz(p).with("face", face);
        if crate::utility::command("world.use_block", &args, s, w)
            .is_some_and(|(r, _)| r.get("error").is_none())
        {
            return Some(args);
        }
    }
    None
}

#[derive(Default)]
struct SocketWatch {
    pending: Option<(BlockPos, BlockPos, u64, u8)>,
    missed: Vec<(BlockPos, BlockPos)>,
}

fn fill(s: &Snapshot, w: &dyn BlockView, plan: &Json, watch: &mut SocketWatch) -> Option<Step> {
    let sockets = plan.get("emptySockets")?.as_array()?;
    if sockets.is_empty() || s.count("ender_eye") < sockets.len() as u32 {
        return None;
    }
    let mut cells: Vec<_> = sockets
        .iter()
        .filter_map(position)
        .filter(|&p| plan.b("sightLimitedStronghold") != Some(true) || stronghold_visible(s, w, p))
        .filter(|&p| {
            w.state_string(p).is_some_and(|state| {
                let mut parts = state.split(['[', ',', ']']);
                matches!(
                    parts.next(),
                    Some("minecraft:end_portal_frame" | "end_portal_frame")
                ) && parts.any(|v| v.trim() == "eye=false")
            })
        })
        .collect();
    cells.sort_by_key(|p| p.dist_sqr(s.feet()));
    // A changed or obscured ring needs another observation before any
    // click. A failed use request is never permission to throw an eye.
    if cells.len() != sockets.len() {
        return None;
    }
    // A successful handoff may have requested aim only. Progress means
    // a changed socket, never simply another world.use_block dispatch.
    let feet = portal_feet(s, w)?;
    watch.missed.retain(|(_, p)| cells.contains(p));
    if let Some((from, p, tick, tries)) = watch.pending
        && from == feet && tries >= 3 && s.tick.saturating_sub(tick) >= 12 && cells.contains(&p)
    {
        if watch.missed.len() == 12 {
            watch.missed.remove(0);
        }
        watch.missed.push((feet, p));
        watch.pending = None;
    }
    for &p in &cells {
        if watch.missed.contains(&(feet, p)) { continue; }
        if let Some(args) = socket_args(s, w, p) {
            if let Some(step) = ready_eye(s) { return Some(step); }
            watch.pending = Some(match watch.pending {
                Some((at, target, start, n)) if at == feet && target == p && start <= s.tick =>
                    (at, target, start, n.saturating_add(1)),
                _ => (feet, p, s.tick, 1),
            });
            return Some(("world.use_block".into(), args));
        }
    }
    // Approach from a position with a verified usable face. A radius
    // around the frame can terminate behind a wall or above the lava.
    let mut stance = s.clone();
    stance.crosshair = None;
    let mut stops = Vec::new();
    for p in cells {
        for dx in -2..=2 {
            for dz in -2..=2 {
                for dy in 0..=1 {
                    let q = p.offset(dx, dy, dz);
                    if q == feet || watch.missed.contains(&(q, p)) || !dry(w, q) {
                        continue;
                    }
                    stance.pos = q.bottom_center();
                    if socket_args(&stance, w, p).is_some() {
                        stops.push(q);
                    }
                }
            }
        }
    }
    portal_walk(s, w, stops)
}

// Item entities do not expose their stack to the native adapter. Follow
// only new drops at the observed fight, and let inventory decide the result.
struct Hunt {
    dimension: String,
    kind: &'static str,
    uuid: String,
    seen: u64,
    at: Vec3,
    old_drops: Vec<i32>,
    stock: u32,
    pickup_attempts: u8,
    confirmed_death: bool,
}

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.standable() && !b.falls && b.fluid == Fluid::None)
        && [p, p.up()].into_iter().all(|q| {
            w.block(q).is_some_and(|b| {
                b.passable()
                    && b.fluid == Fluid::None
                    && !matches!(b.id.as_str(), "nether_portal" | "end_portal")
            })
        })
}

fn travel(p: BlockPos) -> Step {
    (
        "baritone.goto".into(),
        xyz(p)
            .with("allowPlace", false)
            .with("allowBreak", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("avoidHostiles", true)
            .with("maxFall", 1),
    )
}

fn portal_floor(w: &dyn BlockView, mut p: BlockPos) -> BlockPos {
    for _ in 0..21 {
        if w.block(p.down()).is_none_or(|b| b.id != "nether_portal") {
            break;
        }
        p = p.down();
    }
    p
}

// The same restrictive options must reach the executor. A successful A*
// estimate alone does not authorize terrain editing or an incomplete path.
fn nether_leg(s: &Snapshot, w: &dyn BlockView, to: BlockPos, portal: bool) -> Option<Step> {
    checked_leg(s, w, to, portal, |_| true)
}

// On soul sand the raw position floors into the support. Starting A* there
// hides diagonal exits behind blocks that are actually below the player's feet.
fn travel_origin(s: &Snapshot, w: &dyn BlockView) -> BlockPos {
    if s.on_ground && !s.in_lava && !s.in_water
        && matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
    {
        crate::path::executor::standing_pos(s, w)
    } else {
        s.feet()
    }
}

fn checked_leg(
    s: &Snapshot,
    w: &dyn BlockView,
    to: BlockPos,
    portal: bool,
    affordable: impl FnOnce(&crate::path::PlanResult) -> bool,
) -> Option<Step> {
    use crate::path::{self, Goal, PathContext};
    let origin = travel_origin(s, w);
    if to == origin || to.dist_sqr(origin) > 64 * 64 || (!portal && !dry(w, to)) {
        return None;
    }
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    // From the top of a built Overworld gate the highest rear stair
    // is two blocks below the lintel. Permit that dry drop only for
    // this recovery. Nether travel and ordinary approaches stay at one.
    let drop = if portal && matches!(s.dimension.as_str(),"overworld"|"minecraft:overworld")
        && s.feet().y >= to.y + 4 && w.block(s.feet().down()).is_some_and(|b| b.id=="obsidian")
    { 2 } else { 1 };
    ctx.max_fall = drop;
    let route = path::plan(&ctx, origin, &Goal::Block(to), 900);
    if !route.complete || route.moves.is_empty() || !affordable(&route) {
        return None;
    }
    for m in &route.moves {
        let p = m.to;
        let landing = portal
            && p.y == to.y
            && p.dist_sqr(to) <= 1
            && w.block(p).is_some_and(|b| b.id == "nether_portal")
            && w.block(p.down())
                .is_some_and(|b| b.standable() && !b.falls && b.fluid == Fluid::None)
            && w.block(p.up())
                .is_some_and(|b| b.passable() && b.fluid == Fluid::None);
        if !m.breaks.is_empty()
            || m.place.is_some()
            || (!landing && !dry(w, p))
            || m.to.y > m.from.y + 1 || m.from.y - m.to.y > drop
            || [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .any(|(dx, dz)| {
                    (-1..=1).any(|dy| {
                        w.block(p.offset(dx, dy, dz))
                            .is_none_or(|b| b.is_lava() || b.id == "fire" || b.id == "soul_fire")
                    })
                })
        {
            return None;
        }
    }
    let dest = route.moves[route.moves.len().min(18) - 1].to;
    let (tool, args) = travel(dest);
    Some((
        if portal && dest == to && route.moves.len() == 1 {
            "walk".into()
        } else {
            tool
        },
        args.with("allowSprint", false).with("maxFall", drop),
    ))
}

fn safe_chase(s: &Snapshot, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
    let delta = e.pos.sub(s.pos);
    if !e.pos.is_finite()
        || delta.length() > 12.
        || delta.y.abs() > 2.
        || !crate::combat::line_of_sight(w, s.eye(), e.eye())
    {
        return false;
    }
    let n = (delta.length() * 3.).ceil().max(1.) as i32;
    let mut prev = s.feet();
    for i in 1..=n {
        let cell = s.pos.add(delta.scale(i as f64 / n as f64)).block();
        let Some(p) = [0, 1, -1]
            .into_iter()
            .map(|y| BlockPos::new(cell.x, prev.y + y, cell.z))
            .find(|q| dry(w, *q))
        else {
            return false;
        };
        if [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .any(|(x, z)| {
                let q = p.offset(x, 0, z);
                !(dry(w, q)
                    || dry(w, q.down())
                    || dry(w, q.up())
                    || w.block(q).is_some_and(|b| b.full() && b.standable()))
            })
        {
            return false;
        }
        prev = p;
    }
    (prev.y - e.pos.block().y).abs() <= 1
}

// The two short spikes have bars down to the bedrock layer. At
// each missing obsidian corner a steep diagonal ray can still pass
// inside the L-shaped connection. Conservatively intersect BOTH arms
// across the entire cell, even if one of the connections is absent.
fn corner_ray(w: &dyn BlockView, a: Vec3, b: Vec3, cap: BlockPos) -> bool {
    use crate::geom::Aabb;
    let delta = b.sub(a);
    let dir = delta.normalize();
    let crosses = |box_: Aabb| box_.ray_hit(a, dir).is_some_and(|d| d <= delta.length());
    let (f, t) = (a.block(), b.block());
    for x in f.x.min(t.x)..=f.x.max(t.x) {
        for y in f.y.min(t.y)..=f.y.max(t.y) {
            for z in f.z.min(t.z)..=f.z.max(t.z) {
                let p = BlockPos::new(x, y, z);
                let cell = Aabb::block(p);
                if !crosses(cell) {
                    continue;
                }
                let Some(block) = w.block(p) else {
                    return false;
                };
                if block.id == "iron_bars"
                    && y == cap.y
                    // A diagonal crosses the common edge of a corner
                    // and either adjoining pane. Trace both pane cells,
                    // including a zero-length contact at that edge.
                    && (x - cap.x).abs().max((z - cap.z).abs()) == 2
                {
                    let c = cell.center();
                    let mut ns = cell;
                    ns.min.x = c.x - 0.09;
                    ns.max.x = c.x + 0.09;
                    let mut ew = cell;
                    ew.min.z = c.z - 0.09;
                    ew.max.z = c.z + 0.09;
                    if crosses(ns) || crosses(ew) {
                        return false;
                    }
                } else if block.collision >= 0.5 && !block.passable() {
                    return false;
                }
            }
        }
    }
    true
}

fn has_cage(w:&dyn BlockView, cap:BlockPos)->bool {
    w.block(cap).is_some_and(|b| b.id=="bedrock")
        && [(-2,-2),(-2,2),(2,-2),(2,2)].into_iter().any(|(x,z)|
            w.block(cap.offset(x,0,z)).is_some_and(|b|b.id=="iron_bars"))
}

/// Resolve a fully drawn bow's low arc using discrete drag and gravity. Trace
/// the actual curve, since a straight ray can clip a spike or miss a cage.
fn bow_arc(w: &dyn BlockView, eye: Vec3, crystal: Vec3) -> Option<(f32, f32, u64)> {
    use crate::geom::{Aabb, look_angles, view_vector};
    let origin = eye.add(Vec3::new(0., -0.1, 0.));
    let hit = Aabb::entity(crystal, 2., 2.);
    let near = origin.sub(crystal).horizontal().normalize();
    let cap=crystal.block().down();
    let caged=has_cage(w,cap);
    // Aim THROUGH the gap rather than at a fixed point on the crystal.
    // At the cap plane, the last obsidian tile ends at 1.5 and our
    // conservative iron-bar arms start at 1.91 on both axes. Centering
    // this crossing gives room for the client's independent arrow spread.
    let notch=crystal.add(Vec3::new(1.705*near.x.signum(),-1.,1.705*near.z.signum()));
    for (index, aim) in [
        notch,
        crystal.add(Vec3::new(0., 1., 0.)),
        // Clear the near lip of a wide tower while keeping the full arc visible.
        crystal.add(near.scale(0.78)).add(Vec3::new(0., 1.76, 0.)),
        crystal.add(near.scale(0.83)).add(Vec3::new(0., 0.16, 0.)),
        crystal.add(near.scale(1.18)).add(Vec3::new(0., 0.1, 0.)),
        crystal.add(near.scale(1.04)).add(Vec3::new(0., 0.05, 0.)),
        crystal.add(near.scale(1.30)).add(Vec3::new(0., 0.15, 0.)),
    ]
    .into_iter()
    .enumerate()
    {
        if (index == 0) != caged { continue; }
        let corner = caged || index >= 4;
        if corner
            && ((near.x.abs() - near.z.abs()).abs() > 0.1
                || !w
                    .block(crystal.block().down())
                    .is_some_and(|b| b.id == "bedrock"))
        {
            continue;
        }
        let d = aim.sub(origin);
        let mut lift = 0.;
        for _ in 0..6 {
            let ticks =
                (1. - 0.01 * d.add(Vec3::new(0., lift, 0.)).length() / 3.).ln() / 0.99_f64.ln();
            if !ticks.is_finite() || ticks > 36. {
                return None;
            }
            lift = 5. * (ticks - (1. - 0.99_f64.powf(ticks)) / 0.01);
        }
        let (yaw, pitch) = look_angles(origin, aim.add(Vec3::new(0., lift, 0.)));
        let mut velocity = view_vector(yaw, pitch).scale(3.);
        let mut at = origin;
        for t in 1..=36 {
            let segment = velocity.normalize();
            let contact = hit.ray_hit(at, segment).filter(|d| *d <= velocity.length());
            let end = at.add(segment.scale(contact.unwrap_or_else(|| velocity.length())));
            let clear = if corner {
                corner_ray(w, at, end, crystal.block().down())
            } else {
                crate::combat::line_of_sight(w, at, end)
            };
            if !clear {
                break;
            }
            if contact.is_some() {
                return Some((yaw, pitch, t));
            }
            at = end;
            velocity = velocity.scale(0.99).sub(Vec3::new(0., 0.05, 0.));
        }
    }
    None
}

fn island_headroom(w: &dyn BlockView, p: BlockPos) -> bool {
    (2..=4).all(|dy| w.block(p.offset(0, dy, 0)).is_some_and(|b| b.is_air()))
}

// A buried pad can have no open surface in the ordinary 18-block goal
// survey. Trace one supported line toward the island, including a possible
// void span before the cliff. Validate every move and the complete supply
// budget before committing even the first step over air.
fn island_ramp(ctx: &crate::path::PathContext, start: BlockPos, cuts: u32) -> Option<Step> {
    use crate::path::MoveKind;
    let w = ctx.world;
    let mut p = start;
    let mut placed = None;
    let mut moves = Vec::new();
    let (mut blocks, mut broken) = (0u32, 0u32);
    let mut leg = start;
    let mut leg_digs = false;
    for distance in 1..=48 {
        let front = p.offset(-1, 0, 0);
        let cell = w.block(front)?;
        let next = if cell.id == "end_stone" {
            front.up()
        } else if cell.is_air() {
            front
        } else {
            return None;
        };
        if next.y > 80 || (next.x < 56 && next.y > start.y) { return None; }
        ctx.neighbours_after(p, placed, &mut moves);
        let m = moves.iter().find(|m| m.to == next && matches!(m.kind,
            MoveKind::Ascend | MoveKind::Bridge | MoveKind::Traverse))?;
        if m.kind == MoveKind::Bridge && (next.y != start.y || !m.breaks.is_empty() || !w.block(next.down())?.is_air())
            || m.kind == MoveKind::Ascend && m.place.is_some()
            || m.kind == MoveKind::Traverse && !m.breaks.is_empty()
        { return None; }
        blocks += u32::from(m.place.is_some());
        broken += m.breaks.len() as u32;
        if blocks > ctx.throwaway || broken > cuts { return None; }
        // Finish the bridge before starting a staircase. A new snapshot
        // must show the last support before the first cut is dispatched.
        if blocks == 0 && distance <= 8 || blocks > 0 && distance <= 7 && next.y == start.y {
            leg = next;
            leg_digs = broken > 0;
        }
        placed = m.place;
        p = next;
        if w.block(p.down())?.id == "end_stone" && dry(w, p) && island_headroom(w, p) {
            let (tool, args) = travel(leg);
            return Some((tool, args.with("allowPlace", blocks > 0)
                .with("allowBreak", leg_digs)
                .with("allowSprint", false).with("scaffoldReserve", 0)));
        }
    }
    None
}

// A tongue of the main island may touch the side of the 5x5 spawn pad
// even when the line west crosses a void. The coarse cliff survey skips
// z=±3. Prefer walking onto a confirmed westward shelf to spending the
// last building blocks, including the pair needed for a raised bed cycle.
fn pad_side(s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
    let f = s.feet();
    if !(98..=102).contains(&f.x) || f.z.abs() > 2 || f.y != 49 {
        return None;
    }
    for side in [-3, 3] {
        for rise in [0, 1, -1] {
            let entry = BlockPos::new(98, f.y + rise, side);
            if !(0..=2).all(|i| {
                let p = entry.offset(-i, 0, 0);
                w.block(p.down()).is_some_and(|b| b.id == "end_stone")
                    && dry(w, p)
                    && island_headroom(w, p)
                    && !s
                        .entities
                        .iter()
                        .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 36.)
            }) {
                continue;
            }
            if let Some(step) = checked_leg(s, w, entry, false, |path| {
                path.moves.len() <= 8
                    && path.moves.iter().all(|m| {
                        w.block(m.to.down())
                            .is_some_and(|b| matches!(b.id.as_str(), "obsidian" | "end_stone"))
                            && !s.entities.iter().any(|e| {
                                e.alive && e.hostile && e.pos.distance_sqr(m.to.center()) < 36.
                            })
                    })
            }) {
                return Some(step);
            }
            break;
        }
    }
    None
}

/// The End entrance may be a suspended obsidian pad or a pocket buried in
/// end stone. Never start a partial bridge with no known, affordable landing.
fn island_landing(s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
    use crate::path::{Goal, PathContext};
    let f = s.feet();
    if !(56..=104).contains(&f.x) || f.z.abs() > 16 || !(42..=80).contains(&f.y) {
        return None;
    }
    let Some(floor) = w.block(f.down()) else { return Some(observe()); };
    if f.y > 64 && floor.id != "end_stone" { return None; }
    // While straddling a bridge edge the feet column can be over air
    // despite the player still touching the previous support. Do not
    // hand that frame to combat or start another placement from it.
    if floor.is_air() { return Some(observe()); }
    if floor.id != "obsidian" && !crate::inventory::is_throwaway(&floor.id) {
        return None;
    }
    if floor.id == "end_stone" && island_headroom(w, f) {
        return None;
    }
    if !s.on_ground {
        return Some(observe());
    }
    if floor.id == "obsidian" && let Some(step) = pad_side(s,w) {
        return Some(step);
    }
    let place = plan.b("allowPlace") == Some(true);
    let cuts = s.inventory.iter().take(36).flatten()
        .filter(|i| i.count > 0 && i.short().ends_with("_pickaxe"))
        .map(|i| i.durability_left().unwrap_or(0).saturating_sub(3).min(144))
        .sum::<u32>();
    let dig = plan.b("allowBreak") == Some(true) && cuts > 0;
    let can_break = |b: &crate::blocks::BlockInfo| (b.id == "end_stone").then_some(15.);
    let mut ctx = PathContext::new(w, &can_break);
    ctx.allow_break = dig;
    ctx.allow_place = place;
    ctx.throwaway = crate::inventory::throwaway_count(s);
    ctx.allow_parkour = false;
    ctx.allow_water = false;
    ctx.max_fall = 1;
    ctx.allow_sprint = false;
    if let Some(step) = island_ramp(&ctx, f, cuts) {
        return Some(step);
    }
    let mut goals = vec![];
    'search: for distance in 1..=48 {
        for side in [0, -1, 1, -2, 2, -4, 4, -6, 6] {
            for rise in (-1..=18).rev() {
                let p = f.offset(-distance, rise, side);
                if w.block(p.down()).is_some_and(|b| b.id == "end_stone")
                    && dry(w, p)
                    && island_headroom(w, p)
                {
                    goals.push(Goal::Block(p));
                    break;
                }
            }
            if goals.len() >= 10 {
                break 'search;
            }
        }
    }
    if !goals.is_empty() {
        let route = crate::path::plan(&ctx, f, &Goal::Any(goals), 2400);
        if route.complete
            && route.moves.iter().map(|m| m.breaks.len()).sum::<usize>() <= cuts as usize
            && let Some(to) = route.end()
        {
            let (tool, args) = travel(to);
            return Some((
                tool,
                args.with("allowPlace", route.moves.iter().any(|m| m.place.is_some()))
                    .with(
                        "allowBreak",
                        route.moves.iter().any(|m| !m.breaks.is_empty()),
                    )
                    .with("scaffoldReserve", 0)
                    .with("allowSprint", false),
            ));
        }
    }
    Some(observe())
}

fn ingredient(kind: &str) -> &'static str {
    match kind {
        "blaze" => "blaze_rod",
        "spider" => "string",
        "skeleton" => "arrow",
        "chicken" => "feather",
        _ => "ender_pearl",
    }
}

impl Hunt {
    fn pickup(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let age = s.tick.checked_sub(self.seen)?;
        if self.dimension != s.dimension
            || age > 180
            || self.pickup_attempts >= 3
            || s.count(ingredient(self.kind)) > self.stock
            || s.entities
                .iter()
                .any(|e| e.uuid == self.uuid && e.alive && e.health != Some(0.))
        {
            return None;
        }
        let drop = s
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.short_kind() == "item"
                    && !self.old_drops.contains(&e.id)
                    && e.pos.is_finite()
                    && e.pos.sub(self.at).horizontal_length() < 4.
                    && (e.pos.y - self.at.y).abs() <= 12.
                    && e.pos.distance(s.pos) < 24.
                    && (dry(w, e.pos.block()) || self.kind=="blaze" && fortress::under_cage(w,e.pos))
            })
            .min_by(|a, b| {
                a.pos
                    .distance_sqr(self.at)
                    .total_cmp(&b.pos.distance_sqr(self.at))
            });
        if let Some(item) = drop {
            self.pickup_attempts += 1;
            if self.kind=="blaze" && fortress::under_cage(w,item.pos) {
                return fortress::cage_pickup(s,w,item.pos);
            }
            if self.kind == "blaze" && item.pos.block().y == s.feet().y + 2
                && w.block(item.pos.block().down()).is_some_and(|b| b.id == "spawner")
                && w.block(item.pos.block().down().down()).is_some_and(|b| b.id == "nether_bricks")
            {
                return fortress::ranged::top_pickup(s, w, item.pos);
            }
            if self.kind == "blaze" && self.confirmed_death
                && fortress::ranged::on_lava_rim(w, item.pos)
            {
                return fortress::ranged::rim_pickup(s, w, item.pos);
            }
            return Some(if s.feet() == item.pos.block() {
                observe()
            } else {
                if matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether") {
                    nether_leg(s, w, item.pos.block(), false)?
                } else {
                    travel(item.pos.block())
                }
            });
        }
        (age < 15).then(observe)
    }
}

struct FrameView {
    perch: BlockPos,
    retreat: Vec<BlockPos>,
    seen: u64,
    retry_at: u64,
    attempts: u8,
}

impl FrameView {
    fn current(&self, s: &Snapshot) -> bool {
        s.in_world && !s.dead && s.pos.is_finite()
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.tick.checked_sub(self.seen).is_some_and(|age| age <= 60 * 20)
            && s.feet().dist_sqr(self.perch) <= 48 * 48
            && self.attempts < 12
    }

    fn nearby(&self, s: &Snapshot) -> bool {
        self.current(s) && (s.feet().dist_sqr(self.perch) <= 24 * 24
            || self.retreat.iter().any(|p| p.dist_sqr(s.feet()) <= 8 * 8))
    }

    // Silverfish can chase well past the local 24-block return radius.
    // A detached sighting cannot extend it. Keep only an unbroken chain
    // of actually occupied dry stops, never arbitrary escape goals.
    fn record(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if !self.current(s) || !s.on_ground || s.in_water || s.in_lava || s.on_fire { return; }
        let f = s.feet();
        if f.dist_sqr(self.perch) < 4 {
            self.retreat.clear();
            return;
        }
        let last = self.retreat.last().copied().unwrap_or(self.perch);
        if let Some(index) = self.retreat.iter().position(|p| p.dist_sqr(f) < 4) {
            self.retreat.truncate(index + 1);
        } else if self.retreat.len() < 20 && (9..=36).contains(&last.dist_sqr(f))
            && portal_feet(s, w) == Some(f) && gallery::steady_tread(w, f)
        {
            self.retreat.push(f);
        }
    }

    fn step(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if f.dist_sqr(self.perch) <= 24 * 24
            && let Some(step) = portal_walk(s, w, vec![self.perch])
        {
            return Some(step);
        }
        // Skip the furthest few bends only if a complete route is
        // revalidated now. Never use return memory as a frame receipt.
        let index = self.retreat.iter().rposition(|p| p.dist_sqr(f) <= 8 * 8)?;
        self.retreat[..index].iter().copied()
            .filter(|q| (9..=12 * 12).contains(&f.dist_sqr(*q)))
            .take(2)
            .find_map(|q| gallery::branch_leg(s, w, q))
    }
}

#[derive(Default)]
pub struct Endgame {
    cycle: cycle::Cycle,
    clearance: clearance::Clearance,
    rearm: clearance::Rearm,
    orbit_reverse_until: u64,
    return_portal: Option<BlockPos>,
    trail: std::collections::VecDeque<BlockPos>,
    returning: bool,
    off_gate_since: Option<u64>,
    nether_bearing: u32,
    fortress_hint: Option<BlockPos>,
    blaze_farm: Option<fortress::farm::Farm>,
    next_blaze_bow: u64,
    blaze_rest: Option<(i32, u64)>,
    blaze_volley: Option<fortress::ranged::VolleyStart>,
    blaze_flank: Option<(String, u64, u8)>,
    next_cage_probe: u64,
    next_deck_defense: u64,
    nether_coverage: fortress::Coverage,
    cliff: fortress::egress::Egress,
    cliff_enabled: bool,
    lower_stairs: std::collections::VecDeque<BlockPos>,
    sea_return: std::sync::Arc<std::collections::BTreeSet<BlockPos>>,
    last_survey: Option<BlockPos>,
    survey_origin: Option<BlockPos>,
    alley_attempt: Option<(BlockPos, BlockPos, u64)>,
    last_portal_scan: Option<u64>,
    nether_arrival: Option<(BlockPos, u64)>,
    hunt: Option<Hunt>,
    ranged_targets: Vec<(&'static str, String)>,
    visited: std::collections::VecDeque<BlockPos>,
    room_search: usize,
    ocean: Option<ocean::Approach>,
    landing: Option<ocean::Landing>,
    doors: doors::Doors,
    room_target: Option<BlockPos>,
    sight_survey: bool,
    sight_corridor: bool,
    room_branches: Vec<BlockPos>,
    gallery: gallery::Trail,
    roof_edge: Option<(u64, crate::path::Move)>,
    roof_steps: u8,
    room_steps: Vec<BlockPos>,
    // Keep the return treads for loop checks without spending the room
    // survey's excavation allowance on the separate ocean approach.
    ocean_cuts: usize,
    resurveyed: bool,
    // Targets that survived an entire combat budget should not capture
    // successive mission handoffs forever (e.g. a blaze behind a wall).
    cooldown: Option<(String, u64)>,
    flight: Option<Flight>,
    survey: Survey,
    retry_after: u64,
    eye_aim: Option<(BlockPos, u8)>,
    frame_views: Vec<BlockPos>,
    frame_return: Option<FrameView>,
    socket_watch: SocketWatch,
    old_eye_drops: std::collections::BTreeSet<i32>,
    destination: Option<Vec3>,
    triangulated: bool,
    shots: std::collections::BTreeMap<String, u8>,
    wait_for_arrow: u64,
    sector: u8,
    recovery_until: Option<u64>,
    last_arena_health: f32,
    arena_hurt: Option<(u64, BlockPos)>,
    live_dragon_parts: Vec<(i32, String)>,
    witnessed_death: bool,
    next_volley: u64,
    // Head identity, observed health and the tick of its last change.
    steady_dragon: Option<(i32, f32, u64)>,
    next_outer_pass: u64,
    high_watch: Option<(i32, u64)>,
    next_flank: u64,
    flank_leg: Option<(BlockPos, String, u64)>,
    flank_miss: Option<(BlockPos, BlockPos, u64)>,
    next_perch_sweep: u64,
    outer_turn: Option<(i32, f64, u64)>,
    cage_visits: Vec<(i32, BlockPos)>,
    crystal_stances: Vec<(i32, BlockPos)>,
    last_crystal_request: Option<Json>,
}

impl Endgame {
    pub(crate) fn cycle_tick(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<crate::snapshot::Controls> {
        self.cycle.tick(s, w, stage)
    }

    pub(crate) fn shelf_report(&self) -> Json {
        self.nether_coverage.shelf_report(self.visited.len())
    }

    pub(crate) fn cycle_report(&self) -> Json {
        let mut report = self.cycle.report();
        report.set("crystalApproaches", self.cage_visits.len());
        if let Some(request) = &self.last_crystal_request {
            report.set("crystalRequest", request.clone());
        }
        report
    }

    pub(crate) fn interrupt_cycle_orbit(&mut self, s:&Snapshot, w:&dyn BlockView) -> bool {
        if s.health < 17. || self.arena_hurt.is_some_and(|(t,p)|
            s.tick.saturating_sub(t)<100 && p.dist_sqr(s.feet())<36)
            || s.entities.iter().any(|e|Self::incoming_fireball(s,e)) {
            return false;
        }
        self.cycle.interrupt_orbit(s,w)
    }

    pub(crate) fn cycle_approach_interrupted(&mut self) {
        self.cycle.interrupted();
    }

    fn spent_stance(&self, id: i32, pos: BlockPos, caged: bool) -> bool {
        let separation = if caged { 4 } else { 36 };
        self.crystal_stances.iter().any(|&(target, at)|
            target == id && at.dist_sqr(pos) < separation)
    }

    // A lone healing cage can outlast three narrow corner shots. Only
    // extend a real sequence of distinct draws, never a stale visit count.
    // The ordinary draw and route checks still reject spent positions.
    fn cage_reserve(&self, s: &Snapshot, e: &crate::snapshot::EntityInfo) -> bool {
        let draws = self.shots.get(&e.uuid).copied().unwrap_or(0);
        (3..6).contains(&draws) && !e.uuid.is_empty()
            && self.crystal_stances.iter().filter(|(id,_)| *id == e.id).count() >= draws as usize
            && crate::progression::ammo(s) > 12 && s.health >= 16. && s.food >= 14
            && s.hurt_time == 0 && s.damage_taken == 0.
            && !s.entities.iter().any(|p| p.alive && (p.is_player || p.tamed || p.custom_named
                || p.id != e.id && p.short_kind() == "end_crystal"
                || Self::incoming_fireball(s, p)))
    }

    fn crystal_budget(&self, s: &Snapshot, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
        let attempts = self.shots.get(&e.uuid).copied().unwrap_or(0);
        // Two repeats consumed the eighth and tenth shots before either
        // cage in the ground iron trial. Protect one first shot for each
        // still observed, untried tower, including out-of-angle cages.
        // Recount from the current frame so lost targets cannot hold ammo.
        if attempts > 0 {
            let stock = crate::progression::ammo(s);
            if stock <= 10 && s.entities.iter().filter(|other| {
                other.id != e.id && other.alive && other.short_kind() == "end_crystal"
                    && !other.uuid.is_empty() && !self.shots.contains_key(&other.uuid)
                    && other.pos.is_finite() && other.pos.distance_sqr(s.pos) <= 80. * 80.
                    && w.block(other.pos.block().down()).is_some_and(|b| b.id == "bedrock")
                    && !s.entities.iter().any(|p| (p.is_player || p.tamed || p.custom_named)
                        && p.pos.distance_sqr(other.pos) < 14. * 14.)
            }).take(stock as usize).count() == stock as usize {
                return false;
            }
        }
        if attempts < 3 { return true; }
        // A tall spike can survive three nominally clear trajectories and
        // heal the entire fight. Spend at most two spare arrows on changed
        // angles after surveying all ten, never ahead of another target.
        let cap = e.pos.block().down();
        if self.cage_reserve(s, e) && w.block(cap).is_some_and(|b| b.id == "bedrock")
            && has_cage(w, cap)
        {
            return true;
        }
        attempts < 5 && self.shots.len() >= 10 && crate::progression::ammo(s) > 4
            && cap.y >= 92 && w.block(cap).is_some_and(|b| b.id == "bedrock")
            && !has_cage(w, cap)
            && !s.entities.iter().any(|p| p.id != e.id && p.alive && p.short_kind() == "end_crystal")
    }

    // A crystal draw (and the subsequent arrow wait) spans a rapid scan
    // turn. The seated jaw is roughly 6.5 blocks from the pivot and can
    // cross the player even if it currently faces the opposite tower.
    // Keep the verified melee approach and active bed setup independent.
    fn exposed_draw(s: &Snapshot, w: &dyn BlockView) -> bool {
        matches!(s.dragon_phase, Some(5..=7)) && s.on_ground
            && (3.0..12.0).contains(&s.pos.horizontal_length())
            && w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
            && s.entities.iter().any(|e| e.alive && e.hostile && !e.is_player
                && e.short_kind() == "ender_dragon" && e.pos.horizontal_length() < 10.
                && (e.pos.y - s.pos.y).abs() < 9.)
            && s.entities.iter().any(|e| e.alive && e.short_kind() == "end_crystal")
    }

    fn crystals(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        use crate::geom::wrap_degrees;
        if Self::exposed_draw(s, w) {
            if s.using_item || s.in_water || s.in_lava || s.on_fire || !dry(w, s.feet())
                || s.count("bow") == 0 || crate::progression::ammo(s) == 0
                || self.interrupt_for_breath(s, s.feet())
            {
                return None;
            }
            return self.skirt_perch(s, w, true);
        }
        if s.tick < self.wait_for_arrow {
            return Some(observe());
        }
        if !s.on_ground
            || !dry(w, s.feet())
            || s.health < 10.
            || s.count("bow") == 0
            || !["arrow", "spectral_arrow", "tipped_arrow"]
                .iter()
                .any(|id| s.count(id) > 0)
        {
            return None;
        }
        let mut crystals: Vec<_> = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == "end_crystal"
                    && e.alive
                    && !e.uuid.is_empty()
                    && e.pos.is_finite()
                    && e.pos.distance(s.pos) > 14.
                    && !s.entities.iter().any(|p| {
                        (p.is_player || p.tamed || p.custom_named) && p.pos.distance(e.pos) < 14.
                    })
                    && self.crystal_budget(s, w, e)
            })
            .collect();
        crystals.sort_by_key(|e| {
            (
                self.shots.get(&e.uuid).copied().unwrap_or(0),
                e.pos.distance_sqr(s.pos) as u64,
                e.id,
            )
        });
        for e in crystals {
            let cap = e.pos.block().down();
            let caged = has_cage(w, cap);
            if self.spent_stance(e.id, s.feet(), caged) { continue; }
            let Some((yaw, pitch, flight)) = bow_arc(w, s.eye(), e.pos) else {
                continue;
            };
            if !s.held().is_some_and(|i| i.short() == "bow") {
                return Some((
                    "inventory.ensure_hotbar".into(),
                    Json::obj().with("item", "bow"),
                ));
            }
            let tolerance=if caged {0.04}else{0.2};
            if wrap_degrees(yaw - s.yaw).abs() > tolerance || (pitch - s.pitch).abs() > tolerance {
                return Some((
                    "player.look".into(),
                    Json::obj()
                        .with("yaw", yaw as f64)
                        .with("pitch", pitch as f64),
                ));
            }
            if s.using_item || s.vel.horizontal_length() > if caged {0.005}else{0.03} {
                return Some(observe());
            }
            if caged || cap.y >= 92 {
                self.crystal_stances.push((e.id, s.feet()));
            }
            self.wait_for_arrow = s.tick + 22 + flight + 4;
            let attempt = self.shots.entry(e.uuid.clone()).or_default();
            *attempt += 1;
            // A requested draw does not prove release, impact or destruction.
            self.last_crystal_request = Some(Json::obj()
                .with("tick", s.tick).with("entityId", e.id).with("cap", cap.arr())
                .with("from", s.feet().arr()).with("attempt", *attempt)
                .with("flightTicks", flight).with("stock", crate::progression::ammo(s))
                .with("caged", caged).with("yaw", yaw).with("pitch", pitch));
            return Some((
                "player.use_item_for".into(),
                Json::obj().with("item", "bow").with("ticks", 22),
            ));
        }
        None
    }

    // Horizon exposes the multipart dragon as a root plus hitboxes. The
    // root's center is not a damageable hitbox. Verify the perched head
    // and neck against both their network IDs and their measured pose.
    fn dragon_attack(s: &Snapshot, uuid: &str) -> Option<Step> {
        let root = s.entity_by_uuid(uuid)?;
        let (tool, args) = fight(s, "ender_dragon", Some(uuid), None)?;
        if root.pos.horizontal_length() >= 12. || root.pos.y >= s.pos.y + 14. {
            return None;
        }
        if let Some(head) = root.id.checked_add(1).and_then(|id| s.entity(id))
            && let Some(neck) = root.id.checked_add(2).and_then(|id| s.entity(id))
            && [head, neck].iter().all(|p| {
                p.short_kind() == "ender_dragon"
                    && p.alive
                    && !p.is_player
                    && !p.tamed
                    && !p.custom_named
                    && p.pos.is_finite()
            })
            && (head.pos.sub(root.pos).horizontal_length() - 6.5).abs() < 0.4
            && (neck.pos.sub(root.pos).horizontal_length() - 5.5).abs() < 0.4
            && (head.pos.y - root.pos.y + 1.).abs() < 0.5
            && head.pos.distance(neck.pos) < 1.3
            && let Some((tool, args)) = fight(s, "ender_dragon", Some(&head.uuid), None)
        {
            return Some((tool, args.with("seconds", 6)));
        }
        // A landing dragon can change from flight to the perched pose in
        // just a few ticks. Never pin a long combat order to its root.
        Some((tool, args.with("seconds", 2)))
    }

    // The client exposes radius as half the cloud's width. Reserve room
    // for growth and a motion tick, but never cancel a leg leaving a cloud.
    fn cloud_blocks(s: &Snapshot, from: Vec3, to: Vec3) -> bool {
        let delta = to.sub(from);
        s.entities.iter().any(|e| {
            if !e.alive || e.short_kind() != "area_effect_cloud" || !e.pos.is_finite() {
                return false;
            }
            let radius = (e.width * 0.5).clamp(3., 7.) + 1.5;
            let offset = e.pos.sub(from);
            let t = (offset.horizontal().dot(delta.horizontal()) / delta.horizontal().length_sqr().max(0.001)).clamp(0., 1.);
            let nearest = offset.sub(delta.scale(t));
            if nearest.y.abs() > 2.5 || nearest.horizontal_length() > radius {
                return false;
            }
            // Continuing to flee is safer than stopping to issue the same
            // command. Tangential movement inside a cloud is not an exit.
            t > 0. || offset.horizontal_length() + 0.2 >= e.pos.sub(to).horizontal_length()
        })
    }

    fn incoming_fireball(s: &Snapshot, e: &crate::snapshot::EntityInfo) -> bool {
        if !e.alive || e.short_kind() != "dragon_fireball" || !e.pos.is_finite() {
            return false;
        }
        let d = s.eye().sub(e.pos);
        if !e.vel.is_finite() || e.vel.length_sqr() < 0.0001 {
            return d.length_sqr() <= 16. * 16.;
        }
        let direction = e.vel.normalize();
        let along = d.dot(direction);
        d.length_sqr() <= 32. * 32. && along > 0.
            && d.sub(direction.scale(along)).length_sqr() < 6. * 6.
    }

    pub(crate) fn interrupt_for_breath(&self, s: &Snapshot, next: BlockPos) -> bool {
        if !matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end")
            || !s.in_world || s.dead || !s.on_ground || !s.pos.is_finite()
        {
            return false;
        }
        let to = next.bottom_center();
        if Self::cloud_blocks(s, s.pos, to) {
            return true;
        }
        s.entities.iter().any(|e| {
            if !Self::incoming_fireball(s, e) { return false; }
            // A leg already carrying us across the trajectory need not be
            // cancelled if it will move fully clear before impact.
            let ray = if e.vel.length_sqr() > 0.0001 && e.vel.is_finite() {
                e.vel.normalize()
            } else {
                s.eye().sub(e.pos).normalize()
            };
            let end = s.eye().add(to.sub(s.pos)).sub(e.pos);
            end.sub(ray.scale(end.dot(ray))).length_sqr() < 36.
        })
    }

    // The neck extends a block behind the hostile head and is three
    // blocks wide. A route that looks clear in 3D at the basin floor
    // can climb directly into it on the rim. Check each horizontal
    // segment, still permitting an escape from inside the margin.
    fn clears_seated_jaw(s: &Snapshot, from: Vec3, to: Vec3) -> bool {
        if !matches!(s.dragon_phase, Some(5..=7)) { return true; }
        let Some(head) = s.entities.iter().find(|e|
            e.alive && e.hostile && e.short_kind() == "ender_dragon") else { return true; };
        let neck = head.id.checked_add(1).and_then(|id| s.entity(id)).filter(|e|
            e.alive && !e.hostile && e.short_kind() == "ender_dragon"
                && (2.99..=3.01).contains(&e.width) && (0.6..=1.4).contains(&e.pos.distance(head.pos)));
        let delta = to.sub(from).horizontal();
        [Some(head), neck].into_iter().flatten().all(|part| {
            if part.pos.y > from.y.max(to.y) + 4.5 { return true; }
            let offset = part.pos.sub(from).horizontal();
            let t = (offset.dot(delta) / delta.length_sqr().max(0.001)).clamp(0., 1.);
            let margin = (part.width * 0.5 + 2.).min(s.pos.sub(part.pos).horizontal_length());
            offset.sub(delta.scale(t)).length() + 0.01 >= margin
        })
    }

    pub(crate) fn breath_dodge(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !w.block(s.feet().down()).is_some_and(|b| matches!(b.id.as_str(), "end_stone" | "bedrock")) {
            return None;
        }
        let incoming = s.entities.iter().filter(|e| {
            Self::incoming_fireball(s, e)
                || e.alive && e.short_kind() == "area_effect_cloud"
                    && (e.pos.y - s.pos.y).abs() <= 2.5
                    && e.pos.sub(s.pos).horizontal_length() <= (e.width * 0.5).clamp(3., 7.) + 2.5
        }).min_by_key(|e| (
            e.short_kind() != "area_effect_cloud", (e.pos.distance_sqr(s.pos) * 10.) as u64
        ));
        let fresh_hit = self
            .arena_hurt
            .is_some_and(|(t, p)| s.tick.saturating_sub(t) < 100 && p.dist_sqr(s.feet()) < 36);
        if incoming.is_none() && !fresh_hit {
            return None;
        }
        if !s.on_ground {
            return Some(observe());
        }
        let line = incoming.map_or(s.pos.horizontal(), |e| s.pos.sub(e.pos).horizontal());
        let away = if line.length_sqr() > 0.01 {
            line.normalize()
        } else {
            Vec3::new(1., 0., 0.)
        };
        let side = Vec3::new(-away.z, 0., away.x);
        let cloud = incoming.is_some_and(|e| e.short_kind() == "area_effect_cloud");
        // A hit under a descending or seated body is not a projectile.
        // A tangential route from beside the fountain can cut inward
        // during the first few moves and stay in the wing hitbox.
        let body = incoming.is_none() && fresh_hit && matches!(s.dragon_phase, Some(3..=7))
            && s.pos.horizontal_length() < 10.;
        let directions = if body {
            [away, away.add(side).normalize(), away.sub(side).normalize(),
             side.add(away.scale(0.4)).normalize(), away.scale(0.4).sub(side).normalize()]
        } else if cloud {
            [away, away.add(side).normalize(), away.sub(side).normalize(), side, side.scale(-1.)]
        } else {
            [side, side.scale(-1.), away, away.scale(-1.), away.add(side).normalize()]
        };
        for direction in directions {
            let target = s.pos.add(direction.scale(if cloud { 10. } else { 8. })).block();
            for rise in [0, 1, -1, 2, -2, 3, -3] {
                let q = target.offset(0, rise, 0);
                if !w.block(q.down()).is_some_and(|b| b.id == "end_stone")
                    || !dry(w, q)
                    || s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.short_kind() == "area_effect_cloud")
                            && e.pos.distance_sqr(q.center()) < 49.
                    })
                {
                    continue;
                }
                if checked_leg(s, w, q, false, |route| {
                    route.moves.len() <= 12
                        && route.moves.iter().all(|m| {
                            let d = m.to.bottom_center().sub(s.pos).horizontal();
                            if Self::cloud_blocks(s, s.pos, m.to.bottom_center()) { return false; }
                            let from = if m.from == s.feet() { s.pos } else { m.from.bottom_center() };
                            // From the edge of a podium block a lateral first
                            // step can actually end farther out even when its
                            // tangent projection is negative. Check the full
                            // segment against the same 0.1 inward allowance.
                            let outward = d.dot(away) >= -0.1 || body && m.from == s.feet()
                                && m.from.manhattan(m.to) == 1 && s.dragon_phase == Some(7)
                                && m.to.bottom_center().horizontal_length() >= s.pos.horizontal_length()
                                && {
                                    let t = (-s.pos.dot(d) / d.length_sqr().max(0.001)).clamp(0., 1.);
                                    s.pos.add(d.scale(t)).horizontal_length() + 0.1 >= s.pos.horizontal_length()
                                };
                            (!body || outward && d.dot(away) + 1. >= d.length() * 0.35
                                && Self::clears_seated_jaw(s, from, m.to.bottom_center())
                                && !s.entities.iter().any(|e| e.alive && e.hostile
                                    && e.short_kind()=="ender_dragon"
                                    && e.pos.distance(m.to.bottom_center()) + 0.25
                                        < e.pos.distance(s.pos).min(4.)))
                                && d.dot(direction) >= -0.1 && d.dot(direction) + 1. >= d.length()
                        })
                })
                .is_some()
                {
                    let (tool, args) = travel(q);
                    return Some((tool, args.with("breathEscape", true)));
                }
                break;
            }
        }
        None
    }

    fn recover_in_arena(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let radius = s.pos.horizontal_length();
        let in_cloud = self
            .arena_hurt
            .is_some_and(|(at, p)| s.tick.saturating_sub(at) < 100 && p.dist_sqr(s.feet()) < 36);
        if let Some(step) = self.breath_dodge(s, w) {
            if s.health < 17. {
                self.recovery_until = Some(s.tick.saturating_add(360));
            }
            return Some(step);
        }
        // A long recovery can expire just before hunger falls below
        // regeneration. Permit an actual meal on a quiet outer perch leg
        // even then. Never renew the recovery timer just for waiting.
        let expired = self.recovery_until.is_some_and(|until| s.tick >= until)
            && radius >= 17. && !s.on_fire && !s.in_water && !s.in_lava
            && w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone");
        if matches!(s.dragon_phase, Some(5..=7)) && (16.0..=28.).contains(&radius)
            && (s.health >= 17. || expired) && s.food < 18 && s.hurt_time == 0 && !in_cloud
            && s.on_ground && !s.using_item && dry(w,s.feet()) && s.damage_taken == 0.
            && !s.entities.iter().any(|e| e.alive && (Self::incoming_fireball(s,e)
                || (e.hostile || e.short_kind()=="area_effect_cloud") && e.pos.distance_sqr(s.pos)<100.))
            && s.inventory.iter().take(36).flatten().any(|i| i.count>0
                && i.short()!="chicken" && crate::inventory::food_value(i.short()).is_some())
        {
            return Some(("player.eat".into(),Json::obj()));
        }
        if s.health >= 17. || (radius > 35. && !in_cloud && self.recovery_until.is_none()) {
            self.recovery_until = None;
            return None;
        }
        if (s.health <= 14. || s.food < 18)
            && (self.recovery_until.is_none() || s.hurt_time > 0 || in_cloud)
        {
            self.recovery_until = Some(s.tick.saturating_add(360));
        }
        if s.tick >= self.recovery_until? {
            return None;
        }
        if !s.on_ground {
            return Some(observe());
        }
        if radius < 17. || s.hurt_time > 0 || in_cloud {
            let away = if radius < 1. {
                Vec3::new(1., 0., 0.)
            } else {
                s.pos.horizontal().normalize()
            };
            let side = Vec3::new(-away.z, 0., away.x);
            for lateral in [7., -7., 4., -4., 0.] {
                let forward = (21. - radius).clamp(0., 10.);
                let p = s
                    .pos
                    .add(away.scale(forward))
                    .add(side.scale(lateral))
                    .block();
                for dy in [0, 1, -1, 2, -2, 3, -3, 4, -4] {
                    let q = p.offset(0, dy, 0);
                    if q.dist_sqr(s.feet()) >= 16
                        && w.block(q.down()).is_some_and(|b| b.id == "end_stone")
                        && dry(w, q)
                        && !s
                            .entities
                            .iter()
                            .any(|e| e.alive && e.hostile && e.pos.distance_sqr(q.center()) < 25.)
                    {
                        return Some(travel(q));
                    }
                }
            }
        }
        if s.food < 20
            && s.inventory.iter().flatten().any(|i| {
                i.short() != "chicken"
                    && i.count > 0
                    && crate::inventory::food_value(&i.id).is_some()
            })
        {
            return Some(("player.eat".into(), Json::obj()));
        }
        // On the last ration, each fireball dodge can restart the 360-tick
        // wait even though food below 18 cannot regenerate HP. Stay on the
        // outer recovery tile but allow an already safe crystal shot. Never
        // start a pursuit, interrupt a bed attempt or lower the shot HP limit.
        if radius >= 17. && s.food < 18 && !in_cloud && !self.cycle.staging(s)
            && !s.using_item && s.hurt_time == 0 && s.damage_taken == 0.
            && !s.on_fire && !s.in_lava && !s.in_water
            && w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
            && !s.entities.iter().any(|e| e.alive && (Self::incoming_fireball(s, e)
                || (e.hostile || e.short_kind() == "area_effect_cloud")
                    && e.pos.distance_sqr(s.pos) < 144.))
            && let Some(shot) = self.crystals(s, w)
        {
            return Some(shot);
        }
        Some(observe())
    }

    // Seek a dry, inward-facing shooting position along a cage diagonal.
    // This is a movement hint only. The actual arrow is traced anew after
    // arrival from the measured position, not from the predicted one.
    fn cage_vantage(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !s.on_ground || s.health < 16. || s.count("bow") == 0 || s.count("arrow") == 0 {
            return None;
        }
        // Healing continues during a perch. Once the bed attempt is over,
        // use a clear outward lane to the cage instead of orbiting until
        // takeoff. Do not walk back through the mouth of the fountain.
        let perched = matches!(s.dragon_phase, Some(5..=7));
        if perched && (s.health < 18. || s.food < 16 || s.hurt_time > 0 || s.damage_taken > 0.
            || s.pos.horizontal_length() < 16. || s.using_item
            || self.arena_hurt.is_some_and(|(tick, _)| s.tick.saturating_sub(tick) < 100)
            || s.entities.iter().any(|e| e.alive && (e.is_player || e.tamed || e.custom_named
                || Self::incoming_fireball(s, e) || e.hostile && e.pos.distance_sqr(s.pos) < 49.)))
        {
            return None;
        }
        let mut best = None;
        for e in &s.entities {
            if e.short_kind() != "end_crystal"
                || !e.alive
                || !e.pos.is_finite()
                || e.pos.distance(s.pos) > 80.
                || !self.crystal_budget(s, w, e)
            {
                continue;
            }
            let cap = e.pos.block().down();
            if !w.block(cap).is_some_and(|b| b.id == "bedrock") {
                continue;
            }
            let caged = has_cage(w,cap);
            if perched && (!caged || e.uuid.is_empty()) { continue; }
            // A fireball can force us off a clear diagonal before drawing.
            // For the last cage only, allow up to three other distinct,
            // short approaches. After three recorded draws the final
            // reserve can fund up to three more distinct approaches.
            let visits = self.cage_visits.iter().filter(|(id, _)| *id == e.id).count();
            let retry = visits >= 3;
            let visit_limit = if caged && self.cage_reserve(s, e) { 9 } else { 6 };
            if retry && (visits >= visit_limit || !caged || e.uuid.is_empty()
                || s.hurt_time > 0 || s.damage_taken > 0. || s.using_item || s.food < 14
                || s.entities.iter().any(|p| p.alive && (p.is_player || p.tamed || p.custom_named
                    || p.id != e.id && p.short_kind() == "end_crystal"
                    || Self::incoming_fireball(s, p))))
            {
                continue;
            }
            let (offset, height) = if caged {
                (8..=15, 11..=25)
            } else if cap.y >= 92 {
                // Tall spikes need a shallow angle. Use the diagonal of
                // the tracked area for a longer line over the obsidian.
                (34..=39, 25..=48)
            } else {
                continue;
            };
            for (dx, dz) in [(1, 1), (-1, 1), (-1, -1), (1, -1)] {
                for d in offset.clone() {
                    let column = cap.offset(dx * d, 0, dz * d);
                    if column.center().horizontal_length() > 39. {
                        continue;
                    }
                    for drop in height.clone() {
                        let q = column.offset(0, -drop, 0);
                        if !w.block(q.down()).is_some_and(|b| b.id == "end_stone") || !dry(w, q) {
                            continue;
                        }
                        let dist = q.dist_sqr(s.feet());
                        // A long, shallow shot magnifies arrow spread at the
                        // narrow corner notch. Spend at most six extra walking
                        // blocks on a steeper lane outside perch windows.
                        let penalty = if caged && !perched {
                            1.5 * (d - 11).max(0) as f64
                        } else { 0. };
                        let score = (dist as f64).sqrt() + penalty;
                        if !(4..=900).contains(&dist)
                            || retry && dist > 18 * 18
                            || perched && (dist > 18 * 18
                                || q.bottom_center().horizontal_length() < s.pos.horizontal_length())
                            || best.is_some_and(|(cost, _, _, _)| cost <= score)
                            || self.cage_visits.contains(&(e.id, q))
                            || self.spent_stance(e.id, q, caged)
                            || e.pos.distance(q.bottom_center())<=14.
                            || Self::cloud_blocks(s,s.pos,q.bottom_center())
                            || s.entities.iter().any(|p| {
                                p.hostile && p.alive && p.pos.distance_sqr(q.center()) < 25.
                            })
                        {
                            break;
                        }
                        let eye = q.center().add(Vec3::new(0., 1.12, 0.));
                        if bow_arc(w, eye, e.pos).is_some() {
                            best = Some((score, e.id, q, retry));
                        }
                        break;
                    }
                }
            }
        }
        let (_, id, q, retry) = best?;
        let step = if perched || retry {
            // One bounded path check for the best angle. A failed approach
            // consumes no visit or shot and leaves ordinary orbit available.
            checked_leg(s, w, q, false, |route| {
                route.moves.len() <= 18 && route.moves.iter().all(|m| {
                    let p = m.to.bottom_center();
                    p.horizontal_length() >= (if perched { 16. } else { 8. }) && p.horizontal_length() <= 39.
                        && w.block(m.to.down()).is_some_and(|b| b.id == "end_stone")
                        && !self.interrupt_for_breath(s, m.to)
                        && !s.entities.iter().any(|e| e.alive && e.hostile
                            && e.pos.distance_sqr(p) < 49.)
                })
            })?
        } else {
            travel(q)
        };
        self.cage_visits.push((id, q));
        Some(step)
    }

    fn bow_covers(s: &Snapshot, arrows: u32) -> bool {
        s.inventory.iter().flatten().any(|i| {
            i.short() == "bow"
                && i.count > 0
                && i.durability_left().is_none_or(|n| n >= arrows)
        })
    }

    fn bow_reserve(s: &Snapshot, health: Option<f32>) -> bool {
        let arrows = s.count("arrow");
        health.is_some_and(|hp| hp > 0. && arrows as f32 >= hp * 1.5 + 12.)
            && Self::bow_covers(s, arrows)
    }

    // Enough for repeated ordinary open-flight shots, even when we cannot
    // cover a whole fight at the more conservative long-range budget.
    fn flight_surplus(&self, s: &Snapshot, health: Option<f32>, arrows: u32) -> bool {
        self.shots.len() >= 10 && s.tick >= self.wait_for_arrow
            && arrows >= 64
            && health.is_some_and(|hp| hp > 0. && arrows as f32 >= hp * 0.75 + 20.)
            && Self::bow_covers(s, arrows)
    }

    // A long series of failed approaches inside the scan radius can
    // repeatedly feed the sitting dragon another flame. Spend at most ten
    // seconds per thirty-second damage plateau inviting a takeoff instead.
    // This grants no arrow release, and direct contact is checked first.
    fn stalled_perch(&self, s: &Snapshot, head: &crate::snapshot::EntityInfo) -> bool {
        let Some((id, hp, since)) = self.steady_dragon else { return false };
        let elapsed = s.tick.saturating_sub(since);
        matches!(s.dragon_phase, Some(5..=7))
            && head.id == id && head.health == Some(hp)
            && elapsed >= 600 && elapsed % 600 < 200
            && self.flight_surplus(s, head.health, s.count("arrow"))
    }

    // A stone axe satisfies the survival gear plan and the ordinary
    // combat controller can equip it. Match its main inventory and wear
    // checks rather than requiring a sword that may never have been made.
    fn perch_weapon(s: &Snapshot) -> bool {
        s.inventory.iter().take(36).flatten().any(|i| {
            i.count > 0 && i.durability_left().is_none_or(|n| n > 2)
                && (i.short().ends_with("_sword")
                    || i.short().ends_with("_axe") && crate::inventory::attack_damage(&i.id) >= 6.)
        })
    }

    #[cfg(test)]
    pub(crate) fn arm_survey_for_test(&mut self) {
        for id in 0..10 {
            self.shots.insert(id.to_string(), 1);
        }
    }

    // A survey leg can outlast an entire close flyby. Only intercept an
    // ordinary tagged survey after the tower pass. The normal volley still
    // owns ammunition, visibility, cooldown and the two-second draw order.
    pub(crate) fn survey_pass(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        plan: &Json,
    ) -> Option<Step> {
        if s.tick % 4 != 0
            || s.tick < self.next_volley
            || self.shots.len() < 10
            || !matches!(s.dragon_phase, Some(0..=2))
            || plan.s("kind") != Some("dragon")
            || !s.in_world
            || s.dead
            || !s.on_ground
            || s.on_fire
            || s.in_water
            || s.in_lava
            || s.dimension.trim_start_matches("minecraft:") != "the_end"
            || s.health < 18.
            || s.food < 16
            || s.using_item
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || self
                .arena_hurt
                .is_some_and(|(at, _)| s.tick.saturating_sub(at) < 100)
            || self.recovery_until.is_some_and(|until| s.tick < until)
            || self.cycle.staging(s)
            || !(7.0..=22.).contains(&s.pos.horizontal_length())
        {
            return None;
        }
        let h = s.entity_by_uuid(plan.s("uuid")?)?;
        if !h.hostile
            || !h.alive
            || h.short_kind() != "ender_dragon"
            || !(0.9..=1.1).contains(&h.width)
            || !h.pos.is_finite()
            || !h.vel.is_finite()
            || h.vel.length() > 1.2
            || h.pos.horizontal_length() > 36.
            || !self.flight_surplus(s, h.health, s.count("arrow"))
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.is_player
                        || e.tamed
                        || e.custom_named
                        || e.short_kind() == "end_crystal"
                        || Self::incoming_fireball(s, e)
                        || e.id != h.id
                            && (e.hostile || e.short_kind() == "area_effect_cloud")
                            && e.pos.distance_sqr(s.pos) < 144.)
            })
            || !dry(w, s.feet())
            || !w
                .block(s.feet().down())
                .is_some_and(|b| b.id == "end_stone")
        {
            return None;
        }
        // Test projected clearance before stopping the walk. Never turn
        // a last glimpse of an outgoing head into a ground chase.
        for dt in [0., 12., 22.] {
            let p = h.pos.add(h.vel.scale(dt));
            if p.y < s.pos.y + 11.
                || p.distance(s.pos) > 40.
                || dt > 0.
                    && !crate::combat::line_of_sight(w, s.eye(), p.add(Vec3::new(0., 0.5, 0.)))
            {
                return None;
            }
        }
        self.volley(s, w, plan)
    }

    // Allow one short tracking draw against a close, passing dragon.
    // Back off before it can drag a ground pursuit toward the void.
    fn volley(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if s.tick < self.next_volley
            || !s.on_ground
            || s.health < 16.
            || (s.food < 14 && !crate::progression::end_ration_gap(s))
            || s.count("arrow") == 0
            || s.count("bow") == 0
            || s.pos.horizontal_length() > 29.
            || matches!(s.dragon_phase, Some(5..=7 | 9))
            || s.entities
                .iter()
                .any(|e| e.alive && e.short_kind() == "end_crystal")
        {
            return None;
        }
        let head = s.entity_by_uuid(plan.s("uuid")?)?;
        let (tool, args) = fight(s, "ender_dragon", Some(&head.uuid), None)?;
        if !crate::combat::line_of_sight(w, s.eye(), head.aabb().center()) {
            return None;
        }
        // During a landing an ordinary automatic bow order becomes a
        // melee chase when the jaw descends into the inner ring. Require
        // the projected draw to stay above that switch for the whole order.
        if s.dragon_phase == Some(3) && (!head.vel.is_finite() ||
            [12., 24., 40.].into_iter().any(|dt| head.pos.y + dt * head.vel.y < s.pos.y + 9.))
        { return None; }
        let arrows = s.count("arrow");
        // With a 24-arrow start and ten clean crystal shots, a permanent
        // reserve of twelve leaves only two boss shots. Once ten distinct
        // crystals have been targeted, allow another eight arrows. Attempts
        // do not prove kills: keep a retry reserve and always yield to a
        // visible crystal, including after it re-enters tracking.
        if arrows <= 12 && (arrows <= 4 || self.shots.len() < 10 || s.tick < self.wait_for_arrow) {
            return None;
        }
        // Limit a small quiver to open flight. Descent can turn through
        // the draw and a sitting dragon deflects arrows. Recheck the lane
        // through release instead of spending scarce shots on a wide exit.
        if arrows <= 24 {
            if !matches!(s.dragon_phase, Some(0..=2))
                || !head.hostile || !(0.9..=1.1).contains(&head.width)
                || !head.vel.is_finite() || head.vel.length() > 1.2
                || !dry(w, s.feet()) || s.hurt_time > 0 || s.damage_taken > 0. || s.using_item
                || s.entities.iter().any(|e| e.alive && (e.is_player || e.tamed || e.custom_named
                    || Self::incoming_fireball(s,e)))
            { return None; }
            for ticks in [12., 22.] {
                let p = head.pos.add(head.vel.scale(ticks));
                if p.y < s.pos.y + 9. || p.distance(s.pos) > 40.
                    || !crate::combat::line_of_sight(w, s.eye(), p.add(Vec3::new(0.,0.5,0.)))
                { return None; }
            }
        }
        let ordinary = head.pos.y >= s.pos.y + 11.
            && head.pos.distance(s.pos) <= 40.
            && head.pos.horizontal_length() <= 36.;
        // Both the crystal survey and a charge dodge end outside the
        // inner firing radius. Take a passing shot from solid island
        // ground before walking back, only if the draw stays in range.
        let outside = s.pos.horizontal_length() > 22.;
        if outside {
            if !ordinary || !matches!(s.dragon_phase, Some(0..=2))
                || !head.hostile || !(0.9..=1.1).contains(&head.width)
                || !head.vel.is_finite() || head.vel.length() > 1.2
                || s.health < 18. || s.food < 16 || s.damage_taken > 0. || s.hurt_time > 0
                || s.using_item || s.count("arrow") < 32 || s.tick < self.next_outer_pass
                || self.arena_hurt.is_some_and(|(t,_)| s.tick.saturating_sub(t) < 100)
                || !dry(w,s.feet()) || !w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
                || s.entities.iter().any(|e| e.alive && e.id != head.id &&
                    (e.is_player || e.tamed || e.custom_named || Self::incoming_fireball(s,e)
                        || (e.hostile || e.short_kind() == "area_effect_cloud")
                            && e.pos.distance_sqr(s.pos) < 144.))
            { return None; }
            for ticks in [12., 24.] {
                let p = head.pos.add(head.vel.scale(ticks));
                if p.y < s.pos.y + 10. || p.distance(s.pos) > 40.
                    || !crate::combat::line_of_sight(w,s.eye(),p.add(Vec3::new(0.,0.5,0.)))
                { return None; }
            }
            self.next_outer_pass = s.tick.saturating_add(160);
        } else if !ordinary {
            // Long damage plateaus can coincide with a low or wide orbit.
            // Check the same head's projected lane through draw completion.
            // The ordinary combat controller still owns tracking and release.
            let hp = head.health?;
            let (id, prior_hp, since) = self.steady_dragon?;
            if id != head.id || prior_hp != hp || since > s.tick { return None; }
            // A returning head can already be within bow range on our side
            // of the island. Start drawing before it crosses the survey ring
            // only when it will enter the ordinary lane by release.
            let early = s.tick - since < 600;
            // On the way up to a landing, the head can cross the near
            // side of the tower ring just outside ordinary draw range.
            // Only spend surplus after the tower survey, and insist that
            // the projected release is back inside the ordinary envelope.
            let inbound = (early || !Self::bow_reserve(s, Some(hp)))
                && s.dragon_phase == Some(2) && self.flight_surplus(s, head.health, arrows)
                && head.pos.distance(s.pos) > 40. && head.pos.y >= s.pos.y + 15.
                && head.vel.y >= 0. && !s.using_item
                && w.block(s.feet().down()).is_some_and(|b| b.id=="end_stone")
                && !s.entities.iter().any(|e| Self::incoming_fireball(s,e));
            if early && !inbound && (s.dragon_phase != Some(0) || s.using_item
                || head.pos.horizontal_length() <= 36. || arrows < 32
                || !w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
                || s.entities.iter().any(|e| Self::incoming_fireball(s, e)))
            { return None; }
            if s.tick < self.next_outer_pass
                || !head.hostile || !(0.9..=1.1).contains(&head.width)
                || !head.vel.is_finite() || head.vel.length() > 1.2
                || s.health < 18. || s.food < 16 || s.hurt_time > 0 || s.damage_taken > 0.
                || self.arena_hurt.is_some_and(|(t,_)| s.tick.saturating_sub(t) < 100)
                || !(inbound || Self::bow_reserve(s, Some(hp))) || !dry(w,s.feet())
                || s.entities.iter().any(|e| e.alive && e.id != head.id &&
                    (e.is_player || e.tamed || e.custom_named
                        || (e.hostile || e.short_kind() == "area_effect_cloud")
                            && e.pos.distance_sqr(s.pos) < 144.))
            { return None; }
            for ticks in [0., 12., 24.] {
                let p = head.pos.add(head.vel.scale(ticks));
                if inbound && (ticks == 24. && (p.distance(s.pos)>40. || p.horizontal_length()>36.)
                    || p.distance(s.pos) > head.pos.distance(s.pos))
                { return None; }
                if early && !inbound && (p.y < s.pos.y + 11. || p.distance(s.pos) > 40.
                    || (ticks == 24. && p.horizontal_length() > 36.))
                { return None; }
                if p.y < s.pos.y + 7. || p.horizontal_length() < 15.
                    || p.distance(s.pos) > 45.
                    || !crate::combat::line_of_sight(w,s.eye(),p.add(Vec3::new(0.,0.5,0.)))
                { return None; }
            }
            self.next_outer_pass = s.tick.saturating_add(160);
        }
        // Recheck the pass when the two-second order ends. A longer
        // cooldown can miss the remainder of an unobstructed flyby.
        // V161 spent four seconds between productive two-second orders
        // during open flight. After targeting all ten towers, a full
        // quiver can afford another ordinary pass at order expiry. This
        // only adjusts the recheck time. A reappearing crystal preempts
        // the next draw, and the full reserve still governs risky passes.
        let repeat_flight = ordinary && !outside && matches!(s.dragon_phase, Some(0..=2))
            && self.flight_surplus(s, head.health, arrows) && s.health >= 18. && s.food >= 16
            && s.damage_taken == 0. && !s.entities.iter().any(|e| Self::incoming_fireball(s, e));
        let cooldown = if (Self::bow_reserve(s, head.health) || repeat_flight) && s.hurt_time == 0 {
            40
        } else {
            64
        };
        self.next_volley = s.tick.saturating_add(cooldown);
        Some((tool, args.with("seconds", 2)))
    }

    // The seated dragon ignores arrows. A player inside 20 blocks feeds
    // another flame after 25 scan ticks. Outside that radius for 100 ticks
    // it can charge the player's position at launch. Keep crossing that
    // line instead of stopping to aim, including while phase 8 is active.
    fn outer_perch_leg(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if !matches!(s.dragon_phase, Some(3 | 5..=8)) || !s.on_ground || s.using_item
            || s.health < 18. || s.food < 16 || s.hurt_time > 0 || s.damage_taken > 0.
            || self.arena_hurt.is_some_and(|(at, _)| s.tick.saturating_sub(at) < 100)
            || !dry(w,s.feet()) || !w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
        { return None; }
        let h = s.entity_by_uuid(plan.s("uuid")?)?;
        if !h.alive || !h.hostile || h.short_kind() != "ender_dragon" || !h.pos.is_finite()
            || !(0.9..=1.1).contains(&h.width) || h.custom_named || h.is_player || h.tamed
            || s.entities.iter().any(|e| e.alive && (e.is_player || e.tamed || e.custom_named
                || e.short_kind() == "end_crystal" || Self::incoming_fireball(s,e)))
        { return None; }
        let turn = self.outer_turn.filter(|&(id, _, expiry)| id == h.id && s.tick <= expiry);
        let charge = s.dragon_phase == Some(8);
        if charge {
            // Only extend our own recent arc. A different charge may have
            // an unrelated bearing and must not inherit a stale direction.
            turn?;
        } else if !(Self::bow_reserve(s, h.health) || self.stalled_perch(s, h))
            || h.pos.horizontal_length() >= 12.
            || h.pos.y >= s.pos.y + 14.
        { return None; }
        let radius = s.pos.horizontal_length();
        if !(13.0..=32.).contains(&radius) { return None; }
        let out = s.pos.horizontal().normalize();
        let side = Vec3::new(-out.z, 0., out.x);
        let sign = turn.map_or(1., |(_, sign, _)| sign);
        // Move primarily outward until clear of the scan. Maintain enough
        // room for the offset podium, voxel rounding and a chord's sagitta.
        let across = if radius < 21. && !charge { 7. } else { 11. };
        let radial = if charge { radius.min(27.) } else { 25.5 };
        for direction in [sign, -sign] {
            let target = out.scale(radial).add(side.scale(across * direction));
            let column = Vec3::new(target.x, s.pos.y, target.z).block();
            let Some(p) = [0, 1, -1, 2, -2, 3, -3].into_iter()
                .map(|dy| column.offset(0, dy, 0))
                .find(|&p| dry(w,p) && w.block(p.down()).is_some_and(|b| b.id == "end_stone"))
            else { continue; };
            let minimum = radius.min(23.) - 0.75;
            let Some((tool,args)) = checked_leg(s,w,p,false,|route| {
                route.moves.len() <= 16 && route.moves.iter().all(|m| {
                    let at = m.to.bottom_center();
                    let along = at.sub(s.pos).dot(side) * direction;
                    at.horizontal_length() >= minimum && along >= -0.75
                        && at.distance_sqr(h.pos) >= 25.
                        && (!charge || along + 1.5 >= at.sub(s.pos).horizontal_length() * 0.75)
                        && w.block(m.to.down()).is_some_and(|b| b.id == "end_stone")
                        && !self.interrupt_for_breath(s,m.to)
                        && !s.entities.iter().any(|e| e.alive && e.id != h.id
                            && (e.hostile || e.short_kind() == "area_effect_cloud")
                            && at.distance_sqr(e.pos) < 64.)
                })
            }) else { continue; };
            self.outer_turn = Some((h.id, direction, s.tick.saturating_add(100)));
            return Some((tool, args.with("outerPerch", true).with("chargeDodge", charge)));
        }
        None
    }

    // The wide crystal orbit is usually outside melee range even on the
    // correct side of the podium. Close the angle by one short chord,
    // rechecking the moving jaw and clouds at the next decision. Keep a
    // clear buffer around the podium and never path through the dragon.
    fn perch_chord(&self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if !matches!(s.dragon_phase, Some(5..=7)) || !s.on_ground || s.health < 18.
            || (s.food < 16 && (s.food <= 6 || !crate::progression::end_ration_gap(s)))
            || s.hurt_time > 0 || s.damage_taken > 0. || s.using_item
            || self.arena_hurt.is_some_and(|(t,_)| s.tick.saturating_sub(t) < 100)
            || !Self::perch_weapon(s)
            || s.entities.iter().any(|e| e.alive && (e.is_player || e.custom_named || e.tamed
                || e.short_kind()=="end_crystal" || Self::incoming_fireball(s,e)))
        { return None; }
        let h=s.entity_by_uuid(plan.s("uuid")?)?;
        if !h.alive || !h.hostile || h.short_kind()!="ender_dragon" || !(0.9..=1.1).contains(&h.width)
            || !(4.0..9.5).contains(&h.pos.horizontal_length()) || (h.pos.y-s.pos.y).abs()>4.5
            || Self::bow_reserve(s,h.health) || !(9.0..=26.).contains(&s.pos.horizontal_length())
        { return None; }
        let here=s.pos.z.atan2(s.pos.x);
        let delta=h.pos.z.atan2(h.pos.x)-here;
        let turn=delta.sin().atan2(delta.cos());
        // Approach from the nearer side. Avoid standing in front of the
        // mouth when the head rotates to face us during a breath cycle.
        let side=if turn<0. {-1.} else {1.};
        let angle=here+(turn-side*0.48).clamp(-0.58,0.58);
        let radius=(s.pos.horizontal_length()-8.).clamp(11.,18.);
        // The first iron trial twice returned from the exact same shoulder
        // to a distant survey sector. When already on that shoulder during
        // flame, step sideways out of the line of fire instead. One short
        // sweep buys a fresh scan without chasing the head through a cloud.
        let column = |angle: f64| {
            let col = Vec3::new(radius*angle.cos(),s.pos.y,radius*angle.sin()).block();
            [0,1,-1,2,-2,3,-3].into_iter().map(|y| col.offset(0,y,0))
                .find(|&q| w.block(q.down()).is_some_and(|b| b.id=="end_stone") && dry(w,q))
        };
        let mut q = column(angle)?;
        let sweep = q.dist_sqr(s.feet()) < 4;
        if sweep {
            if s.tick < self.next_perch_sweep || s.dragon_phase != Some(5)
                || s.food < 16 || s.health < 20. || s.pos.horizontal_length() < 10.
                || !h.vel.is_finite() || h.vel.length() > 0.18
                || !dry(w,s.feet()) || self.interrupt_for_breath(s,s.feet())
            { return None; }
            q = column(here - side*0.34)?;
        }
        let limit = if sweep { 5 } else { 15 };
        if !(4..=limit*limit).contains(&q.dist_sqr(s.feet())) { return None; }
        let (tool,args) = checked_leg(s,w,q,false,|route| {
            route.moves.len()<=limit as usize && route.moves.iter().all(|m|{
                let at=m.to.bottom_center();
                at.horizontal_length()>=9. && at.distance(h.pos)>=4.
                    && (!sweep || at.distance(h.pos) >= s.pos.distance(h.pos)-0.5)
                    && w.block(m.to.down()).is_some_and(|b|b.id=="end_stone")
                    && !self.interrupt_for_breath(s,m.to)
                    && !s.entities.iter().any(|e| e.alive && e.id!=h.id
                        && (e.hostile || e.short_kind()=="area_effect_cloud") && at.distance_sqr(e.pos)<49.)
            })
        })?;
        Some((tool,args.with("perchSweep",sweep)))
    }

    // As on a final flank leg, a rotating jaw may cross the player before
    // the destination. Reuse the exact destination and contact revalidation.
    fn approach_chord(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        let (tool, args) = self.perch_chord(s,w,plan)?;
        let q = BlockPos::new(args.i("x")? as i32,args.i("y")? as i32,args.i("z")? as i32);
        if args.b("perchSweep") == Some(true) {
            self.next_perch_sweep = s.tick.saturating_add(180);
        }
        self.flank_leg = Some((q, plan.s("uuid")?.to_owned(), s.tick.saturating_add(80)));
        Some((tool,args.with("perchApproach",true)))
    }

    #[cfg(test)]
    pub(crate) fn arm_perch_for_test(&mut self, id: &str, to: BlockPos, until: u64) {
        self.flank_leg = Some((to, id.into(), until));
    }

    // The jaw may sweep through reach before navigation reports arrival.
    // Only preempt the exact dry flank leg, never an escape or unrelated goto.
    pub(crate) fn perch_contact(&mut self, s: &Snapshot, w: &dyn BlockView, to: BlockPos) -> Option<Step> {
        let (dest, uuid, until) = self.flank_leg.as_ref()?;
        if to != *dest || s.tick > *until || !matches!(s.dragon_phase, Some(5..=7))
            || !matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end")
            || !s.in_world || s.dead || s.health < 18. || s.hurt_time > 0 || s.damage_taken > 0.
        {
            self.flank_leg = None;
            return None;
        }
        if !s.on_ground || s.using_item || !dry(w, s.feet())
            || !w.block(s.feet().down()).is_some_and(|b| b.id == "end_stone")
            || self.interrupt_for_breath(s, s.feet())
        { return None; }
        let plan = Json::obj().with("uuid", uuid.as_str());
        self.flank_action(s, w, &plan, true)
    }

    // The sitting head is only a block wide. Approach the side of its
    // jaw on the island surface, outside the fountain and the line of fire.
    // An opportunity buys a short attack, never a prolonged body chase.
    fn flank(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        self.flank_leg = None;
        self.flank_action(s, w, plan, false)
    }

    fn flank_action(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json, contact_only: bool) -> Option<Step> {
        if !s.on_ground
            || s.health < 18.
            || (s.food < 16 && !crate::progression::end_ration_gap(s))
            || s.hurt_time > 0
            || self
                .arena_hurt
                .is_some_and(|(at, _)| s.tick.saturating_sub(at) < 100)
            || !Self::perch_weapon(s)
        {
            return None;
        }
        let head = s.entity_by_uuid(plan.s("uuid")?)?;
        let (tool, args) = fight(s, "ender_dragon", Some(&head.uuid), None)?;
        let perched = matches!(s.dragon_phase, Some(5..=7));
        if !head.hostile
            || head.width > 1.1
            || !(4.0..9.5).contains(&head.pos.horizontal_length())
            // The jaw can be over three blocks above the feet on a
            // sloping island. Actual reach is measured from the eye below.
            || (head.pos.y - s.pos.y).abs() > if perched { 4.5 } else { 3. }
            || head.pos.distance(s.pos) > 14.
            || s.entities.iter().any(|e| {
                e.alive
                    && e.id != head.id
                    && e.pos.distance_sqr(head.pos) < 64.
                    && (e.hostile
                        || e.is_player
                        || e.tamed
                        || e.custom_named
                        || e.short_kind() == "area_effect_cloud")
            })
        {
            return None;
        }
        let reach = if s.entity_reach > 0. { s.entity_reach.min(3.) } else { 3. };
        let neck = head.id.checked_add(1).and_then(|id|s.entity(id)).filter(|e|
            perched && e.short_kind()=="ender_dragon" && e.alive && !e.hostile && !e.is_player
                && !e.tamed && !e.custom_named && (2.99..=3.01).contains(&e.width)
                && (2.99..=3.01).contains(&e.height) && (0.6..=1.4).contains(&e.pos.distance(head.pos)));
        let reachable = |eye: Vec3, margin: f64| {
            [Some(head), neck].into_iter().flatten().any(|e| {
                let hit=e.aabb().clamp(eye);
                eye.distance(hit) < reach - margin && crate::combat::line_of_sight(w,eye,hit)
            })
        };
        if (perched || head.vel.length()<=0.18) && reachable(s.eye(), 0.15) {
            self.flank_leg = None;
            self.next_flank = s.tick.saturating_add(140);
            return Some((tool, args.with("seconds", 1)));
        }
        // No sprint reserve: use an existing contact only. Never
        // commit a walking player to a moving jaw or a breath lane.
        if contact_only || s.food <= 6 { return None; }
        // Do not cross a breath lane to force a melee hit when the
        // remaining bow supply comfortably covers the observed health.
        let reserve = Self::bow_reserve(s, head.health);
        // A full quiver still permits a few checked steps beside an
        // already close, exposed neck during the scan or roar. Never
        // initiate this short approach during the flame phase.
        let short_opening = matches!(s.dragon_phase, Some(6 | 7))
            && s.health >= 20. && s.food >= 18 && s.damage_taken == 0. && !s.using_item
            && neck.is_some_and(|n| s.eye().distance(n.aabb().clamp(s.eye())) < 6.)
            && !s.entities.iter().any(|e| e.alive && (e.is_player || e.tamed || e.custom_named
                || Self::incoming_fireball(s,e) || e.short_kind() == "end_crystal"));
        if s.tick < self.next_flank || (reserve && !short_opening) || head.vel.length()>0.18 {
            return None;
        }
        let out = head.pos.horizontal().normalize();
        let tangent = Vec3::new(-out.z, 0., out.x);
        let mut lanes = Vec::new();
        // The 3x3 neck projects outside the jaw. Stop on the first
        // reachable side tile rather than walking into the dragon's body.
        for side in [-4., 4., -3.25, 3.25, -2.35, 2.35] {
            let column = head
                .pos
                .add(tangent.scale(side))
                .add(out.scale(if neck.is_some() && side.abs() >= 3. { 1.6 } else { 0.65 }))
                .block();
            for dy in [0, -1, -2, 1, -3, -4] {
                if dy < -2 && !perched { continue; }
                let p = column.offset(0, dy, 0);
                let eye = p.center().add(Vec3::new(0., 1.12, 0.));
                let cost = p.dist_sqr(s.feet());
                // The eye-to-hitbox distance below includes vertical reach.
                // A seated jaw two blocks above the floor is still hittable.
                if cost > if reserve { 16 } else { 144 }
                    || lanes.contains(&(cost, p))
                    || !w.block(p.down()).is_some_and(|b| b.id == "end_stone")
                    || !dry(w, p)
                    || !reachable(eye, 0.35)
                {
                    continue;
                }
                lanes.push((cost, p));
            }
        }
        lanes.sort_by_key(|&(cost, _)| cost);
        // If the nearer shoulder is obstructed, try the other side before
        // returning to the orbit. Bound path checks even on broken terrain.
        let blocked = self.flank_miss;
        let (p, mut step) = lanes.into_iter().filter(|&(_, p)| !perched ||
            !blocked.is_some_and(|(from, dest, until)|
                from == s.feet() && dest == p && s.tick < until))
            .take(3).find_map(|(_, p)| {
                if !perched { return Some((p, travel(p))); }
                self.flank_miss = Some((s.feet(), p, s.tick.saturating_add(20)));
                let limit = if reserve { 4 } else { 14 };
                let step = checked_leg(s,w,p,false,|route|route.moves.len()<=limit && route.moves.iter().all(|m|{
                    let at=m.to.bottom_center();
                    at.horizontal_length()>=5. && !self.interrupt_for_breath(s,m.to)
                        && w.block(m.to.down()).is_some_and(|b|b.id=="end_stone")
                        && !s.entities.iter().any(|e|e.alive && e.id!=head.id
                            && (e.hostile || e.short_kind()=="area_effect_cloud") && at.distance_sqr(e.pos)<49.)
                }))?;
                Some((p, step))
            })?;
        // A failed approach is not an attack. Recheck the jaw after
        // a short reposition instead of losing six seconds of the perch.
        if perched {
            self.flank_miss = None;
            step.1.set("perchApproach", true);
            self.flank_leg = Some((p, head.uuid.clone(), s.tick.saturating_add(80)));
        }
        self.next_flank = s.tick.saturating_add(40);
        Some(step)
    }

    // A breath dodge can leave the next survey sector on the far side of
    // a sitting dragon. The straight chord then runs through its body.
    // Only replace such survey legs, after all combat orders have yielded.
    fn crosses_perch(s: &Snapshot, target: Vec3) -> bool {
        let from = s.pos.horizontal();
        if !matches!(s.dragon_phase, Some(3 | 5..=7)) || from.length() < 8. {
            return false;
        }
        let delta = target.horizontal().sub(from);
        let t = (-from.dot(delta) / delta.length_sqr().max(0.001)).clamp(0., 1.);
        from.add(delta.scale(t)).length() < from.length().min(10.) - 0.25
    }

    fn skirt_perch(&self, s: &Snapshot, w: &dyn BlockView, draw: bool) -> Option<Step> {
        let here = s.pos.horizontal();
        let radius = here.length();
        let out = here.normalize();
        let side = Vec3::new(-out.z, 0., out.x);
        let offsets = if draw { [0., 7., -7.] } else { [7., -7., 0.] };
        // A pursuer directly behind the radial exit can invalidate all
        // three diagonals. Keep two cardinal exits on the same contour.
        let radial = offsets.map(|offset| out.scale(radius.clamp(14., 24.)).add(side.scale(offset)));
        let axis = if side.x.abs() >= side.z.abs() { Vec3::new(1.,0.,0.) } else { Vec3::new(0.,0.,1.) };
        let lateral = [here.add(axis.scale(12.)), here.sub(axis.scale(12.))];
        for p in radial.into_iter().chain(lateral.into_iter().filter(|p| draw && p.length() >= 13.)) {
            let col = Vec3::new(p.x, s.pos.y, p.z).block();
            let Some(q) = [0, 1, -1, 2, -2, 3, -3].into_iter()
                .map(|dy| col.offset(0, dy, 0))
                .find(|&q| dry(w, q) && w.block(q.down()).is_some_and(|b| b.id == "end_stone"))
            else { continue; };
            if !(4..=196).contains(&q.dist_sqr(s.feet())) { continue; }
            if let Some((tool, args)) = checked_leg(s, w, q, false, |route| {
                route.moves.len() <= 15 && route.moves.iter().all(|m| {
                    let at = m.to.bottom_center();
                    let from = m.from.bottom_center();
                    at.horizontal_length() >= radius.min(10.) - 0.75
                        && (!draw || at.horizontal_length() + 0.25 >= from.horizontal_length())
                        && w.block(m.to.down()).is_some_and(|b| b.id == "end_stone")
                        && !self.interrupt_for_breath(s, m.to)
                        && !s.entities.iter().any(|e| {
                            if !e.alive || !(e.hostile || e.short_kind() == "area_effect_cloud"
                                || draw && (e.targeting_me || e.is_player || e.fuse_lit)) {
                                return false;
                            }
                            if draw && e.short_kind() == "ender_dragon" {
                                // A late scan may already have entered the
                                // five-block exclusion. Allow only egress.
                                return at.distance(e.pos) + 0.1 < from.distance(e.pos).min(5.);
                            }
                            at.distance_sqr(e.pos) < 25. || draw && at.distance_sqr(e.pos) < 49.
                                && at.distance(e.pos) + 0.25 < s.pos.distance(e.pos)
                        })
                })
            }) {
                return Some((tool, if draw { args.with("breathEscape", true).with("jawEscape", true) }
                    else { args.with("perchBypass", true) }));
            }
        }
        None
    }

    fn advance_sector(&mut self) {
        self.sector = if self.sector >= 19 {
            10
        } else {
            self.sector + 1
        };
    }

    // A chord across the island can end on the fountain rim. Generic
    // combat cannot pursue an airborne head from bedrock. Step off onto
    // immediately adjacent island terrain before choosing another orbit.
    fn leave_fountain_rim(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if !s.on_ground || s.using_item || s.health < 12. || !dry(w, f)
            || !matches!(s.dragon_phase, Some(0..=3))
            || f.bottom_center().horizontal_length() > 5. || (f.x == 0 && f.z == 0)
            || !w.block(f.down()).is_some_and(|b| b.id == "bedrock")
            || !s.entities.iter().any(|e| e.alive && e.hostile && e.short_kind() == "ender_dragon"
                && e.health.is_some_and(|hp| hp > 0.) && !e.tamed && !e.is_player && !e.custom_named)
        { return None; }
        let mut directions = [(1,0),(-1,0),(0,1),(0,-1)];
        let out = f.bottom_center().horizontal();
        let score = |(x,z): (i32,i32)| x * (2*f.x+1) + z * (2*f.z+1);
        directions.sort_by_key(|&d| -score(d));
        for (dx,dz) in directions {
            if out.length()<1.5 || score((dx,dz)) <= 0 { continue; }
            for dy in [0,1,-1] {
                let q = f.offset(dx,dy,dz);
                let at = q.bottom_center();
                if at.horizontal_length() <= out.length()
                    || !w.block(q.down()).is_some_and(|b| b.id == "end_stone")
                    || !dry(w,q) || self.interrupt_for_breath(s,q)
                    || s.entities.iter().any(|e| e.alive && (e.hostile || e.is_player
                        || e.short_kind()=="area_effect_cloud") && e.pos.distance_sqr(at) < 49.)
                { continue; }
                if let Some((tool,args)) = checked_leg(s,w,q,false,|route| route.moves.len()==1) {
                    return Some((tool,args.with("leaveFountain",true)));
                }
            }
        }
        // The detonation stance can be in the bowl, two bedrock
        // treads short of the island. A projectile dodge should not
        // be the only way to leave after the dragon takes off.
        if f.x.abs().max(f.z.abs()) > 2 || s.damage_taken > 0. || s.hurt_time > 0
            || s.in_water || s.in_lava || s.on_fire || s.vehicle.is_some()
        { return None; }
        for (dx,dz) in directions {
            if f.x*dx + f.z*dz <= 0 { continue; }
            let mut from = f;
            for distance in 1..=4 {
                let Some(to) = [0,1].into_iter().map(|dy|from.offset(dx,dy,dz))
                    .find(|&q| dry(w,q))
                else { break; };
                if self.interrupt_for_breath(s,to)
                    || s.entities.iter().any(|e| e.alive && (e.hostile || e.is_player
                        || e.short_kind()=="area_effect_cloud") && e.pos.distance_sqr(to.center())<49.)
                { break; }
                let Some(floor) = w.block(to.down()) else { break; };
                if floor.id=="bedrock" { from=to; continue; }
                if floor.id=="end_stone" && distance>1
                    && let Some((tool,args)) = checked_leg(s,w,to,false,|route| {
                        route.moves.len()==distance && route.moves.iter().all(|m|
                            m.to.x-m.from.x==dx && m.to.z-m.from.z==dz && m.to.y>=m.from.y)
                    })
                {
                    return Some((tool,args.with("leaveFountain",true).with("bowlSteps",distance)));
                }
                break;
            }
        }
        None
    }

    // Phase 2 sometimes climbs well above even a vertical full draw.
    // After surveying all towers, running another circuit cannot close
    // a vertical gap. Keep a short watch at a safe inner stance instead.
    fn watch_climb(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> bool {
        if s.dragon_phase != Some(2)
            || self.shots.len() < 10
            || s.tick < self.wait_for_arrow
            || !s.on_ground
            || s.using_item
            || s.hurt_time > 0
            || s.damage_taken != 0.
            || s.health < 17.
            || s.food < 14
            || s.on_fire
            || s.in_water
            || s.in_lava
            || !(9.0..=18.).contains(&s.pos.horizontal_length())
            || self
                .arena_hurt
                .is_some_and(|(at, _)| s.tick.saturating_sub(at) < 100)
            || !dry(w, s.feet())
            || !w
                .block(s.feet().down())
                .is_some_and(|b| b.id == "end_stone")
        {
            return false;
        }
        let Some(head) = plan.s("uuid").and_then(|id| s.entity_by_uuid(id)) else {
            return false;
        };
        if !head.alive
            || !head.hostile
            || head.short_kind() != "ender_dragon"
            || !(0.9..=1.1).contains(&head.width)
            || !head.health.is_some_and(|h| h > 0.)
            || !head.pos.is_finite()
            || !head.vel.is_finite()
            || head.vel.y < 0.
            || head.pos.y - s.pos.y < 51.
            || self.interrupt_for_breath(s, s.feet())
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.is_player
                        || e.tamed
                        || e.custom_named
                        || matches!(e.short_kind(), "end_crystal" | "dragon_fireball")
                        || (e.hostile || e.short_kind() == "area_effect_cloud")
                            && e.pos.distance_sqr(s.pos) < 144.)
            })
        {
            return false;
        }
        let (id, start) = *self.high_watch.get_or_insert((head.id, s.tick));
        head.id == id
            && s.tick
                .checked_sub(start)
                .is_some_and(|elapsed| elapsed < 200)
    }

    // A draw can finish with the centre over air while the heel still
    // overlaps a full end-stone tile. Restore that exact contact before
    // issuing another order. Never infer support from the ground flag.
    fn regain_footing(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if !s.on_ground || !s.pos.is_finite() || s.in_lava || s.in_water || s.on_fire
            || s.using_item || s.vehicle.is_some() || (s.pos.y - f.y as f64).abs() > 0.001
            || !(8.0..=36.).contains(&s.pos.horizontal_length())
            || !w.block(f.down()).is_some_and(|b| b.is_air())
        { return None; }
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let p = f.offset(dx,0,dz);
            let offset = p.bottom_center().sub(s.pos);
            if offset.x.abs().max(offset.z.abs()) >= 0.79
                || !w.block(p.down()).is_some_and(|b| b.id=="end_stone")
                || self.interrupt_for_breath(s,p)
                || s.entities.iter().any(|e| e.alive && (e.hostile || e.is_player ||
                    e.short_kind()=="area_effect_cloud") && e.pos.distance_sqr(p.center()) < 49.)
            { continue; }
            if let Some((tool,args)) = checked_leg(s,w,p,false,|route|route.moves.len()==1) {
                return Some((tool,args.with("regainFooting",true)));
            }
        }
        None
    }

    // The entity feed has a finite radius. Survey the ring from the inside
    // instead of pursuing an airborne dragon off the rim to find the fight.
    fn arena(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        // Low descending heads can look perched several ticks before
        // landing. A generic chase may then draw a bow, bypassing volley's
        // crystal and ammunition guards. Only explicit flank/volley orders
        // may engage while the live phase is known and supplies are low.
        let stock = crate::progression::ammo(s);
        let guarded = s.dragon_phase.is_some() && stock > 0 && s.count("bow") > 0 && (stock <= 24
            || s.entities.iter().any(|e| e.alive && e.short_kind() == "end_crystal"));
        // Even a large quiver cannot justify a generic chase through
        // the landing body. Keep checked volleys and revalidated seated
        // flank contact below. Never pursue from unsupported ground.
        let landing = s.dragon_phase == Some(3);
        let checked_only = guarded || matches!(s.dragon_phase, Some(3 | 5..=7));
        let attack = if !checked_only
            && plan.s("kind") == Some("dragon") {
            // A dragon can fly out of the client snapshot between planning
            // and dispatch. Keep surveying the island in that case.
            Self::dragon_attack(s, plan.s("uuid")?)
        } else {
            None
        };
        let staging = self.cycle.staging(s);
        if let Some(step) = island_landing(s, w, plan)
            .or_else(|| self.regain_footing(s, w))
            .or_else(|| self.recover_in_arena(s, w))
            .or_else(|| self.cycle.approach(s, w))
            .or_else(|| if staging { None } else { self.crystals(s, w) })
        {
            return Some(step);
        }
        if !w
            .block(s.feet().down())
            .is_some_and(|b| b.id == "end_stone")
        {
            if !staging && let Some(step) = self.leave_fountain_rim(s,w) {
                return Some(step);
            }
            if staging || checked_only {
                return Some(observe());
            }
            return attack;
        }
        let radius = s.pos.horizontal_length();
        let perched = plan
            .s("uuid")
            .and_then(|id| s.entity_by_uuid(id))
            .is_some_and(|e| e.pos.horizontal_length() < 12. && e.pos.y < s.pos.y + 14.);
        // Never idle at the fountain in a breath cloud. After the wide
        // tower survey, orbit close enough to respond to a landing.
        if !staging && (!perched || matches!(s.dragon_phase, Some(5..=7)))
            && let Some(step) = self.cage_vantage(s, w) {
            return Some(step);
        }
        if !staging && s.dragon_phase == Some(8)
            && let Some(step) = self.outer_perch_leg(s, w, plan)
        {
            return Some(step);
        }
        if !staging && !perched && let Some(step) = self.volley(s, w, plan) {
            return Some(step);
        }
        if !staging && self.watch_climb(s,w,plan) {
            return Some(observe());
        }
        // A short quiver must not bypass the checked approach and dispatch
        // a long chase through the breath lane. Keep the verified flank
        // available even after the last arrow has been spent.
        let ranged = s.count("bow") > 0 && s.count("arrow") > 12;
        let melee = perched && matches!(s.dragon_phase, Some(5..=7)) && Self::perch_weapon(s);
        if !staging && !landing && perched
            && (ranged || melee)
            && let Some(step) = self.flank(s, w, plan)
                .or_else(|| self.outer_perch_leg(s,w,plan))
                .or_else(|| self.approach_chord(s,w,plan))
        {
            return Some(step);
        }
        let survey = checked_only || staging || !perched || ranged || melee;
        let wide = self.sector < 10 && s.count("bow") > 0 && s.count("arrow") > 0;
        if radius < 36. && !survey && attack.is_some() {
            return attack;
        }
        let to = if survey {
            // A stale sector across the island routes strafing fire
            // through the podium. Use a local chord during bed staging.
            let angle = if staging && radius > 4. {
                s.pos.z.atan2(s.pos.x) + if s.tick < self.orbit_reverse_until { -0.55 } else { 0.55 }
            } else {
                std::f64::consts::TAU * (self.sector % 10) as f64 / 10.
            };
            let orbit = if staging {
                15.
            } else if wide {
                24.
            } else if perched && ranged {
                18.
            } else {
                12.
            };
            Vec3::new(angle.cos() * orbit, 0., angle.sin() * orbit)
        } else {
            s.pos.horizontal().normalize().scale(7.)
        };
        let delta = to.sub(s.pos.horizontal());
        if delta.length() < 4. {
            if survey {
                self.advance_sector();
                return Some(observe());
            }
            return attack.or_else(|| Some(observe()));
        }
        if survey && !staging && Self::crosses_perch(s, to) {
            self.advance_sector();
            return self.skirt_perch(s, w, false).or_else(|| Some(observe()));
        }
        let target = s
            .pos
            .add(delta.normalize().scale(delta.length().min(16.)))
            .block();
        for side in [0, -2, 2, -4, 4] {
            for rise in (-8..=12).rev() {
                let p = target.offset(side, rise, -side);
                if w.block(p.down()).is_some_and(|b| b.id == "end_stone") && dry(w, p)
                    && !Self::cloud_blocks(s, s.pos, p.bottom_center())
                    && !(staging && self.arena_hurt.is_some_and(|(tick, at)|
                        s.tick.saturating_sub(tick) < 1600 && p.dist_sqr(at) <= 64))
                {
                    if survey && delta.length() <= 16. {
                        self.advance_sector();
                    }
                    let (tool,mut args)=travel(p);
                    // Preserve sprint for active evasions, not routine
                    // sector surveys after the last meal.
                    if !staging && s.food <= 16 && crate::progression::end_ration_gap(s)
                        && !s.entities.iter().any(|e| e.alive && (Self::incoming_fireball(s,e)
                            || e.hostile && e.pos.distance_sqr(s.pos) < 144.))
                    {
                        args.set("allowSprint", false);
                    }
                    if staging {
                        args.set("cycleOrbit", true);
                    } else if survey && plan.s("kind") == Some("dragon") && self.shots.len() >= 10 {
                        args.set("dragonSurvey", true);
                    }
                    return Some((tool, args));
                }
            }
        }
        if survey {
            self.advance_sector();
        }
        if staging {
            // A blocked chord must not pin the player in one place.
            self.orbit_reverse_until = if s.tick < self.orbit_reverse_until {
                0
            } else {
                s.tick.saturating_add(60)
            };
            Some(observe())
        } else if melee || checked_only {
            Some(observe())
        } else { attack }
    }

    #[cfg(test)]
    pub(crate) fn solved_for_test(destination: Vec3) -> Self {
        Self { destination: Some(destination), triangulated: true, ..Self::default() }
    }

    fn solved_approach(&self) -> Option<Vec3> {
        self.destination.filter(|p| self.triangulated && self.room_search == 0 && p.is_finite())
    }

    // From the entrance bank the very same ocean can look like a new
    // crossing. Keep the solution for tunnel guidance, but retire it as
    // a surface destination before the first setback or stair is issued.
    pub(crate) fn approach_target(&self) -> Option<Vec3> {
        self.solved_approach().filter(|_| self.ocean.is_none())
    }

    pub(crate) fn stronghold_report(&self) -> Json {
        self.survey.report(
            self.destination.filter(|_| self.triangulated),
            self.flight.as_ref(),
        ).with("ocean", self.ocean_report()).with("roofSteps", self.roof_steps as u32)
            .with("roofTarget", self.roof_edge.as_ref().map(|(_, m)| m.to.arr()))
    }

    pub(crate) fn tracking_stronghold(&self) -> bool {
        self.flight.is_some() || !self.survey.rays.is_empty()
    }

    /// The first mission after crossing can be food or recovery, and by
    /// the next eye-material request the original portal may be unloaded.
    pub(crate) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if s.dragon_phase != Some(2) || s.dimension.trim_start_matches("minecraft:") != "the_end" {
            self.high_watch = None;
        }
        if !s.in_world || s.dead || s.dimension.trim_start_matches("minecraft:") != "the_nether" {
            self.blaze_farm = None;
            self.next_cage_probe = 0;
            self.blaze_flank = None;
        }
        self.cycle.observe(s, w);
        if let Some(lower) = self.cliff.landed(s, w) {
            if self.lower_stairs.len() == 8 { self.lower_stairs.pop_front(); }
            self.lower_stairs.push_back(lower);
        }
        if !s.in_world || s.dead || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld") {
            self.gallery = Default::default();
            self.doors = Default::default();
            self.frame_return = None;
            self.socket_watch = SocketWatch::default();
            self.frame_views.clear();
        } else {
            if let Some(view) = &mut self.frame_return { view.record(s, w); }
            if self.sight_corridor && self.roof_edge.is_none() {
                self.gallery.observe(s, w);
            }
        }
        if self.rearm.observe(s,w) {
            // Never carry a partially executed cut or its spent latch across dimensions.
            self.clearance = Default::default();
        }
        if self.off_gate_since.is_some()
            && (!s.in_world || s.dead || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
                || !s.pos.is_finite() || self.off_gate_since.is_some_and(|t| t > s.tick)
                || food_return::touching_gate(s,w))
        {
            self.off_gate_since = None;
        }
        if self.destination.is_none() && (s.dead || !s.in_world
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld"))
        {
            self.sight_corridor = false;
        }
        if (self.ocean.is_some() || self.landing.is_some() || !self.room_branches.is_empty() || self.roof_edge.is_some())
            && (s.dead || !s.in_world
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld"))
        {
            self.ocean = None;
            self.landing = None;
            self.room_steps.clear();
            self.room_branches.clear();
            self.roof_edge = None;
            self.roof_steps = 0;
            self.ocean_cuts = 0;
        }
        if !s.in_world || s.dead || !s.pos.is_finite() {
            self.live_dragon_parts.clear();
            self.steady_dragon = None;
            self.next_outer_pass = 0;
            return;
        }
        // Action handoffs may skip next() for most of a flight.
        if s.dimension.trim_start_matches("minecraft:") == "overworld" {
            if let Some(flight) = &mut self.flight {
                flight.sample(s, w, self.sight_survey);
                if s.entities
                    .iter()
                    .any(|e| e.alive && e.short_kind() == "eye_of_ender")
                {
                    self.note_drops(s);
                }
            }
        } else {
            self.flight = None;
        }
        // The native adapter has no hurt_time on some clients. Catch
        // health loss even if it happens between mission handoffs.
        if s.dimension.trim_start_matches("minecraft:") == "the_end" {
            // The feed shares one health pool between the dragon and eight
            // parts. The head can leave tracking before another observed part
            // enters its death animation. Keep only the preceding snapshot's
            // positive-health identities, never infer defeat from disappearance.
            let mut live = false;
            let mut count = 0;
            for e in s.entities.iter().filter(|e| {
                e.short_kind() == "ender_dragon" && !e.is_player && e.alive
            }) {
                live = true;
                if e.uuid.is_empty() || !e.health.is_some_and(|h| h.is_finite() && h > 0.) {
                    continue;
                }
                if e.hostile && (0.9..=1.1).contains(&e.width)
                    && let Some(hp) = e.health
                    && self.steady_dragon.is_none_or(|(id,old,since)|
                        id != e.id || old != hp || since > s.tick)
                {
                    self.steady_dragon = Some((e.id, hp, s.tick));
                }
                if let Some(part) = self.live_dragon_parts.get_mut(count) {
                    part.0 = e.id;
                    part.1.clone_from(&e.uuid);
                } else {
                    self.live_dragon_parts.push((e.id, e.uuid.clone()));
                }
                count += 1;
                if count == 9 { break; }
            }
            if live {
                self.witnessed_death = false;
            } else if !self.live_dragon_parts.is_empty() {
                self.witnessed_death = s.entities.iter().any(|e| {
                    e.short_kind() == "ender_dragon"
                        && !e.is_player
                        && !e.alive
                        && e.health == Some(0.)
                        && self.live_dragon_parts.iter().any(|(id, uuid)| {
                            e.id == *id && e.uuid.eq_ignore_ascii_case(uuid)
                        })
                });
            }
            self.live_dragon_parts.truncate(count);
            if s.health + 0.5 < self.last_arena_health {
                self.arena_hurt = Some((s.tick, s.feet()));
            }
            self.last_arena_health = s.health;
        } else {
            self.live_dragon_parts.clear();
            self.steady_dragon = None;
            self.next_outer_pass = 0;
            self.witnessed_death = false;
            self.last_arena_health = 0.;
            self.arena_hurt = None;
            self.recovery_until = None;
        }
        if let Some(hunt) = self.hunt.as_mut() {
            if hunt.dimension != s.dimension || s.tick < hunt.seen {
                self.hunt = None;
            } else if let Some(target) = s.entities.iter().find(|e| {
                e.uuid == hunt.uuid
                    && e.short_kind() == hunt.kind
                    && e.pos.is_finite()
            }) {
                if target.alive && target.health != Some(0.) {
                    hunt.at = target.pos;
                    hunt.seen = s.tick;
                    hunt.confirmed_death = false;
                } else if hunt.kind == "blaze" && !hunt.confirmed_death
                    && !target.alive && target.health.is_some_and(|hp| hp <= 0.)
                    && s.tick - hunt.seen <= 20 && target.pos.distance_sqr(hunt.at) <= 16.
                {
                    // The client feed reports the death animation before
                    // removal. Keep the last live position and pickup clock.
                    hunt.confirmed_death = true;
                }
            }
        }
        let in_nether = s.dimension.trim_start_matches("minecraft:") == "the_nether";
        if !in_nether || self.nether_arrival.is_some_and(|(_, t)| s.tick < t) {
            self.nether_arrival = None;
        }
        if in_nether && !self.returning {
            self.nether_coverage.record(s, w);
        }
        if in_nether && self.return_portal.is_none() {
            // The dimension change can precede the first loaded aperture.
            // Remember where to look, not a presumed portal. One second of
            // movement is enough to leave the four-block search radius.
            let (arrival, since) = *self.nether_arrival.get_or_insert((s.feet(),s.tick));
            let early = s.tick.saturating_sub(since) < 60;
            let scan = self.last_portal_scan.is_none_or(|tick|
                tick > s.tick || s.tick - tick >= if early { 5 } else { 20 });
            let inside = |p| w.block(p).is_some_and(|b| b.id == "nether_portal");
            let observed = if early && inside(arrival) {
                Some(arrival)
            } else if inside(s.feet()) {
                Some(s.feet())
            } else if scan {
                self.last_portal_scan = Some(s.tick);
                portal_near_cell(if early { arrival } else { s.feet() },w,"nether_portal",4)
            } else { None };
            if let Some(p) = observed {
                self.return_portal = Some(portal_floor(w,p));
                self.nether_arrival = None;
            }
        }
        if in_nether
            && (self.return_portal.is_some()
                || self.nether_arrival.is_some_and(|(_, t)| s.tick.saturating_sub(t) < 60))
            && s.on_ground
            && !self.returning
            && self.trail.back().is_none_or(|q| q.dist_sqr(s.feet()) >= 16)
            && dry(w, s.feet())
        {
            // Two cells apart can mean opposite sides of a thin wall.
            // Only an observed return to the same stand closes a loop.
            if let Some(i) = self.trail.iter().rposition(|&q| q == s.feet()) {
                self.trail.truncate(i + 1);
            } else {
                if self.trail.len() >= 512 {
                    self.trail.pop_front();
                }
                self.trail.push_back(s.feet());
            }
        }
    }

    fn record_hunt(&mut self, s: &Snapshot, kind: &'static str, step: &Step) -> Option<()> {
        let target = s.entity_by_uuid(step.1.s("uuid")?)?;
        self.blaze_volley = None;
        self.hunt = Some(Hunt {
            dimension: s.dimension.clone(),
            kind,
            uuid: target.uuid.clone(),
            seen: s.tick,
            at: target.pos,
            stock: s.count(ingredient(kind)),
            pickup_attempts: 0,
            confirmed_death: false,
            old_drops: s
                .entities
                .iter()
                .filter(|e| e.short_kind() == "item")
                .map(|e| e.id)
                .collect(),
        });
        Some(())
    }

    // Use a few isolated adult targets already on the route. Never scout
    // for optional equipment, revisit a surviving target, or chase across gaps.
    fn ranged_step(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !s.on_ground
            || s.health < 16.
            || s.food < 16
            || s.in_water
            || s.in_lava
            || s.on_fire
            || !dry(w, s.feet())
            || self.tracking_stronghold()
        {
            return None;
        }
        if let Some(h) = self
            .hunt
            .as_mut()
            .filter(|h| matches!(h.kind, "spider" | "chicken" | "skeleton"))
            && let Some(step) = h.pickup(s, w)
        {
            return Some(step);
        }
        let ready = crate::progression::usable_bow(s);
        let ammo = crate::progression::ammo(s);
        let armed = s.inventory.iter().take(36).flatten().any(|i| {
            (i.short().ends_with("_sword") || i.short().ends_with("_axe"))
                && crate::inventory::attack_damage(&i.id) >= 5.
                && i.durability_left().is_none_or(|d| d > 10)
        });
        for (kind, need) in [
            ("spider", !ready && s.count("string") < 3 && armed),
            (
                "skeleton",
                ammo < 24
                    && armed
                    && s.offhand().is_some_and(|i| {
                        i.short() == "shield" && i.durability_left().is_none_or(|d| d > 10)
                    }),
            ),
            (
                "chicken",
                ammo < 24 && s.count("feather") < 6 && (ready || s.count("string") >= 3),
            ),
        ] {
            if !need
                || self
                    .ranged_targets
                    .iter()
                    .filter(|(k, _)| *k == kind)
                    .count()
                    >= 4
            {
                continue;
            }
            let target = s
                .entities
                .iter()
                .filter(|e| {
                    e.short_kind() == kind
                        && !e.is_player
                        && !e.tamed
                        && !e.custom_named
                        && !e.uuid.trim().is_empty()
                        && e.alive
                        && e.health.is_none_or(|v| v > 0.)
                        && (kind != "chicken"
                            || (!e.hostile && e.width >= 0.38 && e.height >= 0.65))
                        && !self.ranged_targets.iter().any(|(_, uuid)| uuid == &e.uuid)
                        && e.pos.is_finite()
                        && e.pos.distance_sqr(s.pos) <= 100.
                        && e.pos.block().y == s.feet().y
                        && !s.entities.iter().any(|other| {
                            other.uuid != e.uuid
                                && other.alive
                                && other.hostile
                                && (other.pos.distance_sqr(s.pos) < 144.
                                    || other.pos.distance_sqr(e.pos) < 100.)
                        })
                        && crate::combat::line_of_sight(w, s.eye(), e.eye())
                        && (1..=24).all(|n| {
                            dry(w, s.pos.add(e.pos.sub(s.pos).scale(n as f64 / 24.)).block())
                        })
                })
                .min_by(|a, b| {
                    a.pos
                        .distance_sqr(s.pos)
                        .total_cmp(&b.pos.distance_sqr(s.pos))
                });
            if let Some(e) = target {
                let mut step = fight(s, kind, Some(&e.uuid), None)?;
                step.1.set("seconds", 12);
                self.record_hunt(s, kind, &step)?;
                self.ranged_targets.push((kind, e.uuid.clone()));
                return Some(step);
            }
        }
        None
    }

    pub(crate) fn remember_crossing(&mut self, w: &dyn BlockView, route: &[BlockPos]) {
        if !self.sea_return.is_empty() || route.len() < 4 { return; }
        // The final two treads are a protected natural landing. The inbound
        // spiral and narrow span can still be used by return_home().
        self.sea_return = std::sync::Arc::new(route[..route.len() - 2].iter().copied().collect());
        if self.return_portal.is_none() {
            self.return_portal = portal_near_cell(route[0], w, "nether_portal", 2);
        }
    }

    pub(crate) fn nether_move(&self, s: &Snapshot, to: BlockPos) -> Option<crate::path::Move> {
        self.cliff.checked(s, to)
    }

    fn acquire(&mut self, s: &Snapshot, w: &dyn BlockView, kind: &'static str) -> Option<Step> {
        if kind == "blaze" && self.keep_blaze_gap(s, w) {
            return Some(observe());
        }
        if let Some(h) = self.hunt.as_mut().filter(|h| h.kind == kind)
            && let Some(step) = h.pickup(s, w)
        {
            return Some(step);
        }
        if let Some(old) = self.hunt.take()
            && old.kind == kind && old.dimension == s.dimension
        {
            if kind == "blaze" && let Some(step) = self.flank_after_hit(s, w, &old) {
                return Some(step);
            }
            if s.entity_by_uuid(&old.uuid).is_some_and(|e| e.alive && e.health != Some(0.)) {
                let delay = if kind == "blaze" && self.blaze_farm.as_ref()
                    .is_some_and(|farm| farm.released(&old.uuid)) { 60 } else { 600 };
                self.cooldown = Some((old.uuid.clone(), s.tick.saturating_add(delay)));
            }
            if kind == "blaze" {
                self.finish_blaze(s, w, &old);
            }
        }
        if kind == "blaze" && let Some(step) = self.bow_acquire(s,w) {
            return Some(step);
        }
        let skip = self
            .cooldown
            .as_ref()
            .filter(|(_, t)| s.tick < *t)
            .map(|(id, _)| id.as_str());
        let nether = matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether");
        let target = if nether {
            s.entities
                .iter()
                .filter(|e| {
                    e.short_kind() == kind
                        && e.alive
                        && !e.is_player
                        && !e.tamed
                        && !e.custom_named
                        && !e.uuid.trim().is_empty()
                        && Some(e.uuid.as_str()) != skip
                        && e.health.is_none_or(|hp| hp > 0.)
                        && safe_chase(s, w, e)
                })
                .min_by_key(|e| (kind == "blaze" && fortress::farm::drop_risk(s, w, e.pos),
                    e.pos.block().dist_sqr(s.feet())))
                .map(|e| e.uuid.as_str())
        } else {
            None
        };
        if (!nether || target.is_some())
            && let Some(step) = fight(s, kind, target, skip)
        {
            self.record_hunt(s, kind, &step)?;
            if nether && kind == "blaze" {
                self.arm_blaze(s, w, &step);
            }
            return Some(step);
        }
        if !nether {
            return None;
        }
        self.returning = false;
        if let Some(step) = self.clearance.exit(s,w) { return Some(step); }
        if kind == "blaze"
            && let Some((p, step)) = self.blaze_landing(s, w, skip)
        {
            self.visit(p);
            return Some(step);
        }
        if kind == "blaze" && let Some(farm) = self.blaze_farm.as_mut()
            && let Some(step) = farm.trench(s, w, skip)
        {
            if step.0 == "combat.start_entity" {
                self.record_hunt(s, kind, &step)?;
            }
            return Some(step);
        }
        if kind == "blaze" && self.blaze_farm.is_none() && s.tick >= self.next_cage_probe {
            self.next_cage_probe = s.tick.saturating_add(40);
            self.blaze_farm = fortress::farm::Farm::sighted(s, w, skip);
        }
        if kind == "blaze"
            && let Some(farm) = self.blaze_farm.as_mut()
            && let Some(step) = farm.stage(s, w, skip)
        {
            return Some(step);
        }
        // Approach a distant visible mob on foot, reacquiring its UUID
        // only after a fresh snapshot confirms safe pursuit distance.
        let mut sightings: Vec<_> = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == kind
                    && e.alive
                    && !e.is_player
                    && !e.tamed
                    && !e.custom_named
                    && !e.uuid.trim().is_empty()
                    && e.pos.is_finite()
                    && e.health.is_none_or(|hp| hp > 0.)
                    && Some(e.uuid.as_str()) != skip
                    && (12.0..=32.0).contains(&e.pos.distance(s.pos))
                    && crate::combat::line_of_sight(w, s.eye(), e.eye())
            })
            .map(|e| (e.pos.block().dist_sqr(s.feet()), e.pos.block()))
            .collect();
        sightings.sort_unstable();
        for (_, mob) in sightings.into_iter().take(2) {
            let towards = s
                .feet()
                .bottom_center()
                .sub(mob.bottom_center())
                .horizontal()
                .normalize();
            let stand = mob.bottom_center().add(towards.scale(5.)).block();
            if !self.visited.iter().any(|p| p.dist_sqr(stand) < 9)
                && let Some(step) = (if kind == "blaze" {
                    fortress::outbound_leg(s, w, stand)
                } else {
                    nether_leg(s, w, stand, false)
                })
            {
                self.visit(stand);
                return Some(step);
            }
        }
        // The spiral was built by a separate controller, so visits and the
        // ordinary travel trail do not cover it. Exclude it from generic
        // outward exploration only, after direct sightings and combat.
        struct SurveyView<'a>(&'a dyn BlockView, &'a std::collections::BTreeSet<BlockPos>);
        impl BlockView for SurveyView<'_> {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                if self.1.contains(&p) { None } else { self.0.block(p) }
            }
            fn min_y(&self) -> i32 { self.0.min_y() }
            fn max_y(&self) -> i32 { self.0.max_y() }
        }
        let mut excluded = self.sea_return.clone();
        for &p in &self.lower_stairs {
            if s.feet().y > p.y && s.feet().dist_sqr(p) > 3 {
                std::sync::Arc::make_mut(&mut excluded).insert(p);
            }
        }
        let view = SurveyView(w, &excluded);
        let w: &dyn BlockView = if excluded.is_empty() || excluded.contains(&s.feet()) {
            w
        } else {
            &view
        };
        if self.cliff_enabled && self.cliff.pending()
            && let Some(step) = self.cliff.dispatch(s, w)
        {
            return Some(step);
        }
        // Offset each scan after a missed cue to cover thin stairs and bridges
        // between grid samples, and look several storeys above/below our level.
        let feet = travel_origin(s, w);
        let mut candidates = Vec::new();
        let offset = self.nether_bearing % 9;
        for x in -8..=8 {
            for z in -8..=8 {
                if x * x + z * z < 4 {
                    continue;
                }
                for dy in -15..=15 {
                    let p =
                        feet.offset(x * 3 + (offset % 3) as i32, dy, z * 3 + (offset / 3) as i32);
                    let Some(floor) = w.block(p.down()) else {
                        continue;
                    };
                    let cue = if kind == "blaze" {
                        matches!(
                            floor.id.as_str(),
                            "nether_bricks" | "nether_brick_stairs" | "nether_brick_slab"
                        )
                    } else {
                        floor.id == "warped_nylium"
                    };
                    if cue && !self.visited.iter().any(|q| q.dist_sqr(p) <= 25) && dry(w, p) {
                        candidates.push((feet.dist_sqr(p), p));
                    }
                }
            }
        }
        candidates.sort_unstable();
        let mut checked = Vec::new();
        for (_, p) in candidates {
            if checked.iter().any(|q| p.dist_sqr(*q) < 9) {
                continue;
            }
            checked.push(p);
            if let Some(step) = fortress::outbound_leg(s, w, p) {
                self.visit(p);
                return Some(step);
            }
            if checked.len() >= 5 {
                break;
            }
        }
        self.nether_bearing = self.nether_bearing.wrapping_add(1);
        if kind == "blaze"
            && let Some(step) = self.fortress_leg(s, w)
        {
            return Some(step);
        }
        let mut leg = self.surface_leg(s, w, None);
        if kind == "blaze" {
            let stale = leg.as_ref().is_none_or(|(p, _)| self.stale_frontier(feet, *p)
                || self.nether_coverage.covered(feet, *p));
            if let Some(fresh) = self.nether_coverage.escape(s, w, stale, self.nether_bearing) {
                leg = Some(fresh);
            } else if stale && let Some(step) = self.spent_pocket(s, w) {
                return Some(step);
            }
        }
        // A terminal shelf can still see a long dry route back along its
        // own bridge, particularly after restarting without visit history.
        if self.cliff_enabled && (leg.is_none() || fortress::egress::cornered(w, feet))
            && let Some(step) = self.cliff.dispatch(s, w)
        {
            return Some(step);
        }
        if let Some((p, step)) = leg {
            self.visit(p);
            self.last_survey = Some(p);
            self.survey_origin = Some(feet);
            return Some(step);
        }
        // A last rod can leave us in the same narrow corridor that
        // required a checked turn on the inbound hunt. The switch to
        // pearls must not disable that exit. Avoid repeatedly issuing
        // a failed walk while the ordinary survey rays rotate.
        if let Some((p,step))=fortress::alley_exit(s,w)
            && !self.alley_attempt.is_some_and(|(from,to,t)| from == feet && to == p
                && s.tick.checked_sub(t).is_some_and(|dt| dt < 100))
        {
            self.alley_attempt=Some((feet,p,s.tick));
            self.visit(p);
            self.last_survey=Some(p);
            self.survey_origin=Some(feet);
            return Some(step);
        }
        if kind == "blaze"
            && (self.visited.len() >= 3 || fortress::notched(s, w, feet))
            && let Some((p, step)) = self.nether_coverage.shelf_turn(s, w)
        {
            self.visit(p);
            self.last_survey = Some(p);
            self.survey_origin = Some(feet);
            return Some(step);
        }
        // A failed survey cannot keep the previous heading pinned. Allow
        // the next pass to rotate even while we stand on its endpoint.
        self.last_survey = None;
        self.survey_origin = None;
        self.clearance.probe(s);
        // No validated way out. Do not fall through to unrestricted XZ
        // exploration, which is unsafe at the edge of a lava ocean.
        Some(observe())
    }

    fn visit(&mut self, p: BlockPos) {
        if self.visited.len() >= 24 {
            self.visited.pop_front();
        }
        self.visited.push_back(p);
    }

    fn surface_leg(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        home: Option<BlockPos>,
    ) -> Option<(BlockPos, Step)> {
        let feet = travel_origin(s, w);
        let mut choices = Vec::new();
        let base = if let Some(to) = home {
            let d = to.center().sub(s.pos);
            d.z.atan2(d.x)
        } else if let Some(last) = self.last_survey.filter(|q| q.dist_sqr(feet) <= 4)
            // A confirmed short alley turn establishes the corridor
            // axes even when the landing is only one or two tiles away.
            && let Some(prev) = self.survey_origin.filter(|&q| q.dist_sqr(last) >= 9
                || feet == last && q != last && self.alley_attempt.is_some_and(|(from,to,_)|
                    from == q && to == last))
                .or_else(|| self.trail.iter().rev().copied().find(|q| q.dist_sqr(last) >= 64))
        {
            let d = last.center().sub(prev.center());
            d.z.atan2(d.x)
        } else {
            self.nether_bearing as f64 * 2.3999632297
        };
        for i in 0..12 {
            let a = base + i as f64 * std::f64::consts::TAU / 12.;
            let screened = home.is_none() && !fortress::open_bearing(w,feet,a);
            for r in [14., 8., 4.] {
                let x = (r * a.cos()).round() as i32;
                let z = (r * a.sin()).round() as i32;
                for y in [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6] {
                    let p = feet.offset(x, y, z);
                    if !dry(w, p) {
                        continue;
                    }
                    let score = if let Some(to) = home {
                        if p.dist_sqr(to) >= feet.dist_sqr(to) {
                            continue;
                        }
                        p.dist_sqr(to)
                    } else {
                        // All four-block rays lie inside the five-block
                        // exclusion around our own landing. Ignore that
                        // single footprint only for a genuinely fresh bend.
                        let stale = self.stale_frontier(feet, p);
                        if self.visited.iter().any(|&q| q.dist_sqr(p) < 25 && (q != feet || stale)) {
                            continue;
                        }
                        // Prefer a fresh short bend over a longer reverse along
                        // the approach. Keep the reverse available in a cul-de-sac.
                        let danger = fortress::piglin_exposure(s, p);
                        -r as i64 * 5 + 2 * i64::from(y.abs()) + i.min(12 - i) * 12
                            + if stale { 140 } else if self.nether_coverage.covered(feet,p) { 110 } else { 0 }
                            + if danger { 300 } else { 0 }
                            + if screened { 230 } else { 0 }
                    };
                    choices.push((score, p));
                    break;
                }
            }
        }
        choices.sort_unstable();
        let mut attempts = [0; 3];
        for (_, p) in choices {
            let d = feet.dist_sqr(p);
            let tier = if d >= 144 {
                0
            } else if d >= 49 {
                1
            } else {
                2
            };
            if attempts[tier] >= 3 {
                continue;
            }
            attempts[tier] += 1;
            if home.is_some() {
                if let Some(step) = nether_leg(s, w, p, false) {
                    return Some((p, step));
                }
                continue;
            }
            if let Some(step) = fortress::outbound_leg(s, w, p) {
                // Long detours are dispatched only to the eighteenth move.
                // History and the next bearing must use that actual landing.
                let dest = BlockPos::new(
                    step.1.i("x")? as i32, step.1.i("y")? as i32, step.1.i("z")? as i32,
                );
                if dest != p && (self.visited.iter().any(|q| q.dist_sqr(dest) < 25)
                    || self.stale_frontier(feet, dest)) {
                    continue;
                }
                return Some((dest, step));
            }
        }
        None
    }

    fn return_home(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.returning = true;
        let p = self.return_portal.or_else(|| {
            // Do not accidentally replace an unobserved arrival with a
            // second gate near the end of an early food or evasion leg.
            if let Some((at, tick)) = self.nether_arrival
                && s.tick.saturating_sub(tick) < 60 && at.dist_sqr(s.feet()) > 16
            {
                return portal_near_cell(at, w, "nether_portal", 4);
            }
            portal_near(s, w, "nether_portal", 12)
        })?;
        let p = if w.block(p).is_some_and(|b| b.id == "nether_portal") {
            portal_floor(w, p)
        } else { p };
        self.return_portal = Some(p);
        match w.block(p) {
            Some(b) if b.id == "nether_portal" => {
                if s.feet().dist_sqr(p) <= 1
                    && w.block(s.feet()).is_some_and(|b| b.id == "nether_portal")
                {
                    return Some(observe());
                }
                if let Some(step) = nether_leg(s, w, p, true) {
                    return Some(step);
                }
                // A lava edge can veto one column without making the
                // entire aperture unsafe. Try only a contiguous live
                // column of this same gate, with the same route checks.
                for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                    let q = p.offset(x,0,z);
                    if [p, q].into_iter().all(|at|
                        w.block(at.down()).is_some_and(|b| b.id == "obsidian")
                        && w.block(at).is_some_and(|b| b.id == "nether_portal")
                        && w.block(at.up()).is_some_and(|b| b.id == "nether_portal"))
                        && let Some(step) = nether_leg(s, w, q, true)
                    {
                        return Some(step);
                    }
                }
            }
            Some(_) => {
                self.return_portal = None;
                return None;
            }
            None => {}
        }
        // Retrace observed stands even if the way around a lava chasm
        // initially increases Euclidean distance to the portal.
        // As on the outbound leg, a nearby stand may be separated by a
        // wall. Let the checked route below take any available shortcut.
        if let Some(i) = self.trail.iter().rposition(|&q| q == s.feet()) {
            self.trail.truncate(i)
        }
        for q in self.trail.iter().rev().take(5).rev() {
            if let Some(step) = nether_leg(s, w, *q, false) {
                return Some(step);
            }
        }
        self.surface_leg(s, w, Some(p)).map(|(_, step)| step)
    }

    fn track(&mut self, s: &Snapshot, w: &dyn BlockView, sight: bool) -> Option<Step> {
        let flight = self.flight.as_mut()?;
        flight.sample(s, w, sight);
        if flight.pending(s.tick) {
            return Some(observe());
        }
        let flight = self.flight.take()?;
        if let Some((destination, solved)) = self.survey.finish(&flight) {
            self.destination = Some(destination);
            self.triangulated = solved;
        } else {
            // A missing or occluded eye cannot justify a rapid repeat.
            self.retry_after = s.tick.saturating_add(100);
        }
        self.eye_pickup(s, w, flight.last()?)
    }

    fn note_drops(&mut self, s: &Snapshot) {
        self.old_eye_drops.extend(
            s.entities
                .iter()
                .filter(|e| e.short_kind() == "item")
                .map(|e| e.id),
        );
    }

    // The adapter cannot verify an item stack in flight. Ignore ambiguous,
    // stale or airborne drops and rely on inventory to establish recovery.
    fn eye_pickup(&self, s: &Snapshot, w: &dyn BlockView, last: Vec3) -> Option<Step> {
        if !s.on_ground
            || s.in_lava
            || s.in_water
            || s.on_fire
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || !dry(w, s.feet())
            || s.health < 10.
        {
            return None;
        }
        let mut drops = s.entities.iter().filter(|e| {
            e.alive
                && e.short_kind() == "item"
                && !self.old_eye_drops.contains(&e.id)
                && e.pos.is_finite()
                && e.pos.sub(last).horizontal_length() < 2.5
                && (e.pos.y - last.y).abs() < 10.
        });
        let drop = drops.next()?;
        let to = drop.pos.block();
        let distance = drop.pos.sub(s.pos).horizontal_length();
        if drops.next().is_some()
            || distance > 15.
            || (to.y - s.feet().y).abs() > 2
            || drop.vel.y.abs() > 0.1
            || !crate::combat::line_of_sight(w, s.eye(), drop.pos)
        {
            return None;
        }
        // A routine retrieval should take at most a few seconds. Allow
        // slightly more time when another throw would use the frame reserve.
        let budget = if s.count("ender_eye") <= 12 { 18. } else { 14. };
        checked_leg(s, w, to, false, |route| {
            route.moves.len() <= 18
                && route.cost <= (distance + 3.).min(budget) * crate::path::cost::WALK_ONE_BLOCK
                && route.moves.iter().all(|m| {
                    (m.to.y - s.feet().y).abs() <= 2
                        && !s.entities.iter().any(|e| {
                            e.alive
                                && (e.hostile || e.fuse_lit || e.targeting_me)
                                && e.pos.distance_sqr(m.to.center()) < 36.
                        })
                })
        })
    }

    fn remember_wings(&mut self, w: &dyn BlockView, alternatives: Vec<BlockPos>, selected: BlockPos) {
        for other in alternatives {
            if !gallery::nearby(w, other, selected) {
                if self.room_branches.len() == 24 {
                    self.room_branches.remove(0);
                }
                self.room_branches.push(other);
            }
        }
    }

    fn room_cue(w: &dyn BlockView, p: BlockPos) -> Option<u8> {
        match w.block(p.down())?.id.as_str() {
            "end_portal_frame" | "end_portal" => Some(0),
            "cobblestone_stairs" if gallery::stair_center(w,p) => Some(1),
            "mossy_stone_bricks"
            | "cracked_stone_bricks"
            | "stone_bricks"
            | "infested_stone_bricks"
            | "infested_mossy_stone_bricks"
            | "infested_cracked_stone_bricks"
            | "stone_brick_stairs"
                if dry(w, p) =>
            {
                Some(1)
            }
            _ => None,
        }
    }

    // A distant floor is evidence for a search direction, not permission
    // to tunnel straight down. Recheck each landing before another cut.
    fn room_leg(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        p: BlockPos,
        dig: bool,
    ) -> Option<Step> {
        use crate::path::{self, Goal, PathContext};
        let f = s.feet();
        let frame = Self::room_cue(w, p)? == 0;
        if f == p
            || (frame && f.dist_sqr(p) <= 9)
            || self.room_steps.len().saturating_sub(self.ocean_cuts) >= 192
            || !dry(w, f)
        {
            return None;
        }
        let cost = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(s, b);
        let mut ctx = PathContext::new(w, &cost);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.allow_water = false;
        ctx.max_fall = 1;
        // Prefer existing stairs and corridors. Never break into a frame.
        if (f.y - p.y).abs() <= 10 {
            let goal = if frame {
                Goal::Near { pos: p, radius: 3. }
            } else {
                Goal::Block(p)
            };
            let route = path::plan(&ctx, f, &goal, 640);
            self.gallery.limited |= route.reason == "time_budget";
            if route.complete && !route.moves.is_empty() && route.moves.iter().all(|m| dry(w, m.to) && gallery::steady_tread(w,m.to))
            {
                if self.sight_corridor && gallery::runs_into_pack(s,w,&route) { return None; }
                let mut step = travel(p);
                if frame {
                    step.1.set("radius", 3.);
                }
                step.1.set("allowSprint", false);
                return Some(step);
            }
        }
        if !dig {
            return None;
        }
        let step = self.room_cut(s, w, p)?;
        self.room_target = Some(p);
        Some(step)
    }

    fn room_cut(&mut self, s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
        use crate::path::{self, Goal, MoveKind, PathContext};
        let f = s.feet();
        let cost = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(s, b);
        let mut ctx = PathContext::new(w, &cost);
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.allow_water = false;
        ctx.max_fall = 1;
        if self.room_steps.len().saturating_sub(self.ocean_cuts) >= 192
            || p.y > f.y
            || s.health < 12.
            || s.food < 10
            || !s.inventory.iter().take(36).flatten().any(|it| {
                it.count > 0
                    && it.short().ends_with("_pickaxe")
                    && it.durability_left().is_some_and(|n| n > 6)
            })
        {
            return None;
        }
        ctx.allow_break = true;
        let mut options = Vec::new();
        ctx.neighbours(f, &mut options);
        let mut candidates = options
            .into_iter()
            .filter(|m| {
                let q = m.to;
                let vertical = if f.y > p.y {
                    MoveKind::Descend
                } else {
                    MoveKind::Traverse
                };
                m.kind == vertical
                    && (q.x - f.x).abs() + (q.z - f.z).abs() == 1
                    && q.y >= p.y
                    && (q.y < f.y || q.dist_sqr(p) < f.dist_sqr(p))
                    && !self
                        .room_steps
                        .iter()
                        .any(|v| v.x == q.x && v.z == q.z && (v.y - q.y).abs() <= 4)
                    && !self.ocean.as_ref().is_some_and(|a| a.dead_ends.iter().any(|v|
                        v.x == q.x && v.z == q.z && (v.y - q.y).abs() <= 4))
                    && w.block(q.down()).is_some_and(|b| {
                        b.full() && b.standable() && !b.falls && b.fluid == Fluid::None
                    })
                    && m.breaks.iter().all(|&cut| {
                        w.block(cut).is_some_and(|b| {
                            !b.falls
                                && matches!(
                                    b.id.as_str(),
                                    "stone"
                                        | "deepslate"
                                        | "dirt"
                                        | "grass_block"
                                        | "granite"
                                        | "diorite"
                                        | "andesite"
                                        | "tuff"
                                        | "calcite"
                                )
                        })
                    })
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(x, z)| {
                        (-1..=2).all(|dy| {
                            w.block(q.offset(x, dy, z)).is_some_and(|b| {
                                !b.dangerous
                                    && !b.climbable
                                    && b.fluid == Fluid::None
                                    && !matches!(b.id.as_str(), "end_portal" | "nether_portal")
                            })
                        })
                    })
                    // A stair can unseal the last three blocks between
                    // the survey and an archer in the adjacent cave.
                    && (m.kind != MoveKind::Descend || !crate::brain::cave_exposure(s, w, q))
                    && !s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.targeting_me)
                            && e.pos.distance_sqr(q.center()) < 25.
                    })
            })
            .collect::<Vec<_>>();
        candidates.sort_by_key(|m| (m.to.dist_sqr(p), m.breaks.len()));
        for m in candidates {
            let mut step = travel(m.to);
            if let Some(ocean) = &mut self.ocean {
                // The campaign executes this exact reversible edge. At a
                // dirt/stone boundary the cheaper generic route can mine
                // the player's support instead of the adjacent headroom.
                ocean.checked = Some(m.clone());
                step.1.set("oceanCut", true);
            } else {
                // Generic goto replans. Refuse any route that would instead
                // cut the old footing or go around the checked step.
                let route = path::plan(&ctx, f, &Goal::Block(m.to), 96);
                if !route.complete || route.moves.len() != 1 || route.moves[0] != m {
                    continue;
                }
            }
            self.room_steps.push(f);
            step.1.set("allowBreak", !m.breaks.is_empty());
            step.1.set("allowSprint", false);
            return Some(step);
        }
        None
    }

    // A confirmed downward cut can expose the top of a stronghold.
    // Underfoot masonry is evidence of a structure, not a walkable room.
    // Take one reversible edge at a time, only from the last actual landing.
    fn roof_step(&mut self, s: &Snapshot, w: &dyn BlockView, first: bool) -> Option<Step> {
        use crate::path::{MoveKind, PathContext};
        let f = s.feet();
        let prev = *self.room_steps.last()?;
        let brick = |id: &str| matches!(id, "stone_bricks" | "cracked_stone_bricks" | "mossy_stone_bricks");
        if self.roof_steps >= 6 || self.room_search >= 192 || self.survey.rays.is_empty()
            || !self.sight_corridor || s.creative || !s.on_ground || s.dead || s.in_water
            || s.in_lava || s.on_fire || s.vehicle.is_some() || s.health < 16. || s.food < 12
            || !dry(w, f) || !dry(w, prev)
            || prev.y > f.y && !w.block(f.up().up()).is_some_and(|b| b.is_air())
            || (prev.x - f.x).abs() + (prev.z - f.z).abs() != 1
            || !(0..=1).contains(&(prev.y - f.y))
            || !s.inventory.iter().take(36).flatten().any(|it| it.count > 0
                && it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|n| n > 6))
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
                && e.pos.distance_sqr(s.pos) < 64.)
        { return None; }
        if let Some((_, last)) = &self.roof_edge {
            if last.to != f || last.from != prev { return None; }
        } else if !first || self.roof_steps != 0 || prev.y != f.y + 1
            || !w.block(f.down()).is_some_and(|b| brick(&b.id))
            || !stronghold_visible(s, w, f.down())
        { return None; }

        // Leave actual galleries, doors and frames to their controllers.
        // A two-block sightline may be absent at a tight junction.
        let mut open = 0;
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let q = f.offset(dx,0,dz);
            if q != prev && dry(w,q) && Self::room_cue(w,q).is_some()
                && stronghold_visible(s,w,q.down()) { open += 1; }
        }
        if open >= 2 { return None; }
        let cost = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(s,b);
        let mut ctx = PathContext::new(w,&cost);
        ctx.allow_break = true;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.max_fall = 1;
        // At the edge of a stair the centre and top of a waist-high
        // brick can both be hidden by its cap. Only use a wall as a cue
        // when an actual short pick ray hits an exposed part of its face.
        let exposed = |p| crate::interact::exposed_hit(w, s.eye(), p).is_some();
        let mut choices = Vec::new();
        ctx.neighbours(f, &mut choices);
        let m = choices.into_iter().filter(|m| {
            let q = m.to;
            let down = m.kind == MoveKind::Descend && q.y == f.y - 1;
            (down || m.kind == MoveKind::Traverse && q.y == f.y && !m.breaks.is_empty())
                && (q.x - f.x).abs() + (q.z - f.z).abs() == 1 && m.place.is_none()
                && !self.room_steps.iter().any(|v| v.x == q.x && v.z == q.z && v.y.abs_diff(q.y) <= 4)
                && w.block(q.down()).is_some_and(|b| b.full() && b.standable() && !b.falls
                    && b.fluid == Fluid::None && !b.id.starts_with("infested_")
                    // A plank deck over a mineshaft is a different structure.
                    // Do not leave the roof stair for a suspended timber floor.
                    && !b.id.ends_with("_planks"))
                && m.breaks.iter().all(|&p| p.x == q.x && p.z == q.z && p.y >= q.y
                    && w.block(p).is_some_and(|b| !b.falls && !b.avoid_break && (brick(&b.id)
                        || matches!(b.id.as_str(), "stone" | "deepslate" | "andesite" | "diorite"
                            | "granite" | "tuff" | "calcite" | "dirt"))))
                && (m.breaks.is_empty() || m.breaks.iter().any(|&p| exposed(p)))
                && (-1..=2).all(|dy| [(0,0),(1,0),(-1,0),(0,1),(0,-1)].iter().all(|&(x,z)|
                    w.block(q.offset(x,dy,z)).is_some_and(|b| !b.dangerous && b.fluid == Fluid::None
                        && !b.climbable && !matches!(b.id.as_str(), "end_portal" | "end_portal_frame"
                            | "nether_portal" | "spawner" | "lava" | "water"))))
        }).min_by_key(|m| {
            // A straight stair can leave the wall just as the first
            // masonry face appears beside us. Follow that *visible* face
            // around the corner before cutting into ordinary rock. Keep
            // an open dry descent ahead of either kind of excavation.
            let wall = m.breaks.iter().any(|&p|
                w.block(p).is_some_and(|b| brick(&b.id)) && exposed(p));
            (m.to.y, !m.breaks.is_empty(), !wall, m.breaks.len(),
                m.to.x - f.x != f.x - prev.x || m.to.z - f.z != f.z - prev.z)
        })?;
        let mut step = travel(m.to);
        step.1.set("allowBreak", !m.breaks.is_empty());
        step.1.set("allowSprint", false);
        step.1.set("oceanCut", true);
        self.room_steps.push(f);
        self.visit(f);
        self.roof_steps += 1;
        self.roof_edge = Some((s.tick, m));
        Some(step)
    }

    pub(crate) fn roof_move(&self, s: &Snapshot, target: BlockPos) -> Option<crate::path::Move> {
        let (tick, m) = self.roof_edge.as_ref()?;
        (*tick == s.tick && m.from == s.feet() && m.to == target).then(|| m.clone())
    }

    // A campaign restarted inside a stronghold has no flight history.
    // A witnessed gallery may justify walking, never a synthetic bearing,
    // blind excavation, or spending an eye to search from underground.
    fn gallery_start(s: &Snapshot, w: &dyn BlockView) -> bool {
        let f = s.feet();
        if f.y > 48 || !dry(w, f) || Self::room_cue(w, f) != Some(1)
            || !stronghold_visible(s, w, f.down())
        {
            return false;
        }
        let mut floor = 0;
        let mut aged = false;
        let mut wall = false;
        for x in -2..=2 {
            for z in -2..=2 {
                let p = f.offset(x, 0, z);
                if Self::room_cue(w, p) == Some(1) && stronghold_visible(s, w, p.down()) {
                    floor += 1;
                    aged |= w.block(p.down()).is_some_and(|b|
                        matches!(b.id.as_str(), "cracked_stone_bricks" | "mossy_stone_bricks"));
                } else if !wall && w.block(p.up()).is_some_and(|b|
                    matches!(b.id.as_str(), "stone_bricks" | "cracked_stone_bricks" | "mossy_stone_bricks"))
                    && stronghold_visible(s, w, p.up())
                {
                    wall = true;
                }
            }
        }
        floor >= 5 && aged && wall
    }

    // With sightLimitedStronghold the estimate controls only horizontal
    // alignment. A direction one level down is not a prediction of a room.
    // Loaded terrain still vetoes unsafe cuts and unreachable walk orders.
    fn room_budget(&self) -> usize {
        self.gallery.search_budget(self.sight_corridor && self.roof_edge.is_none())
    }

    fn sight_room(&mut self, s: &Snapshot, w: &dyn BlockView, dig: bool) -> Option<Step> {
        let f = s.feet();
        let anchor = self.destination.map(|p| p.block());
        self.room_target = None;
        let resumed = self.sight_corridor && !dig && anchor.is_none();
        if !resumed && (!self.triangulated || self.survey.rays.is_empty())
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || self.room_search >= self.room_budget()
        {
            return None;
        }
        if !dry(w, f) {
            if !self.sight_corridor || self.roof_edge.is_some() { return None; }
            let step = self.doors.next(s,w).or_else(|| self.gallery.off_slab(s,w))?;
            self.room_search += 1;
            return Some(step);
        }
        self.room_search += 1;
        if self.sight_corridor && self.roof_edge.is_none() && Self::room_cue(w, f) == Some(1) {
            self.gallery.mark(f);
            if let Some(step) = self.fresh_wing_before_repeat(s, w) {
                return Some(step);
            }
        }
        if let Some(step) = self.doors.next(s, w) {
            self.sight_corridor = true;
            return Some(step);
        }
        let mut seen = Vec::new();
        for dx in -10..=10 {
            for dz in -10..=10 {
                for dy in -5..=4 {
                    let q = f.offset(dx, dy, dz);
                    let Some(priority) = Self::room_cue(w, q) else {
                        continue;
                    };
                    if !stronghold_visible(s, w, q.down()) {
                        continue;
                    }
                    self.sight_corridor = true;
                    let d = q.dist_sqr(f);
                    if d >= 4 && (priority == 0 || !self.gallery.known(w, q))
                        && !self.visited.iter().any(|v| gallery::nearby(w, *v, q)) {
                        seen.push((priority, std::cmp::Reverse(d), q));
                    }
                }
            }
        }
        // A farther patch on a hall just walked is a fallback, even when
        // no explicit survey ran there. Portal cues still outrank all floors.
        seen.sort_by_cached_key(|&(priority,d,q)|
            (priority,priority!=0 && self.gallery.walked_near(w, q),d,q));
        // Keep a few distinct, witnessed floor patches at a fork. Walking
        // around a corner hides the other exits from the next sight scan.
        self.room_branches.retain(|&p| {
            p.dist_sqr(f) >= 9 && !self.gallery.known(w, p) && !self.visited.iter().any(|v| gallery::nearby(w, *v, p))
        });
        let mut alternatives = Vec::new();
        for &(priority, _, q) in &seen {
            if priority == 1 && q.dist_sqr(f) >= 9 && !self.gallery.walked_near(w, q)
                && self.room_branches.iter().chain(&alternatives)
                    .all(|v| !gallery::nearby(w, *v, q))
            {
                alternatives.push(q);
                if alternatives.len() == 4 {
                    break;
                }
            }
        }
        self.gallery.limited = false;
        if self.sight_corridor && self.roof_edge.is_none()
            && !seen.first().is_some_and(|(priority, _, _)| *priority == 0)
        {
            if let Some(step) = self.doors.leave_recess(s, w) {
                self.remember_wings(w, alternatives, f);
                return Some(step);
            }
            if let Some(step) = self.gallery.spiral_down(s, w) {
                self.remember_wings(w, alternatives, f);
                return Some(step);
            }
            if let Some(step) = self.gallery.break_loop(s, w, &mut self.room_branches, self.room_search) {
                self.visit(f);
                self.remember_wings(w, alternatives, f);
                return Some(step);
            }
            if let Some(step) = self.gallery.rejoin(s, w, &self.room_branches) {
                self.visit(f);
                self.remember_wings(w, alternatives, f);
                return Some(step);
            }
            // Six distant visible floors across a chasm can exhaust the
            // shared search slice before even a four-step return. On the
            // next observation spend that slice on the nearest actual tread.
            let retries = self.gallery.retries(s);
            if retries > 0 && let Some(step) = self.doors.revisit(s,w) {return Some(step);}
            if retries > 0 && let Some(step) = self.gallery.retrace(s,w,true) {
                self.visit(f);
                return Some(step);
            }
            if retries > 0 && !seen.is_empty() {
                let shift = retries % seen.len();
                seen.rotate_left(shift);
            }
            if retries == 0 && let Some(door) = self.doors.fresh_exit(s)
                && let Some((q,step)) = self.gallery.open_span(s,w,door,&seen)
            {
                self.doors.remember_visible(s,w);
                self.visit(f);
                self.visit(q);
                self.remember_wings(w, alternatives, q);
                return Some(step);
            }
            if let Some(step) = self.doors.approach(s,w) {
                // Crossing this threshold may hide every other exit.
                self.remember_wings(w, alternatives, f);
                return Some(step);
            }
            if retries==0 && let Some(step)=self.doors.revisit(s,w){return Some(step);}
        }
        // Keep the parked exit in reach before following another long
        // gallery. A witnessed frame, door or staircase always goes first.
        if self.sight_corridor && self.roof_edge.is_none()
            && let Some(&(1, _, next)) = seen.first()
            && let Some(i) = self.gallery.due_fork(w, &self.room_branches, f, next, self.room_search)
        {
            let q = self.room_branches[i];
            if let Some(step) = self.gallery.try_fork(s,w,&mut self.room_branches,i,self.room_search) {
                self.visit(f);
                self.visit(q);
                self.remember_wings(w, alternatives, q);
                return Some(step);
            }
        }
        for (_, _, q) in seen.iter().take(6).copied() {
            if let Some(step) = self.room_leg(s, w, q, false) {
                // Remember the junction too, so going back along the same
                // hallway does not look like a new discovery.
                self.visit(f);
                self.visit(q);
                self.remember_wings(w, alternatives, q);
                return Some(step);
            }
        }
        // Never discard a witnessed branch solely because today's search
        // ran out of time or the fork is more than one full leg away.
        // Rotate blocked witnesses behind the other candidates. Arrival
        // or a changed floor removes the witness, never a partial path.
        let mut deferred = Vec::new();
        for _ in 0..6 {
            if self.gallery.limited { break; }
            let Some((i,_))=self.room_branches.iter().enumerate()
                .filter(|(_,p)|p.dist_sqr(f)<=18*18)
                .min_by_key(|&(_,p)|self.gallery.walked_near(w, *p)) else {break;};
            let q=self.room_branches.remove(i);
            if Self::room_cue(w, q) != Some(1) {
                continue;
            }
            if let Some(step) = gallery::branch_leg(s,w,q) {
                self.room_branches.extend(deferred);
                self.visit(f);
                self.visit(q);
                return Some(step);
            }
            deferred.push(q);
        }
        self.room_branches.extend(deferred);
        if self.sight_corridor && self.roof_edge.is_none() {
            if let Some(step) = self.gallery.stair_step(s, w) {
                return Some(step);
            }
            if let Some(step) = self.gallery.barred_gap(s, w) {
                return Some(step);
            }
            if let Some(step) = self.gallery.around_slab(s, w) {
                return Some(step);
            }
            if let Some(step) = self.gallery.back(s, w) {
                self.visit(f);
                return Some(step);
            }
            if !self.gallery.limited && let Some(step) = self.doors.return_from_dead_end(s, w) {
                return Some(step);
            }
            self.gallery.exhausted(s);
        }
        let anchor = anchor?;
        // Never resume blind descent through a discovered structure.
        if self.sight_corridor
            || !dig
            || self.room_steps.last() == Some(&f)
            || f.y <= w.min_y() + 8
            || self.room_steps.len().saturating_sub(self.ocean_cuts) >= 128
            || (f.x - anchor.x).abs().max((f.z - anchor.z).abs()) > 10
        {
            return None;
        }
        self.room_cut(s, w, BlockPos::new(anchor.x, f.y - 1, anchor.z))
    }

    // Bearings identify an entrance column, never a portal or depth. Shift
    // the 3-block grid after every vertical sweep to cover every residue.
    fn room(&mut self, s: &Snapshot, w: &dyn BlockView, dig: bool) -> Option<Step> {
        let feet = s.feet();
        let anchor = self.destination?.block();
        if !s.on_ground || s.in_lava || s.in_water || s.on_fire || s.vehicle.is_some() {
            return None;
        }
        if let Some(step) = self.doors.next(s, w) {
            return Some(step);
        }
        if let Some(target) = self.room_target.take() {
            let stalled = self.room_steps.last() == Some(&feet);
            if !stalled && let Some(step) = self.room_leg(s, w, target, dig) {
                return Some(step);
            }
        }
        let center = if (feet.y - anchor.y).abs() > 6 {
            feet
        } else {
            anchor
        };
        let y_top = (center.y + 8).min(w.max_y() - 3);
        let y_bottom = w.min_y().max(center.y - 192);
        if y_bottom > y_top {
            return None;
        }
        let depth = (y_top - y_bottom + 1) as usize;
        if self.room_search >= depth * 9 {
            return None;
        }
        let mut best = None;
        for row in self.room_search..(self.room_search + 9).min(depth * 9) {
            let y = y_top - (row % depth) as i32;
            let sweep = row / depth;
            let dx = [0, 1, -1][sweep % 3];
            let dz = [0, 1, -1][sweep / 3];
            for x in -7..=7 {
                for z in -7..=7 {
                    let p = BlockPos::new(center.x + x * 3 + dx, y + 1, center.z + z * 3 + dz);
                    let Some(priority) = Self::room_cue(w, p) else {
                        continue;
                    };
                    if p == feet
                        || (priority == 0 && p.dist_sqr(feet) <= 9)
                        || self.visited.iter().any(|q| q.dist_sqr(p) < 16)
                    {
                        continue;
                    }
                    let score = (priority, p.dist_sqr(feet));
                    if best.is_none_or(|(old, _)| score < old) {
                        best = Some((score, p));
                    }
                }
            }
        }
        self.room_search += 9;
        if let Some((_, p)) = best {
            self.visit(p);
            if let Some(step) = self.room_leg(s, w, p, dig) {
                return Some(step);
            }
        }
        (self.room_search < depth * 9).then(observe)
    }

    // Remember only where we actually stood with a clear view. Neither a
    // remembered socket list nor a caller-supplied destination permits a use.
    fn remember_frames(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) {
        let Some(perch) = portal_feet(s, w) else { return };
        let Some(center) = plan.get("frameCenter").and_then(position) else { return };
        let Some((observed, empty)) = crate::progression::frame_ring(
            w, center.offset(-1, 0, -2), |p| stronghold_visible(s, w, p),
        ) else { return };
        if observed == center && !empty.is_empty() && empty.len() <= s.count("ender_eye") as usize {
            self.frame_return = Some(FrameView { perch, retreat: Vec::new(), seen: s.tick, retry_at: 0, attempts: 0 });
        }
    }

    pub(crate) fn frame_hint(&self, s: &Snapshot, args: &mut Json) {
        if args.s("goal") == Some("dragon") {
            args.set("returnFrames", self.frame_return.as_ref().is_some_and(|v| {
                v.nearby(s) && v.perch != s.feet()
            }));
        }
    }

    fn revisit_frames(&mut self, s: &Snapshot, w: &dyn BlockView) -> Step {
        let Some(view) = self.frame_return.as_mut() else { return observe() };
        if !view.nearby(s) || s.tick < view.retry_at || portal_feet(s, w).is_none() {
            return observe();
        }
        // Silverfish may still be on the stairs. Bound replans and let the
        // normal danger checks run again between attempts.
        view.retry_at = s.tick + 20;
        view.attempts += 1;
        view.step(s, w).unwrap_or_else(observe)
    }

    fn inspect_frames(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        anchor: BlockPos,
    ) -> Option<Step> {
        if w.block(anchor)?.id != "end_portal_frame"
            || (self.sight_survey && !stronghold_visible(s, w, anchor))
        {
            return None;
        }
        let f = portal_feet(s, w)?;
        self.frame_views.retain(|&p| p.dist_sqr(anchor) <= 100);
        if !self.frame_views.contains(&f) {
            self.frame_views.push(f);
        }
        if self.frame_views.len() >= 24 {
            return None;
        }
        let mut high = Vec::new();
        let mut sides = Vec::new();
        for dx in -4..=4 {
            for dz in -4..=4 {
                let p = anchor.offset(dx, 0, dz);
                if !w.block(p).is_some_and(|b| b.id == "end_portal_frame")
                    || (self.sight_survey && !stronghold_visible(s, w, p))
                {
                    continue;
                }
                for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                    for dy in [1, 0] {
                        let q = p.offset(x, dy, z);
                        if self.frame_views.contains(&q) || !dry(w, q) {
                            continue;
                        }
                        if dy == 1 {
                            high.push(q);
                        } else {
                            sides.push(q);
                        }
                    }
                }
            }
        }
        let step = portal_walk(s, w, high).or_else(|| portal_walk(s, w, sides))?;
        let args = &step.1;
        self.frame_views.push(BlockPos::new(
            args.i("x")? as i32,
            args.i("y")? as i32,
            args.i("z")? as i32,
        ));
        Some(step)
    }

    fn locate(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if self.sight_survey && self.destination.is_none() && self.survey.rays.is_empty()
            && self.flight.is_none() && plan.b("freshWorld") == Some(true)
            && s.integrated && !s.creative && s.on_ground && s.count("ender_eye") >= 12
            && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            && (self.sight_corridor || Self::gallery_start(s, w))
        {
            self.sight_corridor = true;
            return self.sight_room(s, w, false);
        }
        if let Some(dest) = self.destination {
            let delta = dest.sub(s.pos).horizontal();
            if !self.triangulated {
                if s.count("ender_eye") <= 12 {
                    return None;
                }
                match self.survey.baseline(s, w) {
                    Baseline::Walk(p) => return Some(travel(p)),
                    Baseline::Blocked => return None,
                    Baseline::Throw => {}
                }
            } else if self.room_search == 0 && self.ocean.as_ref()
                .is_some_and(|a| delta.length() <= 6. && s.feet().y <= a.surface - 6)
            {
                // Keep the original bearing solution. Resume the ordinary
                // corridor survey only after a dry arrival below the beach.
                if s.in_water || s.eye_in_water || !s.on_ground || !dry(w, s.feet()) {
                    return None;
                }
                self.ocean = None;
            } else if self.room_search == 0 && (self.ocean.is_some()
                || (plan.b("allowBreak") == Some(true) && self.shore_approach(s, w)))
            {
                if plan.b("allowBreak") != Some(true) {
                    return None;
                }
                return self.sea_step(s, w, dest).or_else(|| {
                    // An empty campaign handoff starts a generic surface
                    // scout. Stay at the checked tread during a short retry.
                    (plan.b("freshWorld") == Some(true) && self.ocean_pending(s)).then(observe)
                });
            } else if delta.length() > 6. && self.room_search == 0 {
                let p = s.pos.add(delta.normalize().scale(delta.length().min(128.)));
                return Some((
                    "baritone.goto".into(),
                    Json::obj()
                        .with("x", p.x)
                        .with("z", p.z)
                        .with("allowBreak", plan.b("allowBreak").unwrap_or(false))
                        .with("allowPlace", plan.b("allowPlace").unwrap_or(false))
                        .with("avoidHostiles", true),
                ));
            }
            // Bearings give a column, never a room or depth. Let exploration
            // survey the area for actual frames before using more eyes.
            if self.triangulated {
                if self.sight_survey {
                    let first = !self.sight_corridor;
                    let dig = plan.b("allowBreak") == Some(true);
                    let step = self.sight_room(s, w, dig);
                    if step.is_none() && dig && plan.b("freshWorld") == Some(true) {
                        return self.roof_step(s, w, first);
                    }
                    if step.is_some() { self.roof_edge = None; }
                    return step;
                }
                let step = self.room(s, w, plan.b("allowBreak").unwrap_or(false));
                // A shallow intersection can miss the entrance. After an
                // empty surface survey allow one correction, preserving
                // the full frame reserve. Do not throw from a tunnel.
                if step.is_some()
                    || self.resurveyed
                    || s.count("ender_eye") <= 12
                    || self.room_search == 0
                    || !self.room_steps.is_empty()
                    || !s.on_ground
                    || s.in_lava
                    || s.in_water
                    || s.on_fire
                    || s.vehicle.is_some()
                    || !dry(w, s.feet())
                    || !(2..=8).all(|dy| {
                        w.block(s.feet().offset(0, dy, 0))
                            .is_some_and(|b| b.is_air())
                    })
                {
                    return step;
                }
                self.resurveyed = true;
                self.triangulated = false;
                self.destination = None;
                self.room_search = 0;
            }
        }
        if self.triangulated || s.count("ender_eye") <= 12 {
            return None;
        }
        if s.tick < self.retry_after {
            return Some(observe());
        }
        if let Some(step) = ready_eye(s) {
            return Some(step);
        }
        if s.entities.iter().any(|e| {
            e.alive
                && e.short_kind() == "eye_of_ender"
                && (!self.sight_survey
                    || (e.pos.is_finite()
                        && e.pos.distance(s.pos) <= 24.
                        && crate::combat::line_of_sight(w, s.eye(), e.pos)))
        }) {
            return Some(observe());
        }
        if s.crosshair.is_some() {
            // Avoid using the eye against a container or an entity. If two
            // angles fail at this stop, seek another opening instead.
            let feet = s.feet();
            let tries = self
                .eye_aim
                .filter(|(p, _)| *p == feet)
                .map_or(0, |(_, n)| n);
            if tries >= 2 {
                self.survey.obstructed(feet);
                if self.destination.is_some() {
                    if let Baseline::Walk(p) = self.survey.baseline(s, w) {
                        return Some(travel(p));
                    }
                }
                return None;
            }
            self.eye_aim = Some((feet, tries + 1));
            return Some((
                "player.look".into(),
                Json::obj()
                    .with("yaw", s.yaw)
                    .with("pitch", if tries == 0 { -65 } else { -90 }),
            ));
        }
        self.eye_aim = None;
        self.old_eye_drops.clear();
        self.note_drops(s);
        self.flight = Some(Flight::new(s.pos, s.tick));
        Some((
            "player.use_item".into(),
            Json::obj().with("item", "ender_eye"),
        ))
    }

    pub fn next(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<(String, Json)> {
        if !s.in_world || s.dead || s.screen_open {
            return None;
        }
        let dim = s
            .dimension
            .strip_prefix("minecraft:")
            .unwrap_or(&s.dimension);
        let kind = plan.s("kind")?;
        self.cliff_enabled = dim == "the_nether" && matches!(kind, "fortress" | "pearls")
            && plan.b("netherEgress") == Some(true) && plan.b("freshWorld") == Some(true)
            && plan.b("allowBreak") == Some(true);
        if !self.cliff_enabled { self.cliff = Default::default(); }
        if plan.b("sightLimitedStronghold") == Some(true) && !self.sight_survey {
            // A mission may opt in after a previous unrestricted survey.
            // Discard its target and any readings gathered without sight.
            self.sight_survey = true;
            self.sight_corridor = false;
            self.doors = Default::default();
            self.gallery = Default::default();
            self.room_target = None;
            self.room_steps.clear();
            self.room_branches.clear();
            self.roof_edge = None;
            self.roof_steps = 0;
            self.ocean_cuts = 0;
            self.ocean = None;
            self.landing = None;
            self.room_search = 0;
            self.destination = None;
            self.survey = Survey::default();
            self.retry_after = 0;
            self.eye_aim = None;
            self.triangulated = false;
            self.flight = None;
        }
        if dim != "overworld" {
            self.flight = None
        }
        if matches!(
            kind,
            "escape" | "respawn" | "join" | "close_screen" | "eat" | "forage"
        ) {
            return None;
        }
        self.observe(s, w);
        if dim == "the_nether"
            && matches!(kind, "return" | "fortress" | "pearls")
            && (!s.on_ground || s.in_lava || s.on_fire || s.in_water || !s.pos.is_finite())
        {
            return Some(observe());
        }
        if dim == "overworld"
            && plan.b("rangedSupply") == Some(true)
            && matches!(kind, "scout" | "enter_portal" | "locate")
            && let Some(step) = self.ranged_step(s, w)
        {
            return Some(step);
        }
        match (dim, kind) {
            ("the_end", "done")
                if !s.entities.iter().any(|e| {
                    e.short_kind() == "ender_dragon" && e.alive && e.health != Some(0.)
                }) =>
            {
                arena_exit(s, w)
            }
            ("the_end", "dragon" | "observe") if self.witnessed_death
                || s.dragon_phase == Some(9) =>
            {
                // A lethal airborne hit leaves a phase-9 dragon at 1 HP
                // before the death animation. Never re-arm the bow against
                // surviving crystals in that interval. Phase alone is not
                // defeat evidence, and the exit must actually be observed.
                self.breath_dodge(s, w)
                    .or_else(|| self.witnessed_death.then(|| arena_exit(s, w)).flatten())
                    .or_else(|| (s.dragon_phase == Some(9) || s.entities.iter()
                        .any(|e| e.alive && e.short_kind() == "end_crystal")).then(observe))
            }
            ("the_end", "dragon" | "observe") => self.arena(s, w, plan),
            ("the_nether", "fortress") => self.acquire(s, w, "blaze"),
            ("the_nether", "return") => Some(self.return_home(s, w).unwrap_or_else(observe)),
            ("overworld", "enter_end") => {
                portal_entry(s, w, position(plan.get("observedAt")?)?, self.sight_survey)
            }
            ("overworld", "return_frames") => Some(self.revisit_frames(s, w)),
            ("overworld", "activate_portal") => {
                self.remember_frames(s, w, plan);
                self.frame_views.clear();
                fill(
                    s,
                    w,
                    &plan
                        .clone()
                        .with("sightLimitedStronghold", self.sight_survey),
                    &mut self.socket_watch,
                )
            }
            ("overworld", "inspect_frames") => {
                self.inspect_frames(s, w, position(plan.get("observedAt")?)?)
            }
            ("overworld", "observe") if plan.get("frameCenter").is_some() => Some(observe()),
            ("overworld", _)
                if self.flight.is_some()
                    || kind == "locate"
                    || (!self.survey.rays.is_empty()
                        && s.count("ender_eye") >= 12
                        && plan.get("frameCenter").is_none()) =>
            {
                self.track(s, w, self.sight_survey)
                    .or_else(|| self.locate(s, w, plan))
                    .or_else(|| (self.sight_survey && self.gallery.defer_retrace(s)).then(observe))
            }
            ("overworld", "enter_portal") => {
                self.return_portal = None;
                self.last_portal_scan = None;
                self.nether_arrival = None;
                self.trail.clear();
                self.visited.clear();
                self.alley_attempt = None;
                self.returning = false;
                self.fortress_hint = None;
                self.nether_coverage = Default::default();
                self.sea_return = Default::default();
                self.lower_stairs.clear();
                self.last_survey = None;
                self.survey_origin = None;
                let gate = position(plan.get("observedAt")?)?;
                self.rearm.exit(s,w,gate).or_else(|| enter(s,w,gate,"nether_portal"))
            }
            ("the_nether", "pearls") if plan.b("freshWorld") == Some(true) => {
                self.defend_deck(s, w).or_else(|| self.acquire(s, w, "enderman"))
            }
            ("overworld" | "the_nether", "pearls") => self.acquire(s, w, "enderman"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        sim::GridWorld,
        snapshot::{EntityInfo, Item},
    };

    fn player(dim: &str) -> Snapshot {
        Snapshot {
            in_world: true,
            dimension: format!("minecraft:{dim}"),
            pos: Vec3::new(0., 64., 0.),
            food: 20,
            health: 20.,
            on_ground: true,
            inventory: vec![
                Some(Item::new("ender_eye", 14)),
                Some(Item::new("bread", 8)),
            ],
            ..Default::default()
        }
    }

    fn mob(kind: &str, id: i32) -> EntityInfo {
        EntityInfo {
            kind: format!("minecraft:{kind}"),
            id,
            uuid: id.to_string(),
            alive: true,
            ..Default::default()
        }
    }

    fn hint(kind: &str) -> Json {
        Json::obj().with("kind", kind)
    }

    #[test]
    fn soul_sand_spur_has_a_dry_diagonal_exit_in_both_directions() {
        for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let mut s = player("the_nether");
            let f = s.feet();
            s.pos = f.bottom_center().add(Vec3::new(0., -0.125, 0.));
            let mut w = GridWorld::flat();
            w.ground = 32;
            w.set(f.down(), "soul_sand");
            let first = f.offset(dx, 0, dz);
            for i in 1..=6 {
                w.set(f.offset(i * dx, -1, dz), "soul_sand");
            }
            let to = f.offset(5 * dx, 0, dz);
            assert_eq!(travel_origin(&s, &w), f);
            let (_, args) = fortress::outbound_leg(&s, &w, to).unwrap();
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let mut back = s.clone();
            back.pos = to.bottom_center().add(Vec3::new(0., -0.125, 0.));
            assert!(nether_leg(&back, &w, f, false).is_some());
            w.set(first.offset(0, 0, dz), "lava");
            assert!(fortress::outbound_leg(&s, &w, to).is_none());
        }
    }

    #[test]
    fn fortress_and_pearl_surveys_leave_the_gate_bridge_for_the_return_trip() {
        let mut s = player("the_nether");
        let f = s.feet();
        s.pos = f.bottom_center();
        let mut w = GridWorld::flat();
        w.ground = 32;
        let route: Vec<_> = (0..=16).rev().map(|i| f.offset(-i, 0, 0)).collect();
        for p in &route { w.set(p.down(), "cobblestone"); }
        for x in -1..=1 {
            for z in -1..=1 { w.set(f.offset(x, -1, z), "basalt"); }
        }
        w.set(route[0].offset(0, 0, 1), "nether_portal");
        for kind in ["blaze", "enderman"] {
            let mut w = w.clone();
            let mut policy = Endgame::default();
            // The only open heading leads backwards, and would otherwise win.
            assert!(policy.surface_leg(&s, &w, None).is_some());
            policy.remember_crossing(&w, &route);
            assert!(policy.return_portal.is_some());
            assert_eq!(policy.acquire(&s, &w, kind).unwrap().0, "game.get_state");
            assert!(policy.surface_leg(&s, &w, policy.return_portal).is_some());
            // An actual mainland option becomes visible after the next load.
            for i in 2..=18 {
                for dz in -2..=2 { w.set(f.offset(i, -1, dz), "basalt"); }
            }
            policy.nether_bearing = 0;
            let (_, target) = policy.acquire(&s, &w, kind).unwrap();
            assert!(target.i("x").is_some_and(|x| x > i64::from(f.x)));
        }
    }

    #[test]
    fn stronghold_descent_keeps_cover_between_the_stair_and_an_archer() {
        for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut s = player("overworld");
            s.pos = Vec3::new(0.5, -10., 0.5);
            s.inventory.push(Some(Item::new("diamond_pickaxe", 1)));
            let mut w = GridWorld::flat();
            let f = s.feet();
            w.set(f, "air");
            w.set(f.up(), "air");
            let q = f.offset(x, -1, z);
            let at = |n| q.offset(x * n, 0, z * n);
            for n in 1..=11 {
                for dy in 0..=2 {
                    w.set(at(n).offset(0, dy, 0), "air");
                }
            }
            s.entities.push(EntityInfo {
                pos: at(10).bottom_center(),
                hostile: true,
                height: 1.9,
                ..mob("skeleton", 7)
            });
            let first = |w: &GridWorld| {
                let (_, args) = Endgame::default().room_cut(&s, w, at(6)).unwrap();
                BlockPos::new(args.i("x").unwrap() as i32, args.i("y").unwrap() as i32,
                    args.i("z").unwrap() as i32)
            };
            assert_ne!(first(&w), q, "keep the last rock cap");
            w.set(at(3).up(), "stone");
            assert_eq!(first(&w), q, "sealed galleries still allow the direct descent");
        }
    }

    #[test]
    fn descending_turn_avoids_multiple_eye_lines_without_changing_movement() {
        use crate::snapshot::Controls;
        let mut w = GridWorld::flat();
        w.ground = 40;
        for yaw in [0., 90., -90., 180.] {
            let mut s = player("the_end");
            for (id, pitch) in [(100,15.),(101,36.)] {
                let mut e = mob("enderman",id);
                e.pos = s.eye().add(crate::geom::view_vector(yaw,pitch).scale(5.))
                    .sub(Vec3::new(0.,2.55,0.));
                s.entities.push(e);
            }
            let mut c = Controls { active:true, yaw:Some(yaw), pitch:Some(15.),
                forward:1., strafe:-1., jump:true, sprint:true, ..Controls::default() };
            avoid_traversal_gaze(&s,&w,&mut c);
            assert_eq!(c.pitch,Some(55.));
            assert_eq!((c.yaw,c.forward,c.strafe,c.jump,c.sprint),(Some(yaw),1.,-1.,true,true));
        }
    }

    #[test]
    fn warped_forest_downhill_turn_does_not_provoke_a_distant_enderman() {
        use crate::snapshot::Controls;
        let w = GridWorld::flat();
        // Relative displacement at the two consecutive stare frames in
        // the death recording, rotated to exercise every compass quadrant.
        for turn in [0., 90., 180., 270.] {
            for (x, z, yaw) in [(-11.94, -16.17, 145.01), (-11.85, -15.98, 141.08)] {
                let mut s = player("the_nether");
                let (sin, cos) = f64::from(turn).to_radians().sin_cos();
                let mut e = mob("enderman", 1);
                e.pos = s.pos.add(Vec3::new(x*cos-z*sin, -6., z*cos+x*sin));
                let delta = e.pos.add(Vec3::new(0.,2.55,0.)).sub(s.eye());
                s.entities.push(e);
                let gap = |pitch| delta.length()-delta.dot(crate::geom::view_vector(yaw+turn,pitch));
                assert!(gap(15.) < 0.025);
                let mut c = Controls {active:true, yaw:Some(yaw+turn), pitch:Some(15.),
                    forward:1., ..Default::default()};
                avoid_traversal_gaze(&s,&w,&mut c);
                assert!(gap(c.pitch.unwrap()) > 0.05);
                assert_eq!((c.yaw,c.forward),(Some(yaw+turn),1.));
                c.pitch = Some(15.);
                c.attack_hold = true;
                avoid_traversal_gaze(&s,&w,&mut c);
                assert_eq!(c.pitch, Some(15.));
            }
        }
    }

    #[test]
    fn predicted_eye_crossing_preserves_interactions_and_overworld_controls() {
        use crate::snapshot::Controls;
        let mut w = GridWorld::flat();
        w.ground = 40;
        let mut s = player("the_end");
        let mut e = mob("enderman",102);
        e.vel = Vec3::new(-0.65,0.,0.);
        e.pos = s.eye().add(crate::geom::view_vector(0.,15.).scale(3.))
            .sub(Vec3::new(0.,2.55,0.)).sub(e.vel);
        s.entities.push(e);
        let walk = || Controls { active:true, yaw:Some(0.), pitch:Some(15.), ..Controls::default() };
        let mut c=walk();
        avoid_traversal_gaze(&s,&w,&mut c);
        assert_eq!(c.pitch,Some(36.));
        s.yaw = 0.;
        s.pitch = 15.;
        for (yaw, pitch) in [(None, Some(15.)), (Some(0.), None), (None, None)] {
            let mut coast = Controls { yaw, pitch, forward: 1., ..walk() };
            avoid_traversal_gaze(&s, &w, &mut coast);
            assert_eq!((coast.yaw, coast.pitch, coast.forward), (yaw, Some(36.), 1.));
        }
        let mut away = Controls { yaw: Some(180.), pitch: None, ..walk() };
        avoid_traversal_gaze(&s, &w, &mut away);
        assert_eq!(away.pitch, None);
        for mut input in [Controls{attack_hold:true,..walk()}, Controls{use_click:true,..walk()},
            Controls{attack_click:true,..walk()}, Controls{use_hold:true,..walk()}] {
            avoid_traversal_gaze(&s,&w,&mut input);
            assert_eq!(input.pitch,Some(15.));
        }
        s.dimension="minecraft:overworld".into();
        let mut c=walk();
        avoid_traversal_gaze(&s,&w,&mut c);
        assert_eq!(c.pitch,Some(15.));
        s.dimension="minecraft:the_end".into();
        s.entities[0].vel=Vec3::ZERO;
        let mut c=walk();
        avoid_traversal_gaze(&s,&w,&mut c);
        assert_eq!(c.pitch,Some(15.));
    }

    #[test]
    fn short_kit_walks_the_unsampled_pad_side_before_spending_any_blocks() {
        for side in [-3, 3] {
            let mut w = GridWorld::flat();
            w.ground = 0;
            let mut s = player("the_end");
            s.pos = Vec3::new(100.5, 49., 0.5);
            s.inventory = vec![Some(Item::new("cobblestone", 2)), Some(Item::new("bread", 1)),
                Some(Item::new("arrow", 10)), Some(Item::new("red_bed", 1))];
            for x in 98..=102 {
                for z in -2..=2 { w.set(BlockPos::new(x, 48, z), "obsidian"); }
            }
            for x in 84..=98 { w.set(BlockPos::new(x, 48, side), "end_stone"); }
            let plan = hint("observe").with("allowPlace", true).with("allowBreak",true);
            let (tool,a) = island_landing(&s,&w,&plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!((a.i("x"),a.i("z")), (Some(98), Some(side as i64)));
            assert_eq!(a.b("allowPlace"),Some(false));
            assert_eq!(a.b("allowBreak"),Some(false));
            assert_eq!(a.b("allowParkour"),Some(false));
            w.set(BlockPos::new(97,48,side),"air");
            assert!(pad_side(&s,&w).is_none());
        }
    }

    #[test]
    fn crosses_long_level_gap() {
        let mut w = GridWorld::flat();
        w.ground = 0;
        let mut s = player("the_end");
        s.pos = Vec3::new(100.5, 49., 0.5);
        for x in 98..=102 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 48, z), "obsidian")
            }
        }
        for x in 58..=64 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 48, z), "end_stone")
            }
        }
        s.inventory.push(Some(Item::new("cobblestone", 33)));
        let next = hint("observe").with("allowPlace", true);
        assert_eq!(island_landing(&s, &w, &next).unwrap().1.i("x"), Some(93));
    }
    #[test]
    fn elevated_near_face_shot_over_a_tall_spike() {
        let mut w = GridWorld::flat();
        for x in -4..=4 {
            for z in -4..=4 {
                if x * x + z * z <= 17 {
                    for y in 64..94 {
                        w.set(BlockPos::new(x, y, z), "obsidian");
                    }
                }
            }
        }
        w.set(BlockPos::new(0, 94, 0), "bedrock");
        let eye = Vec3::new(37.5, 65.62, 0.5);
        let crystal = Vec3::new(0.5, 95., 0.5);
        assert!(bow_arc(&w, eye, crystal).is_some());
        for y in 94..=99 {
            w.set(BlockPos::new(4, y, 0), "obsidian");
        }
        assert!(bow_arc(&w, eye, crystal).is_none());
    }

    // Both captured caps have 105 obsidian cells in the five loaded
    // courses, 73 bars with inward corner arms, bedrock and central fire.
    fn captured_cage(cap:BlockPos)->GridWorld {
        let mut w=GridWorld::flat();
        w.ground=55;
        for x in -2_i32..=2 {
            for z in -2_i32..=2 {
                if x*x+z*z<=5 {
                    for y in -5..0 {w.set(cap.offset(x,y,z),"obsidian");}
                }
                for y in 0..=3 {
                    if x.abs()==2 || z.abs()==2 || y==3 {
                        let state=format!("iron_bars[east={},north={},south={},waterlogged=false,west={}]",
                            x<2&&(z.abs()==2||y==3),z> -2&&(x.abs()==2||y==3),
                            z<2&&(x.abs()==2||y==3),x> -2&&(z.abs()==2||y==3));
                        w.set(cap.offset(x,y,z),&state);
                    }
                }
            }
        }
        w.set(cap,"bedrock");
        w.set(cap.up(),"fire");
        w
    }

    #[test]
    fn last_two_arrows_are_available_for_the_two_untried_cages() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.inventory = vec![Some(Item::new("bow", 1)), Some(Item::new("arrow", 2))];
        let mut policy = Endgame::default();
        for (id, cap) in [(253, BlockPos::new(-32, 97, 24)),
                          (257, BlockPos::new(12, 79, 39)), (262, BlockPos::new(-13, 82, -40))] {
            let mut e = mob("end_crystal", id);
            w.set(cap, "bedrock");
            e.pos = cap.up().bottom_center();
            s.entities.push(e);
        }
        policy.shots.insert("253".into(), 1);
        let retry = |s: &Snapshot| policy.crystal_budget(s, &w, &s.entities[0]);
        assert!(!retry(&s));
        for cage in &s.entities[1..] {
            assert!(policy.crystal_budget(&s, &w, cage));
        }
        s.inventory[1] = Some(Item::new("arrow", 3));
        assert!(retry(&s));
        s.inventory[1] = Some(Item::new("arrow", 2));
        s.entities[1].alive = false;
        assert!(retry(&s));
        s.inventory[1] = Some(Item::new("arrow", 1));
        assert!(!retry(&s));
        s.entities.pop();
        assert!(retry(&s));
    }

    #[test]
    fn cap_plane_centering_improves_clearance_on_both_captured_cages() {
        use crate::geom::view_vector;
        for (cap,eye) in [
            (BlockPos::new(12,79,39),Vec3::new(0.47765,63.62,27.5469)),
            (BlockPos::new(-13,82,-40),Vec3::new(-25.5,64.62,-27.5))
        ] {
            let w=captured_cage(cap);
            let crystal=cap.up().bottom_center();
            let (yaw,pitch,_)=bow_arc(&w,eye,crystal).unwrap();
            // Independently step the flight up to the narrowest opening.
            // Require actual clearance on both sides, not just visibility.
            let gap=|yaw:f32,pitch:f32|{
                let mut at=eye.add(Vec3::new(0.,-0.1,0.));
                let mut v=view_vector(yaw,pitch).scale(3.);
                for _ in 0..18 {
                    let t=(cap.y as f64-at.y)/v.y;
                    if (0.0..=1.).contains(&t){
                        let point=at.add(v.scale(t)).sub(crystal);
                        return [point.x.abs(),point.z.abs()].into_iter()
                            .map(|offset|(offset-1.5).min(1.91-offset)).fold(f64::INFINITY,f64::min);
                    }
                    at=at.add(v);
                    v=v.scale(0.99).sub(Vec3::new(0.,0.05,0.));
                }
                panic!("the arrow never reached the cap plane");
            };
            assert!(gap(yaw,pitch)>0.18);
            if cap.y==79 {assert!(gap(-45.1655,-48.53898)<0.02);}
        }
    }

    fn perched_cage_lane() -> (Snapshot, GridWorld, Json) {
        let cap = BlockPos::new(12, 79, 39);
        let mut w = captured_cage(cap);
        for z in 18..=27 {
            w.set(BlockPos::new(0, 61, z), "end_stone");
        }
        let mut s = player("the_end");
        s.pos = Vec3::new(0.5, 62., 18.5);
        s.dragon_phase = Some(5);
        s.inventory = vec![Some(Item::new("bow", 1)), Some(Item::new("arrow", 176))];
        let mut head = mob("ender_dragon", 230);
        head.pos = Vec3::new(0.5, 64., 6.5);
        head.hostile = true;
        let mut crystal = mob("end_crystal", 149);
        crystal.pos = cap.up().bottom_center();
        s.entities = vec![head, crystal];
        (s, w, hint("dragon").with("uuid", "230"))
    }

    #[test]
    fn after_failed_cycle_use_a_safe_perch_window_to_line_up_the_remaining_cage() {
        for phase in [5, 6, 7] {
            let (mut s, w, plan) = perched_cage_lane();
            s.dragon_phase = Some(phase);
            let mut policy = Endgame::default();
            assert!(policy.crystals(&s, &w).is_none());
            let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            let dest = checked_destination(&args);
            assert_eq!(dest, BlockPos::new(0, 62, 27));
            assert_eq!(policy.cage_visits, vec![(149, dest)]);
            assert!(policy.shots.is_empty());
            s.pos = dest.bottom_center();
            let (look, aim) = policy.arena(&s, &w, &plan).unwrap();
            assert_eq!(look, "player.look");
            s.yaw = aim.f("yaw").unwrap() as f32;
            s.pitch = aim.f("pitch").unwrap() as f32;
            assert_eq!(policy.arena(&s, &w, &plan).unwrap().0, "player.use_item_for");
        }
    }

    #[test]
    fn two_disrupted_cage_approaches_still_leave_a_verified_second_draw() {
        for phase in [0, 5] {
            let (mut s, mut w, _) = perched_cage_lane();
            s.dragon_phase = Some(phase);
            let mut policy = Endgame::default();
            let cap = s.entities[1].pos.block().down();
            let fired = cap.offset(11, -16, -11);
            policy.shots.insert("149".into(), 1);
            policy.crystal_stances.push((149, fired));
            policy.cage_visits = vec![(149, fired), (149, cap.offset(9, -16, -9)),
                (149, cap.offset(-9, -16, -9))];
            let mut fireball = mob("dragon_fireball", 504);
            fireball.pos = s.eye().add(Vec3::new(0., 0., 8.));
            fireball.vel = Vec3::new(0., 0., -1.);
            s.entities.push(fireball);
            assert!(policy.cage_vantage(&s, &w).is_none());
            s.entities.pop();
            s.entities.push(mob("end_crystal", 505));
            assert!(policy.cage_vantage(&s, &w).is_none());
            s.entities.pop();
            w.set(BlockPos::new(0, 61, 23), "air");
            assert!(policy.cage_vantage(&s, &w).is_none());
            assert_eq!(policy.cage_visits.len(), 3);
            w.set(BlockPos::new(0, 61, 23), "end_stone");
            let (_, args) = policy.cage_vantage(&s, &w).unwrap();
            let dest = checked_destination(&args);
            assert_eq!(dest, BlockPos::new(0, 62, 27));
            assert_eq!(policy.shots["149"], 1);
            s.pos = dest.bottom_center();
            let (_, aim) = policy.crystals(&s, &w).unwrap();
            s.yaw = aim.f("yaw").unwrap() as f32;
            s.pitch = aim.f("pitch").unwrap() as f32;
            assert_eq!(policy.crystals(&s, &w).unwrap().0, "player.use_item_for");
            assert_eq!(policy.shots["149"], 2);
        }
    }

    #[test]
    fn last_healing_cage_gets_a_new_lane_only_with_a_real_draw_history_and_reserve() {
        let (mut s, w, _) = perched_cage_lane();
        let mut policy = Endgame::default();
        policy.shots.insert("149".into(), 3);
        policy.cage_visits = (0..6).map(|i| (149, BlockPos::new(i, 62, 30))).collect();
        assert!(policy.cage_vantage(&s, &w).is_none());
        policy.crystal_stances = vec![(149, BlockPos::new(3,62,30)),
            (149, BlockPos::new(20,62,31)), (149, BlockPos::new(22,62,29))];
        s.inventory[1] = Some(Item::new("arrow",12));
        assert!(policy.cage_vantage(&s, &w).is_none());
        s.inventory[1] = Some(Item::new("arrow",178));
        s.entities.push(mob("end_crystal", 505));
        assert!(policy.cage_vantage(&s, &w).is_none());
        s.entities.pop();
        let (_, args) = policy.cage_vantage(&s, &w).unwrap();
        s.pos = checked_destination(&args).bottom_center();
        let (_, aim) = policy.crystals(&s, &w).unwrap();
        s.yaw = aim.f("yaw").unwrap() as f32;
        s.pitch = aim.f("pitch").unwrap() as f32;
        assert_eq!(policy.crystals(&s, &w).unwrap().0, "player.use_item_for");
        assert_eq!(policy.shots["149"], 4);
        assert!(policy.spent_stance(149, s.feet(), true));
        policy.shots.insert("149".into(), 6);
        assert!(!policy.crystal_budget(&s, &w, &s.entities[1]));
    }

    #[test]
    fn last_cage_repositioning_stays_bounded_by_both_limits() {
        let (s, w, _) = perched_cage_lane();
        for (visits, attempts) in [(6, 1), (4, 3)] {
            let mut policy = Endgame::default();
            policy.cage_visits = (0..visits).map(|i| (149, BlockPos::new(i, 62, 30))).collect();
            policy.shots.insert("149".into(), attempts);
            assert!(policy.cage_vantage(&s, &w).is_none());
        }
    }

    #[test]
    fn unsafe_perch_lanes_do_not_spend_cage_attempts() {
        for case in ["cloud", "threat", "gap", "hurt", "close", "protected", "spent"] {
            let (mut s, mut w, _) = perched_cage_lane();
            let mut policy = Endgame::default();
            match case {
                "gap" => w.set(BlockPos::new(0, 61, 23), "air"),
                "hurt" => policy.arena_hurt = Some((s.tick, s.feet())),
                "close" => s.pos.z = 14.,
                "protected" => s.entities[0].custom_named = true,
                "spent" => { policy.shots.insert("149".into(), 3); }
                _ => {
                    let mut hazard = mob(if case == "cloud" { "area_effect_cloud" } else { "enderman" }, 92);
                    hazard.pos = Vec3::new(0.5, 62., 23.5);
                    hazard.hostile = case == "threat";
                    s.entities.push(hazard);
                }
            }
            assert!(policy.cage_vantage(&s, &w).is_none(), "{case}");
            assert!(policy.cage_visits.is_empty());
        }
    }

    #[test]
    fn airborne_cage_approach_prefers_the_shorter_arc_without_losing_a_backup() {
        // Both recorded runs missed from the first diagonal and cleared
        // this cage from the next. Both nominal rays clear the iron bars.
        let cap = BlockPos::new(12, 79, 39);
        let mut w = captured_cage(cap);
        let mut s = player("the_end");
        s.pos = BlockPos::new(33, 64, 8).bottom_center();
        s.dragon_phase = Some(1);
        s.inventory = vec![Some(Item::new("bow", 1)), Some(Item::new("arrow", 12))];
        let mut c = mob("end_crystal", 149);
        c.pos = cap.up().bottom_center();
        let shallow = cap.offset(14, -14, -14);
        let closer = cap.offset(12, -14, -12);
        for p in [shallow, closer] {
            w.set(p.down(), "end_stone");
            assert!(bow_arc(&w, p.center().add(Vec3::new(0., 1.12, 0.)), c.pos).is_some());
        }
        s.entities.push(c);
        let mut policy = Endgame::default();
        let (_, args) = policy.cage_vantage(&s, &w).unwrap();
        assert_eq!(args, travel(closer).1);
        assert!(policy.shots.is_empty());
        w.set(closer.down(), "air");
        let (_, args) = Endgame::default().cage_vantage(&s, &w).unwrap();
        assert_eq!(args, travel(shallow).1);
    }

    #[test]
    fn a_surviving_caged_crystal_requires_a_different_stance() {
        let cap=BlockPos::new(12,79,39);
        let mut w=captured_cage(cap);
        let mut s=player("the_end");
        s.pos=Vec3::new(0.47765,62.,27.5469);
        s.inventory=vec![Some(Item::new("bow",1)),Some(Item::new("arrow",177))];
        let mut c=mob("end_crystal",149);
        c.pos=cap.up().bottom_center();
        s.entities.push(c);
        let next=BlockPos::new(2,62,29);
        for p in [s.feet(),next] {w.set(p.down(),"end_stone");}
        let mut policy=Endgame::default();
        let (tool,args)=policy.crystals(&s,&w).unwrap();
        assert_eq!(tool,"player.look");
        s.yaw=args.f("yaw").unwrap() as f32;
        s.pitch=args.f("pitch").unwrap() as f32;
        s.vel=Vec3::new(0.02,0.,0.);
        assert_eq!(policy.crystals(&s,&w).unwrap().0,"game.get_state");
        assert!(policy.crystal_stances.is_empty());
        s.vel=Vec3::ZERO;
        assert_eq!(policy.crystals(&s,&w).unwrap().0,"player.use_item_for");
        s.tick=policy.wait_for_arrow+1;
        assert!(policy.crystals(&s,&w).is_none());
        let (tool,args)=policy.cage_vantage(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!((args.i("x"),args.i("z")),(Some(2),Some(29)));
        s.pos=next.bottom_center();
        assert_eq!(policy.crystals(&s,&w).unwrap().0,"player.look");
    }

    #[test]
    fn corner_shot_requires_the_open_notch_below_a_real_cage() {
        let mut w = GridWorld::flat();
        let crystal = Vec3::new(0.5, 80., 0.5);
        for x in -2_i32..=2 {
            for z in -2_i32..=2 {
                for y in 79..=82 {
                    if x.abs() == 2 || z.abs() == 2 || y == 82 {
                        w.set(BlockPos::new(x, y, z), "iron_bars");
                    }
                }
                if x * x + z * z <= 5 {
                    for y in 64..=78 {
                        w.set(BlockPos::new(x, y, z), "obsidian");
                    }
                }
            }
        }
        w.set(BlockPos::new(0, 79, 0), "bedrock");
        let eye = Vec3::new(11.5, 65.62, 11.5);
        assert!(bow_arc(&w, eye, crystal).is_some());
        assert!(bow_arc(&w, Vec3::new(15.5, 65.62, 0.5), crystal).is_none());
        let mut s = player("the_end");
        s.pos = Vec3::new(18.5, 64., 15.5);
        s.inventory
            .extend([Some(Item::new("bow", 1)), Some(Item::new("arrow", 8))]);
        let mut c = mob("end_crystal", 15);
        c.pos = crystal;
        s.entities = vec![c];
        w.set(BlockPos::new(11, 63, 11), "end_stone");
        let mut policy = Endgame::default();
        let (t, a) = policy.cage_vantage(&s, &w).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.i("x"), Some(11));
        assert_eq!(a.i("z"), Some(11));
        assert!(policy.cage_vantage(&s, &w).is_none());
        w.set(BlockPos::new(2, 78, 2), "obsidian");
        assert!(bow_arc(&w, eye, crystal).is_none());
    }

    #[test]
    fn shoots_under_the_cage_without_passing_through_bedrock() {
        let mut w = GridWorld::flat();
        let crystal = Vec3::new(0.5, 86., 0.5);
        for x in -2_i32..=2 {
            for z in -2_i32..=2 {
                for y in 86..=89 {
                    if x.abs() == 2 || z.abs() == 2 || y == 89 {
                        w.set(BlockPos::new(x, y, z), "iron_bars")
                    }
                }
                for y in 64..=84 {
                    w.set(BlockPos::new(x, y, z), "obsidian");
                }
            }
        }
        w.set(BlockPos::new(0, 85, 0), "bedrock");
        let eye = Vec3::new(36.5, 65.62, 0.5);
        assert!(bow_arc(&w, eye, crystal).is_some());
        w.set(BlockPos::new(2, 85, 0), "obsidian");
        assert!(bow_arc(&w, eye, crystal).is_none());
    }
    #[test]
    fn off_platform_arrival_requires_a_loaded_affordable_route_even_without_a_dragon() {
        let mut w = GridWorld::flat();
        w.ground = 0;
        let mut s = player("the_end");
        s.pos = Vec3::new(100.5, 49., 0.5);
        for x in 98..=102 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 48, z), "obsidian")
            }
        }
        let mut policy = Endgame::default();
        let next = hint("observe").with("allowPlace", true);
        assert_eq!(policy.next(&s, &w, &next).unwrap().0, "game.get_state");
        for x in 86..=89 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 48, z), "end_stone")
            }
        }
        s.inventory.push(Some(Item::new("dirt", 7)));
        assert_eq!(policy.next(&s, &w, &next).unwrap().0, "game.get_state");
        s.inventory.push(Some(Item::new("stone", 1)));
        assert_eq!(
            policy.next(&s, &w, &hint("observe")).unwrap().0,
            "game.get_state"
        );
        let (t, a) = policy.next(&s, &w, &next).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.i("x"), Some(93));
        assert_eq!(a.b("allowPlace"), Some(true));
        assert_eq!(a.b("allowParkour"), Some(false));
        assert_eq!(a.b("allowBreak"), Some(false));
        assert_eq!(a.b("allowSprint"), Some(false));
        s.entities.push(mob("ender_dragon", 1));
        let order = hint("dragon").with("uuid", "1").with("allowPlace", true);
        assert_eq!(policy.next(&s, &w, &order).unwrap().0, "baritone.goto");
    }

    #[test]
    fn buried_arrival_needs_pick_and_permission_for_end_stone_stairs() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(100.5, 49., 0.5);
        w.ground = 49;
        for x in 89..=105 {
            for z in -7..=7 {
                for y in 48..=54 {
                    let id = if (98..=102).contains(&x) && z >= -2 && z <= 2 && y < 52 {
                        if y == 48 { "obsidian" } else { "air" }
                    } else {
                        "end_stone"
                    };
                    w.set(BlockPos::new(x, y, z), id);
                }
            }
        }
        let dig = hint("observe").with("allowBreak", true);
        assert_eq!(island_landing(&s, &w, &dig).unwrap().0, "game.get_state");
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        assert_eq!(
            island_landing(&s, &w, &hint("observe")).unwrap().0,
            "game.get_state"
        );
        let (t, a) = island_landing(&s, &w, &dig).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.b("allowBreak"), Some(true));
        assert_eq!(a.i("y"), Some(55));
    }

    #[test]
    fn high_end_cliff_needs_both_supplies_and_never_mines_from_an_unplaced_bridge() {
        let mut s = player("the_end");
        s.pos = Vec3::new(100.5, 49., 0.5);
        let mut w = GridWorld::flat();
        w.ground = 0;
        for x in 98..=102 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 48, z), "obsidian");
            }
        }
        // Four bridge blocks, then a continuous 22-block climb. No
        // surface within the old 18-block search and no alternate ledges.
        for x in 60..=93 {
            for y in 48..=70 {
                for z in -2..=2 {
                    w.set(BlockPos::new(x, y, z), "end_stone");
                }
            }
        }
        let plan = hint("observe").with("allowBreak", true).with("allowPlace", true);
        let wait = |s: &Snapshot, w: &GridWorld, plan: &Json| {
            assert_eq!(island_landing(s, w, plan).unwrap().0, "game.get_state");
        };
        s.inventory.push(Some(Item::new("cobblestone", 3)));
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        wait(&s, &w, &plan);
        s.inventory[2] = Some(Item::new("cobblestone", 4));
        wait(&s, &w, &plan.clone().with("allowBreak", false));
        wait(&s, &w, &plan.clone().with("allowPlace", false));
        s.inventory[3].as_mut().unwrap().damage = 248;
        wait(&s, &w, &plan);
        s.inventory[3].as_mut().unwrap().damage = 210;
        wait(&s, &w, &plan);
        s.inventory[3].as_mut().unwrap().damage = 0;
        let (tool, a) = island_landing(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!((a.i("x"), a.i("y")), (Some(94), Some(49)));
        assert_eq!(a.b("allowBreak"), Some(false));
        assert_eq!(a.b("allowPlace"), Some(true));
        s.pos = Vec3::new(97.94, 49., 0.5);
        wait(&s, &w, &plan);
        for x in 94..=97 { w.set(BlockPos::new(x, 48, 0), "cobblestone"); }
        s.pos = Vec3::new(94.5, 49., 0.5);
        s.inventory[2] = None;
        // Observe each completed leg on the new support. No tower,
        // diagonal jump, or excavation of the step supporting the player.
        for rise in [8, 8, 6] {
            let f = s.feet();
            let (tool, a) = island_landing(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(a.b("allowPlace"), Some(false));
            assert_eq!(a.b("allowBreak"), Some(true));
            assert_eq!(a.b("allowParkour"), Some(false));
            let end = f.offset(-rise, rise, 0);
            assert_eq!((a.i("x"), a.i("y")), (Some(end.x as i64), Some(end.y as i64)));
            for i in 0..rise {
                let p = f.offset(-i, i, 0);
                for q in [p.up().up(), p.offset(-1, 1, 0), p.offset(-1, 2, 0)] {
                    w.set(q, "air");
                }
            }
            s.pos = end.bottom_center();
            assert!(dry(&w, end));
        }
        assert!(island_landing(&s, &w, &plan).is_none());
    }

    #[test]
    fn take_a_short_perch_flank_only_on_dry_ground_without_a_cloud() {
        let mut policy = Endgame::default();
        let mut s = player("the_end");
        let mut w = GridWorld::flat();
        let mut h = mob("ender_dragon", 160);
        h.pos = Vec3::new(7.3, 65.4, 2.7);
        h.width = 1.;
        h.height = 1.;
        h.hostile = true;
        s.pos = Vec3::new(2.5, 63., -1.5);
        s.entities.push(h);
        s.inventory.push(Some(Item::new("diamond_sword", 1)));
        let plan = hint("dragon").with("uuid", "160");
        assert!(policy.flank(&s, &w, &plan).is_none());
        for x in 5..=11 {
            for z in -1..=6 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        s.entities[0].health = Some(100.);
        s.inventory
            .extend([Some(Item::new("bow", 1)), Some(Item::new("arrow", 180))]);
        assert!(policy.flank(&s, &w, &plan).is_none());
        s.inventory.pop();
        let (t, a) = policy.flank(&s, &w, &plan).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.b("allowBreak"), Some(false));
        s.pos = Vec3::new(a.f("x").unwrap() + 0.5, 64., a.f("z").unwrap() + 0.5);
        let mut cloud = mob("area_effect_cloud", 1000);
        cloud.pos = s.pos;
        s.entities.push(cloud);
        assert!(policy.flank(&s, &w, &plan).is_none());
        s.entities.pop();
        let (t, a) = policy.flank(&s, &w, &plan).unwrap();
        assert_eq!(t, "combat.start_entity");
        assert_eq!(a.i("seconds"), Some(1));
        s.health = 15.;
        assert!(policy.flank(&s, &w, &plan).is_none());
    }

    fn ordinary_perch() -> (Snapshot,GridWorld,Json) {
        let mut s=player("the_end");
        s.dragon_phase=Some(5);
        s.pos=Vec3::new(-17.5,64.,0.5);
        s.inventory.extend([Some(Item::new("diamond_sword",1)),Some(Item::new("bow",1)),
            Some(Item::new("arrow",176))]);
        let mut head=mob("ender_dragon",227);
        head.pos=Vec3::new(6.5,66.2,0.5);
        head.width=1.;
        head.height=1.;
        head.health=Some(200.);
        head.hostile=true;
        s.entities.push(head);
        let mut w=GridWorld::flat();
        for x in -20..=20 {
            for z in -20..=20 { w.set(BlockPos::new(x,63,z),"end_stone"); }
        }
        (s,w,hint("dragon").with("uuid","227"))
    }

    #[test]
    fn crystal_draw_relocates_out_of_the_seated_sweep_before_the_first_hit() {
        for phase in [5,6,7] {
            for turn in 0..4 {
                // The observed exposed draw, flanked by a cloud and an
                // angry Enderman. Rotate the entire situation, not the goal.
                let rotate = |mut p:Vec3| {
                    for _ in 0..turn { p=Vec3::new(-p.z,p.y,p.x); }
                    p
                };
                let (mut s,w,plan)=ordinary_perch();
                s.dragon_phase=Some(phase);
                s.pos=rotate(Vec3::new(3.29,64.,-7.71));
                s.entities[0].pos=rotate(Vec3::new(6.5,66.,0.5));
                let mut spike=mob("end_crystal",333);
                spike.pos=rotate(Vec3::new(12.,88.,-40.));
                let mut attacker=mob("enderman",284);
                attacker.hostile=true;
                attacker.pos=rotate(Vec3::new(0.5,65.18,-13.87));
                let mut cloud=mob("area_effect_cloud",487);
                cloud.pos=rotate(Vec3::new(8.90,64.,0.83));
                s.entities.extend([spike,attacker,cloud]);
                let mut policy=Endgame{wait_for_arrow:10,..Default::default()};
                let (tool,args)=policy.arena(&s,&w,&plan).unwrap();
                assert_eq!(tool,"baritone.goto");
                assert_eq!(args.b("jawEscape"),Some(true));
                assert_eq!(args.b("allowBreak"),Some(false));
                assert_eq!(args.b("allowPlace"),Some(false));
                let end=checked_destination(&args);
                assert!(end.bottom_center().horizontal_length()>=13.);
                assert!(!policy.interrupt_for_breath(&s,end));
                assert!(end.center().distance(s.entities[2].pos)>6.);
                assert!(policy.shots.is_empty());
                s.pos=end.bottom_center();
                assert!(!Endgame::exposed_draw(&s,&w));
                assert_eq!(policy.crystals(&s,&w).unwrap().0,"game.get_state");
            }
        }
    }

    #[test]
    fn jaw_escape_rejects_missing_ground_and_never_replaces_melee_or_breath() {
        let (mut s,mut w,_)=ordinary_perch();
        s.pos=Vec3::new(8.5,64.,0.5);
        assert!(!Endgame::exposed_draw(&s,&w));
        let mut spike=mob("end_crystal",333);
        spike.pos=Vec3::new(32.,87.,5.);
        s.entities.push(spike);
        let mut policy=Endgame::default();
        let (_,args)=policy.crystals(&s,&w).unwrap();
        assert_eq!(args.b("jawEscape"),Some(true));
        let mut cloud=mob("area_effect_cloud",400);
        cloud.pos=s.pos;
        s.entities.push(cloud);
        assert!(policy.crystals(&s,&w).is_none());
        s.entities.pop();
        for x in -20..=20 { for z in -20..=20 {
            if (x,z)!=(8,0) { w.set(BlockPos::new(x,63,z),"air"); }
        } }
        assert!(policy.crystals(&s,&w).is_none());
        assert!(policy.shots.is_empty());
        s.dragon_phase=Some(0);
        assert!(!Endgame::exposed_draw(&s,&w));
    }

    #[test]
    fn last_meal_spent_keeps_verified_axe_contact_but_never_forces_a_starving_chase() {
        let (mut s, w, plan) = ordinary_perch();
        s.inventory[1] = None;
        s.inventory[2] = Some(Item::new("stone_axe", 1));
        s.inventory[4] = Some(Item::new("arrow", 11));
        s.food = 10;
        let mut policy = Endgame::default();
        assert!(policy.perch_chord(&s,&w,&plan).is_some());
        s.food = 5;
        assert!(policy.perch_chord(&s,&w,&plan).is_none());
        s.pos = Vec3::new(7.5,64.,2.5);
        assert_eq!(policy.flank(&s,&w,&plan).unwrap().0, "combat.start_entity");
        s.health = 14.;
        assert!(policy.flank(&s,&w,&plan).is_none());
        s.health = 20.;
        s.inventory[1] = Some(Item::new("bread", 1));
        assert!(policy.flank(&s,&w,&plan).is_none());
    }

    #[test]
    fn a_grounded_heel_rejoins_only_its_actual_end_stone_support_before_a_landing() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for case in ["clear","airborne","over_void","blocked","cloud","lost"] {
                let (mut s, mut w, plan) = ordinary_perch();
                let f = BlockPos::new(14*dx,65,14*dz);
                let heel = f.offset(dx,0,dz);
                s.dragon_phase = Some(3);
                s.pos = f.bottom_center().add(Vec3::new(0.324*dx as f64,0.,0.324*dz as f64));
                w.set(heel.down(),"end_stone");
                match case {
                    "airborne" => s.on_ground=false,
                    "over_void" => s.pos=f.bottom_center(),
                    "blocked" => w.set(heel.up(),"obsidian"),
                    "cloud" => {
                        let mut cloud=mob("area_effect_cloud",700);
                        cloud.pos=heel.bottom_center();
                        s.entities.push(cloud);
                    }
                    "lost" => w.set(heel.down(),"air"),
                    _ => {}
                }
                let mut policy=Endgame::default();
                let (tool,args)=policy.arena(&s,&w,&plan).unwrap();
                assert_ne!(tool,"combat.start_entity","{case}");
                assert_eq!(args.b("regainFooting")==Some(true),case=="clear","{case}");
                if case=="clear" {
                    assert_eq!(checked_destination(&args),heel);
                    s.pos=heel.bottom_center();
                    assert_ne!(policy.arena(&s,&w,&plan).unwrap().0,"combat.start_entity");
                }
            }
        }
    }

    #[test]
    fn a_landing_pass_must_not_turn_into_a_body_chase_during_the_draw() {
        let (mut s,w,plan) = ordinary_perch();
        s.dragon_phase = Some(3);
        s.pos = Vec3::new(16.5,64.,0.5);
        s.entities[0].pos = Vec3::new(13.,77.,1.);
        s.entities[0].vel.y = -0.16;
        assert!(Endgame::default().volley(&s,&w,&plan).is_none());
        s.entities[0].vel.y = -0.05;
        assert!(Endgame::default().volley(&s,&w,&plan).is_some());
    }

    #[test]
    fn seated_escape_checks_the_neck_even_when_the_head_is_clear() {
        for turn in 0..4 {
            let rotate = |mut p: Vec3| {
                for _ in 0..turn { p = Vec3::new(-p.z, p.y, p.x); }
                p
            };
            let (mut s,w,_) = ordinary_perch();
            s.pos = rotate(Vec3::new(0.744,64.,1.925));
            s.dragon_phase = Some(7);
            s.entities[0].pos = rotate(Vec3::new(-1.124,67.098,6.509));
            let into_jaw = rotate(Vec3::new(1.516,65.25,3.18));
            let clear = rotate(Vec3::new(2.5,64.,1.5));
            assert!(Endgame::clears_seated_jaw(&s,s.pos,into_jaw));
            let mut neck = mob("ender_dragon",228);
            neck.hostile = false;
            neck.width = 3.;
            neck.height = 3.;
            neck.pos = rotate(Vec3::new(-0.741,67.098,5.585));
            s.entities.push(neck);
            assert!(!Endgame::clears_seated_jaw(&s,s.pos,into_jaw));
            assert!(Endgame::clears_seated_jaw(&s,s.pos,clear));
            let policy = Endgame { arena_hurt:Some((s.tick,s.feet())), ..Default::default() };
            let (_,args) = policy.breath_dodge(&s,&w).expect("keep another escape");
            assert_eq!(args.b("breathEscape"),Some(true));
            s.pos = into_jaw;
            assert!(Endgame::clears_seated_jaw(&s,s.pos,clear));
        }
    }

    #[test]
    fn fresh_wing_contact_escapes_radially_before_a_lateral_sweep() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,w,_) = ordinary_perch();
            s.pos=Vec3::new(4.5*dx as f64,64.,4.5*dz as f64);
            s.dragon_phase=Some(7);
            s.entities[0].pos=Vec3::new(-6.5*dx as f64,66.,-6.5*dz as f64);
            s.health=8.47;
            let policy=Endgame{arena_hurt:Some((s.tick,s.feet())),..Default::default()};
            let (_,a)=policy.breath_dodge(&s,&w).unwrap();
            assert_eq!(a.b("breathEscape"),Some(true));
            assert!(a.i("x").unwrap()*dx as i64 + a.i("z").unwrap()*dz as i64 >= 11);
        }
    }

    #[test]
    fn short_quiver_does_not_chase_a_descending_head_before_axe_contact() {
        let (mut s, w, plan) = ordinary_perch();
        s.inventory[2] = Some(Item::new("stone_axe", 1));
        s.inventory[4] = Some(Item::new("arrow", 12));
        s.pos = Vec3::new(-2.5,64.,10.5);
        s.dragon_phase = Some(3);
        let mut policy = Endgame::default();
        assert_ne!(policy.arena(&s,&w,&plan).unwrap().0, "combat.start_entity");
        let mut spike = mob("end_crystal", 146);
        spike.pos = Vec3::new(-12.5,98.,39.5);
        policy.shots.insert(spike.uuid.clone(), 3);
        s.entities.push(spike);
        assert_ne!(policy.arena(&s,&w,&plan).unwrap().0, "combat.start_entity");
        s.entities.truncate(1);
        s.dragon_phase = Some(6);
        s.pos = Vec3::new(7.5,64.,2.5);
        let (tool,args) = policy.arena(&s,&w,&plan).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"), Some(1));
    }

    #[test]
    fn last_high_spike_retries_require_new_ground_and_keep_four_arrows() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(37.5,64.,0.5);
        s.inventory = vec![Some(Item::new("bow",1)), Some(Item::new("arrow",11))];
        let mut spike = mob("end_crystal",146);
        spike.pos = Vec3::new(0.5,95.,0.5);
        w.set(spike.pos.block().down(), "bedrock");
        w.set(s.feet().down(), "end_stone");
        let mut policy = Endgame::default();
        policy.shots.insert(spike.uuid.clone(),3);
        s.entities.push(spike.clone());
        assert!(policy.crystals(&s,&w).is_none());
        for id in 0..9 { policy.shots.insert(id.to_string(),1); }
        s.entities.push(mob("end_crystal",147));
        assert!(!policy.crystal_budget(&s,&w,&spike));
        s.entities.pop();
        let (tool,aim) = policy.crystals(&s,&w).unwrap();
        assert_eq!(tool, "player.look");
        s.yaw = aim.f("yaw").unwrap() as f32;
        s.pitch = aim.f("pitch").unwrap() as f32;
        assert_eq!(policy.crystals(&s,&w).unwrap().0, "player.use_item_for");
        let report = policy.cycle_report();
        let request = report.get("crystalRequest").unwrap();
        assert_eq!(request.i("entityId"), Some(146));
        assert_eq!(request.i("attempt"), Some(4));
        assert_eq!(request.i("stock"), Some(11));
        s.tick = policy.wait_for_arrow + 1;
        assert!(policy.crystals(&s,&w).is_none());
        s.pos = Vec3::new(0.5,64.,37.5);
        w.set(s.feet().down(), "end_stone");
        assert_eq!(policy.crystals(&s,&w).unwrap().0, "player.look");
        s.inventory[1] = Some(Item::new("arrow",4));
        assert!(policy.crystals(&s,&w).is_none());
        s.inventory[1] = Some(Item::new("arrow",10));
        policy.shots.insert(spike.uuid,5);
        assert!(policy.crystals(&s,&w).is_none());
    }

    #[test]
    fn raised_perch_rechecks_eye_reach_and_uses_a_second_shoulder() {
        let (mut s,w,plan) = ordinary_perch();
        s.pos = Vec3::new(11.5,64.,0.5);
        s.entities[0].pos.y = 67.325;
        let mut neck = mob("ender_dragon",228);
        neck.width = 3.;
        neck.height = 3.;
        neck.pos = Vec3::new(5.5,67.325,0.5);
        s.entities.push(neck);
        let mut policy = Endgame::default();
        let (_, args) = policy.flank(&s,&w,&plan).unwrap();
        let first = checked_destination(&args);
        policy.next_flank = 0;
        policy.flank_miss = Some((s.feet(), first, s.tick + 20));
        let (_, args) = policy.flank(&s,&w,&plan).unwrap();
        let second = checked_destination(&args);
        assert_ne!(first, second);
        s.pos = second.bottom_center();
        assert_eq!(policy.perch_contact(&s,&w,second).unwrap().0, "combat.start_entity");
        s.entity_reach = 1.5;
        assert!(policy.flank_action(&s,&w,&plan,true).is_none());
    }

    #[test]
    fn surplus_arrows_allow_only_a_short_verified_scan_flank() {
        let (mut s,w,plan) = surplus_perch();
        s.pos = Vec3::new(10.5,64.,3.5);
        let mut neck = mob("ender_dragon",228);
        neck.width = 3.;
        neck.height = 3.;
        neck.pos = Vec3::new(5.5,66.2,0.5);
        assert!(Endgame::default().flank(&s,&w,&plan).is_none());
        s.entities.push(neck);
        let (_,args) = Endgame::default().flank(&s,&w,&plan).unwrap();
        assert!(checked_destination(&args).dist_sqr(s.feet()) <= 16);
        s.dragon_phase = Some(5);
        assert!(Endgame::default().flank(&s,&w,&plan).is_none());
        s.dragon_phase = Some(7);
        s.health = 19.;
        assert!(Endgame::default().flank(&s,&w,&plan).is_none());
        s.health = 20.;
        s.pos.x = 15.5;
        assert!(Endgame::default().flank(&s,&w,&plan).is_none());
    }

    #[test]
    fn a_turning_jaw_accepts_verified_neck_contact_and_keeps_the_head_order() {
        let (mut s,w,plan)=ordinary_perch();
        s.pos=Vec3::new(5.5,64.,4.5);
        s.entities[0].vel=Vec3::new(0.,0.,0.4);
        let mut neck=mob("ender_dragon",228);
        neck.width=3.;
        neck.height=3.;
        neck.pos=Vec3::new(5.5,66.2,0.5);
        let mut policy=Endgame::default();
        assert!(policy.flank(&s,&w,&plan).is_none());
        s.entities.push(neck);
        let (tool,args)=policy.flank(&s,&w,&plan).unwrap();
        assert_eq!(tool,"combat.start_entity");
        assert_eq!(args.s("uuid"),Some("227"));
        assert_eq!(args.b("allowAerial"),Some(false));
        s.entities[1].id=229;
        assert!(policy.flank(&s,&w,&plan).is_none());
    }

    #[test]
    fn flank_stops_on_the_outer_neck_and_hands_off_before_arrival() {
        // The neck entered reach during the phase 7 approach in trial 16.
        // Waiting to finish the old walk cost five HP before the first order.
        let (mut s, w, plan) = ordinary_perch();
        s.dragon_phase = Some(7);
        s.pos = Vec3::new(7.5, 64., -12.5);
        s.entities[0].pos = Vec3::new(1.901, 64.939, -6.267);
        let mut neck = mob("ender_dragon", 228);
        neck.width = 3.;
        neck.height = 3.;
        neck.pos = Vec3::new(1.587, 64.939, -5.318);
        s.entities.push(neck);
        let mut policy = Endgame::default();
        let (tool, args) = policy.flank(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("perchApproach"), Some(true));
        let dest = checked_destination(&args);
        assert!(dest.bottom_center().distance(s.entities[0].pos) > 3.);
        assert!(policy.perch_contact(&s, &w, dest).is_none());
        s.tick += 16;
        s.pos = Vec3::new(5.3, 64., -8.35);
        assert_ne!(s.feet(), dest);
        assert!(s.eye().distance(s.entities[0].aabb().clamp(s.eye())) > 3.);
        let (tool, order) = policy.perch_contact(&s, &w, dest).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(order.s("uuid"), Some("227"));
        assert_eq!(order.i("seconds"), Some(1));
        assert!(policy.perch_contact(&s, &w, dest).is_none());
    }

    #[test]
    fn perch_contact_does_not_steal_an_escape_or_reuse_a_stale_leg() {
        let (mut s, w, _) = ordinary_perch();
        s.pos = Vec3::new(7.5, 64., 2.5);
        s.tick = 10;
        let dest = s.feet().offset(0, 0, 1);
        let mut policy = Endgame::default();
        for (to, until) in [(s.feet(), 100), (dest, 9)] {
            policy.arm_perch_for_test("227", dest, until);
            assert!(policy.perch_contact(&s, &w, to).is_none());
            assert!(policy.perch_contact(&s, &w, dest).is_none());
        }
        policy.arm_perch_for_test("227", dest, 100);
        let mut cloud = mob("area_effect_cloud", 551);
        cloud.pos = s.pos;
        s.entities.push(cloud);
        assert!(policy.perch_contact(&s, &w, dest).is_none());
        s.entities.pop();
        s.entity_reach = 1.;
        assert!(policy.perch_contact(&s, &w, dest).is_none());
        s.entity_reach = 3.;
        s.damage_taken = 1.;
        assert!(policy.perch_contact(&s, &w, dest).is_none());
        s.damage_taken = 0.;
        assert!(policy.perch_contact(&s, &w, dest).is_none());
    }

    #[test]
    fn sustained_perch_rechecks_contact_after_each_order_and_yields_to_breath() {
        // Trial 16 at 403s, translated up one block onto the flat fixture.
        // Preserve the measured offset of the head and neck from the eye.
        // Sim records ray contacts only. It cannot verify server damage.
        let (mut s, w, plan) = ordinary_perch();
        let mut sim = crate::sim::Sim::new(w, Vec3::new(-6.709, 64., 1.523));
        sim.give(0, "cooked_beef", 32);
        sim.give(1, "diamond_sword", 1);
        sim.give(2, "bow", 1);
        sim.give(3, "arrow", 166);
        sim.give(40, "shield", 1);
        let mut head = s.entities.remove(0);
        head.pos = Vec3::new(-4.633, 66.325, 3.092);
        head.health = Some(147.5);
        let mut neck = head.clone();
        neck.id = 228;
        neck.uuid = "228".into();
        neck.hostile = false;
        neck.width = 3.;
        neck.height = 3.;
        neck.pos = Vec3::new(-3.729, 66.325, 2.665);
        sim.entities = vec![head, neck];
        let snapshot = |sim: &crate::sim::Sim| Snapshot {
            dimension: "minecraft:the_end".into(),
            integrated: true,
            dragon_phase: Some(5),
            entity_reach: 3.,
            ..sim.snapshot()
        };
        let mut policy = Endgame::default();
        let mut brain = crate::brain::Brain::new("qa", "perch".into());
        for round in 0..3 {
            let state = snapshot(&sim);
            if round > 0 {
                // The cooldown limits new approaches, not charged hits
                // already in reach. Each renewal rechecks all safety gates.
                assert!(state.tick < policy.next_flank);
            }
            let (tool, args) = policy.next(&state, &sim.world, &plan).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.i("seconds"), Some(1));
            assert_eq!(args.s("uuid"), Some("227"));
            let reply = brain.call(&tool, &args, &state, &sim.world);
            assert_eq!(reply.b("active"), Some(true), "{reply}");
            let before = sim.attacks.len();
            for _ in 0..22 {
                let now = snapshot(&sim);
                let controls = brain.tick(&now, &sim.world);
                assert!(!controls.jump && !controls.use_click);
                sim.apply(&controls);
                if brain.combat.order.is_none() { break; }
            }
            assert!(brain.combat.order.is_none());
            assert!(sim.attacks.len() > before, "order {round} never swung");
            assert!(sim.attacks[before..].iter().all(|hit| matches!(hit.1, Some(227 | 228))));
        }
        let mut threatened = snapshot(&sim);
        let mut cloud = mob("area_effect_cloud", 951);
        cloud.pos = threatened.pos;
        threatened.entities.push(cloud);
        let (tool, _) = policy.next(&threatened, &sim.world, &plan).unwrap();
        assert_ne!(tool, "combat.start_entity");
        let mut hurt = snapshot(&sim);
        hurt.health = 17.13;
        let (tool, _) = policy.next(&hurt, &sim.world, &plan).unwrap();
        assert_ne!(tool, "combat.start_entity");
    }

    #[test]
    fn empty_ration_recovery_can_shoot_from_cover_but_never_overrides_healing_or_evasion() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(0.5, 64., 21.5);
        w.set(s.feet().down(), "end_stone");
        s.food = 16;
        s.health = 11.77;
        s.inventory = vec![Some(Item::new("bow", 1)), Some(Item::new("arrow", 20))];
        let mut crystal = mob("end_crystal", 11);
        crystal.pos = Vec3::new(37.5, 83., 21.5);
        s.entities = vec![crystal];
        let mut policy = Endgame::default();
        let (tool, args) = policy.recover_in_arena(&s, &w).unwrap();
        assert_eq!(tool, "player.look");
        s.yaw = args.f("yaw").unwrap() as f32;
        s.pitch = args.f("pitch").unwrap() as f32;
        s.food = 18;
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "game.get_state");
        s.food = 16;
        s.inventory.push(Some(Item::new("bread", 1)));
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "player.eat");
        s.inventory.pop();
        s.health = 9.;
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "game.get_state");
        s.health = 11.77;
        let mut enemy = mob("enderman", 101);
        enemy.pos = s.pos.add(Vec3::new(5., 0., 0.));
        enemy.hostile = true;
        s.entities.push(enemy);
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "game.get_state");
        s.entities.pop();
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "player.use_item_for");
        assert_eq!(policy.recover_in_arena(&s, &w).unwrap().0, "game.get_state");
    }

    #[test]
    fn expired_recovery_can_eat_without_restarting_an_empty_wait() {
        let (mut s,w,_) = ordinary_perch();
        s.tick=401;
        s.health=15.9;
        s.food=17;
        let mut policy=Endgame{recovery_until:Some(400),..Default::default()};
        assert_eq!(policy.recover_in_arena(&s,&w).unwrap().0,"player.eat");
        assert_eq!(policy.recovery_until,Some(400));
        s.food=18;
        assert!(policy.recover_in_arena(&s,&w).is_none());
        s.food=17;
        s.inventory[1]=None;
        assert!(policy.recover_in_arena(&s,&w).is_none());
        assert_eq!(policy.recovery_until,Some(400));
    }

    #[test]
    fn quiet_outer_perch_recovers_before_hunger_prevents_the_next_flank() {
        let (mut s,w,_)=ordinary_perch();
        s.health=17.;
        s.food=17;
        let mut policy=Endgame::default();
        assert_eq!(policy.recover_in_arena(&s,&w).unwrap().0,"player.eat");
        s.pos=Vec3::new(12.5,64.,0.5);
        assert!(policy.recover_in_arena(&s,&w).is_none());
    }

    #[test]
    fn closes_from_wide_orbit_to_a_high_perched_jaw_without_crossing_the_podium() {
        let (mut s,w,plan)=ordinary_perch();
        let mut policy=Endgame::default();
        for _ in 0..9 {
            let (tool,args)=policy.arena(&s,&w,&plan).unwrap();
            if tool=="combat.start_entity" {
                assert_eq!(args.i("seconds"),Some(1));
                assert!(s.eye().distance(s.entities[0].aabb().clamp(s.eye()))<2.85);
                return;
            }
            assert_eq!(tool,"baritone.goto","{args}");
            assert_eq!(args.b("allowBreak"),Some(false));
            assert_eq!(args.b("allowPlace"),Some(false));
            s.pos=Vec3::new(args.f("x").unwrap()+0.5,args.f("y").unwrap(),args.f("z").unwrap()+0.5);
            assert!(s.pos.horizontal_length()>5.);
            s.tick+=48;
        }
        panic!("never reached the jaw");
    }

    #[test]
    fn airborne_dragon_does_not_strand_the_player_on_fountain_bedrock() {
        for (x,z,dx,dz) in [(-3,1,-1,0),(-2,-3,0,-1),(2,-2,1,0),(1,2,0,1)] {
            let (mut s, mut w, plan) = ordinary_perch();
            let f = BlockPos::new(x, 64, z);
            w.set(f.down(), "bedrock");
            s.pos = f.bottom_center();
            s.entities[0].pos = Vec3::new(30., 88., 0.);
            for phase in [0,2,3] {
                s.dragon_phase = Some(phase);
                let (tool,args) = Endgame::default().arena(&s,&w,&plan).unwrap();
                assert_eq!(tool,"baritone.goto");
                assert_eq!(args.b("leaveFountain"), Some(true));
                assert_eq!(checked_destination(&args), f.offset(dx,0,dz));
            }
            s.dragon_phase = Some(5);
            assert!(Endgame::default().leave_fountain_rim(&s,&w).is_none());
        }
    }

    #[test]
    fn post_blast_bowl_exit_climbs_only_a_checked_outward_series_after_takeoff() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,_,plan)=ordinary_perch();
            let mut w=GridWorld::flat();
            w.ground=52;
            let at=|i,y| BlockPos::new(i*dx,y,i*dz);
            s.pos=at(1,62).bottom_center();
            s.entities[0].pos=Vec3::new(30.,88.,0.);
            s.dragon_phase=Some(0);
            w.set(at(1,61),"bedrock");
            w.set(at(1,64),"wall_torch");
            w.set(at(2,61),"bedrock");
            w.set(at(3,62),"bedrock");
            w.set(at(4,63),"end_stone");
            let mut policy=Endgame::default();
            let (tool,args)=policy.arena(&s,&w,&plan).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.i("bowlSteps"),Some(3));
            assert_eq!(checked_destination(&args),at(4,64));
            s.dragon_phase=Some(6);
            assert!(policy.leave_fountain_rim(&s,&w).is_none());
            s.dragon_phase=Some(1);
            for (p,block,restore) in [(at(2,61),"air","bedrock"),
                (at(2,62),"fire","air"),(at(3,63),"water","air"),
                (at(3,64),"obsidian","air"),(at(4,63),"obsidian","end_stone")] {
                w.set(p,block);
                assert!(policy.leave_fountain_rim(&s,&w).is_none(),"{block}");
                w.set(p,restore);
            }
            let mut cloud=mob("area_effect_cloud",800);
            cloud.pos=at(3,63).bottom_center();
            s.entities.push(cloud);
            assert!(policy.leave_fountain_rim(&s,&w).is_none());
        }
    }

    #[test]
    fn rim_recovery_cannot_route_through_the_fountain_or_into_hazards() {
        let (mut s, mut w, _) = ordinary_perch();
        s.pos = Vec3::new(-2.5,64.,1.5);
        s.dragon_phase = Some(2);
        s.entities[0].pos = Vec3::new(30., 88., 0.);
        let f = s.feet();
        w.set(f.down(), "bedrock");
        w.set(f.offset(-1,-1,0), "air");
        w.set(f.offset(0,0,1), "end_portal");
        let policy = Endgame::default();
        assert!(policy.leave_fountain_rim(&s,&w).is_none());
        w.set(f.offset(-1,-1,0), "end_stone");
        assert!(policy.leave_fountain_rim(&s,&w).is_some());
        let mut cloud = mob("area_effect_cloud", 313);
        cloud.pos = f.offset(-2,0,0).bottom_center();
        s.entities.push(cloud);
        assert!(policy.leave_fountain_rim(&s,&w).is_none());
        s.entities.pop();
        s.entities[0].pos = f.offset(-1,3,0).bottom_center();
        assert!(policy.leave_fountain_rim(&s,&w).is_none());
    }

    #[test]
    fn reached_shoulder_sweeps_once_and_rechecks_real_contact_during_the_leg() {
        for side in [-1., 1.] {
            let (mut s, w, plan) = ordinary_perch();
            s.pos = Vec3::new(9.5, 64., side * 5.5);
            s.entities[0].pos.z *= side;
            let mut policy = Endgame { next_flank: 40, ..Default::default() };
            let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("perchSweep"), Some(true));
            assert_eq!(args.b("perchApproach"), Some(true));
            let dest = checked_destination(&args);
            assert!(dest.bottom_center().horizontal_length() < 12.);
            assert!(dest.bottom_center().z * side > 5.5);
            assert!(policy.perch_chord(&s, &w, &plan).is_none());
            assert!(policy.perch_contact(&s, &w, dest).is_none());
            s.tick += 5;
            s.dragon_phase = Some(6);
            s.entities[0].pos = Vec3::new(7., 66.2, side * 4.);
            let (tool, attack) = policy.perch_contact(&s, &w, dest).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(attack.s("uuid"), Some("227"));
            assert_eq!(attack.i("seconds"), Some(1));
        }
    }

    #[test]
    fn shoulder_sweep_never_substitutes_for_recovery_or_an_unverified_crossing() {
        for veto in ["recent", "hurt", "moving", "scan", "cloud", "gap", "crystal"] {
            let (mut s, mut w, plan) = ordinary_perch();
            s.pos = Vec3::new(9.5, 64., 5.5);
            let mut policy = Endgame::default();
            match veto {
                "recent" => policy.arena_hurt = Some((s.tick, s.feet())),
                "hurt" => s.health = 19.,
                "moving" => s.entities[0].vel.x = 0.3,
                "scan" => s.dragon_phase = Some(6),
                "cloud" => {
                    let mut cloud = mob("area_effect_cloud", 299);
                    cloud.pos = Vec3::new(7.5, 64., 10.5);
                    s.entities.push(cloud);
                }
                "gap" => for x in -20..=20 { w.set(BlockPos::new(x,63,7),"air"); },
                _ => s.entities.push(mob("end_crystal", 299)),
            }
            assert!(policy.approach_chord(&s, &w, &plan).is_none(), "{veto}");
            assert!(policy.flank_leg.is_none());
            assert_eq!(policy.next_perch_sweep, 0);
        }
    }

    #[test]
    fn a_perch_chord_needs_a_clear_lane_and_a_confirmed_perch() {
        let (mut s,mut w,plan)=ordinary_perch();
        let policy=Endgame::default();
        assert!(policy.perch_chord(&s,&w,&plan).is_some());
        s.dragon_phase=Some(3);
        assert!(policy.perch_chord(&s,&w,&plan).is_none());
        s.dragon_phase=Some(5);
        let mut cloud=mob("area_effect_cloud",123);
        cloud.pos=s.pos.add(Vec3::new(2.,0.,1.));
        s.entities.push(cloud);
        assert!(policy.perch_chord(&s,&w,&plan).is_none());
        s.entities.pop();
        s.entities.push(mob("end_crystal",246));
        assert!(policy.perch_chord(&s,&w,&plan).is_none());
        s.entities.pop();
        for z in -20..=20 { w.set(BlockPos::new(-14,63,z),"air"); }
        assert!(policy.perch_chord(&s,&w,&plan).is_none());
    }

    fn surplus_perch() -> (Snapshot, GridWorld, Json) {
        let (mut s, mut w, plan) = ordinary_perch();
        s.pos = Vec3::new(18.5, 64., 0.5);
        s.entities[0].health = Some(80.);
        s.dragon_phase = Some(6);
        for x in -34..=34 {
            for z in -34..=34 { w.set(BlockPos::new(x,63,z), "end_stone"); }
        }
        (s,w,plan)
    }

    #[test]
    fn reserve_orbit_leaves_the_scan_and_keeps_crossing_the_charge_line() {
        let (mut s,w,plan) = surplus_perch();
        let mut policy = Endgame::default();
        let (tool,args) = policy.next(&s,&w,&plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("outerPerch"), Some(true));
        s.pos = checked_destination(&args).bottom_center();
        assert!(s.pos.horizontal_length() > 24.);
        for phase in [6, 6, 8] {
            s.tick += 55;
            s.dragon_phase = Some(phase);
            if phase == 8 {
                s.entities[0].pos = s.pos.horizontal().normalize().scale(14.)
                    .add(Vec3::new(0., 67., 0.));
            }
            let (tool, args) = policy.next(&s,&w,&plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("chargeDodge"), Some(phase == 8));
            let next = checked_destination(&args).bottom_center();
            let along = s.pos.horizontal().normalize();
            let tangent = Vec3::new(-along.z, 0., along.x);
            assert!(next.dot(tangent) > 8., "{args}");
            assert!(next.horizontal_length() > 24.);
            s.pos = next;
        }
    }

    #[test]
    fn stalled_flame_orbit_tries_a_bounded_reset_and_still_takes_contact() {
        // Supplied follow-up had 161 arrows and 130 HP left on the dragon.
        // No attacks for 51 seconds despite repeated approaches at 13–20m.
        let (mut s, w, plan) = surplus_perch();
        s.pos = Vec3::new(-17.5, 64., 0.5);
        s.entities[0].health = Some(130.);
        s.inventory[4] = Some(Item::new("arrow", 161));
        s.dragon_phase = Some(5);
        let mut policy = Endgame::default();
        for id in 0..10 { policy.shots.insert(id.to_string(), 1); }
        policy.observe(&s, &w);
        s.tick = 599;
        assert!(policy.outer_perch_leg(&s, &w, &plan).is_none());
        s.tick = 600;
        assert!(policy.perch_chord(&s, &w, &plan).is_some());
        let (tool, args) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("outerPerch"), Some(true));
        assert!(checked_destination(&args).bottom_center().horizontal_length() > 24.);
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.pos = Vec3::new(7.5, 64., 2.5);
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "combat.start_entity");
        s.pos = Vec3::new(18.5, 64., 0.5);
        s.tick = 800;
        assert!(policy.outer_perch_leg(&s, &w, &plan).is_none());
        s.tick = 1200;
        assert!(policy.outer_perch_leg(&s, &w, &plan).is_some());
        s.entities[0].health = Some(129.);
        policy.observe(&s,&w);
        assert!(policy.outer_perch_leg(&s, &w, &plan).is_none());
    }

    #[test]
    fn stalled_perch_preserves_arrow_and_threat_guards() {
        for case in ["scarce", "worn", "pending", "tower", "unknown", "crystal", "hurt", "different"] {
            let (mut s, w, plan) = surplus_perch();
            s.entities[0].health = Some(130.);
            s.inventory[4] = Some(Item::new("arrow", 161));
            let mut policy = Endgame::default();
            for id in 0..10 { policy.shots.insert(id.to_string(), 1); }
            policy.observe(&s, &w);
            s.tick = 601;
            match case {
                "scarce" => s.inventory[4] = Some(Item::new("arrow", 117)),
                "worn" => s.inventory[3].as_mut().unwrap().max_damage = 160,
                "pending" => policy.wait_for_arrow = 650,
                "tower" => { policy.shots.remove("1"); }
                "unknown" => s.entities[0].health = None,
                "crystal" => s.entities.push(mob("end_crystal", 300)),
                "hurt" => s.damage_taken = 2.,
                _ => s.entities[0].id += 1,
            }
            assert!(policy.outer_perch_leg(&s, &w, &plan).is_none(), "{case}");
        }
    }

    #[test]
    fn outer_perch_never_overrides_contact_shortage_or_danger() {
        let (mut s,mut w,plan) = surplus_perch();
        let mut policy = Endgame::default();
        s.pos = Vec3::new(7.5, 64., 2.5);
        assert_eq!(policy.next(&s,&w,&plan).unwrap().0, "combat.start_entity");
        s.pos = Vec3::new(18.5, 64., 0.5);
        s.entities[0].health = Some(200.);
        assert!(policy.outer_perch_leg(&s,&w,&plan).is_none());
        s.entities[0].health = Some(80.);
        s.health = 16.;
        assert!(policy.outer_perch_leg(&s,&w,&plan).is_none());
        s.health = 20.;
        s.dragon_phase = Some(8);
        assert!(policy.outer_perch_leg(&s,&w,&plan).is_none());
        s.dragon_phase = Some(6);
        let mut cloud = mob("area_effect_cloud", 123);
        cloud.pos = Vec3::new(25.5, 64., 7.5);
        s.entities.push(cloud);
        let (_, args) = policy.outer_perch_leg(&s,&w,&plan).unwrap();
        assert!(checked_destination(&args).z < 0);
        s.entities.pop();
        for z in -34..=34 { w.set(BlockPos::new(22,63,z), "air"); }
        assert!(policy.outer_perch_leg(&s,&w,&plan).is_none());
        s.dragon_phase = Some(8);
        s.tick += 101;
        assert!(policy.outer_perch_leg(&s,&w,&plan).is_none());
    }

    #[test]
    fn stale_sector_after_a_dodge_cannot_cross_a_perched_dragon() {
        // V161. After the breath escape the old sector sent the player
        // from radius 11 through radius 3, losing eleven HP in three seconds.
        for (i, (x, z)) in [(-8.5, 7.5), (-7.5, -8.5), (8.5, -7.5), (7.5, 8.5)]
            .into_iter().enumerate()
        {
            let (mut s, w, plan) = surplus_perch();
            s.health = 17.;
            s.pos = Vec3::new(x, 64., z);
            s.entities[0].health = Some(151.);
            let mut policy = Endgame { sector: [19, 11, 14, 16][i], ..Default::default() };
            let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("perchBypass"), Some(true), "{args}");
            let q = checked_destination(&args);
            assert!(!Endgame::crosses_perch(&s, q.bottom_center()));
            assert!(q.bottom_center().horizontal_length() > 13.);
            s.dragon_phase = Some(0);
            assert!(!Endgame::crosses_perch(&s, s.pos.scale(-1.)));
        }
    }

    #[test]
    fn blocked_perch_bypass_resurveys_without_an_unsafe_direct_chord() {
        let (mut s, _, plan) = surplus_perch();
        let mut w = GridWorld::flat();
        s.pos = Vec3::new(-8.5, 64., 7.5);
        s.health = 16.;
        w.set(s.feet().down(), "end_stone");
        let mut policy = Endgame { sector: 19, ..Default::default() };
        assert_eq!(policy.arena(&s, &w, &plan).unwrap().0, "game.get_state");
        assert_eq!(policy.sector, 10);
    }

    #[test]
    fn circle_wide_during_a_perch_with_sufficient_ammunition() {
        let mut s = player("the_end");
        let mut w = GridWorld::flat();
        let mut policy = Endgame {
            sector: 10,
            ..Default::default()
        };
        s.pos = Vec3::new(12.5, 64., 0.5);
        s.inventory
            .extend([Some(Item::new("bow", 1)), Some(Item::new("arrow", 16))]);
        let mut head = mob("ender_dragon", 175);
        head.pos = Vec3::new(7.3, 65.4, 2.7);
        s.entities.push(head);
        let plan = hint("dragon").with("uuid", "175");
        w.set(s.feet().down(), "end_stone");
        w.set(BlockPos::new(18, 63, 0), "end_stone");
        let (t, a) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.i("x"), Some(18));
        s.inventory.pop();
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "combat.start_entity");
    }

    #[test]
    fn volley_waits_for_an_open_pass_and_reserves_crystal_ammunition() {
        let w = GridWorld::flat();
        let mut s = player("the_end");
        let mut policy = Endgame {
            sector: 10,
            ..Default::default()
        };
        let plan = hint("dragon").with("uuid", "269");
        let mut dragon = mob("ender_dragon", 269);
        dragon.pos = Vec3::new(15., 80., 0.);
        dragon.width = 1.;
        dragon.hostile = true;
        s.dragon_phase = Some(0);
        s.entities.push(dragon);
        s.inventory
            .extend([Some(Item::new("bow", 1)), Some(Item::new("arrow", 12))]);
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.inventory.push(Some(Item::new("arrow", 1)));
        let (_, a) = policy.volley(&s, &w, &plan).unwrap();
        assert_eq!(a.i("seconds"), Some(2));
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.tick += 101;
        s.entities.push(mob("end_crystal", 40));
        assert!(policy.volley(&s, &w, &plan).is_none());
    }

    #[test]
    fn low_stock_preserves_crystal_retries_and_skips_landing_and_departing_draws() {
        let (mut s, w, plan) = ordinary_perch();
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.entities[0].pos = Vec3::new(22., 80., 0.);
        s.inventory[4] = Some(Item::new("arrow", 12));
        let mut policy = Endgame::default();
        s.dragon_phase = Some(0);
        for id in 0..9 {
            policy.shots.insert(id.to_string(), 3);
        }
        assert!(policy.volley(&s, &w, &plan).is_none(), "retries do not increase coverage");
        policy.shots.insert("last".into(), 1);
        for phase in [None, Some(3), Some(4), Some(5), Some(6), Some(7), Some(8), Some(9)] {
            s.dragon_phase = phase;
            assert!(policy.volley(&s, &w, &plan).is_none());
        }
        s.dragon_phase = Some(0);
        s.entities[0].vel = Vec3::new(1., 0., 0.);
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.entities[0].vel = Vec3::new(-0.25, 0., 0.);
        s.entities.push(mob("end_crystal", 500));
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.entities.pop();
        s.inventory[4] = Some(Item::new("arrow", 4));
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.inventory[4] = Some(Item::new("arrow", 5));
        let (tool, args) = policy.volley(&s, &w, &plan).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"), Some(2));
    }

    #[test]
    fn a_survival_axe_can_reach_the_perch_after_spending_the_last_arrow() {
        let (mut s, w, plan) = ordinary_perch();
        s.inventory[2] = Some(Item::new("stone_axe", 1));
        s.inventory[4] = None;
        let mut policy = Endgame::default();
        let chord = policy.perch_chord(&s, &w, &plan).unwrap();
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(checked_destination(&args), checked_destination(&chord.1));
        s.pos = Vec3::new(7.5, 64., 2.5);
        let (tool, args) = policy.arena(&s, &w, &plan).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"), Some(1));
        let mut cloud = mob("area_effect_cloud", 650);
        cloud.pos = s.entities[0].pos;
        s.entities.push(cloud);
        assert_ne!(policy.arena(&s, &w, &plan).unwrap().0, "combat.start_entity");
        s.entities.pop();
        s.inventory[2] = Some(Item::new("iron_pickaxe", 1));
        assert!(!Endgame::perch_weapon(&s));
        let mut worn = Item::new("stone_axe", 1);
        worn.max_damage = 131;
        worn.damage = 129;
        s.inventory[2] = Some(worn);
        assert!(!Endgame::perch_weapon(&s));
    }

    #[test]
    fn an_outer_survey_can_draw_once_on_a_clear_inbound_pass() {
        let (mut s,mut w,plan) = surplus_perch();
        s.pos = Vec3::new(-20.5,64.,12.5);
        s.dragon_phase = Some(2);
        s.entities[0].pos = Vec3::new(-7.5,87.,10.);
        s.entities[0].vel = Vec3::new(-0.3,0.,0.);
        s.entities[0].health = Some(180.);
        let mut policy = Endgame::default();
        let (tool,args) = policy.volley(&s,&w,&plan).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"),Some(2));
        assert_eq!(args.b("allowAerial"),Some(false));
        s.tick += 80;
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.tick += 80;
        for phase in [3, 5, 6, 7, 8, 9] {
            s.dragon_phase = Some(phase);
            assert!(policy.volley(&s,&w,&plan).is_none());
        }
        s.dragon_phase = Some(0);
        s.entities[0].vel = Vec3::new(1.,0.,0.);
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.entities[0].vel = Vec3::ZERO;
        s.entities.push(mob("end_crystal",500));
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.entities.pop();
        w.set(s.feet().down(),"air");
        assert!(policy.volley(&s,&w,&plan).is_none());
    }

    #[test]
    fn high_landing_watch_is_bounded_and_rechecks_the_arena() {
        let (mut s, mut w, plan) = ordinary_perch();
        s.pos = Vec3::new(-10.5, 64., -6.5);
        s.dragon_phase = Some(2);
        s.entities[0].pos = Vec3::new(-32., 120., 5.);
        s.entities[0].vel = Vec3::new(0.2, 0.065, 0.);
        let mut policy = Endgame::default();
        policy.observe(&s, &w);
        assert!(!policy.watch_climb(&s, &w, &plan));
        for id in 0..10 {
            policy.shots.insert(id.to_string(), 1);
        }
        assert_eq!(policy.arena(&s, &w, &plan).unwrap().0, "game.get_state");
        assert!(policy.high_watch.is_some());
        s.tick += 199;
        assert!(policy.watch_climb(&s, &w, &plan));
        for kind in [
            "end_crystal",
            "dragon_fireball",
            "area_effect_cloud",
            "enderman",
        ] {
            let mut e = mob(kind, 500);
            e.pos = s.pos.add(Vec3::new(5., 0., 0.));
            e.hostile = kind == "enderman";
            s.entities.push(e);
            assert!(!policy.watch_climb(&s, &w, &plan), "{kind}");
            s.entities.pop();
        }
        w.set(s.feet().down(), "air");
        assert!(!policy.watch_climb(&s, &w, &plan));
        w.set(s.feet().down(), "end_stone");
        s.entities[0].vel.y = -0.1;
        assert!(!policy.watch_climb(&s, &w, &plan));
        s.entities[0].vel.y = 0.065;
        s.tick += 1;
        assert!(!policy.watch_climb(&s, &w, &plan));
        s.dragon_phase = Some(3);
        policy.observe(&s, &w);
        assert!(policy.high_watch.is_none());
        assert!(!policy.watch_climb(&s, &w, &plan));
    }

    #[test]
    fn inbound_climb_needs_surplus_and_a_verified_release_lane() {
        for case in [
            "clear",
            "leaving",
            "wide",
            "scarce",
            "hurt",
            "pending",
            "crystal",
            "descending",
            "wall",
        ] {
            let (mut s, mut w, plan) = ordinary_perch();
            s.pos = Vec3::new(10.5, 64., 0.5);
            s.dragon_phase = Some(2);
            s.entities[0].pos = Vec3::new(40.5, 95., 0.5);
            s.entities[0].vel = Vec3::new(-0.55, 0.065, 0.);
            s.entities[0].health = Some(155.);
            let mut policy = Endgame::default();
            for id in 0..10 {
                policy.shots.insert(id.to_string(), 1);
            }
            match case {
                "leaving" => s.entities[0].vel.x = 0.2,
                "wide" => s.entities[0].vel.x = -0.12,
                "scarce" => s.inventory[4] = Some(Item::new("arrow", 32)),
                "hurt" => s.hurt_time = 1,
                "pending" => policy.wait_for_arrow = s.tick + 10,
                "crystal" => s.entities.push(mob("end_crystal", 500)),
                "descending" => s.entities[0].vel.y = -0.2,
                "wall" => {
                    for y in 70..100 {
                        w.set(BlockPos::new(20, y, 0), "obsidian");
                    }
                }
                _ => {}
            }
            policy.observe(&s, &w);
            let step = policy.volley(&s, &w, &plan);
            if case == "clear" {
                let (tool, args) = step.unwrap();
                assert_eq!(tool, "combat.start_entity");
                assert_eq!(args.i("seconds"), Some(2));
                s.tick += 40;
                assert!(policy.volley(&s, &w, &plan).is_none());
            } else {
                assert!(step.is_none(), "{case}");
            }
        }
    }

    #[test]
    fn sector_walk_can_take_an_incoming_pass_before_the_next_waypoint() {
        for case in [
            "clear", "leaving", "low", "hurt", "hungry", "crystal", "tower", "short", "pending",
            "perch", "cloud", "recovery", "lost", "wall", "water", "fireball",
        ] {
            let (mut s, mut w, plan) = ordinary_perch();
            s.tick = 18000;
            s.pos = Vec3::new(8.5, 64., -7.5);
            s.dragon_phase = Some(2);
            s.entities[0].pos = Vec3::new(14.719, 82.745, 6.285);
            s.entities[0].vel = Vec3::new(-0.75, 0., 0.4);
            s.entities[0].health = Some(72.);
            s.inventory[4] = Some(Item::new("arrow", 158));
            let mut policy = Endgame::default();
            for id in 0..10 {
                policy.shots.insert(id.to_string(), 1);
            }
            match case {
                "leaving" => s.entities[0].vel = Vec3::new(0., 0., 1.1),
                "low" => s.entities[0].vel = Vec3::new(0., -0.5, 0.),
                "hurt" => s.hurt_time = 1,
                "hungry" => s.food = 15,
                "crystal" => s.entities.push(mob("end_crystal", 432)),
                "tower" => {
                    policy.shots.remove("9");
                }
                "short" => s.inventory[4] = Some(Item::new("arrow", 63)),
                "pending" => policy.wait_for_arrow = s.tick + 1,
                "perch" => s.dragon_phase = Some(6),
                "cloud" | "fireball" => {
                    let mut e = mob(
                        if case == "cloud" {
                            "area_effect_cloud"
                        } else {
                            "dragon_fireball"
                        },
                        400,
                    );
                    e.pos = s.pos.add(Vec3::new(0., 1., 4.));
                    s.entities.push(e);
                }
                "recovery" => policy.recovery_until = Some(s.tick + 100),
                "lost" => s.entities[0].uuid = "other".into(),
                "wall" => {
                    for x in -18..=8 {
                        for y in 64..=90 {
                            w.set(BlockPos::new(x, y, 0), "obsidian");
                        }
                    }
                }
                "water" => s.in_water = true,
                _ => {}
            }
            let step = policy.survey_pass(&s, &w, &plan);
            if case == "clear" {
                let (tool, args) = step.unwrap();
                assert_eq!(tool, "combat.start_entity");
                assert_eq!(args.i("seconds"), Some(2));
                assert_eq!(args.s("uuid"), Some("227"));
                s.tick += 4;
                assert!(policy.survey_pass(&s, &w, &plan).is_none());
            } else {
                assert!(step.is_none(), "{case}");
                assert_eq!(policy.next_volley, 0, "{case}");
            }
        }
    }

    #[test]
    fn ordinary_flight_rechecks_after_two_seconds_only_with_safe_surplus() {
        for case in ["flight", "strafe", "approach", "landing", "scarce", "worn", "hurt",
                     "hungry", "unseen", "pending", "crystal"] {
            let (mut s, w, plan) = ordinary_perch();
            s.pos = Vec3::new(-10.5, 64., -8.5);
            s.entities[0].pos = Vec3::new(8., 81., -12.);
            s.entities[0].health = Some(189.);
            s.dragon_phase = Some(0);
            let mut policy = Endgame::default();
            for id in 0..10 { policy.shots.insert(id.to_string(), 1); }
            match case {
                "strafe" => s.dragon_phase = Some(1),
                "approach" => s.dragon_phase = Some(2),
                "landing" => s.dragon_phase = Some(3),
                "scarce" => s.inventory[4] = Some(Item::new("arrow", 160)),
                "worn" => s.inventory[3].as_mut().unwrap().max_damage = 10,
                "hurt" => s.hurt_time = 1,
                "hungry" => s.food = 15,
                "unseen" => { policy.shots.remove("9"); }
                "pending" => policy.wait_for_arrow = s.tick + 10,
                _ => {}
            }
            assert!(policy.volley(&s, &w, &plan).is_some(), "{case}");
            s.tick += 39;
            assert!(policy.volley(&s, &w, &plan).is_none());
            s.tick += 1;
            if case == "crystal" { s.entities.push(mob("end_crystal", 500)); }
            assert_eq!(policy.volley(&s, &w, &plan).is_some(),
                       matches!(case, "flight" | "strafe" | "approach"), "{case}");
        }
    }

    #[test]
    fn stocked_flyby_rechecks_visibility_at_order_expiry() {
        let w = GridWorld::flat();
        let mut s = player("the_end");
        let plan = hint("dragon").with("uuid", "159");
        let mut head = mob("ender_dragon", 159);
        head.pos = Vec3::new(15., 80., 0.);
        head.health = Some(24.5);
        s.entities.push(head);
        s.inventory
            .extend([Some(Item::new("bow", 1)), Some(Item::new("arrow", 136))]);
        let mut policy = Endgame::default();
        assert!(policy.volley(&s, &w, &plan).is_some());
        s.tick += 39;
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.tick += 1;
        s.entities[0].pos.y = 65.;
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.entities[0].pos.y = 80.;
        s.entities[0].health = None;
        assert!(policy.volley(&s, &w, &plan).is_some());
        s.tick += 40;
        assert!(policy.volley(&s, &w, &plan).is_none());
    }

    #[test]
    fn wide_return_can_begin_drawing_before_the_plateau_only_on_a_clear_inbound_lane() {
        let (mut s, mut w, plan) = surplus_perch();
        s.pos = Vec3::new(-1.1, 64., -11.5);
        s.dragon_phase = Some(0);
        let head = &mut s.entities[0];
        head.pos = Vec3::new(-16.3, 82.2, -37.4);
        head.health = Some(8.75);
        head.vel = Vec3::new(0.3, 0., 0.45);
        let mut policy = Endgame::default();
        assert!(policy.volley(&s, &w, &plan).is_none(), "no tracked health");
        policy.observe(&s, &w);
        let inbound = s.entities[0].vel;
        for v in [Vec3::ZERO, inbound.scale(-1.), inbound.scale(0.1), Vec3::new(0., -0.5, 0.5)] {
            s.entities[0].vel = v;
            assert!(policy.volley(&s, &w, &plan).is_none(), "{v:?}");
        }
        s.entities[0].vel = inbound;
        for phase in [1, 2, 3, 4, 8] {
            s.dragon_phase = Some(phase);
            assert!(policy.volley(&s, &w, &plan).is_none());
        }
        s.dragon_phase = Some(0);
        let mut fireball = mob("dragon_fireball", 650);
        fireball.pos = s.eye().add(Vec3::new(20., 0., 0.));
        fireball.vel = Vec3::new(-1., 0., 0.);
        s.entities.push(fireball);
        assert!(policy.volley(&s, &w, &plan).is_none());
        s.entities.pop();
        let release = BlockPos::new(-10, 82, -27);
        w.set(release, "obsidian");
        assert!(policy.volley(&s, &w, &plan).is_none());
        w.set(release, "air");
        let (tool, args) = policy.volley(&s, &w, &plan).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"), Some(2));
        s.tick += 40;
        assert!(policy.volley(&s, &w, &plan).is_none(), "extra pass cooldown");
    }

    #[test]
    fn low_circling_head_only_opens_an_extra_pass_after_a_damage_plateau() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(0.5,64.,0.5);
        w.set(s.feet().down(),"end_stone");
        s.inventory.extend([Some(Item::new("bow",1)),Some(Item::new("arrow",136))]);
        let mut head = mob("ender_dragon", 248);
        head.pos = Vec3::new(29.,73.,0.);
        head.width = 1.;
        head.height = 1.;
        head.hostile = true;
        head.health = Some(24.5);
        s.entities.push(head);
        let hint = hint("dragon").with("uuid","248");
        let mut policy = Endgame::default();
        policy.observe(&s,&w);
        s.tick += 599;
        policy.observe(&s,&w);
        assert!(policy.volley(&s,&w,&hint).is_none());
        s.tick += 1;
        let (tool, args) = policy.next(&s,&w,&hint).unwrap();
        assert_eq!(tool,"combat.start_entity");
        assert_eq!(args.s("uuid"),Some("248"));
        assert_eq!(args.i("seconds"),Some(2));
        s.tick += 40;
        assert!(policy.volley(&s,&w,&hint).is_none());
        s.entities[0].pos.y = 80.;
        assert!(policy.volley(&s,&w,&hint).is_some(), "ordinary shots still available");
        s.tick += 120;
        s.entities[0].pos = Vec3::new(42.,79.,0.);
        s.entities[0].vel = Vec3::new(0.5,0.,0.);
        assert!(policy.volley(&s,&w,&hint).is_none(), "leaves range during the draw");
        s.entities[0].vel = Vec3::new(-0.5,0.,0.);
        assert!(policy.volley(&s,&w,&hint).is_some());
        s.tick += 200;
        s.entities[0].health = Some(20.);
        policy.observe(&s,&w);
        assert!(policy.volley(&s,&w,&hint).is_none(), "observed progress resets the timer");
    }

    #[test]
    fn extra_pass_protects_the_perch_and_reserves_and_checks_the_predicted_lane() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(0.5,64.,0.5);
        s.inventory.extend([Some(Item::new("bow",1)),Some(Item::new("arrow",136))]);
        let mut head = mob("ender_dragon", 248);
        head.pos = Vec3::new(25.,73.,0.5);
        head.width = 1.;
        head.height = 1.;
        head.hostile = true;
        head.health = Some(24.5);
        s.entities.push(head);
        let plan = hint("dragon").with("uuid","248");
        let mut policy = Endgame::default();
        policy.observe(&s,&w);
        s.tick += 650;
        s.entities[0].vel = Vec3::new(-0.6,0.,0.);
        assert!(policy.volley(&s,&w,&plan).is_none(), "heading to the perch");
        s.entities[0].vel = Vec3::new(0.,0.,0.5);
        w.set(BlockPos::new(24,73,12),"obsidian");
        assert!(policy.volley(&s,&w,&plan).is_none(), "tower blocks the predicted lane");
        w.set(BlockPos::new(24,73,12),"air");
        s.inventory.last_mut().unwrap().as_mut().unwrap().count = 15;
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.inventory.last_mut().unwrap().as_mut().unwrap().count = 136;
        s.entities.push(mob("end_crystal",300));
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.entities.pop();
        s.damage_taken = 1.;
        assert!(policy.volley(&s,&w,&plan).is_none());
        s.damage_taken = 0.;
        assert!(policy.volley(&s,&w,&plan).is_some());
    }

    #[test]
    fn orbit_to_exit_requires_a_loaded_aperture_and_death_evidence() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(-5., 64., -18.);
        let mut policy = Endgame::default();
        let p = BlockPos::new(-1, 65, -1);
        w.set(p, "end_portal");
        assert!(policy.next(&s, &w, &hint("observe")).is_none());
        let mut dragon = mob("ender_dragon", 159);
        dragon.health = Some(24.5);
        s.entities.push(dragon);
        assert!(policy.next(&s, &w, &hint("done")).is_none());
        s.entities[0].alive = false;
        s.entities[0].health = Some(0.);
        policy.observe(&s, &w);
        s.entities.clear();
        for kind in ["observe", "done"] {
            let (tool, args) = policy.next(&s, &w, &hint(kind)).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("z"), Some(-1));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
        }
        w.set(p, "air");
        assert!(policy.next(&s, &w, &hint("done")).is_none());
    }

    #[test]
    fn maintain_a_bounded_inner_orbit_while_waiting_for_the_dragon() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        let mut policy = Endgame {
            sector: 10,
            ..Default::default()
        };
        s.pos = Vec3::new(6.6, 64., -4.6);
        for x in -16..=16 {
            for z in -16..=16 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        for _ in 0..300 {
            let (t, a) = policy.next(&s, &w, &hint("observe")).unwrap();
            assert_eq!(t, "baritone.goto");
            let p = BlockPos::new(a.i("x").unwrap() as i32, 64, a.i("z").unwrap() as i32);
            assert!(p.dist_sqr(s.feet()) >= 16);
            s.pos = Vec3::new(p.x as f64 + 0.5, 64., p.z as f64 + 0.5);
            assert!((11.0..13.0).contains(&s.pos.horizontal_length()));
        }
    }

    #[test]
    fn wide_dragon_clouds_interrupt_arrivals_without_reversing_an_escape() {
        let mut s=player("the_end");
        let mut w=GridWorld::flat();
        s.pos=Vec3::new(16.5,64.,0.5);
        for x in 0..=36 {
            for z in -12..=12 { w.set(BlockPos::new(x,63,z),"end_stone"); }
        }
        let policy=Endgame::default();
        let mut cloud=mob("area_effect_cloud",810);
        cloud.pos=Vec3::new(10.5,64.,0.5);
        cloud.width=14.;
        s.entities.push(cloud);
        assert!(policy.interrupt_for_breath(&s,BlockPos::new(14,64,0)));
        let (tool,args)=policy.breath_dodge(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.b("breathEscape"),Some(true));
        let q=BlockPos::new(args.i("x").unwrap() as i32,64,args.i("z").unwrap() as i32);
        assert!(q.x>=25);
        assert!(!policy.interrupt_for_breath(&s,q));
        s.entities[0].pos.y=75.;
        assert!(!policy.interrupt_for_breath(&s,BlockPos::new(14,64,0)));
        s.entities[0].pos.y=64.;
        s.dimension="minecraft:overworld".into();
        assert!(!policy.interrupt_for_breath(&s,BlockPos::new(14,64,0)));
    }

    #[test]
    fn an_incoming_fireball_does_not_preempt_a_clear_perpendicular_leg(){
        let mut s=player("the_end");
        s.pos=Vec3::new(8.5,64.,0.5);
        let mut ball=mob("dragon_fireball",21);
        ball.pos=s.eye().add(Vec3::new(17.,0.,0.));
        ball.vel=Vec3::new(-0.8,0.,0.);
        s.entities.push(ball);
        let policy=Endgame::default();
        assert!(policy.interrupt_for_breath(&s,BlockPos::new(11,64,0)));
        assert!(!policy.interrupt_for_breath(&s,BlockPos::new(8,64,9)));
        s.entities[0].vel.x=0.8;
        assert!(!policy.interrupt_for_breath(&s,BlockPos::new(11,64,0)));
    }

    #[test]
    fn incoming_fireball_interrupts_arrow_wait_outside_the_inner_ring() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.pos = Vec3::new(35.59, 64., -1.45);
        for x in 23..=47 {
            for z in -14..=11 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        let mut policy = Endgame {
            wait_for_arrow: 100,
            ..Default::default()
        };
        let mut fireball = mob("dragon_fireball", 72);
        fireball.pos = Vec3::new(30.04, 88.45, 7.83);
        fireball.vel = Vec3::new(0.17, -0.73, -0.29);
        s.entities.push(fireball);
        policy.observe(&s, &w);
        let plan = hint("observe");
        let (tool, args) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        let q = BlockPos::new(args.i("x").unwrap() as i32, 64, args.i("z").unwrap() as i32);
        assert!(q.dist_sqr(s.feet()) >= 49);
        assert!(
            q.bottom_center()
                .sub(s.pos)
                .dot(s.entities[0].vel.horizontal())
                .abs()
                < 0.5
        );
        s.entities[0].vel = s.entities[0].vel.scale(-1.);
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.entities[0].pos = Vec3::new(33.49, 73.81, 2.06);
        s.entities[0].vel = Vec3::ZERO;
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "baritone.goto");
        s.entities.clear();
        s.health = 15.;
        s.tick += 20;
        policy.observe(&s, &w);
        let (tool, args) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        s.pos = Vec3::new(args.f("x").unwrap() + 0.5, 64., args.f("z").unwrap() + 0.5);
        s.food = 17;
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "player.eat");
    }

    #[test]
    fn a_fireball_does_not_authorize_an_unreachable_escape_across_void() {
        let mut w = GridWorld::flat();
        w.ground = 0;
        let mut s = player("the_end");
        s.pos = Vec3::new(44.5, 64., 0.5);
        for x in [-8, 0, 8] {
            for z in [-8, 0, 8] {
                w.set(s.feet().offset(x, -1, z), "end_stone");
            }
        }
        let mut ball = mob("dragon_fireball", 42);
        ball.pos = s.pos.add(Vec3::new(0., 8., 0.));
        s.entities.push(ball);
        assert!(Endgame::default().breath_dodge(&s, &w).is_none());
    }

    #[test]
    fn move_after_damage_far_from_the_fountain_without_a_hurt_timer() {
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let mut s = player("the_end");
        s.pos = Vec3::new(-7.52, 65., -22.51);
        for x in -20..=3 {
            for z in -30..=-10 {
                w.set(BlockPos::new(x, 64, z), "end_stone");
            }
        }
        policy.observe(&s, &w);
        s.tick += 20;
        s.health = 14.;
        policy.observe(&s, &w);
        s.tick += 12;
        let (t, a) = policy.next(&s, &w, &hint("observe")).unwrap();
        assert_eq!(t, "baritone.goto");
        assert!(a.i("x").unwrap() > -3);
    }

    #[test]
    fn leave_the_breath_line_then_eat_before_another_attack() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        let mut policy = Endgame::default();
        s.pos = Vec3::new(2.5, 64., -11.5);
        s.entities.push(mob("ender_dragon", 1));
        s.health = 6.6;
        s.food = 17;
        for z in -23..=-18 {
            for x in -10..=15 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        let plan = hint("dragon").with("uuid", "1");
        let (t, a) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(t, "baritone.goto");
        assert!(a.i("x").unwrap() > 8);
        assert_eq!(a.b("allowPlace"), Some(false));
        s.pos = Vec3::new(11.5, 64., -20.5);
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "player.eat");
        s.food = 20;
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.tick += 400;
        assert!(policy.recover_in_arena(&s, &w).is_none());
    }

    #[test]
    fn perched_dragon_needs_a_verified_head_instead_of_the_root() {
        let mut s = player("the_end");
        s.entities = (288..=290).map(|i| mob("ender_dragon", i)).collect();
        s.entities[0].pos = Vec3::new(0.9, 65.84, 0.018);
        s.entities[1].pos = Vec3::new(4.64, 64.84, 5.33);
        s.entities[2].pos = Vec3::new(4.07, 64.84, 4.51);
        let (_, args) = Endgame::dragon_attack(&s, "288").unwrap();
        assert_eq!(args.s("uuid"), Some("289"));
        assert_eq!(args.i("seconds"), Some(6));
        s.entities[1].is_player = true;
        assert_eq!(
            Endgame::dragon_attack(&s, "288").unwrap().1.s("uuid"),
            Some("288")
        );
        s.entities[1].is_player = false;
        s.entities[2].pos.z = -4.;
        assert_eq!(
            Endgame::dragon_attack(&s, "288").unwrap().1.s("uuid"),
            Some("288")
        );
    }

    #[test]
    fn airborne_kill_does_not_rearm_the_bow_while_the_fountain_is_closed() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.inventory.push(Some(Item::new("bow", 1)));
        s.inventory.push(Some(Item::new("arrow", 192)));
        let mut crystal = mob("end_crystal", 11);
        crystal.pos = Vec3::new(37.5, 83., 0.5);
        let mut head = mob("ender_dragon", 234);
        head.health = Some(22.);
        s.entities = vec![head, crystal];
        let mut policy = Endgame::default();
        policy.observe(&s, &w);
        s.dragon_phase = Some(9);
        s.entities[0].health = Some(1.);
        let plan = hint("dragon").with("uuid", "234");
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
        assert!(!policy.witnessed_death);
        s.entities[0].health = Some(0.);
        s.entities[0].alive = false;
        assert_eq!(policy.next(&s, &w, &hint("observe")).unwrap().0, "game.get_state");
        assert!(policy.witnessed_death);
        s.entities.remove(0);
        s.dragon_phase = None;
        assert_eq!(policy.next(&s, &w, &hint("observe")).unwrap().0, "game.get_state");
        assert!(policy.shots.is_empty());
        w.set(s.feet().offset(1, 0, 0), "end_portal");
        assert_eq!(policy.next(&s, &w, &hint("observe")).unwrap().0, "walk");
    }

    #[test]
    fn portal_after_a_verified_death_flight_requires_matching_health_history() {
        let mut w = GridWorld::flat();
        for case in 0..4 {
            let mut s = player("the_end");
            let mut policy = Endgame::default();
            let mut e = mob("ender_dragon", 225);
            e.health = Some(1.);
            s.entities.push(e.clone());
            policy.observe(&s, &w);
            w.set(s.feet().offset(1, 0, 0), "end_portal");
            if case == 1 {
                s.entities.clear();
                policy.observe(&s, &w);
            }
            e.alive = false;
            e.health = if case == 2 { None } else { Some(0.) };
            if case == 3 {
                e.uuid = "new".into();
            }
            s.entities = vec![e];
            policy.observe(&s, &w);
            s.entities.clear();
            let action = policy.next(&s, &w, &hint("observe"));
            assert_eq!(
                action.map(|(tool, _)| tool).as_deref(),
                (case == 0).then_some("walk")
            );
        }
    }

    #[test]
    fn death_flight_can_follow_the_same_neck_after_the_head_unloads() {
        for case in ["neck", "different_id", "new_uuid", "unknown", "live_part", "gap"] {
            let mut s = player("the_end");
            let mut w = GridWorld::flat();
            let mut policy = Endgame::default();
            s.entities = (226..=233).map(|id| {
                let mut part = mob("ender_dragon", id);
                part.health = Some(1.);
                part
            }).collect();
            policy.observe(&s, &w);
            let mut neck = s.entities[1].clone();
            s.entities.clear();
            if case == "gap" {
                policy.observe(&s, &w);
            }
            neck.alive = false;
            neck.health = Some(0.);
            match case {
                "different_id" => neck.id = 777,
                "new_uuid" => neck.uuid = "replacement".into(),
                "unknown" => neck.health = None,
                "live_part" => s.entities.push(mob("ender_dragon", 229)),
                _ => {}
            }
            s.entities.push(neck);
            policy.observe(&s, &w);
            s.entities.clear();
            assert!(policy.next(&s, &w, &hint("observe")).is_none());
            w.set(s.feet().offset(1, 0, 0), "end_portal");
            let action = policy.next(&s, &w, &hint("observe"));
            assert_eq!(action.map(|step| step.0).as_deref(), (case == "neck").then_some("walk"), "{case}");
        }
    }

    #[test]
    fn recheck_dragon_during_landing_and_never_follow_it_over_the_void() {
        let mut s = player("the_end");
        s.entities = vec![mob("ender_dragon", 225)];
        s.entities[0].pos = Vec3::new(-4., 101., 1.);
        assert!(Endgame::dragon_attack(&s, "225").is_none());
        s.entities[0].pos = Vec3::new(65., 68., 1.);
        assert!(Endgame::dragon_attack(&s, "225").is_none());
        s.entities[0].pos = Vec3::new(3.2, 70.2, 0.);
        assert_eq!(
            Endgame::dragon_attack(&s, "225").unwrap().1.i("seconds"),
            Some(2)
        );
    }

    #[test]
    fn missing_dragon_does_not_send_the_bot_back_to_the_rim() {
        let mut s = player("the_end");
        s.pos = Vec3::new(83.5, 64., -4.5);
        let mut w = GridWorld::flat();
        for x in 60..=84 {
            for z in -10..=10 {
                w.set(BlockPos::new(x, 63, z), "end_stone");
            }
        }
        let (tool, args) = Endgame::default()
            .next(&s, &w, &hint("dragon").with("uuid", "288"))
            .unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!(args.i("x").unwrap() < 83);
    }

    #[test]
    fn crystals_need_verified_aim_then_draw_then_observation() {
        let w = GridWorld::flat();
        let mut s = player("the_end");
        let mut crystal = mob("end_crystal", 11);
        crystal.pos = Vec3::new(37.5, 83., 0.5);
        s.entities = vec![mob("ender_dragon", 2), crystal.clone()];
        s.inventory.push(Some(Item::new("bow", 1)));
        let order = hint("dragon").with("uuid", "2");
        let mut policy = Endgame::default();
        assert_eq!(
            policy.next(&s, &w, &order).unwrap().0,
            "combat.start_entity"
        );
        s.inventory.push(Some(Item::new("arrow", 12)));
        assert_eq!(
            policy.next(&s, &w, &order).unwrap().0,
            "inventory.ensure_hotbar"
        );
        s.selected = 2;
        let (t, a) = policy.next(&s, &w, &order).unwrap();
        assert_eq!(t, "player.look");
        s.yaw = a.f("yaw").unwrap() as f32;
        s.pitch = a.f("pitch").unwrap() as f32;
        assert!(s.pitch < crate::geom::look_angles(s.eye(), crystal.pos).1);
        for _ in 0..3 {
            let (t, a) = policy.next(&s, &w, &order).unwrap();
            assert_eq!(t, "player.use_item_for");
            assert_eq!(a.i("ticks"), Some(22));
            s.tick += 25;
            assert_eq!(policy.next(&s, &w, &order).unwrap().0, "game.get_state");
            s.tick += 30;
        }
        assert_eq!(
            policy.next(&s, &w, &order).unwrap().0,
            "combat.start_entity"
        );
    }

    #[test]
    fn crystal_shots_refuse_close_protected_and_occluded_targets() {
        let mut w = GridWorld::flat();
        let mut s = player("the_end");
        s.inventory.push(Some(Item::new("bow", 1)));
        s.inventory.push(Some(Item::new("arrow", 5)));
        let mut c = mob("end_crystal", 9);
        c.pos = Vec3::new(11., 65., 0.);
        s.entities.push(c);
        let mut policy = Endgame::default();
        assert!(policy.crystals(&s, &w).is_none());
        s.entities[0].pos = Vec3::new(31., 79., 0.5);
        let mut other = mob("player", 13);
        other.pos = s.entities[0].pos;
        other.is_player = true;
        s.entities.push(other);
        assert!(policy.crystals(&s, &w).is_none());
        s.entities.pop();
        assert!(policy.crystals(&s, &w).is_some());
        for y in 64..100 {
            w.set(BlockPos::new(10, y, 0), "iron_bars");
        }
        assert!(policy.crystals(&s, &w).is_none());
    }

    #[test]
    fn ranged_opportunities_require_an_isolated_reachable_target_and_expire() {
        let mut s = player("overworld");
        s.inventory.push(Some(Item::new("iron_sword", 1)));
        let mut w = GridWorld::flat();
        let mut p = Endgame::default();
        let plan = hint("scout").with("rangedSupply", true);
        let mut spider = mob("spider", 8);
        spider.pos = Vec3::new(6., 64., 0.);
        spider.height = 0.9;
        spider.hostile = true;
        s.entities.push(spider.clone());
        assert!(p.next(&s, &w, &hint("scout")).is_none());
        w.set(BlockPos::new(3, 63, 0), "lava");
        assert!(p.next(&s, &w, &plan).is_none());
        w.set(BlockPos::new(3, 63, 0), "stone");
        let mut other = spider.clone();
        other.uuid = "danger".into();
        s.entities.push(other);
        assert!(p.next(&s, &w, &plan).is_none());
        s.entities.pop();
        for i in 0..4 {
            s.entities[0].uuid = i.to_string();
            if i > 0 {
                // A vanished mob gets a short drop observation window.
                assert_eq!(p.next(&s, &w, &plan).unwrap().0, "game.get_state");
                s.tick += 16;
            }
            let (tool, args) = p.next(&s, &w, &plan).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some(i.to_string().as_str()));
            assert!(p.next(&s, &w, &plan).is_none());
        }
        s.entities[0].uuid = "fifth".into();
        s.tick += 16;
        assert!(p.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn collect_fresh_feathers_and_defer_skeleton_until_shielded() {
        let mut s = player("overworld");
        s.inventory.resize(41, None);
        s.inventory[2] = Some(Item::new("bow", 1));
        s.inventory[3] = Some(Item::new("iron_sword", 1));
        let w = GridWorld::flat();
        let mut p = Endgame::default();
        let plan = hint("scout").with("rangedSupply", true);
        let mut e = mob("chicken", 1);
        e.pos = Vec3::new(4., 64., 0.);
        e.width = 0.4;
        e.height = 0.3;
        s.entities.push(e);
        assert!(p.next(&s, &w, &plan).is_none());
        s.entities[0].height = 0.7;
        assert_eq!(p.next(&s, &w, &plan).unwrap().1.s("uuid"), Some("1"));
        let mut drop = mob("item", 2);
        drop.pos = s.entities[0].pos;
        s.entities = vec![drop];
        assert_eq!(p.next(&s, &w, &plan).unwrap().0, "baritone.goto");
        s.inventory[4] = Some(Item::new("feather", 1));
        s.entities[0].kind = "skeleton".into();
        s.entities[0].height = 1.95;
        assert!(p.next(&s, &w, &plan).is_none());
        s.inventory[40] = Some(Item::new("shield", 1));
        assert_eq!(p.next(&s, &w, &plan).unwrap().1.s("uuid"), Some("2"));
    }

    #[test]
    fn exact_targets_and_verified_exit() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        s.entities = vec![mob("player", 1), mob("blaze", 2), mob("enderman", 3)];
        s.entities[0].is_player = true;
        s.entities[1].pos = Vec3::new(4.5, 64., 0.5);
        s.entities[2].pos = Vec3::new(0.5, 64., 4.5);
        for (kind, id) in [("fortress", "2"), ("pearls", "3")] {
            let (tool, args) = policy.next(&s, &w, &hint(kind)).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some(id));
        }
        s.dimension = "the_end".into();
        s.entities.push(mob("ender_dragon", 4));
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "end_portal");
        let mut events = EventStore::new("test".into());
        let next = |s: &Snapshot, ev: &EventStore| {
            crate::progression::plan(s, &w, ev, &Json::obj())
                .get("next")
                .unwrap()
                .clone()
        };
        assert_eq!(
            policy.next(&s, &w, &next(&s, &events)).unwrap().1.s("uuid"),
            Some("4")
        );
        assert!(
            policy
                .next(&s, &w, &hint("dragon").with("uuid", "3"))
                .is_none()
        );
        s.entities.clear();
        assert!(policy.next(&s, &w, &next(&s, &events)).is_none());
        events.push(
            "target_defeated",
            10,
            Json::obj().with(
                "target",
                Json::obj().with("type", "ender_dragon").with("uuid", "4"),
            ),
        );
        assert_eq!(policy.next(&s, &w, &next(&s, &events)).unwrap().0, "walk");
    }

    fn checked_destination(a: &Json) -> BlockPos {
        for k in [
            "allowPlace",
            "allowBreak",
            "allowWater",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(a.b(k), Some(false), "{a}");
        }
        assert_eq!(a.i("maxFall"), Some(1));
        assert_eq!(a.b("avoidHostiles"), Some(true));
        BlockPos::new(
            a.i("x").unwrap() as i32,
            a.i("y").unwrap() as i32,
            a.i("z").unwrap() as i32,
        )
    }

    #[test]
    fn high_fortress_requires_real_stairs_not_just_a_nearby_floor() {
        let mut w = GridWorld::flat();
        let s = player("the_nether");
        let bridge = BlockPos::new(12, 73, 0);
        w.set(bridge.down(), "nether_bricks");
        assert!(nether_leg(&s, &w, bridge, false).is_none());
        for x in 1..=12 {
            for z in -1..=1 {
                for h in 0..x.min(9) {
                    let p = BlockPos::new(x, 64 + h, z);
                    if p != bridge.down() {
                        w.set(p, "netherrack")
                    }
                }
            }
        }
        let step = Endgame::default().next(&s, &w, &hint("fortress")).unwrap();
        assert_eq!(checked_destination(&step.1), bridge);
        let mut high = s.clone();
        high.pos = bridge.bottom_center();
        assert!(nether_leg(&high, &w, s.feet(), false).is_some());
    }

    #[test]
    fn lava_shelf_rejects_pursuit_drops_and_random_scouting() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        for x in -1i32..=1 {
            for z in -1i32..=1 {
                if x != 0 || z != 0 {
                    w.set(BlockPos::new(x, 63, z), "lava")
                }
            }
        }
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut blaze = mob("blaze", 7);
        blaze.pos = Vec3::new(6.5, 64., 0.5);
        s.entities.push(blaze);
        w.set(BlockPos::new(6, 63, 0), "nether_bricks");
        let mut policy = Endgame::default();
        assert_eq!(
            policy.next(&s, &w, &hint("fortress")).unwrap().0,
            "game.get_state"
        );
        assert!(policy.hunt.is_none());
        assert!(nether_leg(&s, &w, s.entities[0].pos.block(), false).is_none());
        s.in_lava = true;
        assert_eq!(
            policy.next(&s, &w, &hint("pearls")).unwrap().0,
            "game.get_state"
        );
    }

    #[test]
    fn returning_with_materials_retraces_a_detour_while_the_portal_is_unloaded() {
        let mut s = player("the_nether");
        s.inventory[0] = Some(Item::new("ender_pearl", 14));
        s.inventory.push(Some(Item::new("blaze_rod", 7)));
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let portal = BlockPos::new(25, 64, 0);
        for y in 0..3 {
            w.set(portal.offset(0, y, 0), "nether_portal")
        }
        s.pos = portal.up().bottom_center();
        policy.observe(&s, &w);
        assert_eq!(policy.return_portal, Some(portal));
        // Trace an L around the chasm. The first return leg must head
        // north along the safe side even though this moves away from home.
        for (x, z) in [
            (22, 0),
            (22, -4),
            (22, -8),
            (22, -12),
            (17, -12),
            (12, -12),
            (7, -12),
            (2, -12),
            (2, -8),
            (2, -4),
            (2, 0),
        ] {
            s.pos = BlockPos::new(x, 64, z).bottom_center();
            s.tick += 15;
            policy.observe(&s, &w);
        }
        for z in -9..=25 {
            w.set(BlockPos::new(5, 63, z), "lava")
        }
        w.limit = 15;
        let events = crate::agent::EventStore::new("nether".into());
        let plan = crate::progression::plan(&s, &w, &events, &Json::obj().with("goal", "dragon"));
        let next = plan.get("next").unwrap();
        assert_eq!(next.s("kind"), Some("return"));
        let first = checked_destination(&policy.next(&s, &w, next).unwrap().1);
        assert!(first.z < -9 && first.x < 5, "{first:?}");
        s.pos = first.bottom_center();
        w.limit = 40;
        for _ in 0..5 {
            let step = policy.next(&s, &w, next).unwrap();
            if step.0 == "game.get_state" {
                break;
            }
            s.pos = checked_destination(&step.1).bottom_center();
        }
        assert_eq!(s.feet(), portal);
        assert_eq!(policy.next(&s, &w, next).unwrap().0, "game.get_state");
    }

    #[test]
    fn thin_wall_does_not_erase_the_only_return_detour() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let portal = BlockPos::new(30, 64, 0);
        w.set(portal, "nether_portal");
        w.set(portal.up(), "nether_portal");
        s.pos = portal.bottom_center();
        policy.observe(&s, &w);
        for z in -30..=19 {
            for y in 64..=67 {
                w.set(BlockPos::new(1, y, z), "netherrack");
            }
        }
        // The far side of the return bend is just two blocks from the
        // outbound trail, but the only crossing is twenty blocks away.
        let mut outbound = (0..=6).rev().map(|i| (2 + i * 4, 0)).collect::<Vec<_>>();
        outbound.extend((1..=6).map(|i| (2, i * 4)));
        outbound.push((-2, 24));
        outbound.extend((2..=5).rev().map(|i| (0, i * 4)));
        outbound.push((0, 0));
        for (x, z) in outbound {
            s.pos = BlockPos::new(x, 64, z).bottom_center();
            s.tick += 20;
            policy.observe(&s, &w);
        }
        assert!(policy.trail.iter().any(|p| p.z == 24));
        w.limit = 26;
        // Replanning between two recorded stands must not mistake the
        // other side of the wall for the current side on the way back.
        s.pos = BlockPos::new(0, 64, 4).bottom_center();
        let first = checked_destination(&policy.next(&s, &w, &hint("return")).unwrap().1);
        assert!(first.z > 4 && first.x <= 0, "{first:?}");
        assert!(policy.trail.iter().any(|p| p.z == 24));
        s.pos = first.bottom_center();
        w.limit = 48;
        for _ in 0..8 {
            let step = policy.next(&s, &w, &hint("return")).unwrap();
            if step.0 == "game.get_state" {
                break;
            }
            s.pos = checked_destination(&step.1).bottom_center();
        }
        assert_eq!(s.feet(), portal);
    }

    #[test]
    fn distant_visible_mob_is_approached_then_rechecked_before_attacking() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut e = mob("enderman", 25);
        e.pos = Vec3::new(17.5, 64., 0.5);
        e.height = 2.9;
        s.entities.push(e);
        let mut p = Endgame::default();
        let step = p.next(&s, &w, &hint("pearls")).unwrap();
        s.pos = checked_destination(&step.1).bottom_center();
        w.set(BlockPos::new(15, 64, 0), "lava");
        assert_ne!(
            p.next(&s, &w, &hint("pearls")).unwrap().0,
            "combat.start_entity"
        );
        w.set(BlockPos::new(15, 64, 0), "air");
        assert_eq!(
            p.next(&s, &w, &hint("pearls")).unwrap().1.s("uuid"),
            Some("25")
        );
    }

    #[test]
    fn portal_must_still_exist() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        let p = s.feet().offset(1, 0, 0);
        let plan = hint("enter_portal").with("observedAt", p.arr());
        let mut policy = Endgame::default();
        assert!(policy.next(&s, &w, &plan).is_none());
        w.set(p, "nether_portal");
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "walk");
        s.dimension = "the_nether".into();
        policy.next(&s, &w, &hint("fortress"));
        s.pos.x = 50.;
        for _ in 0..3 {
            let (tool, a) = policy.next(&s, &w, &hint("return")).unwrap();
            assert_eq!(tool, "baritone.goto");
            let to = checked_destination(&a);
            assert!(to.x < s.feet().x && s.feet().x - to.x <= 18);
            s.pos = to.bottom_center();
        }
        assert_eq!(s.feet(), p);
        assert_eq!(
            policy.next(&s, &w, &hint("return")).unwrap().0,
            "game.get_state"
        );
        w.set(p, "air");
        assert_eq!(
            policy.next(&s, &w, &hint("return")).unwrap().0,
            "game.get_state"
        );
        assert!(policy.return_portal.is_none());
    }

    #[test]
    fn retreat_after_two_eyes_returns_to_a_witnessed_perch_and_recounts() {
        let mut s = player("overworld");
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        let mut w = GridWorld::flat();
        w.ground = 64;
        let center = BlockPos::new(4, 63, -6);
        let perch = center.offset(-1, 1, -3);
        s.pos = perch.bottom_center();
        for i in -1..=1 {
            for (x, z, facing) in [
                (i, -2, "south"),
                (i, 2, "north"),
                (-2, i, "east"),
                (2, i, "west"),
            ] {
                w.set(
                    center.offset(x, 0, z),
                    &format!("minecraft:end_portal_frame[facing={facing},eye=false]"),
                );
            }
            for j in -1..=1 {
                w.set(center.offset(i, 0, j), "lava");
            }
        }
        let mut policy = sight_policy(&s);
        let plan = |s: &Snapshot, w: &GridWorld, policy: &Endgame| {
            let mut args = Json::obj().with("goal", "dragon").with("sightLimitedStronghold", true);
            policy.frame_hint(s, &mut args);
            crate::progression::plan(s, w, &crate::agent::EventStore::new("qa".into()), &args)
                .get("next").unwrap().clone()
        };
        let first = plan(&s, &w, &policy);
        assert_eq!(first.s("kind"), Some("activate_portal"), "{first}");
        assert_eq!(policy.next(&s, &w, &first).unwrap().0, "world.use_block");
        for i in [-1, 0] {
            w.set(center.offset(i, 0, -2), "minecraft:end_portal_frame[facing=south,eye=true]");
        }
        s.inventory[0] = Some(Item::new("ender_eye", 10));
        s.pos = perch.offset(0, -3, -9).bottom_center();
        // Three stair treads and a straight corridor leading back up.
        for dz in 1..=10 {
            for dy in 1..=dz.min(3) {
                w.set(perch.offset(0, -dy, -dz), "air");
            }
        }
        let back = plan(&s, &w, &policy);
        assert_eq!(back.s("kind"), Some("return_frames"), "{back}");
        let (tool, args) = policy.next(&s, &w, &back).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(checked_destination(&args), perch);
        s.pos = perch.bottom_center();
        let again = plan(&s, &w, &policy);
        assert_eq!(again.s("kind"), Some("activate_portal"), "{again}");
        assert_eq!(again.get("emptySockets").unwrap().as_array().unwrap().len(), 10);
        assert_eq!(policy.next(&s, &w, &again).unwrap().0, "world.use_block");
    }

    #[test]
    fn portal_retreat_never_uses_a_blocked_or_stale_perch() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        w.ground = 64;
        let perch = s.feet().offset(0, 0, 9);
        let mut policy = sight_policy(&s);
        policy.frame_return = Some(FrameView { perch, retreat: Vec::new(), seen: 0, retry_at: 0, attempts: 0 });
        w.set(perch, "lava");
        for _ in 0..5 {
            assert_eq!(policy.revisit_frames(&s, &w).0, "game.get_state");
        }
        assert_eq!(policy.frame_return.as_ref().unwrap().attempts, 1);
        s.tick = 1201;
        w.set(perch, "air");
        let mut args = Json::obj().with("goal", "dragon");
        policy.frame_hint(&s, &mut args);
        assert_eq!(args.b("returnFrames"), Some(false));
        assert_eq!(policy.revisit_frames(&s, &w).0, "game.get_state");
        s.dead = true;
        policy.observe(&s, &w);
        assert!(policy.frame_return.is_none());
    }

    #[test]
    fn partial_view_repositions_before_eye_use_then_enters_only_a_live_portal() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 63., 0.5);
        let mut w = GridWorld::flat();
        w.ground = 63;
        let c = BlockPos::new(4, 64, 0);
        w.set(BlockPos::new(1, 63, 0), "stone_bricks");
        for i in -1..=1 {
            for (x, z, facing) in [
                (i, -2, "south"),
                (i, 2, "north"),
                (-2, i, "east"),
                (2, i, "west"),
            ] {
                let p = c.offset(x, 0, z);
                w.set(p.down(), "stone_bricks");
                let eye = x != 2 || z != 0;
                w.set(
                    p,
                    &format!("minecraft:end_portal_frame[facing={facing},eye={eye}]"),
                );
            }
            for j in -1..=1 {
                w.set(c.offset(i, -1, j), "lava");
            }
        }
        let planner = |s: &Snapshot, w: &GridWorld| {
            crate::progression::plan(
                s,
                w,
                &crate::agent::EventStore::new("qa".into()),
                &Json::obj()
                    .with("goal", "dragon")
                    .with("sightLimitedStronghold", true),
            )
            .get("next")
            .unwrap()
            .clone()
        };
        let mut policy = sight_policy(&s);
        let inspect = planner(&s, &w);
        assert_eq!(inspect.s("kind"), Some("inspect_frames"), "{inspect}");
        let (tool, args) = policy.next(&s, &w, &inspect).unwrap();
        assert_eq!(tool, "baritone.goto");
        let perch = checked_destination(&args);
        assert_eq!(perch.y, 65);
        s.pos = perch.bottom_center();
        let fill = planner(&s, &w);
        assert_eq!(fill.s("kind"), Some("activate_portal"), "{fill}");
        let (tool, args) = policy.next(&s, &w, &fill).unwrap();
        assert_eq!(tool, "world.use_block");
        assert_eq!(args.i("x"), Some(6));
        w.set(c.offset(2, 0, 0), "end_portal_frame[facing=west,eye=true]");
        assert!(policy.next(&s, &w, &fill).is_none());
        let waiting = planner(&s, &w);
        assert_eq!(policy.next(&s, &w, &waiting).unwrap().0, "game.get_state");
        for x in -1..=1 {
            for z in -1..=1 {
                w.set(c.offset(x, 0, z), "end_portal");
            }
        }
        let enter = planner(&s, &w);
        assert_eq!(enter.s("kind"), Some("enter_end"));
        let (tool, args) = policy.next(&s, &w, &enter).unwrap();
        assert_eq!(tool, "walk");
        assert_eq!(args.b("enterEnd"), Some(true));
        assert_eq!(args.i("x"), Some(3));
        assert_eq!(args.i("y"), Some(64));
        w.set(position(enter.get("observedAt").unwrap()).unwrap(), "air");
        assert!(policy.next(&s, &w, &enter).is_none());
    }

    #[test]
    fn portal_overlap_above_contact_shape_needs_one_last_inward_step() {
        let mut s = player("overworld");
        let p = BlockPos::new(-9, -20, -7);
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut w = GridWorld::flat();
            w.ground = p.y;
            let rim = p.offset(dx, 0, dz);
            w.set(rim, "end_portal_frame[eye=true]");
            w.set(p, "end_portal");
            w.set(p.down(), "lava");
            for h in [0.8125, 1.] {
                s.pos = p.bottom_center().add(Vec3::new(
                    0.385 * dx as f64 + 0.286 * dz as f64,
                    h,
                    0.385 * dz as f64 - 0.286 * dx as f64,
                ));
                let (tool, args) = portal_entry(&s, &w, p, true).unwrap();
                assert_eq!(tool, "walk");
                assert_eq!(args.b("enterEnd"), Some(true));
                assert_eq!(args.i("x"), Some(p.x as i64));
                assert_eq!(args.i("z"), Some(p.z as i64));
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
            }
            s.pos.y = p.y as f64 + 0.75;
            assert_eq!(portal_entry(&s, &w, p, true).unwrap().0, "game.get_state");
            s.pos.y = p.y as f64 + 0.8125;
            s.on_ground = false;
            assert!(!portal_overhang(&s, &w, p));
            s.on_ground = true;
            w.set(rim, "air");
            assert!(!portal_overhang(&s, &w, p));
            w.set(rim, "end_portal_frame[eye=true]");
            w.set(p.up().up(), "stone");
            assert!(!portal_overhang(&s, &w, p));
            w.set(p, "air");
            assert!(portal_entry(&s, &w, p, true).is_none());
        }
    }

    #[test]
    fn portal_stages_on_solid_rim_and_rechecks_headroom() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut w = GridWorld::flat();
        let p = BlockPos::new(4, 64, 0);
        let rim = p.offset(-1, 0, 0);
        w.set(p, "end_portal");
        w.set(p.down(), "lava");
        w.set(rim, "end_portal_frame[eye=true,facing=east]");
        let (tool, args) = portal_entry(&s, &w, p, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(checked_destination(&args), rim.up());
        s.pos = rim.bottom_center().add(Vec3::new(0., 0.8125, 0.));
        assert_eq!(portal_entry(&s, &w, p, true).unwrap().0, "walk");
        w.set(p.up(), "stone");
        assert!(portal_entry(&s, &w, p, true).is_none());
        w.set(p.up(), "air");
        s.pos = p.bottom_center();
        assert_eq!(portal_entry(&s, &w, p, true).unwrap().0, "game.get_state");
    }

    #[test]
    fn unresolved_socket_aim_repositions_only_after_repeated_unchanged_observations() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        s.pos = s.feet().bottom_center();
        s.inventory[0] = Some(Item::new("ender_eye", 2));
        let f = s.feet();
        let mut policy = Endgame::default();
        let p = f.offset(2, 0, 0);
        let q = f.offset(2, 0, 1);
        for target in [p, q] {
            w.set(target, "minecraft:end_portal_frame[eye=false,facing=west]");
        }
        let plan = hint("activate_portal").with("emptySockets", vec![p.arr(), q.arr()]);
        for tick in [0, 4, 8, 12, 16, 20] {
            s.tick = tick;
            let (tool, args) = policy.next(&s, &w, &plan).unwrap();
            assert_eq!(tool, "world.use_block");
            assert_eq!(args.i("z"), Some(if tick < 12 { 0 } else { 1 }));
        }
        s.tick = 24;
        let (tool, args) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        let new = checked_destination(&args);
        assert_ne!(new, f);
        s.pos = new.bottom_center();
        s.tick += 20;
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "world.use_block");
        w.set(q, "minecraft:end_portal_frame[eye=true,facing=west]");
        assert!(policy.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn verified_side_pick_wins_over_an_unconfirmed_top_aim() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        s.pos = s.feet().bottom_center();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "minecraft:end_portal_frame[eye=false,facing=west]");
        assert_eq!(socket_args(&s, &w, p).unwrap().s("face"), Some("up"));
        for (target, expected) in [(p, "west"), (p.up(), "up")] {
            s.crosshair = Some(crate::snapshot::Crosshair::Block {
                pos: target,
                face: [-1, 0, 0],
            });
            let args = socket_args(&s, &w, p).unwrap();
            assert_eq!(args.s("face"), Some(expected));
            let (_, c) = crate::utility::command("world.use_block", &args, &s, &w).unwrap();
            assert_eq!(c.use_click, target == p);
        }
    }

    #[test]
    fn long_portal_retreat_requires_dry_witnesses_and_rechecks_the_join() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        let perch = s.feet();
        let mut policy = sight_policy(&s);
        policy.frame_return = Some(FrameView {
            perch, retreat: Vec::new(), seen: 0, retry_at: 0, attempts: 0,
        });
        let mut args = Json::obj().with("goal", "dragon");
        s.pos = perch.offset(36, 0, 0).bottom_center();
        policy.observe(&s, &w);
        policy.frame_hint(&s, &mut args);
        assert_eq!(args.b("returnFrames"), Some(false));
        for i in 1..=36 {
            s.tick += 4;
            s.pos = perch.offset(i, 0, 0).bottom_center();
            policy.observe(&s, &w);
        }
        policy.frame_hint(&s, &mut args);
        assert_eq!(args.b("returnFrames"), Some(true));
        let (tool, route) = policy.revisit_frames(&s, &w);
        assert_eq!(tool, "baritone.goto");
        assert_eq!(checked_destination(&route), perch.offset(24, 0, 0));
        assert_eq!(route.b("allowBreak"), Some(false));
        for i in 21..=33 {
            w.set(perch.offset(i, 0, 0), "lava");
        }
        s.tick += 21;
        assert_eq!(policy.revisit_frames(&s, &w).0, "game.get_state");
        s.tick = 1201;
        policy.frame_hint(&s, &mut args);
        assert_eq!(args.b("returnFrames"), Some(false));
    }

    #[test]
    fn socket_approach_checks_use_reach_and_rejects_changed_plan() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut w = GridWorld::flat();
        let p = BlockPos::new(8, 64, 0);
        let q = p.offset(0, 0, 1);
        for target in [p, q] {
            w.set(target, "end_portal_frame[eye=false,facing=west]");
        }
        let plan = hint("activate_portal")
            .with("emptySockets", vec![p.arr(), q.arr()])
            .with("sightLimitedStronghold", true);
        let (tool, args) = fill(&s, &w, &plan, &mut SocketWatch::default()).unwrap();
        assert_eq!(tool, "baritone.goto");
        s.pos = checked_destination(&args).bottom_center();
        assert_eq!(fill(&s, &w, &plan, &mut SocketWatch::default()).unwrap().0, "world.use_block");
        w.set(q, "stone");
        assert!(fill(&s, &w, &plan, &mut SocketWatch::default()).is_none());
    }

    #[test]
    fn only_use_empty_socket_after_selecting_eye() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        let p = s.feet().offset(2, 0, 0);
        let plan = hint("activate_portal").with("emptySockets", vec![p.arr()]);
        let mut policy = Endgame::default();
        w.set(p, "minecraft:end_portal_frame[eye=false,facing=west]");
        s.selected = 1;
        assert_eq!(
            policy.next(&s, &w, &plan).unwrap().0,
            "inventory.ensure_hotbar"
        );
        s.selected = 0;
        let (tool, args) = policy.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "world.use_block");
        assert_eq!(args.s("face"), Some("west"));
        w.set(p, "minecraft:end_portal_frame[eye=true,facing=west]");
        assert!(policy.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn eye_pickup_ignores_old_ambiguous_and_unsafe_drops() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let mut item = mob("item", 8);
        item.pos = Vec3::new(10.5, 64.1, 0.5);
        let last = Vec3::new(11., 71., 0.5);
        s.entities.push(item.clone());
        assert_eq!(
            policy.locate(&s, &w, &hint("locate")).unwrap().0,
            "player.use_item"
        );
        assert!(policy.eye_pickup(&s, &w, last).is_none());
        item.id = 9;
        s.entities.push(item.clone());
        let (tool, args) = policy.eye_pickup(&s, &w, last).unwrap();
        assert_eq!(tool, "baritone.goto");
        for key in [
            "allowBreak",
            "allowPlace",
            "allowWater",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(args.b(key), Some(false));
        }
        assert_eq!(args.i("maxFall"), Some(1));
        item.id = 10;
        s.entities.push(item);
        assert!(policy.eye_pickup(&s, &w, last).is_none());
        s.entities.pop();
        w.set(BlockPos::new(10, 63, 1), "minecraft:lava");
        assert!(policy.eye_pickup(&s, &w, last).is_none());
        w.set(BlockPos::new(10, 63, 1), "minecraft:stone");
        for z in -5..=5 {
            w.set(BlockPos::new(5, 63, z), "minecraft:water");
        }
        assert!(policy.eye_pickup(&s, &w, last).is_none());
        // Even a visible landing below the canopy is not worth an
        // eight-block descent to recover an unconfirmed stack.
        w = GridWorld::flat();
        w.ground = 56;
        w.set(s.feet().down(), "minecraft:stone");
        s.entities[1].pos.y = 56.1;
        assert!(
            policy
                .eye_pickup(&s, &w, Vec3::new(11., 65., 0.5))
                .is_none()
        );
    }

    #[test]
    fn persistent_crosshair_repositions_and_never_spends_the_frame_reserve() {
        let mut s = player("overworld");
        let w = GridWorld::flat();
        let mut policy = Endgame {
            survey: Survey::with_test_ray(s.pos),
            destination: Some(Vec3::new(48., 64., 112.)),
            ..Default::default()
        };
        s.pos = Vec3::new(0.5, 64., 54.5);
        s.crosshair = Some(crate::snapshot::Crosshair::Entity { id: 9 });
        for pitch in [-65, -90] {
            let (tool, args) = policy.locate(&s, &w, &hint("locate")).unwrap();
            assert_eq!(tool, "player.look");
            assert_eq!(args.i("pitch"), Some(pitch));
        }
        let (tool, args) = policy.locate(&s, &w, &hint("locate")).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(policy.flight.is_none());
        s.pos = BlockPos::new(args.i("x").unwrap() as i32, 64, args.i("z").unwrap() as i32)
            .bottom_center();
        s.crosshair = None;
        s.inventory[0].as_mut().unwrap().count = 12;
        assert!(policy.locate(&s, &w, &hint("locate")).is_none());
        s.inventory[0].as_mut().unwrap().count = 13;
        assert_eq!(
            policy.locate(&s, &w, &hint("locate")).unwrap().0,
            "player.use_item"
        );
    }

    #[test]
    fn throws_once_per_bearing_even_when_plan_changes() {
        let mut s = player("overworld");
        let w = GridWorld::flat();
        let mut policy = Endgame::default();
        let target = Vec3::new(400., 64., 0.);
        let mut plan = hint("locate");
        for id in 1..=2 {
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "player.use_item");
            s.inventory[0].as_mut().unwrap().count -= 1;
            plan = hint("pearls");
            s.tick += 2;
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
            let mut e = mob("eye_of_ender", id);
            let dir = target.sub(s.pos).normalize();
            for n in 0..=20 {
                e.pos = s.pos.add(dir.scale(n as f64 * 0.5)).add(Vec3::new(
                    0.,
                    1. + n as f64 * 0.25,
                    0.,
                ));
                s.entities = vec![e.clone()];
                s.tick += 2;
                policy.observe(&s, &w);
            }
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
            s.entities.clear();
            s.tick += 45;
            let (tool, args) = policy.next(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            s.pos = Vec3::new(args.f("x").unwrap(), 64., args.f("z").unwrap());
            let report = policy.stronghold_report();
            assert_eq!(report.i("readings"), Some(id as i64));
            if id == 1 {
                assert_eq!(report.get("target"), Some(&Json::Null));
                assert_eq!(report.get("uncertainty"), Some(&Json::Null));
            } else {
                assert_eq!(report.get("target"), Some(&Json::from(vec![400., 0.])));
                assert!(report.f("uncertainty").unwrap() < 1.);
            }
        }
        assert!(policy.triangulated);
        assert!(policy.destination.unwrap().distance(target) < 0.001);
    }

    #[test]
    fn return_uses_the_other_live_column_when_one_side_is_burning() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let p = s.feet();
        let q = p.offset(1,0,0);
        for at in [p,q] {
            w.set(at.down(),"obsidian");
            for y in 0..3 { w.set(at.offset(0,y,0),"nether_portal"); }
        }
        let mut policy = Endgame::default();
        policy.observe(&s,&w);
        w.set(p.offset(-1,0,0),"fire");
        s.pos = q.offset(0,0,5).bottom_center();
        assert!(nether_leg(&s,&w,p,true).is_none());
        let step = policy.next(&s,&w,&hint("return")).unwrap();
        assert_eq!(checked_destination(&step.1),q);
        assert_eq!(policy.return_portal,Some(p));
        w.set(q.offset(1,0,0),"lava");
        assert!(nether_leg(&s,&w,q,true).is_none());
    }

    #[test]
    fn delayed_nether_load_keeps_the_arrival_gate_and_initial_trail() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let original = s.feet().offset(1,0,0);
        policy.observe(&s,&w);
        assert!(policy.return_portal.is_none());
        s.tick += 10;
        s.pos.x += 4.;
        policy.observe(&s,&w);
        assert!(policy.return_portal.is_none());
        assert_eq!(policy.trail.back(),Some(&s.feet()));
        s.tick += 10;
        s.pos.x += 4.;
        let unrelated = s.feet().offset(0,0,2);
        for p in [original,unrelated] {
            for dy in 0..3 { w.set(p.offset(0,dy,0),"nether_portal"); }
        }
        policy.observe(&s,&w);
        assert_eq!(policy.return_portal,Some(original));
        let step = policy.next(&s,&w,&hint("return")).unwrap();
        assert_eq!(checked_destination(&step.1),original);
    }

    #[test]
    fn actual_portal_contact_overrides_the_scan_cooldown() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        policy.observe(&s,&w);
        s.tick += 1;
        let gate = s.feet().offset(1,0,0);
        w.set(gate,"nether_portal");
        w.set(gate.up(),"nether_portal");
        s.pos = gate.up().bottom_center();
        policy.observe(&s,&w);
        assert_eq!(policy.return_portal,Some(gate));
    }

    #[test]
    fn return_portal_remembered_during_other_missions_when_chunk_unloads() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        let portal = BlockPos::new(29, 64, 0);
        w.set(portal, "nether_portal");
        s.pos = portal.bottom_center();
        policy.observe(&s, &w);
        s.pos = Vec3::new(0.5, 64., 0.5);
        w.limit = 18;
        let (tool, args) = policy.next(&s, &w, &hint("return")).unwrap();
        assert_eq!(tool, "baritone.goto");
        let leg = checked_destination(&args);
        assert!((1..w.limit).contains(&leg.x));
        assert_eq!(policy.return_portal, Some(portal));
        s.pos = leg.bottom_center();
        w.limit = 40;
        assert_eq!(
            checked_destination(&policy.next(&s, &w, &hint("return")).unwrap().1),
            portal
        );
        w.set(portal, "air");
        assert_eq!(
            policy.next(&s, &w, &hint("return")).unwrap().0,
            "game.get_state"
        );
        assert!(policy.return_portal.is_none());
    }

    #[test]
    fn pursue_fresh_drops_at_last_seen_mob_in_both_hunts() {
        for (action, kind) in [("fortress", "blaze"), ("pearls", "enderman")] {
            let mut s = player("the_nether");
            let mut w = GridWorld::flat();
            let mut policy = Endgame::default();
            let mut enemy = mob(kind, 1);
            enemy.pos = Vec3::new(3., 64., 0.);
            let mut stale = mob("item", 2);
            stale.pos = Vec3::new(12., 64., 0.);
            s.entities = vec![enemy, stale];
            let next = hint(action);
            let attack = policy.next(&s, &w, &next).unwrap();
            assert_eq!(attack.1.i("seconds"), Some(24));
            s.tick = 200;
            s.entities[0].pos = Vec3::new(12., 65., 0.);
            policy.observe(&s, &w);
            s.entities.remove(0);
            s.tick += 2;
            assert_eq!(policy.next(&s, &w, &next).unwrap().0, "game.get_state");
            let mut loot = mob("item", 3);
            loot.pos = Vec3::new(13.5, 64., 0.);
            w.set(loot.pos.block(), "lava");
            s.entities.push(loot);
            assert_eq!(policy.next(&s, &w, &next).unwrap().0, "game.get_state");
            w.set(s.entities[1].pos.block(), "air");
            let (tool, args) = policy.next(&s, &w, &next).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("x"), Some(13));
            assert_eq!(args.b("allowBreak"), Some(false));
            s.inventory.push(Some(Item::new(ingredient(kind), 1)));
            let resumed = policy.next(&s, &w, &next).unwrap();
            assert_eq!(resumed.0, "baritone.goto");
            assert_ne!(checked_destination(&resumed.1), s.entities[1].pos.block());
            assert!(policy.hunt.is_none());
        }
    }

    #[test]
    fn timed_out_hunt_skips_target_and_prefers_other_live_mob() {
        let mut s = player("the_nether");
        let w = GridWorld::flat();
        let mut policy = Endgame::default();
        s.entities = vec![mob("blaze", 1), mob("blaze", 2), mob("blaze", 3)];
        for (i, e) in s.entities.iter_mut().enumerate() {
            e.pos = Vec3::new(i as f64, 64., 0.);
        }
        s.entities[0].custom_named = true;
        let plan = hint("fortress");
        assert_eq!(policy.next(&s, &w, &plan).unwrap().1.s("uuid"), Some("2"));
        s.tick += 480;
        policy.observe(&s, &w);
        assert_eq!(policy.next(&s, &w, &plan).unwrap().1.s("uuid"), Some("3"));
    }

    #[test]
    fn material_hunt_uses_dry_cues_and_does_not_stick_to_a_single_site() {
        let s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        for (x, id) in [
            (6, "nether_bricks"),
            (12, "nether_bricks"),
            (18, "nether_bricks"),
            (-6, "warped_nylium"),
        ] {
            w.set(BlockPos::new(x, 63, 0), id);
        }
        w.set(BlockPos::new(6, 64, 0), "fire");
        for (kind, x) in [("fortress", 12), ("fortress", 18), ("pearls", -6)] {
            let route = policy.next(&s, &w, &hint(kind)).unwrap();
            assert_eq!(route.0, "baritone.goto");
            assert_eq!(route.1.i("x"), Some(x));
            assert_eq!(route.1.b("allowPlace"), Some(false));
        }
        let (tool, a) = policy.next(&s, &w, &hint("fortress")).unwrap();
        assert_eq!(tool, "baritone.goto");
        let p = checked_destination(&a);
        assert!(
            [6, 12, 18, -6]
                .into_iter()
                .all(|x| p.dist_sqr(BlockPos::new(x, 64, 0)) > 4)
        );
    }

    #[test]
    fn triangulation_surveys_actual_corridor_floor_before_descending() {
        let mut s = player("overworld");
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        let mut w = GridWorld::flat();
        let target = BlockPos::new(3, 39, 0);
        w.set(target.down(), "mossy_stone_bricks");
        w.set(target, "air");
        w.set(target.up(), "air");
        for dig in [true, false] {
            let mut policy = Endgame {
                destination: Some(s.pos),
                triangulated: true,
                ..Default::default()
            };
            let plan = hint("locate").with("allowBreak", dig);
            let mut found = false;
            for _ in 0..5 {
                let (tool, args) = policy.next(&s, &w, &plan).unwrap();
                if tool == "game.get_state" {
                    continue;
                }
                assert_eq!(tool, "baritone.goto");
                assert_eq!(args.i("y"), Some(63));
                assert_eq!(args.i("x"), Some(1));
                assert_eq!(args.b("allowBreak"), Some(true));
                assert_eq!(args.b("allowPlace"), Some(false));
                assert_eq!(policy.room_target, Some(target));
                found = true;
                break;
            }
            assert_eq!(found, dig);
        }
    }

    #[test]
    fn shifted_sweep_finds_a_narrow_open_corridor_without_edits() {
        let s = player("overworld");
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(7, 63, 0), "cracked_stone_bricks");
        let mut policy = Endgame {
            destination: Some(s.pos),
            triangulated: true,
            ..Default::default()
        };
        for _ in 0..24 {
            let (tool, args) = policy.next(&s, &w, &hint("locate")).unwrap();
            if tool == "baritone.goto" {
                assert_eq!(args.i("x"), Some(7));
                assert_eq!(args.b("allowBreak"), Some(false));
                assert!(policy.room_search > 9);
                return;
            }
            assert_eq!(tool, "game.get_state");
        }
        panic!("missed an off-grid floor");
    }

    #[test]
    fn interrupted_stair_rechecks_hazards_and_abandons_vanished_cue() {
        let mut s = player("overworld");
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        let mut w = GridWorld::flat();
        let p = BlockPos::new(12, 39, 0);
        w.set(p.down(), "stone_bricks");
        w.set(p, "air");
        w.set(p.up(), "air");
        let mut policy = Endgame {
            destination: Some(s.pos),
            triangulated: true,
            ..Default::default()
        };
        let (_, args) = policy.room_leg(&s, &w, p, true).unwrap();
        assert_eq!(args.i("x"), Some(1));
        s.pos = Vec3::new(1.5, 63., 0.5);
        w.set(s.feet(), "air");
        w.set(BlockPos::new(3, 62, 0), "lava");
        let (_, args) = policy.room(&s, &w, true).unwrap();
        assert_eq!(args.i("x"), Some(1));
        assert_eq!(args.i("z").unwrap().abs(), 1);
        assert_eq!(args.i("y"), Some(62));
        w.set(p.down(), "stone");
        assert!(policy.room_leg(&s, &w, p, true).is_none());
    }

    #[test]
    fn nearby_hidden_corridor_still_requires_a_real_connection() {
        let mut s = player("overworld");
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        let mut w = GridWorld::flat();
        let p = BlockPos::new(2, 64, 0);
        w.set(p.down(), "stone_bricks");
        for x in 1..=3 {
            for z in -1..=1 {
                if (x, z) != (2, 0) {
                    for y in 64..=66 {
                        w.set(BlockPos::new(x, y, z), "stone");
                    }
                }
            }
        }
        let mut policy = Endgame::default();
        assert!(policy.room_leg(&s, &w, p, false).is_none());
        let (_, args) = policy.room_leg(&s, &w, p, true).unwrap();
        assert_eq!(args.i("x"), Some(1));
        assert_eq!(args.i("y"), Some(64));
        assert_eq!(args.b("allowBreak"), Some(true));
    }

    fn sight_policy(s: &Snapshot) -> Endgame {
        Endgame {
            sight_survey: true,
            triangulated: true,
            destination: Some(s.pos.add(Vec3::new(4., 0., 0.))),
            survey: Survey::with_test_ray(s.pos),
            ..Default::default()
        }
    }

    fn roof_landing() -> (Snapshot, GridWorld, Endgame, Json) {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 40., 0.5);
        s.inventory.push(Some(Item::new("diamond_pickaxe", 1)));
        let f = s.feet();
        let prev = f.offset(0,1,-1);
        let mut w = GridWorld::flat();
        // Translated roof cross-section. Thin ceiling over a deep unsupported
        // drop on both sides. Only the double-thick edge can take a step.
        for x in -2..=2 {
            for z in -2..=2 {
                w.set(f.offset(x,-1,z), "stone_bricks");
                w.set(f.offset(x,-2,z), if z >= 1 { "stone_bricks" } else { "air" });
            }
        }
        w.set(f.offset(0,-1,1), "mossy_stone_bricks");
        w.set(f.offset(1,-1,1), "infested_stone_bricks");
        for dy in 0..=2 {
            w.set(f.offset(0,dy,0), "air");
            w.set(prev.offset(0,dy,0), "air");
            w.set(f.offset(0,dy,2), "stone_bricks");
        }
        // The unobserved gallery is a test fixture, not a target hint.
        for z in 2..=7 {
            w.set(f.offset(0,-3,z), "stone_bricks");
            if z > 2 {
                for h in -2..=0 { w.set(f.offset(0,h,z), "air"); }
            }
        }
        let mut policy = sight_policy(&s);
        policy.room_steps.push(prev);
        let plan = hint("locate").with("sightLimitedStronghold",true)
            .with("freshWorld",true).with("allowBreak",true);
        (s,w,policy,plan)
    }

    #[test]
    fn verified_roof_stair_reaches_a_dry_gallery_without_digging_through_the_floor() {
        let (mut s, mut w, mut policy, plan) = roof_landing();
        let origin = s.feet();
        for i in 1..=2 {
            let q = origin.offset(0,-i,i);
            let (_, args) = policy.next(&s,&w,&plan).unwrap();
            assert_eq!(args.b("oceanCut"), Some(true), "{args}");
            let m = policy.roof_move(&s,q).unwrap();
            assert_eq!(m.kind, crate::path::MoveKind::Descend);
            assert!(!m.breaks.contains(&q.down()) && !m.breaks.contains(&s.feet().down()));
            for p in m.breaks { w.set(p,"air"); }
            assert!(dry(&w,q) && dry(&w,s.feet()));
            s.tick += 60;
            assert!(policy.roof_move(&s,q).is_none());
            s.pos = q.bottom_center();
        }
        let (_, walk) = policy.next(&s,&w,&plan).unwrap();
        assert_eq!(walk.b("allowBreak"), Some(false), "{walk}");
        assert!(walk.i("z").unwrap() >= 4);
        assert_eq!(policy.roof_steps,2);
    }

    #[test]
    fn roof_stair_turns_along_a_visible_wall_instead_of_leaving_the_gallery() {
        // Third landing, after descending through a ceiling at the edge
        // of a gallery. Straight ahead is a tempting deepslate staircase
        // over timber, while the wall itself can support two more steps.
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 40., 0.5);
        s.inventory.push(Some(Item::new("diamond_pickaxe", 1)));
        let f = s.feet();
        let prev = f.offset(0,1,-1);
        let mut w = GridWorld::flat();
        for x in -5..=2 {
            for z in -3..=2 {
                for y in -4..=3 {
                    let id = match (x,y,z) {
                        (_, -4, -3..=-1) | (_, 0, -3..=-1) => "stone_bricks",
                        (_, -3..=-1, -3..=-1) => "air",
                        (0..=1, -3..=-2, 0) => "air",
                        (_, -3..=0, 0) => "mossy_stone_bricks",
                        (0, -2, 1) => "oak_planks",
                        _ => "deepslate",
                    };
                    w.set(f.offset(x,y,z),id);
                }
            }
        }
        for dy in 0..=2 {
            w.set(f.offset(0,dy,0),"air");
            w.set(prev.offset(0,dy,0),"air");
        }
        let mut policy = sight_policy(&s);
        policy.room_steps.push(prev);
        policy.sight_corridor = true;
        policy.roof_steps = 3;
        policy.roof_edge = Some((s.tick, crate::path::Move {
            from: prev, to: f, kind: crate::path::MoveKind::Descend,
            breaks: vec![], place: None, cost: 1., sprint: false,
        }));
        let plan = hint("locate").with("sightLimitedStronghold",true)
            .with("freshWorld",true).with("allowBreak",true);
        for i in 1..=2 {
            let q = f.offset(-i,-i,0);
            let (_,args) = policy.next(&s,&w,&plan).unwrap();
            let m = policy.roof_move(&s,q).unwrap_or_else(|| panic!("{args}"));
            assert!(!m.breaks.contains(&q.down()) && !m.breaks.contains(&s.feet().down()));
            for p in m.breaks { w.set(p,"air"); }
            assert!(dry(&w,q) && dry(&w,s.feet()));
            s.tick += 60;
            s.pos = q.bottom_center();
        }
        let (_,walk) = policy.next(&s,&w,&plan).unwrap();
        assert_eq!(walk.b("allowBreak"),Some(false),"{walk}");
        assert_eq!(walk.i("y"),Some((f.y-3) as i64),"{walk}");
        assert!(walk.i("z").unwrap() < f.z as i64,"{walk}");
        assert!(policy.roof_steps <= 6);
    }

    #[test]
    fn capped_wall_face_is_visible_from_offset_landings_in_all_directions() {
        // Third landing in the recorded gallery, translated and rotated.
        // The closest wall has a deepslate cap. Even with solid rock
        // straight ahead (no timber veto) follow the witnessed wall.
        for (dx, dz) in [(1,0), (0,1), (-1,0), (0,-1)] {
            let mut s = player("overworld");
            s.inventory.push(Some(Item::new("diamond_pickaxe", 1)));
            let f = BlockPos::new(0, 40, 0);
            let at = |x, y, z| f.offset(x*dx-z*dz, y, x*dz+z*dx);
            let prev = at(0,1,-1);
            s.pos = f.bottom_center().add(Vec3::new(
                0.11365*dx as f64 - 0.2*dz as f64, 0.,
                0.11365*dz as f64 + 0.2*dx as f64,
            ));
            let mut w = GridWorld::flat();
            for x in -5..=2 {
                for z in -3..=2 {
                    for y in -4..=3 {
                        let id = match (x,y,z) {
                            (0,0,0) | (0,1..=2,0) | (0,1..=3,-1) => "air",
                            (_, -4, -3..=-1) | (_, 0, -3..=-1) => "stone_bricks",
                            (_, -3..=-1, -3..=-1) | (0..=1, -3..=-2, 0) => "air",
                            (-3, 0, 0) => "infested_stone_bricks",
                            (-2, 0, 0) => "cracked_stone_bricks",
                            (_, -3..=0, 0) => "mossy_stone_bricks",
                            _ => "deepslate",
                        };
                        w.set(at(x,y,z),id);
                    }
                }
            }
            let face = at(-1,0,0);
            assert!(!stronghold_visible(&s,&w,face));
            assert!(crate::interact::exposed_hit(&w,s.eye(),face).is_some());
            let mut policy = sight_policy(&s);
            policy.room_steps.push(prev);
            policy.sight_corridor = true;
            policy.roof_steps = 3;
            policy.roof_edge = Some((s.tick, crate::path::Move {
                from: prev, to: f, kind: crate::path::MoveKind::Descend,
                breaks: vec![], place: None, cost: 1., sprint: false,
            }));
            let plan = hint("locate").with("sightLimitedStronghold",true)
                .with("freshWorld",true).with("allowBreak",true);
            for i in 1..=2 {
                let q = at(-i,-i,0);
                let (_,args) = policy.next(&s,&w,&plan).unwrap();
                let m = policy.roof_move(&s,q).unwrap_or_else(|| panic!("{dx},{dz}: {args}"));
                for p in m.breaks {
                    assert_ne!(p,s.feet().down());
                    assert_ne!(p,q.down());
                    w.set(p,"air");
                }
                assert!(dry(&w,q) && dry(&w,s.feet()));
                s.tick += 60;
                s.pos = q.bottom_center();
            }
            let (_,walk) = policy.next(&s,&w,&plan).unwrap();
            assert_eq!(walk.b("allowBreak"),Some(false),"{walk}");
            assert_eq!(walk.i("y"),Some((f.y-3) as i64),"{walk}");
        }
    }

    #[test]
    fn roof_entry_needs_permission_and_a_reversible_uninfested_edge() {
        for flag in ["freshWorld", "allowBreak"] {
            let (s,w,mut policy,plan) = roof_landing();
            assert!(policy.next(&s,&w,&plan.with(flag,false)).is_none());
        }
        for (dy, obstacle) in [(-2,"air"), (-2,"lava"), (-1,"infested_stone_bricks"),
                                (0,"end_portal_frame"), (1,"gravel"), (0,"water")] {
            let (s,mut w,mut policy,plan) = roof_landing();
            let f = s.feet();
            w.set(f.offset(0,dy,1),obstacle);
            let _ = policy.next(&s,&w,&plan);
            // A lateral check on stable roof is allowed, never the bad cut.
            assert!(policy.roof_move(&s, f.offset(0,-1,1)).is_none(), "{obstacle}");
        }
        let (s,w,mut policy,plan) = roof_landing();
        assert!(policy.next(&s,&w,&plan).is_some());
        assert!(policy.next(&s,&w,&plan).is_none(), "no repeated cut after a stall");
    }

    fn blind_fork() -> (Snapshot, GridWorld, Endgame) {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut w = GridWorld::flat();
        for i in 0..=5 {
            w.set(BlockPos::new(i, 63, 0), "stone_bricks");
            if i < 5 {
                w.set(BlockPos::new(0, 63, i), "mossy_stone_bricks");
            }
        }
        for x in 1..=5 {
            for z in 1..=4 {
                for y in 64..=67 {
                    w.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        let mut policy = sight_policy(&s);
        let (_, first) = policy.sight_room(&s, &w, true).unwrap();
        assert_eq!(first.i("x"), Some(5));
        s.pos = Vec3::new(5.5, 64., 0.5);
        assert!(!stronghold_visible(&s, &w, BlockPos::new(0, 63, 4)));
        (s, w, policy)
    }

    #[test]
    fn restart_in_a_visible_gallery_walks_without_guessing_a_target_or_spending_eyes() {
        let mut s = player("overworld");
        s.integrated = true;
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        s.pos = Vec3::new(0.5, -18., 0.5);
        let mut w = GridWorld::flat();
        w.ground = -18;
        let f = s.feet();
        let plan = hint("locate").with("freshWorld", true).with("sightLimitedStronghold", true);
        for x in -2..=6 {
            for z in -1..=1 {
                w.set(f.offset(x,-1,z), "stone_bricks");
            }
        }
        w.set(f.offset(1,-1,0), "mossy_stone_bricks");
        assert!(Endgame::default().next(&s,&w,&plan).is_none());
        w.set(f.offset(0,1,2), "stone_bricks");
        assert!(Endgame::default().next(&s,&w,&plan.clone().with("freshWorld", false)).is_none());
        let mut policy = Endgame::default();
        let (tool, args) = policy.next(&s,&w,&plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert!(policy.destination.is_none() && !policy.triangulated && policy.flight.is_none());
        assert_eq!(policy.room_search, 1);
        s.dead = true;
        policy.observe(&s,&w);
        assert!(!policy.sight_corridor);
    }

    #[test]
    fn dead_end_recovers_a_previously_witnessed_branch_once() {
        let (s, w, mut policy) = blind_fork();
        let mut unwitnessed = sight_policy(&s);
        unwitnessed.visited = policy.visited.clone();
        assert!(unwitnessed.sight_room(&s, &w, true).is_none());
        let (tool, step) = policy.sight_room(&s, &w, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!((step.i("x"), step.i("z")), (Some(0), Some(4)));
        for key in ["allowBreak", "allowPlace", "allowWater", "allowSprint", "allowParkour"] {
            assert_eq!(step.b(key), Some(false));
        }
        assert!(policy.sight_room(&s, &w, true).is_none());
    }

    #[test]
    fn dead_end_rechecks_remembered_floor_and_route_threats() {
        let (s, mut w, mut policy) = blind_fork();
        w.set(BlockPos::new(0, 64, 4), "water");
        assert!(policy.sight_room(&s, &w, true).is_none());
        let (mut s, w, mut policy) = blind_fork();
        let mut threat = mob("silverfish", 3);
        threat.pos = Vec3::new(0.5, 64., 3.5);
        threat.hostile = true;
        s.entities.push(threat);
        assert!(policy.sight_room(&s, &w, true).is_none());
    }

    #[test]
    fn hidden_frame_never_changes_an_eye_directed_stair() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.inventory.push(Some(Item::new("iron_pickaxe", 1)));
        let mut w = GridWorld::flat();
        let plan = hint("locate")
            .with("sightLimitedStronghold", true)
            .with("allowBreak", true);
        let first = sight_policy(&s).next(&s, &w, &plan).unwrap();
        assert_eq!(first.1.i("x"), Some(1));
        assert_eq!(first.1.i("y"), Some(63));
        let floor = BlockPos::new(-4, 59, 0);
        w.set(floor, "end_portal_frame");
        w.set(floor.up(), "air");
        w.set(floor.up().up(), "air");
        assert!(!stronghold_visible(&s, &w, floor));
        let mut policy = sight_policy(&s);
        assert_eq!(policy.next(&s, &w, &plan).unwrap(), first);
        assert!(!policy.sight_corridor);
        assert!(policy.room_target.is_none());
        assert!(
            policy.next(&s, &w, &plan).is_none(),
            "no repeat after a stalled step"
        );
        assert!(
            sight_policy(&s)
                .next(&s, &w, &plan.with("allowBreak", false))
                .is_none()
        );
    }

    #[test]
    fn sight_survey_requires_new_eye_evidence_then_prefers_exposed_corridors() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.inventory[0].as_mut().unwrap().count = 12;
        let mut w = GridWorld::flat();
        let floor = BlockPos::new(7, 63, 0);
        w.set(floor, "stone_bricks");
        assert!(stronghold_visible(&s, &w, floor));
        let plan = hint("locate")
            .with("sightLimitedStronghold", true)
            .with("allowBreak", true);
        let mut old = sight_policy(&s);
        old.sight_survey = false;
        old.room_target = Some(floor.up());
        assert!(old.next(&s, &w, &plan).is_none());
        assert!(old.survey.rays.is_empty() && old.room_target.is_none() && old.sight_survey);
        let (_, args) = sight_policy(&s).next(&s, &w, &plan).unwrap();
        assert_eq!(args.i("x"), Some(7));
        assert_eq!(args.b("allowBreak"), Some(false));
        for y in 64..=67 {
            w.set(BlockPos::new(3, y, 0), "stone");
        }
        assert!(!stronghold_visible(&s, &w, floor));
        assert!(sight_policy(&s).next(&s, &w, &plan).is_none());
    }

    #[test]
    fn sight_mode_rejects_hidden_planner_hints_and_occluded_eye_entities() {
        let mut s = player("overworld");
        s.pos = Vec3::new(0.5, 64., 0.5);
        let mut w = GridWorld::flat();
        let p = BlockPos::new(6, 64, 0);
        for y in 64..=68 {
            w.set(BlockPos::new(3, y, 0), "stone");
        }
        let mut policy = Endgame::default();
        for kind in ["enter_end", "inspect_frames", "activate_portal"] {
            w.set(
                p,
                if kind == "enter_end" {
                    "end_portal"
                } else {
                    "end_portal_frame[eye=false]"
                },
            );
            let plan = hint(kind)
                .with("sightLimitedStronghold", true)
                .with("observedAt", p.arr())
                .with("emptySockets", vec![p.arr()]);
            assert!(policy.next(&s, &w, &plan).is_none());
        }
        let mut eye = mob("eye_of_ender", 7);
        eye.pos = Vec3::new(6.5, 66., 0.5);
        s.entities.push(eye);
        policy.flight = Some(Flight::new(s.pos, 0));
        // Acquire in front of the wall. Even an already locked ID
        // must contribute no samples once it moves behind cover.
        s.entities[0].pos.x = 1.5;
        s.tick = 2;
        policy.observe(&s, &w);
        for tick in 3..=30 {
            s.tick = tick;
            s.entities[0].pos.x = 4. + tick as f64 / 4.;
            policy.observe(&s, &w);
        }
        assert_eq!(policy.stronghold_report().i("samples"), Some(1));
        s.tick = 85;
        assert!(policy.track(&s, &w, true).is_none());
        assert!(policy.survey.rays.is_empty());
        assert_eq!(policy.stronghold_report().i("rejected"), Some(1));
        s.entities.clear();
        assert_eq!(
            policy.next(&s, &w, &hint("locate")).unwrap().0,
            "game.get_state"
        );
    }

    #[test]
    fn exhausted_survey_allows_one_correction_but_preserves_twelve_eyes() {
        let w = GridWorld::flat();
        for n in [12, 13] {
            let mut s = player("overworld");
            s.inventory[0].as_mut().unwrap().count = n;
            let mut policy = Endgame {
                destination: Some(s.pos),
                triangulated: true,
                room_search: 2000,
                ..Default::default()
            };
            let step = policy.next(&s, &w, &hint("locate"));
            assert_eq!(
                step.map(|v| v.0),
                (n == 13).then(|| "player.use_item".to_owned())
            );
            if n == 13 {
                policy.flight = None;
                policy.triangulated = true;
                policy.destination = Some(s.pos);
                policy.room_search = 2000;
                assert!(policy.next(&s, &w, &hint("locate")).is_none());
            }
        }
    }
}
