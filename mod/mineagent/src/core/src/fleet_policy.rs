//! December 15 MineAgent excavation and recovery policies.
//!
//! Times are monotonic milliseconds. Call scan only after a complete loaded-area
//! scan, and include any late server observations before deciding completion.
//! Block indices run in ascending Y, Z, X order with X changing fastest.

use crate::geom::Vec3;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Wait,
    Build,
    Replan,
    Complete,
    Stalled,
}

#[derive(Debug, Clone)]
pub struct ExcavationPlan {
    layer: usize,
    /// Inclusive bounds, valid after the first Build.
    pub first: usize,
    pub last: usize,
    pub replans: u32,
    best: Option<usize>,
    retries: u8,
    advanced_at: u64,
    issued_at: u64,
    idle_since: Option<u64>,
}

impl ExcavationPlan {
    /// The caller validates the cuboid and passes its X by Z cross-section.
    pub fn new(layer: usize) -> Self {
        assert!(layer > 0, "an excavation layer must contain cells");
        Self {
            layer,
            first: 0,
            last: 0,
            replans: 0,
            best: None,
            retries: 0,
            advanced_at: 0,
            issued_at: 0,
            idle_since: None,
        }
    }

    pub fn scan(
        &mut self,
        outstanding: &BTreeSet<usize>,
        now_ms: u64,
        running: bool,
        blocked: bool,
    ) -> Action {
        let Some(&top) = outstanding.last() else {
            return Action::Complete;
        };
        let initial = self.best.is_none();
        // Replacing and removing the same scaffold cannot renew the budget.
        if self.best.is_none_or(|best| outstanding.len() < best) {
            self.best = Some(outstanding.len());
            self.advanced_at = now_ms;
            self.retries = 0;
        }
        if now_ms.saturating_sub(self.advanced_at) >= 30_000 {
            return Action::Stalled;
        }
        if running {
            self.idle_since = None
        } else {
            self.idle_since.get_or_insert(now_ms);
        }
        let stopped = self
            .idle_since
            .is_some_and(|t| now_ms.saturating_sub(t) >= 2_000);
        let next_band = initial || outstanding.range(self.first..=self.last).next().is_none();
        if !next_band {
            if !stopped
                && !blocked
                && now_ms.saturating_sub(self.issued_at.max(self.advanced_at)) < 10_000
            {
                return Action::Wait;
            }
            if self.retries >= 2 {
                return if stopped || blocked {
                    Action::Stalled
                } else {
                    Action::Wait
                };
            }
            self.retries += 1;
            self.replans += 1;
        }
        // Two levels normally, then one level, then just the highest cell.
        let base = top - top % self.layer;
        self.first = if next_band {
            base.saturating_sub(self.layer)
        } else {
            base
        };
        self.last = base.saturating_add(self.layer - 1);
        if !next_band && self.retries == 2 {
            self.first = top;
            self.last = top;
        }
        self.issued_at = now_ms;
        self.idle_since = None;
        if next_band {
            Action::Build
        } else {
            Action::Replan
        }
    }
}

/// Predicted client air cannot release a cell. Only server observations can.
/// Invoke require for initially solid cells and observe for live block updates.
#[derive(Debug, Default, Clone)]
pub struct ClearanceEvidence {
    pending: BTreeSet<usize>,
}

impl ClearanceEvidence {
    pub fn require(&mut self, index: usize) {
        self.pending.insert(index);
    }
    pub fn observe(&mut self, index: usize, air: bool) -> bool {
        if air {
            self.pending.remove(&index)
        } else {
            self.require(index);
            false
        }
    }
    pub fn cleared(&self, index: usize, air: bool) -> bool {
        air && !self.pending.contains(&index)
    }
    pub fn include_pending(&self, outstanding: &mut BTreeSet<usize>) {
        outstanding.extend(self.pending.iter().copied());
    }
    pub fn complete(&self) -> bool {
        self.pending.is_empty()
    }
    pub fn reset(&mut self) {
        self.pending.clear()
    }
}

/// One instance per worker/job. Recovery can pause building, never air rescue.
#[derive(Debug, Default, Clone)]
pub struct BuilderRecovery {
    pub pending: bool,
    pub attempts: u8,
    retry_at: u64,
    breaks: u64,
    refills: u8,
    first_refill: u64,
    refill_breaks: u64,
    anchor: Vec3,
}

impl BuilderRecovery {
    /// Call once per completed refill. Report the third unproductive refill once.
    pub fn water_loop(&mut self, now_ms: u64, confirmed: u64, pos: Vec3) -> bool {
        if self.refills == 0
            || now_ms.saturating_sub(self.first_refill) > 30_000
            || confirmed != self.refill_breaks
            || pos.distance_sqr(self.anchor) > 9.0
        {
            self.first_refill = now_ms;
            self.refill_breaks = confirmed;
            self.anchor = pos;
            self.refills = 0;
        }
        self.refills = self.refills.saturating_add(1);
        self.refills == 3
    }

    pub fn blocked(&mut self, now_ms: u64, confirmed: u64) {
        self.pending = true;
        self.breaks = confirmed;
        self.retry_at = now_ms.saturating_add(3_000);
    }
    pub fn break_confirmed(&self, confirmed: u64) -> bool {
        self.pending && confirmed > self.breaks
    }
    pub fn try_detour(&mut self, now_ms: u64) -> bool {
        if !self.pending || now_ms < self.retry_at || self.attempts >= 2 {
            return false;
        }
        self.attempts += 1;
        self.retry_at = now_ms.saturating_add(5_000);
        true
    }
    pub fn reset(&mut self) {
        *self = Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overnight_dig_advances_without_gaps() {
        for layer in [1, 4, 64, 256] {
            let mut plan = ExcavationPlan::new(layer);
            let mut work = (0..150 * layer).collect::<BTreeSet<_>>();
            for i in 0..75 {
                assert_eq!(plan.scan(&work, i * 8_000, true, false), Action::Build);
                let end = (150 - 2 * i as usize) * layer;
                assert_eq!((plan.first, plan.last), (end - 2 * layer, end - 1));
                work.split_off(&plan.first);
            }
            assert_eq!(plan.scan(&work, 600_000, false, false), Action::Complete);
        }
    }

    #[test]
    fn scaffold_churn_does_not_count_as_progress() {
        let mut plan = ExcavationPlan::new(64);
        let mut work = (0..124 * 64).collect::<BTreeSet<_>>();
        assert_eq!(plan.scan(&work, 0, false, false), Action::Build);
        assert_eq!(plan.scan(&work, 9_999, true, false), Action::Wait);
        assert_eq!(plan.scan(&work, 10_000, true, false), Action::Replan);
        assert_eq!(plan.first, 123 * 64);
        work.insert(140 * 64);
        assert_eq!(plan.scan(&work, 11_000, true, false), Action::Wait);
        work.remove(&(140 * 64));
        assert_eq!(plan.scan(&work, 20_000, true, false), Action::Replan);
        assert_eq!((plan.first, plan.last), (124 * 64 - 1, 124 * 64 - 1));
        assert_eq!(plan.scan(&work, 30_000, true, false), Action::Stalled);
        assert_eq!(plan.replans, 2);
    }

    #[test]
    fn server_evidence_overrules_local_air() {
        let mut evidence = ClearanceEvidence::default();
        evidence.require(33);
        assert!(!evidence.cleared(33, true));
        assert!(evidence.observe(33, true));
        assert!(!evidence.observe(33, true));
        assert!(evidence.cleared(33, true));
        let mut work = BTreeSet::new();
        assert!(!evidence.observe(33, false));
        evidence.include_pending(&mut work);
        assert_eq!(work, BTreeSet::from([33]));
        assert!(!evidence.complete());
        evidence.reset();
        assert!(evidence.complete());
    }

    #[test]
    fn air_loop_is_local_and_stops_after_a_break() {
        let mut guard = BuilderRecovery::default();
        let pos = Vec3::new(431.5, 62.5, 1562.5);
        for i in 0..4 {
            assert_eq!(guard.water_loop(i * 4_000, 3, pos), i == 2);
        }
        assert!(!guard.water_loop(15_000, 4, pos));
        assert!(!guard.water_loop(16_000, 4, pos));
        assert!(!guard.water_loop(17_000, 4, pos.add(Vec3::new(3.01, 0.0, 0.0))));
    }

    #[test]
    fn detours_require_confirmed_progress_to_renew() {
        let mut guard = BuilderRecovery::default();
        guard.blocked(0, 3);
        for ms in [2_999, 3_000, 7_999, 8_000] {
            assert_eq!(guard.try_detour(ms), ms == 3_000 || ms == 8_000);
        }
        guard.blocked(9_000, 3);
        assert!(!guard.try_detour(30_000));
        assert!(!guard.break_confirmed(3));
        assert!(guard.break_confirmed(4));
        guard.reset();
        assert!(!guard.pending);
        assert_eq!(guard.attempts, 0);
    }
}
