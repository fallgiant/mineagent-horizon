//! Inventory maintenance between survival steps. Native shift-click handles actual
//! component equality. Never carry a stack on the cursor or open an external cache.
use super::*;
use crate::snapshot::{Item, RecipeInfo};
use crate::workshop::find_recipe;

const MATERIALS: [(&str, &str); 6] = [
    ("coal", "coal_block"),
    ("iron_ingot", "iron_block"),
    ("raw_iron", "raw_iron_block"),
    ("raw_copper", "raw_copper_block"),
    ("raw_gold", "raw_gold_block"),
    ("gold_ingot", "gold_block"),
];

#[derive(Default)]
pub(super) struct Packing {
    // Do not unpack pre-existing blocks. Credit only observed gains
    // paired with consumption of the corresponding loose material.
    stored: [u32; MATERIALS.len()],
    watching: Option<(usize, u32, u32, u32)>,
    tried: Vec<(String, usize, u32)>,
    craft_after: u64,
    overflow: Option<String>,
    offhand_after: u64,
    discard_after: u64,
    aiming: Option<(BlockPos, u64, bool)>,
    last_spoil: Option<(String, u32, BlockPos)>,
    retried_spoil: bool,
}

fn regular(i: &Item) -> bool {
    i.plain_stack && i.id.starts_with("minecraft:")
        && i.damage == 0
        && i.max_damage == 0
        && i.enchantments.is_empty()
        && (1..=64).contains(&i.count)
}

fn stackable(i: &Item) -> bool {
    regular(i)
        && (inventory::is_throwaway(&i.id)
            || MATERIALS
                .iter()
                .any(|&(loose, block)| i.short() == loose || i.short() == block)
            || matches!(
                i.short(),
                "gravel" | "sulfur" | "cinnabar"
                    | "ender_pearl" | "ender_eye" | "blaze_rod" | "blaze_powder"
                    | "diamond" | "gold_nugget" | "iron_nugget" | "quartz" | "crying_obsidian"
                    | "soul_sand" | "nether_brick" | "fire_charge" | "bone" | "gunpowder"
                    | "beef" | "mutton" | "chicken" | "porkchop" | "cod" | "salmon" | "rabbit"
                    | "apple" | "golden_apple" | "carrot" | "potato" | "sweet_berries"
                    | "wheat" | "hay_block" | "melon_slice" | "firework_rocket"
                    | "sand"
                    | "stick"
                    | "flint"
                    | "leather"
                    | "feather"
                    | "string"
                    | "redstone"
                    | "charcoal"
                    | "torch"
                    | "obsidian"
                    | "wheat_seeds"
                    | "leaf_litter"
                    | "arrow"
                    | "spectral_arrow"
                    | "bread"
                    | "baked_potato"
                    | "golden_carrot"
                    | "cooked_beef"
                    | "cooked_porkchop"
                    | "cooked_chicken"
                    | "cooked_rabbit"
                    | "cooked_mutton"
                    | "cooked_cod"
                    | "cooked_salmon"
            )
            || i.short().ends_with("_wool")
            || i.short().ends_with("_planks")
            || i.short().ends_with("_log"))
}

fn transfer(s: &Snapshot, from: usize, to: usize) -> Vec<InvOp> {
    if (from < 9) != (to < 9) {
        return vec![InvOp::QuickMove { index: from }];
    }
    // Stage one stack on the opposite side of the inventory, shift it back into
    // its peers, then restore the displaced slot. No cursor state even on refusal.
    let index = if from < 9 {
        (9..36).find(|&j| s.item(j).is_none()).unwrap_or(35)
    } else {
        from
    };
    let hotbar = if from < 9 {
        from as u8
    } else {
        (0..9)
            .rev()
            .find(|&j| j != s.selected as usize && s.item(j).is_none())
            .unwrap_or(if s.selected == 8 { 7 } else { 8 }) as u8
    };
    let swap = InvOp::Swap { index, hotbar };
    vec![
        swap.clone(),
        InvOp::QuickMove {
            index: if from < 9 { index } else { hotbar as usize },
        },
        swap,
    ]
}

fn exact(r: &RecipeInfo, source: &str, n: usize, output: u32) -> bool {
    r.result_count == output
        && r.ingredients.len() == n
        && r.ingredients
            .iter()
            .all(|a| a.len() == 1 && inventory::normalize(&a[0]) == inventory::normalize(source))
}

// A furnace, its output and two new drops can consume four free
// slots. The extra margin is limited to opted-in solo credits runs.
fn early_room(args: &Json, s: &Snapshot) -> bool {
    args.b("discardSurplus") == Some(true) && solo_surface(args, s)
}

fn solo_surface(args: &Json, s: &Snapshot) -> bool {
    matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld") && solo_run(args, s)
}

fn solo_run(args: &Json, s: &Snapshot) -> bool {
    s.health >= 16. && s.food >= 16 && solo_identity(args, s)
}

fn solo_identity(args: &Json, s: &Snapshot) -> bool {
    args.b("creditsRun") == Some(true)
        && args.b("freshWorld") == Some(true)
        && s.in_world && s.integrated
        && s.pos.is_finite() && !s.gliding && s.vehicle.is_none()
        && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
}

fn late_supplies(args: &Json, s: &Snapshot) -> bool {
    solo_run(args, s) && !s.eye_in_water && s.vehicle_id.is_none()
        && !s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
        && (matches!(s.dimension.as_str(), "minecraft:the_end" | "the_end")
        || matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && ["ender_eye", "ender_pearl", "blaze_rod", "blaze_powder"].iter().any(|id| s.count(id) > 0))
}

// Bed jobs leave four spaces for supplies and need one more per
// nonstackable output. Only request reversible merges, never discards,
// when a returning expedition carries enough matching wool for more.
fn bed_room(args: &Json, s: &Snapshot, free: usize) -> bool {
    let target = crate::progression::fleece::TARGET as usize;
    if free >= 4 + target || !solo_surface(args, s) || args.b("endBeds") == Some(false)
        || s.count("ender_eye") < 12
    {
        return false;
    }
    let mut remaining = target;
    let mut colors = std::collections::BTreeMap::new();
    for item in s.inventory.iter().take(36).flatten() {
        if item.short().ends_with("_bed") && item.short() != "straw_bed" {
            remaining = remaining.saturating_sub(item.count as usize);
        } else if item.short().ends_with("_wool") && regular(item) {
            *colors.entry(item.short()).or_insert(0usize) += item.count as usize;
        }
    }
    let batches = colors.values().map(|n| n / 3).sum::<usize>().min(remaining);
    batches > 0 && free < 4 + batches
}

impl Packing {
    fn merge(&mut self, s: &Snapshot) -> Option<Vec<InvOp>> {
        self.merge_mode(s, false)
    }

    fn merge_mode(&mut self, s: &Snapshot, urgent: bool) -> Option<Vec<InvOp>> {
        for from in (9..36).chain(0..9) {
            if urgent && from < 9 { continue; }
            let Some(i) = s.item(from).filter(|i| stackable(i) && i.count < crate::workshop::stack_limit(&i.id)) else {
                continue;
            };
            let slots = (0..36).filter(|&j| s.item(j).is_some_and(|v| v.id == i.id)).count();
            let key = (i.id.clone(), slots, s.count(&i.id));
            if slots < 2 || self.tried.contains(&key) {
                continue;
            }
            let limit = crate::workshop::stack_limit(&i.id);
            for across in [true, false] {
                if urgent && !across { break; }
                let mut room = 0;
                for to in 0..36 {
                    if from == to || ((from < 9) != (to < 9)) != across {
                        continue;
                    }
                    let Some(v) = s.item(to).filter(|v| v.id == i.id && regular(v)) else {
                        continue;
                    };
                    room += limit.saturating_sub(v.count);
                    if room >= i.count {
                        // An early merge never needs to displace equipment
                        // from a full hotbar while there is still room.
                        if !across && s.inventory.iter().take(36).filter(|i|i.is_none()).count() >= 4
                            && !(0..36).any(|j| (j<9)!=(from<9) && j!=s.selected as usize && s.item(j).is_none())
                        { continue; }
                        // An unchanged quantity and stack count after a click can
                        // indicate invisible component differences. Don't spin.
                        self.tried.push(key);
                        return Some(transfer(s, from, to));
                    }
                }
            }
        }
        None
    }

    fn reconcile(&mut self, s: &Snapshot) {
        if let Some((k, old, loose, requested)) = self.watching.take() {
            let now = s.count(MATERIALS[k].1);
            let consumed = loose.saturating_sub(s.count(MATERIALS[k].0));
            self.stored[k] += now.saturating_sub(old).min(requested).min(consumed / 9);
            self.stored[k] = self.stored[k].saturating_sub(old.saturating_sub(now));
        }
        for (k, (_, block)) in MATERIALS.iter().enumerate() {
            self.stored[k] = self.stored[k].min(s.count(block));
        }
        self.tried.retain(|(id, slots, total)| {
            s.count(id) == *total && (0..36).filter(|&j| s.item(j).is_some_and(|v| v.id == *id)).count() == *slots
        });
    }

    fn craft(&self, s: &Snapshot, free: usize) -> Option<(usize, bool, u32)> {
        for (k, (loose, block)) in MATERIALS.into_iter().enumerate() {
            let n = s.count(loose);
            let b = s.count(block);
            if s.offhand().is_some_and(|i| i.short() == loose || i.short() == block)
                || s.inventory
                    .iter()
                    .flatten()
                    .any(|i| (i.short() == loose || i.short() == block) && !regular(i))
            {
                continue;
            }
            if self.stored[k] > 0
                && n <= 16
                && (free > 0 || n > 0)
                && find_recipe(s, loose).is_some_and(|r| r.fits_2x2() && exact(r, block, 1, 9))
            {
                return Some((k, false, 9));
            }
            // Reserve room for collection and station recovery. Save a real
            // slot after accounting for the output, retaining >= 48 loose units.
            if !(1..=3).contains(&free) || s.count("crafting_table") == 0 || n <= 64 {
                continue;
            }
            let extra_slot = u32::from(b.is_multiple_of(64));
            let Some(limit) = (n.div_ceil(64)).checked_sub(1 + extra_slot) else {
                continue;
            };
            let make = (n - limit * 64).div_ceil(9);
            if n.saturating_sub(9 * make) < 48 || make > 64 - b % 64 {
                continue;
            }
            if find_recipe(s, block).is_some_and(|r| exact(r, loose, 9, 1))
                && s.recipes.iter().any(|r| {
                    inventory::normalize(&r.result) == inventory::normalize(loose)
                        && r.fits_2x2()
                        && exact(r, block, 1, 9)
                })
            {
                return Some((k, true, make));
            }
        }
        None
    }

    // A loose drop can fill the slot before the next plan. Wait only
    // for a confirmed discard, never for a refused click or a repickup.
    pub(super) fn refill_deadline(&self, s: &Snapshot) -> Option<u64> {
        let (id, remaining, _) = self.last_spoil.as_ref()?;
        (s.millis < self.discard_after && self.discard_after - s.millis <= 5000
            && s.count(id) == *remaining && (0..36).all(|i| s.item(i).is_some()))
            .then_some(self.discard_after)
    }

    fn nearby_spoil(&self, s: &Snapshot) -> bool {
        self.last_spoil.as_ref().is_some_and(|(id, expected, at)|
            s.count(id) > *expected && at.dist_sqr(s.feet()) < 36)
    }

    // A vertical shaft can funnel a thrown stack straight back into the
    // only free slot. Permit one more attempt, only after the first click
    // had time to settle. A second refusal must stop at this location.
    fn retry_spoil(&self, args: &Json, s: &Snapshot, free: usize) -> bool {
        free == 0 && !self.retried_spoil && self.nearby_spoil(s)
            && (iron_descent(args, s) || (probe_load(args,s)
                && self.last_spoil.as_ref().is_some_and(|(id,expected,_)|
                    *expected == 192 && s.count(id) < 256)))
            && s.millis.saturating_add(3500) >= self.discard_after
    }

    // Only explicitly opted-in fresh starts may discard mining spoil.
    // Preserve three full stacks. Surface byproducts may instead rely
    // on three untouched stacks of regular cobblestone for scaffolding.
    fn spoil_candidate(&self, args: &Json, s: &Snapshot, free: usize, uphill: bool) -> Option<(usize, bool)> {
        if args.b("freshWorld") != Some(true) || args.b("discardSurplus") != Some(true)
            || free > 4 || (free > 2 && !early_room(args,s)) || (s.millis < self.discard_after && !self.retry_spoil(args,s,free))
        {
            return None;
        }
        // A long descent can leave three full stacks plus a tiny fourth
        // stack of each stone. In the Nether, keep one slot each for
        // nuggets, the ingot output and the first rod. Prefer the smallest
        // surplus and never combine materials to justify a discard.
        let nether = matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
            && solo_run(args, s) && s.vehicle_id.is_none() && !s.eye_in_water
            && !s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit));
        let descent = free <= 1 && iron_descent(args, s);
        let late = free <= 2 && late_supplies(args, s);
        let probe = free == 0 && probe_load(args,s);
        // A previous gallery's fourth deepslate tail occupies a slot
        // throughout the upper stone layer. Keep the cobble receiving
        // stack and three whole stacks of each primary material.
        let upper = uphill && free < 2 && upper_probe(args,s) && full_stacks(s,"cobblestone") >= 3;
        let slot = (9..36).filter_map(|slot| {
            let it = s.item(slot)?;
            if !regular(it) || !matches!(it.short(),
                "cobblestone" | "cobbled_deepslate" | "andesite" | "granite" | "diorite")
            {
                return None;
            }
            let matching = s.inventory.iter().take(36).flatten()
                .filter(|other| regular(other) && other.id == it.id);
            let surplus = if it.count == 64 {
                matching.map(|other| other.count).sum::<u32>() >= 256
            } else if nether || descent || late || upper && it.short() == "cobbled_deepslate" {
                matching.filter(|other| other.count == 64).take(3).count() == 3
            } else {
                // Keep the usual bulk release when a fourth full stack
                // exists. Only a smaller isolated tail needs this exception.
                probe && matching.filter(|other| other.count == 64).take(4).count() == 3
            };
            surplus.then_some((it.count, slot))
        }).min().map(|(_,slot)| slot).or_else(|| surface_tail(args, s, free))
            // A full deep pack can have six reserved scaffold stacks and
            // a second, partial decorative stone stack. Keep the full
            // matching stack and apply the same strict dry throw as spoil.
            .or_else(|| (probe && full_stacks(s,"cobbled_deepslate") >= 3
                && full_stacks(s,"cobblestone") >= 3).then(|| {
                (9..36).filter_map(|index| {
                    let it = s.item(index)?;
                    (regular(it) && it.count < 64
                        && matches!(it.short(), "diorite" | "granite" | "andesite" | "tuff")
                        && full_stacks(s,it.short()) > 0).then_some((it.count,index))
                }).min().map(|(_,index)| index)
            }).flatten())
            // Plain mineral bands can fill two slots each before the first
            // diamond. Only free a redundant storage stack. These minerals
            // never count toward the scaffold reserve.
            .or_else(|| (descent || probe).then(|| {
                (9..36).filter_map(|index| {
                    let it = s.item(index)?;
                    (regular(it) && matches!(it.id.as_str(), "minecraft:cinnabar" | "minecraft:sulfur")
                        && full_stacks(s, it.short()) > usize::from(it.count == 64))
                        .then_some((it.count, index))
                }).min().map(|(_, index)| index)
            }).flatten())
            .or_else(|| (nether && free == 0).then(|| nether_tail(args, s, false)).flatten())?;
        // At the stone/deepslate transition a seven-item tail can be the
        // only space for the very next drop. Preserve both receiving stacks
        // by choosing a full surplus of the other material where possible.
        // Keep the stricter probe release checks even for that full stack.
        let probe_release = probe && !late && s.item(slot)?.count < 64;
        let slot = if probe_release && !self.nearby_spoil(s) {
            mixed_stone_surplus(s, slot).unwrap_or(slot)
        } else { slot };
        // A refused click or an immediate pickup leaves the quantity
        // unchanged. Don't keep dropping into the same wall. Apply the
        // same guard to healthy solo credits runs down to the last slot.
        // Emergency food packing retains its original stricter slot gate.
        if (free > 2 || early_room(args, s) || free < 2 && surface_margin(args, s) || nether || late)
            && self.nearby_spoil(s)
            && !(self.retry_spoil(args,s,free) && self.last_spoil.as_ref().is_some_and(|(id,expected,_)|
                s.item(slot).is_some_and(|it| it.id == *id && s.count(id) == *expected + it.count)))
        {
            return None;
        }
        Some((slot, probe_release))
    }

    fn spoil(&mut self, args: &Json, s: &Snapshot, free: usize, uphill: bool, incoming: &[String]) -> Option<usize> {
        let (mut slot, _) = self.spoil_candidate(args, s, free, uphill)?;
        // Discarding a partial stack of the very rock ahead immediately
        // consumes the new slot again. Only rerank the existing incidental
        // surface candidates, never a bulk release or retry after pickup.
        if uphill && free == 1 && !incoming.is_empty() && upper_probe(args, s)
            && !self.nearby_spoil(s) && incidental_tail(s) == Some(slot)
            && s.item(slot).is_some_and(|it| incoming.iter().any(|id| id == it.short()))
        {
            slot = incidental_tail_except(s, incoming).unwrap_or(slot);
        }
        let item = s.item(slot)?;
        self.aiming = None;
        self.retried_spoil = self.nearby_spoil(s);
        self.last_spoil = Some((item.id.clone(), s.count(&item.id).saturating_sub(item.count), s.feet()));
        self.discard_after = s.millis.saturating_add(5000);
        Some(slot)
    }

    fn overflow(&mut self, s: &Snapshot, free: usize, keep_feathers: bool) -> Option<InvOp> {
        // Temporarily carry inert byproducts. No placeable, edible or usable
        // item may occupy the offhand during normal interaction.
        if s.millis < self.offhand_after {
            return None;
        }
        let index = if let Some(i) = s.offhand() {
            if self.overflow.as_deref() != Some(i.id.as_str()) {
                self.overflow = None;
                return None;
            }
            (0..36)
                .find(|&j| {
                    s.item(j)
                        .is_some_and(|v| matches!(v.short(), "shield" | "totem_of_undying"))
                })
                .or_else(|| (free >= 4).then(|| (0..36).find(|&j| s.item(j).is_none())).flatten())?
        } else {
            if free > 1 || s.count("shield") + s.count("totem_of_undying") > 0 {
                return None;
            }
            let j = (9..36).chain(0..9).find(|&j| {
                s.item(j).is_some_and(|v| {
                    // Dimension changes clear the packing ledger. A parked
                    // feather would be outside the arrow recipe's 36 slots.
                    regular(v) && ((!keep_feathers && v.short() == "feather")
                        || matches!(v.short(), "leather" | "rabbit_hide" | "bone" | "gunpowder"))
                })
            })?;
            self.overflow = Some(s.item(j)?.id.clone());
            j
        };
        self.offhand_after = s.millis + 5000;
        Some(InvOp::Swap { index, hotbar: 40 })
    }
}

// At 15 hunger the mission is still gathering, and the first new
// substrate can use the last slot before the next meal or workstation.
// Limit this extra allowance to redundant stone on healthy solo starts.
fn surface_margin(args: &Json, s: &Snapshot) -> bool {
    s.food > 14 && s.health >= 16. && args.b("discardSurplus") == Some(true)
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && solo_identity(args, s)
        && ["ender_eye", "ender_pearl", "blaze_rod", "blaze_powder"].iter().all(|id| s.count(id)==0)
}

// After returning to the surface, a single free slot is often spent on
// the first animal drop before the second can be collected. Keep room for
// both while quiet. Prefer a tail already backed by a full matching stack.
// Dirt, gravel, fuel, crops and food (including emergency food) stay put.
// After consuming eight blocks to craft a furnace, keep every remaining
// scaffold and release only a partial stack of incidental decorative stone.
fn furnace_output(args: &Json, s: &Snapshot) -> bool {
    if s.count("furnace") == 0 || s.count("chicken") == 0 || s.count("crafting_table") == 0
        || !solo_identity(args,s) || s.feet().y < 48 || s.inventory_pending
        || args.b("discardSurplus") != Some(true)
        || !matches!(s.dimension.as_str(),"overworld"|"minecraft:overworld")
        || crate::progression::deep_meal::reserve(s) != 0 { return false; }
    let reserve = |id: &str| s.inventory.iter().take(36).flatten()
        .filter(|i| regular(i) && i.short()==id).map(|i|i.count).sum::<u32>().min(192);
    reserve("cobblestone") + reserve("cobbled_deepslate") >= 376
}

fn chicken_room(args: &Json, s: &Snapshot) -> bool {
    solo_identity(args,s) && s.feet().y >= 48 && !s.inventory_pending
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && args.b("discardSurplus") == Some(true)
        && full_stacks(s,"cobblestone") >= 3 && full_stacks(s,"cobbled_deepslate") >= 3
        && crate::progression::deep_meal::reserve(s) == 0
        && s.count("crafting_table") > 0
        && (s.count("chicken") > 0 || s.entities.iter().any(|e|
            e.short_kind()=="chicken" && e.pos.distance_sqr(s.pos) <= 64.
                && crate::forage::prey(s,e,true).is_some()))
}

fn surface_tail(args: &Json, s: &Snapshot, free: usize) -> Option<usize> {
    // The normal surface margin closes as health drops. A returning
    // miner may still have six full scaffold stacks plus two tails and
    // no place for the first food drop. Preserve all six full stacks.
    let output = free == 0 && furnace_output(args,s);
    let hungry = (free == 0 || free == 1 && chicken_room(args,s)) && (s.food <= 14 || s.health < 14.)
        && s.health > args.f("retreatHealth").unwrap_or(9.).clamp(9.,20.) as f32
        && args.b("discardSurplus") == Some(true) && solo_identity(args,s)
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && crate::progression::deep_meal::reserve(s) == 0
        && (output || full_stacks(s,"cobblestone") >= 3 && full_stacks(s,"cobbled_deepslate") >= 3);
    if free >= 2 || s.feet().y < 48 || (!hungry && !surface_margin(args,s)) || s.eye_in_water
        || s.vehicle_id.is_some()
        || s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
    { return None; }
    if s.inventory_pending { return None; }
    if hungry {
        return (9..36).filter_map(|slot| {
            if output { return None; }
            let it = s.item(slot)?;
            (regular(it) && it.count < 64 && matches!(it.short(), "cobblestone" | "cobbled_deepslate"))
                .then_some((it.count,slot))
        }).min().map(|(_,slot)|slot).or_else(|| {
            // A partial scaffold stack in the hotbar is never eligible.
            // Keep the same six full stacks, fuel, logs and cooking kit.
            if !output && !chicken_room(args,s) { return None; }
            (9..36).filter_map(|slot| {
                let it = s.item(slot)?;
                (regular(it) && it.count < 64 && matches!(it.short(),"andesite"|"diorite"|"granite"|"tuff"))
                    .then_some((it.count,slot))
            }).min().map(|(_,slot)|slot)
        });
    }
    // A surface meal can require the last two slots in succession for
    // fuel and cooked output. Unlike a loaded mine departure, this case
    // has no travel ration yet and no uphill stair to authorize a throw.
    // Keep six full stacks and do not touch the hotbar or equipment.
    if early_room(args,s) && s.count("furnace") > 0
        && crate::progression::deep_meal::reserve(s) == 0
        && s.inventory.iter().take(36).flatten().any(|it| matches!(it.short(),
            "beef" | "mutton" | "chicken" | "porkchop" | "cod" | "salmon" | "rabbit"))
        && full_stacks(s,"cobblestone") >= 3 && full_stacks(s,"cobbled_deepslate") >= 3
        && let Some((_,slot)) = (9..36).filter_map(|slot| {
            let it = s.item(slot)?;
            (regular(it) && it.count < 64 && matches!(it.short(),"cobblestone" | "cobbled_deepslate"))
                .then_some((it.count, slot))
        }).min()
    {
        return Some(slot);
    }
    incidental_tail(s)
}

// With no empty slot, a final ingredient can lock out its own recipe.
// Release only a storage byproduct. Keep three untouched cobble stacks
// and three more full build stacks, including at least two deepslate.
// A full andesite stack counts as scaffold, never tuff, dirt or gravel.
fn nether_tail(args: &Json, s: &Snapshot, after_trade: bool) -> Option<usize> {
    let deep = full_stacks(s, "cobbled_deepslate");
    if deep < 2 || deep == 2 && full_stacks(s, "andesite") == 0 { return None; }
    let eyes = s.count("ender_eye");
    let pearls = s.count("ender_pearl");
    let powder = s.count("blaze_powder");
    let blaze = powder + 2 * s.count("blaze_rod");
    let reserve = args.i("eyeReserve").unwrap_or(2);
    if !(0..=32).contains(&reserve) { return None; }
    let missing = (12 + reserve as u32).saturating_sub(eyes);
    if missing == 0 { return None; }
    let funded = pearls >= missing && blaze >= missing;
    let output_blocked = funded && if powder < missing {
        !crate::workshop::can_accept(s, &Item::new("blaze_powder", 2 * (missing - powder).div_ceil(2)))
    } else {
        !crate::workshop::can_accept(s, &Item::new("ender_eye", missing))
    };
    let collecting = eyes == 0 && (pearls == 0 || blaze == 0)
        && (pearls > 0 || blaze > 0 || s.count("gold_ingot") > 0 || s.count("gold_nugget") >= 9);
    // A partial pearl roll can fill the pack while further offers remain.
    // Only the post-payment receipt authorizes that additional window.
    if !collecting && !output_blocked && !(after_trade && pearls < missing) {
        return None;
    }
    incidental_tail(s)
}

fn full_stacks(s: &Snapshot, id: &str) -> usize {
    s.inventory.iter().take(36).flatten()
        .filter(|it| regular(it) && it.short() == id && it.count == 64).count()
}

fn incidental_tail(s: &Snapshot) -> Option<usize> {
    incidental_tail_except(s, &[])
}

fn incidental_tail_except(s: &Snapshot, incoming: &[String]) -> Option<usize> {
    if full_stacks(s, "cobblestone") < 3 { return None; }
    (9..36).filter_map(|slot| {
        let it = s.item(slot)?;
        if !regular(it) || it.count == 64
            || !matches!(it.short(), "andesite" | "granite" | "diorite" | "tuff")
        { return None; }
        if incoming.iter().any(|id| id == it.short()) { return None; }
        let unique = full_stacks(s, it.short()) == 0;
        if s.food < 16 && unique {return None;}
        Some((unique, it.count, slot))
    }).min().map(|(_,_,slot)| slot)
}

fn upper_probe(args: &Json, s: &Snapshot) -> bool {
    s.feet().y >= 48 && early_room(args,s) && surface_margin(args,s)
        && s.count("water_bucket") > 0 && s.count("obsidian") == 0
        && crate::progression::deep_meal::reserve(s) >= 8
        && s.count("diamond_pickaxe") + s.count("netherite_pickaxe") > 0
        && !s.eye_in_water && s.vehicle_id.is_none()
        && !s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
}

fn iron_descent(args: &Json, s: &Snapshot) -> bool {
    s.feet().y < 48 && early_room(args,s) && s.count("iron_pickaxe") > 0
        && s.count("water_bucket") > 0 && s.count("diamond_pickaxe") + s.count("netherite_pickaxe") == 0
        && !s.eye_in_water && s.vehicle_id.is_none()
        && !s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
}

// Leave room for any mix of the next flight's ordinary stone drops.
fn mixed_stone_surplus(s: &Snapshot, tail: usize) -> Option<usize> {
    let room = 3 * crate::progression::deep_meal::FLIGHT as u32;
    let stack = s.item(tail)?;
    let other = match stack.short() {
        "cobblestone" => "cobbled_deepslate",
        "cobbled_deepslate" => "cobblestone",
        _ => return None,
    };
    if stack.count > 64 - room {
        return None;
    }
    // The original partial candidate already has three full matching
    // stacks. Require four full stacks of its counterpart, one outside
    // the hotbar, plus a separate usable partial stack of that material.
    let mut full = 0;
    let mut partial = false;
    let mut release = None;
    for (index, item) in s.inventory.iter().take(36).enumerate() {
        let Some(it) = item
            .as_ref()
            .filter(|it| it.short() == other && regular(it))
        else {
            continue;
        };
        if it.count == 64 {
            full += 1;
            if index >= 9 && release.is_none() {
                release = Some(index);
            }
        } else if it.count <= 64 - room {
            partial = true;
        }
    }
    if full >= 4 && partial {
        return release;
    }
    // When both primary stone reserves are down to three stacks, the
    // first new deepslate is the only place to receive the next flight.
    // Dropping it can look just like picking it back up after four steps.
    // Keep that receiving stack by releasing a duplicate incidental tail
    // instead. Require a full matching stack and leave both 192 reserves.
    if full < 3 { return None; }
    (9..36).filter_map(|slot| {
        let it = s.item(slot)?;
        if !regular(it) || it.count >= 64
            || !matches!(it.short(), "granite" | "andesite" | "diorite" | "tuff")
            || !s.inventory.iter().take(36).flatten()
                .any(|v| regular(v) && v.id == it.id && v.count == 64)
        {
            return None;
        }
        Some((it.count,slot))
    }).min().map(|(_,slot)|slot)
}

// The first deepslate can consume the only free slot even with a
// fourth stack of surface cobble. Only a fully funded private probe may
// clear this slot. The actual throw also requires a usable dry lane.
fn probe_load(args: &Json, s: &Snapshot) -> bool {
    s.feet().y < 48 && early_room(args,s) && s.count("obsidian")==0
        && s.count("water_bucket")>0 && s.count("diamond_pickaxe")+s.count("netherite_pickaxe")>0
        && !s.eye_in_water && s.vehicle_id.is_none()
        && crate::progression::deep_meal::reserve(s)>=8
        && !s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
}

// Preview the exact storage stack that would open a second slot.
// Preserve receiving tails, hotbar stock and three whole stacks of this
// material. The active probe must independently prove the next flight.
fn gallery_load(args: &Json, s: &Snapshot, free: usize, slot: usize) -> Option<Snapshot> {
    if free != 1 || s.inventory_pending || s.feet().y < crate::progression::deep_meal::BANK_Y
        || !(9..36).contains(&slot) || !probe_load(args, s)
    { return None; }
    let it = s.item(slot)?;
    if it.count != 64 || !regular(it)
        || !matches!(it.short(), "cobblestone" | "cobbled_deepslate")
        || full_stacks(s, it.short()) < 4
    { return None; }
    let mut after = s.clone();
    after.inventory[slot] = None;
    Some(after)
}

// Throw into a cleared gallery. In an isolated shaft, maximize the
// pickup window for a newly mined drop by tossing the stack upward.
fn mine_throw(s: &Snapshot, w: &dyn BlockView) -> Option<(f32, f32)> {
    let f = s.feet();
    let air = |q| w.block(q).is_some_and(|b| b.is_air());
    let dry = |q| w.block(q).is_some_and(|b| b.full() && b.standable() && !b.falls
        && !b.dangerous && !b.unsafe_floor && b.fluid == crate::blocks::Fluid::None);
    if !air(f) || !air(f.up()) || !dry(f.down()) { return None; }
    for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
        if (1..=3).all(|d| {
            let q = f.offset(dx*d,0,dz*d);
            air(q) && air(q.up()) && dry(q.down())
        }) {
            return Some((crate::geom::yaw_of(f.offset(dx*3,0,dz*3).bottom_center().sub(s.pos)), 0.));
        }
    }
    stair_throw(s, w).or_else(|| (2..=5).all(|h| air(f.offset(0,h,0))).then_some((s.yaw,-90.)))
}

// Aim along the cleared ascending tunnel. The item is released below
// eye height and must clear the second riser to stay behind the player.
fn stair_throw(s: &Snapshot, w: &dyn BlockView) -> Option<(f32, f32)> {
    let origin = s.feet();
    if !w.block(origin.up().up())?.is_air() { return None; }
    for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
        if (1..=2).all(|d| {
            let p = origin.offset(dx*d,d,dz*d);
            w.block(p.down()).is_some_and(|b| b.full() && b.standable() && !b.falls
                && !b.unsafe_floor && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
                && (0..3).all(|h| w.block(p.offset(0,h,0)).is_some_and(|b| b.is_air()))
        }) {
            let target = origin.offset(dx*2,2,dz*2).bottom_center();
            return Some((crate::geom::yaw_of(target.sub(s.pos)), -42.));
        }
    }
    None
}

impl Brain {
    fn discard_spoil(&mut self, args: &Json, s: &Snapshot, free: usize, w: &dyn BlockView) -> bool {
        let descent = iron_descent(args, s);
        // Do not fall through to an unaimed throw if the authorizing
        // conditions changed while turning, including another player joining.
        if self.packing.aiming.is_some_and(|(p,..)| p == s.feet())
            && (!early_room(args, s) || s.eye_in_water || s.vehicle_id.is_some()
                || s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit)))
        { return false; }
        let lane = (free <= 4 && upper_probe(args,s)).then(|| stair_throw(s,w)).flatten();
        let upper = lane.is_some();
        if self.packing.aiming.is_some_and(|(p,_,strict)| p == s.feet() && strict)
            && s.feet().y >= 48 && !upper
        { return false; }
        let candidate = self.packing.spoil_candidate(args,s,free,upper);
        let gallery = candidate.is_some_and(|(slot,_)|
            self.campaign.as_ref().is_some_and(|c|
                gallery_load(args,s,free,slot).is_some_and(|after| c.gallery_room(&after,w))));
        // A descent from a high plateau can run for many flights above
        // Y48. Throwing straight into the next cut there reclaims the stack
        // immediately. Require the same uphill proof as deeper staircases.
        let candidate = candidate.map(|(slot,strict)| (slot,strict || gallery || upper));
        if self.packing.aiming.is_some_and(|(p,_,strict)| p == s.feet() && strict)
            && !candidate.is_some_and(|(_, strict)| strict)
        {
            self.packing.aiming = None;
            return false;
        }
        if (descent || upper || s.feet().y < 48 && early_room(args,s) && s.count("water_bucket") > 0
            && (s.count("diamond_pickaxe") > 0 || s.count("netherite_pickaxe") > 0))
            && let Some((slot, probe_release)) = candidate
        {
            // Between deep probe flights the water bucket is reused in
            // place. All ten obsidian fit in one slot. A stocked, fed
            // miner need not discard another stack for a hypothetical
            // workshop after the throw cooldown expires. A new material
            // consuming that last slot immediately restores eligibility.
            if !descent && !gallery && !upper && free > 0 && crate::progression::deep_meal::equipped(s, 0)
                && crate::progression::deep_meal::reserve(s) >= 8
            {
                self.packing.aiming = None;
                return false;
            }
            // Never keep an authorized throw queued across a turn. On
            // every snapshot re-check stock, ground, threats and the stair.
            if probe_release && !gallery && !upper {
                // Check the entire departure budget with this one slot
                // available. Real inventory still gates actual movement.
                let mut after = s.clone();
                after.inventory[slot] = None;
                if !crate::progression::deep_meal::equipped(&after,0) { return false; }
            }
            let aim = if upper {
                if s.inventory_pending || !w.block(s.feet().down()).is_some_and(|b|
                    b.full() && b.standable() && !b.unsafe_floor && !b.falls && !b.dangerous
                    && b.fluid == crate::blocks::Fluid::None)
                    || ![s.feet(),s.feet().up()].into_iter().all(|p|w.block(p).is_some_and(|b|b.is_air()))
                { return false; }
                lane
            } else if descent || probe_release { mine_throw(s,w) } else { stair_throw(s,w) };
            // Prefer an empty horizontal gallery, then the cleared stair.
            // A vertical toss would come straight back before the next flight.
            if probe_release && aim.is_none_or(|(_,pitch)|pitch == -90.) { return false; }
            // A shaft toss buys time for an immediate pickup only. When
            // a slot is already free prefer the next dry gallery or stair.
            if descent && (aim.is_none() || free > 0 && aim.is_some_and(|(_,p)| p == -90.)) {
                return false;
            }
            let previous = self.packing.aiming.filter(|(p,..)| *p==s.feet());
            if previous.is_some() && aim.is_none() { return false; }
            if let Some((yaw,pitch)) = aim {
                let since = previous.map_or(s.millis, |(_,at,_)| at);
                let elapsed = s.millis.saturating_sub(since);
                if elapsed >= 500 { return false; }
                if elapsed < 100 || crate::geom::wrap_degrees(s.yaw-yaw).abs()>3.
                    || (s.pitch-pitch).abs()>3.
                {
                    self.packing.aiming = Some((s.feet(), since, probe_release));
                    self.pending_look = Some((yaw,pitch));
                    return true;
                }
            }
        }
        if free <= 2 && (matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
            || late_supplies(args, s))
            && (!w.block(s.feet()).is_some_and(|b| b.is_air())
                || !w.block(s.feet().down()).is_some_and(|b| b.full() && b.standable()
                    && !b.unsafe_floor && !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None))
        {
            return false;
        }
        if free < 2 && surface_tail(args,s,free).is_some()
            && (!w.block(s.feet().down()).is_some_and(|b| b.full() && b.standable()
                && !b.unsafe_floor && !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None))
        { return false; }
        let incoming = if upper && free == 1 && candidate.is_some_and(|(i, _)| incidental_tail(s) == Some(i)) {
            self.campaign.as_ref().and_then(|c| c.stair_materials(s, w))
        } else { None };
        let Some(index) = self.packing.spoil(args, s, free, upper, incoming.as_deref().unwrap_or_default()) else {
            return false;
        };
        self.pending_inventory.push_back(InvOp::Throw { index, all: true });
        let item = s.item(index).unwrap();
        self.event("packing_discard_requested", Json::obj()
            .with("item", item.id.as_str()).with("slot", index).with("count", item.count));
        true
    }

    fn can_pack(&self, args: &Json, s: &Snapshot) -> bool {
        if args.s("goal") != Some("dragon")
            || args.b("pinnedGather") != Some(true)
            || s.inventory.len() < 41
            || !s.on_ground
            || s.creative
            || s.dead
            || self.eating.is_some()
            || self.combat.order.is_some()
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.screen_open
            || s.menu.is_some()
            || s.on_fire
            || s.in_water
            || s.in_lava
            || s.using_item
            || !self.pending_inventory.is_empty()
            || self.jobs.running().is_some()
            || self.workshop.busy()
            || s.entities
                .iter()
                .any(|e| e.alive && e.pos.distance_sqr(s.pos) < 144.
                    && (e.targeting_me || e.fuse_lit || e.hostile
                        && !(crate::progression::neutral_piglin(s, e) && solo_run(args, s))))
        {
            return false;
        }
        true
    }

    // The caller must be processing the one-tick receipt from Barter.
    // Never touch a paid offer, or make a room check itself authorize a drop.
    pub(super) fn pack_after_barter(&mut self, stage: &Json, receipt: &Json, s: &Snapshot, w: &dyn BlockView) -> bool {
        if receipt.b("barterPack") != Some(true) || stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true) || stage.b("discardSurplus") != Some(true)
            || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            || s.count("gold_ingot") <= 1 || !crate::barter::protected(s)
            || (0..36).any(|slot| s.item(slot).is_none()) || s.eye_in_water || s.vehicle_id.is_some()
            || s.entities.iter().any(|e| e.alive && (e.targeting_me || e.fuse_lit))
        { return false; }
        let args = stage.clone().with("goal","dragon").with("creditsRun",true).with("pinnedGather",true);
        if !solo_run(&args,s) || !self.can_pack(&args,s) { return false; }
        // Try one ordinary cross-inventory merge before sacrificing anything.
        if let Some(ops) = self.packing.merge_mode(s,true) {
            self.pending_inventory.extend(ops);
            self.event("packing_merge_requested",Json::obj().with("barter",true));
            return true;
        }
        // Prefer a small duplicate pile. Keep at least one full regular stack
        // for flint. Never remove potions, books, boots or any hotbar item.
        if s.millis < self.packing.discard_after || self.packing.nearby_spoil(s)
            || !s.yaw.is_finite() || !(-20.0..=25.0).contains(&s.pitch)
        { return false; }
        let gravel = |slot| s.item(slot).filter(|it| regular(it) && it.short()=="gravel");
        let Some((count,index)) = (9..36).filter_map(|slot| {
            let it = gravel(slot)?;
            (0..36).any(|j| j != slot && gravel(j).is_some_and(|i| i.count == 64))
                .then_some((it.count,slot))
        }).min().or_else(|| {
            let slot = nether_tail(&args, s, true)?;
            Some((s.item(slot)?.count,slot))
        }) else { return false; };
        // Never turn away from the trader or depend on a future aim command.
        // A closed wall could return the pile as a spurious next receipt.
        let forward = crate::geom::view_vector(s.yaw,0.);
        if !(0..=8).all(|step| {
            let p = s.pos.add(forward.scale(step as f64 * 0.5)).block();
            w.block(p).is_some_and(|b| b.is_air()) && w.block(p.up()).is_some_and(|b| b.is_air())
                && w.block(p.down()).is_some_and(|b| b.full() && b.standable() && !b.falls
                    && !b.dangerous && !b.unsafe_floor && b.fluid==crate::blocks::Fluid::None)
        }) { return false; }
        let item = &s.item(index).unwrap().id;
        self.packing.last_spoil = Some((item.clone(),s.count(item)-count,s.feet()));
        self.packing.discard_after = s.millis + 5000;
        self.packing.retried_spoil = false;
        self.pending_inventory.push_back(InvOp::Throw{index,all:true});
        self.event("packing_discard_requested",Json::obj().with("item",item.as_str())
            .with("slot",index).with("count",count).with("barter",true));
        true
    }

    // Do not replace the pending verification with a maintenance job.
    // Re-open the pickup window only for a completely full pack.
    pub(super) fn make_pickup_room(&mut self, args: &Json, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.can_pack(args, s) && iron_descent(args, s)
            && (0..36).all(|j| s.item(j).is_some())
            && self.discard_spoil(args, s, 0, w)
    }

    pub(super) fn pack_supplies(&mut self, args: &Json, s: &Snapshot, w: &dyn BlockView) -> bool {
        if !self.can_pack(args, s) { return false; }
        let free = (0..36).filter(|&j| s.item(j).is_none()).count();
        // An injured or hungry player needs room for food. Skip all other
        // maintenance and resume foraging as soon as one slot is available.
        if s.health < 14. || s.food <= 14 {
            let retreat = args.f("retreatHealth").unwrap_or(9.).clamp(9., 20.) as f32;
            if s.health <= retreat || free > 1 || free == 1 && !chicken_room(args,s) { return false; }
            // Before sacrificing a stack for food, try one cursor-free
            // cross-inventory merge. Never stage a tool swap in danger.
            if free == 0 && solo_identity(args, s) && s.health >= 14. {
                self.packing.reconcile(s);
                if let Some(ops) = self.packing.merge_mode(s, true) {
                    self.pending_inventory.extend(ops);
                    self.event("packing_merge_requested", Json::obj().with("free", 0).with("urgent", true));
                    return true;
                }
            }
            return self.discard_spoil(args, s, free, w);
        }
        self.packing.reconcile(s);
        if (free <= 3 || (free == 4 && early_room(args,s)) || bed_room(args, s, free))
            && let Some(ops) = self.packing.merge(s)
        {
            self.pending_inventory.extend(ops);
            self.event("packing_merge_requested", Json::obj().with("free", free as u32));
            return true;
        }
        let keep_feathers = args.b("creditsRun") == Some(true) && args.b("freshWorld") == Some(true);
        if let Some(op) = self.packing.overflow(s, free, keep_feathers) {
            self.pending_inventory.push_back(op);
            self.event("packing_offhand_requested", Json::obj().with("free", free as u32));
            return true;
        }
        if self.discard_spoil(args, s, free, w) {
            return true;
        }
        // A neutral trading partner can wait for menu-free inventory
        // moves, but never relax workstation clearance while near mobs.
        if s.millis < self.packing.craft_after
            || s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(s.pos) < 144.)
        {
            return false;
        }
        let Some((k, pack, count)) = self.packing.craft(s, free) else {
            return false;
        };
        let (loose, block) = MATERIALS[k];
        let item = if pack { block } else { loose };
        let spec = Json::obj()
            .with("item", item)
            .with("count", count)
            .with("autoCraftingTable", pack);
        self.packing.craft_after = s.millis + 30_000;
        let id = format!("packing-{}-{}", s.tick, self.events.cursor());
        let result = self.start_work("crafting.craft", &spec, &id, s, w);
        if result.get("error").is_some() {
            return false;
        }
        self.packing.watching = Some((k, s.count(block), s.count(loose), if pack { count } else { 0 }));
        self.event("packing_craft_requested", spec);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::OFFHAND;
    fn full() -> Snapshot {
        let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.on_ground = true;
        s.inventory[..36].fill(Some(Item::new("stone_pickaxe", 1)));
        s
    }

    #[test]
    fn surplus_requires_express_fresh_world_opt_in_and_a_large_reserve() {
        let mut s = full();
        let args = Json::obj().with("freshWorld", true).with("discardSurplus", true);
        let mut pack = Packing::default();
        for id in ["gold_ingot", "obsidian", "cobblestone"] {
            s.inventory[9..13].fill(Some(Item::new(id, 64)));
            assert_eq!(pack.spoil(&args.clone().with("discardSurplus", false), &s, 0,false,&[]), None);
            assert_eq!(pack.spoil(&args.clone().with("freshWorld", false), &s, 0,false,&[]), None);
            assert_eq!(pack.spoil(&args, &s, 3,false,&[]), None);
            assert_eq!(pack.spoil(&args, &s, 1,false,&[]), (id == "cobblestone").then_some(9));
        }
        assert_eq!(pack.spoil(&args, &s, 1,false,&[]), None);
        s.millis += 5001;
        s.inventory[9] = None;
        assert_eq!(pack.spoil(&args, &s, 1,false,&[]), None);
    }

    fn credits_spoil() -> (Snapshot, Json) {
        let mut s = full();
        s.integrated = true;
        s.inventory[9..16].fill(Some(Item::new("cobblestone",64)));
        s.inventory[16] = Some(Item::new("cobblestone",36));
        s.inventory[17..21].fill(Some(Item::new("dirt",64)));
        s.inventory[32..36].fill(None);
        let args = Json::obj().with("goal","dragon").with("pinnedGather",true)
            .with("creditsRun",true).with("freshWorld",true).with("discardSurplus",true);
        (s,args)
    }

    fn nether_load() -> (Snapshot, Json) {
        let (mut s, args) = credits_spoil();
        s.dimension = "minecraft:the_nether".into();
        for (slot, id) in [(0,"diamond_pickaxe"), (1,"stone_axe"), (2,"cooked_mutton"),
                           (3,"flint_and_steel"), (4,"crafting_table"), (5,"furnace"),
                           (6,"water_bucket"), (7,"bucket"), (8,"oak_log"),
                           (36,"iron_boots"), (37,"iron_leggings"), (38,"iron_chestplate"),
                           (39,"iron_helmet"), (OFFHAND,"shield")] {
            s.inventory[slot] = Some(Item::new(id,1));
        }
        s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
        s.inventory[12] = Some(Item::new("cobblestone",7));
        s.inventory[13..16].fill(Some(Item::new("cobbled_deepslate",64)));
        s.inventory[16] = Some(Item::new("cobbled_deepslate",1));
        s.inventory[32..35].fill(Some(Item::new("iron_pickaxe",1)));
        (s,args)
    }

    #[test]
    fn barter_only_packs_after_a_receipt_with_consent_and_a_dry_release_lane() {
        let (mut s,_) = nether_load();
        s.inventory[..36].fill(Some(Item::new("potion",1)));
        s.inventory[0]=Some(Item::new("gold_ingot",41));
        s.inventory[36]=Some(Item::new("golden_boots",1));
        s.inventory[1]=Some(Item::new("gravel",64));
        s.inventory[9]=Some(Item::new("gravel",8));
        s.inventory[10]=Some(Item::new("enchanted_book",1));
        s.inventory[11]=Some(Item::new("iron_boots",1));
        s.yaw=0.;
        s.pitch=12.;
        let stage=Json::obj().with("goal","credits").with("freshWorld",true).with("discardSurplus",true);
        let receipt=Json::obj().with("barterPack",true);
        let mut w=GridWorld::flat();
        let mut b=Brain::new("test","epoch".into());
        assert!(!b.pack_after_barter(&stage,&Json::Null,&s,&w));
        for a in [stage.clone().with("goal","eyes"),stage.clone().with("freshWorld",false),
                  stage.clone().with("discardSurplus",false)] {
            assert!(!b.pack_after_barter(&a,&receipt,&s,&w));
        }
        for fault in 0..6 {
            let mut t=s.clone();
            match fault {
                0=>t.inventory[1]=Some(Item::new("potion",1)),
                1=>t.inventory[9].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1)),
                2=>t.players.push(("other".into(),"other".into())),
                3=>t.inventory[36]=None,
                4=>t.hurt_time=1,
                _=>t.inventory[35]=None,
            }
            assert!(!b.pack_after_barter(&stage,&receipt,&t,&w),"{fault}");
        }
        let q=s.feet().offset(0,0,2);
        w.set(q,"blackstone");
        assert!(!b.pack_after_barter(&stage,&receipt,&s,&w));
        w.set(q,"air");
        assert!(b.pack_after_barter(&stage,&receipt,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:9,all:true}));
        s.millis+=6000;
        assert!(!b.pack_after_barter(&stage,&receipt,&s,&w));
        s.inventory[9]=None;
        assert_eq!(s.count("gravel"),64);
        assert!(!b.pack_after_barter(&stage,&receipt,&s,&w));
    }

    #[test]
    fn crowded_nether_arrival_can_keep_nuggets_ingots_and_a_rod_after_the_descent() {
        let (mut s,args) = nether_load();
        let mut b = Brain::new("test","epoch".into());
        let w = GridWorld::flat();
        assert_eq!(s.inventory[..36].iter().filter(|i|i.is_none()).count(), 1);
        // A single drop already blocks both the first ingot and blaze rod.
        s.inventory[35] = Some(Item::new("gold_nugget", 12));
        assert!(!crate::workshop::can_accept(&s, &Item::new("gold_ingot",1)));
        for (index, count, output) in [(16,1,"gold_ingot"), (12,7,"blaze_rod")] {
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw {index,all:true}));
            assert!(b.events.events.iter().any(|e|e.kind=="packing_discard_requested"
                && e.data.i("slot")==Some(index as i64) && e.data.i("count")==Some(count)));
            s.millis += 5100;
            // A bounced stack must not prompt another throw in the same spot.
            assert!(!b.pack_supplies(&args,&s,&w));
            s.inventory[index] = None;
            assert!(crate::workshop::can_accept(&s,&Item::new(output,1)));
            s.inventory[index] = Some(Item::new(output,1));
        }
        assert_eq!(s.count("cobblestone"),192);
        assert_eq!(s.count("cobbled_deepslate"),192);
        assert!(!b.pack_supplies(&args,&s,&w));
        assert!(b.pending_inventory.is_empty());
    }

    #[test]
    fn deep_probe_receives_obsidian_then_keeps_space_for_both_nether_drops() {
        // Overnight 3 at 2256s: exact quantities and observed pick slots.
        // The portal and subsequent Nether pickups below are simulated.
        let (mut s, args) = nether_load();
        s.dimension = "minecraft:overworld".into();
        s.pos.y = -5.;
        for (slot,id,left) in [(0,"stone_pickaxe",1), (2,"iron_pickaxe",162),
            (8,"diamond_pickaxe",1099), (11,"wooden_pickaxe",56), (18,"stone_pickaxe",25)]
        {
            let mut pick = Item::new(id,1);
            pick.damage = pick.max_damage - left;
            s.inventory[slot] = Some(pick);
        }
        for (slot,id,n) in [(1,"stone_axe",1),(3,"water_bucket",1),(4,"flint_and_steel",1),
            (5,"bucket",1),(6,"crafting_table",1),(7,"furnace",2),(14,"cobblestone",26),
            (19,"cobbled_deepslate",3),(20,"tuff",4),(21,"granite",8),(22,"andesite",37),
            (23,"diorite",37),(24,"dirt",64),(25,"dirt",41),(26,"acacia_log",1),
            (27,"acacia_planks",3),(28,"cooked_mutton",2),(29,"brown_egg",1),
            (30,"brown_wool",2),(31,"white_wool",1),(32,"string",1),(33,"gravel",2),(34,"stick",2)]
        {
            s.inventory[slot] = Some(Item::new(id,n));
        }
        for i in [9,10,12,13] { s.inventory[i] = Some(Item::new("cobblestone",64)); }
        s.inventory[15..18].fill(Some(Item::new("cobbled_deepslate",64)));
        assert_eq!(s.count("cobblestone"),282);
        assert_eq!(s.count("cobbled_deepslate"),195);
        assert!(crate::workshop::can_accept(&s,&Item::new("obsidian",10)));
        s.inventory[35] = Some(Item::new("obsidian",10));
        assert!(!crate::workshop::can_accept(&s,&Item::new("gold_nugget",1)));
        s.dimension = "minecraft:the_nether".into();
        s.pos.y = 64.;
        s.inventory[35] = Some(Item::new("gold_nugget",5));
        let mut b = Brain::new("test","epoch".into());
        let mut w = GridWorld::flat();
        for (slot,id,count) in [(19,"gold_ingot",5),(14,"blaze_rod",1),(9,"iron_boots",1)] {
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:slot,all:true}));
            s.inventory[slot] = Some(Item::new(id,count));
            s.millis += 5100;
        }
        s.inventory[36] = Some(Item::new("golden_boots",1));
        assert_eq!(s.count("cobblestone"),192);
        assert_eq!(s.count("cobbled_deepslate"),192);
        assert!(!crate::workshop::can_accept(&s,&Item::new("ender_pearl",4)));
        for missing in [10,15] {
            let mut t = s.clone();
            t.inventory[missing] = Some(Item::new("obsidian",10));
            assert!(!b.pack_supplies(&args,&t,&w));
        }
        assert!(!b.pack_supplies(&args.clone().with("discardSurplus",false),&s,&w));
        w.set(s.feet().down(),"magma_block");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet().down(),"stone");
        // A full pack between trades uses the same choice, but only
        // with a verified receipt and a dry release lane.
        let mut barter = Brain::new("test","epoch".into());
        let stage = args.clone().with("goal","credits");
        let receipt = Json::obj().with("barterPack",true);
        s.yaw=0.;
        s.pitch=0.;
        assert!(!barter.pack_after_barter(&stage,&Json::Null,&s,&w));
        assert!(barter.pack_after_barter(&stage,&receipt,&s,&w));
        assert_eq!(barter.pending_inventory.pop_front(),Some(InvOp::Throw{index:20,all:true}));
        assert_eq!(barter.packing.last_spoil, Some(("minecraft:tuff".into(),0,s.feet())));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:20,all:true}));
        s.millis += 5100;
        assert!(!b.pack_supplies(&args,&s,&w)); // refused or immediately recovered
        s.inventory[20] = None;
        assert!(crate::workshop::can_accept(&s,&Item::new("ender_pearl",4)));
        s.inventory[20] = Some(Item::new("ender_pearl",4));
        assert!(!b.pack_supplies(&args,&s,&w));
        for (id,n) in [("bucket",1),("water_bucket",1),("flint_and_steel",1),("cooked_mutton",2),
            ("blaze_rod",1),("cobblestone",192),("cobbled_deepslate",192),("dirt",105)] {
            assert_eq!(s.count(id),n);
        }
    }

    // Representative funded descent after reserving the obsidian slot
    // and releasing the three surplus cobble stacks in the Nether.
    fn mixed_arrival() -> (Snapshot, Json) {
        let (mut s, args) = nether_load();
        for (slot,id,n) in [
            (12,"andesite",64), (15,"cobbled_deepslate",2), (16,"andesite",7),
            (17,"tuff",3), (18,"granite",13), (19,"diorite",5), (20,"dirt",57),
            (21,"wooden_pickaxe",1), (22,"white_wool",1), (23,"white_bed",1),
            (24,"obsidian",10), (25,"gravel",1), (26,"iron_boots",1),
            (27,"birch_planks",2), (28,"lapis_lazuli",5), (29,"leather",1),
            (30,"string",1), (31,"sunflower",2), (35,"gold_nugget",10),
            (36,"golden_boots",1),
        ] { s.inventory[slot] = Some(Item::new(id,n)); }
        (s,args)
    }

    #[test]
    fn mixed_nether_pack_makes_room_for_ingot_rod_pearl_and_powder_without_losing_the_kit() {
        let (mut s,args) = mixed_arrival();
        let mut b = Brain::new("test","epoch".into());
        let w = GridWorld::flat();
        let kit = s.inventory.clone();
        for (index,id,n) in [(16,"gold_ingot",2),(17,"blaze_rod",7),(19,"ender_pearl",14),(18,"blaze_powder",14)] {
            assert!(!crate::workshop::can_accept(&s,&Item::new(id,n)));
            assert!(b.pack_supplies(&args,&s,&w),"{id}");
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw {index,all:true}));
            s.inventory[index] = Some(Item::new(id,n));
            s.millis += 5100;
        }
        // Crafting the powder consumes the rods, freeing the eye slot.
        s.inventory[17] = None;
        assert!(crate::workshop::can_accept(&s,&Item::new("ender_eye",14)));
        assert!(!b.pack_supplies(&args,&s,&w));
        for (slot,item) in kit.iter().enumerate() {
            if !matches!(slot,16..=19) { assert_eq!(&s.inventory[slot],item); }
        }
    }

    #[test]
    fn mixed_spoil_requires_the_full_reserve_and_a_real_output_or_trade() {
        let (mut s,args) = mixed_arrival();
        let mut b = Brain::new("test","epoch".into());
        let mut w = GridWorld::flat();
        for slot in [9,12,13] {
            let mut t=s.clone();
            t.inventory[slot].as_mut().unwrap().count=63;
            assert_eq!(nether_tail(&args,&t,false),None);
        }
        s.inventory[35]=Some(Item::new("gold_nugget",8));
        assert!(!b.pack_supplies(&args,&s,&w));
        s.inventory[35]=Some(Item::new("gold_ingot",2));
        s.inventory[33]=Some(Item::new("blaze_rod",7));
        s.inventory[34]=Some(Item::new("ender_pearl",4));
        assert!(!b.pack_supplies(&args,&s,&w));
        let stage=args.clone().with("goal","credits");
        let receipt=Json::obj().with("barterPack",true);
        s.yaw=0.;
        s.pitch=0.;
        assert!(!b.pack_after_barter(&stage,&Json::Null,&s,&w));
        w.set(s.feet().offset(0,0,2),"blackstone");
        assert!(!b.pack_after_barter(&stage,&receipt,&s,&w));
        w.set(s.feet().offset(0,0,2),"air");
        assert!(b.pack_after_barter(&stage,&receipt,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:16,all:true}));
        s.inventory[34]=Some(Item::new("ender_pearl",14));
        s.inventory[33]=Some(Item::new("blaze_powder",14));
        assert_eq!(nether_tail(&args,&s,false),Some(16));
        s.inventory[32]=Some(Item::new("ender_eye",1));
        assert_eq!(nether_tail(&args,&s,false),None);
    }

    #[test]
    fn nether_partial_stack_requires_solo_consent_dry_footing_and_three_identical_stacks() {
        let (mut s,args) = nether_load();
        let mut b = Brain::new("test","epoch".into());
        let mut w = GridWorld::flat();
        for flag in ["discardSurplus", "creditsRun", "freshWorld", "pinnedGather"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false),&s,&w));
        }
        s.players.push(("other".into(),"visitor".into()));
        assert!(!b.pack_supplies(&args,&s,&w));
        s.players.clear();
        s.food = 15;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.food = 20;
        w.set(s.feet(), "nether_portal");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet(), "air");
        w.set(s.feet().down(), "magma_block");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet().down(), "stone");
        s.dimension = "minecraft:overworld".into();
        assert!(!b.pack_supplies(&args,&s,&w));
        s.dimension = "minecraft:the_nether".into();
        s.inventory[9] = Some(Item::new("andesite",64));
        s.inventory[13] = Some(Item::new("granite",64));
        assert!(!b.pack_supplies(&args,&s,&w));
        assert!(b.pending_inventory.is_empty());
    }

    // S23 at 2000.97s. Preserve every quantity and recorded tool slot;
    // unreported stack positions are reconstructed.
    fn shaft_load() -> (Snapshot, Json, GridWorld) {
        let (mut s, args) = credits_spoil();
        s.pos.y = -17.;
        for (slot, (id, count)) in [
            ("andesite", 12), ("beef", 2), ("iron_pickaxe", 1), ("stone_pickaxe", 1),
            ("bucket", 1), ("cobbled_deepslate", 27), ("cobblestone", 64), ("stone_pickaxe", 1),
            ("cobblestone", 64), ("cobblestone", 64), ("cobblestone", 64), ("cooked_beef", 1),
            ("cooked_mutton", 1), ("crafting_table", 1), ("diorite", 13), ("dirt", 64),
            ("dirt", 32), ("flint_and_steel", 1), ("furnace", 1), ("wooden_pickaxe", 1),
            ("granite", 22), ("gravel", 14), ("leaf_litter", 6), ("leather", 1),
            ("light_gray_wool", 1), ("oak_log", 1), ("oak_planks", 1), ("raw_copper", 2),
            ("rotten_flesh", 1), ("stick", 2), ("stone_axe", 1), ("sugar_cane", 1),
            ("tuff", 4), ("water_bucket", 1), ("wheat_seeds", 2), ("white_wool", 1),
            ("iron_boots", 1), ("iron_leggings", 1), ("iron_chestplate", 1), ("iron_helmet", 1),
            ("shield", 1),
        ].into_iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id, count));
        }
        for (slot, max, left) in [(2,250,62), (3,131,3), (7,131,67), (19,59,56)] {
            let it = s.inventory[slot].as_mut().unwrap();
            it.max_damage = max;
            it.damage = max - left;
        }
        let mut w = GridWorld::flat();
        for h in 0..6 { w.set(s.feet().offset(0,h,0), "air"); }
        (s, args, w)
    }

    #[test]
    fn full_iron_shaft_gives_the_diamond_one_more_window_after_pickup_or_refusal() {
        for recovered in [true, false] {
            let (mut s,args,w) = shaft_load();
            let mut b = Brain::new("test","epoch".into());
            assert_eq!(s.count("cobblestone"), 256);
            assert!(b.pack_supplies(&args,&s,&w));
            (s.yaw,s.pitch) = b.pending_look.take().unwrap();
            assert_eq!(s.pitch,-90.);
            s.millis += 100;
            assert!(b.pack_supplies(&args,&s,&w));
            let Some(InvOp::Throw {index,all:true}) = b.pending_inventory.pop_front() else { panic!() };
            assert_eq!(s.item(index).unwrap().short(),"cobblestone");
            if recovered {
                let tossed = s.inventory[index].take();
                assert_eq!(s.count("cobblestone"),192);
                assert!(!b.make_pickup_room(&args,&s,&w));
                s.inventory[index] = tossed;
            }
            s.millis += 1499;
            assert!(!b.make_pickup_room(&args,&s,&w));
            s.millis += 1;
            assert!(b.make_pickup_room(&args,&s,&w));
            (s.yaw,s.pitch) = b.pending_look.take().unwrap();
            s.millis += 100;
            for flag in ["creditsRun","freshWorld","pinnedGather","discardSurplus"] {
                assert!(!b.make_pickup_room(&args.clone().with(flag,false),&s,&w));
            }
            s.hurt_time = 1;
            assert!(!b.make_pickup_room(&args,&s,&w));
            s.hurt_time = 0;
            assert!(b.make_pickup_room(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw {index,all:true}));
            s.millis += 10_000;
            assert!(!b.pack_supplies(&args,&s,&w));
            assert!(!b.make_pickup_room(&args,&s,&w));
            assert!(b.pending_inventory.is_empty() && b.pending_look.is_none());
        }
    }

    #[test]
    fn iron_descent_releases_only_duplicate_plain_minerals() {
        for (id, count) in [("cinnabar", 39), ("sulfur", 31), ("potent_sulfur", 31)] {
            let (mut s, args, mut w) = shaft_load();
            s.inventory[9] = Some(Item::new(id, 64));
            s.inventory[20] = Some(Item::new(id, count));
            let f = s.feet();
            for d in 1..=3 {
                w.set(f.offset(d, 0, 0), "air");
                w.set(f.offset(d, 1, 0), "air");
            }
            let mut b = Brain::new("test", "epoch".into());
            let mut split = s.clone();
            split.inventory[9].as_mut().unwrap().count = 20;
            assert_eq!(Packing::default().merge(&split).is_some(), id != "potent_sulfur");
            if id == "potent_sulfur" {
                assert!(!b.pack_supplies(&args, &s, &w));
                continue;
            }
            for flag in ["creditsRun", "freshWorld", "discardSurplus"] {
                assert!(!b.pack_supplies(&args.clone().with(flag, false), &s, &w));
            }
            s.inventory[9].as_mut().unwrap().count = 63;
            assert!(!b.pack_supplies(&args, &s, &w));
            s.inventory[9].as_mut().unwrap().count = 64;
            s.inventory[20].as_mut().unwrap().plain_stack = false;
            assert!(!b.pack_supplies(&args, &s, &w));
            s.inventory[20].as_mut().unwrap().plain_stack = true;
            assert!(b.pack_supplies(&args, &s, &w));
            (s.yaw, s.pitch) = b.pending_look.take().unwrap();
            s.millis += 100;
            assert!(b.pack_supplies(&args, &s, &w));
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw {index: 20, all: true}));
            s.inventory[20] = None;
            assert_eq!(s.count(id), 64);
            assert_eq!(s.count("cobblestone"), 192);
        }
    }

    #[test]
    fn cramped_descent_releases_only_the_partial_fourth_stack_into_a_dry_gallery() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,args,mut w) = shaft_load();
            let slot = (9..36).find(|&i| s.item(i).unwrap().short()=="cobblestone").unwrap();
            s.inventory[slot].as_mut().unwrap().count = 62;
            let mut b = Brain::new("test","epoch".into());
            let f = s.feet();
            w.set(f.offset(0,2,0),"stone");
            for d in 1..=4 {
                let q = f.offset(dx*d,0,dz*d);
                w.set(q,"air");
                w.set(q.up(),"air");
            }
            assert!(b.pack_supplies(&args,&s,&w));
            (s.yaw,s.pitch) = b.pending_look.take().unwrap();
            assert_eq!(s.yaw,crate::geom::yaw_of(Vec3::new(dx as f64,0.,dz as f64)));
            assert_eq!(s.pitch,0.);
            s.millis += 100;
            s.players.push(("other".into(), "guest".into()));
            assert!(!b.pack_supplies(&args,&s,&w));
            s.players.clear();
            let q = f.offset(dx*2,0,dz*2);
            w.set(q,"water");
            assert!(!b.pack_supplies(&args,&s,&w));
            assert!(b.pending_inventory.is_empty());
            w.set(q,"air");
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw {index:slot,all:true}));
            s.inventory[slot] = Some(Item::new("diamond",1));
            assert_eq!(s.count("cobblestone"),192);
            assert_eq!(s.count("dirt"),96);
            s.millis += 5100;
            assert!(!b.pack_supplies(&args,&s,&w));
        }
    }

    // O17 at 3681s, aggregate inventory with reconstructed storage order.
    // Two more throws had been picked back up before the shaft was abandoned.
    fn plateau_inventory() -> (Snapshot,Json) {
        let (mut s,args)=credits_spoil();
        s.pos.y=69.;
        for (slot,(id,n)) in [
            ("stone_pickaxe",1),("iron_pickaxe",1),("diamond_pickaxe",1),("stone_axe",1),
            ("stone_pickaxe",1),("water_bucket",1),("bucket",1),("flint_and_steel",1),("cooked_mutton",2),
            ("cobblestone",64),("cobblestone",64),("cobblestone",64),("cobblestone",27),
            ("cobbled_deepslate",64),("cobbled_deepslate",64),("cobbled_deepslate",64),("cobbled_deepslate",5),
            ("andesite",64),("andesite",12),("diorite",14),("granite",13),("tuff",3),
            ("birch_log",3),("birch_planks",2),("dirt",64),("dirt",9),("crafting_table",1),
            ("furnace",1),("gravel",1),("lapis_lazuli",5),("leather",1),("string",1),
            ("sunflower",2),("white_wool",1),("wooden_pickaxe",1),
        ].into_iter().enumerate(){s.inventory[slot]=Some(Item::new(id,n));}
        for (ix,id) in ["iron_boots","iron_leggings","iron_chestplate","iron_helmet","shield"].into_iter().enumerate(){
            s.inventory[36+ix]=Some(Item::new(id,1));
        }
        (s,args)
    }

    #[test]
    fn upper_stair_keeps_the_partial_stack_needed_for_incoming_stone() {
        let (mut s, args) = plateau_inventory();
        s.pos.y = 50.;
        s.inventory[16] = None;
        s.inventory[12].as_mut().unwrap().count = 61;
        s.inventory[18].as_mut().unwrap().count = 5;
        let cuts = ["stone".to_string(), "andesite".to_string()];
        assert_eq!(Packing::default().spoil(&args, &s, 1, true, &[]), Some(18));
        let mut pack = Packing::default();
        assert_eq!(pack.spoil(&args, &s, 1, true, &cuts), Some(21));
        assert_eq!(pack.last_spoil.unwrap().0, "minecraft:tuff");
        assert_eq!(s.count("cobblestone"), 253);
        assert_eq!(s.count("cobbled_deepslate"), 192);
        for flag in ["discardSurplus", "freshWorld", "creditsRun"] {
            let denied = args.clone().with(flag, false);
            assert_eq!(Packing::default().spoil(&denied, &s, 1, true, &cuts), None);
        }
        s.inventory[21].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        assert_eq!(Packing::default().spoil(&args, &s, 1, true, &cuts), Some(20));
        let all = ["andesite", "granite", "diorite"].map(String::from);
        assert_eq!(Packing::default().spoil(&args, &s, 1, true, &all), Some(18));
    }

    #[test]
    fn plateau_descent_aims_behind_before_releasing_stale_stone() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,args)=plateau_inventory();
            let mut w=GridWorld::flat();
            w.ground=80;
            for d in 0..=2 {
                for h in 0..3 { w.set(s.feet().offset(d*dx,d+h,d*dz),"air"); }
            }
            let mut b=Brain::new("test","epoch".into());
            assert_eq!(s.count("cobbled_deepslate"),197);
            assert_eq!(s.count("cobblestone"),219);
            assert!(b.pack_supplies(&args,&s,&w));
            assert!(b.pending_inventory.is_empty());
            (s.yaw,s.pitch)=b.pending_look.take().unwrap();
            assert_eq!(s.yaw,crate::geom::yaw_of(Vec3::new(dx as f64,0.,dz as f64)));
            assert!(s.pitch < -30.);
            s.millis+=120;
            s.inventory_pending=true;
            assert!(!b.pack_supplies(&args,&s,&w));
            s.inventory_pending=false;
            let q=s.feet().offset(dx,2,dz);
            w.set(q,"lava");
            assert!(!b.pack_supplies(&args,&s,&w));
            w.set(q,"air");
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:16,all:true}));
            s.millis+=5300;
            assert!(!b.pack_supplies(&args,&s,&w),"no immediate repeat after refusal or pickup");
            s.inventory[16]=None;
            assert!(!b.pack_supplies(&args,&s,&w));
            assert_eq!(s.count("cobbled_deepslate"),192);
            assert!(crate::workshop::can_accept(&s,&Item::new("obsidian",10)));
            assert_eq!(s.count("stone_pickaxe"),2);
            assert_eq!(s.count("wooden_pickaxe"),1);
        }
    }

    #[test]
    fn full_probe_can_release_only_a_duplicate_decorative_tail() {
        let (mut s, args) = plateau_inventory();
        s.pos.y = 20.;
        s.inventory[12] = Some(Item::new("dirt", 35));
        s.inventory[16] = Some(Item::new("snowball", 9));
        s.inventory[35] = Some(Item::new("snowball", 16));
        let pick = |s: &Snapshot| Packing::default().spoil_candidate(&args,s,0,false);
        assert_eq!(pick(&s), Some((18,true)));
        for index in [9, 13, 17] {
            let mut less = s.clone();
            less.inventory[index].as_mut().unwrap().count = 63;
            assert_eq!(pick(&less), None);
        }
        assert_eq!(Packing::default().spoil_candidate(&args,&s,1,false), None);
        s.inventory[18].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        assert_eq!(pick(&s), None);
    }

    #[test]
    fn upper_probe_preserves_three_stacks_of_both_materials_and_protected_tails(){
        let (s,args)=plateau_inventory();
        let select=|s:&Snapshot,a:&Json| Packing::default().spoil_candidate(a,s,1,true).map(|v|v.0);
        assert_ne!(Packing::default().spoil_candidate(&args,&s,1,false).map(|v|v.0),Some(16));
        assert_eq!(select(&s,&args),Some(16));
        for flag in ["freshWorld","creditsRun","discardSurplus"] {
            assert_eq!(select(&s,&args.clone().with(flag,false)),None);
        }
        for index in [9,13] {
            let mut short=s.clone();
            short.inventory[index].as_mut().unwrap().count=63;
            assert_ne!(select(&short,&args),Some(16));
        }
        let mut protected=s.clone();
        protected.inventory[16].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        assert_ne!(select(&protected,&args),Some(16));
        let mut ordinary=s.clone();
        ordinary.inventory[2]=Some(Item::new("iron_pickaxe",1));
        assert_ne!(select(&ordinary,&args),Some(16));
    }

    #[test]
    fn deep_spoil_aims_up_the_dry_stair_then_rechecks_before_throwing() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s,args) = credits_spoil();
            s.pos.y = -50.;
            s.inventory[0] = Some(Item::new("diamond_pickaxe",1));
            s.inventory[1] = Some(Item::new("water_bucket",1));
            let mut w = GridWorld::flat();
            for d in 0..=2 {
                for h in 0..3 { w.set(s.feet().offset(d*dx,d+h,d*dz),"air"); }
            }
            let mut b = Brain::new("test","epoch".into());
            assert!(b.pack_supplies(&args,&s,&w));
            assert!(b.pending_inventory.is_empty());
            (s.yaw,s.pitch) = b.pending_look.take().unwrap();
            assert_eq!(s.yaw,crate::geom::yaw_of(Vec3::new(dx as f64,0.,dz as f64)));
            assert!(s.pitch < -30.);
            s.millis += 100;
            assert!(!b.pack_supplies(&args.clone().with("discardSurplus",false),&s,&w));
            s.hurt_time=1;
            assert!(!b.pack_supplies(&args,&s,&w));
            s.hurt_time=0;
            let obstruction = s.feet().offset(dx,2,dz);
            w.set(obstruction,"lava");
            assert!(!b.pack_supplies(&args,&s,&w));
            assert!(b.pending_inventory.is_empty());
            w.set(obstruction,"air");
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:9,all:true}));
        }
    }

    #[test]
    fn mixed_probe_spoil_keeps_both_pickup_tails_and_the_obsidian_slot() {
        for (bulk, tail) in [
            ("cobblestone", "cobbled_deepslate"),
            ("cobbled_deepslate", "cobblestone"),
        ] {
            let (mut s, args) = credits_spoil();
            s.pos.y = -1.;
            s.inventory[..36].fill(Some(Item::new("stone_pickaxe", 1)));
            s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
            s.inventory[1] = Some(Item::new("water_bucket", 1));
            s.inventory[2] = Some(Item::new("cooked_mutton", 2));
            s.inventory[9..14].fill(Some(Item::new(bulk, 64)));
            s.inventory[14] = Some(Item::new(bulk, 30));
            s.inventory[15..18].fill(Some(Item::new(tail, 64)));
            s.inventory[18] = Some(Item::new(tail, 7));
            assert_eq!((s.count(bulk), s.count(tail)), (350, 199));
            let mut w = GridWorld::flat();
            let f = s.feet();
            for h in 0..6 {
                w.set(f.offset(0, h, 0), "air");
            }
            let mut b = Brain::new("test", "epoch".into());
            assert!(!b.pack_supplies(&args, &s, &w), "no vertical throw");
            for d in 1..=2 {
                for h in 0..3 {
                    w.set(f.offset(d, d + h, 0), "air");
                }
            }
            for fault in ["wear", "permission", "threat"] {
                let mut a = args.clone();
                let mut t = s.clone();
                match fault {
                    "wear" => t.inventory[0].as_mut().unwrap().damage = 1540,
                    "permission" => a.set("discardSurplus", false),
                    _ => t.hurt_time = 1,
                }
                assert!(!b.pack_supplies(&a, &t, &w), "{fault}");
            }
            // Without a spare full stack or pickup space, retain the
            // original tail policy rather than dipping below reserve.
            let mut short = s.clone();
            short.inventory[9..11].fill(Some(Item::new("stone_pickaxe", 1)));
            assert_eq!(
                b.packing.spoil_candidate(&args, &short, 0,false),
                Some((18, true))
            );
            for replacement in [("dirt", 30), (bulk, 63)] {
                let mut t = s.clone();
                t.inventory[14] = Some(Item::new(replacement.0, replacement.1));
                assert_eq!(b.packing.spoil_candidate(&args, &t, 0,false), Some((18, true)));
            }
            assert!(b.pack_supplies(&args, &s, &w));
            (s.yaw, s.pitch) = b.pending_look.take().unwrap();
            assert_eq!(s.pitch, -42.);
            s.millis += 100;
            let obstruction = f.offset(1, 2, 0);
            w.set(obstruction, "water");
            assert!(!b.pack_supplies(&args, &s, &w));
            assert!(b.pending_inventory.is_empty());
            w.set(obstruction, "air");
            assert!(b.pack_supplies(&args, &s, &w));
            assert_eq!(
                b.pending_inventory.pop_front(),
                Some(InvOp::Throw {
                    index: 9,
                    all: true
                })
            );
            s.inventory[9] = None;
            assert_eq!((s.count(bulk), s.count(tail)), (286, 199));
            for n in 0..=12 {
                let mut landed = s.clone();
                landed.inventory[14].as_mut().unwrap().count += n;
                landed.inventory[18].as_mut().unwrap().count += 12 - n;
                landed.millis += 6000;
                assert!(crate::progression::deep_meal::equipped(&landed, 0));
                assert!(crate::workshop::can_accept(
                    &landed,
                    &Item::new("obsidian", 10)
                ));
                assert!(!b.pack_supplies(&args, &landed, &w));
            }
        }
    }

    #[test]
    fn first_deepslate_survives_the_next_flight_with_no_fourth_full_stack() {
        let (mut s,args)=credits_spoil();
        s.pos.y=-10.;
        s.inventory[..36].fill(Some(Item::new("stone_pickaxe",1)));
        for (slot,(id,n)) in [
            (0,("diamond_pickaxe",1)),(1,("water_bucket",1)),(2,("cooked_chicken",2)),
            (9,("cobblestone",64)),(10,("cobblestone",64)),(11,("cobblestone",64)),
            (12,("cobblestone",62)),(13,("cobbled_deepslate",64)),(14,("cobbled_deepslate",64)),
            (15,("cobbled_deepslate",64)),(16,("cobbled_deepslate",10)),
            (17,("andesite",64)),(18,("andesite",14)),(19,("granite",64)),(20,("granite",10)),
            (21,("diorite",63)),(22,("tuff",16)),
        ] {s.inventory[slot]=Some(Item::new(id,n));}
        let mut w=GridWorld::flat();
        let mut b=Brain::new("test","epoch".into());
        assert_eq!(b.packing.spoil_candidate(&args,&s,0,false),Some((20,true)));
        let mut short=s.clone();
        short.inventory[11]=Some(Item::new("cobblestone",63));
        assert_eq!(b.packing.spoil_candidate(&args,&short,0,false),Some((16,true)));
        let mut protected=s.clone();
        protected.inventory[20].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        protected.inventory[17]=Some(Item::new("dirt",64));
        assert_eq!(b.packing.spoil_candidate(&args,&protected,0,false),Some((16,true)));
        assert!(!b.pack_supplies(&args,&s,&w),"no safe throw path");
        for d in 0..=2 {
            for h in 0..3 {w.set(s.feet().offset(d,d+h,0),"air");}
        }
        assert!(b.pack_supplies(&args,&s,&w));
        (s.yaw,s.pitch)=b.pending_look.take().unwrap();
        s.millis+=100;
        assert!(!b.pack_supplies(&args.clone().with("discardSurplus",false),&s,&w));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:20,all:true}));
        s.inventory[20]=None;
        s.inventory[16].as_mut().unwrap().count+=12;
        s.pos.y-=4.;
        s.millis+=10000;
        assert_eq!(s.count("cobblestone"),254);
        assert_eq!(s.count("cobbled_deepslate"),214);
        assert_eq!(s.count("granite"),64);
        assert!(crate::progression::deep_meal::equipped(&s,0));
        assert!(crate::workshop::can_accept(&s,&Item::new("obsidian",10)));
        assert!(!b.pack_supplies(&args,&s,&w));
    }

    #[test]
    fn first_deepslate_keeps_the_probe_by_releasing_only_the_fourth_cobble_tail() {
        for side in [true,false] {
            let (mut s,args)=credits_spoil();
            s.pos.y=4.;
            s.inventory[..36].fill(Some(Item::new("stone_pickaxe",1)));
            s.inventory[0]=Some(Item::new("diamond_pickaxe",1));
            s.inventory[1]=Some(Item::new("water_bucket",1));
            s.inventory[2]=Some(Item::new("cooked_mutton",2));
            s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
            s.inventory[12]=Some(Item::new("cobblestone",14));
            s.inventory[13]=Some(Item::new("cobbled_deepslate",5));
            let mut w=GridWorld::flat();
            let f=s.feet();
            for h in 0..6 { w.set(f.offset(0,h,0),"air"); }
            let mut b=Brain::new("test","epoch".into());
            assert!(!b.pack_supplies(&args,&s,&w),"no shaft toss");
            for d in 1..=2 {
                for h in 0..3 { w.set(f.offset(0,d+h,d),"air"); }
            }
            if side {
                for dx in 1..=3 {
                    w.set(f.offset(dx,0,0),"air");
                    w.set(f.offset(dx,1,0),"air");
                }
            }
            for fault in ["permission","food","wear","tool","reserve","free"] {
                let mut t=s.clone();
                let mut a=args.clone();
                match fault {
                    "permission"=>a.set("discardSurplus",false),
                    "food"=>t.inventory[2]=Some(Item::new("cooked_mutton",1)),
                    "wear"=>t.inventory[0].as_mut().unwrap().damage=1540,
                    "tool"=>t.inventory[12]=Some(Item::new("iron_pickaxe",1)),
                    "reserve"=>t.inventory[9]=Some(Item::new("dirt",64)),
                    _=>t.inventory[13]=None,
                }
                assert!(!b.pack_supplies(&a,&t,&w),"{fault}");
            }
            for attempt in 0..2 {
                assert!(b.pack_supplies(&args,&s,&w));
                (s.yaw,s.pitch)=b.pending_look.take().unwrap();
                assert_eq!(s.pitch,if side {0.} else {-42.});
                s.millis+=100;
                s.hurt_time=1;
                assert!(!b.pack_supplies(&args,&s,&w));
                s.hurt_time=0;
                assert!(b.pack_supplies(&args,&s,&w));
                assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:12,all:true}));
                let tail=s.inventory[12].take();
                assert_eq!(s.count("cobblestone"),192);
                assert!(crate::progression::deep_meal::equipped(&s,0));
                s.inventory[12]=tail;
                s.millis+=if attempt==0 {1500} else {10_000};
            }
            assert!(!b.pack_supplies(&args,&s,&w),"bounded reacquisition");
            assert!(b.pending_inventory.is_empty());
        }
    }

    #[test]
    fn extended_gallery_preview_protects_reserves_and_requires_active_route_proof() {
        let (mut s,args) = credits_spoil();
        s.pos.y = crate::progression::deep_meal::BANK_Y as f64;
        s.inventory[0] = Some(Item::new("diamond_pickaxe",1));
        s.inventory[1] = Some(Item::new("water_bucket",1));
        s.inventory[2] = Some(Item::new("cooked_beef",5));
        s.inventory[9..13].fill(Some(Item::new("cobblestone",64)));
        s.inventory[13..16].fill(Some(Item::new("cobbled_deepslate",64)));
        s.inventory[32..35].fill(Some(Item::new("stone_pickaxe",1)));
        let after = gallery_load(&args,&s,1,9).unwrap();
        assert_eq!(after.inventory[..36].iter().filter(|it| it.is_none()).count(),2);
        assert_eq!(after.count("cobblestone"),192+36);
        assert_eq!(after.count("cobbled_deepslate"),192);
        assert!(crate::progression::deep_meal::gallery_ready(&after,crate::progression::deep_meal::FLAT_LEGS));
        for i in [0,1,13,16,17,32,35] { assert!(gallery_load(&args,&s,1,i).is_none()); }
        for free in [0,2,3] { assert!(gallery_load(&args,&s,free,9).is_none()); }
        assert!(gallery_load(&args.clone().with("discardSurplus",false),&s,1,9).is_none());
        let mut b=Brain::new("test","epoch".into());
        b.packing.aiming=Some((s.feet(),s.millis,true));
        assert!(!b.discard_spoil(&args,&s,1,&GridWorld::flat()));
        assert!(b.pending_inventory.is_empty() && b.packing.aiming.is_none());
        s.inventory_pending=true;
        assert!(gallery_load(&args,&s,1,9).is_none());
        s.inventory_pending=false;
        s.inventory[12].as_mut().unwrap().count=63;
        assert!(gallery_load(&args,&s,1,9).is_none());
    }

    #[test]
    fn fed_probe_keeps_one_slot_and_does_not_discard_again_after_a_flight() {
        let (mut s, args) = credits_spoil();
        s.pos.y = -50.;
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[1] = Some(Item::new("water_bucket", 1));
        s.inventory[2] = Some(Item::new("cooked_beef", 4));
        s.inventory[3] = Some(Item::new("furnace", 1));
        s.inventory[9..15].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[15] = Some(Item::new("cobblestone", 13));
        s.inventory[16] = Some(Item::new("tuff", 2));
        s.inventory[32..36].fill(Some(Item::new("stone_pickaxe", 1)));
        let mut b = Brain::new("test", "epoch".into());
        let w = GridWorld::flat();
        assert_eq!(s.count("cobblestone"), 397);
        assert!(b.pack_supplies(&args, &s, &w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw {index:9, all:true}));
        s.inventory[9] = None;
        s.inventory[16] = Some(Item::new("tuff", 5));
        s.pos.y -= 4.;
        s.pos.x += 4.;
        s.millis += 10_100;
        assert_eq!(s.count("cobblestone"), 333);
        assert!(crate::progression::deep_meal::equipped(&s, 0));
        assert!(!b.pack_supplies(&args, &s, &w));
        assert!(b.pending_inventory.is_empty() && b.pending_look.is_none());
        assert!(crate::workshop::can_accept(&s, &Item::new("obsidian", 10)));
        // A genuinely new drop can consume the spare. Keep the same
        // cooldown, permissions, health and minimum remaining stock.
        s.inventory[9] = Some(Item::new("redstone", 4));
        assert!(!b.pack_supplies(&args.clone().with("discardSurplus", false), &s, &w));
        assert!(b.pack_supplies(&args, &s, &w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw {index:10, all:true}));
    }

    #[test]
    fn surface_herd_keeps_pickup_space_before_the_skeleton_arrives() {
        let (mut s,args)=credits_spoil();
        let mut w=GridWorld::flat();
        for (slot,(id,n)) in [
            ("diamond_pickaxe",1),("stone_axe",1),("bucket",1),("water_bucket",1),
            ("iron_pickaxe",1),("flint_and_steel",1),("stone_pickaxe",1),("dirt",64),
            ("spruce_planks",2),("cobblestone",64),("cobblestone",64),("cobblestone",64),
            ("andesite",64),("andesite",9),("diorite",64),("diorite",47),("granite",62),
            ("cobbled_deepslate",5),("dirt",15),("crafting_table",1),("furnace",1),
            ("raw_iron",1),("cooked_mutton",1),("egg",1),("black_wool",1),("white_wool",1),
            ("gray_wool",1),("wooden_pickaxe",1),("stone_pickaxe",1),("sand",1),("leather",2),
            ("leaf_litter",1),("dandelion",1),("sugar_cane",1),("rotten_flesh",1),("chicken",1),
            ("iron_boots",1),("iron_leggings",1),("iron_chestplate",1),("iron_helmet",1),("shield",1),
        ].into_iter().enumerate() { s.inventory[slot]=Some(Item::new(id,n)); }
        s.food=19;
        let mut b=Brain::new("test","epoch".into());
        s.entities.push(crate::snapshot::EntityInfo {
            alive:true, hostile:true, pos:s.pos.add(Vec3::new(10.21,0.,0.)),
            ..Default::default()
        });
        assert!(!b.pack_supplies(&args,&s,&w));
        s.entities.clear();
        for flag in ["creditsRun","pinnedGather","freshWorld","discardSurplus"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false),&s,&w));
        }
        s.inventory[11].as_mut().unwrap().count=63;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.inventory[11].as_mut().unwrap().count=64;
        w.set(s.feet().down(),"water");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet().down(),"grass_block");
        for index in [13,15] {
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index,all:true}));
            s.millis+=5100;
            assert!(!b.pack_supplies(&args,&s,&w),"no repeat on refused click");
            s.inventory[index]=None;
        }
        assert_eq!(s.count("cobblestone"),192);
        assert!(!b.pack_supplies(&args,&s,&w),"leave two free slots");
        s.inventory[15]=Some(Item::new("beef",1));
        assert_eq!(surface_tail(&args,&s,1),Some(16));
        s.inventory[16].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        assert_eq!(surface_tail(&args,&s,1),None);
    }

    // O19 at 6601s. Pick slots and remaining uses are recorded, other
    // positions reconstructed from the aggregate counts. Put tuff in the
    // hotbar so the incidental-tail fallback cannot mask the failure.
    #[test]
    fn post_mine_meal_reserves_space_for_coal_and_pork_without_using_tools() {
        let (mut s,args)=credits_spoil();
        for (slot,(id,n)) in [
            ("diamond_pickaxe",1),("stone_axe",1),("iron_pickaxe",1),("stone_pickaxe",1),
            ("water_bucket",1),("bucket",1),("flint_and_steel",1),("tuff",43),("dirt",64),
            ("crafting_table",1),("furnace",1),("wooden_pickaxe",1),
            ("cobblestone",64),("cobblestone",64),("cobblestone",64),("cobblestone",32),
            ("cobbled_deepslate",64),("cobbled_deepslate",64),("cobbled_deepslate",64),("cobbled_deepslate",12),
            ("andesite",64),("azure_bluet",1),("black_wool",2),("blue_egg",1),("brown_mushroom",3),
            ("coarse_dirt",9),("dirt",9),("gravel",11),("leather",3),("porkchop",1),("rotten_flesh",2),
            ("spider_eye",1),("string",2),("white_wool",2),("wildflowers",5),("coal",1),
            ("iron_boots",1),("iron_leggings",1),("iron_chestplate",1),("iron_helmet",1),("shield",1),
        ].into_iter().enumerate() { s.inventory[slot]=Some(Item::new(id,n)); }
        for (slot,left) in [(0,230),(2,137),(3,3),(11,56)] {
            let pick=s.inventory[slot].as_mut().unwrap();
            pick.damage=pick.max_damage-left;
        }
        let mut b=Brain::new("test","epoch".into());
        let mut w=GridWorld::flat();
        for flag in ["freshWorld","creditsRun","discardSurplus","pinnedGather"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false),&s,&w));
        }
        w.set(s.feet().down(),"gravel");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet().down(),"stone");
        let mut protected=s.clone();
        for i in [15,19] { protected.inventory[i].as_mut().unwrap().plain_stack=false; }
        assert!(!b.pack_supplies(&args,&protected,&w));
        protected=s.clone();
        protected.inventory[16].as_mut().unwrap().plain_stack=false;
        assert!(!b.pack_supplies(&args,&protected,&w),"custom stone is not reserve");
        protected=s.clone();
        protected.inventory.swap(1,19);
        assert_eq!(surface_tail(&args,&protected,0),Some(15),"skip the hotbar");
        protected.inventory.swap(4,15);
        assert_eq!(surface_tail(&args,&protected,0),None);
        let mut before=s.clone();
        before.inventory[35]=None;
        assert!(b.pack_supplies(&args,&before,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:19,all:true}));
        let mut b=Brain::new("test","epoch".into());
        for index in [19,15] {
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index,all:true}));
            s.millis+=5100;
            assert!(!b.pack_supplies(&args,&s,&w),"a refused click must not loop");
            s.inventory[index]=None;
        }
        assert_eq!((s.count("cobblestone"),s.count("cobbled_deepslate")),(192,192));
        assert!(!b.pack_supplies(&args,&s,&w));
    }

    // S41: the third dirt stack filled the final slot immediately below
    // the last quiet planning handoff. Match the observed kit and totals;
    // the raw inventory log did not record slot order.
    fn highland_load() -> (Snapshot, Json) {
        let (mut s, args)=credits_spoil();
        for (slot,(id,n)) in [
            ("diamond_pickaxe",1),("stone_axe",1),("bucket",1),("water_bucket",1),
            ("iron_pickaxe",1),("flint_and_steel",1),("stone_pickaxe",1),("dirt",64),
            ("cherry_planks",3),("cobblestone",64),("cobblestone",64),("cobblestone",64),
            ("cobblestone",62),("andesite",53),("diorite",64),("diorite",18),("granite",64),
            ("granite",50),("dirt",55),("crafting_table",1),("furnace",1),("cobbled_deepslate",64),
            ("cobbled_deepslate",64),("cobbled_deepslate",64),("white_wool",2),("light_gray_wool",1),
            ("wooden_pickaxe",1),("stone_pickaxe",1),("gravel",13),("leather",6),("leaf_litter",1),
            ("wheat_seeds",2),("rotten_flesh",2),("beef",3),("raw_copper",12),("dirt",1),
            ("iron_boots",1),("iron_leggings",1),("iron_chestplate",1),("iron_helmet",1),("shield",1),
        ].into_iter().enumerate() { s.inventory[slot]=Some(Item::new(id,n)); }
        s.inventory[35]=None;
        s.food=15;
        s.health=19.82;
        (s,args)
    }

    #[test]
    fn quiet_highland_handoff_saves_space_before_another_substrate() {
        let (mut s,args)=highland_load();
        let mut w=GridWorld::flat();
        let mut b=Brain::new("test","epoch".into());
        for flag in ["creditsRun","pinnedGather","freshWorld","discardSurplus"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false),&s,&w));
        }
        w.set(s.feet().down(),"gravel");
        assert!(!b.pack_supplies(&args,&s,&w));
        w.set(s.feet().down(),"stone");
        s.food=14;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.food=15;
        s.inventory[14]=Some(Item::new("raw_iron",1));
        s.inventory[16]=Some(Item::new("coal",1));
        assert!(!b.pack_supplies(&args,&s,&w),"do not release a unique stone");
        s.inventory[14]=Some(Item::new("diorite",64));
        s.inventory[16]=Some(Item::new("granite",64));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:15,all:true}));
        s.millis+=5100;
        assert!(!b.pack_supplies(&args,&s,&w),"a refused discard must not loop");
        s.inventory[15]=None;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.inventory[18]=Some(Item::new("dirt",64));
        s.inventory[35]=Some(Item::new("dirt",1));
        assert_eq!(s.count("dirt"),129);
        assert_eq!(s.count("diorite"),64);
        assert_eq!(s.count("cobblestone"),254);
        assert_eq!((0..36).filter(|&i|s.item(i).is_none()).count(),1);
    }

    #[test]
    fn cramped_healthy_scout_does_not_repeat_a_wall_pickup() {
        for free in 0..=2 {
            let (mut s, args) = credits_spoil();
            s.inventory[32..36-free].fill(Some(Item::new("stone_pickaxe",1)));
            let mut b = Brain::new("test","epoch".into());
            let w = GridWorld::flat();
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw {index:9,all:true}));
            s.millis += 6000;
            assert!(!b.pack_supplies(&args,&s,&w));
            s.pos.x += 7.;
            assert!(b.pack_supplies(&args,&s,&w));
        }
    }

    #[test]
    fn early_spoil_waits_for_observed_loss_or_relocation_after_a_refusal() {
        let (mut s,args) = credits_spoil();
        let mut b=Brain::new("test","epoch".into());
        let w=GridWorld::flat();
        s.inventory[32]=Some(Item::new("coal",3));
        assert_eq!(s.count("cobblestone"),484);
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:9,all:true}));
        s.millis+=10_000;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.pos.x+=7.;
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:9,all:true}));
        s.inventory[9]=None;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.millis+=5001;
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:10,all:true}));
        s.inventory[10]=None;
        s.millis+=5001;
        assert!(!b.pack_supplies(&args,&s,&w));
    }

    #[test]
    fn early_room_respects_opt_in_and_protects_tools_dirt_and_partial_stacks() {
        let (mut s,args) = credits_spoil();
        let w=GridWorld::flat();
        let mut b=Brain::new("test","epoch".into());
        for flag in ["creditsRun","pinnedGather","freshWorld","discardSurplus"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false),&s,&w));
        }
        s.integrated=false;
        assert!(!b.pack_supplies(&args,&s,&w));
        s.integrated=true;
        s.players.push(("other".into(),"guest".into()));
        assert!(!b.pack_supplies(&args,&s,&w));
        s.players.clear();
        s.inventory[12..16].fill(Some(Item::new("iron_pickaxe",1)));
        s.inventory[9].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(),1));
        assert!(!b.pack_supplies(&args,&s,&w));
        assert!(b.pending_inventory.is_empty());
        s.inventory[12]=Some(Item::new("cobblestone",64));
        s.inventory[13]=Some(Item::new("cobblestone",64));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:10,all:true}));
    }

    #[test]
    fn expedition_preserves_arrow_ingredients_across_dimension_resets() {
        let (mut s, args) = credits_spoil();
        s.inventory[..36].fill(Some(Item::new("iron_pickaxe", 1)));
        s.inventory[9] = Some(Item::new("feather", 3));
        let mut b = Brain::new("test", "epoch".into());
        for dimension in ["minecraft:overworld", "minecraft:the_nether", "minecraft:overworld"] {
            b.stop_all("dimension_changed");
            s.dimension = dimension.into();
            s.inventory[10] = Some(Item::new("oak_boat", 1));
            assert!(!b.pack_supplies(&args, &s, &GridWorld::flat()));
            s.inventory[10] = Some(Item::new("leather", 1));
            assert!(b.pack_supplies(&args, &s, &GridWorld::flat()));
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Swap { index: 10, hotbar: 40 }));
        }
    }

    #[test]
    fn departure_merges_partial_supplies_for_matching_beds_without_discard_permission() {
        let w = GridWorld::flat();
        let (mut s, args) = credits_spoil();
        let args = args.with("discardSurplus", false);
        s.inventory[2] = Some(Item::new("ender_eye", 12));
        s.inventory[3] = Some(Item::new("white_wool", 6));
        s.inventory[31] = None; // five free slots, only one available for beds
        for id in ["red_wool", "arrow", "spectral_arrow", "bread", "cooked_mutton"] {
            let mut b = Brain::new("test", "epoch".into());
            s.inventory[1] = Some(Item::new(id, 1));
            s.inventory[21] = Some(Item::new(id, 1));
            assert!(b.pack_supplies(&args, &s, &w), "{id}");
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::QuickMove { index: 21 }));
            assert!(b.pending_inventory.is_empty());
            assert!(!b.pack_supplies(&args, &s, &w), "no retry after unchanged stock");
        }
        for id in ["white_bed", "bow", "oak_boat", "mushroom_stew", "tipped_arrow", "honey_bottle"] {
            assert!(!stackable(&Item::new(id, 1)), "{id}");
        }
        for flag in ["endBeds", "freshWorld", "creditsRun"] {
            assert!(!bed_room(&args.clone().with(flag, false), &s, 5));
        }
        assert!(!bed_room(&args, &s, 6));
        s.inventory[3] = Some(Item::new("white_wool", 2));
        s.inventory[4] = Some(Item::new("blue_wool", 1));
        assert!(!bed_room(&args, &s, 4), "mixed colors cannot fund a batch");
    }

    #[test]
    fn early_merge_saves_a_slot_before_any_surplus_throw() {
        let (mut s,args) = credits_spoil();
        let w=GridWorld::flat();
        let mut b=Brain::new("test","epoch".into());
        s.inventory[1]=Some(Item::new("cobblestone",20));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::QuickMove{index:16}));
        assert!(b.pending_inventory.is_empty());
        assert!(b.packing.last_spoil.is_none());
    }

    #[test]
    fn full_survival_pack_retains_worn_tools_with_unverified_components() {
        // The live feed projects only slot, id, count and damage. Even an
        // empty enchantments list cannot establish that a tool is ordinary.
        let mut s = full();
        for (slot, damage) in (9..14).zip([128, 128, 128, 128, 130]) {
            s.inventory[slot].as_mut().unwrap().damage = damage;
        }
        let mut wood = Item::new("wooden_pickaxe", 1);
        wood.damage = 57;
        s.inventory[14] = Some(wood);
        s.inventory[13].as_mut().unwrap().enchantments.push(("minecraft:unbreaking".into(), 1));
        let args = Json::obj().with("goal", "dragon").with("pinnedGather", true)
            .with("freshWorld", true).with("discardSurplus", true);
        let mut b = Brain::new("test", "epoch".into());
        let world = GridWorld::flat();
        for food in [20, 13] {
            s.food = food;
            s.millis += 5001;
            assert!(!b.pack_supplies(&args, &s, &world));
            assert!(b.pending_inventory.is_empty());
        }
        // A permitted alternative still frees a slot and retains three stacks.
        s.inventory[15..19].fill(Some(Item::new("cobblestone", 64)));
        s.millis += 5001;
        assert!(b.pack_supplies(&args, &s, &world));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw { index: 15, all: true }));
        assert!(b.pending_inventory.is_empty());
    }

    #[test]
    fn healthy_campaign_reports_a_queued_drop_before_continuing_work() {
        let mut s = full();
        s.inventory[9..13].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[34..36].fill(None);
        let args = Json::obj()
            .with("goal", "dragon")
            .with("pinnedGather", true)
            .with("freshWorld", true)
            .with("discardSurplus", true);
        let mut b = Brain::new("test", "epoch".into());
        assert!(b.pack_supplies(&args, &s, &GridWorld::flat()));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw { index: 9, all: true }));
    }

    #[test]
    fn hungry_surface_miner_preserves_six_full_stacks_and_frees_one_slot() {
        let mut s = full();
        s.integrated = true;
        s.food = 10;
        s.health = 10.68;
        s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
        s.inventory[12..15].fill(Some(Item::new("cobbled_deepslate",64)));
        s.inventory[15] = Some(Item::new("cobblestone",36));
        s.inventory[16] = Some(Item::new("cobbled_deepslate",31));
        let args = Json::obj().with("goal","dragon").with("pinnedGather",true)
            .with("creditsRun",true).with("freshWorld",true).with("discardSurplus",true);
        let mut b = Brain::new("test","epoch".into());
        let w = GridWorld::flat();
        for flag in ["creditsRun","freshWorld","discardSurplus"] {
            assert!(!b.pack_supplies(&args.clone().with(flag,false), &s, &w));
        }
        let mut short = s.clone();
        short.inventory[14] = Some(Item::new("dirt",64));
        assert!(!b.pack_supplies(&args,&short,&w));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw{index:16,all:true}));
        s.inventory[16] = None;
        s.millis += 6000;
        assert!(!b.pack_supplies(&args,&s,&w));
    }

    #[test]
    fn wounded_chicken_cook_gets_a_second_slot_without_touching_hotbar() {
        let mut s = full();
        s.integrated = true;
        s.food = 11;
        s.health = 11.55;
        s.inventory[4] = Some(Item::new("cobbled_deepslate",31));
        s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
        s.inventory[12..15].fill(Some(Item::new("cobbled_deepslate",64)));
        s.inventory[15] = Some(Item::new("crafting_table",1));
        s.inventory[16] = Some(Item::new("tuff",52));
        s.inventory[17] = None;
        let args = Json::obj().with("goal","dragon").with("pinnedGather",true)
            .with("creditsRun",true).with("freshWorld",true).with("discardSurplus",true);
        let mut b = Brain::new("test","epoch".into());
        let w = GridWorld::flat();
        assert!(!b.pack_supplies(&args,&s,&w));
        s.inventory[18] = Some(Item::new("chicken",1));
        assert!(!b.pack_supplies(&args.clone().with("discardSurplus",false),&s,&w));
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw{index:16,all:true}));
        s.inventory[16] = None;
        s.millis += 6000;
        assert!(!b.pack_supplies(&args,&s,&w));
    }

    #[test]
    fn cooking_output_preserves_the_remainder_after_furnace_crafting() {
        let mut s = full();
        s.integrated = true;
        s.food = 11;
        s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
        s.inventory[12..15].fill(Some(Item::new("cobbled_deepslate",64)));
        s.inventory[9] = Some(Item::new("cobblestone",56));
        for (slot,id) in [(15,"crafting_table"),(16,"furnace"),(17,"chicken"),(18,"granite")] {
            s.inventory[slot] = Some(Item::new(id,1));
        }
        let args = Json::obj().with("goal","dragon").with("pinnedGather",true)
            .with("creditsRun",true).with("freshWorld",true).with("discardSurplus",true);
        assert_eq!(surface_tail(&args,&s,0),Some(18));
        assert_eq!(surface_tail(&args,&s,1),None);
        s.inventory[9] = Some(Item::new("cobblestone",55));
        assert_eq!(surface_tail(&args,&s,0),None);
    }

    #[test]
    fn full_pit_pack_can_make_one_food_slot_while_recovering() {
        let mut s = full();
        s.health = 10.38;
        s.food = 15;
        s.inventory[9..12].fill(Some(Item::new("cobbled_deepslate", 64)));
        s.inventory[12] = Some(Item::new("cobbled_deepslate", 20));
        s.inventory[13..20].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[20] = Some(Item::new("cobblestone", 32));
        s.inventory[21] = Some(Item::new("leather", 2));
        s.inventory[22..24].fill(Some(Item::new("sand", 20)));
        let mut b = Brain::new("test", "epoch".into());
        let w = GridWorld::flat();
        let args = Json::obj().with("goal", "dragon").with("pinnedGather", true);
        assert!(!b.pack_supplies(&args.clone().with("freshWorld", true), &s, &w));
        assert!(!b.pack_supplies(&args.clone().with("discardSurplus", true), &s, &w));
        let args = args.with("freshWorld", true).with("discardSurplus", true);
        assert!(!b.pack_supplies(&args.clone().with("retreatHealth", 11), &s, &w));
        s.health = 9.;
        assert!(!b.pack_supplies(&args, &s, &w));
        s.health = 10.38;
        s.on_fire = true;
        assert!(!b.pack_supplies(&args, &s, &w));
        s.on_fire = false;
        assert!(b.pack_supplies(&args, &s, &w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw { index: 13, all: true }));
        assert!(b.pending_inventory.is_empty());
        s.inventory[13] = None;
        s.millis += 5001;
        assert!(!b.pack_supplies(&args, &s, &w));
    }

    #[test]
    fn hungry_pit_mission_releases_one_slot_only_after_eating_and_safety_checks() {
        let mut s = full();
        s.health = 10.38;
        s.food = 13;
        s.inventory[9..16].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[16] = Some(Item::new("cobblestone", 32));
        // Ordinary merging and offhand packing must stay suppressed.
        s.inventory[17..19].fill(Some(Item::new("sand", 20)));
        s.inventory[19] = Some(Item::new("leather", 2));
        let w = GridWorld::flat();
        let args = Json::obj()
            .with("goal", "dragon")
            .with("pinnedGather", true)
            .with("freshWorld", true)
            .with("discardSurplus", true);
        let start = |s: &Snapshot, args: &Json| {
            let mut b = Brain::new("test", "epoch".into());
            assert_eq!(b.mission_start(args, s, &w).b("active"), Some(true));
            b
        };
        let mut b = start(&s, &args);
        assert_eq!(b.tick(&s, &w).inventory, vec![InvOp::Throw { index: 9, all: true }]);
        assert_eq!(b.mission_status().s("phase"), Some("packing"));
        s.inventory[9] = None;
        s.millis += 5001;
        assert!(b.tick(&s, &w).inventory.is_empty());
        assert_ne!(b.mission_status().s("phase"), Some("packing"));
        s.inventory[9] = Some(Item::new("cobblestone", 64));

        let mut hungry = s.clone();
        hungry.health = 20.;
        hungry.food = 14;
        hungry.hurt_time = 1;
        assert!(start(&hungry, &args).tick(&hungry, &w).inventory.is_empty());
        hungry.hurt_time = 0;
        assert_eq!(
            start(&hungry, &args).tick(&hungry, &w).inventory,
            vec![InvOp::Throw { index: 9, all: true }]
        );
        for blocked in [
            args.clone().with("retreatHealth", 11),
            args.clone().with("discardSurplus", false),
            args.clone().with("freshWorld", false),
        ] {
            assert!(start(&s, &blocked).tick(&s, &w).inventory.is_empty());
        }
        s.inventory[0] = Some(Item::new("bread", 1));
        let mut eating = start(&s, &args);
        assert!(eating.tick(&s, &w).inventory.is_empty());
        assert_eq!(eating.mission_status().s("phase"), Some("eating"));
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        s.entities.push(crate::snapshot::EntityInfo {
            alive: true,
            hostile: true,
            pos: s.pos.add(Vec3::new(3., 0., 0.)),
            ..Default::default()
        });
        assert!(start(&s, &args).tick(&s, &w).inventory.is_empty());
    }

    #[test]
    fn full_inventory_preserves_every_stack_across_all_slot_pairs() {
        for a in 0..35 {
            for b in a + 1..36 {
                let mut s = full();
                for j in 0..36 {
                    s.inventory[j].as_mut().unwrap().damage = j as u32
                }
                s.inventory[a] = Some(Item::new("cobblestone", 31));
                s.inventory[b] = Some(Item::new("cobblestone", 33));
                let before = s.inventory.clone();
                let ops = Packing::default().merge(&s).unwrap();
                for op in ops {
                    match op {
                        InvOp::Swap { index, hotbar } => s.inventory.swap(index, hotbar as usize),
                        InvOp::QuickMove { index } => {
                            let dest = (0..36)
                                .find(|&j| {
                                    (index < 9) != (j < 9) && s.item(j).is_some_and(|v| v.short() == "cobblestone")
                                })
                                .unwrap();
                            let n = s.inventory[index].take().unwrap().count;
                            s.inventory[dest].as_mut().unwrap().count += n;
                        }
                        other => panic!("unexpected {other:?}"),
                    }
                }
                assert_eq!(s.count("cobblestone"), 64);
                assert_eq!(s.inventory[..36].iter().filter(|v| v.is_none()).count(), 1);
                for (j, i) in before.iter().enumerate() {
                    if j != a && j != b {
                        assert_eq!(&s.inventory[j], i)
                    }
                }
            }
        }
    }

    #[test]
    fn refusal_is_bounded_and_partial_stacks_can_share_capacity() {
        let mut s = full();
        let mut p = Packing::default();
        for j in [14, 15, 17] {
            s.inventory[j] = Some(Item::new("dirt", 40))
        }
        assert!(p.merge(&s).is_some());
        p.reconcile(&s);
        assert!(p.merge(&s).is_none());
        s.inventory[14] = Some(Item::new("dirt", 50));
        p.reconcile(&s);
        assert!(p.merge(&s).is_none());
        s.inventory[14] = Some(Item::new("dirt", 10));
        p.reconcile(&s);
        assert!(p.merge(&s).is_some());
    }

    #[test]
    fn trade_and_end_inputs_merge_only_with_real_capacity_and_confirmed_slot_gain() {
        let w = GridWorld::flat();
        let (_, args) = credits_spoil();
        let args = args.with("discardSurplus", false);
        for (id,cap) in [("ender_pearl",16), ("blaze_rod",64), ("ender_eye",64),
            ("blaze_powder",64), ("gold_nugget",64), ("arrow",64), ("white_wool",64),
            ("firework_rocket",64), ("beef",64)] {
            let mut s = full();
            s.integrated = true;
            s.dimension = "minecraft:the_nether".into();
            s.inventory[36] = Some(Item::new("golden_boots",1));
            s.inventory[40] = Some(Item::new("shield",1));
            s.inventory[3] = Some(Item::new(id,cap-4));
            s.inventory[15] = Some(Item::new(id,5));
            s.entities.push(crate::snapshot::EntityInfo { kind:"minecraft:piglin".into(), alive:true,
                id:70, hostile:true, pos:s.pos.add(Vec3::new(2.,0.,0.)), ..Default::default() });
            let mut b = Brain::new("test","epoch".into());
            assert!(!b.pack_supplies(&args,&s,&w), "over capacity {id}");
            s.inventory[15] = Some(Item::new(id,4));
            s.entities[0].targeting_me = true;
            assert!(!b.pack_supplies(&args,&s,&w));
            s.entities[0].targeting_me = false;
            assert!(b.pack_supplies(&args,&s,&w), "{id}");
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::QuickMove {index:15}));
            assert!(!b.pack_supplies(&args,&s,&w), "refused shift click {id}");
            assert!(!crate::workshop::can_accept(&s,&Item::new("obsidian",1)));
            s.inventory[3] = Some(Item::new(id,cap));
            s.inventory[15] = None;
            assert!(crate::workshop::can_accept(&s,&Item::new("obsidian",1)));
        }
    }

    #[test]
    fn capacity_excludes_equipment_and_reserves_whole_nonstackable_outputs() {
        let mut s = full();
        s.inventory[40] = Some(Item::new("ender_pearl",1));
        s.inventory[36] = Some(Item::new("golden_boots",1));
        let room = |s:&Snapshot, id:&str, n| crate::workshop::can_accept(s,&Item::new(id,n));
        assert!(!room(&s,"ender_pearl",1));
        s.inventory[5] = Some(Item::new("ender_pearl",14));
        s.inventory[21] = Some(Item::new("ender_pearl",14));
        assert!(room(&s,"ender_pearl",4));
        assert!(!room(&s,"ender_pearl",5));
        for id in ["white_bed","bow","shield","golden_boots","water_bucket","oak_boat","mushroom_stew"] {
            s.inventory[6] = Some(Item::new(id,1));
            s.inventory[7] = Some(Item::new(id,1));
            assert!(!room(&s,id,1), "{id}");
            s.inventory[7] = None;
            assert!(room(&s,id,1));
            assert!(!room(&s,id,2));
        }
    }

    #[test]
    fn urgent_solo_meal_gets_one_safe_merge_without_sacrificing_a_stack() {
        let (mut s,args) = credits_spoil();
        s.inventory[32..36].fill(Some(Item::new("iron_pickaxe",1)));
        s.inventory[40] = Some(Item::new("shield",1));
        s.food = 12;
        s.inventory[4] = Some(Item::new("blaze_rod",2));
        s.inventory[21] = Some(Item::new("blaze_rod",3));
        let mut b = Brain::new("test","epoch".into());
        let w = GridWorld::flat();
        assert!(b.pack_supplies(&args,&s,&w));
        assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::QuickMove { index:21 }));
        s.inventory[21] = None;
        s.inventory[4] = Some(Item::new("blaze_rod",5));
        assert!(!b.pack_supplies(&args,&s,&w));
        assert!(crate::workshop::can_accept(&s,&Item::new("cooked_beef",1)));
        assert!(b.packing.last_spoil.is_none());
    }

    #[test]
    fn last_end_slots_preserve_eyes_beds_food_arrows_water_and_scaffold() {
        for dim in ["minecraft:the_end", "minecraft:overworld"] {
            let mut s = full();
            let (_,args) = credits_spoil();
            s.integrated = true;
            s.dimension = dim.into();
            s.inventory[9..12].fill(Some(Item::new("cobblestone",64)));
            s.inventory[12] = Some(Item::new("cobblestone",3));
            for (i,id) in ["bow","arrow","white_bed","water_bucket","ender_eye","cooked_beef","blaze_rod","flint_and_steel"].iter().enumerate() {
                s.inventory[i] = Some(Item::new(id,1));
            }
            s.inventory[40] = Some(Item::new("shield",1));
            let mut b = Brain::new("test","epoch".into());
            let mut w = GridWorld::flat();
            assert!(!b.pack_supplies(&args.clone().with("discardSurplus",false),&s,&w));
            w.set(s.feet().down(), "air");
            assert!(!b.pack_supplies(&args,&s,&w));
            w.set(s.feet().down(), "stone");
            assert!(b.pack_supplies(&args,&s,&w));
            assert_eq!(b.pending_inventory.pop_front(), Some(InvOp::Throw {index:12,all:true}));
            s.inventory[12] = Some(Item::new("obsidian",1));
            assert_eq!(s.count("cobblestone"),192);
            s.millis += 6000;
            assert!(!b.pack_supplies(&args,&s,&w));
        }
    }

    #[test]
    fn offhand_does_not_replace_equipment_or_reserve_ignition_material() {
        let mut s = full();
        let mut p = Packing::default();
        s.inventory[9] = Some(Item::new("flint", 1));
        assert_eq!(p.overflow(&s, 0, false), None);
        s.inventory[10] = Some(Item::new("feather", 1));
        s.inventory[OFFHAND] = Some(Item::new("totem_of_undying", 1));
        assert_eq!(p.overflow(&s, 0, false), None);
        s.inventory[OFFHAND] = None;
        assert_eq!(p.overflow(&s, 0, false), Some(InvOp::Swap { index: 10, hotbar: 40 }));
        assert_eq!(p.overflow(&s, 0, false), None);
        s.inventory.swap(10, OFFHAND);
        s.inventory[10] = Some(Item::new("shield", 1));
        s.millis += 5000;
        assert_eq!(p.overflow(&s, 0, false), Some(InvOp::Swap { index: 10, hotbar: 40 }));
    }

    fn recipes(loose: &str, block: &str) -> Vec<RecipeInfo> {
        [(block, loose, 9, 1), (loose, block, 1, 9)]
            .into_iter()
            .map(|(out, source, n, count)| RecipeInfo {
                id: inventory::normalize(out),
                result: inventory::normalize(out),
                result_count: count,
                ingredients: vec![vec![inventory::normalize(source)]; n],
                width: if n == 9 { 3 } else { 1 },
                height: if n == 9 { 3 } else { 1 },
            })
            .collect()
    }

    #[test]
    fn compression_requires_a_net_slot_gain_and_pocket_reversal() {
        for (k, (loose, block)) in MATERIALS.into_iter().enumerate() {
            let mut s = full();
            let p = Packing::default();
            s.inventory[35] = None;
            s.inventory[9] = Some(Item::new("crafting_table", 1));
            s.inventory[10..13].fill(Some(Item::new(loose, 64)));
            s.recipes = recipes(loose, block).into();
            assert_eq!(p.craft(&s, 1), Some((k, true, 15)));
            assert_eq!(p.craft(&s, 0), None);
            assert_eq!(p.craft(&s, 4), None);
            s.inventory[12] = None;
            assert_eq!(p.craft(&s, 2), None);
            s.inventory[12] = Some(Item::new(block, 5));
            assert_eq!(p.craft(&s, 1), Some((k, true, 8)));
            let mut r = recipes(loose, block);
            r[1].width = 3;
            s.recipes = r.into();
            assert_eq!(p.craft(&s, 1), None);
        }
    }

    #[test]
    fn interrupted_job_only_credits_verified_blocks_and_preserves_unrelated_stock() {
        let mut s = full();
        let mut p = Packing::default();
        s.recipes = recipes("coal", "coal_block").into();
        s.inventory[3] = Some(Item::new("coal_block", 6));
        s.inventory[4] = Some(Item::new("coal", 9));
        assert_eq!(p.craft(&s, 0), None);
        p.watching = Some((0, 3, 27, 8));
        p.reconcile(&s);
        assert_eq!(p.stored[0], 2);
        assert_eq!(p.craft(&s, 0), Some((0, false, 9)));
        p.watching = Some((0, 6, 9, 0));
        p.reconcile(&s);
        assert_eq!(p.stored[0], 2);
        s.inventory[4] = None;
        assert_eq!(p.craft(&s, 0), None);
        assert_eq!(p.craft(&s, 1), Some((0, false, 9)));
    }

    #[test]
    fn hook_defers_to_safety_and_only_operates_in_survival_campaigns() {
        let mut s = full();
        let mut b = Brain::new("test", "epoch".into());
        let w = GridWorld::flat();
        s.inventory[9..11].fill(Some(Item::new("sand", 20)));
        let args = Json::obj().with("goal", "dragon");
        assert!(!b.pack_supplies(&args, &s, &w));
        let args = args.with("pinnedGather", true);
        s.in_lava = true;
        assert!(!b.pack_supplies(&args, &s, &w));
        s.in_lava = false;
        assert!(b.pack_supplies(&args, &s, &w));
        assert!(!b.pending_inventory.is_empty());
        b.pending_inventory.clear();
        assert!(!b.pack_supplies(&args, &s, &w));
    }

    #[test]
    fn packing_craft_belongs_to_the_mission_and_cancels_with_it() {
        let mut s = full();
        let mut b = Brain::new("test", "epoch".into());
        let w = GridWorld::flat();
        s.inventory[35] = None;
        s.inventory[9] = Some(Item::new("crafting_table", 1));
        s.inventory[10..13].fill(Some(Item::new("raw_iron", 64)));
        s.recipes = recipes("raw_iron", "raw_iron_block").into();
        let args = Json::obj().with("goal", "dragon").with("pinnedGather", true);
        b.mission_start(&args, &s, &w);
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("packing"));
        assert!(b.jobs.running().is_some());
        b.end_mission("timeout", &s);
        assert!(b.jobs.running().is_none());
    }
}
