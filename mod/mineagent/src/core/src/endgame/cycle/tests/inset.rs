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
