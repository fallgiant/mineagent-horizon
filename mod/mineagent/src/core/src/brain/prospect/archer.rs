//! A dry open stair can land inside the five-block retreat radius of
//! a shooter in another chamber. Step sideways first, then descend on
//! the far side. Prove the wall with all planned cuts removed.
use super::*;
use crate::{
    blocks::{BlockInfo, Fluid},
    path::{Move, MoveKind},
    snapshot::EntityInfo,
};

fn shooter(e: &EntityInfo) -> bool {
    e.alive
        && e.hostile
        && !e.is_player
        && matches!(
            e.short_kind(),
            "skeleton" | "stray" | "bogged" | "parched" | "pillager"
        )
}

pub(in crate::brain) fn unsafe_landing(s: &Snapshot, to: BlockPos) -> bool {
    s.entities
        .iter()
        .any(|e| shooter(e) && e.pos.distance_sqr(to.bottom_center()) < 25.)
}

fn solid(b: &BlockInfo) -> bool {
    b.full()
        && !b.passable()
        && b.standable()
        && !b.falls
        && !b.dangerous
        && !b.unsafe_floor
        && b.fluid == Fluid::None
}

fn rock(b: &BlockInfo) -> bool {
    solid(b)
        && !b.avoid_break
        && b.breakable()
        && matches!(
            b.id.as_str(),
            "stone" | "diorite" | "andesite" | "granite" | "deepslate" | "tuff" | "dirt"
        )
}

fn fit(s: &Snapshot) -> bool {
    s.integrated
        && s.pos.is_finite()
        && s.in_world
        && !s.dead
        && !s.creative
        && !s.gliding
        && s.vehicle.is_none()
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.screen_open
        && s.menu.is_none()
        && s.health >= 14.
        && s.food >= 12
        && s.damage_taken == 0.
        && s.hurt_time == 0
        && s.dimension.trim_start_matches("minecraft:") == "overworld"
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && s.inventory.iter().take(36).flatten().any(|i| {
            i.count > 0
                && matches!(
                    i.short(),
                    "stone_pickaxe"
                        | "copper_pickaxe"
                        | "iron_pickaxe"
                        | "diamond_pickaxe"
                        | "netherite_pickaxe"
                )
                && i.durability_left().is_some_and(|n| n >= 10)
        })
}

// Unknown terrain and the blocks earmarked for removal cannot supply cover.
// Sample more than just the center ray so a grazing corner is insufficient.
fn shielded(w: &dyn BlockView, cuts: &[BlockPos], from: Vec3, to: Vec3) -> bool {
    let delta = to.sub(from);
    let n = (delta.length() * 6.).ceil() as i32;
    (1..n).any(|i| {
        let sample = from.add(delta.scale(i as f64 / n as f64));
        let p = sample.block();
        let offset = sample.sub(p.center());
        offset.x.abs().max(offset.y.abs()).max(offset.z.abs()) < 0.45
            && !cuts.contains(&p)
            && w.block(p).is_some_and(|b| solid(&b))
    })
}

pub(in crate::brain) fn retain(s: &Snapshot, w: &dyn BlockView, moves: &[Move]) -> bool {
    let [side, down] = moves else { return false };
    let (start, p, q) = (side.from, side.to, down.to);
    if !fit(s)
        || side.kind != MoveKind::Traverse
        || down.kind != MoveKind::Descend
        || down.from != p
        || p.y != start.y
        || start.dist_sqr(p) != 1
        || q.y != p.y - 1
        || q.dist_sqr(p) != 2
        || q == start.down()
        || moves.iter().any(|m| m.place.is_some() || m.sprint)
        || ![start, p, q]
            .into_iter()
            .all(|at| w.block(at.down()).is_some_and(|b| solid(&b)))
    {
        return false;
    }
    let cuts = [p, p.up(), q, q.up(), q.up().up()];
    let cost = |b: &BlockInfo| rock(b).then(|| inventory::best_break_ticks(s, b)).flatten();
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    if side.breaks.iter().any(|a| !cuts[..2].contains(a))
        || down.breaks.iter().any(|a| !cuts[2..].contains(a))
        || !cuts.iter().enumerate().all(|(i, &a)| {
            dry_sides(w, a)
                && w.block(a.up())
                    .is_some_and(|b| !b.falls && b.fluid == Fluid::None)
                && w.block(a).is_some_and(|b| {
                    b.is_air()
                        || moves[usize::from(i >= 2)].breaks.contains(&a)
                            && rock(&b)
                            && ctx.clear_cost(a) < INF
                })
        })
    {
        return false;
    }
    for e in &s.entities {
        if e.is_player || e.short_kind() == "player" {
            return false;
        }
        if !e.alive || !(e.hostile || e.fuse_lit || e.targeting_me) {
            continue;
        }
        if !e.pos.is_finite() {
            return false;
        }
        if [start, p, q]
            .into_iter()
            .all(|a| a.bottom_center().distance_sqr(e.pos) > 17. * 17.)
        {
            continue;
        }
        if !shooter(e)
            || e.targeting_me
            || e.fuse_lit
            || s.attacker == Some(e.id)
            || e.using_item == Some(true)
            || !(1.0..=3.).contains(&e.height)
            || e.pos.distance_sqr(s.pos) < 25.
            || [p, q]
                .into_iter()
                .any(|a| e.pos.distance_sqr(a.bottom_center()) < 5.5 * 5.5)
        {
            return false;
        }
        for eye in [
            s.eye(),
            start.bottom_center().add(Vec3::new(0., 1.62, 0.)),
            p.bottom_center().add(Vec3::new(0., 1.62, 0.)),
            q.bottom_center().add(Vec3::new(0., 1.62, 0.)),
        ] {
            if !shielded(w, &cuts, eye, e.eye())
                || !shielded(w, &cuts, eye, e.pos.add(Vec3::new(0., e.height * 0.4, 0.)))
            {
                return false;
            }
        }
    }
    true
}

pub(in crate::brain) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
) -> Option<Vec<Move>> {
    let start = s.feet();
    if !s.on_ground
        || !(19..120).contains(&start.y)
        || !s.entities.iter().any(shooter)
        || !fit(s)
        || !AXES.into_iter().any(|(x, z)| {
            let low = start.offset(x, -1, z);
            unsafe_landing(s, low)
                && footing(w, low.down())
                && [low, low.up(), low.up().up()]
                    .into_iter()
                    .all(|q| w.block(q).is_some_and(|b| b.is_air()))
        })
    {
        return None;
    }
    let cost = |b: &BlockInfo| rock(b).then(|| inventory::best_break_ticks(s, b)).flatten();
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut options = vec![];
    ctx.neighbours(start, &mut options);
    for side in options.into_iter().filter(|m| m.kind == MoveKind::Traverse) {
        if return_riser(w, start, side.to.x - start.x, side.to.z - start.z, recent)
            || recent.contains(&side.to)
        {
            continue;
        }
        let mut turns = vec![];
        ctx.neighbours(side.to, &mut turns);
        for down in turns.into_iter().filter(|m| m.kind == MoveKind::Descend) {
            if recent
                .iter()
                .any(|&a| a != start && a.dist_sqr(down.to) <= 4)
                || down.to == start.down()
            {
                continue;
            }
            let moves = [side.clone(), down];
            if retain(s, w, &moves) {
                return Some(moves.into());
            }
        }
    }
    None
}
