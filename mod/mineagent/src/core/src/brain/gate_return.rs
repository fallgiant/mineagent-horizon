//! A local ignition receipt can outlive a food trip or evasion. Outside
//! normal frame range use only its bearing, never remote terrain or edits.
use super::{BlockPos, BlockView, Json, Snapshot, buried, return_path};
use crate::path::{
    Move,
    MoveKind::{Ascend, Descend, Traverse},
};

#[derive(Default)]
pub(super) struct GateReturn {
    pending: Option<(BlockPos, u64)>,
    seen: Option<(BlockPos, u64)>,
    prior: Option<f64>,
    legs: u8,
}

fn eligible(s: &Snapshot, stage: &Json) -> bool {
    stage.s("goal") == Some("credits")
        && stage.b("freshWorld") == Some(true)
        && stage.b("explore") != Some(false)
        && s.in_world
        && s.integrated
        && !s.creative
        && !s.dead
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

fn lit(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    [p.up(), p.up().up()]
        .into_iter()
        .all(|q| w.block(q).is_some_and(|b| b.id == "nether_portal"))
        && crate::portal::find_frame(s, w, &[], Some(&Json::from(p.arr())))
            .is_some_and(|(_, gate)| gate.is_some())
}

impl GateReturn {
    pub(super) fn ignition(&mut self, s: &Snapshot, floor: BlockPos) {
        self.pending = Some((floor, s.tick));
    }

    pub(super) fn poll(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) {
        let Some((floor, tick)) = self.pending else {
            return;
        };
        if s.tick.saturating_sub(tick) > 20 || !eligible(s, stage) {
            self.pending = None;
        } else if self.observe(s, w, stage, floor.up()) {
            self.pending = None;
        }
    }

    pub(super) fn observe(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        aperture: BlockPos,
    ) -> bool {
        if !eligible(s, stage)
            || aperture.dist_sqr(s.feet()) > 64
            || !w.block(aperture).is_some_and(|b| b.id == "nether_portal")
            || !crate::combat::line_of_sight(w, s.eye(), aperture.center())
        {
            return false;
        }
        let Some(p) = (1..=3)
            .map(|dy| aperture.offset(0, -dy, 0))
            .find(|&p| lit(s, w, p))
        else {
            return false;
        };
        if self.seen.is_none_or(|(q, _)| p.dist_sqr(q) > 1) {
            self.prior = None;
            self.legs = 0;
        }
        self.seen = Some((p, s.tick));
        true
    }

    fn target(&self, s: &Snapshot, stage: &Json) -> Option<BlockPos> {
        let (p, tick) = self.seen?;
        (s.tick.checked_sub(tick)? <= 3600 && eligible(s, stage)).then_some(p)
    }

    pub(super) fn hint(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json, args: &mut Json) {
        let Some(p) = self.target(s, stage) else {
            return;
        };
        if p.dist_sqr(s.feet()) <= 64 * 64 {
            if lit(s, w, p) {
                args.set("portalFoot", p.arr());
            } else if w.block(p.up()).is_some_and(|b| b.id != "nether_portal") {
                self.seen = None;
            }
        }
    }

    pub(super) fn route(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        span: f64,
    ) -> Option<Vec<Move>> {
        let p = self.target(s, stage)?;
        let start = s.feet();
        let distance = |q: BlockPos| (q.dist_sqr(p) as f64).sqrt();
        let d = distance(start);
        if d <= 64.
            || d > 192.
            || self.legs >= 12
            || start.y < 48
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.using_item
            || s.screen_open
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.health < 14.
            || s.food < 14
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
            })
            || buried(w, start)
            || !return_path::surface_safe(s, w, start)
        {
            return None;
        }
        // Two handoffs at the same distance, including interrupted legs,
        // are enough. No status polling can replenish this travel budget.
        if self.prior.is_some_and(|last| d > last - 2.) {
            self.legs = 12;
            return None;
        }
        self.prior = Some(d);
        self.legs += 1;
        let mut from = start;
        let mut moves = vec![];
        for _ in 0..(span as usize).min(18) {
            let mut options = [(1, 0), (-1, 0), (0, 1), (0, -1)];
            options.sort_by_key(|&(x, z)| from.offset(x, 0, z).dist_sqr(p));
            let Some(m) = options
                .into_iter()
                .filter_map(|(x, z)| {
                    let flat = from.offset(x, 0, z);
                    if flat.dist_sqr(p) >= from.dist_sqr(p) {
                        return None;
                    }
                    [
                        (0, Traverse, Traverse),
                        (1, Ascend, Descend),
                        (-1, Descend, Ascend),
                    ]
                    .into_iter()
                    .find_map(|(dy, k, r)| {
                        let to = flat.offset(0, dy, 0);
                        if to.dist_sqr(start) as f64 > span * span {
                            return None;
                        }
                        let m = return_path::surface_step(s, w, from, to, k)?;
                        return_path::surface_step(s, w, to, from, r)?;
                        Some(m)
                    })
                })
                .next()
            else {
                break;
            };
            from = m.to;
            moves.push(m);
            if distance(from) <= 63. {
                break;
            }
        }
        if (distance(from) > 64. && distance(from) > d - 3.)
            || !return_path::safe_heading(s, w, &moves)
        {
            return None;
        }
        Some(moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
    };

    fn fixture() -> (Snapshot, GridWorld, Json, BlockPos) {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(3, 63, 4);
        for x in -1..=2 {
            for y in 0..=4 {
                w.set(
                    p.offset(x, y, 0),
                    if (0..=1).contains(&x) && (1..=3).contains(&y) {
                        "nether_portal"
                    } else {
                        "obsidian"
                    },
                );
            }
        }
        let mut s = Sim::new(w.clone(), Vec3::new(3.5, 64., 7.5)).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:overworld".into();
        (
            s,
            w,
            Json::obj().with("goal", "credits").with("freshWorld", true),
            p,
        )
    }

    #[test]
    fn conventional_survey_hands_off_the_checked_moves_without_edits() {
        let (mut s, w, stage, p) = fixture();
        let mut b = crate::brain::Brain::new("qa", "session".into());
        b.call("agent.campaign_start", &stage, &s, &w);
        let mut c = b.campaign.take().unwrap();
        assert!(c.gate_return.observe(&s, &w, &stage, p.up()));
        s.pos = p.offset(0, 1, 88).bottom_center();
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["obsidian", "lava"]);
        // Production dispatch has replaced the initial null status with
        // the completed mission report before handing off its scout hint.
        c.last = Json::obj().with("next", hint.clone());
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("return_lit_gate"));
        assert_eq!(c.last.b("surfaceWalk"), Some(true));
        assert!(
            !b.nav.settings.allow_break
                && !b.nav.settings.allow_place
                && !b.nav.settings.allow_water
        );
        assert!(b.nav.moves.last().unwrap().to.dist_sqr(p) < s.feet().dist_sqr(p));
        assert_eq!(c.lake_legs, 0);
    }

    #[test]
    fn interrupted_ignition_returns_by_dry_segments_then_requires_local_revalidation() {
        for (x, z) in [(95, 0), (-95, 0), (0, 95), (0, -95), (58, 71)] {
            let (mut s, mut w, stage, p) = fixture();
            let mut g = GateReturn::default();
            g.ignition(&s, p);
            s.tick += 1;
            g.poll(&s, &w, &stage);
            s.pos = p.offset(x, 1, z).bottom_center();
            let mut args = Json::obj();
            g.hint(&s, &w, &stage, &mut args);
            assert!(args.get("portalFoot").is_none());
            for _ in 0..4 {
                if s.feet().dist_sqr(p) <= 64 * 64 {
                    break;
                }
                let steps = g.route(&s, &w, &stage, 16.).unwrap();
                assert!(
                    steps
                        .iter()
                        .all(|m| m.breaks.is_empty() && m.place.is_none() && !m.sprint)
                );
                s.pos = steps.last().unwrap().to.bottom_center();
            }
            g.hint(&s, &w, &stage, &mut args);
            assert_eq!(args.get("portalFoot"), Some(&Json::from(p.arr())));
            w.set(p.up(), "air");
            let mut stale = Json::obj();
            g.hint(&s, &w, &stage, &mut stale);
            assert!(stale.get("portalFoot").is_none() && g.seen.is_none());
        }
    }

    #[test]
    fn unseen_or_unlit_or_nonfresh_frames_never_authorize_return() {
        let (s, mut w, stage, p) = fixture();
        let mut g = GateReturn::default();
        assert!(!g.observe(&s, &w, &stage.clone().with("freshWorld", false), p.up()));
        for y in 1..=3 {
            w.set(p.offset(0, y, 1), "stone");
        }
        assert!(!g.observe(&s, &w, &stage, p.up()));
        w.set(p.up(), "air");
        g.ignition(&s, p);
        g.poll(&s, &w, &stage);
        assert!(g.seen.is_none());
    }

    #[test]
    fn wet_or_hungry_returns_yield_and_stalls_are_bounded() {
        let (mut s, mut w, stage, p) = fixture();
        let mut g = GateReturn::default();
        assert!(g.observe(&s, &w, &stage, p.up().up()));
        s.pos = p.offset(0, 1, 90).bottom_center();
        s.food = 8;
        assert!(g.route(&s, &w, &stage, 16.).is_none());
        s.food = 20;
        let wet = s.feet().offset(0, -1, -2);
        w.set(wet, "water");
        assert!(g.route(&s, &w, &stage, 16.).is_none());
        w.set(wet, "stone");
        assert!(g.route(&s, &w, &stage, 16.).is_none());
        assert_eq!(g.legs, 12);
        s.tick += 3601;
        assert!(g.target(&s, &stage).is_none());
    }
}
