//! Short, bounded commitment to outrunning a melee pack. Keep
//! identities across a blind corner, never steer from stale coordinates.
use super::*;

#[derive(Default)]
pub(super) struct Pack {
    ids: Vec<i32>,
    until: u64,
    coast_until: u64,
}

impl Pack {
    pub(super) fn committed(&self, s: &Snapshot) -> bool {
        s.millis < self.until
            && s.food > 6
            && s.integrated
            && s.entities.iter().all(|e| !e.is_player)
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && s.entities.iter().any(|e| {
                self.ids.contains(&e.id)
                    && e.alive
                    && e.hostile
                    && e.pos.distance_sqr(s.pos) < 16. * 16.
            })
    }

    pub(super) fn coast(&self, s: &Snapshot) -> bool {
        s.millis < self.coast_until && self.committed(s)
    }

    // A moving pack can invalidate a once-good route during the goal
    // refresh cooldown, especially when it disappears around a corner.
    // Replace an inward leg only if a short dry flank actually exists.
    pub(super) fn redirect(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        nav: &mut Navigator,
        controls: &Controls,
    ) -> bool {
        use crate::path::MoveKind::{Ascend, Descend, Traverse};
        if !s.on_ground
            || !controls.active
            || controls.forward <= 0.
            || controls.sneak
            || !nav.active()
            || !matches!(&nav.goal, Some(Goal::RunAway { distance: 16., .. }))
            || self.ids.len() < 2
            || !self.coast(s)
        {
            return false;
        }
        let pack: Vec<_> = s
            .entities
            .iter()
            .filter(|e| {
                self.ids.contains(&e.id)
                    && e.alive
                    && e.hostile
                    && !e.health.is_some_and(|h| h <= 0.)
                    && matches!(
                        e.short_kind(),
                        "spider" | "zombie" | "zombie_villager" | "husk"
                    )
                    && (e.pos.y - s.pos.y).abs() <= 2.5
                    && e.pos.distance_sqr(s.pos) < 256.
            })
            .collect();
        if pack.len() < 2 {
            return false;
        }
        let gap = |p: BlockPos| {
            pack.iter()
                .map(|e| p.bottom_center().sub(e.pos).horizontal_length())
                .fold(f64::INFINITY, f64::min)
        };
        let feet = s.feet();
        let initial = gap(feet);
        let Some(end) = nav.moves.iter().skip(nav.index).take(3).last() else {
            return false;
        };
        let close = initial < 6.;
        if close {
            // A route through the pack can have a safe-looking endpoint
            // beyond it. Intervene only on an actual inward first move.
            if gap(nav.moves[nav.index].to) > initial - 0.45
                || pack
                    .iter()
                    .any(|e| !crate::combat::line_of_sight(w, s.eye(), e.eye()))
            {
                return false;
            }
        } else if gap(end.to) > initial - 0.85 {
            return false;
        }
        // A normal survey step vetoes every cell within six blocks of
        // any hostile. Already inside that radius, require a strictly
        // widening gap on each step instead for these visible walkers
        // only. Keep all other threat and terrain checks intact.
        let retreat = close.then(|| {
            let mut view = s.clone();
            view.entities
                .retain(|e| !pack.iter().any(|walker| walker.id == e.id));
            view
        });
        let view = retreat.as_ref().unwrap_or(s);
        let mut score = f64::NEG_INFINITY;
        let mut best = Vec::new();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut lane = Vec::new();
            let mut from = feet;
            for _ in 0..3 {
                let Some(mut step) = [(0, Traverse), (1, Ascend), (-1, Descend)]
                    .into_iter()
                    .find_map(|(y, kind)| {
                        return_path::surface_step(view, w, from, from.offset(x, y, z), kind)
                    })
                else {
                    break;
                };
                if close
                    && (gap(step.to) < gap(from) + 0.25
                        || pack.iter().any(|e| {
                            let before = from.bottom_center().sub(e.pos).horizontal_length();
                            step.to.bottom_center().sub(e.pos).horizontal_length() < before.min(6.)
                        }))
                {
                    break;
                }
                from = step.to;
                if gap(from) < initial - 0.45 {
                    break;
                }
                step.sprint = step.kind == Traverse && nav.settings.allow_sprint;
                lane.push(step);
            }
            let finish = lane.last().map_or(0., |m| gap(m.to));
            let value = finish + lane.len() as f64 * 0.25;
            if lane.len() >= 2 && finish >= initial - 0.15 && value > score {
                score = value;
                best = lane;
            }
        }
        if best.is_empty() {
            return false;
        }
        nav.moves = best;
        nav.index = 0;
        nav.segment_complete = false;
        nav.last_reason = Some("pack_flank".into());
        true
    }

    pub(super) fn observe(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        solo: bool,
        eating: bool,
    ) -> Vec<(i32, BlockPos)> {
        if !solo || s.food <= 6 {
            *self = Self::default();
            return vec![];
        }
        if s.millis >= self.until {
            *self = Self::default();
        }
        let hit = s.hurt_time > 0 || s.damage_taken > 0.;
        // A compromised scout without a meal used to stand still between
        // the normal duel and escape policies until the first damage event.
        // Require two visible walkers, one already in striking distance.
        // Once started, proximity alone cannot extend the deadline.
        let anticipate = self.ids.is_empty()
            && !eating
            && s.health <= 14.
            && s.on_ground
            && !s.using_item
            && !s.blocking;
        if !hit && !anticipate && self.ids.is_empty() {
            return vec![];
        }
        // Without a meal, do not wait until a third walker has followed
        // the scout into a hollow where a sprint can no longer start.
        let depleted = anticipate
            && s.food <= 14
            && !s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0 && i.short() != "chicken" && inventory::food_value(&i.id).is_some()
            });
        let mut visible = vec![];
        for e in &s.entities {
            if !e.hostile
                || !e.alive
                || e.is_player
                || !e.pos.is_finite()
                || e.health.is_some_and(|h| h <= 0.)
                || !matches!(
                    e.short_kind(),
                    "spider" | "zombie" | "zombie_villager" | "husk"
                )
            {
                continue;
            }
            let d = e.pos.distance_sqr(s.pos);
            if d < 16. * 16.
                && (self.ids.contains(&e.id) || d < 10. * 10. || depleted && d < 11. * 11.)
                && crate::combat::line_of_sight(w, s.eye(), e.eye())
            {
                visible.push((e.id, e.pos.block(), d));
            }
        }
        visible.sort_unstable_by(|a, b| a.2.total_cmp(&b.2));
        visible.truncate(8);
        let imminent =
            anticipate && visible.len() >= 2 && visible[0].2 <= 3.5 * 3.5 && visible[1].2 < 7. * 7.;
        let closing_pack = depleted && visible.len() >= 3 && visible[0].2 < 8. * 8.;
        if closing_pack
            || (hit || imminent)
                && visible.first().is_some_and(|e| e.2 < 5. * 5.)
                && (visible.len() >= 2 || s.health <= 10. || !self.ids.is_empty())
        {
            self.until = s.millis.saturating_add(15_000);
            self.ids = visible.iter().map(|e| e.0).collect();
        }
        if self.ids.is_empty() || eating && !hit && visible.iter().all(|e| e.2 >= 64.) {
            self.coast_until = 0;
            return vec![];
        }
        if !visible.iter().any(|e| self.ids.contains(&e.0)) {
            return vec![];
        }
        self.coast_until = s.millis.saturating_add(1200);
        visible.into_iter().map(|(id, p, _)| (id, p)).collect()
    }
}

impl Brain {
    pub(in crate::brain) fn escaping_pack(&self, s: &Snapshot) -> bool {
        self.campaign.as_ref().is_some_and(|c| c.pack.committed(s))
    }
}

// A recent hit keeps automatic combat tracking the attacker for ten seconds.
// The ground evader cannot act in water. Keep the actual melee aim and swing,
// but swim away from a mixed pack if a nearby bank has dry running room.
fn escape_bank(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let mut surface = s.feet();
    if w.block(surface)?.is_water() {
        surface = surface.up();
    }
    let open = |p: BlockPos| w.block(p).is_some_and(|b| b.is_air());
    let wet = |p: BlockPos| w.block(p).is_some_and(|b| b.id == "water" && !b.dangerous);
    if !wet(surface.down()) || !open(surface) || !open(surface.up()) {
        return None;
    }
    let threats: Vec<_> = s
        .entities
        .iter()
        .filter(|e| s.automatic_threat(e) && e.pos.distance_sqr(s.pos) < 16. * 16.)
        .collect();
    if threats.len() < 2
        || !threats.iter().any(|e| {
            matches!(e.short_kind(), "skeleton" | "stray" | "bogged" | "pillager")
                && (e.targeting_me
                    || s.attacker == Some(e.id)
                    || crate::combat::line_of_sight(w, s.eye(), e.eye()))
        })
    {
        return None;
    }
    let mut best = None;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let axis = Vec3::new(dx as f64, 0., dz as f64);
        if threats.iter().any(|e| e.pos.sub(s.pos).dot(axis) > 0.) {
            continue;
        }
        for n in 1..=8 {
            let p = surface.offset(n * dx, 0, n * dz);
            if wet(p.down()) && open(p) && open(p.up()) {
                continue;
            }
            let lip = if open(p) { p } else { p.up() };
            if lip != p && !open(p.offset(-dx, 2, -dz)) {
                break;
            }
            if !(0..=2).all(|i| crate::brain::shore::landing(s, w, lip.offset(dx * i, 0, dz * i))) {
                break;
            }
            let delta = lip.bottom_center().sub(s.pos).horizontal();
            // Including the subcell centering correction, no portion of
            // this swim should take us closer to either pursuer.
            if threats.iter().any(|e| e.pos.sub(s.pos).dot(delta) > 0.) {
                break;
            }
            let gap = threats
                .iter()
                .map(|e| lip.bottom_center().sub(e.pos).horizontal_length())
                .fold(12., f64::min);
            let score = gap - 1.5 * delta.horizontal_length();
            if best.is_none_or(|(old, _)| score > old) {
                best = Some((score, lip));
            }
            break;
        }
    }
    best.map(|(_, p)| p)
}

impl Brain {
    pub(in crate::brain) fn swim_from_pack(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        input: &mut Controls,
    ) {
        if !s.in_water
            || s.eye_in_water
            || s.in_lava
            || s.gliding
            || s.vehicle.is_some()
            || s.health > 12.
            || s.dead
            || !s.integrated
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || self.combat.order.is_some()
            || self.combat.guard.is_some()
            || !self.combat.self_defense
            || self.extra.paused
            || self.extra.busy()
            || self.workshop.busy()
            || input.use_click
            || input.use_hold
            || s.using_item
            || s.blocking
            || s.count("shield") > 0
            || s.offhand().is_some_and(|it| it.short() == "shield")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.fuse_lit)
            || !self
                .campaign
                .as_ref()
                .and_then(|c| c.stages.get(c.index))
                .is_some_and(|stage| {
                    stage.s("goal") == Some("credits")
                        && stage.b("freshWorld") == Some(true)
                        && stage.b("explore") != Some(false)
                })
        {
            return;
        }
        let Some(p) = escape_bank(s, w) else {
            return;
        };
        let yaw = input.yaw.unwrap_or(s.yaw);
        let heading = p.bottom_center().sub(s.pos).horizontal().normalize();
        input.forward = heading.dot(crate::geom::view_vector(yaw, 0.)) as f32;
        input.strafe = heading.dot(crate::geom::view_vector(yaw - 90., 0.)) as f32;
        input.jump = true;
        input.sprint = false;
        input.sneak = false;
        input.active = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::MoveKind;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    #[test]
    fn mixed_pursuit_keeps_the_axe_hit_while_swimming_to_a_clear_bank() {
        use crate::geom::view_vector;
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for rise in [0, 1] {
                let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 63.3, 0.5));
                sim.give(0, "stone_axe", 1);
                sim.give(38, "iron_chestplate", 1);
                let mut s = sim.snapshot();
                s.integrated = true;
                let mut b = Brain::new("qa", "session".into());
                let args = Json::obj().with("goal", "credits").with("freshWorld", true);
                assert_eq!(
                    b.call("agent.campaign_start", &args, &s, &sim.world)
                        .b("active"),
                    Some(true)
                );
                s.in_water = true;
                s.on_ground = false;
                s.eye_in_water = false;
                s.health = 8.;
                s.food = 12;
                s.attacker = Some(2);
                let axis = Vec3::new(dx as f64, 0., dz as f64);
                for (id, kind, d) in [(1, "zombie", 2.5), (2, "skeleton", 8.)] {
                    s.entities.push(EntityInfo {
                        id,
                        kind: format!("minecraft:{kind}"),
                        alive: true,
                        hostile: true,
                        pos: s.pos.sub(axis.scale(d)).add(Vec3::new(0., 0.7, 0.)),
                        width: 0.6,
                        height: 1.9,
                        ..Default::default()
                    });
                }
                let surface = s.feet().up();
                for i in 0..4 {
                    sim.world.set(surface.offset(dx * i, -1, dz * i), "water");
                }
                if rise == 1 {
                    for i in 4..=6 {
                        sim.world.set(surface.offset(dx * i, 0, dz * i), "stone");
                    }
                }
                let exit = surface.offset(4 * dx, rise, 4 * dz);
                assert_eq!(escape_bank(&s, &sim.world), Some(exit));
                let yaw = crate::geom::yaw_of(axis.scale(-1.));
                let original = Controls {
                    forward: 1.,
                    yaw: Some(yaw),
                    attack_click: true,
                    ..Controls::idle()
                };
                let mut c = original.clone();
                b.swim_from_pack(&s, &sim.world, &mut c);
                assert!(c.jump && c.attack_click && c.yaw == Some(yaw));
                let v = view_vector(yaw, 0.)
                    .scale(c.forward as f64)
                    .add(view_vector(yaw - 90., 0.).scale(c.strafe as f64));
                assert!(axis.dot(v) > 0.99);
                for gate in [
                    "shield",
                    "solo_enemy",
                    "submerged",
                    "shared",
                    "healthy",
                    "dry",
                    "flank",
                ] {
                    let mut bad = s.clone();
                    match gate {
                        "shield" => {
                            bad.inventory[40] = Some(crate::snapshot::Item::new("shield", 1))
                        }
                        "solo_enemy" => {
                            bad.entities.remove(0);
                        }
                        "submerged" => bad.eye_in_water = true,
                        "shared" => bad.integrated = false,
                        "healthy" => bad.health = 20.,
                        "dry" => bad.in_water = false,
                        _ => bad.entities[0].pos = s.pos.add(axis.scale(1.5)),
                    }
                    let mut c = original.clone();
                    b.swim_from_pack(&bad, &sim.world, &mut c);
                    assert!(c.forward == 1. && !c.jump, "{gate}");
                }
                for (p, id) in [
                    (exit.down(), "magma_block"),
                    (exit.offset(2 * dx, 0, 2 * dz), "lava"),
                    (surface.offset(2 * dx, 1, 2 * dz), "stone"),
                    (surface.offset(dx, -1, dz), "lava"),
                ] {
                    let mut w = sim.world.clone();
                    w.set(p, id);
                    assert!(escape_bank(&s, &w).is_none(), "{p:?}");
                }
            }
        }
    }

    fn reversal() -> (Pack, Snapshot, GridWorld, Navigator, Controls) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.health = 8.7;
        s.food = 20;
        s.on_ground = true;
        for id in 1..=3 {
            s.entities.push(EntityInfo {
                id,
                kind: "minecraft:zombie".into(),
                alive: true,
                hostile: true,
                height: 1.9,
                width: 0.6,
                pos: Vec3::new(0.5, 64., 2.5 + id as f64),
                ..Default::default()
            });
        }
        let mut pack = Pack::default();
        assert_eq!(pack.observe(&s, &sim.world, true, false).len(), 3);
        s.millis += 1500;
        for e in &mut s.entities {
            e.pos.z += 8.;
        }
        let tracked = pack.observe(&s, &sim.world, true, false);
        assert_eq!(tracked.len(), 3);
        let mut nav = Navigator::default();
        nav.start(
            Goal::RunAway {
                from: tracked.iter().map(|t| t.1).collect(),
                distance: 16.,
            },
            NavSettings {
                allow_break: false,
                allow_place: false,
                allow_water: false,
                allow_parkour: false,
                allow_sprint: true,
                max_fall: 1,
                ..Default::default()
            },
        );
        let mut from = s.feet();
        for _ in 0..3 {
            let to = from.offset(0, 0, 1);
            nav.moves.push(
                return_path::surface_step(&s, &sim.world, from, to, MoveKind::Traverse).unwrap(),
            );
            from = to;
        }
        let controls = nav.tick_escape(&s, &sim.world);
        assert!(controls.forward > 0.);
        (pack, s, sim.world, nav, controls)
    }

    #[test]
    fn stale_leg_cannot_spend_recently_won_separation() {
        let (p, s, w, mut n, c) = reversal();
        let goal = n.goal.clone();
        assert!(p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.goal, goal);
        assert_eq!(n.moves.last().unwrap().to, s.feet().offset(0, 0, -3));
        let away = n.tick_escape(&s, &w);
        assert!(away.forward > 0. && n.moves[0].sprint);
        assert!(!p.redirect(&s, &w, &mut n, &away));
    }

    #[test]
    fn flanks_on_dry_side_and_keeps_moving_when_flanks_close() {
        let (p, s, mut w, mut n, c) = reversal();
        for y in 0..3 {
            w.set(s.feet().offset(0, y, -1), "minecraft:stone");
        }
        w.set(s.feet().offset(2, 0, 0), "minecraft:lava");
        assert!(p.redirect(&s, &w, &mut n, &c));
        assert!(
            n.moves
                .iter()
                .all(|m| m.to.x < 0 && m.breaks.is_empty() && m.place.is_none())
        );
        assert!(n.tick_escape(&s, &w).forward > 0.);
        let (p, s, _, mut n, c) = reversal();
        w.set(s.feet().offset(-2, 0, 0), "minecraft:water");
        let before = n.moves.clone();
        assert!(!p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.moves, before);
        assert!(n.tick_escape(&s, &w).forward > 0.);
    }

    #[test]
    fn lone_or_expired_pursuit_never_rewrites_an_active_route() {
        let (p, mut s, w, mut n, c) = reversal();
        let before = n.moves.clone();
        let rest = s.entities.split_off(1);
        assert!(!p.redirect(&s, &w, &mut n, &c));
        s.entities.extend(rest);
        s.millis += 1201;
        assert!(!p.redirect(&s, &w, &mut n, &c));
        assert_eq!(n.moves, before);
    }

    #[test]
    fn depleted_scout_leaves_three_visible_walkers_before_the_next_descent() {
        let (_, mut s, w, _, _) = reversal();
        s.food = 10;
        s.health = 11.68;
        for (e, distance) in s.entities.iter_mut().zip([7.37, 10.02, 10.8]) {
            e.pos.z = s.pos.z + distance;
        }
        for mode in [
            "empty",
            "pair",
            "behind_wall",
            "meal",
            "healthy",
            "no_sprint",
        ] {
            let mut sample = s.clone();
            let mut grid = w.clone();
            match mode {
                "pair" => {
                    sample.entities.pop();
                }
                "behind_wall" => grid.set(sample.feet().offset(0, 1, 9), "minecraft:stone"),
                "meal" => sample.inventory[0] = Some(crate::snapshot::Item::new("bread", 1)),
                "healthy" => sample.health = 20.,
                "no_sprint" => sample.food = 6,
                _ => {}
            }
            let mut p = Pack::default();
            let seen = p.observe(&sample, &grid, true, false);
            assert_eq!(seen.len(), if mode == "empty" { 3 } else { 0 }, "{mode}");
            assert_eq!(p.committed(&sample), mode == "empty", "{mode}");
        }
    }

    #[test]
    fn close_reversal_requires_an_outward_dry_lane_clear_of_unrelated_mobs() {
        for mode in ["dry", "lava", "untracked", "outward"] {
            let (p, mut s, mut w, mut nav, controls) = reversal();
            for (e, d) in s.entities.iter_mut().zip([3.21, 4.77, 5.11]) {
                e.pos.z = s.pos.z + d;
            }
            match mode {
                "lava" => w.set(s.feet().offset(0, 0, -2), "minecraft:lava"),
                "untracked" => {
                    let mut other = s.entities[0].clone();
                    other.id = 99;
                    other.pos.z = -4.;
                    s.entities.push(other);
                }
                "outward" => nav.moves[0].to = s.feet().offset(0, 0, -1),
                _ => {}
            }
            let original = nav.moves.clone();
            assert_eq!(
                p.redirect(&s, &w, &mut nav, &controls),
                mode == "dry",
                "{mode}"
            );
            if mode == "dry" {
                assert_eq!(nav.moves.len(), 3);
                assert!(nav.moves.iter().all(|m| m.to.z < m.from.z
                    && m.sprint
                    && m.breaks.is_empty()
                    && m.place.is_none()));
            } else {
                assert_eq!(nav.moves, original);
            }
        }
    }
}
