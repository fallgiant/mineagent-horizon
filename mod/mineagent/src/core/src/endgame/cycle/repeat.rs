//! An observed takeoff ends the scored attempt permanently. During ordinary
//! combat a later, independent landing can still spend the remaining beds.
use super::*;

#[derive(Default)]
pub(super) struct Recovery {
    first: Option<Box<Json>>,
    extra: u8,
    boss: Option<i32>,
    pub(super) spent: u32,
    abandoned: u32,
    damage: f32,
    airborne: Option<u64>,
    pub(super) disabled: bool,
}

impl Recovery {
    pub(super) fn prior_blast(&self) -> bool {
        self.spent > self.abandoned
    }

    pub(super) fn report(&self, current: Json) -> Json {
        let Some(first) = &self.first else {
            return current;
        };
        let mut out = first.as_ref().clone();
        out.set(
            "laterPerch",
            current
                .with("attempt", self.extra as u32)
                .with("priorUses", self.spent - self.abandoned)
                .with("priorUnfired", self.abandoned)
                .with("priorDamage", self.damage as f64),
        );
        out
    }
}

impl Cycle {
    // A late crystal sighting gives conventional combat priority again.
    // Never interrupt a bed receipt or leave a placed bed unattended.
    pub(super) fn repeat_lost(&self, s: &Snapshot) -> bool {
        self.repeat.boss.is_some_and(|boss| {
            parts(s).is_some_and(|(h, _)| h.id != boss)
                || !self.waiting
                    && self.placing.is_none()
                    && (matches!(s.dragon_phase, Some(0 | 1 | 8))
                        || s.entities
                            .iter()
                            .any(|e| e.alive && e.short_kind() == "end_crystal"))
        })
    }

    // A cloud can force evacuation after a placement, even after a
    // successful opening hit. Never resume the old placement or credit it
    // as damage. Charge exactly one unfired bed to the original inventory.
    fn interrupted_placement(&self) -> Option<(u64, i32)> {
        let (landed, boss) = self.first_perch?;
        let placed = self.placing.as_ref()?.confirmed?;
        let hazard = self.bed_cloud?;
        let accounted = if self.uses == 0 {
            self.boss.is_none() && self.bed_hazard == Some(("area_effect_cloud", hazard))
        } else {
            self.boss == Some(boss)
                && self.first > 0
                && self.after.is_some_and(|hp| hp > 0.)
                && self.use_tick >= landed
                && self.use_tick < placed
        };
        (self.status == Some("budget")
            && self.failures == 1
            && self.repeat.extra == 0
            && accounted
            && self.confirmed == self.uses
            && self.placed == self.uses + 1
            && self.placed < 8
            && self.site.is_some()
            && !self.lift_requested
            && hazard >= placed
            && hazard >= landed)
            .then_some((hazard, boss))
    }

    fn orbit_anchor(&self) -> Option<(u64, i32)> {
        self.interrupted_placement()
            .or_else(|| Some((self.use_tick, self.boss?)))
    }

    fn eligible_repeat(&self) -> bool {
        if self.interrupted_placement().is_some() {
            return !self.repeat.disabled && !self.waiting && !self.lift.active();
        }
        // A long first descent can exhaust the action deadline while the
        // dragon is still breathing. Keep that failure in the scored report.
        // Only the same continuously tracked perch with a verified seated
        // hit can earn a later opportunity after a separately observed orbit.
        let closed = match (self.status, self.failures) {
            (Some("window_closed"), 0) => self.window_ended,
            (Some("budget"), 1) => {
                self.first > 0
                    && self
                        .first_perch
                        .is_some_and(|(at, id)| Some(id) == self.boss && self.use_tick >= at)
            }
            _ => false,
        };
        closed
            && !self.repeat.disabled
            && self.repeat.extra < 2
            && self.confirmed > 0
            && self.confirmed == self.uses
            && self.placed == self.uses
            && self.repeat.spent + self.uses < 8
            && self.after.is_some_and(|hp| hp > 0.)
            && self.placing.is_none()
            && !self.waiting
            && !self.lift.active()
    }

    pub(super) fn record_orbit(&mut self, s: &Snapshot) {
        if !self.eligible_repeat() {
            return;
        }
        let Some((at, boss)) = self.orbit_anchor() else {
            return;
        };
        if !solo(s, self.lab) || s.dragon_phase == Some(9) || s.tick < at {
            self.repeat.disabled = true;
            return;
        }
        if let Some((h, _)) = parts(s) {
            if h.id != boss {
                self.repeat.disabled = true;
            } else if matches!(s.dragon_phase, Some(0 | 1)) {
                self.repeat.airborne = Some(s.tick);
            }
        }
    }

    pub(super) fn try_repeat(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let Some((anchor, boss)) = self.orbit_anchor() else {
            return false;
        };
        if !self.eligible_repeat()
            || !matches!(s.dragon_phase, Some(2 | 3))
            || !self
                .repeat
                .airborne
                .is_some_and(|at| at > anchor && s.tick > at)
            || s.tick.saturating_sub(anchor) < 20
            || !ready(s)
            || s.health < 17.
            || s.food < 16
            || s.hurt_time != 0
            || s.damage_taken != 0.
            || !s.on_ground
            || s.pos.horizontal_length() > 38.
            || bed(s).is_none()
            || !parts(s).is_some_and(|(h, n)| h.id == boss && h.health == n.health)
            || s.entities
                .iter()
                .any(|e| e.alive && e.short_kind() == "end_crystal")
            || s.tick < self.next_orbit_probe
        {
            return false;
        }
        // Do not interrupt crystal clearing or hold controls for a hypothetical
        // future approach. A completely fresh covered route must exist now.
        self.next_orbit_probe = s.tick.saturating_add(10);
        let mut next = Self {
            lab: self.lab,
            ..Default::default()
        };
        // Preview the same post-blast geometry the accepted approach will
        // recheck. Do not transfer the score until a route actually exists.
        let unfired = u32::from(self.interrupted_placement().is_some());
        next.repeat.abandoned = self.repeat.abandoned + unfired;
        next.repeat.spent = self.repeat.spent + self.uses + unfired;
        if next.approach_plan(s, w).is_none() {
            return false;
        }
        next.repeat.first = self
            .repeat
            .first
            .take()
            .or_else(|| Some(Box::new(self.window_report())));
        next.repeat.boss = Some(boss);
        next.repeat.extra = self.repeat.extra + 1;
        next.repeat.damage = self.repeat.damage + self.damage;
        *self = next;
        true
    }
}
