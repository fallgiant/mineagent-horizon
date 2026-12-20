//! A lone blaze floating over a trench may occupy the entire local spawn
//! allowance. Prefer dry kills and the usual screened wait. Only after
//! both have failed, try a short stationary exchange from a broad bank.
use super::*;
use crate::snapshot::EntityInfo;

pub(crate) const BANK: &str = "fortress-bank-";

fn apron(w: &dyn BlockView, p: BlockPos) -> bool {
    (-1..=1).all(|x| {
        (-1..=1).all(|z| {
            let q = p.offset(x, 0, z);
            dry(w, q)
                && w.block(q.down())
                    .is_some_and(|b| b.full() && !b.falls && b.standable() && !b.unsafe_floor)
        })
    })
}

fn over_lava(w: &dyn BlockView, e: &EntityInfo) -> bool {
    for depth in 0..=5 {
        let Some(b) = w.block(e.pos.block().offset(0, -depth, 0)) else {
            return false;
        };
        if b.is_lava() {
            return true;
        }
        if !b.is_air() {
            return false;
        }
    }
    false
}

fn eligible(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && !s.gliding
        && !s.screen_open
        && s.menu.is_none()
        && !s.inventory_pending
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.dimension.trim_start_matches("minecraft:") == "the_nether"
        && s.health >= 16.
        && s.food >= 16
        && !s.in_lava
        && !s.in_water
        && !s.on_fire
        && s.on_ground
        && s.pos.is_finite()
        && !s.offhand_cooldown
        && s.held().is_some_and(|i| {
            i.count > 0
                && i.short().ends_with("_sword")
                && i.durability_left().is_none_or(|d| d > 4)
        })
        && s.offhand().is_some_and(|i| {
            i.count > 0 && i.short() == "shield" && i.durability_left().is_none_or(|d| d > 8)
        })
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && e.short_kind() == "blaze"
        && s.automatic_threat(e)
        && e.health != Some(0.)
        && !e.uuid.is_empty()
        && e.pos.is_finite()
        && e.vel.is_finite()
        && e.vel.horizontal_length() < 0.14
        && (0.5..=0.8).contains(&e.width)
        && (1.6..=2.).contains(&e.height)
        && !s.entities.iter().any(|o| {
            o.is_player
                || o.short_kind() == "player"
                || o.id != e.id
                    && o.alive
                    && (o.hostile
                        || o.targeting_me
                        || o.fuse_lit
                        || o.tamed
                        || o.custom_named
                        || o.short_kind() == "piglin")
                    && (!o.pos.is_finite()
                        || o.pos.distance_sqr(s.pos) < 400.
                        || o.pos.distance_sqr(e.pos) < 400.)
        })
        && over_lava(w, e)
}

fn wounded(e: &EntityInfo) -> bool {
    e.health.is_some_and(|hp| hp > 0. && hp < 20.)
}

// A damaged blaze may drift along the trench past the end of a bridge.
// A natural bank is eligible only as a short, unbroken extension of the
// deck. Recheck this return path every time the combat order is validated.
fn bank(w: &dyn BlockView, p: BlockPos, e: &EntityInfo) -> bool {
    if deck(w, p) {
        return true;
    }
    if !wounded(e) {
        return false;
    }
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for d in 0..=4 {
            let q = p.offset(x * d, 0, z * d);
            if !apron(w, q) {
                break;
            }
            if d > 0 && deck(w, q) {
                return true;
            }
            if !w
                .block(q.down())
                .is_some_and(|b| matches!(b.id.as_str(), "netherrack" | "basalt" | "blackstone"))
            {
                break;
            }
        }
    }
    false
}

pub(crate) fn stationary(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    eligible(s, w, e)
        && bank(w, s.feet(), e)
        && apron(w, s.feet())
        && e.pos.sub(s.pos).horizontal_length() <= 3.1
        && sight(w, s.eye(), e.eye(), None)
}

// A retreat can finish against the side of a portal. The origin
// alone may have a frame instead of an open 3x3 apron. Exit away from
// it, never along the portal plane or through an active portal cell.
fn gate_out(w: &dyn BlockView, feet: BlockPos) -> Option<(i32, i32)> {
    if !dry(w, feet) {
        return None;
    }
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let gate = feet.offset(-dx, 0, -dz);
        let portal = |p| w.block(p).is_some_and(|b| b.id == "nether_portal");
        if !w.block(gate.down()).is_some_and(|b| b.id == "obsidian")
            || !(portal(gate) && portal(gate.up())
                || w.block(gate).is_some_and(|b| b.id == "obsidian"))
            || ![-1, 0, 1].into_iter().any(|side| {
                let q = gate.offset(side * dz, 0, -side * dx);
                portal(q) && portal(q.up()) && w.block(q.down()).is_some_and(|b| b.id == "obsidian")
            })
        {
            continue;
        }
        if apron(w, feet.offset(dx, 0, dz)) {
            return Some((dx, dz));
        }
    }
    None
}

fn bank_leg(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
    checked_leg(s, w, p, false, |route| {
        route.moves.len() <= 18
            && route
                .moves
                .iter()
                .all(|m| m.to.y == p.y && apron(w, m.to) && !near_piglin(s, m.to, false))
    })
}

impl Farm {
    // A fired arrow can remain in the deck throughout the rest of a watch.
    // Only exempt a single immobile shaft witnessed on solid ground across
    // multiple observations. Keep vetoing fires, other shots and motion.
    fn clear_volley(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let before = self.settled_arrow.take();
        let mut shots = s.entities.iter().filter(|o| {
            o.alive
                && matches!(
                    o.short_kind(),
                    "small_fireball" | "fireball" | "arrow" | "spectral_arrow" | "trident"
                )
        });
        let Some(a) = shots.next() else {
            return true;
        };
        if shots.next().is_some()
            || a.short_kind() != "arrow"
            || a.targeting_me
            || a.hostile
            || !a.pos.is_finite()
            || a.vel.length() != 0.
            || a.pos.y - a.pos.y.floor() > 0.08
            || !dry(w, a.pos.block())
            || !w
                .block(a.pos.block().down())
                .is_some_and(|b| b.full() && !b.falls && !b.unsafe_floor)
        {
            return false;
        }
        let first = before
            .filter(|(id, p, _)| *id == a.id && p.distance_sqr(a.pos) == 0.)
            .map_or(s.tick, |(_, _, tick)| tick);
        self.settled_arrow = Some((a.id, a.pos, first));
        s.tick.saturating_sub(first) >= 10
    }

    pub(in crate::endgame) fn trench(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<Step> {
        if !self.screen_only
            || self.bank_orders >= 2
            || !s
                .tick
                .checked_sub(self.engaged)
                .is_some_and(|age| (240..=1800).contains(&age))
            || s.tick < self.bank_next
            || s.health < 18.
            || s.food < 17
            || s.damage_taken > 0.
            || s.hurt_time > 0
            || s.using_item && !s.blocking
            || !supported(w, self.cage)
        {
            return None;
        }
        let e = s.entity_by_uuid(&self.uuid)?;
        if !eligible(s, w, e)
            || e.pos.distance_sqr(self.cage.center()) > 64.
            || e.pos.distance_sqr(s.pos) > 21. * 21.
            || !sight(w, s.eye(), e.eye(), None)
            || !self.clear_volley(s, w)
        {
            return None;
        }
        // Permit one dry approach in the 24–30s window after first
        // engagement. The separate attack cooldown survives the walk.
        let cooling = skip == Some(self.uuid.as_str());
        if cooling {
            if !wounded(e) || !(480..=600).contains(&s.tick.checked_sub(self.engaged)?) {
                return None;
            }
            if self.bank_walks > 0 || e.pos.distance_sqr(s.pos) < 144. {
                return (self.bank_walks > 0 && stationary(s, w, e)).then(observe);
            }
        }
        let feet = s.feet();
        let exit = if apron(w, feet) {
            None
        } else {
            if cooling || !wounded(e) || self.bank_walks != 0 || e.pos.distance_sqr(s.pos) < 144. {
                return None;
            }
            Some(gate_out(w, feet)?)
        };
        if !cooling && stationary(s, w, e) {
            let mut action = fight(s, "blaze", Some(&e.uuid), None)?;
            action
                .1
                .set("requestId", format!("{BANK}{}-{}", e.id, s.millis));
            action.1.set("allowAerial", false);
            action.1.set("seconds", 8);
            self.bank_orders += 1;
            self.bank_next = s.tick.saturating_add(180);
            return Some(action);
        }
        if self.bank_walks >= 2 {
            return None;
        }
        self.bank_next = s.tick.saturating_add(20);
        let mut cells = Vec::new();
        let reach = if s.entity_reach > 0. {
            s.entity_reach.min(3.)
        } else {
            3.
        };
        for x in -3..=3 {
            for z in -3..=3 {
                let p = BlockPos::new(e.pos.block().x + x, feet.y, e.pos.block().z + z);
                let eye = p.bottom_center().add(Vec3::new(0., 1.62, 0.));
                let gap = e.aabb().distance_sqr(eye);
                if gap > (reach - 0.18).powi(2)
                    || p.dist_sqr(feet) > if exit.is_some() { 22 * 22 } else { 18 * 18 }
                    || !apron(w, p)
                    || !bank(w, p, e)
                    || !sight(w, eye, e.eye(), None)
                {
                    continue;
                }
                let push = e.pos.sub(p.bottom_center()).horizontal().normalize();
                let spill = [1., 2.]
                    .into_iter()
                    .filter(|&d| {
                        let col = e.pos.add(push.scale(d)).block();
                        !(-2..=2).any(|dy| dry(w, col.offset(0, dy, 0)))
                    })
                    .count();
                cells.push((spill, (gap * 100.) as i32, p.dist_sqr(feet), p));
            }
        }
        cells.sort_unstable();
        for (_, _, _, p) in cells.into_iter().take(3) {
            let goal = if let Some((dx, dz)) = exit {
                // Approach the target bank from its own side of any cage.
                // Recompute the final action on arrival, with fresh threats.
                let advance = dx * (p.x - feet.x) + dz * (p.z - feet.z);
                if advance < 8 {
                    continue;
                }
                let q = p.offset(-dx * (advance / 2), 0, -dz * (advance / 2));
                if q.dist_sqr(feet) > 14 * 14
                    || !apron(w, q)
                    || e.pos.distance_sqr(q.bottom_center()) < 64.
                {
                    continue;
                }
                let mut preview = s.clone();
                preview.pos = q.bottom_center();
                if bank_leg(&preview, w, p).is_none() {
                    continue;
                }
                q
            } else {
                p
            };
            if let Some(step) = bank_leg(s, w, goal) {
                self.bank_walks += 1;
                return Some(step);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Brain;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Crosshair, Item, OFFHAND};

    fn approach() -> (Snapshot, GridWorld, Farm) {
        // Deck ends at z=0. Shooter hangs over the first row of a
        // four-block-wide trench, with a dry flank on the right.
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., -5.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.inventory[0] = Some(Item::new("iron_sword", 1));
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        let mut w = sim.world;
        for x in -6..=6 {
            for z in -11..=0 {
                w.set(BlockPos::new(x, 63, z), "nether_bricks");
            }
        }
        for x in -6..=0 {
            for z in 1..=4 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let cage = BlockPos::new(-2, 65, -2);
        w.set(cage.down(), "nether_bricks");
        w.set(cage, "spawner");
        s.entities.push(EntityInfo {
            id: 41,
            kind: "minecraft:blaze".into(),
            uuid: "41".into(),
            width: 0.6,
            height: 1.8,
            alive: true,
            hostile: true,
            pos: Vec3::new(-0.188, 63., 1.30),
            health: Some(20.),
            ..Default::default()
        });
        let farm = Farm::sighted(&s, &w, None).unwrap();
        s.pos = Vec3::new(5.26, 64., -14.73);
        s.food = 17;
        s.tick = 890;
        s.millis = 44500;
        (s, w, farm)
    }

    #[test]
    fn a_stranded_shooter_gets_a_checked_bank_order_and_no_lava_pursuit() {
        let (mut s, mut w, mut farm) = approach();
        let (tool, args) = farm.trench(&s, &w, None).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        let p = BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        );
        assert!(apron(&w, p) && deck(&w, p));
        s.pos = p.bottom_center();
        s.tick += 110;
        s.millis += 5500;
        assert!(!safe_chase(&s, &w, &s.entities[0]));
        let mut policy = Endgame::default();
        policy.blaze_farm = Some(farm);
        let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.i("seconds"), Some(8));
        let mut b = Brain::new("trial", "trench".into());
        let reply = b.call(&tool, &args, &s, &w);
        assert!(reply.s("error").is_none(), "{reply}");
        let guard = b.tick(&s, &w);
        assert!(!guard.moving() && !guard.attack_click);
        s.tick += 1;
        s.millis += 50;
        let aim = b.tick(&s, &w);
        assert!(!aim.moving() && !aim.jump && !aim.use_hold && !aim.attack_click);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.crosshair = Some(Crosshair::Entity { id: 41 });
        s.tick += 1;
        s.millis += 50;
        let hit = b.tick(&s, &w);
        assert!(hit.attack_click && !hit.moving() && !hit.jump && !hit.sprint);
        s.tick += 1;
        s.millis += 50;
        w.set(p.offset(1, -1, 0), "lava");
        let stop = b.tick(&s, &w);
        assert!(!stop.attack_click && !stop.moving());
        assert!(b.combat.order.is_none());
    }

    #[test]
    fn wounded_drifter_can_stage_on_connected_netherrack_but_not_attack_during_cooldown() {
        let (mut s, mut w, mut farm) = approach();
        for x in 1..=6 {
            for z in 1..=5 {
                w.set(BlockPos::new(x, 63, z), "netherrack");
            }
        }
        s.pos = Vec3::new(5.28, 64., -13.5);
        s.entities[0].pos = Vec3::new(0.22, 63., 3.32);
        s.entities[0].health = Some(12.);
        s.tick = farm.engaged + 479;
        assert!(farm.trench(&s, &w, Some("41")).is_none());
        s.tick = farm.engaged + 540;
        let (tool, args) = farm.trench(&s, &w, Some("41")).expect("dry side walk");
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.b("allowBreak"), Some(false));
        let p = BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        );
        assert!(!deck(&w, p));
        s.pos = p.bottom_center();
        s.tick += 50;
        assert_eq!(farm.trench(&s, &w, Some("41")).unwrap().0, "game.get_state");
        s.tick += 20;
        let (tool, args) = farm.trench(&s, &w, None).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert!(args.s("requestId").unwrap().starts_with(BANK));
        for hp in [None, Some(20.), Some(0.)] {
            s.entities[0].health = hp;
            assert!(!stationary(&s, &w, &s.entities[0]));
        }
        s.entities[0].health = Some(12.);
        // The apron stays dry, but no masonry remains within four blocks.
        for x in 1..=6 {
            for z in -4..=0 {
                w.set(BlockPos::new(x, 63, z), "netherrack");
            }
        }
        assert!(apron(&w, p));
        assert!(!stationary(&s, &w, &s.entities[0]));
    }

    #[test]
    fn gate_retreat_checks_both_legs_before_a_wounded_trench_retry() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, _, mut farm) = approach();
            let mut w = GridWorld::flat();
            let cell = |across: i32, along: i32| {
                BlockPos::new(across * dz + along * dx, 64, along * dz - across * dx)
            };
            let point = |across: f64, along: f64, y: f64| {
                Vec3::new(
                    0.5 + across * dz as f64 + along * dx as f64,
                    y,
                    0.5 + along * dz as f64 - across * dx as f64,
                )
            };
            farm.cage = cell(-2, -2).up();
            w.set(farm.cage.down(), "nether_bricks");
            w.set(farm.cage, "spawner");
            for x in -6..=6 {
                for z in -11..=0 {
                    w.set(cell(x, z).down(), "nether_bricks");
                }
                if x <= 0 {
                    for z in 1..=4 {
                        w.set(cell(x, z).down(), "lava");
                    }
                }
            }
            for x in -1..=2 {
                w.set(cell(x, -20).down(), "obsidian");
                for dy in 0..=2 {
                    w.set(
                        cell(x, -20).offset(0, dy, 0),
                        if x == 0 || x == 1 {
                            "nether_portal"
                        } else {
                            "obsidian"
                        },
                    );
                }
            }
            s.tick = 1300;
            s.pos = point(-0.81, -18.81, 64.);
            s.entities[0].health = Some(5.);
            s.entities[0].pos = point(-2.89, 1.03, 63.);
            assert!(!apron(&w, s.feet()));
            assert_eq!(gate_out(&w, s.feet()), Some((dx, dz)));
            let mut breached = w.clone();
            for x in -18..=18 {
                breached.set(cell(x, -5).down(), "lava");
            }
            assert!(farm.trench(&s, &breached, None).is_none());
            assert_eq!(farm.bank_walks, 0);
            s.tick += 25;
            for leg in 1..=2 {
                let (tool, args) = farm.trench(&s, &w, None).expect("walk to verified bank");
                assert_eq!(tool, "baritone.goto");
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
                let q = BlockPos::new(
                    args.i("x").unwrap() as i32,
                    args.i("y").unwrap() as i32,
                    args.i("z").unwrap() as i32,
                );
                assert!(apron(&w, q) && q.dist_sqr(s.feet()) <= 18 * 18);
                assert_eq!(farm.bank_walks, leg);
                s.pos = q.bottom_center();
                s.tick += 70;
            }
            assert_eq!(farm.trench(&s, &w, None).unwrap().0, "combat.start_entity");
            assert!(stationary(&s, &w, &s.entities[0]));
        }
    }

    #[test]
    fn embedded_arrow_needs_static_floor_evidence_and_never_masks_a_live_shot() {
        let (mut s, mut w, mut farm) = approach();
        s.entities.push(EntityInfo {
            id: 68,
            kind: "arrow".into(),
            pos: Vec3::new(-2.74, 64.05, 0.43),
            alive: true,
            ..Default::default()
        });
        assert!(!farm.clear_volley(&s, &w));
        s.tick += 10;
        assert!(farm.clear_volley(&s, &w));
        s.entities[1].pos.x += 0.03;
        assert!(!farm.clear_volley(&s, &w));
        s.tick += 10;
        s.entities[1].vel.y = -0.01;
        assert!(!farm.clear_volley(&s, &w));
        s.entities[1].vel.y = 0.;
        assert!(!farm.clear_volley(&s, &w));
        s.tick += 10;
        s.entities.push(EntityInfo {
            id: 69,
            kind: "small_fireball".into(),
            alive: true,
            ..Default::default()
        });
        assert!(!farm.clear_volley(&s, &w));
        s.entities.pop();
        assert!(!farm.clear_volley(&s, &w));
        s.tick += 10;
        w.set(s.entities[1].pos.block().down(), "lava");
        assert!(!farm.clear_volley(&s, &w));
    }

    #[test]
    fn no_bank_exception_for_a_gap_active_salvo_or_unfunded_watch() {
        for case in [
            "age", "late", "used", "skip", "shield", "hungry", "health", "gap", "dried", "second",
            "fireball", "unseen",
        ] {
            let (mut s, mut w, mut farm) = approach();
            match case {
                "age" => s.tick = 239,
                "late" => s.tick = 1801,
                "used" => farm.bank_walks = 2,
                "shield" => s.inventory[OFFHAND] = None,
                "hungry" => s.food = 16,
                "health" => s.health = 17.,
                "gap" => {
                    for x in -20..=20 {
                        w.set(BlockPos::new(x, 63, -7), "lava");
                    }
                }
                "dried" => w.set(s.entities[0].pos.block(), "nether_bricks"),
                "second" => {
                    let mut other = s.entities[0].clone();
                    other.id = 42;
                    s.entities.push(other);
                }
                "fireball" => s.entities.push(EntityInfo {
                    id: 42,
                    alive: true,
                    kind: "minecraft:small_fireball".into(),
                    ..Default::default()
                }),
                "unseen" => w.set(farm.cage, "air"),
                _ => {}
            }
            assert!(
                farm.trench(&s, &w, (case == "skip").then_some("41"))
                    .is_none(),
                "{case}"
            );
        }
    }
}
