//! Block classification for pathing, reflexes and mining. The game hands us block-state strings
//! (`minecraft:water[level=0]`); everything the planner needs is derived from the id and a few
//! properties. Where the adapter can answer exact collision shapes it may override `collision`.

use crate::geom::BlockPos;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fluid {
    None,
    Water { source: bool, level: u8 },
    Lava { source: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockInfo {
    /// Block id without namespace (`stone`, `oak_log`).
    pub id: String,
    /// Top of the collision shape in block units: 0 = no collision (air, grass, flowers),
    /// 1 = full, 0.5 = slab, 1.5 = fence/wall. Used for standing and stepping.
    pub collision: f32,
    pub fluid: Fluid,
    /// Touching or standing in it hurts (lava, fire, magma, cactus, berry bush, powder snow...).
    pub dangerous: bool,
    /// Standing *on* it hurts or is unsafe (magma, campfire) even when it is solid.
    pub unsafe_floor: bool,
    pub climbable: bool,
    /// Breaking it needs the given hardness (seconds-ish base); None = unbreakable (bedrock...).
    pub hardness: Option<f32>,
    /// Falls when unsupported (sand, gravel, concrete powder).
    pub falls: bool,
    /// Breaking it releases liquid or is otherwise a bad idea for the planner (spawner, chests).
    pub avoid_break: bool,
    /// The right tool class for breaking (pickaxe, axe, shovel, hoe, shears, sword).
    pub tool: Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Any,
    Pickaxe,
    Axe,
    Shovel,
    Hoe,
    Shears,
}

impl BlockInfo {
    pub fn air() -> Self {
        BlockInfo {
            id: "air".into(),
            collision: 0.0,
            fluid: Fluid::None,
            dangerous: false,
            unsafe_floor: false,
            climbable: false,
            hardness: Some(0.0),
            falls: false,
            avoid_break: false,
            tool: Tool::Any,
        }
    }
    pub fn is_air(&self) -> bool {
        self.id == "air" || self.id == "cave_air" || self.id == "void_air"
    }
    /// Nothing to collide with and nothing harmful: the body may occupy this cell.
    pub fn passable(&self) -> bool {
        self.collision <= 0.0 && !self.dangerous && !matches!(self.fluid, Fluid::Lava { .. })
    }
    /// Has a top the player can stand on.
    pub fn standable(&self) -> bool {
        self.collision >= 0.5 && !self.unsafe_floor && !self.dangerous
    }
    pub fn full(&self) -> bool {
        self.collision >= 1.0 && self.collision < 1.25
    }
    pub fn is_water(&self) -> bool {
        matches!(self.fluid, Fluid::Water { .. })
    }
    pub fn is_lava(&self) -> bool {
        matches!(self.fluid, Fluid::Lava { .. })
    }
    pub fn breakable(&self) -> bool {
        self.hardness.is_some() && !self.avoid_break && self.fluid == Fluid::None
    }
}

/// Read access to the loaded world. `None` means the position is not loaded (unknown).
pub trait BlockView {
    fn block(&self, pos: BlockPos) -> Option<BlockInfo>;
    /// World build limits, for clamping searches.
    fn min_y(&self) -> i32 {
        -64
    }
    fn max_y(&self) -> i32 {
        320
    }
    /// The full block state string (`minecraft:furnace[facing=north,lit=true]`) when the view
    /// can give it.
    fn state_string(&self, _pos: BlockPos) -> Option<String> {
        None
    }
}

fn strip(state: &str) -> (&str, &str) {
    let s = state.strip_prefix("minecraft:").unwrap_or(state);
    match s.find('[') {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

fn prop<'a>(props: &'a str, key: &str) -> Option<&'a str> {
    let inner = props.trim_start_matches('[').trim_end_matches(']');
    inner.split(',').find_map(|kv| {
        let mut it = kv.splitn(2, '=');
        let k = it.next()?.trim();
        let v = it.next()?.trim();
        (k == key).then_some(v)
    })
}

const NO_COLLISION_SUFFIX: &[&str] = &[
    "_sapling", "_flower", "_tulip", "_button", "_pressure_plate", "_carpet", "_torch", "_sign", "_banner",
    "_coral", "_coral_fan", "_mushroom", "_rail", "_vines", "_bush",
];
const NO_COLLISION: &[&str] = &[
    "air", "cave_air", "void_air", "short_grass", "tall_grass", "grass", "fern", "large_fern", "dead_bush",
    "dandelion", "poppy", "blue_orchid", "allium", "azure_bluet", "oxeye_daisy", "cornflower",
    "lily_of_the_valley", "sunflower", "lilac", "rose_bush", "peony", "torch", "wall_torch", "redstone_wire", "rail",
    "redstone_torch", "lever", "tripwire", "tripwire_hook", "snow", "string", "seagrass", "tall_seagrass",
    "kelp", "kelp_plant", "sugar_cane", "wheat", "carrots", "potatoes", "beetroots", "nether_wart",
    "vine", "ladder", "glow_lichen", "sculk_vein", "hanging_roots", "spore_blossom", "light", "structure_void",
    "cobweb", "water", "lava", "bubble_column", "nether_portal", "end_portal", "pink_petals", "leaf_litter",
    "moss_carpet", "pale_moss_carpet", "small_dripleaf", "cave_vines", "cave_vines_plant", "firefly_bush",
    "short_dry_grass", "tall_dry_grass", "bush", "wildflowers",
    // These occupy the walking cell, never the supporting floor. Avoid
    // matching all *_roots: mangrove roots have full collision.
    "nether_sprouts", "crimson_roots", "warped_roots", "crimson_fungus", "warped_fungus",
    "twisting_vines_plant", "weeping_vines_plant",
];
const DANGEROUS: &[&str] = &[
    "lava", "fire", "soul_fire", "magma_block", "cactus", "sweet_berry_bush", "powder_snow", "campfire",
    "soul_campfire", "wither_rose", "cobweb", "pointed_dripstone",
];
const UNBREAKABLE: &[&str] = &[
    "bedrock", "barrier", "end_portal_frame", "end_portal", "nether_portal", "command_block",
    "chain_command_block", "repeating_command_block", "structure_block", "jigsaw", "light", "end_gateway",
    "reinforced_deepslate",
];
const AVOID_BREAK: &[&str] = &[
    "spawner", "trial_spawner", "vault", "chest", "trapped_chest", "barrel", "ender_chest", "shulker_box",
    "furnace", "blast_furnace", "smoker", "crafting_table", "beacon", "bed", "respawn_anchor", "budding_amethyst",
];

fn hardness(id: &str) -> Option<f32> {
    if UNBREAKABLE.contains(&id) {
        return None;
    }
    Some(match id {
        "obsidian" | "crying_obsidian" => 50.0,
        "ancient_debris" => 30.0,
        "ender_chest" => 22.5,
        "anvil" | "chipped_anvil" | "damaged_anvil" => 5.0,
        "deepslate" | "cobbled_deepslate" | "polished_deepslate" => 3.5,
        id if id.contains("deepslate") && id.ends_with("_ore") => 4.5,
        id if id.ends_with("_ore") => 3.0,
        "iron_block" | "diamond_block" | "emerald_block" | "netherite_block" | "gold_block" => 5.0,
        "stone" | "andesite" | "diorite" | "granite" | "tuff" | "calcite" => 1.5,
        "cobblestone" | "mossy_cobblestone" | "bricks" | "stone_bricks" => 2.0,
        "netherrack" => 0.4,
        "end_stone" => 3.0,
        "sandstone" | "red_sandstone" => 0.8,
        "dirt" | "grass_block" | "coarse_dirt" | "podzol" | "mycelium" | "rooted_dirt" | "mud" | "farmland"
        | "dirt_path" => 0.6,
        "sand" | "red_sand" | "gravel" | "soul_sand" | "soul_soil" | "clay" | "snow_block" => 0.6,
        "snow" => 0.1,
        "glass" | "glass_pane" | "glowstone" => 0.3,
        id if id.ends_with("_leaves") => 0.2,
        id if id.ends_with("_log") || id.ends_with("_wood") || id.ends_with("_stem") || id.ends_with("_hyphae") => 2.0,
        id if id.ends_with("_planks") => 2.0,
        id if id.ends_with("_wool") => 0.8,
        id if id.ends_with("_concrete") => 1.8,
        id if id.ends_with("_concrete_powder") => 0.5,
        id if id.ends_with("_terracotta") || id == "terracotta" => 1.25,
        "ice" | "packed_ice" => 0.5,
        "blue_ice" => 2.8,
        id if NO_COLLISION.contains(&id) => 0.0,
        _ => 1.5,
    })
}

fn tool_for(id: &str) -> Tool {
    if id.ends_with("_log")
        || id.ends_with("_wood")
        || id.ends_with("_planks")
        || id.ends_with("_stem")
        || id.contains("fence")
        || id == "crafting_table"
        || id == "chest"
        || id == "barrel"
        || id == "bookshelf"
    {
        Tool::Axe
    } else if matches!(
        id,
        "dirt" | "grass_block" | "coarse_dirt" | "podzol" | "mycelium" | "rooted_dirt" | "mud" | "farmland"
            | "dirt_path" | "sand" | "red_sand" | "gravel" | "soul_sand" | "soul_soil" | "clay" | "snow_block"
            | "snow" | "powder_snow"
    ) || id.ends_with("_concrete_powder")
    {
        Tool::Shovel
    } else if id.ends_with("_leaves") || id == "hay_block" || id.contains("sculk") || id == "moss_block" {
        Tool::Hoe
    } else if id == "cobweb" || id.ends_with("_wool") {
        Tool::Shears
    } else if id == "netherrack" || hardness(id).unwrap_or(0.0) >= 0.8 || id.contains("stone") || id.ends_with("_ore") {
        Tool::Pickaxe
    } else {
        Tool::Any
    }
}

/// Classify a block-state string such as `minecraft:oak_slab[type=bottom,waterlogged=false]`.
pub fn classify(state: &str) -> BlockInfo {
    let (id, props) = strip(state);
    let id_owned = id.to_string();
    let mut fluid = Fluid::None;
    if id == "water" || id == "bubble_column" {
        let level: u8 = prop(props, "level").and_then(|v| v.parse().ok()).unwrap_or(0);
        fluid = Fluid::Water { source: level == 0, level };
    } else if id == "lava" {
        let level: u8 = prop(props, "level").and_then(|v| v.parse().ok()).unwrap_or(0);
        fluid = Fluid::Lava { source: level == 0 };
    } else if prop(props, "waterlogged") == Some("true") || matches!(id, "seagrass" | "tall_seagrass" | "kelp" | "kelp_plant") {
        fluid = Fluid::Water { source: true, level: 0 };
    }
    let no_collision = NO_COLLISION.contains(&id) || NO_COLLISION_SUFFIX.iter().any(|s| id.ends_with(s));
    let collision: f32 = if no_collision {
        0.0
    } else if id.ends_with("_slab") {
        match prop(props, "type") {
            Some("bottom") => 0.5,
            _ => 1.0,
        }
    } else if id.contains("fence") || id.ends_with("_wall") || (id.ends_with("_gate") && prop(props, "open") != Some("true")) {
        1.5
    } else if id.ends_with("_door") || id.ends_with("_trapdoor") {
        // Doors are walk-through for the player when open; closed doors block.
        if prop(props, "open") == Some("true") { 0.0 } else if id.ends_with("_trapdoor") { 0.2 } else { 1.0 }
    } else if id == "farmland" || id == "dirt_path" {
        0.9375
    } else if id.ends_with("_carpet") || id == "snow" {
        0.0
    } else if matches!(id, "soul_sand" | "mud") {
        0.875
    } else if id.ends_with("_bed") {
        0.5625
    } else if id == "chest" || id == "trapped_chest" || id == "ender_chest" {
        0.875
    } else if id.ends_with("_pressure_plate") {
        0.0
    } else {
        1.0
    };
    let dangerous = DANGEROUS.contains(&id) || (id.ends_with("campfire") && prop(props, "lit") != Some("false"));
    BlockInfo {
        collision,
        fluid,
        dangerous,
        unsafe_floor: matches!(id, "magma_block" | "campfire" | "soul_campfire" | "powder_snow" | "pointed_dripstone"),
        climbable: matches!(id, "ladder" | "vine" | "scaffolding" | "twisting_vines" | "weeping_vines" | "cave_vines"
            | "twisting_vines_plant" | "weeping_vines_plant" | "cave_vines_plant"),
        hardness: hardness(id),
        falls: matches!(id, "sand" | "red_sand" | "gravel" | "suspicious_sand" | "suspicious_gravel")
            || id.ends_with("_concrete_powder"),
        avoid_break: AVOID_BREAK.contains(&id) || id.ends_with("_bed") || id.ends_with("shulker_box"),
        tool: tool_for(id),
        id: id_owned,
    }
}

/// Base mining speed of a tool item against a block's tool class (vanilla tiers; no enchants).
pub fn tool_speed(item: &str, tool: Tool) -> f32 {
    let item = item.strip_prefix("minecraft:").unwrap_or(item);
    let class_ok = match tool {
        Tool::Pickaxe => item.ends_with("_pickaxe"),
        Tool::Axe => item.ends_with("_axe"),
        Tool::Shovel => item.ends_with("_shovel"),
        Tool::Hoe => item.ends_with("_hoe"),
        Tool::Shears => item == "shears",
        Tool::Any => false,
    };
    if !class_ok {
        return 1.0;
    }
    if item == "shears" {
        return 15.0;
    }
    match item.split('_').next().unwrap_or("") {
        "wooden" => 2.0,
        "stone" => 4.0,
        "copper" => 5.0,
        "iron" => 6.0,
        "diamond" => 8.0,
        "netherite" => 9.0,
        "golden" => 12.0,
        _ => 1.0,
    }
}

/// Estimated ticks to break `info` with `item` (vanilla formula, on ground, no effects).
pub fn break_ticks(info: &BlockInfo, item: &str) -> Option<f32> {
    let hardness = info.hardness?;
    if hardness <= 0.0 {
        return Some(1.0);
    }
    let speed = tool_speed(item, info.tool);
    let correct = info.tool == Tool::Any || speed > 1.0 || !matches!(info.tool, Tool::Pickaxe);
    let per_tick = speed / hardness / if correct { 30.0 } else { 100.0 };
    Some((1.0 / per_tick).ceil())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classifies_common_blocks() {
        let w = classify("minecraft:water[level=0]");
        assert!(w.is_water() && w.passable() && !w.standable());
        let l = classify("minecraft:lava[level=2]");
        assert!(l.is_lava() && !l.passable() && l.dangerous);
        let s = classify("minecraft:oak_slab[type=bottom,waterlogged=false]");
        assert_eq!(s.collision, 0.5);
        assert!(classify("minecraft:stone").standable());
        assert!(classify("minecraft:short_grass").passable());
        assert!(classify("minecraft:oak_fence[east=true]").collision > 1.0);
        assert!(!classify("minecraft:bedrock").breakable());
        assert!(classify("minecraft:magma_block").unsafe_floor);
        assert!(classify("minecraft:gravel").falls);
    }
    #[test]
    fn vegetation_cannot_support_an_ascent_but_stems_and_mangrove_roots_can() {
        for id in ["nether_sprouts", "warped_roots", "crimson_roots", "hanging_roots",
            "warped_fungus", "crimson_fungus", "twisting_vines[age=3]", "twisting_vines_plant",
            "weeping_vines[age=1]", "weeping_vines_plant", "cave_vines_plant[berries=true]"]
        {
            let b = classify(&format!("minecraft:{id}"));
            assert!(b.passable() && !b.standable() && !b.full(), "{id}");
            assert_eq!(b.climbable, id.contains("vines"), "{id}");
        }
        for id in ["warped_nylium", "crimson_stem", "warped_stem", "warped_wart_block",
            "nether_wart_block", "mangrove_roots[waterlogged=false]", "muddy_mangrove_roots"]
        {
            let b = classify(id);
            assert!(b.full() && b.standable() && !b.passable(), "{id}");
        }
    }
    #[test]
    fn low_hardness_netherrack_still_requires_a_pick() {
        let b = classify("minecraft:netherrack");
        assert_eq!(b.tool, Tool::Pickaxe);
        assert_eq!(break_ticks(&b, "minecraft:diamond_pickaxe"), Some(2.));
        assert_eq!(break_ticks(&b, "minecraft:air"), Some(40.));
        let mut s = crate::snapshot::Snapshot::default();
        s.inventory = vec![Some(crate::snapshot::Item::new("cobblestone", 1)),
            Some(crate::snapshot::Item::new("diamond_pickaxe", 1))];
        assert_eq!(crate::inventory::best_tool_for(&s, &b), Some(1));
    }
    #[test]
    fn break_time_prefers_tools() {
        let stone = classify("minecraft:stone");
        let hand = break_ticks(&stone, "minecraft:air").unwrap();
        let pick = break_ticks(&stone, "minecraft:diamond_pickaxe").unwrap();
        assert!(pick < hand / 5.0, "{pick} vs {hand}");
        assert_eq!(break_ticks(&classify("minecraft:bedrock"), "minecraft:netherite_pickaxe"), None);
    }
}
