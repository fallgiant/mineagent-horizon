//! Move within the progression survey's radius without breaking the desired ore.
//! Use the existing pinned staircase controller for changes in elevation.
use super::*;
use crate::path::{PathContext, cost::INF};

pub(super) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
) -> Option<(Goal, &'static str)> {
    let (tier, level) = if ids.contains(&"iron_ore") {
        (2, 16)
    } else if ids.contains(&"diamond_ore") {
        (3, -52)
    } else if ids.contains(&"coal_ore") {
        (1, 64)
    } else {
        return None;
    };
    if !dig
        || !s.on_ground
        || s.health < 12.
        || s.food < 12
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
    {
        return None;
    }
    // Progression replaces tools at three remaining uses. Keep shorter cuts
    // available until then, reserving one use for a newly exposed vein.
    let remaining = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter_map(|it| {
            let rank = match it.short() {
                "wooden_pickaxe" => 1,
                "stone_pickaxe" | "copper_pickaxe" => 2,
                "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe" => 3,
                _ => 0,
            };
            (rank >= tier).then(|| it.durability_left()).flatten()
        })
        .max()
        .filter(|&n| n > 3)?;

    let origin = s.feet();
    let cost = |b: &crate::blocks::BlockInfo| inventory::best_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    if !ctx.standable(origin.down()) {
        return None;
    }
    let axes = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    // The ordinary planner has already checked a sphere of radius six.
    // Examine the outer shell of loaded terrain for a vein to approach.
    let mut seam = None;
    for y in [-1, 0, 1, -2, 2, -3, 3, -4, -5, -6, -7] {
        for x in -10..=10 {
            for z in -10..=10 {
                let p = origin.offset(x, y, z);
                let d = origin.dist_sqr(p);
                if !(37..=110).contains(&d) || seam.is_some_and(|(best, _)| d >= best) {
                    continue;
                }
                if w.block(p)
                    .is_some_and(|b| ids.contains(&b.id.as_str()) && b.breakable())
                    && ctx.standable(p.down())
                    && ctx.clear_cost(p) < INF
                {
                    seam = Some((d, p));
                }
            }
        }
    }

    let descend = seam.map_or(
        origin.y > level + 2 && (tier == 3 || origin.y < 120),
        |(_, p)| p.y < origin.y - 2,
    );
    let mut best = None;
    for n in 0..4 {
        // Keep the same primary compass bearing for a few segments to avoid
        // immediately walking back through the tunnel that was just mined.
        let (dx, dz) = axes[((heading / 5) as usize + n) % 4];
        let depth = if descend {
            (origin.y - seam.map_or(level, |(_, p)| p.y)).clamp(1, 4)
        } else {
            5
        };
        let depth = depth.min(((remaining - 1) / if descend { 3 } else { 2 }) as i32);
        for i in 1..=depth {
            let to = origin.offset(dx * i, if descend { -i } else { 0 }, dz * i);
            if to.y <= w.min_y() + 4
                || !ctx.standable(to.down())
                || w.block(to.down())
                    .is_none_or(|b| b.falls || b.dangerous || b.unsafe_floor)
                || s.entities
                    .iter()
                    .any(|e| e.alive && e.hostile && e.pos.distance_sqr(to.center()) < 16.)
            {
                break;
            }
            let cut = |q| {
                w.block(q).is_some_and(|b| {
                    !b.falls
                        && !b.dangerous
                        && (b.passable()
                            || matches!(
                                b.id.as_str(),
                                "stone"
                                    | "deepslate"
                                    | "dirt"
                                    | "grass_block"
                                    | "andesite"
                                    | "granite"
                                    | "diorite"
                                    | "tuff"
                                    | "calcite"
                            ))
                        && ctx.clear_cost(q) < INF
                })
            };
            if !cut(to) || !cut(to.up()) || descend && !cut(to.up().up()) {
                break;
            }
            let score = if let Some((old, p)) = seam {
                let dist = to.dist_sqr(p);
                if dist >= old {
                    continue;
                }
                old - dist
            } else {
                i as i64
            };
            if best.is_none_or(|(v, _)| score > v) {
                best = Some((score, to));
            }
        }
    }
    best.map(|(_, to)| {
        (
            Goal::Block(to),
            if descend {
                "stone_stair"
            } else {
                "prospect_level"
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    fn miner() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "stone_pickaxe", 1);
        sim
    }
    #[test]
    fn approaches_ore_outside_survey() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(-8, 63, 0), "iron_ore");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, &["iron_ore"], true, 1).unwrap();
        assert_eq!(mode, "prospect_level");
        assert!(goal.is_in_goal(BlockPos::new(-5, 64, 0)));
    }
    #[test]
    fn stair_turns_away_from_lava_and_unsupported_gravel() {
        let mut sim = miner();
        sim.world.set(BlockPos::new(1, 62, 0), "lava");
        sim.world.set(BlockPos::new(0, 62, 1), "gravel");
        let (goal, mode) = route(&sim.snapshot(), &sim.world, &["iron_ore"], true, 1).unwrap();
        assert_eq!(mode, "stone_stair");
        assert!(goal.is_in_goal(BlockPos::new(-4, 60, 0)));
    }
    #[test]
    fn worn_pick_shortens_the_stair_until_replacement() {
        let sim = miner();
        for (uses, steps) in [(15, 4), (8, 2), (4, 1), (3, 0)] {
            let mut s = sim.snapshot();
            let pick = s.inventory[0].as_mut().unwrap();
            pick.damage = pick.max_damage - uses;
            let step = route(&s, &sim.world, &["iron_ore"], true, 1);
            if steps == 0 {
                assert!(step.is_none());
            } else {
                assert!(
                    step.unwrap()
                        .0
                        .is_in_goal(BlockPos::new(steps, 64 - steps, 0))
                );
            }
        }
    }
    #[test]
    fn no_mining_without_permission_or_equipment() {
        let sim = miner();
        assert!(route(&sim.snapshot(), &sim.world, &["iron_ore"], false, 1).is_none());
        assert!(route(&sim.snapshot(), &sim.world, &["diamond_ore"], true, 1).is_none());
        let mut s = sim.snapshot();
        s.health = 6.;
        assert!(route(&s, &sim.world, &["iron_ore"], true, 1).is_none());
    }
}
