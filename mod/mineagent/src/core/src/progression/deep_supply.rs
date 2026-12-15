//! Keep a diamond-capable pick for the ore. Only the fresh solo credits
//! route uses this budget, and only for blind staircase or tunnel cuts.
use super::*;

/// A solid flight takes three cuts per level. Leave a short horizontal
/// search, three ore drops and an emergency return repair margin.
pub(crate) fn conserve(s: &Snapshot) -> bool {
    if !s.integrated
        || !s.in_world
        || s.creative
        || s.dead
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.health < 16.
        || s.food < 16
        || short(&s.dimension) != "overworld"
        || s.count("diamond") >= 3
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
    {
        return false;
    }
    let uses: u32 = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|it| it.count > 0 && pick_tier(it.short()) >= 3)
        .map(|it| it.durability_left().unwrap_or(0).saturating_sub(3))
        .sum();
    let depth = (s.feet().y + 52).max(0) as u32;
    uses > 0 && uses < 3 * depth + 64
}

impl Survey<'_> {
    pub(super) fn deep_pick(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if self.ore_trip(next)?.0 != 3
            || next.i("nearbyMatches").unwrap_or(0) != 0
            || !self.can_cast
            || !conserve(s)
            || self.nutrition < TRAVEL_MINIMUM
            || s.screen_open
            || s.vehicle.is_some()
            || s.using_item
            || s.hurt_time > 0
            || s.count("crafting_table") == 0
            || self.count("stone_material") < 3
            || s.inventory
                .iter()
                .take(36)
                .filter(|it| it.is_none())
                .count()
                < 3
            || s.inventory.iter().take(36).flatten().any(|it| {
                it.short() == "stone_pickaxe"
                    && it.count > 0
                    && it.durability_left().is_some_and(|n| n > 3)
            })
            || events
                .events
                .iter()
                .rev()
                .take_while(|e| {
                    !matches!(e.kind.as_str(), "world_left" | "world_joined")
                        && s.millis.saturating_sub(e.at_ms) < 90_000
                })
                .any(|e| e.kind == "mission_step_started" && e.data.b("tunnelPick") == Some(true))
        {
            return None;
        }
        // Use carried supplies only. Keep two handles for the diamond pick.
        // A tight staircase may use the normal guarded workshop alcove.
        let step = if s.count("stick") >= 4 {
            self.craft("stone_pickaxe", true)
        } else if self.count("planks") >= 2 {
            self.craft("stick", false)
        } else {
            let log = self.plank_source(LOGS)?;
            self.craft(&planks(log), false)
        };
        (step.s("kind") == Some("craft")).then(|| step.with("tunnelPick", s.count("stick") >= 4))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Item, RecipeInfo};

    #[test]
    fn deep_tunnel_uses_only_carried_materials_and_reserves_two_handles() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (slot, id, n) in [
            (0, "iron_pickaxe", 1),
            (1, "crafting_table", 1),
            (2, "bread", 3),
            (3, "cobblestone", 3),
            (4, "stick", 4),
        ] {
            sim.give(slot, id, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        s.recipes = vec![RecipeInfo {
            id: normalize("stone_pickaxe"),
            result: normalize("stone_pickaxe"),
            result_count: 1,
            ingredients: [
                "cobblestone",
                "cobblestone",
                "cobblestone",
                "stick",
                "stick",
            ]
            .into_iter()
            .map(|id| vec![normalize(id)])
            .collect(),
            width: 3,
            height: 3,
        }]
        .into();
        let scout = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["diamond_ore", "deepslate_diamond_ore"]);
        let mut events = EventStore::new("qa".into());
        let supply = |s: &Snapshot, next: &Json, events: &EventStore| {
            let mut plan = Survey::new(s, &sim.world);
            plan.can_cast = true;
            plan.deep_pick(next, events)
        };
        let step = supply(&s, &scout, &events).unwrap();
        assert_eq!(step.b("tunnelPick"), Some(true));
        assert_eq!(
            step.get("arguments").unwrap().s("item"),
            Some("minecraft:stone_pickaxe")
        );
        assert!(supply(&s, &scout.clone().with("nearbyMatches", 1), &events).is_none());
        assert!(
            supply(
                &s,
                &scout.clone().with("lookFor", vec!["iron_ore"]),
                &events
            )
            .is_none()
        );
        s.inventory[4] = Some(Item::new("stick", 2));
        assert!(supply(&s, &scout, &events).is_none());
        s.inventory[4] = Some(Item::new("stick", 4));
        s.inventory[5] = Some(Item::new("stone_pickaxe", 1));
        assert!(supply(&s, &scout, &events).is_none());
        s.inventory[5] = None;
        events.push("mission_step_started", s.millis, step);
        assert!(supply(&s, &scout, &events).is_none());
    }
}
