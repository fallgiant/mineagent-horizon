//! Last-resort rising step in a natural sulfur cave. Keep these two
//! lithologies out of general-purpose tunnelling and vertical shaft cuts.
use super::{BlockPos, BlockView, Snapshot, return_path};
use crate::{
    blocks::{BlockInfo, Fluid},
    inventory,
    path::{Move, MoveKind, PathContext},
};

fn stable(b: &BlockInfo) -> bool {
    b.full()
        && b.standable()
        && b.fluid == Fluid::None
        && !b.falls
        && !b.avoid_break
        && matches!(
            b.id.as_str(),
            "sulfur"
                | "cinnabar"
                | "stone"
                | "deepslate"
                | "tuff"
                | "andesite"
                | "diorite"
                | "granite"
        )
}

fn equipped(s: &Snapshot, b: &BlockInfo) -> bool {
    stable(b)
        && b.breakable()
        && inventory::best_tool_for(s, b)
            .and_then(|slot| s.item(slot))
            .is_some_and(|i| {
                i.short().ends_with("_pickaxe") && i.durability_left().is_some_and(|left| left > 6)
            })
}

fn ready(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && !s.on_fire
        && !s.in_lava
        && !s.in_water
        && s.health >= 12.
        && s.food > 10
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && s.pos.is_finite()
        && !s.screen_open
        && s.menu.is_none()
        && s.vehicle.is_none()
        && !s.gliding
        && s.dimension.trim_start_matches("minecraft:") == "overworld"
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 100.
        })
}

// Recheck every exposed face, including the ceilings above the player
// and the landing. A partially mined step must never gain extra cuts.
pub(super) fn retain(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    let cells = [m.from.up().up(), m.to, m.to.up()];
    ready(s)
        && m.kind == MoveKind::Ascend
        && m.place.is_none()
        && m.from.y < 48
        && m.to.y == m.from.y + 1
        && m.from.dist_sqr(m.to) == 2
        && m.breaks.iter().all(|q| cells.contains(q))
        && [m.from.down(), m.to.down()]
            .into_iter()
            .all(|p| w.block(p).is_some_and(|b| stable(&b)))
        && !return_path::exposed(s, w, m.to)
        && cells.into_iter().all(|q| {
            w.block(q)
                .is_some_and(|b| b.is_air() || m.breaks.contains(&q) && equipped(s, &b))
                && [
                    q.up(),
                    q.down(),
                    q.offset(1, 0, 0),
                    q.offset(-1, 0, 0),
                    q.offset(0, 0, 1),
                    q.offset(0, 0, -1),
                ]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.is_air() || stable(&b)))
        })
}

pub(super) fn step(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>) -> Option<Move> {
    let start = s.feet();
    if start.y >= 48 || !s.on_ground || !ready(s) || !return_path::safe(s, w, start) {
        return None;
    }
    let cost = |b: &BlockInfo| {
        equipped(s, b)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    let mut moves = Vec::new();
    ctx.neighbours(start, &mut moves);
    moves
        .into_iter()
        .filter(|m| {
            m.kind == MoveKind::Ascend
                && m.breaks.iter().any(|&p| {
                    w.block(p)
                        .is_some_and(|b| matches!(b.id.as_str(), "sulfur" | "cinnabar"))
                })
                && retain(s, w, m)
        })
        .min_by_key(|m| (m.breaks.len(), exit.map_or(0, |p| p.dist_sqr(m.to))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    // O21, translated 5 x 5 x 5 window centred at the last landing.
    // The only supported next tread is the south one in this orientation.
    fn pocket(dx: i32, dz: i32, mineral: &str) -> (Snapshot, GridWorld, BlockPos) {
        let f = BlockPos::new(0, -12, 0);
        let mut sim = Sim::new(GridWorld::flat(), f.bottom_center());
        sim.give(0, "diamond_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        for (y, rows) in [
            ["..ddd", "dd..d", ".dd.d", "sddd.", "ssdd."],
            [".dddd", "dd..d", ".....", "ssss.", "ssss."],
            ["dddds", "dd.d.", ".....", "ssss.", "ssssd"],
            ["dddss", "ddsss", "sssss", "sssss", "sssss"],
            ["ddsss", "ddsss", "dssss", "sssss", "sssss"],
        ]
        .into_iter()
        .enumerate()
        {
            for (z, row) in rows.into_iter().enumerate() {
                for (x, b) in row.bytes().enumerate() {
                    let (x, z) = (x as i32 - 2, z as i32 - 2);
                    sim.world.set(
                        f.offset(x * dz + z * dx, y as i32 - 1, z * dz - x * dx),
                        match b {
                            b'd' => "deepslate",
                            b's' => mineral,
                            _ => "air",
                        },
                    );
                }
            }
        }
        (s, sim.world, f.offset(dx, 1, dz))
    }

    #[test]
    fn rising_cut_preserves_both_supports_and_rechecks_after_each_break() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for mineral in ["sulfur", "cinnabar"] {
                let (s, mut w, to) = pocket(dx, dz, mineral);
                assert!(super::super::upwards_step(&s, &w, 0, None).is_none());
                let m = step(&s, &w, None).unwrap();
                assert_eq!(m.to, to);
                assert_eq!(m.breaks, [s.feet().up().up(), to, to.up()]);
                for &p in &m.breaks {
                    w.set(p, "air");
                    assert!(retain(&s, &w, &m));
                }
                assert!(
                    w.block(to.down()).unwrap().full() && w.block(s.feet().down()).unwrap().full()
                );
            }
        }
    }

    #[test]
    fn spent_lake_campaign_uses_exactly_one_authorized_ascent() {
        use super::super::{Brain, Json};
        let (s, w, to) = pocket(0, 1, "sulfur");
        for allow in [true, false] {
            let mut brain = Brain::new("qa", "session".into());
            let stage = Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("allowBreak", allow);
            let reply = brain.call("agent.campaign_start", &stage, &s, &w);
            if !allow && reply.b("active") != Some(true) {
                continue;
            }
            let mut c = brain.campaign.take().unwrap();
            c.last = Json::obj();
            c.stationary_surveys = 4;
            c.last_survey = Some(s.feet());
            c.stair_exit = Some((s.dimension.clone(), s.feet().offset(0, 76, 0)));
            let hint = Json::obj()
                .with("kind", "scout")
                .with("lookFor", vec!["obsidian", "lava"])
                .with("nearbyMatches", 0);
            brain.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.b("mineralExit") == Some(true), allow, "{}", c.last);
            if allow {
                assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
                assert_eq!(brain.nav.moves.len(), 1);
                assert_eq!(brain.nav.moves[0].to, to);
                assert!(
                    brain.nav.settings.allow_break
                        && !brain.nav.settings.allow_place
                        && !brain.nav.settings.allow_water
                );
            }
        }
    }

    #[test]
    fn changed_faces_liquid_and_unstable_ceilings_stop_a_pinned_step() {
        let (mut s, w, to) = pocket(0, 1, "sulfur");
        let m = step(&s, &w, None).unwrap();
        for id in [
            "lava",
            "water",
            "gravel",
            "potent_sulfur",
            "magma_block",
            "chest",
            "diamond_ore",
        ] {
            for p in [to.up().up(), to.offset(1, 0, 0), to, to.down()] {
                let mut altered = w.clone();
                altered.set(p, id);
                assert!(!retain(&s, &altered, &m), "{p:?} {id}");
                assert!(step(&s, &altered, None).is_none(), "{p:?} {id}");
            }
        }
        s.inventory[0] = None;
        assert!(step(&s, &w, None).is_none());
    }
}
