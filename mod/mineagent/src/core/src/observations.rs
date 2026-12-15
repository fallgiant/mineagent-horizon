//! Bounded observations of the current tick. No client actions or blocking waits.
use crate::agent::EventStore;
use crate::blocks::{BlockInfo, BlockView, Fluid};
use crate::geom::{Aabb, BlockPos, Vec3, yaw_of};
use crate::inventory::normalize;
use crate::json::Json;
use crate::snapshot::{Crosshair, EntityInfo, INVENTORY_SIZE, Item, Snapshot};
use std::collections::{BTreeMap, BinaryHeap, HashSet};

#[rustfmt::skip]
pub const TOOLS: &[(&str, &str, &[&str], &[&str])] = &[
    ("inventory.get", "Current menu slots and cursor, or player inventory in menu order.", &[], &[]),
    ("inventory.summary", "Selected stack, free storage slots and player item totals.", &[], &[]),
    ("inventory.find", "Count an item by ID and map inventory slots to current menu slots (-1 if absent).", &["item:string"], &["item"]),
    ("world.get_block", "Inspect a loaded block, its state, fluid and movement properties.", &["x:integer","y:integer","z:integer"], &["x","y","z"]),
    ("world.scan_blocks", "Nearest loaded blocks in a box. Horizontal radius 1-32, vertical 1-16, maxResults 1-5000. Exact IDs, defaults to non-air.", &["radius:integer","verticalRadius:integer","blocks:array","maxResults:integer"], &[]),
    ("world.get_nearby_entities", "Nearest loaded entities within radius (1-128), optionally filtered by type substring. Up to 1000 results.", &["radius:number","typeContains:string","maxResults:integer"], &[]),
    ("world.get_players", "Connection player list with loaded positions when available.", &[], &[]),
    ("world.get_player_locator", "Bearings to loaded players only. Negative yaw is left, positive right.", &[], &[]),
    ("world.get_crosshair_target", "Current client block and face, entity, or miss.", &[], &[]),
    ("chat.read", "Read decision events including trusted chat without blocking. Omit afterId to start at latest, use 0 for retained history.", &["afterId:integer","limit:integer","includeContext:boolean"], &[]),
];

fn error(code: &str, message: &str) -> Json {
    Json::obj().with("error", code).with("message", message)
}
fn invalid(message: &str) -> Json {
    error("invalid_arguments", message)
}

pub fn query(
    tool: &str,
    a: &Json,
    s: &Snapshot,
    world: &dyn BlockView,
    events: &EventStore,
) -> Option<Json> {
    let ranges: &[(&str, i64, i64)] = match tool {
        "chat.read" => &[
            ("afterId", -1, i64::MAX),
            ("after", -1, i64::MAX),
            ("limit", 1, 200),
        ],
        "world.scan_blocks" => &[
            ("radius", 1, 32),
            ("verticalRadius", 1, 16),
            ("maxResults", 1, 5000),
        ],
        "world.get_nearby_entities" => &[("maxResults", 1, 1000)],
        _ => &[],
    };
    for &(key, min, max) in ranges {
        if a.get(key).is_some()
            && !a
                .f(key)
                .is_some_and(|v| v.fract() == 0. && v >= min as f64 && v <= max as f64)
        {
            return Some(invalid(&format!(
                "{key} must be an integer between {min} and {max}"
            )));
        }
    }
    if tool == "chat.read" {
        return Some(chat(a, s, events));
    }
    if !TOOLS.iter().any(|t| t.0 == tool) {
        return None;
    }
    if !s.in_world {
        return Some(error("not_in_world", "A loaded world is required"));
    }
    Some(match tool {
        "inventory.get" => menu(s),
        "inventory.summary" => summary(s),
        "inventory.find" => find(a, s),
        "world.get_block" => get_block(a, world),
        "world.scan_blocks" => scan(a, s, world),
        "world.get_nearby_entities" => nearby(a, s),
        "world.get_players" => players(s),
        "world.get_player_locator" => locator(s),
        "world.get_crosshair_target" => match s.crosshair {
            Some(Crosshair::Block { pos, face }) => Json::obj()
                .with("type", "block")
                .with("face", face)
                .with("block", block(world, pos)),
            Some(Crosshair::Entity { id }) => Json::obj()
                .with("type", "entity")
                .with("entityId", id)
                .with("entity", s.entity(id).map(|e| entity(e, s))),
            None => Json::obj().with("type", "miss"),
        },
        _ => return None,
    })
}

fn stack(item: Option<&Item>, slot: i32) -> Json {
    let mut out = Json::obj().with("slot", slot).with("empty", item.is_none());
    if let Some(i) = item {
        let mut ench = Json::obj();
        for (id, level) in i.enchantments.iter().take(64) {
            ench.set(id, *level);
        }
        out = out
            .with("item", &i.id)
            .with("count", i.count)
            .with("damage", i.damage)
            .with("maxDamage", i.max_damage)
            .with("durabilityLeft", i.durability_left())
            .with("enchanted", !i.enchantments.is_empty())
            .with("enchantments", ench)
            .with("nutrition", i.nutrition)
            .with("saturation", i.saturation);
    }
    out
}

// The normal player menu has five crafting slots, reversed armor, storage, hotbar and offhand.
fn menu_slot(s: &Snapshot, i: usize) -> Option<usize> {
    let m = s.menu.as_ref();
    let own = m.is_none_or(|m| m.kind == "inventory");
    let start = if own { 9 } else { m?.container };
    let slot = match i {
        0..=8 => start.checked_add(27 + i)?,
        9..=35 => start.checked_add(i - 9)?,
        36..=39 if own => 44 - i,
        40 if own => 45,
        _ => return None,
    };
    (slot < m.map_or(46, |m| m.slots.len())).then_some(slot)
}

fn menu(s: &Snapshot) -> Json {
    let m = s.menu.as_ref();
    let count = m.map_or(46, |m| m.slots.len());
    let mut slots = Json::arr();
    for slot in 0..count.min(256) {
        let index = (0..INVENTORY_SIZE).find(|&i| menu_slot(s, i) == Some(slot));
        let item = match m {
            Some(m) => m.slot(slot),
            None => index.and_then(|i| s.item(i)),
        };
        slots.push(
            stack(item, slot as i32)
                .with("inventorySlot", index)
                .with("containerIndex", slot)
                .with("known", m.is_some() || index.is_some()),
        );
    }
    Json::obj()
        .with("menuType", m.map_or("inventory", |m| m.kind.as_str()))
        .with("slotCount", count)
        .with("selectedHotbarSlot", s.selected)
        .with("carried", stack(m.and_then(|m| m.carried.as_ref()), -1))
        .with("slots", slots)
        .with("truncated", count > 256)
}

fn summary(s: &Snapshot) -> Json {
    let mut totals = BTreeMap::new();
    for i in s.inventory.iter().take(INVENTORY_SIZE).flatten() {
        *totals.entry(&i.id).or_insert(0u64) += u64::from(i.count);
    }
    let mut items = Json::arr();
    for (id, n) in &totals {
        items.push(Json::obj().with("item", *id).with("count", *n));
    }
    Json::obj()
        .with(
            "selected",
            Json::obj()
                .with("hotbarSlot", s.selected)
                .with("item", stack(s.held(), s.selected.into())),
        )
        .with("distinctItems", totals.len())
        .with("items", items)
        .with(
            "freeSlots",
            (0..36).filter(|&i| s.item(i).is_none()).count(),
        )
}

fn find(a: &Json, s: &Snapshot) -> Json {
    let Some(id) = a.s("item").filter(|v| !v.trim().is_empty()) else {
        return invalid("item is required");
    };
    let id = normalize(id);
    let mut count = 0u64;
    let mut slots = Json::arr();
    for i in 0..INVENTORY_SIZE {
        if let Some(it) = s.item(i).filter(|it| it.id == id) {
            count += u64::from(it.count);
            slots.push(
                Json::obj()
                    .with("inventorySlot", i)
                    .with("menuSlot", menu_slot(s, i).map_or(-1, |v| v as i64))
                    .with("count", it.count),
            );
        }
    }
    Json::obj()
        .with("item", id)
        .with("count", count)
        .with("slots", slots)
}

fn xyz(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}
fn describe(world: &dyn BlockView, p: BlockPos, b: &BlockInfo) -> Json {
    let fluid = match b.fluid {
        Fluid::None => "empty",
        Fluid::Water { .. } => "water",
        Fluid::Lava { .. } => "lava",
    };
    xyz(p)
        .with("block", normalize(&b.id))
        .with("state", world.state_string(p))
        .with("air", b.is_air())
        .with("fluid", fluid)
        .with(
            "fluidSource",
            matches!(
                b.fluid,
                Fluid::Water { source: true, .. } | Fluid::Lava { source: true }
            ),
        )
        .with("destroySpeed", b.hardness.unwrap_or(-1.0))
        .with("collisionHeight", b.collision)
        .with("passable", b.passable())
        .with("standable", b.standable())
        .with("dangerous", b.dangerous)
        .with("climbable", b.climbable)
        .with("falls", b.falls)
        .with("avoidBreak", b.avoid_break)
}
fn block(world: &dyn BlockView, p: BlockPos) -> Json {
    match world.block(p) {
        Some(b) => describe(world, p, &b),
        None => error("chunk_not_loaded", "Block unavailable in loaded world").with("pos", p.arr()),
    }
}
fn get_block(a: &Json, world: &dyn BlockView) -> Json {
    let coord = |key| {
        a.f(key)
            .filter(|v| v.fract() == 0. && *v >= -30_000_000. && *v <= 30_000_000.)
            .map(|v| v as i32)
    };
    let (Some(x), Some(y), Some(z)) = (coord("x"), coord("y"), coord("z")) else {
        return invalid("Expected integer x, y, z");
    };
    block(world, BlockPos::new(x, y, z))
}
fn results(key: &str, rows: Vec<Json>, count: usize) -> Json {
    Json::obj()
        .with("matchCount", count)
        .with("returned", rows.len())
        .with("truncated", count > rows.len())
        .with(key, Json::Arr(rows))
}
fn scan(a: &Json, s: &Snapshot, world: &dyn BlockView) -> Json {
    let r = a.i("radius").unwrap_or(8).clamp(1, 32) as i32;
    let h = a
        .i("verticalRadius")
        .unwrap_or(i64::from(r.min(8)))
        .clamp(1, 16) as i32;
    let max = a.i("maxResults").unwrap_or(512).clamp(1, 5000) as usize;
    let mut filter = HashSet::new();
    if let Some(ids) = a.get("blocks") {
        let Some(ids) = ids.as_array().filter(|v| v.len() <= 512) else {
            return invalid("blocks must be an array of up to 512 IDs");
        };
        for id in ids {
            let Some(id) = id
                .as_str()
                .filter(|v| !v.trim().is_empty() && v.len() <= 256)
            else {
                return invalid("Expected block IDs");
            };
            let id = normalize(id);
            filter.insert(id.strip_prefix("minecraft:").unwrap_or(&id).to_owned());
        }
    }
    let o = s.pos.block();
    let mut heap = BinaryHeap::new();
    let mut count = 0usize;
    for y in o.y.saturating_sub(h).max(world.min_y())
        ..=o.y.saturating_add(h).min(world.max_y().saturating_sub(1))
    {
        for x in o.x.saturating_sub(r)..=o.x.saturating_add(r) {
            for z in o.z.saturating_sub(r)..=o.z.saturating_add(r) {
                let p = BlockPos::new(x, y, z);
                let Some(b) = world.block(p) else { continue };
                let matched = if filter.is_empty() {
                    !b.is_air()
                } else {
                    filter.contains(&b.id)
                };
                if !matched {
                    continue;
                }
                count += 1;
                let candidate = (o.dist_sqr(p), p);
                if heap.len() < max {
                    heap.push(candidate)
                } else if let Some(mut far) = heap.peek_mut() {
                    if candidate < *far {
                        *far = candidate;
                    }
                }
            }
        }
    }
    let rows = heap
        .into_sorted_vec()
        .into_iter()
        .map(|(d, p)| block(world, p).with("distanceSquared", d))
        .collect();
    results("matches", rows, count).with("origin", xyz(o))
}

fn entity(e: &EntityInfo, s: &Snapshot) -> Json {
    e.to_json(s.pos)
        .with("x", e.pos.x)
        .with("y", e.pos.y)
        .with("z", e.pos.z)
        .with("velocity", e.vel.arr())
        .with("alive", e.alive)
        .with("onGround", e.on_ground)
        .with("maxHealth", e.max_health)
        .with("mainHand", e.main_hand.clone())
        .with("gliding", e.gliding)
        .with("targetingMe", e.targeting_me)
        .with("fuseLit", e.fuse_lit)
        .with("tamed", e.tamed)
        .with("customNamed", e.custom_named)
}
fn other(e: &EntityInfo, s: &Snapshot) -> bool {
    e.pos.is_finite() && (s.player_uuid.is_empty() || !e.uuid.eq_ignore_ascii_case(&s.player_uuid))
}
fn nearest<'a>(s: &'a Snapshot, filter: impl Fn(&EntityInfo) -> bool) -> Vec<&'a EntityInfo> {
    let mut rows: Vec<_> = s
        .entities
        .iter()
        .filter(|e| other(e, s) && filter(e))
        .collect();
    rows.sort_unstable_by(|a, b| {
        a.pos
            .distance_sqr(s.pos)
            .total_cmp(&b.pos.distance_sqr(s.pos))
            .then(a.id.cmp(&b.id))
    });
    rows
}
fn nearby(a: &Json, s: &Snapshot) -> Json {
    let radius = match a.get("radius") {
        None => 32.,
        Some(_) => match a.f("radius").filter(|v| (1.0..=128.0).contains(v)) {
            Some(r) => r,
            None => return invalid("radius must be between 1 and 128"),
        },
    };
    // Match the bridge's inflated player bounding box, including intersecting large entities.
    let body = Aabb::entity(
        s.pos,
        0.6,
        if s.gliding {
            0.6
        } else if s.sneaking {
            1.5
        } else {
            1.8
        },
    );
    let pad = Vec3::new(radius, radius, radius);
    let bounds = Aabb::new(body.min.sub(pad), body.max.add(pad));
    let max = a.i("maxResults").unwrap_or(200).clamp(1, 1000) as usize;
    let kind = a.s("typeContains").unwrap_or("").to_ascii_lowercase();
    let rows = nearest(s, |e| {
        bounds.intersects(&e.aabb()) && e.kind.contains(&kind)
    });
    results(
        "entities",
        rows.iter().take(max).map(|e| entity(e, s)).collect(),
        rows.len(),
    )
}

fn players(s: &Snapshot) -> Json {
    // Some adapters do not supply a tab list. Preserve the loaded roster in that case.
    let mut tab: Vec<_> = s
        .players
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    if tab.is_empty() {
        if !s.player_name.is_empty() {
            tab.push((&s.player_uuid, &s.player_name));
        }
        tab.extend(
            s.entities
                .iter()
                .filter(|e| e.is_player && other(e, s))
                .map(|e| (e.uuid.as_str(), e.name.as_deref().unwrap_or(""))),
        );
    }
    let total = tab.len();
    tab.sort_by_cached_key(|(_, name)| name.to_ascii_lowercase());
    let mut rows = Vec::new();
    for (uuid, name) in tab.into_iter().take(1000) {
        let own = if uuid.is_empty() {
            name.eq_ignore_ascii_case(&s.player_name)
        } else {
            uuid.eq_ignore_ascii_case(&s.player_uuid)
        };
        let pos = if own {
            Some(s.pos)
        } else if uuid.is_empty() {
            s.player_named(name).map(|e| e.pos)
        } else {
            s.entity_by_uuid(uuid)
                .filter(|e| e.is_player)
                .map(|e| e.pos)
        };
        rows.push(
            Json::obj()
                .with("name", name)
                .with("uuid", uuid)
                .with("ownPlayer", own)
                .with("loaded", pos.is_some())
                .with("pos", pos.map(|p| p.arr()))
                .with("latencyMs", Json::Null)
                .with("gameMode", Json::Null)
                .with("trusted", Json::Null),
        );
    }
    let n = rows.len();
    results("players", rows, total).with("count", n).with(
        "source",
        if s.players.is_empty() {
            "loaded"
        } else {
            "tab"
        },
    )
}

fn locator(s: &Snapshot) -> Json {
    let loaded = nearest(s, |e| e.is_player);
    let rows: Vec<_> = loaded
        .iter()
        .take(1000)
        .map(|e| {
            let delta = e.pos.sub(s.pos);
            let yaw = yaw_of(delta);
            let relative = (yaw - s.yaw + 180.).rem_euclid(360.) - 180.;
            let direction = match relative.abs() {
                d if d <= 8. => "ahead",
                d if d >= 172. => "behind",
                d if d > 100. => {
                    if relative < 0. {
                        "behind-left"
                    } else {
                        "behind-right"
                    }
                }
                _ => {
                    if relative < 0. {
                        "left"
                    } else {
                        "right"
                    }
                }
            };
            Json::obj()
                .with("name", e.name.clone())
                .with("uuid", &e.uuid)
                .with("loaded", true)
                .with("locatorType", "loaded_entity")
                .with("relativeYawDegrees", relative)
                .with("absoluteYawDegrees", yaw)
                .with("direction", direction)
                .with("approximateDistance", delta.length())
                .with("pos", e.pos.arr())
        })
        .collect();
    let n = rows.len();
    results("players", rows, loaded.len())
        .with("count", n)
        .with(
            "coordinateSemantics",
            "Loaded entities only. Server locator waypoints are unavailable.",
        )
        .with(
            "directionSemantics",
            "Negative relative yaw is left, positive is right.",
        )
}

fn chat(a: &Json, s: &Snapshot, events: &EventStore) -> Json {
    let requested = a.i("afterId").or_else(|| a.i("after")).unwrap_or(-1);
    let latest = events.cursor();
    let reset = requested >= 0 && requested as u64 > latest;
    let after = if requested < 0 {
        latest
    } else if reset {
        0
    } else {
        requested as u64
    };
    let limit = a.i("limit").unwrap_or(100).clamp(1, 200) as usize;
    let (rows, cursor) = events.since(after, false, limit);
    let more = events.has_decision_after(cursor);
    let mut out = Json::obj()
        .with("events", Json::Arr(rows))
        .with("cursor", if more { cursor } else { latest })
        .with("epoch", &events.epoch)
        .with("reset", reset)
        .with("oldestAvailableId", events.oldest())
        .with("truncated", after < events.oldest().saturating_sub(1))
        .with("hasMore", more)
        .with("streamMode", "attention")
        .with("loopState", "continue");
    if a.b("includeContext") == Some(true) {
        let mut context = Json::obj().with("available", s.in_world);
        if s.in_world {
            context.set(
                "player",
                Json::obj()
                    .with("name", &s.player_name)
                    .with("pos", s.pos.arr())
                    .with("dimension", &s.dimension)
                    .with("health", s.health)
                    .with("food", s.food)
                    .with("dead", s.dead),
            );
            context.set("inventory", summary(s));
        }
        out.set("context", context);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;
    use crate::snapshot::MenuView;

    fn snapshot() -> Snapshot {
        Snapshot {
            in_world: true,
            pos: Vec3::new(0., 64., 0.),
            inventory: vec![None; 41],
            ..Default::default()
        }
    }
    fn run(tool: &str, a: Json, s: &Snapshot) -> Json {
        query(
            tool,
            &a,
            s,
            &GridWorld::flat(),
            &EventStore::new("epoch".into()),
        )
        .unwrap()
    }
    fn rows<'a>(j: &'a Json, key: &str) -> &'a [Json] {
        j.get(key).unwrap().as_array().unwrap()
    }

    #[test]
    fn dispatch_and_bounds() {
        let s = snapshot();
        assert_eq!(TOOLS.len(), 10);
        for (name, ..) in TOOLS {
            run(name, Json::obj(), &s);
        }
        assert!(
            query(
                "unknown",
                &Json::obj(),
                &s,
                &GridWorld::flat(),
                &EventStore::new("e".into())
            )
            .is_none()
        );
        for (key, value) in [("radius", 33.), ("verticalRadius", 0.), ("maxResults", 1.2)] {
            assert_eq!(
                run("world.scan_blocks", Json::obj().with(key, value), &s).s("error"),
                Some("invalid_arguments")
            );
        }
        assert_eq!(
            run(
                "world.get_block",
                Json::obj().with("x", i32::MIN).with("y", 1).with("z", 0),
                &s
            )
            .s("error"),
            Some("invalid_arguments")
        );
        assert_eq!(
            run("inventory.get", Json::obj(), &Snapshot::default()).s("error"),
            Some("not_in_world")
        );
    }

    #[test]
    fn player_and_container_slot_mappings() {
        let mut s = snapshot();
        s.inventory[0] = Some(Item::new("apple", 3));
        s.inventory[40] = Some(Item::new("apple", 2));
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        let j = run("inventory.get", Json::obj(), &s);
        let slots = rows(&j, "slots");
        assert_eq!(slots[5].i("inventorySlot"), Some(39));
        assert_eq!(slots[36].i("count"), Some(3));
        let j = run("inventory.summary", Json::obj(), &s);
        assert_eq!(rows(&j, "items")[0].i("count"), Some(5));
        assert_eq!(j.i("freeSlots"), Some(35));
        s.menu = Some(MenuView {
            kind: "chest".into(),
            container: 27,
            slots: vec![None; 63],
            carried: Some(Item::new("apple", 6)),
        });
        let j = run("inventory.find", Json::obj().with("item", "apple"), &s);
        assert_eq!(j.i("count"), Some(5));
        assert_eq!(rows(&j, "slots")[0].i("menuSlot"), Some(54));
        assert_eq!(rows(&j, "slots")[1].i("menuSlot"), Some(-1));
        assert_eq!(menu(&s).get("carried").unwrap().i("count"), Some(6));
    }

    #[test]
    fn scan_filters_counts_and_keeps_nearest() {
        let s = snapshot();
        let a = Json::obj()
            .with("radius", 2)
            .with("verticalRadius", 1)
            .with("maxResults", 1)
            .with("blocks", Json::Arr(vec!["stone".into()]));
        let j = run("world.scan_blocks", a, &s);
        assert_eq!(j.i("matchCount"), Some(25));
        assert_eq!(j.b("truncated"), Some(true));
        let hit = &rows(&j, "matches")[0];
        assert_eq!(hit.i("distanceSquared"), Some(1));
        assert_eq!(hit.s("state"), Some("minecraft:stone"));
        assert_eq!(
            run("world.get_block", xyz(BlockPos::new(10001, 64, 0)), &s).s("error"),
            Some("chunk_not_loaded")
        );
    }

    #[test]
    fn loaded_bearings_tab_and_crosshair() {
        let mut s = snapshot();
        s.entities.push(EntityInfo {
            id: 7,
            uuid: "a".into(),
            name: Some("A".into()),
            is_player: true,
            kind: "minecraft:player".into(),
            pos: Vec3::new(5., 64., 0.),
            ..Default::default()
        });
        assert_eq!(rows(&players(&s), "players")[0].b("loaded"), Some(true));
        s.players = vec![("b".into(), "B".into()), ("a".into(), "A".into())];
        assert_eq!(rows(&players(&s), "players")[1].b("loaded"), Some(false));
        let j = locator(&s);
        assert_eq!(j.i("count"), Some(1));
        assert_eq!(rows(&j, "players")[0].s("direction"), Some("left"));
        assert_eq!(
            nearby(&Json::obj().with("typeContains", "PLAYER"), &s).i("returned"),
            Some(1)
        );
        s.crosshair = Some(Crosshair::Entity { id: 7 });
        assert_eq!(
            run("world.get_crosshair_target", Json::obj(), &s)
                .get("entity")
                .unwrap()
                .i("id"),
            Some(7)
        );
        s.crosshair = Some(Crosshair::Block {
            pos: BlockPos::new(0, 63, 0),
            face: [0, 1, 0],
        });
        assert_eq!(
            run("world.get_crosshair_target", Json::obj(), &s)
                .get("block")
                .unwrap()
                .s("block"),
            Some("minecraft:stone")
        );
    }

    #[test]
    fn attention_cursor_filters_and_resumes() {
        let mut events = EventStore::new("e".into());
        events.push("chat", 0, Json::obj().with("trusted", false));
        events.push("chat", 1, Json::obj().with("trusted", true));
        events.push(
            "chat",
            2,
            Json::obj()
                .with("trusted", true)
                .with("agentAuthored", true),
        );
        events.push("player_died", 3, Json::obj());
        events.push("noise", 4, Json::obj());
        let read = |a| query("chat.read", &a, &snapshot(), &GridWorld::flat(), &events).unwrap();
        assert!(rows(&read(Json::obj()), "events").is_empty());
        let j = read(Json::obj().with("afterId", 0).with("limit", 1));
        assert_eq!(j.i("cursor"), Some(2));
        assert_eq!(j.b("hasMore"), Some(true));
        let next = read(Json::obj().with("afterId", 2));
        assert_eq!(rows(&next, "events")[0].s("type"), Some("player_died"));
        assert_eq!(next.i("cursor"), Some(5));
        assert_eq!(read(Json::obj().with("afterId", 99)).b("reset"), Some(true));
    }
}
