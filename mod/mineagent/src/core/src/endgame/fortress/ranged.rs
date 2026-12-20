//! A stationary, finite bow engagement with a verified route to the drop.
use super::*;
use crate::snapshot::EntityInfo;
pub(crate) const HUNT_BOW: &str = "fortress-bow-";

pub(crate) fn kit(s: &Snapshot) -> Option<(usize, u8)> {
    let bow = (0..36).find(|&i| {
        s.item(i).is_some_and(|v| {
            v.short() == "bow" && v.count > 0 && v.durability_left().is_none_or(|d| d > 2)
        })
    })?;
    let melee = |i: &crate::snapshot::Item| {
        i.count > 0
            && i.durability_left().is_none_or(|d| d > 1)
            && (i.short().ends_with("_sword")
                || matches!(
                    i.short(),
                    "stone_axe" | "copper_axe" | "iron_axe" | "diamond_axe" | "netherite_axe"
                ))
    };
    if !s.inventory.iter().take(36).flatten().any(melee) {
        return None;
    }
    let guard = (0..9u8)
        .find(|&i| s.item(i as usize).is_some_and(melee))
        .or_else(|| {
            (0..9u8).find(|&i| {
                s.item(i as usize)
                    .is_none_or(|it| it.short().ends_with("_pickaxe"))
            })
        })?;
    if s.count("arrow") == 0
        || s.count("tipped_arrow") > 0
        || s.count("spectral_arrow") > 0
        || s.offhand_cooldown
        || !s.offhand().is_some_and(|it| {
            it.short() == "shield" && it.count > 0 && it.durability_left().is_none_or(|d| d > 8)
        })
    {
        return None;
    }
    Some((bow, guard))
}

fn landing(w: &dyn BlockView, at: Vec3) -> Option<BlockPos> {
    for depth in 0..=5 {
        let p = at.block().offset(0, -depth, 0);
        if !dry(w, p) {
            if !w.block(p).is_some_and(|b| b.is_air()) {
                return None;
            }
            continue;
        }
        return (protected_deck(w, p)
            && w.block(p.down())
                .is_some_and(|b| b.full() && !b.falls && !b.unsafe_floor))
        .then_some(p);
    }
    None
}

// An active spawner often sits on one brick above the deck. A rod
// resting on it is within a standing player's item pickup box from
// an adjacent deck tile. Never ask A* to jump onto a two-high plinth.
// Require the entire ring for a dry exit whichever way the mob recoils.
fn plinth(w: &dyn BlockView, top: BlockPos) -> bool {
    let base = top.down().down();
    w.block(top.down())
        .is_some_and(|b| b.id == "spawner" && b.full())
        && dry(w, top)
        && w.block(base)
            .is_some_and(|b| b.id == "nether_bricks" && b.full())
        && masonry(w, base.down())
        && (-1..=1).all(|x| {
            (-1..=1).all(|z| {
                let q = base.offset(x, 0, z);
                x == 0 && z == 0
                    || dry(w, q)
                        && protected_deck(w, q)
                        && w.block(q.down())
                            .is_some_and(|b| b.full() && !b.unsafe_floor)
                        && w.block(q.up().up()).is_some_and(|b| b.is_air())
            })
        })
}

fn approach(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
    checked_leg(s, w, p, false, |route| {
        route.moves.len() <= 18
            && route.moves.iter().all(|m| {
                protected_deck(w, m.to)
                    && m.from.y.abs_diff(m.to.y) <= 1
                    && !near_piglin(s, m.to, false)
            })
    })
}

// A dead blaze can drift out over lava while the rod comes to rest
// on the very last brick. Keep the player's route one row further in.
// Hunt supplies a confirmed death and a fresh, local item only.
pub(in crate::endgame) fn on_lava_rim(w: &dyn BlockView, drop: Vec3) -> bool {
    let at = drop.block();
    drop.is_finite()
        && dry(w, at)
        && masonry(w, at.down())
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .any(|(x, z)| w.block(at.offset(x, -1, z)).is_some_and(|b| b.is_lava()))
}

pub(in crate::endgame) fn rim_pickup(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Option<Step> {
    if !on_lava_rim(w, drop)
        || !s.integrated
        || !s.in_world
        || s.creative
        || s.dead
        || !s.on_ground
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.health <= 10.
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.vehicle.is_some()
        || s.gliding
        || s.dimension.trim_start_matches("minecraft:") != "the_nether"
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !s.player_uuid.eq_ignore_ascii_case(id))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.fuse_lit
                        || e.targeting_me
                        || e.hostile
                            && (e.pos.distance_sqr(s.pos) < 100.
                                || e.pos.distance_sqr(drop) < 100.))
        })
        || !s.inventory.iter().take(36).any(|it| {
            it.as_ref()
                .is_none_or(|i| i.short() == "blaze_rod" && i.count < 64)
        })
    {
        return None;
    }
    let at = drop.block();
    if drop.y - at.y as f64 > 0.15 {
        return Some(observe());
    }
    let mut options = Vec::new();
    for x in -1..=1 {
        for z in -1..=1 {
            let q = at.offset(x, 0, z);
            let d = q.bottom_center().sub(drop);
            if q != at
                && d.x.abs() <= 1.22
                && d.z.abs() <= 1.22
                && dry(w, q)
                && protected_deck(w, q)
                && !piglin_exposure(s, q)
                && w.block(q.down())
                    .is_some_and(|b| b.full() && !b.unsafe_floor)
                && !on_lava_rim(w, q.bottom_center())
                && crate::combat::line_of_sight(
                    w,
                    q.bottom_center().add(Vec3::new(0., 0.65, 0.)),
                    drop.add(Vec3::new(0., 0.1, 0.)),
                )
            {
                options.push(q);
            }
        }
    }
    options.sort_by_key(|q| q.dist_sqr(s.feet()));
    for q in options {
        if q == s.feet() && (s.pos.x - drop.x).abs() < 1.3 && (s.pos.z - drop.z).abs() < 1.3 {
            return Some(observe());
        }
        if let Some(step) = approach(s, w, q) {
            return Some(step);
        }
    }
    None
}

pub(in crate::endgame) fn top_pickup(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Option<Step> {
    if !drop.is_finite()
        || !plinth(w, drop.block())
        || !s.on_ground
        || s.health <= 10.
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.dimension.trim_start_matches("minecraft:") != "the_nether"
        || s.entities.iter().any(|e| {
            e.alive
                && (e.is_player || e.hostile || e.fuse_lit || e.targeting_me)
                && (e.pos.distance_sqr(s.pos) < 64. || e.pos.distance_sqr(drop) < 64.)
        })
    {
        return None;
    }
    if drop.y - drop.y.floor() > 0.15 {
        return Some(observe());
    }
    adjacent_step(s, w, drop)
}

// Pre-shot callers have already excluded other hostiles in the lane.
// Actual pickup must pass the separate post-kill threat check above.
fn adjacent_step(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Option<Step> {
    let base = drop.block().down().down();
    let mut sides = [
        base.offset(1, 0, 0),
        base.offset(-1, 0, 0),
        base.offset(0, 0, 1),
        base.offset(0, 0, -1),
    ];
    sides.sort_by_key(|q| q.dist_sqr(s.feet()));
    for q in sides
        .into_iter()
        .filter(|q| {
            let delta = q.bottom_center().sub(drop);
            delta.x.abs() <= 1.15 && delta.z.abs() <= 1.15 && !piglin_exposure(s, *q)
        })
        .take(2)
    {
        if q == s.feet() && (s.pos.x - drop.x).abs() < 1.3 && (s.pos.z - drop.z).abs() < 1.3 {
            return Some(observe());
        }
        if let Some(step) = approach(s, w, q) {
            return Some(step);
        }
    }
    None
}

fn ready(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    e.vel.horizontal_length() <= 0.20 && e.vel.y.abs() <= 0.4 && can_watch(s, w, e)
}

// A moving blaze can be watched behind a shield. Drawing or releasing
// still needs the stricter speed bounds and the full recoil lane.
pub(crate) fn can_watch(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    if s.dimension.trim_start_matches("minecraft:") != "the_nether"
        || !s.in_world
        || !s.integrated
        || s.dead
        || s.creative
        || s.screen_open
        || s.menu.is_some()
        || s.inventory_pending
        || s.on_fire
        || s.in_water
        || s.in_lava
        || !s.pos.is_finite()
        || !s.on_ground
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.gliding
        || s.health < 18.
        || s.food < 16
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || e.short_kind() != "blaze"
        || !s.automatic_threat(e)
        || e.uuid.is_empty()
        || e.health == Some(0.)
        || !(0.5..=0.8).contains(&e.width)
        || !(1.6..=2.).contains(&e.height)
        || !e.pos.is_finite()
        || !e.vel.is_finite()
        || !(6.5..=21.).contains(&s.pos.distance(e.pos))
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !s.player_uuid.eq_ignore_ascii_case(id))
        || s.entities.iter().any(|o| {
            o.id != e.id
                && o.alive
                && (o.is_player
                    || o.short_kind() == "player"
                    || o.tamed
                    || o.custom_named
                    || o.fuse_lit
                    || o.targeting_me && o.short_kind() != "small_fireball"
                    || (o.hostile && o.short_kind() != "small_fireball"
                        || matches!(o.short_kind(), "piglin" | "zombified_piglin" | "enderman"))
                        && (o.pos.distance_sqr(s.pos) < 24. * 24.
                            || o.pos.distance_sqr(e.pos) < 24. * 24.))
        })
        || !dry(w, s.feet())
        || !protected_deck(w, s.feet())
        || ![(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| dry(w, s.feet().offset(x, 0, z)))
        || !sight(w, s.eye(), e.eye(), None)
    {
        return false;
    }
    true
}

// Hits in the fortress pushed hovering blazes more than three blocks
// on a single arrow. Aiming at dry feet alone can strand a wounded mob
// over a lava trench. Keep this check pathfinder-free for combat ticks.
fn recoil_lane(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<(Vec3, BlockPos, bool)> {
    if !s.pos.is_finite() || !e.pos.is_finite() || !e.vel.is_finite() {
        return None;
    }
    let prediction = e
        .pos
        .add(e.vel.horizontal().scale(s.eye().distance(e.pos) / 3.));
    let target = landing(w, prediction)?;
    let dir = prediction.sub(s.pos).horizontal().normalize();
    let elevated = plinth(w, target);
    let deck = if elevated {
        target.down().down()
    } else {
        target
    };
    if landing(w, e.pos).is_none()
        || ![1., 2., 3., 4.].into_iter().all(|d| {
            landing(w, prediction.add(dir.scale(d)))
                .is_some_and(|p| p == target || p.y.abs_diff(deck.y) <= 1)
        })
    {
        return None;
    }
    Some((prediction, target, elevated))
}

pub(crate) fn recoil_clear(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    recoil_lane(s, w, e).is_some()
}

pub(crate) fn route(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo, full: bool) -> bool {
    if !ready(s, w, e) {
        return false;
    }
    let Some((prediction, target, elevated)) = recoil_lane(s, w, e) else {
        return false;
    };
    if !full {
        return true;
    }
    if elevated {
        adjacent_step(s, w, Vec3::new(prediction.x, target.y as f64, prediction.z)).is_some()
    } else {
        approach(s, w, target).is_some()
    }
}

fn clear_for_volley(s: &Snapshot) -> bool {
    !s.entities
        .iter()
        .any(|o| o.alive && matches!(o.short_kind(), "small_fireball" | "arrow" | "fireball"))
        && s.inventory.iter().take(36).any(|it| {
            it.as_ref()
                .is_none_or(|i| i.short() == "blaze_rod" && i.count < 64)
        })
}

pub(in crate::endgame) struct VolleyStart {
    uuid: String,
    id: i32,
    tick: u64,
    arrows: u32,
    health: f32,
}

impl Endgame {
    // Do not blacklist a wounded blaze for 30 seconds just because
    // knockback has made the previous angle unsafe. Consume the evidence
    // once and authorize only a normal, independently validated flank.
    pub(in crate::endgame) fn flank_after_hit(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        old: &Hunt,
    ) -> Option<Step> {
        let prior = self.blaze_volley.take()?;
        let e = s.entity_by_uuid(&old.uuid)?;
        if old.uuid != prior.uuid
            || e.id != prior.id
            || old.confirmed_death
            || s.tick.checked_sub(prior.tick)? > 185
            || !(1..=3).contains(&prior.arrows.checked_sub(s.count("arrow"))?)
            || !e.health.is_some_and(|hp| hp > 0. && hp < prior.health)
            || s.count("blaze_rod") != old.stock
            || kit(s).is_none()
            || s.using_item && !s.blocking
            || !clear_for_volley(s)
        {
            return None;
        }
        let step = self.ranged_flank(s, w, e)?;
        self.next_blaze_bow = s.tick.saturating_add(5);
        Some(step)
    }

    pub(in crate::endgame) fn bow_hunt(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        // Campaign marks the new leg as blaze_intercept, preventing
        // repeated interruption of a flank during the same walk.
        self.bow_acquire(s, w)
    }

    pub(in crate::endgame) fn bow_acquire(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<Step> {
        if s.tick < self.next_blaze_bow || s.using_item && !s.blocking || kit(s).is_none() {
            return None;
        }
        let e = s
            .entities
            .iter()
            .filter(|e| e.alive && e.short_kind() == "blaze")
            .min_by(|a, b| {
                a.pos
                    .distance_sqr(s.pos)
                    .total_cmp(&b.pos.distance_sqr(s.pos))
            })?;
        if e.pos.distance_sqr(s.pos) < 6.5 * 6.5
            || self
                .cooldown
                .as_ref()
                .is_some_and(|(uuid, t)| uuid == &e.uuid && s.tick < *t)
            || !clear_for_volley(s)
        {
            return None;
        }
        self.next_blaze_bow = s.tick.saturating_add(5);
        if !route(s, w, e, true) || crate::combat::blaze_aim(s, e, w).is_none() {
            return self.ranged_flank(s, w, e);
        }
        let (tool, args) = fight(s, "blaze", Some(&e.uuid), None)?;
        let step = (
            tool,
            args.with("seconds", 9)
                .with("allowAerial", false)
                .with("requestId", format!("{HUNT_BOW}{}-{}", e.id, s.millis)),
        );
        self.record_hunt(s, "blaze", &step)?;
        self.arm_blaze(s, w, &step);
        self.blaze_volley = e.health.map(|health| VolleyStart {
            uuid: e.uuid.clone(),
            id: e.id,
            tick: s.tick,
            arrows: s.count("arrow"),
            health,
        });
        self.next_blaze_bow = s.tick.saturating_add(200);
        Some(step)
    }
    // A shot straight down a bridge can send the rod into lava even
    // when the blaze itself is safely over brick. Find an oblique angle
    // *before* leaving our bank. This only authorizes a walk. The next
    // handoff must reacquire and recheck the shot from actual feet.
    fn ranged_flank(&mut self, s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<Step> {
        if !ready(s, w, e)
            || e.vel.horizontal_length() > 0.05
            || s.vel.horizontal_length() > 0.18
            || recoil_clear(s, w, e)
        {
            return None;
        }
        let top = landing(w, e.pos)?;
        let target = if plinth(w, top) {
            top.down().down()
        } else {
            top
        };
        if target.y != s.feet().y || !masonry(w, target.down()) {
            return None;
        }
        if self
            .blaze_flank
            .as_ref()
            .is_none_or(|(id, _, _)| id != &e.uuid)
        {
            self.blaze_flank = Some((e.uuid.clone(), 0, 0));
        }
        let (_, next, walks) = self.blaze_flank.as_mut()?;
        if s.tick < *next || *walks >= 2 {
            return None;
        }
        *next = s.tick.saturating_add(80);
        let mut options = Vec::new();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for (run, side) in (6..=8).flat_map(|r| (-4..=4).map(move |side| (r, side))) {
                let p = target.offset(run * x - side * z, 0, run * z + side * x);
                let gap = p.bottom_center().distance_sqr(e.pos);
                if !(6.6 * 6.6..=10. * 10.).contains(&gap)
                    // A diagonal walk can exceed 18 blocks in 18 steps.
                    // The actual path below still has a hard move limit.
                    || p.dist_sqr(s.feet()) > 20 * 20
                    || self.visited.iter().any(|q| q.dist_sqr(p) < 4)
                    || !masonry(w, p.down())
                    || !dry(w, p)
                {
                    continue;
                }
                // Prefer the original standoff when the bridge is wide enough.
                options.push(((p.dist_sqr(target) < 64, p.dist_sqr(s.feet())), p));
            }
        }
        options.sort_unstable();
        let mut preview = s.clone();
        preview.vel = Vec3::new(0., 0., 0.);
        let mut probes = 0;
        for (_, p) in options {
            preview.pos = p.bottom_center();
            if !route(&preview, w, e, false) || crate::combat::blaze_aim(&preview, e, w).is_none() {
                continue;
            }
            if probes >= 3 {
                break;
            }
            probes += 1;
            if !route(&preview, w, e, true) {
                continue;
            }
            if let Some(step) = checked_leg(s, w, p, false, |path| {
                path.moves.len() <= 18
                    && path.moves.iter().all(|m| {
                        m.to.y == p.y
                            && protected_deck(w, m.to)
                            && !near_piglin(s, m.to, false)
                            && m.to.bottom_center().distance_sqr(e.pos) >= 6. * 6.
                            && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                                .into_iter()
                                .all(|(x, z)| dry(w, m.to.offset(x, 0, z)))
                    })
            }) {
                *walks += 1;
                self.visit(p);
                return Some(step);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Brain;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{Item, OFFHAND};

    fn field() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.tick = 100;
        sim.give(0, "stone_axe", 1);
        sim.give(1, "bow", 1);
        sim.give(2, "arrow", 12);
        sim.give(OFFHAND, "shield", 1);
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.integrated = true;
        s.entities.push(EntityInfo {
            id: 41,
            uuid: "41".into(),
            kind: "minecraft:blaze".into(),
            width: 0.6,
            height: 1.8,
            alive: true,
            hostile: true,
            pos: Vec3::new(0.5, 66., 15.5),
            health: Some(20.),
            ..Default::default()
        });
        (s, sim.world)
    }
    fn advance(s: &mut Snapshot) {
        s.tick += 1;
        s.millis += 50;
    }

    fn dispatch(s: &Snapshot, w: &GridWorld) -> (Brain, Endgame) {
        let mut policy = Endgame::default();
        let (tool, args) = policy
            .next(s, w, &Json::obj().with("kind", "fortress"))
            .unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
        let mut b = Brain::new("trial", "archery".into());
        let result = b.call(&tool, &args, s, w);
        assert!(result.s("error").is_none(), "{result:?}");
        (b, policy)
    }
    fn drawing() -> (Brain, Endgame, Snapshot, GridWorld) {
        let (mut s, w) = field();
        let (mut b, policy) = dispatch(&s, &w);
        let equip = b.tick(&s, &w);
        assert_eq!(equip.select, Some(1));
        s.selected = 1;
        advance(&mut s);
        let aim = b.tick(&s, &w);
        assert!(!aim.use_hold);
        s.yaw = aim.yaw.unwrap();
        s.pitch = aim.pitch.unwrap();
        advance(&mut s);
        assert!(b.tick(&s, &w).use_hold);
        s.using_item = true;
        (b, policy, s, w)
    }

    #[test]
    fn supported_cage_has_an_adjacent_pickup_route_before_and_after_the_shot() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let (mut s, mut w) = field();
            let feet = s.feet();
            let pos = |x, z| feet.offset(dx * z + dz * x, 0, dz * z - dx * x);
            let base = pos(-2, 11);
            for x in -6..=6 {
                for z in 2..=15 {
                    w.set(pos(x, z).down(), "nether_bricks");
                    w.set(pos(x, z).offset(0, 6, 0), "nether_bricks");
                }
            }
            for x in -6..=0 {
                for z in 16..=19 {
                    w.set(pos(x, z).down(), "lava");
                }
            }
            w.set(base, "nether_bricks");
            w.set(base.up(), "spawner");
            let item = base.up().up().bottom_center().add(Vec3::new(
                0.28 * dz as f64,
                0.,
                -0.28 * dx as f64,
            ));
            s.entities[0].pos = item.add(Vec3::new(0., 2.19, 0.));
            let mut near_trench = w.clone();
            for x in -6..=0 {
                for z in 14..=15 {
                    near_trench.set(pos(x, z).down(), "lava");
                }
            }
            assert!(!recoil_clear(&s, &near_trench, &s.entities[0]));
            assert!(
                approach(&s, &w, item.block()).is_none(),
                "no direct two-block leap"
            );
            let mut policy = Endgame::default();
            let (tool, args) = policy.intercept_blaze(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
            s.entities[0].alive = false;
            s.entities[0].health = Some(0.);
            s.entities.push(EntityInfo {
                id: 89,
                kind: "minecraft:item".into(),
                alive: true,
                pos: item,
                ..Default::default()
            });
            let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "baritone.goto");
            let q = BlockPos::new(
                args.i("x").unwrap() as i32,
                args.i("y").unwrap() as i32,
                args.i("z").unwrap() as i32,
            );
            assert_eq!(q.dist_sqr(base), 1);
            assert_eq!(q.y, base.y);
            assert_eq!(args.b("allowBreak"), Some(false));
            s.entities[0].alive = true;
            s.entities[0].health = Some(20.);
            w.set(base.offset(dx, -1, dz), "lava");
            assert!(!route(&s, &w, &s.entities[0], true));
            assert!(top_pickup(&s, &w, item).is_none());
        }
    }

    #[test]
    fn stationary_rim_blaze_gets_a_checked_side_angle_before_shooting() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = field();
            let origin = s.feet();
            let tile = |across: i32, along: i32| {
                origin.offset(across * dz + along * dx, 0, along * dz - across * dx)
            };
            // Narrow brick deck, a fire trench behind the blaze, and a raised cage.
            for across in -4..=9 {
                for along in -10..=1 {
                    w.set(tile(across, along).down(), "nether_bricks");
                }
                for along in 2..=5 {
                    w.set(tile(across, along).down(), "lava");
                }
            }
            w.set(tile(1, -1), "nether_bricks");
            w.set(tile(1, -1).up(), "spawner");
            s.pos = tile(-2, -16).bottom_center();
            s.entities[0].pos =
                origin
                    .bottom_center()
                    .add(Vec3::new(0.45 * dx as f64, 0., 0.45 * dz as f64));
            s.using_item = true;
            s.blocking = true;
            let mut policy = Endgame::default();
            assert!(!route(&s, &w, &s.entities[0], true));
            let (tool, args) = policy.bow_acquire(&s, &w).expect("oblique dry firing line");
            assert_eq!(tool, "baritone.goto");
            for k in ["allowBreak", "allowPlace", "allowParkour", "allowSprint"] {
                assert_eq!(args.b(k), Some(false));
            }
            let dest = BlockPos::new(
                args.i("x").unwrap() as i32,
                args.i("y").unwrap() as i32,
                args.i("z").unwrap() as i32,
            );
            assert!(dest.dist_sqr(origin) >= 64);
            assert!(policy.hunt.is_none());
            s.tick += 25;
            assert!(
                policy.bow_acquire(&s, &w).is_none(),
                "unchanged origin throttled"
            );
            let mut blocked = w.clone();
            for k in -24..=24 {
                blocked.set(tile(k, -12).down(), "lava");
            }
            assert!(Endgame::default().bow_acquire(&s, &blocked).is_none());
            s.pos = dest.bottom_center();
            s.tick += 40;
            assert!(route(&s, &w, &s.entities[0], true));
            let mut breached = w.clone();
            breached.set(origin.down(), "lava");
            assert!(Endgame::default().bow_acquire(&s, &breached).is_none());
            let (tool, args) = policy.bow_acquire(&s, &w).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
        }
    }

    #[test]
    fn moving_survey_can_use_a_short_side_lane_on_a_narrow_bank() {
        let (mut s, mut w) = field();
        for x in -6..=6 {
            for z in 9..=20 {
                w.set(BlockPos::new(x, 63, z), "nether_bricks");
            }
            for z in 21..=24 {
                w.set(BlockPos::new(x, 63, z), "lava");
            }
        }
        s.pos = Vec3::new(5.5, 64., 12.5);
        s.vel = Vec3::new(0., 0., 0.12);
        s.entities[0].pos = Vec3::new(-1.17, 64.2, 19.56);
        let mut policy = Endgame::default();
        assert!(!recoil_clear(&s, &w, &s.entities[0]));
        let (tool, args) = policy
            .intercept_blaze(&s, &w)
            .expect("find a protected bank");
        assert_eq!(tool, "baritone.goto");
        s.pos = BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        )
        .bottom_center();
        s.vel = Vec3::new(0., 0., 0.);
        s.tick += 50;
        assert!(s.pos.distance(s.entities[0].pos) < 8.);
        assert!(route(&s, &w, &s.entities[0], true));
        let (tool, args) = policy.intercept_blaze(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
    }

    #[test]
    fn walking_survey_can_intercept_a_new_blaze_beyond_melee_range() {
        let (s, w) = field();
        let mut policy = Endgame::default();
        let (tool, args) = policy.intercept_blaze(&s, &w).unwrap();
        assert_eq!(tool, "combat.start_entity");
        assert_eq!(args.s("uuid"), Some("41"));
        assert!(args.s("requestId").unwrap().starts_with(HUNT_BOW));
        assert!(policy.intercept_blaze(&s, &w).is_none());
    }

    #[test]
    fn fortress_dispatch_observes_arrow_consumption_then_routes_to_actual_drop() {
        let (mut b, mut policy, mut s, w) = drawing();
        for i in 1..=22 {
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.use_hold, i < 22);
            assert!(c.select.is_none() && !c.jump && c.forward == 0. && c.strafe == 0.);
        }
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
        s.using_item = false;
        s.inventory[2].as_mut().unwrap().count -= 1;
        for _ in 0..2 {
            advance(&mut s);
            b.tick(&s, &w);
            assert_eq!(b.combat.status_json().i("rangedReleases"), Some(1));
        }
        s.entities[0].alive = false;
        s.entities[0].health = Some(0.);
        policy.observe(&s, &w);
        s.entities.push(EntityInfo {
            id: 89,
            kind: "minecraft:item".into(),
            alive: true,
            pos: Vec3::new(0.5, 64., 15.5),
            ..Default::default()
        });
        let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("z"), Some(15));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
    }

    #[test]
    fn fresh_rod_on_last_brick_is_collected_from_one_row_inside_the_deck() {
        for (dx, dz) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
            let (mut s, mut w) = field();
            s.entities.clear();
            let at = s.feet().offset(dx * 16, 0, dz * 16);
            for i in -5..=5 {
                w.set(at.offset(i * dz, -1, i * dx), "nether_bricks");
                w.set(at.offset(i * dz + dx, -1, i * dx + dz), "lava");
            }
            let drop = at.bottom_center().add(Vec3::new(
                dx as f64 * 0.167 - dz as f64 * 0.405,
                0.,
                dz as f64 * 0.167 - dx as f64 * 0.405,
            ));
            assert!(nether_leg(&s, &w, at, false).is_none());
            s.entities.push(EntityInfo {
                id: 89,
                kind: "item".into(),
                pos: drop,
                alive: true,
                ..Default::default()
            });
            let mut h = Hunt {
                kind: "blaze",
                uuid: "41".into(),
                dimension: s.dimension.clone(),
                at: drop,
                seen: s.tick - 21,
                old_drops: vec![89],
                stock: 0,
                pickup_attempts: 0,
                confirmed_death: true,
            };
            assert!(h.pickup(&s, &w).is_none());
            h.old_drops.clear();
            h.confirmed_death = false;
            assert!(h.pickup(&s, &w).is_none());
            h.confirmed_death = true;
            let (tool, args) = h.pickup(&s, &w).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let q = BlockPos::new(
                args.i("x").unwrap() as i32,
                at.y,
                args.i("z").unwrap() as i32,
            );
            assert_eq!((at.x - q.x) * dx + (at.z - q.z) * dz, 1);
            s.pos = q.bottom_center();
            assert_eq!(h.pickup(&s, &w).unwrap().0, "game.get_state");
            s.entities.push(EntityInfo {
                id: 20,
                kind: "blaze".into(),
                hostile: true,
                alive: true,
                pos: drop,
                ..Default::default()
            });
            assert!(rim_pickup(&s, &w, drop).is_none());
            s.entities.pop();
            w.set(at.down(), "lava");
            assert!(rim_pickup(&s, &w, drop).is_none());
        }
    }

    #[test]
    fn confirmed_shot_guards_through_recoil_then_rechecks_the_firing_lane() {
        for outcome in ["settled", "moving", "threat"] {
            let (mut b, _, mut s, w) = drawing();
            for _ in 1..=22 {
                advance(&mut s);
                b.tick(&s, &w);
            }
            s.using_item = false;
            s.inventory[2].as_mut().unwrap().count -= 1;
            s.entities[0].health = Some(12.);
            s.entities[0].vel = Vec3::new(0., 0.3, 0.32);
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.select, Some(0));
            assert!(!c.use_hold);
            s.selected = 0;
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert!(c.use_hold && c.pitch == Some(-75.));
            if outcome == "settled" {
                s.entities[0].vel = Vec3::new(0., 0., 0.);
            }
            if outcome == "threat" {
                s.entities.push(EntityInfo {
                    id: 91,
                    kind: "piglin_brute".into(),
                    alive: true,
                    hostile: true,
                    pos: s.pos,
                    ..Default::default()
                });
                advance(&mut s);
                b.tick(&s, &w);
                assert!(b.combat.order.is_none());
                continue;
            }
            for _ in 3..26 {
                advance(&mut s);
                let c = b.tick(&s, &w);
                assert!(c.select.is_none() && !c.attack_click && c.forward == 0. && c.strafe == 0.);
            }
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.select, (outcome == "settled").then_some(1));
            assert_eq!(b.combat.order.is_some(), outcome == "settled");
        }
    }

    #[test]
    fn a_wounded_blaze_at_the_rim_permits_only_a_rechecked_flank() {
        for case in [
            "hit",
            "miss",
            "no_spend",
            "other",
            "expired",
            "projectile",
            "threat",
        ] {
            let (mut s, mut w) = field();
            for x in -4..=9 {
                for z in 6..=17 {
                    w.set(BlockPos::new(x, 63, z), "nether_bricks");
                }
                for z in 18..=21 {
                    w.set(BlockPos::new(x, 63, z), "lava");
                }
            }
            s.pos = Vec3::new(-1.5, 64., 0.5);
            s.entities[0].pos = Vec3::new(0.5, 64., 12.5);
            let mut policy = Endgame::default();
            assert_eq!(policy.bow_acquire(&s, &w).unwrap().0, "combat.start_entity");
            s.tick += if case == "expired" { 186 } else { 55 };
            s.entities[0].pos = Vec3::new(0.5, 64., 16.95);
            if case != "miss" {
                s.entities[0].health = Some(12.);
            }
            if case != "no_spend" {
                s.inventory[2].as_mut().unwrap().count -= 1;
            }
            if case == "other" {
                s.entities[0].id += 1;
            }
            if case == "projectile" || case == "threat" {
                s.entities.push(EntityInfo {
                    id: 90,
                    kind: if case == "threat" {
                        "piglin_brute"
                    } else {
                        "small_fireball"
                    }
                    .into(),
                    pos: s.pos,
                    hostile: true,
                    alive: true,
                    ..Default::default()
                });
            }
            assert!(!recoil_clear(&s, &w, &s.entities[0]));
            if case == "hit" {
                let (tool, args) = policy.acquire(&s, &w, "blaze").unwrap();
                assert_eq!(tool, "baritone.goto");
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
                assert!(policy.hunt.is_none() && policy.cooldown.is_none());
            } else {
                let old = policy.hunt.take().unwrap();
                assert!(policy.flank_after_hit(&s, &w, &old).is_none(), "{case}");
                assert!(policy.blaze_volley.is_none());
            }
        }
    }

    #[test]
    fn unverified_release_never_counts_or_starts_another_draw() {
        let (mut b, _, mut s, w) = drawing();
        for i in 1..=31 {
            advance(&mut s);
            let c = b.tick(&s, &w);
            if i >= 22 {
                assert!(!c.use_hold);
                s.using_item = false;
            }
        }
        assert!(b.combat.order.is_none());
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
    }

    #[test]
    fn blocked_drop_or_changed_identity_cancels_draw_by_switching_stacks() {
        for case in 0..4 {
            let (mut b, _, mut s, mut w) = drawing();
            match case {
                0 => s.entities[0].id = 49,
                1 => w.set(BlockPos::new(0, 63, 15), "lava"),
                2 => s.entities.push(EntityInfo {
                    id: 42,
                    alive: true,
                    tamed: true,
                    pos: Vec3::new(0.5, 65., 6.5),
                    ..Default::default()
                }),
                _ => {
                    b.combat.stop(true, "interrupted");
                    s.entities.clear();
                }
            }
            advance(&mut s);
            let c = b.tick(&s, &w);
            assert_eq!(c.select, Some(0), "case {case}");
            assert!(!c.use_hold && !c.attack_click);
            assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
        }
    }

    #[test]
    fn projectile_interrupts_draw_and_raises_offhand_behind_axe() {
        let (mut b, _, mut s, w) = drawing();
        s.entities.push(EntityInfo {
            id: 99,
            kind: "minecraft:small_fireball".into(),
            alive: true,
            pos: Vec3::new(0.5, 65., 5.5),
            vel: Vec3::new(0., 0., -0.5),
            ..Default::default()
        });
        advance(&mut s);
        let c = b.tick(&s, &w);
        assert_eq!(c.select, Some(0));
        assert!(!c.use_hold);
        advance(&mut s);
        s.entities.pop();
        s.selected = 0;
        s.using_item = false;
        let c = b.tick(&s, &w);
        assert!(c.use_hold && c.select.is_none() && c.pitch == Some(-75.));
        assert_eq!(b.combat.status_json().i("rangedReleases"), Some(0));
    }

    #[test]
    fn no_volley_over_trench_or_with_uncertain_equipment_or_collateral() {
        for case in 0..9 {
            let (mut s, mut w) = field();
            match case {
                0 => {
                    for x in -25..=25 {
                        w.set(BlockPos::new(x, 63, 8), "lava");
                    }
                }
                1 => s.inventory[2] = None,
                2 => s.inventory[OFFHAND] = None,
                3 => s.entities[0].custom_named = true,
                4 => s.entities[0].pos.y = 71.,
                5 => s.inventory[0] = Some(Item::new("wooden_axe", 1)),
                6 => s.inventory[3] = Some(Item::new("tipped_arrow", 1)),
                7 => s.food = 14,
                _ => s.integrated = false,
            }
            assert!(Endgame::default().bow_hunt(&s, &w).is_none(), "case {case}");
        }
    }

    #[test]
    fn bow_staged_from_pack_does_not_replace_guard() {
        let (mut s, w) = field();
        s.inventory.swap(1, 10);
        let (mut b, mut policy) = dispatch(&s, &w);
        let c = b.tick(&s, &w);
        assert!(c.select.is_some_and(|i| i != 0) && c.inventory.len() == 1 && !c.use_hold);
        advance(&mut s);
        assert!(policy.bow_hunt(&s, &w).is_none());
    }
}
