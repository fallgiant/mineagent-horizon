//! Elytra point travel. All movement comes from view angles, jump edges and vanilla
//! firework use. Never infer a successful deployment or landing from a key press.
use crate::blocks::BlockView;
use crate::geom::{BlockPos, Vec3, view_vector, yaw_of};
use crate::json::Json;
use crate::snapshot::{Controls, HOTBAR, InvOp, Snapshot};

const ROCKET: &str = "minecraft:firework_rocket";
const MIN_WEAR: u32 = 8;

fn wear(s: &Snapshot) -> u32 {
    s.item(38)
        .filter(|i| i.short() == "elytra" && i.count > 0)
        .and_then(|i| i.durability_left())
        .unwrap_or(0)
}

fn rocket_slot(s: &Snapshot) -> Option<usize> {
    HOTBAR
        .into_iter()
        .find(|&i| s.item(i).is_some_and(|it| it.id == ROCKET && it.count > 0))
}

fn clear(world: &dyn BlockView, p: BlockPos) -> bool {
    world
        .block(p)
        .is_some_and(|b| b.passable() && !b.is_water() && !b.id.ends_with("_portal"))
}

// Test the swept glider's width and headroom, including at chunk boundaries.
// Sampling more finely than a block catches diagonal crossings.
fn corridor(world: &dyn BlockView, from: Vec3, delta: Vec3) -> bool {
    if delta.length_sqr() > 64. * 64. {
        return false;
    }
    let steps = (delta.length() * 1.5).ceil() as i32;
    (1..=steps).all(|i| {
        let p = from.add(delta.scale(i as f64 / steps as f64));
        let lo = p.sub(Vec3::new(0.33, 0., 0.33)).block();
        let hi = p.add(Vec3::new(0.33, 0.8, 0.33)).block();
        (lo.x..=hi.x).all(|x| (lo.z..=hi.z).all(|z| (lo.y..=hi.y).all(|y| clear(world, BlockPos::new(x, y, z)))))
    })
}

fn pad(world: &dyn BlockView, p: BlockPos) -> bool {
    world.block(p.down()).is_some_and(|b| b.full() && b.standable()) && clear(world, p) && clear(world, p.up())
}

// Prefer a dry patch with room for an imprecise touchdown. Never pick a cave
// underneath a roof. Limit column scans to keep emergency replanning bounded.
fn landing(world: &dyn BlockView, pos: Vec3, yaw: f32) -> Option<Vec3> {
    for angle in [0., 45., -45., 90., -90., 180.] {
        let dir = view_vector(yaw + angle, 0.);
        for range in [12., 5., 0.] {
            if range == 0. && angle != 0. {
                continue;
            }
            let mut p = pos.add(dir.scale(range)).block();
            for _ in 0..48 {
                if !clear(world, p) {
                    break;
                }
                if !clear(world, p.down()) {
                    if [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
                        .iter()
                        .all(|&(x, z)| pad(world, p.offset(x, 0, z)))
                        && corridor(world, pos, p.bottom_center().sub(pos))
                    {
                        return Some(p.bottom_center());
                    }
                    break;
                }
                p = p.down();
            }
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct Flight {
    goal: Vec3,
    dimension: String,
    reserve: u32,
    rockets: u32,
    boosts: u32,
    cooldown: u32,
    ticks: u32,
    phase: &'static str,
    emergency: Option<&'static str>,
    site: Option<Vec3>,
    done: bool,
    flown: bool,
    jump: bool,
    deploy_ticks: u32,
    swapped: bool,
    refill_tick: Option<u32>,
    distance: f64,
    best: f64,
    stalled: u32,
}

impl Flight {
    pub fn start(s: &Snapshot, a: &Json) -> Result<Self, String> {
        let coord = |key, limit: f64| {
            a.f(key)
                .filter(|v| v.abs() <= limit)
                .ok_or_else(|| format!("invalid or missing {key}"))
        };
        let goal = Vec3::new(coord("x", 29_999_984.)?, coord("y", 2048.)?, coord("z", 29_999_984.)?);
        let reserve = match a.get("reserve") {
            None => 0,
            Some(v) => v
                .as_f64()
                .filter(|n| n.fract() == 0. && (0.0..=u32::MAX as f64).contains(n))
                .ok_or("reserve must be a nonnegative integer")? as u32,
        };
        if !s.in_world || s.dead || s.vehicle.is_some() || s.in_water || s.in_lava || s.screen_open {
            return Err("elytra requires a live, unmounted player in open air with menus closed".into());
        }
        if wear(s) <= 1 || (!s.gliding && wear(s) <= MIN_WEAR) {
            return Err("equip a serviceable elytra in the chest slot".into());
        }
        let rockets = s.count(ROCKET);
        let distance = goal.distance(s.pos);
        if s.on_ground
            && distance > 3.
            && (rockets <= reserve || !(0..36).any(|i| s.item(i).is_some_and(|it| it.id == ROCKET && it.count > 0)))
        {
            return Err("ground launch requires a rocket above reserve in inventory".into());
        }
        Ok(Self {
            goal,
            dimension: s.dimension.clone(),
            reserve,
            rockets,
            boosts: 0,
            cooldown: 0,
            ticks: 0,
            phase: "ready",
            emergency: None,
            site: None,
            done: false,
            flown: s.gliding,
            jump: false,
            deploy_ticks: 0,
            swapped: false,
            refill_tick: None,
            distance,
            best: distance,
            stalled: 0,
        })
    }

    pub fn status(&self) -> Json {
        Json::obj()
            .with("phase", self.phase)
            .with("finished", self.done)
            .with("arrived", self.phase == "arrived")
            .with("target", self.goal.arr())
            .with("distance", self.distance)
            .with("ticks", self.ticks)
            .with("rockets", self.rockets)
            .with("reserve", self.reserve)
            .with("boosts", self.boosts)
            .with("emergency", self.emergency)
            .with("landing", self.site.map(Vec3::arr))
    }

    pub fn finished(&self) -> bool {
        self.done
    }

    fn finish(&mut self, phase: &'static str) -> Controls {
        self.phase = phase;
        self.done = true;
        Controls::idle()
    }

    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Controls {
        if self.done {
            return Controls::idle();
        }
        if !s.in_world
            || s.dead
            || s.dimension != self.dimension
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || !s.vel.is_finite()
        {
            return self.finish("interrupted");
        }
        self.ticks += 1;
        self.rockets = s.count(ROCKET);
        self.cooldown = self.cooldown.saturating_sub(1);
        self.distance = self.goal.distance(s.pos);
        if s.in_water || s.in_lava {
            return self.finish("in_fluid");
        }
        if s.on_ground {
            if self.distance <= 3. && self.emergency.is_none() {
                return self.finish("arrived");
            }
            if self.flown {
                return self.finish(if self.emergency.is_some() {
                    "emergency_landed"
                } else {
                    "landed_short"
                });
            }
        }
        if wear(s) <= 1 {
            return self.finish("elytra_unavailable");
        }
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let delta = self.goal.sub(s.pos);
        let yaw = yaw_of(delta);
        c.yaw = Some(yaw);
        c.pitch = Some(-34.);
        if !s.gliding {
            self.deploy_ticks += 1;
            if self.deploy_ticks > 60 {
                return self.finish("deployment_failed");
            }
            if s.on_ground {
                if wear(s) <= MIN_WEAR || self.rockets <= self.reserve {
                    return self.finish("launch_unavailable");
                }
                if self.goal.y < world.min_y() as f64 || self.goal.y >= world.max_y() as f64 {
                    return self.finish("invalid_altitude");
                }
                if rocket_slot(s).is_none() {
                    self.phase = "preparing";
                    if !self.swapped && !s.screen_open {
                        if let Some(index) =
                            (9..36).find(|&i| s.item(i).is_some_and(|it| it.id == ROCKET && it.count > 0))
                        {
                            c.inventory.push(InvOp::Swap {
                                index,
                                hotbar: s.selected,
                            });
                            self.swapped = true;
                        }
                    }
                    return c;
                }
                if s.screen_open {
                    return c;
                }
                let dir = view_vector(yaw, 0.);
                if !(1..=3).all(|h| corridor(world, s.pos.add(Vec3::new(0., h as f64, 0.)), dir.scale(3.)))
                    || !clear(world, s.feet().up().up())
                    || !clear(world, s.feet().up().up().up())
                {
                    return self.finish("launch_blocked");
                }
                self.phase = "launch";
                c.jump = true;
            } else {
                self.phase = "deploy";
                // Release after the ground jump, then pulse as soon as falling.
                c.jump = s.vel.y <= 0. && !self.jump;
            }
            self.jump = c.jump;
            c.forward = 1.;
            c.sprint = true;
            c.select = rocket_slot(s).map(|i| i as u8);
            return c;
        }
        self.jump = false;
        self.deploy_ticks = 0;
        if self.distance + 1. < self.best {
            self.best = self.distance;
            self.stalled = 0
        } else {
            self.stalled += 1
        }
        let speed = s.vel.horizontal_length();
        let range = delta.horizontal_length();
        let height = -delta.y;
        let fuel = self.rockets > self.reserve && rocket_slot(s).is_some();
        // A spent first stack should not force a diversion while spare
        // rockets are in storage. Fill ONLY an observed empty selected
        // slot, retaining normal steering throughout the acknowledgement.
        // Never repeat an unconfirmed swap (it could undo a late receipt).
        if fuel {
            self.refill_tick = None;
        } else if self.refill_tick.is_none()
            && self.rockets > self.reserve
            && self.emergency.is_none()
            && self.stalled <= 240
            && wear(s) > MIN_WEAR
            && !s.on_ground && !s.on_fire && s.hurt_time == 0 && s.damage_taken == 0.
            && s.vehicle_id.is_none() && !s.eye_in_water
            && !s.screen_open && s.menu.is_none() && !s.using_item && !s.blocking
            && s.selected < 9 && s.inventory.len() >= 36 && s.held().is_none()
            && s.action_errors.is_empty()
            && range > (height * 4. + 16.).clamp(32., 90.)
            && speed >= 0.35 && s.vel.y >= -0.35
            && let Some(index) = (9..36).find(|&i| s.item(i).is_some_and(|it| it.id == ROCKET && it.count > 0))
            && corridor(world, s.pos, Vec3::new(0., -5., 0.))
            && corridor(world, s.pos, s.vel.scale(6.))
            && corridor(world, s.pos, s.vel.scale(8.).add(Vec3::new(0., -3., 0.)))
            && corridor(world, s.pos, view_vector(yaw, 0.).scale((speed * 12.).clamp(8., 28.)))
        {
            c.inventory.push(InvOp::Swap { index, hotbar: s.selected });
            self.refill_tick = Some(self.ticks);
        }
        let pending = self.refill_tick.is_some_and(|tick| self.ticks - tick < 6)
            && s.held().is_none() && self.rockets > self.reserve && s.action_errors.is_empty();
        let reason = if wear(s) <= MIN_WEAR {
            Some("low_durability")
        } else if self.stalled > 240 {
            Some("no_progress")
        } else if range < 24. && height.abs() < 24. && !pad(world, self.goal.block()) {
            Some("unsafe_destination")
        } else if !fuel && !pending && self.cooldown == 0 && range > height.max(0.) * 7. + speed * 42. + 8. {
            Some("rocket_reserve")
        } else {
            None
        };
        let newly_diverted = self.emergency.is_none() && reason.is_some();
        if newly_diverted {
            self.emergency = reason;
        }
        if newly_diverted || (self.emergency.is_some() && self.ticks % 10 == 0) {
            if self.site.is_some_and(|p| !pad(world, p.block())) {
                self.site = None
            }
            if self.site.is_none() {
                self.site = landing(world, s.pos, if speed > 0.2 { yaw_of(s.vel) } else { yaw });
            }
        }

        let target = self.site.unwrap_or(self.goal);
        let offset = target.sub(s.pos);
        let dist = offset.horizontal_length();
        let above = -offset.y;
        let launching = self.boosts == 0 && dist > 6. && above < 2. && speed < 0.5;
        let approach =
            self.emergency.is_some() || (!launching && above >= -1. && dist < (above * 4. + 16.).clamp(20., 90.));
        self.flown = true;
        let heading = yaw_of(offset);
        let dir = view_vector(heading, 0.);
        let look = (speed * 12.).clamp(8., 28.);
        let ahead = dir.scale(look.min(dist));
        let mut drift = s.vel.scale(6.);
        // Allow contact with the intended floor but probe descending paths
        // for intervening ridges, and ascending paths for ceilings.
        if drift.y < 0. {
            drift.y = drift.y.max(-above.max(0.));
        }
        // Check both inertia and intended course. A clear line to the goal
        // alone does not imply that a fast turn clears a wall.
        let blocked = !corridor(world, s.pos, ahead) || !corridor(world, s.pos, drift);
        // A low destination may be hundreds of blocks beyond a plateau.
        // Maintain clearance over local terrain independently of destination Y.
        let low = !approach
            && [s.pos, s.pos.add(ahead.scale(0.5))]
                .iter()
                .any(|p| (1..=5).any(|h| !clear(world, p.block().offset(0, -h, 0))));
        let climbing = above < -1. || low || (!approach && above < 12.);
        let need_boost = !approach
            && fuel
            && self.cooldown == 0
            && ((speed < 0.72 && above < 16.) || (climbing && s.vel.y < 0.1 && (speed < 0.85 || above < 5. || low)));
        let mut pitch = if climbing && (need_boost || self.cooldown > 18) {
            -34.
        } else if climbing && speed > 1. {
            -10.
        } else {
            1.
        };
        c.yaw = Some(heading);
        self.phase = if pending { "refilling" } else { "cruise" };
        if approach {
            self.phase = if self.emergency.is_none() {
                "approach"
            } else if self.site.is_some() {
                "emergency_landing"
            } else {
                "seeking_ground"
            };
            pitch = if self.site.is_none() && self.emergency.is_some() {
                4.
            } else if dist < speed * 5. + 1. && above > 0.5 {
                // Oppose horizontal momentum while shedding excess height.
                if speed > 0.1 {
                    c.yaw = Some(yaw_of(s.vel.scale(-1.)))
                }
                24.
            } else {
                (above.atan2(dist.max(1.)).to_degrees() as f32 * 0.7).clamp(-8., 32.)
            };
            if above < 2.5 && (speed > 0.85 || s.vel.y < -0.35) {
                pitch = -14.
            }
        }
        if blocked {
            self.phase = "avoid";
            let up = Vec3::new(0., look * 0.8, 0.);
            if corridor(world, s.pos, dir.scale(look).add(up)) && corridor(world, s.pos, Vec3::new(0., 3., 0.)) {
                pitch = -42.;
            } else {
                pitch = 0.;
                c.yaw = Some(
                    [65., -65., 110., -110., 180.]
                        .into_iter()
                        .map(|a| heading + a)
                        .find(|&a| corridor(world, s.pos, view_vector(a, 0.).scale(look)))
                        .unwrap_or(heading + 180.),
                );
            }
        } else if need_boost
            && !s.screen_open
            && !s.using_item
            && corridor(world, s.pos, view_vector(heading, pitch).scale(18.))
        {
            if s.held().is_some_and(|i| i.id == ROCKET && i.count > 0) {
                c.use_click = true;
                self.boosts += 1;
                self.cooldown = 36;
                self.phase = "boost";
            } else {
                c.select = rocket_slot(s).map(|i| i as u8)
            }
        }
        c.pitch = Some(pitch);
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Item;

    fn setup(z: f64) -> (Snapshot, GridWorld, Json) {
        let w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.inventory[38] = Some(Item::new("elytra", 1));
        s.inventory[2] = Some(Item::new("firework_rocket", 8));
        (
            s,
            w,
            Json::obj()
                .with("x", 0.5)
                .with("y", 64.)
                .with("z", z)
                .with("reserve", 2),
        )
    }

    #[test]
    fn preflight() {
        let (mut s, w, a) = setup(120.);
        for bad in [
            a.clone().with("reserve", -1),
            a.clone().with("reserve", 2.1),
            a.clone().with("reserve", 8),
            a.clone().with("x", "NaN"),
            Json::obj(),
        ] {
            assert!(Flight::start(&s, &bad).is_err());
        }
        s.inventory.swap(2, 12);
        let mut f = Flight::start(&s, &a).unwrap();
        assert_eq!(f.tick(&s, &w).inventory, vec![InvOp::Swap { index: 12, hotbar: 0 }]);
        assert!(f.tick(&s, &w).inventory.is_empty());
        s.inventory[38].as_mut().unwrap().damage = 431;
        assert!(Flight::start(&s, &a).is_err());
        s.inventory[38] = None;
        assert!(Flight::start(&s, &a).is_err());
    }

    #[test]
    fn launch_requires_headroom_and_deployment_edges() {
        let (mut s, mut w, a) = setup(120.);
        let mut f = Flight::start(&s, &a).unwrap();
        w.set(s.feet().up().up(), "stone");
        assert!(!f.tick(&s, &w).jump);
        assert!(f.finished());
        w.set(s.feet().up().up(), "air");
        let mut f = Flight::start(&s, &a).unwrap();
        let c = f.tick(&s, &w);
        assert!(c.jump && c.sprint && c.select == Some(2) && !c.use_click);
        s.on_ground = false;
        s.vel.y = 0.3;
        assert!(!f.tick(&s, &w).jump);
        s.vel.y = -0.03;
        s.pos.y += 1.;
        assert!(f.tick(&s, &w).jump);
        assert!(!f.tick(&s, &w).jump);
        s.gliding = true;
        let c = f.tick(&s, &w);
        assert!(!c.use_click && c.select == Some(2));
        s.selected = 2;
        let c = f.tick(&s, &w);
        assert!(c.use_click && c.pitch.unwrap() < 0.);
        for _ in 0..35 {
            assert!(!f.tick(&s, &w).use_click)
        }
        s.inventory[2].as_mut().unwrap().count = 2;
        assert!(!f.tick(&s, &w).use_click);
        assert_eq!(f.emergency, Some("rocket_reserve"));
        assert!(f.site.is_some());
        s.on_ground = true;
        s.gliding = false;
        f.tick(&s, &w);
        assert_eq!(f.phase, "emergency_landed");
        assert_eq!(f.tick(&s, &w), Controls::idle());
    }

    #[test]
    fn empty_hotbar_refills_once_before_resuming_boosts_or_diverting() {
        let (mut s, w, a) = setup(180.);
        s.gliding = true;
        s.on_ground = false;
        s.pos.y = 72.;
        s.vel = Vec3::new(0., -0.05, 0.6);
        s.selected = 2;
        s.inventory.swap(2, 12);
        let mut f = Flight::start(&s, &a).unwrap();
        let c = f.tick(&s, &w);
        assert_eq!(c.inventory, vec![InvOp::Swap { index: 12, hotbar: 2 }]);
        assert!(!c.use_click && f.emergency.is_none());
        for _ in 0..5 {
            let c = f.tick(&s, &w);
            assert!(c.inventory.is_empty() && !c.use_click && f.emergency.is_none());
        }
        assert!(f.tick(&s, &w).inventory.is_empty());
        assert_eq!(f.emergency, Some("rocket_reserve"));

        let mut f = Flight::start(&s, &a).unwrap();
        assert_eq!(f.tick(&s, &w).inventory.len(), 1);
        s.inventory.swap(2, 12);
        let c = f.tick(&s, &w);
        assert!(c.inventory.is_empty() && c.use_click && f.emergency.is_none());
    }

    #[test]
    fn never_restock_on_approach_under_pressure_or_over_an_unsafe_corridor() {
        let (mut s, mut w, a) = setup(180.);
        s.gliding = true;
        s.on_ground = false;
        s.pos.y = 72.;
        s.vel = Vec3::new(0., -0.05, 0.6);
        s.selected = 2;
        s.inventory.swap(2, 12);
        for change in 0..8 {
            let mut shot = s.clone();
            let mut f = Flight::start(&s, &a).unwrap();
            match change {
                0 => shot.using_item = true,
                1 => shot.screen_open = true,
                2 => shot.inventory[2] = Some(Item::new("iron_sword", 1)),
                3 => shot.hurt_time = 1,
                4 => shot.inventory[12].as_mut().unwrap().count = 2,
                5 => shot.pos.z = 160.,
                6 => shot.pos.y = 66.,
                _ => w.set(BlockPos::new(0, 72, 4), "stone"),
            }
            let c = f.tick(&shot, &w);
            assert!(c.inventory.is_empty() && !c.use_click, "unsafe refill {change}");
        }
    }

    #[test]
    fn hazards_and_unloaded_chunks_inhibit_boosts() {
        let (mut s, mut w, a) = setup(120.);
        s.on_ground = false;
        s.gliding = true;
        s.selected = 2;
        s.pos.y = 72.;
        s.vel.z = 0.6;
        for y in 72..96 {
            w.set(BlockPos::new(0, y, 4), "stone");
        }
        let mut f = Flight::start(&s, &a).unwrap();
        let c = f.tick(&s, &w);
        assert!(!c.use_click && c.yaw.unwrap().abs() > 45.);
        w.blocks.clear();
        w.limit = 5;
        assert!(!f.tick(&s, &w).use_click);
        assert_eq!(f.phase, "avoid");
        w.limit = 200;
        s.vel = Vec3::new(1., -0.33, 0.);
        w.set(BlockPos::new(4, 70, 0), "lava");
        f.tick(&s, &w);
        assert_eq!(f.phase, "avoid");
    }

    #[test]
    fn diverts_from_lava_and_waits_for_ground() {
        let (mut s, mut w, a) = setup(12.5);
        s.on_ground = false;
        s.gliding = true;
        s.pos.y = 70.;
        let mut f = Flight::start(&s, &a).unwrap();
        w.set(BlockPos::new(0, 63, 12), "lava");
        assert!(!f.tick(&s, &w).use_click);
        assert_eq!(f.emergency, Some("unsafe_destination"));
        assert_ne!(f.site.unwrap().block(), f.goal.block());
        w.blocks.clear();
        let mut f = Flight::start(&s, &a).unwrap();
        s.pos = f.goal.add(Vec3::new(0., 0.5, 0.));
        assert!(!f.tick(&s, &w).use_click && !f.finished());
        s.on_ground = true;
        f.tick(&s, &w);
        assert_eq!(f.phase, "arrived");
    }
    #[test]
    fn plateau_launch_and_critical_wear() {
        let (mut s, w, a) = setup(300.);
        s.gliding = true;
        s.on_ground = false;
        s.pos.y += 1.;
        s.selected = 2;
        let mut f = Flight::start(&s, &a.with("y", 12.)).unwrap();
        let c = f.tick(&s, &w);
        assert!(c.use_click && c.pitch.unwrap() < 0.);
        s.inventory[38].as_mut().unwrap().damage = 426;
        assert!(!f.tick(&s, &w).use_click);
        assert_eq!(f.emergency, Some("low_durability"));
        assert!(f.site.is_some());
        s.dimension = "other".into();
        assert_eq!(f.tick(&s, &w), Controls::idle());
        assert_eq!(f.phase, "interrupted");
    }

    // Closed-loop smoke test with simplified Elytra lift, drag and rocket thrust.
    #[test]
    fn powered_glides() {
        for distance in [8., 12., 16., 20., 24., 32., 40., 100., 150., 200., 256., 512.] {
            let (mut s, w, a) = setup(distance + 0.5);
            s.inventory[2].as_mut().unwrap().count = 2 + (distance / 200.).ceil() as u32;
            s.pos.y += 1.1;
            s.gliding = true;
            s.on_ground = false;
            s.selected = 2;
            s.vel.z = 0.29;
            let mut f = Flight::start(&s, &a).unwrap();
            let mut burn = 0;
            for _ in 0..600 {
                let c = f.tick(&s, &w);
                if f.finished() {
                    break;
                }
                if c.use_click {
                    burn = 15;
                    s.inventory[2].as_mut().unwrap().count -= 1;
                }
                let pitch = c.pitch.unwrap();
                let view = view_vector(c.yaw.unwrap(), pitch);
                let dir = view.horizontal().normalize();
                let v = &mut s.vel;
                let speed = v.horizontal_length();
                let lift = view.horizontal_length().powi(2);
                v.y += -0.08 + lift * 0.06;
                if v.y < 0. {
                    let d = -v.y * 0.1 * lift;
                    *v = v.add(dir.scale(d));
                    v.y += d;
                }
                if pitch < 0. {
                    let d = speed * view.y * 0.04;
                    *v = v.sub(dir.scale(d));
                    v.y += d * 3.2;
                }
                *v = v.add(dir.scale(speed).sub(v.horizontal()).scale(0.1)).scale(0.99);
                v.y *= 0.99;
                if burn > 0 {
                    *v = v.scale(0.5).add(view.scale(0.95));
                    burn -= 1;
                }
                s.pos = s.pos.add(*v);
                if s.pos.y <= 64. {
                    s.pos.y = 64.;
                    s.on_ground = true;
                    s.gliding = false;
                }
            }
            assert_eq!(f.phase, "arrived", "distance {distance}: {:?}", f.status());
            assert!(f.boosts <= (distance / 200.).ceil() as u32);
        }
    }
}
