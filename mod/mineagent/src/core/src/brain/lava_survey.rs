//! Bound repeated walks over the same valley during the default surface
//! lava search. This is separate from charging the campaign's leg budget.
use super::{BlockPos, Json, VecDeque, horizontal_dist_sqr};

const HISTORY: usize = 48;
const REPEATS: u8 = 3;

#[derive(Default)]
pub(super) struct Survey {
    arrivals: VecDeque<BlockPos>,
    pending: Option<BlockPos>,
    repeated: u8,
    pub(super) exhausted: bool,
}

impl Survey {
    // Only the automatic policy may shorten a search. An explicit
    // number of legs still has its existing aggregate budget and stall
    // limits, and a requested survey does not inherit the default cutoff.
    pub(super) fn automatic(stage: &Json) -> bool {
        stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true)
            && stage.get("lakeSearchLegs").is_none()
            && stage.get("surveyLakes").is_none()
            && ["allowBreak", "allowPlace", "speedcast", "explore"]
                .iter()
                .all(|k| stage.b(k) != Some(false))
    }

    // Adjacent 16-block legs overlap normally. Require an actual excursion
    // at least two strides away before calling a nearby endpoint a revisit.
    // Keep a distinct elevation band for cliffs and overlapping galleries.
    fn revisits(&self, p: BlockPos) -> bool {
        if self.arrivals.len() < 8 {
            return false;
        }
        let mut left = false;
        for (i, &q) in self.arrivals.iter().rev().enumerate() {
            let d = horizontal_dist_sqr(p, q);
            if i >= 3 && left && d <= 20 * 20 && p.y.abs_diff(q.y) <= 8 {
                return true;
            }
            left |= d >= 32 * 32;
        }
        false
    }

    // Called after direct and remembered bank approaches have first refusal,
    // only for an otherwise chargeable blind surface leg. An outbound escape
    // is always allowed. Issuing a waypoint does not prove it was visited.
    pub(super) fn begin(&mut self, destination: BlockPos) -> bool {
        if self.exhausted || self.repeated >= REPEATS && self.revisits(destination) {
            self.exhausted = true;
            return false;
        }
        self.pending = Some(destination);
        true
    }

    pub(super) fn finish(&mut self, arrival: Option<BlockPos>) {
        let Some(goal) = self.pending.take() else {
            return;
        };
        let Some(p) = arrival else { return };
        if p.y < 48 || p.dist_sqr(goal) > 1 {
            return;
        }
        self.repeated = if self.revisits(p) {
            self.repeated.saturating_add(1)
        } else {
            0
        };
        if self.arrivals.len() == HISTORY {
            self.arrivals.pop_front();
        }
        self.arrivals.push_back(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, z: i32) -> BlockPos {
        BlockPos::new(x, 64, z)
    }

    fn loop_back() -> Survey {
        // Two parallel tracks separated by a resupply detour. Neither a
        // hypothetical goal nor the supply trip is a paid arrival.
        let mut s = Survey::default();
        for i in 0..10 {
            let p = at(i * 16, 0);
            assert!(s.begin(p));
            s.finish(Some(p));
        }
        for i in (2..=4).rev() {
            let p = at(i * 16, 18);
            assert!(s.begin(p));
            s.finish(Some(p));
        }
        assert_eq!(s.repeated, REPEATS);
        s
    }

    #[test]
    fn next_repeat_yields_but_a_verified_outbound_leg_can_break_the_loop() {
        let mut s = loop_back();
        assert!(!s.begin(at(16, 18)));
        assert!(s.exhausted);
        assert_eq!(s.arrivals.len(), 13);
        let mut s = loop_back();
        let escape = at(32, 34);
        assert!(s.begin(escape));
        s.finish(Some(escape));
        assert_eq!(s.repeated, 0);
        assert!(s.begin(at(16, 18)));
    }

    #[test]
    fn interrupted_or_unrelated_arrivals_do_not_count_or_renew_the_search() {
        let mut s = loop_back();
        for arrival in [None, Some(at(17, 2)), Some(at(48, 39))] {
            assert!(s.begin(at(32, 34)));
            s.finish(arrival);
            s.finish(Some(at(32, 34)));
        }
        assert_eq!(s.repeated, REPEATS);
        assert_eq!(s.arrivals.len(), 13);
        assert!(s.begin(at(16, 18).offset(0, 10, 0)), "different ledge");
    }

    #[test]
    fn slow_forward_progress_never_counts_as_a_loop_and_memory_is_bounded() {
        let mut s = Survey::default();
        for i in 0..100 {
            let p = at(4 * i, 0);
            assert!(s.begin(p));
            s.finish(Some(p));
            assert_eq!(s.repeated, 0);
        }
        assert_eq!(s.arrivals.len(), HISTORY);
    }

    #[test]
    fn automatic_cutoff_does_not_change_explicit_settings() {
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        assert!(Survey::automatic(&stage));
        for explicit in [
            stage.clone().with("lakeSearchLegs", 0),
            stage.clone().with("lakeSearchLegs", 128),
            stage.clone().with("surveyLakes", true),
            stage.clone().with("surveyLakes", false),
            stage.clone().with("allowBreak", false),
            stage.clone().with("speedcast", false),
            stage.clone().with("goal", "portal"),
        ] {
            assert!(!Survey::automatic(&explicit));
        }
    }
}
