//! An aquifer alongside the next tread or a cave directly underneath
//! forbids cutting down. Keep the solid cap and cut across it only if
//! the very next column proves a new, dry stair. Replan on arrival.
use super::*;

pub(in crate::brain) fn iron_shoulder(
    s: &Snapshot,
    w: &dyn BlockView,
    recent: &[BlockPos],
) -> Option<crate::path::Move> {
    let f = s.feet();
    if !(19..120).contains(&f.y)
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.vehicle.is_some()
        || s.dead
        || s.creative
        || s.food < 12
        || s.health < 12.
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || ![f, f.up()]
            .into_iter()
            .all(|p| w.block(p).is_some_and(|b| b.is_air()))
    {
        return None;
    }
    // Two cuts now, three for the next stair and a funded ore pickup.
    if !s.inventory.iter().take(36).flatten().any(|it| {
        it.count > 0
            && matches!(
                it.short(),
                "stone_pickaxe"
                    | "copper_pickaxe"
                    | "iron_pickaxe"
                    | "diamond_pickaxe"
                    | "netherite_pickaxe"
            )
            && it.durability_left().is_some_and(|n| n >= 9)
    }) {
        return None;
    }
    let rock = |q| {
        w.block(q).is_some_and(|b| {
            matches!(
                b.id.as_str(),
                "stone" | "deepslate" | "tuff" | "calcite" | "granite" | "andesite" | "diorite"
            ) && b.full()
                && b.standable()
                && !b.falls
                && !b.avoid_break
                && !b.climbable
                && b.fluid == crate::blocks::Fluid::None
        })
    };
    if !rock(f.down()) || !(2..=5).any(|i| rock(f.offset(0, i, 0))) {
        return None;
    }
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    let clear = |q| rock(q) && dry_sides(w, q) && ctx.clear_cost(q) < INF;
    let mut options = Vec::new();
    ctx.neighbours(f, &mut options);
    options.into_iter().find(|m| {
        let p = m.to;
        if m.kind != crate::path::MoveKind::Traverse
            || f.dist_sqr(p) != 1
            || m.breaks != [p.up(), p]
            || m.place.is_some()
            || recent.contains(&p)
            || !rock(p.down())
            || !clear(p)
            || !clear(p.up())
            || !rock(p.up().up())
        {
            return false;
        }
        let below = p.down().down();
        let wet = AXES
            .iter()
            .any(|&(x, z)| w.block(p.offset(x, -1, z)).is_some_and(|b| b.is_water()));
        // The cap remains untouched, including over a deep chamber. Require
        // dry loaded air below or a solid base beside the aquifer.
        let cave = w.block(below).is_some_and(|b| b.is_air()) && dry_sides(w, below);
        if !(cave || wet && rock(below))
            || AXES.iter().any(|&(x, z)| {
                w.block(p.offset(x, -1, z))
                    .is_none_or(|b| b.dangerous || b.climbable || b.is_lava())
            })
        {
            return false;
        }
        let next = p.offset(p.x - f.x, -1, p.z - f.z);
        recent.iter().all(|v| v.dist_sqr(next) > 4)
            && rock(next.down())
            && [next, next.up(), next.up().up()].into_iter().all(clear)
            && !s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.is_player || e.targeting_me || e.fuse_lit)
                    && [p, next]
                        .iter()
                        .any(|v| e.pos.distance_sqr(v.center()) < 64.)
            })
            && !cave_exposure(s, w, p)
            && !cave_exposure(s, w, next)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn blocked_descent_keeps_the_cap_and_funds_a_fresh_stair() {
        for (x, z) in AXES {
            for wet in [false, true] {
                let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 50., 0.5));
                sim.give(0, "stone_pickaxe", 1);
                let mut s = sim.snapshot();
                let f = s.feet();
                let at = |i, y, j| f.offset(x * i - z * j, y, z * i + x * j);
                let p = at(1, 0, 0);
                let next = at(2, -1, 0);
                let w = &mut sim.world;
                for h in 0..=1 {
                    w.set(at(0, h, 0), "air");
                }
                for (a, b) in [(-1, 0), (0, 1), (0, -1)] {
                    w.set(at(a, 0, b), "coal_ore");
                }
                if wet {
                    w.set(at(1, -1, 1), "water");
                } else {
                    for h in -6..=-2 {
                        w.set(at(1, h, 0), "air");
                    }
                }
                assert!(survey(&s, w, &["iron_ore"], true, 0, &[f], &mut false).is_none());
                let m = iron_shoulder(&s, w, &[f]).unwrap();
                assert_eq!(m.to, p);
                assert_eq!(m.breaks, vec![p.up(), p]);
                assert!(iron_shoulder(&s, w, &[p, f]).is_none());
                assert!(iron_shoulder(&s, w, &[next, f]).is_none());
                for (q, id) in [
                    (p.down(), "air"),
                    (p.down(), "gravel"),
                    (p.up().up(), "gravel"),
                    (p, "chest"),
                    (at(1, 0, 1), "water"),
                    (at(1, -1, -1), "lava"),
                    (next, "iron_ore"),
                    (next.down(), "air"),
                    (at(2, -1, 1), "water"),
                ] {
                    let mut changed = w.clone();
                    changed.set(q, id);
                    assert!(iron_shoulder(&s, &changed, &[f]).is_none(), "{q:?} {id}");
                }
                let pick = s.inventory[0].as_mut().unwrap();
                pick.damage = pick.max_damage - 8;
                assert!(iron_shoulder(&s, w, &[f]).is_none());
                let pick = s.inventory[0].as_mut().unwrap();
                pick.damage = pick.max_damage - 9;
                assert!(iron_shoulder(&s, w, &[f]).is_some());
                for q in m.breaks {
                    w.set(q, "air");
                }
                s.pos = p.bottom_center();
                let (Goal::Block(end), mode) =
                    survey(&s, w, &["iron_ore"], true, 0, &[f, p], &mut false).unwrap()
                else {
                    panic!("missing descent")
                };
                assert_eq!(mode, "stone_stair");
                assert!(end.y < p.y && end != f);
            }
        }
    }
}
