//! Inventory-only fallback for a food search. The caller owns mission guards
//! and dispatches one normal, verified workshop craft.
use crate::{
    inventory::normalize,
    snapshot::{MAIN, Snapshot},
    workshop,
};
use std::collections::BTreeMap;

/// A bowl is reusable after eating. Avoid filling slots with unstackable stew.
pub(crate) fn can_make_stew(s: &Snapshot) -> bool {
    if s.menu.is_some()
        || s.screen_open
        || s.using_item
        || !s.inventory.iter().take(MAIN.end).any(Option::is_none)
        || s.inventory
            .iter()
            .flatten()
            .any(|it| it.short() == "mushroom_stew")
    {
        return false;
    }
    let Some(recipe) = workshop::find_recipe(s, "mushroom_stew") else {
        return false;
    };
    if recipe.result_count != 1
        || (recipe.width, recipe.height) != (0, 0)
        || recipe.ingredients.len() != 3
    {
        return false;
    }
    // Check all alternatives, since the executor may choose any of them.
    let mut bowls = 0;
    for cell in &recipe.ingredients {
        if cell.len() == 1 && normalize(&cell[0]) == "minecraft:bowl" {
            bowls += 1;
        } else if cell.is_empty()
            || !cell.iter().all(|id| {
                matches!(
                    normalize(id).as_str(),
                    "minecraft:red_mushroom"
                        | "minecraft:brown_mushroom"
                        | "minecraft:shelf_mushroom"
                )
            })
        {
            return false;
        }
    }
    let mut have = BTreeMap::new();
    for item in s.inventory.iter().take(MAIN.end).flatten() {
        *have.entry(normalize(&item.id)).or_insert(0) += item.count;
    }
    bowls == 1 && workshop::can_craft(recipe, &have)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{Item, RecipeInfo};

    fn kit() -> Snapshot {
        let options = vec![
            "red_mushroom".into(),
            "brown_mushroom".into(),
            "shelf_mushroom".into(),
        ];
        let mut s = Snapshot {
            inventory: vec![None; 41],
            recipes: vec![RecipeInfo {
                result: "minecraft:mushroom_stew".into(),
                result_count: 1,
                ingredients: vec![options.clone(), vec!["minecraft:bowl".into()], options],
                ..Default::default()
            }]
            .into(),
            ..Default::default()
        };
        s.inventory[0] = Some(Item::new("bowl", 1));
        s.inventory[1] = Some(Item::new("shelf_mushroom", 2));
        s
    }

    #[test]
    fn counts_two_actual_mushrooms_in_main_slots() {
        let mut s = kit();
        assert!(can_make_stew(&s));
        s.inventory[1] = Some(Item::new("brown_mushroom", 1));
        s.inventory[40] = Some(Item::new("red_mushroom", 1));
        assert!(!can_make_stew(&s));
        s.inventory.swap(40, 35);
        assert!(can_make_stew(&s));
        s.inventory[0] = None;
        assert!(!can_make_stew(&s));
    }

    #[test]
    fn follows_older_recipe_and_rejects_unrelated_substitutions() {
        let mut s = kit();
        let r = &mut std::sync::Arc::make_mut(&mut s.recipes)[0];
        r.ingredients[0] = vec!["red_mushroom".into()];
        r.ingredients[2] = vec!["brown_mushroom".into()];
        s.inventory[1] = Some(Item::new("red_mushroom", 2));
        assert!(!can_make_stew(&s));
        s.inventory[2] = Some(Item::new("brown_mushroom", 1));
        assert!(can_make_stew(&s));
        std::sync::Arc::make_mut(&mut s.recipes)[0].ingredients[0].push("diamond".into());
        assert!(!can_make_stew(&s));
        s.recipes = Default::default();
        assert!(!can_make_stew(&s));
    }

    #[test]
    fn requires_idle_grid_and_space_for_one_serving() {
        let mut s = kit();
        s.screen_open = true;
        assert!(!can_make_stew(&s));
        s.screen_open = false;
        s.inventory[2] = Some(Item::new("mushroom_stew", 1));
        assert!(!can_make_stew(&s));
        s.inventory[2..36].fill(Some(Item::new("dirt", 64)));
        assert!(!can_make_stew(&s));
    }
}
