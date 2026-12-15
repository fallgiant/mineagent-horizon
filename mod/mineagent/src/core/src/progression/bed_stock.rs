//! Short, optional supply window before departure with the eye reserve.
//! Every real job produces a verified inventory delta before another is chosen.
use super::*;
use crate::snapshot::Item;

fn job(s: &Snapshot, args: Json) -> Option<Json> {
    let item = args.s("item")?.to_owned();
    let n = u32::try_from(args.i("count")?).ok()?;
    Some(
        gain(
            "craft",
            "Prepare a spare bed for the End from carried supplies.",
            "crafting.craft",
            args,
            &item,
            s.count(&item) + n,
        )
        .with("endBedSupply", true),
    )
}

// Test the entire chain before converting logs. The projected snapshot is
// private to this check. Only the first batch is ever requested.
fn carried(s: &Snapshot, w: &dyn BlockView, args: &Json) -> Option<Json> {
    let mut ready = s.clone();
    // Keep enough string for a bow until a usable one is observed.
    let mut reserve: u32 =
        if s.inventory.iter().take(36).flatten().any(|it| {
            it.short() == "bow" && it.count > 0 && it.durability_left().is_none_or(|n| n > 3)
        }) {
            0
        } else {
            3
        };
    for it in ready
        .inventory
        .iter_mut()
        .take(36)
        .flatten()
        .filter(|i| i.short() == "string")
    {
        let keep = reserve.min(it.count);
        it.count -= keep;
        reserve -= keep;
    }
    let mut best = crate::brain::bed_craft(&ready, w, args);
    if best
        .as_ref()
        .is_some_and(|a| a.s("item") == Some("minecraft:white_wool"))
    {
        return job(s, best?);
    }
    let mut count = best.as_ref().and_then(|a| a.i("count")).unwrap_or(0);
    let mut spent = 0;
    // Do not empty an oversized log stack just to gain a bed slot.
    let capacity = (s.inventory.iter().take(36).filter(|v| v.is_none()).count() as i64 - 4)
        .min(i64::from(fleece::TARGET.saturating_sub(fleece::beds(s))));
    // Six beds, a shield, handles and a furnace batch cost at most 32
    // planks. Project one species at a time and prefer the fewest logs
    // that fund the largest verified craft. Actual outputs are rechecked.
    for log in LOGS {
        if count >= capacity && spent == 0 {
            break;
        }
        if s.count(log) == 0 {
            continue;
        }
        let boards = planks(log);
        let Some(r) = workshop::find_recipe(s, &boards).filter(|r| {
            r.fits_2x2()
                && r.result_count == 4
                && r.ingredients.len() == 1
                && r.ingredients[0].iter().any(|id| short(id) == *log)
                && r.ingredients[0]
                    .iter()
                    .all(|id| short(id) == *log || s.count(short(id)) == 0)
        }) else {
            continue;
        };
        let mut view = ready.clone();
        for n in 1..=8u32 {
            let Some(slot) = view
                .inventory
                .iter_mut()
                .take(36)
                .find(|v| v.as_ref().is_some_and(|i| i.short() == *log && i.count > 0))
            else {
                break;
            };
            let stack = slot.as_mut()?;
            stack.count -= 1;
            if stack.count == 0 {
                *slot = None;
            }
            let mut output = 4;
            for board in view
                .inventory
                .iter_mut()
                .take(36)
                .flatten()
                .filter(|i| i.short() == boards)
            {
                let add = output.min(64u32.saturating_sub(board.count));
                board.count += add;
                output -= add;
            }
            if output > 0 {
                let Some(space) = view.inventory.iter_mut().take(36).find(|v| v.is_none()) else {
                    break;
                };
                *space = Some(Item::new(&boards, output));
            }
            let Some(craft) = crate::brain::bed_craft(&view, w, args) else {
                continue;
            };
            // A string conversion prepares one bed, irrespective of the
            // number of individual wool outputs the job requests.
            let beds = if craft.s("item") == Some("minecraft:white_wool") {
                1
            } else {
                craft.i("count")?
            };
            let beds = beds.min(capacity);
            if beds > count || (beds == count && n < spent) {
                count = beds;
                spent = n;
                best = Some(
                    Json::obj()
                        .with("item", normalize(&boards))
                        .with("count", 4 * n)
                        .with("recipeId", r.id.as_str())
                        .with("autoCraftingTable", false)
                        .with("closeAfter", true),
                );
            }
            if beds >= capacity {
                break;
            }
        }
    }
    job(s, best?)
}

pub(super) fn next(survey: &Survey<'_>, args: &Json, events: &EventStore) -> Option<Json> {
    let s = survey.s;
    if args.b("creditsRun") != Some(true)
        || args.b("freshWorld") != Some(true)
        || args.b("endBeds") == Some(false)
        || !survey.can_cast
        || !s.integrated
        || s.creative
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.sleeping_head.is_some()
        || s.gliding
        || s.vehicle.is_some()
        || s.using_item
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.health < 18.
        || s.food < 18
        || survey.prepared_food() < TRAVEL_MINIMUM
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 196.
        })
        || s.inventory.iter().take(36).filter(|v| v.is_none()).count() < 5
        || fleece::beds(s) >= fleece::TARGET
    {
        return None;
    }
    if s.count("white_wool") + s.count("string") / 4 < 2
        && !survey
            .stock
            .iter()
            .any(|(id, n)| id.ends_with("_wool") && *n >= 3)
    {
        return None;
    }
    let mut tried_sheep = false;
    let mut started = 0;
    for e in events
        .events
        .iter()
        .rev()
        .take_while(|e| !matches!(e.kind.as_str(), "world_joined" | "world_left"))
    {
        if e.kind == "mission_ended"
            && let Some(n) = e.data.get("next")
        {
            if n.b("endBedSupply") == Some(true) {
                return None;
            }
            tried_sheep |= n.s("bedSheep").is_some();
        }
        if e.kind == "mission_step_started" && e.data.b("endBedSupply") == Some(true) {
            started += 1;
            if started >= 10 || s.millis.saturating_sub(e.at_ms) >= 25_000 {
                return None;
            }
        }
    }
    if let Some(job) = carried(s, survey.world, args) {
        return Some(job);
    }
    // One opportunity only. Do not assume fleece color, drops, or that
    // the animal is still eligible by the time the campaign acts.
    if tried_sheep
        || s.count("shears") > 0
        || s.count("white_wool") != 2
        || !s
            .entities
            .iter()
            .any(|e| e.short_kind() == "sheep" && e.alive && e.pos.distance(s.pos) <= 2.75)
    {
        return None;
    }
    let mut preview = s.clone();
    let slot = preview
        .inventory
        .iter_mut()
        .take(36)
        .find(|i| i.is_none())?;
    *slot = Some(Item::new("white_wool", 1));
    carried(&preview, survey.world, args)?;
    let (tool, action) = crate::forage::Forage::default().next(s, survey.world)?;
    if tool != "combat.start_entity" {
        return None;
    }
    let uuid = action.s("uuid")?;
    let sheep = s
        .entities
        .iter()
        .find(|e| e.uuid == uuid && e.short_kind() == "sheep")?;
    if sheep.pos.distance(s.pos) > 2.75 || sheep.pos.block().y != s.feet().y {
        return None;
    }
    Some(
        advice(
            "forage",
            "Check one nearby sheep for the final wool. Resume travel without a confirmed drop.",
            &[],
        )
        .with("bedSheep", uuid),
    )
}
