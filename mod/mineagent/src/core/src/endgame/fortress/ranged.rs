//! A stationary, finite bow engagement with a verified route to the drop.
use super::*;
use crate::snapshot::EntityInfo;
pub(crate) const HUNT_BOW: &str = "fortress-bow-";

pub(crate) fn kit(s: &Snapshot) -> Option<(usize, u8)> {
    let bow = (0..36).find(|&i| {
        s.item(i).is_some_and(|v| {
            v.short() == "bow" && v.count > 0 && v.durability_left().is_none_or(|d| d > 2)
        })
    })?;
    let melee = |i: &crate::snapshot::Item| {
        i.count > 0
            && i.durability_left().is_none_or(|d| d > 1)
            && (i.short().ends_with("_sword")
                || matches!(
                    i.short(),
                    "stone_axe" | "copper_axe" | "iron_axe" | "diamond_axe" | "netherite_axe"
                ))
    };
    if !s.inventory.iter().take(36).flatten().any(melee) {
        return None;
    }
    let guard = (0..9u8)
        .find(|&i| s.item(i as usize).is_some_and(melee))
        .or_else(|| {
            (0..9u8).find(|&i| {
                s.item(i as usize)
                    .is_none_or(|it| it.short().ends_with("_pickaxe"))
            })
        })?;
    if s.count("arrow") == 0
        || s.count("tipped_arrow") > 0
        || s.count("spectral_arrow") > 0
        || s.offhand_cooldown
        || !s.offhand().is_some_and(|it| {
            it.short() == "shield" && it.count > 0 && it.durability_left().is_none_or(|d| d > 8)
        })
    {
        return None;
    }
    Some((bow, guard))
}

fn landing(w: &dyn BlockView, at: Vec3) -> Option<BlockPos> {
    for depth in 0..=5 {
        let p = at.block().offset(0, -depth, 0);
        if !dry(w, p) {
            if !w.block(p).is_some_and(|b| b.is_air()) {
                return None;
            }
            continue;
        }
        return (protected_deck(w, p)
            && w.block(p.down())
                .is_some_and(|b| b.full() && !b.falls && !b.unsafe_floor))
        .then_some(p);
    }
    None
}

pub(crate) fn route(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo, full: bool) -> bool {
    if s.dimension.trim_start_matches("minecraft:") != "the_nether"
        || !s.in_world
        || !s.integrated
        || s.dead
        || s.creative
        || s.screen_open
        || s.menu.is_some()
        || s.inventory_pending
        || s.on_fire
        || s.in_water
        || s.in_lava
        || !s.pos.is_finite()
        || !s.on_ground
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.gliding
        || s.health < 18.
        || s.food < 16
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || e.short_kind() != "blaze"
        || !s.automatic_threat(e)
        || e.uuid.is_empty()
        || e.health == Some(0.)
        || !(0.5..=0.8).contains(&e.width)
        || !(1.6..=2.).contains(&e.height)
        || !e.pos.is_finite()
        || !e.vel.is_finite()
        || e.vel.horizontal_length() > 0.20
        || e.vel.y.abs() > 0.4
        || !(8.0..=21.).contains(&s.pos.distance(e.pos))
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !s.player_uuid.eq_ignore_ascii_case(id))
        || s.entities.iter().any(|o| {
            o.id != e.id
                && o.alive
                && (o.is_player
                    || o.short_kind() == "player"
                    || o.tamed
                    || o.custom_named
                    || o.fuse_lit
                    || o.targeting_me && o.short_kind() != "small_fireball"
                    || (o.hostile && o.short_kind() != "small_fireball"
                        || matches!(o.short_kind(), "piglin" | "zombified_piglin" | "enderman"))
                        && (o.pos.distance_sqr(s.pos) < 24. * 24.
                            || o.pos.distance_sqr(e.pos) < 24. * 24.))
        })
        || !dry(w, s.feet())
        || !protected_deck(w, s.feet())
        || ![(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| dry(w, s.feet().offset(x, 0, z)))
        || !sight(w, s.eye(), e.eye(), None)
    {
        return false;
    }
    let prediction = e
        .pos
        .add(e.vel.horizontal().scale(s.eye().distance(e.pos) / 3.));
    let Some(target) = landing(w, prediction) else {
        return false;
    };
    let dir = prediction.sub(s.pos).horizontal().normalize();
    if landing(w, e.pos).is_none()
        || ![1., 2.].into_iter().all(|d| {
            landing(w, prediction.add(dir.scale(d))).is_some_and(|p| p.y.abs_diff(target.y) <= 1)
        })
    {
        return false;
    }
    !full
        || checked_leg(s, w, target, false, |route| {
            route.moves.len() <= 18
                && route.moves.iter().all(|m| {
                    protected_deck(w, m.to)
                        && m.from.y.abs_diff(m.to.y) <= 1
                        && !near_piglin(s, m.to, false)
                })
        })
        .is_some()
}

impl Endgame {
    pub(in crate::endgame) fn bow_hunt(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.tick < self.next_blaze_bow || s.using_item && !s.blocking || kit(s).is_none() {
            return None;
        }
        let e = s
            .entities
            .iter()
            .filter(|e| e.alive && e.short_kind() == "blaze")
            .min_by(|a, b| {
                a.pos
                    .distance_sqr(s.pos)
                    .total_cmp(&b.pos.distance_sqr(s.pos))
            })?;
        if e.pos.distance_sqr(s.pos) < 64.
            || self
                .cooldown
                .as_ref()
                .is_some_and(|(uuid, t)| uuid == &e.uuid && s.tick < *t)
            || s.entities.iter().any(|o| {
                o.alive && matches!(o.short_kind(), "small_fireball" | "arrow" | "fireball")
            })
            || !s.inventory.iter().take(36).any(|it| {
                it.as_ref()
                    .is_none_or(|i| i.short() == "blaze_rod" && i.count < 64)
            })
        {
            return None;
        }
        self.next_blaze_bow = s.tick.saturating_add(20);
        if !route(s, w, e, true) || crate::combat::blaze_aim(s, e, w).is_none() {
            return None;
        }
        let (tool, args) = fight(s, "blaze", Some(&e.uuid), None)?;
        let step = (
            tool,
            args.with("seconds", 9)
                .with("allowAerial", false)
                .with("requestId", format!("{HUNT_BOW}{}-{}", e.id, s.millis)),
        );
        self.record_hunt(s, "blaze", &step)?;
        self.arm_blaze(s, w, &step);
        self.next_blaze_bow = s.tick.saturating_add(200);
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Brain;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Item, OFFHAND};

    fn field() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.tick = 100;
        sim.give(0, "stone_axe", 1);
        sim.give(1, "bow", 1);
        sim.give(2, "arrow", 12);
        sim.give(OFFHAND, "shield", 1);
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.integrated = true;
        s.entities.push(EntityInfo {
            id: 41,
            uuid: "41".into(),
            kind: "minecraft:blaze".into(),
            width: 0.6,
            height: 1.8,
            alive: true,
            hostile: true,
            pos: Vec3::new(0.5, 66., 15.5),
            health: Some(20.),
            ..Default::default()
        });
        (s, sim.world)
    }
    fn advance(s: &mut Snapshot) {
        s.tick += 1;
        s.millis += 50;
    }

    fn dispatch(s: &Snapshot, w: &GridWorld) -> (Brain, Endgame) {
        let mut policy = Endgame::default();
        let (tool, args) = policy
            .next(s, w, &Json::obj().with("kind", "fortress"))
            .unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
        let mut b = Brain::new("trial", "archery".into());
        let result = b.call(&tool, &args, s, w);
        assert!(result.s("error").is_none(), "{result:?}");
        (b, policy)
    }
    fn drawing() -> (Brain, Endgame, Snapshot, GridWorld) {
        let (mut s, w) = field();
        let (mut b, policy) = dispatch(&s, &w);
        let equip = b.tick(&s, &w);
        assert_eq!(equip.select, Some(1));
        s.selected = 1;
        advance(&mut s);
        let aim = b.tick(&s, &w);
        assert!(!aim.use_hold);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        advance(&mut s);
        assert!(b.tick(&s, &w).use_hold);
        s.using_item = true;
        (b, policy, s, w)
    }

    #[test]
    fn walking_survey_can_intercept_a_new_blaze_beyond_melee_range() {
        let (s, w) = field();
        let mut policy = Endgame::default();
        let (tool, args) = policy.intercept_blaze(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.s("uuid"), Some("41"));
        assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
        assert!(policy.intercept_blaze(&s, &w).is_none());
    }

    #[test]
    fn fortress_dispatch_observes_arrow_consumption_then_routes_to_actual_drop() {
        let (mut b, mut policy, mut s, w) = drawing();
        for i in 1..=22 {
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.use_hold, i < 22);
            assert!(c.select.is_none() && !c.jump && c.forward == 0. && c.strafe == 0.);
        }
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
        s.using_item = false;
        s.inventory[2].as_mut().unwrap().count -= 1;
        for _ in 0..2 {
            advance(&mut s);
            b.tick(&s, &w);
            assert_eq!(b.combat.status_json().i("rangedReleases"), Some(1));
        }
        s.entities[0].alive = false;
        s.entities[0].health = Some(0.);
        policy.observe(&s, &w);
        s.entities.push(EntityInfo {
            id: 89,
            kind: "minecraft:item".into(),
            alive: true,
            pos: Vec3::new(0.5, 64., 15.5),
            ..Default::default()
        });
        let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("z"), Some(15));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
    }

    #[test]
    fn unverified_release_never_counts_or_starts_another_draw() {
        let (mut b, _, mut s, w) = drawing();
        for i in 1..=31 {
            advance(&mut s);
            let c = b.tick(&s, &w);
            if i >= 22 {
                assert!(!c.use_hold);
                s.using_item = false;
            }
        }
        assert!(b.combat.order.is_none());
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
    }

    #[test]
    fn blocked_drop_or_changed_identity_cancels_draw_by_switching_stacks() {
        for case in 0..4 {
            let (mut b, _, mut s, mut w) = drawing();
            match case {
                0 => s.entities[0].id = 49,
                1 => w.set(BlockPos::new(0, 63, 15), "lava"),
                2 => s.entities.push(EntityInfo {
                    id: 42,
                    alive: true,
                    tamed: true,
                    pos: Vec3::new(0.5, 65., 6.5),
                    ..Default::default()
                }),
                _ => {
                    b.combat.stop(true, "interrupted");
                    s.entities.clear();
                }
            }
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.select, Some(0), "case {case}");
            assert!(!c.use_hold && !c.attack_click);
            assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
        }
    }

    #[test]
    fn projectile_interrupts_draw_and_raises_offhand_behind_axe() {
        let (mut b, _, mut s, w) = drawing();
        s.entities.push(EntityInfo {
            id: 99,
            kind: "minecraft:small_fireball".into(),
            alive: true,
            pos: Vec3::new(0.5, 65., 5.5),
            vel: Vec3::new(0., 0., -0.5),
            ..Default::default()
        });
        advance(&mut s);
        let c = b.tick(&s, &w);
        assert_eq!(c.select, Some(0));
        assert!(!c.use_hold);
        advance(&mut s);
        s.entities.pop();
        s.selected = 0;
        s.using_item = false;
        let c = b.tick(&s, &w);
        assert!(c.use_hold && c.select.is_none() && c.pitch == Some(-75.));
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
    }

    #[test]
    fn no_volley_over_trench_or_with_uncertain_equipment_or_collateral() {
        for case in 0..9 {
            let (mut s, mut w) = field();
            match case {
                0 => {
                    for x in -25..=25 {
                        w.set(BlockPos::new(x, 63, 8), "lava");
                    }
                }
                1 => s.inventory[2] = None,
                2 => s.inventory[OFFHAND] = None,
                3 => s.entities[0].custom_named = true,
                4 => s.entities[0].pos.y = 71.,
                5 => s.inventory[0] = Some(Item::new("wooden_axe", 1)),
                6 => s.inventory[3] = Some(Item::new("tipped_arrow", 1)),
                7 => s.food = 14,
                _ => s.integrated = false,
            }
            assert!(Endgame::default().bow_hunt(&s, &w).is_none(), "case {case}");
        }
    }

    #[test]
    fn bow_staged_from_pack_does_not_replace_guard() {
        let (mut s, w) = field();
        s.inventory.swap(1, 10);
        let (mut b, mut policy) = dispatch(&s, &w);
        let c = b.tick(&s, &w);
        assert!(c.select.is_some_and(|i| i != 0) && c.inventory.len() == 1 && !c.use_hold);
        advance(&mut s);
        assert!(policy.bow_hunt(&s, &w).is_none());
    }
}
