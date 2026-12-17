//! Geometry only. Recheck the current placement and its server receipt
//! before starting each move. A projected floor here never authorizes motion.
use crate::{
    blocks::{BlockInfo, BlockView, Fluid},
    geom::BlockPos,
};

// Looking down with north at the top, alternate a supported riser on
// the pillar face with a level bridge around the outside corner.
const RING: [(i32, i32); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

fn harmless(b: &BlockInfo) -> bool {
    b.fluid == Fluid::None && !b.dangerous && !b.unsafe_floor && !b.falls && b.id != "void_air"
}

fn solid(b: &BlockInfo) -> bool {
    b.full() && b.standable() && harmless(b)
}

fn air(b: &BlockInfo) -> bool {
    matches!(b.id.as_str(), "air" | "cave_air") && b.passable() && harmless(b)
}

/// Return the feet positions after leaving start. Only the central XZ of
/// pillar matters. A positive rise always ends directly beside the column.
/// At most 128 moves, no searching and no requests outside loaded terrain.
pub(crate) fn route(
    w: &dyn BlockView,
    start: BlockPos,
    pillar: BlockPos,
    clockwise: bool,
    rise: i32,
) -> Option<Vec<BlockPos>> {
    if !(1..=64).contains(&rise)
        || start.y <= w.min_y()
        || start.y.checked_add(rise + 2)? >= w.max_y()
    {
        return None;
    }
    let mut index = RING
        .iter()
        .position(|&(x, z)| (start.x - pillar.x, start.z - pillar.z) == (x, z))?;
    if !solid(&w.block(start.down())?) {
        return None;
    }
    let axis = BlockPos::new(pillar.x, start.y, pillar.z);
    let mut feet = Vec::with_capacity((2 * rise + 1) as usize);
    feet.push(start);
    let mut height = 0;
    while height < rise {
        index = (index + if clockwise { 1 } else { 7 }) % 8;
        let anchor = axis.offset(0, height, 0);
        if index % 2 == 0 {
            // Against this face the click is made from the previous
            // diagonal corner. Check every layer, even under an existing
            // stair: a one-cell gap is not a continuous basalt pillar.
            let face = w.block(anchor)?;
            if face.id != "basalt" || !solid(&face) {
                return None;
            }
            height += 1;
        }
        let (x, z) = RING[index];
        let p = axis.offset(x, height, z);
        let floor = w.block(p.down())?;
        // The side of the preceding full tread supports each level
        // corner. Only air is placeable; never fill a liquid or stand
        // directly over an exposed source during the first placement.
        if !solid(&floor) && !(air(&floor) && harmless(&w.block(p.down().down())?)) {
            return None;
        }
        feet.push(p);
    }
    // Validate the completed stair, not just an empty column. When a
    // later turn wraps above an earlier one it must still leave room for
    // the outbound jump and the same drop in reverse. The ring repeats
    // every eight moves, so the next tread overhead is the only relevant
    // projected obstruction at each XZ.
    for (i, &p) in feet.iter().enumerate() {
        let jump = feet.get(i + 1).is_some_and(|q| q.y > p.y);
        let head = if jump { 2 } else { 1 };
        if feet.get(i + 8).is_some_and(|q| q.y - 1 <= p.y + head) {
            return None;
        }
        for y in 0..=head {
            if !air(&w.block(p.offset(0, y, 0))?) {
                return None;
            }
        }
        for &(x, z) in RING.iter().step_by(2) {
            for y in -1..=head {
                if !harmless(&w.block(p.offset(x, y, z))?) {
                    return None;
                }
            }
        }
    }
    Some(feet.split_off(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;

    fn islet() -> (GridWorld, BlockPos, BlockPos) {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(0, 64, 0);
        for y in 0..20 {
            w.set(p.offset(0, y, 0), "basalt");
        }
        let start = p.offset(1, 0, 1);
        w.set(start.down(), "basalt");
        (w, start, p)
    }

    #[test]
    fn spiral_supports_both_hands_and_completed_return_over_four_turns() {
        for clockwise in [true, false] {
            for (x, z) in RING {
                let (mut w, _, p) = islet();
                let start = p.offset(x, 0, z);
                let r = route(&w, start, p, clockwise, 16).unwrap();
                let mut prev = start;
                for &q in &r {
                    assert_eq!((q.x - prev.x).abs() + (q.z - prev.z).abs(), 1);
                    let cardinal = (q.x - p.x).abs() + (q.z - p.z).abs() == 1;
                    assert_eq!(q.y - prev.y, i32::from(cardinal));
                    if cardinal {
                        assert_eq!(
                            w.block(BlockPos::new(p.x, q.y - 1, p.z)).unwrap().id,
                            "basalt"
                        );
                    } else {
                        assert!(solid(&w.block(prev.down()).unwrap()));
                    }
                    w.set(q.down(), "cobblestone");
                    prev = q;
                }
                assert_eq!(prev.y, start.y + 16);
                assert_eq!(route(&w, start, p, clockwise, 16).unwrap(), r);
                for q in r.iter().rev().skip(1).copied().chain([start]) {
                    assert!(solid(&w.block(q.down()).unwrap()));
                    for dy in 0..=(prev.y - q.y) + 1 {
                        assert!(air(&w.block(q.offset(0, dy, 0)).unwrap()));
                    }
                    prev = q;
                }
            }
        }
    }

    #[test]
    fn floating_apron_uses_existing_step_and_avoids_lava_corner() {
        let (mut w, start, p) = islet();
        for z in [-1, 1] {
            w.set(p.offset(0, 0, z), "basalt");
        }
        for x in 0..=3 {
            w.set(p.offset(x, -1, 2), "obsidian");
            for y in 0..=3 {
                w.set(
                    p.offset(x, y, 2),
                    if x == 0 || x == 3 || y == 3 {
                        "obsidian"
                    } else {
                        "nether_portal"
                    },
                );
            }
        }
        w.set(p.offset(1, -1, -1), "lava");
        let r = route(&w, start, p, true, 12).unwrap();
        assert_eq!(r[0], p.offset(0, 1, 1));
        assert_eq!(r[1], p.offset(-1, 1, 1));
        assert!(route(&w, start, p, false, 12).is_none());
    }

    #[test]
    fn rejects_unknown_or_unsafe_clearance_and_unavailable_anchors() {
        let (original, start, p) = islet();
        for (q, b) in [
            (p.offset(0, 5, 0), "air"),
            (start.up().up(), "basalt"),
            (p.offset(0, 0, 1), "lava"),
            (p.offset(-1, 0, 1), "sand"),
            (p.offset(-1, 1, 1), "fire"),
            (p.offset(-2, 6, 1), "lava"),
            (p.offset(-1, 1, 1), "nether_portal"),
            (p.offset(-1, 2, 1), "stone"),
        ] {
            let mut w = original.clone();
            w.set(q, b);
            assert!(route(&w, start, p, true, 10).is_none(), "{q:?} {b}");
        }
        let mut w = original.clone();
        w.limit = 1;
        assert!(route(&w, start, p, true, 2).is_none());
        assert!(route(&original, p, p, true, 2).is_none());
        assert!(route(&original, start, p, true, 0).is_none());
        assert!(route(&original, start, p, true, 65).is_none());
    }
}
