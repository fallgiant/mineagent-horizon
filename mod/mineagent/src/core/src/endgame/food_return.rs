//! Campaign fallback after local food actions and ordinary provisioning fail.
use super::{Endgame, Step, dry, nether_leg, observe};
use crate::{Json, blocks::BlockView, geom::Aabb, snapshot::Snapshot};

pub(super) fn touching_gate(s: &Snapshot, w: &dyn BlockView) -> bool {
    let body = Aabb::entity(s.pos, 0.6, 1.8);
    let f = s.feet();
    (-1..=1).any(|x| {
        (-1..=1).any(|z| {
            (0..=2).any(|y| {
                let p = f.offset(x, y, z);
                body.intersects(&Aabb::block(p))
                    && w.block(p).is_none_or(|b| b.id == "nether_portal")
            })
        })
    })
}

impl Endgame {
    pub(crate) fn food_return(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Step> {
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("explore") == Some(false)
            || !s.integrated
            || !s.in_world
            || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            || s.food > 14
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || !s.pos.is_finite()
            || s.health <= 0.
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.hurt_time > 0
            || s.using_item
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.alive
                        && (e.targeting_me
                            || e.fuse_lit
                            || e.hostile && e.pos.distance_sqr(s.pos) < 64.)
            })
            || s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0
                    && i.short() != "chicken"
                    && crate::inventory::food_value(&i.id).is_some()
            })
        {
            return None;
        }
        // A speculative search from a distant position can find an unrelated
        // gate. Only use the campaign's observed arrival and dry return trail.
        let gate = self.return_portal?;
        if w.block(gate).is_some_and(|b| b.id != "nether_portal") {
            return None;
        }
        let mark = |(tool, args): Step| (tool, args.with("foodReturn", true));
        if !self.returning && gate.dist_sqr(s.feet()) <= 16 {
            // Horizon 7ec3f5b game/blocks/nether_portal.rs resets PLAYER_DELAY
            // to ten ticks on every contact while cooling. Leave the aperture
            // first. observe() invalidates the timer on intervening contact.
            if touching_gate(s, w) {
                self.off_gate_since = None;
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let p = s.feet().offset(dx, 0, dz);
                    if p.dist_sqr(gate) > s.feet().dist_sqr(gate)
                        && dry(w, p)
                        && let Some(step) = nether_leg(s, w, p, false)
                    {
                        return Some(mark(step));
                    }
                }
                return None;
            }
            let since = *self.off_gate_since.get_or_insert(s.tick);
            if s.tick.saturating_sub(since) < 12 {
                return Some(mark(observe()));
            }
        }
        self.off_gate_since = None;
        self.return_home(s, w).map(mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        geom::{BlockPos, Vec3},
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };

    fn fixture() -> (Endgame, Snapshot, GridWorld, Json) {
        let mut w = GridWorld::flat();
        for x in 0..=1 {
            w.set(BlockPos::new(x, 63, 0), "obsidian");
            for y in 64..=66 {
                w.set(BlockPos::new(x, y, 0), "nether_portal");
            }
        }
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.food = 14;
        let mut policy = Endgame::default();
        policy.observe(&s, &w);
        (
            policy,
            s,
            w,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }

    fn dest(step: Step) -> BlockPos {
        let (tool, a) = step;
        assert!(matches!(tool.as_str(), "walk" | "baritone.goto"));
        for k in [
            "allowBreak",
            "allowPlace",
            "allowParkour",
            "allowWater",
            "allowSprint",
        ] {
            assert_eq!(a.b(k), Some(false), "{a}");
        }
        assert_eq!(a.b("foodReturn"), Some(true));
        BlockPos::new(
            a.i("x").unwrap() as i32,
            a.i("y").unwrap() as i32,
            a.i("z").unwrap() as i32,
        )
    }

    #[test]
    fn empty_food_return_leaves_cooling_gate_then_provisions_in_overworld() {
        let (mut policy, mut s, w, stage) = fixture();
        let gate = s.feet();
        let events = EventStore::new("food-return".into());
        let args = Json::obj()
            .with("goal", "dragon")
            .with("freshWorld", true)
            .with("creditsRun", true);
        let plan = |s: &Snapshot| crate::progression::plan(s, &w, &events, &args);
        assert_eq!(plan(&s).get("next").unwrap().s("kind"), Some("forage"));
        let side = dest(policy.food_return(&s, &w, &stage).unwrap());
        assert!(dry(&w, side));
        s.pos = side.bottom_center();
        s.tick += 3;
        assert_eq!(
            policy.food_return(&s, &w, &stage).unwrap().0,
            "game.get_state"
        );
        // Unexpected contact during the wait restarts the interval.
        s.tick += 4;
        s.pos = gate.bottom_center();
        policy.observe(&s, &w);
        s.pos = side.bottom_center();
        s.tick += 10;
        assert_eq!(
            policy.food_return(&s, &w, &stage).unwrap().0,
            "game.get_state"
        );
        s.tick += 12;
        assert_eq!(dest(policy.food_return(&s, &w, &stage).unwrap()), gate);
        s.pos = gate.bottom_center();
        assert_eq!(
            policy.food_return(&s, &w, &stage).unwrap().0,
            "game.get_state"
        );
        s.dimension = "minecraft:overworld".into();
        policy.observe(&s, &w);
        assert!(policy.food_return(&s, &w, &stage).is_none());
        assert_eq!(plan(&s).get("next").unwrap().s("kind"), Some("forage"));
    }

    #[test]
    fn distant_hungry_return_requires_verified_gate_and_yields_to_meals_and_danger() {
        let (mut policy, mut s, mut w, stage) = fixture();
        let gate = s.feet();
        s.pos = gate.offset(9, 0, 0).bottom_center();
        assert!(Endgame::default().food_return(&s, &w, &stage).is_none());
        assert!(
            policy
                .food_return(&s, &w, &stage.clone().with("explore", false))
                .is_none()
        );
        s.inventory[0] = Some(Item::new("bread", 1));
        assert!(policy.food_return(&s, &w, &stage).is_none());
        s.inventory[0] = None;
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: s.pos,
            ..Default::default()
        });
        assert!(policy.food_return(&s, &w, &stage).is_none());
        s.entities.clear();
        s.food = 15;
        assert!(policy.food_return(&s, &w, &stage).is_none());
        s.food = 10;
        let p = dest(policy.food_return(&s, &w, &stage).unwrap());
        assert!(p.dist_sqr(gate) <= 1);
        w.set(gate, "air");
        assert!(policy.food_return(&s, &w, &stage).is_none());
    }

    #[test]
    fn no_unsafe_step_off_the_arrival_platform() {
        let (mut policy, s, mut w, stage) = fixture();
        for (x, z) in [(-1, 0), (0, -1), (0, 1)] {
            w.set(s.feet().offset(x, -1, z), "lava");
        }
        assert!(policy.food_return(&s, &w, &stage).is_none());
    }
}
