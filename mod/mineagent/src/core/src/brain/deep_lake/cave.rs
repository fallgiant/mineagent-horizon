//! Take one look into an open cavern, without spending another mining flight.
//! The next handoff first runs the normal visible-bank and cooling checks.
use super::super::return_path::{self, dry_step};
use super::*;

// Compare the air space an already fundable gallery could expose. Require
// a two-high, three-deep aperture with lateral space and extra headroom,
// not a single air pocket, a narrow abandoned bore, or a fluid signature.
// Never examine the chamber floor to pick a direction. The actual bank
// survey still needs a live source ray from the grounded player.
pub(super) fn window(w: &dyn BlockView, p: BlockPos, dx: i32, dz: i32) -> bool {
    let air = |q| w.block(q).is_some_and(|b| b.is_air());
    [(dx, dz), (dz, -dx), (-dz, dx)].into_iter().any(|(x, z)| {
        let mid = p.offset(2 * x, 0, 2 * z);
        air(mid.up().up())
            && (1..=3).all(|n| {
                let q = p.offset(n * x, 0, n * z);
                air(q) && air(q.up())
            })
            && [-1, 1].into_iter().all(|side| {
                let q = mid.offset(side * z, 0, -side * x);
                air(q) && air(q.up())
            })
    })
}

// The first four cuts always follow the selected heading. Preview one
// possible turn at the next handoff as well, so an off-axis chamber need
// not sit exactly on the old stair bearing. No turn is stored or executed
// until a fresh observation from that junction.
pub(super) fn gallery_hint(
    w: &dyn BlockView,
    start: BlockPos,
    dx: i32,
    dz: i32,
    reach: i32,
) -> Option<(i32, (i32, i32))> {
    let tip = start.offset(dx * FLIGHT, 0, dz * FLIGHT);
    let straight = (1..=reach)
        .find(|&n| window(w, start.offset(dx * n, 0, dz * n), dx, dz))
        .map(|n| (n, (dx, dz)));
    let end = straight.map_or(reach, |(n, _)| n - 1).min(3 * FLIGHT);
    for n in FLIGHT + 1..=end {
        for (x, z) in [(dz, -dx), (-dz, dx)] {
            let at = tip.offset((n - FLIGHT) * x, 0, (n - FLIGHT) * z);
            if window(w, at, x, z) {
                return Some((n, (x, z)));
            }
        }
    }
    straight
}

#[derive(Clone, Default)]
pub(super) struct Look {
    path: Vec<BlockPos>,
    returning: bool,
    spent: bool,
}

impl Look {
    pub(super) fn active(&self) -> bool {
        !self.path.is_empty()
    }

    pub(super) fn spent(&self) -> bool {
        self.spent
    }
}

// Require a clear straight aisle, with no loose ceiling, exposed lip or
// close threat at either end. Check these again for the trip back.
fn aisle(s: &Snapshot, w: &dyn BlockView, a: BlockPos, b: BlockPos) -> Option<Move> {
    let (x, z) = (b.x - a.x, b.z - a.z);
    if a.y != b.y
        || x.abs() + z.abs() != 1
        || ![a, b].into_iter().all(|p| {
            [p, p.up()]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| b.is_air()))
                && w.block(p.up().up())
                    .is_some_and(|b| !b.falls && !b.dangerous && b.fluid == Fluid::None)
                && [-1, 1].into_iter().all(|d| {
                    w.block(p.offset(d * z, -1, -d * x)).is_some_and(|b| {
                        b.full()
                            && b.standable()
                            && !b.unsafe_floor
                            && !b.falls
                            && b.fluid == Fluid::None
                    })
                })
                && !s.entities.iter().any(|e| {
                    e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(p.center()) <= 144.
                })
        })
    {
        return None;
    }
    dry_step(s, w, b, a, MoveKind::Traverse)?;
    dry_step(s, w, a, b, MoveKind::Traverse)
}

impl Probe {
    pub(super) fn cave_walk(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
    ) -> Option<Vec<Move>> {
        let start = s.feet();
        let pending = self.look.active();
        if self.done {
            return None;
        }
        if pending && self.end == Some(start) {
            self.look.path.clear();
            self.rejoining = false;
            return None;
        }
        if pending {
            // If the observed prefix no longer matches, hand off to ordinary
            // safety and return logic. Never cut from this provisional site.
            self.done = true;
            self.rejoining = false;
            self.decision = "cave_interrupted";
        } else if self.rejoining
            || self.look.spent()
            || self.legs == 0
            || self.end != Some(start)
            || self.columns.last() != Some(&start)
            || !(BANK_Y..=BANK_Y + 10).contains(&start.y)
        {
            return None;
        }
        if !authorized(stage)
            || stage.get("lakeSearchLegs").is_some()
            || !deep_meal::equipped(s, self.flat.min(FLAT_LEGS))
            || deep_meal::reserve(s) < 8
            || s.damage_taken > 0.
            || s.using_item
            || !s.pos.is_finite()
            || (s.pos.y - start.y as f64).abs() > 0.05
            || !trail.recorded(start)
        {
            return None;
        }
        if pending {
            if self.look.returning {
                return None;
            }
            let index = self.look.path.iter().position(|p| *p == start)?;
            let mut back = Vec::new();
            for pair in self.look.path[..=index].windows(2).rev() {
                if !trail.recorded(pair[0]) {
                    return None;
                }
                back.push(aisle(s, w, pair[1], pair[0])?);
            }
            if back.is_empty() || !return_path::safe_heading(s, w, &back) {
                return None;
            }
            self.look.returning = true;
            self.done = false;
            self.rejoining = true;
            self.decision = "return_cave";
            return Some(back);
        }

        let mut best = Vec::new();
        for (dx, dz) in AXES {
            let mut path = Vec::new();
            let mut from = start;
            for n in 1..=6 {
                let to = from.offset(dx, 0, dz);
                if trail.recorded(to) || self.columns.contains(&to) || self.old_site(to, OLD_TUNNEL)
                {
                    break;
                }
                let Some(m) = aisle(s, w, from, to) else {
                    break;
                };
                path.push(m);
                from = to;
                // Don't follow a buried fluid, or a narrow continuation of
                // the existing gallery. A visible lateral opening at eye
                // height plus extra headroom identifies a wider chamber.
                if n >= 3
                    && path.len() > best.len()
                    && w.block(to.up().up()).is_some_and(|b| b.is_air())
                    && crate::combat::line_of_sight(w, s.eye(), to.up().up().center())
                    && [-1, 1].into_iter().any(|d| {
                        let side = to.offset(d * dz, 1, -d * dx);
                        w.block(side).is_some_and(|b| b.is_air())
                            && crate::combat::line_of_sight(w, s.eye(), side.center())
                    })
                    && return_path::safe_heading(s, w, &path)
                {
                    best = path.clone();
                }
            }
        }
        if best.is_empty() {
            return None;
        }
        let capacity = if self.mouth.is_some() {
            return_path::PROBE_CAPACITY
        } else {
            return_path::CAPACITY
        };
        if self.columns.len() + best.len() > capacity
            || self.mouth.is_some() && !trail.from_surface_probe()
            || !trail.route(s, w)?.last().is_some_and(|m| m.to.y > start.y)
            || self.shaft && !self.shaft_return(s, w, stage)
        {
            return None;
        }
        self.look.spent = true;
        self.look.path = std::iter::once(start)
            .chain(best.iter().map(|m| m.to))
            .collect();
        self.rejoining = true;
        self.decision = "cave_sightline";
        Some(best)
    }
}
