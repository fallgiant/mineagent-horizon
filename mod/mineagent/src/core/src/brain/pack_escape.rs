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
        let anticipate = self.ids.is_empty() && !eating && s.health <= 14.
            && s.on_ground && !s.using_item && !s.blocking;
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
        let imminent = anticipate && visible.len() >= 2
            && visible[0].2 <= 3.5 * 3.5 && visible[1].2 < 7. * 7.;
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
