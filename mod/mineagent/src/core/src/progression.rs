//! One observed step at a time. No speculative inventory changes and no world writes.
//! Run suggestions through the normal job/permission lane and take a new snapshot
//! after every outcome. A suggestion without a tool is an explicit hand-off.
use crate::{
    Json,
    agent::EventStore,
    blocks::BlockView,
    geom::BlockPos,
    interact,
    inventory::{armor_points, armor_slot, food_value, is_throwaway, normalize},
    path::{self, Goal, PathContext},
    snapshot::Snapshot,
    workshop,
};
use std::collections::BTreeMap;

mod bed_stock;
pub(crate) mod obsidian;
pub(crate) mod deep_supply;
pub(crate) mod deep_meal;
pub(crate) mod fleece;

const LOGS: &[&str] = &[
    "oak_log",
    "spruce_log",
    "birch_log",
    "jungle_log",
    "acacia_log",
    "dark_oak_log",
    "mangrove_log",
    "cherry_log",
    "pale_oak_log",
    "poplar_log",
    "crimson_stem",
    "warped_stem",
];
const COOK: &[(&str, &str)] = &[
    ("beef", "cooked_beef"),
    ("porkchop", "cooked_porkchop"),
    ("chicken", "cooked_chicken"),
    ("mutton", "cooked_mutton"),
    ("salmon", "cooked_salmon"),
    ("cod", "cooked_cod"),
    ("potato", "baked_potato"),
    ("rabbit", "cooked_rabbit"),
];
const FOOD_RESERVE: u32 = 16;
// Resume work with a meal in reserve. Explicit food goals still stock a full reserve.
const TRAVEL_MINIMUM: u32 = FOOD_RESERVE / 2;
const PORTAL_SUPPORTS: u32 = 9; // portal::SUPPORTS, including the lintel corner
fn advice(kind: &str, reason: &str, alternatives: &[&str]) -> Json {
    Json::obj().with("kind", kind).with("reason", reason).with("alternatives", alternatives.to_vec())
}

fn gain(kind: &str, reason: &str, tool: &str, args: Json, item: &str, target: u32) -> Json {
    let condition = Json::obj().with("kind", "inventory").with("item", normalize(item)).with("count", target);
    advice(kind, reason, &[]).with("tool", tool).with("arguments", args).with("verify", vec![condition])
}

fn short(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn pick_tier(id: &str) -> u8 {
    match id {
        "wooden_pickaxe" | "golden_pickaxe" => 1,
        "stone_pickaxe" | "copper_pickaxe" => 2,
        "iron_pickaxe" => 3,
        "diamond_pickaxe" | "netherite_pickaxe" => 4,
        _ => 0,
    }
}

fn planks(log: &str) -> String {
    let stem = log.strip_suffix("_log").or_else(|| log.strip_suffix("_stem")).unwrap_or(log);
    format!("{stem}_planks")
}

// Only an event for an identified dragon in this session counts. The exit portal,
// a dragon egg and a missing mob are all insufficient on their own.
fn defeat(events: &EventStore) -> Option<Json> {
    let mut defeat = None;
    for event in events.events.iter().rev() {
        match event.kind.as_str() {
            "world_left" | "disconnected" => return None,
            "world_joined" => return defeat,
            "target_defeated" if defeat.is_none() => {
                let Some(t) = event.data.get("target") else { continue };
                if t.s("type").map(short) == Some("ender_dragon") && t.s("uuid").is_some_and(|id| !id.is_empty()) {
                    defeat = Some(
                        Json::obj().with("epoch", events.epoch.as_str()).with("id", event.id).with("uuid", t.s("uuid")),
                    );
                }
            }
            _ => {}
        }
    }
    // If the join rolled off the ring, there can be no later intervening
    // world boundary before a retained event.
    defeat
}

fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    state
        .split(['[', ',', ']'])
        .filter_map(|prop| prop.trim().split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
}

// Horizon 7ec3f5b's client accepts a uniformly inward or outward ring.
// Unloaded, incomplete and mixed-facing rings never lower the eye budget.
pub(crate) fn frame_ring(
    world: &dyn BlockView,
    anchor: BlockPos,
    visible: impl Fn(BlockPos) -> bool,
) -> Option<(BlockPos, Vec<[i32; 3]>)> {
    let sides = (-1..=1)
        .flat_map(|i| {
            [(i, -2, "south", "north"), (i, 2, "north", "south"), (-2, i, "east", "west"), (2, i, "west", "east")]
        })
        .collect::<Vec<_>>();
    'centers: for &(x, z, _, _) in &sides {
        let center = anchor.offset(-x, 0, -z);
        let mut empty = Vec::new();
        let mut direction = None;
        for &(dx, dz, inward, outward) in &sides {
            let cell = center.offset(dx, 0, dz);
            if !visible(cell) {
                continue 'centers;
            }
            let Some(state) = world.state_string(cell) else { continue 'centers };
            if short(state.split('[').next().unwrap_or("")) != "end_portal_frame" {
                continue 'centers;
            }
            let facing = property(&state, "facing");
            let inside = if facing == Some(inward) {
                true
            } else if facing == Some(outward) {
                false
            } else {
                continue 'centers;
            };
            if direction.replace(inside).is_some_and(|prev| prev != inside) {
                continue 'centers;
            }
            match property(&state, "eye") {
                Some("false") => empty.push(cell.arr()),
                Some("true") => {}
                _ => continue 'centers,
            }
        }
        return Some((center, empty));
    }
    None
}

// The lake budget can expire with two empty buckets. While replacing
// the pick and finishing armor, the normal portal planner is not reached.
// Take a source already within use distance before a blind ore descent.
// Navigation may also preview the same test from a proposed dry stance.
pub(crate) fn departure_water(s: &Snapshot, w: &dyn BlockView, next: &Json, events: &EventStore) -> Option<Json> {
    let targets = next.get("lookFor")?;
    if next.s("kind") != Some("scout") || next.b("seekLake") == Some(true)
        || next.i("nearbyMatches") != Some(0)
        || !targets.as_array()?.iter().any(|id|
            matches!(id.as_str(), Some("iron_ore" | "diamond_ore")))
        || !s.integrated || !s.in_world || s.dead || s.creative || s.gliding || s.vehicle.is_some()
        || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.screen_open || s.menu.is_some()
        || s.using_item || s.damage_taken > 0. || s.hurt_time > 0 || s.health < 16. || s.food < 16
        || short(&s.dimension) != "overworld" || s.count("obsidian") > 0 || s.count("water_bucket") > 0
        || s.inventory.iter().take(36).flatten().filter(|i| i.short() == "bucket").map(|i|i.count).sum::<u32>() < 2
        || s.inventory.iter().take(36).filter(|slot| slot.is_none()).count() < 2
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player" ||
            e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos)<100.)
        || events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(), "world_left" | "world_joined") && s.millis.saturating_sub(e.at_ms) < 90_000)
            .any(|e| e.kind=="mission_ended" && e.data.get("next").is_some_and(|n|n.b("departureWater")==Some(true)))
    {return None;}
    let fill = crate::portal::casting_hint(s,w)?;
    (fill.s("operation")==Some("fill_bucket") && fill.get("stand")==Some(&Json::from(s.feet().arr())))
        .then(|| fill.with("departureWater",true).with("lookFor",targets.clone()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GatherScope {
    Normal,
    AdjacentIgnition,
    OreScoutIgnition,
}

struct Survey<'a> {
    s: &'a Snapshot,
    world: &'a dyn BlockView,
    nearest: BTreeMap<String, BlockPos>,
    pinned: bool,
    dig: bool,
    can_cast: bool,
    speedcast: bool,
    survey_lakes: bool,
    fast_start: bool,
    fast_credits: bool,
    sight_limited_stronghold: bool,
    portal_foot: Option<Json>,
    sources: BTreeMap<String, Vec<BlockPos>>,
    surveyed: bool,
    unknown: u32,
    tier: u8,
    nutrition: u32,
    deficits: Vec<Json>,
    stack: Vec<String>,
    stock: BTreeMap<String, u32>,
}

impl<'a> Survey<'a> {
    fn new(s: &'a Snapshot, world: &'a dyn BlockView) -> Self {
        let mut stock = BTreeMap::new();
        for it in s.inventory.iter().take(36).flatten() {
            *stock.entry(normalize(&it.id)).or_insert(0u32) += it.count;
        }
        let mut tier = 0;
        let mut nutrition = 0u32;
        for (slot, it) in s.inventory.iter().enumerate() {
            let Some(it) = it.as_ref().filter(|i| i.count > 0) else { continue };
            // Budget a replacement before a new milestone. Mining can still finish the worn tool.
            if slot < 36 && it.durability_left().is_none_or(|left| left > 3) {
                tier = tier.max(pick_tier(it.short()))
            }
            if it.short() != "chicken"
                && let Some((value, _)) = food_value(&it.id)
            {
                nutrition = nutrition.saturating_add(value.saturating_mul(it.count));
            }
        }
        Self {
            s,
            world,
            tier,
            nutrition,
            surveyed: false,
            unknown: 0,
            nearest: BTreeMap::new(),
            pinned: false,
            dig: false,
            can_cast: false,
            speedcast: false,
            survey_lakes: false,
            fast_start: false,
            fast_credits: false,
            sight_limited_stronghold: false,
            portal_foot: None,
            sources: BTreeMap::new(),
            deficits: Vec::new(),
            stack: Vec::new(),
            stock,
        }
    }

    fn stronghold_visible(&self, p: BlockPos) -> bool {
        !self.sight_limited_stronghold || crate::endgame::stronghold_visible(self.s, self.world, p)
    }

    // On-demand only. Restrict candidates to a sphere inside the scan so a
    // closer same-id block cannot hide just beyond a short axis of the box.
    fn scan(&mut self) {
        if self.surveyed {
            return;
        }
        self.surveyed = true;
        let f = self.s.feet();
        for y in -6..=6 {
            for z in -6..=6 {
                for x in -6..=6 {
                    let p = f.offset(x, y, z);
                    if f.dist_sqr(p) > 36 || p.y < self.world.min_y() || p.y >= self.world.max_y() {
                        continue;
                    }
                    let Some(block) = self.world.block(p) else {
                        self.unknown += 1;
                        continue;
                    };
                    if block.is_air() {
                        continue;
                    }
                    if matches!(block.id.as_str(), "end_portal" | "end_portal_frame") && !self.stronghold_visible(p) {
                        continue;
                    }
                    if self.pinned
                        || block.id == "obsidian"
                        || matches!(
                            block.id.as_str(),
                            "carrots" | "potatoes" | "beetroots" | "wheat" | "sweet_berry_bush"
                        )
                    {
                        self.sources.entry(block.id.clone()).or_default().push(p);
                    }
                    let old = self.nearest.entry(block.id).or_insert(p);
                    if f.dist_sqr(p) < f.dist_sqr(*old) {
                        *old = p
                    }
                }
            }
        }
    }

    fn near(&mut self, id: &str) -> Option<BlockPos> {
        self.scan();
        self.nearest.get(id).copied()
    }

    fn note(&mut self, item: &str, held: u32, required: u32) {
        if held < required {
            self.deficits.push(
                Json::obj()
                    .with("item", item)
                    .with("held", held)
                    .with("required", required)
                    .with("missing", required - held),
            );
        }
    }

    fn accessible(&self, p: BlockPos) -> bool {
        if self.pinned && interact::exposed_hit(self.world, self.s.eye(), p).is_some() {
            return true;
        }
        let hardness = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(self.s, b);
        let mut ctx = PathContext::new(self.world, &hardness);
        ctx.allow_break = self.dig;
        ctx.allow_water = false;
        ctx.allow_place = false;
        ctx.allow_sprint = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 2;
        // Match the pinned miner's protected stance. At the lip of a
        // lower seam the cheapest GetTo can be a direct cut underfoot.
        // Exclude it before searching so a safe side route can win.
        if self.pinned && self.dig && p.y < self.s.feet().y
            && self.world.block(p).is_some_and(|b| matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore"))
        {
            for protected in [p, self.s.feet().down()] {
                ctx.no_break.push(path::moves::Region::new(protected, protected));
            }
        }
        let route = path::plan(&ctx, self.s.feet(), &Goal::GetTo(p), if self.dig { 320 } else { 96 });
        // Leave the target for the dedicated mining step. Never clear a
        // support underfoot or use a descent that cannot be climbed back up.
        route.complete
            && route
                .moves
                .iter()
                .all(|m| m.from.y - m.to.y <= 1 && !m.breaks.contains(&p) && !m.breaks.contains(&m.from.down()))
    }

    // GetTo accepts standing on the target itself. For a pinned source in
    // our column, first prove a separate stance exists. Mining rechecks
    // actual support and line of sight before sending any attack input.
    fn side_stance(&self, p: BlockPos, id: &str) -> bool {
        let feet = self.s.feet();
        if !self.dig || !self.s.on_ground || feet.y - p.y > 2 || !(id == "stone" || LOGS.contains(&id)) {
            return false;
        }
        let hardness = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(self.s, b);
        let mut ctx = PathContext::new(self.world, &hardness);
        ctx.allow_water = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 2;
        ctx.no_break.push(path::moves::Region::new(p, feet.down()));
        let mut goals = Vec::new();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let side = p.offset(x, 0, z);
            for q in [side, side.up()] {
                if !ctx.standable(q.down()) {
                    continue;
                }
                if ctx.occupiable(q) && ctx.occupiable(q.up()) {
                    let eye = q.bottom_center().add(crate::geom::Vec3::new(0., 1.62, 0.));
                    if interact::exposed_hit(self.world, eye, p).is_some() {
                        goals.push(Goal::Block(q));
                    }
                } else if q == side && ctx.clear_cost(q) + ctx.clear_cost(q.up()) < path::cost::INF {
                    goals.push(Goal::Block(q));
                }
            }
        }
        !goals.is_empty() && path::plan(&ctx, feet, &Goal::Any(goals), 320).complete
    }

    // A bank may have a stable, stacked cap flush with the path. Only
    // take its visible top cell from adjacent solid ground. Verify the
    // whole column and a one-step dry drop with room to climb back out.
    fn exposed_gravel_cap(&self, p: BlockPos) -> bool {
        let s = self.s;
        let f = s.feet();
        if !self.pinned || !self.dig || !s.on_ground || s.in_water || s.in_lava || s.on_fire
            || p.y != f.y - 1 || (f.x - p.x).abs() + (f.z - p.z).abs() != 1
            || !self.world.block(p).is_some_and(|b| b.id == "gravel" && b.breakable()
                && !b.avoid_break && b.fluid == crate::blocks::Fluid::None)
            || ![p.up(), p.up().up(), f.up().up()].into_iter()
                .all(|q| self.world.block(q).is_some_and(|b| b.is_air()))
            || !interact::exposed_hit(self.world, s.eye(), p)
                .is_some_and(|hit| s.eye().distance(hit) <= s.block_reach)
        { return false; }
        let dry = |q| self.world.block(q).filter(|b| !b.dangerous && !b.unsafe_floor
            && b.fluid == crate::blocks::Fluid::None);
        if !dry(f.down()).is_some_and(|b| b.full() && b.standable() && !b.falls)
            || [(1,0),(-1,0),(0,1),(0,-1)].into_iter().any(|(x,z)|
                dry(p.offset(x,0,z)).is_none() || dry(p.offset(x,1,z)).is_none())
        { return false; }
        let mut q = p.down();
        for depth in 0..=12 {
            let Some(b) = dry(q) else { return false };
            if !b.full() || !b.standable() { return false; }
            if b.id != "gravel" { return depth > 0 && !b.falls; }
            q = q.down();
        }
        false
    }

    // On a blind ore survey a level gravel face just beyond the current
    // cell can fund every later flint roll. The click must already be in
    // reach. Require a dry, reversible one-step pickup lane with no side
    // cuts, falling supports, open pits or exposed fluids.
    fn gravel_lane(&self, p: BlockPos) -> bool {
        let s = self.s;
        let f = s.feet();
        let dx = p.x - f.x;
        let dz = p.z - f.z;
        if !s.integrated || !self.fast_start || p.y != f.y || dx.abs() + dz.abs() != 2
            || !interact::exposed_hit(self.world, s.eye(), p)
                .is_some_and(|hit| s.eye().distance(hit) <= s.block_reach)
        { return false; }
        let stable = |q| self.world.block(q).is_some_and(|b| b.full() && b.standable()
            && !b.falls && !b.id.ends_with("_leaves") && b.fluid == crate::blocks::Fluid::None);
        let clear = |q| self.world.block(q).is_some_and(|b| b.is_air());
        let safe = |q| self.world.block(q).is_some_and(|b|
            !b.dangerous && !b.unsafe_floor && !b.falls && b.fluid == crate::blocks::Fluid::None);
        if !stable(p.down()) || !clear(p.up()) { return false; }
        // A diagonal pickup may slide around either shoulder.
        for (x,z) in [(dx.signum(),0),(0,dz.signum())] {
            if (x,z)==(0,0) { continue; }
            let via = f.offset(x,0,z);
            if !clear(via) || !clear(via.up()) || !stable(via.down())
                || [(1,0),(-1,0),(0,1),(0,-1)].into_iter().any(|(a,b)| {
                    let q = via.offset(a,0,b);
                    q != p && (!safe(q) || !safe(q.up()) || clear(q) && !stable(q.down()))
                })
            { return false; }
        }
        [(1,0),(-1,0),(0,1),(0,-1)].into_iter().all(|(x,z)| {
            let q = p.offset(x,0,z);
            safe(q) && safe(q.up()) && (!clear(q) || stable(q.down()))
        })
    }

    // Filter *before* ranking. A level match across the wall or a hollow
    // column must not hide a verified face touching the current stance.
    fn ignition_face(&self, p: BlockPos, scope: GatherScope) -> bool {
        let s = self.s;
        let f = s.feet();
        if ((p.x - f.x).abs() + (p.z - f.z).abs() != 1
            && !(scope == GatherScope::OreScoutIgnition && self.gravel_lane(p)))
            || p.y.abs_diff(f.y) > 1
            || !self.world.block(p).is_some_and(|b| b.id == "gravel" && !b.avoid_break
                && b.fluid == crate::blocks::Fluid::None)
            || interact::exposed_hit(self.world, s.eye(), p).is_none()
            || p.y < f.y && [p.up(), p.up().up(), f.up().up()].into_iter()
                .any(|q| self.world.block(q).is_none_or(|b| !b.is_air()))
        { return false; }
        let solid = |q| self.world.block(q).filter(|b| b.full() && b.standable()
            && !b.unsafe_floor && !b.dangerous && b.fluid == crate::blocks::Fluid::None);
        if !solid(f.down()).is_some_and(|b| !b.falls) { return false; }
        if p.y < f.y {
            return solid(p.down()).is_some_and(|b| !b.falls) || self.exposed_gravel_cap(p);
        }
        // An exposed side face may be the top of a compact seam. Like
        // quarry memory, require real stone/soil under the entire stack.
        let mut q = p.down();
        for _ in 0..=12 {
            let Some(b) = solid(q) else { return false };
            if b.id != "gravel" { return !b.falls; }
            if p.y != f.y { return false; }
            q = q.down();
        }
        false
    }

    fn gather(&mut self, ids: &[&str], drop: &str) -> Json {
        self.gather_filtered(ids, drop, GatherScope::Normal)
    }

    fn gather_filtered(&mut self, ids: &[&str], drop: &str, scope: GatherScope) -> Json {
        self.scan();
        let feet = self.s.feet();
        let mut candidates = Vec::new();
        for &id in ids {
            // Generic mining reselects by type. Only a pinned mission may skip
            // the nearest match, and must keep the exact observed position.
            if self.pinned {
                for &p in self.sources.get(id).into_iter().flatten() {
                    if scope != GatherScope::Normal && !self.ignition_face(p, scope) { continue; }
                    if self.dig || p.y >= feet.y {
                        // Prefer a face in the open over cutting through cover.
                        // Within each group exhaust level sources before descending.
                        let buried = ![
                            p.up(),
                            p.down(),
                            p.offset(1, 0, 0),
                            p.offset(-1, 0, 0),
                            p.offset(0, 0, 1),
                            p.offset(0, 0, -1),
                        ]
                        .into_iter()
                        .any(|q| self.world.block(q).is_some_and(|b| b.is_air()));
                        candidates.push((buried, (feet.y - p.y).max(0), feet.dist_sqr(p), id, p));
                    }
                }
            } else if let Some(&p) = self.nearest.get(id) {
                candidates.push((false, 0, feet.dist_sqr(p), id, p));
            }
        }
        candidates.sort();
        let mut routes = 0;
        for (_, _, _, id, p) in candidates.iter().copied() {
            // Never open a pit or lose the drop into liquid under a vein.
            let capped = id == "gravel" && drop == "flint" && self.exposed_gravel_cap(p);
            if !capped && self.world.block(p.down()).is_none_or(|b| {
                b.dangerous || b.is_water() || ((p.y < feet.y || id == "obsidian") && (!b.standable() || b.falls))
            }) {
                continue;
            }
            let Some(block) = self.world.block(p) else { continue };
            if !block.breakable() || block.dangerous {
                continue;
            }
            if [p.up(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)]
                .into_iter()
                .any(|q| self.world.block(q).is_none_or(|b| b.is_lava() || b.is_water() || (q == p.up() && b.falls)))
            {
                continue;
            }
            // The executor chooses by speed. A faster gold pick must not
            // destroy valuable ore even if a qualifying pick is also carried.
            let required = match drop {
                "raw_iron" => 2,
                "diamond" => 3,
                "obsidian" => 4,
                _ => 0,
            };
            if required > 0
                && crate::inventory::best_tool_for(self.s, &block)
                    .and_then(|slot| self.s.item(slot))
                    .is_none_or(|it| pick_tier(it.short()) < required)
            {
                continue;
            }
            if routes >= 12 {
                break;
            }
            routes += 1;
            let below = p.x == feet.x && p.z == feet.z && p.y < feet.y;
            let cooled = self.pinned && id == "obsidian";
            let accessible = if cooled {
                obsidian::reachable(self.s, self.world, p)
            } else if below { self.side_stance(p, id) } else { self.accessible(p) };
            if !accessible {
                continue;
            }
            let item = match (drop, id) {
                ("scaffold", "stone") => "cobblestone",
                ("scaffold", "deepslate") => "cobbled_deepslate",
                ("scaffold" | "log", _) | ("stone_material", "blackstone") => id,
                ("stone_material", "deepslate" | "cobbled_deepslate") => "cobbled_deepslate",
                ("stone_material", _) => "cobblestone",
                _ => drop,
            };
            let args = Json::obj().with("blocks", vec![normalize(id)]).with("quantity", 1);
            let mut step = gain(
                "gather",
                "Gather one observed block, collect its drop and check inventory before repeating.",
                "baritone.mine",
                args,
                item,
                self.s.count(item) + 1,
            )
            .with("observedAt", p.arr())
            .with("dimension", self.s.dimension.as_str());
            if cooled || capped {
                step.set("noTerrainEdits", true);
            }
            if capped {
                step.set("gravelCap", true);
            }
            return step;
        }
        advice(
            "scout",
            "No safe adjacent route to a matching source was found in the local survey.",
            &["Move to a new loaded area and survey again", "Check a known supply cache"],
        )
        .with("lookFor", ids.to_vec())
        .with("nearbyMatches", candidates.len())
    }

    fn craft(&mut self, item: &str, table: bool) -> Json {
        let s = self.s;
        let recipe = workshop::find_recipe(s, item);
        let needs_table = recipe.map_or(table, |r| !r.fits_2x2());
        if needs_table
            && s.count("crafting_table") == 0
            && interact::nearest_block(s, self.world, "crafting_table", 5).is_none()
        {
            return self.need("crafting_table", 1);
        }
        let Some(recipe) = recipe else {
            return advice(
                "recipe_unavailable",
                "Check the client's recipe book before issuing a crafting job.",
                &["Unlock the recipe or acquire the item directly"],
            )
            .with("item", normalize(item));
        };

        if recipe.ingredients.is_empty() || !workshop::can_craft(recipe, &self.stock) {
            return advice(
                "ingredients",
                "The current recipe cannot be filled from the main inventory.",
                &["Check ingredient variants or move items out of the offhand"],
            )
            .with("recipe", recipe.id.as_str())
            .with("ingredients", recipe.ingredients.clone());
        }
        let n = recipe.result_count.max(1);
        let mut args = Json::obj()
            .with("item", normalize(item))
            .with("count", n)
            .with("autoCraftingTable", true)
            .with("cleanupPlacedTable", true);
        if matches!(item, "sugar" | "pumpkin_pie" | "cookie" | "dried_kelp") {
            args.set("recipeId", recipe.id.as_str());
        }
        gain(
            "craft",
            "Craft one batch using the active recipe book.",
            "crafting.craft",
            args,
            item,
            s.count(item) + n,
        )
        .with("recipe", recipe.id.as_str())
    }

    // A world can supply some recipes before others. A carried log with
    // no usable recipe must not hide a different species we can process.
    fn plank_source<'b>(&self, logs: &[&'b str]) -> Option<&'b str> {
        let mut held = logs.iter().copied().filter(|log| self.s.count(log) > 0);
        // Stripped logs and bark blocks are valid carried ingredients.
        // Only natural trunk IDs belong in the exploration request.
        logs.iter().copied()
            .filter(|log| self.s.inventory.iter().take(36).flatten().any(|i| {
                let id = i.short().strip_prefix("stripped_").unwrap_or(i.short());
                id == *log || id.strip_suffix("_wood").is_some_and(|wood| log.strip_suffix("_log") == Some(wood))
                    || id.strip_suffix("_hyphae").is_some_and(|wood| log.strip_suffix("_stem") == Some(wood))
            }))
            .find(|log| {
                workshop::find_recipe(self.s, &planks(log))
                    .is_some_and(|r| !r.ingredients.is_empty() && workshop::can_craft(r, &self.stock))
            })
            .or_else(|| held.next())
    }

    fn smelt(&mut self, input: &str, output: &str, qty: u32) -> Json {
        let s = self.s;
        if s.count("furnace") == 0 {
            return self.need("furnace", 1);
        }
        let mut n = qty.min(s.count(input)).min(8);
        let fuel = workshop::choose_fuel(s, &normalize(input), n);
        let ticks = fuel.as_ref().map_or(0, |id| workshop::burn_ticks(id).unwrap_or(0)
            .saturating_mul(self.stock.get(id).copied().unwrap_or(0)));
        // Let the workshop choose and replenish stacks only when it can
        // finish more ingots in this deployment after reserving handles.
        if input == "raw_iron" && output == "iron_ingot" && ticks / 200 < n {
            let mixed = n.min(workshop::mixed_fuel_capacity(s, &normalize(input)));
            if mixed > ticks / 200 {
                return self.smelt_job(input, output, mixed, None);
            }
        }
        let Some(fuel) = fuel else {
            if self.tier > 0 {
                let coal = self.gather(&["coal_ore", "deepslate_coal_ore"], "coal");
                if coal.s("tool").is_some() {
                    return coal;
                }
            }
            // Nether planks cannot burn. Do not let them satisfy a fuel deficit.
            let logs: Vec<_> = LOGS.iter().copied().filter(|id| id.ends_with("_log")).collect();
            if let Some(log) = self.plank_source(&logs) {
                return self.craft(&planks(log), false);
            }
            return self.gather(&logs, "log");
        };
        // A private furnace loses its remaining burn time on cleanup.
        // Convert a carried log first if that improves this iron batch.
        let armor_load = self.fast_credits && self.tier >= 3;
        if (self.survey_lakes || armor_load) && output == "iron_ingot" && ticks / 200 < n
            && s.inventory.iter().take(36).filter(|slot| slot.is_none()).count() >= 2
        {
            for &log in LOGS.iter().filter(|id| id.ends_with("_log")) {
                let boards = planks(log);
                if s.count(log) > 0 && let Some(r) = workshop::find_recipe(s, &boards)
                    && r.ingredients.len() == 1 && r.ingredients[0].iter().any(|id| short(id) == log)
                    && workshop::can_craft(r, &self.stock)
                    && (self.stock.get(&normalize(&boards)).copied().unwrap_or(0) + r.result_count)
                        .saturating_mul(workshop::burn_ticks(&boards).unwrap_or(0)) / 200 > ticks / 200
                {
                    // One log and a lone board pay for seven smelts. Request
                    // both conversions in one inventory session only when
                    // the complete load needs them, keeping a spare log and
                    // two handles. Mixed wood still gets a fresh fuel check.
                    let held = self.stock.get(&normalize(&boards)).copied().unwrap_or(0);
                    if self.fast_start && input == "raw_iron" && n == 8 && held <= 1
                        && self.count("planks") == held && s.count("stick") >= 2
                        && self.stock.get(&normalize(log)).copied().unwrap_or(0) >= 3
                        && r.id == normalize(&boards) && r.result_count == 4 && r.fits_2x2()
                        && r.ingredients[0].iter().all(|id| short(id) == log
                            || !self.stock.contains_key(&normalize(id)))
                    {
                        let args = Json::obj().with("item", normalize(&boards))
                            .with("recipeId", r.id.as_str()).with("count", 8)
                            .with("autoCraftingTable", false);
                        return gain("craft", "Prepare both fuel batches in the inventory grid.",
                            "crafting.craft", args, &boards, s.count(&boards) + 8)
                            .with("recipe", r.id.as_str());
                    }
                    return self.craft(&boards, false);
                }
            }
        }
        n = n.min(ticks / 200);
        if n == 0 {
            return self.need("planks", 1);
        }
        self.smelt_job(input, output, n, Some(fuel))
    }

    // On lean starts one coal is often our entire fuel supply. When
    // the scheduled iron cannot buy either defense yet, use the surplus
    // burn for a meal before the ore, without a second furnace placement.
    fn meal_iron(&self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let ore = s.count("raw_iron");
        if !self.fast_credits
            || !self.survey_lakes
            || !self.pinned
            || self.tier != 2
            || s.count("stone_axe") == 0
            || s.count("shield") + s.count("iron_chestplate") > 0
            || self.count("planks") + 4 * self.count("log") >= 6
            || ore == 0
            || ore + s.count("iron_ingot") >= 8
            || self.prepared_food() > 0
            || s.count("coal") + s.count("charcoal") != 1
            || events
                .events
                .iter()
                .rev()
                .take_while(|e| {
                    !matches!(e.kind.as_str(), "world_left" | "world_joined") && s.millis.saturating_sub(e.at_ms) < 90_000
                })
                .any(|e| e.kind == "mission_ended" && e.data.get("next").is_some_and(|n| n.b("ironKitchen") == Some(true)))
        {
            return None;
        }
        let a = next.get("arguments")?;
        let smelting = next.s("tool") == Some("furnace.smelt")
            && a.s("input") == Some("minecraft:raw_iron")
            && a.i("count")? == i64::from(ore);
        if !smelting && !(next.s("tool") == Some("crafting.craft") && a.s("item") == Some("minecraft:furnace")) {
            return None;
        }
        // An injured player should not wait through a furnace load for
        // regeneration. Only spend a raw bite with travel food left over.
        if s.health < 18.
            && s.food < 20
            && s.food >= 17
            && s.health >= 12.
            && s.count("porkchop") + s.count("beef") >= 4
            && workshop::quiet_kitchen(s)
        {
            return Some(
                advice("eat", "Restore hunger before committing to the furnace.", &[])
                    .with("tool", "player.eat")
                    .with("arguments", Json::obj())
                    .with("verify", vec![Json::obj().with("kind", "food").with("minimum", s.food + 1)]),
            );
        }
        if !smelting {
            return None;
        }
        let fuel = a.s("fuel")?;
        for (raw, cooked) in [("porkchop", "cooked_porkchop"), ("beef", "cooked_beef")] {
            let meals = s.count(raw);
            if !workshop::shared_iron_burn(s, raw, cooked, meals, ore, short(fuel)) {
                continue;
            }
            let mut step = self.smelt_job(raw, cooked, meals, Some(fuel.into()));
            let args = step.get_mut("arguments")?;
            args.set("freshWorld", true);
            args.set("creditsRun", true);
            args.set("ironAfterMeal", ore);
            let mut verify = step.get("verify")?.as_array()?.clone();
            verify.push(
                Json::obj()
                    .with("kind", "inventory")
                    .with("item", "minecraft:iron_ingot")
                    .with("count", s.count("iron_ingot") + ore),
            );
            return Some(
                step.with("verify", verify)
                    .with("ironKitchen", true)
                    .with("reason", "Cook a meal, then finish the iron on the same coal."),
            );
        }
        None
    }

    fn smelt_job(&self, input: &str, output: &str, n: u32, fuel: Option<String>) -> Json {
        let s = self.s;
        let mut args = Json::obj()
            .with("input", normalize(input))
            .with("output", normalize(output))
            .with("count", n)
            .with("privateFurnace", true)
            .with("cleanupAfter", true);
        if let Some(id) = fuel {
            args.set("fuel", id);
        }
        gain(
            "smelt",
            "Use carried fuel and a private furnace. Check the output and recovered station.",
            "furnace.smelt",
            args,
            output,
            s.count(output) + n,
        )
    }

    // A buried vein can enter the survey radius partway up a pillar.
    // Reaching it by cutting a side passage spends the pick reserved for
    // the exit. Even a side face needs a pickup detour in a sealed shaft.
    // Leave open galleries and unlatched mining available as usual.
    fn shaft_ore_detour(&self, next: &Json) -> bool {
        if !self.pinned || next.s("kind") != Some("gather") || next.s("tool") != Some("baritone.mine")
            || !next.get("arguments").and_then(|a| a.get("blocks")).and_then(Json::as_array)
                .is_some_and(|ids| ids.iter().any(|id| id.as_str().is_some_and(|id|
                    matches!(short(id), "iron_ore" | "deepslate_iron_ore" | "diamond_ore" | "deepslate_diamond_ore"))))
        {
            return false;
        }
        let p = self.s.feet();
        let solid = |q| self.world.block(q).is_some_and(|b| b.full());
        solid(p.up().up()) && [(1,0), (-1,0), (0,1), (0,-1)].into_iter().all(|(dx,dz)| {
            let side = p.offset(dx, 0, dz);
            solid(side) && solid(side.up())
        })
    }

    // Keep the same pick eligibility and three-use reserve as prospecting.
    // A second worn tool contributes only the cuts it can actually perform.
    fn ore_trip(&self, next: &Json) -> Option<(u8, u32)> {
        if next.s("kind") != Some("scout") || next.b("seekLake") == Some(true) { return None; }
        let ids = next.get("lookFor")?.as_array()?;
        let tier = if ids.iter().any(|id| id.as_str() == Some("diamond_ore")) { 3 }
            else if ids.iter().any(|id| id.as_str() == Some("iron_ore")) { 2 }
            else { return None };
        let uses = self.s.inventory.iter().take(36).flatten()
            .filter(|it| it.count > 0 && pick_tier(it.short()) >= tier)
            .map(|it| it.durability_left().unwrap_or(40).saturating_sub(3)).sum();
        Some((tier, uses))
    }

    fn needs_optional_timber(&self, fresh: bool, events: &EventStore) -> bool {
        let s = self.s;
        let budget = if !fresh || s.count("coal") + s.count("charcoal") >= 3 {
            16
        } else if self.tier == 1 {
            // Before stone, budget six boards for a shield, twelve for
            // smelting up to eighteen items and two for replacement handles.
            // A later ore survey can top up after checking actual supplies.
            // A first lake run also needs a food batch before descent
            // and handles for the axe. Credit one full coal load at a time.
            let base = if self.fast_start && self.survey_lakes && s.integrated {
                24 - 6 * (s.count("coal") + s.count("charcoal")).min(1)
            } else { 20 };
            base + 4 * u32::from(s.count("crafting_table") == 0) + 2 * u32::from(s.count("stick") < 2)
        } else {
            32
        };
        if self.count("planks") + self.count("log") * 4 >= budget { return false; }

        // A failed pin can trigger planning again before the mission ends.
        // Count starts, not mission failures, and allow one alternate source.
        events.events.iter().rev()
            .take_while(|e| s.millis.saturating_sub(e.at_ms) < 90_000
                && !matches!(e.kind.as_str(), "world_joined" | "world_left")
                && !(e.kind == "mission_step_verified" && e.data.b("optionalTimber") == Some(true)))
            .filter(|e| e.kind == "mission_step_started" && e.data.b("optionalTimber") == Some(true))
            .take(2).count() < 2
    }

    // Optional timber should never displace a stone survey with an
    // excavation. An exposed root still needs a reversible pickup step
    // matching the mining controller's low-timber stance.
    fn optional_timber(&self, step: &Json) -> bool {
        let Some([x, y, z]) = step.get("observedAt").and_then(Json::as_array).map(|a| a.as_slice())
            else { return false };
        let (Some(x), Some(y), Some(z)) = (x.as_i64(), y.as_i64(), z.as_i64()) else { return false };
        let p = BlockPos::new(x as i32, y as i32, z as i32);
        let feet = self.s.feet();
        let stable = |q| self.world.block(q).is_some_and(|b| {
            b.standable() && !b.unsafe_floor && !b.falls && b.fluid == crate::blocks::Fluid::None
        });
        if !self.s.on_ground || self.s.in_water || self.s.in_lava || !stable(feet.down())
            || feet.dist_sqr(p) > 16 || p.y < feet.y - 1
            || interact::exposed_hit(self.world, self.s.eye(), p).is_none()
        {
            return false;
        }
        if p.y >= feet.y { return true; }
        (feet.x - p.x).abs() + (feet.z - p.z).abs() == 1 && stable(p.down())
            && [p.up(), p.up().up(), feet.up().up()].into_iter().all(|q| {
                self.world.block(q).is_some_and(|b| b.passable() && !b.dangerous
                    && b.fluid == crate::blocks::Fluid::None)
            })
    }

    // An overhead branch one step off-axis can be in reach even though
    // its block is more than four blocks from the player's feet. Require
    // a clear drop column and a level, reversible pickup lane. The mining
    // controller still owns the final ray and inventory confirmation.
    fn branch_supply(&self, log: &Json) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || !self.pinned || !self.dig
            || !(1..=3).contains(&self.tier) || s.food < 18 || s.health < 18.
            || !self.pickup_safe() || s.damage_taken > 0. || s.gliding || s.feet().y < 48
            || s.count("crafting_table") == 0 || log.s("tool") != Some("baritone.mine")
            || !s.block_reach.is_finite() || s.block_reach <= 0.
        { return None; }
        let [x,y,z] = log.get("observedAt")?.as_array()?.as_slice() else { return None };
        let p = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
        let f = s.feet();
        let dx = p.x - f.x;
        let dz = p.z - f.z;
        let dy = p.y - f.y;
        if !(4..=5).contains(&dy) || dx.abs() + dz.abs() > 3 || f.dist_sqr(p) <= 16
            || !self.world.block(p).is_some_and(|b| b.id.ends_with("_log") && b.breakable())
            || interact::exposed_hit(self.world, s.eye(), p)?.distance_sqr(s.eye()) > s.block_reach.powi(2)
        { return None; }
        let clear = |q| self.world.block(q).is_some_and(|b|
            (b.is_air() || b.id == "short_grass") && !b.dangerous && b.fluid == crate::blocks::Fluid::None);
        let safe = |q: BlockPos| clear(q) && clear(q.up()) && self.world.block(q.down()).is_some_and(|b|
            b.full() && b.standable() && !b.unsafe_floor && !b.dangerous && !b.falls
            && b.fluid == crate::blocks::Fluid::None && !b.id.ends_with("_leaves"));
        if !(0..=dx.abs()).all(|i| safe(f.offset(i * dx.signum(),0,0)))
            || !(0..=dz.abs()).all(|i| safe(f.offset(dx,0,i * dz.signum())))
            || !(2..dy).all(|i| clear(f.offset(dx,i,dz)))
        { return None; }
        Some(log.clone().with("noTerrainEdits",true).with("optionalTimber",true)
            .with("reason","Take a reachable branch for shield boards and fuel before leaving the tree."))
    }

    // A full-health first hunt can already fund ordinary iron travel with
    // uncooked meat. With fewer than six boards there is no shield to rush,
    // and a cold furnace for two ingots can use up the only handles.
    fn first_hunt_shortage(&self) -> bool {
        let s = self.s;
        self.fast_credits && self.survey_lakes && self.tier == 2 && s.health >= 20. && s.food == 20
            && self.pickup_safe() && s.damage_taken == 0. && !s.gliding
            && s.count("shield") + s.count("iron_chestplate") + s.count("coal") + s.count("charcoal") == 0
            && s.count("stone_axe") > 0 && s.count("crafting_table") > 0
            && self.count("planks") + 4 * self.count("log") < 6
            && ["porkchop", "beef"].into_iter().map(|id| {
                s.count(id) * food_value(id).map_or(0, |v| v.0)
            }).sum::<u32>() >= TRAVEL_MINIMUM
    }

    // A cooked sheep and a second raw mutton fund the ordinary iron
    // scout. In that narrow window prefer one reversible timber stop to
    // descending without boards and burning the last handles for one ore.
    // nutrition counts raw food at its edible value and excludes chicken.
    fn timber_meal_ready(&self) -> bool {
        let ready = self.prepared_food();
        ready >= TRAVEL_MINIMUM || self.first_hunt_shortage() || (ready >= 6 && self.nutrition >= TRAVEL_MINIMUM
            && self.s.health >= 20. && self.s.food == 20 && self.tier == 2
            && self.count("log") + self.count("planks") == 0
            && self.s.count("stick") <= 2 && self.s.count("coal") + self.s.count("charcoal") == 0
            && self.s.count("crafting_table") > 0 && self.s.count("furnace") > 0)
    }

    // With the last two sticks earmarked for a replacement pick, no
    // furnace load can use them without requiring another surface trip.
    // The same shortage can recur after the first lake search expires.
    fn unfunded_mine(&self) -> bool {
        let s = self.s;
        self.fast_credits && self.tier == 2 && self.pickup_safe()
            && self.count("planks") + self.count("log") == 0
            && s.count("coal") + s.count("charcoal") == 0 && s.count("stick") <= 2
            && s.count("crafting_table") > 0 && s.count("furnace") > 0
            && self.prepared_food() >= TRAVEL_MINIMUM
            && self.iron_fuel_ticks(2, 0).is_some_and(|ticks| ticks < 200)
    }

    // A single cooked steak or porkchop can send the first kitchen
    // straight down to iron. Budget for the two cold iron loads *and*
    // the shield instead of treating the six shield boards as fuel.
    // This only widens an optional visible-trunk check, never starts
    // a dedicated timber survey or displaces a real stone gather.
    fn starter_bill_short(&self) -> bool {
        let s = self.s;
        if !self.fast_credits || !self.pinned || !self.survey_lakes
            || !matches!(self.tier,1 | 2) || s.health < 20. || s.food != 20
            || !self.pickup_safe() || s.damage_taken > 0. || s.gliding
            || s.count("crafting_table") == 0 || s.count("shield") + s.count("iron_chestplate")
                + s.count("iron_ingot") + s.count("raw_iron") + s.count("furnace") > 0
        { return false; }
        let iron = 8 + 1 + self.lake_iron();
        let meals = if self.prepared_food() >= TRAVEL_MINIMUM { 0 }
            else { (s.count("beef") + s.count("porkchop")).clamp(1,2) };
        let sticks = if self.tier == 1 { 6u32 } else { 2 };
        let boards = 6 + 2 * sticks.saturating_sub(s.count("stick")).div_ceil(4);
        let loads = iron / 8;
        let coal = (s.count("coal") + s.count("charcoal")).min(loads);
        let fuel = 6 * (loads - coal) + (2 * (iron % 8)).div_ceil(3) + (2 * meals).div_ceil(3);
        self.count("planks") + 4 * self.count("log") < boards + fuel
    }

    // The first mine can be dozens of levels below its supply trees.
    // Check a small surface ring outside arm's reach before committing.
    // Aim at an exact trunk base, prove both dry walks and forbid route edits.
    fn departure_trunk(&self, before_stone: bool) -> Option<Json> {
        let s = self.s;
        let f = s.feet();
        let w = self.world;
        if f.y < 48 || s.health < 18. || s.food < 18 || (!before_stone && !self.timber_meal_ready())
            || s.creative || s.gliding || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 4
            || (2..=6).any(|y| w.block(f.offset(0,y,0)).is_none_or(|b| !b.passable() && !b.id.ends_with("_leaves")))
        { return None; }
        let dry = |p| w.block(p).is_some_and(|b| b.full() && b.standable() && !b.unsafe_floor
            && !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None
            && !b.id.ends_with("_leaves") && !b.id.ends_with("_log"));
        if !dry(f.down()) { return None; }
        let mut trees = Vec::new();
        // Sample one horizontal slice and trace a matching trunk down up
        // to two levels. No buried targets or guesses below a canopy.
        // Before descending without fuel, check one chunk for a visible
        // trunk. Keep the same three path probes and require a return.
        let starter = before_stone && self.starter_bill_short();
        let radius = if starter || !before_stone && (self.first_hunt_shortage() || self.unfunded_mine()) {
            16
        } else { 9 };
        for x in -radius..=radius {
            for z in -radius..=radius {
                if !(4..=radius * radius).contains(&(x*x + z*z)) { continue; }
                let mut at = f.offset(x,0,z);
                let Some(mut block) = w.block(at) else { continue };
                // A root one tread uphill is missed by the level slice.
                // Probe only above plausible natural soil, at most one
                // extra cell per column. The visibility and two dry route
                // proofs below remain mandatory.
                if starter && matches!(block.id.as_str(), "grass_block" | "podzol" | "dirt"
                    | "coarse_dirt" | "rooted_dirt" | "mycelium") {
                    at = at.up();
                    let Some(root) = w.block(at) else { continue };
                    block = root;
                }
                if !block.id.ends_with("_log") || !LOGS.contains(&block.id.as_str()) { continue; }
                let mut p = at;
                for _ in 0..2 {
                    if !w.block(p.down()).is_some_and(|b| b.id == block.id) { break; }
                    p = p.down();
                }
                if dry(p.down()) && w.block(p.up()).is_some_and(|b| b.id == block.id)
                    && w.block(p).is_some_and(|b| b.breakable() && !b.avoid_break)
                    && w.block(p.down()).is_some_and(|b| matches!(b.id.as_str(),
                        "grass_block" | "podzol" | "dirt" | "coarse_dirt" | "rooted_dirt" | "mycelium"))
                { trees.push((f.dist_sqr(p),p,block.id)); }
            }
        }
        trees.sort();
        let ticks = |_: &crate::blocks::BlockInfo| None;
        let mut ctx = PathContext::new(w,&ticks);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.max_fall = 1;
        let safe = |r:&path::PlanResult| r.complete && r.moves.len() <= radius as usize + 1 && r.moves.iter().all(|m|
            matches!(m.kind,path::MoveKind::Traverse | path::MoveKind::Ascend | path::MoveKind::Descend | path::MoveKind::Diagonal)
            && m.breaks.is_empty() && m.place.is_none() && dry(m.to.down()) && (m.to.y - f.y).abs() <= 2
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(m.to.center()) < 100.));
        for (_,p,id) in trees.into_iter().take(3) {
            if !crate::clear_area::visible_target(w,s.eye(),p.up())
                || ![(1,0),(-1,0),(0,1),(0,-1)].into_iter().all(|(x,z)|
                    w.block(p.offset(x,0,z)).is_some_and(|b| !b.dangerous && b.fluid == crate::blocks::Fluid::None))
                || !workshop::find_recipe(s,&planks(&id)).is_some_and(|r| r.result_count == 4 && r.fits_2x2()
                    && r.ingredients.len()==1 && r.ingredients[0].iter().any(|a| short(a)==id))
            { continue; }
            let leg = path::plan(&ctx,f,&Goal::GetTo(p),128);
            let q = leg.moves.last().map_or(f,|m|m.to);
            if q.y != p.y || q.dist_sqr(p) != 1 || !safe(&leg)
                || interact::exposed_hit(w,q.bottom_center().add(s.eye().sub(s.pos)),p).is_none()
                || !safe(&path::plan(&ctx,q,&Goal::Block(f),128))
            { continue; }
            let args = Json::obj().with("blocks",vec![normalize(&id)]).with("quantity",1);
            return Some(gain("gather","Collect nearby timber before leaving the surface for iron.",
                "baritone.mine",args,&id,s.count(&id)+1).with("observedAt",p.arr())
                .with("dimension",s.dimension.as_str()).with("noTerrainEdits",true));
        }
        None
    }

    // Only improve the next long descent with supplies already here. Never
    // start a separate survey, manufacture a station or delay a local vein.
    fn departure(&mut self, next: &Json) -> Option<Json> {
        let (tier, uses) = self.ore_trip(next)?;
        let s = self.s;
        let feet = s.feet();
        let depth = feet.y - if tier == 2 { 16 } else { -52 };
        let finishing_lake = tier == 2 && self.survey_lakes && s.count("shield") > 0
            && s.count("iron_chestplate") > 0
            && self.lake_iron().saturating_sub(s.count("iron_ingot") + s.count("raw_iron")) <= 3;
        if depth < 12 || tier == 2 && feet.y >= 120 || uses == 0 || finishing_lake
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.screen_open
            || s.menu.is_some() || s.vehicle.is_some() || s.using_item || s.health < 16.
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 2
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 100.)
        { return None; }
        if next.i("nearbyMatches").unwrap_or(0) > 0 {
            // A scout can report ore behind rock without any executable
            // gathering action. Only take a visible, reversible wood stop
            // before the first excavation. A live gather never enters here.
            if tier == 2 && (self.first_hunt_shortage() || self.unfunded_mine()) && self.lake_route()
                && s.count("raw_iron") + s.count("iron_ingot") == 0
            {
                return self.departure_trunk(false).map(|step| step.with("optionalTimber", true));
            }
            return None;
        }
        let depth = depth as u32;
        if s.food < 18 && self.nutrition > 0 {
            return Some(self.provision());
        }

        let stock = |id: &str| s.inventory.iter().take(36).flatten()
            .filter(|it| it.short() == id).map(|it| it.count).sum::<u32>();
        // Budget a meal for each direction on longer flights. Raw food
        // does not count twice, and chicken is never a ready meal.
        let ready = self.prepared_food();
        let meals = (TRAVEL_MINIMUM + 2 * depth.div_ceil(16)).min(FOOD_RESERVE);
        let fuel = stock("coal") + stock("charcoal");
        if ready < meals && self.can_cast && uses > 12 && stock("furnace") > 0
            && stock("raw_iron") == 0 && fuel > 1
            && let Some(&(raw, cooked)) = COOK.iter().find(|(raw, _)| stock(raw) > 0)
            && workshop::station_site(s, self.world, &[]).is_some()
        {
            let n = (meals - ready).div_ceil(food_value(cooked)?.0).min(stock(raw)).min(8);
            let fuel_id = if stock("coal") >= stock("charcoal") { "coal" } else { "charcoal" };
            // Explicitly keep sticks/boards and at least one iron batch's
            // fuel. A private furnace consumes one whole coal for <=8.
            let mut meal = self.smelt(raw, cooked, n);
            if meal.s("tool") == Some("furnace.smelt") {
                meal.get_mut("arguments")?.set("fuel", normalize(fuel_id));
                return Some(meal.with("reason", "Cook carried food for the descent and return with spare fuel."));
            }
        }

        // A four-step descent cuts up to twelve cells. Allow one repaired
        // tread per eight levels on return, and carry one log unexpanded.
        let cuts = 3 * (depth + depth.div_ceil(8));
        let handles = u32::from(uses < cuts && stock("stick") < 2) * 2;
        let table = u32::from(stock("crafting_table") == 0) * 4;
        let shield = u32::from(s.count("shield") == 0) * 6;
        let lake = tier == 2 && self.fast_start && self.can_cast && self.lake_route();
        let furnace = if lake {
            // Each cold eight-ore load consumes six boards. A short final
            // batch loses its unused burn time when recovering the station.
            let bill = self.lake_iron() + 8 * u32::from(s.count("iron_chestplate") == 0)
                + u32::from(shield > 0);
            let unfunded = bill.saturating_sub(stock("iron_ingot") + 8 * fuel);
            6 * (unfunded / 8) + (2 * (unfunded % 8)).div_ceil(3)
        } else if tier == 2 && fuel == 0 { 6 } else { 0 };
        let boards = self.count("planks") + self.count("log") * 4;
        if boards >= handles + table + shield + furnace + 4
            || !self.world.block(feet.down()).is_some_and(|b| b.standable() && !b.falls && !b.is_water())
        { return None; }
        let log = self.gather(LOGS, "log");
        if let Some([x,y,z]) = log.get("observedAt").and_then(Json::as_array).map(|v|v.as_slice()) {
            let p = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
            if p.y >= feet.y && p.dist_sqr(feet) <= 16 && interact::exposed_hit(self.world, s.eye(), p).is_some() {
                return Some(log.with("reason", "Take reachable timber for tools, equipment, fuel and return repairs."));
            }
        }
        if lake && boards < shield + furnace + handles + table
            && let Some(branch) = self.branch_supply(&log)
        { return Some(branch); }
        if lake && shield > 0 && boards < shield + furnace + handles + table {
            return self.departure_trunk(false);
        }
        None
    }

    // The ordinary fuel score may prefer both remaining sticks to a
    // whole coal for one ingot. Preserve handles when a different stack
    // already covers this exact batch. Never request another fuel trip.
    fn reserve_handles(&mut self, next: &mut Json) {
        let s = self.s;
        let sticks = self.stock.get("minecraft:stick").copied().unwrap_or(0);
        if next.s("tool") == Some("furnace.smelt") {
            let Some(a) = next.get_mut("arguments") else { return };
            if a.s("input") != Some("minecraft:raw_iron") { return; }
            let Some(n) = a.i("count").filter(|n| (1..=8).contains(n)) else { return };
            let ticks = n as u32 * 200;
            let Some(fuel) = a.s("fuel") else { return };
            let scarce = match short(fuel) {
                "stick" => sticks < ticks.div_ceil(100) + 2,
                id if id.ends_with("_planks") => {
                    let boards = self.count("planks");
                    let handles = 2 * u32::from(sticks < 2);
                    // Don't strand a funded shield for a private iron batch
                    // when a carried alternative can complete it instead.
                    let shield = self.fast_start && self.survey_lakes
                        && s.count("shield") == 0 && boards >= 6;
                    boards < ticks.div_ceil(300) + handles + 6 * u32::from(shield)
                },
                _ => false,
            };
            if !scarce { return; }
            let input = a.s("input").unwrap_or("");
            let alternative = self.stock.iter().filter_map(|(id, &count)| {
                if id == fuel || short(id) == "stick" || !workshop::automatic_fuel(id, input)
                    || (fuel.ends_with("_planks") && id.ends_with("_planks"))
                {
                    return None;
                }
                let burn = workshop::burn_ticks(id)?;
                (burn.saturating_mul(count) >= ticks).then_some((workshop::fuel_score(burn, count, ticks), id))
            }).min();
            if let Some((_, id)) = alternative {
                a.set("fuel", id.as_str());
            }
            return;
        }

        // Three four-step stair flights can require 36 cuts. Only prepare
        // handles when a scout is actually leaving to find ore and no
        // serviceable spare covers those flights. No station or log hunt.
        if next.s("kind") != Some("scout") || sticks >= 2 || !s.on_ground || s.in_water || s.in_lava
            || s.on_fire || s.health < 16. || s.food < 16 || self.nutrition < TRAVEL_MINIMUM
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 2
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 100.)
        { return; }
        let Some((_, uses)) = self.ore_trip(next) else { return };
        if (1..=36).contains(&uses)
            && let Some(r) = workshop::find_recipe(s, "stick")
            && r.fits_2x2() && r.result_count == 4 && r.ingredients.len() == 2
            && r.ingredients.iter().all(|options| options.iter().all(|id| id.ends_with("_planks")))
            && workshop::can_craft(r, &self.stock)
        {
            *next = self.craft("stick", false)
                .with("handleReserve", true)
                .with("reason", "Prepare replacement handles from carried boards before another mining leg.");
        }
    }

    fn count(&self, item: &str) -> u32 {
        let s = self.s;
        match item {
            "planks" => s.inventory.iter().flatten().filter(|i| i.short().ends_with("_planks")).map(|i| i.count).sum(),
            "stone_material" => s.count("cobblestone") + s.count("blackstone") + s.count("cobbled_deepslate"),
            "log" => LOGS.iter().map(|id| s.count(id)).sum(),
            _ => s.count(item),
        }
    }

    fn need(&mut self, item: &str, qty: u32) -> Json {
        if self.stack.len() >= 16 || self.stack.iter().any(|id| id == item) {
            return advice(
                "recipe_cycle",
                "This acquisition route requires its own output. Check the current recipe pack.",
                &["Use a borrowed station", "Acquire the product directly"],
            )
            .with("item", item);
        }
        self.stack.push(item.into());
        let result = self.route(item, qty);
        self.stack.pop();
        result
    }

    // A short, acyclic set of acquisition routes. Re-evaluate after each batch,
    // since making a table or burning fuel changes other recipe budgets.
    fn route(&mut self, item: &str, qty: u32) -> Json {
        let s = self.s;
        let held = self.count(item);
        if held >= qty {
            return advice("done", "The inventory meets the requested count.", &[]);
        }
        self.note(item, held, qty);
        let missing = qty - held;
        let requirements: &[(&str, u32)] = match item {
            "wooden_pickaxe" => &[("planks", 3), ("stick", 2)],
            "stone_pickaxe" | "stone_axe" => &[("stone_material", 3), ("stick", 2)],
            "iron_pickaxe" => &[("iron_ingot", 3), ("stick", 2)],
            "iron_sword" => &[("iron_ingot", 2), ("stick", 1)],
            "bow" => &[("string", 3), ("stick", 3)],
            "arrow" => &[("feather", 1), ("flint", 1), ("stick", 1)],
            "diamond_pickaxe" => &[("diamond", 3), ("stick", 2)],
            "stick" => &[("planks", 2)],
            "crafting_table" => &[("planks", 4)],
            "furnace" => &[("stone_material", 8)],
            "iron_chestplate" => &[("iron_ingot", 8)],
            "iron_leggings" => &[("iron_ingot", 7)],
            "iron_helmet" => &[("iron_ingot", 5)],
            "iron_boots" => &[("iron_ingot", 4)],
            "bucket" => &[("iron_ingot", 3)],
            "flint_and_steel" => &[("iron_ingot", 1), ("flint", 1)],
            "ender_eye" => &[("blaze_powder", 1), ("ender_pearl", 1)],
            "blaze_powder" => &[("blaze_rod", 1)],
            "bread" => &[("wheat", 3)],
            "torch" => &[("coal", 1), ("stick", 1)],
            "shield" => &[("planks", 6), ("iron_ingot", 1)],
            _ => &[],
        };

        // Prefer a direct recipe supplied by this world, including variant
        // ingredients, before bootstrapping vanilla resources.
        if workshop::find_recipe(s, item)
            .is_some_and(|r| !r.ingredients.is_empty() && workshop::can_craft(r, &self.stock))
        {
            return self.craft(item, false);
        }
        // Both the first table and the first handles fit in the inventory.
        // Spend the first log on the mandatory table. If leaves drop two
        // sticks while collecting the second log, its four boards now fund
        // the pick without requiring a third log. With no drops the same
        // three logs and one batch of sticks are still sufficient.
        if item == "wooden_pickaxe" && self.fast_credits && self.tier == 0
            && held == 0 && s.count("stick") < 2 && s.count("crafting_table") == 0
            && self.count("planks") == 4 && self.count("log") == 0
            && workshop::find_recipe(s, item).is_some_and(|r| !r.fits_2x2())
            && workshop::find_recipe(s, "crafting_table").is_some_and(|r|
                r.fits_2x2() && r.result_count == 1 && r.ingredients.len() == 4
                && r.ingredients.iter().flatten().all(|id| short(id).ends_with("_planks"))
                && workshop::can_craft(r, &self.stock))
            && interact::nearest_block(s, self.world, "crafting_table", 5).is_none()
        {
            return self.need("crafting_table", 1);
        }
        if !requirements.is_empty() {
            for &(ingredient, n) in requirements {
                let next = self.need(ingredient, n);
                if next.s("kind") != Some("done") {
                    return next;
                }
            }
            return self.craft(
                item,
                !matches!(
                    item,
                    "crafting_table" | "stick" | "blaze_powder" | "ender_eye" | "torch" | "flint_and_steel"
                ),
            );
        }
        match item {
            "log" => self.gather(LOGS, "log"),
            id if LOGS.contains(&id) => self.gather(&[id], id),
            "planks" => match self.plank_source(LOGS) {
                Some(log) => self.craft(&planks(log), false),
                None => self.need("log", missing.div_ceil(4)),
            },
            id if id.ends_with("_planks") => {
                if let Some(log) = LOGS.iter().find(|log| planks(log) == id)
                    && self.plank_source(&[log]).is_none()
                {
                    return self.need(log, missing.div_ceil(4));
                }
                self.craft(id, false)
            }
            "iron_ingot" if s.count("raw_iron") > 0 => {
                // Fill a batch from reachable ore before placing the furnace.
                // Smelt partial stock when the vein runs out.
                if self.pinned && self.tier >= 2 && s.count("raw_iron") < missing.min(8) {
                    let ore = self.gather(&["iron_ore", "deepslate_iron_ore"], "raw_iron");
                    if ore.s("tool").is_some() {
                        return ore.with("finishIronLoad", s.count("raw_iron") + 1 == missing.min(8));
                    }
                }
                self.smelt("raw_iron", item, missing)
            }
            "iron_ingot" => self.need("raw_iron", missing),
            "stone_material" | "cobblestone" | "coal" if self.tier < 1 => {
                self.need("wooden_pickaxe", s.count("wooden_pickaxe") + 1)
            }
            "raw_iron" if self.tier < 2 => self.need("stone_pickaxe", s.count("stone_pickaxe") + 1),
            "diamond" if self.tier < 3 => self.need("iron_pickaxe", s.count("iron_pickaxe") + 1),
            "obsidian" if self.tier < 4 => self.need("diamond_pickaxe", s.count("diamond_pickaxe") + 1),
            "stone_material" => {
                self.gather(&["stone", "cobblestone", "deepslate", "cobbled_deepslate", "blackstone"], item)
            }
            "cobblestone" => self.gather(&["stone", "cobblestone"], item),
            "coal" => self.gather(&["coal_ore", "deepslate_coal_ore"], item),
            "raw_iron" => self.gather(&["iron_ore", "deepslate_iron_ore"], item)
                .with("finishIronLoad", missing == 1),
            "diamond" => self.gather(&["diamond_ore", "deepslate_diamond_ore"], item),
            "obsidian" => self.gather(&["obsidian"], item),
            "flint" => self.gather(&["gravel"], item).with("forFlint", true),
            "blaze_rod" => advice(
                "fortress",
                "Locate a Nether fortress and return with blaze rods.",
                &["Recover rods from a known cache"],
            )
            .with("required", qty),
            "ender_pearl" => advice(
                "pearls",
                "Acquire ender pearls and verify the carried total.",
                &["Barter in the Nether", "Trade with a cleric", "Collect enderman drops"],
            )
            .with("required", qty),
            "wheat" if s.count("hay_block") > 0 => self.craft("wheat", false),
            "wheat" => self.gather(&["hay_block"], "hay_block"),
            _ => {
                if let Some(&(input, _)) = COOK.iter().find(|(_, output)| *output == item) {
                    if s.count(input) > 0 { self.smelt(input, item, missing) } else { self.need(input, missing) }
                } else if workshop::find_recipe(s, item).is_some() {
                    self.craft(item, false)
                } else {
                    advice(
                        "source",
                        "No verified automatic acquisition route for this item.",
                        &["Inspect available recipes and storage", "Locate a natural source or trade"],
                    )
                    .with("item", normalize(item))
                }
            }
        }
    }

    // Accept only the cheap ingredient sets we budgeted. An unfamiliar
    // recipe with the same output must not consume equipment or valuables.
    fn food_recipe(&self, item: &str, count: u32, inputs: &[&str]) -> bool {
        let Some(r) = workshop::find_recipe(self.s, item) else { return false };
        if r.result_count != count || r.ingredients.len() != inputs.len() || (!matches!(item, "cookie" | "bread") && !r.fits_2x2()) {
            return false;
        }
        let mut remaining = inputs.to_vec();
        for cell in &r.ingredients {
            if cell.is_empty() {
                return false;
            }
            let matches = |id: &str| {
                if id == "egg" {
                    // In 26.3 #minecraft:eggs expands to these three variants.
                    // Reject custom tag additions and require a stocked variant.
                    cell.iter().all(|a| matches!(short(a), "egg" | "blue_egg" | "brown_egg"))
                        && cell.iter().any(|a| self.stock.get(&normalize(a)).copied().unwrap_or(0) > 0)
                } else {
                    cell.iter().all(|a| short(a) == id)
                }
            };
            let Some(i) = remaining.iter().position(|&id| matches(id)) else {
                return false;
            };
            remaining.swap_remove(i);
        }
        true
    }

    fn pantry(&mut self) -> Option<Json> {
        let s = self.s;
        let held = |id: &str| self.stock.get(&normalize(id)).copied().unwrap_or(0);
        // Two wheat and one cocoa yield a full 16-point reserve. Do not
        // start a separate expedition to make a crafting table for them.
        if held("wheat") >= 2 && held("cocoa_beans") > 0
            && self.food_recipe("cookie", 8, &["wheat", "cocoa_beans", "wheat"])
            && (held("crafting_table") > 0 || interact::nearest_block(s, self.world, "crafting_table", 5).is_some())
        {
            return Some(self.craft("cookie", true));
        }
        if ["egg", "brown_egg", "blue_egg"].iter().any(|id| held(id) > 0)
            && self.food_recipe("pumpkin_pie", 1, &["pumpkin", "egg", "sugar"])
        {
            if held("pumpkin") > 0 {
                if held("sugar") > 0 {
                    return Some(self.craft("pumpkin_pie", false));
                }
                if held("sugar_cane") > 0 && self.food_recipe("sugar", 1, &["sugar_cane"])
                {
                    return Some(self.craft("sugar", false));
                }
            } else if held("sugar") > 0 && self.pinned && self.dig {
                let step = self.gather(&["pumpkin"], "pumpkin");
                if step.s("tool").is_some() {
                    return Some(step);
                }
            }
        }
        None
    }

    fn prepared_food(&self) -> u32 {
        self.stock.iter().filter(|(id, _)| !COOK.iter().any(|&(raw, _)| short(id) == raw))
            .filter_map(|(id, n)| Some(food_value(id)?.0 * *n)).sum()
    }

    // The first shield and a full stomach permit a short iron survey
    // with a single substantial meal. Recheck after every flight. This
    // cannot pay for a diamond search, portal entry or a deep lake probe.
    fn rationed_iron(&self, step: &Json) -> bool {
        let s = self.s;
        self.fast_credits && self.tier == 2 && self.survey_lakes && s.on_ground
            && s.health >= 20. && s.food >= 19 && s.feet().y >= 32
            && self.pickup_safe() && s.hurt_time == 0 && s.damage_taken == 0.
            && !s.gliding && s.vehicle_id.is_none() && !s.using_item
            && s.count("shield") > 0 && s.count("furnace") > 0 && s.count("crafting_table") > 0
            && self.count("log") >= 2 && self.prepared_food() >= 6
            && matches!(self.ore_trip(step), Some((2, 24..)))
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) <= 256.)
            && !crate::forage::Forage::default().hunt_available(s,self.world)
    }

    // The reserve protects long descents and dimension changes. A full
    // bar plus one substantial cooked meal can fund another surface leg
    // while we watch for food. Only called after provision() found no
    // direct meal and gear() confirmed the expedition is already equipped.
    fn rationed_bank(&mut self, args: &Json) -> Option<Json> {
        let s = self.s;
        // A spent probe needs fresh bank observations to relocate. A food
        // walk cannot make those observations. Allow only the normal dry
        // surface survey, rechecking the meal and kit at every handoff.
        let conventional = !self.survey_lakes && self.speedcast && self.tier >= 4
            && args.b("conventionalSurvey") == Some(true) && args.get("lakeSearchLegs").is_none()
            && s.health >= 20. && s.food == 20 && deep_meal::equipped(s, 0)
            && deep_meal::reserve(s) >= 6 && !deep_meal::mine_cover(self.world, s.feet());
        if !self.fast_credits || s.food < 18 || s.health < 18.
            || s.feet().y < 48 || s.on_fire || s.in_water || s.in_lava || s.gliding
            || s.vehicle.is_some() || s.using_item || s.damage_taken > 0. || s.hurt_time > 0
            || s.count("water_bucket") == 0 || s.count("bucket") == 0
            || s.count("shield") == 0 || crate::speedcast::igniter(s).is_none()
            || !s.inventory.iter().take(36).flatten().any(|it| it.count > 0
                && it.short().starts_with("cooked_") && food_value(&it.id).is_some_and(|(v,_)| v >= 6))
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
            || !(conventional || self.lake_route())
        { return None; }
        // Real local food still wins. Don't divert for a distant animal
        // or one that cannot be hunted safely from the observed terrain.
        if s.entities.iter().any(|e| e.pos.distance_sqr(s.pos) <= 32.*32.
            && crate::forage::prey(s,e,true).is_some())
            && crate::forage::Forage::default().hunt_available(s,self.world)
        { return None; }
        if conventional {
            // Leave construction, casting, digging and portal transit to
            // the ordinary funded route. Never manufacture a new lake leg.
            let step = self.portal();
            return (step.s("kind") == Some("scout") && step.b("seekLake") != Some(true)
                && step.get("tool").is_none()
                && step.get("lookFor") == Some(&Json::from(vec!["obsidian", "lava"])))
                .then(|| step.with("rationedBank", true));
        }
        // Keep the normal lake debit and cast validation. A completed
        // frame or a spent survey falls back to ordinary provisioning.
        self.direct_frame().filter(|step| step.s("kind") == Some("speedcast")
            || step.s("kind") == Some("scout") && step.b("seekLake") == Some(true))
    }

    // Two raw steaks or porkchops are six safe food points. Do not lose
    // an immediately castable bank to a distant fuel scout. This permits
    // construction only: the normal reserve check still precedes entry.
    fn cast_before_timber(&mut self, meal: &Json) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || !self.survey_lakes || !self.speedcast
            || meal.s("kind") != Some("scout")
            || !meal.get("lookFor")?.as_array()?.iter().any(|id| id.as_str()==Some("oak_log"))
            || s.food != 20 || s.health < 20. || s.count("porkchop") + s.count("beef") < 2
            || s.count("water_bucket") == 0 || s.count("bucket") == 0 || s.count("shield") == 0
            || s.count("furnace") == 0 || crate::speedcast::igniter(s).is_none()
            || s.gliding || s.vehicle.is_some() || s.using_item || s.damage_taken > 0. || s.hurt_time > 0
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
            || self.near("lava").is_none() || !self.lake_route() || self.gear().is_some()
        { return None; }
        crate::speedcast::hint_with_break(s, self.world, self.dig)
            .filter(|p| p.s("kind")==Some("speedcast") && p.get("base").is_some())
    }

    // At the mine exit the final two planks may be the only replacement
    // handles. Convert one log, or take one exposed adjacent trunk segment
    // on the existing bank route. Never start another scouting leg for fuel.
    fn bank_meal_timber(&mut self, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let f = s.feet();
        if !self.fast_start || s.creative || s.gliding || s.food < 18 || s.health < 18.
            || s.count("shield") == 0 || s.count("crafting_table") == 0
            || s.inventory.iter().take(36).filter(|it| it.is_none()).count() < 4
            || s.entities.iter().any(|e| e.is_player)
            || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || !self.reserve_ready(events, "bankMealBoards")
        { return None; }
        for &log in LOGS {
            if s.count(log) > 0 && self.usable_meal_log(log) {
                let step = self.craft(&planks(log), false);
                return (step.s("tool") == Some("crafting.craft")).then(||
                    step.with("bankMealBoards", true)
                        .with("reason", "Convert one carried log to cook rations and keep replacement handles."));
            }
        }
        if f.y < 48 || !self.reserve_ready(events, "bankMealLog") || self.count("log") > 0 {
            return None;
        }
        self.adjacent_meal_log().map(|step| step.with("bankMealLog", true))
    }

    // Do not recover and replace the first table for the axe if the
    // same stance already supplies both tools. The ordinary pick remains
    // the fallback after any failed receipt or change in terrain.
    fn daytime_tools(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || !self.survey_lakes || self.tier != 1
            || next.s("tool") != Some("crafting.craft")
            || next.get("arguments")?.s("item") != Some("minecraft:stone_pickaxe")
            || !matches!(s.day_time, Some(0..10500)) || !self.pickup_safe()
            || s.food < 18 || s.health < 18. || s.gliding || s.damage_taken > 0.
            || s.count("crafting_table")==0 || s.count("diamond")>=3 || s.count("obsidian")>0
            || ["obsidian","diamond_ore","deepslate_diamond_ore","nether_portal"].iter()
                .any(|id| self.nearest.contains_key(*id))
            || s.inventory.iter().flatten().any(|i| i.short().ends_with("_axe") || i.short().ends_with("_sword"))
        { return None; }
        let recent = || events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(),"world_left"|"world_joined") && s.millis.saturating_sub(e.at_ms)<120_000);
        let attempted = |key:&str| recent().any(|e| e.kind=="mission_step_started" && e.data.b(key)==Some(true));
        if attempted("stonePair") { return None; }
        let mut pair = next.clone();
        workshop::batch_gear(s,&mut pair,&["stone_pickaxe","stone_axe"]);
        if pair.get("arguments")?.get("items").is_some() {
            return Some(pair.with("stonePair",true));
        }

        // Only delay a ready pick when the normal recipes demonstrably
        // accept six cobble and four sticks. Never scout for missing stock.
        for id in ["stone_pickaxe","stone_axe"] {
            let r=workshop::find_recipe(s,id)?;
            if r.result_count!=1 || r.ingredients.len()!=5 || r.ingredients.iter().enumerate()
                .any(|(i,v)| !v.iter().any(|it|short(it)==if i<3 {"cobblestone"} else {"stick"}))
            { return None; }
        }
        let handles=s.count("stick")<4;
        if handles {
            let r=workshop::find_recipe(s,"stick")?;
            if attempted("pairHandles") || !r.fits_2x2() || r.result_count!=4 || r.ingredients.len()!=2
                || !r.ingredients.iter().flatten().all(|id| id.ends_with("_planks"))
                || !workshop::can_craft(r,&self.stock)
            { return None; }
        }
        let held=s.count("cobblestone");
        if held>=6 {
            return handles.then(||self.craft("stick",false).with("pairHandles",true));
        }
        let missing=6-held;
        if missing>3 || !self.surveyed || !s.inventory.iter().take(36).flatten().any(|i|
            i.short()=="wooden_pickaxe" && i.durability_left().is_some_and(|n|n>missing+3))
        { return None; }
        let mut opened=Vec::new();
        let mut starts=0;
        for e in recent().filter(|e| e.data.get("pairStone").is_some()) {
            if e.kind=="mission_step_started" {
                starts+=1;
                if starts>=3 || e.data.i("pairStone")? >= i64::from(held) { return None; }
            } else if e.kind=="mission_step_verified" {
                opened.push(e.data.get("observedAt")?.clone());
            }
        }

        // Use only stone walls identified by the existing local survey.
        // Never cut through a return tread. Open head first, then allow a
        // lower cut only beneath our own verified opening.
        let f=s.feet();
        let rock=self.sources.get("stone")?;
        let stable=|p|self.world.block(p).is_some_and(|b| b.standable() && b.full() && !b.falls
            && !b.dangerous && b.fluid==crate::blocks::Fluid::None);
        if !stable(f.down()) {return None;}
        let ticks=|b:&crate::blocks::BlockInfo|crate::inventory::route_break_ticks(s,b);
        let mut ctx=PathContext::new(self.world,&ticks);
        ctx.allow_water=false;
        let mut available=0;
        let mut first=None;
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let base=f.offset(dx,0,dz);
            let head=base.up();
            if !rock.contains(&base) || !stable(base.down()) || !stable(head.up())
                || ctx.clear_cost(base)>=path::cost::INF {continue;}
            let (p,count)=if rock.contains(&head) && ctx.clear_cost(head)<path::cost::INF {
                (head,2)
            } else if opened.contains(&Json::from(head.arr())) && self.world.block(head)?.is_air() {
                (base,1)
            } else {continue};
            if interact::exposed_hit(self.world,s.eye(),p).is_none() {continue;}
            first.get_or_insert(p);
            available+=count;
            if available>=missing {break;}
        }
        if available<missing {return None;}
        Some(gain("gather","Finish both stone tools from this exposed wall before placing the table.",
            "baritone.mine",Json::obj().with("blocks",vec![normalize("stone")]).with("quantity",1),
            "cobblestone",held+1).with("observedAt",first?.arr()).with("dimension",s.dimension.as_str())
            .with("noTerrainEdits",true).with("pairStone",held))
    }

    // At dusk an approach can be interrupted between the first table
    // and the first stone vein. Put the weapon first, but only when the
    // exact recipes also fund the scheduled pick in the same table job.
    fn dusk_tools(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || self.tier > 1 || !matches!(s.day_time,Some(10500..22200))
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.gliding
            || s.hurt_time > 0 || s.damage_taken > 0. || s.health < 16. || s.food <= 10
            || s.using_item || s.menu.is_some() || s.vehicle_id.is_some() || s.screen_open
            || s.count("crafting_table") == 0
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 100.)
        { return None; }
        // The common three-log start spends all four sticks on this
        // pair. Take an exposed remaining trunk before leaving for stone.
        if self.tier == 1 && s.count("wooden_axe") > 0 && s.count("stick") < 2
            && self.count("planks") < 2 && self.count("log") == 0
            && (next.get("lookFor").and_then(Json::as_array).is_some_and(|v|v.iter().any(|id|id.as_str()==Some("stone")))
                || next.get("arguments").and_then(|a|a.get("blocks")).and_then(Json::as_array)
                    .is_some_and(|v|v.iter().any(|id|id.as_str()==Some("minecraft:stone"))))
        {
            return self.adjacent_meal_log().map(|step|step.with("optionalTimber",true)
                .with("reason","Recover handles for the stone upgrade before leaving the trunk."));
        }
        if next.s("tool") != Some("crafting.craft")
            || s.inventory.iter().flatten().any(|i| i.short().ends_with("_axe") || i.short().ends_with("_sword"))
            || events.events.iter().rev().take_while(|e|
                !matches!(e.kind.as_str(),"world_left"|"world_joined") && s.millis.saturating_sub(e.at_ms)<120_000)
                .any(|e| e.kind=="mission_step_started" && e.data.b("duskTools")==Some(true))
        { return None; }
        let pick = match next.get("arguments")?.s("item")? {
            "minecraft:wooden_pickaxe" if self.tier == 0 => "wooden_pickaxe",
            "minecraft:stone_pickaxe" if self.tier == 1 => "stone_pickaxe",
            _ => return None,
        };
        for axe in ["stone_axe","wooden_axe"] {
            let mut step = self.craft(axe,true);
            if step.s("tool") != Some("crafting.craft") { continue; }
            workshop::batch_gear(s,&mut step,&[axe,pick]);
            if step.get("arguments")?.get("items").and_then(Json::as_array).is_some_and(|v|v.len()==2) {
                return Some(step.with("duskTools",true)
                    .with("reason","Prepare a melee weapon before the first mine trip and verify both tools."));
            }
        }
        None
    }

    // Take at most one extra reachable log before table placement and
    // cleanup move us away from the trunk. Three boards buy the wooden
    // pick. The wooden pick, stone pick and axe together cost six sticks.
    // A two-item meal needs 400 ticks, or two boards in a private furnace.
    fn starter_timber(&self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if self.tier != 0 || !self.fast_start || !s.integrated || s.creative || s.gliding
            || s.feet().y < 48 || s.health < 20. || s.food < 20 || s.count("crafting_table") == 0
            || self.count("log") > 0 || s.count("stone_axe") > 0
            || next.s("tool") != Some("crafting.craft")
            || next.get("arguments")?.s("item") != Some("minecraft:wooden_pickaxe")
            || !self.reserve_ready(events, "starterTimber")
        { return None; }
        let handles = 2 * 6u32.saturating_sub(s.count("stick")).div_ceil(4);
        let fuel = self.stock.iter().any(|(id, &count)| {
            short(id) != "stick" && !id.ends_with("_planks") && workshop::automatic_fuel(id, "minecraft:mutton")
                && workshop::burn_ticks(id).is_some_and(|ticks| ticks.saturating_mul(count) >= 400)
        });
        let cooking = if fuel || self.prepared_food() >= TRAVEL_MINIMUM { 0 } else { 2 };
        if self.count("planks") >= 3 + handles + cooking { return None; }
        self.adjacent_meal_log().map(|step| step.with("starterTimber", true).with("optionalTimber", true)
            .with("reason", "Keep enough wood for the first picks, axe handles and cooking before leaving the tree."))
    }

    fn usable_meal_log(&self, log: &str) -> bool {
        let boards = planks(log);
        let sticks = short(&self.s.dimension) == "the_nether" && log.ends_with("_stem")
            && workshop::find_recipe(self.s,"stick").is_some_and(|r| r.fits_2x2()
                && r.result_count == 4 && r.ingredients.len() == 2
                && r.ingredients.iter().all(|opts| opts.iter().any(|id| short(id)==boards)));
        (sticks || log.ends_with("_log") && workshop::burn_ticks(&boards) == Some(300))
            && workshop::find_recipe(self.s, &boards).is_some_and(|r| r.fits_2x2()
                && r.result_count == 4 && r.ingredients.len() == 1
                && r.ingredients[0].iter().any(|id| short(id) == log))
    }

    fn adjacent_meal_log(&self) -> Option<Json> {
        let s = self.s;
        let f = s.feet();
        let w = self.world;
        let dry = |p| w.block(p).is_some_and(|b| b.full() && b.standable()
            && !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None);
        if !dry(f.down()) { return None; }
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let foot = f.offset(dx,0,dz);
            if !dry(foot.down()) { continue; }
            for h in 0..=3 {
                let p = foot.offset(0,h,0);
                let Some(block) = w.block(p) else { break };
                if block.is_air() { continue; }
                let id = block.id.as_str();
                if !LOGS.contains(&id) || !block.breakable() || block.avoid_break || !self.usable_meal_log(id)
                    || interact::exposed_hit(w, s.eye(), p).is_none()
                    || [p.up(),p.offset(1,0,0),p.offset(-1,0,0),p.offset(0,0,1),p.offset(0,0,-1)]
                        .into_iter().any(|q| w.block(q).is_none_or(|b|
                            b.fluid != crate::blocks::Fluid::None || b.dangerous || q == p.up() && b.falls))
                { break; }
                return Some(gain("gather", "Take one exposed log for cooking before searching the bank.",
                    "baritone.mine", Json::obj().with("blocks", vec![normalize(id)]).with("quantity",1),
                    id, 1).with("observedAt", p.arr()).with("dimension", s.dimension.as_str())
                    .with("noTerrainEdits", true));
            }
        }
        None
    }

    // Three raw beef pass the ordinary eight-point travel gate. Once the
    // mining bill is paid, turn them into a real reserve before a long bank
    // survey or Nether crossing. Never start a food, fuel or station search.
    // A long bank survey can consume the whole raw stack before the next
    // food check. Prepare the missing station or fuel from carried stock
    // only when the entire three-meal load is already funded.
    fn relocation_kitchen(&mut self, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let stack = |id: &str, n: u32| s.inventory.iter().take(36).flatten()
            .any(|it| it.short() == id && it.count >= n);
        let furnace = stack("furnace", 1);
        let boards = s.inventory.iter().take(36).flatten().any(|it|
            it.short().ends_with("_planks") && it.count >= 4 && workshop::burn_ticks(&it.id) == Some(300));
        let fuel = boards || stack("coal", 1) || stack("charcoal", 1);
        if furnace && fuel || s.food < 16 || !stack("crafting_table", 1)
            || s.count("raw_iron") > 0 || !stack("beef", 3) && !stack("porkchop", 3)
            || s.inventory.iter().take(36).filter(|it| it.is_none()).count()
                < 2 + usize::from(!fuel) + usize::from(!furnace)
        { return None; }
        if !furnace {
            // Keep the portal and probe reserve. Do not spend a new
            // furnace if an existing station is still awaiting recovery.
            if s.count("cobblestone") < 8 + 16 || !stack("cobblestone", 8)
                || interact::nearest_block(s, self.world, "furnace", 5).is_some()
            { return None; }
            let r = workshop::find_recipe(s, "furnace")?;
            if r.result_count != 1 || r.width != 3 || r.height != 3
                || r.ingredients.len() != 8 || !r.ingredients.iter().all(|opts|
                    opts.iter().any(|id| short(id) == "cobblestone"))
                || !workshop::can_craft(r, &self.stock)
            { return None; }
        }
        let (item, flag) = if !fuel {
            // Avoid spending a log if existing planks may already cover
            // the ordinary two-meal job. Leave one log plus two handles.
            if self.count("planks") > 0 || self.count("log") < 2 { return None; }
            let log = LOGS.iter().copied().find(|id| stack(id, 1) && self.usable_meal_log(id))?;
            (planks(log), "surveyMealBoards")
        } else {
            ("furnace".to_owned(), "surveyMealFurnace")
        };
        if !self.pickup_ready(events, flag) || events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(), "world_joined" | "world_left") && s.millis.saturating_sub(e.at_ms) < 120_000)
            .any(|e| e.kind == "mission_ended" && e.data.get("next").is_some_and(|n| n.b(flag)==Some(true)))
        { return None; }
        workshop::station_site(s, self.world, &[])?;
        let step = self.craft(&item, fuel);
        (step.s("tool") == Some("crafting.craft")).then(|| step.with(flag, true)
            .with("reason", "Prepare a full batch of carried meat before the next bank survey."))
    }

    fn portal_meal(&mut self, next: &Json, events: &EventStore, args: &Json) -> Option<Json> {
        let s = self.s;
        // A cooked chicken plus raw beef covers ordinary travel but not
        // the cooked reserve for the deep probe. Use an existing dry site
        // before a blind descent rather than hoping the shaft has one.
        let optional_armor = next.b("beforeOptionalArmor") == Some(true);
        let descending = self.fast_credits && !self.survey_lakes && self.tier == 3
            && args.b("prepareDeepMeal") == Some(true) && args.b("explore") != Some(false)
            && args.b("returnForHandles") != Some(true)
            && (if optional_armor {
                s.inventory.iter().take(36).flatten().any(|it| it.count > 0 && pick_tier(it.short()) >= 3
                    && it.durability_left().is_some_and(|left| left > 3))
            } else {
                next.i("nearbyMatches") == Some(0) && matches!(self.ore_trip(next), Some((3, 1..)))
            })
            && self.pickup_safe() && s.health >= 18. && s.food >= 18 && s.damage_taken == 0.
            && !s.dead && !s.gliding && s.vehicle_id.is_none()
            && s.count("water_bucket") > 0 && s.count("crafting_table") > 0
            && s.count("shield") > 0 && s.count("iron_chestplate") > 0
            && crate::speedcast::igniter(s).is_some()
            && (s.count("stick") >= 2 || self.count("planks") >= 2 || self.plank_source(LOGS).is_some())
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) <= 144.);
        let deep = descending || self.can_cast && deep_meal::before_probe(s,self.world,next,args);
        // A fresh surface probe can wait for another site. Do not commit
        // the private furnace or its fuel inside the same threat radius
        // that would prevent us recovering an interrupted meal.
        let surface_probe = deep && !descending && args.b("prepareSurfaceProbe") == Some(true);
        // During relocation, raw food can clear the travel threshold but
        // eating it one at a time never funds the next descent. Cook a full
        // two-steak load here, with an existing furnace and carried fuel.
        let relocating = self.fast_credits && !self.survey_lakes && self.tier >= 4
            && args.b("conventionalSurvey") == Some(true) && args.get("lakeSearchLegs").is_none()
            && args.b("explore") != Some(false) && next.s("kind") == Some("scout")
            && next.get("lookFor") == Some(&Json::from(vec!["obsidian", "lava"]))
            && s.count("shield") > 0 && (s.count("beef") >= 2 || s.count("porkchop") >= 2)
            && deep_meal::hungry_bank(s, self.world);
        if (surface_probe || relocating) && s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(s.pos) <= 256.)
        {
            return None;
        }
        // End crystals can erase an entire first pass. Two steaks were
        // exhausted recovering from the landing alone. Use one private
        // furnace batch for up to four substantial meals at the last safe
        // Overworld stop, never a fuel, station or animal detour.
        let final_meal = next.s("kind") == Some("enter_end") && self.pickup_safe()
            && s.integrated && !s.creative && !s.dead && !s.gliding && s.vehicle_id.is_none()
            && s.damage_taken == 0. && args.b("creditsRun") == Some(true)
            && !s.entities.iter().any(|e| e.short_kind() == "player");
        if !(deep || relocating || final_meal || next.s("kind") == Some("enter_portal")
            || next.s("kind") == Some("scout") && next.b("seekLake") == Some(true))
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.vehicle.is_some()
            || s.using_item || s.health < 16. || s.food <= 14
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 100.)
        {
            return None;
        }
        if relocating && !deep && next.i("nearbyMatches") == Some(0)
            && let Some(step) = self.relocation_kitchen(events)
        {
            return Some(step);
        }
        let ready = if final_meal {
            self.stock.iter().filter(|(id, _)| food_value(id).is_some_and(|(n, _)| n >= 5))
                .map(|(_, n)| *n).sum()
        } else if deep { deep_meal::reserve(s) } else { self.prepared_food() };
        let target = if final_meal { 4 } else if deep { TRAVEL_MINIMUM } else { FOOD_RESERVE };
        if !final_meal && s.food < 18 && ready >= FOOD_RESERVE {
            // Even the largest meal leaves the eight-point travel minimum.
            return Some(self.provision());
        }
        let stock = |id: &str| self.stock.get(&normalize(id)).copied().unwrap_or(0);
        // Loose ore from the return stair need not veto the only
        // conventional lava probe. Charge a whole cold coal item for
        // the meal and reserve enough separate fuel for every ingot.
        let ore = stock("raw_iron");
        let coal = stock("coal") + stock("charcoal");
        let spare = deep && self.tier >= 4 && coal.saturating_sub(1) >= ore.div_ceil(8);
        // A late probe may carry one loose ore and no coal. Four boards
        // fund two cold starts and still leave a pair for handles. Never
        // combine unlike wood or spend a partial coal reserve in this case.
        let board_reserve = deep && self.tier >= 4 && ore == 1 && coal == 0;
        if ready >= target || !self.can_cast || stock("furnace") == 0 || (ore > 0 && !spare && !board_reserve)
            || s.inventory.iter().take(36).filter(|it| it.is_none()).count() < 2
        {
            return None;
        }
        // A cold furnace consumes the entire last fuel item. Prefer coal
        // or charcoal, or use a single stack of spare boards while keeping
        // two replacement handles. Never burn tools, sticks or the table.
        // The loaded diamond pick already covers the entire shaft and
        // return. An independent iron pick can cover incidental surface
        // work instead of reserving the last two planks for handles.
        let spare_pick = (surface_probe || relocating) && ore == 0 && s.count("crafting_table") > 0
            && s.inventory.iter().take(36).flatten().any(|it| it.short()=="iron_pickaxe"
                && it.count==1 && it.durability_left().is_some_and(|left|left>=96));
        let fuel = self.stock.iter().filter_map(|(id, &n)| {
            let capacity = match short(id) {
                "coal" | "charcoal" if n > 0 => 8,
                name if name.ends_with("_planks") && workshop::burn_ticks(id) == Some(300) => {
                    if board_reserve {
                        return s.inventory.iter().take(36).flatten()
                            .any(|it| it.id==*id && it.count>=4).then(||(id.clone(),1));
                    }
                    let other_pair = self.stock.iter().any(|(other, &m)|
                        other != id && other.ends_with("_planks") && m >= 2);
                    let reserve = 2 * u32::from(stock("stick") < 2 && !other_pair && !spare_pick);
                    (n.saturating_sub(reserve) * 3 / 2).min(8)
                },
                _ => 0,
            };
            (capacity > 0).then_some((id.clone(), capacity))
        }).max_by_key(|(id, n)| (matches!(short(id), "coal" | "charcoal"), *n));
        let batch = |capacity: u32| COOK.iter().copied().filter_map(|(raw, cooked)| {
            let value = food_value(cooked)?.0;
            let missing = if final_meal { target - ready } else { (target - ready).div_ceil(value) };
            let count = stock(raw).min(capacity).min(missing);
            (count > 0 && (!deep || ready + count * value >= target)
                && (!relocating || count == 2 && value == 8))
                .then_some((raw, cooked, count, value))
        }).max_by_key(|&(_, _, n, value)| (n * value, value));
        // A long survey can reach the next meal stop under mob pressure.
        // If a dry site is already available, use loose leaf litter for a
        // complete load before moving on. Split stacks or a single underfunded
        // meal must not displace the usual coal/board plan or a live bank.
        let leaves = normalize("leaf_litter");
        if (optional_armor || !deep && next.b("seekLake") == Some(true))
            && s.hurt_time == 0 && s.damage_taken == 0.
            && s.food >= 18 && s.health >= 18.
            && let Some((raw,cooked,count,value)) = batch(8)
            && ready + count * value >= target
            && let Some(burn) = workshop::burn_ticks(&leaves)
            && s.inventory.iter().take(36).flatten()
                .any(|it| it.id == leaves && it.count.saturating_mul(burn) >= count * 200)
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) <= 256.)
        {
            workshop::station_site(s, self.world, &[])?;
            return Some(self.smelt_job(raw, cooked, count, Some(leaves))
                .with("reason", if optional_armor {
                    "Cook the missing deep ration with leaf litter before prospecting for optional armor."
                } else { "Use carried leaf litter for a full food reserve before surveying the next bank." }));
        }
        // The armor handoff must not spend the boards reserved for tools
        // or start a fuel trip. Keep the original ore target on refusal.
        if optional_armor { return None; }
        // One log yields four boards. Even with two reserved for handles
        // the remaining pair cooks three items. Require a complete meal,
        // room for the boards and the same safe furnace site as a real job.
        if deep && fuel.as_ref().is_none_or(|(_,n)| batch(*n).is_none())
            && batch(if board_reserve {1} else {3}).is_some() && self.pickup_ready(events,"deepMealBoards")
            && s.inventory.iter().take(36).filter(|it| it.is_none()).count() >= 3
        {
            let log = LOGS.iter().copied().find(|id| stock(id) > 0 && self.usable_meal_log(id))?;
            workshop::station_site(s,self.world,&[])?;
            let step = self.craft(&planks(log),false);
            return (step.s("tool")==Some("crafting.craft")).then(||
                step.with("deepMealBoards",true)
                    .with("reason","Use one carried log to cook a deep mining ration and keep two handles."));
        }
        let Some((fuel, capacity)) = fuel else {
            if next.b("seekLake") != Some(true) || ready >= TRAVEL_MINIMUM
                || !COOK.iter().any(|&(raw, _)| stock(raw) > 0)
            { return None; }
            workshop::station_site(s, self.world, &[])?;
            return self.bank_meal_timber(events);
        };
        let (raw, cooked, mut count, value) = batch(capacity)?;
        if relocating && (!s.inventory.iter().take(36).flatten().any(|it| it.short() == raw && it.count >= count)
            || !workshop::burn_ticks(&fuel).is_some_and(|ticks| s.inventory.iter().take(36).flatten()
                .any(|it| it.id == fuel && it.count.saturating_mul(ticks) >= count * 200)))
        {
            return None;
        }
        // Two planks burn for exactly three steaks. On a long survey use
        // that last cook before cleanup discards the remaining burn time.
        if relocating && count == 2 && capacity >= 3
            && s.inventory.iter().take(36).flatten().any(|it| it.short() == raw && it.count >= 3)
            && workshop::burn_ticks(&fuel).is_some_and(|ticks| s.inventory.iter().take(36).flatten()
                .any(|it| it.id == fuel && it.count.saturating_mul(ticks) >= 600))
        {
            count = 3;
        }
        // A single steak funds the short probe but stops the later gallery.
        // Add at most one item to this same load, only if that reaches the
        // full reserve from existing stacks and already budgeted fuel.
        if deep && !descending && count < capacity
            && ready + count * value < deep_meal::GALLERY_RESERVE
            && ready + (count + 1) * value >= deep_meal::GALLERY_RESERVE
            && deep_meal::can_batch_gallery(s, args)
            && s.inventory.iter().take(36).flatten().any(|it| it.short() == raw && it.count > count)
            && workshop::burn_ticks(&fuel).is_some_and(|ticks| s.inventory.iter().take(36).flatten()
                .any(|it| it.id == fuel && it.count.saturating_mul(ticks) >= (count + 1) * 200))
        {
            count += 1;
        }
        // A pair of six-point meals clears departure but loses the probe
        // reserve after just one bite. Finish one extra in this same load
        // when a bite of the new food would otherwise strand us. Never
        // borrow handles or ore fuel, or make another trip for ingredients.
        if surface_probe && ore == 0 && count < capacity && value < target
            && ready + (count - 1) * value < target
            && s.inventory.iter().take(36).flatten().any(|it| it.short() == raw && it.count > count)
            && workshop::burn_ticks(&fuel).is_some_and(|ticks| s.inventory.iter().take(36).flatten()
                .any(|it| it.id == fuel && it.count.saturating_mul(ticks) >= (count + 1) * 200))
        {
            count += 1;
        }
        workshop::station_site(s, self.world, &[])?;
        Some(self.smelt_job(raw, cooked, count, Some(fuel))
            .with("reason", if final_meal { "Cook carried food for recovery after entering the End." }
                else if deep { "Cook a carried ration for the deep mining route." }
                else { "Cook carried food before the bank survey or Nether crossing." }))
    }

    // Only the gain over the raw food already carried counts toward the
    // reserve. Reuse the same batch limit when checking a partial fuel load.
    fn meal_count(&self, raw: &str, cooked: &str) -> Option<u32> {
        let available = *self.stock.get(&normalize(raw))?;
        let before = if raw == "chicken" { 0 } else { food_value(raw)?.0 };
        let gain = food_value(cooked)?.0.checked_sub(before)?.max(1);
        (available > 0).then_some(FOOD_RESERVE.saturating_sub(self.nutrition).div_ceil(gain).min(available))
    }

    // Never send a hungry Nether traveller scouting for Overworld logs.
    // Stems cannot burn, but their planks make ordinary four-stick batches.
    fn nether_chicken(&mut self) -> Option<Json> {
        let s = self.s;
        if s.count("furnace")==0 || self.tier==0 || !self.can_cast { return None; }
        if !s.on_ground || s.in_lava || s.on_fire || s.damage_taken>0. || s.hurt_time>0 {
            return Some(advice("escape","Get clear before cooking a recovery meal.",&[]));
        }
        let need = (18 - s.food).div_ceil(6).min(s.count("chicken"));
        if workshop::choose_fuel(s,"minecraft:chicken",need).is_some() {
            return Some(self.smelt("chicken","cooked_chicken",need));
        }
        if s.count("warped_planks") + s.count("crimson_planks") >= 2 {
            let step = self.craft("stick",false);
            if step.s("tool")==Some("crafting.craft") { return Some(step); }
        }
        if let Some(source) = self.plank_source(LOGS) {
            let step = self.craft(&planks(source),false);
            if step.s("tool")==Some("crafting.craft") { return Some(step); }
        }
        if let Some((count,_)) = workshop::rescue_fuel(s) {
            let mut job = self.smelt_job("chicken","cooked_chicken",count,None);
            let args = job.get_mut("arguments")?;
            args.set("netherChicken",true);
            args.set("freshWorld",true);
            args.set("creditsRun",true);
            return Some(job.with("reason","Combine spare fuel for a cooked recovery meal before continuing."));
        }
        if s.inventory.iter().take(36).any(Option::is_none) && s.count("stone_axe")+s.count("iron_axe")+s.count("diamond_axe")>0 {
            return self.adjacent_meal_log();
        }
        None
    }

    // After the first meal, a distant rabbit is not a reason to walk
    // past every tree. Keep the normal hunt for close prey and larger herds.
    // Use only the existing pinned gather and crafting policy, never open
    // a new shaft to look for stone on this hunger budget.
    fn hunting_tool(&mut self) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || self.tier > 1 || !(11..=14).contains(&s.food)
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.hurt_time > 0
            || s.damage_taken > 0. || s.health < 16. || s.using_item || s.menu.is_some()
            || s.inventory.iter().take(36).filter(|it| it.is_none()).count() < 2
            || s.inventory.iter().flatten().any(|i| i.short().ends_with("_axe") || i.short().ends_with("_sword"))
            || s.entities.iter().any(|e| e.alive && (matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken")
                || (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos) < 100.))
            || crate::forage::Forage::default().close_prey(s, self.world)
        { return None; }
        let step = if self.tier == 0 {
            self.need("wooden_pickaxe", 1)
        } else {
            self.need("stone_axe", 1)
        };
        match step.s("kind") {
            Some("craft") => Some(step),
            Some("gather") => {
                let [x,y,z] = step.get("observedAt")?.as_array()?.as_slice() else { return None };
                let p = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
                crate::clear_area::visible_target(self.world, s.eye(), p)
                    .then(|| step.with("noTerrainEdits",true))
            }
            Some("scout") if self.tier == 0 && step.get("lookFor")?.as_array()?.iter().all(|id|
                id.as_str().is_some_and(|v| v.ends_with("_log") || v.ends_with("_stem"))) => Some(step),
            _ => None,
        }
    }

    fn provision(&mut self) -> Json {
        let s = self.s;
        if s.food < 18 && self.nutrition > 0 {
            // player.eat excludes raw chicken, as does our nutrition count.
            return advice("eat", "Restore hunger before travelling.", &[])
                .with("tool", "player.eat")
                .with("arguments", Json::obj())
                .with("verify", vec![Json::obj().with("kind", "food").with("minimum", s.food + 1)]);
        }
        self.note("food_nutrition", self.nutrition, FOOD_RESERVE);
        if let Some(step) = self.pantry() {
            return step;
        }
        if s.count("wheat") >= 3 || s.count("hay_block") > 0 {
            return self.need("bread", s.count("bread") + 1);
        }
        let cook = COOK.iter().copied().find_map(|(raw, cooked)|
            Some((raw, cooked, self.meal_count(raw, cooked)?)));
        if let Some((raw, cooked, count)) = cook
            && s.count("furnace") > 0
            && workshop::choose_fuel(s, &normalize(raw), 1).is_some()
        {
            return self.smelt(raw, cooked, count);
        }
        let sources = [
            ("carrots", "carrot", 7),
            ("potatoes", "potato", 7),
            ("beetroots", "beetroot", 3),
            ("melon", "melon_slice", 0),
            ("sweet_berry_bush", "sweet_berries", 3),
            ("wheat", "wheat", 7),
            ("hay_block", "hay_block", 0),
        ];
        for (crop, drop, age) in sources {
            let Some(p) = self.near(crop) else { continue };
            let ripe = |q| {
                self.world
                    .state_string(q)
                    .is_some_and(|state| property(&state, "age").and_then(|a| a.parse::<u32>().ok()) == Some(age))
            };
            if self.pinned && crop == "sweet_berry_bush" {
                // The mission executor cannot right-click bushes. Keep looking for food.
                continue;
            }
            if self.pinned && age > 0 {
                self.sources.get_mut(crop).unwrap().retain(|&q| ripe(q));
            } else if age > 0 && !ripe(p) {
                // The generic mining tool always selects a nearest block of
                // this type. Do not send it through an unripe row to reach a
                // mature plant. Give a precise harvest location instead.
                if let Some(other) = self
                    .sources
                    .get(crop)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&q| q != p && ripe(q))
                    .min_by_key(|&q| q.dist_sqr(s.feet()))
                    .filter(|&q| self.accessible(q))
                {
                    return advice(
                        "harvest",
                        "Approach the ripe plant directly. Leave the nearer immature crop intact.",
                        &["Replant after harvest"],
                    )
                    .with("observedAt", other.arr())
                    .with("crop", crop)
                    .with("drop", drop);
                }
                continue;
            }
            if crop == "sweet_berry_bush" {
                if self.accessible(p) {
                    return advice(
                        "harvest",
                        "Use the ripe bush from an adjacent block and collect the berries.",
                        &["Leave the bush in place to regrow"],
                    )
                    .with("observedAt", p.arr());
                }
                continue;
            }
            let step = self.gather(&[crop], drop);
            if step.s("tool").is_some() {
                return step.with("replant", age > 0);
            }
        }
        // Beach pickups are a last resort. Do not dive for kelp or
        // bootstrap a furnace, tools or fuel for a one-point food.
        if self.stock.get("minecraft:dried_kelp_block").copied().unwrap_or(0) > 0
            && self.food_recipe("dried_kelp", 9, &["dried_kelp_block"])
        {
            return self.craft("dried_kelp", false);
        }
        let kelp = self.stock.get("minecraft:kelp").copied().unwrap_or(0);
        if kelp > 0 && self.stock.get("minecraft:furnace").copied().unwrap_or(0) > 0
            && workshop::choose_fuel(s, "minecraft:kelp", 1).is_some()
        {
            let batch = kelp.min(FOOD_RESERVE.saturating_sub(self.nutrition)).min(8);
            if batch > 0 {
                return self.smelt("kelp", "dried_kelp", batch);
            }
        }
        if let Some((raw, cooked, count)) = cook {
            return self.smelt(raw, cooked, count);
        }
        advice(
            "forage",
            "No reachable ripe crop or prepared meal was verified in the survey.",
            &[
                "Look for melons or ripe berries",
                "Collect hay and turn it into wheat",
                "Fish and cook the catch",
                "Use a known food cache",
            ],
        )
        .with(
            "lookFor",
            sources
                .into_iter()
                .map(|(crop, _, _)| crop)
                .filter(|&crop| !self.pinned || crop != "sweet_berry_bush")
                .collect::<Vec<_>>(),
        )
    }

    fn ranged_recipe(s: &Snapshot, want_bow: bool) -> Option<&crate::snapshot::RecipeInfo> {
        let craft = if want_bow { "bow" } else { "arrow" };
        let r = workshop::find_recipe(s, craft)?;
        // Pin the inspected recipe. An unfamiliar arrow variant that
        // consumes two flints could otherwise take the ignition reserve.
        let expected: &[&str] = if want_bow {
            &["stick", "stick", "stick", "string", "string", "string"]
        } else {
            &["feather", "flint", "stick"]
        };
        let mut cells = r.ingredients.iter().map(|options| {
            let id = short(options.first()?);
            options.iter().all(|v| short(v) == id).then_some(id)
        }).collect::<Option<Vec<_>>>()?;
        cells.sort_unstable();
        let output = if want_bow { 1 } else { 4 };
        if cells != expected || r.result_count != output { return None; }
        Some(r)
    }

    // Preparation is opportunistic. Never turn a shortage of feathers, string
    // or a recipe into a second mandatory expedition.
    fn ranged(&mut self, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let recent = || {
            events.events.iter().rev().take_while(|e| {
                !matches!(e.kind.as_str(), "world_left" | "world_joined") && s.millis.saturating_sub(e.at_ms) < 120_000
            })
        };
        if recent().any(|e| {
            e.kind == "mission_ended" && e.data.get("next").is_some_and(|n| n.b("optionalRanged") == Some(true))
        }) {
            return None;
        }
        let stock = |id: &str| self.stock.get(&normalize(id)).copied().unwrap_or(0);
        let bow = usable_bow(s);
        let arrows = ammo(s);
        // A damaged skeleton drop can still shoot but may not even cover
        // one shot at each crystal. Count usable durability across all
        // carried bows before making a spare from already collected string.
        let short_bow = bow && arrows >= 10 && s.inventory.iter().take(36).flatten()
            .filter(|i| i.short() == "bow" && i.count > 0)
            .map(|i| i.durability_left().unwrap_or(12).saturating_sub(2).min(10))
            .sum::<u32>() < 10;
        let want_bow = (!bow || short_bow) && stock("string") >= 3;
        let want_arrows = (bow || want_bow) && arrows < 24 && stock("feather") > 0;
        if !want_bow && !want_arrows {
            return None;
        }
        if stock("crafting_table") == 0 && interact::nearest_block(s, self.world, "crafting_table", 5).is_none() {
            return None;
        }
        // Keep one flint for portal ignition until an igniter is already ready.
        let reserve = u32::from(crate::speedcast::igniter(s).is_none());
        let craft = if want_bow { "bow" } else { "arrow" };
        let r = Self::ranged_recipe(s, want_bow)?;
        let output = r.result_count;
        // A first bow can spend the last pick handles and remain empty
        // for the entire trip. Require an actual arrow or a funded first
        // batch. A skeleton/chicken opportunity remains with the caller.
        let first_batch = self.fast_credits && want_bow && arrows == 0;
        if self.fast_credits && (!self.pickup_safe() || s.damage_taken > 0.
            || s.gliding || s.inventory_pending || self.prepared_food() < TRAVEL_MINIMUM)
        { return None; }
        if first_batch {
            if !want_arrows || stock("flint") <= reserve
                || stock("string") > 3 && s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 3
            { return None; }
            Self::ranged_recipe(s, false)?;
        }
        // Stage handles before the first table placement so the bow and
        // its first ammunition can use the same uninterrupted workshop.
        let sticks_needed = if self.fast_credits && want_bow { 5 + u32::from(first_batch) } else { 3 };
        if stock("stick") >= sticks_needed
            && (want_bow || stock("flint") > reserve)
            && workshop::can_craft(r, &self.stock)
        {
            // The workshop accepts a requested gain and performs one
            // recipe at a time. Protect two tool handles from extra batches
            // and never spend an extra feather beyond the ammo target.
            let batches = if want_bow { 1 } else {
                (24 - arrows).div_ceil(4)
                    .min(stock("flint").saturating_sub(reserve))
                    .min(stock("feather"))
                    .min(stock("stick").saturating_sub(2))
            };
            let count = output * batches;
            let args = Json::obj().with("item", normalize(craft)).with("count", count)
                .with("recipeId", r.id.as_str()).with("autoCraftingTable", true)
                .with("cleanupPlacedTable", true);
            return Some(gain("craft", "Prepare ranged supplies from verified carried ingredients.",
                "crafting.craft", args, craft, s.count(craft) + count).with("recipe", r.id.as_str()));
        }
        if stock("stick") < sticks_needed {
            // Do not convert wood just because a feather is present.
            if !want_bow && stock("flint") <= reserve { return None; }
            let stick = workshop::find_recipe(s, "stick")?;
            if stick.result_count != 4 || stick.ingredients.len() != 2 || !stick.fits_2x2()
                || !stick.ingredients.iter().all(|cell| !cell.is_empty()
                    && cell.iter().all(|id| short(id).ends_with("_planks")))
            { return None; }
            let boards = self.stock.iter().filter(|(id, _)| id.ends_with("_planks"))
                .map(|(_, &n)| n).sum::<u32>();
            // Include any additional handle batch and leave two boards
            // for the next meal. Spare coal can cover this cold start
            // once all carried ore is funded, even with only two boards.
            let spare_coal = self.fast_credits && stock("coal") + stock("charcoal")
                > stock("raw_iron").div_ceil(8);
            let board_cost = 2 * (sticks_needed-stock("stick")).div_ceil(4);
            let minimum = board_cost + if spare_coal { 0 } else { 2 };
            if self.fast_credits && (boards + 4 * self.count("log") < minimum
                || !spare_coal && stock("raw_iron") > 0)
            { return None; }
            if boards >= minimum && workshop::can_craft(stick, &self.stock) {
                return Some(self.craft("stick", false));
            }
            if boards < minimum {
                let log = self.plank_source(LOGS)?;
                let item = planks(log);
                let recipe = workshop::find_recipe(s, &item)?;
                if recipe.result_count == 4 && recipe.fits_2x2() && recipe.ingredients.len() == 1
                    && recipe.ingredients[0].iter().all(|id| {
                        let id = short(id);
                        let base = id.strip_prefix("stripped_").unwrap_or(id);
                        base == log || base.strip_suffix("_wood").is_some_and(|v| log.strip_suffix("_log") == Some(v))
                            || base.strip_suffix("_hyphae").is_some_and(|v| log.strip_suffix("_stem") == Some(v))
                    })
                    && workshop::can_craft(recipe, &self.stock)
                    && stick.ingredients.iter().all(|cell| cell.iter().any(|id| short(id) == item))
                {
                    return Some(self.craft(&item, false));
                }
            }
            return None;
        }
        if !self.dig
            || !want_arrows
            || stock("flint") > reserve
            || recent()
                .filter(|e| e.kind == "mission_step_started" && e.data.b("gravelTrial") == Some(true))
                .count()
                >= 8
        {
            return None;
        }
        self.gravel_trial(GatherScope::Normal)
    }

    fn reserve_ready(&self, events: &EventStore, flag: &str) -> bool {
        self.survey_lakes && self.pickup_ready(events, flag)
    }

    fn pickup_safe(&self) -> bool {
        let s = self.s;
        self.can_cast && s.on_ground && !s.in_water && !s.in_lava
            && !s.on_fire && s.hurt_time == 0 && s.health >= 16. && s.food >= 16
            && s.vehicle.is_none() && !s.screen_open && s.menu.is_none() && !s.using_item
            && s.inventory.iter().take(36).filter(|it| it.is_none()).count() >= 2
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 100.)
    }

    fn pickup_ready(&self, events: &EventStore, flag: &str) -> bool {
        let s = self.s;
        self.pickup_safe()
            && !events.events.iter().rev().take_while(|e| {
                !matches!(e.kind.as_str(), "world_left" | "world_joined")
                    && s.millis.saturating_sub(e.at_ms) < 120_000
            }).any(|e| e.kind == "mission_step_started" && e.data.b(flag) == Some(true))
    }

    // A lone board makes one ingot and loses 100 burn ticks on cleanup.
    // When that cannot buy even the cheapest armor piece, bring forward
    // the fuel trip already required for the remaining ore. Replan after
    // each receipt, including a log pickup before deploying the furnace.
    fn armor_refill(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let a = next.get("arguments")?;
        let s = self.s;
        if self.survey_lakes || !s.integrated || self.tier != 3 || s.count("shield") == 0
            || s.count("iron_chestplate") == 0 || s.count("crafting_table") == 0
            || s.count("raw_iron") < 2 || s.count("iron_ingot") >= 3
            || self.count("planks") != 1 || s.count("stick") >= 2
            || next.s("tool") != Some("furnace.smelt") || a.i("count") != Some(1)
            || a.s("input") != Some("minecraft:raw_iron") || !a.s("fuel")?.ends_with("_planks")
            || !self.pickup_ready(events, "armorRefill")
        { return None; }
        let logs: Vec<_> = LOGS.iter().copied().filter(|id| id.ends_with("_log")).collect();
        if let Some(log) = self.plank_source(&logs) {
            let boards = planks(log);
            let recipe = workshop::find_recipe(s, &boards)?;
            if !recipe.fits_2x2() || recipe.result_count != 4 || recipe.ingredients.len() != 1
                || !workshop::can_craft(recipe, &self.stock)
            { return None; }
            return Some(self.craft(&boards, false).with("armorRefill", true));
        }
        if let Some(coal) = self.adjacent_coal(8) {
            return Some(coal.with("armorRefill", true));
        }
        // Preserve the normal fuel policy's priority for a nearby vein
        // over a return to the surface. Reuse this pass's ore survey.
        let coal = self.gather(&["coal_ore", "deepslate_coal_ore"], "coal");
        if coal.s("tool").is_some() {
            return Some(coal.with("armorRefill", true));
        }
        // A successful log pickup still needs conversion. Keep its retry
        // marker distinct from the one-shot craft above.
        if !self.needs_optional_timber(true, events) { return None; }
        Some(self.gather(&logs, "log").with("optionalTimber", true)
            .with("reason", "Refuel before placing the armor furnace for a single ingot."))
    }

    fn iron_fuel_ticks(&self, handles: u32, reserve: u32) -> Option<u32> {
        let mut boards = 0u32;
        let mut ticks = 0u32;
        for (id, &n) in &self.stock {
            if id.ends_with("_log") && workshop::burn_ticks(id) == Some(300) {
                boards += 4 * n;
            } else if id.ends_with("_planks") && workshop::burn_ticks(id) == Some(300) {
                boards += n;
            } else if workshop::automatic_fuel(id, "minecraft:raw_iron") {
                let usable = if short(id) == "stick" { n.saturating_sub(handles) } else { n };
                ticks += usable * workshop::burn_ticks(id)?;
            }
        }
        Some(ticks + 300 * boards.saturating_sub(reserve))
    }

    // A spent lake survey leaves the buckets funded but can still require
    // an iron pick and sixteen ingots of armor. Count the remaining work,
    // not just the next eight-ore load. Reserve handles for both picks.
    fn conventional_fuel(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        // A rebuild after losing the shield needs *more* boards. Allow
        // the same dry surface pickup before returning to iron, but do
        // not send an unshielded miner into a cave for optional supplies.
        let rebuild = s.count("shield") == 0;
        if !self.fast_credits || self.survey_lakes || !self.pinned || !self.dig
            || !matches!(self.tier, 2 | 3) || self.ore_trip(next)?.0 != 2
            || next.i("nearbyMatches") != Some(0)
            || s.count("iron_chestplate") == 0
            || rebuild && (s.feet().y < 48 || self.prepared_food() < TRAVEL_MINIMUM)
            || s.count("crafting_table") == 0 || s.count("furnace") == 0
            || s.health < 18. || s.food < 18 || s.gliding || s.damage_taken > 0.
            || self.nutrition < TRAVEL_MINIMUM || !self.pickup_safe()
        { return None; }
        let mut bill = if self.tier == 2 { 3u32 } else { 0 };
        for (piece, cost) in [("iron_leggings",7), ("iron_helmet",5), ("iron_boots",4)] {
            if !s.inventory.iter().flatten().any(|it| it.count > 0
                && armor_slot(&it.id) == armor_slot(piece) && armor_points(&it.id) >= armor_points(piece)
                && it.durability_left().is_none_or(|left| left >= 3))
            { bill += cost; }
        }
        let sword = rebuild && !self.melee_ready();
        bill += u32::from(rebuild) + 2 * u32::from(sword);
        let need = bill.saturating_sub(s.count("iron_ingot")) * 200;
        let handles = (if self.tier == 2 { 4 } else { 2 }) + u32::from(sword);
        let reserve = 6 * u32::from(rebuild) + 2 * handles.saturating_sub(s.count("stick")).div_ceil(4);
        let missing_boards = rebuild && self.count("planks") + 4 * self.count("log") < reserve;
        // Optimistic continuous burn: take extra fuel only for a proven
        // shortfall even if every batch could use its entire last plank.
        if !missing_boards && self.iron_fuel_ticks(handles, reserve)? >= need { return None; }
        if !missing_boards && s.count("coal") + s.count("charcoal") == 0 && self.pickup_ready(events, "coalReserve")
            && let Some(step) = self.adjacent_coal(8)
        { return Some(step); }
        // Shielded iron-pick departures have their own timber policy.
        if !rebuild && self.tier != 2 || s.feet().y < 48 || !self.needs_optional_timber(true, events)
            || self.prepared_food() < 6
        { return None; }
        let log = self.gather(LOGS, "log");
        let step = if self.optional_timber(&log) {
            log
        } else if let Some(branch) = self.branch_supply(&log) {
            branch
        } else if rebuild || self.unfunded_mine() {
            self.departure_trunk(false)?
        } else {
            return None;
        };
        Some(step.with("optionalTimber", true).with("armorTimber", true).with("noTerrainEdits", true)
            .with("reason", "Take reachable fuel for iron equipment without burning diamond pick handles."))
    }

    // Burning the last two handles for one ingot cannot finish an armor
    // recipe from zero. Bring the ordinary local fuel pickup forward once
    // so a second furnace deployment is unnecessary. Never start a scout.
    fn armor_fuel(&mut self, next: &Json, events: &EventStore, credits_armor: bool) -> Option<Json> {
        let s = self.s;
        let a = next.get("arguments")?;
        if next.s("tool") != Some("furnace.smelt") || a.s("input") != Some("minecraft:raw_iron")
            || a.s("fuel") != Some("minecraft:stick") || a.i("count") != Some(1)
            || !self.pinned || !self.dig || s.count("stick") != 2 || s.count("iron_ingot") != 0
            || !self.pickup_ready(events, "armorFuel")
        {
            return None;
        }
        let chest = self.survey_lakes && self.fast_start && s.count("iron_chestplate") == 0
            && s.count("raw_iron") >= 8 && self.count("planks") + self.count("log") == 0;
        let conventional = credits_armor && !self.survey_lakes && s.integrated && self.tier >= 3
            && s.count("raw_iron") >= 2 && s.count("crafting_table") > 0;
        if !chest && !conventional { return None; }
        let step = self.gather(&["coal_ore", "deepslate_coal_ore"], "coal");
        let [x, y, z] = step.get("observedAt")?.as_array()?.as_slice() else { return None };
        let p = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
        let f = s.feet();
        if p.x == f.x && p.z == f.z && p.y < f.y { return None; }
        if conventional {
            // Also accept a coal face one tread below the end of a short
            // gallery. A safe drop needs firm support and a dry landing.
            if p.y.abs_diff(f.y) > 1 || f.dist_sqr(BlockPos::new(p.x, f.y, p.z)) > 16
                || !self.world.block(p.down()).is_some_and(|b| b.full() && b.standable()
                    && !b.falls && !b.unsafe_floor && b.fluid == crate::blocks::Fluid::None)
            { return None; }
        } else if f.dist_sqr(p) > 16 { return None; }
        let tool = s.item(crate::inventory::best_tool_for(s, &self.world.block(p)?)?)?;
        if pick_tier(tool.short()) == 0 || tool.enchant("silk_touch") != 0
            || tool.durability_left().is_some_and(|n| n < 8)
        {
            return None;
        }
        Some(step.with("armorFuel", true)
            .with("reason", "Collect nearby coal for the armor batch and keep the last two handles."))
    }

    // Check the ore survey's existing observations only. A pick in hand
    // can take a coal face on a dry tunnel wall without a second stair.
    fn coal_reserve(&self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let (tier, uses) = self.ore_trip(next)?;
        if tier != 2 || uses < 8 || !self.fast_start || !self.reserve_ready(events, "coalReserve")
            || s.count("coal") + s.count("charcoal") > 0
        {
            return None;
        }
        let protected = 2 * u32::from(s.count("stick") < 2) + 6 * u32::from(s.count("shield") == 0)
            + 4 * u32::from(s.count("crafting_table") == 0);
        let bill = self.lake_iron() + 8 * u32::from(s.count("iron_chestplate") == 0)
            + u32::from(s.count("shield") == 0);
        let load = bill.saturating_sub(s.count("iron_ingot")).min(8);
        if self.iron_fuel_ticks(2, protected)? >= 200 * load {
            return None;
        }
        self.adjacent_coal(4)
    }

    fn adjacent_coal(&self, min_uses: u32) -> Option<Json> {
        let s = self.s;
        let f = s.feet();
        let solid = |q| self.world.block(q).is_some_and(|b| b.full() && b.standable()
            && !b.unsafe_floor && !b.falls && b.fluid == crate::blocks::Fluid::None);
        if !solid(f.down()) { return None; }
        for id in ["coal_ore", "deepslate_coal_ore"] {
            for &p in self.sources.get(id).into_iter().flatten() {
                if (p.x - f.x).abs() + (p.z - f.z).abs() != 1 || !(f.y..=f.y+1).contains(&p.y)
                    || !solid(p.down()) || interact::exposed_hit(self.world, s.eye(), p).is_none()
                    || [p.up(), p.offset(1,0,0), p.offset(-1,0,0), p.offset(0,0,1), p.offset(0,0,-1)]
                        .into_iter().any(|q| self.world.block(q).is_none_or(|b| b.dangerous
                            || b.fluid != crate::blocks::Fluid::None || (q == p.up() && b.falls)))
                { continue; }
                let Some(block) = self.world.block(p) else { continue };
                if !block.breakable() || block.dangerous
                    || crate::inventory::best_tool_for(s, &block).and_then(|slot| s.item(slot))
                        .is_none_or(|it| pick_tier(it.short()) == 0 || it.enchant("silk_touch") != 0
                            || it.durability_left().is_some_and(|n| n < min_uses))
                { continue; }
                return Some(gain("gather", "Take exposed coal for the next iron load without using reserved timber.",
                    "baritone.mine", Json::obj().with("blocks", vec![normalize(id)]).with("quantity", 1),
                    "coal", 1).with("dimension", s.dimension.as_str()).with("observedAt", p.arr())
                    .with("noTerrainEdits", true).with("coalReserve", true));
            }
        }
        None
    }

    // After the campaign's default expedition runs out of legs, take a
    // single adjacent face during an unrelated search. Never add a waypoint,
    // interrupt an active gather, or claim the drop before receipt.
    fn recover_ignition(&mut self, next:&Json, args:&Json, events:&EventStore) -> Option<Json> {
        let s = self.s;
        let roll = args.b("recoverIgnition") == Some(true);
        if (!roll && args.b("watchIgniter") != Some(true)) || args.b("creditsRun") != Some(true)
            || !s.integrated || s.dead || s.creative || s.gliding || s.damage_taken > 0.
            || !self.speedcast || self.survey_lakes || s.food < 16 || s.health < 16.
            || ["water_bucket","bucket"].iter().any(|id| s.count(id)==0) || s.count("obsidian") > 0
        {return None;}
        let ready = crate::speedcast::igniter(s).is_some();
        let iron = s.inventory.iter().take(36).flatten().any(|i| i.short()=="iron_ingot" && i.count>0);
        if (ready && args.b("watchIgniter")==Some(true))
            || (iron && ((s.count("flint")>0 && (roll || args.b("watchFlint")==Some(true)))
                || (roll && s.count("gravel")>0)))
        {
            return Some(Json::obj().with("kind","finish_ignition").with("recoverIgnition",true));
        }
        if !roll || ready || s.count("flint") + s.count("gravel") > 0 { return None; }
        if !matches!(next.s("kind"),Some("scout"|"forage"))
            || !self.pickup_ready(events,"ignitionReserve")
            || ![(1,0),(-1,0),(0,1),(0,-1)].into_iter().any(|(x,z)|(-1..=1).any(|dy|{
                let p=s.feet().offset(x,dy,z);
                self.world.block(p).is_some_and(|b|b.id=="gravel")
                    && interact::exposed_hit(self.world,s.eye(),p).is_some()
            }))
        {return None;}
        self.gravel_trial(GatherScope::AdjacentIgnition).map(|step|step.with("recoverIgnition",true))
    }

    // Keep one roll for ignition when the iron search passes exposed
    // gravel. Never replace a known ore pin or cut terrain to reach it.
    fn ignition_reserve(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let returning = next.b("forFlint") == Some(true) && matches!(next.s("kind"), Some("scout" | "gather"))
            && s.count("bucket") + s.count("water_bucket") >= 2 && s.count("iron_ingot") >= 1;
        if (!returning && self.ore_trip(next).is_none()) || !self.reserve_ready(events, "ignitionReserve")
            || s.count("flint") > 0 || s.count("gravel") > 0 || crate::speedcast::igniter(s).is_some()
        {
            return None;
        }
        // Both ore and ignition searches have already scanned the local volume.
        let f = s.feet();
        let extend = !returning && next.i("nearbyMatches") == Some(0)
            && s.integrated && self.fast_start && s.damage_taken <= 0.;
        if !self.sources.get("gravel")?.iter().any(|p| {
            let distance = (p.x - f.x).abs() + (p.z - f.z).abs();
            distance == 1 && p.y.abs_diff(f.y) <= 1 || extend && distance == 2 && p.y == f.y
        }) {
            return None;
        }
        let mut trial = self.gravel_trial(if extend {
            GatherScope::OreScoutIgnition
        } else {
            GatherScope::AdjacentIgnition
        })?;
        if returning {
            // Never divert a return through a tread that could be climbed.
            let at = trial.get("observedAt")?.as_array()?;
            let p = BlockPos::new(at[0].as_i64()? as i32, at[1].as_i64()? as i32, at[2].as_i64()? as i32);
            if p.y != f.y || !self.world.block(p.up()).is_some_and(|b| b.full() && !b.falls) {
                return None;
            }
            trial.set("forFlint", true);
        }
        Some(trial)
    }

    fn gravel_trial(&mut self, scope: GatherScope) -> Option<Json> {
        let s = self.s;
        // Gravel may drop itself. Verify that this one trial finished, never
        // assume flint was obtained. Re-read inventory before crafting.
        let mut trial = self.gather_filtered(&["gravel"], "flint", scope);
        let reserve = scope != GatherScope::Normal;
        let pos = trial.get("observedAt")?.as_array()?;
        let p = BlockPos::new(
            pos.first()?.as_i64()? as i32,
            pos.get(1)?.as_i64()? as i32,
            pos.get(2)?.as_i64()? as i32,
        );
        if reserve {
            if !self.pinned || !self.dig { return None; }
            trial.set("noTerrainEdits", true);
            trial.set("ignitionReserve", true);
        } else if p.dist_sqr(s.feet()) > 16 || p.y < s.feet().y || !crate::clear_area::visible_target(self.world, s.eye(), p) {
            return None;
        }
        let air = Json::obj()
            .with("kind", "block")
            .with("block", "air")
            .with("dimension", s.dimension.as_str())
            .with("x", p.x)
            .with("y", p.y)
            .with("z", p.z);
        trial.set("verify", vec![air]);
        trial.set("gravelTrial", true);
        trial.set(
            "reason",
            if reserve {
                "Take one reachable gravel drop for ignition. Check inventory before resuming the ore search."
            } else {
                "Try exposed gravel for flint. Check actual drops before budgeting arrows."
            },
        );
        Some(trial)
    }

    // Stone can harvest iron and prepare a bank. Save the iron upgrade
    // for the conventional route once the bounded surface survey expires.
    fn lake_route(&mut self) -> bool {
        let s = self.s;
        self.survey_lakes && matches!(self.tier, 2 | 3)
            && short(&s.dimension) == "overworld"
            && s.count("diamond") < 3 && s.count("obsidian") == 0
            && self.near("obsidian").is_none() && self.near("diamond_ore").is_none()
            && self.near("deepslate_diamond_ore").is_none() && self.near("nether_portal").is_none()
    }

    fn lake_iron(&self) -> u32 {
        let s = self.s;
        let buckets = s.count("bucket") + s.count("water_bucket").min(1);
        3 * 2u32.saturating_sub(buckets) + u32::from(crate::speedcast::igniter(s).is_none())
    }

    fn shield_board_budget(&self) -> u32 {
        let stock = |id: &str| self.stock.get(&normalize(id)).copied().unwrap_or(0);
        let fuel = 8 * (stock("coal") + stock("charcoal"));
        6 + 2 * u32::from(stock("stick") < 2) + (11u32.saturating_sub(fuel) * 2).div_ceil(3)
    }

    // Upgrade only an already scheduled full iron load. Both the craft and
    // the following smelt are independently replanned from live inventory.
    fn split_iron(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        if !self.fast_start || !self.can_cast || next.s("tool") != Some("furnace.smelt") {
            return None;
        }
        let a = next.get("arguments")?;
        let fuel = a.s("fuel")?;
        let s = self.s;
        let stack = |id: &str, n| s.inventory.iter().take(36).flatten().any(|i| i.id == id && i.count >= n);
        let count = u32::try_from(a.i("count")?).ok()?;
        let [first, second] = workshop::split_loads(count)?;
        if a.s("input") != Some("minecraft:raw_iron") || a.s("output") != Some("minecraft:iron_ingot")
            || count < 8 && !self.fast_credits
            || a.b("privateFurnace") != Some(true) || a.b("cleanupAfter") != Some(true)
            || !fuel.ends_with("_planks") || workshop::burn_ticks(fuel) != Some(300)
            || !stack(fuel, workshop::split_boards(count)) || !stack("minecraft:raw_iron", count)
            || !stack("minecraft:furnace", 1)
            || workshop::split_sites(s, self.world).is_none()
        { return None; }

        // Preserve the ordinary job after an interrupted split. Re-entering
        // immediately could leave additional stations at the same site.
        let mut attempted = false;
        for e in events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(), "world_joined" | "world_left") && s.millis.saturating_sub(e.at_ms) < 180_000)
        {
            let step = if e.kind == "mission_ended" { e.data.get("next") } else { Some(&e.data) };
            if matches!(e.kind.as_str(), "furnace_failed" | "workshop_interrupted" | "mission_ended")
                && step.is_some_and(|v| v.b("splitFurnace") == Some(true))
            { return None; }
            attempted |= matches!(e.kind.as_str(), "mission_step_started" | "mission_ended")
                && step.is_some_and(|v| v.b("secondFurnace") == Some(true));
        }
        if stack("minecraft:furnace", 2) {
            let mut step = next.clone();
            let args = step.get_mut("arguments")?;
            args.set("splitFurnace", true);
            args.set("fastStart", true);
            args.set("freshWorld", true);
            return Some(step.with("splitFurnace", true)
                .with("reason", format!("Smelt {first} iron in one private furnace and {second} in the other. Recover both stations.")));
        }

        // Keep sixteen blocks for scaffolding and tool repairs. Never use
        // need() here: missing materials must not trigger another survey.
        if count == 4 || attempted || s.count("furnace") != 1 || !stack("minecraft:crafting_table", 1)
            || self.stock.get("minecraft:cobblestone").copied().unwrap_or(0) < 8 + 16
        { return None; }
        let r = workshop::find_recipe(s, "furnace")?;
        if r.id != "minecraft:furnace" || r.result_count != 1 || r.width != 3 || r.height != 3
            || r.ingredients.len() != 8 || !r.ingredients.iter().all(|opts|
                opts.iter().any(|id| short(id) == "cobblestone")
                    && opts.iter().all(|id| short(id) == "cobblestone" || !self.stock.contains_key(&normalize(id))))
            || !workshop::can_craft(r, &self.stock)
        { return None; }
        let mut step = self.craft("furnace", true);
        step.get_mut("arguments")?.set("recipeId", r.id.as_str());
        Some(step.with("secondFurnace", true)
            .with("reason", "Craft one more furnace from surplus cobblestone to smelt the carried iron in parallel."))
    }

    // Keep these optional preparations local to a healthy first food leg.
    // A failed verification immediately hands control back to provision().
    fn kitchen_prep(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if !self.fast_start || !self.can_cast || !s.on_ground || s.creative || s.in_water
            || s.in_lava || s.on_fire || s.gliding || s.vehicle.is_some() || s.using_item
            || s.food < 18 || s.health < 18. || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 4
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
        { return None; }
        let recent = events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(), "world_joined" | "world_left") && s.millis.saturating_sub(e.at_ms) < 90_000);
        if next.s("tool") == Some("furnace.smelt") {
            // One plank and two handles cannot finish two steaks. Convert
            // one spare log before deploying the private furnace, once.
            if recent.filter(|e| e.kind == "mission_step_started").any(|e| e.data.b("mealBoards") == Some(true))
                || self.count("log") < 2 || s.count("furnace") == 0 { return None; }
            let args = next.get("arguments")?;
            let raw = short(args.s("input")?);
            let cooked = short(args.s("output")?);
            if !COOK.contains(&(raw, cooked)) { return None; }
            let need = self.meal_count(raw, cooked)?.min(8);
            if need < 2 || args.i("count")? >= need as i64 { return None; }
            for &log in LOGS.iter().filter(|id| id.ends_with("_log")) {
                let boards = planks(log);
                if self.stock.get(&normalize(log)).copied().unwrap_or(0) > 0
                    && let Some(r) = workshop::find_recipe(s, &boards)
                    && r.fits_2x2() && r.result_count == 4 && r.ingredients.len() == 1
                    && r.ingredients[0].iter().any(|id| short(id) == log)
                    && workshop::can_craft(r, &self.stock)
                    && workshop::burn_ticks(&boards) == Some(300)
                    && (self.stock.get(&normalize(&boards)).copied().unwrap_or(0) + 4) * 300 >= need * 200
                {
                    return Some(self.craft(&boards, false).with("mealBoards", true)
                        .with("reason", "Convert a spare log to cook the whole meal in one furnace load."));
                }
            }
            return None;
        }

        // Top up only from faces at our current stance, before a distant
        // hunt. Never plan a stair, detour or tool replacement for this.
        let feet = s.feet();
        if next.s("kind") != Some("forage") || feet.y < 48 || s.count("furnace") > 0
            || s.count("crafting_table") == 0 || self.count("stone_material") >= 8
            || workshop::choose_fuel(s, "minecraft:chicken", 1).is_none()
            || !s.inventory.iter().take(36).flatten().any(|it| it.count > 0 && pick_tier(it.short()) >= 2
                && it.durability_left().is_some_and(|n| n >= 24))
        { return None; }
        let nearest = s.entities.iter().filter(|e| e.alive && e.health != Some(0.)
            && matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken" | "rabbit"))
            .map(|e| e.pos.distance_sqr(s.pos)).fold(f64::INFINITY, f64::min);
        // A nearby chicken can still cost a second descent. If every
        // viable local catch requires cooking and is several levels above
        // us, use the quarry we already occupy before climbing back out.
        let mut walls_only = false;
        if nearest < 144. {
            for e in &s.entities {
                if e.pos.distance_sqr(s.pos) >= 144. { continue; }
                let Some((drop, _)) = crate::forage::prey(s, e, true) else { continue };
                if drop != "chicken" || e.pos.y < s.pos.y + 4. { return None; }
                walls_only = true;
            }
            if !walls_only { return None; }
        } else if nearest > 1600. {
            // On an empty start the first hunt can take us well beyond
            // the quarry. After the stone axe is verified, finish the
            // furnace load here instead of digging a second staircase
            // beside the kill. Only use the paired side-wall cuts below.
            if !self.fast_credits || self.tier != 2 || s.count("stone_axe") == 0
                || s.count("iron_chestplate") > 0 || s.hurt_time > 0 || s.damage_taken > 0.
                || !recent.clone().take_while(|e| s.millis.saturating_sub(e.at_ms) < 30_000)
                    .any(|e| e.kind == "mission_step_verified"
                        && (e.data.s("recipe") == Some("minecraft:stone_axe")
                            || e.data.b("kitchenStone") == Some(true)))
            { return None; }
            walls_only = true;
        }
        let r = workshop::find_recipe(s, "furnace")?;
        if r.ingredients.len() != 8 || !r.ingredients.iter().all(|opts|
            opts.iter().any(|id| short(id) == "cobblestone")) { return None; }
        let mut verified = 0;
        let mut starts = 0;
        let mut opened = Vec::new();
        for e in recent.filter(|e| e.data.b("kitchenStone") == Some(true)) {
            if e.kind == "mission_step_verified" {
                verified += 1;
                if e.data.b("quarryHead") == Some(true) {
                    opened.push(e.data.get("observedAt")?.clone());
                }
            }
            if e.kind == "mission_step_started" {
                starts += 1;
                if verified == 0 || starts >= 8 { return None; }
                verified -= 1;
            }
        }
        let ticks = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(s, b);
        let mut ctx = PathContext::new(self.world, &ticks);
        ctx.allow_water = false;
        let stable = |q| self.world.block(q).is_some_and(|b| b.standable() && b.full() && !b.falls
            && !b.unsafe_floor && !b.dangerous && b.fluid == crate::blocks::Fluid::None);
        if !stable(feet.down()) { return None; }
        let gather = |p: BlockPos| {
            let args = Json::obj().with("blocks", vec![normalize("stone")]).with("quantity", 1);
            gain("gather", "Collect exposed stone for a furnace before leaving to hunt.",
                "baritone.mine", args, "cobblestone", s.count("cobblestone") + 1)
                .with("observedAt", p.arr()).with("dimension", s.dimension.as_str()).with("kitchenStone", true)
        };
        if walls_only {
            // Work only into intact side walls. Never remove an existing
            // stair tread, the floor, or a block supporting a falling roof.
            // Open the head first, then require its exact receipt before
            // collecting the lower block. A second pair needs an open lane.
            for depth in [1, 2] {
                for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
                    let entry = feet.offset(dx,0,dz);
                    if depth == 2 && (!ctx.occupiable(entry) || !ctx.occupiable(entry.up())
                        || !stable(entry.down())) { continue; }
                    let base = feet.offset(dx*depth,0,dz*depth);
                    let head = base.up();
                    if !stable(base.down()) || !stable(head.up())
                        || !self.world.block(base).is_some_and(|b| b.id == "stone")
                        || ctx.clear_cost(base) >= path::cost::INF { continue; }
                    let p = if self.world.block(head).is_some_and(|b| b.id == "stone")
                        && ctx.clear_cost(head) < path::cost::INF {
                        head
                    } else if self.world.block(head).is_some_and(|b| b.is_air())
                        && opened.contains(&Json::from(head.arr())) {
                        base
                    } else { continue };
                    if interact::exposed_hit(self.world, s.eye(), p).is_some() {
                        return Some(gather(p).with("quarryHead", p == head));
                    }
                }
            }
            return None;
        }
        for dy in [0, -1] {
            for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                let p = feet.offset(x,dy,z);
                if !self.world.block(p).is_some_and(|b| b.id == "stone")
                    || !stable(p.down()) || !ctx.occupiable(p.up()) || !ctx.occupiable(p.up().up())
                    || (dy < 0 && ((s.pos.x - feet.x as f64 - 0.5).abs() > 0.2
                        || (s.pos.z - feet.z as f64 - 0.5).abs() > 0.2))
                    || ctx.clear_cost(p) >= path::cost::INF || interact::exposed_hit(self.world, s.eye(), p).is_none()
                { continue; }
                return Some(gather(p));
            }
        }
        None
    }

    // A full stomach can mask an empty kitchen. Two sticks are replacement
    // handles, so a lone board cannot cook even a pair of catches. Use only
    // the faces at the current stance, never a new scout or approach cut.
    fn food_route_supply(&mut self, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let feet = s.feet();
        if !self.fast_start || !self.can_cast || s.food < 18 || s.health < 18.
            || !s.on_ground || s.creative || s.in_water || s.in_lava || s.on_fire || s.gliding
            || s.vehicle.is_some() || s.using_item || feet.y < 48
            || s.count("crafting_table") == 0
            || s.count("iron_ingot") + s.count("raw_iron") >= 8 || s.count("iron_chestplate") > 0
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 2
            || s.entities.iter().any(|e| e.alive && (
                (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos) < 144.
                || matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken" | "rabbit")
                    && e.pos.distance_sqr(s.pos) <= 48. * 48.))
            || !self.lake_route()
        { return None; }

        let fuel = s.count("iron_ingot") == 0;
        if fuel {
            if !s.integrated || s.food != 20 || s.health < 20. || self.count("log") > 0
                || !self.reserve_ready(events, "mealFuel")
                || (s.count("furnace") == 0 && self.count("stone_material") < 8)
                || self.stock.iter().filter(|(id, _)| workshop::automatic_fuel(id, "minecraft:rabbit"))
                    .map(|(id, &n)| {
                        let available = if short(id) == "stick" { n.saturating_sub(2) } else { n };
                        available * workshop::burn_ticks(id).unwrap_or(0)
                    }).sum::<u32>() >= 400
            { return None; }
            if self.reserve_ready(events, "coalReserve")
                && let Some(step) = self.adjacent_coal(11)
            {
                return Some(step.with("mealFuel", true)
                    .with("reason", "Collect adjacent coal for cooking without spending replacement handles."));
            }
        } else if s.count("shield") > 0
            || self.count("planks") + 4 * self.count("log") >= self.shield_board_budget()
        { return None; }
        if !self.needs_optional_timber(true, events) { return None; }

        let world = self.world;
        let ground = |p| world.block(p).is_some_and(|b| b.full() && b.standable()
            && !b.unsafe_floor && !b.dangerous && !b.falls && b.fluid == crate::blocks::Fluid::None
            && matches!(b.id.as_str(), "grass_block" | "dirt" | "coarse_dirt" | "rooted_dirt"
                | "podzol" | "mycelium" | "moss_block" | "stone"));
        if !ground(feet.down())
            || ![(1,0), (-1,0), (0,1), (0,-1)].into_iter().any(|(x,z)|
                world.block(feet.offset(x,0,z)).is_some_and(|b| b.id.ends_with("_log")))
            || (2..=7).any(|y| world.block(feet.offset(0,y,0))
                .is_none_or(|b| !b.passable() && !b.id.ends_with("_leaves")))
        { return None; }
        let step = self.gather(LOGS, "log");
        let [x, y, z] = step.get("observedAt")?.as_array()?.as_slice() else { return None };
        let p = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
        if p.y != feet.y || feet.dist_sqr(p) != 1 || !ground(p.down()) || !self.optional_timber(&step) {
            return None;
        }
        let log = world.block(p)?.id;
        let boards = planks(&log);
        let recipe = workshop::find_recipe(s, &boards)?;
        if !log.ends_with("_log") || !recipe.fits_2x2() || recipe.result_count != 4
            || recipe.ingredients.len() != 1 || !recipe.ingredients[0].iter().any(|id| short(id) == log)
        { return None; }
        if fuel {
            return workshop::automatic_fuel(&normalize(&boards), "minecraft:rabbit").then(||
                step.with("optionalTimber", true).with("mealFuel", true).with("noTerrainEdits", true)
                    .with("reason", "Take a log beside the food route for cooking fuel."));
        }
        let shield = workshop::find_recipe(s, "shield")?;
        if !shield.ingredients.iter().flatten().any(|id| short(id) == boards) { return None; }
        Some(step.with("optionalTimber", true)
            .with("reason", "Take an exposed log beside the food route for a shield and furnace fuel."))
    }

    // Prove the early shield can be finished with this recipe book.
    // Leave two handles and fuel for a full iron load plus three meals.
    fn early_shield(&mut self) -> Option<Json> {
        let s = self.s;
        if s.count("iron_ingot") == 0 || s.count("crafting_table") == 0 {
            return None;
        }
        let shield = workshop::find_recipe(s, "shield")?;
        if shield.ingredients.len() != 7
            || shield.ingredients.iter().filter(|opts| opts.iter().all(|id| id.ends_with("_planks"))).count() != 6
            || !shield.ingredients.iter().any(|opts| opts.len() == 1 && short(&opts[0]) == "iron_ingot")
        {
            return None;
        }
        let mut projected = self.stock.clone();
        let mut convert = None;
        for &log in LOGS {
            let n = self.stock.get(&normalize(log)).copied().unwrap_or(0);
            let boards = planks(log);
            if n == 0 || !log.ends_with("_log") || !workshop::find_recipe(s, &boards).is_some_and(|r|
                r.fits_2x2() && r.result_count == 4 && r.ingredients.len() == 1
                    && r.ingredients[0].iter().any(|id| short(id) == log))
            {
                continue;
            }
            *projected.entry(normalize(&boards)).or_default() += 4 * n;
            if convert.is_none() && shield.ingredients.iter().flatten().any(|id| short(id) == boards) {
                convert = Some(boards);
            }
        }
        let boards: u32 = projected.iter().filter(|(id, _)| id.ends_with("_planks")
            && workshop::burn_ticks(id) == Some(300)).map(|(_, n)| n).sum();
        if boards < self.shield_board_budget() || !workshop::can_craft(shield, &projected) {
            return None;
        }
        if workshop::can_craft(shield, &self.stock) {
            Some(self.craft("shield", true))
        } else {
            Some(self.craft(&convert?, false))
        }
    }

    // A first chestplate can consume nearly all boards. Avoid climbing
    // twice for shield wood and the next iron load. Do not spend the
    // remaining sticks as fuel or start another blind leg on a worn pick.
    fn first_iron_load(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        let timber = next.s("kind")==Some("scout")
            && next.get("lookFor")?.as_array()?.iter().any(|id| id.as_str()==Some("oak_log"));
        if !(timber || next.s("tool")==Some("furnace.smelt")
            && next.get("arguments")?.s("input")==Some("minecraft:raw_iron"))
            || !self.fast_start || !self.survey_lakes || self.tier!=2 || !s.integrated
            || s.feet().y>=48 || s.feet().y<12 || s.in_water || s.in_lava
            || s.on_fire || s.screen_open || s.menu.is_some() || s.vehicle.is_some() || s.using_item
            || s.health<18. || s.food<18 || self.prepared_food()<TRAVEL_MINIMUM
            || s.count("iron_chestplate")==0 || s.count("shield")>0 || s.count("stone_axe")==0
            || self.count("log")>0 || self.count("planks")>=6 || s.count("crafting_table")==0
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count()<3
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos)<144.)
            || !self.lake_route()
        { return None; }
        let due = (self.lake_iron()+1).saturating_sub(s.count("iron_ingot"));
        if s.count("raw_iron")>=due {
            // The carried ore already funds the kit. Avoid an unfuelled
            // furnace job that would burn the last replacement handles.
            return (s.on_ground && !timber && s.count("coal")+s.count("charcoal")==0)
                .then(|| self.gather(LOGS,"log"));
        }
        let uses: u32 = s.inventory.iter().take(36).flatten()
            .filter(|it| it.count>0 && pick_tier(it.short())>=2)
            .map(|it| it.durability_left().unwrap_or(0).saturating_sub(3)).sum();
        let climb=3 * 64i32.abs_diff(s.feet().y) + 36;
        if uses<=climb && s.count("stick")<2 && self.count("planks")<2 {
            // The first few steps up reduce the estimated return cost. Tell
            // the campaign why we chose timber so that crossing that budget
            // boundary cannot immediately dispatch us back down the stair.
            return timber.then(|| next.clone().with("returnForHandles", true)
                .with("reason", "Restock handles before committing the remaining pick to another iron seam."));
        }
        // Marking an existing timber request is safe during a stair
        // landing. New mining and workshop jobs still require dry footing.
        if !s.on_ground {
            // A survey can arrive a tick before the last stair lands.
            // Keep the timber fallback, but give a funded iron leg one
            // grounded recheck before walking back up the entire tunnel.
            return (timber && uses > 12 && !s.gliding && s.fall_distance <= 2.)
                .then(|| next.clone().with("settleIron", true));
        }
        if uses <= 12 {
            // Craft only from the current inventory, once per successful
            // replacement. A refused station yields to the ordinary return.
            if s.count("stick")<2 || self.count("stone_material")<3
                || events.events.iter().rev().take_while(|e| s.millis.saturating_sub(e.at_ms)<90_000
                    && !matches!(e.kind.as_str(),"world_joined"|"world_left"))
                    .any(|e| e.kind=="mission_step_started" && e.data.b("tripPick")==Some(true))
                || workshop::station_site(s,self.world,&[]).is_none()
            { return None; }
            let step = self.craft("stone_pickaxe",true);
            return (step.s("kind")==Some("craft")).then(||step.with("tripPick",true));
        }
        Some(self.need("raw_iron",due).with("reason",
            "Carry iron for the shield, buckets and ignition before climbing for boards."))
    }

    // After funding a first bucket, another short vein may still leave us
    // one or two ores short of the lake kit. Carry it into the already
    // required search instead of losing a partial burn on furnace cleanup.
    fn finish_lake_load(&self, due: u32) -> bool {
        let s = self.s;
        let ingots = s.count("iron_ingot");
        let raw = s.count("raw_iron");
        if !s.integrated || ingots < 3 || raw == 0 || !(1..=2).contains(&due.saturating_sub(ingots + raw))
            || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.health < 18. || s.food < 18
            || self.prepared_food() < 6 || self.nutrition < TRAVEL_MINIMUM
            || s.count("furnace") == 0 || s.inventory.iter().take(36).filter(|it| it.is_none()).count() < 2
            || !s.inventory.iter().take(36).flatten().any(|it| it.count > 0
                && pick_tier(it.short()) >= 2 && it.durability_left().is_some_and(|uses| uses > 12))
            || s.entities.iter().any(|e| e.is_player || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
            || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        { return false; }
        let batch = due - ingots;
        s.count("coal") + s.count("charcoal") > 0 || LOGS.iter().filter(|id| id.ends_with("_log")).any(|&log| {
            let boards = planks(log);
            let available = s.count(&boards);
            let burn = workshop::burn_ticks(&boards).unwrap_or(0);
            available * burn >= batch * 200 || (s.count(log) > 0
                && workshop::find_recipe(s, &boards).is_some_and(|r| workshop::can_craft(r, &self.stock)
                    && (available + r.result_count) * burn >= batch * 200))
        })
    }

    // The search cap applies to scouting. A fully funded cast may still be available nearby.
    // Use only an immediately executable site, never a new scouting leg.
    // Keep the same loadout check through ignition and portal entry, even
    // after the last use of the igniter or the last mould block.
    fn local_launch(&mut self) -> Option<Json> {
        let s = self.s;
        if !self.fast_start || !self.speedcast || !s.integrated
            || short(&s.dimension) != "overworld" || s.count("shield") == 0
            || !matches!(self.tier, 2..=4) || !s.on_ground || s.in_water || s.in_lava || s.on_fire
            || s.health < 16. || s.food < 16 || s.damage_taken > 0. || self.prepared_food() < TRAVEL_MINIMUM
            || s.vehicle.is_some() || s.gliding || s.using_item || s.creative
            || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
        {
            return None;
        }
        if self.near("nether_portal").is_some() {
            return Some(self.portal());
        }
        // Keep a verified gate or a repair we can finish with carried
        // blocks. A single cooled source or an unfinished stockpile alone
        // cannot provide transit, regardless of the equipped pick.
        let anchors = self.sources.get("obsidian").map(Vec::as_slice).unwrap_or_default();
        if crate::portal::find_frame(s, self.world, anchors, self.portal_foot.as_ref()).is_some() {
            return Some(self.portal());
        }
        if s.count("obsidian") >= 10 {
            return None;
        }
        if !anchors.is_empty() && s.count("obsidian") > 0 && crate::speedcast::igniter(s).is_some()
            && crate::portal::next(s, self.world).is_some()
        {
            return Some(self.portal());
        }
        // Reuse the six-block survey before paying for a bank preview.
        if self.near("lava").is_none() {
            return None;
        }
        if s.count("water_bucket") == 0 {
            if self.near("water").is_none() || !crate::speedcast::ready_after_fill(s, self.world, self.dig) {
                return None;
            }
            return crate::portal::casting_hint(s, self.world)
                .filter(|hint| hint.s("operation") == Some("fill_bucket"));
        }
        crate::speedcast::hint_with_break(s, self.world, self.dig)
    }

    // One log fuels the current furnace but often buys another return
    // from the same stair. Use a reachable trunk before redeploying or
    // descending. Never start an optional wood search or clear a path.
    fn armor_timber(&mut self, stage: &str, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if !self.fast_credits || self.survey_lakes || self.tier != 3 || s.feet().y < 48
            || s.count("iron_chestplate")==0 || s.count("shield")==0 || s.count("crafting_table")==0
            || s.health < 18. || s.food < 18 || !self.timber_meal_ready() || s.gliding
            || !self.pickup_safe() || !self.needs_optional_timber(true,events)
        { return None; }
        let args = next.get("arguments");
        if !(self.ore_trip(next).is_some() && next.i("nearbyMatches")==Some(0)
            || stage=="armor" && args.is_some_and(|a| a.s("input")==Some("minecraft:raw_iron")
                || a.s("item").is_some_and(|id| id.ends_with("_planks"))))
        { return None; }
        // Two cold armor loads, one pair of handles and a reserve for
        // food and replacement tools. Credit each carried coal once.
        let budget = if s.count("iron_leggings")==0 {20u32} else {16};
        if self.count("planks") + 4*self.count("log") + 6*(s.count("coal")+s.count("charcoal")) >= budget {
            return None;
        }
        let local = self.gather(LOGS,"log");
        let pin = if self.optional_timber(&local) { local } else { self.departure_trunk(false)? };
        Some(pin.with("optionalTimber",true).with("noTerrainEdits",true).with("armorTimber",true)
            .with("reason","Stock nearby timber for armor, handles and meals before returning underground."))
    }

    // The conventional descent can run past Y -52 and on to a completed
    // frame. Use the same kit gate throughout: no altitude, ore-count or
    // remaining-leg threshold that could send a miner back up the stair.
    fn deep_armor_equipped(&self) -> bool {
        let s = self.s;
        self.fast_credits && !self.survey_lakes && self.tier >= 3
            && s.health >= 16. && s.food >= 15
            && !s.in_lava && !s.on_fire && !s.gliding && s.vehicle.is_none()
            && !s.in_water && !s.using_item && s.damage_taken == 0. && s.hurt_time == 0
            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
            && [(38,6),(37,5)].into_iter().all(|(slot,points)| s.item(slot).is_some_and(|it|
                it.count > 0 && armor_slot(&it.id) == Some(slot) && armor_points(&it.id) >= points
                && it.durability_left().is_some_and(|left| left > 10)))
            && s.item(40).is_some_and(|it| it.short() == "shield" && it.count > 0
                && it.durability_left().is_some_and(|left| left > 10))
            && s.count("crafting_table") > 0 && crate::speedcast::igniter(s).is_some()
            && (s.count("water_bucket") > 0 || self.tier >= 4 && s.count("bucket") > 0)
    }

    fn melee_ready(&self) -> bool {
        self.s.inventory.iter().take(36).flatten().any(|it| it.count > 0
            && (it.short().ends_with("_axe") || it.short().ends_with("_sword"))
            && crate::inventory::attack_damage(it.short()) >= 6.
            && it.durability_left().is_none_or(|n| n > 10))
    }

    fn gear(&mut self) -> Option<(&'static str, Json)> {
        let s = self.s;
        if self.tier < 2 {
            return Some(("tools", self.need("stone_pickaxe", s.count("stone_pickaxe") + 1)));
        }
        let lake = self.lake_route();
        // Fast-start travel needs 16 hunger, while general survival only
        // interrupts at 14. At 15, eat before recalculating the armor bill
        // or a funded surface search can turn into an unrelated iron mine.
        // lake_iron is a recipe cost, not a deficit. A carried ingot
        // already pays for ignition while we are looking for gravel.
        if self.fast_start && lake && s.count("iron_ingot") >= self.lake_iron() && s.health >= 16.
            && s.food == 15 && self.nutrition > 0
        {
            return Some(("food", self.provision()));
        }
        let launch = if lake { None } else { self.local_launch() };
        if self.tier < 3 && !lake && launch.is_none() && !(self.survey_lakes && self.near("nether_portal").is_some()) {
            return Some(("iron", self.need("iron_pickaxe", s.count("iron_pickaxe") + 1)));
        }
        // The faster loadout is explicit and confined to the first Nether
        // trip. Conventional mining checks both major pieces below.
        let lean = launch.is_some() || (self.fast_start && self.survey_lakes && s.health >= 16. && s.food >= 16
            && (lake || self.near("nether_portal").is_some()));
        if lean && !self.melee_ready() && workshop::find_recipe(s, "stone_axe").is_some()
        {
            return Some(("combat", self.need("stone_axe", s.count("stone_axe") + 1)));
        }
        let mut due = if lake { self.lake_iron() } else { 0 };
        let mut first = None;
        let mut missing = Vec::with_capacity(8);
        for (piece, cost) in [("iron_chestplate", 8), ("iron_leggings", 7), ("iron_helmet", 5), ("iron_boots", 4)] {
            if lean && piece != "iron_chestplate" {
                continue;
            }
            if !s.inventory.iter().flatten().any(|it| {
                it.count > 0
                    && armor_slot(&it.id) == armor_slot(piece)
                    && armor_points(&it.id) >= armor_points(piece)
                    && it.durability_left().is_none_or(|left| left >= 3)
            }) {
                due += cost;
                first.get_or_insert(("armor", piece, cost));
                missing.push(piece);
            }
        }
        if !self.melee_ready() {
            due += 2;
            first.get_or_insert(("combat", "iron_sword", 2));
            missing.push("iron_sword");
        }
        let defended = s.inventory.iter().flatten().any(|it| {
            it.short() == "shield" && it.count > 0 && it.durability_left().is_none_or(|n| n > 10)
        });
        if !defended {
            due += 1;
            first.get_or_insert(("combat", "shield", 1));
            missing.push("shield");
        }
        // On the first descent, small veins often pay for a shield long
        // before they pay for a chestplate. Use only carried supplies. Once
        // defended, avoid deploying and recovering a private furnace for
        // every pocket when the same ore search must continue anyway.
        if lean && lake && matches!(first, Some(("armor", "iron_chestplate", 8)))
            && s.count("iron_ingot") + s.count("raw_iron") < 8
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 2
        {
            // A single smelt cannot unlock a shield when the carried
            // timber already falls short of its board and fuel reserve.
            // Keep the ore for the armor load and check supplies before
            // the next scout. A funded shield still takes priority.
            let short_wood = self.can_cast && self.timber_meal_ready()
                && s.health >= 18. && s.food >= 18 && s.count("crafting_table") > 0 && s.count("furnace") > 0
                && self.count("planks") + 4 * self.count("log") < self.shield_board_budget()
                && !s.entities.iter().any(|e| e.is_player || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.)
                && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid));
            if (defended || short_wood) && s.count("raw_iron") > 0 {
                return Some(("armor", self.need("raw_iron", 8 - s.count("iron_ingot"))));
            }
            if !defended && let Some(shield) = self.early_shield()
                && shield.s("kind") == Some("craft")
            {
                return Some(("combat", shield));
            }
        }
        let Some((stage, mut item, mut cost)) = first else {
            if let Some(step) = launch {
                return Some(("eyes", step));
            }
            // With defense covered, carry a small find into the next iron
            // search only if we still need ore for even the first bucket.
            // A smaller remaining bill (including ignition alone) wins.
            let held = s.count("iron_ingot") + s.count("raw_iron");
            if lean && lake && s.count("raw_iron") > 0 && held < due.min(3) {
                return Some(("iron", self.need("raw_iron", due.min(3) - s.count("iron_ingot"))));
            }
            if lean && lake && self.finish_lake_load(due) {
                return Some(("iron", self.need("raw_iron", due - s.count("iron_ingot"))));
            }
            // Keep the final local pickup eligible for the full-stomach
            // exception below. Food still wins over a long iron scout.
            return (lake && s.count("iron_ingot") < due).then(|| ("iron", self.need("iron_ingot", due)));
        };
        let ingots = s.count("iron_ingot");
        let raw = s.count("raw_iron");
        let optional_armor = matches!(item, "iron_helmet" | "iron_boots")
            && missing.iter().all(|id| matches!(*id, "iron_helmet" | "iron_boots"))
            && self.deep_armor_equipped();
        if optional_armor && self.prepared_food() >= TRAVEL_MINIMUM {
            // Losing contact with a stair is not a loss of armor. The
            // ordinary recipe path may otherwise burn the remaining fuel
            // on half a helmet. Do not authorize any optional work in air.
            if !s.on_ground {
                return Some(("armor", advice("settle", "Recheck optional armor after landing.", &[])
                    .with("settleIron", true)));
            }
            if s.food == 15 { return Some(("food", self.provision())); }
            // Four ready ingots buy boots even if a helmet is first in
            // recipe order. Never consume the last handles for a partial
            // load or leave the deep route just to fuel optional armor.
            if (ingots == 4 || ingots + raw == 4) && missing.contains(&"iron_boots") {
                (item, cost) = ("iron_boots", 4);
                missing.reverse();
            }
            if ingots < cost {
                if ingots + raw < cost {
                    let ore = self.gather(&["iron_ore","deepslate_iron_ore"], "raw_iron");
                    if ore.s("tool").is_some() { return Some(("armor", ore)); }
                }
                if ingots + raw >= cost && s.count("furnace") > 0 {
                    let load = raw.min(due - ingots).min(8);
                    if let Some(fuel) = ["coal","charcoal"].into_iter().find(|id| s.count(id)>0) {
                        return Some(("armor", self.smelt_job("raw_iron","iron_ingot",load,Some(normalize(fuel)))));
                    }
                    let reserve = 2 * u32::from(self.tier == 3 && s.count("stick") < 2);
                    let fuel = self.stock.iter().filter(|(id,_)| id.ends_with("_planks")
                        && workshop::burn_ticks(id)==Some(300)).max_by_key(|(_,n)| **n);
                    let usable = self.count("planks").saturating_sub(reserve);
                    if let Some((id,&n)) = fuel && n.min(usable) * 300 >= (cost - ingots) * 200 {
                        let n = load.min(n.min(usable) * 300 / 200);
                        return Some(("armor", self.smelt_job("raw_iron","iron_ingot",n,Some(id.clone()))));
                    }
                    if let Some(log) = self.plank_source(LOGS) {
                        let boards = planks(log);
                        if workshop::burn_ticks(&boards)==Some(300)
                            && workshop::find_recipe(s,&boards).is_some_and(|r| r.fits_2x2()
                                && r.result_count==4 && r.ingredients.len()==1 && workshop::can_craft(r,&self.stock))
                        { return Some(("armor",self.craft(&boards,false))); }
                    }
                }
                // A crafted diamond pick no longer needs wooden handles.
                if self.tier == 3 && s.count("stick") < 2 && self.count("planks") < 2
                    && self.plank_source(LOGS).is_none()
                {
                    return Some(("tools", self.gather(LOGS, "log").with("returnForHandles",true)));
                }
                return None;
            }
        }
        // Combine carried ore across conventional armor recipes without
        // postponing a funded craft or prospecting for an extra ingredient.
        if self.fast_credits && !lake && stage == "armor" && ingots < cost
            && raw > cost - ingots && due > cost && s.count("furnace") > 0
        {
            let batch = self.smelt("raw_iron", "iron_ingot", due - ingots);
            if matches!(batch.s("kind"),Some("smelt" | "craft")) { return Some((stage,batch)); }
        }
        // Fill one furnace load across recipe boundaries. Never delay a
        // ready craft or demand a full vein before smelting a partial load.
        if lake && s.count("iron_ingot") < cost && s.count("raw_iron") > 0
            && !workshop::find_recipe(s, item).is_some_and(|r| workshop::can_craft(r, &self.stock))
        {
            return Some((stage, self.need("iron_ingot", due)));
        }
        let mut step = self.need(item, s.count(item) + 1);
        // When a cooked ration is the only missing gate, prepare it before
        // starting another armor mine. Replan from actual cooked inventory
        // so a local ore face, if present, is still gathered on the next pass.
        if optional_armor && self.tier == 3 && self.prepared_food() < TRAVEL_MINIMUM
            && raw == 0 && ingots < 4 && s.count("leaf_litter") >= 2
            && matches!(step.s("kind"), Some("gather" | "scout"))
        {
            step.set("beforeOptionalArmor", true);
        }
        if self.pinned && step.s("tool") == Some("crafting.craft") {
            if lake {
                let carried = s.count("bucket") + s.count("water_bucket").min(1);
                missing.extend(std::iter::repeat_n("bucket", 2u32.saturating_sub(carried) as usize));
            }
            workshop::batch_gear(s, &mut step, &missing);
        }
        Some((stage, step))
    }

    fn lake_scout(water: bool) -> Json {
        advice("scout", "Survey safe surface banks before committing to a diamond mine.",
            &["Fall back to a diamond pick after the search budget"])
            .with("lookFor", vec![if water { "lava" } else { "water" }])
            .with("seekLake", true)
    }

    fn lake_ignition(&mut self) -> Json {
        // Keep the reserved ingot while a bounded survey looks for gravel.
        let ignition = self.need("flint_and_steel", self.s.count("flint_and_steel") + 1);
        if ignition.s("kind") == Some("scout") {
            ignition.with("seekLake", true)
        } else {
            ignition
        }
    }

    // The last armor piece may already be equipped when the furnace
    // finishes funding the buckets. Keep both in the same table session
    // even when there is no remaining gear queue to append them to.
    fn lake_bucket_job(&mut self, buckets: u32, searching: bool) -> Json {
        let mut step = self.need("bucket", buckets + 1);
        if searching && self.pinned && self.fast_start && buckets == 0
            && self.s.count("water_bucket") == 0
            && self.stock.get("minecraft:iron_ingot").copied().unwrap_or(0) >= self.lake_iron()
            && workshop::find_recipe(self.s, "bucket").is_some_and(|r|
                r.id == "minecraft:bucket" && r.ingredients.len() == 3
                    && r.ingredients.iter().all(|cell| cell == &["minecraft:iron_ingot"]))
        {
            workshop::batch_gear(self.s, &mut step, &["bucket", "bucket"]);
        }
        step
    }

    // Avoid a diamond detour only when the local bank offers enough sources.
    // Take water opportunistically on the approach, before reaching the lake.
    fn direct_frame(&mut self) -> Option<Json> {
        let s = self.s;
        if !self.speedcast || s.health < 12. || s.food < 10 || s.on_fire
            || s.in_lava || short(&s.dimension) != "overworld"
        {
            return None;
        }
        let water = s.count("water_bucket") > 0;
        let buckets = s.count("bucket");
        let needed = if water { 1 } else { 2 };
        let searching = self.lake_route();
        if !s.on_ground || s.in_water {
            // A navigation handoff can land between jumping and touching
            // down. Casting needs dry footing, but a temporary loss of it
            // must not turn a funded lake survey into a diamond-pick bill.
            if !searching || s.gliding || s.vehicle.is_some() || s.count("iron_ingot") < self.lake_iron() {
                return None;
            }
            // A furnace pickup can finish between ground contacts. The
            // ingots already fund the missing kit, even if none of it has
            // been crafted. Never start a bucket interaction while moving
            // through water, or place a workstation there.
            if !s.in_water {
                if buckets < needed {
                    return Some(self.lake_bucket_job(buckets, searching));
                }
                if crate::speedcast::igniter(s).is_none() {
                    return Some(self.lake_ignition());
                }
            }
            return (crate::inventory::throwaway_count(s) >= crate::speedcast::MIN_BLOCKS)
                .then(|| Self::lake_scout(water));
        }
        if searching && s.count("iron_ingot") < self.lake_iron() {
            // Stay on iron even one ingot short. A water detour or diamond
            // survey would take us away from the mine before ignition is funded.
            return Some(self.need("iron_ingot", self.lake_iron()));
        }
        if !water && buckets > 0 && let Some(fill) = crate::portal::casting_hint(s, self.world) {
            return Some(fill);
        }
        if let Some(hint) = crate::speedcast::hint_with_break(s, self.world, self.dig) {
            // Spend only carried surplus on batching, never abandon a
            // viable bank to search for more iron. Preserve pickup space.
            if buckets < 3 && s.count("iron_ingot") >= 3 && s.count("crafting_table") > 0
                && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 4
                && let batch = self.need("bucket", buckets + 1)
                && batch.s("kind") == Some("craft")
                && batch.get("arguments").and_then(|a|a.s("item")) == Some("minecraft:bucket")
            {
                return Some(batch.with("reason","Use spare iron to carry multiple lava sources per trip."));
            }
            return Some(hint);
        }
        if self.tier >= 4 || self.tier < 2 {
            return None;
        }
        self.scan();
        let sources = self.sources.get("lava").into_iter().flatten().filter(|&&p| {
            p.y == s.feet().y - 1 && self.world.block(p).is_some_and(|b|
                b.fluid == crate::blocks::Fluid::Lava { source: true })
        }).take(10).count();
        if buckets < needed && (sources >= 10 || s.count("iron_ingot") >= 3
            && (searching || self.near("water").is_some())) {
            return Some(self.lake_bucket_job(buckets, searching));
        }
        if searching {
            if crate::speedcast::igniter(s).is_none() {
                return Some(self.lake_ignition());
            }
            // A failed preview rejects this stance, not the entire lake.
            // The level source count changes on a single stair step. Using
            // it to switch to diamond mining here sends a funded survey
            // back down the same stair it will immediately climb again.
            // Let the campaign try other banks within its existing budget.
            if crate::inventory::throwaway_count(s) >= crate::speedcast::MIN_BLOCKS {
                return Some(Self::lake_scout(water));
            }
        }
        if sources < 10 && !searching {
            return None;
        }
        if crate::speedcast::igniter(s).is_none() {
            return Some(self.need("flint_and_steel", self.s.count("flint_and_steel") + 1));
        }
        if crate::inventory::throwaway_count(s) < crate::speedcast::MIN_BLOCKS {
            // A fed compact expedition can lose sight of its bank by
            // quarrying the ridge for a larger mould. Seek the actual
            // shore first. If a nearby pool rejects the compact preview,
            // leave the ordinary scaffold and ignition requirements intact.
            if searching && self.fast_credits && water && s.feet().y >= 48
                && s.hurt_time == 0 && self.near("lava").is_none()
                && crate::speedcast::Speedcast::funded_cast(s)
            {
                return Some(Self::lake_scout(true));
            }
            let blocks = self.gather(&["stone", "cobblestone", "andesite", "granite", "diorite"], "scaffold");
            if blocks.s("tool").is_some() {
                return Some(blocks);
            }
            // On soil or dunes there may be no local mould material.
            // A stocked edge kit still merits the normal bounded survey.
            // Keep local scaffold acquisition and any rejected nearby
            // pool on their original fallback instead of circling them.
            if searching && self.dig && s.feet().y >= 48
                && self.near("lava").is_none()
                && (crate::speedcast::Speedcast::compact_stock(s) || crate::speedcast::compact_before_fill(s))
            {
                return Some(Self::lake_scout(water));
            }
        }
        None
    }

    fn portal(&mut self) -> Json {
        if let Some(p) = self.near("nether_portal") {
            return advice(
                "enter_portal",
                "Check the approach and enter the active portal. Verify the dimension after transit.",
                &["Mark the return coordinates first"],
            )
            .with("observedAt", p.arr());
        }
        let s = self.s;
        let igniter = crate::speedcast::igniter(s).is_some();
        let build = || {
            advice(
                "build_portal",
                "Construct or light the frame and verify active portal blocks.",
                &["Find a clear site with a solid foundation"],
            )
        };
        // A previous build may already have consumed every block. Ask the
        // builder about a repair or ignition before mining the frame itself.
        if let Some((foot, gate)) = crate::portal::find_frame(s, self.world,
            self.sources.get("obsidian").map(Vec::as_slice).unwrap_or_default(), self.portal_foot.as_ref())
        {
            if let Some(p) = gate {
                return advice("enter_portal", "Return to the verified active gate.", &[])
                    .with("observedAt", p.arr()).with("portalFoot", foot.arr());
            }
            let step = if igniter { build() } else { self.need("flint_and_steel", s.count("flint_and_steel") + 1) };
            return step.with("portalFoot", foot.arr());
        }
        if igniter && self.near("obsidian").is_some() && crate::portal::next(s, self.world).is_some() {
            return build();
        }
        let obsidian = self.stock.get("minecraft:obsidian").copied().unwrap_or(0);
        if obsidian < 10 {
            if let Some(step) = self.direct_frame() {
                return step;
            }
            // The ordinary acquisition chain handles iron, three diamonds,
            // a recipe-book pick, then one verified pickup at a time.
            let mut step = self.need("obsidian", s.count("obsidian") + (10 - obsidian));
            if self.can_cast && self.tier >= 4 && step.s("kind") == Some("scout") {
                // A local crust over lava can hide a dry rim farther along
                // the same shore, even before the first verified pickup.
                if self.pinned && self.dig && (obsidian > 0 || self.near("obsidian").is_some()) {
                    let fringe = obsidian::fringe(s, self.world);
                    if !fringe.is_empty() {
                        self.sources.insert("obsidian".into(), fringe);
                        let pin = self.gather(&["obsidian"], "obsidian");
                        if pin.s("kind") == Some("gather") { return pin; }
                    }
                }
                let full = self.stock.contains_key("minecraft:water_bucket");
                let bucket = self.stock.contains_key("minecraft:bucket");
                if !full && !bucket {
                    if self.near("obsidian").is_none() || self.s.count("iron_ingot") >= 3 {
                        return self.need("bucket", 1);
                    }
                } else if let Some(hint) = crate::portal::casting_hint(s, self.world) {
                    return hint;
                }
                step.set("lookFor", vec!["obsidian", if full { "lava" } else { "water" }]);
                // nearbyMatches still counts only mineable obsidian. A
                // visible lava sample need not be shallow or pourable.
                if full && self.pinned {
                    let seen = self.sources.get("lava").into_iter().flatten().take(12)
                        .any(|&p| crate::speedcast::Speedcast::visible_lava(s, self.world, p));
                    step.set("sampledVisibleLava", seen);
                }
            }
            return step;
        }
        if !igniter {
            return self.need("flint_and_steel", s.count("flint_and_steel") + 1);
        }
        let supports = self.stock.iter().filter(|(id, _)| is_throwaway(id)).map(|(_, n)| *n).sum();
        if supports < PORTAL_SUPPORTS {
            self.note("scaffold", supports, PORTAL_SUPPORTS);
            if self.tier == 0 {
                let dirt = self.gather(&["dirt"], "dirt");
                return if dirt.s("tool").is_some() {
                    dirt
                } else {
                    self.need("wooden_pickaxe", s.count("wooden_pickaxe") + 1)
                };
            }
            return self.gather(
                &[
                    "dirt",
                    "stone",
                    "cobblestone",
                    "deepslate",
                    "cobbled_deepslate",
                    "blackstone",
                    "andesite",
                    "diorite",
                    "granite",
                    "tuff",
                ],
                "scaffold",
            );
        }
        build()
    }

    fn eyes(&mut self, target: u32) -> Json {
        let s = self.s;
        let missing = target.saturating_sub(s.count("ender_eye"));
        let powder = s.count("blaze_powder");
        let rods = s.count("blaze_rod");
        let pearls = s.count("ender_pearl");
        self.note("ender_eye", s.count("ender_eye"), target);
        self.note("ender_pearl", pearls, missing);
        self.note("blaze_rod", rods, missing.saturating_sub(powder).div_ceil(2));
        if powder + rods * 2 < missing {
            if short(&s.dimension) != "the_nether" {
                return self.portal();
            }
            return self.need("blaze_rod", (missing - powder).div_ceil(2));
        }
        if pearls < missing {
            return self.need("ender_pearl", missing);
        }
        if powder < missing {
            return self.need("blaze_powder", missing);
        }
        self.craft("ender_eye", false)
    }
}

pub(crate) fn usable_bow(s: &Snapshot) -> bool {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .any(|i| i.short() == "bow" && i.count > 0 && i.durability_left().is_none_or(|n| n > 3))
}
// A healthy runner with no meal left on the central island cannot
// restore hunger by roaming. Keep the ordinary safety checks for
// damage, other mobs and weak health. No exception outside the End.
pub(crate) fn end_ration_gap(s: &Snapshot) -> bool {
    matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end")
        && s.health >= 18. && s.hurt_time == 0 && s.damage_taken <= 0.
        && !s.on_fire && !s.in_lava && s.on_ground && !s.using_item
        && !s.inventory.iter().take(36).flatten().any(|i|
            i.count > 0 && i.short() != "chicken" && food_value(i.short()).is_some())
}

pub(crate) fn ammo(s: &Snapshot) -> u32 {
    ["arrow", "spectral_arrow", "tipped_arrow"]
        .into_iter()
        .map(|id| s.count(id))
        .sum()
}

fn invalid(reason: &str) -> Json {
    Json::obj().with("error", "invalid_arguments").with("message", reason)
}

pub(crate) fn neutral_piglin(s: &Snapshot, e: &crate::snapshot::EntityInfo) -> bool {
    e.short_kind() == "piglin" && !e.targeting_me && s.attacker != Some(e.id)
        && s.damage_taken <= 0. && s.hurt_time == 0 && crate::barter::protected(s)
        && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
}

pub(crate) fn fresh_nether(s: &Snapshot, args: &Json) -> bool {
    matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
        && s.in_world && s.integrated && !s.creative
        && args.s("goal") == Some("dragon") && args.b("freshWorld") == Some(true)
        && args.b("creditsRun") == Some(true)
        && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
}

// The client classifies even passive zombified piglins as hostile. For
// retreat decisions only, keep the whole group suspect if one member is
// near, hurt, targeted us or is closing. Never infer that a trade, a mine
// or a route through the herd is safe from these observations.
pub(crate) fn quiet_zombified_group(s: &Snapshot, args: &Json) -> bool {
    fresh_nether(s, args) && s.damage_taken <= 0. && s.hurt_time == 0 && !s.on_fire
        && s.entities.iter().filter(|e| e.alive && e.short_kind() == "zombified_piglin").all(|e| {
            let toward = s.pos.sub(e.pos);
            e.pos.is_finite() && !e.targeting_me && !e.fuse_lit && s.attacker != Some(e.id)
                && e.hurt_time == 0 && e.vel.is_finite() && e.pos.distance_sqr(s.pos) >= 16.
                && e.vel.horizontal().dot(toward.horizontal().normalize()) < 0.08
        })
}

fn packed_station_ready(s: &Snapshot) -> bool {
    if !s.integrated || !s.in_world
        || s.creative || s.dead || !s.on_ground || s.in_water || s.in_lava || s.on_fire
        || s.inventory_pending || s.menu.is_some() || s.screen_open || s.using_item
        || s.hurt_time > 0 || s.damage_taken > 0. || s.vehicle.is_some() || s.gliding
        || s.entities.iter().any(|e| e.short_kind() == "player"
            || e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos) <= 144.)
    {
        return false;
    }
    true
}

fn single_plain_stack(s: &Snapshot, id: &str) -> Option<u32> {
    let mut stacks = s.inventory.iter().take(36).flatten().filter(|it| it.id == id);
    let it = stacks.next()?;
    (stacks.next().is_none() && it.plain_stack && it.enchantments.is_empty()
        && it.damage == 0 && it.max_damage == 0 && (1..=64).contains(&it.count)).then_some(it.count)
}

// Only admit one known grid. Both source slots empty before the workshop
// checks the result. That leaves room even when the table is already
// deployed or needs to be picked back up. Never rely on throwing gear out.
fn pick_replaces_input(s: &Snapshot, next: &mut Json) -> bool {
    const PICK: &str = "minecraft:diamond_pickaxe";
    const DIAMOND: &str = "minecraft:diamond";
    const STICK: &str = "minecraft:stick";
    if next.s("tool") != Some("crafting.craft") || next.s("recipe") != Some(PICK)
        || !packed_station_ready(s)
        || single_plain_stack(s, "minecraft:crafting_table") != Some(1)
        || single_plain_stack(s, DIAMOND) != Some(3) || single_plain_stack(s, STICK) != Some(2)
    {
        return false;
    }
    let Some(job) = next.get_mut("arguments") else { return false; };
    if job.s("item") != Some(PICK) || job.i("count") != Some(1) || job.get("items").is_some()
        || job.b("autoCraftingTable") != Some(true) || job.b("cleanupPlacedTable") != Some(true)
        || job.s("recipeId").is_some_and(|id| id != PICK)
    {
        return false;
    }
    let Some(r) = workshop::find_recipe(s, PICK) else { return false; };
    let cells = [DIAMOND, DIAMOND, DIAMOND, STICK, STICK];
    if r.id != PICK || r.result_count != 1 || (r.width, r.height) != (3, 3)
        || r.ingredients.len() != cells.len() || !r.ingredients.iter().zip(cells)
            .all(|(opts, id)| opts.len() == 1 && normalize(&opts[0]) == id)
    {
        return false;
    }
    job.set("recipeId", PICK);
    next.set("packedCraft", true);
    true
}

// Deploying one private furnace frees its own slot. A single complete
// meal stack then moves into the empty input and is consumed one-for-one.
// Its slot receives the cooked food, the fuel slot takes any leftovers,
// and the original furnace slot remains available for recovery. Never
// assume partial, split, mixed or container-returning loads balance out.
// The workshop still verifies actual space before each extraction.
fn meal_replaces_input(s: &Snapshot, next: &Json) -> bool {
    if next.s("tool") != Some("furnace.smelt") || !packed_station_ready(s) {
        return false;
    }
    let Some(job) = next.get("arguments") else { return false; };
    let (Some(raw), Some(out), Some(fuel), Some(count)) =
        (job.s("input"), job.s("output"), job.s("fuel"), job.i("count")) else { return false; };
    if job.b("privateFurnace") != Some(true) || job.b("cleanupAfter") != Some(true)
        || job.get("ironAfterMeal").is_some() || !(1..=8).contains(&count)
        || !COOK.contains(&(short(raw), short(out)))
        || !(matches!(short(fuel), "coal" | "charcoal" | "stick") || short(fuel).ends_with("_planks"))
    {
        return false;
    }
    single_plain_stack(s, "minecraft:furnace") == Some(1) && single_plain_stack(s, raw) == Some(count as u32)
        && single_plain_stack(s, fuel).zip(workshop::burn_ticks(fuel))
            .is_some_and(|(n, ticks)| n * ticks >= count as u32 * 200)
}

/// Plan a step from real game observations. `count` means a carried total,
/// unlike the relative output count of a crafting job. `eyeReserve` is the
/// additional allowance for travel beyond the twelve empty frames.
pub fn plan(s: &Snapshot, world: &dyn BlockView, events: &EventStore, args: &Json) -> Json {
    if args.get("goal").is_some_and(|v| v.as_str().is_none()) {
        return invalid("goal must be a string");
    }
    let goal = args.s("goal").unwrap_or("dragon");
    let count = args.i("count").unwrap_or(if goal == "iron" { 3 } else { 1 });
    let reserve = args.i("eyeReserve").unwrap_or(2);
    if !(1..=4096).contains(&count)
        || !(0..=32).contains(&reserve)
        || args.get("count").is_some_and(|v| v.as_f64() != Some(count as f64))
        || args.get("eyeReserve").is_some_and(|v| v.as_f64() != Some(reserve as f64))
    {
        return invalid("count must be an integer in 1..4096 and eyeReserve in 0..32");
    }
    if !matches!(goal, "resource" | "food" | "tools" | "iron" | "portal" | "eyes" | "dragon") {
        return invalid("Choose resource, food, tools, iron, portal, eyes or dragon");
    }
    let item = normalize(args.s("item").unwrap_or(""));
    let item = short(&item);
    if goal == "resource"
        && (item.is_empty()
            || item.len() > 128
            || !item.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    {
        return invalid("Provide a vanilla item id, log or planks");
    }
    if !s.in_world {
        return Json::obj()
            .with("goal", goal)
            .with("stage", "offline")
            .with("complete", false)
            .with("next", advice("join", "A world snapshot is required.", &[]))
            .with("evidence", Json::obj())
            .with("deficits", Json::arr());
    }
    let mut survey = Survey::new(s, world);
    survey.sight_limited_stronghold = args.b("sightLimitedStronghold") == Some(true);
    survey.pinned = args.b("pinnedGather") == Some(true);
    if short(&s.dimension) == "overworld" { survey.portal_foot = args.get("portalFoot").cloned(); }
    survey.dig = survey.pinned && args.b("allowBreak") == Some(true);
    survey.can_cast = survey.dig && args.b("allowPlace") != Some(false);
    survey.speedcast = survey.can_cast && args.b("speedcast") != Some(false);
    let count = count as u32;
    let dim = short(&s.dimension);
    // An explicit standalone eyes request is an inventory total. Never
    // let a generic count shrink the dragon campaign's frame reserve.
    let target = if goal == "eyes" && args.get("count").is_some() {
        count
    } else {
        12 + reserve as u32
    };
    let eyes = s.count("ender_eye");
    let live_dragon = s.entities.iter().find(|e| e.short_kind() == "ender_dragon" && e.alive && e.health != Some(0.0));
    let receipt = defeat(events).filter(|_| dim == "the_end" && live_dragon.is_none());
    // Waiting for the very mob we need to move away makes a melee
    // encounter stall forever. Yield to combat only for that exact kind,
    // and only while healthy and without a second close threat.
    let missing = target.saturating_sub(eyes);
    survey.survey_lakes = survey.speedcast && args.b("surveyLakes") == Some(true)
        && (goal == "portal" || (matches!(goal, "dragon" | "eyes")
            && s.count("blaze_powder") + 2 * s.count("blaze_rod") < missing));
    survey.fast_start = goal == "dragon" && args.b("fastStart") == Some(true)
        && args.b("freshWorld") == Some(true) && s.count("blaze_rod") == 0
        && s.count("blaze_powder") == 0 && eyes == 0;
    survey.fast_credits = survey.fast_start && survey.can_cast && args.b("creditsRun") == Some(true)
        && dim == "overworld" && s.integrated && !s.creative
        && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player || e.short_kind()=="player");
    let hunt = if s.health <= 10. || (s.food <= 14 && !(goal == "dragon" && end_ration_gap(s)))
        || !matches!(goal, "dragon" | "eyes") {
        None
    } else if dim == "the_end" && goal == "dragon" {
        Some("ender_dragon")
    } else if dim == "the_nether" && s.count("blaze_powder") + 2 * s.count("blaze_rod") < missing {
        Some("blaze")
    } else if dim == "the_nether" && s.count("ender_pearl") < missing {
        Some("enderman")
    } else {
        None
    };
    let quiet = quiet_zombified_group(s, args);
    let mut nearby = s.entities.iter().filter(|e| e.alive && e.hostile
        && e.pos.distance_sqr(s.pos) < 25.0 && !neutral_piglin(s, e)
        && !(quiet && e.short_kind() == "zombified_piglin"));
    let contact = nearby.next();
    let danger = s.in_lava
        || s.on_fire
        || (s.eye_in_water && s.air <= s.max_air / 2)
        || (s.fall_distance > 4.0 && !s.on_ground && !s.gliding && !s.in_water)
        || contact.is_some_and(|e| {
            Some(e.short_kind()) != hunt
                || e.is_player
                || e.tamed
                || e.custom_named
                || e.uuid.is_empty()
                || nearby.next().is_some()
        });
    let done = advice("done", "Current observations satisfy the requested milestone.", &[]);
    let (mut stage, mut next) = if s.dead || s.health <= 0.0 {
        (
            "recover",
            advice(
                "respawn",
                "Recover from death and recheck supplies.",
                &["Review the last safe position before returning"],
            ),
        )
    } else if danger {
        (
            "survive",
            advice("escape", "Let the survival controller address the immediate hazard before resuming work.", &[]),
        )
    } else if s.screen_open || s.menu.is_some() {
        (
            "busy",
            advice(
                "wait",
                "An open screen or container may own the inventory.",
                &["Wait for its current job to finish"],
            ),
        )
    } else if goal == "dragon" && receipt.is_some() {
        (
            "dragon_defeated",
            done.with("followUp", "Verify a safe exit from the End separately. Credits were not observed."),
        )
    } else if goal == "resource" {
        ("resource", survey.need(item, count))
    } else if goal == "food" {
        ("food", if s.food >= 18 && survey.nutrition >= FOOD_RESERVE { done } else { survey.provision() })
    } else if goal == "tools" {
        ("tools", if survey.tier >= 2 { done } else { survey.need("stone_pickaxe", s.count("stone_pickaxe") + 1) })
    } else if goal == "iron" {
        ("iron", survey.need("iron_ingot", count))
    } else if goal == "portal" {
        (
            "portal",
            if dim == "the_nether" {
                done
            } else if dim == "overworld" {
                survey.portal()
            } else {
                advice("return", "Return to the Overworld before planning a Nether trip.", &[])
            },
        )
    } else if goal == "eyes" && eyes >= target {
        ("eyes", done)
    } else if dim == "the_end" {
        if goal == "eyes" {
            ("return", advice("return", "Return to an area with the missing eye ingredients.", &[]))
        } else if let Some(dragon) = live_dragon {
            let crystals = s.entities.iter().filter(|e| e.short_kind() == "end_crystal" && e.alive).count();
            (
                "end",
                advice(
                    "dragon",
                    "Track this dragon and verify a matching defeat event before declaring victory.",
                    &["Preserve a route back to the island", "Resupply before continuing if necessary"],
                )
                .with("uuid", dragon.uuid.as_str())
                .with("loadedCrystals", crystals),
            )
        } else {
            (
                "end",
                advice(
                    "observe",
                    "No current dragon defeat event is available. Inspect the island and event stream.",
                    &["Check the exit portal separately"],
                ),
            )
        }
    } else if dim != "overworld" && dim != "the_nether" {
        ("dimension", advice("observe", "This dimension has no known progression route.", &[]))
    } else if fresh_nether(s, args)
        && (s.food <= 14 || s.health < 16. && s.food < 18)
        && survey.nutrition == 0 && s.count("chicken") > 0
    {
        if let Some(step)=survey.pantry().or_else(|| survey.nether_chicken()) {
            ("food",step)
        } else {
            ("return",advice("return","No safe local cooking fuel. Return through the known gate to resupply.",&[]))
        }
    } else if goal == "dragon"
        && (s.food <= 14 || (s.health < 16. && s.food < 18
            && (survey.nutrition > 0
                // A wounded desert start can have wheat and a table but no
                // stone. Bake now to enable regeneration before scouting.
                || (dim == "overworld" && args.b("freshWorld") == Some(true)
                    && s.count("crafting_table") > 0 && s.count("wheat") >= 3
                    && survey.food_recipe("bread", 1, &["wheat"; 3]))))
            || (dim == "overworld" && survey.tier >= 2 && survey.nutrition < TRAVEL_MINIMUM))
    {
        let meal = survey.provision();
        // Do not walk away from a reachable vein or a ready craft on a full
        // stomach. Reserve long scouting trips for food until provisioned.
        if meal.s("kind") == Some("forage") && let Some(step) = survey.hunting_tool() {
            ("tools", step)
        } else if dim == "overworld" && survey.dig && args.b("freshWorld") == Some(true)
            && s.health >= 16. && s.food > 10 && survey.tier == 0
            && survey.count("log") + survey.count("planks") == 0
            && meal.s("kind") == Some("forage")
            && !s.entities.iter().any(|e| e.alive && matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken" | "rabbit"))
        {
            ("tools", survey.need("log", 1))
        } else if let Some(cast) = survey.cast_before_timber(&meal) {
            ("eyes", cast)
        } else if dim == "overworld"
            && s.food >= 18
            && meal.s("kind") == Some("forage")
        {
            match survey.gear() {
                Some((stage, step)) if step.s("tool").is_some() => (stage, step),
                Some((stage, step)) if args.b("explore") != Some(false) && survey.rationed_iron(&step)
                    => (stage, step.with("rationedIron",true)),
                None if args.b("explore") != Some(false) => match survey.rationed_bank(args) {
                    Some(step) => ("eyes", step),
                    None => ("food", meal),
                },
                _ => ("food", meal),
            }
        } else {
            ("food", meal)
        }
    } else if dim == "the_nether" && (eyes >= target || (goal == "dragon"
        && s.count("ender_pearl") >= missing
        && s.count("blaze_powder") + 2 * s.count("blaze_rod") >= missing)) {
        (
            "return",
            advice(
                "return",
                "Return to the Overworld with enough eyes or ingredients and verify the crossing.",
                &["Use the recorded portal coordinates"],
            ),
        )
    } else if dim == "overworld" && goal == "dragon" && survey.near("end_portal").is_some() {
        (
            "stronghold",
            advice("enter_end", "Check supplies, mark a safe return point and enter the active End portal.", &[])
                .with("observedAt", survey.near("end_portal").map(|p| p.arr())),
        )
    } else if dim == "overworld"
        && goal == "dragon"
        && let Some(frame) = survey.near("end_portal_frame")
    {
        match frame_ring(world, frame, |p| survey.stronghold_visible(p)) {
            Some((center, empty)) if empty.len() as u32 > eyes => {
                ("eyes", survey.eyes(empty.len() as u32).with("frameCenter", center.arr()).with("emptySockets", empty))
            }
            Some((center, empty)) => {
                let hint = if empty.is_empty() {
                    advice("observe", "All frames are filled. Wait for active portal blocks before entering.", &[])
                } else {
                    advice(
                        "activate_portal",
                        "Fill only the listed empty sockets and verify active portal blocks.",
                        &[],
                    )
                };
                ("stronghold", hint.with("frameCenter", center.arr()).with("emptySockets", empty))
            }
            None => (
                "stronghold",
                advice("inspect_frames", "Load and inspect all twelve frames before using eyes.", &[])
                    .with("observedAt", frame.arr()),
            ),
        }
    } else if dim == "overworld" && goal == "dragon" && args.b("returnFrames") == Some(true) {
        // A retreat can take us outside the six-block survey after spending
        // eyes. Inspect the same ring again before assuming a shortage.
        ("stronghold", advice("return_frames", "Return to the last verified portal viewpoint and recount empty sockets.", &[]))
    } else if eyes >= target {
        (
            "stronghold",
            advice(
                "locate",
                "Track eye bearings from separated positions and recover drops. Recheck the eye budget after every throw.",
                &["Return to a known stronghold entrance"],
            ).with("allowBreak",args.b("allowBreak").unwrap_or(false)),
        )
    } else if goal == "dragon" && dim == "overworld" {
        survey.gear().unwrap_or_else(|| ("eyes", survey.eyes(target)))
    } else {
        ("eyes", survey.eyes(target))
    };
    let solo_miner = goal == "dragon" && dim == "overworld" && survey.dig && args.b("freshWorld") == Some(true)
        && !s.players.iter().any(|(uuid, _)| uuid.is_empty() || !uuid.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player);
    let fresh_miner = solo_miner && matches!(survey.tier, 2 | 3);
    if let Some(step) = survey.conventional_fuel(&next, events)
        .or_else(|| survey.armor_timber(stage, &next, events))
    {
        next = step;
    }
    if solo_miner && let Some(step) = survey.dusk_tools(&next,events)
        .or_else(||survey.daytime_tools(&next,events))
        .or_else(||survey.starter_timber(&next, events)) {
        next = step;
    }
    // Carry fuel, replacement handles and a shield's worth of timber before
    // leaving a tree. Only take already reachable logs, never start a second
    // wood survey in place of an active search for food or a needed tool.
    if goal == "dragon" && dim == "overworld" && survey.dig && survey.tier >= 1
        && s.food >= 16 && next.s("kind") == Some("scout")
        && !(fresh_miner && survey.ore_trip(&next).is_some())
        && next.get("lookFor").and_then(Json::as_array).is_some_and(|ids|
            ids.iter().any(|id| matches!(id.as_str(),Some("stone" | "iron_ore" | "diamond_ore"))))
        && survey.needs_optional_timber(args.b("freshWorld") == Some(true), events)
    {
        // Hunting after the first stone tools often leaves us above a
        // second stone descent, this time for the furnace. It can become
        // the iron mine as soon as the last meat drops are picked up.
        // Use the same bounded dry timber opportunity before leaving.
        let first_kitchen = survey.fast_credits && survey.pinned && survey.tier == 2
            && survey.survey_lakes && survey.pickup_safe() && s.food == 20 && s.health >= 20.
            && s.count("furnace") == 0 && s.count("shield") == 0 && s.count("crafting_table") > 0
            && s.count("stone_axe") > 0 && s.count("porkchop") + s.count("beef") > 0
            && survey.starter_bill_short()
            && next.get("lookFor").and_then(Json::as_array).is_some_and(|ids|
                ids.iter().any(|id| id.as_str() == Some("stone")));
        let extra = survey.gather(LOGS,"log");
        if survey.optional_timber(&extra) {
            next = extra.with("optionalTimber", true)
                .with("reason","Take nearby timber for torches, replacement tools and fuel before descending.");
        } else if survey.survey_lakes && (survey.tier == 1 || first_kitchen)
            && let Some(branch) = survey.branch_supply(&extra) {
            next = branch;
        } else if survey.fast_start && survey.survey_lakes && (survey.tier == 1 || first_kitchen)
            && s.integrated && s.on_ground && !s.in_water && !s.in_lava && !s.on_fire
            && !s.screen_open && s.menu.is_none() && s.vehicle.is_none() && !s.using_item
            && s.health>=20. && s.food==20 && s.count("crafting_table")>0
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos)<144.)
            && let Some(trunk)=survey.departure_trunk(true)
        {
            next=trunk.with("optionalTimber",true);
        }
    }
    if fresh_miner && stage=="combat" && args.b("creditsRun")==Some(true)
        && args.b("returnForHandles")!=Some(true)
        && let Some(step)=survey.first_iron_load(&next,events)
    {
        stage=if step.b("tripPick")==Some(true) {"tools"} else {"iron"};
        next=step;
    }
    if goal == "dragon"
        && dim == "overworld"
        && survey.pinned
        && !(survey.fast_start && args.b("creditsRun") == Some(true) && !survey.fast_credits)
        && s.health >= 16.
        && s.food >= 16
        && s.on_ground
        && !s.in_water
        && survey.nutrition >= TRAVEL_MINIMUM
        && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 2
        && matches!(
            next.s("kind"),
            Some("scout" | "enter_portal" | "locate" | "enter_end" | "activate_portal")
        )
    {
        if let Some(step) = survey.ranged(events) {
            next = step.with("optionalRanged", true);
            stage = "ranged";
        } else if matches!(next.s("kind"), Some("scout" | "enter_portal" | "locate")) {
            // A hint on the original action lets the executor fall through to
            // ordinary exploration when a target is absent or a hunt expires.
            next.set("rangedSupply", true);
        }
    }
    if goal == "dragon" && survey.pinned
        && let Some(step) = crate::speedrun::shortcut(s, world, events, args, stage, &next)
    {
        stage = "shortcut";
        next = step;
    }
    if fresh_miner && stage == "food" && let Some(step) = survey.kitchen_prep(&next, events) {
        next = step;
    }
    if fresh_miner && stage == "food" && next.s("kind") == Some("forage")
        && let Some(step) = survey.food_route_supply(events)
    {
        next = step;
    }
    if fresh_miner {
        // An optional preparation must not repeatedly replace a mining
        // handoff after the client refused an earlier craft.
        if next.s("kind") != Some("scout") || !events.events.iter().rev()
            .take_while(|e| !matches!(e.kind.as_str(), "world_left" | "world_joined")
                && s.millis.saturating_sub(e.at_ms) < 90_000)
            .any(|e| e.kind == "mission_ended"
                && e.data.get("next").is_some_and(|n| n.b("handleReserve") == Some(true)
                    || n.b("departureSupply") == Some(true)))
        {
            if args.b("creditsRun") == Some(true)
                && let Some(step) = survey.deep_pick(&next, events)
            {
                next = step.with("departureSupply", true);
            }
            survey.reserve_handles(&mut next);
            if args.b("splitFurnace") != Some(false) && let Some(step) = survey.split_iron(&next, events) {
                next = step;
            }
            if let Some(step) = survey.departure(&next)
                && (step.b("optionalTimber") != Some(true) || survey.needs_optional_timber(true, events))
            {
                next = step.with("departureSupply", true);
            }
        }
    }
    if goal == "dragon" && dim == "overworld" && args.b("freshWorld") == Some(true)
        && args.b("creditsRun") == Some(true) && survey.can_cast
        && let Some(step) = survey.deep_ignition(stage, &next, events)
    {
        next = step;
    }
    // A diamond pick ends the iron equipment budget, but does not light
    // the frame. Keep the campaign's bounded, adjacent gravel check active.
    if solo_miner && survey.tier >= 2 && let Some(step) = survey.recover_ignition(&next,args,events) {
        next = step;
    } else if fresh_miner && let Some(step) = survey.ignition_reserve(&next, events)
        .or_else(|| survey.coal_reserve(&next, events))
        .or_else(|| survey.armor_fuel(&next, events, stage == "armor" && args.b("creditsRun") == Some(true)))
        .or_else(|| (stage == "armor" && args.b("creditsRun") == Some(true))
            .then(|| survey.armor_refill(&next, events)).flatten())
    {
        next = step;
    }
    // Reuse the ore survey rather than running a second volume scan on
    // every barren handoff. These are hints only. The campaign must still
    // observe a dry, reversible walk and the mission must re-pin on arrival.
    if solo_miner && survey.tier >= 2 && args.b("recoverIgnition") == Some(true)
        && args.b("creditsRun") == Some(true) && next.s("kind") == Some("scout")
        && next.i("nearbyMatches") == Some(0) && s.count("iron_ingot") > 0
        && let Some(gravel) = survey.sources.get("gravel")
    {
        let f = s.feet();
        let mut banks: Vec<_> = gravel.iter().copied().filter(|p| (-2..=1).contains(&(p.y-f.y))).collect();
        banks.sort_unstable_by_key(|p| f.dist_sqr(*p));
        if !banks.is_empty() {
            next.set("ignitionBanks", banks.into_iter().take(32).map(|p| p.arr()).collect::<Vec<_>>());
        }
    }
    if fresh_miner && stage == "armor" && let Some(step) = survey.meal_iron(&next, events) {
        stage = "food";
        next = step;
    }
    if goal == "dragon" && dim == "overworld" && survey.pinned && args.b("freshWorld") == Some(true)
        && (stage == "eyes" || stage == "armor" && next.b("beforeOptionalArmor") == Some(true)
            || solo_miner && stage == "stronghold" && next.s("kind") == Some("enter_end"))
        && !events.events.iter().rev()
            .take_while(|e| !matches!(e.kind.as_str(), "world_left" | "world_joined")
                && s.millis.saturating_sub(e.at_ms) < 90_000)
            .any(|e| e.kind == "mission_ended"
                && e.data.get("next").is_some_and(|n| n.b("portalMeal") == Some(true)))
        && let Some(step) = survey.portal_meal(&next, events, args)
    {
        stage = "food";
        // Preparations are individually bounded. Only the smelt itself
        // should suppress a following batch on another mission handoff.
        next = if step.b("surveyMealBoards") == Some(true) || step.b("surveyMealFurnace") == Some(true) {
            step
        } else { step.with("portalMeal", true) };
    }
    if fresh_miner && stage == "food" && next.s("kind") == Some("forage")
        && let Some(step) = fleece::hunt_supply(&survey, args, events)
    {
        next = step;
        stage = "end_beds";
    }
    // Raw chicken needs cooking. Keep a nearby flock available through the
    // first furnace handoff, but never preempt gathering edible food or a
    // verified meal. Two handoffs cover a short approach and an engagement.
    if fresh_miner && stage == "food" && survey.fast_start && survey.can_cast
        && next.b("portalMeal") != Some(true)
        && args.b("creditsRun") == Some(true) && (1..=2).contains(&s.count("chicken"))
        && (next.s("tool") == Some("furnace.smelt")
                && next.get("arguments").and_then(|a| a.s("input")) == Some("minecraft:chicken")
            || next.get("arguments").and_then(|a| a.s("item")) == Some("minecraft:furnace")
            || next.get("lookFor").or_else(|| next.get("arguments")?.get("blocks"))
                .and_then(Json::as_array).is_some_and(|ids| ids.iter().any(|id|
                    id.as_str().is_some_and(|id| matches!(short(id), "stone" | "cobblestone" | "deepslate" | "cobbled_deepslate")))))
        && events.events.iter().rev().take_while(|e|
            !matches!(e.kind.as_str(), "world_joined" | "world_left") && s.millis.saturating_sub(e.at_ms) < 60_000)
            .filter(|e| e.kind == "mission_ended" && e.data.get("next")
                .is_some_and(|n| n.i("batchChicken") == Some(i64::from(s.count("chicken")))))
            .take(2).count() < if s.count("furnace") > 0 { 1 } else { 2 }
        && crate::forage::batch_chicken(s,world).is_some()
    {
        next = advice("forage", "Collect a nearby adult chicken before deploying the furnace.", &[])
            .with("batchChicken", s.count("chicken"));
    }
    if goal == "dragon" && dim == "overworld"
        && (next.s("kind") == Some("locate") || next.s("kind") == Some("scout")
            && (next.b("seekLake") == Some(true) || !matches!(stage, "food" | "armor" | "iron" | "tools")
                && s.count("iron_ingot") >= 2))
    {
        let stock = (next.s("kind") == Some("locate"))
            .then(|| bed_stock::next(&survey, args, events)).flatten();
        let proposal = if stock.as_ref().is_some_and(|p| p.s("bedSheep").is_none()) { stock }
            else { fleece::craft(&survey, args, events).or(stock) };
        if let Some(step) = proposal
        {
            stage = "end_beds";
            next = step;
        }
    }
    // Do not spend the reserved climb on a new blind mining leg after
    // a midway coal pickup. Safety, food, active veins and workshop
    // receipts still take priority; the campaign owns the return latch.
    if fresh_miner && args.b("creditsRun")==Some(true) && args.b("returnForHandles")==Some(true)
        && s.integrated && s.food>14 && s.health>10.
        && (survey.ore_trip(&next).is_some() || survey.shaft_ore_detour(&next))
        && survey.count("log")==0 && survey.count("planks")<2 && s.count("stick")<2
        && s.inventory.iter().take(36).any(Option::is_none)
    {
        stage="tools";
        next=survey.gather(LOGS,"log").with("returnForHandles",true)
            .with("reason","Recover replacement handles before spending the remaining picks on a deeper stair.");
    }
    if fresh_miner && args.b("creditsRun") == Some(true) && !survey.survey_lakes
        && survey.speedcast && survey.nearest.contains_key("water")
        && let Some(fill) = departure_water(s, world, &next, events)
    {
        next = fill;
    }
    // Once the last armor craft completes, spare picks may cover the
    // entire descent but cannot supply the diamond pick's two handles.
    // Ask for timber before a blind search, keeping all local pickups,
    // recovery, iron and workshop actions above this handoff.
    if stage == "eyes" && survey.fast_credits && !survey.survey_lakes
        && survey.tier == 3 && args.b("explore") != Some(false)
        && next.i("nearbyMatches") == Some(0)
        && matches!(survey.ore_trip(&next), Some((3, _)))
        && s.count("stick") < 2 && survey.count("planks") < 2
        && survey.plank_source(LOGS).is_none()
        && survey.pickup_safe() && !s.gliding && !s.dead && s.damage_taken == 0.
    {
        stage = "tools";
        next = survey.gather(LOGS, "log").with("returnForHandles", true)
            .with("reason", "Get wood for the diamond pick before descending to search for diamonds.");
    }
    let achieved = match goal {
        "resource" => survey.count(item) >= count,
        "tools" => survey.tier >= 2,
        "iron" => s.count("iron_ingot") >= count,
        "food" => s.food >= 18 && survey.nutrition >= FOOD_RESERVE,
        "portal" => dim == "the_nether",
        "eyes" => eyes >= target,
        "dragon" => receipt.is_some(),
        _ => false,
    };
    let complete = achieved && next.s("kind") == Some("done");
    if !complete && next.s("kind") == Some("done") {
        next = advice(
            "reassess",
            "A prerequisite is available, but the requested goal still needs evidence.",
            &["Check inventory slots and crafting access"],
        )
    }
    if next.s("tool").is_some_and(|tool| tool != "player.eat")
        && s.inventory.len() >= 36
        && s.inventory.iter().take(36).all(Option::is_some)
        && !(solo_miner && args.b("creditsRun") == Some(true) && survey.can_cast
            && (stage == "food" && meal_replaces_input(s, &next)
                || stage == "eyes" && pick_replaces_input(s, &mut next)))
    {
        let output = next.get("verify").and_then(Json::as_array).and_then(|a| a.first());
        if !output.is_some_and(|check| check.s("item").is_some_and(|id| {
            // Inventory conditions name the resulting carried total.
            // Check the complete planned gain, not just one spare unit.
            let goal = check.i("count").and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
            let amount = goal.saturating_sub(s.count(id)).max(1);
            workshop::can_accept(s, &crate::snapshot::Item::new(id, amount))
        })) {
            next = advice(
                "make_room",
                "Reserve a free main-inventory slot for the result before spending materials.",
                &["Deposit spare items in a known cache"],
            )
        }
    }
    let evidence = Json::obj()
        .with("dimension", s.dimension.as_str())
        .with("tick", s.tick)
        .with("health", s.health)
        .with("hunger", s.food)
        .with("carriedNutrition", survey.nutrition)
        .with("pickTier", survey.tier)
        .with("usableBow", usable_bow(s))
        .with("arrows", ammo(s))
        .with("eyes", eyes)
        .with("eyeTarget", target)
        .with("pearls", s.count("ender_pearl"))
        .with("rods", s.count("blaze_rod"))
        .with("powder", s.count("blaze_powder"))
        .with("dragonDefeat", receipt)
        .with("localSurvey", survey.surveyed)
        .with("unknownCells", survey.unknown);
    let mut result = Json::obj()
        .with("goal", goal)
        .with("complete", complete)
        .with("stage", stage)
        .with("next", next)
        .with("deficits", std::mem::take(&mut survey.deficits))
        .with("evidence", evidence);
    if goal == "resource" {
        result.set("item", item);
        result.set("count", count);
        result.set("held", survey.count(item))
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        blocks::BlockInfo,
        geom::Vec3,
        sim::GridWorld,
        snapshot::{EntityInfo, Item, RecipeInfo},
    };
    fn snapshot(items: &[(&str, u32)]) -> Snapshot {
        let mut s = Snapshot {
            pos: Vec3::new(0.5, 64., 0.5),
            on_ground: true,
            in_world: true,
            dimension: "minecraft:overworld".into(),
            health: 20.,
            food: 20,
            air: 300,
            max_air: 300,
            inventory: vec![None; 41],
            ..Default::default()
        };
        for (slot, (id, n)) in items.iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id, *n))
        }
        s
    }
    fn args(goal: &str) -> Json {
        Json::obj().with("goal", goal)
    }
    fn resource(item: &str, count: u32) -> Json {
        args("resource").with("item", item).with("count", count)
    }
    fn go(s: &Snapshot, w: &dyn BlockView, a: Json) -> Json {
        plan(s, w, &EventStore::new("qa".into()), &a)
    }
    fn next(result: &Json) -> &Json {
        result.get("next").unwrap()
    }
    fn recipe(id: &str, n: u32, ingredients: &[&str], w: u8, h: u8) -> RecipeInfo {
        RecipeInfo {
            id: normalize(id),
            result: normalize(id),
            result_count: n,
            ingredients: ingredients.iter().map(|id| vec![normalize(id)]).collect(),
            width: w,
            height: h,
        }
    }
    fn bed_departure() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[("ender_eye",14),("cooked_beef",2),("crafting_table",1),
            ("coal",1),("oak_planks",11),("white_wool",2),("string",7)]);
        s.integrated = true;
        s.block_reach = 4.5;
        s.recipes = vec![recipe("white_wool",1,&["string";4],2,2),
            recipe("oak_planks",4,&["oak_log"],1,1),
            recipe("white_bed",1,&["white_wool","white_wool","white_wool",
                "oak_planks","oak_planks","oak_planks"],3,2)].into();
        let args = mining("dragon").with("freshWorld",true).with("creditsRun",true);
        (s,GridWorld::flat(),args)
    }

    #[test]
    fn bed_chain_verifies_boards_and_string_before_spending_for_the_end() {
        let (mut s,w,a) = bed_departure();
        s.inventory[4] = Some(Item::new("oak_planks",7));
        let insufficient = go(&s,&w,a.clone());
        assert_eq!(next(&insufficient).s("kind"),Some("locate"),"{insufficient}");
        s.inventory[7] = Some(Item::new("oak_log",1));
        for (item, total) in [("oak_planks",11),("white_wool",3),("white_bed",1)] {
            let p = go(&s,&w,a.clone());
            let n = next(&p);
            assert_eq!(n.s("tool"),Some("crafting.craft"),"{p}");
            assert_eq!(n.get("arguments").unwrap().s("recipeId").map(short),Some(item));
            assert_eq!(n.get("verify").unwrap().as_array().unwrap()[0].i("count"),Some(total));
            match item {
                "oak_planks" => {
                    s.inventory[4] = Some(Item::new(item,11));
                    s.inventory[7] = None;
                }
                "white_wool" => {
                    s.inventory[5] = Some(Item::new(item,3));
                    s.inventory[6] = Some(Item::new("string",3));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn departure_projects_stacked_planks_and_only_converts_funded_beds() {
        let (mut s, w, a) = bed_departure();
        // One board, no coal, handles or shield. Reserve 14 boards, and
        // require three more per bed even when the pack is nearly full.
        s.inventory[3] = Some(Item::new("oak_log", 8));
        s.inventory[4] = Some(Item::new("oak_planks", 1));
        s.inventory[5] = Some(Item::new("white_wool", 18));
        s.inventory[6] = None;
        std::sync::Arc::make_mut(&mut s.recipes)[1].ingredients[0].push(normalize("stripped_oak_log"));
        for (free, logs, planned) in [(5, 4, 1), (6, 5, 2), (10, 8, 6)] {
            let mut pack = s.clone();
            pack.inventory[6..36-free].fill(Some(Item::new("stone", 64)));
            let p = go(&pack, &w, a.clone());
            let boards = next(&p).get("arguments").expect("prepare logs");
            assert_eq!(boards.s("item"), Some("minecraft:oak_planks"), "{p}");
            assert_eq!(boards.i("count"), Some(4 * logs), "{p}");
            pack.inventory[3] = (logs < 8).then(|| Item::new("oak_log", 8 - logs as u32));
            pack.inventory[4] = Some(Item::new("oak_planks", 1 + 4 * logs as u32));
            let p = go(&pack, &w, a.clone());
            let beds = next(&p).get("arguments").expect("craft funded beds");
            assert_eq!(beds.s("item"), Some("minecraft:white_bed"), "{p}");
            assert_eq!(beds.i("count"), Some(planned), "{p}");
        }
        s.inventory[6] = Some(Item::new("stripped_oak_log", 1));
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("locate"));
        s.inventory[6] = None;
        s.inventory[3] = Some(Item::new("oak_log", 3));
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("locate"));
    }

    #[test]
    fn bed_departure_limits_and_failed_jobs_resume_the_original_route() {
        let (mut s,w,a) = bed_departure();
        for flag in ["creditsRun","freshWorld","endBeds","allowBreak","allowPlace"] {
            assert_eq!(next(&go(&s,&w,a.clone().with(flag,false))).s("kind"),Some("locate"),"{flag}");
        }
        s.millis = 30_000;
        let p = go(&s,&w,a.clone());
        assert_eq!(next(&p).b("endBedSupply"),Some(true),"{p}");
        for (kind, data) in [("mission_step_started",next(&p).clone()),
            ("mission_ended",Json::obj().with("next",next(&p).clone()))] {
            let mut events = EventStore::new("bed".into());
            events.push(kind,0,data);
            assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("locate"));
        }
        for guard in ["online","player","slots","bow","stock","food"] {
            let mut t=s.clone();
            match guard {
                "online" => t.integrated=false,
                "player" => t.entities.push(EntityInfo {is_player:true,..Default::default()}),
                "slots" => t.inventory[7..32].fill(Some(Item::new("stone",64))),
                "bow" => t.inventory[6]=Some(Item::new("string",6)),
                "stock" => t.inventory[7..13].fill(Some(Item::new("red_bed",1))),
                _ => t.food=12,
            }
            assert_ne!(next(&go(&t,&w,a.clone())).b("endBedSupply"),Some(true),"{guard}");
        }
    }

    #[test]
    fn bed_wool_needs_one_nearby_eligible_sheep_and_never_chases_after_a_miss() {
        let (mut s,w,a) = bed_departure();
        s.inventory[6] = None;
        s.entities.push(EntityInfo {id:72,uuid:"72".into(),kind:"minecraft:sheep".into(),
            alive:true,width:0.9,height:1.4,pos:Vec3::new(2.5,64.,0.5),..Default::default()});
        let p = go(&s,&w,a.clone());
        assert_eq!(next(&p).s("bedSheep"),Some("72"),"{p}");
        let mut events = EventStore::new("bed".into());
        events.push("mission_ended",0,Json::obj().with("next",next(&p).clone()));
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("locate"));
        for guard in ["named","distance","baby","materials"] {
            let mut t=s.clone();
            match guard {
                "named" => t.entities[0].custom_named=true,
                "distance" => t.entities[0].pos.x+=2.,
                "baby" => t.entities[0].height=0.7,
                _ => t.inventory[4]=None,
            }
            assert_eq!(next(&go(&t,&w,a.clone())).s("kind"),Some("locate"),"{guard}");
        }
    }

    struct Unavailable;
    impl BlockView for Unavailable {
        fn block(&self, _: BlockPos) -> Option<BlockInfo> {
            panic!("unexpected terrain access")
        }
    }
    #[test]
    fn eat_to_resume_regeneration_even_with_a_full_supply_reserve() {
        let mut s=snapshot(&[("melon_slice",6)]);
        s.health=8.;
        s.food=17;
        let p=go(&s,&GridWorld::flat(),args("dragon"));
        assert_eq!(next(&p).s("tool"),Some("player.eat"));
        s.food=18;
        assert_ne!(next(&go(&s,&GridWorld::flat(),args("dragon"))).s("tool"),Some("player.eat"));
    }

    #[test]
    fn desert_start_secures_one_log_before_resuming_food_search() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(2,64,0), "oak_log");
        let a = args("dragon").with("freshWorld", true).with("pinnedGather", true).with("allowBreak", true);
        let mut s = snapshot(&[]);
        s.food = 13;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"), Some("gather"));
        s.inventory[0] = Some(Item::new("oak_log",1));
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"), Some("forage"));
        s.inventory[0] = None;
        s.food = 10;
        assert_eq!(next(&go(&s,&w,a)).s("kind"), Some("forage"));
    }

    #[test]
    fn daylight_quarry_finishes_two_stone_tools_in_one_table_job() {
        let a=args("dragon").with("fastStart",true).with("surveyLakes",true).with("freshWorld",true)
            .with("creditsRun",true).with("pinnedGather",true).with("allowBreak",true).with("allowPlace",true);
        let mut s=snapshot(&[("wooden_pickaxe",1),("crafting_table",1),("spruce_planks",3),("stick",2),
            ("cobblestone",3),("spruce_log",6),("porkchop",3)]);
        s.integrated=true;
        s.day_time=Some(1520);
        s.block_reach=4.5;
        let rock=["cobblestone","cobblestone","cobblestone","stick","stick"];
        s.recipes=vec![recipe("stone_pickaxe",1,&rock,3,3),recipe("stone_axe",1,&rock,2,3),
            recipe("stick",4,&["spruce_planks";2],1,2)].into();
        let mut w=GridWorld::flat();
        let east=s.feet().offset(1,0,0);
        let west=s.feet().offset(-1,0,0);
        for foot in [east,west] {
            for y in 0..=2 {w.set(foot.offset(0,y,0),"stone");}
        }
        let pick_only=|p:&Json| {
            assert_eq!(next(p).get("arguments").and_then(|a|a.s("item")),Some("minecraft:stone_pickaxe"),"{p}");
            assert!(next(p).get("arguments").unwrap().get("items").is_none());
        };
        for case in ["insufficient","wet","sand","handles","wear","no_lake","night","remote","recent","injured"] {
            let mut t=s.clone();
            let mut map=w.clone();
            let mut args=a.clone();
            match case {
                "insufficient"=>map.set(west.up(),"air"),
                "wet"=>map.set(west.offset(0,1,1),"water"),
                "sand"=>map.set(west.up().up(),"sand"),
                "handles"=>t.inventory[2]=Some(Item::new("spruce_planks",1)),
                "wear"=>t.inventory[0].as_mut().unwrap().damage=54,
                "no_lake"=>args.set("surveyLakes",false),
                "night"=>t.day_time=Some(14000),
                "remote"=>t.integrated=false,
                "recent"=>t.damage_taken=1.,
                _=>t.health=17.,
            }
            pick_only(&go(&t,&map,args));
        }
        let mut events=EventStore::new("quarry".into());
        for p in [east.up(),east,west.up()] {
            let r=plan(&s,&w,&events,&a);
            let step=next(&r);
            assert_eq!(step.get("observedAt"),Some(&Json::from(p.arr())),"{r}");
            assert_eq!(step.b("noTerrainEdits"),Some(true));
            events.push("mission_step_started",0,step.clone());
            pick_only(&plan(&s,&w,&events,&a));
            w.set(p,"air");
            s.inventory[4].as_mut().unwrap().count+=1;
            events.push("mission_step_verified",0,step.clone());
        }
        let out=plan(&s,&w,&events,&a);
        assert_eq!(next(&out).b("pairHandles"),Some(true),"{out}");
        events.push("mission_step_started",0,next(&out).clone());
        pick_only(&plan(&s,&w,&events,&a));
        s.inventory[3].as_mut().unwrap().count+=4;
        s.inventory[2].as_mut().unwrap().count-=2;
        let out=plan(&s,&w,&events,&a);
        let step=next(&out);
        assert_eq!(step.b("stonePair"),Some(true),"{out}");
        let params=step.get("arguments").unwrap();
        assert!(workshop::CraftJob::start(&s,&w,params).is_ok());
        for list in [params.get("items"),step.get("verify")] {
            let pair=list.unwrap().as_array().unwrap();
            assert_eq!(pair.len(),2);
            assert_eq!(pair[0].s("item"),Some("minecraft:stone_pickaxe"));
            assert_eq!(pair[1].s("item"),Some("minecraft:stone_axe"));
        }
        events.push("mission_step_started",0,step.clone());
        pick_only(&plan(&s,&w,&events,&a));
    }

    #[test]
    fn late_acacia_start_batches_the_axe_first_without_sacrificing_the_pick() {
        let a = args("dragon").with("freshWorld",true).with("fastStart",true)
            .with("creditsRun",true).with("pinnedGather",true).with("allowBreak",true).with("allowPlace",true);
        let w = GridWorld::flat();
        let mut s = snapshot(&[("crafting_table",1),("acacia_planks",6),("stick",4),("rabbit_hide",1)]);
        s.integrated=true;
        s.food=15;
        s.day_time=Some(12800);
        let wood=["acacia_planks","acacia_planks","acacia_planks","stick","stick"];
        let rock=["cobblestone","cobblestone","cobblestone","stick","stick"];
        s.recipes=vec![recipe("wooden_pickaxe",1,&wood,3,3),recipe("wooden_axe",1,&wood,2,3),
            recipe("stone_pickaxe",1,&rock,3,3),recipe("stone_axe",1,&rock,2,3)].into();
        let paired = |s:&Snapshot,axe:&str,pick:&str| {
            let out=go(s,&w,a.clone());
            let step=next(&out);
            assert_eq!(step.b("duskTools"),Some(true),"{out}");
            for list in [step.get("arguments").unwrap().get("items"),step.get("verify")] {
                let items=list.unwrap().as_array().unwrap();
                assert_eq!(items.len(),2);
                assert_eq!(items[0].s("item"),Some(axe));
                assert_eq!(items[1].s("item"),Some(pick));
            }
        };
        paired(&s,"minecraft:wooden_axe","minecraft:wooden_pickaxe");
        for case in ["day","stale","handles","boards","equipped","threat","remote","recent"] {
            let mut t=s.clone();
            let mut events=EventStore::new("dusk".into());
            match case {
                "day"=>t.day_time=Some(2500),
                "stale"=>t.day_time=None,
                "handles"=>t.inventory[2]=Some(Item::new("stick",2)),
                "boards"=>t.inventory[1]=Some(Item::new("acacia_planks",5)),
                "equipped"=>t.inventory[4]=Some(Item::new("stone_axe",1)),
                "threat"=>t.entities.push(EntityInfo {kind:"zombie".into(),alive:true,hostile:true,
                    pos:Vec3::new(7.5,64.,0.5),..Default::default()}),
                "remote"=>t.integrated=false,
                _=>{ events.push("mission_step_started",0,next(&go(&s,&w,a.clone())).clone()); }
            }
            let out=plan(&t,&w,&events,&a);
            assert_ne!(next(&out).b("duskTools"),Some(true),"{case} {out}");
        }
        s.inventory[4]=Some(Item::new("wooden_pickaxe",1));
        s.inventory[5]=Some(Item::new("cobblestone",6));
        paired(&s,"minecraft:stone_axe","minecraft:stone_pickaxe");
        let mut tree=w.clone();
        tree.set(s.feet().offset(1,0,0),"acacia_log");
        s.inventory[1]=Some(Item::new("wooden_axe",1));
        s.inventory[2]=None;
        s.inventory[5]=None;
        s.recipes=vec![recipe("acacia_planks",4,&["acacia_log"],0,0)].into();
        let out=go(&s,&tree,a);
        assert_eq!(next(&out).b("optionalTimber"),Some(true),"{out}");
    }

    #[test]
    fn rabbit_desert_rearms_after_a_meal_without_opening_a_stone_mine() {
        let a = args("dragon").with("freshWorld",true).with("fastStart",true)
            .with("creditsRun",true).with("pinnedGather",true).with("allowBreak",true).with("allowPlace",true);
        let mut s = snapshot(&[("rabbit_hide",1)]);
        s.integrated = true;
        s.food = 13;
        s.block_reach = 4.5;
        s.entities.push(EntityInfo { kind:"rabbit".into(), uuid:"rabbit1".into(), alive:true,
            pos:Vec3::new(18.5,64.,0.5),width:0.4,height:0.5,..Default::default() });
        let mut w = GridWorld::flat();
        let step = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(step.s("kind"),Some("scout"),"{step}");
        assert!(step.get("lookFor").unwrap().as_array().unwrap().iter().any(|id|id.as_str()==Some("oak_log")));
        w.set(s.feet().offset(-2,0,0),"oak_log");
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"), Some("gather"));
        for case in ["urgent","injured","close","explicit","danger","permission","equipped"] {
            let mut t = s.clone();
            let mut settings = a.clone();
            match case {
                "urgent" => t.food=10,
                "injured" => t.health=12.,
                "close" => t.entities[0].pos.x=2.5,
                "explicit" => settings.set("creditsRun",false),
                "danger" => t.entities.push(EntityInfo {kind:"zombie".into(),alive:true,hostile:true,
                    pos:Vec3::new(8.5,64.,0.5),..Default::default()}),
                "permission" => settings.set("allowBreak",false),
                _ => t.inventory[1]=Some(Item::new("stone_axe",1)),
            }
            let result = go(&t,&w,settings);
            assert_eq!(next(&result).s("kind"),Some("forage"),"{case} {result}");
        }
        s.inventory[1]=Some(Item::new("oak_log",1));
        s.recipes=vec![recipe("oak_planks",4,&["oak_log"],0,0)].into();
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("craft"));
        s.inventory[1]=Some(Item::new("wooden_pickaxe",1));
        s.inventory[2]=Some(Item::new("crafting_table",1));
        s.inventory[3]=Some(Item::new("stick",2));
        let mut desert = GridWorld::flat();
        desert.ground=50;
        desert.set(s.feet().down(),"sandstone");
        assert_eq!(next(&go(&s,&desert,a.clone())).s("kind"),Some("forage"));
        desert.set(s.feet().offset(1,0,0),"stone");
        desert.set(s.feet().offset(1,-1,0),"stone");
        let nearby = go(&s,&desert,a.clone());
        assert_eq!(next(&nearby).b("noTerrainEdits"),Some(true),"{nearby}");
        s.inventory[4]=Some(Item::new("cobblestone",3));
        s.recipes=vec![recipe("stone_axe",1,&["cobblestone","cobblestone","cobblestone","stick","stick"],2,3)].into();
        let out = go(&s,&w,a);
        assert_eq!(next(&out).get("arguments").unwrap().s("item"),Some("minecraft:stone_axe"),"{out}");
    }

    #[test]
    fn gather_planner_does_not_cut_through_dungeon_floor() {
        let mut w=GridWorld::flat();
        let s=snapshot(&[("stone_pickaxe",1)]);
        for x in -6..=6 { for z in -6..=6 {
            w.set(BlockPos::new(x,66,z),"mossy_cobblestone");
        }}
        w.set(BlockPos::new(2,67,0),"oak_log");
        let plan=go(&s,&w,resource("oak_log",1).with("pinnedGather",true).with("allowBreak",true));
        assert_eq!(next(&plan).s("kind"),Some("scout"));
    }

    #[test]
    fn poplar_ridge_uses_held_bark_before_seeking_another_trunk() {
        let w = GridWorld::flat();
        let a = args("dragon").with("freshWorld",true).with("pinnedGather",true);
        let plan = go(&snapshot(&[]), &w, a.clone());
        let ids = next(&plan).get("lookFor").unwrap().as_array().unwrap();
        assert!(ids.contains(&Json::from("poplar_log")));
        assert!(!ids.contains(&Json::from("poplar_wood")));
        for item in ["poplar_log", "poplar_wood", "stripped_poplar_log", "stripped_poplar_wood"] {
            let mut s = snapshot(&[(item,1)]);
            s.recipes = vec![recipe("poplar_planks",4,&[item],0,0)].into();
            let plan = go(&s,&w,a.clone());
            assert_eq!(next(&plan).get("arguments").and_then(|a| a.s("item")),
                Some("minecraft:poplar_planks"),"{item} {plan}");
        }
    }

    #[test]
    fn dragon_bootstraps_each_species_and_replans_from_observed_stock() {
        let mut w = GridWorld::flat();
        let a = args("dragon").with("pinnedGather", true);
        let p = BlockPos::new(2, 64, 0);
        for &log in LOGS {
            w.set(p, log);
            let plan = go(&snapshot(&[]), &w, a.clone());
            assert_eq!(next(&plan).get("observedAt"), Some(&Json::from(p.arr())), "{plan}");
            assert_eq!(
                next(&plan).get("verify").unwrap().as_array().unwrap()[0].s("item"),
                Some(normalize(log).as_str())
            );
            let mut s = snapshot(&[(log, 1)]);
            let plank = planks(log);
            s.recipes = vec![recipe(&plank, 4, &[log], 0, 0)].into();
            let step = go(&s, &w, a.clone());
            assert_eq!(next(&step).get("arguments").unwrap().s("item"), Some(normalize(&plank).as_str()));
        }
        let plank = "cherry_planks";
        for (items, output, ingredients, width, height) in [
            (vec![(plank, 4)], "stick", vec![plank; 2], 1, 2),
            (vec![(plank, 6), ("stick", 4)], "crafting_table", vec![plank; 4], 2, 2),
            (
                vec![(plank, 4), ("stick", 4), ("crafting_table", 1)],
                "wooden_pickaxe",
                vec![plank, plank, plank, "stick", "stick"],
                3,
                3,
            ),
            (
                vec![("cobbled_deepslate", 3), ("stick", 2), ("crafting_table", 1)],
                "stone_pickaxe",
                vec!["cobbled_deepslate", "cobbled_deepslate", "cobbled_deepslate", "stick", "stick"],
                3,
                3,
            ),
            (
                vec![("stone_pickaxe", 1), ("bread", 4), ("raw_iron", 3), ("cobblestone", 8), ("crafting_table", 1)],
                "furnace",
                vec!["cobblestone"; 8],
                3,
                3,
            ),
            (
                vec![("stone_pickaxe", 1), ("bread", 4), ("iron_ingot", 3), ("stick", 2), ("crafting_table", 1)],
                "iron_pickaxe",
                vec!["iron_ingot", "iron_ingot", "iron_ingot", "stick", "stick"],
                3,
                3,
            ),
            (
                vec![("iron_pickaxe", 1), ("bread", 4), ("iron_ingot", 8), ("crafting_table", 1)],
                "iron_chestplate",
                vec!["iron_ingot"; 8],
                3,
                3,
            ),
        ] {
            let mut s = snapshot(&items);
            s.recipes = vec![recipe(output, 1, &ingredients, width, height)].into();
            let plan = go(&s, &w, a.clone());
            assert_eq!(next(&plan).s("tool"), Some("crafting.craft"), "{plan}");
            assert_eq!(next(&plan).get("arguments").unwrap().s("item"), Some(normalize(output).as_str()));
            assert_eq!(plan.b("complete"), Some(false));
        }
    }

    #[test]
    fn pinned_gather_skips_unsafe_neighbors_floor_and_seedlings() {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(3, 64, 0);
        let near = BlockPos::new(-1, 64, 0);
        let a = args("dragon").with("pinnedGather", true);
        let s = snapshot(&[("wooden_pickaxe", 1)]);
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        w.set(p, "stone");
        w.set(near, "stone");
        w.set(near.up(), "gravel");
        assert_eq!(next(&go(&s, &w, a.clone())).get("observedAt"), Some(&Json::from(p.arr())));
        w.set(near.up(), "air");
        w.set(near, "carrots[age=2]");
        w.set(p, "carrots[age=7]");
        let s = snapshot(&[("stone_pickaxe", 1)]);
        assert_eq!(next(&go(&s, &w, a)).get("observedAt"), Some(&Json::from(p.arr())));
    }

    #[test]
    fn food_shortage_allows_local_ore_only_while_fed() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[("stone_pickaxe", 1)]);
        let a = args("dragon").with("pinnedGather", true);
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("forage"));
        w.set(BlockPos::new(2, 64, 0), "iron_ore");
        assert_eq!(go(&s, &w, a.clone()).s("stage"), Some("iron"));
        s.food = 14;
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("forage"));
    }

    #[test]
    fn nether_recovers_with_spare_fuel_or_stem_sticks_without_an_oak_survey() {
        let mut s=snapshot(&[("chicken",3),("furnace",2),("wooden_pickaxe",1),("stick",1),
            ("white_wool",1),("diamond_pickaxe",1),("stone_axe",1)]);
        s.dimension="minecraft:the_nether".into();
        s.integrated=true;
        s.food=10;
        s.health=1.78;
        let w=GridWorld::flat();
        let a=mining("dragon").with("freshWorld",true).with("creditsRun",true);
        let result=go(&s,&w,a.clone());
        let job=next(&result).get("arguments").unwrap();
        assert_eq!(job.b("netherChicken"),Some(true),"{result}");
        assert_eq!(job.i("count"),Some(2));
        s.inventory[7]=Some(Item::new("cooked_chicken",1));
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("eat"));
        s.inventory[7]=Some(Item::new("coal",1));
        assert_eq!(next(&go(&s,&w,a.clone())).get("arguments").unwrap().s("fuel"),Some("minecraft:coal"));
        s.inventory[7]=None;
        s.inventory[2]=None;
        s.inventory[4]=None;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("return"));
        s.recipes=std::sync::Arc::new(vec![
            recipe("warped_planks",4,&["warped_stem"],0,0),
            recipe("stick",4,&["warped_planks","warped_planks"],1,2),
        ]);
        for (held,output) in [("warped_stem","minecraft:warped_planks"),("warped_planks","minecraft:stick")] {
            s.inventory[7]=Some(Item::new(held,2));
            let report=go(&s,&w,a.clone());
            assert_eq!(next(&report).s("recipe"),Some(output),"{report}");
        }
    }

    #[test]
    fn cooking_bootstraps_missing_furnace_and_rejects_nonburning_planks() {
        let mut w = GridWorld::flat();
        let a = args("dragon").with("pinnedGather", true);
        let s = snapshot(&[("stone_pickaxe", 1), ("chicken", 3)]);
        let plan = go(&s, &w, a.clone());
        assert!(next(&plan).get("lookFor").unwrap().as_array().unwrap().contains(&Json::from("stone")));
        w.set(BlockPos::new(3, 64, 0), "mangrove_log");
        let s = snapshot(&[("stone_pickaxe", 1), ("furnace", 1), ("warped_planks", 6), ("chicken", 3), ("stick", 1)]);
        let plan = go(&s, &w, a);
        assert_eq!(next(&plan).get("verify").unwrap().as_array().unwrap()[0].s("item"), Some("minecraft:mangrove_log"));
    }

    #[test]
    fn no_world_or_unsafe_never_starts_work() {
        let mut s = snapshot(&[]);
        s.in_world = false;
        assert_eq!(go(&s, &Unavailable, args("dragon")).s("stage"), Some("offline"));
        s.in_world = true;
        s.eye_in_water = true;
        s.air = 55;
        assert_eq!(go(&s, &Unavailable, args("tools")).s("stage"), Some("survive"));
        s.eye_in_water = false;
        s.screen_open = true;
        assert_eq!(go(&s, &Unavailable, args("portal")).s("stage"), Some("busy"));
        s.dead = true;
        assert_eq!(go(&s, &Unavailable, args("eyes")).s("stage"), Some("recover"));
    }
    #[test]
    fn malformed_input_never_falls_back_to_dragon() {
        let s = snapshot(&[]);
        for a in [
            args("bad"),
            args("resource"),
            resource("other:iron", 1),
            resource("stone", 0),
            args("eyes").with("eyeReserve", -1),
            args("tools").with("count", 1.5),
            Json::obj().with("goal", true),
        ] {
            assert_eq!(go(&s, &Unavailable, a).s("error"), Some("invalid_arguments"))
        }
    }
    #[test]
    fn gathering_requires_pickup_not_a_change_in_the_world() {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(3, 64, 0);
        w.set(p, "minecraft:birch_log[axis=y]");
        let a = resource("log", 2);
        let s = snapshot(&[("spruce_log", 1)]);
        let result = go(&s, &w, a.clone());
        assert_eq!(next(&result).s("tool"), Some("baritone.mine"), "{result}");
        assert_eq!(next(&result).get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(next(&result).get("verify").unwrap().as_array().unwrap()[0].s("item"), Some("minecraft:birch_log"));
        w.set(p, "air");
        assert_eq!(go(&s, &w, a.clone()).b("complete"), Some(false));
        let acquired = go(&snapshot(&[("spruce_log", 1), ("birch_log", 1)]), &Unavailable, a);
        assert_eq!(acquired.i("held"), Some(2));
        assert_eq!(acquired.b("complete"), Some(true));
    }
    #[test]
    fn floor_lava_falling_blocks_and_unloaded_edges_are_excluded() {
        let s = snapshot(&[("iron_pickaxe", 1)]);
        let mut w = GridWorld::flat();
        assert_eq!(next(&go(&s, &w, resource("cobblestone", 1))).s("kind"), Some("scout"));
        let p = BlockPos::new(3, 64, 0);
        w.set(p, "iron_ore");
        assert_eq!(next(&go(&s, &w, args("iron"))).s("tool"), Some("baritone.mine"));
        for obstacle in ["lava", "gravel"] {
            w.set(p.up(), obstacle);
            assert_eq!(next(&go(&s, &w, args("iron"))).s("tool"), None);
        }
        w.set(p.up(), "air");
        w.limit = 3;
        assert_eq!(next(&go(&s, &w, args("iron"))).s("kind"), Some("scout"));
    }
    #[test]
    fn actual_recipe_book_controls_batch_size_and_ingredient_variants() {
        let mut s = snapshot(&[("oak_log", 1), ("spruce_log", 1)]);
        let a = resource("planks", 3);
        assert_eq!(next(&go(&s, &Unavailable, a.clone())).s("kind"), Some("recipe_unavailable"));
        s.recipes = vec![recipe("spruce_planks", 4, &["spruce_log"], 1, 1)].into();
        let plan = go(&s, &Unavailable, a);
        assert_eq!(next(&plan).s("tool"), Some("crafting.craft"));
        let craft = next(&plan).get("arguments").unwrap();
        assert_eq!(craft.s("item"), Some("minecraft:spruce_planks"));
        assert_eq!(craft.i("count"), Some(4));
        assert_eq!(next(&go(&s, &GridWorld::flat(), args("tools"))).s("tool"), Some("crafting.craft"));
    }
    #[test]
    fn impossible_table_recipe_has_a_finite_stop() {
        let mut s = snapshot(&[("oak_planks", 9)]);
        s.recipes = vec![recipe("crafting_table", 1, &["oak_planks"; 9], 3, 3)].into();
        let plan = go(&s, &GridWorld::flat(), resource("crafting_table", 1));
        assert_eq!(next(&plan).s("kind"), Some("recipe_cycle"));
    }
    #[test]
    fn departure_reserves_iron_fuel_and_verifies_cooked_meals_without_gathering() {
        let w = GridWorld::flat();
        let mut s = snapshot(&[("stone_pickaxe", 1), ("beef", 3), ("coal", 2), ("furnace", 1), ("stick", 2)]);
        let a = mining("dragon").with("freshWorld", true);
        let proposed = go(&s, &w, a.clone());
        let meal = next(&proposed);
        assert_eq!(meal.b("departureSupply"), Some(true), "{proposed}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("fuel"), Some("minecraft:coal"));
        assert_eq!(job.i("count"), Some(2));
        assert_eq!(job.s("output"), Some("minecraft:cooked_beef"));
        assert_eq!(meal.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2));
        let mut events = EventStore::new("qa".into());
        events.push("mission_ended", 0, Json::obj().with("next", meal.clone()));
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
        for (slot, item) in [(2, ("coal", 1)), (3, ("dirt", 1)), (5, ("cooked_beef", 2)),
                             (5, ("raw_iron", 1)), (5, ("cooked_chicken", 3))] {
            let mut other = s.clone();
            other.inventory[slot] = Some(Item::new(item.0, item.1));
            assert_ne!(next(&go(&other, &w, a.clone())).b("departureSupply"), Some(true), "{item:?}");
        }
        s.food = 16;
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("player.eat"));
        s.food = 20;
        for i in 5..36 { s.inventory[i] = Some(Item::new("dirt", 64)); }
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("scout"));
    }

    #[test]
    fn departure_skips_short_iron_searches_and_budgets_the_deeper_diamond_route() {
        let mut w = GridWorld::flat();
        w.ground = 24;
        let mut s = snapshot(&[("iron_pickaxe", 1), ("bread", 2), ("coal", 2),
            ("furnace", 1), ("chicken", 3), ("stick", 2)]);
        s.pos.y = 24.;
        let mut survey = Survey::new(&s, &w);
        survey.can_cast = true;
        let scout = |id: &str| Json::obj().with("kind", "scout").with("lookFor", vec![id]);
        assert!(survey.departure(&scout("iron_ore")).is_none());
        let meal = survey.departure(&scout("diamond_ore")).unwrap();
        let args = meal.get("arguments").unwrap();
        assert_eq!(args.s("output"), Some("minecraft:cooked_chicken"));
        assert_eq!(args.i("count"), Some(1));
        survey.can_cast = false;
        assert!(survey.departure(&scout("diamond_ore")).is_none());
    }

    #[test]
    fn departure_budgets_timber_for_return_repairs_only_on_long_surveys() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(2, 64, 0), "oak_log");
        let mut s = snapshot(&[("stone_pickaxe", 1), ("bread", 4), ("crafting_table", 1),
            ("shield", 1), ("oak_log", 1), ("coal", 1), ("stick", 2)]);
        let a = mining("dragon").with("freshWorld", true);
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        s.inventory[6] = None;
        // At 48 levels above the iron band, the current pick cannot cover
        // the full three-cut descent plus repairs. A second pick can.
        let result = go(&s, &w, a.clone());
        assert_eq!(next(&result).s("kind"), Some("gather"), "{result}");
        assert_eq!(next(&result).b("departureSupply"), Some(true));
        s.inventory[6] = Some(Item::new("stone_pickaxe", 1));
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        s.inventory[6] = None;
        w.set(BlockPos::new(-2,64,0), "iron_ore");
        let local = go(&s, &w, a);
        assert_eq!(next(&local).get("observedAt"), Some(&Json::from([-2,64,0])));
        let mut hint = Json::obj().with("kind", "scout").with("lookFor", vec!["iron_ore"]);
        assert!(Survey::new(&s, &w).departure(&hint.clone().with("seekLake", true)).is_none());
        hint.set("nearbyMatches", 1);
        assert!(Survey::new(&s, &w).departure(&hint).is_none());
    }

    #[test]
    fn injured_desert_start_bakes_before_scouting_for_first_stone() {
        let mut s = snapshot(&[("wooden_pickaxe", 1), ("crafting_table", 1), ("wheat", 4)]);
        s.health = 4.5;
        s.food = 16;
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld", true);
        let plan = |s: &Snapshot| go(s, &w, a.clone());
        assert_ne!(next(&plan(&s)).s("kind"), Some("craft"));
        s.recipes = vec![recipe("bread", 1, &["wheat"; 3], 3, 1)].into();
        assert_eq!(next(&plan(&s)).get("arguments").unwrap().s("item"), Some("minecraft:bread"));
        s.food = 18;
        assert_ne!(next(&plan(&s)).s("kind"), Some("craft"));
        s.food = 16;
        s.inventory[1] = None;
        assert_ne!(next(&plan(&s)).s("kind"), Some("craft"));
    }

    #[test]
    fn fresh_ore_scout_prepares_one_batch_only_for_a_worn_last_pick() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("bread", 4), ("oak_planks", 2)]);
        s.recipes = vec![recipe("stick", 4, &["oak_planks"; 2], 1, 2)].into();
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld", true);
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        let pick = s.inventory[0].as_mut().unwrap();
        pick.damage = pick.max_damage - 27;
        assert_eq!(next(&go(&s, &w, mining("dragon"))).s("kind"), Some("scout"));
        let plan = go(&s, &w, a.clone());
        let craft = next(&plan).get("arguments").unwrap();
        assert_eq!(craft.s("item"), Some("minecraft:stick"));
        assert_eq!(craft.i("count"), Some(4));
        s.inventory[3] = Some(Item::new("stone_pickaxe", 1));
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        s.inventory[3] = Some(Item::new("stick", 4));
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        s.inventory[2] = None;
        s.inventory[3] = None;
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("scout"));
    }

    #[test]
    fn diamond_handles_require_a_diamond_capable_pick_and_never_delay_lake_scouts() {
        let mut s = snapshot(&[("iron_pickaxe", 1), ("bread", 4), ("oak_planks", 2), ("stone_pickaxe", 1)]);
        let pick = s.inventory[0].as_mut().unwrap();
        pick.damage = pick.max_damage - 16;
        s.recipes = vec![recipe("stick", 4, &["oak_planks"; 2], 1, 2)].into();
        let w = GridWorld::flat();
        let mut survey = Survey::new(&s, &w);
        for (id, expected) in [("water", false), ("lava", false), ("iron_ore", false), ("diamond_ore", true)] {
            let mut step = Json::obj().with("kind", "scout").with("lookFor", vec![id]);
            survey.reserve_handles(&mut step);
            assert_eq!(step.b("handleReserve") == Some(true), expected, "{id}");
        }
    }

    #[test]
    fn iron_batch_preserves_handles_when_an_alternative_covers_it() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("bread", 4), ("stick", 2), ("raw_iron", 1),
            ("furnace", 1), ("coal", 1)]);
        let w = GridWorld::flat();
        let fuel = |s: &Snapshot, a| {
            let plan = go(s, &w, a);
            next(&plan).get("arguments").unwrap().s("fuel").unwrap().to_string()
        };
        let a = mining("dragon").with("freshWorld", true);
        assert_eq!(fuel(&s, mining("dragon")), "minecraft:stick");
        assert_eq!(fuel(&s, a.clone()), "minecraft:coal");
        s.inventory[5] = None;
        assert_eq!(fuel(&s, a), "minecraft:stick");
    }

    #[test]
    fn worn_tool_never_meets_the_next_milestone() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("oak_log", 1)]);
        s.inventory[0].as_mut().unwrap().damage = 130;
        for a in [args("tools"), args("iron")] {
            let result = go(&s, &GridWorld::flat(), a);
            assert_eq!(result.b("complete"), Some(false), "{result}");
            assert_ne!(next(&result).s("kind"), Some("done"));
        }
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        assert_eq!(go(&s, &Unavailable, args("tools")).b("complete"), Some(true));
    }
    #[test]
    fn mixed_ridge_planks_pay_for_four_ingots_without_spending_handles() {
        let mut s = snapshot(&[("raw_iron", 5), ("furnace", 1), ("poplar_planks", 2),
            ("spruce_planks", 1), ("stick", 2)]);
        let a = args("iron").with("count", 5);
        let plan = go(&s, &Unavailable, a.clone());
        let job = next(&plan).get("arguments").unwrap();
        assert_eq!(job.i("count"), Some(4), "{plan}");
        assert!(job.get("fuel").is_none());
        assert_eq!(job.b("privateFurnace"), Some(true));
        assert_eq!(job.b("cleanupAfter"), Some(true));
        assert_eq!(next(&plan).get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(4));
        s.inventory[3] = None;
        let single = go(&s, &Unavailable, a);
        let job = next(&single).get("arguments").unwrap();
        assert_eq!(job.s("fuel"), Some("minecraft:poplar_planks"));
        assert_eq!(job.i("count"), Some(3));
    }

    #[test]
    fn enough_fuel_for_one_ingot_is_not_enough_for_three() {
        let s = snapshot(&[("raw_iron", 4), ("furnace", 1), ("spruce_planks", 1)]);
        let answer = go(&s, &Unavailable, args("iron"));
        assert_eq!(next(&answer).s("tool"), Some("furnace.smelt"));
        let a = next(&answer).get("arguments").unwrap();
        assert_eq!(a.i("count"), Some(1));
        assert_eq!(a.b("privateFurnace"), Some(true));
        assert_eq!(a.b("cleanupAfter"), Some(true));
        assert_eq!(go(&snapshot(&[("iron_ingot", 3)]), &Unavailable, args("iron")).b("complete"), Some(true));
    }
    #[test]
    fn full_pack_blocks_new_mining_and_preserves_stacks() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(2, 64, 0), "spruce_log");
        let mut s = snapshot(&[("dirt", 64); 36]);
        assert_eq!(next(&go(&s, &w, resource("log", 2))).s("kind"), Some("make_room"));
        s.inventory[35] = Some(Item::new("spruce_log", 1));
        assert_eq!(next(&go(&s, &w, resource("log", 2))).s("tool"), Some("baritone.mine"));
    }
    #[test]
    fn meal_capacity_requires_a_single_complete_private_load() {
        let mut s = snapshot(&[("porkchop", 2), ("stick", 4), ("furnace", 1)]);
        s.integrated = true;
        s.on_ground = true;
        s.inventory[3..36].fill(Some(Item::new("stone_pickaxe", 1)));
        let job = Json::obj().with("input", "minecraft:porkchop").with("count", 2)
            .with("output", "minecraft:cooked_porkchop").with("fuel", "minecraft:stick")
            .with("privateFurnace", true).with("cleanupAfter", true);
        let allows = |snap: &Snapshot, a: Json| meal_replaces_input(snap,
            &Json::obj().with("tool", "furnace.smelt").with("arguments", a));
        assert!(allows(&s, job.clone()));
        assert!(!allows(&s, job.clone().with("count", 1)));
        assert!(!allows(&s, job.clone().with("ironAfterMeal", 1)));
        assert!(!allows(&s, job.clone().with("privateFurnace", false)));
        assert!(!allows(&s, job.clone().with("cleanupAfter", false)));
        for slot in 0..=2 {
            let mut changed = s.clone();
            changed.inventory[slot].as_mut().unwrap().plain_stack = false;
            assert!(!allows(&changed, job.clone()));
            changed = s.clone();
            changed.inventory[3] = changed.inventory[slot].clone();
            assert!(!allows(&changed, job.clone()));
        }
        s.inventory[1].as_mut().unwrap().count = 3;
        assert!(!allows(&s, job));
    }

    #[test]
    fn food_requires_a_real_reserve_and_hunger_recovery() {
        let mut s = snapshot(&[("bread", 4)]);
        assert_eq!(go(&s, &Unavailable, args("food")).b("complete"), Some(true));
        s.food = 11;
        assert_eq!(next(&go(&s, &Unavailable, args("food"))).s("tool"), Some("player.eat"));
        s.inventory[1] = Some(Item::new("chicken", 2));
        assert_eq!(next(&go(&s, &Unavailable, args("food"))).s("tool"), Some("player.eat"));
        let s = snapshot(&[("chicken", 10), ("furnace", 1), ("coal", 1)]);
        let plan = go(&s, &Unavailable, args("food"));
        assert_eq!(plan.b("complete"), Some(false));
        assert_eq!(next(&plan).get("arguments").unwrap().s("output"), Some("minecraft:cooked_chicken"));
    }
    #[test]
    fn prefer_ripe_reachable_crops_avoid_walled_off_and_immature_sources() {
        let mut w = GridWorld::flat();
        let s = snapshot(&[]);
        let p = BlockPos::new(3, 64, 0);
        w.set(p, "minecraft:carrots[age=3]");
        assert_eq!(next(&go(&s, &w, args("food"))).s("kind"), Some("forage"));
        w.set(p, "minecraft:carrots[age=7]");
        let plan = go(&s, &w, args("food"));
        assert_eq!(next(&plan).s("tool"), Some("baritone.mine"), "{plan}");
        assert_eq!(next(&plan).b("replant"), Some(true));
        for y in 0..4 {
            for z in -1..=1 {
                for x in -1..=1 {
                    if x != 0 || z != 0 || y > 0 {
                        w.set(p.offset(x, y, z), "bedrock");
                    }
                }
            }
        }
        w.set(BlockPos::new(-3, 64, 0), "melon");
        let plan = go(&s, &w, args("food"));
        assert_eq!(
            next(&plan).get("verify").unwrap().as_array().unwrap()[0].s("item"),
            Some("minecraft:melon_slice"),
            "{plan}"
        );
    }
    #[test]
    fn ripe_plant_behind_seedlings_does_not_start_a_nearest_block_mine() {
        let s = snapshot(&[]);
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(2, 64, 0), "carrots[age=2]");
        w.set(BlockPos::new(4, 64, 0), "carrots[age=7]");
        let result = go(&s, &w, args("food"));
        assert_eq!(next(&result).s("kind"), Some("harvest"));
        assert_eq!(next(&result).s("tool"), None);
        assert_eq!(next(&result).get("observedAt"), Some(&Json::from([4, 64, 0])));
    }
    fn mining(goal: &str) -> Json {
        args(goal).with("pinnedGather", true).with("allowBreak", true)
    }

    #[test]
    fn compact_stock_can_survey_without_local_scaffolding_but_keeps_fallbacks() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("bucket", 1), ("water_bucket", 1),
            ("dirt", 2), ("cobblestone", 12), ("flint_and_steel", 1)]);
        s.integrated = true;
        let mut w = GridWorld::flat();
        w.ground = 48;
        w.set(s.feet().down(), "grass_block");
        let check = |s: &Snapshot, w: &GridWorld, enabled: bool| {
            let mut survey = Survey::new(s, w);
            survey.pinned = true;
            survey.dig = true;
            survey.speedcast = true;
            survey.can_cast = true;
            survey.survey_lakes = enabled;
            survey.direct_frame()
        };
        assert_eq!(check(&s, &w, true).unwrap().b("seekLake"), Some(true));
        assert!(check(&s, &w, false).is_none());
        s.inventory[4].as_mut().unwrap().count = 11;
        assert!(check(&s, &w, true).is_none());
        s.inventory[4].as_mut().unwrap().count = 12;
        w.set(s.feet().offset(4, -1, 0), "lava");
        assert!(check(&s, &w, true).is_none());
        w.set(s.feet().offset(4, -1, 0), "air");
        w.set(s.feet().offset(1, 0, 0), "stone");
        w.set(s.feet().offset(1, -1, 0), "dirt");
        assert_eq!(check(&s, &w, true).unwrap().s("tool"), Some("baritone.mine"));
    }

    #[test]
    fn a_funded_compact_food_trip_skips_quarrying_until_a_rim_is_checked() {
        let mut s = snapshot(&[("iron_pickaxe",1),("bucket",1),("water_bucket",1),
            ("cobblestone",12),("dirt",2),("flint_and_steel",1),("shield",1),
            ("bread",3),("stone_axe",1),("iron_chestplate",1),("crafting_table",1)]);
        s.integrated = true;
        let mut w = GridWorld::flat();
        w.set(s.feet().offset(1,0,0), "stone");
        let check = |s: &Snapshot, w: &GridWorld, credits: bool| {
            let mut survey = Survey::new(s,w);
            survey.pinned=true;
            survey.dig=true;
            survey.speedcast=true;
            survey.can_cast=true;
            survey.survey_lakes=true;
            survey.fast_start=true;
            survey.fast_credits=credits;
            survey.direct_frame().unwrap()
        };
        let trip = check(&s,&w,true);
        assert_eq!(trip.b("seekLake"),Some(true),"{trip}");
        assert_eq!(trip.get("lookFor"),Some(&Json::from(vec!["lava"])));
        assert_eq!(check(&s,&w,false).s("tool"),Some("baritone.mine"));
        for fault in ["short","hurt","food","shield","wear","pool"] {
            let mut test = s.clone();
            let mut local = w.clone();
            match fault {
                "short" => test.inventory[3].as_mut().unwrap().count = 11,
                "hurt" => test.hurt_time = 10,
                "food" => test.inventory[7] = None,
                "shield" => test.inventory[6] = None,
                "wear" => {
                    test.inventory[4] = None;
                    test.inventory[3].as_mut().unwrap().count = 14;
                    test.inventory[11] = Some(Item::new("iron_pickaxe",1));
                    let pick = test.inventory[11].as_mut().unwrap();
                    pick.damage = pick.max_damage-1;
                }
                _ => local.set(s.feet().offset(-4,-1,0),"lava"),
            }
            let step = check(&test,&local,true);
            assert_eq!(step.s("tool"),Some("baritone.mine"),"{fault}: {step}");
        }
    }

    #[test]
    fn compact_survey_seeks_water_first_on_soil_and_switches_after_real_fill() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("bucket", 2), ("cobblestone", 14), ("flint_and_steel", 1)]);
        s.integrated = true;
        let mut w = GridWorld::flat();
        w.ground = 48;
        for x in -2..=20 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "dirt");
            }
        }
        for x in 18..=20 {
            for z in -1..=1 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        let check = |s: &Snapshot| {
            let mut survey = Survey::new(s, &w);
            survey.pinned = true;
            survey.dig = true;
            survey.speedcast = true;
            survey.can_cast = true;
            survey.survey_lakes = true;
            survey.direct_frame()
        };
        // The two stacked empties split into separate slots on the first fill.
        for slot in 4..34 {
            s.inventory[slot] = Some(Item::new("stick", 1));
        }
        assert!(check(&s).is_none(), "two free slots cannot cover both fill and cast");
        s.inventory[33] = None;
        let water = check(&s).unwrap();
        assert_eq!(water.b("seekLake"), Some(true));
        assert_eq!(water.get("lookFor"), Some(&Json::from(vec!["water"])));
        s.pos = BlockPos::new(16, 64, 0).bottom_center();
        assert_eq!(check(&s).unwrap().s("operation"), Some("fill_bucket"));
        s.inventory[1] = Some(Item::new("bucket", 1));
        s.inventory[33] = Some(Item::new("water_bucket", 1));
        let lava = check(&s).unwrap();
        assert_eq!(lava.b("seekLake"), Some(true));
        assert_eq!(lava.get("lookFor"), Some(&Json::from(vec!["lava"])));
        s.inventory[34] = Some(Item::new("stick", 1));
        assert!(check(&s).is_none(), "one free slot cannot cover the cast");
    }

    #[test]
    fn direct_frame_requires_edit_permission_and_preserves_the_conventional_route() {
        let mut w = GridWorld::flat();
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let mut s = snapshot(&[("iron_pickaxe",1),("water_bucket",1),("bucket",1),
            ("flint_and_steel",1),("cobblestone",40),("crafting_table",1),("stick",2)]);
        let kind = |s:&Snapshot, a:Json| next(&go(s,&w,a)).s("kind").unwrap().to_string();
        assert_eq!(kind(&s,mining("portal")), "speedcast");
        let mut charges = s.clone();
        charges.inventory[3] = Some(Item::new("fire_charge", 1));
        assert_ne!(kind(&charges,mining("portal")), "speedcast");
        charges.inventory[3] = Some(Item::new("fire_charge", 2));
        assert_eq!(kind(&charges,mining("portal")), "speedcast");
        for flag in ["speedcast","allowPlace","allowBreak","pinnedGather"] {
            assert_ne!(kind(&s,mining("portal").with(flag,false)), "speedcast", "{flag}");
        }
        s.recipes = vec![recipe("bucket",1,&["iron_ingot","iron_ingot","iron_ingot"],3,2)].into();
        s.inventory[7] = Some(Item::new("iron_ingot",6));
        let plan = go(&s,&w,mining("portal"));
        assert_eq!(next(&plan).get("arguments").unwrap().s("item"),Some("minecraft:bucket"));
        s.inventory[2] = Some(Item::new("bucket",3));
        assert_eq!(kind(&s,mining("portal")), "speedcast");
        s.inventory[7] = Some(Item::new("obsidian",10));
        assert_eq!(kind(&s,mining("portal")), "build_portal");
    }

    #[test]
    fn rejected_lake_stance_keeps_the_survey_across_stairs_until_budget_or_cast() {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("stone_axe", 1), ("iron_chestplate", 1), ("shield", 1),
            ("cooked_mutton", 2), ("water_bucket", 1), ("bucket", 1), ("flint_and_steel", 1),
            ("cobblestone", 64), ("crafting_table", 1), ("furnace", 1), ("oak_log", 4),
        ]);
        s.integrated = true;
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("creditsRun", true).with("surveyLakes", true).with("allowPlace", true);
        let mut w = GridWorld::flat();
        let lip = s.pos;
        let step = s.feet().offset(-1, -1, 0);
        w.set(step, "air");
        // Enough level sources, but no usable face for a bucket from the lip.
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "lava");
                w.set(BlockPos::new(x, 64, z), "bedrock");
            }
        }
        for pos in [Vec3::new(-0.5, 63., 0.5), lip] {
            s.pos = pos;
            let plan = go(&s, &w, args.clone());
            assert_eq!(next(&plan).b("seekLake"), Some(true), "{plan}");
            assert_eq!(next(&plan).get("lookFor"), Some(&Json::from(vec!["lava"])));
        }
        let spent = go(&s, &w, args.clone().with("surveyLakes", false));
        assert_eq!(spent.s("stage"), Some("iron"), "{spent}");
        w.set(step, "stone");
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 64, z), "air");
            }
        }
        let open = go(&s, &w, args);
        assert_eq!(next(&open).s("kind"), Some("speedcast"), "{open}");
    }

    #[test]
    fn spent_survey_uses_a_verified_bank_then_enters_without_an_iron_upgrade() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("stone_axe", 1), ("iron_chestplate", 1), ("shield", 1),
            ("bread", 4), ("water_bucket", 1), ("bucket", 1), ("flint_and_steel", 1),
            ("cobblestone", 40), ("crafting_table", 1), ("stick", 2),
        ]);
        s.integrated = true;
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("creditsRun", true).with("surveyLakes", false).with("allowPlace", true);
        let kind = |s: &Snapshot, w: &GridWorld, a: Json| {
            let p = go(s, w, a);
            assert_ne!(next(&p).b("seekLake"), Some(true), "{p}");
            next(&p).s("kind").unwrap().to_string()
        };
        w.set(BlockPos::new(2, 63, 0), "lava");
        assert_ne!(kind(&s, &w, args.clone()), "speedcast");
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        assert_eq!(kind(&s, &w, args.clone()), "speedcast");
        for flag in ["speedcast", "allowPlace", "allowBreak", "fastStart", "pinnedGather"] {
            assert_ne!(kind(&s, &w, args.clone().with(flag, false)), "speedcast", "{flag}");
        }
        for slot in [1, 2, 3, 4, 5, 6, 7, 8] {
            let mut missing = s.clone();
            missing.inventory[slot] = None;
            assert_ne!(kind(&missing, &w, args.clone()), "speedcast", "slot {slot}");
        }
        s.inventory[7] = None;
        s.inventory[8] = None;
        w.set(BlockPos::new(1, 64, 0), "nether_portal");
        assert_eq!(kind(&s, &w, args), "enter_portal");
    }

    #[test]
    fn local_cast_with_diamond_pick_and_partial_stock_rechecks_real_water_and_frame() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[
            ("diamond_pickaxe", 1), ("stone_axe", 1), ("iron_chestplate", 1), ("shield", 1),
            ("bread", 4), ("bucket", 2), ("obsidian", 2), ("flint_and_steel", 1),
            ("cobblestone", 40), ("crafting_table", 1), ("stick", 2),
        ]);
        s.integrated = true;
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("creditsRun", true).with("surveyLakes", false).with("allowPlace", true);
        let spring = s.feet().offset(0, -1, 3);
        w.set(spring, "water");
        w.set(s.feet().offset(0, -1, -4), "obsidian");
        assert_ne!(next(&go(&s, &w, args.clone())).s("operation"), Some("fill_bucket"));
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        let fill = go(&s, &w, args.clone());
        assert_eq!(next(&fill).s("operation"), Some("fill_bucket"), "{fill}");
        s.inventory[5] = Some(Item::new("bucket", 1));
        assert_ne!(next(&go(&s, &w, args.clone())).s("operation"), Some("fill_bucket"));
        w.set(spring, "air");
        s.inventory[11] = Some(Item::new("water_bucket", 1));
        for survey in [true, false] {
            let cast = go(&s, &w, args.clone().with("surveyLakes", survey));
            assert_eq!(next(&cast).s("kind"), Some("speedcast"), "{cast}");
        }
        let bottom = s.feet().offset(0, 0, 12);
        for x in [0, 1] {
            for y in [0, 4] { w.set(bottom.offset(x, y, 0), "obsidian"); }
        }
        for x in [-1, 2] {
            for y in 1..=3 { w.set(bottom.offset(x, y, 0), "obsidian"); }
        }
        let repair = go(&s, &w, args.with("portalFoot", bottom.arr()));
        assert_eq!(next(&repair).s("kind"), Some("build_portal"), "{repair}");
    }

    #[test]
    fn local_launch_does_not_probe_banks_outside_the_dry_survey() {
        let mut s = snapshot(&[
            ("diamond_pickaxe", 1), ("stone_axe", 1), ("iron_chestplate", 1), ("shield", 1),
            ("bread", 4), ("bucket", 2), ("flint_and_steel", 1), ("cobblestone", 40),
        ]);
        s.integrated = true;
        // A cached dry survey must need zero additional terrain reads,
        // even with every tool required for a cast in hand.
        for held in [None, Some(Item::new("water_bucket", 1))] {
            s.inventory[8] = held;
            let mut survey = Survey::new(&s, &Unavailable);
            survey.surveyed = true;
            survey.pinned = true;
            survey.dig = true;
            survey.fast_start = true;
            survey.speedcast = true;
            assert!(survey.local_launch().is_none());
        }
    }

    fn lake_runner() -> Snapshot {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("iron_pickaxe", 1), ("bread", 4), ("iron_chestplate", 1),
            ("iron_leggings", 1), ("iron_helmet", 1), ("iron_boots", 1), ("shield", 1),
            ("iron_sword", 1), ("cobblestone", 40), ("crafting_table", 1), ("stick", 2),
        ]);
        let pick = s.inventory[1].as_mut().unwrap();
        pick.damage = pick.max_damage - 3;
        s
    }

    #[test]
    fn mine_exit_upgrades_raw_beef_then_yields_to_travel_after_success_or_refusal() {
        let mut s = lake_runner();
        s.inventory[2] = Some(Item::new("beef", 3));
        s.inventory[12] = Some(Item::new("bucket", 2));
        s.inventory[13] = Some(Item::new("flint_and_steel", 1));
        s.inventory[14] = Some(Item::new("furnace", 1));
        s.inventory[15] = Some(Item::new("coal", 1));
        let w = GridWorld::flat();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true);
        let plan1 = go(&s, &w, a.clone());
        let meal = next(&plan1);
        assert_eq!(meal.b("portalMeal"), Some(true), "{plan1}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("fuel"), Some("minecraft:coal"));
        assert_eq!(job.s("output"), Some("minecraft:cooked_beef"));
        assert_eq!(job.i("count"), Some(2));
        assert_eq!(meal.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2));
        let mut events = EventStore::new("qa".into());
        events.push("mission_ended", 0, Json::obj().with("next", meal.clone()));
        assert_eq!(next(&plan(&s, &w, &events, &a)).b("seekLake"), Some(true));
        for (slot, id, n) in [(14, "dirt", 1), (15, "stick", 5), (16, "raw_iron", 1),
                              (16, "cooked_beef", 2)] {
            let mut no_meal = s.clone();
            no_meal.inventory[slot] = Some(Item::new(id, n));
            assert_eq!(next(&go(&no_meal, &w, a.clone())).b("seekLake"), Some(true), "{id}");
        }
        s.inventory[2] = Some(Item::new("beef", 2));
        s.inventory[16] = Some(Item::new("cooked_beef", 1));
        let top_up = go(&s, &w, a);
        assert_eq!(next(&top_up).get("arguments").unwrap().i("count"), Some(1));
        assert_eq!(next(&top_up).get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2));
    }

    #[test]
    fn quiet_bank_cooks_the_full_mutton_reserve_before_the_last_travel_meal_is_spent() {
        // Series 21 had two mutton and twelve litter, but the survey
        // ignored the fuel until a later, interrupted emergency cook.
        let mut s = lake_runner();
        s.inventory[1] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[2] = Some(Item::new("cooked_beef", 1));
        for (i, (id,n)) in [("bucket",1),("water_bucket",1),("flint_and_steel",1),
            ("furnace",1),("mutton",2),("leaf_litter",12),("birch_log",2)].into_iter().enumerate(){
            s.inventory[12+i]=Some(Item::new(id,n));
        }
        let w=GridWorld::flat();
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("allowPlace",true);
        let proposed=go(&s,&w,a.clone());
        let meal=next(&proposed);
        assert_eq!(meal.b("portalMeal"),Some(true),"{proposed}");
        let job=meal.get("arguments").unwrap();
        assert_eq!(job.s("fuel"),Some("minecraft:leaf_litter"));
        assert_eq!(job.s("output"),Some("minecraft:cooked_mutton"));
        assert_eq!(job.i("count"),Some(2));
        assert_eq!(job.b("cleanupAfter"),Some(true));
        assert_eq!(meal.get("verify").unwrap().as_array().unwrap()[0].i("count"),Some(2));
        for (idx,id,n) in [(17,"leaf_litter",3),(16,"mutton",1),(19,"raw_iron",1)] {
            let mut other=s.clone();
            other.inventory[idx]=Some(Item::new(id,n));
            assert_ne!(next(&go(&other,&w,a.clone())).b("portalMeal"),Some(true),"{id}");
        }
        s.inventory[17]=Some(Item::new("leaf_litter",4));
        assert_eq!(next(&go(&s,&w,a.clone())).b("portalMeal"),Some(true));
        s.hurt_time=3;
        assert_ne!(next(&go(&s,&w,a)).b("portalMeal"),Some(true));
    }

    fn pork_bank() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("stone_axe", 1), ("iron_chestplate", 1), ("shield", 1),
            ("bucket", 2), ("iron_ingot", 1), ("crafting_table", 1), ("furnace", 1),
            ("cobblestone", 64), ("porkchop", 3), ("acacia_planks", 2),
        ]);
        s.food = 19;
        s.recipes = vec![
            recipe("flint_and_steel", 1, &["iron_ingot", "flint"], 0, 0),
            recipe("acacia_planks", 4, &["acacia_log"], 1, 1),
        ].into();
        let a = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("surveyLakes", true).with("allowPlace", true);
        (s, GridWorld::flat(), a)
    }

    #[test]
    fn mine_exit_prepares_pork_without_spending_the_last_two_boards() {
        let (mut s, mut w, a) = pork_bank();
        let mut history = EventStore::new("bank".into());
        let scout = go(&s, &w, a.clone());
        assert_eq!(next(&scout).get("lookFor"), Some(&Json::from(vec!["gravel"])), "{scout}");
        let p = s.feet().offset(1, 2, 0);
        w.set(p, "acacia_log");
        let timber = next(&plan(&s, &w, &history, &a)).clone();
        assert_eq!(timber.b("bankMealLog"), Some(true), "{timber}");
        assert_eq!(timber.b("noTerrainEdits"), Some(true));
        assert_eq!(timber.get("observedAt"), Some(&Json::from(p.arr())));
        history.push("mission_step_started", 0, timber);
        assert_eq!(next(&plan(&s, &w, &history, &a)).b("seekLake"), Some(true));
        w.set(p, "air");
        s.inventory[11] = Some(Item::new("acacia_log", 1));
        let boards = next(&plan(&s, &w, &history, &a)).clone();
        assert_eq!(boards.b("bankMealBoards"), Some(true), "{boards}");
        history.push("mission_step_started", 0, boards);
        assert_eq!(next(&plan(&s, &w, &history, &a)).b("seekLake"), Some(true));
        s.inventory[11] = None;
        s.inventory[10] = Some(Item::new("acacia_planks", 6));
        let meal = next(&plan(&s, &w, &history, &a)).clone();
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("output"), Some("minecraft:cooked_porkchop"));
        assert_eq!(job.s("fuel"), Some("minecraft:acacia_planks"));
        assert_eq!(job.i("count"), Some(2));
        s.inventory[9] = Some(Item::new("porkchop", 1));
        s.inventory[10] = Some(Item::new("acacia_planks", 4));
        s.inventory[11] = Some(Item::new("cooked_porkchop", 2));
        assert_eq!(next(&go(&s, &w, a.clone())).b("seekLake"), Some(true));
        s.food = 17;
        assert_eq!(next(&go(&s, &w, a)).s("tool"), Some("player.eat"));
    }

    #[test]
    fn mixed_board_pairs_fund_one_ration_batch_and_risky_log_is_ignored() {
        let (mut s, mut w, a) = pork_bank();
        let p = s.feet().offset(1,0,0);
        w.set(p, "acacia_log");
        w.set(p.up(), "sand");
        assert_eq!(next(&go(&s, &w, a.clone())).b("seekLake"), Some(true));
        w.set(p.up(), "air");
        for flag in ["allowPlace", "allowBreak", "fastStart", "freshWorld"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(flag,false))).b("bankMealLog"), Some(true));
        }
        s.food = 14;
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("player.eat"));
        s.food = 19;
        s.inventory[11] = Some(Item::new("oak_planks", 2));
        let meal = go(&s, &w, a);
        assert_eq!(next(&meal).s("tool"), Some("furnace.smelt"), "{meal}");
        assert_eq!(next(&meal).get("arguments").unwrap().i("count"), Some(2));
    }

    #[test]
    fn portal_crossing_preserves_handles_and_a_meal_in_reserve() {
        let mut s = lake_runner();
        // Exercise the conventional route too, including allowPlace=false.
        // lake_runner deliberately has only three uses on the iron pick.
        s.inventory[1] = Some(Item::new("iron_pickaxe", 1));
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(4, 64, 0), "nether_portal");
        let a = mining("dragon").with("freshWorld", true);
        s.inventory[2] = Some(Item::new("beef", 3));
        s.inventory[11] = None;
        s.inventory[12] = Some(Item::new("furnace", 1));
        s.inventory[13] = Some(Item::new("oak_planks", 2));
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("enter_portal"));
        s.inventory[13] = Some(Item::new("oak_planks", 4));
        let meal = go(&s, &w, a.clone());
        assert_eq!(next(&meal).s("tool"), Some("furnace.smelt"), "{meal}");
        assert_eq!(next(&meal).get("arguments").unwrap().s("fuel"), Some("minecraft:oak_planks"));
        assert_eq!(next(&go(&s, &w, a.clone().with("allowPlace", false))).s("kind"), Some("enter_portal"));
        s.food = 16;
        s.inventory[2] = Some(Item::new("cooked_beef", 2));
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("player.eat"));
        s.inventory[2] = Some(Item::new("cooked_beef", 1));
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("enter_portal"));
    }

    #[test]
    fn fast_start_requires_explicit_fresh_run_and_keeps_chestplate_and_shield() {
        let mut s = lake_runner();
        let w = GridWorld::flat();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        for slot in 4..=6 { s.inventory[slot] = None; }
        s.inventory[12] = Some(Item::new("bucket", 2));
        s.inventory[13] = Some(Item::new("flint_and_steel", 1));
        assert_eq!(next(&go(&s,&w,a.clone())).b("seekLake"),Some(true));
        for flag in ["fastStart", "freshWorld"] {
            assert_eq!(go(&s,&w,a.clone().with(flag,false)).s("stage"), Some("armor"));
        }
        s.inventory[7] = None;
        assert_eq!(go(&s,&w,a.clone()).s("stage"),Some("combat"));
        s.inventory[3] = None;
        assert_eq!(go(&s,&w,a).s("stage"),Some("armor"));
    }

    #[test]
    fn last_cooked_mutton_funds_only_the_equipped_surface_lake_survey() {
        // S33 immediately after eating one of two cooked mutton at leg 23.
        let mut s = snapshot(&[
            ("stone_pickaxe",1), ("stone_axe",1), ("shield",1), ("iron_chestplate",1),
            ("cooked_mutton",1), ("water_bucket",1), ("bucket",1), ("flint_and_steel",1),
            ("cobblestone",53), ("crafting_table",1), ("furnace",1), ("birch_planks",2),
            ("raw_iron",1), ("white_wool",1), ("egg",1),
        ]);
        s.integrated=true;
        let a=mining("dragon").with("freshWorld",true).with("creditsRun",true)
            .with("fastStart",true).with("surveyLakes",true);
        let w=GridWorld::flat();
        for food in [20,18] {
            s.food=food;
            let result=go(&s,&w,a.clone());
            let step=next(&result);
            assert_eq!(step.b("seekLake"),Some(true),"{result}");
            assert_eq!(step.get("lookFor"),Some(&Json::from(vec!["lava"])));
        }
        s.food=17;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("eat"));
        s.food=20;
        for flag in ["creditsRun","surveyLakes","allowBreak","allowPlace","explore","speedcast"] {
            let result=go(&s,&w,a.clone().with(flag,false));
            assert_ne!(next(&result).b("seekLake"),Some(true),"{flag}: {result}");
        }
        for case in 0..7 {
            let mut other=s.clone();
            let mut world=w.clone();
            match case {
                0 => other.inventory[4]=None,
                1 => other.inventory[4]=Some(Item::new("cooked_cod",1)),
                2 => other.inventory[5]=None,
                3 => other.health=17.,
                4 => other.hurt_time=1,
                5 => world.set(s.feet().offset(3,0,0),"nether_portal"),
                _ => other.entities.push(EntityInfo {
                    id:7, uuid:"fresh-sheep".into(), kind:"minecraft:sheep".into(),
                    alive:true, height:1.3, width:0.9, pos:Vec3::new(3.5,64.,0.5),
                    ..Default::default()
                }),
            }
            let result=go(&other,&world,a.clone());
            assert_eq!(next(&result).s("kind"),Some("forage"),"{case}: {result}");
        }
    }

    #[test]
    fn funded_lake_handoffs_do_not_start_an_iron_stair_during_a_jump_or_swim() {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("stone_axe", 1), ("shield", 1), ("iron_chestplate", 1),
            ("cooked_porkchop", 1), ("water_bucket", 1), ("bucket", 1),
            ("flint_and_steel", 1), ("cobblestone", 64), ("crafting_table", 1),
        ]);
        s.inventory[0].as_mut().unwrap().damage = 97;
        let a = mining("dragon").with("freshWorld", true).with("fastStart", true).with("surveyLakes", true);
        let w = GridWorld::flat();
        for (ground, wet) in [(true,false), (false,false), (false,true), (true,true)] {
            s.on_ground = ground;
            s.in_water = wet;
            let plan = go(&s, &w, a.clone());
            let step = next(&plan);
            assert_eq!(step.b("seekLake"), Some(true), "{plan}");
            assert_eq!(step.get("lookFor"), Some(&Json::from(vec!["lava"])));
            assert!(step.get("tool").is_none());
        }
        s.in_water = false;
        s.on_ground = false;
        assert_eq!(go(&s,&w,a.clone().with("surveyLakes", false)).s("stage"),Some("iron"));
        s.fall_distance = 6.;
        assert_eq!(next(&go(&s,&w,a)).s("kind"),Some("escape"));
    }

    #[test]
    fn airborne_furnace_pickup_preserves_iron_for_each_unmade_lake_component() {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1),
            ("stone_axe", 1),
            ("shield", 1),
            ("iron_chestplate", 1),
            ("cooked_beef", 2),
            ("iron_ingot", 7),
            ("stick", 2),
            ("acacia_planks", 2),
            ("cobblestone", 64),
            ("crafting_table", 1),
            ("furnace", 1),
        ]);
        s.inventory[0].as_mut().unwrap().damage = 18;
        s.recipes = vec![
            recipe(
                "bucket",
                1,
                &["iron_ingot", "iron_ingot", "iron_ingot"],
                3,
                2,
            ),
            recipe(
                "iron_pickaxe",
                1,
                &["iron_ingot", "iron_ingot", "iron_ingot", "stick", "stick"],
                3,
                3,
            ),
            recipe("flint_and_steel", 1, &["iron_ingot", "flint"], 0, 0),
        ]
        .into();
        let a = mining("dragon")
            .with("freshWorld", true)
            .with("fastStart", true)
            .with("surveyLakes", true);
        let w = GridWorld::flat();
        for ground in [false, true] {
            s.on_ground = ground;
            for made in 0..=2 {
                s.inventory[5] = Some(Item::new("iron_ingot", 7 - 3 * made));
                s.inventory[11] = (made > 0).then(|| Item::new("bucket", made));
                s.inventory[12] = (made == 2).then(|| Item::new("flint", 1));
                let plan = go(&s, &w, a.clone());
                let target = if made == 2 {
                    "minecraft:flint_and_steel"
                } else {
                    "minecraft:bucket"
                };
                assert_eq!(
                    next(&plan).get("arguments").and_then(|j| j.s("item")),
                    Some(target),
                    "{plan}"
                );
                let items = next(&plan).get("arguments").unwrap().get("items");
                if made == 0 {
                    let batch = items.and_then(Json::as_array).expect("two funded buckets");
                    assert_eq!(batch.len(), 2);
                    assert!(batch.iter().all(|item| item.s("item") == Some("minecraft:bucket")
                        && item.i("count") == Some(1)));
                    let checks = next(&plan).get("verify").unwrap().as_array().unwrap();
                    assert_eq!(checks[0].i("count"), Some(1));
                    assert_eq!(checks[1].i("count"), Some(2));
                } else {
                    assert!(items.is_none(), "{plan}");
                }
            }
        }
        s.on_ground = false;
        s.inventory[12] = None;
        let gravel = go(&s, &w, a.clone());
        assert_eq!(next(&gravel).b("seekLake"), Some(true), "{gravel}");
        assert_eq!(
            next(&gravel).get("lookFor"),
            Some(&Json::from(vec!["gravel"]))
        );
        s.inventory[11] = None;
        s.inventory[5] = Some(Item::new("iron_ingot", 6));
        assert_eq!(go(&s, &w, a.clone()).s("stage"), Some("iron"));
        s.inventory[5] = Some(Item::new("iron_ingot", 7));
        assert_eq!(
            go(&s, &w, a.clone().with("surveyLakes", false)).s("stage"),
            Some("iron")
        );
        s.in_water = true;
        let swimming = go(&s, &w, a);
        assert_eq!(next(&swimming).b("seekLake"), Some(true), "{swimming}");
        assert!(next(&swimming).get("tool").is_none());
        assert!(next(&swimming).get("operation").is_none());
    }

    #[test]
    fn no_bucket_click_before_landing_and_no_shortcut_without_supplies() {
        let mut s = snapshot(&[("stone_pickaxe",1), ("bucket",2), ("flint_and_steel",1), ("dirt",40)]);
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(-2,63,0),"water");
        let a = mining("portal").with("surveyLakes",true);
        s.on_ground = false;
        let plan = go(&s,&w,a.clone());
        assert_eq!(next(&plan).get("lookFor"),Some(&Json::from(vec!["water"])));
        assert!(next(&plan).get("operation").is_none());
        for slot in 1..=3 {
            let old = s.inventory[slot].take();
            assert_ne!(next(&go(&s,&w,a.clone())).b("seekLake"),Some(true));
            s.inventory[slot] = old;
        }
        s.on_ground = true;
        assert_eq!(next(&go(&s,&w,a)).s("operation"),Some("fill_bucket"));
    }

    #[test]
    fn after_a_spent_lake_survey_fill_one_empty_bucket_before_the_next_iron_shaft() {
        let mut s = lake_runner();
        s.integrated = true;
        s.inventory[1] = None;
        s.inventory[12] = Some(Item::new("bucket", 2));
        s.inventory[13] = Some(Item::new("iron_ingot", 1));
        let mut w = GridWorld::flat();
        let p = s.feet().offset(-2,-1,0);
        w.set(p,"water");
        let a = mining("dragon").with("freshWorld",true).with("creditsRun",true)
            .with("fastStart",true).with("surveyLakes",false);
        let mut events = EventStore::new("departure".into());
        let step = next(&plan(&s,&w,&events,&a)).clone();
        assert_eq!(step.s("operation"),Some("fill_bucket"),"{step}");
        assert_eq!(step.b("departureWater"),Some(true));
        assert_eq!(step.get("observedAt"),Some(&Json::from(p.arr())));
        assert_eq!(step.get("stand"),Some(&Json::from(s.feet().arr())));
        let mut cast = crate::portal::Casting::default();
        assert!(cast.start(&s,&w,&step).is_some());
        events.push("mission_ended",s.millis,Json::obj().with("next",step));
        let fallback = next(&plan(&s,&w,&events,&a)).clone();
        assert_eq!(fallback.s("kind"),Some("scout"),"{fallback}");
        assert_eq!(fallback.get("lookFor"),Some(&Json::from(vec!["iron_ore","deepslate_iron_ore"])));
        for flag in ["freshWorld","creditsRun","speedcast","allowPlace","allowBreak"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("departureWater"),Some(true),"{flag}");
        }
        s.inventory[12] = Some(Item::new("bucket",1));
        s.inventory[14] = Some(Item::new("water_bucket",1));
        assert_eq!(next(&go(&s,&w,a)).s("kind"),Some("scout"));
    }

    #[test]
    fn departure_water_never_replaces_real_ore_or_sends_a_walk_from_a_dry_ridge() {
        let mut s = lake_runner();
        s.integrated = true;
        s.inventory[12] = Some(Item::new("bucket", 2));
        let a = mining("dragon").with("freshWorld",true).with("creditsRun",true).with("surveyLakes",false);
        let mut w = GridWorld::flat();
        let f = s.feet();
        w.set(f.offset(5,-1,0),"water");
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("scout"));
        w.set(f.offset(2,-1,0),"water");
        w.set(f.offset(-1,0,0),"iron_ore");
        let gather = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(gather.s("tool"),Some("baritone.mine"),"{gather}");
        w.set(f.offset(-1,0,0),"air");
        for case in ["remote","wet","hurt","one","flowing"] {
            let mut b = s.clone();
            let mut world = w.clone();
            match case {
                "remote"=>b.integrated=false,
                "wet"=>b.in_water=true,
                "hurt"=>b.hurt_time=2,
                "one"=>b.inventory[12]=Some(Item::new("bucket",1)),
                _=>world.set(f.offset(2,-1,0),"water[level=3]"),
            }
            assert_ne!(next(&go(&b,&world,a.clone())).b("departureWater"),Some(true),"{case}");
        }
    }

    #[test]
    fn funded_gravel_scout_eats_at_fifteen_then_resumes_ignition() {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("iron_ingot", 1), ("cooked_porkchop", 1),
            ("iron_chestplate", 1), ("shield", 1), ("stone_axe", 1), ("bucket", 1),
            ("water_bucket", 1), ("crafting_table", 1), ("cobblestone", 66),
            ("spruce_log", 2), ("stick", 2), ("cooked_chicken", 1), ("furnace", 2),
        ]);
        s.integrated = true;
        s.health = 17.7;
        s.food = 15;
        let w = GridWorld::flat();
        let a = mining("dragon").with("surveyLakes", true).with("fastStart", true)
            .with("freshWorld", true).with("creditsRun", true).with("allowPlace", true);
        let meal = go(&s, &w, a.clone());
        assert_eq!(meal.s("stage"), Some("food"), "{meal}");
        assert_eq!(next(&meal).s("tool"), Some("player.eat"), "{meal}");
        assert_ne!(next(&meal).b("departureSupply"), Some(true));
        for fault in ["ingot", "bucket", "meal", "expired"] {
            let mut other = s.clone();
            let mut args = a.clone();
            match fault {
                "ingot" => other.inventory[1] = None,
                "bucket" => other.inventory[6] = None,
                "meal" => { other.inventory[2] = None; other.inventory[12] = None; }
                _ => args.set("surveyLakes", false),
            }
            let step = go(&other, &w, args);
            if fault == "expired" {
                // The independent mining supply policy can eat at fifteen
                // too. Its receipt must still belong to the iron trip.
                assert_eq!(step.s("stage"), Some("iron"), "{step}");
                assert_eq!(next(&step).b("departureSupply"), Some(true));
                assert_eq!(next(&step).s("tool"), Some("player.eat"));
                other.food = 20;
                other.inventory[12] = None;
                let resumed = go(&other, &w, a.clone().with("surveyLakes", false));
                assert_eq!(resumed.s("stage"), Some("iron"), "{resumed}");
                assert_ne!(next(&resumed).b("seekLake"), Some(true));
            } else {
                assert_ne!(next(&step).s("tool"), Some("player.eat"), "{fault}: {step}");
            }
        }
        s.food = 20;
        s.inventory[12] = None;
        let scout = go(&s, &w, a.clone());
        assert_eq!(next(&scout).get("lookFor"), Some(&Json::from(vec!["gravel"])), "{scout}");
        assert_eq!(next(&scout).b("seekLake"), Some(true));
        s.inventory[12] = Some(Item::new("flint", 1));
        s.recipes = vec![recipe("flint_and_steel", 1, &["iron_ingot", "flint"], 0, 0)].into();
        let craft = go(&s, &w, a);
        assert_eq!(next(&craft).get("arguments").and_then(|j| j.s("item")),
            Some("minecraft:flint_and_steel"), "{craft}");
    }

    #[test]
    fn lake_runner_keeps_the_last_ingot_for_ignition_and_rechecks_the_pick() {
        let mut s = lake_runner();
        let mut w = GridWorld::flat();
        let a = mining("dragon").with("surveyLakes", true);
        s.inventory[12] = Some(Item::new("bucket", 2));
        w.set(BlockPos::new(-2, 63, 0), "water");
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])));
        w.set(BlockPos::new(2, 64, 0), "iron_ore");
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("gather"));
        s.inventory[2] = None;
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("gather"));
        s.food = 14;
        assert_eq!(go(&s, &w, a.clone()).s("stage"), Some("food"));
        s.food = 20;
        s.inventory[2] = Some(Item::new("bread", 4));
        s.inventory[13] = Some(Item::new("iron_ingot", 1));
        assert_eq!(next(&go(&s, &w, a.clone())).s("operation"), Some("fill_bucket"));
        s.inventory[12] = Some(Item::new("bucket", 1));
        s.inventory[14] = Some(Item::new("water_bucket", 1));
        s.inventory[15] = Some(Item::new("flint", 1));
        s.recipes = vec![recipe("flint_and_steel", 1, &["iron_ingot", "flint"], 0, 0)].into();
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).get("arguments").unwrap().s("item"), Some("minecraft:flint_and_steel"));
        s.inventory[13] = Some(Item::new("flint_and_steel", 1));
        assert_eq!(next(&go(&s, &w, a.clone())).b("seekLake"), Some(true));
        assert_eq!(go(&s, &w, mining("dragon")).s("stage"), Some("iron"));
        s.inventory[0].as_mut().unwrap().damage = 130;
        assert_eq!(go(&s, &w, a).s("stage"), Some("tools"));
    }

    #[test]
    fn full_hunger_keeps_verified_bank_before_blind_fuel_trip_but_not_before_a_meal() {
        let mut s = snapshot(&[("stone_pickaxe",1),("stone_axe",1),("iron_chestplate",1),
            ("shield",1),("water_bucket",1),("bucket",1),("flint_and_steel",1),
            ("cobblestone",40),("crafting_table",1),("furnace",1),("porkchop",2)]);
        s.integrated = true;
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut w = GridWorld::flat();
        let wood = go(&s,&w,a.clone());
        assert_eq!(wood.s("stage"),Some("food"),"{wood}");
        assert_eq!(next(&wood).s("kind"),Some("scout"),"{wood}");
        for x in 2..=5 {
            for z in -2..=2 {
                w.set(BlockPos::new(x,63,z),"lava");
            }
        }
        let cast = go(&s,&w,a.clone());
        assert_eq!(next(&cast).s("kind"),Some("speedcast"),"{cast}");
        for flag in ["speedcast","allowBreak","allowPlace","creditsRun","fastStart"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).s("kind"),Some("speedcast"));
        }
        s.food = 16;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("eat"));
        s.food = 20;
        s.inventory[11] = Some(Item::new("coal",1));
        assert_eq!(next(&go(&s,&w,a.clone())).s("tool"),Some("furnace.smelt"));
        s.inventory[11] = None;
        s.inventory[10] = Some(Item::new("porkchop",1));
        assert_ne!(next(&go(&s,&w,a)).s("kind"),Some("speedcast"));
    }

    #[test]
    fn packed_furnace_batches_once_then_cooks_even_if_the_flock_remains() {
        let mut s = snapshot(&[("stone_pickaxe",1),("crafting_table",1),("stone_axe",1),
            ("oak_planks",3),("furnace",1),("chicken",1)]);
        s.integrated = true;
        s.entities.push(EntityInfo { id:7, kind:"minecraft:chicken".into(), uuid:"bird".into(),
            width:0.4, height:0.7, health:Some(4.), alive:true, pos:Vec3::new(5.,64.,0.5),
            ..Default::default() });
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut events = EventStore::new("packed".into());
        let r = plan(&s,&w,&events,&a);
        assert_eq!(next(&r).i("batchChicken"),Some(1),"{r}");
        events.push("mission_ended",0,Json::obj().with("next",next(&r).clone()));
        for count in [1,2] {
            s.inventory[5] = Some(Item::new("chicken",count));
            let r = plan(&s,&w,&events,&a);
            assert_eq!(next(&r).s("tool"),Some("furnace.smelt"),"{r}");
            assert_eq!(next(&r).get("arguments").unwrap().i("count"),Some(i64::from(count)));
        }
        s.inventory[5] = Some(Item::new("chicken",1));
        s.food = 16;
        assert_eq!(next(&go(&s,&w,a)).s("tool"),Some("furnace.smelt"));
    }

    #[test]
    fn first_furnace_batches_nearby_chickens_then_cooks_the_verified_load() {
        let mut s = snapshot(&[("stone_pickaxe",1),("crafting_table",1),("stone_axe",1),
            ("birch_log",4),("birch_planks",1),("stick",2),("chicken",1),("cobblestone",8)]);
        s.integrated = true;
        s.recipes = vec![recipe("birch_planks",4,&["birch_log"],1,1),
            recipe("furnace",1,&["cobblestone";8],3,3)].into();
        s.entities.push(EntityInfo { id:7, kind:"minecraft:chicken".into(), uuid:"bird".into(),
            width:0.4, height:0.7, health:Some(4.), alive:true, pos:Vec3::new(9.5,64.,0.5),
            ..Default::default() });
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut events = EventStore::new("batch".into());
        for _ in 0..2 {
            let r = plan(&s,&w,&events,&a);
            assert_eq!(next(&r).i("batchChicken"),Some(1),"{r}");
            events.push("mission_ended",0,Json::obj().with("next",next(&r).clone()));
        }
        let r = plan(&s,&w,&events,&a);
        assert_eq!(next(&r).get("arguments").and_then(|a| a.s("item")),Some("minecraft:furnace"),"{r}");
        s.inventory[6] = Some(Item::new("chicken",2));
        assert_eq!(next(&plan(&s,&w,&events,&a)).i("batchChicken"),Some(2));
        s.inventory[6] = Some(Item::new("chicken",3));
        assert!(next(&go(&s,&w,a.clone())).get("batchChicken").is_none());
        s.inventory[7] = Some(Item::new("furnace",1));
        let r = go(&s,&w,a.clone());
        assert_eq!(next(&r).b("mealBoards"),Some(true),"{r}");
        s.inventory[4] = Some(Item::new("birch_planks",5));
        let r = go(&s,&w,a);
        let job = next(&r).get("arguments").unwrap();
        assert_eq!(job.s("input"),Some("minecraft:chicken"),"{r}");
        assert_eq!(job.i("count"),Some(3),"{r}");
    }

    #[test]
    fn fresh_meal_uses_one_spare_log_to_finish_both_steaks_before_descent() {
        let mut s = snapshot(&[("stone_pickaxe",1),("stone_axe",1),("crafting_table",1),("furnace",1),
            ("beef",2),("chicken",1),("birch_log",8),("birch_planks",1),("stick",2)]);
        s.recipes = vec![recipe("birch_planks",4,&["birch_log"],1,1)].into();
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true).with("surveyLakes",true);
        let r = go(&s,&w,a.clone());
        let prep = next(&r);
        assert_eq!(prep.b("mealBoards"),Some(true),"{r}");
        assert_eq!(prep.get("arguments").unwrap().s("item"),Some("minecraft:birch_planks"));
        let mut events = EventStore::new("meal".into());
        events.push("mission_step_started",0,prep.clone());
        let fallback = plan(&s,&w,&events,&a);
        assert_eq!(next(&fallback).get("arguments").unwrap().i("count"),Some(1));
        for flag in ["freshWorld","fastStart","allowPlace","allowBreak"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("mealBoards"),Some(true));
        }
        s.inventory[6] = Some(Item::new("birch_log",1));
        assert_ne!(next(&go(&s,&w,a.clone())).b("mealBoards"),Some(true));
        s.inventory[6] = Some(Item::new("birch_log",7));
        s.inventory[7] = Some(Item::new("birch_planks",5));
        let r = plan(&s,&w,&events,&a);
        let job = next(&r).get("arguments").unwrap();
        assert_eq!(job.s("fuel"),Some("minecraft:birch_planks"));
        assert_eq!(job.i("count"),Some(2));
    }

    fn uphill_kitchen() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[("stone_pickaxe",1),("stone_axe",1),("crafting_table",1),
            ("oak_planks",1),("stick",2),("oak_log",5)]);
        s.recipes = vec![recipe("furnace",1,&["cobblestone";8],3,3)].into();
        s.entities.push(EntityInfo { kind:"minecraft:chicken".into(), uuid:"bird".into(),
            width:0.4, height:0.7, health:Some(4.), alive:true, pos:Vec3::new(6.5,70.,0.5),
            ..Default::default() });
        let mut w = GridWorld::flat();
        for (x,z) in [(1,0),(-1,0),(0,1)] {
            for dy in 0..=2 {
                w.set(s.feet().offset(x,dy,z),"stone");
            }
        }
        // One existing stair is the way out. Leave a fourth pair behind
        // the east face so an ordinary quarry can supply the entire load.
        w.set(s.feet().offset(0,0,-1),"stone");
        for dy in 0..=2 {
            w.set(s.feet().offset(2,dy,0),"stone");
        }
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true).with("surveyLakes",true);
        (s,w,a)
    }

    #[test]
    fn quiet_empty_hunt_keeps_only_verified_starter_quarry_walls() {
        let (mut s,mut w,a) = uphill_kitchen();
        s.entities.clear();
        s.inventory[5]=None;
        s.integrated=true;
        s.millis=45_000;
        let a=a.with("creditsRun",true);
        let mut events=EventStore::new("empty-quarry".into());
        let axe=Json::obj().with("kind","craft").with("recipe","minecraft:stone_axe");
        events.push("mission_step_verified",10_000,axe.clone());
        events.push("mission_step_started",44_000,axe.clone());
        let check=|s:&Snapshot,w:&GridWorld,e:&EventStore| next(&plan(s,w,e,&a)).clone();
        assert_ne!(check(&s,&w,&events).b("kitchenStone"),Some(true));
        events.push("mission_step_verified",s.millis,axe);
        let head=check(&s,&w,&events);
        assert_eq!(head.b("quarryHead"),Some(true),"{head}");
        assert_eq!(head.get("observedAt"),Some(&Json::from(s.feet().offset(1,1,0).arr())));
        events.push("mission_step_started",s.millis,head.clone());
        w.set(s.feet().offset(1,1,0),"air");
        assert_ne!(check(&s,&w,&events).b("kitchenStone"),Some(true));
        events.push("mission_step_verified",s.millis,head);
        s.inventory[5]=Some(Item::new("cobblestone",1));
        assert_eq!(check(&s,&w,&events).b("quarryHead"),Some(false));
        s.food=17;
        assert_ne!(check(&s,&w,&events).b("kitchenStone"),Some(true));
        s.food=20;
        // No face is available in the open. Do not start mining the floor.
        assert_ne!(check(&s,&GridWorld::flat(),&events).b("kitchenStone"),Some(true));
        events.push("world_joined",s.millis,Json::obj());
        assert_ne!(check(&s,&w,&events).b("kitchenStone"),Some(true));
    }

    #[test]
    fn uphill_poultry_uses_existing_quarry_without_a_second_descent() {
        let (mut s,mut w,a) = uphill_kitchen();
        let mut events = EventStore::new("quarry".into());
        for (k,(x,z)) in [(1,0),(-1,0),(0,1),(2,0)].into_iter().enumerate() {
            for dy in [1,0] {
                let p = s.feet().offset(x,dy,z);
                let proposal = plan(&s,&w,&events,&a);
                let step = next(&proposal);
                assert_eq!(step.b("quarryHead"),Some(dy==1),"{proposal}");
                assert_eq!(step.get("observedAt"),Some(&Json::from(p.arr())),"{proposal}");
                events.push("mission_step_started",s.millis,step.clone());
                w.set(p,"air");
                let amount = k as u32 * 2 + if dy == 1 { 1 } else { 2 };
                s.inventory[6] = Some(Item::new("cobblestone",amount));
                events.push("mission_step_verified",s.millis,step.clone());
            }
        }
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("forage"));
        assert_eq!(w.state(s.feet().offset(0,0,-1)),"stone");
    }

    #[test]
    fn uphill_quarry_refuses_stairs_hazards_missing_receipts_and_nearby_edible_alternatives() {
        let (mut s,mut w,a) = uphill_kitchen();
        let first = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(first.b("quarryHead"),Some(true));
        let mut events = EventStore::new("unverified".into());
        events.push("mission_step_started",0,first);
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("forage"));
        let mut sheep = s.entities[0].clone();
        sheep.kind = "minecraft:sheep".into();
        sheep.uuid = "sheep".into();
        sheep.width = 0.9;
        sheep.height = 1.3;
        sheep.pos = Vec3::new(3.5,64.,0.5);
        s.entities.push(sheep);
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        s.entities.pop();
        s.entities[0].custom_named = true;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        s.entities[0].custom_named = false;
        w.set(s.feet().offset(1,2,0),"sand");
        w.set(s.feet().offset(-1,1,0),"air");
        w.set(s.feet().offset(0,1,2),"water");
        assert_eq!(next(&go(&s,&w,a)).s("kind"),Some("forage"));
    }

    #[test]
    fn departing_hunt_takes_only_adjacent_verified_stone_and_stops_on_failure() {
        let mut s = snapshot(&[("stone_pickaxe",1),("stone_axe",1),("crafting_table",1),
            ("birch_planks",1),("stick",2),("cobblestone",7)]);
        s.recipes = vec![recipe("furnace",1,&["cobblestone";8],3,3)].into();
        s.entities.push(EntityInfo { kind:"chicken".into(), alive:true,
            pos:Vec3::new(24.5,64.,0.5), ..Default::default() });
        let mut w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true).with("surveyLakes",true);
        let r = go(&s,&w,a.clone());
        let prep = next(&r);
        assert_eq!(prep.b("kitchenStone"),Some(true),"{r}");
        assert_eq!(prep.get("observedAt"),Some(&Json::from([1,63,0])));
        assert_eq!(prep.get("verify").unwrap().as_array().unwrap()[0].i("count"),Some(8));
        let mut events = EventStore::new("hunt".into());
        events.push("mission_step_started",0,prep.clone());
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("forage"));
        events.push("mission_step_verified",0,prep.clone());
        assert_eq!(next(&plan(&s,&w,&events,&a)).b("kitchenStone"),Some(true));
        for flag in ["freshWorld","fastStart","allowBreak","allowPlace","pinnedGather"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("kitchenStone"),Some(true),"{flag}");
        }
        s.inventory[5] = Some(Item::new("cobblestone",8));
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        s.inventory[5] = None;
        s.entities[0].pos.x = 4.5;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        s.entities[0].pos.x = 24.5;
        s.food = 16;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        s.food = 20;
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            w.set(s.feet().offset(x,-1,z),"dirt");
        }
        let p = s.feet().offset(1,0,0);
        w.set(p,"stone");
        w.set(p.up(),"water");
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("forage"));
        w.set(p.up(),"air");
        assert_eq!(next(&go(&s,&w,a)).get("observedAt"),Some(&Json::from(p.arr())));
    }

    #[test]
    fn first_food_leg_preserves_handles_and_pins_one_local_fuel_source() {
        // Series 8 carried one board, two sticks and a furnace worth of
        // stone for over a minute before catching the first rabbit.
        let mut s = snapshot(&[("stone_pickaxe", 1), ("stone_axe", 1), ("crafting_table", 1),
            ("cobblestone", 9), ("spruce_planks", 1), ("stick", 2)]);
        s.integrated = true;
        s.recipes = vec![recipe("spruce_planks", 4, &["spruce_log"], 1, 1)].into();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        let mut w = GridWorld::flat();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "coal_ore");
        w.set(s.feet().offset(-1, 0, 0), "spruce_log");
        let step = next(&go(&s, &w, a.clone())).clone();
        assert_eq!(step.b("mealFuel"), Some(true), "{step}");
        assert_eq!(step.b("coalReserve"), Some(true));
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        let mut events = EventStore::new("meal".into());
        events.push("mission_step_started", 0, step);
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"), Some("forage"));
        for case in ["coal", "boards", "hungry", "hurt", "remote", "rabbit", "zombie", "player"] {
            let mut t = s.clone();
            match case {
                "coal" => t.inventory[6] = Some(Item::new("coal", 1)),
                "boards" => t.inventory[4] = Some(Item::new("spruce_planks", 2)),
                "hungry" => t.food = 19,
                "hurt" => t.health = 19.,
                "remote" => t.integrated = false,
                _ => t.entities.push(EntityInfo {kind:case.into(), is_player:case=="player",
                    hostile:case=="zombie", alive:true, pos: Vec3::new(8.5,64.,0.5), ..Default::default() }),
            }
            assert_ne!(next(&go(&t,&w,a.clone())).b("mealFuel"), Some(true), "{case}");
        }
        for flag in ["freshWorld", "fastStart", "allowPlace", "allowBreak", "pinnedGather", "surveyLakes"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(flag, false))).b("mealFuel"), Some(true), "{flag}");
        }
        w.set(p, "air");
        let timber = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(timber.b("mealFuel"), Some(true), "{timber}");
        assert_eq!(timber.b("optionalTimber"), Some(true));
        assert_eq!(timber.get("observedAt"), Some(&Json::from([-1,64,0])));
        w.set(s.feet().offset(-1, 0, 0), "air");
        w.set(p.offset(1,0,0), "coal_ore");
        assert_eq!(next(&go(&s,&w,a)).s("kind"), Some("forage"));
    }

    #[test]
    fn full_stomach_forage_takes_only_adjacent_shield_timber_and_keeps_food_priority() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("stone_axe", 1), ("iron_ingot", 1),
            ("crafting_table", 1), ("furnace", 1), ("stick", 2)]);
        s.recipes = vec![
            recipe("oak_planks", 4, &["oak_log"], 1, 1),
            recipe("shield", 1, &["oak_planks", "oak_planks", "oak_planks", "oak_planks",
                "oak_planks", "oak_planks", "iron_ingot"], 3, 3),
        ].into();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        let mut w = GridWorld::flat();
        let p = s.feet().offset(1,0,0);
        w.set(p, "oak_log");
        let choice = go(&s, &w, a.clone());
        let step = next(&choice);
        assert_eq!(step.b("optionalTimber"), Some(true), "{choice}");
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(step.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(1));
        let mut events = EventStore::new("shield".into());
        for _ in 0..2 { events.push("mission_step_started", 0, step.clone()); }
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("forage"));
        for flag in ["fastStart", "freshWorld", "allowBreak", "allowPlace", "surveyLakes"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(flag, false))).b("optionalTimber"), Some(true), "{flag}");
        }
        for (kind, player, hostile) in [("cow",false,false), ("player",true,false), ("zombie",false,true)] {
            let mut other = s.clone();
            other.entities.push(EntityInfo { kind:kind.into(), is_player:player, hostile, alive:true,
                pos: Vec3::new(8.5,64.,0.5), ..Default::default() });
            assert_eq!(next(&go(&other, &w, a.clone())).s("kind"), Some("forage"), "{kind}");
        }
        let mut low = s.clone();
        low.food = 16;
        assert_eq!(next(&go(&low, &w, a.clone())).s("kind"), Some("forage"));
        let mut funded = s.clone();
        funded.inventory[6] = Some(Item::new("oak_planks", 14));
        assert_eq!(next(&go(&funded, &w, a.clone())).get("arguments").unwrap().s("item"), Some("minecraft:shield"));
        w.set(s.feet().offset(-1,0,0), "melon");
        assert_eq!(next(&go(&s, &w, a.clone())).get("observedAt"), Some(&Json::from([-1,64,0])));
        w.set(s.feet().offset(-1,0,0), "air");
        w.set(p, "air");
        w.set(p.offset(1,0,0), "oak_log");
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("forage"));
    }

    fn underfunded_lake_departure() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[("stone_pickaxe",1),("stone_axe",1),("cooked_beef",2),("stick",2),
            ("crafting_table",1),("furnace",1),("raw_iron",1),("acacia_log",1),("acacia_planks",3)]);
        s.recipes = vec![recipe("acacia_planks",4,&["acacia_log"],1,1),
            recipe("shield",1,&["acacia_planks","acacia_planks","acacia_planks",
                "acacia_planks","acacia_planks","acacia_planks","iron_ingot"],3,3)].into();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true).with("surveyLakes",true);
        (s, GridWorld::flat(), a)
    }

    #[test]
    fn stocked_shield_runner_can_seek_iron_while_one_chicken_remains() {
        let (mut s, w, a) = underfunded_lake_departure();
        s.integrated=true;
        s.inventory[2]=Some(Item::new("cooked_chicken",1));
        s.inventory[6]=Some(Item::new("iron_ingot",1));
        s.inventory[7]=Some(Item::new("acacia_log",6));
        s.inventory[8]=Some(Item::new("shield",1));
        let a=a.with("creditsRun",true);
        let p=go(&s,&w,a.clone());
        assert_eq!(next(&p).b("rationedIron"),Some(true),"{p}");
        for mode in 0..5 {
            let mut t=s.clone();
            match mode {
                0=>t.inventory[2]=Some(Item::new("chicken",1)),
                1=>t.inventory[8]=None,
                2=>t.food=17,
                3=>t.pos.y=31.,
                _=>t.health=15.,
            }
            assert_ne!(next(&go(&t,&w,a.clone())).b("rationedIron"),Some(true));
        }
    }

    #[test]
    fn full_armor_load_prefers_one_local_coal_trip_to_burning_both_handles() {
        let (mut s, mut w, a) = underfunded_lake_departure();
        s.inventory[6] = Some(Item::new("raw_iron", 8));
        s.inventory[7] = None;
        s.inventory[8] = None;
        let p = s.feet().offset(1, -1, 0);
        w.set(p.down(), "stone");
        let mut events = EventStore::new("armor".into());
        let fallback = next(&plan(&s, &w, &events, &a)).clone();
        assert_eq!(fallback.get("arguments").unwrap().s("fuel"), Some("minecraft:stick"), "{fallback}");
        w.set(p, "coal_ore");
        let step = next(&plan(&s, &w, &events, &a)).clone();
        assert_eq!(step.b("armorFuel"), Some(true), "{step}");
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        events.push("mission_step_started", 0, step);
        assert_eq!(next(&plan(&s, &w, &events, &a)), &fallback);
        s.inventory[7] = Some(Item::new("coal", 1));
        let batch = go(&s, &w, a);
        let args = next(&batch).get("arguments").unwrap();
        assert_eq!(args.s("fuel"), Some("minecraft:coal"));
        assert_eq!(args.i("count"), Some(8));
    }

    fn deep_armor_kit() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[("iron_pickaxe",1),("water_bucket",1),("flint_and_steel",1),
            ("crafting_table",1),("stone_axe",1),("cooked_porkchop",2),("cobblestone",64),
            ("furnace",1),("birch_planks",2),("stone_pickaxe",1),("bucket",1)]);
        s.inventory[37] = Some(Item::new("iron_leggings",1));
        s.inventory[38] = Some(Item::new("iron_chestplate",1));
        s.inventory[40] = Some(Item::new("shield",1));
        s.integrated = true;
        s.block_reach = 4.5;
        s.recipes = vec![recipe("birch_planks",4,&["birch_log"],1,1),
            recipe("iron_boots",1,&["iron_ingot";4],3,2),
            recipe("iron_helmet",1,&["iron_ingot";5],3,2)].into();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("creditsRun",true).with("surveyLakes",false);
        (s,GridWorld::flat(),a)
    }

    #[test]
    fn bank_survey_converts_one_spare_log_and_surplus_stone_then_cooks_three() {
        let (mut s, w, args) = deep_armor_kit();
        let a = args.with("conventionalSurvey", true);
        s.food = 17;
        s.inventory[5] = Some(Item::new("beef", 3));
        s.inventory[7] = None;
        s.inventory[8] = Some(Item::new("birch_log", 2));
        s.inventory[11] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[36] = Some(Item::new("iron_boots", 1));
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        for slot in 12..33 { s.inventory[slot] = Some(Item::new("dirt", 64)); }
        s.recipes = vec![recipe("birch_planks", 4, &["birch_log"], 1, 1),
                          recipe("furnace", 1, &["cobblestone"; 8], 3, 3)].into();
        let mut events = EventStore::new("qa".into());
        for case in ["threat", "single_log", "last_blocks", "no_table", "no_room", "hunger", "disabled"] {
            let (mut player, mut options) = (s.clone(), a.clone());
            match case {
                "threat" => player.entities.push(EntityInfo {
                    hostile: true, alive: true, pos: Vec3::new(15.5, 64., 0.5), ..Default::default()
                }),
                "single_log" => player.inventory[8] = Some(Item::new("birch_log", 1)),
                "last_blocks" => player.inventory[6] = Some(Item::new("cobblestone", 23)),
                "no_table" => player.inventory[3] = None,
                "no_room" => player.inventory[33] = Some(Item::new("dirt", 64)),
                "hunger" => player.food = 14,
                _ => options.set("conventionalSurvey", false),
            }
            let refused = go(&player, &w, options);
            assert_ne!(next(&refused).b("surveyMealBoards"), Some(true), "{case}: {refused}");
        }
        for (flag, item, count, slot) in [
            ("surveyMealBoards", "birch_planks", 4, 33),
            ("surveyMealFurnace", "furnace", 1, 7),
        ] {
            let proposed = plan(&s, &w, &events, &a);
            let step = next(&proposed);
            assert_eq!(step.b(flag), Some(true), "{proposed}");
            assert_eq!(step.get("arguments").unwrap().s("item"), Some(normalize(item).as_str()));
            events.push("mission_ended", 0, Json::obj().with("next", step.clone()));
            assert_ne!(next(&plan(&s, &w, &events, &a)).b(flag), Some(true));
            s.inventory[slot] = Some(Item::new(item, count));
            if item == "birch_planks" { s.inventory[8] = Some(Item::new("birch_log", 1)); }
            else { s.inventory[6] = Some(Item::new("cobblestone", 56)); }
        }
        let ready = plan(&s, &w, &events, &a);
        assert_eq!(next(&ready).b("portalMeal"), Some(true), "{ready}");
        let job = next(&ready).get("arguments").unwrap();
        assert_eq!(job.s("output"), Some("minecraft:cooked_beef"));
        assert_eq!(job.s("fuel"), Some("minecraft:birch_planks"));
        assert_eq!(job.i("count"), Some(3));
        assert_eq!(job.b("privateFurnace"), Some(true));
        assert_eq!(job.b("cleanupAfter"), Some(true));
    }

    #[test]
    fn relocation_cooks_two_steaks_before_eating_raw_and_never_chases_fuel() {
        let (mut s, w, args) = deep_armor_kit();
        s.inventory[5] = Some(Item::new("beef", 2));
        s.inventory[11] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[12] = Some(Item::new("mutton", 2));
        s.inventory[13] = Some(Item::new("cherry_log", 2));
        s.inventory[8] = Some(Item::new("cherry_planks", 2));
        s.inventory[36] = Some(Item::new("iron_boots", 1));
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        for slot in 14..34 { s.inventory[slot] = Some(Item::new("cobblestone", 64)); }
        let a = args.with("conventionalSurvey", true);
        for hunger in [15,16,17] {
            s.food = hunger;
            let result = go(&s, &w, a.clone());
            let meal = next(&result);
            assert_eq!(meal.b("portalMeal"), Some(true), "{result}");
            let job = meal.get("arguments").unwrap();
            assert_eq!(job.s("fuel"), Some("minecraft:cherry_planks"));
            assert_eq!(job.s("output"), Some("minecraft:cooked_beef"));
            assert_eq!(job.i("count"), Some(2));
            assert_eq!(job.b("cleanupAfter"), Some(true));
            let mut events = EventStore::new("qa".into());
            events.push("mission_ended", 0, Json::obj().with("next", meal.clone()));
            let retry = plan(&s, &w, &events, &a);
            assert_eq!(next(&retry).s("kind"), Some("scout"), "{retry}");
        }
        for case in ["full", "low_fuel", "wear", "threat", "emergency", "site", "fuel_split", "disabled"] {
            let (mut player, mut world, mut options) = (s.clone(), w.clone(), a.clone());
            match case {
                "full" => player.inventory[34] = Some(Item::new("dirt", 1)),
                "low_fuel" => player.inventory[8] = Some(Item::new("cherry_planks", 1)),
                "wear" => player.inventory[0] = None,
                "threat" => player.entities.push(EntityInfo {
                    hostile:true, alive:true, pos:Vec3::new(15.5,64.,0.5), ..Default::default()
                }),
                "emergency" => player.food = 14,
                "site" => world.limit = 0,
                "fuel_split" => {
                    player.inventory[8] = Some(Item::new("cherry_planks", 1));
                    player.inventory[15] = player.inventory[8].clone();
                }
                _ => options.set("conventionalSurvey", false),
            }
            let refused = go(&player, &world, options);
            assert_ne!(next(&refused).b("portalMeal"), Some(true), "{case}: {refused}");
            if matches!(case, "emergency" | "site" | "threat") {
                player.food = 14;
                let emergency = go(&player, &world, a.clone());
                assert_eq!(next(&emergency).s("kind"), Some("eat"), "{case}: {emergency}");
            }
        }
    }

    #[test]
    fn spent_probe_can_survey_banks_with_one_meal_but_cannot_cross_or_dig() {
        let (mut s, w, args) = deep_armor_kit();
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[5] = Some(Item::new("cooked_mutton", 1));
        s.inventory[36] = Some(Item::new("iron_boots", 1));
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        let a = args.with("conventionalSurvey", true);
        let result = go(&s, &w, a.clone());
        assert_eq!(result.s("stage"), Some("eyes"), "{result}");
        let step = next(&result);
        assert_eq!(step.s("kind"), Some("scout"));
        assert_eq!(step.b("rationedBank"), Some(true));
        assert_ne!(step.b("seekLake"), Some(true));
        assert_eq!(step.get("lookFor"), Some(&Json::from(vec!["obsidian", "lava"])));
        assert!(step.get("tool").is_none());
        assert_eq!(deep_meal::reserve(&s), 6);
        for case in ["disabled", "capped", "explicit", "hungry", "low", "wounded", "portal", "sheep", "roof"] {
            let (mut player, mut world, mut options) = (s.clone(), w.clone(), a.clone());
            match case {
                "disabled" => options.set("conventionalSurvey", false),
                "capped" => options.set("lakeSearchLegs", 0),
                "explicit" => options.set("creditsRun", false),
                "hungry" => player.food = 19,
                "low" => player.inventory[5] = Some(Item::new("cooked_cod", 1)),
                "wounded" => player.health = 18.,
                "portal" => world.set(player.feet().offset(3,0,0), "nether_portal"),
                "sheep" => player.entities.push(EntityInfo {
                    id:7, uuid:"fresh-sheep".into(), kind:"minecraft:sheep".into(),
                    alive:true, height:1.3, width:0.9, pos:Vec3::new(3.5,64.,0.5),
                    ..Default::default()
                }),
                _ => {
                    world.set(player.feet().offset(0,2,0), "stone");
                    world.set(player.feet().offset(0,3,0), "stone");
                }
            }
            let denied = go(&player, &world, options);
            assert_eq!(next(&denied).s("kind"), Some("forage"), "{case}: {denied}");
        }
    }

    #[test]
    fn equipped_fast_start_reuses_one_pick_through_the_deep_portal_handoff() {
        let (mut s,mut w,a) = deep_armor_kit();
        for y in [64,36,0,-30,-52] {
            s.pos.y = y as f64;
            w.ground = y;
            let step = next(&go(&s,&w,a.clone())).clone();
            assert!(step.get("lookFor").and_then(Json::as_array).is_some_and(|ids|
                ids.iter().any(|id| id.as_str()==Some("diamond_ore"))),"{y} {step}");
        }
        s.inventory[0] = Some(Item::new("diamond_pickaxe",1));
        s.inventory[8] = None;
        for n in [0,1,9,10] {
            s.inventory[11] = (n>0).then(||Item::new("obsidian",n));
            let result = go(&s,&w,a.clone());
            assert_eq!(result.s("stage"),Some("eyes"),"{result}");
            if n==10 { assert_eq!(next(&result).s("kind"),Some("build_portal")); }
        }
        w.set(s.feet().offset(1,0,0),"nether_portal");
        assert_eq!(next(&go(&s,&w,a)).s("kind"),Some("enter_portal"));
    }

    #[test]
    fn ration_precedes_unfunded_minor_armor_and_preserves_local_iron() {
        // Series 21 spent three more furnace deployments seeking helmet
        // and boots before cooking the same beef it had at the leggings.
        let (mut s, mut w, a) = deep_armor_kit();
        let a = a.with("prepareDeepMeal",true);
        s.inventory[5] = Some(Item::new("cooked_chicken",1));
        s.inventory[11] = Some(Item::new("beef",1));
        s.inventory[12] = Some(Item::new("leaf_litter",3));
        s.inventory[13] = Some(Item::new("birch_log",2));
        let p = s.feet().offset(1,0,0);
        w.set(p,"iron_ore");
        let meal = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(meal.b("portalMeal"),Some(true),"{meal}");
        let load = meal.get("arguments").unwrap();
        assert_eq!(load.s("fuel"),Some("minecraft:leaf_litter"));
        assert_eq!(load.s("input"),Some("minecraft:beef"));
        assert_eq!(load.i("count"),Some(1));
        let mut events = EventStore::new("ration".into());
        events.push("mission_ended",0,Json::obj().with("next",meal));
        assert_ne!(next(&plan(&s,&w,&events,&a)).b("portalMeal"),Some(true));
        for flag in ["prepareDeepMeal","freshWorld","creditsRun","allowBreak","allowPlace","explore"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("portalMeal"),Some(true),"{flag}");
        }
        for slot in [1,2,4,7,11,12,37,38,40] {
            let mut short = s.clone();
            short.inventory[slot] = None;
            assert_ne!(next(&go(&short,&w,a.clone())).b("portalMeal"),Some(true),"slot {slot}");
        }
        for (id,n) in [("iron_ingot",4),("raw_iron",1)] {
            let mut supplied = s.clone();
            supplied.inventory[14] = Some(Item::new(id,n));
            assert_ne!(next(&go(&supplied,&w,a.clone())).b("portalMeal"),Some(true),"{id}");
        }
        s.inventory[11] = Some(Item::new("cooked_beef",1));
        s.inventory[12] = Some(Item::new("leaf_litter",1));
        let ore = go(&s,&w,a.clone());
        assert_eq!(next(&ore).get("observedAt"),Some(&Json::from(p.arr())),"{ore}");
        w.set(p,"air");
        s.inventory[14] = Some(Item::new("raw_iron",1));
        let departure = go(&s,&w,a);
        assert_eq!(next(&departure).get("lookFor"),
            Some(&Json::from(vec!["diamond_ore","deepslate_diamond_ore"])),"{departure}");
    }

    #[test]
    fn diamond_descent_converts_one_log_then_cooks_only_the_missing_ration() {
        let (mut s, mut w, a) = deep_armor_kit();
        let a = a.with("prepareDeepMeal",true);
        s.inventory[36] = Some(Item::new("iron_boots",1));
        s.inventory[39] = Some(Item::new("iron_helmet",1));
        s.inventory[5] = Some(Item::new("cooked_chicken",1));
        s.inventory[8] = Some(Item::new("birch_log",2));
        s.inventory[11] = Some(Item::new("beef",3));
        let step = |s: &Snapshot, w: &GridWorld, a: &Json| next(&go(s,w,a.clone())).clone();
        let boards = step(&s,&w,&a);
        assert_eq!(boards.b("deepMealBoards"),Some(true),"{boards}");
        assert_eq!(boards.s("recipe"),Some("minecraft:birch_planks"));
        let mut history = EventStore::new("boards".into());
        history.push("mission_step_started",0,boards);
        assert_ne!(next(&plan(&s,&w,&history,&a)).b("portalMeal"),Some(true));
        for key in ["prepareDeepMeal","freshWorld","creditsRun","fastStart","allowBreak","allowPlace","explore"] {
            let n = step(&s,&w,&a.clone().with(key,false));
            assert_ne!(n.b("portalMeal"),Some(true),"{key}: {n}");
        }
        let p = s.feet().offset(1,0,0);
        w.set(p,"diamond_ore");
        assert_eq!(step(&s,&w,&a).get("observedAt"),Some(&Json::from(p.arr())));
        w.set(p,"air");
        s.inventory[8] = Some(Item::new("birch_log",1));
        s.inventory[12] = Some(Item::new("birch_planks",4));
        let meal = next(&plan(&s,&w,&history,&a)).clone();
        assert_eq!(meal.b("portalMeal"),Some(true),"{meal}");
        let job = meal.get("arguments").unwrap();
        assert_eq!(job.s("fuel"),Some("minecraft:birch_planks"));
        assert_eq!(job.s("output"),Some("minecraft:cooked_beef"));
        assert_eq!(job.i("count"),Some(1));
        assert_eq!(job.b("cleanupAfter"),Some(true));
        s.inventory[12] = Some(Item::new("birch_planks",3));
        s.inventory[11] = Some(Item::new("beef",2));
        s.inventory[13] = Some(Item::new("cooked_beef",1));
        let depart = step(&s,&w,&a);
        assert_eq!(depart.get("lookFor"),Some(&Json::from(vec!["diamond_ore","deepslate_diamond_ore"])),"{depart}");
    }

    #[test]
    fn upgraded_pick_cooks_from_carried_timber_without_spending_reserved_boards() {
        let (mut s,mut w,a) = deep_armor_kit();
        let a = a.with("prepareDeepMeal",true);
        s.inventory[0] = Some(Item::new("diamond_pickaxe",1));
        s.inventory[5] = Some(Item::new("cooked_chicken",1));
        s.inventory[11] = Some(Item::new("beef",3));
        s.inventory[12] = Some(Item::new("birch_log",1));
        s.inventory[36] = Some(Item::new("iron_boots",1));
        s.inventory[39] = Some(Item::new("iron_helmet",1));
        s.pos.y = -17.;
        w.ground = -17;
        for y in [4,5] { w.set(s.feet().offset(0,y,0),"stone"); }
        let n = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(n.b("deepMealBoards"),Some(true),"{n}");
        s.inventory[12] = None;
        let unfunded = next(&go(&s,&w,a.clone())).clone();
        assert_eq!(unfunded.s("kind"),Some("scout"),"{unfunded}");
        assert_ne!(unfunded.b("portalMeal"),Some(true));
        s.inventory[8] = Some(Item::new("birch_planks",6));
        let meal = next(&go(&s,&w,a)).clone();
        assert_eq!(meal.s("tool"),Some("furnace.smelt"),"{meal}");
        assert_eq!(meal.get("arguments").unwrap().i("count"),Some(1));
    }

    #[test]
    fn finished_armor_requires_handles_before_blind_diamond_descent() {
        let (mut s, mut w, a) = deep_armor_kit();
        s.inventory[36] = Some(Item::new("iron_boots", 1));
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        s.inventory[8] = None;
        s.inventory[11] = Some(Item::new("wooden_pickaxe", 1));
        s.inventory[5] = Some(Item::new("cooked_chicken", 2));
        s.food = 19;
        s.pos.y = 36.;
        w.ground = 36;
        for (slot, left) in [(0,196), (9,90), (11,56)] {
            let pick = s.inventory[slot].as_mut().unwrap();
            pick.damage = pick.max_damage - left;
        }
        let step = |s: &Snapshot, w: &GridWorld, a: Json| next(&go(s,w,a)).clone();
        for (id, count, need) in [("stick",1,true), ("oak_planks",1,true),
            ("stick",2,false), ("birch_planks",2,false), ("birch_log",1,false)] {
            s.inventory[8] = Some(Item::new(id,count));
            let n = step(&s,&w,a.clone());
            assert_eq!(n.b("returnForHandles") == Some(true), need, "{id}: {n}");
            let first = n.get("lookFor").and_then(Json::as_array)
                .and_then(|ids| ids.first()).and_then(Json::as_str);
            assert_eq!(first, Some(if need {"oak_log"} else {"diamond_ore"}), "{n}");
        }
        s.inventory[8] = None;
        let n = step(&s,&w,a.clone());
        assert_eq!(n.b("returnForHandles"), Some(true), "{n}");
        assert_eq!(n.get("lookFor"), Some(&Json::from(LOGS.to_vec())));
        for flag in ["freshWorld","creditsRun","fastStart","allowBreak","allowPlace","explore"] {
            let n = step(&s,&w,a.clone().with(flag,false));
            assert_ne!(n.b("returnForHandles"), Some(true), "{flag}: {n}");
        }
        let p = s.feet().offset(1,0,0);
        w.set(p,"diamond_ore");
        let ore = step(&s,&w,a.clone());
        assert_eq!(ore.get("observedAt"), Some(&Json::from(p.arr())), "{ore}");
        w.set(p,"air");
        s.on_fire = true;
        assert_eq!(step(&s,&w,a).s("kind"), Some("escape"));
    }

    #[test]
    fn short_stair_landing_does_not_force_a_partial_helmet_load() {
        let (mut s, mut w, a) = deep_armor_kit();
        w.ground = 28;
        s.pos.y = 28.;
        s.inventory[36] = Some(Item::new("iron_boots", 1));
        for (slot, id, count) in [(8,"oak_planks",2), (11,"birch_planks",1),
            (12,"stick",2), (13,"leaf_litter",2), (14,"raw_iron",5)]
        {
            s.inventory[slot] = Some(Item::new(id,count));
        }
        s.on_ground = false;
        let air = go(&s,&w,a.clone());
        assert_eq!(next(&air).b("settleIron"),Some(true),"{air}");
        assert!(next(&air).s("tool").is_none());
        s.on_fire = true;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("escape"));
        s.on_fire = false;
        s.on_ground = true;
        let dry = go(&s,&w,a.clone());
        assert_eq!(dry.s("stage"),Some("eyes"),"{dry}");
        s.inventory[15] = Some(Item::new("coal",1));
        let funded = go(&s,&w,a);
        assert_eq!(next(&funded).s("tool"),Some("furnace.smelt"),"{funded}");
        assert_eq!(next(&funded).get("arguments").unwrap().i("count"),Some(5));
    }

    #[test]
    fn armor_deferral_is_guarded_and_never_skips_usable_iron() {
        let (mut s,mut w,a) = deep_armor_kit();
        for flag in ["creditsRun","fastStart","freshWorld","allowPlace","allowBreak"] {
            let r=go(&s,&w,a.clone().with(flag,false));
            assert_eq!(r.s("stage"),Some("armor"),"{flag} {r}");
        }
        for slot in [1,2,4,37,38,40] {
            let mut short=s.clone();
            short.inventory[slot]=None;
            assert_ne!(go(&short,&w,a.clone()).s("stage"),Some("eyes"),"{slot}");
        }
        s.food=15;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("eat"));
        s.food=20;
        s.on_fire=true;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("escape"));
        s.on_fire=false;
        let q=s.feet().offset(1,0,0);
        w.set(q,"iron_ore");
        let ore=go(&s,&w,a.clone());
        assert_eq!(next(&ore).get("observedAt"),Some(&Json::from(q.arr())),"{ore}");
        w.set(q,"air");
        s.inventory[8]=None;
        assert_eq!(next(&go(&s,&w,a.clone())).b("returnForHandles"),Some(true));
        s.inventory[11]=Some(Item::new("iron_ingot",4));
        let boots=go(&s,&w,a);
        assert_eq!(next(&boots).s("recipe"),Some("minecraft:iron_boots"),"{boots}");
    }

    #[test]
    fn convert_birch_before_private_armor_load_and_protect_diamond_handles() {
        let (mut s,w,a)=deep_armor_kit();
        s.inventory[11]=Some(Item::new("raw_iron",4));
        s.inventory[12]=Some(Item::new("birch_log",1));
        let boards=go(&s,&w,a.clone());
        assert_eq!(next(&boards).s("recipe"),Some("minecraft:birch_planks"),"{boards}");
        s.inventory[12]=None;
        s.inventory[8]=Some(Item::new("birch_planks",6));
        let batch=go(&s,&w,a.clone());
        assert_eq!(next(&batch).get("arguments").unwrap().i("count"),Some(4),"{batch}");
        s.inventory[8]=Some(Item::new("birch_planks",2));
        assert_eq!(go(&s,&w,a.clone()).s("stage"),Some("eyes"));
        s.inventory[11]=Some(Item::new("raw_iron",8));
        s.inventory[12]=Some(Item::new("coal",1));
        let batch=go(&s,&w,a);
        assert_eq!(next(&batch).get("arguments").unwrap().i("count"),Some(8),"{batch}");
    }

    #[test]
    fn spent_lake_takes_a_lower_dry_trunk_before_spending_the_last_handles() {
        let (mut s, mut w, flags) = deep_armor_kit();
        s.inventory[0] = Some(Item::new("stick", 2));
        s.inventory[5] = Some(Item::new("cooked_porkchop", 1));
        s.inventory[8] = Some(Item::new("porkchop", 2));
        s.inventory[37] = None;
        s.food = 18;
        let f = s.feet();
        for x in -16..=16 {
            for z in -16..=-5 { w.set(f.offset(x, -1, z), "air"); }
        }
        let trunk = f.offset(-5, -1, -12);
        w.set(trunk.down(), "grass_block");
        w.set(trunk, "birch_log");
        w.set(trunk.up(), "birch_log");
        let p = go(&s, &w, flags.clone());
        let step = next(&p);
        assert_eq!(step.b("armorTimber"), Some(true), "{p}");
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        assert_eq!(step.get("observedAt"), Some(&Json::from(trunk.arr())));
        for reason in ["coal", "wet", "no-break", "hurt", "stocked"] {
            let (mut t, mut world, mut args) = (s.clone(), w.clone(), flags.clone());
            match reason {
                "coal" => world.set(f.offset(-1, 0, 0), "coal_ore"),
                "wet" => world.set(trunk.offset(1, 0, 0), "water"),
                "no-break" => args.set("allowBreak", false),
                "hurt" => t.hurt_time = 1,
                _ => t.inventory[11] = Some(Item::new("birch_log", 4)),
            }
            let p = go(&t, &world, args);
            assert_ne!(next(&p).b("armorTimber"), Some(true), "{reason}: {p}");
            if reason == "coal" { assert_eq!(next(&p).b("coalReserve"), Some(true), "{p}"); }
        }
    }

    #[test]
    fn unshielded_rebuild_batches_reachable_wood_for_gear_and_both_pick_tiers() {
        // Two surface departures after losing the initial kit. One had
        // two boards and six iron, the other a stone pick and one log.
        for stone in [false,true] {
            let (mut s,mut w,_) = deep_armor_kit();
            s.inventory[40] = None;
            s.inventory[4] = None;
            s.inventory[11] = Some(Item::new("iron_ingot", if stone {2} else {6}));
            if stone {
                s.inventory[0] = None;
                s.inventory[8] = None;
            } else {
                s.inventory[37] = None;
            }
            let branch = s.feet().offset(0,4,1);
            w.set(branch,"birch_log");
            let scout = Json::obj().with("kind","scout").with("finishIronLoad",true)
                .with("nearbyMatches",0).with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
            let check = |s:&Snapshot,w:&GridWorld,n:&Json,history:&EventStore| {
                let mut v = Survey::new(s,w);
                v.fast_credits = true;
                v.dig = true;
                v.pinned = true;
                v.can_cast = true;
                v.conventional_fuel(n,history)
            };
            let mut history = EventStore::new("rebuild".into());
            let enough = if stone {5} else {4};
            for logs in u32::from(stone)..enough {
                s.inventory[12] = (logs>0).then(||Item::new("birch_log",logs));
                let step = check(&s,&w,&scout,&history).unwrap();
                assert_eq!(step.get("observedAt"),Some(&Json::from(branch.arr())));
                assert_eq!(step.b("armorTimber"),Some(true));
                assert_eq!(step.b("noTerrainEdits"),Some(true));
                history.push("mission_step_started",0,step.clone());
                history.push("mission_step_verified",0,step);
            }
            s.inventory[12] = Some(Item::new("birch_log",enough));
            assert!(check(&s,&w,&scout,&history).is_none());
            // Even abundant coal cannot be used to craft a missing shield.
            s.inventory[12] = Some(Item::new("coal",3));
            let step = check(&s,&w,&scout,&history).unwrap();
            assert!(check(&s,&w,&scout.clone().with("nearbyMatches",1),&history).is_none());
            s.hurt_time=1;
            assert!(check(&s,&w,&scout,&history).is_none());
            s.hurt_time=0;
            let mut wet = w.clone();
            wet.set(branch.offset(0,-4,0),"water");
            assert!(check(&s,&wet,&scout,&history).is_none());
            for _ in 0..2 { history.push("mission_step_started",0,step.clone()); }
            assert!(check(&s,&w,&scout,&history).is_none());
        }
    }

    #[test]
    fn spent_lake_departure_preserves_the_last_handles_for_the_diamond_pick() {
        let (mut s, mut w, _) = deep_armor_kit();
        s.inventory[0] = Some(Item::new("beef", 3));
        s.inventory[5] = Some(Item::new("cooked_mutton", 1));
        s.inventory[8] = Some(Item::new("birch_log", 3));
        s.inventory[11] = Some(Item::new("leaf_litter", 4));
        s.inventory[37] = None;
        let p = s.feet().offset(1, 4, 0);
        w.set(p, "birch_log");
        let scout = Json::obj().with("kind", "scout").with("lookFor", vec!["iron_ore"])
            .with("nearbyMatches", 0);
        let check = |s: &Snapshot, w: &GridWorld, events: &EventStore, next: &Json| {
            let mut survey = Survey::new(s, w);
            survey.fast_credits = true;
            survey.dig = true;
            survey.can_cast = true;
            survey.pinned = true;
            survey.scan();
            survey.conventional_fuel(next, events)
        };
        let mut events = EventStore::new("fuel".into());
        let step = check(&s, &w, &events, &scout).unwrap();
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        assert_eq!(step.b("optionalTimber"), Some(true));
        assert!(check(&s, &w, &events, &scout.clone().with("nearbyMatches", 1)).is_none());
        s.inventory[8] = Some(Item::new("birch_log", 4));
        assert!(check(&s, &w, &events, &scout).is_none());
        s.inventory[8] = Some(Item::new("birch_log", 3));
        s.inventory[12] = Some(Item::new("coal", 1));
        assert!(check(&s, &w, &events, &scout).is_none());
        s.inventory[12] = None;
        w.set(s.feet().offset(-1,0,0), "coal_ore");
        let coal = check(&s, &w, &events, &scout).unwrap();
        assert_eq!(coal.b("coalReserve"), Some(true));
        events.push("mission_step_started", 0, coal);
        assert_eq!(check(&s, &w, &events, &scout), Some(step.clone()));
        for _ in 0..2 { events.push("mission_step_started", 0, step.clone()); }
        assert!(check(&s, &w, &events, &scout).is_none());
    }

    #[test]
    fn surface_armor_refill_is_local_and_bounded_after_each_confirmed_pickup() {
        let (mut s,mut w,a)=deep_armor_kit();
        s.inventory[11]=Some(Item::new("raw_iron",4));
        let p=s.feet().offset(1,0,0);
        w.set(p,"birch_log");
        let mut history=EventStore::new("qa".into());
        for logs in 1..=4 {
            s.inventory[12]=Some(Item::new("birch_log",logs));
            let pin = next(&plan(&s,&w,&history,&a)).clone();
            if logs==4 {
                assert_eq!(pin.s("recipe"),Some("minecraft:birch_planks"),"{pin}");
                break;
            }
            assert_eq!(pin.b("armorTimber"),Some(true),"{pin}");
            assert_eq!(pin.b("noTerrainEdits"),Some(true));
            history.push("mission_step_started",s.millis,pin.clone());
            history.push("mission_step_verified",s.millis,pin);
        }
    }

    #[test]
    fn last_board_waits_for_armor_fuel_and_the_recovered_log_pays_for_one_batch() {
        let mut s = snapshot(&[("iron_pickaxe",1),("iron_chestplate",1),("shield",1),
            ("crafting_table",1),("furnace",1),("birch_planks",1),("raw_iron",2),
            ("stone_axe",1),("cooked_porkchop",1),("cooked_chicken",1)]);
        s.integrated = true;
        s.recipes = vec![recipe("birch_planks",4,&["birch_log"],1,1)].into();
        let a = mining("dragon").with("freshWorld",true).with("creditsRun",true).with("surveyLakes",false);
        let mut w = GridWorld::flat();
        let see = |s: &Snapshot, w: &GridWorld| next(&go(s,w,a.clone())).clone();
        let step = see(&s,&w);
        assert_eq!(step.s("kind"),Some("scout"),"{step}");
        assert_eq!(step.b("optionalTimber"),Some(true));
        for flag in ["creditsRun","freshWorld","allowPlace"] {
            let original = go(&s,&w,a.clone().with(flag,false));
            assert_eq!(next(&original).s("kind"),Some("smelt"),"{flag} {original}");
        }
        let wall = s.feet().offset(1,0,0);
        w.set(wall, "coal_ore");
        let coal = see(&s,&w);
        assert_eq!(coal.get("observedAt"),Some(&Json::from(wall.arr())),"{coal}");
        assert_eq!(coal.b("noTerrainEdits"),Some(true));
        w.set(wall, "air");
        s.inventory[10] = Some(Item::new("iron_ingot",3));
        assert_eq!(see(&s,&w).s("kind"),Some("smelt"));
        s.inventory[10] = Some(Item::new("birch_log",1));
        let boards = see(&s,&w);
        assert_eq!(boards.s("recipe"),Some("minecraft:birch_planks"),"{boards}");
        s.inventory[10] = None;
        s.inventory[5] = Some(Item::new("birch_planks",5));
        let batch = see(&s,&w);
        assert_eq!(batch.get("arguments").unwrap().i("count"),Some(2),"{batch}");
    }

    #[test]
    fn conventional_armor_combines_two_one_ingot_deployments_without_burning_the_last_handles() {
        let mut s = snapshot(&[("iron_pickaxe",1),("iron_chestplate",1),("crafting_table",1),
            ("furnace",1),("raw_iron",2),("stick",2),("dark_oak_log",3),("shield",1),
            ("stone_axe",1),("porkchop",3)]);
        s.integrated=true;
        let a=mining("dragon").with("freshWorld",true).with("creditsRun",true).with("surveyLakes",false);
        let mut w=GridWorld::flat();
        let mut events=EventStore::new("armor".into());
        let p=s.feet().offset(-4,-1,0);
        w.set(p,"coal_ore");
        let fuel=next(&plan(&s,&w,&events,&a)).clone();
        assert_eq!(fuel.get("observedAt"),Some(&Json::from(p.arr())),"{fuel}");
        assert_eq!(fuel.b("armorFuel"),Some(true));
        for flag in ["creditsRun","freshWorld","allowPlace"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("armorFuel"),Some(true));
        }
        for (q,id) in [(p.down(),"air"),(p.offset(0,0,1),"water"),(p.up(),"sand"),(p,"air")] {
            let mut bad=w.clone();
            bad.set(q,id);
            assert_ne!(next(&go(&s,&bad,a.clone())).b("armorFuel"),Some(true),"{q:?} {id}");
        }
        events.push("mission_step_started",s.millis,fuel);
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("smelt"));
        s.inventory[10]=Some(Item::new("coal",1));
        let step=next(&plan(&s,&w,&events,&a)).clone();
        let args=step.get("arguments").unwrap();
        assert_eq!(args.s("fuel"),Some("minecraft:coal"),"{step}");
        assert_eq!(args.i("count"),Some(2));
    }

    #[test]
    fn emergency_armor_fuel_never_starts_a_scout_or_takes_wet_coal() {
        let (mut s, mut w, a) = underfunded_lake_departure();
        s.inventory[6] = Some(Item::new("raw_iron", 8));
        s.inventory[7] = None;
        s.inventory[8] = None;
        let f = s.feet();
        w.set(f.offset(5, 0, 0), "coal_ore");
        w.set(f.offset(1, 0, 0), "coal_ore");
        w.set(f.offset(1, 0, 1), "water");
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("furnace.smelt"));
        w.set(f.offset(1, 0, 1), "air");
        s.hurt_time = 1;
        assert_ne!(next(&go(&s, &w, a)).b("armorFuel"), Some(true));
    }

    #[test]
    fn iron_search_pins_one_adjacent_coal_when_timber_is_committed() {
        let (mut s, mut w, a) = underfunded_lake_departure();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "coal_ore");
        let mut events = EventStore::new("coal".into());
        let step = next(&plan(&s, &w, &events, &a)).clone();
        assert_eq!(step.b("coalReserve"), Some(true), "{step}");
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        let check = &step.get("verify").unwrap().as_array().unwrap()[0];
        assert_eq!(check.s("item"), Some("minecraft:coal"));
        assert_eq!(check.i("count"), Some(1));
        events.push("mission_step_started", 0, step);
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
        for id in ["coal", "charcoal", "coal_block", "dried_kelp_block"] {
            s.inventory[10] = Some(Item::new(id, 1));
            assert_ne!(next(&go(&s, &w, a.clone())).b("coalReserve"), Some(true));
        }
        s.inventory[10] = None;
        for flag in ["freshWorld", "fastStart", "allowPlace", "allowBreak", "pinnedGather", "surveyLakes"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(flag, false))).b("coalReserve"), Some(true));
        }
        w.set(p.offset(-2, 0, 0), "gravel");
        assert_eq!(next(&go(&s, &w, a.clone())).b("ignitionReserve"), Some(true));
        w.set(p.offset(-2, 0, 0), "air");
        s.inventory[7] = Some(Item::new("acacia_log", 4));
        assert_ne!(next(&go(&s, &w, a)).b("coalReserve"), Some(true));
    }

    #[test]
    fn reserve_rejects_wet_buried_falling_or_underfoot_coal() {
        let (s, mut w, a) = underfunded_lake_departure();
        let f = s.feet();
        let p = f.offset(0, 0, -1);
        w.set(p, "deepslate_coal_ore");
        assert_eq!(next(&go(&s, &w, a.clone())).b("coalReserve"), Some(true));
        for (q, id) in [(p.up(), "sand"), (p.down(), "air"), (p.offset(1, 0, 0), "water"),
                        (p.offset(0, 0, -1), "lava")] {
            let mut unsafe_world = w.clone();
            unsafe_world.set(q, id);
            assert_ne!(next(&go(&s, &unsafe_world, a.clone())).b("coalReserve"), Some(true));
        }
        w.set(p, "stone");
        w.set(f.down(), "coal_ore");
        w.set(p.offset(0, 0, -1), "coal_ore");
        assert_ne!(next(&go(&s, &w, a)).b("coalReserve"), Some(true));
    }

    #[test]
    fn ready_coal_preserves_shield_boards_on_a_short_iron_load() {
        let (mut s, w, _) = underfunded_lake_departure();
        s.inventory[7] = Some(Item::new("coal", 1));
        s.inventory[8] = Some(Item::new("acacia_planks", 6));
        let mut survey = Survey::new(&s, &w);
        survey.fast_start = true;
        survey.survey_lakes = true;
        let mut job = survey.smelt_job("raw_iron", "iron_ingot", 1, Some(normalize("acacia_planks")));
        survey.reserve_handles(&mut job);
        assert_eq!(job.get("arguments").unwrap().s("fuel"), Some("minecraft:coal"));
    }

    #[test]
    fn lean_iron_uses_meal_first_only_after_recovery_and_before_shield_funding() {
        let (mut s, w, a) = underfunded_lake_departure();
        let a = a.with("creditsRun", true);
        s.integrated = true;
        s.health = 15.999998;
        s.food = 19;
        s.inventory[2] = Some(Item::new("porkchop", 4));
        s.inventory[6] = Some(Item::new("raw_iron", 2));
        s.inventory[8] = Some(Item::new("acacia_planks", 1));
        s.inventory[9] = Some(Item::new("coal", 1));
        let p = go(&s, &w, a.clone());
        assert_eq!(next(&p).s("tool"), Some("player.eat"), "{p}");
        s.food = 20;
        s.health = 18.;
        s.inventory[2] = Some(Item::new("porkchop", 3));
        let p = go(&s, &w, a.clone());
        let step = next(&p);
        assert_eq!(step.b("ironKitchen"), Some(true), "{p}");
        assert_eq!(step.get("arguments").unwrap().i("ironAfterMeal"), Some(2));
        assert_eq!(step.get("verify").unwrap().as_array().unwrap().len(), 2);
        for reason in ["wounded", "hit", "no_slack", "shield", "not_fresh"] {
            let mut t = s.clone();
            let mut flags = a.clone();
            match reason {
                "wounded" => t.health = 11.,
                "hit" => t.hurt_time = 3,
                "no_slack" => t.inventory[6] = Some(Item::new("raw_iron", 5)),
                "shield" => t.inventory[8] = Some(Item::new("acacia_planks", 6)),
                _ => flags.set("freshWorld", false),
            }
            let p = go(&t, &w, flags);
            assert_ne!(next(&p).b("ironKitchen"), Some(true), "{reason}: {p}");
        }
    }

    #[test]
    fn short_timber_keeps_small_veins_until_armor_or_a_funded_shield() {
        let (mut s,mut w,a) = underfunded_lake_departure();
        for (ingots,raw) in [(0,1),(1,2),(3,4)] {
            s.inventory[6] = Some(Item::new("raw_iron",raw));
            s.inventory[9] = (ingots>0).then(||Item::new("iron_ingot",ingots));
            let p = go(&s,&w,a.clone());
            assert_eq!(next(&p).get("lookFor"),Some(&Json::from(vec!["iron_ore","deepslate_iron_ore"])),"{p}");
        }
        w.set(BlockPos::new(2,64,0),"iron_ore");
        assert_eq!(next(&go(&s,&w,a.clone())).s("tool"),Some("baritone.mine"));
        w.set(BlockPos::new(2,64,0),"air");
        s.inventory[6] = Some(Item::new("raw_iron",5));
        // Reaching eight total now unlocks armor. Convert the spare log to
        // finish the entire load without a partial furnace deployment.
        assert_eq!(next(&go(&s,&w,a.clone())).get("arguments").unwrap().s("item"),Some("minecraft:acacia_planks"));
        s.inventory[7] = None;
        s.inventory[8] = Some(Item::new("acacia_planks",7));
        assert_eq!(next(&go(&s,&w,a.clone())).s("tool"),Some("furnace.smelt"));
        s.inventory[6] = Some(Item::new("raw_iron",2));
        s.inventory[8] = Some(Item::new("acacia_planks",16));
        assert_eq!(next(&go(&s,&w,a.clone())).get("arguments").unwrap().s("item"),Some("minecraft:shield"));
        s.inventory[8] = Some(Item::new("acacia_planks",3));
        for flag in ["freshWorld","fastStart"] {
            assert_eq!(next(&go(&s,&w,a.clone().with(flag,false))).s("tool"),Some("furnace.smelt"));
        }
    }

    #[test]
    fn last_handles_and_a_mixed_sheep_meal_favor_local_timber_over_an_unusable_ingot() {
        let (mut s, mut w, a) = underfunded_lake_departure();
        s.inventory[2] = Some(Item::new("cooked_mutton", 1));
        s.inventory[6] = None;
        s.inventory[7] = Some(Item::new("mutton", 1));
        s.inventory[8] = None;
        let scout = go(&s, &w, a.clone());
        assert_eq!(next(&scout).s("kind"), Some("scout"), "{scout}");
        let root = s.feet().offset(7, 0, 1);
        w.set(root.down(), "grass_block");
        w.set(root, "acacia_log");
        w.set(root.up(), "acacia_log");
        for ore in [0, 1] {
            s.inventory[6] = (ore > 0).then(|| Item::new("raw_iron", ore));
            let p = go(&s, &w, a.clone());
            assert_eq!(next(&p).b("departureSupply"), Some(true), "{p}");
            assert_eq!(next(&p).get("observedAt"), Some(&Json::from(root.arr())));
            assert_eq!(next(&p).b("noTerrainEdits"), Some(true));
        }
        let mut vein = w.clone();
        let iron = s.feet().offset(2, 0, 0);
        vein.set(iron, "iron_ore");
        let p = go(&s, &vein, a.clone());
        assert_eq!(next(&p).get("observedAt"), Some(&Json::from(iron.arr())), "{p}");
        // No second approach after one log, no reliance on unsafe meat.
        s.inventory[6] = None;
        s.inventory[8] = Some(Item::new("acacia_log", 1));
        assert_ne!(next(&go(&s, &w, a.clone())).b("departureSupply"), Some(true));
        s.inventory[8] = None;
        s.inventory[7] = Some(Item::new("chicken", 1));
        assert_ne!(next(&go(&s, &w, a)).b("departureSupply"), Some(true));
    }

    #[test]
    fn equipped_iron_scout_takes_only_the_missing_fuel_from_a_branch() {
        let (mut s, mut w, _) = underfunded_lake_departure();
        s.integrated = true;
        s.block_reach = 4.5;
        s.inventory[6] = Some(Item::new("shield", 1));
        s.inventory[7] = Some(Item::new("iron_chestplate", 1));
        s.inventory[8] = Some(Item::new("acacia_planks", 2));
        let p = s.feet().offset(1, 4, 1);
        w.set(p, "acacia_log");
        let departure = |s: &Snapshot| {
            let mut survey = Survey::new(s, &w);
            survey.pinned = true;
            survey.dig = true;
            survey.fast_start = true;
            survey.fast_credits = true;
            survey.survey_lakes = true;
            survey.can_cast = true;
            survey.departure(&Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]))
        };
        let step = departure(&s).unwrap();
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        assert_eq!(step.b("optionalTimber"), Some(true));
        // Seven cold ingots need five planks. Existing handles cover the pick.
        s.inventory[8] = Some(Item::new("acacia_planks", 5));
        assert!(departure(&s).is_none());
        s.inventory[8] = Some(Item::new("acacia_planks", 2));
        s.inventory[9] = Some(Item::new("coal", 1));
        assert!(departure(&s).is_none());
    }

    #[test]
    fn first_kitchen_can_take_a_dry_trunk_before_digging_for_stone() {
        let mut s = snapshot(&[("stone_pickaxe",1),("crafting_table",1),("stone_axe",1),
            ("oak_log",1),("oak_planks",1),("stick",2),("porkchop",2),("wooden_pickaxe",1)]);
        s.integrated = true;
        s.recipes = vec![recipe("oak_planks",4,&["oak_log"],1,1),
            recipe("furnace",1,&["cobblestone";8],3,3)].into();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut w = GridWorld::flat();
        for x in -10..=10 {
            for z in -10..=10 {
                for y in 60..64 { w.set(BlockPos::new(x,y,z),"dirt"); }
            }
        }
        let root = s.feet().offset(7,0,1);
        w.set(root,"oak_log");
        w.set(root.up(),"oak_log");
        let p = go(&s,&w,a.clone());
        let step = next(&p);
        assert_eq!(step.b("optionalTimber"),Some(true),"{p}");
        assert_eq!(step.b("noTerrainEdits"),Some(true));
        assert_eq!(step.get("observedAt"),Some(&Json::from(root.arr())));
        for reason in ["funded","not_fresh","not_full","gap","direct_stone"] {
            let mut t = s.clone();
            let mut world = w.clone();
            let mut flags = a.clone();
            match reason {
                "funded" => t.inventory[3] = Some(Item::new("oak_log",5)),
                "not_fresh" => flags.set("freshWorld",false),
                "not_full" => t.food = 17,
                "gap" => for z in -10..=10 { world.set(BlockPos::new(4,63,z),"water"); },
                "direct_stone" => world.set(t.feet().offset(1,0,0),"stone"),
                _ => unreachable!(),
            }
            let p = go(&t,&world,flags);
            assert_ne!(next(&p).b("optionalTimber"),Some(true),"{reason}: {p}");
        }
    }

    #[test]
    fn single_pork_kitchen_reserves_shield_wood_across_both_cold_iron_loads() {
        let mut s = snapshot(&[("stone_pickaxe",1),("crafting_table",1),("stone_axe",1),
            ("oak_log",3),("oak_planks",1),("stick",2),("porkchop",1),("wooden_pickaxe",1)]);
        s.integrated = true;
        s.block_reach = 4.5;
        s.recipes = vec![recipe("oak_planks",4,&["oak_log"],1,1),
            recipe("furnace",1,&["cobblestone";8],3,3)].into();
        let a = mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut w = GridWorld::flat();
        for x in -6..=6 {
            for z in -6..=6 {
                for y in 58..64 { w.set(BlockPos::new(x,y,z),"dirt"); }
            }
        }
        let root = s.feet().offset(12,1,0);
        for x in 9..=13 { w.set(s.feet().offset(x,0,0),"grass_block"); }
        w.set(root,"oak_log");
        w.set(root.up(),"oak_log");
        for logs in [3,4,5] {
            s.inventory[3] = Some(Item::new("oak_log",logs));
            let p = go(&s,&w,a.clone());
            let step = next(&p);
            assert_eq!(step.b("optionalTimber")==Some(true),logs < 5,"{p}");
            if logs < 5 {
                assert_eq!(step.b("noTerrainEdits"),Some(true));
                assert_eq!(step.get("observedAt"),Some(&Json::from(root.arr())));
            }
        }
        s.inventory[3] = Some(Item::new("oak_log",3));
        for reason in ["dropped", "coal", "gap", "occluded", "not_full", "not_solo", "stone"] {
            let mut t=s.clone();
            let mut world=w.clone();
            match reason {
                "dropped" => t.inventory[6] = None,
                "coal" => t.inventory[8] = Some(Item::new("coal",1)),
                "gap" => for z in -16..=16 { world.set(t.feet().offset(6,-1,z),"water"); },
                "occluded" => for h in 1..4 { world.set(t.feet().offset(6,h,0),"stone"); },
                "not_full" => t.food = 17,
                "not_solo" => t.integrated = false,
                "stone" => world.set(t.feet().offset(1,0,0),"stone"),
                _ => unreachable!(),
            }
            let p=go(&t,&world,a.clone());
            assert_ne!(next(&p).b("optionalTimber"),Some(true),"{reason}: {p}");
        }
    }

    #[test]
    fn first_hunt_takes_a_visible_trunk_before_an_unfunded_iron_descent() {
        let (mut s, mut w, a) = underfunded_lake_departure();
        s.integrated = true;
        s.inventory[2] = Some(Item::new("porkchop", 3));
        s.inventory[5] = None;
        s.inventory[6] = None;
        s.inventory[8] = Some(Item::new("acacia_planks", 1));
        let a = a.with("creditsRun", true);
        let root = s.feet().offset(-3, 0, -13);
        w.set(root.down(), "grass_block");
        w.set(root, "acacia_log");
        w.set(root.up(), "acacia_log");
        let p = go(&s, &w, a.clone());
        assert_eq!(next(&p).b("departureSupply"), Some(true), "{p}");
        assert_eq!(next(&p).get("observedAt"), Some(&Json::from(root.arr())));
        assert_eq!(next(&p).b("noTerrainEdits"), Some(true));
        // A buried match that produced no executable route should not
        // suppress this stop. A directly harvestable vein still wins.
        let scout = Json::obj().with("kind", "scout").with("nearbyMatches", 2)
            .with("lookFor", vec!["iron_ore", "deepslate_iron_ore"]);
        let check = |s: &Snapshot, w: &GridWorld| {
            let mut survey = Survey::new(s, w);
            survey.pinned = true;
            survey.fast_start = true;
            survey.fast_credits = true;
            survey.dig = true;
            survey.can_cast = true;
            survey.survey_lakes = true;
            survey.departure(&scout)
        };
        assert_eq!(check(&s, &w).unwrap().b("optionalTimber"), Some(true));
        for reason in ["blocked", "water", "coal", "hungry", "chicken", "funded", "hit"] {
            let mut t = s.clone();
            let mut world = w.clone();
            match reason {
                "blocked" => world.set(s.feet().offset(-1, 1, -5), "stone"),
                "water" => world.set(root.offset(1, 0, 0), "water"),
                "coal" => t.inventory[9] = Some(Item::new("coal", 1)),
                "hungry" => t.food = 18,
                "chicken" => t.inventory[2] = Some(Item::new("chicken", 5)),
                "funded" => t.inventory[7] = Some(Item::new("acacia_log", 4)),
                "hit" => t.hurt_time = 3,
                _ => unreachable!(),
            }
            assert!(check(&t, &world).is_none(), "{reason}");
        }
        w.set(s.feet().offset(1, 0, 0), "iron_ore");
        let ore = go(&s, &w, a);
        assert_eq!(next(&ore).get("observedAt"), Some(&Json::from(s.feet().offset(1, 0, 0).arr())), "{ore}");
    }

    #[test]
    fn uncooked_pork_reserve_holds_two_ore_until_an_armor_load() {
        let (mut s, w, a) = underfunded_lake_departure();
        s.integrated = true;
        s.inventory[2] = Some(Item::new("porkchop", 3));
        s.inventory[6] = Some(Item::new("raw_iron", 2));
        s.inventory[8] = Some(Item::new("acacia_planks", 1));
        let a = a.with("creditsRun", true);
        let p = go(&s, &w, a.clone());
        assert_eq!(next(&p).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])), "{p}");
        s.inventory[6] = Some(Item::new("raw_iron", 8));
        let p = go(&s, &w, a);
        assert_ne!(next(&p).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])), "{p}");
    }

    #[test]
    fn iron_departure_secures_a_visible_dry_trunk_without_terrain_edits() {
        let (mut s,mut w,a) = underfunded_lake_departure();
        let root = s.feet().offset(7,0,1);
        w.set(root.down(),"grass_block");
        w.set(root,"acacia_log");
        w.set(root.up(),"acacia_log");
        let plan1 = go(&s,&w,a.clone());
        let step = next(&plan1);
        assert_eq!(step.b("noTerrainEdits"),Some(true),"{plan1}");
        assert_eq!(step.b("departureSupply"),Some(true));
        assert_eq!(step.get("observedAt"),Some(&Json::from(root.arr())));
        assert_eq!(step.get("verify").unwrap().as_array().unwrap()[0].i("count"),Some(2));
        let mut events = EventStore::new("departure".into());
        events.push("mission_ended",0,Json::obj().with("next",step.clone()));
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("scout"));
        for hazard in ["water","lava"] {
            let mut wet = w.clone();
            wet.set(root.offset(1,0,0),hazard);
            assert_eq!(next(&go(&s,&wet,a.clone())).s("kind"),Some("scout"));
        }
        let mut gap = w.clone();
        for z in -10..=10 {
            gap.set(BlockPos::new(4,63,z),"water");
        }
        assert_eq!(next(&go(&s,&gap,a.clone())).s("kind"),Some("scout"));
        let mut blocked = w.clone();
        blocked.set(s.feet().offset(2,1,0),"stone");
        assert_eq!(next(&go(&s,&blocked,a.clone())).s("kind"),Some("scout"));
        s.inventory[7] = Some(Item::new("acacia_log",4));
        assert_eq!(next(&go(&s,&w,a)).s("tool"),Some("furnace.smelt"));
    }

    #[test]
    fn first_small_vein_funds_a_shield_then_batches_the_chestplate_without_extra_ore() {
        let mut s = snapshot(&[
            ("stone_pickaxe", 1), ("stone_axe", 1), ("cooked_porkchop", 1),
            ("iron_ingot", 2), ("crafting_table", 1), ("furnace", 1), ("coal", 2),
            ("oak_planks", 3), ("oak_log", 7), ("cobblestone", 27), ("stick", 2),
        ]);
        s.recipes = vec![
            recipe("oak_planks", 4, &["oak_log"], 0, 0),
            recipe("shield", 1, &["oak_planks", "oak_planks", "oak_planks", "oak_planks",
                "oak_planks", "oak_planks", "iron_ingot"], 3, 3),
        ].into();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        let mut w = GridWorld::flat();
        let craft = |s: &Snapshot, id: &str| {
            let plan = go(s, &w, a.clone());
            assert_eq!(plan.s("stage"), Some("combat"), "{plan}");
            assert_eq!(next(&plan).get("arguments").unwrap().s("item"), Some(id));
        };
        let mut scarce = s.clone();
        scarce.inventory[6] = None;
        scarce.inventory[8] = None;
        for n in [1, 6, 13] {
            scarce.inventory[7] = Some(Item::new("oak_planks", n));
            let shortage = go(&scarce, &w, a.clone());
            assert_eq!(next(&shortage).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])), "{shortage}");
        }
        craft(&s, "minecraft:oak_planks");
        s.inventory[7] = Some(Item::new("oak_planks", 7));
        craft(&s, "minecraft:shield");
        s.inventory[3] = Some(Item::new("iron_ingot", 1));
        s.inventory[7] = Some(Item::new("oak_planks", 1));
        s.inventory[11] = Some(Item::new("shield", 1));
        s.inventory[12] = Some(Item::new("raw_iron", 4));
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])), "{plan}");
        w.set(BlockPos::new(2, 64, 0), "iron_ore");
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("gather"));
        w.set(BlockPos::new(2, 64, 0), "air");
        for flag in ["fastStart", "freshWorld"] {
            assert_eq!(next(&go(&s, &w, a.clone().with(flag, false))).s("tool"), Some("furnace.smelt"));
        }
        s.inventory[12] = Some(Item::new("raw_iron", 7));
        let ready = go(&s, &w, a);
        assert_eq!(next(&ready).s("tool"), Some("furnace.smelt"), "{ready}");
        assert_eq!(next(&ready).get("arguments").unwrap().i("count"), Some(7));
    }

    #[test]
    fn diamond_upgrade_keeps_the_funded_ignition_handoff() {
        let mut s = lake_runner();
        s.integrated = true;
        for (n, id) in ["diamond_pickaxe", "bucket", "water_bucket", "iron_ingot", "flint"].iter().enumerate() {
            s.inventory[12+n] = Some(Item::new(*id, 1));
        }
        let w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld", true).with("creditsRun", true).with("recoverIgnition", true);
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).s("kind"), Some("finish_ignition"), "{plan}");
        for key in ["freshWorld", "recoverIgnition", "speedcast", "creditsRun"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(key, false))).s("kind"), Some("finish_ignition"));
        }
    }

    #[test]
    fn exhausted_ore_scout_reports_banks_then_repins_from_the_new_lip() {
        let mut s = lake_runner();
        s.integrated = true;
        s.block_reach = 4.5;
        for (i, id) in ["bucket", "water_bucket", "iron_ingot", "furnace", "coal"].into_iter().enumerate() {
            s.inventory[12+i] = Some(Item::new(id, 1));
        }
        let mut w = GridWorld::flat();
        let p = s.feet().offset(5, -1, 0);
        let a = mining("dragon").with("freshWorld", true).with("creditsRun", true).with("recoverIgnition", true);
        let barren = go(&s, &w, a.clone());
        assert!(next(&barren).get("ignitionBanks").is_none());
        w.set(p, "gravel");
        let scout = go(&s, &w, a.clone());
        assert_eq!(next(&scout).get("ignitionBanks"), Some(&Json::from(vec![p.arr()])), "{scout}");
        assert_eq!(next(&scout).s("kind"), Some("scout"));
        s.pos = p.offset(-1, 1, 0).bottom_center();
        let gather = go(&s, &w, a.clone());
        assert_eq!(next(&gather).get("observedAt"), Some(&Json::from(p.arr())), "{gather}");
        assert_eq!(next(&gather).b("noTerrainEdits"), Some(true));
        assert_eq!(next(&gather).b("recoverIgnition"), Some(true));
        w.set(p, "water");
        assert_ne!(next(&go(&s, &w, a)).b("ignitionReserve"), Some(true));
    }

    #[test]
    fn exhausted_kit_takes_a_local_trial_then_yields_only_on_inventory_receipt() {
        let mut s=lake_runner();
        s.integrated=true;
        s.inventory[12]=Some(Item::new("bucket",1));
        s.inventory[13]=Some(Item::new("water_bucket",1));
        s.inventory[14]=Some(Item::new("iron_ingot",1));
        let mut w=GridWorld::flat();
        let p=s.feet().offset(1,0,0);
        w.set(p,"gravel");
        let mut events=EventStore::new("qa".into());
        let a=mining("dragon").with("creditsRun",true).with("recoverIgnition",true);
        let ask=|s:&Snapshot,events:&EventStore,a:&Json,kind:&str|{
            let mut survey=Survey::new(s,&w);
            survey.can_cast=true;
            survey.speedcast=true;
            survey.pinned=true;
            survey.dig=true;
            survey.recover_ignition(&Json::obj().with("kind",kind),a,events)
        };
        assert!(ask(&s,&events,&a.clone().with("recoverIgnition",false),"scout").is_none());
        assert!(ask(&s,&events,&a,"gather").is_none());
        let trial=ask(&s,&events,&a,"forage").unwrap();
        assert_eq!(trial.b("noTerrainEdits"),Some(true));
        assert_eq!(trial.get("observedAt"),Some(&Json::from(p.arr())));
        events.push("mission_step_started",0,trial);
        assert!(ask(&s,&events,&a,"scout").is_none());
        for item in ["flint","gravel"] {
            s.inventory[15]=Some(Item::new(item,1));
            assert_eq!(ask(&s,&events,&a,"craft").unwrap().s("kind"),Some("finish_ignition"));
        }
    }

    #[test]
    fn return_for_handles_replaces_only_an_unfunded_blind_ore_trip() {
        let mut s=lake_runner();
        s.integrated=true;
        s.inventory[11]=None;
        let mut w=GridWorld::flat();
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true).with("returnForHandles",true);
        let planned=go(&s,&w,a.clone());
        assert_eq!(next(&planned).b("returnForHandles"),Some(true),"{planned}");
        assert_eq!(next(&planned).get("lookFor"),Some(&Json::from(LOGS.to_vec())));
        s.inventory[11]=Some(Item::new("stick",2));
        assert_ne!(next(&go(&s,&w,a.clone())).b("returnForHandles"),Some(true));
        s.inventory[11]=None;
        w.set(s.feet().offset(1,0,0),"iron_ore");
        let local=go(&s,&w,a);
        assert_eq!(next(&local).s("kind"),Some("gather"),"{local}");
        assert_ne!(next(&local).b("returnForHandles"),Some(true));
    }

    #[test]
    fn latched_handle_return_keeps_a_sealed_pillar_out_of_buried_iron() {
        let mut s = lake_runner();
        s.integrated = true;
        s.inventory[11] = None;
        let mut w = GridWorld::flat();
        let p = s.feet();
        for x in -3..=3 {
            for z in -3..=3 {
                for y in 0..=4 {
                    if (x,z) != (0,0) || y >= 2 { w.set(p.offset(x,y,z), "stone"); }
                }
            }
        }
        w.set(p.offset(2,0,0), "iron_ore");
        let a = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("surveyLakes", true).with("creditsRun", true);
        let ordinary = go(&s, &w, a.clone());
        assert_eq!(next(&ordinary).s("kind"), Some("gather"), "{ordinary}");
        let returning = a.with("returnForHandles", true);
        let retreat = go(&s, &w, returning.clone());
        assert_eq!(next(&retreat).b("returnForHandles"), Some(true), "{retreat}");
        assert_eq!(next(&retreat).get("lookFor"), Some(&Json::from(LOGS.to_vec())));
        w.set(p.offset(1,0,0), "iron_ore");
        let adjacent = go(&s, &w, returning.clone());
        assert_eq!(next(&adjacent).b("returnForHandles"), Some(true), "{adjacent}");
        w.set(p.offset(-1,0,0), "air");
        w.set(p.offset(-1,1,0), "air");
        let gallery = go(&s, &w, returning);
        assert_eq!(next(&gallery).s("kind"), Some("gather"), "{gallery}");
    }

    #[test]
    fn dry_bank_pins_only_a_reachable_cap_and_keeps_the_return_step() {
        let mut s = lake_runner();
        s.block_reach = 4.5;
        let a = mining("dragon").with("freshWorld", true).with("surveyLakes", true).with("fastStart", true);
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let p = s.feet().offset(x,-1,z);
            let mut w = GridWorld::flat();
            w.set(p, "gravel");
            w.set(p.down(), "gravel");
            let route = go(&s, &w, a.clone());
            let trial = next(&route);
            assert_eq!(trial.b("gravelCap"), Some(true), "{route}");
            assert_eq!(trial.get("observedAt"), Some(&Json::from(p.arr())));
            assert_eq!(trial.b("noTerrainEdits"), Some(true));
            assert_eq!(trial.b("ignitionReserve"), Some(true));
            for (q, id) in [(p.up(), "dirt"), (p.down().down(), "air"), (p.down().down(), "sand"),
                (p.down().down(), "lava"), (s.feet().down(),"gravel"), (p.offset(x,0,z), "water"),
                (p.up().up(), "gravel"), (s.feet().up().up(), "stone")] {
                let mut bad = w.clone();
                bad.set(q, id);
                let mut survey = Survey::new(&s,&bad);
                survey.pinned = true;
                survey.dig = true;
                assert!(!survey.exposed_gravel_cap(p), "{q:?} {id}");
            }
            for flag in ["pinnedGather", "allowBreak"] {
                assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("gravelCap"), Some(true));
            }
        }
    }

    #[test]
    fn mine_trip_saves_one_exposed_gravel_roll_without_displacing_ore() {
        let mut s = lake_runner();
        let mut w = GridWorld::flat();
        let a = mining("dragon").with("freshWorld", true).with("surveyLakes", true).with("fastStart", true);
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "gravel");
        let mut events = EventStore::new("reserve".into());
        let trial = next(&plan(&s, &w, &events, &a)).clone();
        assert_eq!(trial.b("ignitionReserve"), Some(true), "{trial}");
        assert_eq!(trial.b("noTerrainEdits"), Some(true));
        assert_eq!(trial.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(trial.get("verify").unwrap().as_array().unwrap()[0].s("block"), Some("air"));
        events.push("mission_step_started", 0, trial);
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
        for id in ["gravel", "flint", "flint_and_steel"] {
            s.inventory[12] = Some(Item::new(id, 1));
            assert_ne!(next(&go(&s, &w, a.clone())).b("ignitionReserve"), Some(true));
        }
        s.inventory[12] = None;
        for flag in ["freshWorld", "allowPlace", "allowBreak", "pinnedGather", "surveyLakes"] {
            assert_ne!(next(&go(&s, &w, a.clone().with(flag, false))).b("ignitionReserve"), Some(true));
        }
        w.set(p.offset(0, 0, 1), "water");
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        w.set(p.offset(0, 0, 1), "air");
        w.set(p.up(), "sand");
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        w.set(p.up(), "air");
        let ore = s.feet().offset(-1, 0, 0);
        w.set(ore, "iron_ore");
        assert_eq!(next(&go(&s, &w, a.clone())).get("observedAt"), Some(&Json::from(ore.arr())));
        w.set(ore, "air");
        w.set(p, "air");
        w.set(p.down(), "gravel");
        let low = go(&s, &w, a.clone());
        assert_eq!(next(&low).get("observedAt"), Some(&Json::from(p.down().arr())), "{low}");
        w.set(p.down(), "stone");
        w.set(s.feet().down(), "gravel");
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("scout"));
    }

    #[test]
    fn blind_iron_scout_saves_a_visible_roll_across_one_dry_step_only() {
        let mut s = lake_runner();
        s.integrated = true;
        s.block_reach = 4.5;
        let a = mining("dragon").with("freshWorld", true).with("surveyLakes", true).with("fastStart", true);
        let f = s.feet();
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let via = f.offset(x,0,z);
            for target in [via.offset(x,0,z), via.offset(-z,0,x)] {
                let mut w = GridWorld::flat();
                w.set(target, "gravel");
                let route = go(&s,&w,a.clone());
                assert_eq!(next(&route).b("ignitionReserve"), Some(true), "{route}");
                assert_eq!(next(&route).b("noTerrainEdits"), Some(true));
                assert_eq!(next(&route).get("observedAt"), Some(&Json::from(target.arr())));
                for (at,id) in [(via,"stone"),(via.up(),"stone"),(via.down(),"sand"),
                    (via.down(),"air"),(target.up(),"water"),(target.down(),"gravel"),
                    (target.offset(x,0,z),"lava"),(target.offset(x,0,z),"water")] {
                    let mut bad = w.clone();
                    bad.set(at,id);
                    assert_ne!(next(&go(&s,&bad,a.clone())).b("ignitionReserve"), Some(true), "{at:?} {id}");
                }
                let mut stocked = s.clone();
                stocked.inventory[12] = Some(Item::new("gravel",1));
                assert_ne!(next(&go(&stocked,&w,a.clone())).b("ignitionReserve"), Some(true));
                let ore = f.offset(-x,0,-z);
                w.set(ore,"iron_ore");
                assert_eq!(next(&go(&s,&w,a.clone())).get("observedAt"), Some(&Json::from(ore.arr())));
            }
        }
    }

    #[test]
    fn defended_fast_start_carries_small_finds_only_until_a_bucket_or_final_payment() {
        let mut s = lake_runner();
        s.inventory[12] = Some(Item::new("raw_iron", 1));
        s.inventory[13] = Some(Item::new("furnace", 1));
        s.inventory[14] = Some(Item::new("coal", 1));
        s.inventory[15] = Some(Item::new("iron_ingot", 1));
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        let mut w = GridWorld::flat();
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).s("kind"), Some("scout"), "{plan}");
        assert_eq!(next(&plan).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])));
        w.set(BlockPos::new(2, 64, 0), "iron_ore");
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("gather"));
        w.set(BlockPos::new(2, 64, 0), "air");
        s.inventory[12] = Some(Item::new("raw_iron", 2));
        assert_eq!(next(&go(&s, &w, a.clone())).get("arguments").unwrap().i("count"), Some(2));
        s.inventory[12] = Some(Item::new("raw_iron", 1));
        s.inventory[15] = None;
        s.inventory[7] = None;
        let shield = go(&s, &w, a.clone());
        assert_eq!(shield.s("stage"), Some("combat"));
        assert_eq!(next(&shield).s("tool"), Some("furnace.smelt"));
        s.inventory[7] = Some(Item::new("shield", 1));
        s.inventory[16] = Some(Item::new("bucket", 2));
        assert_eq!(next(&go(&s, &w, a)).s("tool"), Some("furnace.smelt"));
    }

    #[test]
    fn exposed_stair_wall_wins_over_hollow_gravel_and_preserves_the_return() {
        let mut s = lake_runner();
        s.block_reach = 4.5;
        let a = mining("dragon").with("freshWorld", true).with("surveyLakes", true).with("fastStart", true);
        let mut w = GridWorld::flat();
        let f = s.feet();
        let hollow = f.offset(-1,0,0);
        let wall = f.offset(1,0,0);
        w.set(hollow, "gravel");
        w.set(hollow.down(), "air");
        w.set(wall, "gravel");
        w.set(wall.down(), "gravel");
        w.set(wall.up(), "stone");
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).get("observedAt"), Some(&Json::from(wall.arr())), "{plan}");
        assert_eq!(next(&plan).b("noTerrainEdits"), Some(true));
        for (q, id) in [(wall.down().down(),"air"), (wall.up(),"sand"), (wall.offset(1,0,0),"water")] {
            let mut bad = w.clone();
            bad.set(q,id);
            assert_ne!(next(&go(&s,&bad,a.clone())).b("ignitionReserve"), Some(true));
        }
        s.inventory[12] = Some(Item::new("bucket",2));
        s.inventory[13] = Some(Item::new("iron_ingot",1));
        let check = |w: &GridWorld| {
            let mut survey = Survey::new(&s,w);
            survey.dig = true;
            survey.pinned = true;
            survey.can_cast = true;
            survey.survey_lakes = true;
            let original = survey.need("flint",1);
            survey.ignition_reserve(&original, &EventStore::new("qa".into()))
        };
        assert_eq!(check(&w).unwrap().b("forFlint"), Some(true));
        w.set(wall.up(),"air");
        assert!(check(&w).is_none());
    }

    #[test]
    fn funded_bucket_carries_two_ore_into_final_lake_batch_only_when_ready() {
        let mut s = lake_runner();
        s.integrated = true;
        s.inventory[12] = Some(Item::new("raw_iron", 2));
        s.inventory[13] = Some(Item::new("furnace", 1));
        s.inventory[14] = Some(Item::new("birch_log", 4));
        s.inventory[15] = Some(Item::new("iron_ingot", 3));
        s.recipes = vec![recipe("birch_planks", 4, &["birch_log"], 0, 0)].into();
        let a = mining("dragon").with("surveyLakes", true).with("freshWorld", true).with("fastStart", true);
        let w = GridWorld::flat();
        let plan = go(&s, &w, a.clone());
        assert_eq!(next(&plan).get("lookFor"), Some(&Json::from(vec!["iron_ore", "deepslate_iron_ore"])), "{plan}");
        s.inventory[14] = Some(Item::new("birch_planks", 3));
        s.inventory[12] = Some(Item::new("raw_iron", 4));
        let ready = go(&s, &w, a.clone());
        assert_eq!(next(&ready).get("arguments").unwrap().i("count"), Some(4), "{ready}");
        s.inventory[12] = Some(Item::new("raw_iron", 2));
        s.inventory[14] = Some(Item::new("birch_planks", 2));
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("furnace.smelt"));
        s.inventory[14] = Some(Item::new("coal", 1));
        s.food = 17;
        assert_eq!(next(&go(&s, &w, a)).s("tool"), Some("furnace.smelt"));
    }

    fn full_iron_load() -> (Snapshot, GridWorld, Json) {
        let mut s = snapshot(&[("stone_pickaxe",1), ("stone_axe",1), ("cooked_beef",1),
            ("shield",1), ("raw_iron",8), ("birch_planks",8), ("furnace",1),
            ("cobblestone",24), ("crafting_table",1), ("stick",2)]);
        s.recipes = vec![recipe("furnace",1,&["cobblestone";8],3,3)].into();
        let a = mining("dragon").with("surveyLakes",true).with("freshWorld",true).with("fastStart",true);
        (s, GridWorld::flat(), a)
    }

    #[test]
    fn eight_iron_batches_two_log_conversions_only_when_both_are_funded_and_needed() {
        let (mut s, w, _) = full_iron_load();
        s.inventory[5] = Some(Item::new("oak_planks", 1));
        s.inventory[10] = Some(Item::new("oak_log", 6));
        s.recipes = vec![recipe("oak_planks", 4, &["oak_log"], 1, 1)].into();
        let prep = |s: &Snapshot, count| {
            let mut survey = Survey::new(s, &w);
            survey.fast_start = true;
            survey.survey_lakes = true;
            survey.smelt("raw_iron", "iron_ingot", count)
        };
        let job = prep(&s, 8);
        let args = job.get("arguments").unwrap();
        assert_eq!(args.s("recipeId"), Some("minecraft:oak_planks"));
        assert_eq!(args.i("count"), Some(8));
        assert_eq!(args.b("autoCraftingTable"), Some(false));
        assert_eq!(job.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(9));
        assert_eq!(prep(&s, 7).get("arguments").unwrap().i("count"), Some(4));
        for (slot, id, n) in [(5,"oak_planks",2), (5,"birch_planks",1),
            (9,"stick",1), (10,"oak_log",2)] {
            let mut single = s.clone();
            single.inventory[slot] = Some(Item::new(id, n));
            assert_eq!(prep(&single, 8).get("arguments").unwrap().i("count"), Some(4), "{id}");
        }
        s.inventory[5] = Some(Item::new("oak_planks", 9));
        s.inventory[10] = Some(Item::new("oak_log", 4));
        let load = prep(&s, 8);
        assert_eq!(load.s("tool"), Some("furnace.smelt"));
        assert_eq!(load.get("arguments").unwrap().s("fuel"), Some("minecraft:oak_planks"));
    }

    #[test]
    fn split_iron_crafts_once_and_rechecks_sites_before_dispatch() {
        let (mut s, mut w, a) = full_iron_load();
        let p = go(&s,&w,a.clone());
        let prep = next(&p);
        assert_eq!(prep.b("secondFurnace"), Some(true), "{p}");
        assert_eq!(prep.s("tool"), Some("crafting.craft"));
        let args = prep.get("arguments").unwrap();
        assert_eq!(args.s("recipeId"), Some("minecraft:furnace"));
        assert_eq!(args.i("count"), Some(1));
        assert_eq!(prep.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2));
        let mut events = EventStore::new("split".into());
        events.push("mission_step_started",0,prep.clone());
        let fallback = plan(&s,&w,&events,&a);
        assert_eq!(next(&fallback).s("tool"), Some("furnace.smelt"));
        assert_ne!(next(&fallback).b("splitFurnace"), Some(true));
        s.inventory[6] = Some(Item::new("furnace",2));
        s.inventory[7] = Some(Item::new("cobblestone",16));
        let split = plan(&s,&w,&events,&a);
        let args = next(&split).get("arguments").unwrap();
        for key in ["splitFurnace","freshWorld","fastStart","privateFurnace","cleanupAfter"] {
            assert_eq!(args.b(key), Some(true), "{split}");
        }
        assert_eq!(args.i("count"),Some(8));
        assert_eq!(args.s("fuel"),Some("minecraft:birch_planks"));
        assert_eq!(next(&split).get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(8));
        let [_,second] = workshop::split_sites(&s,&w).unwrap();
        w.set(second,"water");
        assert_eq!(next(&plan(&s,&w,&events,&a)),next(&fallback));
        w.set(second,"air");
        events.push("furnace_failed",0,Json::obj().with("splitFurnace",true));
        assert_eq!(next(&plan(&s,&w,&events,&a)),next(&fallback));
    }

    #[test]
    fn five_ore_departure_crafts_once_then_splits_three_and_two_on_four_boards() {
        let (mut s, w, _) = full_iron_load();
        s.integrated = true;
        let check = |s: &Snapshot, count: u32| {
            let mut v = Survey::new(s, &w);
            v.can_cast = true;
            v.fast_start = true;
            v.fast_credits = true;
            let step = v.smelt_job("raw_iron", "iron_ingot", count, Some("minecraft:birch_planks".into()));
            v.split_iron(&step, &EventStore::new("pair".into()))
        };
        s.inventory[4] = Some(Item::new("raw_iron", 5));
        s.inventory[5] = Some(Item::new("birch_planks", 4));
        assert!(check(&s, 4).is_none(), "only use two existing stations for four ore");
        assert_eq!(check(&s,5).unwrap().b("secondFurnace"), Some(true));
        s.inventory[6] = Some(Item::new("furnace", 2));
        for count in [4,5] {
            let split = check(&s,count).unwrap();
            assert_eq!(split.b("splitFurnace"), Some(true));
            assert_eq!(split.get("arguments").unwrap().i("count"), Some(i64::from(count)));
        }
        s.inventory[5] = Some(Item::new("birch_planks", 3));
        assert!(check(&s, 5).is_none());
        assert!(check(&s, 3).is_none());
        s.inventory[5] = Some(Item::new("birch_planks", 4));
        s.health = 17.;
        assert!(check(&s, 5).is_none());
    }

    #[test]
    fn split_iron_preserves_single_job_without_spare_supplies_or_exact_feeds() {
        let (s, w, a) = full_iron_load();
        let ordinary = |s:&Snapshot,w:&GridWorld,a:Json| {
            let p = go(s,w,a);
            let n = next(&p);
            assert_eq!(n.s("tool"), Some("furnace.smelt"), "{p}");
            assert_ne!(n.get("arguments").unwrap().b("splitFurnace"),Some(true),"{p}");
        };
        for (slot, replacement) in [(7,Some(Item::new("cobblestone",23))),(8,None),
            (5,Some(Item::new("coal",1))),(5,Some(Item::new("birch_planks",5)))] {
            let mut other = s.clone();
            other.inventory[slot] = replacement;
            ordinary(&other,&w,a.clone());
        }
        let mut other = s.clone();
        other.recipes = vec![].into();
        ordinary(&other,&w,a.clone());
        let mut blocked = w.clone();
        blocked.set(workshop::split_sites(&s,&w).unwrap()[1],"stone");
        ordinary(&s,&blocked,a.clone());
        for furnaces in [1,2] {
            let mut other = s.clone();
            other.inventory[6] = Some(Item::new("furnace",furnaces));
            ordinary(&other,&w,a.clone().with("splitFurnace",false));
            ordinary(&other,&w,a.clone().with("allowPlace",false));
            ordinary(&other,&w,a.clone().with("fastStart",false));
            ordinary(&other,&w,a.clone().with("freshWorld",false));
            other.health = 17.;
            ordinary(&other,&w,a.clone());
            other.health = 20.;
            other.entities.push(EntityInfo { is_player:true, alive:true, ..Default::default() });
            ordinary(&other,&w,a.clone());
            other.entities.clear();
            other.inventory[4] = Some(Item::new("raw_iron",4));
            other.inventory[10] = Some(Item::new("raw_iron",4));
            ordinary(&other,&w,a.clone());
        }
    }

    #[test]
    fn lake_budget_batches_across_gear_and_bucket_recipes_with_partial_fallback() {
        let mut s = lake_runner();
        s.inventory[6] = None; // Boots still required before travel.
        s.inventory[12] = Some(Item::new("raw_iron", 8));
        s.inventory[13] = Some(Item::new("furnace", 1));
        s.inventory[14] = Some(Item::new("coal", 1));
        let a = mining("dragon").with("surveyLakes", true);
        let w = GridWorld::flat();
        let count = |s: &Snapshot| {
            let plan = go(s, &w, a.clone());
            assert_eq!(next(&plan).s("tool"), Some("furnace.smelt"), "{plan}");
            next(&plan).get("arguments").unwrap().i("count")
        };
        assert_eq!(count(&s), Some(8));
        s.inventory[6] = Some(Item::new("iron_boots", 1));
        assert_eq!(count(&s), Some(7));
        s.inventory[15] = Some(Item::new("water_bucket", 1));
        assert_eq!(count(&s), Some(4));
        s.inventory[14] = Some(Item::new("oak_planks", 1));
        assert_eq!(count(&s), Some(1));
        s.inventory[16] = Some(Item::new("oak_log", 1));
        s.recipes = vec![recipe("oak_planks", 4, &["oak_log"], 0, 0)].into();
        let plan = go(&s, &w, a);
        assert_eq!(next(&plan).get("arguments").unwrap().s("item"), Some("minecraft:oak_planks"));
    }

    #[test]
    fn surface_detour_expires_without_overriding_diamond_stock() {
        let w = GridWorld::flat();
        let mut s = snapshot(&[("iron_pickaxe",1),("water_bucket",1),("bucket",1),
            ("flint_and_steel",1),("cobblestone",40),("crafting_table",1),("stick",2)]);
        let a = mining("portal").with("surveyLakes",true);
        assert_eq!(next(&go(&s,&w,a.clone())).b("seekLake"),Some(true));
        assert_ne!(next(&go(&s,&w,mining("portal"))).b("seekLake"),Some(true));
        s.inventory[7] = Some(Item::new("diamond",3));
        assert_ne!(next(&go(&s,&w,a)).b("seekLake"),Some(true));
    }

    #[test]
    fn lake_supplies_can_be_collected_without_diamond_tools() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(-2,63,0),"water");
        let s = snapshot(&[("iron_pickaxe",1),("bucket",2),("flint_and_steel",1),("cobblestone",40)]);
        assert_eq!(next(&go(&s,&w,mining("portal"))).s("operation"),Some("fill_bucket"));
    }

    #[test]
    fn after_a_detour_reuse_the_verified_rim_without_replacing_the_pick_or_obsidian() {
        let mut w=GridWorld::flat();
        let mut s=snapshot(&[("flint_and_steel",1)]);
        let bottom=s.feet().offset(0,0,12);
        for x in [0,1] {
            for y in [0,4] { w.set(bottom.offset(x,y,0),"obsidian"); }
        }
        for x in [-1,2] {
            for y in 1..=3 { w.set(bottom.offset(x,y,0),"obsidian"); }
        }
        let args=mining("portal").with("portalFoot",bottom.arr());
        assert_eq!(next(&go(&s,&w,args.clone())).s("kind"),Some("build_portal"));
        w.set(bottom.up(),"nether_portal");
        assert_eq!(next(&go(&s,&w,args.clone())).s("kind"),Some("enter_portal"));
        w.set(bottom.up(),"air");
        // Only the upper side post is inside the normal survey sphere.
        s.pos=bottom.offset(-6,3,0).bottom_center();
        assert_eq!(next(&go(&s,&w,mining("portal"))).s("kind"),Some("build_portal"));
        w.set(bottom,"air");
        assert_ne!(next(&go(&s,&w,args)).s("kind"),Some("build_portal"));
    }

    #[test]
    fn portal_replans_from_iron_through_real_builder_and_ignition() {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(2, 64, 0);
        let mut s = snapshot(&[("iron_pickaxe", 1), ("crafting_table", 1), ("stick", 2)]);
        let plan = |s: &Snapshot, w: &GridWorld| go(s, w, mining("portal"));
        let check_gain = |r: Json, item: &str, n: i64| {
            assert_eq!(r.b("complete"), Some(false), "{r}");
            let v = &next(&r).get("verify").unwrap().as_array().unwrap()[0];
            assert_eq!(v.s("item"), Some(normalize(item).as_str()), "{r}");
            assert_eq!(v.i("count"), Some(n), "{r}");
        };
        assert_eq!(next(&plan(&s, &w)).s("kind"), Some("scout"));
        for n in 1..=3 {
            w.set(p, if n == 1 { "diamond_ore" } else { "deepslate_diamond_ore" });
            check_gain(plan(&s, &w), "diamond", n);
            w.set(p, "air");
            assert_eq!(next(&plan(&s, &w)).s("kind"), Some("scout"));
            s.inventory[3] = Some(Item::new("diamond", n as u32));
        }
        s.recipes =
            vec![recipe("diamond_pickaxe", 1, &["diamond", "diamond", "diamond", "stick", "stick"], 3, 3)].into();
        check_gain(plan(&s, &w), "diamond_pickaxe", 1);
        s = snapshot(&[("diamond_pickaxe", 1)]);
        w.set(p, "obsidian");
        for n in 1..=10 {
            check_gain(plan(&s, &w), "obsidian", n);
            s.inventory[1] = Some(Item::new("obsidian", n as u32));
        }
        w.set(p, "air");
        s.inventory[2] = Some(Item::new("iron_ingot", 1));
        w.set(p, "gravel");
        check_gain(plan(&s, &w), "flint", 1);
        s.inventory[3] = Some(Item::new("flint", 1));
        s.recipes = vec![recipe("flint_and_steel", 1, &["iron_ingot", "flint"], 2, 2)].into();
        check_gain(plan(&s, &w), "flint_and_steel", 1);
        s.inventory[2] = Some(Item::new("flint_and_steel", 1));
        s.inventory[3] = Some(Item::new("tuff", 8));
        s.inventory[40] = Some(Item::new("dirt", 1));
        w.set(p, "deepslate");
        check_gain(plan(&s, &w), "cobbled_deepslate", 1);
        w.set(p, "air");
        s.inventory[4] = s.inventory[40].take();
        assert_eq!(next(&plan(&s, &w)).s("kind"), Some("build_portal"));
        let (tool, blueprint) = crate::portal::next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.build");
        let cells = blueprint.get("cells").unwrap().as_array().unwrap();
        assert_eq!(cells.len(), 19);
        for c in cells {
            let pos = BlockPos::new(c.i("x").unwrap() as _, c.i("y").unwrap() as _, c.i("z").unwrap() as _);
            w.set(pos, c.s("block").unwrap());
        }
        s = snapshot(&[("diamond_pickaxe", 1), ("flint_and_steel", 1)]);
        assert_eq!(next(&plan(&s, &w)).s("kind"), Some("build_portal"));
        assert_eq!(crate::portal::next(&s, &w).unwrap().0, "inventory.ensure_hotbar");
        s.selected = 1;
        assert_eq!(next(&plan(&s, &w)).s("kind"), Some("build_portal"));
        assert_eq!(crate::portal::next(&s, &w).unwrap().0, "world.use_block");
        s.inventory[1] = None;
        let r = plan(&s, &w);
        assert_eq!(next(&r).s("kind"), Some("scout"), "{r}");
        assert!(next(&r).get("lookFor").unwrap().as_array().unwrap().contains(&Json::from("iron_ore")));
    }

    #[test]
    fn underfoot_source_requires_dig_permission_side_access_and_a_drop_floor() {
        let s = snapshot(&[("wooden_pickaxe", 1), ("wooden_axe", 1), ("wooden_shovel", 1)]);
        for (id, drop) in [("stone", "cobblestone"), ("oak_log", "oak_log")] {
            for depth in [1, 2] {
                let mut w = GridWorld::flat();
                let t = s.feet().offset(0, -depth, 0);
                for x in -6..=6 {
                    for z in -6..=6 {
                        for y in 58..64 {
                            w.set(BlockPos::new(x, y, z), if y >= t.y { "dirt" } else { "smooth_stone" });
                        }
                    }
                }
                w.set(t, id);
                let a = resource(drop, 1).with("pinnedGather", true);
                assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
                let dig = a.with("allowBreak", true);
                let proposal = go(&s, &w, dig.clone());
                assert_eq!(next(&proposal).get("observedAt"), Some(&Json::from(t.arr())), "{id} {depth} {proposal}");
                for hazard in ["air", "lava", "water", "sand", "magma_block"] {
                    w.set(t.down(), hazard);
                    assert_eq!(next(&go(&s, &w, dig.clone())).s("kind"), Some("scout"), "{id} {hazard}");
                }
                w.set(t.down(), "smooth_stone");
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    for y in t.y..=65 {
                        w.set(BlockPos::new(dx, y, dz), "bedrock");
                    }
                }
                assert_eq!(next(&go(&s, &w, dig)).s("kind"), Some("scout"));
            }
        }
    }

    #[test]
    fn prefer_exposed_material_and_only_descend_with_permission_and_support() {
        let s = snapshot(&[("iron_pickaxe", 1)]);
        for (id, drop) in [("stone", "cobblestone"), ("iron_ore", "raw_iron"), ("diamond_ore", "diamond")] {
            let mut w = GridWorld::flat();
            let low = BlockPos::new(1, 63, 0);
            let open = BlockPos::new(4, 64, 0);
            let a = resource(drop, 1).with("pinnedGather", true);
            let dig = a.clone().with("allowBreak", true);
            w.set(low, id);
            w.set(open, id);
            assert_eq!(next(&go(&s, &w, dig.clone())).get("observedAt"), Some(&Json::from(open.arr())));
            w.set(open, "air");
            assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("scout"));
            if id != "stone" {
                w.set(s.feet().down(), id);
                assert_eq!(next(&go(&s, &w, dig.clone())).get("observedAt"), Some(&Json::from(low.arr())));
                for hazard in ["air", "water", "lava", "sand", "magma_block"] {
                    w.set(low.down(), hazard);
                    assert_eq!(next(&go(&s, &w, dig.clone())).s("kind"), Some("scout"), "{hazard}");
                }
            }
        }
    }

    #[test]
    fn exposed_ore_beats_closer_buried_ore_and_eyes_use_the_same_supply_chain() {
        let mut w = GridWorld::flat();
        let hidden = BlockPos::new(2, 62, 0);
        let open = BlockPos::new(-4, 64, 0);
        let s = snapshot(&[("iron_pickaxe", 1)]);
        w.set(hidden, "diamond_ore");
        w.set(open, "deepslate_diamond_ore");
        for goal in ["portal", "eyes"] {
            let result = go(&s, &w, mining(goal));
            assert_eq!(next(&result).get("observedAt"), Some(&Json::from(open.arr())), "{result}");
        }
        w.set(open, "air");
        let r = go(&s, &w, mining("portal"));
        assert_eq!(next(&r).get("observedAt"), Some(&Json::from(hidden.arr())), "{r}");
        w.set(hidden.up(), "gravel");
        assert_eq!(next(&go(&s, &w, mining("portal"))).s("kind"), Some("scout"));
    }

    #[test]
    fn distinguish_visible_deep_lava_from_mineable_obsidian_and_hidden_sources() {
        let mut s = snapshot(&[("diamond_pickaxe", 1), ("water_bucket", 1)]);
        s.pos.y = -54.;
        let mut w = GridWorld::flat();
        w.ground = -54;
        let p = s.feet().offset(3, -1, 0);
        w.set(p, "lava");
        w.set(p.down(), "lava");
        let check = |w: &GridWorld| go(&s, w, mining("portal").with("allowPlace", true));
        let plan = check(&w);
        assert_eq!(next(&plan).s("kind"), Some("scout"));
        assert_eq!(next(&plan).i("nearbyMatches"), Some(0));
        assert_eq!(next(&plan).b("sampledVisibleLava"), Some(true));
        let wall = s.feet().offset(1, 0, 0);
        w.set(wall, "stone");
        w.set(wall.up(), "stone");
        assert_eq!(next(&check(&w)).b("sampledVisibleLava"), Some(false));
        w.set(wall, "air");
        w.set(wall.up(), "air");
        w.set(p.down(), "stone");
        assert_eq!(next(&check(&w)).s("operation"), Some("cool_pool"));
    }

    #[test]
    fn obsidian_requires_dry_neighbors_stable_floor_and_usable_pick() {
        let mut s = snapshot(&[("diamond_pickaxe", 1), ("iron_pickaxe", 1)]);
        let mut w = GridWorld::flat();
        let p = BlockPos::new(2, 64, 0);
        w.set(p, "obsidian");
        for q in [p.down(), p.up(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)] {
            let old = w.state(q);
            for hazard in ["lava", "water"] {
                w.set(q, hazard);
                assert_eq!(next(&go(&s, &w, mining("portal"))).s("kind"), Some("scout"));
            }
            w.set(q, &old);
        }
        s.inventory[2] = Some(Item::new("golden_pickaxe", 1));
        assert_eq!(next(&go(&s, &w, mining("portal"))).s("kind"), Some("scout"));
        s.inventory[2] = None;
        let pick = s.inventory[0].as_mut().unwrap();
        pick.damage = pick.max_damage - 3;
        assert_eq!(next(&go(&s, &w, mining("portal"))).s("kind"), Some("scout"));
        s.inventory[40] = Some(Item::new("netherite_pickaxe", 1));
        assert_eq!(next(&go(&s, &w, mining("portal"))).s("kind"), Some("scout"));
    }

    #[test]
    fn cocoa_and_wheat_make_a_full_reserve_only_with_a_verified_recipe_and_table() {
        let mut s = snapshot(&[("wheat", 2), ("cocoa_beans", 1)]);
        s.recipes = vec![recipe("cookie", 8, &["wheat", "cocoa_beans", "wheat"], 3, 1)].into();
        assert_eq!(next(&go(&s, &GridWorld::flat(), args("food"))).s("kind"), Some("forage"));
        s.inventory[2] = Some(Item::new("crafting_table", 1));
        let plan = go(&s, &GridWorld::flat(), args("food"));
        let a = next(&plan).get("arguments").unwrap();
        assert_eq!(a.s("item"), Some("minecraft:cookie"));
        assert_eq!(a.i("count"), Some(8));
        s.recipes = vec![recipe("cookie", 8, &["wheat", "diamond", "wheat"], 3, 1)].into();
        s.inventory[3] = Some(Item::new("diamond", 1));
        assert_eq!(next(&go(&s, &GridWorld::flat(), args("food"))).s("kind"), Some("forage"));
    }

    #[test]
    fn pumpkin_pie_uses_verified_sugar_then_a_pinned_pumpkin() {
        let mut s = snapshot(&[("egg", 1), ("sugar_cane", 1), ("pumpkin", 1)]);
        s.recipes = vec![
            recipe("sugar", 1, &["sugar_cane"], 1, 1),
            recipe("pumpkin_pie", 1, &["sugar", "egg", "pumpkin"], 0, 0),
        ].into();
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(2, 64, 0), "pumpkin");
        let a = args("food").with("pinnedGather", true).with("allowBreak", true);
        let item = |s: &Snapshot| next(&go(s, &w, a.clone())).get("arguments").unwrap().s("item").unwrap().to_owned();
        assert_eq!(item(&s), "minecraft:sugar");
        s.inventory[1] = Some(Item::new("sugar", 1));
        assert_eq!(item(&s), "minecraft:pumpkin_pie");
        s.inventory[2] = None;
        assert_eq!(next(&go(&s, &w, a.clone())).s("tool"), Some("baritone.mine"));
        assert_eq!(next(&go(&s, &w, a.with("allowBreak", false))).s("kind"), Some("forage"));
    }

    #[test]
    fn native_pie_accepts_only_stocked_egg_variants_and_reserves_honey() {
        for egg in ["egg", "brown_egg", "blue_egg"] {
            let mut s = snapshot(&[(egg, 1), ("pumpkin", 1), ("honey_bottle", 1), ("sugar_cane", 1)]);
            let mut pie = recipe("pumpkin_pie", 1, &["pumpkin", "sugar", "egg"], 0, 0);
            pie.ingredients[2] = ["egg", "brown_egg", "blue_egg"].map(normalize).to_vec();
            let mut cane = recipe("sugar", 1, &["sugar_cane"], 0, 0);
            cane.id = normalize("sugar_from_sugar_cane");
            let mut honey = recipe("sugar", 3, &["honey_bottle"], 0, 0);
            honey.id = normalize("sugar_from_honey_bottle");
            s.recipes = vec![pie.clone(), honey, cane].into();
            let sugar = go(&s, &GridWorld::flat(), args("food"));
            assert_eq!(next(&sugar).get("arguments").unwrap().s("recipeId"), Some("minecraft:sugar_from_sugar_cane"));
            s.inventory[3] = Some(Item::new("sugar", 1));
            let result = go(&s, &GridWorld::flat(), args("food"));
            assert_eq!(next(&result).get("arguments").unwrap().s("item"), Some("minecraft:pumpkin_pie"));
            pie.ingredients[2].push(normalize("dragon_egg"));
            s.recipes = vec![pie].into();
            assert_eq!(next(&go(&s, &GridWorld::flat(), args("food"))).s("kind"), Some("forage"));
        }
    }

    #[test]
    fn kelp_fallback_is_limited_by_need_and_ready_fuel() {
        let mut s = snapshot(&[("kelp", 32), ("furnace", 1), ("bread", 2)]);
        assert_eq!(next(&go(&s, &GridWorld::flat(), args("food"))).s("kind"), Some("forage"));
        for (fuel, n) in [("oak_planks", 1), ("coal", 6)] {
            s.inventory[3] = Some(Item::new(fuel, 1));
            let plan = go(&s, &GridWorld::flat(), args("food"));
            let a = next(&plan).get("arguments").unwrap();
            assert_eq!(a.s("output"), Some("minecraft:dried_kelp"));
            assert_eq!(a.i("count"), Some(n));
        }
        s.inventory[1] = None;
        assert_eq!(next(&go(&s, &GridWorld::flat(), args("food"))).s("kind"), Some("forage"));
        s.inventory[4] = Some(Item::new("dried_kelp_block", 1));
        s.recipes = vec![recipe("dried_kelp", 9, &["dried_kelp_block"], 1, 1)].into();
        let plan = go(&s, &GridWorld::flat(), args("food"));
        assert_eq!(next(&plan).get("arguments").unwrap().i("count"), Some(9));
    }

    #[test]
    fn cook_only_the_net_shortfall_and_resume_work_with_a_meal() {
        for (raw, stock, n) in [("chicken", 64, 3), ("beef", 4, 1), ("cod", 5, 2), ("potato", 15, 1)] {
            let s = snapshot(&[(raw, stock), ("furnace", 1), ("coal", 1)]);
            let r = go(&s, &Unavailable, args("food"));
            assert_eq!(next(&r).get("arguments").unwrap().i("count"), Some(n), "{r}");
        }
        let mut s = snapshot(&[("stone_pickaxe", 1), ("cooked_beef", 1)]);
        assert_eq!(go(&s, &GridWorld::flat(), args("dragon")).s("stage"), Some("iron"));
        assert_eq!(go(&s, &GridWorld::flat(), args("food")).b("complete"), Some(false));
        s.food = 14;
        assert_eq!(next(&go(&s, &Unavailable, args("dragon"))).s("tool"), Some("player.eat"));
    }

    #[test]
    fn portal_presence_does_not_prove_a_dimension_change() {
        let mut w = GridWorld::flat();
        w.set(BlockPos::new(1, 64, 0), "nether_portal");
        let mut s = snapshot(&[]);
        let plan = go(&s, &w, args("portal"));
        assert_eq!(next(&plan).s("kind"), Some("enter_portal"));
        assert_eq!(plan.b("complete"), Some(false));
        s.dimension = "minecraft:the_nether".into();
        assert_eq!(go(&s, &Unavailable, args("portal")).b("complete"), Some(true));
    }
    #[test]
    fn eye_budget_accounts_for_existing_eyes_powder_and_rod_conversion() {
        let mut s = snapshot(&[("ender_eye", 3), ("blaze_powder", 1), ("blaze_rod", 4)]);
        s.dimension = "minecraft:the_nether".into();
        let plan = go(&s, &Unavailable, args("eyes"));
        assert_eq!(next(&plan).s("kind"), Some("fortress"));
        assert_eq!(next(&plan).i("required"), Some(5));
        s.inventory[2] = Some(Item::new("blaze_rod", 5));
        assert_eq!(next(&go(&s, &Unavailable, args("eyes"))).s("kind"), Some("pearls"));
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        assert_eq!(go(&s, &Unavailable, args("eyes").with("eyeReserve", 0)).b("complete"), Some(true));
        assert_eq!(go(&s, &Unavailable, args("eyes")).b("complete"), Some(false));
    }
    #[test]
    fn sight_limited_discovery_ignores_portals_and_frames_behind_a_wall() {
        let mut w = GridWorld::flat();
        let s = snapshot(&[("bread", 8)]);
        for y in 64..=67 {
            for z in -2..=2 {
                w.set(BlockPos::new(1, y, z), "stone");
            }
        }
        let a = args("dragon").with("sightLimitedStronghold", true);
        for id in ["end_portal", "end_portal_frame"] {
            w.set(BlockPos::new(2, 64, 0), id);
            assert_eq!(go(&s, &w, args("dragon")).s("stage"), Some("stronghold"));
            assert_eq!(go(&s, &w, a.clone()).s("stage"), Some("tools"));
        }
    }

    #[test]
    fn valid_portal_room_reduces_needed_eyes_only_for_a_complete_ring() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[("ender_eye", 1), ("bread", 8)]);
        let c = BlockPos::new(3, 64, 0);
        for i in -1..=1 {
            for (x, z, facing) in [(i, -2, "south"), (i, 2, "north"), (-2, i, "east"), (2, i, "west")] {
                let eye = x != 2 || z != 0;
                w.set(c.offset(x, 0, z), &format!("minecraft:end_portal_frame[facing={facing},eye={eye}]"));
            }
        }
        let r = go(&s, &w, args("dragon"));
        assert_eq!(next(&r).s("kind"), Some("activate_portal"), "{r}");
        assert_eq!(next(&r).get("emptySockets").unwrap().as_array().unwrap(), &vec![Json::from([5, 64, 0])]);
        assert_eq!(r.b("complete"), Some(false));
        let hidden = c.offset(2, 0, 0);
        assert!(frame_ring(&w, c.offset(-2, 0, 0), |p| p != hidden).is_none());
        s.inventory[0] = None;
        assert_eq!(go(&s, &w, args("dragon")).s("stage"), Some("eyes"));
        for invalid in ["end_portal_frame[facing=east,eye=true]", "end_portal_frame", "air"] {
            w.set(c.offset(2, 0, 0), invalid);
            assert_eq!(next(&go(&s, &w, args("dragon"))).s("kind"), Some("inspect_frames"));
        }
        w.set(c, "end_portal");
        assert_eq!(next(&go(&s, &w, args("dragon"))).s("kind"), Some("enter_end"));
    }
    #[test]
    fn end_arrival_cooks_one_batch_from_carried_stock_without_detouring_or_retrying() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[("cooked_beef", 2), ("beef", 6), ("coal", 1), ("furnace", 1)]);
        s.integrated = true;
        s.block_reach = 4.5;
        w.set(s.feet().offset(3, 0, 0), "end_portal");
        let a = mining("dragon").with("freshWorld", true).with("creditsRun", true);
        let report = go(&s, &w, a.clone());
        let meal = next(&report);
        assert_eq!(meal.b("portalMeal"), Some(true), "{report}");
        assert_eq!(meal.s("tool"), Some("furnace.smelt"));
        assert_eq!(meal.get("arguments").unwrap().i("count"), Some(2));
        assert_eq!(meal.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(4));
        let mut events = EventStore::new("qa".into());
        events.push("mission_ended", 0, Json::obj().with("next", meal.clone()));
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("enter_end"));
        for key in ["allowPlace", "allowBreak", "freshWorld", "creditsRun"] {
            assert_eq!(next(&go(&s, &w, a.clone().with(key, false))).s("kind"), Some("enter_end"));
        }
        for slot in [1, 2, 3] {
            let mut missing = s.clone();
            missing.inventory[slot] = None;
            assert_eq!(next(&go(&missing, &w, a.clone())).s("kind"), Some("enter_end"));
        }
        s.inventory[4] = Some(Item::new("bread", 2));
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("enter_end"));
    }

    #[test]
    fn low_food_end_contact_still_yields_to_injury_and_a_second_threat() {
        let mut s = snapshot(&[("stone_axe", 1)]);
        s.dimension = "minecraft:the_end".into();
        s.food = 10;
        let w = GridWorld::flat();
        s.entities.push(EntityInfo {
            id: 227, alive: true, hostile: true,
            kind: "ender_dragon".into(), uuid: "d".into(),
            pos: s.pos.add(Vec3::new(2.,1.,0.)), ..Default::default()
        });
        assert_eq!(next(&go(&s,&w,args("dragon"))).s("kind"), Some("dragon"));
        s.health = 14.;
        assert_eq!(next(&go(&s,&w,args("dragon"))).s("kind"), Some("escape"));
        s.health = 20.;
        s.entities.push(EntityInfo {
            id: 9, alive: true, hostile: true, kind: "enderman".into(),
            uuid: "e".into(), pos: s.pos, ..Default::default()
        });
        assert_eq!(next(&go(&s,&w,args("dragon"))).s("kind"), Some("escape"));
    }

    #[test]
    fn a_vanished_dragon_a_different_defeat_and_a_previous_world_do_not_count() {
        let mut s = snapshot(&[("dragon_egg", 1)]);
        s.dimension = "minecraft:the_end".into();
        let mut ev = EventStore::new("qa".into());
        let check = |s: &Snapshot, e: &EventStore| plan(s, &Unavailable, e, &args("dragon")).b("complete").unwrap();
        assert!(!check(&s, &ev));
        let defeat = |kind: &str, id: &str| Json::obj().with("target", Json::obj().with("type", kind).with("uuid", id));
        ev.push("target_defeated", 1, defeat("zombie", "z"));
        ev.push("target_defeated", 2, defeat("ender_dragon", ""));
        assert!(!check(&s, &ev));
        ev.push("target_defeated", 3, defeat("minecraft:ender_dragon", "d"));
        assert!(check(&s, &ev));
        s.entities.push(EntityInfo {
            alive: true,
            kind: "ender_dragon".into(),
            uuid: "new".into(),
            ..Default::default()
        });
        assert!(!check(&s, &ev));
        s.entities.clear();
        ev.push("world_left", 4, Json::obj());
        ev.push("world_joined", 5, Json::obj());
        assert!(!check(&s, &ev));
    }


    fn ranged_inventory() -> Snapshot {
        let mut s = snapshot(&[
            ("bread", 4),
            ("ender_eye", 14),
            ("crafting_table", 1),
            ("stick", 8),
            ("string", 3),
            ("feather", 5),
            ("flint", 2),
        ]);
        s.recipes = vec![
            recipe(
                "bow",
                1,
                &["stick", "string", "stick", "string", "stick", "string"],
                3,
                3,
            ),
            recipe("arrow", 4, &["flint", "stick", "feather"], 1, 3),
        ]
        .into();
        s
    }

    #[test]
    fn fresh_crossing_only_spends_handles_for_a_funded_bow_and_arrow_pair() {
        let mut s=lake_runner();
        s.integrated=true;
        s.inventory[1]=Some(Item::new("iron_pickaxe",1));
        s.inventory[11]=Some(Item::new("stick",4));
        s.inventory[12]=Some(Item::new("string",3));
        s.inventory[13]=Some(Item::new("flint_and_steel",1));
        s.inventory[14]=Some(Item::new("birch_planks",3));
        let mut recipes=ranged_inventory().recipes.to_vec();
        recipes.push(recipe("stick",4,&["birch_planks";2],1,2));
        s.recipes=recipes.into();
        let mut w=GridWorld::flat();
        w.set(BlockPos::new(4,64,0),"nether_portal");
        let a=mining("dragon").with("freshWorld",true).with("creditsRun",true).with("fastStart",true);
        let step=|s:&Snapshot| next(&go(s,&w,a.clone())).clone();
        // O21 had string and four handles but no ammo or feathers.
        assert_eq!(step(&s).s("kind"),Some("enter_portal"));
        s.inventory[15]=Some(Item::new("feather",3));
        assert_eq!(step(&s).s("kind"),Some("enter_portal"),"no spare flint");
        s.inventory[16]=Some(Item::new("flint",1));
        assert_eq!(step(&s).s("kind"),Some("enter_portal"),"keep fuel");
        s.inventory[17]=Some(Item::new("coal",1));
        let craft=|s:&Snapshot,id:&str,count:i64| {
            let n=step(s);
            assert_eq!(n.b("optionalRanged"),Some(true),"{n}");
            let args=n.get("arguments").unwrap();
            assert_eq!(args.s("item"),Some(id),"{n}");
            assert_eq!(args.i("count"),Some(count));
        };
        craft(&s,"minecraft:stick",4);
        let mut ore=s.clone();
        ore.inventory[18]=Some(Item::new("raw_iron",1));
        assert_eq!(step(&ore).s("kind"),Some("enter_portal"));
        for flag in ["allowPlace","allowBreak"] {
            assert_ne!(next(&go(&s,&w,a.clone().with(flag,false))).b("optionalRanged"),Some(true));
        }
        s.inventory[11]=Some(Item::new("stick",8));
        s.inventory[14]=Some(Item::new("birch_planks",1));
        craft(&s,"minecraft:bow",1);
        let mut unavailable=s.clone();
        unavailable.recipes=vec![s.recipes[0].clone()].into();
        assert_eq!(step(&unavailable).s("kind"),Some("enter_portal"));
        s.inventory[11]=Some(Item::new("stick",5));
        s.inventory[12]=Some(Item::new("bow",1));
        craft(&s,"minecraft:arrow",4);
        s.inventory[11]=Some(Item::new("stick",4));
        s.inventory[16]=Some(Item::new("arrow",4));
        s.inventory[15]=Some(Item::new("feather",2));
        assert_eq!(step(&s).s("kind"),Some("enter_portal"));
    }

    #[test]
    fn ranged_replans_after_verified_bow_and_arrow_batches_and_reserves_ignition() {
        let mut s = ranged_inventory();
        let w = GridWorld::flat();
        let a = args("dragon").with("pinnedGather", true);
        let step = |s: &Snapshot| next(&go(s, &w, a.clone())).clone();
        assert_eq!(step(&s).get("arguments").unwrap().s("item"), Some("minecraft:bow"));
        s.inventory[4] = Some(Item::new("bow", 1));
        s.inventory[7] = Some(Item::new("arrow", 6));
        let arrow = step(&s);
        assert_eq!(arrow.get("arguments").unwrap().s("item"), Some("minecraft:arrow"));
        assert_eq!(arrow.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(10));
        s.inventory[6] = Some(Item::new("flint", 1));
        assert_eq!(step(&s).s("kind"), Some("locate"));
        s.inventory[8] = Some(Item::new("flint_and_steel", 1));
        assert_eq!(step(&s).s("kind"), Some("craft"));
        s.inventory[9] = Some(Item::new("spectral_arrow", 18));
        assert_eq!(step(&s).s("kind"), Some("locate"));
    }

    #[test]
    fn ranged_batches_fund_the_target_without_spending_ignition_or_extra_handles() {
        let mut s = ranged_inventory();
        let w = GridWorld::flat();
        let step = |s: &Snapshot| next(&go(s, &w, args("dragon").with("pinnedGather", true))).clone();
        s.inventory[4] = Some(Item::new("bow", 1));
        s.inventory[5] = Some(Item::new("feather", 9));
        s.inventory[6] = Some(Item::new("flint", 6));
        s.inventory[7] = Some(Item::new("arrow", 2));
        for (sticks, igniter, spectral, expected) in [
            (8, false, 0, 20), (8, true, 0, 24), (5, true, 0, 12), (8, true, 14, 8),
        ] {
            s.inventory[3] = Some(Item::new("stick", sticks));
            s.inventory[8] = igniter.then(|| Item::new("flint_and_steel", 1));
            s.inventory[9] = (spectral > 0).then(|| Item::new("spectral_arrow", spectral));
            let action = step(&s);
            let craft = action.get("arguments").unwrap();
            assert_eq!(craft.s("recipeId"), Some("minecraft:arrow"));
            assert_eq!(craft.i("count"), Some(expected));
            assert_eq!(action.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2 + expected));
        }
        s.inventory[3] = Some(Item::new("stick", 2));
        assert_eq!(step(&s).s("kind"), Some("locate"), "retain handles at the next replan");
        s.inventory[3] = Some(Item::new("stick", 5));
        // A different layout must not silently exceed the per-batch budget.
        s.recipes = vec![recipe("arrow", 4, &["flint", "flint", "feather"], 1, 3)].into();
        assert_eq!(step(&s).s("kind"), Some("locate"));
    }

    #[test]
    fn a_damaged_drop_can_fund_one_spare_bow_from_carried_timber_and_string() {
        let mut s = ranged_inventory();
        let w = GridWorld::flat();
        let step = |s: &Snapshot| next(&go(s, &w, args("dragon").with("pinnedGather", true))).clone();
        let mut recipes = s.recipes.to_vec();
        let mut boards = recipe("oak_planks", 4, &["oak_log"], 1, 1);
        boards.ingredients[0].push(normalize("stripped_oak_wood"));
        recipes.push(boards);
        recipes.push(recipe("stick", 4, &["oak_planks"; 2], 1, 2));
        s.recipes = recipes.into();
        s.inventory[3] = Some(Item::new("oak_log", 1));
        s.inventory[7] = Some(Item::new("arrow", 24));
        let mut worn = Item::new("bow", 1);
        worn.damage = worn.max_damage - 6;
        s.inventory[8] = Some(worn);
        assert_eq!(step(&s).get("arguments").unwrap().s("item"), Some("minecraft:oak_planks"));
        s.inventory[3] = Some(Item::new("oak_planks", 4));
        assert_eq!(step(&s).get("arguments").unwrap().s("item"), Some("minecraft:stick"));
        s.inventory[3] = Some(Item::new("stick", 4));
        let action = step(&s);
        assert_eq!(action.get("arguments").unwrap().s("item"), Some("minecraft:bow"));
        assert_eq!(action.get("verify").unwrap().as_array().unwrap()[0].i("count"), Some(2));
        s.inventory[9] = Some(Item::new("bow", 1));
        assert_eq!(step(&s).s("kind"), Some("locate"));
    }

    #[test]
    fn optional_ranged_never_overrides_safety_or_retries_a_failed_workshop() {
        let mut s = ranged_inventory();
        let w = GridWorld::flat();
        let a = args("dragon").with("pinnedGather", true);
        let mut events = EventStore::new("qa".into());
        let failed = next(&go(&s, &w, a.clone())).clone();
        events.push("mission_ended", 0, Json::obj().with("next", failed));
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("locate"));
        s.on_fire = true;
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("escape"));
        s.on_fire = false;
        s.recipes = vec![].into();
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("locate"));
        s = ranged_inventory();
        s.inventory[2] = None;
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("locate"));
        assert_eq!(next(&go(&s, &w, args("dragon"))).b("rangedSupply"), None);
    }

    #[test]
    fn gravel_trials_need_permission_and_never_count_unobserved_flint() {
        let mut s = ranged_inventory();
        s.inventory[4] = Some(Item::new("bow", 1));
        s.inventory[6] = None;
        let mut w = GridWorld::flat();
        w.set(s.feet().offset(2, 0, 0), "gravel");
        let a = args("dragon").with("pinnedGather", true);
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("locate"));
        let a = a.with("allowBreak", true);
        let mut events = EventStore::new("qa".into());
        for _ in 0..8 {
            let step = next(&plan(&s, &w, &events, &a)).clone();
            assert_eq!(step.s("kind"), Some("gather"), "{step}");
            assert_eq!(
                step.get("verify").unwrap().as_array().unwrap()[0].s("kind"),
                Some("block")
            );
            events.push("mission_step_started", 0, step);
        }
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("locate"));
        assert_eq!(s.count("flint"), 0);
    }

    #[test]
    fn gear_uses_one_table_for_the_affordable_prefix_and_verifies_each_gain() {
        let w = GridWorld::flat();
        let mut s = snapshot(&[("iron_pickaxe",1), ("iron_ingot",24), ("crafting_table",1),
            ("stick",1), ("oak_planks",6)]);
        s.recipes = vec![
            recipe("iron_chestplate",1,&["iron_ingot";8],3,3),
            recipe("iron_leggings",1,&["iron_ingot";7],3,3),
            recipe("iron_helmet",1,&["iron_ingot";5],3,2),
            recipe("iron_boots",1,&["iron_ingot";4],3,2),
            recipe("iron_sword",1,&["iron_ingot","iron_ingot","stick"],1,3),
            recipe("shield",1,&["iron_ingot","oak_planks","oak_planks","oak_planks","oak_planks","oak_planks","oak_planks"],3,3),
        ].into();
        for (iron, expected) in [(24,4), (27,6), (15,2), (14,1)] {
            s.inventory[1] = Some(Item::new("iron_ingot",iron));
            let mut survey = Survey::new(&s,&w);
            survey.pinned = true;
            let (_, step) = survey.gear().unwrap();
            let args = step.get("arguments").unwrap();
            assert_eq!(args.s("item"),Some("minecraft:iron_chestplate"));
            assert_eq!(args.get("items").and_then(Json::as_array).map_or(1,|v|v.len()),expected,"{step}");
            assert_eq!(step.get("verify").unwrap().as_array().unwrap().len(),expected);
            assert!(workshop::CraftJob::start(&s,&w,args).is_ok());
        }
    }

    #[test]
    fn dragon_gears_for_melee_before_building_a_portal() {
        let mut w = GridWorld::flat();
        let mut s = snapshot(&[
            ("iron_pickaxe", 1),
            ("bread", 4),
            ("iron_helmet", 1),
            ("iron_chestplate", 1),
            ("iron_leggings", 1),
            ("iron_boots", 1),
            ("iron_ingot", 3),
            ("stick", 1),
            ("oak_planks", 6),
            ("crafting_table", 1),
        ]);
        s.recipes = vec![
            recipe("iron_sword", 1, &["iron_ingot", "iron_ingot", "stick"], 1, 3),
            recipe(
                "shield",
                1,
                &["oak_planks", "iron_ingot", "oak_planks", "oak_planks", "oak_planks", "oak_planks", "oak_planks"],
                3,
                3,
            ),
        ]
        .into();
        for (slot, item) in [(10, "iron_sword"), (40, "shield")] {
            let step = go(&s, &w, args("dragon"));
            assert_eq!(step.s("stage"), Some("combat"), "{step}");
            assert_eq!(next(&step).get("arguments").unwrap().s("item"), Some(normalize(item).as_str()));
            s.inventory[slot] = Some(Item::new(item, 1));
        }
        w.set(BlockPos::new(1, 64, 0), "nether_portal");
        assert_eq!(next(&go(&s, &w, args("dragon"))).s("kind"), Some("enter_portal"));
    }

    #[test]
    fn one_eye_inventory_goal_is_independent_of_the_dragon_budget() {
        let mut s = snapshot(&[("blaze_rod",1)]);
        s.dimension = "minecraft:the_nether".into();
        let one = args("eyes").with("count",1);
        assert_eq!(next(&go(&s,&Unavailable,one.clone())).s("kind"),Some("pearls"));
        assert_eq!(next(&go(&s,&Unavailable,args("eyes"))).s("kind"),Some("fortress"));
        s.inventory[1] = Some(Item::new("ender_eye",1));
        assert_eq!(go(&s,&Unavailable,one).b("complete"),Some(true));
        assert_eq!(go(&s,&Unavailable,args("dragon").with("count",1)).get("evidence").unwrap().i("eyeTarget"),Some(14));
    }

    #[test]
    fn a_single_healthy_target_hands_off_to_combat_without_ignoring_other_danger() {
        let mut s = snapshot(&[("iron_pickaxe", 1)]);
        s.dimension = "minecraft:the_nether".into();
        s.entities.push(EntityInfo {
            uuid: "target".into(),
            kind: "blaze".into(),
            alive: true,
            hostile: true,
            pos: s.pos,
            ..Default::default()
        });
        let pick = |s: &Snapshot| next(&go(s, &Unavailable, args("dragon"))).s("kind").unwrap().to_string();
        assert_eq!(pick(&s), "fortress");
        s.health = 8.;
        assert_eq!(pick(&s), "escape");
        s.health = 20.;
        s.entities.push(s.entities[0].clone());
        assert_eq!(pick(&s), "escape");
        s.entities.pop();
        s.inventory[1] = Some(Item::new("blaze_rod", 7));
        assert_eq!(pick(&s), "escape");
        s.entities[0].kind = "enderman".into();
        assert_eq!(pick(&s), "pearls");
        s.in_lava = true;
        assert_eq!(pick(&s), "escape");
        s.in_lava = false;
        s.entities.clear();
        s.inventory[2] = Some(Item::new("ender_pearl", 13));
        assert_eq!(pick(&s), "pearls");
        s.inventory[2] = Some(Item::new("ender_pearl", 14));
        assert_eq!(pick(&s), "return");
        s.inventory[2] = Some(Item::new("ender_eye", 14));
        assert_eq!(pick(&s), "return");
    }

    #[test]
    fn first_table_preserves_leaf_drops_for_a_two_log_pick() {
        let mut w = GridWorld::flat();
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true)
            .with("creditsRun", true).with("allowPlace", true);
        let mut s = snapshot(&[("oak_planks", 4)]);
        s.integrated = true;
        s.block_reach = 4.5;
        s.recipes = vec![
            recipe("crafting_table", 1, &["oak_planks"; 4], 2, 2),
            recipe("stick", 4, &["oak_planks"; 2], 1, 2),
            recipe("oak_planks", 4, &["oak_log"], 1, 1),
            recipe("wooden_pickaxe", 1, &["oak_planks","oak_planks","oak_planks","stick","stick"], 3, 3),
        ].into();
        let expect = |s: &Snapshot, w: &GridWorld, a: Json, item: &str| {
            let result = go(s, w, a);
            assert_eq!(next(&result).get("arguments").and_then(|r| r.s("item")),
                Some(normalize(item).as_str()), "{result}");
        };
        expect(&s, &w, args.clone(), "crafting_table");
        for flag in ["creditsRun", "allowBreak", "allowPlace", "fastStart", "freshWorld"] {
            expect(&s, &w, args.clone().with(flag, false), "stick");
        }
        let nearby = s.feet().offset(1,0,0);
        w.set(nearby, "crafting_table");
        expect(&s, &w, args.clone(), "stick");
        w.set(nearby, "air");
        s.inventory[0] = Some(Item::new("crafting_table", 1));
        s.inventory[1] = Some(Item::new("stick", 2));
        s.inventory[2] = Some(Item::new("oak_log", 1));
        expect(&s, &w, args.clone(), "oak_planks");
        s.inventory[2] = Some(Item::new("oak_planks", 4));
        expect(&s, &w, args.clone(), "wooden_pickaxe");
        // No drops still buys just one handle batch from the second log.
        s.inventory[1] = None;
        expect(&s, &w, args.clone(), "stick");
        s.inventory[1] = Some(Item::new("stick", 4));
        s.inventory[2] = Some(Item::new("oak_planks", 2));
        assert_eq!(next(&go(&s, &w, args.clone())).s("kind"), Some("scout"));
        s.inventory[2] = Some(Item::new("oak_planks", 6));
        expect(&s, &w, args, "wooden_pickaxe");
    }

    #[test]
    fn first_pick_reserves_one_adjacent_log_for_two_meals_and_axe_handles() {
        let mut s = snapshot(&[("jungle_planks", 6), ("stick", 4), ("crafting_table", 1)]);
        s.integrated = true;
        s.block_reach = 4.5;
        s.recipes = vec![
            recipe("wooden_pickaxe", 1, &["jungle_planks","jungle_planks","jungle_planks","stick","stick"], 3, 3),
            recipe("jungle_planks", 4, &["jungle_log"], 1, 1),
        ].into();
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true).with("surveyLakes", true);
        let mut w = GridWorld::flat();
        let p = s.feet().offset(0,3,-1);
        w.set(p, "jungle_log");
        let result = go(&s, &w, args.clone());
        let step = next(&result);
        assert_eq!(step.b("starterTimber"), Some(true), "{result}");
        assert_eq!(step.b("noTerrainEdits"), Some(true));
        assert_eq!(step.get("observedAt"), Some(&Json::from(p.arr())));
        assert_eq!(step.get("arguments").unwrap().i("quantity"), Some(1));
        let mut events = EventStore::new("starter".into());
        events.push("mission_step_started", 0, step.clone());
        assert_eq!(next(&plan(&s, &w, &events, &args)).s("kind"), Some("craft"));
        for id in ["jungle_log", "jungle_planks", "coal", "charcoal", "cooked_beef"] {
            s.inventory[3] = Some(Item::new(id, 1));
            assert_eq!(next(&go(&s, &w, args.clone())).s("kind"), Some("craft"), "{id}");
        }
        s.inventory[3] = None;
        for flag in ["freshWorld", "fastStart", "allowBreak", "allowPlace", "surveyLakes"] {
            assert_eq!(next(&go(&s, &w, args.clone().with(flag, false))).s("kind"), Some("craft"), "{flag}");
        }
        for hazard in ["sand", "lava", "water"] {
            w.set(p.up(), hazard);
            assert_eq!(next(&go(&s, &w, args.clone())).s("kind"), Some("craft"), "{hazard}");
        }
        w.set(p.up(), "air");
        w.set(p, "air");
        w.set(p.offset(0, 0, -2), "jungle_log");
        assert_eq!(next(&go(&s, &w, args)).s("kind"), Some("craft"));
    }

    #[test]
    fn starter_log_funds_the_axe_after_private_mutton_batch_without_a_new_survey() {
        let mut s = snapshot(&[("stone_pickaxe", 1), ("wooden_pickaxe", 1), ("crafting_table", 1),
            ("furnace", 1), ("cobblestone", 3), ("jungle_planks", 1), ("cooked_mutton", 2)]);
        s.integrated = true;
        s.pos.y = 60.;
        s.recipes = vec![
            recipe("stone_axe", 1, &["cobblestone","cobblestone","cobblestone","stick","stick"], 3, 3),
            recipe("stick", 4, &["jungle_planks","jungle_planks"], 1, 2),
            recipe("jungle_planks", 4, &["jungle_log"], 1, 1),
        ].into();
        let args = mining("dragon").with("freshWorld", true).with("fastStart", true).with("surveyLakes", true);
        let mut w = GridWorld::flat();
        w.ground = 60;
        assert_eq!(next(&go(&s, &w, args.clone())).s("kind"), Some("scout"));
        s.inventory[7] = Some(Item::new("jungle_log", 1));
        for item in ["jungle_planks", "stick", "stone_axe"] {
            let result = go(&s, &w, args.clone());
            let step = next(&result);
            assert_eq!(step.s("tool"), Some("crafting.craft"), "{result}");
            assert_eq!(step.get("arguments").unwrap().s("item"), Some(normalize(item).as_str()));
            if item == "jungle_planks" {
                s.inventory[7] = None;
                s.inventory[5] = Some(Item::new("jungle_planks", 5));
            } else if item == "stick" {
                s.inventory[7] = Some(Item::new("stick", 4));
                s.inventory[5] = Some(Item::new("jungle_planks", 3));
            }
        }
    }

    #[test]
    fn optional_timber_limits_unverified_replans_and_counts_mixed_boards() {
        let mut w = GridWorld::flat();
        w.ground = 52;
        for x in -6..=6 {
            for z in -6..=6 { w.set(BlockPos::new(x,63,z), "dirt"); }
        }
        w.set(BlockPos::new(2,64,0), "poplar_log");
        let a = mining("dragon").with("freshWorld", true);
        let mut s = snapshot(&[("wooden_pickaxe",1), ("stick",2), ("crafting_table",1),
            ("poplar_log", 4), ("spruce_planks", 2), ("poplar_planks", 1)]);
        let mut events = EventStore::new("timber".into());
        let step = next(&plan(&s, &w, &events, &a)).clone();
        assert_eq!(step.b("optionalTimber"), Some(true));
        events.push("mission_step_started", 0, step.clone());
        assert_eq!(next(&plan(&s, &w, &events, &a)).b("optionalTimber"), Some(true));
        events.push("mission_gather_replanned", 0, step.clone());
        events.push("mission_step_started", 0, step.clone());
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
        // A required log remains available even during the optional cooldown.
        let required = resource("log", 5).with("pinnedGather", true).with("allowBreak", true);
        assert_eq!(next(&plan(&s, &w, &events, &required)).s("kind"), Some("gather"));
        for reset in ["mission_step_verified", "world_joined"] {
            let mut history = EventStore::new("reset".into());
            for _ in 0..2 { history.push("mission_step_started", 0, step.clone()); }
            history.push(reset, 0, step.clone());
            assert_eq!(next(&plan(&s, &w, &history, &a)).b("optionalTimber"), Some(true));
        }
        s.millis = 90_000;
        assert_eq!(next(&plan(&s, &w, &events, &a)).b("optionalTimber"), Some(true));
        s.inventory[5] = Some(Item::new("poplar_planks", 2));
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
        s.inventory[3] = Some(Item::new("poplar_log", 6));
        assert_eq!(next(&plan(&s, &w, &events, &a)).s("kind"), Some("scout"));
    }

    #[test]
    fn optional_timber_skips_deep_roots_but_keeps_a_reversible_side_step() {
        let mut w = GridWorld::flat();
        w.ground = 52;
        for x in -6..=6 {
            for z in -6..=6 { w.set(BlockPos::new(x,63,z), "dirt"); }
        }
        let s = snapshot(&[("wooden_pickaxe", 1), ("stick", 2), ("poplar_log", 1)]);
        let a = mining("dragon").with("freshWorld", true);
        let root = BlockPos::new(1, 63, 0);
        w.set(root, "air");
        w.set(root.down(), "poplar_log");
        w.set(root.down().down(), "dirt");
        assert!(interact::exposed_hit(&w, s.eye(), root.down()).is_some());
        assert_eq!(next(&go(&s, &w, a.clone())).s("kind"), Some("scout"));
        w.set(root, "poplar_log");
        w.set(root.down(), "dirt");
        let result = go(&s, &w, a.clone());
        assert_eq!(next(&result).get("observedAt"), Some(&Json::from(root.arr())), "{result}");
        w.set(s.feet().up().up(), "dirt");
        assert_eq!(next(&go(&s, &w, a)).s("kind"), Some("scout"));
    }

    #[test]
    fn nearby_branches_fund_shield_boards_before_the_tree_is_left_behind() {
        // S23 had 11 boards in planks and logs, then returned to these
        // same two branches after cooking, axe handles and nine ingots.
        let mut s = snapshot(&[("wooden_pickaxe",1),("crafting_table",1),("stick",2),
            ("oak_log",2),("oak_planks",3)]);
        s.integrated=true;
        s.block_reach=4.5;
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut w=GridWorld::flat();
        w.ground=52;
        for x in -6..=6 {
            for z in -6..=6 { w.set(BlockPos::new(x,63,z),"grass_block"); }
        }
        let f=s.feet();
        for dx in [-2,-1,1,2] {
            let p=f.offset(dx,4,1);
            let landing=f.offset(dx,0,1);
            w.set(p,"oak_log");
            w.set(landing,"short_grass");
            let step=next(&go(&s,&w,a.clone())).clone();
            assert_eq!(step.get("observedAt"),Some(&Json::from(p.arr())),"{step}");
            assert_eq!(step.b("noTerrainEdits"),Some(true));
            assert_eq!(step.b("optionalTimber"),Some(true));
            let mut events = EventStore::new("branch".into());
            for _ in 0..2 { events.push("mission_step_started", 0, step.clone()); }
            assert_ne!(next(&plan(&s,&w,&events,&a)).b("optionalTimber"),Some(true));
            for (q,id) in [(landing,"water"),(landing.down(),"air"),(p.down(),"oak_leaves"),
                (p.up(),"sand"),(f.offset(dx.signum(),0,0),"cactus")] {
                let mut blocked=w.clone();
                blocked.set(q,id);
                assert_ne!(next(&go(&s,&blocked,a.clone())).b("optionalTimber"),Some(true),"{q:?} {id}");
            }
            s.block_reach=2.;
            assert_ne!(next(&go(&s,&w,a.clone())).b("optionalTimber"),Some(true));
            s.block_reach=4.5;
            w.set(p,"air");
            w.set(landing,"air");
        }
    }

    #[test]
    fn initial_stone_search_can_reach_a_second_visible_tree_without_cooked_food() {
        let mut s=snapshot(&[("wooden_pickaxe",1), ("crafting_table",1), ("stick",2),
            ("oak_log",2), ("oak_planks",3)]);
        s.integrated=true;
        s.block_reach=4.5;
        s.recipes=vec![recipe("oak_planks",4,&["oak_log"],1,1)].into();
        let mut w=GridWorld::flat();
        w.ground=52;
        for x in -10..=10 {
            for z in -10..=10 { w.set(BlockPos::new(x,63,z),"grass_block"); }
        }
        let root=s.feet().offset(7,0,1);
        w.set(root,"oak_log");
        w.set(root.up(),"oak_log");
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true).with("surveyLakes",true);
        let result=go(&s,&w,a.clone());
        let step=next(&result);
        assert_eq!(step.b("optionalTimber"),Some(true),"{result}");
        assert_eq!(step.b("noTerrainEdits"),Some(true));
        assert_eq!(step.get("observedAt"),Some(&Json::from(root.arr())));
        let mut events=EventStore::new("trunk".into());
        for _ in 0..2 { events.push("mission_step_started",0,step.clone()); }
        assert_eq!(next(&plan(&s,&w,&events,&a)).s("kind"),Some("scout"));
        s.food=18;
        assert_eq!(next(&go(&s,&w,a.clone())).s("kind"),Some("scout"));
        s.food=20;
        s.inventory[3]=Some(Item::new("oak_log",6));
        assert_eq!(next(&go(&s,&w,a)).s("kind"),Some("scout"));
    }

    #[test]
    fn short_iron_pick_budget_marks_the_wood_return_across_stair_heights() {
        let mut s=snapshot(&[("stone_pickaxe",1),("stone_axe",1),("cooked_mutton",2),
            ("crafting_table",1),("furnace",1),("iron_chestplate",1),("jungle_planks",1),
            ("cobblestone",70),("wooden_pickaxe",1),("iron_ingot",6)]);
        s.integrated=true;
        s.block_reach=4.5;
        let pick=s.inventory[0].as_mut().unwrap();
        pick.damage=pick.max_damage-119;
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let mut w=GridWorld::flat();
        w.ground=36;
        s.pos.y=36.;
        let lower=go(&s,&w,a.clone());
        assert_eq!(next(&lower).b("returnForHandles"),Some(true),"{lower}");
        assert_eq!(next(&lower).get("lookFor"),Some(&Json::from(LOGS.to_vec())));
        s.on_ground=false;
        let landing=go(&s,&w,a.clone());
        assert_eq!(next(&landing).b("returnForHandles"),Some(true),"{landing}");
        assert_eq!(next(&landing).s("tool"),None);
        s.on_ground=true;
        w.ground=38;
        s.pos.y=38.;
        let higher=go(&s,&w,a.clone().with("returnForHandles",true));
        assert_eq!(next(&higher).get("lookFor"),Some(&Json::from(LOGS.to_vec())),"{higher}");
        // A fresh, unrelated request at the higher landing can still mine.
        let fresh=go(&s,&w,a);
        assert_eq!(next(&fresh).get("lookFor").and_then(Json::as_array).and_then(|v|v.first())
            .and_then(Json::as_str),Some("iron_ore"),"{fresh}");
    }

    #[test]
    fn chestplate_miner_finishes_first_iron_bill_before_climbing_for_shield_wood() {
        let mut s=snapshot(&[("stone_pickaxe",1),("stone_axe",1),("cooked_beef",2),("stick",2),
            ("crafting_table",1),("furnace",1),("iron_chestplate",1),("oak_planks",1),
            ("cobblestone",83),("wooden_pickaxe",1)]);
        s.integrated=true;
        s.block_reach=4.5;
        s.pos.y=39.;
        s.recipes=vec![recipe("stone_pickaxe",1,&["cobblestone","cobblestone","cobblestone","stick","stick"],3,3)].into();
        let mut w=GridWorld::flat();
        w.ground=39;
        let a=mining("dragon").with("freshWorld",true).with("fastStart",true)
            .with("surveyLakes",true).with("creditsRun",true);
        let pick=s.inventory[0].as_mut().unwrap();
        pick.damage=pick.max_damage-4;
        let planned=go(&s,&w,a.clone());
        assert_eq!(next(&planned).b("tripPick"),Some(true),"{planned}");
        let mut events=EventStore::new("trip".into());
        events.push("mission_step_started",0,next(&planned).clone());
        assert_eq!(next(&plan(&s,&w,&events,&a)).b("tripPick"),None);
        s.inventory[0]=Some(Item::new("stone_pickaxe",1));
        s.inventory[3]=None;
        for amount in [0,1,7,8] {
            s.inventory[10]=(amount>0).then(||Item::new("raw_iron",amount));
            let result=go(&s,&w,a.clone());
            let ids=next(&result).get("lookFor").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
            assert_eq!(ids.first().and_then(Json::as_str),Some(if amount<8 {"iron_ore"} else {"oak_log"}),"{result}");
        }
        s.inventory[10]=None;
        let returned=go(&s,&w,a.clone().with("returnForHandles",true));
        assert_eq!(next(&returned).get("lookFor"),Some(&Json::from(LOGS.to_vec())),"{returned}");
        s.inventory[0].as_mut().unwrap().damage=100;
        let short=go(&s,&w,a);
        assert_eq!(next(&short).get("lookFor"),Some(&Json::from(LOGS.to_vec())),"{short}");
    }

    #[test]
    fn provision_timber_from_reachable_tree_only_before_leaving_surface() {
        let mut w=GridWorld::flat();
        w.ground=52;
        for x in -6..=6 {
            for z in -6..=6 {w.set(BlockPos::new(x,63,z),"dirt");}
        }
        w.set(BlockPos::new(2,64,0),"oak_log");
        let mut s=snapshot(&[("wooden_pickaxe",1),("stick",2)]);
        let dragon=args("dragon").with("allowBreak",true).with("pinnedGather",true);
        assert_eq!(next(&go(&s,&w,dragon.clone())).s("kind"),Some("gather"));
        assert_eq!(next(&go(&s,&w,args("tools").with("allowBreak",true).with("pinnedGather",true))).s("kind"),Some("scout"));
        s.inventory[3]=Some(Item::new("oak_log",4));
        assert_eq!(next(&go(&s,&w,dragon.clone())).s("kind"),Some("scout"));
        let fresh = dragon.with("freshWorld",true);
        assert_eq!(next(&go(&s,&w,fresh.clone())).s("kind"),Some("gather"));
        s.inventory[4] = Some(Item::new("coal",3));
        assert_eq!(next(&go(&s,&w,fresh)).s("kind"),Some("scout"));
    }
}
