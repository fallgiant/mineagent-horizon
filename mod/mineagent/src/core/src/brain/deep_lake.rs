//! One bounded extension of an existing mine. Only try the deep aquifer
//! horizon if we already have the tool and water for conventional cooling.
use super::{BlockPos, BlockView, Json, Snapshot, return_path::ReturnPath};
use crate::{
    blocks::{BlockInfo, Fluid},
    inventory,
    path::{Move, MoveKind, PathContext, cost},
};

const BANK_Y: i32 = -54; // the player's feet, one above the deep lava surface
const FLIGHT: i32 = 4;
// Keep the entire flat part within a reverse trail leg (24), with room
// for a rising step. A horizontal dead end must retain a route up.
const FLAT_LEGS: u32 = 5;
const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

#[derive(Default)]
pub(super) struct Probe {
    pub(super) legs: u32,
    flat: u32,
    done: bool,
    end: Option<BlockPos>,
    columns: Vec<BlockPos>,
}

fn ready(s: &Snapshot, stage: &Json, flat: u32) -> bool {
    if stage.s("goal") != Some("credits")
        || stage.b("freshWorld") != Some(true)
        || ["allowBreak", "allowPlace", "surveyLakes", "explore"]
            .iter()
            .any(|k| stage.b(k) == Some(false))
        || !s.integrated
        || !s.in_world
        || s.dead
        || s.creative
        || !s.on_ground
        || s.screen_open
        || s.menu.is_some()
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.hurt_time > 0
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !(BANK_Y..=-8).contains(&s.feet().y)
        || s.health < 18.
        || s.food < 18
        || s.count("water_bucket") == 0
        || s.count("obsidian") >= 10
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 144.
        })
    {
        return false;
    }
    // Three cuts per descent, two per level step and a fresh reserve
    // for the actual obsidian and an obstructed return.
    let wear = 3 * (s.feet().y - BANK_Y) as u32 + 2 * FLIGHT as u32 * (FLAT_LEGS - flat) + 96;
    let pack = &s.inventory[..s.inventory.len().min(36)];
    let mut meals = 0;
    let mut pick = false;
    for it in pack.iter().flatten() {
        match it.short() {
            "diamond_pickaxe" | "netherite_pickaxe" => {
                pick |= it.durability_left().is_some_and(|n| n >= wear)
            }
            "cooked_beef" | "cooked_porkchop" | "cooked_chicken" | "cooked_mutton"
            | "cooked_cod" | "cooked_salmon" | "cooked_rabbit" | "bread" | "baked_potato"
            | "apple" | "golden_carrot" => meals += it.nutrition * it.count,
            _ => {}
        }
    }
    pick && meals >= 8 && (s.count("obsidian") > 0 || pack.iter().any(Option::is_none))
}

impl Probe {
    pub(super) fn leg(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        trail: &ReturnPath,
        heading: u32,
    ) -> Option<Vec<Move>> {
        if self.done {
            return None;
        }
        self.done = true; // failure or interrupted flight hands back to the conventional exit
        let start = s.feet();
        if self.legs >= 12 + FLAT_LEGS
            || self.flat >= FLAT_LEGS
            || self.end.is_some_and(|end| end != start)
            || w.min_y() > BANK_Y - 2
            || !ready(s, stage, self.flat)
        {
            return None;
        }
        // A resumed campaign may have no trail. Reuse the same verified
        // dry ascent as the exit fallback, never a guessed surface bearing.
        let exit = trail
            .route(s, w)
            .or_else(|| super::return_path::branch_ascent(s, w, &[]))?;
        if exit.last()?.to.y <= start.y {
            return None;
        }
        if self.columns.is_empty() {
            self.columns.push(start);
            self.columns.extend(exit.iter().map(|m| m.to));
        }
        let cost = |b: &BlockInfo| inventory::route_break_ticks(s, b);
        let mut ctx = PathContext::new(w, &cost);
        ctx.allow_place = false;
        ctx.allow_water = false;
        let descending = start.y > BANK_Y;
        let length = if descending {
            FLIGHT.min(start.y - BANK_Y)
        } else {
            FLIGHT
        };
        let mut best = Vec::new();
        for k in 0..4 {
            let (dx, dz) = AXES[(heading as usize + k) % 4];
            let mut moves = Vec::new();
            let mut from = start;
            for _ in 0..length {
                let to = from.offset(dx, if descending { -1 } else { 0 }, dz);
                if self.columns.iter().any(|p| p.x == to.x && p.z == to.z)
                    || !w.block(to.down()).is_some_and(|b| {
                        b.full()
                            && b.standable()
                            && !b.unsafe_floor
                            && !b.falls
                            && !b.climbable
                            && b.fluid == Fluid::None
                    })
                    || s.entities.iter().any(|e| {
                        e.alive
                            && (e.hostile || e.targeting_me || e.fuse_lit)
                            && e.pos.distance_sqr(to.center()) < 100.
                    })
                {
                    break;
                }
                let Some(breaks) = cuts(&ctx, w, to, descending) else {
                    break;
                };
                moves.push(Move {
                    from,
                    to,
                    breaks,
                    place: None,
                    sprint: false,
                    kind: if descending {
                        MoveKind::Descend
                    } else {
                        MoveKind::Traverse
                    },
                    cost: cost::WALK_ONE_BLOCK + if descending { cost::fall_ticks(1.) } else { 0. },
                });
                from = to;
            }
            if moves.len() > best.len() {
                best = moves;
            }
            if best.len() == length as usize {
                break;
            }
        }
        self.end = Some(best.last()?.to);
        self.columns.extend(best.iter().map(|m| m.to));
        self.legs += 1;
        if !descending {
            self.flat += 1;
        }
        self.done = false;
        Some(best)
    }
}

fn cuts(
    ctx: &PathContext<'_>,
    w: &dyn BlockView,
    to: BlockPos,
    descending: bool,
) -> Option<Vec<BlockPos>> {
    let mut breaks = Vec::new();
    for p in [to.up().up(), to.up(), to]
        .into_iter()
        .skip(usize::from(!descending))
    {
        let b = w.block(p)?;
        if b.fluid != Fluid::None
            || b.dangerous
            || b.climbable
            || b.falls
            || ctx.clear_cost(p) >= cost::INF
            || AXES.iter().any(|&(dx, dz)| {
                w.block(p.offset(dx, 0, dz))
                    .is_none_or(|n| n.fluid != Fluid::None || n.dangerous)
            })
        {
            return None;
        }
        if b.is_air() {
            continue;
        }
        if b.avoid_break
            || !matches!(
                b.id.as_str(),
                "stone" | "deepslate" | "tuff" | "granite" | "diorite" | "andesite"
            )
            || (w.block(p.up())?.is_air() && w.block(p.up().up())?.is_air())
        {
            return None;
        } // never remove an existing open gallery's support
        breaks.push(p);
    }
    Some(breaks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn mine() -> (Snapshot, GridWorld, ReturnPath, Json) {
        let f = BlockPos::new(0, -12, 0);
        let mut sim = Sim::new(GridWorld::flat(), f.bottom_center());
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "cooked_chicken", 1);
        sim.give(3, "cooked_mutton", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        let mut trail = ReturnPath::default();
        for n in (0..=6).rev() {
            let p = f.offset(-n, n, 0);
            for q in [p, p.up(), p.up().up()] {
                sim.world.set(q, "air");
            }
            s.pos = p.bottom_center();
            s.tick += 1;
            trail.observe(&s, &sim.world, true);
        }
        (
            s,
            sim.world,
            trail,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }

    #[test]
    fn deep_probe_finishes_at_the_bank_horizon_with_a_dry_way_out() {
        let (mut s, mut w, mut trail, stage) = mine();
        let mut probe = Probe::default();
        let mut visited = vec![s.feet()];
        let mut cuts = 0;
        while let Some(moves) = probe.leg(&s, &w, &stage, &trail, 2) {
            assert!(moves.len() <= 4 && probe.legs <= 17);
            for m in moves {
                assert_eq!(m.from, s.feet());
                assert!(!visited.contains(&m.to));
                assert!(m.to.y >= BANK_Y && m.to.y <= m.from.y);
                for p in m.breaks {
                    assert!(!visited.iter().any(|q| q.down() == p));
                    w.set(p, "air");
                    cuts += 1;
                    s.inventory[0].as_mut().unwrap().damage += 1;
                }
                s.pos = m.to.bottom_center();
                s.tick += 15;
                trail.observe(&s, &w, true);
                visited.push(m.to);
            }
            assert!(trail.route(&s, &w).is_some());
        }
        assert_eq!(s.feet().y, BANK_Y);
        assert_eq!(probe.flat, FLAT_LEGS);
        assert_eq!(cuts, 42 * 3 + 20 * 2);
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_none());
    }

    #[test]
    fn deep_probe_requires_supplies_authority_and_a_confirmed_exit() {
        let (s, w, trail, stage) = mine();
        let plan = |s: &Snapshot, stage: &Json| Probe::default().leg(s, &w, stage, &trail, 0);
        assert!(plan(&s, &stage).is_some());
        for key in [
            "allowBreak",
            "allowPlace",
            "freshWorld",
            "surveyLakes",
            "explore",
        ] {
            assert!(plan(&s, &stage.clone().with(key, false)).is_none());
        }
        assert!(
            Probe::default()
                .leg(&s, &w, &stage, &ReturnPath::default(), 0)
                .is_some()
        );
        let mut closed = w.clone();
        closed.set(s.feet().offset(-1, 1, 0), "stone");
        assert!(
            Probe::default()
                .leg(&s, &closed, &stage, &ReturnPath::default(), 0)
                .is_none()
        );
        let mut weak = s.clone();
        weak.inventory[0].as_mut().unwrap().damage = 1500;
        assert!(plan(&weak, &stage).is_none());
        for i in 0..=3 {
            let mut short = s.clone();
            short.inventory[i] = None;
            assert!(plan(&short, &stage).is_none());
        }
        let mut threatened = s.clone();
        threatened.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: s.pos,
            ..Default::default()
        });
        assert!(plan(&threatened, &stage).is_none());
        let mut probe = Probe::default();
        assert!(probe.leg(&s, &w, &stage, &trail, 0).is_some());
        assert!(
            probe.leg(&s, &w, &stage, &trail, 0).is_none(),
            "interrupted flight"
        );
    }

    #[test]
    fn deep_probe_keeps_support_and_rejects_floods_falls_and_gallery_floors() {
        for danger in ["water", "lava", "gravel", "air", "diamond_ore"] {
            let (s, mut w, trail, stage) = mine();
            for (dx, dz) in [(1, 0), (0, 1), (0, -1)] {
                let to = s.feet().offset(dx, -1, dz);
                match danger {
                    "water" | "lava" => w.set(to.offset(dx, 0, dz), danger),
                    "gravel" => w.set(to.up().up().up(), danger),
                    "air" => {
                        w.set(to.up(), "air");
                        w.set(to.up().up(), "air");
                    }
                    _ => w.set(to, danger),
                }
            }
            assert!(trail.route(&s, &w).is_some());
            assert!(
                Probe::default().leg(&s, &w, &stage, &trail, 0).is_none(),
                "{danger}"
            );
        }
    }

    #[test]
    fn campaign_pins_the_probe_and_returns_on_interruption() {
        let (s, w, trail, stage) = mine();
        let mut b = super::super::Brain::new("qa", "session".into());
        b.call("agent.campaign_start", &stage, &s, &w);
        let mut c = b.campaign.take().unwrap();
        c.trail = trail;
        c.last = Json::obj();
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["obsidian", "lava"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("deep_lake_probe"));
        assert!(
            b.nav.segment_complete && b.nav.settings.allow_break && !b.nav.settings.allow_place
        );
        assert!(!b.nav.settings.allow_sprint && !b.nav.settings.allow_water);
        b.nav.stop();
        b.nav_task = None;
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
        assert!(!b.nav.settings.allow_break);
    }
}
