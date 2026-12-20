//! Move within the progression survey's radius without breaking the desired ore.
//! Use the existing pinned staircase controller for changes in elevation.
pub(super) mod archer;
mod shoulder;
pub(super) mod shelf;
pub(super) use shoulder::iron_shoulder;
use super::*;
use crate::path::{PathContext, cost::INF};

const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
const ORE_LIMIT: usize = 48;

fn footing(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && b.standable() && !b.falls && !b.climbable && !b.is_water())
}

// A reversal can remove the previous flight's first tread even when the
// new endpoint is a fresh column. This matters for level tunnels too:
// the riser's support is at the same height as our feet. Recognize a
// walkable riser backed by a second (possibly turning) step, or by a
// recent higher survey on this line. Never infer a stair from history alone.
fn return_riser(
    w: &dyn BlockView,
    origin: BlockPos,
    dx: i32,
    dz: i32,
    recent: &[BlockPos],
) -> bool {
    let open = |q| {
        w.block(q)
            .is_some_and(|b| b.passable() && !b.is_water() && !b.climbable)
    };
    let tread = |q: BlockPos| footing(w, q.down()) && open(q) && open(q.up());
    let first = origin.offset(dx, 1, dz);
    if !tread(first) || !open(origin.up().up()) {
        return false;
    }
    recent.iter().any(|p| {
        let rise = p.y - origin.y;
        rise > 0 && origin.offset(dx * rise, rise, dz * rise) == *p
    }) || (open(first.up().up()) && AXES.into_iter().any(|(x, z)| tread(first.offset(x, 1, z))))
}

// A descent back into the last level tunnel mines its first floor block.
// The following step then takes a second floor block, leaving a two-high
// lip under the return route. A level walk along it is still permitted.
fn return_hall(w: &dyn BlockView, origin: BlockPos, dx: i32, dz: i32, recent: &[BlockPos]) -> bool {
    let Some(&previous) = recent.iter().rev().find(|&&p| p != origin) else {
        return false;
    };
    let span = (previous.x - origin.x).abs() + (previous.z - origin.z).abs();
    (1..=5).contains(&span) && origin.offset(dx * span, 0, dz * span) == previous
        && (1..=span).all(|i| {
            let q = origin.offset(i * dx, 0, i * dz);
            footing(w, q.down()) && [q, q.up()].into_iter().all(|p| {
                w.block(p).is_some_and(|b| b.passable() && !b.is_water() && !b.dangerous)
            })
        })
}

// clear_cost already rejects fluids and falling ceilings over solid cuts.
// Also protect attached ladders and avoid walking beside hazards in open air.
fn dry_sides(w: &dyn BlockView, p: BlockPos) -> bool {
    AXES.into_iter().all(|(dx, dz)| {
        w.block(p.offset(dx, 0, dz))
            .is_some_and(|b| !b.dangerous && !b.is_water() && !b.climbable)
    })
}

// Forecast only the one cut under consideration. A shooter in an
// unrelated chamber must not veto an entire mineral layer, but a wall
// that is about to be removed cannot be counted as cover.
pub(crate) fn cave_exposure(s: &Snapshot, w: &dyn BlockView, to: BlockPos) -> bool {
    struct Opening<'a>(&'a dyn BlockView, BlockPos);
    impl BlockView for Opening<'_> {
        fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
            if p.x == self.1.x && p.z == self.1.z && (0..=2).contains(&(p.y - self.1.y)) {
                Some(crate::blocks::BlockInfo::air())
            } else {
                self.0.block(p)
            }
        }
    }
    let eye = to.bottom_center().add(Vec3::new(0., 1.62, 0.));
    s.entities.iter().filter(|e| e.alive && e.hostile && !e.is_player
        && e.pos.is_finite() && e.health.is_none_or(|hp| hp > 0.))
        .any(|e| {
            let range = match e.short_kind() {
                "skeleton" | "stray" | "bogged" | "witch" | "pillager" => 16.,
                _ => 8.,
            };
            e.pos.distance_sqr(to.center()) < range*range
                && crate::combat::line_of_sight(&Opening(w,to), eye, e.eye())
        })
}

// At an open cave or cliff, the local seam probe stops at ten blocks.
// Look along four straight walkable lanes for a directly visible iron
// face. Five steps must bring it into the ordinary seam survey. Stop at
// the first obstruction and never excavate to reveal a distant target.
fn visible_iron_leg(s: &Snapshot, ctx: &PathContext<'_>, ids: &[&str], recent: &[BlockPos]) -> Option<BlockPos> {
    let w = ctx.world;
    let f = s.feet();
    let mut best = None;
    for (dx, dz) in AXES {
        let end = f.offset(5 * dx, 0, 5 * dz);
        if recent.iter().any(|&p| p != f && p.dist_sqr(end) <= 4) {
            continue;
        }
        for i in 1..=15 {
            let q = f.offset(i * dx, 0, i * dz);
            if !footing(w, q.down()) || s.entities.iter().any(|e|
                e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(q.center()) < 36.)
            {
                break;
            }
            if i > 10 {
                for side in [0, -1, 1] {
                    let face = q.offset(side * dz, 0, side * dx);
                    for p in [face, face.up()] {
                        if !w.block(p).is_some_and(|b| ids.contains(&b.id.as_str()) && b.breakable())
                            || !footing(w, p.down()) || !dry_sides(w, p) || ctx.clear_cost(p) >= INF
                            || recent.iter().any(|&v| v != f && v.dist_sqr(p) <= end.dist_sqr(p))
                            || !crate::clear_area::visible_target(w, s.eye(), p)
                        {
                            continue;
                        }
                        let rank = (f.dist_sqr(p), end);
                        if best.is_none_or(|old| rank < old) { best = Some(rank); }
                    }
                }
            }
            if [q, q.up()].into_iter().any(|p| !w.block(p).is_some_and(|b|
                b.passable() && !b.dangerous && !b.climbable && !b.is_water()) || !dry_sides(w, p))
            {
                break;
            }
        }
    }
    best.map(|(_, q)| q)
}

fn seams(
    ctx: &PathContext<'_>,
    origin: BlockPos,
    ids: &[&str],
    recent: &[BlockPos],
) -> Vec<Vec<(BlockPos, i64)>> {
    let w = ctx.world;
    let mut ore = std::collections::BinaryHeap::with_capacity(ORE_LIMIT + 1);
    // The progression planner already handled the inner six blocks.
    // Probe the same outer shell once. Never request chunks or use a seed.
    for y in -7..=3 {
        for x in -10..=10 {
            for z in -10..=10 {
                let p = origin.offset(x, y, z);
                let d = origin.dist_sqr(p);
                if (37..=110).contains(&d)
                    && p.y > w.min_y() + 4
                    && p.y < w.max_y()
                    // Successive stairs overlap earlier surveys. Exclude
                    // rejected cells before fetching their block state.
                    && recent.iter().all(|q| q.dist_sqr(p) > 36)
                    && w.block(p)
                        .is_some_and(|b| ids.contains(&b.id.as_str()) && b.breakable())
                {
                    ore.push((d, p));
                    if ore.len() > ORE_LIMIT {
                        ore.pop();
                    }
                }
            }
        }
    }
    // Bound expensive clearance checks even on artificial solid-ore maps.
    // Score only safe members, including mixed stone/deepslate veins.
    let mut remaining: std::collections::BTreeSet<_> = ore
        .into_iter()
        .map(|(_, p)| p)
        .filter(|&p| footing(w, p.down()) && dry_sides(w, p) && ctx.clear_cost(p) < INF)
        .collect();
    let mut targets = Vec::new();
    while let Some(first) = remaining.pop_first() {
        let mut vein = vec![first];
        let mut i = 0;
        while i < vein.len() {
            let p = vein[i];
            i += 1;
            for q in AXES
                .map(|(dx, dz)| p.offset(dx, 0, dz))
                .into_iter()
                .chain([p.up(), p.down()])
            {
                if remaining.remove(&q) {
                    vein.push(q);
                }
            }
        }
        // A partial approach must beat every previous survey stance.
        targets.push(vein.into_iter().map(|p| {
            let closest = recent.iter().fold(origin.dist_sqr(p), |d, q| d.min(q.dist_sqr(p)));
            (p, closest)
        }).collect());
    }
    targets
}

// A compact vein two blocks off the shaft may also be the floor of the
// only direct stair. Stop level with its upper face, leaving one dry wall
// between player and ore. Shaft safety and scaffold funding are separate
// campaign checks. The next mission must observe the actual seam again.
pub(super) fn shaft_face(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    recent: &[BlockPos],
) -> Option<BlockPos> {
    let f = s.feet();
    if !ids.contains(&"iron_ore")
        || !s.integrated
        || s.creative
        || s.using_item
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.fuse_lit || e.targeting_me)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
        || !s.inventory.iter().take(36).any(|slot| slot.as_ref().is_none_or(|it|
            it.short() == "raw_iron" && it.count < 64))
    {
        return None;
    }
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    let iron = |p| {
        w.block(p).is_some_and(|b| {
            ids.contains(&b.id.as_str())
                && matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore")
                && b.breakable()
        })
    };
    let rock = |p| {
        w.block(p).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.falls
                && !b.unsafe_floor
                && !b.dangerous
                && matches!(
                    b.id.as_str(),
                    "stone" | "deepslate" | "diorite" | "granite" | "andesite" | "tuff" | "calcite"
                )
        })
    };
    for depth in 2..=4 {
        let base = f.offset(0, -depth, 0);
        for (dx, dz) in AXES {
            let side = base.offset(dx, 0, dz);
            let ore = side.offset(dx, 0, dz);
            if !iron(ore)
                || !AXES.into_iter().any(|(x, z)| iron(ore.offset(x, 0, z)))
                || recent
                    .iter()
                    .any(|&p| p != f && p.y <= f.y && p.dist_sqr(ore) <= 36)
                || !rock(side.down())
                || !footing(w, ore.down())
                || !dry_sides(w, ore)
                || ctx.clear_cost(ore) >= INF
                || cave_exposure(s, w, ore)
                || ![side, side.up(), ore.up()]
                    .into_iter()
                    .all(|p| rock(p) && dry_sides(w, p) && ctx.clear_cost(p) < INF)
                || !rock(side.up().up())
                || !rock(ore.up().up())
                || cave_exposure(s, w, side)
            {
                continue;
            }
            // Reserve the shaft, both wall cuts, head clearance, one
            // harvest, and the usual three uses on the actual chosen pick.
            let item = w
                .block(ore)
                .and_then(|b| inventory::best_tool_for(s, &b))
                .and_then(|i| s.item(i));
            if item.is_some_and(|it| {
                matches!(
                    it.short(),
                    "stone_pickaxe"
                        | "copper_pickaxe"
                        | "iron_pickaxe"
                        | "diamond_pickaxe"
                        | "netherite_pickaxe"
                ) && it.durability_left().is_some_and(|n| n >= depth as u32 + 7)
            }) {
                return Some(base);
            }
        }
    }
    None
}

// A level approach can bring an entire seam just inside the six-block
// survey, but the gatherer's bounded route can still miss a buried corner.
// Line up with it, then permit one perpendicular leg to the lip if it
// remains buried. Never remove the floor of an earlier tunnel.
fn iron_corner(
    s: &Snapshot, ctx: &PathContext<'_>, ids: &[&str], recent: &[BlockPos], remaining: u32,
) -> Option<BlockPos> {
    let f = s.feet();
    let last = *recent.iter().rev().find(|&&p|p != f)?;
    let descended = last.y > f.y;
    if !descended && (last.y != f.y || !(4..=25).contains(&last.dist_sqr(f))
        || (last.x != f.x && last.z != f.z))
    { return None; }
    let w = ctx.world;
    let safe = |q: BlockPos| dry_sides(w,q) && ctx.clear_cost(q) < INF
        && !s.entities.iter().any(|e|e.alive && (e.hostile || e.targeting_me || e.fuse_lit || e.is_player)
            && e.pos.distance_sqr(q.center()) < 36.);
    let iron = |q: BlockPos| w.block(q).is_some_and(|b| ids.contains(&b.id.as_str())
        && matches!(b.id.as_str(),"iron_ore"|"deepslate_iron_ore") && b.breakable());
    let clear = |q: BlockPos| w.block(q).is_some_and(|b| !b.falls && !b.climbable && !b.dangerous
        && (b.is_air() || matches!(b.id.as_str(),"stone"|"deepslate"|"andesite"|"granite"|
            "diorite"|"calcite"|"tuff"|"dirt")) && safe(q));
    let tread = |q: BlockPos| footing(w,q.down()) && !iron(q.down()) && clear(q) && clear(q.up())
        && w.block(q.up().up()).is_some_and(|b|!b.falls && !b.dangerous && !b.is_water());
    let mineable = |ore: BlockPos| {
        iron(ore) && footing(w, ore.down()) && safe(ore)
            && w.block(ore).and_then(|b| inventory::best_tool_for(s, &b))
                .and_then(|i| s.item(i)).is_some_and(|it| matches!(it.short(),
                    "stone_pickaxe" | "copper_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe"))
            && AXES.iter().any(|&(x,z)| iron(ore.offset(x,0,z)))
            && clear(ore.up()) && clear(ore.up().up())
    };
    let mut best = None;
    for (dx,dz) in AXES {
        if return_riser(w,f,dx,dz,recent) || return_hall(w,f,dx,dz,recent) { continue; }
        // A stair or shaft can pass through the survey radius of a rich seam
        // before reaching its elevation. Try a short straight gallery to an
        // adjacent face. Only forgive overlap with the immediately preceding
        // higher survey, and only if descending actually brought us closer.
        if descended {
            for i in 2..=5 {
                if remaining < (2*i+4) as u32 { break; }
                let end = f.offset(dx*i,0,dz*i);
                if recent.iter().any(|&p| p != f && p.dist_sqr(end) <= 4) { continue; }
                for (x,z) in [(dx,dz),(dz,-dx),(-dz,dx)] {
                    let ore = end.offset(x,0,z);
                    let d = f.dist_sqr(ore);
                    if d > 36 || last.dist_sqr(ore) <= d
                        || recent.iter().any(|&p| p != f && p != last && p.dist_sqr(ore) <= 36)
                        || !mineable(ore)
                        || !(1..=i).all(|n| {
                            let q = f.offset(dx*n,0,dz*n);
                            tread(q) && !cave_exposure(s,w,q)
                        })
                    { continue; }
                    let rank = (i,0,end);
                    if best.is_none_or(|old| rank < old) { best=Some(rank); }
                }
            }
            continue;
        }
        // A three-cell buried approach can still exceed the gatherer's
        // search budget after the first turn. Only finish a fresh corner,
        // never an older rejected vein. Stop beside, not on top of, the ore.
        if (last.x - f.x) * dx + (last.z - f.z) * dz == 0
            && recent.iter().any(|&p| p != f && p != last)
        {
            for j in 2..=3 {
                let ore = f.offset(dx*j, -1, dz*j);
                let lip = f.offset(dx*(j-1), 0, dz*(j-1));
                if remaining >= (2*j+5) as u32
                    && !recent.iter().any(|&p| p == lip || p != f && p != last && p.dist_sqr(ore) <= 36)
                    && mineable(ore) && (1..j).all(|n| tread(f.offset(dx*n,0,dz*n)))
                    && clear(lip.down()) && footing(w, lip.down().down())
                {
                    return Some(lip);
                }
            }
        }
        for i in 2..=4 {
            let end = f.offset(dx*i,0,dz*i);
            if recent.iter().any(|&p|p!=f && p.dist_sqr(end)<=4) { continue; }
            for side in [-1,1] {
                let at = |j| end.offset(side*dz*j,0,-side*dx*j);
                // A level survey can reveal a cluster two blocks around a
                // turn. An earlier gather may have seen it from above,
                // but a dry level approach has no underfoot cut. Only accept
                // a new face outside the last level survey. Every earlier
                // same/lower survey still vetoes it, as do return treads.
                // Stop at the corner and let pinned gathering validate the
                // final one-cell side step against the actual new terrain.
                let face = at(2);
                if remaining >= (2 * (i + 1) + 4) as u32
                    && last.dist_sqr(face) > 36
                    && recent.iter().all(|&p| p == f || p.y > f.y || p.dist_sqr(face) > 36)
                    && !recent.contains(&face.up()) && mineable(face)
                    && !cave_exposure(s, w, face)
                    && (1..=i).all(|n| {
                        let q = f.offset(dx*n, 0, dz*n);
                        tread(q) && !cave_exposure(s, w, q)
                            && recent.iter().all(|&p| p.down() != q && p.down() != q.up())
                    })
                    && tread(at(1)) && !cave_exposure(s, w, at(1))
                    && recent.iter().all(|&p| p.down() != at(1) && p.down() != at(1).up())
                {
                    let rank = (i + 1, 1, end);
                    if best.is_none_or(|old| rank < old) { best = Some(rank); }
                }
                for j in 2..=3 {
                    let ore = at(j).down();
                    // Two blocks per level step, one landing cut, one ore,
                    // and the three ordinary reserved tool uses.
                    if remaining < (2*(i+j)+5) as u32
                        || recent.iter().any(|&p| p != f && p != last && p.dist_sqr(ore) <= 36)
                        || !mineable(ore)
                    { continue; }
                    // A short level approach can expose the far half of a
                    // cluster. The near face is cheaper than tunnelling all
                    // the way past it. Require newly observed backing ore,
                    // continued forward progress and a one-step side lip.
                    if last.dist_sqr(ore) <= 36 {
                        let backing = ore.offset(dx,0,dz);
                        if j != 2 || (f.x-last.x)*dx + (f.z-last.z)*dz <= 0
                            || f.dist_sqr(backing) > 36
                            || recent.iter().any(|&p| p != f && p.dist_sqr(backing) <= 36)
                            || !iron(backing) || cave_exposure(s,w,ore)
                            || (1..=i).map(|n| f.offset(dx*n,0,dz*n)).chain([at(1)]).any(|p|
                                cave_exposure(s,w,p) || recent.iter().any(|v| v.down()==p || v.down()==p.up()))
                        { continue; }
                    }
                    if !(1..=i).all(|n| tread(f.offset(dx*n,0,dz*n)))
                        || !(1..j).all(|n| tread(at(n)))
                        || !clear(at(j-1).down()) || !footing(w,at(j-1).down().down())
                    { continue; }
                    let rank = (i+j,j,end);
                    if best.is_none_or(|old| rank < old) { best=Some(rank); }
                }
            }
        }
    }
    best.map(|(_,_,end)|end)
}

// A survey can report iron three or four levels below the last landing
// while the ordinary gather planner cannot prove a route to it within its
// search budget. Before writing off the entire inner sphere, check only
// the edge of an already validated new stair. The side cell must let us
// reach the ore at its own elevation without cutting a return tread.
fn iron_at_landing(
    s: &Snapshot,
    ctx: &PathContext<'_>,
    to: BlockPos,
    axis: (i32, i32),
    ids: &[&str],
    recent: &[BlockPos],
) -> Option<i32> {
    let origin = s.feet();
    let w = ctx.world;
    let (dx, dz) = axis;
    let safe = |p: BlockPos| {
        footing(w, p.down()) && dry_sides(w, p) && ctx.clear_cost(p) < INF
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(p.center()) < 36.)
    };
    let short_leg = origin.y - to.y == 2;
    let iron = |p: BlockPos| w.block(p).is_some_and(|b| ids.contains(&b.id.as_str())
        && matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore"));
    let fresh_ore = |p: BlockPos| {
        origin.dist_sqr(p) <= 36
            && recent.iter().all(|&v| v == origin || v.dist_sqr(p) > 36)
            && iron(p)
            && (!short_leg || AXES.into_iter().any(|(x,z)| iron(p.offset(x,0,z))))
            && safe(p)
    };
    // Never inspect the axis behind us: the last stair rests there.
    if fresh_ore(to.offset(dx, 0, dz)) {
        return Some(0);
    }
    let mut best = None;
    for sign in [-1, 1] {
        let side = to.offset(sign * dz, 0, -sign * dx);
        if fresh_ore(side) {
            return Some(0);
        }
        if short_leg || ![-1, 1].into_iter().any(|i| fresh_ore(side.offset(i * dx, 0, i * dz))) {
            continue;
        }
        if !safe(side) || !dry_sides(w, side.up()) {
            continue;
        }
        let mut extra = 0;
        if [side, side.up()].into_iter().all(|p| w.block(p).is_some_and(|b| {
            if b.passable() {
                return !b.dangerous && !b.climbable && !b.is_water();
            }
            extra += 1;
            !b.falls && matches!(b.id.as_str(), "stone" | "deepslate" | "granite"
                | "diorite" | "andesite" | "tuff" | "calcite" | "dirt")
                && ctx.clear_cost(p) < INF
        })) {
            best = Some(extra.min(best.unwrap_or(2)));
        }
    }
    best
}

#[cfg(test)]
fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
) -> Option<(Goal, &'static str)> {
    unvisited_route(s, w, ids, dig, heading, &[])
}

#[cfg(test)]
pub(super) fn unvisited_route(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
    recent: &[BlockPos],
) -> Option<(Goal, &'static str)> {
    survey(s,w,ids,dig,heading,recent,&mut false)
}

pub(super) fn survey(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
    recent: &[BlockPos],
    blind_descent: &mut bool,
) -> Option<(Goal, &'static str)> {
    *blind_descent = false;
    let (tier, level) = if ids.contains(&"iron_ore") {
        (2, 16)
    } else if ids.contains(&"diamond_ore") {
        (3, -52)
    } else if ids.contains(&"coal_ore") {
        (1, 64)
    } else {
        return None;
    };
    if !dig
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.vehicle.is_some()
        || s.health < 12.
        || s.food < 12
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
    {
        return None;
    }
    // Progression replaces tools at three remaining uses. Keep shorter cuts
    // available until then, reserving one use for a newly exposed vein.
    let remaining = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter_map(|it| {
            let rank = match it.short() {
                "wooden_pickaxe" => 1,
                "stone_pickaxe" | "copper_pickaxe" => 2,
                "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe" => 3,
                _ => 0,
            };
            (rank >= tier).then(|| it.durability_left()).flatten()
        })
        .max()
        .filter(|&n| n > 3)?;

    let origin = s.feet();
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    if !footing(w, origin.down())
        || [origin, origin.up()].iter().any(|&p| {
            w.block(p)
                .is_none_or(|b| b.climbable || !b.passable() || b.is_water())
        })
    {
        return None;
    }
    // Mining has already tested the inner survey at each of these
    // stances. Do not alternate between two rejected seams forever.
    let targets = seams(&ctx, origin, ids, recent);
    if tier == 2 && targets.is_empty() && remaining >= 8
        && let Some(end) = visible_iron_leg(s, &ctx, ids, recent)
    {
        return Some((Goal::Block(end), "prospect_level"));
    }
    let default_descent = origin.y > level + 2 && (tier == 3 || origin.y < 120);
    let mut best = None;
    let mut fallback = None;
    let mut landing = None;
    let new_iron_layer = tier == 2 && recent.iter().rev().find(|&&v| v != origin)
        .is_some_and(|v| v.y > origin.y);
    let preserve = AXES.map(|(dx, dz)| return_riser(w, origin, dx, dz, recent));
    // Validate each corridor only once, then compare all veins against
    // those same endpoints. A blocked nearest ore cannot mask a safe vein.
    for descend in [false, true] {
        if targets.is_empty() && descend != default_descent {
            continue;
        }
        let depth = if descend { 4 } else { 5 };
        let depth = depth.min(((remaining - 1) / if descend { 3 } else { 2 }) as i32);
        for n in 0..4 {
            let axis = ((heading / 5) as usize + n) % 4;
            if preserve[axis] {
                continue;
            }
            let (dx, dz) = AXES[axis];
            if descend && return_hall(w, origin, dx, dz, recent) {
                continue;
            }
            let mut cuts = 0;
            let mut preserve_ore = new_iron_layer && descend;
            for i in 1..=depth {
                let to = origin.offset(dx * i, if descend { -i } else { 0 }, dz * i);
                if to.y <= w.min_y() + 4
                    || !footing(w, to.down())
                    // Mission safety uses feet, not the block center. An
                    // open lower tread inside that radius sends us right
                    // back up even behind a solid wall.
                    || descend && archer::unsafe_landing(s,to)
                    || s.entities
                        .iter()
                        .any(|e| e.alive && e.hostile && e.pos.distance_sqr(to.center()) < 16.)
                {
                    break;
                }
                let mut cut = |q| {
                    w.block(q).is_some_and(|b| {
                        if b.falls || b.dangerous || b.is_water() || b.climbable || !dry_sides(w, q)
                        {
                            return false;
                        }
                        if b.passable() {
                            return true;
                        }
                        if !matches!(
                            b.id.as_str(),
                            "stone"
                                | "deepslate"
                                | "dirt"
                                | "grass_block"
                                | "andesite"
                                | "granite"
                                | "diorite"
                                | "tuff"
                                | "calcite"
                        ) && !(tier >= 2 && descend && remaining > 6
                            && matches!(b.id.as_str(), "sulfur" | "cinnabar")
                            && b.full() && b.standable() && b.breakable() && !b.avoid_break
                            && b.fluid == crate::blocks::Fluid::None)
                            || ctx.clear_cost(q) >= INF
                        {
                            return false;
                        }
                        cuts += 1;
                        true
                    })
                };
                if !cut(to) || !cut(to.up()) || descend && !cut(to.up().up())
                    || descend && cave_exposure(s, w, to)
                {
                    break;
                }
                // Do not direct the next gathering job onto an ore block
                // supporting this flight. Only a fresh lower layer qualifies.
                preserve_ore = preserve_ore && w.block(to.down())
                    .is_some_and(|b| !b.id.ends_with("_ore"));
                if preserve_ore && i >= 2 && recent.iter().all(|p| p.x != to.x || p.z != to.z)
                    && let Some(extra) = iron_at_landing(s, &ctx, to, (dx,dz), ids, recent)
                    && remaining >= (cuts + extra + 4) as u32
                {
                    let rank = (cuts + extra, extra, i);
                    if landing.is_none_or(|(old, _)| rank < old) {
                        landing = Some((rank, to));
                    }
                }
                if descend == default_descent && (!descend || i <= origin.y - level) {
                    // Do not return to a previous survey stance. Among equal
                    // legs avoid folding the stair back under its last flight.
                    let fresh = recent
                        .iter()
                        .filter(|&&p| p != origin)
                        .all(|p| p.dist_sqr(to) > 4);
                    let new_column = recent.iter().all(|p| p.x != to.x || p.z != to.z);
                    // A descent reaches a new layer even on open steps.
                    // On level ground prefer a fresh face to a return tunnel.
                    let rank = (
                        i,
                        new_column,
                        if descend { -cuts } else { i32::from(cuts > 0) },
                    );
                    if fresh && fallback.is_none_or(|(v, _, _)| rank > v) {
                        fallback = Some((rank, to, descend));
                    }
                }
                for vein in &targets {
                    // Only credit members brought into the inner survey by
                    // this approach. A connected tail can still be out of reach.
                    let mut surveyed = 0u32;
                    let mut candidate = None;
                    for &(p, closest) in vein {
                        let dist = to.dist_sqr(p);
                        // Keep the ore out from underfoot. An open ledge
                        // may step down beside a higher seam, but never
                        // dig below it just to get closer.
                        if dist >= closest
                            || (to.x == p.x && to.z == p.z && to.y > p.y)
                            || (descend && to.y < p.y && cuts > 0)
                        {
                            continue;
                        }
                        surveyed += u32::from(dist <= 36);
                        // Leave the last four blocks of level cuts to gathering.
                        let approach = if descend { dist } else { dist.max(16) };
                        let rank = (dist <= 36, -origin.dist_sqr(p) - approach, -dist, std::cmp::Reverse(p));
                        candidate = Some(candidate.map_or(rank, |old| rank.max(old)));
                    }
                    let Some((in_range, proximity, distance, ore)) = candidate else { continue };
                    // An extra member is worth about one block of travel
                    // at eight blocks out. Four cuts or return steps halve
                    // the credit, eight reduce it to a third. Reserve
                    // the final three uses as progression does. No new reads.
                    let available = remaining.saturating_sub(3 + cuts as u32);
                    let extra = surveyed.min(available).min(5).saturating_sub(1);
                    let effort = cuts + origin.y - to.y;
                    let bonus = 60 * i64::from(extra) / (4 + i64::from(effort));
                    let rank = (in_range, proximity + bonus - 2 * i64::from(cuts), distance, ore);
                    if best.is_none_or(|(v, _, _, _)| rank > v) {
                        best = Some((rank, to, descend, cuts));
                    }
                }
            }
        }
    }
    if tier==2 && !best.is_some_and(|((in_range,_,_,_),_,_,cuts)| in_range && cuts==0)
        && let Some(end) = iron_corner(s,&ctx,ids,recent,remaining)
    {
        return Some((Goal::Block(end),"prospect_level"));
    }
    // Keep a free walk into survey range or a cheaper direct approach.
    // Otherwise prefer a verified side stance over another partial leg.
    if let Some(((cost, _, _), end)) = landing
        && !best.is_some_and(|((in_range, _, neg_dist, _), _, _, cuts)|
            in_range && (cuts == 0 || neg_dist >= -4 && cuts <= cost))
    {
        return Some((Goal::Block(end), "stone_stair"));
    }
    // A shaft and a staircase reach the same layer but not the same seam.
    // Only an untargeted search for depth may change its horizontal endpoint.
    *blind_descent = best.is_none() && targets.is_empty() && fallback.is_some_and(|(_,_,down)| down);
    let best = best
        .map(|(_, p, down, _)| (down, p))
        .or_else(|| fallback.map(|(_, p, down)| (down, p)));
    best.map(|(descend, to)| {
        (
            Goal::Block(to),
            if descend {
                "stone_stair"
            } else {
                "prospect_level"
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    fn miner() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_pickaxe", 1);
        sim
    }
    #[test]
    fn a_single_stair_cut_must_not_open_a_firing_lane() {
        for (x,z) in AXES {
            let mut sim = miner();
            sim.pos.y = 50.;
            let origin = sim.snapshot().feet();
            sim.world.set(origin,"air");
            sim.world.set(origin.up(),"air");
            let toe = origin.offset(x,-1,z);
            let at = |i| toe.offset(x*i,0,z*i);
            for i in 1..=11 {
                for y in 0..=2 { sim.world.set(at(i).offset(0,y,0),"air"); }
            }
            let mut s = sim.snapshot();
            s.entities.push(crate::snapshot::EntityInfo {
                alive:true, hostile:true, kind:"skeleton".into(), height:1.9,
                pos:at(10).bottom_center(), ..Default::default()
            });
            assert!(cave_exposure(&s,&sim.world,toe));
            let (goal,mode) = route(&s,&sim.world,IRON,true,1).unwrap();
            assert_eq!(mode,"stone_stair");
            let Goal::Block(p)=goal else {panic!("expected stair")};
            assert!((p.x-origin.x)*x+(p.z-origin.z)*z<=0);
            sim.world.set(at(3).up(),"stone");
            assert!(!cave_exposure(&s,&sim.world,toe));
        }
    }

    #[test]
    fn approaches_ore_outside_survey() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(-8, 63, 0), "iron_ore");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, &["iron_ore"], true, 1).unwrap();
        assert_eq!(mode, "prospect_level");
        assert!(goal.is_in_goal(BlockPos::new(-5, 64, 0)));
    }
    const IRON: &[&str] = &["iron_ore", "deepslate_iron_ore"];

    fn ore_routes() -> Sim {
        let mut sim = miner();
        sim.world.set(BlockPos::new(7, 63, 0), "iron_ore");
        for (x, z) in [(-8, 0), (-8, 1), (-9, 0), (-9, 1)] {
            sim.world.set(
                BlockPos::new(x, 63, z),
                if x == -8 {
                    "iron_ore"
                } else {
                    "deepslate_iron_ore"
                },
            );
        }
        sim
    }

    #[test]
    fn a_previously_rejected_vein_does_not_pull_us_back() {
        let sim = ore_routes();
        let recent = [BlockPos::new(-5, 64, 0)];
        let (goal, _) =
            unvisited_route(&sim.snapshot(), &sim.world, IRON, true, 1, &recent).unwrap();
        assert!(goal.is_in_goal(BlockPos::new(5, 64, 0)));
    }

    #[test]
    fn rejected_dense_seam_cannot_hide_a_fresh_singleton() {
        let mut sim = miner();
        for x in 6..=8 {
            for y in 61..=66 {
                for z in -2..=2 {
                    sim.world.set(BlockPos::new(x, y, z), "iron_ore");
                }
            }
        }
        sim.world.set(BlockPos::new(-10, 63, 0), "iron_ore");
        let recent = [BlockPos::new(5, 64, 0)];
        let (goal, _) =
            unvisited_route(&sim.snapshot(), &sim.world, IRON, true, 0, &recent).unwrap();
        assert!(goal.is_in_goal(BlockPos::new(-5, 64, 0)));
    }

    #[test]
    fn blocked_partial_approach_does_not_repeat_its_best_stance() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(9, 64, 5), "iron_ore");
        sim.world.set(BlockPos::new(3, 64, 0), "bedrock");
        sim.world.set(BlockPos::new(3, 63, 0), "bedrock");
        sim.world.set(BlockPos::new(0, 64, 1), "bedrock");
        let recent = [BlockPos::new(2, 64, 0), sim.snapshot().feet()];
        let (goal, mode) =
            unvisited_route(&sim.snapshot(), &sim.world, IRON, true, 10, &recent).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(-4, 60, 0)));
    }

    #[test]
    fn crosses_an_open_step_down_toward_a_higher_seam() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(7, 64, 0), "iron_ore");
        sim.world.set(BlockPos::new(1, 63, 0), "air");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 10).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(1, 63, 0)));
    }

    #[test]
    fn leaves_last_level_cuts_for_gathering() {
        let mut sim = miner();
        sim.pos.y = 16.;
        for y in 16..=17 {
            sim.world.set(BlockPos::new(0, y, 0), "air");
        }
        sim.world.set(BlockPos::new(7, 16, 0), "iron_ore");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 0).unwrap();
        assert_eq!(mode, "prospect_level");
        assert!(goal.is_in_goal(BlockPos::new(3, 16, 0)));
    }

    #[test]
    fn iron_stair_can_cross_plain_mineral_bands_but_not_potent_sulfur() {
        for mineral in ["sulfur", "cinnabar", "potent_sulfur"] {
            let mut sim = miner();
            let f = sim.snapshot().feet();
            for (dx, dz) in AXES {
                for i in 1..=4 {
                    for h in -1..=2 {
                        sim.world.set(f.offset(dx*i, h-i, dz*i), mineral);
                    }
                }
            }
            let s = sim.snapshot();
            assert!(route(&s, &sim.world, IRON, false, 0).is_none());
            sim.give(1, "iron_pickaxe", 1);
            let deep = route(&sim.snapshot(), &sim.world, &["diamond_ore"], true, 0);
            assert_eq!(deep.is_some(), mineral != "potent_sulfur");
            let route = route(&s, &sim.world, IRON, true, 0);
            if mineral == "potent_sulfur" {
                assert!(route.is_none());
            } else {
                assert_eq!(route.unwrap().1, "stone_stair", "{mineral}");
            }
        }
    }

    #[test]
    fn blind_stair_prefers_fewer_cuts_at_equal_depth() {
        let mut sim = miner();
        for i in 1..=3 {
            for dy in 0..=2 {
                sim.world.set(BlockPos::new(0, 64 - i + dy, i), "air");
            }
        }
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 0).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(0, 60, 4)));
    }

    #[test]
    fn overlapping_survey_skips_world_reads_inside_previous_radius() {
        struct Probe(BlockPos);
        impl BlockView for Probe {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                assert!(self.0.dist_sqr(p) > 36, "redundant read at {p:?}");
                None
            }
        }
        let origin = BlockPos::new(813, 58, 731);
        let previous = BlockPos::new(813, 62, 735);
        let world = Probe(previous);
        let ctx = PathContext::new(&world, &|_| None);
        assert!(seams(&ctx, origin, IRON, &[previous, origin]).is_empty());
    }

    fn stair_foot(dx: i32, dz: i32) -> Sim {
        let mut sim = miner();
        sim.pos.y = 40.;
        let origin = sim.snapshot().feet();
        for i in 0..=4 {
            for h in 0..=2 {
                sim.world.set(origin.offset(i * dx, i + h, i * dz), "air");
            }
        }
        sim
    }

    #[test]
    fn ore_behind_the_stair_never_costs_the_first_return_tread() {
        for (axis, (dx, dz)) in AXES.into_iter().enumerate() {
            for offset in [-5, 0] {
                let mut sim = stair_foot(dx, dz);
                let s = sim.snapshot();
                let origin = s.feet();
                sim.world
                    .set(origin.offset(dx * 7, offset, dz * 7), "iron_ore");
                let (Goal::Block(end), mode) =
                    route(&s, &sim.world, IRON, true, axis as u32 * 5).unwrap()
                else {
                    panic!("expected a prospecting leg")
                };
                assert_eq!(mode, "stone_stair");
                assert!((end.x - origin.x) * dx + (end.z - origin.z) * dz <= 0);
                assert!((1..=4).contains(&(origin.y - end.y)));
            }
        }
    }

    #[test]
    fn blind_stair_preserves_short_turns_even_if_other_axes_are_blocked() {
        let mut sim = stair_foot(1, 0);
        let s = sim.snapshot();
        let origin = s.feet();
        for h in 0..=2 {
            sim.world.set(origin.offset(2, 2 + h, 0), "stone");
            sim.world.set(origin.offset(1, 2 + h, 1), "air");
        }
        for (dx, dz) in [(0, 1), (-1, 0), (0, -1)] {
            sim.world.set(origin.offset(dx, -1, dz), "bedrock");
        }
        assert!(route(&s, &sim.world, IRON, true, 0).is_none());
        // A single ledge without onward steps or history is not a staircase.
        sim.world.set(origin.offset(1, 2, 1), "stone");
        assert!(route(&s, &sim.world, IRON, true, 0).is_some());
        assert!(
            unvisited_route(&s, &sim.world, IRON, true, 0, &[origin.offset(1, 1, 0)]).is_none()
        );
    }

    #[test]
    fn level_seam_rejection_never_costs_the_floor_on_return() {
        // Series 3: a five-block level leg and a two-block extension
        // before the local survey rejects the seam at the end of the hall.
        for (axis, (dx, dz)) in AXES.into_iter().enumerate() {
            let mut sim = miner();
            sim.pos.y = 57.;
            let s = sim.snapshot();
            let f = s.feet();
            for i in 0..=7 {
                for h in 0..=1 {
                    sim.world.set(f.offset(dx * i, h, dz * i), "air");
                }
            }
            let history = [f.offset(dx * 7, 0, dz * 7), f.offset(dx * 2, 0, dz * 2), f];
            let (Goal::Block(q), mode) = unvisited_route(&s, &sim.world, IRON, true,
                axis as u32 * 5, &history).unwrap() else { panic!("expected stairs") };
            assert_eq!(mode, "stone_stair");
            assert_eq!(q.y, f.y - 4);
            assert_ne!(q, f.offset(dx * 4, -4, dz * 4));
        }
    }

    #[test]
    fn approach_visible_iron_across_a_dry_gallery_before_digging() {
        let mut sim = miner();
        let s = sim.snapshot();
        let f = s.feet();
        let p = f.offset(14, 0, 1);
        sim.world.set(p, "iron_ore");
        let (goal, mode) = route(&s, &sim.world, IRON, true, 10).unwrap();
        assert_eq!(mode, "prospect_level");
        assert!(goal.is_in_goal(f.offset(5, 0, 0)));
        for (q, id) in [(f.offset(6, 0, 0), "stone"), (f.offset(4, -1, 0), "air"),
                        (f.offset(3, 0, 1), "lava"), (p.up(), "gravel"), (p.down(), "water")] {
            let mut w = sim.world.clone();
            w.set(q, id);
            assert_eq!(route(&s, &w, IRON, true, 10).unwrap().1, "stone_stair", "{id}");
        }
        let previous = f.offset(8, 0, 0);
        assert_eq!(unvisited_route(&s, &sim.world, IRON, true, 10, &[previous,f]).unwrap().1, "stone_stair");
    }

    // A two-step approach moved a seven-block cluster into the local
    // sphere while an earlier stance two layers higher already overlapped it.
    #[test]
    fn level_iron_turn_hands_off_to_pinned_gathering_before_a_blind_descent() {
        for (dx,dz) in AXES {
            for side in [-1, 1] {
                let mut sim = miner();
                sim.pos.y = 36.;
                sim.give(1, "raw_iron", 6);
                let mut s = sim.snapshot();
                let f = s.feet();
                let at = |i: i32, y, j: i32| f.offset(dx*i+dz*j*side,y,dz*i-dx*j*side);
                let last = at(-2,0,0);
                let prior = [f.up().up(),last,f];
                for i in -2..=0 {
                    for h in 0..2 { sim.world.set(at(i,h,0),"air"); }
                }
                for (i,y,j) in [(4,0,2),(4,-1,2),(4,0,3),(4,1,3),(5,0,2),(5,0,3),(5,1,3)] {
                    sim.world.set(at(i,y,j),"iron_ore");
                }
                // The remote vein used to pull us down a new flight.
                sim.world.set(at(-7,-5,1),"iron_ore");
                let mut blind = true;
                let (goal,mode)=survey(&s,&sim.world,IRON,true,0,&prior,&mut blind).unwrap();
                assert_eq!(mode,"prospect_level");
                assert!(!blind && goal.is_in_goal(at(4,0,0)),"{goal:?}");
                for i in 1..=4 {
                    for h in 0..2 { sim.world.set(at(i,h,0),"air"); }
                }
                s.pos = at(4,0,0).bottom_center();
                let args=Json::obj().with("goal","resource").with("item","raw_iron")
                    .with("count",8).with("pinnedGather",true).with("allowBreak",true);
                let plan = crate::progression::plan(&s,&sim.world,&EventStore::new("qa".into()),&args);
                let next = plan.get("next").unwrap();
                assert_eq!(next.s("tool"),Some("baritone.mine"),"{plan}");
                assert_eq!(next.get("observedAt"),Some(&Json::from(at(4,0,2).arr())),"{plan}");
            }
        }
    }

    #[test]
    fn level_iron_turn_requires_clear_treads_fresh_face_and_budget() {
        let mut sim = miner();
        sim.pos.y = 36.;
        let s = sim.snapshot();
        let f = s.feet();
        let last = f.offset(0,0,-2);
        let end = f.offset(0,0,4);
        let face = end.offset(2,0,0);
        sim.world.set(f,"air");
        sim.world.set(f.up(),"air");
        sim.world.set(face,"iron_ore");
        sim.world.set(face.offset(1,0,0),"iron_ore");
        let check = |w:&GridWorld,old,uses| {
            let cost=|b:&crate::blocks::BlockInfo|inventory::best_break_ticks(&s,b);
            let mut ctx=PathContext::new(w,&cost);
            ctx.allow_water=false;
            iron_corner(&s,&ctx,IRON,&[old,last,f],uses)
        };
        assert_eq!(check(&sim.world,f.up().up(),14),Some(end));
        assert!(check(&sim.world,f.up().up(),13).is_none());
        assert!(check(&sim.world,face.offset(-2,0,0),14).is_none());
        assert!(check(&sim.world,face.up(),14).is_none());
        assert!(check(&sim.world,end.offset(1,2,0),14).is_none());
        for (p,id) in [(end.up(),"gravel"),(face.up(),"water"),(face.down(),"lava"),
            (end.offset(1,0,0),"chest"),(end.down(),"iron_ore"),(end.offset(-1,0,0),"lava"),
            (face.offset(1,0,0),"stone")] {
            let mut w = sim.world.clone();
            w.set(p,id);
            assert!(check(&w,f.up().up(),14).is_none(),"{p:?} {id}");
        }
    }

    #[test]
    fn first_level_approach_lines_up_a_fresh_shallow_iron_corner_for_gathering() {
        // Series 9: after the first three-block approach, five ore blocks
        // were inside the sphere but the gatherer still requested a scout.
        for (dx,dz) in AXES {
            let mut sim = miner();
            sim.pos.y = 59.;
            let mut s = sim.snapshot();
            let f = s.feet();
            let at = |a:i32,y:i32,b:i32|f.offset(dx*a+dz*b,y,dz*a-dx*b);
            for x in -4..=5 {
                for z in -4..=5 {
                    for y in 0..=1 {
                        sim.world.set(at(x,y,z),if z==0 && (-3..=0).contains(&x) {"air"} else {"dirt"});
                    }
                }
            }
            let vein = [at(3,-1,3),at(4,-1,3),at(3,-1,4),at(4,-1,4),at(3,-2,4)];
            for p in vein {sim.world.set(p,"iron_ore");}
            // The other lower pair should not displace this close opportunity.
            sim.world.set(at(2,-6,-3),"iron_ore");
            sim.world.set(at(3,-6,-4),"iron_ore");
            let recent = [at(-3,0,0),f];
            let Some((Goal::Block(end),"prospect_level")) =
                unvisited_route(&s,&sim.world,IRON,true,0,&recent) else {panic!("missed corner")};
            assert!(end==at(3,0,0) || end==at(0,0,3),"{end:?}");
            let delta = ((end.x-f.x).signum(),(end.z-f.z).signum());
            for i in 1..=3 {
                let p = f.offset(delta.0*i,0,delta.1*i);
                sim.world.set(p,"air");
                sim.world.set(p.up(),"air");
            }
            s.pos=end.bottom_center();
            let args = Json::obj().with("goal","resource").with("item","raw_iron")
                .with("pinnedGather",true).with("allowBreak",true);
            let mut plan=crate::progression::plan(&s,&sim.world,&EventStore::new("qa".into()),&args);
            if plan.get("next").and_then(|n| n.s("kind")) == Some("scout") {
                let history = [recent[0], f, end];
                let Some((Goal::Block(lip), "prospect_level")) =
                    unvisited_route(&s, &sim.world, IRON, true, 0, &history) else {panic!("missed side approach")};
                assert_eq!(lip.dist_sqr(vein[0]), 2);
                let delta = ((lip.x-end.x).signum(), (lip.z-end.z).signum());
                for i in 1..=2 {
                    let p = end.offset(delta.0*i, 0, delta.1*i);
                    sim.world.set(p,"air");
                    sim.world.set(p.up(),"air");
                }
                s.pos = lip.bottom_center();
                plan = crate::progression::plan(&s, &sim.world, &EventStore::new("qa".into()), &args);
            }
            let next=plan.get("next").unwrap();
            assert_eq!(next.s("tool"),Some("baritone.mine"),"{plan}");
            assert!(vein.iter().any(|p| next.get("observedAt")==Some(&Json::from(p.arr()))));
        }
    }

    #[test]
    fn newly_exposed_backing_iron_allows_a_shorter_turn_after_a_level_survey() {
        for (dx,dz) in AXES {
            let mut sim=miner();
            sim.pos.y=62.;
            let mut s=sim.snapshot();
            let f=s.feet();
            let at=|i:i32,y:i32,j:i32|f.offset(dx*i+dz*j,y,dz*i-dx*j);
            let last=at(-2,0,0);
            for i in -2..=0 {
                for y in 0..=1 {sim.world.set(at(i,y,0),"air");}
            }
            let face=at(3,-1,2);
            let backing=at(4,-1,2);
            assert!(last.dist_sqr(face)<=36 && last.dist_sqr(backing)>36);
            for p in [face,backing,at(3,-1,3),at(4,-1,3)] {sim.world.set(p,"iron_ore");}
            let cost=|b:&crate::blocks::BlockInfo|inventory::best_break_ticks(&s,b);
            let check=|w:&GridWorld,h:&[BlockPos],uses| {
                let mut ctx=PathContext::new(w,&cost);
                ctx.allow_water=false;
                iron_corner(&s,&ctx,IRON,h,uses)
            };
            let history=[last,f];
            assert_eq!(check(&sim.world,&history,15),Some(at(3,0,0)));
            assert_eq!(check(&sim.world,&history,14),None);
            assert_eq!(check(&sim.world,&[at(1,0,1),last,f],15),None);
            for (p,id) in [(backing,"stone"),(at(3,0,1),"water"),(at(2,1,0),"gravel")] {
                let mut changed=sim.world.clone();
                changed.set(p,id);
                assert_eq!(check(&changed,&history,15),None,"{p:?} {id}");
            }
            for i in 1..=3 {
                for y in 0..=1 {sim.world.set(at(i,y,0),"air");}
            }
            s.pos=at(3,0,0).bottom_center();
            let args=Json::obj().with("goal","resource").with("item","raw_iron")
                .with("pinnedGather",true).with("allowBreak",true);
            let plan=crate::progression::plan(&s,&sim.world,&EventStore::new("qa".into()),&args);
            assert_eq!(plan.get("next").and_then(|n|n.s("tool")),Some("baritone.mine"),"{plan}");
        }
    }

    #[test]
    fn shallow_iron_corner_rejects_spent_unsafe_and_underfunded_turns() {
        let mut sim=miner();
        let s=sim.snapshot();
        let f=s.feet();
        let ore=f.offset(3,-1,3);
        sim.world.set(ore,"iron_ore");
        sim.world.set(ore.offset(0,0,1),"iron_ore");
        let last=f.offset(-3,0,0);
        let check = |w:&GridWorld, recent:&[BlockPos],uses| {
            let cost=|b:&crate::blocks::BlockInfo|inventory::best_break_ticks(&s,b);
            let mut ctx=PathContext::new(w,&cost);
            ctx.allow_water=false;
            iron_corner(&s,&ctx,IRON,recent,uses)
        };
        assert!(check(&sim.world,&[last,f],17).is_some());
        assert!(check(&sim.world,&[last,f],16).is_none());
        assert!(check(&sim.world,&[f.offset(1,0,1),last,f],131).is_none());
        assert!(check(&sim.world,&[f],131).is_none());
        assert!(unvisited_route(&s,&sim.world,IRON,false,0,&[last,f]).is_none());
        for (q,id) in [(ore.down(),"gravel"),(ore.up(),"water"),(ore.up(),"chest"),
            (ore.offset(1,0,0),"lava"),(ore.offset(0,0,1),"stone")] {
            let mut bad=sim.world.clone();
            bad.set(q,id);
            assert!(check(&bad,&[last,f],17).is_none(),"{q:?} {id}");
        }
    }

    #[test]
    fn stair_can_recover_a_buried_vein_overlapping_the_previous_survey() {
        for (dx,dz) in AXES {
            let mut sim = stair_foot(-dx,-dz);
            let mut s = sim.snapshot();
            let f = s.feet();
            let old = f.offset(-dx,1,-dz);
            let end = f.offset(4*dx,0,4*dz);
            let ore = end.offset(dz,0,-dx);
            assert!(old.dist_sqr(ore) <= 36);
            sim.world.set(ore,"iron_ore");
            sim.world.set(ore.offset(dx,0,dz),"deepslate_iron_ore");
            let mut blind = true;
            let Some((Goal::Block(p),"prospect_level")) =
                survey(&s,&sim.world,IRON,true,0,&[old,f],&mut blind)
                else { panic!("missed adjacent vein") };
            assert_eq!(p,end);
            assert!(!blind);
            for i in 1..=4 {
                let q = f.offset(dx*i,0,dz*i);
                sim.world.set(q,"air");
                sim.world.set(q.up(),"air");
            }
            s.pos = end.bottom_center();
            let args = Json::obj().with("goal","resource").with("item","raw_iron")
                .with("pinnedGather",true).with("allowBreak",true);
            let plan = crate::progression::plan(&s,&sim.world,&EventStore::new("qa".into()),&args);
            assert_eq!(plan.get("next").unwrap().s("tool"),Some("baritone.mine"),"{plan}");
        }
    }

    #[test]
    fn short_stair_stops_beside_a_cluster_before_cutting_past_it() {
        for (dx,dz) in AXES {
            let mut sim = stair_foot(-dx,-dz);
            let s = sim.snapshot();
            let f = s.feet();
            let end = f.offset(2*dx,-2,2*dz);
            let ore = end.offset(dz,0,-dx);
            let history = [f.offset(-4*dx,4,-4*dz), f];
            sim.world.set(ore,"iron_ore");
            sim.world.set(ore.offset(dz,0,-dx),"iron_ore");
            let mut blind = true;
            let Some((Goal::Block(p),"stone_stair")) =
                survey(&s,&sim.world,IRON,true,0,&history,&mut blind)
                else { panic!("missing stair") };
            assert_eq!(p,end);
            assert!(!blind);
        }
    }

    #[test]
    fn stair_gallery_rejects_spent_faces_bad_clearance_and_low_wear() {
        let mut sim = stair_foot(-1,0);
        let s = sim.snapshot();
        let f = s.feet();
        let old = f.offset(-1,1,0);
        let end = f.offset(4,0,0);
        let ore = end.offset(0,0,1);
        sim.world.set(ore,"iron_ore");
        sim.world.set(ore.offset(0,0,1),"iron_ore");
        let check = |w:&GridWorld, recent:&[BlockPos],uses| {
            let cost=|b:&crate::blocks::BlockInfo|inventory::best_break_ticks(&s,b);
            let ctx=PathContext::new(w,&cost);
            iron_corner(&s,&ctx,IRON,recent,uses)
        };
        assert_eq!(check(&sim.world,&[old,f],12),Some(end));
        assert!(check(&sim.world,&[old,f],11).is_none());
        assert!(check(&sim.world,&[end,old,f],131).is_none());
        for (p,id) in [(ore.up(),"water"),(ore.down(),"sand"),(end.up(),"chest"),
            (end.down(),"iron_ore"),(f.offset(2,1,0),"bedrock"),(ore.offset(0,0,1),"lava")] {
            let mut w = sim.world.clone();
            w.set(p,id);
            assert!(check(&w,&[old,f],131).is_none(),"{p:?} {id}");
        }
    }

    #[test]
    fn newly_encountered_deep_iron_gets_a_side_landing_before_a_remote_detour() {
        for (dx,dz) in AXES {
            let mut sim = stair_foot(dz,-dx);
            let s = sim.snapshot();
            let f = s.feet();
            let recent = [f.offset(4*dz,4,-4*dx),f];
            // A buried seam behind the base of the next flight, beside
            // the return tread. No cut should mine into either one.
            let end = f.offset(3*dx,-3,3*dz);
            let ore = f.offset(2*dx+dz,-3,2*dz-dx);
            sim.world.set(ore,"iron_ore");
            sim.world.set(ore.down(),"iron_ore");
            sim.world.set(f.offset(-7*dx,-1,-7*dz),"iron_ore");
            let (goal, mode) = unvisited_route(&s,&sim.world,IRON,true,0,&recent).unwrap();
            assert_eq!(mode,"stone_stair");
            assert!(goal.is_in_goal(end),"{goal:?} expected {end:?}");
        }
    }

    #[test]
    fn no_inner_iron_retry_through_wet_or_spent_landings() {
        let mut sim = stair_foot(0,-1);
        let s = sim.snapshot();
        let f = s.feet();
        let ore = f.offset(2,-3,-1);
        sim.world.set(ore,"iron_ore");
        sim.world.set(f.offset(-7,-1,0),"iron_ore");
        let old = f.offset(0,4,-4);
        let history = [old,f];
        let chosen = |w: &GridWorld, history: &[BlockPos]| {
            let (goal,_) = unvisited_route(&s,w,IRON,true,0,history).unwrap();
            goal.is_in_goal(f.offset(3,-3,0))
        };
        assert!(chosen(&sim.world,&history));
        assert!(!chosen(&sim.world,&[f.offset(2,0,-1),old,f]));
        for (p,id) in [(ore.down(),"air"), (ore.up(),"gravel"), (ore.offset(0,0,-1),"lava"),
            (f.offset(3,-2,-1),"bedrock"), (f.offset(3,-3,-1),"water"),
            (f.offset(2,-3,0),"iron_ore")] {
            let mut w = sim.world.clone();
            w.set(p,id);
            assert!(!chosen(&w,&history),"{p:?} {id}");
        }
    }

    #[test]
    fn free_gallery_still_beats_a_buried_iron_stair() {
        let mut sim = stair_foot(0,-1);
        let s = sim.snapshot();
        let f = s.feet();
        sim.world.set(f.offset(2,-3,-1),"iron_ore");
        sim.world.set(f.offset(-7,0,0),"iron_ore");
        for x in -6..0 {
            sim.world.set(f.offset(x,0,0),"air");
            sim.world.set(f.offset(x,1,0),"air");
        }
        let history = [f.offset(0,4,-4),f];
        let (goal,mode) = unvisited_route(&s,&sim.world,IRON,true,0,&history).unwrap();
        assert_eq!(mode,"prospect_level");
        assert!(goal.is_in_goal(f.offset(-5,0,0)));
    }

    #[test]
    fn blind_stair_avoids_folding_under_previous_flight() {
        let sim = miner();
        let recent = [BlockPos::new(4, 68, 0), sim.snapshot().feet()];
        let (goal, mode) =
            unvisited_route(&sim.snapshot(), &sim.world, IRON, true, 0, &recent).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(0, 60, 4)));
    }

    #[test]
    fn prefers_connected_mixed_vein_to_singleton_across_heading_changes() {
        let sim = ore_routes();
        for heading in [0, 5, 10, 15] {
            let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, heading).unwrap();
            assert_eq!(mode, "prospect_level");
            assert!(goal.is_in_goal(BlockPos::new(-5, 64, 0)));
        }
    }

    #[test]
    fn four_approach_cuts_make_the_open_singleton_cheaper_than_the_mixed_vein() {
        let mut sim = ore_routes();
        for x in [-1, -2] {
            for y in [64, 65] {
                sim.world.set(BlockPos::new(x, y, 0), "stone");
            }
        }
        for heading in [0, 5, 10, 15] {
            let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, heading).unwrap();
            assert_eq!(mode, "prospect_level");
            assert!(goal.is_in_goal(BlockPos::new(5, 64, 0)), "{goal:?}");
        }
    }

    #[test]
    fn last_serviceable_use_cannot_justify_chasing_a_larger_vein() {
        let mut sim = miner();
        for (x, z) in [(6, 1), (-6, 2), (-6, 3)] {
            sim.world.set(BlockPos::new(x, 63, z), "iron_ore");
        }
        let mut s = sim.snapshot();
        for (uses, x) in [(4, 1), (5, -2)] {
            let pick = s.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - uses;
            let (goal, _) = route(&s, &sim.world, IRON, true, 0).unwrap();
            assert!(goal.is_in_goal(BlockPos::new(x, 64, 0)), "{uses} uses: {goal:?}");
        }
    }

    #[test]
    fn distant_connected_tail_cannot_inflate_the_current_survey() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(6, 63, 2), "iron_ore");
        for z in 3..=5 {
            sim.world.set(BlockPos::new(-6, 63, z), "iron_ore");
        }
        // Only the first member fits in a six-block survey after one step.
        for x in [-2, 2] {
            sim.world.set(BlockPos::new(x, 64, 0), "bedrock");
        }
        let (goal, _) = route(&sim.snapshot(), &sim.world, IRON, true, 0).unwrap();
        assert!(goal.is_in_goal(BlockPos::new(1, 64, 0)), "{goal:?}");
    }

    #[test]
    fn falls_back_to_singleton_when_vein_is_hazardous_or_corridor_is_blocked() {
        for (x, y, z, id) in [
            (-1, 64, 0, "ladder[facing=east]"),
            (-1, 65, 1, "ladder[facing=south]"),
            (-1, 64, 1, "lava"),
            (-1, 63, 0, "water"),
            (-1, 63, 0, "gravel"),
            (-1, 64, 0, "bedrock"),
        ] {
            let mut sim = ore_routes();
            sim.world.set(BlockPos::new(x, y, z), id);
            let (goal, _) = route(&sim.snapshot(), &sim.world, IRON, true, 10).unwrap();
            assert!(goal.is_in_goal(BlockPos::new(5, 64, 0)), "{id} {goal:?}");
        }
        let mut sim = ore_routes();
        for x in [-9, -8] {
            for z in [0, 1] {
                sim.world.set(BlockPos::new(x, 64, z), "gravel");
            }
        }
        let (goal, _) = route(&sim.snapshot(), &sim.world, IRON, true, 10).unwrap();
        assert!(goal.is_in_goal(BlockPos::new(5, 64, 0)));
    }

    #[test]
    fn loaded_deep_vein_uses_short_guarded_stair_not_a_vertical_shaft() {
        let mut sim = miner();
        for z in [0, 1, 2] {
            sim.world.set(BlockPos::new(5, 58, z), "deepslate_iron_ore");
        }
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 15).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(4, 60, 0)), "{goal:?}");
    }

    #[test]
    fn blind_level_search_prefers_fresh_face_over_return_tunnel() {
        let mut sim = miner();
        sim.pos.y = 16.;
        for x in -5..=0 {
            for y in 16..=17 {
                sim.world.set(BlockPos::new(x, y, 0), "air");
            }
        }
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 10).unwrap();
        assert_eq!(mode, "prospect_level");
        assert!(!goal.is_in_goal(BlockPos::new(-5, 16, 0)));
    }

    #[test]
    fn dense_ore_probe_has_a_fixed_read_budget_and_respects_unloaded_edges() {
        use std::cell::Cell;
        struct Dense(Cell<usize>);
        impl BlockView for Dense {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.0.set(self.0.get() + 1);
                let d = p.dist_sqr(BlockPos::new(0, 64, 0));
                Some(crate::blocks::classify(if d >= 37 {
                    "iron_ore"
                } else if p.y < 64 {
                    "stone"
                } else {
                    "air"
                }))
            }
        }
        let dense = Dense(Cell::new(0));
        assert!(route(&miner().snapshot(), &dense, IRON, true, 1).is_some());
        assert!(dense.0.get() < 4800, "{} reads", dense.0.get());

        let mut sim = ore_routes();
        sim.world.limit = 2;
        let (goal, mode) = route(&sim.snapshot(), &sim.world, IRON, true, 1).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(1, 63, 0)));
    }

    #[test]
    fn stair_turns_away_from_lava_and_unsupported_gravel() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(1, 62, 0), "lava");
        sim.world.set(BlockPos::new(0, 62, 1), "gravel");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, &["iron_ore"], true, 1).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(-4, 60, 0)));
    }
    #[test]
    fn worn_pick_shortens_the_stair_until_replacement() {
        let sim = miner();
        for (uses, steps) in [(15, 4), (8, 2), (4, 1), (3, 0)] {
            let mut s = sim.snapshot();
            let pick = s.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - uses;
            let step = route(&s, &sim.world, &["iron_ore"], true, 1);
            if steps == 0 {
                assert!(step.is_none());
            } else {
                assert!(
                    step.unwrap()
                        .0
                        .is_in_goal(BlockPos::new(steps, 64 - steps, 0))
                );
            }
        }
    }
    #[test]
    fn no_mining_without_permission_or_equipment() {
        let sim = miner();
        assert!(route(&sim.snapshot(), &sim.world, &["iron_ore"], false, 1).is_none());
        assert!(route(&sim.snapshot(), &sim.world, &["diamond_ore"], true, 1).is_none());
        let mut s = sim.snapshot();
        s.health = 6.;
        assert!(route(&s, &sim.world, &["iron_ore"], true, 1).is_none());
    }
}
