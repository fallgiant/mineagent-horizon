//! A post-blast turn inside the sealed bedrock ring. The generic walk
//! excludes even fire adjacent to the route. Stay on a verified swept
//! corridor instead, with no pathfinding, sprint, jump or terrain edits.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Turn {
    from: Site,
    to: Site,
    leg: usize,
    start: u64,
}

impl Turn {
    fn points(self) -> [Vec3; 3] {
        let a = self.from.stand.bottom_center();
        // End the bend about five grounded walking pulses (5*0.098/0.454)
        // from the inset on the last axis. This avoids an extra sneak
        // correction while the growl window is running out.
        let target = self.to.inset_target();
        let bend = a.sub(self.to.outward());
        let axis = self.from.outward();
        let adjust = target.sub(bend).dot(axis) - 5. * 0.098 / 0.454;
        [a, bend.add(axis.scale(adjust.clamp(-0.055, 0.055))), target]
    }

    fn open(self, s: &Snapshot, w: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
        let swept = Aabb::new(
            Vec3::new(from.x.min(to.x) - 0.32, from.y, from.z.min(to.z) - 0.32),
            Vec3::new(
                from.x.max(to.x) + 0.32,
                from.y + 1.8,
                from.z.max(to.z) + 0.32,
            ),
        );
        self.to.clear_shift(w, from, to)
            && !Endgame::cloud_blocks(s, from, to)
            && hazard(s, to, 24.).is_none()
            && !s
                .entities
                .iter()
                .any(|e| e.alive && e.aabb().intersects(&swept))
    }

    fn valid(self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let mut pos = s.pos;
        s.on_ground
            && !s.sprinting
            && !s.sneaking
            && !s.using_item
            && (s.pos.y - self.to.stand.y as f64).abs() < 0.01
            && s.vel.horizontal_length() < 0.15
            && s.health >= 16.
            && s.damage_taken == 0.
            && s.hurt_time == 0
            && s.dragon_phase == Some(7)
            && !s.entities.iter().any(|e| Endgame::incoming_fireball(s, e))
            && s.tick.saturating_sub(self.start) <= 26
            && self.to.clear(w)
            && Cycle::safe_site(s, w, self.to)
            && !s.entities.iter().any(|e| {
                e.alive
                    && [self.to.foot, self.to.head]
                        .into_iter()
                        .any(|p| e.aabb().intersects(&Aabb::block(p)))
            })
            && self.points()[self.leg..].iter().all(|&target| {
                let dry = self.open(s, w, pos, target);
                pos = target;
                dry
            })
    }
}

impl Cycle {
    pub(super) fn start_ring(&mut self, s: &Snapshot, w: &dyn BlockView, old: Site) -> bool {
        if self.turns != 0
            || self.walks >= 4
            || self.uses == 0
            || self.uses != self.confirmed
            || self.placed != self.uses
            || !old.corner()
            || s.feet() != old.stand
            || !self.can_approach(s)
            || !self.clear_spent_corner(s, w, old)
            || !self
                .growl_since
                .is_some_and(|at| s.tick.checked_sub(at).is_some_and(|n| n <= 5))
            || s.vel.horizontal_length() > 0.009
            || opportunity(s, old, true)
            || !self.within_window(s, s.tick.saturating_add(32))
        {
            return false;
        }
        let Some((h, n)) = parts(s) else {
            return false;
        };
        if h.health != n.health || h.vel.length() > 0.01 || n.vel.length() > 0.01 {
            return false;
        }
        for (x, z, facing) in [
            (1, 0, "east"),
            (-1, 0, "west"),
            (0, 1, "south"),
            (0, -1, "north"),
        ] {
            if x * old.stand.x + z * old.stand.z != 0 {
                continue;
            }
            for side in [-1, 1] {
                let foot = old
                    .pillar()
                    .offset(2 * (x - z * side), 1, 2 * (z + x * side));
                let to = Site {
                    stand: old.pillar().offset(-x, 0, -z),
                    foot,
                    head: foot.offset(x, 0, z),
                    facing,
                };
                let turn = Turn {
                    from: old,
                    to,
                    leg: 0,
                    start: s.tick,
                };
                if ![h, n].into_iter().any(|p| {
                    p.pos.distance(to.head.center()) <= 4.2
                        && p.pos.add(p.vel.scale(32.)).distance(to.head.center()) <= 4.2
                }) || !turn.valid(s, w)
                {
                    continue;
                }
                self.ring = Some(turn);
                self.spent = None;
                self.turns += 1;
                self.walks += 1;
                self.centers = 0;
                self.fine_prep = None;
                return true;
            }
        }
        false
    }

    pub(super) fn ring_input(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let mut turn = self.ring?;
        if !turn.valid(s, w)
            || !self.can_approach(s)
            || !opportunity(s, turn.to, false)
            || !parts(s).is_some_and(|(h, n)| self.boss == Some(h.id) && h.health == n.health)
        {
            return None;
        }
        let mut input = Controls {
            active: true,
            ..Controls::idle()
        };
        self.status = Some("inside_turn");
        // On bedrock the carried horizontal velocity decays by 0.91*0.6.
        // Check the entire coast as well as the proposed walking pulse.
        let coast = s.pos.add(s.vel.horizontal().scale(1. / (1. - 0.546)));
        if !turn.open(s, w, s.pos, coast) {
            return None;
        }
        let points = turn.points();
        let delta = points[turn.leg].sub(coast).horizontal();
        if delta.length() <= 0.114 {
            if turn.leg < 2 {
                if turn.open(s, w, s.pos, points[turn.leg + 1]) {
                    turn.leg += 1;
                    self.ring = Some(turn);
                }
            } else if s.feet() == turn.to.stand && s.vel.horizontal_length() <= 0.009 {
                self.site = Some(turn.to);
                self.ring_aim = Some(turn.to.foot);
                self.ring = None;
            }
            return Some(input);
        }
        let end = coast.add(delta.normalize().scale(0.223));
        if turn.open(s, w, s.pos, end) && turn.open(s, w, coast, end) {
            input.yaw = Some(look_angles(s.pos, s.pos.add(delta)).0);
            input.forward = 1.;
        }
        Some(input)
    }
}
