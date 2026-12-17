//! A surface mine can otherwise finish dozens of blocks below the first
//! usable water. Try a single short, reversible walk before a blind descent.
//! After the default lake budget expires, allow one independent diversion
//! for an observed compact cast before mining a replacement pick.
//! The real bucket action must still be selected from a new observation.
use super::*;
use crate::path::{Move, MoveKind, PathContext};

#[derive(Default)]
pub(super) struct Departure {
    checked: Option<BlockPos>,
    attempted: bool,
    rim_checked: Option<BlockPos>,
    rim_attempted: bool,
}

impl Departure {
    pub(super) fn route(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        next: &Json,
        events: &EventStore,
    ) -> Option<Vec<Move>> {
        let origin = s.feet();
        let cast = s.count("water_bucket") > 0;
        if cast {
            if self.rim_attempted
                || self
                    .rim_checked
                    .is_some_and(|p| p.dist_sqr(origin) < 12 * 12)
                || stage.b("fastStart") != Some(true)
                || s.hurt_time > 0
                || !s.inventory.iter().flatten().any(|i| {
                    i.count > 0
                        && i.short() == "shield"
                        && i.durability_left().is_none_or(|n| n > 10)
                })
                || !s.inventory.iter().flatten().any(|i| {
                    i.count > 0
                        && matches!(
                            i.short(),
                            "iron_chestplate" | "diamond_chestplate" | "netherite_chestplate"
                        )
                        && i.durability_left().is_none_or(|n| n >= 3)
                })
                || !s.inventory.iter().take(36).flatten().any(|i| {
                    i.count > 0
                        && (i.short().ends_with("_axe") || i.short().ends_with("_sword"))
                        && crate::inventory::attack_damage(i.short()) >= 6.
                        && i.durability_left().is_none_or(|n| n > 10)
                })
            {
                return None;
            }
        } else if self.attempted
            || self.checked.is_some_and(|p| p.dist_sqr(origin) < 24 * 24)
            || origin.y < 48
            || s.count("bucket") < 2
        {
            return None;
        }
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || [
                "allowPlace",
                "allowBreak",
                "explore",
                "speedcast",
                "surveyLakes",
            ]
            .iter()
            .any(|k| stage.b(k) == Some(false))
            || stage.get("lakeSearchLegs").is_some()
            || next.s("kind") != Some("scout")
            || next.i("nearbyMatches") != Some(0)
            || next.b("seekLake") == Some(true)
            || !next
                .get("lookFor")?
                .as_array()?
                .iter()
                .any(|v| matches!(v.as_str(), Some("iron_ore" | "diamond_ore")))
            || !s.integrated
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.health < 16.
            || s.food < 16
            || s.count("obsidian") > 0
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(s.pos) < 100.
            })
            || !cast && buried(w, origin)
        {
            return None;
        }
        let mut has_pick = false;
        for item in s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|i| i.count > 0 && i.durability_left().is_none_or(|n| n > 3))
        {
            match item.short() {
                "stone_pickaxe" | "copper_pickaxe" | "iron_pickaxe" => has_pick = true,
                "diamond_pickaxe" | "netherite_pickaxe" => return None,
                _ => {}
            }
        }
        if !has_pick {
            return None;
        }
        let dest = if cast {
            if !crate::speedcast::Speedcast::funded_cast(s) {
                return None;
            }
            self.rim_checked = Some(origin);
            crate::speedcast::Speedcast::departure_rim(s, w)?
        } else {
            self.checked = Some(origin);
            crate::speedcast::Speedcast::mining_bank(s, w)?
        };
        if !(1..=20 * 20).contains(&origin.dist_sqr(dest)) {
            return None;
        }
        if !cast {
            let mut at_bank = s.clone();
            at_bank.pos = dest.bottom_center();
            crate::progression::departure_water(&at_bank, w, next, events)?;
        }
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 1;
        let walk = |a, b| {
            let route = crate::path::plan(&ctx, a, &Goal::Block(b), 320);
            (route.complete
                && route.end() == Some(b)
                && route.moves.len() <= 24
                && route.moves.iter().all(|m| {
                    matches!(
                        m.kind,
                        MoveKind::Traverse
                            | MoveKind::Diagonal
                            | MoveKind::Ascend
                            | MoveKind::Descend
                    ) && m.place.is_none()
                        && m.breaks.is_empty()
                        && footing(w, m.to)
                        && (!cast
                            || w.block(m.to.down())
                                .is_some_and(|b| b.full() && !b.dangerous)
                                && [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().all(
                                    |(dx, dz)| {
                                        [-1, 0].into_iter().all(|dy| {
                                            w.block(m.to.offset(dx, dy, dz))
                                                .is_some_and(|b| !b.dangerous && !b.is_lava())
                                        })
                                    },
                                ))
                        && !s.entities.iter().any(|e| {
                            e.alive
                                && (e.hostile || e.targeting_me || e.fuse_lit)
                                && e.pos.distance_sqr(m.to.bottom_center()) < 100.
                        })
                }))
            .then_some(route.moves)
        };
        let forward = walk(origin, dest)?;
        walk(dest, origin)?;
        if cast {
            self.rim_attempted = true;
        } else {
            self.attempted = true;
        }
        Some(forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn fixture() -> (Snapshot, GridWorld, Json, Json, EventStore) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "bucket", 2);
        sim.give(1, "iron_pickaxe", 1);
        for x in 14..=18 {
            for z in -2..=2 {
                sim.world.set(BlockPos::new(x, 63, z), "water");
            }
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["diamond_ore", "deepslate_diamond_ore"])
            .with("nearbyMatches", 0);
        (s, sim.world, stage, hint, EventStore::new("qa".into()))
    }

    #[test]
    fn short_dry_water_detour_previews_collection_and_never_repeats() {
        let (mut s, w, stage, hint, events) = fixture();
        let mut d = Departure::default();
        let route = d.route(&s, &w, &stage, &hint, &events).unwrap();
        assert!(
            route
                .iter()
                .all(|m| m.place.is_none() && m.breaks.is_empty())
        );
        let landing = route.last().unwrap().to;
        s.pos = landing.bottom_center();
        let fill = crate::progression::departure_water(&s, &w, &hint, &events).unwrap();
        assert_eq!(fill.s("operation"), Some("fill_bucket"));
        s.pos = Vec3::new(28.5, 64., 0.5);
        assert!(d.route(&s, &w, &stage, &hint, &events).is_none());
    }

    #[test]
    fn water_detour_respects_limits_and_nearby_ore() {
        let (s, mut w, stage, hint, events) = fixture();
        let route =
            |a: &Json, n: &Json, w: &GridWorld| Departure::default().route(&s, w, a, n, &events);
        for key in [
            "allowBreak",
            "allowPlace",
            "freshWorld",
            "explore",
            "speedcast",
            "surveyLakes",
        ] {
            assert!(route(&stage.clone().with(key, false), &hint, &w).is_none());
        }
        assert!(route(&stage.clone().with("lakeSearchLegs", 0), &hint, &w).is_none());
        assert!(route(&stage, &hint.clone().with("nearbyMatches", 1), &w).is_none());
        for z in -28..=28 {
            for y in 58..64 {
                w.set(BlockPos::new(6, y, z), "air");
            }
        }
        assert!(route(&stage, &hint, &w).is_none());
    }

    fn cavern() -> (Snapshot, GridWorld, Json, Json, EventStore) {
        let mut w = GridWorld::flat();
        w.ground = -6;
        for x in -1..=2 {
            for z in 10..16 {
                w.set(BlockPos::new(x, -7, z), "lava");
            }
        }
        // A real ceiling over the ore scout should not rule out a
        // visible, open apron beyond the tunnel exit.
        for z in -3..=3 {
            w.set(BlockPos::new(0, -3, z), "stone");
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, -6., 0.5));
        for (i, (id, n)) in [
            ("bucket", 1),
            ("water_bucket", 1),
            ("cobblestone", 14),
            ("flint_and_steel", 1),
            ("stone_pickaxe", 1),
            ("bread", 3),
            ("shield", 1),
            ("iron_chestplate", 1),
            ("stone_axe", 1),
            ("crafting_table", 1),
            ("stick", 2),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(i, id, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let (_, _, stage, hint, events) = fixture();
        (
            s,
            sim.world,
            stage.with("fastStart", true),
            hint.with("lookFor", vec!["iron_ore", "deepslate_iron_ore"]),
            events,
        )
    }

    #[test]
    fn stone_pick_scout_can_use_one_visible_cavern_rim_before_mining_iron() {
        let (mut s, w, stage, hint, events) = cavern();
        let mut d = Departure {
            attempted: true,
            ..Default::default()
        };
        let path = d.route(&s, &w, &stage, &hint, &events).unwrap();
        assert!(
            path.iter()
                .all(|m| m.place.is_none() && m.breaks.is_empty())
        );
        assert!(d.route(&s, &w, &stage, &hint, &events).is_none());
        s.pos = path.last().unwrap().to.bottom_center();
        let plan = crate::progression::plan(
            &s,
            &w,
            &events,
            &stage
                .with("goal", "dragon")
                .with("pinnedGather", true)
                .with("allowBreak", true)
                .with("allowPlace", true)
                .with("surveyLakes", false)
                .with("speedcast", true)
                .with("creditsRun", true),
        );
        assert_eq!(
            plan.get("next").and_then(|n| n.b("compactEdge")),
            Some(true),
            "{plan}"
        );
    }

    #[test]
    fn cavern_departure_requires_permission_supplies_visibility_and_a_return() {
        let (s, mut w, stage, hint, events) = cavern();
        let route = |s: &Snapshot, w: &GridWorld, a: &Json, n: &Json| {
            Departure::default().route(s, w, a, n, &events)
        };
        for key in [
            "speedcast",
            "fastStart",
            "surveyLakes",
            "allowBreak",
            "allowPlace",
        ] {
            assert!(route(&s, &w, &stage.clone().with(key, false), &hint).is_none());
        }
        assert!(route(&s, &w, &stage.clone().with("lakeSearchLegs", 12), &hint).is_none());
        assert!(route(&s, &w, &stage, &hint.clone().with("nearbyMatches", 1)).is_none());
        for i in 0..=8 {
            let mut weak = s.clone();
            weak.inventory[i] = None;
            assert!(route(&weak, &w, &stage, &hint).is_none(), "slot {i}");
        }
        for x in -30..=30 {
            for y in -6..=-4 {
                w.set(BlockPos::new(x, y, 4), "stone");
            }
        }
        assert!(route(&s, &w, &stage, &hint).is_none());
        for x in -30..=30 {
            for y in -11..=-4 {
                w.set(BlockPos::new(x, y, 4), "air");
            }
        }
        assert!(route(&s, &w, &stage, &hint).is_none());
    }
}
