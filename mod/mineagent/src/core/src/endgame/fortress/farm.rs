//! A missing drop does not make a working fortress spawner a spent landmark.
//! Only an actual hunt can start a watch. Never renew it from a sighting.
use super::*;

pub(in crate::endgame) struct Farm {
    cage: BlockPos,
    uuid: String,
    engaged: u64,
    waiting: Option<u64>,
    airborne: Option<u64>,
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

impl Farm {
    pub(in crate::endgame) fn armed(
        s: &Snapshot,
        w: &dyn BlockView,
        action: &Step,
    ) -> Option<Self> {
        let e = s.entity_by_uuid(action.1.s("uuid")?)?;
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
        if skip == Some(self.uuid.as_str())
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
                || e.uuid == self.uuid
                || Some(e.uuid.as_str()) == skip
                || hovering.is_some()
            {
                return None;
            }
            hovering = Some(e);
        }
        // Never stand under fire waiting for a flying mob to come down.
        // Seek a screened stance behind the cage or masonry, with no new
        // attack permission. Ordinary pursuit runs first on every replan.
        if hovering.is_some() && s.tick.checked_sub(*self.airborne.get_or_insert(s.tick))? > 20 * 8
        {
            return None;
        }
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
        candidates.sort_unstable();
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
