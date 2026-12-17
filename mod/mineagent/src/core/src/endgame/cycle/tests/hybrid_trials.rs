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
