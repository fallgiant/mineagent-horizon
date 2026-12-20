//! Escape a dead-end Nether ledge by cutting a short, reversible stair
//! or level passage to confirmed land. Never commit a blind heading into rock.
mod pocket;
use super::*;
use crate::path::{Move, MoveKind, PathContext};
use std::collections::{BTreeSet, VecDeque};

const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

#[derive(Default)]
pub(in crate::endgame) struct Egress {
    active: Option<Vec<BlockPos>>,
    checked: Option<(u64, Move)>,
    last_scan: Option<(BlockPos, u64)>,
    issued: Option<(BlockPos, u8)>,
}

fn ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.on_ground
        && !s.screen_open
        && s.dimension.trim_start_matches("minecraft:") == "the_nether"
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.using_item
        && s.menu.is_none()
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.health >= 16.
        && s.food >= 14
        && s.damage_taken == 0.
        && s.hurt_time == 0
        && s.pos.is_finite()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
        && s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short().ends_with("_pickaxe") && i.durability_left().is_some_and(|d| d > 32))
}

fn natural(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.falls
            && !b.dangerous
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && matches!(
                b.id.as_str(),
                "netherrack"
                    | "soul_soil"
                    | "basalt"
                    | "blackstone"
                    | "crimson_nylium"
                    | "warped_nylium"
            )
    })
}
fn empty(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.is_air() && b.fluid == Fluid::None)
}
fn dry_cell(w: &dyn BlockView, p: BlockPos) -> bool {
    natural(w, p) && empty(w, p) && empty(w, p.up())
}
fn clean(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        !b.falls
            && !b.dangerous
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && !matches!(b.id.as_str(), "nether_portal" | "void_air")
    })
}
fn margin(w: &dyn BlockView, p: BlockPos) -> bool {
    DIRS.into_iter()
        .all(|(x, z)| (-1..=1).all(|y| clean(w, p.offset(x, y, z))))
}
fn cuttable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.is_air()
            || matches!(b.id.as_str(), "netherrack" | "soul_soil")
                && b.full()
                && b.standable()
                && b.fluid == Fluid::None
                && !b.falls
                && !b.dangerous
                && !b.unsafe_floor
                && b.breakable()
                && !b.avoid_break
    }) && clean(w, p.up())
        && DIRS.into_iter().all(|(x, z)| clean(w, p.offset(x, 0, z)))
}

// The last two cells are unedited land. A second lane at the landing
// gives room to turn. The lower tread has three clear cells for a jump
// in either direction, with only netherrack or full, stable soul soil in the sweep.
fn valid(s: &Snapshot, w: &dyn BlockView, path: &[BlockPos]) -> bool {
    let n = path.len();
    if n < 5 || !dry_cell(w, path[0]) || !dry_cell(w, path[n - 1]) || !dry_cell(w, path[n - 2]) {
        return false;
    }
    let end = path[n - 2];
    let dx = path[n - 1].x - end.x;
    let dz = path[n - 1].z - end.z;
    if ![-1, 1]
        .into_iter()
        .any(|k| dry_cell(w, end.offset(k * dz, 0, k * dx)))
    {
        return false;
    }
    for (i, &p) in path.iter().enumerate() {
        if !natural(w, p)
            || !margin(w, p)
            || near_piglin(s, p, false)
            || s.entities.iter().any(|e| {
                e.alive
                    && e.short_kind() != "item"
                    && e.pos.distance_sqr(p.center())
                        < if e.hostile || e.targeting_me || e.fuse_lit {
                            144.
                        } else {
                            4.
                        }
            })
        {
            return false;
        }
        // The final lower tread also needs a third clear cell for
        // the jump back up, even though the next step is level.
        let headroom = i < n - 3 || i > 0 && p.y < path[i - 1].y;
        if i < n - 2
            && (!cuttable(w, p) || !cuttable(w, p.up()) || headroom && !cuttable(w, p.up().up()))
        {
            return false;
        }
    }
    true
}

fn find(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<BlockPos>> {
    let mut queue = VecDeque::from([(s.feet(), 0)]);
    let mut seen = BTreeSet::from([s.feet()]);
    let mut choices = Vec::new();
    while let Some((base, depth)) = queue.pop_front() {
        for (dx, dz) in DIRS {
            if depth < 12 && seen.len() < 56 {
                for dy in [0, 1, -1] {
                    let next = base.offset(dx, dy, dz);
                    if seen.contains(&next)
                        || !dry_cell(w, next)
                        || dy != 0
                            && !empty(
                                w,
                                if dy > 0 {
                                    base.up().up()
                                } else {
                                    next.up().up()
                                },
                            )
                        || !margin(w, next)
                    {
                        continue;
                    }
                    seen.insert(next);
                    queue.push_back((next, depth + 1));
                    break;
                }
            }
            // Reject air and gaps before the more expensive safety proof.
            let mut path = vec![base];
            for i in 1..=8 {
                let p = base.offset(dx * i, i, dz * i);
                if !natural(w, p) {
                    break;
                }
                path.push(p);
                if i < 2 {
                    continue;
                }
                let landing = p.offset(dx, 0, dz);
                if !dry_cell(w, landing) {
                    continue;
                }
                let mut candidate = path.clone();
                candidate.extend([landing, landing.offset(dx, 0, dz)]);
                if !dry_cell(w, *candidate.last().unwrap()) {
                    continue;
                }
                let cuts = path
                    .iter()
                    .enumerate()
                    .map(|(j, &q)| {
                        (0..=if j + 1 < path.len() { 2 } else { 1 })
                            .filter(|&y| !empty(w, q.offset(0, y, 0)))
                            .count()
                    })
                    .sum::<usize>();
                // A previous climb remains useful after a reload. Require
                // three rises for a fully open path, not a normal short slope.
                if cuts > 0 || i >= 3 {
                    choices.push((cuts * 3 + depth + i as usize, depth, candidate));
                }
            }
        }
    }
    choices.sort_unstable();
    choices
        .into_iter()
        .take(8)
        .map(|(_, _, p)| p)
        .find(|p| valid(s, w, p) && (s.feet() == p[0] || outbound_leg(s, w, p[0]).is_some()))
}

impl Egress {
    // A higher-priority job can take control the moment we step onto
    // the first shelf cell. Never send it back to the lower stair foot.
    pub(in crate::endgame) fn landed(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<BlockPos> {
        let path = self.active.as_ref()?;
        let end = path[path.len() - 2];
        let p = s.feet();
        if !s.on_ground
            || !s.in_world
            || s.dead
            || p.y < end.y
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !self.issued.is_some_and(|(q, _)| path.contains(&q))
            || (p != *path.last()? && (path.contains(&p) || p.dist_sqr(end) > 144))
            || !dry_cell(w, p)
        {
            return None;
        }
        let lower = (path[0].y < end.y).then_some(path[path.len() - 4]);
        self.active = None;
        self.issued = None;
        self.checked = None;
        self.last_scan = Some((p, s.tick));
        lower
    }
    pub(in crate::endgame) fn pending(&self) -> bool {
        self.active.is_some()
    }
    pub(in crate::endgame) fn dispatch(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.checked = None;
        if !ready(s) {
            return None;
        }
        let f = s.feet();
        let path = if let Some(active) = self.active.take() {
            if self
                .issued
                .is_some_and(|(p, _)| active.contains(&p) && !active.contains(&f))
                || !valid(s, w, &active)
            {
                return None;
            }
            active
        } else {
            if self
                .last_scan
                .is_some_and(|(at, t)| f.dist_sqr(at) < 9 && s.tick.saturating_sub(t) < 80)
            {
                return None;
            }
            self.last_scan = Some((f, s.tick));
            find(s, w)?
        };
        let tries = self
            .issued
            .filter(|&(p, _)| p == f)
            .map_or(1, |(_, n)| n.saturating_add(1));
        if tries > 3 {
            self.last_scan = Some((f, s.tick));
            self.issued = None;
            return None;
        }
        let step = if let Some(i) = path.iter().position(|&p| p == f) {
            let to = *path.get(i + 1)?;
            let cost = |b: &crate::blocks::BlockInfo| crate::inventory::route_break_ticks(s, b);
            let mut ctx = PathContext::new(w, &cost);
            ctx.allow_place = false;
            ctx.allow_break = true;
            ctx.allow_sprint = false;
            ctx.allow_water = false;
            ctx.allow_parkour = false;
            ctx.max_fall = 1;
            let mut moves = Vec::new();
            ctx.neighbours(f, &mut moves);
            let m = moves.into_iter().find(|m| {
                m.to == to
                    && m.place.is_none()
                    && matches!(m.kind, MoveKind::Ascend | MoveKind::Traverse | MoveKind::Descend)
                    && m.breaks.iter().all(|&q| {
                        let overhead = if m.kind == MoveKind::Descend { to } else { f };
                        (q == overhead.up().up() || q == to || q == to.up()) && cuttable(w, q)
                    })
            })?;
            let mut step = travel(to);
            step.1.set("netherCut", true);
            step.1.set("allowSprint", false);
            step.1.set("allowBreak", !m.breaks.is_empty());
            self.checked = Some((s.tick, m));
            step
        } else {
            outbound_leg(s, w, path[0])?
        };
        self.active = Some(path);
        self.issued = Some((f, tries));
        Some(step)
    }
    pub(in crate::endgame) fn checked(&self, s: &Snapshot, to: BlockPos) -> Option<Move> {
        let (tick, m) = self.checked.as_ref()?;
        (*tick == s.tick && m.from == s.feet() && m.to == to).then(|| m.clone())
    }
}

pub(in crate::endgame) fn cornered(w: &dyn BlockView, p: BlockPos) -> bool {
    DIRS.into_iter()
        .filter(|&(x, z)| {
            [0, 1, -1]
                .into_iter()
                .any(|y| dry_cell(w, p.offset(x, y, z)))
        })
        .take(2)
        .count()
        < 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim::GridWorld, snapshot::Item};

    fn target_cell(j: &Json) -> BlockPos {
        BlockPos::new(
            j.i("x").unwrap() as i32,
            j.i("y").unwrap() as i32,
            j.i("z").unwrap() as i32,
        )
    }

    fn cliff(dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos) {
        let mut w = GridWorld::flat();
        w.ground = 32;
        let foot = BlockPos::new(0, 60, 0);
        // A two-level descending ledge ends eight blocks beyond the
        // only climb. The first ascending step has a low ceiling.
        for n in 0..=8 {
            let dy = if n >= 6 {
                -2
            } else if n >= 2 {
                -1
            } else {
                0
            };
            let q = foot.offset(n * dz, dy, -n * dx);
            w.set(q.down(), "netherrack");
            w.set(q.offset(0, 3, 0), "netherrack");
        }
        for n in 1..=5 {
            for y in 0..=if n == 5 { 5 } else { 6 } {
                w.set(foot.offset(dx * n, y, dz * n), "netherrack");
            }
        }
        w.set(foot.offset(dx, 1, dz), "air");
        for n in 6..=7 {
            for side in [-1, 0] {
                w.set(
                    foot.offset(dx * n + side * dz, 4, dz * n - side * dx),
                    "netherrack",
                );
            }
        }
        let s = Snapshot {
            pos: foot.offset(8 * dz, -2, -8 * dx).bottom_center(),
            dimension: "minecraft:the_nether".into(),
            in_world: true,
            integrated: true,
            on_ground: true,
            health: 20.,
            food: 20,
            inventory: vec![Some(Item::new("iron_pickaxe", 1))],
            ..Default::default()
        };
        (s, w, foot)
    }
    #[test]
    fn dead_end_finds_graded_exit_then_reverses_without_a_single_extra_cut() {
        for (dx, dz) in DIRS {
            let (mut s, mut w, foot) = cliff(dx, dz);
            let mut policy = Endgame::default();
            let plan = Json::obj()
                .with("kind", "fortress")
                .with("freshWorld", true)
                .with("netherEgress", true)
                .with("allowBreak", true);
            assert!(cornered(&w, s.feet()));
            let (_, approach) = policy.next(&s, &w, &plan).unwrap();
            assert_eq!(target_cell(&approach), foot);
            assert_eq!(approach.b("allowBreak"), Some(false));
            s.pos = foot.bottom_center();
            let mut count = 0;
            for i in 1..=7 {
                s.tick += 30;
                let (_, args) = policy.next(&s, &w, &plan).unwrap();
                let target = foot.offset(i * dx, i.min(5), i * dz);
                assert_eq!(target_cell(&args), target);
                assert_eq!(args.b("netherCut"), Some(true));
                let m = policy.nether_move(&s, target).unwrap();
                for cut in m.breaks {
                    assert_eq!(w.block(cut).unwrap().id, "netherrack");
                    assert_ne!(cut, s.feet().down());
                    count += 1;
                    w.set(cut, "air");
                }
                s.pos = target.bottom_center();
                assert!(dry_cell(&w, target));
            }
            assert!(count > 0);
            assert!(nether_leg(&s, &w, foot, false).is_some());
        }
    }
    #[test]
    fn loaded_open_stair_releases_after_an_upper_shelf_gold_detour() {
        for (dx, dz) in DIRS {
            let (mut s, mut w, foot) = cliff(dx, dz);
            // Already mined on a prior run, with a new controller at the
            // lower ledge four blocks away and one level down.
            for n in 1..=5 {
                for h in 0..=if n < 5 { 2 } else { 1 } {
                    w.set(foot.offset(n * dx, n + h, n * dz), "air");
                }
            }
            s.pos = foot.offset(4 * dz, -1, -4 * dx).bottom_center();
            let mut state = Egress::default();
            let (_, a) = state.dispatch(&s, &w).unwrap();
            assert_eq!(target_cell(&a), foot);
            s.pos = foot.bottom_center();
            for n in 1..=6 {
                s.tick += 10;
                let (_, a) = state.dispatch(&s, &w).unwrap();
                assert_eq!(a.b("allowBreak"), Some(false));
                let target = foot.offset(n * dx, n.min(5), n * dz);
                assert_eq!(target_cell(&a), target);
                s.pos = target.bottom_center();
            }
            s.pos = foot.offset(6 * dx - dz, 5, 6 * dz + dx).bottom_center();
            assert!(state.landed(&s, &w).is_some());
            assert!(!state.pending());
            assert!(state.dispatch(&s, &w).is_none());
            assert!(nether_leg(&s, &w, foot, false).is_some());
        }
    }
    #[test]
    fn rechecks_the_entire_exit_before_each_step() {
        let (mut s, w, foot) = cliff(0, 1);
        let mut state = Egress::default();
        assert!(state.dispatch(&s, &w).is_some());
        s.pos = foot.bottom_center();
        for (p, id) in [
            (foot.offset(1, 4, 3), "lava"),
            (foot.offset(0, 5, 5), "nether_gold_ore"),
            (foot.offset(0, 4, 7), "air"),
            (foot.offset(0, 4, 5), "gravel"),
            (foot.offset(0, 4, 3), "obsidian"),
        ] {
            let mut damaged = w.clone();
            damaged.set(p, id);
            assert!(!valid(&s, &damaged, state.active.as_ref().unwrap()), "{id}");
        }
        let mut order = Json::obj()
            .with("kind", "fortress")
            .with("freshWorld", true)
            .with("netherEgress", true)
            .with("allowBreak", true);
        for key in ["allowBreak", "netherEgress", "freshWorld"] {
            order.set(key, false);
            let mut policy = Endgame::default();
            policy.next(&s, &w, &order);
            assert!(!policy.cliff.pending());
            order.set(key, true);
        }
        let mut damaged = w.clone();
        damaged.set(foot.offset(1, 4, 3), "lava");
        assert!(state.dispatch(&s, &damaged).is_none());
        assert!(!state.pending());
    }

    #[test]
    fn soil_shelf_replay_cuts_only_three_blocks_and_preserves_the_return() {
        // Translated crop of the stranded shelf. Each column starts one below
        // our feet. The top three air cells come from a separate air scan.
        let rows = [
            "s.......... ss......... ss......... sss........ nTTT....... nnnnTTT.... nnnnnTTT...",
            "s.......... s.......... ss......... TTT........ nTTT....... nnnnTTT.... nnnnnTTT...",
            "s.......... T.......... TT......... TTT........ qnTTT...... qqnnnTTT... nnnnnTTT...",
            "T.......... T.......... TT......... nTTT....... qqnnnTTT... qqnnnTTT... qnnnnTTT...",
            "T.......... T.......... TT......... nnnnTTT.... nnnnnTTT... qnnnnTTT... qnnnnTTT...",
            "........... ........... nnnnnTTT... TTTnnTTT... TTTnnTTT... nnnnnTTT... nnnnnTTT...",
            "sss........ nnnnTTT.... nnnnnTTT... nnnnnTTT... nnnnTTTT... nnnnnTTT... nnnnnTTT...",
            "nnnnnsss... nnnnnsss... nnnnTTTT... nnnnnTTT... nnnnTTTT... nnnnTTTT... nnnnTTTT...",
            "nnnnnsss... nnnnssss... nnnnssss... nnnnssss... nnnnTTTT... nnnnTTTT... nnnnTTTT...",
        ];
        let (mut s, _, _) = cliff(0, 1);
        let mut w = GridWorld::flat();
        w.ground = 90; // no open exits beyond the surveyed crop
        let base = BlockPos::new(0, 66, 0);
        s.pos = crate::geom::Vec3::new(0.99028, 66., 0.50005);
        s.health = 19.08;
        s.food = 17;
        s.inventory = vec![Some(Item::new("diamond_pickaxe", 1))];
        for (z, row) in rows.iter().enumerate() {
            for (x, col) in row.split_ascii_whitespace().enumerate() {
                for (y, id) in col.bytes().enumerate() {
                    w.set(
                        base.offset(x as i32, y as i32 - 1, z as i32 - 4),
                        match id {
                            b'T' => "soul_soil",
                            b's' => "soul_sand",
                            b'q' => "nether_quartz_ore",
                            b'n' => "netherrack",
                            b'.' => "air",
                            _ => unreachable!(),
                        },
                    );
                }
            }
        }
        let mut state = Egress::default();
        let (_, approach) = state.dispatch(&s, &w).expect("reachable stair foot");
        assert_eq!(approach.b("allowBreak"), Some(false));
        s.pos = target_cell(&approach).bottom_center();
        let path = state.active.clone().unwrap();
        let crest = base.offset(4, 7, 3);
        assert_eq!(path.last(), Some(&crest));
        for (cell, id) in [
            (base.offset(4, 5, -1), "soul_sand"),
            (base.offset(4, 6, 0), "nether_quartz_ore"),
            (base.offset(5, 6, -1), "lava"),
            (base.offset(4, 7, -1), "gravel"),
        ] {
            let mut changed = w.clone();
            changed.set(cell, id);
            assert!(!valid(&s, &changed, &path), "{id}");
        }
        let mut cuts = BTreeSet::new();
        for &next in &path[1..] {
            s.tick += 30;
            let (_, step) = state.dispatch(&s, &w).unwrap();
            assert_eq!(target_cell(&step), next);
            let m = state.checked(&s, next).unwrap();
            for q in m.breaks {
                assert_eq!(w.block(q).unwrap().id, "soul_soil");
                assert!(cuts.insert(q));
                w.set(q, "air");
            }
            s.pos = next.bottom_center();
            assert!(dry_cell(&w, next));
        }
        assert_eq!(
            cuts,
            BTreeSet::from([
                base.offset(4, 5, -1),
                base.offset(4, 6, -1),
                base.offset(4, 6, 0)
            ])
        );
        assert!(state.landed(&s, &w).is_some());
        assert!(nether_leg(&s, &w, base, false).is_some());
    }
}
