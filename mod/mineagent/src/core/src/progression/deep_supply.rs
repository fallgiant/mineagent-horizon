//! Keep a diamond-capable pick for the ore. Only the fresh solo credits
//! route uses this budget, and only for blind staircase or tunnel cuts.
use super::*;

/// A solid flight takes three cuts per level. Leave a short horizontal
/// search, three ore drops and an emergency return repair margin.
pub(crate) fn conserve(s: &Snapshot) -> bool {
    if !s.integrated
        || !s.in_world
        || s.creative
        || s.dead
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.health < 16.
        || s.food < 16
        || short(&s.dimension) != "overworld"
        || s.count("diamond") >= 3
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
    {
        return false;
    }
    let uses: u32 = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|it| it.count > 0 && pick_tier(it.short()) >= 3)
        .map(|it| it.durability_left().unwrap_or(0).saturating_sub(3))
        .sum();
    let depth = (s.feet().y + 52).max(0) as u32;
    uses > 0 && uses < 3 * depth + 64
}

// Confirm the same pinned, one-block trial the next mission can actually
// dispatch. Limit the preview to the proposed bank, without rescanning the
// surrounding ore volume or recording a mission event.
pub(crate) fn ignition_at(
    s: &Snapshot,
    w: &dyn BlockView,
    events: &EventStore,
    stance: BlockPos,
    bank: BlockPos,
) -> bool {
    let mut arrival = s.clone();
    arrival.pos = stance.bottom_center();
    let mut survey = Survey::new(&arrival, w);
    survey.can_cast = true;
    survey.dig = true;
    survey.pinned = true;
    survey.surveyed = true;
    survey.sources.insert("gravel".into(), vec![bank]);
    survey.tier >= 2
        && survey.pickup_ready(events, "ignitionReserve")
        && survey.gravel_trial(GatherScope::AdjacentIgnition).is_some()
}

impl Survey<'_> {
    // The lake survey can finish with one spare ingot, which an iron
    // replacement pick or the last armor craft immediately consumes.
    // Use a visible dry face before leaving that iron seam. Never turn a
    // missing spare into a separate search or delay a funded craft.
    pub(super) fn deep_ignition(
        &mut self,
        stage: &str,
        next: &Json,
        events: &EventStore,
    ) -> Option<Json> {
        let s = self.s;
        if !s.integrated
            || !s.in_world
            || s.creative
            || s.dead
            || s.gliding
            || s.damage_taken > 0.
            || !self.can_cast
            || !self.dig
            || !self.pinned
            || self.survey_lakes
            || self.tier < 2
            || s.food < 18
            || s.health < 18.
            || self.prepared_food() < TRAVEL_MINIMUM
            || s.count("water_bucket") == 0
            || s.count("furnace") == 0
            || s.count("obsidian") > 0
            || crate::speedcast::igniter(s).is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || s.count("iron_chestplate") == 0
            || s.count("shield") == 0
        {
            return None;
        }
        let iron = s.count("iron_ingot");
        let raw = s.count("raw_iron");
        if next.s("kind") == Some("scout") {
            let ids = next.get("lookFor")?.as_array()?;
            if stage != "eyes"
                || iron > 0
                || next.b("seekLake") == Some(true)
                || next.i("nearbyMatches").unwrap_or(0) > 0
                || !ids
                    .iter()
                    .any(|id| matches!(id.as_str(), Some("diamond_ore" | "obsidian")))
            {
                return None;
            }
            // A previous adjacent drop is only raw iron. Convert it once
            // both ingredients are in hand, without a fuel search or a
            // detour away from a visible lake. Keep one coal for the trip.
            if raw > 0 {
                if !self.speedcast
                    || s.count("bucket") == 0
                    || s.count("flint") + s.count("gravel") == 0
                    || !self.pickup_ready(events, "ignitionBatch")
                {
                    return None;
                }
                let fuel = ["coal", "charcoal"].into_iter().find(|id| s.count(id) >= 2)?;
                return Some(
                    self.smelt_job("raw_iron", "iron_ingot", 1, Some(normalize(fuel)))
                        .with("ignitionBatch", true),
                );
            }
        } else {
            let args = next.get("arguments")?;
            let count = u32::try_from(args.i("count")?).ok()?;
            // Only the final boots load or the dedicated pick load can
            // be short by exactly one. Reuse already-budgeted fuel only.
            if next.s("tool") != Some("furnace.smelt")
                || args.s("input") != Some("minecraft:raw_iron")
                || args.s("output") != Some("minecraft:iron_ingot")
                || !matches!(
                    args.s("fuel"),
                    Some("minecraft:coal" | "minecraft:charcoal")
                )
                || count == 0
                || count > raw
                || !((stage == "armor"
                    && self.tier >= 3
                    && iron + count == 4
                    && s.count("iron_boots") == 0
                    && s.count("iron_leggings") > 0
                    && s.count("iron_helmet") > 0)
                    || (stage == "iron" && self.tier == 2 && iron + count == 3))
            {
                return None;
            }
            if raw > count {
                return self.pickup_ready(events, "ignitionBatch").then(|| {
                    self.smelt_job(
                        "raw_iron",
                        "iron_ingot",
                        count + 1,
                        Some(args.s("fuel").unwrap().into()),
                    )
                    .with("ignitionBatch", true)
                });
            }
        }
        if !self.pickup_ready(events, "ignitionIron") {
            return None;
        }
        let f = s.feet();
        let w = self.world;
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let p = f.offset(x, 0, z);
            let Some(b) = w.block(p) else { continue };
            if !matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore")
                || !b.breakable()
                || ![f.down(), p.down()].into_iter().all(|q| {
                    w.block(q).is_some_and(|v| {
                        v.full()
                            && v.standable()
                            && !v.falls
                            && v.fluid == crate::blocks::Fluid::None
                    })
                })
                || [
                    p.up(),
                    p.offset(1, 0, 0),
                    p.offset(-1, 0, 0),
                    p.offset(0, 0, 1),
                    p.offset(0, 0, -1),
                ]
                .into_iter()
                .any(|q| {
                    w.block(q).is_none_or(|n| {
                        n.fluid != crate::blocks::Fluid::None
                            || n.dangerous
                            || q == p.up() && !n.is_air()
                    })
                })
                || interact::exposed_hit(w, s.eye(), p).is_none()
                || crate::inventory::best_tool_for(s, &b)
                    .and_then(|i| s.item(i))
                    .is_none_or(|i| {
                        pick_tier(i.short()) < 2 || i.durability_left().unwrap_or(0) < 12
                    })
            {
                continue;
            }
            return Some(
                gain(
                    "gather",
                    "Save one exposed iron drop for portal ignition before the deep journey.",
                    "baritone.mine",
                    Json::obj()
                        .with("blocks", vec![normalize(&b.id)])
                        .with("quantity", 1),
                    "raw_iron",
                    raw + 1,
                )
                .with("observedAt", p.arr())
                .with("dimension", s.dimension.as_str())
                .with("noTerrainEdits", true)
                .with("ignitionIron", true),
            );
        }
        None
    }

    pub(super) fn deep_pick(&mut self, next: &Json, events: &EventStore) -> Option<Json> {
        let s = self.s;
        if self.ore_trip(next)?.0 != 3
            || next.i("nearbyMatches").unwrap_or(0) != 0
            || !self.can_cast
            || !conserve(s)
            || self.nutrition < TRAVEL_MINIMUM
            || s.screen_open
            || s.vehicle.is_some()
            || s.using_item
            || s.hurt_time > 0
            || s.count("crafting_table") == 0
            || self.count("stone_material") < 3
            || s.inventory
                .iter()
                .take(36)
                .filter(|it| it.is_none())
                .count()
                < 3
            || s.inventory.iter().take(36).flatten().any(|it| {
                it.short() == "stone_pickaxe"
                    && it.count > 0
                    && it.durability_left().is_some_and(|n| n > 3)
            })
            || events
                .events
                .iter()
                .rev()
                .take_while(|e| {
                    !matches!(e.kind.as_str(), "world_left" | "world_joined")
                        && s.millis.saturating_sub(e.at_ms) < 90_000
                })
                .any(|e| e.kind == "mission_step_started" && e.data.b("tunnelPick") == Some(true))
        {
            return None;
        }
        // Use carried supplies only. Keep two handles for the diamond pick.
        // A tight staircase may use the normal guarded workshop alcove.
        let step = if s.count("stick") >= 4 {
            self.craft("stone_pickaxe", true)
        } else if self.count("planks") >= 2 {
            self.craft("stick", false)
        } else {
            let log = self.plank_source(LOGS)?;
            self.craft(&planks(log), false)
        };
        (step.s("kind") == Some("craft")).then(|| step.with("tunnelPick", s.count("stick") >= 4))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Item, RecipeInfo};

    #[test]
    fn save_one_ignition_ingot_in_the_final_armor_load_without_a_second_iron_trip() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (slot, id) in [
            "iron_pickaxe",
            "water_bucket",
            "shield",
            "furnace",
            "iron_chestplate",
            "iron_helmet",
            "iron_leggings",
            "coal",
            "stone_axe",
            "crafting_table",
            "bucket",
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(slot, id, 1);
        }
        sim.give(11, "cooked_chicken", 2);
        sim.give(12, "raw_iron", 4);
        let mut s = sim.snapshot();
        s.integrated = true;
        let face = s.feet().offset(1, 0, 0);
        sim.world.set(face, "iron_ore");
        let args = Json::obj()
            .with("goal", "dragon")
            .with("freshWorld", true)
            .with("creditsRun", true)
            .with("allowBreak", true)
            .with("allowPlace", true)
            .with("pinnedGather", true);
        let plan_step = |s: &Snapshot, w: &GridWorld, args: &Json, events: &EventStore| {
            plan(s, w, events, args).get("next").unwrap().clone()
        };
        let mut events = EventStore::new("qa".into());
        let pin = plan_step(&s, &sim.world, &args, &events);
        assert_eq!(
            pin.get("observedAt"),
            Some(&Json::from(face.arr())),
            "{pin}"
        );
        assert_eq!(pin.b("noTerrainEdits"), Some(true));
        assert_eq!(pin.b("ignitionIron"), Some(true));
        for flag in ["creditsRun", "freshWorld", "allowPlace"] {
            assert_ne!(
                plan_step(&s, &sim.world, &args.clone().with(flag, false), &events)
                    .b("ignitionIron"),
                Some(true)
            );
        }
        sim.world.set(face.down(), "lava");
        assert_eq!(
            plan_step(&s, &sim.world, &args, &events).s("kind"),
            Some("smelt")
        );
        sim.world.set(face.down(), "stone");
        events.push("mission_step_started", s.millis, pin);
        assert_eq!(
            plan_step(&s, &sim.world, &args, &events).s("kind"),
            Some("smelt")
        );
        s.inventory[12] = Some(Item::new("raw_iron", 5));
        sim.world.set(face, "air");
        let batch = plan_step(&s, &sim.world, &args, &events);
        assert_eq!(batch.b("ignitionBatch"), Some(true), "{batch}");
        assert_eq!(batch.get("arguments").unwrap().i("count"), Some(5));
        assert_eq!(
            batch.get("verify").unwrap().as_array().unwrap()[0].i("count"),
            Some(5)
        );
        s.inventory[13] = Some(Item::new("flint_and_steel", 1));
        assert_eq!(
            plan_step(&s, &sim.world, &args, &events)
                .get("arguments")
                .unwrap()
                .i("count"),
            Some(4)
        );
    }

    #[test]
    fn blind_ore_and_obsidian_travel_can_take_only_an_adjacent_face_once() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (slot, id) in [
            "diamond_pickaxe",
            "water_bucket",
            "shield",
            "furnace",
            "iron_chestplate",
            "cooked_beef",
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(slot, id, 1);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let f = s.feet();
        let mut events = EventStore::new("qa".into());
        let check = |s: &Snapshot, w: &GridWorld, ids: Vec<&str>, events: &EventStore| {
            let mut survey = Survey::new(s, w);
            survey.can_cast = true;
            survey.dig = true;
            survey.pinned = true;
            survey.deep_ignition(
                "eyes",
                &Json::obj().with("kind", "scout").with("lookFor", ids),
                events,
            )
        };
        sim.world.set(f.offset(2, 0, 0), "iron_ore");
        assert!(check(&s, &sim.world, vec!["obsidian", "lava"], &events).is_none());
        sim.world.set(f.offset(1, 0, 0), "deepslate_iron_ore");
        assert!(check(&s, &sim.world, vec!["oak_log"], &events).is_none());
        let pin = check(&s, &sim.world, vec!["obsidian", "lava"], &events).unwrap();
        assert_eq!(
            pin.get("observedAt"),
            Some(&Json::from(f.offset(1, 0, 0).arr()))
        );
        events.push("mission_step_started", s.millis, pin);
        assert!(check(&s, &sim.world, vec!["obsidian", "lava"], &events).is_none());
    }

    #[test]
    fn finish_the_reserved_raw_drop_only_on_a_blind_leg_with_spare_fuel() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (slot, id) in ["diamond_pickaxe", "water_bucket", "bucket", "shield", "furnace",
            "iron_chestplate", "cooked_beef", "raw_iron", "flint", "coal"].into_iter().enumerate() {
            sim.give(slot, id, 1);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut events = EventStore::new("qa".into());
        let check = |s: &Snapshot, matches: i32, events: &EventStore| {
            let mut survey = Survey::new(s, &sim.world);
            survey.speedcast = true;
            survey.can_cast = true;
            survey.dig = true;
            survey.pinned = true;
            survey.deep_ignition("eyes", &Json::obj().with("kind", "scout")
                .with("lookFor", vec!["obsidian", "lava"]).with("nearbyMatches", matches), events)
        };
        assert!(check(&s, 0, &events).is_none());
        s.inventory[9].as_mut().unwrap().count = 2;
        assert!(check(&s, 1, &events).is_none());
        let job = check(&s, 0, &events).unwrap();
        assert_eq!(job.s("tool"), Some("furnace.smelt"));
        assert_eq!(job.get("arguments").unwrap().i("count"), Some(1));
        events.push("mission_step_started", s.millis, job);
        assert!(check(&s, 0, &events).is_none());
    }

    #[test]
    fn deep_tunnel_uses_only_carried_materials_and_reserves_two_handles() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for (slot, id, n) in [
            (0, "iron_pickaxe", 1),
            (1, "crafting_table", 1),
            (2, "bread", 3),
            (3, "cobblestone", 3),
            (4, "stick", 4),
        ] {
            sim.give(slot, id, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        s.recipes = vec![RecipeInfo {
            id: normalize("stone_pickaxe"),
            result: normalize("stone_pickaxe"),
            result_count: 1,
            ingredients: [
                "cobblestone",
                "cobblestone",
                "cobblestone",
                "stick",
                "stick",
            ]
            .into_iter()
            .map(|id| vec![normalize(id)])
            .collect(),
            width: 3,
            height: 3,
        }]
        .into();
        let scout = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["diamond_ore", "deepslate_diamond_ore"]);
        let mut events = EventStore::new("qa".into());
        let supply = |s: &Snapshot, next: &Json, events: &EventStore| {
            let mut plan = Survey::new(s, &sim.world);
            plan.can_cast = true;
            plan.deep_pick(next, events)
        };
        let step = supply(&s, &scout, &events).unwrap();
        assert_eq!(step.b("tunnelPick"), Some(true));
        assert_eq!(
            step.get("arguments").unwrap().s("item"),
            Some("minecraft:stone_pickaxe")
        );
        assert!(supply(&s, &scout.clone().with("nearbyMatches", 1), &events).is_none());
        assert!(
            supply(
                &s,
                &scout.clone().with("lookFor", vec!["iron_ore"]),
                &events
            )
            .is_none()
        );
        s.inventory[4] = Some(Item::new("stick", 2));
        assert!(supply(&s, &scout, &events).is_none());
        s.inventory[4] = Some(Item::new("stick", 4));
        s.inventory[5] = Some(Item::new("stone_pickaxe", 1));
        assert!(supply(&s, &scout, &events).is_none());
        s.inventory[5] = None;
        events.push("mission_step_started", s.millis, step);
        assert!(supply(&s, &scout, &events).is_none());
    }
}
