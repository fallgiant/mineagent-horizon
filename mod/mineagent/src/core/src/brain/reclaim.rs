//! One short, observation-only return to the last death site. Campaign owns
//! fresh-world authorization and respawn. This controller only drives movement.
use super::*;
use crate::blocks::Fluid;
use crate::path::{Move, MoveKind, PathContext};

const TIMEOUT_MS: u64 = 90_000;
const STALL_MS: u64 = 6_000;

#[derive(Default)]
pub(super) struct Reclaim {
    site: Option<BlockPos>,
    dimension: String,
    since: u64,
    best: Option<f64>,
    progress: u64,
    arrived: Option<u64>,
    route: VecDeque<Move>,
    detours: u8,
    confirm: Option<(u64, usize)>,
    previous_count: Option<u64>,
    gain: u64,
    outcome: Option<&'static str>,
}

fn solo(s: &Snapshot) -> bool {
    s.players
        .iter()
        .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player)
}

fn threat(s: &Snapshot, at: Vec3) -> bool {
    s.entities.iter().any(|e| {
        e.alive
            && (e.hostile || e.targeting_me || e.fuse_lit)
            && (!e.pos.is_finite() || e.pos.distance_sqr(at) <= 16. * 16.)
    })
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.passable() && !b.climbable && b.fluid == Fluid::None)
}

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    clear(w, p)
        && clear(w, p.up())
        && w.block(p.down()).is_some_and(|b| {
            b.full()
                && b.standable()
                && b.fluid == Fluid::None
                && (!b.falls
                    || w.block(p.down().down()).is_some_and(|base| {
                        base.full() && base.standable() && !base.falls && base.fluid == Fluid::None
                    }))
        })
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                w.block(p.offset(x, 0, z))
                    .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None)
            })
}

// Recheck both ends and the swept cells even when following a cached segment.
pub(super) fn safe_step(w: &dyn BlockView, m: &Move) -> bool {
    let (a, b) = (m.from, m.to);
    m.breaks.is_empty()
        && m.place.is_none()
        && dry(w, a)
        && dry(w, b)
        && match m.kind {
            MoveKind::Traverse => true,
            MoveKind::Diagonal => {
                b.y == a.y
                    && dry(w, BlockPos::new(a.x, a.y, b.z))
                    && dry(w, BlockPos::new(b.x, a.y, a.z))
            }
            MoveKind::Ascend => b.y == a.y + 1 && clear(w, a.up().up()) && clear(w, b.up().up()),
            MoveKind::Descend => b.y == a.y - 1 && clear(w, b.up().up()),
            _ => false,
        }
}

impl Reclaim {
    pub(super) fn record(&mut self, s: &Snapshot, enabled: bool) {
        *self = Self::default();
        if enabled
            && s.dead
            && s.in_world
            && !s.creative
            && solo(s)
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.pos.is_finite()
            && s.pos.x.abs() <= 30_000_000.
            && s.pos.z.abs() <= 30_000_000.
            && (-64.0..320.0).contains(&s.pos.y)
        {
            self.site = Some(s.feet());
            self.dimension = s.dimension.clone();
            self.since = s.millis;
            self.progress = s.millis;
        }
    }

    pub(super) fn active(&self) -> bool {
        self.site.is_some() && self.outcome.is_none()
    }

    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("active", self.active())
            .with(
                "status",
                self.outcome
                    .unwrap_or(if self.active() { "returning" } else { "idle" }),
            )
            .with("site", self.site.map(BlockPos::arr))
            .with("inventoryGain", self.gain)
            .with("detours", self.detours)
    }

    fn finish(&mut self, reason: &'static str) -> Option<Controls> {
        self.outcome = Some(reason);
        self.route.clear();
        None
    }

    // A* can allow a diagonal with only one open shoulder. Reclaim
    // requires both; split it into dry cardinal steps or reconnect from
    // a small grounded overshoot. Never mask an unsafe endpoint, change
    // the site or reset the stall clock. At most four level moves.
    fn reconnect(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let Some(first) = self.route.front() else {
            return false;
        };
        let f = s.feet();
        if self.detours >= 2
            || !s.on_ground
            || !s.vel.is_finite()
            || first.from.dist_sqr(f) > 4
            || f.y != first.from.y
            || f.y != first.to.y
            || !matches!(first.kind, MoveKind::Traverse | MoveKind::Diagonal)
            || !first.breaks.is_empty()
            || first.place.is_some()
            || !dry(w, f)
            || !dry(w, first.from)
            || !dry(w, first.to)
            || threat(s, first.from.center())
            || threat(s, first.to.center())
        {
            return false;
        }
        // A solid shoulder is a routing problem. Unknown, fluid or
        // hazardous cells in the old sweep are a reason to abandon.
        if first.kind == MoveKind::Diagonal {
            for p in [
                BlockPos::new(first.from.x, f.y, first.to.z),
                BlockPos::new(first.to.x, f.y, first.from.z),
            ] {
                if ![p.down(), p, p.up()].into_iter().all(|q| {
                    w.block(q).is_some_and(|b| {
                        !b.dangerous && !b.unsafe_floor && !b.falls && b.fluid == Fluid::None
                    })
                }) || threat(s, p.center())
                {
                    return false;
                }
            }
        }
        let mut seen = std::collections::BTreeSet::from([f]);
        let mut queue = VecDeque::from([(f, Vec::<Move>::new())]);
        while let Some((from, path)) = queue.pop_front() {
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = from.offset(x, 0, z);
                if path.is_empty() && to == first.to
                    || !seen.insert(to)
                    || !dry(w, to)
                    || threat(s, to.center())
                {
                    continue;
                }
                let mut next = path.clone();
                next.push(Move {
                    from,
                    to,
                    kind: MoveKind::Traverse,
                    cost: crate::path::cost::WALK_ONE_BLOCK,
                    breaks: vec![],
                    place: None,
                    sprint: false,
                });
                if let Some(i) = self.route.iter().take(4).position(|m| m.to == to) {
                    self.detours += 1;
                    self.confirm = Some((s.tick, next.len()));
                    self.route.drain(..=i);
                    for m in next.into_iter().rev() {
                        self.route.push_front(m);
                    }
                    return true;
                }
                if next.len() < 4 {
                    queue.push_back((to, next));
                }
            }
        }
        false
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if !self.active() {
            return None;
        }
        let site = self.site?;
        if s.dimension != self.dimension {
            return self.finish("dimension_changed");
        }
        if s.millis < self.since || s.millis - self.since >= TIMEOUT_MS {
            return self.finish("timeout");
        }
        if !solo(s)
            || !s.in_world
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || !s.pos.is_finite()
            || s.vehicle.is_some()
            || s.gliding
            || s.in_water
            || s.eye_in_water
            || s.in_lava
            || s.on_fire
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !s.health.is_finite()
            || s.health < 14.
            || s.food < 10
            || threat(s, s.pos)
        {
            return self.finish("unsafe");
        }
        let distance = s.pos.distance(site.bottom_center());
        if distance > 160. {
            return self.finish("too_far");
        }
        // Only a new gain near the site is evidence. Ignore inventory retained
        // on respawn, pickups en route, and the mere disappearance of drops.
        let count = s
            .inventory
            .iter()
            .flatten()
            .map(|i| u64::from(i.count))
            .sum();
        if let Some(old) = self.previous_count.replace(count)
            && distance <= 4.
        {
            self.gain += count.saturating_sub(old);
        }
        if self.best.is_none_or(|best| distance + 0.5 < best) {
            self.best = Some(distance);
            self.progress = s.millis;
        }
        if s.millis.saturating_sub(self.progress) >= STALL_MS {
            return self.finish("stalled");
        }

        let feet = s.feet();
        if let Some((tick, len)) = self.confirm {
            if !s.on_ground
                || self.route.front().is_none_or(|m| m.from != feet)
                || self
                    .route
                    .iter()
                    .take(len)
                    .any(|m| !safe_step(w, m) || threat(s, m.to.center()))
            {
                return self.finish("unsafe_step");
            }
            if s.tick <= tick {
                return Some(Controls {
                    active: true,
                    ..Controls::idle()
                });
            }
            self.confirm = None;
        }
        if s.on_ground && feet == site && (self.route.is_empty() || distance < 0.28) {
            if !dry(w, feet) {
                return self.finish("unsafe_site");
            }
            let start = *self.arrived.get_or_insert(s.millis);
            if s.millis.saturating_sub(start) >= 1500 {
                return self.finish(if self.gain > 0 {
                    "inventory_gain"
                } else {
                    "no_pickup"
                });
            }
            return Some(Controls {
                active: true,
                ..Controls::idle()
            });
        }
        if s.on_ground
            && self.route.front().is_some_and(|m| {
                feet == m.to && s.pos.sub(m.to.bottom_center()).horizontal_length() < 0.28
            })
        {
            self.route.pop_front();
        }
        if self.route.is_empty() {
            if !s.on_ground || !dry(w, feet) {
                return self.finish("unsafe_start");
            }
            let mut ctx = PathContext::new(w, &|_| None);
            ctx.allow_break = false;
            ctx.allow_place = false;
            ctx.allow_parkour = false;
            ctx.allow_water = false;
            ctx.allow_sprint = false;
            ctx.max_fall = 1;
            let plan = crate::path::plan(&ctx, feet, &Goal::Block(site), 384);
            self.route = plan.moves.into_iter().take(16).collect();
        }
        let Some(m) = self.route.front() else {
            return self.finish("no_path");
        };
        let delta = m.to.bottom_center().sub(s.pos);
        if !safe_step(w, m)
            || threat(s, m.to.center())
            || ![m.from.x, m.to.x].contains(&feet.x)
            || ![m.from.z, m.to.z].contains(&feet.z)
            || feet.y < m.from.y.min(m.to.y)
            || feet.y > m.from.y.max(m.to.y) + 1
        {
            if self.reconnect(s, w) {
                return Some(Controls {
                    active: true,
                    ..Controls::idle()
                });
            }
            return self.finish("unsafe_step");
        }
        Some(Controls {
            active: true,
            yaw: Some(crate::geom::yaw_of(delta)),
            forward: if delta.horizontal_length() > 0.15 {
                1.
            } else {
                0.
            },
            jump: s.on_ground && feet == m.from && m.kind == MoveKind::Ascend,
            ..Controls::idle()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item};

    fn setup(x: i32, z: i32) -> (Reclaim, Sim) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut death = sim.snapshot();
        death.dead = true;
        death.pos = BlockPos::new(x, 64, z).bottom_center();
        let mut r = Reclaim::default();
        r.record(&death, true);
        (r, sim)
    }

    #[test]
    fn requires_opt_in_observed_death_and_solo_world() {
        let (mut r, sim) = setup(10, 0);
        let mut s = sim.snapshot();
        r.record(&s, true);
        assert!(!r.active());
        s.dead = true;
        r.record(&s, false);
        assert!(!r.active());
        s.players.push(("guest".into(), "Guest".into()));
        r.record(&s, true);
        assert!(!r.active());
        s.players.clear();
        s.pos.x = f64::NAN;
        r.record(&s, true);
        assert!(!r.active());
    }

    #[test]
    fn returns_across_multiple_segments_without_edits_or_false_credit() {
        let (mut r, mut sim) = setup(73, -48);
        sim.give(0, "dirt", 3);
        for _ in 0..1000 {
            if sim.tick == 50 {
                sim.give(1, "stick", 1);
            }
            let Some(c) = r.tick(&sim.snapshot(), &sim.world) else {
                break;
            };
            assert!(!c.attack_hold && !c.attack_click && !c.use_hold && !c.use_click);
            assert!(c.actions.is_empty() && c.inventory.is_empty() && !c.sprint);
            sim.apply(&c);
        }
        assert_eq!(sim.snapshot().feet(), BlockPos::new(73, 64, -48));
        assert_eq!((sim.broken, sim.placed), (0, 0));
        assert_eq!(r.report().s("status"), Some("no_pickup"));
        assert_eq!(r.report().i("inventoryGain"), Some(0));
    }

    #[test]
    fn verifies_new_inventory_at_site() {
        let (mut r, sim) = setup(0, 0);
        let mut s = sim.snapshot();
        s.inventory[0] = Some(Item::new("bread", 1));
        assert!(!r.tick(&s, &sim.world).unwrap().moving());
        s.inventory[0] = Some(Item::new("bread", 3));
        s.millis = 1600;
        assert!(r.tick(&s, &sim.world).is_none());
        assert_eq!(r.report().s("status"), Some("inventory_gain"));
        assert_eq!(r.report().i("inventoryGain"), Some(2));
    }

    #[test]
    fn rechecks_cached_step_before_sending_input() {
        for block in ["water", "lava", "fire", "stone", "powder_snow"] {
            let (mut r, mut sim) = setup(12, 0);
            assert!(r.tick(&sim.snapshot(), &sim.world).unwrap().moving());
            sim.world.set(r.route.front().unwrap().to, block);
            assert!(r.tick(&sim.snapshot(), &sim.world).is_none(), "{block}");
            assert!(!r.active());
        }
        let (mut r, mut sim) = setup(12, 0);
        assert!(r.tick(&sim.snapshot(), &sim.world).is_some());
        sim.world.limit = 0;
        assert!(r.tick(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn dry_diagonal_shoulder_needs_a_confirmed_orthogonal_return() {
        for (x, z) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let (mut r, mut sim) = setup(x, z);
            let s = sim.snapshot();
            let f = s.feet();
            assert!(r.tick(&s, &sim.world).unwrap().moving());
            assert_eq!(r.route.front().unwrap().kind, MoveKind::Diagonal);
            sim.world.set(f.offset(x, 0, 0), "stone");
            assert!(!r.tick(&s, &sim.world).unwrap().moving());
            assert!(
                !r.tick(&s, &sim.world).unwrap().moving(),
                "no same-tick confirmation"
            );
            assert_eq!(r.detours, 1);
            assert_eq!(r.route.len(), 2);
            assert_eq!(r.route[0].to, f.offset(0, 0, z));
            assert!(
                r.route
                    .iter()
                    .all(|m| m.kind == MoveKind::Traverse && safe_step(&sim.world, m))
            );
            sim.tick += 1;
            assert!(r.tick(&sim.snapshot(), &sim.world).unwrap().moving());
            for _ in 0..120 {
                let Some(c) = r.tick(&sim.snapshot(), &sim.world) else {
                    break;
                };
                sim.apply(&c);
            }
            assert_eq!(sim.snapshot().feet(), f.offset(x, 0, z));
            assert_eq!((sim.broken, sim.placed), (0, 0));
            assert_eq!(r.report().s("status"), Some("no_pickup"));
        }
    }

    #[test]
    fn blocked_corner_without_a_short_dry_rejoin_is_terminal() {
        let (mut r, mut sim) = setup(1, 1);
        let s = sim.snapshot();
        assert!(r.tick(&s, &sim.world).unwrap().moving());
        sim.world.set(s.feet().offset(1, 0, 0), "stone");
        sim.world.set(s.feet().offset(0, 0, 1), "stone");
        assert!(r.tick(&s, &sim.world).is_none());
        assert_eq!(r.detours, 0);
        assert_eq!(r.report().s("status"), Some("unsafe_step"));
    }

    #[test]
    fn grounded_drift_is_bounded_and_rechecks_the_whole_new_leg() {
        for mode in ["ok", "flood", "danger", "exhausted", "airborne", "stall"] {
            let (mut r, mut sim) = setup(12, 0);
            let mut s = sim.snapshot();
            assert!(r.tick(&s, &sim.world).is_some());
            s.pos.z += 1.;
            if mode == "exhausted" {
                r.detours = 2;
            }
            if mode == "airborne" {
                s.on_ground = false;
            }
            let first = r.tick(&s, &sim.world);
            if matches!(mode, "exhausted" | "airborne") {
                assert!(first.is_none() && !r.active());
                continue;
            }
            assert!(!first.unwrap().moving());
            assert_eq!(r.route[0].from, s.feet());
            s.tick += 1;
            match mode {
                "flood" => sim.world.set(r.route[1].to, "water"),
                "danger" => s.entities.push(EntityInfo {
                    alive: true,
                    hostile: true,
                    pos: s.pos.add(Vec3::new(8., 0., 0.)),
                    ..Default::default()
                }),
                "stall" => s.millis = STALL_MS,
                _ => {}
            }
            let action = r.tick(&s, &sim.world);
            if mode == "ok" {
                assert!(action.unwrap().moving());
            } else {
                assert!(action.is_none() && !r.active());
            }
        }
    }

    #[test]
    fn aborts_on_changed_conditions_and_both_deadlines() {
        for reason in [
            "dimension",
            "visitor",
            "skeleton",
            "injured",
            "stalled",
            "timeout",
        ] {
            let (mut r, sim) = setup(12, 0);
            let mut s = sim.snapshot();
            assert!(r.tick(&s, &sim.world).is_some());
            match reason {
                "dimension" => s.dimension = "minecraft:the_nether".into(),
                "visitor" => s.players.push(("guest".into(), "Guest".into())),
                "skeleton" => s.entities.push(EntityInfo {
                    alive: true,
                    hostile: true,
                    kind: "minecraft:skeleton".into(),
                    pos: s.pos.add(Vec3::new(12., 0., 0.)),
                    ..Default::default()
                }),
                "injured" => s.hurt_time = 5,
                "stalled" => s.millis = STALL_MS,
                _ => s.millis = TIMEOUT_MS,
            }
            assert!(r.tick(&s, &sim.world).is_none(), "{reason}");
            assert!(!r.active());
            if matches!(reason, "timeout" | "stalled") {
                assert_eq!(r.report().s("status"), Some(reason));
            }
            assert!(r.tick(&sim.snapshot(), &sim.world).is_none());
        }
    }
}
