//! Cast a frame against a solid mould. Verify every conversion before
//! fetching another bucket. No diamond pick or pre-existing obsidian needed.
mod edge;
mod grade;
mod scaffold;
mod search;
pub(crate) const MIN_BLOCKS: u32 = 20;
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{Aabb, BlockPos, Vec3, view_vector},
    inventory::{is_throwaway, throwaway_count},
    snapshot::{Crosshair, Snapshot},
};
#[cfg(test)]
use search::approach_bank;
type Step = (String, Json);
const DIR: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
// Each triple gives the frame cell and the column carrying the water.
// Keep the final source on the spare corner until the lintel has set.
const CAST: [(i32, i32, i32); 10] = [
    (1, 0, 1),
    (0, 1, 1),
    (0, 2, 1),
    (0, 3, 1),
    (2, 0, 2),
    (3, 1, 2),
    (3, 2, 2),
    (3, 3, 2),
    (1, 4, 2),
    (2, 4, 3),
];
fn xyz(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}
fn pause() -> Step {
    ("game.get_state".into(), Json::obj())
}
fn ready(item: &str) -> Step {
    (
        "inventory.ensure_hotbar".into(),
        Json::obj().with("item", item),
    )
}
fn walk(p: BlockPos) -> Step {
    (
        "baritone.goto".into(),
        xyz(p)
            .with("allowBreak", false)
            .with("allowPlace", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("maxFall", 2),
    )
}
fn held(s: &Snapshot, id: &str) -> bool {
    s.held().is_some_and(|it| it.count > 0 && it.short() == id && it.durability_left() != Some(0))
}
fn charges(s: &Snapshot) -> u32 {
    s.inventory.iter().take(36).flatten()
        .filter(|it| it.short() == "fire_charge" && it.durability_left() != Some(0))
        .map(|it| it.count).fold(0, u32::saturating_add)
}

// The automated outbound route must leave a spare charge to relight the
// return portal. Only count items the hotbar adapter can actually select.
pub(crate) fn igniter(s: &Snapshot) -> Option<&'static str> {
    if s.inventory.iter().take(36).flatten().any(|it|
        it.count > 0 && it.short() == "flint_and_steel" && it.durability_left() != Some(0))
    {
        return Some("flint_and_steel");
    }
    (charges(s) >= 2).then_some("fire_charge")
}

fn fit_to_cast(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && !s.creative
        && !s.in_lava
        && !s.on_fire
        && s.health > 10.
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
}
fn safe(s: &Snapshot) -> bool {
    fit_to_cast(s)
        && !s
            .entities
            .iter()
            .any(|e| e.alive && e.hostile && e.pos.distance(s.pos) < 7.)
}
fn air(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.is_air())
}
fn solid(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
}
fn source(w: &dyn BlockView, p: BlockPos, water: bool) -> bool {
    w.block(p).is_some_and(|b| {
        if water {
            b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. })
        } else {
            b.id == "lava" && b.fluid == Fluid::Lava { source: true }
        }
    })
}
fn obs(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.id == "obsidian")
}
fn occupied(s: &Snapshot, p: BlockPos) -> bool {
    let bounds = Aabb::block(p);
    bounds.intersects(&Aabb::entity(s.pos, 0.6, 1.8))
        || s.entities
            .iter()
            .any(|e| e.alive && e.short_kind() != "item" && bounds.intersects(&e.aabb()))
}
#[derive(Clone)]
struct Site {
    base: BlockPos,
    rear: (i32, i32),
    bank: BlockPos,
    pool: Vec<BlockPos>,
    compact: bool,
    light: Option<scaffold::Layout>,
}
impl Site {
    fn p(&self, x: i32, y: i32, z: i32) -> BlockPos {
        let (a, b) = self.rear;
        self.base.offset(x * b + z * a, y, -x * a + z * b)
    }
    fn face(&self) -> &'static str {
        match self.rear {
            (1, 0) => "west",
            (-1, 0) => "east",
            (0, 1) => "north",
            _ => "south",
        }
    }
    fn mould(&self) -> Vec<BlockPos> {
        if self.light.is_some() {
            return self.light_mould();
        }
        let mut v = Vec::with_capacity(39);
        // Build rear access stairs first, so the builder can see the upper faces.
        for y in 0..3 {
            for x in y..3 {
                v.push(self.p(x, y, 2))
            }
        }
        for y in 0..5 {
            for x in if self.compact && y == 3 {
                [1, 2, 3, 0]
            } else {
                [2, 1, 3, 0]
            } {
                // No pour uses the far upper corner. It has no easy
                // viewpoint once the other three cells are in place.
                if y != 4 || x != 0 {
                    v.push(self.p(x, y, 1))
                }
            }
        }
        for x in [-1, 4] {
            v.push(self.p(x, 0, 0))
        }
        if self.compact {
            // Lower the front channel into a catch basin, raise the work
            // deck across its full width, and give it a direct dry stair.
            for x in [-1, 4] {
                v.push(self.p(x, 0, -1))
            }
            for x in [0, 3] {
                for y in 0..2 {
                    v.push(self.p(x, y, -2))
                }
            }
        } else {
            for x in 0..4 {
                v.push(self.p(x, 0, -1))
            }
        }
        for y in 0..2 {
            for x in [1, 2] {
                v.push(self.p(x, y, -2))
            }
        }
        if self.compact {
            for x in [1, 2] {
                v.push(self.p(x, 0, -3))
            }
        }
        v
    }
    // Check both directions before spending the inventory. A one-way descent
    // into a basin is no use for carrying ten buckets back to the frame.
    fn accessible(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        use crate::path::{Goal, PathContext, plan};
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_water = false;
        ctx.max_fall = 2;
        if !plan(&ctx, s.feet(), &Goal::Block(self.bank), 240).complete {
            return false;
        }
        // Project only the planned mould for this dry-route check. Runtime
        // actions still require observed supports and verified conversions.
        struct Built<'a>(&'a dyn BlockView, std::collections::HashSet<BlockPos>);
        impl BlockView for Built<'_> {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                if self.1.contains(&p) {
                    Some(crate::blocks::classify("cobblestone"))
                } else {
                    self.0.block(p)
                }
            }
        }
        let built = Built(w, self.mould().into_iter().collect());
        let ctx = PathContext {
            world: &built,
            ..ctx
        };
        let deck = self.p(1, 2, -2);
        plan(&ctx, self.bank, &Goal::Block(deck), 320).complete
            && plan(&ctx, deck, &Goal::Block(self.bank), 320).complete
    }
    fn dry_access(&self, w: &dyn BlockView) -> bool {
        [1, 2]
            .into_iter()
            .all(|x| air(w, self.p(x, 2, -2)) && air(w, self.p(x, 1, -3)))
            && [-1, 4]
                .into_iter()
                .all(|x| air(w, self.p(x, 1, -1)) && air(w, self.p(x, 1, 0)))
    }
    fn clear_site(&self, w: &dyn BlockView) -> bool {
        (-1..=4).all(|x| {
            (-3..=2).all(|z| {
                let p = self.p(x, 0, z);
                solid(w, p.down()) && (0..=5).all(|y| air(w, p.offset(0, y, 0)))
            })
        })
    }
}
#[cfg(test)]
fn choose(s: &Snapshot, w: &dyn BlockView) -> Option<Site> {
    choose_for(s, w, false)
}
fn choose_for(s: &Snapshot, w: &dyn BlockView, allow_break: bool) -> Option<Site> {
    if !safe(s)
        || !s.on_ground
        || s.in_water
        || s.count("bucket") == 0
        || s.count("water_bucket") == 0
        || igniter(s).is_none()
        || throwaway_count(s) < MIN_BLOCKS - 8
    {
        return None;
    }
    choose_bank(s, w, allow_break)
}

// A stack of empty buckets needs one extra slot for the first fill.
// This is only a supply check. A real cast still requires a bank preview.
pub(crate) fn compact_before_fill(s: &Snapshot) -> bool {
    s.count("water_bucket") == 0 && edge::kit(s, true).is_some()
}

// An empty bucket pair may be one water pickup away from a runnable bank.
// Only preview the terrain here. Execution still requires a real water
// bucket and a second complete inspection in choose_for.
pub(crate) fn ready_after_fill(s: &Snapshot, w: &dyn BlockView, allow_break: bool) -> bool {
    safe(s)
        && s.on_ground
        && !s.in_water
        && s.count("water_bucket") == 0
        && s.inventory.iter().take(36).flatten().filter(|i| i.short() == "bucket")
            .map(|i| i.count).sum::<u32>() >= 2
        && s.inventory.iter().take(36).any(Option::is_none)
        && igniter(s).is_some()
        && throwaway_count(s) >= MIN_BLOCKS - 8
        && (allow_break && edge::ready_after_fill(s, w) || choose_bank(s, w, allow_break).is_some())
}

fn choose_bank(s: &Snapshot, w: &dyn BlockView, allow_break: bool) -> Option<Site> {
    let f = s.feet();
    let mut banks = vec![];
    for dy in [-1, 0, -2, -3, 1] {
        for dx in -9..=9 {
            for dz in -9..=9 {
                let p = f.offset(dx, dy, dz);
                if !source(w, p, false) || !air(w, p.up()) {
                    continue;
                }
                for (a, b) in DIR {
                    let bank = p.offset(a, 1, b);
                    if solid(w, bank.down()) && air(w, bank) && air(w, bank.up()) {
                        banks.push((f.dist_sqr(bank), bank, (a, b)));
                    }
                }
            }
        }
    }
    site_from_banks(s, w, banks, allow_break)
}

type Bank = (i64, BlockPos, (i32, i32));
fn site_from_banks(
    s: &Snapshot,
    w: &dyn BlockView,
    mut banks: Vec<Bank>,
    allow_break: bool,
) -> Option<Site> {
    banks.sort_by_key(|v| v.0);
    let mut route_checks = 0;
    'banks: for (_, bank, (a, b)) in banks.into_iter().take(12) {
        let mut pool = vec![];
        for depth in 1..=3 {
            for side in [0, -1, 1, -2, 2, -3, 3] {
                let p = bank.offset(side * b - depth * a, -1, -side * a - depth * b);
                if source(w, p, false) && air(w, p.up()) && (side.abs() <= 1 || depth <= 2) {
                    pool.push(p);
                }
            }
        }
        if pool.len() < 10 {
            continue;
        }
        if throwaway_count(s) < 35 {
            if let Some(site) =
                scaffold::select(s, w, bank, (a, b), &pool, allow_break, &mut route_checks)
            {
                return Some(site);
            }
            if route_checks >= 6 {
                return None;
            }
            continue;
        }
        for distance in [6, 7, 9, 10, 11] {
            let compact = distance < 9;
            if compact && throwaway_count(s) < 39 {
                continue;
            }
            for height in [0, -1, 1, 2, -2] {
                if compact && height != 0 {
                    continue;
                }
                for shift in [-1, -2, 0, -3, 1, -4] {
                    if compact && ![-1, -2].contains(&shift) {
                        continue;
                    }
                    let base =
                        bank.offset(distance * a + shift * b, height, distance * b - shift * a);
                    let site = Site {
                        base,
                        rear: (a, b),
                        bank,
                        pool: pool.clone(),
                        compact,
                        light: None,
                    };
                    if site.clear_site(w) {
                        route_checks += 1;
                        if site.accessible(s, w) {
                            return Some(site);
                        }
                        if route_checks >= 6 {
                            return None;
                        }
                        // Try another rim instead of searching the same obstructed approach.
                        continue 'banks;
                    }
                }
            }
        }
        if let Some(site) =
            scaffold::select(s, w, bank, (a, b), &pool, allow_break, &mut route_checks)
        {
            return Some(site);
        }
        if route_checks >= 6 {
            return None;
        }
    }
    None
}

#[cfg(test)]
pub(crate) fn hint(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    hint_with_break(s, w, false)
}
pub(crate) fn hint_with_break(s: &Snapshot, w: &dyn BlockView, allow_break: bool) -> Option<Json> {
    let reason = if allow_break {
        match edge::preview(s, w) {
            Ok(plan) => return Some(plan),
            Err(reason) => reason,
        }
    } else {
        "breakDisabled"
    };
    if reason == "shoreFire" && let Some(watch) = edge::fire::Watch::new(s, w) {
        return Some(watch.hint());
    }
    let Some(site) = choose_for(s, w, allow_break) else {
        return if allow_break { grade::Grade::find(s, w).map(|g| g.hint()) } else { None };
    };
    Some(
        Json::obj()
            .with("kind", "speedcast")
            .with("edgeFallback", reason)
            .with("edgeEyeHeight", s.eye_height)
            .with("edgeUsingItem", s.using_item)
            .with("observedAt", site.bank.arr())
            .with("base", site.base.arr())
            .with("compact", site.compact)
            .with("lightMould", site.light.is_some())
            .with(
                "blocksNeeded",
                site.mould().len() - site.light.as_ref().map_or(0, |l| l.reuse.len()),
            )
            .with("sources", site.pool.len()),
    )
}

#[derive(Default)]
pub(crate) struct Speedcast {
    survey: search::Memory,
    run: Option<Run>,
    suspended: Option<u64>,
    interruptions: u32,
    edge: Option<edge::Run>,
    last_edge: Json,
    shore_watch: Option<edge::fire::Watch>,
    watched_shore: bool,
    grade: Option<grade::Grade>,
    graded: bool,
    // Keep an ambiguous click latched even if the run is abandoned.
    charge: Option<(u64, u32)>,
}
struct Run {
    site: Site,
    started: u64,
    progress: u64,
    builds: u8,
    index: usize,
    water: Option<BlockPos>,
    until: u64,
    pending: Option<(BlockPos, u64, u32)>,
}
impl Speedcast {
    pub(crate) fn active(&self) -> bool {
        self.run.is_some() || self.edge.is_some() || self.shore_watch.is_some() || self.grade.is_some()
    }
    pub(crate) fn grading(&self, p: BlockPos, id: &str) -> bool {
        self.grade.as_ref().is_some_and(|g| g.authorizes(p, id))
    }
    pub(crate) fn compact_active(&self) -> bool {
        self.edge.is_some()
    }
    pub(crate) fn can_light(&self, s: &Snapshot) -> bool {
        igniter(s).is_some_and(|id| id == "flint_and_steel" || self.charge.is_none())
    }

    // campaign_plan is idle while Goto or combat owns the controls. Latch
    // a threat on the observation tick so a bank trip cannot carry lava
    // toward it or quietly miss the interruption if combat clears it.
    pub(crate) fn interrupt_walk(&mut self, s: &Snapshot) -> bool {
        let Some(r) = self.run.as_ref() else { return false };
        if !fit_to_cast(s) || safe(s) || self.charge.is_some() || !r.can_hold(s) {
            return false;
        }
        if self.suspended.is_none() {
            self.suspended = Some(s.tick);
            self.interruptions += 1;
        }
        true
    }

    pub(crate) fn mould_report(&self) -> Json {
        self.run.as_ref().map_or(Json::Null, |r| Json::obj()
            .with("confirmed", r.index)
            .with("suspended", self.suspended.is_some())
            .with("interruptions", self.interruptions)
            .with("waterRecovered", r.water.is_none() && r.index > 0)
            .with("pending", r.pending.is_some()))
    }

    pub(crate) fn edge_report(&self) -> Json {
        if let Some(g) = &self.grade { return g.report("gradingRear"); }
        if let Some(watch) = &self.shore_watch {
            return watch.report("waitingForShoreFire");
        }
        self.edge.as_ref().map_or_else(|| self.last_edge.clone(), |run| run.report("active"))
    }
    pub(crate) fn abort(&mut self) {
        if let Some(g) = self.grade.take() { self.last_edge = g.report("gradeRejected"); }
        self.run = None;
        self.suspended = None;
        if let Some(watch) = self.shore_watch.take() {
            self.last_edge = watch.report("actionRejected");
        }
        if let Some(run) = self.edge.take() {
            self.last_edge = run.report("actionRejected");
        }
    }

    pub(crate) fn start(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if self.active() || !self.can_light(s) { return None; }
        if plan.get("gradeRear").is_some() {
            if self.graded || plan.s("kind") != Some("speedcast") || plan.b("freshWorld") != Some(true)
                || plan.b("allowPlace") != Some(true) || plan.b("allowBreak") != Some(true)
                || edge::hint(s,w).is_some() || choose_for(s,w,true).is_some()
            { return None; }
            let g = grade::Grade::find(s,w)?;
            let expected = g.hint();
            if ["gradeRear", "base", "observedAt"].iter().any(|k| plan.get(k) != expected.get(k)) {
                return None;
            }
            self.grade = Some(g);
            self.graded = true;
            return self.resume(s,w);
        }
        if plan.get("waitForShoreFire").is_some() {
            if self.watched_shore || plan.s("kind") != Some("speedcast")
                || plan.b("allowPlace") != Some(true) || plan.b("allowBreak") != Some(true)
            {
                return None;
            }
            let watch = edge::fire::Watch::new(s, w)?;
            let expected = watch.hint();
            if ["waitForShoreFire", "base", "observedAt"].iter()
                .any(|key| plan.get(key) != expected.get(key))
            {
                return None;
            }
            self.shore_watch = Some(watch);
            self.watched_shore = true;
            return Some(pause());
        }
        if plan.b("compactEdge") == Some(true) {
            if plan.s("kind") != Some("speedcast") || plan.b("allowBreak") != Some(true)
                || plan.b("allowPlace") != Some(true) || !safe(s)
            {
                return None;
            }
            self.last_edge = Json::obj().with("tick",s.tick).with("status","startRejected");
            self.edge = Some(edge::Run::start(s, w, plan)?);
            return self.resume(s, w);
        }
        let site = choose_for(s, w, plan.b("allowBreak") == Some(true))?;
        if plan.s("kind") != Some("speedcast")
            || plan.b("allowPlace") == Some(false)
            || plan.b("lightMould") != Some(site.light.is_some())
            || plan.get("base") != Some(&Json::from(site.base.arr()))
            || plan.get("observedAt") != Some(&Json::from(site.bank.arr()))
        {
            return None;
        }
        self.charge = None;
        self.suspended = None;
        self.interruptions = 0;
        self.run = Some(Run {
            site,
            started: s.tick,
            progress: s.tick,
            builds: 0,
            index: 0,
            water: None,
            until: 0,
            pending: None,
        });
        self.resume(s, w)
    }
    pub(crate) fn resume(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if let Some(mut g) = self.grade.take() {
            match g.poll(s,w) {
                Some(grade::Action::Input(step)) => {
                    self.grade = Some(g);
                    return Some(step);
                }
                Some(grade::Action::Ready(run)) => {
                    self.edge = Some(*run);
                    return Some(pause());
                }
                None => {
                    self.last_edge = g.report("gradeStopped");
                    return None;
                }
            }
        }
        if let Some(watch) = self.shore_watch.take() {
            match watch.poll(s, w) {
                Ok(None) => {
                    self.shore_watch = Some(watch);
                    return Some(pause());
                }
                Ok(Some(run)) => self.edge = Some(run),
                Err(status) => {
                    self.last_edge = watch.report(status).with("ended", s.tick);
                    return None;
                }
            }
        }
        if let Some(mut run) = self.edge.take() {
            // Run::next applies safe(s) itself. Preserve the exact terminal
            // stage for observers even after campaign replanning starts.
            let Some(step) = run.next(s, w) else {
                self.last_edge = run.report("stopped");
                return None;
            };
            self.edge = Some(run);
            return Some(step);
        }
        let mut r = self.run.take()?;
        let interrupted = self.suspended.take();
        if !fit_to_cast(s)
            || s.tick < r.started
            || s.tick - r.started > 5600
            || s.tick.saturating_sub(r.progress) > 1300
        {
            return None;
        }
        // Only a closed transaction may survive a fight. Never keep a
        // water source flowing unattended or replay an ambiguous click.
        let danger = !safe(s);
        if danger || interrupted.is_some() {
            let since = interrupted.unwrap_or(s.tick);
            if s.tick.checked_sub(since)? > 20 * 15 || self.charge.is_some() || !r.can_hold(s) {
                return None;
            }
            if danger || !s.on_ground || s.hurt_time > 0 || s.using_item || s.screen_open || s.menu.is_some() {
                if interrupted.is_none() { self.interruptions += 1; }
                self.suspended = Some(since);
                self.run = Some(r);
                return Some(pause());
            }
            if !self.can_light(s) || !solid(w, s.feet().down())
                || CAST[..r.index].iter().any(|&(x,y,_)| !obs(w,r.site.p(x,y,0)))
                || (s.count("lava_bucket") as usize
                    + r.site.pool.iter().filter(|&&p| source(w,p,false)).count() < CAST.len() - r.index)
            {
                return None;
            }
            // Run::next rechecks the mould, supports, target and bucket
            // before it can request any action from the new position.
        }
        if let Some((tick, before)) = self.charge {
            let age = s.tick.checked_sub(tick)?;
            let lit = (1..=2).all(|x| (1..=3).all(|y|
                w.block(r.site.p(x,y,0)).is_some_and(|b| b.id == "nether_portal")));
            if lit && charges(s) == before - 1 {
                self.charge = None;
                return None;
            }
            if age >= 30 { return None; }
            self.run = Some(r);
            return Some(pause());
        }
        let step = r.next(s, w)?;
        if step.0 == "world.use_block" && held(s, "fire_charge") {
            if r.index != CAST.len() || igniter(s) != Some("fire_charge") { return None; }
            self.charge = Some((s.tick, charges(s)));
        }
        self.run = Some(r);
        Some(step)
    }
}
fn ray(s: &Snapshot, w: &dyn BlockView, p: BlockPos, dir: Vec3) -> bool {
    let reach = if s.block_reach > 0. {
        s.block_reach.min(4.5)
    } else {
        4.5
    };
    for i in 0..=(reach * 32.) as i32 {
        let point = s.eye().add(dir.scale(i as f64 / 32.));
        let cell = point.block();
        if cell == p {
            if point.y < p.y as f64 + 0.83 {
                return true;
            }
            continue;
        }
        if !w.block(cell).is_some_and(|b| {
            b.is_air()
                || matches!(
                    b.fluid,
                    Fluid::Water { source: false, .. } | Fluid::Lava { source: false }
                )
        }) {
            return false;
        }
    }
    false
}
fn point(p: BlockPos) -> Vec3 {
    p.bottom_center().add(Vec3::new(0., 0.55, 0.))
}
fn can_collect(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    ray(s, w, p, point(p).sub(s.eye()).normalize())
}
// Selecting the empty bucket and aiming do not click or change the world.
fn prepare_collection(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
    if !held(s, "bucket") {
        return Some(ready("bucket"));
    }
    if !ray(s, w, p, view_vector(s.yaw, s.pitch)) {
        let q = point(p);
        return Some((
            "player.look".into(),
            Json::obj().with("x", q.x).with("y", q.y).with("z", q.z),
        ));
    }
    None
}
impl Run {
    fn can_hold(&self, s: &Snapshot) -> bool {
        s.food > 10 && !s.in_water && s.vehicle.is_none()
            && s.feet().dist_sqr(self.site.base) <= 16 * 16
            && self.pending.is_none() && self.water.is_none()
            && (1..CAST.len()).contains(&self.index)
            && s.count("water_bucket") > 0 && s.count("bucket") + s.count("lava_bucket") > 0
    }

    fn collect(&mut self, s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
        if s.count("bucket") == 0 {
            return None;
        }
        if let Some(step) = prepare_collection(s, w, p) {
            return Some(step);
        }
        if matches!(s.crosshair, Some(Crosshair::Entity { .. })) {
            return None;
        }
        self.until = s.tick + 7;
        Some(("player.use_item".into(), Json::obj().with("item", "bucket")))
    }
    fn pour(&mut self, s: &Snapshot, w: &dyn BlockView, p: BlockPos, item: &str) -> Option<Step> {
        if s.count(item) == 0 || occupied(s, p) {
            return None;
        }
        if !held(s, item) {
            return Some(ready(item));
        }
        let (a, b) = self.site.rear;
        let up = self.site.light.is_some() && p.y < self.site.base.y + 4;
        let support = if up { p.down() } else { p.offset(a, 0, b) };
        if !solid(w, support) {
            return None;
        }
        let args = xyz(support).with("face", if up { "up" } else { self.site.face() });
        let (reply, c) = crate::utility::command("world.use_block", &args, s, w)?;
        if reply.get("error").is_some() {
            return None;
        }
        if !c.use_click {
            return Some((
                "player.look".into(),
                Json::obj().with("yaw", c.yaw?).with("pitch", c.pitch?),
            ));
        }
        self.until = s.tick + 7;
        if item == "water_bucket" {
            self.water = Some(p)
        } else if item == "lava_bucket" {
            self.pending = Some((p, s.tick, s.count("lava_bucket")))
        }
        Some(("world.use_block".into(), args))
    }
    fn build(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let mut blocks = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|i| is_throwaway(&i.id))
            .flat_map(|i| std::iter::repeat_n(i.id.as_str(), i.count.min(39) as usize));
        let mut cells = vec![];
        for p in self.site.mould() {
            if self
                .site
                .light
                .as_ref()
                .is_some_and(|l| l.reuse.contains_key(&p))
            {
                if !solid(w, p) {
                    return None;
                }
                continue;
            }
            if solid(w, p) && w.block(p).is_some_and(|b| is_throwaway(&b.id)) {
                continue;
            }
            let mut row = xyz(p).with("block", blocks.next()?);
            if !air(w, p) {
                let id = self.site.light.as_ref()?.trim.get(&p)?;
                if w.block(p)?.id != *id {
                    return None;
                }
                row.set("replace", id.as_str());
            }
            cells.push(row);
        }
        if cells.is_empty() || self.builds >= 3 {
            return None;
        }
        self.builds += 1;
        self.progress = s.tick;
        Some((
            "baritone.build".into(),
            Json::obj().with("cells", cells).with("timeoutSeconds", 90),
        ))
    }
    fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.screen_open || s.menu.is_some() || !s.on_ground || s.vel.horizontal_length() > 0.07 {
            return Some(pause());
        }
        if s.tick < self.until {
            // The open mould needs the water back before every bank trip.
            // After both receipts arrive, overlap the next aim with the
            // remaining click cooldown. Leave the pending cast intact for
            // normal revalidation before any click, movement or advancement.
            if !self.site.compact
                && let Some((target, _, 1)) = self.pending
                && s.count("lava_bucket") == 0
                && s.count("bucket") > 0
                && obs(w, target)
                && let Some(src) = self.water
                && source(w, src, true)
                && can_collect(s, w, src)
            {
                return Some(prepare_collection(s, w, src).unwrap_or_else(pause));
            }
            return Some(pause());
        }
        if self.site.light.as_ref().is_some_and(|l| {
            l.reuse
                .iter()
                .any(|(p, id)| w.block(*p).is_none_or(|b| b.id != *id))
        }) {
            return None;
        }
        if self.site.mould().iter().any(|&p| !solid(w, p)) {
            return if self.index == 0 && self.water.is_none() {
                self.build(s, w)
            } else {
                None
            };
        }
        if let Some((p, t, before)) = self.pending {
            if obs(w, p) && s.count("lava_bucket") + 1 == before {
                self.pending = None;
                self.index += 1;
                self.progress = s.tick;
            } else if s.tick - t < 24 {
                return Some(pause());
            } else if s.count("lava_bucket") == before && !obs(w, p) {
                self.pending = None
            } else {
                return None;
            }
        }
        let target = CAST.get(self.index).copied();
        let desired = target.map(|(_, _, x)| self.site.p(x, 4, 0));
        let stand = self.site.p(if self.index < 4 { 1 } else { 2 }, 2, -2);
        if let Some(src) = self.water {
            if !source(w, src, true) {
                if s.count("water_bucket") == 0 {
                    return None;
                }
                self.water = None;
                self.until = s.tick + 12;
                return Some(pause());
            }
            if Some(src) != desired
                || (s.count("lava_bucket") == 0 && (!self.site.compact || !self.site.dry_access(w)))
            {
                if !can_collect(s, w, src) {
                    return (s.feet() != stand).then(|| walk(stand));
                }
                return self.collect(s, w, src);
            }
        }
        let Some((x, y, wx)) = target else {
            if CAST.iter().any(|&(x, y, _)| !obs(w, self.site.p(x, y, 0))) {
                return None;
            }
            let p = self.site.p(2, 1, 0);
            if w.block(p).is_some_and(|b| b.id == "nether_portal") {
                return None;
            }
            if !(1..=2).all(|x| (1..=3).all(|y| air(w, self.site.p(x, y, 0)))) {
                return Some(pause());
            }
            if s.feet() != stand {
                return Some(walk(stand));
            }
            return self.pour(s, w, p, igniter(s)?);
        };
        let p = self.site.p(x, y, 0);
        if !w
            .block(p)
            .is_some_and(|b| b.is_air() || matches!(b.fluid, Fluid::Water { source: false, .. }))
        {
            return None;
        }
        // A contained stream can service multiple adjacent placements. With
        // no dam, recover the source and drain before walking through runoff.
        let lava = s.count("lava_bucket") as usize;
        let extra = lava > 0
            && lava < (CAST.len() - self.index).min(4)
            && s.count("bucket") > 0
            && (s.count("water_bucket") > 0 || self.water.is_some() && s.count("bucket") > 1)
            && s.feet().dist_sqr(self.site.bank) <= 4
            && s.inventory.iter().take(36).any(Option::is_none);
        if lava == 0 || extra {
            if self.site.compact && !self.site.dry_access(w)
                || !self.site.compact
                    && (0..4).any(|x| w.block(self.site.p(x, 1, -1)).is_some_and(|b| b.is_water()))
            {
                return Some(pause());
            }
            let pick = self
                .site
                .pool
                .iter()
                .copied()
                .filter(|&q| source(w, q, false) && can_collect(s, w, q))
                .min_by_key(|&q| q.dist_sqr(s.feet()));
            if let Some(q) = pick {
                return self.collect(s, w, q);
            }
            if extra {
                return Some(walk(stand));
            }
            let bank = self.site.bank;
            // A single bucket need not visit the exact lip. The adjacent
            // dry tread is reversible via the already verified bank. Never
            // shorten a multi-bucket run at the cost of another round trip.
            let (a, b) = self.site.rear;
            let near = bank.offset(a, 0, b);
            let reserve = u32::from(self.water.is_some());
            if s.count("bucket") == 1 + reserve
                && s.feet().dist_sqr(bank) > 1
                && s.feet().dist_sqr(near) < s.feet().dist_sqr(bank)
                && [near, bank].into_iter().all(|q| {
                    solid(w, q.down()) && air(w, q) && air(w, q.up()) && !occupied(s, q)
                })
            {
                let mut preview = s.clone();
                preview.pos = near.bottom_center();
                if self.site.pool.iter().any(|&q| {
                    source(w, q, false) && can_collect(&preview, w, q)
                }) {
                    // Arrival runs the live ray test again. Off-centre
                    // misses fall through to the original rim selection.
                    return Some(walk(near));
                }
            }
            for side in [0, -1, 1, -2, 2] {
                let (a, b) = self.site.rear;
                let at = bank.offset(b * side, 0, -a * side);
                if at == s.feet() || !solid(w, at.down()) || !air(w, at) || !air(w, at.up()) {
                    continue;
                }
                let mut preview = s.clone();
                preview.pos = at.bottom_center();
                if self
                    .site
                    .pool
                    .iter()
                    .any(|&q| source(w, q, false) && can_collect(&preview, w, q))
                {
                    return Some(walk(at));
                }
            }
            return None;
        }
        if s.feet() != stand {
            return Some(walk(stand));
        }
        if self.water.is_none() {
            let src = desired?;
            if !air(w, src) {
                return Some(pause());
            }
            return self.pour(s, w, src, "water_bucket");
        }
        let coolant = if x == wx {
            p.up()
        } else {
            self.site.p(wx, y, 0)
        };
        if !w.block(coolant).is_some_and(|b| b.id == "water") {
            return Some(pause());
        }
        self.pour(s, w, p, "lava_bucket")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        builder::Builder,
        sim::{GridWorld, Sim},
    };
    fn fixture((dx, dz): (i32, i32)) -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        for d in 2..=5 {
            for side in -2..=2 {
                sim.world.set(
                    BlockPos::new(dx * d - side * dz, 63, dz * d + side * dx),
                    "lava",
                );
            }
        }
        for (i, (it, n)) in [
            ("cobblestone", 40),
            ("bucket", 1),
            ("water_bucket", 1),
            ("flint_and_steel", 1),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(i, it, n)
        }
        sim
    }
    fn interrupted_mould() -> (Sim, Speedcast, Site) {
        let mut sim = fixture((1, 0));
        sim.give(0, "cobblestone", 20);
        let mut policy = Speedcast::default();
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        policy.start(&s, &sim.world, &plan).unwrap();
        let run = policy.run.as_mut().unwrap();
        let site = run.site.clone();
        for p in site.mould() {
            sim.world.set(p, "cobblestone");
        }
        for &(x, y, _) in &CAST[..7] {
            sim.world.set(site.p(x, y, 0), "obsidian");
        }
        for q in site.pool.iter().skip(2) {
            sim.world.set(*q, "lava[level=2]");
        }
        run.index = 7;
        sim.give(1, "lava_bucket", 1);
        sim.pos = site.p(2, 2, -2).bottom_center();
        let mut threat = sim.snapshot();
        threat.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:spider".into(),
            alive: true,
            hostile: true,
            pos: threat.pos.add(Vec3::new(5.6, 0., 0.)),
            ..Default::default()
        });
        for t in [10, 15, 20] {
            threat.tick = t;
            assert_eq!(policy.resume(&threat, &sim.world).unwrap().0, "game.get_state");
        }
        assert_eq!(policy.mould_report().i("interruptions"), Some(1));
        assert_eq!(policy.mould_report().b("suspended"), Some(true));
        sim.tick = 120;
        (sim, policy, site)
    }

    #[test]
    fn interruption_is_recorded_mid_walk_before_combat_owns_the_next_tick() {
        let (mut sim, mut policy, site) = interrupted_mould();
        sim.pos = site.bank.bottom_center();
        let mut s = sim.snapshot();
        assert_eq!(policy.resume(&s, &sim.world).unwrap().0, "baritone.goto");
        assert!(!policy.interrupt_walk(&s));
        s.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:zombie".into(),
            alive: true,
            hostile: true,
            pos: s.pos.add(Vec3::new(0., 0., 5.)),
            ..Default::default()
        });
        for t in 121..132 {
            s.tick = t;
            assert!(policy.interrupt_walk(&s));
            assert_eq!(policy.suspended, Some(121));
            assert_eq!(policy.mould_report().i("interruptions"), Some(2));
        }
        assert_eq!(policy.resume(&s, &sim.world).unwrap(), pause());
        s.entities.clear();
        s.tick += 1;
        assert_eq!(policy.resume(&s, &sim.world).unwrap(), walk(site.p(2, 2, -2)));
        assert!(policy.suspended.is_none());
        assert_eq!(policy.mould_report().i("confirmed"), Some(7));
        s.entities.push(crate::snapshot::EntityInfo {
            kind: "minecraft:zombie".into(), alive: true, hostile: true,
            pos: s.pos.add(Vec3::new(0., 0., 5.)), ..Default::default()
        });
        policy.run.as_mut().unwrap().pending = Some((site.base, s.tick, 1));
        assert!(!policy.interrupt_walk(&s));
        assert!(policy.suspended.is_none());
    }

    #[test]
    fn seven_casts_and_carried_lava_survive_a_brief_spider_fight() {
        let (mut sim, mut policy, site) = interrupted_mould();
        sim.pos = site.bank.bottom_center();
        let (tool, args) = policy.resume(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(tool, "baritone.goto");
        let stand = site.p(2, 2, -2);
        assert_eq!(args, walk(stand).1);
        assert_eq!(policy.mould_report().i("confirmed"), Some(7));
        assert_eq!(policy.mould_report().b("suspended"), Some(false));
        sim.pos = stand.bottom_center();
        let (tool, args) = policy.resume(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(tool, "inventory.ensure_hotbar");
        assert_eq!(args.s("item"), Some("water_bucket"));
    }

    #[test]
    fn suspended_mould_aborts_when_receipts_supply_or_safety_change() {
        for case in 0..6 {
            let (mut sim, mut policy, site) = interrupted_mould();
            let mut s = sim.snapshot();
            match case {
                0 => sim.world.set(site.p(1, 0, 0), "air"),
                1 => sim.world.set(site.pool[0], "lava[level=2]"),
                2 => sim.world.set(site.mould()[0], "air"),
                3 => s.tick = 311,
                4 => s.inventory[1] = None,
                _ => s.on_fire = true,
            }
            assert!(policy.resume(&s, &sim.world).is_none(), "{case}");
            assert!(!policy.active());
        }
    }

    #[test]
    fn charge_reserve_only_counts_selectable_stock_and_prefers_usable_steel() {
        let mut sim = fixture((1,0));
        sim.give(4,"fire_charge",1);
        sim.give(40,"fire_charge",1);
        assert_eq!(igniter(&sim.snapshot()),Some("flint_and_steel"));
        let mut s = sim.snapshot();
        let tool = s.inventory[3].as_mut().unwrap();
        tool.max_damage = 64;
        tool.damage = 64;
        assert!(igniter(&s).is_none());
        assert!(hint(&s,&sim.world).is_none());
        s.inventory.swap(40,35);
        assert_eq!(igniter(&s),Some("fire_charge"));
        assert!(hint(&s,&sim.world).is_some());
    }

    #[test]
    fn no_second_charge_after_ambiguous_or_interrupted_click() {
        for case in ["stale", "inventory_only", "world_only", "abort"] {
            let mut sim = fixture((1,0));
            sim.give(3,"fire_charge",3);
            let s = sim.snapshot();
            let plan = hint(&s,&sim.world).unwrap();
            let mut policy = Speedcast::default();
            policy.start(&s,&sim.world,&plan).unwrap();
            policy.charge = Some((s.tick,3));
            match case {
                "inventory_only" => sim.give(3,"fire_charge",2),
                "world_only" => {
                    let site = &policy.run.as_ref().unwrap().site;
                    for x in 1..=2 {
                        for y in 1..=3 { sim.world.set(site.p(x,y,0),"nether_portal"); }
                    }
                }
                "abort" => policy.abort(),
                _ => {}
            }
            if case != "abort" {
                sim.tick += 29;
                assert_eq!(policy.resume(&sim.snapshot(),&sim.world).unwrap().0,"game.get_state");
                sim.tick += 1;
                assert!(policy.resume(&sim.snapshot(),&sim.world).is_none());
            }
            assert!(!policy.active());
            assert!(!policy.can_light(&sim.snapshot()));
            assert!(policy.start(&sim.snapshot(),&sim.world,&plan).is_none());
            sim.give(4,"flint_and_steel",1);
            assert!(policy.can_light(&sim.snapshot()));
        }
    }

    #[test]
    fn rejects_incomplete_kit_small_pools_and_stale_bank() {
        let mut sim = fixture((0, 1));
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        let mut run = Speedcast::default();
        assert!(
            run.start(&s, &sim.world, &plan.clone().with("allowPlace", false))
                .is_none()
        );
        for i in 0..4 {
            let mut state = s.clone();
            state.inventory[i] = None;
            assert!(hint(&state, &sim.world).is_none());
        }
        for x in -2..=2 {
            for z in 2..=4 {
                sim.world.set(BlockPos::new(x, 63, z), "lava[level=1]")
            }
        }
        assert!(hint(&s, &sim.world).is_none());
        assert!(run.start(&s, &sim.world, &plan).is_none());
        assert!(!run.active())
    }

    #[test]
    fn builder_can_construct_the_mould_from_flat_ground() {
        for (dir, n) in DIR.into_iter().flat_map(|d| [(d, 39), (d, 20)]) {
            let mut sim = fixture(dir);
            sim.give(0, "cobblestone", n);
            let s = sim.snapshot();
            let mut r = Speedcast::default();
            let (t, a) = r
                .start(&s, &sim.world, &hint(&s, &sim.world).unwrap())
                .unwrap();
            let mut b = Builder::start(&t, &a, &s, &sim.world).unwrap();
            let mut updates = vec![];
            for _ in 0..1500 {
                let mut state = sim.snapshot();
                state.block_updates = std::mem::take(&mut updates);
                let c = b.tick(&state, &sim.world);
                if b.finished() {
                    break;
                }
                let before = sim.placed;
                sim.apply(&c);
                if before != sim.placed {
                    for p in r.run.as_ref().unwrap().site.mould() {
                        if solid(&sim.world, p) {
                            updates.push((p, sim.world.state(p)))
                        }
                    }
                }
            }
            let status = b.status();
            assert_eq!(
                status.b("completed"),
                Some(true),
                "placed {} at {:?}, target {:?}, reason {:?}",
                sim.placed,
                sim.pos,
                status.get("target"),
                status.s("reason")
            );
            assert_eq!(sim.placed, n as u64);
        }
    }

    #[test]
    fn every_frame_cell_can_be_faced_from_the_dry_work_platform() {
        for (dir, n) in DIR.into_iter().flat_map(|d| [(d, 39), (d, 20)]) {
            let mut sim = fixture(dir);
            sim.give(0, "cobblestone", n);
            let site = choose(&sim.snapshot(), &sim.world).unwrap();
            for p in site.mould() {
                sim.world.set(p, "cobblestone")
            }
            sim.give(1, "lava_bucket", 1);
            sim.selected = 1;
            let mut run = Run {
                site: site.clone(),
                started: 0,
                progress: 0,
                builds: 1,
                index: 0,
                water: None,
                until: 0,
                pending: None,
            };
            for (i, (x, y, wx)) in CAST.into_iter().enumerate() {
                sim.pos = site.p(if i < 4 { 1 } else { 2 }, 2, -2).bottom_center();
                let src = site.p(wx, 4, 0);
                sim.world.set(src, "water");
                assert!(
                    can_collect(&sim.snapshot(), &sim.world, src),
                    "pickup {dir:?} {i}"
                );
                for h in 0..4 {
                    let q = site.p(wx, h, 0);
                    if air(&sim.world, q) {
                        sim.world.set(q, "water[level=8]")
                    }
                }
                run.water = Some(src);
                run.index = i;
                run.pending = None;
                run.until = 0;
                let p = site.p(x, y, 0);
                let (tool, args) = run
                    .next(&sim.snapshot(), &sim.world)
                    .unwrap_or_else(|| panic!("no aim for {dir:?} {i}"));
                assert_eq!(tool, "player.look", "{dir:?} {i}");
                sim.yaw = args.f("yaw").unwrap() as f32;
                sim.pitch = args.f("pitch").unwrap() as f32;
                let click = run.next(&sim.snapshot(), &sim.world).unwrap();
                assert_eq!(click.0, "world.use_block", "{dir:?} {i}");
                assert_eq!(run.pending.unwrap().0, p);
                sim.world.set(p, "obsidian");
                for h in 0..=4 {
                    let q = site.p(wx, h, 0);
                    if !obs(&sim.world, q) {
                        sim.world.set(q, "air")
                    }
                }
            }
        }
    }
    #[test]
    fn open_mould_prepares_pickup_only_after_both_receipts_and_waits_to_click() {
        let mut sim = fixture((1, 0));
        sim.give(0, "cobblestone", 20);
        let s = sim.snapshot();
        let mut policy = Speedcast::default();
        policy
            .start(&s, &sim.world, &hint(&s, &sim.world).unwrap())
            .unwrap();
        let run = policy.run.as_mut().unwrap();
        assert!(run.site.light.is_some() && !run.site.compact);
        for p in run.site.mould() {
            sim.world.set(p, "cobblestone");
        }
        let src = run.site.p(1, 4, 0);
        let target = run.site.p(1, 0, 0);
        sim.world.set(src, "water");
        sim.pos = run.site.p(1, 2, -2).bottom_center();
        run.water = Some(src);
        run.pending = Some((target, 0, 1));
        run.until = 7;
        sim.tick = 2;
        sim.give(2, "bucket", 1);
        sim.selected = 0;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.world.set(target, "obsidian");
        sim.give(1, "lava_bucket", 1);
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.give(1, "bucket", 1);
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "inventory.ensure_hotbar"
        );
        sim.selected = 1;
        sim.tick = 3;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "player.look"
        );
        (sim.yaw, sim.pitch) = crate::geom::look_angles(sim.snapshot().eye(), point(src));
        sim.tick = 6;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        assert_eq!(run.index, 0);
        assert_eq!(run.pending, Some((target, 0, 1)));
        sim.tick = 7;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "player.use_item"
        );
        assert_eq!(run.index, 1);
        assert!(run.pending.is_none());
    }

    #[test]
    fn losing_lava_without_confirmed_obsidian_aborts_instead_of_advancing() {
        let mut sim = fixture((0, 1));
        let mut r = Speedcast::default();
        let s = sim.snapshot();
        r.start(&s, &sim.world, &hint(&s, &sim.world).unwrap())
            .unwrap();
        let run = r.run.as_mut().unwrap();
        for p in run.site.mould() {
            sim.world.set(p, "cobblestone")
        }
        run.pending = Some((run.site.p(1, 0, 0), 0, 1));
        sim.tick = 12;
        assert_eq!(
            r.resume(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.tick = 30;
        assert!(r.resume(&sim.snapshot(), &sim.world).is_none());
        assert!(!r.active())
    }
    #[test]
    fn reachable_from_wall_top_and_back_to_pool_without_breaking_or_jumping_gaps() {
        use crate::path::{Goal, PathContext, plan};
        for dir in DIR {
            let mut sim = fixture(dir);
            let site = choose(&sim.snapshot(), &sim.world).unwrap();
            for p in site.mould() {
                sim.world.set(p, "cobblestone")
            }
            let stand = site.p(1, 2, -2);
            let mut ctx = PathContext::new(&sim.world, &|_| None);
            ctx.allow_parkour = false;
            ctx.allow_place = false;
            ctx.allow_break = false;
            ctx.allow_water = false;
            ctx.max_fall = walk(stand).1.i("maxFall").unwrap() as i32;
            assert_eq!(ctx.max_fall, 2);
            for x in 1..=3 {
                let path = plan(&ctx, site.p(x, 5, 1), &Goal::Block(stand), 1200);
                assert!(path.complete, "{dir:?} from {x} {}", path.reason);
            }
            assert!(plan(&ctx, stand, &Goal::Block(site.bank), 1200).complete);
            assert!(plan(&ctx, site.bank, &Goal::Block(stand), 1200).complete);
        }
    }

    #[test]
    fn one_bucket_stops_inland_and_rechecks_the_live_source() {
        for dir in DIR {
            let mut sim = fixture(dir);
            sim.give(0, "cobblestone", 20);
            let s = sim.snapshot();
            let mut policy = Speedcast::default();
            policy.start(&s, &sim.world, &hint(&s, &sim.world).unwrap()).unwrap();
            let site = policy.run.as_ref().unwrap().site.clone();
            for p in site.mould() {
                sim.world.set(p, "cobblestone");
            }
            sim.pos = site.p(1, 2, -2).bottom_center();
            let (a, b) = site.rear;
            let near = site.bank.offset(a, 0, b);
            let step = policy.resume(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(step, walk(near), "{dir:?}");
            sim.pos = near.bottom_center();
            let s = sim.snapshot();
            assert_eq!(policy.resume(&s, &sim.world).unwrap(), ready("bucket"));
            for &q in &site.pool {
                if can_collect(&s, &sim.world, q) {
                    sim.world.set(q, "stone");
                }
            }
            // The new obstruction can block the second row too. Either
            // approach a different safe rim cell or stop, never blind use.
            if let Some((tool, args)) = policy.resume(&s, &sim.world) {
                assert_eq!(tool, "baritone.goto");
                assert_ne!(args, walk(near).1);
            }
        }
    }

    #[test]
    fn ten_distinct_sources_reachable_without_stepping_into_lava() {
        for dir in DIR {
            let mut sim = fixture(dir);
            let site = choose(&sim.snapshot(), &sim.world).unwrap();
            sim.pos = site.bank.bottom_center();
            for i in 0..10 {
                let s = sim.snapshot();
                let p = site
                    .pool
                    .iter()
                    .copied()
                    .filter(|&p| source(&sim.world, p, false) && can_collect(&s, &sim.world, p))
                    .min_by_key(|p| p.dist_sqr(s.feet()))
                    .unwrap_or_else(|| panic!("{dir:?} empty at {i}"));
                sim.world.set(p, "lava[level=2]");
            }
        }
    }

    // Fluid updates are supplied observations here. The game test exercises
    // the real fluid simulation, while this regression verifies the complete
    // bucket sequence and actual client ray picks for all ten distinct pours.
    fn full_sequence(blocks: u32, buckets: usize) -> (usize, usize) {
        sequence_with_igniter(blocks,buckets,false)
    }

    fn sequence_with_igniter(blocks: u32, buckets: usize, charge: bool) -> (usize, usize) {
        let mut trips = 0;
        let mut sources = 0;
        let mut sim = fixture((1, 0));
        let mut policy = Speedcast::default();
        sim.give(0, "cobblestone", blocks);
        if charge { sim.give(3, "fire_charge", 2); }
        for j in 1..buckets {
            sim.give(3 + j, "bucket", 1);
        }
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        let (tool, _) = policy.start(&s, &sim.world, &plan).unwrap();
        assert_eq!(tool, "baritone.build");
        let site = policy.run.as_ref().unwrap().site.clone();
        for p in site.mould() {
            sim.world.set(p, "cobblestone")
        }
        sim.pos = site.p(1, 5, 1).bottom_center();
        let mut poured = vec![];
        let mut water: Option<BlockPos> = None;
        let mut lit = false;
        for _ in 0..500 {
            sim.tick += 6;
            let s = sim.snapshot();
            let Some((tool, args)) = policy.resume(&s, &sim.world) else {
                break;
            };
            let pos = || {
                BlockPos::new(
                    args.i("x").unwrap() as i32,
                    args.i("y").unwrap() as i32,
                    args.i("z").unwrap() as i32,
                )
            };
            match tool.as_str() {
                "baritone.goto" => {
                    assert!(water.is_none() || site.compact && site.dry_access(&sim.world));
                    // Count every bank approach, including shorter stops
                    // and any retries, so a missed ray costs a real trip.
                    if pos().dist_sqr(site.bank) <= 4 {
                        trips += 1
                    }
                    sim.pos = pos().bottom_center()
                }
                "inventory.ensure_hotbar" => {
                    sim.selected = s
                        .inventory
                        .iter()
                        .position(|it| {
                            it.as_ref()
                                .is_some_and(|it| Some(it.short()) == args.s("item"))
                        })
                        .unwrap() as u8
                }
                "game.get_state" => (),
                "player.look" => {
                    (sim.yaw, sim.pitch) = if let Some(yaw) = args.f("yaw") {
                        (yaw as f32, args.f("pitch").unwrap() as f32)
                    } else {
                        crate::geom::look_angles(
                            s.eye(),
                            Vec3::new(
                                args.f("x").unwrap(),
                                args.f("y").unwrap(),
                                args.f("z").unwrap(),
                            ),
                        )
                    }
                }
                "player.use_item" => {
                    assert!(held(&s, "bucket"));
                    let dir = view_vector(s.yaw, s.pitch);
                    if let Some(p) = water.filter(|&p| ray(&s, &sim.world, p, dir)) {
                        water = None;
                        assert!(ray(&s, &sim.world, p, dir));
                        sim.give(s.selected as usize, "water_bucket", 1);
                        sim.world.blocks.retain(|_, v| !v.starts_with("water"));
                    } else {
                        let p = site
                            .pool
                            .iter()
                            .copied()
                            .find(|&p| source(&sim.world, p, false) && ray(&s, &sim.world, p, dir))
                            .unwrap();
                        sim.give(s.selected as usize, "lava_bucket", 1);
                        sim.world.set(p, "lava[level=2]");
                    }
                }
                "world.use_block" => {
                    let p = if args.s("face") == Some("up") {
                        pos().up()
                    } else {
                        pos().offset(-site.rear.0, 0, -site.rear.1)
                    };
                    match s.held().unwrap().short() {
                        "water_bucket" => {
                            assert!(water.replace(p).is_none());
                            sources += 1;
                            assert!(s.count("lava_bucket") > 0);
                            sim.world.set(p, "water");
                            for h in 1..=4 {
                                let q = p.offset(0, -h, 0);
                                if !air(&sim.world, q) {
                                    break;
                                }
                                sim.world.set(q, "water[level=8]");
                            }
                        }
                        "lava_bucket" => {
                            assert!(water.is_some() && !poured.contains(&p));
                            sim.world.set(p, "obsidian");
                            poured.push(p);
                        }
                        "fire_charge" => {
                            assert!(charge && !lit && water.is_none());
                            assert_eq!(poured.len(),10);
                            assert_eq!(policy.charge,Some((s.tick,2)));
                            sim.give(s.selected as usize,"fire_charge",1);
                            sim.tick += 2;
                            assert_eq!(policy.resume(&sim.snapshot(),&sim.world).unwrap().0,"game.get_state");
                            for x in 1..=2 {
                                for y in 1..=3 { sim.world.set(site.p(x,y,0),"nether_portal"); }
                            }
                            lit = true;
                            continue;
                        }
                        "flint_and_steel" => {
                            assert!(water.is_none());
                            assert_eq!(poured.len(), 10);
                            sim.world.set(p, "nether_portal");
                            lit = true;
                            continue;
                        }
                        item => panic!("unexpected {item}"),
                    }
                    sim.give(s.selected as usize, "bucket", 1);
                }
                other => panic!("unexpected action {other}"),
            }
        }
        assert!(
            lit,
            "failed at {} casts, water {water:?}, position {:?}",
            poured.len(),
            sim.pos
        );
        assert!(!policy.active());
        assert_eq!(sim.snapshot().count("water_bucket"), 1);
        if charge {
            assert_eq!(charges(&sim.snapshot()),1);
            assert!(policy.charge.is_none());
        }
        (trips, sources)
    }

    #[test]
    fn fire_charge_lights_both_moulds_once_after_ten_casts() {
        assert_eq!(sequence_with_igniter(20,1,true),(10,10));
        assert_eq!(sequence_with_igniter(39,1,true),(10,3));
    }

    #[test]
    fn recover_every_source_before_leaving_for_the_next_bucket() {
        assert_eq!(full_sequence(35, 1), (10, 10));
        assert_eq!(full_sequence(20, 1), (10, 10));
        assert_eq!(full_sequence(20, 3).0, 4);
    }

    #[test]
    fn compact_dam_reuses_the_flow_and_batches_spare_buckets() {
        assert_eq!(full_sequence(39, 1), (10, 3));
        assert_eq!(full_sequence(39, 3), (4, 3));
    }

    #[test]
    fn hillside_approach_and_raised_worksite_must_be_reachable_both_ways() {
        let mut sim = fixture((1, 0));
        for x in -14..=0 {
            for z in -8..=8 {
                sim.world.set(BlockPos::new(x, 64, z), "grass_block")
            }
        }
        sim.pos.y = 65.;
        let site = choose(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!((site.bank.y, site.base.y), (64, 65));
        assert!(site.accessible(&sim.snapshot(), &sim.world));
        for z in -40..=40 {
            for y in 65..=69 {
                sim.world.set(BlockPos::new(-3, y, z), "stone")
            }
        }
        assert!(!site.accessible(&sim.snapshot(), &sim.world));
    }

    #[test]
    fn overflow_forces_water_recovery_before_another_trip() {
        let mut sim = fixture((1, 0));
        let s = sim.snapshot();
        let mut active = Speedcast::default();
        active
            .start(&s, &sim.world, &hint(&s, &sim.world).unwrap())
            .unwrap();
        let run = active.run.as_mut().unwrap();
        let site = run.site.clone();
        assert!(site.compact);
        for p in site.mould() {
            sim.world.set(p, "cobblestone")
        }
        let src = site.p(1, 4, 0);
        sim.world.set(src, "water");
        sim.world.set(site.p(1, 0, 0), "obsidian");
        run.water = Some(src);
        run.index = 1;
        sim.pos = site.p(1, 2, -2).bottom_center();
        sim.give(2, "bucket", 1);
        sim.selected = 2;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "baritone.goto"
        );
        sim.world.set(site.p(1, 1, -3), "water[level=4]");
        let aim = run.next(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(aim.0, "player.look");
        assert_eq!(aim.1.f("x"), Some(src.center().x));
        assert_eq!(aim.1.f("z"), Some(src.center().z));
        sim.world.set(src, "air");
        sim.give(2, "water_bucket", 1);
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.tick += 30;
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.world.set(site.p(1, 1, -3), "air");
        assert_eq!(
            run.next(&sim.snapshot(), &sim.world).unwrap().0,
            "baritone.goto"
        );
    }
}
