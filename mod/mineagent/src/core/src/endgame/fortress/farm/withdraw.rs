//! Use the quiet interval after the last rod pickup. Previously visited
//! corners are valid escape routes, even when no survey waypoint remains.
use super::*;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Exit {
    attempts: u8,
    next: u64,
    until: u64,
    path: VecDeque<BlockPos>,
    from: Option<(BlockPos, u8)>,
}

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
fn lane(w: &dyn BlockView, p: BlockPos) -> bool {
    dry(w, p)
        && protected_deck(w, p)
        && w.block(p.down())
            .is_some_and(|b| b.full() && !b.unsafe_floor)
        && SIDES.into_iter().all(|(x, z)| {
            let q = p.offset(x, 0, z);
            [-1, 0, 1].into_iter().all(|dy| {
                w.block(q.offset(0, dy, 0)).is_some_and(|b| {
                    !b.is_lava()
                        && !b.dangerous
                        && !b.unsafe_floor
                        && !matches!(b.id.as_str(), "nether_portal" | "fire" | "soul_fire")
                })
            })
        })
}

// Plan only over already loaded dry level floor. Penalize exposed exits
// and prefer bends screened from the possible spawn volume. The screen is
// a ranking hint only, never license for a meal, mining or a live fight.
fn search(s: &Snapshot, w: &dyn BlockView, cage: BlockPos) -> Option<VecDeque<BlockPos>> {
    let origin = s.feet();
    let mut seen = BTreeMap::from([(origin, origin)]);
    let mut queue = VecDeque::from([(origin, 0)]);
    let mut best = None;
    let mut exits = 0;
    while let Some((p, n)) = queue.pop_front() {
        let at = p.bottom_center();
        if at.distance(cage.center()) >= 17. && open_turn(s, w, p) && !exposed(s, p) {
            let eye = at.add(Vec3::new(0., 1.62, 0.));
            let hidden = [1.2, 3.0]
                .into_iter()
                .all(|dy| !sight(w, cage.center().add(Vec3::new(0., dy, 0.)), eye, None));
            let score = n + if hidden { 0 } else { 15 };
            if best.is_none_or(|(old, _)| score < old) {
                best = Some((score, p));
            }
            exits += 1;
            if hidden || exits >= 24 {
                break;
            }
            continue;
        }
        if n >= 28 {
            continue;
        }
        for (x, z) in SIDES {
            if seen.len() >= 768 {
                break;
            }
            let q = p.offset(x, 0, z);
            if seen.contains_key(&q) {
                continue;
            }
            seen.insert(q, p);
            if lane(w, q) && !near_piglin(s, q, false) && !exposed(s, q) {
                queue.push_back((q, n + 1));
            }
        }
    }
    let mut path = VecDeque::new();
    let mut q = best?.1;
    while q != origin {
        path.push_front(q);
        q = seen[&q];
    }
    Some(path)
}

impl Endgame {
    pub(super) fn leave_cage(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || s.hurt_time != 0
            || s.damage_taken > 0.
            || s.vehicle_id.is_some()
            || s.vehicle.is_some()
            || s.inventory_pending
            || s.gliding
            || !s.pos.is_finite()
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.targeting_me
                        || e.fuse_lit
                        || e.is_player
                        || (e.hostile
                            || matches!(
                                e.short_kind(),
                                "blaze"
                                    | "small_fireball"
                                    | "fireball"
                                    | "arrow"
                                    | "wither_skull"
                                    | "trident"
                            ))
                            && e.pos.distance_sqr(s.pos) < 36. * 36.)
            })
        {
            return None;
        }
        // The first shot may have been taken from outside the cage sight
        // radius. Verify a visible spawner again near the observed pickup.
        if self.blaze_farm.is_none()
            && let Some(h) = self.hunt.as_ref()
            && h.kind == "blaze"
            && h.dimension == s.dimension
            && s.count("blaze_rod") > h.stock
            && s.tick.checked_sub(h.seen).is_some_and(|dt| dt <= 180)
            && h.at.distance_sqr(s.pos) < 64.
        {
            self.blaze_farm = Farm::scan(s, w, h.at.block(), &h.uuid, true, h.seen);
        }
        let farm = self.blaze_farm.as_mut()?;
        let cage = farm.cage;
        let exit = &mut farm.withdrawal;
        if s.pos.distance(cage.center()) >= 16.8
            || !supported(w, cage)
            || !lane(w, s.feet())
            || exit.from.is_some_and(|(p, n)| p == s.feet() && n >= 2)
        {
            return None;
        }
        if let Some(i) = exit.path.iter().position(|p| *p == s.feet()) {
            exit.path.drain(..=i);
        }
        if s.tick > exit.until || exit.path.front().is_none_or(|q| q.manhattan(s.feet()) != 1) {
            if exit.attempts >= 3 || s.tick < exit.next {
                return None;
            }
            exit.attempts += 1;
            exit.next = s.tick + 40;
            exit.until = s.tick + 320;
            exit.path.clear();
            exit.path = search(s, w, cage)?;
        }
        // Never send a distant destination that lets a new A* run take a
        // diagonal shortcut past the lava lip. Revalidate each straight leg.
        let first = *exit.path.front()?;
        let f = s.feet();
        let mut dest = None;
        for (i, &q) in exit.path.iter().take(12).enumerate() {
            let d = i as i32 + 1;
            if f.offset((first.x - f.x) * d, 0, (first.z - f.z) * d) != q {
                break;
            }
            if !lane(w, q) || exposed(s, q) || near_piglin(s, q, false) {
                exit.path.clear();
                return None;
            }
            dest = Some(q);
        }
        let p = dest?;
        let step = outbound_leg(s, w, p)?;
        exit.from = Some((
            f,
            exit.from.filter(|(q, _)| *q == f).map_or(1, |(_, n)| n + 1),
        ));
        self.visit(p);
        self.last_survey = Some(p);
        self.survey_origin = Some(f);
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item, OFFHAND},
    };

    fn fixture(dx: i32, dz: i32) -> (Endgame, Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        s.inventory[0] = Some(Item::new("blaze_rod", 1));
        let mut w = sim.world;
        let origin = s.feet();
        let cell = |x, z| origin.offset(dx * z + dz * x, 0, dz * z - dx * x);
        let cage = cell(-1, -1).up();
        for x in -6i32..=8 {
            for z in -21..=23 {
                if (-10..=1).contains(&z) {
                    w.set(cell(x, z).down(), "nether_bricks");
                }
                if (-5..=1).contains(&x) && (2..=5).contains(&z) {
                    w.set(cell(x, z).down(), "lava");
                }
                if x == -6
                    || x == 8
                    || z == -21
                    || x <= 3 && (6..=7).contains(&z)
                    || x >= 2 && (12..=13).contains(&z)
                {
                    for y in 0..6 {
                        w.set(cell(x, z).offset(0, y, 0), "basalt");
                    }
                }
                if x.abs() == 4 && z >= 17 {
                    w.set(cell(x, z), "nether_gold_ore");
                    w.set(cell(x, z).up(), "nether_gold_ore");
                }
            }
        }
        for x in 0..=3 {
            for y in 0..=3 {
                w.set(
                    cell(x, -19).offset(0, y, 0),
                    if x == 0 || x == 3 || y == 3 {
                        "obsidian"
                    } else {
                        "nether_portal"
                    },
                );
            }
        }
        w.set(cage, "spawner");
        w.set(cage.down(), "nether_bricks");
        let mut policy = Endgame::default();
        policy.blaze_farm = Farm::scan(&s, &w, cage, "last", false, 0);
        assert_eq!(policy.hunted_spawner(&w), Some(cage));
        for z in [-17, -12, -7, -2, 3, 8, 13] {
            policy.visit(cell(0, z));
            policy.visit(cell(5, z));
        }
        (policy, s, w, cage)
    }

    #[test]
    fn rod_pickup_leaves_surveyed_deck_around_lava_before_another_spawn() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let (mut policy, mut s, w, cage) = fixture(dx, dz);
            for _ in 0..10 {
                if s.pos.distance(cage.center()) >= 16.8 {
                    break;
                }
                let (tool, args) = policy
                    .defend_deck(&s, &w)
                    .expect("verified quiet departure");
                assert_eq!(tool, "baritone.goto");
                for key in ["allowBreak", "allowPlace", "allowParkour", "allowWater"] {
                    assert_eq!(args.b(key), Some(false));
                }
                let goal = BlockPos::new(
                    args.i("x").unwrap() as i32,
                    args.i("y").unwrap() as i32,
                    args.i("z").unwrap() as i32,
                );
                assert!(goal.x == s.feet().x || goal.z == s.feet().z);
                while goal != s.feet() {
                    let f = s.feet();
                    let q = f.offset((goal.x - f.x).signum(), 0, (goal.z - f.z).signum());
                    assert!(lane(&w, q));
                    s.pos = q.bottom_center();
                    s.tick += 6;
                }
            }
            assert!(s.pos.distance(cage.center()) >= 16.8);
            assert!(
                s.feet().x * dx + s.feet().z * dz >= 16,
                "prefer screened exit"
            );
            assert!(policy.defend_deck(&s, &w).is_none());
        }
    }

    #[test]
    fn departure_revalidates_after_each_turn_and_never_forces_a_failed_leg() {
        let (mut p, s, mut w, cage) = fixture(0, 1);
        let mut busy = s.clone();
        busy.entities.push(EntityInfo {
            alive: true,
            kind: "minecraft:small_fireball".into(),
            pos: s.pos,
            ..Default::default()
        });
        assert!(p.defend_deck(&busy, &w).is_none());
        assert!(p.defend_deck(&s, &w).is_some());
        let q = p.blaze_farm.as_ref().unwrap().withdrawal.path[0];
        w.set(q.down(), "lava");
        assert!(p.defend_deck(&s, &w).is_none());
        w.set(q.down(), "nether_bricks");
        w.set(cage, "air");
        assert!(p.defend_deck(&s, &w).is_none());
        let (mut p, s, w, _) = fixture(0, 1);
        assert!(p.defend_deck(&s, &w).is_some());
        assert!(p.defend_deck(&s, &w).is_some());
        assert!(p.defend_deck(&s, &w).is_none());
    }
}
