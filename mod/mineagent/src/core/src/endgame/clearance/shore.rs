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

fn open(w: &dyn BlockView, p: BlockPos) -> bool {
    (0..=2).all(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| air(&b)))
}

fn landing(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| mainland(&b)) && open(w, p)
}

fn corridor(w: &dyn BlockView, p: BlockPos, (dx, dz): (i32, i32)) -> bool {
    open(w, p)
        && [-1, 1].into_iter().all(|side| {
            (-1..=2).all(|y| {
                w.block(p.offset(-dz * side, y, dx * side))
                    .is_some_and(|b| dry(&b))
            })
        })
}

/// Returns feet cells, excluding launch. Budget counts only missing supports.
/// Three consecutive natural rows must share a three-wide lane, followed
/// by an open level exit. Whole rows can step up or down; isolated pits,
/// pillars and floating shoulders do not count as a protected landing.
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
    let side = |p: BlockPos, i: i32| p.offset(-dz * i, 0, dx * i);
    let lanes = [0, -1, 1];
    let mut width = [0; 3];
    let mut left = budget.min(MAX_SUPPORTS);
    let mut gaps = 0u128;
    let mut cells = vec![launch];
    let mut changes = 0;
    for n in 1..=MAX_SUPPORTS + 4 {
        let prev = cells[n - 1];
        let mut p = prev.offset(dx, 0, dz);
        // Keep a straight run as the first choice. If the only sheltered
        // 3x3 is offset by one block, take the lateral step entirely on
        // land at the middle row. Never turn a projected bridge in air.
        for (i, shift) in lanes.into_iter().enumerate() {
            if width[i] < 3 {
                continue;
            }
            let beyond = side(p, shift);
            if !landing(w, beyond) || !corridor(w, beyond, dir) {
                continue;
            }
            let center = side(cells[n - 2], shift);
            if shift != 0 && (!corridor(w, center, dir) || !corridor(w, side(prev, shift), dir)) {
                continue;
            }
            for (j, &tread) in cells.iter().enumerate() {
                if !corridor(w, tread, dir)
                    || gaps & (1u128 << j) != 0 && !dry(&w.block(tread.down().down())?)
                {
                    return None;
                }
            }
            cells.pop();
            if shift != 0 {
                cells.push(center);
            }
            return Some(cells.split_off(1));
        }
        let mut support = w.block(p.down())?;
        if air(&support) {
            // Probe lower terrain only after known land, never on open
            // sea. A downstep is onto solid ground, not a new placement.
            if width.iter().any(|&k| k > 0)
                && w.block(p.down().down()).is_some_and(|b| mainland(&b))
            {
                p = p.down();
                support = w.block(p.down())?;
            } else {
                if changes != 0 {
                    return None;
                }
                left = left.checked_sub(1)?;
                gaps |= 1u128 << n;
                width = [0; 3];
                cells.push(p);
                continue;
            }
        }
        if !floor(&support) {
            return None;
        }
        let body = w.block(p)?;
        if !air(&body) {
            if !mainland(&body) {
                return None;
            }
            p = p.up();
            support = body;
        }
        if p.y != prev.y {
            changes += 1;
            let lower = if p.y < prev.y { p } else { prev };
            if changes > 3
                || p.y <= w.min_y()
                || p.y + 2 >= w.max_y()
                || !air(&w.block(lower.offset(0, 3, 0))?)
            {
                return None;
            }
        }
        cells.push(p);
        if !mainland(&support) {
            width = [0; 3];
            continue;
        }
        let l = landing(w, side(p, -1));
        let r = landing(w, side(p, 1));
        for (k, ok) in width.iter_mut().zip([
            l && r,
            l && landing(w, side(p, -2)),
            r && landing(w, side(p, 2)),
        ]) {
            *k = if ok { *k + 1 } else { 0 };
        }
    }
    None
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

    fn tiered(dir: (i32, i32), shift: i32, heights: [i32; 4]) -> GridWorld {
        let mut w = GridWorld::flat();
        w.ground = 20;
        for (r, y) in heights.into_iter().enumerate() {
            for side in shift - 1..=shift + 1 {
                for h in -3..y {
                    w.set(
                        pos(dir, 9 + r as i32, h, side),
                        if h + 1 == y {
                            "soul_soil"
                        } else {
                            "netherrack"
                        },
                    );
                }
            }
        }
        w
    }

    #[test]
    fn reversible_terraces_accept_whole_rows_and_shift_only_on_land() {
        for dir in super::super::DIRS {
            for shift in [-1, 0, 1] {
                for heights in [[0, 1, 1, 1], [1, 2, 2, 2], [0, -1, -1, -1], [0, 1, 0, 0]] {
                    let w = tiered(dir, shift, heights);
                    let path = span(&w, START, dir, 8).unwrap();
                    assert_eq!(path.len(), 10 + usize::from(shift != 0));
                    assert_eq!(*path.last().unwrap(), pos(dir, 10, heights[1], shift));
                    assert_eq!(path[8], pos(dir, 9, heights[0], 0));
                    assert_eq!(path[9], pos(dir, 10, heights[1], 0));
                    let mut prev = START;
                    for p in path {
                        assert_eq!((p.x - prev.x).abs() + (p.z - prev.z).abs(), 1);
                        assert!(p.y.abs_diff(prev.y) <= 1);
                        if p.y != prev.y {
                            let low = if p.y < prev.y { p } else { prev };
                            assert!(air(&w.block(low.offset(0, 3, 0)).unwrap()));
                            assert!(mainland(&w.block(p.down()).unwrap()));
                        }
                        prev = p;
                    }
                    assert!(span(&w, START, dir, 7).is_none());
                }
            }
        }
    }

    #[test]
    fn shifted_landing_requires_dry_outer_shoulder_and_reversible_headroom() {
        let dir = (0, 1);
        for (n, y, side, block) in [
            (9, 3, 0, "basalt"),
            (10, 0, 2, "air"),
            (10, 1, 2, "lava"),
            (10, 0, 1, "soul_sand"),
            (11, 2, 1, "soul_fire"),
            (12, 0, 1, "water"),
        ] {
            let mut w = tiered(dir, 1, [0, 1, 1, 1]);
            w.set(pos(dir, n, y, side), block);
            assert!(span(&w, START, dir, 8).is_none(), "{n} {y} {side} {block}");
        }
        let mut w = tiered(dir, 0, [0, -1, -1, -1]);
        w.set(pos(dir, 10, 2, 0), "basalt");
        assert!(span(&w, START, dir, 8).is_none(), "blocked reverse jump");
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
