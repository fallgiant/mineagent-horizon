//! Counters for full bank surveys. No world reference, retained route or
//! decision input. Counts describe samples, never the contents of a chunk.
use super::{BlockPos, Json, Purpose, Snapshot};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Totals {
    sequence: u64,
    sessions: BTreeMap<&'static str, u64>,
    latest: Json,
}

#[derive(Default)]
pub(super) struct Scan {
    pub seeds: usize,
    pub witness: Option<BlockPos>,
    pub intermediate: bool,
    pub visible: usize,
    pub nearest: Option<i64>,
    pub visible_nearest: Option<i64>,
    pub largest: usize,
    pub banks: usize,
    pub routes: usize,
    pub reached: usize,
    pub previews: usize,
    pub compact: usize,
    pub compact_valid: usize,
    pub suppressed: usize,
    pub horizon: bool,
    pub horizon_cut: bool,
    pub horizon_columns: usize,
    pub horizon_thin: usize,
    pub horizon_range_sq: i32,
    pub capped: bool,
    pub reads: usize,
    pub denied: bool,
    pub missing: usize,
}

impl Scan {
    pub fn seed(&mut self, range_sq: i64, visible: bool) {
        self.nearest = Some(self.nearest.map_or(range_sq, |n| n.min(range_sq)));
        if visible {
            self.visible += 1;
            self.visible_nearest = Some(self.visible_nearest.map_or(range_sq, |n| n.min(range_sq)));
        }
    }

    fn outcome(&self, purpose: Purpose) -> &'static str {
        if self.denied {
            "read_limit"
        } else if self.seeds == 0 {
            "no_sampled_source"
        } else if self.visible == 0 {
            "no_visible_source"
        } else if self.largest == 0 {
            "no_open_surface"
        } else if purpose == Purpose::CastFrame && self.largest < 10 {
            "insufficient_donors"
        } else if self.banks == 0 {
            "no_bank"
        } else if self.previews != 0 {
            "site_rejected"
        } else if self.routes != 0 {
            "no_dry_route"
        } else if self.compact != 0 {
            "rim_rejected"
        } else if self.suppressed != 0 {
            "recently_failed"
        } else {
            "no_eligible_bank"
        }
    }
}

impl Totals {
    fn record(&mut self, s: &Snapshot, outcome: &'static str, details: Json) {
        self.sequence += 1;
        *self.sessions.entry(outcome).or_default() += 1;
        self.latest = details
            .with("sequence", self.sequence)
            .with("tick", s.tick)
            .with("origin", s.feet().arr())
            .with("outcome", outcome);
    }

    pub fn skip(&mut self, s: &Snapshot, reason: &'static str) {
        self.record(s, reason, Json::obj().with("scanned", false));
    }

    pub fn finish(
        &mut self,
        s: &Snapshot,
        purpose: Purpose,
        scan: &Scan,
        result: Option<(BlockPos, BlockPos)>,
    ) {
        let outcome = match result {
            Some(_) if scan.intermediate => "reacquire_pool",
            Some((bank, _)) if bank == s.feet() => "at_bank",
            Some(_) => "approach",
            None => scan.outcome(purpose),
        };
        let distance = |n: i64| (n as f64).sqrt();
        let mode = match purpose {
            Purpose::FillBucket => "fill",
            Purpose::CastFrame => "cast",
            Purpose::CastOrCool => "cast_or_cool",
            _ => "cool",
        };
        self.record(
            s,
            outcome,
            Json::obj()
                .with("scanned", true)
                .with("mode", mode)
                .with("seeds", scan.seeds)
                .with("visibleSeeds", scan.visible)
                .with("nearestTested", scan.nearest.map(distance))
                .with("nearestVisible", scan.visible_nearest.map(distance))
                .with("largestOpenPool", scan.largest)
                .with("bankCandidates", scan.banks)
                .with("routesTested", scan.routes)
                .with("dryRoutes", scan.reached)
                .with("siteChecks", scan.previews)
                .with("rimChecks", scan.compact)
                .with("validRims", scan.compact_valid)
                .with("excludedBanks", scan.suppressed)
                .with("reads", scan.reads)
                .with("unknown", scan.missing)
                .with("readDenied", scan.denied)
                .with("horizon", scan.horizon)
                .with("horizonBudgetStop", scan.horizon_cut)
                .with("horizonColumns", scan.horizon_columns)
                .with("horizonThin", scan.horizon_thin)
                .with("horizonRange", (scan.horizon_range_sq as f64).sqrt())
                .with("candidateLimit", scan.capped)
                .with("waypoint", result.filter(|_| scan.intermediate).map(|r| r.1.arr()))
                .with("bank", result.filter(|_| !scan.intermediate).map(|r| r.0.arr())),
        );
    }

    pub fn report(&self) -> Json {
        if self.sequence == 0 {
            return Json::Null;
        }
        let mut tally = Json::obj();
        for (reason, n) in &self.sessions {
            tally.set(reason, *n);
        }
        self.latest.clone().with("totals", tally)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejection_is_the_furthest_confirmed_stage() {
        let mut scan = Scan::default();
        let purpose = Purpose::CastFrame;
        assert_eq!(scan.outcome(purpose), "no_sampled_source");
        scan.seeds = 2;
        scan.seed(4, false);
        assert_eq!(scan.outcome(purpose), "no_visible_source");
        scan.seed(25, true);
        assert_eq!((scan.nearest, scan.visible_nearest), (Some(4), Some(25)));
        assert_eq!(scan.outcome(purpose), "no_open_surface");
        scan.largest = 9;
        assert_eq!(scan.outcome(purpose), "insufficient_donors");
        assert_eq!(scan.outcome(Purpose::CoolEdge), "no_bank");
        scan.largest = 10;
        assert_eq!(scan.outcome(purpose), "no_bank");
        scan.banks = 1;
        scan.compact = 1;
        assert_eq!(scan.outcome(purpose), "rim_rejected");
        scan.routes = 1;
        assert_eq!(scan.outcome(purpose), "no_dry_route");
        scan.previews = 1;
        assert_eq!(scan.outcome(purpose), "site_rejected");
        scan.denied = true;
        assert_eq!(scan.outcome(purpose), "read_limit");
    }
}
