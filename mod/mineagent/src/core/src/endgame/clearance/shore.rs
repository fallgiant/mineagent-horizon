//! Straight, reversible crossing from a projected spiral tread. The caller
//! verifies the launch support and places supports only below level moves.
use super::{BlockPos, BlockView, Fluid};
use crate::blocks::BlockInfo;

const MAX_SUPPORTS: usize = 64;

fn dry(b: &BlockInfo) -> bool {
    b.fluid == Fluid::None
        && !b.unsafe_floor
        && !b.dangerous
        && !b.falls
        && !matches!(b.id.as_str(), "void_air" | "nether_portal" | "end_portal")
}

fn air(b: &BlockInfo) -> bool {
    matches!(b.id.as_str(), "air" | "cave_air") && dry(b)
}

fn floor(b: &BlockInfo) -> bool {
    b.full() && b.standable() && dry(b) && !b.avoid_break
}

fn mainland(b: &BlockInfo) -> bool {
    floor(b)
        && matches!(
            b.id.as_str(),
            "netherrack"
                | "basalt"
                | "blackstone"
                | "soul_soil"
                | "crimson_nylium"
                | "warped_nylium"
                | "nether_quartz_ore"
                | "nether_gold_ore"
        )
}

/// Returns feet cells, excluding launch. Budget counts only missing supports.
/// Require three consecutive full-width natural rows and a fourth forward
/// exit. Finish at the middle of the protected 3x3, not on the exposed lip.
pub(crate) fn span(
    w: &dyn BlockView,
    launch: BlockPos,
    dir: (i32, i32),
    budget: usize,
) -> Option<Vec<BlockPos>> {
    let (dx, dz) = dir;
    if !super::DIRS.contains(&dir) || launch.y <= w.min_y() || launch.y.checked_add(3)? >= w.max_y()
    {
        return None;
    }
    let mut left = budget.min(MAX_SUPPORTS);
    let mut rise = i32::MAX;
    let at = |n: i32, up: i32| launch.offset(dx * n, i32::from(n >= up), dz * n);
    let sides = |p: BlockPos| [p.offset(-dz, 0, dx), p.offset(dz, 0, -dx)];
    let mut gaps = 0u128;
    let mut wide = 0;
    let mut exit = None;
    // On open sea, reject an unfunded or shoreless heading with just one
    // read per column. Validate the full corridor only after seeing land.
    for n in 1..=MAX_SUPPORTS as i32 + 4 {
        let mut p = at(n, rise);
        let mut support = w.block(p.down())?;
        if air(&support) {
            if n >= rise {
                return None;
            }
            left = left.checked_sub(1)?;
            gaps |= 1u128 << n;
            wide = 0;
            continue;
        }
        if !floor(&support) {
            return None;
        }
        let body = w.block(p)?;
        if !air(&body) {
            if n >= rise || !mainland(&body) {
                return None;
            }
            rise = n;
            wide = 0;
            p = p.up();
            support = body;
        }
        if !mainland(&support) {
            wide = 0;
            continue;
        }
        if wide >= 3 {
            exit = Some(n);
            break;
        }
        let mut full = true;
        for side in sides(p) {
            full &= mainland(&w.block(side.down())?)
                && air(&w.block(side)?)
                && air(&w.block(side.up())?);
        }
        wide = if full { wide + 1 } else { 0 };
    }
    let exit = exit?;
    for n in 0..=exit {
        let p = at(n, rise);
        // Match the spiral's safety margin below every projected support.
        if gaps & (1u128 << n) != 0 && !dry(&w.block(p.down().down())?) {
            return None;
        }
        for y in 0..=2 {
            if !air(&w.block(p.offset(0, y, 0))?) {
                return None;
            }
        }
        // Jump apex requires a fourth cell on the low side. This also
        // leaves headroom to descend the same edge on the return.
        if n + 1 == rise && !air(&w.block(p.offset(0, 3, 0))?) {
            return None;
        }
        for side in sides(p) {
            for y in -1..=2 {
                if !dry(&w.block(side.offset(0, y, 0))?) {
                    return None;
                }
            }
        }
    }
    Some((1..=exit - 2).map(|n| at(n, rise)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;
    use std::cell::Cell;

    const START: BlockPos = BlockPos::new(6, 44, -7);

    fn pos((dx, dz): (i32, i32), n: i32, y: i32, width: i32) -> BlockPos {
        START.offset(dx * n - dz * width, y, dz * n + dx * width)
    }

    fn shore(dir: (i32, i32), gap: i32, up: i32) -> GridWorld {
        let mut w = GridWorld::flat();
        w.ground = 20;
        for n in gap + 1..=gap + 4 {
            for side in -1..=1 {
                for dy in -1..up {
                    w.set(pos(dir, n, dy, side), "basalt");
                }
            }
        }
        w
    }

    #[test]
    fn projected_launch_crosses_only_funded_gaps_to_sheltered_ground() {
        for dir in super::super::DIRS {
            for up in [0, 1] {
                for gap in [0, 1, 17, 64] {
                    let w = shore(dir, gap, up);
                    let path = span(&w, START, dir, gap as usize).unwrap();
                    assert_eq!(path.len(), gap as usize + 2);
                    for (i, p) in path.into_iter().enumerate() {
                        assert_eq!(
                            p,
                            pos(dir, i as i32 + 1, if i < gap as usize { 0 } else { up }, 0)
                        );
                    }
                    if gap > 0 {
                        assert!(span(&w, START, dir, gap as usize - 1).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn rejects_intrusion_unsafe_lip_dead_end_or_obstructed_return() {
        let dir = (-1, 0);
        for (n, y, width, name) in [
            (4, -1, 0, "lava"),
            (4, -2, 0, "lava"),
            (4, 0, 0, "fire"),
            (3, 1, 1, "lava"),
            (2, -1, -1, "void_air"),
            (3, -1, 0, "short_grass"),
            (3, 1, 0, "netherrack"),
            (6, 3, 0, "basalt"),
            (7, 1, 0, "basalt"),
            (8, 0, 1, "air"),
            (8, 0, -1, "magma_block"),
            (8, 0, 0, "gravel"),
            (9, 1, 1, "basalt"),
            (10, 0, 0, "air"),
            (10, 1, 0, "basalt"),
            (10, 2, 1, "lava"),
        ] {
            let mut w = shore(dir, 6, 1);
            w.set(pos(dir, n, y, width), name);
            assert!(span(&w, START, dir, 64).is_none(), "{n} {y} {width} {name}");
        }
    }

    #[test]
    fn wet_side_unknown_cells_and_long_empty_rays_fail_closed() {
        struct Count(GridWorld, Cell<usize>, Option<BlockPos>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<BlockInfo> {
                self.1.set(self.1.get() + 1);
                if self.2 == Some(p) {
                    None
                } else {
                    self.0.block(p)
                }
            }
        }
        let dir = (1, 0);
        let mut w = Count(shore(dir, 65, 0), Cell::new(0), None);
        assert!(span(&w, START, dir, usize::MAX).is_none());
        assert_eq!(w.1.get(), 65);
        assert!(span(&w, START, (1, 1), 64).is_none());
        w.0 = shore(dir, 8, 0);
        for cell in [
            pos(dir, 4, -1, 0),
            pos(dir, 3, 1, -1),
            pos(dir, 10, -1, 1),
            pos(dir, 12, 0, 0),
        ] {
            w.2 = Some(cell);
            assert!(span(&w, START, dir, 8).is_none());
        }
        w.2 = None;
        w.0.set(pos(dir, 4, 0, 1), "water");
        assert!(span(&w, START, dir, 8).is_none());
    }
}
