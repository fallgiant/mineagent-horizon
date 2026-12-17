//! A food survey may start just outside the local hunt radius. Follow only
//! confirmed, traversable feeding grounds, even when foliage blocks sight.
use super::*;

const HERD_RANGE: f64 = 64.;

#[derive(Default)]
pub(super) struct Detour {
    legs: std::collections::VecDeque<(u64, BlockPos)>,
    sampled: Option<u64>,
    pasture: Option<Pasture>,
}

// A chase can displace the player beyond entity tracking range before
// the last carried meal is eaten. Remember a survey area only. Never issue
// an attack, movement order, or inventory assumption from old entity data.
struct Pasture {
    at: Vec3,
    first_seen: u64,
    tick: u64,
    attempts: u8,
    previous: Option<f64>,
    misses: u8,
}

impl Detour {
    pub(super) fn observe(&mut self, s: &Snapshot, enabled: bool) {
        if !enabled
            || !s.integrated
            || !s.in_world
            || s.dead
            || s.creative
            || !s.pos.is_finite()
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !same_id(id, &s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || self.sampled.is_some_and(|t| s.tick < t)
        {
            self.pasture = None;
            self.sampled = None;
            return;
        }
        if self.sampled.is_some_and(|t| s.tick - t < 20) {
            return;
        }
        self.sampled = Some(s.tick);
        // Sample at most once per second. Require two distinct adult
        // livestock candidates in the same area, not a lone fleeing mob.
        let mut animals = Vec::new();
        for e in &s.entities {
            if !matches!(e.short_kind(), "cow" | "pig" | "sheep")
                || e.pos.y < 48.
                || e.pos.distance_sqr(s.pos) > HERD_RANGE * HERD_RANGE
                || same_id(&e.uuid, &s.player_uuid)
                || prey(s, e, false).is_none()
                || near_threat(s, e.pos)
            {
                continue;
            }
            if animals.iter().any(|other: &&EntityInfo| {
                other.id != e.id
                    && !same_id(&other.uuid, &e.uuid)
                    && other.pos.distance_sqr(e.pos) <= 14. * 14.
            }) {
                // A pair at the edge of tracking may stay in view while
                // climbing out of a mine. Refresh its location, not the
                // confirmation delay or the progress budget. Otherwise a
                // sample every second keeps postponing recall indefinitely.
                if let Some(old) = self.pasture.as_mut()
                    && old.at.distance_sqr(e.pos) <= 14. * 14.
                    && s.tick.saturating_sub(old.tick) < 900
                {
                    old.at = e.pos;
                    old.tick = s.tick;
                    break;
                }
                self.pasture = Some(Pasture {
                    at: e.pos,
                    first_seen: s.tick,
                    tick: s.tick,
                    attempts: 0,
                    previous: None,
                    misses: 0,
                });
                break;
            }
            if animals.len() < 12 {
                animals.push(e);
            }
        }
    }

    pub(super) fn recall(&mut self, s: &Snapshot) -> Option<Vec3> {
        let pasture = self.pasture.as_mut()?;
        let distance = s.pos.sub(pasture.at).horizontal_length();
        let age = s.tick.checked_sub(pasture.tick)?;
        if age > 2000 || distance < 26. {
            self.pasture = None;
            return None;
        }
        // In particular never turn back into a pack while still escaping.
        if pasture.attempts >= 8
            || pasture.misses >= 2
            || s.tick.checked_sub(pasture.first_seen)? < 60
            || distance > 150.
            || s.health < 14.
            || s.food < 11
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.on_fire
            || near_threat(s, pasture.at)
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 16. * 16.
            })
        {
            return None;
        }
        if pasture
            .previous
            .replace(distance)
            .is_some_and(|last| distance + 4. > last)
        {
            pasture.misses += 1;
            if pasture.misses >= 2 {
                return None;
            }
        } else {
            pasture.misses = 0;
        }
        pasture.attempts += 1;
        Some(pasture.at)
    }

    pub(super) fn approach(
        &mut self,
        s: &Snapshot,
        world: &dyn BlockView,
        can_cook: bool,
    ) -> Option<Action> {
        // Called only when a forage action was requested and all local sources
        // failed. Never interrupt an active journey or spend a stocked reserve.
        if !can_survey(s, world, None)
            || s.feet().y < 48
            || s.food <= 4
            || s.health < 8.
            || s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| i.short() != "chicken")
                .filter_map(|i| inventory::food_value(&i.id).map(|(n, _)| n * i.count))
                .sum::<u32>()
                >= 8
        {
            return None;
        }
        self.legs.retain(|&(t, _)| s.tick >= t && s.tick - t < 900);
        if self.legs.len() >= 3 || self.legs.iter().any(|&(_, p)| p.dist_sqr(s.feet()) <= 16) {
            return None;
        }
        let w = &frontier::View::new(world);
        if roofed(w, s.feet()) {
            return None;
        }
        let limit = if s.food <= 10 { 42. } else { HERD_RANGE };
        let hungry = (7..=14).contains(&s.food)
            && !s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0 && i.short() != "chicken" && inventory::food_value(&i.id).is_some()
            });
        // Direct pursuit ends at 18 blocks. Local A* checks only three
        // animals with 420 nodes each. Let the larger detour search also
        // consider nearer animals when hungry, without authorizing combat.
        let minimum = if hungry && s.integrated { 8. } else { 22. };
        let mut herd = hunt_candidates(s, w, minimum..=limit, can_cook);
        herd.retain(|(e, _, _)| {
            (matches!(e.short_kind(), "cow" | "pig" | "sheep" | "chicken")
                || (hungry
                    && e.short_kind() == "rabbit"
                    && e.pos.distance_sqr(s.pos) <= 36. * 36.
                    && line_of_sight(w, s.eye(), e.eye())))
                && (e.pos.y - s.pos.y).abs() <= if hungry { 16. } else { 8. }
                && !roofed(w, e.pos.block())
        });
        // Give one candidate beyond the first three a chance when a
        // cluster on the far side of a ravine dominates the local ranking.
        if hungry && s.integrated && herd.len() > 3 {
            herd.swap(1, 3);
        }
        // Use the same flat-ground cost as the A* heuristic on long surveys.
        // Parkour stays disabled and herd_walk() executes only the first short leg.
        let ctx = dry_context(w);
        let mut plans = 0;
        for &(animal, _, _) in &herd {
            // A single adult pig, cow or sheep is worth approaching on an
            // empty stomach. Use only a short walking leg, with no attack
            // until the normal local hunt has rechecked the animal and site.
            let single = hungry
                && animal.pos.distance_sqr(s.pos) <= 48. * 48.
                && matches!(animal.short_kind(), "cow" | "pig" | "sheep" | "rabbit");
            if !single
                && !herd.iter().any(|(other, _, _)| {
                    other.id != animal.id && other.pos.distance_sqr(animal.pos) <= 14. * 14.
                })
            {
                continue;
            }
            plans += 1;
            if plans > 2 {
                break;
            }
            let goal = crate::path::Goal::Block(animal.pos.block());
            let route = crate::path::plan(&ctx, s.feet(), &goal, if hungry { 1600 } else { 900 });
            if route.moves.len() > (s.pos.distance(animal.pos) as usize + 10)
                || !safe_route(s, w, &route)
                || route.moves.iter().any(|m| {
                    m.to.y < s.feet().y.min(animal.pos.block().y) - 3
                        || w.block(m.to.down())
                            .is_none_or(|b| b.id.ends_with("_leaves"))
                })
            {
                continue;
            }
            let start = s.pos.distance(animal.pos);
            let local = start < 22.;
            let gain = if local { 4. } else { 7. };
            let Some(step) = route.moves.iter().take(14).rev().find(|m| {
                let remaining = m.to.bottom_center().distance(animal.pos);
                (!local || remaining >= 2.) && remaining + gain <= start
                    && !roofed(w, m.to)
            }) else {
                continue;
            };
            self.legs.push_back((s.tick, s.feet()));
            return Some(herd_walk(step.to, 0.));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn fixture() -> (Forage, Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.food = 20;
        s.inventory[0] = Some(Item::new("minecraft:cooked_beef", 2));
        s.entities = (1..=2)
            .map(|id| EntityInfo {
                id,
                uuid: format!("pig{id}"),
                kind: "minecraft:pig".into(),
                width: 0.9,
                height: 0.9,
                alive: true,
                pos: Vec3::new(0.5, 64., id as f64 + 0.5),
                ..Default::default()
            })
            .collect();
        (
            Forage {
                allow_kitchen: true,
                ..Default::default()
            },
            s,
            sim.world,
        )
    }

    #[test]
    fn unreachable_group_does_not_hide_a_nearer_dry_detour() {
        let (mut f, mut s, mut w) = fixture();
        s.food = 10;
        s.inventory[0] = None;
        let p = s.feet();
        let pig = s.entities[0].clone();
        s.entities.clear();
        for (id,x,z) in [(1,10,0),(2,10,3),(3,10,-3),(4,-16,0)] {
            s.entities.push(EntityInfo {
                id, uuid:format!("pig{id}"), pos:p.offset(x,0,z).bottom_center(),
                ..pig.clone()
            });
        }
        for z in -40..=40 { w.set(p.offset(5, -1, z), "lava"); }
        for y in 0..3 { w.set(p.offset(-8,y,0), "stone"); }
        assert!(hunt(&s,&w,false,false).is_none());
        let (tool,args)=f.herd.approach(&s,&w,false).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert!(args.i("x").unwrap()<0);
        assert_eq!(args.b("allowBreak"),Some(false));
    }

    #[test]
    fn hungry_detour_closes_the_middle_distance_without_authorizing_a_swing() {
        for dx in [-20, -10, 10, 20] {
            let (mut f, mut s, mut w) = fixture();
            s.entities.truncate(1);
            s.entities[0].pos = s.feet().offset(dx, 0, 0).bottom_center();
            s.food = 10;
            s.inventory[0] = None;
            let p = s.feet();
            // Low ridge obscures the animal. The dry path around it is short.
            for y in 0..3 { w.set(p.offset(dx/2, y, 0), "stone"); }
            assert!(!line_of_sight(&w, s.eye(), s.entities[0].eye()));
            let (tool, args) = f.herd.approach(&s, &w, false).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("herdWalk"), Some(true));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert!(f.herd.approach(&s, &w, false).is_none());
            for z in -32..=32 { w.set(p.offset(dx/2, -1, z), "lava"); }
            assert!(Detour::default().approach(&s, &w, false).is_none());
            w.blocks.clear();
            s.entities[0].custom_named = true;
            assert!(Detour::default().approach(&s, &w, false).is_none());
        }
    }

    #[test]
    fn lost_herd_guides_only_a_food_survey_and_requires_fresh_prey_before_striking() {
        let (mut f, mut s, w) = fixture();
        f.observe(&s);
        let mut pigs = std::mem::take(&mut s.entities);
        s.pos.x = 116.5;
        s.tick += 850;
        s.inventory[0] = None;
        f.survey_dimension.clone_from(&s.dimension);
        f.bearing = Some(Vec3::new(1., 0., 0.));
        for x in [76., 92., 108.] {
            f.surveys.push_back(Vec3::new(x, 64., 0.).block());
        }
        assert!(f.next(&s, &w).is_none());
        let mut walks = 0;
        while s.pos.x > 34. && walks < 8 {
            let at = f.frontier(&s, &w, 0, 16., None).unwrap();
            assert!(at.x + 5 < s.feet().x, "{at:?}");
            walks += 1;
            s.pos = at.bottom_center();
            s.tick += 70;
            assert!(f.next(&s, &w).is_none());
        }
        assert!(s.pos.x <= 34.);
        s.pos = Vec3::new(0.5, 64., 0.5);
        s.tick += 100;
        for pig in &mut pigs {
            pig.custom_named = true;
        }
        s.entities = pigs;
        assert!(f.next(&s, &w).is_none());
        s.entities.clear();
        s.entities.push(EntityInfo {
            uuid: "fresh".into(),
            id: 42,
            kind: "minecraft:cow".into(),
            width: 0.9,
            height: 1.4,
            alive: true,
            pos: Vec3::new(2.5, 64., 0.5),
            ..Default::default()
        });
        let (tool, args) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.s("uuid"), Some("fresh"));
    }

    #[test]
    fn tracked_pair_at_the_mine_exit_guides_a_dry_leg_after_losing_contact() {
        let (mut f, mut s, w) = fixture();
        s.inventory[0] = None;
        for e in &mut s.entities {
            e.pos.x -= 60.;
        }
        for _ in 0..5 {
            f.observe(&s);
            s.tick += 20;
        }
        // The last sighting is only one second old. It must still guide
        // the food search even when continuing the old bearing is cheaper.
        s.entities.clear();
        f.survey_dimension.clone_from(&s.dimension);
        f.bearing = Some(Vec3::new(1., 0., 0.));
        assert!(f.next(&s, &w).is_none());
        let q = f.frontier(&s, &w, 0, 16., None).unwrap();
        assert!(q.x < -5, "{q:?}");
        assert!(safe(&w, q));
        assert!(f.next(&s, &w).is_none());
    }

    #[test]
    fn repeated_observations_do_not_rearm_an_inaccessible_herd() {
        let (mut f, mut s, _) = fixture();
        for e in &mut s.entities {
            e.pos.x += 65.;
        }
        f.observe(&s);
        assert!(f.herd.pasture.is_none());
        for e in &mut s.entities {
            e.pos.x -= 5.;
        }
        for i in 0..10 {
            s.tick += 20;
            f.observe(&s);
            assert_eq!(f.herd.recall(&s).is_some(), matches!(i, 3 | 4), "sample {i}");
        }
        s.entities.clear();
        s.tick += 70;
        assert!(f.herd.recall(&s).is_none());
    }

    #[test]
    fn no_pasture_from_one_animal_protected_stock_or_another_session() {
        for case in [
            "single",
            "baby",
            "tamed",
            "named",
            "remote",
            "disabled",
            "duplicate",
            "death",
            "changed_world",
        ] {
            let (mut f, mut s, _) = fixture();
            match case {
                "single" => s.entities.truncate(1),
                "baby" => s.entities[0].width = 0.45,
                "tamed" => s.entities[0].tamed = true,
                "named" => s.entities[0].custom_named = true,
                "duplicate" => s.entities[0].uuid = "pig2".into(),
                "remote" => s.integrated = false,
                "disabled" => f.allow_kitchen = false,
                _ => {}
            }
            f.observe(&s);
            s.tick += 120;
            s.pos.x = 90.;
            s.entities.clear();
            if case == "death" {
                s.dead = true;
            }
            if case == "changed_world" {
                s.dimension = "minecraft:the_nether".into();
            }
            f.observe(&s);
            assert!(f.herd.recall(&s).is_none(), "{case}");
        }
    }

    #[test]
    fn abandon_stalled_expired_or_threatened_bearings() {
        let (mut f, mut s, _) = fixture();
        f.observe(&s);
        s.tick += 100;
        s.pos.x = 85.;
        s.entities.truncate(1);
        s.entities[0].hostile = true;
        s.entities[0].pos.x = 74.;
        assert!(f.herd.recall(&s).is_none());
        s.entities.clear();
        assert!(f.herd.recall(&s).is_some());
        s.tick += 40;
        assert!(f.herd.recall(&s).is_some());
        s.tick += 40;
        assert!(f.herd.recall(&s).is_none());
        let (mut f, mut s, _) = fixture();
        f.observe(&s);
        s.entities.clear();
        s.tick += 2001;
        s.pos.x = 85.;
        assert!(f.herd.recall(&s).is_none());
    }
}
