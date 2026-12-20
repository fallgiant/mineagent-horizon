//! A returning miner can have a complete kitchen but little storage.
//! Keep this option local. Seeing a bird never authorizes a remote chase.
use super::*;

pub(super) fn funded_furnace(s: &Snapshot) -> bool {
    if s.count("cobblestone") + s.count("cobbled_deepslate") + s.count("blackstone") < 8 {
        return false;
    }
    let Some(recipe) = workshop::find_recipe(s, "furnace") else {
        return false;
    };
    if recipe.ingredients.len() != 8 || recipe.result_count != 1 {
        return false;
    }
    let mut stone = std::collections::BTreeMap::new();
    for it in s.inventory.iter().take(36).flatten().filter(|it| {
        matches!(
            it.short(),
            "cobblestone" | "cobbled_deepslate" | "blackstone"
        )
    }) {
        *stone.entry(it.id.clone()).or_insert(0) += it.count;
    }
    workshop::can_craft(recipe, &stone)
}

impl Forage {
    pub(super) fn field_chicken<'a>(
        &self,
        s: &'a Snapshot,
        w: &dyn BlockView,
        resurvey: bool,
    ) -> Option<&'a EntityInfo> {
        if !self.allow_kitchen
            || !s.integrated
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || !s.health.is_finite()
            || s.health < 10.
            || !(9..=14).contains(&s.food)
            || s.inventory_pending
            || s.count("furnace") > 0
            || s.count("chicken") > 0
            || s.vehicle_id.is_some()
            || s.feet().y < 48
            || !s
                .entities
                .iter()
                .any(|e| e.short_kind() == "chicken" && e.pos.distance_sqr(s.pos) <= 49.)
        {
            return None;
        }
        let bag = &s.inventory[..s.inventory.len().min(36)];
        // The bird and the furnace each need a slot. During cooking,
        // placing the furnace and loading the raw item release those slots.
        let feather_room = bag
            .iter()
            .flatten()
            .any(|it| it.short() == "feather" && it.plain_stack && (1..=62).contains(&it.count));
        let free = bag.iter().filter(|slot| slot.is_none()).count();
        // On a moving food survey only, request a packing recheck. Never
        // treat a possible second slot as permission to start a hunt.
        let recheck = resurvey
            && free == 1
            && feather_room
            && s.count("cobblestone") >= 192
            && s.count("cobbled_deepslate") >= 192
            && !self
                .cover_probe
                .is_some_and(|t| s.tick.checked_sub(t).is_some_and(|age| age < 120));
        let needed = if feather_room { 2 } else { 3 };
        if (!recheck && free < needed)
            || bag
                .iter()
                .flatten()
                .any(|it| it.count > 0 && inventory::food_value(&it.id).is_some())
            || !bag
                .iter()
                .flatten()
                .any(|it| it.short() == "crafting_table" && it.count > 0)
            || !bag.iter().flatten().any(|it| {
                it.count > 0
                    && it.short().ends_with("_pickaxe")
                    && it.durability_left().is_some_and(|n| n >= 4)
            })
            || !bag.iter().flatten().any(|it| {
                it.count > 0
                    && inventory::attack_damage(it.short()) >= 5.
                    && it.durability_left().is_some_and(|n| n >= 2)
            })
            || inventory::armor_total(s) < 12
            || workshop::choose_fuel(s, "minecraft:chicken", 1).is_none()
            || !funded_furnace(s)
        {
            return None;
        }
        hunt_candidates(s, w, 0.0..=7., true)
            .into_iter()
            .find_map(|(e, _, drop)| {
                (drop == "chicken"
                    && !self.chicken_trip.is_some_and(|(tick, load, engaged)| {
                        load == 0
                            && s.tick.checked_sub(tick).is_some_and(|age| age < 120)
                            && (engaged || e.pos.distance_sqr(s.pos) > 25.)
                    })
                    && !e.fuse_lit
                    && quiet_shelf(s, w, e.pos)
                    && line_of_sight(w, s.eye(), e.eye())
                    && approach(s, w, e.pos))
                .then_some(e)
            })
    }
}
