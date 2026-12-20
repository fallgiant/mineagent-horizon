//! The fastest route across a narrow shelf may use a diagonal with
//! unsupported shoulders. A rejected shortcut does not rule out walking
//! the longer, connected perimeter. Only dispatch straight segments.
use super::*;
use std::collections::{BTreeMap, VecDeque};

pub(in crate::endgame::fortress) struct Bend {
    path: VecDeque<BlockPos>,
    origin: BlockPos,
    tick: u64,
}

const AXES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn tread(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    dry(w, p)
        && protected_deck(w, p)
        && w.block(p.down())
            .is_some_and(|b| b.full() && !b.unsafe_floor && !b.dangerous)
        && !near_piglin(s, p, false)
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit || e.is_player)
                && e.pos.distance_sqr(p.center()) < 64.
        })
        && AXES.into_iter().all(|(x, z)| {
            (-1..=1).all(|y| {
                w.block(p.offset(x, y, z)).is_some_and(|b| {
                    b.fluid == Fluid::None
                        && !b.dangerous
                        && !b.unsafe_floor
                        && !matches!(b.id.as_str(), "fire" | "soul_fire" | "nether_portal")
                })
            })
        })
}

fn reversible(w: &dyn BlockView, a: BlockPos, b: BlockPos) -> bool {
    a.x.abs_diff(b.x) + a.z.abs_diff(b.z) == 1
        && (a.y == b.y
            || a.y.abs_diff(b.y) == 1
                && w.block(if a.y < b.y { a } else { b }.up().up())
                    .is_some_and(|b| b.is_air()))
}

fn landing(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    !exposed(s, p)
        && !piglin_exposure(s, p)
        && (-1..=1).all(|x| {
            (-1..=1).all(|z| {
                let q = p.offset(x, 0, z);
                dry(w, q) && w.block(q.down()).is_some_and(|b| b.full() && !b.falls)
            })
        })
        && AXES
            .into_iter()
            .filter(|&(x, z)| dry(w, p.offset(2 * x, 0, 2 * z)))
            .count()
            >= 3
        && open_turn(s, w, p)
}

impl Coverage {
    pub(super) fn find_bend(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        f: BlockPos,
    ) -> Option<(BlockPos, Step)> {
        if !tread(s, w, f) {
            self.shelf_probe = Some((s.tick, "unsafe_origin"));
            return None;
        }
        self.shelf_probe = Some((s.tick, "no_landing"));
        let mut via = BTreeMap::from([(f, f)]);
        let mut queue = VecDeque::from([(f, 0)]);
        while let Some((p, depth)) = queue.pop_front() {
            if p.dist_sqr(f) >= 25
                && !self.shelf_turns.iter().any(|&(q, _)| q.dist_sqr(p) < 25)
                && landing(s, w, p)
                // The final approach can be perpendicular to the original
                // bearing. A pad screened by a cliff on that side would
                // fail its return check after the last turn.
                && open_turn_from(s, w, p, via[&p].bottom_center())
            {
                let mut path = VecDeque::from([p]);
                let mut q = p;
                while q != f {
                    q = via[&q];
                    path.push_front(q);
                }
                self.shelf_probe = Some((s.tick, "route_rejected"));
                return self.resume_bend(
                    s,
                    w,
                    Bend {
                        path,
                        origin: f,
                        tick: s.tick,
                    },
                );
            }
            if depth >= 16 || via.len() >= 120 {
                continue;
            }
            for (x, z) in AXES {
                for y in [0, -1, 1] {
                    let q = p.offset(x, y, z);
                    if via.contains_key(&q) || !reversible(w, p, q) || !tread(s, w, q) {
                        continue;
                    }
                    via.insert(q, p);
                    queue.push_back((q, depth + 1));
                    break;
                }
            }
        }
        None
    }

    pub(super) fn resume_bend(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        mut bend: Bend,
    ) -> Option<(BlockPos, Step)> {
        let f = travel_origin(s, w);
        let path = &mut bend.path;
        if !shelf_ready(s)
            || s.tick.checked_sub(bend.tick).is_none_or(|dt| dt > 240)
            || path.front() != Some(&f)
            || path.len() < 2
            || !landing(s, w, *path.back()?)
            || !path.iter().all(|&p| tread(s, w, p))
            || !path
                .iter()
                .zip(path.iter().skip(1))
                .all(|(&a, &b)| reversible(w, a, b))
        {
            return None;
        }
        let dx = path[1].x - f.x;
        let dz = path[1].z - f.z;
        let n = path
            .iter()
            .skip(1)
            .take(8)
            .enumerate()
            .take_while(|&(i, &p)| p == f.offset(dx * (i as i32 + 1), 0, dz * (i as i32 + 1)))
            .count()
            .max(1);
        let dest = path[n];
        if exposed(s, dest) || piglin_exposure(s, dest) {
            return None;
        }
        let step = checked_leg(s, w, dest, false, |r| {
            r.moves.len() == n
                && r.moves.iter().enumerate().all(|(i, m)| {
                    m.from == path[i]
                        && m.to == path[i + 1]
                        && matches!(
                            m.kind,
                            MoveKind::Traverse | MoveKind::Descend | MoveKind::Ascend
                        )
                })
        })?;
        path.drain(..n);
        if path.len() > 1 {
            self.bend = Some(bend);
        } else {
            while self.shelf_turns.len() > 10 {
                self.shelf_turns.pop_front();
            }
            self.shelf_turns
                .extend([(bend.origin, s.tick), (dest, s.tick)]);
        }
        Some((dest, step))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    // A narrow bent canopy over an open drop. The diagonal at the first
    // elbow has clear body space but no inner floor. The last tread is
    // one below the canopy, in a broad patch of warped nylium.
    fn canopy(dx: i32, dz: i32) -> (GridWorld, Snapshot, Coverage) {
        let f = BlockPos::new(-13, 64, 25);
        let cell = |x, y, z| f.offset(x * dx - dz * z, y, z * dx + dz * x);
        let mut w = GridWorld::flat();
        w.ground = 20;
        for x in 0..=2 {
            w.set(cell(x, -1, 0), "warped_wart_block");
        }
        for z in 1..=4 {
            w.set(cell(2, -1, z), "warped_wart_block");
        }
        for x in -2..=2 {
            for z in 5..=12 {
                w.set(cell(x, -2, z), "warped_nylium");
            }
        }
        w.set(cell(0, 0, 2), "warped_stem");
        let mut s = Sim::new(w.clone(), f.bottom_center()).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        let mut c = Coverage::default();
        c.shelf_wait = Some((f, 0, 4));
        (w, s, c)
    }

    #[test]
    fn isolated_notch_can_climb_back_to_a_high_pad_with_little_history() {
        for (dx, dz) in AXES {
            let f = BlockPos::new(7, 52, -11);
            let cell = |x, y, z| f.offset(x * dx - z * dz, y, x * dz + z * dx);
            let mut w = GridWorld::flat();
            w.ground = 20;
            w.set(f.down(), "warped_wart_block");
            w.set(cell(-1, 0, 0), "warped_wart_block");
            w.set(cell(0, -1, 1), "warped_wart_block");
            w.set(cell(0, 1, 1), "warped_wart_block");
            for x in 1..=3 {
                w.set(cell(x, 0, 0), "warped_wart_block");
            }
            for z in 1..=3 {
                w.set(cell(3, 0, z), "warped_wart_block");
            }
            w.set(cell(4, 1, 3), "warped_nylium");
            w.set(cell(4, 2, 4), "warped_nylium");
            for x in 3..=7 {
                for z in 5..=9 {
                    w.set(cell(x, 3, z), "warped_nylium");
                }
            }
            let mut s = Sim::new(w.clone(), f.bottom_center()).snapshot();
            s.integrated = true;
            s.dimension = "minecraft:the_nether".into();
            s.pos = s.pos.add(Vec3::new(-0.2 * dx as f64, 0., -0.2 * dz as f64));
            let mut e = Endgame::default();
            e.visit(cell(5, 4, 7));
            e.visit(cell(3, 1, 2));
            for dt in [0, 23] {
                s.tick = dt;
                assert_eq!(e.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
            }
            assert_eq!(e.shelf_report().s("reason"), Some("notch_wait"));
            s.tick = 24;
            let (tool, args) = e.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(e.shelf_report().s("reason"), Some("bend_started"));
            assert_eq!(e.last_survey, Some(cell(1, 1, 0)));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert_eq!(args.i("maxFall"), Some(1));
            let mut next = e.last_survey.unwrap();
            for _ in 0..12 {
                s.pos = next.bottom_center();
                s.tick += 16;
                if e.nether_coverage.bend.is_none() {
                    break;
                }
                next = e.nether_coverage.escape(&s, &w, false, 0).unwrap().0;
            }
            assert!(e.nether_coverage.bend.is_none());
            assert_eq!(s.feet().y, f.y + 4);
            assert!((-1..=1).all(|x| (-1..=1).all(|z| dry(&w, s.feet().offset(x, 0, z)))));
        }
    }

    #[test]
    fn spent_canopy_uses_supported_elbows_and_reversible_drop() {
        for (dx, dz) in AXES {
            let (w, mut s, mut c) = canopy(dx, dz);
            let f = s.feet();
            let mut leg = c.shelf_turn(&s, &w);
            for i in 0..10 {
                let (goal, (tool, args)) = leg.take().expect("connected route to a wide junction");
                assert_eq!(tool, "baritone.goto");
                for key in [
                    "allowBreak",
                    "allowPlace",
                    "allowWater",
                    "allowParkour",
                    "allowSprint",
                ] {
                    assert_eq!(args.b(key), Some(false));
                }
                assert_eq!(args.i("maxFall"), Some(1));
                if i == 0 {
                    assert_eq!(goal, f.offset(dx * 2, 0, dz * 2));
                }
                if i == 1 {
                    assert_eq!(goal, f.offset(dx * 2 - dz * 4, 0, dz * 2 + dx * 4));
                }
                assert!(goal.x == s.feet().x || goal.z == s.feet().z);
                assert!(goal.y.abs_diff(s.feet().y) <= 1);
                s.pos = goal.bottom_center();
                s.tick += 22;
                if c.bend.is_none() {
                    break;
                }
                leg = c.escape(&s, &w, false, 0);
            }
            assert!(c.bend.is_none());
            assert_eq!(s.feet().y, f.y - 1);
            assert!(c.shelf_turns.contains(&(f, s.tick - 22)));
            assert!((-1..=1).all(|x| (-1..=1).all(|z| dry(&w, s.feet().offset(x, 0, z)))));
        }
    }

    #[test]
    fn interrupted_turn_rechecks_the_whole_remaining_crossing() {
        for issue in [
            "fire",
            "lava",
            "missing",
            "low_roof",
            "ambush",
            "stale",
            "wrong_stop",
            "visitor",
        ] {
            let (mut w, mut s, mut c) = canopy(1, 0);
            let f = s.feet();
            let (p, _) = c.shelf_turn(&s, &w).unwrap();
            s.pos = p.bottom_center();
            s.tick += 20;
            match issue {
                "fire" => w.set(f.offset(2, 0, 4), "fire"),
                "lava" => w.set(f.offset(3, -1, 4), "lava"),
                "missing" => w.set(f.offset(2, -1, 4), "air"),
                "low_roof" => w.set(f.offset(2, 1, 5), "warped_wart_block"),
                "ambush" => s.entities.push(EntityInfo {
                    kind: "minecraft:blaze".into(),
                    alive: true,
                    hostile: true,
                    pos: f.offset(2, 0, 8).center(),
                    ..Default::default()
                }),
                "stale" => s.tick += 250,
                "wrong_stop" => s.pos = f.bottom_center(),
                _ => s.players.push(("visitor".into(), "other".into())),
            }
            assert!(c.escape(&s, &w, false, 0).is_none(), "{issue}");
            assert!(c.bend.is_none());
        }
    }
}
