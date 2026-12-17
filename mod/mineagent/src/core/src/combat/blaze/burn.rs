//! The ordinary fire reflex has no extinguishing action on dry Nether
//! ground. Use that idle time to leave an exposed blaze firing lane.
use super::*;

#[derive(Default)]
pub(super) struct Escape {
    origin: Option<(u64, Vec3)>,
    lane: Option<(Vec3, u64)>,
    next: u64,
    shot: Option<u64>,
    aimed: Option<u64>,
}

fn footprint(w: &dyn BlockView, start: Vec3, at: Vec3) -> bool {
    [-0.31, 0.31].into_iter().all(|x| {
        [-0.31, 0.31].into_iter().all(|z| {
            let p = at.add(Vec3::new(x, 0., z)).block();
            w.block(p.down())
                .is_some_and(|b| b.full() && b.standable() && !b.falls && !b.id.ends_with("ice"))
                && w.block(p.up()).is_some_and(|b| b.is_air())
                && w.block(p).is_some_and(|b| {
                    b.is_air()
                        || matches!(b.id.as_str(), "fire" | "soul_fire")
                            && (start.x - p.center().x).abs() < 0.81
                            && (start.z - p.center().z).abs() < 0.81
                            && (at.x - p.center().x).abs() >= (start.x - p.center().x).abs()
                            && (at.z - p.center().z).abs() >= (start.z - p.center().z).abs()
                })
        })
    })
}

fn clear(s: &Snapshot, w: &dyn BlockView, dir: Vec3, steps: i32) -> bool {
    (1..=steps).all(|i| {
        let p = s.pos.add(dir.scale(i as f64 * 0.25));
        footprint(w, s.pos, p) && footprint(w, s.pos, p.add(s.vel.horizontal().scale(2.)))
    })
}

fn lane(s: &Snapshot, w: &dyn BlockView, blaze: &EntityInfo) -> Option<Vec3> {
    let mut best = None;
    for dir in [
        Vec3::new(1., 0., 0.),
        Vec3::new(-1., 0., 0.),
        Vec3::new(0., 0., 1.),
        Vec3::new(0., 0., -1.),
    ] {
        if s.pos.sub(blaze.pos).dot(dir) < -0.1 {
            continue;
        }
        // Truncate before the first unknown, void, flame or occupied cell.
        let mut run = 0;
        for i in 1..=24 {
            let p = s.pos.add(dir.scale(i as f64 * 0.5));
            if !footprint(w, s.pos, p)
                || s.entities.iter().any(|e| {
                    e.alive
                        && e.id != blaze.id
                        && (e.hostile || e.targeting_me || e.fuse_lit || e.short_kind() == "piglin")
                        && e.pos.distance_sqr(p) < 25.
                })
            {
                break;
            }
            run = i;
        }
        if run < 7 || !clear(s, w, dir, 8) {
            continue;
        }
        let end = s.pos.add(dir.scale(run as f64 * 0.5 - 1.));
        let score = end.distance(blaze.pos)
            + if line_of_sight(w, end.add(Vec3::new(0., 1.6, 0.)), blaze.eye()) {
                0.
            } else {
                12.
            };
        if best.is_none_or(|(value, _)| score > value) {
            best = Some((score, dir));
        }
    }
    best.map(|(_, dir)| dir).or_else(|| wall_exit(s, w, blaze))
}

// A runner pressed against solid cover can fit with a 0.30 half-width
// while the 0.31 safety sweep clips the wall on every parallel sample.
// Angle slightly inward for one short leg. Never shrink the sweep or
// treat the edge of a platform, a flame or an unknown cell as a wall.
fn wall_exit(s: &Snapshot, w: &dyn BlockView, blaze: &EntityInfo) -> Option<Vec3> {
    let feet = s.feet();
    let offset = s.pos.sub(feet.bottom_center());
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let normal = Vec3::new(x as f64, 0., z as f64);
        let wall = feet.offset(x, 0, z);
        if !(0.19..=0.200001).contains(&offset.dot(normal))
            || ![wall, wall.up()].into_iter().all(|p| {
                w.block(p).is_some_and(|b| {
                    b.full()
                        && !b.falls
                        && !b.dangerous
                        && !b.unsafe_floor
                        && b.fluid == crate::blocks::Fluid::None
                })
            })
        {
            continue;
        }
        for side in [-1., 1.] {
            let dir = Vec3::new(normal.z * side, 0., -normal.x * side)
                .sub(normal.scale(0.10))
                .normalize();
            if s.pos.sub(blaze.pos).dot(dir) < 0.5 || !clear(s, w, dir, 16) {
                continue;
            }
            if s.entities.iter().any(|e| {
                e.alive
                    && e.id != blaze.id
                    && (e.hostile || e.targeting_me || e.fuse_lit || e.short_kind() == "piglin")
                    && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos.add(dir.scale(2.))) < 49.)
            }) {
                continue;
            }
            return Some(dir);
        }
    }
    None
}

// At a trench or a corner, the long side of the safe floor may initially
// point slightly towards the shooter. A shallow diagonal can increase
// separation immediately and unlock the straight corridor a few ticks later.
// Only a fire escape can take this fallback, never a voluntary approach.
fn angled_exit(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<Vec3> {
    let away = s.pos.sub(e.pos);
    if away.length_sqr() > 36. || !isolated(s, e) {
        return None;
    }
    for (x, z) in [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)] {
        let along = Vec3::new(x, 0., z);
        let side = Vec3::new(z, 0., -x);
        if !(-1.0..-0.1).contains(&away.dot(along)) {
            continue;
        }
        let dir = along
            .add(side.scale(away.dot(side).signum() / 3.))
            .normalize();
        if away.dot(dir) > 0.15 && clear(s, w, dir, 16) {
            return Some(dir);
        }
    }
    None
}

fn isolated(s: &Snapshot, e: &EntityInfo) -> bool {
    s.automatic_threat(e)
        && !s.entities.iter().any(|other| {
            other.id != e.id
                && other.alive
                && (other.hostile
                    || other.fuse_lit
                    || other.targeting_me
                    || other.short_kind() == "piglin"
                    || other.custom_named
                    || other.tamed)
                && (!other.pos.is_finite() || other.pos.distance_sqr(s.pos) < 16. * 16.)
        })
}

impl Combat {
    // A bank order holds its verified footing even through a hover,
    // missed crosshair or cooldown. It cannot fall through to pursuit.
    pub(in crate::combat) fn bank_counter(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        e: &EntityInfo,
    ) -> Controls {
        let mut c = Controls {
            active: true,
            sneak: true,
            ..Controls::idle()
        };
        self.movement = "blaze_bank";
        let shot = incoming(s, w);
        if shot.is_some() {
            self.volley.last_seen = Some(s.tick);
        }
        if self
            .volley
            .last_seen
            .is_none_or(|t| s.tick.saturating_sub(t) > 8)
            && self.burn_counter(s, w, e, &mut c)
        {
            self.state = if c.attack_click {
                "bank_counter"
            } else {
                "bank_aim"
            };
        } else {
            self.cover_wait(s, w, &mut c, shot.unwrap_or_else(|| e.eye()));
            self.state = "bank_guard";
        }
        c
    }

    // Fire owns arbitration, so ordinary combat cannot swing until the
    // burn ends. When boxed in between salvos, use the already-held melee
    // weapon against the one exposed shooter. Never pursue or jump here.
    fn burn_counter(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        e: &EntityInfo,
        c: &mut Controls,
    ) -> bool {
        if self
            .order
            .as_ref()
            .is_some_and(|o| !matches!(&o.target,TargetSpec::Entity(id) if *id==e.uuid))
            || !isolated(s, e)
            || !e.vel.is_finite()
            || e.uuid.is_empty()
            || s.vel.horizontal_length() > 0.12
            || s.attack_strength < 0.95
            || !(0.5..=0.8).contains(&e.width)
            || !(1.6..=2.).contains(&e.height)
            || !w
                .block(s.feet().down())
                .is_some_and(|b| b.standable() && !b.falls)
        {
            return false;
        }
        let Some(weapon) = s.held().filter(|i| {
            i.count > 0
                && i.durability_left() != Some(0)
                && (i.short().ends_with("_sword") || i.short().ends_with("_axe"))
        }) else {
            return false;
        };
        let eye = s.eye();
        let reach = if s.entity_reach > 0. {
            s.entity_reach.min(3.)
        } else {
            3.
        };
        // A hovering blaze can expose its lower body within reach while
        // its eyes remain above reach. Aim inside the box, above the cage.
        let Some(aim) = [0.45, 0.2, 0.9, 1.65]
            .into_iter()
            .map(|dy| e.pos.add(Vec3::new(0., dy, 0.)))
            .chain(std::iter::once(
                e.aabb()
                    .clamp(eye)
                    .scale(0.80)
                    .add(e.aabb().center().scale(0.20)),
            ))
            .find(|p| {
                p.distance(eye) <= reach - 0.05
                    && line_of_sight(w, eye, *p)
                    && clear_entity_ray(s, e.id, *p)
            })
        else {
            return false;
        };
        if !self.cadence.ready(
            s.millis,
            &weapon.id,
            inventory::attack_speed(&weapon.id),
            true,
            20.,
        ) {
            return false;
        }
        // Fail closed if the client pick never settles. Re-raise the
        // shield for the rest of this attack interval before another try.
        let started = self.volley.burn.aimed.get_or_insert(s.tick);
        let age = s.tick.saturating_sub(*started);
        if (4..16).contains(&age) {
            return false;
        }
        if age >= 16 {
            *started = s.tick;
        }
        let (yaw, pitch) = look_angles(eye, aim);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        self.state = "burn_aim";
        self.movement = "hold_range";
        if !s.blocking
            && !s.using_item
            && matches!(s.crosshair,Some(crate::snapshot::Crosshair::Entity{id}) if id==e.id)
            && e.aabb()
                .ray_hit(eye, view_vector(s.yaw, s.pitch))
                .is_some_and(|d| d <= reach)
        {
            c.attack_click = true;
            self.volley.burn.aimed = None;
            self.cadence.sent(s.millis);
            self.weapons.attacked(weapon.short().ends_with("_axe"));
            self.last_swing_tick = Some(s.tick);
            self.attacks += 1;
            self.state = "burn_counter";
        }
        true
    }

    // Only a confirmed reload grants the caller this short escape.
    // Unlike burn rescue this must never walk through an existing flame.
    pub(crate) fn leave_blaze_lane(
        s: &Snapshot,
        w: &dyn BlockView,
        blaze: &EntityInfo,
        prior: Option<Vec3>,
    ) -> Option<Vec3> {
        if !s.vel.is_finite()
            || s.vel.horizontal_length() > 0.35
            || (s.pos.y - s.feet().y as f64).abs() > 0.01
            || !line_of_sight(w, s.eye(), blaze.eye())
        {
            return None;
        }
        let dir = prior.or_else(|| lane(s, w, blaze))?;
        if s.pos.sub(blaze.pos).dot(dir) < 0.5
            || !clear(s, w, dir, 8)
            || s.entities.iter().any(|e| {
                e.alive
                    && e.id != blaze.id
                    && e.short_kind() != "item"
                    && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos.add(dir.scale(1.))) < 16.)
            })
        {
            return None;
        }
        // A nearby flame at the starting footprint is tolerated by the
        // fire reflex only. Exclude it during this voluntary movement.
        for x in [-0.31, 0.31] {
            for z in [-0.31, 0.31] {
                let p = s.pos.add(Vec3::new(x, 0., z)).block();
                if !w
                    .block(p)
                    .is_some_and(|b| b.is_air() || b.full() && !b.dangerous)
                {
                    return None;
                }
            }
        }
        Some(dir)
    }

    pub(crate) fn cover_dry_burn(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        if !s.on_fire
            || !s.integrated
            || !s.in_world
            || s.dead
            || s.creative
            || !s.on_ground
            || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            || !self.self_defense
            || self.paused
            || self.guard.is_some()
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.gliding
            || s.in_lava
            || s.in_water
            || !s.pos.is_finite()
            || !s.vel.is_finite()
            || s.vel.horizontal_length() > 0.35
            || (s.pos.y - s.feet().y as f64).abs() > 0.01
            || s.inventory_pending
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
                && !s.blocking
                && self
                    .last_block_tick
                    .is_none_or(|t| s.tick.checked_sub(t) != Some(1))
            || !c.active
            || c.moving()
            || c.use_hold
            || c.use_click
            || c.attack_hold
            || c.attack_click
            || c.select.is_some()
            || !c.inventory.is_empty()
            || !c.actions.is_empty()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
        {
            return;
        }
        let Some(e) = s
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.short_kind() == "blaze"
                    && !e.tamed
                    && !e.custom_named
                    && e.health.is_none_or(|hp| hp > 0.)
                    && e.pos.is_finite()
                    // Match the idle shield horizon. A distant volley
                    // must not strip the guard as soon as it sets us on
                    // fire. Only close blazes can trigger retreat below.
                    && e.pos.distance_sqr(s.pos) <= 48. * 48.
                    && line_of_sight(w, s.eye(), e.eye())
            })
            .min_by_key(|e| e.pos.block().dist_sqr(s.feet()))
        else {
            return;
        };
        let escape = &mut self.volley.burn;
        let (tick, start) = *escape.origin.get_or_insert((s.tick, s.pos));
        let shot = incoming(s, w);
        if shot.is_some() {
            escape.shot = Some(s.tick);
        }
        let between_bursts = escape.shot.is_none_or(|at| s.tick.saturating_sub(at) > 8);
        let guard = self.shield_enabled
            && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|d| d > 0)
            });
        if self.defense.is_some_and(|(id, _)| id == e.id) && self.order.is_none() {
            self.defense = None;
            self.nav.stop();
        }
        // Hold through the burst, sprint in the long reload. Revalidate the
        // coast every tick; never steer a stale ray over a changed lip.
        if !(guard && shot.is_some())
            && s.tick.checked_sub(tick).is_some_and(|age| age < 120)
            && s.pos.distance_sqr(start) < 18. * 18.
            && e.pos.distance_sqr(s.pos) < 18. * 18.
        {
            if s.tick >= escape.next {
                escape.next = s.tick + 6;
                escape.lane = lane(s, w, e)
                    .or_else(|| angled_exit(s, w, e))
                    .map(|dir| (dir, s.tick));
            }
            if let Some((dir, at)) = escape.lane
                && s.tick.checked_sub(at).is_some_and(|age| age < 6)
                && s.pos.sub(e.pos).dot(dir) >= -0.1
                && clear(s, w, dir, 8)
                && !s.entities.iter().any(|other| {
                    other.alive
                        && other.id != e.id
                        && (other.hostile
                            || other.targeting_me
                            || other.fuse_lit
                            || other.short_kind() == "piglin")
                        && other.pos.distance_sqr(s.pos.add(dir.scale(2.))) < 25.
                })
            {
                self.state = "burn_retreat";
                self.movement = "burn_retreat";
                c.forward = 1.;
                c.yaw = Some(crate::geom::yaw_of(dir));
                c.pitch = Some(0.);
                c.sprint = s.food > 6;
                return;
            }
        }
        if between_bursts && self.burn_counter(s, w, e, c) {
            return;
        }
        if guard {
            self.cover_wait(s, w, c, shot.unwrap_or_else(|| e.eye()));
            self.state = if c.use_hold {
                "burn_guard"
            } else {
                "burn_tracking"
            };
            self.movement = "hold_range";
            c.active = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Brain;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Item;

    fn fixture(dx: i32, dz: i32) -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.on_fire = true;
        s.on_ground = true;
        s.pos = s
            .pos
            .add(Vec3::new(0.46 * dz as f64, 0., -0.46 * dx as f64));
        s.inventory[0] = Some(Item::new("iron_sword", 1));
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        s.entities.push(EntityInfo {
            id: 51,
            uuid: "burner".into(),
            kind: "minecraft:blaze".into(),
            alive: true,
            hostile: true,
            height: 1.8,
            width: 0.6,
            pos: s.pos.add(Vec3::new(
                (-4 * dx - 6 * dz) as f64,
                0.,
                (-4 * dz + 6 * dx) as f64,
            )),
            ..Default::default()
        });
        let mut w = sim.world;
        for step in -5..=20 {
            let p = s.feet().offset(dx * step, 0, dz * step);
            w.set(p.offset(2 * dz, 0, -2 * dx), "netherrack");
            if (1..=4).contains(&step) {
                w.set(p.offset(-5 * dz, -1, 5 * dx), "lava");
            }
            if step == 5 {
                for i in 3..=8 {
                    w.set(p.offset(-i * dz, 0, i * dx), "basalt");
                }
            }
        }
        (s, w)
    }

    #[test]
    fn peel_away_from_a_mine_wall_only_on_verified_ground() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, _) = fixture(x, z);
            let mut w = GridWorld::flat();
            let normal = Vec3::new(x as f64, 0., z as f64);
            let along = Vec3::new(z as f64, 0., -x as f64);
            let feet = s.feet();
            s.pos = feet.bottom_center().add(normal.scale(0.19549));
            s.entities[0].pos = s.pos.sub(along.scale(6.13)).sub(normal.scale(1.66));
            for step in -7..=10 {
                let q = feet.offset(z * step, 0, -x * step);
                for side in [1, -2] {
                    let p = q.offset(x * side, 0, z * side);
                    w.set(p, "netherrack");
                    w.set(p.up(), "netherrack");
                }
            }
            assert!(!clear(&s, &w, along, 8));
            let dir = lane(&s, &w, &s.entities[0]).unwrap();
            assert!(dir.dot(along) > 0.99 && dir.dot(normal) < 0.);
            assert!(clear(&s, &w, dir, 16));
            let mut brain = Brain::new("trial", "wall".into());
            let input = brain.tick(&s, &w);
            assert!(input.sprint && input.moving() && !input.jump);
            w.set(feet.offset(z, -1, -x), "lava");
            assert!(lane(&s, &w, &s.entities[0]).is_none());
            s.tick += 1;
            let stop = brain.tick(&s, &w);
            assert!(stop.use_hold && !stop.moving());
            w.set(feet.offset(z, -1, -x), "nether_bricks");
            w.set(feet.offset(x, 0, z), "air");
            assert!(wall_exit(&s, &w, &s.entities[0]).is_none());
        }
    }

    #[test]
    fn distant_burn_keeps_guard_without_chasing_across_the_gap() {
        let (mut s, _) = fixture(1, 0);
        let mut w = GridWorld::flat();
        let mut b = Brain::new("trial", "burn".into());
        s.entities[0].pos = s.pos.add(Vec3::new(3., 1., -31.));
        s.pitch = -75.;
        let c = b.tick(&s, &w);
        assert!(c.use_hold && !c.moving() && !c.attack_click);
        s.tick += 1;
        s.blocking = true;
        s.using_item = true;
        assert!(b.tick(&s, &w).use_hold);
        for x in -1..=3 {
            for y in 0..=4 {
                w.set(s.feet().offset(x, y, -4), "basalt");
            }
        }
        s.tick += 1;
        assert!(!b.tick(&s, &w).use_hold);
    }

    #[test]
    fn dry_burn_releases_a_stale_chase_and_leaves_the_exposed_tile() {
        for (dx, dz) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            let (mut s, mut w) = fixture(dx, dz);
            let mut b = Brain::new("trial", "burn".into());
            b.combat.defense = Some((51, 5_000));
            let c = b.tick(&s, &w);
            assert_eq!(b.reflexes.active, Some(crate::reflex::Hazard::Fire));
            assert!(c.forward > 0. && c.sprint && !c.jump && !c.attack_click && !c.use_click);
            assert!(
                view_vector(c.yaw.unwrap(), 0.).dot(Vec3::new(dx as f64, 0., dz as f64)) > 0.99
            );
            assert!(b.combat.defense.is_none());
            // The player box overlaps two columns. Losing only the outer
            // support interrupts the cached lane on the very next frame.
            w.set(s.feet().offset(dx + dz, -1, dz - dx), "air");
            s.tick += 1;
            let stop = b.tick(&s, &w);
            assert!(!stop.moving() && stop.use_hold);
        }
    }

    #[test]
    fn guard_a_burst_then_resume_escape_and_expire_the_walk() {
        let (mut s, w) = fixture(0, 1);
        s.entities.push(EntityInfo {
            id: 52,
            kind: "small_fireball".into(),
            alive: true,
            pos: s.pos.add(Vec3::new(-3., 1., 0.)),
            vel: Vec3::new(0.5, 0., 0.),
            ..Default::default()
        });
        let mut brain = Brain::new("trial", "fire".into());
        let guard = brain.tick(&s, &w);
        assert!(guard.use_hold && !guard.moving() && !guard.attack_click);
        s.tick += 1;
        s.entities.pop();
        assert!(brain.tick(&s, &w).moving());
        s.tick = 121;
        let hold = brain.tick(&s, &w);
        assert!(hold.use_hold && !hold.moving());
        s.on_fire = false;
        s.tick += 1;
        brain.tick(&s, &w);
        assert!(brain.combat.volley.burn.origin.is_none());
    }

    #[test]
    fn no_replacement_for_escape_or_disabled_defense_and_no_leap_into_fire() {
        for case in [
            "disabled",
            "busy",
            "water",
            "other",
            "lava",
            "fire",
            "ledge",
            "no_shield",
        ] {
            let (mut s, mut w) = fixture(0, 1);
            let mut combat = Combat::default();
            let mut c = Controls {
                active: true,
                ..Controls::idle()
            };
            match case {
                "disabled" => combat.self_defense = false,
                "busy" => c.forward = 0.75,
                "water" => s.in_water = true,
                "other" => s.entities[0].is_player = true,
                "lava" => w.set(s.feet().offset(0, -1, 1), "lava"),
                "fire" => w.set(s.feet().offset(0, 0, 1), "fire"),
                "ledge" => w.set(s.feet().offset(0, -1, 1), "air"),
                _ => {
                    combat.shield_enabled = false;
                    w.set(s.feet().offset(0, -1, 1), "air");
                }
            }
            combat.cover_dry_burn(&s, &w, &mut c);
            assert_eq!(c.forward, if case == "busy" { 0.75 } else { 0. }, "{case}");
            assert_eq!(
                c.use_hold,
                matches!(case, "lava" | "fire" | "ledge"),
                "{case}"
            );
            assert!(!c.attack_click && !c.use_click && !c.jump && !c.sprint);
        }
    }
    fn trench(x: i32, z: i32) -> (Snapshot, GridWorld) {
        let (mut s, _) = fixture(x, z);
        let mut w = GridWorld::flat();
        let center = Vec3::new(0.5, 64., 0.5);
        let side = Vec3::new(x as f64, 0., z as f64);
        let along = Vec3::new(-z as f64, 0., x as f64);
        s.pos = center.sub(side.scale(0.263)).add(along.scale(0.180));
        s.entities[0].pos = center
            .add(side.scale(1.856))
            .sub(along.scale(0.136))
            .add(Vec3::new(0., 2.85, 0.));
        let p = s.feet();
        for i in -10..=10 {
            let wall = p.offset(-3 * x - z * i, 0, -3 * z + x * i);
            w.set(wall, "netherrack");
            w.set(wall.up(), "netherrack");
            w.set(p.offset(i * x - z * 3, -1, i * z + x * 3), "lava");
        }
        let cage = p.offset(2 * x, 0, 2 * z);
        w.set(cage, "nether_bricks");
        w.set(cage.up(), "spawner");
        (s, w)
    }

    #[test]
    fn leave_the_cage_diagonally_without_stepping_closer_or_crossing_the_trench() {
        for (x, z) in [(1, 0), (-1, 0), (0, -1), (0, 1)] {
            let (mut s, mut w) = trench(x, z);
            let mut b = Brain::new("trial", "trench".into());
            let shooter = &s.entities[0];
            assert!(lane(&s, &w, shooter).is_none());
            let escape = b.tick(&s, &w);
            assert!(escape.sprint && escape.forward > 0. && !escape.jump && !escape.attack_click);
            let dir = view_vector(escape.yaw.unwrap(), 0.);
            assert!(dir.dot(s.pos.sub(shooter.pos)) > 0.15 && clear(&s, &w, dir, 16));
            let tip = s.pos.add(dir.scale(1.5)).block();
            w.set(tip.down(), "lava");
            s.tick += 1;
            let stop = b.tick(&s, &w);
            assert!(!stop.moving() && !stop.attack_click && stop.use_hold);
        }
    }

    #[test]
    fn trapped_burning_player_releases_shield_then_hits_the_exposed_lower_body() {
        for case in [
            "hit",
            "wrong_pick",
            "projectile",
            "uncertain",
            "cooldown",
            "unarmed",
            "crossfire",
            "range",
        ] {
            let (mut s, mut w) = trench(1, 0);
            for x in -3..=2 {
                w.set(s.feet().offset(x, -1, -2), "lava");
            }
            s.entities[0].pos.y = 66.;
            s.food = 17;
            s.health = 15.;
            s.blocking = true;
            s.using_item = true;
            let mut b = Brain::new("trial", "trapped".into());
            assert!(b.tick(&s, &w).use_hold);
            s.tick += 1;
            s.millis += 50;
            let release = b.tick(&s, &w);
            assert!(!release.use_hold && !release.moving() && !release.attack_click);
            s.yaw = release.yaw.unwrap();
            s.pitch = release.pitch.unwrap();
            s.blocking = false;
            s.using_item = false;
            s.tick += 1;
            s.millis += 50;
            s.crosshair = Some(crate::snapshot::Crosshair::Entity { id: 51 });
            match case {
                "wrong_pick" => s.crosshair = Some(crate::snapshot::Crosshair::Entity { id: 52 }),
                "projectile" => s.entities.push(EntityInfo {
                    id: 53,
                    kind: "small_fireball".into(),
                    alive: true,
                    pos: s.pos.add(Vec3::new(1., 1., 0.)),
                    vel: Vec3::new(-0.5, 0., 0.),
                    ..Default::default()
                }),
                "uncertain" => s.entities[0].custom_named = true,
                "cooldown" => s.attack_strength = 0.75,
                "unarmed" => s.inventory[0] = None,
                "crossfire" => {
                    let mut other = s.entities[0].clone();
                    other.id = 54;
                    other.pos.x += 5.;
                    s.entities.push(other);
                }
                "range" => s.entities[0].pos.y += 2.5,
                _ => {}
            }
            let input = b.tick(&s, &w);
            assert_eq!(input.attack_click, case == "hit", "{case}");
            assert!(!input.moving() && !input.jump && !input.attack_hold && !input.use_click);
            s.tick += 1;
            s.millis += 50;
            assert!(!b.tick(&s, &w).attack_click);
        }
    }
}
