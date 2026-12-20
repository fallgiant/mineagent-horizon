use super::*;

fn north() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, _, stage) = fixture();
    let site = Site {
        stand: BlockPos::new(0, 62, 1),
        foot: BlockPos::new(2, 63, -2),
        head: BlockPos::new(2, 63, -3),
        facing: "north",
    };
    for (i, part) in ["boots", "leggings", "chestplate", "helmet"]
        .iter()
        .enumerate()
    {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{part}"), 1));
    }
    s.pos = Vec3::new(0.305, 62., 1.829);
    s.tick = 3372;
    s.health = 15.;
    s.entities[0].pos = site.head.center().add(Vec3::new(0., 2., 0.));
    s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
    let mut w = podium();
    w.set(BlockPos::new(0, 62, 2), "fire");
    let c = Cycle {
        site: Some(site),
        spent: Some(site),
        uses: 4,
        confirmed: 4,
        use_tick: 3344,
        boss: Some(100),
        lab: true,
        shifts: 1,
        ..Default::default()
    };
    (c, s, w, stage)
}

#[test]
fn fourth_blast_with_rear_fire_moves_inward_before_another_bed() {
    let (mut c, mut s, mut w, stage) = north();
    let site = c.site.unwrap();
    assert!(!site.clear_shift(&w, s.pos, site.mirror_target()));
    let prime = c.tick(&s, &w, &stage).unwrap();
    assert!(prime.sneak && !prime.moving() && !prime.use_click);
    s.sneaking = true;
    s.tick += 1;
    let pulse = c.tick(&s, &w, &stage).unwrap();
    assert!(pulse.sneak && pulse.forward > 0. && !pulse.use_click);
    assert!(crate::geom::view_vector(pulse.yaw.unwrap(), 0.).dot(site.outward()) > 0.8);
    s.sneaking = false;
    s.tick += 6;
    s.pos = site.inset_target();
    assert!(site.clear_shift(&w, s.pos, s.pos));
    let align = c.tick(&s, &w, &stage).unwrap();
    assert!(!align.use_click);
    pick(&mut s, &w, align);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    s.inventory[0] = None;
    w.set(site.foot, "red_bed[facing=north,part=foot]");
    w.set(site.head, "red_bed[facing=north,part=head]");
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    s.tick += 3;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.uses, c.confirmed), (5, 4));
}

#[test]
fn rear_escape_needs_recent_same_boss_receipt_and_unchanged_support() {
    for veto in [
        "other",
        "unverified",
        "old",
        "floor",
        "side",
        "above",
        "lava",
        "named",
        "other_bed",
    ] {
        let (mut c, mut s, mut w, stage) = north();
        let rear = BlockPos::new(0, 62, 2);
        match veto {
            "other" => c.boss = Some(221),
            "unverified" => c.confirmed = 3,
            "old" => s.tick += 61,
            "floor" => w.set(rear.down(), "air"),
            "side" => s.pos.x = 0.288,
            "above" => w.set(rear.up(), "stone"),
            "lava" => w.set(rear, "lava"),
            "named" => s.entities[0].custom_named = true,
            _ => c.spent.as_mut().unwrap().foot.x = -2,
        }
        assert!(!c.inset_after_blast(&s, &w, c.site.unwrap()), "{veto}");
        assert!(
            c.tick(&s, &w, &stage)
                .is_none_or(|input| !input.moving() && !input.use_click),
            "{veto}"
        );
    }
}

#[test]
fn inset_mirror_keeps_all_angles_covered_and_the_bedrock_pick_clear() {
    let (mut s, _, _) = fixture();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for side in [-1, 1] {
            let foot = BlockPos::new(2 * (dx - dz * side), 63, 2 * (dz + dx * side));
            let site = Site {
                stand: BlockPos::new(-dx, 62, -dz),
                foot,
                head: foot.offset(dx, 0, dz),
                facing: "unused",
            };
            let mut w = podium();
            w.set(site.stand.offset(-dx, 0, -dz), "fire");
            for i in 0..64 {
                let theta = i as f64 * std::f64::consts::TAU / 64.;
                s.pos = site.inset_target().add(Vec3::new(
                    0.022 * theta.cos(),
                    0.,
                    0.022 * theta.sin(),
                ));
                assert!(site.survivable(&s));
                assert!(site.clear_shift(&w, s.pos, site.inset_target()));
                let aim = site.inset_aim(0.001);
                let delta = aim.sub(s.eye());
                assert!(delta.dot(site.outward()) > delta.dot(site.tangent()).abs());
                let (yaw, pitch) = look_angles(s.eye(), aim);
                pick(
                    &mut s,
                    &w,
                    Controls {
                        yaw: Some(yaw),
                        pitch: Some(pitch),
                        ..Controls::idle()
                    },
                );
                assert!(
                    matches!(s.crosshair,Some(Crosshair::Block{pos,face:interact::UP}) if pos==site.foot.down()),
                    "{dx} {dz} {side} {i} {:?}",
                    s.crosshair
                );
            }
        }
    }
}

fn west_mirror() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, _, stage) = fixture();
    let mut w = podium();
    let old = Site {
        stand: BlockPos::new(1, 62, 0),
        foot: BlockPos::new(-2, 63, 2),
        head: BlockPos::new(-3, 63, 2),
        facing: "west",
    };
    w.set(old.foot, "fire");
    w.set(old.stand.offset(1, 0, 0), "fire");
    s.pos = Vec3::new(1.89463648, 62., 0.27257699);
    s.tick = 3186;
    s.entities[0].pos = Vec3::new(4.083, 69.347, 2.812);
    s.entities[1].pos = s.entities[0].pos.add(Vec3::new(1., 0., 0.));
    for part in &mut s.entities {
        part.health = Some(164.);
    }
    let mut c = Cycle {
        site: Some(old),
        spent: Some(old),
        uses: 1,
        confirmed: 1,
        placed: 1,
        pre: 1,
        staging_since: Some(867),
        start: Some(2042),
        descent: Some(2784),
        use_tick: 3169,
        phase: Some(3),
        boss: Some(100),
        late_opening: Some(100),
        after: Some(164.),
        lab: true,
        ..Default::default()
    };
    c.site = Some(c.alternate(&s, &w, old).unwrap());
    c.shifts = 1;
    (c, s, w, stage)
}

#[test]
fn late_inbound_mirror_only_aligns_until_actual_landing() {
    let (mut c, mut s, mut w, stage) = west_mirror();
    let site = c.site.unwrap();
    assert!(!site.clear_shift(&w, s.pos, site.inset_target()));
    assert!(c.inset_after_blast(&s, &w, site));
    let prime = c.tick(&s, &w, &stage).unwrap();
    assert!(prime.sneak && !prime.moving() && !prime.use_click);
    s.sneaking = true;
    s.tick += 1;
    let pulse = c.tick(&s, &w, &stage).unwrap();
    assert!(pulse.sneak && pulse.forward > 0. && !pulse.use_click);
    assert!(crate::geom::view_vector(pulse.yaw.unwrap(), 0.).dot(site.outward()) > 0.5);

    // Even an ideal close pass cannot authorize a second placement yet.
    s.sneaking = false;
    s.pos = site.inset_target();
    s.tick = 3207;
    s.entities[0].pos = site.head.center().add(Vec3::new(0., 2., 0.));
    s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
    c.observe(&s, &w);
    assert!(c.within_window(&s, s.tick));
    assert!(!c.within_window(&s, s.tick + 4));
    let align = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, align);
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    s.tick = 3233;
    s.dragon_phase = Some(6);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    s.inventory[0] = None;
    w.set(site.foot, "red_bed[facing=west,part=foot]");
    w.set(site.head, "red_bed[facing=west,part=head]");
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.uses, c.confirmed), (2, 1));
}

#[test]
fn mirrored_rear_escape_rechecks_each_swept_neighbor_and_receipt() {
    for veto in [
        "side",
        "diagonal",
        "ground",
        "ceiling",
        "lost",
        "old",
        "different",
        "occupied",
    ] {
        let (mut c, mut s, mut w, _) = west_mirror();
        let p = BlockPos::new(2, 62, -1);
        match veto {
            "side" => w.set(p.offset(-1, 0, 0), "fire"),
            "diagonal" => w.set(p, "lava"),
            "ground" => w.set(p.down(), "air"),
            "ceiling" => w.set(p.up(), "stone"),
            "lost" => c.confirmed = 0,
            "old" => s.tick = 3230,
            "different" => c.spent.as_mut().unwrap().head.z = 1,
            _ => s.entities.push(EntityInfo {
                alive: true,
                pos: p.bottom_center(),
                width: 1.,
                height: 1.8,
                ..Default::default()
            }),
        }
        assert!(!c.inset_after_blast(&s, &w, c.site.unwrap()), "{veto}");
    }
}

#[test]
fn inbound_alignment_expires_without_a_matching_boss_or_timely_landing() {
    let (c, mut s, _, _) = west_mirror();
    s.tick = 3264;
    assert!(c.within_window(&s, s.tick));
    s.tick += 1;
    assert!(!c.within_window(&s, s.tick));
    // Use a separate active cycle, retaining a complete, valid part pair
    // while changing identity. Returning to the same ID cannot reopen it.
    let (mut c, mut s, w, _) = west_mirror();
    assert!(c.within_window(&s, s.tick));
    s.tick += 1;
    s.entities[0].id = 200;
    s.entities[1].id = 201;
    assert!(parts(&s).is_some());
    c.observe(&s, &w);
    assert_eq!(c.late_opening, None);
    s.tick += 1;
    s.entities[0].id = 100;
    s.entities[1].id = 101;
    c.observe(&s, &w);
    assert!(!c.within_window(&s, s.tick));
}

fn lateral_recoil() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut c, mut s, mut w, stage) = north();
    // Supplied iron run: second hit left less than half a millimeter
    // of the player's width in the side and rear-diagonal fire cells.
    s.pos = Vec3::new(0.2995535249617616, 62., 1.8208943336572403);
    s.health = 19.;
    c.uses = 2;
    c.confirmed = 2;
    c.placed = 2;
    w.set(BlockPos::new(0, 62, 2), "air");
    for x in [-1, 1] {
        w.set(BlockPos::new(x, 62, 1), "fire");
    }
    w.set(BlockPos::new(-1, 62, 2), "fire");
    (c, s, w, stage)
}

#[test]
fn grazed_strip_realigns_before_rearming_and_verifying_the_third_hit() {
    let (mut c, mut s, mut w, stage) = lateral_recoil();
    let site = c.site.unwrap();
    assert!(!site.clear_shift(&w, s.pos, site.mirror_target()));
    assert!(c.inset_after_blast(&s, &w, site));
    let prime = c.tick(&s, &w, &stage).unwrap();
    assert!(prime.sneak && !prime.moving() && !prime.use_click);
    s.sneaking = true;
    s.tick += 1;
    let pulse = c.tick(&s, &w, &stage).unwrap();
    let dir = crate::geom::view_vector(pulse.yaw.unwrap(), 0.);
    assert!(pulse.sneak && pulse.forward > 0. && !pulse.use_click);
    assert!(dir.dot(site.tangent()) > 0.4 && dir.dot(site.outward()) > 0.8);

    s.sneaking = false;
    s.pos = site.inset_target();
    s.tick += 8;
    assert!(site.clear_shift(&w, s.pos, s.pos));
    let align = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, align);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    w.set(site.foot, "red_bed[facing=north,part=foot]");
    w.set(site.head, "red_bed[facing=north,part=head]");
    s.inventory[0] = None;
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (3, 3, 2));
    w.set(site.foot, "air");
    w.set(site.head, "air");
    for part in &mut s.entities {
        part.health = Some(164.);
    }
    s.tick += 1;
    c.observe(&s, &w);
    assert_eq!((c.uses, c.confirmed), (3, 3));
}

#[test]
fn lateral_fire_anticipates_recoil_but_never_crosses_an_unsafe_strip() {
    let (c, mut s, w, _) = lateral_recoil();
    let site = c.site.unwrap();
    s.pos = site.mirror_target();
    for phase in [3, 6, 7] {
        s.dragon_phase = Some(phase);
        assert!(site.clear_shift(&w, s.pos, site.inset_target()));
        assert!(c.inset_after_blast(&s, &w, site));
    }
    for veto in [
        "ceiling", "floor", "lava", "deep", "rear", "boss", "receipt", "expiry", "entity",
    ] {
        let (mut c, mut s, mut w, stage) = lateral_recoil();
        let diagonal = BlockPos::new(-1, 62, 2);
        match veto {
            "ceiling" => w.set(diagonal.up(), "stone"),
            "floor" => w.set(diagonal.down(), "air"),
            "lava" => w.set(diagonal, "lava"),
            "deep" => s.pos.x = 0.27,
            "rear" => w.set(BlockPos::new(0, 62, 2), "fire"),
            "boss" => c.boss = Some(321),
            "receipt" => c.placed -= 1,
            "expiry" => s.tick += 61,
            _ => s.entities.push(EntityInfo {
                alive: true,
                width: 0.4,
                height: 1.,
                pos: site.inset_target(),
                ..Default::default()
            }),
        }
        assert!(!c.inset_after_blast(&s, &w, site), "{veto}");
        assert!(
            c.tick(&s, &w, &stage)
                .is_none_or(|i| !i.moving() && !i.use_click),
            "{veto}"
        );
    }
}
