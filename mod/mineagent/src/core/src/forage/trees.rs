//! A visual sweep for usable wood. A canopy can guide a walk, but never
//! authorizes gathering a block or assumes the trunk underneath exists.
use super::*;
use crate::path::{self, Goal};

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
        for slope in [0., 0.12, -0.12, 0.27] {
            let step = Vec3::new(angle.cos(), slope, angle.sin());
            for r in 1..=56 {
                let p = eye.add(step.scale(r as f64)).block();
                let Some(b) = w.block(p) else { break };
                if b.passable() {
                    continue;
                }
                let trunk = b.id.ends_with("_log") && logs.contains(&b.id.as_str());
                let canopy = b.id.strip_suffix("_leaves").is_some_and(|species| {
                    logs.iter()
                        .any(|log| log.strip_suffix("_log") == Some(species))
                });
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
                    q.bottom_center()
                        .sub(origin.bottom_center())
                        .horizontal_length()
                        <= span.min(16.5)
                })
                .last()
                && q.dist_sqr(p) < origin.dist_sqr(p)
                && !(self.survey_dimension == s.dimension && self.last_choice == Some(q))
            {
                self.record_survey(s);
                self.last_choice = Some(q);
                return Some(q);
            }
        }
        None
    }
}
