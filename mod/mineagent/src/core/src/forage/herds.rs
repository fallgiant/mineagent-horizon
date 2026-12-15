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
        let hungry = (7..=14).contains(&s.food)
            && !s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0 && i.short() != "chicken" && inventory::food_value(&i.id).is_some()
            });
        let mut herd = hunt_candidates(s, w, 22.0..=limit, can_cook);
        herd.retain(|(e, _, _)| {
            (matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken")
                || (hungry
                    && e.short_kind() == "rabbit"
                    && e.pos.distance_sqr(s.pos) <= 36. * 36.
                    && line_of_sight(w, s.eye(), e.eye())))
                && (e.pos.y - s.pos.y).abs() <= if hungry { 16. } else { 8. }
                && !roofed(w, e.pos.block())
        });
        // Use the same flat-ground cost as the A* heuristic on long surveys.
        // Parkour stays disabled and walk() executes only the first short leg.
        let ctx = dry_context(w);
        let mut plans = 0;
        for &(animal, _, _) in &herd {
            // A single adult pig, cow or sheep is worth approaching on an
            // empty stomach. Use only a short walking leg, with no attack
            // until the normal local hunt has rechecked the animal and site.
            let single = hungry
                && animal.pos.distance_sqr(s.pos) <= 48. * 48.
                && matches!(animal.short_kind(), "cow" | "pig" | "sheep" | "rabbit");
            if !single
                && !herd.iter().any(|(other, _, _)| {
                    other.id != animal.id && other.pos.distance_sqr(animal.pos) <= 14. * 14.
                })
            {
                continue;
            }
            plans += 1;
            if plans > 2 {
                break;
            }
            let goal = crate::path::Goal::Block(animal.pos.block());
            let route = crate::path::plan(&ctx, s.feet(), &goal, if hungry { 1600 } else { 900 });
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
