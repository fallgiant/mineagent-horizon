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

// When the obvious runout ends on a cliff, heading back up to the previous
// ledge can immediately reselect that same drop. Look sideways through the
// spur for a *different* open hillside. All excavation stays at the initial
// foot and head levels, leaving a dry return corridor even if interrupted.
const SIDES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
const MAX_STEPS: usize = 16;
const MAX_CUTS: usize = 22;

fn quiet(s: &Snapshot, p: BlockPos) -> bool {
    !s.entities.iter().any(|e| {
        e.is_player
            || e.short_kind() == "player"
            || e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(p.center()) <= 18. * 18.
    })
}

fn natural(b: &crate::blocks::BlockInfo) -> bool {
    matches!(
        b.id.as_str(),
        "stone" | "grass_block" | "dirt" | "coarse_dirt" | "andesite" | "diorite" | "granite"
    ) && b.full()
        && b.standable()
        && !b.falls
        && b.fluid == crate::blocks::Fluid::None
        && !b.avoid_break
}

fn shelf_step(s: &Snapshot, w: &dyn BlockView, from: BlockPos, to: BlockPos) -> Option<Move> {
    if from.y != to.y
        || from.dist_sqr(to) != 1
        || !w.block(to.down()).is_some_and(|b| natural(&b))
        || !quiet(s, to)
    {
        return None;
    }
    let mut breaks = Vec::new();
    let mut cost = crate::path::cost::WALK_ONE_BLOCK;
    for q in [to.up(), to] {
        let b = w.block(q)?;
        if b.passable()
            && !b.climbable
            && b.fluid == crate::blocks::Fluid::None
            && !b.dangerous
            && (b.is_air()
                || matches!(
                    b.id.as_str(),
                    "snow" | "short_grass" | "pink_petals" | "glow_lichen"
                ))
        {
            continue;
        }
        if !natural(&b) {
            return None;
        }
        cost += inventory::route_break_ticks(s, &b)?;
        breaks.push(q);
    }
    // Neither head removal nor a partial retry may release falling blocks
    // or open a lateral reservoir. Do not route through a built ceiling.
    let cap = w.block(to.up().up())?;
    if cap.falls
        || cap.dangerous
        || cap.fluid != crate::blocks::Fluid::None
        || !(cap.is_air() || natural(&cap) || cap.id == "snow")
    {
        return None;
    }
    for (dx, dz) in SIDES {
        for dy in [0, 1] {
            let b = w.block(to.offset(dx, dy, dz))?;
            if b.dangerous || b.unsafe_floor || b.fluid != crate::blocks::Fluid::None {
                return None;
            }
        }
    }
    Some(Move {
        from,
        to,
        kind: MoveKind::Traverse,
        cost,
        breaks,
        place: None,
        sprint: false,
    })
}

pub(super) fn retain(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    if m.place.is_some()
        || m.sprint
        || !quiet(s, m.from)
        || !quiet(s, m.to)
        || !w.block(m.from.down()).is_some_and(|b| natural(&b))
    {
        return false;
    }
    match m.kind {
        MoveKind::Traverse => shelf_step(s, w, m.from, m.to)
            .is_some_and(|step| step.breaks.iter().all(|p| m.breaks.contains(p))),
        MoveKind::Descend => {
            // still_safe checks reverse ascent trails, which exclude descents.
            m.from.y == m.to.y + 1
                && m.from.dist_sqr(m.to) == 2
                && m.breaks.is_empty()
                && return_path::dry_step(s, w, m.from, m.to, m.kind).is_some()
                && w.block(m.to.down()).is_some_and(|b| natural(&b))
        }
        _ => false,
    }
}

fn lower_runout(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Move> {
    if !return_path::safe(s, w, p) || !w.block(p.up().up()).is_some_and(|b| b.is_air()) {
        return None;
    }
    for (dx, dz) in SIDES {
        let low = p.offset(dx, -1, dz);
        let Some(m) = return_path::dry_step(s, w, p, low, MoveKind::Descend) else {
            continue;
        };
        if !retain(s, w, &m) {
            continue;
        }
        for (x, z) in SIDES {
            let end = low.offset(x, -1, z);
            if let Some(next) = return_path::dry_step(s, w, low, end, MoveKind::Descend)
                && retain(s, w, &next)
            {
                return Some(m);
            }
        }
    }
    None
}

pub(super) fn shelf(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    let start = s.feet();
    if !s.in_world
        || !s.integrated
        || s.dead
        || s.creative
        || !s.on_ground
        || start.y < 96
        || s.health < 14.
        || s.food < 10
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.using_item
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.screen_open
        || s.menu.is_some()
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !s
            .players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        || !quiet(s, start)
        || !w.block(start.down()).is_some_and(|b| natural(&b))
        || !s.inventory.iter().take(36).flatten().any(|it| {
            it.short().ends_with("_pickaxe")
                && it
                    .durability_left()
                    .is_some_and(|left| left > MAX_CUTS as u32)
        })
    {
        return None;
    }
    // Memoize the shared side/cap checks. On budget exhaustion unknown
    // terrain can only remove candidates, never satisfy a safety proof.
    use std::{cell::RefCell, collections::BTreeMap};
    struct View<'a>(
        &'a dyn BlockView,
        RefCell<BTreeMap<BlockPos, Option<crate::blocks::BlockInfo>>>,
    );
    impl BlockView for View<'_> {
        fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
            let mut cache = self.1.borrow_mut();
            if cache.len() >= 1600 && !cache.contains_key(&p) {
                return None;
            }
            cache.entry(p).or_insert_with(|| self.0.block(p)).clone()
        }
    }
    let w = &View(w, RefCell::new(BTreeMap::new()));
    let mut queue = VecDeque::from([(start, 0, 0)]);
    let mut seen = BTreeSet::from([start]);
    let mut parent = BTreeMap::new();
    while let Some((from, steps, cuts)) = queue.pop_front() {
        if steps >= MAX_STEPS || seen.len() > 470 {
            continue;
        }
        for (dx, dz) in SIDES {
            let to = from.offset(dx, 0, dz);
            if !seen.insert(to) {
                continue;
            }
            let Some(m) = shelf_step(s, w, from, to) else {
                continue;
            };
            let total = cuts + m.breaks.len();
            if total > MAX_CUTS {
                continue;
            }
            let open = m.breaks.is_empty();
            parent.insert(to, m);
            if open
                && total > 0
                && to.dist_sqr(start) >= 16
                && let Some(down) = lower_runout(s, w, to)
            {
                let mut route = vec![down];
                let mut cursor = to;
                while cursor != start {
                    let m = parent.remove(&cursor)?;
                    cursor = m.from;
                    route.push(m);
                }
                route.reverse();
                return Some(route);
            }
            queue.push_back((to, steps + 1, total));
        }
    }
    None
}

#[cfg(test)]
mod shelf_tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };
    fn spur(dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos) {
        // Translate the S37 cliff profile relative to the lowest loop
        // landing. Open cells lie between several grass-capped ribs.
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 124., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut w = sim.world;
        let at = |x: i32, y: i32, z: i32| s.feet().offset(x * dx - z * dz, y, x * dz + z * dx);
        for (x, z, layers) in [
            (0, 0, "s"),
            (0, 1, "dsdg"),
            (1, 1, "g"),
            (1, 2, "sdddg"),
            (2, 2, "g"),
            (2, 3, "sdddg"),
            (2, 4, "ssddg"),
            (3, 4, "dg"),
            (3, 5, "ssddg"),
            (3, 6, "ssdddg"),
            (4, 6, "ddg"),
            (4, 7, "sdddg"),
            (5, 7, "g"),
            (5, 8, "ddg"),
            (5, 9, "sg"),
            (6, 9, "g"),
        ] {
            for (i, b) in layers.bytes().enumerate() {
                w.set(
                    at(x, i as i32 - 1, z),
                    match b {
                        b's' => "stone",
                        b'g' => "grass_block",
                        _ => "dirt",
                    },
                );
            }
        }
        w.set(at(0, 0, 0), "snow[layers=1]");
        w.set(at(1, -4, 0), "grass_block");
        w.set(at(6, -2, 8), "grass_block");
        w.set(at(7, -3, 8), "grass_block");
        let lower = at(6, -1, 8);
        (s, w, lower)
    }

    #[test]
    fn spur_tunnel_reaches_a_downhill_runout_in_all_rotations() {
        for (dx, dz) in SIDES {
            let (mut s, mut w, lower) = spur(dx, dz);
            let route = shelf(&s, &w).unwrap();
            assert_eq!(route.len(), 16);
            assert_eq!(route.last().unwrap().to, lower);
            assert_eq!(route.iter().map(|m| m.breaks.len()).sum::<usize>(), 20);
            for m in &route {
                assert_eq!(m.from, s.feet());
                assert!(retain(&s, &w, m));
                for &p in &m.breaks {
                    assert!(p == m.to || p == m.to.up());
                    w.set(p, "air");
                    assert!(retain(&s, &w, m));
                }
                assert!(return_path::safe(&s, &w, m.to));
                s.pos = m.to.bottom_center();
            }
        }
    }

    #[test]
    fn refuse_unproven_or_changed_spurs() {
        let (s, w, lower) = spur(1, 0);
        let route = shelf(&s, &w).unwrap();
        for (q, id) in [
            (lower.offset(1, -2, 0), "air"),
            (route[0].to.up(), "furnace"),
            (route[0].to.up().up(), "sand"),
            (route[0].to.offset(-1, 0, 0), "lava"),
            (route[2].to.down(), "air"),
        ] {
            let mut blocked = w.clone();
            blocked.set(q, id);
            assert!(shelf(&s, &blocked).is_none(), "{q:?} {id}");
            if q != lower.offset(1, -2, 0) {
                assert!(route.iter().any(|m| !retain(&s, &blocked, m)));
            }
        }
        let mut invalid = route.last().unwrap().clone();
        invalid.from = invalid.from.offset(0, 0, 1);
        assert!(!retain(&s, &w, &invalid));
        let mut changed = w.clone();
        changed.set(route[1].to, "stone");
        assert!(
            !retain(&s, &changed, &route[1]),
            "never add a cut after dispatch"
        );
        let mut weak = s.clone();
        weak.inventory[0] = Some(Item::new("stick", 1));
        assert!(shelf(&weak, &w).is_none());
        let mut danger = s.clone();
        danger.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: lower.center(),
            ..Default::default()
        });
        assert!(shelf(&danger, &w).is_none());
        assert!(!retain(&danger, &w, &route[0]));
    }
}
