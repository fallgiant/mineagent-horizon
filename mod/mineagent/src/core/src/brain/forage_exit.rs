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
    // Three-cell egresses also loop on mixed grass and sand during an
    // ordinary food or wood search. Share the bank's finite widening
    // policy while preserving the short first attempt.
    bank_route(s, w, span, recent)
}

// The 32-cell escape on flat ground can terminate only three blocks
// away. After several such returns, look past the old shoulders before
// accepting another short leg. Keep the same bidirectional movement proof.
pub(super) fn bank_route(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
) -> Option<Vec<Move>> {
    let repeated = recent
        .iter()
        .filter(|&&(p, t)| {
            s.tick >= t
                && s.tick - t < 600
                && p.y.abs_diff(s.feet().y) <= 4
                && horizontal_dist_sqr(p, s.feet()) <= 100
        })
        .take(3)
        .count()
        == 3;
    search(s, w, span, recent, false, repeated, None)
}

// A one-block lip often leads onto a broad sand shelf *two* lower.
// A failed distant path already establishes the need for a local exit.
// Don't require three additional returns before permitting the second
// dry step. Keep the same reversible treads, novelty and search bound.
pub(super) fn sand_shelf(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
) -> Option<Vec<Move>> {
    if !s.integrated
        || s.creative
        || s.vehicle_id.is_some()
        || s.using_item
        || s.health < 10.
        || !quiet_bank(s)
        || !w.block(s.feet().down()).is_some_and(|b| {
            matches!(
                b.id.as_str(),
                "sand" | "red_sand" | "sandstone" | "red_sandstone"
            )
        })
    {
        return None;
    }
    search(s, w, span, recent, false, true, None)
}

// Keep longer memory only for observed empty timber surveys. The short
// surface history also includes proposed goals and expires in 30 seconds,
// enough to forget the far side of a small ridge while crossing it.
#[derive(Default)]
pub(super) struct Timber {
    pub(super) empty: VecDeque<(BlockPos, u64)>,
}

const TIMBER_TICKS: u64 = 2400;
impl Timber {
    pub(super) fn clustered(&mut self, s: &Snapshot, p: BlockPos) -> bool {
        self.empty
            .retain(|&(q, t)| s.tick >= t && s.tick - t < TIMBER_TICKS && p != q);
        if self.empty.len() >= 32 {
            self.empty.pop_front();
        }
        self.empty.push_back((p, s.tick));
        // A normal sequence of long strides needs no extra local search.
        self.empty
            .iter()
            .filter(|&&(q, _)| q.y.abs_diff(p.y) <= 5 && horizontal_dist_sqr(q, p) <= 144)
            .take(4)
            .count()
            == 4
    }

    // Only the previous actual empty survey can define our incoming
    // direction, not a proposed destination or a remote old expedition.
    pub(super) fn short_arrival(&self, p: BlockPos) -> Option<BlockPos> {
        let mut iter = self.empty.iter().rev();
        if iter.next()?.0 != p {
            return None;
        }
        let prior = iter.next()?.0;
        ((5..=81).contains(&horizontal_dist_sqr(p, prior)) && p.y.abs_diff(prior.y) <= 3)
            .then_some(prior)
    }

    pub(super) fn outlet(
        &self, s: &Snapshot, w: &dyn BlockView, span: f64, incoming: Option<BlockPos>,
    ) -> Option<Vec<Move>> {
        if !s.integrated
            || s.creative
            || s.vehicle_id.is_some()
            || s.health < 10.
            || s.hurt_time != 0
            || s.damage_taken > 0.
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        {
            return None;
        }
        // Before a cluster has formed, a failed long-range search on the
        // first lower tread used to send us right back up the hillside.
        search(s, w, span, &self.empty, true, true, incoming)
    }
}

// The ordinary bearing search can reject every distant survey waypoint on
// a ridge. Take a short, reversible route on loaded ground, preferring
// lower terrain in the highlands. Never infer that a nearby mob is sealed.
pub(super) fn ridge_route(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
) -> Option<Vec<Move>> {
    if s.creative
        || s.vehicle_id.is_some()
        || s.health < 10.
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
    {
        return None;
    }
    search(s, w, span, recent, true, false, None)
}

// The mixed grass/sand perimeter at a beach needs the same load proof
// for each shoulder as for the cell underfoot. Keep the stricter ridge
// rules when retreating, near a threat or high on the mountain.
fn quiet_bank(s: &Snapshot) -> bool {
    s.feet().y < 96
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && !s.on_fire
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) < 144.)
        })
}

pub(super) fn retain_timber_step(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    let sand = quiet_bank(s);
    let reverse = match m.kind {
        Traverse => Traverse,
        Ascend => Descend,
        Descend => Ascend,
        _ => return false,
    };
    m.breaks.is_empty()
        && m.place.is_none()
        && wood_tread(w, m.from, sand)
        && wood_tread(w, m.to, sand)
        && return_path::surface_step(s, w, m.from, m.to, m.kind).is_some()
        && return_path::surface_step(s, w, m.to, m.from, reverse).is_some()
}

fn wood_tread(w: &dyn BlockView, p: BlockPos, sand: bool) -> bool {
    // The coarse classifier reports every snow depth as passable.
    if w.block(p).is_some_and(|b| b.id == "snow")
        && !matches!(
            w.state_string(p).as_deref(),
            Some("minecraft:snow[layers=1]" | "snow[layers=1]")
        )
    {
        return false;
    }
    // Avoid sliding and keep the approach at least a shoulder away from
    // powder snow or an open crevasse. Side floors can be one step down.
    let firm = |q| {
        w.block(q).is_some_and(|b| {
            b.standable()
                && b.full()
                && (!b.falls
                    || sand
                        && matches!(b.id.as_str(), "sand" | "red_sand")
                        && crate::forage::supported(w, q))
                && b.fluid == crate::blocks::Fluid::None
                && !b.id.ends_with("_leaves")
                && !matches!(
                    b.id.as_str(),
                    "ice" | "packed_ice" | "blue_ice" | "frosted_ice"
                )
        })
    };
    // A gravel shoulder beside stone is not a walking surface. Verify
    // the whole shoulder column, never step onto it or dig below it.
    let shoulder = |q: BlockPos| {
        if !sand
            || !w.block(p.down()).is_some_and(|b| !b.falls)
            || !w.block(q).is_some_and(|b| b.id == "gravel")
        {
            return false;
        }
        for depth in 1..=4 {
            let below = q.offset(0, -depth, 0);
            let Some(b) = w.block(below) else {
                return false;
            };
            if b.id != "gravel" {
                return !b.falls && firm(below);
            }
        }
        false
    };
    firm(p.down())
        && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(x, z)| {
            let q = p.offset(x, -1, z);
            firm(q)
                || shoulder(q)
                || w.block(q)
                    .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None)
                    && firm(q.down())
        })
}

pub(super) fn away_from(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
    floor: BlockPos,
) -> Option<Vec<Move>> {
    search(s, w, span, recent, false, true, Some(floor))
}

// A mountain cave may have more than seven blocks of clearance. Avoid
// planning a blind timber survey into its interior when leaving open ground
// on foot without a pick. Keep witnessed trees and actual cave exits usable.
pub(super) fn tall_roof(w: &dyn BlockView, p: BlockPos) -> bool {
    (8..=22).any(|dy| {
        w.block(p.offset(0, dy, 0)).is_some_and(|b| super::soil_or_rock(&b.id)
            || matches!(b.id.as_str(), "sandstone" | "red_sandstone" | "dripstone_block"))
    })
}

pub(super) fn preserve_open(s: &Snapshot, w: &dyn BlockView, start: BlockPos) -> bool {
    s.integrated && !s.creative
        && !s.inventory.iter().take(36).flatten().any(|i| i.count > 0 && i.short().ends_with("_pickaxe"))
        && !buried(w, start) && !tall_roof(w, start)
}

fn search(
    s: &Snapshot,
    w: &dyn BlockView,
    span: f64,
    recent: &VecDeque<(BlockPos, u64)>,
    wood: bool,
    widen: bool,
    avoid: Option<BlockPos>,
) -> Option<Vec<Move>> {
    let start = crate::forage::survey_feet(s,w);
    let descending = wood && (start.y >= 96 || widen && start.y >= 72);
    let memory = if wood && widen { TIMBER_TICKS } else { 600 };
    let sand = wood && quiet_bank(s);
    let dry = |p: BlockPos| {
        return_path::surface_safe(s, w, p)
            && w.block(p.down())
                .is_some_and(|b| !b.id.ends_with("_leaves"))
            && !s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && (e.pos.distance_sqr(p.center()) < 64.
                        || wood
                            && e.pos.distance_sqr(p.center()) < 144.
                            && e.pos.distance_sqr(p.center()) < e.pos.distance_sqr(start.center()))
            })
            && (!wood || wood_tread(w, p, sand))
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
    let stay_open = wood && preserve_open(s, w, start);
    let limit = span.clamp(2., if widen { 9. } else { 6. }) as usize;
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
                if to.y
                    < start.y
                        - (if descending {
                            5
                        } else if widen {
                            3
                        } else {
                            1
                        })
                    || to.y > start.y + 3
                    || seen.contains(&to)
                    || !dry(to)
                {
                    continue;
                }
                let Some(m) = return_path::surface_step(s, w, from, to, kind) else {
                    continue;
                };
                if return_path::surface_step(s, w, to, from, back).is_none() {
                    continue;
                }
                seen.insert(to);
                let mut leg = path.clone();
                leg.push(m);
                let distance = horizontal_dist_sqr(start, to);
                // Require a genuinely new stance, open overhead for the next
                // climb. Do not bounce back to a recently failed shoulder.
                if distance >= 4
                    && avoid.is_none_or(|p| horizontal_dist_sqr(p,to)>horizontal_dist_sqr(p,start))
                    && !buried(w, to)
                    && w.block(to.up().up())
                        .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None)
                    && !recent.iter().any(|&(p, t)| {
                        s.tick >= t && s.tick - t < memory && horizontal_dist_sqr(p, to) <= 4
                    })
                {
                    let height = i64::from(to.y - start.y);
                    let vertical = if descending { -6 * height } else { 4 * height };
                    let novelty = if widen {
                        recent
                            .iter()
                            .filter(|&&(_, t)| s.tick >= t && s.tick - t < memory)
                            .map(|&(p, _)| horizontal_dist_sqr(p, to).min(64))
                            .min()
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    let clearance = avoid.map_or(0, |p| horizontal_dist_sqr(p,to));
                    let rank = distance + novelty + vertical + clearance - leg.len() as i64;
                    if best.as_ref().is_none_or(|(old, _)| rank > *old)
                        && (!stay_open || !tall_roof(w, to))
                    {
                        best = Some((rank, leg.clone()));
                    }
                }
                if seen.len()
                    >= (if widen {
                        128
                    } else if wood {
                        64
                    } else {
                        32
                    })
                {
                    break 'search;
                }
                queue.push_back((to, leg));
                break;
            }
        }
    }
    best.map(|(_, moves)| moves)
}

// A stranded forager can have open sky but no dry step at all. Cut
// one grass cap above the waterline only for a complete escape along
// solid ground. A visible melee mob behind the bank may keep sight of
// the first landing. Every step must lead away, beyond its danger zone.
const DIRECTIONS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn away_from_melee(s: &Snapshot, from: BlockPos, to: BlockPos, end: bool) -> bool {
    s.entities.iter().all(|e| {
        if e.is_player || e.short_kind() == "player" || e.fuse_lit {
            return false;
        }
        if !e.alive || !(e.hostile || e.targeting_me) {
            return true;
        }
        let start = e.pos.distance_sqr(from.center());
        let next = e.pos.distance_sqr(to.center());
        if start.min(next) > 18. * 18. && e.pos.is_finite() {
            return true;
        }
        if start.min(next) >= 12. * 12. && e.short_kind() == "creeper" {
            return true;
        }
        matches!(e.short_kind(), "zombie" | "husk")
            && e.height >= 1.7
            && e.pos.is_finite()
            && e.vel.is_finite()
            && e.pos.distance_sqr(s.pos) >= 25.
            && start >= 25.
            // A waterborne pursuer bobs vertically. Require increasing
            // horizontal separation even on a one-block dip in the bank.
            && e.pos.sub(to.center()).horizontal_length()
                > e.pos.sub(from.center()).horizontal_length()
            && (!end || next >= 64.)
    })
}

pub(super) fn retain_bank_escape(s: &Snapshot, w: &dyn BlockView, moves: &[Move]) -> bool {
    use crate::blocks::Fluid;
    let [first, second, last] = moves else {
        return false;
    };
    let f = first.from;
    let lip = first.to;
    let dry = |p| {
        w.block(p).is_some_and(|b| {
            b.fluid == Fluid::None && !b.dangerous && !b.unsafe_floor && !b.falls && !b.climbable
        })
    };
    let air = |p| dry(p) && w.block(p).is_some_and(|b| b.is_air());
    let ground = |p| {
        dry(p)
            && w.block(p).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && matches!(
                        b.id.as_str(),
                        "grass_block" | "dirt" | "stone" | "coarse_dirt" | "podzol"
                    )
            })
    };
    if !s.in_world
        || !s.integrated
        || s.creative
        || s.dead
        || !s.pos.is_finite()
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || !s.health.is_finite()
        || s.health < 6.
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.on_fire
        || s.in_water
        || s.in_lava
        || s.eye_in_water
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.screen_open
        || s.menu.is_some()
        || s.using_item
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || f.y < 48
        || first.kind != Ascend
        || lip.y != f.y + 1
        || f.dist_sqr(lip) != 2
        || !(first.breaks.as_slice() == [lip] || first.breaks.is_empty() && air(lip))
        || second.from != lip
        || last.from != second.to
        || ![f, f.up(), f.up().up(), lip.up(), lip.up().up()]
            .into_iter()
            .all(air)
        || !ground(f.down())
        || !ground(lip.down())
        || !w.block(lip).is_some_and(|b| {
            b.is_air()
                || matches!(b.id.as_str(), "dirt" | "grass_block")
                    && b.breakable()
                    && !b.avoid_break
                    && dry(lip)
        })
        || !DIRECTIONS
            .iter()
            .all(|&(x, z)| dry(lip.offset(x, 0, z)) && dry(lip.offset(x, 1, z)))
        || !DIRECTIONS
            .iter()
            .any(|&(x, z)| w.block(f.offset(x, -1, z)).is_some_and(|b| b.is_water()))
        || moves.iter().any(|m| m.place.is_some() || m.sprint)
        || !away_from_melee(s, f, lip, false)
    {
        return false;
    }
    if last.to.y != lip.y
        || !matches!(
            (second.kind, last.kind, second.to.y - lip.y),
            (Traverse, Traverse, 0) | (Descend, Ascend, -1)
        )
    {
        return false;
    }
    [second, last].into_iter().all(|m| {
        m.breaks.is_empty()
            && horizontal_dist_sqr(m.from, m.to) == 1
            && horizontal_dist_sqr(m.to, f) > horizontal_dist_sqr(m.from, f)
            && ground(m.to.down())
            && return_path::surface_step(s, w, m.from, m.to, m.kind).is_some()
            && away_from_melee(s, m.from, m.to, m.to == last.to)
    })
}

pub(super) fn bank_escape(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    use crate::path::cost;
    let f = s.feet();
    if !s.on_ground
        || !s.entities.iter().any(|e| {
            e.hostile
                && e.alive
                && matches!(e.short_kind(), "zombie" | "husk")
                && e.pos.distance_sqr(s.pos) < 64.
        })
    {
        return None;
    }
    let step = |from, to| Move {
        from,
        to,
        kind: Traverse,
        cost: cost::WALK_ONE_BLOCK,
        breaks: vec![],
        place: None,
        sprint: false,
    };
    for (x, z) in DIRECTIONS {
        let lip = f.offset(x, 1, z);
        let Some(b) = w.block(lip) else {
            continue;
        };
        if !away_from_melee(s, f, lip, false) {
            continue;
        }
        // If interrupted immediately after the break, the exposed
        // landing is still a valid escape without any further edits.
        let mut first = Move {
            kind: Ascend,
            cost: cost::WALK_ONE_BLOCK + cost::jump_one_block(),
            ..step(f, lip)
        };
        if !b.is_air() {
            if !matches!(b.id.as_str(), "grass_block" | "dirt")
                || !crate::interact::exposed_hit(w, s.eye(), lip)
                    .is_some_and(|h| s.eye().distance(h) <= s.block_reach)
            {
                continue;
            }
            first.cost += crate::inventory::best_break_ticks(s, &b)?;
            first.breaks.push(lip);
        }
        for (dx, dz) in DIRECTIONS {
            for (dy, down, up) in [(0, Traverse, Traverse), (-1, Descend, Ascend)] {
                let mid = lip.offset(dx, dy, dz);
                if horizontal_dist_sqr(mid, f) <= 1 {
                    continue;
                }
                let Some(second) = return_path::surface_step(s, w, lip, mid, down) else {
                    continue;
                };
                for (a, b) in DIRECTIONS {
                    let end = mid.offset(a, -dy, b);
                    if horizontal_dist_sqr(end, f) <= horizontal_dist_sqr(mid, f) {
                        continue;
                    }
                    let Some(last) = return_path::surface_step(s, w, mid, end, up) else {
                        continue;
                    };
                    let moves = [first.clone(), second.clone(), last];
                    if retain_bank_escape(s, w, &moves) {
                        return Some(moves.into());
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    #[test]
    fn wet_bank_opens_one_soil_cap_away_from_the_visible_pursuer() {
        for (x, z) in DIRECTIONS {
            let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let mut s = sim.snapshot();
            s.integrated = true;
            s.block_reach = 4.5;
            s.health = 7.82;
            s.food = 7;
            let f = s.feet();
            let at = |r, y, t| f.offset(r * x + t * z, y, r * z - t * x);
            let mut w = sim.world;
            // S44 dry toe and water on two sides, two high on both others.
            w.set(f.down(), "grass_block");
            w.set(at(-1, -1, 0), "water");
            w.set(at(0, -1, 1), "water");
            for (r, t) in [(1, 0), (0, -1)] {
                w.set(at(r, 0, t), "dirt");
                w.set(at(r, 1, t), "grass_block");
            }
            w.set(at(1, -1, 1), "grass_block");
            w.set(at(1, -1, 2), "water");
            w.set(at(2, -1, 2), "water");
            w.set(at(2, 0, 1), "grass_block");
            for y in 0..4 {
                w.set(at(2, y, 0), "stone");
            }
            s.entities.push(EntityInfo {
                alive: true,
                hostile: true,
                height: 1.95,
                kind: "minecraft:zombie".into(),
                pos: at(-6, -1, -1).center(),
                ..Default::default()
            });
            assert!(route(&s, &w, 12., &VecDeque::new()).is_none());
            let relative = |r: f64, y: f64, t: f64| {
                f.bottom_center().add(Vec3::new(
                    r * x as f64 + t * z as f64,
                    y,
                    r * z as f64 - t * x as f64,
                ))
            };
            s.pos = relative(-0.3874, 0., 0.3336);
            s.entities[0].pos = relative(-5.776, -1.77, -1.193);
            let moves = bank_escape(&s, &w).expect("dry runout");
            assert_eq!(moves[1].to, at(1, 0, 1));
            assert_eq!(moves[2].kind, Ascend);
            s.entities[0].pos = relative(-5.776, -0.44, -1.193);
            assert!(retain_bank_escape(&s, &w, &moves));
            let mut level = w.clone();
            level.set(at(1, 0, 1), "grass_block");
            assert_eq!(bank_escape(&s, &level).unwrap()[1].kind, Traverse);
            assert_eq!(moves[0].breaks, vec![at(1, 1, 0)]);
            assert_eq!(moves[2].to, at(2, 1, 1));
            for (q, id) in [
                (f.down(), "sand"),
                (at(1, 1, 0), "furnace"),
                (at(1, 2, 0), "gravel"),
                (at(1, 1, -1), "water"),
                (at(1, -1, 1), "water"),
                (at(1, 2, 1), "stone"),
                (at(2, 0, 1), "magma_block"),
            ] {
                let mut bad = w.clone();
                bad.set(q, id);
                assert!(!retain_bank_escape(&s, &bad, &moves), "{q:?} {id}");
                assert!(bank_escape(&s, &bad).is_none(), "{q:?} {id}");
            }
            for kind in ["skeleton", "creeper", "drowned"] {
                let mut bad = s.clone();
                bad.entities[0].kind = kind.into();
                assert!(bank_escape(&bad, &w).is_none());
            }
            w.set(at(1, 1, 0), "air");
            assert!(
                bank_escape(&s, &w)
                    .unwrap()
                    .iter()
                    .all(|m| m.breaks.is_empty())
            );
            for m in &moves {
                assert!(retain_bank_escape(&s, &w, &moves));
                s.pos = m.to.bottom_center();
                assert!(return_path::surface_safe(&s, &w, m.to));
            }
            s.entities[0].pos = s.pos;
            assert!(!retain_bank_escape(&s, &w, &moves));
        }
    }

    #[test]
    fn stocked_hunger_without_reserve_uses_a_longer_route_only_after_a_miss() {
        let w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.food = 20;
        let mut f = crate::forage::Forage::default();
        f.allow_kitchen = true;
        assert!(f.next(&s, &w).is_none());
        assert!(
            f.food_walk(&s, &w, 16., false, return_path::surface_step)
                .is_none()
        );
        let leg = f
            .food_walk(&s, &w, 16., true, return_path::surface_step)
            .unwrap();
        assert!((7..=14).contains(&leg.len()));
        assert!(leg.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
        s.tick += 1;
        assert!(
            f.food_walk(&s, &w, 16., true, return_path::surface_step)
                .is_none()
        );
    }

    #[test]
    fn resume_shore_reaches_the_lower_dry_shelf_on_the_first_try() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut w = GridWorld::flat();
            w.ground = 58;
            let p = BlockPos::new(0, 65, 0);
            let at = |n, h, side| p.offset(n * x - side * z, h, n * z + side * x);
            // The S35 shoulder falls one step, then another to sea level.
            // Adjacent water at y62 cannot support the return.
            for n in -1..=10 {
                for side in -1..=1 {
                    let floor = if n < 0 { 0 } else { -n.min(2) };
                    w.set(at(n, floor - 4, side), "sandstone");
                    for h in floor - 3..floor {
                        w.set(at(n, h, side), if side == 0 { "sand" } else { "water" });
                    }
                }
            }
            let mut s = Sim::new(w.clone(), p.bottom_center()).snapshot();
            s.integrated = true;
            let history = VecDeque::new();
            assert!(route(&s, &w, 16., &history).is_none());
            let path = sand_shelf(&s, &w, 16., &history).unwrap();
            assert!(path.len() >= 5 && path.len() <= 9);
            assert_eq!(path.last().unwrap().to.y, 63);
            for m in &path {
                assert!(m.place.is_none() && m.breaks.is_empty() && !m.sprint);
                let reverse = if m.kind == Descend { Ascend } else { Traverse };
                assert!(return_path::surface_step(&s, &w, m.to, m.from, reverse).is_some());
            }
            for id in ["air", "water", "lava"] {
                let mut blocked = w.clone();
                blocked.set(at(1, -5, 0), id);
                assert!(sand_shelf(&s, &blocked, 16., &history).is_none());
            }
        }
    }

    #[test]
    fn repeated_foraging_walks_leave_the_nearby_patch_only_after_real_returns() {
        let w = GridWorld::flat();
        let start = BlockPos::new(0, 64, 0);
        let mut s = Sim::new(w.clone(), start.bottom_center()).snapshot();
        s.tick = 1000;
        for delta in [0, 600] {
            let recent = [
                (start, 1000),
                (start.offset(3, 0, 0), 1000),
                (start.offset(-3, 0, 0), 1000 - delta),
            ]
            .into();
            let walk = route(&s, &w, 16., &recent).unwrap();
            let end = walk.last().unwrap().to;
            assert_eq!(horizontal_dist_sqr(start, end) >= 25, delta == 0);
            assert!(
                walk.iter()
                    .all(|m| m.breaks.is_empty() && m.place.is_none() && !m.sprint)
            );
        }
    }

    #[test]
    fn repeated_bank_walks_escape_the_previous_cluster() {
        let w = GridWorld::flat();
        let start = BlockPos::new(0, 64, 0);
        let s = Sim::new(w.clone(), start.bottom_center()).snapshot();
        let recent = [
            (start, s.tick),
            (start.offset(3, 0, 0), s.tick),
            (start.offset(-3, 0, 0), s.tick),
        ]
        .into();
        let moves = bank_route(&s, &w, 16., &recent).unwrap();
        let last = moves.last().unwrap().to;
        assert!(
            recent
                .iter()
                .all(|&(p, _)| horizontal_dist_sqr(p, last) >= 25)
        );
        assert!(
            moves.len() <= 9
                && moves
                    .iter()
                    .all(|m| m.place.is_none() && m.breaks.is_empty())
        );
        let mut water = w.clone();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            water.set(start.offset(x, -1, z), "water");
        }
        assert!(bank_route(&s, &water, 16., &recent).is_none());
    }

    #[test]
    fn littered_beach_exits_on_supported_sand_but_not_a_suspended_cap() {
        // Series 21. Five layers at the leaf litter start, sandstone
        // underneath, low oak canopy behind and an open dry shore ahead.
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut w = GridWorld::flat();
            let start = BlockPos::new(0, 64, 0);
            let at = |x, y, z| start.offset(dx * x - dz * z, y, dz * x + dx * z);
            for x in -3..=7 {
                for z in -3..=3 {
                    for y in -5..=-1 {
                        w.set(at(x, y, z), "sand");
                    }
                    w.set(at(x, -6, z), "sandstone");
                    if x < 0 {
                        w.set(at(x, 1, z), "oak_leaves");
                    }
                }
            }
            w.set(start, "leaf_litter[facing=north,segment_amount=2]");
            let s = Sim::new(w.clone(), start.bottom_center()).snapshot();
            assert!(!return_path::safe(&s, &w, start));
            let walk = route(&s, &w, 16., &VecDeque::new()).unwrap();
            assert!(
                walk.len() >= 3
                    && walk.iter().all(|m| {
                        m.kind == Traverse
                            && m.breaks.is_empty()
                            && m.place.is_none()
                            && return_path::surface_step(&s, &w, m.to, m.from, Traverse).is_some()
                    })
            );
            for block in ["air", "water", "lava", "oak_leaves", "gravel"] {
                w.set(at(0, -6, 0), block);
                assert!(route(&s, &w, 16., &VecDeque::new()).is_none(), "{block}");
            }
            w.set(at(0, -6, 0), "sandstone");
            w.set(walk[0].to.offset(0, -6, 0), "water");
            assert!(return_path::surface_step(&s, &w, start, walk[0].to, Traverse).is_none());
        }
    }

    // Surface slices from the two series-17 summit stalls, translated
    // around player feet. Digits encode snow-layer elevation + 5. Letters
    // encode ice surface elevation + 5, '.' has no verified floor.
    const RIDGE: [&str; 13] = [
        "776777887777.",
        "666677777776.",
        "666667777666F",
        "5556667666665",
        "5555566666655",
        "4444555555554",
        "3333445554444",
        "B2223344D4443",
        "1112223333333",
        "0001122.33333",
        "00001.......2",
        "...00.......2",
        ".............",
    ];
    const RIDGE2: [&str; 13] = [
        "7665544322110",
        "7766554332211",
        "7776655433221",
        "877766E4D3322",
        "8877766544332",
        "8777665544332",
        "7776655443332",
        "77665554433C2",
        "766654444333B",
        "66655444333B2",
        "6555544C33222",
        "555544433B221",
        "55544433222A0",
    ];
    fn ridge(rows: [&str; 13], y: i32) -> Sim {
        let mut w = GridWorld::flat();
        let start = BlockPos::new(0, y, 0);
        for (z, row) in rows.into_iter().enumerate() {
            for (x, code) in row.bytes().enumerate() {
                if code == b'.' {
                    continue;
                }
                let ice = code.is_ascii_uppercase();
                let height = i32::from(code - if ice { b'A' } else { b'0' }) - 5;
                let p = start.offset(x as i32 - 6, height, z as i32 - 6);
                w.set(
                    p,
                    if ice {
                        "ice"
                    } else {
                        "minecraft:snow[layers=1]"
                    },
                );
                for n in 1..=4 {
                    w.set(p.offset(0, -n, 0), if ice { "ice" } else { "snow_block" });
                }
            }
        }
        Sim::new(w, start.bottom_center())
    }

    #[test]
    fn empty_timber_history_distinguishes_progress_retries_and_expired_loops() {
        let mut memory = Timber::default();
        let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 85., 0.5)).snapshot();
        let p = s.feet();
        for i in 0..48 {
            s.tick += 20;
            assert!(!memory.clustered(&s, p.offset(-16 * i, 0, 0)));
        }
        assert_eq!(memory.empty.len(), 32);
        s.tick += TIMBER_TICKS;
        for _ in 0..8 {
            assert!(!memory.clustered(&s, p));
        }
        assert!(!memory.clustered(&s, p.offset(3, 0, 1)));
        s.tick += 650;
        assert!(!memory.clustered(&s, p.offset(4, 1, 2)));
        assert!(memory.clustered(&s, p.offset(5, 1, 3)));
        s.tick += TIMBER_TICKS;
        assert!(!memory.clustered(&s, p));
    }

    #[test]
    fn empty_timber_scout_leaves_a_rock_loop_on_a_reversible_lower_shoulder() {
        // Observed height relative to -4, then supported gravel thickness.
        // Dry walking stays on stone. Rotate the gravel boundary and slope.
        let rows = [
            ("666666655555544", "000000033200000"),
            ("666666655555544", "000000433300000"),
            ("666666655555444", "002100433300000"),
            ("666666655555444", "022210033200000"),
            ("666666655554444", "012221033000000"),
            ("666666555544443", "002222233000000"),
            ("666665554444433", "002221221000000"),
            ("666665544444333", "001221100000000"),
            ("665555443333333", "000011000000000"),
            ("555554433333332", "000000000000000"),
            ("555544432222222", "000000000000000"),
            ("544444322222221", "000000000000000"),
            ("444443221111111", "000000000000000"),
            ("444333221111111", "000000000000000"),
            ("333333221111100", "000000000000000"),
        ];
        for (dx, dz) in DIRECTIONS {
            let p = BlockPos::new(0, 85, 0);
            let at = |x: i32, y: i32, z: i32| p.offset(x * dx - z * dz, y, z * dx + x * dz);
            let mut w = GridWorld::flat();
            for (z, (heights, depths)) in rows.into_iter().enumerate() {
                for (x, (h, d)) in heights.bytes().zip(depths.bytes()).enumerate() {
                    let floor = i32::from(h - b'0') - 5;
                    for n in 0..=5 {
                        w.set(
                            at(x as i32 - 7, floor - n, z as i32 - 7),
                            if n < i32::from(d - b'0') {
                                "gravel"
                            } else {
                                "stone"
                            },
                        );
                    }
                }
            }
            let mut s = Sim::new(w.clone(), p.bottom_center()).snapshot();
            s.integrated = true;
            let mut history = Timber::default();
            for q in [at(5, 1, -5), at(3, 1, -4), at(5, 0, -2)] {
                history.clustered(&s, q);
            }
            s.tick = 900;
            assert!(history.clustered(&s, p));
            let moves = history.outlet(&s, &w, 16., None).unwrap();
            let end = moves.last().unwrap().to;
            assert!(
                end.y <= p.y - 2 && horizontal_dist_sqr(end, p) >= 25,
                "{end:?}"
            );
            assert!(
                moves.len() <= 9
                    && moves
                        .iter()
                        .all(|m| !m.sprint && retain_timber_step(&s, &w, m))
            );
            w.set(moves[0].to.down(), "lava");
            assert!(!retain_timber_step(&s, &w, &moves[0]));
        }
    }

    #[test]
    fn timber_scout_can_leave_rock_beside_a_supported_gravel_bank() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let p = BlockPos::new(0, 85, 0);
            let mut w = GridWorld::flat();
            w.ground = 85;
            let bank = p.offset(dx, 0, dz);
            for i in -2..=2 {
                let q = bank.offset(-i * dz, 0, i * dx);
                for y in -1..=0 {
                    w.set(q.offset(0, y, 0), "gravel");
                }
                w.set(q.offset(0, -2, 0), "stone");
            }
            w.set(p.down(), "stone");
            let s = Sim::new(w.clone(), p.bottom_center()).snapshot();
            let recent = VecDeque::from([(p, s.tick)]);
            assert!(!wood_tread(&w, p, false));
            let route = ridge_route(&s, &w, 6., &recent).unwrap();
            assert!(route.iter().all(|m| retain_timber_step(&s, &w, m)
                && !w.block(m.to.down()).unwrap().falls
                && m.breaks.is_empty()
                && m.place.is_none()));
            for id in ["air", "water", "lava", "ice", "oak_leaves"] {
                let mut changed = w.clone();
                changed.set(bank.offset(0, -2, 0), id);
                assert!(!retain_timber_step(&s, &changed, &route[0]));
            }
        }
    }

    #[test]
    fn summit_routes_descend_both_recorded_slopes_without_editing() {
        for (rows, y) in [(RIDGE, 155), (RIDGE2, 161)] {
            let sim = ridge(rows, y);
            let mut s = sim.snapshot();
            if y == 155 {
                s.entities.push(EntityInfo {
                    kind: "minecraft:creeper".into(),
                    pos: Vec3::new(8.436, 150., -7.214),
                    alive: true,
                    hostile: true,
                    ..Default::default()
                });
            }
            let recent = VecDeque::from([(s.feet(), s.tick)]);
            let moves = ridge_route(&s, &sim.world, 6., &recent).unwrap();
            assert!(moves.len() <= 6);
            let end = moves.last().unwrap().to;
            assert!(end.y < y && horizontal_dist_sqr(s.feet(), end) > 4);
            for m in moves {
                assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                assert!(wood_tread(&sim.world, m.to, false));
                assert!(
                    s.entities
                        .iter()
                        .all(|e| e.pos.distance_sqr(m.to.center()) >= 144.)
                );
                assert!(m.from.y.abs_diff(m.to.y) <= 1);
            }
        }
    }

    #[test]
    fn timber_exit_checks_the_mixed_grass_and_sand_perimeter_in_both_directions() {
        // S34, translated around the grass stance. A digit gives the
        // grass elevation + 4. A..P encode four elevations times four
        // depths of sand. Omitted columns are off the dry bank.
        let rows = [
            "KKKKKKKFGGGGCCC",
            "KKKKKKKKGGGGC11",
            "KKKKKKKKGGGG111",
            "KKOOOKKKGGGG111",
            "KOOOOOK3GGGGA11",
            "KOOOOO4322FA11.",
            "KOOOOON32222111",
            "KKKOOKK33222111",
            "KKKKKKKK3222211",
            "KKKKKKKKJ222211",
            "KKKK3IIJE222211",
            "GGHG22222222221",
            "HHH222222222222",
            "FF2222222222222",
            "222222222222222",
        ];
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut w = GridWorld::flat();
            w.ground = 59;
            let start = BlockPos::new(0, 65, 0);
            let at = |x: i32, y, z: i32| start.offset(x * dx - z * dz, y, x * dz + z * dx);
            for (z, row) in rows.iter().enumerate() {
                for (x, t) in row.bytes().enumerate() {
                    if t == b'.' {
                        continue;
                    }
                    let (floor, n) = if t.is_ascii_digit() {
                        (i32::from(t - b'0') - 4, 0)
                    } else {
                        let code = i32::from(t - b'A');
                        (code / 4 - 3, code % 4 + 1)
                    };
                    for y in -6..=floor {
                        let material = match (n, y) {
                            (0, y) if y == floor => "grass_block",
                            (0, _) => "dirt",
                            (_, y) if y > floor - n => "sand",
                            _ => "sandstone",
                        };
                        w.set(at(x as i32 - 7, y, z as i32 - 7), material);
                    }
                }
            }
            let mut s = Sim::new(w.clone(), start.bottom_center()).snapshot();
            let mut recent = VecDeque::from([(start, s.tick)]);
            assert!(!wood_tread(&w, start, false));
            let moves = ridge_route(&s, &w, 16., &recent).unwrap();
            assert!(
                moves
                    .iter()
                    .all(|m| retain_timber_step(&s, &w, m) && !m.sprint)
            );
            let end = moves.last().unwrap().to;
            assert!(horizontal_dist_sqr(start, end) > 4);
            recent.push_back((end, s.tick));
            if let Some(next) = ridge_route(&s, &w, 16., &recent) {
                assert!(horizontal_dist_sqr(end, next.last().unwrap().to) > 4);
            }
            // A shoulder undercut invalidates the whole first move, even
            // when its own destination still stands on safe ground.
            for id in ["air", "water", "lava", "gravel"] {
                let mut changed = w.clone();
                changed.set(at(-1, -4, 0), id);
                assert!(!retain_timber_step(&s, &changed, &moves[0]));
                assert!(ridge_route(&s, &changed, 16., &recent).is_none());
            }
            s.hurt_time = 1;
            assert!(!retain_timber_step(&s, &w, &moves[0]));
        }
    }

    #[test]
    fn wood_escape_refuses_unsafe_snow_crevasses_and_close_threats() {
        let sim = ridge(RIDGE, 155);
        let mut s = sim.snapshot();
        let p = s.feet();
        let route = |s: &Snapshot, w: &GridWorld| ridge_route(s, w, 6., &VecDeque::new());
        assert!(route(&s, &sim.world).is_some());
        for (q, id) in [
            (p, "snow[layers=3]"),
            (p, "snow"),
            (p.down(), "powder_snow"),
            (p.down(), "ice"),
            (p.offset(0, -2, 1), "air"),
            (p.offset(0, -2, 1), "powder_snow"),
        ] {
            let mut w = sim.world.clone();
            w.set(q, id);
            assert!(route(&s, &w).is_none(), "{q:?} {id}");
        }
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: p.offset(1, -4, 1).center(),
            ..Default::default()
        });
        assert!(route(&s, &sim.world).is_none());
    }
}
