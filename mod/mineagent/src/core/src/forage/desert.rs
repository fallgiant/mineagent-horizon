//! Short, dry legs out of a barren start. A landmark gives a direction,
//! never permission to harvest a village or interact with its residents.
use super::*;
use crate::blocks::BlockInfo;
use crate::path::{self, Goal};
use std::{cell::RefCell, collections::HashMap};

const LIMIT: usize = 10_000;
const RANGE: i32 = 72;

// Snapshots are only valid this tick. Limit native reads including A*,
// clearance checks and sight lines in a single budget.
struct View<'a> {
    inner: &'a dyn BlockView,
    seen: RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
}
impl BlockView for View<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if let Some(b) = self.seen.borrow().get(&p) {
            return b.clone();
        }
        if self.seen.borrow().len() >= LIMIT {
            return None;
        }
        let b = self.inner.block(p);
        self.seen.borrow_mut().insert(p, b.clone());
        b
    }
    fn min_y(&self) -> i32 {
        self.inner.min_y()
    }
    fn max_y(&self) -> i32 {
        self.inner.max_y()
    }
}

fn green(id: &str) -> bool {
    matches!(id, "grass_block" | "podzol" | "mycelium")
}

fn rank(id: &str) -> Option<u8> {
    match id {
        "hay_block" | "melon" | "carrots" | "potatoes" | "wheat" | "beetroots" => Some(0),
        "bell" | "farmland" | "composter" | "dirt_path" => Some(1),
        id if id.ends_with("_log") || id.ends_with("_leaves") => Some(1),
        id if green(id) => Some(2),
        _ => None,
    }
}

fn leads(s: &Snapshot, w: &View<'_>) -> Vec<(u8, BlockPos)> {
    let mut hits = Vec::new();
    for e in s
        .entities
        .iter()
        .filter(|e| {
            e.alive
                && !e.is_player
                && !e.hostile
                && !e.custom_named
                && matches!(e.short_kind(), "villager" | "iron_golem")
                && e.pos.is_finite()
                && e.pos.distance(s.pos) <= RANGE as f64
        })
        .take(8)
    {
        if line_of_sight(w, s.eye(), e.eye()) {
            hits.push((1, e.pos.block()));
        }
    }
    // Look across dunes at eye height and above the skyline. Ground
    // samples catch flat savanna lying below horizontal sight lines.
    let f = s.feet();
    'sweep: for r in (8..=RANGE).step_by(4) {
        for i in 0..56 {
            if w.seen.borrow().len() >= LIMIT / 2 {
                break 'sweep;
            }
            let phase = if i % 7 == 0 {
                0.
            } else {
                (s.tick % 7) as f64 / 7.
            };
            let (z, x) = ((i as f64 + phase) * std::f64::consts::TAU / 56.).sin_cos();
            let col = f.offset(
                (x * r as f64).round() as i32,
                0,
                (z * r as f64).round() as i32,
            );
            for y in [-1, 0, 1, 3, 5] {
                let p = col.offset(0, y, 0);
                let Some(b) = w.block(p) else { break };
                let Some(priority) = rank(&b.id) else {
                    continue;
                };
                // Sample well into a broad grass patch, rather than
                // approaching one block short of its sandy boundary.
                if priority < 2 || r >= 16 {
                    hits.push((priority, p));
                }
                break;
            }
        }
    }
    // Stable sort preserves the sweep's near-to-far order.
    hits.sort_by_key(|&(rank, _)| rank);
    hits
}

#[derive(Default)]
pub(super) struct Survey {
    last: Option<(BlockPos, u64)>,
}

impl Survey {
    pub(super) fn leg(
        &mut self,
        s: &Snapshot,
        world: &dyn BlockView,
        span: f64,
        visited: &std::collections::VecDeque<BlockPos>,
        boundary: Option<&Boundary>,
    ) -> Option<BlockPos> {
        let f = s.feet();
        if s.health < 6.
            || near_threat(s, s.pos)
            || self
                .last
                .is_some_and(|(p, t)| s.tick >= t && s.tick - t < 48 && p.dist_sqr(f) < 36)
        {
            return None;
        }
        self.last = Some((f, s.tick));
        let w = &View {
            inner: world,
            seen: RefCell::new(HashMap::new()),
        };
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let mut tried = Vec::new();
        for (priority, p) in leads(s, w).into_iter().take(64) {
            if visited.iter().any(|q| q.dist_sqr(p) <= 49)
                || tried.iter().any(|q: &BlockPos| q.dist_sqr(p) < 49)
                || near_threat(s, p.center())
            {
                continue;
            }
            let Some(b) = w.block(p) else { continue };
            // Keep actual food, farms and village markers actionable even
            // inside an empty loop. Only weak hints need fresh terrain.
            if (priority == 2 || b.id.ends_with("_log") || b.id.ends_with("_leaves"))
                && boundary.is_some_and(|edges| {
                    survey_gain(edges, p.bottom_center().sub(f.bottom_center())) <= 1.
                })
            {
                continue;
            }
            if priority == 2 {
                // Ignore isolated patches. Aim just over the grass surface
                // so adjacent ground doesn't occlude the sight ray.
                let patch = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .into_iter()
                    .filter(|&(x, z)| w.block(p.offset(x, 0, z)).is_some_and(|b| green(&b.id)))
                    .count();
                if patch < 2 || !safe(w, p.up()) || !line_of_sight(w, s.eye(), p.up().center()) {
                    continue;
                }
            } else if !crate::clear_area::visible_target(w, s.eye(), p) {
                continue;
            }
            if tried.len() >= 4 {
                break;
            }
            tried.push(p);
            let mut goals = Vec::new();
            let height = if b.id.ends_with("_leaves") || b.id.ends_with("_log") {
                9
            } else {
                2
            };
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for y in (-height..=2).rev() {
                    let q = p.offset(x, y, z);
                    if safe(w, q)
                        && !near_threat(s, q.center())
                        && w.block(q.down()).is_some_and(|floor| {
                            !floor.id.ends_with("_leaves") && !floor.id.ends_with("_log")
                        })
                    {
                        // Seek one walkable leg at a time. A full 72-block
                        // dry walk can exceed the walking A* budget.
                        let distance = (f.dist_sqr(q) as f64).sqrt();
                        goals.push(if distance > 22. {
                            Goal::Near {
                                pos: q,
                                radius: distance - 18.,
                            }
                        } else {
                            Goal::Block(q)
                        });
                        break;
                    }
                }
            }
            if goals.is_empty() {
                continue;
            }
            let route = path::plan(&ctx, f, &Goal::Any(goals), 620);
            if !safe_route(s, w, &route) || route.moves.len() > 96 {
                continue;
            }
            if let Some(q) = route
                .moves
                .iter()
                .take_while(|m| {
                    m.to.bottom_center()
                        .sub(f.bottom_center())
                        .horizontal_length()
                        <= span.min(16.5)
                })
                .map(|m| m.to)
                .last()
                && q.dist_sqr(p) < f.dist_sqr(p)
            {
                return Some(q);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn desert() -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.food = 12;
        let mut w = sim.world;
        for x in -24..=24 {
            for z in -24..=24 {
                w.set(BlockPos::new(x, 63, z), "sand");
            }
        }
        (s, w)
    }

    fn survey(s: &Snapshot, w: &GridWorld) -> Option<BlockPos> {
        Survey::default().leg(s, w, 16., &Default::default(), None)
    }

    #[test]
    fn visible_hay_outweighs_green_land_and_replans_from_new_position() {
        let (mut s, mut w) = desert();
        w.set(BlockPos::new(-48, 64, 0), "hay_block");
        for x in 20..=25 {
            for z in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "grass_block");
            }
        }
        let mut f = Forage::default();
        for heading in [0, 1, 2] {
            let p = f.frontier(&s, &w, heading, 16., None).unwrap();
            assert!(p.x < s.feet().x - 10 && safe(&w, p), "{p:?}");
            s.pos = p.bottom_center();
            s.tick += 80;
        }
    }

    #[test]
    fn distant_savanna_and_high_canopy_are_landmarks() {
        let (s, mut w) = desert();
        for x in 30..=37 {
            for z in 30..=37 {
                w.set(BlockPos::new(x, 63, z), "grass_block");
            }
        }
        let q = survey(&s, &w).unwrap();
        assert!(q.x > 7 && q.z > 7, "{q:?}");
        w.set(BlockPos::new(48, 69, 0), "acacia_leaves");
        assert!(survey(&s, &w).unwrap().x > 13);
    }

    #[test]
    fn residents_give_bearings_without_becoming_hunt_targets() {
        let (mut s, w) = desert();
        s.entities.push(EntityInfo {
            kind: "minecraft:villager".into(),
            alive: true,
            height: 1.95,
            width: 0.6,
            pos: Vec3::new(44.5, 64., 0.5),
            ..Default::default()
        });
        assert!(Forage::default().next(&s, &w).is_none());
        assert!(survey(&s, &w).unwrap().x > 13);
        s.entities[0].hostile = true;
        assert_eq!(survey(&s, &w), None);
    }

    #[test]
    fn wall_unloaded_columns_or_lava_cut_off_a_landmark() {
        let (s, mut w) = desert();
        w.set(BlockPos::new(48, 64, 0), "hay_block");
        w.limit = 20;
        assert_eq!(survey(&s, &w), None);
        w.limit = 100;
        for y in 64..=68 {
            w.set(BlockPos::new(8, y, 0), "stone");
        }
        assert_eq!(survey(&s, &w), None);
        for y in 64..=68 {
            w.set(BlockPos::new(8, y, 0), "air");
        }
        for z in -100..=100 {
            w.set(BlockPos::new(9, 63, z), "lava");
        }
        assert_eq!(survey(&s, &w), None);
    }

    #[test]
    fn stationary_rescans_are_throttled_and_recent_sites_ignored() {
        let (mut s, mut w) = desert();
        let p = BlockPos::new(48, 64, 0);
        w.set(p, "hay_block");
        let mut search = Survey::default();
        let history = Default::default();
        assert!(search.leg(&s, &w, 16., &history, None).is_some());
        s.tick += 30;
        assert!(search.leg(&s, &w, 16., &history, None).is_none());
        s.tick += 30;
        assert!(search.leg(&s, &w, 16., &history, None).is_some());
        s.tick += 60;
        assert!(search.leg(&s, &w, 16., &[p].into(), None).is_none());
    }

    #[test]
    fn partial_progress_and_distant_rabbit_preserve_heading() {
        let (mut s, w) = desert();
        let mut f = Forage::default();
        let first = f.frontier(&s, &w, 0, 16., None).unwrap();
        s.entities.push(EntityInfo {
            kind: "minecraft:rabbit".into(),
            alive: true,
            height: 0.5,
            width: 0.4,
            pos: Vec3::new(-50.5, 64., 0.5),
            ..Default::default()
        });
        let dir = first.bottom_center().sub(s.pos).normalize();
        s.pos = s.pos.add(dir.scale(4.));
        let q = f.frontier(&s, &w, 4, 16., None).unwrap();
        assert!(
            q.bottom_center().sub(s.pos).dot(dir) > 13.,
            "{first:?} {q:?}"
        );
    }
}
