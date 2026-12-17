//! A respawn can leave no tools and no food. Keep the two-second stationary
//! combat contract. Each extra swing needs a new real loss of animal HP.
use super::*;

pub(super) fn eligible(s: &Snapshot) -> bool {
    s.integrated
        && (0.0..=4.).contains(&s.health)
        && s.health > 0.
        && s.food < 18
        && s.vehicle_id.is_none()
        && s.vel.is_finite()
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
}

pub(super) fn candidate<'a>(
    s: &'a Snapshot,
    w: &dyn BlockView,
    target: Option<i32>,
) -> Option<(&'a EntityInfo, &'static str)> {
    if !eligible(s) {
        return None;
    }
    hunt_candidates(s, w, 0.0..=7., false)
        .into_iter()
        .filter(|(e, _, _)| {
            target.is_none_or(|id| id == e.id)
                && matches!(e.short_kind(), "cow" | "pig" | "sheep")
                && !e.fuse_lit
                && e.health.is_some_and(|hp| hp > 0. && hp <= 10.)
        })
        .take(4)
        .find(|(e, _, _)| line_of_sight(w, s.eye(), e.eye()) && safe_shelf(s, w, e.pos))
        .map(|(e, _, drop)| (e, drop))
}

pub(super) fn safe_shelf(s: &Snapshot, w: &dyn BlockView, at: Vec3) -> bool {
    quiet_shelf(s, w, at)
        && !s.entities.iter().any(|e| {
            e.alive
                && (s.attacker == Some(e.id) || matches!(e.short_kind(), "wolf" | "polar_bear"))
                && (!e.pos.is_finite()
                    || e.pos.distance_sqr(at).min(e.pos.distance_sqr(s.pos)) < 256.)
        })
}

pub(super) const LIMIT: u64 = 360;

// Up to ten health receipts. Walking to close a knockback gap does not
// authorize a new walk until a subsequent strike has actually connected.
#[derive(Default)]
pub(super) struct Progress {
    walked_at: Option<f32>,
    strikes: u8,
}

impl Progress {
    pub(super) fn can_continue(&self, e: &EntityInfo, walk: bool) -> bool {
        self.strikes < 10 && (!walk || self.walked_at != e.health)
    }
    pub(super) fn note(&mut self, e: &EntityInfo, walking: bool) {
        if walking {
            self.walked_at = e.health;
        } else {
            self.strikes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn fixture(kind: &str, x: f64) -> (Forage, Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.health = 3.;
        s.food = 13;
        s.integrated = true;
        s.entities.push(EntityInfo {
            id: 42,
            uuid: "meal".into(),
            kind: kind.into(),
            width: 0.9,
            height: 1.4,
            alive: true,
            health: Some(10.),
            pos: Vec3::new(0.5 + x, 64., 0.5),
            ..Default::default()
        });
        (
            Forage {
                allow_kitchen: true,
                ..Default::default()
            },
            s,
            sim.world,
        )
    }

    #[test]
    fn fresh_solo_empty_inventory_can_stop_survey_and_eat_after_pickup() {
        for (kind, dist, drop) in [
            ("cow", 6.22, "beef"),
            ("pig", 3.32, "porkchop"),
            ("sheep", 2.72, "mutton"),
        ] {
            let (mut f, mut s, w) = fixture(kind, dist);
            assert!(f.hunt_available(&s, &w));
            if dist > 2.8 {
                let (tool, args) = f.next(&s, &w).unwrap();
                assert_eq!(tool, "baritone.goto");
                for key in ["allowBreak", "allowPlace", "allowWater"] {
                    assert_eq!(args.b(key), Some(false));
                }
                s.pos.x = args.i("x").unwrap() as f64 + 0.5;
                s.tick += 12;
            }
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some("meal"));
            assert_eq!(args.i("seconds"), Some(2));
            assert!(emergency_in_reach(&s, &w, &s.entities[0]));
            s.tick += 10;
            let pos = s.entities[0].pos;
            s.entities = vec![EntityInfo {
                id: 43,
                kind: "item".into(),
                pos,
                alive: true,
                ..Default::default()
            }];
            assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
            s.inventory[0] = Some(Item::new(drop, 1));
            assert_eq!(f.next(&s, &w).unwrap().0, "player.eat");
        }
    }

    #[test]
    fn extra_bare_hand_orders_need_continuous_damage_receipts() {
        let (mut f, mut s, w) = fixture("pig", 2.);
        for hp in (1..=10).rev() {
            s.entities[0].health = Some(hp as f32);
            assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
            s.tick += 15;
        }
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn knockback_allows_one_walk_per_hit_and_rechecks_before_reissuing() {
        let (mut f, mut s, mut w) = fixture("pig", 2.);
        for hp in [10., 9., 8.] {
            s.entities[0].health = Some(hp);
            assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
            s.tick += 15;
        }
        s.entities[0].pos.x = 4.5;
        assert!(f.next(&s, &w).is_none());
        s.entities[0].health = Some(7.);
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!(f.next(&s, &w).is_none());
        s.pos.x = args.i("x").unwrap() as f64 + 0.5;
        s.tick += 10;
        w.set(s.feet().offset(0, -1, 1), "air");
        assert!(f.next(&s, &w).is_none());
        w.blocks.clear();
        assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        s.entities[0].health = Some(6.);
        let animal = s.entities.pop().unwrap();
        f.observe(&s);
        s.entities.push(animal);
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn no_critical_hunt_with_invalid_ground_animal_or_authority() {
        for why in [
            "denied",
            "other",
            "other_player",
            "pet",
            "named",
            "baby",
            "gap",
            "hurt",
            "wolf",
            "threat",
            "water",
            "no_hp",
            "chicken",
            "fed",
        ] {
            let (mut f, mut s, mut w) = fixture("cow", 2.);
            match why {
                "denied" => f.allow_kitchen = false,
                "other" => s.integrated = false,
                "other_player" => s.players.push(("guest".into(), "guest".into())),
                "pet" => s.entities[0].tamed = true,
                "named" => s.entities[0].custom_named = true,
                "baby" => s.entities[0].height = 0.7,
                "gap" => w.set(s.feet().offset(1, -1, 1), "air"),
                "hurt" => s.hurt_time = 1,
                "wolf" | "threat" => s.entities.push(EntityInfo {
                    id: 17,
                    alive: true,
                    kind: "wolf".into(),
                    pos: s.pos.add(Vec3::new(-11., 0., 0.)),
                    hostile: why == "threat",
                    ..Default::default()
                }),
                "water" => w.set(s.feet().offset(1, 0, 0), "water"),
                "no_hp" => s.entities[0].health = None,
                "chicken" => s.entities[0].kind = "chicken".into(),
                _ => s.food = 18,
            }
            assert!(!f.hunt_available(&s, &w), "{why}");
            assert!(f.next(&s, &w).is_none(), "{why}");
        }
    }
}
