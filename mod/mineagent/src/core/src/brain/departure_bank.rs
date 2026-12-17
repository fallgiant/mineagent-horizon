//! A surface mine can otherwise finish dozens of blocks below the first
//! usable water. Try a single short, reversible walk before a blind descent.
//! The real bucket action must still be selected from a new observation.
use super::*;
use crate::path::{Move, MoveKind, PathContext};

#[derive(Default)]
pub(super) struct Departure {
    checked: Option<BlockPos>,
    attempted: bool,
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
        if self.attempted
            || self.checked.is_some_and(|p| p.dist_sqr(origin) < 24 * 24)
            || stage.s("goal") != Some("credits")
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
            || origin.y < 48
            || !s.integrated
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.health < 16.
            || s.food < 16
            || s.count("bucket") < 2
            || s.count("water_bucket") > 0
            || s.count("obsidian") > 0
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(s.pos) < 100.
            })
            || buried(w, origin)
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
        self.checked = Some(origin);
        let dest = crate::speedcast::Speedcast::mining_bank(s, w)?;
        if !(1..=20 * 20).contains(&origin.dist_sqr(dest)) {
            return None;
        }
        let mut at_bank = s.clone();
        at_bank.pos = dest.bottom_center();
        crate::progression::departure_water(&at_bank, w, next, events)?;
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
        self.attempted = true;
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
}
