//! A visual sweep for usable wood. A canopy can guide a walk, but never
//! authorizes gathering a block or assumes the trunk underneath exists.
use super::*;
use crate::path::{self, Goal};

/// Java 26.3 has three leaf colors for the same poplar trunk.
pub(crate) fn canopy_matches(log: &str, leaves: &str) -> bool {
    let log = log.strip_prefix("minecraft:").unwrap_or(log);
    let leaves = leaves.strip_prefix("minecraft:").unwrap_or(leaves);
    if log == "poplar_log" {
        return matches!(
            leaves,
            "orange_poplar_leaves" | "red_poplar_leaves" | "yellow_poplar_leaves"
        );
    }
    log.strip_suffix("_log")
        .is_some_and(|wood| leaves.strip_suffix("_leaves") == Some(wood))
}

fn sightings(s: &Snapshot, w: &dyn BlockView, logs: &[&str]) -> Vec<BlockPos> {
    let mut hits = Vec::new();
    let eye = s.eye();
    // Stagger samples on successive surveys so narrow trunks between rays
    // aren't permanently missed. Keep cardinal rays for straight approaches.
    for i in 0..80 {
        let phase = if i % 20 == 0 {
            0.
        } else {
            (s.tick % 7) as f64 / 7.
        };
        let angle = (i as f64 + phase) * std::f64::consts::TAU / 80.;
        for slope in [0., 0.12, -0.12, 0.27, -0.35, 0.55, -0.65] {
            let step = Vec3::new(angle.cos(), slope, angle.sin());
            for r in 1..=56 {
                let p = eye.add(step.scale(r as f64)).block();
                let Some(b) = w.block(p) else { break };
                if b.passable() {
                    continue;
                }
                let trunk = b.id.ends_with("_log")
                    && logs
                        .iter()
                        .any(|id| id.trim_start_matches("minecraft:") == b.id);
                let canopy =
                    b.id.ends_with("_leaves") && logs.iter().any(|log| canopy_matches(log, &b.id));
                if (trunk || canopy) && !near_threat(s, p.center()) {
                    hits.push((p.dist_sqr(s.feet()) + if trunk { 0 } else { 100 }, p));
                }
                break;
            }
        }
    }
    hits.sort_by_key(|h| h.0);
    hits.dedup();
    // Sampling can skip a thin obstruction. Confirm visibility before using
    // the bearing and avoid spending all path attempts on one crown.
    let mut seen = Vec::new();
    for (_, p) in hits.into_iter().take(24) {
        if seen.iter().all(|q: &BlockPos| q.dist_sqr(p) > 36)
            && crate::clear_area::visible_target(w, eye, p)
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
    /// Return a dry Goal::Block waypoint toward a visible requested tree.
    /// Pass the campaign's normalized lookFor IDs. None leaves exploration
    /// to the caller, including when the only tree is across a river.
    pub(crate) fn tree_waypoint(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        logs: &[&str],
        span: f64,
        exit: Option<BlockPos>,
    ) -> Option<BlockPos> {
        if !can_survey(s, w, exit) || !logs.iter().any(|id| id.ends_with("_log")) {
            return None;
        }
        let origin = s.feet();
        let ctx = dry_context(w);
        for p in sightings(s, w, logs) {
            // Search for ground beside the sighting, never for a path onto
            // the trunk itself. Include the downhill side of tall canopies.
            let mut stands = Vec::new();
            for (x, z) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (2, 0),
                (-2, 0),
                (0, 2),
                (0, -2),
            ] {
                for y in (-10..=1).rev() {
                    let q = p.offset(x, y, z);
                    if safe(w, q)
                        && w.block(q.down())
                            .is_some_and(|b| !b.id.ends_with("_leaves") && !b.id.ends_with("_log"))
                        && !near_threat(s, q.center())
                    {
                        stands.push(Goal::Block(q));
                        break;
                    }
                }
            }
            if stands.is_empty() {
                continue;
            }
            let route = path::plan(&ctx, origin, &Goal::Any(stands), 800);
            if !safe_route(s, w, &route) {
                continue;
            }
            if let Some(q) = route
                .moves
                .iter()
                .map(|m| m.to)
                .take_while(|q| {
                    // Campaign surface walks reject a whole path if any tread
                    // is more than three below its start. Re-survey on the
                    // way down instead of replacing a good trail with a turn.
                    q.y >= origin.y - 3
                        && q.bottom_center()
                            .sub(origin.bottom_center())
                            .horizontal_length()
                            <= span.min(16.5)
                })
                .last()
                && q.dist_sqr(p) < origin.dist_sqr(p)
                && !(self.survey_dimension == s.dimension
                    && (self.last_choice == Some(q)
                        || self
                            .surveys
                            .iter()
                            .rev()
                            .take(3)
                            .any(|old| old.dist_sqr(q) <= 1)))
            {
                self.record_survey(s);
                self.last_choice = Some(q);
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

    #[test]
    fn colored_poplar_crowns_are_specific_to_the_requested_species() {
        for leaves in [
            "red_poplar_leaves",
            "orange_poplar_leaves",
            "yellow_poplar_leaves",
        ] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.world.set(BlockPos::new(28, 68, 0), leaves);
            let s = sim.snapshot();
            let mut f = Forage::default();
            assert!(
                f.tree_waypoint(&s, &sim.world, &["oak_log", "spruce_log"], 16., None)
                    .is_none()
            );
            assert!(
                f.tree_waypoint(&s, &sim.world, &["minecraft:poplar_log"], 16., None)
                    .is_some_and(|p| p.x >= 14)
            );
        }
        assert!(!canopy_matches("poplar_log", "blue_poplar_leaves"));
        assert!(!canopy_matches("poplar_log", "poplar_leaves"));
        assert!(canopy_matches("spruce_log", "spruce_leaves"));
    }

    #[test]
    fn snowy_downhill_approach_resurveys_before_the_surface_drop_limit() {
        for wood in ["spruce", "poplar"] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 70., 0.5));
            let log = format!("{wood}_log");
            for x in -5i32..=18 {
                let level = 70 - (x.max(0) / 2).min(6);
                for z in -7..=7 {
                    for y in 64..level {
                        sim.world.set(BlockPos::new(x, y, z), "dirt");
                    }
                    sim.world.set(BlockPos::new(x, level, z), "snow[layers=1]");
                }
            }
            for y in 64..=72 {
                sim.world.set(BlockPos::new(14, y, 0), &log);
            }
            let mut s = sim.snapshot();
            let mut f = Forage::default();
            for _ in 0..2 {
                let q = f
                    .tree_waypoint(&s, &sim.world, &[log.as_str()], 16., None)
                    .unwrap();
                assert!(q.x > s.feet().x && q.y >= s.feet().y - 3 && safe(&sim.world, q));
                s.pos = q.bottom_center();
            }
            assert!(s.feet().x >= 12);
            assert!(
                f.tree_waypoint(&s, &sim.world, &[log.as_str()], 16., None)
                    .is_none()
            );
        }
    }
}
