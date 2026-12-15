//! One adjacent tread for the authorized stone scout. Reobserve after
//! every descent; never queue cuts down a column or through the player's feet.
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
        .filter(|d| (1..=6).contains(d))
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
                "short_grass" | "tall_grass" | "short_dry_grass" | "tall_dry_grass" | "fern"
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

fn candidate(
    s: &Snapshot,
    w: &dyn BlockView,
    from: BlockPos,
    (dx, dz): (i32, i32),
    level: bool,
    trunk: bool,
) -> Option<(bool, Move)> {
    let to = from.offset(dx, if level { 0 } else { -1 }, dz);
    let floor = to.down();
    let b = w.block(floor)?;
    if !dry(&b) || !b.full() || !b.standable() {
        return None;
    }
    let leaf = b.id.ends_with("_leaves");
    if (level || trunk) && !leaf && !branch(&b) {
        return None;
    }
    if !level
        && !trunk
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
    let column = [to.up().up(), to.up(), to];
    let swept = if level { &column[1..] } else { &column[..] };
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
    let mut cost = cost::WALK_ONE_BLOCK + if level { 0. } else { cost::fall_ticks(1.) };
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
        natural(w, p)?;
        let extra = ctx.clear_cost(p);
        if extra >= cost::INF {
            return None;
        }
        interact::exposed_hit(&Cleared(w, &breaks), eye, p)?;
        breaks.push(p);
        cost += extra;
    }
    if (!branch(&w.block(from.down())?) && !anchored(w, from.down(), &breaks))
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
                if let Some((true, _)) = candidate(s, &view, at, dir, false, false) {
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
            if let Some((_, step)) = candidate(s, &view, at, dir, true, false) {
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
    Some(from)
}

// A giant spruce can hide every nearby trunk face beneath a cap. Search
// up to three adjacent treads, clearing only natural leaves. Require a
// pickup shelf and an anchor independent of the log we intend to harvest.
// Leave the actual log selection and all item receipts to the next plan.
pub(super) fn trunk_step(s: &Snapshot, w: &dyn BlockView, ids: &[&str]) -> Option<Move> {
    let start = origin(s, w, false)?;
    if !ids.iter().any(|id| id.ends_with("_log")) {
        return None;
    }
    let heels = Aabb::entity(s.pos.sub(crate::geom::Vec3::new(0., 0.1, 0.)), 0.6, 0.1);
    let mut seen = vec![start];
    let mut queue = std::collections::VecDeque::from([(start, None::<Move>, Vec::new(), 0)]);
    while let Some((at, first, cuts, depth)) = queue.pop_front() {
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
        if depth == 3 || seen.len() >= 28 {
            continue;
        }
        for level in [true, false] {
            for dir in SIDES {
                let q = at.offset(dir.0, if level { 0 } else { -1 }, dir.1);
                if seen.contains(&q) {
                    continue;
                }
                let Some((_, m)) = candidate(s, &view, at, dir, level, true) else {
                    continue;
                };
                if first.is_none() && m.breaks.iter().any(|&p| heels.intersects(&Aabb::block(p))) {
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
    let from = origin(s, w, true)?;
    SIDES
        .into_iter()
        .filter_map(|dir| candidate(s, w, from, dir, false, false))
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
