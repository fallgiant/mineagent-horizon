use super::*;

fn late() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, mut w, stage) = fixture();
    s.dragon_phase = Some(0);
    s.pos = Vec3::new(14.5, 64., 0.5);
    s.tick = 2600;
    w.set(s.feet().down(), "end_stone");
    for i in 2..5 {
        s.inventory[i] = Some(Item::new("white_bed", 1));
    }
    s.inventory[5] = Some(Item::new("bow", 1));
    s.inventory[6] = Some(Item::new("arrow", 24));
    s.inventory[7] = Some(Item::new("cooked_beef", 4));
    s.entities[0].pos = Vec3::new(-36., 87., 1.);
    s.entities[1].pos = Vec3::new(-35., 87., 1.);
    let p = BlockPos::new(42, 92, 0);
    w.set(p.down(), "bedrock");
    s.entities.push(EntityInfo {
        id: 222,
        uuid: "crystal".into(),
        kind: "minecraft:end_crystal".into(),
        pos: p.bottom_center(),
        alive: true,
        width: 2.,
        height: 2.,
        ..Default::default()
    });
    let c = Cycle {
        staging_since: Some(50),
        arrived: Some(100),
        ..Default::default()
    };
    (c, s, w, stage)
}

fn draw(c: &mut Cycle, s: &mut Snapshot, w: &GridWorld, stage: &Json) {
    let equip = c.tick(s, w, stage).unwrap();
    assert_eq!(equip.select, Some(5));
    s.selected = 5;
    s.tick += 1;
    let aim = c.tick(s, w, stage).unwrap();
    assert!(!aim.use_hold);
    s.yaw = aim.yaw.unwrap();
    s.pitch = aim.pitch.unwrap();
    s.tick += 1;
    assert!(c.tick(s, w, stage).unwrap().use_hold);
    s.using_item = true;
}

#[test]
fn both_policies_wait_for_extension_and_release_only_a_full_draw() {
    for stage in [
        late().3,
        Json::obj().with("goal", "credits").with("freshWorld", true),
    ] {
        let (mut c, mut s, w, _) = late();
        s.tick = 2500;
        assert!(c.tick(&s, &w, &stage).is_none());
        s.tick += 1;
        draw(&mut c, &mut s, &w, &stage);
        for _ in 1..22 {
            s.tick += 1;
            assert!(c.tick(&s, &w, &stage).unwrap().use_hold);
        }
        s.tick += 1;
        let release = c.tick(&s, &w, &stage).unwrap();
        assert!(!release.use_hold && release.select.is_none());
        assert_eq!(c.hybrid.report().i("releaseRequests"), Some(1));
        assert!(!c.done);
        s.using_item = false;
        s.tick = 4901;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("landing_timeout"));
    }
}

#[test]
fn funded_raised_route_preserves_towers_only_until_the_existing_deadline() {
    for lab in [true, false] {
        let (mut c, mut s, w, supplied) = late();
        let stage = if lab {
            supplied.with("suppliedElevatedCycle", true)
        } else {
            s.fleet_lab = false;
            Json::obj().with("goal", "credits").with("freshWorld", true)
        };
        s.inventory[8] = Some(Item::new("cobblestone", 2));
        for tick in [2501, 3650, 4859, 4900] {
            s.tick = tick;
            assert!(c.tick(&s, &w, &stage).is_none());
            assert!(c.extended && !c.done && !c.hybrid.drawing());
        }
        s.tick = 4901;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("landing_timeout"));
        assert_eq!(c.hybrid.report().i("attempts"), Some(0));
    }
}

#[test]
fn unsafe_unfunded_or_unknown_waits_do_not_start() {
    for case in [
        "cage", "missing", "cloud", "unknown", "low", "bow", "food", "hurt", "invalid", "moving",
        "done",
    ] {
        let (mut c, mut s, mut w, stage) = late();
        match case {
            "cage" => w.set(BlockPos::new(40, 91, 2), "iron_bars"),
            "missing" => w.set(BlockPos::new(42, 91, 0), "air"),
            "cloud" => s.entities.push(EntityInfo {
                alive: true,
                kind: "area_effect_cloud".into(),
                pos: s.pos,
                ..Default::default()
            }),
            "unknown" => s.dragon_phase = None,
            "low" => s.inventory[6] = Some(Item::new("arrow", 14)),
            "bow" => s.inventory[5] = None,
            "food" => s.inventory[7] = None,
            "hurt" => s.hurt_time = 4,
            "invalid" => s.entities[1].vel.x = f64::NAN,
            "moving" => s.vel.x = 1.,
            "done" => c.done = true,
            _ => unreachable!(),
        }
        assert!(c.tick(&s, &w, &stage).is_none(), "{case}");
        assert!(!c.hybrid.drawing());
    }
}

#[test]
fn imminent_approach_hazard_or_lost_lane_switches_off_bow_before_release() {
    for case in [
        "landing",
        "strafing",
        "lost",
        "fireball",
        "cloud",
        "moved",
        "slip",
        "timeout",
        "terminal",
        "bars",
        "untracked",
    ] {
        let (mut c, mut s, mut w, stage) = late();
        draw(&mut c, &mut s, &w, &stage);
        s.tick += 1;
        match case {
            "landing" => s.dragon_phase = Some(2),
            "strafing" => s.dragon_phase = Some(1),
            "lost" => s.dragon_phase = None,
            "fireball" => s.entities.push(EntityInfo {
                alive: true,
                kind: "dragon_fireball".into(),
                pos: s.pos.add(Vec3::new(40., 0., 0.)),
                ..Default::default()
            }),
            "cloud" => s.entities.push(EntityInfo {
                alive: true,
                kind: "area_effect_cloud".into(),
                pos: s.pos.add(Vec3::new(12., 0., 0.)),
                vel: Vec3::new(-0.4, 0., 0.),
                ..Default::default()
            }),
            "moved" => s.entities[2].pos.x += 1.,
            "slip" => s.tick += 1,
            "timeout" => s.tick = 4901,
            "terminal" => c.done = true,
            "bars" => w.set(BlockPos::new(40, 91, 2), "iron_bars"),
            "untracked" => s.entities[2].alive = false,
            _ => unreachable!(),
        }
        let cancel = c.tick(&s, &w, &stage).unwrap();
        assert!(
            cancel.select.is_some_and(|slot| slot != 5) && !cancel.use_hold,
            "{case}"
        );
        assert_eq!(c.hybrid.report().i("releaseRequests"), Some(0));
        assert!(!c.hybrid.drawing());
    }
}

#[test]
fn attempts_are_distinct_and_capped_even_on_repeated_interruptions() {
    let (mut c, mut s, mut w, stage) = late();
    for attempt in 0..3 {
        s.entities[2].id = 222 + attempt;
        draw(&mut c, &mut s, &w, &stage);
        s.tick += 1;
        w.set(BlockPos::new(40, 91, 2), "iron_bars");
        assert!(c.tick(&s, &w, &stage).unwrap().select.is_some());
        w.set(BlockPos::new(40, 91, 2), "air");
        s.tick += 101;
        s.selected = 0;
        s.using_item = false;
        s.pitch = 0.;
        s.yaw = -90.;
        assert!(c.tick(&s, &w, &stage).is_none());
        s.tick += 21;
    }
    s.entities[2].id = 300;
    assert!(c.tick(&s, &w, &stage).is_none());
    assert_eq!(c.hybrid.report().i("attempts"), Some(3));
    assert_eq!(c.hybrid.report().i("releaseRequests"), Some(0));
}

#[test]
fn late_first_approach_requires_a_live_route_and_never_delays_fallback() {
    for fresh in [false, true] {
        let (mut c, mut s, mut w, mut stage) = late();
        if fresh {
            s.fleet_lab = false;
            stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        }
        // Cold iron trial timing. First landing approach was not observed
        // until after the ordinary crystal strategy had already taken over.
        c.arrived = Some(1094);
        s.tick = 5899;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.late_watch.is_some() && !c.staging(&s) && !c.done);
        assert!(!c.hybrid.drawing() && c.approach(&s, &w).is_none());

        s.tick = 6880;
        s.dragon_phase = Some(2);
        s.pos = Vec3::new(-16.5, 62., -35.5);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.approach(&s, &w).is_none() && !c.staging(&s));
        s.pos = Vec3::new(9.5, 64., 0.5);
        w.set(BlockPos::new(3, 64, 0), "end_stone");
        assert!(c.approach(&s, &w).is_none() && !c.staging(&s));
        w.set(BlockPos::new(3, 64, 0), "bedrock");
        s.tick = 6960;
        assert!(c.approach(&s, &w).is_none(), "no stale authorization");
        s.using_item = true;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.approach(&s, &w).is_none(), "leave an existing draw alone");
        s.tick += 1;
        s.using_item = false;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(!c.staging(&s));
        let (tool, args) = c.approach(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert!(c.late_started && c.late_watch.is_none() && c.staging(&s));
        assert_eq!(c.start, Some(s.tick));
        assert_eq!((c.uses, c.placed, c.walks), (0, 0, 1));
    }
}

#[test]
fn passive_watch_cannot_reopen_an_attempt_or_claim_a_later_perch() {
    for veto in [
        "expired",
        "descent",
        "perch",
        "other_boss",
        "lost_permission",
        "attempt",
        "untracked",
        "unfunded",
    ] {
        let (mut c, mut s, w, mut stage) = late();
        s.tick = 4901;
        match veto {
            "attempt" => c.walks = 1,
            "untracked" => s.dragon_phase = None,
            "unfunded" => s.inventory[7] = None,
            _ => {}
        }
        assert!(c.tick(&s, &w, &stage).is_none());
        s.tick += 1;
        match veto {
            "expired" => s.tick = 7301,
            "descent" => s.dragon_phase = Some(3),
            "perch" => s.dragon_phase = Some(6),
            "other_boss" => {
                s.entities[0].id += 100;
                s.entities[1].id += 100;
            }
            "lost_permission" => stage = stage.with("allowPlace", false),
            _ => {}
        }
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.done && c.late_watch.is_none(), "{veto}");
        s.dragon_phase = Some(2);
        s.tick += 1;
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.approach(&s, &w).is_none() && !c.staging(&s));
    }
}

#[test]
fn late_iron_opportunity_still_requires_pillar_cover() {
    let (mut c, mut s, _, stage) = late();
    let w = podium();
    for (i, part) in ["boots", "leggings", "chestplate", "helmet"]
        .iter()
        .enumerate()
    {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{part}"), 1));
    }
    s.pos = Vec3::new(1.5, 62., 0.5);
    s.tick = 4901;
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(c.late_watch.is_some() && !c.staging(&s));
    s.tick += 980;
    s.dragon_phase = Some(2);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(c.approach(&s, &w).is_some());
    assert!(c.site.unwrap().corner() && c.late_started);
}

fn stocked_release(c: &mut Cycle, s: &mut Snapshot, w: &GridWorld, stage: &Json) {
    draw(c, s, w, stage);
    for _ in 1..22 {
        s.tick += 1;
        assert!(c.tick(s, w, stage).unwrap().use_hold);
    }
    s.tick += 1;
    assert!(!c.tick(s, w, stage).unwrap().use_hold);
    s.inventory[6].as_mut().unwrap().count -= 1;
    s.selected = 0;
    s.using_item = false;
    s.dragon_phase = Some(1);
    s.tick += 15;
}

#[test]
fn early_ground_tower_losses_earn_distinct_draws_not_more_waiting_time() {
    let (mut c, mut s, mut w, stage) = late();
    s.inventory[6] = Some(Item::new("arrow", 192));
    for n in 0..6 {
        s.entities[2].id = 222 + n;
        s.entities[2].uuid = format!("crystal-{n}");
        stocked_release(&mut c, &mut s, &w, &stage);
        let mut crystal = s.entities.pop().unwrap();
        for _ in 0..3 {
            c.observe(&s, &w);
            s.tick += 1;
        }
        assert_eq!(
            c.hybrid.report().i("observedLosses"),
            Some((n as i64 + 1).min(3))
        );
        // Put the next crystal on a different block, still with a checked lane.
        crystal.pos.z += 1.;
        w.set(crystal.pos.block().down(), "bedrock");
        s.entities.push(crystal);
        s.tick += 201;
        s.dragon_phase = Some(0);
    }
    s.entities[2].id += 1;
    assert!(c.tick(&s, &w, &stage).is_none());
    assert_eq!(c.hybrid.report().i("attempts"), Some(6));
    s.tick = 4901;
    assert!(c.tick(&s, &w, &stage).is_none() && !c.staging(&s));
}

#[test]
fn missing_crystal_alone_does_not_expand_the_draw_budget() {
    for veto in [
        "low",
        "ammo",
        "retained",
        "replaced",
        "far",
        "cap",
        "boss",
        "stale",
        "no_strafe",
        "gap",
        "landing",
    ] {
        let (mut c, mut s, mut w, stage) = late();
        if veto != "low" {
            s.inventory[6] = Some(Item::new("arrow", 192));
        }
        stocked_release(&mut c, &mut s, &w, &stage);
        let mut target = s.entities.pop().unwrap();
        match veto {
            "ammo" => s.inventory[6].as_mut().unwrap().count += 1,
            "retained" => s.entities.push(target),
            "replaced" => {
                target.id += 1;
                s.entities.push(target);
            }
            "far" => s.pos.x = -14.,
            "cap" => w.set(target.pos.block().down(), "air"),
            "boss" => {
                s.entities[0].id += 10;
                s.entities[1].id += 10;
            }
            "stale" => s.tick += 51,
            "no_strafe" => s.dragon_phase = Some(0),
            "landing" => s.dragon_phase = Some(2),
            _ => {}
        }
        c.observe(&s, &w);
        s.tick += if veto == "gap" { 2 } else { 1 };
        c.observe(&s, &w);
        assert_eq!(c.hybrid.report().i("observedLosses"), Some(0), "{veto}");
    }
}

#[test]
fn short_kit_can_use_a_late_first_approach_without_holding_the_arena() {
    for veto in ["none", "late", "meal", "bed", "injured"] {
        let (mut c, mut s, w, _) = late();
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        s.fleet_lab = false;
        s.inventory[2..5].fill(None);
        s.inventory[6] = Some(Item::new("arrow", 10));
        s.inventory[7] = Some(Item::new("cooked_beef", 1));
        match veto {
            "meal" => s.inventory[7] = None,
            "bed" => s.inventory[1] = None,
            "injured" => s.health = 15.,
            _ => {}
        }
        s.tick = 2501;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(!c.extended && !c.staging(&s) && !c.hybrid.drawing());
        assert_eq!(c.late_watch.is_some(), matches!(veto, "none" | "late"));
        s.tick = if veto == "late" { 4901 } else { 3400 };
        s.dragon_phase = Some(2);
        s.pos = Vec3::new(9.5, 64., 0.5);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.approach(&s, &w).is_some(), veto == "none", "{veto}");
        assert_eq!(c.late_started, veto == "none");
    }
}
