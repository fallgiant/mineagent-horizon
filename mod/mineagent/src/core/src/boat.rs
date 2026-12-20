//! Optional surface crossings. A dispatch is not a receipt. The client
//! must observe placement, the matching passenger link, and a dry landing or a confirmed surface transfer above the destination.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{BlockPos, Vec3, look_angles, view_vector, wrap_degrees, yaw_of},
    inventory,
    snapshot::{Controls, Crosshair, Snapshot},
    workshop,
};
use std::collections::BTreeMap;
mod forage;

type Step = (String, Json);
const WOOD: &[&str] = &[
    "oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry", "pale_oak",
    "poplar", "bamboo",
];
const MIN_WATER: i32 = 24;

// Gathering three trunks, converting them, deploying a table and collecting
// it can take longer than swimming a short channel. Keep short crossings
// available when the hull has already been paid for.
fn crossing_span(s: &Snapshot) -> i32 {
    if s.inventory
        .iter()
        .take(36)
        .flatten()
        .any(|i| i.count > 0 && hull(i.short()))
    {
        MIN_WATER
    } else if enough_wood(s) {
        32
    } else {
        44
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Launch,
    Spawn,
    Board,
    Mount,
    Sail,
    Land,
    Recover,
}

// Diagnostic only. The controller may retarget the launch bank on a
// failed crossing. Keep all reported distances relative to the original
// destination and distinguish a requested dismount from its result.
#[derive(Default)]
struct Voyage {
    destination: Option<Vec3>,
    steering: Option<&'static str>,
    dismount: Option<(&'static str, u64, Vec3, f32)>,
    result: Option<&'static str>,
}

// Pinned Horizon Boat::wear_off_hurt subtracts one each tick and
// hurt_boat_result requires strictly more than 40. Full empty-hand hits
// add ten. Eight hits five ticks apart peak at 45, six only reach 35.
// Budget two extra recharges and time for the dropped item to arrive.
const RECOVERY_CLICKS: u8 = 10;
const RECOVERY_TICKS: u64 = 68;

#[derive(Clone, Copy)]
struct Fetch {
    started: u64,
    axis: Vec3,
    // Fixed once at launch. Zero for a straight pickup.
    shift: Vec3,
    returning: bool,
}

#[derive(Default)]
struct Recovery {
    permitted: bool,
    deployed: Option<i32>,
    anchor: Vec3,
    clicks: u8,
    last_click: Option<u64>,
    aimed: u8,
    picked: u8,
    ready: u8,
    last_gate: Option<&'static str>,
    last_strength: f32,
    gone: bool,
    last_hull: Option<Vec3>,
    gone_tick: Option<u64>,
    coast_until: Option<u64>,
    pickup_pulses: u8,
    last_pulse: Option<u64>,
    // An isolated drop can justify a short surface step, never a receipt.
    drop_id: Option<i32>,
    drop_rejected: bool,
    fetch: Option<Fetch>,
    bank_drop: Option<Vec3>,
    shallow_ticks: u8,
    turn: Option<Json>,
    nearby_item: Option<(i32, Vec3)>,
    item_tick: Option<u64>,
    settling: bool,
    status: Option<&'static str>,
}

#[derive(Default)]
pub struct Boat {
    food_coast: forage::Coast,
    recovery: Recovery,
    last_recovery: Option<Json>,
    voyage: Voyage,
    // A one-shot extension after surface arrival, never a replacement for the solution.
    dock: Option<(Vec3, u64)>,
    dock_checked: bool,
    wade: Option<(BlockPos, BlockPos)>,
    phase: Phase,
    coast: Option<(BlockPos, Vec3, u64)>,
    lookout: Option<(BlockPos, Vec3, u64)>,
    timber: crate::forage::Forage,
    detours: u8,
    target: Vec3,
    bank: Vec3,
    launch: Vec3,
    item: String,
    count: u32,
    id: Option<i32>,
    phase_tick: u64,
    retry_after: u64,
    old: Vec<i32>,
    preparation: u8,
    supply_base: Option<BlockPos>,
    shore_walks: u8,
    refusals: u8,
    gathered: u8,
    last_request: Option<(String, u64, Option<u32>)>,
    started: u64,
    best: f64,
    progress: u64,
    previous: Option<(u64, f32, Vec3)>,
    returning: bool,
    afloat: bool,
    launch_failures: u8,
    bypass: Option<(Vec3, u64)>,
    bypass_exit: Option<Vec3>,
    diversions: u8,
    probe_after: u64,
    outcome: &'static str,
}

fn hull(id: &str) -> bool {
    id == "bamboo_raft"
        || id
            .strip_suffix("_boat")
            .is_some_and(|wood| wood != "bamboo" && WOOD.contains(&wood))
}
fn supported(w: &dyn BlockView, mut p: BlockPos) -> bool {
    for _ in 0..12 {
        let Some(b) = w.block(p) else { return false };
        if !b.full() || !b.standable() || b.fluid != Fluid::None {
            return false;
        }
        if !b.falls {
            return true;
        }
        if !matches!(b.id.as_str(), "sand" | "red_sand" | "gravel") {
            return false;
        }
        p = p.down();
    }
    false
}
fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    supported(w, p.down())
        && [p, p.up()].into_iter().all(|q| {
            w.block(q).is_some_and(|b| {
                b.is_air() || matches!(b.id.as_str(), "short_grass" | "snow" | "leaf_litter")
            })
        })
}
fn water(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }))
        && [p.up(), p.up().up()]
            .into_iter()
            .all(|q| w.block(q).is_some_and(|b| b.is_air()))
}
fn footprint(w: &dyn BlockView, p: Vec3) -> bool {
    [-0.69, 0.69].into_iter().all(|x| {
        [-0.69, 0.69]
            .into_iter()
            .all(|z| water(w, p.add(Vec3::new(x, 0., z)).block()))
    })
}
fn hazard(s: &Snapshot, p: Vec3) -> bool {
    s.entities.iter().any(|e| {
        e.alive && (e.hostile || e.fuse_lit || e.targeting_me) && e.pos.distance_sqr(p) < 49.
    })
}
fn surface(s: &Snapshot, w: &dyn BlockView) -> Option<Vec3> {
    if s.eye_in_water || s.in_lava || s.air < 180 || s.health < 12. {
        return None;
    }
    let p = [s.feet(), s.feet().down()]
        .into_iter()
        .find(|&p| water(w, p))?;
    // While bobbing at the surface the fluid-contact bit briefly drops.
    let y = p.y as f64 + 1.;
    if !s.in_water && (s.on_ground || (s.pos.y - y).abs() > 0.3) {
        return None;
    }
    Some(Vec3::new(s.pos.x, y, s.pos.z))
}

// Natural kelp and seagrass can be swum through. A bubble column,
// waterlogged solid or flowing current is not a safe alternative.
fn swimmable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "water" | "seagrass" | "tall_seagrass" | "kelp" | "kelp_plant"
        ) && b.passable()
            && !b.dangerous
            && matches!(b.fluid, Fluid::Water { source: true, .. })
    })
}

fn swim_surface(w: &dyn BlockView, p: BlockPos) -> bool {
    swimmable(w, p)
        && [p.up(), p.up().up()]
            .into_iter()
            .all(|r| w.block(r).is_some_and(|b| b.is_air()))
}

// Dismounting without a bank may put the player on the hull. Only step
// off over clear, deep source water with enough time to take a breath.
fn clear_pool(s: &Snapshot, w: &dyn BlockView, pos: Vec3, y: i32) -> bool {
    let p = pos.block();
    !hazard(s, pos)
        && !s.eye_in_water
        && !s.in_lava
        && s.air >= 180
        && s.health >= 12.
        && (-1..=1).all(|x| {
            (-1..=1).all(|z| {
                let q = BlockPos::new(p.x + x, y, p.z + z);
                swim_surface(w, q) && swimmable(w, q.down())
            })
        })
}

// A rider standing on the hull above a shallow shelf has no dry
// pathfinding origin. Cross only a short apron of still water over
// supported footing, with dry space to continue inland. Recheck the
// entire swept player width, including any fractional dismount offset.
fn wade_lane(s: &Snapshot, w: &dyn BlockView, from: BlockPos, bank: BlockPos) -> bool {
    let at = bank.bottom_center();
    let dx = (bank.x - from.x).signum();
    let dz = (bank.z - from.z).signum();
    // A narrow beach can have a perfectly usable one-step exit.
    // Keep the extra jump clearance over the takeoff block below.
    let exit = bank.offset(dx, 0, dz);
    if s.eye_in_water || s.in_lava || s.on_fire || s.air < 180 || s.health < 12.
        || s.hurt_time > 0 || s.damage_taken > 0. || hazard(s, s.pos) || hazard(s, at)
        || (s.pos.y - at.y).abs() > 1.1 || s.pos.sub(at).horizontal_length() > 4.
        || !pickup_support(w, at)
        || !(dry(w, exit) || dry(w, exit.up()) && supported(w, exit.down()))
    {
        return false;
    }
    for x in (s.pos.x.min(at.x) - 0.31).floor() as i32..=(s.pos.x.max(at.x) + 0.31).floor() as i32 {
        for z in (s.pos.z.min(at.z) - 0.31).floor() as i32..=(s.pos.z.max(at.z) + 0.31).floor() as i32 {
            let p = BlockPos::new(x, bank.y, z);
            let start_row = (x - from.x) * dx + (z - from.z) * dz <= 0;
            if w.block(p.up().up()).is_none_or(|b| !b.is_air())
                || !(dry(w, p) || swim_surface(w, p.down())
                    && (supported(w, p.down().down())
                        || start_row && swimmable(w, p.down().down())))
            {
                return false;
            }
        }
    }
    true
}

fn shallow_bank(s: &Snapshot, w: &dyn BlockView, y: i32, target: Vec3) -> Option<(BlockPos, BlockPos)> {
    let from = BlockPos::new(s.feet().x, y + 1, s.feet().z);
    if !s.on_ground || s.in_water || !swim_surface(w, from.down()) {
        return None;
    }
    let mut stops = Vec::new();
    for (dx, dz) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
        for n in 1..=3 {
            let bank = from.offset(n * dx, 0, n * dz);
            if dry(w, bank) {
                if wade_lane(s, w, from, bank) {
                    stops.push(bank);
                }
                break;
            }
        }
    }
    stops.into_iter().min_by_key(|b| (b.dist_sqr(from), b.dist_sqr(target.block())))
        .map(|bank| (from, bank))
}

// Preparation from above never authorizes a jump or a remote placement.
// Confirm the same broad water surface along the bearing, then check the
// sightline from the actual eye. A ridge on the near side can hide it all.
fn high_coast(s: &Snapshot, w: &dyn BlockView, target: Vec3) -> bool {
    let delta = target.sub(s.pos).horizontal();
    let dir = delta.normalize();
    // The last tree can be well inland. Check farther stretches before
    // dropping below its elevation. Never extrapolate beyond the goal or
    // skip a broken near crossing to count the far side as a continuous bay.
    let span = crossing_span(s);
    for start in [10, 20, 30] {
        let end = start + span;
        if delta.length() < end as f64 {
            break;
        }
        let column = s.pos.add(dir.scale(end as f64)).block();
        let min_drop = if start == 10 { 4 } else { 0 };
        for drop in min_drop..=28 {
            let surface = column.offset(0, -drop - 1, 0);
            if !water(w, surface) {
                continue;
            }
            let point = |i: i32| {
                Vec3::new(
                    s.pos.x + dir.x * i as f64,
                    surface.y as f64 + 0.9,
                    s.pos.z + dir.z * i as f64,
                )
            };
            if (10..start).step_by(10).any(|i| water(w, point(i).block())) {
                continue;
            }
            if (start..=end).all(|i| water(w, point(i).block()) && footprint(w, point(i)))
                && crate::combat::line_of_sight(w, s.eye(), point(end))
                && [4, 10, 16]
                    .into_iter()
                    .any(|offset| crate::combat::line_of_sight(w, s.eye(), point(end - offset)))
            {
                return true;
            }
        }
    }
    false
}

fn unoccupied(s: &Snapshot, hit: Vec3) -> bool {
    !s.entities
        .iter()
        .any(|e| e.alive && e.pos.distance_sqr(hit) < 4. && e.short_kind() != "item")
}

fn bank_launch(w: &dyn BlockView, bank: Vec3, target: Vec3) -> Option<Vec3> {
    launch_lane(w, bank, target, MIN_WATER)
}
fn launch_lane(w: &dyn BlockView, bank: Vec3, target: Vec3, span: i32) -> Option<Vec3> {
    if target.sub(bank).horizontal_length() < span as f64 + 2. {
        return None;
    }
    let yaw = yaw_of(target.sub(bank));
    for turn in [0., -22.5, 22.5] {
        let dir = view_vector(yaw + turn, 0.);
        for dy in [1., 2.] {
            let hit = bank
                .add(dir.scale(2.2))
                .add(Vec3::new(0., 8. / 9. - dy, 0.));
            // Item raycasts include fluids; the ordinary crosshair does not.
            if !footprint(w, hit) {
                continue;
            }
            if (1..=span).all(|i| {
                let p = hit.add(dir.scale(i as f64));
                water(w, p.block()) && footprint(w, p)
            }) {
                return Some(hit);
            }
        }
    }
    None
}

fn walk(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
    use crate::path::{self, Goal, PathContext};
    if !dry(w, p) || p == s.feet() || p.dist_sqr(s.feet()) > 24 * 24 {
        return None;
    }
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_place = false;
    ctx.allow_break = false;
    ctx.allow_parkour = false;
    ctx.allow_water = false;
    ctx.max_fall = 1;
    let route = path::plan(&ctx, s.feet(), &Goal::Block(p), 360);
    if !route.complete
        || route.moves.len() > 28
        || route.moves.iter().any(|m| {
            !dry(w, m.to) || hazard(s, m.to.center()) || m.place.is_some() || !m.breaks.is_empty()
        })
    {
        return None;
    }
    Some((
        "baritone.goto".into(),
        Json::obj()
            .with("x", p.x)
            .with("y", p.y)
            .with("z", p.z)
            .with("allowBreak", false)
            .with("allowPlace", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("avoidHostiles", true)
            .with("maxFall", 1),
    ))
}

// Count carried log-tag members for crafting, but only target natural
// unstripped trunks in the world. Each matching log yields four planks.
// Match workshop::available: neither the offhand nor armor slots can
// supply a recipe. Keep hull ownership checks on the whole inventory.
fn supply_count(s: &Snapshot, id: &str) -> u32 {
    s.inventory.iter().take(36).flatten()
        .filter(|item| item.short() == id).map(|item| item.count).sum()
}

fn usable_logs(s: &Snapshot, wood: &str) -> u32 {
    if wood == "bamboo" {
        return 0;
    }
    ["log", "wood"]
        .iter()
        .map(|kind| {
            supply_count(s, &format!("{wood}_{kind}")) + supply_count(s, &format!("stripped_{wood}_{kind}"))
        })
        .sum()
}
fn board_supply(s: &Snapshot, wood: &str) -> u32 {
    supply_count(s, &format!("{wood}_planks")) + 4 * usable_logs(s, wood)
}

fn enough_wood(s: &Snapshot) -> bool {
    let counts = WOOD.iter().map(|wood| board_supply(s, wood));
    counts.clone().max().unwrap_or_default() >= 5
        && (supply_count(s, "crafting_table") > 0 || counts.sum::<u32>() >= 9)
}

// A trunk with leaves nearby is evidence for natural wood. Do not
// substitute an isolated pillar or use an unobserved trunk as a target.
fn canopy(w: &dyn BlockView, p: BlockPos, log: &str) -> bool {
    for h in 1..=6 {
        let q = p.offset(0, h, 0);
        if [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)]
            .into_iter()
            .any(|(x, z)| {
                w.block(q.offset(x, 0, z))
                    .is_some_and(|b| crate::forage::canopy_matches(log, &b.id))
            })
        {
            return true;
        }
        if !w
            .block(q)
            .is_some_and(|b| b.id == log || (h == 1 && b.is_air()))
        {
            break;
        }
    }
    false
}

fn prepare(s: &Snapshot, w: &dyn BlockView, gather: bool) -> Option<Step> {
    let mut stock = BTreeMap::new();
    for i in s.inventory.iter().take(36).flatten() {
        *stock.entry(inventory::normalize(&i.id)).or_insert(0u32) += i.count;
    }
    let craft = |id: &str| {
        let r = workshop::find_recipe(s, id)?;
        if r.ingredients.is_empty() || !workshop::can_craft(r, &stock) {
            return None;
        }
        Some((
            "crafting.craft".into(),
            Json::obj()
                .with("item", inventory::normalize(id))
                .with("count", r.result_count.max(1))
                .with("recipeId", r.id.as_str())
                .with("autoCraftingTable", true)
                .with("cleanupPlacedTable", true),
        ))
    };
    let table = supply_count(s, "crafting_table") > 0
        || crate::interact::nearest_block(s, w, "crafting_table", 4).is_some();
    // Finish a funded hull before converting any other species. A log
    // stack is a compact mixed-use reserve, not the same as ready planks.
    if table {
        for &wood in WOOD {
            if supply_count(s, &format!("{wood}_planks")) < 5 { continue; }
            let boat = if wood == "bamboo" { "bamboo_raft".into() } else { format!("{wood}_boat") };
            if let Some(job) = craft(&boat) { return Some(job); }
        }
    } else if enough_wood(s) && let Some(job) = craft("crafting_table") {
        // Spend loose planks first. Converting two logs before making a
        // table from four spare boards can split the five matching planks.
        return Some(job);
    }
    let mut species = WOOD.to_vec();
    species.sort_by_key(|wood| {
        let available = board_supply(s, wood);
        let ready = supply_count(s, &format!("{wood}_planks"));
        // Prefer one finishing conversion over two on a larger log stack.
        (available < 5, 5u32.saturating_sub(ready).div_ceil(4), std::cmp::Reverse(available))
    });
    for wood in species {
        let planks = format!("{wood}_planks");
        if usable_logs(s, wood) > 0
            && supply_count(s, &planks) < if table { 5 } else { 9 }
            && let Some(job) = craft(&planks)
        {
            return Some(job);
        }
    }
    if !gather || enough_wood(s) {
        return None;
    }
    adjacent_log(s, w)
}

/// Campaign owns route length, permission and retries. Never take a detour,
/// dispatch crafting or assume a mine request produced an inventory gain.
pub(crate) fn reserve_log(s: &Snapshot, w: &dyn BlockView) -> Option<(String, Json)> {
    if !s.in_world
        || s.dead
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle_id.is_some()
        || s.vehicle.is_some()
        || s.screen_open
        || s.menu.is_some()
        || !s.pos.is_finite()
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || s.health < 12.
        || s.food < 10
        || hazard(s, s.pos)
        || !dry(w, s.feet())
        || s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.count > 0 && hull(i.short()))
        || enough_wood(s)
        || WOOD.iter().map(|wood| board_supply(s, wood)).sum::<u32>() >= 12
    {
        return None;
    }
    adjacent_log(s, w)
}

// Two single-species four-board stacks can pay for a table, but a
// third unrelated log would leave us at the twelve-board reserve ceiling
// with no craftable hull. Apply the same constraint to detours and to
// fresh sightings after arrival. Keep the old caps on walks and cuts.
fn need_matching_log(s: &Snapshot) -> bool {
    let stock = WOOD.iter().map(|wood| board_supply(s, wood));
    stock.clone().sum::<u32>() >= 8 && stock.max().unwrap_or(0) < 5
}

fn adjacent_log(s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
    // Inspect one local volume regardless of how many species are supported.
    // Detached stumps do not hide a still-attached upper log after two cuts.
    let matching_only = need_matching_log(s);
    let mut candidates = Vec::new();
    for y in 0..=3 {
        for x in -3..=3 {
            for z in -3..=3 {
                let p = s.feet().offset(x, y, z);
                let Some(block) = w.block(p) else { continue };
                let Some(wood) = block.id.strip_suffix("_log") else {
                    continue;
                };
                if !WOOD.contains(&wood)
                    || wood == "bamboo"
                    || (matching_only && board_supply(s, wood) == 0)
                    || !block.breakable()
                    || block.dangerous
                    || !crate::interact::clear_pick_in_reach(w, s.eye(), p, p.center(), 4.2)
                    || !canopy(w, p, &block.id)
                    || !crate::clear_area::visible_target(w, s.eye(), p)
                    || s.entities
                        .iter()
                        .any(|e| e.alive && e.pos.block().down() == p)
                    || [
                        p.up(),
                        p.offset(1, 0, 0),
                        p.offset(-1, 0, 0),
                        p.offset(0, 0, 1),
                        p.offset(0, 0, -1),
                    ]
                    .into_iter()
                    .any(|q| {
                        w.block(q)
                            .is_none_or(|b| b.falls || b.dangerous || b.fluid != Fluid::None)
                    })
                {
                    continue;
                }
                let matching = board_supply(s, wood);
                candidates.push((
                    std::cmp::Reverse(matching),
                    p.center().distance_sqr(s.eye()),
                    block.id,
                    p,
                ));
            }
        }
    }
    let (_, _, log, p) = candidates
        .into_iter()
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))?;
    Some((
        "baritone.mine".into(),
        Json::obj()
            .with("blocks", vec![inventory::normalize(&log)])
            .with("quantity", 1)
            .with("allowBreak", false)
            .with("observedAt", p.arr()),
    ))
}

impl Boat {
    pub(crate) fn needs_reserve(&self) -> bool {
        // After an observed hull loss the next stretch of timber may
        // end long before the first treeless coast. The caller still
        // checks fresh solo permissions, journey length and stock, and
        // reserve_log only accepts a reachable natural log.
        self.refusals >= 3 && self.outcome == "supply_unavailable"
            || self.outcome == "landed"
                && self.recovery.permitted
                && self.recovery.gone
                && self.recovery.clicks > 0
                && matches!(self.recovery.status, Some("timed_out" | "missed_drop"))
    }

    pub(crate) fn note_reserve(&mut self) {
        self.gathered = self.gathered.saturating_add(1);
    }

    pub fn active(&self) -> bool {
        self.phase != Phase::Idle
    }
    // A saved or interrupted crossing can leave both feet on a hull. Its
    // collision surface is a walking origin, never proof of ownership.
    pub(crate) fn resume_deck(
        &mut self, s: &Snapshot, w: &dyn BlockView, allow_break: bool,
    ) -> Option<BlockPos> {
        if self.active() || (self.wade.is_some() && s.tick < self.retry_after)
            || !s.integrated || !s.in_world || s.creative || s.dead
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || !s.vehicle_observed || s.vehicle_id.is_some() || s.vehicle.is_some()
            || !s.on_ground || s.in_water || s.gliding || s.screen_open || s.menu.is_some()
            || !s.pos.is_finite() || !s.vel.is_finite() || s.vel.horizontal_length() > 0.055
            || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
        {
            return None;
        }
        let mut decks = s.entities.iter().filter(|e| {
            let d = s.pos.sub(e.pos);
            e.alive && hull(e.short_kind()) && d.is_finite()
                && d.x.abs().max(d.z.abs()) <= 0.6875 && (d.y - 0.5625).abs() < 0.09
                && e.vel.horizontal_length() <= 0.055
        });
        let deck = decks.next()?;
        if decks.next().is_some() { return None; }
        let (from, bank) = shallow_bank(s, w, s.feet().y - 1, self.target)?;
        if !(allow_break && self.outcome == "missed_landing"
            && self.id == Some(deck.id) && self.recovery.deployed == Some(deck.id)
            && self.recovery.permitted && self.item == deck.short_kind()
            && s.empty_boat_ids.contains(&deck.id)
            && s.tick.checked_sub(self.phase_tick).is_some_and(|age| age <= 80))
        {
            self.recovery = Recovery::default();
        }
        self.wade = Some((from, bank));
        self.transition(s, Phase::Land);
        Some(bank)
    }

    pub fn report(&self) -> Json {
        let last_launch = self.voyage.destination.map(|dest| {
            let launch_yaw = yaw_of(self.launch.sub(self.bank));
            let offset = wrap_degrees(launch_yaw - yaw_of(dest.sub(self.bank)));
            let remaining = |p: Vec3| dest.sub(p).horizontal_length();
            let dismount = self.voyage.dismount.map(|(reason, tick, pos, yaw)| {
                Json::obj()
                    .with("reason", reason)
                    .with("tick", tick)
                    .with("yaw", yaw)
                    .with("remaining", remaining(pos))
                    .with("fromLaunch", pos.sub(self.launch).horizontal_length())
            });
            Json::obj()
                .with("tick", self.started)
                .with("source", if self.afloat { "surface" } else { "bank" })
                .with("plannedHit", self.launch.arr())
                .with("offsetDegrees", offset)
                .with("checkedLaneBlocks", MIN_WATER)
                .with("startRemaining", remaining(self.bank))
                .with(
                    "lastPilotRemaining",
                    self.previous.map(|(_, _, p)| remaining(p)),
                )
                .with("steering", self.voyage.steering)
                .with("columnBank", self.dock.map(|(bank, _)| bank.arr()))
                .with("pickupCoastUntil", self.recovery.coast_until)
                .with("dismount", dismount)
                .with("result", self.voyage.result)
        });
        Json::obj()
            .with("lastLaunch", last_launch)
            .with("recovery", self.recovery.status)
            .with(
                "recoveryTrace",
                self.recovery.status.map(|_| {
                    Json::obj()
                        .with("aimTicks", self.recovery.aimed)
                        .with("crosshairTicks", self.recovery.picked)
                        .with("chargedTicks", self.recovery.ready)
                        .with("lastGate", self.recovery.last_gate)
                        .with("lastStrength", self.recovery.last_strength)
                        .with("clicks", self.recovery.clicks)
                        .with("lastClickTick", self.recovery.last_click)
                        .with("hullGone", self.recovery.gone)
                        .with("lastHull", self.recovery.last_hull.map(Vec3::arr))
                        .with("pickupPulses", self.recovery.pickup_pulses)
                        .with("dryIntercept", self.recovery.bank_drop.map(Vec3::arr))
                        .with("surfaceFetchTick", self.recovery.fetch.map(|f| f.started))
                        .with("shallowInterceptTicks", self.recovery.shallow_ticks)
                        .with("fetchTurn", self.recovery.turn.clone())
                        .with("surfaceOffset", self.recovery.fetch.map(|f| f.shift.arr()))
                        .with("dropId", self.recovery.drop_id)
                        .with("dropRejected", self.recovery.drop_rejected)
                        .with("anchor", self.recovery.anchor.arr())
                        .with(
                            "nearbyItem",
                            self.recovery.nearby_item.map(|(id, pos)| {
                                Json::obj().with("id", id).with("position", pos.arr())
                            }),
                        )
                }),
            )
            .with("lastRecovery", self.last_recovery.clone())
            .with("phase", format!("{:?}", self.phase))
            .with("active", self.active())
            .with("id", self.id)
            .with("returning", self.returning)
            .with("outcome", self.outcome)
            .with("preparation", self.preparation)
            .with("shoreWalks", self.shore_walks)
            .with("islandDetours", self.diversions)
            .with("supplyRefusals", self.refusals)
            .with("coast", self.coast.map(|(p, _, _)| p.arr()))
            .with("timberLegs", self.detours)
            .with("gatheredRequests", self.gathered)
    }

    // Do not replenish exhausted requests on every replan. A different
    // shore is beyond both the timber detour and the remembered bank.
    fn new_area(&self, s: &Snapshot) -> bool {
        self.supply_base
            .is_some_and(|p| p.dist_sqr(s.feet()) > 32 * 32)
    }

    fn clear_supply(&mut self) {
        self.supply_base = None;
        self.preparation = 0;
        self.shore_walks = 0;
        self.gathered = 0;
        self.detours = 0;
        self.refusals = 0;
        self.coast = None;
        self.lookout = None;
        self.last_request = None;
    }

    fn refuse(&mut self, s: &Snapshot, delay: u64) -> Option<Step> {
        self.refusals = self.refusals.saturating_add(1);
        self.retry_after = s.tick + delay;
        if self.refusals >= 3 {
            self.outcome = "supply_unavailable";
            self.coast = None;
            self.lookout = None;
        }
        None
    }

    // A lone boat, supplied or crafted, may cost an entire timber and
    // workshop detour to replace. A ±22.5° launch lane can follow a river
    // sideways while the pilot aims straight back at a nearby bank.
    // Evaluate the direct swim before any angled launch or remembered coast.
    fn save_hull(s: &Snapshot, w: &dyn BlockView, delta: Vec3) -> bool {
        if delta.length() < 128. || s.health < 16. || s.food < 12 || s.air < 220 || s.eye_in_water {
            return false;
        }
        let mut stock = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|it| it.count > 0 && hull(it.short()));
        if !stock.next().is_some_and(|it| it.count == 1) || stock.next().is_some() {
            return false;
        }
        let origin = if s.in_water {
            let Some(p) = surface(s, w) else { return false };
            p
        } else {
            s.pos
        };
        let dir = delta.normalize();
        // Include banks one block above the water. Probe half-block
        // intervals to avoid skipping narrow diagonal obstructions.
        let front = origin.add(dir.scale(2.)).block().down();
        let Some(level) = [front, front.down()]
            .into_iter()
            .find(|&p| swim_surface(w, p))
        else {
            return false;
        };
        let mut wet = false;
        let mut last = None;
        for i in 1..=104 {
            let r = origin.add(dir.scale(i as f64 * 0.5)).block();
            let p = BlockPos::new(r.x, level.y, r.z);
            if last == Some(p) {
                continue;
            }
            last = Some(p);
            if hazard(s, p.up().bottom_center()) {
                return false;
            }
            if swim_surface(w, p) {
                wet = true;
            } else if wet {
                return dry(w, p.up()) && !enough_wood(s);
            } else if !dry(w, r) {
                return false;
            }
        }
        false
    }

    /// Cheap mid-leg probe, prior to stopping an existing land controller.
    pub fn wants(&self, s: &Snapshot, w: &dyn BlockView, target: Vec3) -> bool {
        if self.active()
            || !s.vehicle_observed
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || !s.in_world
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || (!s.on_ground && !s.in_water)
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.health < 12.
            || s.food < 10
            || !s.pos.is_finite()
            || !target.is_finite()
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || (s.tick < self.retry_after
                && !self.new_area(s)
                && !(s.in_water && self.refusals > 0))
            || hazard(s, s.pos)
        {
            return false;
        }
        let delta = target.sub(s.pos).horizontal();
        if delta.length() < 36. || Self::save_hull(s, w, delta) {
            return false;
        }
        if s.in_water {
            return self.launch_failures < 3
                && s.inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .any(|i| i.count > 0 && hull(i.short()))
                && surface(s, w)
                    .and_then(|p| {
                        bank_launch(w, p, target).filter(|q| q.block().y == p.block().y - 1)
                    })
                    .is_some_and(|hit| unoccupied(s, hit));
        }
        if !dry(w, s.feet()) {
            return false;
        }
        if !self.new_area(s) {
            let supplied = s
                .inventory
                .iter()
                .take(36)
                .flatten()
                .any(|i| i.count > 0 && hull(i.short()));
            if self.refusals >= 3 || (supplied && self.shore_walks >= 2) {
                return supplied
                    && bank_launch(w, s.pos, target).is_some_and(|hit| unoccupied(s, hit));
            }
            if !supplied && self.preparation >= self.preparation_limit() {
                return false;
            }
            if self.remembered(s, target).is_some() {
                return true;
            }
        }
        let dir = delta.normalize();
        let span = crossing_span(s);
        if delta.length() < span as f64 + 2. {
            return false;
        }
        [1, 2, 3, 4].into_iter().any(|depth| {
            [10., 18., 26., span as f64 + 2.].into_iter().all(|dist| {
                water(
                    w,
                    s.feet()
                        .bottom_center()
                        .add(dir.scale(dist))
                        .block()
                        .offset(0, -depth, 0),
                )
            })
        }) || self.can_prepare_above(s, w, target)
    }

    fn near_lookout(&self, s: &Snapshot, target: Vec3) -> bool {
        self.lookout.is_some_and(|(p, goal, until)| {
            s.tick <= until
                && s.feet().dist_sqr(p) <= if self.detours > 0 { 20 * 20 } else { 4 * 4 }
                && goal.sub(target).horizontal_length() < 1.
        })
    }

    fn can_prepare_above(&self, s: &Snapshot, w: &dyn BlockView, target: Vec3) -> bool {
        !s.in_water
            && (self.preparation < self.preparation_limit() || self.new_area(s))
            && !s
                .inventory
                .iter()
                .take(36)
                .flatten()
                .any(|i| i.count > 0 && hull(i.short()))
            && (self.near_lookout(s, target) || high_coast(s, w, target))
    }

    fn preparation_limit(&self) -> u8 {
        // A third confirmed timber walk may need its own action in addition
        // to three log pickups, three conversions, a table and a boat.
        if self.detours == 3 { 11 } else { 10 }
    }

    // Same short dry timber budget on tall cliffs and level beaches.
    // Walking toward a canopy never authorizes mining it: prepare() must
    // independently recheck the trunk and its surroundings after arrival.
    fn timber_step(&mut self, s: &Snapshot, w: &dyn BlockView, origin: BlockPos) -> Option<Step> {
        // Two single-log trunks can leave eight boards, one short of
        // table plus hull. Extend only a productive trip. A failed walk
        // or an unconfirmed pickup must not refresh either budget.
        let final_walk = self.detours == 2 && self.gathered == 2
            && supply_count(s, "crafting_table") == 0
            && WOOD.iter().map(|wood| board_supply(s, wood)).sum::<u32>() == 8;
        if self.detours >= 2 && !final_walk {
            return None;
        }
        let matching_only = need_matching_log(s);
        let logs: Vec<_> = WOOD
            .iter()
            .filter(|wood| **wood != "bamboo" && (!matching_only || board_supply(s, wood) > 0))
            .map(|wood| format!("{wood}_log"))
            .collect();
        let ids: Vec<_> = logs.iter().map(String::as_str).collect();
        let p = self.timber.tree_waypoint(s, w, &ids, 14., None)?;
        if p.dist_sqr(origin) > 20 * 20 {
            return None;
        }
        let step = walk(s, w, p)?;
        self.detours += 1;
        Some(step)
    }

    fn remembered(&self, s: &Snapshot, target: Vec3) -> Option<BlockPos> {
        let (p, goal, until) = self.coast?;
        (s.tick <= until
            && goal.sub(target).horizontal_length() < 1.
            && p.dist_sqr(s.feet()) <= 24 * 24)
            .then_some(p)
    }

    fn coast(&self, s: &Snapshot, w: &dyn BlockView, target: Vec3) -> Option<BlockPos> {
        if let Some(p) = self.remembered(s, target)
            && dry(w, p)
            && bank_launch(w, p.bottom_center(), target).is_some()
        {
            return Some(p);
        }
        let span = crossing_span(s);
        if launch_lane(w, s.pos, target, span).is_some() {
            return Some(s.feet());
        }
        let dir = target.sub(s.pos).horizontal().normalize();
        for i in 1..=10 {
            let path = s.pos.add(dir.scale(i as f64)).block();
            for dy in [0, -1, -2, -3, 1] {
                let q = path.offset(0, dy, 0);
                if dry(w, q)
                    && launch_lane(w, q.bottom_center(), target, span).is_some()
                    && walk(s, w, q).is_some()
                {
                    return Some(q);
                }
            }
        }
        None
    }

    pub fn start(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        target: Vec3,
        allow_break: bool,
        allow_place: bool,
    ) -> Option<Step> {
        if !allow_place || !self.wants(s, w, target) {
            return None;
        }
        if self.new_area(s) {
            self.clear_supply();
            self.retry_after = 0;
        }
        self.supply_base.get_or_insert(s.feet());
        if self.remembered(s, target).is_none() && self.can_prepare_above(s, w, target) {
            // Keep the observed crossing through two bounded dry timber
            // legs, plus a possible final log. Do not navigate back up to the lookout after crafting.
            if !self.near_lookout(s, target) {
                self.lookout = Some((s.feet(), target, s.tick + 600));
            }
            let gather = allow_break && self.gathered < 3 && !enough_wood(s);
            if let Some(step) = prepare(s, w, gather) {
                self.outcome = "coastal_preparation";
                return self.request(s, step);
            }
            if gather && let Some(step) = self.timber_step(s, w, self.lookout?.0) {
                self.outcome = "coastal_timber";
                return self.request(s, step);
            }
            // No timber here. Release travel and allow another sighting
            // from a different angle rather than walking to the old lookout.
            self.lookout = None;
            return self.refuse(s, 16);
        }
        let Some(coast) = (if s.in_water || self.shore_walks >= 2 || self.refusals >= 3 {
            Some(s.feet())
        } else {
            self.coast(s, w, target)
        }) else {
            return self.refuse(s, 30);
        };
        if self.remembered(s, target) != Some(coast) {
            self.coast = Some((coast, target, s.tick + 1200));
        }
        let Some(item) = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .find(|it| it.count > 0 && hull(it.short()))
        else {
            let gather = allow_break && self.gathered < 3 && !enough_wood(s);
            if let Some(step) = prepare(s, w, gather) {
                return self.request(s, step);
            }
            if gather && let Some(step) = self.timber_step(s, w, coast) {
                return self.request(s, step);
            }
            self.coast = None;
            return self.refuse(s, 100);
        };
        if s.feet() != coast {
            if let Some(step) = walk(s, w, coast) {
                // This walk spends a separate allowance only after the
                // inventory confirms a hull. The full crafting sequence can
                // legitimately use all ten preparation actions.
                self.shore_walks += 1;
                self.outcome = "approaching_bank";
                return Some(step);
            }
            self.coast = None;
            return self.refuse(s, 80);
        }
        let origin = if s.in_water { surface(s, w)? } else { s.pos };
        let Some(hit) = bank_launch(w, origin, target)
            .filter(|hit| !s.in_water || hit.block().y == origin.block().y - 1)
        else {
            return self.refuse(s, 30);
        };
        if !unoccupied(s, hit) {
            return self.refuse(s, 30);
        }
        self.coast = None;
        self.lookout = None;
        self.phase = Phase::Launch;
        self.phase_tick = s.tick;
        self.started = s.tick;
        self.dock = None;
        self.dock_checked = false;
        self.wade = None;
        self.voyage = Voyage {
            destination: Some(target),
            ..Default::default()
        };
        self.recovery = Recovery {
            permitted: allow_break,
            ..Default::default()
        };
        self.item = item.short().to_string();
        self.count = s.count(&self.item);
        self.target = target;
        self.afloat = s.in_water;
        self.bank = s.pos;
        self.launch = hit;
        self.id = None;
        self.previous = None;
        self.returning = false;
        self.bypass = None;
        self.bypass_exit = None;
        self.diversions = 0;
        self.probe_after = 0;
        self.outcome = "launching";
        self.old = s
            .entities
            .iter()
            .filter(|e| hull(e.short_kind()))
            .map(|e| e.id)
            .collect();
        Some(("game.get_state".into(), Json::obj()))
    }
    fn request(&mut self, s: &Snapshot, step: Step) -> Option<Step> {
        let key = format!("{}:{}", step.0, step.1);
        // Two logs may be collected before the plank recipe becomes
        // available. A six-tick craft can then legitimately repeat inside
        // the duplicate guard. Only a full observed batch releases it.
        let output = (step.0 == "crafting.craft")
            .then(|| {
                let item = step.1.s("item")?;
                let batch = u32::try_from(step.1.i("count")?).ok().filter(|n| *n > 0)?;
                Some((s.count(item), batch))
            })
            .flatten();
        if self.preparation >= self.preparation_limit()
            || self
                .last_request
                .as_ref()
                .is_some_and(|(prev, t, required)| {
                    *prev == key
                        && s.tick < *t + 12
                        && !matches!((required, output), (Some(n), Some((stock, _))) if stock >= *n)
                })
        {
            return self.refuse(s, 80);
        }
        self.refusals = 0;
        self.last_request = Some((
            key,
            s.tick,
            output.and_then(|(stock, batch)| stock.checked_add(batch)),
        ));
        self.preparation += 1;
        if step.0 == "baritone.mine" {
            self.gathered += 1;
        }
        Some(step)
    }

    fn finish(&mut self, s: &Snapshot, outcome: &'static str) -> Controls {
        if self.afloat
            && matches!(
                self.phase,
                Phase::Launch | Phase::Spawn | Phase::Board | Phase::Mount
            )
        {
            self.launch_failures = self.launch_failures.saturating_add(1);
        }
        self.phase = Phase::Idle;
        self.voyage.result = Some(outcome);
        self.outcome = outcome;
        self.retry_after = s.tick + 120;
        self.clear_supply();
        Controls {
            active: true,
            ..Controls::idle()
        }
    }
    fn transition(&mut self, s: &Snapshot, phase: Phase) {
        self.phase = phase;
        self.phase_tick = s.tick;
    }
    pub fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if !self.active() {
            return None;
        }
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        if !s.in_world
            || s.dead
            || !s.pos.is_finite()
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        {
            return Some(self.finish(s, "world_changed"));
        }
        let age = s.tick.saturating_sub(self.phase_tick);
        if self.phase == Phase::Recover {
            return Some(self.recover(s, w));
        }
        if !s.vehicle_observed || s.screen_open || s.menu.is_some() {
            return Some(if age > 200 && s.vehicle_id.is_none() {
                self.finish(s, "unobserved")
            } else {
                c
            });
        }
        if self.phase != Phase::Sail && self.phase != Phase::Land && age > 60 {
            return Some(self.finish(s, "no_confirmation"));
        }
        if matches!(self.phase, Phase::Launch | Phase::Spawn | Phase::Board) && self.afloat {
            c.jump = true;
            if surface(s, w).is_none() || (self.phase == Phase::Launch && age > 32) {
                return Some(self.finish(s, "surface_lost"));
            }
        }
        if matches!(self.phase, Phase::Launch | Phase::Spawn | Phase::Board)
            && (s.vehicle.is_some()
                || s.vehicle_id.is_some()
                || (!self.afloat && !s.on_ground)
                || hazard(s, s.pos)
                || s.on_fire
                || (s.in_water && !self.afloat))
        {
            return Some(self.finish(s, "interrupted"));
        }
        match self.phase {
            Phase::Idle | Phase::Recover => return None,
            Phase::Launch => {
                if self.afloat
                    && s.vel.horizontal_length() < 0.05
                    && s.pos.sub(self.bank).horizontal_length() < 1.
                {
                    if let Some(hit) = surface(s, w)
                        .and_then(|p| bank_launch(w, p, self.target))
                        .filter(|p| p.block().y == self.launch.block().y)
                    {
                        self.launch = hit;
                        self.bank = s.pos;
                    } else {
                        return Some(self.finish(s, "surface_lost"));
                    }
                }
                if (!self.afloat && !dry(w, s.feet()))
                    || !footprint(w, self.launch)
                    || (if self.afloat {
                        s.pos.sub(self.bank).horizontal_length() > 1.
                    } else {
                        s.pos.distance(self.bank) > 0.4
                    })
                    || !crate::combat::line_of_sight(w, s.eye(), self.launch)
                    || s.entities.iter().any(|e| {
                        e.alive && e.short_kind() != "item" && e.pos.distance_sqr(self.launch) < 4.
                    })
                {
                    return Some(self.finish(s, "launch_obstructed"));
                }
                if s.held().is_none_or(|i| i.short() != self.item) {
                    let Some(slot) = s.inventory.iter().take(36).position(|slot| {
                        slot.as_ref()
                            .is_some_and(|it| it.count > 0 && it.short() == self.item)
                    }) else {
                        return Some(self.finish(s, "boat_missing"));
                    };
                    if age % 4 == 0 || age <= 1 {
                        (c.select, c.inventory) =
                            inventory::hold(s, slot, inventory::staging_slot(s));
                    }
                } else {
                    let (yaw, pitch) = look_angles(s.eye(), self.launch);
                    c.yaw = Some(yaw);
                    c.pitch = Some(pitch);
                    if s.vel.horizontal_length() < 0.05
                        && wrap_degrees(yaw - s.yaw).abs() < 0.8
                        && ((pitch - s.pitch).abs() < 0.8
                            || (self.afloat && {
                                let dir = view_vector(s.yaw, s.pitch);
                                let t = (self.launch.y - s.eye().y) / dir.y;
                                dir.y < -0.1
                                    && (0.5..=3.5).contains(&t)
                                    && s.eye().add(dir.scale(t)).distance(self.launch) < 0.22
                            }))
                        && !matches!(s.crosshair, Some(Crosshair::Entity { .. }))
                    {
                        c.use_click = true;
                        self.transition(s, Phase::Spawn);
                    }
                }
            }
            Phase::Spawn => {
                if s.count(&self.item) < self.count {
                    let mut found = s.entities.iter().filter(|e| {
                        e.alive
                            && e.short_kind() == self.item
                            && !self.old.contains(&e.id)
                            && e.pos.distance_sqr(self.launch) < 1.5
                    });
                    if let Some(e) = found.next() {
                        if found.next().is_some() {
                            return Some(self.finish(s, "ambiguous_boat"));
                        }
                        self.id = Some(e.id);
                        // Recovery authority only follows a unique new hull
                        // and exactly one item spent by this launch.
                        if self.recovery.permitted
                            && e.id > 0
                            && s.count(&self.item) + 1 == self.count
                        {
                            self.recovery.deployed = Some(e.id);
                        }
                        self.transition(s, Phase::Board);
                    }
                }
            }
            Phase::Board => {
                let Some(e) = self
                    .id
                    .and_then(|id| s.entity(id))
                    .filter(|e| e.alive && e.short_kind() == self.item)
                else {
                    return Some(self.finish(s, "missing_boat"));
                };
                let at = e.pos.add(Vec3::new(0., 0.3, 0.));
                if at.distance(s.eye()) > 3.5 || !crate::combat::line_of_sight(w, s.eye(), at) {
                    return Some(self.finish(s, "out_of_reach"));
                }
                let (yaw, pitch) = look_angles(s.eye(), at);
                c.yaw = Some(yaw);
                c.pitch = Some(pitch);
                if matches!(s.crosshair,Some(Crosshair::Entity{id}) if id==e.id) && !s.sneaking {
                    c.use_click = true;
                    self.transition(s, Phase::Mount);
                }
            }
            Phase::Mount | Phase::Sail | Phase::Land => {
                if s.vehicle_id.is_none() && s.vehicle.is_none() {
                    if self.phase == Phase::Land {
                        if self.wade.is_none() && age <= 20
                            && matches!(self.outcome, "column_dismount" | "swim_dismount")
                        {
                            self.wade = shallow_bank(s, w, self.launch.block().y, self.target);
                        }
                        if let Some((from, bank)) = self.wade {
                            if age > 60 || !wade_lane(s, w, from, bank) {
                                return Some(self.finish(s, "wade_interrupted"));
                            }
                            self.voyage.steering = Some("wade_to_bank");
                            if s.on_ground && !s.in_water && pickup_support(w, s.pos) {
                                if s.vel.horizontal_length() > 0.08 {
                                    return Some(c);
                                }
                                if self.recovery.deployed.is_some() && self.recovery.deployed == self.id
                                    && self.recovery.permitted && !self.returning
                                {
                                    self.recovery.anchor = s.pos;
                                    self.transition(s, Phase::Recover);
                                    return Some(self.recover(s, w));
                                }
                                return Some(self.finish(s, "landed"));
                            }
                            c.yaw = Some(yaw_of(bank.bottom_center().sub(s.pos)));
                            c.forward = 1.;
                            c.jump = s.in_water;
                            return Some(c);
                        }
                        if self.outcome == "swim_dismount"
                            || (self.outcome == "column_dismount"
                                && s.pos.sub(self.target).horizontal_length() <= 6.)
                        {
                            if s.in_water {
                                return Some(self.finish(
                                    s,
                                    if self.outcome == "column_dismount" {
                                        "column"
                                    } else {
                                        "swimming"
                                    },
                                ));
                            }
                            if age <= 16 && clear_pool(s, w, s.pos, self.launch.block().y) {
                                c.yaw = Some(yaw_of(self.target.sub(s.pos)));
                                c.forward = 1.;
                                return Some(c);
                            }
                        }
                        if dry(w, s.feet()) && s.on_ground && !s.in_water {
                            if !self.returning
                                && self.recovery.deployed.is_some()
                                && self.recovery.deployed == self.id
                                && self.voyage.dismount.is_some_and(|(why, _, _, _)| {
                                    matches!(why, "goal_bank" | "intermediate_bank")
                                })
                            {
                                self.recovery.anchor = s.pos;
                                self.transition(s, Phase::Recover);
                                return Some(self.recover(s, w));
                            }
                            return Some(
                                self.finish(s, if self.returning { "returned" } else { "landed" }),
                            );
                        }
                        if s.in_water || age > 20 {
                            return Some(self.finish(s, "missed_landing"));
                        }
                    }
                    if self.phase == Phase::Sail {
                        return Some(self.finish(s, "unseated"));
                    }
                    return Some(c);
                }
                if s.vehicle_id != self.id
                    || s.vehicle
                        .as_deref()
                        .map(|v| v.trim_start_matches("minecraft:"))
                        != Some(self.item.as_str())
                {
                    return Some(self.finish(s, "different_vehicle"));
                }
                if self.phase == Phase::Mount {
                    self.transition(s, Phase::Sail);
                    self.outcome = "crossing";
                    self.launch_failures = 0;
                    self.progress = s.tick;
                    self.best = f64::INFINITY;
                }
                if self.phase == Phase::Land {
                    if age >= 8 {
                        if matches!(self.outcome, "column_dismount" | "swim_dismount") {
                            self.outcome = "crossing";
                        }
                        self.transition(s, Phase::Sail);
                    }
                    return Some(c);
                }
                let Some(yaw) = s.vehicle_yaw.filter(|v| v.is_finite()) else {
                    return Some(c);
                };
                let Some(boat) = self.id.and_then(|id| s.entity(id)).filter(|e| {
                    e.alive
                        && e.short_kind() == self.item
                        && e.pos.is_finite()
                        && e.pos.distance(s.pos) < 2.5
                }) else {
                    return Some(c);
                };
                c = self.pilot(s, w, boat.pos, yaw);
            }
        }
        Some(c)
    }

    fn end_recovery(&mut self, s: &Snapshot, reason: &'static str) -> Controls {
        self.recovery.status = Some(reason);
        // Reaching land and recovering the item are independent observations.
        self.finish(s, "landed")
    }

    // A hull breaks at the waterline and its drop has random horizontal
    // motion. Close just the dry part of the gap, never follow arbitrary
    // item entities. Prime sneak before each short move and let it coast.
    fn pickup_step(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        let r = &mut self.recovery;
        let Some(hull) = r.last_hull else { return };
        let mut drops = s.entities.iter().filter(|e| {
            e.alive && e.short_kind() == "item" && e.pos.is_finite() && e.pos.distance(s.pos) < 3.
        });
        let item = drops.next();
        let since = *r.gone_tick.get_or_insert(s.tick);
        if drops.next().is_some() {
            r.drop_rejected = true;
            r.drop_id = None;
            r.nearby_item = None;
            return;
        }
        let previous = r.nearby_item.zip(r.item_tick);
        r.nearby_item = item.map(|e| (e.id, e.pos));
        r.item_tick = Some(s.tick);
        // The attack guard excluded all other entities around the hull.
        // Never acquire a new target after the removal window, even if the
        // original disappears. A second item invalidates the approach.
        if r.drop_id.is_none()
            && !r.drop_rejected
            && r.last_click.is_some_and(|t| s.tick.saturating_sub(t) <= 4)
            && let Some(e) = item
            && e.id > 0
            && e.pos.distance(hull) <= 1.15
        {
            r.drop_id = Some(e.id);
        } else if r.drop_id != item.map(|e| e.id) {
            r.drop_rejected = true;
            r.drop_id = None;
        }
        if r.clicks < 8
            || s.sprinting
            || !s.vel.is_finite()
            || s.item(crate::snapshot::ARMOR_FEET + 1)
                .is_some_and(|i| i.enchant("swift_sneak") != 0)
        {
            return;
        }
        // An item sliding down a diagonal hull can come to rest on the
        // bank itself, out of direct pickup range. Keep one fixed target
        // and never switch from this dry step to a swimming pursuit.
        if let Some(p) = r.bank_drop {
            if let Some(e) = item.filter(|e| Some(e.id)==r.drop_id)
                && e.pos.distance(p) <= 0.30
                && s.held().is_none() && s.food>=10 && s.health>=16.
                && dry_intercept(s,w,r.anchor,p)
            {
                let ray=p.sub(s.pos).horizontal();
                let yaw=yaw_of(bank_direction(ray));
                c.sneak=true;
                c.yaw=Some(yaw);
                r.status=Some("bank_pickup");
                if ray.length()>1.05 && s.pos.distance(r.anchor)<1.35
                    && wrap_degrees(s.yaw-yaw).abs()<3. { c.forward=1.; }
            }
            return;
        }
        let delta = hull.sub(s.pos).horizontal();
        if !(0.9..=2.25).contains(&delta.length())
            && !(self.wade.is_some() && waded_fetch_lane(w, r.anchor, hull))
        {
            return;
        }
        let yaw = yaw_of(delta);
        // A rapidly drifting drop can leave the pickup lane before the
        // ten-tick pickup delay. Get into position early only on measured
        // outward motion of the same fresh item and a verified wider bank.
        let age = s.tick.saturating_sub(since);
        if (1..=18).contains(&age)
            && let Some(e) = item.filter(|e| Some(e.id) == r.drop_id)
            && r.permitted
            && s.held().is_none()
            && s.food >= 10
            && s.max_air > 0
            && s.air >= s.max_air - 10
            && s.air >= 250
            && s.health >= 16.
            && !s.gliding
        {
            let consecutive = previous.is_some_and(|((id,p),tick)|
                id==e.id && s.tick.checked_sub(tick)==Some(1) && p.distance(e.pos)<=0.30);
            let ray=e.pos.sub(r.anchor).horizontal();
            if age>=10 && consecutive && (1.45..=2.45).contains(&ray.length())
                && previous.is_some_and(|((_,p),_)|p.distance(e.pos)<=0.075)
                && dry_intercept(s,w,r.anchor,e.pos)
            {
                r.bank_drop=Some(e.pos);
                c.yaw=Some(yaw_of(bank_direction(e.pos.sub(s.pos).horizontal())));
                c.sneak=true;
                return;
            }
            let axis = view_vector((yaw / 90.).round() * 90., 0.);
            let shift = previous.and_then(|((id, pos), tick)| {
                let dt = s.tick.checked_sub(tick)?;
                if id != e.id || !(1..=3).contains(&dt) { return None; }
                let side = Vec3::new(-axis.z, 0., axis.x);
                let lateral = e.pos.sub(r.anchor).dot(side);
                let velocity = e.pos.sub(pos).dot(side) / dt as f64;
                let drift = e.pos.sub(pos).dot(axis) / dt as f64;
                // A mainly offshore throw can clear the player's reach
                // before the pickup delay even at modest sideways speed.
                // Require measured travel on both axes for that case and
                // overlap with both strips before committing to a shift.
                let outward = velocity * lateral.signum();
                let crossing = lateral.abs() >= 0.30 && outward >= 0.045 && drift >= 0.;
                let receding = lateral.abs() >= 0.25 && outward >= 0.025 && drift >= 0.04;
                ((crossing || receding) && e.pos.distance(pos) <= 0.45 * dt as f64)
                    .then(|| side.scale(lateral.signum() * 0.95))
            });
            let straight = offshore(e.pos, r.anchor, axis);
            if (straight || shift.is_some())
                && fetch_lane(w, r.anchor, axis)
                && !hazard(s, r.anchor.add(axis.scale(2.5)))
            {
                // A raised bank beside the landing can clip the outer
                // strip. Keep the full player width and retreat checks,
                // but also try an inner intercept for the same moving ID.
                let shift = shift.and_then(|wide| {
                    [wide, wide.normalize().scale(0.65)].into_iter().find(|v| {
                        offshore(e.pos, r.anchor.add(*v), axis)
                            && side_lane(w, r.anchor, axis, *v)
                            && !hazard(s, r.anchor.add(*v))
                            && !hazard(s, r.anchor.add(*v).add(axis.scale(2.5)))
                    })
                });
                if (straight && age >= 10) || shift.is_some() {
                    r.fetch = Some(Fetch {
                        started: s.tick,
                        axis,
                        shift: shift.unwrap_or(Vec3::ZERO),
                        returning: false,
                    });
                    c.yaw = Some(yaw_of(axis));
                    return;
                }
            }
            // When the hull bisects two banks, rounding its bearing can
            // choose the wrong strip. Check the settled item's actual axis
            // with the same full-width retreat proof before going diagonal.
            let alternate=view_vector((yaw_of(ray)/90.).round()*90.,0.);
            let offset=s.pos.sub(r.anchor).horizontal();
            if age>=10 && consecutive && !straight
                && alternate.dot(axis).abs()<0.1 && alternate.dot(delta.normalize())>=0.55
                && offshore(e.pos,r.anchor,alternate)
                && offset.sub(alternate.scale(offset.dot(alternate))).length()<=0.18
                && !hazard(s,r.anchor.add(alternate.scale(2.5)))
                && fetch_lane(w,r.anchor,alternate) && fetch_lane(w,s.pos,alternate)
            {
                r.fetch=Some(Fetch{started:s.tick,axis:alternate,shift:Vec3::ZERO,returning:false});
                c.yaw=Some(yaw_of(alternate));
                return;
            }
            // At a one-cell corner neither cardinal strip need lead to
            // the item. Commit to one observed diagonal, never chase drift.
            let axis = ray.normalize();
            if age >= 6
                && !straight
                && (1.5..=2.6).contains(&ray.length())
                && axis.x.abs().min(axis.z.abs()) >= 0.30
                && delta.x.abs().min(delta.z.abs()) >= 0.8
                && axis.dot(delta.normalize()) >= 0.88
                && offshore(e.pos, r.anchor, axis)
                && previous.is_some_and(|((id, p), tick)| {
                    id == e.id && s.tick.checked_sub(tick) == Some(1) && p.distance(e.pos) <= 0.30
                })
                && !hazard(s, r.anchor.add(axis.scale(2.5)))
                && diagonal_lane(w, r.anchor, axis)
            {
                r.fetch = Some(Fetch {
                    started: s.tick,
                    axis,
                    shift: Vec3::ZERO,
                    returning: false,
                });
                c.yaw = Some(yaw_of(axis));
                return;
            }
        }
        c.yaw = Some(yaw);
        c.sneak = true;
        // Pulse on ticks 2, 5 and 8 when drag permits. The drop becomes
        // collectible at tick 10, often drifting farther away thereafter.
        if s.tick.saturating_sub(since) < 2
            || r.pickup_pulses >= 3
            || r.last_pulse.is_some_and(|t| s.tick.saturating_sub(t) < 3)
            || s.vel.horizontal_length() > 0.008
            || wrap_degrees(yaw - s.yaw).abs() > 2.
        {
            return;
        }
        // One normal sneak impulse travels about 0.065 blocks including
        // drag. Allow extra coast and check all corners on the same level.
        let end = s
            .pos
            .add(s.vel.horizontal().scale(3.))
            .add(delta.normalize().scale(0.105));
        if end.distance(r.anchor) > 0.25
            || hazard(s, end)
            || !pickup_support(w, s.pos)
            || !pickup_support(w, end)
        {
            return;
        }
        r.last_pulse = Some(s.tick);
        r.pickup_pulses += 1;
        c.forward = 1.;
    }

    fn collected(&mut self, s: &Snapshot, id: i32) -> Controls {
        self.last_recovery = Some(
            Json::obj()
                .with("vehicleId", id)
                .with("item", inventory::normalize(&self.item))
                .with("before", self.count - 1)
                .with("after", self.count)
                .with("tick", s.tick)
                .with("launchTick", self.started),
        );
        self.end_recovery(s, "collected")
    }

    // Never attack or dive during a fetch. Keep the fixed intercept
    // instead of chasing drift. Once we turn back the decision is final.
    fn fetch_drop(&mut self, s: &Snapshot, w: &dyn BlockView, id: i32, mut f: Fetch) -> Controls {
        let r = &self.recovery;
        let home = r.anchor;
        let delta = s.pos.sub(home);
        let elapsed = s.tick.saturating_sub(f.started);
        let count = s.count(&self.item);
        let ahead = delta.dot(f.axis);
        let land = s.on_ground && !s.in_water && pickup_support(w, s.pos);
        let lateral = delta.horizontal().sub(f.axis.scale(ahead));
        let wide = f.shift.length_sqr() > 0.;
        let diagonal = f.axis.x.abs().min(f.axis.z.abs()) >= 0.30;
        let off_lane = if diagonal {
            lateral.length() > 0.10 || !diagonal_lane(w, home, f.axis)
        } else if wide {
            !(-0.20..=1.15).contains(&lateral.dot(f.shift.normalize()))
                || !side_lane(w, home, f.axis, f.shift)
        } else {
            lateral.length() > 0.22
        };
        let clear = s.vehicle_observed
            && s.vehicle_id.is_none()
            && s.vehicle.is_none()
            && !s.screen_open
            && s.menu.is_none()
            && !s.using_item
            && !s.creative
            && s.players.len() <= 1
            && !s.in_lava
            && !s.on_fire
            && !s.gliding
            && s.entity(id).is_none()
            && s.vel.is_finite()
            && !s
                .entities
                .iter()
                .any(|e| e.alive && e.short_kind() != "item" && e.pos.distance(s.pos) < 3.);
        if !clear
            || elapsed > 72
            || delta.horizontal_length() > 3.
            || off_lane
            || !(-1.75..=1.5).contains(&delta.y)
            || (!diagonal && !fetch_lane(w, home, f.axis))
            || hazard(s, home)
            || s.health < 12.
            || s.damage_taken > 0.
            || s.hurt_time > 0
        {
            self.recovery.status = Some("fetch_interrupted");
            return self.finish(s, if land { "landed" } else { "swimming" });
        }
        let mut items = s
            .entities
            .iter()
            .filter(|e| e.alive && e.short_kind() == "item" && e.pos.distance(home) <= 4.);
        let item = items
            .next()
            .filter(|e| Some(e.id) == r.drop_id && items.next().is_none());
        let found = count == self.count && r.drop_id.is_some_and(|drop| s.entity(drop).is_none());
        // A falling item can reach a shallow bottom before the player
        // has cleared the bank. Keep the same fixed target and deadlines,
        // but distinguish a known two-deep pool from a drop into the sea.
        let mut shallow = false;
        if !f.returning {
            let turn = if found { Some("receipt") }
                else if elapsed >= 30 { Some("deadline") }
                else if s.eye_in_water { Some("submerged") }
                else if s.air < 240 { Some("air") }
                else if hazard(s, s.pos) { Some("player_hazard") }
                else if hazard(s, home.add(f.axis.scale(2.5))) { Some("lane_hazard") }
                else if wide && hazard(s, home.add(f.shift).add(f.axis.scale(2.5))) { Some("side_hazard") }
                else if count + 1 != self.count { Some("stock_changed") }
                else if let Some(e) = item {
                    let surface = offshore(e.pos, home.add(f.shift), f.axis);
                    let refusal = if !s.in_water { Some("not_in_water") }
                        else if s.air < 270 { Some("shallow_air") }
                        else if s.health < 16. || s.food < 10 || s.sprinting { Some("shallow_readiness") }
                        else { shallow_refusal(w, home, f, e.pos, s.pos) };
                    shallow = refusal.is_none();
                    if surface { None } else { refusal }
                } else { Some("missing_or_ambiguous_drop") };
            if let Some(reason) = turn {
                f.returning = true;
                self.recovery.turn = Some(Json::obj().with("reason", reason)
                    .with("tick", s.tick).with("player", s.pos.arr())
                    .with("item", item.map(|e| e.pos.arr())).with("air", s.air));
            }
        }
        if f.returning && land && delta.horizontal_length() <= 0.65 {
            return if found {
                self.collected(s, id)
            } else {
                self.end_recovery(s, "missed_drop")
            };
        }
        if shallow && !f.returning {
            self.recovery.shallow_ticks = self.recovery.shallow_ticks.saturating_add(1);
        }
        self.recovery.fetch = Some(f);
        self.recovery.nearby_item = item.map(|e| (e.id, e.pos));
        self.recovery.status = Some(if f.returning {
            "returning_dry"
        } else {
            "surface_pickup"
        });
        let yaw = if f.returning {
            yaw_of(home.sub(s.pos))
        } else if wide && s.in_water {
            yaw_of(f.axis.scale(1.95).add(f.shift).sub(delta).horizontal())
        } else {
            yaw_of(f.axis)
        };
        // Let ordinary water drag settle the feet within pickup height.
        // No sneak, dive, or downward pitch. Anticipate downward momentum
        // and keep the eye above the surface even on the deepest bob.
        let rise = if shallow {
            let coast = s.vel.y.min(0.) * 2.;
            delta.y + coast <= -1.32 || s.eye().y + coast <= home.y + 0.26
        } else {
            delta.y <= -0.8
        };
        let mut c = Controls {
            active: true,
            yaw: Some(yaw),
            pitch: Some(0.),
            jump: s.in_water && (f.returning || rise),
            ..Controls::idle()
        };
        if wrap_degrees(s.yaw - yaw).abs() < 10.
            && (f.returning || ahead + s.vel.dot(f.axis).max(0.) * 4. < 1.95)
        {
            c.forward = 1.;
        }
        c
    }

    // Only click the exact empty hull we deployed from verified dry land.
    fn recover(&mut self, s: &Snapshot, w: &dyn BlockView) -> Controls {
        let age = s.tick.saturating_sub(self.phase_tick);
        let Some(id) = self.recovery.deployed.filter(|id| Some(*id) == self.id) else {
            if self.recovery.fetch.is_some() && (s.in_water || !s.on_ground) {
                self.recovery.status = Some("identity_lost");
                return self.finish(s, "swimming");
            }
            return self.end_recovery(s, "identity_lost");
        };
        if let Some(fetch) = self.recovery.fetch {
            return self.fetch_drop(s, w, id, fetch);
        }
        let bank = self.recovery.bank_drop.is_some();
        let timeout = RECOVERY_TICKS + if bank { 20 } else { 0 };
        if age > timeout || (age > 42 && self.recovery.clicks == 0) {
            return self.end_recovery(s, "timed_out");
        }
        if !s.vehicle_observed
            || s.vehicle_id.is_some()
            || s.vehicle.is_some()
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || s.creative
            || s.players.len() > 1
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.eye_in_water
            || s.health < 12.
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || hazard(s, s.pos)
            || s.pos.distance(self.recovery.anchor) > (if bank { 1.55 } else { 0.25 })
            || s.vel.horizontal_length() > 0.08
            || ![-0.29, 0.29].into_iter().all(|x| {
                [-0.29, 0.29]
                    .into_iter()
                    .all(|z| dry(w, s.pos.add(Vec3::new(x, 0.001, z)).block()))
            })
        {
            return self.end_recovery(s, "unsafe");
        }
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let count = s.count(&self.item);
        let Some(hull) = s.entity(id) else {
            if self.recovery.clicks == 0
                || s.entities
                    .iter()
                    .any(|e| e.alive && e.short_kind() != "item" && e.pos.distance(s.pos) < 3.)
            {
                return self.end_recovery(s, "lost_hull");
            }
            self.recovery.gone = true;
            self.recovery.status = Some("awaiting_pickup");
            if count == self.count {
                return self.collected(s, id);
            }
            if count + 1 != self.count {
                return self.end_recovery(s, "unexpected_inventory");
            }
            self.pickup_step(s, w, &mut c);
            return c;
        };
        if self.recovery.settling {
            if self
                .recovery
                .last_click
                .is_some_and(|t| s.tick.saturating_sub(t) <= 4)
            {
                return c;
            }
            return self.end_recovery(s, "ambiguous_hull");
        }
        // A dismounted hull can be just beyond center reach. Only aim
        // inside its near side if we can also retrieve a waterline drop.
        let shore = s.pos.sub(hull.pos).horizontal();
        let wide = self.wade.is_some() && shore.length() > 2.25;
        let mut at = hull.pos.add(Vec3::new(0., 0.3, 0.));
        if wide {
            if !(1.3..=1.45).contains(&hull.width) || hull.height < 0.4
                || s.food < 10 || s.health < 16. || s.air < 250 || s.air < s.max_air - 10
                || s.sprinting || !waded_fetch_lane(w, self.recovery.anchor, hull.pos)
            {
                return self.end_recovery(s, "no_fetch_lane");
            }
            at = at.add(shore.normalize().scale(0.54));
        }
        if self.recovery.gone
            || !hull.alive
            || hull.short_kind() != self.item
            || hull.custom_named
            || !s.empty_boat_ids.contains(&id)
            || matches!(s.crosshair, Some(Crosshair::Entity { id: hit }) if hit != id)
            || count + 1 != self.count
            || s.held().is_some()
            || s.inventory.get(s.selected as usize).is_none()
            || !at.is_finite()
            || at.distance(s.eye()) > s.entity_reach.min(3.)
            || !crate::combat::line_of_sight(w, s.eye(), at)
            || s.entities.iter().any(|e| {
                !std::ptr::eq(e, hull)
                    && (e.id == id
                        || (e.alive
                            && (e.pos.distance(hull.pos) < 2.5 || e.pos.distance(s.pos) < 2.5)))
            })
        {
            // The SDK may still list the hull for one frame after the
            // drop appears. From this point never send another click.
            // Only a later frame without the hull and with the exact
            // inventory increase can produce a receipt.
            if !self.recovery.gone
                && self.recovery.clicks >= 8
                && self
                    .recovery
                    .last_click
                    .is_some_and(|t| s.tick.saturating_sub(t) <= 4)
                && hull.short_kind() == self.item
                && !hull.custom_named
                && !s.entities.iter().any(|e| {
                    !std::ptr::eq(e, hull)
                        && (e.id == id
                            || e.alive && e.short_kind() != "item" && e.pos.distance(s.pos) < 4.)
                })
            {
                self.recovery.settling = true;
                self.recovery.status = Some("settling");
                return c;
            }
            return self.end_recovery(s, "ambiguous_hull");
        }
        let (yaw, pitch) = look_angles(s.eye(), at);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        self.recovery.status = Some("recovering");
        let aimed = wrap_degrees(yaw - s.yaw).abs() < 2. && (pitch - s.pitch).abs() < 2.;
        let picked = matches!(s.crosshair, Some(Crosshair::Entity { id: hit }) if hit == id);
        let ready = s.attack_strength.is_finite() && s.attack_strength >= 0.95;
        let r = &mut self.recovery;
        r.aimed += u8::from(aimed);
        r.picked += u8::from(picked);
        r.ready += u8::from(ready);
        r.last_strength = s.attack_strength;
        r.last_gate = Some(if age < 1 || !aimed {
            "aim"
        } else if !picked {
            "crosshair"
        } else if r.clicks >= RECOVERY_CLICKS {
            "click_limit"
        } else if !ready || r.last_click.is_some_and(|t| s.tick.saturating_sub(t) < 5) {
            "cooldown"
        } else {
            c.attack_click = true;
            r.clicks += 1;
            r.last_hull = Some(hull.pos);
            r.last_click = Some(s.tick);
            "click"
        });
        c
    }

    fn clear_lane(&self, s: &Snapshot, w: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
        let delta = to.sub(from).horizontal();
        let n = (delta.length() * 2.).ceil() as i32;
        (1..=n).all(|i| {
            let p = from.add(delta.scale(i as f64 / n as f64));
            water(w, p.block())
                && footprint(w, p)
                && !hazard(s, p)
                && !s.entities.iter().any(|e| {
                    e.alive
                        && Some(e.id) != self.id
                        && (e.is_player || hull(e.short_kind()))
                        && e.pos.distance_sqr(p) < 3.
                })
        })
    }

    // Prefer an observed wet passage around a small island to getting out
    // and losing the hull. There must be water beyond the obstruction on
    // the original line AND a full hull-width side lane that rejoins travel.
    fn island_leg(&mut self, s: &Snapshot, w: &dyn BlockView, mut pos: Vec3) -> Option<Vec3> {
        pos.y = self.launch.block().y as f64 + 0.5;
        let delta = self.target.sub(pos).horizontal();
        if self.returning || delta.length() < 20. {
            self.bypass = None;
            self.bypass_exit = None;
            return None;
        }
        if let Some((p, until)) = self.bypass {
            if s.tick < until && p.distance(pos) > 3. && self.clear_lane(s, w, pos, p) {
                return Some(p);
            }
            self.bypass = None;
            if let Some(exit) = self.bypass_exit.take()
                && s.tick < until
                && p.distance(pos) <= 3.
                && self.clear_lane(s, w, pos, exit)
            {
                self.bypass = Some((exit, s.tick + 200));
                return Some(exit);
            }
        }
        if self.diversions >= 8 || s.tick < self.probe_after || delta.length() < 44. {
            return None;
        }
        self.probe_after = s.tick + 5;
        let forward = delta.normalize();
        let at = |i: i32| pos.add(forward.scale(i as f64));
        let contact = (1..=24).find(|&i| !footprint(w, at(i)) || !water(w, at(i).block()))?;
        // Unloaded chunks, fluid hazards and traffic are not evidence of land.
        if !(contact..=contact + 2).any(|i| {
            w.block(at(i).block()).is_some_and(|b| {
                b.full() && b.standable() && !b.dangerous && b.fluid == Fluid::None
            })
        }) {
            return None;
        }
        let clear = (contact + 2..=(contact + 40).min(delta.length() as i32 - 6))
            .find(|&i| (i..i + 6).all(|n| water(w, at(n).block()) && footprint(w, at(n))))?;
        let side = Vec3::new(-forward.z, 0., forward.x);
        let end = at(clear + 4);
        for offset in [5., 9., 14., 20., 26.] {
            for sign in [1., -1.] {
                let via = end.add(side.scale(sign * offset));
                // Leave room for the hull to coast while the paddles turn.
                let drift = at(4.min(contact.saturating_sub(1)));
                if !self.clear_lane(s, w, pos, via) || !self.clear_lane(s, w, drift, via) {
                    continue;
                }
                let onward = via.add(self.target.sub(via).horizontal().normalize().scale(10.));
                if !self.clear_lane(s, w, via, onward)
                    || !crate::combat::line_of_sight(w, s.eye(), via.add(Vec3::new(0., 1., 0.)))
                {
                    continue;
                }
                self.bypass = Some((via, s.tick + 155));
                self.diversions += 1;
                return Some(via);
            }
        }
        // A straight chord can clip a broad island even when both side lanes
        // are clear. Start turning before the bow reaches the near corner,
        // then hold a parallel leg until past the far shore.
        if contact >= 9 {
            let pivot = at(contact - 5);
            let drift = at(4);
            for width in [10., 16., 24., 32.] {
                for sign in [1., -1.] {
                    let offset = side.scale(width * sign);
                    let via = pivot.add(offset);
                    let exit = end.add(offset);
                    if self.clear_lane(s, w, pos, via)
                        && self.clear_lane(s, w, drift, via)
                        && self.clear_lane(s, w, via, exit)
                        && self.clear_lane(s, w, exit, end)
                        && crate::combat::line_of_sight(w, s.eye(), via.add(Vec3::new(0., 1., 0.)))
                    {
                        self.bypass = Some((via, s.tick + 150));
                        self.bypass_exit = Some(exit);
                        self.diversions += 1;
                        return Some(via);
                    }
                }
            }
        }
        None
    }

    // If already drifting toward a straight beach, let the occupied hull
    // approach it before stepping off. Never add thrust or commit to the
    // prediction: re-evaluate the real exit at the next observed position.
    fn coast_for_pickup(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        pos: Vec3,
        desired: f32,
        drift: Vec3,
    ) -> bool {
        let y = self.launch.block().y;
        let axis = (desired / 90.).round() * 90.;
        let speed = drift.length();
        if !(0.008..0.065).contains(&speed)
            || drift.dot(view_vector(axis, 0.)) < 0.90 * speed
            || self
                .recovery
                .coast_until
                .is_some_and(|until| s.tick >= until)
            || !safe_exit(s, w, pos, y, axis)
            || straight_exit(s, w, pos, y, desired).is_some()
        {
            return false;
        }
        // Look at most six coasting ticks ahead with 0.9 drag. Ignore
        // extrapolations through land, unknown water, traffic or hazards.
        let mut at = pos;
        let mut v = drift;
        for _ in 0..6 {
            v = v.scale(0.9);
            at = at.add(v);
            if !self.clear_lane(s, w, pos, at) || !safe_exit(s, w, at, y, axis) {
                return false;
            }
            if straight_exit(s, w, at, y, desired).is_some() {
                return true;
            }
        }
        false
    }

    // Evaluate the same shore-entry decision the campaign will make once
    // the rider is standing on land. Nothing here confirms a real landing.
    fn bank_check<'a>(
        &'a self,
        s: &Snapshot,
        w: &'a dyn BlockView,
    ) -> impl FnMut(Vec3) -> bool + 'a {
        let mut rider = s.clone();
        rider.vehicle = None;
        rider.vehicle_id = None;
        rider.in_water = false;
        rider.on_ground = true;
        move |bank| {
            rider.pos = bank;
            rider.players.len() <= 1
                && !rider.creative
                && rider.hurt_time == 0
                && rider.damage_taken <= 0.
                && pickup_support(w, bank)
                && crate::endgame::ocean::sea(&rider, w, self.target).is_some()
        }
    }

    // After reaching the solved column, prefer the nearest direct route
    // with a verified hull-width approach and a supported pickup step.
    fn column_bank(&self, s: &Snapshot, w: &dyn BlockView, mut pos: Vec3) -> Option<Vec3> {
        let y = self.launch.block().y;
        pos.y = y as f64 + 0.5;
        let mut candidates = Vec::new();
        for i in 0..64 {
            let dir = view_vector(i as f32 * (360. / 64.), 0.);
            for step in 1..=72 {
                let p = pos.add(dir.scale(step as f64)).block();
                if water(w, p) {
                    continue;
                }
                if dry(w, p.up()) {
                    candidates.push(p.up());
                }
                break;
            }
        }
        candidates.sort_by_key(|p| (p.dist_sqr(pos.block()), p.x, p.z));
        candidates.dedup();
        let mut usable = self.bank_check(s, w);
        for p in candidates {
            let bank = p.bottom_center();
            let desired = yaw_of(bank.sub(pos));
            let axis = (desired / 90.).round() * 90.;
            // Leave 0.72 blocks between the hull center and bank face.
            // A straight exit lands 0.55 blocks inland with room to step back.
            let mut berth = bank.sub(view_vector(axis, 0.).scale(1.22));
            berth.y = pos.y;
            if straight_exit(s, w, berth, y, desired).is_some()
                && usable(bank)
                && self.clear_lane(s, w, pos, berth)
            {
                return Some(bank);
            }
        }
        None
    }

    fn pilot(&mut self, s: &Snapshot, w: &dyn BlockView, pos: Vec3, yaw: f32) -> Controls {
        let mut c = Controls {
            active: true,
            ..Controls::idle()
        };
        let old = self.previous.replace((s.tick, yaw, pos));
        let (rate, speed) = old
            .filter(|(t, _, _)| s.tick > *t && s.tick - *t <= 6)
            .map_or((0., 0.), |(t, prev, last)| {
                (
                    wrap_degrees(yaw - prev) / (s.tick - t) as f32,
                    pos.sub(last).horizontal_length() / (s.tick - t) as f64,
                )
            });
        let water_y = self.launch.block().y;
        let recoverable = self.recovery.deployed.is_some()
            && self.recovery.deployed == self.id
            && !self.returning;
        if let Some((bank, since)) = self.dock
            && (!recoverable
                || s.tick.saturating_sub(since) > 400
                || s.tick.saturating_sub(self.progress) > 80
                || !dry(w, bank.block())
                || hazard(s, bank))
        {
            // Return to the original pool once. Never rescan in a loop.
            self.dock = None;
            self.best = f64::INFINITY;
            self.progress = s.tick;
        }
        let destination = self.dock.map_or(self.target, |(bank, _)| bank);
        let delta = destination.sub(pos).horizontal();
        let remaining = delta.length();
        if remaining + 0.75 < self.best {
            self.best = remaining;
            self.progress = s.tick;
        }
        if !self.returning
            && self.dock.is_none()
            && remaining > 6.
            && !self.afloat
            && (s.tick.saturating_sub(self.progress) > 160
                || s.tick.saturating_sub(self.started) > 12000)
        {
            self.returning = true;
            self.target = self.bank;
            self.best = f64::INFINITY;
            self.progress = s.tick;
            self.outcome = "returning";
        }
        let via = if self.dock.is_none() {
            self.island_leg(s, w, pos)
        } else {
            None
        };
        let aim = if self.returning {
            self.bank
        } else {
            destination
        };
        let desired = yaw_of(via.unwrap_or(aim).sub(pos));
        let near_goal = remaining < 16.;
        // The vanilla boat dismount uses rider yaw, independently of the
        // hull's yaw. Check the actual landing vector before pressing sneak.
        if via.is_none()
            && let Some(landing) = recoverable
                .then(|| straight_exit(s, w, pos, water_y, desired))
                .flatten()
                .or_else(|| landing_angle(s, w, pos, water_y, desired, near_goal || self.returning))
                .filter(|&yaw| {
                    self.dock.is_none()
                        || (remaining < 4.
                            && self.bank_check(s, w)(exit_position(pos, water_y, yaw)))
                })
        {
            if recoverable
                && !near_goal
                && let Some((tick, _, last)) = old
                && tick.checked_add(1) == Some(s.tick)
                && self.coast_for_pickup(s, w, pos, desired, pos.sub(last).horizontal())
            {
                self.recovery
                    .coast_until
                    .get_or_insert(s.tick.saturating_add(6));
                self.voyage.steering = Some("coast_for_pickup");
                c.yaw = Some((desired / 90.).round() * 90.);
                return c;
            }
            self.voyage.steering = Some("align_bank");
            c.yaw = Some(landing);
            if speed < 0.065
                && wrap_degrees(s.yaw - landing).abs() < 2.
                && safe_exit(s, w, pos, water_y, s.yaw)
                && (self.dock.is_none()
                    || self.bank_check(s, w)(exit_position(pos, water_y, s.yaw)))
            {
                c.sneak = true;
                let reason = if self.returning {
                    "return_bank"
                } else if near_goal {
                    "goal_bank"
                } else {
                    "intermediate_bank"
                };
                self.voyage.dismount = Some((reason, s.tick, pos, s.yaw));
                self.transition(s, Phase::Land);
            }
            return c;
        }
        // There is no dry launch bank to retreat to after a swimming start.
        let stuck_afloat = self.afloat && s.tick.saturating_sub(self.progress) > 160;
        // Start coasting while there is still a safe pool under the
        // occupied hull. At full speed the hull drifts several more blocks.
        if !self.returning
            && self.dock.is_none()
            && (remaining <= 5.5 || stuck_afloat)
            && clear_pool(s, w, pos, water_y)
        {
            self.voyage.steering = Some("coast_in_pool");
            c.yaw = Some(desired);
            if speed < 0.055 && old.is_some_and(|(t, _, _)| s.tick > t && s.tick - t <= 6) {
                if remaining <= 5.5
                    && s.pos.sub(self.target).horizontal_length() <= 5.5
                    && recoverable
                    && !self.dock_checked
                    && s.held().is_none()
                    && s.count(&self.item) + 1 == self.count
                {
                    self.dock_checked = true;
                    if let Some(bank) = self.column_bank(s, w, pos) {
                        self.dock = Some((bank, s.tick));
                        self.best = f64::INFINITY;
                        self.progress = s.tick;
                        self.voyage.steering = Some("column_to_bank");
                        c.yaw = Some(yaw_of(bank.sub(pos)));
                        return c;
                    }
                }
                self.outcome = if remaining <= 5.5 {
                    "column_dismount"
                } else {
                    "swim_dismount"
                };
                self.voyage.dismount = Some((self.outcome, s.tick, pos, s.yaw));
                self.transition(s, Phase::Land);
                c.sneak = true;
            }
            return c;
        }
        let mut best = None;
        for turn in [
            0., -22.5, 22.5, -45., 45., -70., 70., -95., 95., -135., 135., 180.,
        ] {
            let heading = desired + turn;
            let dir = view_vector(heading, 0.);
            let mut reach = 0;
            let mut shore = false;
            for i in 1..=10 {
                let mut q = pos.add(dir.scale(i as f64));
                q.y = water_y as f64 + 0.5;
                if hazard(s, q)
                    || s.entities.iter().any(|e| {
                        e.alive
                            && Some(e.id) != self.id
                            && (e.is_player || hull(e.short_kind()))
                            && e.pos.distance_sqr(q) < 3.
                    })
                {
                    break;
                }
                if !footprint(w, q) {
                    shore = via.is_none()
                        && [q, q.add(dir.scale(0.8))]
                            .into_iter()
                            .any(|p| dry(w, p.block().up()));
                    break;
                }
                reach = i;
            }
            if reach == 0 && !shore {
                continue;
            }
            let score = if shore && (turn.abs() < 55. || near_goal || self.returning) {
                30. - turn.abs() * 0.1 - reach as f32 * 0.4
            } else {
                reach as f32 - turn.abs() * 0.13
            };
            if best.is_none_or(|(prev, _, _, _)| score > prev) {
                best = Some((score, heading, reach, shore));
            }
            if turn == 0. && (reach == 10 || shore) {
                break;
            }
        }
        let Some((_, heading, reach, shore)) = best else {
            self.voyage.steering = Some("no_clear_heading");
            return c;
        };
        self.voyage.steering = Some(if self.dock.is_some() {
            "column_to_bank"
        } else if via.is_some() {
            "island_bypass"
        } else if shore {
            "approach_bank"
        } else if heading != desired {
            "alternate_heading"
        } else {
            "direct"
        });
        let error = wrap_degrees(heading - yaw);
        // The boat integrates paddle acceleration into angular velocity
        // before rotating. Brake the turn before crossing the bearing.
        let steer = error - rate * 4.5;
        c.strafe = if steer.abs() > 2. && (error.abs() > 2. || rate.abs() > 0.5) {
            -steer.signum()
        } else {
            0.
        };
        c.yaw = Some(heading);
        let max_speed = if !self.returning && remaining < 8. {
            0.14
        } else if shore && reach <= 4 {
            0.045 + reach as f64 * 0.04
        } else if reach < 6 {
            reach as f64 * 0.04
        } else {
            0.42
        };
        if error.abs() < 24. && speed < max_speed && (reach > 0 || shore) {
            c.forward = 1.;
        } else if speed > max_speed + 0.08 && error.abs() < 45. {
            c.forward = -1.;
        }
        c
    }
}

fn waded_fetch_lane(w: &dyn BlockView, home: Vec3, hull: Vec3) -> bool {
    let delta = hull.sub(home).horizontal();
    let axis = view_vector((yaw_of(delta) / 90.).round() * 90., 0.);
    (2.25..=2.8).contains(&delta.length()) && offshore(hull, home, axis)
        && fetch_lane(w, home, axis)
}

fn offshore(pos: Vec3, home: Vec3, axis: Vec3) -> bool {
    let delta = pos.sub(home);
    let along = delta.dot(axis);
    (1.4..=3.1).contains(&along)
        && (-1.65..=0.8).contains(&delta.y)
        && delta.horizontal().sub(axis.scale(along)).length() <= 0.75
}

// The entry gate remains deliberately narrower. This is a continuation
// check for the same single item after launch, never permission to enter
// deeper water or follow it sideways. Require both the item and every wet
// column under the player and fixed intercept to have a level solid floor.
fn shallow_refusal(w: &dyn BlockView, home: Vec3, f: Fetch, item: Vec3, pos: Vec3) -> Option<&'static str> {
    let axis = f.axis;
    let delta = item.sub(home.add(f.shift));
    let along = delta.dot(axis);
    if !(1.4..=3.1).contains(&along) { return Some("drop_range"); }
    if !(-2.0..=-1.35).contains(&delta.y) { return Some("drop_height"); }
    if delta.horizontal().sub(axis.scale(along)).length() > 1.1 { return Some("drop_lateral"); }
    let two_deep = |v: Vec3| {
        let p = BlockPos::new(v.block().x, home.block().y - 1, v.block().z);
        swim_surface(w, p) && swimmable(w, p.down()) && supported(w, p.down().down())
    };
    let intercept = home.add(f.shift).add(axis.scale(1.95));
    if !two_deep(item) { return Some("drop_floor"); }
    for (center, reason) in [(pos, "player_floor"), (intercept, "intercept_floor")] {
        if ![-0.31, 0.31].into_iter().all(|x| {
            [-0.31, 0.31].into_iter().all(|z| two_deep(center.add(Vec3::new(x, 0., z))))
        }) { return Some(reason); }
    }
    None
}

// Check the full width between the cardinal entry and the fixed intercept.
// Revalidate on every sample, including the direct diagonal return.
fn side_lane(w: &dyn BlockView, home: Vec3, axis: Vec3, shift: Vec3) -> bool {
    [0.5, 1.].into_iter().all(|fraction| {
        let start = home.add(shift.scale(fraction));
        fetch_lane(w, start, axis)
    })
}

// Prove the full swept box for a diagonal across a one-cell corner.
// Radius includes player half-width plus the permitted 0.10 lateral drift.
// Only the original dry landing may be solid: every other touched column
// must be calm surface water with a second water cell or a stable bed.
fn diagonal_lane(w: &dyn BlockView, home: Vec3, axis: Vec3) -> bool {
    if !pickup_support(w, home) || !w.block(home.block().up().up()).is_some_and(|b| b.is_air()) {
        return false;
    }
    let mut last = home;
    for i in 1..=13 {
        let next = home.add(axis.scale(i as f64 * 0.25));
        for x in
            (last.x.min(next.x) - 0.41).floor() as i32..=(last.x.max(next.x) + 0.41).floor() as i32
        {
            for z in (last.z.min(next.z) - 0.41).floor() as i32
                ..=(last.z.max(next.z) + 0.41).floor() as i32
            {
                let p = BlockPos::new(x, home.block().y, z);
                if p == home.block() && i <= 6 {
                    continue;
                }
                if !swim_surface(w, p.down())
                    || !(swimmable(w, p.down().down()) || supported(w, p.down().down()))
                {
                    return false;
                }
            }
        }
        last = next;
    }
    true
}

// Both sides of a player-width strip must go directly from stable bank
// to calm, unobstructed water at the same level. Keep room for coast.
fn fetch_lane(w: &dyn BlockView, home: Vec3, axis: Vec3) -> bool {
    let side = Vec3::new(-axis.z, 0., axis.x);
    pickup_support(w, home)
        && [-0.36, 0., 0.36].into_iter().all(|offset| {
            let base = home.add(side.scale(offset));
            let mut wet = false;
            for i in 0..=13 {
                let p = base.add(axis.scale(i as f64 * 0.25)).block();
                if swim_surface(w, p.down())
                    && (swimmable(w, p.down().down()) || supported(w, p.down().down()))
                {
                    wet = true;
                } else if wet
                    || i > 4
                    || !dry(w, p)
                    || !w.block(p.up().up()).is_some_and(|b| b.is_air())
                {
                    return false;
                }
            }
            wet
        })
}

// Recheck the whole swept player box each tick, including coast after
// releasing sneak. Refuse water gaps, cliffs, slippery banks and head hits.
fn bank_direction(ray:Vec3)->Vec3 {
    // Stay parallel to the shore when the pickup box already spans
    // the lateral error. A diagonal can unnecessarily clip the water.
    if ray.x.abs().min(ray.z.abs())<=0.55 {
        view_vector((yaw_of(ray)/90.).round()*90.,0.)
    } else {ray.normalize()}
}

fn dry_intercept(s:&Snapshot,w:&dyn BlockView,anchor:Vec3,drop:Vec3)->bool {
    if (drop.y-anchor.y).abs()>0.08 || (s.pos.y-anchor.y).abs()>0.01
        || hazard(s,drop) || hazard(s,anchor)
        || !dry(w,BlockPos::new(drop.block().x,anchor.block().y,drop.block().z))
    {return false;}
    let dir=bank_direction(drop.sub(s.pos).horizontal());
    let length=(drop.sub(s.pos).horizontal_length()-0.85).clamp(0.,1.65);
    let mut prev=s.pos;
    for i in 1..=8 {
        let next=s.pos.add(dir.scale(length*i as f64/8.));
        for x in (next.x.min(prev.x)-0.36).floor() as i32..=(next.x.max(prev.x)+0.36).floor() as i32 {
            for z in (next.z.min(prev.z)-0.36).floor() as i32..=(next.z.max(prev.z)+0.36).floor() as i32 {
                let p=BlockPos::new(x,anchor.block().y,z);
                if !dry(w,p) || w.block(p.down()).is_none_or(|b| b.id.ends_with("ice") || b.id=="slime_block") {return false;}
            }
        }
        prev=next;
    }
    true
}

fn pickup_support(w: &dyn BlockView, p: Vec3) -> bool {
    [-0.31, 0.31].into_iter().all(|dx| {
        [-0.31, 0.31].into_iter().all(|dz| {
            let q = p.add(Vec3::new(dx, 0.001, dz)).block();
            dry(w, q)
                && w.block(q.down())
                    .is_some_and(|b| !b.id.ends_with("ice") && b.id != "slime_block")
        })
    })
}

// The pickup box is axis-aligned. Straight dismounts leave only one
// horizontal component near its limit. Require a supported step back
// toward the hull and never turn farther than a normal forward landing.
fn straight_exit(
    s: &Snapshot,
    w: &dyn BlockView,
    pos: Vec3,
    water_y: i32,
    desired: f32,
) -> Option<f32> {
    let axis = (desired / 90.).round() * 90.;
    let at = exit_position(pos, water_y, axis);
    let step = at.sub(view_vector(axis, 0.).scale(0.2));
    (safe_exit(s, w, pos, water_y, axis)
        && pickup_support(w, at)
        && pickup_support(w, step)
        && !hazard(s, step))
    .then_some(axis)
}

// AbstractBoat uses half the sum of hull diagonal and rider width,
// projected to the edge of a square. A submerged or blocked landing
// falls back to the boat itself, so never request one over unverified ground.
fn exit_position(pos: Vec3, water_y: i32, yaw: f32) -> Vec3 {
    let dir = view_vector(yaw, 0.);
    let distance = (1.375 * std::f64::consts::SQRT_2 + 0.60001) / 2.;
    let mut at = pos.add(dir.scale(distance / dir.x.abs().max(dir.z.abs())));
    at.y = water_y as f64 + 1.;
    at
}

fn safe_exit(s: &Snapshot, w: &dyn BlockView, pos: Vec3, water_y: i32, yaw: f32) -> bool {
    let at = exit_position(pos, water_y, yaw);
    !hazard(s, at)
        && !s
            .entities
            .iter()
            .any(|e| e.alive && Some(e.id) != s.vehicle_id && e.pos.distance_sqr(at) < 1.)
        && [-0.31, 0.31].into_iter().all(|x| {
            [-0.31, 0.31]
                .into_iter()
                .all(|z| dry(w, at.add(Vec3::new(x, 0., z)).block()))
        })
}
fn landing_angle(
    s: &Snapshot,
    w: &dyn BlockView,
    pos: Vec3,
    water_y: i32,
    desired: f32,
    wide: bool,
) -> Option<f32> {
    [
        0., -15., 15., -30., 30., -45., 45., -65., 65., -90., 90., -135., 135., 180.,
    ]
    .into_iter()
    .filter(|d: &f32| wide || d.abs() <= 45.)
    .map(|d| desired + d)
    .find(|&a| safe_exit(s, w, pos, water_y, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::GridWorld,
        snapshot::{EntityInfo, Item, RecipeInfo},
    };
    fn shore(end: i32) -> (Snapshot, GridWorld, Vec3) {
        let mut w = GridWorld::flat();
        for x in -5..=5 {
            for z in 1..end {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        let s = Snapshot {
            in_world: true,
            dimension: "minecraft:overworld".into(),
            on_ground: true,
            food: 20,
            health: 20.,
            vehicle_observed: true,
            pos: Vec3::new(0.5, 64., 0.5),
            inventory: vec![Some(Item::new("oak_boat", 1))],
            ..Default::default()
        };
        (s, w, Vec3::new(0.5, 64., end as f64 + 32.))
    }
    fn craft(id: &str, item: &str, n: usize) -> RecipeInfo {
        RecipeInfo {
            id: inventory::normalize(id),
            result: inventory::normalize(id),
            result_count: 1,
            width: 3,
            height: 2,
            ingredients: vec![vec![inventory::normalize(item)]; n],
        }
    }
    fn entity(pos: Vec3) -> EntityInfo {
        EntityInfo {
            id: 17,
            kind: "minecraft:oak_boat".into(),
            pos,
            alive: true,
            width: 1.375,
            height: 0.5625,
            ..Default::default()
        }
    }
    fn ride(s: &mut Snapshot, pos: Vec3, yaw: f32) {
        s.vehicle = Some("minecraft:oak_boat".into());
        s.vehicle_id = Some(17);
        s.vehicle_yaw = Some(yaw);
        s.pos = pos.add(Vec3::new(0., 0.4, 0.));
        s.on_ground = false;
        s.entities = vec![entity(pos)];
        s.tick += 1;
    }
    #[test]
    fn requires_fresh_feed_permission_and_real_water_corridor() {
        let (mut s, mut w, target) = shore(36);
        let mut b = Boat::default();
        assert!(b.start(&s, &w, target, true, false).is_none());
        s.vehicle_observed = false;
        assert!(!b.wants(&s, &w, target));
        s.vehicle_observed = true;
        assert!(!b.wants(&s, &w, Vec3::new(0., 64., 16.)));
        w.limit = 16;
        assert!(!b.wants(&s, &w, target));
        w.limit = 120;
        w.set(BlockPos::new(0, 64, 10), "stone");
        assert!(b.start(&s, &w, target, true, true).is_none());
        let (s, w, target) = shore(15);
        assert!(!b.wants(&s, &w, target));
    }
    #[test]
    fn preparation_uses_known_recipes_or_the_exact_nearby_log() {
        let (mut s, mut w, target) = shore(48);
        s.inventory = vec![
            Some(Item::new("oak_planks", 5)),
            Some(Item::new("crafting_table", 1)),
        ];
        s.recipes = vec![craft("oak_boat", "oak_planks", 5)].into();
        let mut b = Boat::default();
        let (tool, args) = b.start(&s, &w, target, false, true).unwrap();
        assert_eq!(tool, "crafting.craft");
        assert_eq!(args.s("recipeId"), Some("minecraft:oak_boat"));
        assert!(!b.active());
        assert!(b.start(&s, &w, target, false, true).is_none());
        s.inventory.clear();
        let p = BlockPos::new(0, 64, -2);
        w.set(p, "oak_log");
        w.set(p.up().up(), "oak_leaves");
        assert!(prepare(&s, &w, false).is_none());
        let (tool, args) = prepare(&s, &w, true).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.get("observedAt"), Some(&Json::from(p.arr())));
        w.set(p.up(), "gravel");
        assert!(prepare(&s, &w, true).is_none());
    }
    fn cliff(drop: i32, end: i32, slope: bool) -> (Snapshot, GridWorld, Vec3) {
        let (mut s, mut w, target) = shore(end);
        s.inventory.clear();
        s.pos.y += drop as f64;
        for x in -4..=4 {
            for z in -3..=8 {
                let h = if z <= 1 {
                    drop
                } else if slope {
                    (drop - (z - 1) * 2).max(0)
                } else {
                    0
                };
                if h > 0 {
                    w.set(BlockPos::new(x, 63, z), "stone");
                    for y in 64..64 + h {
                        w.set(BlockPos::new(x, y, z), "stone");
                    }
                }
            }
        }
        let trunk = s.feet().offset(2, 0, 0);
        for dy in 0..4 {
            w.set(trunk.offset(0, dy, 0), "oak_log");
        }
        w.set(trunk.offset(0, 4, 0), "oak_leaves");
        (s, w, target)
    }

    #[test]
    fn distant_visible_ocean_retains_a_short_dry_timber_leg_above_a_bare_slope() {
        // Open terrain descends from a forest margin to a treeless shelf.
        // Water starts beyond the old 10..34 probe and is invisible from
        // behind the tree. A sighting must survive the short side trip.
        let (mut s, mut w, target) = shore(90);
        s.inventory.clear();
        s.pos.y = 76.;
        for x in -13..=5 {
            for z in -4..=24 {
                let height = if z <= 1 { 12 } else { (13 - z).max(1) };
                w.set(BlockPos::new(x, 63, z), "stone");
                for y in 64..64 + height {
                    w.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        let trunk = s.feet().offset(-10, 0, 0);
        for dy in 0..4 {
            w.set(trunk.offset(0, dy, 0), "acacia_log");
        }
        w.set(trunk.offset(0, 4, 0), "acacia_leaves");
        let mut b = Boat::default();
        assert!(b.wants(&s, &w, target));
        let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowWater"), Some(false));
        let q = BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        );
        assert!(q.dist_sqr(trunk) <= 4);
        s.pos = q.bottom_center();
        s.tick += 70;
        assert!(!high_coast(&s, &w, target));
        let (action, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(action, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&Json::from(trunk.up().arr())));
        assert_eq!((b.gathered, b.detours, b.shore_walks), (1, 1, 0));
        assert!(!b.active());
        s.tick += 610;
        assert!(!b.wants(&s, &w, target));
    }

    #[test]
    fn poplar_reserve_crafting_and_plain_hull_follow_the_recipe_tag() {
        let (mut s, mut w, target) = shore(80);
        let p = s.feet().offset(2, 0, 0);
        s.inventory.clear();
        w.set(s.feet(), "snow[layers=1]");
        w.set(p, "poplar_log");
        for leaves in [
            "red_poplar_leaves",
            "orange_poplar_leaves",
            "yellow_poplar_leaves",
        ] {
            w.set(p.up(), leaves);
            let (_, args) = reserve_log(&s, &w).unwrap();
            assert_eq!(args.get("observedAt"), Some(&Json::from(p.arr())));
        }
        w.set(p, "stripped_poplar_log");
        assert!(reserve_log(&s, &w).is_none());
        for id in [
            "poplar_log",
            "poplar_wood",
            "stripped_poplar_log",
            "stripped_poplar_wood",
        ] {
            s.inventory = vec![Some(Item::new(id, 3))];
            assert!(enough_wood(&s));
            let mut recipe = craft("poplar_planks", id, 1);
            recipe.result_count = 4;
            s.recipes = vec![recipe].into();
            let (_, args) = prepare(&s, &w, false).unwrap();
            assert_eq!(args.s("item"), Some("minecraft:poplar_planks"));
            assert_eq!(args.i("count"), Some(4));
        }
        s.inventory = vec![
            Some(Item::new("poplar_planks", 5)),
            Some(Item::new("crafting_table", 1)),
        ];
        s.recipes = vec![craft("poplar_boat", "poplar_planks", 5)].into();
        assert_eq!(
            prepare(&s, &w, false).unwrap().1.s("item"),
            Some("minecraft:poplar_boat")
        );
        assert!(!hull("poplar_chest_boat"));
        s.inventory = vec![Some(Item::new("poplar_boat", 1))];
        let mut b = Boat::default();
        assert_eq!(
            b.start(&s, &w, target, true, true).unwrap().0,
            "game.get_state"
        );
        assert_eq!(b.item, "poplar_boat");
    }

    #[test]
    fn a_confirmed_lost_hull_opens_the_local_reserve_before_the_next_coast() {
        let (mut b, mut s, mut w) = offshore_fixture();
        let tree = s.feet().offset(2, 0, 0);
        w.set(tree, "birch_log");
        w.set(tree.up(), "birch_leaves");
        assert!(!b.needs_reserve());
        s.tick += RECOVERY_TICKS + 1;
        b.tick(&s, &w).unwrap();
        assert_eq!(b.refusals, 0);
        assert!(b.needs_reserve());
        assert!(reserve_log(&s, &w).is_some());
        let name = b.item.clone();
        s.inventory[0] = Some(Item::new(&name, 1));
        assert!(reserve_log(&s, &w).is_none());
        b.recovery.status = Some("collected");
        assert!(!b.needs_reserve());
        b.recovery.status = Some("timed_out");
        b.recovery.gone = false;
        assert!(!b.needs_reserve());
    }

    #[test]
    fn reserve_is_local_only_and_preserves_existing_materials() {
        let (mut s, mut w, _) = shore(10);
        let p = s.feet().offset(2, 0, 0);
        w.set(p, "acacia_log");
        s.inventory.clear();
        assert!(reserve_log(&s, &w).is_none()); // no canopy
        w.set(p.up(), "acacia_leaves");
        let (tool, args) = reserve_log(&s, &w).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.i("quantity"), Some(1));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.get("observedAt"), Some(&Json::from(p.arr())));
        let mut b = Boat::default();
        assert!(!b.needs_reserve());
        for _ in 0..3 {
            b.refuse(&s, 16);
        }
        assert!(b.needs_reserve());
        b.note_reserve();
        assert_eq!(
            (b.gathered, b.preparation, b.detours, b.refusals),
            (1, 0, 0, 3)
        );
        for stock in [
            vec![Some(Item::new("acacia_boat", 1))],
            vec![Some(Item::new("oak_log", 3))],
            vec![
                Some(Item::new("crafting_table", 1)),
                Some(Item::new("oak_planks", 5)),
            ],
            vec![
                Some(Item::new("oak_log", 1)),
                Some(Item::new("birch_log", 1)),
                Some(Item::new("acacia_log", 1)),
            ],
        ] {
            s.inventory = stock;
            assert!(reserve_log(&s, &w).is_none());
        }
        s.inventory.clear();
        w.set(p.offset(-1, 0, 0), "stone");
        w.set(p.offset(-1, 1, 0), "stone");
        assert!(reserve_log(&s, &w).is_none()); // no mining through a wall
        s.pos.x = -4.5;
        assert!(reserve_log(&s, &w).is_none()); // no waypoint or speculative mine
    }

    #[test]
    fn high_banks_prepare_in_place_then_leave_the_descent_to_navigation() {
        for (drop, slope) in [(4, true), (10, true), (11, false), (18, false)] {
            let (mut s, w, target) = cliff(drop, 100, slope);
            assert!(high_coast(&s, &w, target), "drop={drop}");
            assert!(Boat::default().start(&s, &w, target, false, true).is_none());
            let mut b = Boat::default();
            let (action, args) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(action, "baritone.mine");
            assert_eq!(
                args.get("observedAt"),
                Some(&Json::from(s.feet().offset(2, 1, 0).arr()))
            );
            assert_eq!((b.detours, b.gathered), (0, 1));
            s.tick += 30;
            s.inventory = vec![
                Some(Item::new("crafting_table", 1)),
                Some(Item::new("oak_planks", 5)),
            ];
            s.recipes = vec![craft("oak_boat", "oak_planks", 5)].into();
            assert_eq!(
                b.start(&s, &w, target, false, true).unwrap().0,
                "crafting.craft"
            );
            s.tick += 30;
            s.inventory = vec![Some(Item::new("oak_boat", 1))];
            assert!(!b.wants(&s, &w, target));
            assert!(!b.active());
            s.pos = Vec3::new(0.5, 63.6, 12.5);
            s.air = 300;
            s.in_water = true;
            s.on_ground = false;
            s.tick += 100;
            assert_eq!(
                b.start(&s, &w, target, false, true).unwrap().0,
                "game.get_state"
            );
            assert_eq!(b.phase, Phase::Launch);
        }
    }
    #[test]
    fn gathering_three_logs_skips_the_detached_stump() {
        let (mut s, mut w, target) = cliff(10, 100, false);
        let mut b = Boat::default();
        for dy in 1..=3 {
            let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(tool, "baritone.mine");
            let p = s.feet().offset(2, dy, 0);
            assert_eq!(args.get("observedAt"), Some(&Json::from(p.arr())));
            w.set(p, "air");
            s.inventory = vec![Some(Item::new("oak_log", dy as u32))];
            s.tick += 30;
        }
        assert!(enough_wood(&s));
        assert!(b.start(&s, &w, target, true, true).is_none());
        assert_eq!(b.gathered, 3);
        assert_eq!(w.state(s.feet().offset(2, 0, 0)), "oak_log");
    }

    #[test]
    fn no_high_bank_logging_for_short_hidden_or_broken_crossings() {
        let (s, w, target) = cliff(10, 27, false);
        assert!(!Boat::default().wants(&s, &w, target));
        let (mut s, mut w, target) = cliff(10, 100, false);
        for y in 63..=78 {
            w.set(BlockPos::new(0, y, 5), "stone");
        }
        assert!(!Boat::default().wants(&s, &w, target));
        for y in 64..=78 {
            w.set(BlockPos::new(0, y, 5), "air");
        }
        w.set(BlockPos::new(0, 63, 20), "stone");
        assert!(!Boat::default().wants(&s, &w, target));
        w.set(BlockPos::new(0, 63, 20), "water");
        assert!(Boat::default().wants(&s, &w, target));
        s.health = 9.;
        assert!(!Boat::default().wants(&s, &w, target));
        s.health = 20.;
        let mut b = Boat::default();
        for _ in 0..3 {
            assert_eq!(
                b.start(&s, &w, target, true, true).unwrap().0,
                "baritone.mine"
            );
            s.tick += 15;
        }
        assert!(b.start(&s, &w, target, true, true).is_none());
        assert_eq!((b.detours, b.gathered), (0, 3));
    }

    #[test]
    fn fast_plank_batches_keep_the_forest_lookout_until_the_third_log() {
        let (mut s, mut w, target) = cliff(10, 100, false);
        let mut b = Boat::default();
        // Two cuts, then the recipe becomes available. No more than the
        // existing three mine requests are permitted.
        let trunk = s.feet().offset(2, 0, 0);
        for dy in 1..=2 {
            let (action, _) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(action, "baritone.mine");
            w.set(trunk.offset(0, dy, 0), "air");
            s.inventory = vec![Some(Item::new("oak_log", dy as u32))];
            s.tick += 70;
        }
        let mut recipe = craft("oak_planks", "oak_log", 1);
        recipe.result_count = 4;
        s.recipes = vec![recipe].into();
        for i in 0..2 {
            let (_, args) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(args.s("item"), Some("minecraft:oak_planks"));
            s.inventory = vec![Some(Item::new("oak_planks", 4 * (i + 1)))];
            if i == 0 {
                s.inventory.push(Some(Item::new("oak_log", 1)));
            }
            s.tick += 6;
        }
        assert!(!enough_wood(&s));
        let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(
            args.get("observedAt"),
            Some(&Json::from(trunk.offset(0, 3, 0).arr()))
        );
        assert_eq!((b.gathered, b.refusals, b.preparation), (3, 0, 5));
        s.inventory.push(Some(Item::new("oak_log", 1)));
        assert!(enough_wood(&s));
    }

    #[test]
    fn unchanged_or_partial_plank_gain_keeps_the_duplicate_guard() {
        for gain in 0..4 {
            let (mut s, w, target) = cliff(10, 100, false);
            let mut b = Boat::default();
            let mut recipe = craft("oak_planks", "oak_log", 1);
            recipe.result_count = 4;
            s.recipes = vec![recipe].into();
            s.inventory = vec![
                Some(Item::new("oak_log", 2)),
                Some(Item::new("oak_planks", 1)),
            ];
            let (_, args) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(args.s("item"), Some("minecraft:oak_planks"));
            s.tick += 6;
            s.inventory[1] = Some(Item::new("oak_planks", 1 + gain));
            assert!(b.start(&s, &w, target, true, true).is_none());
            assert_eq!((b.preparation, b.refusals), (1, 1));
        }
    }

    #[test]
    fn full_supply_sequence_keeps_an_independent_return_walk() {
        let (mut s, mut w, target) = shore(100);
        s.pos.z = -5.5;
        s.inventory.clear();
        let trunk = s.feet().offset(2, 0, 0);
        for dy in 0..4 {
            w.set(trunk.offset(0, dy, 0), "oak_log");
        }
        w.set(trunk.offset(0, 4, 0), "oak_leaves");
        let mut planks = craft("oak_planks", "oak_log", 1);
        planks.result_count = 4;
        s.recipes = vec![
            planks,
            craft("crafting_table", "oak_planks", 4),
            craft("oak_boat", "oak_planks", 5),
        ]
        .into();
        let mut b = Boat::default();
        for dy in 1..=3 {
            if dy == 3 {
                // Two short, independently planned supply legs, as in the
                // live three-log trial. The terrain planner is tested separately.
                for q in [BlockPos::new(0, 64, -5), BlockPos::new(0, 64, -6)] {
                    let step = walk(&s, &w, q).unwrap();
                    b.request(&s, step).unwrap();
                    b.detours += 1;
                    s.pos = q.bottom_center();
                    s.tick += 20;
                }
            }
            assert_eq!(
                b.start(&s, &w, target, true, true).unwrap().0,
                "baritone.mine"
            );
            w.set(trunk.offset(0, dy, 0), "air");
            s.inventory.push(Some(Item::new("oak_log", 1)));
            s.tick += 80;
            if dy == 3 {
                let (_, args) = b.start(&s, &w, target, true, true).unwrap();
                assert_eq!(args.s("item"), Some("minecraft:crafting_table"));
                s.inventory = vec![
                    Some(Item::new("oak_log", 1)),
                    Some(Item::new("oak_planks", 4)),
                    Some(Item::new("crafting_table", 1)),
                ];
                s.tick += 15;
            }
            let (_, args) = b.start(&s, &w, target, true, true).unwrap();
            assert_eq!(args.s("item"), Some("minecraft:oak_planks"));
            s.inventory = vec![Some(Item::new("oak_planks", if dy == 1 { 4 } else { 8 }))];
            if dy == 3 {
                s.inventory.push(Some(Item::new("crafting_table", 1)));
            }
            s.tick += 15;
        }
        let (_, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(args.s("item"), Some("minecraft:oak_boat"));
        assert_eq!(args.b("autoCraftingTable"), Some(true));
        assert_eq!(args.b("cleanupPlacedTable"), Some(true));
        assert_eq!((b.preparation, b.gathered, b.detours), (10, 3, 2));
        let coast = b.coast.unwrap().0;
        let table = s.feet().offset(-1, 0, 0);
        w.set(table, "crafting_table");
        s.inventory = vec![Some(Item::new("oak_planks", 3))];
        assert!(!b.wants(&s, &w, target));
        w.set(table, "air");
        s.inventory.extend([
            Some(Item::new("crafting_table", 1)),
            Some(Item::new("oak_boat", 1)),
        ]);
        s.tick += 110;
        let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("z"), Some(coast.z as i64));
        assert_eq!(args.b("allowWater"), Some(false));
        assert_eq!((b.preparation, b.shore_walks), (10, 1));
        s.pos = coast.bottom_center();
        s.tick += 60;
        assert_eq!(
            b.start(&s, &w, target, true, true).unwrap().0,
            "game.get_state"
        );
        assert_eq!(b.phase, Phase::Launch);
    }

    #[test]
    fn failed_return_walks_yield_to_travel_and_refresh_on_a_new_coast() {
        let (mut s, mut w, target) = shore(100);
        s.pos.z = -5.5;
        let mut b = Boat::default();
        for _ in 0..2 {
            assert_eq!(
                b.start(&s, &w, target, false, true).unwrap().0,
                "baritone.goto"
            );
            s.tick += 50;
        }
        assert!(!b.wants(&s, &w, target));
        s.pos.z = 0.5;
        assert!(b.wants(&s, &w, target)); // direct launch remains possible
        s.pos.z = -5.5;
        s.inventory.clear();
        let mut b = Boat::default();
        for _ in 0..3 {
            assert!(b.start(&s, &w, target, false, true).is_none());
            s.tick += 110;
        }
        assert_eq!(b.refusals, 3);
        assert!(!b.wants(&s, &w, target));
        for x in 35..=45 {
            for z in 1..100 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        s.pos.x += 40.;
        s.inventory = vec![Some(Item::new("oak_boat", 1))];
        let next = target.add(Vec3::new(40., 0., 0.));
        assert_eq!(
            b.start(&s, &w, next, false, true).unwrap().0,
            "baritone.goto"
        );
        assert_eq!((b.refusals, b.shore_walks), (0, 1));
    }

    #[test]
    fn two_single_log_trips_can_finish_the_table_and_hull_budget() {
        let (mut s, mut w, _) = shore(66);
        s.pos.z = -5.5;
        let origin = s.feet();
        let trunk = origin.offset(8, 0, 0);
        for dy in 0..4 {
            w.set(trunk.offset(0, dy, 0), "oak_log");
        }
        w.set(trunk.offset(0, 4, 0), "oak_leaves");
        let mut b = Boat::default();
        b.detours = 2;
        b.gathered = 2;
        b.preparation = 6;
        s.inventory = vec![Some(Item::new("oak_planks", 4))];
        assert!(b.timber_step(&s, &w, origin).is_none());
        s.inventory = vec![Some(Item::new("oak_planks", 8))];
        let step = b.timber_step(&s, &w, origin).unwrap();
        assert_eq!(step.0, "baritone.goto");
        assert_eq!(step.1.b("allowBreak"), Some(false));
        assert_eq!(b.preparation_limit(), 11);
        assert!(b.timber_step(&s, &w, origin).is_none());
        b.preparation = 10;
        assert!(b.request(&s, ("crafting.craft".into(), Json::obj())).is_some());
        assert!(b.request(&s, ("baritone.mine".into(), Json::obj())).is_none());
    }

    #[test]
    fn final_timber_trip_cannot_strand_three_unmatched_board_stacks() {
        let (mut s, mut w, _) = shore(66);
        s.pos.z = -5.5;
        let origin = s.feet();
        s.inventory = vec![Some(Item::new("oak_planks", 4)), Some(Item::new("birch_planks", 4))];
        let mut b = Boat::default();
        b.detours = 2;
        b.gathered = 2;
        let wrong = origin.offset(-2, 0, 0);
        w.set(wrong, "acacia_log");
        w.set(wrong.up(), "acacia_leaves");
        assert!(reserve_log(&s, &w).is_none());
        assert!(prepare(&s, &w, true).is_none());
        assert!(b.timber_step(&s, &w, origin).is_none());
        assert_eq!(b.detours, 2);
        let oak = origin.offset(8, 0, 0);
        for dy in 0..4 {
            w.set(oak.offset(0, dy, 0), "oak_log");
        }
        w.set(oak.offset(0, 4, 0), "oak_leaves");
        let (tool, args) = b.timber_step(&s, &w, origin).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!(args.i("x").is_some_and(|x| x >= 6));
        assert_eq!(b.detours, 3);
        s.pos = oak.offset(-2, 0, 0).bottom_center();
        let (tool, args) = reserve_log(&s, &w).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("blocks"), Some(&Json::from(vec!["minecraft:oak_log"])));
        s.inventory.push(Some(Item::new("oak_log", 1)));
        assert!(enough_wood(&s));
        assert!(reserve_log(&s, &w).is_none());
    }

    #[test]
    fn timber_detour_remembers_the_bank_and_rechecks_wood_and_water() {
        let (mut s, mut w, target) = shore(66);
        s.inventory.clear();
        s.pos.z = -5.5;
        let trunk = BlockPos::new(8, 64, -6);
        for dy in 0..4 {
            w.set(trunk.offset(0, dy, 0), "oak_log");
        }
        w.set(trunk.offset(0, 4, 0), "oak_leaves");
        let mut b = Boat::default();
        assert!(Boat::default().start(&s, &w, target, false, true).is_none());
        let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        let q = BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        );
        assert!(q.dist_sqr(trunk) <= 4);
        s.pos = q.bottom_center();
        s.tick += 45;
        let (tool, args) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.i("quantity"), Some(1));
        assert_eq!(b.gathered, 1);
        s.tick += 35;
        s.inventory = vec![
            Some(Item::new("oak_planks", 5)),
            Some(Item::new("crafting_table", 1)),
        ];
        s.recipes = vec![craft("oak_boat", "oak_planks", 5)].into();
        assert_eq!(
            b.start(&s, &w, target, true, true).unwrap().0,
            "crafting.craft"
        );
        s.tick += 35;
        s.inventory = vec![Some(Item::new("oak_boat", 1))];
        let (tool, goal) = b.start(&s, &w, target, true, true).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!((-1..=0).contains(&goal.i("z").unwrap()));
        assert_eq!(goal.b("allowWater"), Some(false));
        assert_eq!(b.gathered, 1);
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.tick += 60;
        // A single row of stone is itself a valid alternate launch bank.
        // Obstruct the entire remembered corridor, including angled starts.
        for x in -5..=5 {
            for z in 1..=12 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        assert!(b.start(&s, &w, target, true, true).is_none());
        assert!(!b.active());
    }

    #[test]
    fn use_ready_hull_boards_or_one_finishing_log_before_unpacking_reserves() {
        let (mut s, w, _) = shore(60);
        let mut oak = craft("oak_planks", "oak_log", 1);
        let mut birch = craft("birch_planks", "birch_log", 1);
        oak.result_count = 4;
        birch.result_count = 4;
        s.recipes = vec![oak,birch,craft("birch_boat","birch_planks",5),
            craft("crafting_table","birch_planks",4)].into();
        s.inventory = vec![Some(Item::new("oak_log", 3)), Some(Item::new("birch_planks",5)),
            Some(Item::new("crafting_table",1))];
        assert_eq!(prepare(&s,&w,true).unwrap().1.s("item"),Some("minecraft:birch_boat"));
        s.inventory[1]=Some(Item::new("birch_planks",1));
        s.inventory.push(Some(Item::new("birch_log",1)));
        assert_eq!(prepare(&s,&w,true).unwrap().1.s("item"),Some("minecraft:birch_planks"));
        s.inventory = vec![Some(Item::new("oak_log",2)),Some(Item::new("birch_planks",4))];
        assert_eq!(prepare(&s,&w,true).unwrap().1.s("item"),Some("minecraft:crafting_table"));
    }

    #[test]
    fn bamboo_can_fund_both_table_and_raft_but_offhand_cannot_fund_a_recipe() {
        let (mut s,w,_) = shore(60);
        s.recipes = vec![craft("crafting_table","bamboo_planks",4),
            craft("bamboo_raft","bamboo_planks",5)].into();
        s.inventory=vec![None;41];
        s.inventory[0]=Some(Item::new("bamboo_planks",9));
        assert_eq!(prepare(&s,&w,true).unwrap().1.s("item"),Some("minecraft:crafting_table"));
        s.inventory[0]=Some(Item::new("bamboo_planks",5));
        s.inventory[40]=Some(Item::new("crafting_table",1));
        assert!(!enough_wood(&s));
        assert!(prepare(&s,&w,false).is_none());
        s.inventory.swap(1,40);
        assert_eq!(prepare(&s,&w,false).unwrap().1.s("item"),Some("minecraft:bamboo_raft"));
        s.inventory.swap(0,40);
        assert!(!enough_wood(&s));
    }

    #[test]
    fn avoids_more_logging_when_stock_covers_both_table_and_boat() {
        let (mut s, mut w, target) = shore(48);
        w.set(BlockPos::new(0, 64, -2), "oak_log");
        w.set(BlockPos::new(0, 65, -2), "oak_leaves");
        s.inventory = vec![Some(Item::new("oak_log", 3))];
        assert!(enough_wood(&s));
        let mut b = Boat::default();
        assert!(b.start(&s, &w, target, true, true).is_none());
        assert_eq!((b.detours, b.gathered), (0, 0));
    }

    #[test]
    fn launch_requires_item_delta_new_hull_crosshair_and_passenger_identity() {
        let (mut s, w, target) = shore(40);
        let mut b = Boat::default();
        assert_eq!(
            b.start(&s, &w, target, true, true).unwrap().0,
            "game.get_state"
        );
        let aim = b.tick(&s, &w).unwrap();
        assert!(!aim.use_click);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.tick += 1;
        assert!(b.tick(&s, &w).unwrap().use_click);
        s.entities.push(entity(b.launch));
        s.tick += 1;
        assert!(!b.tick(&s, &w).unwrap().use_click);
        assert_eq!(b.phase, Phase::Spawn);
        s.inventory.clear();
        s.tick += 1;
        b.tick(&s, &w);
        assert_eq!(b.phase, Phase::Board);
        s.crosshair = Some(Crosshair::Entity { id: 18 });
        assert!(!b.tick(&s, &w).unwrap().use_click);
        s.crosshair = Some(Crosshair::Entity { id: 17 });
        assert!(b.tick(&s, &w).unwrap().use_click);
        assert!(!b.tick(&s, &w).unwrap().moving());
        ride(&mut s, b.launch, 0.);
        assert!(b.tick(&s, &w).unwrap().forward > 0.);
        s.vehicle_id = Some(18);
        assert!(!b.tick(&s, &w).unwrap().moving());
        assert_eq!(b.outcome, "different_vehicle");
    }

    fn landing_fixture(allow_break: bool) -> (Boat, Snapshot, GridWorld) {
        let (mut s, w, target) = shore(40);
        let mut b = Boat::default();
        b.start(&s, &w, target, allow_break, true).unwrap();
        let aim = b.tick(&s, &w).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.tick += 1;
        assert!(b.tick(&s, &w).unwrap().use_click);
        s.inventory[0] = None;
        s.entities = vec![entity(b.launch)];
        s.tick += 1;
        b.tick(&s, &w);
        s.crosshair = Some(Crosshair::Entity { id: 17 });
        assert!(b.tick(&s, &w).unwrap().use_click);
        ride(&mut s, Vec3::new(0.5, 63.6, 39.3), 0.);
        s.yaw = 0.;
        assert!(b.tick(&s, &w).unwrap().sneak);
        s.vehicle_id = None;
        s.vehicle = None;
        s.vehicle_yaw = None;
        s.pos = Vec3::new(0.5, 64., 40.5);
        s.on_ground = true;
        s.attack_strength = 1.;
        s.entity_reach = 3.;
        s.empty_boat_ids = vec![17];
        s.tick += 1;
        (b, s, w)
    }

    #[test]
    fn dry_recovery_requires_inventory_receipt_after_unmount() {
        let (mut b, mut s, w) = landing_fixture(true);
        let aim = b.tick(&s, &w).unwrap();
        assert!(!aim.attack_click && !aim.moving());
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        s.tick += 1;
        let click = b.tick(&s, &w).unwrap();
        assert!(click.attack_click && !click.attack_hold && !click.moving());
        s.entities.clear();
        s.empty_boat_ids.clear();
        s.tick += 1;
        assert!(!b.tick(&s, &w).unwrap().attack_click);
        assert!(b.active() && b.last_recovery.is_none());
        s.inventory[0] = Some(Item::new("oak_boat", 1));
        s.tick += 10;
        assert!(!b.tick(&s, &w).unwrap().moving());
        assert_eq!(b.outcome, "landed");
        assert!(!b.active());
        let receipt = b.last_recovery.unwrap();
        assert_eq!(receipt.i("vehicleId"), Some(17));
        assert_eq!(
            (receipt.i("before"), receipt.i("after")),
            (Some(0), Some(1))
        );
    }

    #[test]
    fn recovery_outpaces_hull_decay_with_time_left_for_pickup() {
        for interval in [5u64, 6] {
            let (mut b, mut s, w) = landing_fixture(true);
            let aim = b.tick(&s, &w).unwrap();
            s.yaw = aim.yaw.unwrap();
            s.pitch = aim.pitch.unwrap();
            let mut damage = 0u32;
            let mut hits = 0;
            let mut last = None;
            for _ in 0..RECOVERY_TICKS {
                s.tick += 1;
                damage = damage.saturating_sub(1);
                s.attack_strength = if last.is_some_and(|t| s.tick - t < interval) {
                    0.8
                } else {
                    1.
                };
                let c = b.tick(&s, &w).unwrap();
                assert!(!c.moving() && !c.attack_hold);
                if c.attack_click {
                    assert!(s.attack_strength >= 0.95);
                    damage += 10;
                    hits += 1;
                    last = Some(s.tick);
                    if damage > 40 {
                        break;
                    }
                }
            }
            assert_eq!(hits, if interval == 5 { 8 } else { 9 });
            s.entities.clear();
            s.empty_boat_ids.clear();
            s.tick += 1;
            assert!(!b.tick(&s, &w).unwrap().attack_click);
            s.tick += 10;
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            b.tick(&s, &w).unwrap();
            let report = b.report();
            assert_eq!(report.s("recovery"), Some("collected"));
            let trace = report.get("recoveryTrace").unwrap();
            assert_eq!(trace.i("clicks"), Some(hits));
            assert_eq!(trace.i("lastClickTick"), Some(last.unwrap() as i64));
            assert_eq!(trace.b("hullGone"), Some(true));
        }
    }

    #[test]
    fn coast_to_a_wider_bank_before_stepping_off_only_when_clear() {
        // ocean_entry4: 0.905 blocks of water to the bank, leaving
        // 0.367 on land, too little for the first supported pickup pulse.
        let (mut s, mut w, target) = shore(40);
        let mut b = Boat::default();
        b.start(&s, &w, target, true, true).unwrap();
        b.phase = Phase::Sail;
        b.id = Some(17);
        b.recovery.deployed = b.id;
        let pos = Vec3::new(0.5, 63.52, 39.095);
        let drift = Vec3::new(0., 0., 0.052);
        ride(&mut s, pos, 0.);
        assert!(safe_exit(&s, &w, pos, 63, 0.));
        assert!(straight_exit(&s, &w, pos, 63, 0.).is_none());
        assert!(b.coast_for_pickup(&s, &w, pos, 0., drift));
        assert!(!b.coast_for_pickup(&s, &w, pos, 0., Vec3::ZERO));
        assert!(!b.coast_for_pickup(&s, &w, pos, 0., drift.scale(-1.)));
        b.recovery.coast_until = Some(s.tick);
        assert!(!b.coast_for_pickup(&s, &w, pos, 0., drift));
        b.recovery.coast_until = None;
        w.set(BlockPos::new(1, 63, 39), "lava");
        assert!(!b.coast_for_pickup(&s, &w, pos, 0., drift));
        w.set(BlockPos::new(1, 63, 39), "water");
        b.previous = Some((s.tick - 1, 0., pos.sub(drift)));
        let mut p = pos;
        let mut v = drift;
        for i in 0..=6 {
            let c = b.tick(&s, &w).unwrap();
            assert!(!c.moving());
            if c.sneak {
                assert!(i > 0 && straight_exit(&s, &w, p, 63, 0.).is_some());
                break;
            }
            assert_eq!(b.voyage.steering, Some("coast_for_pickup"));
            v = v.scale(0.9);
            p = p.add(v);
            ride(&mut s, p, 0.);
        }
        assert_eq!(b.phase, Phase::Land);
    }

    #[test]
    fn prefer_axis_aligned_recovery_with_room_for_the_dry_step() {
        for yaw in [0., 90., 180., -90.] {
            let (mut s, _, _) = shore(64);
            let mut w = GridWorld::flat();
            let dir = view_vector(yaw, 0.);
            let center = Vec3::new(0.5, 63.6, 0.5);
            let pos = center.sub(dir.scale(1.19));
            let behind = pos.block();
            w.set(behind, "water");
            ride(&mut s, pos, yaw);
            let desired = yaw + 32.;
            assert!(safe_exit(&s, &w, pos, 63, desired));
            let straight = straight_exit(&s, &w, pos, 63, desired).unwrap();
            assert!(wrap_degrees(straight - yaw).abs() < 0.01);
            assert!(
                exit_position(pos, 63, straight).distance(pos)
                    < exit_position(pos, 63, desired).distance(pos)
            );
            // An edge just inside the old dry check cannot support the
            // approach. Retain the ordinary landing search as fallback.
            let narrow = pos.sub(dir.scale(0.19));
            assert!(safe_exit(&s, &w, narrow, 63, yaw));
            assert!(straight_exit(&s, &w, narrow, 63, desired).is_none());
            assert!(landing_angle(&s, &w, narrow, 63, desired, false).is_some());
            w.set(center.block().up(), "stone");
            assert!(straight_exit(&s, &w, pos, 63, desired).is_none());
        }
    }

    #[test]
    fn drifted_drop_gets_only_short_sneaking_steps_after_the_hull_disappears() {
        for (edge, slippery, expect_move) in [
            (0.585, false, true),
            (0.35, false, false),
            (0.585, true, false),
        ] {
            let (mut b, mut s, mut w) = landing_fixture(true);
            s.pos.z = 40. + edge;
            if slippery {
                w.set(s.feet().down(), "ice");
            }
            let anchor = s.pos;
            let aim = b.tick(&s, &w).unwrap();
            s.yaw = aim.yaw.unwrap();
            s.pitch = aim.pitch.unwrap();
            for _ in 0..8 {
                s.tick += 5;
                let c = b.tick(&s, &w).unwrap();
                assert!(c.attack_click && !c.moving());
            }
            s.entities.clear();
            s.empty_boat_ids.clear();
            let mut pulses = 0;
            for i in 0..20 {
                s.tick += 1;
                let c = b.tick(&s, &w).unwrap();
                assert!(!c.attack_click && !c.attack_hold && !c.jump && !c.sprint);
                if i == 9 && expect_move {
                    assert_eq!(pulses, 3, "close the gap before the pickup delay expires");
                }
                if c.moving() {
                    assert!(i >= 2 && c.sneak && c.forward > 0.);
                    pulses += 1;
                }
                s.vel.z -= 0.03 * c.forward as f64;
                s.pos.z += s.vel.z;
                s.vel.z *= 0.546;
                assert!(s.pos.z >= 40.30 && s.pos.distance(anchor) <= 0.25);
            }
            assert_eq!(pulses > 0, expect_move);
            assert!(pulses <= 3 && b.last_recovery.is_none());
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            s.tick += 1;
            let c = b.tick(&s, &w).unwrap();
            assert!(!c.moving() && !c.attack_click && b.last_recovery.is_some());
        }
    }

    fn offshore_fixture() -> (Boat, Snapshot, GridWorld) {
        let (mut b, mut s, mut w) = landing_fixture(true);
        let aim = b.tick(&s, &w).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        for _ in 0..8 {
            s.tick += 5;
            assert!(b.tick(&s, &w).unwrap().attack_click);
        }
        s.air = 300;
        s.max_air = 300;
        s.empty_boat_ids.clear();
        s.crosshair = None;
        s.entities = vec![EntityInfo {
            kind: "minecraft:item".into(),
            id: 48,
            alive: true,
            pos: s.pos.sub(Vec3::new(0., 0., 1.4)),
            ..Default::default()
        }];
        for z in 36..=39 {
            w.set(BlockPos::new(0, 62, z), "water");
        }
        s.tick += 1;
        b.tick(&s, &w).unwrap();
        assert_eq!(b.recovery.drop_id, Some(48));
        s.entities[0].pos = s.pos.sub(Vec3::new(0.2, 1.15, 2.3));
        s.tick += 10;
        (b, s, w)
    }

    #[test]
    fn oblique_hull_drop_uses_the_actual_bank_and_waits_for_inventory() {
        for sign in [-1.,1.] {
            let (mut b,mut s,mut w)=offshore_fixture();
            let home=Vec3::new(0.5-sign*0.1058,64.,40.4545);
            b.recovery.anchor=home;
            b.recovery.last_hull=Some(home.add(Vec3::new(sign*1.225,-0.477,1.272)));
            s.pos=home.add(Vec3::new(sign*0.12,0.,0.12));
            let drop=home.add(Vec3::new(sign*2.16,0.,0.378));
            s.entities[0].pos=drop;
            b.recovery.item_tick=Some(s.tick-1);
            b.recovery.nearby_item=Some((48,drop));
            for x in -4..=4 { w.set(BlockPos::new(x,63,41),"water"); }
            let aim=b.tick(&s,&w).unwrap();
            assert_eq!(b.recovery.bank_drop,Some(drop));
            assert!(!aim.moving() && aim.sneak);
            s.yaw=aim.yaw.unwrap();
            s.tick+=1;
            let walk=b.tick(&s,&w).unwrap();
            assert!(walk.forward>0. && walk.sneak && !walk.attack_click && !walk.use_click);
            s.pos=home.add(Vec3::new(sign*1.25,0.,0.12));
            s.tick+=17;
            s.entities.clear();
            assert!(!b.tick(&s,&w).unwrap().moving() && b.last_recovery.is_none());
            s.inventory[0]=Some(Item::new("oak_boat",1));
            s.tick+=1;
            b.tick(&s,&w);
            assert!(b.last_recovery.is_some() && !b.active());
        }
    }

    #[test]
    fn alternate_strip_demands_current_identity_and_a_clear_return() {
        for fault in ["none","stale","gap","changed","head","replacement"] {
            let (mut b,mut s,mut w)=offshore_fixture();
            let home=s.pos;
            b.recovery.last_hull=Some(home.add(Vec3::new(1.225,-0.477,1.272)));
            let drop=home.add(Vec3::new(2.16,0.,0.378));
            s.entities[0].pos=drop;
            b.recovery.item_tick=Some(s.tick-1);
            b.recovery.nearby_item=Some((48,drop));
            for x in 1..=4 { w.set(BlockPos::new(x,63,40),"water"); }
            match fault {
                "stale"=> b.recovery.item_tick=Some(s.tick-4),
                "gap"=>w.set(BlockPos::new(1,63,40),"air"),
                "head"=>w.set(BlockPos::new(2,65,40),"stone"),
                "replacement"=>s.entities[0].id+=1,
                _=>{}
            }
            let aim=b.tick(&s,&w).unwrap();
            assert!(b.recovery.bank_drop.is_none() && !aim.attack_click);
            if !matches!(fault,"none"|"changed") {
                assert!(b.recovery.fetch.is_none(),"{fault}");continue;
            }
            assert!(b.recovery.fetch.unwrap().axis.x>0.99);
            s.yaw=aim.yaw.unwrap();
            if fault=="changed" {w.set(BlockPos::new(2,63,40),"lava");}
            s.tick+=1;
            assert_eq!(b.tick(&s,&w).unwrap().forward>0.,fault=="none");
        }
    }

    #[test]
    fn drifting_drop_starts_early_then_tracks_a_fixed_intercept_and_returns() {
        for sign in [-1., 1.] {
            let (mut b, mut s, w) = offshore_fixture();
            let home = s.pos;
            // Observed relative offsets from a hull breaking on a straight
            // bank. By tick ten the drop has left the original strip.
            s.tick -= 8;
            s.entities[0].pos = home.add(Vec3::new(sign * 0.45, 0.24, -1.46));
            s.yaw = b.tick(&s, &w).unwrap().yaw.unwrap();
            let f = b.recovery.fetch.unwrap();
            assert!(f.shift.x * sign > 0.9 && !f.returning);
            s.tick += 1;
            let c = b.tick(&s, &w).unwrap();
            assert!(c.forward > 0. && !c.attack_click && !c.use_click);
            s.tick += 6;
            s.on_ground = false;
            s.in_water = true;
            s.pos = home.sub(Vec3::new(0., 0.4, 1.1));
            s.entities[0].pos = home.add(Vec3::new(sign * 1.17, -0.99, -1.78));
            let c = b.tick(&s, &w).unwrap();
            assert!(!b.recovery.fetch.unwrap().returning);
            assert!(view_vector(c.yaw.unwrap(), 0.).x * sign > 0.);
            s.tick += 4;
            s.pos = home.add(Vec3::new(sign * 0.5, -0.92, -1.65));
            s.entities.clear();
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            let c = b.tick(&s, &w).unwrap();
            assert!(c.jump && b.recovery.fetch.unwrap().returning);
            assert!(b.last_recovery.is_none());
            s.tick += 12;
            s.on_ground = true;
            s.in_water = false;
            s.pos = home;
            b.tick(&s, &w).unwrap();
            assert!(b.last_recovery.is_some());
        }
    }

    #[test]
    fn receding_drop_commits_before_the_delay_only_on_a_verified_wide_bank() {
        for sign in [-1, 1] {
            for obstructed in [false, true] {
                let (mut b, mut s, mut w) = offshore_fixture();
                let home = s.pos;
                if obstructed {
                    w.set(BlockPos::new(sign, 64, 39), "stone");
                }
                // Moderate lateral drift, but the item also travels away
                // from the bank by ~0.06 blocks/tick. Mirror both banks.
                s.tick -= 7;
                s.entities[0].pos = home.add(Vec3::new(sign as f64 * 0.22, 0.25, -1.62));
                b.tick(&s, &w).unwrap();
                assert!(b.recovery.fetch.is_none());
                s.tick += 2;
                s.entities[0].pos = home.add(Vec3::new(sign as f64 * 0.29, 0.24, -1.74));
                let c = b.tick(&s, &w).unwrap();
                assert!(!c.attack_click && !c.use_click && b.last_recovery.is_none());
                if obstructed {
                    assert!(b.recovery.fetch.is_none());
                } else {
                    let f = b.recovery.fetch.unwrap();
                    assert!(f.shift.x * sign as f64 > 0.9 && !f.returning);
                    assert_eq!(f.started, s.tick);
                }
            }
        }
    }

    #[test]
    fn diagonal_recovery_uses_inner_strip_along_a_raised_bank() {
        for sign in [-1, 1] {
            for blocked in [false, true] {
                let (mut b, mut s, mut w) = offshore_fixture();
                // Mirrored bank geometry. The normal 0.95 offset clips
                // the second column on land. The first is dry sand with
                // litter, followed by a one-deep lip and deeper water.
                let home = Vec3::new(0.5 + sign as f64 * 0.416, 64., 40.42);
                s.pos = home;
                b.recovery.anchor = home;
                b.recovery.last_hull = Some(home.sub(Vec3::new(0., 0.48, 1.27)));
                w.set(BlockPos::new(sign * 2, 64, 40), "grass_block");
                w.set(BlockPos::new(sign, 64, 40), "leaf_litter");
                w.set(BlockPos::new(sign, 63, 40), "sand");
                w.set(BlockPos::new(sign, 62, 40), "stone");
                if blocked {
                    w.set(BlockPos::new(sign, 63, 38), "bubble_column");
                }
                let axis = Vec3::new(0., 0., -1.);
                assert!(!side_lane(&w, home, axis, Vec3::new(sign as f64 * 0.95, 0., 0.)));
                s.tick -= 2;
                b.recovery.item_tick = Some(s.tick - 1);
                b.recovery.nearby_item = Some((48, home.add(Vec3::new(sign as f64 * 0.73, -0.3, -2.1))));
                s.entities[0].pos = home.add(Vec3::new(sign as f64 * 0.797, -0.397, -2.207));
                assert!(!offshore(s.entities[0].pos, home, axis));
                let c = b.tick(&s, &w).unwrap();
                assert!(!c.attack_click && !c.use_click && b.last_recovery.is_none());
                if blocked {
                    assert!(b.recovery.fetch.is_none());
                } else {
                    let f = b.recovery.fetch.unwrap();
                    assert!((f.shift.x * sign as f64 - 0.65).abs() < 0.001);
                    assert!(side_lane(&w, home, axis, f.shift));
                    assert!(offshore(s.entities[0].pos, home.add(f.shift), axis));
                }
            }
        }
    }

    #[test]
    fn isolated_diagonal_drop_requires_a_swept_return_to_the_same_corner() {
        for sign in [-1, 1] {
            for fault in ["none", "current", "head", "different", "stale", "changed"] {
                let (mut b, mut s, mut w) = offshore_fixture();
                let d = sign as f64;
                let home = Vec3::new(0.5 - 0.069 * d, 64., 40.449);
                b.recovery.anchor = home;
                b.recovery.last_hull = Some(home.add(Vec3::new(d * 1.072, -0.477, -1.272)));
                s.pos = home;
                for x in 1..=5 {
                    w.set(BlockPos::new(x * sign, 63, 40), "water");
                }
                let corner = BlockPos::new(sign, 63, 40);
                let drop = home.add(Vec3::new(d * 2.032, -0.598, -1.053));
                s.entities[0].pos = drop;
                b.recovery.item_tick = Some(s.tick - 1);
                b.recovery.nearby_item = Some((48, drop.sub(Vec3::new(0.09 * d, 0., 0.))));
                match fault {
                    "current" => w.set(corner, "bubble_column"),
                    "head" => w.set(corner.up().up(), "stone"),
                    "different" => s.entities[0].id += 1,
                    "stale" => b.recovery.item_tick = Some(s.tick - 4),
                    _ => {}
                }
                let c = b.tick(&s, &w).unwrap();
                assert!(!c.attack_click && !c.use_click);
                if !matches!(fault, "none" | "changed") {
                    assert!(b.recovery.fetch.is_none(), "{fault}");
                    continue;
                }
                let f = b.recovery.fetch.unwrap();
                assert!(f.axis.x * d > 0.85 && f.axis.z < -0.4 && f.shift == Vec3::ZERO);
                s.yaw = c.yaw.unwrap();
                s.tick += 1;
                if fault == "changed" {
                    w.set(corner, "stone");
                }
                let c = b.tick(&s, &w).unwrap();
                assert_eq!(c.forward > 0., fault == "none");
                assert!(!c.attack_click && !c.use_click && b.last_recovery.is_none());
            }
        }
    }

    #[test]
    fn early_fetch_needs_fresh_outward_motion_and_a_clear_side_strip() {
        for why in ["stale", "toward_bank", "still", "changed_id", "obstructed", "current"] {
            let (mut b, mut s, mut w) = offshore_fixture();
            s.tick -= 8;
            s.entities[0].pos = s.pos.add(Vec3::new(-0.45, 0.24, -1.46));
            match why {
                "stale" => s.tick += 3,
                "toward_bank" => b.recovery.nearby_item.as_mut().unwrap().1.z -= 0.3,
                "still" => b.recovery.nearby_item.as_mut().unwrap().1 = s.entities[0].pos,
                "changed_id" => s.entities[0].id += 1,
                "obstructed" => w.set(BlockPos::new(-1, 64, 39), "stone"),
                _ => w.set(BlockPos::new(-1, 63, 38), "bubble_column"),
            }
            let c = b.tick(&s, &w).unwrap();
            assert!(!c.attack_click && !c.use_click && b.recovery.fetch.is_none(), "{why}");
        }
    }

    #[test]
    fn surface_pickup_requires_dry_return_and_exact_inventory_receipt() {
        for received in [false, true] {
            let (mut b, mut s, w) = offshore_fixture();
            let home = s.pos;
            s.yaw = b.tick(&s, &w).unwrap().yaw.unwrap();
            assert!(b.recovery.fetch.is_some());
            s.tick += 1;
            let c = b.tick(&s, &w).unwrap();
            assert!(c.forward > 0. && !c.sneak && !c.attack_click && !c.use_click);
            s.in_water = true;
            s.on_ground = false;
            s.pos = home.sub(Vec3::new(0., 0.95, 1.65));
            s.tick += 12;
            s.entities.clear();
            if received {
                s.inventory[0] = Some(Item::new("oak_boat", 1));
            }
            let c = b.tick(&s, &w).unwrap();
            assert!(c.jump && !c.attack_click && !c.use_click && b.last_recovery.is_none());
            s.yaw = c.yaw.unwrap();
            s.tick += 1;
            let c = b.tick(&s, &w).unwrap();
            assert!(c.jump && c.forward > 0. && !c.attack_click && !c.use_click);
            s.tick += 14;
            s.in_water = false;
            s.on_ground = true;
            s.pos = home;
            let c = b.tick(&s, &w).unwrap();
            assert!(!c.moving() && !b.active());
            assert_eq!(b.last_recovery.is_some(), received);
        }
    }

    #[test]
    fn fresh_hull_drop_can_settle_on_a_verified_shallow_bottom_during_entry() {
        for sign in [-1, 1] {
            let (mut b, mut s, mut w) = offshore_fixture();
            let home = s.pos;
            s.yaw = b.tick(&s, &w).unwrap().yaw.unwrap();
            for z in 36..=39 { w.set(BlockPos::new(sign, 62, z), "water"); }
            s.in_water = true;
            s.on_ground = false;
            // Relative samples from a natural drop, mirrored across the lane.
            for (x, depth, along, player_depth, progress) in [
                (0.67, 1.71, 2.09, 0.08, 1.16),
                (0.79, 1.99, 2.24, 0.68, 1.36),
                (0.86, 1.97, 2.32, 0.96, 1.75),
                (0.91, 1.94, 2.39, 1.33, 1.92),
            ] {
                s.tick += 3;
                s.pos = home.sub(Vec3::new(0., player_depth, progress));
                s.entities[0].pos = home.add(Vec3::new(x * sign as f64, -depth, -along));
                let c = b.tick(&s, &w).unwrap();
                assert!(!b.recovery.fetch.unwrap().returning);
                assert_eq!(c.jump, player_depth >= 1.32);
                assert!(!c.sneak && !c.attack_click && !c.use_click);
                assert_eq!(c.pitch, Some(0.));
                assert!(b.last_recovery.is_none());
            }
            s.entities.clear();
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            s.tick += 1;
            assert!(b.tick(&s, &w).unwrap().jump);
            assert!(b.last_recovery.is_none());
            s.pos = home;
            s.in_water = false;
            s.on_ground = true;
            s.tick += 14;
            b.tick(&s, &w).unwrap();
            assert!(b.last_recovery.is_some());
        }
    }

    #[test]
    fn shallow_bob_never_extends_a_fetch_over_unknown_depth_or_low_air() {
        for reason in ["deep", "floor", "air", "lateral", "changed", "timeout", "eyes"] {
            let (mut b, mut s, mut w) = offshore_fixture();
            let home = s.pos;
            s.yaw = b.tick(&s, &w).unwrap().yaw.unwrap();
            s.in_water = true;
            s.on_ground = false;
            s.tick += 9;
            s.pos = home.sub(Vec3::new(0., 0.7, 1.8));
            s.entities[0].pos = home.sub(Vec3::new(0., 1.9, 2.2));
            match reason {
                "deep" => w.set(BlockPos::new(0, 61, 38), "water"),
                "floor" => w.set(BlockPos::new(0, 61, 38), "magma_block"),
                "air" => s.air = 250,
                "lateral" => s.entities[0].pos.x += 1.3,
                "changed" => s.entities[0].id += 1,
                "timeout" => s.tick += 21,
                _ => s.eye_in_water = true,
            }
            let c = b.tick(&s, &w).unwrap();
            let expected = match reason {
                "deep" | "floor" => "drop_floor",
                "air" => "shallow_air",
                "lateral" => "drop_lateral",
                "changed" => "missing_or_ambiguous_drop",
                "timeout" => "deadline",
                _ => "submerged",
            };
            let report = b.report();
            let turn = report.get("recoveryTrace").unwrap().get("fetchTurn").unwrap();
            assert_eq!(turn.s("reason"), Some(expected), "{reason}: {turn}");
            assert!(c.jump && b.recovery.fetch.unwrap().returning, "{reason}");
            assert!(!c.sneak && !c.attack_click && !c.use_click && b.last_recovery.is_none());
        }
    }

    #[test]
    fn no_surface_fetch_when_drop_or_exit_is_unsafe() {
        for why in [
            "ambiguous",
            "replaced",
            "deep",
            "air",
            "blocked",
            "current",
            "low_hp",
        ] {
            let (mut b, mut s, mut w) = offshore_fixture();
            match why {
                "ambiguous" => s.entities.push(EntityInfo {
                    id: 49,
                    ..s.entities[0].clone()
                }),
                "replaced" => s.entities[0].id = 49,
                "deep" => s.entities[0].pos.y = 61.,
                "air" => s.air = 200,
                "blocked" => w.set(BlockPos::new(0, 64, 39), "stone"),
                "current" => w.set(BlockPos::new(0, 63, 38), "bubble_column"),
                _ => s.health = 13.,
            }
            let c = b.tick(&s, &w).unwrap();
            assert!(
                !c.attack_click && !c.use_click && b.recovery.fetch.is_none(),
                "{why}"
            );
        }
    }

    #[test]
    fn changed_fetch_lane_or_hull_cancels_without_further_clicks() {
        for why in ["expired", "blocked", "ownership", "reappeared", "danger"] {
            let (mut b, mut s, mut w) = offshore_fixture();
            b.tick(&s, &w).unwrap();
            assert!(b.recovery.fetch.is_some());
            s.in_water = true;
            s.on_ground = false;
            s.pos = s.pos.sub(Vec3::new(0., 0.95, 1.65));
            s.tick += 1;
            match why {
                "expired" => s.tick += 73,
                "blocked" => w.set(BlockPos::new(0, 64, 39), "stone"),
                "ownership" => b.recovery.deployed = None,
                "reappeared" => s.entities.push(entity(s.pos)),
                _ => s.entities.push(EntityInfo {
                    id: 55,
                    hostile: true,
                    ..entity(s.pos)
                }),
            }
            let c = b.tick(&s, &w).unwrap();
            assert!(
                !c.attack_click && !c.use_click && !c.moving() && !b.active(),
                "{why}"
            );
            assert!(b.last_recovery.is_none() && b.outcome == "swimming");
        }
    }

    #[test]
    fn late_hull_removal_never_restarts_clicks_or_infers_a_pickup() {
        for removed in [true, false] {
            let (mut b, mut s, w) = landing_fixture(true);
            let aim = b.tick(&s, &w).unwrap();
            s.yaw = aim.yaw.unwrap();
            s.pitch = aim.pitch.unwrap();
            b.recovery.clicks = 8;
            b.recovery.last_click = Some(s.tick);
            s.tick += 1;
            s.empty_boat_ids.clear();
            assert!(!b.tick(&s, &w).unwrap().attack_click);
            assert!(b.recovery.settling && b.last_recovery.is_none());
            if removed {
                s.entities.clear();
            } else {
                s.empty_boat_ids.push(17);
            }
            s.tick += 1;
            assert!(!b.tick(&s, &w).unwrap().attack_click);
            assert!(b.last_recovery.is_none());
            s.tick += 10;
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            assert!(!b.tick(&s, &w).unwrap().attack_click);
            assert_eq!(b.last_recovery.is_some(), removed);
        }
    }

    #[test]
    fn aim_without_an_entity_pick_never_clicks() {
        let (mut b, mut s, w) = landing_fixture(true);
        s.crosshair = None;
        let aim = b.tick(&s, &w).unwrap();
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        for _ in 0..43 {
            s.tick += 1;
            assert!(!b.tick(&s, &w).unwrap().attack_click);
        }
        assert!(!b.active());
        let report = b.report();
        let trace = report.get("recoveryTrace").unwrap();
        assert_eq!(trace.s("lastGate"), Some("crosshair"));
        assert_eq!(trace.i("crosshairTicks"), Some(0));
        assert_eq!(trace.i("clicks"), Some(0));
    }

    #[test]
    fn recovery_rechecks_every_click_and_releases_on_ambiguity() {
        for case in 0..10 {
            let (mut b, mut s, mut w) = landing_fixture(case != 0);
            let aim = b.tick(&s, &w).unwrap();
            assert!(!aim.attack_click);
            if case == 0 {
                assert!(!b.active());
                continue;
            }
            s.yaw = aim.yaw.unwrap();
            s.pitch = aim.pitch.unwrap();
            s.tick += 1;
            match case {
                1 => s.empty_boat_ids.clear(),
                2 => s.vehicle_observed = false,
                3 => s.crosshair = Some(Crosshair::Entity { id: 18 }),
                4 => s.entities[0].kind = "minecraft:birch_boat".into(),
                5 => s.entities[0].id = 18,
                6 => s.tick += 43,
                7 => w.set(s.feet().down(), "water"),
                8 => s.entities.push(EntityInfo {
                    id: 55,
                    alive: true,
                    hostile: true,
                    pos: s.pos.add(Vec3::new(4., 0., 0.)),
                    ..Default::default()
                }),
                _ => s.inventory[0] = Some(Item::new("oak_boat", 1)),
            }
            let c = b.tick(&s, &w).unwrap();
            assert!(
                !c.attack_click && !c.moving() && !b.active() && b.last_recovery.is_none(),
                "case {case}"
            );
        }
    }

    #[test]
    fn no_blind_dismount_over_water_or_blocked_shore() {
        let (mut s, mut w, _) = shore(60);
        let pos = Vec3::new(0.5, 63.6, 59.3);
        ride(&mut s, pos, 0.);
        assert!(!safe_exit(&s, &w, pos, 63, 180.));
        assert!(safe_exit(&s, &w, pos, 63, 0.));
        for id in ["lava", "cactus", "powder_snow", "water"] {
            w.set(BlockPos::new(0, 63, 60), id);
            assert!(!safe_exit(&s, &w, pos, 63, 0.), "{id}");
        }
        w.set(BlockPos::new(0, 63, 60), "stone");
        w.set(BlockPos::new(0, 65, 60), "stone");
        assert!(!safe_exit(&s, &w, pos, 63, 0.));
    }

    #[test]
    fn supported_beaches_need_a_stable_foundation() {
        let (_, mut w, _) = shore(60);
        let p = BlockPos::new(0, 64, 60);
        for top in ["sand", "red_sand", "gravel"] {
            w.set(p.down(), top);
            w.set(p.offset(0, -2, 0), "sand");
            w.set(p.offset(0, -3, 0), "stone");
            assert!(dry(&w, p));
            for bottom in ["air", "lava", "water"] {
                w.set(p.offset(0, -3, 0), bottom);
                assert!(!dry(&w, p));
            }
        }
    }

    #[test]
    fn surface_launch_tolerates_bobbing_but_never_crafts_underwater() {
        let (mut s, w, target) = shore(100);
        let mut b = Boat::default();
        s.pos = Vec3::new(0.5, 63.5, 8.5);
        s.in_water = true;
        s.on_ground = false;
        s.air = 300;
        s.eye_in_water = true;
        assert!(!b.wants(&s, &w, target));
        s.eye_in_water = false;
        s.inventory = vec![Some(Item::new("oak_planks", 10))];
        assert!(!b.wants(&s, &w, target));
        s.inventory = vec![Some(Item::new("oak_boat", 1))];
        b.start(&s, &w, target, true, true).unwrap();
        s.in_water = false;
        s.pos.y = 64.03;
        s.tick += 1;
        let c = b.tick(&s, &w).unwrap();
        assert!(c.jump);
        s.yaw = c.yaw.unwrap();
        s.pitch = c.pitch.unwrap();
        s.tick += 1;
        s.in_water = true;
        s.pos.y = 63.99;
        assert!(b.tick(&s, &w).unwrap().use_click);
        assert_eq!(b.phase, Phase::Spawn);
    }

    #[test]
    fn failed_swimmer_aim_is_bounded() {
        let (mut s, w, target) = shore(100);
        let mut b = Boat::default();
        s.pos = Vec3::new(0.5, 63.5, 8.5);
        s.in_water = true;
        s.on_ground = false;
        s.air = 300;
        for _ in 0..3 {
            b.start(&s, &w, target, true, true).unwrap();
            s.tick += 33;
            assert!(!b.tick(&s, &w).unwrap().use_click);
            assert!(!b.active());
            s.tick += 121;
        }
        assert!(!b.wants(&s, &w, target));
    }

    #[test]
    fn sea_grass_is_a_swimmable_exit_but_bubbles_or_a_ceiling_are_not() {
        let (mut s, mut w, _) = shore(100);
        let pos = Vec3::new(0.5, 63.6, 45.5);
        s.air = 300;
        for x in -1..=1 {
            for z in 44..=46 {
                w.set(BlockPos::new(x, 62, z), "seagrass");
            }
        }
        let p = BlockPos::new(0, 63, 45);
        w.set(p, "kelp");
        w.set(p.down(), "kelp_plant");
        assert!(clear_pool(&s, &w, pos, 63));
        w.set(p.down(), "bubble_column");
        assert!(!clear_pool(&s, &w, pos, 63));
        w.set(p.down(), "water");
        w.set(p.up(), "ice");
        assert!(!clear_pool(&s, &w, pos, 63));
    }

    fn ocean_arrival() -> (Boat, Snapshot, GridWorld, Vec3) {
        let (mut s, mut w, _) = shore(100);
        let goal = Vec3::new(0.5, 64., 53.5);
        for x in -55..=55 {
            for z in 1..100 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        for x in -5..=5 {
            for z in 48..=58 {
                w.set(BlockPos::new(x, 62, z), "water");
            }
        }
        let mut b = Boat::default();
        b.start(&s, &w, goal, true, true).unwrap();
        b.id = Some(17);
        b.recovery.deployed = b.id;
        b.phase = Phase::Mount;
        s.inventory = vec![None, Some(Item::new("iron_pickaxe", 1))];
        s.air = 300;
        s.max_air = 300;
        let pos = Vec3::new(0.5, 63.6, 53.5);
        ride(&mut s, pos, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        ride(&mut s, pos, 0.);
        (b, s, w, pos)
    }

    // A floating dismount on top of a hull, then one source block
    // over dirt before a grassy bank. The old deep-pool test rejects it.
    fn shallow_dismount(dx: i32, dz: i32) -> (Boat, Snapshot, GridWorld) {
        let (mut s, _, _) = shore(20);
        let mut w = GridWorld::flat();
        let f = BlockPos::new(0, 64, 0);
        for side in -4..=4 {
            for n in -4..=1 {
                let p = f.offset(dx * n + dz * side, -1, dz * n - dx * side);
                w.set(p, "water");
                w.set(p.down(), if n == 1 { "dirt" } else { "water" });
            }
        }
        let bank = f.offset(2 * dx, 0, 2 * dz);
        w.set(f.down().down(), "seagrass");
        w.set(bank.down(), "grass_block");
        w.set(bank, "short_grass");
        s.pos = Vec3::new(0.5, 64.3, 0.5);
        s.air = 300;
        s.tick = 6;
        let b = Boat {
            id: Some(17),
            phase: Phase::Land,
            target: f.offset(4 * dx, 0, 4 * dz).bottom_center(),
            launch: f.down().center(),
            outcome: "column_dismount",
            ..Default::default()
        };
        (b, s, w)
    }

    fn stepped_shore(dx: i32, dz: i32) -> (Boat, Snapshot, GridWorld, BlockPos) {
        let (mut b, mut s, mut w) = shallow_dismount(dx, dz);
        let from = s.feet();
        let bank = from.offset(2 * dx, 0, 2 * dz);
        let axis = Vec3::new(dx as f64, 0., dz as f64);
        for p in [bank.down(), from.offset(dx, -2, dz)] {
            for y in 0..3 { w.set(p.offset(0, -y, 0), "sand"); }
        }
        w.set(bank, "air");
        w.set(bank.offset(dx, 0, dz), "grass_block");
        w.set(from.down().down(), "water");
        s.pos = from.bottom_center().sub(axis.scale(0.44)).add(Vec3::new(0., 0.09, 0.));
        s.integrated = true;
        s.max_air = 300;
        s.inventory = vec![None; 41];
        s.entity_reach = 3.;
        s.attack_strength = 1.;
        s.empty_boat_ids = vec![17];
        s.entities.push(entity(from.bottom_center().sub(axis.scale(0.69)).sub(Vec3::new(0., 0.48, 0.))));
        b.item = "oak_boat".into();
        b.count = 1;
        b.recovery.permitted = true;
        b.recovery.deployed = Some(17);
        (b, s, w, bank)
    }

    #[test]
    fn stepped_beach_recovers_only_after_wading_to_dry_footing() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut b, mut s, w, bank) = stepped_shore(dx, dz);
            let step = b.tick(&s, &w).unwrap();
            assert_eq!(step.forward, 1.);
            assert!(!step.attack_click);
            s.pos = bank.bottom_center();
            s.tick += 12;
            let aim = b.tick(&s, &w).unwrap();
            assert_eq!(b.phase, Phase::Recover);
            assert!(!aim.attack_click && !aim.moving());
            s.yaw = aim.yaw.unwrap();
            s.pitch = aim.pitch.unwrap();
            s.crosshair = Some(Crosshair::Entity { id: 17 });
            for _ in 0..8 {
                s.tick += 5;
                assert!(b.tick(&s, &w).unwrap().attack_click);
            }
            let drop = s.entities[0].pos;
            s.entities = vec![EntityInfo {
                id: 48, kind: "minecraft:item".into(), pos: drop, alive: true,
                ..Default::default()
            }];
            s.empty_boat_ids.clear();
            s.crosshair = None;
            s.tick += 1;
            b.tick(&s, &w).unwrap();
            s.tick += 10;
            b.tick(&s, &w).unwrap();
            let axis = b.recovery.fetch.unwrap().axis;
            s.pos = bank.bottom_center().add(axis.scale(1.9)).sub(Vec3::new(0., 0.5, 0.));
            s.in_water = true;
            s.on_ground = false;
            s.entities.clear();
            s.inventory[0] = Some(Item::new("oak_boat", 1));
            s.tick += 12;
            assert!(b.tick(&s, &w).unwrap().jump);
            assert!(b.last_recovery.is_none());
            s.pos = bank.bottom_center();
            s.in_water = false;
            s.on_ground = true;
            s.tick += 12;
            b.tick(&s, &w).unwrap();
            assert_eq!(b.last_recovery.unwrap().i("vehicleId"), Some(17));
        }
    }

    #[test]
    fn deck_reentry_does_not_infer_ownership_or_ignore_unsafe_exits() {
        for case in ["saved", "expired", "denied", "foreign", "recent", "roof", "missing", "gap"] {
            let (mut b, mut s, mut w, bank) = stepped_shore(0, 1);
            b.finish(&s, "missed_landing");
            match case {
                "saved" => b = Boat::default(),
                "expired" => s.tick += 100,
                "foreign" => b.recovery.deployed = Some(21),
                "roof" => w.set(bank.offset(0, 1, 1), "stone"),
                "missing" => s.entities.clear(),
                "gap" => w.set(bank.offset(0, -2, -1), "water"),
                _ => {}
            }
            let resume = b.resume_deck(&s, &w, case != "denied");
            if matches!(case, "roof" | "missing" | "gap") {
                assert!(resume.is_none(), "{case}");
                continue;
            }
            assert_eq!(resume, Some(bank), "{case}");
            assert_eq!(b.tick(&s, &w).unwrap().forward, 1.);
            s.pos = bank.bottom_center();
            s.tick += 12;
            assert!(!b.tick(&s, &w).unwrap().attack_click);
            assert_eq!(b.active(), case == "recent", "{case}");
        }
    }

    #[test]
    fn grounded_floating_dismount_wades_to_real_dry_footing() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut b, mut s, w) = shallow_dismount(dx, dz);
            assert!(!clear_pool(&s, &w, s.pos, 63));
            let step = b.tick(&s, &w).unwrap();
            assert_eq!(step.forward, 1.);
            assert!(!step.jump && !step.attack_click && !step.use_click);
            let ray = view_vector(step.yaw.unwrap(), 0.);
            assert!(ray.x * dx as f64 + ray.z * dz as f64 > 0.99);
            s.tick += 12;
            s.pos = BlockPos::new(dx, 63, dz).bottom_center();
            s.in_water = true;
            let climb = b.tick(&s, &w).unwrap();
            assert!(climb.jump && climb.forward == 1.);
            assert_eq!(b.phase, Phase::Land);
            s.tick += 12;
            s.in_water = false;
            s.pos = BlockPos::new(2 * dx, 64, 2 * dz).bottom_center();
            b.tick(&s, &w).unwrap();
            assert_eq!(b.outcome, "landed");
            assert_eq!(b.phase, Phase::Idle);
        }
    }

    #[test]
    fn wading_rechecks_dry_exit_water_depth_and_threats_each_tick() {
        for case in 0..7 {
            let (mut b, mut s, mut w) = shallow_dismount(0, 1);
            assert_eq!(b.tick(&s, &w).unwrap().forward, 1.);
            s.tick += 1;
            let shelf = BlockPos::new(0, 63, 1);
            match case {
                0 => w.set(shelf.down(), "water"),
                1 => w.set(shelf, "bubble_column"),
                2 => w.set(shelf.up().up(), "stone"),
                3 => w.set(shelf.offset(0, 0, 1), "lava"),
                4 => s.tick += 60,
                5 => s.air = 90,
                _ => s.entities.push(EntityInfo {
                    kind: "minecraft:drowned".into(),
                    pos: shelf.center(),
                    alive: true,
                    hostile: true,
                    ..Default::default()
                }),
            }
            let stop = b.tick(&s, &w).unwrap();
            assert_eq!(stop.forward, 0., "{case}");
            assert!(!stop.attack_click && !stop.jump && !stop.use_click);
            assert_eq!(b.outcome, "wade_interrupted", "{case}");
        }
    }

    #[test]
    fn reached_column_continues_to_verified_stair_bank_for_recovery() {
        let (mut b, mut s, w, pos) = ocean_arrival();
        let goal = b.target;
        assert!(!b.tick(&s, &w).unwrap().sneak);
        assert_eq!(b.dock.unwrap().0, Vec3::new(0.5, 64., 100.5));
        ride(&mut s, pos, 0.);
        assert_eq!(b.tick(&s, &w).unwrap().forward, 1.);
        let berth = Vec3::new(0.5, 63.6, 99.28);
        ride(&mut s, berth, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        ride(&mut s, berth, 0.);
        assert!(b.tick(&s, &w).unwrap().sneak);
        assert_eq!(b.voyage.dismount.unwrap().0, "goal_bank");
        assert_eq!(b.target, goal);
        assert_eq!(b.voyage.destination, Some(goal));
        s.pos = exit_position(berth, 63, 0.);
        s.on_ground = true;
        s.vehicle = None;
        s.vehicle_id = None;
        s.vehicle_yaw = None;
        s.empty_boat_ids = vec![17];
        s.entity_reach = 3.;
        s.tick += 1;
        assert!(crate::endgame::ocean::sea(&s, &w, goal).is_some());
        assert!(!b.tick(&s, &w).unwrap().attack_click);
        assert_eq!(b.phase, Phase::Recover);
    }

    #[test]
    fn column_transfer_still_works_without_authority_pick_or_intact_bank() {
        for reason in ["unowned", "worn", "collapsed", "stalled"] {
            let (mut b, mut s, mut w, pos) = ocean_arrival();
            match reason {
                "unowned" => b.recovery.deployed = None,
                "worn" => s.inventory[1].as_mut().unwrap().damage = 248,
                _ => {
                    assert!(!b.tick(&s, &w).unwrap().sneak);
                    let bank = b.dock.unwrap().0;
                    if reason == "collapsed" {
                        w.set(bank.block().down(), "water");
                    } else {
                        s.tick += 81;
                        ride(&mut s, pos, 0.);
                        assert!(!b.tick(&s, &w).unwrap().sneak);
                    }
                    ride(&mut s, pos, 0.);
                }
            }
            assert!(b.tick(&s, &w).unwrap().sneak, "{reason}");
            assert!(b.dock.is_none());
            assert_eq!(b.outcome, "column_dismount");
        }
    }

    #[test]
    fn ocean_goal_needs_safe_depth_speed_and_verified_unmount() {
        let (mut s, mut w, _) = shore(100);
        let target = Vec3::new(0.5, 20., 50.5);
        let mut b = Boat::default();
        b.start(&s, &w, target, true, true).unwrap();
        b.id = Some(17);
        b.phase = Phase::Mount;
        let pos = Vec3::new(0.5, 63.6, 48.5);
        s.air = 300;
        ride(&mut s, pos, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        s.tick += 200;
        ride(&mut s, pos, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        assert!(!b.returning);
        for x in -2..=2 {
            for z in 46..=51 {
                w.set(BlockPos::new(x, 62, z), "water")
            }
        }
        s.air = 20;
        ride(&mut s, pos, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        s.air = 300;
        let pos = pos.add(Vec3::new(0., 0., 0.35));
        ride(&mut s, pos, 0.);
        assert!(!b.tick(&s, &w).unwrap().sneak);
        ride(&mut s, pos, 0.);
        assert!(b.tick(&s, &w).unwrap().sneak);
        s.vehicle_id = None;
        s.vehicle = None;
        s.vehicle_observed = false;
        s.in_water = true;
        s.tick += 1;
        b.tick(&s, &w).unwrap();
        assert!(b.active());
        s.vehicle_observed = true;
        s.tick += 1;
        b.tick(&s, &w).unwrap();
        assert!(!b.active());
        assert_eq!(b.outcome, "column");
    }

    #[test]
    fn save_a_workshop_hull_across_a_short_channel_on_a_long_trip() {
        let (mut s, w, near) = shore(42);
        let far = Vec3::new(0.5, 64., 700.);
        let mut b = Boat::default();
        s.air = 300;
        s.inventory = vec![
            Some(Item::new("oak_planks", 5)),
            Some(Item::new("crafting_table", 1)),
        ];
        s.recipes = vec![craft("oak_boat", "oak_planks", 5)].into();
        assert_eq!(
            b.start(&s, &w, far, true, true).unwrap().0,
            "crafting.craft"
        );
        s.inventory = vec![Some(Item::new("oak_boat", 1))];
        b.clear_supply();
        assert!(!b.wants(&s, &w, far));
        assert!(b.start(&s, &w, far, true, true).is_none());
        assert!(b.wants(&s, &w, near));
        assert!(!Boat::default().wants(&s, &w, far));
        assert!(b.wants(&s, &shore(90).1, far));
        s.on_ground = false;
        s.in_water = true;
        s.pos.y = 63.6;
        s.pos.z = 6.5;
        assert!(!b.wants(&s, &w, far));
        s.inventory.push(Some(Item::new("birch_boat", 1)));
        assert!(b.wants(&s, &w, far));
        s.inventory.pop();
        s.inventory.push(Some(Item::new("oak_log", 3)));
        assert!(b.wants(&s, &w, far));
    }

    #[test]
    fn lone_supplied_boat_skips_a_side_channel_during_long_surface_travel() {
        let (mut s, mut w, _) = shore(11);
        s.pos = Vec3::new(0.5, 63.4, 2.5);
        s.in_water = true;
        s.on_ground = false;
        s.air = 300;
        // A diagonal river continues for 30+ blocks, but a goal-directed
        // pilot encounters a safe bank just nine blocks after launch.
        for z in 1..=38 {
            let center = ((z - 2) as f64 * 0.414).round() as i32;
            for x in center - 2..=center + 2 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        let far = Vec3::new(0.5, 64., 1000.);
        let near = Vec3::new(0.5, 64., 55.);
        let origin = surface(&s, &w).unwrap();
        let hit = bank_launch(&w, origin, far).unwrap();
        assert!((hit.x - origin.x).abs() > 0.5);
        let mut b = Boat::default();
        assert!(!b.wants(&s, &w, far));
        assert!(b.start(&s, &w, far, false, true).is_none());
        assert!(!b.active());
        assert!(b.wants(&s, &w, near));
        assert!(b.start(&s, &w, near, false, false).is_none());
        assert!(b.report().get("lastLaunch").unwrap().is_null());
        assert!(b.start(&s, &w, near, false, true).is_some());
        let report = b.report();
        let launch = report.get("lastLaunch").unwrap();
        assert_eq!(launch.s("source"), Some("surface"));
        assert!((launch.f("offsetDegrees").unwrap().abs() - 22.5).abs() < 0.01);
        assert!(launch.get("lastPilotRemaining").unwrap().is_null());
    }

    #[test]
    fn conserve_only_with_safe_exit_and_swim_reserves() {
        let (mut s, mut w, _) = shore(42);
        let far = Vec3::new(0.5, 64., 700.);
        let b = Boat::default();
        s.air = 300;
        s.food = 10;
        assert!(b.wants(&s, &w, far));
        s.food = 20;
        assert!(!b.wants(&s, &w, far));
        w.set(BlockPos::new(0, 63, 38), "seagrass");
        assert!(!b.wants(&s, &w, far));
        w.set(BlockPos::new(0, 63, 38), "bubble_column");
        assert!(b.wants(&s, &w, far));
        w.set(BlockPos::new(0, 63, 38), "water");
        w.set(BlockPos::new(0, 64, 42), "stone");
        assert!(b.wants(&s, &w, far));
    }

    #[test]
    fn short_channels_only_use_a_supplied_hull_and_long_courses_can_gather() {
        let (mut s, mut w, target) = shore(36);
        let mut b = Boat::default();
        s.inventory.clear();
        let p = s.feet().offset(2, 0, 0);
        w.set(p, "oak_log");
        w.set(p.up(), "oak_leaves");
        assert!(!b.wants(&s, &w, target));
        assert!(b.start(&s, &w, target, true, true).is_none());
        assert_eq!((b.preparation, b.gathered, b.refusals), (0, 0, 0));
        s.inventory = vec![Some(Item::new("oak_boat", 1))];
        assert_eq!(
            b.start(&s, &w, target, true, true).unwrap().0,
            "game.get_state"
        );
        let (s, w, target) = cliff(10, 39, false);
        assert!(!Boat::default().wants(&s, &w, target));
        let (mut s, mut w, target) = shore(72);
        s.inventory.clear();
        w.set(p, "oak_log");
        w.set(p.up(), "oak_leaves");
        assert_eq!(
            Boat::default().start(&s, &w, target, true, true).unwrap().0,
            "baritone.mine"
        );
    }

    #[test]
    fn an_obstruction_requires_a_real_passage_and_a_continuation() {
        let (mut s, mut w, target) = shore(112);
        let mut b = Boat::default();
        b.start(&s, &w, target, true, true).unwrap();
        let p = Vec3::new(0.5, 63.6, 37.5);
        ride(&mut s, p, 0.);
        // pilot() is only entered after the passenger link verifies this
        // identity. Without it the traffic check sees our hull as a blocker.
        b.id = s.vehicle_id;
        b.phase = Phase::Sail;
        assert!(b.clear_lane(&s, &w, p, p.add(Vec3::new(0., 0., 5.))));
        for x in -5..=5 {
            for z in 52..=58 {
                w.set(BlockPos::new(x, 63, z), "stone");
            }
        }
        assert!(b.island_leg(&s, &w, p).is_none()); // blocked side lanes
        for x in 6..=32 {
            for z in 1..=111 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        for z in 59..=111 {
            w.set(BlockPos::new(0, 63, z), "stone");
        }
        s.tick += 6;
        assert!(b.island_leg(&s, &w, p).is_none()); // no water ahead beyond land
        for z in 59..=111 {
            w.set(BlockPos::new(0, 63, z), "water");
        }
        s.tick += 6;
        let via = b.island_leg(&s, &w, p).unwrap();
        assert!(via.x > 6.);
        w.set(via.block(), "lava");
        assert!(b.island_leg(&s, &w, p).is_none()); // stale lane is cancelled immediately
    }

    #[test]
    fn broad_island_requires_two_verified_legs_and_a_clear_rejoin() {
        let (mut s, mut w, target) = shore(140);
        for x in -36..=36 {
            for z in 1..140 {
                let land = (-14..=14).contains(&x) && (52..=79).contains(&z);
                w.set(
                    BlockPos::new(x, 63, z),
                    if land { "stone" } else { "water" },
                );
            }
        }
        let mut b = Boat::default();
        b.start(&s, &w, target, true, true).unwrap();
        let p = Vec3::new(0.5, 63.6, 32.5);
        ride(&mut s, p, 0.);
        b.id = s.vehicle_id;
        b.phase = Phase::Sail;
        let via = b.island_leg(&s, &w, p).unwrap();
        assert!(via.z < 52. && via.x.abs() > 14.);
        let exit = b.bypass_exit.unwrap();
        assert!(exit.z > 79.);
        ride(&mut s, via, 0.);
        assert_eq!(b.island_leg(&s, &w, via), Some(exit));
        w.set(exit.block(), "lava");
        assert!(b.island_leg(&s, &w, via).is_none());
    }

    #[test]
    fn paddle_feedback_reaches_the_far_bank_without_false_landing() {
        // Replay the pinned client's water drag and delayed input update.
        for (length, initial, island) in [
            (32, 0., false),
            (72, 22., false),
            (140, -35., false),
            (112, 0., true),
            (144, 0., true),
        ] {
            let (mut s, mut w, target) = shore(length);
            let (width, back) = if length == 144 { (14, 79) } else { (2, 58) };
            if island {
                for x in -36..=36 {
                    for z in 1..length {
                        let id = if (-width..=width).contains(&x) && (52..=back).contains(&z) {
                            "stone"
                        } else {
                            "water"
                        };
                        w.set(BlockPos::new(x, 63, z), id);
                    }
                }
            }
            let mut b = Boat::default();
            b.start(&s, &w, target, true, true).unwrap();
            b.id = Some(17);
            b.phase = Phase::Mount;
            let mut p = Vec3::new(0.5, 63.6, 2.7);
            let mut yaw = initial;
            let mut rotation = 0.;
            let mut vel = Vec3::ZERO;
            let mut input = Controls::idle();
            for _ in 0..750 {
                ride(&mut s, p, yaw);
                let c = b.tick(&s, &w).unwrap();
                if c.sneak {
                    assert_eq!(b.phase, Phase::Land);
                    assert!(p.z > length as f64 - 1.);
                    assert_ne!(b.outcome, "landed");
                    break;
                }
                rotation = rotation * 0.9 - input.strafe;
                yaw += rotation;
                let push = if input.forward > 0. {
                    0.04
                } else if input.forward < 0. {
                    -0.005
                } else if input.strafe != 0. {
                    0.005
                } else {
                    0.
                };
                vel = vel.scale(0.9).add(view_vector(yaw, 0.).scale(push));
                p = p.add(vel);
                if p.z > length as f64 - 0.6875 {
                    p.z = length as f64 - 0.6875;
                    vel.z = 0.;
                }
                if island {
                    if (50.0..=back as f64 + 3.).contains(&p.z) {
                        assert!(footprint(&w, p), "grounded on island at {p:?}");
                    }
                } else {
                    assert!(p.x.abs() < 4.8, "left channel {p:?}");
                }
                if let Some(a) = c.yaw {
                    s.yaw = a;
                }
                input = c;
            }
            assert_eq!(b.phase, Phase::Land, "length {length} at {p:?}");
            assert_eq!(b.diversions > 0, island);
            let report = b.report();
            let launch = report.get("lastLaunch").unwrap();
            let exit = launch.get("dismount").unwrap();
            assert_eq!(exit.s("reason"), Some("intermediate_bank"));
            assert_eq!(exit.f("remaining"), launch.f("lastPilotRemaining"));
            assert!(exit.f("remaining").unwrap() > 30.);
            assert!(launch.get("result").unwrap().is_null());
            s.vehicle = None;
            s.vehicle_id = None;
            s.vehicle_yaw = None;
            s.on_ground = true;
            s.pos = Vec3::new(p.x, 64., length as f64 + 0.5);
            b.tick(&s, &w);
            assert_eq!(b.outcome, "landed");
            let finished = b.report();
            let last = finished.get("lastLaunch").unwrap();
            assert_eq!(last.s("result"), Some("landed"));
            assert_eq!(last.get("dismount"), Some(exit));
        }
    }
}
