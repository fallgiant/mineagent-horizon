//! Optional early survival routes. Only ever replace one pending action.
//! Every workshop output and gathered drop is verified by the mission executor.
use crate::{
    Json,
    agent::EventStore,
    blocks::{BlockView, Fluid},
    geom::BlockPos,
    inventory::{self, normalize},
    path::{self, Goal, PathContext},
    snapshot::{Item, Snapshot},
    workshop,
};

fn stock(s: &Snapshot, id: &str) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short() == id)
        .map(|i| i.count)
        .sum()
}

fn target(s: &Snapshot, item: &str, add: u32) -> Json {
    Json::obj()
        .with("kind", "inventory")
        .with("item", normalize(item))
        .with("count", s.count(item) + add)
}

fn recipe(s: &Snapshot, id: &str, ingredient: &str, n: usize, result: u32) -> bool {
    workshop::find_recipe(s, id).is_some_and(|r| {
        r.result_count == result
            && r.ingredients.len() == n
            && (n > 1 || r.fits_2x2())
            && r.ingredients
                .iter()
                .all(|cell| cell.len() == 1 && normalize(&cell[0]) == normalize(ingredient))
    })
}

fn craft(s: &Snapshot, item: &str, count: u32, reason: &str) -> Option<Json> {
    workshop::can_accept(s, &Item::new(item, count)).then(|| {
        Json::obj()
            .with("kind", "craft")
            .with("reason", reason)
            .with("tool", "crafting.craft")
            .with(
                "arguments",
                Json::obj()
                    .with("item", normalize(item))
                    .with("count", count)
                    .with("autoCraftingTable", true)
                    .with("cleanupPlacedTable", true),
            )
            .with("verify", vec![target(s, item, count)])
    })
}

fn inventory_route(s: &Snapshot, w: &dyn BlockView, next: &Json, iron: bool, food: bool) -> Option<Json> {
    if food && stock(s, "crafting_table") > 0 && recipe(s, "bread", "wheat", 3, 1) {
        let n = (stock(s, "wheat") / 3).min(3);
        if n >= 2 && workshop::station_site(s, w, &[]).is_some() {
            return craft(s, "bread", n, "Bake the carried wheat in a single table visit.");
        }
        if n == 0 && stock(s, "hay_block") > 0 && recipe(s, "wheat", "hay_block", 1, 9) {
            return craft(
                s,
                "wheat",
                9,
                "Unpack one carried bale before seeking another food source.",
            );
        }
    }
    if food && matches!(next.s("kind"), Some("forage" | "scout")) && crate::fieldcraft::can_make_stew(s) {
        return craft(s, "mushroom_stew", 1, "Make one serving from carried mushrooms.");
    }
    if !iron {
        return None;
    }
    for (source, out) in [("iron_block", "iron_ingot"), ("raw_iron_block", "raw_iron")] {
        if stock(s, source) > 0
            && recipe(s, out, source, 1, 9)
            && (source == "iron_block" || stock(s, "raw_iron") == 0 && next.s("kind") != Some("smelt"))
        {
            return craft(s, out, 9, "Use a carried iron block before opening another vein.");
        }
    }

    // A single coal burns for eight ordinary smelts. Only extend a private
    // smelt when the full batch is already in hand and the armor is still due.
    let a = next.get("arguments")?;
    let wanted = a.i("count")?;
    if next.s("tool") != Some("furnace.smelt")
        || a.s("input") != Some("minecraft:raw_iron")
        || a.s("output") != Some("minecraft:iron_ingot")
        || a.b("privateFurnace") != Some(true)
        || !matches!(a.s("fuel"), Some("minecraft:coal" | "minecraft:charcoal"))
        || stock(s, "furnace") == 0
        || stock(s, "coal") + stock(s, "charcoal") == 0
        || s.food < 18
    {
        return None;
    }
    let mut due = 0u32;
    for (piece, n) in [
        ("iron_chestplate", 8),
        ("iron_leggings", 7),
        ("iron_helmet", 5),
        ("iron_boots", 4),
    ] {
        if !s.inventory.iter().flatten().any(|it| {
            inventory::armor_slot(&it.id) == inventory::armor_slot(piece)
                && inventory::armor_points(&it.id) >= inventory::armor_points(piece)
                && it.durability_left().is_none_or(|v| v > 3)
        }) {
            due += n;
        }
    }
    let n = stock(s, "raw_iron")
        .min(8)
        .min(due.saturating_sub(stock(s, "iron_ingot")).max(wanted as u32));
    if n <= wanted as u32 || !workshop::can_accept(s, &Item::new("iron_ingot", n)) {
        return None;
    }
    Some(
        next.clone()
            .with("arguments", a.clone().with("count", n))
            .with("verify", vec![target(s, "iron_ingot", n)])
            .with(
                "reason",
                "Finish a coal batch for the next armor pieces before recovering the furnace.",
            ),
    )
}

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
        && [p, p.up()].into_iter().all(|q| {
            w.block(q).is_some_and(|b| {
                b.passable()
                    && b.fluid == Fluid::None
                    && !matches!(
                        b.id.as_str(),
                        "nether_portal" | "end_portal" | "wheat" | "carrots" | "potatoes" | "beetroots"
                    )
            })
        })
}

fn reachable(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    // Mining uses side stances. Goal::GetTo alone can incorrectly choose to
    // stand on the target when it is embedded in the floor.
    let mut goals = Vec::new();
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for dy in [-1, 0, 1] {
            let q = p.offset(x, dy, z);
            if dry(w, q)
                && crate::interact::exposed_hit(w, q.bottom_center().add(crate::geom::Vec3::new(0., 1.62, 0.)), p)
                    .is_some()
            {
                goals.push(Goal::Block(q));
            }
        }
    }
    if goals.is_empty() {
        return false;
    }
    let route = path::plan(&ctx, s.feet(), &Goal::Any(goals), 240);
    route.complete
        && route.moves.len() <= 16
        && route.cost <= 85.
        && route.moves.iter().all(|m| {
            m.breaks.is_empty()
                && m.place.is_none()
                && dry(w, m.to)
                && m.to.down() != p
                && !s
                    .entities
                    .iter()
                    .any(|e| e.alive && e.hostile && e.pos.distance_sqr(m.to.center()) < 64.)
        })
}

// Restrict bales to exposed, freestanding hay on a path or natural soil.
// A village landmark corroborates the site but never authorizes opening loot.
fn bale(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    if !w
        .block(p.down())
        .is_some_and(|b| matches!(b.id.as_str(), "grass_block" | "dirt" | "dirt_path" | "coarse_dirt"))
        || !w.block(p.up()).is_some_and(|b| b.is_air())
        || s.entities
            .iter()
            .any(|e| e.alive && e.pos.distance_sqr(p.center()) < 2.25)
    {
        return false;
    }
    let mut village = s.entities.iter().any(|e| {
        e.alive
            && !e.is_player
            && !e.custom_named
            && e.short_kind() == "villager"
            && e.pos.distance_sqr(p.center()) < 18. * 18.
    });
    for x in -1..=1 {
        for z in -1..=1 {
            let q = p.offset(x, 0, z);
            for y in 0..=1 {
                let Some(b) = w.block(q.offset(0, y, 0)) else {
                    return false;
                };
                if !matches!(
                    b.id.as_str(),
                    "air" | "short_grass" | "tall_grass" | "hay_block" | "grass_block" | "dirt_path"
                ) {
                    return false;
                }
            }
            village |= w.block(q.down()).is_some_and(|b| b.id == "dirt_path");
        }
    }
    village
}

fn vein(s: &Snapshot, w: &dyn BlockView, p: BlockPos, id: &str) -> bool {
    let Some(b) = w.block(p) else { return false };
    let Some(tool) = inventory::best_tool_for(s, &b).and_then(|j| s.item(j)) else {
        return false;
    };
    let obsidian = id == "obsidian";
    if !matches!(tool.short(), "diamond_pickaxe" | "netherite_pickaxe")
        && (obsidian || !matches!(tool.short(), "iron_pickaxe" | "stone_pickaxe" | "copper_pickaxe"))
    {
        return false;
    }
    if !w.block(p.down()).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "stone" | "deepslate" | "tuff" | "andesite" | "granite" | "diorite"
        )
    }) || !w.block(p.up()).is_some_and(|b| b.is_air())
    {
        return false;
    }
    let mut evidence = 0;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let q = p.offset(dx, 0, dz);
        let Some(b) = w.block(q) else { return false };
        if !matches!(
            b.id.as_str(),
            "air" | "stone" | "tuff" | "deepslate" | "obsidian" | "deepslate_iron_ore" | "iron_ore"
        ) || !w.block(q.up()).is_some_and(|b| b.is_air())
        {
            return false;
        }
        let neighboring_vein = if obsidian {
            b.id == "obsidian"
        } else {
            matches!(b.id.as_str(), "deepslate_iron_ore" | "iron_ore" | "tuff")
        };
        if neighboring_vein {
            evidence += 1;
        }
    }
    // A flat sheet with no vertical pillar or ruin ornamentation. Do not
    // dismantle a frame, including one with missing corners.
    if obsidian {
        if evidence < 3 {
            return false;
        }
        for x in -3..=3 {
            for z in -3..=3 {
                for y in 0..=2 {
                    let Some(b) = w.block(p.offset(x, y, z)) else {
                        return false;
                    };
                    if b.dangerous
                        || b.fluid != Fluid::None
                        || b.avoid_break
                        || b.id == "obsidian" && y > 0
                        || matches!(
                            b.id.as_str(),
                            "crying_obsidian" | "nether_portal" | "netherrack" | "gold_block" | "stone_bricks"
                        )
                    {
                        return false;
                    }
                }
            }
        }
    }
    evidence >= 1
}

fn local(s: &Snapshot, w: &dyn BlockView, id: &str) -> Option<Json> {
    let f = s.feet();
    let mut sites = Vec::new();
    for dx in -12..=12 {
        for dz in -12..=12 {
            if dx * dx + dz * dz > 144 {
                continue;
            }
            for y in -1..=1 {
                let p = f.offset(dx, y, dz);
                if p == f.down() || !w.block(p).is_some_and(|b| b.id == id && b.breakable()) {
                    continue;
                }
                if id == "hay_block" && bale(s, w, p) || id != "hay_block" && vein(s, w, p, id) {
                    sites.push((f.dist_sqr(p), p));
                }
            }
        }
    }
    sites.sort_unstable();
    let (_, p) = sites.into_iter().take(4).find(|&(_, p)| reachable(s, w, p))?;
    Some(
        Json::obj()
            .with("kind", "gather")
            .with("tool", "baritone.mine")
            .with("observedAt", p.arr())
            .with("dimension", s.dimension.as_str())
            .with("noTerrainEdits", true)
            .with(
                "arguments",
                Json::obj().with("blocks", vec![normalize(id)]).with("quantity", 1),
            )
            .with(
                "reason",
                match id {
                    "hay_block" => "Collect an exposed village bale for three loaves.",
                    "raw_iron_block" => "Take an exposed raw iron block from a natural vein for nine raw iron.",
                    _ => "Use dry exposed obsidian without mining a portal frame.",
                },
            )
            .with("verify", vec![target(s, id, 1)]),
    )
}

// Only prepare ignition for a partially intact, empty aperture. The existing
// portal builder must independently preflight its foundation and placements
// after the real inventory gain. No world click or synthetic stock is used.
fn repair_igniter(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    let obsidian = stock(s, "obsidian");
    if !(1..=9).contains(&obsidian)
        || stock(s, "flint") == 0
        || stock(s, "iron_ingot") == 0
        || stock(s, "flint_and_steel") + stock(s, "fire_charge") > 0
        || inventory::throwaway_count(s) < 9
    {
        return None;
    }
    let r = workshop::find_recipe(s, "flint_and_steel")?;
    if r.result_count != 1
        || !r.fits_2x2()
        || r.ingredients.len() != 2
        || !["flint", "iron_ingot"].into_iter().all(|id| {
            r.ingredients
                .iter()
                .any(|cell| cell.len() == 1 && normalize(&cell[0]) == normalize(id))
        })
    {
        return None;
    }
    for x in -4..=4 {
        for z in -4..=4 {
            let base = s.feet().offset(x, 0, z);
            if w.block(base).is_none_or(|b| b.id != "obsidian") {
                continue;
            }
            for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                let at = |a: i32, y: i32| base.offset(a * dx, y, a * dz);
                if !(0..=1).all(|a| {
                    w.block(at(a, 0)).is_some_and(|b| b.id == "obsidian")
                        && (1..=3).all(|y| w.block(at(a, y)).is_some_and(|b| b.is_air()))
                }) {
                    continue;
                }
                let mut missing = 0;
                let other = [(-1, 1), (-1, 2), (-1, 3), (2, 1), (2, 2), (2, 3), (0, 4), (1, 4)];
                let feasible = other.into_iter().all(|(a, y)| {
                    w.block(at(a, y)).is_some_and(|b| {
                        if b.is_air() {
                            missing += 1;
                            true
                        } else {
                            b.id == "obsidian"
                        }
                    })
                });
                if feasible
                    && (1..=obsidian.min(3)).contains(&missing)
                    && (-1..=2).all(|a| {
                        (-1..=1).all(|side| {
                            let foot = at(a, 0).offset(side * dz, 0, -side * dx);
                            w.block(foot.down())
                                .is_some_and(|b| b.full() && b.standable() && !b.falls)
                                && (side == 0
                                    || (0..=4).all(|y| w.block(foot.offset(0, y, 0)).is_some_and(|b| b.is_air())))
                        })
                    })
                {
                    return craft(
                        s,
                        "flint_and_steel",
                        1,
                        "Prepare ignition for the nearby repairable frame before seeking diamonds.",
                    );
                }
            }
        }
    }
    None
}

fn seeks(next: &Json, ids: &[&str]) -> bool {
    let inputs = if next.s("kind") == Some("gather") {
        next.get("arguments").and_then(|a| a.get("blocks"))
    } else {
        next.get("lookFor")
    };
    inputs.and_then(Json::as_array).is_some_and(|arr| {
        arr.iter()
            .filter_map(|j| j.as_str())
            .any(|id| ids.contains(&id.trim_start_matches("minecraft:")))
    })
}

pub fn shortcut(
    s: &Snapshot,
    w: &dyn BlockView,
    events: &EventStore,
    args: &Json,
    stage: &str,
    next: &Json,
) -> Option<Json> {
    if !s.in_world
        || !s.on_ground
        || !s.pos.is_finite()
        || s.dead
        || s.creative
        || s.health < 12.
        || s.food < 8
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.screen_open
        || s.menu.is_some()
        || s.using_item
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || args.s("goal") != Some("dragon")
        || args.b("pinnedGather") != Some(true)
        || !matches!(next.s("kind"), Some("gather" | "scout" | "forage" | "smelt" | "craft"))
        || s.inventory.iter().take(36).filter(|slot| slot.is_none()).count() < 2
        || s.entities
            .iter()
            .any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos) < 100.)
    {
        return None;
    }
    // A mission restart must not repeatedly select a shortcut that just failed.
    if events
        .events
        .iter()
        .rev()
        .take_while(|e| {
            !matches!(e.kind.as_str(), "world_left" | "world_joined") && s.millis.saturating_sub(e.at_ms) < 90_000
        })
        .any(|e| e.kind == "mission_ended" && e.data.get("next").is_some_and(|n| n.b("shortcut") == Some(true)))
    {
        return None;
    }
    let food = stage == "food"
        || next.s("kind") == Some("scout")
            && !s
                .inventory
                .iter()
                .flatten()
                .any(|i| i.short() != "chicken" && inventory::food_value(&i.id).is_some());
    let iron = matches!(stage, "iron" | "armor" | "combat")
        && (seeks(next, &["iron_ore", "deepslate_iron_ore"]) || next.s("tool") == Some("furnace.smelt"));
    if let Some(step) = inventory_route(s, w, next, iron, food) {
        return Some(step.with("shortcut", true));
    }
    // World provenance comes from the fresh, private test runner. The absence
    // of loaded players on its own cannot establish ownership.
    if args.b("freshWorld") != Some(true)
        || args.b("allowBreak") != Some(true)
        || s.players
            .iter()
            .any(|(uuid, _)| uuid.is_empty() || !uuid.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player)
    {
        return None;
    }
    if stage == "eyes"
        && args.b("allowPlace") != Some(false)
        && seeks(next, &["obsidian", "diamond_ore", "deepslate_diamond_ore"])
        && let Some(step) = repair_igniter(s, w)
    {
        return Some(step.with("shortcut", true));
    }
    if food
        && stock(s, "crafting_table") > 0
        && stock(s, "hay_block") == 0
        && stock(s, "wheat") < 3
        && recipe(s, "wheat", "hay_block", 1, 9)
        && recipe(s, "bread", "wheat", 3, 1)
        && matches!(next.s("kind"), Some("forage" | "scout"))
        && let Some(step) = local(s, w, "hay_block")
    {
        return Some(step.with("shortcut", true));
    }
    let id = if iron
        && next.s("kind") != Some("smelt")
        && stock(s, "raw_iron_block") == 0
        && recipe(s, "raw_iron", "raw_iron_block", 1, 9)
    {
        "raw_iron_block"
    } else if stage == "eyes"
        && next.s("kind") == Some("scout")
        && seeks(next, &["obsidian"])
        && stock(s, "obsidian") < 10
    {
        "obsidian"
    } else {
        return None;
    };
    local(s, w, id).map(|n| n.with("shortcut", true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, RecipeInfo},
    };

    fn recipe_for(output: &str, n: u32, source: &str, m: usize) -> RecipeInfo {
        RecipeInfo {
            id: normalize(output),
            result: normalize(output),
            result_count: n,
            ingredients: vec![vec![normalize(source)]; m],
            width: m as u8,
            height: 1,
        }
    }
    fn test_run() -> (Snapshot, GridWorld, EventStore, Json) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.inventory[0] = Some(Item::new("crafting_table", 1));
        s.recipes = vec![
            recipe_for("wheat", 9, "hay_block", 1),
            recipe_for("bread", 1, "wheat", 3),
            recipe_for("iron_ingot", 9, "iron_block", 1),
            recipe_for("raw_iron", 9, "raw_iron_block", 1),
        ]
        .into();
        (
            s,
            sim.world,
            EventStore::new("qa".into()),
            Json::obj()
                .with("goal", "dragon")
                .with("pinnedGather", true)
                .with("allowBreak", true)
                .with("freshWorld", true),
        )
    }
    fn scout(id: &str) -> Json {
        Json::obj().with("kind", "scout").with("lookFor", vec![id])
    }
    fn village(w: &mut GridWorld) -> BlockPos {
        let p = BlockPos::new(9, 64, 0);
        w.set(p, "hay_block");
        w.set(p.down(), "grass_block");
        w.set(p.down().offset(1, 0, 0), "dirt_path");
        p
    }
    #[test]
    fn distant_hay_is_verified_before_unpacking_and_batch_baking() {
        let (mut s, mut w, e, a) = test_run();
        let p = village(&mut w);
        s.inventory[1] = Some(Item::new("stone_pickaxe", 1));
        let step = |s: &Snapshot| crate::progression::plan(s, &w, &e, &a).get("next").unwrap().clone();
        let first = step(&s);
        assert_eq!(first.s("kind"), Some("gather"), "{first}");
        assert_eq!(first.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(first.b("noTerrainEdits"), Some(true));
        s.inventory[2] = Some(Item::new("hay_block", 1));
        assert_eq!(step(&s).get("arguments").unwrap().i("count"), Some(9));
        s.inventory[2] = Some(Item::new("wheat", 9));
        let bread = step(&s);
        assert_eq!(bread.get("arguments").unwrap().i("count"), Some(3));
        assert_eq!(
            bread.get("verify").unwrap().as_array().unwrap()[0].s("item"),
            Some("minecraft:bread")
        );
        s.inventory[2] = Some(Item::new("bread", 3));
        assert_ne!(step(&s).b("shortcut"), Some(true));
    }

    #[test]
    fn unknown_ownership_protected_sites_and_a_failed_route_decline_the_detour() {
        let (mut s, mut w, mut e, a) = test_run();
        let p = village(&mut w);
        let next = scout("stone");
        let step = |s: &Snapshot, w: &GridWorld, e: &EventStore, a: &Json| shortcut(s, w, e, a, "tools", &next);
        for key in ["allowBreak", "freshWorld", "pinnedGather"] {
            assert!(step(&s, &w, &e, &a.clone().with(key, false)).is_none());
        }
        s.players.push(("visitor".into(), "Guest".into()));
        assert!(step(&s, &w, &e, &a).is_none());
        s.players.clear();
        for obstacle in ["chest", "oak_planks", "lava", "sand", "wheat"] {
            w.set(p.up(), obstacle);
            assert!(step(&s, &w, &e, &a).is_none());
        }
        w.set(p.up(), "air");
        s.entities.push(EntityInfo {
            kind: "iron_golem".into(),
            alive: true,
            pos: p.center(),
            ..Default::default()
        });
        assert!(step(&s, &w, &e, &a).is_none());
        s.entities.clear();
        let result = step(&s, &w, &e, &a).unwrap();
        e.push("mission_ended", 0, Json::obj().with("next", result));
        assert!(step(&s, &w, &e, &a).is_none());
        s.millis = 91_000;
        assert!(step(&s, &w, &e, &a).is_some());
        for z in -24..=24 {
            w.set(BlockPos::new(4, 63, z), "lava")
        }
        assert!(step(&s, &w, &e, &a).is_none());
    }

    #[test]
    fn iron_vein_needs_a_real_pick_and_a_surrounding_natural_deposit() {
        let (mut s, mut w, e, a) = test_run();
        let p = s.feet().offset(8, -1, 0);
        let plan = |s: &Snapshot, w: &GridWorld| shortcut(s, w, &e, &a, "iron", &scout("iron_ore"));
        w.set(p, "iron_block");
        s.inventory[1] = Some(Item::new("stone_pickaxe", 1));
        assert!(plan(&s, &w).is_none());
        w.set(p, "raw_iron_block");
        assert!(plan(&s, &w).is_none());
        w.set(p.offset(1, 0, 0), "tuff");
        assert_eq!(plan(&s, &w).unwrap().get("observedAt"), Some(&Json::from(p.arr())));
        s.inventory[1] = Some(Item::new("wooden_pickaxe", 1));
        assert!(plan(&s, &w).is_none());
        s.inventory[2] = Some(Item::new("raw_iron_block", 1));
        assert_eq!(
            plan(&s, &w).unwrap().get("arguments").unwrap().s("item"),
            Some("minecraft:raw_iron")
        );
        s.inventory[2] = Some(Item::new("iron_block", 1));
        assert_eq!(
            plan(&s, &w).unwrap().get("arguments").unwrap().s("item"),
            Some("minecraft:iron_ingot")
        );
    }

    #[test]
    fn batch_uses_only_confirmed_spare_coal_capacity_and_needed_armor() {
        let (mut s, w, e, a) = test_run();
        for (slot, (id, n)) in [("raw_iron", 12), ("furnace", 1), ("coal", 1), ("bread", 3)]
            .into_iter()
            .enumerate()
        {
            s.inventory[slot] = Some(Item::new(id, n));
        }
        let step = Json::obj().with("kind", "smelt").with("tool", "furnace.smelt").with(
            "arguments",
            Json::obj()
                .with("input", "minecraft:raw_iron")
                .with("output", "minecraft:iron_ingot")
                .with("fuel", "minecraft:coal")
                .with("count", 3)
                .with("privateFurnace", true),
        );
        let plan = |s: &Snapshot| shortcut(s, &w, &e, &a, "iron", &step);
        assert_eq!(plan(&s).unwrap().get("arguments").unwrap().i("count"), Some(8));
        s.inventory[0] = Some(Item::new("raw_iron", 3));
        assert!(plan(&s).is_none());
        s.inventory[0] = Some(Item::new("raw_iron", 8));
        for (slot, piece) in ["iron_boots", "iron_leggings", "iron_chestplate", "iron_helmet"]
            .into_iter()
            .enumerate()
        {
            s.inventory[36 + slot] = Some(Item::new(piece, 1));
        }
        assert!(plan(&s).is_none());
    }

    #[test]
    fn only_dry_obsidian_sheets_with_a_diamond_pick_are_shortcuts() {
        let (mut s, mut w, e, a) = test_run();
        let p = s.feet().offset(9, -1, 0);
        for dx in -1..=1 {
            for dz in -1..=1 {
                w.set(p.offset(dx, 0, dz), "obsidian")
            }
        }
        let plan = |s: &Snapshot, w: &GridWorld| shortcut(s, w, &e, &a, "eyes", &scout("obsidian"));
        s.inventory[1] = Some(Item::new("iron_pickaxe", 1));
        assert!(plan(&s, &w).is_none());
        s.inventory[1] = Some(Item::new("diamond_pickaxe", 1));
        assert_eq!(plan(&s, &w).unwrap().s("tool"), Some("baritone.mine"));
        for marker in [
            "netherrack",
            "obsidian",
            "nether_portal",
            "crying_obsidian",
            "lava",
            "chest",
        ] {
            w.set(p.up(), marker);
            assert!(plan(&s, &w).is_none(), "{marker}");
        }
    }

    #[test]
    fn one_missing_rim_cell_prepares_ignition_without_spending_a_diamond() {
        let (mut s, mut w, e, a) = test_run();
        for (i, (id, n)) in [("obsidian", 1), ("dirt", 9), ("flint", 1), ("iron_ingot", 1)]
            .into_iter()
            .enumerate()
        {
            s.inventory[i] = Some(Item::new(id, n));
        }
        let mut r = recipe_for("flint_and_steel", 1, "flint", 1);
        r.ingredients.push(vec![normalize("iron_ingot")]);
        r.width = 2;
        s.recipes = vec![r].into();
        let b = s.feet().offset(2, 0, 0);
        for (x, y) in [
            (0, 0),
            (1, 0),
            (-1, 1),
            (-1, 2),
            (-1, 3),
            (2, 1),
            (2, 2),
            (2, 3),
            (0, 4),
        ] {
            w.set(b.offset(x, y, 0), "obsidian")
        }
        let plan = |s: &Snapshot, w: &GridWorld| shortcut(s, w, &e, &a, "eyes", &scout("diamond_ore"));
        assert_eq!(
            plan(&s, &w).unwrap().get("arguments").unwrap().s("item"),
            Some("minecraft:flint_and_steel")
        );
        w.set(b.offset(1, 4, 0), "crying_obsidian");
        assert!(plan(&s, &w).is_none());
        w.set(b.offset(1, 4, 0), "air");
        w.set(b.offset(0, 2, 0), "chest");
        assert!(plan(&s, &w).is_none());
    }
}
