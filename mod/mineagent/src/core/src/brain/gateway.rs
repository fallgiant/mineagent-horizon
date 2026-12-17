//! The gate that delivered us is useful even when a resumed campaign did
//! not build it. Capture the arrival before combat can push us out of view.
use super::{BlockPos, BlockView, Json, Snapshot, return_path};
type Action = (String, Json);

#[derive(Default)]
pub(super) struct Gateway {
    arrival: Option<(usize, u64)>,
    last_return: Option<u64>,
    foot: Option<BlockPos>,
    retry_after: u64,
    legs: u8,
}

fn active(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    p.dist_sqr(s.feet()) <= 64 * 64
        && [p.up(), p.up().up()]
            .into_iter()
            .all(|q| w.block(q).is_some_and(|b| b.id == "nether_portal"))
        && crate::portal::find_frame(s, w, &[], Some(&Json::from(p.arr()))).is_some_and(|(_, a)| a.is_some())
}

fn arrival_floor(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let f = s.feet();
    // The first dimension tick may still have an empty chunk cache.
    for dy in [-1, -2, 0, -3] {
        for (x, z) in [
            (0, 0),
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let p = f.offset(x, dy, z);
            if w.block(p).is_some_and(|b| b.id == "obsidian") && active(s, w, p) {
                return Some(p);
            }
        }
    }
    None
}

impl Gateway {
    pub(super) fn observe(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        previous: &str,
        index: usize,
        stage: &Json,
    ) {
        if !s.in_world || s.dimension.is_empty() {
            return;
        }
        if self.arrival.is_none()
            && (previous == s.dimension
                || !matches!(previous, "the_nether" | "minecraft:the_nether"))
        {
            return;
        }
        if !s.integrated
            || s.dead
            || s.creative
            || !s.pos.is_finite()
            || stage.b("explore") == Some(false)
            || !matches!(stage.s("goal"), Some("credits" | "dragon" | "eyes"))
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            *self = Self::default();
            return;
        }
        if !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld") {
            self.arrival = None;
            self.foot = None;
            return;
        }
        if matches!(previous, "the_nether" | "minecraft:the_nether") {
            // Back-to-back returns demand a longer quiet interval off the
            // portal. No timer is restarted by a status poll or a replan.
            let repeated = self
                .last_return
                .is_some_and(|last| s.millis.saturating_sub(last) < 60_000);
            *self = Self {
                arrival: Some((index, s.tick)),
                last_return: Some(s.millis),
                retry_after: s.millis + if repeated { 30_000 } else { 0 },
                ..Default::default()
            };
        }
        let Some((stage_index, tick)) = self.arrival else {
            return;
        };
        let age = s.tick.saturating_sub(tick);
        if index != stage_index || age >= 1200 || self.foot.is_none() && age > 30 {
            self.arrival = None;
            self.foot = None;
            return;
        }
        if self.foot.is_none() {
            self.foot = arrival_floor(s, w);
        }
    }

    pub(super) fn route_open(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.foot
            .is_some_and(|p| active(s, w, p) && return_path::surface_safe(s, w, p.up()))
    }

    pub(super) fn hint(&self, s: &Snapshot, w: &dyn BlockView, args: &mut Json) {
        if self.legs < 4
            && let Some(p) = self.foot
            && active(s, w, p)
        {
            // Let normal progression decide whether rods are still needed.
            args.set("portalFoot", p.arr());
        }
    }

    pub(super) fn guard(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        next: &Json,
        action: Option<Action>,
    ) -> Option<Action> {
        let Some(p) = self.foot else { return action };
        if next.s("kind") != Some("enter_portal") {
            return action;
        }
        let Some(q) = next.get("observedAt").and_then(Json::as_array) else {
            return action;
        };
        let [x, y, z] = q.as_slice() else {
            return action;
        };
        if ![x, y, z]
            .into_iter()
            .zip([p.x, p.y, p.z])
            .all(|(v, k)| v.as_i64().is_some_and(|n| n.abs_diff(k as i64) <= 3))
        {
            return action;
        }
        let mut step = action?;
        // An exit or a hold lets the native portal cooldown clear. Only
        // guard actual approaches to the remembered gate.
        if step.1.b("gateExit") == Some(true)
            || !matches!(step.0.as_str(), "walk" | "baritone.goto")
        {
            return Some(step);
        }
        let wait = || Some(("game.get_state".into(), Json::obj().with("gateWait", true)));
        if s.millis < self.retry_after
            || self.legs >= 4
            || !active(s, w, p)
            || !return_path::surface_safe(s, w, p.up())
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.hurt_time > 0
            || s.using_item
            || s.gliding
            || s.vehicle_id.is_some()
            || s.vehicle.is_some()
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && (e.pos.distance_sqr(s.pos) < 64.
                            || e.pos.distance_sqr(p.up().center()) < 64.)
            })
        {
            return wait();
        }
        self.legs += 1;
        for key in [
            "allowBreak",
            "allowPlace",
            "allowParkour",
            "allowWater",
            "allowSprint",
        ] {
            step.1.set(key, false);
        }
        // Bind to the verified floor of the aperture.
        let q = p.up();
        step.1.set("x", q.x);
        step.1.set("y", q.y);
        step.1.set("z", q.z);
        step.1.set("radius", 0.);
        step.1.set("maxFall", 1);
        step.1.set("avoidHostiles", true);
        step.1.set("gateReuse", true);
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        geom::Vec3,
        sim::{GridWorld, Sim},
    };

    fn frame() -> (Snapshot, GridWorld, Json) {
        let mut w = GridWorld::flat();
        for x in -1..=2 {
            for y in 0..=4 {
                w.set(
                    BlockPos::new(x, 63 + y, 0),
                    if x < 0 || x > 1 || y == 0 || y == 4 {
                        "obsidian"
                    } else {
                        "nether_portal"
                    },
                );
            }
        }
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:overworld".into();
        (s, w, Json::obj().with("goal", "credits"))
    }

    #[test]
    fn retreat_beyond_sight_reuses_arrival_and_rechecks_the_gate() {
        let (mut s, mut w, stage) = frame();
        let mut g = Gateway::default();
        let p = s.feet();
        // Unloaded on the switch. The gate arrives on the next tick,
        // before the S28 evasion leg goes 23 blocks out of survey range.
        g.observe(&s, &GridWorld::flat(), "the_nether", 0, &stage);
        assert!(g.foot.is_none());
        s.tick += 1;
        g.observe(&s, &w, "overworld", 0, &stage);
        assert_eq!(g.foot, Some(p.down()));
        s.pos = p.offset(-12, 0, 20).bottom_center();
        for t in [2, 14] {
            s.tick = t;
            g.observe(&s, &w, "overworld", 0, &stage);
        }
        let mut args = Json::obj()
            .with("goal", "portal")
            .with("pinnedGather", true)
            .with("allowBreak", true);
        g.hint(&s, &w, &mut args);
        let plan = crate::progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
        let next = plan.get("next").unwrap();
        assert_eq!(next.s("kind"), Some("enter_portal"), "{plan}");
        let action = Some(("baritone.goto".into(), Json::obj()));
        let (tool, route) = g.guard(&s, &w, next, action.clone()).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(route.b("gateReuse"), Some(true));
        assert_eq!(route.i("y"), Some(64));
        for key in [
            "allowBreak",
            "allowPlace",
            "allowWater",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(route.b(key), Some(false));
        }
        w.set(p.offset(0, 0, 1), "lava");
        assert_eq!(g.guard(&s, &w, next, action).unwrap().0, "game.get_state");
        w.set(p, "air");
        let mut stale = Json::obj();
        g.hint(&s, &w, &mut stale);
        assert!(stale.get("portalFoot").is_none());
        assert!(!g.route_open(&s, &w));
    }

    #[test]
    fn rapid_reversal_delays_only_the_real_reentry() {
        let (mut s, w, stage) = frame();
        let mut g = Gateway::default();
        let p = s.feet();
        let next = Json::obj()
            .with("kind", "enter_portal")
            .with("observedAt", p.arr());
        let step = Some(("walk".into(), Json::obj()));
        g.observe(&s, &w, "minecraft:the_nether", 0, &stage);
        s.pos = p.offset(0, 0, 1).bottom_center();
        assert_eq!(g.guard(&s, &w, &next, step.clone()).unwrap().0, "walk");
        s.millis += 5000;
        g.observe(&s, &w, "the_nether", 0, &stage);
        s.tick += 20;
        g.observe(&s, &w, "overworld", 0, &stage);
        assert_eq!(g.guard(&s, &w, &next, step).unwrap().0, "game.get_state");
        let leave = Some(("baritone.goto".into(), Json::obj().with("gateExit", true)));
        assert_eq!(
            g.guard(&s, &w, &next, leave).unwrap().1.b("gateExit"),
            Some(true)
        );
        s.millis += 30_000;
        assert_eq!(
            g.guard(&s, &w, &next, Some(("walk".into(), Json::obj())))
                .unwrap()
                .0,
            "walk"
        );
        s.tick += 1200;
        g.observe(&s, &w, "overworld", 0, &stage);
        assert!(g.foot.is_none());
    }

    #[test]
    fn discarded_on_death_stage_change_or_disabled_exploration() {
        let (s, w, stage) = frame();
        for mode in 0..3 {
            let mut g = Gateway::default();
            let mut player = s.clone();
            g.observe(&s, &w, "the_nether", 0, &stage);
            player.dead = mode == 0;
            g.observe(
                &player,
                &w,
                "overworld",
                usize::from(mode == 1),
                &stage.clone().with("explore", mode != 2),
            );
            assert!(g.foot.is_none());
        }
    }
}
