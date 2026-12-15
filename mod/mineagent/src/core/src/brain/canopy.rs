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
}

fn candidate(s: &Snapshot, w: &dyn BlockView, dx: i32, dz: i32) -> Option<(bool, Move)> {
    let from = s.feet();
    let to = from.offset(dx, -1, dz);
    let floor = to.down();
    let b = w.block(floor)?;
    if !dry(&b) || !b.full() || !b.standable() {
        return None;
    }
    let leaf = b.id.ends_with("_leaves");
    if !leaf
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
    let swept = [to.up().up(), to.up(), to];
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
    let mut cost = cost::WALK_ONE_BLOCK + cost::fall_ticks(1.);
    let mut breaks = Vec::new();
    for p in swept {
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
        interact::exposed_hit(&Cleared(w, &breaks), s.eye(), p)?;
        breaks.push(p);
        cost += extra;
    }
    if !anchored(w, from.down(), &breaks) || (leaf && !anchored(w, floor, &breaks)) {
        return None;
    }
    Some((
        leaf,
        Move {
            from,
            to,
            kind: MoveKind::Descend,
            cost,
            breaks,
            place: None,
            sprint: false,
        },
    ))
}

pub(super) fn descent(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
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
        || delta.x.abs() > 0.2
        || delta.z.abs() > 0.2
        || !pass(&w.block(from)?)
        || !pass(&w.block(from.up())?)
    {
        return None;
    }
    natural(w, from.down())?;
    SIDES
        .into_iter()
        .filter_map(|(dx, dz)| candidate(s, w, dx, dz))
        .min_by_key(|(leaf, m)| (*leaf, m.breaks.len()))
        .map(|(_, m)| m)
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
