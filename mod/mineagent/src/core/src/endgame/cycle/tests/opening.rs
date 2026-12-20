//! The accelerated traces bracket placement, but their read interval can
//! span multiple client ticks. The packet-to-phase alignment below is a
//! regression fixture, not a claim about the exact failed click tick.
use super::*;

fn opening() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, _, stage) = fixture();
    let w = podium();
    let site = Site {
        stand: BlockPos::new(0, 62, -1),
        foot: BlockPos::new(2, 63, 2),
        head: BlockPos::new(2, 63, 3),
        facing: "south",
    };
    for (i, kind) in ["boots", "leggings", "chestplate", "helmet"]
        .into_iter()
        .enumerate()
    {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{kind}"), 1));
    }
    s.pos = site.target();
    s.entities[1].width = 3.;
    s.entities[1].height = 3.;
    s.tick = 1852;
    let c = Cycle {
        lab: true,
        site: Some(site),
        staging_since: Some(215),
        start: Some(1179),
        descent: Some(1558),
        walks: 1,
        ..Default::default()
    };
    (c, s, w, stage)
}

fn settle(c: &mut Cycle, s: &mut Snapshot, w: &GridWorld) {
    s.dragon_phase = Some(6);
    c.observe(s, w);
    s.tick = 1876;
    s.dragon_phase = Some(7);
    // Trial 16, the stationary north-facing head and neck.
    s.entities[0].pos = Vec3::new(-1.431, 65.795, -6.207);
    s.entities[1].pos = Vec3::new(-1.117, 65.795, -5.258);
    c.observe(s, w);
    s.tick += 2;
    c.observe(s, w);
}

#[test]
fn transient_scan_preserves_a_bed_for_the_same_dragons_fixed_opposite_jaw() {
    let (mut c, mut s, mut w, stage) = opening();
    let old = c.site.unwrap();
    // Zero-velocity part packet on the transition into scanning.
    s.entities[0].pos = Vec3::new(-2.589, 65.396, 5.609);
    s.entities[1].pos = Vec3::new(-2.097, 65.457, 4.741);
    assert_eq!(s.dragon_phase, Some(3));
    assert!(opportunity(&s, old, true));
    assert!(c.stranded_opening(&s, old));
    s.dragon_phase = Some(6);
    c.observe(&s, &w);
    assert!(opportunity(&s, old, true));
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    assert!(c.placing.is_none() && c.scan_vetoes > 0);
    settle(&mut c, &mut s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    let (tool, args) = c.approach(&s, &w).unwrap();
    assert_eq!(tool, "baritone.goto");
    for field in ["allowBreak", "allowPlace", "allowParkour", "allowSprint"] {
        assert_eq!(args.b(field), Some(false));
    }
    let new = c.site.unwrap();
    assert_eq!(new.stand, BlockPos::new(0, 62, 1));
    assert_eq!((c.turns, c.placed, c.uses), (1, 0, 0));
    // No click without a fresh pick. No blast without both the block
    // and inventory receipts. The move alone earns no damage credit.
    s.tick += 25;
    s.pos = new.target();
    s.crosshair = None;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    s.tick += 1;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    for (q, part) in [(new.foot, "foot"), (new.head, "head")] {
        w.set(q, &format!("red_bed[facing={},part={part}]", new.facing));
    }
    s.tick += 1;
    c.observe(&s, &w);
    assert_eq!(c.placed, 0);
    s.inventory[0] = None;
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (1, 1, 0));
}

#[test]
fn opposite_turn_needs_a_clear_early_growl_and_unspent_opening() {
    for case in [
        "late", "budget", "bed", "fire", "boss", "turn", "incoming", "lift", "motion",
    ] {
        let (mut c, mut s, mut w, _) = opening();
        settle(&mut c, &mut s, &w);
        match case {
            "late" => s.tick += 5,
            "budget" => c.descent = Some(s.tick - 370),
            "bed" => c.placed = 1,
            "fire" => {
                for x in [-1, 1] {
                    w.set(BlockPos::new(x, 62, 0), "fire");
                }
            }
            "boss" => c.first_perch = Some((1852, 900)),
            "turn" => c.turns = 1,
            "incoming" => s.entities.push(EntityInfo {
                id: 222,
                kind: "area_effect_cloud".into(),
                alive: true,
                pos: Vec3::new(0., 62., 15.),
                vel: Vec3::new(0., 0., -0.3),
                ..Default::default()
            }),
            "lift" => c.lift_requested = true,
            _ => s.entities[0].vel.x = 0.025,
        }
        assert!(c.growl_turn(&s, &w, c.site.unwrap()).is_none(), "{case}");
    }
}

#[test]
fn high_opening_requires_lateral_reach_as_well_as_descent() {
    let (c, mut s, _, _) = opening();
    let site = c.site.unwrap();
    for e in &mut s.entities {
        e.pos = site.head.center().add(Vec3::new(0., 5.1, 0.));
        e.vel = Vec3::new(0.72, -0.12, 0.);
    }
    s.entities[1].pos.x -= 1.;
    assert!(opportunity(&s, site, true));
    assert!(c.stranded_opening(&s, site));
    for e in &mut s.entities {
        e.vel.x = 0.;
    }
    assert!(opportunity(&s, site, true));
    assert!(!c.stranded_opening(&s, site));
}

// Trial 22 motion sample beginning at 1465. The contact scan at 1469
// independently measured a close pass. Client reads span multiple ticks,
// so the invented receipt timing below tests eligibility, not a scored hit.
fn inbound_arc() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut c, mut s, w, stage) = opening();
    s.tick = 1465;
    c.descent = Some(1315);
    s.entities[0].pos = Vec3::new(-0.756068, 67.341481, 8.048846);
    s.entities[0].vel = Vec3::new(1.033242, -0.055341, 0.521385);
    s.entities[1].pos = Vec3::new(-0.805139, 67.402515, 7.051923);
    s.entities[1].vel = Vec3::new(0.825100, -0.058281, 0.501487);
    s.entities.push(EntityInfo {
        id: 102,
        kind: "minecraft:ender_dragon".into(),
        alive: true,
        health: Some(200.),
        width: 5.,
        height: 3.,
        pos: Vec3::new(-1.050451, 67.266846, 2.068243),
        vel: Vec3::new(-0.215394, -0.083650, 0.401923),
        ..Default::default()
    });
    (c, s, w, stage)
}

#[test]
fn inbound_arc_prepares_before_crossing_but_only_live_receipts_authorize_use() {
    let (mut c, mut s, mut w, stage) = inbound_arc();
    let site = c.site.unwrap();
    assert!(!opportunity(&s, site, true));
    assert!(c.opening_arc(&s, &w, site));
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!(c.arc_placement, Some(s.tick));
    for (q, part) in [(site.foot, "foot"), (site.head, "head")] {
        w.set(q, &format!("red_bed[facing=south,part={part}]"));
    }
    s.inventory[0] = None;
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    c.observe(&s, &w);
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    // Independent geometry sample. Motion was not recorded at this tick.
    s.entities[0].pos = Vec3::new(4.065, 66.861, 3.221);
    s.entities[1].pos = Vec3::new(3.072, 66.939, 3.319);
    s.entities[0].vel = Vec3::ZERO;
    s.entities[1].vel = Vec3::ZERO;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (1, 1, 0));
}

#[test]
fn inbound_arc_rejects_untrusted_motion_obstacles_and_late_or_unsafe_attempts() {
    for reason in [
        "health", "motion", "missing", "blocked", "high", "perched", "second", "danger", "late",
        "reversed",
    ] {
        let (mut c, mut s, mut w, _) = inbound_arc();
        let site = c.site.unwrap();
        match reason {
            "health" => s.health = 15.,
            "motion" => s.entities[2].vel.x += 0.2,
            "missing" => {
                s.entities.pop();
            }
            "blocked" => w.set(site.head.up(), "stone"),
            "high" => s.entities.iter_mut().for_each(|e| e.pos.y += 1.),
            "perched" => c.perched = true,
            "second" => c.uses = 1,
            "danger" => s.entities.push(EntityInfo {
                id: 103,
                kind: "area_effect_cloud".into(),
                alive: true,
                pos: s.pos.add(Vec3::new(0., 0., 15.)),
                vel: Vec3::new(0., 0., -1.),
                ..Default::default()
            }),
            "late" => c.descent = Some(s.tick - 395),
            _ => s.entities.iter_mut().for_each(|e| {
                e.vel.x *= -1.;
                e.vel.z *= -1.;
            }),
        }
        assert!(!c.opening_arc(&s, &w, site), "{reason}");
    }
}
