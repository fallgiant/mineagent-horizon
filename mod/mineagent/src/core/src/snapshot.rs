//! What the brain sees each tick and what it asks the game to do. Adapters (the native mod's
//! ClientHost reader, or a test simulator) fill a `Snapshot` and apply `Controls`.

use crate::geom::{Aabb, BlockPos, Vec3};
use crate::json::Json;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// Namespaced id, `minecraft:diamond_sword`.
    pub id: String,
    pub count: u32,
    pub damage: u32,
    pub max_damage: u32,
    /// Food nutrition when edible (0 otherwise).
    pub nutrition: u32,
    pub saturation: f32,
    /// No component overrides or provenance flags. Required for disposing of spoil.
    pub plain_stack: bool,
    /// Cheap pick with no component overrides beyond damage. Native adapters
    /// must clear this when extra metadata is present, including custom names.
    pub plain_pick: bool,
    /// Ordinary mining tool with no component overrides beyond wear.
    pub plain_tool: bool,
    /// Enchantments as `id:level`.
    pub enchantments: Vec<(String, u32)>,
}

impl Item {
    pub fn new(id: &str, count: u32) -> Self {
        let id = if id.contains(':') { id.to_string() } else { format!("minecraft:{id}") };
        let mut item = Item { id, count, plain_stack: true, ..Default::default() };
        item.plain_pick = matches!(item.short(), "wooden_pickaxe" | "stone_pickaxe");
        item.plain_tool = ["_pickaxe", "_axe", "_shovel", "_hoe"].iter().any(|suffix| item.short().ends_with(suffix));
        item.max_damage = crate::inventory::default_max_damage(&item.id);
        item.nutrition = crate::inventory::food_value(&item.id).map(|f| f.0).unwrap_or(0);
        item.saturation = crate::inventory::food_value(&item.id).map(|f| f.1).unwrap_or(0.0);
        item
    }
    pub fn short(&self) -> &str {
        self.id.strip_prefix("minecraft:").unwrap_or(&self.id)
    }
    pub fn durability_left(&self) -> Option<u32> {
        (self.max_damage > 0).then(|| self.max_damage.saturating_sub(self.damage))
    }
    pub fn enchant(&self, id: &str) -> u32 {
        self.enchantments.iter().find(|(e, _)| e.ends_with(id)).map(|(_, l)| *l).unwrap_or(0)
    }
    pub fn to_json(&self) -> Json {
        let mut j = Json::obj().with("item", self.id.as_str()).with("count", self.count);
        if self.max_damage > 0 {
            j.set("damage", self.damage);
            j.set("maxDamage", self.max_damage);
        }
        j
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityInfo {
    pub id: i32,
    pub uuid: String,
    /// `minecraft:zombie`, `minecraft:player`...
    pub kind: String,
    pub name: Option<String>,
    pub pos: Vec3,
    pub vel: Vec3,
    pub width: f64,
    pub height: f64,
    pub health: Option<f32>,
    pub max_health: Option<f32>,
    pub alive: bool,
    pub is_player: bool,
    pub hostile: bool,
    /// Holding a raised shield.
    pub blocking: bool,
    /// Client-visible living item use. Absent when no mob metadata was observed.
    pub using_item: Option<bool>,
    pub main_hand: Option<String>,
    pub on_ground: bool,
    pub gliding: bool,
    /// The mob's current attack target, when the client knows it.
    pub targeting_me: bool,
    /// A creeper's fuse is lit.
    pub fuse_lit: bool,
    pub hurt_time: u32,
    pub custom_named: bool,
    pub tamed: bool,
}

impl EntityInfo {
    pub fn aabb(&self) -> Aabb {
        Aabb::entity(self.pos, self.width.max(0.1), self.height.max(0.1))
    }
    pub fn eye(&self) -> Vec3 {
        self.pos.add(Vec3::new(0.0, self.height * 0.85, 0.0))
    }
    pub fn short_kind(&self) -> &str {
        self.kind.strip_prefix("minecraft:").unwrap_or(&self.kind)
    }
    pub fn to_json(&self, me: Vec3) -> Json {
        Json::obj()
            .with("id", self.id)
            .with("uuid", self.uuid.as_str())
            .with("type", self.kind.as_str())
            .with("name", self.name.clone())
            .with("pos", self.pos.arr())
            .with("distance", (self.pos.distance(me) * 100.0).round() / 100.0)
            .with("health", self.health)
            .with("hostile", self.hostile)
            .with("blocking", self.blocking)
            .with("usingItem", self.using_item)
            .with("player", self.is_player)
    }
}

/// Inventory indices follow vanilla `Inventory`: 0-8 hotbar, 9-35 main, 36-39 armor
/// (feet, legs, chest, head), 40 offhand.
pub const HOTBAR: std::ops::Range<usize> = 0..9;
pub const MAIN: std::ops::Range<usize> = 0..36;
pub const ARMOR_FEET: usize = 36;
pub const ARMOR_HEAD: usize = 39;
pub const OFFHAND: usize = 40;
pub const INVENTORY_SIZE: usize = 41;

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLine {
    pub sender_uuid: Option<String>,
    pub sender_name: Option<String>,
    pub text: String,
    pub system: bool,
    /// A private message (`/msg`) to us.
    pub whisper: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub tick: u64,
    pub millis: u64,
    pub in_world: bool,
    pub screen_open: bool,
    pub screen: Option<String>,
    pub dimension: String,
    /// From a fresh same-dimension client frame. Both default to false.
    pub integrated: bool,
    pub fleet_lab: bool,
    /// Fresh local End dragon phase, absent when untracked.
    pub dragon_phase: Option<u8>,
    /// Unmodified level clock modulo 24,000. None on a stale or missing player frame.
    pub day_time: Option<u32>,
    /// Dimension and weather/time rule only. Does not check bed geometry or nearby mobs.
    pub can_sleep_now: Option<bool>,
    /// Current bed head. None means awake only when day_time was observed this tick.
    pub sleeping_head: Option<BlockPos>,
    pub player_name: String,
    pub player_uuid: String,
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub eye_height: f64,
    pub on_ground: bool,
    pub health: f32,
    pub max_health: f32,
    pub absorption: f32,
    pub food: u32,
    pub saturation: f32,
    pub air: i32,
    pub max_air: i32,
    pub in_water: bool,
    pub eye_in_water: bool,
    pub in_lava: bool,
    pub on_fire: bool,
    pub gliding: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    pub fall_distance: f32,
    pub hurt_time: u32,
    pub dead: bool,
    pub creative: bool,
    pub selected: u8,
    pub inventory: Vec<Option<Item>>,
    pub using_item: bool,
    pub blocking: bool,
    /// Attack strength 0..1 (1 = fully charged).
    pub attack_strength: f32,
    /// Ticks for a full attack recharge with the held item.
    pub attack_delay: f32,
    /// True only for a fresh client observation, including a confirmed dismount.
    pub vehicle_observed: bool,
    /// Confirmed unoccupied in this frame of the integrated world only.
    pub empty_boat_ids: Vec<i32>,
    pub vehicle: Option<String>,
    pub vehicle_id: Option<i32>,
    /// Mounted boat yaw in degrees, independent of the player's camera.
    pub vehicle_yaw: Option<f32>,
    pub entities: Vec<EntityInfo>,
    /// Chat received since the last tick.
    pub chat: Vec<ChatLine>,
    /// Server's view of block hits since last tick: positions that became air (for clearance evidence).
    pub block_updates: Vec<(BlockPos, String)>,
    pub difficulty: u8,
    /// Players in the tab list: (uuid, name).
    pub players: Vec<(String, String)>,
    /// The entity that last hurt us (from the damage event), if known.
    pub attacker: Option<i32>,
    /// Damage taken since the last tick.
    pub damage_taken: f32,
    /// Ticks the selected item stays on cooldown (ender pearls, shields after an axe hit).
    pub offhand_cooldown: bool,
    /// Entity reach (interaction range attribute), 3.0 in vanilla survival.
    pub entity_reach: f64,
    /// Block reach (block interaction range), 4.5 in vanilla survival.
    pub block_reach: f64,
    /// What the crosshair is on (the game's own pick, with its reach and occlusion).
    pub crosshair: Option<Crosshair>,
    /// The open container menu, if any (not the player's own inventory while playing).
    pub menu: Option<MenuView>,
    /// Adapter still owns an open inventory or a click awaiting synchronization.
    pub inventory_pending: bool,
    /// Crafting recipes in force (crafting type only), cached by the adapter per world.
    pub recipes: std::sync::Arc<Vec<RecipeInfo>>,
    /// Refusals of last tick's `Controls::actions`, as the adapter saw them.
    pub action_errors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Crosshair {
    /// A block and the hit face's normal, e.g. `[0, 1, 0]` for its top.
    Block { pos: BlockPos, face: [i32; 3] },
    Entity { id: i32 },
}

/// An open container menu in menu-slot order. `container` counts the leading slots that are
/// not the player's inventory (furnace: 3, crafting table: 10, chest: 27 ...).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuView {
    /// Menu type id (`minecraft:furnace`, `minecraft:crafting`, `minecraft:generic_9x3`), or
    /// `inventory` for the player's own inventory screen.
    pub kind: String,
    pub slots: Vec<Option<Item>>,
    pub container: usize,
    pub carried: Option<Item>,
}

impl MenuView {
    pub fn slot(&self, i: usize) -> Option<&Item> {
        self.slots.get(i).and_then(|s| s.as_ref())
    }
    /// The first player-inventory slot of this menu holding `id`.
    pub fn player_slot_with(&self, id: &str) -> Option<usize> {
        (self.container..self.slots.len()).find(|i| self.slot(*i).is_some_and(|it| crate::inventory::normalize(&it.id) == id))
    }
    pub fn is_furnace(&self) -> bool {
        self.kind.ends_with("furnace") || self.kind.ends_with("smoker")
    }
    pub fn is_crafting(&self) -> bool {
        self.kind == "minecraft:crafting" || self.kind == "inventory"
    }
}

/// One crafting recipe: its id, output, the acceptable items of each ingredient (pattern
/// cells for shaped recipes) and the grid it needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecipeInfo {
    pub id: String,
    pub result: String,
    pub result_count: u32,
    pub ingredients: Vec<Vec<String>>,
    /// Shaped pattern size; (0, 0) for shapeless.
    pub width: u8,
    pub height: u8,
}

impl RecipeInfo {
    /// Fits the player's 2x2 inventory grid.
    pub fn fits_2x2(&self) -> bool {
        if self.width == 0 { self.ingredients.len() <= 4 } else { self.width <= 2 && self.height <= 2 }
    }
}

/// Client actions beyond keys and inventory clicks.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Place a recipe in the open crafting grid via the recipe book (`all` = Shift).
    PlaceRecipe { recipe: String, all: bool },
    /// Open the player's inventory screen (E).
    OpenInventory,
    /// Close whatever screen is open (Escape).
    CloseScreen,
}

impl Snapshot {
    pub fn eye(&self) -> Vec3 {
        self.pos.add(Vec3::new(0.0, if self.eye_height > 0.0 { self.eye_height } else { 1.62 }, 0.0))
    }
    pub fn feet(&self) -> BlockPos {
        // Stand on slabs / soul sand correctly: lift a hair before flooring.
        Vec3::new(self.pos.x, self.pos.y + 0.001, self.pos.z).block()
    }
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.inventory.get(index).and_then(|s| s.as_ref())
    }
    pub fn held(&self) -> Option<&Item> {
        self.item(self.selected as usize)
    }
    pub fn offhand(&self) -> Option<&Item> {
        self.item(OFFHAND)
    }
    /// Enemy type is static in the client. Only infer aggression for a
    /// potentially neutral mob when its own behavior or a known hit supports it.
    /// This does not limit explicit orders or precautionary route avoidance.
    pub fn automatic_threat(&self, e: &EntityInfo) -> bool {
        if !e.alive || !e.hostile || e.is_player || e.custom_named || e.tamed {
            return false;
        }
        if e.targeting_me || self.attacker == Some(e.id) {
            return true;
        }
        match e.short_kind() {
            "zombified_piglin" => false,
            "piglin" => !(36..40).any(|slot| self.item(slot).is_some_and(|i| {
                i.count > 0 && i.short() == ["golden_boots", "golden_leggings", "golden_chestplate", "golden_helmet"][slot - 36]
            })),
            // Only in the End is hostility populated from the synced anger flag.
            "enderman" => matches!(self.dimension.as_str(), "the_end" | "minecraft:the_end"),
            _ => true,
        }
    }
    pub fn entity(&self, id: i32) -> Option<&EntityInfo> {
        self.entities.iter().find(|e| e.id == id)
    }
    pub fn entity_by_uuid(&self, uuid: &str) -> Option<&EntityInfo> {
        self.entities.iter().find(|e| e.uuid.eq_ignore_ascii_case(uuid))
    }
    pub fn player_named(&self, name: &str) -> Option<&EntityInfo> {
        self.entities.iter().find(|e| e.is_player && e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }
    pub fn count(&self, id: &str) -> u32 {
        let id = crate::inventory::normalize(id);
        self.inventory.iter().flatten().filter(|i| i.id == id).map(|i| i.count).sum()
    }
}

/// Inventory actions, in menu-agnostic terms; the adapter maps inventory indices to the open
/// menu's slot ids and sends normal container clicks.
#[derive(Clone, Debug, PartialEq)]
pub enum InvOp {
    /// Swap an inventory index with a hotbar slot (number-key swap, button 0..8) or offhand (40).
    Swap { index: usize, hotbar: u8 },
    /// Shift-click an inventory index (armor equips, container transfer).
    QuickMove { index: usize },
    /// Shift-click a slot of the open container menu (not the player's inventory).
    QuickMoveMenu { slot: usize },
    /// Plain left/right click on a menu slot.
    ClickMenu { slot: usize, right: bool },
    /// Throw a stack (or one item) from an inventory index.
    Throw { index: usize, all: bool },
    /// Close the open screen.
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Controls {
    /// -1..1 forward/back and right/left (positive strafe = left, vanilla's `leftImpulse`).
    pub forward: f32,
    pub strafe: f32,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    /// Hold the attack mapping (mining).
    pub attack_hold: bool,
    /// One attack click this tick.
    pub attack_click: bool,
    pub use_hold: bool,
    pub use_click: bool,
    pub select: Option<u8>,
    pub inventory: Vec<InvOp>,
    pub chat: Vec<String>,
    /// Interact (right-click) a specific entity by id this tick.
    pub interact_entity: Option<i32>,
    /// Request a respawn from the death screen.
    pub respawn: bool,
    /// Recipe-book, screen and other client actions (applied in order).
    pub actions: Vec<Action>,
    /// Something is driving the player this tick (otherwise the adapter leaves input alone).
    pub active: bool,
}

impl Controls {
    pub fn idle() -> Self {
        Controls::default()
    }
    pub fn moving(&self) -> bool {
        self.forward != 0.0 || self.strafe != 0.0 || self.jump
    }
}
