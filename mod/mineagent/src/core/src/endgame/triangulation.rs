//! Java 26.3 EnderEyeItem signals the lower corner of the located block.
//! EyeOfEnder steers toward a point capped at 12 horizontal blocks (+8 Y),
//! then slows and can reverse. Neither yaw nor the final position is a ray.
//! VecDeltaCodec rounds relative updates to 1/4096 block. Client motion
//! between packets is extrapolated, so repeated positions add no evidence.
use super::{BlockPos, BlockView, Json, Snapshot, Vec3};

#[derive(Default)]
pub(super) struct Flight {
    origin: Vec3,
    tick: u64,
    id: Option<i32>,
    seen: Option<u64>,
    samples: Vec<Vec3>,
}

impl Flight {
    pub(super) fn new(origin: Vec3, tick: u64) -> Self {
        Self {
            origin,
            tick,
            ..Self::default()
        }
    }

    pub(super) fn sample(&mut self, s: &Snapshot, w: &dyn BlockView, sight: bool) {
        let Some(age @ 1..=109) = s.tick.checked_sub(self.tick) else {
            return;
        };
        if self.seen == Some(s.tick) {
            return;
        }
        let mut eyes = s.entities.iter().filter(|e| {
            e.alive
                && e.short_kind() == "eye_of_ender"
                && e.pos.is_finite()
                && self.id.is_none_or(|id| id == e.id)
                && e.pos.distance(self.origin) < 24.
                && (self.id.is_some()
                    || (age <= 40 && e.pos.sub(self.origin).horizontal_length() <= 3.))
                && (!sight || crate::combat::line_of_sight(w, s.eye(), e.pos))
        });
        let Some(eye) = eyes.next() else { return };
        if eyes.next().is_some() {
            return;
        }
        self.id = Some(eye.id);
        self.seen = Some(s.tick);
        if self
            .samples
            .last()
            .is_none_or(|p| eye.pos.sub(*p).horizontal_length() > 0.025)
        {
            self.samples.push(eye.pos);
        }
    }

    pub(super) fn pending(&self, now: u64) -> bool {
        let age = now.saturating_sub(self.tick);
        age < 110
            && self
                .seen
                .map_or(age < 40, |t| now.saturating_sub(t) < 4 || age < 80)
    }

    pub(super) fn last(&self) -> Option<Vec3> {
        self.samples.last().copied()
    }

    fn fit(&self) -> Option<Bearing> {
        let points = &self.samples;
        if points.len() < 5 {
            return None;
        }
        // Find the largest straight subset before fitting. Widely separated
        // pairs avoid amplifying rounding in short per-tick displacements.
        let mut best = 0;
        let mut line = None;
        for (i, &a) in points.iter().enumerate() {
            for &b in &points[i + 1..] {
                let d = b.sub(a).horizontal();
                if d.length() < 4. {
                    continue;
                }
                let dir = d.normalize();
                let count = points
                    .iter()
                    .filter(|p| cross(dir, p.sub(a)).abs() < 0.0015)
                    .count();
                if count > best {
                    best = count;
                    line = Some((a, dir));
                }
            }
        }
        let (a, axis) = line?;
        if best < 5 || best * 4 < points.len() * 3 {
            return None;
        }
        let good: Vec<_> = points
            .iter()
            .copied()
            .filter(|p| cross(axis, p.sub(a)).abs() < 0.0015)
            .collect();
        let first = good[0];
        let mean = first.add(
            good.iter()
                .fold(Vec3::ZERO, |sum, p| sum.add(p.sub(first)))
                .scale(1. / best as f64),
        );
        // Principal axis of the centered 2D covariance, oriented by time.
        let (mut xx, mut xz, mut zz) = (0., 0., 0.);
        for p in &good {
            let v = p.sub(mean);
            xx += v.x * v.x;
            xz += v.x * v.z;
            zz += v.z * v.z;
        }
        let angle = (2. * xz).atan2(xx - zz) * 0.5;
        let mut dir = Vec3::new(angle.cos(), 0., angle.sin());
        if dir.dot(good.last()?.sub(first)) < 0. {
            dir = dir.scale(-1.);
        }
        let mut max: f64 = 0.;
        let mut residual = 0.;
        for p in &good {
            let t = dir.dot(p.sub(first));
            if t < max - 1. || t > 14. {
                return None;
            }
            max = max.max(t);
            residual += cross(dir, p.sub(mean)).powi(2);
        }
        if max < 4. || first.sub(self.origin).horizontal_length() > 3. {
            return None;
        }
        let origin = mean.add(dir.scale(dir.dot(first.sub(mean))));
        let scatter = (residual / (best - 2) as f64).sqrt();
        // Approximate three-sigma angular error with a floor for correlated
        // packet interpolation. A poor fit must earn a longer baseline.
        let error = (3. * scatter.max(0.00008) / (xx + zz).sqrt()).max(0.000012);
        Some(Bearing {
            origin: Vec3::new(origin.x, self.origin.y, origin.z),
            dir,
            error,
            samples: best,
        })
    }
}

fn cross(a: Vec3, b: Vec3) -> f64 {
    a.x * b.z - a.z * b.x
}

#[derive(Clone, Copy, Default)]
pub(super) struct Bearing {
    origin: Vec3,
    dir: Vec3,
    error: f64,
    samples: usize,
}

impl Bearing {
    fn tolerance(self, t: f64) -> f64 {
        0.002 + self.error * t
    }

    fn supports(self, p: Vec3) -> bool {
        let v = p.sub(self.origin);
        let t = self.dir.dot(v);
        (0.0..=32768.).contains(&t) && cross(self.dir, v).abs() <= self.tolerance(t)
    }

    fn uncertainty(self, other: Self, p: Vec3) -> Option<f64> {
        let sin = cross(self.dir, other.dir).abs();
        if sin < 0.01 || self.origin.sub(other.origin).horizontal_length() < 32. {
            return None;
        }
        let a = self.tolerance(p.sub(self.origin).horizontal_length());
        let b = other.tolerance(p.sub(other.origin).horizontal_length());
        Some((a + b) / sin)
    }
}

pub(super) enum Baseline {
    Throw,
    Walk(BlockPos),
    Blocked,
}

#[derive(Default)]
struct Traverse {
    attempted: Vec<BlockPos>,
    from: Option<BlockPos>,
    stalled: u8,
    lateral: f64,
    obstructed: Option<BlockPos>,
}

#[derive(Default)]
pub(super) struct Survey {
    pub(super) rays: Vec<Bearing>,
    completed: usize,
    rejected: usize,
    uncertainty: Option<f64>,
    traverse: Traverse,
}

impl Survey {
    #[cfg(test)]
    pub(super) fn with_test_ray(origin: Vec3) -> Self {
        Self {
            rays: vec![Bearing {
                origin,
                dir: Vec3::new(1., 0., 0.),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    pub(super) fn report(&self, target: Option<Vec3>, flight: Option<&Flight>) -> Json {
        Json::obj()
            .with("target", target.map(|p| vec![p.x, p.z]))
            .with("readings", self.completed)
            .with("rejected", self.rejected)
            .with("baselineLegs", self.traverse.attempted.len())
            .with("baselineStalls", self.traverse.stalled)
            .with("lateralBlocks", self.traverse.lateral)
            .with("uncertainty", target.and(self.uncertainty))
            .with("inFlight", flight.is_some())
            .with("samples", flight.map_or(0, |f| f.samples.len()))
            .with(
                "shots",
                self.rays
                    .iter()
                    .map(|b| {
                        Json::obj()
                            .with("origin", vec![b.origin.x, b.origin.z])
                            .with("direction", vec![b.dir.x, b.dir.z])
                            .with("angularErrorRad", b.error)
                            .with("samples", b.samples)
                    })
                    .collect::<Vec<_>>(),
            )
    }

    pub(super) fn obstructed(&mut self, p: BlockPos) {
        self.traverse.obstructed = Some(p);
    }

    // Plan a measurement, never a stronghold. The final solve still
    // requires unique chunk alignment, consensus and bounded uncertainty.
    pub(super) fn baseline(&mut self, s: &Snapshot, w: &dyn BlockView) -> Baseline {
        use crate::path::{Goal, PathContext, plan};
        let Some(&ray) = self.rays.last() else {
            return Baseline::Blocked;
        };
        let f = s.feet();
        if !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || !super::dry(w, f)
        {
            return Baseline::Blocked;
        }
        let side = Vec3::new(-ray.dir.z, 0., ray.dir.x);
        let offset = |p: Vec3| side.dot(p.sub(ray.origin));
        let lateral = offset(s.pos).abs();
        let tr = &mut self.traverse;
        if let Some(start) = tr.from.take() {
            if f.dist_sqr(start) < 9 || lateral < tr.lateral + 2. {
                tr.stalled = tr.stalled.saturating_add(1);
            } else {
                tr.stalled = 0;
            }
        }
        if lateral >= tr.lateral + 3. {
            tr.stalled = 0;
        }
        tr.lateral = lateral;
        // The first flight in the canopy trial had 13 samples and
        // 1.47e-5 rad scatter. Try a shorter crossing on such clean rays.
        // Increase the separation after each inconclusive intersection.
        let desired =
            (48. * (ray.error / 0.00002).max(1.) * 2f64.powi(self.rays.len() as i32 - 1)).min(768.);
        let clear = |p: BlockPos| {
            if tr.obstructed == Some(p) {
                return false;
            }
            let eye = p.bottom_center().add(Vec3::new(0., 1.62, 0.));
            (2..=3).all(|dy| w.block(p.offset(0, dy, 0)).is_some_and(|b| b.is_air()))
                && crate::combat::line_of_sight(
                    w,
                    eye,
                    eye.add(ray.dir.scale(5.)).add(Vec3::new(0., 3., 0.)),
                )
        };
        let usable = lateral >= 35.
            && clear(f)
            && self
                .rays
                .iter()
                .all(|r| s.pos.sub(r.origin).horizontal_length() >= 33.);
        if usable && (lateral >= desired - 1. || tr.stalled >= 2) {
            return Baseline::Throw;
        }
        // Repeated handoffs without movement are not permission to issue
        // the same order indefinitely or throw again from the same place.
        if tr.stalled >= 3 || tr.attempted.len() >= 24 {
            return if usable {
                Baseline::Throw
            } else {
                Baseline::Blocked
            };
        }
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_water = false;
        ctx.allow_sprint = s.food > 6;
        ctx.max_fall = 1;
        let mut best = None;
        let advance = (desired - lateral).clamp(8., 48.);
        // Compare both sides of the ray and oblique detours. Only send a
        // concrete dry stop from the checked prefix, even on partial paths.
        for along in [0., 0.55, -0.55] {
            for sign in [1., -1.] {
                let aim = s
                    .pos
                    .add(side.scale(sign * advance))
                    .add(ray.dir.scale(advance * along))
                    .block();
                let route = plan(&ctx, f, &Goal::Xz { x: aim.x, z: aim.z }, 360);
                for (i, m) in route.moves.iter().take(52).enumerate() {
                    let p = m.to;
                    if !super::dry(w, p)
                        || m.place.is_some()
                        || !m.breaks.is_empty()
                        || s.entities.iter().any(|e| {
                            e.alive
                                && (e.hostile || e.fuse_lit || e.targeting_me)
                                && e.pos.distance_sqr(p.center()) < 36.
                        })
                    {
                        break;
                    }
                    let d = offset(p.bottom_center()).abs();
                    let gain = d - lateral;
                    let launch = d >= desired - 1. && clear(p);
                    let clearing = launch && lateral >= desired - 1. && i < 12;
                    if tr.attempted.iter().any(|q| q.dist_sqr(p) < 25)
                        || (!clearing && (gain < 3. || (i + 1) as f64 > 2. * gain + 6.))
                    {
                        continue;
                    }
                    let score =
                        gain.min(advance) - 0.4 * (i + 1) as f64 + if launch { 24. } else { 0. };
                    if best.is_none_or(|(old, _)| score > old) {
                        best = Some((score, p));
                    }
                }
            }
            if best.is_some_and(|(score, _)| score >= advance * 0.55) {
                break;
            }
        }
        if let Some((_, p)) = best {
            tr.from = Some(f);
            tr.attempted.push(p);
            Baseline::Walk(p)
        } else if usable {
            Baseline::Throw
        } else {
            Baseline::Blocked
        }
    }

    // Default concentric-ring placement uses zero locateOffset, hence a
    // chunk corner. Enumerate along the dominant axis of the latest ray,
    // validating BOTH coordinates against every observation. Never just
    // round a two-line crossing: unrelated targets can cross in front.
    fn solve(&self) -> Option<(Vec3, f64)> {
        let (&last, previous) = self.rays.split_last()?;
        if previous.is_empty() {
            return None;
        }
        let x_major = last.dir.x.abs() >= last.dir.z.abs();
        let (base, step) = if x_major {
            (last.origin.x, last.dir.x)
        } else {
            (last.origin.z, last.dir.z)
        };
        let mut best = None;
        let mut votes = 0;
        let mut ambiguous = false;
        for i in 0..=2048 {
            let major = ((base / 16.).round() + step.signum() * i as f64) * 16.;
            let t = (major - base) / step;
            if t > 32768. {
                break;
            }
            let q = last.origin.add(last.dir.scale(t));
            let p = Vec3::new((q.x / 16.).round() * 16., q.y, (q.z / 16.).round() * 16.);
            if !last.supports(p) {
                continue;
            }
            let mut count = 1;
            let mut error = f64::INFINITY;
            for &b in previous {
                if b.supports(p) {
                    count += 1;
                    if let Some(e) = last.uncertainty(b, p) {
                        error = error.min(e);
                    }
                }
            }
            if count * 2 <= self.rays.len() || count < 2 {
                continue;
            }
            if count > votes {
                votes = count;
                best = Some((p, error));
                ambiguous = false;
            } else if count == votes {
                ambiguous = true;
            }
        }
        best.filter(|(_, e)| !ambiguous && *e <= 12.)
    }

    pub(super) fn finish(&mut self, flight: &Flight) -> Option<(Vec3, bool)> {
        // Timing out after a use request is not evidence that an eye flew.
        if flight.last().is_some() {
            self.completed += 1;
        }
        self.uncertainty = None;
        let Some(ray) = flight.fit() else {
            self.rejected += 1;
            return None;
        };
        self.traverse = Traverse::default();
        if self.rays.len() == 6 {
            self.rays.remove(0);
        }
        self.rays.push(ray);
        if let Some((p, error)) = self.solve() {
            self.uncertainty = Some(error);
            return Some((p, true));
        }
        // Keep increasing lateral separation if rays are nearly parallel,
        // noisy or inconsistent. Retain earlier lines for consensus.
        let side = Vec3::new(-ray.dir.z, 0., ray.dir.x);
        let lateral =
            (112. * (ray.error / 0.00002).max(1.) * 2f64.powi(self.rays.len() as i32 - 1))
                .min(768.);
        Some((
            ray.origin.add(ray.dir.scale(48.)).add(side.scale(lateral)),
            false,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim::GridWorld, snapshot::EntityInfo};

    fn walker(pos: Vec3) -> Snapshot {
        Snapshot {
            in_world: true,
            on_ground: true,
            food: 20,
            health: 20.,
            pos,
            ..Default::default()
        }
    }

    #[test]
    fn canopy_trace_accepts_both_open_stops_without_reaching_nominal_waypoint() {
        let mut survey = Survey {
            rays: vec![Bearing {
                origin: Vec3::new(105.49999002036955, 146., -39.49995948037065),
                dir: Vec3::new(0.9709839043273754, 0., 0.2391448463529296),
                error: 1.4664315899681912e-05,
                samples: 13,
            }],
            ..Default::default()
        };
        let mut w = GridWorld::flat();
        for pos in [
            Vec3::new(128.65, 129., 22.27),
            Vec3::new(136.03746, 105., 73.46686),
        ] {
            w.ground = pos.y as i32;
            assert!(matches!(survey.baseline(&walker(pos), &w), Baseline::Throw));
            assert!(survey.solve().is_none());
        }
    }

    #[test]
    fn avoids_lava_and_bounds_stalled_legs() {
        let s = walker(Vec3::new(0.5, 64., 0.5));
        let mut survey = Survey::with_test_ray(s.pos);
        let mut w = GridWorld::flat();
        for x in -90..=90 {
            w.set(BlockPos::new(x, 63, 1), "minecraft:lava");
        }
        assert!(matches!(survey.baseline(&s,&w), Baseline::Walk(p) if p.z < 0));
        for _ in 0..3 {
            assert!(!matches!(survey.baseline(&s, &w), Baseline::Throw));
        }
        assert!(matches!(survey.baseline(&s, &w), Baseline::Blocked));
        let legs = &survey.traverse.attempted;
        assert!(legs.len() <= 3);
        assert!(legs.iter().enumerate().all(|(i, p)| !legs[..i].contains(p)));
        let moved = walker(Vec3::new(0.5, 64., -48.5));
        assert!(matches!(survey.baseline(&moved, &w), Baseline::Throw));
    }

    #[test]
    fn stalled_side_trip_uses_shorter_valid_separation_but_never_under_a_roof() {
        let s = walker(Vec3::new(0.5, 64., 36.5));
        let mut survey = Survey::with_test_ray(Vec3::new(0.5, 64., 0.5));
        let mut w = GridWorld::flat();
        assert!(matches!(survey.baseline(&s, &w), Baseline::Walk(_)));
        assert!(matches!(survey.baseline(&s, &w), Baseline::Walk(_)));
        assert!(matches!(survey.baseline(&s, &w), Baseline::Throw));
        w.set(s.feet().up().up(), "minecraft:stone");
        assert!(!matches!(survey.baseline(&s, &w), Baseline::Throw));
    }

    // 26.3 EyeOfEnder.updateDeltaMovement in the horizontal plane. Sample
    // at EntityTypes.EYE_OF_ENDER's four-tick cadence with VecDeltaCodec.
    fn simulate(start: Vec3, target: Vec3, phase: usize) -> Flight {
        let mut f = Flight::new(start.add(Vec3::new(0.27, 0., -0.23)), 0);
        let dir = target.sub(start).horizontal().normalize();
        let (mut x, mut speed) = (0_f64, 0_f64);
        for tick in 0..81 {
            x += speed;
            let d = 12. - x;
            speed = (speed.abs() * 0.9975 + d.abs() * 0.0025) * d.signum();
            if d.abs() < 1. {
                speed *= 0.8;
            }
            if tick % 4 != phase {
                continue;
            }
            let p = start.add(dir.scale(x));
            let quant = |v: f64| (v * 4096.).round() / 4096.;
            let q = Vec3::new(quant(p.x), start.y + 1. + x * 0.6, quant(p.z));
            if f.last()
                .is_none_or(|a| a.sub(q).horizontal_length() > 0.025)
            {
                f.samples.push(q);
            }
        }
        f
    }

    #[test]
    fn packet_rounding_all_quadrants_and_world_border() {
        for phase in 0..4 {
            for i in 0..64 {
                let angle = i as f64 * std::f64::consts::TAU / 64.;
                let target = Vec3::new(-29990000., 70., 29990000.);
                let start = target.add(Vec3::new(
                    angle.cos() * 2200. + 0.153,
                    0.,
                    angle.sin() * 2200. - 0.742,
                ));
                let mut survey = Survey::default();
                let (next, solved) = survey.finish(&simulate(start, target, phase)).unwrap();
                assert!(!solved);
                let (answer, solved) = survey
                    .finish(&simulate(next, target, (phase + 1) % 4))
                    .unwrap();
                assert!(solved, "phase {phase} angle {angle}");
                assert_eq!(answer, target);
                assert!(survey.uncertainty.unwrap() < 5.);
            }
        }
    }

    #[test]
    fn long_range_extends_baseline_until_well_conditioned() {
        let target = Vec3::new(14592., 64., -8368.);
        let mut start = Vec3::new(0.123, 64., 0.789);
        let mut survey = Survey::default();
        for i in 0..6 {
            let (p, solved) = survey.finish(&simulate(start, target, i % 4)).unwrap();
            if solved {
                assert!(i >= 2);
                assert_eq!(p, target);
                assert!(survey.uncertainty.unwrap() <= 12.);
                return;
            }
            assert!(survey.uncertainty.is_none());
            start = p;
        }
        panic!("did not resolve distant target");
    }

    #[test]
    fn outlier_survives_as_neither_heading_nor_origin() {
        let start = Vec3::new(-11.55, 75., 17.2);
        let target = Vec3::new(1344., 75., -416.);
        let mut f = simulate(start, target, 0);
        f.samples[0].x += 1.;
        f.samples.last_mut().unwrap().z -= 1.;
        let ray = f.fit().unwrap();
        assert!(ray.supports(target));
        assert_eq!(ray.samples, f.samples.len() - 2);
        f.samples.truncate(4);
        assert!(f.fit().is_none());
        f.samples = vec![start; 32];
        assert!(f.fit().is_none());
        f.samples = (0..20)
            .map(|i| start.add(Vec3::new(i as f64 * 0.5, 0., (i % 2) as f64)))
            .collect();
        assert!(f.fit().is_none());
    }

    #[test]
    fn rejects_parallel_backward_tiny_baselines_and_mixed_targets() {
        let mut survey = Survey::default();
        let a = Vec3::new(0., 64., 0.);
        let t = Vec3::new(2048., 64., 0.);
        survey.finish(&simulate(a, t, 0)).unwrap();
        for (origin, other) in [
            (Vec3::new(100., 64., 0.), t),
            (Vec3::new(100., 64., 1.), t),
            (Vec3::new(0., 64., 30.), t),
            (Vec3::new(100., 64., 100.), Vec3::new(-1024., 64., -768.)),
            (Vec3::new(100., 64., 100.), Vec3::new(2048., 64., 896.)),
        ] {
            let ray = simulate(origin, other, 1).fit().unwrap();
            survey.rays.push(ray);
            assert!(survey.solve().is_none());
            survey.rays.pop();
        }
        // With one inconsistent flight in the history, recover only after
        // a strict majority including the latest reading agrees.
        survey.rays.push(
            simulate(Vec3::new(100., 64., 100.), Vec3::new(2048., 64., 896.), 1)
                .fit()
                .unwrap(),
        );
        let (p, solved) = survey
            .finish(&simulate(Vec3::new(55., 64., -170.), t, 2))
            .unwrap();
        assert!(solved);
        assert_eq!(p, t);
    }

    #[test]
    fn acquisition_needs_one_nearby_eye_and_keeps_its_id() {
        let w = GridWorld::flat();
        let mut f = Flight::new(Vec3::new(0., 64., 0.), 0);
        let eye = |id, x| EntityInfo {
            id,
            kind: "minecraft:eye_of_ender".into(),
            alive: true,
            pos: Vec3::new(x, 65., 0.),
            ..Default::default()
        };
        let mut s = Snapshot {
            tick: 1,
            entities: vec![eye(1, 0.), eye(2, 1.)],
            ..Default::default()
        };
        f.sample(&s, &w, false);
        assert!(f.id.is_none());
        s.entities = vec![eye(3, 10.), eye(4, f64::NAN)];
        f.sample(&s, &w, false);
        assert!(f.id.is_none());
        s.entities.push(eye(5, 0.25));
        f.sample(&s, &w, false);
        assert_eq!(f.id, Some(5));
        for tick in 2..40 {
            s.tick = tick;
            s.entities = vec![eye(2, 0.), eye(5, 0.25)];
            f.sample(&s, &w, false);
        }
        assert_eq!(f.samples.len(), 1);
        assert!(f.pending(79));
        assert!(!f.pending(111));
        let mut survey = Survey::default();
        assert!(survey.finish(&f).is_none());
        assert!(survey.rays.is_empty());
    }
}
