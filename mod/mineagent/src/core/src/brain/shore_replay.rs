//! Series 18, after a diamond shaft resurfaced on a lower riverbank.
//! The 21×12×21 capture includes the emptied original shaft, waterlogged
//! vegetation and leaf states. Only the surrounding flat apron is synthetic.
use super::*;
use crate::sim::{GridWorld, Sim};
use std::time::Duration;

fn shore() -> Sim {
    let mut world = GridWorld::flat();
    world.ground = 63;
    let origin = BlockPos::new(0, 63, 0);
    let mut count = 0;
    for (y, layer) in LAYERS.iter().enumerate() {
        assert_eq!(layer.len(), 21 * 21);
        for (i, cell) in layer.bytes().enumerate() {
            let id = if cell == b'.' {
                "minecraft:air"
            } else {
                count += 1;
                PALETTE[LABELS.iter().position(|&v| v == cell).unwrap()]
            };
            world.set(
                origin.offset((i % 21) as i32 - 10, y as i32 - 6, (i / 21) as i32 - 10),
                id,
            );
        }
    }
    assert_eq!(count, 3094);
    let mut sim = Sim::new(world, Vec3::new(0.75390207138, 63., 0.45827561927));
    sim.tick = 73872;
    sim.selected = 5;
    for (slot, id, left) in [
        (2, "iron_pickaxe", 59),
        (8, "diamond_pickaxe", 1478),
        (9, "wooden_pickaxe", 56),
        (21, "stone_pickaxe", 3),
    ] {
        sim.give(slot, id, 1);
        let pick = sim.inventory[slot].as_mut().unwrap();
        pick.damage = pick.max_damage - left;
    }
    for (slot, id) in [
        "iron_boots",
        "iron_leggings",
        "iron_chestplate",
        "iron_helmet",
        "shield",
    ]
    .iter()
    .enumerate()
    {
        sim.give(36 + slot, id, 1);
    }
    for (id, amount) in [
        ("andesite", 10),
        ("birch_planks", 1),
        ("birch_sapling", 1),
        ("bucket", 1),
        ("cobbled_deepslate", 65),
        ("cobblestone", 273),
        ("cooked_chicken", 1),
        ("cooked_porkchop", 1),
        ("crafting_table", 1),
        ("diorite", 6),
        ("dirt", 13),
        ("egg", 1),
        ("flint_and_steel", 1),
        ("furnace", 1),
        ("granite", 80),
        ("raw_iron", 1),
        ("rotten_flesh", 2),
        ("stick", 2),
        ("stone_axe", 1),
        ("water_bucket", 1),
        ("wheat_seeds", 2),
        ("white_wool", 6),
        ("wildflowers", 1),
    ] {
        let mut n = amount;
        while n > 0 {
            let slot = sim.inventory.iter().position(Option::is_none).unwrap();
            sim.give(slot, id, n.min(64));
            n -= n.min(64);
        }
    }
    assert_eq!(sim.inventory.iter().filter(|it| it.is_none()).count(), 3);
    sim
}

fn replay(sim: &Sim, history: bool, mouth: Option<BlockPos>, exhausted: bool) -> (Brain, Campaign) {
    replay_at(sim, history, mouth, exhausted, 76)
}

fn replay_at(
    sim: &Sim,
    history: bool,
    mouth: Option<BlockPos>,
    exhausted: bool,
    lake_legs: u32,
) -> (Brain, Campaign) {
    let mut s = sim.snapshot();
    s.integrated = true;
    let w = &sim.world;
    let mut b = Brain::new("qa", "session".into());
    let stage = Json::obj()
        .with("goal", "credits")
        .with("freshWorld", true)
        .with("fastStart", true)
        .with("autoShelter", true)
        .with("discardSurplus", true)
        .with("portalCamp", true)
        .with("autoRespawn", true)
        .with("maxRespawns", 3);
    let result = b.call("agent.campaign_start", &stage, &s, w);
    assert_eq!(result.b("active"), Some(true), "{result}");
    let mut c = b.campaign.take().unwrap();
    c.lake_legs = lake_legs;
    c.lake_recovery.retries = 1;
    assert!(!c.survey_lakes(&stage));
    let hint = Json::obj()
        .with("kind", "scout")
        .with("nearbyMatches", 0)
        .with("rangedSupply", true)
        .with("lookFor", vec!["obsidian", "lava"]);
    if history {
        c.steps = 203;
        c.respawns = 1;
        c.stair_exit = mouth.map(|p| (s.dimension.clone(), p));
        c.last_survey = Some(s.feet().offset(-1, -1, 0));
        c.retries = 32;
        c.last_failure = "0:needs_assistance:scout:null".into();
        for (i, tick) in [
            72236, 72334, 72458, 72558, 72682, 72781, 72905, 73029, 73153, 73277, 73401, 73547,
            73684, 73738, 73817, 73872,
        ]
        .into_iter()
        .enumerate()
        {
            c.attempts = 543 + i as u32;
            s.tick = tick;
            s.millis = tick * 50;
            b.campaign_failure(&mut c, &s, "needs_assistance", &hint);
        }
        assert_eq!(c.retries, 48);
    }
    // Keep the runner stationary across failed handoffs. Let the real
    // scout update bearings, failed destinations and stationary counters.
    for i in 0..if history { 3 } else { 1 } {
        if i > 0 {
            b.nav.stop();
            b.nav_task = None;
            s.tick += 60;
            s.millis += 3000;
            c.attempts += 1;
            b.campaign_failure(&mut c, &s, "needs_assistance", &hint);
        }
        c.last = Json::obj();
        let mut scout = || b.scout(&mut c, &s, w, &stage, &hint);
        if exhausted {
            crate::path::with_tick_budget(Duration::ZERO, scout);
        } else {
            scout();
        }
    }
    (b, c)
}

#[test]
fn fresh_shore_prefers_ordinary_survey() {
    let sim = shore();
    let (_, c) = replay(&sim, false, None, false);
    assert_eq!(c.last.s("strategy"), Some("survey_bank"), "{}", c.last);
}

#[test]
fn spent_shore_recovers_with_or_without_the_vanished_shaft() {
    let sim = shore();
    let f = sim.snapshot().feet();
    let mouth = f.offset(-7, 2, -6);
    assert!(!footing(&sim.world, mouth));
    for (exit, exhausted) in [(None, true), (Some(mouth), false), (Some(mouth), true)] {
        let (b, c) = replay(&sim, true, exit, exhausted);
        assert_eq!(
            c.last.s("strategy"),
            Some("leave_bank_pocket"),
            "exit={exit:?}, exhausted={exhausted}, {}",
            c.last
        );
        assert!(c.stair_exit.is_none());
        assert_eq!(c.lake_legs, 76);
        assert!(
            !b.nav.settings.allow_water
                && !b.nav.settings.allow_break
                && !b.nav.settings.allow_place
        );
        assert!((2..=6).contains(&b.nav.moves.len()));
        for m in &b.nav.moves {
            assert!(m.breaks.is_empty() && m.place.is_none());
            assert!(
                return_path::dry_step(&sim.snapshot(), &sim.world, m.from, m.to, m.kind).is_some()
            );
        }
    }
}

#[test]
fn higher_supported_shaft_is_not_retired_on_a_search_timeout() {
    let mut sim = shore();
    let mouth = sim.snapshot().feet().offset(-7, 2, -6);
    sim.world.set(mouth.down(), "minecraft:stone");
    assert!(footing(&sim.world, mouth));
    let (_, c) = replay(&sim, true, Some(mouth), true);
    assert_eq!(c.stair_exit.as_ref().map(|(_, p)| *p), Some(mouth));
    assert_ne!(c.last.s("strategy"), Some("leave_bank_pocket"));
}

// S19, captured between two unnecessary cuts in the cliff. Both starts
// use the observed post-first-cut shape, including the low overhangs.
// Crop to the six-step search plus a shoulder. Coordinates are relative.
#[test]
fn worn_out_bank_search_leaves_a_grassy_cliff_without_a_second_cut() {
    const TYPES: [&str; 9] = [
        "stone",
        "diorite",
        "dirt",
        "grass_block",
        "short_grass",
        "copper_ore",
        "iron_ore",
        "coal_ore",
        "gravel",
    ];
    const CLIFF: [&str; 12] = [
        "00000000000000000000800000000008888880000000088888880000000088888800000000.888880000000...88880077000....88800007000....0000000600.....000000000......00000000.......00000002.......2222222........22222..........2223...........233............",
        "00000000000000000000800000000008888880000000088888880000000088888800000000.8888800000000..888800770000...88800077701....0000001722.....000000122......22222222.......22222222.......2222222........22223..........233............3..............",
        "0000000000000000000000000000000000080000000000888800000000008888800000000008888000000000..888000000001...80000017711....0000022223.....002222223......22222233.......22333333.......3333333........3333...........3.............................",
        "00000000000000000000000000020000000000000222000000000002222000000000022200000000000000000000000001101111.00000111112....000022223......02222333.......223333.4.......33..4................4..........4..........................................",
        "00000000000002200000000002222200000000002222200000000022222000000000222222000000000222200000000001111111100000122222....00022233.......02233.44.......33.............4..........................................................................",
        "000000000002222000000000022222000000000222222000000002222222000000002222220000000002222000000000011111111000001222221111002223.........223......................................................................................................",
        "0000000000002220000000000222220000000000222220000000002222200000000002222200000000002200000000000000010110000022.223111100223..........23.......................................................................................................",
        "0000000000000000000000000022200000000000022200000000000022200000000000000000000000000000000000000000000000000223.33.21110223..........12........................................................................................................",
        "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000222220000002222.....2200223..........223........................................................................................................",
        "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000500022222222000522223.....222222...........22.........................................................................................................",
        "000000000000000000000000000007000000000000000000000000000000000000000000000000002222222000502222222222222.2223......322223...........32.........................................................................................................",
        "0000000000000020000000000000070000000000000000000000000000000000022222220000022222222222222222223333322222233........3223.............3.........................................................................................................",
    ];
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let at = |x: i32, y: i32, z: i32| BlockPos::new(dx * x - dz * z, 76 + y, dz * x + dx * z);
        let mut w = GridWorld::flat();
        w.ground = 70;
        for (y, layer) in CLIFF.iter().enumerate() {
            assert_eq!(layer.len(), 15 * 16);
            for (i, label) in layer.bytes().enumerate() {
                if label != b'.' {
                    let p = at((i % 15) as i32 - 7, y as i32 - 6, (i / 15) as i32 - 7);
                    w.set(p, TYPES[(label - b'0') as usize]);
                }
            }
        }
        for origin in [at(0, -1, 1), at(0, 0, 0)] {
            let mut sim = Sim::new(w.clone(), origin.bottom_center());
            sim.tick = 73872;
            sim.give(0, "diamond_pickaxe", 1);
            sim.give(1, "water_bucket", 1);
            let (mut b, c) = replay(&sim, true, None, true);
            assert_eq!(
                c.last.s("strategy"),
                Some("leave_bank_pocket"),
                "origin={origin:?} {}",
                c.last
            );
            assert!(
                !b.nav.settings.allow_place
                    && !b.nav.settings.allow_break
                    && !b.nav.settings.allow_water
            );
            let dest = b.nav.moves.last().unwrap().to;
            assert!(horizontal_dist_sqr(dest, origin) >= 4);
            assert!(
                b.nav
                    .moves
                    .iter()
                    .all(|m| m.place.is_none() && m.breaks.is_empty())
            );
            for _ in 0..180 {
                let input = b.nav.tick(&sim.snapshot(), &sim.world);
                sim.apply(&input);
                if !b.nav.active() {
                    break;
                }
            }
            assert_eq!(
                sim.snapshot().feet(),
                dest,
                "from {origin:?} {}",
                b.nav.status()
            );
            assert_eq!(sim.world.blocks, w.blocks);
            assert_eq!(sim.health, 20.);
        }
    }
}

// S19, second stalled survey after fleeing under a poplar. This is the
// six-step search envelope plus one shoulder, from two below the player
// to the top of the capture. Leaf colours and litter remain distinct.
// Sim uses a centered start and the shared exhausted-survey history.
#[test]
fn bank_survey_leaves_poplar_litter_after_combat_in_all_four_rotations() {
    const TYPES: [&str; 10] = [
        "coarse_dirt",
        "dirt",
        "grass_block",
        "leaf_litter",
        "orange_poplar_leaves",
        "poplar_log",
        "red_poplar_leaves",
        "shelf_mushroom",
        "short_grass",
        "yellow_poplar_leaves",
    ];
    const POPLAR: [&str; 8] = [
        ".....BBBBBBBBBB.....BBBBBBBBBB.....BBBBBBBBBB.....BBBBBBBBBB......BBBBBBBBB......BBBBBBBBB.......BBBBBBBB........BBBBBBB.........BBBBBB..........BBBBB............BBBC.............BBC............BBBC............BBBD...........",
        "....CBBBBBBBCCC....CBBBBBBBCCC.....CBBBBBBCAA.....CBBBBBBCAA.....CBBBBBBCAA......CCCBBBCAA......CCCCBCCAA.......CCBCCCAA........CCCCCAA.........CCCCCA...........CCCC.............CCC.............CCCD...........CBCC............",
        ".....CBBCCCC..D....DCBCCCCCD.I.....DCCCCBCD........CCCCCC..D......CCCCCCD.........D.CCCI.........DD.CD..........D.F.D...........D.DD.D..........DDD................................................DD.............C..............",
        ".....DCF.DDD........DC.DD.D.........DDDDF..........DDDD.D...........DDDD............DDD..........................HF..............................................................................................................",
        ".......F................................F.........................................................................F..............................................................................................................",
        ".......F......E.........................F...........................................GG............HFGG..........GFFFG..........GGFG............GG................................................................................",
        ".......F................................F............................GG............GGGG..........GGGGG.........GGGFGGG........GGGGG...........GGGG............GG.................................................................",
        ".......F................................F..............G............GGGG..........GGGGGG........GGGGGGGG......GGGGFGGG.......GGGGGGGG........GGGGGG..........GGGG............GG......................J............JFJJ...........",
    ];
    let origin = BlockPos::new(0, 65, 0);
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let mut w = GridWorld::flat();
        w.ground = 59;
        for (layer, row) in POPLAR.iter().enumerate() {
            assert_eq!(row.len(), 15 * 15);
            for (i, label) in row.bytes().enumerate().filter(|(_, v)| *v != b'.') {
                let x = (i % 15) as i32 - 7;
                let z = (i / 15) as i32 - 7;
                let p = origin.offset(dx * x - dz * z, layer as i32 - 2, dx * z + dz * x);
                w.set(p, TYPES[(label - b'A') as usize]);
            }
        }
        assert_eq!(w.block(origin).unwrap().id, "leaf_litter");
        assert_eq!(
            w.block(origin.offset(0, 3, 0)).unwrap().id,
            "red_poplar_leaves"
        );
        let mut sim = Sim::new(w.clone(), origin.bottom_center());
        sim.health = 18.08;
        sim.food = 17;
        sim.tick = 73872;
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "bucket", 1);
        sim.give(3, "cooked_chicken", 2);
        let (mut b, c) = replay_at(&sim, true, None, true, 55);
        assert_eq!(
            c.last.s("strategy"),
            Some("leave_bank_pocket"),
            "{}",
            c.last
        );
        assert_eq!(c.lake_legs, 55);
        assert!(
            !b.nav.settings.allow_place
                && !b.nav.settings.allow_break
                && !b.nav.settings.allow_water
        );
        assert!((2..=6).contains(&b.nav.moves.len()));
        let dest = b.nav.moves.last().unwrap().to;
        assert!(horizontal_dist_sqr(dest, origin) >= 4);
        assert!(
            b.nav
                .moves
                .iter()
                .all(|m| m.place.is_none() && m.breaks.is_empty())
        );
        for _ in 0..180 {
            let input = b.nav.tick(&sim.snapshot(), &sim.world);
            sim.apply(&input);
            if !b.nav.active() {
                break;
            }
        }
        assert_eq!(
            sim.snapshot().feet(),
            dest,
            "rotation {dx}/{dz} {}",
            b.nav.status()
        );
        assert_eq!(sim.world.blocks, w.blocks);
        assert!(sim.health >= 18.08);
    }
}

const LABELS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123";

const PALETTE: &[&str] = &[
    "minecraft:andesite",                                                    // A
    "minecraft:birch_leaves[distance=1,persistent=false,waterlogged=false]", // B
    "minecraft:birch_leaves[distance=2,persistent=false,waterlogged=false]", // C
    "minecraft:birch_leaves[distance=3,persistent=false,waterlogged=false]", // D
    "minecraft:birch_leaves[distance=4,persistent=false,waterlogged=false]", // E
    "minecraft:birch_leaves[distance=5,persistent=false,waterlogged=false]", // F
    "minecraft:birch_log[axis=y]",                                           // G
    "minecraft:coal_ore",                                                    // H
    "minecraft:cobblestone",                                                 // I
    "minecraft:diorite",                                                     // J
    "minecraft:dirt",                                                        // K
    "minecraft:granite",                                                     // L
    "minecraft:grass_block[snowy=false]",                                    // M
    "minecraft:gravel",                                                      // N
    "minecraft:sand",                                                        // O
    "minecraft:seagrass",                                                    // P
    "minecraft:short_grass",                                                 // Q
    "minecraft:stone",                                                       // R
    "minecraft:tall_seagrass[half=lower]",                                   // S
    "minecraft:tall_seagrass[half=upper]",                                   // T
    "minecraft:water[level=0]",                                              // U
    "minecraft:wildflowers[facing=east,flower_amount=1]",                    // V
    "minecraft:wildflowers[facing=east,flower_amount=4]",                    // W
    "minecraft:wildflowers[facing=north,flower_amount=1]",                   // X
    "minecraft:wildflowers[facing=north,flower_amount=2]",                   // Y
    "minecraft:wildflowers[facing=north,flower_amount=3]",                   // Z
    "minecraft:wildflowers[facing=north,flower_amount=4]",                   // 0
    "minecraft:wildflowers[facing=south,flower_amount=1]",                   // 1
    "minecraft:wildflowers[facing=south,flower_amount=4]",                   // 2
    "minecraft:wildflowers[facing=west,flower_amount=4]",                    // 3
];
const LAYERS: [&str; 12] = [
    // y offset -6
    concat!(
        "HRLLLLLRRRRRRRRRRRRRK",
        "NNLLLLLLRRRRRRRRRRRRK",
        "NNNLLLLLLRRRRRRRRRRKK",
        "NNLLLLILLLRRRRRRRRAKK",
        "NNLLLLL..LLLRRRRRKKKK",
        "NNR.LLLLLLLLRRRRKKKKK",
        "NN..LLLLLLLLLRKKKKKKK",
        "NNRRRILLKKKKKKKKKKOKK",
        "NRRRRLLKKKKKKKKOOOOOO",
        "RRRRRRLLKKKKKKOOOOOOO",
        "RRRRRR.LLKKKKKOOOOOOO",
        "RRRRRRRRRKKKKKOOOOUOO",
        "RRRRRRKKKKKKKOOOOOOOO",
        "RRRRRKKKKKKKKKOOOOOOO",
        "RRRRRKKKKKKKKKOOOOOOO",
        "RRRRKKKKKKKKKKOOOOOOO",
        "RRRRKKKKKKKKKKKOOOOOO",
        "LLRRKKKKKKKKKKKKRRRRR",
        "LLLKKKKKKKKKRRRRRRRRR",
        "LLLKKKPKKKKRRRRRRRRRR",
        "LLLKKKUKKKKRRJRRJRRRR",
    ),
    // y offset -5
    concat!(
        "RRRRLLRRRRRRRRRRRRRKK",
        "NNRLLLLRRRRRRRRRKKKKK",
        "NNNLLLLLRRRRRRKKKKKKK",
        "NNRLLLILRRRKKKKKKKKKK",
        "NNNRLL...KKKKKKKKKKKK",
        "NNNRRLLLKKKKKKKKKKKKK",
        "NN..RLLLKKKKKKKKKKKKK",
        "NNRRRILKKKKKKKKKKKOKU",
        "NRRRRRKKKKKKKKKOOOOOU",
        "NRRRRRKKKKKKKKOOOOOUU",
        "RRRRRK.KKKKKKKOOOOUUU",
        "RRRRRKKKKKKKKKOOOOUUU",
        "RRRRKKKKKKKKKOOOOOOOO",
        "RRRRKKKKKKKKKKOOOOOOO",
        "RRRKKKKKKKKKKKOOOOOOO",
        "RRRKKKKKKUUPUKOOOOOOO",
        "RRKKKKKKKKUKKKKOOOOOO",
        "RKKKKKKKKKKKKKKKKKOKK",
        "KKKKKKUKKKKKKKKRKRRRR",
        "KKKKKKUUKKKKRKRRRRRRR",
        "KKKKKKUKKKKKJJJJJRRRR",
    ),
    // y offset -4
    concat!(
        "RRRRRRRRRRKKKKKKKKKKK",
        "RRRRRRRRRKKKKKKKKKKKK",
        "RNRRRRRRRKKKKKKKKKKKK",
        "NNRRRRIRRKKKKKKKKKKKK",
        "NNRRR...KKKKKKKKKKKKK",
        "NNRRRKKKKKKKKKKKKKKKK",
        "NN.RKKKKKKKKKKKKKKKKU",
        "NNRKKIKKKKKKKKKKKKOUU",
        "NRRKKKKKKKKKKKKOOOUUU",
        "RKKKKKKKKKKKKKOOOOUUU",
        "RKKKKK.KKKKKKKOOOUUUU",
        "RKKKKKKKKKKKKKOOOUUUU",
        "KKKKKKKKKKKKKOOOOUUUU",
        "KKKKKKKKKKKKKKOOOOOOO",
        "KKKKKKKKKKPSKKOOOOOOO",
        "KKKKKKKUUUUUUUUOOOOOO",
        "RKKKKKUUUUUPKKKOOOOOO",
        "KKKKKKUUUUUKKKKKKKOKK",
        "KKKKKKUUUKKKKKKKKRKKK",
        "KKKKKKUUUKKKKKRKRRRRR",
        "KKKKKUUUKKKKKRRRRRRRR",
    ),
    // y offset -3
    concat!(
        "RRRRRRRRRKKKKKKKKNNNN",
        "RRRRRRRRKKKKKKKKKNNNN",
        "RRRRRRRKKKKKKKKKNNNNN",
        "RRRRKKIKKKKKKKKKKNNNN",
        "NRKK...KKKKKKKKKKNNNN",
        "NKKKKKKKKKKKKKKKKKNNU",
        "KK.KKKKKKKKKKKKKKKKUU",
        "KKKKKIKKKKKKKKKKKKUUU",
        "KKKKKKKKKKKKKKKOOOUUU",
        "KKKKKKKKKKKKKKOOOUUUU",
        "KKKKKK.KKKKKKKOOUUUUU",
        "KKKKKKKKKKKKKKOOSUUUU",
        "KKKKKKKKKKKKKOOOPUUUU",
        "KKKKKKKKKKKKKKOUUUUUU",
        "KKKKKKKUPUUTUPPPPOOOO",
        "KKKKKKUUUUUUUUUUOOOOO",
        "KKKKKKUUUUUUUKKOOOOOO",
        "KKKOKKUUUUUKKKKKKKOKK",
        "KOOOOUUUUUUKKKKKKKKKK",
        "OOOOOPUUUUKKKKKKRRKRK",
        "OOOOOUUUPKKKKKKRRRRRH",
    ),
    // y offset -2
    concat!(
        "RRRRKKKKKKKKKKKKKNNNN",
        "RRRRKKKKKKKKKKKKKNNNN",
        "RRRKKKKKKKKKKKKKNNNNN",
        "RRKRKKIKKKKKKKKKKNNNN",
        "KKK...KKKKKKKKKKKNNNU",
        "KKKKKKKKKKKKKKKKKKNUU",
        "KK.KKKKKKKKKKKKKKKUUU",
        "KKKKKIKKKKKKKKKKKUUUU",
        "KKKKKKKKKKKKKKKOUUUUU",
        "KKKKKKKKKKKKKKOOUUUUU",
        "KKKKKK.KKKKKKKOUUUUUU",
        "KKKKKKKKKKKKKKOUTUUUU",
        "KKKKKKKKKKKKKUUUUUUUU",
        "KKKKKKKUUUUUUUPUUUUUU",
        "KKKKKKUUUUUUUUUUUUUPU",
        "KKKKKUUUUUUUUUUUUUOOO",
        "KKKKKUUUUUUUUUKOOOOOO",
        "KKKOKUUUUUUUKKKKKKOKK",
        "KOOOUUUUUUUKKKKKKKKKK",
        "OOOOUUUUUUUKKKKKKKKKK",
        "OOOOUUUUUUKKKKKKKKRRH",
    ),
    // y offset -1
    concat!(
        "KKKKKKKKKKKKKKKKKNNNN",
        "KKKKKKKKKKKKKKKKKNNNN",
        "KKKKKKKKKKKKKKKKNNNNU",
        "KKKKKKIKKKKKKKKKKNNNU",
        "KKK..KKKKKKKKKKKKNNUU",
        "KKKKKKKKKKKKKKKKMMUUU",
        "KK.KKKKKKKKKKKMMMUUUU",
        "KKKKKIKKMMMMMMMMUUUUU",
        "KKKKKKMMMMMMMMMUUUUUU",
        "KKKKKKMMMMMMMMMUUUUUU",
        "KKKKKM.MM.MMMUUUUUUUU",
        "KKKKKMMMMMMMUUUUUUUUU",
        "KKKKMMUUUUUPUUUUUUUUU",
        "KKKKMUUUUUUUUUUUUUUUU",
        "KKKMMUUUUUUUUUUUUUUUU",
        "KKKMUUUUUUUUUUUUUUUUU",
        "KKMMUUUUUUUUUUPUMMMMM",
        "KMMOUUUUUUUUUPMMKKKKK",
        "MOOUUUUUUUUUMMKKKKKKK",
        "OOOUUUUUUUUMKKKKKKKKK",
        "OOOUUUUUUUUMKKKKKKKKK",
    ),
    // y offset 0
    concat!(
        "KKKKKKKKKKKKKKKKKNNN.",
        "KKKKKKKKKKKKKKKKMNNN.",
        "KKKKKKKKKKKKKKMMNNN..",
        "KKKKKM.KKKKMMMMMMNN..",
        "KKK.KKKMMMMMMMMMM....",
        "KKKKKMMMMMMMMMMM.....",
        "KK.KMMMMMMMMMM.......",
        "KKKMMIMM.............",
        "KKKMMM...1...........",
        "MMMMMM...............",
        "MMMMM................",
        "KMMMMW...............",
        "MMMM.................",
        "MMMM.................",
        "MKM..................",
        "MMMQ.................",
        "MM...................",
        "M...............MMMMM",
        "..............MMMKKKK",
        "...........QMMKKKKKKK",
        "............MKKKKKKKK",
    ),
    // y offset 1
    concat!(
        "KKKKKKKKKMMMMKMMMNN..",
        "KKKKKKKKMMMMMMMM.....",
        "KKKKKKKMMMMMMM.......",
        "KKKKM..MMMM..........",
        "MMM.MMM..............",
        "MMMMM................",
        "MM.M.................",
        "MMM...0..............",
        "MMMXV................",
        ".0..2................",
        "...Z.................",
        "GQ...................",
        "..0Y.................",
        "3....................",
        ".G...................",
        "..Q..................",
        ".....................",
        ".....................",
        ".................MMMM",
        "..............MMKKKKK",
        ".............MKKKKKKK",
    ),
    // y offset 2
    concat!(
        "MMMMMMMMM....GQ......",
        "MMMMMMMM.............",
        "MMMMMMM..............",
        "MMMM.................",
        ".X...................",
        "..V2.................",
        ".W...................",
        "..Q..................",
        "X3...................",
        ".....................",
        ".....................",
        "G....................",
        ".....................",
        ".....................",
        ".G...................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        "................MMMMM",
        "..............MMMMKKK",
    ),
    // y offset 3
    concat!(
        ".............G.......",
        ".....................",
        "..1..................",
        ".Q...................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        "G....................",
        ".....................",
        ".....................",
        ".G...................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
        "....................Q",
        "..................MMM",
    ),
    // y offset 4
    concat!(
        "...........CBGBC.....",
        "...........DCBCD.....",
        "...........EDCDE.....",
        ".....................",
        "E....................",
        "D....................",
        "C....................",
        "D....................",
        "E....................",
        ".....................",
        ".....................",
        "G....................",
        "BCDE.................",
        "CBCD.................",
        "BGBC.................",
        "CBCD.................",
        "DCD..................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
    ),
    // y offset 5
    concat!(
        "...........CBGBC.....",
        "...........DCBCD.....",
        "...........EDCDE.....",
        ".....................",
        "EEDEF................",
        "DDCDE................",
        "CC.CD................",
        "DDCDE................",
        "DEDEF................",
        "CD...................",
        "BCD..................",
        "GBC..................",
        "BCDE.................",
        "CBCD.................",
        "BGBC.................",
        "CBCD.................",
        "DCDE.................",
        ".....................",
        ".....................",
        ".....................",
        ".....................",
    ),
];
