//! Shared readiness criteria for a conventional deep lava search. Cooking
//! may cover the ration deficit. It cannot waive the original travel checks.
use super::*;

pub(crate) const BANK_Y: i32 = -54; // the player's feet, one above the deep lava surface
pub(crate) const FLIGHT: i32 = 4;
// Keep the entire flat part within a reverse trail leg (24), with room
// for a rising step. A horizontal dead end must retain a route up.
pub(crate) const FLAT_LEGS: u32 = 5;
// Beyond the ordinary survey, fund every remaining cut before starting
// another flight. The caller must independently prove a dry stair return.
pub(crate) const LONG_GALLERY: u32 = 12;
pub(super) const GALLERY_RESERVE: u32 = 12;

// Only grow a furnace load already planned for a buried diamond departure.
// This checks gear and provisions, never grants a heading or a longer dig.
// At depth the probe independently verifies the recorded dry stair and all
// remaining wear, pack and food requirements on each flight.
pub(super) fn can_batch_gallery(s: &Snapshot, args: &Json) -> bool {
    (BANK_Y + 1..=0).contains(&s.feet().y)
        && args.get("lakeSearchLegs").is_none()
        && args.b("prepareSurfaceProbe") != Some(true)
        && s.damage_taken == 0.
        && s.inventory.iter().take(36).filter(|it| it.is_none()).count() >= 3
        && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(s.pos) <= 256.)
        && equipped_with_return(s, 0, 2 * FLIGHT as u32 * (LONG_GALLERY - FLAT_LEGS))
}

pub(crate) fn gallery_ready(s: &Snapshot, flat: u32) -> bool {
    (FLAT_LEGS..LONG_GALLERY).contains(&flat)
        && s.feet().y == BANK_Y
        && reserve(s) >= GALLERY_RESERVE
        && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 2
        && equipped_with_return(s, FLAT_LEGS, 2 * FLIGHT as u32 * (LONG_GALLERY - flat))
}

fn prepared(id: &str) -> bool {
    matches!(
        id,
        "cooked_beef"
            | "cooked_porkchop"
            | "cooked_chicken"
            | "cooked_mutton"
            | "cooked_cod"
            | "cooked_salmon"
            | "cooked_rabbit"
            | "bread"
            | "baked_potato"
            | "apple"
            | "golden_carrot"
            | "carrot"
            | "sweet_berries"
            | "glow_berries"
            | "melon_slice"
    )
}

pub(crate) fn reserve(s: &Snapshot) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|it| prepared(it.short()))
        .map(|it| it.nutrition * it.count)
        .sum()
}

// Prefer a filling meal, but accept one snack that reaches the same
// departure threshold as a naturally fed player. Keep eight points in reserve.
pub(crate) fn travel_bite(s: &Snapshot) -> Option<usize> {
    if !(14..18).contains(&s.food)
        || s.health < 20.
        || s.damage_taken > 0.
        || s.using_item
        || !equipped_except_hunger(s, 0, 0)
    {
        return None;
    }
    let carried = reserve(s);
    s.inventory
        .iter()
        .take(36)
        .enumerate()
        .filter_map(|(slot, stack)| {
            let it = stack.as_ref()?;
            let (n, saturation) = food_value(&it.id)?;
            (prepared(it.short())
                && it.count > 0
                && n == it.nutrition
                && n + s.food >= 18
                && carried >= 8 + n)
                .then_some(((saturation * 10.) as u32, slot))
        })
        .max()
        .map(|(_, slot)| slot)
}

// A low valley is not an existing mine. Look for a real rock ceiling
// above the standing room, not a tree, a single ledge or an unloaded cell.
// The probe must separately verify a dry way back up before the first cut.
pub(crate) fn mine_cover(w: &dyn BlockView, feet: BlockPos) -> bool {
    if w.min_y() > BANK_Y - 2 {
        return false;
    }
    let mut rock = false;
    for dy in 2..=8 {
        let Some(b) = w.block(feet.offset(0, dy, 0)) else {
            return false;
        };
        if b.is_air() && !rock {
            continue;
        }
        if !b.full()
            || !b.standable()
            || b.falls
            || b.avoid_break
            || !matches!(
                b.id.as_str(),
                "stone"
                    | "deepslate"
                    | "tuff"
                    | "granite"
                    | "diorite"
                    | "andesite"
                    | "sandstone"
                    | "red_sandstone"
                    | "calcite"
                    | "smooth_basalt"
                    | "dripstone_block"
            )
        {
            return false;
        }
        if rock {
            return true;
        }
        rock = true;
    }
    false
}

// The common budget includes every cut from the actual departure level.
// The caller chooses between extending a mine and a new surface descent.
pub(crate) fn equipped(s: &Snapshot, flat: u32) -> bool {
    equipped_with_return(s, flat, 0)
}

pub(crate) fn equipped_with_return(s: &Snapshot, flat: u32, extra_cuts: u32) -> bool {
    s.food >= 18 && equipped_except_hunger(s, flat, extra_cuts)
}

fn wear(y: i32, flat: u32) -> u32 {
    3 * (y - BANK_Y) as u32 + 2 * FLIGHT as u32 * (FLAT_LEGS - flat) + 96
}

fn diamond_left(s: &Snapshot) -> u32 {
    s.inventory.iter().take(36).flatten()
        .filter(|it| matches!(it.short(), "diamond_pickaxe" | "netherite_pickaxe"))
        .filter_map(|it| it.durability_left()).max().unwrap_or(0)
}

pub(crate) fn iron_left(s: &Snapshot, slot: usize) -> Option<u32> {
    let it = s.item(slot)?;
    (slot < 9 && it.short() == "iron_pickaxe" && it.count == 1
        && it.plain_tool && it.enchantments.is_empty())
        .then(|| it.durability_left()).flatten()
}

// Underwrite only the above-zero stair cuts with one immediately selectable
// pick. Return its slot and stop-wear for this flight. Air or cheap soil
// reduces the deficit automatically on the next grounded handoff.
pub(crate) fn probe_iron(s: &Snapshot) -> Option<(usize, u32)> {
    let y = s.feet().y;
    if !(1..=320).contains(&y) { return None; }
    let left = diamond_left(s);
    if left < wear(0, 0) || left >= wear(y, 0) { return None; }
    let shortfall = wear(y, 0) - left;
    (0..9).find_map(|slot| {
        let floor = iron_left(s, slot)?.checked_sub(shortfall)?;
        (floor >= 3).then_some((slot, floor))
    })
}

fn equipped_except_hunger(s: &Snapshot, flat: u32, extra_cuts: u32) -> bool {
    if !s.integrated
        || !s.in_world
        || s.dead
        || s.creative
        || !s.on_ground
        || s.screen_open
        || s.menu.is_some()
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.hurt_time > 0
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !(BANK_Y..=320).contains(&s.feet().y)
        || flat > FLAT_LEGS
        || s.health < 18.
        || s.count("water_bucket") == 0
        || s.count("obsidian") >= 10
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 144.
        })
    {
        return false;
    }
    // Three cuts per descent, two per level step and a fresh reserve
    // for the actual obsidian and an obstructed return.
    let pack = &s.inventory[..s.inventory.len().min(36)];
    (diamond_left(s) >= wear(s.feet().y, flat).saturating_add(extra_cuts)
        || extra_cuts == 0 && flat == 0 && probe_iron(s).is_some())
        && (s.count("obsidian") > 0 || pack.iter().any(Option::is_none))
}

// Cooking while searching for a replacement probe does not authorize
// digging. Check the same gear, danger, inventory and return-wear budget
// without requiring the full stomach this batch is intended to restore.
pub(super) fn hungry_bank(s: &Snapshot, w: &dyn BlockView) -> bool {
    (15..18).contains(&s.food)
        && s.health >= 20.
        && s.damage_taken == 0.
        && s.feet().y >= 48
        && equipped_except_hunger(s, 0, 0)
        && reserve(s) == 0
        && !mine_cover(w, s.feet())
}

pub(super) fn before_probe(s: &Snapshot, w: &dyn BlockView, next: &Json, args: &Json) -> bool {
    args.b("creditsRun") == Some(true)
        && args.b("prepareDeepMeal") == Some(true)
        && args.b("freshWorld") == Some(true)
        && ["explore", "allowBreak", "allowPlace"]
            .iter()
            .all(|k| args.b(k) != Some(false))
        && next.s("kind") == Some("scout")
        && next.b("seekLake") != Some(true)
        && next
            .get("lookFor")
            .and_then(Json::as_array)
            .is_some_and(|targets| {
                ["obsidian", "lava"]
                    .iter()
                    .all(|&id| targets.iter().any(|v| v.as_str() == Some(id)))
            })
        && equipped(s, 0)
        && (mine_cover(w, s.feet())
            || args.b("prepareSurfaceProbe") == Some(true)
                && args.i("lakeSearchLegs").is_none()
                && s.feet().y >= 48
                && w.min_y() <= BANK_Y - 2
                && (2..=6).all(|dy| {
                    w.block(s.feet().offset(0, dy, 0))
                        .is_some_and(|b| b.is_air())
                }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };

    fn setup() -> (Snapshot, GridWorld, Json) {
        let mut world = GridWorld::flat();
        world.ground = -17;
        for y in [-12, -11] {
            world.set(BlockPos::new(0, y, 0), "deepslate");
        }
        let mut sim = Sim::new(world, Vec3::new(0.5, -17., 0.5));
        for (i, (id, n)) in [
            ("diamond_pickaxe", 1),
            ("water_bucket", 1),
            ("iron_chestplate", 1),
            ("iron_leggings", 1),
            ("iron_boots", 1),
            ("iron_helmet", 1),
            ("iron_sword", 1),
            ("shield", 1),
            ("furnace", 1),
            ("porkchop", 3),
            ("dark_oak_planks", 2),
            ("stick", 2),
            ("bucket", 1),
            ("crafting_table", 1),
            ("cobblestone", 40),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(i, id, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let a = Json::obj()
            .with("goal", "dragon")
            .with("freshWorld", true)
            .with("creditsRun", true)
            .with("allowBreak", true)
            .with("allowPlace", true)
            .with("surveyLakes", false)
            .with("pinnedGather", true)
            .with("prepareDeepMeal", true);
        (s, sim.world, a)
    }

    #[test]
    fn iron_funds_only_a_verified_upper_stair_shortfall() {
        let (mut s, _, _) = setup();
        s.pos.y = 68.;
        s.inventory[2] = Some(Item::new("iron_pickaxe", 1));
        let pick = s.inventory[0].as_mut().unwrap();
        pick.damage = pick.max_damage - 469;
        let iron = s.inventory[2].as_mut().unwrap();
        iron.damage = iron.max_damage - 135;
        assert_eq!(probe_iron(&s), Some((2, 102)));
        assert!(equipped(&s, 0));
        assert!(!equipped_with_return(&s, 0, 1));
        s.inventory.swap(2, 20);
        assert!(!equipped(&s, 0));
        s.inventory.swap(2, 20);
        s.inventory[2].as_mut().unwrap().plain_tool = false;
        assert!(!equipped(&s, 0));
        s.inventory[2].as_mut().unwrap().plain_tool = true;
        s.inventory[0].as_mut().unwrap().damage += 172;
        s.inventory[2].as_mut().unwrap().damage = 0;
        assert!(!equipped(&s, 0), "lower mine requires its own diamond budget");
        s.inventory[0].as_mut().unwrap().damage -= 172;
        let iron = s.inventory[2].as_mut().unwrap();
        iron.damage = iron.max_damage - 35;
        assert!(!equipped(&s, 0));
        s.inventory[2].as_mut().unwrap().damage -= 1;
        while s.feet().y > BANK_Y {
            assert!(equipped(&s, 0));
            let assist = probe_iron(&s);
            let steps = FLIGHT.min(s.feet().y - BANK_Y);
            for _ in 0..steps * 3 {
                let slot = assist.filter(|&(i, floor)| iron_left(&s, i).unwrap() > floor)
                    .map_or(0, |(i, _)| i);
                s.inventory[slot].as_mut().unwrap().damage += 1;
            }
            s.pos.y -= f64::from(steps);
        }
        assert_eq!(iron_left(&s, 2), Some(3));
        assert!(probe_iron(&s).is_none());
        for flat in 0..FLAT_LEGS {
            assert!(equipped(&s, flat));
            s.inventory[0].as_mut().unwrap().damage += 2 * FLIGHT as u32;
        }
        assert_eq!(diamond_left(&s), 96);
        assert!(equipped(&s, FLAT_LEGS));
        s.inventory[0].as_mut().unwrap().damage += 1;
        assert!(!equipped(&s, FLAT_LEGS));
    }

    #[test]
    fn meal_requires_mine_cover_even_below_zero_and_respects_the_campaign_gate() {
        let (mut s, _, a) = setup();
        let scout = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["obsidian", "lava"]);
        for level in [-17, -6, 4] {
            let mut w = GridWorld::flat();
            w.ground = level;
            s.pos = BlockPos::new(0, level, 0).bottom_center();
            assert!(!before_probe(&s, &w, &scout, &a));
            w.set(s.feet().offset(0, 3, 0), "stone");
            assert!(!before_probe(&s, &w, &scout, &a));
            w.set(s.feet().offset(0, 4, 0), "andesite");
            assert!(before_probe(&s, &w, &scout, &a));
            for key in [
                "prepareDeepMeal",
                "freshWorld",
                "explore",
                "creditsRun",
                "allowBreak",
                "allowPlace",
            ] {
                assert!(!before_probe(&s, &w, &scout, &a.clone().with(key, false)));
            }
            w.set(s.feet().offset(0, 3, 0), "gravel");
            assert!(!before_probe(&s, &w, &scout, &a));
        }
    }

    #[test]
    fn surface_probe_batches_a_second_mutton_before_the_next_bite() {
        let (mut s, _, a) = setup();
        s.pos = BlockPos::new(0, 87, 0).bottom_center();
        let mut w = GridWorld::flat();
        w.ground = 87;
        let args = a.with("prepareSurfaceProbe", true);
        s.inventory[9] = Some(Item::new("mutton", 2));
        s.inventory[10] = Some(Item::new("oak_planks", 4));
        s.inventory[11] = None;
        s.inventory[15] = Some(Item::new("cooked_mutton", 1));
        let step = |s: &Snapshot| {
            plan(s, &w, &EventStore::new("qa".into()), &args)
                .get("next")
                .unwrap()
                .clone()
        };
        let meal = step(&s);
        assert_eq!(meal.b("portalMeal"), Some(true), "{meal}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("output"), Some("minecraft:cooked_mutton"));
        assert_eq!(job.i("count"), Some(2));
        assert_eq!(job.b("cleanupAfter"), Some(true));
        let mut fed = s.clone();
        fed.inventory[9] = None;
        fed.inventory[15] = Some(Item::new("cooked_mutton", 2));
        assert!(reserve(&fed) >= TRAVEL_MINIMUM);
        assert_ne!(step(&fed).b("portalMeal"), Some(true));

        // One spare board, or a second cold start reserved for ore,
        // still permits the original minimum batch.
        for (boards, ore) in [(3, false), (4, true)] {
            let mut scarce = s.clone();
            scarce.inventory[10] = Some(Item::new("oak_planks", boards));
            if ore {
                scarce.inventory[16] = Some(Item::new("raw_iron", 1));
            }
            let meal = step(&scarce);
            assert_eq!(meal.get("arguments").and_then(|j| j.i("count")), Some(1), "{meal}");
        }
        let mut loaded = s.clone();
        loaded.inventory[10] = Some(Item::new("oak_planks", 2));
        let mut pick = Item::new("iron_pickaxe", 1);
        pick.max_damage = 250;
        pick.damage = 148;
        loaded.inventory[16] = Some(pick);
        let meals = step(&loaded);
        assert_eq!(meals.get("arguments").and_then(|j| j.i("count")), Some(2), "{meals}");
        for mode in ["worn", "unknown", "ore", "absent"] {
            let mut other = loaded.clone();
            match mode {
                "worn" => other.inventory[16].as_mut().unwrap().damage = 155,
                "unknown" => other.inventory[16].as_mut().unwrap().max_damage = 0,
                "ore" => other.inventory[17] = Some(Item::new("raw_iron", 1)),
                _ => other.inventory[16] = None,
            }
            assert_ne!(step(&other).b("portalMeal"), Some(true), "{mode}");
        }
        s.entities.push(EntityInfo {
            hostile: true,
            alive: true,
            pos: s.pos.add(Vec3::new(15.08, 0., 0.)),
            ..Default::default()
        });
        assert_ne!(step(&s).b("portalMeal"), Some(true));
        s.entities.clear();
        assert_eq!(step(&s).b("portalMeal"), Some(true));
    }

    #[test]
    fn late_bank_scout_cooks_beef_with_incidental_ore_only_when_fuel_covers_both() {
        let (mut s, _, a) = setup();
        let w = GridWorld::flat();
        s.pos = BlockPos::new(0, 64, 0).bottom_center();
        s.inventory[9] = Some(Item::new("beef", 3));
        s.inventory[11] = Some(Item::new("oak_planks", 2));
        s.inventory[15] = Some(Item::new("cooked_chicken", 1));
        s.inventory[16] = Some(Item::new("raw_iron", 1));
        s.inventory[17] = Some(Item::new("coal", 8));
        let step = |s: &Snapshot, args: &Json| {
            plan(s, &w, &EventStore::new("qa".into()), args)
                .get("next")
                .unwrap()
                .clone()
        };
        assert_eq!(step(&s, &a).s("kind"), Some("scout"));
        let a = a.with("prepareSurfaceProbe", true);
        let meal = step(&s, &a);
        assert_eq!(meal.b("portalMeal"), Some(true), "{meal}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("input"), Some("minecraft:beef"));
        assert_eq!(job.s("fuel"), Some("minecraft:coal"));
        assert_eq!(job.i("count"), Some(1));
        for (fuel, ore) in [(1, 1), (2, 9)] {
            s.inventory[17] = Some(Item::new("coal", fuel));
            s.inventory[16] = Some(Item::new("raw_iron", ore));
            assert_ne!(step(&s, &a).b("portalMeal"), Some(true));
        }
        s.inventory[17] = Some(Item::new("coal", 8));
        s.inventory[18] = Some(Item::new("cooked_beef", 1));
        assert_ne!(step(&s, &a).b("portalMeal"), Some(true));
    }

    #[test]
    fn loose_ore_and_a_log_fund_separate_meal_and_iron_starts() {
        let (mut s, _, args) = setup();
        s.pos = BlockPos::new(0, 64, 0).bottom_center();
        let w = GridWorld::flat();
        let args = args.with("prepareSurfaceProbe", true);
        s.inventory[9] = Some(Item::new("beef", 3));
        s.inventory[10] = Some(Item::new("spruce_log", 1));
        s.inventory[15] = Some(Item::new("cooked_rabbit", 1));
        s.inventory[16] = Some(Item::new("raw_iron", 1));
        s.recipes = vec![crate::snapshot::RecipeInfo {
            id: "minecraft:spruce_planks".into(), result: "minecraft:spruce_planks".into(),
            result_count: 4, width: 1, height: 1,
            ingredients: vec![vec!["minecraft:spruce_log".into()]],
        }].into();
        let step = |s: &Snapshot| plan(s, &w, &EventStore::new("qa".into()), &args)
            .get("next").unwrap().clone();
        let boards = step(&s);
        assert_eq!(boards.b("deepMealBoards"), Some(true), "{boards}");
        assert_eq!(boards.s("recipe"), Some("minecraft:spruce_planks"));
        s.inventory[10] = Some(Item::new("spruce_planks", 4));
        let meal = step(&s);
        assert_eq!(meal.b("portalMeal"), Some(true), "{meal}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("input"), Some("minecraft:beef"));
        assert_eq!(job.s("fuel"), Some("minecraft:spruce_planks"));
        assert_eq!(job.i("count"), Some(1));
        for (boards, ore) in [(3, 1), (4, 2)] {
            s.inventory[10] = Some(Item::new("spruce_planks", boards));
            s.inventory[16] = Some(Item::new("raw_iron", ore));
            s.inventory[17] = Some(Item::new("oak_planks", 1));
            assert_ne!(step(&s).b("portalMeal"), Some(true));
        }
    }

    #[test]
    fn conventional_scout_batches_a_gallery_reserve_then_requires_a_receipt() {
        let (mut s, w, a) = setup();
        let mut history = EventStore::new("qa".into());
        let run =
            |s: &Snapshot, a: &Json, h: &EventStore| plan(s, &w, h, a).get("next").unwrap().clone();
        let old = run(&s, &a.clone().with("prepareDeepMeal", false), &history);
        assert_eq!(old.s("kind"), Some("scout"), "{old}");
        assert_eq!(reserve(&s), 0);
        let meal = run(&s, &a, &history);
        assert_eq!(meal.b("portalMeal"), Some(true), "{meal}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("output"), Some("minecraft:cooked_porkchop"));
        assert_eq!(job.i("count"), Some(2));
        assert_eq!(job.b("cleanupAfter"), Some(true));
        history.push("mission_ended", 0, Json::obj().with("next", meal));
        assert_eq!(run(&s, &a, &history), old);
        s.inventory[9] = Some(Item::new("porkchop", 1));
        s.inventory[15] = Some(Item::new("cooked_porkchop", 2));
        assert_eq!(reserve(&s), 16);
        s.pos.y = BANK_Y as f64;
        assert!(gallery_ready(&s, FLAT_LEGS));
        s.pos.y = -17.;
        assert_eq!(
            run(&s, &a, &EventStore::new("qa".into())).s("kind"),
            Some("scout")
        );
    }
    #[test]
    fn optional_gallery_batch_never_loses_the_funded_short_probe() {
        let (s, w, a) = setup();
        for guard in ["cap", "fuel", "split", "short", "slots", "wear", "threat", "enough"] {
            let (mut t, mut args) = (s.clone(), a.clone());
            match guard {
                "cap" => args.set("lakeSearchLegs", 48),
                "fuel" => t.inventory[10] = Some(Item::new("dark_oak_planks", 1)),
                "split" => {
                    t.inventory[10] = Some(Item::new("dark_oak_planks", 1));
                    t.inventory[15] = t.inventory[10].clone();
                }
                "short" => {
                    // Eight points raw qualify for travel, but no pair of
                    // identical ingredients can be loaded in this furnace.
                    t.inventory[9] = Some(Item::new("porkchop", 1));
                    t.inventory[15] = Some(Item::new("beef", 1));
                    t.inventory[16] = Some(Item::new("mutton", 1));
                }
                "slots" => {
                    for slot in 15..34 { t.inventory[slot] = Some(Item::new("dirt", 64)); }
                }
                "wear" => {
                    let pick = t.inventory[0].as_mut().unwrap();
                    pick.damage = pick.max_damage - 260;
                }
                "threat" => t.entities.push(EntityInfo {
                    hostile: true, alive: true, pos: t.pos.add(Vec3::new(14.,0.,0.)), ..Default::default()
                }),
                _ => t.inventory[15] = Some(Item::new("cooked_chicken", 1)),
            }
            let result = plan(&t, &w, &EventStore::new("qa".into()), &args);
            let job = result.get("next").unwrap().get("arguments").unwrap();
            assert_eq!(job.i("count"), Some(1), "{guard}: {result}");
            assert_eq!(job.s("fuel"), Some("minecraft:dark_oak_planks"));
        }
    }

    #[test]
    fn deep_meal_preserves_handles_and_refuses_unsafe_or_incomplete_batches() {
        let (s, w, a) = setup();
        for guard in ["fuel", "single", "wear", "water", "hostile", "injury"] {
            let mut t = s.clone();
            match guard {
                "fuel" => t.inventory[11] = None,
                "single" => {
                    t.inventory[9] = Some(Item::new("salmon", 1));
                }
                "wear" => t.inventory[0].as_mut().unwrap().damage = 1500,
                "water" => t.inventory[1] = None,
                "hostile" => t.entities.push(EntityInfo {
                    hostile: true,
                    alive: true,
                    pos: t.pos.add(Vec3::new(11., 0., 0.)),
                    ..Default::default()
                }),
                _ => t.health = 17.,
            }
            let mut survey = Survey::new(&t, &w);
            survey.can_cast = true;
            let scout = Json::obj()
                .with("kind", "scout")
                .with("lookFor", vec!["obsidian", "lava"]);
            assert!(
                survey
                    .portal_meal(&scout, &EventStore::new("qa".into()), &a)
                    .is_none(),
                "{guard}"
            );
        }
    }
}
