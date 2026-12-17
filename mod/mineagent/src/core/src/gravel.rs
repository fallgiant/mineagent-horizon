//! Re-roll carried gravel for flint on one dry, visible, adjacent floor.
//! Own a block only after its placement update AND inventory debit. Stop on
//! uncertain observations rather than spending another block or guessing loot.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{Aabb, BlockPos, look_angles},
    interact::{self, Receipt},
    inventory,
    snapshot::{Controls, Crosshair, Snapshot},
};

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const MAX_ROLLS: u8 = 32;

#[derive(Default)]
pub(crate) struct Gravel {
    run: Option<Run>,
    retry_after: u64,
    verified_breaks: u32,
}

struct Run {
    phase: Phase,
    at: BlockPos,
    started: u64,
    since: u64,
    gravel: u32,
    flint: u32,
    rolls: u8,
}

enum Phase {
    Equip,
    Preparing(u8),
    Staging,
    Placing(Receipt),
    Digging(Option<u8>),
    Pickup,
}

fn flint_requested(next: &Json, stage: &Json) -> bool {
    let credits = stage.s("goal") == Some("credits");
    if !stage.b("allowBreak").unwrap_or(credits) || !stage.b("allowPlace").unwrap_or(credits) {
        return false;
    }
    let explicit = stage.s("goal") == Some("resource")
        && matches!(stage.s("item"), Some("flint" | "minecraft:flint"));
    match next.s("kind") {
        Some("scout") => {
            (explicit || next.b("forFlint") == Some(true))
                && next
                    .get("lookFor")
                    .and_then(Json::as_array)
                    .is_some_and(|ids| {
                        ids.iter()
                            .any(|j| matches!(j.as_str(), Some("gravel" | "minecraft:gravel")))
                    })
        }
        Some("gather") => {
            next.s("tool") == Some("baritone.mine")
                && next
                    .get("verify")
                    .and_then(Json::as_array)
                    .is_some_and(|checks| {
                        checks.iter().any(|c| {
                            c.s("kind") == Some("inventory")
                                && matches!(c.s("item"), Some("flint" | "minecraft:flint"))
                        })
                    })
        }
        _ => false,
    }
}

fn ready(s: &Snapshot) -> bool {
    s.in_world
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s.dead
        && !s.creative
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.on_ground
        && !s.gliding
        && s.vehicle.is_none()
        && !s.in_lava
        && !s.in_water
        && !s.on_fire
        && s.health > 10.
        && s.food > 6
        && s.pos.is_finite()
        && s.vel.is_finite()
        && s.damage_taken <= 0.
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.is_player)
                && s.pos.distance_sqr(e.pos) <= 36.
        })
}

// A mined seam often leaves the player on other gravel. Only reuse a
// column whose entire load path is visible. Run::step rechecks the base
// before every action and only the new block above it may be broken.
fn footing(w: &dyn BlockView, mut p: BlockPos) -> bool {
    for _ in 0..4 {
        let Some(b) = w.block(p.down()) else {
            return false;
        };
        if !matches!(b.id.as_str(), "gravel" | "sand" | "red_sand") {
            break;
        }
        if !b.full() || !b.standable() || b.dangerous || b.unsafe_floor || b.fluid != Fluid::None {
            return false;
        }
        p = p.down();
    }
    fixed_base(w, p)
}

fn fixed_base(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| {
        b.standable()
            && b.full()
            && !b.falls
            && !b.dangerous
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && matches!(
                b.id.as_str(),
                "stone"
                    | "dirt"
                    | "grass_block"
                    | "coarse_dirt"
                    | "podzol"
                    | "rooted_dirt"
                    | "tuff"
                    | "andesite"
                    | "granite"
                    | "diorite"
                    | "deepslate"
                    | "cobblestone"
                    | "cobbled_deepslate"
                    | "smooth_stone"
                    | "netherrack"
                    | "blackstone"
                    | "sandstone"
                    | "moss_block"
            )
    })
}

fn safe(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    let feet = s.feet();
    p.y == feet.y
        && feet.dist_sqr(p) <= 1
        && footing(w, feet)
        && footing(w, p)
        && w.block(p.up()).is_some_and(|b| b.is_air())
        && SIDES.iter().all(|&(x, z)| {
            let q = p.offset(x, 0, z);
            w.block(q).is_some_and(|b| {
                b.fluid == Fluid::None
                    && !b.dangerous
                    && if b.falls {
                        matches!(b.id.as_str(), "gravel" | "sand" | "red_sand") && footing(w, q.up())
                    } else {
                        b.full()
                            || w.block(q.down()).is_some_and(|f| {
                                f.full() && f.standable() && (!f.falls || footing(w, q))
                            })
                    }
            })
        })
        && interact::reachable(s, p.down())
        && !s
            .entities
            .iter()
            .any(|e| e.alive && e.short_kind() != "item" && e.aabb().intersects(&Aabb::block(p)))
}

fn site(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    SIDES
        .into_iter()
        .map(|(x, z)| s.feet().offset(x, 0, z))
        .filter(|&p| safe(s, w, p) && interact::usable_site(s, w, p, &[]))
        .min_by(|a, b| {
            a.center()
                .distance_sqr(s.pos)
                .total_cmp(&b.center().distance_sqr(s.pos))
        })
}

impl Gravel {
    // Distinguish attempts from receipt-confirmed breaks. Inventory
    // deltas at the runner's sampling cadence can miss entire rerolls.
    pub(crate) fn report(&self, s: &Snapshot) -> Json {
        let r = Json::obj().with("verifiedBreaks", self.verified_breaks);
        let Some(run) = &self.run else {
            return r.with("phase", "idle");
        };
        let phase = match run.phase {
            Phase::Equip => "equip",
            Phase::Preparing(_) => "stage_shovel",
            Phase::Staging => "stage_gravel",
            Phase::Placing(_) => "place",
            Phase::Digging(Some(_)) => "shovel",
            Phase::Digging(None) => "hand",
            Phase::Pickup => "pickup",
        };
        r.with("phase", phase)
            .with("phaseTicks", s.tick.saturating_sub(run.since))
            .with("runClicks", run.rolls)
            .with("target", run.at.arr())
    }

    pub(crate) fn active(&self) -> bool {
        self.run.is_some()
    }

    // Preview while walking. Only the stopped controller can claim a
    // placement, and it must repeat every check on the new snapshot.
    pub(crate) fn survey_site(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        next: &Json,
        stage: &Json,
    ) -> Option<BlockPos> {
        if self.active()
            || s.tick < self.retry_after
            || !flint_requested(next, stage)
            || !ready(s)
            || !(0..36).any(|i| {
                s.item(i)
                    .is_some_and(|it| it.short() == "gravel" && it.count > 0)
            })
            || !(0..36).any(|i| {
                s.item(i).is_none_or(|it| {
                    it.short() == "flint" && it.count < 64
                        || it.short() == "gravel" && it.count == 1
                })
            })
        {
            return None;
        }
        site(s, w)
    }

    fn candidate(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        next: &Json,
        stage: &Json,
    ) -> Option<BlockPos> {
        if s.vel.horizontal_length() > 0.14 {
            return None;
        }
        self.survey_site(s, w, next, stage)
    }

    // Reuse the exact start gates during mission planning. A deferred or
    // obstructed attempt must leave the natural gravel route available.
    pub(crate) fn available(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        next: &Json,
        stage: &Json,
    ) -> bool {
        self.candidate(s, w, next, stage).is_some()
    }

    pub(crate) fn start(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        next: &Json,
        stage: &Json,
    ) -> bool {
        let Some(at) = self.candidate(s, w, next, stage) else {
            return false;
        };
        self.run = Some(Run {
            phase: Phase::Equip,
            at,
            started: s.tick,
            since: s.tick,
            gravel: s.count("gravel"),
            flint: s.count("flint"),
            rolls: 0,
        });
        true
    }

    pub(crate) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let run = self.run.as_mut()?;
        let digging = matches!(run.phase, Phase::Digging(_));
        if let Some(c) = run.step(s, w) {
            if digging && matches!(run.phase, Phase::Pickup) {
                self.verified_breaks = self.verified_breaks.saturating_add(1);
            }
            return Some(c);
        }
        // Leave all completion accounting to the planner's next inventory read.
        self.retry_after = s.tick + if s.count("flint") > run.flint { 0 } else { 100 };
        self.run = None;
        Some(Controls::idle())
    }
}

// The feed does not enumerate all components. Lack of a reported Silk
// Touch enchantment alone is not enough to identify an ordinary shovel.
fn plain_shovel(s: &Snapshot, slot: usize) -> bool {
    s.item(slot).is_some_and(|it| {
        it.count == 1
            && it.plain_tool
            && it.short().ends_with("_shovel")
            && it.enchantments.is_empty()
            && it.durability_left().is_some_and(|n| n > 0)
    })
}

fn shovel(s: &Snapshot, slots: std::ops::Range<usize>) -> Option<usize> {
    let gravel = crate::blocks::classify("gravel");
    slots.filter(|&i| plain_shovel(s, i)).min_by_key(|&i| {
        crate::blocks::break_ticks(&gravel, &s.item(i).unwrap().id).unwrap_or(f32::INFINITY) as u32
    })
}

impl Run {
    fn step(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let p = self.at;
        let elapsed = s.tick.checked_sub(self.since)?;
        if !ready(s)
            || !safe(s, w, p)
            || s.tick.checked_sub(self.started)? >= 1200
            || s.count("flint") != self.flint
            || !s.action_errors.is_empty()
        {
            return None;
        }
        let block = w.block(p)?;
        let stock = s.count("gravel");
        let clear = block.is_air();
        let idle = Controls::idle;
        match &mut self.phase {
            Phase::Preparing(slot) => {
                if !clear || stock != self.gravel || elapsed > 12 {
                    return None;
                }
                if !plain_shovel(s, *slot as usize) {
                    return Some(idle());
                }
                // Mark the attempt consumed so a delayed swap or later
                // tool break cannot trigger another backpack transaction.
                self.phase = Phase::Equip;
                self.since = s.tick;
                Some(idle())
            }
            Phase::Equip | Phase::Staging => {
                if elapsed > 32
                    || !clear
                    || stock != self.gravel
                    || !interact::usable_site(s, w, p, &[])
                {
                    return None;
                }
                // Stage at most once, before owning a placed block. Leave
                // another free hotbar slot for gravel and never move gear.
                if self.rolls == 0
                    && self.since == self.started
                    && matches!(self.phase, Phase::Equip)
                    && shovel(s, 0..9).is_none()
                    && let Some(index) = shovel(s, 9..36)
                    && let Some(slot) = (0..9).filter(|&i| s.item(i).is_none()).nth(1)
                {
                    self.phase = Phase::Preparing(slot as u8);
                    return Some(Controls {
                        active: true,
                        inventory: vec![crate::snapshot::InvOp::Swap {
                            index,
                            hotbar: slot as u8,
                        }],
                        ..idle()
                    });
                }
                if !s.held().is_some_and(|i| i.short() == "gravel") {
                    if matches!(self.phase, Phase::Staging) {
                        return Some(idle());
                    }
                    let index =
                        (0..36).find(|&i| s.item(i).is_some_and(|it| it.short() == "gravel"))?;
                    let mut slot = inventory::staging_slot(s);
                    if plain_shovel(s, slot as usize) {
                        if let Some(other) = (0..9).rev().find(|&i| {
                            !plain_shovel(s, i)
                                && s.item(i).is_none_or(|it| {
                                    it.max_damage == 0 && inventory::food_value(&it.id).is_none()
                                })
                        }) {
                            slot = other as u8;
                        }
                    }
                    let (select, inventory) = inventory::hold(s, index, slot);
                    self.phase = Phase::Staging;
                    return Some(Controls {
                        active: true,
                        select,
                        inventory,
                        ..idle()
                    });
                }
                let c = interact::place_on_floor(s, p);
                if c.use_click {
                    self.rolls += 1;
                    self.phase = Phase::Placing(Receipt::begin(s, p, "gravel"));
                    self.since = s.tick;
                }
                Some(c)
            }
            Phase::Placing(receipt) => {
                if elapsed > 36 || (!clear && block.id != "gravel") {
                    return None;
                }
                receipt.observe(s);
                if block.id == "gravel" && receipt.confirmed(s) {
                    let slot = shovel(s, 0..9).map(|i| i as u8);
                    self.phase = Phase::Digging(slot);
                    self.since = s.tick;
                    // Overlap turning with tool selection. Never attack
                    // on the switching observation or before both receipts.
                    let (yaw, pitch) = look_angles(s.eye(), p.center());
                    return Some(Controls {
                        active: true,
                        select: slot,
                        yaw: Some(yaw),
                        pitch: Some(pitch),
                        ..idle()
                    });
                }
                Some(idle())
            }
            Phase::Digging(slot) => {
                if elapsed > 65 {
                    return None;
                }
                if clear {
                    if s.block_updates
                        .iter()
                        .rev()
                        .find(|(q, _)| *q == p)
                        .is_some_and(|(_, id)| {
                            matches!(id.trim_start_matches("minecraft:"), "air" | "cave_air")
                        })
                    {
                        self.phase = Phase::Pickup;
                        self.since = s.tick;
                    }
                    return Some(idle());
                }
                if block.id != "gravel" || stock + 1 != self.gravel || p == s.feet() {
                    return None;
                }
                if let Some(i) = *slot {
                    if !plain_shovel(s, i as usize) {
                        return None;
                    }
                    if s.selected != i {
                        return (elapsed <= 5).then(idle);
                    }
                } else if s
                    .held()
                    .is_some_and(|it| it.short() != "gravel" || it.enchant("silk_touch") != 0)
                {
                    return None;
                }
                let (yaw, pitch) = look_angles(s.eye(), p.center());
                Some(Controls {
                    active: true,
                    yaw: Some(yaw),
                    pitch: Some(pitch),
                    attack_hold: matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==p),
                    ..idle()
                })
            }
            Phase::Pickup => {
                if !clear || elapsed > 45 || stock > self.gravel {
                    return None;
                }
                if stock == self.gravel {
                    if self.rolls >= MAX_ROLLS {
                        return None;
                    }
                    if s.vel.horizontal_length() > 0.05 {
                        return Some(idle());
                    }
                    self.at = site(s, w)?;
                    self.phase = Phase::Equip;
                    self.since = s.tick;
                    // Align while selecting the next stack. Keep the
                    // next placement on a fresh, stationary observation.
                    let mut aim = interact::place_on_floor(s, self.at);
                    aim.use_click = false;
                    aim.select = (0..9)
                        .find(|&i| s.item(i).is_some_and(|it| it.short() == "gravel"))
                        .map(|i| i as u8)
                        .filter(|&i| i != s.selected);
                    return Some(aim);
                }
                // Overlap the pickup delay with a short step, but stay
                // on the original tile when already close enough.
                if (elapsed > 12
                    || (elapsed >= 3 && s.pos.sub(p.bottom_center()).horizontal_length() > 1.05))
                    && stock + 1 == self.gravel
                    && s.feet() != p
                {
                    return Some(interact::walk_to(s, p.bottom_center()));
                }
                Some(idle())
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

    fn fixture() -> (Sim, Json, Json) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.inventory[14] = Some(Item::new("gravel", 2));
        let plan = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["gravel"])
            .with("forFlint", true);
        let stage = Json::obj()
            .with("goal", "portal")
            .with("allowPlace", true)
            .with("allowBreak", true);
        (sim, plan, stage)
    }

    fn begin(sim: &Sim) -> Gravel {
        let (_, next, stage) = fixture();
        let mut g = Gravel::default();
        assert!(g.start(&sim.snapshot(), &sim.world, &next, &stage));
        g
    }

    #[test]
    fn probe_observes_rejected_placement_backoff_and_rechecks_the_floor() {
        let (mut sim, next, stage) = fixture();
        let mut g = Gravel::default();
        assert!(g.available(&sim.snapshot(), &sim.world, &next, &stage));
        assert!(g.start(&sim.snapshot(), &sim.world, &next, &stage));
        sim.tick += 40;
        g.tick(&sim.snapshot(), &sim.world);
        assert!(!g.active());
        assert!(!g.available(&sim.snapshot(), &sim.world, &next, &stage));
        sim.tick += 100;
        assert!(g.available(&sim.snapshot(), &sim.world, &next, &stage));
        let floor = sim.snapshot().feet().down();
        sim.world.set(floor, "gravel");
        sim.world.set(floor.down(), "air");
        assert!(!g.available(&sim.snapshot(), &sim.world, &next, &stage));
        assert!(!g.start(&sim.snapshot(), &sim.world, &next, &stage));
    }

    #[test]
    fn shore_preview_does_not_authorize_motion_or_lost_support() {
        let (mut sim, next, stage) = fixture();
        let feet = sim.snapshot().feet();
        for x in -2..=2 {
            for z in -2..=2 {
                sim.world.set(feet.offset(x, -1, z), "sand");
                sim.world.set(feet.offset(x, -2, z), "red_sand");
                sim.world.set(feet.offset(x, -3, z), "sandstone");
            }
        }
        let mut g = Gravel::default();
        let mut moving = sim.snapshot();
        moving.vel.x = 0.21;
        assert!(g.survey_site(&moving, &sim.world, &next, &stage).is_some());
        assert!(!g.start(&moving, &sim.world, &next, &stage));
        assert!(g.available(&sim.snapshot(), &sim.world, &next, &stage));
        for id in ["water", "air", "lava", "barrel"] {
            sim.world.set(feet.offset(0, -3, 0), id);
            assert!(!g.start(&sim.snapshot(), &sim.world, &next, &stage));
        }
    }

    #[test]
    fn shallow_seam_needs_a_solid_base_even_during_recycling() {
        let (mut sim, next, stage) = fixture();
        let feet = sim.snapshot().feet();
        for x in -2..=2 {
            for z in -2..=2 {
                for depth in 1..=4 {
                    sim.world.set(feet.offset(x, -depth, z), "gravel");
                }
            }
        }
        let mut g = Gravel::default();
        assert!(g.start(&sim.snapshot(), &sim.world, &next, &stage));
        let target = g.run.as_ref().unwrap().at;
        for id in ["air", "water", "lava", "gravel", "sand"] {
            let mut w = sim.world.clone();
            w.set(target.offset(0, -5, 0), id);
            assert!(!safe(&sim.snapshot(), &w, target), "{id}");
        }
        sim.world.set(feet.offset(0, -5, 0), "air");
        let stop = g.tick(&sim.snapshot(), &sim.world).unwrap();
        assert!(!stop.use_click && !stop.attack_hold && !stop.attack_click);
        assert!(!g.active());
    }

    #[test]
    fn permission_and_reason_gate_preserve_explicit_denials() {
        let (sim, next, stage) = fixture();
        for key in ["allowPlace", "allowBreak"] {
            for mode in ["credits", "portal", "resource"] {
                let denied = stage.clone().with("goal", mode).with(key, false);
                assert!(!Gravel::default().start(&sim.snapshot(), &sim.world, &next, &denied));
            }
        }
        let unmarked = next.clone().with("forFlint", false);
        assert!(!flint_requested(&unmarked, &stage));
        assert!(flint_requested(
            &unmarked,
            &stage
                .clone()
                .with("goal", "resource")
                .with("item", "minecraft:flint")
        ));
        assert!(flint_requested(&next, &Json::obj().with("goal", "credits")));
        assert!(!flint_requested(&next, &Json::obj().with("goal", "dragon")));
        assert!(!flint_requested(
            &next.with("lookFor", vec!["iron_ore"]),
            &stage
        ));
        let gather = Json::obj()
            .with("kind", "gather")
            .with("tool", "baritone.mine");
        let verify = Json::obj()
            .with("kind", "inventory")
            .with("item", "minecraft:flint");
        assert!(flint_requested(
            &gather.clone().with("verify", vec![verify.clone()]),
            &stage
        ));
        assert!(!flint_requested(
            &gather.with("verify", vec![verify.with("item", "gravel")]),
            &stage
        ));
    }

    #[test]
    fn rejects_unsupported_hazardous_occupied_or_unloaded_floor() {
        let (sim, next, stage) = fixture();
        for id in [
            "sand",
            "gravel",
            "barrel",
            "lava",
            "magma_block",
            "water",
            "air",
        ] {
            let mut w = sim.world.clone();
            for (x, z) in SIDES {
                w.set(sim.pos.block().offset(x, -1, z), id);
                if matches!(id, "gravel" | "sand") {
                    w.set(sim.pos.block().offset(x, -2, z), "air");
                }
            }
            assert!(
                !Gravel::default().start(&sim.snapshot(), &w, &next, &stage),
                "{id}"
            );
        }
        let mut w = sim.world.clone();
        w.limit = 0;
        assert!(site(&sim.snapshot(), &w).is_none());
        for i in 0..6 {
            let mut s = sim.snapshot();
            match i {
                0 => s.on_ground = false,
                1 => s.creative = true,
                2 => s.dimension = "minecraft:the_nether".into(),
                3 => s.entities.push(EntityInfo {
                    hostile: true,
                    alive: true,
                    pos: s.pos,
                    ..Default::default()
                }),
                4 => s.screen_open = true,
                _ => s.in_water = true,
            }
            assert!(!Gravel::default().start(&s, &sim.world, &next, &stage));
        }
    }

    // Sim's scaffold allowlist correctly excludes falling blocks. Inject
    // vanilla placement updates and drops explicitly, retaining its normal
    // crosshair ray, inventory swap, motion and block breaking simulation.
    fn place(g: &mut Gravel, sim: &mut Sim) -> BlockPos {
        let p = g.run.as_ref().unwrap().at;
        for _ in 0..12 {
            let s = sim.snapshot();
            let mut c = g.tick(&s, &sim.world).unwrap();
            let clicked = c.use_click;
            c.use_click = false;
            sim.apply(&c);
            if clicked {
                assert_eq!(
                    s.crosshair,
                    Some(Crosshair::Block {
                        pos: p.down(),
                        face: interact::UP
                    })
                );
                assert_eq!(s.held().unwrap().short(), "gravel");
                return p;
            }
        }
        panic!("no placement")
    }

    fn confirm(sim: &mut Sim, g: &mut Gravel, p: BlockPos) {
        sim.world.set(p, "gravel");
        let mut s = sim.snapshot();
        s.block_updates = vec![(p, "minecraft:gravel".into())];
        let c = g.tick(&s, &sim.world).unwrap();
        assert!(!c.attack_hold && !c.use_click);
        sim.apply(&c);
        let slot = &mut sim.inventory[sim.selected as usize];
        slot.as_mut().unwrap().count -= 1;
        if slot.as_ref().unwrap().count == 0 {
            *slot = None;
        }
    }

    #[test]
    fn only_breaks_after_both_receipts_recycles_returned_gravel_and_stops_at_real_flint() {
        let (mut sim, _, _) = fixture();
        let mut g = begin(&sim);
        let mut shovel = Item::new("diamond_shovel", 1);
        shovel.enchantments.push(("minecraft:silk_touch".into(), 1));
        sim.inventory[0] = Some(shovel);
        for i in 0..3 {
            let p = place(&mut g, &mut sim);
            confirm(&mut sim, &mut g, p);
            for _ in 0..48 {
                let s = sim.snapshot();
                let c = g.tick(&s, &sim.world).unwrap();
                assert!(!c.use_click);
                if c.attack_hold {
                    assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==p));
                    assert_eq!(s.held().unwrap().short(), "gravel");
                }
                sim.apply(&c);
                if sim.broken > i {
                    break;
                }
            }
            assert_eq!(sim.broken, i + 1);
            let mut update = sim.snapshot();
            update.block_updates = vec![(p, "minecraft:air".into())];
            sim.apply(&g.tick(&update, &sim.world).unwrap());
            let report = g.report(&sim.snapshot());
            assert_eq!(report.i("verifiedBreaks"), Some((i + 1) as i64));
            assert_eq!(report.s("phase"), Some("pickup"));
            for _ in 0..5 {
                let c = g.tick(&sim.snapshot(), &sim.world).unwrap();
                assert!(!c.attack_hold && !c.use_click);
                sim.apply(&c);
            }
            if i < 2 {
                sim.inventory[sim.selected as usize] = Some(Item::new("gravel", 2));
            } else {
                sim.inventory[1] = Some(Item::new("flint", 1));
            }
            sim.apply(&g.tick(&sim.snapshot(), &sim.world).unwrap());
            assert_eq!(g.active(), i < 2);
        }
        assert_eq!(sim.snapshot().count("flint"), 1);
    }

    #[test]
    fn plain_shovel_overlaps_the_verified_break_and_custom_tools_are_never_swung() {
        let mut times = Vec::new();
        for (slot, plain) in [(4, true), (15, true), (4, false)] {
            let (mut sim, _, _) = fixture();
            let mut shovel = Item::new("iron_shovel", 1);
            shovel.plain_tool = plain;
            sim.inventory[slot] = Some(shovel);
            let mut g = begin(&sim);
            let p = place(&mut g, &mut sim);
            confirm(&mut sim, &mut g, p);
            let started = sim.tick;
            for _ in 0..35 {
                let s = sim.snapshot();
                let c = g.tick(&s, &sim.world).unwrap();
                if c.attack_hold {
                    assert_eq!(
                        s.held().unwrap().short(),
                        if plain { "iron_shovel" } else { "gravel" }
                    );
                    assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==p));
                }
                sim.apply(&c);
                if sim.broken > 0 {
                    break;
                }
            }
            assert_eq!(sim.broken, 1);
            times.push(sim.tick - started);
        }
        assert_eq!(times[0], times[1]);
        assert!(times[0] * 2 < times[2], "{times:?}");
    }

    #[test]
    fn a_tool_replaced_after_selection_aborts_the_break() {
        let (mut sim, _, _) = fixture();
        sim.give(3, "diamond_shovel", 1);
        let mut g = begin(&sim);
        let p = place(&mut g, &mut sim);
        confirm(&mut sim, &mut g, p);
        let select = g.tick(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(select.select, Some(3));
        assert!(!select.attack_hold);
        sim.apply(&select);
        sim.inventory[3]
            .as_mut()
            .unwrap()
            .enchantments
            .push(("silk_touch".into(), 1));
        let release = g.tick(&sim.snapshot(), &sim.world).unwrap();
        assert!(!release.attack_hold && !g.active());
        assert_eq!(sim.broken, 0);
    }

    #[test]
    fn one_unconfirmed_click_expires_without_digging_or_spending_again() {
        let (mut sim, n, a) = fixture();
        let mut g = begin(&sim);
        let p = place(&mut g, &mut sim);
        sim.world.set(p, "gravel");
        sim.inventory[sim.selected as usize] = Some(Item::new("gravel", 1));
        for _ in 0..40 {
            let Some(c) = g.tick(&sim.snapshot(), &sim.world) else {
                break;
            };
            assert!(!c.attack_hold && !c.use_click);
            sim.apply(&c);
        }
        assert!(!g.active());
        assert!(!g.start(&sim.snapshot(), &sim.world, &n, &a));
        assert_eq!(sim.broken, 0);
    }

    #[test]
    fn changed_support_or_replaced_gravel_releases_attack() {
        for changed in [true, false] {
            let (mut sim, _, _) = fixture();
            let mut g = begin(&sim);
            let p = place(&mut g, &mut sim);
            confirm(&mut sim, &mut g, p);
            sim.apply(&g.tick(&sim.snapshot(), &sim.world).unwrap());
            if changed {
                sim.world.set(p.down(), "air")
            } else {
                sim.world.set(p, "stone")
            }
            assert!(!g.tick(&sim.snapshot(), &sim.world).unwrap().attack_hold);
            assert!(!g.active());
        }
    }
}
