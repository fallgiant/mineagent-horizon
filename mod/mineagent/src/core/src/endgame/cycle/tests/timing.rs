//! Dimension 10 passive samples, relative to the intended cap head.
//! Each was read across a 2–4 tick bracket. Rotation and repeated passes
//! are synthetic input tests, never evidence of live placement or damage.
use super::*;

type Pair = [[f64; 6]; 2];
// [relative x,y,z, velocity x,y,z], head then neck, rounded to 4 decimals.
const INBOUND_1685: Pair = [
    [5.1092, 6.6718, -1.2198, -0.6384, -0.162, 1.6036],
    [4.3231, 6.8075, -1.8228, -0.5135, -0.1613, 1.2685],
];
const REVERSAL_1689: Pair = [
    [-1.7166, 6.0174, -0.3618, -1.7529, -0.1613, -0.4485],
    [-1.36, 6.1557, -1.2858, -1.4616, -0.161, -0.4146],
];
const RETURN_1695: Pair = [
    [-2.096, 5.173, 0.0072, 0.3724, -0.1189, 0.3646],
    [-1.7164, 5.3023, -0.9089, 0.3023, -0.1221, 0.3298],
];
const NECK_ONLY_1700: Pair = [
    [1.0166, 4.5224, 2.4487, 0.3852, -0.1011, 0.3438],
    [0.8227, 4.633, 1.474, 0.3121, -0.1041, 0.3532],
];
const RECEDING_1704: Pair = [
    [1.0411, 4.2143, 3.9535, 0.014, -0.1023, 0.4986],
    [0.8231, 4.3182, 2.9831, 0.005, -0.1043, 0.5003],
];

// Both measured head positions are close. Only the first is converging.
const CLOSE_1729: Pair = [
    [-2.0091, 1.1971, 0.6992, 0.0915, -0.0568, -0.1342],
    [-1.4971, 1.2867, 1.5535, 0.0723, -0.0626, -0.12],
];
const TURNING_OUT_1732: Pair = [
    [-0.6081, 1.0263, -1.2102, 0.4312, -0.0493, -0.6616],
    [-0.403, 1.1032, -0.2345, 0.3315, -0.0542, -0.631],
];

fn sample(s: &mut Snapshot, site: Site, pair: Pair) {
    let out = site.outward();
    // Original approach faces north. Rotate velocity with position.
    let rotate = |x, y, z| Vec3::new(-out.z * x - out.x * z, y, out.x * x - out.z * z);
    for (part, [x, y, z, vx, vy, vz]) in s.entities.iter_mut().zip(pair) {
        part.pos = site.head.center().add(rotate(x, y, z));
        part.vel = rotate(vx, vy, vz);
    }
}

fn facing(dx: i32, dz: i32, dir: &'static str) -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut c, mut s, mut w, stage) = raised_ready();
    s.dragon_phase = Some(2);
    c.tick(&s, &w, &stage).unwrap(); // confirm the second support before rotating
    let mut site = c.site.unwrap();
    for y in 1..=2 {
        w.set(site.stand.offset(0, -y, 0), "air");
    }
    site.head = site.foot.offset(dx, 0, dz);
    site.stand = site.foot.offset(-dx, -2, -dz);
    site.facing = dir;
    for y in 1..=2 {
        w.set(site.stand.offset(0, -y, 0), "cobblestone");
    }
    c.site = Some(site);
    s.pos = site.stand.bottom_center();
    s.dragon_phase = Some(3);
    (c, s, w, stage)
}

// Synthetic server receipt. Aim and launch still go through the real
// controller and the simulator's block ray, including the jump apex.
fn prime(c: &mut Cycle, s: &mut Snapshot, w: &mut GridWorld, stage: &Json) {
    let site = c.site.unwrap();
    sample(s, site, INBOUND_1685);
    let launch = c.tick(s, w, stage).unwrap();
    assert!(launch.jump && !launch.use_click);
    s.tick += 4;
    s.on_ground = false;
    s.pos.y += 1.17;
    pick(s, w, launch);
    sample(s, site, REVERSAL_1689);
    assert!(c.tick(s, w, stage).unwrap().use_click);
    assert!(!c.waiting);
    for (p, part) in [(site.foot, "foot"), (site.head, "head")] {
        w.set(p, &format!("red_bed[facing={},part={part}]", site.facing));
    }
    s.inventory[s.selected as usize] = None;
    s.tick += 1;
    c.observe(s, w);
    let aim = c.tick(s, w, stage).unwrap();
    assert!(!aim.use_click);
    s.tick += 5;
    s.pos.y = site.stand.y as f64;
    s.on_ground = true;
    sample(s, site, RETURN_1695);
    s.crosshair = None;
    let aim = c.tick(s, w, stage).unwrap();
    pick(s, w, aim);
    assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot));
}

#[test]
fn pre_perch_velocity_reversal_waits_past_neck_contact_for_the_close_head() {
    for (dx, dz, dir) in [
        (0, -1, "north"),
        (1, 0, "east"),
        (0, 1, "south"),
        (-1, 0, "west"),
    ] {
        let (mut c, mut s, mut w, stage) = facing(dx, dz, dir);
        prime(&mut c, &mut s, &mut w, &stage);
        let site = c.site.unwrap();
        // The former neck-or-head gate fired at 1700. Keep the bed
        // through that pass and the outward turn, then use the close head.
        for (elapsed, pair) in [(0, RETURN_1695), (5, NECK_ONLY_1700), (4, RECEDING_1704)] {
            s.tick += elapsed;
            sample(&mut s, site, pair);
            assert!(parts(&s).is_some());
            assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
            assert_eq!((c.uses, c.confirmed), (0, 0));
        }
        s.tick += 25;
        sample(&mut s, site, CLOSE_1729);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        assert_eq!(c.phase, Some(3));
        assert_eq!((c.uses, c.confirmed), (1, 0));
    }
}

#[test]
fn rapid_pre_perch_repeats_wait_for_each_separate_health_receipt() {
    let (mut c, mut s, mut w, stage) = facing(0, -1, "north");
    for n in 0..5 {
        s.selected = n;
        prime(&mut c, &mut s, &mut w, &stage);
        let site = c.site.unwrap();
        // Compress the timing for repeat stress, but use a measured
        // close pass for each click and keep the actual cooldown.
        s.tick += 2;
        sample(&mut s, site, CLOSE_1729);
        assert!(c.tick(&s, &w, &stage).unwrap().use_click);
        w.set(site.foot, "air");
        w.set(site.head, "air");
        s.tick += 1;
        c.observe(&s, &w);
        assert_eq!(c.confirmed, n as u32);
        let waiting = c.tick(&s, &w, &stage).unwrap();
        assert!(!waiting.jump && !waiting.use_click);
        s.tick += 1;
        for p in &mut s.entities[..2] {
            p.health = Some(p.health.unwrap() - 30.);
        }
        c.observe(&s, &w);
        assert_eq!(
            (c.placed, c.uses, c.confirmed),
            (n as u32 + 1, n as u32 + 1, n as u32 + 1)
        );
    }
    assert_eq!((c.pre, c.first, c.damage), (5, 0, 150.));
}

#[test]
fn fast_early_landing_waits_for_cooldown_and_takeoff_closes_the_window() {
    let (mut c, mut s, mut w, stage) = facing(0, -1, "north");
    prime(&mut c, &mut s, &mut w, &stage);
    let site = c.site.unwrap();
    // A close head can still be leaving too quickly. Both distances
    // are inside the radius, so the velocity guard must reject it.
    sample(&mut s, site, TURNING_OUT_1732);
    assert!(parts(&s).is_some());
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    sample(&mut s, site, CLOSE_1729);
    // A jump ending early cannot override the independent use deadline.
    c.uses = 1;
    c.confirmed = 1;
    c.use_tick = s.tick - 10;
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    s.tick += 1;
    s.dragon_phase = Some(4);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert_eq!(c.status, Some("window_closed"));
}

// A zero-cycle hit followed by the first observed landing and a breath.
// Keep the original placement, consumption and damage receipts intact.
fn landed_after_hit(delay: u64) -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, mut w, stage) = fixture();
    let mut c = place(&mut s, &mut w, &stage);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    let site = c.site.unwrap();
    w.set(site.foot, "air");
    w.set(site.head, "air");
    s.entities[0].health = Some(157.);
    s.tick += 1;
    c.observe(&s, &w);
    assert_eq!((c.uses, c.confirmed), (1, 1));
    s.selected = 1;
    s.crosshair = Some(Crosshair::Block {
        pos: site.foot.down(),
        face: interact::UP,
    });
    s.tick = c.descent.unwrap() + delay;
    s.dragon_phase = Some(6);
    c.observe(&s, &w);
    s.tick += 20;
    s.dragon_phase = Some(5);
    c.observe(&s, &w);
    (c, s, w, stage)
}

#[test]
fn same_perch_followup_rechecks_range_at_placement_and_detonation() {
    let (mut c, mut s, mut w, stage) = landed_after_hit(200);
    let site = c.site.unwrap();
    s.tick = c.descent.unwrap() + 480;
    s.dragon_phase = Some(6);
    let near = [s.entities[0].pos, s.entities[1].pos];
    let far = [5.6, 4.6].map(|x| site.head.center().add(Vec3::new(x, 0., 0.)));
    for (i, pos) in far.into_iter().enumerate() {
        s.entities[i].pos = pos;
    }
    c.observe(&s, &w);
    assert!(opportunity(&s, site, true));
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    for (i, pos) in near.into_iter().enumerate() {
        s.entities[i].pos = pos;
    }
    s.tick += 1;
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    w.set(site.foot, "red_bed[facing=east,part=foot]");
    w.set(site.head, "red_bed[facing=east,part=head]");
    s.inventory[1] = None;
    s.crosshair = Some(Crosshair::Block {
        pos: site.foot,
        face: [-1, 0, 0],
    });
    s.tick += 1;
    c.observe(&s, &w);
    s.tick += 3;
    for (i, pos) in far.into_iter().enumerate() {
        s.entities[i].pos = pos;
        s.entities[i].vel = Vec3::new(-0.6, 0., 0.);
    }
    c.observe(&s, &w);
    assert!(opportunity(&s, site, false)); // projected only
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    for (i, pos) in near.into_iter().enumerate() {
        s.entities[i].pos = pos;
        s.entities[i].vel = Vec3::ZERO;
    }
    s.tick += 1;
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (2, 2, 1));
}

#[test]
fn followup_never_reopens_after_missing_phase_takeoff_or_changed_dragon() {
    for event in 0..4 {
        let (mut c, mut s, w, stage) = landed_after_hit(200);
        match event {
            0 => s.dragon_phase = None,
            1 => s.dragon_phase = Some(4),
            2 => s.entities[0].id = 900,
            _ => c.confirmed = 0,
        }
        s.tick += 1;
        c.observe(&s, &w);
        s.entities[0].id = 100;
        s.dragon_phase = Some(6);
        s.tick = c.descent.unwrap() + 401;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(c.done);
    }
}

#[test]
fn dimension_scan_timings_fit_first_perch_only_and_have_a_fixed_deadline() {
    // Approximate 20 TPS offsets from supplied runs 9, 17 and 23.
    // Timing eligibility only. The samples cannot prove range or a hit.
    for (landing, scan, end) in [(202, 480, 602), (166, 444, 566), (302, 588, 640)] {
        let (mut c, mut s, w, stage) = landed_after_hit(landing);
        let start = c.descent.unwrap();
        s.tick = start + scan;
        s.dragon_phase = Some(6);
        c.observe(&s, &w);
        assert!(c.within_window(&s, s.tick));
        s.tick = start + end;
        c.observe(&s, &w);
        assert!(c.within_window(&s, s.tick));
        assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
        s.tick += 1;
        c.observe(&s, &w);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert_eq!(c.status, Some("budget"));
    }
}

// D9 observed a receipted ground bed by descent+379 and phase 6 only
// at +411. The part poses below are synthetic positive/negative controls.
// The transcript contains the boss root, not the individual jaw boxes.
fn late_ground_bed() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, _, stage) = fixture();
    let mut w = podium();
    let site = Site {
        stand: BlockPos::new(1, 62, 0),
        foot: BlockPos::new(-2, 63, 2),
        head: BlockPos::new(-3, 63, 2),
        facing: "west",
    };
    for (i, kind) in ["boots", "leggings", "chestplate", "helmet"].iter().enumerate() {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{kind}"), 1));
    }
    s.pos = site.target();
    s.tick = 1825;
    let mut c = Cycle {
        lab: true,
        site: Some(site),
        staging_since: Some(220),
        start: Some(808),
        descent: Some(1446),
        placing: Some(Placed {
            tick: s.tick - 2,
            id: "minecraft:red_bed".into(),
            count: 2,
            confirmed: None,
        }),
        ..Default::default()
    };
    w.set(site.foot, "red_bed[facing=west,part=foot]");
    w.set(site.head, "red_bed[facing=west,part=head]");
    s.inventory[0] = None;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==site.foot));
    (c, s, w, stage)
}

#[test]
fn a_late_receipted_corner_can_land_the_opening_on_the_first_scan() {
    let (mut c, mut s, mut w, stage) = late_ground_bed();
    let site = c.site.unwrap();
    s.tick = 1847;
    c.observe(&s, &w);
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click); // still too far
    s.tick = 1857;
    s.dragon_phase = Some(6);
    s.entities[0].pos = site.head.center().add(Vec3::new(-2., 2., 1.));
    s.entities[1].pos = s.entities[0].pos.add(Vec3::new(1., 0., 0.));
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.uses, c.confirmed), (1, 0));
    for part in &mut s.entities {
        part.health = Some(165.);
    }
    w.set(site.foot, "air");
    w.set(site.head, "air");
    s.tick += 1;
    c.observe(&s, &w);
    assert_eq!((c.pre, c.first), (0, 1));
    assert!(c.within_window(&s, 1446 + 640));
    assert!(!c.within_window(&s, 1446 + 641));
}

#[test]
fn late_opening_needs_same_boss_clear_phase_intact_receipt_and_live_pick() {
    for reason in ["breath", "phase_gap", "changed", "late", "cloud", "bed", "pick", "moving_away"] {
        let (mut c, mut s, mut w, stage) = late_ground_bed();
        let site = c.site.unwrap();
        s.tick = 1857;
        s.dragon_phase = Some(6);
        s.entities[0].pos = site.head.center().add(Vec3::new(0., 4.1, 0.));
        s.entities[1].pos = s.entities[0].pos.add(Vec3::new(0., 1., 0.));
        match reason {
            "breath" => s.dragon_phase = Some(5),
            "phase_gap" => s.dragon_phase = None,
            "changed" => {
                s.entities[0].id += 4;
                s.entities[1].id += 4;
            }
            "late" => s.tick = 1446 + 481,
            "cloud" => s.entities.push(EntityInfo {
                id: 999, kind: "minecraft:area_effect_cloud".into(), alive: true, pos: s.pos,
                ..Default::default()
            }),
            "bed" => w.set(site.head, "air"),
            "pick" => s.crosshair = None,
            _ => s.entities[0].vel.y = 0.2,
        }
        c.observe(&s, &w);
        assert!(!c.tick(&s, &w, &stage).is_some_and(|i| i.use_click), "{reason}");
        assert_eq!((c.uses, c.confirmed), (0, 0));
    }
}

// D10 spent the last few ticks of descent+400 walking the checked turn.
// Mirror the recorded timing with a synthetic fixed jaw in use range.
fn late_first_turn() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut s, _, stage) = fixture();
    let w = podium();
    let old = Site {
        stand: BlockPos::new(1, 62, 0),
        foot: BlockPos::new(-2, 63, 2),
        head: BlockPos::new(-3, 63, 2),
        facing: "west",
    };
    for (i, kind) in ["boots", "leggings", "chestplate", "helmet"].iter().enumerate() {
        s.inventory[36 + i] = Some(Item::new(&format!("iron_{kind}"), 1));
    }
    s.pos = old.target();
    s.entities[0].pos = Vec3::new(5.5, 65.779, -4.3);
    s.entities[1].pos = Vec3::new(4.79, 65.779, -3.60);
    s.entities[1].width = 3.;
    s.entities[1].height = 3.;
    let mut c = Cycle {
        lab: true,
        site: Some(old),
        staging_since: Some(220),
        start: Some(983),
        descent: Some(1863),
        ..Default::default()
    };
    s.tick = 2237;
    s.dragon_phase = Some(6);
    c.observe(&s, &w);
    s.tick = 2258;
    s.dragon_phase = Some(7);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).is_none());
    assert!(!c.within_window(&s, 2264)); // preview alone does not extend it
    assert_eq!(c.approach(&s, &w).unwrap().0, "baritone.goto");
    let site = c.site.unwrap();
    assert_eq!(site.stand, BlockPos::new(0, 62, 1));
    assert!(!c.can_approach(&s));
    s.tick = 2281;
    s.pos = site.target();
    s.crosshair = None;
    (c, s, w, stage)
}

#[test]
fn committed_late_turn_can_finish_only_with_a_live_pick_and_receipt() {
    let (mut c, mut s, mut w, stage) = late_first_turn();
    let site = c.site.unwrap();
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    s.tick += 1;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    s.tick += 1;
    c.observe(&s, &w);
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!(c.placed, 0);
    for (pos, part) in [(site.foot, "foot"), (site.head, "head")] {
        w.set(pos, &format!("red_bed[facing={},part={part}]", site.facing));
    }
    s.inventory[0] = None;
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (1, 1, 0));
    s.tick += 9;
    c.observe(&s, &w);
    assert_eq!(c.status, Some("no_verified_hit"));
}

#[test]
fn interrupted_or_unsafe_late_turn_never_renews_the_opening() {
    for reason in ["late", "gap", "scan", "changed", "damage", "cloud", "far", "interrupted"] {
        let (mut c, mut s, w, stage) = late_first_turn();
        assert!(c.within_window(&s, 2318));
        assert!(!c.within_window(&s, 2319));
        match reason {
            "late" => s.tick = 2319,
            "gap" => s.dragon_phase = None,
            "scan" => s.dragon_phase = Some(6),
            "changed" => {
                s.entities[0].id += 4;
                s.entities[1].id += 4;
            }
            "damage" => s.hurt_time = 1,
            "cloud" => s.entities.push(EntityInfo {
                id: 999, kind: "minecraft:area_effect_cloud".into(), alive: true, pos: s.pos,
                ..Default::default()
            }),
            "far" => {
                for e in &mut s.entities {
                    e.pos.y += 4.;
                }
            }
            _ => c.interrupted(),
        }
        c.observe(&s, &w);
        assert!(c.turn_opening.is_none(), "{reason}");
        assert!(c.tick(&s, &w, &stage).is_none(), "{reason}");
        assert_eq!((c.uses, c.confirmed), (0, 0));
    }
}

// D17: the first explosion was verified at descent+369. Its replacement
// was already visible at +390. The scan began after the +400 deadline.
// Reuse the real podium pick and match both halves and remaining inventory.
fn late_replacement() -> (Cycle, Snapshot, GridWorld, Json) {
    let (mut c, mut s, w, stage) = late_ground_bed();
    let start = c.descent.unwrap();
    c.use_tick = start + 357;
    c.pre = 1;
    c.confirmed = 1;
    c.uses = 1;
    c.boss = Some(100);
    c.before = Some(200.);
    c.after = Some(167.24);
    c.phase = Some(3);
    c.spent = c.site;
    c.placing = Some(Placed {
        tick: start + 388,
        id: "minecraft:red_bed".into(),
        count: 5,
        confirmed: None,
    });
    for slot in 2..=4 {
        s.inventory[slot] = Some(Item::new("red_bed", 1));
    }
    s.tick = start + 390;
    for e in &mut s.entities {
        e.health = Some(170.24);
    }
    c.observe(&s, &w);
    assert_eq!((c.placed, c.uses, c.confirmed), (2, 1, 1));
    (c, s, w, stage)
}

#[test]
fn confirmed_replacement_survives_late_landing_and_rearms_on_the_same_growl() {
    let (mut c, mut s, mut w, stage) = late_replacement();
    let site = c.site.unwrap();
    let start = c.descent.unwrap();
    s.tick = start + 401;
    c.observe(&s, &w);
    assert!(c.within_window(&s, s.tick));
    assert!(!c.within_window(&s, s.tick + 4));
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);

    // Measured D17 geometry at +409 and +441. The scan is too far
    // away. A stationary growl then brings the neck within 4.2 blocks.
    s.tick = start + 409;
    s.dragon_phase = Some(6);
    s.entities[0].pos = Vec3::new(3.124, 64.849, 6.081);
    s.entities[1].pos = Vec3::new(2.818, 64.885, 5.130);
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    assert!(!aim.use_click);
    pick(&mut s, &w, aim);
    s.tick = start + 441;
    s.dragon_phase = Some(7);
    s.entities[0].pos = Vec3::new(-0.132, 65.084, 6.272);
    s.entities[1].pos = Vec3::new(0.064, 65.084, 5.291);
    c.observe(&s, &w);
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (2, 2, 1));

    // Synthetic hit receipt. A same-corner third placement can now be
    // prepared during the cooldown. Neither timing limit is renewed.
    for p in [site.foot, site.head] { w.set(p, "air"); }
    for e in &mut s.entities { e.health = Some(131.); }
    s.tick += 5;
    s.selected = 1;
    s.crosshair = None;
    c.observe(&s, &w);
    assert_eq!((c.pre, c.first, c.confirmed), (1, 1, 2));
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 1;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    s.inventory[1] = None;
    w.set(site.foot, "red_bed[facing=west,part=foot]");
    w.set(site.head, "red_bed[facing=west,part=head]");
    s.tick += 1;
    c.observe(&s, &w);
    let aim = c.tick(&s, &w, &stage).unwrap();
    pick(&mut s, &w, aim);
    s.tick += 3;
    assert!(!c.tick(&s, &w, &stage).unwrap().use_click);
    s.tick += 1;
    assert!(c.tick(&s, &w, &stage).unwrap().use_click);
    assert_eq!((c.placed, c.uses, c.confirmed), (3, 3, 2));
    assert!(!c.within_window(&s, start + 641));
}

#[test]
fn late_replacement_requires_verified_stock_identity_and_a_safe_unchanged_site() {
    for veto in ["removed", "stock", "late", "phase", "boss", "receipt", "hazard", "injured", "displaced"] {
        let (mut c, mut s, mut w, stage) = late_replacement();
        let site = c.site.unwrap();
        s.tick = c.descent.unwrap() + 401;
        s.entities[0].pos = site.head.center().add(Vec3::new(0., 2., 0.));
        s.entities[1].pos = s.entities[0].pos.add(Vec3::new(1., 0., 0.));
        match veto {
            "removed" => w.set(site.head, "air"),
            "stock" => s.inventory[1] = None,
            "late" => s.tick += 80,
            "phase" => s.dragon_phase = None,
            "boss" => { s.entities[0].id += 8; s.entities[1].id += 8; }
            "receipt" => c.placing.as_mut().unwrap().confirmed = Some(s.tick),
            "hazard" => c.bed_hazard = Some(("area_effect_cloud", s.tick)),
            "injured" => s.health = 8.,
            _ => s.pos.x += 1.,
        }
        c.observe(&s, &w);
        assert!(!c.tick(&s, &w, &stage).is_some_and(|v| v.use_click), "{veto}");
        assert_eq!((c.uses, c.confirmed), (1, 1));
    }
}
