//! Deterministic replay of the exhausted survey boundary. The only seeded
//! campaign state is the spent leg counter. Sim owns raycast mining, Bench
//! owns inventory and menu receipts. Model gravel placement and loot here.
use super::*;
use crate::snapshot::{Action, Crosshair, InvOp, Item, RecipeInfo};
use crate::workshop::tests::Bench;

#[test]
fn spent_survey_mines_recycles_and_collects_ignition_before_rearming() {
    let mut bench = Bench::new();
    let source = BlockPos::new(1, 64, 0);
    bench.sim.world.set(source, "minecraft:gravel");
    for (slot, id) in [
        "stone_pickaxe",
        "bucket",
        "water_bucket",
        "iron_ingot",
        "crafting_table",
    ]
    .iter()
    .enumerate()
    {
        bench.sim.give(slot, id, 1);
    }
    bench.sim.give(5, "stick", 2);
    bench.sim.give(6, "bread", 4);
    let recipe_id = "minecraft:flint_and_steel";
    bench.recipes = vec![RecipeInfo {
        id: recipe_id.into(),
        result: recipe_id.into(),
        result_count: 1,
        width: 0,
        height: 0,
        ingredients: vec![
            vec!["minecraft:iron_ingot".into()],
            vec!["minecraft:flint".into()],
        ],
    }]
    .into();
    let mut brain = Brain::new("qa", "session".into());
    let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
    let mut s = bench.snapshot();
    s.integrated = true;
    let result = brain.call("agent.campaign_start", &stage, &s, &bench.sim.world);
    assert_eq!(result.b("active"), Some(true), "{result}");
    let c = brain.campaign.as_mut().unwrap();
    c.lake_legs = Campaign::DEFAULT_LAKE_LEGS;
    assert!(!c.survey_lakes(&stage));

    let mut target = Some(source);
    let mut updates = Vec::new();
    let mut placements = 0;
    let mut recipes = 0;
    let mut transfers = 0;
    let mut pending = None;
    for tick in 0..350 {
        if let Some((due, id)) = pending {
            if tick >= due {
                bench.add(Item::new(id, 1));
                pending = None;
            }
        }
        let mut s = bench.snapshot();
        s.integrated = true;
        s.block_updates.append(&mut updates);
        assert!(s.action_errors.is_empty(), "{:?}", s.action_errors);
        let mut controls = brain.tick(&s, &bench.sim.world);
        let c = brain
            .campaign
            .as_ref()
            .expect("campaign ended before rearming");
        assert_eq!(c.lake_legs, Campaign::DEFAULT_LAKE_LEGS);
        if c.survey_lakes(&stage) {
            assert_eq!(c.lava_start, Some(Campaign::DEFAULT_LAKE_LEGS));
            assert!(c.ignition_recycled && c.ignition_crafted);
            assert!(
                brain
                    .events
                    .events
                    .iter()
                    .any(|e| e.kind == "mission_step_verified"
                        && e.data.b("recoverIgnition") == Some(true)
                        && e.data.get("observedAt") == Some(&Json::from(source.arr())))
            );
            assert_eq!(
                (bench.sim.broken, placements, recipes, transfers),
                (3, 2, 1, 1)
            );
            assert_eq!(s.count(recipe_id), 1);
            assert_eq!(
                s.count("iron_ingot") + s.count("flint") + s.count("gravel"),
                0
            );
            assert_eq!((s.count("bucket"), s.count("water_bucket")), (1, 1));
            assert!(!s.screen_open && !brain.workshop.busy());
            return;
        }
        assert_eq!(c.lava_start, None);
        assert!(controls.chat.is_empty());
        if controls.use_click {
            assert!(c.ignition_recycled && target.is_none() && pending.is_none());
            let Some(Crosshair::Block { pos, face }) = s.crosshair.clone() else {
                panic!("placement without support")
            };
            assert_eq!(face, crate::interact::UP);
            assert_eq!(s.held().unwrap().short(), "gravel");
            let p = pos.up();
            assert_eq!(s.feet().dist_sqr(p), 1);
            assert_eq!(bench.sim.world.state(p), "minecraft:air");
            assert!(bench.take_one("minecraft:gravel"));
            bench.set_block(p, "minecraft:gravel");
            placements += 1;
            target = Some(p);
            controls.use_click = false;
        }
        for action in &controls.actions {
            if let Action::PlaceRecipe { recipe, .. } = action {
                assert_eq!(recipe, recipe_id);
                assert_eq!((s.count("iron_ingot"), s.count("flint")), (1, 1));
                recipes += 1;
            }
        }
        for op in &controls.inventory {
            if matches!(op, InvOp::QuickMoveMenu { slot: 0 }) {
                assert_eq!(s.count(recipe_id), 0);
                transfers += 1;
            }
        }
        let broken = bench.sim.broken;
        bench.step(&controls);
        if bench.sim.broken != broken {
            let p = target.take().expect("unrequested excavation");
            assert!(controls.attack_hold);
            assert_eq!(bench.sim.world.state(p), "minecraft:air");
            updates.push((p, "minecraft:air".to_owned()));
            assert!(pending.is_none());
            // The first natural break drops gravel. One recycled roll fails
            // before the successful flint roll. Delay both recycled pickups.
            pending = Some(match broken {
                0 => (tick + 1, "gravel"),
                1 => (tick + 3, "gravel"),
                2 => (tick + 3, "flint"),
                _ => panic!("unexpected extra break"),
            });
        }
    }
    let c = brain.campaign.as_ref().unwrap();
    panic!(
        "recovery timed out in {} after {} breaks, {placements} placements, {recipes} recipes, {transfers} transfers. Last {} mission {}",
        c.phase, bench.sim.broken, c.last, brain.mission_result
    );
}
