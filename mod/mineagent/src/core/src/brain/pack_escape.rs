//! Short, bounded commitment to outrunning a melee pack. Keep
//! identities across a blind corner, never steer from stale coordinates.
use super::*;

#[derive(Default)]
pub(super) struct Pack {
    ids: Vec<i32>,
    until: u64,
    coast_until: u64,
}

impl Pack {
    pub(super) fn committed(&self, s: &Snapshot) -> bool {
        s.millis < self.until
            && s.food > 6
            && s.integrated
            && s.entities.iter().all(|e| !e.is_player)
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && s.entities.iter().any(|e| {
                self.ids.contains(&e.id)
                    && e.alive
                    && e.hostile
                    && e.pos.distance_sqr(s.pos) < 16. * 16.
            })
    }

    pub(super) fn coast(&self, s: &Snapshot) -> bool {
        s.millis < self.coast_until && self.committed(s)
    }

    // A moving pack can invalidate a once-good route during the goal
    // refresh cooldown, especially when it disappears around a corner.
    // Replace an inward leg only if a short dry flank actually exists.
    pub(super) fn redirect(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        nav: &mut Navigator,
        controls: &Controls,
    ) -> bool {
        use crate::path::MoveKind::{Ascend, Descend, Traverse};
        if !s.on_ground
            || !controls.active
            || controls.forward <= 0.
            || controls.sneak
            || !nav.active()
            || !matches!(&nav.goal, Some(Goal::RunAway { distance: 16., .. }))
            || self.ids.len() < 2
            || !self.coast(s)
        {
            return false;
        }
        let pack: Vec<_> = s
            .entities
            .iter()
            .filter(|e| {
                self.ids.contains(&e.id)
                    && e.alive
                    && e.hostile
                    && !e.health.is_some_and(|h| h <= 0.)
                    && matches!(
                        e.short_kind(),
                        "spider" | "zombie" | "zombie_villager" | "husk"
                    )
                    && (e.pos.y - s.pos.y).abs() <= 2.5
                    && e.pos.distance_sqr(s.pos) < 256.
            })
            .map(|e| e.pos)
            .collect();
        if pack.len() < 2 {
            return false;
        }
        let gap = |p: BlockPos| {
            pack.iter()
                .map(|e| p.bottom_center().sub(*e).horizontal_length())
                .fold(f64::INFINITY, f64::min)
        };
        let feet = s.feet();
        let initial = gap(feet);
        let Some(end) = nav.moves.iter().skip(nav.index).take(3).last() else {
            return false;
        };
        if initial < 6. || gap(end.to) > initial - 0.85 {
            return false;
        }
        let mut score = f64::NEG_INFINITY;
        let mut best = Vec::new();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut lane = Vec::new();
            let mut from = feet;
            for _ in 0..3 {
                let Some(mut step) = [(0, Traverse), (1, Ascend), (-1, Descend)]
                    .into_iter()
                    .find_map(|(y, kind)| {
                        return_path::surface_step(s, w, from, from.offset(x, y, z), kind)
                    })
                else {
                    break;
                };
                from = step.to;
                if gap(from) < initial - 0.45 {
                    break;
                }
                step.sprint = step.kind == Traverse && nav.settings.allow_sprint;
                lane.push(step);
            }
            let finish = lane.last().map_or(0., |m| gap(m.to));
            let value = finish + lane.len() as f64 * 0.25;
            if lane.len() >= 2 && finish >= initial - 0.15 && value > score {
                score = value;
                best = lane;
            }
        }
        if best.is_empty() {
            return false;
        }
        nav.moves = best;
        nav.index = 0;
        nav.segment_complete = false;
        nav.last_reason = Some("pack_flank".into());
        true
    }

    pub(super) fn observe(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        solo: bool,
        eating: bool,
    ) -> Vec<(i32, BlockPos)> {
        if !solo || s.food <= 6 {
            *self = Self::default();
            return vec![];
        }
        if s.millis >= self.until {
            *self = Self::default();
        }
        let hit = s.hurt_time > 0 || s.damage_taken > 0.;
        // A compromised scout without a meal used to stand still between
        // the normal duel and escape policies until the first damage event.
        // Require two visible walkers, one already in striking distance.
        // Once started, proximity alone cannot extend the deadline.
        let anticipate = self.ids.is_empty()
            && !eating
            && s.health <= 14.
            && s.on_ground
            && !s.using_item
            && !s.blocking;
        if !hit && !anticipate && self.ids.is_empty() {
            return vec![];
        }
        let mut visible = vec![];
        for e in &s.entities {
            if !e.hostile
                || !e.alive
                || e.is_player
                || !e.pos.is_finite()
                || e.health.is_some_and(|h| h <= 0.)
                || !matches!(
                    e.short_kind(),
                    "spider" | "zombie" | "zombie_villager" | "husk"
                )
            {
                continue;
            }
            let d = e.pos.distance_sqr(s.pos);
            if d < 16. * 16.
                && (self.ids.contains(&e.id) || d < 10. * 10.)
                && crate::combat::line_of_sight(w, s.eye(), e.eye())
            {
                visible.push((e.id, e.pos.block(), d));
            }
        }
        visible.sort_unstable_by(|a, b| a.2.total_cmp(&b.2));
        visible.truncate(8);
        let imminent =
            anticipate && visible.len() >= 2 && visible[0].2 <= 3.5 * 3.5 && visible[1].2 < 7. * 7.;
        if (hit || imminent)
            && visible.first().is_some_and(|e| e.2 < 5. * 5.)
            && (visible.len() >= 2 || s.health <= 10. || !self.ids.is_empty())
        {
            self.until = s.millis.saturating_add(15_000);
            self.ids = visible.iter().map(|e| e.0).collect();
        }
        if self.ids.is_empty() || eating && !hit && visible.iter().all(|e| e.2 >= 64.) {
            self.coast_until = 0;
            return vec![];
        }
        if !visible.iter().any(|e| self.ids.contains(&e.0)) {
            return vec![];
        }
        self.coast_until = s.millis.saturating_add(1200);
        visible.into_iter().map(|(id, p, _)| (id, p)).collect()
    }
}

impl Brain {
    pub(in crate::brain) fn escaping_pack(&self, s: &Snapshot) -> bool {
        self.campaign.as_ref().is_some_and(|c| c.pack.committed(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::MoveKind;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    fn reversal() -> (Pack, Snapshot, GridWorld, Navigator, Controls) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.health = 8.7;
        s.food = 20;
        s.on_ground = true;
        for id in 1..=3 {
            s.entities.push(EntityInfo {
                id,
                kind: "minecraft:zombie".into(),
                alive: true,
                hostile: true,
                height: 1.9,
                width: 0.6,
                pos: Vec3::new(0.5, 64., 2.5 + id as f64),
                ..Default::default()
            });
        }
        let mut pack = Pack::default();
        assert_eq!(pack.observe(&s, &sim.world, true, false).len(), 3);
        s.millis += 1500;
        for e in &mut s.entities {
            e.pos.z += 8.;
        }
        let tracked = pack.observe(&s, &sim.world, true, false);
        assert_eq!(tracked.len(), 3);
        let mut nav = Navigator::default();
        nav.start(
            Goal::RunAway {
                from: tracked.iter().map(|t| t.1).collect(),
                distance: 16.,
            },
            NavSettings {
                allow_break: false,
                allow_place: false,
                allow_water: false,
                allow_parkour: false,
                allow_sprint: true,
                max_fall: 1,
                ..Default::default()
            },
        );
        let mut from = s.feet();
        for _ in 0..3 {
            let to = from.offset(0, 0, 1);
            nav.moves.push(
                return_path::surface_step(&s, &sim.world, from, to, MoveKind::Traverse).unwrap(),
            );
            from = to;
        }
        let controls = nav.tick_escape(&s, &sim.world);
        assert!(controls.forward > 0.);
        (pack, s, sim.world, nav, controls)
    }

    #[test]
    fn stale_leg_cannot_spend_recently_won_separation() {
        let (p, s, w, mut n, c) = reversal();
        let goal = n.goal.clone();
        assert!(p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.goal, goal);
        assert_eq!(n.moves.last().unwrap().to, s.feet().offset(0, 0, -3));
        let away = n.tick_escape(&s, &w);
        assert!(away.forward > 0. && n.moves[0].sprint);
        assert!(!p.redirect(&s, &w, &mut n, &away));
    }

    #[test]
    fn flanks_on_dry_side_and_keeps_moving_when_flanks_close() {
        let (p, s, mut w, mut n, c) = reversal();
        for y in 0..3 {
            w.set(s.feet().offset(0, y, -1), "minecraft:stone");
        }
        w.set(s.feet().offset(2, 0, 0), "minecraft:lava");
        assert!(p.redirect(&s, &w, &mut n, &c));
        assert!(
            n.moves
                .iter()
                .all(|m| m.to.x < 0 && m.breaks.is_empty() && m.place.is_none())
        );
        assert!(n.tick_escape(&s, &w).forward > 0.);
        let (p, s, _, mut n, c) = reversal();
        w.set(s.feet().offset(-2, 0, 0), "minecraft:water");
        let before = n.moves.clone();
        assert!(!p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.moves, before);
        assert!(n.tick_escape(&s, &w).forward > 0.);
    }

    #[test]
    fn lone_or_expired_pursuit_never_rewrites_an_active_route() {
        let (p, mut s, w, mut n, c) = reversal();
        let before = n.moves.clone();
        let rest = s.entities.split_off(1);
        assert!(!p.redirect(&s, &w, &mut n, &c));
        s.entities.extend(rest);
        s.millis += 1201;
        assert!(!p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.moves, before);
    }
}
