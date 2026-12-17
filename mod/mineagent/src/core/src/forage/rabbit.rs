//! A hungry solo runner on an empty, frozen coast can be too weak for
//! ordinary hunting. Recheck the entire feeding ground between short walks.
//! No combat movement, cliff steps, water entry or guesses about drops.
use super::*;

fn quiet(s: &Snapshot, at: Vec3) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.health > 0.
        && s.health <= 6.
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && s.pos.is_finite()
        && at.is_finite()
        && s.vel.is_finite()
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && !s.eye_in_water
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.fall_distance == 0.
        && s.air >= 270
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && !s.using_item
        && !s.screen_open
        && s.menu.is_none()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && same_id(id, &s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile
                        || e.fuse_lit
                        || e.targeting_me
                        || s.attacker == Some(e.id)
                        || matches!(
                            e.short_kind(),
                            "polar_bear"
                                | "wolf"
                                | "arrow"
                                | "spectral_arrow"
                                | "trident"
                                | "small_fireball"
                                | "fireball"
                        ))
                    && (!e.pos.is_finite()
                        || e.pos.distance_sqr(at).min(e.pos.distance_sqr(s.pos)) < 20. * 20.)
        })
}

fn pad(w: &dyn BlockView, p: BlockPos) -> bool {
    // A bare shelf or a single snow dusting. Never infer thickness from
    // passability alone, or stand on powder snow or melting frosted ice.
    w.block(p.down()).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.falls
            && !b.unsafe_floor
            && !b.dangerous
            && b.fluid == Fluid::None
            && !b.id.ends_with("_leaves")
            && !matches!(b.id.as_str(), "frosted_ice" | "honey_block" | "slime_block")
    }) && w.block(p).is_some_and(|b| {
        b.is_air()
            || b.id == "snow"
                && matches!(
                    w.state_string(p).as_deref(),
                    Some("snow[layers=1]" | "minecraft:snow[layers=1]")
                )
    }) && w.block(p.up()).is_some_and(|b| b.is_air())
}

fn shelf(s: &Snapshot, w: &dyn BlockView, at: Vec3) -> bool {
    if !quiet(s, at)
        || s.feet().y != at.block().y
        || (s.pos.y - s.feet().y as f64).abs() > 0.05
        || s.pos.distance_sqr(at) > 18. * 18.
    {
        return false;
    }
    let d = at.sub(s.pos);
    // Do not leave existing overhead cover on a distant pursuit.
    if d.length() > 2.8 && !w.block(s.feet().up().up()).is_some_and(|b| b.is_air()) {
        return false;
    }
    let n = (d.length() * 3.).ceil().max(1.) as i32;
    let mut prev = None;
    for i in 0..=n {
        let p = s.pos.add(d.scale(i as f64 / n as f64)).block();
        if prev == Some(p) {
            continue;
        }
        prev = Some(p);
        if ![(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| pad(w, p.offset(x, 0, z)))
        {
            return false;
        }
    }
    true
}

pub(super) fn candidate<'a>(
    s: &'a Snapshot,
    w: &dyn BlockView,
    target: Option<i32>,
) -> Option<(&'a EntityInfo, &'static str)> {
    if s.food >= 18
        || !s.integrated
        || !s.entities.iter().any(|e| {
            e.short_kind() == "rabbit" && e.alive && e.pos.distance_sqr(s.pos) <= 18. * 18.
        })
    {
        return None;
    }
    hunt_candidates(s, w, 0.0..=18., false)
        .into_iter()
        .filter(|(e, _, _)| {
            e.short_kind() == "rabbit"
                && target.is_none_or(|id| id == e.id)
                && e.width <= 0.6
                && e.height <= 0.8
                && !e.fuse_lit
                && e.health.is_some_and(|hp| hp > 0. && hp <= 3.)
        })
        .take(3)
        .find(|(e, _, _)| line_of_sight(w, s.eye(), e.eye()) && shelf(s, w, e.pos))
        .map(|(e, _, drop)| (e, drop))
}

pub(super) fn leg(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<Action> {
    // candidate() already checked the visible runout. Validate the actual
    // route prefix as well, including sideways clearance on diagonals.
    let mut ctx = dry_context(w);
    ctx.max_fall = 0;
    ctx.allow_sprint = false;
    let plan = crate::path::plan(
        &ctx,
        s.feet(),
        &crate::path::Goal::Block(e.pos.block()),
        128,
    );
    if !plan.complete || plan.moves.len() > 20 {
        return None;
    }
    let mut dest = None;
    for m in plan.moves.iter().take(8) {
        if !matches!(
            m.kind,
            crate::path::MoveKind::Traverse | crate::path::MoveKind::Diagonal
        ) || !m.breaks.is_empty()
            || m.place.is_some()
            || m.to.y != s.feet().y
            || ![(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .all(|(x, z)| pad(w, m.to.offset(x, 0, z)))
        {
            return None;
        }
        dest = Some(m.to);
        if m.to.bottom_center().distance(e.pos) <= 2.2 {
            break;
        }
    }
    let p = dest?;
    if p.bottom_center().distance(e.pos) >= s.pos.distance(e.pos) {
        return None;
    }
    let (tool, args) = walk(p, 0.);
    Some((tool, args.with("maxFall", 0).with("rabbitShelf", true)))
}

pub(super) fn pickup(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    e.pos.distance_sqr(s.pos) <= 7. * 7.
        && line_of_sight(w, s.eye(), e.pos)
        && shelf(s, w, e.pos.block().bottom_center())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn setup() -> (Forage, Snapshot, GridWorld) {
        let mut w = GridWorld::flat();
        for x in -2..=20 {
            for z in -3..=3 {
                w.set(BlockPos::new(x, 63, z), "ice");
                w.set(BlockPos::new(x, 62, z), "water");
            }
        }
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.health = 2.;
        s.food = 9;
        s.entities.push(EntityInfo {
            id: 7,
            uuid: "7".into(),
            kind: "minecraft:rabbit".into(),
            alive: true,
            width: 0.4,
            height: 0.5,
            health: Some(3.),
            pos: Vec3::new(14.76, 64., 0.5),
            ..Default::default()
        });
        (
            Forage {
                allow_kitchen: true,
                ..Default::default()
            },
            s,
            w,
        )
    }

    #[test]
    fn two_hp_survivor_on_frozen_ocean_rechecks_after_each_short_walk() {
        let (mut f, mut s, w) = setup();
        for _ in 0..2 {
            let (tool, a) = f.next(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(a.b("rabbitShelf"), Some(true));
            assert_eq!(a.i("maxFall"), Some(0));
            for key in [
                "allowSprint",
                "allowBreak",
                "allowPlace",
                "allowWater",
                "allowParkour",
            ] {
                assert_eq!(a.b(key), Some(false));
            }
            let dest = a.i("x").unwrap() as f64 + 0.5;
            assert!((dest - s.pos.x) > 0. && dest - s.pos.x <= 8.);
            s.pos.x = dest;
            s.tick += 40;
        }
        let (tool, a) = f.next(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(a.s("uuid"), Some("7"));
        assert_eq!(a.i("seconds"), Some(2));
        assert!(a.s("requestId").unwrap().starts_with(EMERGENCY_MEAL));
        assert!(emergency_in_reach(&s, &w, &s.entities[0]));
        assert!(f.next(&s, &w).is_none());
        let mut bear = s.entities[0].clone();
        bear.id = 8;
        bear.uuid = "8".into();
        bear.kind = "polar_bear".into();
        bear.pos.x += 10.;
        s.entities.push(bear);
        assert!(!emergency_in_reach(&s, &w, &s.entities[0]));
        s.entities.clear();
        s.entities.push(EntityInfo {
            id: 45,
            uuid: "45".into(),
            kind: "item".into(),
            name: Some("Raw Rabbit".into()),
            alive: true,
            pos: Vec3::new(14.6, 64., 0.5),
            ..Default::default()
        });
        assert_eq!(f.next(&s, &w).unwrap().0, "baritone.goto");
        s.inventory[0] = Some(Item::new("rabbit", 1));
        assert_eq!(f.next(&s, &w).unwrap().0, "player.eat");
    }

    #[test]
    fn weak_walker_will_not_leave_shelter_or_chase_across_uncertain_ground() {
        for fault in [
            "bear",
            "arrow",
            "lava",
            "hole",
            "unsupported",
            "ice",
            "roof",
            "baby",
            "pet",
            "named",
            "player",
            "damage",
            "disabled",
            "remote",
            "out_of_range",
            "slope",
            "lost_hp",
            "fed",
        ] {
            let (mut f, mut s, mut w) = setup();
            match fault {
                "bear" | "arrow" | "player" => s.entities.push(EntityInfo {
                    id: 8,
                    uuid: "8".into(),
                    kind: if fault == "bear" { "polar_bear" } else { fault }.into(),
                    alive: true,
                    pos: Vec3::new(7.5, 64., 4.5),
                    ..Default::default()
                }),
                "lava" => w.set(s.feet().offset(4, 0, 1), "lava"),
                "hole" => w.set(s.feet().offset(3, -1, 0), "water"),
                "unsupported" => w.set(s.feet().offset(5, -1, 1), "sand"),
                "ice" => w.set(s.feet().offset(4, -1, 0), "frosted_ice"),
                "roof" => w.set(s.feet().offset(0, 2, 0), "stone"),
                "baby" => s.entities[0].width = 0.2,
                "pet" => s.entities[0].tamed = true,
                "named" => s.entities[0].custom_named = true,
                "damage" => s.damage_taken = 1.,
                "disabled" => f.allow_kitchen = false,
                "remote" => s.integrated = false,
                "out_of_range" => s.entities[0].pos.x = 19.,
                "slope" => s.entities[0].pos.y += 1.,
                "lost_hp" => s.entities[0].health = None,
                _ => s.food = 18,
            }
            assert!(f.next(&s, &w).is_none(), "{fault}");
        }
    }
}
