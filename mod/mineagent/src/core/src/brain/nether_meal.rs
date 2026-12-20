//! Recover regeneration during a passive Nether poll, never during an offer,
//! pursuit, or active volley. Recheck the entire gap until hunger increases.
use super::*;
#[path = "crossfire.rs"]
mod crossfire;

#[derive(Default)]
pub(super) struct Window {
    flank: crossfire::Flank,
    caster: Option<i32>,
    shots: [(i32, u64); 3],
    count: usize,
    bite: Option<(u64, u64, u32)>, // start tick, meal clock and initial hunger
    retry: u64,
    reload: Option<(i32, u64)>,
    departure: Option<(i32, u64, Vec3)>,
}

// One stationary blaze can hover behind a fortress wall for a full
// spawn interval. Verify a continuous cross-section of solid cover
// between its firing height and the player's entire body. A blocked
// centre ray alone can be a corner, a fence or an unloaded cell.
fn screened(s: &Snapshot, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
    if s.health >= 18.
        || s.food >= 18
        || !s.on_ground
        || s.vel.horizontal_length() >= 0.06
        || !e.vel.is_finite()
        || e.vel.horizontal_length() > 0.02
        || e.vel.y.abs() > 0.08
        || !(1.5..=2.1).contains(&e.height)
        || (e.pos.y - s.pos.y).abs() > 0.25
        || e.eye().y >= s.feet().y as f64 + 2.
        || e.pos.sub(s.pos).horizontal_length() < 8.
    {
        return false;
    }
    solid_screen(s.pos, w, e)
}

fn solid_screen(pos: Vec3, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
    let f = pos.block();
    for x_axis in [true, false] {
        let local = |p: Vec3| if x_axis { (p.x, p.z) } else { (p.z, p.x) };
        let (a, b) = local(pos);
        let (u, v) = local(e.pos);
        if (u - a).abs() < 4. {
            continue;
        }
        let sign = if u > a { 1 } else { -1 };
        for depth in 1..=2 {
            let wall = (if x_axis { f.x } else { f.z }) + depth * sign;
            let mid = wall as f64 + 0.5;
            let mut low = i32::MAX;
            let mut high = i32::MIN;
            for edge in [a - 0.32, a + 0.32] {
                let t = (mid - edge) / (u - edge);
                let center = b + t * (v - b);
                low = low.min((center - 0.4).floor() as i32);
                high = high.max((center + 0.4).floor() as i32);
            }
            let fraction = (mid - a) / (u - a);
            let y = pos.y + 1.8 + fraction * (e.eye().y - pos.y - 1.8);
            if y <= f.y as f64 + 1.98
                && high - low <= 3
                && (low..=high).all(|side| {
                    let p = if x_axis {
                        BlockPos::new(wall, f.y, side)
                    } else {
                        BlockPos::new(side, f.y, wall)
                    };
                    [p, p.up()].into_iter().all(|q| {
                        w.block(q).is_some_and(|block| {
                            block.full()
                                && block.standable()
                                && !block.falls
                                && !block.dangerous
                                && !block.unsafe_floor
                                && block.fluid == crate::blocks::Fluid::None
                        })
                    })
                })
            {
                return true;
            }
        }
    }
    false
}

// A second blaze at the far end of a fortress can be on the opposite
// side of a buttress. Require a complete solid cross-section between its
// firing point and the player's body, not just an obstructed centre ray.
// Every tick of the meal repeats this check against the current entities.
fn distant_wall(s: &Snapshot, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
    if e.pos.sub(s.pos).horizontal_length() < 24.
        || !e.vel.is_finite()
        || !(1.5..=2.1).contains(&e.height)
        || e.vel.horizontal_length() > 0.2
    {
        return false;
    }
    let d = e.pos.sub(s.pos);
    let along_x = d.x.abs() > d.z.abs();
    let axes = |p: Vec3| if along_x { (p.x, p.z) } else { (p.z, p.x) };
    let (a, b) = axes(s.pos);
    let (u, v) = axes(e.pos);
    let sign = (u - a).signum();
    // Track the envelope of horizontal rays reaching the player. If a
    // near wall screens the left side, a staggered wall may screen the
    // right. Keep the convex hull of any gaps (conservative for holes).
    let mut left = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    for edge in [a - 0.32, a + 0.32] {
        left = left.min((b - 0.32 - v) / (u - edge).abs());
        right = right.max((b + 0.32 - v) / (u - edge).abs());
    }
    // Limit work to at most 46 cross-sections. An open column
    // stops at the first air cell. Reject gaps, fences, stairs and unknowns.
    for i in 1..=46 {
        let wall = a.floor() as i32 + i * sign as i32;
        let mid = wall as f64 + 0.5;
        if (u - mid) * sign < 1. {
            break;
        }
        let depth = (u - mid).abs();
        let lo = (v + depth * left).floor() as i32;
        let hi = (v + depth * right).floor() as i32;
        let mut bottom = i32::MAX;
        let mut top = i32::MIN;
        for edge in [a - 0.32, a + 0.32] {
            let t = (mid - edge) / (u - edge);
            if !(0.0..1.0).contains(&t) {
                return false;
            }
            bottom = bottom.min((s.pos.y + (e.pos.y - s.pos.y) * t).floor() as i32);
            top =
                top.max((s.pos.y + 1.8 + (e.pos.y + e.height - s.pos.y - 1.8) * t).floor() as i32);
        }
        if hi - lo > 3 || top - bottom > 4 {
            return false;
        }
        let mut first = None;
        let mut last = None;
        for side in lo..=hi {
            let solid = (bottom..=top).all(|y| {
                let p = if along_x {
                    BlockPos::new(wall, y, side)
                } else {
                    BlockPos::new(side, y, wall)
                };
                w.block(p).is_some_and(|b| {
                    b.full()
                        && b.standable()
                        && !b.falls
                        && !b.dangerous
                        && !b.unsafe_floor
                        && b.fluid == crate::blocks::Fluid::None
                })
            });
            if !solid {
                first.get_or_insert(side);
                last = Some(side);
            }
        }
        let (Some(low), Some(high)) = (first, last) else {
            return true;
        };
        left = left.max((f64::from(low) - v) / depth);
        right = right.min((f64::from(high) + 1. - v) / depth);
    }
    false
}

impl Window {
    // A shooter can remain visible across a lava cut for minutes. In the open only a
    // full burst from the same distant, isolated shooter buys a short gap.
    // Mere absence of fireballs is not a shot timer.
    fn clear(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.reload = None;
        let mut caster: Option<&crate::snapshot::EntityInfo> = None;
        let mut others = [None; 3];
        let mut extra = 0;
        let mut blocked = false;
        for e in s
            .entities
            .iter()
            .filter(|e| e.alive && e.health != Some(0.))
        {
            let d = e.pos.distance_sqr(s.pos);
            if e.is_player || !d.is_finite() {
                return false;
            }
            if d > 48. * 48. {
                continue;
            }
            match e.short_kind() {
                "blaze" => {
                    if let Some(near) = caster {
                        if extra == others.len() {
                            self.caster = None;
                            return false;
                        }
                        if near.pos.distance_sqr(s.pos) > d {
                            others[extra] = Some(near);
                            caster = Some(e);
                        } else {
                            others[extra] = Some(e);
                        }
                        extra += 1;
                    } else {
                        caster = Some(e);
                    }
                }
                "small_fireball" => blocked = true,
                "fireball" | "arrow" | "spectral_arrow" | "trident" | "wither_skull" | "ghast" => {
                    return false;
                }
                _ if e.targeting_me || e.fuse_lit || e.hostile && d < 24. * 24. => return false,
                _ => {}
            }
        }
        if self.caster != caster.map(|e| e.id) {
            self.caster = caster.map(|e| e.id);
            self.count = 0;
        }
        let Some(e) = caster else {
            return !blocked;
        };
        if blocked {
            for shot in s.entities.iter().filter(|p| {
                p.alive
                    && p.short_kind() == "small_fireball"
                    && p.pos.distance_sqr(e.eye()) <= 36.
                    && others
                        .iter()
                        .flatten()
                        .all(|other| p.pos.distance_sqr(other.eye()) > 36.)
                    && p.vel.is_finite()
                    && p.vel.dot(s.pos.sub(p.pos)) > 0.
            }) {
                if self.shots[..self.count]
                    .iter()
                    .any(|&(id, _)| id == shot.id)
                {
                    continue;
                }
                if self.count == 3 || self.count > 0 && s.tick.saturating_sub(self.shots[0].1) > 20
                {
                    self.count = 0;
                }
                self.shots[self.count] = (shot.id, s.tick);
                self.count += 1;
            }
            return false;
        }
        let gap = self.count == 3
            && self.shots[2].1.saturating_sub(self.shots[0].1) >= 8
            && s.tick.checked_sub(self.shots[2].1).is_some_and(|age| {
                (12..=if self.bite.is_some() { 110 } else { 65 }).contains(&age)
            })
            && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|n| n > 0)
            });
        if extra > 0 {
            // Never start a flank withdrawal based on one shooter's reload.
            // Preserve its timing during a retreat, but only eat when every
            // other shooter is cut off and no more projectiles are in flight.
            return gap
                && s.health <= 10.
                && s.food < 18
                && e.pos.distance_sqr(s.pos) >= 15. * 15.
                && others
                    .iter()
                    .flatten()
                    .all(|other| distant_wall(s, w, other));
        }
        if e.pos.distance_sqr(s.pos) < 15. * 15. {
            // A nearby burst permits retreat, never exposed eating.
            if gap && s.tick.saturating_sub(self.shots[2].1) <= 50 {
                self.reload = Some((e.id, self.shots[2].1));
            }
            return !s.offhand_cooldown
                && s.offhand().is_some_and(|i| {
                    i.short() == "shield"
                        && i.count > 0
                        && i.durability_left().is_none_or(|n| n > 0)
                })
                && screened(s, w, e);
        }
        gap
    }
}

fn meal_slot(s: &Snapshot) -> Option<usize> {
    s
        .inventory
        .iter()
        .take(36)
        .enumerate()
        .filter_map(|(i, item)| {
            let item = item.as_ref()?;
            if item.count == 0
                || !matches!(
                    item.short(),
                    "bread"
                        | "baked_potato"
                        | "golden_carrot"
                        | "cooked_beef"
                        | "cooked_chicken"
                        | "cooked_porkchop"
                        | "cooked_mutton"
                        | "cooked_cod"
                        | "cooked_salmon"
                        | "cooked_rabbit"
                )
            {
                return None;
            }
            let (n, sat) = inventory::food_value(&item.id)?;
            Some(((s.food + n >= 20, i < 9, (sat * 10.) as u32), i))
        })
        .max_by_key(|&(score, _)| score)
        .map(|(_, i)| i)
}

impl Brain {
    pub(super) fn nether_wait_meal(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView) {
        let stage = &c.stages[c.index];
        let gap = &mut c.nether_meal;
        if !s.in_world
            || s.dead
            || !s.integrated
            || s.creative
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || stage.b("freshWorld") != Some(true)
            || !matches!(stage.s("goal"), Some("eyes" | "dragon" | "credits"))
        {
            *gap = Window::default();
            return;
        }
        let mut quiet = gap.clear(s, w);
        let previous = gap.departure.take();
        let available = c.phase == "endgame"
            && !c.awaiting
            && c.last.s("action") == Some("game.get_state")
            && matches!(
                c.last.get("next").and_then(|n| n.s("kind")),
                Some("fortress" | "pearls")
            )
            && c.last.s("strategy").is_none()
            && !c.barter.active()
            && !c.evade.active()
            && c.gold_pin.is_none()
            && !c.reclaim.active()
            && c.entry.is_none()
            && self.nav_task.is_none()
            && self.mission.is_none()
            && !self.combat.engaged()
            && self.combat.order.is_none()
            && !self.extra.busy()
            && !self.extra.paused
            && self.jobs.running().is_none()
            && self.clear.is_none()
            && !self.workshop.busy()
            && self.reflexes.active.is_none()
            && self.eat_job.is_none()
            && !s.screen_open
            && s.menu.is_none()
            && s.on_ground
            && !s.on_fire
            && s.hurt_time == 0
            && s.damage_taken == 0.
            && !s.in_lava
            && !s.in_water
            && s.vehicle.is_none()
            && s.vehicle_id.is_none()
            && s.players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && retreat_meal::dry(w, s.feet());
        if available
            && c.last.get("next").and_then(|n| n.s("kind")) == Some("pearls")
            && s.count("blaze_rod") + s.count("blaze_powder") > 0
            && self.combat.self_defense
            && self.combat.shield_enabled
            && self.combat.guard.is_none()
            && !s.inventory_pending
            && self.pending_inventory.is_empty()
            && self.pending_select.is_none()
            && self.pending_look.is_none()
            && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|n| n > 0)
            })
        {
            if !quiet && gap.flank.meal(s, w) {
                quiet = true;
            }
            if !quiet
                && s.blocking
                && s.entities
                    .iter()
                    .filter(|e| e.alive && e.short_kind() == "blaze")
                    .nth(1)
                    .is_some()
                && gap.bite.is_none()
                && self.eating.is_none()
                && let Some(input) = gap.flank.tick(s, w, c.endgame.hunted_spawner(w))
            {
                c.campaign_input = Some(input);
                c.next = s.millis.saturating_add(100);
                return;
            }
        }
        // A hunter can also be pinned before the first rod. Leave only
        // during a confirmed single-caster reload, starting from a raised
        // shield with a real meal available. Recheck the same shot, food
        // and dry escape direction every tick until reaching meal range.
        let objective = c.last.get("next").and_then(|n| n.s("kind"));
        let wounded_hunt = available && objective == Some("fortress")
            && s.health < 15. && s.food < 18 && gap.reload.is_some()
            && (s.blocking || previous.is_some_and(|(id, shot, _)| gap.reload == Some((id, shot))))
            && meal_slot(s).is_some();
        if available
            && !quiet
            && gap.bite.is_none()
            && (wounded_hunt || objective == Some("pearls") && s.count("gold_ingot") > 0
                && s.count("blaze_rod") + s.count("blaze_powder") > 0)
            && self.combat.self_defense
            && self.combat.shield_enabled
            && self.combat.guard.is_none()
            && self.eating.is_none()
            && !s.inventory_pending
            && self.pending_inventory.is_empty()
            && self.pending_select.is_none()
            && self.pending_look.is_none()
            && (!s.using_item || s.blocking)
            && s.food > 6
            && let Some((id, shot)) = gap.reload
            && let Some(e) = s.entity(id)
            && e.pos.distance_sqr(s.pos) >= if wounded_hunt { 16. } else { 36. }
            && let Some(dir) = Combat::leave_blaze_lane(
                s,
                w,
                e,
                previous
                    .filter(|&(i, t, _)| i == id && t == shot)
                    .map(|(_, _, dir)| dir),
            )
        {
            gap.departure = Some((id, shot, dir));
            c.campaign_input = Some(Controls {
                active: true,
                yaw: Some(crate::geom::yaw_of(dir)),
                pitch: Some(0.),
                forward: 1.,
                sprint: true,
                ..Controls::idle()
            });
            c.next = s.millis.saturating_add(100);
            if previous.is_none() {
                self.event("leave_blaze_lane", Json::obj().with("shotTick", shot));
            }
            return;
        }
        let idle = available && quiet && s.vel.horizontal_length() < 0.06;
        if let Some((start, clock, food)) = gap.bite {
            if s.food > food || !self.eating.is_some_and(|(t, f, _)| t == clock && f == food) {
                gap.bite = None;
            } else if !idle || s.tick.saturating_sub(start) > 45 {
                gap.bite = None;
                self.eating = None;
                let mut release = Controls::idle();
                self.combat.release_meal(s, &mut release);
                if self.pending_select.is_none() {
                    self.pending_select = release.select;
                }
                c.next = s.millis.saturating_add(100);
                self.event("nether_meal_interrupted", Json::obj().with("food", s.food));
            }
            return;
        }
        if !idle
            || s.food >= 18
            || s.health >= 18.
            || s.tick < gap.retry
            || s.inventory_pending
            || s.using_item && !s.blocking
            || self.eating.is_some()
            || !self.pending_inventory.is_empty()
            || self.pending_select.is_some()
            || self.pending_look.is_some()
            || gap.caster.is_some() && (!self.combat.self_defense || !self.combat.shield_enabled)
        {
            return;
        }
        if let Some(slot) = meal_slot(s) {
            self.stage_gap_meal(s, slot, "nether_wait_meal");
            gap.retry = s.tick.saturating_add(60);
            if self.eating.is_some() {
                gap.bite = Some((s.tick, s.millis, s.food));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item, OFFHAND};

    fn waiting(kind: &str) -> (Brain, Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut b = Brain::new("qa", "session".into());
        let mut s = sim.snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.health = 10.6;
        s.food = 17;
        s.saturation = 0.;
        s.millis = 10000;
        s.inventory[3] = Some(Item::new("cooked_beef", 12));
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        let args = Json::obj().with("goal", "eyes").with("freshWorld", true);
        let r = b.call("agent.campaign_start", &args, &s, &sim.world);
        assert_eq!(r.b("active"), Some(true), "{r}");
        let c = b.campaign.as_mut().unwrap();
        c.phase = "endgame";
        c.next = 30000;
        c.last = Json::obj()
            .with("action", "game.get_state")
            .with("next", Json::obj().with("kind", kind));
        (b, s, sim.world)
    }

    fn volley(b: &mut Brain, s: &mut Snapshot, w: &GridWorld, n: usize) {
        volley_at(b, s, w, n, 18.);
    }

    fn volley_at(b: &mut Brain, s: &mut Snapshot, w: &GridWorld, n: usize, distance: f64) {
        let caster = s.pos.add(Vec3::new(distance, 0., 0.));
        s.entities.push(EntityInfo {
            id: 41,
            alive: true,
            hostile: true,
            kind: "minecraft:blaze".into(),
            pos: caster,
            height: 1.8,
            ..Default::default()
        });
        for i in 0..n {
            s.tick = 100 + 6 * i as u64;
            s.entities.push(EntityInfo {
                id: 63 + i as i32,
                alive: true,
                kind: "minecraft:small_fireball".into(),
                pos: caster.add(Vec3::new(-1., 1.4, 0.)),
                vel: Vec3::new(-0.35, 0., 0.),
                ..Default::default()
            });
            b.campaign_tick(s, w);
            assert!(b.eating.is_none());
        }
        s.entities.truncate(1);
        s.tick = 137;
    }

    #[test]
    fn a_wounded_first_rod_hunter_can_leave_a_trench_for_a_meal_between_bursts() {
        for case in ["clear", "no_guard", "healthy", "no_meal", "partial", "blocked", "fresh_shot"] {
            let (mut b, mut s, mut w) = waiting("fortress");
            s.health = if case == "healthy" { 20. } else { 13.3 };
            s.food = 16;
            if case == "no_meal" { s.inventory[3] = None; }
            volley_at(&mut b, &mut s, &w, if case == "partial" { 2 } else { 3 }, 4.4);
            s.blocking = case != "no_guard";
            if case == "blocked" {
                for (x, z) in [(-1,0), (0,1), (0,-1)] {
                    w.set(s.feet().offset(x,-1,z), "lava");
                }
            }
            b.campaign_tick(&s, &w);
            let input = b.campaign.as_mut().unwrap().campaign_input.take();
            assert!(b.eating.is_none());
            if !matches!(case, "clear" | "fresh_shot") {
                assert!(input.is_none(), "{case}");
                continue;
            }
            let c = input.unwrap();
            assert!(c.sprint && c.forward > 0. && !c.use_hold && !c.attack_click);
            assert!(crate::geom::view_vector(c.yaw.unwrap(), 0.).x < -0.99);
            s.blocking = false;
            s.tick += 1;
            if case == "fresh_shot" {
                s.entities.push(EntityInfo { id: 100, alive: true, kind: "minecraft:small_fireball".into(),
                    pos: s.pos.add(Vec3::new(2., 1., 0.)), vel: Vec3::new(-0.4,0.,0.), ..Default::default() });
            }
            b.campaign_tick(&s, &w);
            let moving = b.campaign.as_mut().unwrap().campaign_input.take().is_some();
            assert_eq!(moving, case == "clear");
            if moving {
                s.tick += 36;
                s.pos.x -= 11.;
                b.campaign_tick(&s, &w);
                assert!(b.eating.is_some());
            }
        }
    }

    #[test]
    fn post_hunt_gold_carrier_withdraws_only_between_salvos_and_rechecks_the_lane() {
        for case in [
            "clear", "late", "partial", "new_shot", "lava", "screen", "no_gold", "fortress", "busy",
        ] {
            let (mut b, mut s, mut w) = waiting(if case == "fortress" {
                "fortress"
            } else {
                "pearls"
            });
            if case != "no_gold" {
                s.inventory[4] = Some(Item::new("gold_ingot", 1));
            }
            s.inventory[5] = Some(Item::new("blaze_rod", 1));
            volley_at(
                &mut b,
                &mut s,
                &w,
                if case == "partial" { 2 } else { 3 },
                7.4,
            );
            if case == "late" {
                s.tick = 163;
            }
            if case == "screen" {
                for y in 0..=1 {
                    w.set(s.feet().offset(3, y, 0), "stone");
                }
            }
            if case == "busy" {
                s.inventory_pending = true;
            }
            b.campaign_tick(&s, &w);
            let input = b.campaign.as_mut().unwrap().campaign_input.take();
            assert!(b.eating.is_none());
            if !matches!(case, "clear" | "new_shot" | "lava") {
                assert!(input.is_none(), "{case}");
                continue;
            }
            let input = input.unwrap();
            assert!(input.sprint && input.forward > 0. && !input.use_hold && !input.attack_click);
            assert!(crate::geom::view_vector(input.yaw.unwrap(), 0.).x < -0.99);
            s.tick += 1;
            if case == "new_shot" {
                s.entities.push(EntityInfo {
                    id: 101,
                    alive: true,
                    kind: "minecraft:small_fireball".into(),
                    pos: s.pos.add(Vec3::new(3., 1., 0.)),
                    vel: Vec3::new(-0.3, 0., 0.),
                    ..Default::default()
                });
            } else if case == "lava" {
                w.set(s.feet().offset(-1, -1, 0), "lava");
            } else {
                s.tick += 31;
                s.pos.x -= 8.;
            }
            b.campaign_tick(&s, &w);
            assert!(
                b.campaign.as_ref().unwrap().campaign_input.is_none(),
                "{case}"
            );
            assert_eq!(b.eating.is_some(), case == "clear", "{case}");
        }
    }

    #[test]
    fn covered_deck_regenerates_and_releases_food_on_changed_exposure() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for case in [
                "complete", "open", "low", "corner", "approach", "rise", "closer", "second",
                "shot", "shield", "hostile",
            ] {
                let (mut b, mut s, mut w) = waiting("fortress");
                let cell = |side| s.feet().offset(dx - side * dz, 0, dz + side * dx);
                for side in 0..=3 {
                    w.set(cell(side), "nether_gold_ore");
                    w.set(cell(side).up(), "nether_gold_ore");
                }
                let edge = cell(2);
                let forward = Vec3::new(dx as f64, 0., dz as f64);
                let lateral = Vec3::new(-dz as f64, 0., dx as f64);
                s.entities.push(EntityInfo {
                    id: 41,
                    alive: true,
                    hostile: true,
                    kind: "minecraft:blaze".into(),
                    pos: s.pos.add(forward.scale(5.1)).add(lateral.scale(7.35)),
                    height: 1.8,
                    ..Default::default()
                });
                b.campaign_tick(&s, &w);
                assert_eq!(b.eating, Some((s.millis, 17, Some(3))), "{case}");
                s.tick += 1;
                s.selected = 3;
                s.using_item = true;
                match case {
                    "complete" => {
                        s.food = 20;
                        s.tick += 32;
                    }
                    "open" => w.set(edge, "air"),
                    "low" => w.set(edge.up(), "air"),
                    "corner" => w.set(edge.up(), "nether_brick_fence"),
                    "approach" => s.entities[0].vel = forward.scale(-0.08),
                    "rise" => s.entities[0].pos.y += 1.,
                    "closer" => s.entities[0].pos = s.pos.add(forward.scale(6.)),
                    "second" => {
                        let mut other = s.entities[0].clone();
                        other.id = 42;
                        s.entities.push(other);
                    }
                    "shot" => s.entities.push(EntityInfo {
                        id: 92,
                        alive: true,
                        kind: "minecraft:small_fireball".into(),
                        pos: s.pos.add(forward),
                        ..Default::default()
                    }),
                    "shield" => s.inventory[OFFHAND] = None,
                    "hostile" => s.entities.push(EntityInfo {
                        id: 93,
                        alive: true,
                        hostile: true,
                        kind: "minecraft:wither_skeleton".into(),
                        pos: s.pos.add(lateral.scale(4.)),
                        ..Default::default()
                    }),
                    _ => unreachable!(),
                }
                if case == "complete" {
                    b.tick(&s, &w);
                } else {
                    b.campaign_tick(&s, &w);
                }
                assert!(b.eating.is_none(), "{case}");
                let kind = if case == "complete" {
                    "ate"
                } else {
                    "nether_meal_interrupted"
                };
                assert!(b.events.events.iter().any(|e| e.kind == kind), "{case}");
            }
        }
    }

    #[test]
    fn healing_requires_clear_gap_and_stops_immediately_on_new_contact() {
        for case in [
            "unknown",
            "partial",
            "fresh",
            "late",
            "no_shield",
            "close",
            "extra",
            "burn",
            "hit",
        ] {
            let (mut b, mut s, w) = waiting("fortress");
            volley(
                &mut b,
                &mut s,
                &w,
                match case {
                    "unknown" => 0,
                    "partial" => 2,
                    _ => 3,
                },
            );
            match case {
                "late" => s.tick = 178,
                "fresh" => s.tick = 118,
                "no_shield" => s.inventory[OFFHAND] = None,
                "close" => s.entities[0].pos.x = 10.,
                "extra" => {
                    let mut extra = s.entities[0].clone();
                    extra.id += 1;
                    s.entities.push(extra);
                }
                "burn" => s.on_fire = true,
                "hit" => s.hurt_time = 1,
                _ => {}
            }
            b.campaign_tick(&s, &w);
            assert!(b.eating.is_none(), "{case}");
        }
        let (mut b, mut s, w) = waiting("fortress");
        volley(&mut b, &mut s, &w, 3);
        s.blocking = true;
        b.campaign_tick(&s, &w);
        assert_eq!(b.eating, Some((s.millis, 17, Some(3))));
        s.blocking = false;
        s.using_item = true;
        s.selected = 3;
        s.tick += 1;
        s.entities.push(EntityInfo {
            id: 79,
            alive: true,
            kind: "minecraft:small_fireball".into(),
            pos: s.pos.add(Vec3::new(6., 1., 0.)),
            ..Default::default()
        });
        b.campaign_tick(&s, &w);
        assert!(b.eating.is_none());
        assert_ne!(b.pending_select, None);
        assert_eq!(s.count("cooked_beef"), 12);
    }

    #[test]
    fn wounded_returner_keeps_only_a_confirmed_reload_behind_fortress_buttresses() {
        for case in [
            "receipt",
            "open",
            "partial",
            "lost_wall",
            "shot",
            "close",
            "duplicate",
        ] {
            let (mut b, mut s, mut w) = waiting("pearls");
            s.health = 4.9;
            s.food = 16;
            let at = s.feet();
            for x in -6..=0 {
                for y in 0..=5 {
                    w.set(at.offset(x, y, 26), "basalt");
                }
            }
            for x in 1..=6 {
                for y in 0..=5 {
                    w.set(at.offset(x, y, 32), "basalt");
                }
            }
            let near = Vec3::new(6., 4., 18.6);
            for (id, d) in [
                (71, near),
                (60, Vec3::new(0.5, 0., 37.3)),
                (100, Vec3::new(4.1, 2., 42.7)),
            ] {
                s.entities.push(EntityInfo {
                    id,
                    alive: true,
                    hostile: true,
                    kind: "minecraft:blaze".into(),
                    pos: s.pos.add(d),
                    height: 1.8,
                    ..Default::default()
                });
            }
            if case == "duplicate" {
                s.entities[1].pos = s.pos.add(near);
            }
            if case == "open" {
                w.set(at.offset(0, 1, 26), "air");
            }
            if case == "close" {
                s.entities[2].pos = s.pos.add(Vec3::new(5., 0., 12.));
            }
            for i in 0..if case == "partial" { 2 } else { 3 } {
                s.tick = 100 + 6 * i;
                s.entities.push(EntityInfo {
                    id: 121 + i as i32,
                    alive: true,
                    kind: "minecraft:small_fireball".into(),
                    pos: s.pos.add(near).add(Vec3::new(0., 1., -1.)),
                    vel: Vec3::new(-0.15, 0., -0.3),
                    ..Default::default()
                });
                b.campaign_tick(&s, &w);
                assert!(b.eating.is_none());
                s.entities.pop();
            }
            s.tick = 164;
            b.campaign_tick(&s, &w);
            if matches!(case, "open" | "partial" | "close" | "duplicate") {
                assert!(b.eating.is_none(), "{case}");
                continue;
            }
            assert_eq!(b.eating, Some((s.millis, 16, Some(3))), "{case}");
            s.selected = 3;
            s.using_item = true;
            s.tick += 1;
            if case == "receipt" {
                // The far blaze crosses the seam. Neither buttress alone
                // blocks the entire body at every intermediate position.
                for step in 1..=32 {
                    s.entities[1].pos.x = s.pos.x + 0.5 + 0.07 * step as f64;
                    b.campaign_tick(&s, &w);
                    assert!(b.eating.is_some(), "step {step}");
                    s.tick += 1;
                }
                s.food = 20;
                b.tick(&s, &w);
                assert!(b.events.events.iter().any(|e| e.kind == "ate"));
            } else {
                if case == "shot" {
                    s.entities.push(EntityInfo {
                        id: 207,
                        alive: true,
                        kind: "minecraft:small_fireball".into(),
                        pos: s.pos.add(Vec3::new(2., 1., 5.)),
                        ..Default::default()
                    });
                } else {
                    w.set(at.offset(0, 1, 26), "air");
                }
                b.campaign_tick(&s, &w);
                assert!(
                    b.events
                        .events
                        .iter()
                        .any(|e| e.kind == "nether_meal_interrupted")
                );
            }
            assert!(b.eating.is_none());
        }
    }

    #[test]
    fn quiet_pearls_wait_leaves_food_receipt_to_the_normal_controller() {
        let (mut b, mut s, w) = waiting("pearls");
        b.campaign_tick(&s, &w);
        assert_eq!(b.eating, Some((s.millis, 17, Some(3))));
        s.food = 20;
        s.tick += 33;
        b.tick(&s, &w);
        assert!(b.eating.is_none());
        assert!(b.events.events.iter().any(|e| e.kind == "ate"));
    }

    #[test]
    fn a_burn_retreat_replans_only_uncommitted_supply_walks() {
        for (kind, strategy, burn, cancel) in [
            ("pearls", None, true, true),
            ("fortress", None, true, true),
            ("fortress", None, false, false),
            ("return", None, true, false),
            ("pearls", Some("return_for_food"), true, false),
        ] {
            let (mut b, mut s, w) = waiting(kind);
            s.on_fire = true;
            b.combat.state = if burn { "burn_retreat" } else { "burn_guard" };
            let c = b.campaign.as_mut().unwrap();
            c.last.set("action", "baritone.goto");
            if let Some(tag) = strategy {
                c.last.set("strategy", tag);
            }
            b.nav.start(
                Goal::Block(s.feet().offset(4, 0, 0)),
                NavSettings::default(),
            );
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), cancel, "{kind} {strategy:?} {burn}");
            assert!(b.eating.is_none());
        }
    }
}
