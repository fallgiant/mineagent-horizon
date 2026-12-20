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
// Never plan a descent, bank on an unseen exit, or reuse a cut as support.
pub(super) fn bypass(s: &Snapshot, world: &dyn BlockView) -> Option<Vec<Move>> {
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
    let mut moves = vec![];
    let mut next = vec![];
    for _ in 0..128 {
        let (p, route) = queue.pop_front()?;
        ctx.neighbours(p, &mut moves);
        for m in moves.drain(..) {
            if m.kind == MoveKind::Traverse
                && route.len() < 12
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
                        || proof.iter().any(|step| {
                            proof.iter().any(|cut| cut.breaks.contains(&step.to.down()))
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
        assert!(bypass(&s, w).is_none());
        for x in -1..=3 {
            for z in -1..=2 {
                w.set(f.offset(x, 3, z), "gravel");
            }
        }
        let route = bypass(&s, w).expect("verified dry exit around gravel");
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
            let moves = bypass(&s, w).expect("dry rising lane beyond the water cap");
            assert_eq!(moves.len(), 11);
            assert_eq!(moves.last().unwrap().to.y, s.feet().y + 2);
            assert!(moves.iter().all(|m| retain_aquifer(&s, w, m)
                && m.breaks.iter().all(|&p| w.block(p).unwrap().id == "stone")));
            w.set(at(2, 2, 1), "water");
            assert!(!retain_aquifer(&s, w, &moves[2]));
            assert!(bypass(&s, w).is_none());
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
