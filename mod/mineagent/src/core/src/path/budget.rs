//! Share time across A* calls during one client tick. Only planner time counts,
//! so a busy observation phase cannot permanently starve the navigator.
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static REMAINING: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// Scope the aggregate A* budget to this thread and restore it on return
/// (including unwinding). Callers outside the game retain the full node budget.
pub fn with_tick_budget<T>(limit: Duration, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Duration>, Duration);
    impl Drop for Restore {
        fn drop(&mut self) {
            let used = self.1.saturating_sub(REMAINING.get().unwrap_or_default());
            REMAINING.set(self.0.map(|d| d.saturating_sub(used)));
        }
    }
    let limit = REMAINING.get().map_or(limit, |outer| outer.min(limit));
    let _restore = Restore(REMAINING.replace(Some(limit)), limit);
    work()
}

pub(super) fn measure<T>(work: impl FnOnce(Option<Instant>) -> T) -> T {
    let Some(remaining) = REMAINING.get() else {
        return work(None);
    };
    let start = Instant::now();
    let result = work(start.checked_add(remaining));
    REMAINING.set(Some(remaining.saturating_sub(start.elapsed())));
    result
}
