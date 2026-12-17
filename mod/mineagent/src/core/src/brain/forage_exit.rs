//! A bank under a low canopy may need a sideways move before a climb.
//! The ordinary food survey can spend its entire A* slice on distant
//! candidates. Return the checked moves themselves for this short escape.
use super::{BlockPos, BlockView, Snapshot, buried, horizontal_dist_sqr, return_path};
use crate::path::{
    Move,
    MoveKind::{Ascend, Descend, Traverse},
};
use std::collections::{BTreeSet, VecDeque};

pub(super) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
) -> Option<Vec<Move>> {
    let start = s.feet();
    let dry = |p: BlockPos| {
        return_path::safe(s, w, p)
            && w.block(p.down())
                .is_some_and(|b| !b.id.ends_with("_leaves"))
            && !s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(p.center()) < 64.
            })
    };
    if !s.in_world
        || s.dead
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || !s.pos.is_finite()
        || s.screen_open
        || s.menu.is_some()
        || start.y < 48
        || buried(w, start)
        || !dry(start)
    {
        return None;
    }
    let mut queue = VecDeque::from([(start, Vec::<Move>::new())]);
    let mut seen = BTreeSet::from([start]);
    let mut best = None;
    let limit = span.clamp(2., 6.) as usize;
    'search: while let Some((from, path)) = queue.pop_front() {
        if path.len() >= limit {
            continue;
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for (dy, kind, back) in [
                (0, Traverse, Traverse),
                (1, Ascend, Descend),
                (-1, Descend, Ascend),
            ] {
                let to = from.offset(dx, dy, dz);
                if to.y < start.y - 1 || to.y > start.y + 3 || seen.contains(&to) || !dry(to) {
                    continue;
                }
                let Some(m) = return_path::dry_step(s, w, from, to, kind) else {
                    continue;
                };
                if return_path::dry_step(s, w, to, from, back).is_none() {
                    continue;
                }
                seen.insert(to);
                let mut leg = path.clone();
                leg.push(m);
                let distance = horizontal_dist_sqr(start, to);
                // Require a genuinely new stance, open overhead for the next
                // climb. Do not bounce back to a recently failed shoulder.
                if distance >= 4
                    && !buried(w, to)
                    && w.block(to.up().up())
                        .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None)
                    && !recent.iter().any(|&(p, t)| {
                        s.tick >= t && s.tick - t < 600 && horizontal_dist_sqr(p, to) <= 4
                    })
                {
                    let rank = distance + 4 * i64::from(to.y - start.y) - leg.len() as i64;
                    if best.as_ref().is_none_or(|(old, _)| rank > *old) {
                        best = Some((rank, leg.clone()));
                    }
                }
                if seen.len() >= 32 {
                    break 'search;
                }
                queue.push_back((to, leg));
                break;
            }
        }
    }
    best.map(|(_, moves)| moves)
}
