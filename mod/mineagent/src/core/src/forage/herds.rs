//! A food survey may start just outside the local hunt radius. Follow only
//! confirmed, traversable feeding grounds, even when foliage blocks sight.
use super::*;

#[derive(Default)]
pub(super) struct Detour {
    legs: std::collections::VecDeque<(u64, BlockPos)>,
}

impl Detour {
    pub(super) fn approach(
        &mut self,
        s: &Snapshot,
        world: &dyn BlockView,
        can_cook: bool,
    ) -> Option<Action> {
        // Called only when a forage action was requested and all local sources
        // failed. Never interrupt an active journey or spend a stocked reserve.
        if !can_survey(s, world, None)
            || s.feet().y < 48
            || s.food <= 4
            || s.health < 8.
            || s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| i.short() != "chicken")
                .filter_map(|i| inventory::food_value(&i.id).map(|(n, _)| n * i.count))
                .sum::<u32>()
                >= 8
        {
            return None;
        }
        self.legs.retain(|&(t, _)| s.tick >= t && s.tick - t < 900);
        if self.legs.len() >= 3 || self.legs.iter().any(|&(_, p)| p.dist_sqr(s.feet()) <= 16) {
            return None;
        }
        let w = &frontier::View::new(world);
        if roofed(w, s.feet()) {
            return None;
        }
        let limit = if s.food <= 10 { 42. } else { 64. };
        let mut herd = hunt_candidates(s, w, 22.0..=limit, can_cook);
        herd.retain(|(e, _, _)| {
            matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken")
                && (e.pos.y - s.pos.y).abs() <= 8.
                && !roofed(w, e.pos.block())
        });
        // Use the same flat-ground cost as the A* heuristic on long surveys.
        // Parkour stays disabled and walk() executes only the first short leg.
        let ctx = dry_context(w);
        let mut plans = 0;
        for &(animal, _, _) in &herd {
            if !herd.iter().any(|(other, _, _)| {
                other.id != animal.id && other.pos.distance_sqr(animal.pos) <= 14. * 14.
            }) {
                continue;
            }
            plans += 1;
            if plans > 2 {
                break;
            }
            let goal = crate::path::Goal::Block(animal.pos.block());
            let route = crate::path::plan(&ctx, s.feet(), &goal, 900);
            if route.moves.len() > (s.pos.distance(animal.pos) as usize + 10)
                || !safe_route(s, w, &route)
                || route.moves.iter().any(|m| {
                    m.to.y < s.feet().y.min(animal.pos.block().y) - 3
                        || w.block(m.to.down())
                            .is_none_or(|b| b.id.ends_with("_leaves"))
                })
            {
                continue;
            }
            let Some(step) = route.moves.iter().take(14).rev().find(|m| {
                m.to.bottom_center().distance(animal.pos) + 7. <= s.pos.distance(animal.pos)
                    && !roofed(w, m.to)
            }) else {
                continue;
            };
            self.legs.push_back((s.tick, s.feet()));
            return Some(walk(step.to, 0.));
        }
        None
    }
}
