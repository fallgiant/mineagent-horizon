//! One action per fresh observation. The mission owns navigation, combat and
//! workstation lifetimes. A missing animal or item is never proof of a meal.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    combat::line_of_sight,
    geom::{BlockPos, Vec3},
    interact, inventory,
    snapshot::{EntityInfo, Item, Snapshot},
    workshop,
};

mod banks;
mod critical;
mod desert;
mod fields;
pub(crate) mod fish;
mod frontier;
mod herds;
mod poultry;
pub(crate) mod rabbit;
mod trees;
pub(crate) use trees::canopy_matches;

type Action = (String, Json);
type Boundary = [(Vec3, f64); 16];

fn survey_gain(edges: &Boundary, step: Vec3) -> f64 {
    edges.iter().map(|(axis, extent)| axis.dot(step) - extent)
        .fold(f64::NEG_INFINITY, f64::max)
}

type ViewPenalty = fn(&dyn BlockView, BlockPos, BlockPos) -> f64;
type CoveragePenalty<'a> = &'a dyn Fn(BlockPos, BlockPos, &std::collections::VecDeque<BlockPos>) -> f64;

#[derive(Default)]
pub struct Forage {
    fleece_tried: Vec<String>,
    chicken_trip: Option<(u64, u32, bool)>,
    source: Option<Source>,
    banks: banks::Memory,
    timber: trees::Memory,
    desert: desert::Survey,
    herd: herds::Detour,
    angler: fish::Angler,
    herd_probe: Option<(u64, u64)>,
    cover_probe: Option<u64>,
    food_miss: Option<u64>,
    empty_ground: std::collections::VecDeque<(u64, BlockPos)>,
    empty_surface: std::collections::VecDeque<(u64, BlockPos)>,
    pub(crate) allow_kitchen: bool,
    pub(crate) allow_rabbit_sprint: bool,
    rabbit_after: u64,
    pub(crate) prefer_wool: bool,
    emergency_orders: std::collections::VecDeque<u64>,
    pending_leg: Option<(BlockPos, BlockPos)>,
    stalled: std::collections::VecDeque<(BlockPos, u64)>,
    surveys: std::collections::VecDeque<BlockPos>,
    survey_dimension: String,
    expedition_tick: Option<u64>,
    last_choice: Option<BlockPos>,
    bearing: Option<Vec3>,
}

struct Source {
    dimension: String,
    tick: u64,
    at: Vec3,
    animal: Option<String>,
    emergency_start: Option<(i32, f32, Vec3)>,
    critical: critical::Progress,
    food_drop: &'static str,
    chicken_before: Option<u32>,
    pickup_since: Option<u64>,
    old_drops: Vec<i32>,
    attempts: u8,
    uses: u8,
}

fn coords(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}

fn walk(p: BlockPos, radius: f64) -> Action {
    (
        "baritone.goto".into(),
        coords(p)
            .with("radius", radius)
            .with("allowBreak", false)
            .with("allowPlace", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("allowSprint", false)
            .with("maxFall", 1)
            .with("avoidHostiles", true),
    )
}

fn herd_walk(p: BlockPos, radius: f64) -> Action {
    let (tool, args) = walk(p, radius);
    (tool, args.with("herdWalk", true))
}

fn near_threat(s: &Snapshot, at: Vec3) -> bool {
    s.entities
        .iter()
        .any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(at) < 64.)
}

fn sand(id: &str) -> bool {
    matches!(id, "sand" | "red_sand")
}

// A dune may be several layers thick. Follow the whole vertical load path
// to a known solid base. Never assume a suspended sheet is safe merely
// because the game has not yet processed a neighboring block update.
pub(crate) fn supported(w: &dyn BlockView, floor: BlockPos) -> bool {
    const MAX_SAND: i32 = 12;
    for depth in 0..=MAX_SAND {
        let q = floor.offset(0, -depth, 0);
        if q.y < w.min_y() {
            return false;
        }
        let Some(b) = w.block(q) else { return false };
        if !b.standable() || b.fluid != Fluid::None {
            return false;
        }
        if !b.falls {
            return depth == 0 || b.full() && !b.id.ends_with("_leaves");
        }
        if !sand(&b.id) {
            return false;
        }
    }
    false
}

pub(crate) fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    [p, p.up()]
        .into_iter()
        .all(|q| w.block(q).is_some_and(|b| b.passable() && b.fluid == Fluid::None))
        && supported(w, p.down())
}

/// A heel can remain on a ledge while the centre is over air or the
/// surface of a pond. Recenter on the existing support without swimming.
pub(crate) fn ledge_support(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let f = s.feet();
    if !s.on_ground || s.in_water || s.in_lava || !s.pos.is_finite()
        || (s.pos.y - f.y as f64).abs() > 0.01
    {
        return None;
    }
    let under = w.block(f.down())?;
    let shore = under.id == "water" && matches!(under.fluid, Fluid::Water { source: true, .. });
    if !under.is_air() && !shore { return None; }
    if shore && (s.eye_in_water || s.on_fire || s.vehicle_id.is_some() || s.gliding
        || !s.vel.is_finite() || s.vel.horizontal_length() > 0.055
        || ![f, f.up()].iter().all(|&p| w.block(p).is_some_and(|b| b.is_air())))
    { return None; }
    let mut best = None;
    for dx in -1..=1 {
        for dz in -1..=1 {
            let q = f.offset(dx,0,dz);
            let delta = q.bottom_center().sub(s.pos);
            if q == f || delta.x.abs() >= 0.799 || delta.z.abs() >= 0.799
                || !safe(w,q) || near_threat(s,q.center())
                // Require contact with a full dry bank, not a neighbouring
                // slab or a diagonal shortcut across two water columns.
                || shore && (dx != 0 && dz != 0 || !w.block(q.down()).is_some_and(|b| b.full()))
            {
                continue;
            }
            if dx != 0 && dz != 0 && [f.offset(dx,0,0), f.offset(0,0,dz)].iter()
                .any(|&p| [p,p.up()].iter().any(|&a| !w.block(a).is_some_and(|b| b.is_air())))
            {
                continue;
            }
            let d = delta.horizontal_length();
            if best.is_none_or(|(prev,_)| d < prev) {
                best = Some((d,q));
            }
        }
    }
    best.map(|(_,q)| q)
}

fn dry_context(w: &dyn BlockView) -> crate::path::PathContext<'_> {
    let mut ctx = crate::path::PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    ctx
}

// Crossing a low tread to a higher grid cell can require a 1.5-block
// jump. Stay level through village steps and avoid jumping on crops.
pub(crate) fn survey_transition(w: &dyn BlockView, from: BlockPos, to: BlockPos) -> bool {
    from.y == to.y || [from, to].into_iter().all(|p| w.block(p.down()).is_some_and(|b|
        b.id != "farmland" && !b.id.ends_with("_stairs")
            && !(b.id.ends_with("_slab") && b.collision < 1.)))
}

fn safe_route(s: &Snapshot, w: &dyn BlockView, route: &crate::path::PlanResult) -> bool {
    route.complete
        && route
            .moves
            .iter()
            .all(|m| safe(w, m.to) && survey_transition(w, m.from, m.to) && !near_threat(s, m.to.center()))
}

// Combat moves independently of navigation. Only initiate it on a short,
// visible approach with continuous footing and room at the target.
fn approach(s: &Snapshot, w: &dyn BlockView, at: Vec3) -> bool {
    approach_from(s, w, s.pos, at)
}

fn approach_from(s: &Snapshot, w: &dyn BlockView, origin: Vec3, at: Vec3) -> bool {
    if !at.is_finite() || at.distance_sqr(origin) > 18. * 18. || near_threat(s, at) {
        return false;
    }
    let steps = (at.distance(origin) * 2.).ceil().max(1.) as i32;
    let delta = at.sub(origin);
    let mut last = origin.add(Vec3::new(0., 0.001, 0.)).block();
    for i in 1..=steps {
        let pos = origin.add(delta.scale(i as f64 / steps as f64)).block();
        if pos == last && i != steps {
            continue;
        }
        let Some(p) = [0, 1, -1]
            .into_iter()
            .map(|y| pos.offset(0, y, 0))
            .find(|&q| (q.y - last.y).abs() <= 1 && safe(w, q))
        else {
            return false;
        };
        if near_threat(s, p.bottom_center()) {
            return false;
        }
        last = p;
    }
    last == at.block()
}

fn cook(s: &Snapshot) -> Option<Action> {
    if s.count("furnace") == 0 {
        return None;
    }
    for (raw, cooked) in [
        ("beef", "cooked_beef"),
        ("porkchop", "cooked_porkchop"),
        ("mutton", "cooked_mutton"),
        ("chicken", "cooked_chicken"),
        ("salmon", "cooked_salmon"),
        ("cod", "cooked_cod"),
        ("potato", "baked_potato"),
        ("rabbit", "cooked_rabbit"),
    ] {
        let count = s.count(raw).min(8);
        if count == 0 || !workshop::can_accept(s, &Item::new(cooked, 1)) {
            continue;
        }
        let Some(fuel) = workshop::choose_fuel(s, &inventory::normalize(raw), count) else {
            continue;
        };
        let capacity = workshop::burn_ticks(&fuel).unwrap_or(0).saturating_mul(s.count(&fuel)) / 200;
        if capacity == 0 {
            continue;
        }
        return Some((
            "furnace.smelt".into(),
            Json::obj()
                .with("input", inventory::normalize(raw))
                .with("output", inventory::normalize(cooked))
                .with("count", count.min(capacity))
                .with("fuel", fuel)
                .with("privateFurnace", true)
                .with("cleanupAfter", true),
        ));
    }
    None
}

// Horizon reports the live bounding box, not an age flag. Exclude undersized,
// unknown, custom named, hostile or pet entities before considering distance.
pub(crate) fn prey(s: &Snapshot, e: &EntityInfo, can_cook: bool) -> Option<(&'static str, u32)> {
    let (drop, worth, width, height) = match e.short_kind() {
        "cow" => ("beef", 8, 0.85, 1.32),
        "pig" => ("porkchop", 8, 0.85, 0.85),
        "sheep" => ("mutton", 6, 0.85, 1.20),
        "chicken" if can_cook => ("chicken", 6, 0.38, 0.65),
        "rabbit" => ("rabbit", 5, 0.38, 0.45),
        _ => return None,
    };
    if !e.alive
        || e.is_player
        || e.hostile
        || e.tamed
        || e.custom_named
        || e.targeting_me
        || e.health.is_some_and(|hp| !hp.is_finite() || hp <= 0.)
        || e.uuid.trim().is_empty()
        || !e.pos.is_finite()
        || !(width..=1.1).contains(&e.width)
        || !(height..=1.7).contains(&e.height)
        || e.name
            .as_deref()
            .is_some_and(|name| !name.eq_ignore_ascii_case(e.short_kind()) && name != e.kind)
    {
        return None;
    }
    workshop::can_accept(s, &Item::new(drop, 1)).then_some((drop, worth))
}

fn same_id(a: &str, b: &str) -> bool {
    let normalize = |ch: u8| ch.to_ascii_lowercase();
    a.bytes()
        .filter(|c| *c != b'-')
        .map(normalize)
        .eq(b.bytes().filter(|c| *c != b'-').map(normalize))
}

// A hillside can have a genuine one-step descent beside the animal.
// Require a broad lower tread and a dry runout, never an isolated hole,
// a second drop, a low ceiling or an unsupported lip.
fn grazing_step(w: &dyn BlockView, origin: BlockPos, x: i32, z: i32) -> bool {
    let q = origin.offset(x, 0, z);
    if safe(w, q) || (w.block(q).is_some_and(|b| b.full() && b.standable()) && safe(w, q.up())) {
        return true;
    }
    let lower = q.down();
    let pad = |p: BlockPos| {
        // safe() checks each layer down to a solid base. A broad supported
        // dune tread is as usable here as it is on a level approach.
        safe(w, p)
            && w.block(p.down()).is_some_and(|b| b.full() && !b.id.ends_with("_leaves"))
            && w.block(p.up().up()).is_some_and(|b| b.passable() && b.fluid == Fluid::None)
    };
    pad(lower) && pad(lower.offset(x, 0, z))
        && pad(lower.offset(z, 0, -x)) && pad(lower.offset(-z, 0, x))
}

// A single two-high natural bank beside a small animal blocks pursuit
// in that direction. It is not a drop. Require level dry footing on all
// other sides, including the approach, and never infer safety from a fence,
// overhead lip, falling block, cliff or a second enclosing wall.
fn grazing_room(s: &Snapshot, w: &dyn BlockView, animal: &EntityInfo) -> bool {
    let p = animal.pos.block();
    let sides = [(0, 1), (0, -1), (1, 0), (-1, 0)];
    let Some((x,z)) = sides.into_iter().find(|&(x,z)| !grazing_step(w,p,x,z)) else {
        return true;
    };
    if !matches!(animal.short_kind(), "rabbit" | "chicken")
        || !s.integrated || !s.in_world || s.creative || s.food < 12 || s.health < 14.
        || s.hurt_time > 0 || s.damage_taken > 0. || s.in_water || s.on_fire
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id,&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
    { return false; }
    let wall = p.offset(x,0,z);
    [wall,wall.up()].into_iter().all(|q| w.block(q).is_some_and(|b|
        b.full() && !b.dangerous && !b.falls && b.fluid == Fluid::None
        && (matches!(b.id.as_str(), "stone" | "dirt" | "grass_block" | "podzol" | "snow_block")
            || b.id.ends_with("_log"))))
        && sides.into_iter().all(|(dx,dz)| {
            let q = p.offset(dx,0,dz);
            q == wall || safe(w,q) && w.block(q.down()).is_some_and(|b|
                b.full() && !b.falls && !b.id.ends_with("_leaves"))
        })
}

fn hunt_candidates<'a>(
    s: &'a Snapshot,
    w: &dyn BlockView,
    range: std::ops::RangeInclusive<f64>,
    can_cook: bool,
) -> Vec<(&'a EntityInfo, f64, &'static str)> {
    let mut candidates: Vec<_> = s
        .entities
        .iter()
        .filter_map(|e| {
            let (drop, value) = prey(s, e, can_cook)?;
            let d = e.pos.distance(s.pos);
            if !range.contains(&d)
                || near_threat(s, e.pos)
                || !safe(w, e.pos.block())
                || same_id(&e.uuid, &s.player_uuid)
                || s.players.iter().any(|(id, _)| same_id(id, &e.uuid))
                || s.entities.iter().any(|other| {
                    !std::ptr::eq(e, other)
                        && (same_id(&other.uuid, &e.uuid)
                            || other.alive
                                && (other.is_player
                                    || other.tamed
                                    || other.custom_named
                                    || matches!(other.short_kind(), "player" | "wolf" | "cat" | "horse" | "parrot")
                                    || other.name.as_deref().is_some_and(|n| {
                                        !n.eq_ignore_ascii_case(other.short_kind()) && n != other.kind
                                    }))
                                && other.pos.distance_sqr(e.pos) < 16.)
                })
                || !grazing_room(s,w,e)
            {
                return None;
            }
            Some((e, d - value as f64 * 0.4, drop))
        })
        .collect();
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    candidates
}

fn hunt<'a>(s: &'a Snapshot, w: &dyn BlockView, can_cook: bool, prefer_wool: bool) -> Option<(&'a EntityInfo, &'static str)> {
    let candidates = hunt_candidates(s, w, 0.0..=32.0, can_cook);
    // Keep a walk to a feeding ground separate from permission to swing.
    // Long approaches can go around trees or hills. At close range require
    // a fresh direct sightline and a safe pursuit on observed terrain.
    for &(e, _, drop) in candidates.iter().take(8) {
        if line_of_sight(w, s.eye(), e.eye()) && approach(s, w, e.pos) {
            // An existing food order can also yield wool. Never extend a
            // chase, change the emergency ranking or create another hunt.
            if prefer_wool && drop != "mutton" && s.integrated && !s.creative
                && s.food >= 18 && s.health >= 18. && s.hurt_time == 0 && s.damage_taken == 0.
                && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
                && s.players.iter().all(|(id,_)| !id.is_empty() && same_id(id,&s.player_uuid))
                && !s.entities.iter().any(|other| other.is_player || other.short_kind() == "player")
                && s.count("shears") == 0 && e.pos.distance(s.pos) <= 5.
                && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 5
                && !crate::progression::fleece::stocked(s)
                && let Some(&(sheep, _, wool_drop)) = candidates.iter().take(8).find(|(other, _, kind)| {
                    *kind == "mutton" && other.pos.distance_sqr(s.pos) <= e.pos.distance_sqr(s.pos)
                        && line_of_sight(w, s.eye(), other.eye()) && approach(s, w, other.pos)
                })
            {
                return Some((sheep, wool_drop));
            }
            return Some((e, drop));
        }
    }
    let ctx = dry_context(w);
    for (e, _, drop) in candidates
        .into_iter()
        .filter(|(e, _, _)| e.pos.distance(s.pos) > 5.)
        .take(3)
    {
        let plan = crate::path::plan(&ctx, s.feet(), &crate::path::Goal::Block(e.pos.block()), 420);
        if safe_route(s, w, &plan) {
            return Some((e, drop));
        }
    }
    None
}

// Finish a small first cook without committing to another distant herd.
// Recheck the adult, approach and available fuel after every pickup.
pub(crate) fn batch_chicken<'a>(s: &'a Snapshot, w: &dyn BlockView) -> Option<&'a EntityInfo> {
    let raw = s.count("chicken");
    // With a private furnace already packed, a second bird covers the
    // travel reserve. Never pursue a third or start a separate walking leg.
    let packed = s.count("furnace") > 0;
    if !(1..=2).contains(&raw) || (packed && raw != 1) || !s.integrated || !s.in_world || s.dead || s.creative
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || s.food < 18 || s.health < 18. || !s.health.is_finite() || !s.pos.is_finite()
        || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.gliding || s.vehicle.is_some()
        || s.screen_open || s.menu.is_some() || s.using_item || s.hurt_time != 0 || s.damage_taken > 0.
        || s.count("crafting_table")==0 || s.feet().y < 48
        || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 4
        || !s.inventory.iter().take(36).flatten().any(|i|
            matches!(i.short(), "stone_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe")
                && i.count > 0 && i.durability_left().is_some_and(|n| n >= 16))
        || s.inventory.iter().take(36).flatten().any(|i|
            i.count > 0 && i.short() != "chicken" && inventory::food_value(&i.id).is_some())
        || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id,&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player"
            || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos)<144.))
        || !safe(w,s.feet())
    { return None; }
    let fuel = workshop::choose_fuel(s, "minecraft:chicken", raw+1)?;
    let available = s.count(&fuel).saturating_sub(if fuel=="minecraft:stick" {2} else {0});
    if available * workshop::burn_ticks(&fuel)? < (raw+1)*200 {
        if packed { return None; }
        // kitchen_prep can turn one spare log into four planks before
        // placing the furnace. Never budget the final log or a missing recipe.
        if !s.inventory.iter().take(36).flatten().any(|it| it.count>=2
            && it.short().strip_suffix("_log").is_some_and(|wood| {
                let boards = format!("minecraft:{wood}_planks");
                workshop::burn_ticks(&boards)==Some(300)
                    && workshop::find_recipe(s,&boards).is_some_and(|r| r.fits_2x2()
                        && r.result_count==4 && r.ingredients.len()==1
                        && r.ingredients[0].contains(&it.id))
            })) { return None; }
    }
    let range = if packed { 5. } else { 12. };
    hunt_candidates(s,w,0.0..=range,true).into_iter()
        .filter(|(e,_,drop)| *drop=="chicken" && (!packed || e.vel.horizontal_length() <= 0.12)).take(3)
        .map(|(e,_,_)| e)
        .find(|e| line_of_sight(w,s.eye(),e.eye()) && approach(s,w,e.pos))
}

// The campaign enables this only during fresh solo provisioning. Keep
// both the approach and the pickup on a continuous, level, visible shelf.
pub(crate) const EMERGENCY_MEAL: &str = "mineagent:emergency_meal:";

fn quiet_shelf(s: &Snapshot, w: &dyn BlockView, at: Vec3) -> bool {
    if !s.in_world || s.dead || s.creative || !s.on_ground || s.in_water || s.in_lava
        || s.eye_in_water || s.on_fire || s.gliding || s.vehicle.is_some()
        || s.screen_open || s.menu.is_some() || s.using_item || s.hurt_time != 0
        || s.damage_taken > 0. || s.fall_distance > 0. || s.air < 270
        || !s.pos.is_finite() || !at.is_finite() || at.distance(s.pos) > 7.
        || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id, &s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player"
            || e.alive && (e.hostile || e.fuse_lit || e.targeting_me
                || matches!(e.short_kind(), "arrow" | "spectral_arrow" | "trident" | "small_fireball" | "fireball"))
                && (!e.pos.is_finite() || e.pos.distance(s.pos).min(e.pos.distance(at)) < 16.))
    { return false; }
    let f = s.feet();
    if at.block().y != f.y || (s.pos.y - f.y as f64).abs() > 0.05 { return false; }
    let pad = |q: BlockPos| safe(w, q) && w.block(q.down()).is_some_and(|b|
        b.full() && !b.falls && !b.id.ends_with("_leaves") && !b.id.ends_with("ice")
            && !matches!(b.id.as_str(), "slime_block" | "honey_block"));
    let delta = at.sub(s.pos);
    let steps = (delta.length() * 4.).ceil().max(1.) as i32;
    let mut prev = None;
    for i in 0..=steps {
        let p = s.pos.add(delta.scale(i as f64 / steps as f64)).block();
        if prev == Some(p) { continue; }
        if p.y != f.y || ![(0,0),(1,0),(-1,0),(0,1),(0,-1)].iter()
            .all(|&(x,z)| pad(p.offset(x,0,z))) { return false; }
        prev = Some(p);
    }
    true
}

fn emergency_prey<'a>(s: &'a Snapshot, w: &dyn BlockView, target: Option<i32>)
    -> Option<(&'a EntityInfo, &'static str)>
{
    if !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !s.pos.is_finite() || !(s.health > 0. && s.health <= 6.) || s.food >= 18
        || s.inventory.iter().flatten().any(|i| i.count > 0 && i.short() != "chicken"
            && inventory::food_value(&i.id).is_some())
    { return None; }
    if s.health <= 4. {
        return critical::candidate(s,w,target).or_else(|| rabbit::candidate(s,w,target));
    }
    if s.food > 14 {
        return rabbit::candidate(s,w,target);
    }
    hunt_candidates(s, w, 0.0..=7., false).into_iter()
        .filter(|(e, _, _)| target.is_none_or(|id| id == e.id)
            && matches!(e.short_kind(), "sheep" | "cow" | "pig") && !e.fuse_lit)
        .take(4)
        .find(|(e, _, _)| line_of_sight(w, s.eye(), e.eye()) && quiet_shelf(s, w, e.pos))
        .map(|(e, _, drop)| (e, drop))
        .or_else(||rabbit::candidate(s,w,target))
}

pub(crate) fn emergency_in_reach(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    e.pos.distance(s.pos) <= 2.8 && emergency_prey(s, w, Some(e.id))
        .is_some_and(|(live, _)| live.uuid == e.uuid)
}

impl Forage {
    fn emergency_meal(&self, s: &Snapshot, w: &dyn BlockView) -> Option<(&'static str, Action)> {
        if !self.allow_kitchen { return None; }
        let orders = self.emergency_orders.iter().filter(|&&t| t <= s.tick && s.tick-t < 160).count();
        // A first hit can knock an animal out of range. Two short
        // approaches can then exhaust the normal budget before the next
        // swing. Reserve one approach and one stationary follow-up for
        // the same continuously observed animal after a real HP decrease.
        let recovery = critical::eligible(s);
        let follow = self.source.as_ref().and_then(|src| {
            let (id, hp, origin) = src.emergency_start?;
            let e = s.entity(id)?;
            (s.dimension == src.dimension && s.tick.checked_sub(src.tick)? <= if recovery && src.food_drop!="rabbit" { critical::LIMIT } else { 100 }
                && Some(&e.uuid) == src.animal.as_ref() && e.alive
                && e.health.is_some_and(|now| now > 0. && now < hp)
                && e.pos.distance(origin) <= 7. && s.pos.distance(origin) <= 7.
                && prey(s, e, false)?.0 == src.food_drop).then_some(id)
        });
        if orders >= 3 && follow.is_none() { return None; }
        let (animal, drop) = emergency_prey(s, w, follow)?;
        let continued = recovery && follow.is_some() && drop!="rabbit";
        if continued {
            if !self.source.as_ref()?.critical.can_continue(animal, animal.pos.distance(s.pos)>2.8) {
                return None;
            }
        } else if orders >= 5 {return None;}
        if animal.pos.distance(s.pos) <= 2.8 {
            return Some((drop, ("combat.start_entity".into(), Json::obj()
                .with("uuid", animal.uuid.as_str()).with("continuous", false).with("allowAerial", false)
                .with("requestId", format!("{EMERGENCY_MEAL}{}", s.millis))
                .with("seconds", 2).with("mode", "legit").with("style", "sword"))));
        }
        if orders >= 4 && !continued { return None; }
        if drop=="rabbit" { return rabbit::leg(s,w,animal).map(|action|(drop,action)); }
        let goal = crate::path::Goal::Block(animal.pos.block());
        let path = crate::path::plan(&dry_context(w), s.feet(), &goal, 96);
        if !safe_route(s, w, &path) || path.moves.len() > 8 { return None; }
        for m in path.moves {
            if !matches!(m.kind, crate::path::MoveKind::Traverse | crate::path::MoveKind::Diagonal)
                || !quiet_shelf(s, w, m.to.bottom_center()) { return None; }
            let stand_off = if follow.is_some() { 1.5 } else { 2.4 };
            if m.to.bottom_center().distance(animal.pos) <= stand_off {
                return Some((drop, walk(m.to, 0.)));
            }
        }
        None
    }
}

impl Forage {
    // Dragon provisioning already obtains the furnace ingredients when it
    // sees raw chicken. Only rely on that follow-up in an opted-in campaign
    // with the time, fuel, tool life and room to make the missing station.
    fn can_cook_chicken(&self, s: &Snapshot) -> bool {
        if workshop::choose_fuel(s, "minecraft:chicken", 1).is_none() {
            return false;
        }
        // At low hunger a ready furnace recipe is sufficient. Waiting
        // for a stone pick first strands a wooden-pick start, and would
        // spend three of the eight blocks already reserved for the meal.
        if self.allow_kitchen && (11..=14).contains(&s.food) && s.health >= 14.
            && s.count("furnace") == 0 && s.count("crafting_table") > 0 && s.count("chicken") == 0
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.integrated && s.in_world && !s.creative && !s.dead
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            && s.inventory.iter().take(36).filter(|it| it.is_none()).count() >= 4
            && poultry::funded_furnace(s)
        {
            return true;
        }
        s.count("furnace") > 0 || (self.allow_kitchen
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.food >= 15 && s.health >= 14.
            && s.count("chicken") == 0 && s.count("crafting_table") > 0
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 4
            && s.inventory.iter().take(36).flatten().any(|i| {
                matches!(i.short(), "stone_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe")
                    && i.count > 0 && i.durability_left().is_some_and(|n| n >= 16)
            }))
    }

    fn next_chicken<'a>(&self, s: &'a Snapshot, w: &dyn BlockView) -> Option<&'a EntityInfo> {
        if !self.allow_kitchen { return None; }
        let e = batch_chicken(s,w)?;
        // Permit one approach and one engagement per observed raw count.
        // A fleeing bird or failed pickup must yield to furnace preparation.
        if let Some((tick,n,engaged)) = self.chicken_trip
            && n==s.count("chicken") && s.tick.checked_sub(tick).is_some_and(|age| age<1200)
            && (engaged || e.pos.distance(s.pos)>5.)
        { return None; }
        Some(e)
    }

    // A herd detour may take hundreds of ticks. Interrupt it only for a
    // live, close-range opportunity. Do not start another path search or
    // authorize a hit here. next() rechecks the food order and target.
    pub(crate) fn close_prey(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if self.allow_rabbit_sprint && s.tick >= self.rabbit_after && s.entities.iter()
            .filter(|e| e.short_kind()=="rabbit" && (25.0..=81.0).contains(&e.pos.distance_sqr(s.pos)))
            .take(3).any(|e| safe(w,e.pos.block()) && rabbit::sprint_lane(s,w,e))
        { return true; }
        if !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.gliding || s.using_item
            || s.creative || s.menu.is_some() || s.health <= 6. || !s.health.is_finite()
            || near_threat(s, s.pos) || !safe(w, s.feet())
            || !s.entities.iter().any(|e| e.alive && e.pos.distance_sqr(s.pos) <= 25.
                && matches!(e.short_kind(), "cow" | "sheep" | "pig" | "rabbit" | "chicken"))
        {
            return false;
        }
        self.field_chicken(s, w, false).is_some_and(|e| e.pos.distance_sqr(s.pos) <= 25.) || hunt_candidates(s, w, 0.0..=5.0, self.can_cook_chicken(s))
            .into_iter().take(8).any(|(e, _, _)|
                line_of_sight(w, s.eye(), e.eye()) && approach(s, w, e.pos))
    }

    pub(crate) fn hunt_available(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if s.health <= 6. {
            return self.emergency_meal(s, w).is_some();
        }
        if !s.health.is_finite() || near_threat(s, s.pos) {
            return false;
        }
        if self.allow_kitchen && self.angler.passing(s,w) { return true; }
        // A second drop can still be airborne when the food search resumes.
        // Recheck a recent local source before walking away, without spending
        // a pickup attempt until next() revalidates and dispatches the route.
        if self.source.as_ref().is_some_and(|src| src.animal.is_some()
            && src.dimension == s.dimension && s.tick.checked_sub(src.tick).is_some_and(|dt| dt <= 200))
            && s.in_world && !s.dead && !s.creative && !s.gliding && s.on_ground
            && !s.in_water && !s.in_lava && !s.on_fire && !s.using_item
            && !s.screen_open && s.menu.is_none() && self.pickup_target(s,w,true).is_some()
        {
            return true;
        }
        let kitchen = self.can_cook_chicken(s);
        if self.next_chicken(s,w).is_some() || hunt(s, w, kitchen, false).is_some() {
            return true;
        }
        if self.field_chicken(s, w, true).is_some() {
            if s.inventory.iter().take(36).filter(|slot| slot.is_none()).count() == 1 {
                self.cover_probe = Some(s.tick);
            }
            return true;
        }
        // A herd can enter the entity feed and disappear again during a
        // single outbound food survey. Only interrupt a diverging walk if
        // a full dry route exists. Probe without spending a detour leg.
        // next() must check live animals and the actual detour budget again.
        let Some((_, goal)) = self.pending_leg else { return false };
        let ahead = goal.bottom_center().sub(s.pos).horizontal();
        if self.survey_dimension != s.dimension || ahead.length() < 4. { return false; }
        // hunt() intentionally skips indirect pursuit inside five blocks.
        // Do not walk away from a known short dry bend while surveying.
        // Reserve the cooldown on failed probes. A successful hint must
        // still pass the live recheck in next() before any movement.
        if self.allow_kitchen && s.entities.iter().any(|e| {
            let delta = e.pos.sub(s.pos);
            (4.0..=25.0).contains(&delta.length_sqr()) && ahead.dot(delta) <= 0.
                && prey(s,e,kitchen).is_some()
        }) && self.round_cover(s,w,kitchen).is_some() {
            self.cover_probe = None;
            return true;
        }
        if self.herd_probe.is_some_and(|(at, delay)| s.tick >= at && s.tick - at < delay)
            || !s.entities.iter().any(|e| {
                let delta = e.pos.sub(s.pos);
                (32.0..=64.0).contains(&delta.length()) && ahead.dot(delta) <= 0.
                    && prey(s, e, kitchen).is_some()
            })
        {
            return false;
        }
        self.herd_probe = Some((s.tick, 60));
        let Some((_, step)) = herds::Detour::default().approach(s, w, kitchen) else {
            return false;
        };
        let (Some(x), Some(z)) = (step.i("x"), step.i("z")) else { return false };
        let toward = Vec3::new(x as f64 + 0.5, s.pos.y, z as f64 + 0.5).sub(s.pos);
        if ahead.dot(toward) > 0. {
            return false;
        }
        // At most one forced resurvey in the herd manager's 45-second window.
        self.herd_probe = Some((s.tick, 900));
        true
    }
}

#[cfg(test)]
pub(crate) fn hunt_available(s: &Snapshot, w: &dyn BlockView) -> bool {
    Forage::default().hunt_available(s, w)
}

fn berries(
    s: &Snapshot,
    w: &dyn BlockView,
    skip: Option<BlockPos>,
) -> Option<(BlockPos, BlockPos, &'static str)> {
    let feet = s.feet();
    let mut best = None;
    // Fixed local survey, only on a mission decision, never per render frame.
    for y in -2..=2 {
        // A wider sweep on level ground catches a patch between scouting stops.
        let radius = if y == 0 { 15 } else { 7 };
        for z in -radius..=radius {
            for x in -radius..=radius {
                let p = feet.offset(x, y, z);
                if feet.dist_sqr(p) > i64::from(radius * radius)
                    || Some(p) == skip
                    || p.y < w.min_y()
                    || p.y >= w.max_y()
                {
                    continue;
                }
                let Some(block) = w.block(p) else { continue };
                let (fruit, prop) = match block.id.as_str() {
                    "sweet_berry_bush" => ("sweet_berries", "age=3"),
                    "cave_vines" | "cave_vines_plant" => ("glow_berries", "berries=true"),
                    _ => continue,
                };
                if !w
                    .state_string(p)
                    .is_some_and(|state| state.split(['[', ',', ']']).any(|s| {
                        s.trim() == prop || (fruit == "sweet_berries" && s.trim() == "age=2")
                    }))
                    || !workshop::can_accept(s, &Item::new(fruit, 1))
                    || near_threat(s, p.center())
                    || !line_of_sight(w, s.eye(), p.center())
                {
                    continue;
                }
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    // Stop within picking reach, outside the planner's thorn penalty on long walks.
                    let gap = if feet.dist_sqr(p) > 49 { 2 } else { 1 };
                    let side = p.offset(dx * gap, 0, dz * gap);
                    let dist = feet.dist_sqr(side);
                    if best.is_none_or(|(_, _, _, old)| dist < old) && approach(s, w, side.bottom_center()) {
                        best = Some((p, side, fruit, dist));
                    }
                }
            }
        }
    }
    best.map(|(p, side, fruit, _)| (p, side, fruit))
}

// Only admit known dry treads to reversible, no-edit village walks.
// These supports never authorize cuts, placements or mining returns.
pub(crate) fn village_path(b: &crate::blocks::BlockInfo) -> bool {
    b.standable() && !b.falls && b.fluid == Fluid::None
        && (matches!(b.id.as_str(), "dirt_path" | "farmland") && (b.collision - 0.9375).abs() < 0.001
            || b.id.ends_with("_slab") && (b.collision - 0.5).abs() < 0.001)
}

pub(crate) fn survey_feet(s: &Snapshot, w: &dyn BlockView) -> BlockPos {
    let p = s.feet();
    let y = s.pos.y - p.y as f64;
    if s.on_ground && !s.in_water && !s.in_lava && y > 0.
        && w.block(p).is_some_and(|b|
            village_path(&b) && (y - f64::from(b.collision)).abs() < 0.001
                || crate::path::executor::on_lower_stair(s, w, &b))
    { p.up() } else { p }
}

fn can_survey(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>) -> bool {
    can_survey_from(s, w, exit, s.feet())
}

fn can_survey_from(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>, from: BlockPos) -> bool {
    s.in_world
        && !s.dead
        && s.pos.is_finite()
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && exit.is_none()
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        && safe(w, from)
}

fn roofed(w: &dyn BlockView, p: BlockPos) -> bool {
    rock_above(w, p, 2..=7)
}

fn rock_above(w: &dyn BlockView, p: BlockPos, mut heights: std::ops::RangeInclusive<i32>) -> bool {
    heights.any(|y| {
        w.block(p.offset(0, y, 0)).is_none_or(|b| {
            matches!(
                b.id.as_str(),
                "stone"
                    | "sandstone"
                    | "red_sandstone"
                    | "sand"
                    | "red_sand"
                    | "granite"
                    | "diorite"
                    | "andesite"
                    | "deepslate"
                    | "tuff"
                    | "dirt"
                    | "grass_block"
                    | "podzol"
            )
        })
    })
}

impl Forage {
    fn record_survey(&mut self, s: &Snapshot) {
        let origin = s.feet();
        if self.survey_dimension != s.dimension {
            self.survey_dimension.clone_from(&s.dimension);
            self.surveys.clear();
            self.empty_surface.clear();
            self.herd_probe = None;
            self.desert = desert::Survey::default();
            self.pending_leg = None;
            self.stalled.clear();
            self.last_choice = None;
            self.bearing = None;
        }
        if self.surveys.back().is_none_or(|p| p.dist_sqr(origin) > 4) {
            self.surveys.push_back(origin);
            if self.surveys.len() > 64 {
                self.surveys.pop_front();
            }
        }
    }

    // A 24-block revisit penalty misses parallel tracks across the same
    // valley. Track only recent misses for the active search. The furthest
    // projection onto each compass axis approximates the surveyed boundary
    // without probing unobserved blocks. From inside a loop prefer legs
    // that reduce the distance to an edge, even before they cross it.
    fn empty_boundary(s: &Snapshot, misses: &std::collections::VecDeque<(u64, BlockPos)>)
        -> Option<Boundary> {
        if misses.len() < 6 || misses.back()?.0 != s.tick {
            return None;
        }
        let origin = s.feet().bottom_center();
        Some(std::array::from_fn(|i| {
            let angle = i as f64 * std::f64::consts::TAU / 16.;
            let axis = Vec3::new(angle.cos(), 0., angle.sin());
            let extent = misses.iter()
                .map(|(_, p)| axis.dot(p.bottom_center().sub(origin)))
                .fold(0., f64::max);
            (axis, extent)
        }))
    }

    fn spent_pasture(&self, s: &Snapshot, pos: Vec3) -> bool {
        if self.empty_ground.len() < 6 { return false; }
        let mut first = None;
        for &(t, p) in self.empty_ground.iter().rev() {
            if s.tick.checked_sub(t).is_none_or(|dt| dt>=1200)
                || p.bottom_center().distance_sqr(pos)>18.*18. { continue; }
            let anchor = *first.get_or_insert(p);
            if anchor.dist_sqr(p)>=64 { return true; }
        }
        false
    }

    fn missed_food(&mut self, s: &Snapshot) {
        let at = s.feet();
        self.empty_ground.retain(|&(tick, _)| s.tick >= tick && s.tick - tick < 2400);
        if let Some((tick, p)) = self.empty_ground.back_mut()
            && p.bottom_center().sub(at.bottom_center()).horizontal_length() < 5.
        {
            *tick = s.tick;
            return;
        }
        // Keep a short walk's misses for the same number of legs as
        // the survey history. A 16-leg window forgets the first lane
        // before a winding return through the same basin. Still expire at
        // two minutes, or immediately on food, death or world departure.
        if self.empty_ground.len() >= 64 { self.empty_ground.pop_front(); }
        self.empty_ground.push_back((s.tick, at));
    }

    // The radial samples can all miss a winding bank or a short staircase.
    // Search from known footing, then verify the route the navigator will plan.
    fn local_leg(&self, s: &Snapshot, w: &dyn BlockView, span: f64, climbing: bool) -> Option<BlockPos> {
        use std::collections::{HashSet, VecDeque};
        let start = survey_feet(s,w);
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let mut queue = VecDeque::from([(start, start)]);
        let mut seen = HashSet::from([start]);
        let mut moves = Vec::new();
        let mut choices = Vec::new();
        while let Some((p, first)) = queue.pop_front() {
            if seen.len() >= 192 {
                break;
            }
            ctx.neighbours(p, &mut moves);
            for m in &moves {
                let q = m.to;
                let delta = q.bottom_center().sub(start.bottom_center());
                let distance = delta.horizontal_length();
                if distance > span.min(9.)
                    || (climbing && q.y < start.y)
                    || !seen.insert(q)
                    || !safe(w, q)
                    || near_threat(s, q.center())
                {
                    continue;
                }
                let exit = if p == start { q } else { first };
                queue.push_back((q, exit));
                if self.avoided(q)
                    || self.surveys.iter().any(|v| *v == q || (!climbing && v.dist_sqr(q) <= 4))
                    || w.block(q.down()).is_none_or(|b| b.id.ends_with("_leaves"))
                {
                    continue;
                }
                if climbing {
                    if q.y > start.y {
                        choices.push((distance - 12. * delta.y, q, exit));
                    }
                } else if distance >= 3. && !roofed(w, q) {
                    let forward = self.bearing.map_or(0., |dir| dir.dot(delta));
                    choices.push((-distance - 0.5 * forward, q, exit));
                }
            }
        }
        choices.sort_by(|a, b| a.0.total_cmp(&b.0));
        // A* can take an unsafe shortcut to several adjacent endpoints
        // even when the dry flood found a longer route around it. Verify
        // different initial exits first, then reuse an exit if necessary.
        let mut exits = HashSet::new();
        let (distinct, rest): (Vec<_>, Vec<_>) =
            choices.into_iter().partition(|&(_, _, exit)| exits.insert(exit));
        distinct.into_iter().chain(rest).take(3).map(|(_, q, _)| q).find(|&q| {
            safe_route(s, w, &crate::path::plan(&ctx, start, &crate::path::Goal::Block(q), 192))
        })
    }

    /// Keep moving out of a depleted patch even when nearby hills repeatedly
    /// invalidate the preferred bearing. Only record actual survey positions.
    pub(crate) fn frontier(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        heading: u32,
        span: f64,
        exit: Option<BlockPos>,
    ) -> Option<BlockPos> {
        self.scored_frontier(s, w, heading, span, exit, None)
    }

    // A terrain survey can rank the same verified legs by coverage instead
    // of seeking greenery or leaving a desert in search of food and timber.
    pub(crate) fn scored_frontier(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        heading: u32,
        span: f64,
        exit: Option<BlockPos>,
        coverage: Option<CoveragePenalty<'_>>,
    ) -> Option<BlockPos> {
        self.view_frontier(s,w,heading,span,exit,coverage.map(|score| (score,None)))
    }

    // Keep the visibility preference separate from the route history.
    // The caller sees only the same read-limited view as the pathfinder.
    pub(crate) fn view_frontier(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        heading: u32,
        span: f64,
        exit: Option<BlockPos>,
        ranking: Option<(CoveragePenalty<'_>, Option<ViewPenalty>)>,
    ) -> Option<BlockPos> {
        let coverage = ranking.map(|(score,_)|score);
        let origin = survey_feet(s,w);
        if !can_survey_from(s, w, exit, origin) {
            return None;
        }
        // A mob chase or resupply can end far from the last mining
        // waypoint. Do not count that displacement as a survey leg.
        let resume = if coverage.is_some() && origin.y >= 48 {
            self.resume_expedition(s)
        } else {
            self.expedition_tick = None;
            None
        };
        self.record_survey(s);
        self.observe_leg(s);
        let mut view = frontier::View::new(w);
        // A high cave ceiling can look like open sky at the sampled endpoint.
        // Leave excavation to the campaign and only offer rising dry walks here.
        if origin.y < 48 || roofed(&view, origin) {
            let q = self.local_leg(s, &view, span, true)?;
            return self.issue_leg(origin, q);
        }
        view.reserve_local();
        let w = &view;
        let desert = w
            .block(origin.down())
            .is_some_and(|b| sand(&b.id) || matches!(b.id.as_str(), "sandstone" | "red_sandstone"));
        let food_search = coverage.is_none() && self.food_miss == Some(s.tick);
        let wounded = food_search && s.health <= 6.;
        let hungry = food_search && self.allow_kitchen && s.food <= 14;
        if wounded || hungry {
            // Even a visible herd can be unusable from a cliff or across
            // a stream. Count the actual failed observation, not a dispatch.
            self.missed_food(s);
        }
        // A grass patch in an already swept basin is weak evidence. Record
        // the failed local hunt before picking landmarks so that a repeated
        // grass or foliage bearing cannot bypass the missed-ground history.
        let dune_edge = if desert && (wounded || hungry) {
            Self::empty_boundary(s, &self.empty_ground)
        } else { None };
        let fresh_land = |p: BlockPos| dune_edge.as_ref().is_none_or(|edges|
            survey_gain(edges, p.bottom_center().sub(origin.bottom_center())) > 1.);
        if desert && coverage.is_none()
            && let Some(q) = self.desert.leg(s, w, span, &self.surveys, dune_edge.as_ref())
            && !self.avoided(q)
        {
            self.bearing = Some(q.bottom_center().sub(origin.bottom_center()).horizontal().normalize());
            return self.issue_leg(origin, q);
        }
        // Empty, snow-covered ridges can keep a hungry explorer climbing
        // toward goats (no meat in 26.3). Prefer accessible pasture below
        // when no food-bearing animal already guides the survey.
        let snowy = coverage.is_none() && s.food <= 14 && origin.y >= 96
            && [origin, origin.down()].into_iter().any(|p| {
                w.block(p).is_some_and(|b| matches!(b.id.as_str(), "snow" | "snow_block"))
            });
        // Visible desert landmarks and reachable trees have already had
        // priority. On prolonged empty wood searches do not chase rabbits
        // back across a parallel track of dunes. No extra terrain probes.
        let wood_edge = if desert && coverage.is_none() && !food_search {
            Self::empty_boundary(s, &self.timber.empty_dunes)
        } else { None };
        // Livestock can guide an initial search, but after several failed
        // survey legs do not follow a herd back across an empty valley.
        // Dedicated food, timber and water searches retain their own scores.
        let surface_edge = if !food_search && coverage.is_none() && wood_edge.is_none() {
            self.missed_surface(s);
            Self::empty_boundary(s, &self.empty_surface)
        } else { None };
        // Remote herds supply a survey bearing only. A fresh hunt decision
        // still checks the actual target and its route.
        let can_cook = self.can_cook_chicken(s);
        let mut herd = s
            .entities
            .iter()
            .filter(|e| {
                wood_edge.is_none() && surface_edge.is_none() && prey(s, e, can_cook).is_some()
                    // Don't keep steering back to stock that already
                    // failed its close-range safety checks. The live local
                    // decision always runs first and can still take a meal.
                    && (!wounded || self.allow_kitchen && s.health > 4.
                        && matches!(e.short_kind(), "cow" | "pig" | "sheep")
                        && !self.empty_ground.iter().any(|&(tick, p)|
                            s.tick - tick < 1200 && p.bottom_center().distance(e.pos) <= 8.))
                    // After several failed approaches, a visible herd on an
                    // inaccessible bank is a poor bearing. This only filters
                    // distant hints. A reachable local hunt always runs first.
                    && !(hungry && !wounded && self.spent_pasture(s, e.pos))
                    // A rabbit beyond hunting range can lead us in circles
                    // across an entire dune while the wood goal is pending.
                    && !(desert && e.short_kind() == "rabbit" && e.pos.distance_sqr(s.pos) > 32. * 32.)
                    && e.pos.distance_sqr(s.pos) <= 80. * 80.
                    && (e.pos.y - s.pos.y).abs() < 15.
                    && !near_threat(s, e.pos)
                    && !s.players.iter().any(|(id, _)| same_id(id, &e.uuid))
            })
            .collect::<Vec<_>>();
        herd.sort_by_key(|e| e.pos.block().dist_sqr(origin));
        let herd = herd.into_iter().take(4)
            .find(|e| line_of_sight(w, s.eye(), e.eye()))
            .map(|e| e.pos);
        let remembered = if self.allow_kitchen && food_search && herd.is_none() {
            self.herd.recall(s).filter(|&p| !hungry || !self.spent_pasture(s, p))
        } else { None };
        let herd = herd.or(remembered);
        let boundary = if herd.is_none() && !desert && food_search {
            if !wounded && !hungry { self.missed_food(s); }
            Self::empty_boundary(s, &self.empty_ground)
        } else {
            dune_edge.or(wood_edge).or(surface_edge)
        };
        // Interrupted legs keep their bearing while still making progress.
        let direction = remembered.map(|at| at.sub(s.pos).horizontal().normalize()).or(resume).or(self.bearing);
        let heading_angle = if let Some(d) = direction {
            d.z.atan2(d.x)
        } else if self.last_choice.is_some() {
            heading as f64 * 2.3999632297
        } else {
            heading as f64 * 0.095
        };
        // A frozen ocean has excellent walking scores but no logs or
        // forage. Look past the next leg for a visible forest or pasture.
        // Keep real livestock, coverage surveys and ice peaks independent.
        // A low iceberg can lift the survey above sea level for several
        // legs. Count snow only with ice directly under that cap.
        let ice = |p| w.block(p).is_some_and(|b| matches!(b.id.as_str(), "ice" | "packed_ice" | "blue_ice"));
        let crossing = coverage.is_none() && herd.is_none() && (60..=76).contains(&origin.y)
            && (ice(origin.down()) || (w.block(origin.down()).is_some_and(|b| b.id == "snow_block")
                && ice(origin.down().down())));
        let mut shore_legs = Vec::new();
        let mut candidates = Vec::new();
        for i in 0..16 {
            let angle = heading_angle + i as f64 * std::f64::consts::TAU / 16.;
            // Trees and grass beyond the next leg give a direction out of
            // desert. The actual waypoint must still pass the path checks.
            let green_ahead = (desert || crossing) && coverage.is_none()
                && [22., 30., 46.].into_iter().take(if crossing { 3 } else { 2 }).any(|r| {
                    let q = origin.offset((angle.cos() * r).round() as i32, 0, (angle.sin() * r).round() as i32);
                    // A spruce crown may be the only visible part above
                    // the bank. Stay within the shared frontier read limit.
                    let top = if crossing { 10 } else { 5 };
                    (-4..=top).any(|dy| {
                        let p = q.offset(0, dy, 0);
                        w.block(p).is_some_and(|b| {
                            if matches!(b.id.as_str(), "grass_block" | "podzol") {
                                // Sight to the center of a distant floor block
                                // intersects its neighbors before the target.
                                fresh_land(p) && safe(w, p.up()) && line_of_sight(w, s.eye(), p.up().center())
                            } else {
                                (b.id == "melon" || (b.id.ends_with("_log") || b.id.ends_with("_leaves")) && fresh_land(p))
                                    && crate::clear_area::visible_target(w, s.eye(), p)
                            }
                        })
                    })
                });
            for r in [span.min(16.), span.min(9.), span.min(5.)] {
                let dx = (angle.cos() * r).round() as i32;
                let dz = (angle.sin() * r).round() as i32;
                for dy in [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6, 7, -7] {
                    let p = origin.offset(dx, dy, dz);
                    if !safe(w, p) || near_threat(s, p.center()) || self.avoided(p) {
                        continue;
                    }
                    let Some(floor) = w.block(p.down()) else {
                        continue;
                    };
                    // Stay on natural land. A roof of solid rock distinguishes
                    // a cave from spruce branches in the observed taiga.
                    if floor.id.ends_with("_leaves") || roofed(w, p) {
                        continue;
                    }
                    let d = p.bottom_center();
                    let mut cost = 0.;
                    for previous in &self.surveys {
                        let distance = previous.bottom_center().sub(d).horizontal_length();
                        cost += (24. - distance).max(0.).powi(2);
                    }
                    // A deliberate return to a recent pasture may retrace the
                    // escape path. Keep the normal dry-route and threat tests.
                    if remembered.is_some() { cost *= 0.05; }
                    if desert {
                        // Prefer traversing a contour to repeated jumps up
                        // steep ridges, particularly on a depleted food bar.
                        cost += f64::from(dy.max(0)) * if s.food <= 14 { 13. } else { 6. };
                    }
                    // The short ceiling probe accepts tall caves. A food
                    // scout should prefer an open contour to another long
                    // descent and climb. Keep this a fallback if boxed in.
                    if food_search && s.food <= 14 && dy < 0
                        && matches!(floor.id.as_str(), "stone" | "andesite" | "granite"
                            | "diorite" | "deepslate" | "tuff" | "dripstone_block")
                        && rock_above(w, p, 8..=22)
                    {
                        cost += 180. + 12. * f64::from(-dy);
                    }
                    if snowy && herd.is_none() {
                        cost += f64::from(dy) * 14.;
                        if matches!(floor.id.as_str(), "grass_block" | "podzol") {
                            cost -= 100.;
                        }
                    }
                    let shore = crossing && (green_ahead
                        || matches!(floor.id.as_str(), "grass_block" | "podzol"));
                    if let Some(animal) = herd {
                        cost += 14. * (d.distance(animal) - s.pos.distance(animal));
                    } else if !shore && let Some(edges) = &boundary {
                        let step = d.sub(origin.bottom_center());
                        let gain = survey_gain(edges, step);
                        cost -= 10. * gain;
                        // Repeated uphill detours cost hunger. When leaving
                        // an empty highland, prefer a dry descent if available.
                        if surface_edge.is_none() && origin.y >= 96 && !snowy { cost += 9. * step.y; }
                    }
                    let coverage_cost = coverage.map(|penalty| penalty(origin,p,&self.surveys));
                    if !shore && let Some(dir) = direction {
                        let forward = dir.dot(d.sub(origin.bottom_center()));
                        // A recovered direction can discourage reversal, but
                        // must not buy back the penalty for an already surveyed
                        // lane or a poor water-search contour.
                        cost -= if resume.is_none() {
                            3. * forward
                        } else if forward < 0. {
                            7. * forward
                        } else if coverage_cost == Some(0.) {
                            2. * forward
                        } else { 0. };
                    }
                    if let Some(penalty) = coverage_cost {
                        cost += penalty;
                        if let Some((_, Some(view_cost))) = ranking {
                            cost += view_cost(w,origin,p);
                        }
                    } else if shore {
                        // A visible landmark beats a blind 16-block outward
                        // gain (10 per block) plus heading (3 per block).
                        // Recent visits and route risks still count in full.
                        cost -= 220.;
                    } else if matches!(floor.id.as_str(), "grass_block" | "podzol") && fresh_land(p) {
                        cost -= if desert { 155. } else { 28. };
                    } else if green_ahead {
                        cost -= 115.;
                    }
                    if !candidates.iter().any(|&(_, q)| q == p) {
                        if shore { shore_legs.push(p); }
                        candidates.push((cost, p));
                    }
                    break;
                }
            }
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut ctx = dry_context(w);
        if desert || s.food <= 14 {
            ctx.allow_sprint = false;
        }
        let p = frontier::choose(s, w, &ctx, &candidates).or_else(|| {
            view.use_reserve();
            self.local_leg(s, &view, span, false)
        })?;
        // The verified new route, not a stale heading, guides later legs.
        if resume.is_some() || surface_edge.is_some() || dune_edge.is_some() || shore_legs.contains(&p) { self.bearing = None; }
        self.bearing.get_or_insert_with(|| {
            p.bottom_center().sub(origin.bottom_center()).horizontal().normalize()
        });
        self.issue_leg(origin, p)
    }

    fn remember(&mut self, s: &Snapshot, at: Vec3, animal: Option<String>, food_drop: &'static str) {
        self.source = Some(Source {
            dimension: s.dimension.clone(),
            tick: s.tick,
            at,
            animal,
            emergency_start: None,
            critical: Default::default(),
            food_drop,
            // A packed kitchen normally cooks immediately. Only the
            // explicitly funded second bird owns a pending pickup.
            chicken_before: (self.allow_kitchen && food_drop == "chicken"
                && (s.count("furnace") == 0 || self.chicken_trip == Some((s.tick,1,true))))
                .then(|| s.count("chicken")),
            pickup_since: None,
            attempts: 0,
            uses: 0,
            old_drops: s
                .entities
                .iter()
                .filter(|e| e.short_kind() == "item")
                .map(|e| e.id)
                .collect(),
        });
    }

    /// Track only the selected animal while combat owns the controls. The
    /// death animation may end before the mission polls for another action.
    pub fn observe(&mut self, s: &Snapshot) {
        if !s.in_world || s.dead || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld") {
            self.empty_ground.clear();
            self.empty_surface.clear();
            self.food_miss = None;
        }
        self.herd.observe(s, self.allow_kitchen);
        self.banks.refresh(s);
        let Some(source) = self.source.as_mut() else {
            return;
        };
        if !s.in_world
            || s.dead
            || s.dimension != source.dimension
            || s.tick < source.tick
            || s.tick - source.tick > 500
        {
            self.source = None;
            return;
        }
        let Some(id) = &source.animal else { return };
        if let Some(e) = s.entities.iter().find(|e| e.uuid == *id) {
            if !e.pos.is_finite()
                || e.is_player
                || e.tamed
                || e.custom_named
                || e.hostile
                || !matches!(e.short_kind(), "cow" | "sheep" | "pig" | "rabbit" | "chicken")
            {
                self.source = None;
                return;
            }
            source.at = e.pos;
            if source.emergency_start.is_some_and(|(initial, _, _)| initial != e.id) {
                source.emergency_start = None;
            }
        } else {
            // Keep the pickup baseline but never reconnect an attack to a
            // disappeared entity, even if a numeric ID is reused.
            source.emergency_start = None;
        }
    }

    // With raw chicken already carried, the mission can start crafting on
    // the very tick combat ends. Let the last drop arrive before starting a
    // new mission, even when no further prey would trigger another forage.
    pub(crate) fn kitchen_pickup(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        let source = self.source.as_mut()?;
        let before = source.chicken_before?;
        // Keep the fresh-drop baseline through this single local hunt.
        // A feather pickup cannot satisfy the missing raw chicken.
        let local_meal = before == 0 && self.chicken_trip == Some((source.tick, 0, true))
            && s.health >= 10. && s.food >= 9 && s.tick.checked_sub(source.tick).is_some_and(|t| t <= 120)
            && quiet_shelf(s, w, source.at);
        if !self.allow_kitchen || !s.integrated || s.creative || s.dead || !s.in_world
            || s.dimension != source.dimension || !local_meal && (s.food < 15 || s.health < 14.)
            || s.in_water || s.in_lava || s.on_fire || s.hurt_time > 0 || s.damage_taken > 0.
            || s.vehicle.is_some() || s.gliding || s.using_item || s.menu.is_some() || s.screen_open
            || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id,&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            || near_threat(s, s.pos)
            || s.entities.iter().any(|e| Some(&e.uuid) == source.animal.as_ref()
                && e.alive && e.health != Some(0.))
        {
            self.source = None;
            return None;
        }
        let raw = s.count("chicken");
        if raw != before || !workshop::can_accept(s, &Item::new("chicken",1)) {
            // Emit the actual stack on the pickup tick. An external poll
            // may first see it after the next mission has loaded the furnace.
            let receipt = (before == 1 && raw == 2 && s.count("furnace") > 0)
                .then(|| ("game.get_state".into(), Json::obj().with("chickenLoad",raw)
                    .with("before",before).with("tick",s.tick)
                    .with("animal",source.animal.as_deref().unwrap_or_default())));
            self.source = None;
            return receipt;
        }
        let since = *source.pickup_since.get_or_insert(s.tick);
        if s.tick.saturating_sub(since) >= 40 {
            self.source = None;
            return None;
        }
        if s.on_ground && safe(w, s.feet()) && let Some(order) = self.collect(s,w) {
            return Some(order);
        }
        // Death, drop spawn and pickup receipts can arrive separately.
        // Do not path to an inferred position or count a feather as food.
        Some(("game.get_state".into(), Json::obj()))
    }

    fn collect(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        let target = self.pickup_target(s,w,false)?;
        self.source.as_mut()?.attempts += 1;
        Some(walk(target, 0.))
    }

    fn pickup_target(&self, s: &Snapshot, w: &dyn BlockView, food_only: bool) -> Option<BlockPos> {
        let source = self.source.as_ref()?;
        if s.entities
            .iter()
            .any(|e| e.alive && Some(&e.uuid) == source.animal.as_ref()
                && !(source.chicken_before.is_some() && e.health == Some(0.)))
        {
            return None;
        }
        if source.attempts >= 2 || !workshop::can_accept(s, &Item::new(source.food_drop, 1)) {
            return None;
        }
        // The client doesn't expose item stack IDs here. Only collect newly
        // observed drops around a recent source. Never sweep unrelated loot.
        let expected = match source.food_drop {
            "beef" => "Raw Beef",
            "mutton" => "Raw Mutton",
            "porkchop" => "Raw Porkchop",
            "rabbit" => "Raw Rabbit",
            "chicken" => "Raw Chicken",
            _ => "",
        };
        let mut items: Vec<_> = s
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.short_kind() == "item"
                    && !e.is_player && !e.custom_named
                    && !source.old_drops.contains(&e.id)
                    && e.pos.distance_sqr(source.at) <= 9.
                    && (0.8..=324.).contains(&e.pos.distance_sqr(s.pos))
                    && !near_threat(s, e.pos)
                    && !s
                        .entities
                        .iter()
                        .any(|other| other.is_player && other.pos.distance_sqr(e.pos) < 16.)
            })
            // The display label is a ranking hint only. Never use it as
            // an inventory receipt or expand the local provenance checks.
            .filter_map(|e| {
                let meal = !expected.is_empty()
                    && e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(expected));
                (!food_only || meal).then_some((!meal, e.pos.distance_sqr(source.at), e))
            }).collect();
        items.sort_by(|a,b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        // A closer piece of leather or wool can be over a gap. Test only
        // a small number of alternatives and keep the original two-walk cap.
        for (_,_,item) in items.into_iter().take(3) {
            if s.health <= 6. && source.food_drop == "rabbit" {
                if rabbit::pickup(s,w,item) { return Some(item.pos.block()); }
                continue;
            }
            if s.health <= 4. && source.animal.is_some()
                && (!critical::eligible(s) || !critical::safe_shelf(s,w,item.pos.block().bottom_center()))
            { continue; }
            if let Some(target) = Self::drop_stance(s,w,item,source.animal.is_some()) {
                return Some(target);
            }
        }
        None
    }

    fn drop_stance(s: &Snapshot, w: &dyn BlockView, item: &EntityInfo, animal: bool) -> Option<BlockPos> {
        let p = item.pos.block();
        if s.health <= 6. && animal
            && (!quiet_shelf(s, w, p.bottom_center()) || !line_of_sight(w, s.eye(), item.pos))
        { return None; }
        let target = if line_of_sight(w, s.eye(), item.pos) && approach(s, w, p.bottom_center()) {
            p
        } else if w.block(p).is_some_and(|b| b.id == "sweet_berry_bush") {
            [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .map(|(x, z)| p.offset(x, 0, z))
                .filter(|q| approach(s, w, q.bottom_center()))
                .min_by_key(|q| q.dist_sqr(s.feet()))?
        } else if safe(w, p) {
            // The animal may have run behind a trunk or a step before
            // dropping its food. Never dig, jump a gap or enter water.
            let ctx = dry_context(w);
            let path = crate::path::plan(&ctx, s.feet(), &crate::path::Goal::Block(p), 240);
            if !safe_route(s, w, &path) {
                return None;
            }
            p
        } else {
            return None;
        };
        if target == s.feet() {
            return None;
        }
        Some(target)
    }

    /// First daylight stop for wool and mutton. Reuse ordinary prey and
    /// pickup guards, with no scouting legs or repeated targets.
    pub(crate) fn first_bed(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        if !self.prefer_wool || !self.allow_kitchen || !s.integrated || !s.in_world || s.dead || s.creative
            || !matches!(s.dimension.as_str(),"overworld" | "minecraft:overworld")
            || s.can_sleep_now != Some(false) || !s.day_time.is_some_and(|t|t < 12000)
            || !s.on_ground || s.health < 18. || s.food < 18 || s.damage_taken > 0. || s.hurt_time != 0
            || s.screen_open || s.menu.is_some() || s.using_item || s.on_fire || s.in_water || s.in_lava
            || s.vehicle.is_some() || s.gliding || s.count("shears")>0 || s.count("crafting_table")==0
            || !s.inventory.iter().take(36).flatten().any(|i|inventory::attack_damage(i.short())>=5.)
            || s.inventory.iter().take(36).filter(|i|i.is_none()).count()<5
            || s.players.iter().any(|(id,_)|id.is_empty() || !same_id(id,&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player" ||
                e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos)<256.)
            || !safe(w,s.feet()) { return None; }
        if self.source.as_ref().is_some_and(|src| src.animal.as_ref().is_some_and(|id|self.fleece_tried.contains(id))
            && s.tick.saturating_sub(src.tick)<160) && let Some(action)=self.collect(s,w) {
            return Some(action);
        }
        if self.fleece_tried.len()>=4 || s.inventory.iter().take(36).flatten().any(|i|
            i.short().ends_with("_bed") || i.short().ends_with("_wool") && i.count>=3) {return None;}
        let (e,_,drop)=hunt_candidates(s,w,0.0..=4.,false).into_iter().find(|(e,_,_)|
            e.short_kind()=="sheep" && !self.fleece_tried.contains(&e.uuid)
                && e.pos.block().y==s.feet().y && line_of_sight(w,s.eye(),e.eye()) && approach(s,w,e.pos))?;
        self.fleece_tried.push(e.uuid.clone());
        self.remember(s,e.pos,Some(e.uuid.clone()),drop);
        Some(("combat.start_entity".into(),Json::obj().with("uuid",e.uuid.as_str())
            .with("continuous",false).with("allowAerial",false).with("seconds",5)
            .with("mode","legit").with("style","sword")))
    }

    // A short bend around a tree can cost less than switching herds.
    // Never return a combat order from a projected stance. On arrival,
    // next() must confirm the live animal, sightline and pursuit again.
    fn round_cover(&mut self, s: &Snapshot, world: &dyn BlockView, kitchen: bool) -> Option<Action> {
        if !self.allow_kitchen || !s.integrated || s.food < 12 || s.health < 14.
            || !s.on_ground || s.in_water || s.vehicle.is_some() || s.hurt_time > 0 || s.damage_taken > 0.
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || self.cover_probe.is_some_and(|t| s.tick.checked_sub(t).is_some_and(|age| age < 200))
            || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id, &s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
        { return None; }
        let w = &frontier::View::new(world);
        let animals = hunt_candidates(s, w, 2.0..=8.0, kitchen);
        let animal = animals.first()?.0;
        self.cover_probe = Some(s.tick);
        let target = crate::path::Goal::Block(animal.pos.block());
        let path = crate::path::plan(&dry_context(w), s.feet(), &target, 96);
        if path.moves.len() > 10 || !safe_route(s, w, &path) { return None; }
        let eye = s.eye().sub(s.pos);
        for step in path.moves.iter().take(5) {
            let p = step.to.bottom_center();
            if !(1.5..=4.5).contains(&p.distance(animal.pos))
                || !line_of_sight(w, p.add(eye), animal.eye()) || !approach_from(s, w, p, animal.pos)
            { continue; }
            return Some(herd_walk(step.to, 0.));
        }
        None
    }

    pub fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<(String, Json)> {
        self.food_miss = None;
        if !s.in_world || s.dead || s.creative || !s.pos.is_finite() || s.health <= 0. {
            self.source = None;
            return None;
        }
        self.observe(s);
        if !s.health.is_finite()
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || s.gliding
            || s.in_lava
            || s.eye_in_water
            || s.on_fire
            || s.fall_distance > 1.
            || near_threat(s, s.pos)
        {
            return None;
        }
        let edible = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|it| it.count > 0 && it.short() != "chicken")
            .filter_map(|it| inventory::food_value(&it.id).map(|(n, _)| n))
            .max()
            .unwrap_or(0);
        if edible > 0 { self.empty_ground.clear(); }
        else if self.allow_kitchen && let Some(wait)=self.angler.wait(s,w) {return Some(wait);}
        if s.food < 18 && edible > 0 && (s.health <= 6. || s.food <= 6 || edible >= 4) {
            return Some(("player.eat".into(), Json::obj()));
        }
        if let Some(action) = self.collect(s, w) {
            return Some(action);
        }
        if let Some(animal) = self.next_chicken(s,w) {
            self.chicken_trip = Some((s.tick,s.count("chicken"),animal.pos.distance(s.pos)<=5.));
            let seconds = if s.count("furnace") > 0 { 3 } else { 6 };
            return Some(self.hunt_order(s,animal,"chicken",seconds));
        }
        if s.on_ground
            && safe(w, s.feet())
            && let Some(action) = cook(s)
        {
            return Some(action);
        }
        if s.food < 18 && edible > 0 {
            return Some(("player.eat".into(), Json::obj()));
        }
        if !safe(w, s.feet()) {
            return None;
        }
        let skip = self
            .source
            .as_ref()
            .filter(|r| r.animal.is_none() && r.uses >= 3)
            .map(|r| r.at.block());
        if let Some((p, side, fruit)) = berries(s, w, skip)
            && (s.health > 6. || interact::reachable(s, p) && s.feet().dist_sqr(p) <= 4)
        {
            if !interact::reachable(s, p) || s.feet().dist_sqr(p) > 4 {
                if s.health < 6. || side == s.feet() {
                    return None;
                }
                let path = crate::path::plan(&dry_context(w), s.feet(), &crate::path::Goal::Block(side), 240);
                return safe_route(s, w, &path).then(|| walk(side, 0.));
            }
            // First call may only turn the camera. Retry against the same
            // still-ripe plant, preserving the original drop baseline.
            if self
                .source
                .as_ref()
                .is_none_or(|r| r.animal.is_some() || r.at.block() != p)
            {
                self.remember(s, p.center(), None, fruit);
            }
            if let Some(source) = self.source.as_mut() {
                source.uses += 1;
            }
            return Some(("world.use_block".into(), coords(p)));
        }
        if s.health <= 6. {
            let Some((drop, action)) = self.emergency_meal(s, w) else {
                if edible == 0 && s.food <= 14 {
                    self.food_miss = Some(s.tick);
                }
                return None;
            };
            if let Some(uuid) = action.1.s("uuid") {
                let animal = s.entities.iter().find(|e| e.uuid == uuid)?;
                let same = self.source.as_ref().is_some_and(|src| src.animal.as_deref() == Some(uuid)
                    && src.emergency_start.is_some_and(|(id, _, _)| id == animal.id)
                    && s.tick.saturating_sub(src.tick) <= if critical::eligible(s) && drop!="rabbit" { critical::LIMIT } else { 100 });
                if !same {
                    self.remember(s, animal.pos, Some(animal.uuid.clone()), drop);
                    if let Some(src) = self.source.as_mut() {
                        src.emergency_start = animal.health.map(|hp| (animal.id, hp, s.pos));
                    }
                }
                if critical::eligible(s) && drop!="rabbit" && let Some(src)=self.source.as_mut() {
                    src.critical.note(animal,false);
                    if let Some((_,previous,_))=src.emergency_start.as_mut() {
                        *previous=animal.health?;
                    }
                }
            } else if critical::eligible(s) && drop!="rabbit"
                && let Some(src)=self.source.as_mut()
                && let Some((id,hp,_))=src.emergency_start && let Some(animal)=s.entity(id)
                && animal.health.is_some_and(|now|now<hp)
            {
                src.critical.note(animal,true);
            }
            if self.emergency_orders.len() == 5 { self.emergency_orders.pop_front(); }
            self.emergency_orders.push_back(s.tick);
            return Some(action);
        }
        let can_cook = self.can_cook_chicken(s);
        let choice = hunt(s, w, can_cook, self.prefer_wool);
        if !can_cook && choice.is_none_or(|(animal, _)| animal.pos.distance_sqr(s.pos) > 100.)
            && let Some(bird) = self.field_chicken(s, w, false)
        {
            self.chicken_trip = Some((s.tick, 0, bird.pos.distance_sqr(s.pos) <= 25.));
            return Some(self.hunt_order(s, bird, "chicken", 3));
        }
        if choice.is_none_or(|(animal, _)| animal.pos.distance_sqr(s.pos) > 100.)
            && let Some(step) = self.round_cover(s, w, can_cook)
        {
            return Some(step);
        }
        let Some((animal, drop)) = choice else {
            if self.allow_kitchen && edible==0 && let Some(action)=self.angler.next(s,w) { return Some(action); }
            let detour = self.herd.approach(s, w, can_cook);
            if detour.is_none() && edible == 0 {
                self.food_miss = Some(s.tick);
            }
            return detour;
        };
        if drop=="rabbit" && self.allow_rabbit_sprint && s.tick>=self.rabbit_after
            && animal.pos.distance_sqr(s.pos)>25. && rabbit::sprint_lane(s,w,animal)
        {
            self.rabbit_after=s.tick.saturating_add(120);
            self.remember(s,animal.pos,Some(animal.uuid.clone()),drop);
            return Some(("combat.start_entity".into(),Json::obj()
                .with("uuid",animal.uuid.as_str()).with("continuous",false).with("allowAerial",false)
                .with("requestId",format!("{}{}",rabbit::SPRINT,s.millis))
                .with("seconds",3).with("mode","legit").with("style","sword")));
        }
        Some(self.hunt_order(s,animal,drop,18))
    }

    fn hunt_order(&mut self, s:&Snapshot, animal:&EntityInfo, drop:&'static str, seconds:i32) -> Action {
        if animal.pos.distance(s.pos) > 5. {
            return herd_walk(animal.pos.block(), 3.);
        }
        self.remember(s, animal.pos, Some(animal.uuid.clone()), drop);
        (
            "combat.start_entity".into(),
            Json::obj()
                .with("uuid", animal.uuid.as_str())
                .with("continuous", false)
                .with("allowAerial", false)
                .with("seconds", seconds)
                .with("mode", "legit")
                .with("style", "sword"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn fixture() -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.food = 11;
        (s, sim.world)
    }

    fn entity(kind: &str, id: i32, x: i32) -> EntityInfo {
        EntityInfo {
            id,
            kind: format!("minecraft:{kind}"),
            uuid: id.to_string(),
            alive: true,
            width: 0.9,
            height: 1.4,
            pos: Vec3::new(x as f64 + 0.5, 64., 0.5),
            ..Default::default()
        }
    }

    fn decision(s: &Snapshot, w: &GridWorld) -> Option<Action> {
        Forage::default().next(s, w)
    }

    fn wounded_return() -> (Forage, Snapshot, GridWorld) {
        let (mut s, w) = fixture();
        s.integrated = true;
        s.health = 11.55;
        s.food = 14;
        s.air = 300;
        s.inventory[..34].fill(Some(Item::new("tuff", 30)));
        s.inventory[10..13].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[13..16].fill(Some(Item::new("cobbled_deepslate", 64)));
        for (slot, item, n) in [(1,"stone_axe",1),(2,"iron_pickaxe",1),(17,"leaf_litter",6),
            (24,"feather",1),(27,"crafting_table",1),(36,"iron_boots",1),(37,"iron_leggings",1),
            (38,"iron_chestplate",1),(39,"iron_helmet",1)]
        {
            s.inventory[slot] = Some(Item::new(item,n));
        }
        s.inventory[1].as_mut().unwrap().damage = 129;
        s.recipes = vec![crate::snapshot::RecipeInfo {
            id:"minecraft:furnace".into(), result:"minecraft:furnace".into(), result_count:1,
            width:3, height:3, ingredients:vec![vec!["minecraft:cobblestone".into()];8],
        }].into();
        s.entities = vec![EntityInfo {
            width:0.4, height:0.7, health:Some(4.), pos:s.pos.add(Vec3::new(0.12,0.,2.29)),
            ..entity("chicken",2,2)
        }];
        (Forage { allow_kitchen:true, ..Default::default() }, s, w)
    }

    #[test]
    fn wounded_miner_can_stop_for_one_funded_bird_and_keep_the_drop_baseline() {
        let (mut f, mut s, w) = wounded_return();
        assert!(!f.can_cook_chicken(&s)); // Never permit a long pursuit.
        assert!(f.hunt_available(&s,&w) && f.close_prey(&s,&w));
        let (tool, args) = f.next(&s,&w).unwrap();
        assert_eq!(tool,"combat.start_entity");
        assert_eq!(args.s("uuid"),Some("2"));
        assert_eq!(args.i("seconds"),Some(3));
        assert!(!f.hunt_available(&s,&w));
        s.tick+=4;
        s.entities[0].health = Some(0.);
        f.observe(&s);
        assert_eq!(f.kitchen_pickup(&s,&w).unwrap().0,"game.get_state");
        s.tick+=2;
        s.inventory[24]=Some(Item::new("feather",2));
        s.entities=vec![entity("item",3,2)];
        let (tool, args)=f.kitchen_pickup(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.b("allowBreak"),Some(false));
        s.inventory[34]=Some(Item::new("chicken",1));
        assert!(f.kitchen_pickup(&s,&w).is_none());
        assert!(f.next(&s,&w).is_none());
        let args=Json::obj().with("goal","dragon").with("freshWorld",true).with("creditsRun",true)
            .with("allowBreak",true).with("allowPlace",true).with("pinnedGather",true);
        let events=crate::agent::EventStore::new("meal".into());
        let plan=crate::progression::plan(&s,&w,&events,&args);
        assert_eq!(plan.get("next").and_then(|n|n.get("arguments")).and_then(|a|a.s("item")),
            Some("minecraft:furnace"),"{plan}");
    }

    #[test]
    fn field_bird_resurvey_never_assumes_room_or_attacks_from_a_stale_approach() {
        let (mut f, mut s, w) = wounded_return();
        s.inventory[34]=Some(Item::new("andesite",42));
        assert!(f.hunt_available(&s,&w));
        assert!(!f.hunt_available(&s,&w));
        assert!(f.next(&s,&w).is_none());
        s.inventory[34]=None;
        s.entities[0].pos=s.pos.add(Vec3::new(0.,0.,6.));
        let (tool,args)=f.next(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.b("herdWalk"),Some(true));
        assert_eq!(args.b("allowSprint"),Some(false));
        assert!(f.next(&s,&w).is_none());
        s.pos.z+=3.;
        s.entities[0].custom_named=true;
        assert!(f.next(&s,&w).is_none());
        s.entities[0].custom_named=false;
        assert_eq!(f.next(&s,&w).unwrap().0,"combat.start_entity");
    }

    #[test]
    fn field_bird_needs_survival_margin_capacity_tools_and_live_recipe() {
        for veto in ["slots","feathers","fuel","recipe","weapon","gear","distant","threat","drop",
            "already_fed","injury","critical","denied","baby","offhand","pending","multiplayer"] {
            let (mut f, mut s, mut w)=wounded_return();
            match veto {
                "slots"=>s.inventory[34]=Some(Item::new("dirt",1)),
                "feathers"=>s.inventory[24]=Some(Item::new("feather",63)),
                "fuel"=>s.inventory[17]=Some(Item::new("leaf_litter",1)),
                "recipe"=>s.recipes=Default::default(),
                "weapon"=>s.inventory[1].as_mut().unwrap().damage=130,
                "gear"=>s.inventory[38]=None,
                "distant"=>s.entities[0].pos.z+=10.,
                "threat"=>s.entities.push(EntityInfo { hostile:true, ..entity("skeleton",4,13) }),
                "drop"=>w.set(s.feet().offset(1,-1,1),"air"),
                "already_fed"=>s.inventory[0]=Some(Item::new("apple",1)),
                "injury"=>s.hurt_time=4,
                "critical"=>s.health=4.,
                "denied"=>f.allow_kitchen=false,
                "baby"=>s.entities[0].width=0.2,
                "offhand"=>s.inventory.swap(27,40),
                "pending"=>s.inventory_pending=true,
                _=>s.integrated=false,
            }
            assert!(f.field_chicken(&s,&w,false).is_none(),"{veto}");
        }
    }

    #[test]
    fn hungry_wooden_pick_start_uses_only_a_fully_funded_chicken_meal() {
        for fault in ["ready", "offhand", "fuel", "recipe", "danger", "starving", "denied", "already_raw"] {
            let (mut s,w)=fixture();
            s.integrated=true;
            s.food=14;
            s.entities=vec![entity("chicken",2,2)];
            for (i,(item,count)) in [("crafting_table",1),("wooden_pickaxe",1),("oak_planks",3),("cobblestone",8)].into_iter().enumerate(){
                s.inventory[i]=Some(Item::new(item,count));
            }
            let mut f=Forage {allow_kitchen:true,..Default::default()};
            if fault!="recipe" {
                s.recipes=std::sync::Arc::new(vec![crate::snapshot::RecipeInfo {
                    id:"minecraft:furnace".into(), result:"minecraft:furnace".into(), result_count:1,
                    width:3,height:3, ingredients:vec![vec!["minecraft:cobblestone".into()];8],
                }]);
            }
            match fault {
                "offhand"=>s.inventory.swap(3,40),
                "fuel"=>s.inventory[2]=None,
                "danger"=>s.health=11.,
                "starving"=>s.food=8,
                "denied"=>f.allow_kitchen=false,
                "already_raw"=>s.inventory[4]=Some(Item::new("chicken",1)),
                _=>(),
            }
            assert_eq!(f.can_cook_chicken(&s),fault=="ready","{fault}");
            if fault=="ready" {
                assert_eq!(f.next(&s,&w).unwrap().0,"combat.start_entity");
            }
        }
    }

    #[test]
    fn herd_resurvey_requires_a_visible_eligible_local_animal_and_safe_ground() {
        let (mut s, mut w) = fixture();
        s.food = 20;
        let mut f = Forage::default();
        s.entities = vec![entity("cow", 1, 16)];
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("herdWalk"), Some(true));
        assert!(!f.close_prey(&s, &w));
        s.entities.push(entity("sheep", 2, 2));
        assert!(f.close_prey(&s, &w));
        s.entities[1].custom_named = true;
        assert!(!f.close_prey(&s, &w));
        s.entities[1].custom_named = false;
        s.entities.push(EntityInfo {hostile: true, ..entity("creeper", 3, 7)});
        assert!(!f.close_prey(&s, &w));
        s.entities.pop();
        w.set(s.feet().offset(1, 1, 0), "stone");
        assert!(!f.close_prey(&s, &w));
        w.set(s.feet().offset(1, 1, 0), "air");
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.s("uuid"), Some("2"));
        assert!(walk(s.feet(), 0.).1.get("herdWalk").is_none());
    }

    #[test]
    fn daylight_wool_uses_each_nearby_adult_at_most_once_and_stops_at_one_bed() {
        let (mut s,w)=fixture();
        s.integrated=true;
        s.food=20;
        s.day_time=Some(5500);
        s.can_sleep_now=Some(false);
        s.entities=vec![entity("sheep",1,3)];
        s.inventory[0]=Some(Item::new("stone_axe",1));
        s.inventory[1]=Some(Item::new("crafting_table",1));
        let mut f=Forage::default();
        f.allow_kitchen=true;
        f.prefer_wool=true;
        for why in ["named","pet","young","shears","night","ready","ordinary"] {
            let mut t=s.clone();
            match why {
                "named"=>t.entities[0].custom_named=true,
                "pet"=>t.entities[0].tamed=true,
                "young"=>t.entities[0].height=0.75,
                "shears"=>t.inventory[2]=Some(Item::new("shears",1)),
                "night"=>t.can_sleep_now=Some(true),
                "ready"=>t.inventory[2]=Some(Item::new("gray_wool",3)),
                _=>t.integrated=false,
            }
            assert!(f.first_bed(&t,&w).is_none(),"{why}");
        }
        let (tool,a)=f.first_bed(&s,&w).unwrap();
        assert_eq!(tool,"combat.start_entity");
        assert_eq!(a.s("uuid"),Some("1"));
        assert!(f.first_bed(&s,&w).is_none());
    }

    #[test]
    fn healthy_food_order_also_gathers_wool_only_when_sheep_is_no_farther() {
        for case in ["fresh", "ordinary", "hungry", "injured", "full", "shears", "farther", "young", "multiplayer"] {
            let (mut s, w) = fixture();
            s.integrated = true;
            s.food = 20;
            s.entities = vec![entity("cow", 10, 3), entity("sheep", 11, -3)];
            match case {
                "hungry" => s.food = 13,
                "injured" => s.health = 14.,
                "full" => s.inventory[0] = Some(Item::new("white_wool", 18)),
                "shears" => s.inventory[0] = Some(Item::new("shears",1)),
                "farther" => s.entities[1].pos.x -= 0.1,
                "young" => s.entities[1].height = 0.8,
                "multiplayer" => s.integrated = false,
                _ => {}
            }
            let mut f = Forage::default();
            f.prefer_wool = case != "ordinary";
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool,"combat.start_entity","{case}");
            assert_eq!(args.s("uuid"), Some(if case == "fresh" {"11"} else {"10"}), "{case}");
        }
    }

    #[test]
    fn wounded_hungry_solo_survivor_can_approach_then_recheck_a_passive_meal() {
        for animal in ["cow", "pig", "sheep"] {
            let (mut s, w) = fixture();
            s.health = 5.41;
            s.entities = vec![entity(animal, 22, 6)];
            let mut f = Forage::default();
            assert!(!f.hunt_available(&s, &w));
            f.allow_kitchen = true;
            assert!(f.hunt_available(&s, &w));
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            for key in ["allowBreak", "allowPlace", "allowWater", "allowParkour", "allowSprint"] {
                assert_eq!(args.b(key), Some(false));
            }
            s.pos.x = args.i("x").unwrap() as f64 + 0.5;
            s.entities[0].custom_named = true;
            assert!(f.next(&s, &w).is_none());
            s.entities[0].custom_named = false;
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some("22"));
            assert_eq!(args.i("seconds"), Some(2));
            assert_eq!(args.b("continuous"), Some(false));
            assert!(f.next(&s, &w).is_some());
            assert!(f.next(&s, &w).is_none());
            s.inventory[0] = Some(Item::new("mutton", 1));
            assert_eq!(f.next(&s, &w).unwrap().0, "player.eat");
        }
    }

    #[test]
    fn observed_hit_reserves_a_short_safe_follow_up_for_that_animal_only() {
        for reason in ["safe", "gap", "lost", "stale", "new_id", "unhurt", "pet", "distant"] {
            let (mut s, mut w) = fixture();
            let mut f = Forage::default();
            f.allow_kitchen = true;
            s.health = 5.4;
            s.entities = vec![EntityInfo { health: Some(8.), ..entity("sheep", 44, 2) }];
            assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
            // Consume the remaining ordinary requests before the animal
            // settles. A fresh target closer than the injured one must not
            // borrow the extra budget.
            f.emergency_orders.extend([5, 15]);
            s.tick = 55;
            s.entities[0].health = Some(0.368);
            s.entities[0].pos.x = 4.5;
            s.entities.push(entity("pig", 30, -2));
            match reason {
                "gap" => w.set(s.feet().offset(2, -1, 0), "air"),
                "lost" => {
                    let sheep = s.entities.remove(0);
                    f.observe(&s);
                    s.entities.push(sheep);
                }
                "stale" => s.tick = 101,
                "new_id" => s.entities[0].id = 45,
                "unhurt" => s.entities[0].health = Some(8.),
                "pet" => s.entities[0].tamed = true,
                "distant" => { s.pos.x = 5.5; s.entities[0].pos.x = 8.5; }
                _ => {}
            }
            if reason != "safe" {
                assert!(f.next(&s, &w).is_none(), "{reason}");
                continue;
            }
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("x"), Some(3));
            s.pos.x = 3.5;
            s.tick += 15;
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some("44"));
            assert!(f.next(&s, &w).is_none());
        }
    }

    #[test]
    fn emergency_meal_rejects_drops_threats_protected_animals_and_raw_chicken() {
        for reason in ["cliff", "wall", "lava", "pet", "baby", "player", "danger",
                       "airborne", "hurt", "chicken", "fed", "weak", "distant"] {
            let (mut s, mut w) = fixture();
            let mut f = Forage::default();
            f.allow_kitchen = true;
            s.health = 5.41;
            s.entities = vec![entity("sheep", 1, 6)];
            match reason {
                "cliff" => w.set(s.feet().offset(2, -1, 1), "air"),
                "wall" => w.set(s.feet().offset(3, 1, 0), "stone"),
                "lava" => w.set(s.feet().offset(3, -1, 0), "lava"),
                "pet" => s.entities[0].tamed = true,
                "baby" => s.entities[0].height = 0.6,
                "player" => s.entities.push(entity("player", 2, -8)),
                "danger" => s.entities.push(EntityInfo { hostile: true, ..entity("skeleton", 3, -13) }),
                "airborne" => s.on_ground = false,
                "hurt" => s.damage_taken = 0.1,
                "chicken" => {
                    s.entities[0] = EntityInfo { width: 0.4, height: 0.7, ..entity("chicken", 4, 2) };
                    s.inventory[0] = Some(Item::new("chicken", 1));
                }
                "fed" => s.food = 18,
                "weak" => s.health = 4.,
                _ => s.entities[0].pos.x = 8.5,
            }
            assert!(!f.hunt_available(&s, &w), "{reason}");
            assert!(f.next(&s, &w).is_none(), "{reason}");
        }
    }

    #[test]
    fn visible_adult_hunt_is_exact_bounded_and_never_continuous() {
        let (mut s, w) = fixture();
        for (kind, name, width, height) in [
            ("cow", "Cow", 0.9, 1.4),
            ("pig", "Pig", 0.9, 0.9),
            ("sheep", "Sheep", 0.9, 1.3),
            ("rabbit", "Rabbit", 0.4, 0.5),
        ] {
            let mut target = entity(kind, 22, 3);
            target.name = Some(name.into());
            target.width = width;
            target.height = height;
            s.entities = vec![target];
            let (tool, args) = decision(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some("22"));
            assert_eq!(args.b("continuous"), Some(false));
            assert_eq!(args.i("seconds"), Some(18));
            assert_eq!(args.b("allowAerial"), Some(false));
        }
    }

    #[test]
    fn never_target_players_young_named_tame_or_unknown_entities() {
        let (mut s, w) = fixture();
        let animal = entity("cow", 5, 2);
        for excluded in [
            entity("wolf", 6, 3),
            entity("player", 7, 2),
            entity("horse", 8, 3),
            EntityInfo {
                custom_named: true,
                ..animal.clone()
            },
            EntityInfo {
                name: Some("Bessie".into()),
                ..animal.clone()
            },
            EntityInfo {
                is_player: true,
                ..animal.clone()
            },
            EntityInfo {
                tamed: true,
                ..animal.clone()
            },
            EntityInfo {
                height: 0.7,
                width: 0.45,
                ..animal.clone()
            },
            EntityInfo {
                width: 0.,
                height: 0.,
                ..animal.clone()
            },
            EntityInfo {
                alive: false,
                ..animal.clone()
            },
            EntityInfo {
                uuid: String::new(),
                ..animal.clone()
            },
            EntityInfo {
                health: Some(0.),
                ..animal.clone()
            },
        ] {
            s.entities = vec![excluded];
            assert!(decision(&s, &w).is_none(), "{:?}", s.entities[0]);
        }
        s.entities = vec![animal];
        s.players.push(("5".into(), "Owner".into()));
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn refuses_collateral_risk_hostiles_walls_lava_and_cliffs() {
        let (mut s, mut w) = fixture();
        let animal = entity("pig", 3, 4);
        for other in [
            entity("wolf", 2, 4),
            entity("player", 2, 4),
            EntityInfo {
                hostile: true,
                ..entity("zombie", 2, 8)
            },
            EntityInfo {
                tamed: true,
                ..entity("parrot", 2, 3)
            },
        ] {
            s.entities = vec![animal.clone(), other];
            assert!(decision(&s, &w).is_none());
        }
        s.entities = vec![animal];
        for (p, block) in [
            (BlockPos::new(2, 65, 0), "stone"),
            (BlockPos::new(2, 64, 0), "lava"),
            (BlockPos::new(4, 63, 1), "air"),
            (BlockPos::new(4, 63, 0), "magma_block"),
        ] {
            w.set(p, block);
            assert!(decision(&s, &w).is_none(), "{block}");
            w.blocks.clear();
        }
        w.limit = 2;
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn approach_distant_sources_conservatively_before_combat() {
        let (mut s, w) = fixture();
        s.entities.push(entity("cow", 10, 12));
        let (tool, args) = decision(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(12));
        for key in ["allowBreak", "allowPlace", "allowParkour", "allowWater"] {
            assert_eq!(args.b(key), Some(false));
        }
        assert_eq!(args.b("avoidHostiles"), Some(true));
    }

    #[test]
    fn distant_hunt_walks_around_trees_and_rechecks_before_engagement() {
        let (mut s, mut w) = fixture();
        s.entities = vec![entity("cow", 3, 23)];
        w.set(BlockPos::new(12, 64, 0), "oak_log");
        w.set(BlockPos::new(12, 65, 0), "oak_log");
        let (tool, args) = decision(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(23));
        assert_eq!(args.b("allowBreak"), Some(false));
        s.pos.x = 20.5;
        w.set(BlockPos::new(22, 65, 0), "oak_log");
        assert!(decision(&s, &w).is_none());
        w.set(BlockPos::new(22, 65, 0), "air");
        w.set(BlockPos::new(23, 64, 1), "grass_block");
        assert_eq!(decision(&s, &w).unwrap().0, "combat.start_entity");
        s.entities[0].custom_named = true;
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn empty_food_survey_checks_a_short_bend_before_walking_away() {
        for x in [4,-4] {
            let (mut s,mut w)=fixture();
            s.food=14;
            s.integrated=true;
            s.entities=vec![EntityInfo {width:0.4,height:0.5,..entity("rabbit",4,x)}];
            for y in 64..=68 { w.set(BlockPos::new(x/2,y,0),"spruce_log"); }
            let mut f=Forage {allow_kitchen:true,..Default::default()};
            f.record_survey(&s);
            f.issue_leg(s.feet(),s.feet().offset(-x*3,0,0));
            assert!(hunt(&s,&w,false,false).is_none(),"no direct pursuit");
            assert!(f.hunt_available(&s,&w));
            let (tool,args)=f.next(&s,&w).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.b("herdWalk"),Some(true));
            for k in ["allowBreak","allowPlace","allowParkour","allowWater"] {
                assert_eq!(args.b(k),Some(false));
            }
            assert!(!f.hunt_available(&s,&w),"no repeated interruption");
            s.tick+=201;
            s.entities[0].custom_named=true;
            assert!(!f.hunt_available(&s,&w));
            s.entities[0].custom_named=false;
            for z in -10..=10 { w.set(BlockPos::new(x/2,63,z),"lava"); }
            assert!(!f.hunt_available(&s,&w));
        }
    }

    #[test]
    fn small_game_on_a_level_shelf_beside_one_natural_wall_is_reachable() {
        let (mut s,mut w)=fixture();
        s.integrated=true;
        s.food=14;
        for (kind,height) in [("rabbit",0.5),("chicken",0.7)] {
            s.entities=vec![EntityInfo {width:0.4,height,..entity(kind,4,4)}];
            let p=s.entities[0].pos.block();
            let wall=p.offset(0,0,1);
            for id in ["spruce_log","stone","dirt","snow_block"] {
                w.set(wall,id);
                w.set(wall.up(),id);
                assert!(hunt(&s,&w,true,false).is_some(),"{kind} {id}");
                for (q,hazard) in [(wall,"gravel"),(wall,"oak_fence"),(wall.up(),"lava"),
                    (p.offset(0,-1,-1),"air"),(p.offset(1,-1,0),"powder_snow")] {
                    let mut bad=w.clone();
                    bad.set(q,hazard);
                    assert!(hunt(&s,&bad,true,false).is_none(),"{kind} {hazard}");
                }
                let mut boxed=w.clone();
                boxed.set(p.offset(0,0,-1),"stone");
                boxed.set(p.offset(0,1,-1),"stone");
                assert!(hunt(&s,&boxed,true,false).is_none());
            }
            let mut changed=s.clone();
            changed.entities[0].tamed=true;
            assert!(hunt(&changed,&w,true,false).is_none());
            changed=s.clone();
            changed.integrated=false;
            assert!(hunt(&changed,&w,true,false).is_none());
            if kind=="chicken" { assert!(hunt(&s,&w,false,false).is_none()); }
        }
    }

    #[test]
    fn nearby_cow_behind_a_trunk_gets_one_dry_reposition_before_a_distant_herd() {
        for dx in [-6, -4, 4, 6] {
            let (mut s, mut w) = fixture();
            s.integrated = true;
            s.food = 20;
            s.entities = vec![entity("cow", 3, dx), entity("pig", 5, -dx * 3)];
            for y in 64..=68 { w.set(BlockPos::new(dx / 2, y, 0), "oak_log"); }
            let mut f = Forage { allow_kitchen: true, ..Default::default() };
            let (tool, args) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("herdWalk"), Some(true));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowWater"), Some(false));
            let p = BlockPos::new(args.i("x").unwrap() as i32, args.i("y").unwrap() as i32,
                args.i("z").unwrap() as i32);
            assert!(p.bottom_center().distance(s.entities[0].pos) <= 4.5);
            assert!(f.round_cover(&s, &w, false).is_none());
            s.pos = p.bottom_center();
            s.entities.truncate(1);
            s.entities[0].custom_named = true;
            assert!(f.next(&s, &w).is_none());
            s.entities[0].custom_named = false;
            assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        }
    }

    #[test]
    fn short_herd_reposition_rejects_ravines_and_protected_animals() {
        let (mut s,mut w) = fixture();
        s.integrated = true;
        s.food = 20;
        s.entities = vec![entity("cow", 3, 4)];
        let mut f = Forage { allow_kitchen: true, ..Default::default() };
        s.entities[0].custom_named = true;
        assert!(f.round_cover(&s, &w, false).is_none());
        s.entities[0].custom_named = false;
        for z in -10..=10 { w.set(BlockPos::new(2, 63, z), "lava"); }
        assert!(f.round_cover(&s, &w, false).is_none());
    }

    #[test]
    fn unreachable_distant_animal_cannot_send_bot_across_ravine() {
        let (mut s, mut w) = fixture();
        s.entities = vec![entity("cow", 3, 21)];
        w.limit = 24;
        for z in -24..=24 {
            w.set(BlockPos::new(11, 63, z), "lava");
        }
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn skip_stale_and_unrelated_drops_then_recheck_food() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        s.entities = vec![entity("cow", 5, 4), entity("item", 6, 3)];
        assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        s.entities[0].alive = false;
        s.entities.push(entity("item", 7, 10));
        assert!(f.next(&s, &w).is_none());
        s.entities.push(entity("item", 8, 5));
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(5));
        s.entities.clear();
        assert!(f.next(&s, &w).is_none());
        s.inventory[0] = Some(Item::new("beef", 1));
        assert_eq!(f.next(&s, &w).unwrap().0, "player.eat");
    }

    #[test]
    fn late_beef_on_lower_tread_reopens_food_search_without_spending_attempts() {
        let (mut s, mut w) = fixture();
        s.food = 20;
        let mut f = Forage::default();
        s.entities = vec![entity("cow",5,2)];
        assert_eq!(f.next(&s,&w).unwrap().0,"combat.start_entity");
        // Leather reached inventory first. The remaining beef settles a
        // block lower after the initial post-combat observation.
        s.inventory[0] = Some(Item::new("leather",1));
        s.entities = vec![EntityInfo { name:Some("Raw Beef".into()), ..entity("item",6,2) }];
        s.tick += 50;
        w.set(BlockPos::new(2,63,0),"air");
        assert!(!f.hunt_available(&s,&w));
        s.entities[0].pos.y = 63.;
        s.tick += 12;
        for _ in 0..3 { assert!(f.hunt_available(&s,&w)); }
        assert_eq!(f.source.as_ref().unwrap().attempts,0);
        let (tool,step) = f.next(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(step.i("y"),Some(63));
        assert_eq!(step.i("maxFall"),Some(1));
        assert_eq!(step.b("allowBreak"),Some(false));
        assert!(f.next(&s,&w).is_some());
        assert!(!f.hunt_available(&s,&w));
        assert!(f.next(&s,&w).is_none());
    }

    #[test]
    fn split_drop_prefers_food_and_skips_an_unreachable_first_hint() {
        let (mut s, mut w) = fixture();
        let mut f = Forage::default();
        s.entities = vec![entity("cow",5,3)];
        assert_eq!(f.next(&s,&w).unwrap().0,"combat.start_entity");
        s.entities = vec![EntityInfo { name:Some("Leather".into()), ..entity("item",6,3) },
                          EntityInfo { name:Some("Raw Beef".into()), ..entity("item",7,4) }];
        assert_eq!(f.next(&s,&w).unwrap().1.i("x"),Some(4));
        s.entities[1].name = None; // localized or unavailable display label
        w.set(BlockPos::new(3,63,0),"air");
        assert_eq!(f.next(&s,&w).unwrap().1.i("x"),Some(4));
    }

    #[test]
    fn delayed_drop_never_redirects_for_old_unrelated_or_unsafe_loot() {
        for case in ["old","expired","leather","threat","player","fluid","far","alive","named"] {
            let (mut s, mut w) = fixture();
            let mut f = Forage::default();
            let item = EntityInfo { name:Some("Raw Beef".into()), ..entity("item",7,4) };
            s.entities = vec![entity("cow",5,4)];
            if case=="old" { s.entities.push(entity("item",7,4)); }
            assert_eq!(f.next(&s,&w).unwrap().0,"combat.start_entity");
            let mut cow = s.entities[0].clone();
            s.entities = vec![item];
            match case {
                "expired" => s.tick += 201,
                "leather" => s.entities[0].name = Some("Leather".into()),
                "threat" => s.entities.push(EntityInfo {hostile:true, ..entity("zombie",9,9)}),
                "player" => s.entities.push(EntityInfo {is_player:true, ..entity("player",9,5)}),
                "fluid" => w.set(BlockPos::new(4,64,0),"water"),
                "far" => s.entities[0].pos.x += 4.,
                "alive" => { cow.pos.x=50.; s.entities.push(cow); },
                "named" => s.entities[0].custom_named=true,
                _ => {}
            }
            assert!(!f.hunt_available(&s,&w),"{case}");
        }
    }

    #[test]
    fn full_storage_only_follows_and_collects_food_that_can_stack() {
        let (mut s, w) = fixture();
        s.inventory[..36].fill(Some(Item::new("cobblestone", 64)));
        let mut cow = entity("cow", 5, -54);
        cow.name = Some("Cow".into());
        s.entities.push(cow);
        let mut f = Forage::default();
        let blocked = f.frontier(&s, &w, 0, 16., None).unwrap();
        s.entities.clear();
        assert_eq!(Forage::default().frontier(&s, &w, 0, 16., None), Some(blocked));

        s.entities.push(entity("cow", 5, 4));
        assert!(!hunt_available(&s, &w));
        s.inventory[0] = Some(Item::new("beef", 63));
        s.food = 20;
        assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        s.entities[0].alive = false;
        s.entities.push(entity("item", 6, 4));
        s.inventory[0] = Some(Item::new("beef", 64));
        assert!(f.next(&s, &w).is_none());
        s.inventory[0] = Some(Item::new("beef", 63));
        assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
    }

    #[test]
    fn fleeing_animal_disappears_before_next_mission_observation() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        s.entities = vec![entity("pig", 3, 4)];
        assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        s.tick += 80;
        s.entities[0].pos.x = 9.5;
        f.observe(&s);
        s.tick += 20;
        s.entities = vec![entity("item", 40, 9), entity("item", 44, 4)];
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(9));
    }

    #[test]
    fn changed_dimension_expired_source_or_lava_cancel_collection() {
        let (mut s, mut w) = fixture();
        for reason in ["dimension", "timeout", "lava"] {
            let mut f = Forage::default();
            s.entities = vec![entity("sheep", 4, 4)];
            assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
            s.entities = vec![entity("item", 3, 4)];
            match reason {
                "dimension" => s.dimension = "minecraft:the_nether".into(),
                "timeout" => s.tick += 501,
                _ => w.set(BlockPos::new(4, 64, 0), "lava"),
            }
            assert!(f.next(&s, &w).is_none());
        }
    }

    #[test]
    fn berries_take_precedence_and_only_ripe_plants_are_clicked() {
        let (mut s, mut w) = fixture();
        s.entities = vec![entity("cow", 4, -4)];
        w.set(BlockPos::new(0, 64, 1), "sweet_berry_bush[age=1]");
        assert_eq!(decision(&s, &w).unwrap().0, "combat.start_entity");
        let p = BlockPos::new(2, 64, 0);
        for plant in [
            "sweet_berry_bush[age=2]",
            "sweet_berry_bush[age=3]",
            "cave_vines[berries=true,age=4]",
            "cave_vines_plant[berries=true]",
        ] {
            w.set(p, plant);
            let (tool, args) = decision(&s, &w).unwrap();
            assert_eq!(tool, "world.use_block");
            assert_eq!(args.i("x"), Some(2));
            let (reply, _) = crate::utility::command(&tool, &args, &s, &w).unwrap();
            assert!(reply.get("error").is_none(), "{reply}");
        }
    }

    #[test]
    fn approach_bush_from_safe_side_and_collect_without_stepping_into_thorns() {
        let (mut s, mut w) = fixture();
        w.set(BlockPos::new(6, 64, 0), "sweet_berry_bush[age=3]");
        let mut f = Forage::default();
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(5));
        s.pos.x = 4.5;
        assert_eq!(f.next(&s, &w).unwrap().0, "world.use_block");
        s.entities.push(entity("item", 6, 6));
        assert_eq!(f.next(&s, &w).unwrap().1.i("x"), Some(5));
    }

    #[test]
    fn cook_when_fueled_but_do_not_wait_to_eat_if_starving() {
        let (mut s, w) = fixture();
        s.inventory[0] = Some(Item::new("beef", 6));
        s.inventory[1] = Some(Item::new("furnace", 1));
        s.inventory[2] = Some(Item::new("oak_planks", 1));
        let (tool, args) = decision(&s, &w).unwrap();
        assert_eq!(tool, "furnace.smelt");
        assert_eq!(args.s("output"), Some("minecraft:cooked_beef"));
        assert_eq!(args.i("count"), Some(1));
        assert_eq!(args.b("privateFurnace"), Some(true));
        assert_eq!(args.b("cleanupAfter"), Some(true));
        s.food = 4;
        assert_eq!(decision(&s, &w).unwrap().0, "player.eat");
    }

    #[test]
    fn raw_chicken_is_only_acquired_or_used_with_a_cooking_path() {
        let (mut s, w) = fixture();
        s.entities = vec![EntityInfo {
            height: 0.7,
            width: 0.4,
            ..entity("chicken", 3, 4)
        }];
        s.inventory[0] = Some(Item::new("chicken", 2));
        s.inventory[1] = Some(Item::new("pufferfish", 2));
        assert!(decision(&s, &w).is_none());
        s.inventory[2] = Some(Item::new("coal", 1));
        s.inventory[3] = Some(Item::new("furnace", 1));
        assert_eq!(decision(&s, &w).unwrap().0, "furnace.smelt");
        s.inventory[0] = None;
        assert_eq!(decision(&s, &w).unwrap().0, "combat.start_entity");
    }

    #[test]
    fn final_bird_does_not_yield_to_the_furnace_before_pickup_or_timeout() {
        let (mut s,w) = fixture();
        s.integrated = true;
        s.food = 20;
        s.inventory[0] = Some(Item::new("chicken",2));
        let mut f = Forage::default();
        f.allow_kitchen = true;
        let bird = entity("chicken",9,3);
        s.entities = vec![entity("item",7,3)];
        f.remember(&s,bird.pos,Some(bird.uuid.clone()),"chicken");
        assert_eq!(f.kitchen_pickup(&s,&w).unwrap().0,"game.get_state");
        s.tick += 3;
        s.entities.push(entity("item",8,4));
        let (action,args) = f.kitchen_pickup(&s,&w).unwrap();
        assert_eq!(action,"baritone.goto");
        assert_eq!(args.i("x"),Some(4));
        assert_eq!(args.b("allowBreak"),Some(false));
        s.inventory[1] = Some(Item::new("feather",1));
        assert!(f.kitchen_pickup(&s,&w).is_some());
        s.inventory[0] = Some(Item::new("chicken",3));
        assert!(f.kitchen_pickup(&s,&w).is_none());
        assert!(f.source.is_none());
        for threat in [false,true] {
            f.remember(&s,bird.pos,Some(bird.uuid.clone()),"chicken");
            assert_eq!(f.kitchen_pickup(&s,&w).unwrap().0,"game.get_state");
            if threat {
                s.entities.push(EntityInfo { hostile:true,..entity("zombie",12,5) });
            } else {
                s.tick += 40;
            }
            assert!(f.kitchen_pickup(&s,&w).is_none());
            assert!(f.source.is_none());
        }
    }

    #[test]
    fn first_flock_uses_one_short_approach_and_engagement_per_pickup() {
        let (mut s,mut w) = fixture();
        s.integrated = true;
        s.food = 20;
        for (i,(id,n)) in [("stone_pickaxe",1),("crafting_table",1),("birch_planks",2),
            ("chicken",1)].into_iter().enumerate() {
            s.inventory[i] = Some(Item::new(id,n));
        }
        s.entities.push(EntityInfo { height:0.7, width:0.4, ..entity("chicken",9,9) });
        let mut f = Forage::default();
        assert!(f.next_chicken(&s,&w).is_none());
        f.allow_kitchen = true;
        assert!(f.hunt_available(&s,&w));
        assert_eq!(f.next(&s,&w).unwrap().0,"baritone.goto");
        assert!(f.next_chicken(&s,&w).is_none());
        s.pos.x += 6.;
        let attack = f.next(&s,&w).unwrap();
        assert_eq!(attack.0,"combat.start_entity");
        assert_eq!(attack.1.i("seconds"),Some(6));
        assert!(f.next_chicken(&s,&w).is_none());
        s.inventory[3] = Some(Item::new("chicken",2));
        s.entities[0].uuid = "second".into();
        assert!(f.next_chicken(&s,&w).is_some());
        s.inventory[2] = Some(Item::new("birch_planks",1));
        assert!(batch_chicken(&s,&w).is_none());
        s.inventory[2] = Some(Item::new("birch_planks",2));
        s.food = 17;
        assert!(batch_chicken(&s,&w).is_none());
        s.food = 20;
        s.entities[0].height = 0.35;
        assert!(batch_chicken(&s,&w).is_none());
        s.entities[0].height = 0.7;
        s.entities.push(EntityInfo { hostile:true, ..entity("zombie",10,12) });
        assert!(batch_chicken(&s,&w).is_none());
        s.entities.pop();
        w.set(s.feet().offset(1,-1,0),"lava");
        assert!(batch_chicken(&s,&w).is_none());
    }

    #[test]
    fn packed_furnace_allows_one_short_engagement_without_another_walk() {
        let (mut s,w) = fixture();
        s.integrated = true;
        s.food = 20;
        for (i,(id,n)) in [("stone_pickaxe",1),("crafting_table",1),("oak_planks",3),
            ("chicken",1),("furnace",1)].into_iter().enumerate() {
            s.inventory[i] = Some(Item::new(id,n));
        }
        s.entities.push(EntityInfo { height:0.7, width:0.4, ..entity("chicken",9,6) });
        let mut f = Forage::default();
        f.allow_kitchen = true;
        assert!(batch_chicken(&s,&w).is_none());
        s.entities[0].pos.x -= 2.;
        s.entities[0].vel.x = 0.25;
        assert!(batch_chicken(&s,&w).is_none());
        s.entities[0].vel.x = 0.;
        s.inventory[2] = Some(Item::new("oak_planks",1));
        assert!(batch_chicken(&s,&w).is_none());
        s.inventory[2] = Some(Item::new("oak_planks",3));
        let attack = f.next(&s,&w).unwrap();
        assert_eq!(attack.0,"combat.start_entity");
        assert_eq!(attack.1.i("seconds"),Some(3));
        assert!(f.next_chicken(&s,&w).is_none());
        s.entities[0].health = Some(0.);
        s.tick += 1;
        f.observe(&s);
        assert_eq!(f.kitchen_pickup(&s,&w).unwrap().0,"game.get_state");
        // The zero-health bird may still be in its death animation.
        s.entities.push(entity("item",10,4));
        s.tick += 3;
        let (action,args) = f.kitchen_pickup(&s,&w).unwrap();
        assert_eq!(action,"baritone.goto");
        assert_eq!(args.b("allowBreak"),Some(false));
        s.inventory[5] = Some(Item::new("feather",1));
        assert!(f.kitchen_pickup(&s,&w).unwrap().1.get("chickenLoad").is_none());
        s.inventory[3] = Some(Item::new("chicken",2));
        let (action,receipt) = f.kitchen_pickup(&s,&w).unwrap();
        assert_eq!(action,"game.get_state");
        assert_eq!(receipt.i("chickenLoad"),Some(2));
        assert_eq!(receipt.i("before"),Some(1));
        assert_eq!(receipt.s("animal"),Some("9"));
        assert!(f.kitchen_pickup(&s,&w).is_none());
        s.entities = vec![EntityInfo { height:0.7, width:0.4, ..entity("chicken",11,2) }];
        assert!(batch_chicken(&s,&w).is_none());
        assert_eq!(cook(&s).unwrap().1.i("count"),Some(2));
    }

    #[test]
    fn fresh_kitchen_can_stop_for_chickens_before_the_first_furnace() {
        let (mut s, w) = fixture();
        s.food = 20;
        for (i, (id, n)) in [
            ("stone_pickaxe", 1), ("crafting_table", 1), ("birch_log", 8),
            ("oak_planks", 2), ("stick", 4), ("stone_axe", 1), ("wooden_pickaxe", 1),
        ].into_iter().enumerate() {
            s.inventory[i] = Some(Item::new(id, n));
        }
        s.entities = (21..25).map(|x| EntityInfo {
            height: 0.7,
            width: 0.4,
            ..entity("chicken", x, x)
        }).collect();
        let mut f = Forage::default();
        assert!(!f.hunt_available(&s, &w));
        assert!(f.next(&s, &w).is_none());
        f.allow_kitchen = true;
        assert!(f.hunt_available(&s, &w));
        assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
        for i in [0, 1] {
            let old = s.inventory[i].take();
            assert!(!f.hunt_available(&s, &w));
            s.inventory[i] = old;
        }
        s.inventory[0].as_mut().unwrap().damage = 126;
        assert!(!f.hunt_available(&s, &w));
        s.inventory[0].as_mut().unwrap().damage = 0;
        s.inventory[3] = None;
        s.inventory[4] = None;
        assert!(!f.hunt_available(&s, &w));
        s.inventory[3] = Some(Item::new("oak_planks", 2));
        s.inventory[7] = Some(Item::new("chicken", 1));
        s.food = 12;
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn feeding_ground_behind_trees_requires_fresh_checks_and_progress() {
        let (mut s, mut w) = fixture();
        s.food = 20;
        s.entities = vec![entity("sheep", 2, 33), entity("sheep", 3, 36)];
        for y in 64..=66 {
            w.set(BlockPos::new(6, y, 0), "oak_log");
        }
        let mut f = Forage::default();
        assert!(!f.hunt_available(&s, &w));
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!((7..=14).contains(&args.i("x").unwrap()));
        for flag in ["allowWater", "allowParkour", "allowBreak", "allowPlace", "allowSprint"] {
            assert_eq!(args.b(flag), Some(false));
        }
        assert!(f.next(&s, &w).is_none());
        s.pos.x += 14.;
        assert!(f.hunt_available(&s, &w));
        s.entities.clear();
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn a_hungry_walker_can_reach_a_lone_adult_above_the_snow_line() {
        let (mut s, mut w) = fixture();
        s.food = 14;
        s.pos.y = 119.;
        w.ground = 119;
        let mut pig = entity("pig", 15, 42);
        pig.height = 0.9;
        pig.pos.y = 133.;
        s.entities.push(pig);
        for x in 2..=48 {
            let y = 119 + (x / 2).min(14);
            for z in -4..=4 {
                for level in 119..y {
                    w.set(BlockPos::new(x, level, z), "dirt");
                }
                w.set(BlockPos::new(x, y, z), "snow[layers=1]");
            }
        }
        let mut f = Forage::default();
        let (action, args) = f.next(&s, &w).unwrap();
        assert_eq!(action, "baritone.goto");
        assert!((7..=14).contains(&args.i("x").unwrap()));
        assert!(args.i("y").unwrap() > 119);
        for k in ["allowBreak", "allowPlace", "allowParkour", "allowWater", "allowSprint"] {
            assert_eq!(args.b(k), Some(false));
        }
        assert!(f.next(&s, &w).is_none()); // repeated leg at the same origin
        s.food = 20;
        assert!(decision(&s, &w).is_none());
        s.food = 14;
        s.entities[0].custom_named = true;
        assert!(decision(&s, &w).is_none());
        s.entities[0].custom_named = false;
        s.entities[0].kind = "minecraft:goat".into();
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn lone_food_walk_needs_safe_loaded_ground_and_rechecks_on_arrival() {
        let (mut s, mut w) = fixture();
        s.food = 14;
        s.entities = vec![entity("cow", 5, 44)];
        assert_eq!(decision(&s, &w).unwrap().0, "baritone.goto");
        w.limit = 39;
        assert!(decision(&s, &w).is_none());
        w.limit = 50;
        for z in -50..=50 {
            w.set(BlockPos::new(17, 63, z), "powder_snow");
        }
        assert!(decision(&s, &w).is_none());
        w.blocks.clear();
        s.entities = vec![entity("rabbit", 9, 35)];
        s.entities[0].width = 0.4;
        s.entities[0].height = 0.5;
        assert_eq!(decision(&s, &w).unwrap().0, "baritone.goto");
        w.set(BlockPos::new(15, 65, 0), "stone");
        assert!(decision(&s, &w).is_none());
        s.pos.x = 32.5;
        s.entities[0].custom_named = true;
        assert!(decision(&s, &w).is_none());
    }

    #[test]
    fn broad_grazing_step_is_distinct_from_a_pit_or_second_drop() {
        let (mut s, mut w) = fixture();
        s.entities = vec![entity("pig", 3, 4)];
        for x in 3..=5 {
            for z in 1..=2 {
                w.set(BlockPos::new(x, 63, z), "air");
            }
        }
        assert_eq!(decision(&s, &w).unwrap().0, "combat.start_entity");
        for id in ["air", "magma_block", "powder_snow", "lava"] {
            w.set(BlockPos::new(4, 62, 2), id);
            assert!(decision(&s, &w).is_none(), "{id}");
        }
    }

    #[test]
    fn dune_rabbit_requires_verified_support_across_the_whole_runout() {
        for sand in ["sand", "red_sand"] {
            let (mut s, mut w) = fixture();
            s.food = 20;
            s.entities = vec![EntityInfo { width: 0.4, height: 0.5, ..entity("rabbit", 8, 4) }];
            for x in 3..=5 {
                for z in 1..=2 {
                    w.set(BlockPos::new(x, 63, z), "air");
                    for y in 60..=62 {
                        w.set(BlockPos::new(x, y, z), sand);
                    }
                    w.set(BlockPos::new(x, 59, z), "sandstone");
                }
            }
            assert_eq!(decision(&s, &w).unwrap().0, "combat.start_entity");
            for (x, z) in [(4, 1), (4, 2), (3, 1), (5, 1)] {
                let base = BlockPos::new(x, 59, z);
                for bad in ["air", "lava", "water", "gravel", "magma_block", "oak_leaves"] {
                    w.set(base, bad);
                    assert!(decision(&s, &w).is_none(), "{sand} {bad} {base:?}");
                }
                w.set(base, "sandstone");
            }
            s.entities[0].custom_named = true;
            assert!(decision(&s, &w).is_none());
        }
    }

    #[test]
    fn hungry_snow_survey_prefers_lower_pasture_over_an_empty_ridge() {
        let (mut s, mut w) = fixture();
        s.food = 14;
        s.pos.y = 120.;
        w.ground = 120;
        for x in -20..=20 {
            for z in -20..=20 {
                let y = 120 + x / 5;
                if x < 0 {
                    for level in y..120 {
                        w.set(BlockPos::new(x, level, z), "air");
                    }
                } else {
                    for level in 120..y {
                        w.set(BlockPos::new(x, level, z), "snow_block");
                    }
                }
                w.set(BlockPos::new(x, y - 1, z), if x < -10 { "grass_block" } else { "snow_block" });
            }
        }
        s.entities = vec![entity("goat", 3, 14)];
        s.entities[0].pos.y = 122.;
        let step = Forage::default().frontier(&s, &w, 0, 16., None).unwrap();
        assert!(step.x < -10 && step.y < 120, "{step:?}");
    }

    #[test]
    fn a_passing_herd_can_redirect_an_outbound_food_leg_only_after_a_dry_route_check() {
        let (mut s, mut w) = fixture();
        s.food = 20;
        let mut f = Forage::default();
        let dest = f.frontier(&s, &w, 0, 16., None).unwrap();
        assert!(dest.x > 10);
        s.pos.x += 3.;
        s.entities = vec![entity("pig", 2, 59), entity("pig", 3, 61)];
        assert!(!f.hunt_available(&s, &w)); // already approaching
        s.entities = vec![entity("pig", 2, -53), entity("pig", 3, -55)];
        for z in -32..=32 {
            w.set(BlockPos::new(-8, 63, z), "lava");
        }
        assert!(!f.hunt_available(&s, &w));
        w.blocks.clear();
        s.tick += 60;
        s.entities[1].custom_named = true;
        assert!(!f.hunt_available(&s, &w));
        s.tick += 60;
        s.entities[1].custom_named = false;
        assert!(f.hunt_available(&s, &w));
        assert!(!f.hunt_available(&s, &w)); // no repeated interruption
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert!(args.i("x").unwrap() < 0);
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.b("allowWater"), Some(false));
    }

    #[test]
    fn herd_resurvey_never_authorizes_a_stale_target_or_leaves_a_stocked_route() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        f.frontier(&s, &w, 0, 16., None).unwrap();
        s.food = 20;
        s.entities = vec![entity("pig", 2, -56), entity("pig", 3, -58)];
        s.inventory[0] = Some(Item::new("cooked_beef", 1));
        assert!(!f.hunt_available(&s, &w));
        s.inventory[0] = None;
        s.tick += 60;
        assert!(f.hunt_available(&s, &w));
        s.entities.clear();
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn remote_herds_need_safe_footing_low_supplies_and_limited_legs() {
        let (mut s, mut w) = fixture();
        s.food = 20;
        s.entities = vec![entity("pig", 2, 59), entity("pig", 3, 61)];
        let mut f = Forage::default();
        s.inventory[0] = Some(Item::new("cooked_beef", 1));
        assert!(f.next(&s, &w).is_none());
        s.inventory[0] = None;
        s.entities[1].custom_named = true;
        assert!(f.next(&s, &w).is_none());
        s.entities[1].custom_named = false;
        for z in -32..=32 {
            w.set(BlockPos::new(11, 63, z), "lava");
        }
        assert!(f.next(&s, &w).is_none());
        w.blocks.clear();
        for _ in 0..3 {
            assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
            s.pos.x += 12.;
            for e in &mut s.entities {
                e.pos.x += 12.;
            }
        }
        assert!(f.next(&s, &w).is_none());
        s.tick += 900;
        assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
    }

    struct Dunes {
        grass_x: i32,
        depth: i32,
        base: Option<&'static str>,
        collapse: Option<i32>,
    }
    impl Default for Dunes {
        fn default() -> Self {
            Self {
                grass_x: i32::MAX,
                depth: 4,
                base: Some("sandstone"),
                collapse: None,
            }
        }
    }
    impl BlockView for Dunes {
        fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
            let id = if p.y >= 64 {
                "air"
            } else if p.x >= self.grass_x {
                "grass_block"
            } else if p.y >= 64 - self.depth {
                if p.z % 2 == 0 { "sand" } else { "red_sand" }
            } else if self.collapse.is_some_and(|r| p.x.abs().max(p.z.abs()) == r) {
                "air"
            } else {
                self.base?
            };
            Some(crate::blocks::classify(id))
        }
    }

    #[test]
    fn first_wood_leaves_empty_dunes_instead_of_following_rabbits_back() {
        // Revisit the open side of a broad arc facing into the swept area.
        // The rabbit is visible but there is no food order and no missing HP.
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let (mut s, _) = fixture();
            s.integrated = true;
            s.food = 20;
            let w = Dunes::default();
            let mut f = Forage::default();
            f.allow_kitchen = true;
            let origin = s.feet();
            for (x, z) in [(0,-48), (24,-48), (48,-24), (48,24), (24,48), (0,48), (0,0)] {
                s.tick += 100;
                s.pos = origin.offset(x * dx - z * dz, 0, x * dz + z * dx).bottom_center();
                f.record_survey(&s);
                assert!(f.tree_waypoint(&s, &w, &["oak_log"], 16., None).is_none());
            }
            let mut rabbit = entity("rabbit", 42, 0);
            rabbit.pos = origin.offset(dx * 24, 0, dz * 24).bottom_center();
            s.entities.push(rabbit);
            f.bearing = Some(Vec3::new(dx as f64, 0., dz as f64));
            let q = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(q.x * dx + q.z * dz <= -12, "{dx} {dz} {q:?}");
            // The same footprint cannot redirect food orders or later jobs.
            s.tick += 1;
            assert!(Forage::empty_boundary(&s, &f.timber.empty_dunes).is_none());
            f.food_miss = Some(s.tick);
            let food = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(food.x * dx + food.z * dz >= 12, "{dx} {dz} {food:?}");
        }
    }

    #[test]
    fn first_wood_coverage_requires_distinct_empty_healthy_survey_stances() {
        let (mut s, _) = fixture();
        s.integrated = true;
        s.food = 20;
        let w = Dunes::default();
        let mut f = Forage::default();
        f.allow_kitchen = true;
        for _ in 0..6 {
            s.tick += 100;
            assert!(f.tree_waypoint(&s, &w, &["oak_log"], 16., None).is_none());
        }
        assert_eq!(f.timber.empty_dunes.len(), 1);
        s.inventory[0] = Some(Item::new("oak_log", 1));
        s.tick += 100;
        assert!(f.tree_waypoint(&s, &w, &["oak_log"], 16., None).is_none());
        assert!(f.timber.empty_dunes.is_empty());
        s.inventory[0] = None;
        s.food = 12;
        assert!(f.tree_waypoint(&s, &w, &["oak_log"], 16., None).is_none());
        assert!(f.timber.empty_dunes.is_empty());
    }

    #[test]
    fn supported_dunes_hold_an_outbound_bearing_for_multiple_legs() {
        let (mut s, _) = fixture();
        let w = Dunes::default();
        let mut f = Forage::default();
        let start = s.pos;
        let mut bearing = Vec3::ZERO;
        for heading in 89..=100 {
            let p = f.frontier(&s, &w, heading, 16., None).unwrap();
            let d = p.bottom_center().sub(s.pos);
            if heading == 89 {
                bearing = d.normalize()
            }
            assert!(d.dot(bearing) > 13., "{p:?} {bearing:?}");
            s.pos = p.bottom_center();
        }
        assert!(start.distance(s.pos) > 170.);
    }

    #[test]
    fn surface_survey_turns_toward_visible_green_land_and_leaves_sand() {
        let (mut s, _) = fixture();
        let w = Dunes {
            grass_x: 23,
            ..Default::default()
        };
        let mut f = Forage::default();
        for heading in [89, 90] {
            let p = f.frontier(&s, &w, heading, 16., None).unwrap();
            assert!(p.x > s.feet().x + 10, "{p:?}");
            s.pos = p.bottom_center();
        }
        assert!(s.feet().x >= w.grass_x);
    }

    #[test]
    fn suspended_wet_unloaded_and_deep_sand_never_authorize_a_route() {
        let (mut s, _) = fixture();
        s.entities.push(entity("cow", 42, 3));
        for base in [
            None,
            Some("air"),
            Some("water"),
            Some("lava"),
            Some("gravel"),
            Some("magma_block"),
            Some("oak_leaves"),
        ] {
            let w = Dunes {
                base,
                ..Default::default()
            };
            assert!(!safe(&w, s.feet()), "{base:?}");
            assert!(Forage::default().frontier(&s, &w, 89, 16., None).is_none());
            assert!(hunt(&s, &w, false, false).is_none());
        }
        assert!(!safe(
            &Dunes {
                depth: 13,
                ..Default::default()
            },
            s.feet()
        ));
        assert!(safe(
            &Dunes {
                depth: 12,
                ..Default::default()
            },
            s.feet()
        ));
        let w = Dunes {
            collapse: Some(2),
            ..Default::default()
        };
        assert!(safe(&w, s.feet()));
        assert!(safe(&w, s.feet().offset(16, 0, 0)));
        assert!(Forage::default().frontier(&s, &w, 89, 16., None).is_none());
        assert!(!approach(&s, &w, s.entities[0].pos));
    }

    #[test]
    fn narrow_supported_dune_uses_a_shorter_leg_without_crossing_a_void() {
        let (s, _) = fixture();
        let w = Dunes {
            collapse: Some(6),
            ..Default::default()
        };
        let p = Forage::default().frontier(&s, &w, 89, 16., None).unwrap();
        assert!(p.x.abs().max(p.z.abs()) < 6);
        assert_ne!(p, s.feet());
    }

    #[test]
    fn revisiting_an_empty_patch_changes_bearing_and_follows_distant_herds() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        for heading in 1..=8 {
            let p = f.frontier(&s, &w, heading, 16., None).unwrap();
            assert!(f.surveys.iter().all(|q| q.dist_sqr(p) > 10 * 10));
            s.pos = p.bottom_center();
        }
        let (mut s, w) = fixture();
        s.entities = vec![entity("cow", 53, -54)];
        let mut f = Forage::default();
        let p = f.frontier(&s, &w, 1, 16., None).unwrap();
        assert!(p.x < -12, "{p:?}");
        assert!(f.next(&s, &w).is_none());
        assert_ne!(f.frontier(&s, &w, 1, 16., None), Some(p));
        assert!(f.frontier(&s, &w, 1, 16., Some(s.feet().up())).is_none());
        s.dimension = "minecraft:the_nether".into();
        assert!(f.frontier(&s, &w, 1, 16., None).is_none());
    }

    #[test]
    fn fresh_drop_around_tree_uses_a_safe_detour_and_avoids_player_loot() {
        let (mut s, mut w) = fixture();
        let mut f = Forage::default();
        s.entities = vec![entity("cow", 3, 4)];
        assert_eq!(f.next(&s, &w).unwrap().0, "combat.start_entity");
        s.entities = vec![entity("item", 7, 5)];
        w.set(BlockPos::new(2, 64, 0), "oak_log");
        w.set(BlockPos::new(2, 65, 0), "oak_log");
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(5));
        assert_eq!(args.b("allowBreak"), Some(false));
        s.entities.push(EntityInfo {
            is_player: true,
            ..entity("player", 25, 6)
        });
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn berry_aim_needs_a_second_observation_before_the_click() {
        let (mut s, mut w) = fixture();
        let p = BlockPos::new(2, 64, 0);
        w.set(p, "sweet_berry_bush[age=3]");
        let mut f = Forage::default();
        for _ in 0..3 {
            assert_eq!(f.next(&s, &w).unwrap().0, "world.use_block");
            s.tick += 10;
        }
        assert!(f.next(&s, &w).is_none());
        w.set(p, "sweet_berry_bush[age=1]");
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn weak_player_can_pick_in_reach_but_does_not_pursue_food() {
        let (mut s, mut w) = fixture();
        s.entities = vec![entity("cow", 4, -4)];
        w.set(s.feet().offset(13, 0, 0), "sweet_berry_bush[age=2]");
        let (tool, args) = decision(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(11));
        s.health = 4.;
        assert!(decision(&s, &w).is_none());
        w.set(s.feet().offset(2, 0, 0), "sweet_berry_bush[age=2]");
        assert_eq!(decision(&s, &w).unwrap().0, "world.use_block");
    }

    #[test]
    fn tree_scout_ignores_unrequested_wood_and_stops_beside_requested_trunk() {
        let (mut s, mut w) = fixture();
        let mut f = Forage::default();
        for y in 64..69 {
            w.set(BlockPos::new(-8, y, 0), "poplar_log");
            w.set(BlockPos::new(36, y, 0), "oak_log");
        }
        for _ in 0..3 {
            let p = f.tree_waypoint(&s, &w, &["oak_log"], 16., None).unwrap();
            assert!((1..=16).contains(&(p.x - s.feet().x)));
            assert!(safe(&w, p));
            s.pos = p.bottom_center();
        }
        assert!((34..36).contains(&s.feet().x));
        assert!(f.tree_waypoint(&s, &w, &["oak_log"], 16., None).is_none());
    }

    #[test]
    fn canopy_needs_visibility_loaded_ground_and_a_complete_dry_route() {
        let (s, mut w) = fixture();
        let scout = |w: &GridWorld| Forage::default().tree_waypoint(&s, w, &["oak_log"], 16., None);
        w.set(BlockPos::new(28, 68, 0), "oak_leaves");
        assert!(scout(&w).is_some_and(|p| p.x >= 14));
        w.limit = 24;
        assert_eq!(scout(&w), None);
        w.limit = 32;
        for y in 64..70 {
            w.set(BlockPos::new(8, y, 0), "stone");
        }
        assert_eq!(scout(&w), None);
        w.blocks.clear();
        w.set(BlockPos::new(28, 68, 0), "oak_leaves");
        for z in -32..=32 {
            for x in 19..=22 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        assert_eq!(scout(&w), None);
    }

    // Travel around three sides of a clearing, then face back into its
    // surveyed center. Every old stop lies beyond the local revisit radius.
    fn empty_clearing(s: &mut Snapshot, w: &GridWorld, dx: i32, dz: i32) -> Forage {
        let mut f = Forage::default();
        s.food = 20;
        let origin = s.feet();
        for (x, z) in [(0,-48), (24,-48), (48,-24), (48,24), (24,48), (0,48), (0,0)] {
            s.tick += 100;
            s.pos = origin.offset(x * dx - z * dz, 0, x * dz + z * dx).bottom_center();
            assert!(f.next(s, w).is_none());
            assert_eq!(f.food_miss, Some(s.tick));
            f.record_survey(s);
            f.missed_food(s);
        }
        f.bearing = Some(Vec3::new(dx as f64, 0., dz as f64));
        f
    }

    #[test]
    fn hungry_dune_survey_leaves_an_empty_shore_but_keeps_real_food() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = fixture();
            let f = s.feet();
            let at = |a, b| f.offset(dx * a - dz * b, 0, dz * a + dx * b);
            for x in -25..=25 {
                for z in -25..=25 {
                    let q = at(x, z);
                    w.set(q.down(), if z >= 10 { "water" } else { "sand" });
                    w.set(q.down().down(), "sandstone");
                }
            }
            // Seven isolated grass blocks just inland from the water.
            // They are visible, but inside the last unsuccessful circuit.
            for z in -3..=3 {
                w.set(at(16, z).down(), "grass_block");
            }
            let mut scout = empty_clearing(&mut s, &w, dx, dz);
            scout.allow_kitchen = true;
            s.food = 10;
            s.tick += 70;
            assert!(scout.next(&s, &w).is_none());
            let q = scout.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(safe(&w, q) && q.x * dx + q.z * dz <= -12, "{dx} {dz} {q:?}");
            assert_eq!(scout.empty_ground.back(), Some(&(s.tick, f)));

            // A visible food marker in that same patch still wins on a
            // fresh observation. It authorizes only a verified approach.
            w.set(at(20, 0), "hay_block");
            s.tick += 70;
            assert!(scout.next(&s, &w).is_none());
            let q = scout.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(safe(&w, q) && q.x * dx + q.z * dz >= 12, "{dx} {dz} {q:?}");
            let mut cow = entity("cow", 25, 0);
            cow.pos = at(4, 0).bottom_center();
            s.entities.push(cow);
            s.tick += 1;
            assert!(scout.next(&s, &w).is_some());
            assert_eq!(scout.food_miss, None);
        }
    }

    #[test]
    fn long_resource_survey_leaves_parallel_tracks_and_keeps_moving_outward() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,w) = fixture();
            s.food = 18;
            let f = s.feet();
            let at = |a,b| f.offset(dx*a-dz*b,0,dz*a+dx*b);
            let mut scout = Forage::default();
            // The empty center is outside the old 24-block circle of each
            // stance. A downhill detour left the heading facing a herd.
            for (x,z) in [(0,-44),(18,-44),(36,-36),(42,-18),(42,0),(42,18),
                (36,36),(18,44),(0,44)] {
                s.tick += 80;
                s.pos = at(x,z).bottom_center();
                scout.record_survey(&s);
                scout.missed_surface(&s);
            }
            let mut cow = entity("cow",53,0);
            cow.pos = at(30,0).bottom_center();
            s.entities.push(cow);
            s.pos = f.bottom_center();
            scout.bearing = Some(Vec3::new(dx as f64,0.,dz as f64));
            for i in 0..4 {
                s.tick += 90;
                let p = scout.frontier(&s,&w,i,16.,None).unwrap();
                let gain = (p.x-s.feet().x)*dx+(p.z-s.feet().z)*dz;
                assert!(gain <= -10,"leg {i} from {:?} to {p:?}",s.feet());
                s.pos=p.bottom_center();
            }
            // Explicit food orders still follow live observations.
            s.pos=f.bottom_center();
            s.tick+=1;
            scout.food_miss=Some(s.tick);
            let p=scout.frontier(&s,&w,5,16.,None).unwrap();
            assert!((p.x-f.x)*dx+(p.z-f.z)*dz>=10,"{p:?}");
        }
    }

    #[test]
    fn surface_memory_needs_distinct_observations_and_expires_after_interruptions() {
        let (mut s,_) = fixture();
        let mut scout=Forage::default();
        for i in 0..64 {
            s.tick+=50;
            s.pos.x=if i%2==0 {0.5} else {16.5};
            scout.missed_surface(&s);
        }
        assert_eq!(scout.empty_surface.len(),2);
        for _ in 0..40 {
            s.tick+=50;
            s.pos.z+=12.;
            scout.missed_surface(&s);
        }
        assert_eq!(scout.empty_surface.len(),32);
        assert!(Forage::empty_boundary(&s,&scout.empty_surface).is_some());
        s.tick+=1300;
        scout.missed_surface(&s);
        assert_eq!(scout.empty_surface.len(),1);
        s.pos.z-=100.;
        scout.missed_surface(&s);
        assert_eq!(scout.empty_surface.len(),1);
        s.tick=1;
        scout.missed_surface(&s);
        assert_eq!(scout.empty_surface.len(),1);
        s.dead=true;
        scout.observe(&s);
        assert!(scout.empty_surface.is_empty());
    }

    #[test]
    fn prolonged_empty_search_leaves_a_loop_on_all_four_bearings() {
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let (mut s, w) = fixture();
            let mut f = empty_clearing(&mut s, &w, dx, dz);
            let p = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(p.x * dx + p.z * dz <= -12, "{dx} {dz} {p:?}");
        }
    }

    #[test]
    fn repeated_missed_meals_stop_steering_back_to_the_same_bank() {
        for sign in [-1,1] {
            let (mut s,mut w)=fixture();
            let mut f=empty_clearing(&mut s,&w,sign,0);
            f.allow_kitchen=true;
            s.food=12;
            let origin=s.feet();
            s.entities.push(entity("cow",5,6*sign));
            let at=s.entities[0].pos;
            assert!(!f.spent_pasture(&s,at));
            s.tick+=100;
            s.pos=origin.offset(10*sign,0,0).bottom_center();
            f.missed_food(&s);
            s.pos=origin.bottom_center();
            s.tick+=100;
            for z in -40..=40 {
                for x in 2..=4 { w.set(origin.offset(x*sign,-1,z),"lava"); }
            }
            assert!(f.next(&s,&w).is_none());
            assert!(f.spent_pasture(&s,at));
            let q=f.frontier(&s,&w,0,16.,None).unwrap();
            assert!(q.x*sign<=-12,"{q:?}");
            w.blocks.clear();
            s.tick+=1;
            assert!(f.next(&s,&w).is_some());
            s.tick+=1200;
            assert!(!f.spent_pasture(&s,at));
        }
    }

    #[test]
    fn wounded_food_misses_escape_the_same_loop_even_with_an_unusable_herd() {
        for sign in [-1, 1] {
            let (mut s, mut w) = fixture();
            let mut f = empty_clearing(&mut s, &w, sign, 0);
            f.allow_kitchen = true;
            s.tick += 100;
            s.health = 5.41;
            s.food = 10;
            // A cow just beyond a gap is visible but not a safe meal.
            s.entities.push(entity("cow", 5, 6 * sign));
            w.set(s.feet().offset(3 * sign, -1, 0), "air");
            assert!(f.next(&s, &w).is_none());
            assert_eq!(f.food_miss, Some(s.tick));
            let q = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(q.x * sign <= -12, "{q:?}");
            assert!(Forage::empty_boundary(&s, &f.empty_ground).is_some());
            // Close-range authorization is never suppressed by this memory.
            w.blocks.clear();
            s.tick += 1;
            assert!(f.hunt_available(&s, &w));
            assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
            assert!(f.food_miss.is_none());
        }
    }

    #[test]
    fn hungry_walk_avoids_repeated_descent_into_a_high_rock_gallery() {
        for sign in [-1, 1] {
            let (mut s, mut w) = fixture();
            s.health = 5.41;
            let mut f = Forage::default();
            f.record_survey(&s);
            f.bearing = Some(Vec3::new(sign as f64, 0., 0.));
            for x in 2..=20 {
                for z in -20..=20 {
                    w.set(BlockPos::new(x * sign, 63, z), "air");
                    w.set(BlockPos::new(x * sign, 74, z), "stone");
                }
            }
            assert!(f.next(&s, &w).is_none());
            let q = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert_eq!(q.y, 64, "{q:?}");
            assert!(q.x * sign <= 1 && q.dist_sqr(s.feet()) >= 100);
        }
    }

    #[test]
    fn empty_coverage_yields_to_live_food_and_never_requires_a_dangerous_exit() {
        let (mut s, mut w) = fixture();
        let mut f = empty_clearing(&mut s, &w, 1, 0);
        s.entities.push(entity("cow", 25, 53));
        assert!(f.frontier(&s, &w, 0, 16., None).unwrap().x > 10);
        s.entities.clear();
        let mut f = empty_clearing(&mut s, &w, 1, 0);
        for z in -40..=40 { w.set(BlockPos::new(-2, 63, z), "lava"); }
        assert!(f.frontier(&s, &w, 0, 16., None).is_none_or(|q| q.x > -2));
        s.tick += 1;
        assert!(Forage::empty_boundary(&s, &f.empty_ground).is_none()); // another job's survey
        s.inventory[0] = Some(Item::new("bread", 1));
        let _ = f.next(&s, &w);
        assert!(f.empty_ground.is_empty());
    }

    #[test]
    fn stale_or_stationary_food_observations_do_not_drive_departure() {
        let (mut s, w) = fixture();
        let mut f = empty_clearing(&mut s, &w, 1, 0);
        assert!(Forage::empty_boundary(&s, &f.empty_ground).is_some());
        s.tick += 2400;
        for _ in 0..10 {
            f.missed_food(&s);
            s.tick += 1;
        }
        assert_eq!(f.empty_ground.len(), 1);
        s.dead = true;
        f.observe(&s);
        assert!(f.empty_ground.is_empty());
    }

    #[test]
    fn interrupted_grassland_leg_keeps_its_bearing() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        let first = f.frontier(&s, &w, 0, 16., None).unwrap();
        // Rounding radial samples can favor a diagonal on flat ground.
        // Interrupt the actual leg, then supply a conflicting heading.
        let outbound = first.bottom_center().sub(s.pos).normalize();
        s.pos = s.pos.add(outbound.scale(6.)).block().bottom_center();
        assert!(s.feet().dist_sqr(first) > 4);
        let next = f.frontier(&s, &w, 4, 16., None).unwrap();
        let resumed = next.bottom_center().sub(s.pos);
        assert!(resumed.dot(outbound) > 14., "{first:?} {next:?}");
        assert!(resumed.normalize().dot(outbound) > 0.98, "{first:?} {next:?}");
    }

    #[test]
    fn short_loaded_bank_between_samples_needs_continuous_footing() {
        let (s, mut w) = fixture();
        w.limit = 4;
        w.ground = 50;
        for x in 0..=4 {
            w.set(s.feet().offset(x, -1, 0), "grass_block");
        }
        let leg = |w: &GridWorld| Forage::default().frontier(&s, w, 0, 16., None);
        assert_eq!(leg(&w), Some(s.feet().offset(4, 0, 0)));
        w.set(s.feet().offset(2, -1, 0), "lava");
        assert_eq!(leg(&w), None);
    }

    #[test]
    fn deep_cavern_requires_an_actual_climb_even_with_high_ceiling() {
        let (mut s, mut w) = fixture();
        w.ground = 10;
        s.pos.y = 10.;
        let mut f = Forage::default();
        assert_eq!(f.frontier(&s, &w, 1, 16., None), None);
        let step = s.feet().offset(3, 0, 1);
        w.set(step, "stone");
        assert_eq!(f.frontier(&s, &w, 2, 16., None), Some(step.up()));
    }

    #[test]
    fn temporary_herd_detour_does_not_replace_the_outbound_bearing() {
        let (mut s, w) = fixture();
        let mut f = Forage::default();
        let first = f.frontier(&s, &w, 0, 16., None).unwrap();
        s.pos = first.bottom_center();
        let mut cow = entity("cow", 3, first.x);
        cow.pos = s.pos.add(Vec3::new(0., 0., 50.));
        s.entities.push(cow);
        let side = f.frontier(&s, &w, 1, 16., None).unwrap();
        assert!(side.z > first.z + 10);
        s.entities.clear();
        s.pos = side.bottom_center();
        let resumed = f.frontier(&s, &w, 2, 16., None).unwrap();
        assert!(resumed.x > side.x + 12, "{first:?} {side:?} {resumed:?}");
    }

    #[test]
    fn no_scan_outside_a_live_world() {
        struct Forbidden;
        impl BlockView for Forbidden {
            fn block(&self, _: BlockPos) -> Option<crate::blocks::BlockInfo> {
                panic!("unexpected world scan")
            }
        }
        let (mut s, _) = fixture();
        s.dead = true;
        assert!(Forage::default().next(&s, &Forbidden).is_none());
        s.dead = false;
        s.in_world = false;
        assert!(Forage::default().next(&s, &Forbidden).is_none());
    }
}
