//! Long-running objectives composed of verified missions. Each transition consumes
//! a fresh observation. The special credits terminal is never inferred from XP or loot.
use super::*;
#[path = "stronghold.rs"]
mod stronghold;
#[cfg(test)]
#[path = "ignition_replay.rs"]
mod ignition_replay;
#[cfg(test)]
#[path = "shore_replay.rs"]
mod shore_replay;
#[path = "dune.rs"]
mod dune;
#[path = "mineral_exit.rs"]
mod mineral_exit;
use super::prospect::shelf::Mineral;
#[path = "timber_exit.rs"]
mod timber_exit;
#[path = "vertical.rs"]
mod vertical;
#[path = "detour.rs"]
mod detour;
#[path = "forage_exit.rs"]
mod forage_exit;
#[path = "ridge.rs"]
mod ridge;
#[path = "return_path.rs"]
mod return_path;
#[path = "lava_survey.rs"]
mod lava_survey;
#[path = "deep_lake.rs"]
mod deep_lake;
#[path = "departure_bank.rs"]
mod departure_bank;
#[path = "revisit.rs"]
mod revisit;
#[path = "rest.rs"]
mod rest;
#[path = "retreat_meal.rs"]
mod retreat_meal;
#[path = "nether_meal.rs"]
mod nether_meal;
#[path = "pack_escape.rs"]
mod pack_escape;
#[path = "refuge.rs"]
mod refuge;
#[path = "bed_supply.rs"]
mod bed_supply;
#[path = "gateway.rs"]
mod gateway;
#[path = "gate_return.rs"]
mod gate_return;
#[path = "portal_camp.rs"]
mod portal_camp;
pub(crate) use bed_supply::craft as bed_craft;

// A repeated planning handoff from one gravel pit is not a new lake
// survey. Keep a separate bound for a genuinely immobile player.
#[derive(Default)]
struct LakeRecovery {
    origin: Option<BlockPos>,
    retries: u8,
    charged: bool,
    stalled_kit: Option<LakeKit>,
    underground_exit: bool,
}

// Include worn armor and offhand stock so moving a shield or equipping
// leggings cannot look like a supply gain. Ignore excess stacks, raw ore,
// smelted ingots and spare tools. None changes the available capabilities.
#[derive(PartialEq)]
struct LakeKit([bool; 9]);

impl LakeKit {
    fn observed(s: &Snapshot) -> Self {
        let has = |id: &str| {
            s.inventory
                .iter()
                .flatten()
                .any(|it| it.short() == id && it.count > 0 && it.durability_left() != Some(0))
        };
        let water = has("water_bucket");
        Self([
            has("shield"),
            has("iron_chestplate"),
            has("iron_leggings"),
            has("iron_helmet"),
            has("iron_boots"),
            has("iron_pickaxe"),
            crate::speedcast::igniter(s).is_some(),
            water,
            s.count("bucket") + u32::from(water) >= 2,
        ])
    }

    fn gained_since(&self, before: &Self) -> bool {
        self != before && before.0.iter().zip(self.0).all(|(&old, new)| !old || new)
    }
}

impl LakeRecovery {
    const LIMIT: u8 = 8;

    // An exhausted local escape is not an exhausted surface search.
    // Preserve the local stop while stationary, including during a jump.
    // Only a higher dry landing may restore the existing, unspent budget.
    fn landed_above_trap(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if self.underground_exit && self.retries >= Self::LIMIT
            && s.in_world && s.integrated && !s.dead && !s.creative && s.on_ground
            && !s.in_water && !s.in_lava && !s.on_fire && !s.screen_open
            && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            && self.origin.is_some_and(|p| s.feet().y >= p.y + 2)
            && footing(w, s.feet())
        {
            *self = Self::default();
        }
    }

    fn revisit(&mut self, p: BlockPos, s: &Snapshot) {
        if self.origin.is_some_and(|q| p.y == q.y && p.dist_sqr(q) < 4) {
            self.retries = self.retries.saturating_add(1);
            if self.retries == Self::LIMIT {
                self.stalled_kit = Some(LakeKit::observed(s));
            }
        } else {
            *self = Self { origin: Some(p), ..Default::default() };
        }
    }
}

// RunAway constrains the endpoint, so a complete route behind the
// shooters can otherwise beat a partial escape along a wall. Once clear
// of close combat, keep that firing lane out of this tick's dry search.
// Only passable cells are withheld. Never synthesize support or hide hazards.
struct EscapeMargin<'a> {
    world: &'a dyn BlockView,
    archers: &'a [(i32, BlockPos)],
    min_sq: f64,
}

impl BlockView for EscapeMargin<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        let b = self.world.block(p)?;
        if b.passable() && !b.is_water() && self.archers.iter().any(|(_, a)| {
            (p.offset(0, a.y - p.y, 0).dist_sqr(*a) as f64) < self.min_sq
        }) {
            return None;
        }
        Some(b)
    }
    fn min_y(&self) -> i32 { self.world.min_y() }
    fn max_y(&self) -> i32 { self.world.max_y() }
}

// A missing chunk or a leaf can fail the normal sight test. For a meal
// require a real wall near the player, covering both head and torso rays
// across the player's width. Recheck against the moving pillager each tick.
fn protected_gap(w: &dyn BlockView, feet: Vec3, shooter: Vec3) -> bool {
    screened(w, feet, shooter, 6)
}

fn screened(w: &dyn BlockView, feet: Vec3, shooter: Vec3, half_steps: i32) -> bool {
    let delta = shooter.sub(feet);
    let distance = delta.horizontal_length();
    if !(10.0..=32.0).contains(&distance) || (delta.y - 1.62).abs() > 2. { return false; }
    let side = Vec3::new(-delta.z,0.,delta.x).scale(0.32 / distance);
    [feet, feet.add(side), feet.sub(side)].into_iter().all(|edge| {
        (2..=half_steps.min((distance * 2.) as i32 - 2)).any(|n| {
            let t = n as f64 * 0.5 / distance;
            [0.5,1.62].into_iter().all(|h| {
                let start = edge.add(Vec3::new(0.,h,0.));
                let q = start.add(shooter.sub(start).scale(t)).block();
                w.block(q).is_some_and(|b| b.full() && !b.passable() && !b.dangerous
                    && !b.falls && !b.unsafe_floor && b.fluid == crate::blocks::Fluid::None)
            })
        })
    })
}

// After a meal the next blind survey can immediately expose the player
// to the same crossbow. Continue past the wall on its sheltered side. The
// three-block meal check stays local; only the departure can look farther.
fn sheltered_survey(s: &Snapshot, w: &dyn BlockView, shooter: &crate::snapshot::EntityInfo)
    -> Option<Vec<crate::path::Move>>
{
    if !protected_gap(w, s.pos, shooter.eye()) { return None; }
    let away = s.pos.sub(shooter.pos).horizontal().normalize();
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = true;
    let mut p = s.feet();
    let mut steps = Vec::new();
    let mut options = Vec::new();
    for _ in 0..12 {
        ctx.neighbours(p, &mut options);
        let advance = |q: BlockPos| q.bottom_center().sub(p.bottom_center()).horizontal().normalize().dot(away);
        let Some(next) = options.iter().filter(|m| {
            matches!(m.kind, crate::path::MoveKind::Traverse | crate::path::MoveKind::Diagonal)
                && m.breaks.is_empty() && m.place.is_none() && advance(m.to) > 0.6
                && footing(w,m.to) && screened(w, m.to.bottom_center(), shooter.eye(), 34)
        }).max_by(|a,b| advance(a.to).total_cmp(&advance(b.to))) else { break };
        p = next.to;
        steps.push(next.clone());
    }
    (steps.len() >= 6).then_some(steps)
}

// Scout only a short dry flank away from the shooter. A dry, complete
// path behind a wall is useful even when sprinting is no longer possible.
fn pillager_cover(s: &Snapshot, w: &dyn BlockView, shooter: &crate::snapshot::EntityInfo) -> Option<BlockPos> {
    let f = s.feet();
    let away = s.pos.sub(shooter.pos).horizontal().normalize();
    let margin = (s.pos.sub(shooter.pos).horizontal_length()-0.75).clamp(0.,21.);
    let archers = [(shooter.id,shooter.pos.block())];
    let view = EscapeMargin { world:w, archers:&archers, min_sq:margin*margin };
    let mut candidates = vec![];
    for x in -10..=10 {
        for z in -10..=10 {
            let p = f.offset(x,0,z);
            if p.dist_sqr(f)>100 || p.bottom_center().sub(s.pos).dot(away) < 2.
                || !protected_gap(w,p.bottom_center(),shooter.eye()) || !footing(w,p)
            { continue; }
            if s.entities.iter().any(|e| e.alive && e.id!=shooter.id && (e.hostile || e.is_player)
                && e.pos.distance_sqr(p.center())<13.*13.) { continue; }
            candidates.push(p);
        }
    }
    candidates.sort_unstable_by_key(|p|p.dist_sqr(f));
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(&view,&cost);
    ctx.allow_break=false;
    ctx.allow_place=false;
    ctx.allow_parkour=false;
    ctx.allow_water=false;
    ctx.max_fall=1;
    candidates.into_iter().take(4).find(|&p| {
        let route = crate::path::plan(&ctx, f, &Goal::Block(p), 160);
        route.complete && route.moves.len() <= 15
    })
}

pub(super) struct Campaign {
    stages: Vec<Json>,
    index: usize,
    attempts: u32,
    steps: u32,
    limit: u32,
    deadline: u64,
    next: u64,
    awaiting: bool,
    last: Json,
    phase: &'static str,
    checkpoints: Vec<Json>,
    skipped: Vec<usize>,
    failures: VecDeque<Json>,
    failure_count: u32,
    retries: u32,
    stage_failures: u32,
    entered: bool,
    last_failure: String,
    interrupted_bank: Option<(BlockPos, u64)>,
    death: Option<(u64, bool)>,
    reclaim: super::reclaim::Reclaim,
    campaign_input: Option<Controls>,
    respawns: u32,
    max_respawns: u32,
    shelter: bool,
    rest: rest::Rest,
    bed_supply: bed_supply::BedSupply,
    portal_camp: portal_camp::Camp,
    fleece: crate::progression::fleece::Fleece,
    shelter_after: u64,
    evade: Navigator,
    retry_evade: u64,
    pursuers: Vec<(i32, u64)>,
    pillager_gap: Option<(i32,u64)>,
    cover_after: u64,
    pack: pack_escape::Pack,
    refuge: refuge::Refuge,
    nether_meal: nether_meal::Window,
    melee_runner: Option<(i32, u64)>,
    work_after: u64,
    exit_observed: Option<u64>,
    visited_end: bool,
    creative: bool,
    credits: bool,
    search_origin: Option<BlockPos>,
    survey_pending: Option<BlockPos>,
    bearing: u32,
    heading: u32,
    resurvey: u64,
    scout_hint: Json,
    stair_exit: Option<(String, BlockPos)>,
    barter: crate::barter::Barter,
    bastion: crate::bastion::Bastion,
    gold: crate::gold::Gold,
    shore: Option<BlockPos>,
    gravel: crate::gravel::Gravel,
    gold_pin: Option<(BlockPos, u64)>,
    portal_alcove: crate::portal::Alcove,
    portal_memory: crate::portal::Memory,
    sea: crate::endgame::clearance::sea::Crossing,
    gateway: gateway::Gateway,
    gate_return: gate_return::GateReturn,
    forage: crate::forage::Forage,
    endgame: crate::endgame::Endgame,
    travel: stronghold::Travel,
    island: super::island::Island,
    channel: super::channel::Channel,
    boat: crate::boat::Boat,
    boat_probe: u64,
    timber_probe: u64,
    timber_attempts: u8,
    detour: detour::Memory,
    trail: return_path::ReturnPath,
    deep_lake: deep_lake::Probe,
    mine_handoffs: u8,
    departure: departure_bank::Departure,
    revisit: revisit::Revisit,
    entry: Option<(BlockPos, u64)>,
    casting: crate::portal::Casting,
    speedcast: crate::speedcast::Speedcast,
    cast_after: u64,
    lake_legs: u32,
    lava_start: Option<u32>,
    lost_lake_kit: Option<BlockPos>,
    rebuilt_lake_limit: Option<u32>,
    lake_recovery: LakeRecovery,
    lava_survey: lava_survey::Survey,
    lake_rearmed: bool,
    ignition_approached: bool,
    ignition_recycled: bool,
    ignition_crafted: bool,
    return_for_handles: bool,
    ore_surveys: Vec<BlockPos>,
    shelf_attempts: Vec<BlockPos>,
    ore_mouth: Option<BlockPos>,
    wet_probe: Option<(BlockPos, u64)>,
    food_legs: VecDeque<(BlockPos, u64)>,
    surface_surveys: VecDeque<(BlockPos, u64)>,
    timber_history: forage_exit::Timber,
    last_survey: Option<BlockPos>,
    stationary_surveys: u32,
    /// Where repeated stone scouts started and how many have failed within a
    /// short walk of it. See `STONE_LOOP_LIMIT`.
    stone_loop: Option<(BlockPos, u32)>,
    dune_stair: Vec<BlockPos>,
    trunk_attempt: Option<BlockPos>,
    dimension: String,
}
impl Campaign {
    pub(super) fn retrying_fresh_credits(&self) -> bool {
        self.phase == "retrying" && !self.awaiting
            && self.stages.get(self.index).is_some_and(|stage|
                stage.s("goal") == Some("credits") && stage.b("freshWorld") == Some(true))
    }

    pub(super) fn pause_for_bed(&mut self, s: &Snapshot) -> bool {
        self.awaiting && self.shelter && self.entry.is_none() && !self.reclaim.active()
            && self.bed_supply.pause(s, &self.stages[self.index])
    }

    pub(super) fn can_recycle(&self, s: &Snapshot, w: &dyn BlockView, next: &Json) -> bool {
        self.stages.get(self.index).is_some_and(|stage| self.gravel.available(s,w,next,stage))
    }

    // A coal pickup on the way up may satisfy the smelting job that
    // first requested timber. Keep the return priority across that handoff
    // until actual replacement handles or material for them are carried.
    fn reserve_return(&mut self, s:&Snapshot, stage:&Json) -> bool {
        if stage.s("goal")!=Some("credits") || stage.b("freshWorld")!=Some(true)
            || stage.b("allowBreak")==Some(false) || stage.b("explore")==Some(false)
            || !s.integrated || !s.in_world || s.dead || s.creative
            || !matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld")
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player")
        {
            self.return_for_handles=false;
            return false;
        }
        let mut uses=0u32;
        let mut boards=0;
        let mut sticks=0;
        for i in s.inventory.iter().take(36).flatten().filter(|i| i.count>0) {
            if i.short().ends_with("_pickaxe") {
                uses=uses.saturating_add(i.durability_left().unwrap_or_default().saturating_sub(3));
            } else if i.short().ends_with("_log") || i.short().ends_with("_stem") {
                boards+=4;
            } else if i.short().ends_with("_planks") {
                boards+=i.count;
            } else if i.short()=="stick" {
                sticks+=i.count;
            }
        }
        if sticks>=2 || boards>=2 {
            self.return_for_handles=false;
        } else if let Some((dim,top))=&self.stair_exit
            && dim==&s.dimension && top.y>=s.feet().y+8
        {
            // Three cuts per rising step, plus the next four-step descent,
            // the corresponding climb and a short detour around unstable rock.
            let budget=3*top.y.abs_diff(s.feet().y)+36;
            self.return_for_handles |= uses<=budget;
        }
        self.return_for_handles
    }

    const DEFAULT_LAKE_LEGS: u32 = 48;

    // A gravel search and the trip to a river can consume most of the
    // default survey before the first lava leg. Grant the remaining trip
    // its own allowance exactly once, based on actual carried supplies.
    // A refill, interrupted forage, death or dimension change cannot renew it.
    fn observe_lava_supplies(&mut self, s: &Snapshot, args: &Json) {
        if args.get("lakeSearchLegs").is_some() || args.b("surveyLakes") == Some(false)
            || args.b("explore") == Some(false) || args.b("speedcast") == Some(false)
            || !matches!(args.s("goal"), Some("credits" | "dragon" | "portal" | "eyes"))
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        {
            return;
        }
        let has = |id: &str| s.inventory.iter().take(36).flatten().any(|i|
            i.short() == id && i.count > 0 && i.durability_left() != Some(0));
        if !has("water_bucket") || !has("bucket") || crate::speedcast::igniter(s).is_none() { return; }
        if self.lava_start.is_none() && self.lake_legs <= Self::DEFAULT_LAKE_LEGS {
            self.lava_start = Some(self.lake_legs);
            return;
        }
        // A fully rebuilt expedition on another part of the surface can
        // otherwise run out of legs immediately after filling the bucket.
        // Allow half a survey ONCE, including any legs still unspent. Keep
        // the aggregate ceiling, stall latch and entire previous bill.
        if self.rebuilt_lake_limit.is_none() && self.lava_start.is_some()
            && self.lost_lake_kit.is_some_and(|p| p.bottom_center().sub(s.pos).horizontal_length() >= 96.)
            && self.respawns > 0 && !self.reclaim.active() && !self.visited_end
            && args.s("goal") == Some("credits") && args.b("freshWorld") == Some(true)
            && args.b("allowBreak") != Some(false) && args.b("allowPlace") != Some(false)
            && s.integrated && s.in_world && !s.dead && !s.creative && !s.screen_open
            && s.on_ground && !s.in_water && !s.in_lava && !s.on_fire
            && s.health >= 16. && s.food >= 16 && s.damage_taken == 0. && s.hurt_time == 0
            && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
        {
            self.rebuilt_lake_limit = Some((self.lake_legs + Self::DEFAULT_LAKE_LEGS / 2)
                .min(2 * Self::DEFAULT_LAKE_LEGS));
            self.lost_lake_kit = None;
        }
    }

    // A downhill goal can register when the feet enter its block, several
    // ticks before landing. Both casting and inventory maintenance require
    // ground contact. Skipping packing between stair flights can spend the
    // entire probe on a transient full pack. Wait only above dry support.
    fn settling_bank(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if self.awaiting || self.phase != "exploring"
            || !(matches!(self.last.s("strategy"), Some("approach_bank" | "deep_lake_probe" | "rejoin_lake_probe"))
                || matches!(self.last.s("strategy"), Some("shaft_down" | "stone_stair"))
                    // A shallow iron pocket can consume the uphill stair
                    // immediately. Pack before the first cut removes the
                    // last safe throw lane, just as on a deep descent.
                    && (s.feet().y < 48 && s.count("iron_pickaxe") > 0
                        || self.last.s("strategy") == Some("stone_stair") && s.feet().y >= 48
                            && s.count("water_bucket") > 0
                            && s.count("diamond_pickaxe") + s.count("netherite_pickaxe") > 0)
                    && self.stages.get(self.index).is_some_and(|a| a.b("discardSurplus") == Some(true)
                        && a.b("freshWorld") == Some(true) && a.s("goal") == Some("credits"))
                    && s.inventory.iter().take(36).filter(|it| it.is_none()).take(3).count() < 3)
            || (s.on_ground && (s.pos.y - s.feet().y as f64).abs() < 0.05)
            || s.vel.y > 0. || s.gliding || s.vehicle.is_some()
            || s.in_water || s.in_lava || s.on_fire || s.damage_taken > 0. || s.hurt_time > 0
            || s.health < 16. || s.food < 16
            || !w.block(s.feet().down()).is_some_and(|b| b.full() && b.standable()
                && !b.falls && !b.unsafe_floor && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 144.)
        {
            return false;
        }
        // last is replaced at the next mission receipt, so the deadline
        // cannot be extended by replanning the same arrival every tick.
        if let Some(start) = self.last.i("bankLandingAt") {
            return s.millis.saturating_sub(start as u64) < 350;
        }
        self.last.set("bankLandingAt", s.millis);
        true
    }

    fn survey_budget_available(&self, args: &Json) -> bool {
        // An explicit limit is always an aggregate stage cap, including 0.
        let budget = args.i("lakeSearchLegs").map(|n| n as u32)
            .unwrap_or_else(|| (Self::DEFAULT_LAKE_LEGS + self.lava_start.unwrap_or(0))
                .max(self.rebuilt_lake_limit.unwrap_or(0)));
        args.b("surveyLakes") != Some(false) && args.b("explore") != Some(false)
            && self.lake_legs < budget
    }

    fn survey_lakes(&self, args: &Json) -> bool {
        self.survey_budget_available(args) && self.lake_recovery.retries < LakeRecovery::LIMIT
            && !self.lava_survey.exhausted
    }

    // A funded expedition already at diamond depth can prospect locally
    // before climbing all the way back to look for an unknown surface pool.
    // Suppress only optional survey advice. The ordinary planner still sees
    // a reachable cast, existing portal, meal, gear or safety requirement.
    fn survey_this_mission(&mut self, s: &Snapshot, w: &dyn BlockView, args: &Json) -> bool {
        if !self.survey_lakes(args) {
            return false;
        }
        if self.mine_handoffs < 12
            && self.deep_lake.untried()
            && !self.deep_lake.relocated()
            && !self.visited_end
            && !self.reclaim.active()
            && self.stationary_surveys < 2
            && args.b("returnForHandles") != Some(true)
            && deep_lake::funded_mine(s, w, args, &self.ore_surveys)
        {
            self.mine_handoffs += 1;
            return false;
        }
        true
    }

    // The ordinary aggregate cap and stall checks run before any scout.
    // A visible or revalidated remembered bank always gets first refusal.
    fn charge_lake_leg(&mut self, s: &Snapshot, stage: &Json, lava: bool, strategy: &str, goal: &Goal) -> bool {
        if self.lake_recovery.charged
            || !matches!(strategy, "surface_forage" | "approach_bank" | "approach_gravel"
                | "survey_gravel_valley" | "leave_sand_shelf" | "leave_bank_pocket" | "island_departure")
        {
            return true;
        }
        if lava && strategy == "surface_forage" && self.lava_start.is_some()
            && lava_survey::Survey::automatic(stage)
            && s.on_ground && s.feet().y >= 48 && !s.in_water && !s.in_lava
            && s.count("water_bucket") > 0 && s.count("bucket") > 0
            && crate::speedcast::igniter(s).is_some()
            && let Goal::Block(p) = goal
            && !self.lava_survey.begin(*p)
        {
            return false;
        }
        self.lake_recovery.charged = true;
        self.lake_legs = self.lake_legs.saturating_add(1);
        true
    }

    // Once the local stall limit is hit no new lake scout can run revisit().
    // At a mission boundary, a conventional route that actually gained useful
    // supplies away from the trap may retry once. Preserve both leg counters
    // and the stage-wide latch across death, dimension changes and refills.
    fn retry_lake_after_progress(&mut self, s: &Snapshot, w: &dyn BlockView, args: &Json) {
        if self.lake_rearmed
            || self.lake_recovery.retries < LakeRecovery::LIMIT
            || !self.survey_budget_available(args)
            || s.millis < self.cast_after
            || !matches!(
                args.s("goal"),
                Some("credits" | "dragon" | "portal" | "eyes")
            )
            || !args
                .b("allowBreak")
                .unwrap_or(args.s("goal") == Some("credits"))
            || args.b("allowPlace") == Some(false)
            || args.b("speedcast") == Some(false)
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || !s.in_world
            || s.dead
            || s.creative
            || !s.on_ground
            || s.screen_open
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.health < 16.
            || s.food < 16
        {
            return;
        }
        // Crafting the first iron pick in the fallback shaft is progress
        // toward diamonds, not a reason to excavate back to the beach.
        // Leave the one retry unspent until a natural return to dry ground.
        // A surface stall and an underground exit have separate recovery.
        if let Some(before) = self.lake_recovery.stalled_kit.as_ref()
            && LakeKit::observed(s).gained_since(before)
            && self.clear_of_lake_trap(s,w)
        {
            self.lake_recovery = Default::default();
            self.lake_rearmed = true;
        }
    }

    fn clear_of_lake_trap(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let feet = s.feet();
        self.lake_recovery.origin.is_some_and(|p| horizontal_dist_sqr(p, feet) >= 6*6)
            && feet.y >= 48 && crate::forage::safe(w, feet)
            && !self.stair_exit.as_ref().is_some_and(|(dim, mouth)|
                dim == &s.dimension && mouth.y > feet.y && within_mine(feet, *mouth))
            && (2..=7).all(|y| w.block(feet.offset(0,y,0)).is_some_and(|b|
                (b.is_air() || b.id.ends_with("_leaves")) && b.fluid == crate::blocks::Fluid::None))
    }

    fn survey_crossing(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json, lake: bool) -> bool {
        if self.ocean_target(s).is_some() || !(62..=66).contains(&s.feet().y)
            || self.stair_exit.as_ref().is_some_and(|(dim, p)| *dim == s.dimension && p.y > s.feet().y)
            || buried(w, s.feet())
        {
            return false;
        }
        let Some(to) = self.island.supply_exit(s, w, stage) else { return false };
        if lake {
            self.charge_lake_leg(s, stage, true, "island_departure", &Goal::Block(to));
        }
        self.remember_surface(s.feet(), s.tick);
        self.phase = "island_departure";
        self.last.set("strategy", self.phase);
        self.last.set("destination", to.arr());
        self.next = s.millis;
        true
    }

    fn remember_surface(&mut self, p: BlockPos, tick: u64) {
        self.surface_surveys.retain(|&(q, t)| tick >= t && tick - t < 600 && q != p);
        if self.surface_surveys.len() >= 16 { self.surface_surveys.pop_front(); }
        self.surface_surveys.push_back((p, tick));
    }

    fn reset_stage_routes(&mut self) {
        self.interrupted_bank = None;
        self.gate_return = Default::default();
        self.pack = Default::default();
        self.departure = Default::default();
        self.return_for_handles = false;
        self.surface_surveys.clear();
        self.food_legs.clear();
        self.timber_history = Default::default();
        self.search_origin = None;
        self.survey_pending = None;
        self.lake_recovery = Default::default();
        self.lava_survey = Default::default();
        self.sea = Default::default();
        self.detour = Default::default();
        self.trail = Default::default();
        self.revisit = Default::default();
        self.rest = Default::default();
        self.bed_supply = Default::default();
        self.fleece = Default::default();
        self.island = Default::default();
        self.channel = Default::default();
        self.boat = Default::default();
        self.boat_probe = 0;
        self.timber_probe = 0;
        self.timber_attempts = 0;
        self.barter = Default::default();
        self.bastion = Default::default();
        self.gold = Default::default();
        self.gravel = Default::default();
        self.shore = None;
        self.gold_pin = None;
        self.portal_alcove = Default::default();
    }
    pub(super) fn gold_controls(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if self.boat.active() {
            return Some(self.boat.tick(s,w).unwrap_or_else(Controls::idle));
        }
        if let Some((p, until)) = self.entry {
            if s.tick < until && let Some(input) = entry_step(s, w, p) {
                return Some(input);
            }
            self.entry = None;
        }
        if let Some(input) = self.campaign_input.take() {
            return Some(input);
        }
        if self.phase == "swimming_ashore" && !s.in_lava && !s.dead {
            return Some(self.endgame.surface_swim(s,w,self.shore)
                .unwrap_or_else(|| super::shore::swim(s,w,self.shore)));
        }
        if let Some(ctrl) = self.gravel.tick(s,w) { return Some(ctrl); }
        if self.portal_alcove.active() {
            if let Some((p, hit)) = self.portal_alcove.target(s, w, &self.stages[self.index]) {
                self.last.set("roofTarget", p.arr());
                return Some(mining::aim(s, w, p, hit));
            }
            self.next = s.millis + 250;
            return Some(Controls::idle());
        }
        // A gold offer authorizes only this vein and this mining stance.
        let (p, until) = self.gold_pin?;
        let protection = self.last.s("strategy")==Some("protective_gold");
        if s.tick < until && (if protection { crate::gold::safe_pin(s,w,p) } else { crate::gold::safe_ore(s,w,p) })
            && let Some(hit) = crate::interact::exposed_hit(w, s.eye(), p)
        {
            return Some(mining::aim(s, w, p, hit));
        }
        self.gold_pin = None;
        self.next = s.millis + 300;
        Some(Controls::idle())
    }

    fn shore_entry(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let stage = &self.stages[self.index];
        matches!(stage.s("goal"), Some("credits" | "dragon"))
            && stage.b("allowBreak").unwrap_or(stage.s("goal")==Some("credits"))
            && matches!(s.dimension.as_str(),"minecraft:overworld" | "overworld")
            && self.endgame.shore_approach(s,w)
    }

    // After leaving a treeless bank, take only directly reachable wood on the
    // remaining journey. A failed cut cannot trigger indefinite replanning.
    fn timber_window(&self, s: &Snapshot, target: Vec3) -> bool {
        let stage = &self.stages[self.index];
        self.timber_attempts < 4 && s.tick >= self.timber_probe
            && stage.b("freshWorld") == Some(true)
            && stage.b("allowBreak").unwrap_or(stage.s("goal") == Some("credits"))
            && stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits"))
            && target.sub(s.pos).horizontal().length() >= 256.
            && s.on_ground && !s.in_water && !s.on_fire && !s.in_lava
            && s.health >= 16. && s.food >= 14 && !s.dead && s.menu.is_none()
            && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 3
    }

    fn ocean_target(&self, s: &Snapshot) -> Option<Vec3> {
        let stage = self.stages.get(self.index)?;
        if !matches!(stage.s("goal"), Some("dragon" | "credits"))
            || !stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits"))
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || !s.in_world || s.dead || s.screen_open || !s.pos.is_finite()
        { return None; }
        let p = self.endgame.approach_target()?;
        Some(Vec3::new(p.x, s.pos.y, p.z))
    }

    fn report(&self, s: &Snapshot) -> Json {
        Json::obj()
            .with("active", true)
            .with("phase", self.phase)
            .with("complete", false)
            .with("steps", self.steps)
            .with("attempts", self.attempts)
            .with("lakeLegs", self.lake_legs)
            .with("deepLakeLegs", self.deep_lake.total_legs())
            .with("deepLakeProbe", self.deep_lake.report())
            .with("deepLakeRelocated", self.deep_lake.relocated())
            .with("conventionalBankMisses", self.deep_lake.misses())
            .with("rebuiltLakeLimit", self.rebuilt_lake_limit)
            .with("lakeStalls", self.lake_recovery.retries)
            .with("lavaOverlapStop", self.lava_survey.exhausted)
            .with("lakeRearmed", self.lake_rearmed)
            .with("reclaim", self.reclaim.report())
            .with("rest", self.rest.report())
            .with("bedSupply", self.bed_supply.report())
            .with("portalCamp", self.portal_camp.report())
            .with("gravelRolls", self.gravel.report(s))
            .with("fleece", self.fleece.report())
            .with("dragonPhase", s.dragon_phase.map(u32::from))
            .with("dayTime", s.day_time)
            .with("canSleepNow", s.can_sleep_now)
            .with("sleepingHead", s.sleeping_head.map(|p| p.arr()))
            .with("dragonCycle", self.endgame.cycle_report())
            .with("stronghold", self.endgame.stronghold_report())
            .with("netherShelf", (s.in_world && s.dimension == self.dimension
                && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether"))
                .then(|| self.endgame.shelf_report()))
            .with("basaltCrossing", (s.in_world && s.dimension == self.dimension
                && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether"))
                .then(|| self.sea.report()))
            .with("compactEdgeTrace", self.speedcast.edge_report())
            .with("speedcastTrace", self.speedcast.mould_report())
            .with("lavaSurvey", self.speedcast.lava_report())
            .with("waterSurvey", self.speedcast.water_report())
            .with("boat", self.boat.report())
            .with("island", self.island.report())
            .with("stage", self.index)
            .with("stageCount", self.stages.len())
            .with("dimension", s.dimension.as_str())
            .with("current", self.stages.get(self.index).cloned())
            .with("lastResult", self.last.clone())
            .with("creativeSeen", self.creative)
            .with("creditsSeen", self.credits)
            .with("visitedEnd", self.visited_end)
            .with("verifiedCheckpoints", self.checkpoints.clone())
            .with("skippedStages", self.skipped.clone())
            .with("failureCount", self.failure_count)
            .with("recentFailures", self.failures.iter().cloned().collect::<Vec<_>>())
            .with("repeatedFailures", self.retries)
            .with("respawns", self.respawns)
            .with("maxRespawns", self.max_respawns)
            .with("deadline", self.deadline)
    }
}
// Private credits replay handshake. A fresh launcher never sets the marker.
// The only accepted input is a previously exhausted counter, never a goal,
// position, inventory item, or a new policy override.
fn replay_marker(instance: &str, s: &Snapshot, marker: Option<&str>) -> Option<&'static str> {
    if !instance.strip_prefix("mineagent-credits-").is_some_and(|n|
        n.len()==1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
        || !s.integrated || s.fleet_lab || !s.in_world || s.dead || s.creative || !s.on_ground
        || s.in_water || s.in_lava || s.on_fire || s.screen_open || s.menu.is_some()
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player")
        || s.count("bucket") < 2 || s.count("water_bucket") != 0 || s.count("flint_and_steel")==0
    { return None; }
    match marker {
        Some("spent48") => Some("spent48"),
        Some("stalled8") => Some("stalled8"),
        _ => None,
    }
}

fn apply_replay(c: &mut Campaign, s: &Snapshot, a: &Json, marker: Option<&str>) -> bool {
    if marker.is_none() || marker != a.s("resumeLake") || a.s("goal") != Some("credits")
        || a.b("freshWorld") != Some(true) || a.b("portalCamp") != Some(false)
        || ["stages","lakeSearchLegs","surveyLakes","speedcast","explore"].iter().any(|k|a.get(k).is_some())
    { return false; }
    match marker {
        Some("spent48") => c.lake_legs = Campaign::DEFAULT_LAKE_LEGS,
        Some("stalled8") => c.lake_recovery = LakeRecovery {
            origin: Some(s.feet()), retries: LakeRecovery::LIMIT,
            stalled_kit: Some(LakeKit::observed(s)), ..Default::default()
        },
        _ => return false,
    }
    true
}

impl Brain {
    fn replay_capability(&self, s: &Snapshot) -> Option<&'static str> {
        if self.campaign_result.s("phase") != Some("idle") { return None; }
        let marker = std::env::var("MINEAGENT_RESUME_LAKE").ok()?;
        replay_marker(&self.instance, s, Some(&marker))
    }

    pub(super) fn campaign_start(&mut self, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Json {
        if self.campaign.is_some()
            || self.nav_task.is_some()
            || self.mission.is_some()
            || self.extra.busy()
            || self.jobs.running().is_some()
            || self.combat.order.is_some()
            || self.eating.is_some()
            || self.flight.as_ref().is_some_and(|f| !f.finished())
        {
            return err("busy", "Stop existing work first");
        }
        if s.creative || s.dead || !s.in_world || s.screen_open || s.menu.is_some() || !s.pos.is_finite() {
            return err("not_ready", "Start in survival with menus closed");
        }
        if ["autoRespawn", "autoShelter"]
            .iter()
            .any(|k| a.get(k).is_some_and(|v| !matches!(v, Json::Bool(_))))
            || a.get("maxRespawns").is_some()
                && !a
                    .f("maxRespawns")
                    .is_some_and(|n| n.fract() == 0. && (1.0..=5.0).contains(&n))
        {
            return err(
                "invalid_arguments",
                "Expected boolean autoRespawn / autoShelter and maxRespawns 1..5",
            );
        }
        if a.s("goal") == Some("credits") && a.get("stages").is_some() {
            return err(
                "invalid_arguments",
                "Specify credits as the final stage when using a stages array",
            );
        }
        let mut stages = match a.get("stages") {
            None => vec![a.clone()],
            Some(Json::Arr(v)) if !v.is_empty() && v.len() <= 128 => v.clone(),
            _ => return err("invalid_arguments", "Expected 1 to 128 stages"),
        };
        for key in ["allowParkour", "allowSprint"] {
            if std::iter::once(a).chain(stages.iter()).any(|j|
                j.get(key).is_some() && j.b(key).is_none())
            {
                return err("invalid_arguments", "Expected boolean surface movement settings");
            }
            if a.b(key) == Some(false) {
                for stage in &mut stages { stage.set(key, false); }
            }
        }
        for (i, stage) in stages.iter().enumerate() {
            for key in ["endBeds", "suppliedBedCycle", "suppliedElevatedCycle", "portalCamp"] {
                if stage.get(key).is_some_and(|v| !matches!(v, Json::Bool(_))) {
                    return err("invalid_arguments", "Expected boolean bed and portal camp settings");
                }
            }
            if stage.b("suppliedElevatedCycle") == Some(true)
                && stage.b("suppliedBedCycle") != Some(true)
            {
                return err("invalid_arguments", "Elevated trials require a supplied bed trial");
            }
            if stage.b("suppliedBedCycle") == Some(true)
                && (!s.integrated || !s.fleet_lab || stage.b("freshWorld") == Some(true))
            {
                return err("invalid_arguments", "Supplied bed trials require a separate local FleetLab");
            }
            if stage.get("lakeSearchLegs").is_some()
                && !stage.f("lakeSearchLegs").is_some_and(|n| n.fract() == 0. && (0.0..=256.0).contains(&n))
            {
                return err("invalid_arguments", "Expected lakeSearchLegs from 0 through 256");
            }
            if stage.get("failurePolicy").is_some()
                && !matches!(stage.s("failurePolicy"), Some("recover" | "retry" | "stop"))
                || stage.get("retryLimit").is_some()
                    && !stage
                        .f("retryLimit")
                        .is_some_and(|n| n.fract() == 0. && (0.0..=10000.0).contains(&n))
            {
                return err(
                    "invalid_arguments",
                    "Expected failurePolicy recover, retry or stop and retryLimit 0..10000",
                );
            }
            for key in ["when", "unless"] {
                if stage.get(key).is_some_and(|check| {
                    check
                        .as_array()
                        .is_none_or(|v| evaluate(s, w, &self.events, v).is_err())
                }) {
                    return err("invalid_arguments", "Invalid stage conditions");
                }
            }
            match stage.s("goal") {
                Some("credits")
                    if i + 1 == stages.len() && stage.get("when").is_none() && stage.get("unless").is_none() => {}
                Some("route")
                    if stage
                        .get("waypoints")
                        .and_then(Json::as_array)
                        .is_some_and(|v| !v.is_empty() && v.len() <= 64 && v.iter().all(|p| pos_arg(p).is_some())) => {}
                Some("resource" | "food" | "tools" | "iron" | "portal" | "eyes" | "dragon") => {
                    let r = crate::progression::plan(s, w, &self.events, stage);
                    if r.get("error").is_some() {
                        return r;
                    }
                }
                _ => {
                    return err(
                        "invalid_arguments",
                        "Invalid goal or route. Credits must be unconditional and last",
                    );
                }
            }
        }
        let mut c = Campaign {
            stages,
            index: 0,
            attempts: 0,
            steps: 0,
            limit: a.i("maxAttempts").unwrap_or(2048).clamp(1, 10000) as u32,
            deadline: s.millis + a.i("seconds").unwrap_or(21600).clamp(10, 86400) as u64 * 1000,
            next: 0,
            awaiting: false,
            last: Json::Null,
            phase: "planning",
            checkpoints: Vec::new(),
            skipped: Vec::new(),
            failures: VecDeque::new(),
            failure_count: 0,
            retries: 0,
            stage_failures: 0,
            entered: false,
            last_failure: String::new(),
            interrupted_bank: None,
            death: None,
            reclaim: Default::default(),
            campaign_input: None,
            respawns: 0,
            max_respawns: if a.b("autoRespawn") == Some(true) {
                a.i("maxRespawns").unwrap_or(2) as u32
            } else {
                0
            },
            shelter: a.b("autoShelter") == Some(true),
            rest: Default::default(),
            bed_supply: Default::default(),
            portal_camp: Default::default(),
            fleece: Default::default(),
            shelter_after: 0,
            evade: Navigator::default(),
            retry_evade: 0,
            pursuers: Vec::new(),
            pillager_gap: None,
            cover_after: 0,
            pack: Default::default(),
            refuge: Default::default(),
            nether_meal: Default::default(),
            melee_runner: None,
            work_after: 0,
            exit_observed: None,
            visited_end: false,
            creative: false,
            credits: false,
            search_origin: None,
            survey_pending: None,
            bearing: 0,
            heading: 0,
            resurvey: 0,
            scout_hint: Json::Null,
            stair_exit: None,
            forage: Default::default(),
            barter: Default::default(),
            bastion: Default::default(),
            gold: Default::default(),
            gold_pin: None,
            portal_alcove: Default::default(),
            portal_memory: Default::default(),
            sea: Default::default(),
            gateway: Default::default(),
            gate_return: Default::default(),
            shore: None,
            gravel: Default::default(),
            endgame: Default::default(),
            travel: Default::default(),
            island: Default::default(),
            channel: Default::default(),
            boat: Default::default(),
            boat_probe: 0,
            timber_probe: 0,
            timber_attempts: 0,
            detour: Default::default(),
            trail: Default::default(),
            deep_lake: Default::default(),
            mine_handoffs: 0,
            departure: Default::default(),
            revisit: Default::default(),
            entry: None,
            casting: Default::default(),
            speedcast: Default::default(),
            cast_after: 0,
            lake_legs: 0,
            lava_start: None,
            lost_lake_kit: None,
            rebuilt_lake_limit: None,
            lake_recovery: Default::default(),
            lava_survey: Default::default(),
            lake_rearmed: false,
            ignition_approached: false,
            ignition_recycled: false,
            ignition_crafted: false,
            return_for_handles: false,
            ore_surveys: Vec::new(),
            shelf_attempts: Vec::new(),
            ore_mouth: None,
            wet_probe: None,
            food_legs: VecDeque::new(),
            surface_surveys: VecDeque::new(),
            timber_history: Default::default(),
            last_survey: None,
            stationary_surveys: 0,
            stone_loop: None,
            dune_stair: Vec::new(),
            trunk_attempt: None,
            dimension: s.dimension.clone(),
        };
        let replay = a.get("resumeLake").is_some();
        if replay && !apply_replay(&mut c, s, a, self.replay_capability(s)) {
            return err("invalid_arguments", "Unsupported credits continuation");
        }
        let mut r = c.report(s);
        if replay { r.set("resumeLake", a.s("resumeLake")); }
        self.campaign = Some(c);
        self.loop_stopped = false;
        self.extra.paused = false;
        self.event("campaign_started", r.clone());
        r
    }
    // A cheap entry tag survives a task switch inside Brain::tick. Build
    // the detailed exit record only for a new peak or a slow tick.
    pub fn timing_lane(&self) -> (&'static str, &'static str, Option<&'static str>) {
        let phase = self.campaign.as_ref().map_or("idle", |c| c.phase);
        let task = match &self.nav_task {
            Some(NavTask::Mine { .. }) => "mine",
            Some(NavTask::Follow { .. }) => "follow",
            Some(NavTask::Goto) => "goto",
            None if self.combat.engaged() => "combat",
            None if self.workshop.busy() => "workshop",
            None if self.mission.is_some() => "mission",
            None => "idle",
        };
        (phase, task, self.nav.moves.get(self.nav.index).map(|m| m.kind.name()))
    }

    pub fn timing_context(&self) -> Json {
        let (phase, task, movement) = self.timing_lane();
        let campaign = self.campaign.as_ref();
        let mission = self.mission.as_ref().map(|_| self.mission_status());
        let last = campaign.map(|c| &c.last);
        let next = mission.as_ref().and_then(|m| m.get("next"))
            .or_else(|| last.and_then(|r| r.get("next")));
        let nav = self.nav.status();
        Json::obj()
            .with("phase", phase).with("task", task).with("move", movement)
            .with("missionPhase", mission.as_ref().and_then(|m| m.s("phase")))
            .with("strategy", last.and_then(|r| r.s("strategy")))
            .with("attempt", campaign.map(|c| c.attempts))
            .with("action", last.and_then(|r| r.s("action")))
            .with("step", next.and_then(|r| r.s("kind")))
            .with("resource", next.and_then(|r| r.get("lookFor")).and_then(Json::as_array)
                .and_then(|ids| ids.first()).and_then(Json::as_str))
            .with("planning", nav.b("planning")).with("expanded", nav.i("searchExpanded"))
            .with("replans", self.nav.replans).with("combat", self.combat.engaged())
            .with("workshop", self.workshop.busy())
    }

    pub(super) fn campaign_status(&self, s: &Snapshot) -> Json {
        match &self.campaign {
            Some(c) => {
                let mut r = c.report(s);
                if c.awaiting {
                    let m = self.mission_status();
                    r.set("steps", c.steps as i64 + m.i("steps").unwrap_or(0));
                    r.set("mission", m.clone());
                    if m.b("active") == Some(true) {
                        r.set("phase", m.s("phase").unwrap_or("planning"));
                    }
                }
                if c.refuge.active() {
                    r.set("phase", "pillar_refuge");
                } else if c.evade.active() {
                    r.set("phase", "evading_mobs");
                    r.set("retreat", c.evade.status());
                }
                r
            }
            None => {
                let mut r = self.campaign_result.clone();
                if let Some(marker) = self.replay_capability(s) {
                    r.set("resumeLakeCapability", marker);
                }
                r
            }
        }
    }
    pub(super) fn end_campaign(&mut self, reason: &str, s: &Snapshot) {
        if let Some(mut c) = self.campaign.take() {
            if c.awaiting {
                c.last = self.mission_status();
                c.steps += c.last.i("steps").unwrap_or(0) as u32;
            }
            let result = c
                .report(s)
                .with("active", false)
                .with("phase", reason)
                .with("complete", reason == "completed" && c.index == c.stages.len());
            self.campaign_result = result.clone();
            self.event("campaign_ended", result);
        }
    }
    pub(super) fn campaign_tick(&mut self, s: &Snapshot, w: &dyn BlockView) {
        let Some(mut c) = self.campaign.take() else {
            return;
        };
        // Higher-priority reflexes can consume a tick. Never replay skipped movement.
        c.campaign_input = None;
        c.gateway.observe(s, w, &c.dimension, c.index, &c.stages[c.index]);
        c.gate_return.poll(s, w, &c.stages[c.index]);
        if s.in_world && !s.dimension.is_empty() && c.dimension != s.dimension {
            c.reclaim = Default::default();
            c.lost_lake_kit = None;
            // Absolute navigation targets and outstanding clicks belong to
            // the previous world. Keep the campaign and its portal memory.
            self.stop_all("dimension_changed");
            if c.awaiting {
                c.steps += self.mission_status().i("steps").unwrap_or(0) as u32;
                c.awaiting = false;
            }
            c.last = Json::obj().with("phase","dimension_changed").with("from",c.dimension.as_str());
            c.sea = Default::default();
            c.dimension.clone_from(&s.dimension);
            c.travel = Default::default();
            c.entry = None;
            c.ore_surveys.clear();
            c.wet_probe = None;
            c.ore_mouth = None;
            c.last_survey = None;
            c.evade.stop();
            c.pursuers.clear();
            c.pillager_gap = None;
            c.cover_after = 0;
            c.melee_runner = None;
            c.work_after = 0;
            c.retry_evade = 0;
            c.reset_stage_routes();
            c.casting = Default::default();
            c.speedcast = Default::default();
            c.next = s.millis + 250;
            c.phase = "replanning";
        }
        if c.phase == "endgame" && c.last.s("strategy") == Some("reuse_return_gate")
            && matches!(self.nav_task, Some(NavTask::Goto)) && !c.gateway.route_open(s, w)
        {
            self.nav.stop();
            self.nav_task = None;
            c.phase = "replanning";
            c.next = s.millis + 250;
        }
        // Interrupt only the current mould walk. Ordinary combat, evasion
        // and meal controls retain priority over the resumed cast.
        if c.phase == "speedcasting" && c.last.s("action") == Some("baritone.goto")
            && matches!(self.nav_task, Some(NavTask::Goto)) && c.speedcast.interrupt_walk(s)
        {
            self.nav.stop();
            self.nav_task = None;
            c.next = s.millis;
        }
        // Aiming at a portal's upper cell can trigger repeated jumps. Stop
        // approaching as soon as the feet intersect the aperture.
        if c.phase == "endgame" && s.in_world && matches!(self.nav_task, Some(NavTask::Goto))
            && c.last.s("strategy") != Some("leave_return_gate")
            && matches!(c.last.get("next").and_then(|n|n.s("kind")), Some("enter_portal" | "return"))
            && w.block(s.feet()).is_some_and(|b| b.id == "nether_portal")
        {
            self.nav.stop();
            self.nav_task = None;
            c.next = s.millis + 250;
            c.phase = "in_portal";
        }
        // Only a completed paid walk counts. A replanned ore face, a
        // retreat or an interrupted walk must not mark an unseen endpoint.
        if self.nav_task.is_none() || c.phase != "exploring" {
            let arrived = c.phase == "exploring" && matches!(self.nav.state, NavState::Arrived)
                && c.last.s("strategy") == Some("surface_forage")
                && s.on_ground && s.in_world && !s.dead && !s.in_water && !s.in_lava;
            c.lava_survey.finish(arrived.then(|| s.feet()));
        }
        c.endgame.observe(s, w);
        // A dry burn escape took control of movement on the previous
        // tick. Never resume the old supply walk straight back into the
        // volley. Leave the hunt, its drop receipts and gate trail intact.
        if s.on_fire && self.combat.state == "burn_retreat"
            && c.phase == "endgame" && !c.awaiting && !c.barter.active()
            && c.last.s("action") == Some("baritone.goto") && c.last.s("strategy").is_none()
            && matches!(c.last.get("next").and_then(|n| n.s("kind")), Some("fortress" | "pearls"))
            && matches!(c.stages[c.index].s("goal"), Some("credits" | "eyes" | "dragon"))
            && c.stages[c.index].b("freshWorld") == Some(true)
            && s.integrated && s.dimension.trim_start_matches("minecraft:") == "the_nether"
            && matches!(self.nav_task, Some(NavTask::Goto)) && self.mission.is_none()
            && !self.extra.paused && self.combat.order.is_none() && self.combat.guard.is_none()
        {
            self.nav.stop();
            self.nav_task = None;
            c.phase = "replanning";
            c.last.set("interrupted", "burn_retreat");
            c.next = s.millis.saturating_add(250);
        }
        self.nether_wait_meal(&mut c, s, w);
        if c.phase == "endgame" && c.last.s("action") == Some("combat.start_entity")
            && self.combat.guard.is_none() && !self.combat.paused
            && let Some(order) = self.combat.order.as_ref()
            && !order.continuous && order.request_id.is_none()
            && let crate::combat::TargetSpec::Entity(id) = &order.target
            && c.endgame.release_blaze(s, w, id)
        {
            self.combat.stop(true, "blaze_left_deck");
            c.next = s.millis;
        }
        let stage = &c.stages[c.index];
        let rest_enabled = c.shelter && stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true)
            && (c.entered || stage.get("when").is_none() && stage.get("unless").is_none());
        c.forage.allow_kitchen = stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true)
            && stage.b("allowBreak").unwrap_or(true)
            && stage.b("allowPlace").unwrap_or(true);
        c.forage.allow_rabbit_sprint = c.forage.allow_kitchen && self.extra.settings.allow_sprint
            && stage.b("allowSprint") != Some(false);
        c.forage.prefer_wool = c.forage.allow_kitchen && stage.b("endBeds") != Some(false);
        let recording = stage.b("allowBreak").unwrap_or(stage.s("goal")==Some("credits"))
            && (matches!(self.nav_task, Some(NavTask::Mine { .. }))
                || c.phase == "exploring" && matches!(c.last.s("strategy"),
                    Some("stone_stair" | "shaft_down" | "prospect_level" | "change_stair_origin" | "deep_lake_probe" | "rejoin_lake_probe")));
        c.trail.observe(s,w,recording);
        if !recording && (c.phase == "exploring" || c.evade.active())
            && matches!(c.last.s("strategy"), Some("leave_stone_stair" | "cut_return_step" | "reach_return_step" | "shaft_up"))
        {
            c.trail.observe_egress(s, w);
        }
        if recording && c.forage.allow_kitchen {
            c.forage.observe_quarry_gravel(s, w);
        }
        c.revisit.observe(s);
        c.rest.observe(s);
        c.bed_supply.observe(s, w);
        c.portal_camp.observe(s, w);
        c.forage.observe(s);
        if !s.dead && c.forage.allow_kitchen && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld") {
            c.forage.observe_timber(s, w);
        }
        if c.phase == "exploring" && self.nav_task.is_some()
            && matches!(c.last.s("strategy"),Some("surface_forage" | "tree_waypoint" | "approach_trunk" | "approach_field"))
            && (matches!(c.scout_hint.s("kind"),Some("forage" | "select_food"))
                || c.scout_hint.get("lookFor").and_then(Json::as_array).is_some_and(|a|
                    a.iter().any(|v|v.as_str().is_some_and(|id| id.ends_with("_log")))))
        {
            c.forage.observe_bank(s,w);
        }
        if s.dead { c.ore_mouth = None; c.wet_probe = None; }
        if s.dead || !matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld") {
            c.refuge = Default::default();
        }
        if c.stair_exit.as_ref().is_some_and(|(dim, p)| {
            dim != &s.dimension
                || s.dead
                // A deep shaft can exceed the old radius while directly
                // below its mouth. Keep the heading and climb budget, but
                // still expire distant surface trips and lateral escapes.
                || !within_mine(s.feet(), *p)
                || (s.on_ground && s.feet().y >= p.y && !matches!(c.last.s("strategy"), Some("stone_stair" | "shaft_down")))
        }) {
            c.stair_exit = None;
        }
        c.creative |= s.creative;
        // A win screen can also be opened from the menu or developer controls.
        // Require actual contact with a loaded exit aperture in this End visit.
        let in_end = matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end");
        if !s.in_world
            || s.dead
            || !in_end
            || s.entities
                .iter()
                .any(|e| e.short_kind() == "ender_dragon" && e.alive && e.health != Some(0.))
        {
            c.exit_observed = None;
        } else if (!s.screen_open || matches!(s.screen.as_deref(), Some("win" | "minecraft:win"))) && exit_contact(s, w)
        {
            c.exit_observed = Some(s.millis);
        }
        let win = s.in_world
            && !s.dead
            && s.screen_open
            && in_end
            && c.visited_end
            && matches!(s.screen.as_deref(), Some("win" | "minecraft:win"))
            && c.stages[c.index].s("goal") == Some("credits")
            && c.exit_observed.is_some_and(|t| s.millis.saturating_sub(t) <= 3000);
        c.visited_end |= s.in_world && !s.dead && !s.screen_open && in_end;
        if s.in_world
            && !s.dead
            && !s.screen_open
            && c.awaiting
            && self.mission.is_some()
            && matches!(self.nav_task, Some(NavTask::Mine { target: Some(_), .. }))
            && self.nav.replans > 3
        {
            self.end_mission("target_stalled", s);
        }
        // A newly planned path could include a vertical dig. Stop and
        // resurvey before allowing a replacement route to issue inputs.
        if ((c.phase == "endgame" && c.last.b("oceanCut") == Some(true))
            || (c.phase == "exploring"
            && (matches!(c.last.s("strategy"), Some("stone_stair" | "cut_return_step" | "cut_workshop" | "leave_canopy"))
                || c.last.b("surfaceWalk") == Some(true))))
            && self.nav_task.is_some()
            && (self.nav.replans > 0
                || if c.last.s("strategy") == Some("basalt_crossing") {
                    self.nav.moves.get(self.nav.index).is_some_and(|m| !c.sea.valid(s,w,m))
                } else if c.last.s("strategy")==Some("shaft_up") && c.last.b("aquiferLift")==Some(true) {
                    !mineral_exit::retain_lift(s,w,&self.nav.moves,self.nav.index)
                } else if c.last.s("strategy") == Some("leave_aquifer_lip") {
                    !mineral_exit::retain_route(s,w,&self.nav.moves,self.nav.index,self.extra.settings.max_fall>=1)
                } else if c.last.b("mineralExit") == Some(true) {
                    self.nav.moves.get(self.nav.index).is_some_and(|m| !mineral_exit::retain(s,w,m))
                } else if c.last.b("duneReturn")==Some(true) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|!dune::retain(s,w,m))
                } else if c.last.s("strategy")==Some("leave_ridge_shelf") {
                    self.nav.moves.iter().skip(self.nav.index).take(3).any(|m| !ridge::retain(s,w,m))
                } else if c.last.s("strategy") == Some("leave_wet_bank") {
                    !forage_exit::retain_bank_escape(s,w,&self.nav.moves)
                } else if c.last.s("strategy") == Some("leave_timber_pocket") {
                    self.nav.moves.iter().skip(self.nav.index).take(2)
                        .any(|m| !forage_exit::retain_timber_step(s, w, m))
                } else if matches!(c.last.s("strategy"), Some("leave_bank_pocket" | "leave_forage_pocket" | "leave_sand_shelf" | "surface_forage" | "return_lit_gate"))
                    && c.last.b("surfaceWalk") == Some(true) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        return_path::surface_step(s,w,m.from,m.to,m.kind).is_none())
                } else if c.last.b("gravelHeel")==Some(true) {
                    !vertical::retain_heel_exit(s,w,&self.nav.moves)
                } else if c.last.s("strategy")==Some("rejoin_gravel_gallery") {
                    !vertical::retain_gallery(s,w,&self.nav.moves,self.nav.index)
                } else if c.last.b("gravelRamp") == Some(true) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        !vertical::retain_ramp(s,w,m))
                } else if c.last.b("gravelWalk") == Some(true) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        !vertical::retain_gravel_walk(s,w,m))
                } else if c.last.b("duneStair") == Some(true) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        if m.kind == crate::path::MoveKind::Descend {
                            !dune::valid(w,m)
                        } else {
                            return_path::surface_step(s,w,m.from,m.to,m.kind).is_none()
                        })
                } else if c.last.s("strategy") == Some("rejoin_ore_shaft") {
                    self.nav.moves.get(self.nav.index).is_some_and(|m|
                        return_path::dry_step(s,w,m.from,m.to,m.kind).is_none()
                            || return_path::dry_step(s,w,m.to,m.from,crate::path::MoveKind::Descend).is_none())
                } else if matches!(c.last.s("strategy"), Some("rejoin_lake_probe" | "rejoin_obsidian_bank"))
                    || (c.last.s("strategy") == Some("leave_stone_stair") && c.trail.from_surface_probe()) {
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        return_path::dry_step(s,w,m.from,m.to,m.kind).is_none())
                } else if let Some(p) = c.last.get("gravelStair").and_then(pos_arg) {
                    self.nav.moves.get(self.nav.index).is_some_and(|m|
                        !crate::forage::Forage::gravel_step_valid(s,w,m,p))
                } else if c.last.b("gravelBranch") == Some(true) {
                    !vertical::retain_gravel_branch(s,w,&self.nav.moves)
                } else if c.last.b("gravelLift") == Some(true) {
                    !vertical::retain_gravel_exit(s, w, &self.nav.moves)
                } else if c.last.s("strategy")==Some("shelf_descent") && c.last.b("archerDetour")==Some(true) {
                    self.extra.settings.max_fall<1 || !super::prospect::archer::retain(s,w,&self.nav.moves)
                } else if c.last.s("strategy") == Some("shelf_descent") {
                    let mineral = if c.last.b("diamondShelf")==Some(true) { Mineral::Diamond }
                        else if c.last.b("ironShelf")==Some(true) { Mineral::Iron }
                        else { Mineral::Obsidian };
                    self.nav.moves.iter().skip(self.nav.index).take(2).any(|m|
                        m.kind == crate::path::MoveKind::Ascend && !return_path::still_safe(s,w,m)
                        || !super::prospect::shelf::retain(s,w,m,mineral))
                } else if c.last.s("strategy") == Some("shaft_down") {
                    // The executor may advance over the completed move and
                    // issue the next swing on this very landing tick.
                    s.on_ground && w.block(s.feet().down()).is_some_and(|b| b.standable())
                        && self.nav.moves.iter().skip(self.nav.index).find(|m| m.from == s.feet())
                            .is_some_and(|m| !vertical::retain_descent(s,w,m))
                } else {
                    self.nav.moves.get(self.nav.index).is_some_and(|m| {
                        m.breaks.contains(&s.feet().down()) && w.block(s.feet().down()).is_some_and(|b| b.standable())
                            && !(c.last.s("strategy") == Some("leave_canopy")
                                && m.kind == crate::path::MoveKind::Downward
                                && vertical::trunk(s,w).is_some_and(|checked| checked.to == m.to))
                    })
                })
        {
            self.nav.stop();
            self.nav_task = None;
        }
        // A fortress search can pass a newly spawned blaze before its
        // next waypoint. Only interrupt the search, never a retreat, loot
        // retrieval, defensive equipment route or active interaction.
        if c.phase=="endgame" && c.last.s("action")==Some("baritone.goto")
            && c.last.s("strategy").is_none()
            && c.last.get("next").and_then(|n|n.s("kind"))==Some("fortress")
            && matches!(stage.s("goal"),Some("credits"|"eyes"|"dragon")) && stage.b("freshWorld")==Some(true)
            && !self.extra.paused && !self.extra.busy() && s.in_world && !s.screen_open && s.menu.is_none()
            && self.combat.order.is_none() && self.combat.guard.is_none() && self.mission.is_none()
            && self.reflexes.active.is_none() && self.eating.is_none() && !self.workshop.busy()
            && !c.evade.active() && matches!(self.nav_task,Some(NavTask::Goto))
            && let Some((tool,args))=c.endgame.intercept_blaze(s,w)
        {
            self.nav.stop();
            self.nav_task=None;
            let reply=self.call_inner(&tool,&args,s,w);
            if reply.get("error").is_some(){c.phase="replanning";c.next=s.millis;}
            c.last=Json::obj().with("action",tool).with("reply",reply).with("strategy","blaze_intercept");
        }
        // Check the active path between mission polls. The endgame policy
        // exempts outward movement through the edge of an existing cloud.
        if in_end && c.phase == "endgame" && s.in_world && !s.dead && !s.screen_open
            && !self.extra.paused && self.mission.is_none() && self.combat.order.is_none()
            && matches!(self.nav_task, Some(NavTask::Goto))
            && let Some(next) = (match self.nav.goal {
                Some(Goal::Block(p)) if c.last.s("strategy") == Some("breath_escape") => Some(p),
                _ => self.nav.moves.iter().skip(self.nav.index).take(3).last()
                    .map(|m| m.to).or_else(|| match self.nav.goal {
                        Some(Goal::Block(p)) => Some(p), _ => None,
                    }),
            })
            && c.endgame.interrupt_for_breath(s, next)
        {
            if c.last.s("strategy") == Some("cycle_approach") {
                c.endgame.cycle_approach_interrupted();
            }
            self.nav.stop();
            self.nav_task = None;
            c.phase = "replanning";
            c.next = s.millis;
            if let Some((tool, args)) = c.endgame.breath_dodge(s, w)
                && tool == "baritone.goto" && args.b("breathEscape") == Some(true)
            {
                let reply = self.call_inner(&tool, &args, s, w);
                if reply.get("error").is_none() {
                    c.phase = "endgame";
                    c.last = Json::obj().with("action", tool).with("reply", reply)
                        .with("strategy", "breath_escape");
                }
            }
        }
        // The jaw can rotate through reach before the last flank step.
        // Give breath escape priority and bind contact to the original leg.
        let survey_pass = c.last.s("strategy") == Some("dragon_survey");
        if in_end && c.phase == "endgame" && (survey_pass || c.last.s("strategy") == Some("perch_approach"))
            && !self.extra.paused && !s.screen_open && s.menu.is_none()
            && self.mission.is_none() && self.combat.order.is_none()
            && self.reflexes.active.is_none() && self.eating.is_none()
            && matches!(self.nav_task, Some(NavTask::Goto))
            && let Some(Goal::Block(to)) = self.nav.goal
            && let Some((tool, args)) = (if survey_pass {
                // A head can pass through bow range mid-sector. Match the
                // exact live leg, never a replacement escape or recovery.
                c.last.get("reply").and_then(|r| r.get("goal")).and_then(pos_arg)
                    .filter(|p| *p == to && !self.extra.busy() && !self.workshop.busy()
                        && self.combat.guard.is_none() && !c.evade.active())
                    .and_then(|_| c.last.get("next"))
                    .and_then(|plan| c.endgame.survey_pass(s, w, plan))
            } else {
                c.endgame.perch_contact(s, w, to)
            })
            && tool == "combat.start_entity"
        {
            self.nav.stop();
            self.nav_task = None;
            let reply = self.call_inner(&tool, &args, s, w);
            if reply.get("error").is_some() {
                c.phase = "replanning";
                c.next = s.millis;
            }
            c.last = Json::obj().with("action", tool).with("reply", reply)
                .with("strategy", if survey_pass { "flight_intercept" } else { "perch_contact" });
        }
        // Only interrupt an ordinary staging orbit. Never preempt a
        // breath escape, recovery destination, or an active approach.
        if in_end && c.phase == "endgame" && c.last.s("strategy") == Some("cycle_orbit")
            && matches!(self.nav_task, Some(NavTask::Goto)) && !self.extra.paused
            && self.mission.is_none() && self.combat.order.is_none()
            && self.reflexes.active.is_none() && self.eating.is_none()
            && c.endgame.interrupt_cycle_orbit(s,w) {
            self.nav.stop();
            self.nav_task = None;
            c.next = s.millis;
            c.phase = "replanning";
        }
        // A long solved leg can hit shore between mission handoffs. Only
        // interrupt XZ travel. An exact tread can be the first excavation
        // at the bank, even while the water ahead still looks navigable.
        if c.phase == "endgame" && matches!(self.nav_task, Some(NavTask::Goto))
            && matches!(self.nav.goal, Some(Goal::Xz { .. }))
            && s.tick >= c.boat_probe && !self.extra.paused
        {
            c.boat_probe = s.tick.saturating_add(3);
            if c.shore_entry(s,w)
                || c.ocean_target(s).is_some_and(|target| {
                    if c.boat.wants(s,w,target) { return true; }
                    if c.boat.needs_reserve() && c.timber_window(s,target) {
                        if crate::boat::reserve_log(s,w).is_some() { return true; }
                        c.timber_probe = s.tick.saturating_add(15);
                    }
                    false
                })
            {
                self.nav.stop();
                self.nav_task = None;
                c.travel.finish(s,false);
                c.phase = "shoreline";
                c.next = s.millis;
            } else if c.travel.avoid_drop(s,w,self.nav.moves.get(self.nav.index..).unwrap_or_default())
                || c.travel.leave_tunnel(s,w,&c.stages[c.index],self.nav.moves.get(self.nav.index..).unwrap_or_default())
            {
                self.nav.stop();
                self.nav_task = None;
                c.travel.finish(s,false);
                c.phase = "replanning";
                c.next = s.millis;
            }
        }
        // A rejected pinned tree must never turn into an area search.
        if c.phase == "boat_supply" && matches!(self.nav_task, Some(NavTask::Mine { target: None, mined: 0, .. })) {
            self.nav.stop();
            self.nav_task = None;
        }
        // navigate() clears the task on both failure and arrival. Record
        // terminal failures before the next mission can replace the goal.
        if self.nav_task.is_none() || c.phase != "endgame" {
            let failed = c.phase == "endgame" && matches!(self.nav.state, NavState::Failed(_));
            if c.travel.finish(s, failed) && failed {
                self.campaign_failure(&mut c, s, "navigation_failed", &Json::obj().with("kind", "stronghold"));
            }
        }
        // Stop a scouting leg when a resource comes into reach or progress stalls.
        if matches!(c.phase, "exploring" | "foraging" | "endgame")
            && s.in_world
            && !s.dead
            && !s.screen_open
            && self.nav_task.is_some()
            && s.millis >= c.resurvey
        {
            let mut found = false;
            // A visible stone face below the lip is not necessarily a
            // reachable work site. Finish the short protected stair first.
            if c.phase == "exploring"
                && !matches!(
                    c.last.s("strategy"),
                    Some("stone_stair" | "shaft_up" | "shaft_down" | "leave_canopy" | "leave_stone_stair" | "cut_return_step" | "leave_aquifer_lip" | "cut_workshop" | "change_stair_origin" | "rejoin_lake_probe")
                )
                // After repeated surveys from the same cell, let navigation
                // reach a different stance before retrying the visible face.
                && (c.stationary_surveys < 2 || c.last_survey != Some(crate::path::executor::standing_pos(s, w)))
                && let Some(ids) = c.scout_hint.get("lookFor").and_then(Json::as_array)
            {
                // A gravel scout can finish with the gravel already in the
                // pack. Brake on a dry site between waypoints, then let the
                // normal planner revalidate the live stance, kit and goal.
                if c.scout_hint.b("forFlint") == Some(true) && s.integrated
                    && matches!(c.last.s("strategy"), Some("surface_forage" | "change_bearing"
                        | "survey_gravel_valley" | "leave_sand_shelf" | "approach_gravel"))
                    && s.food > 10 && s.count("flint") == 0 && s.count("iron_ingot") > 0
                    && s.count("gravel") > 0 && crate::speedcast::igniter(s).is_none()
                    && let Some(stage) = c.stages.get(c.index)
                    && stage.s("goal") == Some("credits") && stage.b("freshWorld") == Some(true)
                    && c.gravel.survey_site(s, w, &c.scout_hint, stage).is_some()
                {
                    found = true;
                    c.next = s.millis + 200;
                    c.last.set("strategy", "settle_for_gravel");
                }
                let conventional = ids.iter().any(|id| id.as_str().is_some_and(|v|
                    v.trim_start_matches("minecraft:") == "obsidian"));
                if !found && matches!(c.last.s("strategy"), Some("surface_forage" | "survey_bank"))
                    && ids.iter().any(|id| id.as_str() == Some("lava"))
                    && (conventional || c.scout_hint.b("seekLake") == Some(true))
                    && s.millis >= c.cast_after
                    && let Some(stage) = c.stages.get(c.index)
                    && lava_survey::Survey::automatic(stage) && stage.b("fastStart") == Some(true)
                    && let Some(rim) = c.speedcast.moving_rim(s,w)
                {
                    found = true;
                    c.next = s.millis + 200;
                    c.last.set("strategy","settle_for_lava");
                    c.last.set("visibleRim",rim.arr());
                }
                // The level iron leg follows a failed six-block gather survey.
                // Seeing the rejected face again while cutting the first tread
                // used to cancel the approach before the miner could move.
                // Wait for two cells of progress or a height change. Arrival
                // still triggers a fresh survey, even on a one-cell route.
                let retry_origin = c.last_survey.filter(|origin| {
                    c.last.s("strategy") == Some("prospect_level")
                        && c.scout_hint.i("nearbyMatches").unwrap_or(0) > 0
                        && origin.y == s.feet().y
                        && origin.dist_sqr(s.feet()) < 4
                });
                'scan: for y in -2..=3 {
                    if found { break; }
                    for dx in -3..=3 {
                        for dz in -3..=3 {
                            let p = s.feet().offset(dx, y, dz);
                            if let Some(b) = w.block(p)
                                && ids
                                    .iter()
                                    .any(|id| id.as_str().is_some_and(|v| v.trim_start_matches("minecraft:") == b.id))
                                && !(matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore")
                                    && retry_origin.is_some_and(|origin| origin.dist_sqr(p) <= 36))
                                && (!conventional || !matches!(b.id.as_str(), "water" | "lava")
                                    || crate::speedcast::Speedcast::mining_source(w, p, b.id == "water"))
                                && crate::clear_area::visible_target(w, s.eye(), p)
                            {
                                found = true;
                                break 'scan;
                            }
                        }
                    }
                }
            }
            if c.phase == "exploring"
                && c.last.s("strategy") == Some("surface_forage")
                && matches!(c.scout_hint.s("kind"), Some("forage" | "select_food"))
                && s.on_ground
                && c.forage.hunt_available(s, w)
            {
                found = true;
            }
            if c.phase == "foraging" && c.last.s("strategy") == Some("approach_herd")
                && c.last.s("action") == Some("baritone.goto") && c.forage.close_prey(s, w)
            {
                found = true;
            }
            // Keep resurveying for exposed ore during the longer walk back.
            // A checked gallery can cross a long landing between flights.
            // Keep the movement watchdog and replan limit active throughout.
            let long_return = c.last.s("strategy") == Some("leave_stone_stair")
                && c.last.b("surfaceWalk") == Some(true)
                && self.nav.moves.len() > 24;
            let timeout = if c.last.b("duneStair") == Some(true) || c.last.b("duneReturn") == Some(true)
                || c.last.s("strategy")==Some("leave_aquifer_lip") && self.nav.moves.len()>3
            {
                // One fixed budget for the planned stair or gallery cuts; normal
                // stuck/replan detection still applies throughout.
                12000 + self.nav.moves.iter().map(|m| m.breaks.len() as u64).sum::<u64>() * 1250
            } else if c.last.s("strategy")==Some("leave_ridge_shelf") {
                35_000
            } else if long_return || c.last.s("strategy") == Some("revisit_iron") {
                12000 + 300 * self.nav.moves.len().min(96) as u64
            } else { 12000 };
            let stalled = c.travel.stalled(s, self.nav.replans)
                .unwrap_or(self.nav.replans > 2 || s.millis > c.next + timeout);
            if found || stalled {
                if !found {
                    let kind = if c.travel.finish(s, true) { "stronghold" } else { "scout" };
                    self.campaign_failure(&mut c, s, "navigation_stalled", &Json::obj().with("kind", kind));
                }
                self.nav.stop();
                self.nav_task = None;
            }
            c.resurvey = s.millis + 600;
        }
        let reason = if c.creative {
            Some("creative_detected")
        } else if !s.in_world {
            Some("world_left")
        } else if s.millis >= c.deadline {
            Some("timeout")
        } else if win {
            c.credits = true;
            self.checkpoint(&mut c, s, Json::obj().with("screen", "win").with("exitPortal", true));
            Some("completed")
        } else if s.dead || c.death.is_some() {
            self.recover_death(&mut c, s)
        } else if s.sleeping_head.is_some() {
            c.phase = "sleeping";
            None
        } else if s.screen_open
            || s.menu.is_some()
            || !s.pos.is_finite()
            || c.gold_pin.is_some()
            || c.portal_alcove.active()
            || c.boat.active()
            || c.evade.active()
            || c.refuge.active()
            || s.millis < c.work_after
            || c.gravel.active()
            || self.extra.paused
            || self.extra.busy()
            || self.nav_task.is_some()
            || self.combat.order.is_some()
            || self.mission.is_some()
            || self.eating.is_some()
            || self.workshop.busy()
            || self.reflexes.active.is_some()
        {
            None
        } else if c.phase=="island_departure" && !c.awaiting && !c.reclaim.active()
            && self.combat.guard.is_none() && self.clear.is_none() && self.jobs.running().is_none()
            && let Some(input)=c.island.tick(s,w)
        {
            c.campaign_input=Some(input);
            c.next=s.millis;
            None
        } else if c.phase=="crossing_channel" && !c.awaiting && !c.reclaim.active()
            && self.combat.guard.is_none() && self.clear.is_none() && self.jobs.running().is_none()
            && let Some(input)=c.channel.tick(s,w)
        {
            c.campaign_input=Some(input);
            c.next=s.millis;
            None
        } else if !c.awaiting && !c.creative && !c.reclaim.active()
            && self.combat.guard.is_none() && self.clear.is_none() && self.jobs.running().is_none()
            && let Some(input) = c.endgame.door_crossing(s,w)
        {
            c.campaign_input = Some(input);
            c.phase = "crossing_door";
            c.next = s.millis;
            None
        } else if !c.awaiting && !c.creative && !c.reclaim.active()
            && self.combat.guard.is_none() && self.clear.is_none() && self.jobs.running().is_none()
            && let Some(input) = c.endgame.clearance_tick(s, w, &c.stages[c.index])
        {
            c.campaign_input = Some(input);
            c.phase = "nether_clearance";
            c.next = s.millis;
            None
        } else if s.integrated && !s.creative && s.dimension == "minecraft:the_end"
            && self.combat.guard.is_none() && self.clear.is_none() && self.jobs.running().is_none()
            && let Some(input) = c.endgame.cycle_tick(s, w, &c.stages[c.index])
        {
            // Aim and use need individual game ticks between planner polls.
            c.campaign_input = Some(input);
            c.phase = "dragon_cycle";
            None
        } else if s.millis < c.next {
            None
        } else {
            if c.reclaim.active() && let Some(input) = c.reclaim.tick(s, w) {
                c.campaign_input = Some(input);
                c.phase = "retrieving_drops";
                None
            } else if rest_enabled
                && !c.awaiting && !c.reclaim.active() && c.entry.is_none()
                && self.combat.guard.is_none()
                && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
                && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
                && !s.entities.iter().any(|e| e.is_player)
                && let Some(action) = c.portal_camp.tick(s, w, &c.stages[c.index])
                    .or_else(|| c.rest.tick(s, w).map(bed_supply::Step::Input))
                    .or_else(|| c.bed_supply.tick(s, w, &c.stages[c.index], rest_enabled))
            {
                self.campaign_bed_step(&mut c, s, w, action);
                None
            } else if rest_enabled && !c.awaiting && !c.reclaim.active() && c.entry.is_none()
                && self.combat.guard.is_none() && c.forage.prefer_wool
                && let Some((tool, args)) = c.forage.first_bed(s, w)
            {
                let reply = self.call_inner(&tool, &args, s, w);
                c.last = Json::obj().with("action",tool).with("reply",reply);
                c.phase = "gathering_wool";
                c.next = s.millis + 250;
                None
            } else if !c.reclaim.active() && c.entry.is_none()
                && self.combat.guard.is_none()
                && let Some(input) = c.fleece.campaign_tick(s, w, &c.stages[c.index], &self.events)
            {
                c.campaign_input = Some(input);
                c.phase = "shearing";
                None
            } else {
                self.campaign_plan(&mut c, s, w)
            }
        };
        self.campaign = Some(c);
        if let Some(reason) = reason {
            self.end_campaign(reason, s);
            self.stop_all(reason);
        }
    }
    fn campaign_bed_step(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView, action: bed_supply::Step) {
        match action {
            bed_supply::Step::Input(input) => {
                c.campaign_input = Some(input);
                c.phase = "resting";
            }
            bed_supply::Step::Tool(tool, args) => {
                let reply = self.call_inner(tool, &args, s, w);
                c.last = Json::obj().with("action", tool).with("reply", reply);
                c.phase = "preparing_bed";
                c.next = s.millis + 300;
            }
        }
    }

    fn cast_action(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView, tool: &str, args: &Json) {
        let cut = matches!(tool, "edge.break" | "edge.trim" | "edge.grade");
        let reply = if cut {
            // Only the internal compact cast can request a one-tick swing.
            // Revalidate after each client frame, including after block updates.
            if s.on_ground && !s.in_water && !s.screen_open
                && let Some(p) = pos_arg(args)
                && p != s.feet().down()
                && matches!(s.crosshair, Some(crate::snapshot::Crosshair::Block { pos, .. }) if pos == p)
                && let Some(expected) = args.s("expected")
                && w.block(p).is_some_and(|b| b.id == expected)
                && (if tool == "edge.grade" { c.speedcast.grading(p, expected) } else { c.speedcast.compact_active() })
                && s.held().is_some_and(|i| match (tool, expected) {
                    ("edge.grade", "dirt" | "grass_block" | "coarse_dirt") => i.short() == "cobblestone",
                    ("edge.trim", "short_grass" | "fern" | "leaf_litter") => i.short() == "cobblestone",
                    ("edge.break", "dirt") => i.short().ends_with("_shovel") || matches!(i.short(), "dirt" | "cobblestone" | "water_bucket"),
                    ("edge.break", "cobblestone") => matches!(i.short(), "stone_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe")
                        && i.durability_left().is_some_and(|n| n > 0),
                    _ => false,
                })
            {
                c.campaign_input = Some(Controls { active: true, attack_hold: true, sneak: true, ..Controls::idle() });
                Json::obj().with("swing", p.arr())
            } else {
                Json::obj().with("error", "temporary rim block changed")
            }
        } else {
            self.call_inner(tool, args, s, w)
        };
        c.last.set("action", tool);
        c.last.set("reply", reply.clone());
        c.phase = "speedcasting";
        c.next = if cut { s.millis } else { s.millis + 50 };
        if let Some(reason) = reply.s("error") {
            c.speedcast.abort();
            c.cast_after = s.millis + 120_000;
            self.campaign_failure(c, s, reason, &Json::obj().with("kind", "speedcast"));
        }
    }
    // A completed gravel survey must not strand a funded water kit.
    // Only use carried ingredients here. No new mining trip, survey legs,
    // or inferred ignition success. The two dispatch latches survive death.
    fn ignition_window(&self, c: &Campaign, s: &Snapshot, stage: &Json, surface: Option<&dyn BlockView>) -> bool {
        // The local stall cap can end a gravel search before the leg cap.
        // Once safely away, use already-carried stock only. Never interrupt
        // other missions to obtain it or rearm until the igniter is real.
        let eligible = if c.lake_recovery.retries >= LakeRecovery::LIMIT {
            !c.lake_rearmed && c.lake_recovery.stalled_kit.is_some()
                && c.survey_budget_available(stage) && !c.lava_survey.exhausted
                && (s.count("gravel") > 0 || s.count("flint") > 0)
                && surface.is_some_and(|w| c.clear_of_lake_trap(s,w))
        } else {
            c.lake_legs == Campaign::DEFAULT_LAKE_LEGS
        };
        if !eligible || c.lava_start.is_some() || s.millis < c.cast_after
            || c.visited_end || c.reclaim.active() || c.ignition_crafted
            || stage.s("goal") != Some("credits") || stage.b("freshWorld") != Some(true)
            || stage.get("lakeSearchLegs").is_some()
            || ["surveyLakes","explore","speedcast","allowPlace","allowBreak"].iter()
                .any(|k| stage.b(k) == Some(false))
            || !s.integrated || !s.in_world || s.dead || s.creative || s.screen_open
            || s.menu.is_some() || s.using_item || !s.on_ground || s.in_water || s.in_lava
            || s.on_fire || s.vehicle.is_some() || s.gliding || s.health < 16. || s.food < 16
            || s.damage_taken > 0. || s.hurt_time > 0 || !s.pos.is_finite()
            || !matches!(s.dimension.as_str(),"minecraft:overworld" | "overworld")
            || self.jobs.running().is_some() || self.workshop.busy()
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player"
                || (e.alive && (e.hostile || e.targeting_me) && e.pos.distance_sqr(s.pos) <= 100.))
        { return false; }
        let has = |id:&str| s.inventory.iter().take(36).flatten()
            .any(|i| i.short()==id && i.count>0 && i.durability_left()!=Some(0));
        has("water_bucket") && has("bucket")
            && crate::speedcast::igniter(s).is_none() && !has("obsidian")
            && s.inventory.iter().take(36).any(Option::is_none)
    }

    fn funded_ignition(&self, c: &Campaign, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
        self.ignition_window(c,s,stage,Some(w)) && s.inventory.iter().take(36).flatten()
            .any(|i| i.short()=="iron_ingot" && i.count>0)
    }

    // A conventional mission can consume the reserved ingot for a pick
    // and then smelt new iron before yielding. Observe inventory transitions
    // inside that mission. Never bounce an unchanged refused recipe or
    // unplaceable gravel between the campaign and the mission.
    fn watch_ignition(&self, c: &Campaign, s: &Snapshot, args: &mut Json) {
        let window = self.ignition_window(c,s,args,None);
        let iron = s.inventory.iter().take(36).flatten().any(|i| i.short()=="iron_ingot" && i.count>0);
        let can_roll = !c.ignition_recycled && s.count("flint")==0 && (!iron || s.count("gravel")==0);
        args.set("recoverIgnition", window && can_roll);
        args.set("watchFlint", window && (!iron || s.count("flint")==0));
        args.set("watchIgniter", window);
    }

    fn finish_ignition(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
        if !self.funded_ignition(c,s,w,stage) { return false; }
        if s.inventory.iter().take(36).flatten().any(|i| i.short()=="flint" && i.count>0) {
            let Some(recipe) = crate::workshop::find_recipe(s,"flint_and_steel")
                .filter(|r| r.fits_2x2() && r.result_count == 1 && r.ingredients.len()==2
                    && ["iron_ingot","flint"].iter().all(|id|r.ingredients.iter().any(|alts|
                        alts.len()==1 && inventory::normalize(&alts[0])==inventory::normalize(id))))
            else { return false };
            c.ignition_crafted = true;
            let args = Json::obj().with("item","minecraft:flint_and_steel").with("count",1)
                .with("recipeId",recipe.id.as_str()).with("autoCraftingTable",false);
            let reply = self.call_inner("crafting.craft",&args,s,w);
            if reply.get("error").is_some() { return false; }
            c.last = Json::obj().with("action","crafting.craft").with("strategy","finish_ignition")
                .with("reply",reply);
            c.phase = "crafting_ignition";
            return true;
        }
        if c.ignition_recycled || s.count("gravel") == 0 { return false; }
        let hint = Json::obj().with("kind","scout").with("lookFor",vec!["gravel"]).with("forFlint",true);
        if !c.gravel.start(s,w,&hint,stage) { return false; }
        c.ignition_recycled = true;
        c.phase = "recycling_gravel";
        c.last = Json::obj().with("strategy","finish_ignition").with("next",hint);
        true
    }

    fn campaign_plan(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView) -> Option<&'static str> {
        if c.settling_bank(s,w) {
            c.next = s.millis + 50;
            return None;
        }
        c.next = s.millis + 300;
        let stage = c.stages[c.index].clone();
        let credits = stage.s("goal") == Some("credits");
        if !c.entered {
            for (key, skip) in [("when", false), ("unless", true)] {
                if let Some(conditions) = stage.get(key).and_then(Json::as_array) {
                    let Ok(check) = evaluate(s, w, &self.events, conditions) else {
                        return Some("invalid_condition");
                    };
                    if check.b("passed") == Some(skip) {
                        self.event(
                            "campaign_stage_skipped",
                            Json::obj()
                                .with("stage", c.index)
                                .with("guard", key)
                                .with("result", check),
                        );
                        c.skipped.push(c.index);
                        c.index += 1;
                        c.phase = "planning";
                        return (c.index == c.stages.len()).then_some("completed");
                    }
                }
            }
            c.entered = true;
        }
        let crossing = if c.awaiting { None } else {
            c.ocean_target(s).or_else(|| {
                if !credits || stage.b("freshWorld")!=Some(true) || stage.b("allowPlace")==Some(false)
                    || stage.b("explore")==Some(false) || c.last.s("strategy")!=Some("forage_coast")
                    || s.players.iter().any(|(id,_)|id.is_empty()||!id.eq_ignore_ascii_case(&s.player_uuid))
                    || s.entities.iter().any(|e|e.is_player || e.short_kind()=="player")
                {return None;}
                c.boat.forage_target(s,w,&c.surface_surveys,stage.b("allowBreak").unwrap_or(true))
            })
        };
        if let Some(target) = crossing && !c.shore_entry(s,w) {
            let gather = stage.b("freshWorld") == Some(true)
                && stage.b("allowBreak").unwrap_or(credits);
            let mut reserve = false;
            let step = c.boat.start(s, w, target, gather, true).or_else(|| {
                if !c.boat.needs_reserve() || !c.timber_window(s,target) { return None; }
                c.timber_probe = s.tick.saturating_add(15);
                let cut = crate::boat::reserve_log(s,w)?;
                c.timber_attempts += 1;
                reserve = true;
                Some(cut)
            });
            if let Some((tool, mut args)) = step {
                c.phase = "boat_supply";
                c.next = s.millis + 100;
                c.last.set("action", tool.as_str());
                if tool == "baritone.mine" {
                    let Some([x,y,z]) = args.get("observedAt").and_then(Json::as_array).map(|a|a.as_slice())
                        else { return None };
                    let (Some(x),Some(y),Some(z)) = (x.as_i64(),y.as_i64(),z.as_i64()) else { return None };
                    let p = BlockPos::new(x as i32,y as i32,z as i32);
                    if !gather || !w.block(p).is_some_and(|b| b.id.ends_with("_log") && b.breakable()
                        && !b.dangerous && args.get("blocks").and_then(Json::as_array).is_some_and(|ids|
                            ids.iter().any(|id|id.as_str().is_some_and(|s|s.trim_start_matches("minecraft:")==b.id))))
                        || !crate::clear_area::visible_target(w,s.eye(),p) { return None; }
                    args.set("quantity",1);
                    args.set("allowBreak",false);
                    let reply = self.call_inner(&tool,&args,s,w);
                    if let Some(NavTask::Mine { target, .. }) = &mut self.nav_task {
                        *target = Some(p);
                        if reserve { c.boat.note_reserve(); }
                    }
                    c.last.set("reply",reply);
                } else if tool == "game.get_state" {
                    c.phase = "boating";
                } else {
                    let reply = self.call_inner(&tool,&args,s,w);
                    c.last.set("reply",reply);
                }
                return None;
            }
        }
        if c.barter.active() {
            if let Some((tool, args)) = c.barter.next(s, w, &Json::Null) {
                if tool == "game.get_state" && self.pack_after_barter(&stage, &args, s, w) {
                    c.phase = "packing";
                    c.last.set("strategy","barter_room");
                    c.next = s.millis + 700;
                    return None;
                }
                let reply = self.call_inner(&tool, &args, s, w);
                c.last.set("action", tool);
                c.last.set("reply", reply);
                c.phase = "bartering";
                c.next = s.millis + 100;
                return None;
            }
            // Replan from inventory, including after an interrupted offer.
            c.phase = "replanning";
            return None;
        }
        if c.speedcast.active() {
            if let Some((tool, args)) = c.speedcast.resume(s, w) {
                self.cast_action(c, s, w, &tool, &args);
                return None;
            }
            // A completed or abandoned mold must be resurveyed. Never retry an
            // unsafe site every tick when the ordinary obsidian route is open.
            c.cast_after = s.millis + 120_000;
        }
        if let Some((tool, args)) = c.casting.resume(s, w) {
            let reply = self.call_inner(&tool, &args, s, w);
            c.last.set("action", tool);
            c.last.set("reply", reply);
            c.phase = "casting";
            return None;
        }
        if stage.s("goal") != Some("route") && stage.b("explore") != Some(false)
            && (credits || stage.b("freshWorld") == Some(true))
            && (s.in_water || s.eye_in_water || (c.phase == "swimming_ashore" && !s.on_ground))
            && !s.in_lava && s.vehicle.is_none() && !s.gliding
        {
            c.shore = c.endgame.surface_bank(s,w).or_else(|| super::shore::bank(s,w));
            c.phase = "swimming_ashore";
            c.next = s.millis + 450;
            return None;
        }
        if c.phase == "swimming_ashore" {
            c.phase = "replanning";
            c.shore = None;
        }
        if self.shelter_if_needed(c, s, w) {
            return None;
        }
        if credits && !c.awaiting && c.phase == "foraging"
            && let Some((action, args)) = c.forage.kitchen_pickup(s,w)
        {
            if args.i("chickenLoad").is_some() {
                self.event("poultry_collected",args.clone());
            }
            c.last.set("strategy","collect_poultry");
            c.last.set("action",action.as_str());
            if action == "baritone.goto" {
                c.last.set("reply",self.call_inner(&action,&args,s,w));
            }
            c.next = s.millis + 100;
            return None;
        }
        if c.awaiting {
            c.awaiting = false;
            c.last = self.mission_status();
            c.steps += c.last.i("steps").unwrap_or(0) as u32;
            if credits && c.last.s("phase") == Some("prepare_rest") {
                c.phase = "prepare_rest";
                c.next = s.millis;
                return None;
            }
            let finished = c.last.b("complete") == Some(true);
            let mut next = c.last.get("next").cloned().unwrap_or(Json::Null);
            if next.s("kind") == Some("enter_portal")
                && let Some(at) = next.get("observedAt")
                && let Some(p) = pos_arg(&Json::obj().with("pos", at.clone()))
            {
                c.gate_return.observe(s, w, &stage, p);
            }
            // A dragon defeat can arrive after the child mission handed back
            // an observation request. Re-read the event before scouting away.
            if finished || credits && matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end") {
                if let Some(evidence) = verified(&stage, &c.last, s, w, &self.events) {
                    if !credits {
                        self.checkpoint(c, s, evidence);
                        return (c.index == c.stages.len()).then_some("completed");
                    }
                    // Completed dragon missions no longer carry a "next".
                    // Keep the separate End exit goal alive until credits appear.
                    next = Json::obj().with("kind", "done");
                    c.last.set("next", next.clone());
                    c.last.set("phase", "dragon_defeated");
                } else if finished {
                    c.last.set("phase", "checkpoint_lost");
                }
            }
            {
                let reason = c.last.s("phase").unwrap_or("unknown").to_string();
                let boundary = matches!(reason.as_str(), "dimension_changed" | "step_limit")
                    || (reason == "dragon_defeated" && credits);
                if c.attempts >= c.limit {
                    if !boundary {
                        self.campaign_failure(c, s, &reason, &next);
                    }
                    return Some("attempt_limit");
                }
                // Recheck the actual pickup at the next idle boundary.
                // Never turn a local ignition handoff into a scouting leg.
                if matches!(reason.as_str(), "dimension_changed" | "step_limit")
                    || (credits && reason=="needs_assistance" && next.s("kind")==Some("finish_ignition")
                        && next.b("recoverIgnition")==Some(true)) {
                    c.phase = "replanning";
                    return None;
                }
                let mut rejected = None;
                // If a meal is visible at the stone survey, secure it before
                // descending. An explicit resource mission must stay on task.
                let before_mining = credits
                    && next.s("kind") == Some("scout")
                    && next
                        .get("lookFor")
                        .and_then(Json::as_array)
                        .is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some("stone")))
                    && !s
                        .inventory
                        .iter()
                        .flatten()
                        .any(|i| i.count > 0 && i.short() != "chicken" && inventory::food_value(&i.id).is_some());
                // Losing sight of the dragon must not send a hungry
                // credits runner off the island looking for crops.
                let arena = (credits || stage.s("goal") == Some("dragon"))
                    && matches!(s.dimension.as_str(), "minecraft:the_end" | "the_end");
                let forage = !arena && (matches!(next.s("kind"), Some("forage" | "select_food"))
                    || (s.food <= 10 && !matches!(next.s("kind"), Some("done" | "dragon" | "escape"))));
                if !forage && matches!(reason.as_str(), "needs_assistance" | "verification_failed")
                    && c.gravel.start(s, w, &next, &stage)
                {
                    c.phase = "recycling_gravel";
                    c.next = s.millis + 100;
                    return None;
                }
                if (boundary || reason == "needs_assistance" || s.food <= 10)
                    && (forage || credits || matches!(stage.s("goal"), Some("dragon" | "food" | "portal" | "eyes")))
                {
                    if credits && !forage && c.shelter && c.respawns < c.max_respawns
                        && self.combat.guard.is_none() && c.entry.is_none() && !c.reclaim.active()
                        && let Some(step) = c.portal_camp.begin(s, w, &stage, &next)
                    {
                        c.next = s.millis;
                        self.campaign_bed_step(c, s, w, step);
                        return None;
                    }
                    if !forage && next.s("kind") == Some("speedcast") && s.millis >= c.cast_after {
                        next.set("allowPlace", stage.b("allowPlace").unwrap_or(credits));
                        next.set("allowBreak", stage.b("allowBreak").unwrap_or(credits));
                        next.set("freshWorld", stage.b("freshWorld") == Some(true));
                        if let Some((tool, args)) = c.speedcast.start(s, w, &next) {
                            self.cast_action(c, s, w, &tool, &args);
                        } else {
                            c.cast_after = s.millis + 120_000;
                            c.phase = "replanning";
                        }
                        return None;
                    }
                    let action = if let Some(uuid) = next.s("bedSheep") {
                        // An optional wool stop cannot redirect to a new animal
                        // or turn a stale proposal into an open-ended food hunt.
                        let candidate = credits && s.integrated && !s.creative && s.health >= 18.
                            && s.food >= 18 && stage.b("freshWorld") == Some(true)
                            && stage.b("endBeds") != Some(false)
                            && s.entities.iter().any(|e| e.uuid == uuid && e.short_kind() == "sheep"
                                && e.pos.distance(s.pos) <= 2.75 && e.pos.block().y == s.feet().y);
                        let Some((tool, mut args)) = candidate.then(|| c.forage.next(s,w)).flatten()
                            .filter(|(t,a)| t == "combat.start_entity" && a.s("uuid") == Some(uuid))
                        else {
                            c.phase = "replanning";
                            return None;
                        };
                        args.set("seconds", 5);
                        Some((tool, args))
                    } else if forage || before_mining {
                        c.forage.next(s, w)
                            .or_else(|| c.endgame.food_return(s, w, &stage))
                    } else if next.s("kind") == Some("cast_obsidian") {
                        let step = c.casting.start(s, w, &next);
                        // The last walking tick can carry us across a block
                        // boundary after the survey. Stop and rescan the bank
                        // before any click or unrelated exploration.
                        if step.is_none() && next.s("operation") == Some("fill_bucket")
                            && (s.vel.horizontal_length() > 0.07 || !s.on_ground)
                        {
                            c.phase = "settling_at_bank";
                            c.next = s.millis + 400;
                            return None;
                        }
                        step
                    } else if next.s("kind") == Some("build_portal") {
                        let can_light = c.speedcast.can_light(s) && stage.b("allowPlace") != Some(false);
                        let known = next.get("portalFoot").is_some();
                        let build = if known {
                            let step = can_light.then(|| c.portal_memory.resume(s, w, &next)).flatten();
                            if step.is_none() {
                                // An occupied aperture or a failed approach does not
                                // authorize a second build or an unrelated survey.
                                self.campaign_failure(c, s, "portal_obstructed", &next);
                                if stage.s("failurePolicy") == Some("stop") { return Some("stage_failed"); }
                                if stage.i("retryLimit").is_some_and(|n| i64::from(c.stage_failures) > n) {
                                    return Some("retry_limit");
                                }
                                if c.retries >= 12 { return Some("portal_obstructed"); }
                                c.phase = "rechecking_portal";
                                return None;
                            }
                            step
                        } else {
                            can_light.then(|| crate::portal::next(s, w)
                                .or_else(|| c.portal_alcove.cleared_plan(s, w, &stage))
                                .or_else(|| crate::portal::terrace(s, w, &stage))).flatten()
                        };
                        if can_light && build.is_none() && c.portal_alcove.start(s, w, &stage) {
                            c.phase = "clearing_portal_roof";
                            c.last.set("strategy", "portal_headroom");
                            return None;
                        }
                        build
                    } else {
                        next.set("allowPlace", stage.b("allowPlace").unwrap_or(credits));
                        next.set("allowBreak", stage.b("allowBreak").unwrap_or(credits));
                        next.set("sightLimitedStronghold", stage.b("sightLimitedStronghold").unwrap_or(false));
                        next.set("freshWorld", stage.b("freshWorld").unwrap_or(false));
                        let trading = next.s("kind") == Some("pearls")
                            && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether");
                        let protect = credits && next.s("kind")==Some("fortress")
                            && next.b("freshWorld")==Some(true)
                            && matches!(s.dimension.as_str(),"the_nether"|"minecraft:the_nether");
                        next.set("netherEgress", credits && stage.b("explore")!=Some(false));
                        let back = next.s("kind")==Some("return");
                        let crossing = (protect || back) && credits && next.b("freshWorld")==Some(true)
                            && next.b("allowPlace")==Some(true) && stage.b("explore")!=Some(false)
                            && matches!(s.dimension.as_str(),"the_nether"|"minecraft:the_nether")
                            && c.sea.underway(s,w,back);
                        if (protect || trading) && let Some(route) = c.sea.landed_route() {
                            c.endgame.remember_crossing(w,route);
                        }
                        if crossing && let Some(input) = c.sea.edge(s,w) {
                            c.campaign_input=Some(input);
                            c.phase="recovering_bridge_edge";
                            c.next=s.millis;
                            return None;
                        }
                        let route = if crossing {
                            Some(("game.get_state".into(), Json::obj()))
                        } else if protect {
                            let step = c.gold.next(s,w,&next);
                            if step.is_some() { c.last.set("strategy","protective_gold"); }
                            step
                        } else if trading {
                            let mixed = credits && next.b("freshWorld") == Some(true)
                                && stage.b("explore") != Some(false);
                            next.set("mixedPearls",mixed);
                            c.gold.next(s, w, &next)
                                .or_else(|| if mixed { c.endgame.pearl_opportunity(s,w) } else { None })
                                .or_else(|| c.barter.next(s, w, &next))
                                .or_else(|| c.bastion.next(s, w, &next))
                        } else {
                            None
                        };
                        if let Some(("baritone.mine", args)) = route.as_ref().map(|(t,a)| (t.as_str(),a)) {
                            if let Some([x,y,z]) = args.get("observedAt").and_then(Json::as_array).map(|a| a.as_slice())
                                && let (Some(x), Some(y), Some(z)) = (x.as_i64(),y.as_i64(),z.as_i64())
                                && next.b("freshWorld") == Some(true) && next.b("allowBreak") == Some(true)
                                && let pin = BlockPos::new(x as i32,y as i32,z as i32)
                                && (if protect {crate::gold::safe_pin(s,w,pin)} else {crate::gold::safe_ore(s,w,pin)})
                            {
                                c.gold_pin = Some((pin, s.tick + 40));
                                c.phase = "mining_gold";
                                c.last.set("action", "baritone.mine");
                            }
                            return None;
                        }
                        let step = route.or_else(|| c.endgame.next(s, w, &next));
                        // Only replace a passive fortress poll or a return walk on the
                        // recorded crossing. Normal hunting and retreat take priority.
                        if credits && next.b("freshWorld")==Some(true)
                            && next.b("allowPlace")==Some(true) && stage.b("explore")!=Some(false)
                            && matches!(s.dimension.as_str(),"the_nether"|"minecraft:the_nether")
                            && step.as_ref().is_some_and(|(tool,_)| {
                                back && matches!(tool.as_str(),"walk"|"baritone.goto"|"game.get_state")
                                || protect && tool=="game.get_state"
                            })
                            && let Some(m) = c.sea.next(s,w,back)
                        {
                            self.nav.start(Goal::Block(m.to),NavSettings {
                                allow_break:false,allow_place:m.place.is_some(),allow_parkour:false,
                                allow_sprint:false,allow_water:false,avoid_hostiles:true,
                                scaffold_reserve:32,max_fall:1,..Default::default()
                            });
                            self.nav.moves=vec![m];
                            self.nav.segment_complete=true;
                            self.nav_task=Some(NavTask::Goto);
                            c.phase="exploring";
                            c.next=s.millis;
                            c.last=Json::obj().with("strategy","basalt_crossing")
                                .with("surfaceWalk",true).with("returning",back);
                            return None;
                        }
                        if crossing && c.sea.stranded(s) {
                            return Some("basalt_return_blocked");
                        }
                        c.gateway.guard(s, w, &next, step)
                    };
                    if let Some((tool, mut args)) = action {
                        if tool == "walk" && args.b("enterEnd") == Some(true) {
                            if let Some(p) = pos_arg(&args) && entry_step(s, w, p).is_some() {
                                c.entry = Some((p, s.tick + 12));
                                c.phase = "entering_end";
                                c.last.set("action", "walk");
                                c.next = s.millis + 650;
                            } else {
                                c.phase = "replanning";
                            }
                            return None;
                        }
                        if tool == "baritone.goto" && args.get("y").is_none()
                            && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
                            && !c.travel.prepare(s, w, &c.endgame.stronghold_report(), &mut args)
                        {
                            if stage.b("explore") != Some(false)
                                && let Some(moves) = c.travel.climb_out(s,w,&next)
                            {
                                self.nav.start(Goal::Block(moves.last().unwrap().to),NavSettings {
                                    allow_break:true,allow_place:true,allow_parkour:false,allow_sprint:false,
                                    allow_water:false,avoid_hostiles:true,max_fall:1,..Default::default()
                                });
                                self.nav.moves=moves;
                                self.nav.segment_complete=true;
                                self.nav_task=Some(NavTask::Goto);
                                c.phase="exploring";
                                c.next=s.millis;
                                c.last=Json::obj().with("strategy","shaft_up").with("strongholdReturn",true)
                                    .with("surfaceWalk",true);
                                return None;
                            }
                            self.campaign_failure(c, s, "no_dry_detour", &Json::obj().with("kind", "stronghold"));
                            c.phase = "replanning";
                            return None;
                        }
                        let t = if tool == "walk" { "baritone.goto" } else { &tool };
                        // A generic shortest path may dig out the block under us.
                        // Bind only the checked tread to this exact dispatch tick.
                        let nether_cut = args.b("netherCut") == Some(true);
                        let tread = if t == "baritone.goto" && nether_cut {
                            let Some(m) = pos_arg(&args).and_then(|p| c.endgame.nether_move(s, p)) else {
                                c.phase = "replanning";
                                return None;
                            };
                            Some(m)
                        } else if t == "baritone.goto" && args.b("oceanCut") == Some(true) {
                            let Some(m) = pos_arg(&args).and_then(|p| c.endgame.ocean_move(s, p).or_else(|| c.endgame.roof_move(s, p))) else {
                                c.phase = "replanning";
                                return None;
                            };
                            Some(m)
                        } else { None };
                        let r = self.call_inner(t, &args, s, w);
                        if t == "baritone.build" && next.s("kind") == Some("build_portal") && r.get("error").is_none() {
                            c.portal_memory.building(&args);
                        } else if t == "world.use_block" && next.s("kind") == Some("build_portal")
                            && r.get("error").is_none() && let Some(p) = pos_arg(&args)
                        {
                            c.gate_return.ignition(s, p);
                        }
                        c.last.set("action", t);
                        if args.b("gateExit") == Some(true) {
                            c.last.set("strategy", "leave_return_gate");
                        } else if args.b("gateReuse") == Some(true) {
                            c.last.set("strategy", "reuse_return_gate");
                        } else if args.b("gateWait") == Some(true) {
                            c.last.set("strategy", "wait_return_gate");
                            c.next = s.millis + 500;
                        } else if t == "baritone.goto" && args.b("herdWalk") == Some(true) {
                            c.last.set("strategy", "approach_herd");
                            c.resurvey = s.millis + 600;
                        } else if args.b("foodReturn") == Some(true) {
                            c.last.set("strategy", "return_for_food");
                        } else if args.b("breathEscape") == Some(true) {
                            c.last.set("strategy", "breath_escape");
                        } else if args.b("perchApproach") == Some(true) {
                            c.last.set("strategy", "perch_approach");
                        } else if args.b("dragonSurvey") == Some(true) {
                            c.last.set("strategy", "dragon_survey");
                        } else if args.b("cycleOrbit") == Some(true) {
                            c.last.set("strategy", "cycle_orbit");
                        } else if args.b("cycleApproach") == Some(true) {
                            c.last.set("strategy", "cycle_approach");
                        }
                        c.last.set("reply", r.clone());
                        if let Some(error) = r.s("error") {
                            rejected = Some(error.to_string());
                        } else {
                            if let Some(m) = tread {
                                let floor = m.from.down();
                                self.nav.settings.no_break.push(crate::path::moves::Region::new(floor, floor));
                                self.nav.moves = vec![m];
                                self.nav.segment_complete = true;
                                if nether_cut {
                                    c.last.set("strategy", "nether_egress");
                                } else {
                                    c.last.set("oceanCut", true);
                                }
                            } else if (forage || before_mining) && t == "baritone.goto"
                                && args.b("foodReturn") != Some(true)
                                && let Some(p) = c.detour.prepare(s, w, &mut self.nav)
                            {
                                c.last.set("detour", p.arr());
                            }
                            c.phase = if forage || before_mining { "foraging" } else { "endgame" };
                            return None;
                        }
                    }
                }
                // Mission handoffs that successfully started another controller
                // are routine transitions, not failed attempts.
                self.campaign_failure(
                    c,
                    s,
                    rejected
                        .as_deref()
                        .unwrap_or(if boundary { "find_exit" } else { &reason }),
                    &next,
                );
                if stage.s("failurePolicy") == Some("stop") {
                    return Some("stage_failed");
                }
                if stage.i("retryLimit").is_some_and(|n| i64::from(c.stage_failures) > n) {
                    return Some("retry_limit");
                }
                if stage.s("failurePolicy") == Some("retry") {
                    c.phase = "retrying";
                    return None;
                }
                if next.s("kind") == Some("make_room") {
                    // Packing refuses inventory clicks under pressure. A temporary
                    // veto is not evidence that everything in the pack is essential.
                    // Replan with a fresh snapshot once ordinary defense or a
                    // verified dry retreat has opened a safe packing window.
                    if credits && stage.b("freshWorld")==Some(true) && stage.b("discardSurplus")==Some(true)
                        && c.retries<=8 && s.integrated && !s.creative && !s.dead
                        && matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld")
                        && s.players.iter().all(|(id,_)|!id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
                        && !s.entities.iter().any(|e|e.is_player)
                        && (0..36).all(|i|s.item(i).is_some())
                    {
                        let threat=s.entities.iter().filter(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                            && e.pos.distance_sqr(s.pos)<144.)
                            .min_by(|a,b|a.pos.distance_sqr(s.pos).total_cmp(&b.pos.distance_sqr(s.pos)));
                        if threat.is_some() || s.hurt_time>0 || s.damage_taken>0. {
                            c.phase="replanning";
                            c.last.set("strategy","defer_packing");
                            if let Some(e)=threat && s.health>=12. && s.food>6
                                && let Some(moves)=forage_exit::away_from(s,w,8.,&c.surface_surveys,e.pos.block())
                                && return_path::safe_heading(s,w,&moves)
                                && moves.iter().all(|m|return_path::still_safe(s,w,m)
                                    && e.pos.distance_sqr(m.to.center())>=e.pos.distance_sqr(m.from.center()))
                                && let Some(end)=moves.last().map(|m|m.to)
                            {
                                c.evade.start(Goal::Block(end),NavSettings {
                                    allow_break:false, allow_place:false, allow_water:false,
                                    allow_parkour:false, allow_sprint:true, max_fall:1,
                                    avoid_hostiles:true, max_fruitless_replans:1, ..Default::default()
                                });
                                c.evade.moves=moves;
                                c.evade.segment_complete=true;
                                c.phase="retreating_mine";
                                c.last.set("retreatLanding",end.arr());
                            }
                            return None;
                        }
                        if let Some(deadline) = self.packing.refill_deadline(s) {
                            c.phase = "replanning";
                            c.last.set("strategy", "pickup_during_packing");
                            c.next = deadline;
                            return None;
                        }
                    }
                    return Some("inventory_full");
                }
                if !arena && stage.b("explore").unwrap_or(true) {
                    if forage && !matches!(next.s("kind"), Some("forage" | "select_food")) {
                        // An interrupted ore mission may still carry an ore hint.
                        self.scout(c, s, w, &stage, &Json::obj().with("kind", "forage"));
                    } else {
                        self.scout(c, s, w, &stage, &next);
                    }
                    return None;
                }
                c.phase = "retrying";
                return None;
            }
        }
        if c.attempts >= c.limit {
            return Some("attempt_limit");
        }
        c.attempts += 1;
        let returning = c.reserve_return(s, &stage);
        // Preserve explicit survey limits before the surface search budget
        // is folded into surveyLakes. A full surface pass can expire while
        // a conventional deep route remains available.
        let prepare = credits && c.deep_lake.untried() && stage.b("surveyLakes") != Some(false)
            && stage.b("explore") != Some(false)
            && (stage.i("lakeSearchLegs").is_none() || c.survey_budget_available(&stage));
        let surface_meal = prepare && c.deep_lake.needs_surface_meal(s, &stage);
        let mut args = stage.with("pinnedGather", true).with("returnForHandles",returning)
            .with("prepareDeepMeal",prepare).with("prepareSurfaceProbe",surface_meal);
        // Bound surface detours independently of the total campaign budget.
        // Even an unlucky desert must eventually return to conventional mining.
        if credits || args.b("freshWorld") == Some(true) {
            c.observe_lava_supplies(s, &args);
            c.lake_recovery.landed_above_trap(s, w);
            c.retry_lake_after_progress(s, w, &args);
            if self.finish_ignition(c, s, w, &args) { return None; }
            self.watch_ignition(c,s,&mut args);
            // A spent probe may need new bank sightings before its next descent.
            args.set("conventionalSurvey", credits && args.b("surveyLakes") != Some(false)
                && args.b("explore") != Some(false) && args.get("lakeSearchLegs").is_none()
                && c.deep_lake.total_legs() > 0);
            args.set("surveyLakes", c.survey_this_mission(s,w,&args));
        }
        if s.millis < c.cast_after {
            args.set("speedcast", false);
        }
        if c.endgame.tracking_stronghold() && (credits || args.s("goal") == Some("dragon")) {
            args.set("eyeReserve", 0);
        }
        if credits {
            args.set("goal", "dragon");
            args.set("creditsRun", true);
            if args.get("allowBreak").is_none() {
                args.set("allowBreak", true);
            }
        }
        if args.get("maxSteps").is_none() {
            args.set("maxSteps", 256);
        }
        c.portal_memory.hint(s, &mut args);
        c.gate_return.hint(s, w, &c.stages[c.index], &mut args);
        c.gateway.hint(s, w, &mut args);
        c.endgame.frame_hint(s, &mut args);
        let r = self.mission_start(&args, s, w);
        if r.get("error").is_some() {
            c.last = r;
            return Some("rejected");
        }
        c.awaiting = true;
        c.phase = "mission";
        None
    }
}

fn nearest_tree(s: &Snapshot, w: &dyn BlockView, ids: &[&str]) -> Option<BlockPos> {
    let origin = s.feet();
    for r in 3i32..=17 {
        for a in -r..r {
            for (dx, dz) in [(r, a), (-r, -a), (a, -r), (-a, r)] {
                for dy in [0, 3, -3, 6, -6] {
                    let p = origin.offset(dx, dy, dz);
                    if w.block(p).is_some_and(|b| {
                        (b.id.ends_with("_log") || matches!(b.id.as_str(), "warped_stem" | "crimson_stem"))
                            && ids.contains(&b.id.as_str())
                    }) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn exit_contact(s: &Snapshot, w: &dyn BlockView) -> bool {
    if !s.pos.is_finite() {
        return false;
    }
    // The server fires the event when the player's hitbox intersects a portal,
    // including an overlapping cell at the edge of the fountain.
    let body = crate::geom::Aabb::entity(s.pos, 0.6, 1.8);
    for y in [-1, 0, 1] {
        for x in -1..=1 {
            for z in -1..=1 {
                let p = s.feet().offset(x, y, z);
                if crate::geom::Aabb::block(p).intersects(&body) && w.block(p).is_some_and(|b| b.id == "end_portal") {
                    return true;
                }
            }
        }
    }
    false
}

fn verified(stage: &Json, mission: &Json, s: &Snapshot, w: &dyn BlockView, events: &EventStore) -> Option<Json> {
    if stage.s("goal") == Some("route") {
        let end = if stage.b("returnHome") == Some(true) {
            mission.get("origin")?.clone()
        } else {
            Json::from(pos_arg(stage.get("waypoints")?.as_array()?.last()?)?.arr())
        };
        return (mission.i("remainingWaypoints") == Some(0) && end == Json::from(s.feet().arr()))
            .then(|| Json::obj().with("arrived", end));
    }
    let mut args = stage.clone();
    if stage.s("goal") == Some("credits") {
        args.set("goal", "dragon");
        args.set("creditsRun", true);
    }
    let plan = crate::progression::plan(s, w, events, &args);
    if plan.b("complete") != Some(true) {
        return None;
    }
    let mut proof = plan.get("evidence")?.clone();
    if let Some(item) = plan.s("item") {
        proof.set("item", item);
        proof.set("held", plan.i("held"));
    }
    Some(proof)
}

impl Brain {
    fn checkpoint(&mut self, c: &mut Campaign, s: &Snapshot, evidence: Json) {
        let record = Json::obj()
            .with("stage", c.index)
            .with("goal", c.stages[c.index].s("goal"))
            .with("tick", s.tick)
            .with("dimension", s.dimension.as_str())
            .with("position", s.feet().arr())
            .with("evidence", evidence);
        self.event("campaign_checkpoint", record.clone());
        c.reset_stage_routes();
        c.checkpoints.push(record);
        c.index += 1;
        c.retries = 0;
        c.stage_failures = 0;
        c.lake_legs = 0;
        c.deep_lake = Default::default();
        c.lake_rearmed = false;
        c.shelf_attempts.clear();
        c.ignition_approached = false;
        c.ignition_recycled = false;
        c.ignition_crafted = false;
        c.lava_start = None;
        c.lost_lake_kit = None;
        c.rebuilt_lake_limit = None;
        c.entered = false;
        c.last_failure.clear();
        c.phase = "planning";
    }

    fn campaign_failure(&mut self, c: &mut Campaign, s: &Snapshot, reason: &str, next: &Json) {
        let kind = next.s("kind").unwrap_or("unknown");
        let signature = format!(
            "{}:{reason}:{kind}:{}",
            c.index,
            next.get("observedAt").unwrap_or(&Json::Null)
        );
        c.retries = if c.last_failure == signature { c.retries + 1 } else { 1 };
        c.last_failure = signature;
        c.failure_count += 1;
        c.stage_failures += 1;
        // Re-read the world after a short delay. A refused action must not
        // flood the socket, while a new observation should advance quickly.
        c.next = s.millis.saturating_add(300u64 << c.retries.saturating_sub(1).min(3));
        let record = Json::obj()
            .with("stage", c.index)
            .with("attempt", c.attempts)
            .with("tick", s.tick)
            .with("reason", reason)
            .with("kind", kind)
            .with("observedAt", next.get("observedAt").cloned())
            .with("repeats", c.retries);
        self.event("campaign_recovery", record.clone());
        if c.failures.len() == 16 {
            c.failures.pop_front();
        }
        c.failures.push_back(record);
    }

    fn recover_death(&mut self, c: &mut Campaign, s: &Snapshot) -> Option<&'static str> {
        if !s.dead {
            // Retained supplies or a respawn inside the 160-block
            // recovery radius are not a new expedition.
            if s.count("bucket") + s.count("water_bucket") > 0 || crate::speedcast::igniter(s).is_some()
                || c.lost_lake_kit.is_some_and(|p| p.bottom_center().sub(s.pos).horizontal_length() <= 160.)
            {
                c.lost_lake_kit = None;
            }
            c.portal_camp.revived(s);
            c.death = None;
            c.next = s.millis + 1000;
            c.phase = "reassessing";
            self.event("campaign_revived", Json::obj().with("position", s.feet().arr()));
            return None;
        }
        if c.death.is_none() {
            if c.awaiting {
                self.end_mission("death", s);
                c.last = self.mission_status();
                c.steps += c.last.i("steps").unwrap_or(0) as u32;
                c.awaiting = false;
            }
            // The campaign is detached in campaign_tick. Withdraw all other
            // orders before a possible respawn, including stale clicks.
            self.stop_all("death");
            let recover = c.stages.get(c.index).is_some_and(|stage|
                stage.b("freshWorld") == Some(true) && stage.b("explore") != Some(false)
                    && matches!(stage.s("goal"), Some("credits" | "dragon")));
            c.forage.reset_after_death(s, recover && c.respawns < c.max_respawns);
            c.evade.stop();
            c.pursuers.clear();
            c.pillager_gap = None;
            c.cover_after = 0;
            c.melee_runner = None;
            c.retry_evade = 0;
            c.work_after = 0;
            c.endgame = Default::default();
            c.travel = Default::default();
            c.entry = None;
            c.reset_stage_routes();
            c.casting = Default::default();
            c.speedcast = Default::default();
            self.campaign_failure(c, s, "death", &Json::Null);
            if c.max_respawns == 0 {
                return Some("death");
            }
            if c.respawns >= c.max_respawns {
                return Some("respawn_limit");
            }
            if recover && s.integrated && s.pos.is_finite() && c.lava_start.is_some()
                && c.rebuilt_lake_limit.is_none() && c.survey_lakes(&c.stages[c.index])
                && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            {
                c.lost_lake_kit = Some(s.feet());
            }
            c.portal_camp.death(s);
            c.sea = Default::default();
            c.reclaim.record(s, recover);
            c.death = Some((s.millis, false));
            c.phase = "awaiting_respawn";
        }
        let (since, sent) = c.death?;
        let elapsed = s.millis.saturating_sub(since);
        if elapsed >= 12000 {
            return Some("respawn_timeout");
        }
        if elapsed >= 1000 && !sent && s.screen_open && matches!(s.screen.as_deref(), Some("death" | "minecraft:death"))
        {
            self.pending_respawn = true;
            c.respawns += 1;
            c.death = Some((since, true));
            c.phase = "respawning";
            self.event("campaign_respawn_requested", Json::obj().with("attempt", c.respawns));
        }
        None
    }

    pub(super) fn note_workshop_damage(&mut self, s: &Snapshot) {
        if let Some(c) = &mut self.campaign {
            // The menu may hide the attacker and the health delta only lasts
            // one observation. Keep that evidence through the close handshake.
            c.work_after = c.work_after.max(s.millis.saturating_add(6000));
            c.retry_evade = 0;
        }
    }

    pub(super) fn campaign_work_unsafe(&self, s: &Snapshot) -> bool {
        self.campaign.as_ref().is_some_and(|c| c.evade.active() || s.millis < c.work_after)
    }

    // Scout legs sometimes have no child mission. Keep the retreat on the
    // campaign so a mission handoff cannot strand us in a ranged pursuit.
    pub(super) fn campaign_escape(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let c = self.campaign.as_mut()?;
        let stage = c.stages.get(c.index)?;
        if !(stage.s("goal") == Some("credits") || stage.b("freshWorld") == Some(true))
            || !s.in_world || s.dead || s.creative || s.screen_open || s.menu.is_some()
            || s.in_water || s.in_lava || s.gliding || s.vehicle.is_some()
            || self.combat.order.is_some() || self.combat.guard.is_some()
            || self.workshop.busy() || self.extra.paused || self.extra.busy()
        {
            c.evade.stop();
            return None;
        }
        if !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld") {
            // A fortress leg outlives its planning mission. Interrupt the
            // old destination before normal defense can resume that walk.
            if !matches!(s.dimension.as_str(),"the_nether"|"minecraft:the_nether")
                || stage.s("goal")!=Some("credits") || stage.b("freshWorld")!=Some(true)
                || !s.integrated || self.mission.is_some() || self.eating.is_some()
                || !matches!(c.phase,"endgame"|"avoiding_piglins")
                || c.last.get("next").and_then(|n|n.s("kind"))!=Some("fortress")
            {
                c.evade.stop();
                return None;
            }
            if c.phase=="avoiding_piglins" && c.evade.active() {
                if c.evade.replans==0 && c.evade.index<c.evade.moves.len()
                    && c.evade.moves[c.evade.index..].iter().take(3).all(|m| crate::gold::retreat_safe(s,w,m))
                {
                    let ctrl=c.evade.tick(s,w);
                    if c.evade.active() && c.evade.replans==0 {return Some(ctrl);}
                }
                c.evade.stop();
            }
            if !crate::gold::danger(s,w) || !s.on_ground {return None;}
            if matches!(self.nav_task,Some(NavTask::Goto)) {
                self.nav.stop();
                self.nav_task=None;
            }
            c.last.set("interrupted","piglin_pressure");
            c.next=s.millis+250;
            c.phase="replanning";
            if s.millis>=c.retry_evade {
                c.retry_evade=s.millis+500;
                if let Some(moves)=crate::gold::retreat(s,w)
                    && let Some(end)=moves.last().map(|m|m.to)
                {
                    c.evade.start(Goal::Block(end), NavSettings {
                        allow_break:false, allow_place:false, allow_water:false,
                        allow_parkour:false, allow_sprint:s.food>6, max_fall:1,
                        avoid_hostiles:true, max_fruitless_replans:1,
                        ..Default::default()
                    });
                    c.evade.moves=moves;
                    c.evade.segment_complete=true;
                    c.phase="avoiding_piglins";
                    c.last.set("retreatLanding",end.arr());
                }
            }
            // Leave normal defense in charge if there is no dry exit.
            return None;
        }
        // A verified last half-step into a live aperture is shorter than
        // re-entering the silverfish pack. Leave ordinary escapes unchanged
        // during activation, before the portal actually exists.
        if matches!(stage.s("goal"), Some("credits" | "dragon"))
            && c.last.get("next").and_then(|n| n.s("kind")) == Some("enter_end")
            && self.eating.is_none() && !s.using_item && self.nav_task.is_none()
            && let Some(p) = [s.feet(), s.feet().down()].into_iter()
                .find(|&p| crate::endgame::portal_overhang(s, w, p))
            && let Some(input) = entry_step(s, w, p)
        {
            c.evade.stop();
            return Some(input);
        }
        // A radius-only escape can meet its target by running farther
        // down a hostile cave. Keep a checked, uphill mine exit instead.
        if c.phase == "exploring" && s.on_ground && !c.awaiting && self.mission.is_none()
            && matches!(c.last.s("strategy"), Some("stone_stair" | "shaft_up" | "shaft_down"
                | "cut_return_step" | "leave_stone_stair" | "reach_return_step"))
            && matches!(self.nav_task, Some(NavTask::Goto))
            && (return_path::exposed(s,w,s.feet())
                || self.nav.moves.iter().skip(self.nav.index).take(2)
                    .any(|m| return_path::exposed(s,w,m.to)
                        || c.last.s("strategy")==Some("stone_stair")
                            && super::prospect::archer::unsafe_landing(s,m.to)))
        {
            self.nav.stop();
            self.nav_task = None;
            c.last.set("interrupted","cave_exposure");
            c.phase = "replanning";
            c.next = s.millis.saturating_add(250);
            c.retry_evade = 0;
            if let Some(moves) = c.trail.retreat(s,w)
                && let Some(end) = moves.last().map(|m|m.to)
            {
                c.evade.stop();
                c.evade.start(Goal::Block(end),NavSettings {
                    allow_break:false, allow_place:false, allow_water:false,
                    allow_parkour:false, allow_sprint:false, max_fall:1,
                    avoid_hostiles:true, max_fruitless_replans:1,
                    ..Default::default()
                });
                c.evade.moves = moves;
                c.evade.segment_complete = true;
                c.phase = "retreating_mine";
                c.last.set("retreatLanding",end.arr());
            }
        }
        if c.phase == "retreating_mine" {
            if c.evade.active() && c.evade.replans==0 && c.evade.index<c.evade.moves.len()
                && return_path::safe_heading(s, w, &c.evade.moves[c.evade.index..])
                && c.evade.moves[c.evade.index..].iter().all(|m|return_path::still_safe(s,w,m))
            {
                let controls=c.evade.tick(s,w);
                // Never execute a newly generated detour, even on the
                // first frame of an unexpected hole or changed landing.
                if c.evade.active() && c.evade.replans==0 { return Some(controls); }
            }
            c.evade.stop();
            c.phase="replanning";
            c.next=s.millis;
            c.retry_evade=0;
        }
        // Only identities survive a break in contact. Never steer toward or
        // away from a remembered position after the route has ended.
        c.pursuers.retain(|&(_, until)| s.millis < until);
        // A short retreat measured against the mob's old block may end
        // with the same zombie still six blocks away. Allow one sustained
        // sprint, then a recovery interval before another long attempt.
        if c.melee_runner.is_some_and(|(_,until)| s.millis >= until.saturating_add(4000)) {
            c.melee_runner = None;
        }
        let solo_world = s.integrated && stage.b("freshWorld")==Some(true)
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player);
        let solo = solo_world && stage.s("goal")==Some("credits");
        // At 14 hunger a cooked ration still fits. Waiting for armor to
        // fail before making a meal gap can spend the entire sprint bar.
        let hungry_chase = solo && s.food <= 14;
        let meal_gap = s.integrated && stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true) && (s.health <= 16.5 || hungry_chase) && s.food <= 17
            && self.mission.as_ref().is_none_or(|m| c.awaiting && m.can_pause_for_meal(s))
            && self.eating.is_none()
            && s.inventory.iter().take(36).flatten().any(|i|
                i.count > 0 && !matches!(i.short(),"chicken"|"golden_apple"|"enchanted_golden_apple")
                    && inventory::food_value(&i.id).is_some());
        // A wounded scout may need two small meals to regenerate. An
        // attacking spider can close the entire meal gap between bites.
        let injured_scout = solo && s.health <= 16.5 && s.food > 6;
        let mut fast_contact = None;
        let mut only_runners = true;
        let mut runner = None;
        let mut visible_shooters = Vec::new();
        let mut threats = Vec::new();
        let mut ranged = false;
        let mut shooter_near_or_multiple = false;
        let mut shooter_present = false;
        let mut close = false;
        let mut engaged = s.hurt_time > 0 || s.damage_taken > 0.;
        for e in &s.entities {
            if !e.hostile || !e.alive || e.is_player || e.short_kind() == "player"
                || e.health.is_some_and(|hp| hp <= 0.) || !e.pos.is_finite()
                || crate::progression::neutral_piglin(s, e)
            { continue; }
            let d = e.pos.distance_sqr(s.pos);
            let shooter = matches!(e.short_kind(), "skeleton" | "stray" | "bogged" | "parched" | "pillager" | "witch");
            // Build room for a moving shooter to close while the next
            // action starts. Reacquire before firing range, but do not let
            // unrelated distant mobs chain the retreat across the map.
            let known = shooter && c.pursuers.iter().any(|&(id, _)| id == e.id);
            // During the last part of a verified bite the tracked spider
            // can cross the ordinary eight-block alert radius. Keep holding
            // use for one extra block only against that same pursuer.
            let finishing = solo && e.short_kind() == "spider"
                && s.hurt_time == 0 && s.damage_taken == 0.
                && self.eating.is_some_and(|(since,before,_)| before <= 14
                    && (s.using_item || s.food > before)
                    && (1000..=2300).contains(&s.millis.saturating_sub(since)))
                && c.melee_runner.is_some_and(|(id,until)| id == e.id && s.millis < until);
            let radius_sq = if finishing { 7. * 7. }
                else if known && c.evade.active() { 24. * 24. }
                else if known { 21. * 21. } else if shooter { 16. * 16. } else { 64. };
            // A sprint past a spider must clear the fast-mob meal radius,
            // even if it leaves ordinary melee range halfway through.
            let runner_kind = matches!(e.short_kind(), "zombie" | "husk" | "zombie_villager")
                || (hungry_chase && meal_gap || injured_scout) && e.short_kind() == "spider";
            // Do not reacquire a distant walker mid-bite solely because
            // it was tracked on the sprint. Close pressure still interrupts.
            let tracked = runner_kind && (self.eating.is_none() || d < radius_sq)
                && c.melee_runner.is_some_and(|(id,until)| id == e.id && s.millis < until);
            if d >= radius_sq && !(tracked && d < 16.*16.) { continue; }
            shooter_present |= shooter;
            if !crate::combat::line_of_sight(w, s.eye(), e.eye()) { continue; }
            if runner_kind && (tracked || d < 25. || s.millis < c.work_after
                || e.targeting_me || s.attacker == Some(e.id))
            {
                if injured_scout && e.short_kind() == "spider" && (tracked || d < 25.
                    || e.targeting_me || s.attacker == Some(e.id))
                {
                    fast_contact = Some(e.id);
                }
                if tracked || runner.is_none() {
                    runner = Some((e.id,e.pos.block(),tracked));
                }
            }
            // Outside the ordinary melee radius this contact is only a
            // continuation candidate. Do not change shooter decisions.
            if d >= radius_sq { continue; }
            if shooter {
                visible_shooters.push((e.id, e.pos.block()));
                engaged |= known || Combat::drawing_bow(s, e);
            }
            shooter_near_or_multiple |= shooter && (d < 100. || ranged);
            ranged |= shooter;
            close |= !shooter;
            engaged |= e.targeting_me || s.attacker == Some(e.id) || d < 16.;
            only_runners &= runner_kind;
            threats.push(e.pos.block());
        }
        // Do not start a furnace or crafting job while wounded and exposed.
        // A brief quiet interval also covers the shot already in flight
        // when the attacker disappears behind a ridge.
        let wounded = s.health <= stage.f("retreatHealth").unwrap_or(9.).clamp(12., 20.) as f32;
        // After an interrupted job a lone melee mob can already be in
        // striking distance. Do not require a second hit to start moving.
        let recovering = s.millis < c.work_after;
        // A mixed retreat may pass eight blocks from the spider before
        // the shooter disappears. Remember its identity once, never its
        // former position. Do not refresh the deadline on each observation.
        if ranged && c.melee_runner.is_none() && let Some(id) = fast_contact {
            c.melee_runner = Some((id, s.millis.saturating_add(14_000)));
        }
        // Mixed melee pressure used to drop the escape at eight blocks
        // whenever hunger was too high to qualify for a retreat meal.
        let pack_scope = solo_world && matches!(stage.s("goal"),Some("credits"|"dragon"));
        let pack = c.pack.observe(s,w,pack_scope,self.eating.is_some());
        let emergency = !pack.is_empty() && !ranged && !shooter_present;
        if emergency {
            for &(_,p) in &pack {
                if !threats.contains(&p) { threats.push(p); }
            }
        }
        let pursuit = if (wounded || meal_gap || fast_contact.is_some())
            && s.food > 6 && !ranged && !shooter_present
            && let Some((id,p,tracked)) = runner
            && (tracked || c.melee_runner.is_none())
            && (threats.is_empty() || threats.as_slice() == [p] || meal_gap && only_runners)
        {
            if !tracked {
                c.melee_runner = Some((id, s.millis.saturating_add(10_000)));
            }
            if !threats.contains(&p) { threats.push(p); }
            true
        } else { emergency };
        // Resume an actual pending resource survey on a checked flank. The
        // workshop cooldown remains in effect while the pack follows.
        if solo && stage.b("explore") != Some(false) && !ranged && !shooter_present
            && !pursuit && self.mission.is_none() && self.eating.is_none()
            && self.jobs.running().is_none() && self.clear.is_none()
            && retreat_meal::resume_survey(c, &mut self.nav, &mut self.nav_task,
                &self.mission_result, &self.events, s, w)
        { return None; }
        // A lone archer already firing or within ten blocks is sufficient.
        // Waiting for the health threshold used to send automatic defense
        // towards a shooter even after the player had taken the first hit.
        let pressure = ranged && (wounded || engaged || shooter_near_or_multiple || c.evade.active())
            || recovering && (close || ranged) || pursuit;
        if pressure {
            for &(id, _) in &visible_shooters {
                let expires = s.millis.saturating_add(4000);
                if let Some((_, until)) = c.pursuers.iter_mut().find(|(key, _)| *key == id) {
                    *until = expires;
                } else if c.pursuers.len() < 12 {
                    c.pursuers.push((id, expires));
                }
            }
            let quiet = if s.health < 5. { 6000 } else { 2500 };
            // Keep the meal handoff available throughout a long sprint,
            // even after the pursuer drops outside ordinary melee range.
            if ranged || close || emergency || (pursuit && meal_gap) {
                c.work_after = c.work_after.max(s.millis.saturating_add(quiet));
            }
            // A scouting destination is expendable. Reassess from cover
            // instead of walking back across the line of fire after evasion.
            // Preserve explicit missions and solved endgame destinations.
            let interrupted_forage = (emergency || hungry_chase && meal_gap || injured_scout) && c.phase == "foraging"
                && c.last.s("action") == Some("baritone.goto")
                && c.last.get("next").and_then(|n| n.s("kind")) == Some("forage");
            if (c.phase == "exploring" || interrupted_forage) && !c.awaiting && self.mission.is_none()
                && matches!(self.nav_task, Some(NavTask::Goto))
            {
                self.nav.stop();
                self.nav_task = None;
                c.phase = "replanning";
                c.last.set("interrupted", "mob_pressure");
            }
        }
        // A pillager can track at almost sprint speed. Repeatedly resetting
        // a 28-block endpoint spent an entire food bar in the open. Keep
        // the normal escape for mixed pressure and all explicit orders.
        let ration = solo && s.food <= 13;
        // The hunger rise is observed before the eating controller consumes
        // its receipt. Keep the shooter identity through the mission handoff.
        if solo && self.eating.is_some_and(|(_,before,_)| before<=13 && s.food>before)
            && let Some((_,until)) = c.pillager_gap.as_mut()
            && *until > s.millis
        {
            *until = s.millis.saturating_add(2500);
        }
        if solo && s.food > 13 && !pressure && !ranged && !close && s.on_ground
            && !s.on_fire && s.health > 12. && self.eating.is_none() && !c.evade.active()
            && c.phase == "exploring" && !c.awaiting && self.mission.is_none()
            && matches!(self.nav_task, Some(NavTask::Goto))
            && matches!(c.last.s("strategy"), Some("change_bearing" | "surface_forage"))
            && let Some((id,until)) = c.pillager_gap.take()
            && until > s.millis
            && let Some(e) = s.entity(id).filter(|e| e.alive && e.hostile && e.short_kind()=="pillager")
            && !s.entities.iter().any(|other| other.id!=id && other.alive && other.hostile
                && other.pos.distance_sqr(s.pos) < 32.*32.)
            && let Some(steps) = sheltered_survey(s,w,e)
            && let Some(to) = steps.last().map(|m| m.to)
        {
            self.nav.start(Goal::Block(to), NavSettings {
                allow_break:false, allow_place:false, allow_water:false, allow_parkour:false,
                allow_sprint:true, max_fall:1, max_nodes:320, max_fruitless_replans:1,
                ..Default::default()
            });
            self.nav.moves = steps;
            self.nav.segment_complete = true;
            c.last.set("strategy","sheltered_survey");
            c.last.set("destination",to.arr());
        }
        let lone = if ration && !close && pressure && visible_shooters.len()==1 {
            s.entity(visible_shooters[0].0).filter(|e| e.short_kind()=="pillager")
        } else { None };
        if let Some(e) = lone {
            c.pillager_gap=Some((e.id,s.millis.saturating_add(4000)));
        }
        let tracked = c.pillager_gap.filter(|&(_,until)| ration && until>s.millis)
            .and_then(|(id,_)|s.entity(id)).filter(|e| e.alive && e.hostile && e.short_kind()=="pillager");
        let behind = !ranged && !close && tracked.is_some_and(|e| protected_gap(w,s.pos,e.eye()));
        let sheltered_goal = matches!(c.evade.goal, Some(Goal::Block(_)));
        // At long range use the ordinary 21-block food margin. An exposed
        // pursuer crossing back into that margin takes priority immediately.
        let gap = lone.is_some_and(|e| e.pos.distance_sqr(s.pos)>=21.*21.)
            && s.hurt_time==0 && s.damage_taken==0. && !s.on_fire
            && s.inventory.iter().take(36).flatten().any(|it| it.count>0
                && !matches!(it.short(),"chicken"|"golden_apple"|"enchanted_golden_apple")
                && inventory::food_value(&it.id).is_some())
            && s.entities.iter().filter(|e| e.hostile && e.alive).all(|e|e.pos.distance_sqr(s.pos)>=21.*21.);
        // A fast pack can force a reversal at the edge of a clearing
        // before the 16-block moving goal is reached. Use the first
        // continuous opening that covers selection, aiming and a full bite.
        // Do not relax the other meal guards or stop for a trailing mob.
        let running_gap = pursuit && hungry_chase && meal_gap && !close && !shooter_present
            && c.evade.active() && s.hurt_time == 0 && s.damage_taken == 0.
            && c.melee_runner.is_some_and(|(id, until)| s.millis < until
                && s.entity(id).is_some_and(|e| e.short_kind() == "spider"))
            && retreat_meal::pack_gap(s);
        if s.on_ground && (behind || gap || running_gap) {
            c.evade.stop();
            c.retry_evade=0;
            return self.retreat_meal(s,w);
        }
        let keep_cover = sheltered_goal && c.evade.active() && !close && tracked.is_some()
            && s.millis < c.cover_after && (!ranged || lone.is_some())
            && matches!(&c.evade.goal,Some(Goal::Block(p)) if tracked.is_some_and(|e|
                protected_gap(w,p.bottom_center(),e.eye()) && e.pos.distance_sqr(s.pos)>=7.*7.));
        if sheltered_goal && !keep_cover {
            c.evade.stop();
            c.retry_evade=0;
        }
        if s.on_ground && s.millis>=c.cover_after && let Some(e)=lone {
            c.cover_after=s.millis.saturating_add(1500);
            if let Some(p)=pillager_cover(s,w,e) {
                c.cover_after=s.millis.saturating_add(5000);
                c.reclaim=Default::default();
                c.campaign_input=None;
                c.entry=None;
                c.evade.start(Goal::Block(p),NavSettings {
                    allow_break:false, allow_place:false, allow_water:false, allow_parkour:false,
                    allow_sprint:s.food>6, max_fall:1, max_nodes:320, max_fruitless_replans:1,
                    ..Default::default()
                });
            }
        }
        // Brief occlusion may be a single tree. Finish the existing dry
        // retreat during the quiet interval without tracking through walls.
        let coast = recovering && self.eating.is_none() && c.pack.coast(s)
            && matches!(&c.evade.goal,Some(Goal::RunAway {distance:16.,..}))
            || recovering && shooter_present && matches!(&c.evade.goal,
            Some(Goal::RunAway { distance, .. }) if *distance > 16.);
        if !ranged && !pursuit && !(recovering && close) && !coast && !keep_cover && s.on_ground {
            if c.evade.active() {
                c.retry_evade = 0;
            }
            c.evade.stop();
            return self.retreat_meal(s,w);
        }
        // Refresh only for a materially displaced or new visible threat,
        // preserving the navigator's stall watchdog on a stationary scene.
        let stale = (ranged || pursuit) && matches!(&c.evade.goal, Some(Goal::RunAway { from, distance })
            if (ranged && *distance <= 16.) || (pursuit && *distance != 16.)
                || threats.iter().any(|p| from.iter().all(|q| p.dist_sqr(*q) >= 16)));
        // An old endpoint can be reached inside the refresh cooldown.
        // Never hand off to a mission there while a visible archer has
        // closed the gap. A failed route still observes the normal backoff.
        let reached_old = (ranged || pursuit) && c.evade.active()
            && c.evade.goal.as_ref().is_some_and(|goal| goal.is_in_goal(s.feet()));
        // A newly visible archer must not wait out a melee route's
        // refresh timer, even if the runner was visible last tick.
        let upgrade = emergency && c.evade.active()
            && matches!(&c.evade.goal, Some(Goal::RunAway {distance:9.,..}))
            || ranged && c.evade.active() && matches!(&c.evade.goal,
            Some(Goal::RunAway { distance: 16., .. }));
        if pressure && s.on_ground
            && (upgrade || reached_old || s.millis >= c.retry_evade && (!c.evade.active() || stale)) {
            threats.sort_unstable_by_key(|p| p.dist_sqr(s.feet()));
            threats.truncate(12);
            c.reclaim = Default::default();
            c.campaign_input = None;
            c.entry = None;
            c.evade.start(
                Goal::RunAway { from: threats, distance: if ranged { 28. } else if pursuit { 16. } else { 9. } },
                NavSettings {
                    allow_break: false, allow_place: false, allow_water: false,
                    allow_parkour: false, allow_sprint: s.food > 6, max_fall: 1,
                    max_nodes: 1200, max_fruitless_replans: 2, ..Default::default()
                },
            );
            c.retry_evade = s.millis + 1200;
        }
        if !c.evade.active() { return None; }
        let f = s.feet();
        // Keep the route outside the newly opened gap even when the
        // A* endpoint on the other side of the pack looks cheaper.
        if emergency { visible_shooters = pack; }
        visible_shooters.sort_unstable_by_key(|(_, a)| f.offset(0, a.y - f.y, 0).dist_sqr(*a));
        visible_shooters.truncate(12);
        let range = visible_shooters.first().map_or(0., |&(_, a)| {
            (f.offset(0, a.y - f.y, 0).dist_sqr(a) as f64).sqrt()
        });
        let controls = if range >= 12. || emergency && range >= 5. {
            // Allow a small lateral adjustment on angled approaches. At
            // long range preserve space to turn around terrain obstacles.
            let margin = (range - 0.75).min(21.);
            c.evade.tick_escape(s, &EscapeMargin {
                world: w, archers: &visible_shooters, min_sq: margin * margin,
            })
        } else {
            c.evade.tick_escape(s, w)
        };
        let controls = if (emergency || coast && !shooter_present) && self.eating.is_none()
            && c.pack.redirect(s,w,&mut c.evade,&controls)
        {
            c.evade.tick_escape(s,w)
        } else { controls };
        // The navigator measures full blocks. It can arrive just inside
        // the continuous tracking radius. Hand off on this same tick so
        // a paused child cannot start a generic meal without the gap checks.
        if pursuit && meal_gap && !c.evade.active()
            && c.evade.goal.as_ref().is_some_and(|g| g.is_in_goal(s.feet()))
        {
            c.retry_evade = 0;
            return self.retreat_meal(s,w);
        }
        // If boxed in, leave the ordinary defensive controller available.
        c.evade.active().then_some(controls)
    }

    fn shelter_if_needed(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView) -> bool {
        if !c.shelter
            || s.millis < c.shelter_after
            || s.health > 10.
            || s.food < 14
            || !s.on_ground
            || s.hurt_time > 0
            || c.awaiting
            || c.stages[c.index].b("allowPlace") == Some(false)
        {
            return false;
        }
        let threat = s
            .entities
            .iter()
            .filter(|e| e.alive && e.hostile && !e.is_player)
            .map(|e| e.pos.distance_sqr(s.pos))
            .fold(f64::INFINITY, f64::min);
        if !(36.0..=256.).contains(&threat) {
            return false;
        }
        c.shelter_after = s.millis + 60_000;
        let reply = self.call_inner("baritone.shelter", &Json::obj().with("timeoutSeconds", 30), s, w);
        if let Some(code) = reply.s("error") {
            self.campaign_failure(c, s, code, &Json::obj().with("kind", "shelter"));
            return false;
        }
        c.last = Json::obj().with("action", "baritone.shelter").with("reply", reply);
        c.phase = "sheltering";
        c.next = s.millis + 1000;
        true
    }

    fn scout(&mut self, c: &mut Campaign, s: &Snapshot, w: &dyn BlockView, stage: &Json, next: &Json) {
        // The movement executor uses the cell above partial ground. Survey
        // the same cell on mud and paths, keeping the actual eye and height
        // for every interaction outside this planning pass.
        let mut normalized;
        let standing = crate::path::executor::standing_pos(s, w);
        let s = if s.on_ground && standing != s.feet() {
            normalized = s.clone();
            normalized.pos.y = standing.y as f64;
            &normalized
        } else { s };
        let ids: Vec<_> = next
            .get("lookFor")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .map(|id| id.trim_start_matches("minecraft:"))
            .collect();
        let allow_break = stage.b("allowBreak").unwrap_or(stage.s("goal") == Some("credits"));
        // A mob retreat can displace a pinned gather beyond the local survey.
        // Keep one short-lived return across an interrupted change of face.
        if next.s("kind") == Some("gather") && next.b("noTerrainEdits") == Some(true)
            && allow_break && stage.b("freshWorld") == Some(true) && stage.s("goal") == Some("credits")
            && c.retries <= 2 && (1..10).contains(&s.count("obsidian"))
            && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            && let Some(p) = observed_block(next)
            && w.block(p).is_some_and(|b| b.id == "obsidian")
        {
            c.interrupted_bank = Some((p, s.tick.saturating_add(600)));
        }
        // A wooden spare can fund the walk out but cannot mine iron. Once
        // the iron planner spends its tier-specific climb reserve, retain
        // that decision across higher treads where the budget shrinks.
        if next.b("returnForHandles") == Some(true) && next.s("kind") == Some("scout")
            && ids.contains(&"oak_log")
        {
            c.return_for_handles = true;
            c.reserve_return(s, stage); // Recheck scope and any intervening pickup.
        }
        // Turning the same angle after each equal-length leg traces a
        // bounded polygon. Hold a heading while making progress and choose
        // another only after a blocked leg or an unrelated task.
        let origin = crate::forage::survey_feet(s,w);
        if !ids.iter().any(|id| id.ends_with("_ore")) {
            c.ore_surveys.clear();
            c.wet_probe = None;
            c.ore_mouth = None;
        } else if c.ore_surveys.last() != Some(&origin) {
            if c.ore_surveys.len() >= 12 { c.ore_surveys.remove(0); }
            c.ore_surveys.push(origin);
        }
        // Count stone scouts that keep failing around one spot. The local
        // fallbacks (new stair origin, short bearings, canopy steps) only move
        // a few blocks, so without this a forest spawn with deep soil can
        // circle the same trees indefinitely.
        c.stone_loop = if ids.contains(&"stone") && next.s("kind") == Some("scout") {
            match c.stone_loop {
                Some((anchor, n)) if horizontal_dist_sqr(anchor, origin) <= STONE_LOOP_RADIUS_SQR => Some((anchor, n + 1)),
                _ => Some((origin, 1)),
            }
        } else { None };
        c.stationary_surveys = if c.last_survey.replace(origin) == Some(origin) {
            c.stationary_surveys.saturating_add(1)
        } else { 0 };
        if c.stationary_surveys == 0 { c.shelf_attempts.clear(); }
        let mut survey_angle = None;
        let pending = c.survey_pending.take();
        if let Some(from) = c.search_origin.take() {
            let (dx, dz) = (origin.x - from.x, origin.z - from.z);
            if dx.abs() + dz.abs() <= 3 && pending != Some(origin) {
                c.bearing = c.bearing.wrapping_add(1);
                if let Some(failed) = pending { c.remember_surface(failed, s.tick); }
            } else if let Some(target) = pending && (dx != 0 || dz != 0) {
                // A chase can move us several legs backward through explored
                // timber country. Don't treat a retreat as a survey bearing.
                // Forward progress still follows the actual terrain detour.
                let (tx,tz)=(target.x-from.x,target.z-from.z);
                let swept_back = stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
                    && next.s("kind")==Some("scout") && ids.iter().any(|id|id.ends_with("_log"))
                    && (tx!=0 || tz!=0)
                    && i64::from(dx)*i64::from(tx)+i64::from(dz)*i64::from(tz)<=0
                    && horizontal_dist_sqr(origin,from)>=horizontal_dist_sqr(target,from);
                let (x,z) = if swept_back { (tx,tz) } else { (dx,dz) };
                survey_angle = Some((z as f64).atan2(x as f64));
            }
        }
        let angle = c.bearing as f64 * 2.3999632297;
        c.heading += 1;
        let span = stage.i("stride").unwrap_or(16).clamp(4, 64) as f64;
        let mut goal = Goal::Xz {
            x: origin.x + (angle.cos() * span).round() as i32,
            z: origin.z + (angle.sin() * span).round() as i32,
        };
        let mut strategy = "change_bearing";
        let food_search = matches!(next.s("kind"), Some("forage" | "select_food"));
        if food_search && stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("allowWater")!=Some(false) && stage.b("explore")!=Some(false) && (62..=70).contains(&origin.y)
            && s.on_ground && !s.in_water && s.integrated && !s.creative
            && matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld")
        {
            c.remember_surface(origin,s.tick);
            // Surface coverage counts distinct origins. A two-stop island
            // can consume an entire food reserve without ever recording five.
            c.food_legs.retain(|&(_, t)| t <= s.tick && s.tick - t < 600);
            if c.food_legs.back().is_none_or(|&(p, _)| p.dist_sqr(origin) >= 4) {
                if c.food_legs.len() == 4 { c.food_legs.pop_front(); }
                c.food_legs.push_back((origin, s.tick));
            }
            if c.food_legs.len() == 4
                && c.food_legs[0].0.dist_sqr(c.food_legs[2].0) <= 2
                && c.food_legs[1].0.dist_sqr(c.food_legs[3].0) <= 2
                && c.food_legs[2].0.dist_sqr(origin) <= 100
                && c.food_legs[3].0 == origin
                && c.survey_crossing(s, w, stage, false)
            {
                c.food_legs.clear();
                return;
            }
            if c.surface_surveys.len()>=5 && c.ocean_target(s).is_none() {
                if let Some(to)=c.channel.start(s,w,&c.surface_surveys) {
                    c.phase="crossing_channel";
                    c.last.set("strategy","crossing_channel");
                    c.last.set("destination",to.arr());
                    c.next=s.millis;
                    return;
                }
                if stage.b("allowPlace")!=Some(false)
                    && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
                    && !s.entities.iter().any(|e|e.is_player || e.short_kind()=="player")
                    && let Some(to)=c.boat.forage_target(s,w,&c.surface_surveys,allow_break)
                {
                    c.last.set("strategy","forage_coast");
                    c.last.set("destination",to.block().arr());
                    c.phase="replanning";
                    c.next=s.millis;
                    return;
                }
                let banks=c.boat.stranded_banks(s);
                if !banks.is_empty() && !buried(w,origin)
                    && let Some(to)=banks.into_iter().find_map(|bank| c.island.forage_exit(s,w,stage,bank))
                {
                    c.phase="island_departure";
                    c.last.set("strategy","forage_swim");
                    c.last.set("destination",to.arr());
                    c.next=s.millis;
                    return;
                }
            }
        }
        let seek_lake = next.b("seekLake") == Some(true) && next.s("kind") == Some("scout")
            && matches!(stage.s("goal"), Some("credits" | "dragon" | "portal" | "eyes"))
            && matches!(ids.as_slice(), ["gravel" | "water" | "lava"])
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld");
        // The same surface supplies can be requested before or after the
        // optional lake survey. A verified exit must survive that handoff,
        // even when this scout has no returnForHandles or seekLake marker.
        let surface_supply = ids.as_slice()==["gravel"] && next.b("forFlint")==Some(true)
            || next.b("returnForHandles")==Some(true) && ids.iter().any(|id|id.ends_with("_log"))
            || !ids.is_empty() && ids.iter().all(|id|id.ends_with("_log") || id.ends_with("_stem"));
        let dune_scout = next.s("kind")==Some("scout")
            && (seek_lake || surface_supply || c.lake_recovery.retries>=LakeRecovery::LIMIT && ids.contains(&"iron_ore"));
        let dune_exit = if allow_break && (food_search || dune_scout) && origin.y>=48
            && stage.b("freshWorld")==Some(true) && dune::roof(w,origin)
        {
            if food_search { dune::repair(s,w,stage) } else { dune::rejoin(s,w,stage) }
        } else { None };
        let dune_return = dune_exit.is_some();
        c.last.set("duneReturn",dune_return);
        if seek_lake && !dune_return {
            c.lake_recovery.revisit(origin, s);
            if !c.survey_lakes(stage) {
                let paused = c.lake_recovery.retries >= LakeRecovery::LIMIT
                    && c.survey_budget_available(stage) && !c.lava_survey.exhausted
                    && stage.b("freshWorld") == Some(true) && allow_break
                    && (origin.y < 48 || buried(w, origin));
                c.lake_recovery.underground_exit = paused;
                c.last.set("strategy", if paused { "lake_exit_blocked" } else { "lake_search_exhausted" });
                c.phase = "retrying";
                return;
            }
        }
        let recover_lake = seek_lake && c.lake_recovery.retries >= 2
            && allow_break && stage.b("freshWorld") == Some(true)
            && s.on_ground && !s.in_water && !s.in_lava && !s.on_fire;
        let seek_bank = ids.contains(&"obsidian") && (ids.contains(&"water") || ids.contains(&"lava"));
        // In deserts seek unexplored surface routes until an actual trunk
        // enters survey range. Never mine blindly into the side of a dune.
        let barren = ids.iter().any(|id| id.ends_with("_log"))
            && w.block(origin.down()).is_some_and(|b| {
                matches!(b.id.as_str(), "sand" | "red_sand" | "sandstone" | "red_sandstone")
            })
            && nearest_tree(s, w, &ids).is_none();
        let mut surface_walk = None;
        let mut tree_walk = None;
        let mut blind_descent = false;
        let mut return_step = None;
        if c.last.get("aquiferLift").is_some() { c.last.set("aquiferLift",false); }
        if c.last.get("gravelStair").is_some() { c.last.set("gravelStair",Json::Null); }
        let diamond_scout = ids.contains(&"diamond_ore") || ids.contains(&"deepslate_diamond_ore");
        let fresh_scout = allow_break && stage.b("freshWorld") == Some(true)
            && next.s("kind") == Some("scout")
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld");
        if !seek_lake && !seek_bank && stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true) && allow_break && stage.b("allowPlace") != Some(false)
            && stage.b("speedcast") != Some(false) && s.millis >= c.cast_after && c.survey_lakes(stage)
            && (food_search || fresh_scout && ids.iter().any(|id| id.ends_with("_log")
                || matches!(*id, "iron_ore" | "deepslate_iron_ore" | "stone" | "cobblestone")))
        {
            c.speedcast.remember_bank(s, w);
        }
        // A conventional frame still needs ignition after lake scouting
        // expires. Reuse the dry gravel routes without charging or reviving
        // the optional lava survey. Active gravel recycling runs first.
        let seek_flint = fresh_scout && !seek_lake && ids.as_slice() == ["gravel"]
            && next.b("forFlint") == Some(true) && stage.s("goal") == Some("credits")
            && stage.b("allowPlace") != Some(false) && stage.b("explore") != Some(false)
            && s.integrated && s.in_world && !s.creative && !s.dead && s.on_ground
            && !s.in_water && !s.in_lava && !s.on_fire && s.health > 10. && s.food > 10
            && s.inventory.iter().take(36).any(Option::is_none)
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            && s.count("obsidian") >= 10 && s.count("iron_ingot") > 0 && s.count("flint") == 0
            && crate::speedcast::igniter(s).is_none();
        let bank_search = seek_lake || seek_flint;
        if fresh_scout && ids.iter().any(|id| id.ends_with("_log"))
            && (c.stair_exit.as_ref().is_some_and(|(dim, p)| *dim == s.dimension && p.y > origin.y)
                || buried(w, origin))
        {
            c.revisit.remember(s, w);
        }
        let mut gravel_lift = false;
        let continuing_ramp = c.last.b("gravelRamp")==Some(true);
        if continuing_ramp { c.last.set("gravelRamp",false); }
        if c.last.get("duneStair").is_some() { c.last.set("duneStair",false); }
        if c.last.get("gravelHeel").is_some() { c.last.set("gravelHeel",false); }
        if c.last.get("gravelBranch").is_some() { c.last.set("gravelBranch",false); }
        if c.last.get("gravelWalk").is_some() { c.last.set("gravelWalk",false); }
        let ore_escape = fresh_scout && stage.s("goal") == Some("credits")
            && stage.b("allowPlace") != Some(false) && stage.b("explore") != Some(false)
            && ids.iter().any(|id| id.ends_with("_ore"))
            && s.health >= 12. && s.food >= 12 && s.damage_taken == 0. && s.hurt_time == 0;
        // A capped aquifer is still below us when the first pillar leg ends.
        // Recheck the escape before surveying our own fresh pillar as ore terrain.
        c.ore_mouth = c.ore_mouth.filter(|p| p.x == origin.x && p.z == origin.z && p.y >= origin.y);
        // After a failed iron descent above a flooded cave, an open
        // single tread can be the only way out. Keep the water seal and
        // continue rising while the spent probe is in recent history.
        let safe_iron_scout = ore_escape && s.integrated && ids.contains(&"iron_ore")
            && s.on_ground && !s.creative && !s.in_water && !s.in_lava && !s.on_fire
            && !s.entities.iter().any(|e|e.is_player || e.alive && e.hostile && e.pos.distance_sqr(s.pos)<144.)
            && s.players.iter().all(|(id,_)|!id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && origin.y>=48 && next.i("nearbyMatches").unwrap_or(0)==0;
        // A long ascent evicts the bottom from the 12-entry survey ring.
        // Retain a witnessed wet floor only to bias dry surface relocation.
        c.wet_probe = c.wet_probe.filter(|&(p,t)| s.tick.checked_sub(t).is_some_and(|dt| dt<2400)
            && horizontal_dist_sqr(p,origin)<256 && w.block(p.down().down()).is_some_and(|b| b.is_water()));
        if safe_iron_scout && w.block(origin.down().down()).is_some_and(|b| b.is_water()) {
            c.wet_probe=Some((origin,s.tick));
        }
        let above_water = safe_iron_scout
            && c.ore_surveys.iter().any(|&p| (p.y<origin.y || p==origin && c.stationary_surveys>=2)
                && p.y>=origin.y-12 && horizontal_dist_sqr(p,origin)<=144
                && w.block(p.down().down()).is_some_and(|b| b.is_water()))
            && [(1,0),(-1,0),(0,1),(0,-1)].iter().any(|&(x,z)|
                w.block(origin.offset(x,1,z)).is_some_and(|b|b.is_air()));
        if fresh_scout && !food_search && !dune_return && (seek_bank || seek_lake && ids.as_slice()==["lava"])
            && let Some(moves) = c.gate_return.route(s, w, stage, span)
        {
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "return_lit_gate";
        } else if let Some(moves)=dune_exit {
            if c.lake_recovery.retries>=LakeRecovery::LIMIT && c.survey_budget_available(stage) {
                c.lake_recovery.underground_exit=true;
            }
            goal=Goal::Block(moves.last().unwrap().to);
            surface_walk=Some(moves);
            strategy="leave_stone_stair";
        // At the survey cap, a new shaft can spend the last ignition
        // ingot even when a dry bank is only a few steps away. Permit one
        // proved walk, never another exploration leg or a blind excavation.
        } else if fresh_scout && !dune_return && !seek_lake && !c.ignition_approached
            && !c.ignition_recycled && next.i("nearbyMatches") == Some(0)
            && ids.iter().any(|id| matches!(*id, "iron_ore" | "diamond_ore" | "obsidian"))
            && s.count("flint") + s.count("gravel") == 0
            && self.funded_ignition(c, s, w, stage)
            && let Some(banks) = next.get("ignitionBanks").and_then(Json::as_array)
            && let Some((bank, moves)) = c.forage.ignition_bank(s, w, banks)
            && let Some(last) = moves.last()
            && crate::progression::deep_supply::ignition_at(s, w, &self.events, last.to, bank)
        {
            c.ignition_approached = true;
            goal = Goal::Block(last.to);
            c.last.set("ignitionBank", bank.arr());
            surface_walk = Some(moves);
            strategy = "approach_ignition";
        } else if ore_escape && c.stationary_surveys < 2
            && let Some(mouth) = c.ore_mouth
            && let Some(moves) = vertical::ore_return(s, w, mouth)
        {
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = if origin == mouth { "change_stair_origin" } else { "shaft_up" };
        } else if above_water && buried(w,origin)
            && let Some(m)=upwards_step(s,w,c.heading,None)
        {
            goal=Goal::Block(m.to);
            return_step=Some(m);
            strategy="cut_return_step";
        } else if safe_iron_scout && c.stationary_surveys < 2
            && let Some((floor,_))=c.wet_probe
            && origin.y>=floor.y+3 && !buried(w,origin)
            && let Some(moves)=forage_exit::away_from(s,w,span,&c.surface_surveys,floor)
        {
            c.remember_surface(origin,s.tick);
            goal=Goal::Block(moves.last().unwrap().to);
            surface_walk=Some(moves);
            strategy="leave_bank_pocket";
        } else if above_water && !buried(w,origin)
            && let Some(moves)=forage_exit::bank_route(s,w,span,&c.surface_surveys)
        {
            c.remember_surface(origin,s.tick);
            goal=Goal::Block(moves.last().unwrap().to);
            surface_walk=Some(moves);
            strategy="leave_bank_pocket";
        } else if (food_search || next.s("kind")==Some("scout")
            && (seek_lake || seek_bank || surface_supply || ids.iter().any(|id|id.ends_with("_ore"))))
            && stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && self.extra.settings.max_fall>=1
            && (origin.y<48 || buried(w,origin))
            && let Some(moves)=vertical::gravel_gallery(s,w,allow_break)
        {
            goal=Goal::Block(moves.last().unwrap().to);
            surface_walk=Some(moves);
            strategy="rejoin_gravel_gallery";
        } else if food_search && stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && (origin.y<48 || buried(w,origin))
            && let Some(mut moves)=vertical::gravel_walk(s,w,allow_break)
        {
            c.last.set("gravelWalk",true);
            goal=Goal::Block(moves.last().unwrap().to);
            if moves[0].breaks.is_empty() {
                surface_walk=Some(moves);
                strategy="leave_stone_stair";
            } else {
                return_step=moves.pop();
                strategy="cut_return_step";
            }
        } else if stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && (food_search || next.s("kind")==Some("scout"))
            && let Some(bank)=c.boat.resume_deck(s,w,allow_break)
        {
            c.last.set("strategy","recover_boat_footing");
            c.last.set("destination",bank.arr());
            c.phase="boating";
            c.next=s.millis;
            return;
        } else if let Some(support) = crate::forage::ledge_support(s,w) {
            goal = Goal::Block(support);
            strategy = "recover_footing";
        } else if stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && self.extra.settings.max_fall>=1
            && (food_search || next.s("kind")==Some("scout"))
            && let Some(moves)=vertical::heel_exit(s,w)
        {
            c.last.set("gravelHeel",true);
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "recover_footing";
        } else if fresh_scout && ids.contains(&"stone") && c.stationary_surveys < 2
            && next.i("nearbyMatches").unwrap_or(0)==0 && c.stair_exit.is_none()
            && let Some(moves) = dune::route(s,w,stage,c.heading)
        {
            c.dune_stair=std::iter::once(origin).chain(moves.iter().map(|m|m.to)).collect();
            c.last.set("duneStair",true);
            goal=Goal::Block(moves.last().unwrap().to);
            strategy="stone_stair";
            surface_walk=Some(moves);
        } else if fresh_scout && stage.s("goal") == Some("credits")
            && stage.b("allowPlace") != Some(false) && stage.b("explore") != Some(false)
            && (origin.y < 48 || buried(w, origin))
            && let Some(moves) = vertical::gravel_exit(s, w)
        {
            // Independent of the lake retry budget. A stranded iron survey
            // after an interrupted return needs this same physical exit.
            goal = Goal::Block(moves.last().unwrap().to);
            gravel_lift = moves[0].kind == crate::path::MoveKind::Pillar;
            surface_walk = Some(moves);
            strategy = if gravel_lift { "shaft_up" } else { "leave_stone_stair" };
            c.last.set("gravelLift", gravel_lift);
        } else if ore_escape && ids.contains(&"diamond_ore") && next.i("nearbyMatches").unwrap_or(0) == 0
            && let Some(moves) = vertical::gravel_branch(s, w, &c.ore_surveys)
        {
            let top = moves.last().unwrap().to;
            // Keep this landing until a lateral stair leaves the column.
            // Otherwise a dirt pillar can become the next blind descent.
            c.ore_mouth = Some(top);
            c.last.set("gravelBranch", true);
            gravel_lift = true;
            goal = Goal::Block(top);
            surface_walk = Some(moves);
            strategy = "shaft_up";
        } else if (c.stationary_surveys>0 || continuing_ramp)
            && (food_search || next.s("kind")==Some("scout")
                && (seek_lake || seek_bank || surface_supply || ids.iter().any(|id|id.ends_with("_ore"))))
            && stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && allow_break && buried(w,origin)
            && let Some(mut moves)=vertical::gravel_ramp(s,w)
        {
            // A dry walk is a separate receipt. Observe the new footing
            // and clearances before handing the executor a rising cut.
            c.last.set("gravelRamp",true);
            goal=Goal::Block(moves.last().unwrap().to);
            if moves[0].kind==crate::path::MoveKind::Ascend {
                return_step=moves.pop();
                strategy="cut_return_step";
            } else {
                surface_walk=Some(moves);
                strategy="leave_stone_stair";
            }
        } else if stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && next.b("optionalTimber")==Some(true)
            && c.stationary_surveys < 2 && c.trunk_attempt != Some(origin)
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && let Some(m)=super::canopy::spruce_exit(s,w)
            && m.breaks.is_empty() && m.place.is_none() && origin.y-m.to.y<=self.extra.settings.max_fall
        {
            // A failed optional pickup grants no permission to break the tree.
            goal=Goal::Block(m.to);
            return_step=Some(m);
            strategy="leave_canopy";
        } else if stage.b("freshWorld") == Some(true) && c.stationary_surveys < 2
            && c.trunk_attempt != Some(origin)
            && (next.s("kind") == Some("scout") || food_search)
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && let Some(m) = vertical::crown(s, w, allow_break)
        {
            goal = Goal::Block(m.to);
            return_step = Some(m);
            strategy = "leave_canopy";
        } else if let Some((anchor, n)) = c.stone_loop
            && n >= STONE_LOOP_LIMIT
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && origin.y >= 48 && !buried(w, origin)
        {
            // Leave the area along a fresh bearing, away from where the
            // failed surveys started, and count again from wherever it ends.
            let away = if origin.x != anchor.x || origin.z != anchor.z {
                ((origin.z - anchor.z) as f64).atan2((origin.x - anchor.x) as f64)
            } else { angle };
            let a = away + (c.bearing % 3) as f64 * 0.6 - 0.6;
            goal = Goal::Xz {
                x: origin.x + (a.cos() * STONE_LOOP_ESCAPE).round() as i32,
                z: origin.z + (a.sin() * STONE_LOOP_ESCAPE).round() as i32,
            };
            c.bearing = c.bearing.wrapping_add(1);
            c.stone_loop = None;
            c.search_origin = Some(origin);
            strategy = "escape_stone_loop";
        } else if fresh_scout && bank_search && ids.as_slice() == ["gravel"]
            && let Some(moves) = c.forage.quarry_gravel(s, w)
            && let Some(last) = moves.last()
        {
            goal = Goal::Block(last.to);
            surface_walk = Some(moves);
            strategy = "approach_gravel";
        } else if fresh_scout && bank_search && ids.as_slice() == ["gravel"]
            && stage.s("goal") == Some("credits") && stage.b("explore") != Some(false)
            && next.b("forFlint") == Some(true) && next.i("nearbyMatches").unwrap_or(0) > 0
            && c.stationary_surveys < 2
            && let Some((p,moves)) = c.forage.shallow_gravel(s,w)
            && let Some(last) = moves.last()
        {
            goal = Goal::Block(last.to);
            // A dry hillside walk can also end in a descent. Only an
            // actual single stair cut needs the terrain-edit controller.
            if moves.len() == 1 && last.kind == crate::path::MoveKind::Descend && !last.breaks.is_empty() {
                c.last.set("gravelStair",Json::obj().with("pos",p.arr()));
                c.trail.observe(s,w,true);
                if c.stair_exit.as_ref().is_none_or(|(dim,q)| dim != &s.dimension || q.y < origin.y) {
                    c.stair_exit = Some((s.dimension.clone(),origin));
                }
                strategy = "cut_return_step";
                return_step = moves.into_iter().next();
            } else {
                surface_walk = Some(moves);
                strategy = "approach_gravel";
            }
        } else if fresh_scout && ids.iter().any(|id| matches!(*id, "iron_ore" | "deepslate_iron_ore"))
            && let Some(moves) = c.revisit.route(s, w)
            && let Some(last) = moves.last()
        {
            goal = Goal::Block(last.to);
            surface_walk = Some(moves);
            strategy = "revisit_iron";
        } else if fresh_scout && s.millis >= c.cast_after && !c.survey_lakes(stage) && c.stationary_surveys < 2
            && (s.count("water_bucket") == 0 || !c.survey_budget_available(stage) || c.lava_survey.exhausted)
            && let Some(moves) = c.departure.route(s, w, stage, next, &self.events)
            && let Some(last) = moves.last()
        {
            goal = Goal::Block(last.to);
            surface_walk = Some(moves);
            strategy = "approach_bank";
        } else if next.s("kind") == Some("done") && matches!(s.dimension.as_str(), "minecraft:the_end" | "the_end") {
            // The fountain is on the central island. Looking for it should
            // not send a tired player away toward the void.
            goal = Goal::Xz { x: 0, z: 0 };
            strategy = "find_fountain";
        } else if allow_break && stage.b("freshWorld") == Some(true)
            && next.s("kind") == Some("scout") && ids.iter().any(|id| id.ends_with("_log"))
            && self.nav_task.is_none() && self.mission.is_none()
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && let Some(m) = super::canopy::trunk_step(s, w, &ids)
        {
            goal = Goal::Block(m.to);
            return_step = Some(m);
            strategy = "leave_canopy";
        } else if !food_search && !seek_lake && !s.on_fire && ids.iter().any(|id| id.ends_with("_log"))
            && origin.y >= 48 && !buried(w, origin)
            && let Some((p, moves)) = c.forage.tree_route(s, w, &ids, span,
                c.stair_exit.as_ref().filter(|(dim, p)| *dim == s.dimension && p.y > origin.y).map(|(_, p)| *p))
        {
            goal = Goal::Block(p);
            tree_walk = Some(moves);
            strategy = "tree_waypoint";
        } else if (food_search || fresh_scout && !seek_lake && ids.iter().any(|id|id.ends_with("_log")))
            && stage.s("goal")==Some("credits") && stage.b("freshWorld")==Some(true)
            && stage.b("explore")!=Some(false) && stage.b("allowWater")!=Some(false)
            && (62..=66).contains(&origin.y) && s.integrated && !s.creative && s.on_ground
            && !s.in_water && s.inventory.iter().flatten().all(|i|i.count==0)
            && c.ocean_target(s).is_none() && !buried(w,origin)
            && let Some(to)={
                c.remember_surface(origin,s.tick);
                c.channel.start(s,w,&c.surface_surveys).map(|p|("crossing_channel",p))
                    .or_else(|| c.island.start(s,w,stage,&c.surface_surveys).map(|p|("island_departure",p)))
            }
        {
            c.phase=to.0;
            c.last.set("strategy",to.0);
            c.last.set("destination",to.1.arr());
            c.next=s.millis;
            return;
        } else if (food_search || barren || bank_search
            || (ids.iter().any(|v| v.ends_with("_log"))
                && (origin.y < 48 || buried(w, origin) || c.stair_exit.as_ref().is_some_and(|(_, p)| p.y > origin.y)))
            || seek_bank)
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        {
            // Never let a failed food search become a horizontal strip mine.
            // Prefer the open stair. A missing tread can strand us one block
            // below it after mining, so test a reachable route before use.
            let exit = c
                .stair_exit
                .as_ref()
                .filter(|(dim, p)| dim == &s.dimension && p.y > origin.y)
                .map(|(_, p)| *p);
            // A fully supplied lava search can lose every local retry on
            // an empty riverbank even when the next iron scout immediately
            // walks out. Try the same reversible exit before switching
            // goals. Direct approaches still get the first two attempts.
            let stalled_cast_bank = recover_lake && ids.as_slice() == ["lava"]
                && stage.s("goal") == Some("credits") && stage.b("speedcast") != Some(false)
                && stage.b("allowPlace") != Some(false) && s.integrated && !s.creative
                && s.health >= 16. && s.food >= 16 && s.hurt_time == 0 && s.damage_taken == 0.
                && s.count("water_bucket") > 0 && s.count("bucket") > 0
                && crate::speedcast::igniter(s).is_some()
                && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
                && !s.entities.iter().any(|e| e.is_player || e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.);
            // A vertical descent consumes the floor of its own mouth.
            // Surfacing on a lower riverbank does not cross the saved Y.
            // Retire that marker only for a verified dry surface walk,
            // never on missing chunk data or a merely higher landing.
            if exit.is_some_and(|p|c.dune_stair.first()==Some(&p))
                && c.stationary_surveys<2
                && let Some(moves)=dune::back(s,w,&c.dune_stair)
            {
                c.last.set("duneStair",true);
                goal=Goal::Block(moves.last().unwrap().to);
                surface_walk=Some(moves);
                strategy="leave_stone_stair";
            } else if (seek_bank || stalled_cast_bank) && fresh_scout && c.stationary_surveys >= 2
                && stage.b("explore") != Some(false)
                && exit.is_none_or(|mouth| w.block(mouth.down()).is_some_and(|b| b.is_air())
                    && (2..=7).all(|y| w.block(origin.offset(0,y,0)).is_some_and(|b| b.is_air())))
                && let Some(moves) = forage_exit::bank_route(s, w, span, &c.surface_surveys)
                && let Some(last) = moves.last()
            {
                if exit.is_some() { c.stair_exit = None; }
                c.remember_surface(origin, s.tick);
                c.remember_surface(last.to, s.tick);
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "leave_bank_pocket";
            } else if seek_bank && fresh_scout && stage.s("goal") == Some("credits")
                && stage.b("explore") != Some(false) && c.stationary_surveys < 2
                && s.on_ground && !s.in_water && !s.in_lava && !s.using_item
                && let Some((p, until)) = c.interrupted_bank.take()
                && s.tick < until
                && let Some(moves) = crate::progression::obsidian::rejoin(s,w,p)
                && moves.iter().all(|m| return_path::dry_step(s,w,m.from,m.to,m.kind).is_some())
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "rejoin_obsidian_bank";
            } else if seek_bank
                && c.stationary_surveys < 2
                && let Some(p) = c.speedcast.survey_mining_bank(s,w,
                    fresh_scout && stage.s("goal") == Some("credits") && stage.b("fastStart") == Some(true)
                    && stage.b("allowPlace") != Some(false) && stage.b("speedcast") != Some(false)
                    && s.millis >= c.cast_after)
            {
                goal = Goal::Block(p);
                strategy = "approach_bank";
            } else if seek_bank && fresh_scout && ids.contains(&"lava") && c.stationary_surveys < 2
                && (15..18).contains(&s.food) && !Combat::exposed_to_bow(s, w)
                && let Some(slot) = c.deep_lake.opening_meal(s, w, stage, c.heading)
            {
                self.begin_meal(s, slot);
                c.last.set("strategy", "prepare_probe_meal");
                c.phase = "eating";
                c.next = s.millis + 100;
                return;
            } else if seek_bank && fresh_scout && ids.contains(&"lava") && c.stationary_surveys < 2
                && (stage.i("lakeSearchLegs").is_none() || c.survey_budget_available(stage))
                && let Some(moves) = c.deep_lake.leg(s, w, stage, &c.trail, c.heading)
                && let Some(last) = moves.last()
            {
                // Never mine toward a hidden fluid. A reachable dry bank with a
                // verified bucket preview takes precedence on every handoff.
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = if c.deep_lake.rejoining { "rejoin_lake_probe" } else { "deep_lake_probe" };
                if !c.deep_lake.rejoining && c.deep_lake.legs == 1 && origin.y >= 48 {
                    c.stair_exit = Some((s.dimension.clone(), origin));
                }
                if stage.i("lakeSearchLegs").is_some() { c.lake_legs += 1; }
                c.trail.observe(s, w, true);
                if c.deep_lake.opening_at(origin) { c.trail.reserve_probe(origin); }
            } else if seek_bank && fresh_scout && ids.contains(&"lava") && c.stationary_surveys < 2
                && exit.is_none() && let Some(moves) = c.deep_lake.downhill(s, w, stage)
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "descend_bank_valley";
            } else if c.stationary_surveys < 2 && (exit.is_some() || buried(w, origin) || origin.y < 48)
                && let Some(moves) = c.trail.route(s,w).or_else(|| {
                    (seek_flint || seek_bank && crate::progression::deep_meal::mine_cover(w, origin)).then(|| return_path::branch_ascent(s, w, &[])).flatten()
                })
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "leave_stone_stair";
            } else if let Some(p) = exit.filter(|&p| c.stationary_surveys < 2
                && origin.dist_sqr(p) <= 64 * 64 && footing(w, p) && dry_route(w, origin, p))
                .or_else(|| (c.stationary_surveys < 2 && (exit.is_some() || origin.y < 48 || buried(w, origin)))
                    .then(|| open_ascent(s, w, exit, allow_break)).flatten())
            {
                goal = Goal::Block(p);
                strategy = "leave_stone_stair";
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits")) && c.stationary_surveys < 2
                && (exit.is_some() || origin.y < 48 || buried(w, origin))
                && let Some(moves) = vertical::up(s,w,exit)
            {
                goal = Goal::Block(moves.last().unwrap().to);
                surface_walk = Some(moves);
                strategy = "shaft_up";
            } else if allow_break
                && (exit.is_some() || origin.y < 48 || buried(w, origin))
                && let Some(m) = ranked_upwards_step(s, w, c.heading, exit,
                    stage.b("freshWorld") == Some(true) && c.stationary_surveys < 2
                    && stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits")),
                    fresh_scout && stage.s("goal") == Some("credits") && stage.b("explore") != Some(false)
                        && ids.iter().any(|id|id.ends_with("_log")))
            {
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "cut_return_step";
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && stage.s("goal") == Some("credits") && stage.b("explore") != Some(false)
                && let Some(m) = mineral_exit::step(s, w, exit)
            {
                c.last.set("mineralExit", true);
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "cut_return_step";
            } else if allow_break && (origin.y < 48 || exit.is_some() || buried(w,origin))
                && let Some(p) = approach_ascent(s,w,c.heading)
            {
                goal = Goal::Block(p);
                strategy = "reach_return_step";
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && (origin.y < 48 || exit.is_some() || buried(w, origin))
                && let Some(m) = lateral_escape(s,w)
            {
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "cut_return_step";
            } else if fresh_scout && allow_break
                && ((next.b("returnForHandles")==Some(true) && ids.iter().any(|id|id.ends_with("_log")))
                    || seek_bank && origin.y < 48)
                && stage.s("goal")==Some("credits") && stage.b("explore")!=Some(false)
                && c.stationary_surveys % 8 == 1
                && let Some(moves)=mineral_exit::bypass(s,w,self.extra.settings.max_fall>=1)
                && let Some(last)=moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "leave_aquifer_lip";
            } else if seek_bank && fresh_scout && stage.s("goal")==Some("credits")
                && stage.b("explore")!=Some(false) && self.extra.settings.max_fall>=1
                && let Some(moves) = mineral_exit::aquifer_exit(s,w)
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "leave_aquifer_lip";
            } else if fresh_scout && seek_bank && origin.y<48 && stage.s("goal")==Some("credits")
                && stage.b("allowPlace")!=Some(false) && stage.b("explore")!=Some(false)
                && c.stationary_surveys % 8 == 1
                && let Some(moves)=mineral_exit::lift(s,w)
            {
                c.last.set("aquiferLift",true);
                goal=Goal::Block(moves.last().unwrap().to);
                surface_walk=Some(moves);
                strategy="shaft_up";
            } else if recover_lake && ids.as_slice()==["water"] && stage.s("goal")==Some("credits")
                && exit.is_none() && origin.y>=92 && !buried(w,origin)
                && s.integrated && !s.creative && s.health>=14. && s.food>=12
                && s.hurt_time==0 && s.damage_taken==0. && !s.using_item
                && s.count("bucket")>0 && s.count("water_bucket")==0
                && let Some(&(crest,_))=c.surface_surveys.iter().rev().find(|&&(p,t)|
                    s.tick>=t && s.tick-t<600 && p.y>=96 && (1..=4).contains(&(p.y-origin.y))
                        && (1..=36).contains(&horizontal_dist_sqr(p,origin)))
                && let Some(moves)=forage_exit::away_from(s,w,span,&c.surface_surveys,crest)
                && let Some(last)=moves.last()
                && last.to.y<=origin.y && !moves.iter().any(|m|m.to==crest)
            {
                // A two-step ridge descent resets the stationary watchdog.
                // On a blocked lower handoff, leave the old crest behind on
                // reversible ground before trying to climb right back up.
                c.remember_surface(origin,s.tick);
                c.remember_surface(last.to,s.tick);
                goal=Goal::Block(last.to);
                surface_walk=Some(moves);
                strategy="leave_bank_pocket";
            } else if recover_lake && exit.is_none() && origin.y >= 48 && !buried(w, origin)
                && let Some(m) = upwards_step(s, w, c.heading, None)
            {
                // approach_ascent proves a rising step from its destination.
                // Recheck and use it on arrival. Looking for another stance
                // first can alternate between the two sides of an open pit.
                goal = Goal::Block(m.to);
                if m.breaks.is_empty() {
                    surface_walk = Some(vec![m]);
                    strategy = "leave_stone_stair";
                } else {
                    return_step = Some(m);
                    strategy = "cut_return_step";
                }
            } else if recover_lake && exit.is_none() && origin.y >= 48 && !buried(w, origin)
                && let Some(p) = approach_ascent(s, w, c.heading)
            {
                // A gravel pocket may be open overhead yet too narrow for
                // a surface leg. Walk off loose footing to a verified tread.
                goal = Goal::Block(p);
                strategy = "reach_return_step";
            } else if food_search && exit.is_none() && !buried(w, origin)
                && let Some(p) = c.forage.field_waypoint(s,w)
            {
                goal = Goal::Block(p);
                strategy = "approach_field";
            } else if ids.contains(&"gravel") && c.stationary_surveys < 2
                && let Some(p) = c.forage.gravel_waypoint(s,w)
            {
                goal = Goal::Block(p);
                strategy = "approach_gravel";
            } else if seek_lake && !ids.contains(&"gravel") && c.stationary_surveys < 2
                && let Some(p) = c.speedcast.approach_bank(s,w)
            {
                goal = Goal::Block(p);
                strategy = "approach_bank";
            } else if seek_lake && ids.as_slice() == ["water"] && c.stationary_surveys < 2
                && c.speedcast.at_water_bank(s)
            {
                // The scout can be planned while descending and handed off
                // after landing. Replan on the live ray before walking away.
                c.phase = "settling_at_bank";
                c.last.set("strategy", "settle_for_water");
                c.next = s.millis + 250;
                return;
            } else if bank_search && !food_search && exit.is_none() && c.stationary_surveys < 2
                && ids.len()==1 && let Some(moves) = c.forage.bank_route(s,w,ids[0])
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = if ids[0]=="gravel" { "approach_gravel" } else { "approach_bank" };
            } else if bank_search && !food_search && exit.is_none() && c.stationary_surveys < 2
                && ids.as_slice() == ["gravel"]
                && let Some(moves) = c.forage.gravel_valley(s, w)
                && let Some(last) = moves.last()
            {
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "survey_gravel_valley";
            } else if food_search && exit.is_none() && stage.b("explore") != Some(false)
                && let Some(moves) = c.forage.food_walk(s,w,span,c.stationary_surveys >= 1,return_path::surface_step)
                && let Some(last) = moves.last()
            {
                c.remember_surface(origin,s.tick);
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "surface_forage";
            // A depleted respawn can be below the desert survey's health
            // threshold. The normal timber fallback rejects even stable sand.
            // On a repeated quiet scout, use the same checked, reversible
            // surface steps as a food search without enabling long jumps.
            } else if exit.is_none() && c.stationary_surveys >= 1
                && (food_search || barren && next.s("kind") == Some("scout")
                    && stage.s("goal") == Some("credits") && stage.b("freshWorld") == Some(true)
                    && s.integrated && !s.creative && !s.using_item && s.vehicle_id.is_none()
                    && s.health.is_finite() && s.health > 0. && s.hurt_time == 0 && s.damage_taken == 0.
                    && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(s.pos) < 144.))
                && stage.b("explore") != Some(false)
                && let Some(moves) = forage_exit::route(s, w, span, &c.surface_surveys)
                && let Some(last) = moves.last()
            {
                // Pin a short reversible exit before spending another tick's
                // search budget on the same distant survey candidates.
                c.forage.avoid_stall(origin, s.tick);
                c.remember_surface(origin, s.tick);
                c.remember_surface(last.to, s.tick);
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "leave_forage_pocket";
            } else if let Some(p) = (food_search || barren || bank_search || seek_bank)
                .then(|| if (seek_bank || (seek_lake && matches!(ids.as_slice(), ["water" | "lava"]))) && !food_search {
                    c.speedcast.mining_frontier(s, w, c.heading, span, exit)
                } else {
                    c.forage.frontier(s, w, c.heading, span, exit)
                })
                .flatten()
                .or_else(|| forage_stance(s, w, c.heading, span, exit))
            {
                goal = Goal::Block(p);
                strategy = if seek_bank && !food_search { "survey_bank" } else { "surface_forage" };
            } else if exit.is_none() && fresh_scout && stage.s("goal")==Some("credits")
                && stage.b("explore")!=Some(false)
                && (bank_search && ids.as_slice()==["gravel"] || barren && c.stationary_surveys==0)
                && let Some(moves)=forage_exit::sand_shelf(s,w,span,&c.surface_surveys)
                && let Some(last)=moves.last()
            {
                c.remember_surface(origin,s.tick);
                c.remember_surface(last.to,s.tick);
                goal=Goal::Block(last.to);
                surface_walk=Some(moves);
                strategy="leave_sand_shelf";
            } else if bank_search && fresh_scout && ids.as_slice() == ["gravel"]
                && exit.is_none() && stage.b("explore") != Some(false)
                && origin.y >= 96 && s.food >= 12 && s.health >= 12. && !s.using_item
                && s.hurt_time == 0 && s.damage_taken == 0.
                && s.count("flint") == 0 && crate::speedcast::igniter(s).is_none()
                && let Some(moves) = forage_exit::ridge_route(s, w, span, &c.surface_surveys)
                && let Some(last) = moves.last()
                && last.to.y <= origin.y - 2
            {
                // Series 25. Long surveys can spend the A* slice before
                // checking a short slope. Keep the exact reversible treads
                // and bill a normal gravel survey before trying to climb.
                c.remember_surface(origin, s.tick);
                c.remember_surface(last.to, s.tick);
                goal = Goal::Block(last.to);
                surface_walk = Some(moves);
                strategy = "survey_gravel_valley";
            } else if fresh_scout && stage.s("goal")==Some("credits") && exit.is_none()
                && stage.b("explore")!=Some(false) && c.stationary_surveys>=1
                && let Some(moves)=ridge::descent(s,w,self.extra.settings.max_fall)
                && let Some(last)=moves.last()
                && !(seek_lake && ids.as_slice()==["water"] && c.surface_surveys.iter().any(|&(p,t)|
                    p==last.to && s.tick>=t && s.tick-t<600))
            {
                if seek_lake && ids.as_slice()==["water"] {c.remember_surface(last.to,s.tick);}
                c.remember_surface(origin,s.tick);
                goal=Goal::Block(last.to);
                surface_walk=Some(moves);
                strategy="leave_ridge";
            } else if fresh_scout && stage.s("goal")==Some("credits") && exit.is_none()
                && stage.b("explore")!=Some(false) && c.stationary_surveys>=2
                && self.extra.settings.max_fall>=1
                && let Some(moves)=ridge::shelf(s,w)
                && let Some(last)=moves.last()
            {
                c.remember_surface(origin,s.tick);
                goal=Goal::Block(last.to);
                surface_walk=Some(moves);
                strategy="leave_ridge_shelf";
            } else if food_search && allow_break && stage.s("goal") == Some("credits")
                && stage.b("freshWorld") == Some(true) && stage.b("explore") != Some(false)
                && let Some(m) = super::canopy::pasture_exit(s, w, self.extra.settings.max_fall)
            {
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "leave_canopy";
            } else {
                // Open sky can fool the underground check in a narrow
                // pit. After two failed walks, try one supported step.
                if food_search && allow_break && stage.s("goal")==Some("credits")
                    && stage.b("freshWorld")==Some(true) && stage.b("explore")!=Some(false)
                    && c.stationary_surveys>=2 && !buried(w,origin)
                    && let Some(moves)=forage_exit::bank_escape(s,w)
                    && let Some(last)=moves.last()
                {
                    c.remember_surface(origin,s.tick);
                    goal=Goal::Block(last.to);
                    surface_walk=Some(moves);
                    strategy="leave_wet_bank";
                } else if allow_break && stage.b("freshWorld") == Some(true)
                    && c.stationary_surveys >= 2 && exit.is_none()
                    && origin.y >= 48 && !buried(w,origin)
                    && let Some(m) = upwards_step(s,w,c.heading,None)
                {
                    goal = Goal::Block(m.to);
                    return_step = Some(m);
                    strategy = "cut_return_step";
                } else if recover_lake && exit.is_none() && origin.y >= 48 && !buried(w, origin)
                    && let Some(m) = lateral_escape(s, w)
                {
                    goal = Goal::Block(m.to);
                    return_step = Some(m);
                    strategy = "cut_return_step";
                } else if stalled_cast_bank && exit.is_none()
                    && c.survey_crossing(s, w, stage, true)
                {
                    // No dry destination means there was no pair of goals
                    // for the overlap detector. Use the same proven landing
                    // after two local misses, before spending all retries.
                    return;
                } else {
                    // Unknown, enclosed or swimming: do not chase a random XZ
                    // bearing. Reassess after the normal campaign backoff.
                    c.last.set("strategy", "no_dry_forage_route");
                    c.phase = "retrying";
                    return;
                }
            }
        } else if matches!(next.s("kind"), Some("craft" | "smelt"))
            && let Some(p) = workshop_stance(s, w, c.heading)
        {
            goal = Goal::Block(p);
            strategy = "move_workshop";
        } else if matches!(next.s("kind"), Some("craft" | "smelt"))
            && allow_break && stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits"))
            && c.retries <= 3 && let Some(m) = workshop_cut(s,w)
        {
            goal = Goal::Block(m.to);
            return_step = Some(m);
            strategy = "cut_workshop";
        } else if next.s("kind") == Some("build_portal") && origin.y <= -8
            && stage.s("goal") == Some("credits") && stage.b("freshWorld") == Some(true)
            && s.on_ground && s.vel.horizontal_length() >= 0.05 && c.stationary_surveys == 0
        {
            // A pickup can finish while still coasting. Let the roof planner
            // inspect the stationary stance once before leaving the mine.
            c.last.set("strategy", "settling_portal_site");
            c.phase = "retrying";
            c.next = s.millis.saturating_add(300);
            return;
        } else if next.s("kind") == Some("build_portal")
            && c.stationary_surveys < 2 && c.speedcast.can_light(s)
            && c.portal_alcove.may_relocate(s, w, stage)
            && let Some(moves) = portal_landing(s, w, stage)
        {
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "approach_portal_alcove";
        } else if next.s("kind") == Some("build_portal")
            && let Some(moves) = portal_exit(s, w)
        {
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "leave_portal_seam";
        } else if next.s("kind") == Some("build_portal")
            && let Some(p) = portal_site(s, w, c.heading)
        {
            goal = Goal::Block(p);
            strategy = "relocate_portal";
        } else if next.s("kind") == Some("build_portal") && origin.y < 48
            && stage.b("freshWorld") == Some(true) && stage.s("goal") == Some("credits")
            && s.count("obsidian") >= 10 && c.stationary_surveys < 2
            && let Some(moves) = c.trail.route(s, w)
            && let Some(last) = moves.last() && last.to.y > origin.y
        {
            goal = Goal::Block(last.to);
            surface_walk = Some(moves);
            strategy = "leave_stone_stair";
        } else if c.retries <= 2
            && next.s("kind") == Some("gather")
            && let Some(p) = alternate_face(s, w, next, c.retries)
        {
            goal = Goal::Block(p);
            strategy = "change_mining_face";
        } else if allow_break && stage.b("freshWorld") == Some(true)
            && next.s("kind") == Some("scout") && ids.contains(&"stone")
            && self.nav_task.is_none() && self.mission.is_none()
            && matches!(s.dimension.as_str(),"minecraft:overworld" | "overworld")
            && let Some(m) = super::canopy::descent(s,w)
        {
            goal = Goal::Block(m.to);
            return_step = Some(m);
            strategy = "leave_canopy";
        } else if ((ids.contains(&"stone") && c.retries >= 2 && c.retries.is_multiple_of(2))
            || (c.stationary_surveys >= 2 && ids.iter().any(|id| id.ends_with("_ore"))))
            && let Some(p) = change_stair_origin(s, w, c.heading, &c.ore_surveys)
        {
            // A turn alone cannot fix a blocked attack ray from the same
            // ledge. Walk to a proven different stance before another cut.
            goal = Goal::Block(p);
            strategy = "change_stair_origin";
        } else if !c.heading.is_multiple_of(3)
            && ids.iter().any(|id| id.ends_with("_log") || id.ends_with("_stem"))
            && let Some(p) = nearest_tree(s, w, &ids)
        {
            goal = Goal::GetTo(p);
            strategy = "approach_trunk";
        } else if ore_escape && c.stationary_surveys < 2 && c.ore_mouth.is_none()
            && next.i("nearbyMatches").is_some_and(|n| n >= 2)
            && !c.ore_surveys.iter().any(|p| p.y < origin.y && horizontal_dist_sqr(*p,origin) <= 25)
            && let Some(end) = super::prospect::shaft_face(s, w, &ids, &c.ore_surveys)
            && let Some(moves) = vertical::down(s, w, end,
                c.stair_exit.as_ref().filter(|(dim,_)| dim == &s.dimension).map(|(_,p)| *p), &ids)
        {
            c.trail.observe(s,w,true);
            if c.stair_exit.as_ref().is_none_or(|(dim,p)| dim != &s.dimension || p.y < origin.y) {
                c.stair_exit = Some((s.dimension.clone(),origin));
            }
            c.last.set("ironFace",true);
            goal = Goal::Block(end);
            surface_walk = Some(moves);
            strategy = "shaft_down";
        } else if fresh_scout && stage.s("goal")==Some("credits") && stage.b("explore")!=Some(false)
            && ids.contains(&"iron_ore") && next.i("nearbyMatches")==Some(0)
            && self.extra.settings.max_fall>=1 && c.stationary_surveys<2
            && let Some(moves)=super::prospect::archer::route(s,w,&c.ore_surveys)
        {
            c.trail.observe(s,w,true);
            if c.stair_exit.as_ref().is_none_or(|(dim,p)| dim!=&s.dimension || p.y<origin.y) {
                c.stair_exit=Some((s.dimension.clone(),origin));
            }
            c.last.set("archerDetour",true);
            goal=Goal::Block(moves.last().unwrap().to);
            surface_walk=Some(moves);
            strategy="shelf_descent";
        } else if let Some((target, action)) = survey_with_depth(s, w, &ids, allow_break, c.heading, &c.ore_surveys, &mut blind_descent) {
            goal = target;
            strategy = action;
            if blind_descent && action == "stone_stair" && fresh_scout && c.stationary_surveys < 2
                && c.ore_mouth.is_none()
                // Refilling a shaft does not make the aquifer underneath
                // it a fresh target. Keep the angled survey for nearby
                // columns until the next probe clears the old footprint.
                && !c.ore_surveys.iter().any(|p| p.y + 3 <= origin.y
                    && horizontal_dist_sqr(*p,origin) <= 25)
                && stage.b("allowPlace").unwrap_or(stage.s("goal") == Some("credits"))
                && let Goal::Block(end) = goal
                && let Some(moves) = vertical::down(s, w, end,
                    c.stair_exit.as_ref().filter(|(dim,_)| dim == &s.dimension).map(|(_,p)| *p), &ids)
            {
                c.trail.observe(s,w,true);
                if c.stair_exit.as_ref().is_none_or(|(dim,p)| dim != &s.dimension || p.y < origin.y) {
                    c.stair_exit = Some((s.dimension.clone(),origin));
                }
                goal = Goal::Block(moves.last().unwrap().to);
                surface_walk = Some(moves);
                strategy = "shaft_down";
            }
        } else if fresh_scout && stage.s("goal") == Some("credits")
            && stage.b("explore") != Some(false) && c.shelf_attempts.len() < 4
            && (diamond_scout || ids.contains(&"obsidian")
                || ids.contains(&"iron_ore") && allow_break && c.stationary_surveys >= 2
                    && next.i("nearbyMatches") == Some(0)
                    && (!ore_escape || vertical::rejoin_shaft(s, w).is_none())
                    && w.block(origin.down().down()).is_some_and(|b| b.is_air()))
            && let Some(moves) = super::prospect::shelf::route(s,w,&c.ore_surveys,
                &c.shelf_attempts, if diamond_scout { Mineral::Diamond } else if ids.contains(&"iron_ore") { Mineral::Iron } else { Mineral::Obsidian })
                .or_else(|| {
                    // First give a fresh stair landing priority. On a stall,
                    // only revisit an old landing en route to a verified cut.
                    if (diamond_scout || ids.contains(&"iron_ore")) && ((1..=2).contains(&c.stationary_surveys)
                        || c.stationary_surveys > 1 && c.stationary_surveys.is_multiple_of(16))
                    {
                        return_path::shelf_branch(if diamond_scout { Mineral::Diamond } else { Mineral::Iron },
                            s,w,&c.ore_surveys,&c.shelf_attempts)
                    } else { None }
                })
        {
            // When a cave ceiling blocks every straight descent, keep
            // the roof intact until there is a known lower landing. If
            // the leg fails without moving, try a different first column.
            let first = moves[0].to;
            c.shelf_attempts.push(BlockPos::new(first.x,origin.y,first.z));
            c.trail.observe(s,w,true);
            if c.stair_exit.as_ref().is_none_or(|(dim,p)| dim != &s.dimension || p.y < origin.y) {
                c.stair_exit = Some((s.dimension.clone(),origin));
            }
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            c.last.set("diamondShelf", diamond_scout);
            c.last.set("archerDetour",false);
            c.last.set("ironShelf", ids.contains(&"iron_ore"));
            strategy = "shelf_descent";
        } else if allow_break && stage.b("freshWorld") == Some(true)
            && next.s("kind") == Some("scout") && ids.contains(&"iron_ore")
            && let Some(m) = gravel_bypass(s, w, &c.ore_surveys)
                .or_else(|| super::prospect::iron_shoulder(s, w, &c.ore_surveys))
        {
            // Use the pinned single-cut executor and its no-replan guard.
            let gallery = w.block(m.to.down().down()).is_some_and(|b| b.is_air());
            let gravel = w.block(m.to.down().down()).is_some_and(|b| b.id == "gravel");
            c.last.set(if gallery { "galleryBypass" } else if gravel { "gravelBypass" } else { "aquiferBypass" }, true);
            goal = Goal::Block(m.to);
            strategy = "cut_return_step";
            return_step = Some(m);
        } else if allow_break && stage.b("freshWorld") == Some(true)
            && next.s("kind") == Some("scout")
            && (ids.contains(&"iron_ore") || ids.contains(&"diamond_ore") || ids.contains(&"deepslate_diamond_ore"))
            && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && s.health >= 12. && s.food >= 12
            && let Some(moves) = return_path::branch_ascent(s, w, &c.ore_surveys)
        {
            // When a sealed aquifer blocks every forward cut, leave its roof
            // intact. The normal prospect survey will reject the spent bottom
            // on the next leg and check for a fresh side branch instead.
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "change_stair_origin";
        } else if ore_escape
            && let Some(mouth) = (match &c.stair_exit {
                // A stair may turn before a vertical leg. Its original
                // surface entry is not necessarily above the current hole.
                // Return only to a proven intermediate side landing below
                // that entry, never pillar toward an offset destination.
                Some((dim,p)) if dim == &s.dimension && (p.x!=origin.x || p.z!=origin.z) =>
                    vertical::open_mouth(s,w).filter(|q| q.y < p.y && within_mine(*q,*p)),
                Some((dim, p)) => (dim == &s.dimension).then_some(*p),
                None => vertical::open_mouth(s, w),
            })
            && mouth.y > origin.y
            && let Some(moves) = vertical::ore_return(s, w, mouth)
        {
            c.ore_mouth = Some(mouth);
            goal = Goal::Block(moves.last().unwrap().to);
            surface_walk = Some(moves);
            strategy = "shaft_up";
        }
        // A single sideways tread can separate the stalled survey from
        // its shaft. An ordinary stair branch needs two rising steps.
        if strategy == "change_bearing" && ore_escape && s.integrated
            && let Some((step, mouth)) = vertical::rejoin_shaft(s, w)
            && c.stair_exit.as_ref().is_none_or(|(dim,p)|
                dim == &s.dimension && mouth.y <= p.y && within_mine(mouth,*p))
        {
            c.ore_mouth = Some(mouth);
            goal = Goal::Block(step.to);
            surface_walk = Some(vec![step]);
            strategy = "rejoin_ore_shaft";
        }
        // Repeated short river crossings never leave the long-range
        // overlap detector's radius. Only use actual grounded lava scans,
        // after direct and remembered bank approaches have had priority.
        if seek_lake && ids.as_slice() == ["lava"] && c.lava_start.is_some()
            && lava_survey::Survey::automatic(stage) && s.count("water_bucket") > 0
            && s.count("bucket") > 0 && crate::speedcast::igniter(s).is_some()
            && let Some(empty) = c.speedcast.empty_lake_sample(s)
        {
            c.lava_survey.sample(s.tick, origin, empty);
            if empty && strategy == "surface_forage" && origin.y >= 48 && !buried(w,origin)
                && !c.stair_exit.as_ref().is_some_and(|(dim,p)| dim == &s.dimension && p.y > origin.y)
                && s.health >= 14. && s.food >= 12 && s.hurt_time == 0 && s.damage_taken == 0.
                && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.)
                && let Goal::Block(p) = &goal
                && c.lava_survey.boxed(origin,*p)
            {
                if let Some(moves) = c.lava_survey.outlet(s,w) {
                    goal = Goal::Block(moves.last().unwrap().to);
                    surface_walk = Some(moves);
                    c.last.set("lakeDetour",true);
                } else if c.survey_crossing(s, w, stage, true) {
                    return;
                } else {
                    // Fall back to conventional progression without charging
                    // another loop or renewing the default surface allowance.
                    c.lava_survey.exhausted = true;
                    c.last.set("strategy","lava_survey_overlap");
                    c.phase = "replanning";
                    return;
                }
            }
        }
        if seek_lake && ids.as_slice() == ["lava"] && c.lava_start.is_some()
            && strategy == "surface_forage" && surface_walk.is_none() && return_step.is_none()
            && lava_survey::Survey::automatic(stage) && !c.lake_recovery.charged
            && s.count("water_bucket") > 0 && s.count("bucket") > 0
            && crate::speedcast::igniter(s).is_some()
            && !c.stair_exit.as_ref().is_some_and(|(dim,p)| dim == &s.dimension && p.y > origin.y)
            && let Goal::Block(p) = &goal
            && let Some(moves) = c.lava_survey.outbound(s,w,*p,stage.i("stride").unwrap_or(24).clamp(4,24) as usize)
            && let Some(last) = moves.last()
        {
            goal = Goal::Block(last.to);
            surface_walk = Some(moves);
            c.last.set("lakeOutbound",true);
        }
        // Tree scouting resolves and pins its walk before the navigator
        // starts. Apply the same jump policy to that search and execution.
        let mut sprint = self.extra.settings.allow_sprint && stage.b("allowSprint") != Some(false);
        let can_jump = surface_walk.is_none() && sprint && self.extra.settings.allow_parkour
            && self.extra.settings.max_fall >= 1 && stage.b("allowParkour") != Some(false)
            && stage.b("freshWorld") == Some(true) && stage.s("goal") == Some("credits")
            && return_step.is_none() && c.stationary_surveys == 0
            && matches!(strategy, "surface_forage" | "survey_bank" | "tree_waypoint" | "approach_field")
            && crate::path::surface::ready(s);
        // A surface target's column can intersect a deep mine. Resolve a
        // real stance and pin the checked walk, including intermediate Y.
        if matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            && matches!(strategy, "approach_trunk" | "tree_waypoint" | "change_bearing" | "approach_resource")
        {
            c.remember_surface(origin, s.tick);
            let wood_only = fresh_scout && stage.b("explore") != Some(false)
                && !ids.is_empty()
                && ids.iter().all(|id| id.ends_with("_log") || id.ends_with("_stem"));
            // An empty-handed scout can spend its entire hunger bar
            // sprinting between blank surveys before finding a single tree.
            // Keep direct approaches and the initial search fast, then
            // conserve the sprint reserve for emergencies and actual prey.
            let conserve = wood_only && strategy == "change_bearing"
                && stage.s("goal") == Some("credits") && s.integrated
                && next.i("nearbyMatches") == Some(0)
                && s.inventory.iter().flatten().all(|i| i.count == 0
                    || matches!(i.short(), "rabbit_hide" | "rabbit_foot" | "leather" | "feather"))
                && (s.food < 20 || c.surface_surveys.iter().any(|&(p,_)| p != origin));
            sprint &= !conserve;
            let downhill = wood_only && strategy == "change_bearing"
                && highland_timber(w, origin, &c.surface_surveys);
            let empty_timber = wood_only && strategy == "change_bearing"
                && stage.s("goal")==Some("credits") && s.integrated && s.on_ground
                && next.i("nearbyMatches")==Some(0) && origin.y>=48 && !buried(w,origin);
            let pocket = empty_timber && c.timber_history.clustered(s,origin);
            let incoming = if empty_timber && !pocket { c.timber_history.short_arrival(origin) } else { None };
            let outlet = pocket || incoming.is_some();
            if wood_only && strategy == "change_bearing" && !downhill && !pocket
                && stage.s("goal") == Some("credits") && s.integrated && s.on_ground
                && next.i("nearbyMatches") == Some(0) && origin.y >= 48 && !buried(w, origin)
            {
                survey_angle = Some(c.forage.timber_bearing(s, survey_angle.unwrap_or(angle), span));
            }
            let recent = if pocket { &c.timber_history.empty } else { &c.surface_surveys };
            if wood_only && strategy == "change_bearing" && c.stationary_surveys >= 1
                && let Some(moves) = (if outlet { c.timber_history.outlet(s, w, span, incoming) }
                    else { forage_exit::ridge_route(s, w, span, recent) })
                && let Some(last) = moves.last()
            {
                // Retry a verified short exit before repeating the same long
                // searches or attempting to dig out of a surface depression.
                goal = Goal::Block(last.to);
                c.remember_surface(last.to, s.tick);
                surface_walk = Some(moves);
                strategy = "leave_timber_pocket";
            } else if let Some((mut moves, preferred)) = tree_walk.map(|moves| {
                // A shortcut is optional. A flat walk needs no second
                // search and a denied or timed-out jump keeps its dry path.
                let depth = if can_jump { self.extra.settings.max_fall.min(2) } else { 0 };
                (tree_leg(s, w, &goal, moves, depth), true)
            }).or_else(|| survey_walk(s, w, &goal, survey_angle.unwrap_or(angle), span, recent,
                if can_jump { self.extra.settings.max_fall.min(2) } else { 0 }, downhill || pocket && origin.y >= 72,
                empty_timber && forage_exit::preserve_open(s, w, origin)))
            {
                if conserve || !sprint || s.food <= 6 {
                    for step in &mut moves { step.sprint = false; }
                }
                let end = moves.last().unwrap().to;
                goal = Goal::Block(end);
                surface_walk = Some(moves);
                if !preferred {
                    // An interrupted destination is still unexplored. Mark it
                    // only on arrival (above) or when this approach stalls.
                    c.survey_pending = Some(end);
                    strategy = "change_bearing";
                }
            } else if wood_only && strategy == "approach_trunk" && c.stationary_surveys >= 1
                && let Some(moves) = forage_exit::ridge_route(s, w, span, recent)
                && let Some(last) = moves.last()
            {
                // A nearby trunk can be visible but unreachable from
                // this side. Do not sink every fresh slice into that ray.
                goal = Goal::Block(last.to);
                c.remember_surface(last.to, s.tick);
                surface_walk = Some(moves);
                strategy = "leave_timber_pocket";
                sprint = false;
            } else if outlet && c.stationary_surveys == 0 && let Some(moves) = c.timber_history.outlet(s,w,span,incoming)
                && let Some(last) = moves.last()
            {
                // The ordinary long walk failed. Try a reversible outlet
                // before climbing another step back into the same survey.
                goal = Goal::Block(last.to);
                c.remember_surface(last.to,s.tick);
                surface_walk = Some(moves);
                strategy = "leave_timber_pocket";
                sprint = false;
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && next.s("kind") == Some("scout") && ids.contains(&"stone")
                && self.nav_task.is_none() && self.mission.is_none()
                && let Some(m) = super::canopy::shore_step(s, w)
            {
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "leave_canopy";
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && c.trunk_attempt != Some(origin) && stage.b("explore") != Some(false)
                && self.nav_task.is_none() && self.mission.is_none() && !self.workshop.busy()
                && w.block(origin.down()).is_some_and(|b| b.id.ends_with("_log"))
                && ((fresh_scout && c.stationary_surveys >= 2 && c.stone_loop == Some((origin, 1)))
                    || (next.s("kind") == Some("craft") && stage.s("goal") == Some("credits")
                        && stage.b("allowPlace") != Some(false) && s.integrated
                        && c.last.s("phase") == Some("job_failed")
                        && c.last.s("job").and_then(|id| self.jobs.get(id)).is_some_and(|job|
                            job.tool == "crafting.craft" && job.state == JobState::Failed
                            && job.result.s("failure") == Some("no_station_placement")
                            && job.result.b("cleanupComplete") == Some(true))
                        && crate::workshop::station_site(s, w, &[]).is_none()))
                && let Some(m) = vertical::trunk(s, w)
            {
                // Dry walks and station relocation failed. Do not wait for
                // leaf decay to open a table site. Share one verified cut per
                // stance with the first stone survey, even if the cut stalls.
                c.trunk_attempt = Some(origin);
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "leave_canopy";
            } else if allow_break && stage.b("freshWorld") == Some(true)
                && ids.iter().any(|id| id.ends_with("_log"))
                && s.on_ground && !s.in_lava && !s.in_water && !s.on_fire
                && let Some(m) = upwards_step(s, w, c.heading, None)
                    .or_else(|| lateral_escape(s, w))
            {
                // An open shaft can see the sky but still have two-high
                // dirt walls. Recheck after one authorized escape move.
                goal = Goal::Block(m.to);
                return_step = Some(m);
                strategy = "cut_return_step";
            } else if safe_iron_scout && c.stationary_surveys >= 2
                && c.survey_crossing(s, w, stage, false)
            {
                return;
            } else {
                c.search_origin = Some(origin);
                c.last.set("failedSurvey", strategy);
                c.last.set("stationarySurveys", c.stationary_surveys);
                c.last.set("strategy", "no_dry_survey_route");
                c.phase = "retrying";
                return;
            }
        }
        c.last.set("surfaceWalk", surface_walk.is_some());
        if strategy == "survey_bank" && fresh_scout && ids.contains(&"lava") && !seek_lake
            && s.count("water_bucket") > 0 && !buried(w, origin)
        {
            c.deep_lake.survey(s, w, stage);
        }
        // Digging back to daylight isn't a failed survey of a lake.
        if seek_lake && !c.charge_lake_leg(s, stage, ids.as_slice() == ["lava"], strategy, &goal) {
            c.last.set("strategy", "lava_survey_overlap");
            c.phase = "replanning";
            return;
        }
        if strategy == "change_bearing" {
            c.search_origin = Some(origin);
        }
        c.last.set("strategy", strategy);
        match goal {
            Goal::Block(p) | Goal::GetTo(p) => c.last.set("destination", p.arr()),
            Goal::Xz { x, z } => c.last.set("destination", vec![x, z]),
            Goal::YLevel(y) => c.last.set("targetY", y),
            _ => {}
        }
        let precision = surface_walk.is_some() || ((food_search || bank_search
            || ids.iter().any(|v| v.ends_with("_log"))
            || ids.contains(&"water")
            || ids.contains(&"lava"))
            && return_step.is_none())
            || (matches!(next.s("kind"), Some("smelt" | "craft")) && strategy != "leave_canopy")
            || matches!(
                strategy,
                "approach_gravel" | "approach_bank" | "recover_footing" | "reach_return_step" | "relocate_portal"
                    | "change_mining_face"
                    | "approach_resource"
                    | "find_fountain"
                    | "leave_stone_stair"
                    | "change_stair_origin"
            );
        let stair = strategy == "stone_stair";
        let mut protected = Vec::new();
        let mut stair_moves = Vec::new();
        if stair && let Goal::Block(end) = goal {
            c.trail.observe(s,w,true);
            if c.stair_exit
                .as_ref()
                .is_none_or(|(dim, p)| dim != &s.dimension || p.y < origin.y)
            {
                c.stair_exit = Some((s.dimension.clone(), origin));
            }
            // Protect every tread, including the origin and the final seam.
            // Pin the exact adjacent cuts. A cheaper unrestricted route
            // can otherwise walk over this column and mine downwards.
            let dx = (end.x - origin.x).signum();
            let dz = (end.z - origin.z).signum();
            for i in 0..=origin.y - end.y {
                let support = origin.offset(i * dx, -i - 1, i * dz);
                protected.push(crate::path::moves::Region::new(support, support));
                if i > 0 {
                    let to = support.up();
                    stair_moves.push(crate::path::Move {
                        from: to.offset(-dx, 1, -dz),
                        to,
                        kind: crate::path::MoveKind::Descend,
                        cost: crate::path::cost::WALK_ONE_BLOCK + crate::path::cost::fall_ticks(1.0),
                        breaks: [to.up().up(), to.up(), to]
                            .into_iter()
                            .filter(|q| w.block(*q).is_some_and(|b| !b.passable()))
                            .collect(),
                        place: None,
                        sprint: false,
                    });
                }
            }
        }
        // Urgent hunger can override the mission's original resource hint.
        // Resurvey the goal of this leg while preserving the mission result.
        c.scout_hint = next.clone();
        c.resurvey = s.millis + 800;
        if matches!(strategy, "cut_return_step" | "leave_canopy") && let Some(m) = &return_step {
            // Two hand-mined stone cells can take 15 seconds. Budget
            // this one pinned move once, without renewing stalled swings.
            // The executor still checks every block and tracks progress.
            let mut ticks = 0.;
            let mut hand = false;
            for &p in &m.breaks {
                if let Some(block) = w.block(p) {
                    ticks += inventory::best_break_ticks(s, &block).unwrap_or(0.);
                    hand |= inventory::best_tool_for(s, &block).is_none();
                }
            }
            if ticks > 160. {
                c.resurvey = s.millis + (ticks.min(1080.) as u64 + 80) * 50;
            }
            if hand && s.held().is_some_and(|i| i.max_damage > 0) && self.pending_select.is_none() {
                self.pending_select = (0u8..9).find(|&slot| s.item(slot as usize).is_none_or(|i| i.max_damage == 0));
            }
            for p in [m.from.down(), m.to.down(), m.from.up().up()] {
                if !m.breaks.contains(&p) {
                    protected.push(crate::path::moves::Region::new(p,p));
                }
            }
        }
        let shortcut = can_jump && matches!(strategy,
            "surface_forage" | "survey_bank" | "tree_waypoint" | "approach_field");
        self.nav.start(
            goal,
            NavSettings {
                allow_break: allow_break && !gravel_lift && (!precision || stair || dune_return
                    || strategy=="rejoin_gravel_gallery" && surface_walk.as_ref().is_some_and(|v|v.iter().any(|m|!m.breaks.is_empty())) || matches!(strategy, "leave_ridge_shelf" | "leave_wet_bank" | "leave_aquifer_lip" | "cut_workshop" | "deep_lake_probe" | "shaft_up" | "shaft_down" | "shelf_descent")),
                allow_place: dune_return || strategy == "shaft_up" || stage.b("allowPlace").unwrap_or(false)
                    && return_step.is_none() && !precision && !stair && !food_search,
                allow_sprint: sprint && !gravel_lift && !matches!(strategy,"shelf_descent" | "leave_ridge_shelf" | "leave_aquifer_lip") && (shortcut || !matches!(strategy, "leave_stone_stair" | "rejoin_gravel_gallery" | "revisit_iron" | "deep_lake_probe" | "rejoin_lake_probe" | "leave_bank_pocket")
                    && return_step.is_none() && !barren && !stair && !food_search && !bank_search && strategy != "recover_footing"),
                no_break: protected,
                allow_water: false,
                allow_parkour: shortcut,
                surface_parkour: shortcut,
                max_fall: if strategy=="leave_ridge" { self.extra.settings.max_fall.min(2) } else if strategy == "leave_canopy" && return_step.as_ref().is_some_and(|m|
                    m.kind == crate::path::MoveKind::Fall) { 3 } else if shortcut { self.extra.settings.max_fall.min(2) } else { 1 },
                avoid_hostiles: true,
                max_nodes: 8000,
                max_fruitless_replans: 3,
                ..Default::default()
            },
        );
        if allow_break && stage.s("goal") == Some("credits") && stage.b("freshWorld") == Some(true)
            && (diamond_scout
                && matches!(strategy, "stone_stair" | "shaft_down" | "prospect_level" | "shelf_descent")
                // Preserve the last iron pick on the return for handles.
                // Replacing it would require another iron and fuel trip.
                || matches!(strategy, "shaft_up" | "cut_return_step" | "leave_aquifer_lip")
                    && ids.iter().any(|id|id.ends_with("_log") || id.ends_with("_stem"))
                    && s.count("iron_ingot")<3 && s.count("iron_pickaxe")==1
                    && s.count("stone_pickaxe")>0 && s.count("diamond_pickaxe")==0)
        {
            self.nav.mark_diamond_survey();
        }
        if strategy == "deep_lake_probe" && allow_break && stage.s("goal") == Some("credits")
            && stage.b("freshWorld") == Some(true)
        {
            self.nav.mark_lake_stair(s);
        }
        if let Some(moves) = surface_walk {
            self.nav.moves = moves;
            self.nav.segment_complete = true;
        } else if let Some(m) = return_step {
            self.nav.moves = vec![m];
            self.nav.segment_complete = true;
            if strategy=="cut_return_step" && stage.s("goal")==Some("credits")
                && stage.b("freshWorld")==Some(true) && allow_break && s.integrated
            {
                self.nav.mark_return_cut();
            }
        } else if stair {
            self.nav.moves = stair_moves;
            self.nav.segment_complete = true;
        } else if matches!(strategy, "surface_forage" | "survey_bank" | "approach_bank"
            | "approach_gravel" | "tree_waypoint" | "approach_field" | "approach_trunk"
            | "change_bearing" | "approach_resource")
            && let Some(p) = c.detour.prepare(s, w, &mut self.nav)
        {
            // Preserve the requested goal. The alternate prefix is temporary.
            c.last.set("detour", p.arr());
        }
        self.nav_task = Some(NavTask::Goto);
        c.phase = "exploring";
    }
}

// An active aperture may have lava beneath it, so ordinary navigation
// correctly refuses it as a standing goal. Recheck every step off the rim.
fn entry_step(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Controls> {
    if !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !s.in_world || s.dead || s.screen_open || s.menu.is_some() || s.in_water || s.in_lava
        || !s.on_ground || s.vehicle.is_some() || !w.block(p).is_some_and(|b| b.id == "end_portal")
    { return None; }
    let feet = s.feet();
    let overhang = crate::endgame::portal_overhang(s, w, p);
    let rim = if w.block(feet).is_some_and(|b| b.id == "end_portal_frame")
        && s.pos.y - feet.y as f64 >= 0.8 { feet.up() } else { feet };
    if !overhang && ((rim.x - p.x).abs() + (rim.z - p.z).abs() != 1 || !(0..=1).contains(&(rim.y - p.y))
        || !w.block(rim.down()).is_some_and(|b| b.id == "end_portal_frame"
            || (b.standable() && !b.dangerous && !b.falls && b.fluid == crate::blocks::Fluid::None))
        || !(p.y + 1..=rim.y + 1).all(|y| w.block(BlockPos::new(p.x, y, p.z))
            .is_some_and(|b| b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None)))
    { return None; }
    let yaw = crate::geom::yaw_of(p.center().sub(s.pos));
    Some(Controls { active: true, yaw: Some(yaw),
        forward: if crate::geom::wrap_degrees(yaw - s.yaw).abs() < 25. { 1. } else { 0. },
        ..Default::default() })
}

fn footing(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.standable() && !b.falls && b.fluid == crate::blocks::Fluid::None)
        && [p, p.up()].into_iter().all(|q| {
            w.block(q)
                .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None)
        })
}

fn observed_block(next: &Json) -> Option<BlockPos> {
    let [x, y, z] = next.get("observedAt")?.as_array()?.as_slice() else {
        return None;
    };
    Some(BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32))
}

fn alternate_face(s: &Snapshot, w: &dyn BlockView, next: &Json, attempt: u32) -> Option<BlockPos> {
    let p = observed_block(next)?;
    if !w.block(p).is_some_and(|b| b.breakable() && !b.is_air() && !b.dangerous) {
        return None;
    }
    let mut candidates = Vec::new();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for dy in [0, 1, -1] {
            let q = p.offset(dx, dy, dz);
            if q != s.feet()
                && footing(w, q)
                && crate::clear_area::visible_target(w, q.bottom_center().add(Vec3::new(0., 1.62, 0.)), p)
            {
                candidates.push(q);
            }
        }
    }
    candidates.sort_by_key(|q| q.dist_sqr(s.feet()));
    candidates.get(attempt.saturating_sub(1) as usize).copied()
}

// A vertical pocket has no exposed placement face. Open a single
// two-high adjoining cell, then let the workshop rescan before placing.
fn workshop_cut(s: &Snapshot, w: &dyn BlockView) -> Option<crate::path::Move> {
    let p = s.feet();
    if !s.on_ground || s.health < 10. || s.in_water || s.in_lava || s.on_fire
        || !w.block(p.down()).is_some_and(|b| b.standable() && b.full() && !b.dangerous)
        || s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(s.pos) < 64.)
        || crate::workshop::station_site(s,w,&[]).is_some()
    { return None; }
    let cost = |b: &crate::blocks::BlockInfo| {
        (soil_or_rock(&b.id) && !b.falls && !b.avoid_break)
            .then(|| inventory::best_break_ticks(s,b)).flatten()
    };
    let mut ctx = crate::path::PathContext::new(w,&cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    let mut moves = Vec::new();
    ctx.neighbours(p,&mut moves);
    moves.into_iter().filter(|m| {
        m.kind == crate::path::MoveKind::Traverse && m.to.dist_sqr(p) == 1
            && m.place.is_none() && !m.breaks.is_empty()
            && m.breaks.iter().all(|&q| q == m.to || q == m.to.up())
            && w.block(m.to.down()).is_some_and(|b| b.standable() && b.full() && !b.falls && !b.dangerous)
            && w.block(m.to.up().up()).is_some_and(|b| !b.falls && b.fluid == crate::blocks::Fluid::None)
    }).min_by(|a,b| a.cost.total_cmp(&b.cost))
}

// Reuse a reachable landing in the mine before heading off in search of
// open ground. The workshop revalidates the site after navigation.
fn workshop_stance(s: &Snapshot, w: &dyn BlockView, heading: u32) -> Option<BlockPos> {
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire {
        return None;
    }
    let mut future = s.clone();
    for radius in [2, 3, 1, 4] {
        for j in 0..8 {
            let angle = (heading as usize + j) as f64 * std::f64::consts::FRAC_PI_4;
            for dy in [0, 1, -1, 2, -2] {
                let q = s.feet().offset((angle.cos() * radius as f64).round() as i32, dy,
                    (angle.sin() * radius as f64).round() as i32);
                if !footing(w, q) || s.entities.iter().any(|e|
                    e.alive && e.hostile && e.pos.distance_sqr(q.center()) < 64.)
                {
                    continue;
                }
                future.pos = q.bottom_center();
                if crate::workshop::station_site(&future, w, &[]).is_some() && dry_route(w, s.feet(), q) {
                    return Some(q);
                }
            }
        }
    }
    None
}

// A flint seam can have a two-high exit across several stacked gravel
// columns. The surface survey rejects gravel, and targeting the hillside
// above the seam misses this exit. Walk a short, verified prefix out first.
// Never relax the foundation rules for the portal or the final stance.
fn portal_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<crate::path::Move>> {
    let start = s.feet();
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.vehicle.is_some()
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !(buried(w, start) || w.block(start.down()).is_some_and(|b| b.falls))
        || !ascent_departure(w, start)
    {
        return None;
    }
    let mut ctx = crate::path::PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    ctx.max_fall_water = 0;
    let mut seen = std::collections::BTreeSet::from([start]);
    let mut queue = VecDeque::from([(start, Vec::new())]);
    let mut neighbours = Vec::new();
    while let Some((p, path)) = queue.pop_front() {
        if seen.len() >= 128 { break; }
        ctx.neighbours(p, &mut neighbours);
        for m in &neighbours {
            let q = m.to;
            if q.y < start.y - 1 || q.y > start.y + 4
                || (q.x - p.x).abs() + (q.z - p.z).abs() != 1
                || !m.breaks.is_empty() || m.place.is_some() || !seen.insert(q)
                || !ascent_departure(w, q)
                || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(q.center()) < 36.)
            { continue; }
            let mut leg = path.clone();
            leg.push(m.clone());
            if footing(w, q) && !buried(w, q)
                && (2..=4).all(|dy| w.block(q.offset(0, dy, 0))
                    .is_some_and(|b| b.passable() && b.fluid == crate::blocks::Fluid::None))
            {
                return Some(leg);
            }
            if leg.len() < 10 { queue.push_back((q, leg)); }
        }
    }
    None
}

// Mining the last obsidian can leave us one block below a dry shelf.
// A low roof disqualifies both portal_exit and the open-site survey. Probe
// only nearby, reversible steps, then preflight the actual roof and build
// from the proposed stance. No roof work is authorized by this preview.
fn portal_landing(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Vec<crate::path::Move>> {
    use crate::path::MoveKind::{Ascend, Descend, Traverse};
    let start = s.feet();
    if !return_path::safe(s, w, start) { return None; }
    let mut preview = s.clone();
    let mut seen = std::collections::BTreeSet::from([start]);
    let mut queue = VecDeque::from([(start, Vec::new())]);
    while let Some((from, path)) = queue.pop_front() {
        if path.len() >= 5 { continue; }
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for (dy, kind, back) in [(1, Ascend, Descend), (0, Traverse, Traverse)] {
                let to = from.offset(dx, dy, dz);
                if to.y > start.y + 1 || seen.contains(&to) { continue; }
                let Some(m) = return_path::dry_step(s, w, from, to, kind) else { continue; };
                if return_path::dry_step(s, w, to, from, back).is_none() { continue; }
                let mut leg = path.clone();
                leg.push(m);
                preview.pos = to.bottom_center();
                if crate::portal::Alcove::default().start(&preview, w, stage) {
                    return Some(leg);
                }
                seen.insert(to);
                if seen.len() >= 24 { return None; }
                queue.push_back((to, leg));
            }
        }
    }
    None
}

fn portal_site(s: &Snapshot, w: &dyn BlockView, heading: u32) -> Option<BlockPos> {
    // Match the builder's foundation and headroom without starting a build.
    // Only inspect dry clearings, never mine or place during relocation.
    let axes = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let mut searches = 0;
    for distance in [5, 8, 11] {
        for lateral in [0, 3, -3, 6, -6] {
            for j in 0..4 {
                let (x, z) = axes[(heading as usize + j) % 4];
                for dy in [0, 1, -1] {
                    let p = s.feet().offset(x * distance - z * lateral, dy, z * distance + x * lateral);
                    if !footing(w, p) { continue; }
                    // Check the exact asymmetric stair and lintel clearance:
                    // the approach side needs two blocks, the top stair six.
                    let open = (-1..=2).all(|side| {
                        (1..=3).all(|ahead| {
                            let q = p.offset(x * ahead - z * side, 0, z * ahead + x * side);
                            let height = match ahead {
                                1 => 2,
                                2 => 5,
                                _ => [4,5,6,3][(side+1) as usize],
                            };
                            w.block(q.down()).is_some_and(|b| b.full() && b.standable() && !b.falls
                                && b.fluid == crate::blocks::Fluid::None)
                                && (0..height).all(|h| w.block(q.offset(0, h, 0)).is_some_and(|b| b.is_air()))
                        })
                    });
                    if open {
                        searches += 1;
                        if dry_route(w, s.feet(), p) { return Some(p); }
                        if searches >= 5 { return None; }
                    }
                }
            }
        }
    }
    None
}

fn within_mine(feet: BlockPos, mouth: BlockPos) -> bool {
    feet.dist_sqr(mouth) <= 64 * 64
        || feet.y < 48 && feet.y < mouth.y && horizontal_dist_sqr(feet, mouth) <= 64 * 64
}

fn dry_route(w: &dyn BlockView, start: BlockPos, end: BlockPos) -> bool {
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    crate::path::plan(&ctx, start, &Goal::Block(end), 320).complete
}

// Gathering flint can leave us on a stack of gravel at the bottom of
// an intact stair. Confirm a dry, load-bearing base before walking off.
// Use only for edit-free departure or transit, never as permission to
// excavate or to use a falling block as a construction site.
fn ascent_departure(w: &dyn BlockView, p: BlockPos) -> bool {
    if footing(w, p) {
        return true;
    }
    if ![p, p.up()].into_iter().all(|q| {
        w.block(q)
            .is_some_and(|b| b.passable() && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
    }) {
        return false;
    }
    let mut floor = p.down();
    for depth in 0..=8 {
        let Some(b) = w.block(floor) else {
            return false;
        };
        if !b.full() || !b.standable() || b.fluid != crate::blocks::Fluid::None {
            return false;
        }
        if !b.falls {
            return depth > 0;
        }
        if !matches!(b.id.as_str(), "gravel" | "sand" | "red_sand") {
            return false;
        }
        floor = floor.down();
    }
    false
}

// A single missing tread invalidates the full route. Walk up any
// connected stretch of the old mine before carving another staircase.
fn open_ascent(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>, allow_break: bool) -> Option<BlockPos> {
    let start = s.feet();
    if !s.on_ground || !ascent_departure(w, start) { return None; }
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut seen = std::collections::BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut moves = Vec::new();
    let mut best = None;
    let mut landings = Vec::new();
    while let Some(p) = queue.pop_front() {
        if seen.len() >= 160 { break; }
        if allow_break && w.block(p.up().up()).is_some_and(|b| soil_or_rock(&b.id)) {
            landings.push(p);
        }
        moves.clear();
        ctx.neighbours(p, &mut moves);
        for m in &moves {
            let q = m.to;
            if q.y < start.y - 1 || q.dist_sqr(start) > 24*24 || !seen.insert(q)
                || !footing(w, q) || m.place.is_some() || !m.breaks.is_empty()
                || s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(q.center()) < 36.)
            { continue; }
            queue.push_back(q);
            if q.y >= start.y + 2 {
                let rank = (q.y, -q.dist_sqr(exit.unwrap_or(start)));
                if best.is_none_or(|(old, _)| rank > old) { best = Some((rank, q)); }
            }
        }
    }
    if let Some((_, q)) = best.filter(|&(_, q)| dry_route(w, start, q)) {
        return Some(q);
    }
    // A two-high prospecting tunnel can meet an intact stair with one
    // block of missing jump clearance. Approach its foot over the dry
    // corridor first. Never grant permission to dig on this walking leg.
    // At the foot the normal single-step policy rechecks the actual roof.
    if landings.is_empty() { return None; }
    let mut preview = s.clone();
    for p in landings {
        if ![(1,0), (-1,0), (0,1), (0,-1)].into_iter()
            .any(|(dx,dz)| footing(w, p.offset(dx,1,dz)))
        {
            continue;
        }
        preview.pos = p.bottom_center();
        let Some(step) = upwards_step(&preview, w, 0, exit) else { continue };
        if step.breaks.as_slice() != [p.up().up()] || !footing(w, step.to) { continue; }
        // Require an actual second open riser. An isolated wall notch
        // must not lure us back down the corridor after every fresh cut.
        moves.clear();
        ctx.neighbours(step.to, &mut moves);
        if moves.iter().any(|m| m.kind == crate::path::MoveKind::Ascend
            && m.place.is_none() && m.breaks.is_empty() && footing(w, m.to)
            && !s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(m.to.center()) < 36.))
        {
            if p == start { return None; }
            if dry_route(w, start, p) { return Some(p); }
        }
    }
    None
}

fn soil_or_rock(id: &str) -> bool {
    matches!(
        id,
        "grass_block"
            | "dirt"
            | "coarse_dirt"
            | "rooted_dirt"
            | "podzol"
            | "mycelium"
            | "stone"
            | "deepslate"
            | "granite"
            | "diorite"
            | "andesite"
            | "tuff"
            | "clay"
            | "mud"
            | "muddy_mangrove_roots"
    )
}

fn buried(w: &dyn BlockView, p: BlockPos) -> bool {
    (2..=7).any(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| soil_or_rock(&b.id)))
}

// Pin exactly one rising move. The next decision is based on the real
// excavated space. Never cut support, mine through a build, release fluid,
// or open an unstable roof in order to recover from a food search.
fn upwards_step(s: &Snapshot, w: &dyn BlockView, heading: u32, exit: Option<BlockPos>) -> Option<crate::path::Move> {
    ranked_upwards_step(s, w, heading, exit, false, false)
}

fn ranked_upwards_step(s: &Snapshot, w: &dyn BlockView, heading: u32, exit: Option<BlockPos>,
                       prefer_shaft: bool, timber: bool) -> Option<crate::path::Move> {
    let origin = s.feet();
    if !s.on_ground || s.health < 6. || !footing(w, origin) {
        return None;
    }
    let cost = |b: &crate::blocks::BlockInfo| {
        // A vein over a freshly mined pocket can block every rising move.
        // Restrict ore cuts to blocks the equipped mining policy can harvest.
        let vein = matches!(b.id.as_str(), "coal_ore" | "deepslate_coal_ore"
            | "iron_ore" | "deepslate_iron_ore" | "copper_ore" | "deepslate_copper_ore")
            && inventory::best_tool_for(s, b).and_then(|slot| s.item(slot)).is_some_and(|i| {
                matches!(i.short(), "stone_pickaxe" | "copper_pickaxe" | "iron_pickaxe"
                    | "diamond_pickaxe" | "netherite_pickaxe") ||
                (b.id.ends_with("coal_ore") && i.short() == "wooden_pickaxe")
            });
        ((soil_or_rock(&b.id) || vein) && !b.avoid_break && !b.falls)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut moves = Vec::new();
    ctx.neighbours(origin, &mut moves);
    let len = moves.len().max(1);
    moves.rotate_left(heading as usize % len);
    moves.retain(|m| {
        m.kind == crate::path::MoveKind::Ascend
            && !return_path::exposed(s, w, m.to)
            && m.place.is_none()
            && w.block(m.to.down())
                .is_some_and(|b| (b.full() || b.id == "mud") && b.standable() && !b.falls && b.fluid == crate::blocks::Fluid::None)
            && !s
                .entities
                .iter()
                .any(|e| e.alive && e.hostile && e.pos.distance_sqr(m.to.center()) < 36.)
            && [m.from.up().up(), m.to.up(), m.to].iter().all(|&q| {
                w.block(q)
                    .is_some_and(|b| !b.falls && !b.dangerous && b.fluid == crate::blocks::Fluid::None)
            })
    });
    let rank = |m: &crate::path::Move| (m.breaks.len(), exit.map_or(0, |p| p.dist_sqr(m.to)));
    if timber && exit.is_none() && moves.len() > 1 && timber_exit::stranded(s)
        && let Some(n) = moves.iter().map(|m|m.breaks.len()).min().filter(|&n| n>0)
        && let Some((i,_)) = moves.iter().enumerate().filter(|(_,m)|m.breaks.len()==n)
            .filter_map(|(i,m)| timber_exit::cost(s,w,m.to).map(|cost|(i,cost)))
            .min_by_key(|&(_,cost)|cost)
    {
        return Some(moves.remove(i));
    }
    if prefer_shaft && moves.len() > 1 && let Some(mouth) = exit {
        moves.sort_by_key(rank);
        if let Some(index) = vertical::shaft_landing(s, w, &moves, mouth) {
            return Some(moves.remove(index));
        }
        return moves.into_iter().next();
    }
    moves.into_iter().min_by_key(rank)
}

// Under a dungeon floor or aquifer the next rising cut may be unsafe.
// Prove a short level corridor to a dry rising cut. Commit only its
// first move, then repeat the survey from new client observations.
fn lateral_escape(s: &Snapshot, w: &dyn BlockView) -> Option<crate::path::Move> {
    let start = s.feet();
    if !s.on_ground || s.health < 10. || s.on_fire || s.in_lava || s.in_water
        || !footing(w,start)
    { return None; }
    // A wood scout can be out of handles and down to the durability
    // reserve on every pick. Permit only a single sideways step by hand,
    // with a proven rising cut immediately beyond it. Never hand-mine ore.
    let span = if s.inventory.iter().take(36).flatten().any(|it|
        it.count > 0 && it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|n| n > 16))
    { 6 } else { 1 };
    let cost = |b: &crate::blocks::BlockInfo| {
        (soil_or_rock(&b.id) && !b.falls && !b.avoid_break)
            .then(|| inventory::best_break_ticks(s,b)).flatten()
    };
    let mut ctx = crate::path::PathContext::new(w,&cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    let mut moves = Vec::new();
    ctx.neighbours(start,&mut moves);
    let usable = |p| ctx.clear_cost(p) < crate::path::cost::INF;
    let mut best = None;
    for m in moves {
        if m.kind != crate::path::MoveKind::Traverse || m.to.dist_sqr(start) != 1 || m.place.is_some() { continue; }
        let (x,z) = (m.to.x-start.x,m.to.z-start.z);
        for i in 1..=span {
            let p = start.offset(x*i,0,z*i);
            if !w.block(p.down()).is_some_and(|b| b.standable() && b.full() && !b.falls && !b.dangerous)
                || !usable(p) || !usable(p.up())
                || s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 36.)
            { break; }
            let tread = p.offset(x,0,z);
            if usable(p.up().up()) && w.block(tread).is_some_and(|b| b.full() && soil_or_rock(&b.id))
                && usable(tread.up()) && usable(tread.up().up())
            {
                if best.as_ref().is_none_or(|(d,_)| i < *d) { best = Some((i,m)); }
                break;
            }
        }
    }
    best.map(|(_,m)| m)
}

// Bare bands of rock divide snowfields and terracotta plateaus. Carry the downhill
// preference across those handoffs only while a nearby survey still
// observes barren highland ground, never through a mine or a distant excursion.
fn highland_timber(w: &dyn BlockView, origin: BlockPos, recent: &VecDeque<(BlockPos, u64)>) -> bool {
    let highland = |p: BlockPos| [p, p.down()].into_iter().any(|q| w.block(q)
        .is_some_and(|b| matches!(b.id.as_str(), "snow" | "snow_block" | "ice" | "packed_ice" | "blue_ice" | "terracotta")
            || b.id.ends_with("_terracotta") && !b.id.ends_with("_glazed_terracotta")));
    origin.y >= 96 && !buried(w, origin) && (highland(origin)
        || recent.iter().rev().any(|&(p, _)| p != origin && p.dist_sqr(origin) <= 24*24 && highland(p)))
}

fn tree_leg(
    s: &Snapshot, w: &dyn BlockView, goal: &Goal, moves: Vec<crate::path::Move>, depth: i32,
) -> Vec<crate::path::Move> {
    if depth > 0 && moves.iter().any(|m| m.to.y < m.from.y)
        && let Some(shortcut) = survey_leg(s, w, goal, depth, false)
        && shortcut.iter().any(|m| m.kind == crate::path::MoveKind::Parkour)
    {
        return shortcut;
    }
    moves
}

fn survey_leg(
    s: &Snapshot, w: &dyn BlockView, goal: &Goal, depth: i32, downhill: bool,
) -> Option<Vec<crate::path::Move>> {
    let start = s.feet();
    let mut ctx = crate::path::PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = depth > 0;
    ctx.surface_parkour = depth > 0;
    ctx.allow_sprint = s.food > 6;
    ctx.max_fall = depth.max(1);
    ctx.max_fall_water = 0;
    let mut path = crate::path::plan(&ctx, start, goal, 384);
    if !path.complete || path.moves.is_empty() || !path.moves.iter().all(|m|
        crate::forage::safe(w, m.to) && m.breaks.is_empty() && m.place.is_none()
        && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(m.to.center()) < 36.))
    { return None; }
    if let Some(stop) = path.moves.iter().position(|m| m.to.y < start.y - 3) {
        // Walk a proven open downhill route in stages. Only the
        // first three blocks of elevation loss may be committed.
        let toward = match goal {
            Goal::GetTo(tree) if w.block(*tree).is_some_and(|b|
                b.id.ends_with("_log") || b.id.ends_with("_stem")) => *tree,
            Goal::Block(p) if downhill && p.y < start.y => *p,
            _ => return None,
        };
        if stop == 0 || path.moves.iter().any(|m| buried(w, m.to))
            || path.moves[stop - 1].to.dist_sqr(toward) >= start.dist_sqr(toward)
        { return None; }
        path.moves.truncate(stop);
    }
    Some(path.moves)
}

// Resolve exact dry stances, never a partial path into another layer.
// Bound the attempts independently of stride. A blocked bearing can still
// advance along a short shoulder. Falling back to a new bearing must never
// silently grant edit permissions or cross a hostile pocket.
fn survey_walk(
    s: &Snapshot, w: &dyn BlockView, preferred: &Goal, bearing: f64, span: f64,
    recent: &VecDeque<(BlockPos, u64)>, jump_depth: i32, downhill: bool, stay_open: bool,
) -> Option<(Vec<crate::path::Move>, bool)> {
    if !s.on_ground || s.in_water || s.in_lava || s.on_fire { return None; }
    let start = s.feet();
    let route = |goal: &Goal, depth: i32| survey_leg(s, w, goal, depth, downhill);
    if !matches!(preferred, Goal::Xz { .. }) && let Some(moves) = route(preferred, jump_depth) {
        return Some((moves, true));
    }
    let mut ranked = Vec::new();
    for (ring, radius) in [span.min(24.), (span / 2.).clamp(4., 12.), 3.].into_iter().enumerate() {
        let mut candidates = Vec::new();
        for turn in [0., 0.8, -0.8, 1.6, -1.6, 2.4, -2.4, std::f64::consts::PI] {
            let (sin, cos) = (bearing + turn).sin_cos();
            let q = start.offset((cos * radius).round() as i32, 0, (sin * radius).round() as i32);
            if let Some(p) = (if downhill { -7 } else { -3 }..=5).rev().map(|y| q.offset(0, y, 0))
                .find(|&p| crate::forage::safe(w, p) && !buried(w, p)
                    && (!stay_open || !forage_exit::tall_roof(w, p)))
            {
                // Reject the old endpoint even when a newly rounded bearing
                // misses it by a few blocks. Ignore our current footprint
                // so a short shoulder remains available on steep ground.
                let clearance = recent.iter().filter(|(q, _)| q.dist_sqr(start) > 4)
                    .map(|(q, _)| q.dist_sqr(p)).min().unwrap_or(144).min(144);
                if clearance > 16 {
                    let dy = if downhill { p.y - start.y } else { 0 };
                    candidates.push(((dy.signum(), ring, dy, std::cmp::Reverse(clearance)), p));
                }
            }
        }
        // Compare lower shoulders across rings before following a long
        // uphill bearing. Keep three attempts per ring, preserving ties.
        candidates.sort_by_key(|entry| entry.0);
        if downhill {
            // A cliff can dominate every low sample. Reserve one of the
            // three attempts for a contour or rising route in that case.
            if candidates.get(2).is_some_and(|(_, p)| p.y < start.y)
                && let Some(other) = candidates.iter().position(|(_, p)| p.y >= start.y)
            {
                candidates.swap(2, other);
            }
            ranked.extend(candidates.into_iter().take(3));
        } else {
            for (_, p) in candidates.into_iter().take(3) {
                if let Some(moves) = route(&Goal::Block(p), 0) { return Some((moves, false)); }
            }
        }
    }
    ranked.sort_by_key(|entry| entry.0);
    for (_, p) in ranked {
        if let Some(moves) = route(&Goal::Block(p), 0) { return Some((moves, false)); }
    }
    None
}

// Check actual elevations along several bearings. Do not target a basement
// when a hilltop sits directly above it, and keep each leg short enough
// to spot animals before they leave the loaded neighbourhood.
// An open cavern may have no immediately adjacent step. Approach the
// closest reachable wall with a real ascent, then verify it again on arrival.
fn approach_ascent(s: &Snapshot, w: &dyn BlockView, heading: u32) -> Option<BlockPos> {
    let origin = s.feet();
    // Gravel collection can leave the player standing on a loose block.
    // Only walk off it, never start a rising cut from that stance.
    if !s.on_ground || s.health < 6. || !ascent_departure(w, origin) {
        return None;
    }
    let mut preview = s.clone();
    let mut checked = 0;
    for radius in 1..=10 {
        for i in -radius..radius {
            for (dx,dz) in [(radius,i),(-i,radius),(-radius,-i),(i,-radius)] {
                for dy in [1,0,2] {
                    let p = origin.offset(dx,dy,dz);
                    if !footing(w,p) || s.entities.iter().any(|e| e.hostile && e.alive
                        && e.pos.distance_sqr(p.center()) < 36.) {continue;}
                    if ![(1,0),(-1,0),(0,1),(0,-1)].iter().any(|&(x,z)|
                        w.block(p.offset(x,0,z)).is_some_and(|b| (b.full() || b.id == "mud") && soil_or_rock(&b.id)))
                    {continue;}
                    checked += 1;
                    if checked > 20 {return None;}
                    preview.pos = p.bottom_center();
                    if upwards_step(&preview,w,heading,None).is_some() && dry_route(w,origin,p) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn forage_stance(s: &Snapshot, w: &dyn BlockView, heading: u32, span: f64, exit: Option<BlockPos>) -> Option<BlockPos> {
    let origin = s.feet();
    let underground = exit.is_some() || buried(w, origin);
    for radius in [span.min(14.), 6., 3.] {
        let mut candidates = Vec::new();
        for i in 0..8 {
            // Rotating by a constant angle every leg traces a small circle.
            // Hold a bearing over three surveys, then turn to fresh terrain.
            let theta = ((heading - 1) / 3) as f64 * 0.63 + i as f64 * std::f64::consts::FRAC_PI_4;
            let (dx, dz) = (
                (radius * theta.cos()).round() as i32,
                (radius * theta.sin()).round() as i32,
            );
            for dy in (if underground { 0 } else { -3 }..=5).rev() {
                let p = origin.offset(dx, dy, dz);
                if !footing(w, p)
                    || s.entities
                        .iter()
                        .any(|e| e.hostile && e.alive && e.pos.distance_sqr(p.center()) < 64.)
                {
                    continue;
                }
                if !buried(w, p) || underground && dy > 0 {
                    candidates.push(p);
                    break;
                }
            }
        }
        if underground {
            candidates.sort_by_key(|p| -p.y);
        }
        for p in candidates.into_iter().take(3) {
            if dry_route(w, origin, p) {
                return Some(p);
            }
        }
    }
    None
}

// A gravel lens one layer below a stone floor can veto every
// descending tread even though a level shoulder leads past it. Only
// cross solid rock toward a known lower landing, one pinned step at a
// time. Never cut the open head of a return riser or its support.
fn gravel_bypass(s: &Snapshot, w: &dyn BlockView, recent: &[BlockPos]) -> Option<crate::path::Move> {
    let f = s.feet();
    if !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || !s.on_ground || s.in_water || s.in_lava || s.on_fire || s.vehicle.is_some()
        || s.creative || s.health < 12. || s.food < 12 || !(19..120).contains(&f.y)
        || !footing(w, f) || !buried(w, f)
    { return None; }
    let uses = s.inventory.iter().take(36).flatten().filter(|it| it.count > 0
        && matches!(it.short(), "stone_pickaxe" | "copper_pickaxe" | "iron_pickaxe"
            | "diamond_pickaxe" | "netherite_pickaxe"))
        .filter_map(|it| it.durability_left()).max()?;
    let rock = |b: &crate::blocks::BlockInfo| matches!(b.id.as_str(),
        "stone" | "andesite" | "granite" | "diorite" | "tuff" | "deepslate" | "calcite")
        && b.full() && b.standable() && !b.falls && !b.unsafe_floor && !b.dangerous
        && !b.avoid_break && b.fluid == crate::blocks::Fluid::None;
    let solid = |q| w.block(q).is_some_and(|b| rock(&b));
    if !solid(f.down()) { return None; }
    let cost = |b: &crate::blocks::BlockInfo| rock(b).then(|| inventory::best_break_ticks(s,b)).flatten();
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    let clear = |q: BlockPos| solid(q) && ctx.clear_cost(q) < crate::path::cost::INF
        && [(1,0),(-1,0),(0,1),(0,-1)].into_iter().all(|(x,z)|
            w.block(q.offset(x,0,z)).is_some_and(|b| !b.dangerous && !b.climbable
                && b.fluid == crate::blocks::Fluid::None));
    // A previous gallery can interrupt a gravel lens. The level move
    // keeps its full stone roof intact. Do not cross unknown cavities,
    // water, or a deep drop, even with this intervening solid block.
    let covered_gap = |p: BlockPos| {
        for depth in 2..=5 {
            let q = p.offset(0,-depth,0);
            let Some(b) = w.block(q) else { return false };
            if depth == 2 && b.id == "gravel" { return true; }
            if rock(&b) { return depth > 2; }
            if !matches!(b.id.as_str(), "air" | "cave_air")
                || ![(1,0),(-1,0),(0,1),(0,-1)].into_iter().all(|(dx,dz)|
                    w.block(q.offset(dx,0,dz)).is_some_and(|n| !n.dangerous && !n.climbable
                        && n.fluid == crate::blocks::Fluid::None))
            { return false; }
        }
        false
    };
    let mut moves = Vec::new();
    ctx.neighbours(f, &mut moves);
    let mut best = None;
    for m in moves {
        if m.kind != crate::path::MoveKind::Traverse || m.to.dist_sqr(f) != 1 || m.place.is_some()
            || m.breaks.len() != 2
        { continue; }
        let (dx,dz) = (m.to.x - f.x, m.to.z - f.z);
        for i in 1..=5 {
            let p = f.offset(dx*i, 0, dz*i);
            if recent.contains(&p) || !clear(p) || !clear(p.up()) || !solid(p.down())
                || s.entities.iter().any(|e| e.alive && (e.hostile || e.is_player || e.targeting_me)
                    && e.pos.distance_sqr(p.center()) < 64.)
            { break; }
            // Budget both cells per level step, three for the descent
            // and four uses for the ore and progression's tool reserve.
            if covered_gap(p) { continue; }
            if i == 1 || !solid(p.down().down()) { break; }
            if clear(p.down())
                && uses >= (2 * (i-1) + 7) as u32
                && recent.iter().all(|prev| prev.dist_sqr(p.down()) > 4)
            {
                if best.as_ref().is_none_or(|(n,_)| i < *n) { best = Some((i, m)); }
                break;
            }
        }
    }
    best.map(|(_,m)| m)
}

/// Failed stone scouts within `STONE_LOOP_RADIUS_SQR` of where they began
/// before the campaign walks `STONE_LOOP_ESCAPE` blocks to somewhere new.
const STONE_LOOP_LIMIT: u32 = 8;
const STONE_LOOP_RADIUS_SQR: i64 = 12 * 12;
const STONE_LOOP_ESCAPE: f64 = 32.;

fn horizontal_dist_sqr(a: BlockPos, b: BlockPos) -> i64 {
    let (dx, dz) = ((a.x - b.x) as i64, (a.z - b.z) as i64);
    dx * dx + dz * dz
}

fn change_stair_origin(
    s: &Snapshot, w: &dyn BlockView, heading: u32, recent: &[BlockPos],
) -> Option<BlockPos> {
    let origin = s.feet();
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    let mut goals = Vec::new();
    for i in 0..8 {
        let angle = (heading as usize + i) as f64 * std::f64::consts::FRAC_PI_4;
        for dy in [-1, 0, 1] {
            let p = origin.offset((angle.cos() * 4.).round() as i32, dy, (angle.sin() * 4.).round() as i32);
            // Do not bounce between two ledges whose ore surveys have
            // already failed. A change in heading alone is not progress.
            if recent.iter().all(|q| q.dist_sqr(p) > 4) && footing(w, p) {
                goals.push(Goal::Block(p));
            }
        }
    }
    if goals.is_empty() {
        return None;
    }
    let path = crate::path::plan(&ctx, origin, &Goal::Any(goals), 120);
    path.end().filter(|_| path.complete)
}

// Search only for a known stone floor under a short, dry run of soil.
// Each adjacent step needs feet, head and approach clearance. A vertical
// shaft, an unsupported step or an unknown seam is never a fallback.
fn stone_stair(s: &Snapshot, w: &dyn BlockView, ids: &[&str], heading: u32) -> Option<BlockPos> {
    let origin = s.feet();
    if !ids.contains(&"stone")
        || !s.on_ground
        || s.health < 12.
        || s.food < 12
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || !footing(w, origin)
        || !s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .any(|it| it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|n| n >= 4))
    {
        return None;
    }
    let cost = |b: &crate::blocks::BlockInfo| crate::inventory::best_break_ticks(s, b);
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_sprint = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    let mut best = None;
    for i in 0..4 {
        let (dx, dz) = [(1, 0), (0, 1), (-1, 0), (0, -1)][(heading as usize + i) % 4];
        for depth in 1..=5 {
            let p = origin.offset(dx * depth, -depth, dz * depth);
            let Some(floor) = w.block(p.down()) else {
                break;
            };
            if !floor.standable()
                || floor.falls
                || floor.collision != 1.0
                || floor.avoid_break
                || ![p, p.up(), p.up().up()].iter().all(|&q| {
                    w.block(q).is_some_and(|b| {
                        b.fluid == crate::blocks::Fluid::None
                            && !b.falls
                            && (b.passable()
                                || matches!(
                                    b.id.as_str(),
                                    "grass_block" | "dirt" | "coarse_dirt" | "rooted_dirt" | "podzol" | "mycelium"
                                ))
                    }) && ctx.clear_cost(q) < crate::path::cost::INF
                })
            {
                break;
            }
            if ids.contains(&floor.id.as_str())
                && floor.breakable()
                && w.block(p.down().down()).is_some_and(|b| b.standable() && !b.falls)
                && ctx.clear_cost(p.down()) < crate::path::cost::INF
            {
                if best.is_none_or(|q: BlockPos| p.y > q.y) {
                    best = Some(p);
                }
                break;
            }
        }
    }
    best
}

#[cfg(test)]
fn resource_direction(s: &Snapshot, w: &dyn BlockView, ids: &[&str], dig: bool, heading: u32) -> Option<(Goal, &'static str)> {
    survey_direction(s,w,ids,dig,heading,&[])
}

#[cfg(test)]
fn survey_direction(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
    recent: &[BlockPos],
) -> Option<(Goal, &'static str)> {
    survey_with_depth(s,w,ids,dig,heading,recent,&mut false)
}

fn survey_with_depth(
    s: &Snapshot,
    w: &dyn BlockView,
    ids: &[&str],
    dig: bool,
    heading: u32,
    recent: &[BlockPos],
    blind_descent: &mut bool,
) -> Option<(Goal, &'static str)> {
    if let Some(route) = super::prospect::survey(s, w, ids, dig, heading, recent, blind_descent) {
        return Some(route);
    }
    let diamond = ids
        .iter()
        .any(|v| matches!(*v, "diamond_ore" | "deepslate_diamond_ore"));
    let obsidian = ids.contains(&"obsidian");
    if !(diamond
        || obsidian
        || ids.iter().any(|v| {
            matches!(
                *v,
                "gravel"
                    | "stone"
                    | "cobblestone"
                    | "deepslate"
                    | "dirt"
                    | "netherrack"
                    | "cobbled_deepslate"
                    | "blackstone"
            )
        }))
    {
        return None;
    }
    let origin = s.feet();
    // Bounded radial probe. Prefer exposed seams with a dry work position
    // over digging blindly toward a deep column or stepping into a lava pool.
    for r in [3, 5, 7, 10, 13] {
        for n in 0..12 {
            let angle = (n as f64 + heading as f64) * std::f64::consts::TAU / 12.;
            let dx = (r as f64 * angle.cos()).round() as i32;
            let dz = (r as f64 * angle.sin()).round() as i32;
            for dy in [-1, 0, 1, -2, 2, -3] {
                let p = origin.offset(dx, dy, dz);
                if !w
                    .block(p)
                    .is_some_and(|b| ids.contains(&b.id.as_str()) && b.breakable() && !b.dangerous)
                {
                    continue;
                }
                if [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().any(|(x, z)| {
                    let q = p.offset(x, 0, z);
                    q != origin && footing(w, q) && !w.block(q.up().up()).is_some_and(|b| b.falls)
                }) && [
                    p.up(),
                    p.down(),
                    p.offset(1, 0, 0),
                    p.offset(-1, 0, 0),
                    p.offset(0, 0, 1),
                    p.offset(0, 0, -1),
                ]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| !b.dangerous && !b.is_lava() && !b.falls))
                {
                    return Some((Goal::GetTo(p), "approach_resource"));
                }
            }
        }
    }
    if dig && let Some(p) = stone_stair(s, w, ids, heading) {
        return Some((Goal::Block(p), "stone_stair"));
    }
    // A Y-only request cannot prove that the intervening cave has
    // a reachable floor. The campaign tries a checked shelf walk next.
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item};

    fn fixture() -> (Brain, Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        (Brain::new("qa", "session".into()), sim.snapshot(), sim.world)
    }
    fn goal(name: &str) -> Json {
        Json::obj().with("goal", name)
    }
    fn resource(name: &str) -> Json {
        goal("resource").with("item", name)
    }
    fn start(b: &mut Brain, s: &Snapshot, w: &GridWorld, args: Json) {
        let r = b.call("agent.campaign_start", &args, s, w);
        assert_eq!(r.b("active"), Some(true), "{r}");
    }
    fn tick(b: &mut Brain, s: &mut Snapshot, w: &GridWorld, ms: u64) -> Controls {
        s.tick += 1;
        s.millis += ms;
        b.tick(s, w)
    }
    #[test]
    fn replay_budget_does_not_override_permissions_or_disable_future_rearming() {
        for (key, legs, stalls) in [("spent48", 48, 0), ("stalled8", 0, 8)] {
            let (mut b, mut s, w) = fixture();
            s.integrated = true;
            s.fleet_lab = false;
            s.on_ground = true;
            s.inventory[0] = Some(Item::new("bucket", 2));
            s.inventory[1] = Some(Item::new("flint_and_steel", 1));
            let marker = replay_marker("mineagent-credits-8", &s, Some(key));
            assert_eq!(marker, Some(key));
            assert!(replay_marker("mineagent-credits-8", &s, None).is_none());
            assert!(replay_marker("mineagent-lab-2", &s, Some(key)).is_none());
            assert!(replay_marker("mineagent-credits-10", &s, Some(key)).is_none());
            let args = goal("credits")
                .with("freshWorld", true)
                .with("portalCamp", false);
            let replay = args.clone().with("resumeLake", key);
            assert_eq!(
                b.campaign_start(&replay, &s, &w).s("error"),
                Some("invalid_arguments")
            );
            start(&mut b, &s, &w, args.clone());
            let c = b.campaign.as_mut().unwrap();
            assert!(!apply_replay(c, &s, &replay, None));
            assert!(!apply_replay(
                c,
                &s,
                &replay.clone().with("lakeSearchLegs", 12),
                marker
            ));
            assert!(!apply_replay(
                c,
                &s,
                &replay.clone().with("surveyLakes", true),
                marker
            ));
            assert!(!apply_replay(
                c,
                &s,
                &replay.clone().with("portalCamp", true),
                marker
            ));
            assert_eq!((c.lake_legs, c.lake_recovery.retries), (0, 0));
            assert!(apply_replay(c, &s, &replay, marker));
            assert_eq!((c.lake_legs, c.lake_recovery.retries), (legs, stalls));
            assert!(!c.survey_lakes(&args));
            assert!(!c.lake_rearmed);
            assert_eq!(
                c.lake_recovery.origin,
                (key == "stalled8").then_some(s.feet())
            );
            assert_eq!(c.lake_recovery.stalled_kit.is_some(), key == "stalled8");
            assert!(c.lava_start.is_none());
            s.inventory[0] = Some(Item::new("bucket", 1));
            s.inventory[2] = Some(Item::new("water_bucket", 1));
            assert!(replay_marker("mineagent-credits-8", &s, Some(key)).is_none());
            c.observe_lava_supplies(&s, &args);
            assert_eq!(c.lava_start, Some(legs));
            assert_eq!(c.survey_lakes(&args), key == "spent48");
        }
    }

    #[test]
    fn timing_preserves_entry_task_across_a_campaign_handoff() {
        let (mut b, s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        let before = b.timing_lane();
        let c = b.campaign.as_mut().unwrap();
        c.phase = "exploring";
        c.attempts = 41;
        c.last = Json::obj().with("strategy", "shaft_down")
            .with("next", Json::obj().with("kind", "scout").with("lookFor", vec!["iron_ore"]));
        b.nav_task = Some(NavTask::Goto);
        let after = b.timing_context();
        assert_eq!(before.0, "planning");
        assert_eq!(before.1, "idle");
        assert_eq!(after.s("task"), Some("goto"));
        assert_eq!(after.i("attempt"), Some(41));
        assert_eq!(after.s("strategy"), Some("shaft_down"));
        assert_eq!(after.s("resource"), Some("iron_ore"));
    }

    #[test]
    fn hungry_end_campaign_keeps_the_arena_during_tracking_gaps_and_eats_available_meals() {
        for food in [14, 10, 5] {
            for meal in [false, true] {
                let (mut b, mut s, mut w) = fixture();
                s.dimension = "minecraft:the_end".into();
                s.food = food;
                s.pos = Vec3::new(8.5,64.,8.5);
                if meal { s.inventory[0] = Some(Item::new("cooked_beef",1)); }
                for x in -20..=20 {
                    for z in -20..=20 { w.set(BlockPos::new(x,63,z), "end_stone"); }
                }
                start(&mut b,&s,&w,goal("credits"));
                let mut c = b.campaign.take().unwrap();
                assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
                b.mission_tick(&s,&w);
                let status = b.mission_status();
                if meal {
                    assert_eq!(status.s("phase"),Some("eating"),"{status}");
                } else {
                    assert_eq!(status.get("next").and_then(|n|n.s("kind")),Some("observe"),"{status}");
                    assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
                    assert_eq!(c.phase,"endgame","{}",c.last);
                    assert_eq!(c.last.s("action"),Some("baritone.goto"));
                }
            }
        }
    }

    #[test]
    fn breath_interrupts_a_crossing_but_preserves_an_outward_end_leg() {
        for toward in [false, true] {
            let (mut b, mut s, mut w) = fixture();
            s.dimension = "minecraft:the_end".into();
            for x in -12..=12 {
                for z in -12..=12 { w.set(BlockPos::new(x,63,z), "end_stone"); }
            }
            s.entities.push(EntityInfo { id: 77, kind: "minecraft:area_effect_cloud".into(),
                pos: Vec3::new(3.5,64.,0.5), width: 6., alive: true, ..Default::default() });
            start(&mut b,&s,&w,goal("credits"));
            let c = b.campaign.as_mut().unwrap();
            c.phase = "endgame";
            c.entered = true;
            c.next = s.millis + 2000;
            let target = BlockPos::new(if toward { 8 } else { -8 },64,0);
            b.nav.start(Goal::Block(target),NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s,&w);
            assert_eq!(matches!(b.nav.goal, Some(Goal::Block(p)) if p==target), !toward);
            if toward {
                assert_eq!(b.campaign.as_ref().unwrap().last.s("strategy"), Some("breath_escape"));
            }
        }
    }

    #[test]
    fn only_an_active_dragon_survey_can_release_a_mid_leg_volley() {
        for strategy in [
            "dragon_survey",
            "stale",
            "breath_escape",
            "cycle_approach",
            "other",
        ] {
            let (mut b, mut s, mut w) = fixture();
            s.dimension = "minecraft:the_end".into();
            s.pos = Vec3::new(8.5, 64., -7.5);
            s.tick = 18000;
            s.dragon_phase = Some(2);
            s.inventory[0] = Some(Item::new("bow", 1));
            s.inventory[1] = Some(Item::new("arrow", 158));
            w.set(s.feet().down(), "end_stone");
            s.entities.push(EntityInfo {
                id: 227,
                uuid: "227".into(),
                kind: "minecraft:ender_dragon".into(),
                pos: Vec3::new(14.719, 82.745, 6.285),
                width: 1.,
                height: 1.,
                hostile: true,
                alive: true,
                health: Some(72.),
                ..Default::default()
            });
            start(&mut b, &s, &w, goal("credits"));
            let target = s.feet().offset(2, 0, 1);
            let c = b.campaign.as_mut().unwrap();
            c.entered = true;
            c.phase = "endgame";
            c.next = s.millis + 2000;
            c.endgame.arm_survey_for_test();
            c.last = Json::obj()
                .with(
                    "strategy",
                    if strategy == "stale" {
                        "dragon_survey"
                    } else {
                        strategy
                    },
                )
                .with(
                    "reply",
                    Json::obj().with("goal", Goal::Block(target).to_json()),
                )
                .with(
                    "next",
                    Json::obj().with("kind", "dragon").with("uuid", "227"),
                );
            let active = if strategy == "stale" {
                target.up()
            } else {
                target
            };
            b.nav.start(Goal::Block(active), NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s, &w);
            assert_eq!(
                b.combat.order.is_some(),
                strategy == "dragon_survey",
                "{strategy}: {}",
                b.campaign.as_ref().unwrap().last
            );
            assert_eq!(b.nav_task.is_none(), strategy == "dragon_survey");
        }
    }

    #[test]
    fn only_a_matching_flank_can_handoff_a_sweeping_dragon_head() {
        for strategy in ["perch_approach", "breath_escape", "cycle_approach", "other"] {
            let (mut b, mut s, mut w) = fixture();
            s.dimension = "minecraft:the_end".into();
            s.pos = Vec3::new(8.5, 64., 0.5);
            s.dragon_phase = Some(6);
            s.inventory[0] = Some(Item::new("iron_sword", 1));
            w.set(s.feet().down(), "end_stone");
            s.entities.push(EntityInfo {
                id: 227, uuid: "227".into(), kind: "minecraft:ender_dragon".into(),
                pos: Vec3::new(6.5, 65., 0.5), width: 1., height: 1.,
                hostile: true, alive: true, ..Default::default()
            });
            start(&mut b, &s, &w, goal("credits"));
            let target = s.feet().offset(-1, 0, 1);
            let c = b.campaign.as_mut().unwrap();
            c.entered = true;
            c.phase = "endgame";
            c.next = s.millis + 2000;
            c.last = Json::obj().with("strategy", strategy);
            c.endgame.arm_perch_for_test("227", target, s.tick + 20);
            b.nav.start(Goal::Block(target), NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s, &w);
            assert_eq!(b.combat.order.is_some(), strategy == "perch_approach",
                "{strategy}: {}", b.campaign.as_ref().unwrap().last);
            assert_eq!(b.nav_task.is_none(), strategy == "perch_approach");
        }
    }

    #[test]
    fn clear_landing_can_preempt_only_a_tagged_staging_orbit() {
        // Only an exposed axial landing exists here. Iron must keep
        // staging, even when the dragon begins its approach.
        for (strategy,armor) in [("cycle_orbit","iron"), ("cycle_orbit","diamond"),
            ("cycle_approach","diamond"), ("breath_escape","diamond"), ("other","diamond")] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.dimension="minecraft:the_end".into();
            s.pos=Vec3::new(12.5,64.,0.5);
            s.inventory[0]=Some(Item::new("red_bed",1));
            for (i,part) in ["boots","leggings","chestplate","helmet"].iter().enumerate() {
                s.inventory[36+i]=Some(Item::new(&format!("{armor}_{part}"),1));
            }
            for y in 64..68 {w.set(BlockPos::new(0,y,0),"bedrock");}
            w.set(BlockPos::new(2,63,0),"bedrock");
            w.set(BlockPos::new(3,64,0),"bedrock");
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let c=b.campaign.as_mut().unwrap();
            c.entered=true;
            c.phase="endgame";
            c.next=s.millis+2000;
            c.last=Json::obj().with("strategy",strategy);
            s.dragon_phase=Some(0);
            c.endgame.cycle_tick(&s,&w,&stage);
            let target=BlockPos::new(11,64,9);
            b.nav.start(Goal::Block(target),NavSettings::default());
            b.nav_task=Some(NavTask::Goto);
            s.tick+=25;
            s.dragon_phase=Some(2);
            b.campaign_tick(&s,&w);
            assert_eq!(matches!(b.nav.goal,Some(Goal::Block(p)) if p==target),
                strategy!="cycle_orbit" || armor=="iron","{strategy} {armor}");
        }
    }

    #[test]
    fn reserve_is_bounded_to_long_permitted_trips_with_space() {
        let (mut b, mut s, w) = fixture();
        start(&mut b,&s,&w,goal("dragon").with("freshWorld",true)
            .with("allowBreak",true).with("allowPlace",true));
        let c = b.campaign.as_mut().unwrap();
        let far = Vec3::new(500.,64.,0.);
        assert!(c.timber_window(&s,far));
        assert!(!c.timber_window(&s,s.pos));
        c.timber_attempts = 4;
        assert!(!c.timber_window(&s,far));
        c.timber_attempts = 0;
        c.stages[0].set("allowBreak", false);
        assert!(!c.timber_window(&s,far));
        c.stages[0].set("allowBreak", true);
        s.inventory.iter_mut().take(35).for_each(|i| *i = Some(Item::new("stone",1)));
        assert!(!c.timber_window(&s,far));
    }

    #[test]
    fn solved_crossing_takes_over_only_an_authorized_leg_and_resets_on_dimension_change() {
        for allowed in [false, true] {
            let (mut b, mut s, mut w) = fixture();
            for x in -5..=5 {
                for z in 1..72 { w.set(BlockPos::new(x,63,z), "water"); }
            }
            s.inventory[0] = Some(Item::new("minecraft:oak_boat",1));
            s.vehicle_observed = true;
            start(&mut b,&s,&w,goal("dragon").with("allowPlace",allowed).with("allowBreak",false));
            let c = b.campaign.as_mut().unwrap();
            c.endgame = crate::endgame::Endgame::solved_for_test(Vec3::new(0.5,64.,160.5));
            c.phase = "endgame";
            c.entered = true;
            b.nav.start(Goal::Xz { x: 0, z: 130 },NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s,&w);
            assert_eq!(b.campaign.as_ref().unwrap().boat.active(), allowed);
            assert_eq!(b.nav_task.is_none(), allowed);
            s.dimension = "minecraft:the_nether".into();
            b.campaign_tick(&s,&w);
            assert!(!b.campaign.as_ref().unwrap().boat.active());
        }
    }

    #[test]
    fn solved_leg_progress_outlives_scout_timeout_and_stalls_take_different_dry_routes() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        // Match campaign_tick's temporary ownership during internal dispatch.
        // An external goto while the campaign is installed returns campaign_busy.
        let launch = |b: &mut Brain, s: &Snapshot, args: &Json| {
            let campaign = b.campaign.take().unwrap();
            let reply = b.call_inner("baritone.goto", args, s, &w);
            b.campaign = Some(campaign);
            assert_eq!(reply.b("started"), Some(true), "{reply}");
        };
        let report = Json::obj().with("target", vec![900.5, 0.5]);
        let direct = Json::obj().with("x", 128.5).with("z", 0.5);
        let mut args = direct.clone();
        let c = b.campaign.as_mut().unwrap();
        c.phase = "endgame";
        assert!(c.travel.prepare(&s, &w, &report, &mut args));
        launch(&mut b, &s, &args);
        for i in 1..=4 {
            s.millis += 5000;
            s.pos.x += 8.;
            b.nav.replans = i;
            b.campaign_tick(&s, &w);
            assert!(b.nav_task.is_some());
        }
        s.millis += 12_000;
        b.campaign_tick(&s, &w);
        assert!(b.nav_task.is_none());
        let forward = direct.with("x", s.pos.x + 128.);
        let mut args = forward.clone();
        assert!(b.campaign.as_mut().unwrap().travel.prepare(&s, &w, &report, &mut args));
        let first = pos_arg(&args).unwrap();
        assert!(first.x > s.feet().x && first.z != s.feet().z);
        for flag in ["allowBreak", "allowPlace", "allowWater", "allowParkour"] {
            assert_eq!(args.b(flag), Some(false));
        }
        launch(&mut b, &s, &args);
        b.nav.state = NavState::Failed("stalled".into());
        b.nav_task = None;
        b.campaign_tick(&s, &w);
        let c = b.campaign.as_mut().unwrap();
        let mut args = forward.clone();
        assert!(c.travel.prepare(&s, &w, &report, &mut args));
        let second = pos_arg(&args).unwrap();
        assert_ne!(first, second);
        s.pos = second.bottom_center();
        c.travel.finish(&s, false);
        let delta = Vec3::new(900.5, 64., 0.5).sub(s.pos).horizontal();
        let next = s.pos.add(delta.normalize().scale(128.));
        let mut direct = Json::obj().with("x", next.x).with("z", next.z);
        assert!(c.travel.prepare(&s, &w, &report, &mut direct));
        assert!(direct.get("y").is_none());
    }

    #[test]
    fn unsolved_eyes_room_and_blocked_origin_do_not_get_false_detours() {
        let (_, s, mut w) = fixture();
        let mut travel = stronghold::Travel::default();
        let mut args = Json::obj().with("x", 128.5).with("z", 0.5);
        assert!(travel.prepare(&s, &w, &Json::Null, &mut args));
        assert!(!travel.finish(&s, true));
        let report = Json::obj().with("target", vec![900.5, 0.5]);
        assert!(travel.prepare(&s, &w, &report, &mut args));
        assert!(travel.finish(&s, true));
        let mut room = args.clone().with("y", 22);
        assert!(travel.prepare(&s, &w, &report, &mut room));
        assert_eq!(room.i("y"), Some(22));
        assert!(!travel.finish(&s, true));
        w.set(s.feet().down(), "minecraft:lava");
        assert!(!travel.prepare(&s, &w, &report, &mut args));
    }

    #[test]
    fn grounded_overhang_centers_on_a_live_aperture_even_under_silverfish_pressure() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            let p = s.feet();
            s.pos = p.bottom_center().add(Vec3::new(0.385 * dx as f64, 0.8125, 0.385 * dz as f64));
            s.yaw = crate::geom::yaw_of(p.center().sub(s.pos));
            w.set(p, "end_portal");
            w.set(p.down(), "lava");
            w.set(p.offset(dx,0,dz), "end_portal_frame[eye=true]");
            start(&mut b, &s, &w, goal("dragon").with("freshWorld", true));
            let c = b.campaign.as_mut().unwrap();
            c.last = Json::obj().with("next", Json::obj().with("kind", "enter_end"));
            for i in 1..=3 {
                s.entities.push(pressure_mob(i, "silverfish", i as f64 + 1., 0.));
            }
            let input = b.campaign_escape(&s, &w).unwrap();
            assert_eq!(input.forward, 1.);
            assert_eq!(input.yaw, Some(s.yaw));
            assert!(!input.jump && !input.sprint && !input.sneak);
            s.yaw += 90.;
            assert_eq!(entry_step(&s, &w, p).unwrap().forward, 0.);
            w.set(p, "air");
            assert!(entry_step(&s, &w, p).is_none());
        }
    }

    #[test]
    fn end_entry_rechecks_fractional_rim_portal_and_headroom_before_moving() {
        let (_, mut s, mut w) = fixture();
        let p = s.feet().offset(0, 0, 1);
        s.yaw = 0.;
        s.pos.y += 0.8125;
        w.set(s.feet(), "minecraft:end_portal_frame");
        w.set(p.down(), "minecraft:lava");
        assert!(entry_step(&s, &w, p).is_none());
        w.set(p, "minecraft:end_portal");
        assert_eq!(entry_step(&s, &w, p).unwrap().forward, 1.);
        s.yaw = 180.;
        assert_eq!(entry_step(&s, &w, p).unwrap().forward, 0.);
        w.set(p.up().up(), "minecraft:stone");
        assert!(entry_step(&s, &w, p).is_none());
        w.set(p.up().up(), "minecraft:air");
        w.set(p, "minecraft:air");
        assert!(entry_step(&s, &w, p).is_none());
    }
    fn pressure_mob(id: i32, kind: &str, x: f64, z: f64) -> EntityInfo {
        EntityInfo {
            id, kind: kind.into(), uuid: id.to_string(), hostile: true, alive: true,
            height: 1.9, width: 0.6, pos: Vec3::new(x, 64., z), ..Default::default()
        }
    }

    #[test]
    fn covered_iron_scout_leaves_the_stair_that_triggers_a_retreat() {
        use super::super::prospect::archer;
        // Fork 6, re-centered at the upper tread. An open step north
        // ends 4.03 blocks from a skeleton below the wall. The side
        // passage keeps a full block in the shot line after all five cuts.
        let layers = [
            "......ii ...#...# .dd##.~# .ddd##.~ ..d##... ...#.... ........",
            "......ii ...#...# ..d##.~~ .dCd##.~ ..d##... ...#.... ........",
            ".......i ...i.... ..###..~ .CC###.. ..d##... ...#.... ........",
            ".......i ...#.... ..#.#... .#####.. ..###... ...#.... ........",
            "........ ...#.... ..#.#... .##.##.. ..###... ...#.... ........",
            "........ ...#.... ..#.#... .##.##.. ..#.#... ...#.... ........",
            "........ ...#.... ..###... .##.##.. ..#.#... ........ ........",
            "........ ...#.... ..###... .#####.. ..#.#... ........ ........",
        ];
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            w.ground=-64;
            s.integrated=true;
            s.pos.y=55.;
            s.inventory[5]=Some(Item::new("stone_pickaxe",1));
            let start_cell=s.feet();
            let at=|x:i32,y,z:i32|start_cell.offset(x*dx-z*dz,y,z*dx+x*dz);
            for (i,layer) in layers.iter().enumerate() {
                for (k,row) in layer.split_whitespace().enumerate() {
                    for (j,cell) in row.bytes().enumerate() {
                        let id=match cell {
                            b'.'=>continue,b'#'=>"stone",b'i'=>"diorite",b'd'=>"dirt",
                            b'a'=>"andesite",b'C'=>"coal_ore",b'~'=>"water",
                            b'P'=>"copper_ore",b'g'=>"gravel",_=>panic!("unexpected cell {cell}"),
                        };
                        w.set(at(j as i32-3,i as i32-4,k as i32-3),id);
                    }
                }
            }
            let mut archer=pressure_mob(11,"skeleton",0.,0.);
            let (x,z)=(2.57467469,-1.99901010);
            archer.pos=s.pos.add(Vec3::new(x*dx as f64-z*dz as f64,-4.,z*dx as f64+x*dz as f64));
            s.entities.push(archer);
            let low=at(0,-1,-1);
            assert!(archer::unsafe_landing(&s,low));
            assert!(!archer::unsafe_landing(&s,start_cell));
            let stage=goal("credits").with("freshWorld",true).with("allowBreak",true);
            let hint=Json::obj().with("kind","scout").with("nearbyMatches",0)
                .with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last=Json::obj();
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.b("archerDetour"),Some(true),"{}",c.last);
            let route=&b.nav.moves;
            assert_eq!(route.len(),2);
            assert_eq!(route[0].to,at(-1,0,0));
            assert_eq!(route[1].to.y,start_cell.y-1);
            assert!(route.iter().all(|m|!archer::unsafe_landing(&s,m.to)));
            assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
            let mut opened=w.clone();
            for z in -2..=0 {for y in -4..=2 {opened.set(at(1,y,z),"air");}}
            assert!(!archer::retain(&s,&opened,route));
            let mut bad=w.clone();
            bad.set(route[1].to.down(),"water");
            assert!(!archer::retain(&s,&bad,route));
            for m in route {
                for &q in &m.breaks {
                    w.set(q,"air");
                    assert!(archer::retain(&s,&w,route));
                }
                s.pos=m.to.bottom_center();
            }
            s.entities[0].targeting_me=true;
            assert!(!archer::retain(&s,&w,route));
        }
    }

    #[test]
    fn deep_exit_retains_its_heading_but_expires_on_lateral_or_surface_detours() {
        let mouth = BlockPos::new(0, 72, 0);
        assert!(within_mine(BlockPos::new(0, -54, 0), mouth));
        assert!(within_mine(BlockPos::new(53, 29, 11), mouth));
        assert!(!within_mine(BlockPos::new(65, 29, 0), mouth));
        assert!(!within_mine(BlockPos::new(63, 51, 0), mouth));
    }

    #[test]
    fn return_cut_rechecks_the_opening_before_exposing_the_runner() {
        let (mut b, mut s, mut w) = fixture();
        let p = BlockPos::new(0, 32, 0);
        for x in 0..=11 {
            if x == 1 { continue; }
            for dy in 0..=1 { w.set(p.offset(x, dy, 0), "air"); }
        }
        s.pos = p.bottom_center();
        start(&mut b, &s, &w, goal("credits").with("freshWorld", true));
        let c = b.campaign.as_mut().unwrap();
        c.phase = "exploring";
        c.last = Json::obj().with("strategy", "cut_return_step");
        let to = p.offset(1, 0, 0);
        b.nav_task = Some(NavTask::Goto);
        b.nav.start(Goal::Block(to), NavSettings::default());
        b.nav.moves = vec![crate::path::Move {
            from: p, to, kind: crate::path::MoveKind::Traverse,
            breaks: vec![to, to.up()], place: None, sprint: false, cost: 1.,
        }];
        let mut skeleton = pressure_mob(31, "skeleton", 0., 0.);
        skeleton.pos = p.offset(11, 0, 0).bottom_center();
        s.entities.push(skeleton);
        assert!(!return_path::exposed(&s, &w, p));
        assert!(return_path::exposed(&s, &w, to));
        assert!(b.campaign_escape(&s, &w).is_none());
        assert!(b.nav_task.is_none() && !b.nav.active());
        let c = b.campaign.as_ref().unwrap();
        assert_eq!(c.last.s("interrupted"), Some("cave_exposure"));
        assert!(!c.evade.active());
    }

    #[test]
    fn interrupted_ascents_use_observed_level_cover_and_abort_if_it_disappears() {
        for strategy in ["cut_return_step", "leave_stone_stair", "reach_return_step"] {
            let (mut b, mut s, mut w) = fixture();
            let p = BlockPos::new(0, 32, 0);
            for x in -11..=1 {
                for dy in 0..=1 { w.set(p.offset(x, dy, 0), "air"); }
            }
            let cover = p.offset(0, 0, 1);
            w.set(cover, "air");
            w.set(cover.up(), "air");
            s.pos = cover.bottom_center();
            start(&mut b, &s, &w, goal("credits").with("freshWorld", true));
            let c = b.campaign.as_mut().unwrap();
            for cell in [cover, p] {
                s.tick += 4;
                s.pos = cell.bottom_center();
                c.trail.observe(&s, &w, false);
                c.trail.observe_egress(&s, &w);
            }
            c.phase = "exploring";
            c.last = Json::obj().with("strategy", strategy);
            b.nav_task = Some(NavTask::Goto);
            b.nav.start(Goal::Block(p.offset(1, 0, 0)), NavSettings::default());
            let mut skeleton = pressure_mob(31, "skeleton", 0., 0.);
            skeleton.pos = p.offset(-11, 0, 0).bottom_center();
            s.entities.push(skeleton);
            assert!(b.campaign_escape(&s, &w).is_some());
            let c = b.campaign.as_ref().unwrap();
            assert_eq!(c.phase, "retreating_mine", "{strategy}");
            assert_eq!(c.evade.goal, Some(Goal::Block(cover)));
            assert!(b.nav_task.is_none());
            s.entities.clear();
            s.tick += 1;
            w.set(cover.down(), "lava");
            assert!(b.campaign_escape(&s, &w).is_none());
            assert!(!b.campaign.as_ref().unwrap().evade.active());
        }
    }

    #[test]
    fn cave_archer_reverses_observed_stair_without_committing_a_downhill_escape() {
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            let bottom=BlockPos::new(0,49,0);
            let at=|i:i32|bottom.offset(x*i,i.max(0),z*i);
            for i in -11..=6 {
                for y in 0..=2 { w.set(at(i).offset(0,y,0),"air"); }
            }
            s.pos=at(6).bottom_center();
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            let c=b.campaign.as_mut().unwrap();
            for i in (0..=6).rev() {
                s.tick+=1;
                s.pos=at(i).bottom_center();
                c.trail.observe(&s,&w,true);
            }
            c.phase="exploring";
            c.last=Json::obj().with("strategy","stone_stair");
            b.nav_task=Some(NavTask::Goto);
            b.nav.start(Goal::Block(bottom.offset(-x,-1,-z)),NavSettings::default());
            let mut skeleton=pressure_mob(31,"skeleton",0.,0.);
            skeleton.pos=at(-11).bottom_center();
            s.entities.push(skeleton);
            let input=b.campaign_escape(&s,&w).unwrap();
            assert!(!input.attack_hold && !input.use_click);
            let c=b.campaign.as_ref().unwrap();
            assert_eq!(c.phase,"retreating_mine");
            assert!(b.nav_task.is_none() && !b.nav.active());
            assert_eq!(c.evade.goal,Some(Goal::Block(at(6))));
            assert!(c.evade.moves.iter().all(|m|m.to.y>m.from.y && m.breaks.is_empty() && m.place.is_none()));
            // The shooter disappears, but we still finish the retreat
            // unless a checked tread becomes unsafe.
            s.entities.clear();
            s.tick+=1;
            assert!(b.campaign_escape(&s,&w).is_some());
            w.set(at(3).down(),"lava");
            assert!(b.campaign_escape(&s,&w).is_none());
            assert!(!b.campaign.as_ref().unwrap().evade.active());
        }
    }

    #[test]
    fn idle_own_inventory_recovers_only_after_an_uninterrupted_quiet_window() {
        use crate::snapshot::{Action, MenuView};
        for case in ["idle","other","pending","carried","ingredient","paused","manual","remote","busy"] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            start(&mut b,&s,&w,goal("credits").with("freshWorld",case!="manual"));
            b.campaign.as_mut().unwrap().phase=if case=="busy" {"mission"} else {"retrying"};
            s.screen_open=true;
            s.screen=Some("inventory".into());
            s.menu=Some(MenuView {kind:"inventory".into(),container:9,slots:vec![None;46],carried:None});
            if case=="other" { s.menu.as_mut().unwrap().kind="minecraft:furnace".into(); }
            if case=="carried" { s.menu.as_mut().unwrap().carried=Some(Item::new("stone",1)); }
            if case=="ingredient" { s.menu.as_mut().unwrap().slots[1]=Some(Item::new("stone",1)); }
            if case=="paused" { b.extra.paused=true; }
            if case=="remote" { s.integrated=false; }
            for i in 0..=40 {
                s.tick+=1;
                s.millis+=50;
                s.inventory_pending=i==9 || case=="pending";
                let controls=b.tick(&s,&w);
                assert_eq!(controls.actions.contains(&Action::CloseScreen),case=="idle" && i==40,"{case} {i}");
            }
        }
    }

    #[test]
    fn furnace_hit_flushes_clicks_then_evades_a_lone_mob_before_reopening() {
        use crate::snapshot::{Action, MenuView};
        let (mut b, mut s, w) = fixture();
        s.inventory[0] = Some(Item::new("raw_iron", 1));
        s.inventory[1] = Some(Item::new("coal", 1));
        s.inventory[2] = Some(Item::new("furnace", 1));
        start(&mut b, &s, &w, goal("credits"));
        let args = Json::obj().with("input", "raw_iron").with("output", "iron_ingot")
            .with("count", 1).with("privateFurnace", true);
        let reply = b.start_work("furnace.smelt", &args, "series-smelt", &s, &w);
        assert!(b.workshop.busy(), "{reply}");
        b.pending_inventory.push_back(InvOp::QuickMove { index: 1 });
        b.pending_select = Some(3);
        b.pending_look = Some((90., 30.));
        s.screen_open = true;
        s.menu = Some(MenuView { kind: "minecraft:furnace".into(), container: 3, ..Default::default() });
        s.health = 14.;
        let close = tick(&mut b, &mut s, &w, 50);
        assert_eq!(close.actions, vec![Action::CloseScreen]);
        assert!(close.inventory.is_empty() && close.select.is_none() && close.yaw.is_none());
        assert!(b.pending_inventory.is_empty() && b.pending_select.is_none() && b.pending_look.is_none());
        s.screen_open = false;
        s.menu = None;
        s.entities.push(pressure_mob(1, "zombie", 3.5, 0.5));
        let escape = tick(&mut b, &mut s, &w, 50);
        assert!(!escape.use_click && escape.inventory.is_empty());
        assert!(b.jobs.running().is_none() && !b.workshop.busy());
        assert!(b.campaign.as_ref().unwrap().evade.active());
        s.entities.clear();
        tick(&mut b, &mut s, &w, 50);
        tick(&mut b, &mut s, &w, 3000);
        assert!(b.campaign_work_unsafe(&s) && b.mission.is_none() && !b.workshop.busy());
        s.millis += 3000;
        assert!(!b.campaign_work_unsafe(&s));
    }

    #[test]
    fn workshop_damage_without_a_visible_hostile_delays_work_without_inventing_a_target() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        b.note_workshop_damage(&s);
        assert!(b.mission_escape(&s, &w).is_none());
        assert!(b.campaign_work_unsafe(&s));
        s.millis += 5900;
        s.entities.push(pressure_mob(2, "skeleton", 11., 0.5));
        assert!(b.mission_escape(&s, &w).is_some());
        s.entities.clear();
        s.millis += 200;
        assert!(b.mission_escape(&s, &w).is_none());
        assert!(b.campaign_work_unsafe(&s));
        s.millis += 2500;
        assert!(!b.campaign_work_unsafe(&s));
    }

    #[test]
    fn hit_by_pack_with_full_food_does_not_reverse_into_trailing_mobs() {
        for second in ["spider","zombie"] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            s.food=20;
            s.health=17.;
            s.damage_taken=2.;
            s.inventory[0]=Some(Item::new("stone_axe",1));
            s.inventory[38]=Some(Item::new("iron_chestplate",1));
            s.inventory[40]=Some(Item::new("shield",1));
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            s.entities.push(pressure_mob(41,"zombie",3.25,0.5));
            s.entities.push(pressure_mob(42,second,4.,1.5));
            assert!(b.mission_escape(&s,&w).is_some());
            assert!(b.escaping_pack(&s));
            s.damage_taken=0.;
            s.millis+=1500;
            s.pos.x=-7.5;
            s.entities.reverse();
            assert!(b.mission_escape(&s,&w).is_some());
            let route=&b.campaign.as_ref().unwrap().evade;
            assert!(matches!(&route.goal,Some(Goal::RunAway{from,distance:16.}) if from.len()==2));
            assert!(!route.settings.allow_break && !route.settings.allow_place);
            s.entities.pop();
            s.millis+=1500;
            assert!(b.mission_escape(&s,&w).is_some());
            s.pos.x=-16.5;
            s.millis+=1500;
            assert!(b.mission_escape(&s,&w).is_none());
            assert!(!b.escaping_pack(&s) && b.campaign_work_unsafe(&s));
            s.millis+=3000;
            assert!(!b.campaign_work_unsafe(&s));
        }
    }

    #[test]
    fn escape_to_meal_requires_the_trailing_spider_to_clear_too() {
        let (mut b,mut s,w)=fixture();
        s.integrated=true;
        s.food=16;
        s.health=11.;
        s.damage_taken=2.;
        s.inventory[0]=Some(Item::new("cooked_beef",1));
        start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
        s.entities.push(pressure_mob(41,"zombie",3.,0.5));
        s.entities.push(pressure_mob(42,"spider",4.,0.5));
        assert!(b.campaign_escape(&s,&w).is_some());
        s.damage_taken=0.;
        s.millis+=1500;
        s.entities[0].pos.x=19.;
        s.entities[1].pos.x=11.;
        b.campaign_escape(&s,&w);
        assert!(b.eating.is_none() && b.escaping_pack(&s));
        s.millis+=1500;
        s.entities[1].pos.x=17.;
        b.campaign_escape(&s,&w);
        assert!(b.eating.is_some() && !b.escaping_pack(&s));
        s.millis+=500;
        s.entities[1].pos.x=14.;
        assert!(b.campaign_escape(&s,&w).is_none());
        assert!(!b.campaign.as_ref().unwrap().evade.active());
    }

    #[test]
    fn wounded_scout_leaves_a_visible_pair_before_the_first_hit() {
        for (hp,second,expected) in [(12.72,5.5,true),(18.,5.5,false),(12.72,9.,false)] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            s.food=15;
            s.health=hp;
            s.inventory[0]=Some(Item::new("stone_axe",1));
            s.inventory[40]=Some(Item::new("shield",1));
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            s.entities.push(pressure_mob(41,"zombie",3.5,0.5));
            s.entities.push(pressure_mob(42,"zombie",second,1.5));
            let ctrl=b.mission_escape(&s,&w);
            assert_eq!(b.escaping_pack(&s),expected,"{hp} {second}");
            if expected {assert!(ctrl.is_some());}
        }
    }

    #[test]
    fn pack_commitment_expires_and_does_not_replace_normal_duels() {
        let (mut b,mut s,w)=fixture();
        s.integrated=true;
        s.damage_taken=2.;
        s.health=18.;
        start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
        s.entities.push(pressure_mob(41,"zombie",3.25,0.5));
        b.campaign_escape(&s,&w);
        assert!(!b.escaping_pack(&s));
        s.health=8.;
        b.campaign_escape(&s,&w);
        assert!(b.escaping_pack(&s));
        s.damage_taken=0.;
        s.food=20;
        s.health=18.;
        s.entities[0].pos.x=11.;
        s.millis+=14_000;
        b.campaign_escape(&s,&w);
        assert!(b.escaping_pack(&s));
        s.millis+=1500;
        assert!(b.campaign_escape(&s,&w).is_none());
        assert!(!b.escaping_pack(&s));
    }

    #[test]
    fn wounded_scout_keeps_mixed_spider_contact_before_a_second_berry() {
        let (mut b, mut s, w) = fixture();
        s.integrated = true;
        start(&mut b, &s, &w, goal("credits").with("freshWorld", true));
        s.health = 14.5;
        s.food = 16;
        s.inventory[0] = Some(Item::new("sweet_berries", 4));
        s.entities.push(pressure_mob(71, "spider", 3.5, 0.5));
        s.entities.push(pressure_mob(72, "skeleton", 12.5, 0.5));
        assert!(b.campaign_escape(&s, &w).is_some());
        let deadline = b.campaign.as_ref().unwrap().melee_runner.unwrap().1;
        s.millis += 2000;
        b.campaign_escape(&s, &w);
        assert_eq!(b.campaign.as_ref().unwrap().melee_runner, Some((71, deadline)));
        s.entities.pop();
        s.millis += 6000;
        s.entities[0].pos.x = 14.25;
        s.food = 17;
        assert!(b.campaign_escape(&s, &w).is_some());
        let route = &b.campaign.as_ref().unwrap().evade;
        assert!(matches!(&route.goal, Some(Goal::RunAway { from, distance: 16. })
            if from == &[s.entities[0].pos.block()]));
        assert!(!route.settings.allow_place && !route.settings.allow_break
            && !route.settings.allow_water && route.settings.max_fall == 1);
        assert!(b.eating.is_none());
        s.food = 19;
        s.millis += 100;
        assert!(b.campaign_escape(&s, &w).is_some());
        s.entities[0].id = 99;
        assert!(b.campaign_escape(&s, &w).is_none());
        assert!(!b.campaign.as_ref().unwrap().evade.active());
    }

    #[test]
    fn hungry_runner_opens_a_meal_gap_from_a_group_of_zombies() {
        let (mut b, mut s, w) = fixture();
        s.integrated = true;
        start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
        s.health = 12.72;
        s.food = 15;
        s.inventory[0] = Some(Item::new("cooked_porkchop", 1));
        b.note_workshop_damage(&s);
        s.entities.push(pressure_mob(42,"zombie",6.5,0.5));
        s.entities.push(pressure_mob(43,"zombie",7.5,1.5));
        assert!(b.campaign_escape(&s,&w).is_some());
        assert!(matches!(&b.campaign.as_ref().unwrap().evade.goal,
            Some(Goal::RunAway { from, distance: 16. }) if from.len()==2));
        s.entities.reverse();
        s.millis += 1300;
        s.pos.x -= 5.;
        assert!(b.campaign_escape(&s,&w).is_some());
        assert_eq!(b.campaign.as_ref().unwrap().melee_runner.unwrap().0, 42);
    }

    #[test]
    fn wounded_survivor_keeps_a_gap_from_the_same_visible_zombie_until_safe_to_forage() {
        let (mut b, mut s, w) = fixture();
        start(&mut b,&s,&w,goal("credits"));
        s.health = 5.4;
        s.food = 15;
        b.note_workshop_damage(&s);
        s.entities.push(pressure_mob(42,"zombie",6.5,0.5));
        assert!(b.campaign_escape(&s,&w).is_some());
        let route = &b.campaign.as_ref().unwrap().evade;
        assert!(matches!(route.goal, Some(Goal::RunAway { distance: 16., .. })));
        assert!(route.settings.allow_sprint && !route.settings.allow_break
            && !route.settings.allow_place && !route.settings.allow_water
            && !route.settings.allow_parkour && route.settings.max_fall == 1);
        // A nine-block goal would already have released control here.
        s.millis += 1300;
        s.pos.x = -5.5;
        s.entities[0].pos.x = 2.5;
        assert!(b.campaign_escape(&s,&w).is_some());
        assert!(matches!(&b.campaign.as_ref().unwrap().evade.goal,
            Some(Goal::RunAway { from, distance: 16. }) if from == &[s.entities[0].pos.block()]));
        s.millis += 1300;
        s.pos.x = -13.5;
        s.entities[0].pos.x = -0.5;
        assert!(b.campaign_escape(&s,&w).is_some());
        s.millis += 1400;
        s.pos.x = -20.5;
        s.entities[0].pos.x = -4.5;
        assert!(b.campaign_escape(&s,&w).is_none());
        s.millis += 2000;
        assert!(!b.campaign_work_unsafe(&s));
    }

    #[test]
    fn extended_melee_escape_is_bounded_and_cannot_chain_onto_unrelated_mobs() {
        for case in ["other","wall","timeout","hungry","archer"] {
            let (mut b, mut s, mut w) = fixture();
            start(&mut b,&s,&w,goal("credits"));
            s.health = 6.;
            s.entities.push(pressure_mob(11,"husk",4.5,0.5));
            assert!(b.campaign_escape(&s,&w).is_some());
            s.millis += if case == "archer" { 100 } else { 3000 };
            s.entities[0].pos.x = 10.5;
            match case {
                "other" => s.entities[0].id = 12,
                "wall" => w.set(s.feet().offset(3,1,0),"stone"),
                "timeout" => s.millis += 7100,
                "hungry" => s.food = 6,
                _ => s.entities.push(pressure_mob(12,"skeleton",0.5,12.5)),
            }
            if case == "archer" {
                assert!(b.campaign_escape(&s,&w).is_some());
                assert!(matches!(&b.campaign.as_ref().unwrap().evade.goal,
                    Some(Goal::RunAway { from, distance: 28. }) if from == &[s.entities[1].pos.block()]));
            } else {
                assert!(b.campaign_escape(&s,&w).is_none(),"{case}");
                assert!(!b.campaign_work_unsafe(&s),"{case}");
            }
        }
    }

    #[test]
    fn visible_archer_interrupts_scout_before_damage_and_cover_does_not_resume_old_leg() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        b.campaign.as_mut().unwrap().phase = "exploring";
        b.nav.start(Goal::Block(s.feet().offset(15,0,0)), NavSettings::default());
        b.nav_task = Some(NavTask::Goto);
        s.entities.push(pressure_mob(1, "skeleton", 9.5, 0.5));
        assert!(b.mission_escape(&s,&w).is_some());
        assert!(b.nav_task.is_none() && b.nav.goal.is_none());
        let initial = b.campaign.as_ref().unwrap().evade.goal.clone();
        w.set(s.feet().offset(3,1,0), "stone");
        s.millis += 100;
        assert!(b.mission_escape(&s,&w).is_some());
        assert_eq!(b.campaign.as_ref().unwrap().evade.goal, initial);
        s.millis += 2600;
        assert!(b.mission_escape(&s,&w).is_none());
        assert!(!b.campaign_work_unsafe(&s) && b.nav_task.is_none());
    }

    #[test]
    fn first_hit_starts_retreat_and_displaced_shooter_refreshes_at_bounded_rate() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        s.entities.push(pressure_mob(1, "skeleton", 13.5, 0.5));
        assert!(b.mission_escape(&s,&w).is_none());
        s.health = 16.64;
        s.damage_taken = 3.36;
        assert!(b.mission_escape(&s,&w).is_some());
        let initial = b.campaign.as_ref().unwrap().evade.goal.clone();
        s.damage_taken = 0.;
        s.entities[0].pos = Vec3::new(8.5,64.,0.5);
        s.millis += 500;
        assert!(b.mission_escape(&s,&w).is_some());
        assert_eq!(b.campaign.as_ref().unwrap().evade.goal, initial);
        s.millis += 800;
        assert!(b.mission_escape(&s,&w).is_some());
        assert!(matches!(&b.campaign.as_ref().unwrap().evade.goal,
            Some(Goal::RunAway{from,distance}) if from == &[s.entities[0].pos.block()] && *distance > 19.));
    }

    #[test]
    fn pursuit_refreshes_at_old_endpoint_and_reacquires_only_visible_recent_archers() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        s.entities.push(pressure_mob(1, "skeleton", 9.5, 0.5));
        assert!(b.mission_escape(&s, &w).is_some());
        // Chase across level ground. The shooter closes during each leg.
        for (x, archer, elapsed) in [
            (-5.5, 8.5, 1100), (-11.5, 6.5, 1100), (-17.5, 4.5, 1100), (-20.5, 2.5, 550),
        ] {
            s.millis += elapsed;
            s.pos.x = x;
            s.entities[0].pos.x = archer;
            assert!(b.mission_escape(&s, &w).is_some());
        }
        // The previous goal is 28 blocks from x=4.5. Reaching it before
        // the next scheduled refresh must not release the controls.
        s.millis += 550;
        s.pos.x = -23.5;
        s.entities[0].pos.x = -0.5;
        assert!(s.millis < b.campaign.as_ref().unwrap().retry_evade);
        assert!(b.mission_escape(&s, &w).is_some());
        assert!(matches!(&b.campaign.as_ref().unwrap().evade.goal,
            Some(Goal::RunAway { from, .. }) if from == &[s.entities[0].pos.block()]));
        s.pos.x = -26.5;
        s.millis += 550;
        assert!(b.mission_escape(&s, &w).is_none());
        assert!(b.campaign.as_ref().unwrap().evade.goal.is_none());
        s.entities[0] = pressure_mob(2, "skeleton", -7.5, 0.5);
        assert!(b.mission_escape(&s, &w).is_none());
        s.entities[0].id = 1;
        let wall = s.feet().offset(3, 1, 0);
        w.set(wall, "stone");
        assert!(b.mission_escape(&s, &w).is_none());
        w.set(wall, "air");
        assert!(b.mission_escape(&s, &w).is_some());
        s.entities.clear();
        assert!(b.mission_escape(&s, &w).is_none());
        s.millis += 4100;
        s.entities.push(pressure_mob(1, "skeleton", -7.5, 0.5));
        assert!(b.mission_escape(&s, &w).is_none());
    }

    #[test]
    fn ranged_retreat_flanks_at_a_wall_instead_of_crossing_the_firing_lane() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        // The only complete 28-block endpoint lies beyond the archers.
        // Each side aisle still allows substantial safe partial progress.
        for y in 64..=66 {
            for z in -10..=10 { w.set(BlockPos::new(-1, y, z), "glass"); }
            for x in 0..=50 {
                for z in [-10, 10] { w.set(BlockPos::new(x, y, z), "glass"); }
            }
        }
        s.entities = vec![pressure_mob(1, "skeleton", 18.5, -0.5),
                          pressure_mob(2, "skeleton", 18.5, 1.5)];
        b.campaign.as_mut().unwrap().pursuers = vec![(1, 4000), (2, 4000)];
        assert!(b.mission_escape(&s, &w).is_some());
        let route = &b.campaign.as_ref().unwrap().evade;
        assert!(!route.segment_complete);
        assert!(route.moves.last().is_some_and(|m| m.to.z.abs() >= 5));
        for step in &route.moves {
            assert!(step.breaks.is_empty() && step.place.is_none());
            for e in &s.entities {
                assert!(step.to.dist_sqr(e.pos.block()) >= 17 * 17, "{step:?}");
            }
        }
    }

    #[test]
    fn hungry_pillager_escape_takes_dry_cover_then_rechecks_before_each_bite() {
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.food=6;
            s.inventory[4]=Some(Item::new("cooked_mutton",2));
            let f=s.feet();
            let at=|forward,side| f.offset(dx*forward+dz*side,0,dz*forward-dx*side);
            let archer=at(-9,0).bottom_center();
            s.entities.push(pressure_mob(1,"pillager",archer.x,archer.z));
            for i in 6..=7 {
                for j in -1..=1 {
                    w.set(at(i,j),"stone");
                    w.set(at(i,j).up(),"stone");
                }
            }
            let stage=goal("credits").with("freshWorld",true).with("allowBreak",false)
                .with("allowPlace",false);
            start(&mut b,&s,&w,stage);
            assert!(b.campaign_escape(&s,&w).is_some());
            let nav=&b.campaign.as_ref().unwrap().evade;
            let Some(Goal::Block(p))=nav.goal.clone() else {panic!("no cover: {:?}",nav.goal)};
            assert!(!nav.settings.allow_break && !nav.settings.allow_place && !nav.settings.allow_sprint);
            assert!(nav.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
            assert!(b.eating.is_none());
            s.pos=p.bottom_center();
            s.millis+=1500;
            assert!(protected_gap(&w,s.pos,s.entities[0].eye()));
            b.campaign_escape(&s,&w);
            assert!(b.eating.is_some());
            assert!(!b.campaign.as_ref().unwrap().evade.active());
            // The pursuer comes around the wall. A running eating task
            // cannot own the controls in the uncovered lane.
            s.entities[0].pos=at(9,6).bottom_center();
            s.millis+=50;
            let controls=b.campaign_escape(&s,&w).unwrap();
            assert!(!controls.use_hold && b.campaign.as_ref().unwrap().evade.active());
        }
    }

    #[test]
    fn fed_scout_leaves_cover_along_the_wall_shadow_instead_of_crossing_fire() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.food=16;
            let f=s.feet();
            let at=|a,b| f.offset(dx*a+dz*b,0,dz*a-dx*b);
            let shooter=at(-13,-1).bottom_center();
            s.entities.push(pressure_mob(71,"pillager",shooter.x,shooter.z));
            for a in -2..=-1 {
                for side in -2..=0 {
                    for h in 0..=2 { w.set(at(a,side).offset(0,h,0),"stone"); }
                }
            }
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            let c=b.campaign.as_mut().unwrap();
            c.pillager_gap=Some((71,s.millis+600));
            c.phase="exploring";
            c.last=Json::obj().with("strategy","change_bearing");
            b.nav_task=Some(NavTask::Goto);
            b.nav.start(Goal::Block(at(0,10)),NavSettings::default());
            assert!(b.campaign_escape(&s,&w).is_none());
            assert_eq!(b.campaign.as_ref().unwrap().last.s("strategy"),Some("sheltered_survey"));
            assert!(b.nav.moves.len()>=6);
            assert!(b.nav.moves.iter().all(|m| m.to==at((m.to.x-f.x)*dx+(m.to.z-f.z)*dz,0)
                && m.breaks.is_empty() && m.place.is_none() && m.sprint));
            assert!(b.campaign.as_ref().unwrap().pillager_gap.is_none());
        }
    }

    #[test]
    fn shelter_departure_rejects_water_and_a_missing_wall() {
        let (_,s,mut w)=fixture();
        let e=pressure_mob(1,"pillager",13.5,0.5);
        assert!(sheltered_survey(&s,&w,&e).is_none());
        let f=s.feet();
        for z in -8..=8 {
            w.set(f.offset(1,0,z),"stone");
            w.set(f.offset(1,1,z),"stone");
            w.set(f.offset(-3,0,z),"water");
        }
        assert!(sheltered_survey(&s,&w,&e).is_none());
    }

    #[test]
    fn pillager_cover_needs_two_solid_layers_and_an_escape_around_the_wall() {
        let (_,mut s,mut w)=fixture();
        let e=pressure_mob(1,"pillager",9.5,0.5);
        let p=s.feet().offset(-5,0,0);
        for z in -18..=18 { w.set(p.offset(1,0,z),"stone"); }
        assert!(!protected_gap(&w,p.bottom_center(),e.eye()));
        for z in -18..=18 { w.set(p.offset(1,1,z),"stone"); }
        assert!(protected_gap(&w,p.bottom_center(),e.eye()));
        assert!(pillager_cover(&s,&w,&e).is_none());
        s.pos=p.bottom_center();
        w.set(p.offset(1,1,0),"air");
        assert!(!protected_gap(&w,s.pos,e.eye()));
    }

    #[test]
    fn pillager_meal_requires_the_full_open_margin_or_confirmed_cover() {
        for (distance,expected) in [(20.,false),(22.,true)] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            s.food=10;
            s.inventory[4]=Some(Item::new("cooked_mutton",2));
            s.entities.push(pressure_mob(1,"pillager",9.5,0.5));
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            assert!(b.campaign_escape(&s,&w).is_some());
            s.millis+=1500;
            s.entities[0].pos.x=s.pos.x+distance;
            b.campaign_escape(&s,&w);
            assert_eq!(b.eating.is_some(),expected);
            assert_eq!(b.campaign.as_ref().unwrap().evade.active(),!expected);
        }
    }

    #[test]
    fn mixed_mobs_trigger_dry_retreat_even_between_scout_missions() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        s.health = 16.64;
        s.damage_taken = 3.36;
        s.entities = vec![pressure_mob(1, "zombie", 7.35, 0.5), pressure_mob(2, "skeleton", 0.5, -8.79)];
        assert!(b.mission.is_none());
        let controls = b.mission_escape(&s, &w).unwrap();
        assert!(!controls.attack_click && !controls.attack_hold && !controls.use_click);
        let route = &b.campaign.as_ref().unwrap().evade;
        assert!(matches!(&route.goal, Some(Goal::RunAway { from, distance }) if from.len() == 2 && *distance > 16.));
        assert!(!route.settings.allow_break && !route.settings.allow_place && !route.settings.allow_water
                && !route.settings.allow_parkour && route.settings.max_fall == 1);
        assert!(b.combat.order.is_none());
        assert_eq!(b.campaign_status(&s).s("phase"), Some("evading_mobs"));
    }

    #[test]
    fn distant_draw_blocks_new_work_and_interrupts_an_open_furnace_before_damage() {
        for (drawing, covered) in [(true, false), (false, false), (true, true)] {
            let (mut b, mut s, mut w) = fixture();
            s.inventory[0] = Some(Item::new("raw_iron", 4));
            s.inventory[1] = Some(Item::new("furnace", 1));
            s.inventory[2] = Some(Item::new("spruce_planks", 1));
            let args = goal("iron").with("freshWorld", true);
            start(&mut b, &s, &w, args.clone());
            b.mission_start(&args, &s, &w);
            let mut shooter = pressure_mob(1, "skeleton", 14.5, 0.5);
            shooter.using_item = Some(drawing);
            s.entities.push(shooter);
            let cover = s.feet().offset(3, 1, 0);
            if covered { w.set(cover, "stone"); }
            // Simulate a new observation between escape arbitration and dispatch.
            b.mission_tick(&s, &w);
            if drawing && !covered {
                assert_eq!(b.mission_status().s("phase"), Some("recovering"));
                assert!(b.jobs.running().is_none());
                assert!(b.mission_escape(&s, &w).is_some());
                assert!(b.campaign_work_unsafe(&s));
            } else {
                assert_eq!(b.mission_status().s("phase"), Some("smelting"));
                b.workshop.observe_threat(&s, &w);
                assert!(!b.workshop.emergency(&s));
                w.set(cover, "air");
                s.entities[0].using_item = Some(true);
                b.workshop.observe_threat(&s, &w);
                assert!(b.workshop.emergency(&s));
            }
        }
    }

    #[test]
    fn critical_health_and_visible_skeleton_delay_smelting_until_quiet() {
        let (mut b, mut s, w) = fixture();
        s.health = 0.81;
        s.inventory[0] = Some(Item::new("raw_iron", 4));
        s.inventory[1] = Some(Item::new("furnace", 1));
        s.inventory[2] = Some(Item::new("spruce_planks", 1));
        let args = goal("iron").with("freshWorld", true);
        start(&mut b, &s, &w, args.clone());
        b.mission_start(&args, &s, &w);
        s.entities.push(pressure_mob(1, "skeleton", 9.14, 0.5));
        assert!(b.mission_escape(&s, &w).is_some());
        s.entities.clear();
        s.millis += 500;
        assert!(b.mission_escape(&s, &w).is_none());
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("recovering"));
        assert!(b.jobs.running().is_none());
        s.millis += 6000;
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("smelting"));
    }

    #[test]
    fn occluded_or_player_contacts_cannot_trigger_campaign_retreat() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        s.health = 4.;
        s.entities.push(pressure_mob(1, "skeleton", 9.14, 0.5));
        s.entities[0].is_player = true;
        assert!(b.mission_escape(&s, &w).is_none());
        s.entities[0].is_player = false;
        s.entities[0].kind = "minecraft:player".into();
        assert!(b.mission_escape(&s, &w).is_none());
        s.entities[0].kind = "minecraft:skeleton".into();
        w.set(s.feet().offset(3,1,0), "stone");
        assert!(b.mission_escape(&s, &w).is_none());
        assert!(!b.campaign_work_unsafe(&s));
    }

    fn spent_gravel_survey() -> (Brain, Campaign, Snapshot, GridWorld, Json) {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true);
        s.integrated = true;
        for (i,id) in ["bucket","water_bucket","iron_ingot"].into_iter().enumerate() {
            s.inventory[i] = Some(Item::new(id,1));
        }
        s.recipes = vec![crate::snapshot::RecipeInfo {
            id:"minecraft:flint_and_steel".into(), result:"minecraft:flint_and_steel".into(),
            result_count:1, width:0, height:0,
            ingredients:vec![vec!["minecraft:iron_ingot".into()], vec!["minecraft:flint".into()]],
        }].into();
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj(); // scout annotates the current mission result.
        c.lake_legs = Campaign::DEFAULT_LAKE_LEGS;
        (b,c,s,w,stage)
    }

    #[test]
    fn spent_survey_approaches_one_verified_bank_before_a_blind_shaft() {
        for (dx, dz, id) in [(1,0,"iron_ore"),(-1,0,"diamond_ore"),(0,1,"obsidian"),(0,-1,"iron_ore")] {
            let (mut b, mut c, mut s, mut w, stage) = spent_gravel_survey();
            s.inventory[3] = Some(Item::new("stone_pickaxe", 1));
            s.block_reach = 4.5;
            let bank = s.feet().offset(dx*5, -1, dz*5);
            w.set(bank, "gravel");
            w.set(bank.down(), "stone");
            let hint = Json::obj().with("kind", "scout").with("lookFor", vec![id])
                .with("nearbyMatches", 0).with("ignitionBanks", vec![bank.arr()]);
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.s("strategy"), Some("approach_ignition"), "{}", c.last);
            assert_eq!(c.last.get("ignitionBank"), Some(&Json::from(bank.arr())));
            assert_eq!(b.nav.moves.last().unwrap().to, bank.offset(-dx, 1, -dz));
            assert!(b.nav.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
            assert_eq!(c.lake_legs, Campaign::DEFAULT_LAKE_LEGS);
            assert!(!c.lake_rearmed && !c.ignition_recycled && !c.ignition_crafted);
            // Even if the walk was interrupted at the start, the blind
            // scout must resume rather than repeatedly approaching gravel.
            b.nav.stop();
            b.nav_task = None;
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_ne!(c.last.s("strategy"), Some("approach_ignition"));
        }
    }

    #[test]
    fn missing_unsafe_or_unfunded_ignition_never_blocks_ore_scouts() {
        for case in ["barren", "wet", "ore", "unfunded", "occupied", "custom", "recent"] {
            let (mut b, mut c, mut s, mut w, mut stage) = spent_gravel_survey();
            s.inventory[3] = Some(Item::new("stone_pickaxe", 1));
            s.block_reach = 4.5;
            let bank = s.feet().offset(4, -1, 0);
            if case != "barren" {
                w.set(bank, "gravel");
                w.set(bank.down(), "stone");
            }
            match case {
                "wet" => w.set(bank.offset(1, 0, 0), "water"),
                "unfunded" => s.inventory[2] = None,
                "occupied" => s.inventory[4] = Some(Item::new("gravel", 1)),
                "custom" => stage.set("lakeSearchLegs", 48),
                "recent" => {
                    b.events.push("mission_step_started", s.millis, Json::obj().with("ignitionReserve", true));
                }
                _ => {}
            }
            let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["iron_ore"])
                .with("ignitionBanks", vec![bank.arr()])
                .with("nearbyMatches", if case == "ore" { 1 } else { 0 });
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert!(!c.ignition_approached && !c.lake_rearmed, "{case}: {}", c.last);
            assert_ne!(c.last.s("strategy"), Some("approach_ignition"), "{case}");
            if case == "barren" {
                assert!(b.nav_task.is_some(), "{}", c.last);
            }
        }
    }

    #[test]
    fn local_gravel_stall_recycles_after_safe_departure_without_erasing_the_stall() {
        let (mut b,mut c,mut s,mut w,stage) = spent_gravel_survey();
        s.inventory[3] = Some(Item::new("gravel",3));
        c.lake_legs = 26;
        c.lake_recovery.origin = Some(s.feet());
        c.lake_recovery.retries = LakeRecovery::LIMIT;
        c.lake_recovery.stalled_kit = Some(LakeKit::observed(&s));
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        s.pos.x += 8.;
        w.set(s.feet().up().up(), "stone");
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        w.set(s.feet().up().up(), "air");
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage.clone().with("lakeSearchLegs",48)));
        assert!(b.finish_ignition(&mut c,&s,&w,&stage));
        c.gravel = Default::default();
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        assert!(!c.survey_lakes(&stage) && !c.lake_rearmed);
        s.inventory[3] = Some(Item::new("flint",1));
        assert!(b.finish_ignition(&mut c,&s,&w,&stage));
        c.retry_lake_after_progress(&s,&w,&stage);
        assert!(!c.survey_lakes(&stage));
        s.inventory[3] = Some(Item::new("flint_and_steel",1));
        c.retry_lake_after_progress(&s,&w,&stage);
        assert!(c.survey_lakes(&stage) && c.lake_rearmed);
        assert_eq!(c.lake_legs,26);
    }

    #[test]
    fn exhausted_gravel_search_needs_real_drops_before_unlocking_lava() {
        let (mut b,mut c,mut s,w,stage) = spent_gravel_survey();
        assert!(b.funded_ignition(&c,&s,&w,&stage));
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        s.inventory[3] = Some(Item::new("gravel",1));
        c.awaiting = true;
        b.mission_result = Json::obj().with("phase","needs_assistance").with("next",
            Json::obj().with("kind","finish_ignition").with("recoverIgnition",true));
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert_eq!(c.phase,"replanning");
        assert!(!c.awaiting && b.nav_task.is_none() && !c.gravel.active());
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert!(c.gravel.active() && c.ignition_recycled);
        assert!(!c.survey_lakes(&stage));
        c.gravel = Default::default();
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        s.inventory[3] = Some(Item::new("flint",1));
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert!(b.workshop.busy() && c.ignition_crafted);
        assert_eq!(c.phase,"crafting_ignition");
        c.observe_lava_supplies(&s,&stage);
        assert!(!c.survey_lakes(&stage));
        s.inventory[2] = None;
        s.inventory[3] = Some(Item::new("flint_and_steel",1));
        c.observe_lava_supplies(&s,&stage);
        assert!(c.survey_lakes(&stage));
        assert_eq!((c.lake_legs,c.lava_start),(48,Some(48)));
    }

    #[test]
    fn late_iron_or_flint_hands_off_once_without_renewing_gravel_or_lava() {
        for first in ["flint", "gravel", "iron_ingot"] {
            let (mut b,mut c,mut s,w,stage) = spent_gravel_survey();
            s.inventory[2] = Some(Item::new(first,1));
            s.inventory[4] = Some(Item::new("iron_pickaxe",1));
            s.inventory[5] = Some(Item::new("bread",4));
            c.ignition_recycled = first == "iron_ingot";
            let arm = |b: &Brain, c: &Campaign, s: &Snapshot| {
                let mut a = stage.clone().with("pinnedGather",true);
                b.watch_ignition(c,s,&mut a);
                a.with("goal","dragon").with("allowBreak",true).with("creditsRun",true)
                    .with("surveyLakes",c.survey_lakes(&stage))
            };
            let handoff = |s: &Snapshot, a: &Json| {
                crate::progression::plan(s,&w,&EventStore::new("qa".into()),a)
                    .get("next").is_some_and(|n| n.s("kind")==Some("finish_ignition"))
            };
            let args = arm(&b,&c,&s);
            assert!(!handoff(&s,&args), "{first}");
            if c.ignition_recycled {
                s.inventory[3] = Some(Item::new("gravel",1));
                assert!(!handoff(&s,&args));
            }
            s.inventory[3] = Some(Item::new(if first=="iron_ingot" {"flint"} else {"iron_ingot"},1));
            assert!(handoff(&s,&args), "{first}");
            assert!(!handoff(&s,&arm(&b,&c,&s)), "unchanged failed attempt");
            assert!(!c.survey_lakes(&stage));
            assert!(b.finish_ignition(&mut c,&s,&w,&stage));
            assert!(!c.survey_lakes(&stage));
            assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
            s.inventory[2] = Some(Item::new("flint_and_steel",1));
            s.inventory[3] = None;
            assert!(handoff(&s,&args), "ready tool should hand off without an ingot");
            c.observe_lava_supplies(&s,&stage);
            assert_eq!((c.lake_legs,c.lava_start),(48,Some(48)));
            c.lake_legs = 95;
            assert!(c.survey_lakes(&stage));
            c.lake_legs = 96;
            c.observe_lava_supplies(&s,&stage);
            assert!(!c.survey_lakes(&stage));
        }
    }

    #[test]
    fn ignition_rescue_respects_explicit_search_caps_hazards_and_inventory() {
        let (mut b,mut c,mut s,w,stage) = spent_gravel_survey();
        for item in ["gravel","flint"] {
            s.inventory[3] = Some(Item::new(item,1));
            for denied in [stage.clone().with("lakeSearchLegs",48),stage.clone().with("allowBreak",false),
                stage.clone().with("surveyLakes",false),stage.clone().with("allowPlace",false),
                stage.clone().with("speedcast",false), stage.clone().with("freshWorld",false)] {
                assert!(!b.finish_ignition(&mut c,&s,&w,&denied));
            }
            for slot in 0..3 {
                let mut missing = s.clone();
                missing.inventory[slot] = None;
                assert!(!b.finish_ignition(&mut c,&missing,&w,&stage));
            }
            s.hurt_time = 4;
            assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
            s.hurt_time = 0;
            assert!(!c.ignition_recycled && !c.ignition_crafted);
        }
        c.ignition_crafted = true;
        assert!(!b.finish_ignition(&mut c,&s,&w,&stage));
        assert!(!b.workshop.busy() && !c.gravel.active());
    }

    #[test]
    fn funded_lava_scout_eats_at_fifteen_and_keeps_the_remaining_search() {
        let (mut b, mut s, w) = fixture();
        s.integrated = true;
        s.food = 16;
        for (slot, (id, n)) in [
            ("stone_pickaxe", 1), ("stone_axe", 1), ("shield", 1), ("iron_chestplate", 1),
            ("bucket", 1), ("water_bucket", 1), ("flint_and_steel", 1), ("cobblestone", 64),
            ("porkchop", 3), ("mutton", 1), ("furnace", 1), ("oak_planks", 1),
        ].into_iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id, n));
        }
        let stage = goal("credits").with("freshWorld", true).with("fastStart", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 18; // previous gravel and water searches
        c.observe_lava_supplies(&s, &stage);
        let plan = |c: &Campaign, s: &Snapshot| {
            let a = stage.clone().with("goal", "dragon").with("pinnedGather", true)
                .with("allowBreak", true).with("creditsRun", true).with("surveyLakes", c.survey_lakes(&stage));
            crate::progression::plan(s, &w, &EventStore::new("qa".into()), &a)
        };
        c.lake_legs += 8;
        assert_eq!(plan(&c, &s).get("next").unwrap().get("lookFor"), Some(&Json::from(vec!["lava"])));
        s.food = 15;
        let meal = plan(&c, &s);
        assert_eq!(meal.s("stage"), Some("food"), "{meal}");
        assert_eq!(meal.get("next").unwrap().s("tool"), Some("player.eat"), "{meal}");
        // One carried porkchop leaves eight nutrition in reserve, with no
        // fuel purchase, extra iron or reset of the search allowance.
        s.inventory[8] = Some(Item::new("porkchop", 2));
        s.food = 18;
        c.observe_lava_supplies(&s, &stage);
        let resume = plan(&c, &s);
        assert_eq!(resume.get("next").unwrap().get("lookFor"), Some(&Json::from(vec!["lava"])), "{resume}");
        assert_eq!((c.lake_legs, c.lava_start), (26, Some(18)));
        c.lake_legs = 65;
        assert!(c.survey_lakes(&stage));
        c.lake_legs = 66;
        c.observe_lava_supplies(&s, &stage);
        assert!(!c.survey_lakes(&stage));
        s.food = 15;
        assert_ne!(plan(&c, &s).get("next").unwrap().b("seekLake"), Some(true));
    }

    #[test]
    fn deep_probe_packs_on_the_first_grounded_snapshot_before_replanning() {
        for strategy in ["deep_lake_probe", "rejoin_lake_probe"] {
            let (mut b, mut s, mut w) = fixture();
            w.ground = -47;
            s.pos.y = -47.;
            s.integrated = true;
            s.inventory[..36].fill(Some(Item::new("stone_pickaxe", 1)));
            s.inventory[9..15].fill(Some(Item::new("cobblestone", 64)));
            s.inventory[15] = Some(Item::new("cobblestone", 13));
            s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
            s.inventory[1] = Some(Item::new("water_bucket", 1));
            s.inventory[2] = Some(Item::new("cooked_beef", 1));
            start(&mut b, &s, &w, goal("credits").with("freshWorld",true).with("discardSurplus",true));
            let mut c = b.campaign.take().unwrap();
            c.phase = "exploring";
            c.last = Json::obj().with("strategy", strategy);
            s.on_ground = false;
            s.pos.y = -46.72;
            s.vel.y = -0.21;
            assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
            assert!(!c.awaiting && b.mission.is_none());
            s.pos.y = -47.;
            s.on_ground = true;
            s.vel.y = 0.;
            s.millis += 100;
            assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
            assert!(c.awaiting);
            assert_eq!(s.count("cobblestone"),397);
            b.mission_tick(&s,&w);
            assert_eq!(b.mission_status().s("phase"),Some("packing"));
            assert_eq!(b.pending_inventory.pop_front(),Some(InvOp::Throw { index:9, all:true }));
            s.millis += 100;
            b.mission_tick(&s,&w);
            assert_eq!(b.mission_status().s("phase"),Some("packing"),"no receipt yet");
            s.inventory[9] = None;
            s.millis += 50;
            b.mission_tick(&s,&w);
            assert_ne!(b.mission_status().s("phase"),Some("packing"));
            assert!(b.pending_inventory.is_empty());
        }
    }

    #[test]
    fn shallow_ore_pocket_packs_uphill_before_mining_the_last_tread() {
        let (mut b, mut s, mut w) = fixture();
        s.pos.y = 60.;
        s.integrated = true;
        w.ground = 70;
        for d in 0..=2 {
            for h in 0..3 { w.set(s.feet().offset(0, d + h, d), "air"); }
        }
        s.inventory[..35].fill(Some(Item::new("stone_pickaxe", 1)));
        s.inventory[0] = Some(Item::new("diamond_pickaxe", 1));
        s.inventory[1] = Some(Item::new("water_bucket", 1));
        s.inventory[2] = Some(Item::new("cooked_beef", 1));
        s.inventory[9..12].fill(Some(Item::new("cobblestone", 64)));
        s.inventory[12..15].fill(Some(Item::new("cobbled_deepslate", 64)));
        s.inventory[15] = Some(Item::new("cobbled_deepslate", 1));
        s.inventory[35] = None;
        start(&mut b, &s, &w, goal("credits").with("freshWorld",true).with("discardSurplus",true));
        let mut c = b.campaign.take().unwrap();
        c.phase = "exploring";
        c.last = Json::obj().with("strategy","stone_stair");
        s.pos.y = 60.92;
        s.vel.y = -0.08;
        // Ground can lag one tick as the player starts to fall.
        assert!(c.settling_bank(&s, &w));
        s.on_ground = false;
        s.pos.y = 60.77;
        assert!(c.settling_bank(&s, &w));
        s.on_ground = true;
        s.pos.y = 60.;
        s.millis += 200;
        assert_eq!(b.campaign_plan(&mut c, &s, &w), None);
        b.mission_tick(&s, &w);
        assert_eq!(b.mission_status().s("phase"), Some("packing"));
        assert!(b.pending_inventory.is_empty());
        assert!(b.pending_look.is_some_and(|(_, pitch)| pitch < -30.));
    }

    #[test]
    fn full_iron_descent_waits_for_ground_before_packing() {
        for strategy in ["shaft_down","stone_stair"] {
            let (mut b,mut s,mut w) = fixture();
            w.ground = -17;
            s.pos.y = -17.;
            s.integrated = true;
            s.inventory[..36].fill(Some(Item::new("stone_pickaxe",1)));
            s.inventory[0] = Some(Item::new("iron_pickaxe",1));
            s.inventory[1] = Some(Item::new("water_bucket",1));
            s.inventory[9..13].fill(Some(Item::new("cobblestone",64)));
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true).with("discardSurplus",true));
            let mut c = b.campaign.take().unwrap();
            c.phase = "exploring";
            c.last = Json::obj().with("strategy",strategy);
            s.pos.y = -16.8;
            s.vel.y = -0.2;
            s.on_ground = false;
            assert!(c.settling_bank(&s,&w));
            s.millis += 351;
            assert!(!c.settling_bank(&s,&w));
            s.on_ground = true;
            s.pos.y = -17.;
            assert!(!c.settling_bank(&s,&w));
        }
    }

    #[test]
    fn water_scout_on_a_verified_bank_replans_without_spending_another_leg() {
        let (mut b, mut s, mut w) = fixture();
        s.integrated = true;
        s.inventory[0] = Some(Item::new("bucket", 2));
        for x in 1..=5 {
            for z in -2..=2 {
                w.set(s.feet().offset(x,-1,z), "water");
            }
        }
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b,&s,&w,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let hint = Json::obj().with("kind","scout").with("seekLake",true).with("lookFor",vec!["water"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"),Some("settle_for_water"),"{}",c.last);
        assert_eq!(c.next, s.millis + 250);
        assert!(b.nav_task.is_none() && c.lake_legs == 0);
    }

    #[test]
    fn downhill_bank_handoff_waits_only_for_a_safe_bounded_landing() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
        let mut c = b.campaign.take().unwrap();
        c.phase = "exploring";
        c.last = Json::obj().with("strategy","approach_bank");
        s.on_ground = false;
        s.pos.y = 64.28;
        s.vel.y = -0.21;
        let attempts = c.attempts;
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert!(!c.awaiting && c.attempts == attempts);
        s.millis += 100;
        assert!(c.settling_bank(&s,&w));
        s.hurt_time = 5;
        assert!(!c.settling_bank(&s,&w));
        s.hurt_time = 0;
        w.set(s.feet().down(),"lava");
        assert!(!c.settling_bank(&s,&w));
        w.set(s.feet().down(),"stone");
        s.millis += 250;
        assert!(!c.settling_bank(&s,&w));
        c.last = Json::obj().with("strategy","approach_bank");
        assert!(c.settling_bank(&s,&w));
        s.pos.y = 64.;
        s.on_ground = true;
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert!(c.awaiting && c.attempts == attempts + 1);
    }

    #[test]
    fn repeated_funded_walks_yield_without_billing_another_leg_or_vetoing_a_bank() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true);
        for (slot, id) in ["bucket", "water_bucket", "flint_and_steel"].into_iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id, 1));
        }
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 12;
        c.observe_lava_supplies(&s, &stage);
        for p in (1..=10).map(|i| BlockPos::new(i*16, 64, 0))
            .chain((3..=5).rev().map(|i| BlockPos::new(i*16, 64, 18)))
        {
            c.lake_recovery.revisit(s.feet(), &s);
            assert!(c.charge_lake_leg(&s, &stage, true, "surface_forage", &Goal::Block(p)));
            s.pos = p.bottom_center();
            c.lava_survey.finish(Some(p));
        }
        let candidate = Goal::Block(BlockPos::new(32, 64, 18));
        c.lake_recovery.revisit(s.feet(), &s);
        assert!(c.charge_lake_leg(&s, &stage, true, "approach_bank", &candidate));
        assert!(c.survey_lakes(&stage));
        // Failed approach, then another stance. The next *blind* leg
        // over spent terrain should fall through to normal progression.
        s.pos.x -= 4.;
        c.lake_recovery.revisit(s.feet(), &s);
        assert!(!c.charge_lake_leg(&s, &stage, true, "surface_forage", &candidate));
        assert!(!c.survey_lakes(&stage));
        assert!(c.survey_budget_available(&stage));
        assert_eq!((c.lava_start, c.lake_legs), (Some(12), 26));
        c.observe_lava_supplies(&s, &stage);
        assert!(!c.survey_lakes(&stage));
        c.reset_stage_routes();
        assert!(c.survey_lakes(&stage));
        assert_eq!((c.lava_start, c.lake_legs), (Some(12), 26));
    }

    #[test]
    fn lake_budget_counts_distinct_searches_but_not_interrupted_foraging() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("lakeSearchLegs", 2);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        let water = Json::obj()
            .with("kind", "scout")
            .with("seekLake", true)
            .with("lookFor", vec!["water"]);
        c.last = Json::obj();
        b.scout(&mut c, &s, &w, &stage, &water);
        assert_eq!(c.last.s("strategy"), Some("surface_forage"));
        assert_eq!(c.lake_legs, 1);
        for _ in 0..3 {
            b.scout(&mut c, &s, &w, &stage, &water);
        }
        assert_eq!(c.lake_legs, 1);
        assert_eq!(c.lake_recovery.retries, 3);
        let food = water.clone().with("kind", "forage");
        for _ in 0..10 {
            b.scout(&mut c, &s, &w, &stage, &food);
        }
        assert_eq!(c.lake_recovery.retries, 3);
        assert_eq!(c.lake_legs, 1);
        assert!(c.survey_lakes(&stage));
        s.pos.x += 10.;
        b.scout(&mut c, &s, &w, &stage, &water);
        assert_eq!(c.lake_legs, 2);
        assert_eq!(c.lake_recovery.retries, 0);
        assert!(!c.survey_lakes(&stage));
    }

    #[test]
    fn mountain_gravel_scout_can_descend_the_littered_ridge_without_astar() {
        // Series 25, local floor heights above the low edge. A..G
        // encode heights 0..6 under leaf litter. Omit unverified cells.
        let rows = [
            "10000........", "11110000.....", "B11111111000.", "222222C11100.",
            "3DD333D2C1100", "4E444443DDC10", "FF5F5F5EEXDDC", "FFF5544EDDCC.",
            "5F55444D220..", "FF5544321....", "GFFEE3C0.....", "655E320......",
            "6F4321.......",
        ];
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            s.pos.y = 140.;
            s.integrated = true;
            let origin = s.feet();
            for (z, row) in rows.iter().enumerate() {
                for (x, code) in row.bytes().enumerate() {
                    if matches!(code, b'.' | b'X') { continue; }
                    let litter = code.is_ascii_uppercase();
                    let y = i32::from(code - if litter { b'A' } else { b'0' }) - 6;
                    let (x,z) = (x as i32 - 6, z as i32 - 6);
                    let p = origin.offset(x*dx-z*dz, y, z*dx+x*dz);
                    w.set(p,"grass_block");
                    w.set(p.down(),"dirt");
                    w.set(p.down().down(),"stone");
                    if litter { w.set(p.up(),"leaf_litter[facing=south,segment_amount=1]"); }
                }
            }
            let stage = goal("credits").with("freshWorld",true);
            let hint = Json::obj().with("kind","scout").with("seekLake",true)
                .with("forFlint",true).with("lookFor",vec!["gravel"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            crate::path::with_tick_budget(std::time::Duration::ZERO,
                || b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("survey_gravel_valley"),"{}",c.last);
            assert_eq!(c.lake_legs,1);
            assert!(b.nav.segment_complete && (2..=6).contains(&b.nav.moves.len()));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place
                && !b.nav.settings.allow_water && !b.nav.settings.allow_parkour);
            for m in &b.nav.moves {
                assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                assert!(m.from.y.abs_diff(m.to.y)<=1);
                let back = match m.kind {
                    crate::path::MoveKind::Descend => crate::path::MoveKind::Ascend,
                    crate::path::MoveKind::Ascend => crate::path::MoveKind::Descend,
                    _ => crate::path::MoveKind::Traverse,
                };
                assert!(return_path::surface_step(&s,&w,m.from,m.to,m.kind).is_some());
                assert!(return_path::surface_step(&s,&w,m.to,m.from,back).is_some());
            }
            let end = b.nav.moves.last().unwrap().to;
            assert!(end.y <= origin.y - 2);
            assert!(c.surface_surveys.iter().any(|&(p,_)| p == end));
        }
    }

    #[test]
    fn equipped_lava_scout_escapes_an_empty_dry_bend_without_restarting_budgets() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w) = fixture();
            let f = s.feet();
            s.integrated = true;
            s.food = 17;
            for (slot,id) in ["water_bucket","bucket","flint_and_steel"].into_iter().enumerate() {
                s.inventory[slot] = Some(Item::new(id,1));
            }
            // A dry peninsula above water, with no visible lava.
            for x in -9..=9 {
                for z in -9..=9 {
                    w.set(f.offset(x,-2,z),"water");
                    w.set(f.offset(x,-1,z),if x*dx+z*dz >= 0 && (x*dz-z*dx).abs() <= 1 {
                        "grass_block"
                    } else { "water" });
                }
            }
            let stage = goal("credits").with("freshWorld",true).with("lakeSearchLegs",22);
            let hint = Json::obj().with("kind","scout").with("seekLake",true).with("lookFor",vec!["lava"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.lava_start = Some(4);
            c.lake_legs = 21;
            c.lava_survey.sample(s.tick,f,true);
            c.last_survey = Some(f);
            c.stationary_surveys = 1;
            for _ in 0..2 { c.lake_recovery.revisit(f,&s); }
            crate::path::with_tick_budget(std::time::Duration::ZERO,||b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("leave_bank_pocket"),"{}",c.last);
            assert_eq!((c.lake_legs,c.lava_start,c.lake_recovery.retries),(22,Some(4),2));
            assert!(!c.survey_lakes(&stage));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert!(b.nav.moves.last().unwrap().to.dist_sqr(f)>=4);
            for m in &b.nav.moves {
                assert!(m.breaks.is_empty() && m.place.is_none());
                assert!(return_path::surface_step(&s,&w,m.from,m.to,m.kind).is_some());
                assert!(return_path::surface_step(&s,&w,m.to,m.from,m.kind).is_some());
            }
            let first=&b.nav.moves[0];
            w.set(first.to.down(),"water");
            assert!(return_path::surface_step(&s,&w,first.from,first.to,first.kind).is_none());
        }
    }

    #[test]
    fn stalled_lake_can_leave_after_an_isolated_shore_threat_clears() {
        let (mut b, mut s, mut w) = fixture();
        s.integrated = true;
        s.food = 18;
        for (slot, id) in ["water_bucket", "bucket", "flint_and_steel"].into_iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id, 1));
        }
        let f = s.feet();
        for x in -10..=10 {
            for z in -10..=10 {
                let floor = if (x,z) == (0,0) { "sand" }
                    else if (7..=9).contains(&x) && z == 0 { "grass_block" }
                    else { "water" };
                w.set(f.offset(x, -1, z), floor);
            }
        }
        let stage = goal("credits").with("freshWorld", true);
        let next = Json::obj().with("kind", "scout").with("seekLake", true).with("lookFor", vec!["lava"]);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        s.entities.push(EntityInfo { id: 91, kind: "minecraft:drowned".into(),
            pos: f.offset(-2,-1,0).bottom_center(), alive: true, hostile: true, ..Default::default() });
        for _ in 0..3 {
            b.scout(&mut c, &s, &w, &stage, &next);
            assert_ne!(c.phase, "island_departure");
            s.tick += 45;
        }
        s.entities.clear();
        b.scout(&mut c, &s, &w, &stage, &next);
        assert_eq!(c.phase, "island_departure", "{}", c.last);
        assert!(c.survey_lakes(&stage));
        assert_eq!(c.lake_legs, 1);
    }

    #[test]
    fn supply_crossing_charges_only_a_lake_search_and_never_renews_its_budget() {
        for lake in [false, true] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
            let f = s.feet();
            for x in [-1, 1, 2, 3, 4, 5, 6] {
                w.set(f.offset(x, -1, 0), "water");
            }
            for x in 7..=9 {
                w.set(f.offset(x, -1, 0), "grass_block");
            }
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.lake_legs = 13;
            assert!(c.survey_crossing(&s, &w, &stage, lake));
            assert_eq!(c.phase, "island_departure");
            assert_eq!(c.lake_legs, if lake { 14 } else { 13 });
            assert_eq!(c.island.report().b("bankVisible"), Some(true));
            assert!(!c.survey_crossing(&s, &w, &stage, lake));
            assert_eq!(c.lake_legs, if lake { 14 } else { 13 });
        }
    }

    #[test]
    fn blocked_cast_bank_still_stops_after_local_retry_limit() {
        let (mut b,mut s,mut w) = fixture();
        s.integrated = true;
        for (slot,id) in ["water_bucket","bucket","flint_and_steel"].into_iter().enumerate() {
            s.inventory[slot] = Some(Item::new(id,1));
        }
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for y in 0..=3 { w.set(s.feet().offset(dx,y,dz),"bedrock"); }
        }
        let stage = goal("credits").with("freshWorld",true);
        let hint = Json::obj().with("kind","scout").with("seekLake",true).with("lookFor",vec!["lava"]);
        start(&mut b,&s,&w,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lava_start = Some(4);
        c.lake_legs = 21;
        for _ in 0..=LakeRecovery::LIMIT {
            c.last = Json::obj();
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_ne!(c.last.s("strategy"),Some("leave_bank_pocket"));
        }
        assert_eq!(c.last.s("strategy"),Some("lake_search_exhausted"));
        assert_eq!((c.lake_legs,c.lava_start),(21,Some(4)));
        assert!(!c.survey_lakes(&stage));
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn stalled_lake_search_leaves_an_open_gravel_pocket_on_foot() {
        // The fresh-world run stalled at this elevation after gathering
        // flint. A narrow pocket may have sky above but no long dry walk.
        let mut sim = soil_lane(5);
        let p = BlockPos::new(0, 58, 0);
        let tread = p.offset(1, 0, 0);
        sim.pos = p.bottom_center();
        sim.world.set(p.down(), "gravel");
        for dy in 0..=7 {
            sim.world.set(p.offset(0, dy, 0), "air");
        }
        sim.world.set(tread, "air");
        sim.world.set(tread.up(), "air");
        let s = sim.snapshot();
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &sim.world, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 37;
        let water = Json::obj()
            .with("kind", "scout")
            .with("seekLake", true)
            .with("lookFor", vec!["water"]);
        for _ in 0..3 {
            c.last = Json::obj();
            b.scout(&mut c, &s, &sim.world, &stage, &water);
        }
        assert_eq!(c.last.s("strategy"), Some("reach_return_step"));
        assert_eq!(b.nav.goal, Some(Goal::Block(tread)));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
        assert_eq!(c.lake_legs, 37);
        assert!(c.survey_lakes(&stage));
    }

    #[test]
    fn water_scout_exits_below_a_recent_crest_instead_of_reversing_the_descent() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.pos.y=94.;
            w.ground=94;
            s.inventory[0]=Some(Item::new("bucket",2));
            let p=s.feet();
            let crest=p.offset(2*dx,2,2*dz);
            w.set(p.offset(dx,0,dz),"stone");
            w.set(crest.down(),"stone");
            w.set(crest.down().down(),"stone");
            let stage=goal("credits").with("freshWorld",true);
            let hint=Json::obj().with("kind","scout").with("seekLake",true).with("lookFor",vec!["water"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.remember_surface(p,s.tick);
            c.remember_surface(crest,s.tick);
            c.last_survey=Some(p);
            c.stationary_surveys=1;
            c.lake_recovery.origin=Some(p);
            c.lake_recovery.retries=1;
            c.last=Json::obj();
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.s("strategy"),Some("leave_bank_pocket"),"{}",c.last);
            let end=b.nav.moves.last().unwrap().to;
            assert!(end.y<=p.y && horizontal_dist_sqr(end,crest)>horizontal_dist_sqr(p,crest));
            assert_eq!(c.lake_legs,1);
            assert!(b.nav.moves.iter().all(|m|m.place.is_none() && m.breaks.is_empty()));
        }
    }

    #[test]
    fn lake_recovery_climbs_from_a_verified_stance_instead_of_swapping_sides() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = soil_lane(5);
            let at = BlockPos::new(0, 59, 0);
            let other = at.offset(dx, 0, dz);
            for p in [at, other] {
                for y in 0..=7 {
                    sim.world.set(p.offset(0, y, 0), "air");
                }
            }
            sim.pos = at.bottom_center();
            let mut s = sim.snapshot();
            // Each end is a valid approach to a rising cut from the other.
            assert_eq!(approach_ascent(&s, &sim.world, 1), Some(other));
            s.pos = other.bottom_center();
            assert_eq!(approach_ascent(&s, &sim.world, 2), Some(at));
            let mut b = Brain::new("qa", "session".into());
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &sim.world, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.lake_legs = 44;
            c.lava_start = Some(18);
            c.lake_recovery.revisit(at, &s);
            c.lake_recovery.revisit(at, &s);
            let lava = Json::obj().with("kind", "scout").with("seekLake", true)
                .with("lookFor", vec!["lava"]);
            b.scout(&mut c, &s, &sim.world, &stage, &lava);
            assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
            assert_eq!(b.nav.moves.len(), 1);
            let m = &b.nav.moves[0];
            assert_eq!(m.from, other);
            assert_eq!(m.to.y, at.y + 1);
            assert!(!m.breaks.is_empty() && !m.breaks.contains(&m.to.down()));
            assert!(!b.nav.settings.allow_water && !b.nav.settings.allow_place);
            assert_eq!((c.lake_legs, c.lava_start, c.lake_recovery.retries), (44, Some(18), 2));

            // If the wall opens before the next check, walk up without
            // retaining permission to dig or placing a support block.
            let step = m.to;
            sim.world.set(step, "air");
            sim.world.set(step.up(), "air");
            b.scout(&mut c, &s, &sim.world, &stage, &lava);
            assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
            assert_eq!(b.nav.goal, Some(Goal::Block(step)));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert_eq!(c.lake_recovery.retries, 3);
        }
    }

    #[test]
    fn enclosed_lake_search_falls_back_without_charging_retries() {
        let (mut b, s, mut w) = fixture();
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for y in 0..=3 {
                w.set(s.feet().offset(x, y, z), "bedrock");
            }
        }
        let stage = goal("credits").with("freshWorld", true).with("allowBreak", false);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 37;
        let water = Json::obj()
            .with("kind", "scout")
            .with("seekLake", true)
            .with("lookFor", vec!["water"]);
        for _ in 0..=LakeRecovery::LIMIT {
            c.last = Json::obj();
            b.scout(&mut c, &s, &w, &stage, &water);
        }
        assert_eq!(c.last.s("strategy"), Some("lake_search_exhausted"));
        assert_eq!(c.lake_legs, 37);
        assert!(!c.survey_lakes(&stage));
        assert!(b.nav_task.is_none());
        // Respawning clears the local trap, not the stage's exploration bill.
        c.reset_stage_routes();
        assert_eq!(c.lake_legs, 37);
        assert!(c.survey_lakes(&stage));
    }

    fn exhaust_local_lake_search(c: &mut Campaign, s: &Snapshot) {
        for _ in 0..=LakeRecovery::LIMIT {
            c.lake_recovery.revisit(s.feet(), s);
        }
        assert_eq!(c.lake_recovery.retries, LakeRecovery::LIMIT);
        assert!(c.lake_recovery.stalled_kit.is_some());
    }

    #[test]
    fn underground_water_stalls_resume_only_on_a_new_dry_landing() {
        let (mut b, mut s, mut w) = fixture();
        let stage = goal("credits").with("freshWorld", true).with("lakeSearchLegs", 3);
        s.integrated = true;
        s.pos.y = 39.;
        for h in 0..=4 { w.set(s.feet().offset(0,h,0), "air"); }
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 2;
        c.last = Json::obj();
        let water = Json::obj().with("kind", "scout").with("seekLake", true)
            .with("lookFor", vec!["water"]);
        for _ in 0..=LakeRecovery::LIMIT { c.lake_recovery.revisit(s.feet(), &s); }
        b.scout(&mut c, &s, &w, &stage, &water);
        assert_eq!(c.last.s("strategy"), Some("lake_exit_blocked"));
        c.lake_recovery.landed_above_trap(&s,&w);
        assert!(!c.survey_lakes(&stage));
        s.pos.y += 2.;
        s.on_ground = false;
        w.set(s.feet().down(),"cobblestone");
        c.lake_recovery.landed_above_trap(&s,&w);
        assert!(!c.survey_lakes(&stage));
        s.on_ground = true;
        s.in_water = true;
        c.lake_recovery.landed_above_trap(&s,&w);
        assert!(!c.survey_lakes(&stage));
        s.in_water = false;
        c.lake_recovery.landed_above_trap(&s,&w);
        assert!(c.survey_lakes(&stage) && !c.lake_rearmed);
        assert_eq!(c.lake_legs, 2);
        assert!(!c.survey_lakes(&stage.with("lakeSearchLegs", 2)));
    }

    #[test]
    fn new_gear_away_from_a_lake_trap_reopens_the_next_mission_once() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits")
            .with("freshWorld", true)
            .with("fastStart", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 7;
        s.inventory[0] = Some(Item::new("bucket", 2));
        s.inventory[1] = Some(Item::new("flint_and_steel", 1));
        s.inventory[2] = Some(Item::new("iron_pickaxe", 1));
        s.inventory[38] = Some(Item::new("iron_chestplate", 1));
        s.inventory[40] = Some(Item::new("shield", 1));
        exhaust_local_lake_search(&mut c, &s);
        assert!(!c.survey_lakes(&stage));
        s.inventory[37] = Some(Item::new("iron_leggings", 1));
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.lake_rearmed);
        s.pos.x += 8.;
        assert_eq!(b.campaign_plan(&mut c, &s, &w), None);
        assert!(c.lake_rearmed && c.survey_lakes(&stage) && c.awaiting);
        assert_eq!((c.lake_legs, c.lava_start), (7, None));
        assert_eq!(c.lake_recovery.retries, 0);
        exhaust_local_lake_search(&mut c, &s);
        s.pos.x += 10.;
        s.inventory[39] = Some(Item::new("iron_helmet", 1));
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.survey_lakes(&stage));
    }

    #[test]
    fn funded_deep_mine_finishes_diamond_survey_before_an_optional_surface_search() {
        let (mut b, mut s, mut w) = fixture();
        s.integrated = true;
        let f = BlockPos::new(0, -42, 0);
        s.pos = f.bottom_center();
        for i in 0..=13 {
            w.set(f.offset(0, i, 0), "air");
        }
        for i in 1..=4 {
            w.set(f.offset(0, -i, 0), "gravel");
        }
        for (slot, id, n) in [
            (0, "water_bucket", 1),
            (1, "bucket", 1),
            (2, "flint_and_steel", 1),
            (3, "iron_pickaxe", 1),
            (4, "acacia_planks", 5),
            (5, "crafting_table", 1),
            (6, "cobblestone", 64),
            (7, "cobbled_deepslate", 64),
            (8, "stone_axe", 1),
            (9, "cooked_porkchop", 2),
            (10, "furnace", 1),
            (36, "iron_boots", 1),
            (37, "iron_leggings", 1),
            (38, "iron_chestplate", 1),
            (39, "iron_helmet", 1),
            (40, "shield", 1),
        ] {
            s.inventory[slot] = Some(Item::new(id, n));
        }
        s.inventory[3].as_mut().unwrap().damage = 103;
        let stage = goal("credits")
            .with("freshWorld", true)
            .with("fastStart", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        for denied in [
            stage.clone().with("lakeSearchLegs", 8),
            stage.clone().with("surveyLakes", true),
            stage.clone().with("allowBreak", false),
            stage.clone().with("allowPlace", false),
            stage.clone().with("returnForHandles", true),
            stage.clone().with("freshWorld", false),
        ] {
            assert!(c.survey_this_mission(&s, &w, &denied), "{denied}");
        }
        for slot in [0, 3, 4, 5, 6, 8, 9, 37, 40] {
            let mut short = s.clone();
            short.inventory[slot] = None;
            assert!(c.survey_this_mission(&short, &w, &stage), "slot {slot}");
        }
        let mut wet = w.clone();
        wet.set(f.offset(0, -5, 0), "water");
        assert!(c.survey_this_mission(&s, &wet, &stage));
        assert_eq!(c.mine_handoffs, 0);
        let survey = c.survey_this_mission(&s, &w, &stage);
        assert!(!survey);
        let args = stage
            .clone()
            .with("goal", "dragon")
            .with("creditsRun", true)
            .with("pinnedGather", true)
            .with("allowBreak", true)
            .with("surveyLakes", survey);
        let plan = crate::progression::plan(&s, &w, &b.events, &args);
        let next = plan.get("next").unwrap();
        assert_eq!(
            next.get("lookFor"),
            Some(&Json::from(vec!["diamond_ore", "deepslate_diamond_ore"])),
            "{plan}"
        );
        w.set(f, "cobblestone");
        w.set(f.up(), "cobblestone");
        s.pos = f.up().up().bottom_center();
        assert!(!c.survey_this_mission(&s, &w, &stage));
        // The preference is bounded even with perfect equipment. It never
        // charges surface patrols or refreshes either exploration budget.
        for _ in 2..12 {
            assert!(!c.survey_this_mission(&s, &w, &stage));
        }
        assert!(c.survey_this_mission(&s, &w, &stage));
        assert_eq!((c.lake_legs, c.deep_lake.total_legs()), (0, 0));
    }

    #[test]
    fn fallback_pick_cannot_redirect_an_underground_mission_to_a_spent_surface_search() {
        let (mut b, mut s, mut w) = fixture();
        let stage = goal("credits").with("freshWorld", true).with("fastStart",true);
        start(&mut b,&s,&w,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 40;
        c.lava_start = Some(40);
        for (slot,id) in [(0,"water_bucket"),(1,"bucket"),(2,"flint_and_steel"),
            (38,"iron_chestplate"),(40,"shield")] {
            s.inventory[slot] = Some(Item::new(id,1));
        }
        exhaust_local_lake_search(&mut c,&s);
        s.inventory[3] = Some(Item::new("iron_pickaxe",1));
        s.pos.x += 24.;
        let mouth = s.feet();
        s.pos.y = 37.;
        for dy in 0..=2 { w.set(s.feet().offset(0,dy,0),"air"); }
        for _ in 0..3 {
            c.retry_lake_after_progress(&s,&w,&stage);
            assert!(!c.lake_rearmed && !c.survey_lakes(&stage));
        }
        // A higher gallery is still underground. So is an open shaft
        // below a remembered entry, even when its ceiling is out of sight.
        s.pos.y = 51.;
        for dy in 0..=2 { w.set(s.feet().offset(0,dy,0),"air"); }
        c.retry_lake_after_progress(&s,&w,&stage);
        assert!(!c.lake_rearmed);
        c.stair_exit=Some((s.dimension.clone(),mouth));
        for dy in 3..=9 { w.set(s.feet().offset(0,dy,0),"air"); }
        c.retry_lake_after_progress(&s,&w,&stage);
        assert!(!c.lake_rearmed);
        s.pos=mouth.bottom_center();
        c.retry_lake_after_progress(&s,&w,&stage);
        assert!(c.lake_rearmed && c.survey_lakes(&stage));
        assert_eq!((c.lake_legs,c.lava_start),(40,Some(40)));
    }

    #[test]
    fn moving_equipping_replacing_and_stockpiling_cannot_rearm_a_survey() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        s.inventory[0] = Some(Item::new("shield", 1));
        s.inventory[1] = Some(Item::new("iron_chestplate", 1));
        exhaust_local_lake_search(&mut c, &s);
        s.pos.z += 12.;
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.lake_rearmed);
        s.inventory.swap(0, 40);
        s.inventory.swap(1, 38);
        s.inventory[2] = Some(Item::new("iron_ingot", 7));
        s.inventory[3] = Some(Item::new("shield", 1));
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.lake_rearmed);
        s.inventory[38] = None;
        s.inventory[37] = Some(Item::new("iron_leggings", 1));
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.lake_rearmed);
        s.inventory[38] = Some(Item::new("iron_chestplate", 1));
        s.inventory[37] = None;
        let mut broken = Item::new("flint_and_steel", 1);
        broken.max_damage = 64;
        broken.damage = 64;
        s.inventory[0] = Some(broken);
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.lake_rearmed);
    }

    #[test]
    fn retry_preserves_opt_out_explicit_caps_and_existing_lava_allowance() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 12;
        c.lava_start = Some(5);
        exhaust_local_lake_search(&mut c, &s);
        s.pos.x += 8.;
        s.inventory[0] = Some(Item::new("bucket", 2));
        for key in [
            "surveyLakes",
            "speedcast",
            "allowBreak",
            "allowPlace",
            "explore",
        ] {
            c.retry_lake_after_progress(&s, &w, &stage.clone().with(key, false));
            assert!(!c.lake_rearmed, "{key}");
        }
        for limit in [0, 12] {
            c.retry_lake_after_progress(&s, &w, &stage.clone().with("lakeSearchLegs", limit));
            assert!(!c.lake_rearmed);
        }
        let limited = stage.with("lakeSearchLegs", 13);
        c.retry_lake_after_progress(&s, &w, &limited);
        assert!(c.survey_lakes(&limited) && c.lake_rearmed);
        assert_eq!((c.lake_legs, c.lava_start), (12, Some(5)));
        c.lake_legs += 1;
        assert!(!c.survey_lakes(&limited));
    }

    #[test]
    fn respawn_cannot_renew_a_used_supply_retry_but_a_checkpoint_can() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits")
            .with("freshWorld", true)
            .with("autoRespawn", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 11;
        exhaust_local_lake_search(&mut c, &s);
        s.inventory[0] = Some(Item::new("flint_and_steel", 1));
        s.pos.x += 8.;
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(c.lake_rearmed);
        s.dead = true;
        s.screen_open = true;
        s.screen = Some("death".into());
        assert_eq!(b.recover_death(&mut c, &s), None);
        s.millis += 1001;
        assert_eq!(b.recover_death(&mut c, &s), None);
        assert_eq!(c.respawns, 1);
        s.dead = false;
        s.screen_open = false;
        s.screen = None;
        assert_eq!(b.recover_death(&mut c, &s), None);
        assert!(c.lake_rearmed && c.lake_recovery.stalled_kit.is_none());
        exhaust_local_lake_search(&mut c, &s);
        s.inventory[1] = Some(Item::new("iron_pickaxe", 1));
        s.pos.x += 8.;
        c.retry_lake_after_progress(&s, &w, &stage);
        assert!(!c.survey_lakes(&stage));
        assert_eq!(c.lake_legs, 11);
        b.checkpoint(&mut c, &s, Json::obj());
        assert!(!c.lake_rearmed);
    }

    #[test]
    fn lake_budget_is_per_stage_and_respects_opt_out() {
        for (legs, enabled) in [(0,false),(1,true),(256,true)] {
            let (mut b, s, w) = fixture();
            let stage = goal("credits").with("lakeSearchLegs",legs);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            assert_eq!(c.survey_lakes(&stage),enabled);
            assert!(!c.survey_lakes(&stage.clone().with("surveyLakes",false)));
            c.lake_legs = legs;
            assert!(!c.survey_lakes(&stage));
            b.checkpoint(&mut c,&s,Json::obj());
            assert_eq!(c.lake_legs,0);
        }
        for bad in [-1., 1.5, 257.] {
            let (mut b,s,w) = fixture();
            let reply = b.call("agent.campaign_start",&goal("credits").with("lakeSearchLegs",bad),&s,&w);
            assert_eq!(reply.s("error"), Some("invalid_arguments"));
        }
    }

    #[test]
    fn single_cell_workshop_uses_a_bounded_horizontal_cut() {
        let mut sim = soil_lane(5);
        let at = BlockPos::new(0,35,0);
        sim.pos = at.bottom_center();
        sim.give(0,"wooden_pickaxe",1);
        sim.world.set(at,"air");
        sim.world.set(at.up(),"air");
        let s = sim.snapshot();
        let m = workshop_cut(&s,&sim.world).unwrap();
        assert_eq!(m.breaks.len(),2);
        assert_eq!(m.to.y,at.y);
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            sim.world.set(at.offset(x,2,z),"gravel");
        }
        assert!(workshop_cut(&s,&sim.world).is_none());
    }

    #[test]
    fn failed_furnace_relocates_without_excavating_an_unrelated_tunnel() {
        let (mut b, s, w) = fixture();
        let stage = goal("credits").with("allowBreak", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj().with("phase", "job_failed");
        b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind", "smelt"));
        assert_eq!(c.last.s("strategy"), Some("move_workshop"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        let Some(Goal::Block(p)) = b.nav.goal else { panic!("missing stance") };
        assert_ne!(p, s.feet());
        assert!(dry_route(&w, s.feet(), p));
    }

    #[test]
    fn fortress_scout_intercepts_a_live_blaze_only_with_a_safe_approach() {
        for case in ["open","eyes","dragon","nonfresh","lava","blocked","crowd","gold","pickup","unarmed"] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.dimension="minecraft:the_nether".into();
            if case!="unarmed" {s.inventory[0]=Some(Item::new("iron_sword",1));}
            s.entities.push(pressure_mob(25,"blaze",6.5,0.5));
            if case=="lava"{w.set(s.feet().offset(3,-1,0),"lava");}
            if case=="blocked"{w.set(s.feet().offset(2,1,0),"nether_bricks");}
            if case=="crowd"{s.entities.push(pressure_mob(26,"wither_skeleton",5.5,3.5));}
            let goal_name=if matches!(case,"eyes"|"dragon"){case}else{"credits"};
            start(&mut b,&s,&w,goal(goal_name).with("freshWorld",case!="nonfresh"));
            let c=b.campaign.as_mut().unwrap();
            c.entered=true;
            c.phase="endgame";
            c.next=s.millis+2000;
            c.last=Json::obj().with("action","baritone.goto").with("next",Json::obj().with("kind","fortress"));
            if case=="gold"{c.last.set("strategy","protective_gold");}
            if case=="pickup"{c.last.set("strategy","pickup");}
            b.nav.start(Goal::Block(s.feet().offset(-9,0,0)),NavSettings::default());
            b.nav_task=Some(NavTask::Goto);
            b.campaign_tick(&s,&w);
            assert_eq!(b.combat.order.is_some(),matches!(case,"open"|"eyes"|"dragon"),"{case}: {}",b.campaign.as_ref().unwrap().last);
            assert_eq!(b.nav_task.is_none(),matches!(case,"open"|"eyes"|"dragon"),"{case}");
        }
    }

    #[test]
    fn fortress_dispatch_yields_to_piglin_pressure_without_pursuing_a_neutral() {
        for (equipped,threat) in [(false,true),(true,false)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.dimension="minecraft:the_nether".into();
            if equipped {s.inventory[36]=Some(Item::new("golden_boots",1));}
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true));
            let c=b.campaign.as_mut().unwrap();
            c.phase="endgame";
            c.last=Json::obj().with("next",Json::obj().with("kind","fortress"));
            b.nav_task=Some(NavTask::Goto);
            s.entities.push(pressure_mob(24,"piglin",8.5,0.5));
            b.campaign_escape(&s,&w);
            assert_eq!(b.nav_task.is_none(),threat);
            let c=b.campaign.as_ref().unwrap();
            assert_eq!(c.evade.active(),threat);
            if threat {
                assert_eq!(c.phase,"avoiding_piglins");
                let m=&c.evade.moves[0];
                assert!(m.to.x<m.from.x && crate::gold::retreat_safe(&s,&w,m));
                w.set(m.to.down(),"lava");
                assert!(!crate::gold::retreat_safe(&s,&w,m));
                b.campaign_escape(&s,&w);
                assert!(b.nav_task.is_none());
            }
        }
    }

    #[test]
    fn gold_mining_loses_its_pin_when_a_piglin_arrives() {
        let (mut b, mut s, mut w) = fixture();
        s.dimension = "minecraft:the_nether".into();
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "nether_gold_ore");
        w.set(s.feet().offset(-1, 0, 0), "nether_gold_ore");
        start(&mut b, &s, &w, goal("eyes"));
        let c = b.campaign.as_mut().unwrap();
        c.gold_pin = Some((p, s.tick + 40));
        assert!(c.gold_controls(&s, &w).unwrap().yaw.is_some());
        s.entities.push(EntityInfo { id: 8, kind: "minecraft:piglin".into(),
            alive: true, pos: s.pos, ..Default::default() });
        assert_eq!(c.gold_controls(&s, &w).unwrap(), Controls::idle());
        assert!(c.gold_pin.is_none());
        s.entities.clear();
        assert!(c.gold_controls(&s, &w).is_none());
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn protective_boots_do_not_mask_aggression_or_brutes() {
        let (_, mut s, _) = fixture();
        s.dimension = "minecraft:the_nether".into();
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        s.inventory[0] = Some(Item::new("iron_boots", 1));
        let mut e = EntityInfo { id: 71, kind: "minecraft:piglin".into(),
            hostile: true, alive: true, ..Default::default() };
        assert!(crate::progression::neutral_piglin(&s, &e));
        assert!(!inventory::organize_plan(&s).iter().any(|op|
            matches!(op, crate::snapshot::InvOp::QuickMove { index: 36 })));
        s.attacker = Some(71);
        assert!(!crate::progression::neutral_piglin(&s, &e));
        s.attacker = None;
        e.targeting_me = true;
        assert!(!crate::progression::neutral_piglin(&s, &e));
        e.targeting_me = false;
        e.kind = "minecraft:piglin_brute".into();
        assert!(!crate::progression::neutral_piglin(&s, &e));
    }

    fn win(s: &mut Snapshot) {
        s.screen_open = true;
        s.screen = Some("win".into());
    }
    fn dead(s: &mut Snapshot) {
        s.dead = true;
        s.health = 0.;
        s.screen_open = true;
        s.screen = Some("death".into());
    }

    #[test]
    fn mixed_branches_distinguish_skips_from_verified_goals() {
        let (mut b, mut s, w) = fixture();
        s.inventory[2] = Some(Item::new("apple", 3));
        let has = |id: &str| vec![Json::obj().with("kind", "inventory").with("item", id)];
        let stages = vec![
            resource("diamond").with("when", has("emerald")),
            resource("emerald").with("unless", has("apple")),
            resource("apple").with("when", has("apple")).with("count", 3),
        ];
        start(&mut b, &s, &w, Json::obj().with("stages", stages));
        for _ in 0..6 {
            tick(&mut b, &mut s, &w, 350);
        }
        let result = b.campaign_status(&s);
        assert_eq!(result.b("complete"), Some(true), "{result}");
        assert_eq!(result.i("stage"), Some(3));
        assert_eq!(result.get("skippedStages"), Some(&Json::from(vec![0, 1])));
        let evidence = result.get("verifiedCheckpoints").unwrap().as_array().unwrap();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].get("evidence").unwrap().i("held"), Some(3));
    }

    #[test]
    fn stock_must_still_exist_when_mission_hands_back_control() {
        let (mut b, mut s, w) = fixture();
        s.inventory[0] = Some(Item::new("bread", 1));
        start(&mut b, &s, &w, resource("bread").with("failurePolicy", "stop"));
        tick(&mut b, &mut s, &w, 1);
        assert_eq!(b.mission_status().b("complete"), Some(true));
        s.inventory[0] = None;
        tick(&mut b, &mut s, &w, 400);
        let r = b.campaign_status(&s);
        assert_eq!(r.s("phase"), Some("stage_failed"), "{r}");
        assert_eq!(r.b("complete"), Some(false));
        assert_eq!(
            r.get("recentFailures").unwrap().as_array().unwrap()[0].s("reason"),
            Some("checkpoint_lost")
        );
    }

    #[test]
    fn crossing_discards_old_coordinates_but_keeps_the_portal_stage() {
        let (mut b, mut s, mut w) = fixture();
        start(&mut b, &s, &w, goal("portal"));
        let c = b.campaign.as_mut().unwrap();
        c.phase = "endgame";
        c.last = Json::obj().with("next",Json::obj().with("kind","enter_portal"));
        b.nav_task = Some(NavTask::Goto);
        w.set(s.feet(), "nether_portal");
        tick(&mut b,&mut s,&w,50);
        assert!(b.nav_task.is_none());
        assert_eq!(b.campaign_status(&s).s("phase"),Some("in_portal"));
        b.nav_task = Some(NavTask::Goto);
        s.dimension = "minecraft:the_nether".into();
        tick(&mut b,&mut s,&w,50);
        assert!(b.nav_task.is_none());
        for _ in 0..6 { tick(&mut b,&mut s,&w,300); }
        assert_eq!(b.campaign_status(&s).b("complete"), Some(true));
    }

    #[test]
    fn route_requires_actual_arrival() {
        let (mut b, mut s, w) = fixture();
        let args = goal("route").with("waypoints", vec![Json::obj().with("x", 0).with("y", 64).with("z", 0)]);
        start(&mut b, &s, &w, args.clone());
        for _ in 0..6 {
            tick(&mut b, &mut s, &w, 300);
        }
        assert_eq!(b.campaign_status(&s).b("complete"), Some(true));
        s.pos.x += 2.;
        assert!(verified(&args, &b.mission_status(), &s, &w, &b.events).is_none());
    }

    #[test]
    fn reject_invalid_settings_or_conditional_credits() {
        let (mut b, s, w) = fixture();
        for args in [
            goal("credits").with("unless", vec![Json::obj().with("kind", "health")]),
            goal("credits").with("autoRespawn", "true"),
            goal("credits").with("maxRespawns", 6),
            goal("credits").with("endBeds", "false"),
            goal("credits").with("suppliedBedCycle", true),
            goal("credits").with("suppliedElevatedCycle", true),
            goal("credits").with("suppliedElevatedCycle", "yes"),
            goal("food").with("retryLimit", -1),
            goal("food").with("retryLimit", 1.5),
            goal("food").with("failurePolicy", "discard"),
            goal("food").with("when", Json::arr()),
            Json::obj().with("stages", vec![goal("credits"), goal("food")]),
        ] {
            assert_eq!(b.campaign_start(&args, &s, &w).s("error"), Some("invalid_arguments"));
            assert!(b.campaign.is_none());
        }
    }

    #[test]
    fn false_credits_never_latch_or_complete() {
        for case in [
            "menu",
            "wrong_dimension",
            "live_dragon",
            "no_portal",
            "creative",
            "stale",
            "first_frame",
        ] {
            let (mut b, mut s, mut w) = fixture();
            start(&mut b, &s, &w, goal("credits"));
            s.dimension = "minecraft:the_end".into();
            if case != "no_portal" {
                w.set(s.feet(), "end_portal");
            }
            if case == "live_dragon" {
                s.entities.push(EntityInfo {
                    kind: "minecraft:ender_dragon".into(),
                    alive: true,
                    ..Default::default()
                });
            }
            if case != "first_frame" {
                tick(&mut b, &mut s, &w, 10);
            }
            win(&mut s);
            match case {
                "menu" => s.screen = Some("credits".into()),
                "wrong_dimension" => s.dimension = "minecraft:overworld".into(),
                "creative" => s.creative = true,
                "stale" => {
                    s.pos.x += 6.;
                    s.millis += 4000;
                }
                _ => {}
            }
            tick(&mut b, &mut s, &w, 50);
            let r = b.campaign_status(&s);
            assert_eq!(r.b("complete"), Some(false), "{case} {r}");
            assert_eq!(r.b("creditsSeen"), Some(false), "{case} {r}");
        }
    }

    #[test]
    fn defeat_is_only_an_exit_prompt_and_win_needs_portal_contact() {
        let (mut b, mut s, mut w) = fixture();
        s.dimension = "minecraft:the_end".into();
        start(&mut b, &s, &w, goal("credits"));
        tick(&mut b, &mut s, &w, 10);
        b.event(
            "target_defeated",
            Json::obj().with(
                "target",
                Json::obj().with("type", "minecraft:ender_dragon").with("uuid", "42"),
            ),
        );
        w.set(s.feet().offset(2, 0, 0), "end_portal");
        for _ in 0..4 {
            tick(&mut b, &mut s, &w, 350);
            if b.nav_task.is_some() {
                break;
            }
        }
        let midway = b.campaign_status(&s);
        assert_eq!(midway.b("complete"), Some(false));
        assert_eq!(
            midway.get("lastResult").unwrap().s("action"),
            Some("baritone.goto"),
            "{midway}"
        );
        s.pos.x += 2.;
        tick(&mut b, &mut s, &w, 50);
        win(&mut s);
        tick(&mut b, &mut s, &w, 50);
        let result = b.campaign_status(&s);
        assert_eq!(result.b("complete"), Some(true), "{result}");
        assert_eq!(result.b("creditsSeen"), Some(true));
        assert_eq!(result.i("stage"), Some(1));
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn operator_cannot_mark_campaign_complete_by_stopping_with_that_reason() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        tick(&mut b, &mut s, &w, 1);
        b.stop_all("completed");
        assert_eq!(b.campaign_status(&s).b("complete"), Some(false));
    }

    #[test]
    fn respawn_is_opt_in_and_one_request_per_death() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits"));
        dead(&mut s);
        assert!(!tick(&mut b, &mut s, &w, 10).respawn);
        assert_eq!(b.campaign_status(&s).s("phase"), Some("death"));
        let (mut b, mut s, w) = fixture();
        start(
            &mut b,
            &s,
            &w,
            goal("credits").with("autoRespawn", true).with("maxRespawns", 1),
        );
        tick(&mut b, &mut s, &w, 10);
        dead(&mut s);
        assert!(!tick(&mut b, &mut s, &w, 50).respawn);
        assert!(b.nav_task.is_none() && b.mission.is_none());
        assert!(tick(&mut b, &mut s, &w, 1000).respawn);
        assert!(!tick(&mut b, &mut s, &w, 4000).respawn);
        s.dead = false;
        s.screen_open = false;
        s.screen = None;
        s.health = 20.;
        tick(&mut b, &mut s, &w, 100);
        assert_eq!(b.campaign_status(&s).s("phase"), Some("reassessing"));
        dead(&mut s);
        assert!(!tick(&mut b, &mut s, &w, 1000).respawn);
        assert_eq!(b.campaign_status(&s).s("phase"), Some("respawn_limit"));
    }

    #[test]
    fn fresh_survival_reclaims_drops_only_until_a_dimension_change() {
        for enabled in [false, true] {
            let (mut b, mut s, w) = fixture();
            start(&mut b, &s, &w, goal("credits").with("autoRespawn", true).with("freshWorld", enabled));
            dead(&mut s);
            tick(&mut b, &mut s, &w, 50);
            assert_eq!(b.campaign.as_ref().unwrap().reclaim.active(), enabled);
            assert!(tick(&mut b, &mut s, &w, 1000).respawn);
            s.dead = false;
            s.screen_open = false;
            s.screen = None;
            s.health = 20.;
            s.pos.x += 6.;
            tick(&mut b, &mut s, &w, 50);
            tick(&mut b, &mut s, &w, 1050);
            assert_eq!(b.campaign_status(&s).s("phase") == Some("retrieving_drops"), enabled);
            s.dimension = "minecraft:the_nether".into();
            tick(&mut b, &mut s, &w, 50);
            let c = b.campaign.as_ref().unwrap();
            assert!(!c.reclaim.active() && c.campaign_input.is_none());
        }
    }

    #[test]
    fn death_with_wrong_screen_times_out_without_a_click() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits").with("autoRespawn", true));
        dead(&mut s);
        s.screen = Some("disconnected".into());
        for ms in [1, 1500, 11000] {
            assert!(!tick(&mut b, &mut s, &w, ms).respawn);
        }
        assert_eq!(b.campaign_status(&s).s("phase"), Some("respawn_timeout"));
    }

    #[test]
    fn repeated_scout_failure_obeys_budgets_and_backoff() {
        let (mut b, mut s, w) = fixture();
        start(
            &mut b,
            &s,
            &w,
            resource("oak_log").with("failurePolicy", "retry").with("retryLimit", 1),
        );
        for _ in 0..8 {
            tick(&mut b, &mut s, &w, 400);
        }
        let result = b.campaign_status(&s);
        assert_eq!(result.s("phase"), Some("retry_limit"), "{result}");
        assert_eq!(result.i("attempts"), Some(2));
        assert_eq!(result.i("repeatedFailures"), Some(2));
        assert!(b.nav_task.is_none());
        start(&mut b, &s, &w, resource("oak_log").with("maxAttempts", 1));
        for _ in 0..3 {
            tick(&mut b, &mut s, &w, 400);
        }
        assert_eq!(b.campaign_status(&s).s("phase"), Some("attempt_limit"));
    }

    #[test]
    fn after_failed_mining_approach_a_different_exposed_face() {
        let (_, s, mut w) = fixture();
        let p = s.feet().offset(2, 0, 0);
        w.set(p, "stone");
        w.set(p.offset(-1, 0, 0), "lava");
        let hint = Json::obj().with("kind", "gather").with("observedAt", p.arr());
        let a = alternate_face(&s, &w, &hint, 1).unwrap();
        let b = alternate_face(&s, &w, &hint, 2).unwrap();
        assert_ne!(a, b);
        for q in [a, b] {
            assert_ne!(q, p.offset(-1, 0, 0));
            assert!(footing(&w, q));
        }
    }

    fn soil_lane(depth: i32) -> Sim {
        let mut w = GridWorld::flat();
        for x in -7..=7 {
            for z in -7..=7 {
                for y in 64 - depth..64 {
                    w.set(BlockPos::new(x, y, z), if y == 63 { "grass_block" } else { "dirt" });
                }
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 64., 0.5));
        sim.give(0, "wooden_pickaxe", 1);
        sim
    }

    #[test]
    fn stone_scout_descends_to_a_protected_seam_before_resurvey() {
        let mut sim = soil_lane(4);
        let s = sim.snapshot();
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits");
        start(&mut b, &s, &sim.world, stage.clone());
        let mut c = b.campaign.take().unwrap();
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["stone", "cobblestone"]);
        c.last = Json::obj().with("next", hint.clone());
        b.scout(&mut c, &s, &sim.world, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("stone_stair"));
        let protected = b.nav.settings.no_break.clone();
        assert_eq!(protected.len(), 5);
        let end = protected.last().unwrap().min.up();
        b.campaign = Some(c);
        for _ in 0..360 {
            let snap = sim.snapshot();
            let support = snap.feet().down();
            let controls = b.tick(&snap, &sim.world);
            if controls.attack_hold {
                assert!(
                    !matches!(snap.crosshair,Some(crate::snapshot::Crosshair::Block{pos,..}) if pos==support),
                    "{:?} {}",
                    sim.pos,
                    b.nav.status()
                );
            }
            sim.apply(&controls);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert_eq!(sim.snapshot().feet(), end, "{:?} {}", sim.pos, b.nav.status());
        assert!(protected.iter().all(|r| sim.world.block(r.min).unwrap().standable()));
        let args = resource("cobblestone")
            .with("allowBreak", true)
            .with("pinnedGather", true);
        let plan = crate::progression::plan(&sim.snapshot(), &sim.world, &b.events, &args);
        assert_eq!(plan.get("next").unwrap().s("tool"), Some("baritone.mine"), "{plan}");

        // Trial C mined three blocks beyond the last step and then
        // repeatedly requested food at the exact same underground position.
        for (dx, dz) in [(0, 1), (1, 1), (0, 2)] {
            sim.world.set(end.offset(dx, 0, dz), "air");
        }
        let mut c = b.campaign.take().unwrap();
        c.retries = 1;
        c.last = Json::obj();
        let hint = Json::obj()
            .with("kind", "forage")
            .with("lookFor", vec!["carrots", "wheat"]);
        b.scout(&mut c, &sim.snapshot(), &sim.world, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        b.campaign = Some(c);
        for _ in 0..145 {
            let controls = b.tick(&sim.snapshot(), &sim.world);
            assert!(!controls.attack_hold && !controls.use_click);
            sim.apply(&controls);
            if b.nav_task.is_none() {
                break;
            }
        }
        assert_eq!(sim.snapshot().feet(), s.feet(), "{:?} {}", sim.pos, b.nav.status());
    }

    #[test]
    fn rise_to_a_clear_adjacent_shaft_instead_of_spiralling_below_ore() {
        // Series 19. The original mouth is diagonally above this position.
        // The two nearest risers lead under copper or coal, while the
        // opposite dry column reaches the same level under a tree canopy.
        let p = BlockPos::new(-369,-4,917);
        let mouth = BlockPos::new(-370,73,918);
        let mut w = GridWorld::flat();
        w.ground = 73;
        w.set(p,"air");
        w.set(p.up(),"air");
        w.set(BlockPos::new(-369,48,917),"iron_ore");
        w.set(BlockPos::new(-370,35,917),"copper_ore");
        w.set(BlockPos::new(-369,59,918),"coal_ore");
        w.set(BlockPos::new(-368,15,917),"gravel");
        let lip = p.offset(0,1,-1);
        w.set(BlockPos::new(lip.x,76,lip.z),"oak_leaves");
        let mut sim = Sim::new(w,p.bottom_center());
        sim.give(0,"diamond_pickaxe",1);
        sim.give(1,"cobblestone",64);
        sim.give(2,"cobblestone",64);
        let s = sim.snapshot();
        let exit = Some(mouth);
        assert!(vertical::up(&s,&sim.world,exit).is_none());
        let normal = upwards_step(&s,&sim.world,0,exit).unwrap();
        assert_ne!(normal.to,lip);
        let pick = |w: &GridWorld| ranked_upwards_step(&s,w,0,exit,true,false).unwrap();
        let step = pick(&sim.world);
        assert_eq!(step.to,lip);
        for hazard in ["water","lava","gravel","iron_ore","chest"] {
            let mut changed = sim.world.clone();
            changed.set(BlockPos::new(lip.x,35,lip.z),hazard);
            assert_eq!(pick(&changed).to,normal.to,"{hazard}");
        }
        let mut short = s.clone();
        short.inventory[2] = None;
        assert_eq!(ranked_upwards_step(&short,&sim.world,0,exit,true,false).unwrap().to,normal.to);
        for q in step.breaks { sim.world.set(q,"air"); }
        sim.pos = lip.bottom_center();
        assert_eq!(vertical::up(&sim.snapshot(),&sim.world,exit).unwrap().len(),4);
        sim.world.set(lip.offset(1,5,0),"water");
        assert!(vertical::up(&sim.snapshot(),&sim.world,exit).is_none());
    }

    #[test]
    fn leave_a_pocket_under_a_coal_seam_without_opening_a_fluid_or_wasting_ore() {
        let mut sim = soil_lane(5);
        let p = BlockPos::new(0,60,0);
        sim.pos = p.bottom_center();
        sim.world.set(p, "air");
        sim.world.set(p.up(), "air");
        let roof = p.up().up();
        sim.world.set(roof,"coal_ore");
        let first = upwards_step(&sim.snapshot(),&sim.world,1,None).unwrap();
        assert!(first.breaks.contains(&roof) && !first.breaks.contains(&p.down()));
        sim.world.set(roof,"iron_ore");
        assert!(upwards_step(&sim.snapshot(),&sim.world,1,None).is_none());
        sim.give(0,"stone_pickaxe",1);
        assert!(upwards_step(&sim.snapshot(),&sim.world,1,None).is_some());
        sim.world.set(roof.up(),"lava");
        assert!(upwards_step(&sim.snapshot(),&sim.world,1,None).is_none());
    }

    #[test]
    fn rejected_iron_does_not_cancel_the_first_tread_of_a_level_approach() {
        for (steps, matches, ore, keep) in [
            (0, 4, "iron_ore", true),
            (1, 4, "deepslate_iron_ore", true),
            (2, 4, "iron_ore", false),
            (0, 0, "iron_ore", false),
            (0, 4, "diamond_ore", false),
        ] {
            let (mut b, mut s, mut w) = fixture();
            let origin = s.feet();
            w.set(origin.offset(1, 1, 1), ore);
            start(&mut b, &s, &w, goal("credits"));
            let c = b.campaign.as_mut().unwrap();
            c.phase = "exploring";
            c.last = Json::obj().with("strategy", "prospect_level");
            c.scout_hint = Json::obj().with("lookFor", vec![ore]).with("nearbyMatches", matches);
            c.last_survey = Some(origin);
            c.resurvey = s.millis;
            c.next = s.millis + 1000;
            b.nav.start(Goal::Block(origin.offset(4, 0, 0)), NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            s.pos = origin.offset(steps, 0, 0).bottom_center();
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_some(), keep, "{ore} steps={steps} matches={matches}");
        }
    }

    #[test]
    fn stationary_iron_survey_changes_origin_without_mining() {
        let mut sim = soil_lane(5);
        sim.give(0,"stone_pickaxe",1);
        let s = sim.snapshot();
        let mut b = Brain::new("qa","session".into());
        let stage = goal("credits");
        start(&mut b,&s,&sim.world,stage.clone());
        let mut c = b.campaign.take().unwrap();
        let hint = Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]);
        c.last = Json::obj();
        for _ in 0..3 {
            b.scout(&mut c,&s,&sim.world,&stage,&hint);
        }
        assert_eq!(c.last.s("strategy"),Some("change_stair_origin"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        sim.pos.x += 4.;
        b.scout(&mut c,&sim.snapshot(),&sim.world,&stage,&hint);
        assert_eq!(c.stationary_surveys,0);
    }

    #[test]
    fn conventional_ignition_leaves_a_low_dogleg_after_a_history_free_restart() {
        for dx in [-1,1] {
            let (mut b,mut s,mut w)=fixture();
            let f=BlockPos::new(0,52,0);
            s.pos=f.bottom_center();
            s.integrated=true;
            for (slot,id,n) in [(0,"obsidian",10),(1,"iron_ingot",1),(2,"diamond_pickaxe",1)]{
                s.inventory[slot]=Some(Item::new(id,n));
            }
            // Two low level turns before the old staircase. The gravel
            // behind the rock is not a visible destination.
            for (x,y,z,h) in [(0,0,0,2),(0,0,-1,2),(dx,0,-1,3),(dx,1,-2,3),
                (dx,2,-3,2),(dx,2,-4,3),(dx,3,-5,3),(dx,4,-6,3)] {
                for up in 0..h {w.set(f.offset(x,y+up,z),"air");}
            }
            w.set(f.offset(-dx,0,-7),"gravel");
            w.set(f.offset(0,-3,-1),"water");
            let stage=goal("credits").with("freshWorld",true).with("lakeSearchLegs",0);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.lake_legs=48;
            c.last=Json::obj();
            let next=Json::obj().with("kind","scout").with("forFlint",true)
                .with("rangedSupply",true).with("lookFor",vec!["gravel"]);
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy"),Some("leave_stone_stair"));
            assert_eq!(b.nav.goal,Some(Goal::Block(f.offset(dx,2,-3))));
            assert_eq!(b.nav.moves.len(),4);
            assert!(b.nav.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert_eq!(c.lake_legs,48);
        }
    }

    #[test]
    fn carried_gravel_stops_a_moving_flint_survey_before_its_next_waypoint() {
        for (place, carried, brake) in [(true,3,true),(false,3,false),(true,0,false)] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            s.inventory[0]=Some(Item::new("iron_ingot",1));
            if carried>0 { s.inventory[1]=Some(Item::new("gravel",carried)); }
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true).with("allowPlace",place));
            let c=b.campaign.as_mut().unwrap();
            c.phase="exploring";
            c.last=Json::obj().with("strategy","surface_forage");
            c.scout_hint=Json::obj().with("kind","scout").with("lookFor",vec!["gravel"])
                .with("forFlint",true).with("seekLake",true);
            c.lake_legs=17;
            c.resurvey=s.millis;
            c.next=s.millis+1000;
            s.vel.x=0.22;
            b.nav.start(Goal::Block(s.feet().offset(12,0,0)), NavSettings::default());
            b.nav_task=Some(NavTask::Goto);
            b.campaign_tick(&s,&w);
            let c=b.campaign.as_ref().unwrap();
            assert_eq!(b.nav_task.is_none(),brake,"{}",c.last);
            assert!(!c.gravel.active());
            assert_eq!(c.lake_legs,17);
            if brake {
                assert_eq!(c.last.s("strategy"),Some("settle_for_gravel"));
                s.vel.x=0.;
                assert!(c.can_recycle(&s,&w,&c.scout_hint));
            }
        }
    }

    #[test]
    fn gravel_search_exposes_the_nearby_seam_before_another_river_trip() {
        let (mut b,mut s,mut w)=fixture();
        s.integrated=true;
        s.inventory[0]=Some(Item::new("minecraft:stone_pickaxe",1));
        let p=s.feet().offset(3,-2,0);
        w.set(p,"gravel");
        let stage=goal("credits").with("freshWorld",true).with("allowBreak",true);
        start(&mut b,&s,&w,stage.clone());
        let mut c=b.campaign.take().unwrap();
        c.last=Json::obj();
        let hint=Json::obj().with("kind","scout").with("lookFor",vec!["gravel"])
            .with("forFlint",true).with("seekLake",true).with("nearbyMatches",1);
        b.scout(&mut c,&s,&w,&stage,&hint);
        assert_eq!(c.last.s("strategy"),Some("cut_return_step"),"{}",c.last);
        assert_eq!(c.last.get("gravelStair").and_then(pos_arg),Some(p));
        assert_eq!(b.nav.moves.len(),1);
        assert_eq!(b.nav.moves[0].to,s.feet().offset(1,-1,0));
        assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
        assert_eq!(c.lake_legs,0);
    }

    #[test]
    fn conventional_ignition_takes_a_visible_gravel_bank_without_rearming_lakes() {
        let (mut b,mut s,mut w)=fixture();
        s.integrated=true;
        s.block_reach=4.5;
        s.inventory[0]=Some(Item::new("obsidian",10));
        s.inventory[1]=Some(Item::new("iron_ingot",1));
        s.inventory[2]=Some(Item::new("diamond_pickaxe",1));
        let p=s.feet().offset(16,0,0);
        w.set(p,"gravel");
        w.set(p.up(),"gravel");
        let stage=goal("credits").with("freshWorld",true).with("surveyLakes",false);
        start(&mut b,&s,&w,stage.clone());
        let mut c=b.campaign.take().unwrap();
        c.last=Json::obj();
        let hint=Json::obj().with("kind","scout").with("lookFor",vec!["gravel"]).with("forFlint",true);
        b.scout(&mut c,&s,&w,&stage,&hint);
        assert_eq!(c.last.s("strategy"),Some("approach_gravel"));
        assert!(matches!(b.nav.goal,Some(Goal::Block(q)) if q.dist_sqr(p)<=5));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        assert_eq!(c.lake_legs,0);
        assert!(!c.survey_lakes(&stage));
    }

    #[test]
    fn low_ore_pocket_keeps_the_same_exit_after_a_water_survey_restart() {
        // Complete translated scan, 15 x 17 x 15. One row per Y,
        // increasing Z then X. Air fills the 41 omitted cells.
        let palette = [
            "air",
            "andesite",
            "coal_ore",
            "copper_ore",
            "diorite",
            "dirt",
            "granite",
            "grass_block[snowy=false]",
            "gravel",
            "iron_ore",
            "leaf_litter[facing=north,segment_amount=3]",
            "leaf_litter[facing=south,segment_amount=3]",
            "oak_leaves[distance=1,persistent=false,waterlogged=false]",
            "oak_leaves[distance=2,persistent=false,waterlogged=false]",
            "oak_leaves[distance=3,persistent=false,waterlogged=false]",
            "oak_log[axis=y]",
            "stone",
            "water[level=0]",
        ];
        let layers = [
            "gghhgggggg33ggggghhgggggg33ggggghhggggggg3gggghhggggggg44444ghhggggg4444444ghhggg444444444ghhg44443344444hhh444444444444gh444444444444gg44444444444gggg4444444444ggggg4444444ggggg22gg44ggggggggg22gggggggggggggggggggggggggggggg",
            "gghhggggggggggggghhgggggggggggg1hh11ggggggg441hhh111gg4444441hh11144444444411h11444444444411h4444444444441g4444444444444g444444444444444444444444444gg444444444444ggg4444444444gggggg444444gggggggggggggggggggggggggggggggggggggg",
            "gghhgggggggg2ggg1hh1111ggggggg11hh111111ggg44111h111144444441111114444444441111444444444441114444444444441444444444444444444444444444444444444444444gg444444444444ggg4444444444ggggg44444444gggggggggg4gggggggggggggggggggggggggg",
            "ggggh11111gg2gg11111111111gggg11111111111gggg11111111244444411111142244444411114442244444411144422244444414444442444444444444444444444g4444444444444gg444444444444ggg4444444444ggggg4444444ggggggggggg4gggggggggggggggggggggggggg",
            "g1111111111gggg1111111111199gg111111111111ggg1111111121144gg11111112244444411111142244444411144422244444411444442444444g1444444444444gg444444444444ggg4444444444ggggg44444444gggggggg44444ggggggggggggggggggggggggggggggggggggggg",
            "g1111111111gggg11111111111gggg1111111111199gg11111111111gggg11111111111gggg1111111444444gg1111144444444gg1114444884844gg114444888444ggg14444488444ggggg44444444ggggggg444444ggggggggggggggggggggggggggggggggggggggggggggggggggggg",
            "gggg111111ggggg11111111111gggg11111111111gggg11111111111gggg1111111111ggggg111111111gggggg1111111888888gg111110888888ggg111118888888gggggggg88888ggggggggggg88ggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg",
            "gggggggggggggggg1111111ggggggg1111111111ggggg111111111gggggg111111111gggggg11111111gg828gg11111008888888g11111088888888g11ggg8888888gggggggg888888gggggggggg888gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg66",
            "ggggggggggggggggggggggggggggggg11111ggggggggg1111111gggggggg1111111gg22gggg11111gggg2228gg11111000888888g1g1ggg008888883ggggg8888888g33ggggg888888gg33gggggggggggggggggggggggggggggggggggggggggggg6ggggggggggggg66gggggggggggg666",
            "ggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg22ggggggggggggg22gggggggg0000gg82gggggggggg0g88ggggggggggg88g8gg33ggggggggggggg33ggggggggggggggggggggggggggggggggggggggggggg66gggggggggggg666ggggggggggg6666",
            "ggggggg6666gggggggggggg66ggggggggggggg3gggggggggggggg33ggggggggggggg33gggggggggg0ggg3ggggggggg000gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg6ggggggggggggg66gggggggggggg666ggggggggggg6666",
            "gggg666666633ggggggg66666666ggggggggg636666gggggggg333666gggggggggg3gggggggggggg00gggggggggggg00ggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg6ggggggggggggg66gggggggggggg666ggggggggggg6666",
            "ggg66666666636ggggg6666666666gggggg666666666ggggggg636666666gggggg306666666ggggg000gggg66ggggg0gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg66gggggggggggg665ggggggggggg6655",
            "gg666666666666gggg666666666666ggggg6666666666gggggg996666666gggggg366666666gggggg00g666666g0000gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg55ggggggggggggg55gggggggggggg555",
            "gg666666655566gggg666665555666ggggg6665555666gggggg665556666ggggggg66666666ggggggggg66666600000ggggggg66ggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg55gggggggggggg555ggggggggggg5555gggggggggg555555g5555ggg555577",
            "ggg66666555566gggg666665555666ggggg6665555666gggggg665555666ggggggg66556666ggggggggg55666600gggggggggg66gggggggggggggggggggggggggggggggggggggggggggggggggggggggggg555gggggggggg55555ggg5g5ggg555577gg555555555557f5555555555557ba",
            "ggg66666555566ggggg6666555566gggggg6665555666gggggg665555666gggggggg6556666ggggggggg5566660ggggggggggggggggggggggggggggggggggggggggggg5gggggggggg55555ggggggggg5g5577gggggg5555557775555555555577dc5555555555577cf777777555777edc",
        ];
        let origin = BlockPos::new(0,59,0);
        let mut w = GridWorld::flat();
        for (layer, row) in layers.iter().enumerate() {
            for (i, code) in row.chars().enumerate() {
                let p=origin.offset(i as i32%15-7,layer as i32-8,i as i32/15-7);
                w.set(p,palette[code.to_digit(36).unwrap() as usize]);
            }
        }
        for (ids,lake) in [(vec!["water"],true),(vec!["iron_ore","deepslate_iron_ore"],false),
            (vec!["lava"],true),(vec!["gravel"],true),(vec!["oak_log"],false),
            (vec!["obsidian","lava"],false)]
        {
            let (mut b,mut s,_)=fixture();
            s.integrated=true;
            s.pos=origin.bottom_center();
            s.inventory[2]=Some(Item::new("stone_pickaxe",1));
            s.inventory[2].as_mut().unwrap().damage=71;
            s.inventory[5]=Some(Item::new("bucket",2));
            let stage=goal("credits").with("freshWorld",true).with("allowBreak",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last=Json::obj();
            let hint=Json::obj().with("kind","scout").with("lookFor",ids)
                .with("rangedSupply",true).with("seekLake",lake);
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.s("strategy"),Some("rejoin_gravel_gallery"),"{hint} {}",c.last);
            assert_eq!(b.nav.moves.len(),4);
            assert_eq!(b.nav.moves[3].breaks,[origin.offset(-3,0,-1)]);
            assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert_eq!(c.lake_legs,0);
            for (i,m) in b.nav.moves.iter().enumerate() {
                let mut landed=s.clone();
                landed.pos=m.from.bottom_center();
                assert!(vertical::retain_gallery(&landed,&w,&b.nav.moves,i));
            }
        }
    }

    #[test]
    fn interrupted_water_survey_walks_back_up_from_an_anchored_gravel_bed() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = soil_lane(5);
            let p = BlockPos::new(0, 50, 0);
            sim.pos = p.bottom_center();
            for depth in 1..=3 {
                sim.world.set(p.offset(0, -depth, 0), "gravel");
            }
            sim.world.set(p.offset(0, -4, 0), "andesite");
            for i in 0..=2 {
                let step = p.offset(dx * i, i, dz * i);
                for dy in 0..=2 {
                    sim.world.set(step.offset(0, dy, 0), "air");
                }
            }
            let s = sim.snapshot();
            let mut b = Brain::new("qa", "session".into());
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &sim.world, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let water = Json::obj()
                .with("kind", "scout")
                .with("seekLake", true)
                .with("lookFor", vec!["water"]);
            assert!(upwards_step(&s, &sim.world, 0, None).is_none());
            b.scout(&mut c, &s, &sim.world, &stage, &water);
            assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
            assert_eq!(b.nav.goal, Some(Goal::Block(p.offset(dx * 2, 2, dz * 2))));
            assert!(
                !b.nav.settings.allow_break
                    && !b.nav.settings.allow_place
                    && !b.nav.settings.allow_water
            );
            assert_eq!(c.lake_legs, 0);
            sim.world.set(p.offset(0, -4, 0), "air");
            assert!(open_ascent(&s, &sim.world, None, true).is_none());
            assert!(approach_ascent(&s, &sim.world, 0).is_none());
        }
    }

    #[test]
    fn loose_departure_checks_every_layer_and_rejects_unsafe_anchors() {
        let mut w = GridWorld::flat();
        let p = BlockPos::new(0, 64, 0);
        for depth in 1..=8 {
            w.set(
                p.offset(0, -depth, 0),
                ["sand", "red_sand", "gravel"][depth as usize % 3],
            );
            assert!(ascent_departure(&w, p));
            assert!(!footing(&w, p));
        }
        for floor in [
            "gravel",
            "air",
            "water",
            "lava",
            "magma_block",
            "stone_slab[type=bottom]",
        ] {
            w.set(p.offset(0, -9, 0), floor);
            assert!(!ascent_departure(&w, p), "{floor}");
        }
        w.set(p.offset(0, -9, 0), "stone");
        for middle in ["air", "suspicious_gravel", "white_concrete_powder", "water"] {
            w.set(p.offset(0, -3, 0), middle);
            assert!(!ascent_departure(&w, p), "{middle}");
        }
    }

    #[test]
    fn flooded_mine_survey_can_leave_a_stale_gravel_pocket_without_digging() {
        for case in ["water", "iron", "no_place", "no_break", "no_explore"] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.pos.y = 39.;
            s.inventory[0] = Some(Item::new("cobblestone", 2));
            let f = s.feet();
            w.set(f.down(), "gravel");
            for h in 0..4 { w.set(f.offset(0,h,0), "air"); }
            for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
                w.set(f.offset(dx,0,dz), "air");
                w.set(f.offset(dx,2,dz), "air");
                w.set(f.offset(dx,3,dz), "air");
            }
            // The west dip is one block lower. Its three neighbors are
            // open below us, so no rising step exists back out of the dip.
            for (dx,dz) in [(-1,0),(-2,0),(-1,1),(-1,-1),(1,0),(0,1),(0,-1)] {
                w.set(f.offset(dx,-1,dz), "air");
            }
            w.set(f.offset(-1,1,0), "air");
            w.set(f.offset(0,1,-4), "water");
            let stage = goal("credits").with("freshWorld", true)
                .with("allowPlace", case != "no_place").with("allowBreak", case != "no_break")
                .with("explore", case != "no_explore");
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.last_survey = Some(f);
            c.stationary_surveys = 15;
            let hint = Json::obj().with("kind", "scout")
                .with("lookFor", if case == "water" {vec!["water"]} else {vec!["iron_ore"]})
                .with("seekLake", case == "water");
            b.scout(&mut c, &s, &w, &stage, &hint);
            if case.starts_with("no_") {
                assert_ne!(c.last.b("gravelLift"), Some(true), "{case}");
                continue;
            }
            assert_eq!(c.last.b("gravelLift"), Some(true), "{case}: {}", c.last);
            assert_eq!(c.last.s("strategy"), Some("shaft_up"));
            assert!(!b.nav.settings.allow_break && b.nav.settings.allow_place && !b.nav.settings.allow_sprint);
            assert_eq!(b.nav.moves.len(), 3);
            assert_eq!(c.lake_legs, 0);
            w.set(f.down().down(), "air");
            c.next = s.millis + 500;
            b.campaign = Some(c);
            b.campaign_tick(&s, &w);
            assert!(b.nav_task.is_none());
        }
    }

    #[test]
    fn forage_returns_up_supported_gravel_before_a_separate_ceiling_cut() {
        // Series 30. At the pit lip the player can be standing on the
        // first tread, hanging over its edge, or one block below it.
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let pit=BlockPos::new(0,49,0);
            let a=pit.offset(dx,1,dz);
            let b=a.offset(dx,1,dz);
            let top=b.offset(dx,1,dz);
            let head=b.up().up();
            let mut sim=Sim::new(GridWorld::flat(),pit.bottom_center());
            sim.give(0,"iron_pickaxe",1);
            for (p,layers,room) in [(pit,0,3),(a,2,3),(b,4,2),(top,0,2)] {
                for y in 1..=layers {sim.world.set(p.offset(0,-y,0),"gravel");}
                for y in 0..room {sim.world.set(p.offset(0,y,0),"air");}
            }
            sim.world.set(top.down(),"furnace");
            for y in 2..=5 {sim.world.set(top.offset(0,-y,0),"gravel");}
            let stage=goal("credits").with("freshWorld",true).with("allowPlace",false).with("allowBreak",false);
            let next=Json::obj().with("kind","forage").with("lookFor",vec!["wheat","melon"]);
            let mut s=sim.snapshot();
            s.integrated=true;
            let heel=a.bottom_center().sub(Vec3::new(dx as f64*0.68,0.,dz as f64*0.68));
            for pos in [pit.bottom_center(),heel,a.bottom_center()] {
                s.pos=pos;
                let mut brain=Brain::new("qa","session".into());
                start(&mut brain,&s,&sim.world,stage.clone());
                let mut c=brain.campaign.take().unwrap();
                c.last=Json::obj();
                brain.scout(&mut c,&s,&sim.world,&stage,&next);
                assert_eq!(c.last.b("gravelWalk"),Some(true),"{pos:?} {}",c.last);
                let nav=&brain.nav;
                assert_eq!(nav.moves.last().unwrap().to,b);
                assert!(nav.segment_complete && !nav.settings.allow_break && !nav.settings.allow_place
                    && !nav.settings.allow_parkour && !nav.settings.allow_water && !nav.settings.allow_sprint);
                for m in &nav.moves {
                    assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                    assert!(vertical::retain_gravel_walk(&s,&sim.world,m));
                }
                let mut unsupported=sim.world.clone();
                unsupported.set(b.offset(0,-5,0),"air");
                assert!(!vertical::retain_gravel_walk(&s,&unsupported,nav.moves.last().unwrap()));
                c.next=s.millis+1000;
                brain.campaign=Some(c);
                brain.campaign_tick(&s,&unsupported);
                assert!(brain.nav_task.is_none());
            }
            s.pos=b.bottom_center();
            assert!(vertical::gravel_walk(&s,&sim.world,false).is_none());
            let mut brain=Brain::new("qa","session".into());
            let edits=stage.clone().with("allowBreak",true);
            start(&mut brain,&s,&sim.world,edits.clone());
            let mut c=brain.campaign.take().unwrap();
            c.last=Json::obj();
            brain.scout(&mut c,&s,&sim.world,&edits,&next);
            assert_eq!(c.last.s("strategy"),Some("cut_return_step"));
            assert!(brain.nav.settings.allow_break && !brain.nav.settings.allow_place);
            let step=&brain.nav.moves[0];
            assert_eq!(step.to,top);
            assert_eq!(step.breaks,vec![head]);
            assert!(vertical::retain_gravel_walk(&s,&sim.world,step));
            for (q,id) in [(head,"furnace"),(head.up(),"gravel"),(head.up(),"water"),
                (head.offset(dz,0,-dx),"lava"),(b.offset(0,-5,0),"air"),(top.up(),"stone")] {
                let mut changed=sim.world.clone();
                changed.set(q,id);
                assert!(!vertical::retain_gravel_walk(&s,&changed,step),"{q:?} {id}");
                assert!(vertical::gravel_walk(&s,&changed,true).is_none(),"{q:?} {id}");
            }
            sim.world.set(head,"air");
            assert!(vertical::retain_gravel_walk(&s,&sim.world,step));
            s.pos=pit.bottom_center();
            let clear=vertical::gravel_walk(&s,&sim.world,false).unwrap();
            assert_eq!(clear.last().unwrap().to,top);
            assert_eq!(clear.len(),3);
            assert!(clear.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
            s.pos=pit.up().bottom_center();
            assert!(vertical::gravel_walk(&s,&sim.world,false).is_none());
            s.pos=heel;
            sim.world.set(a.offset(0,-3,0),"air");
            assert!(vertical::gravel_walk(&s,&sim.world,false).is_none());
        }
    }

    #[test]
    fn stalled_supply_search_walks_a_settled_pocket_before_cutting_a_riser() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            // A two-high strip of air on gravel, mined through three walls
            // at foot level. No direct ascent, even with permission to dig.
            let f = BlockPos::new(0, 43, 0);
            let side = f.offset(dx, 0, dz);
            let dip = f.offset(dz, 0, -dx);
            let mut sim = Sim::new(GridWorld::flat(), f.bottom_center());
            sim.give(0, "stone_pickaxe", 1);
            for (p, depth) in [
                (f, 3),
                (side, 2),
                (dip, 3),
                (f.offset(-dx, 0, -dz), 3),
                (f.offset(-dz, 0, dx), 2),
            ] {
                for k in 1..=depth {
                    sim.world.set(p.offset(0, -k, 0), "gravel");
                }
                sim.world.set(p, "air");
                sim.world.set(
                    p.up(),
                    if [f, side, dip].contains(&p) {
                        "air"
                    } else {
                        "diorite"
                    },
                );
                sim.world.set(p.up().up(), "diorite");
            }
            sim.world.set(dip.down(), "air");
            sim.world.set(side.offset(dx, -1, dz), "air");
            let mut s = sim.snapshot();
            s.integrated = true;
            let stage = goal("credits")
                .with("freshWorld", true)
                .with("allowBreak", true);
            for next in [
                Json::obj()
                    .with("kind", "scout")
                    .with("lookFor", vec!["iron_ore", "deepslate_iron_ore"]),
                Json::obj()
                    .with("kind", "scout")
                    .with("lookFor", vec!["water"])
                    .with("seekLake", true),
                Json::obj()
                    .with("kind", "forage")
                    .with("lookFor", vec!["wheat", "melon"]),
            ] {
                let mut brain = Brain::new("qa", "session".into());
                s.pos = f.bottom_center();
                start(&mut brain, &s, &sim.world, stage.clone());
                let mut c = brain.campaign.take().unwrap();
                c.last = Json::obj();
                c.last_survey = Some(f);
                brain.scout(&mut c, &s, &sim.world, &stage, &next);
                assert_eq!(c.last.b("gravelRamp"), Some(true), "{}", c.last);
                assert_eq!(brain.nav.moves.len(), 1);
                let walk = &brain.nav.moves[0];
                assert_eq!(walk.to, side);
                assert!(walk.breaks.is_empty() && !brain.nav.settings.allow_break);
                assert!(vertical::retain_ramp(&s, &sim.world, walk));
                let mut changed = sim.world.clone();
                changed.set(side.offset(0, -3, 0), "air");
                assert!(!vertical::retain_ramp(&s, &changed, walk));
                assert!(vertical::gravel_ramp(&s, &changed).is_none());

                s.pos = side.bottom_center();
                brain.scout(&mut c, &s, &sim.world, &stage, &next);
                assert_eq!(c.last.s("strategy"), Some("cut_return_step"), "{}", c.last);
                let m = &brain.nav.moves[0];
                assert!(brain.nav.settings.allow_break);
                assert_eq!(m.kind, crate::path::MoveKind::Ascend);
                assert_eq!(m.breaks.len(), 3);
                assert!(vertical::retain_ramp(&s, &sim.world, m));
                for (p, id) in [
                    (m.to.up().up(), "gravel"),
                    (side.up().up().up(), "water"),
                    (f.down(), "lava"),
                ] {
                    let mut changed = sim.world.clone();
                    changed.set(p, id);
                    assert!(!vertical::retain_ramp(&s, &changed, m), "{p:?} {id}");
                }
                assert_eq!(c.lake_legs, 0);
            }
        }
    }

    #[test]
    fn walk_off_supported_gravel_before_cutting_a_return_step() {
        let mut sim = soil_lane(5);
        let at = BlockPos::new(0,35,0);
        sim.pos = at.bottom_center();
        sim.world.set(at.down(),"gravel");
        for p in [at,at.offset(1,0,0)] {
            sim.world.set(p,"air");
            sim.world.set(p.up(),"air");
        }
        let s = sim.snapshot();
        assert!(upwards_step(&s,&sim.world,1,None).is_none());
        assert_eq!(approach_ascent(&s,&sim.world,1),Some(at.offset(1,0,0)));
        sim.world.set(at.down().down(),"air");
        assert!(approach_ascent(&s,&sim.world,1).is_none());
    }

    #[test]
    fn a_high_cavern_roof_does_not_start_a_horizontal_food_search() {
        let mut sim = soil_lane(5);
        let at = BlockPos::new(0,15,0);
        sim.pos = at.bottom_center();
        for x in -4..=4 { for z in -4..=4 { for y in 0..=12 {
            sim.world.set(at.offset(x,y,z),"air");
        }}}
        let s = sim.snapshot();
        assert!(!buried(&sim.world,at));
        assert!(upwards_step(&s,&sim.world,1,None).is_none());
        let mut b = Brain::new("qa","session".into());
        let stage = goal("credits");
        start(&mut b,&s,&sim.world,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        b.scout(&mut c,&s,&sim.world,&stage,&Json::obj().with("kind","forage"));
        assert_eq!(c.last.s("strategy"),Some("reach_return_step"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        let p = approach_ascent(&s,&sim.world,1).unwrap();
        assert_eq!(p.x.abs().max(p.z.abs()),4);
        sim.pos = p.bottom_center();
        assert!(upwards_step(&sim.snapshot(),&sim.world,1,None).is_some());
    }

    #[test]
    fn depleted_timber_scout_can_leave_a_supported_sand_pocket() {
        // Series 27. The six cells west of the respawn were a level
        // three-layer sand shelf over sandstone. Isolate that one exit.
        for (dx,dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,67.,0.5));
            sim.world.ground = 48;
            let mut s = sim.snapshot();
            s.integrated = true;
            s.health = 4.17;
            s.food = 17;
            s.on_ground = true;
            let f = s.feet();
            for i in 0..=6 {
                let p = f.offset(i*dx,0,i*dz);
                for j in 1..=3 { sim.world.set(p.offset(0,-j,0),"sand"); }
                sim.world.set(p.offset(0,-4,0),"sandstone");
            }
            let stage = goal("credits").with("freshWorld",true)
                .with("allowBreak",false).with("allowPlace",false);
            let next = Json::obj().with("kind","scout").with("lookFor",vec!["oak_log"]);
            for supported in [true,false] {
                if !supported { sim.world.set(f.offset(dx,-4,dz),"air"); }
                let mut b = Brain::new("qa","session".into());
                start(&mut b,&s,&sim.world,stage.clone());
                let mut c = b.campaign.take().unwrap();
                c.last = Json::obj();
                c.last_survey = Some(f);
                c.stationary_surveys = 55;
                b.scout(&mut c,&s,&sim.world,&stage,&next);
                if !supported {
                    assert_ne!(c.last.s("strategy"),Some("leave_forage_pocket"));
                    continue;
                }
                assert_eq!(c.last.s("strategy"),Some("leave_forage_pocket"));
                assert!(b.nav.segment_complete && b.nav.moves.len() >= 2);
                let settings = &b.nav.settings;
                assert!(!settings.allow_break && !settings.allow_place && !settings.allow_sprint
                    && !settings.allow_water && !settings.allow_parkour);
                for m in &b.nav.moves {
                    assert_eq!(m.to,m.from.offset(dx,0,dz));
                    assert!(m.breaks.is_empty() && m.place.is_none() && !m.sprint);
                }
            }
        }
    }

    #[test]
    fn iron_survey_can_leave_a_gravel_heel_without_mining_its_support() {
        for (x,z) in [(0,-1), (0,1), (1,0), (-1,0)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(
                0.5+x as f64*0.241+z as f64*0.069, 64.,
                0.5+z as f64*0.241-x as f64*0.069,
            ));
            sim.give(0,"stone_pickaxe",1);
            let f = sim.snapshot().feet();
            let heel = f.offset(x,0,z);
            let lip = f.offset(z,0,-x);
            sim.world.set(f.down(),"air");
            sim.world.set(heel.down(),"gravel");
            sim.world.set(heel.up().up(),"dirt");
            for p in [f.offset(-x,0,-z),f.offset(-z,0,x)] {
                sim.world.set(p,"dirt");
                sim.world.set(p.up(),"grass_block");
            }
            for i in [3,4] {
                sim.world.set(f.offset(3*z-i*x,-2,-3*x-i*z),"iron_ore");
            }
            let mut s=sim.snapshot();
            s.integrated=true;
            assert!(crate::forage::ledge_support(&s,&sim.world).is_none());
            let stage=goal("credits").with("freshWorld",true);
            let scout=Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"])
                .with("nearbyMatches",2);
            let mut b=Brain::new("qa","session".into());
            start(&mut b,&s,&sim.world,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last=Json::obj();
            c.last_survey=Some(f);
            c.stationary_surveys=35;
            b.scout(&mut c,&s,&sim.world,&stage,&scout);
            assert_eq!(c.last.b("gravelHeel"),Some(true));
            assert_eq!(b.nav.moves.len(),2);
            assert_eq!(b.nav.moves[0].to,f.down());
            assert_eq!(b.nav.moves[1].to,lip);
            assert!(b.nav.segment_complete && !b.nav.settings.allow_break && !b.nav.settings.allow_place
                && !b.nav.settings.allow_sprint && !b.nav.settings.allow_parkour);
            assert!(vertical::retain_heel_exit(&s,&sim.world,&b.nav.moves));
            for (p,id) in [(f.down().down(),"air"),(f.down(),"water"),(lip.up(),"dirt"),
                (lip.down(),"sand"),(lip.offset(z,0,-x),"lava")] {
                let mut changed=sim.world.clone();
                changed.set(p,id);
                assert!(vertical::heel_exit(&s,&changed).is_none(),"{p:?} {id}");
                assert!(!vertical::retain_heel_exit(&s,&changed,&b.nav.moves));
            }
            let mut unsupported=s.clone();
            unsupported.pos=f.bottom_center();
            assert!(vertical::heel_exit(&unsupported,&sim.world).is_none());
            for _ in 0..45 {
                let controls=b.nav.tick(&sim.snapshot(),&sim.world);
                assert!(!controls.attack_hold && !controls.use_click && !controls.sprint);
                sim.apply(&controls);
                if sim.on_ground && sim.snapshot().feet()==lip {break;}
            }
            assert!(sim.on_ground && sim.snapshot().feet()==lip,"{:?}",sim.pos);
            assert_eq!(b.nav.replans,0);
            s=sim.snapshot();
            s.integrated=true;
            assert!(survey_direction(&s,&sim.world,&["iron_ore"],true,0,&[f,lip]).is_some());
        }
    }

    #[test]
    fn desert_edge_returns_to_the_existing_support_without_editing() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.495,64.,0.891));
        let f = sim.snapshot().feet();
        sim.world.set(f.down(),"air");
        let lip = f.offset(0,0,1);
        sim.world.set(lip.down(),"sand");
        let mut b = Brain::new("qa","session".into());
        let stage = goal("credits");
        start(&mut b,&sim.snapshot(),&sim.world,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        b.scout(&mut c,&sim.snapshot(),&sim.world,&stage,&Json::obj().with("kind","forage"));
        assert_eq!(c.last.s("strategy"),Some("recover_footing"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_sprint);
        for _ in 0..15 {
            let controls = b.tick(&sim.snapshot(),&sim.world);
            assert!(!controls.attack_hold && !controls.use_click);
            sim.apply(&controls);
            if sim.snapshot().feet() == lip { break; }
        }
        assert_eq!(sim.snapshot().feet(),lip);
        sim.pos=Vec3::new(0.495,64.,0.891);
        sim.world.set(lip.down().down(),"air");
        assert!(crate::forage::ledge_support(&sim.snapshot(),&sim.world).is_none());
    }

    #[test]
    fn grounded_heel_above_water_rejoins_supported_beach_before_spending_lava_legs() {
        // Series 21. After a water fill, the centre was over a source
        // while the adjacent dry shore was four layers of supported sand.
        for (x,z) in [(0,-1), (0,1), (1,0), (-1,0)] {
            // The four sampled mob distances fit a centre 0.11 blocks
            // beyond the edge and 0.07 blocks off the shore tile's axis.
            let mut sim = Sim::new(GridWorld::flat(),Vec3::new(
                0.5 + x as f64 * 0.39 - z as f64 * 0.07, 64.,
                0.5 + z as f64 * 0.39 + x as f64 * 0.07,
            ));
            let f=sim.snapshot().feet();
            let lip=f.offset(x,0,z);
            for i in -4..=4 {
                for j in -4..=0 {
                    sim.world.set(f.offset(x*j-z*i,-1,z*j+x*i),"water");
                }
            }
            for i in 1..=4 { sim.world.set(lip.offset(0,-i,0),"sand"); }
            sim.world.set(lip.offset(0,-5,0),"sandstone");
            sim.give(0,"water_bucket",1);
            let s=sim.snapshot();
            assert!(s.on_ground && !s.in_water && !crate::forage::safe(&sim.world,f));
            let mut b=Brain::new("qa","session".into());
            let stage=goal("credits");
            start(&mut b,&s,&sim.world,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.lake_legs=40;
            c.last=Json::obj();
            let scout=Json::obj().with("kind","scout").with("seekLake",true).with("lookFor",vec!["lava"]);
            b.scout(&mut c,&s,&sim.world,&stage,&scout);
            assert_eq!(c.last.s("strategy"),Some("recover_footing"));
            assert_eq!(c.lake_legs,40);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place
                && !b.nav.settings.allow_water && !b.nav.settings.allow_sprint);
            for _ in 0..15 {
                let controls=b.tick(&sim.snapshot(),&sim.world);
                assert!(!controls.attack_hold && !controls.use_click);
                sim.apply(&controls);
                assert!(!sim.snapshot().in_water);
                if sim.snapshot().feet()==lip {break;}
            }
            assert_eq!(sim.snapshot().feet(),lip);
            assert!(crate::forage::safe(&sim.world,lip));
            let mut no_contact=s.clone();
            no_contact.pos=f.bottom_center();
            assert!(crate::forage::ledge_support(&no_contact,&sim.world).is_none());
            let mut wet=s.clone();
            wet.in_water=true;
            assert!(crate::forage::ledge_support(&wet,&sim.world).is_none());
            sim.world.set(lip.offset(0,-5,0),"air");
            assert!(crate::forage::ledge_support(&s,&sim.world).is_none());
        }
    }

    #[test]
    fn escape_a_mud_ceiling_from_partial_mud_footing() {
        let (mut b, mut s, mut w) = fixture();
        s.health = 8.;
        s.food = 17;
        let p = s.feet();
        w.set(p.down(), "mud");
        s.pos.y -= 0.125;
        for dx in -2..=2 {
            for dz in -2..=2 {
                for y in 0..=3 {
                    if y >= 2 || dx != 0 || dz != 0 {
                        w.set(p.offset(dx,y,dz), "mud");
                    }
                }
            }
        }
        let stage = goal("credits");
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind","forage"));
        assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
        let m = &b.nav.moves[0];
        assert_eq!(m.from, p);
        assert!(m.breaks.iter().all(|q| q.y > p.y));
    }

    #[test]
    fn return_uses_open_stairs_beyond_a_side_tunnel_before_digging() {
        let mut sim = soil_lane(6);
        let start = BlockPos::new(0, 55, 0);
        sim.pos = start.bottom_center();
        for x in 0..=5 {
            let q = start.offset(x, (x-2).max(0), 0);
            for y in 0..=2 { sim.world.set(q.offset(0,y,0), "air"); }
        }
        let exit = start.offset(8,6,0);
        assert_eq!(open_ascent(&sim.snapshot(), &sim.world, Some(exit), true), Some(start.offset(5,3,0)));
        sim.world.set(start.offset(2,0,0), "lava");
        assert_eq!(open_ascent(&sim.snapshot(), &sim.world, Some(exit), true), None);
    }

    #[test]
    fn only_authorized_fresh_credits_attempts_use_an_available_bed() {
        for (fresh, shelter, objective, use_bed) in [
            (true, true, "credits", true), (false, true, "credits", false),
            (true, false, "credits", false), (true, true, "dragon", false),
        ] {
            let (mut b, mut s, mut w) = fixture();
            let foot = s.feet().offset(2,0,0);
            w.set(foot, "red_bed[facing=east,occupied=false,part=foot]");
            w.set(foot.offset(1,0,0), "red_bed[facing=east,occupied=false,part=head]");
            s.day_time = Some(16000);
            s.can_sleep_now = Some(true);
            s.block_reach = 4.5;
            s.crosshair = Some(crate::snapshot::Crosshair::Block { pos: foot, face: [0,1,0] });
            start(&mut b, &s, &w, goal(objective).with("freshWorld",fresh).with("autoShelter",shelter));
            b.campaign_tick(&s, &w);
            let c = b.campaign.as_mut().unwrap();
            assert_eq!(c.phase == "resting", use_bed);
            if use_bed {
                let aim = c.gold_controls(&s, &w).unwrap();
                assert!(aim.yaw.is_some() && !aim.use_click);
                s.tick += 1;
                s.millis += 50;
                b.campaign_tick(&s, &w);
                let c = b.campaign.as_mut().unwrap();
                assert!(c.gold_controls(&s, &w).unwrap().use_click);
                assert!(c.gold_controls(&s, &w).is_none());
            }
        }
    }

    #[test]
    fn basalt_diagnostics_only_follow_the_current_nether_session() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits").with("freshWorld", true));
        let c = b.campaign.as_mut().unwrap();
        assert_eq!(c.report(&s).get("basaltCrossing"), Some(&Json::Null));
        s.dimension = "minecraft:the_nether".into();
        // A snapshot may precede the campaign's dimension reset.
        assert_eq!(c.report(&s).get("basaltCrossing"), Some(&Json::Null));
        c.dimension.clone_from(&s.dimension);
        s.integrated = true;
        let _ = c.sea.next(&s, &w, false);
        let baseline = c.sea.report();
        assert_eq!(baseline.b("apron"), Some(false));
        assert_eq!(c.report(&s).get("basaltCrossing"), Some(&baseline));
        assert_eq!(c.sea.report(), baseline);
        s.in_world = false;
        assert_eq!(c.report(&s).get("basaltCrossing"), Some(&Json::Null));
    }

    #[test]
    fn sleeping_quiets_pending_actions_and_reports_independent_observations() {
        let (mut b, mut s, w) = fixture();
        start(&mut b, &s, &w, goal("credits").with("freshWorld",true).with("autoShelter",true));
        s.day_time = Some(15000);
        s.can_sleep_now = Some(true);
        s.sleeping_head = Some(s.feet());
        b.pending_look = Some((45., 45.));
        assert_eq!(tick(&mut b, &mut s, &w, 50), Controls::idle());
        let report = b.campaign.as_ref().unwrap().report(&s);
        assert_eq!(report.s("phase"), Some("sleeping"));
        assert_eq!(report.i("dayTime"), Some(15000));
        assert_eq!(report.b("canSleepNow"), Some(true));
        assert_eq!(report.get("sleepingHead"), Some(&Json::from(s.feet().arr())));
        s.sleeping_head = None;
        s.can_sleep_now = None;
        s.day_time = None;
        let stale = b.campaign.as_ref().unwrap().report(&s);
        for field in ["sleepingHead","dayTime","canSleepNow"] {
            assert_eq!(stale.get(field), Some(&Json::Null));
        }
    }

    #[test]
    fn fresh_iron_scout_reuses_a_stair_after_resupplying_wood() {
        let (mut b, mut s, mut w) = fixture();
        let floor = s.feet();
        for n in 1..=12 {
            w.set(floor.offset(n,n-1,0), "stone");
        }
        let top = floor.offset(12,12,0);
        s.inventory[0] = Some(Item::new("raw_iron", 2));
        let mut pick = Item::new("stone_pickaxe", 1);
        pick.max_damage = 131;
        s.inventory[1] = Some(pick);
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b,&s,&w,stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        c.stair_exit = Some((s.dimension.clone(), top));
        let hint = |id: &str| Json::obj().with("kind","scout").with("lookFor",vec![id]);
        b.scout(&mut c,&s,&w,&stage,&hint("oak_log"));
        b.nav.stop();
        b.nav_task = None;
        s.pos = top.bottom_center();
        s.inventory[2] = Some(Item::new("oak_log", 3));
        s.tick += 800;
        s.millis += 40000;
        c.revisit.observe(&s);
        b.scout(&mut c,&s,&w,&stage,&hint("iron_ore"));
        assert_eq!(c.last.s("strategy"), Some("revisit_iron"));
        assert_eq!(b.nav.goal, Some(Goal::Block(floor)));
        assert_eq!(b.nav.moves.len(),12);
        assert!(b.nav.segment_complete);
        assert!(!b.nav.settings.allow_place && !b.nav.settings.allow_break && !b.nav.settings.allow_sprint);
    }

    #[test]
    fn lake_scout_returns_through_seven_block_probe_to_a_low_stair_entrance() {
        let mut sim = soil_lane(4);
        let foot = BlockPos::new(815, 49, 742);
        let start_pos = foot.offset(7, 0, 0);
        let exit = foot.offset(0, 4, 4);
        sim.pos = start_pos.bottom_center();
        for x in 0..=7 {
            for y in 0..=1 { sim.world.set(foot.offset(x, y, 0), "air"); }
        }
        for z in 1..=4 {
            for y in 0..=2 { sim.world.set(foot.offset(0, z+y, z), "air"); }
        }
        let s = sim.snapshot();
        assert!(!dry_route(&sim.world, start_pos, exit));
        assert_eq!(open_ascent(&s, &sim.world, Some(exit), false), None);
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &sim.world, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.stair_exit = Some((s.dimension.clone(), exit));
        let hint = Json::obj().with("kind", "scout").with("seekLake", true).with("lookFor", vec!["gravel"]);
        c.last = Json::obj();
        b.scout(&mut c, &s, &sim.world, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
        assert_eq!(b.nav.goal, Some(Goal::Block(foot)));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);

        sim.pos = foot.bottom_center();
        b.scout(&mut c, &sim.snapshot(), &sim.world, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
        assert_eq!(b.nav.moves[0].breaks, vec![foot.up().up()]);
        assert_eq!(b.nav.moves[0].to, foot.offset(0, 1, 1));
        sim.world.set(foot.up().up(), "air");
        sim.pos = foot.offset(0, 1, 1).bottom_center();
        b.scout(&mut c, &sim.snapshot(), &sim.world, &stage, &hint);
        assert_eq!(b.nav.goal, Some(Goal::Block(exit)));
        assert!(!b.nav.settings.allow_break);
        assert_eq!(c.lake_legs, 0);

        sim.world.set(foot.up().up(), "stone");
        for hazard in ["lava", "water", "gravel"] {
            sim.world.set(foot.offset(0, 3, 0), hazard);
            assert_eq!(open_ascent(&s, &sim.world, Some(exit), true), None, "{hazard}");
        }
        sim.world.set(foot.offset(0, 3, 0), "stone");
        sim.world.set(foot.offset(3, 0, 0), "lava");
        assert_eq!(open_ascent(&s, &sim.world, Some(exit), true), None);
    }

    #[test]
    fn food_search_recovers_from_a_missing_tread_after_repeated_failures() {
        let mut sim = soil_lane(4);
        let start_pos = BlockPos::new(0, 60, 0);
        sim.pos = start_pos.bottom_center();
        sim.world.set(start_pos, "air");
        sim.world.set(start_pos.up(), "air");
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits");
        start(&mut b, &sim.snapshot(), &sim.world, stage.clone());
        let hint = Json::obj().with("kind", "forage").with("seekLake", true);
        for i in 0..4 {
            let mut c = b.campaign.take().unwrap();
            c.retries = 9;
            if i == 0 {
                c.stair_exit = Some((sim.snapshot().dimension.clone(), BlockPos::new(4, 64, 0)));
            }
            c.last = Json::obj().with("next", hint.clone());
            let old = sim.snapshot().feet();
            b.scout(&mut c, &sim.snapshot(), &sim.world, &stage, &hint);
            assert_eq!(c.lake_legs, 0);
            if i < 3 {
                assert_eq!(
                    c.last.s("strategy"),
                    Some("cut_return_step"),
                    "i={i} old={old:?} {}",
                    c.last
                );
                assert_eq!(b.nav.moves.len(), 1);
                let m = &b.nav.moves[0];
                assert_eq!(m.kind, crate::path::MoveKind::Ascend);
                assert!(m.breaks.iter().all(|p| p.y > old.y));
            } else {
                assert_eq!(c.last.s("strategy"), Some("leave_stone_stair"));
                assert!(!b.nav.settings.allow_break);
            }
            b.campaign = Some(c);
            for _ in 0..180 {
                let controls = b.tick(&sim.snapshot(), &sim.world);
                sim.apply(&controls);
                if b.nav_task.is_none() {
                    break;
                }
            }
            assert_eq!(sim.snapshot().feet().y, old.y + 1, "{} {:?}", b.nav.status(), sim.pos);
            assert!(sim.world.block(old.down()).unwrap().standable());
        }
        assert_eq!(sim.snapshot().feet().y, 64);
    }

    // Reproduce the end of the observed staircase: coal in the only
    // headroom cell, worked-out picks and a descending tunnel behind.
    fn exhausted_wood_scout() -> Sim {
        let mut w = GridWorld::flat();
        w.ground = 89;
        let p = BlockPos::new(804, 82, 799);
        for q in [p, p.up(), p.offset(0, -1, 1), p.offset(0, 0, 1), p.offset(0, 1, 1)] {
            w.set(q, "air");
        }
        for q in [p.up().up(), p.offset(0, 1, -1), p.offset(0, 2, -1), p.offset(1, 2, -1)] {
            w.set(q, "coal_ore");
        }
        let mut sim = Sim::new(w, Vec3::new(804.489, 82., 799.637));
        for (i, damage) in [128, 128, 128, 130, 128, 57].into_iter().enumerate() {
            sim.give(i, if i == 5 { "wooden_pickaxe" } else { "stone_pickaxe" }, 1);
            let pick = sim.inventory[i].as_mut().unwrap();
            pick.damage = damage;
            pick.plain_tool = false; // Protected tools cannot fund the hand-dug escape.
        }
        sim.selected = 5;
        sim.give(6, "cobblestone", 64);
        sim
    }

    #[test]
    fn iron_timber_scout_stays_latched_above_the_climb_boundary_with_a_wooden_spare() {
        let (mut b, mut s, w) = fixture();
        s.integrated = true;
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        s.pos.y = 36.;
        for (slot, id, left) in [(0, "stone_pickaxe", 119), (1, "wooden_pickaxe", 56)] {
            let mut pick = Item::new(id, 1);
            pick.damage = pick.max_damage - left;
            s.inventory[slot] = Some(pick);
        }
        s.inventory[2] = Some(Item::new("jungle_planks", 1));
        c.stair_exit = Some((s.dimension.clone(), BlockPos::new(0, 64, 0)));
        assert!(!c.reserve_return(&s, &stage), "general climb counts the wooden spare");
        let timber = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"])
            .with("returnForHandles", true);
        b.scout(&mut c, &s, &w, &stage, &timber);
        s.pos.y = 38.;
        assert!(c.reserve_return(&s, &stage));
        c.stair_exit = None;
        assert!(c.reserve_return(&s, &stage));
        s.inventory[3] = Some(Item::new("birch_planks", 1));
        assert!(!c.reserve_return(&s, &stage));
    }

    #[test]
    fn climb_budget_survives_a_midway_coal_receipt_until_real_restock() {
        let (mut b,mut s,w)=fixture();
        s.integrated=true;
        let stage=goal("credits").with("freshWorld",true);
        start(&mut b,&s,&w,stage.clone());
        let c=b.campaign.as_mut().unwrap();
        c.stair_exit=Some((s.dimension.clone(),BlockPos::new(0,88,0)));
        for (i,(id,left)) in [("iron_pickaxe",17),("stone_pickaxe",70),("wooden_pickaxe",56),("stone_pickaxe",3)].into_iter().enumerate() {
            let mut pick=Item::new(id,1);
            pick.damage=pick.max_damage-left;
            s.inventory[i]=Some(pick);
        }
        assert!(!c.reserve_return(&s,&stage),"all spare picks contribute");
        s.pos.y=52.;
        assert!(c.reserve_return(&s,&stage));
        s.pos.y=72.;
        s.inventory[4]=Some(Item::new("coal",2));
        assert!(c.reserve_return(&s,&stage));
        s.inventory[5]=Some(Item::new("stick",1));
        assert!(c.reserve_return(&s,&stage));
        s.inventory[6]=Some(Item::new("oak_log",1));
        assert!(!c.reserve_return(&s,&stage));
        s.inventory[6]=None;
        assert!(!c.reserve_return(&s,&stage));
        s.pos.y=52.;
        assert!(!c.reserve_return(&s,&stage.clone().with("allowBreak",false)));
        s.integrated=false;
        assert!(!c.reserve_return(&s,&stage));
    }

    #[test]
    fn exhausted_wood_scout_executes_a_hand_dug_bypass_and_resumes_climbing() {
        let mut sim = exhausted_wood_scout();
        let origin = sim.snapshot().feet();
        assert!(upwards_step(&sim.snapshot(), &sim.world, 1, None).is_none());
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits").with("freshWorld", true).with("allowPlace", true);
        start(&mut b, &sim.snapshot(), &sim.world, stage.clone());
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
        for dy in 0..=1 {
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            b.scout(&mut c, &sim.snapshot(), &sim.world, &stage, &hint);
            assert_eq!(c.last.s("strategy"), Some("cut_return_step"), "{}", c.last);
            assert_eq!(b.nav.moves.len(), 1);
            let m = &b.nav.moves[0];
            assert_eq!(m.to.y, origin.y + dy);
            assert!(!m.breaks.contains(&origin.up().up()));
            assert!(!b.nav.settings.allow_place);
            assert!(c.resurvey > sim.snapshot().millis + 12000);
            b.campaign = Some(c);
            for _ in 0..600 {
                let controls = b.tick(&sim.snapshot(), &sim.world);
                sim.apply(&controls);
                if b.nav_task.is_none() {
                    break;
                }
            }
            assert!(b.nav_task.is_none(), "{}", b.nav.status());
            assert_eq!(
                sim.snapshot().feet().y,
                origin.y + dy,
                "{} {:?}",
                b.nav.status(),
                sim.pos
            );
            assert_ne!(sim.snapshot().feet(), origin);
            assert_eq!(sim.world.state(origin.up().up()), "coal_ore");
            assert!(sim.world.block(origin.down()).unwrap().standable());
            assert_eq!(sim.selected, 6);
        }
        assert!(sim.tick > 600);
    }

    #[test]
    fn exhausted_scout_requires_permission_and_a_safe_adjacent_ascent() {
        let mut sim = exhausted_wood_scout();
        let s = sim.snapshot();
        for stage in [
            goal("credits").with("freshWorld", true).with("allowBreak", false),
            goal("credits").with("allowBreak", true).with("freshWorld", false),
        ] {
            let mut b = Brain::new("qa", "session".into());
            start(&mut b, &s, &sim.world, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            b.scout(
                &mut c,
                &s,
                &sim.world,
                &stage,
                &Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]),
            );
            assert!(b.nav_task.is_none());
            assert_eq!(b.pending_select, None);
        }
        let p = s.feet();
        for hazard in ["water", "lava", "gravel", "chest", "iron_ore"] {
            for dx in [-1, 1] {
                sim.world.set(p.offset(dx, 2, 0), hazard);
            }
            assert!(lateral_escape(&s, &sim.world).is_none(), "{hazard}");
        }
    }

    #[test]
    fn bypass_a_dungeon_ceiling_without_cutting_it_or_an_aquifer() {
        let mut sim = soil_lane(5);
        let at = BlockPos::new(0,35,0);
        sim.pos = at.bottom_center();
        sim.give(0,"stone_pickaxe",1);
        for x in -3..=3 { for z in -3..=3 {
            sim.world.set(at.offset(x,2,z),"mossy_cobblestone");
        }}
        sim.world.set(at,"air");
        sim.world.set(at.up(),"air");
        let s = sim.snapshot();
        assert!(upwards_step(&s,&sim.world,1,None).is_none());
        let m = lateral_escape(&s,&sim.world).unwrap();
        assert_eq!(m.to.y,at.y);
        assert!(m.breaks.iter().all(|p| p.y >= at.y && p.y <= at.y+1));
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            sim.world.set(at.offset(2*x,1,2*z),"water");
        }
        assert!(lateral_escape(&s,&sim.world).is_none());
    }

    #[test]
    fn daylight_does_not_trap_a_hungry_player_inside_an_open_pit() {
        let (mut b,s,mut w)=fixture();
        let p=s.feet();
        for x in -6..=6 { for z in -6..=6 {
            if x==0 && z==0 { continue; }
            w.set(p.offset(x,0,z),"dirt");
            w.set(p.offset(x,1,z),"grass_block");
        }}
        let stage=goal("credits").with("freshWorld",true);
        start(&mut b,&s,&w,stage.clone());
        let mut c=b.campaign.take().unwrap();
        c.last=Json::obj();
        for _ in 0..3 {
            b.scout(&mut c,&s,&w,&stage,&Json::obj().with("kind","forage"));
        }
        assert_eq!(c.last.s("strategy"),Some("cut_return_step"));
        assert_eq!(b.nav.moves[0].to.y,p.y+1);
        assert_eq!(b.nav.moves[0].breaks.len(),1);
    }

    #[test]
    fn food_scout_never_digs_through_a_build_fluid_or_unapproved_terrain() {
        for (allow, roof) in [
            (false, "dirt"),
            (true, "furnace"),
            (true, "lava"),
            (true, "sand"),
            (true, "water"),
        ] {
            let (mut b, s, mut w) = fixture();
            for x in -16..=16 {
                for z in -16..=16 {
                    for y in 64..=67 {
                        w.set(BlockPos::new(x, y, z), "dirt");
                    }
                }
            }
            w.set(s.feet(), "air");
            w.set(s.feet().up(), "air");
            w.set(s.feet().up().up(), roof);
            let stage = goal("credits").with("allowBreak", allow);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.stair_exit = Some((s.dimension.clone(), s.feet().offset(4, 4, 0)));
            let hint = Json::obj().with("kind", "forage");
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert!(b.nav_task.is_none(), "{roof} {}", c.last);
        }
    }

    #[test]
    fn timber_survey_keeps_the_dry_prefix_when_the_shortcut_has_no_slice_left() {
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            let (_,mut s,mut w) = fixture();
            s.integrated = true;
            let f = s.feet();
            let at = |x,y,z| f.offset(dx*x-dz*z, y, dz*x+dx*z);
            // A long visible trunk beyond the survey stride and a dry
            // shallow depression that the optional shortcut may jump.
            w.set(f,"short_grass");
            for z in -7..=7 { w.set(at(4,-1,z),"air"); }
            for y in 0..5 { w.set(at(26,y,0),"oak_log"); }
            let (p,moves) = crate::forage::Forage::default()
                .tree_route(&s,&w,&["oak_log"],16.,None).unwrap();
            assert!(moves.iter().any(|m|m.to.y < f.y));
            assert!(p.dist_sqr(f) <= 16*16 && p.dist_sqr(at(26,0,0)) < f.dist_sqr(at(26,0,0)));
            let kept = crate::path::with_tick_budget(std::time::Duration::ZERO, ||
                tree_leg(&s,&w,&Goal::Block(p),moves,2));
            assert_eq!(kept.first().unwrap().from, f);
            assert_eq!(kept.last().unwrap().to, p);
            assert!(kept.iter().all(|m| m.breaks.is_empty() && m.place.is_none()
                && crate::forage::safe(&w,m.to) && m.kind != crate::path::MoveKind::Parkour));
        }
    }

    #[test]
    fn first_empty_timber_landing_does_not_retrace_a_short_downhill_leg() {
        // A dry six-block leg from a higher shelf, then no A* slice
        // left after the timber scan. A rising step exists behind us.
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w) = fixture();
            s.integrated = true;
            s.pos.y = 80.;
            w.ground = 80;
            let here = s.feet();
            let at = |x,y,z| here.offset(x*dx-z*dz,y,x*dz+z*dx);
            for x in -10..0 {
                for z in -10..=10 { w.set(at(x,0,z),"grass_block"); }
            }
            let prior = at(-6,1,0);
            let stage = goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            assert!(!c.timber_history.clustered(&s,prior));
            c.last_survey = Some(prior);
            s.tick += 100;
            let hint = Json::obj().with("kind","scout").with("rangedSupply",true)
                .with("nearbyMatches",0).with("lookFor",vec!["oak_log","birch_log","warped_stem"]);
            for _ in 0..3 {
                let from = s.feet();
                c.last = Json::obj().with("next",hint.clone());
                crate::path::with_tick_budget(std::time::Duration::ZERO, ||
                    b.scout(&mut c,&s,&w,&stage,&hint));
                assert_eq!(c.last.s("strategy"),Some("leave_timber_pocket"),"{}",c.last);
                assert!(b.nav.moves.iter().all(|m|forage_exit::retain_timber_step(&s,&w,m)));
                assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
                let end = b.nav.moves.last().unwrap().to;
                assert!(horizontal_dist_sqr(end,prior)>horizontal_dist_sqr(from,prior));
                s.pos=end.bottom_center();
                s.tick+=100;
                b.nav_task=None;
            }
            assert!(horizontal_dist_sqr(s.feet(),here)>=144);
        }
    }

    #[test]
    fn grounded_handle_return_escapes_a_failed_trunk_approach_on_a_grassy_slope() {
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            let (mut b,mut s,mut w) = fixture();
            s.integrated = true;
            s.pos.y = 78.;
            s.food = 18;
            s.inventory[0] = Some(Item::new("stone_pickaxe",1));
            s.inventory[1] = Some(Item::new("wooden_pickaxe",1));
            let f = s.feet();
            let at = |x,y,z| f.offset(dx*x-dz*z, y, dz*x+dx*z);
            w.ground = f.y - 2;
            for x in -9..=9 {
                for z in -9..=9 {
                    let y = if z < 0 || z == 0 && x > 0 { -1 } else if x < -1 && z >= 2 { 1 } else { 0 };
                    w.set(at(x,y-1,z),"grass_block");
                    for h in -2..y-1 { w.set(at(x,h,z),"dirt"); }
                }
            }
            for (x,y,z) in [(0,0,0),(0,-1,-1),(-1,0,1),(1,0,2)] {
                w.set(at(x,y,z),"short_grass");
            }
            // Unlike an empty bearing, a trunk hit used to suppress
            // the local reversible outlet even on a repeated failure.
            for y in 0..=4 { w.set(at(0,y,8),"oak_log"); }
            let stage = goal("credits").with("freshWorld",true).with("allowBreak",true);
            let hint = Json::obj().with("kind","scout").with("returnForHandles",true)
                .with("nearbyMatches",0).with("lookFor",vec!["oak_log","birch_log","crimson_stem"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.heading = 0;
            c.last_survey = Some(f);
            crate::path::with_tick_budget(std::time::Duration::ZERO, ||
                b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("leave_timber_pocket"));
            assert!(b.nav.segment_complete && b.nav.moves.len() >= 2);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place
                && !b.nav.settings.allow_water && !b.nav.settings.allow_sprint);
            assert!(b.nav.moves.iter().all(|m|forage_exit::retain_timber_step(&s,&w,m)));
        }
    }

    #[test]
    fn pinned_tree_scout_chooses_a_dry_shortcut_only_when_allowed() {
        for enabled in [false, true] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            for z in -8..=8 {
                w.set(s.feet().offset(4, -1, z), "air");
            }
            for y in 0..5 {
                w.set(s.feet().offset(15, y, 0), "oak_log");
            }
            let stage = goal("credits").with("freshWorld", true).with("allowParkour", enabled);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.s("strategy"), Some("tree_waypoint"));
            assert!(!b.nav.moves.is_empty());
            assert_eq!(b.nav.moves.iter().any(|m| m.kind == crate::path::MoveKind::Parkour), enabled);
        }
    }

    #[test]
    fn surface_shortcuts_obey_campaign_and_navigation_opt_outs() {
        for key in [
            "ready",
            "global",
            "allowParkour",
            "allowSprint",
            "hungry",
            "unarmored",
        ] {
            let (mut b, mut s, w) = fixture();
            s.integrated = true;
            if key != "unarmored" {
                s.inventory[38] = Some(Item::new("iron_chestplate", 1));
            }
            if key == "hungry" {
                s.food = 15;
            }
            if key == "global" {
                b.extra.settings.allow_parkour = false;
            }
            let stage = goal("credits").with("freshWorld", true);
            let mut args = Json::obj().with("stages", vec![stage]);
            if key.starts_with("allow") {
                args.set(key, false);
            }
            start(&mut b, &s, &w, args);
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let stage = c.stages[0].clone();
            b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind", "forage"));
            assert_eq!(c.last.s("strategy"), Some("surface_forage"), "{key}");
            assert_eq!(
                b.nav.settings.surface_parkour,
                matches!(key, "ready" | "unarmored"),
                "{key}"
            );
            assert_eq!(
                b.nav.settings.allow_parkour,
                matches!(key, "ready" | "unarmored"),
                "{key}"
            );
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
            if matches!(key, "ready" | "unarmored") {
                assert!(b.nav.settings.allow_sprint);
            }
        }
    }

    #[test]
    fn corner_stair_and_low_village_treads_allow_level_foraging_only() {
        for (block,offset) in [
            ("smooth_sandstone_stairs[facing=west,half=bottom,shape=outer_right,waterlogged=false]", 0.5),
            ("sandstone_slab[type=bottom,waterlogged=false]", 0.5),
            ("farmland[moisture=7]", 0.0625),
        ] {
            let (_,mut s,mut w) = fixture();
            let f = BlockPos::new(-13,64,11);
            s.pos = f.bottom_center().add(Vec3::new(0.3724,-offset,0.48028));
            s.on_ground = true;
            s.integrated = true;
            w.ground = 61;
            w.set(f.down(),block);
            for n in 1..=6 {
                let p = f.offset(-n,0,0);
                w.set(p.down(),if n == 1 {
                    "smooth_sandstone_stairs[facing=north,half=bottom,shape=straight,waterlogged=false]"
                } else { "farmland[moisture=7]" });
                if n >= 2 { w.set(p,"wheat[age=4]"); }
            }
            assert_eq!(crate::forage::survey_feet(&s,&w),f);
            assert_eq!(crate::path::executor::standing_pos(&s,&w),f);
            let route = |w: &GridWorld| forage_exit::route(&s,w,8.,&Default::default());
            let moves = route(&w).unwrap_or_else(||panic!("no exit from {block}"));
            assert_eq!(moves[0].from,f);
            assert!(moves.len() >= 2);
            assert!(moves.iter().all(|m| m.to.y == f.y && m.place.is_none() && m.breaks.is_empty()));
            for hazard in ["stone","water","lava"] {
                let mut obstructed = w.clone();
                obstructed.set(f.offset(-1,1,0),hazard);
                assert!(route(&obstructed).is_none());
            }
            let mut steep = w.clone();
            steep.set(f.offset(-1,0,0),"stone");
            assert!(route(&steep).is_none());
            for bad in ["smooth_sandstone_stairs[half=top]", "oak_slab[type=bottom,waterlogged=true]",
                "stone", "oak_stairs[half=bottom,waterlogged=true]"] {
                w.set(f.down(),bad);
                assert_eq!(crate::forage::survey_feet(&s,&w),s.feet());
                assert!(route(&w).is_none());
            }
        }
    }

    #[test]
    fn dry_village_pier_reports_supported_feet_through_survey_handoff() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            let f = BlockPos::new(-17,63,-21);
            let at = |forward,side| f.offset(dx*forward+dz*side,0,dz*forward-dx*side);
            s.pos=f.bottom_center().add(Vec3::new(0.155*dx as f64,-0.0625,0.155*dz as f64));
            s.on_ground=true;
            s.integrated=true;
            w.ground=61;
            for n in -12..=12 {
                for side in -12..=12 {
                    let p = at(n,side);
                    w.set(p.down().down(),"water");
                    let floor=if (0..=2).contains(&side) {
                        if (side==1 && n<=1) || (n==2 && side!=1) { "grass_block" } else { "dirt_path" }
                    } else { "water" };
                    w.set(p.down(),floor);
                }
            }
            s.inventory[0] = Some(Item::new("water_bucket",1));
            s.inventory[1] = Some(Item::new("diamond_pickaxe",1));
            assert_eq!(s.feet(), f.down());
            assert_eq!(crate::forage::survey_feet(&s,&w),f);
            assert_eq!(crate::path::executor::standing_pos(&s,&w),f);
            assert!(!return_path::safe(&s,&w,f),"no mining permission from a path");
            let frontier = crate::forage::Forage::default().frontier(&s,&w,0,10.,None).unwrap();
            assert!(frontier.y==f.y && crate::forage::safe(&w,frontier));
            let mut airborne=s.clone();
            airborne.on_ground=false;
            assert_eq!(crate::forage::survey_feet(&airborne,&w),airborne.feet());
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last=Json::obj();
            c.last_survey=Some(f);
            c.stationary_surveys=1;
            let hint=Json::obj().with("kind","scout").with("lookFor",vec!["obsidian","lava"]);
            crate::path::with_tick_budget(std::time::Duration::ZERO,||b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("leave_bank_pocket"),"{}",c.last);
            assert_eq!(b.nav.moves.first().unwrap().from,f);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert!(b.nav.moves.last().unwrap().to.dist_sqr(f)>=9);
            for m in &b.nav.moves {
                assert!(m.breaks.is_empty() && m.place.is_none());
                assert!(return_path::surface_step(&s,&w,m.from,m.to,m.kind).is_some());
                assert!(return_path::surface_step(&s,&w,m.to,m.from,m.kind).is_some());
            }
            let first=&b.nav.moves[0];
            w.set(first.to.down(),"water");
            assert!(return_path::surface_step(&s,&w,first.from,first.to,first.kind).is_none());
            for bad in ["air","water","oak_slab[type=bottom]","stone"] {
                w.set(f.down(),bad);
                assert_eq!(crate::forage::survey_feet(&s,&w),s.feet());
            }
        }
    }

    #[test]
    fn forage_alternating_on_a_small_island_checks_a_supplied_crossing() {
        for water in [false, true] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
            let f = s.feet();
            for x in [-1, 1, 2, 3, 4, 5, 6] {
                w.set(f.offset(x, -1, 0), "water");
            }
            for x in 7..=9 { w.set(f.offset(x, -1, 0), "grass_block"); }
            let stage = goal("credits").with("freshWorld", true).with("allowWater", water);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            let hint = Json::obj().with("kind", "forage");
            for (i, z) in [4, 0, 4, 0].into_iter().enumerate() {
                s.tick += 35;
                s.pos = f.offset(0, 0, z).bottom_center();
                c.last = Json::obj();
                b.scout(&mut c, &s, &w, &stage, &hint);
                assert_eq!(c.phase == "island_departure", water && i == 3);
            }
            assert_eq!(c.lake_legs, 0);
        }
    }

    #[test]
    fn forage_on_open_ground_uses_a_dry_height_specific_goal() {
        let (mut b, s, w) = fixture();
        let stage = goal("credits");
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let hint = Json::obj().with("kind", "forage");
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("surface_forage"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        assert_eq!(
            c.last.get("destination").unwrap().as_array().unwrap()[1].as_i64(),
            Some(64)
        );
    }

    #[test]
    fn bucket_survey_keeps_its_course_when_prey_appears() {
        let route = |herd: bool| {
            let (mut b, mut s, w) = fixture();
            s.inventory[0] = Some(Item::new("bucket", 2));
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            let hint = Json::obj().with("kind", "scout").with("seekLake", true)
                .with("lookFor", vec!["minecraft:water"]);
            let mut path = Vec::new();
            for i in 0..4 {
                if herd && i == 1 {
                    s.entities.push(EntityInfo {
                        id: 22, uuid: "22".into(), kind: "minecraft:cow".into(), alive: true,
                        width: 0.9, height: 1.4, pos: s.pos.add(Vec3::new(-19., 0., 0.)), ..Default::default()
                    });
                }
                c.last = Json::obj();
                b.scout(&mut c, &s, &w, &stage, &hint);
                let Some(Goal::Block(dest)) = b.nav.goal.clone() else { panic!("expected dry tread") };
                assert!(!b.nav.settings.allow_water && !b.nav.settings.allow_place);
                path.push(dest);
                s.pos = dest.bottom_center();
                s.tick += 100;
            }
            path
        };
        assert_eq!(route(false), route(true));
    }

    #[test]
    fn exhausted_food_search_tracks_the_pasture_across_a_forested_bank() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.food=12;
            s.health=14.25;
            let f=s.feet();
            let at=|forward,side| f.offset(forward*dx+side*dz,0,forward*dz-side*dx);
            for i in -12..=40 {
                w.set(at(i,-3).down(),"water");
                if i>=7 {
                    for side in -2..=12 { w.set(at(i,side),"grass_block"); }
                }
            }
            for i in [3,10,18] {
                for y in 0..=4 { w.set(at(i,0).offset(0,y,0),"birch_log"); }
            }
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.forage.allow_kitchen=true;
            c.last_survey=Some(f);
            for id in [1,2] {
                s.entities.push(EntityInfo {id,uuid:id.to_string(),kind:"minecraft:pig".into(),
                    alive:true,width:0.9,height:0.9,pos:at(38,id).up().bottom_center(),..Default::default()});
            }
            for _ in 0..4 {
                c.forage.observe(&s);
                s.tick+=20;
            }
            s.entities.clear();
            for _ in 0..2 {
                let from=s.feet();
                assert!(c.forage.next(&s,&w).is_none());
                c.last=Json::obj();
                crate::path::with_tick_budget(std::time::Duration::ZERO,
                    ||b.scout(&mut c,&s,&w,&stage,&Json::obj().with("kind","forage")));
                assert_eq!(c.last.s("strategy"),Some("surface_forage"),"{}",c.last);
                assert!(b.nav.segment_complete && (7..=14).contains(&b.nav.moves.len()));
                assert!(!b.nav.settings.allow_water && !b.nav.settings.allow_parkour
                    && !b.nav.settings.allow_place && !b.nav.settings.allow_break);
                for m in &b.nav.moves {
                    assert!(return_path::still_safe(&s,&w,m));
                    assert_eq!(m.from,s.feet());
                    s.pos=m.to.bottom_center();
                }
                assert!((s.feet().x-from.x)*dx+(s.feet().z-from.z)*dz>=7,"{:?}",s.feet());
                s.tick+=80;
            }
        }
    }

    #[test]
    fn hungry_walk_stays_within_read_budget_and_rejects_a_flooded_pocket() {
        use std::cell::Cell;
        struct Count(GridWorld,Cell<usize>);
        impl BlockView for Count {
            fn block(&self,p:BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get()+1);
                self.0.block(p)
            }
        }
        let (_,mut s,w)=fixture();
        s.integrated=true;
        s.food=12;
        let mut f=crate::forage::Forage::default();
        f.allow_kitchen=true;
        assert!(f.next(&s,&w).is_none());
        let mut w=Count(w,Cell::new(0));
        assert!(f.food_walk(&s,&w,16.,true,return_path::dry_step).is_some());
        assert!(w.1.get()<=1810);
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            w.0.set(s.feet().offset(x,-1,z),"water");
        }
        assert!(f.food_walk(&s,&w,16.,true,return_path::dry_step).is_none());
    }

    #[test]
    fn repeated_forage_handoff_exits_low_canopy_even_with_no_astar_slice() {
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, s, mut w) = fixture();
            let f=s.feet();
            let at=|side,forward|f.offset(side*z+forward*x,0,forward*z-side*x);
            for side in -6..=6 {
                for forward in -6..=6 {
                    let q=at(side,forward);
                    if side>=2 { w.set(q.down(),"water"); continue; }
                    let high=if side<0 {1}else{0};
                    if high==1 { w.set(q,"grass_block"); }
                    w.set(q.offset(0,high,0),"leaf_litter");
                    if forward<=0 { w.set(q.up().up(),"oak_leaves"); }
                }
            }
            let stage=goal("credits").with("freshWorld",true).with("allowBreak",false).with("allowPlace",false);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            let hint=Json::obj().with("kind","forage");
            c.last_survey=Some(f);
            c.last=Json::obj();
            crate::path::with_tick_budget(std::time::Duration::ZERO,||b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("leave_forage_pocket"),"{}",c.last);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert!(!b.nav.settings.allow_sprint && !b.nav.settings.allow_parkour);
            assert!((2..=6).contains(&b.nav.moves.len()));
            for m in &b.nav.moves {assert!(return_path::still_safe(&s,&w,m));}
            let dest=b.nav.moves.last().unwrap().to;
            assert!((dest.x-f.x)*x+(dest.z-f.z)*z>0);
            assert!(c.surface_surveys.iter().any(|&(p,_)|p==dest));
        }
    }

    #[test]
    fn forage_pocket_never_authorizes_wet_threatened_or_repeated_exit() {
        let (_,mut s,mut w)=fixture();
        let f=s.feet();
        for h in 0..=2 {
            for x in -1..=3 {
                for z in [-1,1] {w.set(f.offset(x,h,z),"stone");}
            }
            for x in [-1,3] { w.set(f.offset(x,h,0),"stone"); }
        }
        let q=f.offset(2,0,0);
        let route=|s:&Snapshot,w:&GridWorld|forage_exit::route(s,w,6.,&VecDeque::new());
        assert_eq!(route(&s,&w).unwrap().last().unwrap().to,q);
        assert!(forage_exit::route(&s,&w,6.,&VecDeque::from([(q,s.tick)])).is_none());
        for id in ["lava","water","magma_block","powder_snow"] {
            w.set(f.offset(1,-1,0),id);
            assert!(route(&s,&w).is_none(),"{id}");
        }
        w.set(f.offset(1,-1,0),"stone");
        s.entities.push(EntityInfo{alive:true,hostile:true,pos:q.center(),..Default::default()});
        assert!(route(&s,&w).is_none());
    }

    #[test]
    fn conventional_bank_scout_leaves_a_river_shaft_without_an_astar_slice() {
        use crate::path::MoveKind::{Ascend, Descend, Traverse};
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            let f = s.feet();
            let at = |side, inland| f.offset(side*z+inland*x,0,inland*z-side*x);
            // A one-block shaft lip on a narrowing grass bank. The dry
            // shoulder rises inland and the water is flush with the floor.
            for side in -6..=6 {
                for inland in -6..=6 {
                    let p = at(side,inland);
                    let wet = inland <= -2 || side >= 2 && inland == -1
                        || side >= 3 && inland == 0 || side >= 5 && inland == 1;
                    w.set(p.down(), if wet { "water" } else { "grass_block" });
                    if inland >= 4 { w.set(p,"grass_block"); }
                }
            }
            w.set(at(-1,0).down(),"air");
            s.inventory[0] = Some(Item::new("water_bucket",1));
            s.inventory[1] = Some(Item::new("diamond_pickaxe",1));
            let stage = goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            c.last_survey = Some(f);
            c.stationary_surveys = 1;
            let hint = Json::obj().with("kind","scout").with("lookFor",vec!["obsidian","lava"]);
            crate::path::with_tick_budget(std::time::Duration::ZERO,||b.scout(&mut c,&s,&w,&stage,&hint));
            assert_eq!(c.last.s("strategy"),Some("leave_bank_pocket"),"{}",c.last);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert!(!b.nav.settings.allow_sprint && !b.nav.settings.allow_parkour);
            assert!((2..=6).contains(&b.nav.moves.len()));
            for m in &b.nav.moves {
                let back = match m.kind { Ascend => Descend, Descend => Ascend, Traverse => Traverse, _ => panic!() };
                assert!(m.breaks.is_empty() && m.place.is_none());
                assert!(return_path::dry_step(&s,&w,m.to,m.from,back).is_some());
            }
            let dest = b.nav.moves.last().unwrap().to;
            assert!(horizontal_dist_sqr(f,dest) >= 4);
            assert!(c.surface_surveys.iter().any(|&(p,_)|p==dest));
            assert_eq!(c.lake_legs,0);
            let next = b.nav.moves[0].to;
            w.set(next.down(),"water");
            c.next = s.millis + 500;
            b.campaign = Some(c);
            b.campaign_tick(&s,&w);
            assert!(b.nav_task.is_none());
        }
    }

    #[test]
    fn conventional_lava_search_holds_a_dry_bearing_past_a_herd() {
        let (mut b, mut s, w) = fixture();
        s.inventory[0] = Some(Item::new("water_bucket", 1));
        s.entities.push(EntityInfo {
            id: 22, uuid: "22".into(), kind: "minecraft:cow".into(), alive: true,
            width: 0.9, height: 1.4, pos: Vec3::new(-10.5, 64., 0.5), ..Default::default()
        });
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["obsidian", "lava"]);
        let mut bearing = None;
        for _ in 0..12 {
            c.last = Json::obj();
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.s("strategy"), Some("survey_bank"));
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            let Goal::Block(dest) = b.nav.goal.clone().unwrap() else { panic!("expected a dry goal") };
            let delta = dest.bottom_center().sub(s.pos);
            let axis = *bearing.get_or_insert_with(|| delta.normalize());
            assert!(delta.dot(axis) > 10., "lost bearing at {dest:?}");
            s.pos = dest.bottom_center();
            s.tick += 100;
        }
        assert!(s.feet().x > 120);
        assert_eq!(c.lake_legs, 0);
    }

    #[test]
    fn conventional_scout_ignores_flowing_and_deep_lava_but_stops_for_a_shallow_edge() {
        let (mut b, mut s, mut w) = fixture();
        s.inventory[0] = Some(Item::new("water_bucket", 1));
        let stage = goal("credits");
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["obsidian", "lava"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        s.millis = c.resurvey;
        c.next = s.millis + 4000;
        b.campaign = Some(c);
        let p = s.feet().offset(2, -1, 0);
        for (surface, below, stop) in [("lava[level=3]", "stone", false),
                                       ("lava", "lava", false), ("lava", "stone", true)] {
            w.set(p, surface);
            w.set(p.down(), below);
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), stop, "{surface} over {below}");
            s.millis += 600;
        }
    }

    #[test]
    fn herd_walk_stops_for_close_sheep_without_interrupting_pickups() {
        for (pickup, threatened) in [(false, false), (true, false), (false, true)] {
            let (mut b, mut s, w) = fixture();
            s.food = 20;
            start(&mut b, &s, &w, goal("credits"));
            let mut c = b.campaign.take().unwrap();
            c.awaiting = true;
            b.mission_result = Json::obj().with("phase", "needs_assistance")
                .with("next", Json::obj().with("kind", "forage"));
            s.entities.push(EntityInfo {
                id: 21, uuid: "21".into(), kind: "minecraft:cow".into(), alive: true,
                width: 0.9, height: 1.4, pos: s.pos.add(Vec3::new(16., 0., 0.)), ..Default::default()
            });
            assert!(b.campaign_plan(&mut c, &s, &w).is_none());
            assert_eq!(c.last.s("strategy"), Some("approach_herd"), "{}", c.last);
            if pickup { c.last.set("strategy", "collect_poultry"); }
            s.millis = c.resurvey;
            c.next = s.millis + 2000;
            b.campaign = Some(c);
            s.entities.push(EntityInfo {
                id: 22, uuid: "22".into(), kind: "minecraft:sheep".into(), alive: true,
                width: 0.9, height: 1.3, pos: s.pos.add(Vec3::new(2.3, 0., 0.)), ..Default::default()
            });
            if threatened {
                s.entities.push(EntityInfo {
                    id: 23, uuid: "23".into(), kind: "minecraft:creeper".into(), alive: true,
                    hostile: true, pos: s.pos.add(Vec3::new(9., 0., 0.)), ..Default::default()
                });
            }
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), !pickup && !threatened);
        }
    }

    #[test]
    fn surface_scout_stops_for_prey_only_on_food_legs() {
        for (kind, target, hungry, stop) in [
            ("scout", "lava", false, false),
            ("scout", "oak_log", false, false),
            ("forage", "", false, true),
            ("select_food", "", false, true),
            ("scout", "lava", true, true),
        ] {
            let (mut b, mut s, mut w) = fixture();
            if target == "oak_log" {
                w.set(s.feet().down(), "sandstone");
            }
            if hungry { s.food = 10; }
            let stage = goal("credits");
            start(&mut b, &s, &w, stage);
            let mut c = b.campaign.take().unwrap();
            let mut hint = Json::obj().with("kind", kind);
            if !target.is_empty() {
                hint.set("lookFor", vec![target]);
                hint.set("seekLake", target == "lava");
            }
            c.awaiting = true;
            b.mission_result = Json::obj().with("phase", "needs_assistance").with("next", hint);
            assert!(b.campaign_plan(&mut c, &s, &w).is_none());
            assert_eq!(c.last.s("strategy"), Some("surface_forage"), "{}", c.last);
            assert_eq!(c.last.get("next").unwrap().s("kind"), Some(kind));
            s.millis = c.resurvey;
            c.next = s.millis + 2000;
            b.campaign = Some(c);
            if hungry {
                w.set(s.feet().offset(-2, 0, 0), "lava");
                b.campaign_tick(&s, &w);
                assert!(b.nav_task.is_some(), "stale lake hint interrupted urgent forage");
                w.set(s.feet().offset(-2, 0, 0), "air");
                s.millis += 600;
            }
            s.entities.push(EntityInfo {
                id: 22, uuid: "22".into(), kind: "minecraft:cow".into(), alive: true,
                width: 0.9, height: 1.4, pos: Vec3::new(3.5, 64., 0.5), ..Default::default()
            });
            assert!(crate::forage::hunt_available(&s, &w));
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), stop, "{kind} {target} hungry={hungry}");
        }
    }

    #[test]
    fn repeated_visible_resource_allows_a_change_of_stance() {
        let (mut b, mut s, mut w) = fixture();
        let stage = goal("credits");
        start(&mut b, &s, &w, stage.clone());
        let hint = Json::obj().with("kind", "scout").with("seekLake", true).with("lookFor", vec!["gravel"]);
        w.set(s.feet().offset(2, 0, 0), "gravel");
        for attempt in 0..3 {
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj().with("next", hint.clone());
            b.scout(&mut c, &s, &w, &stage, &hint);
            s.millis = c.resurvey;
            c.next = s.millis + 2000;
            b.campaign = Some(c);
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_some(), attempt == 2);
        }
        s.pos.z += 1.;
        s.millis += 600;
        b.campaign_tick(&s, &w);
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn forage_before_mining_only_for_unprovisioned_credits() {
        for (name, packed, take_berries) in [
            ("credits", false, true),
            ("credits", true, false),
            ("tools", false, false),
        ] {
            let (mut b, mut s, mut w) = fixture();
            if packed {
                s.inventory[1] = Some(Item::new("bread", 1));
            }
            w.set(s.feet().offset(2, 0, 0), "sweet_berry_bush[age=3]");
            start(&mut b, &s, &w, goal(name));
            let mut c = b.campaign.take().unwrap();
            c.awaiting = true;
            b.mission_result = Json::obj()
                .with("phase", "needs_assistance")
                .with("next", Json::obj().with("kind", "scout").with("lookFor", vec!["stone"]));
            assert!(b.campaign_plan(&mut c, &s, &w).is_none());
            assert_eq!(
                c.last.s("action") == Some("world.use_block"),
                take_berries,
                "{}",
                c.last
            );
        }
    }

    #[test]
    fn successive_food_searches_leave_the_initial_survey_radius() {
        let (_, mut s, w) = fixture();
        let origin = s.feet();
        for heading in 1..=3 {
            let dst = forage_stance(&s, &w, heading, 16., None).unwrap();
            s.pos = dst.bottom_center();
        }
        assert!(s.feet().dist_sqr(origin) > 32 * 32);
    }

    #[test]
    fn repeated_stone_search_changes_origin_without_excavating() {
        let sim = soil_lane(5);
        let s = sim.snapshot();
        let mut b = Brain::new("qa", "session".into());
        let stage = goal("credits");
        start(&mut b, &s, &sim.world, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.retries = 2;
        c.last = Json::obj();
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["stone", "cobblestone"]);
        b.scout(&mut c, &s, &sim.world, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("change_stair_origin"));
        assert!(matches!(b.nav.goal,Some(Goal::Block(q)) if q.dist_sqr(s.feet())>=9));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
    }

    #[test]
    fn ocean_tread_stops_on_replan_without_interrupting_normal_travel() {
        for cut in [true, false] {
            let (mut b, s, w) = fixture();
            start(&mut b, &s, &w, goal("dragon").with("freshWorld", true));
            let c = b.campaign.as_mut().unwrap();
            c.phase = "endgame";
            c.next = s.millis + 500;
            c.last = Json::obj().with("oceanCut", cut);
            b.nav.start(Goal::Block(s.feet().offset(0,-1,-1)), NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.nav.replans = 1;
            b.campaign_tick(&s, &w);
            assert_eq!(b.nav_task.is_none(), cut);
        }
    }

    #[test]
    fn exact_shore_stairs_are_never_probed_for_another_crossing() {
        for exact in [true, false] {
            let (mut b, mut s, w) = fixture();
            s.tick = 50;
            start(&mut b, &s, &w, goal("dragon").with("freshWorld", true));
            let c = b.campaign.as_mut().unwrap();
            c.phase = "endgame";
            c.next = s.millis + 500;
            c.boat_probe = 0;
            let dest = if exact { Goal::Block(s.feet().offset(0,-1,-1)) }
                else { Goal::Xz { x: 0, z: -100 } };
            b.nav.start(dest, NavSettings::default());
            b.nav_task = Some(NavTask::Goto);
            b.campaign_tick(&s, &w);
            assert_eq!(b.campaign.as_ref().unwrap().boat_probe, if exact { 0 } else { 53 });
            assert!(b.nav_task.is_some());
        }
    }

    #[test]
    fn pickup_during_discard_cooldown_replans_once_and_keeps_the_drop() {
        let (mut b,mut s,w)=fixture();
        s.integrated=true;
        s.health=20.;
        s.food=20;
        for i in 0..36 { s.inventory[i]=Some(Item::new("cobblestone",64)); }
        let args=goal("credits").with("freshWorld",true).with("discardSurplus",true);
        start(&mut b,&s,&w,args.clone());
        let mut c=b.campaign.take().unwrap();
        let m=args.with("goal","dragon").with("pinnedGather",true).with("creditsRun",true);
        assert!(b.pack_supplies(&m,&s,&w));
        let Some(InvOp::Throw{index,..})=b.pending_inventory.pop_front() else {panic!()};
        let deadline=s.millis+5000;
        s.millis+=1500;
        assert_eq!(b.packing.refill_deadline(&s),None);
        s.inventory[index]=None;
        assert_eq!(b.packing.refill_deadline(&s),None);
        s.inventory[index]=Some(Item::new("white_wool",1));
        c.awaiting=true;
        b.mission_result=Json::obj().with("phase","needs_assistance")
            .with("next",Json::obj().with("kind","make_room"));
        assert_eq!(b.campaign_plan(&mut c,&s,&w),None);
        assert_eq!(c.next,deadline);
        assert!(b.pending_inventory.is_empty());
        s.millis=deadline;
        assert_eq!(b.packing.refill_deadline(&s),None);
        assert!(b.pack_supplies(&m,&s,&w));
        assert!(matches!(b.pending_inventory.pop_front(),Some(InvOp::Throw{index:i,..}) if i!=index));
    }

    #[test]
    fn full_pack_near_a_shooter_defers_once_per_attempt_without_inventory_clicks() {
        for mode in ["threat","quiet","disabled","hurt","exhausted"] {
            let (mut b,mut s,w)=fixture();
            s.integrated=true;
            for i in 0..36 { s.inventory[i]=Some(Item::new("cobblestone",64)); }
            if mode=="hurt" {s.hurt_time=3;}
            else if mode!="quiet" {
                s.entities.push(EntityInfo {id:9,alive:true,hostile:true,kind:"minecraft:skeleton".into(),
                    pos:s.pos.add(Vec3::new(10.,0.,0.)),..Default::default()});
            }
            start(&mut b,&s,&w,goal("credits").with("freshWorld",true).with("discardSurplus",mode!="disabled"));
            let mut c=b.campaign.take().unwrap();
            for attempt in 1..=if mode=="exhausted" {9} else {1} {
                c.awaiting=true;
                b.mission_result=Json::obj().with("phase","needs_assistance").with("next",Json::obj().with("kind","make_room"));
                let stopped=matches!(mode,"quiet"|"disabled") || attempt==9;
                assert_eq!(b.campaign_plan(&mut c,&s,&w),stopped.then_some("inventory_full"),"{mode} {attempt}");
                assert!(b.pending_inventory.is_empty());
                if mode=="threat" {
                    assert!(c.evade.active());
                    assert!(c.evade.moves.iter().all(|m|m.breaks.is_empty() && m.place.is_none()));
                    assert!(c.evade.moves.last().unwrap().to.x<s.feet().x);
                }
                c.evade.stop();
                s.millis+=3000;
            }
        }
    }

    #[test]
    fn wet_probe_clearance_survives_a_long_climb_without_forcing_edits() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.inventory[0]=Some(Item::new("stone_pickaxe",1));
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            let floor=s.feet().offset(-dx*6,-11,-dz*6);
            w.set(floor.down().down(),"water");
            c.wet_probe=Some((floor,s.tick));
            c.last=Json::obj();
            let next=Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]);
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy"),Some("leave_bank_pocket"),"{}",c.last);
            assert!(b.nav.moves.iter().all(|m|m.breaks.is_empty() && m.place.is_none()));
            assert!(horizontal_dist_sqr(floor,b.nav.moves.last().unwrap().to)>36);
            b.nav_task=None;
            s.tick+=2400;
            b.scout(&mut c,&s,&w,&stage,&next);
            assert!(c.wet_probe.is_none());
        }
    }

    #[test]
    fn blind_ore_shaft_above_aquifer_returns_without_cutting_the_seal() {
        for case in ["open", "restart", "no_place", "blocked", "short", "other_column","restart_blocked"] {
            let (mut b,mut s,mut w) = fixture();
            s.integrated = true;
            s.pos.y = 59.;
            w.ground = 67;
            let p = s.feet();
            for dy in 0..8 { w.set(p.offset(0,dy,0),"air"); }
            for x in -9..=9 {
                for z in -9..=9 { w.set(p.offset(x,-2,z),"water"); }
            }
            s.inventory[0] = Some(Item::new("stone_pickaxe",1));
            s.inventory[1] = Some(Item::new("dirt",if case=="short" {3} else {20}));
            let stage = goal("credits").with("freshWorld",true).with("allowPlace",case!="no_place");
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.stair_exit = Some((s.dimension.clone(),p.offset(i32::from(case=="other_column"),8,0)));
            if case.starts_with("restart") {
                c.stair_exit = None;
                w.set(p.offset(0,10,0),"dirt");
            }
            if case.ends_with("blocked") { w.set(p.offset(0,5,0),"stone"); }
            c.last = Json::obj();
            b.scout(&mut c,&s,&w,&stage,&Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]));
            let climbs = matches!(case,"open"|"restart");
            assert_eq!(c.last.s("strategy")==Some("shaft_up"),climbs,"{case}: {}",c.last);
            if climbs {
                assert_eq!(b.nav.moves.len(),4);
                assert!(b.nav.moves.iter().all(|m| m.breaks.is_empty() && m.place==Some(m.from)));
            }
        }
    }

    #[test]
    fn ore_probe_under_a_turn_uses_the_lower_landing_and_preserves_the_seal() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for case in ["open","roof","water","other_dimension"] {
                let (mut b,mut s,mut w)=fixture();
                s.integrated=true;
                s.pos.y=59.;
                w.ground=72;
                let p=s.feet();
                let landing=p.offset(0,5,0);
                for dy in 0..=6 {w.set(p.offset(0,dy,0),"air");}
                for x in -9..=9 {for z in -9..=9 {w.set(p.offset(x,-2,z),"water");}}
                let side=landing.offset(dx,0,dz);
                w.set(side,if case=="water" {"water"} else {"air"});
                w.set(side.up(),"air");
                if case=="roof" {w.set(landing.up(),"dirt");}
                s.inventory[0]=Some(Item::new("stone_pickaxe",1));
                s.inventory[1]=Some(Item::new("dirt",12));
                let stage=goal("credits").with("freshWorld",true);
                start(&mut b,&s,&w,stage.clone());
                let mut c=b.campaign.take().unwrap();
                let dim=if case=="other_dimension" {"minecraft:the_nether".into()} else {s.dimension.clone()};
                c.stair_exit=Some((dim,p.offset(dx*4,8,dz*4)));
                c.last=Json::obj();
                b.scout(&mut c,&s,&w,&stage,&Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]));
                assert_eq!(c.ore_mouth, (case=="open").then_some(landing),"{case} {}",c.last);
                if case=="open" {
                    assert_eq!(b.nav.moves.len(),4);
                    assert!(b.nav.moves.iter().all(|m|m.breaks.is_empty() && m.place==Some(m.from)));
                }
            }
        }
    }

    #[test]
    fn spent_iron_step_rejoins_the_funded_open_shaft_above_a_dry_cave() {
        // Translated overnight terrain. A thin stone shelf over a cavern,
        // then one open stair back to the original vertical probe. Preserve
        // the real supporting cells in the central nine-by-nine footprint.
        for (dx,dz) in [(0,-1),(1,0),(0,1),(-1,0)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.pos.y=59.;
            w.ground=72;
            let p=s.feet();
            let rot=|x:i32,y:i32,z:i32|p.offset(-dz*x-dx*z,y,dx*x-dz*z);
            let roof=[".........",".........",".........","#..###...","#######..",
                "########.","#########","#########","#########"];
            for (z,row) in roof.iter().enumerate() {
                for (x,cell) in row.bytes().enumerate() {
                    for y in -7..=if cell==b'.' {-1} else {-2} {
                        w.set(rot(x as i32-4,y,z as i32-4),"air");
                    }
                }
            }
            for dy in 0..=2 {w.set(p.offset(0,dy,0),"air");}
            for dy in 1..=7 {w.set(rot(0,dy,-1),"air");}
            let base=rot(0,1,-1);
            let mouth=rot(0,6,-1);
            let side=rot(-1,6,-1);
            for q in [side,side.up(),rot(-2,7,-1)] {w.set(q,"air");}
            s.inventory[0]=Some(Item::new("iron_pickaxe",1));
            s.inventory[1]=Some(Item::new("cobblestone",5));
            for (q,id) in [(p.up().up(),"stone"),(base.down(),"air"),(base.up(),"lava"),
                (mouth.down(),"stone"),(side.down(),"gravel"),(side.up(),"water")] {
                let mut changed=w.clone();
                changed.set(q,id);
                assert!(vertical::rejoin_shaft(&s,&changed).is_none(),"{q:?} {id}");
            }
            let mut short=s.clone();
            short.inventory[1]=Some(Item::new("cobblestone",4));
            assert!(vertical::rejoin_shaft(&short,&w).is_none());
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.ore_surveys=vec![rot(0,5,-1),base,p];
            c.last_survey=Some(p);
            c.stationary_surveys=3;
            c.stair_exit=Some((s.dimension.clone(),rot(-3,8,-1)));
            let next=Json::obj().with("kind","scout").with("nearbyMatches",0)
                .with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
            for (strategy,n) in [("rejoin_ore_shaft",1),("shaft_up",4),("shaft_up",1),("change_stair_origin",1)] {
                c.last=Json::obj();
                b.scout(&mut c,&s,&w,&stage,&next);
                assert_eq!(c.last.s("strategy"),Some(strategy),"{}",c.last);
                assert_eq!(c.ore_mouth,Some(mouth));
                assert_eq!(b.nav.moves.len(),n);
                for m in &b.nav.moves {
                    assert!(m.breaks.is_empty());
                    assert_eq!(m.from,s.feet());
                    if strategy=="shaft_up" {
                        assert_eq!(m.place,Some(m.from));
                        w.set(m.from,"cobblestone");
                        s.inventory[1].as_mut().unwrap().count-=1;
                    } else {
                        assert!(m.place.is_none());
                        if m.from==p {
                            assert_eq!(m.to,base);
                            assert!(return_path::dry_step(&s,&w,base,p,crate::path::MoveKind::Descend).is_some());
                            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
                        }
                    }
                    s.pos=m.to.bottom_center();
                }
                b.nav_task=None;
            }
            assert_eq!(s.feet(),side);
            assert!(w.block(p.down()).unwrap().standable());
        }
    }

    #[test]
    fn resumed_ore_probe_finishes_both_pillar_legs_then_leaves_the_cap() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w) = fixture();
            s.integrated = true;
            s.pos.y = 59.;
            w.ground = 71;
            let p = s.feet();
            let mouth = p.offset(0,8,0);
            for dy in 0..=9 { w.set(p.offset(0,dy,0),"air"); }
            for x in -9..=9 {
                for z in -9..=9 { w.set(p.offset(x,-2,z),"water"); }
            }
            // S29 geometry: a dirt seal, solid walls and a two-high
            // landing under a low ceiling. Restart without stair history.
            w.set(p.down(),"dirt");
            let side = mouth.offset(dx,0,dz);
            w.set(side,"air");
            w.set(side.up(),"air");
            s.inventory[0] = Some(Item::new("stone_pickaxe",1));
            s.inventory[1] = Some(Item::new("dirt",20));
            let stage = goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            let next = Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
            for leg in 1..=2 {
                c.last = Json::obj();
                b.scout(&mut c,&s,&w,&stage,&next);
                assert_eq!(c.last.s("strategy"),Some("shaft_up"),"{}",c.last);
                assert_eq!(c.ore_mouth,Some(mouth));
                assert_eq!(b.nav.moves.len(),4);
                for m in &b.nav.moves {
                    assert_eq!(m.from,s.feet());
                    assert_eq!(m.place,Some(m.from));
                    assert!(m.breaks.is_empty());
                    w.set(m.from,"dirt");
                    s.pos=m.to.bottom_center();
                }
                s.inventory[1] = Some(Item::new("dirt",20-leg*4));
                b.nav_task=None;
                if leg==1 {
                    w.set(mouth.up(),"gravel");
                    assert!(vertical::ore_return(&s,&w,mouth).is_none());
                    w.set(mouth.up(),"air");
                }
            }
            assert_eq!(s.feet(),mouth);
            w.set(side,"water");
            assert!(vertical::ore_return(&s,&w,mouth).is_none());
            w.set(side,"air");
            c.last=Json::obj();
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy"),Some("change_stair_origin"),"{}",c.last);
            assert_eq!(b.nav.moves.len(),1);
            assert_eq!(b.nav.moves[0].to,side);
            assert!(b.nav.moves[0].breaks.is_empty() && b.nav.moves[0].place.is_none());
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        }
    }

    #[test]
    fn depleted_iron_probe_above_water_returns_via_one_open_tread() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b,mut s,mut w)=fixture();
            s.integrated=true;
            s.pos.y=59.;
            w.ground=68;
            let f=s.feet();
            let side=f.offset(dx,1,dz);
            for i in 0..=3 {w.set(f.offset(0,i,0),"air");}
            for i in 0..=2 {w.set(side.offset(0,i,0),"air");}
            w.set(f.down().down(),"water");
            s.inventory[0]=Some(Item::new("stone_pickaxe",1));
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last_survey=Some(f);
            c.stationary_surveys=2;
            for i in 0..3 {
                c.last=Json::obj();
                b.scout(&mut c,&s,&w,&stage,&Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]));
                assert_eq!(c.last.s("strategy"),Some("cut_return_step"),"{}",c.last);
                let m=&b.nav.moves[0];
                assert_eq!(m.to.y,s.feet().y+1);
                if i==0 {assert_eq!(m.to,side);}
                for &q in &m.breaks {assert!(q.y>f.y);w.set(q,"air");}
                s.pos=m.to.bottom_center();
                b.nav_task=None;
            }
        }
    }

    #[test]
    fn withdrawing_from_a_spent_shaft_keeps_adjacent_stairs_instead_of_redigging() {
        for delta in [1,4,10] {
            let (mut b,mut s,w)=fixture();
            s.inventory[0]=Some(Item::new("iron_pickaxe",1));
            s.inventory[1]=Some(Item::new("cobblestone",24));
            let stage=goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.ore_surveys.push(s.feet().offset(delta,-5,0));
            c.last=Json::obj();
            let next=Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]);
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy"),Some(if delta<=5 {"stone_stair"} else {"shaft_down"}),"{}",c.last);
        }
    }

    #[test]
    fn buried_iron_under_the_next_return_tread_gets_a_funded_short_shaft() {
        // A six-block cluster below the next stair and another seam
        // west of the landing. The latter used to pull the survey away
        // for a twelve-block, two-high tunnel.
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            for case in ["safe","no_place","no_break","spent","wet_side","poor_stock","low_wear","wet_shaft","gravel_cap"] {
                let (mut b,mut s,mut w)=fixture();
                s.integrated=true;
                s.pos.y=38.;
                let f=s.feet();
                let p=|x:i32,y:i32,z:i32| f.offset(dx*x-dz*z,y,dz*x+dx*z);
                for i in 0..=4 {
                    for y in 0..=2 { w.set(p(0,i+y,-i),"air"); }
                }
                for (x,y,z) in [(0,-3,2),(1,-3,2),(0,-4,2),(1,-4,2),(0,-4,3),(1,-4,3),
                    (-7,1,5),(-7,2,5),(-7,2,6),(-8,2,6)] {
                    w.set(p(x,y,z),"iron_ore");
                }
                s.inventory[0]=Some(Item::new("stone_pickaxe",1));
                s.inventory[1]=Some(Item::new("cobblestone",if case=="poor_stock"{26}else{27}));
                match case {
                    "wet_side"=>w.set(p(1,-3,1),"water"),
                    "wet_shaft"=>w.set(p(0,-4,0),"lava"),
                    "gravel_cap"=>w.set(p(0,-1,1),"gravel"),
                    "low_wear"=>s.inventory[0].as_mut().unwrap().damage=122,
                    _=>{}
                }
                let stage=goal("credits").with("freshWorld",true)
                    .with("allowPlace",case!="no_place").with("allowBreak",case!="no_break");
                start(&mut b,&s,&w,stage.clone());
                let mut c=b.campaign.take().unwrap();
                c.stair_exit=Some((s.dimension.clone(),p(0,20,-4)));
                if case=="spent" { c.ore_surveys.push(p(1,-2,1)); }
                c.ore_surveys.push(p(0,4,-4));
                c.last=Json::obj();
                let next=Json::obj().with("kind","scout").with("nearbyMatches",8)
                    .with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
                b.scout(&mut c,&s,&w,&stage,&next);
                assert_eq!(c.last.b("ironFace")==Some(true),case=="safe","{case} {}",c.last);
                if case!="safe" {continue;}
                assert_eq!(b.nav.moves.len(),3);
                for m in &b.nav.moves {
                    assert_eq!(m.kind,crate::path::MoveKind::Downward);
                    assert_eq!(m.breaks,vec![s.feet().down()]);
                    assert!(vertical::can_cut(&s,&w,m.to));
                    w.set(m.to,"air");
                    s.pos=m.to.bottom_center();
                }
                let a=goal("resource").with("item","raw_iron").with("allowBreak",true).with("pinnedGather",true);
                let plan=crate::progression::plan(&s,&w,&b.events,&a);
                let gather=plan.get("next").unwrap();
                assert_eq!(gather.s("tool"),Some("baritone.mine"),"{plan}");
                assert_eq!(gather.get("observedAt"),Some(&Json::from(p(0,-3,2).arr())),"{plan}");
            }
        }
    }

    #[test]
    fn credits_can_use_a_verified_shaft_only_with_permission_to_rebuild() {
        for allow in [None,Some(true),Some(false)] {
            let (mut b,mut s,mut w) = fixture();
            s.inventory[0] = Some(Item::new("iron_pickaxe",1));
            s.inventory[1] = Some(Item::new("cobblestone",24));
            let mut stage = goal("credits").with("freshWorld",true);
            if let Some(v) = allow {stage.set("allowPlace",v);}
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let next = Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore"]);
            b.scout(&mut c,&s,&w,&stage,&next);
            if allow == Some(false) {
                assert_eq!(c.last.s("strategy"),Some("stone_stair"));
                continue;
            }
            assert_eq!(c.last.s("strategy"),Some("shaft_down"),"{}",c.last);
            assert!(b.nav.moves.iter().all(|m|m.kind==crate::path::MoveKind::Downward));
            c.next = 500;
            b.campaign = Some(c);
            b.campaign_tick(&s,&w);
            assert!(b.nav_task.is_some());
            w.set(s.feet().down().down(),"lava");
            b.campaign_tick(&s,&w);
            assert!(b.nav_task.is_none());
        }
    }

    #[test]
    fn trapped_table_job_shares_one_rooted_cut_with_stone_scout() {
        for case in ["blocked", "other_failure", "unfinished", "wet", "no_break", "no_explore"] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.pos.y = 67.;
            let f = s.feet();
            s.inventory[0] = Some(Item::new("crafting_table", 1));
            w.set(f.offset(0, -4, 0), "dirt");
            for dy in -3..=-1 { w.set(f.offset(0, dy, 0), "oak_log[axis=y]"); }
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let side = f.offset(x, 0, z);
                w.set(side, "oak_leaves[distance=1,persistent=false,waterlogged=false]");
                w.set(side.up(), "oak_leaves[distance=2,persistent=false,waterlogged=false]");
                w.set(side.offset(0, -3, 0), "leaf_litter");
            }
            if case == "wet" { w.set(f.offset(1, -2, 0), "water"); }
            let stage = goal("credits").with("freshWorld", true)
                .with("allowBreak", case != "no_break").with("explore", case != "no_explore");
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            let (job, _) = b.jobs.start(s.millis, "crafting.craft", "table", Json::obj()).unwrap();
            let failure = if case == "other_failure" { "recipe_unavailable" } else { "no_station_placement" };
            b.jobs.finish(&job.id, JobState::Failed, Json::obj().with("failure", failure)
                .with("cleanupComplete", case != "unfinished"));
            c.last = Json::obj().with("phase", "job_failed").with("job", job.id);
            let hint = Json::obj().with("kind", "craft");
            b.scout(&mut c, &s, &w, &stage, &hint);
            if case != "blocked" {
                assert!(b.nav.moves.iter().all(|m| !m.breaks.contains(&f.down())), "{case}");
                continue;
            }
            assert_eq!(c.last.s("strategy"), Some("leave_canopy"), "{}", c.last);
            assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert_eq!(b.nav.moves.len(), 1);
            assert_eq!(b.nav.moves[0].breaks, vec![f.down()]);
            b.nav.stop();
            b.nav_task = None;
            for retry in [hint, Json::obj().with("kind", "scout").with("lookFor", vec!["stone"])] {
                b.scout(&mut c, &s, &w, &stage, &retry);
                assert!(b.nav.moves.iter().all(|m| !m.breaks.contains(&f.down())));
            }
        }
    }

    #[test]
    fn stalled_workshop_does_not_spend_the_first_rooted_stone_exit() {
        // S20: three upright logs remaining after taking the upper trunk,
        // an enclosed two-layer crown and litter on the dry forest floor.
        for case in ["rooted", "wet", "floating", "horizontal", "closed", "retry", "no_edits"] {
            let (mut b,mut s,mut w) = fixture();
            s.integrated = true;
            s.pos.y = 67.;
            let f = s.feet();
            s.inventory[0] = Some(Item::new("wooden_pickaxe",1));
            w.set(f.offset(0,-4,0), "dirt");
            for dy in -3..= -1 { w.set(f.offset(0,dy,0), "oak_log[axis=y]"); }
            for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                let side = f.offset(x,0,z);
                w.set(side,"oak_leaves[distance=1,persistent=false,waterlogged=false]");
                w.set(side.up(),"oak_leaves[distance=2,persistent=false,waterlogged=false]");
                w.set(side.offset(0,-3,0), if case=="closed" { "stone" } else { "leaf_litter" });
            }
            match case {
                "wet" => w.set(f.offset(1,-2,0),"water"),
                "horizontal" => w.set(f.offset(0,-2,0),"oak_log[axis=x]"),
                "floating" => w.set(f.offset(0,-4,0),"air"),
                _ => {}
            }
            let stage=goal("credits").with("freshWorld",true).with("allowBreak",case!="no_edits");
            start(&mut b,&s,&w,stage.clone());
            let mut c=b.campaign.take().unwrap();
            c.last=Json::obj();
            c.last_survey=Some(f);
            c.stationary_surveys=4;
            if case=="retry" { c.stone_loop=Some((f,1)); }
            let hint=Json::obj().with("kind","scout").with("lookFor",vec!["stone","cobblestone"]);
            b.scout(&mut c,&s,&w,&stage,&hint);
            if case=="rooted" {
                assert_eq!(c.last.s("strategy"),Some("leave_canopy"),"{}",c.last);
                assert_eq!(b.nav.moves.len(),1);
                let m=&b.nav.moves[0];
                assert_eq!(m.kind,crate::path::MoveKind::Downward);
                assert_eq!(m.breaks,vec![f.down()]);
                assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
                w.set(f.offset(1,-2,0),"lava");
                c.next=s.millis+500;
                b.campaign=Some(c);
                b.campaign_tick(&s,&w);
                assert!(b.nav_task.is_none());
            } else {
                assert!(b.nav.moves.iter().all(|m| !m.breaks.contains(&f.down())), "{case}: {}", c.last);
            }
        }
    }

    #[test]
    fn descending_a_crown_requires_explicit_fresh_mining_authority() {
        for (fresh, edits) in [(true,true),(true,false),(false,true)] {
            let (mut b,mut s,mut w) = fixture();
            s.pos.y = 65.;
            let f = s.feet().down();
            let to = f.offset(1,0,0);
            w.set(f,"red_poplar_leaves[distance=1,persistent=false,waterlogged=false]");
            w.set(f.offset(-1,0,0),"poplar_log");
            for z in [-1,1] { w.set(f.offset(0,-1,z),"air"); }
            w.set(to.down(),"grass_block");
            for q in [to,to.up(),to.up().up()] {
                w.set(q,"orange_poplar_leaves[distance=2,persistent=false,waterlogged=false]");
            }
            let stage = goal("dragon").with("freshWorld",fresh).with("allowBreak",edits);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let next = Json::obj().with("kind","scout").with("lookFor",vec!["stone"]);
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy")==Some("leave_canopy"),fresh && edits);
            if fresh && edits {
                assert_eq!(b.nav.moves.len(),1);
                assert_eq!(b.nav.moves[0].to,to);
                assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
                assert!(!b.nav.moves[0].breaks.contains(&f));
            }
        }
    }

    #[test]
    fn iron_scout_reverses_the_dry_stair_above_a_lake_and_branches_sideways() {
        for sign in [-1, 1] {
            let (mut b, mut s, mut w) = fixture();
            let f = s.feet();
            let mut pick = Item::new("stone_pickaxe", 1);
            pick.max_damage = 131;
            s.inventory[0] = Some(pick);
            for x in -5..=5 {
                for z in -5..=5 {
                    for y in -3..=6 {
                        w.set(f.offset(x, y, z), if y <= -2 { "water" } else { "stone" });
                    }
                }
            }
            for i in 0..=4 {
                for h in 0..=2 { w.set(f.offset(0, i+h, sign*i), "air"); }
            }
            let stage = goal("credits").with("freshWorld", true);
            let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["iron_ore", "deepslate_iron_ore"]);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj().with("next", hint.clone());
            b.scout(&mut c, &s, &w, &stage, &hint);
            let end = f.offset(0, 2, 2*sign);
            assert_eq!(c.last.s("strategy"), Some("change_stair_origin"), "{}", c.last);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert_eq!(b.nav.moves.len(), 2);
            assert_eq!(b.nav.moves[1].to, end);
            assert!(b.nav.moves.iter().all(|m| m.kind == crate::path::MoveKind::Ascend
                && m.breaks.is_empty() && m.place.is_none() && !m.sprint));
            for (p, id) in [(f.offset(0, 1, sign), "water"), (end.down(), "gravel"),
                (f.up().up(), "stone"), (end.offset(1, 0, 0), "lava")] {
                let mut bad = w.clone();
                bad.set(p, id);
                assert!(return_path::branch_ascent(&s, &bad, &[f]).is_none(), "{p:?} {id}");
            }
            assert!(return_path::branch_ascent(&s, &w, &[end, end.offset(0,1,sign), end.offset(0,2,2*sign)]).is_none());
            s.pos = end.bottom_center();
            let Some((Goal::Block(branch), "stone_stair")) = survey_direction(
                &s, &w, &["iron_ore", "deepslate_iron_ore"], true, 2, &[f, end])
            else { panic!("no fresh descent after retreat") };
            assert_ne!(branch.x, f.x);
            assert!(branch.y >= f.y && branch.y < end.y);
        }
    }

    #[test]
    fn diamond_survey_lifts_above_a_supported_gravel_lens_then_turns() {
        // Survey shaft ending inside a four-layer gravel lens. Rotating
        // the footprint must not change either the lift or the safety gates.
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            let (mut b,mut s,mut w) = fixture();
            let f = BlockPos::new(0,-42,0);
            s.pos = f.bottom_center();
            s.integrated = true;
            let mut pick = Item::new("iron_pickaxe",1);
            pick.max_damage = 250;
            pick.damage = 103;
            s.inventory[0] = Some(pick);
            s.inventory[1] = Some(Item::new("cobblestone",64));
            let at = |x:i32,y:i32,z:i32| f.offset(x*dx-z*dz,y,z*dx+x*dz);
            for y in -5..=4 {
                let rows = if matches!(y,-1|-4) {
                    ["#####gg##","###ggg###","##gggg###","##gggg###","#gggg####","##gg#####","#########"]
                } else if matches!(y,-2|-3) {
                    ["###gggg##","##ggggg##","##ggggg##","#gggggg##","#ggggg###","#gggg####","#ggg#####"]
                } else { ["#########";7] };
                for (z,row) in rows.iter().enumerate() {
                    for (x,ch) in row.bytes().enumerate() {
                        w.set(at(x as i32-4,y,z as i32-3), if ch==b'g' {"gravel"} else {"deepslate"});
                    }
                }
            }
            for y in 0..=13 { w.set(at(0,y,0),"air"); }
            let stage = goal("credits").with("freshWorld",true);
            let next = Json::obj().with("kind","scout").with("nearbyMatches",0)
                .with("lookFor",vec!["diamond_ore","deepslate_diamond_ore"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj().with("next",next.clone());
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.b("gravelBranch"),Some(true),"{}",c.last);
            assert_eq!(b.nav.moves.len(),2);
            assert!(b.nav.settings.allow_place && !b.nav.settings.allow_break);
            for (p,id) in [(at(0,-5,0),"air"),(at(1,1,0),"lava"),(at(0,3,0),"gravel")] {
                let mut bad = w.clone();
                bad.set(p,id);
                assert!(vertical::gravel_branch(&s,&bad,&[]).is_none());
                assert!(!vertical::retain_gravel_branch(&s,&bad,&b.nav.moves));
            }
            for m in &b.nav.moves {
                assert!(vertical::retain_gravel_branch(&s,&w,&b.nav.moves));
                w.set(m.from,"cobblestone");
                s.pos = m.to.bottom_center();
            }
            b.nav.stop();
            b.nav_task = None;
            b.scout(&mut c,&s,&w,&stage,&next);
            assert_eq!(c.last.s("strategy"),Some("stone_stair"),"{}",c.last);
            assert!(!b.nav.moves.is_empty());
            for m in &b.nav.moves {
                assert!(m.to.x != f.x || m.to.z != f.z);
                assert!(w.block(m.to.down()).is_some_and(|b|!b.falls));
                assert!(m.breaks.iter().all(|p| (p.x != f.x || p.z != f.z)
                    && w.block(*p).is_some_and(|b|!b.falls)));
            }
        }
    }

    #[test]
    fn iron_scout_crosses_a_gravel_lens_without_cutting_the_return_riser() {
        let (mut b, mut s, mut w) = fixture();
        let f = s.feet();
        let mut pick = Item::new("stone_pickaxe", 1);
        pick.max_damage = 131;
        s.inventory[0] = Some(pick);
        for x in -5..=5 {
            for z in -5..=5 {
                for y in -2..=3 {
                    let id = match y {
                        -2 if x >= -1 => "gravel",
                        -2..=0 => "stone",
                        _ => "andesite",
                    };
                    w.set(f.offset(x, y, z), id);
                }
            }
        }
        for y in 0..=2 { w.set(f.offset(0,y,0), "air"); }
        for y in 1..=3 { w.set(f.offset(0,y,-1), "air"); }
        let stage = goal("credits").with("freshWorld", true);
        let hint = Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj().with("next",hint.clone());
        b.scout(&mut c, &s, &w, &stage.clone().with("allowBreak",false), &hint);
        assert!(!b.nav.moves.iter().any(|m| !m.breaks.is_empty()));
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.b("gravelBypass"), Some(true), "{}", c.last);
        assert_eq!(b.nav.moves.len(), 1);
        let step = &b.nav.moves[0];
        assert_eq!(step.to, f.offset(-1,0,0));
        assert_eq!(step.breaks, vec![step.to.up(),step.to]);
        assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
        for (p,id) in [(step.to.up().up(),"gravel"), (step.to.offset(0,1,1),"water"),
            (step.to,"barrel"), (step.to.down(),"gravel"), (f.offset(-2,-2,0),"lava")] {
            let mut bad = w.clone();
            bad.set(p,id);
            assert!(gravel_bypass(&s,&bad,&[f]).is_none(), "{p:?} {id}");
        }
        for &p in &step.breaks { w.set(p,"air"); }
        s.pos = step.to.bottom_center();
        assert!(matches!(survey_direction(&s,&w,&["iron_ore"],true,1,&[f,step.to]),
            Some((Goal::Block(p),"stone_stair")) if p.y < f.y));
    }

    #[test]
    fn quarry_scout_keeps_gallery_roof_and_descends_beyond_it() {
        // Series 9: a riser behind, exposed gravel below the open side,
        // and a three-high earlier gallery under the only level shoulder.
        for (dx,dz) in [(0,1),(1,0),(0,-1),(-1,0)] {
            let (mut b, mut s, mut w) = fixture();
            let f = s.feet();
            s.integrated = true;
            s.inventory[0] = Some(Item::new("iron_pickaxe",1));
            let at = |x: i32,y: i32,z: i32| f.offset(x*dz+z*dx,y,z*dz-x*dx);
            for x in -4..=4 {
                for z in -4..=5 {
                    for y in 0..=3 { w.set(at(x,y,z),"stone"); }
                }
            }
            for y in 0..=2 { w.set(at(0,y,0),"air"); }
            for y in 1..=3 { w.set(at(-1,y,0),"air"); }
            for y in -1..=0 { w.set(at(1,y,0),"air"); }
            for y in -3..=-2 {
                for x in -1..=1 { w.set(at(x,y,0),"gravel"); }
            }
            for y in -2..=-1 { w.set(at(0,y,-1),"gravel"); }
            for y in -4..=-2 { w.set(at(0,y,1),"air"); }
            let stage = goal("credits").with("freshWorld",true);
            let hint = Json::obj().with("kind","scout").with("lookFor",vec!["iron_ore","deepslate_iron_ore"]);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj().with("next",hint.clone());
            b.scout(&mut c,&s,&w,&stage.clone().with("allowBreak",false),&hint);
            assert!(b.nav.moves.iter().all(|m| m.breaks.is_empty()));
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.b("galleryBypass"),Some(true),"{}",c.last);
            assert_eq!(b.nav.moves.len(),1);
            let p = at(0,0,1);
            assert_eq!(b.nav.moves[0].to,p);
            assert_eq!(b.nav.moves[0].breaks,vec![p.up(),p]);
            assert!(b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert!(gravel_bypass(&s,&w,&[p,f]).is_none());
            for (q,block) in [(p.down(),"gravel"),(at(0,-5,1),"air"),(at(0,-3,1),"water"),
                (at(1,-2,1),"lava"),(at(0,2,1),"gravel"),(at(0,-2,2),"lava"),
                (at(0,1,1),"chest"),(at(0,-2,1),"stone")] {
                let mut bad = w.clone();
                bad.set(q,block);
                assert!(gravel_bypass(&s,&bad,&[f]).is_none(),"{q:?} {block}");
            }
            w.set(p,"air");
            w.set(p.up(),"air");
            s.pos = p.bottom_center();
            assert!(matches!(survey_direction(&s,&w,&["iron_ore"],true,1,&[f,p]),
                Some((Goal::Block(end),"stone_stair")) if end.y < f.y));
        }
    }

    #[test]
    fn changing_ore_origins_cannot_ping_pong_between_spent_ledges() {
        let (_,s,mut w) = fixture();
        let f = s.feet();
        for x in -5..=5 {
            for z in -5..=5 {
                if z != 0 || x < 0 {
                    w.set(f.offset(x,-1,z),"air");
                    w.set(f.offset(x,-2,z),"air");
                }
            }
        }
        let other = f.offset(4,0,0);
        assert_eq!(change_stair_origin(&s,&w,0,&[f]),Some(other));
        assert_eq!(change_stair_origin(&s,&w,3,&[other,f]),None);
    }

    #[test]
    fn stone_stair_rejects_unsafe_or_unapproved_search() {
        let sim = soil_lane(4);
        let mut s = sim.snapshot();
        let ids = ["stone"];
        assert!(resource_direction(&s, &sim.world, &ids, false, 1).is_none());
        for hazard in ["water", "lava", "gravel", "bedrock", "barrel", "magma_block"] {
            let mut w = sim.world.clone();
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                w.set(s.feet().offset(x, -1, z), hazard);
            }
            assert!(stone_stair(&s, &w, &ids, 1).is_none(), "{hazard}");
        }
        assert!(stone_stair(&s, &soil_lane(6).world, &ids, 1).is_none());
        s.inventory[0] = None;
        assert!(stone_stair(&s, &sim.world, &ids, 1).is_none());
    }

    #[test]
    fn diamond_scout_crosses_spent_stairs_only_to_a_proven_new_branch() {
        use crate::path::MoveKind;
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.pos.y = 45.;
            let f = s.feet();
            let at = |x, y, z| f.offset(dx*x-dz*z, y, dz*x+dx*z);
            w.ground = 0;
            // Thin aquifer roof replay, Y -2..+6 relative to the stall.
            // Each layer runs X and Z -3..+5. Normalize ordinary rock
            // and preserve copper, water and every pocket of open air.
            for (y, layer) in [
                "#~~~~~~~~ #####~~~~ .######## .....#### ......... ......... ......... ......... .........",
                "~~~~~~~~~ ###~~~~~~ #######~~ ...###### .......## ......... ......... ......... ..##.....",
                "~~~~~~~~~ ~~~~~~~~~ ####~~~~~ ###.####~ #######.# ######### ######### ######### #########",
                "~~~~~~~~~ ~~~#####~ ######### ###...### #######.. ######### ######### ######### #########",
                "~~C###### ##C###.## ######.## ###....#. #######.. ######### ######### ######### #########",
                "##C###### #CC###..# #CC###.#. #C###..#. ########. ######### ######### ######### #########",
                "######### ######... #C######. ########. ######### ######### ######### ######### #########",
                "CC####### #######.. ########. ######### ######### ######### ######### ######### #########",
                "CC####### ########. ######### ######### ######### ######### ######### ######### #########",
            ].iter().enumerate() {
                for (z, row) in layer.split_whitespace().enumerate() {
                    for (x, ch) in row.bytes().enumerate() {
                        let block = match ch {
                            b'.' => "air", b'~' => "water", b'C' => "copper_ore",
                            b'#' => "stone", _ => unreachable!(),
                        };
                        w.set(at(x as i32 - 3, y as i32 - 2, z as i32 - 3), block);
                    }
                }
            }
            let mut iron = Item::new("iron_pickaxe", 1);
            iron.damage = iron.max_damage - 192;
            s.inventory[27] = Some(iron);
            let history = [at(5,1,1), at(4,0,1), at(5,4,-2), at(3,2,-2), at(2,1,0), f];
            assert!(return_path::branch_ascent(&s, &w, &history).is_none());
            assert!(super::super::prospect::shelf::route(&s, &w, &history, &[], Mineral::Diamond).is_none());
            let stage = goal("credits").with("freshWorld", true);
            let hint = Json::obj().with("kind", "scout").with("nearbyMatches", 0)
                .with("lookFor", vec!["diamond_ore", "deepslate_diamond_ore"]);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj().with("next", hint.clone());
            c.last_survey = Some(f);
            c.ore_surveys = history.to_vec();
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_eq!(c.last.s("strategy"), Some("shelf_descent"), "{}", c.last);
            assert!(b.nav.segment_complete && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            let path = &b.nav.moves;
            assert_eq!(path[0].kind, MoveKind::Ascend);
            assert_eq!(path[1].kind, MoveKind::Traverse);
            assert_eq!(path[2].kind, MoveKind::Ascend);
            let end = path.last().unwrap();
            assert!(end.kind == MoveKind::Descend && !end.breaks.is_empty());
            assert!(history.iter().all(|p| p.dist_sqr(end.to) > 4));
            for (cell, id) in [(f.up().up(), "stone"), (at(1,1,0), "water"), (at(2,0,0), "gravel")] {
                let mut blocked = w.clone();
                blocked.set(cell, id);
                assert!(return_path::shelf_branch(Mineral::Diamond, &s, &blocked, &history, &[]).is_none());
            }
            assert!(return_path::shelf_branch(Mineral::Diamond, &s, &w, &history, &c.shelf_attempts).is_none());
            let mut starter = s.clone();
            starter.inventory.fill(None);
            starter.inventory[0] = Some(Item::new("stone_pickaxe", 1));
            assert!(return_path::shelf_branch(Mineral::Iron, &starter, &w, &history, &[]).is_some());
            assert!(return_path::shelf_branch(Mineral::Diamond, &starter, &w, &history, &[]).is_none());
            let mut supports = vec![f.down()];
            for m in path {
                assert_eq!(m.from, s.feet());
                assert!(!m.sprint && m.place.is_none());
                assert!(super::super::prospect::shelf::retain(&s, &w, m, Mineral::Diamond));
                for &q in &m.breaks {
                    assert!(!supports.contains(&q));
                    assert!(w.block(q).is_some_and(|b| b.id == "stone"));
                    w.set(q, "air");
                }
                supports.push(m.to.down());
                s.pos = m.to.bottom_center();
            }
        }
    }

    #[test]
    fn stalled_diamond_scout_crosses_supported_roof_instead_of_retrying_a_depth() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            s.pos.y = 88.;
            s.integrated = true;
            s.inventory[2] = Some(Item::new("iron_pickaxe", 1));
            if dx != 0 {
                // A spare stone pick can pay for the approach, leaving
                // a worn iron pick available for the actual ore.
                for (slot,name,left) in [(2,"iron_pickaxe",9),(8,"stone_pickaxe",25)] {
                    let mut pick = Item::new(name,1);
                    pick.damage = pick.max_damage - left;
                    s.inventory[slot] = Some(pick);
                }
                s.selected = 8;
            }
            let f = s.feet();
            w.set(f.down(), "stone");
            // There is no supported tread under the first five columns.
            // An open shaft overhead cannot turn a cave into a landing.
            for i in 1..=6 {
                for y in -1..=2 { w.set(f.offset(dx*i,y,dz*i), "stone"); }
            }
            let landing = f.offset(6*dx,-1,6*dz);
            w.set(landing.down(), "stone");
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.heading = 1;
            c.last = Json::obj();
            c.last_survey = Some(f);
            c.stationary_surveys = 5;
            let hint = Json::obj().with("kind","scout").with("nearbyMatches",0)
                .with("lookFor",vec!["diamond_ore","deepslate_diamond_ore"]);
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.s("strategy"),Some("shelf_descent"),"{}",c.last);
            assert_eq!(c.last.b("diamondShelf"),Some(true));
            assert!(matches!(b.nav.goal, Some(Goal::Block(p)) if p == landing));
            assert_eq!(b.nav.moves.len(),6);
            assert!(b.nav.segment_complete && b.nav.settings.allow_break && !b.nav.settings.allow_place);
            assert_eq!(b.nav.moves.last().unwrap().kind,crate::path::MoveKind::Descend);
            // No progress on that route. A slightly longer corridor
            // is now loaded in the opposite direction.
            b.nav.stop();
            b.nav_task = None;
            for i in 1..=7 {
                for y in -1..=2 { w.set(f.offset(-dx*i,y,-dz*i), "stone"); }
            }
            let other = f.offset(-7*dx,-1,-7*dz);
            w.set(other.down(), "stone");
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert!(matches!(b.nav.goal, Some(Goal::Block(p)) if p == other), "{}",c.last);
        }
    }

    #[test]
    fn deep_scout_requires_health_food_tool_and_permission() {
        let (_, mut s, w) = fixture();
        let ids = ["diamond_ore", "deepslate_diamond_ore"];
        assert!(resource_direction(&s, &w, &ids, true, 1).is_none());
        s.inventory[2] = Some(Item::new("iron_pickaxe", 1));
        assert!(resource_direction(&s, &w, &ids, false, 1).is_none());
        for bearing in [1, 4] {
            assert!(matches!(
                resource_direction(&s, &w, &ids, true, bearing),
                Some((Goal::Block(p), "stone_stair")) if p.y == 60 && (p.x.abs()+p.z.abs()) == 4
            ));
        }
        s.food = 3;
        assert!(resource_direction(&s, &w, &ids, true, 1).is_none());
        s.food = 20;
        s.health = 5.;
        assert!(resource_direction(&s, &w, &ids, true, 1).is_none());
    }

    #[test]
    fn exposure_beats_descent_and_portal_relocation_needs_dry_space() {
        let (_, s, mut w) = fixture();
        let p = s.feet().offset(5, 0, 0);
        for name in ["diamond_ore", "gravel", "obsidian", "dirt"] {
            w.set(p, name);
            assert!(matches!(resource_direction(&s,&w,&[name],false,1),Some((Goal::GetTo(q),_)) if q==p));
        }
        w.set(p.up(), "lava");
        assert!(resource_direction(&s, &w, &["obsidian"], false, 1).is_none());
        let dest = portal_site(&s, &w, 0).unwrap();
        assert_ne!(dest, s.feet());
        assert!(footing(&w, dest));
        w.limit = 3;
        assert!(portal_site(&s, &w, 0).is_none());
    }

    #[test]
    fn proactive_shelter_needs_consent_materials_and_safe_distance() {
        for (enabled, stock, distance, expected) in [
            (false, 20, 9., false),
            (true, 0, 9., false),
            (true, 20, 2., false),
            (true, 20, 9., true),
        ] {
            let (mut b, mut s, w) = fixture();
            s.health = 8.;
            if stock > 0 {
                s.inventory[1] = Some(Item::new("cobblestone", stock));
            }
            s.entities.push(EntityInfo {
                alive: true,
                hostile: true,
                pos: s.pos.add(Vec3::new(distance, 0., 0.)),
                kind: "minecraft:zombie".into(),
                ..Default::default()
            });
            start(&mut b, &s, &w, goal("credits").with("autoShelter", enabled));
            tick(&mut b, &mut s, &w, 1);
            let r = b.campaign_status(&s);
            assert_eq!(r.s("phase") == Some("sheltering"), expected, "{r}");
            if expected {
                assert!(
                    r.get("lastResult")
                        .unwrap()
                        .get("reply")
                        .unwrap()
                        .get("plan")
                        .unwrap()
                        .get("exit")
                        .is_some()
                );
            }
        }
    }

    #[test]
    fn successful_forage_handoff_records_no_failure() {
        let (mut b, mut s, mut w) = fixture();
        s.food = 13;
        w.set(s.feet().offset(2, 0, 0), "sweet_berry_bush[age=3]");
        start(&mut b, &s, &w, goal("food"));
        tick(&mut b, &mut s, &w, 10);
        tick(&mut b, &mut s, &w, 350);
        let r = b.campaign_status(&s);
        assert_eq!(r.s("phase"), Some("foraging"), "{r}");
        assert_eq!(r.i("failureCount"), Some(0));
        assert_eq!(r.get("lastResult").unwrap().s("action"), Some("world.use_block"));
    }

    #[test]
    fn repeated_stone_scouts_in_one_spot_walk_far_away() {
        let (mut b, s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true).with("allowBreak", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj().with("phase", "needs_assistance");
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["stone", "cobblestone"]);
        let mut escaped = None;
        for n in 1..=STONE_LOOP_LIMIT {
            b.nav_task = None;
            b.scout(&mut c, &s, &w, &stage, &hint);
            if c.last.s("strategy") == Some("escape_stone_loop") {
                escaped = Some(n);
                break;
            }
        }
        assert_eq!(escaped, Some(STONE_LOOP_LIMIT), "{}", c.last);
        let d = c.last.get("destination").and_then(Json::as_array).unwrap();
        let (x, z) = (d[0].as_f64().unwrap() as i32, d[1].as_f64().unwrap() as i32);
        let f = s.feet();
        let far = horizontal_dist_sqr(f, BlockPos::new(x, f.y, z));
        assert!(far >= 30 * 30, "escape leg too short: {far}");
        assert_eq!(c.stone_loop, None);
        // Other searches never count toward it.
        let logs = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
        b.scout(&mut c, &s, &w, &stage, &logs);
        assert_eq!(c.stone_loop, None);
    }

    #[test]
    fn displaced_obsidian_pin_gets_one_verified_walk_after_a_meal() {
        let (mut b, mut s, mut w) = fixture();
        s.integrated = true;
        s.inventory[0] = Some(Item::new("obsidian", 1));
        s.inventory[1] = Some(Item::new("diamond_pickaxe", 1));
        let t = s.feet().offset(24, -1, 0);
        w.set(t, "obsidian");
        let stage = goal("credits").with("freshWorld", true).with("allowBreak", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        let pin = Json::obj().with("kind", "gather").with("observedAt", t.arr()).with("noTerrainEdits", true);
        c.last = Json::obj().with("phase", "target_stalled");
        b.campaign_failure(&mut c, &s, "target_stalled", &pin);
        b.scout(&mut c, &s, &w, &stage, &pin);
        assert_eq!(c.interrupted_bank.map(|v| v.0), Some(t));
        b.nav.stop();
        b.nav_task = None;
        s.tick += 40;
        s.millis += 2000;
        c.last = Json::obj().with("phase", "needs_assistance");
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["obsidian", "water"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_eq!(c.last.s("strategy"), Some("rejoin_obsidian_bank"), "{}", c.last);
        assert!(c.interrupted_bank.is_none());
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
        let arrival = b.nav.moves.last().unwrap().to;
        assert!(crate::progression::obsidian::stance(&w, t, arrival));
        assert!(b.nav.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));

        s.entities.push(pressure_mob(1,"minecraft:witch",24.,1.));
        assert!(crate::progression::obsidian::rejoin(&s,&w,t).is_none());
        s.entities.clear();
        w.set(t.down(), "lava");
        assert!(crate::progression::obsidian::rejoin(&s,&w,t).is_none());
        w.set(t.down(), "stone");
        w.set(t, "air");
        assert!(crate::progression::obsidian::rejoin(&s,&w,t).is_none());
    }

    #[test]
    fn alternate_mining_position_is_navigation_only() {
        let (mut b, s, mut w) = fixture();
        let p = s.feet().offset(3, 0, 0);
        w.set(p, "stone");
        let stage = resource("cobblestone")
            .with("allowBreak", true)
            .with("allowPlace", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj().with("phase", "needs_assistance");
        let hint = Json::obj().with("kind", "gather").with("observedAt", p.arr());
        for n in 1..=20 {
            b.campaign_failure(&mut c, &s, "verification_failed", &hint);
            b.scout(&mut c, &s, &w, &stage, &hint);
            if n <= 2 {
                assert_eq!(c.last.s("strategy"), Some("change_mining_face"));
                assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
            } else {
                assert_eq!(c.last.s("strategy"), Some("change_bearing"));
            }
        }
        assert_eq!(c.failures.len(), 16);
        assert_eq!(c.failure_count, 20);
        assert_eq!(c.next, 2400);
    }

    #[test]
    fn funded_portal_uses_recorded_stair_if_the_chamber_is_too_narrow() {
        let (mut b, mut s, mut w) = fixture();
        let at = |n: i32| BlockPos::new(n, -54+n, 0);
        s.integrated = true;
        s.inventory[0] = Some(Item::new("obsidian",10));
        s.inventory[1] = Some(Item::new("flint_and_steel",1));
        s.pos = at(8).bottom_center();
        let stage = goal("credits").with("freshWorld",true);
        start(&mut b,&s,&w,stage.clone());
        let mut c = b.campaign.take().unwrap();
        for n in (0..=8).rev() {
            for y in 0..=2 { w.set(at(n).offset(0,y,0),"air"); }
            s.tick += 1;
            s.pos = at(n).bottom_center();
            c.trail.observe(&s,&w,true);
        }
        c.last = Json::obj();
        let hint=Json::obj().with("kind","build_portal");
        s.vel = Vec3::new(0.1,0.,0.);
        b.scout(&mut c,&s,&w,&stage,&hint);
        assert_eq!(c.last.s("strategy"),Some("settling_portal_site"));
        s.vel = Vec3::ZERO;
        b.scout(&mut c,&s,&w,&stage,&hint);
        assert_eq!(c.last.s("strategy"),Some("leave_stone_stair"));
        assert_eq!(b.nav.moves.last().unwrap().to,at(8));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
        assert!(b.nav.moves.iter().all(|m| return_path::still_safe(&s,&w,m)));
    }

    #[test]
    fn portal_approach_leaves_a_mined_trench_for_a_verified_low_roof_site() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut b, mut s, mut w) = fixture();
            let at = |x: i32, h, z: i32| BlockPos::new(x*dx - z*dz, -54+h, x*dz + z*dx);
            for x in -3..=3 {
                for z in -3..=3 {
                    for h in 0..=3 { w.set(at(x,h,z), "air"); }
                    if (0..=1).contains(&x) && (-2..=2).contains(&z) {
                        w.set(at(x,-1,z), "air");
                    }
                }
            }
            s.integrated = true;
            s.pos = at(1,-1,2).bottom_center();
            for (slot, id, n) in [(0,"obsidian",10),(1,"diamond_pickaxe",1),
                (2,"cobblestone",32),(3,"flint_and_steel",1)] {
                s.inventory[slot] = Some(Item::new(id,n));
            }
            let stage = goal("credits").with("freshWorld",true).with("allowBreak",true)
                .with("allowPlace",true).with("explore",true);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            assert!(portal_exit(&s,&w).is_none());
            assert!(portal_site(&s,&w,0).is_none());
            assert!(!c.portal_alcove.start(&s,&w,&stage));
            assert!(portal_landing(&s,&w,&stage.clone().with("allowBreak",false)).is_none());
            c.last = Json::obj();
            b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind","build_portal"));
            assert_eq!(c.last.s("strategy"), Some("approach_portal_alcove"), "{}", c.last);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            assert!(b.nav.moves.iter().all(|m| return_path::still_safe(&s,&w,m)));
            s.pos = b.nav.moves.last().unwrap().to.bottom_center();
            assert_eq!(s.feet().y,-54);
            assert!(c.portal_alcove.start(&s,&w,&stage));
            let mut cuts = 0;
            while let Some((p,_)) = c.portal_alcove.target(&s,&w,&stage) {
                assert!(p.y >= -50 && cuts < 5);
                w.set(p,"air");
                cuts += 1;
            }
            assert_eq!(cuts, 5);
            let (tool, args) = c.portal_alcove.cleared_plan(&s,&w,&stage).unwrap();
            assert_eq!(tool, "baritone.build");
            assert_eq!(args.get("cells").unwrap().as_array().unwrap().len(),18);
            w.set(s.feet().down(),"lava");
            assert!(c.portal_alcove.cleared_plan(&s,&w,&stage).is_none());
        }
    }

    #[test]
    fn portal_relocation_crosses_only_supported_gravel_to_a_stable_open_exit() {
        for (x, z) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            let (mut b, s, mut w) = fixture();
            let f = s.feet();
            let at = |i: i32| f.offset(i*x, 0, i*z);
            // Three gravel layers on stone, with a low ceiling and side
            // walls. Only the third step reaches an open dirt shoulder.
            for i in 0..3 {
                for dy in 1..=3 { w.set(at(i).offset(0, -dy, 0), "gravel"); }
                w.set(at(i).up().up(), "dirt");
                for side in [-1, 1] {
                    for h in 0..=2 { w.set(at(i).offset(z*side, h, -x*side), "stone"); }
                }
            }
            for h in 0..=2 { w.set(at(-1).offset(0, h, 0), "stone"); }
            w.set(at(3).down(), "dirt");
            let stage = goal("credits");
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind", "build_portal"));
            assert_eq!(c.last.s("strategy"), Some("leave_portal_seam"));
            assert_eq!(b.nav.moves.iter().map(|m| m.to).collect::<Vec<_>>(), vec![at(1), at(2), at(3)]);
            assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
            for hazard in ["air", "water", "lava"] {
                w.set(at(2).offset(0, -4, 0), hazard);
                assert!(portal_exit(&s, &w).is_none(), "{hazard}");
            }
        }
    }

    #[test]
    fn portal_move_does_not_authorize_placing_or_breaking_at_relocation_time() {
        let (mut b, s, w) = fixture();
        let stage = goal("credits");
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj().with("phase", "needs_assistance");
        b.scout(&mut c, &s, &w, &stage, &Json::obj().with("kind", "build_portal"));
        assert_eq!(c.last.s("strategy"), Some("relocate_portal"));
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place && !b.nav.settings.allow_water);
    }

    // A sky-open landing sits two blocks below the surrounding hillside.
    // Its only dry walk is down the old stair into a mine under the trees.
    fn stacked_survey() -> Sim {
        let mut w = GridWorld::flat();
        w.ground = 66;
        let top = BlockPos::new(0, 64, 0);
        w.set(top, "air");
        w.set(top.up(), "air");
        for i in 1..=8 {
            for h in 0..=2 { w.set(top.offset(0, h-i, -i), "air"); }
        }
        for i in 1..=16 {
            for h in 0..=1 { w.set(top.offset(i, h-8, -8), "air"); }
        }
        for i in 0..8 {
            for h in 0..=1 { w.set(top.offset(16, h-8, -i), "air"); }
        }
        for (x,z) in [(1,0),(-1,0),(0,1)] {
            w.set(top.offset(x,0,z), "dirt");
            w.set(top.offset(x,1,z), "grass_block");
        }
        Sim::new(w, top.bottom_center())
    }

    #[test]
    fn surface_handoff_climbs_out_instead_of_following_an_xz_match_in_the_mine() {
        let mut sim = stacked_survey();
        let s = sim.snapshot();
        let at = s.feet();
        let mut ctx = crate::path::PathContext::new(&sim.world, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 1;
        let deep = crate::path::plan(&ctx, at, &Goal::Xz { x: 16, z: 0 }, 384);
        assert!(deep.complete && deep.end() == Some(at.offset(16,-8,0)));
        for trunk in [false, true] {
            if trunk { sim.world.set(at.offset(16, 3, 0), "oak_log"); }
            for dig in [false, true] {
                let mut b = Brain::new("qa", "session".into());
                let stage = goal("credits").with("freshWorld", true).with("allowBreak", dig);
                start(&mut b, &s, &sim.world, stage.clone());
                let mut c = b.campaign.take().unwrap();
                c.last = Json::obj();
                let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
                b.scout(&mut c, &s, &sim.world, &stage, &hint);
                if dig {
                    assert_eq!(c.last.s("strategy"), Some("cut_return_step"));
                    assert_eq!(b.nav.moves.len(), 1);
                    let m = &b.nav.moves[0];
                    assert_eq!(m.to.y, at.y + 1);
                    assert_eq!(m.breaks, vec![m.to]);
                    assert!(!b.nav.settings.allow_place);
                } else {
                    assert!(b.nav_task.is_none());
                    assert_eq!(c.last.s("strategy"), Some("no_dry_survey_route"));
                }
            }
        }
    }

    #[test]
    fn survey_pins_a_reachable_surface_stance_and_resurveys_changed_paths() {
        let (mut b, mut s, mut w) = fixture();
        let p = s.feet().offset(3,0,0);
        w.set(p, "stone");
        let stage = goal("credits").with("allowBreak", true).with("allowPlace", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["stone"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        let Some(Goal::Block(end)) = b.nav.goal else { panic!("expected a verified walk") };
        assert!(Goal::GetTo(p).is_in_goal(end));
        assert_eq!(b.nav.moves.last().unwrap().to, end);
        assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
        b.nav.replans = 1;
        c.next = s.millis + 1000;
        b.campaign = Some(c);
        s.millis += 50;
        b.campaign_tick(&s, &w);
        assert!(b.nav_task.is_none());
    }

    #[test]
    fn empty_wood_scout_descends_frozen_slopes_across_stone_handoffs() {
        for (dx, dz) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.pos.y = 136.;
            let origin = s.feet();
            w.ground = 124;
            for f in -18i32..=34 {
                let y = -f.div_euclid(3);
                for side in -18..=18 {
                    let at = origin.offset(dx*f-dz*side, y, dz*f+dx*side);
                    for h in w.ground..at.y {
                        w.set(BlockPos::new(at.x, h, at.z), "stone");
                    }
                    if f <= 4 {
                        w.set(at.down(), if dx == 0 { "snow_block" } else { "packed_ice" });
                        if dx == 0 { w.set(at, "snow[layers=1]"); }
                    }
                }
            }
            let stage = goal("credits").with("freshWorld", true);
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            c.last = Json::obj();
            let hint = Json::obj().with("kind","scout")
                .with("lookFor",vec!["oak_log","spruce_log","warped_stem"]);
            for leg in 0..2 {
                let here = s.feet();
                if leg == 1 {
                    assert!(w.block(here.down()).is_some_and(|v| v.id=="stone"));
                    assert!(!highland_timber(&w, here, &VecDeque::new()));
                    assert!(highland_timber(&w, here, &c.surface_surveys));
                }
                b.scout(&mut c, &s, &w, &stage, &hint);
                assert_eq!(c.last.s("strategy"),Some("change_bearing"),"{}",c.last);
                let end = b.nav.moves.last().unwrap().to;
                assert!(end.y < here.y && end.y >= here.y-3, "{here:?} -> {end:?}");
                assert!(!b.nav.settings.allow_break && !b.nav.settings.allow_place);
                assert!(b.nav.moves.iter().all(|m| m.to.y >= m.from.y-1
                    && m.to.y>=here.y-3 && m.place.is_none() && m.breaks.is_empty()));
                s.pos = end.bottom_center();
                s.tick += 80;
                b.nav.stop();
                b.nav_task = None;
            }
        }
    }

    #[test]
    fn barren_timber_scout_walks_down_badlands_before_exhausting_hunger() {
        for (ground, hunger, prior, stocked, walk) in [
            ("terracotta",20,true,false,true),
            ("orange_terracotta",14,false,false,true),
            ("brown_terracotta",20,false,false,false),
            ("terracotta",14,true,true,false),
        ] {
            let (mut b, mut s, mut w) = fixture();
            s.integrated = true;
            s.food = hunger;
            s.pos.y = 113.;
            if stocked { s.inventory[0] = Some(Item::new("cooked_beef",1)); }
            else if hunger < 20 { s.inventory[0] = Some(Item::new("rabbit_hide",1)); }
            let here = s.feet();
            w.ground = here.y;
            w.set(here.down(),ground);
            for x in -25..=-2 {
                for z in -25..=25 {
                    w.set(here.offset(x,-1,z),"air");
                    w.set(here.offset(x,-2,z),ground);
                }
            }
            let stage = goal("credits").with("freshWorld",true);
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            // scout normally receives the completed mission's status object.
            c.last = Json::obj().with("phase", "needs_assistance");
            if prior { c.remember_surface(here.offset(12,0,0),s.tick); }
            let hint = Json::obj().with("kind","scout").with("nearbyMatches",0)
                .with("lookFor",vec!["oak_log","spruce_log","warped_stem"]);
            b.scout(&mut c,&s,&w,&stage,&hint);
            assert_eq!(c.last.s("strategy"),Some("change_bearing"),"{}",c.last);
            assert_eq!(b.nav.settings.allow_sprint,!walk,"{ground} {prior}");
            assert_eq!(b.nav.moves.last().unwrap().to.y,here.y-1);
            assert!(b.nav.moves.iter().all(|m| (!walk || !m.sprint) && m.place.is_none()
                && m.breaks.is_empty() && m.to.y >= m.from.y-1));
        }
    }

    #[test]
    fn blind_bootstrap_wont_choose_a_tall_cave_instead_of_open_timber_ground() {
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (_, mut s, mut w) = fixture();
            s.integrated = true;
            s.pos.y = 85.;
            w.ground = 85;
            let start = s.feet();
            let at = |x,y,z| start.offset(x*dx-z*dz,y,x*dz+z*dx);
            for x in -18..=18 {
                for z in -18..=18 {
                    if x > 0 { w.set(at(x,-1,z), "air"); }
                    w.set(at(x,11,z), if x > 0 { "stone" } else { "spruce_leaves" });
                }
            }
            assert!(forage_exit::preserve_open(&s, &w, start));
            let target = at(16,-1,0);
            let bearing = (dz as f64).atan2(dx as f64);
            let survey = |goal, stay| survey_walk(&s,&w,&goal,bearing,16.,
                &VecDeque::new(),0,true,stay).unwrap().0.last().unwrap().to;
            let blind = Goal::Xz { x: target.x, z: target.z };
            assert!(forage_exit::tall_roof(&w, survey(blind.clone(), false)));
            assert!(!forage_exit::tall_roof(&w, survey(blind, true)));
            assert_eq!(survey(Goal::Block(target),true),target);
            let short = forage_exit::ridge_route(&s,&w,6.,&VecDeque::new()).unwrap();
            assert!(!forage_exit::tall_roof(&w, short.last().unwrap().to));
            assert!(short.iter().all(|m|m.place.is_none() && m.breaks.is_empty()));
            s.pos = target.bottom_center();
            assert!(!forage_exit::preserve_open(&s,&w,target));
        }
    }

    #[test]
    fn frozen_wood_survey_prefers_lower_nearby_steps_but_never_a_cliff() {
        let (_, mut s, mut w) = fixture();
        s.pos.y = 145.;
        let start = s.feet();
        w.ground = start.y;
        w.set(start.down(), "packed_ice");
        // The far ring is level or inaccessible. A short western
        // shelf is reachable until the unsupported four-block lip.
        for x in -22..=-2 {
            for z in -18..=18 {
                let depth = if x < -9 { 5 } else { 1 };
                for n in 1..=depth { w.set(start.offset(x,-n,z), "air"); }
            }
        }
        let preferred = Goal::Xz { x:start.x+16, z:start.z };
        let survey = |downhill| survey_walk(&s,&w,&preferred,0.,16.,
            &VecDeque::new(),0,downhill, false).unwrap().0;
        assert_eq!(survey(false).last().unwrap().to, start.offset(16,0,0));
        let path = survey(true);
        assert_eq!(path.last().unwrap().to.y, start.y-1);
        assert!(path.iter().all(|m| m.to.x>=start.x-9 && m.to.y>=m.from.y-1));
    }

    #[test]
    fn dry_survey_can_leave_sandstone_across_supported_dunes_only() {
        let (_, s, mut w) = fixture();
        let start = s.feet();
        // A sandstone rim above water with a sand beach on the other side.
        w.set(start.down(), "sandstone");
        w.set(start.down().down(), "water");
        for x in -5..=5 {
            for z in -5..=5 {
                if x == 0 && z == 0 { continue; }
                let p = start.offset(x, -1, z);
                w.set(p, "sand");
                w.set(p.down(), "sand");
                w.set(p.down().down(), "sandstone");
            }
        }
        let goal = Goal::Block(start.offset(4, 0, 0));
        let (moves, preferred) = survey_walk(&s, &w, &goal, 0., 4., &VecDeque::new(), 0, false, false).unwrap();
        assert!(preferred && moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
        for x in -1..=1 {
            for z in -1..=1 {
                if x != 0 || z != 0 { w.set(start.offset(x, -3, z), "water"); }
            }
        }
        assert!(survey_walk(&s, &w, &goal, 0., 4., &VecDeque::new(), 0, false, false).is_none());
    }

    #[test]
    fn fallback_survey_avoids_recent_ends_and_expires_history() {
        let (mut b, mut s, w) = fixture();
        let stage = resource("oak_log");
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let first = s.feet();
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
        b.scout(&mut c, &s, &w, &stage, &hint);
        let Some(Goal::Block(end)) = b.nav.goal else { panic!("no outbound walk") };
        assert_eq!(end, first.offset(16, 0, 0));
        s.pos = end.bottom_center();
        s.tick += 80;
        // A reversed bearing would retrace this leg, even if the earlier
        // landing is a block or two away from the rounded radial sample.
        for offset in [0, 2] {
            let (moves, preferred) = survey_walk(&s, &w, &Goal::Xz { x: first.x, z: first.z },
                std::f64::consts::PI, 16. - offset as f64, &c.surface_surveys, 0, false, false).unwrap();
            assert!(!preferred);
            assert!(moves.last().unwrap().to.dist_sqr(first) >= 100);
            assert!(moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()));
        }
        c.remember_surface(end, s.tick + 600);
        assert_eq!(c.surface_surveys.len(), 1);
        for i in 1..=32 { c.remember_surface(first.offset(i, 0, 0), s.tick + 600 + i as u64); }
        assert_eq!(c.surface_surveys.len(), 16);
        c.reset_stage_routes();
        assert!(c.surface_surveys.is_empty());
    }

    #[test]
    fn survey_follows_requested_trunk_down_a_dry_hill_in_short_legs() {
        let (_, mut s, mut w) = fixture();
        let start = s.feet();
        w.ground = start.y - 6;
        for x in 0..6 {
            for y in -6..-x { w.set(start.offset(x, y, 0), "stone"); }
        }
        let tree = start.offset(8, -6, 0);
        w.set(start.offset(3, 0, 2), "spruce_log");
        w.set(tree, "oak_log");
        assert_eq!(nearest_tree(&s, &w, &["oak_log"]), Some(tree));
        assert!(nearest_tree(&s, &w, &["birch_log"]).is_none());
        let goal = Goal::GetTo(tree);
        for _ in 0..2 {
            let (moves, preferred) = survey_walk(&s, &w, &goal, 0., 16., &VecDeque::new(), 0, false, false).unwrap();
            assert!(preferred);
            assert!(moves.iter().all(|m| m.to.y >= s.feet().y - 3
                && m.to.y >= m.from.y - 1 && m.breaks.is_empty() && m.place.is_none()));
            s.pos = moves.last().unwrap().to.bottom_center();
        }
        assert!(goal.is_in_goal(s.feet()));
    }

    #[test]
    fn a_long_retreat_does_not_reverse_the_timber_search() {
        for (dx,dz) in [(-1,0),(1,0),(0,-1),(0,1)] {
            for sideways in [false,true] {
                let (mut b,mut s,w)=fixture();
                let stage=goal("credits").with("freshWorld",true);
                start(&mut b,&s,&w,stage.clone());
                let mut c=b.campaign.take().unwrap();
                let from=s.feet();
                c.remember_surface(from,s.tick);
                c.search_origin=Some(from);
                c.survey_pending=Some(from.offset(dx*16,0,dz*16));
                let (x,z)=if sideways {(-dz,dx)} else {(-dx,-dz)};
                s.pos=from.offset(x*48,0,z*48).bottom_center();
                s.tick+=300;
                c.last=Json::obj();
                let hint=Json::obj().with("kind","scout").with("lookFor",vec!["oak_log"]);
                b.scout(&mut c,&s,&w,&stage,&hint);
                assert_eq!(c.survey_pending,Some(s.feet().offset(dx*16,0,dz*16)));
                assert!(b.nav.moves.iter().all(|m|m.breaks.is_empty() && m.place.is_none()));
            }
        }
    }

    #[test]
    fn interrupted_surface_walk_keeps_the_actual_detour_heading() {
        for (dx, dz) in [(-1, 0), (0, 1), (0, -1), (1, 0)] {
            let (mut b, mut s, w) = fixture();
            let stage = resource("oak_log");
            start(&mut b, &s, &w, stage.clone());
            let mut c = b.campaign.take().unwrap();
            let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
            let from = s.feet();
            c.remember_surface(from, s.tick);
            c.search_origin = Some(from);
            c.survey_pending = Some(from.offset(dx * 16, 0, dz * 16));
            for _ in 0..4 {
                s.pos = s.feet().offset(dx * 8, 0, dz * 8).bottom_center();
                s.tick += 40;
                c.last = Json::obj();
                b.scout(&mut c, &s, &w, &stage, &hint);
                let end = s.feet().offset(dx * 16, 0, dz * 16);
                assert!(matches!(b.nav.goal, Some(Goal::Block(p)) if p == end));
                assert_eq!(c.survey_pending, Some(end));
                assert!(!c.surface_surveys.iter().any(|&(p, _)| p == end));
            }
            let blocked = c.survey_pending.unwrap();
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert_ne!(c.survey_pending, Some(blocked));
            assert!(c.surface_surveys.iter().any(|&(p, _)| p == blocked));
            c.reset_stage_routes();
            assert!(c.survey_pending.is_none() && c.search_origin.is_none());
        }
    }

    #[test]
    fn treeless_survey_advances_until_a_leg_is_blocked() {
        let (mut b, mut s, w) = fixture();
        let stage = resource("oak_log").with("allowBreak", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.last = Json::obj();
        let hint = Json::obj().with("kind", "scout").with("lookFor", vec!["oak_log"]);
        let start = s.feet();
        for _ in 0..6 {
            b.scout(&mut c, &s, &w, &stage, &hint);
            assert!(!b.nav.settings.allow_break);
            let Some(Goal::Block(p)) = b.nav.goal else {
                panic!("expected a checked survey stance")
            };
            assert_eq!(p.y, start.y);
            s.pos = p.bottom_center();
        }
        assert!(start.dist_sqr(s.feet()) >= 90 * 90);
        b.scout(&mut c, &s, &w, &stage, &hint);
        let old = c.last.get("destination").cloned();
        b.scout(&mut c, &s, &w, &stage, &hint);
        assert_ne!(old, c.last.get("destination").cloned());
    }

    #[test]
    fn distant_empty_respawn_and_rebuilt_kit_grant_one_bounded_surface_retry() {
        for reason in ["rebuilt","local","kept","explicit","no_water","unsafe","full_budget"] {
            let (mut b, mut s, w) = fixture();
            s.integrated = true;
            let mut stage = goal("credits").with("freshWorld",true).with("autoRespawn",true);
            if reason == "explicit" { stage.set("lakeSearchLegs",68); }
            start(&mut b,&s,&w,stage.clone());
            let mut c = b.campaign.take().unwrap();
            let high = reason == "full_budget";
            c.lava_start = Some(if high { 42 } else { 20 });
            c.lake_legs = if high { 79 } else { 57 };
            s.dead = true;
            s.screen_open = true;
            s.screen = Some("death".into());
            assert_eq!(b.recover_death(&mut c,&s),None);
            s.millis += 1001;
            assert_eq!(b.recover_death(&mut c,&s),None);
            assert_eq!(c.respawns,1);
            s.dead = false;
            s.screen_open = false;
            s.screen = None;
            if reason != "local" { s.pos.x += 200.; }
            if reason == "kept" { s.inventory[0] = Some(Item::new("water_bucket",1)); }
            assert_eq!(b.recover_death(&mut c,&s),None);
            let _ = c.reclaim.tick(&s,&w);
            c.observe_lava_supplies(&s,&stage);
            assert_eq!(c.rebuilt_lake_limit,None);
            c.lake_legs += 1;
            s.pos.z += 128.;
            s.inventory[1] = Some(Item::new("bucket",1));
            s.inventory[2] = Some(Item::new("flint_and_steel",1));
            if reason != "no_water" { s.inventory[0] = Some(Item::new("water_bucket",1)); }
            if reason == "unsafe" { s.health = 8.; }
            c.observe_lava_supplies(&s,&stage);
            if reason != "rebuilt" && !high {
                assert_eq!(c.rebuilt_lake_limit,None,"{reason}");
                continue;
            }
            let cap = if high { 96 } else { 82 };
            assert_eq!(c.rebuilt_lake_limit,Some(cap));
            assert_eq!(c.lake_legs,if high {80} else {58});
            c.lake_legs=cap-1;
            assert!(c.survey_lakes(&stage));
            assert!(!c.survey_lakes(&stage.clone().with("lakeSearchLegs",68)));
            c.lake_legs=cap;
            c.reset_stage_routes();
            c.observe_lava_supplies(&s,&stage);
            assert!(!c.survey_lakes(&stage));
            b.checkpoint(&mut c,&s,Json::obj());
            assert_eq!(c.rebuilt_lake_limit,None);
        }
    }

    #[test]
    fn default_lava_budget_starts_once_after_the_river_and_keeps_explicit_caps() {
        let (mut b, mut s, w) = fixture();
        let stage = goal("credits").with("freshWorld", true);
        start(&mut b, &s, &w, stage.clone());
        let mut c = b.campaign.take().unwrap();
        c.lake_legs = 24; // seven gravel legs and seventeen water legs
        s.inventory[0] = Some(Item::new("bucket", 2));
        s.inventory[1] = Some(Item::new("flint_and_steel", 1));
        c.observe_lava_supplies(&s, &stage);
        assert_eq!(c.lava_start, None);
        s.inventory[0] = Some(Item::new("bucket", 1));
        s.inventory[2] = Some(Item::new("water_bucket", 1));
        for cap in [0, 24, 48] {
            let explicit = stage.clone().with("lakeSearchLegs", cap);
            c.observe_lava_supplies(&s, &explicit);
            assert_eq!(c.lava_start, None);
            assert_eq!(c.survey_lakes(&explicit), cap > 24);
        }
        c.observe_lava_supplies(&s, &stage);
        assert_eq!(c.lava_start, Some(24));
        c.lake_legs = 48;
        assert!(c.survey_lakes(&stage));
        assert!(!c.survey_lakes(&stage.clone().with("lakeSearchLegs", 48)));
        c.lake_recovery.retries = LakeRecovery::LIMIT;
        assert!(!c.survey_lakes(&stage));
        c.reset_stage_routes();
        c.lake_legs = 71;
        s.inventory[2] = None;
        c.observe_lava_supplies(&s, &stage);
        s.inventory[2] = Some(Item::new("water_bucket", 1));
        c.observe_lava_supplies(&s, &stage);
        assert!(c.survey_lakes(&stage));
        c.lake_legs = 72;
        assert!(!c.survey_lakes(&stage));
        b.checkpoint(&mut c, &s, Json::obj());
        assert_eq!(c.lava_start, None);
        assert_eq!(c.lake_legs, 0);
        c.lake_legs = 48;
        assert!(!c.survey_lakes(&stage));
        c.observe_lava_supplies(&s, &stage);
        assert!(c.survey_lakes(&stage));
        c.lake_legs = 96;
        assert!(!c.survey_lakes(&stage));
    }
}
