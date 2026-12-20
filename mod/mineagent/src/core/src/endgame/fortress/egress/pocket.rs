//! Escape repeated Nether patrols by tracing the *connected* component.
//! The regular fixed-distance survey can miss a winding ramp, or keep
//! aiming at a distant island across a cliff. Flood results only nominate
//! targets. The ordinary route and one-tread checks still decide each move.
use super::*;
use std::cell::Cell;

fn clearance(w: &dyn BlockView, f: BlockPos, p: BlockPos) -> bool {
    dry(w, p) && (p.y == f.y || empty(w, if p.y < f.y { p.up().up() } else { f.up().up() }))
}

fn freshness(c: &Coverage, p: BlockPos) -> i64 {
    c.samples
        .iter()
        .map(|q| q.dist_sqr(p))
        .min()
        .unwrap_or(0)
        .min(24 * 24)
}

#[derive(Default)]
struct Survey {
    land: Vec<(i64, BlockPos)>,
    walls: Vec<(i64, BlockPos, i32, i32)>,
    ledges: Vec<(i64, BlockPos, i32, i32)>,
}

fn survey(c: &Coverage, w: &dyn BlockView, f: BlockPos) -> Survey {
    let mut out = Survey::default();
    let mut seen = BTreeSet::from([f]);
    let mut queue = VecDeque::from([(f, 0)]);
    while let Some((p, n)) = queue.pop_front() {
        if n >= 8 {
            let fresh = freshness(c, p);
            if fresh >= 64 {
                out.land.push((fresh - n as i64, p));
            }
        }
        if n >= 34 || seen.len() >= 448 {
            continue;
        }
        for (x, z) in DIRS {
            let q = p.offset(x, 0, z);
            if seen.contains(&q) {
                continue;
            }
            if let Some(cell) = [q, q.up(), q.down()]
                .into_iter()
                .find(|&v| clearance(w, p, v))
            {
                if seen.insert(cell) {
                    queue.push_back((cell, n + 1));
                }
            } else if n <= 15
                && w.block(q)
                    .is_some_and(|b| matches!(b.id.as_str(), "netherrack" | "soul_soil"))
            {
                // Nearby rim facing away from the established trail.
                let score = freshness(c, p.offset(12 * x, 0, 12 * z)) - 4 * n as i64;
                out.walls.push((score, p, x, z));
            } else if n <= 20 && empty(w, q) && empty(w, q.down()) {
                // Only look below a real rim. Blind holes and floating
                // islands never become editable travel targets.
                for drop in 2..=9 {
                    let below = q.offset(0, -drop, 0);
                    if !empty(w, below) {
                        break;
                    }
                    if natural(w, below) {
                        let score = drop as i64 * 12 - n as i64;
                        out.ledges.push((score, p, x, z));
                        break;
                    }
                }
            }
        }
    }
    out.land.sort_unstable_by(|a, b| b.cmp(a));
    out.walls.sort_unstable_by(|a, b| b.cmp(a));
    out.ledges.sort_unstable_by(|a, b| b.cmp(a));
    out
}

// The last TWO cells and a side pad must already be walkable. Do not
// chase speculative caves or dig chunks that have not been observed.
// A step may rise once per cell until the level of the new shelf.
fn passage(
    c: &Coverage,
    s: &Snapshot,
    w: &dyn BlockView,
    base: BlockPos,
    x: i32,
    z: i32,
) -> Option<Vec<BlockPos>> {
    if !dry_cell(w, base) || !margin(w, base) {
        return None;
    }
    for depth in 2..=12 {
        for rise in 0..=depth.min(6) {
            let end = base.offset((depth + 1) * x, rise, (depth + 1) * z);
            let far = end.offset(x, 0, z);
            if !dry_cell(w, end)
                || !dry_cell(w, far)
                || freshness(c, far) < 64
                || near_piglin(s, far, true)
                || exposed(s, far)
            {
                continue;
            }
            let mut path: Vec<_> = (0..=depth)
                .map(|i| base.offset(i * x, i.min(rise), i * z))
                .collect();
            path.extend([end, far]);
            if !valid(s, w, &path) {
                continue;
            }
            // Open routes belong to the ordinary survey, never to the
            // per-tread excavation controller.
            if !path[1..=depth as usize]
                .iter()
                .any(|&p| !empty(w, p) || !empty(w, p.up()))
            {
                continue;
            }
            return Some(path);
        }
    }
    None
}

// Start back from the rim, never by breaking the block supporting the
// player. The last cut can be in the lip itself or a projecting lower
// shelf. Every tread is supported before the first swing.
fn descent(
    c: &Coverage,
    s: &Snapshot,
    w: &dyn BlockView,
    lip: BlockPos,
    x: i32,
    z: i32,
) -> Option<Vec<BlockPos>> {
    for beyond in [1, 2] {
        for drop in 2..=9 {
            let end = lip.offset(beyond * x, -drop, beyond * z);
            let far = end.offset(x, 0, z);
            if !dry_cell(w, end)
                || !dry_cell(w, far)
                || !dry_cell(w, far.offset(x, 0, z))
                || exposed(s, far)
                || near_piglin(s, far, true)
                || c.samples
                    .iter()
                    .any(|q| q.y.abs_diff(far.y) <= 3 && q.dist_sqr(far) < 64)
            {
                continue;
            }
            for depth in [drop, drop + 1, drop - 1] {
                if !(2..=8).contains(&depth) {
                    continue;
                }
                let base = end.offset(-(depth + 1) * x, depth, -(depth + 1) * z);
                if !dry_cell(w, base) || base.dist_sqr(s.feet()) > 16 * 16 {
                    continue;
                }
                let mut path: Vec<_> = (0..=depth).map(|i| base.offset(i * x, -i, i * z)).collect();
                path.extend([end, far]);
                if valid(s, w, &path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

impl Endgame {
    pub(in crate::endgame) fn spent_pocket(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<Step> {
        let c = &mut self.nether_coverage;
        if c.retraced < 2
            || c.samples.len() < 6
            || s.tick < c.next_pocket
            || self.cliff.pending()
            || !s.on_ground
            || !s.in_world
            || s.dead
            || s.creative
            || s.health < 14.
            || s.food < 12
            || s.using_item
            || s.screen_open
            || s.on_fire
            || s.in_lava
            || s.in_water
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
        {
            return None;
        }
        c.next_pocket = s.tick.saturating_add(80);
        let phase = c.pocket_phase;
        c.pocket_phase = c.pocket_phase.wrapping_add(1);
        let probe = frontier::Probe(w, Cell::new(0));
        let f = travel_origin(s, &probe);
        let survey = survey(c, &probe, f);
        // Spread failed candidates across different parts of the rim.
        let mut tried = Vec::new();
        for (_, q) in survey.land.iter().copied() {
            if tried.iter().any(|&p| q.dist_sqr(p) < 25) {
                continue;
            }
            tried.push(q);
            if tried.len() >= 12 {
                break;
            }
        }
        if !tried.is_empty() {
            let start = phase.wrapping_mul(3) % tried.len();
            tried.rotate_left(start);
        }
        for target in tried.into_iter().take(3) {
            if let Some((stop, step)) = frontier::route(s, &probe, target) {
                if stop != target {
                    c.pending = Some((stop, target, s.tick));
                }
                self.visit(stop);
                self.last_survey = Some(stop);
                self.survey_origin = Some(f);
                return Some(step);
            }
        }
        // Only a fresh solo credits campaign with explicit exploration
        // and break permissions enables this controller. next() clears
        // its queued treads as soon as any permission is withdrawn.
        if !self.cliff_enabled || !ready(s) || f != s.feet() {
            return None;
        }
        let mut ledges = survey.ledges;
        if !ledges.is_empty() {
            let start = phase.wrapping_mul(8) % ledges.len();
            ledges.rotate_left(start);
            for (_, lip, x, z) in ledges.into_iter().take(8) {
                let Some(path) = descent(c, s, &probe, lip, x, z) else {
                    continue;
                };
                let base = path[0];
                if base != f && outbound_leg(s, &probe, base).is_none() {
                    continue;
                }
                self.cliff.active = Some(path);
                self.cliff.issued = None;
                return self.cliff.dispatch(s, w);
            }
        }
        let mut walls = survey.walls;
        if walls.is_empty() {
            return None;
        }
        let start = phase.wrapping_mul(8) % walls.len();
        walls.rotate_left(start);
        for (_, base, x, z) in walls.into_iter().take(8) {
            let Some(path) = passage(c, s, &probe, base, x, z) else {
                continue;
            };
            if base != f && outbound_leg(s, &probe, base).is_none() {
                continue;
            }
            self.cliff.active = Some(path);
            self.cliff.issued = None;
            return self.cliff.dispatch(s, w);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::GridWorld,
        snapshot::{EntityInfo, Item},
    };

    fn pocket(dx: i32, dz: i32) -> (Snapshot, GridWorld, Endgame) {
        let f = BlockPos::new(-32, 65, 21);
        let mut w = GridWorld::flat();
        w.ground = 32;
        let mut s = Snapshot {
            pos: f.bottom_center(),
            dimension: "minecraft:the_nether".into(),
            in_world: true,
            integrated: true,
            on_ground: true,
            health: 20.,
            food: 20,
            inventory: vec![Some(Item::new("iron_pickaxe", 1))],
            ..Default::default()
        };
        let mut e = Endgame {
            cliff_enabled: true,
            ..Default::default()
        };
        for i in -28..=0 {
            w.set(f.offset(i * dx, -1, i * dz), "netherrack");
        }
        for i in [-25, -20, -15, -10, -5, 0, -5, 0] {
            s.pos = f.offset(i * dx, 0, i * dz).bottom_center();
            s.tick += 26;
            e.nether_coverage.record(&s, &w);
        }
        assert_eq!(e.nether_coverage.retraced, 2);
        (s, w, e)
    }

    #[test]
    fn inside_turn_then_off_axis_gallery_beats_an_unreachable_island() {
        for (dx, dz) in DIRS {
            let (s, mut w, mut e) = pocket(dx, dz);
            let f = s.feet();
            let at = |i, j| f.offset(dx * i - dz * j, 0, dz * i + dx * j);
            for i in 1..=5 {
                w.set(at(i, 0).down(), "netherrack");
            }
            for j in 1..=16 {
                w.set(at(5, j).down(), "netherrack");
            }
            // A solid inside corner forces the turn to remain cardinal.
            // The ordinary A* may otherwise diagonal over the adjacent void.
            for y in 0..=2 {
                w.set(at(4, 1).offset(0, y, 0), "basalt");
            }
            for i in 9..=15 {
                w.set(at(i, 0).down(), "netherrack");
            }
            e.cliff_enabled = false;
            let (tool, args) = e.spent_pocket(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            let target = e.last_survey.unwrap();
            assert!((8..=14).any(|j| target == at(5, j)));
            for key in [
                "allowBreak",
                "allowPlace",
                "allowWater",
                "allowSprint",
                "allowParkour",
            ] {
                assert_eq!(args.b(key), Some(false));
            }
            assert!(!e.cliff.pending());
        }
    }

    fn wall(dx: i32, dz: i32) -> (Snapshot, GridWorld, Endgame) {
        let (s, mut w, e) = pocket(dx, dz);
        let f = s.feet();
        for i in 1..=9 {
            for y in -1..=if i <= 7 { 3 } else { -1 } {
                w.set(f.offset(i * dx, y, i * dz), "netherrack");
            }
        }
        w.set(f.offset(8 * dx + dz, -1, 8 * dz - dx), "netherrack");
        (s, w, e)
    }

    #[test]
    fn each_cut_is_local_rechecked_and_leaves_a_no_edit_return() {
        for (x, z) in DIRS {
            let (mut s, mut w, mut e) = wall(x, z);
            let f = s.feet();
            let mut broken = 0;
            for i in 1..=9 {
                let (_, args) = if i == 1 {
                    e.spent_pocket(&s, &w)
                } else {
                    e.cliff.dispatch(&s, &w)
                }
                .unwrap();
                let next = f.offset(i * x, 0, i * z);
                assert_eq!(args.b("netherCut"), Some(true));
                assert_eq!(args.b("allowBreak"), Some(i <= 7));
                assert_eq!(args.b("allowPlace"), Some(false));
                let m = e.nether_move(&s, next).unwrap();
                assert!(m.place.is_none());
                for q in m.breaks {
                    assert!(q == next || q == next.up());
                    broken += 1;
                    w.set(q, "air");
                }
                s.tick += 25;
                assert!(e.nether_move(&s, next).is_none());
                s.pos = next.bottom_center();
                assert!(nether_leg(&s, &w, f, false).is_some());
            }
            assert_eq!(broken, 14);
            assert!(e.cliff.landed(&s, &w).is_none());
            assert!(!e.cliff.pending());
        }
    }

    #[test]
    fn rejects_unseen_landings_fluid_pockets_and_patrols_even_after_commitment() {
        for (pos, name) in [
            ((4, -1, 0), "air"),
            ((4, 1, 1), "lava"),
            ((6, 2, 0), "gravel"),
            ((3, 1, 0), "nether_gold_ore"),
            ((9, -1, 0), "air"),
            ((8, -1, -1), "air"),
        ] {
            let (s, mut w, mut e) = wall(1, 0);
            let mut prior = e.cliff;
            prior.active = passage(&e.nether_coverage, &s, &w, s.feet(), 1, 0);
            assert!(prior.pending());
            e.cliff = Egress::default();
            w.set(s.feet().offset(pos.0, pos.1, pos.2), name);
            assert!(e.spent_pocket(&s, &w).is_none(), "{pos:?} {name}");
            assert!(prior.dispatch(&s, &w).is_none(), "{pos:?} {name}");
            assert!(!prior.pending());
        }
        let (mut s, w, mut e) = wall(1, 0);
        assert!(e.spent_pocket(&s, &w).is_some());
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            kind: "minecraft:piglin".into(),
            pos: s.feet().offset(25, 0, 0).center(),
            ..Default::default()
        });
        s.tick += 1;
        assert!(e.cliff.dispatch(&s, &w).is_none());
        assert!(!e.cliff.pending());
    }

    #[test]
    fn campaign_authorization_is_required_for_every_cut() {
        for key in ["netherEgress", "freshWorld", "allowBreak"] {
            let (mut s, w, mut e) = wall(1, 0);
            assert!(e.spent_pocket(&s, &w).is_some());
            let plan = Json::obj()
                .with("kind", "fortress")
                .with("netherEgress", true)
                .with("freshWorld", true)
                .with("allowBreak", true)
                .with(key, false);
            s.tick += 1;
            let step = e.next(&s, &w, &plan);
            assert!(!e.cliff.pending());
            assert!(step.is_none_or(|(_, j)| j.b("netherCut") != Some(true)));
            assert!(e.nether_move(&s, s.feet().offset(1, 0, 0)).is_none());
        }
    }

    #[test]
    fn repeat_polls_and_a_fresh_corridor_do_not_qualify_as_a_loop() {
        let (mut s, mut w, mut e) = pocket(0, 1);
        let f = s.feet();
        for i in 1..=12 {
            w.set(f.offset(0, -1, i), "netherrack");
        }
        for i in [5, 10, 10, 10] {
            s.pos = f.offset(0, 0, i).bottom_center();
            e.nether_coverage.record(&s, &w);
            assert_eq!(e.nether_coverage.retraced, 0);
        }
        assert!(e.spent_pocket(&s, &w).is_none());
    }

    // Translated cross-section from the interrupted fortress survey.
    // A one-block lip and a lower projection mean that a ray to the
    // nearest visible floor would ask for a six-block fall.
    fn terraces(x: i32, z: i32) -> (Snapshot, GridWorld, Endgame) {
        let (s, mut w, e) = pocket(x, z);
        let f = s.feet();
        for (i, top) in [-1, -1, -1, -1, -1, -1, -1, -2, -8, -9, -9, -9]
            .into_iter()
            .enumerate()
        {
            for y in -9..=top {
                w.set(f.offset(i as i32 * x, y, i as i32 * z), "netherrack");
            }
        }
        w.set(f.offset(9 * x + z, -9, 9 * z - x), "netherrack");
        (s, w, e)
    }

    #[test]
    fn lower_shelf_replay_leaves_a_verified_stair_and_no_large_fall() {
        for (x, z) in DIRS {
            let (mut s, mut w, mut e) = terraces(x, z);
            let f = s.feet();
            for i in 1..=10 {
                let (_, args) = if i == 1 {
                    e.spent_pocket(&s, &w)
                } else {
                    e.cliff.dispatch(&s, &w)
                }
                .unwrap();
                let next = f.offset(i * x, -i.min(8), i * z);
                let m = e.nether_move(&s, next).unwrap();
                assert_eq!(args.i("maxFall"), Some(1));
                assert_eq!(
                    m.kind,
                    if i <= 8 {
                        MoveKind::Descend
                    } else {
                        MoveKind::Traverse
                    }
                );
                assert_eq!(args.b("allowBreak"), Some(i <= 8));
                for q in m.breaks {
                    assert!([next, next.up(), next.up().up()].contains(&q));
                    assert_eq!(w.block(q).unwrap().id, "netherrack");
                    w.set(q, "air");
                }
                s.pos = next.bottom_center();
                s.tick += 25;
                assert!(dry_cell(&w, next));
                assert!(
                    nether_leg(&s, &w, f, false).is_some(),
                    "return missing after {i}"
                );
            }
            assert!(e.cliff.landed(&s, &w).is_none());
            assert!(!e.cliff.pending());
        }
    }

    #[test]
    fn lower_shelf_needs_every_support_and_safe_return_headroom() {
        for (offset, block) in [
            ((4, -5, 0), "air"),
            ((5, -4, 1), "lava"),
            ((8, -6, 0), "gravel"),
            ((9, -9, -1), "air"),
            ((10, -8, 0), "fire"),
            ((4, -4, 0), "nether_gold_ore"),
        ] {
            let (s, mut w, mut e) = terraces(1, 0);
            w.set(s.feet().offset(offset.0, offset.1, offset.2), block);
            assert!(e.spent_pocket(&s, &w).is_none(), "{offset:?} {block}");
            assert!(!e.cliff.pending());
        }
    }
}
