//! A mineral survey can stop on the roof of a large cave. A target Y
//! alone gives no evidence of a landing, or even a safe first move.
//! Search the supported level shelf for one real stair instead.
use super::*;
use crate::blocks::Fluid;
use crate::path::{Move, MoveKind, cost};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

fn base(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.falls
            && !b.climbable
            && !b.avoid_break
            && !b.unsafe_floor
            && !b.dangerous
            && b.fluid == Fluid::None
            && !b.id.ends_with("_leaves")
    })
}

// Each column is independent of earlier cuts. Clear the head before
// the feet and only then break a tread above a verified lower floor.
fn edge(s: &Snapshot, ctx: &PathContext<'_>, from: BlockPos, to: BlockPos) -> Option<Move> {
    let w = ctx.world;
    let down = to.y < from.y;
    if !base(w, to.down())
        || cave_exposure(s, w, to)
        || s.entities.iter().any(|e| {
            e.alive && (e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(to.center()) < 100.
        })
        || !w
            .block(to.offset(0, if down { 3 } else { 2 }, 0))
            .is_some_and(|b| !b.falls && !b.dangerous && b.fluid == Fluid::None)
    {
        return None;
    }
    let mut breaks = vec![];
    let mut ticks = cost::WALK_ONE_BLOCK;
    for dy in (0..=if down { 2 } else { 1 }).rev() {
        let q = to.offset(0, dy, 0);
        let b = w.block(q)?;
        if b.dangerous || b.unsafe_floor || b.fluid != Fluid::None || !dry_sides(w, q) {
            return None;
        }
        if b.is_air() {
            continue;
        }
        if !matches!(
            b.id.as_str(),
            "stone"
                | "deepslate"
                | "andesite"
                | "diorite"
                | "granite"
                | "tuff"
                | "calcite"
                | "dirt"
                | "grass_block"
        ) || !b.breakable()
            || b.avoid_break
        {
            return None;
        }
        ticks += ctx.clear_cost(q);
        if ticks >= INF {
            return None;
        }
        breaks.push(q);
    }
    if down {
        ticks += cost::fall_ticks(1.);
    }
    Some(Move {
        from,
        to,
        breaks,
        place: None,
        sprint: false,
        cost: ticks,
        kind: if down {
            MoveKind::Descend
        } else {
            MoveKind::Traverse
        },
    })
}

pub(in crate::brain) fn retain(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    base(w, m.from.down())
        && !(m.breaks.contains(&s.feet().down()) && base(w, s.feet().down()))
        && edge(s, &ctx, m.from, m.to)
            .is_some_and(|now| now.breaks.iter().all(|p| m.breaks.contains(p)))
}

pub(in crate::brain) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
    avoid: &[BlockPos],
    depth: i32,
) -> Option<Vec<Move>> {
    let f = s.feet();
    if f.y <= depth.max(w.min_y() + 6)
        || !s.integrated
        || !s.in_world
        || s.dead
        || s.screen_open
        || s.menu.is_some()
        || s.creative
        || s.gliding
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.vehicle.is_some()
        || s.food < 12
        || s.health < 12.
        || !base(w, f.down())
        // A nearby mob behind solid rock is common on cave roofs.
        // Test exposure at the start and after every proposed opening.
        || cave_exposure(s, w, f)
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || [f, f.up()]
            .into_iter()
            .any(|p| w.block(p).is_none_or(|b| !b.is_air()))
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 100.
        })
        || !s.inventory.iter().take(36).flatten().any(|it| {
            it.count > 0
                && matches!(
                    it.short(),
                    "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe"
                )
                && it.durability_left().is_some_and(|n| n >= 24)
        })
    {
        return None;
    }
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    let mut queue = BinaryHeap::from([Reverse((0u32, 0usize, f))]);
    let mut paths: Vec<Vec<Move>> = vec![vec![]];
    let mut seen = HashSet::new();
    let mut best: Option<(u32, Vec<Move>)> = None;
    // Eight columns mean at most seventeen cuts. A route may turn on
    // the shelf but cannot descend through the floor of its own approach.
    while let Some(Reverse((ticks, index, at))) = queue.pop() {
        if seen.len() >= 64 || best.as_ref().is_some_and(|(score, _)| *score <= ticks) {
            break;
        }
        if !seen.insert(at) {
            continue;
        }
        for (dx, dz) in AXES {
            let q = at.offset(dx, 0, dz);
            if seen.contains(&q)
                || avoid.contains(&q)
                || recent.contains(&q)
                || return_riser(w, at, dx, dz, recent)
                || return_hall(w, at, dx, dz, recent)
            {
                continue;
            }
            if recent.iter().all(|p| *p == f || p.dist_sqr(q.down()) > 4)
                && let Some(m) = edge(s, &ctx, at, q.down())
            {
                let score = ticks + m.cost.ceil() as u32;
                if best.as_ref().is_none_or(|(old, _)| score < *old) {
                    let mut path = paths[index].clone();
                    path.push(m);
                    best = Some((score, path));
                }
            }
            if paths[index].len() < 7
                && let Some(m) = edge(s, &ctx, at, q)
            {
                let mut path = paths[index].clone();
                queue.push(Reverse((ticks + m.cost.ceil() as u32, paths.len(), q)));
                path.push(m);
                paths.push(path);
            }
        }
    }
    best.map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn ledge() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 84., 0.5));
        sim.give(0, "iron_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        sim.world.set(s.feet().down(), "stone");
        (s, sim.world)
    }

    fn corridor(w: &mut GridWorld, p: BlockPos) {
        for q in [p.down(), p, p.up(), p.up().up()] {
            w.set(q, "stone");
        }
    }

    #[test]
    fn shelf_turn_preserves_every_support_and_rechecks_changed_terrain() {
        for (x, z) in AXES {
            let (s, mut w) = ledge();
            let f = s.feet();
            let points: Vec<_> = (1..=4)
                .map(|i| f.offset(i * x, 0, i * z))
                .chain((1..=3).map(|j| f.offset(4 * x - j * z, 0, 4 * z + j * x)))
                .collect();
            for &q in &points {
                corridor(&mut w, q);
            }
            let end = points.last().unwrap().down();
            assert!(route(&s, &w, &[f], &[], -52).is_none());
            w.set(end.down(), "stone");
            let moves = route(&s, &w, &[f], &[], -52).unwrap();
            assert_eq!(moves.len(), points.len());
            assert_eq!(moves.last().unwrap().to, end);
            let mut traversed = vec![f.down()];
            for m in &moves {
                assert!(retain(&s, &w, m));
                assert!(m.place.is_none() && !m.sprint);
                assert!(m.breaks.iter().all(|q| !traversed.contains(q)));
                traversed.push(m.to.down());
            }
            assert!(route(&s, &w, &[f, points[3]], &[], -52).is_none());
            for (cell, id) in [
                (points[2].down(), "air"),
                (points[2].up(), "gravel"),
                (points[2].offset(-z, 0, x), "water"),
                (points[2], "chest"),
                (points[2], "lava"),
            ] {
                let mut bad = w.clone();
                bad.set(cell, id);
                assert!(!retain(&s, &bad, &moves[2]), "{cell:?} {id}");
                assert!(route(&s, &bad, &[f], &[], -52).is_none(), "{cell:?} {id}");
            }
            w.set(end.down(), "air");
            assert!(!retain(&s, &w, moves.last().unwrap()));
        }
    }

    #[test]
    fn a_sealed_creeper_does_not_strand_the_miner_but_an_opening_cancels_the_cut() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=6 {
            corridor(&mut w, f.offset(i, 0, 0));
        }
        w.set(f.offset(6, -2, 0), "stone");
        for i in -2..=8 {
            for y in 0..=3 {
                w.set(f.offset(i, y, 1), "stone");
            }
        }
        s.entities.push(crate::snapshot::EntityInfo {
            alive: true,
            hostile: true,
            kind: "creeper".into(),
            height: 1.7,
            pos: f.offset(3, 0, 4).bottom_center(),
            ..Default::default()
        });
        let moves = route(&s, &w, &[f], &[], -52).unwrap();
        assert!(retain(&s, &w, &moves[2]));
        for y in 0..=2 {
            w.set(f.offset(3, y, 1), "air");
        }
        assert!(!retain(&s, &w, &moves[2]));
        assert!(route(&s, &w, &[f], &[], -52).is_none());
    }

    #[test]
    fn shelf_ranking_prefers_real_travel_cost_and_rejects_unsafe_departures() {
        let (mut s, mut w) = ledge();
        let f = s.feet();
        for i in 1..=4 {
            corridor(&mut w, f.offset(i, 0, 0));
        }
        for i in 1..=6 {
            w.set(f.offset(0, -1, i), "stone");
        }
        for (x, z) in [(4, 0), (0, 6)] {
            w.set(f.offset(x, -2, z), "stone");
        }
        let plan = |s: &Snapshot, avoid: &[BlockPos]| route(s, &w, &[f], avoid, -52);
        let open = f.offset(0, 0, 1);
        assert_eq!(plan(&s, &[]).unwrap()[0].to, open);
        let cut = f.offset(1, 0, 0);
        assert_eq!(plan(&s, &[open]).unwrap()[0].to, cut);
        assert!(plan(&s, &[open, cut]).is_none());
        s.hurt_time = 2;
        assert!(plan(&s, &[]).is_none());
        s.hurt_time = 0;
        s.inventory[0] = None;
        assert!(plan(&s, &[]).is_none());
    }
}
