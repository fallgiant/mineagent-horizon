//! Escape a narrow ledge where the wider reversible survey cannot begin.
use super::*;
use crate::path::{Move, MoveKind, PathContext};
use std::collections::{BTreeSet, VecDeque};

pub(super) fn descent(s: &Snapshot, w: &dyn BlockView, limit: i32) -> Option<Vec<Move>> {
    let start = s.feet();
    if start.y < 96
        || limit < 1
        || !s.integrated
        || s.creative
        || !s.on_ground
        || s.health < 14.
        || s.food < 10
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.using_item
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 324.
        })
    {
        return None;
    }
    let ctx = PathContext {
        allow_break: false,
        allow_place: false,
        allow_parkour: false,
        allow_sprint: false,
        allow_water: false,
        max_fall: limit.min(2),
        ..PathContext::new(w, &|_| None)
    };
    let mut q = VecDeque::from([(start, Vec::new())]);
    let mut seen = BTreeSet::from([start]);
    let mut neighbours = Vec::new();
    while let Some((p, path)) = q.pop_front() {
        if path.len() >= 6 || seen.len() > 48 {
            break;
        }
        neighbours.clear();
        ctx.neighbours(p, &mut neighbours);
        for m in neighbours.drain(..) {
            let to = m.to;
            if !matches!(
                m.kind,
                MoveKind::Traverse | MoveKind::Descend | MoveKind::Fall
            ) || to.y > p.y
                || p.y - to.y > limit.min(2)
                || !m.breaks.is_empty()
                || m.place.is_some()
                || !return_path::safe(s, w, to)
                || !w.block(to.down()).is_some_and(|b| {
                    !b.dangerous
                        && !b.unsafe_floor
                        && !b.id.ends_with("_leaves")
                        && !b.id.contains("ice")
                })
                || !seen.insert(to)
            {
                continue;
            }
            let mut route = path.clone();
            route.push(m);
            // Do not commit to an isolated shelf. Require a dry onward step.
            if to.y <= start.y - 2
                && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .into_iter()
                    .any(|(dx, dz)| {
                        [0, -1].into_iter().any(|dy| {
                            let end = to.offset(dx, dy, dz);
                            end != p
                                && return_path::surface_step(
                                    s,
                                    w,
                                    to,
                                    end,
                                    if dy == 0 {
                                        MoveKind::Traverse
                                    } else {
                                        MoveKind::Descend
                                    },
                                )
                                .is_some()
                        })
                    })
            {
                return Some(route);
            }
            q.push_back((to, route));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    #[test]
    fn only_leave_powder_edge_toward_checked_runout() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 141., 0.5));
            let mut s = sim.snapshot();
            s.integrated = true;
            let f = s.feet();
            let w = &mut sim.world;
            w.set(f.down(), "stone");
            w.set(f, "snow[layers=1]");
            w.set(f.offset(-z, 0, x), "powder_snow");
            for i in 1..=3 {
                w.set(f.offset(i * x, -3, i * z), "stone");
            }
            assert!(descent(&s, w, 1).is_none());
            assert_eq!(descent(&s, w, 2).unwrap()[0].to, f.offset(x, -2, z));
            w.set(f.offset(2 * x, -3, 2 * z), "air");
            assert!(descent(&s, w, 2).is_none());
        }
    }
}
