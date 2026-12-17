use super::*;

// One seated blast is enough for the boss to take off before another use.
fn takeoff() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, mut w, stage) = fixture();
    let mut c = place(&mut s, &mut w, &stage);
    s.dragon_phase = Some(6);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    let site = c.site.unwrap();
    w.set(site.foot, "air");
    w.set(site.head, "air");
    for e in &mut s.entities {
        e.health = Some(149.63284);
    }
    s.tick += 2;
    c.observe(&s, &w);
    s.dragon_phase = Some(4);
    s.tick += 7;
    c.observe(&s, &w);
    assert!(c.done && c.confirmed == 1 && c.first == 1);
    assert_eq!(c.status, Some("window_closed"));
    s.selected = 1;
    s.crosshair = Some(Crosshair::Block {
        pos: site.foot.down(),
        face: interact::UP,
    });
    (c, s, w, stage)
}

#[test]
fn later_ground_attack_keeps_the_original_first_cycle_result() {
    let (mut c, mut s, mut w, stage) = takeoff();
    let first = c.report();
    s.tick += 15;
    s.dragon_phase = Some(0);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(!c.staging(&s));
    s.tick += 200;
    s.dragon_phase = Some(3);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(c.staging(&s));
    assert!(c.approach(&s, &w).is_some());
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    let site = c.site.unwrap();
    w.set(site.foot, "red_bed[facing=east,part=foot,occupied=false]");
    w.set(site.head, "red_bed[facing=east,part=head,occupied=false]");
    s.inventory[1] = None;
    s.crosshair = Some(Crosshair::Block {
        pos: site.foot,
        face: [-1, 0, 0],
    });
    s.tick += 1;
    c.observe(&s, &w);
    s.tick += 3;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    w.set(site.foot, "air");
    w.set(site.head, "air");
    s.tick += 1;
    for e in &mut s.entities {
        e.health = Some(110.);
    }
    c.observe(&s, &w);
    let result = c.report();
    let later = result.get("laterPerch").unwrap();
    assert_eq!(later.i("priorUses"), Some(1));
    assert_eq!(later.i("confirmed"), Some(1));
    assert_eq!(result, first.with("laterPerch", later.clone()));
}

#[test]
fn later_beds_require_an_independent_landing_and_a_safe_covered_route() {
    for veto in [
        "no_orbit",
        "crystal",
        "new_boss",
        "no_cover",
        "bad_receipt",
        "permissions",
        "injured",
        "budget",
        "cloud",
    ] {
        let (mut c, mut s, mut w, mut stage) = takeoff();
        s.tick += 40;
        if veto != "no_orbit" {
            s.dragon_phase = Some(1);
            c.observe(&s, &w);
        }
        s.tick += 50;
        s.dragon_phase = Some(2);
        match veto {
            "crystal" | "cloud" => s.entities.push(EntityInfo {
                id: 500,
                kind: if veto == "cloud" {
                    "minecraft:area_effect_cloud".into()
                } else {
                    "minecraft:end_crystal".into()
                },
                alive: true,
                pos: s.pos,
                ..Default::default()
            }),
            "new_boss" => {
                for e in &mut s.entities {
                    e.id += 10;
                }
            }
            "no_cover" => w.set(BlockPos::new(0, 64, 0), "air"),
            "bad_receipt" => c.confirmed = 0,
            "permissions" => stage.set("endBeds", false),
            "injured" => s.health = 12.,
            "budget" => c.repeat.spent = 7,
            _ => {}
        }
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none(), "{veto}");
        assert!(c.done && !c.staging(&s), "{veto}");
        assert!(c.report().get("laterPerch").is_none(), "{veto}");
    }
}

#[test]
fn long_descent_timeout_keeps_the_failure_and_requires_a_new_verified_orbit() {
    for veto in [
        "none",
        "flight_gap",
        "unverified",
        "no_orbit",
        "other_failure",
        "cage",
    ] {
        let (mut s, mut w, stage) = fixture();
        s.tick = 3900;
        let mut c = place(&mut s, &mut w, &stage);
        // The first bed went down near the end of a prolonged approach.
        let start = s.tick - 350;
        c.descent = Some(start);
        s.dragon_phase = Some(6);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let site = c.site.unwrap();
        w.set(site.head, "air");
        w.set(site.foot, "air");
        for e in &mut s.entities {
            e.health = Some(170.1);
        }
        s.tick += 2;
        c.observe(&s, &w);
        assert_eq!(c.confirmed, 1);
        s.dragon_phase = Some(5);
        s.tick = start + 641;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("budget"));
        assert_eq!(c.failures, 1);
        let scored = c.report();
        match veto {
            "flight_gap" => c.first_perch = None,
            "unverified" => c.placed += 1,
            "other_failure" => c.status = Some("lost_bed_receipt"),
            "cage" => s.entities.push(EntityInfo {
                id: 222,
                kind: "minecraft:end_crystal".into(),
                alive: true,
                ..Default::default()
            }),
            _ => {}
        }
        s.tick += 50;
        s.dragon_phase = Some(4);
        c.observe(&s, &w);
        assert!(!c.staging(&s));
        if veto != "no_orbit" {
            s.tick += 10;
            s.dragon_phase = Some(0);
            c.observe(&s, &w);
            assert!(c.tick(&s, &w, &stage).is_none());
        }
        s.tick += 180;
        s.dragon_phase = Some(2);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.approach(&s, &w).is_some(), veto == "none", "{veto}");
        let report = c.report();
        if veto == "none" {
            assert_eq!(
                report,
                scored.with("laterPerch", report.get("laterPerch").unwrap().clone())
            );
            assert_eq!(report.i("failures"), Some(1));
        } else {
            assert!(report.get("laterPerch").is_none());
        }
    }
}

#[test]
fn cloud_after_placement_needs_a_fresh_clear_site_and_a_new_orbit() {
    let (mut s, mut w, stage) = fixture();
    let mut c = place(&mut s, &mut w, &stage);
    s.dragon_phase = Some(5);
    c.observe(&s, &w);
    s.entities.push(EntityInfo {
        id: 509,
        kind: "minecraft:area_effect_cloud".into(),
        alive: true,
        pos: s.pos,
        ..Default::default()
    });
    assert!(c.tick(&s, &w, &stage).is_none());
    s.tick += 401;
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert_eq!(c.status, Some("budget"));
    let missed = c.report();
    let site = c.site.unwrap();
    s.entities.pop();
    s.dragon_phase = Some(3);
    s.tick += 40;
    assert!(!c.try_repeat(&s, &w));
    s.dragon_phase = Some(0);
    c.observe(&s, &w);
    s.tick += 40;
    s.dragon_phase = Some(3);
    assert!(!c.try_repeat(&s, &w));
    // Only the dragon clearing the old bed exposes this fixture's single site.
    w.set(site.foot, "air");
    w.set(site.head, "air");
    s.tick += 15;
    assert!(c.try_repeat(&s, &w));
    let result = c.report();
    let later = result.get("laterPerch").unwrap();
    assert_eq!(later.i("priorUses"), Some(0));
    assert_eq!(later.i("priorUnfired"), Some(1));
    assert_eq!(result, missed.with("laterPerch", later.clone()));
    assert!(c.placing.is_none() && c.uses == 0 && c.confirmed == 0);
}

// The first explosion can leave a flame four blocks above a perfectly
// usable ground stance. The other flames constrain the usable orientation.
fn scorched_podium() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut c, mut s, mut w, stage) = takeoff();
    for (i, suffix) in ["boots", "leggings", "chestplate", "helmet"]
        .iter()
        .enumerate()
    {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{suffix}"), 1));
    }
    for slot in 2..=5 {
        s.inventory[slot] = Some(Item::new("red_bed", 1));
    }
    w.set(BlockPos::new(0, 63, 0), "bedrock");
    w.set(BlockPos::new(-2, 64, 2), "bedrock");
    for (x, y, z) in [
        (-2, 65, -2),
        (-1, 64, 2),
        (-1, 65, -3),
        (-1, 65, 3),
        (0, 64, -1),
        (0, 64, 1),
        (0, 65, -3),
        (0, 68, 0),
        (1, 64, 2),
        (1, 65, -3),
        (1, 65, 3),
    ] {
        w.set(BlockPos::new(x, y, z), "fire");
    }
    s.tick += 15;
    s.dragon_phase = Some(0);
    c.observe(&s, &w);
    s.tick += 200;
    s.dragon_phase = Some(3);
    c.observe(&s, &w);
    (c, s, w, stage)
}

#[test]
fn proven_blast_allows_a_covered_ground_retry_under_a_burning_cap_only() {
    let (mut c, s, mut w, stage) = scorched_podium();
    assert!(Cycle::default().approach_plan(&s, &w).is_none());
    let first = c.report();
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(c.staging(&s));
    assert!(c.approach(&s, &w).is_some());
    let site = c.site.unwrap();
    assert!(site.corner() && !c.lift_requested);
    assert_eq!(site.stand, BlockPos::new(1, 64, 0));
    assert_eq!(site.foot, BlockPos::new(-2, 65, 2));
    let report = c.report();
    let later = report.get("laterPerch").unwrap();
    assert_eq!(later.i("priorUses"), Some(1));
    assert_eq!(report, first.with("laterPerch", later.clone()));

    // Spread after the approach was accepted invalidates the bed site.
    w.set(site.head, "fire");
    assert!(c.approach_plan(&s, &w).is_none());
}

#[test]
fn cap_exception_never_excuses_an_obstruction_or_fire_in_the_work_area() {
    for (x, y, z, id) in [
        (0, 68, 0, "obsidian"),
        (0, 68, 0, "lava"),
        (0, 67, 0, "air"),
        (1, 64, 0, "fire"),
        (1, 65, 0, "fire"),
        (1, 64, 1, "fire"),
        (-2, 65, 2, "fire"),
        (-3, 65, 2, "fire"),
    ] {
        let (mut c, s, mut w, _) = scorched_podium();
        let first = c.report();
        w.set(BlockPos::new(x, y, z), id);
        assert!(!c.try_repeat(&s, &w), "{x},{y},{z} {id}");
        assert_eq!(c.report(), first);
    }
}

#[test]
fn slow_turn_at_range_edge_vetoes_a_stranded_replacement_not_a_closing_jaw() {
    let (mut s, _, _) = fixture();
    let site = Site {
        stand: BlockPos::new(0, 62, -1),
        foot: BlockPos::new(2, 63, 2),
        head: BlockPos::new(2, 63, 3),
        facing: "south",
    };
    s.dragon_phase = Some(6);
    for speed in [0.05, -0.05, 0.] {
        let mut c = Cycle {
            staging_since: Some(20),
            uses: 1,
            confirmed: 1,
            boss: Some(100),
            lab: true,
            ..Default::default()
        };
        for age in [-3., 0.] {
            s.tick = (100. + age) as u64;
            let angle = 3_f64.atan2(2.) + 0.65 + age * speed;
            for (i, radius) in [6.5, 5.5].into_iter().enumerate() {
                s.entities[i].pos = Vec3::new(
                    0.5 + radius * angle.cos(),
                    65.20,
                    0.5 + radius * angle.sin(),
                );
            }
            c.observe(&s, &podium());
        }
        assert!(opportunity(&s, site, true) && opportunity(&s, site, false));
        assert_eq!(c.scan_misses(&s, site), speed > 0.);
    }
}

#[test]
fn cloud_on_second_receipted_bed_does_not_erase_a_verified_hit_or_free_the_old_bed() {
    for case in [
        "ok",
        "no_cloud",
        "early_cloud",
        "mixed_boss",
        "unverified",
        "stale",
        "no_orbit",
        "old_site",
    ] {
        let (mut s, mut w, stage) = fixture();
        s.inventory[2] = Some(Item::new("red_bed", 1));
        let mut c = place(&mut s, &mut w, &stage);
        // A different transient hazard delayed the first use.
        c.bed_hazard = Some(("hostile_enderman", s.tick - 1));
        s.dragon_phase = Some(6);
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        let site = c.site.unwrap();
        for e in &mut s.entities {
            e.health = Some(150.75);
        }
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.tick += 2;
        c.observe(&s, &w);
        assert_eq!(c.confirmed, 1);
        s.tick += 12;
        s.selected = 1;
        s.crosshair = Some(Crosshair::Block {
            pos: site.foot.down(),
            face: interact::UP,
        });
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        s.inventory[1] = None;
        w.set(site.foot, "red_bed[facing=east,part=foot,occupied=false]");
        w.set(site.head, "red_bed[facing=east,part=head,occupied=false]");
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!(c.placed, 2);
        s.dragon_phase = Some(5);
        s.tick += 30;
        c.observe(&s, &w);
        s.entities.push(EntityInfo {
            id: 509,
            kind: "minecraft:area_effect_cloud".into(),
            alive: true,
            pos: s.pos,
            ..Default::default()
        });
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.bed_cloud, Some(s.tick));
        assert_eq!(c.report().s("firstBedHazard"), Some("hostile_enderman"));
        s.entities.pop();
        s.tick += 650;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("budget"));
        match case {
            "no_cloud" => c.bed_cloud = None,
            "early_cloud" => c.bed_cloud = Some(c.use_tick),
            "mixed_boss" => c.boss = Some(987),
            "unverified" => c.confirmed = 0,
            "stale" => c.first_perch = None,
            _ => {}
        }
        let first = c.report();
        if case != "no_orbit" {
            s.dragon_phase = Some(0);
            s.tick += 30;
            c.observe(&s, &w);
        }
        if case != "old_site" {
            w.set(site.foot, "air");
            w.set(site.head, "air");
        }
        s.dragon_phase = Some(3);
        s.tick += 120;
        assert_eq!(c.try_repeat(&s, &w), case == "ok", "{case}");
        let report = c.report();
        if case == "ok" {
            let later = report.get("laterPerch").unwrap();
            assert_eq!(later.i("priorUses"), Some(1));
            assert_eq!(later.i("priorUnfired"), Some(1));
            assert_eq!(report, first.with("laterPerch", later.clone()));
            assert!(c.placing.is_none());
        } else {
            assert_eq!(report, first);
        }
    }
}
