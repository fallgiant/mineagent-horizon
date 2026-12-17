//! Rank already authorized rising moves. In a mountain, rotating among
//! equally expensive hand cuts can tunnel straight up under the summit.
//! This projection never emits edits or bypasses the single-step executor.
use super::{BlockPos, BlockView, Snapshot, inventory, soil_or_rock};
use crate::blocks::Fluid;

pub(super) fn stranded(s: &Snapshot) -> bool {
    s.integrated
        && !s.creative
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && s.hurt_time == 0
        && s.health >= 10.
        && s.feet().y >= 48
        && !s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.count > 0 && i.short().ends_with("_pickaxe"))
}

// Every proposed tread must retain its floor. Require open space above
// the final cut and a loaded dry surround, including the upper face of
// any ceiling block. A snow dusting may sit on top of a dirt cap.
pub(super) fn cost(s: &Snapshot, w: &dyn BlockView, first: BlockPos) -> Option<u32> {
    let mut p = s.feet();
    let (dx, dz) = (first.x - p.x, first.z - p.z);
    if dx.abs() + dz.abs() != 1 || first.y != p.y + 1 {
        return None;
    }
    let mut ticks = 0;
    for _ in 0..12 {
        let q = p.offset(dx, 1, dz);
        let floor = w.block(q.down())?;
        if !floor.full()
            || !floor.standable()
            || floor.falls
            || floor.dangerous
            || floor.fluid != Fluid::None
            || !soil_or_rock(&floor.id)
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(q.center()) < 64.
            })
        {
            return None;
        }
        for cell in [p.up().up(), q, q.up()] {
            let b = w.block(cell)?;
            if b.fluid != Fluid::None || b.falls || b.dangerous {
                return None;
            }
            if !b.is_air() {
                if !soil_or_rock(&b.id) || b.avoid_break {
                    return None;
                }
                ticks += inventory::best_break_ticks(s, &b)? as u32;
            }
            for side in [
                cell.up(),
                cell.offset(1, 0, 0),
                cell.offset(-1, 0, 0),
                cell.offset(0, 0, 1),
                cell.offset(0, 0, -1),
            ] {
                let near = w.block(side)?;
                if near.fluid != Fluid::None || near.dangerous || near.falls {
                    return None;
                }
            }
        }
        ticks += 1;
        if (2..=22).all(|h| {
            let at = q.offset(0, h, 0);
            w.block(at).is_some_and(|b| {
                b.is_air()
                    || b.id == "snow"
                        && matches!(
                            w.state_string(at).as_deref(),
                            Some("minecraft:snow[layers=1]" | "snow[layers=1]")
                        )
            })
        }) {
            return Some(ticks);
        }
        p = q;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn bare_hands_follow_the_dirt_lip_instead_of_rotating_under_stone() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let base = BlockPos::new(0, 102, 0);
            let at = |i: i32, h: i32| base.offset(i * dx, i + h, i * dz);
            let mut w = GridWorld::flat();
            w.ground = 130;
            w.set(base, "air");
            w.set(base.up(), "air");
            // Four covered stone rises, then the dirt cap at the edge
            // of the observed mountain. Translate and rotate the route.
            for i in 5..=6 {
                for h in 0..=23 {
                    w.set(at(i, h), "air");
                }
                w.set(at(i, 0), "dirt");
            }
            w.set(at(5, 1), "dirt");
            w.set(at(6, -1), "dirt");
            let mut s = Sim::new(w.clone(), base.bottom_center()).snapshot();
            s.integrated = true;
            assert!(stranded(&s));
            assert!(cost(&s, &w, at(1, 0)).is_some());
            for (h, block) in [
                (1, "water"),
                (1, "lava"),
                (1, "gravel"),
                (-1, "air"),
                (0, "chest"),
            ] {
                let mut bad = w.clone();
                bad.set(at(3, h), block);
                assert_eq!(cost(&s, &bad, at(1, 0)), None, "{block}");
            }
            let mut unknown = w.clone();
            unknown.limit = 3;
            assert!(cost(&s, &unknown, at(1, 0)).is_none());
            for i in 0..6 {
                let m =
                    super::super::ranked_upwards_step(&s, &w, i as u32, None, false, true).unwrap();
                assert_eq!(m.to, at(i + 1, 0));
                assert!(m.place.is_none());
                for cell in m.breaks {
                    w.set(cell, "air");
                }
                s.pos = m.to.bottom_center();
            }
        }
    }
}
