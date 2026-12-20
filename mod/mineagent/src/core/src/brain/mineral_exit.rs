//! Last-resort rising step in a natural sulfur cave. Keep these two
//! lithologies out of general-purpose tunnelling and vertical shaft cuts.
use super::{BlockPos, BlockView, Snapshot, return_path};
use crate::{
    blocks::{BlockInfo, Fluid},
    inventory,
    path::{Move, MoveKind, PathContext},
};

fn stable(b: &BlockInfo) -> bool {
    b.full()
        && b.standable()
        && b.fluid == Fluid::None
        && !b.falls
        && !b.avoid_break
        && matches!(
            b.id.as_str(),
            "sulfur"
                | "cinnabar"
                | "stone"
                | "deepslate"
                | "tuff"
                | "andesite"
                | "diorite"
                | "granite"
        )
}

fn equipped(s: &Snapshot, b: &BlockInfo) -> bool {
    stable(b)
        && b.breakable()
        && inventory::best_tool_for(s, b)
            .and_then(|slot| s.item(slot))
            .is_some_and(|i| {
                i.short().ends_with("_pickaxe") && i.durability_left().is_some_and(|left| left > 6)
            })
}

fn ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && !s.on_fire
        && !s.in_lava
        && !s.in_water
        && s.health >= 12.
        && s.food > 10
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && s.pos.is_finite()
        && !s.screen_open
        && s.menu.is_none()
        && s.vehicle.is_none()
        && !s.gliding
        && s.dimension.trim_start_matches("minecraft:") == "overworld"
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 100.
        })
}

// Recheck every exposed face, including the ceilings above the player
// and the landing. A partially mined step must never gain extra cuts.
pub(super) fn retain(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    let cells = [m.from.up().up(), m.to, m.to.up()];
    ready(s)
        && m.kind == MoveKind::Ascend
        && m.place.is_none()
        && m.from.y < 48
        && m.to.y == m.from.y + 1
        && m.from.dist_sqr(m.to) == 2
        && m.breaks.iter().all(|q| cells.contains(q))
        && [m.from.down(), m.to.down()]
            .into_iter()
            .all(|p| w.block(p).is_some_and(|b| stable(&b)))
        && !return_path::exposed(s, w, m.to)
        && cells.into_iter().all(|q| {
            w.block(q)
                .is_some_and(|b| b.is_air() || m.breaks.contains(&q) && equipped(s, &b))
                && [
                    q.up(),
                    q.down(),
                    q.offset(1, 0, 0),
                    q.offset(-1, 0, 0),
                    q.offset(0, 0, 1),
                    q.offset(0, 0, -1),
                ]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.is_air() || stable(&b)))
        })
}

pub(super) fn step(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>) -> Option<Move> {
    let start = s.feet();
    if start.y >= 48 || !s.on_ground || !ready(s) || !return_path::safe(s, w, start) {
        return None;
    }
    let cost = |b: &BlockInfo| {
        equipped(s, b)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    let mut moves = Vec::new();
    ctx.neighbours(start, &mut moves);
    moves
        .into_iter()
        .filter(|m| {
            m.kind == MoveKind::Ascend
                && m.breaks.iter().any(|&p| {
                    w.block(p)
                        .is_some_and(|b| matches!(b.id.as_str(), "sulfur" | "cinnabar"))
                })
                && retain(s, w, m)
        })
        .min_by_key(|m| (m.breaks.len(), exit.map_or(0, |p| p.dist_sqr(m.to))))
}

// A water cap can forbid every cut above the current head. A previously
// opened stair one step lower can still have a dry wall on its far side.
// Require both upward moves before stepping down, so the plan gains height
// rather than bouncing straight back to the blocked landing.
pub(super) fn aquifer_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    let f = s.feet();
    if !ready(s)
        || !s.on_ground
        || f.y >= 48
        || !return_path::safe(s, w, f)
        || !w.block(f.up().up()).is_some_and(|b| stable(&b))
        || !w.block(f.offset(0, 3, 0)).is_some_and(|b| b.is_water())
    {
        return None;
    }
    let cost = |b: &BlockInfo| {
        equipped(s, b)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    let rise = |from, to| {
        let mut moves = Vec::new();
        ctx.neighbours(from, &mut moves);
        moves.into_iter().find(|m| m.to == to && retain(s, w, m))
    };
    let mut best = None;
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let low = f.offset(x, -1, z);
        let Some(down) = return_path::dry_step(s, w, f, low, MoveKind::Descend) else {
            continue;
        };
        if !retain_aquifer(s, w, &down) {
            continue;
        }
        let mid = low.offset(x, 1, z);
        let Some(first) = rise(low, mid) else {
            continue;
        };
        for (dx, dz) in [(x, z), (-z, x), (z, -x)] {
            let Some(last) = rise(mid, mid.offset(dx, 1, dz)) else {
                continue;
            };
            let cuts = first.breaks.len() + last.breaks.len();
            if cuts > 0 && best.as_ref().is_none_or(|(n, _)| cuts < *n) {
                best = Some((cuts, vec![down.clone(), first.clone(), last]));
            }
        }
    }
    best.map(|(_, route)| route)
}

// A flooded cave can cap an entire straight gallery. Only after the
// ordinary return cuts fail, look for a level dogleg ending in TWO rises.
// At a blind stair head the only dry footing may be the previous tread.
// A single, already open step back is eligible only when reversible. Every
// branch must rise above its origin and preserve the original floor.
pub(super) fn bypass(
    s: &Snapshot,
    world: &dyn BlockView,
    allow_reverse: bool,
) -> Option<Vec<Move>> {
    use std::{
        cell::RefCell,
        collections::{HashMap, HashSet, VecDeque},
    };
    let start = s.feet();
    if !ready(s)
        || !s.on_ground
        || start.y >= 48
        || !return_path::safe(s, world, start)
        // A gravel seam above a solid cap blocks the same vertical
        // return as an aquifer. Leave its support intact, move laterally
        // and require both rising steps to clear the seam completely.
        || !(2..=5).any(|h| {
            let p = start.offset(0, h, 0);
            world.block(p).is_some_and(|b| b.is_water()
                || h >= 3 && b.id == "gravel" && b.falls
                    && world.block(p.down()).is_some_and(|cap| stable(&cap)))
        })
    {
        return None;
    }
    let wear = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short().ends_with("_pickaxe") && i.count > 0)
        .filter_map(|i| i.durability_left())
        .max()?;
    if wear < 16 {
        return None;
    }
    struct Local<'a>(
        &'a dyn BlockView,
        RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
    );
    impl BlockView for Local<'_> {
        fn block(&self, p: BlockPos) -> Option<BlockInfo> {
            if let Some(b) = self.1.borrow().get(&p) {
                return b.clone();
            }
            if self.1.borrow().len() >= 1800 {
                return None;
            }
            let b = self.0.block(p);
            self.1.borrow_mut().insert(p, b.clone());
            b
        }
    }
    let w = &Local(world, RefCell::default());
    let cost = |b: &BlockInfo| {
        equipped(s, b)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 0;
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
    if allow_reverse {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let low = start.offset(dx, -1, dz);
            if let Some(down) = return_path::dry_step(s, w, start, low, MoveKind::Descend)
                && retain_aquifer(s, w, &down)
            {
                seen.insert(low);
                queue.push_back((low, vec![down]));
            }
        }
    }
    let mut moves = vec![];
    let mut next = vec![];
    for _ in 0..128 {
        let (p, route) = queue.pop_front()?;
        ctx.neighbours(p, &mut moves);
        for m in moves.drain(..) {
            if m.kind == MoveKind::Traverse
                && route.len() < 12
                && m.to != start.down()
                && !seen.contains(&m.to)
                && retain_aquifer(s, w, &m)
            {
                seen.insert(m.to);
                let mut leg = route.clone();
                let to = m.to;
                leg.push(m);
                queue.push_back((to, leg));
            } else if m.kind == MoveKind::Ascend && !route.is_empty() && retain(s, w, &m) {
                ctx.neighbours(m.to, &mut next);
                for last in next.drain(..).filter(|q| retain(s, w, q)) {
                    let mut proof = route.clone();
                    proof.extend([m.clone(), last]);
                    if proof.iter().map(|m| m.breaks.len()).sum::<usize>() + 6 > wear as usize
                        || proof.iter().any(|cut| {
                            cut.breaks.contains(&start.down())
                                || proof
                                    .iter()
                                    .any(|step| cut.breaks.contains(&step.to.down()))
                        })
                    {
                        continue;
                    }
                    return Some(proof);
                }
            }
        }
    }
    None
}

// Water can touch the side of an intact head block. A straight pillar would
// release it; a short sideways cut can reach a dry column within the wall.
// Require a way off above the cap, including the *second* rising cut.
const DIRECTIONS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn column_solid(b: &BlockInfo) -> bool {
    stable(b)
        || b.full()
            && b.standable()
            && !b.falls
            && !b.avoid_break
            && b.fluid == Fluid::None
            && inventory::is_throwaway(&b.id)
}
fn dry_cut(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.is_air()
            || equipped(s, &b)
                && inventory::route_break_ticks(s, &b).is_some_and(|ticks| ticks < 60.)
    }) && [
        p.up(),
        p.offset(1, 0, 0),
        p.offset(-1, 0, 0),
        p.offset(0, 0, 1),
        p.offset(0, 0, -1),
    ]
    .into_iter()
    .all(|q| w.block(q).is_some_and(|b| b.is_air() || column_solid(&b)))
}

fn way_off(s: &Snapshot, w: &dyn BlockView, top: BlockPos) -> bool {
    let rise = |p: BlockPos, q: BlockPos| {
        w.block(q.down()).is_some_and(|b| stable(&b))
            && [p.up().up(), q, q.up()]
                .into_iter()
                .all(|b| dry_cut(s, w, b))
            && !return_path::exposed(s, w, q)
    };
    DIRECTIONS.into_iter().any(|(x, z)| {
        let mid = top.offset(x, 1, z);
        rise(top, mid)
            && DIRECTIONS
                .into_iter()
                .any(|(a, b)| (a, b) != (-x, -z) && rise(mid, mid.offset(a, 1, b)))
    })
}

pub(super) fn retain_lift(s: &Snapshot, w: &dyn BlockView, moves: &[Move], index: usize) -> bool {
    let side = usize::from(moves.first().is_some_and(|m| m.kind == MoveKind::Traverse));
    let column = &moves[side..];
    let Some(first) = column.first() else {
        return false;
    };
    let base = first.from;
    let remaining = column.len().saturating_sub(index.saturating_sub(side));
    if !ready(s)
        || column.len() > 3
        || !w.block(base.down()).is_some_and(|b| column_solid(&b))
        || !s.inventory.iter().take(36).flatten().any(|it| {
            it.count > 0
                && it.short().ends_with("_pickaxe")
                && it
                    .durability_left()
                    .is_some_and(|n| n >= 8 + remaining as u32)
        })
        || inventory::throwaway_count(s) < (remaining + 1) as u32
        || side == 1 && (moves[0].to != base || index == 0 && !retain_aquifer(s, w, &moves[0]))
        || !way_off(s, w, column.last().unwrap().to)
    {
        return false;
    }
    column.iter().enumerate().all(|(i, m)| {
        let q = base.offset(0, i as i32, 0);
        let head = q.up().up();
        let done = side + i < index;
        m.kind == MoveKind::Pillar
            && m.from == q
            && m.to == q.up()
            && m.place == Some(q)
            && !m.sprint
            && m.breaks.iter().all(|&p| p == head)
            && w.block(q).is_some_and(|b| {
                if done {
                    column_solid(&b) && inventory::is_throwaway(&b.id)
                } else {
                    b.is_air()
                        || column_solid(&b)
                            && (inventory::is_throwaway(&b.id)
                                || moves
                                    .iter()
                                    .take(side + i)
                                    .any(|step| step.breaks.contains(&q)))
                }
            })
            && (done
                || dry_cut(s, w, head)
                    && w.block(head)
                        .is_some_and(|b| b.is_air() || m.breaks.contains(&head))
                    && !return_path::exposed(s, w, m.to))
    })
}

pub(super) fn lift(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    use crate::path::cost;
    let f = s.feet();
    if f.y >= 48
        || !ready(s)
        || !s.on_ground
        || !return_path::safe(s, w, f)
        || inventory::throwaway_count(s) < 4
        || !(-1..=1).any(|x| {
            (-1..=1)
                .any(|z| (1..=3).any(|y| w.block(f.offset(x, y, z)).is_some_and(|b| b.is_water())))
        })
    {
        return None;
    }
    let cost = |b: &BlockInfo| {
        equipped(s, b)
            .then(|| inventory::route_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.max_fall = 0;
    let mut options = vec![];
    ctx.neighbours(f, &mut options);
    for side in std::iter::once(None).chain(
        options
            .into_iter()
            .filter(|m| m.kind == MoveKind::Traverse && retain_aquifer(s, w, m))
            .map(Some),
    ) {
        let base = side.as_ref().map_or(f, |m| m.to);
        let mut moves: Vec<Move> = side.into_iter().collect();
        for height in 1..=3 {
            let top = base.offset(0, height, 0);
            let head = top.up();
            if !dry_cut(s, w, head) || return_path::exposed(s, w, top) {
                break;
            }
            let cut = ctx.clear_cost(head);
            if cut >= 60. {
                break;
            }
            moves.push(Move {
                from: top.down(),
                to: top,
                kind: MoveKind::Pillar,
                cost: cut + cost::PLACE_ONE_BLOCK + cost::jump_one_block(),
                breaks: if cut > 0. { vec![head] } else { vec![] },
                place: Some(top.down()),
                sprint: false,
            });
            if retain_lift(s, w, &moves, 0) {
                return Some(moves);
            }
        }
    }
    None
}

// A flooded last rise invalidates an initial step down even if the first
// three moves are still safe. Once on the lower tread, continue to check
// the remaining dry corridor and both exits, never an alternate cut.
pub(super) fn retain_route(
    s: &Snapshot,
    w: &dyn BlockView,
    moves: &[Move],
    index: usize,
    allow_reverse: bool,
) -> bool {
    if moves.first().is_some_and(|m| m.kind == MoveKind::Descend) {
        allow_reverse
            && moves.len() <= 14
            && moves.iter().skip(index).all(|m| retain_aquifer(s, w, m))
    } else {
        moves
            .iter()
            .skip(index)
            .take(3)
            .all(|m| retain_aquifer(s, w, m))
    }
}

pub(super) fn retain_aquifer(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    if m.kind == MoveKind::Traverse {
        return ready(s)
            && m.from.y < 48
            && m.from.y == m.to.y
            && m.from.dist_sqr(m.to) == 1
            && m.place.is_none()
            && !m.sprint
            && [m.from.down(), m.to.down()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| stable(&b)))
            && !return_path::exposed(s, w, m.to)
            && m.breaks.iter().all(|&q| q == m.to || q == m.to.up())
            && [m.to, m.to.up()].into_iter().all(|q| {
                w.block(q)
                    .is_some_and(|b| b.is_air() || m.breaks.contains(&q) && equipped(s, &b))
                    && [
                        q.up(),
                        q.offset(1, 0, 0),
                        q.offset(-1, 0, 0),
                        q.offset(0, 0, 1),
                        q.offset(0, 0, -1),
                    ]
                    .into_iter()
                    .all(|p| {
                        w.block(p).is_some_and(|b| {
                            b.is_air()
                                || stable(&b)
                                || matches!(b.id.as_str(), "dripstone_block" | "copper_ore")
                                    && b.full()
                                    && !b.falls
                                    && b.fluid == Fluid::None
                        })
                    })
            });
    }
    if m.kind != MoveKind::Descend {
        return retain(s, w, m);
    }
    ready(s)
        && m.breaks.is_empty()
        && m.place.is_none()
        && m.from.dist_sqr(m.to) == 2
        && m.to.y == m.from.y - 1
        && return_path::dry_step(s, w, m.from, m.to, m.kind).is_some()
        && return_path::dry_step(s, w, m.to, m.from, MoveKind::Ascend).is_some()
        && !return_path::exposed(s, w, m.to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    // Translated 9x9 layers from the two stranded obsidian surveys. The
    // offset window preserves the previous open tread and the cap to its
    // left. No terrain beyond the window provides support.
    const G7: [&str; 7] = [
        "######### ########~ .#######~ .#######l .#######~ .###..##~ .###.##~~ .##~##~~~ .###~~~~~",
        "##~~~~~~~ #######~~ #######~~ ########l #####.##~ ####..#~~ .#####~~~ .##~~~~~~ .##~~~~~~",
        "##~~~~~~~ ###iiii~~ #####i#~~ ########~ #####..#~ #####.#~~ ######~~~ ###~~~~~~ ###~~~~~~",
        "#i~~~~~~~ ##iiiii~~ ###iiii~~ #######~~ #####..#~ #######~~ ##~###~~~ ##~~~~~~~ ##~~~~~~~",
        "i~~~~~~~~ #~iiii~~~ #~#iiii~~ #~###ii~~ #######~~ #######~~ ##~~##~~~ ##~~~~~~~ ##~~~~~~~",
        "i~~~~~~~~ #~~iii~~~ #~#iiii~~ #~##iii~~ #~##~~~~~ I~~~~~~~~ I~~~~~~~~ #~~~~~~~~ ##l~~~~~~",
        "~~~~~~~~~ ~~~iii~~~ #~#iiii~~ #~##~~i~~ #~#~~~l~~ #~~~~~~~~ #~~~~~~~~ #~~~~~~~~ #~~~~~~~~",
    ];
    const G5: [&str; 7] = [
        "ddddddddd ddddddddd ddddddddd ddddddddd ddddddddd dd...dddd ddLdddddd ddLdddddd ddddddddd",
        "ddddddddd ddddddddd ddddddddd ddddddddd ddddd.ddd ddd...ddd dLddddddd dLddddddd ddddddddd",
        "ddddddddd ddddddddd ddddddddd ddddddddd ddddd..dd dddd..ddd ddddddddd ddddddddd ddddddddd",
        "ddddddddd ddddddddd ddddddddg dddddddgg ddddd..dg dddddddgg dddddddgg ddddddddg ddddddddd",
        "ddddddddd dddddddgg ddddddggg ddddddggg dddddddgg ddddggggg ddddggggg ddddgddgg ddddddddd",
        "ddddGdddd ddddGddgg ddddddggg ddddddggg ddddddggg dddgggggg dddgggggg dddgggggg ddddddddd",
        "dddddGddd dddddGddg dddddddgg dddddddgg dddddddgg dddgggggg dddgggggg dddgggggg ddddddddd",
    ];

    fn capped<const N: usize>(layers: [&str; N], base: i32, dx: i32, dz: i32) -> Sim {
        let mut w = GridWorld::flat();
        w.ground = -64;
        for (h, slice) in layers.iter().enumerate() {
            for (row, line) in slice.split_whitespace().enumerate() {
                for (col, cell) in line.bytes().enumerate() {
                    let (x, z) = (col as i32 - 6, row as i32 - 4);
                    let id = match cell {
                        b'.' => continue,
                        b'~' => "water",
                        b'#' => "stone",
                        b'd' => "deepslate",
                        b'i' => "diorite",
                        b'g' => "gravel",
                        b'I' => "iron_ore",
                        b'L' => "deepslate_lapis_ore",
                        b'G' => "deepslate_gold_ore",
                        b'l' => "glow_lichen[waterlogged=true]",
                        b'a' => "andesite",
                        b'C' => "coal_ore",
                        b'r' => "granite",
                        _ => unreachable!(),
                    };
                    w.set(
                        BlockPos::new(x * dx - z * dz, base + h as i32 - 2, z * dx + x * dz),
                        id,
                    );
                }
            }
        }
        let mut sim = Sim::new(w, crate::geom::Vec3::new(0.5, base as f64, 0.5));
        sim.give(2, "diamond_pickaxe", 1);
        sim.selected = 2;
        sim
    }

    // Next G7 position, after two successful turns. The side-fed water
    // touches the cap at head height, with a dry rising lane above it.
    const SIDE_CAP: [&str; 10] = [
        "##iiiiiiii ###iiiiiii ####~~~~~~ ..###iiii~ ..#####i#~ ..#####.## ..#####..# ..#####.#~ ..######~~",
        "#iiiiiiiii ##iiiiiiii ###i~~~~~~ .###iiiii~ .####ii.i~ .#####..#~ ..#####..# ..#######~ ..##~###~~",
        "#iiiiiiiii #iiiiiiiii ##i~~~~~~~ .##~iiii~~ .##~#i..i~ .##~##..i~ .########~ .########~ .###~~##~~",
        "#iiiiiiiii #iiiiiiii~ ##i~~~~~~~ ###~~iii~~ .##~#i..i~ .##~##iii~ .##~##~~~~ .#I~~~~~~~ .#I~~~~~~~",
        "#iiiiiiiii #iiiiiiii~ ##~~~~~~~~ ##~~~iii~~ ###~#iiii~ ###~##~~i~ ###~#~~~l~ ###~~~~~~~ .##~~~~~~~",
        "#iiiiiiiii ##iiiiiii~ ##~~~~~~~~ ##~~~iii~~ ##~~#iiii~ ##~~I####~ ##~~I####~ ##~~~###~~ ###~~~#~~~",
        "##iiiiiiii ##iiiiiii~ ##~~~~~~~~ ##~~~iii~~ ##~~#####~ ##~~#####~ ##~~#####~ ##~~~###~~ ##~~~~#~~~",
        "###iiiiii# ####iiiii~ #~~~~~~~~~ #~~~~###~~ #~~~#####~ #~~~#####~ ##~~#####~ ##~~~###~~ ##~~~~~~~~",
        "########## #########~ ##~~~~~~~~ #~~~~###~~ #~~~#####~ #~~~#####~ #~~~#####~ #~~~~###~~ #~~~~~~~~~",
        "########## #########~ ##~~~~~~~~ ~~~~~###~~ #~~~#####~ #~~~#####~ #~~~#####~ #l~~~###~~ #l~~~~~~~~",
    ];

    #[test]
    fn mineral_exit_side_cap_rejects_lost_footing_stock_and_flooded_exit() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = capped(SIDE_CAP, 27, dx, dz);
            let mut s = sim.snapshot();
            s.integrated = true;
            let w = &sim.world;
            let f = s.feet();
            assert!(lift(&s, w).is_none());
            s.inventory[0] = Some(crate::snapshot::Item::new("cobblestone", 32));
            let moves = lift(&s, w).expect("dry column one block away from the sealed inlet");
            let base = f.offset(-dx, 0, -dz);
            assert_eq!(moves[0].to, base);
            assert_eq!(moves.last().unwrap().to, base.up().up());
            assert!(moves.iter().all(|m| !m.breaks.contains(&f.up().up())));
            for (p, id) in [
                (base.down(), "air"),
                (base.up().up(), "gravel"),
                (base.offset(0, 4, 0), "water"),
                (f.offset(0, 3, 0), "lava"),
            ] {
                let mut bad = w.clone();
                bad.set(p, id);
                assert!(!retain_lift(&s, &bad, &moves, 0), "{p:?} {id}");
            }
        }
    }

    #[test]
    fn mineral_exit_side_cap_campaign_executes_only_with_placement_permission() {
        use super::super::{Brain, Json};
        for place in [false, true] {
            let mut sim = capped(SIDE_CAP, 27, 1, 0);
            sim.give(0, "cobblestone", 32);
            let mut s = sim.snapshot();
            s.integrated = true;
            let f = s.feet();
            let stage = Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("allowBreak", true)
                .with("allowPlace", place);
            let mut b = Brain::new("qa", "session".into());
            let result = b.call("agent.campaign_start", &stage, &s, &sim.world);
            assert_eq!(result.b("active"), Some(true));
            let mut c = b.campaign.take().unwrap();
            c.last_survey = Some(f);
            c.last = Json::obj();
            let hint = Json::obj()
                .with("kind", "scout")
                .with("lookFor", vec!["obsidian", "lava"])
                .with("nearbyMatches", 0);
            b.scout(&mut c, &s, &sim.world, &stage, &hint);
            if !place {
                assert_ne!(c.last.b("aquiferLift"), Some(true));
                continue;
            }
            assert_eq!(c.last.b("aquiferLift"), Some(true), "{}", c.last);
            let end = b.nav.moves.last().unwrap().to;
            b.campaign = Some(c);
            for _ in 0..480 {
                let mut now = sim.snapshot();
                now.integrated = true;
                let controls = b.tick(&now, &sim.world);
                sim.apply(&controls);
                if b.nav_task.is_none() {
                    break;
                }
            }
            assert_eq!(
                sim.snapshot().feet(),
                end,
                "{:?} {}",
                sim.pos,
                b.nav.status()
            );
            assert!(sim.world.block(f.up().up()).unwrap().standable());
            assert!(sim.world.block(f.offset(0, 2, 1)).unwrap().is_water());
            assert!(super::super::upwards_step(&sim.snapshot(), &sim.world, 0, None).is_some());
        }
    }

    #[test]
    fn mineral_exit_reverses_one_open_tread_then_turns_out_of_capped_scouts() {
        for (layers, base) in [(G7, 25), (G5, -39)] {
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let mut sim = capped(layers, base, dx, dz);
                let mut s = sim.snapshot();
                s.integrated = true;
                let f = s.feet();
                let w = &mut sim.world;
                assert!(bypass(&s, w, false).is_none());
                let moves =
                    bypass(&s, w, true).unwrap_or_else(|| panic!("base {base} dir {dx}/{dz}"));
                assert_eq!(moves[0].kind, MoveKind::Descend);
                assert_eq!(moves[0].to, f.offset(-dx, -1, -dz));
                assert!(moves[0].breaks.is_empty());
                assert_eq!(moves.last().unwrap().to.y, base + 1);
                assert!(
                    moves
                        .iter()
                        .skip(1)
                        .all(|m| m.kind != MoveKind::Descend && !m.breaks.contains(&f.down()))
                );
                assert_eq!(
                    moves.iter().filter(|m| m.kind == MoveKind::Ascend).count(),
                    2
                );
                if base < 0 {
                    assert!(moves.iter().any(|m| m.kind == MoveKind::Traverse));
                }
                assert!(!retain_route(&s, w, &moves, 0, false));
                for (p, id) in [
                    (moves[0].to.down(), "air"),
                    (moves[0].to, "water"),
                    (moves.last().unwrap().to.up(), "lava"),
                ] {
                    let mut bad = w.clone();
                    bad.set(p, id);
                    assert!(!retain_route(&s, &bad, &moves, 0, true));
                }
                for (i, m) in moves.iter().enumerate() {
                    assert!(retain_route(&s, w, &moves, i, true));
                    for &p in &m.breaks {
                        w.set(p, "air");
                        assert!(retain_route(&s, w, &moves, i, true));
                    }
                    s.pos = m.to.bottom_center();
                }
            }
        }
    }

    #[test]
    fn mineral_exit_campaign_preserves_scout_permissions_and_pins_the_recovery() {
        use super::super::{Brain, Json};
        for (layers, base) in [(G7, 25), (G5, -39)] {
            for (dig, fall) in [(true, 1), (true, 0), (false, 1)] {
                let mut sim = capped(layers, base, 1, 0);
                let mut s = sim.snapshot();
                s.integrated = true;
                let mut b = Brain::new("qa", "session".into());
                b.extra.settings.max_fall = fall;
                let stage = Json::obj()
                    .with("goal", "credits")
                    .with("freshWorld", true)
                    .with("allowBreak", dig);
                let result = b.call("agent.campaign_start", &stage, &s, &sim.world);
                assert_eq!(result.b("active"), Some(true));
                let mut c = b.campaign.take().unwrap();
                c.last_survey = Some(s.feet());
                c.last = Json::obj();
                let hint = Json::obj()
                    .with("kind", "scout")
                    .with("lookFor", vec!["obsidian", "lava"])
                    .with("nearbyMatches", 0);
                b.scout(&mut c, &s, &sim.world, &stage, &hint);
                if dig && fall == 1 {
                    assert_eq!(
                        c.last.s("strategy"),
                        Some("leave_aquifer_lip"),
                        "base {base} {}",
                        c.last
                    );
                    assert!(
                        b.nav.segment_complete
                            && b.nav.settings.allow_break
                            && !b.nav.settings.allow_place
                    );
                    assert_eq!(b.nav.moves[0].kind, MoveKind::Descend);
                    let end = b.nav.moves.last().unwrap().to;
                    b.campaign = Some(c);
                    for _ in 0..480 {
                        let mut now = sim.snapshot();
                        now.integrated = true;
                        let controls = b.tick(&now, &sim.world);
                        sim.apply(&controls);
                        if b.nav_task.is_none() {
                            break;
                        }
                    }
                    assert!(b.nav_task.is_none(), "base {base}: {}", b.nav.status());
                    assert_eq!(
                        sim.snapshot().feet(),
                        end,
                        "base {base} {:?} {}",
                        sim.pos,
                        b.nav.status()
                    );
                    assert!(sim.world.block(s.feet().down()).unwrap().standable());
                } else {
                    assert_ne!(c.last.s("strategy"), Some("leave_aquifer_lip"));
                }
            }
        }
    }

    #[test]
    fn bypass_keeps_support_under_a_buried_gravel_cap() {
        let mut sim = Sim::new(GridWorld::flat(), crate::geom::Vec3::new(0.5, -39., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let f = s.feet();
        let w = &mut sim.world;
        w.set(f, "air");
        w.set(f.up(), "air");
        assert!(bypass(&s, w, false).is_none());
        for x in -1..=3 {
            for z in -1..=2 {
                w.set(f.offset(x, 3, z), "gravel");
            }
        }
        let route = bypass(&s, w, false).expect("verified dry exit around gravel");
        assert_eq!(route.last().unwrap().to.y, f.y + 2);
        for m in &route {
            assert!(retain_aquifer(&s, w, m));
            assert!(m.breaks.iter().all(|p| !w.block(p.up()).unwrap().falls));
        }
        w.set(route[0].to.up().up(), "gravel");
        assert!(!retain_aquifer(&s, w, &route[0]));
    }

    #[test]
    fn flooded_gallery_returns_around_two_bends_without_opening_the_ceiling() {
        // A spent handle supply beneath a dripstone lake. The straight lanes
        // terminate under water. The dry diorite band turns twice before it
        // offers enough headroom for two consecutive steps.
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), crate::geom::Vec3::new(0.5, 30., 0.5));
            sim.give(0, "iron_pickaxe", 1);
            let mut s = sim.snapshot();
            s.integrated = true;
            let w = &mut sim.world;
            let at = |x: i32, y, z: i32| s.feet().offset(x * dx - z * dz, y, z * dx + x * dz);
            for x in -2..=6 {
                for z in -2..=7 {
                    if !(x == 0 && z == 0
                        || z == 1 && (0..=4).contains(&x)
                        || x == 4 && (1..=5).contains(&z))
                        && z < 6
                    {
                        w.set(at(x, 0, z), "copper_ore");
                    }
                    if z < 5 {
                        w.set(at(x, 3, z), "water");
                    }
                }
            }
            w.set(at(0, 0, 0), "air");
            w.set(at(0, 1, 0), "air");
            w.set(at(-1, 1, 1), "dripstone_block");
            let moves = bypass(&s, w, false).expect("dry rising lane beyond the water cap");
            assert_eq!(moves.len(), 11);
            assert_eq!(moves.last().unwrap().to.y, s.feet().y + 2);
            assert!(moves.iter().all(|m| retain_aquifer(&s, w, m)
                && m.breaks.iter().all(|&p| w.block(p).unwrap().id == "stone")));
            w.set(at(2, 2, 1), "water");
            assert!(!retain_aquifer(&s, w, &moves[2]));
            assert!(bypass(&s, w, false).is_none());
        }
    }

    #[test]
    fn water_cap_backs_down_only_for_a_proven_net_gain() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), crate::geom::Vec3::new(0.5, 23., 0.5));
            sim.give(0, "diamond_pickaxe", 1);
            let mut s = sim.snapshot();
            s.integrated = true;
            let f = s.feet();
            let w = &mut sim.world;
            let at = |i, y, j| f.offset(i * x - j * z, y, i * z + j * x);
            for h in 0..=1 {
                w.set(at(0, h, 0), "air");
            }
            for h in -1..=1 {
                w.set(at(1, h, 0), "air");
            }
            let cap = at(0, 2, 0);
            w.set(cap, "andesite");
            w.set(cap.up(), "water");
            for i in [-1, 1] {
                w.set(at(2, 0, i), "air");
                w.set(at(0, 0, i), "coal_ore");
            }
            w.set(at(-1, 0, 0), "coal_ore");
            assert!(super::super::upwards_step(&s, w, 0, None).is_none());
            assert!(super::super::lateral_escape(&s, w).is_none());
            let route = aquifer_exit(&s, w).unwrap();
            assert_eq!(route.len(), 3);
            assert_eq!(route[0].to, at(1, -1, 0));
            assert!(route[0].breaks.is_empty());
            assert_eq!(route[1].to, at(2, 0, 0));
            assert_eq!(route[2].to, at(3, 1, 0));
            for (q, id) in [
                (at(1, -2, 0), "gravel"),
                (cap.up(), "stone"),
                (at(2, 0, 0), "chest"),
                (at(3, 2, 0), "lava"),
                (at(3, 3, 0), "gravel"),
                (at(3, 0, 0), "air"),
                (at(2, 2, 1), "water"),
                (at(1, 0, 0), "stone"),
            ] {
                let mut bad = w.clone();
                bad.set(q, id);
                assert!(aquifer_exit(&s, &bad).is_none(), "{q:?} {id}");
            }
            let mut bad = w.clone();
            bad.set(at(3, 2, 1), "water");
            assert!(!retain_aquifer(&s, &bad, &route[2]));
            for m in &route {
                assert!(retain_aquifer(&s, w, m));
                for &q in &m.breaks {
                    assert!(q != cap && !route.iter().any(|step| step.to.down() == q));
                    w.set(q, "air");
                    assert!(retain_aquifer(&s, w, m));
                }
                s.pos = m.to.bottom_center();
            }
            assert_eq!(s.feet().y, f.y + 1);
        }
    }

    // O21, translated 5 x 5 x 5 window centred at the last landing.
    // The only supported next tread is the south one in this orientation.
    fn pocket(dx: i32, dz: i32, mineral: &str) -> (Snapshot, GridWorld, BlockPos) {
        let f = BlockPos::new(0, -12, 0);
        let mut sim = Sim::new(GridWorld::flat(), f.bottom_center());
        sim.give(0, "diamond_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        for (y, rows) in [
            ["..ddd", "dd..d", ".dd.d", "sddd.", "ssdd."],
            [".dddd", "dd..d", ".....", "ssss.", "ssss."],
            ["dddds", "dd.d.", ".....", "ssss.", "ssssd"],
            ["dddss", "ddsss", "sssss", "sssss", "sssss"],
            ["ddsss", "ddsss", "dssss", "sssss", "sssss"],
        ]
        .into_iter()
        .enumerate()
        {
            for (z, row) in rows.into_iter().enumerate() {
                for (x, b) in row.bytes().enumerate() {
                    let (x, z) = (x as i32 - 2, z as i32 - 2);
                    sim.world.set(
                        f.offset(x * dz + z * dx, y as i32 - 1, z * dz - x * dx),
                        match b {
                            b'd' => "deepslate",
                            b's' => mineral,
                            _ => "air",
                        },
                    );
                }
            }
        }
        (s, sim.world, f.offset(dx, 1, dz))
    }

    #[test]
    fn rising_cut_preserves_both_supports_and_rechecks_after_each_break() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for mineral in ["sulfur", "cinnabar"] {
                let (s, mut w, to) = pocket(dx, dz, mineral);
                assert!(super::super::upwards_step(&s, &w, 0, None).is_none());
                let m = step(&s, &w, None).unwrap();
                assert_eq!(m.to, to);
                assert_eq!(m.breaks, [s.feet().up().up(), to, to.up()]);
                for &p in &m.breaks {
                    w.set(p, "air");
                    assert!(retain(&s, &w, &m));
                }
                assert!(
                    w.block(to.down()).unwrap().full() && w.block(s.feet().down()).unwrap().full()
                );
            }
        }
    }

    #[test]
    fn spent_lake_campaign_uses_exactly_one_authorized_ascent() {
        use super::super::{Brain, Json};
        let (s, w, to) = pocket(0, 1, "sulfur");
        for allow in [true, false] {
            let mut brain = Brain::new("qa", "session".into());
            let stage = Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("allowBreak", allow);
            let reply = brain.call("agent.campaign_start", &stage, &s, &w);
            if !allow && reply.b("active") != Some(true) {
                continue;
            }
            let mut c = brain.campaign.take().unwrap();
            c.last = Json::obj();
            c.stationary_surveys = 4;
            c.last_survey = Some(s.feet());
            c.stair_exit = Some((s.dimension.clone(), s.feet().offset(0, 76, 0)));
            let hint = Json::obj()
                .with("kind", "scout")
                .with("lookFor", vec!["obsidian", "lava"])
                .with("nearbyMatches", 0);
            brain.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.b("mineralExit") == Some(true), allow, "{}", c.last);
            if allow {
                assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
                assert_eq!(brain.nav.moves.len(), 1);
                assert_eq!(brain.nav.moves[0].to, to);
                assert!(
                    brain.nav.settings.allow_break
                        && !brain.nav.settings.allow_place
                        && !brain.nav.settings.allow_water
                );
            }
        }
    }

    #[test]
    fn changed_faces_liquid_and_unstable_ceilings_stop_a_pinned_step() {
        let (mut s, w, to) = pocket(0, 1, "sulfur");
        let m = step(&s, &w, None).unwrap();
        for id in [
            "lava",
            "water",
            "gravel",
            "potent_sulfur",
            "magma_block",
            "chest",
            "diamond_ore",
        ] {
            for p in [to.up().up(), to.offset(1, 0, 0), to, to.down()] {
                let mut altered = w.clone();
                altered.set(p, id);
                assert!(!retain(&s, &altered, &m), "{p:?} {id}");
                assert!(step(&s, &altered, None).is_none(), "{p:?} {id}");
            }
        }
        s.inventory[0] = None;
        assert!(step(&s, &w, None).is_none());
    }
}
