//! Item knowledge, survival readiness and the organize plan (MineAgent's
//! `inventory.survival_readiness` and `inventory.organize_survival`).

use crate::blocks::{break_ticks, BlockInfo, Tool};
use crate::json::Json;
use crate::snapshot::{InvOp, Item, Snapshot, ARMOR_FEET, HOTBAR, MAIN, OFFHAND};

pub fn normalize(id: &str) -> String {
    let id = id.trim().to_ascii_lowercase();
    if id.contains(':') { id } else { format!("minecraft:{id}") }
}

fn short(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// (nutrition, saturation modifier * nutrition * 2) for vanilla foods; None for non-food or
/// food that harms (rotten flesh, spider eye, poisonous potato, pufferfish, chorus fruit).
pub fn food_value(id: &str) -> Option<(u32, f32)> {
    let (n, s) = match short(id) {
        "golden_carrot" => (6, 14.4),
        "cooked_beef" | "cooked_porkchop" => (8, 12.8),
        "cooked_mutton" | "cooked_salmon" => (6, 9.6),
        "cooked_chicken" => (6, 7.2),
        "cooked_rabbit" => (5, 6.0),
        "cooked_cod" => (5, 6.0),
        "bread" => (5, 6.0),
        "baked_potato" => (5, 6.0),
        "golden_apple" => (4, 9.6),
        "enchanted_golden_apple" => (4, 9.6),
        "apple" => (4, 2.4),
        "carrot" => (3, 3.6),
        "beef" | "porkchop" => (3, 1.8),
        "mutton" | "chicken" => (2, 1.2),
        "rabbit" => (3, 1.8),
        "cod" | "salmon" => (2, 0.4),
        "melon_slice" | "sweet_berries" | "glow_berries" => (2, 0.4),
        "cookie" => (2, 0.4),
        "beetroot" => (1, 1.2),
        "beetroot_soup" | "mushroom_stew" => (6, 7.2),
        "rabbit_stew" => (10, 12.0),
        "pumpkin_pie" => (8, 4.8),
        "dried_kelp" => (1, 0.6),
        "potato" => (1, 0.6),
        "honey_bottle" => (6, 1.2),
        _ => return None,
    };
    Some((n, s))
}

pub fn default_max_damage(id: &str) -> u32 {
    let s = short(id);
    let tier = s.split('_').next().unwrap_or("");
    let tool = |w, st, c, i, g, d, n| match tier {
        "wooden" => w,
        "stone" => st,
        "copper" => c,
        "iron" => i,
        "golden" => g,
        "diamond" => d,
        "netherite" => n,
        _ => 0,
    };
    if s.ends_with("_sword") || s.ends_with("_pickaxe") || s.ends_with("_axe") || s.ends_with("_shovel") || s.ends_with("_hoe") || s.ends_with("_spear") {
        return tool(59, 131, 190, 250, 32, 1561, 2031);
    }
    let armor = |base: u32| match tier {
        "leather" => base * 5,
        "chainmail" | "iron" => base * 15,
        "copper" => base * 11,
        "golden" => base * 7,
        "diamond" => base * 33,
        "netherite" => base * 37,
        "turtle" => 275,
        _ => 0,
    };
    match s {
        "shield" => 336,
        "bow" => 384,
        "crossbow" => 465,
        "trident" => 250,
        "elytra" => 432,
        "flint_and_steel" | "shears" => if s == "shears" { 238 } else { 64 },
        "fishing_rod" => 64,
        "mace" => 500,
        _ if s.ends_with("_helmet") => armor(11),
        _ if s.ends_with("_chestplate") => armor(16),
        _ if s.ends_with("_leggings") => armor(15),
        _ if s.ends_with("_boots") => armor(13),
        _ => 0,
    }
}

fn tier_rank(id: &str) -> i32 {
    match short(id).split('_').next().unwrap_or("") {
        "wooden" | "leather" => 1,
        "golden" => 2,
        "stone" | "chainmail" | "copper" => 3,
        "iron" => 4,
        "diamond" => 5,
        "netherite" => 6,
        _ => 0,
    }
}

/// Armor points by piece (vanilla).
pub fn armor_points(id: &str) -> u32 {
    let s = short(id);
    let tier = s.split('_').next().unwrap_or("");
    let row: [u32; 4] = match tier {
        "leather" => [1, 2, 3, 1],
        "golden" => [2, 3, 5, 1],
        "chainmail" => [2, 4, 5, 1],
        "copper" => [2, 3, 4, 1],
        "iron" => [2, 5, 6, 2],
        "diamond" | "netherite" => [3, 6, 8, 3],
        "turtle" => [2, 0, 0, 0],
        _ => return 0,
    };
    if s.ends_with("_helmet") {
        row[0]
    } else if s.ends_with("_chestplate") {
        row[2]
    } else if s.ends_with("_leggings") {
        row[1]
    } else if s.ends_with("_boots") {
        row[3]
    } else {
        0
    }
}

/// Armor slot index (36 feet .. 39 head) for an armor item.
pub fn armor_slot(id: &str) -> Option<usize> {
    let s = short(id);
    if s.ends_with("_boots") {
        Some(36)
    } else if s.ends_with("_leggings") {
        Some(37)
    } else if s.ends_with("_chestplate") {
        Some(38)
    } else if s.ends_with("_helmet") || s == "turtle_helmet" {
        Some(39)
    } else {
        None
    }
}

/// Melee damage of a weapon (26.x values; attack speed separately).
pub fn attack_damage(id: &str) -> f64 {
    let s = short(id);
    let t = tier_rank(id);
    if s.ends_with("_sword") {
        [1.0, 4.0, 4.0, 5.0, 6.0, 7.0, 8.0][t as usize]
    } else if s.ends_with("_axe") {
        match s.split('_').next().unwrap_or("") {
            "wooden" | "golden" => 7.0,
            "stone" | "copper" | "iron" | "diamond" => 9.0,
            "netherite" => 10.0,
            _ => 1.0,
        }
    } else if s == "mace" {
        6.0
    } else if s == "trident" {
        9.0
    } else if s.ends_with("_pickaxe") {
        2.0 + t as f64 * 0.5
    } else {
        1.0
    }
}

/// Attacks per second for the held item.
pub fn attack_speed(id: &str) -> f64 {
    let s = short(id);
    if s.ends_with("_sword") {
        1.6
    } else if s.ends_with("_axe") {
        match s.split('_').next().unwrap_or("") {
            "wooden" | "stone" => 0.8,
            "iron" | "copper" => 0.9,
            _ => 1.0,
        }
    } else if s.ends_with("_pickaxe") {
        1.2
    } else if s.ends_with("_shovel") {
        1.0
    } else if s == "mace" {
        0.6
    } else if s == "trident" {
        1.1
    } else {
        4.0
    }
}

pub fn is_weapon(id: &str) -> bool {
    let s = short(id);
    s.ends_with("_sword") || s.ends_with("_axe") || s == "mace" || s == "trident" || s.ends_with("_spear")
}

/// Blocks fine to spend as scaffolding.
pub fn is_throwaway(id: &str) -> bool {
    matches!(
        short(id),
        "cobblestone" | "dirt" | "netherrack" | "cobbled_deepslate" | "stone" | "andesite" | "diorite" | "granite"
            | "tuff" | "blackstone" | "end_stone" | "sandstone" | "deepslate" | "basalt" | "calcite" | "mud_bricks"
    )
}

pub fn throwaway_count(s: &Snapshot) -> u32 {
    s.inventory.iter().flatten().filter(|i| is_throwaway(&i.id)).map(|i| i.count).sum()
}

const TOOL_RESERVE: u32 = 3;

// Readiness budgets remain conservative, but a plain working pick can
// finish a block on its final use. Preserve customized or enchanted gear.
pub(crate) fn wear_reserve(item: &Item) -> u32 {
    if item.plain_tool && item.enchantments.is_empty() { 0 } else { TOOL_RESERVE }
}

/// Index to hold for a break. Equal-speed ties keep the current hand so
/// mining progress never resets. Otherwise finish one usable copy first.
pub fn best_tool_for(s: &Snapshot, block: &BlockInfo) -> Option<usize> {
    let hand = break_ticks(block, "minecraft:air")?;
    let mut best: Option<(usize, f32, u32)> = None;
    let held = s.selected as usize;
    for i in MAIN {
        let Some(item) = s.item(i) else { continue };
        let left = item.durability_left().unwrap_or(u32::MAX);
        if item.count == 0 || left <= wear_reserve(item) {
            continue;
        }
        let Some(t) = break_ticks(block, &item.id) else { continue };
        if t < hand && best.is_none_or(|(slot, time, uses)| {
            t < time || (t == time && slot != held && (i == held ||
                (left < uses && s.item(slot).is_some_and(|other| other.id == item.id))))
        }) {
            best = Some((i, t, left));
        }
    }
    if let Some((slot, _, _)) = best {
        return Some(slot);
    }

    // None means "continue swinging the current item" to mining, path
    // cuts and cleanup. When dirt, wood or foliage breaks just as fast
    // by hand, switch away from a damageable tool without a menu swap.
    // Keep harvest-sensitive pickaxe and shears targets out of this path.
    if hand <= 1. || !matches!(block.tool, Tool::Shovel | Tool::Axe | Tool::Hoe | Tool::Any)
        || s.held()?.max_damage == 0
    {
        return None;
    }
    HOTBAR.clone().find(|&i| s.inventory.get(i).is_some_and(Option::is_none))
        .or_else(|| HOTBAR.clone().find(|&i| s.item(i).is_some_and(|it| it.count > 0 && it.max_damage == 0)))
}

pub(crate) fn route_break_ticks(s: &Snapshot, block: &BlockInfo) -> Option<f64> {
    // An incidental shortcut must not breach a dungeon, stronghold or
    // portal. Explicit mining still uses the ordinary harvest policy.
    if matches!(block.id.as_str(), "mossy_cobblestone" | "spawner" | "chest" | "trapped_chest"
        | "end_portal_frame" | "reinforced_deepslate" | "crying_obsidian" | "obsidian")
    {
        return None;
    }
    best_break_ticks(s,block)
}

pub fn best_break_ticks(s: &Snapshot, block: &BlockInfo) -> Option<f64> {
    let hand = break_ticks(block, "minecraft:air")?;
    let tool = best_tool_for(s, block).and_then(|i| s.item(i)).and_then(|it| break_ticks(block, &it.id));
    Some(tool.unwrap_or(hand).min(hand) as f64)
}

pub fn find(s: &Snapshot, pred: impl Fn(&Item) -> bool) -> Option<usize> {
    // Prefer the hotbar.
    HOTBAR.chain(9..36).chain([OFFHAND]).find(|i| s.item(*i).is_some_and(&pred))
}

/// Controls to hold inventory index `index` in the main hand: select it if in the hotbar,
/// otherwise swap it into `staging` (a hotbar slot) and select that.
pub fn hold(_s: &Snapshot, index: usize, staging: u8) -> (Option<u8>, Vec<InvOp>) {
    if index < 9 {
        (Some(index as u8), Vec::new())
    } else {
        (Some(staging), vec![InvOp::Swap { index, hotbar: staging }])
    }
}

/// A hotbar slot it is fine to overwrite: empty first, else the last non-weapon slot.
pub fn staging_slot(s: &Snapshot) -> u8 {
    for i in (0..9).rev() {
        if s.item(i).is_none() {
            return i as u8;
        }
    }
    for i in (0..9).rev() {
        if !s.item(i).is_some_and(|it| is_weapon(&it.id) || food_value(&it.id).is_some()) {
            return i as u8;
        }
    }
    8
}

#[derive(Clone, Debug, Default)]
pub struct Requirements {
    pub tools: Vec<String>,
    pub shield: bool,
    pub minimum_armor: u32,
    pub minimum_health: f32,
    pub food_nutrition: u32,
    pub estimated_tool_uses: u32,
    pub free_slots: u32,
    pub items: Vec<(String, u32)>,
    pub combat: bool,
}

impl Requirements {
    pub fn from_json(j: &Json) -> Self {
        let mut r = Requirements::default();
        if let Some(tools) = j.get("tools").and_then(Json::as_array) {
            r.tools = tools.iter().filter_map(|t| t.as_str().map(str::to_string)).collect();
        }
        r.shield = j.b("shield").unwrap_or(false);
        r.minimum_armor = j.i("minimumArmor").unwrap_or(0).max(0) as u32;
        r.minimum_health = j.f("minimumHealth").unwrap_or(0.0) as f32;
        r.food_nutrition = j.i("foodNutrition").unwrap_or(0).max(0) as u32;
        r.estimated_tool_uses = j.i("estimatedToolUses").unwrap_or(0).max(0) as u32;
        r.free_slots = j.i("freeSlots").unwrap_or(0).max(0) as u32;
        r.combat = j.b("combat").unwrap_or(false);
        if let Some(items) = j.get("items").and_then(Json::as_array) {
            for it in items {
                if let (Some(id), Some(c)) = (it.s("item"), it.i("count")) {
                    r.items.push((normalize(id), c.max(0) as u32));
                }
            }
        }
        r
    }
}

pub fn armor_total(s: &Snapshot) -> u32 {
    (ARMOR_FEET..=39).filter_map(|i| s.item(i)).map(|i| armor_points(&i.id)).sum()
}

/// Readiness report (shape follows `inventory.survival_readiness`).
pub fn readiness(s: &Snapshot, req: &Requirements) -> Json {
    let mut missing: Vec<Json> = Vec::new();
    let mut next: Vec<Json> = Vec::new();
    let mut tools = Json::arr();
    for class in &req.tools {
        let suffix = format!("_{}", class.trim_start_matches("minecraft:"));
        let needed = req.estimated_tool_uses.max(1).saturating_add(TOOL_RESERVE);
        let best = s.inventory.iter().take(36).flatten()
            .filter(|i| i.count > 0 && i.short().ends_with(&suffix))
            .max_by_key(|i| {
                let left = i.durability_left().unwrap_or(0);
                (left >= needed, tier_rank(&i.id), left)
            });
        match best {
            Some(item) => {
                let left = item.durability_left().unwrap_or(0);
                let ok = left >= needed;
                tools.push(Json::obj().with("class", class.as_str()).with("item", item.id.as_str()).with("durabilityLeft", left).with("sufficient", ok));
                if !ok {
                    missing.push(Json::from(format!("{class}_durability")));
                    next.push(Json::from(format!("craft or repair a {class} with at least {} uses", needed)));
                }
            }
            None => {
                tools.push(Json::obj().with("class", class.as_str()).with("item", Json::Null).with("sufficient", false));
                missing.push(Json::from(class.as_str()));
                next.push(Json::from(format!("obtain a {class} (crafting.craft)")));
            }
        }
    }
    let shield = s.inventory.iter().flatten().find(|i| i.short() == "shield");
    if req.shield && shield.is_none_or(|sh| sh.durability_left().unwrap_or(0) < 20) {
        missing.push("shield".into());
        next.push("craft a shield (6 planks + 1 iron ingot)".into());
    }
    let armor = armor_total(s);
    let carried_armor: u32 = {
        let mut best = [0u32; 4];
        for it in s.inventory.iter().flatten() {
            if let Some(slot) = armor_slot(&it.id) {
                best[slot - 36] = best[slot - 36].max(armor_points(&it.id));
            }
        }
        best.iter().sum()
    };
    if armor < req.minimum_armor {
        missing.push("armor".into());
        next.push(if carried_armor >= req.minimum_armor {
            "inventory.organize_survival to equip carried armor".into()
        } else {
            Json::from(format!("obtain armor worth {} points (have {carried_armor})", req.minimum_armor))
        });
    }
    let food: u32 = s.inventory.iter().flatten().filter_map(|i| food_value(&i.id).map(|(n, _)| n * i.count)).sum();
    if food < req.food_nutrition {
        missing.push("food".into());
        next.push(Json::from(format!("gather food: {food}/{} nutrition carried (food.gather)", req.food_nutrition)));
    }
    if s.health < req.minimum_health {
        missing.push("health".into());
        next.push("agent.job_start player.eat with minimumHealth to heal".into());
    }
    let free = s.inventory.iter().take(36).filter(|i| i.is_none()).count() as u32;
    // Full inventory never blocks combat (fleet contract).
    if !req.combat && free < req.free_slots {
        missing.push("freeSlots".into());
        next.push(Json::from(format!("store or throw away items to free {} slots", req.free_slots)));
    }
    for (id, count) in &req.items {
        let have = s.count(id);
        if have < *count {
            missing.push(Json::from(format!("{id} x{}", count - have)));
            next.push(Json::from(format!("obtain {} more {id}", count - have)));
        }
    }
    Json::obj()
        .with("ready", missing.is_empty())
        .with("missing", missing)
        .with("nextActions", next)
        .with("tools", tools)
        .with("shield", shield.map(|sh| sh.to_json()))
        .with("armorPoints", armor)
        .with("carriedArmorPoints", carried_armor)
        .with("foodNutrition", food)
        .with("health", s.health)
        .with("foodLevel", s.food)
        .with("freeSlots", free)
}

/// The organize plan: equip the strongest armor, a shield in the offhand, and lay out the
/// hotbar as sword, axe, pickaxe, shovel, food, blocks, water bucket (MineAgent's survival layout).
pub fn organize_plan(s: &Snapshot) -> Vec<InvOp> {
    let mut ops = Vec::new();
    let mut inv: Vec<Option<Item>> = s.inventory.clone();
    inv.resize(41, None);
    // Armor: best piece per slot.
    for slot in 36..=39 {
        if matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            && inv[slot].as_ref().is_some_and(|i| i.short().starts_with("golden_") && i.durability_left().is_none_or(|n| n > 3))
        {
            continue;
        }
        let current = inv[slot].as_ref().map(|i| armor_points(&i.id)).unwrap_or(0);
        let best = (0..36)
            .filter(|i| inv[*i].as_ref().is_some_and(|it| armor_slot(&it.id) == Some(slot)))
            .max_by_key(|i| (armor_points(&inv[*i].as_ref().unwrap().id), inv[*i].as_ref().unwrap().durability_left().unwrap_or(0)));
        if let Some(b) = best {
            if armor_points(&inv[b].as_ref().unwrap().id) > current {
                if inv[slot].is_none() {
                    ops.push(InvOp::QuickMove { index: b });
                    inv[slot] = inv[b].take();
                } else {
                    // Swap via a hotbar round trip: put it in hotbar, then shift-click equips
                    // only when the slot is empty; take the old piece off first.
                    ops.push(InvOp::QuickMove { index: slot });
                    let old = inv[slot].take();
                    if let Some(free) = (9..36).chain(0..9).find(|i| inv[*i].is_none() && *i != b) {
                        inv[free] = old;
                    }
                    ops.push(InvOp::QuickMove { index: b });
                    inv[slot] = inv[b].take();
                }
            }
        }
    }
    // Shield to offhand (respect a totem there: totem ownership wins).
    let off_is_totem = inv[OFFHAND].as_ref().is_some_and(|i| i.short() == "totem_of_undying");
    if !off_is_totem && !inv[OFFHAND].as_ref().is_some_and(|i| i.short() == "shield") {
        if let Some(sh) = (0..36).find(|i| inv[*i].as_ref().is_some_and(|it| it.short() == "shield")) {
            ops.push(InvOp::Swap { index: sh, hotbar: 40 });
            inv.swap(sh, OFFHAND);
        }
    }
    // Hotbar layout.
    let layout: [(&str, fn(&Item) -> i64); 7] = [
        ("sword", |i| if i.short().ends_with("_sword") { tier_rank(&i.id) as i64 * 10_000 + i.durability_left().unwrap_or(0) as i64 } else { -1 }),
        ("axe", |i| if i.short().ends_with("_axe") { tier_rank(&i.id) as i64 * 10_000 + i.durability_left().unwrap_or(0) as i64 } else { -1 }),
        ("pickaxe", |i| {
            let left = i.durability_left().unwrap_or(0);
            if i.count == 0 || !i.short().ends_with("_pickaxe") || left <= wear_reserve(i) {
                return -1;
            }
            // Keep a viable pick in use instead of rotating in a pristine
            // duplicate each time the campaign reorganizes the hotbar.
            i64::from(tier_rank(&i.id)) * 10_000 - i64::from(left.min(9_999))
        }),
        ("shovel", |i| if i.short().ends_with("_shovel") { tier_rank(&i.id) as i64 * 10_000 + i.durability_left().unwrap_or(0) as i64 } else { -1 }),
        ("food", |i| food_value(&i.id).map(|(n, s)| (n as f32 * 10.0 + s) as i64 * 100 + i.count as i64).unwrap_or(-1)),
        ("blocks", |i| if is_throwaway(&i.id) { i.count as i64 } else { -1 }),
        ("water", |i| if i.short() == "water_bucket" { 1 } else { -1 }),
    ];
    for (slot, (_, score)) in layout.iter().enumerate() {
        let best = MAIN.clone().filter(|i| inv[*i].as_ref().is_some_and(|it| score(it) >= 0)).max_by_key(|i| (score(inv[*i].as_ref().unwrap()), -(*i as i64)));
        if let Some(b) = best {
            if b != slot {
                // A missing sword or axe leaves its slot unassigned. A
                // working pick there can still replace a retired one.
                if b < slot && (layout[b].1)(inv[b].as_ref().unwrap()) >= 0 {
                    continue;
                }
                ops.push(InvOp::Swap { index: b, hotbar: slot as u8 });
                inv.swap(b, slot);
            }
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(items: &[(usize, &str, u32)]) -> Snapshot {
        let mut s = Snapshot { inventory: vec![None; 41], health: 20.0, max_health: 20.0, food: 20, ..Default::default() };
        for (i, id, c) in items {
            s.inventory[*i] = Some(Item::new(id, *c));
        }
        s
    }
    #[test]
    fn organize_equips_armor_shield_and_layout() {
        let s = snap(&[(12, "diamond_chestplate", 1), (20, "shield", 1), (30, "iron_sword", 1), (2, "dirt", 32), (25, "cooked_beef", 10), (4, "diamond_axe", 1)]);
        let ops = organize_plan(&s);
        assert!(ops.contains(&InvOp::QuickMove { index: 12 }));
        assert!(ops.contains(&InvOp::Swap { index: 20, hotbar: 40 }));
        assert!(ops.contains(&InvOp::Swap { index: 30, hotbar: 0 }));
        assert!(ops.contains(&InvOp::Swap { index: 4, hotbar: 1 }));
    }
    #[test]
    fn organize_keeps_totem_offhand() {
        let s = snap(&[(40, "totem_of_undying", 1), (20, "shield", 1)]);
        assert!(!organize_plan(&s).iter().any(|o| matches!(o, InvOp::Swap { hotbar: 40, .. })));
    }
    #[test]
    fn readiness_reports_missing_and_ignores_free_slots_for_combat() {
        let mut s = snap(&[(0, "iron_sword", 1), (1, "cooked_beef", 2)]);
        for i in 2..36 {
            s.inventory[i] = Some(Item::new("dirt", 64));
        }
        let req = Requirements { tools: vec!["axe".into(), "sword".into()], shield: true, minimum_armor: 15, food_nutrition: 20, free_slots: 4, combat: true, ..Default::default() };
        let r = readiness(&s, &req);
        assert_eq!(r.b("ready"), Some(false));
        let missing: Vec<String> = r.get("missing").unwrap().as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_string()).collect();
        assert!(missing.contains(&"axe".to_string()) && missing.contains(&"shield".to_string()) && missing.contains(&"food".to_string()));
        assert!(!missing.contains(&"freeSlots".to_string()), "full inventory never blocks combat");
    }
    #[test]
    fn finish_plain_pick_then_switch_to_spare_and_protect_custom_tools() {
        let mut s = snap(&[(2,"stone_pickaxe",1),(11,"stone_pickaxe",1),(12,"diamond_pickaxe",1)]);
        for i in [11,12] {
            let it=s.inventory[i].as_mut().unwrap();
            it.damage=it.max_damage-1;
        }
        s.inventory[12].as_mut().unwrap().plain_tool=false;
        let stone=crate::blocks::classify("stone");
        assert_eq!(best_tool_for(&s,&stone),Some(11));
        assert!(organize_plan(&s).contains(&InvOp::Swap {index:11, hotbar:2}));
        s.selected=2;
        assert_eq!(best_tool_for(&s,&stone),Some(2),"never reset an equal-speed swing");
        s.selected=8;
        s.inventory[11]=None;
        assert_eq!(best_tool_for(&s,&stone),Some(2));
        let it=s.inventory[12].as_mut().unwrap();
        it.plain_tool=true;
        assert_eq!(best_tool_for(&s,&stone),Some(12));
        s.inventory[12].as_mut().unwrap().damage+=1;
        assert_eq!(best_tool_for(&s,&stone),Some(2));
    }

    #[test]
    fn hand_harvest_uses_a_free_slot_then_a_nonwearing_stack_without_swaps() {
        let mut s = snap(&[(0, "stone_pickaxe", 1), (1, "cobblestone", 12)]);
        for id in ["dirt", "gravel", "oak_log", "oak_leaves"] {
            let block = crate::blocks::classify(id);
            assert_eq!(best_tool_for(&s, &block), Some(2), "{id}");
            assert_eq!(best_break_ticks(&s, &block), break_ticks(&block, "air").map(f64::from));
        }
        for i in 2..9 {
            s.inventory[i] = Some(Item::new("stone_pickaxe", 1));
        }
        let dirt = crate::blocks::classify("dirt");
        assert_eq!(best_tool_for(&s, &dirt), Some(1));
        s.selected = 1;
        assert_eq!(best_tool_for(&s, &dirt), None, "stay on the harmless stack");
        s.selected = 0;
        s.inventory[10] = Some(Item::new("stone_shovel", 1));
        assert_eq!(best_tool_for(&s, &dirt), Some(10), "a faster tool still wins");
        assert_eq!(best_tool_for(&s, &crate::blocks::classify("bedrock")), None);
    }

    #[test]
    fn readiness_uses_a_working_spare_and_ignores_retired_or_offhand_picks() {
        let mut s = snap(&[(2, "diamond_pickaxe", 1), (10, "stone_pickaxe", 1), (40, "netherite_pickaxe", 1)]);
        s.inventory[2].as_mut().unwrap().damage = 1558;
        let mut req = Requirements { tools: vec!["pickaxe".into()], estimated_tool_uses: 128, ..Default::default() };
        let r = readiness(&s, &req);
        let tool = &r.get("tools").unwrap().as_array().unwrap()[0];
        assert_eq!(tool.s("item"), Some("minecraft:stone_pickaxe"));
        assert_eq!(tool.b("sufficient"), Some(true));
        s.inventory[10] = None;
        req.estimated_tool_uses = 0;
        assert_eq!(readiness(&s, &req).b("ready"), Some(false));
    }

    #[test]
    fn best_tool() {
        let s = snap(&[(3, "stone_pickaxe", 1), (5, "diamond_pickaxe", 1), (6, "diamond_shovel", 1)]);
        assert_eq!(best_tool_for(&s, &crate::blocks::classify("minecraft:stone")), Some(5));
        assert_eq!(best_tool_for(&s, &crate::blocks::classify("minecraft:dirt")), Some(6));
        // An equal tool elsewhere never displaces the held one (a swap would reset digging).
        let mut s = snap(&[(2, "diamond_shovel", 1), (8, "diamond_shovel", 1), (14, "diamond_shovel", 1)]);
        s.selected = 8;
        assert_eq!(best_tool_for(&s, &crate::blocks::classify("minecraft:dirt")), Some(8));
    }
}
