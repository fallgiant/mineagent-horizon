//! Short shielded exits from an already observed fortress hunt. Only move
//! toward full cover from every shooter, never toward speculative ore.
use super::*;
use crate::snapshot::EntityInfo;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Flank {
    next: u64,
    attempts: Option<(BlockPos, u8)>,
    route: Option<Route>,
    landing: Option<(BlockPos, u64)>,
}

struct Route {
    until: u64,
    cage: BlockPos,
    to: BlockPos,
    path: VecDeque<BlockPos>,
    outside: bool,
    last: u64,
    advanced: u64,
}

fn shooters(s: &Snapshot) -> Option<Vec<&EntityInfo>> {
    let mut blazes = Vec::new();
    for e in s
        .entities
        .iter()
        .filter(|e| e.alive && e.health != Some(0.))
    {
        if e.is_player || e.short_kind() == "player" || !e.pos.is_finite() {
            return None;
        }
        if e.pos.distance_sqr(s.pos) > 48. * 48. {
            continue;
        }
        if e.short_kind() == "blaze" {
            if blazes.len() == 4
                || !e.vel.is_finite()
                || !(1.5..=2.1).contains(&e.height)
                || e.pos.sub(s.pos).horizontal_length() < 7.
                || e.custom_named
                || e.tamed
            {
                return None;
            }
            blazes.push(e);
        } else if e.hostile
            || e.targeting_me
            || e.fuse_lit
            || matches!(
                e.short_kind(),
                "small_fireball"
                    | "fireball"
                    | "wither_skull"
                    | "arrow"
                    | "spectral_arrow"
                    | "trident"
            )
        {
            return None;
        }
    }
    (blazes.len() >= 2).then_some(blazes)
}

fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    retreat_meal::dry(w, p)
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                let q = p.offset(x, 0, z);
                w.block(q.down())
                    .is_some_and(|b| b.full() && b.standable() && !b.falls)
                    && [q, q.up()].into_iter().all(|a| {
                        w.block(a).is_some_and(|b| {
                            !b.dangerous
                                && b.fluid == crate::blocks::Fluid::None
                                && !matches!(b.id.as_str(), "fire" | "soul_fire" | "nether_portal")
                        })
                    })
            })
}

// Turn by whole quadrants only. The signed movement stays in the path's
// coordinate system. Leave a margin within the shield's frontal hemisphere.
fn guard(p: Vec3, dir: Vec3, mobs: &[&EntityInfo]) -> Option<Controls> {
    let toward = dir.horizontal().normalize();
    let left = Vec3::new(toward.z, 0., -toward.x);
    [
        (toward, 1., 0.),
        (toward.scale(-1.), -1., 0.),
        (left, 0., -1.),
        (left.scale(-1.), 0., 1.),
    ]
    .into_iter()
    .find(|(face, _, _)| {
        mobs.iter().all(|e| {
            let d = e.pos.sub(p).horizontal();
            d.length() >= 7. && face.dot(d.normalize()) > 0.42
        })
    })
    .map(|(face, forward, strafe)| Controls {
        active: true,
        forward,
        strafe,
        yaw: Some(crate::geom::yaw_of(face)),
        pitch: Some(-75.),
        use_hold: true,
        ..Controls::idle()
    })
}

fn outside(p: Vec3, cage: BlockPos) -> bool {
    p.distance_sqr(cage.center()) > 16. * 16.
}

fn plan(s: &Snapshot, w: &dyn BlockView, cage: BlockPos, mobs: &[&EntityInfo]) -> Option<Route> {
    let start = s.feet();
    let base = s.pos.distance(cage.center());
    if base > 24. || !safe(w, start) || mobs.iter().all(|e| solid_screen(s.pos, w, e)) {
        return None;
    }
    let mut seen = BTreeMap::from([(start, start)]);
    let mut queue = VecDeque::from([(start, 0)]);
    while let Some((p, n)) = queue.pop_front() {
        let at = p.bottom_center();
        if n > 0
            && at.distance(cage.center()) > base + 1.
            && mobs
                .iter()
                .all(|e| e.pos.sub(at).horizontal_length() >= 10.5 && solid_screen(at, w, e))
        {
            let mut path = VecDeque::new();
            let mut q = p;
            while q != start {
                path.push_front(q);
                q = seen[&q];
            }
            return Some(Route {
                until: s.tick + 300,
                cage,
                to: p,
                path,
                outside: outside(s.pos, cage),
                last: s.tick,
                advanced: s.tick,
            });
        }
        if n >= 18 {
            continue;
        }
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            if seen.len() >= 360 {
                break;
            }
            let q = p.offset(x, 0, z);
            if seen.contains_key(&q) {
                continue;
            }
            let end = q.bottom_center();
            if (outside(at, cage) || outside(s.pos, cage)) && end.distance(cage.center()) < 16.6
                || mobs
                    .iter()
                    .any(|e| e.pos.sub(end).horizontal_length() < 7.5)
                || guard(at, end.sub(at), mobs).is_none()
            {
                continue;
            }
            seen.insert(q, p);
            if safe(w, q) {
                queue.push_back((q, n + 1));
            }
        }
    }
    None
}

impl Flank {
    pub(super) fn meal(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.landing
            .is_some_and(|(p, until)| s.tick <= until && s.feet() == p)
            && shooters(s).is_some_and(|v| v.iter().all(|e| screened(s, w, e)))
    }

    pub(super) fn tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        cage: Option<BlockPos>,
    ) -> Option<Controls> {
        if !s.blocking
            || !s.on_ground
            || s.gliding
            || !s.pos.is_finite()
            || s.food <= 6
            || s.health < 10.
            || !s.vel.is_finite()
            || s.vel.horizontal_length() > 0.16
            || (s.pos.y - s.feet().y as f64).abs() > 0.01
        {
            return None;
        }
        let cage = cage?;
        let mobs = shooters(s)?;
        if self.route.is_none() && s.tick >= self.next {
            let starts = self
                .attempts
                .filter(|(q, _)| *q == cage)
                .map_or(0, |(_, n)| n);
            if starts >= 4 {
                return None;
            }
            self.next = s.tick.saturating_add(60);
            self.route = plan(s, w, cage, &mobs);
            if self.route.is_some() {
                self.attempts = Some((cage, starts + 1));
            }
        }
        let mut r = self.route.take()?;
        if cage != r.cage
            || s.tick > r.until
            || s.tick.saturating_sub(r.last) > 45
            || s.tick.saturating_sub(r.advanced) > 65
            || !safe(w, s.feet())
            || !safe(w, r.to)
            || !mobs
                .iter()
                .all(|e| solid_screen(r.to.bottom_center(), w, e))
        {
            return None;
        }
        r.outside |= outside(s.pos, cage);
        while r
            .path
            .front()
            .is_some_and(|q| s.pos.distance(q.bottom_center()) < 0.13)
        {
            r.path.pop_front();
            r.advanced = s.tick;
        }
        let Some(&q) = r.path.front() else {
            self.landing = Some((r.to, s.tick + 300));
            self.next = s.tick + 100;
            return None;
        };
        if q.manhattan(s.feet()) > 1
            || !safe(w, q)
            || r.outside && q.bottom_center().distance(cage.center()) < 16.6
            || s.entities.iter().any(|e| {
                e.alive && e.short_kind() != "item" && e.pos.distance_sqr(q.bottom_center()) < 4.
            })
        {
            return None;
        }
        let input = guard(s.pos, q.bottom_center().sub(s.pos), &mobs)?;
        r.last = s.tick;
        self.route = Some(r);
        Some(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::view_vector;
    use crate::sim::{GridWorld, Sim};

    fn deck() -> (Snapshot, GridWorld, BlockPos) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(-5.2, 64., 18.2));
        let cage = BlockPos::new(-2, 65, 18);
        let w = &mut sim.world;
        w.set(cage, "spawner");
        w.set(cage.down(), "nether_bricks");
        for z in -3..=32 {
            for y in 64..=65 {
                for x in [-7, 7] {
                    w.set(BlockPos::new(x, y, z), "netherrack");
                }
                for (x, left, right) in [(-4, 5, 16), (4, 6, 15)] {
                    if (left..=right).contains(&z) {
                        w.set(BlockPos::new(x, y, z), "nether_gold_ore");
                    }
                }
            }
            if (21..=24).contains(&z) {
                for x in -6..=0 {
                    w.set(BlockPos::new(x, 63, z), "lava");
                }
            }
        }
        let mut s = sim.snapshot();
        s.blocking = true;
        s.food = 17;
        s.health = 14.5;
        for (id, x, z) in [(72, -5.185, 8.698), (62, -2.087, 1.391)] {
            s.entities.push(EntityInfo {
                id,
                kind: "minecraft:blaze".into(),
                alive: true,
                hostile: true,
                height: 1.8,
                pos: Vec3::new(x, 64., z),
                ..Default::default()
            });
        }
        (s, sim.world, cage)
    }

    #[test]
    fn passes_the_cage_under_guard_and_only_heals_behind_both_screens() {
        let (mut s, mut w, cage) = deck();
        let mut f = Flank::default();
        assert!(!f.meal(&s, &w));
        let mut traveled = 0;
        for _ in 0..300 {
            let Some(input) = f.tick(&s, &w, Some(cage)) else {
                break;
            };
            assert!(input.use_hold && !input.jump && !input.attack_click && !input.sprint);
            let yaw = input.yaw.unwrap();
            let aim = view_vector(yaw, 0.);
            assert!(
                s.entities
                    .iter()
                    .all(|e| e.pos.sub(s.pos).horizontal().normalize().dot(aim) > 0.41)
            );
            let movement = aim
                .scale(input.forward as f64)
                .add(view_vector(yaw - 90., 0.).scale(input.strafe as f64));
            s.pos = s.pos.add(movement.scale(0.06));
            s.tick += 1;
            traveled += 1;
            assert!(safe(&w, s.feet()));
        }
        assert!(traveled > 100 && traveled < 300);
        assert!(f.meal(&s, &w));
        for z in 6..=15 {
            w.set(BlockPos::new(4, 65, z), "air");
        }
        assert!(!f.meal(&s, &w));
    }

    #[test]
    fn stalled_guards_relinquish_input_even_while_the_deck_stays_clear() {
        let (mut s, w, cage) = deck();
        let mut f = Flank::default();
        for _ in 0..4 {
            for _ in 0..66 {
                assert!(f.tick(&s, &w, Some(cage)).is_some());
                s.tick += 1;
            }
            assert!(f.tick(&s, &w, Some(cage)).is_none());
            s.tick += 1;
        }
        s.tick += 100;
        assert!(f.tick(&s, &w, Some(cage)).is_none());
    }

    #[test]
    fn no_motion_with_opposing_shots_lost_guard_or_changed_tread() {
        for case in [
            "opposite",
            "projectile",
            "melee",
            "unshielded",
            "fire",
            "lost",
            "never_reenter",
        ] {
            let (mut s, mut w, cage) = deck();
            let mut f = Flank::default();
            assert!(f.tick(&s, &w, Some(cage)).is_some());
            s.tick += 1;
            match case {
                "opposite" => s.entities[1].pos = s.pos.add(Vec3::new(0., 0., 10.)),
                "projectile" | "melee" => s.entities.push(EntityInfo {
                    alive: true,
                    hostile: case == "melee",
                    kind: if case == "melee" {
                        "skeleton"
                    } else {
                        "small_fireball"
                    }
                    .into(),
                    pos: s.pos.add(Vec3::new(4., 1., 0.)),
                    ..Default::default()
                }),
                "unshielded" => s.blocking = false,
                "fire" => w.set(*f.route.as_ref().unwrap().path.front().unwrap(), "fire"),
                "lost" => s.entities.truncate(1),
                _ => f.route.as_mut().unwrap().outside = true,
            }
            assert!(f.tick(&s, &w, Some(cage)).is_none(), "{case}");
        }
    }
}
