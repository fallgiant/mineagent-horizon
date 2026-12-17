//! Clear only a small, visible group from an already occupied portal rim.
//! No spawner break, pursuit, placement or movement across the aperture.
use super::*;

#[derive(Default)]
pub(super) struct Watch {
    window: Option<(u64, u64)>,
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
            || !rim(s, w)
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
        let mut nearest = None;
        let mut distance = 5.5 * 5.5;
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
            if group > 2 || !s.automatic_threat(e) || !d.is_finite() || e.fuse_lit {
                return None;
            }
            if d < distance
                && (s.pos.y - e.pos.y).abs() <= 2.
                && line_of_sight(w, s.eye(), e.aabb().center())
            {
                distance = d;
                nearest = Some(e.id);
            }
        }
        let id = nearest?;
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
