//! Campaign-local recovery for solved surface travel. The survey remains
//! authoritative for the destination, including after a successful detour.
use super::*;

#[derive(Default)]
pub(super) struct Travel {
    target: Option<(f64, f64)>,
    active: Option<Leg>,
    blocked: VecDeque<BlockPos>,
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

impl Travel {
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
        let gap = (!blocked && s.on_ground && !s.in_water && len > 16. && footing(w, s.feet()))
            .then(|| opening(w, s.pos, dir, len))
            .flatten();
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
