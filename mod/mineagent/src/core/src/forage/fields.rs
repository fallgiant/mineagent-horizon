//! Approach only. Leave harvesting to a fresh pinned gather plan.
use super::*;
use crate::path::{self, Goal};

fn ripe(w: &dyn BlockView, p: BlockPos, id: &str) -> bool {
    let age = match id {
        "melon" | "hay_block" => return true,
        "carrots" | "potatoes" | "wheat" => "age=7",
        "beetroots" => "age=3",
        _ => return false,
    };
    w.state_string(p)
        .is_some_and(|state| state.split(['[', ',', ']']).any(|prop| prop.trim() == age))
}

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

// Match the pinned gatherer's liquid and falling-block exclusions. Require
// known support even for a level approach.
fn harvestable(w: &dyn BlockView, p: BlockPos, gravel: bool) -> bool {
    // A gravel cap can rest on more gravel, but never trust a suspended stack.
    let mut floor = p.down();
    if gravel {
        for _ in 0..12 {
            if !w
                .block(floor)
                .is_some_and(|b| b.id == "gravel" && b.fluid == Fluid::None)
            {
                break;
            }
            floor = floor.down();
        }
    }
    supported(w, floor)
        && w.block(p.up())
            .is_some_and(|b| !b.falls && b.fluid == Fluid::None)
        && SIDES.into_iter().all(|(x, z)| {
            w.block(p.offset(x, 0, z))
                .is_some_and(|b| b.fluid == Fluid::None)
        })
}

fn sightings(s: &Snapshot, w: &dyn BlockView, gravel: bool) -> Vec<BlockPos> {
    let origin = s.feet();
    let eye = s.eye();
    let mut hits = Vec::new();
    // Always sample level crops. Alternate downhill and raised beds
    // between bearings, keeping all heights on the main axes.
    // Shift intermediate rays over time to catch small patches.
    let rays = [(eye, -0.1), (origin.center(), 0.), (eye, 0.), (eye, 0.1)];
    let bank_rays = [
        // A 1:4 ray passes above a valley floor six blocks below at
        // fourteen blocks. Add steeper views without extending the range.
        (eye, -0.75),
        (eye, -0.5),
        (eye, -0.25),
        (eye, -0.1),
        (origin.center(), 0.),
        (eye, 0.),
        (eye, 0.1),
        (eye, 0.25),
    ];
    for i in 0..96 {
        let phase = if i % 12 == 0 {
            0.
        } else {
            (s.tick % 7) as f64 / 7.
        };
        let angle = (i as f64 + phase) * std::f64::consts::TAU / 96.;
        let (dz, dx) = angle.sin_cos();
        let samples = match i % 12 {
            0 if gravel => &bank_rays[..],
            n if gravel && n % 2 == 0 => &bank_rays[..6],
            _ if gravel => &bank_rays[4..],
            0 => &rays[..],
            n if n % 2 == 0 => &rays[..2],
            _ => &rays[1..],
        };
        for &(start, slope) in samples {
            let step = Vec3::new(dx, slope, dz);
            for r in 1..=48 {
                let p = start.add(step.scale(r as f64)).block();
                let Some(b) = w.block(p) else { break };
                if origin.dist_sqr(p) > 36
                    && b.breakable()
                    && !b.dangerous
                    && if gravel {
                        b.id == "gravel"
                    } else {
                        ripe(w, p, &b.id)
                    }
                {
                    hits.push((origin.dist_sqr(p), p));
                    break;
                }
                // A level ray passes over a flush beach. Probe the surface
                // below it even when the first gravel tile borders water.
                if gravel
                    && slope == 0.
                    && b.passable()
                    && origin.dist_sqr(p.down()) > 36
                    && w.block(p.down())
                        .is_some_and(|b| b.id == "gravel" && b.breakable() && !b.dangerous)
                {
                    hits.push((origin.dist_sqr(p.down()), p.down()));
                }
                if !b.passable() {
                    break;
                }
            }
        }
    }
    hits.sort_unstable();
    hits.dedup();
    let mut seen = Vec::new();
    for (_, p) in hits.into_iter().take(if gravel { 96 } else { 24 }) {
        if seen.iter().all(|q: &BlockPos| q.dist_sqr(p) > 16)
            && !near_threat(s, p.center())
            && harvestable(w, p, gravel)
            // The center of a flush block is hidden by the preceding floor.
            && (crate::clear_area::visible_target(w, eye, p)
                || (gravel && eye.y > (p.y + 1) as f64
                    && w.block(p.up()).is_some_and(|b| b.passable())
                    && line_of_sight(w, eye, p.up().bottom_center())))
        {
            seen.push(p);
            if seen.len() == 3 {
                break;
            }
        }
    }
    seen
}

impl Forage {
    /// Call during surface food scouting, after local provisioning and
    /// stair recovery. Return an exact dry stance within harvesting reach.
    pub(crate) fn field_waypoint(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        self.source_waypoint(s, w, false)
    }

    pub(crate) fn gravel_waypoint(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        self.source_waypoint(s, w, true)
    }

    fn source_waypoint(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        gravel: bool,
    ) -> Option<BlockPos> {
        if !can_survey(s, w, None) {
            return None;
        }
        self.record_survey(s);
        let ctx = dry_context(w);
        for p in sightings(s, w, gravel) {
            // Don't keep returning to a field the local planner passed over.
            if self.surveys.iter().any(|q| q.dist_sqr(p) <= 36)
                || self.last_choice.is_some_and(|q| q.dist_sqr(p) <= 9)
            {
                continue;
            }
            let mut stands = Vec::new();
            // Pinned gathering rejects falling drop floors below the player.
            let heights: &[i32] = if !gravel {
                &[0, -1]
            } else if w.block(p.down()).is_some_and(|b| b.falls) {
                &[0, -1, -2]
            } else {
                &[0, -1, -2, 1]
            };
            let diagonals = [(1, 1), (-1, 1), (1, -1), (-1, -1)];
            for (x, z) in SIDES
                .into_iter()
                .chain(diagonals.into_iter().filter(|_| gravel))
            {
                for r in 1..=2 {
                    for &y in heights {
                        let q = p.offset(x * r, y, z * r);
                        let eye = q.bottom_center().add(s.eye().sub(s.pos));
                        if safe(w, q)
                            && !near_threat(s, q.center())
                            && interact::exposed_hit(w, eye, p).is_some()
                        {
                            stands.push(Goal::Block(q));
                        }
                    }
                }
            }
            if stands.is_empty() {
                continue;
            }
            let route = path::plan(&ctx, s.feet(), &Goal::Any(stands), 800);
            if safe_route(s, w, &route)
                && let Some(last) = route.moves.last()
            {
                self.last_choice = Some(last.to);
                return self.last_choice;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        progression,
        sim::{GridWorld, Sim},
    };

    fn fixture() -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        (sim.snapshot(), sim.world)
    }

    #[test]
    fn gravel_search_approaches_top_of_dry_bank_only() {
        let (s, mut w) = fixture();
        let p = s.feet().offset(16, 0, 0);
        w.set(p, "gravel");
        w.set(p.up(), "gravel");
        assert_eq!(Forage::default().field_waypoint(&s, &w), None);
        assert!(
            Forage::default()
                .gravel_waypoint(&s, &w)
                .unwrap()
                .dist_sqr(p)
                <= 5
        );
        w.set(p.up().offset(0, 0, 1), "lava");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
    }

    #[test]
    fn flush_beach_skips_wet_edge_and_hands_dry_gravel_to_gather() {
        let (mut s, mut w) = fixture();
        let edge = s.feet().offset(14, -1, 0);
        let p = edge.offset(1, 0, 0);
        w.set(edge.offset(-1, 0, 0), "water");
        w.set(edge, "gravel");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
        w.set(p, "gravel");
        let q = Forage::default().gravel_waypoint(&s, &w).unwrap();
        assert!(safe(&w, q));
        assert_eq!(q.y, p.y + 1);
        s.pos = q.bottom_center();
        assert!(interact::exposed_hit(&w, s.eye(), p).is_some());
        let args = Json::obj()
            .with("goal", "resource")
            .with("item", "flint")
            .with("count", 1)
            .with("allowBreak", true)
            .with("pinnedGather", true);
        let plan = progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
        assert_eq!(
            plan.get("next").unwrap().get("observedAt"),
            Some(&Json::from(p.arr())),
            "{plan}"
        );
    }

    #[test]
    fn downhill_gravel_requires_a_visible_face_and_a_returnable_slope() {
        let (s, mut w) = fixture();
        let f = s.feet();
        let p = f.offset(14, -6, 0);
        for x in 1..=18 {
            for z in -3..=3 {
                for depth in 1..=x.min(5) {
                    w.set(f.offset(x, -depth, z), "air");
                }
            }
        }
        w.set(p, "gravel");
        let q = Forage::default().gravel_waypoint(&s, &w).unwrap();
        assert_eq!(q.y, p.y + 1);
        assert!(interact::exposed_hit(&w, q.bottom_center().add(s.eye().sub(s.pos)), p).is_some());
        w.set(p.offset(1, 0, 0), "water");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
        w.set(p.offset(1, 0, 0), "stone");
        for y in -5..=2 {
            w.set(f.offset(7, y, 0), "stone");
        }
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
    }

    #[test]
    fn raised_gravel_needs_support_sight_and_a_dry_route() {
        let (mut s, mut w) = fixture();
        let p = s.feet().offset(10, 2, 0);
        w.set(p, "gravel");
        w.set(p.down(), "gravel");
        let scout = |w: &GridWorld| Forage::default().gravel_waypoint(&s, w);
        assert_eq!(scout(&w), None);
        w.set(p.down().down(), "stone");
        let q = scout(&w).unwrap();
        assert_eq!(q.y, p.y - 2);
        let wall = s.feet().offset(5, 2, 0);
        w.set(wall, "stone");
        assert_eq!(scout(&w), None);
        w.set(wall, "air");
        w.limit = 20;
        for z in -20..=20 {
            for x in 4..=6 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        assert_eq!(scout(&w), None);
        s.pos = q.bottom_center();
        assert!(interact::exposed_hit(&w, s.eye(), p).is_some());
    }

    #[test]
    fn distant_food_hands_off_to_pinned_gather_without_repeat_walks() {
        for state in [
            "minecraft:carrots[age=7]",
            "potatoes[age=7]",
            "beetroots[age=3]",
            "wheat[age=7]",
            "melon",
            "hay_block[axis=y]",
        ] {
            let (mut s, mut w) = fixture();
            let p = s.feet().offset(28, 0, 0);
            w.set(p, state);
            let mut f = Forage::default();
            let q = f.field_waypoint(&s, &w).unwrap();
            assert_eq!(f.field_waypoint(&s, &w), None);
            s.pos = q.bottom_center();
            assert_eq!(f.field_waypoint(&s, &w), None);
            let args = Json::obj().with("goal", "food").with("pinnedGather", true);
            let plan = progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
            assert_eq!(
                plan.get("next").unwrap().s("tool"),
                Some("baritone.mine"),
                "{state}: {plan}"
            );
        }
    }

    #[test]
    fn bypass_a_threatened_route_and_remember_the_visited_field() {
        let (mut s, mut w) = fixture();
        let near = s.feet().offset(24, 0, 0);
        let far = s.feet().offset(0, 0, -32);
        w.set(near, "hay_block");
        w.set(far, "carrots[age=7]");
        w.set(far.down(), "farmland[moisture=7]");
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: s.feet().offset(12, 0, 0).center(),
            ..Default::default()
        });
        let mut f = Forage::default();
        let start = s.pos;
        let q = f.field_waypoint(&s, &w).unwrap();
        assert!(q.dist_sqr(far) <= 5);
        s.pos = q.bottom_center();
        f.record_survey(&s);
        s.pos = start;
        f.last_choice = None;
        assert_eq!(f.field_waypoint(&s, &w), None);
        s.entities.clear();
        assert!(f.field_waypoint(&s, &w).unwrap().dist_sqr(near) <= 5);
    }

    #[test]
    fn ignore_unusable_hidden_and_unreachable_food() {
        let (s, mut w) = fixture();
        let p = s.feet().offset(24, 0, 0);
        let scout = |w: &GridWorld| Forage::default().field_waypoint(&s, w);
        for state in [
            "chest",
            "pumpkin",
            "wheat",
            "carrots[age=6]",
            "beetroots[age=2]",
            "sweet_berry_bush[age=3]",
        ] {
            w.set(p, state);
            assert_eq!(scout(&w), None);
        }
        w.set(p, "hay_block");
        w.limit = 20;
        assert_eq!(scout(&w), None);
        w.limit = 32;
        w.set(p.offset(0, 0, 1), "water");
        assert_eq!(scout(&w), None);
        w.set(p.offset(0, 0, 1), "air");
        w.set(s.feet().offset(8, 1, 0), "stone");
        assert_eq!(scout(&w), None);
        w.set(s.feet().offset(8, 1, 0), "air");
        assert!(scout(&w).is_some());
        for z in -32..=32 {
            for x in 12..=15 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        assert_eq!(scout(&w), None);
    }
}
