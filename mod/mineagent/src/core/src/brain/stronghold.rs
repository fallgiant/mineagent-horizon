//! Campaign-local recovery for solved surface travel. The survey remains
//! authoritative for the destination, including after a successful detour.
use super::*;

#[derive(Default)]
pub(super) struct Travel {
    target: Option<(f64, f64)>,
    active: Option<Leg>,
    blocked: VecDeque<BlockPos>,
    ravine: Option<(BlockPos, u64)>,
    next_probe: u64,
}
struct Leg {
    waypoint: BlockPos,
    best: f64,
    since: u64,
    replans: u32,
}

fn distance(s: &Snapshot, p: BlockPos) -> f64 {
    p.center().sub(s.pos).horizontal_length()
}

// Look for an abrupt open drop along the bearing, not an absolute height
// difference from spawn. Follow the local grade in two-block strides. Stop
// at unloaded columns, obstacles above the probe or ordinary surface water:
// none provides evidence of a deep opening. At most 64 x 11 block probes.
fn opening(w: &dyn BlockView, pos: Vec3, dir: Vec3, length: f64) -> Option<i32> {
    let mut floor = pos.block().y - 1;
    let mut profile = [floor; 3];
    for step in (2..=length.min(128.) as i32).step_by(2) {
        let q = pos.add(dir.scale(step as f64)).block();
        let mut found = None;
        for dy in (-7..=3).rev() {
            let b = w.block(BlockPos::new(q.x, floor + dy, q.z))?;
            if b.is_water() || b.climbable || b.dangerous {
                return None;
            }
            if !b.passable() {
                if dy == 3 || !b.standable() {
                    return None;
                }
                found = Some(floor + dy);
                break;
            }
        }
        let Some(y) = found else { return Some(step) };
        // Several individually small drops can form the same steep chute.
        // An ordinary one-block-per-step staircase loses at most six here.
        if profile[0] - y >= 10 {
            return Some(step);
        }
        profile.rotate_left(1);
        profile[2] = y;
        floor = y;
    }
    None
}

// A cheap pick can make a horizontal XZ goal burrow all the way through a
// ridge. Look past short water crossings while a dry shoulder is still
// reachable. Single caps, brush clearing and intended stairs do not count.
fn long_tunnel(w: &dyn BlockView, start: BlockPos, moves: &[crate::path::Move]) -> bool {
    let mut run = 0;
    for m in moves.iter().take(32) {
        if m.kind != crate::path::MoveKind::Traverse
            || m.from.y != m.to.y
            || !m.breaks.contains(&m.to)
            || !m.breaks.contains(&m.to.up())
        {
            run = 0;
            continue;
        }
        if !(0..=2).all(|dy| {
            w.block(m.to.offset(0, dy, 0)).is_some_and(|b| {
                b.full()
                    && !b.falls
                    && !b.dangerous
                    && matches!(
                        b.id.as_str(),
                        "stone"
                            | "andesite"
                            | "diorite"
                            | "granite"
                            | "tuff"
                            | "calcite"
                            | "dirt"
                            | "grass_block"
                            | "deepslate"
                            | "sandstone"
                    )
            })
        }) {
            run = 0;
            continue;
        }
        run += 1;
        if run == 3 {
            return (2..=6).all(|dy| w.block(start.offset(0, dy, 0)).is_some_and(|b| b.is_air()));
        }
    }
    false
}

impl Travel {
    // Long XZ legs can be planned before the far terrain is loaded. The
    // navigator can also approach a ravine outside the original bearing.
    // Inspect its actual upcoming treads, never the entire loaded world.
    pub(super) fn avoid_drop(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        moves: &[crate::path::Move],
    ) -> bool {
        let (Some((x, z)), Some(_)) = (self.target, &self.active) else {
            return false;
        };
        if s.tick < self.next_probe
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || s.dead
            || s.hurt_time > 0
            || s.damage_taken > 0.
        {
            return false;
        }
        let start = s.feet();
        let delta = Vec3::new(x - s.pos.x, 0., z - s.pos.z);
        let len = delta.length();
        if len <= 24. {
            return false;
        }
        let drop = moves.iter().take(8).any(|m| {
            m.kind == crate::path::MoveKind::Fall
                && m.from.y - m.to.y >= 3
                && m.to.y <= start.y - 3
                && footing(w, m.to)
        });
        if !drop && (len <= 48. || !long_tunnel(w, start, moves)) {
            return false;
        }
        if !footing(w, start) {
            return false;
        }
        self.next_probe = s.tick.saturating_add(24);
        if self.detour(s, w, delta.normalize(), len, Some(8)).is_none() {
            return false;
        }
        // Keep the observation for one handoff. The actual dry path must be
        // checked again after any residual movement and the new observation.
        self.ravine = Some((start, s.tick));
        true
    }

    // A stream can lead directly into a hill, with no dry stance to
    // detour from. Once ashore, compare a short, verified surface return
    // with at least 24 future breaks. Recheck every pillar via climb_out.
    pub(super) fn leave_tunnel(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        moves: &[crate::path::Move],
    ) -> bool {
        let Some((x, z)) = self.target else {
            return false;
        };
        let credits = stage.s("goal") == Some("credits");
        if self.active.is_none()
            || s.tick < self.next_probe
            || moves.len() < 13
            || !s.on_ground
            || s.in_water
            || !s.integrated
            || s.health < 14.
            || s.food < 12
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !(credits || stage.s("goal") == Some("dragon"))
            || stage.b("freshWorld") != Some(true)
            || !stage.b("allowPlace").unwrap_or(credits)
            || !stage.b("allowBreak").unwrap_or(credits)
            || stage.b("explore") == Some(false)
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || Vec3::new(x - s.pos.x, 0., z - s.pos.z).length() <= 96.
            || !moves[1..13].iter().all(|m| {
                m.kind == crate::path::MoveKind::Traverse
                    && m.from.y == m.to.y
                    && m.breaks.contains(&m.to)
                    && m.breaks.contains(&m.to.up())
            })
        {
            return false;
        }
        let p = s.feet();
        self.next_probe = s.tick.saturating_add(24);
        let Some(h) = (2..=12).find(|&dy| w.block(p.offset(0, dy, 0)).is_none_or(|b| !b.full()))
        else {
            return false;
        };
        if h + p.y < 60
            || !(h..=h + 6).all(|dy| w.block(p.offset(0, dy, 0)).is_some_and(|b| b.is_air()))
            || ![(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .any(|(dx, dz)| footing(w, p.offset(dx, h, dz)))
            || vertical::travel_up(s, w).is_none()
        {
            return false;
        }
        if self.blocked.len() == 12 {
            self.blocked.pop_front();
        }
        self.blocked.push_back(p);
        true
    }

    pub(super) fn prepare(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        report: &Json,
        args: &mut Json,
    ) -> bool {
        let Some([x, z]) = report
            .get("target")
            .and_then(Json::as_array)
            .map(|v| v.as_slice())
        else {
            *self = Self::default();
            return true;
        };
        let (Some(x), Some(z), Some(px), Some(pz)) =
            (x.as_f64(), z.as_f64(), args.f("x"), args.f("z"))
        else {
            return true;
        };
        if self.target != Some((x, z)) {
            *self = Self {
                target: Some((x, z)),
                ..Default::default()
            };
        }
        let delta = Vec3::new(x - s.pos.x, 0., z - s.pos.z);
        let len = delta.length();
        let expected = s.pos.add(delta.normalize().scale(len.min(128.)));
        if len <= 6.
            || report.b("inFlight") == Some(true)
            || args.get("y").is_some()
            || (px - expected.x).abs() > 0.01
            || (pz - expected.z).abs() > 0.01
        {
            return true;
        }
        let mut waypoint = expected.block();
        let blocked = self.blocked.iter().any(|&p| distance(s, p) < 4.);
        let dir = delta.normalize();
        let local = self
            .ravine
            .take()
            .is_some_and(|(p, t)| s.tick.saturating_sub(t) < 24 && s.feet().dist_sqr(p) <= 9);
        let gap = if local {
            Some(8)
        } else {
            (!blocked && s.on_ground && !s.in_water && len > 16. && footing(w, s.feet()))
                .then(|| opening(w, s.pos, dir, len))
                .flatten()
        };
        // A gap on the bearing does not prove the navigator would enter it.
        // Only redirect with a verified alternate. Otherwise leave its normal
        // water, parkour and terrain policy intact.
        let turn = if blocked || gap.is_some() {
            self.detour(s, w, dir, len, gap)
        } else {
            None
        };
        if blocked && turn.is_none() {
            return false;
        }
        if let Some(p) = turn {
            *args = Json::obj()
                .with("x", p.x)
                .with("y", p.y)
                .with("z", p.z)
                .with("allowBreak", false)
                .with("allowPlace", false)
                .with("allowParkour", false)
                .with("allowWater", false)
                .with("avoidHostiles", true)
                .with("maxFall", 1);
            waypoint = p;
        }
        self.active = Some(Leg {
            waypoint,
            best: distance(s, waypoint),
            since: s.millis,
            replans: 0,
        });
        true
    }

    // The ordinary route and every walkable detour failed. Never resume
    // a distant XZ goal by digging forward through an underground aquifer.
    pub(super) fn climb_out(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        plan: &Json,
    ) -> Option<Vec<crate::path::Move>> {
        let (x, z) = self.target?;
        if !(plan.s("kind") == Some("locate")
            && plan.b("freshWorld") == Some(true)
            && plan.b("allowBreak") == Some(true)
            && plan.b("allowPlace") == Some(true)
            && s.integrated
            && s.health >= 14.
            && s.food >= 12
            && s.damage_taken == 0.
            && s.hurt_time == 0
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s
                .entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            && Vec3::new(x - s.pos.x, 0., z - s.pos.z).length() > 48.
            && self.blocked.iter().any(|&p| distance(s, p) < 4.))
        {
            return None;
        }
        vertical::travel_up(s, w)
    }

    // Replans are cumulative over a long route. Only charge them and the
    // 12-second watchdog against the most recent new distance minimum.
    pub(super) fn stalled(&mut self, s: &Snapshot, replans: u32) -> Option<bool> {
        let leg = self.active.as_mut()?;
        let remaining = distance(s, leg.waypoint);
        if remaining + 1. <= leg.best {
            leg.best = remaining;
            leg.since = s.millis;
            leg.replans = replans;
        }
        Some(
            s.millis.saturating_sub(leg.since) >= 12_000 || replans.saturating_sub(leg.replans) > 2,
        )
    }

    pub(super) fn finish(&mut self, s: &Snapshot, failed: bool) -> bool {
        let Some(leg) = self.active.take() else {
            return false;
        };
        if failed {
            for p in [s.feet(), leg.waypoint] {
                if distance(s, p) > 16. {
                    continue;
                }
                if self.blocked.len() == 12 {
                    self.blocked.pop_front();
                }
                self.blocked.push_back(p);
            }
        }
        true
    }

    fn detour(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        dir: Vec3,
        remaining: f64,
        gap: Option<i32>,
    ) -> Option<BlockPos> {
        let start = s.feet();
        if !s.on_ground || s.in_water || s.in_lava || !footing(w, start) {
            return None;
        }
        let cost = |_: &crate::blocks::BlockInfo| None;
        let mut ctx = crate::path::PathContext::new(w, &cost);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 1;
        let mut budget = 10;
        for span in [12_f64, 6.] {
            // For a distant opening approach on the current line, then
            // reassess locally. A preventive turn must still gain ground.
            for angle in [0_f64, 35., -35., 65., -65., 90., -90.] {
                if (angle == 0.) != gap.is_some_and(|d| d > 16)
                    || (gap.is_some() && angle.abs() >= 90.)
                {
                    continue;
                }
                let (sin, cos) = angle.to_radians().sin_cos();
                let offset = Vec3::new(dir.x * cos - dir.z * sin, 0., dir.z * cos + dir.x * sin);
                let q = s.pos.add(offset.scale(span.min(remaining))).block();
                for dy in [0, 1, -1, 2, -2, 3, -3] {
                    let p = q.offset(0, dy, 0);
                    if !footing(w, p) || self.blocked.iter().any(|b| b.dist_sqr(p) < 16) {
                        continue;
                    }
                    if budget == 0 {
                        return None;
                    }
                    budget -= 1;
                    let path = crate::path::plan(&ctx, start, &Goal::Block(p), 320);
                    if path.complete
                        && !path.moves.is_empty()
                        && path.moves.iter().all(|m| {
                            (gap.is_none() || m.to.y >= start.y - 3)
                                && footing(w, m.to)
                                && !s.entities.iter().any(|e| {
                                    e.alive
                                        && (e.hostile || e.fuse_lit || e.targeting_me)
                                        && e.pos.distance_sqr(m.to.center()) < 16.
                                })
                        })
                    {
                        return Some(p);
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn trench(depth: i32, water: bool) -> Sim {
        let mut w = GridWorld::flat();
        for x in 4..=8 {
            for z in -2..=2 {
                for d in 1..=depth {
                    w.set(
                        BlockPos::new(x, 64 - d, z),
                        if water { "water" } else { "air" },
                    );
                }
            }
        }
        Sim::new(w, Vec3::new(0.5, 64., 0.5))
    }

    fn launch(sim: &Sim) -> Json {
        let report = Json::obj().with("target", vec![300.5, 0.5]);
        let mut args = Json::obj()
            .with("x", 128.5)
            .with("z", 0.5)
            .with("allowWater", true);
        assert!(Travel::default().prepare(&sim.snapshot(), &sim.world, &report, &mut args));
        args
    }

    #[test]
    fn solved_route_takes_verified_dry_shoulder_at_deep_opening() {
        let sim = trench(15, false);
        let args = launch(&sim);
        let p = pos_arg(&args).unwrap();
        assert!(p.x > 0 && p.y == 64 && p.z.abs() > 2 && footing(&sim.world, p));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.i("maxFall"), Some(1));
    }

    #[test]
    fn steep_chute_detected_before_the_far_end_of_a_leg() {
        let mut sim = trench(0, false);
        for (x, depth) in [(40, 4), (42, 8), (44, 12)] {
            for d in 1..=depth {
                sim.world.set(BlockPos::new(x, 64 - d, 0), "air");
            }
        }
        assert_eq!(
            opening(&sim.world, sim.pos, Vec3::new(1., 0., 0.), 128.),
            Some(44)
        );
        assert_eq!(pos_arg(&launch(&sim)), Some(BlockPos::new(12, 64, 0)));
    }

    #[test]
    fn solved_leg_rechecks_freshly_loaded_fall_with_dry_shoulder() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = trench(0, false);
            let s = sim.snapshot();
            let start = s.feet();
            let point = |n: i32| start.offset(dx * n, 0, dz * n);
            let dest = point(300).center();
            let report = Json::obj().with("target", vec![dest.x, dest.z]);
            let mut args = Json::obj()
                .with("x", point(128).center().x)
                .with("z", point(128).center().z);
            let mut travel = Travel::default();
            sim.world.limit = 3;
            assert!(travel.prepare(&s, &sim.world, &report, &mut args));
            assert!(args.get("y").is_none());
            sim.world.limit = 160;
            // The last four blocks of this stair are outside the old
            // terrain cache. Three-block drops are individually survivable.
            for n in 4..=8 {
                for d in 1..=3 * (n - 3) {
                    sim.world.set(point(n).offset(0, -d, 0), "air");
                }
            }
            let drop = crate::path::Move {
                from: point(3),
                to: point(4).offset(0, -3, 0),
                kind: crate::path::MoveKind::Fall,
                cost: 1.,
                breaks: vec![],
                place: None,
                sprint: false,
            };
            assert!(travel.avoid_drop(&s, &sim.world, &[drop]));
            assert!(travel.finish(&s, false));
            assert!(travel.prepare(&s, &sim.world, &report, &mut args));
            let q = pos_arg(&args).unwrap();
            assert_eq!(q.y, start.y);
            assert!(dx * (q.x - start.x) + dz * (q.z - start.z) > 0);
            assert!((dx * (q.z - start.z) - dz * (q.x - start.x)).abs() >= 3);
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert_eq!(args.i("maxFall"), Some(1));
        }
    }

    #[test]
    fn long_rock_tunnel_beyond_a_stream_prompts_a_dry_turn_before_entering() {
        let mut sim = trench(3, true);
        let s = sim.snapshot();
        let report = Json::obj().with("target", vec![300.5, 0.5]);
        let mut args = Json::obj().with("x", 128.5).with("z", 0.5);
        let mut travel = Travel::default();
        assert!(travel.prepare(&s, &sim.world, &report, &mut args));
        let mut moves = Vec::new();
        for x in 1..=19 {
            let to = s.feet().offset(x, 0, 0);
            let mut breaks = vec![];
            if x >= 17 {
                for dy in 0..=2 {
                    sim.world.set(to.offset(0, dy, 0), "stone");
                }
                breaks = vec![to.up(), to];
            }
            moves.push(crate::path::Move {
                from: to.offset(-1, 0, 0),
                to,
                kind: if (4..=8).contains(&x) {
                    crate::path::MoveKind::Swim
                } else {
                    crate::path::MoveKind::Traverse
                },
                cost: 1.,
                breaks,
                place: None,
                sprint: false,
            });
        }
        assert!(!travel.avoid_drop(&s, &sim.world, &moves[..18]));
        sim.world.set(s.feet().up().up(), "stone");
        assert!(!travel.avoid_drop(&s, &sim.world, &moves));
        sim.world.set(s.feet().up().up(), "air");
        moves[17].kind = crate::path::MoveKind::Descend;
        assert!(!travel.avoid_drop(&s, &sim.world, &moves));
        moves[17].kind = crate::path::MoveKind::Traverse;
        assert!(travel.avoid_drop(&s, &sim.world, &moves));
        assert!(travel.finish(&s, false));
        assert!(travel.prepare(&s, &sim.world, &report, &mut args));
        let p = pos_arg(&args).unwrap();
        assert!(p.x > 0 && p.z.abs() > 2);
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowWater"), Some(false));
    }

    #[test]
    fn no_interruption_without_dry_landings_or_fresh_solution() {
        let mut sim = trench(0, false);
        let s = sim.snapshot();
        let mut travel = Travel::default();
        let report = Json::obj().with("target", vec![300.5, 0.5]);
        let mut args = Json::obj().with("x", 128.5).with("z", 0.5);
        let mut drop = crate::path::Move {
            from: s.feet(),
            to: s.feet().offset(1, -3, 0),
            kind: crate::path::MoveKind::Fall,
            cost: 1.,
            breaks: vec![],
            place: None,
            sprint: false,
        };
        for dy in 1..=3 {
            sim.world.set(s.feet().offset(1, -dy, 0), "air");
        }
        assert!(!travel.avoid_drop(&s, &sim.world, std::slice::from_ref(&drop)));
        assert!(travel.prepare(&s, &sim.world, &report, &mut args));
        sim.world.set(drop.to, "water");
        assert!(!travel.avoid_drop(&s, &sim.world, std::slice::from_ref(&drop)));
        sim.world.set(drop.to, "air");
        drop.to = drop.to.up();
        assert!(!travel.avoid_drop(&s, &sim.world, std::slice::from_ref(&drop)));
        sim.world.limit = 3;
        drop.to = drop.to.down();
        assert!(!travel.avoid_drop(&s, &sim.world, &[drop]));
    }

    #[test]
    fn dry_exit_before_a_long_bore_requires_real_surface_stock_and_permission() {
        let mut sim = trench(0, false);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "overworld".into();
        s.pos.y = 55.;
        let p = s.feet();
        sim.world.set(p, "air");
        sim.world.set(p.up(), "air");
        s.inventory[0] = Some(crate::snapshot::Item::new("diamond_pickaxe", 1));
        s.inventory[1] = Some(crate::snapshot::Item::new("cobblestone", 9));
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        let report = Json::obj().with("target", vec![300.5, 0.5]);
        let moves = (1..=13)
            .map(|x| {
                let to = p.offset(x, 0, 0);
                crate::path::Move {
                    from: to.offset(-1, 0, 0),
                    to,
                    kind: crate::path::MoveKind::Traverse,
                    cost: 1.,
                    breaks: vec![to.up(), to],
                    place: None,
                    sprint: false,
                }
            })
            .collect::<Vec<_>>();
        for fault in ["none", "water", "short", "denied", "shortage", "roof"] {
            let mut travel = Travel::default();
            let mut args = Json::obj().with("x", 128.5).with("z", 0.5);
            assert!(travel.prepare(&s, &sim.world, &report, &mut args));
            let mut sample = s.clone();
            if fault == "shortage" {
                sample.inventory[1] = None;
            }
            sim.world.set(
                p.offset(1, 4, 0),
                if fault == "water" { "water" } else { "stone" },
            );
            sim.world.set(
                p.offset(0, 13, 0),
                if fault == "roof" { "stone" } else { "air" },
            );
            let leg = if fault == "short" {
                &moves[..12]
            } else {
                &moves[..]
            };
            let plan = stage.clone().with("allowPlace", fault != "denied");
            assert_eq!(
                travel.leave_tunnel(&sample, &sim.world, &plan, leg),
                fault == "none",
                "{fault}"
            );
            if fault == "none" {
                assert!(travel.finish(&s, false));
                assert!(!travel.prepare(&s, &sim.world, &report, &mut args));
                assert!(
                    travel
                        .climb_out(
                            &s,
                            &sim.world,
                            &plan.with("kind", "locate").with("allowBreak", true)
                        )
                        .is_some()
                );
            }
        }
    }

    #[test]
    fn blocked_traveler_requires_affordable_dry_escape_before_climbing() {
        let mut sim = trench(0, false);
        sim.world.ground = 71;
        let mut s = sim.snapshot();
        s.integrated = true;
        s.pos.y = 50.;
        let p = s.feet();
        for z in -1..=3 {
            for y in 0..=1 {
                sim.world.set(p.offset(0, y, z), "air");
            }
        }
        sim.world.set(p.offset(0, -1, -1), "water");
        sim.world.set(p.offset(0, 21, 0), "wildflowers");
        sim.world.set(p.offset(1, 21, 0), "leaf_litter");
        let mut travel = Travel::default();
        travel.target = Some((300., 0.));
        let plan = Json::obj()
            .with("kind", "locate")
            .with("allowBreak", true)
            .with("allowPlace", true)
            .with("freshWorld", true);
        s.inventory[0] = Some(crate::snapshot::Item::new("iron_pickaxe", 1));
        s.inventory[1] = Some(crate::snapshot::Item::new("cobblestone", 21));
        assert!(travel.climb_out(&s, &sim.world, &plan).is_none());
        travel.blocked.push_back(p);
        let leg = travel.climb_out(&s, &sim.world, &plan).unwrap();
        assert_eq!(leg.len(), 4);
        assert!(
            leg.iter()
                .all(|m| m.place == Some(m.from) && m.breaks == [m.to.up()])
        );
        for flag in ["allowBreak", "allowPlace", "freshWorld"] {
            assert!(
                travel
                    .climb_out(&s, &sim.world, &plan.clone().with(flag, false))
                    .is_none()
            );
        }
        for hazard in ["water", "lava", "gravel", "chest"] {
            sim.world.set(p.offset(0, 16, 0), hazard);
            assert!(travel.climb_out(&s, &sim.world, &plan).is_none());
        }
        sim.world.set(p.offset(0, 16, 0), "stone");
        let pick = s.inventory[0].as_mut().unwrap();
        pick.damage = pick.max_damage - 10;
        assert!(travel.climb_out(&s, &sim.world, &plan).is_none());
        s.inventory[0].as_mut().unwrap().damage = 0;
        s.inventory[1] = Some(crate::snapshot::Item::new("cobblestone", 20));
        assert!(travel.climb_out(&s, &sim.world, &plan).is_none());
    }

    #[test]
    fn normal_water_grade_and_unknown_terrain_keep_original_leg() {
        let mut grade = trench(0, false);
        for x in 1..=20 {
            for d in 1..=x {
                grade.world.set(BlockPos::new(x, 64 - d, 0), "air");
            }
        }
        let mut unknown = trench(0, false);
        unknown.world.limit = 3;
        for sim in [trench(2, false), trench(16, true), grade, unknown] {
            let args = launch(&sim);
            assert_eq!(args.f("x"), Some(128.5));
            assert_eq!(args.b("allowWater"), Some(true));
            assert!(args.get("y").is_none());
        }
    }

    #[test]
    fn no_safe_shoulder_does_not_force_a_dry_dead_end() {
        let mut sim = trench(14, false);
        sim.world.limit = 4;
        let args = launch(&sim);
        assert_eq!(args.f("x"), Some(128.5));
        assert!(args.get("y").is_none());
    }
}
