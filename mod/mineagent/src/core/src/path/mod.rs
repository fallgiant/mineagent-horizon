//! Baritone-class navigation: an A* over block positions with tick-denominated movement costs,
//! parkour, pillaring, bridging, mining through obstacles, water and fall handling, and
//! segmented long-distance paths that re-plan from the best reached node when the goal lies
//! beyond loaded terrain.

pub mod astar;
mod budget;
pub use budget::with_tick_budget;
pub mod executor;
pub mod goals;
pub mod moves;
mod policy;
mod precision;
pub(crate) mod surface;

pub use astar::{plan, PlanResult};
pub use goals::Goal;
pub use moves::{Move, MoveKind, PathContext};

/// Vanilla-derived movement costs in ticks (Baritone's ActionCosts).
pub mod cost {
    pub const WALK_ONE_BLOCK: f64 = 20.0 / 4.317;
    pub const SPRINT_ONE_BLOCK: f64 = 20.0 / 5.612;
    pub const SNEAK_ONE_BLOCK: f64 = 20.0 / 1.3;
    pub const WALK_IN_WATER: f64 = 20.0 / 2.2;
    pub const LADDER_UP_ONE: f64 = 20.0 / 2.35;
    pub const LADDER_DOWN_ONE: f64 = 20.0 / 3.0;
    pub const INF: f64 = 1_000_000.0;
    /// Extra ticks for jumping onto a block one higher (FALL_1_25 - FALL_0_25 in Baritone).
    pub fn jump_one_block() -> f64 {
        fall_ticks(1.25) - fall_ticks(0.25)
    }
    /// Ticks to free-fall `distance` blocks from rest, simulating vanilla gravity and drag.
    pub fn fall_ticks(distance: f64) -> f64 {
        if distance <= 0.0 {
            return 0.0;
        }
        let (mut v, mut fallen, mut ticks) = (0.0f64, 0.0f64, 0.0f64);
        while fallen < distance && ticks < 400.0 {
            v = (v - 0.08) * 0.98;
            let step = -v;
            if fallen + step >= distance {
                return ticks + (distance - fallen) / step;
            }
            fallen += step;
            ticks += 1.0;
        }
        ticks
    }
    /// Baritone's default block placement penalty and the break penalty added to dig time.
    pub const PLACE_ONE_BLOCK: f64 = 20.0;
    pub const BREAK_ADDITIONAL: f64 = 2.0;
}

#[cfg(test)]
mod regression;
