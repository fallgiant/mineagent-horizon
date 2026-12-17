//! A short last-night refuge for an injured runner unable to heal or make
//! a bed. This never counts as sleeping. Only autonomous solo credits runs
//! which opted into shelter and both terrain permissions can enter here.
use super::super::vertical;
use super::*;
use crate::{
    geom::look_angles,
    inventory,
    path::{
        Goal,
        executor::{NavSettings, Navigator},
    },
    snapshot::Crosshair,
};

const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const CAP: &str = "cobblestone";

#[derive(Default)]
pub(super) struct Cover {
    used: bool,
    trip: Option<Trip>,
}

struct Trip {
    surface: BlockPos,
    since: u64,
    phase: Phase,
}

enum Phase {
    Lower,
    Confirm(Receipt, u64),
    Inside,
    Open(u64),
    Climb(Box<Navigator>, u64),
}

fn authorized(s: &Snapshot, stage: &Json) -> bool {
    s.integrated
        && solo(s)
        && stage.s("goal") == Some("credits")
        && stage.b("freshWorld") == Some(true)
        && ["autoShelter", "allowPlace", "allowBreak"]
            .iter()
            .all(|k| stage.b(k) != Some(false))
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && !s.in_water
        && !s.eye_in_water
        && !s.dead
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.sleeping_head.is_none()
        && s.health >= 8.
        && s.block_reach.is_finite()
        && s.block_reach >= 3.
        && s.damage_taken == 0.
        && s.hurt_time == 0
}

fn exit_clear(s: &Snapshot, surface: BlockPos) -> bool {
    !s.entities.iter().any(|e| {
        e.alive
            && (!e.pos.is_finite()
                || e.short_kind() != "item" && e.pos.distance_sqr(surface.bottom_center()) < 4.
                || (e.hostile
                    || e.fuse_lit
                    || e.targeting_me
                    || matches!(
                        e.short_kind(),
                        "arrow" | "spectral_arrow" | "trident" | "small_fireball" | "fireball"
                    ))
                    && e.pos.distance_sqr(surface.bottom_center()) < 18. * 18.)
    })
}

impl Cover {
    pub(super) fn opportunity(&self, s: &Snapshot, stage: &Json) -> bool {
        !self.used
            && authorized(s, stage)
            && ready(s)
            && s.feet().y >= 60
            && (10.0..=12.0).contains(&s.health)
            && (11..=17).contains(&s.food)
            && matches!(s.day_time, Some(19500..=22600))
            && s.can_sleep_now == Some(true)
            && portable(s) == 0
            && stock(s, CAP) >= 5
            && stock(s, "white_wool") + stock(s, "string") / 4 < 3
            && s.inventory.iter().take(36).flatten().any(|i| {
                i.short().ends_with("_pickaxe") && i.durability_left().is_some_and(|d| d >= 8)
            })
            && !s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0
                    && (i.nutrition > 0
                        || inventory::food_value(i.short()).is_some()
                        || i.short().ends_with("_wool") && stock(s, i.short()) >= 3
                        || matches!(
                            i.short(),
                            "wheat" | "hay_block" | "ender_pearl" | "ender_eye" | "blaze_rod"
                        ))
            })
            && !crate::fieldcraft::can_make_stew(s)
            && exit_clear(s, s.feet())
            && !s.entities.iter().any(|e| {
                e.alive
                    && matches!(
                        e.short_kind(),
                        "sheep"
                            | "cow"
                            | "chicken"
                            | "pig"
                            | "rabbit"
                            | "mooshroom"
                            | "cod"
                            | "salmon"
                            | "item"
                    )
                    && e.pos.distance_sqr(s.pos) < 12. * 12.
            })
    }

    pub(super) fn tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        status: &mut Option<&'static str>,
    ) -> Option<Controls> {
        if self.trip.is_none() {
            if !self.opportunity(s, stage)
                || !shell(w, s.feet())
                || !dig_column(w, s.feet(), 0)
                || !vertical::can_cut(s, w, s.feet().down())
                || interact::nearest_block(s, w, "crafting_table", 4).is_some()
                || interact::nearest_block(s, w, "furnace", 4).is_some()
                || (-4..=4).any(|x| {
                    (-4..=4).any(|z| {
                        (-2..=2).any(|y| {
                            w.block(s.feet().offset(x, y, z))
                                .is_some_and(|b| b.id.ends_with("_bed"))
                        })
                    })
                })
            {
                return None;
            }
            self.used = true;
            self.trip = Some(Trip {
                surface: s.feet(),
                since: s.tick,
                phase: Phase::Lower,
            });
        }
        let mut trip = self.trip.take()?;
        if let Some((action, phase)) = trip.advance(s, w, stage) {
            *status = Some(phase);
            self.trip = Some(trip);
            return Some(action);
        }
        *status = Some(
            if matches!(trip.phase, Phase::Climb(..)) && s.feet() == trip.surface && s.on_ground {
                "cover_returned"
            } else {
                "cover_aborted"
            },
        );
        None
    }
}

fn air(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.is_air() && b.fluid == Fluid::None)
}

fn solid(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.standable()
            && b.full()
            && !b.falls
            && !b.dangerous
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && matches!(
                b.id.as_str(),
                "grass_block"
                    | "dirt"
                    | "coarse_dirt"
                    | "stone"
                    | "andesite"
                    | "diorite"
                    | "granite"
                    | "tuff"
            )
    })
}

// A complete dry shaft with no falling walls or exposed cave. Include the
// jump arc and a two-block walk-off so the climb cannot finish in a pocket.
fn shell(w: &dyn BlockView, p: BlockPos) -> bool {
    solid(w, p.offset(0, -4, 0))
        && (0..=2).all(|y| air(w, p.offset(0, y, 0)))
        && DIRS.iter().all(|&(x, z)| {
            (1..=3).all(|d| solid(w, p.offset(x, -d, z)))
                && (0..=2).all(|y| {
                    w.block(p.offset(x, y, z)).is_some_and(|b| {
                        !b.dangerous && !b.falls && !b.unsafe_floor && b.fluid == Fluid::None
                    })
                })
        })
        && DIRS.iter().any(|&(x, z)| {
            (1..=2).all(|n| {
                let q = p.offset(n * x, 0, n * z);
                solid(w, q.down()) && air(w, q) && air(w, q.up())
            })
        })
}

fn dig_column(w: &dyn BlockView, p: BlockPos, depth: i32) -> bool {
    (1..=3).all(|d| {
        let q = p.offset(0, -d, 0);
        if d <= depth {
            air(w, q)
        } else {
            solid(w, q)
                && w.block(q).is_some_and(|b| {
                    b.breakable() && matches!(b.id.as_str(), "grass_block" | "dirt" | "coarse_dirt")
                })
        }
    })
}

fn still() -> Controls {
    Controls {
        active: true,
        ..Controls::idle()
    }
}

impl Trip {
    fn advance(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<(Controls, &'static str)> {
        let top = self.surface;
        let cap = top.down();
        let floor = top.offset(0, -3, 0);
        let age = s.tick.checked_sub(self.since)?;
        let depth = top.y - s.feet().y;
        if !authorized(s, stage)
            || !(0..=3).contains(&depth)
            || s.feet().x != top.x
            || s.feet().z != top.z
            || !shell(w, top)
            || age > 5700
        {
            return None;
        }
        let landed = s.on_ground && (s.pos.y - s.feet().y as f64).abs() < 0.02;
        match &mut self.phase {
            Phase::Lower => {
                if age > 160 || !exit_clear(s, top) || stock(s, CAP) < 5 {
                    return None;
                }
                if !landed || air(w, s.feet().down()) {
                    return Some((still(), "cover_landing"));
                }
                if !dig_column(w, top, depth) {
                    return None;
                }
                let center = s.feet().bottom_center();
                if s.pos.sub(center).horizontal_length() > 0.15 {
                    // walk_to stops within 0.4 blocks. A one-wide shaft needs
                    // finer alignment before we can safely remove our floor.
                    let c = Controls {
                        yaw: Some(crate::geom::yaw_of(center.sub(s.pos).horizontal())),
                        pitch: Some(20.),
                        sneak: true,
                        forward: 1.,
                        ..still()
                    };
                    return Some((c, "cover_centering"));
                }
                if s.vel.horizontal_length() > 0.035 {
                    return Some((still(), "cover_centering"));
                }
                if depth < 3 {
                    let target = s.feet().down();
                    if !vertical::can_cut(s, w, target) {
                        return None;
                    }
                    return Some((interact::break_block(s, w, target), "cover_digging"));
                }
                if let Some(c) = interact::hold_item(s, CAP).ok()? {
                    return Some((c, "cover_selecting"));
                }
                // Aim at the west face of the eastern wall above our head.
                let wall = cap.offset(1, 0, 0);
                let (yaw, pitch) = look_angles(
                    s.eye(),
                    cap.center().add(crate::geom::Vec3::new(0.501, 0., 0.)),
                );
                let click =
                    matches!(s.crosshair,Some(Crosshair::Block{pos,face:[-1,0,0]}) if pos==wall);
                if click {
                    self.phase = Phase::Confirm(Receipt::begin(s, cap, CAP), s.tick);
                }
                Some((
                    Controls {
                        yaw: Some(yaw),
                        pitch: Some(pitch),
                        use_click: click,
                        ..still()
                    },
                    "cover_sealing",
                ))
            }
            Phase::Confirm(receipt, start) => {
                if !landed || s.feet() != floor || s.tick.saturating_sub(*start) > 20 {
                    return None;
                }
                receipt.observe(s);
                if receipt.confirmed(s) && w.block(cap)?.id == CAP {
                    self.phase = Phase::Inside;
                }
                Some((still(), "cover_confirming"))
            }
            Phase::Inside => {
                if s.feet() != floor
                    || !landed
                    || !air(w, floor)
                    || !air(w, floor.up())
                    || w.block(cap)?.id != CAP
                {
                    return None;
                }
                let dawn = matches!(s.day_time, Some(200..12000)) && s.can_sleep_now == Some(false);
                if (dawn || age >= 4900) && exit_clear(s, top) && stock(s, CAP) >= 3 {
                    self.phase = Phase::Open(s.tick);
                }
                Some((still(), "cover_waiting"))
            }
            Phase::Open(start) => {
                if !landed
                    || s.feet() != floor
                    || s.tick.saturating_sub(*start) > 100
                    || !exit_clear(s, top)
                {
                    return None;
                }
                if w.block(cap)?.id == CAP {
                    return Some((interact::break_block(s, w, cap), "cover_opening"));
                }
                if !dig_column(w, top, 3) {
                    return None;
                }
                let moves = vertical::up(s, w, Some(top))?;
                if moves.len() != 3
                    || moves.last()?.to != top
                    || moves.iter().any(|m| !m.breaks.is_empty())
                {
                    return None;
                }
                let mut nav = Box::new(Navigator::default());
                nav.start(
                    Goal::Block(top),
                    NavSettings {
                        allow_break: false,
                        allow_place: true,
                        allow_water: false,
                        allow_parkour: false,
                        max_fall: 1,
                        ..Default::default()
                    },
                );
                nav.moves = moves;
                nav.segment_complete = true;
                self.phase = Phase::Climb(nav, s.tick);
                Some((still(), "cover_climbing"))
            }
            Phase::Climb(nav, start) => {
                if s.tick.saturating_sub(*start) > 160
                    || !nav.active()
                    || !exit_clear(s, top)
                    || (landed && s.feet() == top)
                {
                    return None;
                }
                let c = nav.tick(s, w);
                // Never apply commands from a replacement path.
                if nav.replans != 0 || c.attack_hold || c.attack_click {
                    return None;
                }
                Some((c, "cover_climbing"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };
    fn fixture() -> (Sim, Json) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.health = 10.2;
        sim.food = 16;
        sim.give(0, "stone_pickaxe", 1);
        sim.give(1, "cobblestone", 87);
        sim.give(2, "white_wool", 2);
        sim.give(3, "birch_planks", 2);
        for d in 1..=3 {
            sim.world.set(
                BlockPos::new(0, 64 - d, 0),
                if d == 1 { "grass_block" } else { "dirt" },
            );
        }
        (
            sim,
            Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("autoShelter", true)
                .with("allowBreak", true)
                .with("allowPlace", true),
        )
    }
    fn snapshot(sim: &Sim) -> Snapshot {
        let mut s = sim.snapshot();
        s.integrated = true;
        s.block_reach = 4.5;
        s.day_time = Some(20300);
        s.can_sleep_now = Some(true);
        s
    }

    #[test]
    fn fine_centering_reaches_a_settled_stance_before_breaking_the_floor() {
        for (dx, dz) in [(0.17, -0.03), (-0.17, 0.03), (0.03, 0.35), (0., -0.16)] {
            let (mut sim, stage) = fixture();
            let center = sim.pos;
            sim.pos = center.add(Vec3::new(dx, 0., dz));
            let mut cover = Cover::default();
            let mut status = None;
            let mut attacked = false;
            for _ in 0..20 {
                let s = snapshot(&sim);
                let c = cover.tick(&s, &sim.world, &stage, &mut status).unwrap();
                let offset = s.pos.sub(center).horizontal_length();
                if offset > 0.15 {
                    assert!(c.sneak && c.forward > 0. && !c.attack_hold && !c.use_click);
                }
                if c.attack_hold {
                    assert!(offset <= 0.15 && s.vel.horizontal_length() <= 0.035);
                    attacked = true;
                    break;
                }
                sim.apply(&c);
            }
            assert!(attacked);
            assert_eq!(status, Some("cover_digging"), "offset {dx}, {dz}");
            assert_eq!(sim.pos.block(), center.block());
        }
    }

    #[test]
    fn cover_rejects_unstable_columns_and_rechecks_the_remaining_floor() {
        let (sim, stage) = fixture();
        let s = snapshot(&sim);
        for (x, y, id) in [
            (0, -4, "air"),
            (0, -3, "lava"),
            (0, -2, "iron_ore"),
            (0, -1, "chest"),
            (1, -1, "sand"),
            (1, -2, "water"),
            (-1, -3, "air"),
            (1, 1, "gravel"),
            (0, 2, "stone"),
        ] {
            let mut w = sim.world.clone();
            w.set(s.feet().offset(x, y, 0), id);
            let mut cover = Cover::default();
            assert!(
                cover.tick(&s, &w, &stage, &mut None).is_none(),
                "{id} at {x} {y}"
            );
            assert!(!cover.used);
        }
        let mut cover = Cover::default();
        assert!(cover.tick(&s, &sim.world, &stage, &mut None).is_some());
        let mut changed = sim.world.clone();
        changed.set(s.feet().offset(0, -3, 0), "water");
        assert!(cover.tick(&s, &changed, &stage, &mut None).is_none());
        assert!(cover.tick(&s, &sim.world, &stage, &mut None).is_none());
    }

    #[test]
    fn no_cover_before_a_meal_bed_or_live_contact() {
        let (sim, stage) = fixture();
        let s = snapshot(&sim);
        let cover = Cover::default();
        assert!(cover.opportunity(&s, &stage));
        for key in ["freshWorld", "autoShelter", "allowBreak", "allowPlace"] {
            assert!(!cover.opportunity(&s, &stage.clone().with(key, false)));
        }
        for (id, n) in [
            ("bread", 1),
            ("chicken", 1),
            ("red_bed", 1),
            ("white_wool", 1),
            ("string", 4),
            ("wheat", 3),
        ] {
            let mut t = s.clone();
            t.inventory[5] = Some(Item::new(id, n));
            assert!(!cover.opportunity(&t, &stage), "{id}");
        }
        for kind in ["creeper", "zombie", "skeleton", "cow", "item", "player"] {
            let mut t = s.clone();
            t.entities.push(EntityInfo {
                alive: true,
                kind: kind.into(),
                pos: s.pos.add(Vec3::new(4., 0., 0.)),
                hostile: matches!(kind, "creeper" | "zombie" | "skeleton"),
                ..Default::default()
            });
            assert!(!cover.opportunity(&t, &stage), "{kind}");
        }
        for fault in [
            "healthy",
            "healing",
            "day",
            "no_pick",
            "no_return",
            "remote",
        ] {
            let mut t = s.clone();
            match fault {
                "healthy" => t.health = 20.,
                "healing" => t.food = 18,
                "day" => t.can_sleep_now = Some(false),
                "no_pick" => t.inventory[0] = None,
                "no_return" => t.inventory[1] = Some(Item::new(CAP, 3)),
                _ => t.integrated = false,
            }
            assert!(!cover.opportunity(&t, &stage), "{fault}");
        }
    }

    #[test]
    fn confirmed_roof_waits_for_dawn_before_pinned_return() {
        let (mut sim, stage) = fixture();
        let mut beds = BedSupply::default();
        let cap = sim.pos.block().down();
        let mut sealed = 0;
        assert!(beds.pause(&snapshot(&sim), &stage));
        for _ in 0..400 {
            let mut s = snapshot(&sim);
            if sim.world.block(cap).unwrap().id == CAP && sim.placed == 1 {
                s.block_updates.push((cap, "minecraft:cobblestone".into()));
            }
            if sealed >= 12 {
                s.day_time = Some(300);
                s.can_sleep_now = Some(false);
            }
            let Some(Step::Input(c)) = beds.tick(&s, &sim.world, &stage, true) else {
                break;
            };
            if beds.status == Some("cover_waiting") {
                assert!(!c.use_click && !c.attack_hold && !c.moving());
                assert_eq!(sim.world.block(cap).unwrap().id, CAP);
                sealed += 1;
            }
            sim.apply(&c);
        }
        assert_eq!(
            beds.status,
            Some("cover_returned"),
            "{:?} mined={} placed={}",
            sim.pos,
            sim.broken,
            sim.placed
        );
        assert!(sealed >= 12);
        assert_eq!((sim.broken, sim.placed), (4, 4));
        assert_eq!(sim.pos.block(), cap.up());
    }

    #[test]
    fn unacknowledged_cap_never_authorizes_a_break() {
        let (mut sim, stage) = fixture();
        let top = sim.pos.block();
        let receipt = Receipt::begin(&snapshot(&sim), top.down(), CAP);
        let mut trip = Trip {
            surface: top,
            since: 0,
            phase: Phase::Confirm(receipt, 0),
        };
        sim.pos = top.offset(0, -3, 0).bottom_center();
        sim.world.set(top.down(), CAP);
        sim.world.set(top.offset(0, -2, 0), "air");
        sim.world.set(top.offset(0, -3, 0), "air");
        sim.give(1, CAP, 86);
        for tick in 1..=20 {
            sim.tick = tick;
            let c = trip.advance(&snapshot(&sim), &sim.world, &stage).unwrap().0;
            assert!(!c.attack_hold && !c.use_click);
        }
        sim.tick = 21;
        assert!(trip.advance(&snapshot(&sim), &sim.world, &stage).is_none());
    }
}
