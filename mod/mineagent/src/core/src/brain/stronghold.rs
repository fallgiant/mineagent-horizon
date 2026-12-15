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
        if self.blocked.iter().any(|&p| distance(s, p) < 4.) {
            let Some(p) = self.detour(s, w, delta.normalize(), len) else {
                return false;
            };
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
            for angle in [35_f64, -35., 65., -65., 90., -90.] {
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
                            footing(w, m.to)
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
