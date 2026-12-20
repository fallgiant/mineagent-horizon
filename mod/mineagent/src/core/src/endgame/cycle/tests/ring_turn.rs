use super::*;

// Recreate a spent corner and a jaw that settles on the other side of
// the pillar. The old route's elbow and next stance both border fire.
fn turn(x: i32, z: i32, side: i32) -> (Cycle, Snapshot, GridWorld, Json, Site) {
    let (mut s, _, stage) = fixture();
    let mut w = podium();
    let facing = |a, b| match (a, b) {
        (1, 0) => "east",
        (-1, 0) => "west",
        (0, 1) => "south",
        _ => "north",
    };
    let (u, v) = (-z * side, x * side);
    let center = BlockPos::new(0, 62, 0);
    let old = Site {
        stand: center.offset(x, 0, z),
        foot: center.offset(-2 * x + 2 * u, 1, -2 * z + 2 * v),
        head: center.offset(-3 * x + 2 * u, 1, -3 * z + 2 * v),
        facing: facing(-x, -z),
    };
    let next = Site {
        stand: center.offset(u, 0, v),
        foot: center.offset(2 * x - 2 * u, 1, 2 * z - 2 * v),
        head: center.offset(2 * x - 3 * u, 1, 2 * z - 3 * v),
        facing: facing(-u, -v),
    };
    // The fixture has end stone on the eastern lip. Both the old bed
    // receipt and the open destination require clear head space.
    w.set(old.head, "air");
    w.set(next.head, "air");
    for p in [
        old.foot,
        old.head.offset(-4 * u, 0, -4 * v),
        center.offset(2 * x + u, 0, 2 * z + v),
        center.offset(2 * u, 0, 2 * v),
        center.offset(-u, 0, -v),
        center.offset(-x, 0, -z),
    ] {
        w.set(p, "fire");
    }
    s.tick = 3630;
    s.pos = old.target();
    s.dragon_phase = Some(7);
    let point = |a: f64, b: f64| {
        center.bottom_center().add(Vec3::new(
            a * x as f64 - b * u as f64,
            3.114,
            a * z as f64 - b * v as f64,
        ))
    };
    s.entities[0].pos = point(5.103, 3.686);
    s.entities[1].pos = point(4.221, 3.214);
    for part in &mut s.entities {
        part.health = Some(171.);
    }
    for (i, part) in ["boots", "leggings", "chestplate", "helmet"]
        .iter()
        .enumerate()
    {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{part}"), 1));
    }
    let mut c = Cycle {
        lab: true,
        site: Some(old),
        spent: Some(old),
        uses: 1,
        placed: 1,
        confirmed: 1,
        after: Some(169.),
        boss: Some(100),
        use_tick: 3607,
        staging_since: Some(920),
        start: Some(2360),
        descent: Some(3207),
        late_opening: Some(100),
        perched: true,
        first_perch: Some((3602, 100)),
        walks: 2,
        ..Default::default()
    };
    c.observe(&s, &w);
    (c, s, w, stage, next)
}

#[test]
fn turns_on_dry_bedrock_inside_flames_then_requires_new_receipt_on_all_eight_corners() {
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for side in [-1, 1] {
            let (mut c, mut s, mut w, stage, to) = turn(x, z, side);
            let start = s.tick;
            assert!(c.growl_turn(&s, &w, c.site.unwrap()).is_none());
            loop {
                let input = c
                    .tick(&s, &w, &stage)
                    .unwrap_or_else(|| panic!("{x} {z} {side}: {:?} {:?}", c.status, s.pos));
                assert!(!input.sprint && !input.jump && !input.use_click && !input.sneak);
                assert_eq!(c.status, Some("inside_turn"));
                let impulse = crate::geom::view_vector(input.yaw.unwrap_or(0.), 0.)
                    .scale(0.098 * input.forward as f64);
                let velocity = s.vel.add(impulse);
                let p = s.pos.add(velocity);
                assert!(to.clear_shift(&w, s.pos, p));
                s.pos = p;
                s.vel = velocity.scale(0.546);
                s.tick += 1;
                c.observe(&s, &w);
                assert!(s.tick - start <= 26);
                if c.ring.is_none() {
                    break;
                }
            }
            assert_eq!(c.site.unwrap().foot, to.foot);
            assert_eq!((c.turns, c.uses, c.confirmed), (1, 1, 1));
            let aim = c.tick(&s, &w, &stage).unwrap();
            assert!(!aim.use_click && !aim.moving());
            pick(&mut s, &w, aim);
            s.tick += 1;
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
            assert_eq!(c.uses, 1);
            s.inventory[0] = None;
            w.set(to.foot, &format!("red_bed[facing={},part=foot]", to.facing));
            w.set(to.head, &format!("red_bed[facing={},part=head]", to.facing));
            s.tick += 1;
            c.observe(&s, &w);
            let aim = c.tick(&s, &w, &stage).unwrap();
            assert!(!aim.use_click);
            pick(&mut s, &w, aim);
            s.tick += 3;
            assert!(c.tick(&s, &w, &stage).unwrap().use_click);
            assert_eq!((c.uses, c.confirmed), (2, 1));
            assert!(s.tick - start < 36);
        }
    }
}

#[test]
fn dynamic_danger_never_advances_the_inner_turn() {
    for changed in [
        "path", "floor", "hurt", "boss", "aim", "phase", "overrun", "speed",
    ] {
        let (mut c, mut s, mut w, stage, to) = turn(1, 0, 1);
        assert!(c.tick(&s, &w, &stage).unwrap().moving());
        s.tick += 1;
        match changed {
            "path" => w.set(BlockPos::new(1, 62, 1), "fire"),
            "floor" => w.set(to.stand.down(), "air"),
            "hurt" => s.hurt_time = 6,
            "boss" => c.boss = Some(201),
            "aim" => w.set(to.head, "stone"),
            "phase" => s.dragon_phase = Some(5),
            "overrun" => s.tick += 28,
            _ => s.vel = Vec3::new(0.23, 0., 0.),
        }
        assert!(
            c.tick(&s, &w, &stage)
                .is_none_or(|i| !i.moving() && !i.use_click),
            "{changed}"
        );
        assert_eq!((c.uses, c.placed), (1, 1));
    }
}

// The second hit in trial 21 left an open two-step path. The existing
// navigator could plan it but arena recovery claimed the handoff before
// dispatch because it remembered the earlier damage from the bed.
#[test]
fn clear_turn_after_two_verified_hits_stays_in_cycle_despite_recent_damage() {
    for (x, z) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
        for side in [-1, 1] {
            let (mut c, mut s, _, stage, to) = turn(x, z, side);
            let (u, v) = (-z * side, x * side);
            let center = BlockPos::new(0, 62, 0);
            let mut old = c.site.unwrap();
            old.foot = center.offset(-2 * x - 2 * u, 1, -2 * z - 2 * v);
            old.head = old.foot.offset(-x, 0, -z);
            let mut w = podium();
            w.set(old.head, "air");
            w.set(to.head, "air");
            w.set(center.offset(-u, 0, -v), "fire");
            w.set(center.offset(-u - x, 0, -v - z), "fire");
            w.set(center.offset(2 * x - u, 0, 2 * z - v), "fire");
            let at = |along: f64, across: f64, y: f64| {
                center.bottom_center().add(Vec3::new(
                    along * x as f64 + across * u as f64,
                    y,
                    along * z as f64 + across * v as f64,
                ))
            };
            s.pos = at(1.42467, 0.24433, 0.);
            s.entities[0].pos = at(6.0091, -1.62376, 3.098);
            s.entities[1].pos = at(5.0853, -1.24099, 3.098);
            s.entities[1].width = 3.;
            s.entities[1].height = 3.;
            c.placed = 2;
            c.uses = 2;
            c.confirmed = 2;
            c.site = Some(old);
            c.spent = Some(old);
            c.use_tick = s.tick - 25;
            c.pre = 1;
            c.first = 1;
            c.late_opening = None;
            c.descent = Some(s.tick - 245);
            c.first_perch = Some((s.tick - 28, 100));
            assert!(c.growl_turn(&s, &w, old).is_some(), "{x} {z} {side}");
            let mut policy = Endgame {
                cycle: c,
                arena_hurt: Some((s.tick - 20, s.feet())),
                ..Default::default()
            };
            let start = s.tick;
            let mut last_pop = None;
            // Replay ground drag until the new approach produces a real
            // crosshair pick. A removed bed without a health receipt does
            // not count, nor can the next hit bypass damage cooldown.
            while policy.cycle.confirmed < 4 {
                let age = s.tick - start;
                if age >= 41 {
                    s.dragon_phase = Some(5);
                }
                assert!(
                    age < 58,
                    "{x} {z} {side} {:?} {:?}",
                    policy.cycle.status,
                    s.pos
                );
                let input = policy
                    .cycle_tick(&s, &w, &stage)
                    .expect("direct covered turn");
                assert!(!input.jump && !input.sprint && policy.cycle.turn_step.is_none());
                if input.use_click {
                    assert_eq!(policy.cycle.site.unwrap().foot, to.foot);
                    if policy.cycle.waiting {
                        assert!(to.matches(&w, "minecraft:red_bed"));
                        assert!(to.survivable(&s));
                        if let Some(t) = last_pop {
                            assert!(s.tick - t >= 11);
                        } else {
                            assert!(age < 41);
                        }
                        last_pop = Some(s.tick);
                        w.set(to.foot, "air");
                        w.set(to.head, "air");
                    } else {
                        assert!(policy.cycle.placing.is_some() && to.clear(&w));
                        s.inventory[s.selected as usize] = None;
                        w.set(to.foot, &format!("red_bed[facing={},part=foot]", to.facing));
                        w.set(to.head, &format!("red_bed[facing={},part=head]", to.facing));
                    }
                }
                if let Some(slot) = input.select {
                    s.selected = slot;
                }
                let speed = if input.sneak { 0.098 * 0.3 } else { 0.098 };
                let impulse = crate::geom::view_vector(input.yaw.unwrap_or(0.), 0.)
                    .scale(speed * input.forward as f64);
                let velocity = s.vel.add(impulse);
                let p = s.pos.add(velocity);
                assert!(to.clear_shift(&w, s.pos, p));
                s.pos = p;
                s.vel = velocity.scale(0.546);
                s.sneaking = input.sneak;
                if input.yaw.is_some() && input.pitch.is_some() {
                    pick(&mut s, &w, input);
                } else {
                    s.crosshair = None;
                }
                s.tick += 1;
                if last_pop.is_some_and(|t| s.tick - t == 2) {
                    for part in &mut s.entities {
                        part.health = Some(part.health.unwrap() - 20.);
                    }
                }
                policy.cycle.observe(&s, &w);
            }
            assert_eq!((policy.cycle.uses, policy.cycle.turns), (4, 1));
            assert!(policy.arena_hurt.is_some());
        }
    }
}
