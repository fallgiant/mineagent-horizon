//! Clear only a small, visible group from a dry approach or occupied portal rim.
//! No spawner break, pursuit, placement or movement across the aperture.
use super::*;

#[derive(Default)]
pub(super) struct Watch {
    window: Option<(u64, u64)>,
    focus: Option<i32>,
    overloaded_until: u64,
}

fn rim(s: &Snapshot, w: &dyn BlockView) -> bool {
    if !s.on_ground || !s.pos.is_finite() || s.vel.horizontal_length() > 0.18 {
        return false;
    }
    // The camera can be over the aperture while one heel is on the
    // frame. Verify real contact, including the 13/16 unfilled shape.
    let y = (s.pos.y - 0.01).floor() as i32;
    let height = s.pos.y - y as f64;
    if (height - 1.).abs() > 0.02 && (height - 0.8125).abs() > 0.02 {
        return false;
    }
    let mut contact = false;
    for x in (s.pos.x - 0.299).floor() as i32..=(s.pos.x + 0.299).floor() as i32 {
        for z in (s.pos.z - 0.299).floor() as i32..=(s.pos.z + 0.299).floor() as i32 {
            let p = BlockPos::new(x, y, z);
            let Some(floor) = w.block(p) else {
                return false;
            };
            if floor.dangerous
                || floor.fluid != crate::blocks::Fluid::None
                || ![p.up(), p.up().up()].into_iter().all(|q| {
                    w.block(q).is_some_and(|b| {
                        b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None
                    })
                })
            {
                return false;
            }
            contact |= floor.id == "end_portal_frame";
        }
    }
    contact
}

// The first pair can reach the player before any portal survey. Verify
// the actual floor and one block of knockback room in every direction,
// without using a known frame, a campaign marker or a planned route.
fn approach(s: &Snapshot, w: &dyn BlockView) -> bool {
    if !s.on_ground || !s.pos.is_finite() || s.vel.horizontal_length() > 0.18 {
        return false;
    }
    let f = s.feet();
    if (s.pos.y - f.y as f64).abs() > 0.02 {
        return false;
    }
    let brick = |id: &str| {
        matches!(
            id.strip_prefix("infested_").unwrap_or(id),
            "stone_bricks" | "cracked_stone_bricks" | "mossy_stone_bricks"
        )
    };
    let mut masonry = 0;
    for x in -1..=1 {
        for z in -1..=1 {
            let p = f.offset(x, 0, z);
            let Some(floor) = w.block(p.down()) else {
                return false;
            };
            if !floor.full()
                || !floor.standable()
                || floor.falls
                || floor.fluid != crate::blocks::Fluid::None
                || ![p, p.up()].into_iter().all(|q| {
                    w.block(q).is_some_and(|b| {
                        !b.dangerous
                            && b.fluid == crate::blocks::Fluid::None
                            && !matches!(b.id.as_str(), "end_portal" | "nether_portal")
                            && (b.passable() || (p != f && b.full() && !b.falls))
                    })
                })
            {
                return false;
            }
            if brick(&floor.id) {
                masonry += 1;
            } else if p == f {
                return false;
            }
        }
    }
    masonry >= 4
}

// Match the pinned client's sweep_damage box and three-block player
// radius. This ranks targets only; the normal charged, grounded sword
// swing still needs an unobstructed ray inside the actual melee reach.
fn sweep_neighbors(s: &Snapshot, target: &EntityInfo) -> Option<usize> {
    let box_ = target.aabb();
    let pad = Vec3::new(1., 0.25, 1.);
    let area = crate::geom::Aabb::new(box_.min.sub(pad), box_.max.add(pad));
    let mut count = 0;
    for other in &s.entities {
        if other.id == target.id
            || !other.alive
            || other.health.is_some_and(|hp| hp <= 0.)
            || other.pos.distance_sqr(s.pos) >= 9.
            || !area.intersects(&other.aabb())
            || matches!(other.short_kind(), "item" | "experience_orb")
        {
            continue;
        }
        if other.short_kind() != "silverfish" || !s.automatic_threat(other) {
            return None;
        }
        count += 1;
    }
    Some(count)
}

fn swarm_ready(s: &Snapshot, w: &dyn BlockView) -> bool {
    inventory::armor_total(s) >= 15
        && s.food >= 15
        && (36..=39).all(|slot| {
            s.item(slot).is_some_and(|item| {
                inventory::armor_slot(&item.id) == Some(slot)
                    && item.durability_left().is_none_or(|d| d > 4)
            })
        })
        && best_weapon_for(s, |id| {
            id.ends_with("_sword") && inventory::attack_damage(id) >= 6.
        })
        .and_then(|i| s.item(i))
        .is_some_and(|item| item.durability_left().is_none_or(|d| d >= 10))
        && approach(s, w)
}

impl Watch {
    pub(super) fn guard(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<i32> {
        if !s.integrated
            || s.health < 16.
            || s.food < 12
            || s.eye_in_water
            || !s
                .players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            || !s.entities.iter().any(|e| {
                e.short_kind() == "silverfish"
                    && s.automatic_threat(e)
                    && e.pos.distance_sqr(s.pos) < 5.5 * 5.5
            })
            || !(rim(s, w) || approach(s, w))
            || incoming_arrow(s, w).is_some()
            || best_weapon_for(s, |id| {
                (id.ends_with("_sword") || id.ends_with("_axe"))
                    && inventory::attack_damage(id) >= 6.
            })
            .is_none()
        {
            return None;
        }
        let mut group = 0;
        let mut options = Vec::with_capacity(4);
        for e in &s.entities {
            if e.is_player || e.short_kind() == "player" {
                return None;
            }
            if !e.alive || e.health.is_some_and(|h| h <= 0.) {
                continue;
            }
            let d = e.pos.distance_sqr(s.pos);
            if e.short_kind() != "silverfish" {
                if (e.fuse_lit || e.targeting_me || s.automatic_threat(e))
                    && d < if archer(e) { 256. } else { 81. }
                    || d < 9. && (e.custom_named || e.tamed)
                {
                    return None;
                }
                continue;
            }
            if d >= 64. {
                continue;
            }
            group += 1;
            if group > 4 {
                // A fifth threat drifting around the boundary must not
                // switch between a chase and a stand every other tick.
                self.overloaded_until = s.tick.saturating_add(40);
                self.focus = None;
                return None;
            }
            if !s.automatic_threat(e) || !d.is_finite() || e.fuse_lit {
                return None;
            }
            if d < 5.5 * 5.5
                && (s.pos.y - e.pos.y).abs() <= 2.
                && line_of_sight(w, s.eye(), e.aabb().center())
            {
                options.push((e, d));
            }
        }
        if s.tick < self.overloaded_until || group > 2 && !swarm_ready(s, w) {
            return None;
        }
        let reach = if s.entity_reach > 0. {
            s.entity_reach
        } else {
            3.
        };
        let focus = self
            .window
            .filter(|&(_, last)| s.tick.checked_sub(last).is_some_and(|dt| dt <= 10))
            .and(self.focus);
        let (_, _, _, _, _, id) = options
            .into_iter()
            .filter_map(|(e, d)| {
                let others = sweep_neighbors(s, e)?;
                let contact = e.aabb().distance_sqr(s.eye()) <= reach * reach
                    && clear_entity_ray(s, e.id, e.aabb().center());
                // Finish a wounded attacker, then hold a reachable focus.
                // Select a clustered primary when acquiring a fresh target.
                Some((
                    !contact,
                    !(contact && e.health.is_some_and(|hp| hp <= 5.5)),
                    !(contact && focus == Some(e.id)),
                    std::cmp::Reverse(if contact { others } else { 0 }),
                    (d * 100.) as u32,
                    e.id,
                ))
            })
            .min()?;
        self.focus = Some(id);
        // Swapping nearest targets does not restart a stalled exchange.
        // Require a quiet interval before engaging another wave.
        let now = s.tick;
        let first = self
            .window
            .filter(|&(_, last)| now.checked_sub(last).is_some_and(|age| age <= 40))
            .map_or(now, |(first, _)| first);
        self.window = Some((first, now));
        (now - first < 120).then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    struct Solo;
    impl Trust for Solo {
        fn trusted_player(&self, _: &str) -> bool {
            false
        }
    }

    fn pair() -> (Combat, Snapshot, GridWorld) {
        let mut w = GridWorld::flat();
        // Heel on an unfilled frame, centre over the aperture.
        w.set(
            BlockPos::new(0, 64, 0),
            "end_portal_frame[eye=false,facing=south]",
        );
        w.set(BlockPos::new(0, 63, 1), "lava");
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64.8125, 1.1)).snapshot();
        s.integrated = true;
        s.attack_strength = 1.;
        for (slot, item) in [
            (0, "ender_eye"),
            (4, "iron_sword"),
            (36, "iron_boots"),
            (37, "iron_leggings"),
            (38, "iron_chestplate"),
            (39, "iron_helmet"),
            (40, "shield"),
        ] {
            s.inventory[slot] = Some(Item::new(item, 1));
        }
        for (id, distance) in [(17, 3.9), (18, 4.31)] {
            s.entities.push(EntityInfo {
                id,
                kind: "minecraft:silverfish".into(),
                health: Some(8.),
                alive: true,
                hostile: true,
                pos: s.pos.add(Vec3::new(distance, 0., 0.)),
                width: 0.4,
                height: 0.3,
                ..Default::default()
            });
        }
        (Combat::default(), s, w)
    }

    #[test]
    fn defend_the_unfilled_rim_without_spending_an_eye_or_chasing() {
        let (mut c, mut s, w) = pair();
        assert!(c.prepare_defense(&s, &w, 9.));
        let swap = c.tick(&s, &w, &Solo).unwrap();
        assert_eq!(swap.select, Some(4));
        assert!(
            swap.sneak
                && !swap.moving()
                && !swap.jump
                && !swap.use_hold
                && !swap.use_click
                && !swap.attack_click
        );
        s.selected = 4;
        for index in 0..2 {
            s.entities[index].pos = s.pos.add(Vec3::new(1.7, 0., 0.));
            let mut struck = false;
            for _ in 0..20 {
                s.tick += 1;
                s.millis += 50;
                assert!(c.prepare_defense(&s, &w, 9.));
                let ctrl = c.tick(&s, &w, &Solo).unwrap();
                assert_eq!(c.target_id, Some(s.entities[index].id));
                assert!(
                    ctrl.sneak
                        && !ctrl.moving()
                        && !ctrl.jump
                        && !ctrl.sprint
                        && !ctrl.attack_hold
                        && !ctrl.use_click
                );
                if ctrl.attack_click {
                    struck = true;
                    break;
                }
            }
            assert!(struck);
            s.entities[index].alive = false;
        }
        assert!(!c.prepare_defense(&s, &w, 9.));
    }

    fn aisle() -> (Combat, Snapshot, GridWorld) {
        let (c, mut s, _) = pair();
        let mut w = GridWorld::flat();
        w.ground = -22;
        s.pos = Vec3::new(-3.5, -22., 5.5);
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        for x in -1..=1 {
            for z in -1..=1 {
                let block = if z == 0 {
                    "stone_bricks"
                } else {
                    "mossy_stone_bricks"
                };
                w.set(s.feet().offset(x, -1, z), block);
            }
        }
        s.entities[0].pos = s.pos.add(Vec3::new(0., 0., 1.27));
        s.entities[1].pos = s.pos.add(Vec3::new(-2.59, 0., 0.));
        (c, s, w)
    }

    #[test]
    fn equipped_pair_at_handoff_is_intercepted_before_any_frame_or_plan() {
        let (_, mut s, w) = aisle();
        let mut b = crate::brain::Brain::new("qa", "entry".into());
        let stage = Json::obj()
            .with("goal", "dragon")
            .with("freshWorld", true)
            .with("allowBreak", true)
            .with("allowPlace", true)
            .with("sightLimitedStronghold", true);
        let result = b.call("agent.campaign_start", &stage, &s, &w);
        assert_eq!(result.b("active"), Some(true), "{result}");
        s.tick += 1;
        s.millis += 50;
        let swap = b.tick(&s, &w);
        assert_eq!(swap.select, Some(4));
        assert!(swap.sneak && !swap.moving() && !swap.jump && !swap.use_click && !swap.use_hold);
        s.selected = 4;
        let mut struck = false;
        for _ in 0..20 {
            s.tick += 1;
            s.millis += 50;
            let input = b.tick(&s, &w);
            assert!(input.sneak && !input.moving() && !input.jump && !input.use_click);
            if input.attack_click {
                struck = true;
                break;
            }
        }
        assert!(struck);
    }

    #[test]
    fn crowded_handoff_stays_on_dry_floor_and_prefers_a_sweep() {
        let (mut c, mut s, w) = aisle();
        s.entities.push(EntityInfo {
            id: 19,
            ..s.entities[0].clone()
        });
        for (e, z) in s.entities.iter_mut().zip([3.49, 4.8, 5.2]) {
            e.pos = s.pos.add(Vec3::new(0., 0., z));
        }
        assert!(c.prepare_defense(&s, &w, 9.));
        let swap = c.tick(&s, &w, &Solo).unwrap();
        assert_eq!(swap.select, Some(4));
        assert!(swap.sneak && !swap.moving() && !swap.use_hold);
        s.selected = 4;
        // The fresh cluster is farther than the isolated attacker.
        // Neither can be reached through another mob.
        s.entities[0].pos = s.pos.add(Vec3::new(0., 0., -1.2));
        s.entities[0].alive = false;
        s.entities[1].pos = s.pos.add(Vec3::new(0., 0., 1.55));
        s.entities[2].pos = s.pos.add(Vec3::new(0.85, 0., 1.55));
        s.entities.push(EntityInfo {
            id: 20,
            alive: true,
            ..s.entities[0].clone()
        });
        let mut struck = false;
        for _ in 0..20 {
            s.tick += 1;
            s.millis += 50;
            assert!(c.prepare_defense(&s, &w, 9.));
            let input = c.tick(&s, &w, &Solo).unwrap();
            assert_eq!(c.target_id, Some(18));
            assert!(!input.moving() && !input.jump && !input.sprint && input.sneak);
            if input.attack_click {
                struck = true;
                break;
            }
        }
        assert!(struck);
        // A shifting nearest and a reordered observation don't take the
        // focus away while the charged strike is still possible.
        s.entities[2].pos = s.pos.add(Vec3::new(0.85, 0., 1.1));
        s.entities.swap(1, 2);
        s.tick += 1;
        assert!(c.prepare_defense(&s, &w, 9.));
        assert_eq!(c.survival.walker_this_tick(&s), Some(18));
        s.entities[1].health = Some(2.);
        s.tick += 1;
        assert!(c.prepare_defense(&s, &w, 9.));
        assert_eq!(c.survival.walker_this_tick(&s), Some(19));
    }

    #[test]
    fn overload_needs_a_quiet_interval_and_swarm_requires_a_strong_sword() {
        for case in ["four", "five", "axe", "worn", "food", "friendly"] {
            let (mut c, mut s, w) = aisle();
            for id in [19, 20] {
                s.entities.push(EntityInfo {
                    id,
                    pos: s.pos.add(Vec3::new(0., 0., 4.)),
                    ..s.entities[0].clone()
                });
            }
            match case {
                "five" => s.entities.push(EntityInfo {
                    id: 21,
                    ..s.entities[3].clone()
                }),
                "axe" => s.inventory[4] = Some(Item::new("diamond_axe", 1)),
                "worn" => {
                    let sword = s.inventory[4].as_mut().unwrap();
                    sword.max_damage = 250;
                    sword.damage = 246;
                }
                "food" => s.food = 13,
                "friendly" => s.entities.push(EntityInfo {
                    id: 21,
                    kind: "minecraft:cow".into(),
                    hostile: false,
                    pos: s.pos.add(Vec3::new(0., 0., 0.5)),
                    height: 1.4,
                    width: 0.9,
                    alive: true,
                    ..Default::default()
                }),
                _ => {}
            }
            if case == "friendly" {
                assert!(sweep_neighbors(&s, &s.entities[0]).is_none());
                continue;
            }
            assert_eq!(c.prepare_defense(&s, &w, 9.), case == "four", "{case}");
            if case == "five" {
                s.tick += 39;
                assert!(!c.prepare_defense(&s, &w, 9.));
                s.entities.pop();
                s.tick += 1;
                assert!(!c.prepare_defense(&s, &w, 9.));
                s.tick += 40;
                assert!(c.prepare_defense(&s, &w, 9.));
            }
        }
    }

    #[test]
    fn weak_kit_or_unsafe_approach_keeps_normal_escape_priority() {
        for case in [
            "floor", "wet", "edge", "burn", "airborne", "moving", "crowd", "armor", "named",
            "other",
        ] {
            let (mut c, mut s, mut w) = aisle();
            let p = s.feet();
            match case {
                "floor" => w.set(p.down(), "stone"),
                "wet" => w.set(p.offset(-1, 0, 1), "water"),
                "edge" => w.set(p.offset(0, -1, -1), "air"),
                "burn" => w.set(p.offset(1, -1, 0), "lava"),
                "airborne" => s.on_ground = false,
                "moving" => s.vel.x = 0.3,
                "crowd" => {
                    for id in 19..=21 {
                        s.entities.push(EntityInfo {
                            id,
                            ..s.entities[0].clone()
                        })
                    }
                }
                "armor" => s.inventory[38] = None,
                "named" => s.entities[0].custom_named = true,
                _ => s.entities[1].kind = "minecraft:creeper".into(),
            }
            assert!(!c.prepare_defense(&s, &w, 9.), "{case}");
        }
    }

    #[test]
    fn refuse_mixed_threats_stalls_cover_and_missing_footing() {
        for case in [
            "mixed", "third", "cover", "missing", "weak", "lava", "offhand", "stall", "wet",
        ] {
            let (mut c, mut s, mut w) = pair();
            match case {
                "mixed" => s.entities[1].kind = "minecraft:creeper".into(),
                "third" => s.entities.push(EntityInfo {
                    id: 19,
                    ..s.entities[1].clone()
                }),
                "cover" => {
                    for y in 64..=67 {
                        w.set(BlockPos::new(1, y, 1), "stone");
                    }
                }
                "missing" => w.set(BlockPos::new(0, 64, 0), "air"),
                "weak" => s.health = 9.,
                "lava" => w.set(BlockPos::new(0, 64, 1), "lava"),
                "offhand" => s.inventory[40] = None,
                "wet" => s.in_water = true,
                _ => {
                    assert!(c.prepare_defense(&s, &w, 9.));
                    for t in [30, 60, 90] {
                        s.tick = t;
                        s.entities.swap(0, 1);
                        assert!(c.prepare_defense(&s, &w, 9.));
                    }
                    s.tick = 120;
                }
            }
            assert!(!c.prepare_defense(&s, &w, 9.), "{case}");
        }
    }
}
