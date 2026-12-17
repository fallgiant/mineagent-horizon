//! Shoreline meals. Never pursue a swimming entity or route to a floating item.
use super::*;
use crate::geom::look_angles;
use crate::snapshot::{Controls, Crosshair};

pub(crate) const SHORE: &str = "forage-shore-";

#[derive(Default)]
pub(super) struct Angler {
    probe_after: u64,
    approach_after: u64,
    cast_after: u64,
    pending: Option<(u64, &'static str, u32)>,
}

fn ready(s: &Snapshot, w: &dyn BlockView) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.on_ground
        && s.health > 6.
        && s.food <= 16
        && s.damage_taken == 0.
        && s.hurt_time == 0
        && !s.using_item
        && !s.in_water
        && !s.eye_in_water
        && !s.on_fire
        && !s.in_lava
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.screen_open
        && s.menu.is_none()
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s
            .players
            .iter()
            .any(|(id, _)| id.is_empty() || !same_id(id, &s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
        && !near_threat(s, s.pos)
        && safe(w, s.feet())
}

fn weapon(s: &Snapshot) -> Option<u8> {
    (0..9)
        .filter(|&i| {
            s.item(i).is_some_and(|it| {
                (it.short().ends_with("_axe") || it.short().ends_with("_sword"))
                    && inventory::attack_damage(it.short()) >= 4.
                    && it.count == 1
            })
        })
        .max_by_key(|&i| {
            (
                s.item(i).unwrap().short().ends_with("_axe"),
                i == s.selected as usize,
            )
        })
        .map(|i| i as u8)
}

fn meal(s: &Snapshot, e: &EntityInfo) -> Option<&'static str> {
    let id = match e.short_kind() {
        "salmon" => "salmon",
        "cod" => "cod",
        _ => return None,
    };
    (e.alive
        && !e.tamed
        && !e.custom_named
        && !e.hostile
        && !e.targeting_me
        && !e.is_player
        && e.pos.is_finite()
        && !e.uuid.trim().is_empty()
        && e.health.is_some_and(|hp| hp > 0. && hp <= 3.)
        && e.name
            .as_deref()
            .is_none_or(|name| name.eq_ignore_ascii_case(id) || name == e.kind)
        && workshop::can_accept(s, &Item::new(id, 1))
        && !near_threat(s, e.pos)
        && !s.entities.iter().any(|other| {
            other.alive
                && other.id != e.id
                && (other.pos.distance_sqr(e.pos) < 2.25
                    || other.short_kind() == "pufferfish" && other.pos.distance_sqr(e.pos) < 36.)
        }))
    .then_some(id)
}

fn in_range(s: &Snapshot, w: &dyn BlockView, at: Vec3, e: &EntityInfo) -> bool {
    let p = at.block();
    let q = e.pos.block();
    let delta = e.pos.sub(at);
    // The catch must already overlap dry-stance horizontal pickup range.
    // Reject deep water, flowing columns and drops behind the bank edge.
    let aim = e.eye();
    let eye = at.add(s.eye().sub(s.pos));
    delta.x.abs() <= 1.20
        && delta.z.abs() <= 1.20
        && q.y == p.y - 1
        && p.down().dist_sqr(q) == 1
        && w.block(q).is_some_and(|b| {
            b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }) && !b.dangerous
        })
        && w.block(q.up()).is_some_and(|b| b.is_air())
        && supported(w, q.down())
        && eye.distance(aim) <= 2.85
        && line_of_sight(w, eye, aim)
        && safe(w, p)
        && !near_threat(s, at)
}

fn nearby(s: &Snapshot) -> impl Iterator<Item = &EntityInfo> {
    s.entities
        .iter()
        .filter(|e| matches!(e.short_kind(), "salmon" | "cod") && e.pos.distance_sqr(s.pos) < 64.)
        .take(6)
}

impl Angler {
    pub(super) fn passing(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if s.tick < self.cast_after
            || nearby(s).next().is_none()
            || s.inventory.iter().take(36).flatten().any(|it| {
                it.count > 0 && it.short() != "chicken" && inventory::food_value(&it.id).is_some()
            })
        {
            return false;
        }
        // Mid-leg checks may run every tick. Only try a dry detour every
        // two seconds. A passing fish in immediate reach needs no path.
        if nearby(s).any(|e| {
            e.pos.distance_sqr(s.pos) < 4.
                && weapon(s).is_some()
                && ready(s, w)
                && meal(s, e).is_some()
                && in_range(s, w, s.pos, e)
        }) {
            return true;
        }
        if s.tick < self.approach_after || s.tick < self.probe_after {
            return false;
        }
        self.probe_after = s.tick + 40;
        Self::default().next(s, w).is_some()
    }

    pub(super) fn wait(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        let (until, id, held) = self.pending?;
        if s.tick < until && s.count(id) == held && ready(s, w) {
            return Some(("game.get_state".into(), Json::obj()));
        }
        self.pending = None;
        None
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        if s.tick < self.cast_after || nearby(s).next().is_none() || !ready(s, w) {
            return None;
        }
        weapon(s)?;
        let mut bank = None;
        for e in nearby(s) {
            let Some(id) = meal(s, e) else { continue };
            if in_range(s, w, s.pos, e) {
                self.cast_after = s.tick + 60;
                self.pending = Some((s.tick + 32, id, s.count(id)));
                return Some((
                    "combat.start_entity".into(),
                    Json::obj()
                        .with("uuid", e.uuid.as_str())
                        .with("continuous", false)
                        .with("allowAerial", false)
                        .with("requestId", format!("{SHORE}{}-{}", e.id, s.millis))
                        .with("seconds", 2)
                        .with("mode", "legit")
                        .with("style", "sword"),
                ));
            }
            if bank.is_some() || s.tick < self.approach_after || !line_of_sight(w, s.eye(), e.eye())
            {
                continue;
            }
            bank = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .map(|(x, z)| e.pos.block().offset(x, 1, z))
                .filter(|&p| {
                    p != s.feet() && p.y == s.feet().y && in_range(s, w, p.bottom_center(), e)
                })
                .min_by_key(|p| p.dist_sqr(s.feet()));
        }
        let p = bank?;
        self.approach_after = s.tick + 160;
        let path = crate::path::plan(&dry_context(w), s.feet(), &crate::path::Goal::Block(p), 64);
        (path.moves.len() <= 8
            && safe_route(s, w, &path)
            && path
                .moves
                .iter()
                .all(|m| m.to.y == p.y && m.breaks.is_empty() && m.place.is_none()))
        .then(|| walk(p, 0.))
    }
}

// No movement, aerial actions, sweeping attacks through a school, or
// use of a past position. Require the real client crosshair for a strike.
pub(crate) fn controls(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<Controls> {
    if !ready(s, w) || meal(s, e).is_none() || !in_range(s, w, s.pos, e) {
        return None;
    }
    let slot = weapon(s)?;
    let (yaw, pitch) = look_angles(s.eye(), e.eye());
    let mut c = Controls {
        active: true,
        yaw: Some(yaw),
        pitch: Some(pitch),
        ..Controls::idle()
    };
    if s.selected != slot {
        c.select = Some(slot);
    } else if !s.sprinting
        && s.vel.horizontal_length() <= 0.05
        && s.attack_strength >= 0.99
        && matches!(s.crosshair, Some(Crosshair::Entity{id}) if id==e.id)
    {
        c.attack_click = true;
    }
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn bank(kind: &str) -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(2, "stone_axe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.food = 8;
        s.health = 16.;
        s.entities.push(EntityInfo {
            id: 1,
            uuid: "1".into(),
            kind: kind.into(),
            pos: Vec3::new(1.55, 63.6, 0.5),
            width: 0.5,
            height: 0.3,
            health: Some(3.),
            alive: true,
            ..Default::default()
        });
        sim.world.set(s.feet().offset(1, -1, 0), "water[level=0]");
        (s, sim.world)
    }

    #[test]
    fn stationary_aim_requires_actual_crosshair_and_verified_inventory() {
        for kind in ["cod", "salmon"] {
            let (mut s, w) = bank(kind);
            let mut f = Forage::default();
            assert!(f.next(&s, &w).is_none());
            f.allow_kitchen = true;
            assert!(f.hunt_available(&s, &w));
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some("1"));
            let strike = |s: &Snapshot| controls(s, &w, &s.entities[0]).unwrap();
            assert_eq!(strike(&s).select, Some(2));
            s.selected = 2;
            s.attack_strength = 1.;
            s.crosshair = Some(Crosshair::Entity { id: 2 });
            assert!(!strike(&s).attack_click);
            s.crosshair = Some(Crosshair::Entity { id: 1 });
            let c = strike(&s);
            assert!(c.attack_click && c.forward == 0. && c.strafe == 0. && !c.jump && !c.sprint);
            s.entities.clear();
            s.tick += 8;
            assert_eq!(f.next(&s, &w).unwrap().0, "game.get_state");
            s.inventory[3] = Some(Item::new(kind, 1));
            assert_eq!(f.next(&s, &w).unwrap().0, "player.eat");
        }
    }

    #[test]
    fn refuses_unsafe_water_crowds_and_unverified_fish() {
        for fault in 0..11 {
            let (mut s, mut w) = bank("cod");
            match fault {
                0 => s.entities[0].custom_named = true,
                1 => s.entities[0].kind = "pufferfish".into(),
                2 => s.entities[0].kind = "tropical_fish".into(),
                3 => s.entities[0].health = None,
                4 => w.set(s.feet().offset(1, -2, 0), "water"),
                5 => w.set(s.feet().offset(1, -1, 0), "water[level=2]"),
                6 => s.in_water = true,
                7 => s.integrated = false,
                8 => s.entities.push(EntityInfo {
                    id: 3,
                    alive: true,
                    kind: "pufferfish".into(),
                    pos: Vec3::new(5., 63., 0.5),
                    ..Default::default()
                }),
                9 => s.entities.push(EntityInfo {
                    id: 4,
                    alive: true,
                    hostile: true,
                    pos: s.pos,
                    ..Default::default()
                }),
                _ => s.entities[0].pos.x = 1.9,
            }
            assert!(controls(&s, &w, &s.entities[0]).is_none(), "case {fault}");
        }
    }

    #[test]
    fn one_dry_reposition_never_commits_to_a_moving_target() {
        let (mut s, w) = bank("salmon");
        s.pos = Vec3::new(-2.5, 64., 0.5);
        let mut f = Angler::default();
        assert!(f.passing(&s, &w));
        assert!(!f.passing(&s, &w));
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(0));
        for flag in [
            "allowBreak",
            "allowPlace",
            "allowWater",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(args.b(flag), Some(false));
        }
        assert!(f.next(&s, &w).is_none());
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.entities[0].pos.x = 4.;
        assert!(f.next(&s, &w).is_none());
    }
}
