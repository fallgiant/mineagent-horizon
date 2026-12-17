//! Between jobs, use an already reachable ordinary bed. No path, terrain
//! edits or inventory operations. Bed use can also set the respawn point.
use crate::blocks::{BlockView, Fluid};
use crate::geom::{Aabb, BlockPos, Vec3, look_angles};
use crate::json::Json;
use crate::snapshot::{Controls, Crosshair, Snapshot};

#[derive(Default, Clone, Copy, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Aiming,
    Waiting,
    Sleeping,
    Waking,
    Morning,
    Refused,
}

#[derive(Default)]
pub(super) struct Rest {
    phase: Phase,
    head: Option<BlockPos>,
    started: u64,
    wake_until: u64,
    retry: u64,
    attempts: u32,
    clicks: u32,
    sleeps: u32,
    mornings: u32,
    refusals: u32,
}

fn solo(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && !s.creative
        && s.health > 0.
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

fn floor(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
}

fn free(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.passable()
            && !b.climbable
            && b.fluid == Fluid::None
            && !matches!(b.id.as_str(), "nether_portal" | "end_portal")
    })
}

// Match Horizon's bounds against entity boxes, including monsters behind
// walls and on other floors. Apply the same exclusion at the foot as well.
fn safe(s: &Snapshot, w: &dyn BlockView, halves: [BlockPos; 2]) -> bool {
    let mut exit = false;
    for p in halves {
        if !floor(w, p) || !free(w, p.up()) {
            return false;
        }
        let center = p.bottom_center();
        let radius = Vec3::new(8., 5., 8.);
        let danger = Aabb::new(center.sub(radius), center.add(radius));
        for e in s.entities.iter().filter(|e| e.alive) {
            if !e.pos.is_finite()
                || e.aabb().intersects(&Aabb::block(p))
                || e.aabb().intersects(&Aabb::block(p.up()))
                || (e.hostile
                    || e.fuse_lit
                    || e.targeting_me
                    || matches!(
                        e.short_kind(),
                        "arrow" | "trident" | "fireball" | "small_fireball"
                    ))
                    && e.aabb().intersects(&danger)
            {
                return false;
            }
        }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let q = p.offset(dx, 0, dz);
            if halves.contains(&q) {
                continue;
            }
            if [q.down(), q, q.up()].into_iter().any(|at| {
                w.block(at)
                    .is_none_or(|b| b.dangerous || b.unsafe_floor || b.fluid != Fluid::None)
            }) {
                return false;
            }
            exit |= floor(w, q) && free(w, q) && free(w, q.up());
        }
    }
    exit
}

fn half(w: &dyn BlockView, p: BlockPos) -> Option<(String, bool, (i32, i32))> {
    let id = w.block(p)?.id;
    // Straw beds in 26.3 break on waking and have different sleep rules.
    if !id.ends_with("_bed") || id == "straw_bed" {
        return None;
    }
    let state = w.state_string(p)?;
    let (name, props) = state.strip_suffix(']')?.split_once('[')?;
    if name.strip_prefix("minecraft:").unwrap_or(name) != id {
        return None;
    }
    let prop = |key: &str| {
        props
            .split(',')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(k, v)| (k.trim() == key).then_some(v.trim()))
    };
    if prop("occupied")? != "false" {
        return None;
    }
    let head = match prop("part")? {
        "head" => true,
        "foot" => false,
        _ => return None,
    };
    let facing = match prop("facing")? {
        "east" => (1, 0),
        "west" => (-1, 0),
        "north" => (0, -1),
        "south" => (0, 1),
        _ => return None,
    };
    Some((id, head, facing))
}

pub(super) fn target(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<BlockPos> {
    let d = p.bottom_center().sub(s.pos);
    if d.x.abs() > 3.
        || d.z.abs() > 3.
        || d.y.abs() > 2.
        || s.eye().distance(p.center()) > s.block_reach.min(4.5)
    {
        return None;
    }
    let (id, head, (x, z)) = half(w, p)?;
    let other = if head {
        p.offset(-x, 0, -z)
    } else {
        p.offset(x, 0, z)
    };
    if half(w, other)? != (id, !head, (x, z))
        || !safe(s, w, [p, other])
        || !crate::clear_area::visible_target(w, s.eye(), p)
    {
        return None;
    }
    Some(if head { p } else { other })
}

impl Rest {
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with(
                "status",
                match self.phase {
                    Phase::Idle => "idle",
                    Phase::Aiming => "aiming",
                    Phase::Waiting => "waiting",
                    Phase::Sleeping => "sleeping",
                    Phase::Waking => "waking",
                    Phase::Morning => "morning",
                    Phase::Refused => "refused",
                },
            )
            .with("head", self.head.map(BlockPos::arr))
            .with("clicks", self.clicks)
            .with("sleeps", self.sleeps)
            .with("mornings", self.mornings)
            .with("refusals", self.refusals)
    }

    fn refuse(&mut self, s: &Snapshot) {
        self.phase = Phase::Refused;
        self.refusals += 1;
        self.retry = s.tick.saturating_add(100);
    }

    // Called even when the sleep screen, another job or a reflex owns input.
    pub(super) fn observe(&mut self, s: &Snapshot) {
        if !solo(s) || s.tick < self.started {
            self.phase = Phase::Idle;
            self.head = None;
            self.retry = 0;
            self.started = 0;
            return;
        }
        let elapsed = s.tick - self.started;
        match self.phase {
            Phase::Aiming if elapsed > 8 => self.refuse(s),
            Phase::Waiting if elapsed > 20 => self.refuse(s),
            Phase::Waiting if s.sleeping_head.is_some() && s.day_time.is_some() => {
                if s.sleeping_head == self.head {
                    self.phase = Phase::Sleeping;
                    self.sleeps += 1;
                } else {
                    self.refuse(s);
                }
            }
            Phase::Sleeping | Phase::Waking if elapsed > 240 => self.refuse(s),
            Phase::Waking if s.tick > self.wake_until => self.refuse(s),
            Phase::Sleeping | Phase::Waking if s.day_time.is_some() => {
                if s.sleeping_head.is_none()
                    && s.day_time.is_some_and(|t| t < 1000)
                    && s.can_sleep_now == Some(false)
                {
                    self.phase = Phase::Morning;
                    self.mornings += 1;
                    // Let the server send the standing pose and updated position
                    // before a workshop job aims from the previous bed pose.
                    self.wake_until = s.tick.saturating_add(10);
                } else if s.sleeping_head.is_none() {
                    // In the integrated world the player frame can wake
                    // before the level clock advances. Bound that skew from
                    // the first awake observation, never from the latest.
                    if self.phase == Phase::Sleeping {
                        self.phase = Phase::Waking;
                        self.wake_until = s.tick.saturating_add(8);
                    }
                } else if s.sleeping_head != self.head || self.phase == Phase::Waking {
                    self.refuse(s);
                }
            }
            _ => {}
        }
        if s.day_time.is_some_and(|t| t < 12000) && s.can_sleep_now == Some(false) {
            self.attempts = 0;
        }
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let settling = self.phase == Phase::Morning && s.tick < self.wake_until;
        if !solo(s)
            || s.screen_open
            || s.menu.is_some()
            || s.sleeping_head.is_some()
            || !s.on_ground
            || s.in_water
            || s.eye_in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.sneaking
            || s.using_item
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.food <= 6
            || s.health < 8.
            || !s.block_reach.is_finite()
            || s.block_reach <= 0.
            || !settling
                && (!s.day_time.is_some_and(|t| (12000..24000).contains(&t))
                    || s.can_sleep_now != Some(true))
            || s.tick < self.retry
            || !floor(w, s.feet())
        {
            return None;
        }
        let idle = Controls {
            active: true,
            ..Default::default()
        };
        if settling || matches!(self.phase, Phase::Waiting | Phase::Waking) {
            return (!s.entities.iter().any(|e| {
                e.alive
                    && (e.targeting_me
                        || e.fuse_lit
                        || e.hostile && e.pos.distance_sqr(s.pos) < 144.)
            }))
            .then_some(idle);
        }
        if self.phase == Phase::Sleeping {
            return None;
        }
        if self.phase != Phase::Aiming {
            if self.attempts >= 3 {
                return None;
            }
            let mut nearest = None;
            for x in -3..=3 {
                for z in -3..=3 {
                    for y in -2..=2 {
                        let p = s.feet().offset(x, y, z);
                        let d = s.eye().distance_sqr(p.center());
                        if nearest.is_none_or(|(best, _, _)| d < best)
                            && let Some(head) = target(s, w, p)
                        {
                            nearest = Some((d, p, head));
                        }
                    }
                }
            }
            let Some((_, p, head)) = nearest else {
                self.retry = s.tick.saturating_add(20);
                return None;
            };
            self.head = Some(head);
            self.phase = Phase::Aiming;
            self.started = s.tick;
            self.attempts += 1;
            let (yaw, pitch) = look_angles(s.eye(), p.center());
            return Some(Controls {
                yaw: Some(yaw),
                pitch: Some(pitch),
                ..idle
            });
        }
        if s.tick == self.started {
            return Some(idle);
        }
        if let Some(Crosshair::Block { pos, .. }) = &s.crosshair
            && target(s, w, *pos).is_some_and(|head| Some(head) == self.head)
        {
            self.clicks += 1;
            self.started = s.tick;
            self.phase = Phase::Waiting;
            return Some(Controls {
                use_click: true,
                ..idle
            });
        }
        if s.tick - self.started >= 3 {
            self.refuse(s);
            return None;
        }
        Some(idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;

    const FOOT: &str = "minecraft:red_bed[facing=east,occupied=false,part=foot]";
    const HEAD: &str = "minecraft:red_bed[part=head,facing=east,occupied=false]";

    fn fixture() -> (Snapshot, GridWorld, BlockPos, BlockPos) {
        let mut w = GridWorld::flat();
        let foot = BlockPos::new(2, 64, 0);
        let head = foot.offset(1, 0, 0);
        w.set(foot, FOOT);
        w.set(head, HEAD);
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.block_reach = 4.5;
        s.day_time = Some(18000);
        s.can_sleep_now = Some(true);
        s.crosshair = Some(Crosshair::Block {
            pos: foot,
            face: [0, 1, 0],
        });
        (s, w, foot, head)
    }

    fn click(r: &mut Rest, s: &mut Snapshot, w: &GridWorld) {
        r.observe(s);
        let aim = r.tick(s, w).unwrap();
        assert!(aim.yaw.is_some() && aim.pitch.is_some() && !aim.use_click && !aim.moving());
        s.tick += 1;
        r.observe(s);
        let cmd = r.tick(s, w).unwrap();
        assert!(
            cmd.use_click
                && !cmd.attack_click
                && !cmd.attack_hold
                && !cmd.moving()
                && cmd.inventory.is_empty()
        );
        assert!(!r.tick(s, w).unwrap().use_click);
    }

    #[test]
    fn sleep_is_confirmed_at_the_head_then_awake_in_daylight() {
        let (mut s, w, _, head) = fixture();
        let mut r = Rest::default();
        click(&mut r, &mut s, &w);
        assert_eq!(r.report().s("status"), Some("waiting"));
        s.screen_open = true;
        s.tick += 2;
        s.sleeping_head = Some(head);
        r.observe(&s);
        assert_eq!(r.report().s("status"), Some("sleeping"));
        assert!(r.tick(&s, &w).is_none());
        s.tick += 95;
        s.day_time = None;
        s.sleeping_head = None;
        r.observe(&s);
        assert_eq!(r.report().i("mornings"), Some(0));
        s.tick += 5;
        s.day_time = Some(2);
        s.can_sleep_now = Some(false);
        s.screen_open = false;
        r.observe(&s);
        r.observe(&s);
        assert_eq!(r.report().s("status"), Some("morning"));
        assert_eq!((r.clicks, r.sleeps, r.mornings, r.refusals), (1, 1, 1, 0));
        assert!(r.tick(&s, &w).is_some_and(|c| !c.use_click && !c.moving()));
        s.tick += 10;
        r.observe(&s);
        assert!(r.tick(&s, &w).is_none());
    }

    #[test]
    fn player_wake_can_precede_the_level_clock_without_reclicking() {
        let (mut s, w, _, head) = fixture();
        let mut r = Rest::default();
        s.tick = 150;
        click(&mut r, &mut s, &w);
        s.tick = 153;
        s.sleeping_head = Some(head);
        r.observe(&s);
        s.sleeping_head = None;
        for tick in 252..256 {
            s.tick = tick;
            s.day_time = Some(18126);
            r.observe(&s);
            assert_eq!(r.report().s("status"), Some("waking"));
            assert_eq!(
                r.tick(&s, &w).unwrap(),
                Controls {
                    active: true,
                    ..Default::default()
                }
            );
        }
        s.tick = 256;
        s.day_time = Some(5);
        s.can_sleep_now = Some(false);
        r.observe(&s);
        assert_eq!(r.report().s("status"), Some("morning"));
        assert_eq!((r.clicks, r.sleeps, r.mornings, r.refusals), (1, 1, 1, 0));
    }

    #[test]
    fn persistent_night_or_missing_clock_after_wake_expires_before_late_dawn() {
        for missing in [false, true] {
            let (mut s, w, _, head) = fixture();
            let mut r = Rest::default();
            click(&mut r, &mut s, &w);
            s.tick += 2;
            s.sleeping_head = Some(head);
            r.observe(&s);
            s.sleeping_head = None;
            s.tick += 50;
            r.observe(&s);
            if missing {
                s.day_time = None;
            }
            for _ in 0..9 {
                s.tick += 1;
                r.observe(&s);
                assert!(!r.tick(&s, &w).is_some_and(|c| c.use_click));
            }
            s.day_time = Some(3);
            s.can_sleep_now = Some(false);
            s.tick += 1;
            r.observe(&s);
            assert_eq!((r.clicks, r.sleeps, r.mornings, r.refusals), (1, 1, 0, 1));
        }
    }

    #[test]
    fn never_infer_sleep_from_daylight_or_a_different_bed() {
        for seen in [None, Some(BlockPos::new(8, 64, 2))] {
            let (mut s, w, _, _) = fixture();
            let mut r = Rest::default();
            click(&mut r, &mut s, &w);
            s.tick += 2;
            s.sleeping_head = seen;
            r.observe(&s);
            s.tick += 100;
            s.sleeping_head = None;
            s.can_sleep_now = Some(false);
            s.day_time = Some(5);
            r.observe(&s);
            assert_eq!((r.sleeps, r.mornings, r.refusals), (0, 0, 1));
        }
    }

    #[test]
    fn damaged_occupied_obstructed_or_consumable_bed_is_skipped() {
        let (s, w, foot, head) = fixture();
        for (at, id) in [
            (head, "air"),
            (foot, "air"),
            (head, "red_bed[part=head,facing=west,occupied=false]"),
            (head, "blue_bed[part=head,facing=east,occupied=false]"),
            (foot, "red_bed[part=foot,facing=east]"),
            (head, "red_bed[part=head,facing=east,occupied=true]"),
            (foot, "red_bed[part=foot,facing=east,occupied=true]"),
            (head.up(), "stone"),
            (foot.up(), "stone"),
            (head.down(), "air"),
            (foot.down(), "gravel"),
            (head.offset(0, 0, 1), "lava"),
            (foot.offset(-1, 1, 0), "stone"),
        ] {
            let mut altered = w.clone();
            altered.set(at, id);
            assert!(Rest::default().tick(&s, &altered).is_none(), "{at:?} {id}");
        }
        let mut straw = w.clone();
        straw.set(head, &HEAD.replace("red", "straw"));
        straw.set(foot, &FOOT.replace("red", "straw"));
        assert!(Rest::default().tick(&s, &straw).is_none());
    }

    #[test]
    fn hidden_monsters_at_either_end_players_and_occupants_block_rest() {
        let (mut s, mut w, foot, head) = fixture();
        w.set(head.offset(0, 0, 2), "stone");
        w.set(head.offset(0, 1, 2), "stone");
        for (p, dx) in [(head, 8.2), (foot, -8.2)] {
            let pos = p.bottom_center().add(Vec3::new(dx, -6.5, 7.9));
            s.entities = vec![EntityInfo {
                alive: true,
                hostile: true,
                pos,
                width: 0.6,
                height: 1.8,
                ..Default::default()
            }];
            assert!(Rest::default().tick(&s, &w).is_none());
        }
        s.entities = vec![EntityInfo {
            alive: true,
            kind: "villager".into(),
            pos: head.center(),
            ..Default::default()
        }];
        assert!(Rest::default().tick(&s, &w).is_none());
        s.entities.clear();
        s.players.push(("other".into(), "Other".into()));
        assert!(Rest::default().tick(&s, &w).is_none());
    }

    #[test]
    fn recheck_after_aim_and_bound_failed_clicks() {
        let (mut s, w, _, head) = fixture();
        let mut r = Rest::default();
        assert!(!r.tick(&s, &w).unwrap().use_click);
        let mut broken = w.clone();
        broken.set(head, "air");
        s.tick += 1;
        assert!(!r.tick(&s, &broken).unwrap().use_click);
        s.crosshair = Some(Crosshair::Entity { id: 1 });
        s.tick += 2;
        assert!(r.tick(&s, &w).is_none());
        assert_eq!(r.clicks, 0);
        let (mut s, w, _, _) = fixture();
        let mut r = Rest::default();
        for _ in 0..3 {
            click(&mut r, &mut s, &w);
            s.tick += 21;
            r.observe(&s);
            assert!(r.tick(&s, &w).is_none());
            s.tick += 100;
        }
        assert!(r.tick(&s, &w).is_none());
        assert_eq!((r.clicks, r.refusals), (3, 3));
    }

    #[test]
    fn only_on_dry_ground_at_verified_overworld_night_in_reach() {
        let (s, w, _, _) = fixture();
        for n in 0..9 {
            let mut bad = s.clone();
            match n {
                0 => bad.dimension = "minecraft:the_nether".into(),
                1 => bad.dimension = "minecraft:the_end".into(),
                2 => bad.can_sleep_now = None,
                3 => bad.day_time = None,
                4 => bad.in_water = true,
                5 => bad.hurt_time = 1,
                6 => bad.day_time = Some(6000),
                7 => bad.block_reach = 1.,
                _ => bad.pos.x -= 2.,
            }
            assert!(Rest::default().tick(&bad, &w).is_none(), "{n}");
        }
    }
}
