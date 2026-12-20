//! Workstation jobs, ported from the fleet revision's `CraftingController` and
//! `StationController` (2026-12-15): `crafting.craft`, `furnace.smelt`, `station.open` and
//! `station.leave`. They run in the brain's detached job lane, one at a time.
//!
//! Ownership: a station counts as the helper's only after a confirmed placement (a server block
//! update at the site plus the carried stack going down by one, see `interact::Receipt`). Only
//! owned stations are broken and picked up during cleanup; borrowed ones are left in place.
//! `privateFurnace` skips nearby furnaces; a furnace that turns out to be occupied is closed
//! untouched, with one fallback to a carried furnace, else `furnace_occupied_contents_preserved`.

use crate::blocks::BlockView;
use crate::geom::{BlockPos, Vec3, look_angles};
use crate::interact::{self, Receipt};
use crate::inventory::normalize;
use crate::json::Json;
use crate::snapshot::{Action, Controls, InvOp, Item, MenuView, RecipeInfo, Snapshot};
use std::collections::BTreeMap;

pub const TOOLS: &[&str] = &["crafting.craft", "furnace.smelt", "station.open", "station.leave"];

pub const STATIONS: &[&str] = &[
    "minecraft:crafting_table",
    "minecraft:furnace",
    "minecraft:blast_furnace",
    "minecraft:smoker",
    "minecraft:stonecutter",
    "minecraft:smithing_table",
    "minecraft:anvil",
    "minecraft:brewing_stand",
    "minecraft:loom",
    "minecraft:cartography_table",
    "minecraft:chest",
    "minecraft:barrel",
];

/// What one tick of a job asks for.
pub enum Step {
    /// Drive the player with these controls.
    Run(Controls),
    /// Nothing to do this tick (waiting for the server).
    Wait,
    /// Finished: (completed, result).
    Done(bool, Json),
}

fn result_ok(r: &Json) -> bool {
    r.get("failure").is_none_or(|f| *f == Json::Null)
}

// ------------------------------------------------------------------ fuel (FurnacePolicy)

/// Vanilla burn times (ticks) for the fuels automatic selection may use, plus common others.
pub fn burn_ticks(id: &str) -> Option<u32> {
    let p = id.strip_prefix("minecraft:").unwrap_or(id);
    Some(match p {
        "coal" | "charcoal" => 1600,
        "coal_block" => 16000,
        "dried_kelp_block" => 4000,
        // 26.3 assigns both items cooking/time_dry_plants.
        "stick" | "leaf_litter" | "white_wool" => 100,
        "wooden_pickaxe" => 200,
        "crimson_planks" | "warped_planks" | "crimson_stem" | "warped_stem" => return None,
        "bamboo" => 50,
        "bamboo_block" | "stripped_bamboo_block" => 300,
        "lava_bucket" => 20000,
        "blaze_rod" => 2400,
        _ if p.ends_with("_planks") || p.ends_with("_log") || p.ends_with("_wood") || p.ends_with("_stem") => 300,
        _ => return None,
    })
}

/// `FurnacePolicy.automaticFuel`: deliberately narrower than everything a furnace takes.
pub fn automatic_fuel(id: &str, input: &str) -> bool {
    let Some(p) = id.strip_prefix("minecraft:") else { return false };
    if id == input || burn_ticks(id).is_none() {
        return false;
    }
    matches!(p, "coal" | "charcoal" | "coal_block" | "dried_kelp_block" | "stick" | "leaf_litter" | "bamboo" | "bamboo_block" | "stripped_bamboo_block") || p.ends_with("_planks")
}

/// Prefer covering the whole batch, then the least burn time wasted on the last item.
pub fn fuel_score(burn: u32, count: u32, required: u32) -> u64 {
    let capacity = burn as u64 * count as u64;
    if capacity < required as u64 {
        return 1_000_000_000 - capacity;
    }
    (required as u64).div_ceil(burn as u64) * burn as u64 - required as u64
}

pub fn choose_fuel(s: &Snapshot, input: &str, smelts: u32) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    for it in s.inventory.iter().take(36).flatten() {
        let id = normalize(&it.id);
        if !automatic_fuel(&id, input) {
            continue;
        }
        let Some(burn) = burn_ticks(&id) else { continue };
        let count = s.inventory.iter().take(36).flatten().filter(|i| i.id == id).map(|i| i.count).sum();
        if burn * count < 200 {
            continue;
        }
        let score = fuel_score(burn, count, smelts * 200);
        // Leaf litter often arrives behind the sticks and planks in the
        // inventory. Resolve equal burn costs before considering handles.
        // An undersized stack must never displace a covering fuel.
        if best.as_ref().is_none_or(|(b, _)| score < *b
            || (score == *b && id == "minecraft:leaf_litter"))
        {
            best = Some((score, id));
        }
    }
    let (_, fuel) = best?;
    if fuel == "minecraft:stick" && smelts > 0 {
        // Two sticks cost a plank to replace and smelt just one item. A
        // plank smelts 1.5. Preserve the last two handles, or save at least
        // one whole board on longer jobs. Use a single covering stack so
        // this never trades a complete batch for a refill or supply trip.
        let needed = (smelts * 200).div_ceil(300);
        let stock = || s.inventory.iter().take(36).flatten();
        let sticks = stock().filter(|i| i.short() == "stick").map(|i| i.count).sum::<u32>();
        if (sticks < smelts * 2 + 2 || needed < smelts)
            && let Some(board) = stock()
                .filter(|i| i.count >= needed && i.id.ends_with("_planks") && automatic_fuel(&i.id, input))
                .min_by_key(|i| i.count)
        {
            return Some(board.id.clone());
        }
    }
    Some(fuel)
}

// A short private iron batch may combine burnable plank species. Never
// consume sticks; preserve two boards for handles when sticks are scarce.
fn plank_supply(s: &Snapshot) -> Vec<(String, u32)> {
    let mut boards = BTreeMap::<String, u32>::new();
    let mut sticks = 0;
    for item in s.inventory.iter().take(36).flatten() {
        if item.short() == "stick" {
            sticks += item.count;
        } else if item.id.ends_with("_planks") && automatic_fuel(&item.id, "minecraft:raw_iron") {
            *boards.entry(item.id.clone()).or_default() += item.count;
        }
    }
    let mut boards: Vec<_> = boards.into_iter().collect();
    boards.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    if sticks < 2 {
        let mut reserve = 2;
        for (_, n) in &mut boards {
            let held = reserve.min(*n);
            *n -= held;
            reserve -= held;
        }
    }
    boards.retain(|(_, n)| *n > 0);
    boards
}

pub(crate) fn mixed_fuel_capacity(s: &Snapshot, input: &str) -> u32 {
    if normalize(input) != "minecraft:raw_iron" { return 0; }
    let ore = s.inventory.iter().take(36).flatten().filter(|i| i.short() == "raw_iron")
        .map(|i| i.count).max().unwrap_or(0).min(8);
    let supply = plank_supply(s);
    let n = ore.min(supply.iter().map(|(_, n)| *n).sum::<u32>() * 3 / 2);
    if supply.len() < 2 || n == 0 { return 0; }
    let Some(best) = choose_fuel(s, "minecraft:raw_iron", n) else { return 0 };
    if s.count(&best) * burn_ticks(&best).unwrap_or(0) >= n * 200 { return 0; }
    n
}

// A Nether expedition can have only fractions of a meal's fuel left.
// 26.3 cooking/time_wool and time_wood_items_large give 100 and 200
// ticks respectively. Neither becomes an automatic general-purpose fuel.
pub(crate) fn rescue_fuel(s: &Snapshot) -> Option<(u32, Vec<(String, u32)>)> {
    let bag = &s.inventory[..s.inventory.len().min(36)];
    if !s.integrated || s.creative || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
        || s.food >= 18 || (s.food > 14 && s.health >= 16.) || s.health <= 0.
        || !s.on_ground || s.hurt_time > 0 || s.damage_taken > 0. || s.on_fire || s.in_lava
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
        || s.inventory.iter().flatten().any(|i| i.short() != "chicken" && crate::inventory::food_value(&i.id).is_some())
        || !bag.iter().any(Option::is_none)
        || !bag.iter().flatten().any(|i| i.short()=="furnace")
        || !bag.iter().flatten().any(|i| matches!(i.short(),"stone_pickaxe"|"iron_pickaxe"|"diamond_pickaxe"|"netherite_pickaxe")
            && i.durability_left().is_some_and(|uses| uses > 3))
    { return None; }
    let held = |id: &str| bag.iter().flatten().filter(|i| i.short()==id).map(|i| i.count).sum::<u32>();
    let raw = bag.iter().flatten().filter(|i| i.short()=="chicken").map(|i| i.count).max()?;
    let need = raw.min((18 - s.food).div_ceil(6));
    let mut fuels = Vec::new();
    let mut halves = 0;
    for id in ["stick","leaf_litter","white_wool"] {
        // Keep complete bed sets. Only take an unmatched white offcut.
        let mut n = held(id).min(need * 2 - halves);
        if id == "white_wool" { n = n.min(held(id) % 3); }
        if n > 0 { fuels.push((normalize(id),n)); halves += n; }
    }
    if halves % 2 != 0 {
        let last = fuels.last_mut()?;
        last.1 -= 1;
        if last.1 == 0 { fuels.pop(); }
    }
    let mut count = halves / 2;
    if count < need && s.count("wooden_pickaxe")==1 && bag.iter().flatten()
        .any(|i| i.short()=="wooden_pickaxe" && i.plain_pick && i.enchantments.is_empty())
    {
        fuels.push((normalize("wooden_pickaxe"),1));
        count += 1;
    }
    (count > 0).then_some((count,fuels))
}

struct MixedBatch {
    boards: Vec<(String, u32)>,
    remaining: u32,
    pending: Option<(String, u32, u64)>,
    fuel_sent: u32,
    input_sent: bool,
    output_sent: bool,
}

// Transfer only the planned quantity, even when a larger ore stack would
// otherwise keep smelting during cleanup. At most eight right clicks.
fn transfer(menu: &MenuView, id: &str, n: u32, target: usize) -> Option<Controls> {
    let slot = (menu.container..menu.slots.len())
        .find(|&i| menu.slot(i).is_some_and(|v| v.id == id && v.count >= n))?;
    if menu.carried.is_some() || menu.slot(target).is_some() || !(1..=8).contains(&n) { return None; }
    let inventory = if menu.slot(slot)?.count == n {
        vec![InvOp::QuickMoveMenu { slot }]
    } else {
        let mut clicks = vec![InvOp::ClickMenu { slot, right: false }];
        clicks.extend((0..n).map(|_| InvOp::ClickMenu { slot: target, right: true }));
        clicks.push(InvOp::ClickMenu { slot, right: false });
        clicks
    };
    Some(Controls { inventory, active: true, ..Controls::idle() })
}

/// Vanilla limits for survival inputs and outputs. A menu operation
/// must still confirm the actual result, including component equality.
pub(crate) fn stack_limit(id: &str) -> u32 {
    let name = id.strip_prefix("minecraft:").unwrap_or(id);
    if crate::inventory::default_max_damage(name) > 0 || crate::inventory::armor_slot(name).is_some()
        || ["_bed", "_bucket", "_boat", "_raft", "_minecart", "_shulker_box"]
            .iter().any(|suffix| name.ends_with(*suffix))
    { return 1; }
    match name {
        "ender_pearl" | "bucket" | "egg" | "blue_egg" | "brown_egg" | "snowball"
        | "honey_bottle" | "armor_stand" | "written_book" => 16,
        "potion" | "splash_potion" | "lingering_potion" | "mushroom_stew" | "rabbit_stew"
        | "beetroot_soup" | "suspicious_stew" | "totem_of_undying" | "minecart" | "shulker_box"
        | "enchanted_book" | "writable_book" | "bundle" | "saddle" | "goat_horn" => 1,
        _ if name.ends_with("_sign") || name.ends_with("_banner") => 16,
        _ => 64,
    }
}

/// Sum actual main-storage capacity across compatible stacks. Worn
/// equipment and the offhand are never destinations for job outputs.
pub fn can_accept(s: &Snapshot, item: &Item) -> bool {
    let id = normalize(&item.id);
    let cap = if item.max_damage > 0 { 1 } else { stack_limit(&id) };
    let mut remaining = item.count;
    for slot in s.inventory.iter().take(36) {
        let room = match slot {
            None => cap,
            Some(it) if cap > 1 && it.id == id && it.max_damage == 0 && it.damage == item.damage
                && it.enchantments == item.enchantments => cap.saturating_sub(it.count),
            _ => 0,
        };
        remaining = remaining.saturating_sub(room);
        if remaining == 0 { return true; }
    }
    false
}

// ------------------------------------------------------------------ recipes

/// Item counts available for crafting: the inventory plus what already sits in the grid.
fn available(s: &Snapshot) -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    for it in s.inventory.iter().take(36).flatten() {
        *m.entry(normalize(&it.id)).or_insert(0) += it.count;
    }
    if let Some(menu) = s.menu.as_ref().filter(|m| m.is_crafting()) {
        let cells = if menu.kind == "inventory" { 4 } else { 9 };
        for i in 1..=cells {
            if let Some(it) = menu.slot(i) {
                *m.entry(normalize(&it.id)).or_insert(0) += it.count;
            }
        }
    }
    m
}

/// Whether one craft of the recipe can be filled (greedy: each ingredient takes the option
/// with the most items left).
pub fn can_craft(recipe: &RecipeInfo, have: &BTreeMap<String, u32>) -> bool {
    spend(recipe, &mut have.clone())
}

fn spend(recipe: &RecipeInfo, left: &mut BTreeMap<String, u32>) -> bool {
    for options in &recipe.ingredients {
        let pick = options.iter().map(|o| normalize(o)).filter(|o| left.get(o).copied().unwrap_or(0) > 0).max_by_key(|o| left[o]);
        match pick {
            Some(o) => *left.get_mut(&o).unwrap() -= 1,
            None => return false,
        }
    }
    true
}

/// One table, one cleanup. Preserve the planner's order and stop before
/// an unaffordable recipe, an ingredient subgoal, or a full backpack.
/// CraftJob still waits for each actual inventory gain before proceeding.
pub(crate) fn batch_gear(s: &Snapshot, step: &mut Json, missing: &[&str]) {
    let Some(args) = step.get("arguments") else { return; };
    if missing.len() < 2 || s.menu.is_some() || args.s("recipeId").is_some()
        || args.s("item") != Some(normalize(missing[0]).as_str()) || args.i("count") != Some(1)
    { return; }
    let free = s.inventory.iter().take(36).filter(|v|v.is_none()).count();
    let mut budget = available(s);
    let mut items = Vec::new();
    let mut verify = Vec::new();
    for &id in missing.iter().take(free) {
        let Some(recipe) = find_recipe(s,id) else { break; };
        if recipe.ingredients.is_empty() || recipe.result_count != 1 || !spend(recipe,&mut budget) { break; }
        items.push(Json::obj().with("item",normalize(id)).with("count",1));
        let target = s.count(id) + missing[..items.len()].iter().filter(|&&it|it==id).count() as u32;
        verify.push(Json::obj().with("kind","inventory").with("item",normalize(id)).with("count",target));
    }
    if items.len() > 1 {
        step.get_mut("arguments").unwrap().set("items",items);
        step.set("verify",verify);
        step.set("reason","Craft funded gear in priority order before recovering the table.");
    }
}

/// Prefer craftable recipes, then the 2x2 grid. Preserve edible honey
/// when a single cane can make the sugar instead.
pub fn find_recipe<'a>(s: &'a Snapshot, item: &str) -> Option<&'a RecipeInfo> {
    let want = normalize(item);
    let have = available(s);
    s.recipes.iter().filter(|r| normalize(&r.result) == want).max_by_key(|r| {
        let cane = want == "minecraft:sugar" && r.ingredients.len() == 1
            && r.ingredients[0].len() == 1 && normalize(&r.ingredients[0][0]) == "minecraft:sugar_cane";
        (can_craft(r, &have), r.fits_2x2(), cane, std::cmp::Reverse(r.id.clone()))
    })
}

/// The SDK omits blank cells. Only reconstruct sparse patterns with known layouts.
/// Plan the entire craft before touching the cursor, using menu indices throughout.
fn manual_recipe(menu: &MenuView, recipe: &RecipeInfo) -> Option<Vec<InvOp>> {
    let stride = match menu.kind.as_str() {
        "inventory" => 2,
        "minecraft:crafting" => 3,
        _ => return None,
    };
    let cells = stride * stride;
    if menu.carried.is_some() || menu.container <= cells || (0..=cells).any(|i| menu.slot(i).is_some()) {
        return None;
    }
    let n = recipe.ingredients.len();
    let (w, h) = (recipe.width as usize, recipe.height as usize);
    let targets: Vec<usize> = match (w, h, n) {
        (_, _, 0) => return None,
        (0, 0, _) if n <= cells => (1..=n).collect(),
        _ if w <= stride && h <= stride && w * h == n =>
            (0..n).map(|i| 1 + i / w * stride + i % w).collect(),
        (3, 3, 8) if stride == 3 && matches!(recipe.id.as_str(), "minecraft:chest" | "minecraft:furnace") =>
            vec![1, 2, 3, 4, 6, 7, 8, 9],
        (2, 2, 2) if recipe.id == "minecraft:shears" && recipe.result == recipe.id
            && recipe.ingredients.iter().all(|v| v == &["minecraft:iron_ingot"]) => vec![2, stride + 1],
        // Vanilla shaped recipes, with empty cells omitted in row-major order.
        (3, 3, 5) if stride == 3 && matches!(recipe.id.as_str(),
            "minecraft:wooden_pickaxe" | "minecraft:stone_pickaxe" |
            "minecraft:iron_pickaxe" | "minecraft:diamond_pickaxe") => vec![1, 2, 3, 5, 8],
        (2, 3, 5) if stride == 3 && matches!(recipe.id.as_str(),
            "minecraft:stone_axe" | "minecraft:wooden_axe") => vec![1, 2, 4, 5, 8],
        (3, 3, 6) if stride == 3 && recipe.id == "minecraft:bow" => {
            let pattern: Vec<_> = recipe.ingredients.iter().map(|v| v.first().map(String::as_str)).collect();
            let stick = Some("minecraft:stick");
            let string = Some("minecraft:string");
            if pattern == [stick, string, stick, string, stick, string] {
                vec![2, 3, 4, 6, 8, 9]
            } else if pattern == [string, stick, string, stick, string, stick] {
                vec![1, 2, 4, 6, 7, 8]
            } else { return None }
        }
        (3, 3, 8) if stride == 3 && recipe.id == "minecraft:iron_chestplate" => vec![1, 3, 4, 5, 6, 7, 8, 9],
        (3, 3, 7) if stride == 3 && recipe.id == "minecraft:iron_leggings" => vec![1, 2, 3, 4, 6, 7, 9],
        (3, 2, 5) if stride == 3 && recipe.id == recipe.result
            && matches!(recipe.id.as_str(), "minecraft:oak_boat" | "minecraft:spruce_boat"
                | "minecraft:birch_boat" | "minecraft:jungle_boat" | "minecraft:acacia_boat"
                | "minecraft:dark_oak_boat" | "minecraft:mangrove_boat" | "minecraft:cherry_boat"
                | "minecraft:pale_oak_boat" | "minecraft:poplar_boat" | "minecraft:bamboo_raft") => vec![1, 3, 4, 5, 6],
        (3, 2, 5) if stride == 3 && recipe.id == "minecraft:iron_helmet" => vec![1, 2, 3, 4, 6],
        (3, 2, 4) if stride == 3 && matches!(recipe.id.as_str(), "minecraft:iron_boots" | "minecraft:golden_boots") => vec![1, 3, 4, 6],
        (3, 2, 3) if stride == 3 && recipe.id == "minecraft:bucket" => vec![1, 3, 5],
        (3, 3, 7) if stride == 3 && recipe.id == "minecraft:shield" => vec![1, 2, 3, 4, 5, 6, 8],
        _ => return None,
    };
    let mut sources: Vec<_> = (menu.container..menu.container + 36).filter_map(|slot| {
        let it = menu.slot(slot)?;
        Some((slot, normalize(&it.id), it.count, Vec::new()))
    }).collect();
    for (target, options) in targets.into_iter().zip(&recipe.ingredients) {
        let source = sources.iter_mut()
            .filter(|(_, id, count, _)| *count > 0 && options.iter().any(|o| normalize(o) == *id))
            .max_by_key(|(_, _, count, _)| *count)?;
        source.2 -= 1;
        source.3.push(target);
    }
    let mut ops = Vec::new();
    for (slot, _, remaining, targets) in sources {
        if targets.is_empty() {
            continue;
        }
        ops.push(InvOp::ClickMenu { slot, right: false });
        ops.extend(targets.into_iter().map(|slot| InvOp::ClickMenu { slot, right: true }));
        if remaining > 0 {
            ops.push(InvOp::ClickMenu { slot, right: false });
        }
    }
    Some(ops)
}

// ------------------------------------------------------------------ one-shot clicks

/// Click once: keep aiming (from `make`) until the click goes out, then only aim.
#[derive(Default, Clone, Debug)]
struct OnceClick {
    clicked: bool,
}

impl OnceClick {
    fn run(&mut self, mut c: Controls) -> Controls {
        if self.clicked {
            c.use_click = false;
        } else if c.use_click {
            self.clicked = true;
        }
        c
    }
}

// ------------------------------------------------------------------ stations

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operation {
    Open,
    Smelt,
    Leave,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Operation::Open => "open",
            Operation::Smelt => "smelt",
            Operation::Leave => "leave",
        }
    }
}

/// Helper-owned stations by `dimension:x,y,z`, kept across jobs.
#[derive(Default, Clone, Debug)]
pub struct Ledger {
    pub owned: BTreeMap<String, String>,
}

impl Ledger {
    pub fn key(dimension: &str, p: BlockPos) -> String {
        format!("{dimension}:{},{},{}", p.x, p.y, p.z)
    }
    pub fn mark(&mut self, dimension: &str, p: BlockPos, item: &str) {
        self.owned.insert(Self::key(dimension, p), normalize(item));
    }
    pub fn owns(&self, dimension: &str, p: BlockPos) -> bool {
        self.owned.contains_key(&Self::key(dimension, p))
    }
    fn owns_station(&self, dimension: &str, p: BlockPos, item: &str) -> bool {
        self.owned.get(&Self::key(dimension, p)).is_some_and(|id| *id == normalize(item))
    }
    pub fn release(&mut self, dimension: &str, p: BlockPos) {
        self.owned.remove(&Self::key(dimension, p));
    }
    pub fn to_json(&self) -> Json {
        Json::Arr(self.owned.iter().map(|(k, v)| Json::obj().with("location", k.as_str()).with("item", v.as_str())).collect())
    }
}

fn block_is(world: &dyn BlockView, p: BlockPos, item: &str) -> bool {
    world.block(p).is_some_and(|b| normalize(&b.id) == normalize(item))
}

fn furnace_lit(world: &dyn BlockView, p: BlockPos) -> bool {
    world.state_string(p).is_some_and(|st| st.contains("lit=true"))
}

const TABLE: &str = "minecraft:crafting_table";
const MAX_SITES: usize = 3;

// Sand and gravel can support a station and the walk back to its drop.
// Check the whole column on each use. Fail closed for unknown or deep beds.
fn stable_floor(world: &dyn BlockView, mut floor: BlockPos) -> bool {
    for _ in 0..=8 {
        let Some(b) = world.block(floor) else { return false };
        if !b.full() || !b.standable() || b.fluid != crate::blocks::Fluid::None {
            return false;
        }
        if !b.falls {
            return true;
        }
        if !matches!(b.id.as_str(), "sand" | "red_sand" | "gravel") {
            return false;
        }
        floor = floor.down();
    }
    false
}

fn dry_stance(world: &dyn BlockView, p: BlockPos) -> bool {
    stable_floor(world, p.down())
        && [p, p.up()].into_iter().all(|q| world.block(q).is_some_and(|b| b.passable() && !b.is_water()))
}

// Check the swept cells again before each movement input. No pathfinding,
// digging or bridging during recovery. A step needs space above both ends.
fn pickup_path(world: &dyn BlockView, from: BlockPos, to: BlockPos, occupied: bool) -> bool {
    let dx = to.x - from.x;
    let dz = to.z - from.z;
    let dy = to.y - from.y;
    if dx.abs() + dz.abs() > 2 || dy.abs() > 1 || !dry_stance(world, from)
        || !stable_floor(world, to.down())
        || !world.block(to.up()).is_some_and(|b| b.passable() && !b.is_water())
        || !occupied && !world.block(to).is_some_and(|b| b.passable() && !b.is_water())
    {
        return false;
    }
    if dy != 0 {
        let low = if dy > 0 { from } else { to };
        if !world.block(low.up().up()).is_some_and(|b| b.passable() && !b.is_water()) {
            return false;
        }
    }
    dx.abs() + dz.abs() <= 1 || [from.offset(dx.signum(), 0, 0), from.offset(0, 0, dz.signum())]
        .into_iter().all(|mid| dry_stance(world, mid))
}

// While stepping down, the centre enters the lower column before the
// trailing 0.3 blocks of the player's box clear the upper lip. The cell
// under the centre is then air and walk_to's 0.4 stop radius is too wide.
// Accept only actual contact with a single cardinal tread, and recheck
// the same reversible one-step descent as before the station was broken.
fn pickup_lip(s: &Snapshot, w: &dyn BlockView, pos: BlockPos) -> Option<Controls> {
    if s.feet() != pos.up() || !s.on_ground || s.in_water || s.in_lava || s.on_fire
        || s.gliding || s.vehicle_id.is_some() || !s.pos.is_finite()
        || (s.pos.y - (pos.y + 1) as f64).abs() > 0.001
    { return None; }
    let offset = s.pos.sub(pos.bottom_center()).horizontal();
    for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
        let heel = offset.x*x as f64 + offset.z*z as f64;
        let side = offset.x*z as f64 - offset.z*x as f64;
        if heel <= 0.2 || side.abs() > 0.2
            || !pickup_path(w,pos.offset(x,1,z),pos,false)
        { continue; }
        let mut c = interact::walk_to(s,pos.bottom_center());
        c.forward = 0.5;
        return Some(c);
    }
    None
}

// The centre ray may clip the lip of a stair. Try inset points on the
// same support, preserving the exact confirmed pick through the click.
fn place_station(s: &Snapshot, pos: BlockPos, age: u64) -> Controls {
    let mut c = interact::place_on_floor(s, pos);
    if c.use_click {
        c.yaw = Some(s.yaw);
        c.pitch = Some(s.pitch);
    } else {
        let (x, z) = [(0., 0.), (0.31, 0.), (-0.31, 0.), (0., 0.31), (0., -0.31)][(age / 3 % 5) as usize];
        let (yaw, pitch) = look_angles(s.eye(), pos.bottom_center().add(Vec3::new(x, 0.001, z)));
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
    }
    c
}

// A visible floor alone is insufficient under a canopy. Prefer adjacent sites
// with room to walk onto the drop, and never plan a pickup across a hole.
pub(crate) fn station_site(s: &Snapshot, world: &dyn BlockView, rejected: &[BlockPos]) -> Option<BlockPos> {
    let seed = s.player_uuid.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let feet = s.feet();
    let valid = |p: BlockPos| {
        interact::usable_site(s, world, p, rejected)
            && pickup_path(world, feet, p, false)
            && crate::combat::line_of_sight(world, s.eye(), p.center())
    };
    // Prefer an adjacent site for pickup.
    interact::choose_site(feet, seed, |p| (p.x - feet.x).abs() + (p.z - feet.z).abs() == 1 && valid(p))
        .or_else(|| interact::choose_site(feet, seed, valid))
}

pub(crate) fn centered_site(s: &Snapshot, world: &dyn BlockView, rejected: &[BlockPos]) -> Option<BlockPos> {
    if !s.on_ground || !dry_stance(world, s.feet()) || s.feet().bottom_center().sub(s.pos).horizontal_length() < 0.08 {
        return None;
    }
    let mut centered = s.clone();
    centered.pos = s.feet().bottom_center();
    station_site(&centered, world, rejected)
}

// A knockback or another job can leave an owned station down the tunnel.
// Only advance along a short straight dry aisle, checking every tick.
fn approach_owned(s: &Snapshot, world: &dyn BlockView, pos: BlockPos) -> Option<Controls> {
    let f = s.feet();
    let (dx, dz) = (pos.x - f.x, pos.z - f.z);
    let distance = dx.abs() + dz.abs();
    if !s.on_ground || s.in_lava || s.in_water || s.on_fire || f.y != pos.y
        || dx != 0 && dz != 0 || !(3..=6).contains(&distance)
        || !(0..distance).all(|i| dry_stance(world, f.offset(i * dx.signum(), 0, i * dz.signum())))
    {
        return None;
    }
    Some(interact::walk_to(s, pos.bottom_center()))
}

// Keep a confirmed pick steady through the input tick. When the centre
// misses (foliage, a lip, or a partial block), probe lower and upper faces.
fn station_aim(mut c: Controls, s: &Snapshot, p: BlockPos, ticks: u64) -> Controls {
    if c.attack_hold || c.use_click {
        c.yaw = Some(s.yaw);
        c.pitch = Some(s.pitch);
    } else if c.yaw.is_some() {
        let (x, y, z) = match (ticks / 6) % 7 {
            0 => (0., 0., 0.),
            1 => (0., -0.32, 0.),
            2 => (0., 0.38, 0.),
            3 => (0.35, 0., 0.),
            4 => (-0.35, 0., 0.),
            5 => (0., 0., 0.35),
            _ => (0., 0., -0.35),
        };
        let (yaw, pitch) = look_angles(s.eye(), p.center().add(Vec3::new(x, y, z)));
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
    }
    c
}

// A short interruption is recoverable only while the original placement
// remains under continuous observation. Never infer ownership from proximity.
struct Interrupted {
    job: String,
    pos: BlockPos,
    tick: u64,
    expires: u64,
    input: String,
    output: String,
    fuel: String,
    fuel_left: u32,
    total: u32,
}

impl Interrupted {
    fn capture(job: &str, st: &StationJob, s: &Snapshot, ledger: &Ledger) -> Option<Self> {
        let pos = st.pos?;
        let menu = s.menu.as_ref()?;
        if st.op != Operation::Smelt || !st.private_furnace || !st.placed_here || !st.extract
            || !st.loaded || st.phase != "smelting" || st.mixed.is_some()
            || !ledger.owns_station(&s.dimension, pos, "furnace") || !Self::solo(s) { return None; }
        let stored = menu.slot(0).map_or(0, |i| i.count) + menu.slot(2).map_or(0, |i| i.count);
        if stored == 0 { return None; }
        let input = st.input.clone()?;
        let output = st.output.clone()?;
        // Quick move can deposit more than the requested batch. Smelting
        // converts one input to one output while we are away.
        let total = stored + s.count(&input) + s.count(&output);
        let r = Self { job: job.into(), pos, tick: s.tick, expires: s.tick.saturating_add(320),
            input, output, fuel: st.fuel.clone()?, fuel_left: menu.slot(1).map_or(0, |i| i.count), total };
        r.matches(s, menu).then_some(r)
    }

    fn solo(s: &Snapshot) -> bool {
        s.in_world && !s.creative && !s.dead && matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld")
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind()=="player")
    }

    fn matches(&self, s: &Snapshot, m: &MenuView) -> bool {
        m.kind == "minecraft:furnace" && m.container == 3 && m.slots.len() == 39 && m.carried.is_none()
            && m.slot(0).is_none_or(|i| i.id == self.input)
            && m.slot(1).is_none_or(|i| i.id == self.fuel && i.count <= self.fuel_left)
            && m.slot(2).is_none_or(|i| i.id == self.output)
            && self.total == s.count(&self.input) + s.count(&self.output)
                + m.slot(0).map_or(0,|i| i.count) + m.slot(2).map_or(0,|i| i.count)
    }

    fn danger(&self, s: &Snapshot) -> bool {
        !Self::solo(s) || s.in_lava || s.in_water || s.on_fire || s.vehicle.is_some()
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
                && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) < 256.
                    || e.pos.distance_sqr(self.pos.center()) < 256.))
    }
}

pub(crate) fn quiet_kitchen(s: &Snapshot) -> bool {
    s.integrated
        && Interrupted::solo(s)
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.using_item
        && s.vehicle.is_none()
        && s.hurt_time == 0
        && s.damage_taken <= 0.
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) < 256.)
        })
}

// Keep one whole smelt of slack for menu receipts and input changeover.
// Quick-move transfers a whole stack, so both inputs must match exactly.
pub(crate) fn shared_iron_burn(s: &Snapshot, raw: &str, cooked: &str, meals: u32, ore: u32, fuel: &str) -> bool {
    let intact = |id: &str, n| {
        s.count(id) == n && s.inventory.iter().take(36).flatten().any(|it| it.short() == id && it.count == n)
    };
    quiet_kitchen(s)
        && s.health >= 16.
        && s.food >= 18
        && matches!((raw, cooked), ("porkchop", "cooked_porkchop") | ("beef", "cooked_beef"))
        && matches!(fuel, "coal" | "charcoal")
        && meals > 0
        && ore > 0
        && meals.saturating_add(ore) < burn_ticks(fuel).unwrap_or(0) / 200
        && intact(raw, meals)
        && intact("raw_iron", ore)
        && intact(fuel, 1)
        && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 4
}

pub struct StationJob {
    salvage: Option<Interrupted>,
    pub op: Operation,
    pub phase: String,
    phase_tick: u64,
    ticks: u64,
    dimension: String,
    pub station: String,
    pub pos: Option<BlockPos>,
    pub placed: bool,
    private_furnace: bool,
    staging_until: u64,
    receipt: Option<Receipt>,
    rejected: Vec<BlockPos>,
    open_clicks: u8,
    placement_clicks: u8,
    approach_ticks: u8,
    placed_here: bool,
    relocating: bool,
    click: OnceClick,
    extract: bool,
    break_owned: bool,
    input: Option<String>,
    output: Option<String>,
    fuel: Option<String>,
    explicit_fuel: bool,
    mixed: Option<MixedBatch>,
    iron_after_meal: Option<(u32, u32)>,
    vein: Option<overlap::Vein>,
    plank_load: Option<overlap::PlankLoad>,
    count: u32,
    starting_output: u32,
    loaded: bool,
    cleaning: bool,
    last_load: u64,
    starting_station_count: u32,
    radius: i32,
    place_if_needed: bool,
    pub failure: Option<String>,
    pub events: Vec<(String, Json)>,
}

impl StationJob {
    fn base(op: Operation, s: &Snapshot, station: &str) -> Self {
        StationJob {
            salvage: None,
            op,
            phase: "locating".into(),
            phase_tick: 0,
            ticks: 0,
            dimension: s.dimension.clone(),
            station: normalize(station),
            pos: None,
            placed: false,
            private_furnace: false,
            staging_until: 0,
            receipt: None,
            rejected: Vec::new(),
            open_clicks: 0,
            placement_clicks: 0,
            approach_ticks: 0,
            placed_here: false,
            relocating: false,
            click: OnceClick::default(),
            extract: false,
            break_owned: false,
            input: None,
            output: None,
            fuel: None,
            explicit_fuel: false,
            mixed: None,
            iron_after_meal: None,
            vein: None,
            plank_load: None,
            count: 0,
            starting_output: 0,
            loaded: false,
            cleaning: false,
            last_load: 0,
            starting_station_count: 0,
            radius: 5,
            place_if_needed: true,
            failure: None,
            events: Vec::new(),
        }
    }

    pub fn open(s: &Snapshot, a: &Json) -> Result<Self, (String, String)> {
        let station = normalize(a.s("station").ok_or(("invalid_arguments".to_string(), "station is required".to_string()))?);
        if !STATIONS.contains(&station.as_str()) {
            return Err(("invalid_arguments".into(), format!("Unsupported managed station: {station}")));
        }
        let mut j = Self::base(Operation::Open, s, &station);
        j.radius = a.i("radius").unwrap_or(5).clamp(1, 8) as i32;
        j.place_if_needed = a.b("placeIfNeeded").unwrap_or(true);
        Ok(j)
    }

    pub fn smelt(s: &Snapshot, a: &Json) -> Result<Self, (String, String)> {
        let input = normalize(a.s("input").ok_or(("invalid_arguments".to_string(), "input is required".to_string()))?);
        let output = normalize(a.s("output").ok_or(("invalid_arguments".to_string(), "output is required".to_string()))?);
        let count = a.i("count").unwrap_or(1).clamp(1, 256) as u32;
        if s.count(&input) < count {
            return Err(("insufficient_input".into(), format!("Need at least {count} {input}")));
        }
        let rescue = if a.b("netherChicken") == Some(true) {
            let Some((_, fuels)) = rescue_fuel(s).filter(|(n,_)| *n == count
                && a.b("freshWorld")==Some(true) && a.b("creditsRun")==Some(true)
                && a.b("privateFurnace")==Some(true) && a.b("cleanupAfter")==Some(true)
                && input=="minecraft:chicken" && output=="minecraft:cooked_chicken"
                && a.get("fuel").is_none()) else {
                return Err(("invalid_fuel".into(), "Nether recovery load is no longer verified".into()));
            };
            Some(fuels)
        } else { None };
        let fuel = match a.s("fuel") {
            Some(f) => Some(normalize(f)),
            None => rescue.as_ref().map(|items| items[0].0.clone()).or_else(|| choose_fuel(s, &input, count)),
        };
        let Some(fuel) = fuel else { return Err(("fuel_not_found".into(), "No furnace fuel found in inventory".into())) };
        if s.count(&fuel) == 0 || burn_ticks(&fuel).is_none() {
            return Err(("invalid_fuel".into(), format!("{fuel} is unavailable or not valid furnace fuel")));
        }
        let mut j = Self::base(Operation::Smelt, s, "minecraft:furnace");
        j.explicit_fuel = a.s("fuel").is_some();
        j.private_furnace = a.b("privateFurnace").unwrap_or(false);
        j.extract = a.b("cleanupAfter").unwrap_or(true);
        j.break_owned = j.extract;
        j.starting_output = s.count(&output);
        let fuel = if let Some(boards) = rescue {
            j.mixed = Some(MixedBatch {
                remaining: boards.iter().map(|(_,n)| *n).sum(), boards,
                pending: None, fuel_sent: 0, input_sent: false, output_sent: false,
            });
            fuel
        } else if !j.explicit_fuel && j.private_furnace && j.extract && output == "minecraft:iron_ingot"
            && count <= mixed_fuel_capacity(s, &input)
            && s.count(&fuel) * burn_ticks(&fuel).unwrap_or(0) < count * 200
        {
            let boards = plank_supply(s);
            let first = boards[0].0.clone();
            j.mixed = Some(MixedBatch {
                boards, remaining: (count * 200).div_ceil(300),
                pending: None, fuel_sent: 0, input_sent: false, output_sent: false,
            });
            first
        } else { fuel };
        if let Some(n) = a.i("ironAfterMeal") {
            let ore = u32::try_from(n).unwrap_or(0);
            if !j.private_furnace
                || !j.extract
                || !j.explicit_fuel
                || a.b("creditsRun") != Some(true)
                || a.b("freshWorld") != Some(true)
                || !shared_iron_burn(
                    s,
                    input.trim_start_matches("minecraft:"),
                    output.trim_start_matches("minecraft:"),
                    count,
                    ore,
                    fuel.trim_start_matches("minecraft:"),
                )
            {
                return Err(("unsafe_shared_burn".into(), "The meal and iron load no longer match.".into()));
            }
            j.iron_after_meal = Some((ore, s.count("iron_ingot")));
        }
        j.events.push(("furnace_started".into(), Json::obj().with("input", input.as_str()).with("output", output.as_str()).with("count", count).with("fuel", fuel.as_str())));
        j.input = Some(input);
        j.output = Some(output);
        j.fuel = Some(fuel);
        j.count = count;
        Ok(j)
    }

    /// `station.leave` for the remembered station (or the open menu).
    pub fn leave(s: &Snapshot, a: &Json, ledger: &Ledger, last: Option<(BlockPos, String)>) -> Result<Self, (String, String)> {
        if last.is_none() && s.menu.is_none() {
            return Err(("no_station".into(), "No managed station is open or remembered".into()));
        }
        let (pos, station) = last.map(|(p, st)| (Some(p), st)).unwrap_or((None, String::new()));
        let mut j = Self::base(Operation::Leave, s, if station.is_empty() { "minecraft:air" } else { &station });
        j.pos = pos;
        j.placed = pos.is_some_and(|p| ledger.owns_station(&s.dimension, p, &j.station));
        j.break_owned = a.b("breakIfOwned").unwrap_or(true);
        let furnace_like = ["furnace", "blast_furnace", "smoker"].iter().any(|f| j.station.ends_with(&format!(":{f}")));
        j.extract = a.b("extractAll").unwrap_or(j.placed || furnace_like);
        j.starting_station_count = s.count(&j.station) + if j.placed { 1 } else { 0 };
        j.begin_cleanup(s);
        Ok(j)
    }

    /// Cleanup of a station another job placed (the crafting job's own table).
    pub fn cleanup_owned(s: &Snapshot, pos: BlockPos, item: &str) -> Self {
        let mut j = Self::base(Operation::Leave, s, item);
        j.pos = Some(pos);
        j.placed = true;
        j.extract = true;
        j.break_owned = true;
        // The station item was already consumed: the verified post-pickup target is +1.
        j.starting_station_count = s.count(item) + 1;
        // Crafting grids are per-menu. Closing returns the inputs automatically.
        j.begin_cleanup(s);
        j
    }

    fn begin_cleanup(&mut self, s: &Snapshot) {
        let phase = match &s.menu {
            None if self.station != TABLE => "opening",
            Some(_) if self.extract => "extracting",
            _ => "closing",
        };
        self.enter(phase);
    }

    fn enter(&mut self, phase: &str) {
        self.phase = phase.to_string();
        self.phase_tick = self.ticks;
        self.click = OnceClick::default();
    }

    fn since(&self) -> u64 {
        self.ticks - self.phase_tick
    }

    pub fn status(&self, s: &Snapshot, ledger: &Ledger) -> Json {
        Json::obj()
            .with("active", self.phase != "done" && self.phase != "failed")
            .with("operation", self.op.name())
            .with("phase", self.phase.as_str())
            .with("station", self.station.as_str())
            .with("position", self.pos.map(|p| p.short()))
            .with("placedByHelper", self.placed)
            .with("placementClicks", self.placement_clicks as u32)
            .with("rejectedSites", self.rejected.len() as u32)
            .with("input", self.input.clone())
            .with("output", self.output.clone())
            .with("requestedOutput", self.count)
            .with("collectedOutput", self.output.as_ref().map(|o| s.count(o).saturating_sub(self.starting_output)).unwrap_or(0))
            .with("ticks", self.ticks)
            .with("failure", self.failure.clone())
            .with("ownedStations", ledger.to_json())
            .with("cleanupPolicy", "extract and verify contents before closing; break and verify pickup only for helper-owned stations")
    }

    fn finish(&mut self, s: &Snapshot, ledger: &Ledger, phase: &str) -> Step {
        self.phase = phase.to_string();
        let mut st = self.status(s, ledger);
        st.set("active", false);
        let kind = match (self.op, self.failure.is_none()) {
            (Operation::Smelt, true) => "furnace_completed",
            (Operation::Smelt, false) => "furnace_failed",
            (_, true) => "station_completed",
            (_, false) => "station_failed",
        };
        self.events.push((kind.into(), st.clone()));
        Step::Done(self.failure.is_none(), st)
    }

    /// `StationController.fail`: a loaded or placed furnace first goes through cleanup.
    fn fail(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &Ledger, reason: &str) -> Step {
        let recoverable = self.op == Operation::Smelt
            && !self.cleaning
            && !reason.starts_with("server_refused")
            && reason != "local_player_dead"
            && !reason.starts_with("inventory_full")
            && (self.loaded || self.placed && self.pos.is_some_and(|p| block_is(world, p, &self.station)))
            && !["extracting", "closing", "breaking", "pickup"].contains(&self.phase.as_str());
        self.failure = Some(reason.to_string());
        if recoverable {
            self.cleaning = true;
            self.extract = true;
            self.break_owned = true;
            self.enter("extracting");
            return Step::Wait;
        }
        self.finish(s, ledger, "failed")
    }

    pub fn cancel(&mut self, s: &Snapshot, ledger: &Ledger, reason: &str) -> Json {
        self.failure = Some(reason.to_string());
        match self.finish(s, ledger, "failed") {
            Step::Done(_, r) => r,
            _ => Json::Null,
        }
    }

    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        if s.dimension != self.dimension {
            self.failure = Some("dimension_changed".into());
            return self.finish(s, ledger, "failed");
        }
        if s.dead || s.health <= 0.0 {
            return self.fail(s, world, ledger, "local_player_dead");
        }
        self.ticks += 1;
        let limit = if self.iron_after_meal.is_some() {
            // Switching to a short iron load must not shrink the timeout
            // below the time already spent on the meal.
            7 * 500 + 1200
        } else if self.op == Operation::Smelt { self.count as u64 * 500 + 1200 } else { 1200 };
        if self.mixed.is_some() && self.phase == "smelting" && self.ticks >= limit - 3 {
            return self.abandon_mixed("mixed_smelt_timeout");
        }
        if self.ticks > limit {
            return self.fail(s, world, ledger, "station_operation_timeout");
        }
        if let Some(r) = &mut self.receipt {
            r.observe(s);
        }
        // Inventory-index swaps span multiple client ticks. Closing the
        // adapter's temporary player inventory here would cancel the click
        // before it runs. Only defer an inventory we just asked to stage
        // through, and bound the wait if the adapter fails to close it.
        if self.ticks <= self.staging_until && s.menu.as_ref().is_some_and(|m| m.kind == "inventory") {
            return Step::Wait;
        }
        self.staging_until = 0;
        if let Some(r) = &self.salvage {
            let still_owned = ledger.owns_station(&s.dimension, r.pos, "furnace")
                && block_is(world, r.pos, "furnace");
            let collecting = matches!(self.phase.as_str(),"pickup"|"done")
                || self.phase == "breaking" && world.block(r.pos).is_some_and(|b| b.is_air());
            let menu_ok = s.menu.as_ref().is_none_or(|m|
                matches!(self.phase.as_str(),"awaiting_menu"|"extracting"|"closing")
                    && r.matches(s,m));
            if self.ticks > 240 || !menu_ok || !collecting && !still_owned
                || self.phase == "breaking" && s.count(&r.input)+s.count(&r.output) != r.total {
                let close = matches!(self.phase.as_str(),"awaiting_menu"|"extracting"|"closing")
                    && s.menu.as_ref().is_some_and(|m| m.kind=="minecraft:furnace");
                let mut result = self.cancel(s,ledger,"interrupted_furnace_changed");
                result.set("closedScreen",close);
                return Step::Done(false,result);
            }
        }
        match self.phase.clone().as_str() {
            "locating" => self.locate_or_place(s, world, ledger),
            "awaiting_block" => {
                let pos = self.pos.unwrap();
                let confirmed = self.receipt.as_ref().is_some_and(|r| r.confirmed(s)) && block_is(world, pos, &self.station);
                if confirmed {
                    self.placed = true;
                    self.placed_here = true;
                    ledger.mark(&self.dimension, pos, &self.station);
                    self.receipt = None;
                    self.enter("opening");
                    Step::Wait
                } else if self.since() > 40 || (!self.click.clicked && self.since() > 15) {
                    // Never spend another item after an ambiguous placement.
                    let unchanged = self.receipt.as_ref().is_some_and(|r| !r.block_seen && s.count(&r.block) == r.item_count);
                    if unchanged && world.block(pos).is_some_and(|b| b.is_air()) && self.rejected.len() + 1 < MAX_SITES {
                        // In a one-site mine a dropped click used to exhaust all
                        // choices. Retry once, only after the complete unchanged
                        // receipt window and a fresh check of that same site.
                        self.rejected.push(pos);
                        if self.click.clicked && self.placement_clicks == 1
                            && station_site(s, world, &self.rejected).is_none()
                            && interact::usable_site(s, world, pos, &[])
                            && pickup_path(world, s.feet(), pos, false)
                        {
                            self.rejected.pop();
                            self.enter("awaiting_block");
                            return Step::Wait;
                        }
                        self.receipt = None;
                        self.pos = None;
                        self.enter("locating");
                        return Step::Wait;
                    }
                    self.fail(s, world, ledger, "station_placement_not_observed")
                } else {
                    self.aim_placement(s, world, pos)
                }
            }
            "opening" => {
                let Some(pos) = self.pos.filter(|p| block_is(world, *p, &self.station)) else {
                    return self.fail(s, world, ledger, "station_missing");
                };
                if s.menu.is_some() {
                    self.enter("awaiting_menu");
                    return Step::Wait;
                }
                if self.placed && ledger.owns_station(&self.dimension, pos, &self.station)
                    && self.since() < 32 && let Some(walk) = approach_owned(s, world, pos)
                {
                    return Step::Run(walk);
                }
                if !interact::reachable(s, pos) {
                    return self.fail(s, world, ledger, "station_out_of_reach");
                }
                let aim = station_aim(interact::use_block(s, pos), s, pos, self.since());
                let c = self.click.run(aim);
                if self.click.clicked {
                    self.open_clicks += 1;
                    self.enter("awaiting_menu");
                } else if self.since() > 42 {
                    return self.reject_open(s, world, ledger);
                }
                Step::Run(c)
            }
            "awaiting_menu" => match &s.menu {
                Some(m) => {
                    self.open_clicks = 0;
                    match self.op {
                        Operation::Open if self.station == TABLE && m.kind != "minecraft:crafting" => {
                            return self.fail(s, world, ledger, "unexpected_station_menu");
                        }
                        Operation::Open => {
                            self.events.push(("station_opened".into(), Json::obj().with("station", self.station.as_str()).with("menu", m.kind.as_str())));
                            return self.finish(s, ledger, "opened");
                        }
                        Operation::Smelt if m.is_furnace() => {
                            let next = if self.cleaning { "extracting" } else if self.loaded { "smelting" } else { "loading" };
                            self.enter(next);
                        }
                        Operation::Leave => self.enter("extracting"),
                        _ if self.since() > 40 => return self.fail(s, world, ledger, "unexpected_station_menu"),
                        _ => {}
                    }
                    Step::Wait
                }
                None => {
                    if self.since() > 14 {
                        if self.open_clicks >= 3 {
                            return self.reject_open(s, world, ledger);
                        }
                        self.enter("opening");
                    }
                    Step::Wait
                }
            },
            "loading" => self.load(s, world, ledger),
            "mining_while_lit" => self.mine_ore(s, world, ledger),
            "smelting" => self.smelt_tick(s, world, ledger),
            "extracting" => self.extract_tick(s, world, ledger),
            "closing" => {
                let next = if self.break_owned && self.placed { "breaking" } else { "done" };
                self.enter(next);
                if s.menu.is_some() {
                    return Step::Run(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
                }
                Step::Wait
            }
            "breaking" => {
                let pos = self.pos.unwrap();
                if s.menu.is_some() {
                    return Step::Run(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
                }
                if world.block(pos).is_none() {
                    return self.fail(s, world, ledger, "station_unloaded");
                }
                if !block_is(world, pos, &self.station) {
                    ledger.release(&self.dimension, pos);
                    self.enter("pickup");
                    return Step::Wait;
                }
                if !ledger.owns_station(&self.dimension, pos, &self.station) {
                    return self.fail(s, world, ledger, "station_ownership_lost");
                }
                if self.since() < 32 && let Some(walk) = approach_owned(s, world, pos) {
                    return Step::Run(walk);
                }
                if !pickup_path(world, s.feet(), pos, true) {
                    return self.fail(s, world, ledger, "station_recovery_path_unsafe");
                }
                let needs_pickaxe = world.block(pos).is_some_and(|b| b.tool == crate::blocks::Tool::Pickaxe);
                if needs_pickaxe && !s.inventory.iter().take(36).flatten().any(|i| i.id.ends_with("_pickaxe")) {
                    return self.fail(s, world, ledger, "station_recovery_tool_missing");
                }
                if self.since() > 200 {
                    return self.fail(s, world, ledger, "station_break_timeout");
                }
                self.equip_or_act(station_aim(interact::break_block(s, world, pos), s, pos, self.since()))
            }
            "pickup" => {
                let pos = self.pos.unwrap();
                if block_is(world, pos, &self.station) {
                    // Ownership ended at disappearance. Never mine a replacement.
                    return self.fail(s, world, ledger, "station_reappeared_before_pickup");
                }
                if world.block(pos).is_some() && s.count(&self.station) >= self.starting_station_count {
                    ledger.release(&self.dimension, pos);
                    if self.relocating {
                        self.relocating = false;
                        self.placed = false;
                        self.placed_here = false;
                        self.pos = None;
                        self.enter("locating");
                    } else {
                        self.enter("done");
                    }
                    return Step::Wait;
                }
                if self.since() > 120 {
                    return self.fail(s, world, ledger, "station_broken_but_pickup_not_verified");
                }
                if s.feet() == pos.up() {
                    return pickup_lip(s,world,pos).map_or(Step::Wait,Step::Run);
                }
                if !s.on_ground || s.in_water || s.in_lava || !pickup_path(world, s.feet(), pos, false) {
                    return Step::Wait;
                }
                let mut walk = interact::walk_to(s, pos.bottom_center());
                walk.jump = pos.y > s.feet().y && walk.forward > 0.;
                Step::Run(walk)
            }
            "done" => {
                let phase = if self.failure.is_none() { "cleaned" } else { "failed" };
                self.finish(s, ledger, phase)
            }
            other => {
                let r = format!("unknown_phase:{other}");
                self.fail(s, world, ledger, &r)
            }
        }
    }

    fn reject_open(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &Ledger) -> Step {
        if self.op != Operation::Open || self.station != TABLE {
            return self.fail(s, world, ledger, "station_open_rejected");
        }
        self.rejected.push(self.pos.unwrap());
        self.open_clicks = 0;
        let retry = self.place_if_needed && self.rejected.len() < MAX_SITES;
        if self.placed_here {
            self.relocating = retry;
            if !retry {
                self.failure = Some("station_open_rejected".into());
            }
            self.enter("breaking");
            return Step::Wait;
        }
        if retry && s.count(TABLE) > 0 {
            self.pos = None;
            self.placed = false;
            self.enter("locating");
            return Step::Wait;
        }
        self.fail(s, world, ledger, "station_open_rejected")
    }

    fn equip_or_act(&mut self, c: Controls) -> Step {
        if matches!(c.inventory.as_slice(), [InvOp::Swap { .. }]) {
            self.staging_until = self.ticks + 6;
        }
        Step::Run(c)
    }

    fn locate_or_place(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        if s.menu.is_some() {
            return Step::Run(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
        }
        let nearby = if self.op == Operation::Smelt && self.private_furnace { None } else { interact::nearest_block(s, world, &self.station, self.radius) };
        if let Some(p) = nearby.filter(|p| !self.rejected.contains(p)) {
            self.pos = Some(p);
            self.placed = ledger.owns_station(&self.dimension, p, &self.station);
            self.starting_station_count = s.count(&self.station) + if self.placed { 1 } else { 0 };
            self.enter("opening");
            return Step::Wait;
        }
        if !self.place_if_needed {
            let r = format!("station_not_found: no {} within radius {}", self.station, self.radius);
            return self.fail(s, world, ledger, &r);
        }
        match interact::hold_item(s, &self.station) {
            Err(_) => {
                let r = format!("station_not_found: no {} nearby and none carried", self.station);
                return self.fail(s, world, ledger, &r);
            }
            Ok(Some(c)) => return self.equip_or_act(c),
            Ok(None) => {}
        }
        let Some(site) = station_site(s, world, &self.rejected) else {
            // A player straddling two cells can occupy the only usable
            // tunnel site. Move only within the current safe cell and
            // only when the centred snapshot predicts a usable placement.
            if self.approach_ticks < 12 && centered_site(s, world, &self.rejected).is_some() {
                self.approach_ticks += 1;
                let mut walk = interact::walk_to(s, s.feet().bottom_center());
                walk.forward = 1.;
                walk.sneak = true;
                return Step::Run(walk);
            }
            return self.fail(s, world, ledger, "no_station_placement");
        };
        self.pos = Some(site);
        self.receipt = Some(Receipt::begin(s, site, &self.station));
        self.starting_station_count = s.count(&self.station);
        self.enter("awaiting_block");
        self.aim_placement(s, world, site)
    }

    fn aim_placement(&mut self, s: &Snapshot, world: &dyn BlockView, pos: BlockPos) -> Step {
        let Some(r) = &self.receipt else { return Step::Wait };
        if self.click.clicked || r.block_seen || s.count(&r.block) != r.item_count
            || !s.held().is_some_and(|i| normalize(&i.id) == self.station)
            || !interact::usable_site(s, world, pos, &self.rejected) || !pickup_path(world, s.feet(), pos, false)
        {
            return Step::Wait;
        }
        let c = self.click.run(place_station(s, pos, self.since()));
        if c.use_click {
            self.placement_clicks += 1;
            self.phase_tick = self.ticks; // Give the server the full receipt window.
        }
        Step::Run(c)
    }

    fn quick_move_player(&self, menu: &MenuView, item: &str) -> Option<Controls> {
        let slot = menu.player_slot_with(item)?;
        Some(Controls { inventory: vec![InvOp::QuickMoveMenu { slot }], active: true, ..Controls::idle() })
    }

    fn load(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        let Some(menu) = s.menu.as_ref().filter(|m| m.is_furnace()) else {
            self.enter("opening");
            return Step::Wait;
        };
        if !self.loaded {
            if menu.slot(0).is_some() || menu.slot(1).is_some() || menu.slot(2).is_some() {
                // Someone else's furnace: leave the block and every item in it alone.
                self.pos = None;
                self.placed = false;
                if !self.private_furnace && s.count(&self.station) > 0 {
                    self.private_furnace = true;
                    self.enter("locating");
                    return Step::Run(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
                }
                self.failure = Some("furnace_occupied_contents_preserved".into());
                self.enter("closing");
                return Step::Wait;
            }
            self.loaded = true;
        }
        if self.mixed.is_some() {
            self.enter("smelting");
            return Step::Wait;
        }
        let lit = self.pos.is_some_and(|p| furnace_lit(world, p));
        let input = self.input.clone().unwrap();
        let fuel = self.fuel.clone().unwrap();
        if menu.slot(0).is_none() {
            if let Some(c) = self.quick_move_player(menu, &input) {
                return Step::Run(c);
            }
        }
        if self.plank_load.is_some() {
            return self.load_overlap_planks(s, menu, world, ledger);
        }
        if menu.slot(1).is_none() && !lit {
            if let Some(c) = self.quick_move_player(menu, &fuel) {
                return Step::Run(c);
            }
        }
        if menu.slot(0).is_some() && (menu.slot(1).is_some() || lit) {
            self.last_load = self.ticks;
            self.enter("smelting");
            Step::Wait
        } else if self.since() > 40 {
            self.fail(s, world, ledger, "furnace_load_failed")
        } else {
            Step::Wait
        }
    }

    fn abandon_mixed(&mut self, reason: &str) -> Step {
        self.failure = Some(reason.into());
        self.break_owned = false;
        self.enter("closing");
        Step::Wait
    }

    // The private menu was confirmed empty by load(). Acknowledge each
    // transfer before another click, and queue the next species as soon as
    // the last plank ignites, before a gap can erase partial cook progress.
    fn mixed_tick(&mut self, s: &Snapshot, menu: &MenuView) -> Step {
        let batch = self.mixed.as_mut().unwrap();
        let input = self.input.as_deref().unwrap();
        let output = self.output.as_deref().unwrap();
        let unexpected = menu.kind != "minecraft:furnace" || menu.container != 3 || menu.slots.len() != 39
            || menu.slot(0).is_some_and(|i| i.id != input || i.count > self.count)
            || menu.slot(1).is_some_and(|i| Some(&i.id) != self.fuel.as_ref() || i.count > batch.fuel_sent)
            || menu.slot(2).is_some_and(|i| i.id != output || i.count > self.count);
        if unexpected {
            return self.abandon_mixed("mixed_furnace_contents_changed");
        }
        if let Some((id, expected, tick)) = &batch.pending {
            if menu.carried.is_some() || s.count(id) != *expected {
                if self.ticks.saturating_sub(*tick) > 80 {
                    return self.abandon_mixed("mixed_transfer_unconfirmed");
                }
                return Step::Wait;
            }
            // The native adapter serializes menu clicks and waits for two
            // feed updates after the cursor is returned to its source.
            batch.pending = None;
            self.last_load = self.ticks;
        }
        if self.ticks.saturating_sub(self.last_load) < 3 { return Step::Wait; }
        if menu.carried.is_some() { return Step::Wait; }
        if !batch.input_sent {
            if menu.slot(0).is_some() || menu.slot(1).is_some() || menu.slot(2).is_some()
                || s.count(output) != self.starting_output || s.count(input) < self.count
            { return self.abandon_mixed("mixed_furnace_contents_changed"); }
            let Some(c) = transfer(menu, input, self.count, 0) else { return self.abandon_mixed("mixed_input_unavailable") };
            batch.pending = Some((input.into(), s.count(input).saturating_sub(self.count), self.ticks));
            batch.input_sent = true;
            return Step::Run(c);
        }
        let cooked = menu.slot(2).map_or(0, |i| i.count);
        if batch.output_sent {
            if cooked == 0 && menu.slot(0).is_none() && menu.slot(1).is_none()
                && s.count(output) == self.starting_output + self.count {
                self.cleaning = true;
                self.enter("closing");
            }
            return Step::Wait;
        }
        if menu.slot(0).map_or(0, |i| i.count) + cooked != self.count
            || s.count(output) != self.starting_output || menu.slot(1).is_some()
        { return Step::Wait; }
        if cooked == self.count {
            if !can_accept(s, menu.slot(2).unwrap()) { return Step::Wait; }
            batch.output_sent = true;
            batch.pending = Some((output.into(), self.starting_output + self.count, self.ticks));
            return Step::Run(Controls { inventory: vec![InvOp::QuickMoveMenu { slot: 2 }], active: true, ..Controls::idle() });
        }
        if batch.remaining == 0 { return Step::Wait; }
        let Some((id, available)) = batch.boards.iter_mut().find(|(_, n)| *n > 0) else { return Step::Wait };
        let Some(slot) = menu.player_slot_with(id) else { return self.abandon_mixed("mixed_fuel_unavailable") };
        if id == "minecraft:wooden_pickaxe" && !(s.count(id) == 1 && s.inventory.iter().take(36).flatten()
            .any(|i| i.id == *id && i.plain_pick && i.enchantments.is_empty()))
        { return self.abandon_mixed("mixed_fuel_changed"); }
        let n = batch.remaining.min(*available).min(menu.slot(slot).unwrap().count);
        if s.count(id) < n { return self.abandon_mixed("mixed_fuel_unavailable"); }
        let Some(c) = transfer(menu, id, n, 1) else { return Step::Wait };
        batch.pending = Some((id.clone(), s.count(id).saturating_sub(n), self.ticks));
        batch.fuel_sent = n;
        batch.remaining -= n;
        *available -= n;
        self.fuel = Some(id.clone());
        Step::Run(c)
    }

    fn smelt_tick(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        let Some(menu) = s.menu.as_ref().filter(|m| m.is_furnace()) else {
            self.enter("opening");
            return Step::Wait;
        };
        if self.mixed.is_some() { return self.mixed_tick(s, menu); }
        if self.plank_load.is_some() && let Some(step) = self.check_overlap_planks(s, menu, world, ledger) {
            return step;
        }
        if self.vein.is_some() && let Some(step) = self.overlap_tick(s, world, ledger, menu) {
            return step;
        }
        let output = self.output.clone().unwrap();
        let input = self.input.clone().unwrap();
        if let Some(out) = menu.slot(2) {
            if normalize(&out.id) != output {
                return self.fail(s, world, ledger, "unexpected_furnace_output");
            }
            if !can_accept(s, out) {
                return self.fail(s, world, ledger, "inventory_full_cannot_collect_furnace_output");
            }
            if self.ticks - self.last_load >= 5 {
                self.last_load = self.ticks;
                return Step::Run(Controls { inventory: vec![InvOp::QuickMoveMenu { slot: 2 }], active: true, ..Controls::idle() });
            }
            return Step::Wait;
        }
        let collected = s.count(&output).saturating_sub(self.starting_output);
        if collected >= self.count
            && let Some((ore, ingots)) = self.iron_after_meal
            && input != "minecraft:raw_iron"
        {
            // Only switch recipes after a server-confirmed meal receipt
            // and while our private, empty furnace is still burning.
            if self.ticks - self.last_load < 5 {
                return Step::Wait;
            }
            if collected != self.count
                || !self.placed_here
                || !quiet_kitchen(s)
                || !self.pos.is_some_and(|p| ledger.owns_station(&s.dimension, p, "furnace") && furnace_lit(world, p))
                || menu.kind != "minecraft:furnace"
                || menu.carried.is_some()
                || menu.slot(0).is_some()
                || menu.slot(1).is_some()
                || s.count(&input) != 0
                || s.count("iron_ingot") != ingots
                || s.count("raw_iron") != ore
                || !menu
                    .player_slot_with("minecraft:raw_iron")
                    .and_then(|slot| menu.slot(slot))
                    .is_some_and(|it| it.count == ore)
                || !can_accept(s, &Item::new("iron_ingot", ore))
                || s.health < 16.
                || s.food < 16
            {
                return self.fail(s, world, ledger, "shared_burn_changed");
            }
            self.events.push((
                "furnace_meal_verified".into(),
                Json::obj().with("item", output).with("count", collected).with("iron", ore),
            ));
            self.input = Some("minecraft:raw_iron".into());
            self.output = Some("minecraft:iron_ingot".into());
            self.starting_output = ingots;
            self.count = ore;
            self.last_load = self.ticks;
            return Step::Run(self.quick_move_player(menu, "minecraft:raw_iron").unwrap());
        }
        if collected >= self.count {
            self.cleaning = true;
            let next = if self.extract { "extracting" } else { "closing" };
            self.enter(next);
            return Step::Wait;
        }
        // Quick-move moves one stack: refill while the last fuel still burns.
        if menu.slot(0).is_none() && menu.slot(2).is_none() {
            if self.ticks - self.last_load < 5 {
                return Step::Wait;
            }
            self.last_load = self.ticks;
            match self.quick_move_player(menu, &input) {
                Some(c) => return Step::Run(c),
                None => return self.fail(s, world, ledger, "input_exhausted_before_target"),
            }
        }
        let lit = self.pos.is_some_and(|p| furnace_lit(world, p));
        if !lit && menu.slot(1).is_none() && menu.slot(0).is_some() && self.ticks - self.last_load >= 5 {
            let fuel = self.fuel.clone().unwrap();
            if self.iron_after_meal.is_some() {
                return self.fail(s,world,ledger,"shared_burn_exhausted");
            }
            if self.plank_load.is_some() {
                return self.fail(s, world, ledger, "overlap_plank_budget_exhausted");
            }
            let replacement = if self.explicit_fuel { (s.count(&fuel) > 0).then_some(fuel) } else { choose_fuel(s, &input, self.count - collected) };
            match replacement {
                None => return self.fail(s, world, ledger, "fuel_exhausted_before_target"),
                Some(f) => {
                    self.last_load = self.ticks;
                    let c = self.quick_move_player(menu, &f);
                    self.fuel = Some(f);
                    if let Some(c) = c {
                        return Step::Run(c);
                    }
                }
            }
        }
        Step::Wait
    }

    fn extract_tick(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        let Some(menu) = &s.menu else {
            self.begin_cleanup(s);
            return Step::Wait;
        };
        if self.station == TABLE && menu.kind != "minecraft:crafting" {
            self.enter("closing");
            return Step::Wait;
        }
        if self.op == Operation::Smelt && !menu.is_furnace() {
            return self.fail(s, world, ledger, "unexpected_station_menu");
        }
        if !self.extract {
            self.enter("closing");
            return Step::Wait;
        }
        let mut ops = Vec::new();
        for i in 0..menu.container {
            if menu.kind == "minecraft:crafting" && i == 0 {
                continue; // a table's result slot is a preview, not contents
            }
            if let Some(it) = menu.slot(i) {
                if !can_accept(s, it) {
                    return self.fail(s, world, ledger, "inventory_full_station_contents_preserved");
                }
                ops.push(InvOp::QuickMoveMenu { slot: i });
            }
        }
        if ops.is_empty() {
            self.enter("closing");
            return Step::Wait;
        }
        if self.since() > 40 {
            return self.fail(s, world, ledger, "inventory_full_station_contents_preserved");
        }
        if self.since() % 4 != 0 {
            return Step::Wait;
        }
        Step::Run(Controls { inventory: ops, active: true, ..Controls::idle() })
    }
}

// ------------------------------------------------------------------ crafting

pub struct CraftJob {
    pinned_recipe: Option<RecipeInfo>,
    queue: Vec<(String, u32)>,
    index: usize,
    start_count: u32,
    completed: Vec<Json>,
    pub phase: String,
    phase_tick: u64,
    ticks: u64,
    attempts: u32,
    total_attempts: u32,
    auto_table: bool,
    close_after: bool,
    opening: Option<StationJob>,
    owned_table: Option<BlockPos>,
    cleanup: Option<StationJob>,
    pub failure: Option<String>,
    pub events: Vec<(String, Json)>,
}

impl CraftJob {
    pub fn start(s: &Snapshot, world: &dyn BlockView, a: &Json) -> Result<Self, (String, String)> {
        let mut queue = Vec::new();
        if let Some(items) = a.get("items") {
            let items = items.as_array().ok_or(("invalid_arguments".to_string(), "items must be an array".to_string()))?;
            if items.is_empty() || items.len() > 32 {
                return Err(("invalid_arguments".into(), "items must contain 1 through 32 entries".into()));
            }
            for (i, it) in items.iter().enumerate() {
                let id = it.s("item").ok_or(("invalid_arguments".to_string(), format!("items[{i}] needs item")))?;
                queue.push((normalize(id), it.i("count").unwrap_or(1).clamp(1, 256) as u32));
            }
        } else if let Some(id) = a.s("item") {
            queue.push((normalize(id), a.i("count").unwrap_or(1).clamp(1, 256) as u32));
        } else {
            return Err(("invalid_arguments".into(), "Provide either item/count or a non-empty items array".into()));
        }
        if s.recipes.is_empty() {
            return Err(("recipes_unavailable".into(), "The game has not supplied its crafting recipes yet".into()));
        }
        for (item, _) in &queue {
            if !s.recipes.iter().any(|r| normalize(&r.result) == *item) {
                return Err(("recipe_not_known".into(), format!("No crafting recipe makes {item}")));
            }
        }
        // A planned ingredient budget applies to exactly one recipe.
        // Never substitute another source after the player inventory changes.
        let pinned_recipe = if let Some(id) = a.s("recipeId") {
            if queue.len() != 1 {
                return Err(("invalid_arguments".into(), "recipeId requires a single item".into()));
            }
            let selected = s.recipes.iter().find(|r| r.id == id && normalize(&r.result) == queue[0].0)
                .ok_or_else(|| ("recipe_not_known".to_owned(), format!("No matching recipe {id}")))?;
            if selected.ingredients.is_empty() || !can_craft(selected, &available(s)) {
                return Err(("missing_ingredients".into(), format!("Missing ingredients for {id}")));
            }
            Some(selected.clone())
        } else {
            None
        };
        let auto_table = a.b("autoCraftingTable").unwrap_or(true);
        let needs_table = pinned_recipe.as_ref().map_or_else(
            || queue.iter().any(|(it, _)| find_recipe(s, it).is_some_and(|r| !r.fits_2x2())),
            |r| !r.fits_2x2(),
        );
        if needs_table && auto_table && interact::nearest_block(s, world, "minecraft:crafting_table", 5).is_none() && s.count("minecraft:crafting_table") == 0 && !s.menu.as_ref().is_some_and(|m| m.kind == "minecraft:crafting") {
            return Err(("missing_table_supplies".into(), "A crafting table is needed: none is within 5 blocks and none is carried".into()));
        }
        let first = queue[0].0.clone();
        let mut j = CraftJob {
            pinned_recipe,
            queue,
            index: 0,
            start_count: s.count(&first),
            completed: Vec::new(),
            phase: "preparing_item".into(),
            phase_tick: 0,
            ticks: 0,
            attempts: 0,
            total_attempts: 0,
            auto_table,
            close_after: a.b("closeAfter").unwrap_or(true),
            opening: None,
            owned_table: None,
            cleanup: None,
            failure: None,
            events: Vec::new(),
        };
        let items: Vec<Json> = j.queue.iter().map(|(i, c)| Json::obj().with("item", i.as_str()).with("count", *c)).collect();
        j.events.push(("crafting_started".into(), Json::obj().with("items", items)));
        Ok(j)
    }

    fn enter(&mut self, phase: &str) {
        self.phase = phase.to_string();
        self.phase_tick = self.ticks;
    }

    fn since(&self) -> u64 {
        self.ticks - self.phase_tick
    }

    pub fn status(&self, s: &Snapshot) -> Json {
        let current = self.queue.get(self.index);
        Json::obj()
            .with("active", self.failure.is_none() && self.phase != "completed")
            .with("phase", self.phase.as_str())
            .with("current", current.map(|(i, c)| Json::obj().with("index", self.index).with("item", i.as_str()).with("count", *c).with("gained", s.count(i).saturating_sub(self.start_count))))
            .with("ticks", self.ticks)
            .with("requested", self.queue.iter().map(|(i, c)| Json::obj().with("item", i.as_str()).with("count", *c)).collect::<Vec<_>>())
            .with("completed", self.completed.clone())
            .with("ownedTable", self.owned_table.map(|p| p.short()))
            .with("failure", self.failure.clone())
    }

    fn done(&mut self, s: &Snapshot, ledger: &Ledger, cleanup: Option<&Json>) -> Step {
        let ok = self.failure.is_none();
        let cleaned = cleanup.is_none_or(result_ok);
        self.phase = match (ok, cleanup.is_some(), cleaned) {
            (true, false, _) => "completed",
            (true, true, true) => "completed",
            (true, true, false) => "completed_cleanup_incomplete",
            (false, false, _) => "failed",
            (false, true, true) => "failed_cleaned_up",
            (false, true, false) => "failed_cleanup_incomplete",
        }
        .into();
        let mut st = self.status(s).with("active", false).with("cleanupComplete", cleaned);
        if let Some(c) = cleanup {
            st.set("cleanup", c.clone());
        }
        st.set("ownedStations", ledger.to_json());
        self.events.push((if ok { "crafting_completed" } else { "crafting_failed" }.into(), st.clone()));
        Step::Done(ok, st)
    }

    /// Finish (or fail) through cleanup of a table this job placed.
    fn wrap_up(&mut self, s: &Snapshot, ledger: &Ledger, failure: Option<&str>) -> Step {
        if let Some(f) = failure {
            self.failure = Some(f.to_string());
        }
        if let Some(t) = self.owned_table.take() {
            self.phase = if self.failure.is_none() { "cleaning_up_table" } else { "failed_cleaning_up_table" }.into();
            self.cleanup = Some(StationJob::cleanup_owned(s, t, "minecraft:crafting_table"));
            return Step::Wait;
        }
        if self.close_after && s.menu.is_some() {
            let step = self.done(s, ledger, None);
            return match step {
                Step::Done(ok, r) => {
                    // The close rides on the final tick's controls (the brain applies them).
                    let _ = ok;
                    Step::Done(self.failure.is_none(), r.with("closedScreen", true))
                }
                other => other,
            };
        }
        self.done(s, ledger, None)
    }

    pub fn cancel(&mut self, s: &Snapshot, ledger: &Ledger, reason: &str) -> Json {
        self.failure = Some(reason.to_string());
        match self.done(s, ledger, None) {
            Step::Done(_, r) => r,
            _ => Json::Null,
        }
    }

    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        if let Some(c) = &mut self.cleanup {
            return match c.tick(s, world, ledger) {
                Step::Done(_, r) => {
                    self.cleanup = None;
                    self.done(s, ledger, Some(&r))
                }
                other => other,
            };
        }
        if s.dead || s.health <= 0.0 {
            self.failure = Some("local_player_dead".into());
            return self.done(s, ledger, None);
        }
        self.ticks += 1;
        if self.ticks > 2200 {
            return self.wrap_up(s, ledger, Some("crafting_timeout"));
        }
        if self.opening.is_some() {
            return self.ensure_table(s, world, ledger);
        }
        let (item, want) = self.queue[self.index].clone();
        let gained = s.count(&item).saturating_sub(self.start_count);
        if gained >= want {
            self.completed.push(Json::obj().with("index", self.index).with("item", item.as_str()).with("requestedGain", want).with("verifiedGain", gained).with("attempts", self.attempts));
            self.index += 1;
            if self.index >= self.queue.len() {
                return self.wrap_up(s, ledger, None);
            }
            self.start_count = s.count(&self.queue[self.index].0);
            self.attempts = 0;
            self.enter("preparing_item");
            return Step::Wait;
        }
        let selected = match &self.pinned_recipe {
            Some(pin) => s.recipes.iter().find(|r| *r == pin),
            None => find_recipe(s, &item),
        };
        let Some(recipe) = selected.cloned() else {
            return self.wrap_up(s, ledger, Some(&format!("recipe_not_known: {item}")));
        };
        let menu = s.menu.clone();
        let in_table = menu.as_ref().is_some_and(|m| m.kind == "minecraft:crafting");
        if !recipe.fits_2x2() && !in_table {
            if !self.auto_table {
                return self.wrap_up(s, ledger, Some(&format!("crafting_table_required: {item}")));
            }
            return self.ensure_table(s, world, ledger);
        }
        let Some(menu) = menu else {
            if self.phase == "opening_inventory" && self.since() > 40 {
                return self.wrap_up(s, ledger, Some("crafting_menu_unavailable"));
            }
            if self.phase != "opening_inventory" {
                self.enter("opening_inventory");
                return Step::Run(Controls { actions: vec![Action::OpenInventory], active: true, ..Controls::idle() });
            }
            return Step::Wait;
        };
        if !menu.is_crafting() {
            self.enter("closing_unrelated_container");
            return Step::Run(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
        }
        if self.pinned_recipe.is_some() {
            let cells = if in_table { 9 } else { 4 };
            let placing = matches!(self.phase.as_str(), "awaiting_recipe_result" | "placing_ingredients" | "awaiting_collection");
            // An existing preview may have the same output but consume
            // different ingredients. Never shift-click a prefilled grid.
            if !placing && (menu.carried.is_some() || (0..=cells).any(|i| menu.slot(i).is_some())) {
                return self.wrap_up(s, ledger, Some("crafting_grid_occupied"));
            }
            if menu.slot(0).is_some_and(|r| normalize(&r.id) == item && r.count != recipe.result_count) {
                return self.wrap_up(s, ledger, Some("unexpected_recipe_count"));
            }
        }
        if let Some(e) = s.action_errors.iter().find(|e| e.starts_with("place_recipe")) {
            if self.phase == "awaiting_recipe_result"
                && *e == format!("place_recipe: {} is absent from the recipe book", recipe.id)
                && let Some(inventory) = manual_recipe(&menu, &recipe)
            {
                self.enter("placing_ingredients");
                return Step::Run(Controls { inventory, active: true, ..Controls::idle() });
            }
            return self.wrap_up(s, ledger, Some(&format!("recipe_not_in_book: {e}")));
        }
        if self.phase == "placing_ingredients" {
            if let Some(e) = s.action_errors.iter().find(|e| e.starts_with("inventory:")) {
                return self.wrap_up(s, ledger, Some(e));
            }
            // The adapter drains one click per tick. Intermediate patterns can have
            // their own outputs, and surplus ingredients must return to the source.
            if menu.carried.is_some() || !menu.slot(0).is_some_and(|r| normalize(&r.id) == item) {
                if self.since() > 80 {
                    return self.wrap_up(s, ledger, Some(&format!("manual_crafting_timeout: {item}")));
                }
                return Step::Wait;
            }
        }
        if let Some(result) = menu.slot(0).filter(|r| normalize(&r.id) == item) {
            if !can_accept(s, result) {
                return self.wrap_up(s, ledger, Some("inventory_full_cannot_collect_crafting_result"));
            }
            if self.phase != "awaiting_collection" || self.since() >= 6 {
                self.enter("awaiting_collection");
                return Step::Run(Controls { inventory: vec![InvOp::QuickMoveMenu { slot: 0 }], active: true, ..Controls::idle() });
            }
            return Step::Wait;
        }
        if (self.phase == "awaiting_collection" || self.phase == "awaiting_recipe_result") && self.since() < 10 {
            // A pinned recipe fixes the output per request. Only advance
            // early on an exact receipt and a fully cleared crafting grid.
            let collected = self.phase == "awaiting_collection" && self.pinned_recipe.is_some()
                && gained > 0 && self.attempts.checked_mul(recipe.result_count) == Some(gained)
                && menu.carried.is_none() && menu.container == (if in_table { 10 } else { 9 })
                && menu.slots.get(..menu.container + 36).is_some()
                && menu.slots[..if in_table { 10 } else { 5 }].iter().all(Option::is_none);
            if !collected { return Step::Wait; }
        }
        if !can_craft(&recipe, &available(s)) {
            return self.wrap_up(s, ledger, Some(&format!("missing_ingredients: {item}")));
        }
        self.attempts += 1;
        self.total_attempts += 1;
        if self.attempts > 256 || self.total_attempts > 1024 {
            return self.wrap_up(s, ledger, Some("craft_attempt_limit"));
        }
        self.enter("awaiting_recipe_result");
        Step::Run(Controls { actions: vec![Action::PlaceRecipe { recipe: recipe.id.clone(), all: false }], active: true, ..Controls::idle() })
    }

    fn ensure_table(&mut self, s: &Snapshot, world: &dyn BlockView, ledger: &mut Ledger) -> Step {
        let job = self.opening.get_or_insert_with(|| {
            let mut job = StationJob::base(Operation::Open, s, TABLE);
            if let Some(pos) = self.owned_table {
                job.pos = Some(pos);
                job.placed = true;
                job.placed_here = true;
                job.starting_station_count = s.count(TABLE) + 1;
                job.enter("opening");
            }
            job
        });
        let recovering = matches!(job.phase.as_str(), "breaking" | "pickup");
        let step = job.tick(s, world, ledger);
        self.phase = format!("table_{}", job.phase);
        self.owned_table = job.pos.filter(|&p| job.placed_here && ledger.owns(&s.dimension, p));
        match step {
            Step::Done(ok, result) => {
                self.opening = None;
                if !ok {
                    self.failure = Some(result.s("failure").unwrap_or("table_open_rejected").into());
                    if recovering {
                        return self.done(s, ledger, Some(&result));
                    }
                    return self.wrap_up(s, ledger, None);
                }
                self.enter("preparing_item");
                Step::Wait
            }
            other => other,
        }
    }
}

// ------------------------------------------------------------------ the lane

mod split;
mod overlap;
pub(crate) use overlap::iron_overlap;
pub(crate) use split::{split_boards, split_loads, split_sites};

// A private table pickup can end on one of the planned furnace cells.
// Never navigate or excavate to recover an optional speedup. Recheck the
// exact one-cell aisle and both prospective placements on every input.
pub(crate) fn split_return_step(s: &Snapshot, w: &dyn BlockView, origin: BlockPos) -> Option<Controls> {
    let f = s.feet();
    // A second station is only crafted for five or more ingots.
    // The mission also replans from the proposed centre before moving.
    let ore = s.count("raw_iron").min(8);
    if f.y != origin.y || f.dist_sqr(origin) > 1 || !s.pos.is_finite() || !s.vel.is_finite()
        || (s.pos.y - origin.y as f64).abs() > 0.02 || s.vel.horizontal_length() > 0.35
        || s.count("furnace") < 2 || ore < 5
        || ![f,origin].into_iter().all(|p| dry_stance(w, p)
            && w.block(p.down()).is_some_and(|b| !b.dangerous && !b.unsafe_floor))
        || s.entities.iter().any(|e| e.alive && !e.kind.ends_with("item")
            && e.pos.distance_sqr(origin.bottom_center()) < 1.0)
        || !s.inventory.iter().take(36).flatten().any(|it| it.id.ends_with("_planks")
            && it.count >= split_boards(ore) && burn_ticks(&it.id) == Some(300))
    { return None; }
    let mut centered = s.clone();
    centered.pos = origin.bottom_center();
    let sites = split_sites(&centered, w)?;
    if f != origin && !sites.contains(&f) { return None; }
    if centered.pos.sub(s.pos).horizontal_length() <= 0.22 {
        return (s.vel.horizontal_length() > 0.06).then(Controls::idle);
    }
    let mut c = interact::walk_to(s, centered.pos);
    c.forward = 1.;
    c.sneak = f == origin;
    Some(c)
}

pub enum Work {
    Split(Box<split::Pair>),
    Craft(CraftJob),
    Station(StationJob),
}

/// The brain's station/crafting lane: the owned-station ledger and at most one job.
#[derive(Default)]
pub struct Workshop {
    interrupted: Option<Interrupted>,
    pub(crate) smelt_after: u64,
    pub ledger: Ledger,
    pub active: Option<(String, Work)>,
    /// The last station a job used, for `station.leave`.
    pub last_station: Option<(BlockPos, String)>,
    work_dimension: String,
    work_health: f32,
    incoming_mob: Option<i32>,
    closing_menu: Option<String>,
    close_attempts: u8,
}

/// One tick's outcome for the brain.
pub struct Outcome {
    pub controls: Option<Controls>,
    pub events: Vec<(String, Json)>,
    /// (job id, completed, result)
    pub finished: Option<(String, bool, Json)>,
}

impl Workshop {
    pub fn handles(tool: &str) -> bool {
        TOOLS.contains(&tool)
    }

    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    // Called before mission escape, including while retreat owns input.
    // The adapter observes block updates only within five cells of the player.
    pub(crate) fn observe_interruption(&mut self, s: &Snapshot, world: &dyn BlockView) {
        if s.damage_taken > 0. || s.hurt_time > 0 {
            self.smelt_after = s.millis.saturating_add(6000);
        }
        let Some(r) = self.interrupted.as_mut() else { return; };
        if !(r.tick..=r.tick.saturating_add(1)).contains(&s.tick) || s.tick > r.expires
            || self.work_dimension != s.dimension || !Interrupted::solo(s)
            || s.feet().dist_sqr(r.pos) > 25 || !block_is(world,r.pos,"furnace")
            || s.block_updates.iter().any(|(p,id)| *p == r.pos && normalize(id.split('[').next().unwrap_or(""))!="minecraft:furnace")
            || !self.ledger.owns_station(&s.dimension,r.pos,"furnace") {
            self.interrupted = None;
        } else { r.tick = s.tick; }
    }

    pub(crate) fn interrupted_job(&self, job: &str) -> bool {
        self.interrupted.as_ref().is_some_and(|r|r.job == job)
    }

    pub(crate) fn recoverable(&self, job: &str, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.interrupted.as_ref().is_some_and(|r| r.job == job && r.tick == s.tick && s.tick <= r.expires
            && !r.danger(s) && s.on_ground && s.health >= 10. && s.food > 10 && !s.screen_open
            && !s.sneaking && !s.using_item && s.menu.is_none() && s.damage_taken <= 0. && s.hurt_time == 0
            && self.last_station.as_ref().is_some_and(|(p,id)| *p == r.pos && id=="minecraft:furnace")
            && self.ledger.owns_station(&s.dimension,r.pos,"furnace") && block_is(w,r.pos,"furnace")
            && pickup_path(w,s.feet(),r.pos,true) && interact::reachable(s,r.pos)
            && crate::clear_area::visible_target(w,s.eye(),r.pos)
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 4
            && s.inventory.iter().take(36).flatten().any(|i| i.id.ends_with("_pickaxe")
                && i.durability_left().is_none_or(|d| d>1)))
    }

    /// Build a job for `tool`; the brain has already reserved `job_id` in its job table.
    pub fn start(&mut self, job_id: &str, tool: &str, args: &Json, s: &Snapshot, world: &dyn BlockView) -> Result<(), (String, String)> {
        if self.active.is_some() {
            return Err(("station_busy".into(), "Wait for or cancel the active station operation".into()));
        }
        let work = match tool {
            "crafting.craft" => Work::Craft(CraftJob::start(s, world, args)?),
            "furnace.smelt" => {
                let job = StationJob::smelt(s, args)?;
                match split::Pair::start(s, world, args, &job) {
                    Some(pair) => Work::Split(Box::new(pair)),
                    None => Work::Station(job),
                }
            }
            "station.open" => Work::Station(StationJob::open(s, args)?),
            "station.leave" => {
                let mut st = StationJob::leave(s, args, &self.ledger, self.last_station.clone())?;
                if let Some(job) = args.s("recoverInterrupted") {
                    if !self.recoverable(job,s,world) || !st.extract || !st.break_owned {
                        return Err(("unsafe_recovery".into(), "Interrupted furnace no longer verified".into()));
                    }
                    st.salvage = self.interrupted.take();
                }
                Work::Station(st)
            }
            _ => return Err(("unsupported_job".into(), tool.to_string())),
        };
        self.interrupted = None;
        self.incoming_mob = None;
        self.work_dimension.clone_from(&s.dimension);
        self.work_health = s.health;
        self.closing_menu = None;
        self.close_attempts = 0;
        self.active = Some((job_id.to_string(), work));
        Ok(())
    }

    pub fn status(&self, s: &Snapshot) -> Json {
        match &self.active {
            None => Json::obj().with("active", false).with("ownedStations", self.ledger.to_json()),
            Some((id, Work::Split(pair))) => pair.status(s, &self.ledger).with("job", id.as_str()),
            Some((id, Work::Craft(c))) => c.status(s).with("job", id.as_str()),
            Some((id, Work::Station(st))) => st.status(s, &self.ledger).with("job", id.as_str()),
        }
    }

    pub fn cancel(&mut self, s: &Snapshot, reason: &str) -> Option<(String, Json)> {
        let (id, work) = self.active.take()?;
        let r = match work {
            Work::Split(pair) => pair.failure(s, &self.ledger, reason),
            Work::Craft(mut c) => c.cancel(s, &self.ledger, reason),
            Work::Station(mut st) => st.cancel(s, &self.ledger, reason),
        };
        Some((id, r))
    }

    // Observe before combat arbitration. A live menu masks movement, and
    // an attack which wins arbitration first can leave that menu open.
    pub(crate) fn observe_threat(&mut self, s: &Snapshot, world: &dyn BlockView) {
        if self.active.is_some() && s.in_world && !s.dead && s.dimension == self.work_dimension
            && !self.emergency(s)
        {
            self.incoming_mob = crate::combat::incoming(s, world);
        }
    }

    // The client can report a health drop with no attacker, damage event
    // or hostile entity while a menu is open. Check the previous work
    // observation, not just the initial health (the player may regenerate).
    pub(crate) fn emergency(&self, s: &Snapshot) -> bool {
        self.active.is_some() && (self.closing_menu.is_some() || self.incoming_mob.is_some()
            || matches!(&self.active, Some((_,Work::Station(st))) if st.salvage.as_ref().is_some_and(|r| r.danger(s)))
            || s.in_world && !s.dead && s.health > 0. && s.dimension == self.work_dimension
                && (s.health < self.work_health - 0.01 || s.damage_taken > 0. || s.hurt_time > 0))
    }

    fn interrupt_damage(&mut self, s: &Snapshot) -> Outcome {
        let mut out = Outcome { controls: None, events: Vec::new(), finished: None };
        let same_world = s.in_world && !s.dead && s.health > 0. && self.work_dimension == s.dimension;
        let (id, work) = self.active.as_ref().unwrap();
        if self.close_attempts == 0 && same_world && let Work::Station(st) = work {
            self.interrupted = Interrupted::capture(id,st,s,&self.ledger);
        }
        let managed = s.menu.as_ref().filter(|m| same_world && match &self.closing_menu {
            Some(kind) => *kind == m.kind,
            None => match work {
                Work::Craft(_) => m.is_crafting(),
                Work::Split(pair) => m.kind == "minecraft:furnace"
                    || pair.active().staging_until > 0 && m.kind == "inventory",
                Work::Station(st) => m.kind == st.station
                    || st.station == TABLE && m.kind == "minecraft:crafting"
                    || st.staging_until > 0 && m.kind == "inventory"
                    || st.op == Operation::Leave && m.is_furnace(),
            }
        });
        if let Some(menu) = managed && self.close_attempts < 3 {
            self.closing_menu.get_or_insert_with(|| menu.kind.clone());
            self.close_attempts += 1;
            // CloseScreen flushes outstanding adapter clicks immediately.
            // Do not queue an inventory close behind an in-flight transfer,
            // clear the crafting cursor ourselves, or extract a burning furnace.
            out.controls = Some(Controls {
                actions: vec![Action::CloseScreen], active: true, ..Controls::idle()
            });
            return out;
        }
        // Bypass normal cleanup, which would reopen the station and keep the
        // player busy. Retain ownership for subsequent verified recovery.
        let reason = if self.incoming_mob.is_some() {
            "workshop_interrupted_by_threat"
        } else {
            "workshop_interrupted_by_damage"
        };
        let (id, mut result) = self.cancel(s, reason).unwrap();
        if let Some(id) = self.incoming_mob.take() { result.set("threatId", id); }
        result.set("cleanupComplete", false);
        result.set("closeAttempts", self.close_attempts as u32);
        result.set("closedScreen", self.close_attempts > 0 && same_world && !s.screen_open && s.menu.is_none());
        out.events.push(("workshop_interrupted".into(), result.clone()));
        out.finished = Some((id, false, result));
        out
    }

    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Outcome {
        // A replacement at the same coordinates is not our station, even
        // when both updates arrive in one snapshot. Ignore state changes
        // such as furnace lighting that keep the same block type.
        if !self.ledger.owned.is_empty() {
            for (pos, state) in &s.block_updates {
                let key = Ledger::key(&s.dimension, *pos);
                if self.ledger.owned.get(&key).is_some_and(|id| *id != normalize(state.split('[').next().unwrap_or(""))) {
                    self.ledger.owned.remove(&key);
                }
            }
        }
        if self.emergency(s) {
            self.observe_interruption(s,world);
            return self.interrupt_damage(s);
        }
        self.work_health = s.health;
        let mut out = Outcome { controls: None, events: Vec::new(), finished: None };
        let Some((id, work)) = &mut self.active else { return out };
        let step = match work {
            Work::Split(pair) => {
                let step = pair.tick(s, world, &mut self.ledger);
                if let Some(p) = pair.active().pos {
                    self.last_station = Some((p, pair.active().station.clone()));
                }
                if let Step::Done(ok, result) = &step {
                    out.events.push((if *ok { "furnace_completed" } else { "furnace_failed" }.into(), result.clone()));
                    if result.b("cleanupComplete") == Some(true) { self.last_station = None; }
                }
                step
            }
            Work::Craft(c) => {
                let st = c.tick(s, world, &mut self.ledger);
                out.events.append(&mut c.events);
                if let Some(t) = c.owned_table {
                    self.last_station = Some((t, "minecraft:crafting_table".into()));
                }
                st
            }
            Work::Station(st) => {
                let step = st.tick(s, world, &mut self.ledger);
                out.events.append(&mut st.events);
                if let Some(p) = st.pos {
                    self.last_station = Some((p, st.station.clone()));
                }
                step
            }
        };
        match step {
            Step::Run(c) => out.controls = Some(c),
            Step::Wait => {}
            Step::Done(ok, r) => {
                if r.b("closedScreen") == Some(true) {
                    out.controls = Some(Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
                }
                if matches!(work, Work::Station(st) if st.op == Operation::Leave && ok) {
                    self.last_station = None;
                }
                out.finished = Some((id.clone(), ok, r));
                self.active = None;
            }
        }
        out
    }
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Crosshair;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Screen {
        Inventory,
        Table,
        Furnace(BlockPos),
    }

    /// Sim plus vanilla-like menus: a 2x2/3x3 grid with recipe-book placement, furnaces that
    /// burn and smelt, station placement/opening by `key.use`, and instant pickup of broken
    /// stations. Every block change is reported as a server block update.
    pub(crate) struct Bench {
        pub(crate) sim: Sim,
        screen: Option<Screen>,
        grid: Vec<Option<Item>>,
        placed: Option<RecipeInfo>,
        furnaces: HashMap<BlockPos, ([Option<Item>; 3], u32, u32)>,
        stations: Vec<BlockPos>,
        updates: Vec<(BlockPos, String)>,
        pub(crate) recipes: Arc<Vec<RecipeInfo>>,
        errors: Vec<String>,
        opened: u32,
    }

    fn recipe(id: &str, result: &str, n: u32, ing: &[&str], w: u8, h: u8) -> RecipeInfo {
        RecipeInfo { id: id.into(), result: result.into(), result_count: n, ingredients: ing.iter().map(|i| vec![i.to_string()]).collect(), width: w, height: h }
    }

    fn recipes() -> Vec<RecipeInfo> {
        let p = "minecraft:oak_planks";
        vec![
            recipe("minecraft:oak_planks", p, 4, &["minecraft:oak_log"], 0, 0),
            recipe("minecraft:stick", "minecraft:stick", 4, &[p, p], 1, 2),
            recipe("minecraft:crafting_table", "minecraft:crafting_table", 1, &[p, p, p, p], 2, 2),
            recipe("minecraft:wooden_pickaxe", "minecraft:wooden_pickaxe", 1, &[p, p, p, "minecraft:stick", "minecraft:stick"], 3, 3),
        ]
    }

    fn inv_index(container: usize, slot: usize) -> usize {
        let k = slot - container;
        if k < 27 { 9 + k } else { k - 27 }
    }

    impl Bench {
        pub(crate) fn new() -> Self {
            Bench {
                sim: Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5)),
                screen: None,
                grid: vec![None; 9],
                placed: None,
                furnaces: HashMap::new(),
                stations: Vec::new(),
                updates: Vec::new(),
                recipes: Arc::new(recipes()),
                errors: Vec::new(),
                opened: 0,
            }
        }

        fn container(&self) -> usize {
            match self.screen {
                Some(Screen::Inventory) => 9,
                Some(Screen::Table) => 10,
                Some(Screen::Furnace(_)) => 3,
                None => 0,
            }
        }

        fn result(&self) -> Option<Item> {
            let r = self.placed.as_ref()?;
            self.grid.iter().any(|g| g.is_some()).then(|| Item::new(&r.result, r.result_count))
        }

        fn menu(&self) -> Option<MenuView> {
            let screen = self.screen?;
            let mut slots: Vec<Option<Item>> = match screen {
                Screen::Inventory => {
                    let mut v = vec![self.result()];
                    v.extend(self.grid[..4].iter().cloned());
                    v.extend([None, None, None, None]);
                    v
                }
                Screen::Table => {
                    let mut v = vec![self.result()];
                    v.extend(self.grid.iter().cloned());
                    v
                }
                Screen::Furnace(p) => self.furnaces[&p].0.to_vec(),
            };
            slots.extend(self.sim.inventory[9..36].iter().cloned());
            slots.extend(self.sim.inventory[0..9].iter().cloned());
            let kind = match screen {
                Screen::Inventory => "inventory",
                Screen::Table => "minecraft:crafting",
                Screen::Furnace(_) => "minecraft:furnace",
            };
            Some(MenuView { kind: kind.into(), slots, container: self.container(), carried: None })
        }

        pub(crate) fn snapshot(&mut self) -> Snapshot {
            let mut s = self.sim.snapshot();
            s.menu = self.menu();
            s.screen_open = s.menu.is_some();
            s.recipes = self.recipes.clone();
            s.block_updates = std::mem::take(&mut self.updates);
            s.action_errors = std::mem::take(&mut self.errors);
            s
        }

        pub(crate) fn add(&mut self, mut item: Item) {
            for slot in self.sim.inventory.iter_mut().take(36) {
                if let Some(it) = slot {
                    if it.id == item.id && it.count < 64 {
                        let n = (64 - it.count).min(item.count);
                        it.count += n;
                        item.count -= n;
                    }
                }
                if item.count == 0 {
                    return;
                }
            }
            if let Some(i) = (0..36).find(|i| self.sim.inventory[*i].is_none()) {
                self.sim.inventory[i] = Some(item);
            }
        }

        pub(crate) fn take_one(&mut self, id: &str) -> bool {
            for slot in self.sim.inventory.iter_mut().take(36) {
                if let Some(it) = slot.as_mut().filter(|it| it.id == id) {
                    it.count -= 1;
                    if it.count == 0 {
                        *slot = None;
                    }
                    return true;
                }
            }
            false
        }

        pub(crate) fn set_block(&mut self, p: BlockPos, state: &str) {
            if self.sim.world.state(p) != state {
                self.sim.world.set(p, state);
                self.updates.push((p, state.to_string()));
            }
        }

        fn close(&mut self) {
            if matches!(self.screen, Some(Screen::Inventory | Screen::Table)) {
                for g in std::mem::replace(&mut self.grid, vec![None; 9]).into_iter().flatten() {
                    self.add(g);
                }
                self.placed = None;
            }
            self.screen = None;
        }

        fn quick_move(&mut self, slot: usize) {
            let container = self.container();
            match self.screen {
                Some(Screen::Inventory | Screen::Table) if slot == 0 => {
                    if let Some(r) = self.result() {
                        self.add(r);
                        for g in self.grid.iter_mut() {
                            if let Some(it) = g {
                                it.count -= 1;
                                if it.count == 0 {
                                    *g = None;
                                }
                            }
                        }
                        if self.grid.iter().all(|g| g.is_none()) {
                            self.placed = None;
                        }
                    }
                }
                Some(Screen::Inventory | Screen::Table) if slot < container => {
                    if let Some(it) = self.grid[slot - 1].take() {
                        self.add(it);
                    }
                }
                Some(Screen::Furnace(p)) if slot < 3 => {
                    if let Some(it) = self.furnaces.get_mut(&p).unwrap().0[slot].take() {
                        self.add(it);
                    }
                }
                Some(Screen::Furnace(p)) => {
                    let idx = inv_index(container, slot);
                    let Some(it) = self.sim.inventory[idx].clone() else { return };
                    let target = if it.id.starts_with("minecraft:raw_") || matches!(it.short(),"kelp"|"porkchop"|"beef"|"chicken") { 0 } else if burn_ticks(&it.id).is_some() { 1 } else { return };
                    let f = self.furnaces.get_mut(&p).unwrap();
                    match &mut f.0[target] {
                        None => f.0[target] = Some(it),
                        Some(x) if x.id == it.id => x.count += it.count,
                        Some(_) => return,
                    }
                    self.sim.inventory[idx] = None;
                }
                _ => {}
            }
        }

        fn place_recipe(&mut self, id: &str) {
            let Some(r) = self.recipes.iter().find(|r| r.id == id).cloned() else {
                self.errors.push(format!("place_recipe: unknown {id}"));
                return;
            };
            match self.screen {
                Some(Screen::Inventory) if !r.fits_2x2() => return self.errors.push("place_recipe: too big".into()),
                Some(Screen::Inventory | Screen::Table) => {}
                _ => return self.errors.push("place_recipe: no crafting screen".into()),
            }
            if self.grid.iter().any(|g| g.is_some()) {
                return; // vanilla clears the grid first; the job never asks with a full grid
            }
            let mut have: BTreeMap<String, u32> = BTreeMap::new();
            for it in self.sim.inventory.iter().take(36).flatten() {
                *have.entry(it.id.clone()).or_insert(0) += it.count;
            }
            if !can_craft(&r, &have) {
                return; // ghost recipe only
            }
            for (i, opts) in r.ingredients.iter().enumerate() {
                let id = opts[0].clone();
                assert!(self.take_one(&id));
                self.grid[i] = Some(Item::new(&id, 1));
            }
            self.placed = Some(r);
        }

        fn use_click(&mut self) {
            let Some(Crosshair::Block { pos, face }) = self.sim.crosshair() else { return };
            let held = self.sim.inventory[self.sim.selected as usize].clone();
            let station = held.as_ref().filter(|h| STATIONS.contains(&h.id.as_str())).map(|h| h.id.clone());
            let target_id = normalize(&self.sim.world.state(pos).split('[').next().unwrap().to_string());
            if target_id == "minecraft:crafting_table" {
                self.screen = Some(Screen::Table);
                self.opened += 1;
            } else if target_id == "minecraft:furnace" {
                self.furnaces.entry(pos).or_insert(([None, None, None], 0, 0));
                self.screen = Some(Screen::Furnace(pos));
                self.opened += 1;
            } else if let Some(st) = station {
                let at = pos.offset(face[0], face[1], face[2]);
                let state = if st == "minecraft:furnace" { "minecraft:furnace[facing=north,lit=false]".to_string() } else { st.clone() };
                self.set_block(at, &state);
                self.stations.push(at);
                self.take_one(&st);
            }
        }

        pub(crate) fn step(&mut self, c: &Controls) {
            for a in &c.actions {
                match a {
                    Action::OpenInventory => {
                        if self.screen.is_none() {
                            self.screen = Some(Screen::Inventory);
                        }
                    }
                    Action::CloseScreen => self.close(),
                    Action::PlaceRecipe { recipe, .. } => self.place_recipe(recipe),
                }
            }
            let mut cursor: Option<Item> = None;
            for op in &c.inventory {
                match *op {
                    InvOp::QuickMoveMenu { slot } => self.quick_move(slot),
                    InvOp::ClickMenu { slot, right } if matches!(self.screen, Some(Screen::Furnace(_))) => {
                        if !right && slot >= 3 {
                            std::mem::swap(&mut cursor, &mut self.sim.inventory[inv_index(3, slot)]);
                        } else {
                            assert!(right && slot < 2);
                            let Some(Screen::Furnace(p)) = self.screen else { unreachable!() };
                            let item = cursor.as_mut().unwrap();
                            let dst = self.furnaces.get_mut(&p).unwrap().0[slot]
                                .get_or_insert_with(|| Item::new(&item.id, 0));
                            assert_eq!(dst.id, item.id);
                            dst.count += 1;
                            item.count -= 1;
                            if item.count == 0 { cursor = None; }
                        }
                    }
                    _ => {}
                }
            }
            assert!(cursor.is_none());
            let mut c = c.clone();
            c.inventory.retain(|op| !matches!(op, InvOp::QuickMoveMenu { .. }));
            if self.screen.is_some() {
                c = Controls { inventory: c.inventory, ..Controls::idle() };
            } else if c.use_click {
                self.use_click();
                c.use_click = false;
            }
            self.sim.apply(&c);
            // Broken stations drop and are picked up at once.
            for p in self.stations.clone() {
                if self.sim.world.state(p) == "minecraft:air" {
                    self.updates.push((p, "minecraft:air".into()));
                    let id = if self.furnaces.remove(&p).is_some() { "minecraft:furnace" } else { "minecraft:crafting_table" };
                    self.add(Item::new(id, 1));
                    self.stations.retain(|q| *q != p);
                }
            }
            // Furnaces: 1 fuel item burns its ticks; 200 ticks per item.
            for p in self.furnaces.keys().copied().collect::<Vec<_>>() {
                let f = self.furnaces.get_mut(&p).unwrap();
                let smeltable = f.0[0].is_some() && f.0[2].as_ref().is_none_or(|o| o.count < 64);
                if f.1 == 0 && smeltable {
                    if let Some(fuel) = f.0[1].as_mut() {
                        f.1 = burn_ticks(&fuel.id).unwrap();
                        fuel.count -= 1;
                        if fuel.count == 0 {
                            f.0[1] = None;
                        }
                    }
                }
                if f.1 > 0 {
                    f.1 -= 1;
                    if smeltable {
                        f.2 += 1;
                        if f.2 >= 200 {
                            f.2 = 0;
                            let input = f.0[0].as_mut().unwrap();
                            let out = if input.id == "minecraft:kelp" {
                                "minecraft:dried_kelp".to_owned()
                            } else if matches!(input.short(),"porkchop"|"beef"|"chicken") {
                                format!("minecraft:cooked_{}",input.short())
                            } else {
                                input.id.replace("raw_", "") + "_ingot"
                            };
                            input.count -= 1;
                            if input.count == 0 {
                                f.0[0] = None;
                            }
                            match &mut f.0[2] {
                                Some(o) => o.count += 1,
                                None => f.0[2] = Some(Item::new(&out, 1)),
                            }
                        }
                    }
                }
                let lit = if f.1 > 0 { "true" } else { "false" };
                self.set_block(p, &format!("minecraft:furnace[facing=north,lit={lit}]"));
            }
        }

        fn run(&mut self, ws: &mut Workshop, max: u32) -> (bool, Json) {
            for _ in 0..max {
                let s = self.snapshot();
                let out = ws.tick(&s, &self.sim.world);
                let c = out.controls.unwrap_or_default();
                self.step(&c);
                if let Some((_, ok, r)) = out.finished {
                    return (ok, r);
                }
            }
            panic!("job did not finish: {}", ws.status(&self.snapshot()));
        }
    }

    fn start(b: &mut Bench, ws: &mut Workshop, tool: &str, args: Json) -> Result<(), (String, String)> {
        let s = b.snapshot();
        ws.start("job-1", tool, &args, &s, &b.sim.world)
    }


    #[test]
    fn manual_ranged_layout_places_string_on_one_edge_and_arrows_in_a_column() {
        let mut menu = MenuView {
            kind: "minecraft:crafting".into(), container: 10, slots: vec![None; 46], ..Default::default()
        };
        let stick = "minecraft:stick";
        let string = "minecraft:string";
        let flint = "minecraft:flint";
        let feather = "minecraft:feather";
        for (i, id) in [stick, string, flint, feather].into_iter().enumerate() {
            menu.slots[10 + i] = Some(Item::new(id, 4));
        }
        for (id, inputs, width, cells) in [
            ("minecraft:bow", vec![stick,string,stick,string,stick,string], 3, vec![2,4,8,3,6,9]),
            ("minecraft:bow", vec![string,stick,string,stick,string,stick], 3, vec![2,6,8,1,4,7]),
            ("minecraft:arrow", vec![flint,stick,feather], 1, vec![4,1,7]),
        ] {
            let r = recipe(id, id, 1, &inputs, width, 3);
            let placed = manual_recipe(&menu, &r).unwrap().into_iter().filter_map(|op| match op {
                InvOp::ClickMenu {slot, right:true} => Some(slot),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(placed, cells);
        }
        let bad = recipe("minecraft:bow", "minecraft:bow", 1, &[stick, stick, stick, string, string, string], 3, 3);
        assert!(manual_recipe(&menu, &bad).is_none());
    }

    #[test]
    fn manual_starter_axe_uses_the_correct_head_and_handle_cells() {
        let board = "minecraft:acacia_planks";
        let stick = "minecraft:stick";
        let axe = "minecraft:wooden_axe";
        let mut menu = MenuView { kind: "minecraft:crafting".into(), container: 10,
            slots: vec![None; 46], ..Default::default() };
        menu.slots[10] = Some(Item::new(board, 6));
        menu.slots[11] = Some(Item::new(stick, 4));
        let r = recipe(axe, axe, 1, &[board, board, board, stick, stick], 2, 3);
        let placed = manual_recipe(&menu,&r).unwrap().into_iter().filter_map(|op| match op {
            InvOp::ClickMenu { slot, right: true } => Some(slot),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(placed, [1, 2, 4, 5, 8]);
    }

    #[test]
    fn shears_use_a_diagonal_in_both_crafting_grids() {
        let iron = "minecraft:iron_ingot";
        let shears = "minecraft:shears";
        for (kind, container, diagonal) in [("inventory", 9, 3), ("minecraft:crafting", 10, 4)] {
            let mut menu = MenuView { kind: kind.into(), container, slots: vec![None; 46], ..Default::default() };
            menu.slots[container] = Some(Item::new(iron, 2));
            let mut r = recipe(shears, shears, 1, &[iron, iron], 2, 2);
            let placed = manual_recipe(&menu, &r).unwrap().into_iter().filter_map(|op| match op {
                InvOp::ClickMenu { slot, right: true } => Some(slot),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(placed, [2, diagonal]);
            r.result = "custom:other".into();
            assert!(manual_recipe(&menu, &r).is_none());
        }
    }

    #[test]
    fn manual_bootstrap_places_sparse_recipes_without_touching_blank_cells() {
        let mut menu = MenuView {
            kind: "minecraft:crafting".into(), container: 10, slots: vec![None; 46], ..Default::default()
        };
        let iron = "minecraft:iron_ingot";
        let stick = "minecraft:stick";
        menu.slots[10] = Some(Item::new(iron, 12));
        menu.slots[11] = Some(Item::new(stick, 2));
        for (id, height, cells) in [
            ("minecraft:iron_pickaxe", 3, vec![1, 2, 3, 5, 8]),
            ("minecraft:iron_chestplate", 3, vec![1, 3, 4, 5, 6, 7, 8, 9]),
            ("minecraft:iron_leggings", 3, vec![1, 2, 3, 4, 6, 7, 9]),
            ("minecraft:iron_helmet", 2, vec![1, 2, 3, 4, 6]),
            ("minecraft:iron_boots", 2, vec![1, 3, 4, 6]),
            ("minecraft:golden_boots", 2, vec![1, 3, 4, 6]),
            ("minecraft:bucket", 2, vec![1, 3, 5]),
        ] {
            let mut ingredients = vec![iron; cells.len()];
            if id.ends_with("_pickaxe") {
                ingredients[3..].fill(stick);
            }
            let r = recipe(id, id, 1, &ingredients, 3, height);
            let clicks = manual_recipe(&menu, &r).unwrap();
            let placed = clicks.iter().filter_map(|op| match op {
                InvOp::ClickMenu { slot, right: true } => Some(*slot),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(placed, cells, "{id}");
        }
        let unknown = recipe("custom:unknown", iron, 1, &[iron; 7], 3, 3);
        assert!(manual_recipe(&menu, &unknown).is_none());
    }

    #[test]
    fn fuel_choice_prefers_covering_the_batch_with_least_waste() {
        assert_eq!(fuel_score(1600, 1, 400), 1200);
        assert_eq!(fuel_score(300, 2, 400), 200);
        assert!(fuel_score(100, 1, 400) > 1_000_000);
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:coal", 3);
        b.sim.give(1, "minecraft:oak_planks", 10);
        b.sim.give(2, "minecraft:raw_iron", 2);
        let s = b.snapshot();
        assert_eq!(choose_fuel(&s, "minecraft:raw_iron", 2).as_deref(), Some("minecraft:oak_planks"));
        assert_eq!(choose_fuel(&s, "minecraft:raw_iron", 8).as_deref(), Some("minecraft:coal"));
        assert!(!automatic_fuel("minecraft:oak_planks", "minecraft:oak_planks"));
        assert!(!automatic_fuel("minecraft:lava_bucket", "minecraft:raw_iron"));
    }

    #[test]
    fn automatic_fuel_keeps_handles_without_losing_batch_capacity() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:stick", 2);
        b.sim.give(1, "minecraft:oak_planks", 2);
        b.sim.give(2, "minecraft:warped_planks", 1);
        b.sim.give(3, "minecraft:poplar_planks", 1);
        let fuel = |b: &mut Bench, count| choose_fuel(&b.snapshot(), "minecraft:beef", count).unwrap();
        assert_eq!(fuel(&mut b, 1), "minecraft:poplar_planks");
        b.sim.give(0, "minecraft:stick", 4);
        assert_eq!(fuel(&mut b, 1), "minecraft:stick"); // two spare handles remain
        assert_eq!(fuel(&mut b, 2), "minecraft:oak_planks");
        b.sim.give(0, "minecraft:stick", 10);
        assert_eq!(fuel(&mut b, 3), "minecraft:oak_planks"); // two boards instead of six sticks
        assert_eq!(fuel(&mut b, 4), "minecraft:stick"); // neither stack covers four
        b.sim.inventory[3] = None;
        assert_eq!(choose_fuel(&b.snapshot(), "minecraft:oak_planks", 3).as_deref(), Some("minecraft:stick"));
    }

    #[test]
    fn carried_leaf_litter_saves_handles_without_splitting_a_covered_batch() {
        let mut b = Bench::new();
        b.sim.give(0, "stick", 2);
        b.sim.give(1, "birch_planks", 4);
        b.sim.give(12, "leaf_litter", 11);
        let s = b.snapshot();
        assert_eq!(burn_ticks("minecraft:leaf_litter"), Some(100));
        assert_eq!(choose_fuel(&s,"minecraft:chicken",1).as_deref(),Some("minecraft:leaf_litter"));
        assert_eq!(choose_fuel(&s,"minecraft:raw_iron",3).as_deref(),Some("minecraft:leaf_litter"));
        assert_eq!(choose_fuel(&s,"minecraft:raw_iron",6).as_deref(),Some("minecraft:birch_planks"));
        assert!(!automatic_fuel("minecraft:leaf_litter","minecraft:leaf_litter"));
        b.sim.give(12,"leaf_litter",1);
        b.sim.give(40,"leaf_litter",20);
        assert_eq!(choose_fuel(&b.snapshot(),"minecraft:chicken",1).as_deref(),Some("minecraft:birch_planks"));
    }

    #[test]
    fn private_iron_run_recovers_unused_litter_and_preserves_tools_and_logs() {
        let mut b = Bench::new();
        for (i,(id,n)) in [("furnace",1),("raw_iron",7),("stick",2),("birch_log",2),
            ("stone_pickaxe",1),("leaf_litter",18)].into_iter().enumerate() {
            b.sim.give(i,id,n);
        }
        let args = Json::obj().with("input","raw_iron").with("output","iron_ingot")
            .with("count",7).with("privateFurnace",true).with("cleanupAfter",true);
        let mut ws = Workshop::default();
        start(&mut b,&mut ws,"furnace.smelt",args).unwrap();
        let (ok, r) = b.run(&mut ws,2200);
        assert!(ok,"{r}");
        let s = b.snapshot();
        for (id,n) in [("iron_ingot",7),("furnace",1),("leaf_litter",4),("stick",2),("birch_log",2)] {
            assert_eq!(s.count(id),n,"{id}");
        }
    }

    #[test]
    fn private_smelt_keeps_tool_handles_but_honors_explicit_sticks() {
        for explicit in [false, true] {
            let mut b = Bench::new();
            for (i, (id, n)) in [("furnace", 1), ("raw_iron", 1), ("stick", 2),
                ("oak_planks", 2), ("stone_pickaxe", 1)].into_iter().enumerate() {
                b.sim.give(i, &normalize(id), n);
            }
            let mut args = Json::obj().with("input", "raw_iron").with("output", "iron_ingot")
                .with("count", 1).with("privateFurnace", true).with("cleanupAfter", true);
            if explicit { args.set("fuel", "stick"); }
            let mut ws = Workshop::default();
            start(&mut b, &mut ws, "furnace.smelt", args).unwrap();
            let (ok, r) = b.run(&mut ws, 1200);
            assert!(ok, "{r}");
            let s = b.snapshot();
            assert_eq!(s.count("stick"), if explicit { 0 } else { 2 });
            assert_eq!(s.count("oak_planks"), if explicit { 2 } else { 1 });
            assert_eq!(s.count("iron_ingot"), 1);
            assert_eq!(s.count("furnace"), 1);
        }
    }

    #[test]
    fn boats_need_matching_boards_and_a_table() {
        for (id, board) in [("minecraft:oak_boat","minecraft:oak_planks"),
                            ("minecraft:poplar_boat","minecraft:poplar_planks"),
                            ("minecraft:bamboo_raft","minecraft:bamboo_planks")] {
            let mut m = MenuView { kind: "minecraft:crafting".into(), container: 10,
                slots: vec![None; 46], ..Default::default() };
            let r = recipe(id, id, 1, &[board; 5], 3, 2);
            m.slots[10] = Some(Item::new(board, 4));
            m.slots[11] = Some(Item::new("minecraft:birch_planks", 1));
            assert!(manual_recipe(&m,&r).is_none());
            m.slots[11] = Some(Item::new(board, 1));
            let mut cells = manual_recipe(&m,&r).unwrap().into_iter().filter_map(|op| match op {
                InvOp::ClickMenu { slot, right: true } => Some(slot),
                _ => None,
            }).collect::<Vec<_>>();
            cells.sort();
            assert_eq!(cells, [1,3,4,5,6]);
            m.kind = "inventory".into();
            assert!(manual_recipe(&m,&r).is_none());
        }
    }

    #[test]
    fn poplar_log_tag_crafts_four_planks_in_inventory() {
        // 26.3 poplar_planks takes one #poplar_logs. Leaf color does not
        // change the wood, and the recipe also accepts both stripped forms.
        let inputs = ["minecraft:poplar_log", "minecraft:poplar_wood",
                      "minecraft:stripped_poplar_log", "minecraft:stripped_poplar_wood"];
        let boards = "minecraft:poplar_planks";
        let mut r = recipe(boards, boards, 4, &[], 0, 0);
        r.ingredients.push(inputs.iter().map(|id| id.to_string()).collect());
        let mut m = MenuView { kind: "inventory".into(), container: 9,
            slots: vec![None; 46], ..Default::default() };
        for id in inputs {
            m.slots[9] = Some(Item::new(id, 1));
            assert!(can_craft(&r, &BTreeMap::from([(id.to_string(), 1)])));
            let clicks = manual_recipe(&m, &r).unwrap();
            assert!(matches!(clicks.as_slice(), [
                InvOp::ClickMenu {slot: 9, right: false},
                InvOp::ClickMenu {slot: 1, right: true},
            ]));
        }
        m.slots[9] = Some(Item::new("minecraft:red_poplar_leaves", 1));
        assert!(manual_recipe(&m, &r).is_none());
    }

    #[test]
    fn pinned_board_batch_advances_only_after_a_complete_first_receipt() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_log", 6);
        b.sim.give(1, "minecraft:oak_planks", 1);
        let args = Json::obj().with("item", "oak_planks").with("count", 8)
            .with("recipeId", "minecraft:oak_planks").with("autoCraftingTable", false);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", args.clone()).unwrap();
        let (ok, result) = b.run(&mut ws, 9);
        assert!(ok, "{result}");
        let s = b.snapshot();
        assert_eq!(s.count("oak_planks"), 9);
        assert_eq!(s.count("oak_log"), 4);
        assert!(s.menu.is_none());

        let mut ledger = Ledger::default();
        for mode in ["missing", "partial", "cursor", "grid", "truncated"] {
            let mut job = CraftJob::start(&s, &b.sim.world, &args).unwrap();
            job.attempts = 1;
            job.enter("awaiting_collection");
            let mut pending = s.clone();
            let mut menu = MenuView { kind: "inventory".into(), container: 9,
                slots: vec![None; 46], ..Default::default() };
            match mode {
                "missing" => {}
                "partial" => pending.inventory[1] = Some(Item::new("oak_planks", 11)),
                _ => {
                    pending.inventory[1] = Some(Item::new("oak_planks", 13));
                    let log = Some(Item::new("oak_log", 1));
                    match mode {
                        "cursor" => menu.carried = log,
                        "truncated" => menu.slots.truncate(4),
                        _ => menu.slots[1] = log,
                    }
                }
            }
            pending.menu = Some(menu);
            assert!(matches!(job.tick(&pending, &b.sim.world, &mut ledger), Step::Wait), "{mode}");
        }
    }

    #[test]
    fn crafts_planks_then_sticks_in_the_inventory_grid() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_log", 2);
        let mut ws = Workshop::default();
        let args = Json::parse(r#"{"items":[{"item":"oak_planks","count":8},{"item":"stick","count":4}]}"#).unwrap();
        start(&mut b, &mut ws, "crafting.craft", args).unwrap();
        let (ok, r) = b.run(&mut ws, 400);
        assert!(ok, "{r}");
        let s = b.snapshot();
        assert_eq!(s.count("minecraft:stick"), 4);
        assert_eq!(s.count("minecraft:oak_planks"), 6);
        assert!(s.menu.is_none(), "closeAfter closes the inventory screen");
        assert_eq!(r.get("completed").and_then(|c| c.as_array()).map(|c| c.len()), Some(2));
    }

    #[test]
    fn absent_book_places_native_food_recipes_in_the_right_grid() {
        let mut pie = recipe("minecraft:pumpkin_pie", "minecraft:pumpkin_pie", 1,
            &["minecraft:pumpkin", "minecraft:sugar", "minecraft:egg"], 0, 0);
        pie.ingredients[2] = ["egg", "blue_egg", "brown_egg"].map(normalize).to_vec();
        for (r, inputs, slots) in [
            (pie, vec!["pumpkin", "sugar", "blue_egg"], vec![1, 2, 3]),
            (recipe("minecraft:cookie", "minecraft:cookie", 8,
                &["wheat", "cocoa_beans", "wheat"], 3, 1), vec!["wheat", "cocoa_beans"], vec![1, 3, 2]),
            (recipe("minecraft:dried_kelp", "minecraft:dried_kelp", 9,
                &["dried_kelp_block"], 0, 0), vec!["dried_kelp_block"], vec![1]),
            (recipe("minecraft:sugar_from_sugar_cane", "minecraft:sugar", 1,
                &["sugar_cane"], 0, 0), vec!["sugar_cane"], vec![1]),
        ] {
            let mut b = Bench::new();
            b.screen = Some(if r.fits_2x2() { Screen::Inventory } else { Screen::Table });
            for (index, id) in inputs.iter().enumerate() {
                b.sim.give(index, &normalize(id), 3);
            }
            b.recipes = Arc::new(vec![r.clone()]);
            let mut ws = Workshop::default();
            start(&mut b, &mut ws, "crafting.craft", Json::obj()
                .with("item", r.result.as_str()).with("recipeId", r.id.as_str()).with("count", r.result_count)).unwrap();
            let first = ws.tick(&b.snapshot(), &b.sim.world).controls.unwrap();
            assert!(matches!(first.actions.as_slice(), [Action::PlaceRecipe { recipe, .. }] if recipe == &r.id));
            b.errors.push(format!("place_recipe: {} is absent from the recipe book", r.id));
            let clicks = ws.tick(&b.snapshot(), &b.sim.world).controls.unwrap().inventory;
            let placed: Vec<_> = clicks.iter().filter_map(|op| match op {
                InvOp::ClickMenu { slot, right: true } => Some(*slot),
                _ => None,
            }).collect();
            assert_eq!(placed, slots, "{}", r.id);
            let mut ready = b.snapshot();
            ready.menu.as_mut().unwrap().slots[0] = Some(Item::new(&r.result, r.result_count));
            assert_eq!(ws.tick(&ready, &b.sim.world).controls.unwrap().inventory, [InvOp::QuickMoveMenu { slot: 0 }]);
        }
    }

    #[test]
    fn pinned_cane_rejects_a_prefilled_honey_preview() {
        let mut b = Bench::new();
        let cane = "minecraft:sugar_from_sugar_cane";
        b.recipes = Arc::new(vec![recipe(cane, "minecraft:sugar", 1, &["sugar_cane"], 0, 0)]);
        b.sim.give(0, "minecraft:sugar_cane", 1);
        b.screen = Some(Screen::Inventory);
        b.grid[0] = Some(Item::new("honey_bottle", 1));
        b.placed = Some(recipe("minecraft:sugar_from_honey_bottle", "minecraft:sugar", 3, &["honey_bottle"], 0, 0));
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::obj().with("item", "sugar").with("recipeId", cane)).unwrap();
        let (ok, result) = b.run(&mut ws, 30);
        assert!(!ok, "{result}");
        assert_eq!(b.snapshot().count("sugar"), 0);
        assert_eq!(b.snapshot().count("sugar_cane"), 1);
    }

    #[test]
    fn pinned_cane_never_switches_to_honey_when_inventory_changes() {
        let mut b = Bench::new();
        let cane = "minecraft:sugar_from_sugar_cane";
        b.recipes = Arc::new(vec![
            recipe(cane, "minecraft:sugar", 1, &["sugar_cane"], 0, 0),
            recipe("minecraft:sugar_from_honey_bottle", "minecraft:sugar", 3, &["honey_bottle"], 0, 0),
        ]);
        b.sim.give(0, "minecraft:honey_bottle", 1);
        b.screen = Some(Screen::Inventory);
        let args = Json::obj().with("item", "sugar").with("recipeId", cane);
        let mut ws = Workshop::default();
        assert_eq!(start(&mut b, &mut ws, "crafting.craft", args.clone()).unwrap_err().0, "missing_ingredients");
        b.sim.give(1, "minecraft:sugar_cane", 1);
        start(&mut b, &mut ws, "crafting.craft", args).unwrap();
        b.sim.inventory[1] = None;
        let tick = ws.tick(&b.snapshot(), &b.sim.world);
        if let Some(c) = tick.controls {
            assert!(!c.actions.iter().any(|a| matches!(a, Action::PlaceRecipe { .. })));
            assert!(c.inventory.is_empty());
        }
        assert_eq!(b.snapshot().count("honey_bottle"), 1);
    }

    #[test]
    fn manual_chest_uses_exact_stacks_and_never_overwrites_a_grid() {
        let mut b = Bench::new();
        b.screen = Some(Screen::Table);
        let p = "minecraft:oak_planks";
        let chest = recipe("minecraft:chest", "minecraft:chest", 1, &[p; 8], 3, 3);
        b.sim.give(0, p, 8);
        let mut menu = b.menu().unwrap();
        let clicks = manual_recipe(&menu, &chest).unwrap();
        assert_eq!(clicks.len(), 9);
        assert_eq!(clicks.last(), Some(&InvOp::ClickMenu { slot: 9, right: true }));
        menu.slots[5] = Some(Item::new(p, 1));
        assert!(manual_recipe(&menu, &chest).is_none());
        menu.slots[5] = None;
        menu.carried = Some(Item::new(p, 1));
        assert!(manual_recipe(&menu, &chest).is_none());
    }

    #[test]
    fn missing_book_entry_fills_chest_ring_and_waits_for_cursor_return() {
        let mut b = Bench::new();
        let planks = "minecraft:oak_planks";
        let chest = "minecraft:chest";
        b.recipes = Arc::new(vec![recipe(chest, chest, 1, &[planks; 8], 3, 3)]);
        b.sim.give(0, planks, 10);
        b.screen = Some(Screen::Table);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::obj().with("item", chest)).unwrap();
        let first = ws.tick(&b.snapshot(), &b.sim.world).controls.unwrap();
        assert!(matches!(first.actions.as_slice(), [Action::PlaceRecipe { .. }]));
        b.errors.push("place_recipe: minecraft:chest is absent from the recipe book".into());
        let clicks = ws.tick(&b.snapshot(), &b.sim.world).controls.unwrap().inventory;
        let pickup = InvOp::ClickMenu { slot: 37, right: false };
        assert_eq!(clicks.first(), Some(&pickup));
        assert_eq!(clicks.last(), Some(&pickup));
        assert_eq!(clicks[1..clicks.len()-1], [1, 2, 3, 4, 6, 7, 8, 9].map(|slot| InvOp::ClickMenu { slot, right: true }));
        let mut s = b.snapshot();
        s.menu.as_mut().unwrap().slots[0] = Some(Item::new(chest, 1));
        s.menu.as_mut().unwrap().carried = Some(Item::new(planks, 2));
        assert!(ws.tick(&s, &b.sim.world).controls.is_none());
        s.menu.as_mut().unwrap().carried = None;
        assert_eq!(ws.tick(&s, &b.sim.world).controls.unwrap().inventory, [InvOp::QuickMoveMenu { slot: 0 }]);
    }

    #[test]
    fn places_a_table_crafts_and_picks_the_table_back_up() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_planks", 3);
        b.sim.give(1, "minecraft:stick", 2);
        b.sim.give(2, "minecraft:crafting_table", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::parse(r#"{"item":"wooden_pickaxe"}"#).unwrap()).unwrap();
        let (ok, r) = b.run(&mut ws, 1500);
        assert!(ok, "{r}");
        let s = b.snapshot();
        assert_eq!(s.count("minecraft:wooden_pickaxe"), 1);
        assert_eq!(s.count("minecraft:crafting_table"), 1, "table recovered: {r}");
        assert_eq!(r.b("cleanupComplete"), Some(true));
        assert!(ws.ledger.owned.is_empty());
        assert!(b.stations.is_empty());
    }

    #[test]
    fn supported_beach_allows_placement_and_recovery_until_support_changes() {
        let mut b = Bench::new();
        let s = b.snapshot();
        let feet = s.feet();
        let site = feet.offset(1, 0, 0);
        b.sim.world.ground = 70;
        for p in [feet, site] {
            b.sim.world.set(p, "air");
            b.sim.world.set(p.up(), "air");
            b.sim.world.set(p.down(), "sand");
            b.sim.world.set(p.down().down(), "gravel");
        }
        assert_eq!(station_site(&s, &b.sim.world, &[]), Some(site));
        b.sim.world.set(site, "furnace");
        assert!(pickup_path(&b.sim.world, feet, site, true));
        b.sim.world.set(site.down().down().down(), "air");
        assert!(!pickup_path(&b.sim.world, feet, site, true));
        b.sim.world.set(site, "air");
        assert_eq!(station_site(&s, &b.sim.world, &[]), None);
        b.sim.world.set(site.down().down().down(), "stone");
        b.sim.world.set(feet.down().down().down(), "water");
        assert_eq!(station_site(&s, &b.sim.world, &[]), None);
    }

    #[test]
    fn natural_floor_requires_a_known_dry_safe_base_within_eight_layers() {
        let mut b = Bench::new();
        let floor = b.snapshot().feet().down();
        b.sim.world.set(floor, "red_sand");
        for base in ["air", "water", "lava", "magma_block", "stone_slab[type=bottom]", "white_concrete_powder", "suspicious_gravel"] {
            b.sim.world.set(floor.down(), base);
            assert!(!stable_floor(&b.sim.world, floor), "{base}");
        }
        for depth in 1..8 {
            b.sim.world.set(floor.offset(0, -depth, 0), "gravel");
        }
        assert!(stable_floor(&b.sim.world, floor));
        b.sim.world.set(floor.offset(0, -8, 0), "sand");
        assert!(!stable_floor(&b.sim.world, floor));
    }

    #[test]
    fn slope_with_low_branches_uses_the_open_step_and_recovers_without_reopening() {
        let mut b = Bench::new();
        let feet = b.snapshot().feet();
        for (dx, dz) in [(0, 1), (-1, 0), (0, -1)] {
            b.sim.world.set(feet.offset(dx, 1, dz), "minecraft:oak_leaves");
        }
        let step = feet.offset(1, 0, 0);
        b.sim.world.set(step, "minecraft:dirt");
        assert_eq!(station_site(&b.snapshot(), &b.sim.world, &[]), Some(step.up()));
        b.sim.give(0, TABLE, 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "station.open", Json::obj().with("station", TABLE)).unwrap();
        let (ok, r) = b.run(&mut ws, 300);
        assert!(ok, "{r}");
        assert_eq!(b.stations, vec![step.up()]);
        b.close();
        start(&mut b, &mut ws, "station.leave", Json::obj()).unwrap();
        let (ok, r) = b.run(&mut ws, 400);
        assert!(ok, "{r}");
        assert_eq!(b.opened, 1);
        assert_eq!(b.snapshot().count(TABLE), 1);
        assert_eq!(b.sim.world.state(step), "minecraft:dirt");
        assert!(ws.ledger.owned.is_empty());
    }

    #[test]
    fn failed_open_relocates_only_after_recovery_and_finishes_craft() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_planks", 3);
        b.sim.give(1, "minecraft:stick", 2);
        b.sim.give(2, TABLE, 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::obj().with("item", "wooden_pickaxe")).unwrap();
        let mut first = None;
        let mut missed = 0;
        for _ in 0..500 {
            let s = b.snapshot();
            let out = ws.tick(&s, &b.sim.world);
            assert!(out.finished.is_none(), "{:?}", out.finished);
            let mut c = out.controls.unwrap_or_default();
            if let Some(&p) = b.stations.first() {
                if p != *first.get_or_insert(p) { break; }
                if c.use_click {
                    missed += 1;
                    c.use_click = false;
                }
            }
            b.step(&c);
        }
        assert_eq!(missed, 3);
        assert_eq!(b.stations.len(), 1);
        assert_ne!(b.stations.first(), first.as_ref());
        let (ok, r) = b.run(&mut ws, 600);
        assert!(ok, "{r}");
        assert_eq!(b.snapshot().count(TABLE), 1);
        assert_eq!(b.snapshot().count("minecraft:wooden_pickaxe"), 1);
        assert!(ws.ledger.owned.is_empty());
    }

    #[test]
    fn narrow_mine_recenters_and_retries_a_dropped_click_only_after_timeout() {
        let mut b = Bench::new();
        b.sim.give(0, TABLE, 1);
        b.sim.world.ground = 70;
        let feet = b.snapshot().feet();
        let site = feet.offset(1, 0, 0);
        for p in [feet, feet.up(), site, site.up()] {
            b.sim.world.set(p, "air");
        }
        b.sim.pos.x = 0.95;
        assert_eq!(station_site(&b.snapshot(), &b.sim.world, &[]), None);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "station.open", Json::obj().with("station", TABLE)).unwrap();
        let mut clicks = Vec::new();
        for tick in 0..120 {
            let s = b.snapshot();
            let out = ws.tick(&s, &b.sim.world);
            if let Some((_, ok, result)) = out.finished {
                assert!(ok, "{result}");
                assert_eq!(clicks.len(), 2);
                assert!(clicks[1] - clicks[0] > 40);
                assert_eq!(b.stations, vec![site]);
                assert!(ws.ledger.owns_station(&s.dimension, site, TABLE));
                return;
            }
            let mut c = out.controls.unwrap_or_default();
            if c.use_click && b.stations.is_empty() {
                assert_eq!((c.yaw, c.pitch), (Some(s.yaw), Some(s.pitch)));
                clicks.push(tick);
                if clicks.len() == 1 { c.use_click = false; }
            }
            b.step(&c);
            assert_eq!(b.sim.snapshot().feet(), feet);
        }
        panic!("did not open in the mine");
    }

    #[test]
    fn owned_table_approach_stops_at_a_new_gap_and_never_mines_a_replacement() {
        let mut b = Bench::new();
        let s = b.snapshot();
        let site = s.feet().offset(4, 0, 0);
        b.sim.world.set(site, TABLE);
        let mut ledger = Ledger::default();
        ledger.mark(&s.dimension, site, TABLE);
        let mut job = StationJob::cleanup_owned(&s, site, TABLE);
        job.tick(&s, &b.sim.world, &mut ledger);
        assert!(matches!(job.tick(&s, &b.sim.world, &mut ledger), Step::Run(c) if c.forward > 0. && !c.attack_hold));
        let floor = s.feet().offset(1, -1, 0);
        b.sim.world.set(floor, "air");
        assert!(matches!(job.tick(&s, &b.sim.world, &mut ledger), Step::Done(false, r)
            if r.s("failure") == Some("station_recovery_path_unsafe")));
        assert!(ledger.owns(&s.dimension, site));

        b.sim.world.set(floor, "stone");
        ledger.mark(&s.dimension, site, "furnace");
        let mut job = StationJob::cleanup_owned(&s, site, TABLE);
        job.tick(&s, &b.sim.world, &mut ledger);
        assert!(matches!(job.tick(&s, &b.sim.world, &mut ledger), Step::Done(false, r)
            if r.s("failure") == Some("station_ownership_lost")));
    }

    #[test]
    fn same_tick_replacement_revokes_ownership_but_lighting_does_not() {
        let mut b = Bench::new();
        let mut ws = Workshop::default();
        let mut s = b.snapshot();
        let site = s.feet().offset(1, 0, 0);
        ws.ledger.mark(&s.dimension, site, "furnace");
        s.block_updates = vec![(site, "minecraft:furnace[lit=true]".into())];
        ws.tick(&s, &b.sim.world);
        assert!(ws.ledger.owns(&s.dimension, site));
        s.block_updates = vec![(site, "air".into()), (site, "minecraft:furnace".into())];
        ws.tick(&s, &b.sim.world);
        assert!(!ws.ledger.owns(&s.dimension, site));
    }

    #[test]
    fn missed_aim_changes_site_early_without_sending_a_click() {
        let mut b = Bench::new();
        b.sim.give(0, TABLE, 1);
        let mut s = b.snapshot();
        s.crosshair = None;
        let mut ledger = Ledger::default();
        let mut job = StationJob::base(Operation::Open, &s, TABLE);
        for _ in 0..19 {
            job.tick(&s, &b.sim.world, &mut ledger);
        }
        assert_eq!(job.rejected.len(), 1);
        assert_eq!(job.placement_clicks, 0);
        assert_ne!(job.pos, job.rejected.first().copied());
    }

    #[test]
    fn missed_placement_changes_sites_but_ambiguous_consumption_stops() {
        for consumed in [false, true] {
            let mut b = Bench::new();
            b.sim.give(0, TABLE, 2);
            let mut ledger = Ledger::default();
            let mut job = StationJob::base(Operation::Open, &b.snapshot(), TABLE);
            job.tick(&b.snapshot(), &b.sim.world, &mut ledger);
            let first = job.pos.unwrap();
            if consumed { b.take_one(TABLE); }
            let mut failed = false;
            for _ in 0..45 {
                if let Step::Done(ok, result) = job.tick(&b.snapshot(), &b.sim.world, &mut ledger) {
                    assert!(!ok);
                    assert_eq!(result.s("failure"), Some("station_placement_not_observed"));
                    failed = true;
                    break;
                }
            }
            assert_eq!(failed, consumed);
            assert_eq!(job.pos.unwrap() == first, consumed);
            assert!(ledger.owned.is_empty());
        }
    }

    #[test]
    fn pickup_finishes_a_lower_tread_after_the_centre_crosses_its_lip() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for id in [TABLE,"minecraft:furnace"] {
                let mut b=Bench::new();
                let mut s=b.snapshot();
                let site=s.feet();
                let high=site.offset(dx,1,dz);
                b.sim.world.set(high.down(),"stone");
                let w=&b.sim.world;
                let mut job=StationJob::base(Operation::Open,&s,id);
                job.pos=Some(site);
                job.starting_station_count=1;
                job.enter("pickup");
                let mut ledger=Ledger::default();
                s.pos=high.bottom_center();
                assert!(pickup_path(w,s.feet(),site,false));
                for d in [0.48,0.36,0.23] {
                    s.pos=site.bottom_center().add(Vec3::new(dx as f64*d,1.,dz as f64*d));
                    assert_eq!(s.feet(),site.up());
                    assert!(!pickup_path(w,s.feet(),site,false));
                    let Step::Run(c)=job.tick(&s,w,&mut ledger) else {panic!("stalled at {d}")};
                    assert!(c.forward>0. && !c.jump && !c.sprint && !c.attack_hold && !c.use_click);
                    assert_eq!(c.yaw,Some(crate::geom::yaw_of(site.bottom_center().sub(s.pos).horizontal())));
                }
                s.pos=site.bottom_center();
                job.tick(&s,w,&mut ledger);
                assert_eq!(job.phase,"pickup");
                s.inventory[7]=Some(Item::new(id,1));
                job.tick(&s,w,&mut ledger);
                assert_eq!(job.phase,"done");
            }
        }
    }

    #[test]
    fn pickup_lip_stops_on_changed_support_headroom_or_uncertain_contact() {
        let mut b=Bench::new();
        let mut s=b.snapshot();
        let p=s.feet();
        let mut w=b.sim.world.clone();
        w.set(p.offset(1,0,0),"stone");
        s.pos=p.bottom_center().add(Vec3::new(0.28,1.,0.));
        assert!(pickup_lip(&s,&w,p).is_some());
        for (q,id) in [(p.down(),"air"),(p,"water"),(p,"lava"),(p,"dirt"),
            (p.up().up(),"stone"),(p.offset(1,0,0),"air"),(p.offset(1,2,0),"stone")] {
            let mut changed=w.clone();
            changed.set(q,id);
            assert!(pickup_lip(&s,&changed,p).is_none(),"{q:?} {id}");
        }
        s.pos.z+=0.26;
        assert!(pickup_lip(&s,&w,p).is_none());
        s.pos=p.bottom_center().add(Vec3::new(0.14,1.,0.));
        assert!(pickup_lip(&s,&w,p).is_none());
    }

    #[test]
    fn missing_drop_never_authorizes_relocation_even_with_spare_tables() {
        let mut b = Bench::new();
        b.sim.give(0, TABLE, 1);
        let mut ws = Workshop::default();
        let pos = BlockPos::new(1, 64, 0);
        let mut job = StationJob::base(Operation::Open, &b.snapshot(), TABLE);
        job.pos = Some(pos);
        job.placed_here = true;
        job.placed = true;
        job.starting_station_count = 2;
        ws.ledger.mark(&job.dimension, pos, TABLE);
        job.reject_open(&b.snapshot(), &b.sim.world, &ws.ledger);
        for _ in 0..130 {
            match job.tick(&b.snapshot(), &b.sim.world, &mut ws.ledger) {
                Step::Run(c) => assert!(!c.use_click),
                Step::Done(ok, r) => {
                    assert!(!ok);
                    assert_eq!(r.s("failure"), Some("station_broken_but_pickup_not_verified"));
                    return;
                }
                Step::Wait => {}
            }
        }
        panic!("pickup should time out");
    }

    #[test]
    fn borrowed_table_is_used_but_not_broken() {
        let mut b = Bench::new();
        b.sim.world.set(BlockPos::new(2, 64, 0), "minecraft:crafting_table");
        b.sim.give(0, "minecraft:oak_planks", 3);
        b.sim.give(1, "minecraft:stick", 2);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::parse(r#"{"item":"wooden_pickaxe"}"#).unwrap()).unwrap();
        let (ok, r) = b.run(&mut ws, 600);
        assert!(ok, "{r}");
        assert_eq!(b.sim.world.state(BlockPos::new(2, 64, 0)), "minecraft:crafting_table");
        assert_eq!(b.snapshot().count("minecraft:wooden_pickaxe"), 1);
    }

    #[test]
    fn missing_table_supplies_fail_before_starting() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_planks", 3);
        b.sim.give(1, "minecraft:stick", 2);
        let mut ws = Workshop::default();
        let e = start(&mut b, &mut ws, "crafting.craft", Json::parse(r#"{"item":"wooden_pickaxe"}"#).unwrap()).unwrap_err();
        assert_eq!(e.0, "missing_table_supplies");
    }

    #[test]
    fn full_hotbar_allows_adapter_to_stage_furnace_then_recovery_pickaxe() {
        let mut b = Bench::new();
        for (index, item) in ["crafting_table", "leaf_litter", "dirt", "pink_wool", "iron_ingot",
            "cobblestone", "wooden_pickaxe", "stone_pickaxe", "cooked_mutton"].iter().enumerate() {
            b.sim.give(index, &normalize(item), 1);
        }
        b.sim.selected = 7;
        b.sim.give(9, "minecraft:raw_iron", 2);
        b.sim.give(11, "minecraft:furnace", 1);
        b.sim.give(13, "minecraft:coal", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", Json::parse(r#"{"input":"raw_iron","output":"iron_ingot","count":2,"fuel":"coal","privateFurnace":true}"#).unwrap()).unwrap();
        let mut swaps = 0;
        for _ in 0..800 {
            let out = ws.tick(&b.snapshot(), &b.sim.world);
            let c = out.controls.unwrap_or_default();
            if matches!(c.inventory.as_slice(), [InvOp::Swap { index: 11, hotbar: 7 }]) {
                // The adapter opens inventory now, clicks on the next tick,
                // then closes its own window. A CloseScreen clears the queue.
                swaps += 1;
                b.screen = Some(Screen::Inventory);
                b.step(&Controls::idle());
                for click in [true, false] {
                    let during = ws.tick(&b.snapshot(), &b.sim.world);
                    assert!(during.controls.is_none(), "interrupted swap {swaps}");
                    if click { b.step(&c); } else { b.step(&Controls::idle()); }
                }
                b.close();
            } else {
                b.step(&c);
            }
            if let Some((_, ok, result)) = out.finished {
                assert!(ok, "{result}");
                assert_eq!(swaps, 2);
                let s = b.snapshot();
                assert_eq!(s.count("minecraft:iron_ingot"), 3);
                assert_eq!(s.count("minecraft:furnace"), 1);
                assert_eq!(s.count("minecraft:stone_pickaxe"), 1);
                assert!(b.stations.is_empty());
                return;
            }
        }
        panic!("did not recover the furnace: {}", ws.status(&b.snapshot()));
    }

    #[test]
    fn private_furnace_dries_requested_kelp_and_recovers_surplus() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:furnace", 1);
        b.sim.give(1, "minecraft:kelp", 6);
        b.sim.give(2, "minecraft:coal", 2);
        b.sim.give(3, "minecraft:stone_pickaxe", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", Json::obj().with("input", "kelp")
            .with("output", "dried_kelp").with("fuel", "coal").with("count", 2)
            .with("privateFurnace", true).with("cleanupAfter", true)).unwrap();
        let (ok, result) = b.run(&mut ws, 2500);
        assert!(ok, "{result}");
        let s = b.snapshot();
        assert_eq!(s.count("dried_kelp"), 2);
        assert_eq!(s.count("kelp"), 4);
        assert_eq!(s.count("coal"), 1);
        assert_eq!(s.count("furnace"), 1);
        assert!(b.stations.is_empty());
    }

    #[test]
    fn meal_and_iron_share_one_private_coal_and_recover_station() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:furnace", 1);
        b.sim.give(1, "minecraft:raw_iron", 2);
        b.sim.give(2, "minecraft:coal", 1);
        b.sim.give(3, "minecraft:stone_pickaxe", 1);
        b.sim.give(4, "minecraft:porkchop", 5);
        b.sim.give(5, "minecraft:oak_planks", 1);
        let mut ws = Workshop::default();
        let mut s = b.snapshot();
        s.integrated = true;
        let a = Json::obj()
            .with("input", "porkchop")
            .with("output", "cooked_porkchop")
            .with("count", 5)
            .with("fuel", "coal")
            .with("privateFurnace", true)
            .with("ironAfterMeal", 2)
            .with("creditsRun", true)
            .with("freshWorld", true);
        assert!(StationJob::smelt(&s, &a.clone().with("freshWorld", false)).is_err());
        assert!(StationJob::smelt(&s, &a.clone().with("count", 4)).is_err());
        ws.start("job-1", "furnace.smelt", &a, &s, &b.sim.world).unwrap();
        for _ in 0..1800 {
            let mut s = b.snapshot();
            s.integrated = true;
            let out = ws.tick(&s, &b.sim.world);
            b.step(&out.controls.unwrap_or_default());
            if let Some((_, ok, r)) = out.finished {
                assert!(ok, "{r}");
                let s = b.snapshot();
                assert_eq!(s.count("cooked_porkchop"), 5);
                assert_eq!(s.count("iron_ingot"), 2);
                assert_eq!(s.count("oak_planks"), 1);
                assert_eq!(s.count("furnace"), 1);
                assert_eq!(s.count("coal"), 0);
                assert!(b.stations.is_empty());
                assert_eq!(b.opened, 1);
                return;
            }
        }
        panic!("shared furnace stalled");
    }

    #[test]
    fn full_survival_pack_crafts_the_pick_and_recovers_the_table_without_discarding() {
        // I6 after the third diamond pickup. No empty main slots or offhand.
        let mut b = Bench::new();
        for (i, (id, count)) in [
            ("egg", 1), ("stone_axe", 1), ("iron_pickaxe", 1), ("black_wool", 1),
            ("cooked_mutton", 2), ("cobblestone", 64), ("water_bucket", 1), ("bucket", 1),
            ("stone_pickaxe", 1), ("wooden_pickaxe", 1), ("granite", 40), ("dirt", 64),
            ("feather", 2), ("crafting_table", 1), ("cobblestone", 64), ("water_bucket", 1),
            ("diorite", 8), ("tuff", 4), ("wheat_seeds", 1), ("furnace", 2),
            ("andesite", 37), ("gravel", 2), ("cobblestone", 64), ("cobblestone", 64),
            ("dirt", 58), ("white_wool", 2), ("rotten_flesh", 1), ("mutton", 2),
            ("cobblestone", 64), ("leaf_litter", 5), ("oak_log", 1), ("oak_planks", 1),
            ("cobbled_deepslate", 36), ("stick", 2), ("flint_and_steel", 1), ("diamond", 3),
            ("iron_boots", 1), ("iron_leggings", 1), ("iron_chestplate", 1), ("iron_helmet", 1),
            ("shield", 1),
        ].into_iter().enumerate() {
            b.sim.give(i, id, count);
        }
        b.sim.selected = 2;
        let id = "minecraft:diamond_pickaxe";
        let diamond = "minecraft:diamond";
        let stick = "minecraft:stick";
        b.recipes = Arc::new(vec![recipe(id, id, 1, &[diamond, diamond, diamond, stick, stick], 3, 3)]);
        let mut before = b.snapshot();
        before.integrated = true;
        assert!(!can_accept(&before, &Item::new(id, 1)));
        let args = Json::obj().with("goal", "dragon").with("creditsRun", true)
            .with("freshWorld", true).with("pinnedGather", true).with("allowBreak", true)
            .with("surveyLakes", false).with("discardSurplus", false);
        let events = crate::agent::EventStore::new("qa".into());
        let plan = |s: &Snapshot, a: &Json| crate::progression::plan(s, &b.sim.world, &events, a);
        let result = plan(&before, &args);
        let next = result.get("next").unwrap();
        assert_eq!(next.s("tool"), Some("crafting.craft"), "{result}");
        assert_eq!(next.b("packedCraft"), Some(true));
        let job = next.get("arguments").unwrap().clone();
        assert_eq!(job.s("recipeId"), Some(id));
        for flag in ["allowBreak", "allowPlace", "freshWorld", "creditsRun"] {
            let denied = plan(&before, &args.clone().with(flag, false));
            assert_ne!(denied.get("next").unwrap().s("tool"), Some("crafting.craft"), "{flag}: {denied}");
        }
        for case in ["partial", "custom", "pending", "alternative"] {
            let mut changed = before.clone();
            match case {
                "partial" => changed.inventory[35].as_mut().unwrap().count = 4,
                "custom" => changed.inventory[33].as_mut().unwrap().plain_stack = false,
                "pending" => changed.inventory_pending = true,
                _ => Arc::make_mut(&mut changed.recipes)[0].ingredients[1].push("minecraft:stone".into()),
            }
            let denied = plan(&changed, &args);
            assert_eq!(denied.get("next").unwrap().s("kind"), Some("make_room"), "{case}: {denied}");
        }
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", job).unwrap();
        let (ok, receipt) = b.run(&mut ws, 1000);
        assert!(ok && b.stations.is_empty(), "{receipt}");
        let after = b.snapshot();
        assert_eq!(after.count(id), 1);
        assert_eq!(after.count(diamond) + after.count(stick), 0);
        for it in before.inventory.iter().flatten() {
            if !matches!(it.short(), "diamond" | "stick") {
                assert_eq!(after.count(&it.id), before.count(&it.id), "{}", it.id);
            }
        }
    }

    #[test]
    fn full_survival_pack_cooks_the_only_chicken_and_recovers_every_other_stack() {
        // H7 after picking up an egg and a chicken. The only partial
        // cobblestone stack is in the hotbar and must remain protected.
        let mut b = Bench::new();
        for (i, (id, count)) in [
            ("cobblestone", 40), ("wildflowers", 1), ("iron_pickaxe", 1), ("wheat_seeds", 6),
            ("diamond_pickaxe", 1), ("cobblestone", 64), ("water_bucket", 1), ("iron_sword", 1),
            ("egg", 1), ("dirt", 64), ("white_wool", 2), ("stone_pickaxe", 1),
            ("bucket", 1), ("andesite", 64), ("pink_petals", 3), ("rose_bush", 1),
            ("crafting_table", 1), ("chicken", 1), ("azure_bluet", 1), ("gravel", 2),
            ("flint_and_steel", 1), ("stone_pickaxe", 1), ("wooden_pickaxe", 1), ("rotten_flesh", 2),
            ("cobblestone", 64), ("dirt", 64), ("cobblestone", 64), ("cobbled_deepslate", 64),
            ("furnace", 1), ("birch_log", 4), ("stick", 8), ("cobbled_deepslate", 64),
            ("cobbled_deepslate", 64), ("string", 2), ("peony", 1), ("feather", 3),
            ("iron_boots", 1), ("iron_leggings", 1), ("iron_chestplate", 1), ("iron_helmet", 1),
            ("shield", 1),
        ].into_iter().enumerate() {
            b.sim.give(i, id, count);
        }
        b.sim.selected = 7;
        let mut before = b.snapshot();
        before.integrated = true;
        assert!(!can_accept(&before, &Item::new("cooked_chicken", 1)));
        let args = Json::obj().with("goal", "dragon").with("creditsRun", true)
            .with("freshWorld", true).with("pinnedGather", true).with("allowBreak", true)
            // The credits launcher omits allowPlace. Its default permits the private furnace.
            .with("discardSurplus", true);
        let events = crate::agent::EventStore::new("qa".into());
        let plan = |s: &Snapshot, a: &Json| crate::progression::plan(s, &b.sim.world, &events, a);
        for flag in ["allowBreak", "allowPlace", "freshWorld", "creditsRun"] {
            let denied = plan(&before, &args.clone().with(flag, false));
            assert_eq!(denied.get("next").unwrap().s("kind"), Some("make_room"), "{flag}: {denied}");
        }
        let result = plan(&before, &args);
        let next = result.get("next").unwrap();
        assert_eq!(next.s("tool"), Some("furnace.smelt"), "{result}");
        let job = next.get("arguments").unwrap().clone();
        assert_eq!(job.s("fuel"), Some("minecraft:stick"));
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", job).unwrap();
        let (ok, receipt) = b.run(&mut ws, 1000);
        assert!(ok && b.stations.is_empty(), "{receipt}");
        let after = b.snapshot();
        assert_eq!(after.count("cooked_chicken"), 1);
        assert_eq!(after.count("chicken"), 0);
        assert_eq!(after.count("stick"), 6);
        for it in before.inventory.iter().flatten() {
            if !matches!(it.short(), "chicken" | "stick") {
                assert_eq!(after.count(&it.id), before.count(&it.id), "{}", it.id);
            }
        }
    }

    #[test]
    fn private_furnace_smelts_and_is_recovered() {
        let mut b = Bench::new();
        // A borrowed furnace nearby must be skipped under privateFurnace.
        b.sim.world.set(BlockPos::new(-2, 64, 0), "minecraft:furnace[facing=north,lit=false]");
        b.sim.give(0, "minecraft:furnace", 1);
        b.sim.give(1, "minecraft:raw_iron", 2);
        b.sim.give(2, "minecraft:coal", 1);
        b.sim.give(3, "minecraft:stone_pickaxe", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", Json::parse(r#"{"input":"raw_iron","output":"iron_ingot","count":2,"privateFurnace":true}"#).unwrap()).unwrap();
        let (ok, r) = b.run(&mut ws, 2500);
        assert!(ok, "{r}");
        let s = b.snapshot();
        assert_eq!(s.count("minecraft:iron_ingot"), 2);
        assert_eq!(s.count("minecraft:furnace"), 1, "furnace recovered: {r}");
        assert_eq!(r.s("phase"), Some("cleaned"));
        assert!(b.stations.is_empty());
        assert!(!b.furnaces.contains_key(&BlockPos::new(-2, 64, 0)), "the borrowed furnace was never opened");
    }

    fn split_bench() -> (Bench, Json) {
        let (mut b, a) = mixed_iron_bench();
        b.sim.give(0, "minecraft:furnace", 2);
        b.sim.give(2, "minecraft:birch_planks", 8);
        b.sim.give(3, "minecraft:iron_ingot", 2);
        (b, a.with("splitFurnace", true).with("fastStart", true).with("freshWorld", true)
            .with("count", 8).with("fuel", "birch_planks"))
    }

    #[test]
    fn split_furnace_overlaps_four_each_and_recovers_exact_inventory() {
        let (mut b, a) = split_bench();
        let mut ws = Workshop::default();
        let sites = split_sites(&b.snapshot(), &b.sim.world).unwrap();
        start(&mut b, &mut ws, "furnace.smelt", a).unwrap();
        let mut paired = false;
        for _ in 0..1300 {
            let out = ws.tick(&b.snapshot(), &b.sim.world);
            b.step(&out.controls.unwrap_or_default());
            paired |= sites.iter().all(|p| b.furnaces.get(p).is_some_and(|f|
                f.1 > 0 && f.0[0].as_ref().is_some_and(|it| it.count == 4)));
            if let Some((_, ok, r)) = out.finished {
                assert!(ok && paired, "{r}");
                assert_eq!(r.b("splitFurnace"), Some(true));
                assert_eq!(r.i("collectedOutput"), Some(8));
                assert_eq!(r.i("requestedOutput"), Some(8));
                assert_eq!(r.b("cleanupComplete"), Some(true));
                let s = b.snapshot();
                for (item, count) in [("iron_ingot",10),("raw_iron",0),("birch_planks",2),("stick",2),("furnace",2)] {
                    assert_eq!(s.count(item), count, "{item}");
                }
                assert!(b.stations.is_empty() && b.furnaces.is_empty() && s.menu.is_none());
                return;
            }
        }
        panic!("split furnace timed out: {}", ws.status(&b.snapshot()));
    }

    #[test]
    fn smaller_paired_loads_overlap_without_extra_fuel_or_unverified_inventory() {
        assert_eq!(split_loads(3), None);
        assert_eq!(split_loads(9), None);
        for count in 4..=7 {
            let [first,second] = split_loads(count).unwrap();
            assert_eq!(split_boards(first) + split_boards(second), split_boards(count));
            for extra in [0, 2] {
                let (mut b, args) = split_bench();
                b.sim.give(1, "raw_iron", count + extra);
                b.sim.give(2, "birch_planks", split_boards(count) + extra);
                let mut ws = Workshop::default();
                let sites = split_sites(&b.snapshot(), &b.sim.world).unwrap();
                start(&mut b, &mut ws, "furnace.smelt", args.with("count", count)).unwrap();
                let mut paired = false;
                let mut complete = false;
                // Require both furnaces lit together and the complete cleanup
                // before a single furnace could finish processing this load.
                for _ in 0..count * 200 {
                    let out = ws.tick(&b.snapshot(), &b.sim.world);
                    b.step(&out.controls.unwrap_or_default());
                    paired |= sites.iter().zip([first,second]).all(|(p,n)| b.furnaces.get(p)
                        .is_some_and(|f| f.1 > 0 && f.0[0].as_ref().is_some_and(|it| it.count == n)));
                    if let Some((_,ok,result)) = out.finished {
                        assert!(ok && paired, "{count} {extra} {result}");
                        assert_eq!(result.i("requestedOutput"), Some(i64::from(count)));
                        assert_eq!(result.i("collectedOutput"), Some(i64::from(count)));
                        assert_eq!(result.b("cleanupComplete"), Some(true));
                        complete = true;
                        break;
                    }
                }
                assert!(complete, "{count} {extra} {}", ws.status(&b.snapshot()));
                let s = b.snapshot();
                assert_eq!(s.count("iron_ingot"), count+2);
                assert_eq!(s.count("raw_iron"), extra);
                assert_eq!(s.count("birch_planks"), extra);
                assert_eq!(s.count("furnace"), 2);
                assert_eq!(s.count("stick"), 2);
                assert!(b.stations.is_empty() && b.furnaces.is_empty() && s.menu.is_none());
            }
        }
    }

    #[test]
    fn split_furnace_falls_back_before_placement_when_not_eligible() {
        for reason in ["fastStart", "freshWorld", "splitFurnace", "cleanupAfter", "privateFurnace",
            "station", "health", "fuel", "site"] {
            let (mut b, mut a) = split_bench();
            match reason {
                "station" => b.sim.give(0, "minecraft:furnace", 1),
                "health" => b.sim.health = 12.,
                "fuel" => { b.sim.give(6, "minecraft:coal", 1); a.set("fuel", "coal"); }
                "site" => {
                    let [_, p] = split_sites(&b.snapshot(), &b.sim.world).unwrap();
                    b.sim.world.set(p, "water");
                }
                flag => a.set(flag, false),
            }
            let mut ws = Workshop::default();
            start(&mut b, &mut ws, "furnace.smelt", a).unwrap();
            assert!(matches!(ws.active, Some((_, Work::Station(_)))), "{reason}");
            assert!(b.stations.is_empty());
        }
    }

    #[test]
    fn split_furnace_recovers_first_on_blocked_second_site_without_claiming_eight() {
        let (mut b, a) = split_bench();
        let mut ws = Workshop::default();
        let [first, second] = split_sites(&b.snapshot(), &b.sim.world).unwrap();
        start(&mut b, &mut ws, "furnace.smelt", a).unwrap();
        for _ in 0..1200 {
            if b.furnaces.get(&first).is_some_and(|f| f.1 > 0) && b.screen.is_none() {
                b.sim.world.set(second, "stone");
            }
            let out = ws.tick(&b.snapshot(), &b.sim.world);
            b.step(&out.controls.unwrap_or_default());
            if let Some((_, ok, result)) = out.finished {
                assert!(!ok && result.b("cleanupComplete") == Some(true), "{result}");
                assert_eq!(result.i("collectedOutput"), Some(4));
                assert_eq!(b.snapshot().count("furnace"), 2);
                assert!(b.stations.is_empty() && ws.ledger.owned.is_empty());
                return;
            }
        }
        panic!("partial recovery timed out");
    }

    #[test]
    fn split_furnace_damage_closes_second_and_preserves_both_receipts() {
        let (mut b, a) = split_bench();
        let mut ws = Workshop::default();
        let sites = split_sites(&b.snapshot(), &b.sim.world).unwrap();
        start(&mut b, &mut ws, "furnace.smelt", a).unwrap();
        for _ in 0..250 {
            if b.furnaces.get(&sites[1]).is_some_and(|f| f.1 > 0) {
                b.sim.health = 12.;
                let close = ws.tick(&b.snapshot(), &b.sim.world).controls.unwrap();
                assert_eq!(close.actions, vec![Action::CloseScreen]);
                assert!(close.inventory.is_empty());
                b.step(&close);
                let s = b.snapshot();
                let (_,ok,result) = ws.tick(&s, &b.sim.world).finished.unwrap();
                assert!(!ok && result.b("cleanupComplete") == Some(false));
                assert!(sites.into_iter().all(|p| ws.ledger.owns(&s.dimension,p)));
                assert!(s.menu.is_none() && b.stations.len()==2);
                return;
            }
            let out = ws.tick(&b.snapshot(), &b.sim.world);
            b.step(&out.controls.unwrap_or_default());
        }
        panic!("second furnace never started");
    }

    #[test]
    fn split_furnace_rejects_replaced_first_station_before_another_click() {
        let (mut b, a) = split_bench();
        let mut ws = Workshop::default();
        let [first, second] = split_sites(&b.snapshot(), &b.sim.world).unwrap();
        start(&mut b, &mut ws, "furnace.smelt", a).unwrap();
        for _ in 0..250 {
            if b.furnaces.get(&second).is_some_and(|f| f.1 > 0) {
                b.updates.push((first, "minecraft:air".into()));
                b.updates.push((first, "minecraft:furnace".into()));
                let out = ws.tick(&b.snapshot(), &b.sim.world);
                let (_,ok,r) = out.finished.unwrap();
                assert!(!ok && r.b("cleanupComplete") == Some(false));
                assert!(out.controls.unwrap_or_default().inventory.is_empty());
                assert_eq!(b.stations.len(),2);
                return;
            }
            let out = ws.tick(&b.snapshot(), &b.sim.world);
            b.step(&out.controls.unwrap_or_default());
        }
        panic!("second furnace never started");
    }

    fn mixed_iron_bench() -> (Bench, Json) {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:furnace", 1);
        b.sim.give(1, "minecraft:raw_iron", 8);
        b.sim.give(2, "minecraft:poplar_planks", 2);
        b.sim.give(3, "minecraft:spruce_planks", 1);
        b.sim.give(4, "minecraft:stick", 2);
        b.sim.give(5, "minecraft:stone_pickaxe", 1);
        let args = Json::obj().with("input", "raw_iron").with("output", "iron_ingot")
            .with("count", 4).with("privateFurnace", true).with("cleanupAfter", true);
        (b, args)
    }

    fn interrupted_private() -> (Bench, Workshop, BlockPos) {
        let mut b = Bench::new();
        b.sim.give(0, "furnace", 1);
        b.sim.give(1, "raw_iron", 3);
        b.sim.give(2, "coal", 1);
        b.sim.give(3, "stone_pickaxe", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", Json::obj().with("input","raw_iron")
            .with("output","iron_ingot").with("count",2).with("privateFurnace",true)).unwrap();
        for _ in 0..120 {
            let mut s = b.snapshot();
            if let Some(Screen::Furnace(p)) = b.screen
                && matches!(&ws.active,Some((_, Work::Station(st))) if st.phase=="smelting") {
                s.damage_taken = 3.;
                let close = ws.tick(&s,&b.sim.world).controls.unwrap();
                assert_eq!(close.actions,vec![Action::CloseScreen]);
                assert!(close.inventory.is_empty());
                b.step(&close);
                let closed = b.snapshot();
                let (_,ok,r) = ws.tick(&closed,&b.sim.world).finished.unwrap();
                assert!(!ok && r.b("closedScreen")==Some(true));
                assert!(ws.interrupted_job("job-1"));
                return (b,ws,p);
            }
            let out=ws.tick(&s,&b.sim.world);
            b.step(&out.controls.unwrap_or_default());
        }
        panic!("never reached the loaded private furnace");
    }

    #[test]
    fn interrupted_owned_furnace_can_return_a_partly_cooked_stack_once() {
        let (mut b,mut ws,p)=interrupted_private();
        // Some input cooks after closure. Recover all three, despite the
        // original two-output request, without resuming smelting.
        for _ in 0..210 {
            b.step(&Controls::idle());
            let s=b.snapshot();
            ws.observe_interruption(&s,&b.sim.world);
        }
        let s=b.snapshot();
        assert!(ws.recoverable("job-1",&s,&b.sim.world));
        assert!(!ws.recoverable("job-2",&s,&b.sim.world));
        ws.start("cleanup","station.leave",&Json::obj().with("recoverInterrupted","job-1"),&s,&b.sim.world).unwrap();
        let (ok,result)=b.run(&mut ws,300);
        assert!(ok,"{result}");
        let s=b.snapshot();
        assert_eq!((s.count("iron_ingot"),s.count("raw_iron"),s.count("furnace")),(1,2,1));
        assert!(!ws.interrupted_job("job-1") && !ws.ledger.owns(&s.dimension,p));
    }

    #[test]
    fn interrupted_recovery_requires_unbroken_observation_and_no_threat() {
        for mode in 0..5 {
            let (mut b,mut ws,p)=interrupted_private();
            let mut s=b.snapshot();
            match mode {
                0=>s.tick+=2,
                1=>s.pos.x+=12.,
                2=>s.block_updates=vec![(p,"air".into()),(p,"furnace".into())],
                3=>s.players.push(("other".into(),"Other".into())),
                _=>s.entities.push(crate::snapshot::EntityInfo{hostile:true,alive:true,pos:p.center(),..Default::default()}),
            }
            ws.observe_interruption(&s,&b.sim.world);
            assert!(!ws.recoverable("job-1",&s,&b.sim.world),"{mode}");
            if mode<4 {assert!(!ws.interrupted_job("job-1"));}
        }
    }

    #[test]
    fn changed_interrupted_contents_are_never_extracted_or_broken() {
        let (mut b,mut ws,p)=interrupted_private();
        let s=b.snapshot();
        ws.start("cleanup","station.leave",&Json::obj().with("recoverInterrupted","job-1"),&s,&b.sim.world).unwrap();
        b.furnaces.get_mut(&p).unwrap().0[0]=Some(Item::new("diamond",3));
        let (ok,result)=b.run(&mut ws,100);
        assert!(!ok && result.s("failure")==Some("interrupted_furnace_changed"),"{result}");
        assert_eq!(b.snapshot().count("diamond"),0);
        assert!(b.stations.contains(&p));
    }

    #[test]
    fn incoming_damage_closes_a_loaded_furnace_before_any_pickup_or_cleanup() {
        let (mut b, args) = mixed_iron_bench();
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", args).unwrap();
        for _ in 0..200 {
            let s = b.snapshot();
            if let Some(Screen::Furnace(p)) = b.screen && b.furnaces[&p].1 > 0 {
                assert!(ws.ledger.owns(&s.dimension, p));
                let stored = b.furnaces[&p].0.clone();
                assert!(stored[0].is_some());
                b.sim.health = 14.;
                let hurt = b.snapshot();
                assert!(hurt.attacker.is_none() && hurt.entities.is_empty());
                assert!(ws.emergency(&hurt));
                let out = ws.tick(&hurt, &b.sim.world);
                assert!(out.finished.is_none());
                let close = out.controls.unwrap();
                assert_eq!(close, Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
                b.step(&close);
                let closed = b.snapshot();
                assert!(ws.emergency(&closed));
                let out = ws.tick(&closed, &b.sim.world);
                assert!(out.controls.is_none());
                let (_, ok, result) = out.finished.unwrap();
                assert!(!ok && !ws.busy() && !ws.emergency(&closed));
                assert_eq!(result.s("failure"), Some("workshop_interrupted_by_damage"));
                assert_eq!(result.b("closedScreen"), Some(true));
                assert_eq!(result.b("cleanupComplete"), Some(false));
                assert!(ws.ledger.owns(&closed.dimension, p));
                assert_eq!(ws.last_station, Some((p, normalize("furnace"))));
                assert_eq!(b.furnaces[&p].0, stored);
                assert!(ws.tick(&closed, &b.sim.world).controls.is_none());
                return;
            }
            let out = ws.tick(&s, &b.sim.world);
            assert!(out.finished.is_none());
            b.step(&out.controls.unwrap_or_default());
        }
        panic!("expected an active, lit furnace");
    }

    #[test]
    fn visible_walker_closes_crafting_before_damage_and_without_extra_clicks() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_log", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::obj().with("item", "oak_planks")).unwrap();
        b.screen = Some(Screen::Inventory);
        let mut s = b.snapshot();
        s.menu.as_mut().unwrap().carried = Some(Item::new("oak_log", 1));
        s.entities.push(crate::snapshot::EntityInfo {
            id: 72, kind: "minecraft:zombie".into(), pos: s.pos.add(Vec3::new(4.,0.,0.)),
            hostile: true, alive: true, height: 1.95, ..Default::default()
        });
        let wall = s.feet().offset(2,1,0);
        b.sim.world.set(wall,"stone");
        ws.observe_threat(&s, &b.sim.world);
        assert!(!ws.emergency(&s));
        b.sim.world.set(wall,"air");
        ws.observe_threat(&s, &b.sim.world);
        let close = ws.tick(&s, &b.sim.world).controls.unwrap();
        assert_eq!(close, Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
        s.menu = None;
        s.screen_open = false;
        s.entities.clear();
        let (_,ok,result) = ws.tick(&s, &b.sim.world).finished.unwrap();
        assert!(!ok && !ws.busy());
        assert_eq!(result.s("failure"),Some("workshop_interrupted_by_threat"));
        assert_eq!(result.i("threatId"),Some(72));
    }

    #[test]
    fn damage_while_crafting_never_waits_for_the_cursor_or_closes_a_replacement_menu() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:oak_log", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "crafting.craft", Json::obj().with("item", "oak_planks")).unwrap();
        b.screen = Some(Screen::Inventory);
        let mut s = b.snapshot();
        s.menu.as_mut().unwrap().carried = Some(Item::new("oak_log", 1));
        s.hurt_time = 8;
        let out = ws.tick(&s, &b.sim.world);
        let close = out.controls.unwrap();
        assert_eq!(close, Controls { actions: vec![Action::CloseScreen], active: true, ..Controls::idle() });
        s.menu.as_mut().unwrap().kind = "minecraft:generic_9x3".into();
        s.hurt_time = 0;
        let out = ws.tick(&s, &b.sim.world);
        assert!(out.controls.is_none());
        let (_, ok, result) = out.finished.unwrap();
        assert!(!ok && !ws.busy());
        assert_eq!(result.b("closedScreen"), Some(false));
        assert_eq!(result.b("cleanupComplete"), Some(false));
    }

    #[test]
    fn close_refusal_is_bounded_and_next_job_starts_with_fresh_health() {
        let (mut b, args) = mixed_iron_bench();
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", args.clone()).unwrap();
        let mut s = b.snapshot();
        s.menu = Some(MenuView { kind: normalize("furnace"), ..Default::default() });
        s.screen_open = true;
        s.damage_taken = 2.;
        for _ in 0..3 {
            let out = ws.tick(&s, &b.sim.world);
            assert_eq!(out.controls.unwrap().actions, vec![Action::CloseScreen]);
            s.damage_taken = 0.;
        }
        let out = ws.tick(&s, &b.sim.world);
        assert!(out.controls.is_none());
        let (_, ok, result) = out.finished.unwrap();
        assert!(!ok && !ws.busy());
        assert_eq!(result.b("closedScreen"), Some(false));
        assert_eq!(result.i("closeAttempts"), Some(3));
        b.sim.health = 12.;
        start(&mut b, &mut ws, "furnace.smelt", args).unwrap();
        let mut s = b.snapshot();
        assert!(!ws.emergency(&s));
        s.health = 16.;
        ws.tick(&s, &b.sim.world);
        s.health = 15.;
        assert!(ws.emergency(&s));
        let out = ws.tick(&s, &b.sim.world);
        assert!(out.controls.is_none() && out.finished.is_some() && !ws.busy());
    }

    #[test]
    fn nether_rescue_cooks_exactly_two_meals_without_losing_the_station() {
        let mut b=Bench::new();
        for (slot,(id,n)) in [("furnace",2),("chicken",3),("stick",1),("white_wool",1),
            ("wooden_pickaxe",1),("diamond_pickaxe",1)].into_iter().enumerate() {
            b.sim.give(slot,id,n);
        }
        let snapshot=|b:&mut Bench| {
            let mut s=b.snapshot();
            s.dimension="minecraft:the_nether".into();
            s.integrated=true;
            s.food=10;
            s.health=1.78;
            s
        };
        let s=snapshot(&mut b);
        let args=Json::obj().with("netherChicken",true).with("input","chicken").with("output","cooked_chicken")
            .with("freshWorld",true).with("creditsRun",true).with("count",2)
            .with("privateFurnace",true).with("cleanupAfter",true);
        assert_eq!(choose_fuel(&s,"minecraft:chicken",2),None);
        assert_eq!(rescue_fuel(&s).unwrap().0,2);
        for flag in ["freshWorld","creditsRun","privateFurnace","cleanupAfter"] {
            assert!(StationJob::smelt(&s,&args.clone().with(flag,false)).is_err());
        }
        for fault in ["custom","last_pick","contact","healthy","food","dimension","wool_set"] {
            let mut bad=s.clone();
            match fault {
                "custom"=>bad.inventory[4].as_mut().unwrap().plain_pick=false,
                "last_pick"=>bad.inventory[5]=None,
                "contact"=>bad.hurt_time=2,
                "healthy"=>bad.food=18,
                "food"=>bad.inventory[6]=Some(Item::new("bread",1)),
                "dimension"=>bad.dimension="minecraft:overworld".into(),
                _=>bad.inventory[3].as_mut().unwrap().count=3,
            }
            assert!(StationJob::smelt(&bad,&args).is_err(),"{fault}");
        }
        let mut ws=Workshop::default();
        ws.start("job-1","furnace.smelt",&args,&s,&b.sim.world).unwrap();
        for _ in 0..1200 {
            let out=ws.tick(&snapshot(&mut b),&b.sim.world);
            b.step(&out.controls.unwrap_or_default());
            if let Some((_,ok,r))=out.finished {
                assert!(ok,"{r}");
                let done=snapshot(&mut b);
                for (id,n) in [("furnace",2),("chicken",1),("cooked_chicken",2),("stick",0),
                    ("white_wool",0),("wooden_pickaxe",0),("diamond_pickaxe",1)] {
                    assert_eq!(done.count(id),n,"{id}");
                }
                assert_eq!(b.opened,1);
                assert!(b.stations.is_empty());
                return;
            }
        }
        panic!("recovery batch did not finish");
    }

    #[test]
    fn mixed_iron_partial_stack_recovers_furnace_and_preserves_handles() {
        let (mut b, args) = mixed_iron_bench();
        assert_eq!(mixed_fuel_capacity(&b.snapshot(), "minecraft:raw_iron"), 4);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", args).unwrap();
        let (ok, r) = b.run(&mut ws, 2500);
        assert!(ok, "{r}");
        let s = b.snapshot();
        assert_eq!(s.count("iron_ingot"), 4);
        assert_eq!(s.count("raw_iron"), 4);
        assert_eq!(s.count("stick"), 2);
        assert_eq!(s.count("poplar_planks") + s.count("spruce_planks"), 0);
        assert_eq!(s.count("furnace"), 1);
        assert!(b.stations.is_empty());
        assert_eq!(b.opened, 1);
    }

    #[test]
    fn mixed_iron_only_when_private_automatic_and_useful() {
        let (mut b, args) = mixed_iron_bench();
        let s = b.snapshot();
        assert_eq!(mixed_fuel_capacity(&s, "raw_gold"), 0);
        for a in [args.clone().with("fuel", "spruce_planks"),
                  args.clone().with("cleanupAfter", false), args.clone().with("privateFurnace", false),
                  args.clone().with("count", 3)] {
            assert!(StationJob::smelt(&s, &a).unwrap().mixed.is_none());
        }
        b.sim.inventory[4] = None;
        assert_eq!(mixed_fuel_capacity(&b.snapshot(), "raw_iron"), 0);
        b.sim.give(4, "minecraft:coal", 1);
        assert_eq!(mixed_fuel_capacity(&b.snapshot(), "raw_iron"), 0);
    }

    #[test]
    fn mixed_iron_rejects_foreign_contents_without_extraction() {
        let (mut b, args) = mixed_iron_bench();
        let s = b.snapshot();
        for (slot, id) in [(0, "raw_gold"), (1, "coal"), (2, "gold_ingot")] {
            let mut j = StationJob::smelt(&s, &args).unwrap();
            let mut m = MenuView { kind: "minecraft:furnace".into(), container: 3,
                slots: vec![None; 39], carried: None };
            m.slots[slot] = Some(Item::new(&normalize(id), 1));
            assert!(matches!(j.mixed_tick(&s, &m), Step::Wait));
            assert_eq!(j.phase, "closing");
            assert!(!j.break_owned);
            assert_eq!(j.failure.as_deref(), Some("mixed_furnace_contents_changed"));
        }
    }

    #[test]
    fn occupied_furnace_contents_are_preserved() {
        let mut b = Bench::new();
        let p = BlockPos::new(2, 64, 0);
        b.sim.world.set(p, "minecraft:furnace[facing=north,lit=false]");
        b.furnaces.insert(p, ([Some(Item::new("minecraft:raw_gold", 3)), None, None], 0, 0));
        b.sim.give(1, "minecraft:raw_iron", 1);
        b.sim.give(2, "minecraft:coal", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "furnace.smelt", Json::parse(r#"{"input":"raw_iron","output":"iron_ingot"}"#).unwrap()).unwrap();
        let (ok, r) = b.run(&mut ws, 400);
        assert!(!ok);
        assert_eq!(r.s("failure"), Some("furnace_occupied_contents_preserved"));
        assert!(b.screen.is_none(), "occupied furnace must close before failure");
        assert_eq!(b.furnaces[&p].0[0].as_ref().map(|i| i.count), Some(3));
        assert_eq!(b.snapshot().count("minecraft:raw_iron"), 1);
        assert_eq!(b.sim.world.state(p), "minecraft:furnace[facing=north,lit=false]");
    }

    #[test]
    fn station_open_then_leave_breaks_only_owned_stations() {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:crafting_table", 1);
        let mut ws = Workshop::default();
        start(&mut b, &mut ws, "station.open", Json::parse(r#"{"station":"crafting_table"}"#).unwrap()).unwrap();
        let (ok, r) = b.run(&mut ws, 300);
        assert!(ok, "{r}");
        assert_eq!(r.b("placedByHelper"), Some(true));
        assert_eq!(b.screen, Some(Screen::Table));
        assert_eq!(ws.ledger.owned.len(), 1);
        start(&mut b, &mut ws, "station.leave", Json::obj()).unwrap();
        let (ok, r) = b.run(&mut ws, 400);
        assert!(ok, "{r}");
        assert!(ws.ledger.owned.is_empty());
        assert_eq!(b.snapshot().count("minecraft:crafting_table"), 1);
    }
}
