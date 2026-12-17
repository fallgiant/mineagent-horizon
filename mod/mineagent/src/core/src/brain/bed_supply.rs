//! Opportunistic personal sleep supplies. Rest owns all bed interactions.
//! A confirmed placement stays in place to preserve the new spawn point.
use crate::blocks::{BlockView, Fluid};
use crate::geom::{BlockPos, wrap_degrees};
use crate::interact::{self, Receipt};
use crate::inventory::normalize;
use crate::json::Json;
use crate::progression::fleece::TARGET;
use crate::snapshot::{Controls, Snapshot};
use crate::workshop;

#[path = "night_cover.rs"]
mod night_cover;
#[path = "night_refuge.rs"]
mod night_refuge;

pub(super) enum Step {
    Input(Controls),
    Tool(&'static str, Json),
}

const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

#[derive(Clone, Copy, PartialEq)]
struct Site {
    foot: BlockPos,
    head: BlockPos,
    facing: &'static str,
}

#[derive(Default)]
pub(super) struct BedSupply {
    refuge: night_refuge::Refuge,
    cover: night_cover::Cover,
    aim: Option<(Site, u64)>,
    pending: Option<(Site, Receipt, u64)>,
    owned: Option<BlockPos>,
    since: u64,
    retry: u64,
    requested: Option<(BlockPos, String, u32)>,
    crafts: u32,
    clicks: u32,
    placements: u32,
    status: Option<&'static str>,
}

fn solo(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && !s.creative
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

fn ready(s: &Snapshot) -> bool {
    solo(s)
        && s.health >= 10.
        && s.food > 6
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.sleeping_head.is_none()
        && s.on_ground
        && !s.in_water
        && !s.eye_in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.block_reach.is_finite()
        && s.block_reach >= 3.
        && s.yaw.is_finite()
        && s.vel.horizontal_length() < 0.04
}

pub(super) fn safe(s: &Snapshot) -> bool {
    ready(s)
        && !s.entities.iter().any(|e| {
            e.alive
                && (!e.pos.is_finite()
                    || (e.hostile
                        || e.fuse_lit
                        || e.targeting_me
                        || matches!(
                            e.short_kind(),
                            "arrow" | "trident" | "fireball" | "small_fireball"
                        ))
                        && e.pos.distance_sqr(s.pos) < 256.)
        })
}

// The first free square is the exit. Never replace vegetation, bridge a
// hole, use a container as support, or obstruct a workstation or portal.
fn site(s: &Snapshot, w: &dyn BlockView) -> Option<Site> {
    let f = s.feet();
    let stable = |p: BlockPos| {
        w.block(p.down()).is_some_and(|b| {
            b.standable()
                && b.full()
                && !b.falls
                && !b.dangerous
                && !b.unsafe_floor
                && b.fluid == Fluid::None
                && matches!(
                    b.id.as_str(),
                    "stone"
                        | "smooth_stone"
                        | "cobblestone"
                        | "deepslate"
                        | "cobbled_deepslate"
                        | "granite"
                        | "diorite"
                        | "andesite"
                        | "tuff"
                        | "dirt"
                        | "grass_block"
                        | "coarse_dirt"
                        | "sandstone"
                )
        })
    };
    if !stable(f) {
        return None;
    }
    for (dx, dz, facing) in [
        (1, 0, "east"),
        (-1, 0, "west"),
        (0, 1, "south"),
        (0, -1, "north"),
    ] {
        let foot = f.offset(2 * dx, 0, 2 * dz);
        let head = f.offset(3 * dx, 0, 3 * dz);
        if !interact::usable_site(s, w, foot, &[])
            || ![f.offset(dx, 0, dz), foot, head].into_iter().all(|p| {
                stable(p)
                    && [p, p.up()]
                        .into_iter()
                        .all(|q| w.block(q).is_some_and(|b| b.is_air()))
                    && !s
                        .entities
                        .iter()
                        .any(|e| e.alive && e.short_kind() != "item" && e.pos.distance_sqr(p.center()) < 4.)
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .into_iter()
                        .all(|(x, z)| {
                            (-1..=1).all(|y| {
                                w.block(p.offset(x, y, z)).is_some_and(|b| {
                                    !b.dangerous
                                        && !b.unsafe_floor
                                        && b.fluid == Fluid::None
                                        && !b.id.ends_with("_bed")
                                        && !matches!(
                                            b.id.as_str(),
                                            "end_portal" | "nether_portal" | "end_portal_frame"
                                        )
                                        && !workshop::STATIONS.iter().any(|id| {
                                            id.strip_prefix("minecraft:") == Some(b.id.as_str())
                                        })
                                })
                            })
                        })
            })
        {
            continue;
        }
        return Some(Site { foot, head, facing });
    }
    None
}

fn stock(s: &Snapshot, id: &str) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short() == id)
        .map(|i| i.count)
        .sum()
}

fn portable(s: &Snapshot) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|it| {
            it.short()
                .strip_suffix("_bed")
                .is_some_and(|color| COLORS.contains(&color))
        })
        .map(|it| it.count)
        .sum()
}

fn enough_wood(s: &Snapshot, beds: u32) -> bool {
    let boards = || {
        s.inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|i| i.short().ends_with("_planks"))
    };
    let reserve =
        if s.count("shield") == 0 { 6 } else { 0 } + if stock(s, "stick") < 2 { 2 } else { 0 };
    // Reserve a coal-sized fuel batch separately. Even if the recipe
    // consumes burnable boards first, do not eat into handles or a shield.
    let fuel = stock(s, "coal") + stock(s, "charcoal") + stock(s, "coal_block") > 0;
    boards().map(|i| i.count).sum::<u32>() >= 3 * beds + reserve + if fuel { 0 } else { 6 }
        && (fuel
            || boards()
                .filter(|i| workshop::burn_ticks(&i.id).is_some())
                .map(|i| i.count)
                .sum::<u32>()
                >= 3 * beds + 6)
}

// A first personal bed can prevent another entire night of fighting.
// Keep two boards for handles, plus at least three burnable boards. Charge
// each pending recipe separately since switching inputs can waste a flame.
// Keep the full reserve for End stock, checkpoint beds and daytime plans.
fn sleep_budget(s: &Snapshot, stage: &Json) -> bool {
    if !s.integrated
        || !solo(s)
        || stage.s("goal") != Some("credits")
        || stage.b("freshWorld") != Some(true)
        || stage.b("autoShelter") == Some(false)
        || !matches!(s.day_time, Some(12000..22200))
        || s.can_sleep_now != Some(true)
        || portable(s) != 0
        || s.count("shield") == 0
        || ["ender_eye", "blaze_rod", "ender_pearl"]
            .iter()
            .any(|id| s.count(id) > 0)
        || !COLORS
            .iter()
            .any(|color| stock(s, &format!("{color}_wool")) >= 3)
    {
        return false;
    }
    let load = [
        "raw_iron",
        "raw_gold",
        "raw_copper",
        "beef",
        "chicken",
        "porkchop",
        "mutton",
        "rabbit",
        "potato",
        "cod",
        "salmon",
    ]
    .iter()
    .map(|id| (stock(s, id) * 2).div_ceil(3))
    .sum::<u32>();
    s.inventory.iter().take(36).flatten().any(|i| {
        i.short().ends_with("_planks")
            && workshop::burn_ticks(&i.id) == Some(300)
            && stock(s, i.short()) >= 3 + 2 + load.max(3)
    })
}

pub(crate) fn craft(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Json> {
    if !(enough_wood(s, 1) || sleep_budget(s, stage))
        || !s.inventory.iter().take(36).any(Option::is_none)
    {
        return None;
    }
    let nearby = interact::nearest_block(s, w, "crafting_table", 5);
    if nearby.is_some_and(|p| interact::exposed_hit(w, s.eye(), p).is_none()) {
        return None;
    }
    // Even with a borrowed table, the workshop can place a fallback if
    // the table vanishes before opening. Do not authorize its cleanup
    // when breaking is disabled.
    if !stage.b("allowBreak").unwrap_or(true) && stock(s, "crafting_table") > 0 {
        return None;
    }
    let carried = nearby.is_none();
    if carried && (stock(s, "crafting_table") == 0 || workshop::station_site(s, w, &[]).is_none()) {
        return None;
    }
    let mut have = std::collections::BTreeMap::new();
    for it in s.inventory.iter().take(36).flatten() {
        *have.entry(normalize(&it.id)).or_insert(0u32) += it.count;
    }
    // Try complete colors first. Convert string only if the entire white
    // recipe is feasible, pinning both recipes against dye substitutions.
    for missing in 0..=3 {
        for color in COLORS {
            let wool = format!("{color}_wool");
            if 3u32.saturating_sub(stock(s, &wool)) != missing
                || missing > 0 && (color != "white" || stock(s, "string") < 4 * missing)
            {
                continue;
            }
            let bed = normalize(&format!("{color}_bed"));
            let mut ready = have.clone();
            *ready.entry(normalize(&wool)).or_default() += missing;
            let Some(recipe) = s.recipes.iter().find(|r| {
                normalize(&r.result) == bed
                    && r.result_count == 1
                    && (r.width, r.height, r.ingredients.len()) == (3, 2, 6)
                    && r.ingredients[..3]
                        .iter()
                        .all(|v| v.len() == 1 && normalize(&v[0]) == normalize(&wool))
                    && r.ingredients[3..]
                        .iter()
                        .all(|v| v.iter().all(|id| id.ends_with("_planks")))
                    && workshop::can_craft(r, &ready)
            }) else {
                continue;
            };
            let r = if missing > 0 {
                s.recipes.iter().find(|r| {
                    normalize(&r.result) == "minecraft:white_wool"
                        && r.result_count == 1
                        && r.fits_2x2()
                        && r.ingredients.len() == 4
                        && r.ingredients
                            .iter()
                            .all(|v| v.len() == 1 && normalize(&v[0]) == "minecraft:string")
                })?
            } else {
                recipe
            };
            let mut count = missing.max(1);
            if missing == 0
                && stage.s("goal") == Some("dragon")
                && stage.b("creditsRun") == Some(true)
                && stage.b("freshWorld") == Some(true)
                && stage.b("endBeds") != Some(false)
            {
                // One table visit, one pinned color. Preserve the planner's
                // four free slots after the final non-stackable output.
                let free = s.inventory.iter().take(36).filter(|i| i.is_none()).count() as u32;
                let limit = TARGET
                    .saturating_sub(portable(s))
                    .min(free.saturating_sub(4));
                if limit == 0 {
                    return None;
                }
                // Simulate the actual repeated greedy ingredient choices.
                // Other boards may be valid fuel but absent from this recipe.
                let mut batch = r.clone();
                for n in 2..=limit {
                    batch.ingredients.extend(r.ingredients.iter().cloned());
                    if !enough_wood(s, n) || !workshop::can_craft(&batch, &ready) {
                        break;
                    }
                    count = n;
                }
            }
            return Some(
                Json::obj()
                    .with("item", normalize(&r.result))
                    .with("count", count)
                    .with("recipeId", r.id.clone())
                    .with("autoCraftingTable", missing == 0)
                    .with("cleanupPlacedTable", true)
                    .with("closeAfter", true),
            );
        }
    }
    None
}

// Two carried logs plus one board can cover a bed and a full furnace
// load. Check the entire chain before converting either log. Only direct
// bed recipes qualify here, never another string or timber expedition.
fn sleep_boards(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Json> {
    if enough_wood(s, 1) || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 5 {
        return None;
    }
    for (slot, stack) in s.inventory.iter().take(36).enumerate() {
        let Some(log) = stack else { continue };
        let Some(species) = log.short().strip_suffix("_log") else {
            continue;
        };
        let boards = format!("{species}_planks");
        let Some(recipe) = workshop::find_recipe(s, &boards).filter(|r| {
            r.fits_2x2()
                && r.result_count == 4
                && r.ingredients.len() == 1
                && r.ingredients[0].iter().any(|id| normalize(id) == log.id)
                && r.ingredients[0].iter().all(|id| {
                    normalize(id) == log.id
                        || stock(s, id.strip_prefix("minecraft:").unwrap_or(id)) == 0
                })
        }) else {
            continue;
        };
        for n in 1..=log.count.min(2) {
            let mut projected = s.clone();
            if n == log.count {
                projected.inventory[slot] = None;
            } else {
                projected.inventory[slot].as_mut()?.count -= n;
            }
            let space = projected
                .inventory
                .iter_mut()
                .take(36)
                .find(|v| v.is_none())?;
            *space = Some(crate::snapshot::Item::new(&boards, 4 * n));
            if craft(&projected, w, stage)
                .is_some_and(|job| job.s("item").is_some_and(|id| id.ends_with("_bed")))
            {
                return Some(
                    Json::obj()
                        .with("item", normalize(&boards))
                        .with("count", 4 * n)
                        .with("recipeId", recipe.id.as_str())
                        .with("autoCraftingTable", false)
                        .with("closeAfter", true),
                );
            }
        }
    }
    None
}

impl BedSupply {
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("status", self.status.unwrap_or("idle"))
            .with("crafts", self.crafts)
            .with("clicks", self.clicks)
            .with("placements", self.placements)
            .with("ownedHead", self.owned.map(|p| p.arr()))
    }

    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        let Some((site, r, start)) = &mut self.pending else {
            return;
        };
        if !solo(s) || s.tick < *start || s.tick - *start > 20 {
            self.status = Some("unconfirmed");
            self.pending = None;
            return;
        }
        r.observe(s);
        if r.confirmed(s)
            && [(site.foot, "foot"), (site.head, "head")]
                .into_iter()
                .all(|(p, part)| {
                    w.state_string(p).is_some_and(|state| {
                        let Some((id, props)) = state.trim_end_matches(']').split_once('[') else {
                            return false;
                        };
                        normalize(id) == r.block
                            && props.split(',').any(|x| x == format!("part={part}"))
                            && props
                                .split(',')
                                .any(|x| x == format!("facing={}", site.facing))
                    })
                })
        {
            self.owned = Some(site.head);
            self.placements += 1;
            self.status = Some("placed");
            self.pending = None;
        }
    }

    pub(super) fn tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        enabled: bool,
    ) -> Option<Step> {
        if enabled && self.owned.is_none() && self.aim.is_none() && self.pending.is_none()
            && let Some(input) = self.cover.tick(s, w, stage, &mut self.status)
        {
            return Some(Step::Input(input));
        }
        if enabled && let Some(action) = self.refuge_step(s, w, stage) {
            return Some(action);
        }
        self.prepare(s, w, stage, enabled, false)
    }

    pub(super) fn checkpoint(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Step> {
        self.prepare(s, w, stage, true, true)
    }

    pub(super) fn owned_head(&self) -> Option<BlockPos> {
        self.owned
    }

    fn prepare(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        enabled: bool,
        checkpoint: bool,
    ) -> Option<Step> {
        let night = s.day_time.is_some_and(|t| (12000..24000).contains(&t))
            && s.can_sleep_now == Some(true);
        // A short, healthy late-day pause can fund a portable bed before
        // monsters spawn. Never hold the player here waiting for night.
        let dusk = !checkpoint && s.day_time.is_some_and(|t| (10500..13000).contains(&t))
            && s.can_sleep_now == Some(false)
            && s.health >= 18.
            && s.food >= 18
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 5;
        if !enabled
            || !(night || dusk || checkpoint)
            || stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || !stage.b("allowPlace").unwrap_or(true)
            || !safe(s)
        {
            self.aim = None;
            return None;
        }
        // Let Rest's bounded scan retry after a miss before releasing movement.
        if (night || checkpoint)
            && self.clicks > 0
            && s.tick.saturating_sub(self.since) <= 24
            && (self.pending.is_some() || self.status == Some("placed"))
        {
            return Some(Step::Input(Controls {
                active: true,
                ..Default::default()
            }));
        }
        // A fast table job can finish before the request throttle expires.
        // Keep the prepared stance instead of handing control to exploration.
        if self.status == Some("craft_requested")
            && self
                .requested
                .as_ref()
                .is_some_and(|(_, id, before)| s.count(id) > *before)
        {
            self.retry = s.tick;
            self.status = Some("supplied");
        }
        if s.tick < self.retry
            || self.owned.is_some_and(|p| p.dist_sqr(s.feet()) < 48 * 48)
            || self.clicks >= 3
        {
            return None;
        }
        let bed = s.inventory.iter().take(36).flatten().find(|i| {
            i.count > 0
                && i.id.starts_with("minecraft:")
                && i.short()
                    .strip_suffix("_bed")
                    .is_some_and(|name| COLORS.contains(&name))
        });
        // Existing beds are tried by Rest first. Never spend the final
        // usable bed on sleep once collecting End supplies. A straw bed
        // or unknown modded variant cannot take its place in the cycle.
        let beds = portable(s);
        if dusk && (beds > 0 || self.pending.is_some() || self.aim.is_some()) {
            self.aim = None;
            return None;
        }
        let reserve =
            stage.b("endBeds") != Some(false) && beds <= TARGET && s.count("ender_eye") >= 12;
        if bed.is_some()
            && stage.b("endBeds") != Some(false)
            && ((beds <= 1
                && (s.count("ender_pearl") > 0
                    || s.count("ender_eye") > 0
                    || s.count("blaze_rod") > 0))
                || (reserve
                    && s.health >= 18.
                    && s.food >= 18
                    && s.day_time.is_some_and(|t| t >= 22000)))
        {
            self.aim = None;
            return None;
        }
        if bed.is_none()
            && (self.crafts >= 6
                || checkpoint && !enough_wood(s, 1)
                || (!enough_wood(s, 1)
                    && !sleep_budget(s, stage)
                    && !s
                        .inventory
                        .iter()
                        .take(36)
                        .flatten()
                        .any(|i| i.short().ends_with("_log")))
                || !s
                    .inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .any(|i| i.short().ends_with("_wool") && stock(s, i.short()) >= 3)
                    && (dusk || stock(s, "white_wool") + stock(s, "string") / 4 < 3))
        {
            return None;
        }
        if self.aim.is_none()
            && (-3..=3).any(|x| {
                (-3..=3).any(|z| {
                    (-2..=2).any(|y| {
                        w.block(s.feet().offset(x, y, z))
                            .is_some_and(|b| b.id.ends_with("_bed"))
                    })
                })
            })
        {
            self.retry = s.tick + 100;
            return None;
        }
        let place = if night || checkpoint {
            site(s, w)
        } else {
            None
        };
        if (night || checkpoint)
            && place.is_none()
            && !(night
                && !checkpoint
                && bed.is_none()
                && s.integrated
                && s.health >= 14.
                && s.food >= 14.
                && s.day_time.is_some_and(|t| t < 22200)
                && self.refuge.has_walkout(s, w))
        {
            self.aim = None;
            self.retry = s.tick + 60;
            return None;
        };
        // If we already have the complete kit, try one spare from
        // matching wool for the night's rest. No string conversion, no
        // extra detour or repeated request if the table handoff fails.
        let spare = if reserve
            && beds == TARGET
            && self.aim.is_none()
            && self.requested.is_none()
            && s.health >= 18.
            && s.food >= 18
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 5
        {
            craft(s, w, stage).filter(|job| job.s("item").is_some_and(|id| id.ends_with("_bed")))
        } else {
            None
        };
        let Some(bed) = bed.filter(|_| spare.is_none()) else {
            self.aim = None;
            self.retry = s.tick + 60;
            let args = spare
                .or_else(|| {
                    craft(s, w, stage)
                        .filter(|job| !dusk || job.s("item").is_some_and(|id| id.ends_with("_bed")))
                })
                .or_else(|| sleep_boards(s, w, stage))?;
            // A rejected workshop handoff can leave exactly the same kit.
            // Do not start that job again from another nearby stance.
            let output = args.s("item")?;
            if checkpoint && !output.ends_with("_bed") {
                return None;
            }
            let count = s.count(output);
            if self
                .requested
                .as_ref()
                .is_some_and(|(origin, item, before)| {
                    item == output && count <= *before && origin.dist_sqr(s.feet()) <= 16 * 16
                })
            {
                self.status = Some("unchanged_supplies");
                return None;
            }
            self.requested = Some((s.feet(), output.to_owned(), count));
            self.retry = s.tick + 12;
            self.status = Some("craft_requested");
            self.crafts += 1;
            return Some(Step::Tool("crafting.craft", args));
        };
        let place = place?;
        let (target, start) = *self.aim.get_or_insert((place, s.tick));
        if target != place || s.tick.saturating_sub(start) > 10 {
            self.aim = None;
            self.retry = s.tick + 200;
            self.status = Some("interrupted");
            return None;
        }
        self.status = Some("aiming");
        if let Some(input) = interact::hold_item(s, &bed.id).ok()? {
            return Some(Step::Input(input));
        }
        let mut input = interact::place_on_floor(s, place.foot);
        input.sneak = false;
        input.use_click &= s.tick > start && wrap_degrees(s.yaw - input.yaw?).abs() < 3.;
        if input.use_click {
            self.pending = Some((place, Receipt::begin(s, place.foot, &bed.id), s.tick));
            self.aim = None;
            self.since = s.tick;
            self.clicks += 1;
            self.retry = s.tick + 12000;
            self.status = Some("confirming");
        }
        Some(Step::Input(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Crosshair, Item, RecipeInfo};

    fn fixture() -> (Snapshot, GridWorld, Json) {
        let w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.block_reach = 4.5;
        s.day_time = Some(17500);
        s.can_sleep_now = Some(true);
        s.inventory[0] = Some(Item::new("red_bed", 1));
        let plan = Json::obj()
            .with("goal", "credits")
            .with("freshWorld", true)
            .with("allowPlace", true);
        (s, w, plan)
    }

    fn supplies(s: &mut Snapshot) {
        for (index, (item, count)) in [
            ("white_wool", 1),
            ("gray_wool", 1),
            ("string", 3),
            ("oak_planks", 11),
            ("crafting_table", 1),
            ("coal", 1),
        ]
        .into_iter()
        .enumerate()
        {
            s.inventory[index] = Some(Item::new(item, count));
        }
        s.recipes = std::sync::Arc::new(vec![
            RecipeInfo {
                id: "string_to_wool".into(),
                result: "minecraft:white_wool".into(),
                result_count: 1,
                width: 2,
                height: 2,
                ingredients: vec![vec!["minecraft:string".into()]; 4],
            },
            RecipeInfo {
                id: "white_bed".into(),
                result: "minecraft:white_bed".into(),
                result_count: 1,
                width: 3,
                height: 2,
                ingredients: [
                    "white_wool",
                    "white_wool",
                    "white_wool",
                    "oak_planks",
                    "oak_planks",
                    "oak_planks",
                ]
                .iter()
                .map(|id| vec![normalize(id)])
                .collect(),
            },
        ]);
    }

    #[test]
    fn dusk_converts_only_funded_logs_then_carries_bed_until_sleep_is_allowed() {
        let (mut s, w, plan) = fixture();
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 3));
        s.inventory[3] = Some(Item::new("oak_planks", 1));
        s.inventory[5] = Some(Item::new("shield", 1));
        s.inventory[6] = Some(Item::new("stick", 2));
        s.inventory[7] = Some(Item::new("oak_log", 2));
        std::sync::Arc::make_mut(&mut s.recipes).push(RecipeInfo {
            id: "oak_boards".into(),
            result: normalize("oak_planks"),
            result_count: 4,
            width: 1,
            height: 1,
            ingredients: vec![vec![normalize("oak_log"), normalize("stripped_oak_log")]],
        });
        s.day_time = Some(11100);
        s.can_sleep_now = Some(false);
        for (index, item) in [
            (7, Some(Item::new("oak_log", 1))),
            (4, None),
            (0, Some(Item::new("white_wool", 2))),
        ] {
            let mut short = s.clone();
            short.inventory[index] = item;
            assert!(BedSupply::default().tick(&short, &w, &plan, true).is_none());
        }
        let mut b = BedSupply::default();
        let Some(Step::Tool("crafting.craft", job)) = b.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert_eq!(job.s("recipeId"), Some("oak_boards"));
        assert_eq!(job.i("count"), Some(8));
        s.tick += 5;
        s.inventory[7] = None;
        s.inventory[3] = Some(Item::new("oak_planks", 9));
        let Some(Step::Tool("crafting.craft", job)) = b.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert_eq!(job.s("recipeId"), Some("white_bed"));
        s.tick += 5;
        s.inventory[0] = Some(Item::new("white_bed", 1));
        s.inventory[3] = Some(Item::new("oak_planks", 6));
        assert!(b.tick(&s, &w, &plan, true).is_none());
        assert_eq!(b.clicks, 0);
        s.day_time = Some(13000);
        s.can_sleep_now = Some(true);
        assert!(matches!(b.tick(&s, &w, &plan, true), Some(Step::Input(_))));
    }

    fn birch_night() -> (Snapshot, GridWorld, Json) {
        let (mut s, w, stage) = fixture();
        supplies(&mut s);
        s.integrated = true;
        s.day_time = Some(21100);
        s.inventory[0] = Some(Item::new("white_wool", 5));
        s.inventory[1] = Some(Item::new("raw_iron", 2));
        s.inventory[2] = Some(Item::new("cooked_mutton", 2));
        s.inventory[3] = None;
        s.inventory[5] = Some(Item::new("birch_log", 2));
        s.inventory[40] = Some(Item::new("shield", 1));
        let recipes = std::sync::Arc::make_mut(&mut s.recipes);
        for cell in &mut recipes[1].ingredients[3..] {
            cell.push(normalize("birch_planks"));
        }
        recipes.push(RecipeInfo {
            id: "birch_boards".into(),
            result: normalize("birch_planks"),
            result_count: 4,
            width: 1,
            height: 1,
            ingredients: vec![vec![
                normalize("birch_log"),
                normalize("stripped_birch_log"),
            ]],
        });
        (s, w, stage)
    }

    #[test]
    fn two_birch_logs_fund_a_first_night_bed_with_handles_and_real_iron_debt() {
        let (mut s, w, stage) = birch_night();
        let mut b = BedSupply::default();
        let Some(Step::Tool("crafting.craft", boards)) = b.tick(&s, &w, &stage, true) else {
            panic!()
        };
        assert_eq!(boards.s("recipeId"), Some("birch_boards"));
        assert_eq!(boards.i("count"), Some(8));
        s.inventory[5] = Some(Item::new("birch_planks", 8));
        s.tick += 5;
        assert!(BedSupply::default().checkpoint(&s, &w, &stage).is_none());
        let Some(Step::Tool("crafting.craft", bed)) = b.tick(&s, &w, &stage, true) else {
            panic!()
        };
        assert_eq!(bed.s("recipeId"), Some("white_bed"));
        assert_eq!(bed.i("count"), Some(1));
        for fault in [
            "night_over",
            "no_shield",
            "big_batch",
            "other_batches",
            "end",
            "one_log",
            "day",
        ] {
            let (mut short, _, _) = birch_night();
            match fault {
                "night_over" => short.day_time = Some(23000),
                "no_shield" => short.inventory[40] = None,
                "big_batch" => short.inventory[1] = Some(Item::new("raw_iron", 5)),
                "other_batches" => short.inventory[2] = Some(Item::new("mutton", 2)),
                "end" => short.inventory[2] = Some(Item::new("ender_eye", 1)),
                "one_log" => short.inventory[5] = Some(Item::new("birch_log", 1)),
                _ => {
                    short.day_time = Some(11000);
                    short.can_sleep_now = Some(false);
                }
            }
            assert!(
                BedSupply::default()
                    .tick(&short, &w, &stage, true)
                    .is_none(),
                "{fault}"
            );
        }
    }

    #[test]
    fn craft_before_relocating_only_for_a_checked_sleep_aisle() {
        let (s, mut w, stage) = birch_night();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            w.set(s.feet().offset(3 * x, 0, 3 * z), "stone");
        }
        assert!(site(&s, &w).is_none());
        assert!(matches!(
            BedSupply::default().tick(&s, &w, &stage, true),
            Some(Step::Tool("crafting.craft", _))
        ));
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            w.set(s.feet().offset(x, 0, z), "stone");
        }
        assert!(BedSupply::default().tick(&s, &w, &stage, true).is_none());
    }

    #[test]
    fn no_early_craft_when_time_is_stale_or_health_or_hunger_low() {
        let (mut s, w, plan) = fixture();
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 3));
        for (time, sleep, health, food) in [
            (None, Some(false), 20., 20),
            (Some(11000), None, 20., 20),
            (Some(11000), Some(false), 16., 20),
            (Some(11000), Some(false), 20., 16),
            (Some(6000), Some(false), 20., 20),
        ] {
            s.day_time = time;
            s.can_sleep_now = sleep;
            s.health = health;
            s.food = food;
            assert!(BedSupply::default().tick(&s, &w, &plan, true).is_none());
        }
    }

    #[test]
    fn mixed_wool_and_three_string_never_start_a_job() {
        let (mut s, w, plan) = fixture();
        supplies(&mut s);
        assert!(BedSupply::default().tick(&s, &w, &plan, true).is_none());
        s.inventory[2] = Some(Item::new("string", 7));
        assert!(craft(&s, &w, &plan).is_none());
        s.inventory[2] = Some(Item::new("string", 8));
        let mut supply = BedSupply::default();
        let Some(Step::Tool("crafting.craft", job)) = supply.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert_eq!(job.s("recipeId"), Some("string_to_wool"));
        assert_eq!(job.i("count"), Some(2));
        assert!(supply.tick(&s, &w, &plan, true).is_none());
        s.tick += 40;
        assert!(supply.tick(&s, &w, &plan, true).is_none());
        assert_eq!(supply.crafts, 1);
        s.inventory[2] = None;
        s.inventory[0] = Some(Item::new("white_wool", 3));
        s.tick += 80;
        let Some(Step::Tool("crafting.craft", job)) = supply.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert_eq!(job.s("recipeId"), Some("white_bed"));
        assert_eq!(job.i("count"), Some(1));
        assert_eq!(job.b("cleanupPlacedTable"), Some(true));
    }

    #[test]
    fn recipe_requires_spare_boards_and_a_table_that_can_be_recovered() {
        let (mut s, w, plan) = fixture();
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 3));
        assert!(craft(&s, &w, &plan.clone().with("allowBreak", false)).is_none());
        s.inventory[3] = Some(Item::new("oak_planks", 10));
        assert!(craft(&s, &w, &plan).is_none());
        s.inventory[6] = Some(Item::new("stick", 2));
        assert!(craft(&s, &w, &plan).is_some());
        s.inventory[3] = Some(Item::new("oak_planks", 3));
        assert!(craft(&s, &w, &plan).is_none());
        s.inventory[7] = Some(Item::new("shield", 1));
        assert!(craft(&s, &w, &plan).is_some());
        s.inventory[5] = None;
        assert!(craft(&s, &w, &plan).is_none());
        s.inventory[3] = Some(Item::new("oak_planks", 9));
        assert!(craft(&s, &w, &plan).is_some());
        s.inventory[4] = None;
        assert!(craft(&s, &w, &plan).is_none());
        let mut borrowed = w.clone();
        borrowed.set(s.feet().offset(0, 0, 2), "crafting_table");
        let job = craft(&s, &borrowed, &plan.with("allowBreak", false)).unwrap();
        assert_eq!(job.b("autoCraftingTable"), Some(true));
    }

    #[test]
    fn departure_batches_same_color_without_overbooking_nonstackable_slots() {
        let (mut s, w, sleep) = fixture();
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 21));
        s.inventory[3] = Some(Item::new("oak_planks", 32));
        let stage = sleep
            .clone()
            .with("creditsRun", true)
            .with("goal", "dragon");
        let batch = craft(&s, &w, &stage).unwrap();
        assert_eq!(batch.i("count"), Some(i64::from(TARGET)));
        assert_eq!(batch.s("recipeId"), Some("white_bed"));
        assert_eq!(batch.b("cleanupPlacedTable"), Some(true));
        assert_eq!(craft(&s, &w, &sleep).unwrap().i("count"), Some(1));
        s.inventory[6..9].fill(Some(Item::new("blue_bed", 1)));
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(3));
        s.inventory[9..30].fill(Some(Item::new("stone", 64)));
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(2));
        s.inventory[30..32].fill(Some(Item::new("stone", 64)));
        assert!(craft(&s, &w, &stage).is_none());
    }

    #[test]
    fn batch_respects_recipe_wood_shield_handles_fuel_and_matching_wool() {
        let (mut s, w, plan) = fixture();
        let stage = plan.with("creditsRun", true).with("goal", "dragon");
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 18));
        s.inventory[3] = Some(Item::new("oak_planks", 17));
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(3));
        s.inventory[5] = None;
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(1));
        s.inventory[5] = Some(Item::new("birch_planks", 30));
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(5));
        s.inventory[0] = Some(Item::new("white_wool", 8));
        s.inventory[1] = Some(Item::new("gray_wool", 10));
        assert_eq!(craft(&s, &w, &stage).unwrap().i("count"), Some(2));
    }

    #[test]
    fn departure_saves_the_cycle_kit_without_sacrificing_an_urgent_night() {
        let (mut s, w, plan) = fixture();
        supplies(&mut s);
        s.inventory[0] = Some(Item::new("white_wool", 3));
        s.inventory[6] = Some(Item::new("ender_eye", 14));
        s.inventory[7..13].fill(Some(Item::new("blue_bed", 1)));
        let mut supply = BedSupply::default();
        let Some(Step::Tool("crafting.craft", job)) = supply.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert_eq!(job.i("count"), Some(1));
        // An unsuccessful handoff still leaves time to use an existing bed.
        s.tick += 15;
        assert!(matches!(
            supply.tick(&s, &w, &plan, true),
            Some(Step::Input(_))
        ));
        s.day_time = Some(22500);
        assert!(BedSupply::default().tick(&s, &w, &plan, true).is_none());
        s.health = 12.;
        assert!(matches!(
            BedSupply::default().tick(&s, &w, &plan, true),
            Some(Step::Input(_))
        ));
    }

    #[test]
    fn final_portable_bed_is_reserved_during_end_preparation() {
        let (mut s, w, plan) = fixture();
        s.inventory[1] = Some(Item::new("ender_eye", 1));
        assert!(BedSupply::default().tick(&s, &w, &plan, true).is_none());
        s.inventory[3] = Some(Item::new("straw_bed", 1));
        assert!(BedSupply::default().tick(&s, &w, &plan, true).is_none());
        let sleep = plan.clone().with("endBeds", false);
        assert!(BedSupply::default().tick(&s, &w, &sleep, true).is_some());
        s.inventory[2] = Some(Item::new("blue_bed", 1));
        assert!(BedSupply::default().tick(&s, &w, &plan, true).is_some());
    }

    #[test]
    fn early_workshop_receipt_keeps_the_original_site() {
        let (mut s, w, plan) = fixture();
        let mut b = BedSupply::default();
        b.requested = Some((s.feet(), normalize("red_bed"), 0));
        b.status = Some("craft_requested");
        b.retry = s.tick + 6;
        s.inventory[0] = None;
        assert!(b.tick(&s, &w, &plan, true).is_none());
        s.inventory[0] = Some(Item::new("red_bed", 1));
        assert!(matches!(b.tick(&s, &w, &plan, true), Some(Step::Input(_))));
        assert_eq!(b.status, Some("aiming"));
    }

    #[test]
    fn personal_bed_needs_a_matching_head_server_update_and_inventory_loss() {
        let (mut s, mut w, plan) = fixture();
        let mut b = BedSupply::default();
        let foot = s.feet().offset(2, 0, 0);
        let head = foot.offset(1, 0, 0);
        s.crosshair = Some(Crosshair::Block {
            pos: foot.down(),
            face: interact::UP,
        });
        let Some(Step::Input(aim)) = b.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert!(!aim.use_click);
        s.yaw = aim.yaw.unwrap();
        s.tick += 1;
        let Some(Step::Input(place)) = b.tick(&s, &w, &plan, true) else {
            panic!()
        };
        assert!(place.use_click && !place.attack_hold && !place.moving());
        s.tick += 1;
        let first = "minecraft:red_bed[facing=east,occupied=false,part=foot]";
        w.set(foot, first);
        s.block_updates = vec![(foot, first.into())];
        b.observe(&s, &w);
        assert!(b.owned.is_none());
        w.set(head, "red_bed[facing=east,part=head,occupied=false]");
        b.observe(&s, &w);
        assert!(b.owned.is_none());
        s.inventory[0] = None;
        b.observe(&s, &w);
        assert_eq!(b.owned, Some(head));
        assert_eq!(b.report().i("placements"), Some(1));
        s.tick += 24000;
        s.inventory[0] = Some(Item::new("red_bed", 1));
        w.set(foot, "air");
        w.set(head, "air");
        assert!(b.tick(&s, &w, &plan, true).is_none());
    }

    #[test]
    fn no_click_after_a_site_change_and_no_work_without_permission() {
        let (mut s, mut w, plan) = fixture();
        for other in [
            plan.clone().with("goal", "dragon"),
            plan.clone().with("allowPlace", false),
            plan.clone().with("freshWorld", false),
        ] {
            assert!(BedSupply::default().tick(&s, &w, &other, true).is_none());
        }
        assert!(BedSupply::default().tick(&s, &w, &plan, false).is_none());
        let mut b = BedSupply::default();
        assert!(b.tick(&s, &w, &plan, true).is_some());
        s.tick += 1;
        w.set(s.feet().offset(3, 0, 1), "water");
        assert!(b.tick(&s, &w, &plan, true).is_none());
        assert_eq!(b.clicks, 0);
        for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            w.set(s.feet().offset(3 * x, 0, 3 * z), "furnace");
        }
        assert!(site(&s, &w).is_none());
        s.dimension = "minecraft:the_nether".into();
        assert!(
            BedSupply::default()
                .tick(&s, &GridWorld::flat(), &plan, true)
                .is_none()
        );
        s.dimension = "minecraft:overworld".into();
        s.players.push(("other".into(), "guest".into()));
        assert!(
            BedSupply::default()
                .tick(&s, &GridWorld::flat(), &plan, true)
                .is_none()
        );
    }
}
