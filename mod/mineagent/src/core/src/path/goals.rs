//! Path goals and their admissible-ish heuristics (Baritone's Goal family).

use super::cost;
use crate::geom::BlockPos;
use crate::json::Json;

#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    /// Feet exactly at the block.
    Block(BlockPos),
    /// Any Y in the column.
    Xz { x: i32, z: i32 },
    /// Within `radius` (Euclidean, block units) of the position.
    Near { pos: BlockPos, radius: f64 },
    /// Any position at this Y.
    YLevel(i32),
    /// Feet adjacent to (or one below/above) a block so it can be mined or used.
    GetTo(BlockPos),
    /// At least `distance` horizontally away from every listed point (flee).
    RunAway { from: Vec<BlockPos>, distance: f64 },
    /// Any of these goals.
    Any(Vec<Goal>),
}

fn xz_heuristic(dx: f64, dz: f64) -> f64 {
    // Baritone GoalXZ: straight + diagonal decomposition, costed at sprinting speed.
    let (ax, az) = (dx.abs(), dz.abs());
    let (straight, diagonal) = if ax < az { (az - ax, ax) } else { (ax - az, az) };
    (straight + diagonal * std::f64::consts::SQRT_2) * cost::SPRINT_ONE_BLOCK
}

fn y_heuristic(dy: f64) -> f64 {
    // Going up costs a jump per block; going down is a cheap fall.
    if dy > 0.0 { dy * (cost::WALK_ONE_BLOCK + cost::jump_one_block()) * 0.5 } else { -dy * 1.5 }
}

impl Goal {
    pub fn is_in_goal(&self, p: BlockPos) -> bool {
        match self {
            Goal::Block(b) => p == *b,
            Goal::Xz { x, z } => p.x == *x && p.z == *z,
            Goal::Near { pos, radius } => (p.dist_sqr(*pos) as f64) <= radius * radius,
            Goal::YLevel(y) => p.y == *y,
            Goal::GetTo(b) => {
                let (dx, dy, dz) = ((p.x - b.x).abs(), p.y - b.y, (p.z - b.z).abs());
                (dx + dz == 1 && (-1..=0).contains(&dy)) || (dx == 0 && dz == 0 && (dy == 1 || dy == -2))
            }
            Goal::RunAway { from, distance } => from.iter().all(|f| {
                let (dx, dz) = ((p.x - f.x) as f64, (p.z - f.z) as f64);
                dx * dx + dz * dz >= distance * distance
            }),
            Goal::Any(goals) => goals.iter().any(|g| g.is_in_goal(p)),
        }
    }

    pub fn heuristic(&self, p: BlockPos) -> f64 {
        match self {
            Goal::Block(b) => xz_heuristic((b.x - p.x) as f64, (b.z - p.z) as f64) + y_heuristic((b.y - p.y) as f64),
            Goal::Xz { x, z } => xz_heuristic((x - p.x) as f64, (z - p.z) as f64),
            Goal::Near { pos, radius } => {
                let d = (p.dist_sqr(*pos) as f64).sqrt();
                let scale = if d > 0.0 { ((d - radius).max(0.0)) / d } else { 0.0 };
                xz_heuristic((pos.x - p.x) as f64 * scale, (pos.z - p.z) as f64 * scale)
                    + y_heuristic((pos.y - p.y) as f64 * scale)
            }
            Goal::YLevel(y) => y_heuristic((y - p.y) as f64),
            Goal::GetTo(b) => {
                let h = xz_heuristic((b.x - p.x) as f64, (b.z - p.z) as f64) + y_heuristic((b.y - p.y) as f64);
                (h - cost::SPRINT_ONE_BLOCK).max(0.0)
            }
            Goal::RunAway { from, distance } => from
                .iter()
                .map(|f| {
                    let (dx, dz) = ((p.x - f.x) as f64, (p.z - f.z) as f64);
                    let d = (dx * dx + dz * dz).sqrt();
                    (distance - d).max(0.0) * cost::SPRINT_ONE_BLOCK
                })
                .fold(0.0, f64::max),
            Goal::Any(goals) => goals.iter().map(|g| g.heuristic(p)).fold(f64::INFINITY, f64::min),
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Goal::Block(b) => Json::obj().with("type", "block").with("pos", b.arr()),
            Goal::Xz { x, z } => Json::obj().with("type", "xz").with("x", *x).with("z", *z),
            Goal::Near { pos, radius } => Json::obj().with("type", "near").with("pos", pos.arr()).with("radius", *radius),
            Goal::YLevel(y) => Json::obj().with("type", "y").with("y", *y),
            Goal::GetTo(b) => Json::obj().with("type", "get_to_block").with("pos", b.arr()),
            Goal::RunAway { from, distance } => Json::obj()
                .with("type", "run_away")
                .with("from", from.iter().map(|p| Json::from(p.arr())).collect::<Vec<_>>())
                .with("distance", *distance),
            Goal::Any(goals) => Json::obj().with("type", "any").with("goals", goals.iter().map(Goal::to_json).collect::<Vec<_>>()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn membership() {
        let b = BlockPos::new(5, 64, 5);
        assert!(Goal::Block(b).is_in_goal(b));
        assert!(Goal::Xz { x: 5, z: 5 }.is_in_goal(BlockPos::new(5, 10, 5)));
        assert!(Goal::Near { pos: b, radius: 2.0 }.is_in_goal(BlockPos::new(6, 64, 6)));
        assert!(Goal::GetTo(b).is_in_goal(BlockPos::new(6, 64, 5)));
        assert!(!Goal::GetTo(b).is_in_goal(b));
        assert!(Goal::Block(b).heuristic(BlockPos::new(0, 64, 0)) > 0.0);
        assert_eq!(Goal::Block(b).heuristic(b), 0.0);
    }
}
