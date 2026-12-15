//! A snapshot of navigation risks for one search. Rebuilt for each replan so
//! changed terrain, inventory and moving mobs don't poison future searches.
use super::moves::{Move, MoveKind};
use crate::blocks::{BlockInfo, BlockView};
use crate::geom::BlockPos;
use crate::snapshot::Snapshot;
use std::cell::RefCell;
use std::collections::HashMap;

/// The host adapter may cross a mod boundary for every block lookup. Share
/// reads including unloaded cells, but never reuse them on the next tick.
pub(super) struct SearchWorld<'a> {
    pub source: &'a dyn BlockView,
    pub cells: RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
}

impl BlockView for SearchWorld<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        let mut cells = self.cells.borrow_mut();
        if cells.len() >= 131_072 && !cells.contains_key(&p) {
            return self.source.block(p);
        }
        cells.entry(p).or_insert_with(|| self.source.block(p)).clone()
    }
    fn min_y(&self) -> i32 {
        self.source.min_y()
    }
    fn max_y(&self) -> i32 {
        self.source.max_y()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FailedEdge {
    pub from: BlockPos,
    pub to: BlockPos,
    pub kind: MoveKind,
    pub until: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Danger {
    center: BlockPos,
    forecast: BlockPos,
    radius: i32,
    peak: f64,
}

impl Danger {
    pub fn nearby(s: &Snapshot) -> Vec<Self> {
        let mut mobs = s
            .entities
            .iter()
            .filter(|e| e.alive && e.hostile && !e.is_player && e.pos.is_finite() && e.pos.distance_sqr(s.pos) < 32.0 * 32.0)
            .collect::<Vec<_>>();
        mobs.sort_by_key(|e| (!e.fuse_lit, e.pos.distance_sqr(s.pos) as u32));
        let vulnerable = s.health + s.absorption < 10.0 || s.food <= 6;
        mobs.into_iter()
            .take(16)
            .map(|e| {
                let (radius, peak) = match e.short_kind() {
                    "creeper" if e.fuse_lit => (7, 120.0),
                    "creeper" | "warden" | "ravager" => (6, 45.0),
                    "skeleton" | "stray" | "blaze" | "witch" | "pillager" => (7, 11.0),
                    _ => (4, 18.0),
                };
                // Bias away from intersections, keeping the current cell dangerous
                // in case the mob stops. Cap knockback and ignore invalid motion.
                let mut forecast = e.pos;
                if e.vel.is_finite() {
                    let dt = (3.0 / e.vel.horizontal_length().max(0.5)).min(6.0);
                    forecast.x += e.vel.x * dt;
                    forecast.z += e.vel.z * dt;
                }
                let peak = if e.targeting_me { peak * 1.25 } else { peak };
                Self { center: e.pos.block(), forecast: forecast.block(), radius, peak: if vulnerable { peak * 2.0 } else { peak } }
            })
            .collect()
    }
    fn penalty(&self, p: BlockPos) -> f64 {
        if (p.y - self.center.y).abs() > 3 {
            return 0.0;
        }
        let r2 = (self.radius * self.radius) as f64;
        let d2 = p.dist_sqr(self.center).min(p.dist_sqr(self.forecast)) as f64;
        if d2 >= r2 {
            return 0.0;
        }
        self.peak * (1.0 - d2 / r2).powi(2)
    }
}

#[derive(Default)]
pub(super) struct Policy<'a> {
    pub failed: &'a [FailedEdge],
    pub mobs: &'a [Danger],
    /// Current and maximum breath above the reserve needed by air rescue.
    pub breath: Option<(i32, i32)>,
}

impl Policy<'_> {
    pub fn risk(&self, p: BlockPos) -> f64 {
        self.mobs.iter().map(|d| d.penalty(p)).sum::<f64>().min(180.0)
    }

    pub fn denied(&self, m: &Move) -> bool {
        self.failed.iter().any(|f| f.from == m.from && f.to == m.to && f.kind == m.kind)
    }

    pub fn remaining_air(&self, world: &dyn BlockView, m: &Move, air: i32) -> Option<i32> {
        let Some((_, max)) = self.breath else { return Some(0) };
        let submerged = |p: BlockPos| world.block(p.up()).is_some_and(|b| b.is_water());
        // A surface route, even through shallow water, recovers breath.
        if !submerged(m.to) {
            return Some((air + (m.cost.min(10.0) * 4.0) as i32).min(max));
        }
        // An already distressed swimmer may still climb toward the surface.
        if m.to.y > m.from.y && submerged(m.from) && m.breaks.is_empty() {
            return Some((air - m.cost.ceil() as i32).max(0));
        }
        let spent = m.cost.ceil() as i32;
        (air >= spent).then_some(air - spent)
    }
}
