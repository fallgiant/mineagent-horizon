//! A missing drop does not make a working fortress spawner a spent landmark.
//! A sighting near a visible cage can start a screened watch but never renew it.
use super::*;

pub(in crate::endgame) struct Farm {
    cage: BlockPos,
    uuid: String,
    engaged: u64,
    waiting: Option<u64>,
    airborne: Option<u64>,
    unreachable: Option<u64>,
    screen_only: bool,
    walks: u8,
}

fn supported(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.id == "spawner")
        && [p.down(), p.down().down()]
            .into_iter()
            .any(|q| masonry(w, q) && connected(w, q))
}

fn deck(w: &dyn BlockView, p: BlockPos) -> bool {
    masonry(w, p.down())
        && connected(w, p.down())
        && dry(w, p)
        && protected_deck(w, p)
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                let side = p.offset(x, 0, z);
                [side.down(), side, side.up()].into_iter().all(|q| {
                    w.block(q).is_some_and(|b| {
                        b.fluid == Fluid::None
                            && !matches!(b.id.as_str(), "fire" | "soul_fire" | "magma_block")
                    })
                })
            })
}

impl Endgame {
    // After rod pickup a nearby active blaze can prevent a safe gold
    // approach. Clear a single exposed attacker before scouting away.
    // Never initiate a new fortress search or follow one over a trench.
    pub(in crate::endgame) fn defend_deck(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.tick < self.next_deck_defense || !s.integrated || !s.in_world || s.dead || s.creative
            || !s.on_ground || s.in_lava || s.in_water || s.on_fire || s.using_item
            || s.health < 15. || s.food < 16 || s.screen_open || s.menu.is_some()
            || s.count("blaze_rod") + s.count("blaze_powder") == 0
            || !s.offhand().is_some_and(|it| it.short() == "shield") || s.offhand_cooldown
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            || self.hunt.as_ref().is_some_and(|h| h.kind == "enderman")
            || !deck(w, s.feet())
        { return None; }
        let mut hostiles = s.entities.iter().filter(|e| e.alive && (e.hostile || e.targeting_me)
            && e.pos.distance_sqr(s.pos) <= 12. * 12.);
        let e = hostiles.next()?;
        if hostiles.next().is_some() || e.short_kind() != "blaze"
            || e.pos.distance_sqr(s.pos) > 36. || !safe_chase(s, w, e) || drop_risk(s, w, e.pos)
        { return None; }
        let mut step = fight(s, "blaze", Some(&e.uuid), None)?;
        let farm = Farm::armed(s, w, &step)?;
        step.1.set("seconds", 6);
        self.record_hunt(s, "blaze", &step)?;
        self.blaze_farm = Some(farm);
        self.next_deck_defense = s.tick.saturating_add(300);
        Some(step)
    }
}

// Only the campaign's own one-shot spawner hunt can be released. The
// combat controller remains free to block projectiles or defend itself.
impl Endgame {
    pub(crate) fn release_blaze(&mut self, s: &Snapshot, w: &dyn BlockView, uuid: &str) -> bool {
        let Some(farm) = self.blaze_farm.as_mut() else {
            return false;
        };
        if s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !s.in_world
            || s.dead
            || !s.integrated
            || !s.on_ground
            || s.in_lava
            || s.on_fire
            || s.health <= 10.
            || s.hurt_time > 0
            || farm.uuid != uuid
            || s.pos.distance_sqr(farm.cage.center()) > 16. * 16.
            || !self
                .hunt
                .as_ref()
                .is_some_and(|h| h.kind == "blaze" && h.uuid == uuid)
        {
            return false;
        }
        let Some(e) = s.entity_by_uuid(uuid).filter(|e| {
            e.alive && e.health != Some(0.) && e.short_kind() == "blaze" && e.pos.is_finite()
        }) else {
            return false;
        };
        if !deck(w, s.feet()) || !supported(w, farm.cage) {
            return false;
        }
        // A hit can push a valid target off the deck during the order.
        // Stop immediately above lava. Allow ordinary short flights over
        // solid ground to settle before giving up a live pursuit.
        let mut molten = false;
        for depth in 0..=5 {
            let Some(b) = w.block(e.pos.block().offset(0, -depth, 0)) else {
                break;
            };
            if b.is_lava() {
                molten = true;
                break;
            }
            if !b.passable() {
                break;
            }
        }
        if !molten {
            // Full chase proof is costlier than the column check and is
            // only needed for the sustained-hover timer.
            if farm.unreachable.is_none() && (s.tick.saturating_sub(farm.engaged) % 4) != 0 {
                return false;
            }
            if e.pos.distance_sqr(s.pos) < 9. || safe_chase(s, w, e) {
                farm.unreachable = None;
                return false;
            }
            if s.tick
                .saturating_sub(*farm.unreachable.get_or_insert(s.tick))
                < 20
            {
                return false;
            }
        }
        farm.screen_only = true;
        true
    }
}

// Prefer a drop lane that still has a floor after ordinary knockback.
// This is a tie-break between already authorized, reachable targets.
pub(in crate::endgame) fn drop_risk(s: &Snapshot, w: &dyn BlockView, pos: Vec3) -> bool {
    let dir = pos.sub(s.pos).horizontal().normalize();
    [1., 2.].into_iter().any(|d| {
        let p = pos.add(dir.scale(d)).block();
        ![p, p.down(), p.up()].into_iter().any(|q| dry(w, q))
    })
}

impl Farm {
    pub(in crate::endgame) fn released(&self, uuid: &str) -> bool {
        self.screen_only && self.uuid == uuid
    }

    pub(in crate::endgame) fn armed(
        s: &Snapshot,
        w: &dyn BlockView,
        action: &Step,
    ) -> Option<Self> {
        let e = s.entity_by_uuid(action.1.s("uuid")?)?;
        Self::near(s, w, e, false)
    }

    pub(in crate::endgame) fn sighted(
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<Self> {
        if !s.integrated || !deck(w, s.feet()) {
            return None;
        }
        let e = s.entities.iter().find(|e| {
            e.short_kind() == "blaze"
                && e.alive
                && e.health != Some(0.)
                && !e.custom_named
                && !e.is_player
                && !e.tamed
                && !e.uuid.trim().is_empty()
                && skip != Some(e.uuid.as_str())
                && e.pos.distance_sqr(s.pos) <= 144.
                && sight(w, s.eye(), e.eye(), None)
        })?;
        Self::near(s, w, e, true)
    }

    fn near(
        s: &Snapshot,
        w: &dyn BlockView,
        e: &crate::snapshot::EntityInfo,
        screen_only: bool,
    ) -> Option<Self> {
        if e.short_kind() != "blaze" || !e.pos.is_finite() || !s.on_ground {
            return None;
        }
        // At most 405 probes, once on dispatch rather than every combat tick.
        let origin = e.pos.block();
        for dy in [0, 1, -1, -2, -3] {
            for dx in -4..=4 {
                for dz in -4..=4 {
                    let cage = origin.offset(dx, dy, dz);
                    if cage.center().distance_sqr(s.pos) <= 16. * 16.
                        && supported(w, cage)
                        && visible(w, s, cage)
                    {
                        return Some(Self {
                            cage,
                            uuid: e.uuid.clone(),
                            engaged: s.tick,
                            waiting: None,
                            airborne: None,
                            unreachable: None,
                            screen_only,
                            walks: 0,
                        });
                    }
                }
            }
        }
        None
    }

    pub(in crate::endgame) fn stage(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<Step> {
        if (!self.screen_only && skip == Some(self.uuid.as_str()))
            || s.tick.checked_sub(self.engaged)? > 20 * 90
            || s.tick.checked_sub(*self.waiting.get_or_insert(s.tick))? > 20 * 53
            || !s.on_ground
            || s.dead
            || s.health <= 10.
            || s.food <= 6
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || s.pos.distance_sqr(self.cage.center()) > 20. * 20.
            || !supported(w, self.cage)
            || !dry(w, s.feet())
            || !s
                .inventory
                .iter()
                .flatten()
                .any(|i| i.short().ends_with("_sword") || i.short().ends_with("_axe"))
        {
            return None;
        }
        let mut hovering = None;
        for e in &s.entities {
            if !e.alive
                || e.health == Some(0.)
                || !(e.hostile
                    || e.targeting_me
                    || e.is_player
                    || e.fuse_lit
                    || e.short_kind() == "blaze")
                || e.pos.distance_sqr(s.pos) > 14. * 14.
                    && e.pos.distance_sqr(self.cage.center()) > 12. * 12.
            {
                continue;
            }
            if e.short_kind() != "blaze"
                || e.custom_named
                || e.tamed
                || e.is_player
                || e.uuid.is_empty()
                || !e.pos.is_finite()
                || (e.uuid == self.uuid || Some(e.uuid.as_str()) == skip)
                    && !(self.screen_only && e.uuid == self.uuid)
                || hovering.is_some()
            {
                return None;
            }
            hovering = Some(e);
        }
        // Never stand under fire waiting for a flying mob to come down.
        // Seek a screened stance behind the cage or masonry, with no new
        // attack permission. Ordinary pursuit runs first on every replan.
        let sheltered = |p: BlockPos| {
            hovering.is_none_or(|e| {
                let ray = e.eye().sub(p.bottom_center().add(Vec3::new(0., 1.5, 0.)));
                e.pos.distance_sqr(p.bottom_center()) >= 16.
                    && (1..32).any(|i| {
                        let q = e.eye().sub(ray.scale(f64::from(i) / 32.)).block();
                        w.block(q).is_some_and(|b| {
                            b.full() && b.standable() && !b.falls && b.fluid == Fluid::None
                        })
                    })
            })
        };
        let screened = self.screen_only && sheltered(s.feet());
        if !screened
            && hovering.is_some()
            && s.tick.checked_sub(*self.airborne.get_or_insert(s.tick))? > 20 * 8
        {
            return None;
        }
        if (16.0..=100.0).contains(&s.pos.distance_sqr(self.cage.center()))
            && deck(w, s.feet())
            && sheltered(s.feet())
            && !piglin_exposure(s, s.feet())
        {
            return Some(observe());
        }
        if self.walks >= 3 {
            return None;
        }
        let mut candidates = Vec::new();
        for r in [4, 6, 8] {
            for (x, z) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                for dy in [-1, 0] {
                    let p = self.cage.offset(x * r, dy, z * r);
                    if p != s.feet()
                        && p.dist_sqr(self.cage) <= 100
                        && deck(w, p)
                        && !piglin_exposure(s, p)
                    {
                        let exposed = !sheltered(p);
                        // Open deck: keep moving across its line of fire, not
                        // into the mob or off the deck to a distant landmark.
                        if exposed
                            && (p.dist_sqr(s.feet()) > 64
                                || p.dist_sqr(s.feet()) < 9
                                || hovering
                                    .is_some_and(|e| e.pos.distance_sqr(p.bottom_center()) < 25.))
                        {
                            continue;
                        }
                        candidates.push((exposed, p.dist_sqr(s.feet()), p));
                    }
                }
            }
        }
        // A narrow deck may offer a single shielded lane directly
        // behind a one-block plinth. Check the loaded line through it.
        if self.screen_only
            && let Some(e) = hovering
        {
            let away = self.cage.center().sub(e.eye()).horizontal().normalize();
            for r in [4., 5., 6., 7., 8.] {
                let p = self.cage.center().add(away.scale(r)).block().down();
                if p != s.feet() && deck(w, p) && !piglin_exposure(s, p) && sheltered(p) {
                    candidates.push((false, p.dist_sqr(s.feet()), p));
                }
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        for (_, _, p) in candidates.into_iter().take(4) {
            let walk = if let Some(e) = hovering {
                checked_leg(s, w, p, false, |route| {
                    route.moves.len() <= 12
                        && route.moves.iter().all(|m| {
                            deck(w, m.to)
                                && !near_piglin(s, m.to, false)
                                && e.pos.distance_sqr(m.to.bottom_center()) >= 16.
                        })
                })
            } else {
                outbound_leg(s, w, p)
            };
            if let Some(step) = walk
                && step.1.i("x") == Some(p.x.into())
                && step.1.i("y") == Some(p.y.into())
                && step.1.i("z") == Some(p.z.into())
            {
                self.walks += 1;
                return Some(step);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item};

    fn deck_hunt(x: i32, z: i32) -> (Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.on_ground = true;
        s.inventory[0] = Some(Item::new("iron_sword", 1));
        let mut w = sim.world;
        for a in -12..=12 {
            for b in -12..=12 {
                w.set(s.feet().offset(a, -1, b), "nether_bricks");
            }
        }
        let cage = s.feet().offset(5 * x - z, 1, 5 * z + x);
        w.set(cage.down(), "nether_bricks");
        w.set(cage, "spawner");
        s.entities.push(EntityInfo {
            id: 77,
            uuid: "first".into(),
            kind: "minecraft:blaze".into(),
            height: 1.8,
            width: 0.6,
            alive: true,
            hostile: true,
            health: Some(20.),
            pos: s.feet().offset(3 * x, 0, 3 * z).bottom_center(),
            ..Default::default()
        });
        (s, w, cage)
    }

    #[test]
    fn pearl_handoff_defends_one_open_deck_without_restarting_a_hunt_loop() {
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s, mut w, _) = deck_hunt(dx, dz);
            s.integrated = true;
            s.inventory[1] = Some(Item::new("blaze_rod",1));
            s.inventory[crate::snapshot::OFFHAND] = Some(Item::new("shield",1));
            let mut bot = Endgame::default();
            let step = bot.defend_deck(&s, &w).unwrap();
            assert_eq!(step.0,"combat.start_entity");
            assert_eq!(step.1.i("seconds"),Some(6));
            assert!(bot.defend_deck(&s, &w).is_none());
            s.tick += 301;
            s.health = 10.;
            assert!(bot.defend_deck(&s, &w).is_none());
            s.health = 20.;
            let mut other = s.entities[0].clone();
            other.id += 1;
            s.entities.push(other);
            assert!(bot.defend_deck(&s, &w).is_none());
            s.entities.pop();
            w.set(s.feet().offset(2*dx,-1,2*dz),"lava");
            assert!(bot.defend_deck(&s, &w).is_none());
        }
    }

    #[test]
    fn knockback_across_a_trench_ends_only_the_confirmed_hunt_and_keeps_the_cage() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, cage) = deck_hunt(x, z);
            s.integrated = true;
            let mut bot = Endgame::default();
            let (tool, _) = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert!(!bot.release_blaze(&s, &w, "first"));
            let pit = s.feet().offset(8 * x, 0, 8 * z);
            w.set(pit.down(), "lava");
            s.entities[0].pos = pit.up().bottom_center();
            assert!(!bot.release_blaze(&s, &w, "different"));
            assert!(bot.release_blaze(&s, &w, "first"));
            s.tick += 1;
            let (tool, args) = bot.acquire(&s, &w, "blaze").unwrap();
            let farm = bot.blaze_farm.as_ref().unwrap();
            assert_eq!(farm.cage, cage);
            assert!(farm.screen_only);
            assert_eq!(s.count("blaze_rod"), 0);
            if tool == "baritone.goto" {
                assert_eq!(farm.walks, 1);
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
            } else {
                assert_eq!(tool, "game.get_state");
                assert!(farm.waiting.is_some());
            }
            s.tick += 60;
            s.entities[0].pos = s.feet().offset(3 * x, 0, 3 * z).bottom_center();
            assert_eq!(
                bot.acquire(&s, &w, "blaze").unwrap().1.s("uuid"),
                Some("first")
            );
        }
    }

    #[test]
    fn sustained_hover_can_start_a_watch_without_a_kill_but_never_renew_it() {
        let (mut s, w, _) = deck_hunt(1, 0);
        s.integrated = true;
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        s.entities[0].pos.y += 3.;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.tick += 19;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.tick += 1;
        assert!(bot.release_blaze(&s, &w, "first"));
        let mut fresh = Endgame::default();
        let step = fresh.acquire(&s, &w, "blaze").unwrap();
        assert_ne!(step.0, "combat.start_entity");
        assert!(fresh.hunt.is_none());
        let started = fresh.blaze_farm.as_ref().unwrap().engaged;
        s.tick += 1801;
        fresh.acquire(&s, &w, "blaze");
        assert_eq!(fresh.blaze_farm.as_ref().unwrap().engaged, started);
    }

    #[test]
    fn an_unverified_cage_or_exposed_player_cannot_release_a_hunt() {
        let (mut s, mut w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        let pit = s.feet().offset(8, 0, 0);
        w.set(pit.down(), "lava");
        s.entities[0].pos = pit.bottom_center();
        s.on_fire = true;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.on_fire = false;
        w.set(cage, "air");
        assert!(!bot.release_blaze(&s, &w, "first"));
        assert!(!bot.blaze_farm.unwrap().screen_only);
    }

    #[test]
    fn a_clear_drop_lane_beats_a_nearer_target_at_a_trench() {
        let (mut s, mut w, _) = deck_hunt(1, 0);
        w.set(s.feet().offset(5, -1, 0), "lava");
        let mut other = s.entities[0].clone();
        other.id += 1;
        other.uuid = "dry".into();
        other.pos = s.feet().offset(0, 0, 5).bottom_center();
        assert!(safe_chase(&s, &w, &s.entities[0]));
        assert!(drop_risk(&s, &w, s.entities[0].pos));
        s.entities.push(other);
        let step = Endgame::default().acquire(&s, &w, "blaze").unwrap();
        assert_eq!(step.1.s("uuid"), Some("dry"));
    }

    #[test]
    fn empty_drop_keeps_cage_active_then_reacquires_only_the_new_blaze() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, w, _) = deck_hunt(x, z);
            let mut bot = Endgame::default();
            let first = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(first.1.s("uuid"), Some("first"));
            let mut next = s.entities.pop().unwrap();
            s.tick += 18;
            for elapsed in [0, 300, 600, 990] {
                s.tick = 18 + elapsed;
                assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
                assert_eq!(s.count("blaze_rod"), 0);
            }
            next.id = 78;
            next.uuid = "new".into();
            s.entities.push(next);
            let second = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(second.1.s("uuid"), Some("new"));
            assert_eq!(second.0, "combat.start_entity");
        }
    }

    #[test]
    fn hovering_blaze_prompts_a_dry_flank_instead_of_a_blind_attack() {
        let (mut s, w, _) = deck_hunt(1, 0);
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        s.tick += 25;
        s.entities[0].uuid = "above".into();
        s.entities[0].pos = Vec3::new(5.5, 66.5, 0.5);
        let (tool, args) = bot.acquire(&s, &w, "blaze").unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(bot.blaze_farm.as_ref().unwrap().walks, 1);
        s.tick += 161;
        assert!(
            bot.blaze_farm
                .as_mut()
                .unwrap()
                .stage(&s, &w, None)
                .is_none()
        );
    }

    #[test]
    fn a_watch_is_finite_requires_a_visible_cage_and_yields_to_danger() {
        let (mut s, mut w, cage) = deck_hunt(1, 0);
        let action = fight(&s, "blaze", None, None).unwrap();
        let mut f = Farm::armed(&s, &w, &action).unwrap();
        s.entities.clear();
        assert!(f.stage(&s, &w, Some("first")).is_none());
        assert!(f.stage(&s, &w, None).is_some());
        s.hurt_time = 3;
        assert!(f.stage(&s, &w, None).is_none());
        s.hurt_time = 0;
        w.set(cage, "air");
        assert!(f.stage(&s, &w, None).is_none());
        w.set(cage, "spawner");
        s.tick += 1061;
        assert!(f.stage(&s, &w, None).is_none());
        let (s, mut w, cage) = deck_hunt(1, 0);
        w.set(cage.offset(-1, 0, 0), "nether_bricks");
        assert!(Farm::armed(&s, &w, &action).is_none());
    }
}
