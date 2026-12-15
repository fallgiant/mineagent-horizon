//! Opportunistic personal sleep supplies. Rest owns all bed interactions.
//! A confirmed placement stays in place to preserve the new spawn point.
use crate::blocks::{BlockView, Fluid};
use crate::geom::{BlockPos, wrap_degrees};
use crate::interact::{self, Receipt};
use crate::inventory::normalize;
use crate::json::Json;
use crate::snapshot::{Controls, Snapshot};
use crate::workshop;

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

fn safe(s: &Snapshot) -> bool {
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
        && s.day_time.is_some_and(|t| (12000..24000).contains(&t))
        && s.can_sleep_now == Some(true)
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
                        .any(|e| e.alive && e.pos.distance_sqr(p.center()) < 4.)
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

fn enough_wood(s: &Snapshot) -> bool {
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
    boards().map(|i| i.count).sum::<u32>() >= 3 + reserve + if fuel { 0 } else { 6 }
        && (fuel
            || boards()
                .filter(|i| workshop::burn_ticks(&i.id).is_some())
                .map(|i| i.count)
                .sum::<u32>()
                >= 9)
}

pub(crate) fn craft(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Json> {
    if !enough_wood(s) || !s.inventory.iter().take(36).any(Option::is_none) {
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
            return Some(
                Json::obj()
                    .with("item", normalize(&r.result))
                    .with("count", missing.max(1))
                    .with("recipeId", r.id.clone())
                    .with("autoCraftingTable", missing == 0)
                    .with("cleanupPlacedTable", true)
                    .with("closeAfter", true),
            );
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
        if !enabled
            || stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || !stage.b("allowPlace").unwrap_or(true)
            || !safe(s)
        {
            self.aim = None;
            return None;
        }
        // Let Rest's bounded scan retry after a miss before releasing movement.
        if self.clicks > 0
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
        // Once the run has started collecting End supplies, keep the last
        // portable bed for the dragon. Existing beds remain usable at night.
        if bed.is_some()
            && stage.b("endBeds") != Some(false)
            && (s.count("ender_pearl") > 0 || s.count("ender_eye") > 0 || s.count("blaze_rod") > 0)
            && s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| i.short().ends_with("_bed"))
                .count()
                <= 1
        {
            return None;
        }
        if bed.is_none()
            && (self.crafts >= 6
                || !enough_wood(s)
                || !s
                    .inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .any(|i| i.short().ends_with("_wool") && stock(s, i.short()) >= 3)
                    && stock(s, "white_wool") + stock(s, "string") / 4 < 3)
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
        let Some(place) = site(s, w) else {
            self.aim = None;
            self.retry = s.tick + 60;
            return None;
        };
        let Some(bed) = bed else {
            self.aim = None;
            self.retry = s.tick + 60;
            let args = craft(s, w, stage)?;
            // A rejected workshop handoff can leave exactly the same kit.
            // Do not start that job again from another nearby stance.
            let output = args.s("item")?;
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
    fn final_portable_bed_is_reserved_during_end_preparation() {
        let (mut s, w, plan) = fixture();
        s.inventory[1] = Some(Item::new("ender_eye", 1));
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
