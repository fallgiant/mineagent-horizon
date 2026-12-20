//! One adjacent tread for the authorized stone scout. Reobserve after
//! every descent; never cut through the player's feet or the landing.
use crate::blocks::{BlockInfo, BlockView, Fluid};
use crate::geom::{Aabb, BlockPos};
use crate::path::{Move, MoveKind, PathContext, cost};
use crate::snapshot::Snapshot;
use crate::{interact, inventory};

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn dry(b: &BlockInfo) -> bool {
    b.fluid == Fluid::None && !b.dangerous && !b.falls && !b.unsafe_floor
}

fn natural(w: &dyn BlockView, p: BlockPos) -> Option<u8> {
    foliage(w, p).filter(|d| *d <= 6)
}

fn foliage(w: &dyn BlockView, p: BlockPos) -> Option<u8> {
    let b = w.block(p)?;
    if !b.id.ends_with("_leaves") || !dry(&b) || !b.full() || !b.breakable() {
        return None;
    }
    let state = w.state_string(p)?;
    let (name, props) = state.strip_suffix(']')?.split_once('[')?;
    if name.strip_prefix("minecraft:").unwrap_or(name) != b.id
        || !props.split(',').any(|v| v == "persistent=false")
    {
        return None;
    }
    props
        .split(',')
        .find_map(|v| v.strip_prefix("distance="))?
        .parse::<u8>()
        .ok()
        .filter(|d| (1..=7).contains(d))
}

// A leaf's current distance may rely on exactly the branch we intend to
// remove. Prove a surviving path to wood, without relying on decay timing.
fn anchored(w: &dyn BlockView, floor: BlockPos, cuts: &[BlockPos]) -> bool {
    let Some(distance) = natural(w, floor) else {
        return false;
    };
    let mut search = vec![(floor, distance)];
    let mut i = 0;
    while i < search.len() && i < 64 {
        let (p, d) = search[i];
        i += 1;
        for q in SIDES
            .map(|(x, z)| p.offset(x, 0, z))
            .into_iter()
            .chain([p.up(), p.down()])
        {
            if cuts.contains(&q) || search.iter().any(|(seen, _)| *seen == q) {
                continue;
            }
            if w.block(q).is_some_and(|b| {
                dry(&b) && b.full() && (b.id.ends_with("_log") || b.id.ends_with("_wood"))
            }) {
                return true;
            }
            if d > 1
                && let Some(next) = natural(w, q)
                && next < d
            {
                search.push((q, next));
            }
        }
    }
    false
}

fn branch(b: &BlockInfo) -> bool {
    dry(b) && b.full() && b.standable() && b.id.ends_with("_log")
}

fn pass(b: &BlockInfo) -> bool {
    dry(b)
        && b.passable()
        && (b.is_air()
            || matches!(
                b.id.as_str(),
                "short_grass" | "tall_grass" | "short_dry_grass" | "tall_dry_grass" | "fern" | "leaf_litter"
            ))
}

// Check the ray to each cut in order from the same unmoved stance.
struct Cleared<'a>(&'a dyn BlockView, &'a [BlockPos]);
impl BlockView for Cleared<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if self.1.contains(&p) {
            Some(BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
    fn state_string(&self, p: BlockPos) -> Option<String> {
        if self.1.contains(&p) {
            None
        } else {
            self.0.state_string(p)
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Ordinary,
    Trunk,
    SpruceStair,
    Shore,
}

fn candidate(
    s: &Snapshot,
    w: &dyn BlockView,
    from: BlockPos,
    (dx, dz): (i32, i32),
    level: bool,
    route: Route,
) -> Option<(bool, Move)> {
    tread(s, w, from, (dx, dz), i32::from(!level), route)
}

fn tread(
    s: &Snapshot,
    w: &dyn BlockView,
    from: BlockPos,
    (dx, dz): (i32, i32),
    drop: i32,
    route: Route,
) -> Option<(bool, Move)> {
    let level = drop == 0;
    let to = from.offset(dx, -drop, dz);
    let floor = to.down();
    let b = w.block(floor)?;
    if !dry(&b) || !b.full() || !b.standable() {
        return None;
    }
    let leaf = b.id.ends_with("_leaves");
    if route == Route::Shore {
        if !soil(&b) {
            return None;
        }
    } else if (level || route != Route::Ordinary) && !leaf && !branch(&b) {
        return None;
    }
    if !level
        && route == Route::Ordinary
        && !leaf
        && !matches!(
            b.id.as_str(),
            "grass_block"
                | "dirt"
                | "coarse_dirt"
                | "rooted_dirt"
                | "podzol"
                | "mycelium"
                | "stone"
                | "deepslate"
                | "andesite"
                | "diorite"
                | "granite"
                | "tuff"
        )
    {
        return None;
    }
    let column = [
        to.offset(0, 4, 0),
        to.offset(0, 3, 0),
        to.up().up(),
        to.up(),
        to,
    ];
    let swept = &column[3 - drop as usize..];
    if s.entities.iter().any(|e| {
        e.alive
            && ((e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(to.center()) <= 64.
                || swept.iter().any(|&q| e.aabb().intersects(&Aabb::block(q))))
    }) {
        return None;
    }
    let ticks = |b: &BlockInfo| inventory::route_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &ticks);
    ctx.allow_water = false;
    let mut cost = cost::WALK_ONE_BLOCK
        + if level {
            0.
        } else {
            cost::fall_ticks(drop as f64)
        };
    let mut breaks = Vec::new();
    let eye = if from == s.feet() {
        s.eye()
    } else {
        from.bottom_center().add(s.eye().sub(s.pos))
    };
    for &p in swept {
        let block = w.block(p)?;
        if !dry(&block)
            || !SIDES.iter().all(|&(x, z)| {
                w.block(p.offset(x, 0, z))
                    .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None)
            })
        {
            return None;
        }
        if pass(&block) {
            continue;
        }
        if route == Route::Shore {
            foliage(w, p)?;
            if !w.state_string(p)?.contains("waterlogged=false") {
                return None;
            }
        } else if route != Route::SpruceStair
            || !upright_spruce(w, p)
            || !upright_spruce(w, p.down())
        {
            natural(w, p)?;
        }
        let extra = ctx.clear_cost(p);
        if extra >= cost::INF {
            return None;
        }
        interact::exposed_hit(&Cleared(w, &breaks), eye, p)?;
        breaks.push(p);
        cost += extra;
    }
    if (route != Route::Shore
        && !branch(&w.block(from.down())?)
        && !anchored(w, from.down(), &breaks))
        || (leaf && !anchored(w, floor, &breaks))
    {
        return None;
    }
    Some((
        leaf,
        Move {
            from,
            to,
            kind: if level {
                MoveKind::Traverse
            } else if drop > 1 {
                MoveKind::Fall
            } else {
                MoveKind::Descend
            },
            cost,
            breaks,
            place: None,
            sprint: false,
        },
    ))
}

// A hollow crown can have air below every adjacent column. Only cross
// the branch when a lower tread is already known. Preview earlier cuts
// while testing later rays, but dispatch just one move per observation.
fn sidestep(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    let origin = s.feet();
    let mut seen = vec![origin];
    let mut queue = std::collections::VecDeque::from([(origin, None::<Move>, Vec::new(), 0)]);
    while let Some((at, first, cuts, depth)) = queue.pop_front() {
        let view = Cleared(w, &cuts);
        if let Some(step) = &first {
            for dir in SIDES {
                let q = at.offset(dir.0, 0, dir.1);
                if seen.contains(&q) {
                    continue;
                }
                // Keep this fallback inside a proven crown. Bare ground
                // beyond a damaged edge belongs to the ordinary dry planner.
                if let Some((true, _)) = candidate(s, &view, at, dir, false, Route::Ordinary) {
                    return Some(step.clone());
                }
            }
        }
        if depth >= 3 || seen.len() >= 20 {
            continue;
        }
        for dir in SIDES {
            let q = at.offset(dir.0, 0, dir.1);
            if seen.contains(&q) {
                continue;
            }
            if let Some((_, step)) = candidate(s, &view, at, dir, true, Route::Ordinary) {
                let mut next = cuts.clone();
                next.extend_from_slice(&step.breaks);
                seen.push(q);
                queue.push_back((q, first.clone().or(Some(step)), next, depth + 1));
            }
        }
    }
    None
}

fn origin(s: &Snapshot, w: &dyn BlockView, centered: bool) -> Option<BlockPos> {
    if !s.in_world
        || s.dead
        || s.creative
        || s.screen_open
        || s.menu.is_some()
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || !s.on_ground
        || s.in_water
        || s.eye_in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.health < 8.
        || !s.pos.is_finite()
    {
        return None;
    }
    let from = s.feet();
    let delta = s.pos.sub(from.bottom_center());
    // A 0.6-wide player can straddle two supports. Don't remove either.
    if delta.y.abs() > 0.01
        || (centered && (delta.x.abs() > 0.2 || delta.z.abs() > 0.2))
        || !pass(&w.block(from)?)
        || !pass(&w.block(from.up())?)
    {
        return None;
    }
    Some(from)
}

fn in_crown(w: &dyn BlockView, from: BlockPos) -> Option<()> {
    if branch(&w.block(from.down())?) {
        // A log is only a continuation stance within a natural crown.
        if !SIDES
            .into_iter()
            .any(|(x, z)| anchored(w, from.offset(x, -1, z), &[]))
        {
            return None;
        }
    } else {
        natural(w, from.down())?;
    }
    Some(())
}

// A mature oak can hide its trunk four or more treads below a broad
// crown. Find supported log faces first so a ring of cheap, flat leaves
// cannot consume the whole search budget before any descent is explored.
fn timber_stances(w: &dyn BlockView, start: BlockPos, ids: &[&str]) -> Vec<BlockPos> {
    let mut stances = Vec::new();
    for radius in 0i32..=6 {
        for dx in -radius..=radius {
            let side = radius - dx.abs();
            for dz in [-side, side]
                .into_iter()
                .take(if side == 0 { 1 } else { 2 })
            {
                for depth in 0..=6 {
                    let log = start.offset(dx, -depth, dz);
                    if !w.block(log).is_some_and(|b| {
                        branch(&b)
                            && b.breakable()
                            && ids
                                .iter()
                                .any(|id| id.trim_start_matches("minecraft:") == b.id)
                    }) || !w.block(log.down()).is_some_and(|b| branch(&b))
                    {
                        continue;
                    }
                    for (x, z) in SIDES {
                        let at = log.offset(x, 0, z);
                        if w.block(at.down())
                            .is_some_and(|b| branch(&b) || b.id.ends_with("_leaves"))
                            && w.block(at)
                                .is_some_and(|b| pass(&b) || b.id.ends_with("_leaves"))
                        {
                            stances.push(at);
                        }
                    }
                    if stances.len() >= 24 {
                        return stances;
                    }
                }
            }
        }
    }
    stances
}

// Each new tread must already have a dry landing, anchored independently
// of the planned cuts. Recheck from the actual position after every step.
pub(super) fn trunk_step(s: &Snapshot, w: &dyn BlockView, ids: &[&str]) -> Option<Move> {
    let start = origin(s, w, false)?;
    in_crown(w, start)?;
    if !ids.iter().any(|id| id.ends_with("_log")) {
        return None;
    }
    let heels = Aabb::entity(s.pos.sub(crate::geom::Vec3::new(0., 0.1, 0.)), 0.6, 0.1);
    let stances = timber_stances(w, start, ids);
    // Each adjacent step moves one column and descends by at most one.
    // A lower tread can never climb back up to a rejected higher goal.
    // When the drop is longer than the horizontal distance, the required
    // side steps must occur in pairs to finish on the chosen column.
    let remaining = |q: BlockPos| {
        stances
            .iter()
            .filter(|p| p.y <= q.y)
            .map(|p| {
                let across = (p.x - q.x).abs() + (p.z - q.z).abs();
                let down = q.y - p.y;
                let n = across.max(down);
                n + ((n - across) % 2)
            })
            .min()
    };
    let mut seen = vec![start];
    let mut queue = vec![(start, None::<Move>, Vec::<BlockPos>::new(), 0i32, 0i32)];
    // Bound the number of expanded cells separately from route length.
    for _ in 0..24 {
        let Some((index, _)) = queue
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, _, cuts, depth, left))| (depth + left, *left, cuts.len()))
        else {
            break;
        };
        let (at, first, cuts, depth, _) = queue.swap_remove(index);
        let view = Cleared(w, &cuts);
        if let Some(first) = first.as_ref() {
            let eye = at.bottom_center().add(s.eye().sub(s.pos));
            for (x, z) in SIDES {
                let log = at.offset(x, 0, z);
                if view.block(log).is_some_and(|b| {
                    branch(&b)
                        && b.breakable()
                        && ids
                            .iter()
                            .any(|id| id.trim_start_matches("minecraft:") == b.id)
                }) && view.block(log.down()).is_some_and(|b| branch(&b))
                    && (view.block(at.down()).is_some_and(|b| branch(&b))
                        || anchored(&view, at.down(), &[log]))
                    && SIDES
                        .into_iter()
                        .map(|(a, b)| log.offset(a, 0, b))
                        .chain([log.up()])
                        .all(|p| view.block(p).is_some_and(|b| dry(&b)))
                    && interact::exposed_hit(&view, eye, log).is_some()
                {
                    return Some(first.clone());
                }
            }
        }
        if depth == 7 || stances.is_empty() {
            continue;
        }
        for level in [false, true] {
            for dir in SIDES {
                let q = at.offset(dir.0, if level { 0 } else { -1 }, dir.1);
                if seen.contains(&q) {
                    continue;
                }
                let Some(left) = remaining(q).filter(|&n| depth + 1 + n <= 7) else {
                    continue;
                };
                let Some((_, m)) = candidate(s, &view, at, dir, level, Route::Trunk) else {
                    continue;
                };
                if first.is_none() && m.breaks.iter().any(|&p| heels.intersects(&Aabb::block(p))) {
                    continue;
                }
                let mut next = cuts.clone();
                next.extend_from_slice(&m.breaks);
                seen.push(q);
                queue.push((q, first.clone().or(Some(m)), next, depth + 1, left));
            }
        }
    }
    bank_exit(s, w, start, heels)
}

// A harvested trunk can leave the player on a hollow leaf shelf above
// shallow water. Look one open tread ahead for a dry bank. Dispatch only
// the approach, then price and ray-check the cuts from the actual stance.
fn bank_exit(s: &Snapshot, w: &dyn BlockView, start: BlockPos, heels: Aabb) -> Option<Move> {
    if s.health < 14. || s.food < 12 || s.hurt_time > 0 || s.damage_taken > 0. {
        return None;
    }
    let supported =
        |p, cuts: &[BlockPos]| w.block(p).is_some_and(|b| branch(&b)) || anchored(w, p, cuts);
    if !supported(start.down(), &[]) {
        return None;
    }
    let drop_at = |at: BlockPos| {
        SIDES
            .into_iter()
            .filter_map(|(x, z)| {
                for drop in 2..=3 {
                    let Some((_, m)) = tread(s, w, at, (x, z), drop, Route::Shore) else {
                        continue;
                    };
                    let beyond = m.to.offset(x, 0, z);
                    if m.breaks.len() <= 3
                        && !m.breaks.iter().any(|&p| heels.intersects(&Aabb::block(p)))
                        && supported(at.down(), &m.breaks)
                        && w.block(beyond.down()).is_some_and(|b| soil(&b))
                        && [beyond, beyond.up()]
                            .into_iter()
                            .all(|p| w.block(p).is_some_and(|b| pass(&b)))
                    {
                        return Some(m);
                    }
                }
                None
            })
            .min_by_key(|m| (m.breaks.len(), at.y - m.to.y))
    };
    drop_at(start).or_else(|| {
        SIDES.into_iter().find_map(|dir| {
            let (_, m) = candidate(s, w, start, dir, true, Route::Trunk)?;
            if !m.breaks.is_empty() || drop_at(m.to).is_none() {
                return None;
            }
            Some(m)
        })
    })
}

// A lower spruce whorl can be a much shorter route than hand-mining
// each trunk block. Search only downhill or level, with no edits. Each
// returned step must be part of a complete walk to a dry ground exit.
pub(super) fn spruce_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    let from = origin(s, w, false)?;
    if s.health < 12.
        || s.food < 12
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.count("wooden_pickaxe") == 0
        || !spruce_support(w, from.down())
    {
        return None;
    }
    let mut seen = vec![from];
    let mut queue = std::collections::VecDeque::from([(from, None::<Move>, 0)]);
    while let Some((at, first, depth)) = queue.pop_front() {
        if depth >= 9 {
            continue;
        }
        for (dx, dz) in SIDES {
            let side = at.offset(dx, 0, dz);
            if seen.iter().any(|q| q.x == side.x && q.z == side.z) {
                continue;
            }
            // No overhang bypass: inspect the complete swept column,
            // stopping at its first obstruction even above a valid shelf.
            let Some(drop) =
                (0..=3).find(|&n| w.block(side.offset(0, -n - 1, 0)).is_none_or(|b| !pass(&b)))
            else {
                continue;
            };
            let to = side.offset(0, -drop, 0);
            let Some(floor) = w.block(to.down()) else {
                continue;
            };
            let ground = soil(&floor);
            // tread() proves the live leaf chain for both supports.
            if (!ground && floor.id != "spruce_leaves" && !upright_spruce(w, to.down()))
                || !(0..=drop + 1).all(|h| w.block(to.offset(0, h, 0)).is_some_and(|b| b.is_air()))
            {
                continue;
            }
            if ground || drop > 1 {
                // Protect the overshoot cell as well as the landing.
                let runout = to.offset(dx, 0, dz);
                if !(w.block(runout.down()).is_some_and(|b| soil(&b))
                    || !ground && spruce_support(w, runout.down()))
                    || ![runout, runout.up()]
                        .iter()
                        .all(|&p| w.block(p).is_some_and(|b| pass(&b)))
                {
                    continue;
                }
            }
            let route = if ground { Route::Shore } else { Route::Trunk };
            let Some((_, m)) = tread(s, w, at, (dx, dz), drop, route) else {
                continue;
            };
            if !m.breaks.is_empty() {
                continue;
            }
            let lead = first.clone().unwrap_or(m);
            if ground {
                return Some(lead);
            }
            if seen.len() < 48 {
                seen.push(to);
                queue.push_back((to, Some(lead), depth + 1));
            }
        }
    }
    None
}

fn spruce_support(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| match b.id.as_str() {
        "spruce_leaves" => anchored(w, p, &[]),
        "spruce_log" => upright_spruce(w, p),
        _ => false,
    })
}

fn upright_spruce(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| branch(&b) && b.id == "spruce_log" && b.breakable())
        && w.state_string(p)
            .is_some_and(|state| state.trim_start_matches("minecraft:") == "spruce_log[axis=y]")
}

// Keep the other two columns intact, all the way to a live spruce
// crown. This also distinguishes the way back along our last tread from
// a turn into the remaining trunk. Never rely on unloaded upper cells.
fn intact_pair(w: &dyn BlockView, from: BlockPos, to: BlockPos) -> bool {
    if (!upright_spruce(w, to) && !w.block(to).is_some_and(|b| b.is_air()))
        || ![from.down(), from.down().down(), to.down()]
            .into_iter()
            .all(|p| upright_spruce(w, p))
    {
        return false;
    }
    let (dx, dz) = (to.x - from.x, to.z - from.z);
    for sign in [-1, 1] {
        let (x, z) = (sign * dz, sign * dx);
        let side = [
            from.down().down().offset(x, 0, z),
            to.down().offset(x, 0, z),
        ];
        for height in 0..=40 {
            let pair = side.map(|p| p.offset(0, height, 0));
            if !pair.into_iter().all(|p| upright_spruce(w, p)) {
                break;
            }
            if height > 0
                && pair.into_iter().all(|p| {
                    let q = p.offset(x, 0, z);
                    w.block(q).is_some_and(|b| b.id == "spruce_leaves") && natural(w, q) == Some(1)
                })
            {
                return true;
            }
        }
    }
    false
}

fn spruce_step(s: &Snapshot, w: &dyn BlockView, from: BlockPos) -> Option<Move> {
    if !upright_spruce(w, from.down()) {
        return None;
    }
    SIDES
        .into_iter()
        .filter_map(|dir| {
            let to = from.offset(dir.0, -1, dir.1);
            if !intact_pair(w, from, to) {
                return None;
            }
            let (_, m) = candidate(s, w, from, dir, false, Route::SpruceStair)?;
            let heels = Aabb::entity(s.pos.sub(crate::geom::Vec3::new(0., 0.1, 0.)), 0.6, 0.1);
            (from != s.feet() || !heels.intersects(&Aabb::block(to))).then_some(m)
        })
        .min_by_key(|m| m.breaks.len())
}

// Work through the crown on level, independently anchored treads. Do
// not approach a lone exposed branch, or cut any log on the way there.
fn spruce_approach(s: &Snapshot, w: &dyn BlockView, start: BlockPos) -> Option<Move> {
    if !w
        .block(start.down())
        .is_some_and(|b| b.id == "spruce_leaves")
    {
        return None;
    }
    let mut seen = vec![start];
    let mut queue = std::collections::VecDeque::from([(start, None::<Move>, Vec::new(), 0)]);
    while let Some((at, first, cuts, depth)) = queue.pop_front() {
        let view = Cleared(w, &cuts);
        if first.is_some() && spruce_step(s, &view, at).is_some() {
            return first;
        }
        if depth >= 5 || seen.len() >= 40 {
            continue;
        }
        for dir in SIDES {
            let q = at.offset(dir.0, 0, dir.1);
            if seen.contains(&q) {
                continue;
            }
            let Some((_, m)) = candidate(s, &view, at, dir, true, Route::Trunk) else {
                continue;
            };
            let mut next = cuts.clone();
            next.extend_from_slice(&m.breaks);
            seen.push(q);
            queue.push_back((q, first.clone().or(Some(m)), next, depth + 1));
        }
    }
    None
}

fn soil(b: &BlockInfo) -> bool {
    dry(b)
        && b.full()
        && b.standable()
        && matches!(
            b.id.as_str(),
            "grass_block" | "dirt" | "coarse_dirt" | "podzol" | "rooted_dirt" | "stone"
        )
}

// A shoreline stump can be surrounded by distance-seven foliage after
// harvesting the trunk. These leaves are safe obstructions to remove,
// never supports. Only dispatch a single tread after proving a connected
// shelf beyond it. Recheck from the new stance before cutting again.
pub(super) fn shore_step(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    let start = origin(s, w, false)?;
    let floor = w.block(start.down())?;
    if s.health < 12. || s.food < 12 || !(soil(&floor) || branch(&floor)) {
        return None;
    }
    let mut seen = vec![start];
    let mut queue = std::collections::VecDeque::from([(start, None::<Move>, Vec::new(), 0)]);
    while let Some((at, first, cuts, depth)) = queue.pop_front() {
        let view = Cleared(w, &cuts);
        if !cuts.is_empty() && at.offset(0, start.y - at.y, 0).dist_sqr(start) >= 9 {
            return first;
        }
        if depth >= 5 || seen.len() >= 40 {
            continue;
        }
        for dir in SIDES {
            for level in [true, false] {
                if !level && (at != start || !branch(&floor)) {
                    continue;
                }
                let q = at.offset(dir.0, if level { 0 } else { -1 }, dir.1);
                if seen.contains(&q) {
                    continue;
                }
                let Some((_, m)) = candidate(s, &view, at, dir, level, Route::Shore) else {
                    continue;
                };
                // Navigation may finish near a block edge. Even with an
                // offset stance, no cut may touch any support underfoot.
                if m.breaks.iter().any(|p| p.y < at.y) || cuts.len() + m.breaks.len() > 4 {
                    continue;
                }
                let mut next = cuts.clone();
                next.extend_from_slice(&m.breaks);
                seen.push(q);
                queue.push_back((q, first.clone().or(Some(m)), next, depth + 1));
            }
        }
    }
    None
}

// Neighbouring treads share most of their anchor proof. Cache only this
// observation, and fail closed on an unexpectedly dense crown.
struct CrownView<'a> {
    world: &'a dyn BlockView,
    cells: std::cell::RefCell<std::collections::HashMap<BlockPos, Option<BlockInfo>>>,
    states: std::cell::RefCell<std::collections::HashMap<BlockPos, Option<String>>>,
}

impl BlockView for CrownView<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        let mut cells = self.cells.borrow_mut();
        if cells.len() >= 512 && !cells.contains_key(&p) {
            return None;
        }
        cells.entry(p).or_insert_with(|| self.world.block(p)).clone()
    }

    fn state_string(&self, p: BlockPos) -> Option<String> {
        self.block(p)?;
        self.states.borrow_mut().entry(p).or_insert_with(|| self.world.state_string(p)).clone()
    }
}

// A herd on the ground can be close enough to see but too far below to
// reach directly. Preview a short staircase through the crown, committing
// just its first tread. Each subsequent move needs a fresh anchor and exit.
pub(super) fn pasture_exit(s: &Snapshot, w: &dyn BlockView, max_fall: i32) -> Option<Move> {
    let start = origin(s, w, false)?;
    if !s.integrated
        || max_fall < 1
        || s.health < 12.
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.using_item
        || natural(w, start.down()).is_none()
        || s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 64.
        })
    {
        return None;
    }
    let w = &CrownView {
        world: w,
        cells: Default::default(),
        states: Default::default(),
    };
    let heels = Aabb::entity(s.pos.sub(crate::geom::Vec3::new(0., 0.1, 0.)), 0.6, 0.1);
    let mut seen = vec![start];
    let mut queue = std::collections::VecDeque::from([(start, None::<Move>, Vec::new(), 0)]);
    while let Some((at, first, cuts, depth)) = queue.pop_front() {
        let view = Cleared(w, &cuts);
        for (x, z) in SIDES {
            // Require soil under both the landing and a full runout
            // block. A sheep on either square is an obstruction.
            for drop in 1..=max_fall.min(3) {
                let floor = at.offset(x, -drop - 1, z);
                if !view.block(floor).is_some_and(|b| soil(&b)) {
                    continue;
                }
                if let Some((_, land)) = tread(s, &view, at, (x, z), drop, Route::Shore)
                    && land.breaks.is_empty()
                    && anchored(&view, at.down(), &[])
                    && let Some((_, beyond)) = tread(s, &view, land.to, (x, z), 0, Route::Shore)
                    && beyond.breaks.is_empty()
                {
                    return Some(first.unwrap_or(land));
                }
            }
        }
        if depth >= 5 {
            continue;
        }
        for dir in SIDES {
            for drop in 0..=1 {
                let q = at.offset(dir.0, -drop, dir.1);
                if seen.len() >= 36 || seen.contains(&q) || natural(&view, q.down()).is_none() {
                    continue;
                }
                // No pillar cuts, underfoot mining or free falls between
                // branches. An edit must be a single exposed natural leaf.
                let Some((true, m)) = tread(s, &view, at, dir, drop, Route::Trunk) else {
                    continue;
                };
                if m.breaks.len() > 1
                    || cuts.len() + m.breaks.len() > 3
                    || m.breaks.iter().any(|&p| heels.intersects(&Aabb::block(p)))
                {
                    continue;
                }
                let mut next = cuts.clone();
                next.extend_from_slice(&m.breaks);
                seen.push(q);
                queue.push_back((q, first.clone().or(Some(m)), next, depth + 1));
            }
        }
    }
    None
}

pub(super) fn descent(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    let from = origin(s, w, false)?;
    if s.health >= 12.
        && s.food >= 12
        && let Some(m) = spruce_step(s, w, from)
    {
        return Some(m);
    }
    in_crown(w, from)?;
    if s.health >= 12.
        && s.food >= 12
        && let Some(m) = spruce_approach(s, w, from)
    {
        return Some(m);
    }
    origin(s, w, true)?;
    SIDES
        .into_iter()
        .filter_map(|dir| candidate(s, w, from, dir, false, Route::Ordinary))
        .min_by_key(|(leaf, m)| (*leaf, m.breaks.len()))
        .map(|(_, m)| m)
        .or_else(|| sidestep(s, w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};

    const LEAF: &str = "minecraft:red_poplar_leaves[distance=1,persistent=false,waterlogged=false]";
    const ORANGE: &str = "orange_poplar_leaves[distance=2,persistent=false,waterlogged=false]";

    const SPRUCE: &str = "minecraft:spruce_log[axis=y]";
    const NEEDLE: &str = "spruce_leaves[distance=1,persistent=false,waterlogged=false]";

    const DECAY: &str = "minecraft:spruce_leaves[distance=7,persistent=false,waterlogged=false]";

    // Swamp oak with the trunk harvested one cell below the only
    // remaining crown anchor. The first open shoulder is above water.
    fn swamp(dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos, BlockPos) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 66., 0.5));
        let s = sim.snapshot();
        let w = &mut sim.world;
        w.ground = 61;
        let at = |n, h, side| s.feet().offset(dx * n - dz * side, h, dz * n + dx * side);
        for x in -3..=4 {
            for z in -3..=3 {
                w.set(at(x, -4, z), "water");
            }
        }
        for d in [-1, -3, -4] {
            w.set(at(0, d, -1), "oak_log[axis=y]");
        }
        for i in 0..=2 {
            w.set(
                at(i, -1, 0),
                &format!(
                    "oak_leaves[distance={},persistent=false,waterlogged=false]",
                    i + 1
                ),
            );
        }
        for i in 0..=1 {
            w.set(
                at(2, i, 0),
                &format!(
                    "oak_leaves[distance={},persistent=false,waterlogged=false]",
                    i + 4
                ),
            );
        }
        w.set(at(2, -4, 0), "grass_block");
        w.set(at(3, -4, 0), "grass_block");
        w.set(at(3, -3, 0), "short_grass");
        w.set(at(3, 0, 0), "vine[west=true]");
        let shoulder = at(1, 0, 0);
        let landing = at(2, -3, 0);
        (s, sim.world, shoulder, landing)
    }

    #[test]
    fn harvested_swamp_oak_reaches_a_dry_bank_without_tools() {
        for (dx, dz) in SIDES {
            let (mut s, w, shoulder, landing) = swamp(dx, dz);
            assert!(s.inventory.iter().all(Option::is_none));
            let step = trunk_step(&s, &w, &["oak_log"]).unwrap();
            assert!(step.kind == MoveKind::Traverse && step.breaks.is_empty());
            assert_eq!(step.to, shoulder);
            s.pos = shoulder.bottom_center();
            let m = trunk_step(&s, &w, &["oak_log"]).unwrap();
            assert_eq!(m.kind, MoveKind::Fall);
            assert_eq!(m.to, landing);
            assert_eq!(m.breaks, [4, 3, 2].map(|h| landing.offset(0, h, 0)));
            assert!(m.place.is_none() && !m.sprint);
        }
    }

    #[test]
    fn swamp_approach_and_actual_drop_require_a_safe_exit() {
        let (s, w, shoulder, landing) = swamp(1, 0);
        for (p, id) in [
            (landing.down(), "water"),
            (landing.offset(1, -1, 0), "air"),
            (landing.up(), "vine"),
            (
                landing.offset(0, 2, 0),
                "oak_leaves[distance=3,persistent=true,waterlogged=false]",
            ),
            (landing.offset(0, 3, 1), "lava"),
            (landing.offset(0, 5, 0), "gravel"),
            (shoulder.down(), "air"),
        ] {
            let mut world = w.clone();
            world.set(p, id);
            for at in [s.feet(), shoulder] {
                let mut player = s.clone();
                player.pos = at.bottom_center();
                assert!(
                    trunk_step(&player, &world, &["oak_log"]).is_none(),
                    "{id} at {at:?}"
                );
            }
        }
    }

    fn stump(direction: i32) -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.574, 64., 0.69999));
        let s = sim.snapshot();
        let mut w = sim.world;
        let start = s.feet();
        w.ground = 60;
        for x in -6..=6 {
            for z in -3..=3 {
                w.set(start.offset(x, -2, z), "water");
            }
        }
        w.set(start.down(), SPRUCE);
        w.set(start.down().down(), "dirt");
        for (x, z) in SIDES {
            w.set(start.offset(x, 0, z), DECAY);
        }
        w.set(start.offset(direction, 1, 0), DECAY);
        w.set(start.offset(direction, -2, 0), "grass_block");
        w.set(start.offset(-direction, -2, 0), "grass_block");
        for i in 1..=5 {
            w.set(start.offset(i * direction, -2, -1), "grass_block");
        }
        w.set(start.offset(direction * 2, 0, -1), DECAY);
        (s, w)
    }

    #[test]
    fn stump_scout_uses_connected_dry_bank_instead_of_isolated_grass() {
        for d in [-1, 1] {
            let (mut s, mut w) = stump(d);
            let f = s.feet();
            assert!(descent(&s, &w).is_none());
            for (x, z, n) in [(d, 0, 2), (d, -1, 0), (2 * d, -1, 1)] {
                let m = shore_step(&s, &w).unwrap();
                assert_eq!(m.to, f.offset(x, -1, z));
                assert_eq!(m.breaks.len(), n);
                assert!(m.place.is_none() && !m.sprint);
                for p in m.breaks {
                    assert_eq!(foliage(&w, p), Some(7));
                    assert!(natural(&w, p).is_none());
                    w.set(p, "air");
                }
                s.pos = m.to.bottom_center();
            }
            assert!(shore_step(&s, &w).is_none());
            assert_eq!(w.state(f.down()), SPRUCE);
        }
    }

    #[test]
    fn shore_rejects_unsafe_floor_cut_and_incomplete_continuation() {
        let (s, w) = stump(1);
        let f = s.feet();
        for (p, id) in [
            (f.offset(1, -2, 0), "water"),
            (f.offset(1, -2, 0), NEEDLE),
            (f.offset(2, -2, -1), "air"),
            (
                f.offset(1, 0, 0),
                "spruce_leaves[distance=7,persistent=true,waterlogged=false]",
            ),
            (
                f.offset(1, 0, 0),
                "spruce_leaves[distance=7,persistent=false,waterlogged=true]",
            ),
            (f.offset(2, 0, -1), "spruce_log"),
            (f.offset(2, 0, 0), "lava"),
        ] {
            let mut blocked = w.clone();
            blocked.set(p, id);
            assert!(shore_step(&s, &blocked).is_none(), "{p:?} {id}");
        }
    }

    // Translated and rotated from a two-layer oak above a herd. The
    // original stance straddles two leaves. Walking straight off the
    // near lip would fall five blocks; the dry shelf is around a corner.
    #[test]
    fn pasture_exit_descends_around_the_crown_without_dropping_on_the_herd() {
        for (dx, dz) in SIDES {
            let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 85., 0.5));
            let mut s = sim.snapshot();
            s.integrated = true;
            let mut w = sim.world;
            let start = s.feet();
            let cell = |u: i32, v: i32, h: i32| start.offset(u * dx - v * dz, h, u * dz + v * dx);
            s.pos = s.pos.add(Vec3::new(
                0.199 * dx as f64 + 0.237 * dz as f64,
                0.,
                0.199 * dz as f64 - 0.237 * dx as f64,
            ));
            for y in -5..=0 {
                w.set(cell(1, -2, y), "oak_log[axis=y]");
            }
            for (u, v, d) in [
                (0, 0, 3),
                (1, 0, 2),
                (2, 0, 3),
                (0, -1, 2),
                (1, -1, 1),
                (2, -1, 2),
                (3, -1, 3),
                (2, -2, 1),
                (3, -2, 2),
            ] {
                for h in [-1, -2] {
                    w.set(
                        cell(u, v, h),
                        &format!("oak_leaves[distance={d},persistent=false,waterlogged=false]"),
                    );
                }
            }
            for (u, v, d) in [(1, -1, 1), (2, -1, 2), (2, -2, 1)] {
                w.set(
                    cell(u, v, 0),
                    &format!("oak_leaves[distance={d},persistent=false,waterlogged=false]"),
                );
            }
            w.set(
                cell(1, -1, 1),
                "oak_leaves[distance=2,persistent=false,waterlogged=false]",
            );
            for u in 0..=5 {
                w.set(cell(u, 0, -6), "grass_block");
                w.set(cell(u, -1, if u < 4 { -6 } else { -5 }), "grass_block");
            }
            w.set(cell(5, -1, -4), "leaf_litter");
            let landing = cell(4, -1, -4);
            s.entities.push(crate::snapshot::EntityInfo {
                kind: "minecraft:sheep".into(),
                alive: true,
                width: 0.9,
                height: 1.3,
                pos: cell(0, 0, -5).bottom_center(),
                ..Default::default()
            });
            s.entities.push(crate::snapshot::EntityInfo {
                kind: "minecraft:zombie".into(),
                alive: true,
                hostile: true,
                width: 0.6,
                height: 1.9,
                pos: cell(5, -10, -4).bottom_center(),
                ..Default::default()
            });
            assert!(pasture_exit(&s, &w, 2).is_none());
            let mut occupied = s.clone();
            occupied.entities[0].pos = landing.bottom_center();
            assert!(pasture_exit(&occupied, &w, 3).is_none());
            let mut danger = s.clone();
            danger.entities[1].pos = cell(5, -7, -4).bottom_center();
            assert!(pasture_exit(&danger, &w, 3).is_none());
            w.set(cell(5, -1, -5), "lava");
            assert!(pasture_exit(&s, &w, 3).is_none());
            w.set(cell(5, -1, -5), "grass_block");
            let mut cuts = 0;
            for _ in 0..6 {
                let m = pasture_exit(&s, &w, 3).expect("connected lower pasture");
                assert_eq!(m.from, s.feet());
                assert!((0..=3).contains(&(m.from.y - m.to.y)) && m.place.is_none() && !m.sprint);
                for cut in m.breaks {
                    assert_ne!(cut, m.from.down());
                    assert_ne!(cut, m.to.down());
                    assert!(natural(&w, cut).is_some());
                    w.set(cut, "air");
                    cuts += 1;
                }
                s.pos = m.to.bottom_center();
                if s.feet() == landing {
                    break;
                }
            }
            assert_eq!(s.feet(), landing);
            assert_eq!(cuts, 2);
        }
    }

    // Translated S43 crown. A gap beside the crafting site has a six
    // block fall. A turn on the next whorl splits it into two dry threes.
    fn shelf(x: i32, z: i32) -> (Snapshot, GridWorld, BlockPos) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 78., 0.5));
        sim.give(0, "wooden_pickaxe", 1);
        let f = sim.snapshot().feet();
        let p = |u: i32, v: i32, h: i32| f.offset(u * x - v * z, h, u * z + v * x);
        for h in -6..=-1 {
            sim.world.set(p(-1, 2, h), SPRUCE);
        }
        for (u, v, d) in [(0, 2, 1), (0, 1, 2), (0, 0, 3), (1, 1, 3), (1, 2, 2)] {
            sim.world.set(
                p(u, v, -1),
                &format!("spruce_leaves[distance={d},persistent=false,waterlogged=false]"),
            );
        }
        sim.world.set(p(0, 2, 0), NEEDLE);
        for u in 0..=3 {
            sim.world.set(
                p(u, 2, -4),
                &format!(
                    "spruce_leaves[distance={},persistent=false,waterlogged=false]",
                    u + 1
                ),
            );
        }
        for v in 0..=2 {
            sim.world.set(p(2, v, -7), "grass_block");
        }
        (sim.snapshot(), sim.world, p(2, 1, -6))
    }

    #[test]
    fn rotated_spruce_shelf_descends_to_ground_without_chopping() {
        for (x, z) in SIDES {
            let (mut s, w, end) = shelf(x, z);
            let mut drops = 0;
            for _ in 0..5 {
                let m = spruce_exit(&s, &w).expect("connected dry shelf");
                assert_eq!(m.from, s.feet());
                assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                assert!((0..=3).contains(&(m.from.y - m.to.y)));
                drops += usize::from(m.kind == MoveKind::Fall);
                s.pos = m.to.bottom_center();
            }
            assert_eq!(s.feet(), end);
            assert_eq!(drops, 2);
        }
    }

    #[test]
    fn crown_exit_rechecks_anchor_clearance_and_safe_runout() {
        let (mut s, w, end) = shelf(1, 0);
        for (p, id) in [
            (end.offset(-3, 2, 1), "air"),
            (end.offset(0, 2, 1), DECAY),
            (end.offset(1, 2, 1), "air"),
            (end.offset(0, 4, 1), "water"),
            (end.offset(0, -1, -1), "air"),
            (end, "lava"),
        ] {
            let mut bad = w.clone();
            bad.set(p, id);
            assert!(spruce_exit(&s, &bad).is_none(), "{p:?} {id}");
        }
        s.inventory[0] = None;
        assert!(spruce_exit(&s, &w).is_none());
    }

    fn giant() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 90., 0.5));
        sim.give(0, "wooden_pickaxe", 1);
        for x in 0..=1 {
            for z in 0..=1 {
                for y in 64..90 {
                    sim.world.set(BlockPos::new(x, y, z), SPRUCE);
                }
            }
            sim.world.set(BlockPos::new(x, 89, 2), NEEDLE);
        }
        (sim.snapshot(), sim.world)
    }

    #[test]
    fn giant_spruce_descends_alternating_treads_without_cutting_either_support() {
        let (mut s, mut w) = giant();
        for n in 1..=25 {
            let m = descent(&s, &w).expect("continuous pair up to crown");
            assert_eq!(m.kind, MoveKind::Descend);
            assert_eq!(m.to, BlockPos::new(n % 2, 90 - n, 0));
            assert!(m.place.is_none() && !m.sprint);
            assert_eq!(m.breaks.last(), Some(&m.to));
            for p in m.breaks {
                assert!(upright_spruce(&w, p));
                assert_eq!(p.z, 0);
                assert_ne!(p, s.feet().down());
                w.set(p, "air");
            }
            assert!(upright_spruce(&w, m.to.down()));
            let resumed = descent(&s, &w).expect("resume after confirmed cuts");
            assert!(resumed.breaks.is_empty());
            assert_eq!(resumed.to, m.to);
            s.pos = m.to.bottom_center();
        }
        assert!(descent(&s, &w).is_none(), "stop above soil");
    }

    #[test]
    fn giant_spruce_requires_verified_trunk_crown_and_dry_footing() {
        let (mut s, w) = giant();
        let to = s.feet().offset(1, -1, 0);
        for (p, block) in [
            (to.down(), "air"),
            (to.down(), "lava"),
            (to.down(), "gravel"),
            (to.down(), "spruce_log[axis=x]"),
            (to.offset(0, 0, 1), "air"),
            (
                to.offset(0, 0, 2),
                "spruce_leaves[distance=1,persistent=true]",
            ),
            (to.up(), "chest"),
            (to.up().up(), SPRUCE),
            (to.offset(1, 0, 0), "water"),
        ] {
            let mut test = w.clone();
            test.set(p, block);
            assert!(descent(&s, &test).is_none(), "{p:?} {block}");
        }
        s.pos.x = 0.8;
        assert!(descent(&s, &w).is_none(), "heel over next cut");
    }

    #[test]
    fn giant_spruce_approach_crosses_anchored_leaves_before_cutting_logs() {
        let (mut s, mut w) = giant();
        s.pos.x = -2.5;
        for d in 1..=3 {
            let p = BlockPos::new(-d, 89, 0);
            w.set(
                p,
                &format!("spruce_leaves[distance={d},persistent=false,waterlogged=false]"),
            );
            if d < 3 {
                w.set(p.up(), NEEDLE);
            }
        }
        for x in -2..=0 {
            let m = descent(&s, &w).expect("approach verified staircase");
            assert_eq!(m.to, BlockPos::new(x, 90, 0));
            for p in m.breaks {
                assert!(natural(&w, p).is_some());
                w.set(p, "air");
            }
            s.pos = m.to.bottom_center();
        }
        assert_eq!(descent(&s, &w).unwrap().to, BlockPos::new(1, 89, 0));
    }

    fn ridge(dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 65., 0.5));
        let s = sim.snapshot();
        let mut w = sim.world;
        let f = s.feet().down();
        let to = f.offset(dx, 0, dz);
        w.set(f, LEAF);
        w.set(f.offset(-dx, 0, -dz), "poplar_log");
        for sign in [-1, 1] {
            w.set(f.offset(dz * sign, -1, dx * sign), "air");
        }
        w.set(to.down(), "grass_block");
        for p in [to, to.up(), to.up().up()] {
            w.set(p, ORANGE);
        }
        (s, w, to)
    }

    // A cropped natural oak crown. Digits are observed leaf distances,
    // # is the main trunk, = is a lateral branch. Ground is far below
    // every landing, so leaving the canopy blindly is not an option.
    #[test]
    fn tall_oak_reaches_a_supported_pickup_stance_through_a_hollow_crown() {
        let layers = [
            [".......", ".....=.", ".....=.", ".....#.", "......."],
            ["....1=1", ".....1.", ".......", ".....#.", "......="],
            ["...2212", "...1223", "...=112", "....=#.", "......."],
            ["...3323", "..12323", ".1=1212", "..1..#.", "......4"],
            [".434434", "4323434", "3212..3", "43234.4", ".434.65"],
            [".545545", "543454.", "4323...", "5434565", ".5456.6"],
            [".656...", "654565.", "54345..", "65456.6", ".656.7."],
            [".......", "..5..6.", ".54567.", "..56...", "......."],
        ];
        for (dx, dz) in SIDES {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 90., 0.5));
            let mut s = sim.snapshot();
            let start = s.feet();
            let at = |x, y, z| start.offset(x * dx - z * dz, y, x * dz + z * dx);
            for (y, layer) in layers.iter().enumerate() {
                for (z, row) in layer.iter().enumerate() {
                    for (x, c) in row.chars().enumerate() {
                        let id = match c {
                            '.' => continue,
                            '#' => "oak_log[axis=y]".to_owned(),
                            '=' => "oak_log[axis=x]".to_owned(),
                            _ => format!("oak_leaves[distance={c},persistent=false,waterlogged=false]"),
                        };
                        sim.world
                            .set(at(x as i32 - 1, y as i32 - 7, z as i32 - 4), &id);
                    }
                }
            }
            let t = at(4, -4, -1);
            assert!(trunk_step(&s, &sim.world, &["birch_log"]).is_none());
            let mut visited = vec![start];
            for _ in 0..7 {
                let m = trunk_step(&s, &sim.world, &["oak_log"]).expect("route to supported trunk");
                assert!(!visited.contains(&m.to));
                assert!(matches!(m.kind, MoveKind::Traverse | MoveKind::Descend));
                assert!(m.place.is_none() && !m.sprint);
                for &cut in &m.breaks {
                    assert_ne!(cut, s.feet().down());
                    assert!(natural(&sim.world, cut).is_some());
                    sim.world.set(cut, "air");
                }
                s.pos = m.to.bottom_center();
                visited.push(m.to);
                if m.to.y == t.y && m.to.dist_sqr(t) == 1 {
                    break;
                }
            }
            assert_eq!(s.feet().y, t.y);
            assert_eq!(s.feet().dist_sqr(t), 1);
            assert!(interact::exposed_hit(&sim.world, s.eye(), t).is_some());
            let floor = s.feet().down();
            assert!(branch(&sim.world.block(floor).unwrap()) || anchored(&sim.world, floor, &[t]));
        }
    }

    #[test]
    fn restart_on_a_giant_spruce_exposes_a_log_without_cutting_its_support() {
        let leaf = |d| format!("spruce_leaves[distance={d},persistent=false,waterlogged=false]");
        for (x, z) in SIDES {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 90., 0.5));
            let mut s = sim.snapshot();
            let w = &mut sim.world;
            let start = s.feet();
            let at = |n| start.offset(n * x, 0, n * z);
            for n in 0..3 {
                w.set(at(n).down(), &leaf(3 - n));
                if n > 0 {
                    w.set(at(n), &leaf(3 - n));
                }
            }
            for y in -6..=0 {
                w.set(at(3).offset(0, y, 0), "spruce_log");
            }
            let ids = ["minecraft:spruce_log"];
            assert!(trunk_step(&s, w, &["oak_log"]).is_none());
            let mut wet = w.clone();
            wet.set(at(2).up(), "water");
            assert!(trunk_step(&s, &wet, &ids).is_none());
            for n in 1..=2 {
                let step = trunk_step(&s, w, &ids).expect("approach mature trunk");
                assert_eq!(step.to, at(n));
                assert_eq!(step.breaks, [at(n)]);
                w.set(at(n), "air");
                s.pos = step.to.bottom_center();
            }
            assert!(interact::exposed_hit(w, s.eye(), at(3)).is_some());
            assert!(anchored(w, at(2).down(), &[at(3)]));
            assert_eq!(w.block(at(3)).unwrap().id, "spruce_log");
        }
    }

    #[test]
    fn hollow_crown_crosses_a_branch_only_toward_a_verified_lower_tread() {
        for (dx, dz) in SIDES {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 70., 0.5));
            let mut s = sim.snapshot();
            let w = &mut sim.world;
            let f = s.feet().down();
            let at = |n| f.offset(n * dx, 0, n * dz);
            w.set(f, LEAF);
            w.set(at(1), "poplar_log");
            w.set(at(2), LEAF);
            for p in [at(1).up(), at(2).up(), at(2).up().up(), at(3).up()] {
                w.set(p, ORANGE);
            }
            w.set(at(3).down(), LEAF);
            assert!(descent(&s, w).is_none(), "unanchored landing");
            w.set(at(4).down(), "poplar_log");
            let mut blocked = w.clone();
            blocked.set(at(2).up(), "chest");
            assert!(descent(&s, &blocked).is_none());
            for n in 1..=3 {
                let m = descent(&s, w).expect("newly verified branch step");
                assert_eq!(m.to, if n == 3 { at(n) } else { at(n).up() });
                for p in m.breaks {
                    assert!(natural(w, p).is_some());
                    assert_ne!(p, s.feet().down());
                    w.set(p, "air");
                }
                s.pos = m.to.bottom_center();
            }
        }
    }

    #[test]
    fn cuts_only_the_adjacent_column_top_first() {
        for (x, z) in SIDES {
            let (s, w, to) = ridge(x, z);
            let m = descent(&s, &w).unwrap();
            assert_eq!((m.kind, m.from, m.to), (MoveKind::Descend, s.feet(), to));
            assert_eq!(m.breaks, [to.up().up(), to.up(), to]);
            assert!(!m.breaks.contains(&s.feet().down()) && m.place.is_none() && !m.sprint);
        }
    }

    #[test]
    fn prefers_soil_and_checks_the_lower_leaf_after_cuts() {
        let (s, mut w, to) = ridge(1, 0);
        let other = s.feet().offset(0, -1, 1);
        w.set(other.down(), LEAF);
        w.set(other.down().offset(0, 0, 1), "poplar_log");
        assert_eq!(descent(&s, &w).unwrap().to, to);
        w.set(to.down(), "air");
        let m = descent(&s, &w).unwrap();
        assert!(m.to == other && m.breaks.is_empty());
        w.set(other.down().offset(0, 0, 1), "air");
        assert!(descent(&s, &w).is_none());
    }

    #[test]
    fn no_unstable_wet_placed_or_unloaded_edits() {
        let (s, w, to) = ridge(1, 0);
        for (p, id) in [
            (to, "poplar_log"),
            (to, "oak_leaves"),
            (to, "oak_leaves[persistent=true,distance=1]"),
            (
                to,
                "oak_leaves[persistent=false,distance=2,waterlogged=true]",
            ),
            (to.down(), "water"),
            (to.down(), "gravel"),
            (to.down(), "air"),
            (to.up(), "chest"),
            (to.up().up().up(), "sand"),
            (to.offset(0, 0, 1), "lava"),
        ] {
            let mut test = w.clone();
            test.set(p, id);
            assert!(descent(&s, &test).is_none(), "{p:?} {id}");
        }
        let mut limited = w;
        limited.limit = 1;
        assert!(descent(&s, &limited).is_none());
    }

    #[test]
    fn refuses_to_disconnect_current_footing_or_cut_under_a_heel() {
        let (mut s, mut w, to) = ridge(1, 0);
        s.pos.x = 0.76;
        assert!(descent(&s, &w).is_none());
        s.pos.x = 0.5;
        w.set(s.feet().offset(-1, -1, 0), "stone");
        w.set(s.feet().down(), ORANGE);
        w.set(to, LEAF);
        w.set(to.offset(1, 0, 0), "poplar_log");
        assert!(descent(&s, &w).is_none());
    }
}
