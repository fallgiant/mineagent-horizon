//! Small, local opportunities during a Nether pearl hunt. No vein search,
//! container access or smelting. Count only ordinary inventory and actual gains.
use crate::{
    Json,
    blocks::{BlockInfo, BlockView, Fluid},
    geom::{Aabb, BlockPos},
    interact, inventory,
    snapshot::{Crosshair, Item, Snapshot},
    workshop,
};

mod protection;
pub(crate) use protection::{danger, retreat, retreat_safe, safe_pin};

type Step = (String, Json);
const ARMOR: [&str; 4] = [
    "golden_boots",
    "golden_leggings",
    "golden_chestplate",
    "golden_helmet",
];
const INGOT: &str = "gold_ingot";
const NUGGET: &str = "gold_nugget";
const BLOCK: &str = "gold_block";

fn stock(s: &Snapshot, id: &str) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short() == id)
        .map(|i| i.count)
        .sum()
}

fn usable(i: &Item) -> bool {
    i.count == 1 && i.durability_left().is_none_or(|d| d > 3)
}

fn wearing(s: &Snapshot) -> bool {
    ARMOR.iter().enumerate().any(|(i, id)| {
        s.item(36 + i)
            .is_some_and(|it| it.short() == *id && usable(it))
    })
}

fn calm(s: &Snapshot) -> bool {
    s.in_world
        && matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
        && !s.dead
        && s.on_ground
        && s.pos.is_finite()
        && !s.in_lava
        && !s.on_fire
        && !s.in_water
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.hurt_time == 0
        && s.health >= 10.
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.targeting_me
                    || (e.hostile
                        && e.short_kind() != "piglin"
                        && e.pos.distance_sqr(s.pos) <= 100.))
        })
}

/// Recheck this same pin while mining. Keep the player on the current floor,
/// within pickup distance, and never open a cavity into unknown terrain.
pub(crate) fn safe_ore(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    ore_pin(s, w, p, false)
}

fn ore_pin(s: &Snapshot, w: &dyn BlockView, p: BlockPos, stairs: bool) -> bool {
    if !calm(s) || piglins_near(s, p) {
        return false;
    }
    let f = s.feet();
    if f.dist_sqr(p) > 2
        || (p.y < f.y
            && !(stairs
                && p.y == f.y - 1
                && w.block(p.down()).is_some_and(|b| b.full() && b.standable())
                && w.block(p.up()).is_some_and(|b| b.is_air())
                && w.block(p.up().up()).is_some_and(|b| b.is_air())
                && w.block(f.up().up()).is_some_and(|b| b.is_air())))
        || p.y > f.y + 1
        || p.x == f.x && p.z == f.z
        || Aabb::entity(s.pos, 0.6, 1.8).intersects(&Aabb::block(p))
        || !w.block(f.down()).is_some_and(|b| b.standable())
        || !interact::reachable(s, p)
        || interact::exposed_hit(w, s.eye(), p).is_none()
    {
        return false;
    }
    let Some(ore) = w
        .block(p)
        .filter(|b| b.id == "nether_gold_ore" && b.breakable())
    else {
        return false;
    };
    let Some(tool) = inventory::best_tool_for(s, &ore).and_then(|i| s.item(i)) else {
        return false;
    };
    if !tool.short().ends_with("_pickaxe")
        || tool.enchant("silk_touch") > 0
        || !workshop::can_accept(
            s,
            &Item::new(NUGGET, 6 * (1 + tool.enchant("fortune").min(3))),
        )
    {
        return false;
    }
    let mut exposed = false;
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let q = p.offset(dx, dy, dz);
                let Some(b) = w.block(q) else { return false };
                if suspect(&b)
                    || (q == p.down()
                        && !b.standable()
                        && !(b.is_air()
                            && w.block(q.down()).is_some_and(|floor| floor.standable())))
                {
                    return false;
                }
                exposed |= q.dist_sqr(p) == 1 && b.is_air();
            }
        }
    }
    exposed
}

fn piglins_near(s: &Snapshot, p: BlockPos) -> bool {
    s.entities.iter().any(|e| {
        e.alive
            && matches!(
                e.short_kind(),
                "piglin" | "piglin_brute" | "zombified_piglin"
            )
            && (e.pos.distance_sqr(s.pos) <= 24. * 24.
                || e.pos.distance_sqr(p.center()) <= 24. * 24.)
    })
}

fn visible_enderman(s: &Snapshot, w: &dyn BlockView) -> bool {
    s.entities.iter().any(|e| {
        e.short_kind() == "enderman"
            && e.alive
            && !e.is_player
            && !e.tamed
            && !e.custom_named
            && !e.uuid.trim().is_empty()
            && e.health.is_none_or(|hp| hp > 0.)
            && e.pos.distance_sqr(s.pos) <= 32. * 32.
            && crate::combat::line_of_sight(w, s.eye(), e.eye())
    })
}

fn suspect(b: &BlockInfo) -> bool {
    b.dangerous
        || b.unsafe_floor
        || b.fluid != Fluid::None
        || b.falls
        || b.avoid_break
        || b.id.contains("blackstone")
        || matches!(
            b.id.as_str(),
            "void_air" | "gold_block" | "nether_bricks" | "ancient_debris"
        )
}

// A level, two-high lane with solid shoulders. Inspect both ends of each
// cardinal step so walking back requires neither jumping nor building.
fn surface(w: &dyn BlockView, p: BlockPos) -> bool {
    for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
        let q = p.offset(x, 0, z);
        for cell in [q.down(), q, q.up()] {
            let Some(b) = w.block(cell) else { return false };
            if suspect(&b)
                || (cell == q.down() && !(b.full() && b.standable()))
                || (cell != q.down() && x == 0 && z == 0 && !b.is_air())
            {
                return false;
            }
        }
    }
    true
}

// Blackstone near a *cut* is still forbidden by ore_pin. A dry aisle
// on top of intact masonry, however, can run alongside a two-high seam.
// Restrict the walking exception to the exposed upper row. Every step
// and the eventual pin must independently pass the live threat checks.
fn approach_surface(s: &Snapshot, w: &dyn BlockView, p: BlockPos, ore: BlockPos) -> bool {
    if surface(w, p) {
        return true;
    }
    if !s.integrated
        || s.creative
        || !wearing(s)
        || s.health < 16.
        || s.food < 14
        || s.damage_taken > 0.
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.gliding
        || s.inventory_pending
        || ore.y != p.y + 1
        || !w
            .block(ore.down())
            .is_some_and(|b| b.id == "nether_gold_ore")
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.fuse_lit
                        || e.targeting_me
                        || e.hostile && e.pos.distance_sqr(p.center()) <= 144.)
        })
    {
        return false;
    }
    for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
        let q = p.offset(x, 0, z);
        if !w.block(q.down()).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.falls
                && !b.avoid_break
                && !b.dangerous
                && !b.unsafe_floor
                && b.fluid == Fluid::None
                && matches!(
                    b.id.as_str(),
                    "polished_blackstone_bricks" | "netherrack" | "basalt"
                )
        }) {
            return false;
        }
        for v in [q, q.up()] {
            if !w.block(v).is_some_and(|b| {
                b.is_air()
                    || q != p
                        && b.full()
                        && !b.falls
                        && !b.avoid_break
                        && !b.dangerous
                        && !b.unsafe_floor
                        && b.fluid == Fluid::None
                        && matches!(
                            b.id.as_str(),
                            "blackstone" | "netherrack" | "basalt" | "nether_gold_ore"
                        )
            }) {
                return false;
            }
        }
    }
    true
}

const MAX_STEPS: i32 = 8;

// Validate the whole approach, but authorize only the next step. The sight
// ray is for observation only. Actual mining always uses safe_ore at reach.
fn approach(s: &Snapshot, w: &dyn BlockView, plan: &Json, p: BlockPos) -> Option<BlockPos> {
    if piglins_near(s, p)
        || !approach_surface(s, w, s.feet(), p)
        || !interact::clear_pick_in_reach(w, s.eye(), p, p.center(), 10.)
    {
        return None;
    }
    let mut stance = s.clone();
    let mut first = None;
    for _ in 0..MAX_STEPS {
        let f = stance.feet();
        let (dx, dz) = (p.x - f.x, p.z - f.z);
        if dx.abs() + dz.abs() <= 1 {
            return None;
        }
        let mut axes = [(dx.signum(), 0), (0, dz.signum())];
        if dz.abs() > dx.abs() {
            axes.swap(0, 1);
        }
        let q = axes
            .into_iter()
            .map(|(x, z)| f.offset(x, 0, z))
            .find(|&q| {
                if q == f || !approach_surface(s, w, q, p) {
                    return false;
                }
                stance.pos = q.bottom_center();
                calm(&stance)
                    && !piglins_near(&stance, p)
                    && interact::clear_pick_in_reach(w, stance.eye(), p, p.center(), 10.)
            })?;
        first.get_or_insert(q);
        if safe_ore(&stance, w, p) {
            return first.filter(|_| table(&stance, w, plan));
        }
    }
    None
}

struct Approach {
    ore: BlockPos,
    expected: BlockPos,
    until: u64,
}

fn walk(q: BlockPos) -> Step {
    (
        "baritone.goto".into(),
        Json::obj()
            .with("x", q.x)
            .with("y", q.y)
            .with("z", q.z)
            .with("allowBreak", false)
            .with("allowPlace", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("allowSprint", false)
            .with("avoidHostiles", true)
            .with("maxFall", 0),
    )
}

struct Drop {
    floor: bool,
    ore: BlockPos,
    old: Vec<i32>,
    before: u32,
    steps: u8,
}

impl Drop {
    // A drop can lodge behind an upper seam or rest atop a lower seam.
    // The item itself never authorizes mining. Only a second exposed
    // gold block, under the same active resource goal, can be a fresh pin.
    fn open_seam(&self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<BlockPos> {
        let f = s.feet();
        let p = self.ore;
        let base = BlockPos::new(p.x, f.y, p.z);
        let other = if p == base { p.up() } else { base };
        if self.floor
            || self.steps != 0
            || !(f.y..=f.y + 1).contains(&p.y)
            || base.dist_sqr(f) != 1
            || plan.s("kind") != Some("pearls")
            || plan.b("freshWorld") != Some(true)
            || plan.b("allowBreak") != Some(true)
            || s.count("ender_pearl") as i64 >= plan.i("required").unwrap_or(14)
            || visible_enderman(s, w)
            || !w.block(p)?.is_air()
            || !w.block(base.down())?.standable()
            || !surface(w, f)
            || !safe_ore(s, w, other)
            || !table(s, w, plan)
            || s.entities
                .iter()
                .any(|e| e.is_player && e.pos.distance(p.center()) < 5.)
        {
            return None;
        }
        let beyond = base.offset(p.x - f.x, 0, p.z - f.z);
        s.entities
            .iter()
            .any(|e| {
                e.alive
                    && e.short_kind() == "item"
                    && !self.old.contains(&e.id)
                    && [p, beyond, base].contains(&e.pos.block())
                    && e.pos.distance(p.center()) < 2.1
                    && e.pos.distance(s.pos) < 3.5
            })
            .then_some(other)
    }

    // A mined item can fly past the pickup radius. Only follow a fresh
    // entity at this pin, never count the entity itself as inventory.
    fn recover(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if self.floor {
            return self.floor_pickup(s, w);
        }
        let f = s.feet();
        if self.steps >= 2
            || !surface(w, f)
            || piglins_near(s, self.ore)
            || !w.block(self.ore)?.is_air()
            || s.entities
                .iter()
                .any(|e| e.is_player && e.pos.distance(self.ore.center()) < 5.)
        {
            return None;
        }
        let item = s
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && e.short_kind() == "item"
                    && !self.old.contains(&e.id)
                    && e.pos.distance(self.ore.center()) < 2.1
                    && e.pos.distance(s.pos) < 3.5
                    && e.pos.block().y == f.y
                    && crate::combat::line_of_sight(w, s.eye(), e.pos)
            })
            .min_by(|a, b| {
                a.pos
                    .distance(self.ore.center())
                    .total_cmp(&b.pos.distance(self.ore.center()))
            })?;
        let q = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .map(|(x, z)| f.offset(x, 0, z))
            .filter(|&q| {
                q.dist_sqr(item.pos.block()) < f.dist_sqr(item.pos.block())
                    && surface(w, q)
                    && !piglins_near(s, q)
            })
            .min_by_key(|q| q.dist_sqr(item.pos.block()))?;
        self.steps += 1;
        Some(walk(q))
    }
}

enum Expect {
    Pickup(Drop),
    Equipped,
    Stock(&'static str, u32),
}

#[derive(Default)]
pub(crate) struct Gold {
    pending: Option<(Expect, u64)>,
    equips: u8,
    crafts: u8,
    ores: u8,
    approach: Option<Approach>,
    walks: u8,
    failures: u8,
    retry_after: u64,
    defense_walks: u8,
    next_probe: u64,
}

fn table(s: &Snapshot, w: &dyn BlockView, plan: &Json) -> bool {
    if let Some(p) = interact::nearest_block(s, w, "crafting_table", 5) {
        return interact::exposed_hit(w, s.eye(), p).is_some();
    }
    plan.b("allowPlace") == Some(true)
        && plan.b("allowBreak") == Some(true)
        && stock(s, "crafting_table") > 0
        && workshop::station_site(s, w, &[]).is_some()
}

fn inert(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "netherrack" | "basalt" | "blackstone" | "nether_gold_ore" | "stone"
        )
    })
}

fn replaceable(s: &Snapshot, slot: usize) -> bool {
    s.item(slot)
        .is_none_or(|i| i.enchant("binding_curse") == 0 && i.short() != "elytra")
}

impl Gold {
    fn craft(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        plan: &Json,
        output: &'static str,
    ) -> Option<Step> {
        if self.crafts >= 12 {
            return None;
        }
        // Match the recipe the workshop will actually choose. In particular,
        // never recycle enchanted armor or tools to obtain nuggets.
        let r = workshop::find_recipe(s, output)?;
        let (source, n, gain) = match (output, r.result_count) {
            (INGOT, 9) => (BLOCK, 1, 9),
            (INGOT, 1) => (NUGGET, 9, 1),
            ("golden_boots", 1) => (INGOT, 4, 1),
            (BLOCK, 1) => (INGOT, 9, 1),
            _ => return None,
        };
        if stock(s, source) < n
            || r.ingredients.len() != n as usize
            || !r.ingredients.iter().all(|cell| {
                cell.len() == 1 && inventory::normalize(&cell[0]) == inventory::normalize(source)
            })
            || (!r.fits_2x2() && !table(s, w, plan))
        {
            return None;
        }
        let count = if source == NUGGET {
            (stock(s, NUGGET) / 9).min(9)
        } else {
            gain
        };
        if !workshop::can_accept(s, &Item::new(output, count)) {
            return None;
        }
        self.crafts += 1;
        self.pending = Some((Expect::Stock(output, stock(s, output) + count), s.tick + 12));
        Some((
            "crafting.craft".into(),
            Json::obj()
                .with("item", inventory::normalize(output))
                .with("count", count)
                .with("autoCraftingTable", true)
                .with("cleanupPlacedTable", true)
                .with("closeAfter", true),
        ))
    }

    pub(crate) fn next(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        let previous = self.approach.take();
        let defense = plan.s("kind") == Some("fortress") && protection::authorized(s, plan);
        if !defense && plan.s("kind") != Some("pearls") || !calm(s) {
            return None;
        }
        let armored = wearing(s);
        if let Some((expected, deadline)) = &mut self.pending {
            let verified = match expected {
                Expect::Pickup(drop) => stock(s, NUGGET) > drop.before,
                Expect::Equipped => armored,
                Expect::Stock(id, count) => stock(s, id) >= *count,
            };
            if !verified {
                if s.tick < *deadline {
                    if let Expect::Pickup(drop) = expected {
                        if let Some(step) = drop.recover(s, w) {
                            return Some(step);
                        }
                        // Allow ordinary pickup first. Keep the original
                        // entity baseline through the second verified cut.
                        if self.ores < 24
                            && deadline.saturating_sub(s.tick) <= 40
                            && let Some(next) = drop.open_seam(s, w, plan)
                        {
                            self.ores += 1;
                            drop.ore = next;
                            *deadline = s.tick + 72;
                            return Self::pin(next);
                        }
                    }
                    return Some(("game.get_state".into(), Json::obj()));
                }
                self.failures += 1;
                self.retry_after = s.tick + 200;
            }
            self.pending = None;
        }
        if defense && armored || self.failures >= 3 || s.tick < self.retry_after {
            return None;
        }
        let ingots = stock(s, INGOT);
        if !armored {
            let piece = ARMOR
                .iter()
                .enumerate()
                .filter(|(i, id)| {
                    replaceable(s, 36 + i)
                        && stock(s, id) > 0
                        && s.inventory
                            .iter()
                            .take(36)
                            .flatten()
                            .filter(|it| it.short() == **id)
                            .all(|it| it.enchant("binding_curse") == 0 && usable(it))
                })
                .min_by_key(|(i, _)| {
                    s.item(36 + i)
                        .map_or(0, |it| inventory::armor_points(&it.id) + 1)
                });
            if let Some((_, &id)) = piece {
                if self.equips >= 12 {
                    return None;
                }
                self.equips += 1;
                let args = Json::obj().with("item", id);
                if !s.held().is_some_and(|i| i.short() == id) {
                    return Some(("inventory.ensure_hotbar".into(), args));
                }
                // A use click on a container or mob can have side effects.
                if s.crosshair.as_ref().is_some_and(|hit| match hit {
                    Crosshair::Entity { .. } => true,
                    Crosshair::Block { pos, .. } => !inert(w, *pos),
                }) {
                    // The ceiling may be within reach in tunnels. Prefer the
                    // known solid floor, and recheck the actual ray next tick.
                    let look = if inert(w, s.feet().down()) && s.pitch < 89. {
                        Json::obj().with("pitch", 90.)
                    } else {
                        Json::obj().with("pitch", 0.).with("yaw", s.yaw + 90.)
                    };
                    return Some(("player.look".into(), look));
                }
                self.pending = Some((Expect::Equipped, s.tick + 8));
                return Some(("player.use_item".into(), args));
            }
            if ingots >= 4 && replaceable(s, 36) && stock(s, "golden_boots") == 0 {
                return self.craft(s, w, plan, "golden_boots");
            }
        }
        // Pack only genuine surplus when a partial block stack can absorb
        // the result and a loose stack can be freed. Never cycle last ingots.
        if armored
            && ingots >= 25
            && !s.inventory.iter().take(36).any(Option::is_none)
            && s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| i.short() == "ender_pearl")
                .map(|i| 16u32.saturating_sub(i.count))
                .sum::<u32>()
                < 4
            && s.inventory
                .iter()
                .take(36)
                .flatten()
                .find(|i| i.short() == INGOT)
                .is_some_and(|i| i.count <= 9)
        {
            return self.craft(s, w, plan, BLOCK);
        }
        if ingots >= if armored { 1 } else { 4 } {
            return None;
        }
        // A private table costs placement and recovery on every batch.
        // Avoid four separate setups for four ingots on a protection stop.
        if stock(s, BLOCK) > 0 || stock(s, NUGGET) >= if defense { 9 * (4 - ingots) } else { 9 } {
            return self.craft(s, w, plan, INGOT);
        }
        if self.ores >= 24
            || plan.b("freshWorld") != Some(true)
            || plan.b("allowBreak") != Some(true)
        {
            return None;
        }
        if (!defense
            && (s.count("ender_pearl") as i64 >= plan.i("required").unwrap_or(14)
                || visible_enderman(s, w)))
            || !s.recipes.iter().any(|r| {
                inventory::normalize(&r.result) == "minecraft:gold_ingot"
                    && r.result_count == 1
                    && r.ingredients.len() == 9
                    && r.ingredients.iter().all(|cell| {
                        cell.len() == 1 && inventory::normalize(&cell[0]) == "minecraft:gold_nugget"
                    })
            })
        {
            return None;
        }
        if defense {
            return self.protect_ore(s, w, plan);
        }
        let f = s.feet();
        let mut targets = Vec::new();
        if let Some(pin) = &previous {
            if pin.expected != f
                || s.tick >= pin.until
                || !approach_surface(s, w, f, pin.ore)
                || !w.block(pin.ore).is_some_and(|b| b.id == "nether_gold_ore")
            {
                self.retry_after = s.tick + 100;
                return None;
            }
            targets.push(pin.ore);
        } else {
            let radius = MAX_STEPS + 1;
            for x in -radius..=radius {
                for z in -radius..=radius {
                    let d = x.abs() + z.abs();
                    if !(1..=radius).contains(&d) {
                        continue;
                    }
                    for y in 0..=1 {
                        let p = f.offset(x, y, z);
                        if w.block(p).is_some_and(|b| b.id == "nether_gold_ore") {
                            targets.push(p);
                        }
                    }
                }
            }
            targets.sort_by_key(|p| (p.x - f.x).abs() + (p.z - f.z).abs());
        }
        let mut selected = None;
        for p in targets.into_iter().take(12) {
            if safe_ore(s, w, p) && table(s, w, plan) {
                selected = Some(p);
                break;
            }
            if self.walks < 24
                && let Some(q) = approach(s, w, plan, p)
            {
                self.walks += 1;
                self.approach = Some(Approach {
                    ore: p,
                    expected: q,
                    until: previous.as_ref().map_or(s.tick + 240, |a| a.until),
                });
                return Some(walk(q));
            }
        }
        self.mine(s, selected?)
    }

    fn mine(&mut self, s: &Snapshot, p: BlockPos) -> Option<Step> {
        self.ores += 1;
        self.pending = Some((
            Expect::Pickup(Drop {
                floor: p.y < s.feet().y,
                ore: p,
                old: s
                    .entities
                    .iter()
                    .filter(|e| e.short_kind() == "item")
                    .map(|e| e.id)
                    .collect(),
                before: stock(s, NUGGET),
                steps: 0,
            }),
            s.tick + 72,
        ));
        Self::pin(p)
    }

    fn pin(p: BlockPos) -> Option<Step> {
        Some((
            "baritone.mine".into(),
            Json::obj()
                .with("blocks", vec!["minecraft:nether_gold_ore"])
                .with("quantity", 1)
                .with("allowBreak", false)
                .with("observedAt", p.arr()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, RecipeInfo},
    };

    fn setup() -> (Snapshot, GridWorld, Json) {
        let mut w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.dimension = "minecraft:the_nether".into();
        let recipe = |out: &str, count, source: &str, n, width, height| RecipeInfo {
            id: format!("minecraft:{out}_from_{source}"),
            result: inventory::normalize(out),
            result_count: count,
            ingredients: vec![vec![inventory::normalize(source)]; n],
            width,
            height,
        };
        s.recipes = std::sync::Arc::new(vec![
            recipe(INGOT, 9, BLOCK, 1, 0, 0),
            recipe(INGOT, 1, NUGGET, 9, 3, 3),
            recipe("golden_boots", 1, INGOT, 4, 3, 2),
            recipe(BLOCK, 1, INGOT, 9, 3, 3),
        ]);
        w.set(s.feet().offset(-2, 0, 0), "crafting_table");
        let plan = Json::obj()
            .with("kind", "pearls")
            .with("freshWorld", true)
            .with("allowBreak", true);
        (s, w, plan)
    }

    #[test]
    fn protective_floor_vein_is_observed_reversible_and_never_a_barter_pin() {
        let (mut s, mut w, plan) = setup();
        s.integrated = true;
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        let target = s.feet().offset(3, -1, 0);
        w.set(target, "nether_gold_ore");
        let stage = plan.clone().with("kind", "fortress");
        let mut g = Gold::default();
        for x in 1..=2 {
            let (tool, args) = g.next(&s, &w, &stage).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("x"), Some(x));
            assert_eq!(args.i("y"), Some(64));
            s.pos.x += 1.;
        }
        assert!(!safe_ore(&s, &w, target));
        let (tool, args) = g.next(&s, &w, &stage).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&Json::from(target.arr())));
        assert!(safe_pin(&s, &w, target));
        w.set(target.down(), "air");
        assert!(!safe_pin(&s, &w, target));
        w.set(target.down(), "netherrack");
        w.set(target.offset(1, 0, 0), "lava");
        assert!(!safe_pin(&s, &w, target));
        w.set(target, "air");
        s.entities.push(EntityInfo {
            id: 42,
            kind: "item".into(),
            alive: true,
            pos: target.center(),
            ..Default::default()
        });
        assert_eq!(g.next(&s, &w, &stage).unwrap().0, "game.get_state");
        w.set(target.offset(1, 0, 0), "stone");
        let (tool, args) = g.next(&s, &w, &stage).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("y"), Some(63));
        assert_eq!(g.next(&s, &w, &stage).unwrap().0, "game.get_state");
    }

    #[test]
    fn boots_trip_respects_permissions_and_piglins_even_before_the_first_rod() {
        let (mut s, mut w, plan) = setup();
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "nether_gold_ore");
        let plan = plan.with("kind", "fortress");
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.integrated = true;
        for flag in ["allowBreak", "freshWorld"] {
            assert!(
                Gold::default()
                    .next(&s, &w, &plan.clone().with(flag, false))
                    .is_none()
            );
        }
        s.entities.push(EntityInfo {
            kind: "piglin".into(),
            pos: s.pos.add(Vec3::new(23., 0., 0.)),
            alive: true,
            ..Default::default()
        });
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.entities.clear();
        s.inventory[1] = Some(Item::new(NUGGET, 27));
        assert_eq!(
            Gold::default().next(&s, &w, &plan).unwrap().0,
            "baritone.mine"
        );
        s.inventory[1] = Some(Item::new(NUGGET, 36));
        let mut g = Gold::default();
        let args = g.next(&s, &w, &plan).unwrap().1;
        assert_eq!(args.i("count"), Some(4));
        s.inventory[1] = Some(Item::new(INGOT, 4));
        assert_eq!(
            g.next(&s, &w, &plan).unwrap().1.s("item"),
            Some("minecraft:golden_boots")
        );
        s.inventory[1] = Some(Item::new("golden_boots", 1));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "inventory.ensure_hotbar");
        s.inventory[36] = s.inventory[1].take();
        assert!(g.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn unpack_then_protect_then_yield_to_barter() {
        let (mut s, w, plan) = setup();
        s.inventory[1] = Some(Item::new(BLOCK, 1));
        let mut g = Gold::default();
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "crafting.craft");
        assert_eq!(args.i("count"), Some(9));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.inventory[1] = Some(Item::new(INGOT, 9));
        assert_eq!(
            g.next(&s, &w, &plan).unwrap().1.s("item"),
            Some("minecraft:golden_boots")
        );
        s.inventory[1] = Some(Item::new(INGOT, 5));
        s.inventory[18] = Some(Item::new("golden_boots", 1));
        s.inventory[36] = Some(Item::new("diamond_boots", 1));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "inventory.ensure_hotbar");
        s.inventory.swap(18, 0);
        s.crosshair = Some(Crosshair::Entity { id: 1 });
        let (tool, aim) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "player.look");
        assert_eq!(aim.f("pitch"), Some(90.));
        s.crosshair = None;
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "player.use_item");
        s.inventory.swap(0, 36);
        assert!(g.next(&s, &w, &plan).is_none());
        s.inventory.swap(0, 36);
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "player.use_item");
    }

    #[test]
    fn exact_recipe_and_accessible_table_only() {
        let (mut s, w, plan) = setup();
        s.inventory[2] = Some(Item::new(NUGGET, 19));
        assert!(
            Gold::default()
                .next(&s, &GridWorld::flat(), &plan)
                .is_none()
        );
        assert_eq!(
            Gold::default().next(&s, &w, &plan).unwrap().1.i("count"),
            Some(2)
        );
        s.inventory[3] = Some(Item::new("enchanted_golden_apple", 1));
        std::sync::Arc::make_mut(&mut s.recipes)[1].ingredients[0] =
            vec!["minecraft:enchanted_golden_apple".into()];
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.inventory.swap(2, 40);
        assert!(Gold::default().next(&s, &w, &plan).is_none());
    }

    #[test]
    fn prefer_available_armor_but_never_bind_or_replace_elytra() {
        let (mut s, w, plan) = setup();
        s.inventory[1] = Some(Item::new(INGOT, 6));
        s.inventory[2] = Some(Item::new("golden_helmet", 1));
        s.inventory[3] = Some(Item::new("golden_chestplate", 1));
        s.inventory[38] = Some(Item::new("elytra", 1));
        assert_eq!(
            Gold::default().next(&s, &w, &plan).unwrap().1.s("item"),
            Some("golden_helmet")
        );
        s.inventory[2]
            .as_mut()
            .unwrap()
            .enchantments
            .push(("minecraft:binding_curse".into(), 1));
        assert_eq!(
            Gold::default().next(&s, &w, &plan).unwrap().1.s("item"),
            Some("minecraft:golden_boots")
        );
    }

    #[test]
    fn mine_only_pinned_safe_ore_and_wait_for_drop() {
        let (mut s, mut w, plan) = setup();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "nether_gold_ore");
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[1] = Some(Item::new(NUGGET, 8));
        for permission in ["freshWorld", "allowBreak"] {
            assert!(
                Gold::default()
                    .next(&s, &w, &plan.clone().with(permission, false))
                    .is_none()
            );
        }
        let mut g = Gold::default();
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&Json::from(vec![1, 64, 0])));
        assert_eq!(args.b("allowBreak"), Some(false));
        w.set(p, "air");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.inventory[1] = Some(Item::new(NUGGET, 12));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "crafting.craft");
        s.tick += 20;
        assert!(g.next(&s, &w, &plan).is_none());
        assert_eq!(g.failures, 1);
    }

    #[test]
    fn recover_only_fresh_drops_on_safe_footing_then_verify_inventory() {
        let (mut s, mut w, plan) = setup();
        let ore = s.feet().offset(1, 0, 0);
        w.set(ore, "nether_gold_ore");
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[1] = Some(Item::new(NUGGET, 8));
        s.entities.push(EntityInfo {
            alive: true,
            id: 10,
            kind: "item".into(),
            pos: Vec3::new(2.4, 64., 0.5),
            ..Default::default()
        });
        let mut g = Gold::default();
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "baritone.mine");
        w.set(ore, "air");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.entities[0].id = 11;
        w.set(ore.down(), "lava");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        w.set(ore.down(), "netherrack");
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(1));
        assert_eq!(args.b("allowBreak"), Some(false));
        s.pos = ore.bottom_center();
        s.entities.clear();
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.inventory[1] = Some(Item::new(NUGGET, 12));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "crafting.craft");
    }

    #[test]
    fn recover_fresh_nuggets_behind_an_exposed_upper_gold_block() {
        let (mut s, mut w, plan) = setup();
        let ore = s.feet().offset(1, 0, 0);
        for p in [ore, ore.up()] {
            w.set(p, "nether_gold_ore");
        }
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[1] = Some(Item::new(NUGGET, 6));
        let mut g = Gold::default();
        assert_eq!(
            g.next(&s, &w, &plan).unwrap().1.get("observedAt"),
            Some(&Json::from(ore.arr()))
        );
        w.set(ore, "air");
        s.entities.push(EntityInfo {
            alive: true,
            id: 48,
            kind: "item".into(),
            pos: Vec3::new(2.478, 64., 0.125),
            ..Default::default()
        });
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.tick += 35;
        for key in ["allowBreak", "freshWorld"] {
            assert_eq!(
                g.next(&s, &w, &plan.clone().with(key, false)).unwrap().0,
                "game.get_state"
            );
        }
        for block in ["stone", "netherrack", "gold_block"] {
            w.set(ore.up(), block);
            assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        }
        w.set(ore.up(), "nether_gold_ore");
        w.set(ore.up().up(), "gravel");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        w.set(ore.up().up(), "air");
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&Json::from(ore.up().arr())));
        assert_eq!(args.b("allowBreak"), Some(false));
        w.set(ore.up(), "air");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "baritone.goto");
        s.inventory[1] = Some(Item::new(NUGGET, 12));
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "crafting.craft");
    }

    #[test]
    fn collect_an_upper_drop_stranded_on_the_remaining_gold_block() {
        let (mut s, mut w, plan) = setup();
        let base = s.feet().offset(1, 0, 0);
        s.pos.x = 0.30;
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        for cell in [base, base.up()] {
            w.set(cell, "nether_gold_ore");
        }
        assert!(safe_ore(&s, &w, base.up()));
        let mut g = Gold::default();
        g.mine(&s, base.up()).unwrap();
        w.set(base.up(), "air");
        s.entities.push(EntityInfo {
            alive: true,
            id: 20,
            kind: "item".into(),
            pos: Vec3::new(1.88, 65., 0.84),
            ..Default::default()
        });
        s.tick += 40;
        w.set(base.down(), "air");
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "game.get_state");
        w.set(base.down(), "stone");
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&Json::from(base.arr())));
        w.set(base, "air");
        s.entities[0].pos.y = 64.;
        assert_eq!(g.next(&s, &w, &plan).unwrap().0, "baritone.goto");
    }

    #[test]
    fn veto_piglins_lava_gravity_unloaded_and_structure_blocks() {
        let (mut s, mut w, _) = setup();
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "nether_gold_ore");
        assert!(!safe_ore(&s, &w, p));
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        assert!(safe_ore(&s, &w, p));
        for kind in ["piglin", "piglin_brute", "zombified_piglin"] {
            s.entities = vec![EntityInfo {
                kind: kind.into(),
                alive: true,
                pos: Vec3::new(17., 64., 0.),
                ..Default::default()
            }];
            assert!(!safe_ore(&s, &w, p));
        }
        s.entities.clear();
        for hazard in ["lava", "gravel", "chest", "gilded_blackstone"] {
            w.set(p.up(), hazard);
            assert!(!safe_ore(&s, &w, p), "{hazard}");
        }
        w.set(p.up(), "air");
        w.limit = 1;
        assert!(!safe_ore(&s, &w, p));
        w.limit = 10;
        w.set(p, "gold_block");
        assert!(!safe_ore(&s, &w, p));
    }

    fn seam() -> (Snapshot, GridWorld, Json, BlockPos) {
        let (mut s, mut w, plan) = setup();
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        let p = s.feet().offset(7, 0, 0);
        w.set(p, "nether_gold_ore");
        w.set(p.offset(-1, 0, 2), "crafting_table");
        (s, w, plan, p)
    }

    #[test]
    fn approach_visible_ore_one_dry_step_at_a_time() {
        let (mut s, mut w, plan, p) = seam();
        let mut g = Gold::default();
        for x in 1..=6 {
            let (tool, args) = g.next(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            for key in [
                "allowBreak",
                "allowPlace",
                "allowParkour",
                "allowWater",
                "allowSprint",
            ] {
                assert_eq!(args.b(key), Some(false));
            }
            assert_eq!(args.i("maxFall"), Some(0));
            assert_eq!(
                (args.i("x"), args.i("y"), args.i("z")),
                (Some(x), Some(64), Some(0))
            );
            s.pos = s.feet().offset(1, 0, 0).bottom_center();
            s.tick += 10;
        }
        w.set(s.feet().offset(-1, 0, 0), "nether_gold_ore");
        let (tool, args) = g.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(args.get("observedAt"), Some(&p.arr().into()));
        assert!(safe_ore(&s, &w, p));
    }

    fn aisle() -> (Snapshot, GridWorld, Json, BlockPos) {
        let (mut s, mut w, plan) = setup();
        s.integrated = true;
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[1] = Some(Item::new(NUGGET, 5));
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        let f = s.feet();
        for z in -3..=5 {
            for x in -1..=3 {
                w.set(f.offset(x, -1, z), "polished_blackstone_bricks");
            }
            for h in 0..=1 {
                w.set(f.offset(-1, h, z), "blackstone");
                w.set(f.offset(1, h, z), "nether_gold_ore");
            }
        }
        w.set(f.offset(1, 1, 0), "air"); // harvested one upper cell
        w.set(f.offset(-2, 0, 0), "air");
        w.set(f.offset(0, 0, -2), "crafting_table");
        (s, w, plan, f.offset(1, 1, 1))
    }

    #[test]
    fn unspent_upper_row_is_reachable_without_exposing_a_masonry_floor() {
        let (mut s, mut w, plan, p) = aisle();
        let f = s.feet();
        w.set(f.offset(1, 1, -1), "air");
        let mut gold = Gold::default();
        let (tool, a) = gold.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(a.b("allowBreak"), Some(false));
        assert_eq!(a.b("allowPlace"), Some(false));
        assert_eq!(a.i("z"), Some(1));
        s.pos = f.offset(0, 0, 1).bottom_center();
        s.tick += 8;
        let (tool, a) = gold.next(&s, &w, &plan).unwrap();
        assert_eq!(tool, "baritone.mine");
        assert_eq!(a.get("observedAt"), Some(&p.arr().into()));
        assert!(safe_ore(&s, &w, p));
        assert!(!safe_ore(&s, &w, p.down()));
        assert!(!surface(&w, s.feet()));
        w.set(p.offset(1, 0, 0), "blackstone");
        assert!(!safe_ore(&s, &w, p));
    }

    #[test]
    fn aisle_never_licenses_unsafe_mining_or_trespass() {
        for hazard in [
            "player",
            "piglin",
            "lava",
            "gilded_blackstone",
            "no_armor",
            "no_break",
            "not_fresh",
            "mob",
        ] {
            let (mut s, mut w, mut plan, p) = aisle();
            w.set(s.feet().offset(1, 1, -1), "air");
            match hazard {
                "no_break" => plan.set("allowBreak", false),
                "not_fresh" => plan.set("freshWorld", false),
                "no_armor" => s.inventory[36] = None,
                "player" | "piglin" | "mob" => s.entities.push(EntityInfo {
                    kind: hazard.into(),
                    alive: true,
                    is_player: hazard == "player",
                    hostile: hazard == "mob",
                    pos: p.center().add(Vec3::new(6., 0., 0.)),
                    ..Default::default()
                }),
                _ => w.set(s.feet().offset(-1, 0, 0), hazard),
            }
            assert!(Gold::default().next(&s, &w, &plan).is_none(), "{hazard}");
        }
    }

    #[test]
    fn abandon_stalled_expired_or_replaced_pin() {
        for case in 0..3 {
            let (mut s, mut w, plan, p) = seam();
            let mut g = Gold::default();
            assert_eq!(g.next(&s, &w, &plan).unwrap().0, "baritone.goto");
            if case != 0 {
                s.pos = s.feet().offset(1, 0, 0).bottom_center();
            }
            if case == 1 {
                s.tick += 240;
            }
            if case == 2 {
                w.set(p, "stone");
            }
            w.set(s.feet().offset(0, 0, 1), "nether_gold_ore");
            assert!(g.next(&s, &w, &plan).is_none());
            assert!(g.next(&s, &w, &plan).is_none());
        }
    }

    #[test]
    fn reject_unsafe_or_hidden_routes_and_recheck_changes() {
        let (mut s, mut w, plan, p) = seam();
        for key in ["freshWorld", "allowBreak"] {
            assert!(
                Gold::default()
                    .next(&s, &w, &plan.clone().with(key, false))
                    .is_none()
            );
        }
        for (q, id) in [
            (p.offset(-4, 1, 0), "stone"),
            (p.offset(-4, -1, 1), "air"),
            (p.offset(-3, 0, 1), "lava"),
            (p.offset(-4, -1, 0), "gravel"),
            (p.offset(-3, 0, 1), "gilded_blackstone"),
            (p.up(), "chest"),
        ] {
            let mut blocked = w.clone();
            blocked.set(q, id);
            assert!(Gold::default().next(&s, &blocked, &plan).is_none(), "{id}");
        }
        w.limit = 7;
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        w.limit = 100;
        let mut g = Gold::default();
        assert!(g.next(&s, &w, &plan).is_some());
        s.pos = s.feet().offset(1, 0, 0).bottom_center();
        s.entities.push(EntityInfo {
            kind: "piglin".into(),
            alive: true,
            pos: p.center().add(Vec3::new(22., 0., 0.)),
            ..Default::default()
        });
        assert!(g.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn yield_to_stocked_barter_or_visible_enderman() {
        let (mut s, w, plan, _) = seam();
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        s.inventory[1] = Some(Item::new(INGOT, 1));
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.inventory[1] = None;
        s.entities.push(EntityInfo {
            kind: "enderman".into(),
            uuid: "hunt".into(),
            alive: true,
            pos: Vec3::new(0., 64., 13.),
            height: 2.9,
            ..Default::default()
        });
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.entities[0].alive = false;
        assert!(Gold::default().next(&s, &w, &plan).is_some());
    }

    #[test]
    fn surplus_packing_preserves_barter_stock_and_stops() {
        let (mut s, w, plan) = setup();
        s.inventory[..36].fill(Some(Item::new("stone", 64)));
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        s.inventory[0] = Some(Item::new(INGOT, 9));
        s.inventory[1] = Some(Item::new(INGOT, 16));
        s.inventory[2] = Some(Item::new(BLOCK, 1));
        s.inventory[3] = Some(Item::new("ender_pearl", 8));
        assert!(Gold::default().next(&s, &w, &plan).is_none());
        s.inventory[3] = Some(Item::new("stone", 64));
        let mut g = Gold::default();
        assert_eq!(
            g.next(&s, &w, &plan).unwrap().1.s("item"),
            Some("minecraft:gold_block")
        );
        s.inventory[0] = None;
        s.inventory[2] = Some(Item::new(BLOCK, 2));
        assert!(g.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn failed_equips_are_bounded_and_fragile_armor_is_skipped() {
        let (mut s, w, plan) = setup();
        let mut boots = Item::new("golden_boots", 1);
        boots.damage = boots.max_damage - 2;
        s.inventory[0] = Some(boots);
        let mut g = Gold::default();
        assert!(g.next(&s, &w, &plan).is_none());
        s.inventory[0] = Some(Item::new("golden_boots", 1));
        for _ in 0..3 {
            assert_eq!(g.next(&s, &w, &plan).unwrap().0, "player.use_item");
            s.tick += 10;
            assert!(g.next(&s, &w, &plan).is_none());
            s.tick += 201;
        }
        assert!(g.next(&s, &w, &plan).is_none());
    }
}
