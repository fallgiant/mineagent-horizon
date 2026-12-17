//! A visible entrance can lie around a fountain or behind another fork.
//! Keep the actually seen floor, never an inferred route through the door.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Entrance {
    door: BlockPos,
    iron: bool,
    via: BlockPos,
    stance: BlockPos,
    after: u64,
    sent: u8,
}

impl Doors {
    pub(super) fn remember(&mut self, door: BlockPos, iron: bool, via: BlockPos, stance: BlockPos) {
        if let Some(m) = self.entrances.iter_mut().find(|m| m.door == door) {
            if m.iron == iron && (via == stance || m.via != m.stance) {
                m.via = via;
                m.stance = stance;
            }
            return;
        }
        if self.entrances.len() == 16 {
            self.entrances.remove(0);
        }
        self.entrances.push(Entrance {
            door,
            iron,
            via,
            stance,
            after: 0,
            sent: 0,
        });
    }

    pub(super) fn forget(&mut self, door: BlockPos) {
        self.entrances.retain(|e| e.door != door);
    }

    // Recheck the opening even when headed only to a previous lookout.
    // All interaction (including a fresh visible door) stays in next().
    fn intact(e: &Entrance, w: &dyn BlockView) -> bool {
        let p = e.door;
        let dx = (p.x - e.stance.x).signum();
        let dz = (p.z - e.stance.z).signum();
        let kind = if e.iron { "iron_door" } else { "oak_door" };
        let Some((lo, hi)) = w.state_string(p).zip(w.state_string(p.up())) else {
            return false;
        };
        footing(w, p.down())
            && [p, p.up()]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| b.id == kind))
            && property(&lo, "open") == Some("false")
            && property(&hi, "open") == Some("false")
            && property(&lo, "half") == Some("lower")
            && property(&hi, "half") == Some("upper")
            && property(&lo, "facing") == property(&hi, "facing")
            && [Some(face(dx, dz)), Some(face(-dx, -dz))].contains(&property(&lo, "facing"))
            && (!e.iron || buttons(w, p, dx, dz).is_some())
            && dry(w, e.stance)
            && footing(w, e.stance.down())
            && [-1, 1].into_iter().all(|k| {
                let q = p.offset(k * dx, 0, k * dz);
                (dry(w, q) && footing(w, q.down())) || (!e.iron && recessed_tread(w, q))
            })
    }

    pub(in crate::endgame) fn revisit(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if self.attempt.is_some()
            || self.crossing.is_some()
            || !s.on_ground
            || !dry(w, f)
            || s.using_item
            || s.screen_open
            || s.menu.is_some()
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
        {
            return None;
        }
        let mut choices = Vec::new();
        for (i, e) in self.entrances.iter().enumerate() {
            let arriving = f == e.via && e.via != e.stance;
            if f == e.stance
                || e.sent >= 3
                || s.tick < e.after && !arriving
                || self
                    .alignment
                    .is_some_and(|(p, t)| p == e.door && s.tick.saturating_sub(t) < 120)
                || self
                    .recent
                    .iter()
                    .any(|&(p, t)| p == e.door && s.tick.saturating_sub(t) < 400)
                || f.dist_sqr(e.via) > 18 * 18
            {
                continue;
            }
            let to = if arriving {
                if !stronghold_visible(s, w, e.stance.down()) {
                    continue;
                }
                e.stance
            } else {
                e.via
            };
            choices.push((!arriving, e.sent, f.dist_sqr(to), i, to));
        }
        choices.sort_unstable();
        for (_, _, _, i, to) in choices.into_iter().take(2) {
            let e = &mut self.entrances[i];
            // A blocked pair must not starve the rest of the queue.
            e.after = s.tick.saturating_add(40);
            if !Self::intact(e, w) || !footing(w, to.down()) {
                continue;
            }
            if let Some((tool, args)) = checked_leg(s, w, to, false, |r| {
                r.moves.len() <= 18
                    && r.moves.iter().all(|m| {
                        gallery::steady_tread(w, m.to)
                            && !s.entities.iter().any(|a| {
                                a.alive
                                    && (a.hostile || a.targeting_me || a.fuse_lit)
                                    && a.pos.distance_sqr(m.to.center()) < 49.
                            })
                    })
            }) {
                e.sent += 1;
                e.after = s.tick.saturating_add(160);
                if to == e.stance {
                    self.alignment = Some((e.door, s.tick));
                }
                return Some((tool, args.with("galleryEntrance", true)));
            }
        }
        None
    }
}
