//! Series 7 travelled over 1,200 blocks for first wood and finished near
//! spawn. Replay complete planner handoffs, not movement physics or harvesting.
use super::*;
use crate::{
    blocks::{BlockInfo, classify},
    sim::{GridWorld, Sim},
};
use std::cell::Cell;

const OAK: i32 = 260;
const LEG_READS: usize = 160_000;
const EMPTY_READS: usize = 45_000;

struct Dunes {
    sign: i32,
    center: Cell<BlockPos>,
    reads: Cell<usize>,
}

impl BlockView for Dunes {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        self.reads.set(self.reads.get() + 1);
        assert!(
            self.reads.get() <= LEG_READS,
            "read limit near {:?}",
            self.center.get()
        );
        let c = self.center.get();
        if (p.x - c.x).abs().max((p.z - c.z).abs()) > 80 {
            return None;
        }
        let u = p.x * self.sign;
        let z = p.z * self.sign;
        let pool = z.abs() > 6
            || (38..=42).contains(&u) && z.abs() <= 1
            || (116..=120).contains(&u) && (-5..=1).contains(&z)
            || (164..=168).contains(&u) && (-1..=5).contains(&z);
        let top = if !pool && matches!(u, 62..=69 | 135..=141) {
            64
        } else {
            63
        };
        let depth = 1 + (u.div_euclid(9) + z).rem_euclid(4);
        Some(classify(
            if u == OAK && z == 0 && (64..=68).contains(&p.y) {
                "oak_log"
            } else if (u - OAK).abs() <= 2 && z.abs() <= 2 && (67..=69).contains(&p.y) {
                "oak_leaves"
            } else if p.y > top {
                "air"
            } else if pool && p.y == top {
                "water[level=0]"
            } else if p.y <= top - depth {
                "sandstone"
            } else if u.div_euclid(13).rem_euclid(2) == 0 {
                "sand"
            } else {
                "red_sand"
            },
        ))
    }
}

#[test]
fn sustained_first_wood_survey_crosses_dunes_without_orbiting_rabbits() {
    for (sign, heading) in [(1, 0), (-1, 33)] {
        let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.food = 20;
        s.health = 20.;
        let w = Dunes {
            sign,
            center: Cell::new(s.feet()),
            reads: Cell::new(0),
        };
        let mut forage = Forage::default();
        forage.allow_kitchen = true;
        let trunk = BlockPos::new(sign * OAK, 65, 0);
        let mut legs = vec![s.feet()];
        let mut walked = 0.;
        let mut reads = 0;
        let mut lure = false;
        let mut tree_legs = 0;
        let mut rises = 0;
        let mut detours = 0;
        for _ in 0..24 {
            let origin = s.feet();
            w.center.set(origin);
            w.reads.set(0);
            // Stationary, naturally visible bait on already surveyed ground.
            // No synthetic bearing, survey memory or goal coordinates.
            s.entities.clear();
            for u in [94, 148, 182] {
                let pos = BlockPos::new(sign * u, 64, sign * 2).bottom_center();
                if pos.distance(s.pos) <= 32. {
                    s.entities.push(EntityInfo {
                        id: u,
                        uuid: u.to_string(),
                        kind: "minecraft:rabbit".into(),
                        alive: true,
                        pos,
                        width: 0.45,
                        height: 0.7,
                        ..Default::default()
                    });
                }
            }
            let tree = forage.tree_waypoint(&s, &w, &["oak_log"], 16., None);
            lure |= Forage::empty_boundary(&s, &forage.timber.empty_dunes).is_some()
                && s.entities.iter().any(|e| {
                    e.pos.block().x * sign < origin.x * sign - 10
                        && prey(&s, e, false).is_some()
                        && line_of_sight(&w, s.eye(), e.eye())
                });
            let goal = tree
                .or_else(|| forage.frontier(&s, &w, heading, 16., None))
                .unwrap_or_else(|| panic!("no dry leg after {legs:?}"));
            if tree.is_some() {
                tree_legs += 1;
            }
            let probes = w.reads.replace(0);
            if OAK - sign * origin.x > 80 {
                assert!(
                    tree.is_none() && probes <= EMPTY_READS,
                    "{origin:?}: {probes} reads"
                );
            }
            reads += probes;

            // Replan independently to the exact endpoint and replay every move.
            // Keep this verifier's reads separate from the decision budget.
            let mut ctx = dry_context(&w);
            ctx.allow_sprint = false;
            let route = path::plan(&ctx, origin, &Goal::Block(goal), 384);
            assert!(
                safe_route(&s, &w, &route) && !route.moves.is_empty(),
                "{legs:?} -> {goal:?}"
            );
            for m in route.moves {
                assert_eq!(m.from, s.feet());
                assert!(m.breaks.is_empty() && m.place.is_none());
                assert!((m.to.y - m.from.y).abs() <= 1);
                rises += usize::from(m.to.y > m.from.y);
                if matches!(m.to.x * sign, 40 | 118 | 166) && m.to.z.abs() >= 2 {
                    detours += 1;
                }
                walked += s.pos.distance(m.to.bottom_center());
                s.pos = m.to.bottom_center();
                s.tick += 5;
                s.millis = s.tick * 50;
            }
            assert_eq!(s.feet(), goal);
            assert!(
                legs.iter().all(|p| p.dist_sqr(goal) > 4),
                "revisit {legs:?} -> {goal:?}"
            );
            legs.push(goal);
            if s.eye().distance(trunk.center()) <= 4.5
                && interact::exposed_hit(&w, s.eye(), trunk).is_some()
            {
                break;
            }
        }
        assert!(
            s.eye().distance(trunk.center()) <= 4.5
                && interact::exposed_hit(&w, s.eye(), trunk).is_some(),
            "unreachable trunk after {walked:.1} blocks: {legs:?}"
        );
        assert!(
            lure && rises >= 2 && detours >= 3 && tree_legs > 0,
            "lure={lure} rises={rises} detours={detours} tree={tree_legs}: {legs:?}"
        );
        assert!(
            walked <= 350. && reads <= 1_200_000,
            "{walked:.1} blocks, {reads} planner reads: {legs:?}"
        );
    }
}
