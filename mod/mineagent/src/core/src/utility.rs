//! Validated, non-blocking native equivalents of the fleet's menu and block tools.
//! A response with retry=true is a preparation tick. Only that state may be
//! replayed against a fresh snapshot. Submitted clicks and discards are final
//! for this call, and successful application still needs game observations.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{Aabb, BlockPos, Vec3, look_angles},
    interact,
    inventory::{is_throwaway, normalize, staging_slot},
    snapshot::{Action, Controls, Crosshair, InvOp, Item, MenuView, Snapshot},
};

#[rustfmt::skip]
pub const TOOLS:&[(&str,&str,&[&str],&[&str])]=&[
    ("inventory.close","Close the current inventory or container. Return any held cursor stack first when storage is full.",&[],&[]),
    ("inventory.select_hotbar","Select a hotbar slot, 0 through 8.",&["slot:integer"],&["slot"]),
    ("inventory.ensure_hotbar","Ready a carried item using a hotbar swap if needed. preferredSlot is 0 through 8.",&["item:string","preferredSlot:integer"],&["item"]),
    ("inventory.transfer","Quick-move stacks in an open container, direction to_player or to_container. Optional exact item and maxStacks 1-128.",&["direction:string","item:string","maxStacks:integer"],&["direction"]),
    ("inventory.click","One menu click. PICKUP or QUICK_MOVE, or player-slot SWAP and THROW. Read inventory.get before and after.",&["slot:integer","action:string","button:integer"],&["slot","action"]),
    ("inventory.drop_selected","Drop one selected item or the whole stack. Optional item must match the selected slot.",&["entireStack:boolean","item:string"],&[]),
    ("inventory.throw_away","Request an exact discard from ordinary storage and hotbar, 1-2304 items. Only guardTicks 0 is supported.",&["item:string","count:integer","guardTicks:integer"],&["item","count"]),
    ("world.use_block","Aim and use a reachable block in the main hand. Optional face up, down, north, south, west, east.",&["x:integer","y:integer","z:integer","face:string","hand:string"],&["x","y","z"]),
    ("world.place_block","Stage a building block and click a visible adjacent support. Confirm the target with world.get_block.",&["x:integer","y:integer","z:integer","item:string","preferredSlot:integer"],&["x","y","z","item"]),
];

type Response = Result<(Json, Controls), Json>;
fn err(code: &str, message: &str) -> Json {
    Json::obj().with("error", code).with("message", message)
}
fn bad(message: &str) -> Json {
    err("invalid_arguments", message)
}
fn active() -> Controls {
    Controls { active: true, ..Controls::idle() }
}
fn response(stage: &str, queued: bool, retry: bool) -> Json {
    Json::obj().with("stage", stage).with("queued", queued).with("retry", retry)
}
fn queued(stage: &str) -> Json {
    response(stage, true, false)
}
fn pending(stage: &str) -> Json {
    response(stage, false, true)
}
fn ops(moves: Vec<InvOp>) -> Controls {
    Controls { inventory: moves, ..active() }
}
fn number(a: &Json, key: &str, min: i32, max: i32, default: Option<i32>) -> Result<i32, Json> {
    match a.get(key) {
        Some(Json::Num(x)) if x.is_finite() && x.fract() == 0. && *x >= min as f64 && *x <= max as f64 => Ok(*x as i32),
        None if default.is_some() => Ok(default.unwrap_or_default()),
        _ => Err(bad(&format!("{key} must be an integer in {min}..={max}"))),
    }
}
fn name(a: &Json) -> Result<String, Json> {
    let Some(name) = a.s("item") else { return Err(bad("item is required")) };
    let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-');
    let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
    if name.len() > 256
        || namespace.is_empty()
        || path.is_empty()
        || !namespace.bytes().all(valid)
        || !path.bytes().all(|c| valid(c) || c == b'/')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || matches!(path, "air" | "cave_air" | "void_air")
    {
        return Err(bad("Expected a non-air item identifier"));
    }
    Ok(normalize(name))
}
fn destination(a: &Json) -> Result<Option<u8>, Json> {
    a.get("preferredSlot").map(|_| number(a, "preferredSlot", 0, 8, None).map(|n| n as u8)).transpose()
}

pub fn command(tool: &str, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Option<(Json, Controls)> {
    let spec = TOOLS.iter().find(|t| t.0 == tool)?;
    let result = (|| -> Response {
        let args = a.as_object().ok_or_else(|| bad("arguments must be an object"))?;
        if args.keys().any(|k| !spec.2.iter().any(|field| field.split_once(':').is_some_and(|(id, _)| id == k))) {
            return Err(bad("Unrecognized argument. Check the tool schema."));
        }
        if !s.in_world {
            return Err(err("not_in_world", "A loaded world is required"));
        }
        if s.dead {
            return Err(err("dead", "Wait until the player is alive"));
        }
        if s.selected > 8 {
            return Err(err("invalid_snapshot", "The selected hotbar slot is unavailable"));
        }
        if let Some(m) = &s.menu {
            let layout = if m.kind == "inventory" {
                m.container == 9 && m.slots.len() == 46
            } else {
                m.container <= 220 && m.slots.len() == m.container + 36
            };
            if !layout {
                return Err(err("unsupported_menu", "Unknown mapping between menu and player slots"));
            }
            if m.carried.is_some() && !matches!(tool, "inventory.click" | "inventory.close") {
                return Err(err("cursor_occupied", "Place the cursor stack in a compatible slot first"));
            }
        } else if s.screen_open {
            return Err(err("screen_open", "A non-inventory screen is open"));
        }
        match tool {
            "inventory.close" => close(s),
            "inventory.select_hotbar" => {
                let slot = number(a, "slot", 0, 8, None)? as u8;
                Ok((queued("select").with("selected", slot), Controls { select: Some(slot), ..active() }))
            }
            "inventory.ensure_hotbar" => ready(s, &name(a)?, destination(a)?),
            "inventory.click" => click(a, s),
            "inventory.transfer" => transfer(a, s),
            "inventory.drop_selected" => drop_selected(a, s),
            "inventory.throw_away" => discard(a, s),
            "world.use_block" | "world.place_block" => world_action(tool, a, s, w),
            _ => unreachable!(),
        }
    })();
    Some(result.unwrap_or_else(|e| (e, Controls::idle())))
}

fn close(s: &Snapshot) -> Response {
    let Some(menu) = &s.menu else {
        return Ok((response("already_closed", false, false).with("closed", true), Controls::idle()));
    };
    if menu.carried.is_some() && menu.slots[menu.container..menu.container + 36].iter().all(Option::is_some) {
        return Err(err("cursor_occupied", "Return the carried stack to a compatible slot before closing"));
    }
    Ok((queued("close").with("menuType", menu.kind.as_str()), Controls { actions: vec![Action::CloseScreen], ..active() }))
}

// Inverse of the adapter's player inventory to menu mapping. Never interpret
// the crafting grid, output or a storage container slot as a player index.
fn index(m: &MenuView, slot: usize) -> Option<usize> {
    if m.kind == "inventory" {
        match slot {
            5..=8 => return Some(44 - slot),
            45 => return Some(40),
            _ => {}
        }
    }
    match slot.checked_sub(m.container)? {
        i @ 0..=26 => Some(i + 9),
        i @ 27..=35 => Some(i - 27),
        _ => None,
    }
}

fn click(a: &Json, s: &Snapshot) -> Response {
    let action = a.s("action").ok_or_else(|| bad("action is required"))?.to_ascii_uppercase();
    let slot = number(a, "slot", 0, s.menu.as_ref().map_or(45, |m| m.slots.len() as i32 - 1), None)? as usize;
    let button = number(a, "button", 0, 40, Some(0))? as u8;
    match action.as_str() {
        "PICKUP" | "QUICK_MOVE" | "THROW" if button <= 1 => {}
        "SWAP" if button <= 8 || button == 40 => {}
        "PICKUP" | "QUICK_MOVE" | "THROW" | "SWAP" => return Err(bad("Unsupported button for this click action")),
        _ => return Err(bad("Expected PICKUP, QUICK_MOVE, SWAP or THROW")),
    }
    let Some(m) = &s.menu else {
        // A delayed destructive raw click could hit a different stack. Only
        // allow it against an observed menu and never queue an implicit retry.
        if action == "THROW" {
            return Err(err(
                "no_container",
                "Inspect an open menu before a raw THROW. Use inventory.throw_away for a named discard.",
            ));
        }
        return Ok((pending("open_inventory"), Controls { actions: vec![Action::OpenInventory], ..active() }));
    };
    if m.carried.is_some() && action != "PICKUP" {
        return Err(err("cursor_occupied", "Only PICKUP is available with a cursor stack"));
    }
    let op = match action.as_str() {
        "PICKUP" => InvOp::ClickMenu { slot, right: button == 1 },
        "QUICK_MOVE" => InvOp::QuickMoveMenu { slot },
        "SWAP" | "THROW" => {
            let i = index(m, slot).ok_or_else(|| err("unsupported_slot", "This action requires a player inventory slot"))?;
            if action == "SWAP" {
                InvOp::Swap { index: i, hotbar: button }
            } else {
                let item = m.slot(slot).ok_or_else(|| err("empty_slot", "The requested slot is empty"))?;
                if s.item(i) != Some(item) {
                    return Err(err("inventory_changed", "Refresh the inventory before discarding"));
                }
                InvOp::Throw { index: i, all: button == 1 }
            }
        }
        _ => unreachable!(),
    };
    Ok((queued("click").with("action", action).with("button", button).with("slot", slot), ops(vec![op])))
}

fn ready(s: &Snapshot, id: &str, preferred: Option<u8>) -> Response {
    let slot = (0..36)
        .filter(|&i| s.item(i).is_some_and(|it| it.id == id && it.count > 0 && it.durability_left() != Some(0)))
        .min_by_key(|&i| (i != s.selected as usize, i >= 9, i))
        .ok_or_else(|| err("item_not_found", "The requested item is absent or unusable"))?;
    if slot < 9 {
        if slot == s.selected as usize {
            return Ok((response("ready", false, false).with("selected", slot).with("item", id), Controls::idle()));
        }
        let result = pending("select");
        return Ok((result.with("selected", slot).with("item", id), Controls { select: Some(slot as u8), ..active() }));
    }
    let hotbar = preferred.unwrap_or_else(|| staging_slot(s));
    Ok((pending("swap").with("selected", hotbar).with("item", id), ops(vec![InvOp::Swap { index: slot, hotbar }])))
}

// Reserve each candidate's space once. A second quick-move may not reuse
// capacity already budgeted for the first. The game still decides whether
// components and menu-specific slot rules permit the transfer.
fn reserve(dest: &mut [Option<Item>], incoming: &Item) -> bool {
    let mut left = incoming.count;
    let cap = match incoming.short() {
        "ender_pearl" | "egg" | "snowball" | "bucket" | "honey_bottle" => 16,
        "potion" | "splash_potion" | "lingering_potion" | "saddle" | "water_bucket" | "lava_bucket" | "milk_bucket"
        | "mushroom_stew" | "beetroot_soup" | "rabbit_stew" => 1,
        id if incoming.max_damage > 0 || id.ends_with("shulker_box") || id.ends_with("_bed") => 1,
        _ => 64u32,
    };
    for it in dest.iter_mut().flatten() {
        if it.id == incoming.id && it.damage == incoming.damage && it.enchantments == incoming.enchantments {
            let moved = left.min(cap.saturating_sub(it.count));
            it.count += moved;
            left -= moved;
            if left == 0 {
                return true;
            }
        }
    }
    if let Some(empty) = dest.iter_mut().find(|slot| slot.is_none()) {
        *empty = Some(Item { count: left, ..incoming.clone() });
        return true;
    }
    false
}

fn transfer(a: &Json, s: &Snapshot) -> Response {
    let direction = a.s("direction").ok_or_else(|| bad("direction is required"))?;
    let to_player = match direction {
        "to_player" => true,
        "to_container" => false,
        _ => return Err(bad("Expected to_player or to_container")),
    };
    let filter = a.get("item").map(|_| name(a)).transpose()?;
    let max = number(a, "maxStacks", 1, 128, Some(128))? as usize;
    let m = s
        .menu
        .as_ref()
        .filter(|m| m.kind != "inventory" && m.container > 0)
        .ok_or_else(|| err("no_container", "Open a container first"))?;
    let source = if to_player { 0..m.container } else { m.container..m.slots.len() };
    let dest = if to_player { m.container..m.slots.len() } else { 0..m.container };
    if m.is_crafting() && !to_player {
        return Err(err("unsupported_menu", "Use a crafting recipe or an explicit slot click for the crafting grid"));
    }
    let mut available = m.slots[dest].to_vec();
    let mut moves = Vec::new();
    let mut blocked = None;
    for slot in source {
        let Some(it) = m.slot(slot).filter(|i| filter.as_ref().is_none_or(|id| i.id == *id)) else { continue };
        // Quick-move in a crafting result slot could manufacture and consume
        // additional items. Use the crafting job for that operation.
        if m.is_crafting() && slot == 0 {
            continue;
        }
        if !reserve(&mut available, it) {
            blocked = Some(it.to_json());
            break;
        }
        moves.push(InvOp::QuickMoveMenu { slot });
        if moves.len() >= max {
            break;
        }
    }
    let mut result = response("transfer", !moves.is_empty(), false)
        .with("direction", direction)
        .with("filter", filter)
        .with("stacksRequested", moves.len());
    if let Some(block) = blocked {
        if moves.is_empty() {
            result = err(
                if to_player { "inventory_full" } else { "container_full" },
                "The destination cannot hold the full stack",
            )
            .with("stacksRequested", 0)
        }
        result.set("blockedStack", block);
    }
    let c = if moves.is_empty() { Controls::idle() } else { ops(moves) };
    Ok((result, c))
}

fn drop_selected(a: &Json, s: &Snapshot) -> Response {
    let entire = match a.get("entireStack") {
        None => false,
        Some(Json::Bool(b)) => *b,
        _ => return Err(bad("entireStack must be boolean")),
    };
    let it = s.held().filter(|it| it.count > 0).ok_or_else(|| err("empty_slot", "Selected slot is empty"))?;
    if a.get("item").is_some() && name(a)? != it.id {
        return Err(err("item_mismatch", "Selected stack no longer matches"));
    }
    checked_stack(s, s.selected as usize, it)?;
    Ok((
        queued("drop")
            .with("item", &it.id)
            .with("countBefore", it.count)
            .with("requestedCount", if entire { it.count } else { 1 }),
        ops(vec![InvOp::Throw { index: s.selected as usize, all: entire }]),
    ))
}

fn checked_stack(s: &Snapshot, i: usize, it: &Item) -> Result<(), Json> {
    if let Some(m) = &s.menu {
        let slot = if i < 9 { m.container + 27 + i } else { m.container + i - 9 };
        if m.slot(slot) != Some(it) {
            return Err(err("inventory_changed", "Menu and player inventory disagree. Refresh before discarding."));
        }
    }
    Ok(())
}

fn discard(a: &Json, s: &Snapshot) -> Response {
    let id = name(a)?;
    let count = number(a, "count", 1, 2304, None)? as u32;
    if number(a, "guardTicks", 0, 1200, Some(0))? != 0 {
        return Err(err(
            "unsupported_guard",
            "Automatic pickup guards are unavailable. Set guardTicks to 0 for one exact discard.",
        ));
    }
    let mut remaining = count;
    let mut moves = Vec::new();
    for i in (9..36).chain(0..9) {
        let Some(it) = s.item(i).filter(|i| i.id == id && i.count > 0) else { continue };
        checked_stack(s, i, it)?;
        if it.count <= remaining {
            moves.push(InvOp::Throw { index: i, all: true });
            remaining -= it.count;
        } else {
            moves.extend((0..remaining).map(|_| InvOp::Throw { index: i, all: false }));
            remaining = 0;
        }
        if remaining == 0 {
            break;
        }
    }
    if remaining != 0 {
        return Err(err("insufficient_items", "Requested quantity exceeds matching storage and hotbar items"));
    }
    Ok((
        queued("discard")
            .with("item", &id)
            .with("countBefore", s.count(&id))
            .with("requestedCount", count)
            .with("clicks", moves.len())
            .with("pickupGuardActive", false),
        ops(moves),
    ))
}

const FACES: [(&str, [i32; 3]); 6] = [
    ("up", interact::UP),
    ("north", [0, 0, -1]),
    ("south", [0, 0, 1]),
    ("west", [-1, 0, 0]),
    ("east", [1, 0, 0]),
    ("down", [0, -1, 0]),
];

// The SDK provides item identifiers but no BlockItem test. Use known building
// materials and stations rather than right-clicking arbitrary usable items.
fn building_item(id: &str) -> bool {
    let Some(id) = id.strip_prefix("minecraft:") else { return false };
    is_throwaway(id)
        || matches!(
            id,
            "crafting_table"
                | "chest"
                | "trapped_chest"
                | "barrel"
                | "furnace"
                | "blast_furnace"
                | "smoker"
                | "ender_chest"
                | "anvil"
                | "stonecutter"
                | "loom"
                | "smithing_table"
                | "cartography_table"
                | "brewing_stand"
                | "grindstone"
                | "sand"
                | "red_sand"
                | "gravel"
                | "glass"
                | "bricks"
                | "stone_bricks"
                | "mossy_cobblestone"
                | "smooth_stone"
                | "obsidian"
                | "crying_obsidian"
                | "torch"
                | "soul_torch"
                | "lantern"
                | "soul_lantern"
                | "ladder"
                | "scaffolding"
                | "cobweb"
                | "hay_block"
                | "bookshelf"
                | "shulker_box"
                | "grass_block"
                | "coarse_dirt"
                | "rooted_dirt"
                | "terracotta"
                | "clay"
                | "glowstone"
                | "sea_lantern"
                | "moss_block"
                | "slime_block"
                | "honey_block"
                | "soul_sand"
                | "soul_soil"
                | "snow_block"
                | "ice"
                | "packed_ice"
                | "blue_ice"
        )
        || [
            "_planks",
            "_log",
            "_wood",
            "_stem",
            "_hyphae",
            "_wool",
            "_concrete",
            "_terracotta",
            "_bricks",
            "_slab",
            "_stairs",
            "_fence",
            "_stained_glass",
            "_shulker_box",
            "_leaves",
            "_carpet",
            "_block",
            "_tiles",
            "_ore",
        ]
        .iter()
        .any(|suffix| id.ends_with(suffix))
}

fn point(p: BlockPos, face: [i32; 3]) -> Vec3 {
    p.center().add(Vec3::new(face[0] as f64, face[1] as f64, face[2] as f64).scale(0.501))
}
fn visible(s: &Snapshot, w: &dyn BlockView, p: BlockPos, face: [i32; 3]) -> bool {
    let at = point(p, face);
    let reach = if s.block_reach > 0. { s.block_reach.min(8.) } else { 4.5 };
    (s.eye().sub(at).dot(at.sub(p.center())) > 0.)
        && at.distance(s.eye()) <= reach
        && crate::combat::line_of_sight(w, s.eye(), at)
}

fn world_action(tool: &str, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Response {
    let placing = tool == "world.place_block";
    let target = BlockPos::new(
        number(a, "x", -29_999_984, 29_999_984, None)?,
        number(a, "y", w.min_y(), w.max_y().saturating_sub(1), None)?,
        number(a, "z", -29_999_984, 29_999_984, None)?,
    );
    if placing && s.menu.as_ref().is_some_and(|m| m.kind == "inventory") {
        // A hotbar swap can open the adapter's temporary inventory. Yield
        // one tick to let it finish the swap and close its own screen.
        return Ok((pending("wait_inventory"), active()));
    }
    if s.screen_open || s.menu.is_some() {
        return Err(err("screen_open", "Close the inventory before interacting with the world"));
    }
    if !s.pos.is_finite() || !interact::reachable(s, target) || s.eye().distance(target.center()) > 9.0 {
        return Err(err("out_of_reach", "Move within interaction distance first"));
    }
    let block = w.block(target).ok_or_else(|| err("not_loaded", "Target block unavailable"))?;
    let (pos, side, face) = if placing {
        let id = name(a)?;
        let preferred = destination(a)?;
        if !building_item(&id) {
            return Err(err("not_placeable", "Expected a supported building material or station"));
        }
        if !block.is_air() {
            return Err(err("target_occupied", "An empty target block is required"));
        }
        let bounds = Aabb::block(target);
        if bounds.intersects(&Aabb::entity(s.pos, 0.6, 1.8))
            || s.entities.iter().any(|e| e.alive && e.short_kind() != "item" && bounds.intersects(&e.aabb()))
        {
            return Err(err("target_obstructed", "A player or entity occupies the target"));
        }
        let support = FACES
            .into_iter()
            .find_map(|(side, face)| {
                let p = target.offset(-face[0], -face[1], -face[2]);
                let b = w.block(p)?;
                (b.full() && b.fluid == Fluid::None && !b.dangerous && !b.unsafe_floor && visible(s, w, p, face))
                    .then_some((p, side, face))
            })
            .ok_or_else(|| err("no_support", "No reachable solid support face is visible"))?;
        if s.held().is_none_or(|it| it.id != id || it.count == 0) {
            return ready(s, &id, preferred);
        }
        support
    } else {
        if a.get("hand").is_some() && a.s("hand") != Some("main") {
            return Err(bad("Only main-hand use is supported"));
        }
        if block.is_air() {
            return Err(err("empty_target", "Target is air"));
        }
        let requested = if a.get("face").is_some() {
            Some(
                a.s("face")
                    .filter(|name| FACES.iter().any(|(id, _)| id == name))
                    .ok_or_else(|| bad("Expected up, down, north, south, east or west"))?,
            )
        } else {
            None
        };
        let Some((side, face)) =
            FACES.into_iter().find(|(id, f)| requested.is_none_or(|req| req == *id) && visible(s, w, target, *f))
        else {
            return Err(err("occluded", "Requested face is out of reach or obstructed"));
        };
        (target, side, face)
    };
    let hit = matches!(s.crosshair,Some(Crosshair::Block{pos:p,face:f}) if p==pos && f==face);
    let mut c = active();
    c.sneak = placing;
    // Keep the verified rotation when clicking. Turning after the pick could
    // redirect the click to a different block or side on the next game tick.
    if hit {
        c.use_click = true;
    } else {
        let (yaw, pitch) = look_angles(s.eye(), point(pos, face));
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
    }
    let mut response = if c.use_click { queued("use") } else { pending("aim") };
    response.set("target", target.arr());
    response.set("support", pos.arr());
    response.set("face", side);
    if placing {
        response.set("item", name(a)?);
        response.set("selectedHotbarSlot", s.selected)
    }
    Ok((response, c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;
    fn sim() -> Sim {
        Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5))
    }
    fn menu(lead: usize) -> MenuView {
        MenuView { kind: "minecraft:generic_9x3".into(), container: lead, slots: vec![None; lead + 36], carried: None }
    }
    fn run(s: &Snapshot, tool: &str, args: Json) -> (Json, Controls) {
        command(tool, &args, s, &GridWorld::flat()).unwrap()
    }
    fn fail(s: &Snapshot, tool: &str, args: Json, code: &str) {
        let (reply, c) = run(s, tool, args);
        assert_eq!(reply.s("error"), Some(code), "{tool}: {reply}");
        assert_eq!(c, Controls::idle())
    }
    fn item(name: &str) -> Json {
        Json::obj().with("item", name)
    }
    fn xyz(x: i32, y: i32, z: i32) -> Json {
        Json::obj().with("x", x).with("y", y).with("z", z)
    }
    fn click(slot: i32, action: &str, button: i32) -> Json {
        Json::obj().with("slot", slot).with("action", action).with("button", button)
    }
    #[test]
    fn dispatch_rejects_offline_dead_and_invalid_arguments() {
        assert_eq!(TOOLS.len(), 9);
        assert!(command("world.scan_blocks", &Json::obj(), &Snapshot::default(), &GridWorld::flat()).is_none());
        let mut s = sim().snapshot();
        for (tool, _, _, _) in TOOLS {
            fail(&Snapshot::default(), tool, Json::obj(), "not_in_world");
            s.dead = true;
            fail(&s, tool, Json::obj(), "dead");
            s.dead = false;
            fail(&s, tool, Json::obj().with("badKey", true), "invalid_arguments");
        }
    }
    #[test]
    fn hotbar_slot_range_is_integer_only() {
        let s = sim().snapshot();
        for slot in 0..=8 {
            let (r, c) = run(&s, "inventory.select_hotbar", Json::obj().with("slot", slot));
            assert_eq!(c.select, Some(slot as u8));
            assert_eq!(r.b("retry"), Some(false))
        }
        for slot in [
            Json::from(-1),
            Json::from(9),
            Json::from(2.5),
            Json::from("4"),
            Json::Num(f64::NAN),
            Json::Bool(true),
            Json::Null,
        ] {
            fail(&s, "inventory.select_hotbar", Json::obj().with("slot", slot), "invalid_arguments");
        }
    }
    #[test]
    fn stage_swap_then_select_once_and_reuse_the_slot() {
        let mut sim = sim();
        sim.give(14, "minecraft:dirt", 3);
        sim.give(7, "minecraft:apple", 4);
        let a = item("dirt").with("preferredSlot", 7);
        for stage in ["swap", "select", "ready"] {
            let (r, c) = run(&sim.snapshot(), "inventory.ensure_hotbar", a.clone());
            assert_eq!(r.s("stage"), Some(stage), "{r}");
            assert_eq!(r.b("retry"), Some(stage != "ready"));
            sim.apply(&c)
        }
        assert_eq!(sim.selected, 7);
        assert_eq!(sim.snapshot().held().unwrap().short(), "dirt");
        assert_eq!(sim.snapshot().item(14).unwrap().short(), "apple");
        fail(&sim.snapshot(), "inventory.ensure_hotbar", item("stone"), "item_not_found");
        fail(&sim.snapshot(), "inventory.ensure_hotbar", item("dirt").with("preferredSlot", 9), "invalid_arguments");
        for id in ["", "air", "x::y", "/wrong", "a b", "../x", "aws:b/../c"] {
            fail(&sim.snapshot(), "inventory.ensure_hotbar", item(id), "invalid_arguments");
        }
    }
    #[test]
    fn cursor_is_never_dropped_to_close_a_full_bag() {
        let mut s = sim().snapshot();
        let mut m = menu(27);
        m.carried = Some(Item::new("bread", 2));
        m.slots[27..].fill(Some(Item::new("stone", 64)));
        s.menu = Some(m);
        fail(&s, "inventory.close", Json::obj(), "cursor_occupied");
        fail(&s, "inventory.click", click(1, "SWAP", 4), "cursor_occupied");
        assert_eq!(
            run(&s, "inventory.click", click(1, "PICKUP", 1)).1.inventory,
            vec![InvOp::ClickMenu { slot: 1, right: true }]
        );
        s.menu.as_mut().unwrap().slots[30] = None;
        assert_eq!(run(&s, "inventory.close", Json::obj()).1.actions, vec![Action::CloseScreen]);
        s.menu = None;
        assert_eq!(run(&s, "inventory.close", Json::obj()).1, Controls::idle());
    }
    #[test]
    fn slot_mappings_are_exact_for_multiple_container_sizes() {
        for size in [3, 5, 9, 10, 27, 54] {
            let m = menu(size);
            for i in 0..size {
                assert_eq!(index(&m, i), None)
            }
            for i in 0..36 {
                assert_eq!(index(&m, i + size), Some((i + 9) % 36))
            }
            assert_eq!(index(&m, size + 36), None);
        }
        let m = MenuView { kind: "inventory".into(), container: 9, slots: vec![None; 46], carried: None };
        for slot in 0..5 {
            assert_eq!(index(&m, slot), None)
        }
        assert_eq!(index(&m, 5), Some(39));
        assert_eq!(index(&m, 8), Some(36));
        assert_eq!(index(&m, 45), Some(40));
    }
    #[test]
    fn click_validates_slot_before_open_and_maps_swaps_in_a_chest() {
        let mut s = sim().snapshot();
        let (r, c) = run(&s, "inventory.click", click(36, "PICKUP", 1));
        assert_eq!(r.b("retry"), Some(true));
        assert_eq!(c.actions, vec![Action::OpenInventory]);
        fail(&s, "inventory.click", click(36, "THROW", 1), "no_container");
        s.menu = Some(menu(27));
        fail(&s, "inventory.click", click(1, "SWAP", 1), "unsupported_slot");
        for a in [
            click(-999, "THROW", 1),
            click(63, "PICKUP", 0),
            click(0, "CLONE", 0),
            click(1, "SWAP", 9),
            click(2, "PICKUP", 2),
            click(54, "THROW", 40),
        ] {
            fail(&s, "inventory.click", a, "invalid_arguments")
        }
        assert_eq!(
            run(&s, "inventory.click", click(54, "swap", 40)).1.inventory,
            vec![InvOp::Swap { index: 0, hotbar: 40 }]
        );
        assert_eq!(
            run(&s, "inventory.click", click(0, "QUICK_MOVE", 0)).1.inventory,
            vec![InvOp::QuickMoveMenu { slot: 0 }]
        );
        s.menu.as_mut().unwrap().container = usize::MAX;
        fail(&s, "inventory.click", click(2, "SWAP", 1), "unsupported_menu")
    }
    #[test]
    fn both_transfer_directions_obey_filter_and_limit() {
        let mut s = sim().snapshot();
        let mut m = menu(27);
        for i in [3, 7, 11, 31, 62] {
            m.slots[i] = Some(Item::new("stone", 5))
        }
        m.slots[0] = Some(Item::new("cobblestone", 5));
        s.menu = Some(m);
        for (direction, expected) in [("to_player", [3, 7]), ("to_container", [31, 62])] {
            let (r, c) = run(&s, "inventory.transfer", item("stone").with("direction", direction).with("maxStacks", 2));
            assert_eq!(r.i("stacksRequested"), Some(2));
            assert_eq!(c.inventory, expected.map(|slot| InvOp::QuickMoveMenu { slot }));
        }
        s.menu.as_mut().unwrap().slots[27..].fill(Some(Item::new("dirt", 64)));
        let a = item("stone").with("direction", "to_player");
        fail(&s, "inventory.transfer", a.clone(), "inventory_full");
        for n in [-1, 0, 129] {
            fail(&s, "inventory.transfer", a.clone().with("maxStacks", n), "invalid_arguments")
        }
        fail(&s, "inventory.transfer", a.with("direction", "to_nowhere"), "invalid_arguments");
    }
    #[test]
    fn two_transfers_cannot_spend_the_same_last_slot() {
        let mut s = sim().snapshot();
        let mut m = menu(27);
        m.slots[27..].fill(Some(Item::new("dirt", 64)));
        m.slots[30] = Some(Item::new("stone", 62));
        m.slots[0] = Some(Item::new("stone", 2));
        m.slots[1] = Some(Item::new("stone", 2));
        s.menu = Some(m);
        let a = item("stone").with("direction", "to_player");
        let (r, c) = run(&s, "inventory.transfer", a.clone());
        assert_eq!(c.inventory, vec![InvOp::QuickMoveMenu { slot: 0 }]);
        assert_eq!(r.get("blockedStack").unwrap().i("count"), Some(2));
        s.menu.as_mut().unwrap().slots[30] = Some(Item::new("stone", 63));
        fail(&s, "inventory.transfer", a, "inventory_full");
    }
    #[test]
    fn raw_throw_requires_a_consistent_observed_player_slot() {
        let mut s = sim().snapshot();
        let mut m = menu(27);
        m.slots[55] = Some(Item::new("stone", 2));
        s.menu = Some(m);
        let a = click(55, "THROW", 1);
        fail(&s, "inventory.click", a.clone(), "inventory_changed");
        s.inventory[1] = Some(Item::new("stone", 2));
        let (r, c) = run(&s, "inventory.click", a);
        assert_eq!(c.inventory, vec![InvOp::Throw { index: 1, all: true }]);
        assert_eq!(r.b("retry"), Some(false));
    }
    #[test]
    fn repeated_partial_discards_never_exceed_requested_count() {
        let mut sim = sim();
        for i in 0..36 {
            sim.give(i, "dirt", 64)
        }
        let s = sim.snapshot();
        for n in 1..=2304 {
            let (r, c) = run(&s, "inventory.throw_away", item("dirt").with("count", n));
            assert_eq!(r.b("retry"), Some(false));
            let actual = c
                .inventory
                .iter()
                .map(|op| match op {
                    InvOp::Throw { index, all } if *index < 36 => {
                        if *all {
                            64
                        } else {
                            1
                        }
                    }
                    _ => panic!("unexpected operation"),
                })
                .sum::<i32>();
            assert_eq!(actual, n)
        }
    }
    #[test]
    fn drop_selected_checks_identity_and_rejects_coercions() {
        let mut sim = sim();
        sim.give(0, "dirt", 18);
        for (all, n) in [(false, 1), (true, 18)] {
            let (r, c) = run(&sim.snapshot(), "inventory.drop_selected", item("dirt").with("entireStack", all));
            assert_eq!(r.i("requestedCount"), Some(n));
            assert_eq!(c.inventory, vec![InvOp::Throw { index: 0, all }]);
            assert_eq!(r.b("retry"), Some(false))
        }
        fail(&sim.snapshot(), "inventory.drop_selected", item("apple"), "item_mismatch");
        fail(&sim.snapshot(), "inventory.drop_selected", Json::obj().with("entireStack", "true"), "invalid_arguments");
        let mut s = sim.snapshot();
        s.menu = Some(menu(27));
        fail(&s, "inventory.drop_selected", Json::obj(), "inventory_changed");
    }
    #[test]
    fn discard_is_preflighted_before_any_move_and_uses_storage_first() {
        let mut sim = sim();
        sim.give(0, "stone", 8);
        sim.give(9, "cobblestone", 6);
        sim.give(13, "stone", 4);
        sim.give(40, "stone", 1);
        let s = sim.snapshot();
        let a = item("stone").with("count", 6);
        let (r, c) = run(&s, "inventory.throw_away", a.clone());
        assert_eq!(r.b("retry"), Some(false));
        assert_eq!(
            c.inventory,
            vec![
                InvOp::Throw { index: 13, all: true },
                InvOp::Throw { index: 0, all: false },
                InvOp::Throw { index: 0, all: false }
            ]
        );
        fail(&s, "inventory.throw_away", a.clone().with("count", 13), "insufficient_items");
        for n in [-1, 0, 2305] {
            fail(&s, "inventory.throw_away", a.clone().with("count", n), "invalid_arguments")
        }
        fail(&s, "inventory.throw_away", a.with("guardTicks", 1), "unsupported_guard");
    }
    #[test]
    fn usage_requires_real_crosshair_including_face() {
        let mut sim = sim();
        let target = BlockPos::new(2, 64, 0);
        sim.world.set(target, "crafting_table");
        let a = xyz(2, 64, 0).with("face", "west");
        let mut s = sim.snapshot();
        for pick in [None, Some(Crosshair::Entity { id: 2 }), Some(Crosshair::Block { pos: target, face: interact::UP })] {
            s.crosshair = pick;
            let (r, c) = command("world.use_block", &a, &s, &sim.world).unwrap();
            assert_eq!(r.b("retry"), Some(true), "{r}");
            assert!(!c.use_click);
            sim.apply(&c);
        }
        let (r, c) = command("world.use_block", &a, &sim.snapshot(), &sim.world).unwrap();
        assert!(c.use_click && r.b("retry") == Some(false), "{r}");
        for invalid in [a.clone().with("hand", "off"), a.clone().with("face", "diagonal"), a.clone().with("y", 64.2)] {
            assert!(command("world.use_block", &invalid, &s, &sim.world).unwrap().0.s("error").is_some())
        }
        sim.world.set(BlockPos::new(1, 65, 0), "bedrock");
        assert_eq!(command("world.use_block", &a, &s, &sim.world).unwrap().0.s("error"), Some("occluded"));
    }
    #[test]
    fn place_from_storage_and_observe_exact_target_and_count() {
        let mut sim = sim();
        sim.give(15, "cobblestone", 3);
        let a = xyz(2, 64, 0).with("item", "cobblestone").with("preferredSlot", 6);
        let mut clicks = 0;
        for _ in 0..8 {
            let (r, c) = command("world.place_block", &a, &sim.snapshot(), &sim.world).unwrap();
            assert!(r.s("error").is_none(), "{r}");
            clicks += c.use_click as u32;
            sim.apply(&c);
            if r.b("retry") == Some(false) {
                break;
            }
        }
        assert_eq!(clicks, 1);
        assert_eq!(sim.world.state(BlockPos::new(2, 64, 0)), "minecraft:cobblestone");
        assert_eq!(sim.snapshot().count("cobblestone"), 2);
        assert_eq!(sim.selected, 6);
        assert_eq!(
            command("world.place_block", &a, &sim.snapshot(), &sim.world).unwrap().0.s("error"),
            Some("target_occupied")
        );
    }
    #[test]
    fn placement_rejects_missing_support_overlaps_and_unusable_items() {
        let mut sim = sim();
        sim.give(0, "stone", 3);
        let mut s = sim.snapshot();
        for (a, code) in [
            (xyz(0, 64, 0).with("item", "stone"), "target_obstructed"),
            (xyz(2, 65, 0).with("item", "stone"), "no_support"),
            (xyz(2, 64, 0).with("item", "apple"), "not_placeable"),
            (xyz(2, 64, 0).with("item", "dirt"), "item_not_found"),
            (xyz(22, 64, 0).with("item", "dirt"), "out_of_reach"),
            (xyz(2, -65, 0).with("item", "stone"), "invalid_arguments"),
        ] {
            fail(&s, "world.place_block", a, code)
        }
        s.entities.push(EntityInfo {
            kind: "minecraft:cow".into(),
            pos: Vec3::new(2.5, 64., 0.5),
            alive: true,
            ..Default::default()
        });
        fail(&s, "world.place_block", xyz(2, 64, 0).with("item", "stone"), "target_obstructed");
    }
    #[test]
    fn brain_submits_placement_once_then_releases_inputs() {
        let mut sim = sim();
        sim.give(14, "dirt", 2);
        let mut brain = crate::brain::Brain::new("qa", "test".into());
        let target = xyz(2, 64, 0).with("item", "dirt");
        let r = brain.call("world.place_block", &target, &sim.snapshot(), &sim.world);
        assert_eq!(r.b("retry"), Some(true), "{r}");
        let busy = brain.call("inventory.drop_selected", &Json::obj(), &sim.snapshot(), &sim.world);
        assert_eq!(busy.s("error"), Some("busy"));
        let mut clicks = 0;
        for _ in 0..20 {
            let c = brain.tick(&sim.snapshot(), &sim.world);
            clicks += c.use_click as u32;
            sim.apply(&c);
        }
        assert_eq!(clicks, 1);
        assert_eq!(sim.placed, 1);
        assert_eq!(sim.snapshot().count("dirt"), 1);
        assert_eq!(brain.events.events.iter().filter(|e| e.kind == "action_submitted").count(), 1);
    }
    #[test]
    fn cancellation_before_verified_crosshair_does_not_send_a_click() {
        let mut sim = sim();
        sim.give(0, "dirt", 2);
        let mut brain = crate::brain::Brain::new("qa", "test".into());
        let a = xyz(2, 64, 0).with("item", "dirt");
        let r = brain.call("world.place_block", &a, &sim.snapshot(), &sim.world);
        assert_eq!(r.s("stage"), Some("aim"), "{r}");
        let c = brain.tick(&sim.snapshot(), &sim.world);
        sim.apply(&c);
        brain.call("agent.stop", &Json::obj(), &sim.snapshot(), &sim.world);
        for _ in 0..16 {
            let c = brain.tick(&sim.snapshot(), &sim.world);
            assert!(!c.use_click);
            sim.apply(&c);
        }
        assert_eq!(sim.placed, 0);
    }
    #[test]
    fn obstructed_action_times_out_without_using_an_item() {
        let mut sim = sim();
        sim.give(0, "dirt", 2);
        let mut brain = crate::brain::Brain::new("qa", "test".into());
        let a = xyz(2, 64, 0).with("item", "dirt");
        let r = brain.call("world.place_block", &a, &sim.snapshot(), &sim.world);
        assert_eq!(r.s("stage"), Some("aim"), "{r}");
        for _ in 0..20 {
            let mut s = sim.snapshot();
            s.crosshair = Some(Crosshair::Entity { id: 122 });
            let c = brain.tick(&s, &sim.world);
            assert!(!c.use_click);
            sim.apply(&c);
        }
        assert_eq!(sim.placed, 0);
        assert_eq!(brain.events.events.iter().filter(|e| e.kind == "action_failed").count(), 1);
    }
}
