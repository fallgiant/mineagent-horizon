//! A personal Overworld checkpoint beside a lit portal. No server spawn
//! access. Remember the actual approach across death, never Nether coordinates.
use super::{
    bed_supply::{self, BedSupply, Step},
    rest,
};
use crate::blocks::BlockView;
use crate::geom::{BlockPos, look_angles};
use crate::json::Json;
use crate::path::{
    Goal, PathContext,
    executor::{NavSettings, Navigator},
};
use crate::snapshot::{Controls, Crosshair, Snapshot};

#[derive(Default)]
pub(super) struct Camp {
    portal: Option<BlockPos>,
    stance: Option<BlockPos>,
    supply: BedSupply,
    started: Option<u64>,
    aim: Option<u64>,
    click: Option<u64>,
    acknowledged: bool,
    slept: bool,
    returning: bool,
    near_bed: bool,
    nav: Navigator,
    until: u64,
    retry: u64,
    status: Option<&'static str>,
}

fn allowed(s: &Snapshot, stage: &Json) -> bool {
    stage.s("goal") == Some("credits")
        && stage.b("freshWorld") == Some(true)
        && stage.b("portalCamp") == Some(true)
        && stage.b("allowPlace") != Some(false)
        && s.integrated
        && s.in_world
        && !s.creative
        && !s.dead
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

fn idle() -> Step {
    Step::Input(Controls {
        active: true,
        ..Default::default()
    })
}

impl Camp {
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("status", self.status.unwrap_or("idle"))
            .with("portal", self.portal.map(BlockPos::arr))
            .with("approach", self.stance.map(BlockPos::arr))
            .with("supply", self.supply.report())
            .with("clicked", self.click.is_some())
            .with("spawnMessage", self.acknowledged)
            .with("slept", self.slept)
            .with("respawnNearBed", self.near_bed)
            .with("returnPending", self.returning)
    }

    pub(super) fn begin(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        next: &Json,
    ) -> Option<Step> {
        if self.portal.is_some()
            || !allowed(s, stage)
            || !bed_supply::safe(s)
            || next.s("kind") != Some("enter_portal")
            || s.sneaking
            || s.day_time.is_none()
            || s.can_sleep_now.is_none()
        {
            return None;
        }
        let [x, y, z] = next.get("observedAt")?.as_array()?.as_slice() else {
            return None;
        };
        let portal = BlockPos::new(
            x.as_i64()?.try_into().ok()?,
            y.as_i64()?.try_into().ok()?,
            z.as_i64()?.try_into().ok()?,
        );
        if portal.dist_sqr(s.feet()) > 36
            || w.block(portal)?.id != "nether_portal"
            || [s.feet(), s.feet().up()]
                .into_iter()
                .any(|p| w.block(p).is_none_or(|b| !b.is_air()))
        {
            return None;
        }
        self.portal = Some(portal);
        self.stance = Some(s.feet());
        self.started = Some(s.tick);
        self.status = Some("preparing");
        self.tick(s, w, stage)
    }

    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if self.started.is_none() {
            return;
        }
        self.supply.observe(s, w);
        if let Some(click) = self.click
            && s.tick > click
            && s.tick - click <= 20
        {
            // Vanilla emits the message only on a changed point. Neither a
            // use input nor a daytime sleep refusal is proof of a spawn.
            self.acknowledged |= s.chat.iter().any(|line| {
                line.system
                    && line.sender_uuid.is_none()
                    && matches!(
                        line.text.trim(),
                        "Respawn point set" | "block.minecraft.set_spawn"
                    )
            });
            self.slept |= s.sleeping_head.is_some() && s.sleeping_head == self.supply.owned_head();
        }
    }

    pub(super) fn death(&mut self, s: &Snapshot) {
        self.started = None;
        self.nav.stop();
        self.returning = self.portal.is_some()
            && s.integrated
            && s.dead
            && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether");
        if self.returning {
            self.status = Some("lost_in_nether");
            self.near_bed = false;
            self.retry = 0;
        }
    }

    pub(super) fn revived(&mut self, s: &Snapshot) {
        if self.returning && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld") {
            self.near_bed = self.click.is_some()
                && self
                    .supply
                    .owned_head()
                    .is_some_and(|h| h.dist_sqr(s.feet()) <= 9);
            self.status = Some("rebuilding");
        }
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Step> {
        if self.started.is_none() && !self.returning {
            return None;
        }
        if !allowed(s, stage) {
            self.started = None;
            self.nav.stop();
            return None;
        }
        if self.returning {
            return self.return_step(s, w).map(Step::Input);
        }
        let start = self.started?;
        let step = self.prepare(s, w, stage, start);
        if step.is_none() {
            self.started = None;
            self.status = Some(if self.acknowledged {
                "spawn_message"
            } else if self.slept {
                "slept"
            } else if self.click.is_some() {
                "unconfirmed"
            } else {
                "skipped"
            });
        }
        step
    }

    fn prepare(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        start: u64,
    ) -> Option<Step> {
        if s.tick < start
            || s.tick - start > 300
            || !bed_supply::safe(s)
            || s.sneaking
            || self.stance != Some(s.feet())
            || w.block(self.portal?)?.id != "nether_portal"
        {
            return None;
        }
        if let Some(click) = self.click {
            return (!self.acknowledged && !self.slept && s.tick.saturating_sub(click) < 12)
                .then(idle);
        }
        let Some(head) = self.supply.owned_head() else {
            // Do not turn a convenience stop into a search for supplies.
            // Use only a carried bed or one complete, reserve-checked recipe.
            return self.supply.checkpoint(s, w, stage);
        };
        let aimed = *self.aim.get_or_insert(s.tick);
        if s.tick.saturating_sub(aimed) > 6 {
            return None;
        }
        if s.tick > aimed
            && let Some(Crosshair::Block { pos, .. }) = &s.crosshair
            && rest::target(s, w, *pos) == Some(head)
        {
            self.click = Some(s.tick);
            self.status = Some("used");
            return Some(Step::Input(Controls {
                active: true,
                use_click: true,
                ..Default::default()
            }));
        }
        let target = [
            head,
            head.offset(-1, 0, 0),
            head.offset(1, 0, 0),
            head.offset(0, 0, 1),
            head.offset(0, 0, -1),
        ]
        .into_iter()
        .filter(|p| rest::target(s, w, *p) == Some(head))
        .min_by_key(|p| p.dist_sqr(s.feet()))?;
        let (yaw, pitch) = look_angles(s.eye(), target.center());
        Some(Step::Input(Controls {
            active: true,
            yaw: Some(yaw),
            pitch: Some(pitch),
            ..Default::default()
        }))
    }

    // Reacquire the original lit frame only after rebuilding basic protection.
    // Reaching scan range hands off to the normal preparation checks; this
    // controller never walks into the aperture, uses blocks or assumes drops.
    fn return_step(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let gate = self.portal?;
        let stance = self.stance?;
        if !self.nav.active() && (s.millis < self.retry || !s.on_ground) {
            return None;
        }
        if s.health < 16.
            || s.food < 16
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.vehicle.is_some()
            || s.gliding
            || s.count("shield") == 0
            || s.count("iron_chestplate") == 0
            || !s.inventory.iter().flatten().any(|i| {
                i.count > 0
                    && i.short().ends_with("_pickaxe")
                    && i.durability_left().is_none_or(|v| v > 10)
            })
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 256.
            })
        {
            self.nav.stop();
            return None;
        }
        if s.feet().dist_sqr(stance) > 96 * 96
            || w.block(gate).is_none_or(|b| b.id != "nether_portal")
        {
            self.nav.stop();
            self.retry = s.millis + 2500;
            return None;
        }
        if s.on_ground && s.feet().dist_sqr(gate) <= 36 {
            self.nav.stop();
            self.returning = false;
            self.status = Some("reacquired");
            return None;
        }
        if !self.nav.active() {
            self.retry = s.millis + 5000;
            let mut ctx = PathContext::new(w, &|_| None);
            ctx.allow_break = false;
            ctx.allow_place = false;
            ctx.allow_water = false;
            ctx.allow_parkour = false;
            ctx.max_fall = 1;
            let plan = crate::path::plan(&ctx, s.feet(), &Goal::Block(stance), 1536);
            if !plan.complete
                || plan.moves.is_empty()
                || plan.moves.len() > 112
                || !plan.moves.iter().all(|m| safe(w, m))
            {
                return None;
            }
            self.nav.start(
                Goal::Block(stance),
                NavSettings {
                    allow_break: false,
                    allow_place: false,
                    allow_water: false,
                    allow_parkour: false,
                    allow_sprint: false,
                    max_fall: 1,
                    avoid_hostiles: true,
                    ..Default::default()
                },
            );
            self.nav.moves = plan.moves;
            self.nav.segment_complete = true;
            self.until = s.millis + 45000;
            self.status = Some("returning");
        }
        if s.millis < self.until
            && self.nav.replans == 0
            && self
                .nav
                .moves
                .get(self.nav.index)
                .is_some_and(|m| safe(w, m))
        {
            let c = self.nav.tick(s, w);
            if self.nav.active() && self.nav.replans == 0 {
                return Some(c);
            }
        }
        self.nav.stop();
        self.returning = false;
        self.status = Some("route_lost");
        None
    }
}

fn safe(w: &dyn BlockView, m: &crate::path::Move) -> bool {
    super::super::reclaim::safe_step(w, m)
        && [m.to, m.to.up()].into_iter().all(|p| {
            w.block(p)
                .is_some_and(|b| !matches!(b.id.as_str(), "nether_portal" | "end_portal"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Vec3;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{ChatLine, Item};

    fn setup() -> (Snapshot, GridWorld, Json, Json) {
        let mut w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:overworld".into();
        s.day_time = Some(3200);
        s.can_sleep_now = Some(false);
        s.block_reach = 4.5;
        s.inventory[0] = Some(Item::new("red_bed", 1));
        let portal = s.feet().offset(0, 0, -4);
        w.set(portal, "nether_portal");
        let stage = Json::obj()
            .with("goal", "credits")
            .with("freshWorld", true)
            .with("portalCamp", true);
        let next = Json::obj()
            .with("kind", "enter_portal")
            .with("observedAt", portal.arr());
        (s, w, stage, next)
    }

    #[test]
    fn no_setup_in_shared_or_nonfresh_worlds_without_consent_or_spares() {
        let (mut s, w, stage, next) = setup();
        for invalid in [
            stage.clone().with("goal", "dragon"),
            stage.clone().with("freshWorld", false),
            stage.clone().with("portalCamp", false),
            stage.clone().with("allowPlace", false),
        ] {
            assert!(Camp::default().begin(&s, &w, &invalid, &next).is_none());
        }
        s.integrated = false;
        assert!(Camp::default().begin(&s, &w, &stage, &next).is_none());
        s.integrated = true;
        s.players.push(("other".into(), "other".into()));
        assert!(Camp::default().begin(&s, &w, &stage, &next).is_none());
        s.players.clear();
        s.inventory[1] = Some(Item::new("blaze_rod", 1));
        assert!(Camp::default().begin(&s, &w, &stage, &next).is_none());
        s.inventory.fill(None);
        let mut c = Camp::default();
        assert!(c.begin(&s, &w, &stage, &next).is_none());
        assert!(c.started.is_none());
        assert!(c.portal.is_some());
    }

    #[test]
    fn daylight_spawn_requires_our_server_confirmed_bed_and_real_message() {
        let (mut s, mut w, stage, next) = setup();
        let mut c = Camp::default();
        let foot = s.feet().offset(2, 0, 0);
        let head = foot.offset(1, 0, 0);
        s.crosshair = Some(Crosshair::Block {
            pos: foot.down(),
            face: crate::interact::UP,
        });
        let Some(Step::Input(aim)) = c.begin(&s, &w, &stage, &next) else {
            panic!()
        };
        assert!(!aim.use_click);
        s.yaw = aim.yaw.unwrap();
        s.tick += 1;
        assert!(matches!(c.tick(&s,&w,&stage),Some(Step::Input(v)) if v.use_click));
        s.tick += 1;
        let first = "minecraft:red_bed[facing=east,occupied=false,part=foot]";
        w.set(foot, first);
        s.block_updates = vec![(foot, first.into())];
        s.inventory[0] = None;
        c.observe(&s, &w);
        assert!(matches!(c.tick(&s,&w,&stage),Some(Step::Input(v)) if !v.use_click));
        s.tick += 1;
        w.set(head, "red_bed[facing=east,part=head,occupied=false]");
        c.observe(&s, &w);
        assert!(
            matches!(c.tick(&s,&w,&stage),Some(Step::Input(v)) if !v.use_click && v.yaw.is_some())
        );
        s.tick += 1;
        s.crosshair = Some(Crosshair::Block {
            pos: foot,
            face: crate::interact::UP,
        });
        assert!(matches!(c.tick(&s,&w,&stage),Some(Step::Input(v)) if v.use_click && !v.moving()));
        s.tick += 1;
        s.chat.push(ChatLine {
            sender_uuid: None,
            sender_name: None,
            system: false,
            whisper: false,
            text: "Respawn point set".into(),
        });
        c.observe(&s, &w);
        assert!(!c.acknowledged);
        s.chat[0].system = true;
        c.observe(&s, &w);
        assert!(c.acknowledged && !c.slept);
        assert!(c.tick(&s, &w, &stage).is_none());
        s.dead = true;
        s.dimension = "minecraft:the_nether".into();
        c.death(&s);
        s.dead = false;
        s.dimension = "minecraft:overworld".into();
        s.pos = head.offset(0, 0, 1).bottom_center();
        c.revived(&s);
        assert!(c.near_bed && c.returning);
    }

    #[test]
    fn nether_death_remembers_original_approach_but_never_rushes_back_unarmed() {
        let (mut s, mut w, stage, next) = setup();
        let mut c = Camp::default();
        s.inventory.fill(None);
        assert!(c.begin(&s, &w, &stage, &next).is_none());
        let portal = c.portal.unwrap();
        s.dimension = "minecraft:the_nether".into();
        s.dead = true;
        s.pos = Vec3::new(-88.5, 35., 74.5);
        c.death(&s);
        s.dead = false;
        s.dimension = "minecraft:overworld".into();
        s.pos = Vec3::new(15.5, 64., 0.5);
        c.revived(&s);
        assert!(c.tick(&s, &w, &stage).is_none() && !c.nav.active());
        for (slot, id) in ["stone_pickaxe", "iron_chestplate", "shield"]
            .iter()
            .enumerate()
        {
            s.inventory[slot] = Some(Item::new(id, 1));
        }
        assert!(
            matches!(c.tick(&s,&w,&stage), Some(Step::Input(v)) if !v.use_click && !v.attack_hold)
        );
        assert_eq!(c.nav.goal, Some(Goal::Block(BlockPos::new(0, 64, 0))));
        assert!(c.nav.moves.iter().all(|m| safe(&w, m)));
        w.set(portal, "air");
        assert!(c.tick(&s, &w, &stage).is_none() && !c.nav.active());
        w.set(portal, "nether_portal");
        s.millis += 6000;
        s.pos = Vec3::new(1.5, 64., 0.5);
        assert!(c.tick(&s, &w, &stage).is_none());
        assert!(!c.returning && c.status == Some("reacquired"));
    }
}
