//! Bounded, non-destructive exploration and farming. Block search is amortized
//! over ticks. Crop actions require a matching crosshair and server evidence.
use crate::Json;
use crate::blocks::{BlockView, classify};
use crate::geom::{BlockPos as Pos, Vec3, look_angles};
use crate::interact::{UP, hold_item, reachable};
use crate::inventory::normalize;
use crate::path::{
    Goal,
    executor::{NavSettings, NavState, Navigator, standing_pos},
};
use crate::snapshot::{Controls, Crosshair, Snapshot};
use std::collections::BinaryHeap;

#[rustfmt::skip]
pub const TOOLS: &[(&str, &str, &[&str], &[&str])] = &[
    ("baritone.explore", "Visit a growing square spiral of distinct XZ waypoints. Defaults to the player, 8 waypoints, 16 blocks apart. Does not mine, build, or claim historical chunk discovery.", &["x:integer","z:integer","waypoints:integer","spacing:integer","timeoutSeconds:integer"], &[]),
    ("baritone.goto_block", "Approach the nearest reachable exact block ID in the local scan. Default horizontal radius 32, vertical radius 16. Does not mine or build.", &["block:string","radius:integer","verticalRadius:integer","timeoutSeconds:integer"], &["block"]),
    ("baritone.farm", "One pass over mature wheat, carrots, potatoes, beetroot and nether wart, with optional crop filter. Replant defaults on and requires seed stock. Harvest and planting require server confirmation. Radius 1-256, default 64. Optional center x,y,z.", &["radius:integer","verticalRadius:integer","x:integer","y:integer","z:integer","crop:string","maxCrops:integer","replant:boolean","timeoutSeconds:integer"], &[]),
];

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Explore,
    Locate,
    Farm,
}

impl Kind {
    fn tool(self) -> &'static str {
        match self {
            Self::Explore => "baritone.explore",
            Self::Locate => "baritone.goto_block",
            Self::Farm => "baritone.farm",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Crop {
    id: &'static str,
    seed: &'static str,
    soil: &'static str,
    age: i32,
}

fn crop(id: &str) -> Option<Crop> {
    let (id, seed, age) = match id.strip_prefix("minecraft:").unwrap_or(id) {
        "wheat" => ("wheat", "wheat_seeds", 7),
        "carrots" => ("carrots", "carrot", 7),
        "potatoes" => ("potatoes", "potato", 7),
        "beetroots" => ("beetroots", "beetroot_seeds", 3),
        "nether_wart" => ("nether_wart", "nether_wart", 3),
        _ => return None,
    };
    Some(Crop { id, seed, age, soil: if id == "nether_wart" { "soul_sand" } else { "farmland" } })
}

fn stage(state: &str) -> Option<i32> {
    state.split_once('[')?.1.strip_suffix(']')?.split(',').find_map(|p| p.trim().strip_prefix("age=")?.trim().parse().ok())
}
fn mature(w: &dyn BlockView, pos: Pos) -> Option<Crop> {
    let b = w.block(pos)?;
    let c = crop(&b.id)?;
    let state = w.state_string(pos)?;
    (classify(&state).id == c.id && stage(&state) == Some(c.age) && w.block(pos.down())?.id == c.soil).then_some(c)
}

fn number(a: &Json, key: &str, default: i32, lo: i32, hi: i32) -> Result<i32, String> {
    if a.get(key).is_none() {
        return Ok(default);
    }
    a.f(key)
        .filter(|x| x.fract() == 0.0 && *x >= lo as f64 && *x <= hi as f64)
        .map(|x| x as i32)
        .ok_or_else(|| format!("{key} must be an integer from {lo} to {hi}"))
}

fn block_id(a: &Json, key: &str) -> Result<String, String> {
    let id = normalize(a.s(key).unwrap_or(""));
    let (namespace, path) = id.split_once(':').ok_or("Block ID required")?;
    if namespace.is_empty()
        || path.is_empty()
        || id.len() > 128
        || !namespace.bytes().chain(path.bytes()).all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'/'))
        || classify(&id).is_air()
    {
        return Err(format!("Invalid {key} ID"));
    }
    Ok(id)
}

// The kth perimeter cell of a square, starting east and spiralling south.
// A single counter covers all cells without storing or sorting the area.
fn spiral(i: i32) -> (i32, i32) {
    if i == 0 {
        return (0, 0);
    }
    let r = (((i as f64).sqrt() as i32) + 1) / 2;
    let k = i - (2 * r - 1).pow(2);
    let t = k % (2 * r);
    match k / (2 * r) {
        0 => (r, 1 - r + t),
        1 => (r - 1 - t, r),
        2 => (-r, r - 1 - t),
        _ => (1 - r + t, -r),
    }
}

const READ_BUDGET: i32 = 2048;
const MAX_CANDIDATES: usize = 128;
const MAX_FAILURES: u32 = 12;
const PRODUCE: [&str; 7] = ["wheat", "wheat_seeds", "carrot", "potato", "beetroot", "beetroot_seeds", "nether_wart"];

pub struct Expedition {
    kind: Kind,
    dimension: String,
    origin: Pos,
    selector: Option<String>,
    radius: i32,
    vertical: i32,
    spacing: i32,
    limit: u32,
    replant: bool,
    deadline: u64,
    phase: &'static str,
    reason: Option<&'static str>,
    done: bool,
    nav: Navigator,
    target: Option<Pos>,
    active_crop: Option<Crop>,
    cursor: i32,
    scanned: u32,
    unknown: u32,
    candidates: BinaryHeap<(i64, Pos)>,
    visited: Vec<Pos>,
    failed: u32,
    skipped: u32,
    missing_seeds: u32,
    harvested: u32,
    planted: u32,
    action_tick: u64,
    attempts: u8,
    locked_since: Option<u64>,
    last_sample: Option<u64>,
    last_attack: Option<u64>,
    harvest_clicks: u32,
    harvest_holds: u32,
    lost_aim: u32,
    observed_air: bool,
    observed_plant: bool,
    last_update: Option<String>,
    sent_swap: bool,
    last_problem: Option<&'static str>,
    initial_counts: [u32; 7],
    current_counts: [u32; 7],
}

impl Expedition {
    pub fn start(tool: &str, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Result<Self, String> {
        if !s.in_world || s.dead || !s.pos.is_finite() || s.vehicle.is_some() {
            return Err("Requires a live player on foot".into());
        }
        let kind = match tool {
            "baritone.explore" => Kind::Explore,
            "baritone.goto_block" => Kind::Locate,
            "baritone.farm" => Kind::Farm,
            _ => return Err("Unknown expedition".into()),
        };
        let p = standing_pos(s, w);
        if kind == Kind::Farm {
            let coords = ["x", "y", "z"].iter().filter(|k| a.get(k).is_some()).count();
            if coords != 0 && coords != 3 {
                return Err("A farm center requires x, y and z".into());
            }
        }
        let origin = if kind == Kind::Locate {
            p
        } else {
            Pos::new(
                number(a, "x", p.x, -29_999_984, 29_999_984)?,
                if kind == Kind::Farm { number(a, "y", p.y, w.min_y(), w.max_y() - 1)? } else { p.y },
                number(a, "z", p.z, -29_999_984, 29_999_984)?,
            )
        };
        let selector = match kind {
            Kind::Locate => Some(block_id(a, "block")?),
            Kind::Farm if a.get("crop").is_some() => {
                let id = block_id(a, "crop")?;
                if crop(&id).is_none() {
                    return Err("Unsupported crop. Use wheat, carrots, potatoes, beetroots, or nether_wart".into());
                }
                Some(id)
            }
            _ => None,
        };
        let farm = kind == Kind::Farm;
        let seconds = number(a, "timeoutSeconds", 300, 5, 3600)? as u64;
        let replant = match a.get("replant") {
            None => true,
            Some(v) => v.as_bool().ok_or("replant must be a boolean")?,
        };
        let initial_counts = PRODUCE.map(|id| s.count(id));
        Ok(Self {
            initial_counts,
            current_counts: initial_counts,
            kind,
            origin,
            selector,
            dimension: s.dimension.clone(),
            radius: number(a, "radius", if farm { 64 } else { 32 }, 1, if farm { 256 } else { 64 })?,
            vertical: number(a, "verticalRadius", if farm { 4 } else { 16 }, 1, 32)?,
            spacing: number(a, "spacing", 16, 2, 64)?,
            limit: match kind {
                Kind::Farm => number(a, "maxCrops", 32, 1, 128)? as u32,
                Kind::Explore => number(a, "waypoints", 8, 1, 256)? as u32,
                Kind::Locate => 1,
            },
            replant,
            deadline: s.millis.saturating_add(seconds * 1000),
            phase: if kind == Kind::Explore { "frontier" } else { "scanning" },
            reason: None,
            done: false,
            nav: Navigator::default(),
            target: None,
            active_crop: None,
            cursor: 0,
            scanned: 0,
            unknown: 0,
            candidates: BinaryHeap::new(),
            visited: Vec::new(),
            failed: 0,
            skipped: 0,
            missing_seeds: 0,
            harvested: 0,
            planted: 0,
            action_tick: 0,
            attempts: 0,
            locked_since: None,
            last_sample: None,
            last_attack: None,
            harvest_clicks: 0,
            harvest_holds: 0,
            lost_aim: 0,
            observed_air: false,
            observed_plant: false,
            last_update: None,
            sent_swap: false,
            last_problem: None,
        })
    }

    pub fn finished(&self) -> bool {
        self.done
    }
    pub fn status(&self) -> Json {
        let mut delta = Json::obj();
        for (idx, id) in PRODUCE.iter().enumerate() {
            let change = self.current_counts[idx] as i64 - self.initial_counts[idx] as i64;
            if change != 0 {
                delta.set(id, change);
            }
        }
        Json::obj()
            .with("inventoryDelta", delta)
            .with("tool", self.kind.tool())
            .with("phase", self.phase)
            .with("finished", self.done)
            .with("completed", self.done && self.reason.is_none())
            .with("reason", self.reason)
            .with("origin", self.origin.arr())
            .with("selector", self.selector.clone())
            .with("target", self.target.map(Pos::arr))
            .with("visited", self.visited.len())
            .with("sites", self.visited.iter().rev().take(16).map(|p| Json::from(p.arr())).collect::<Vec<_>>())
            .with("limit", self.limit)
            .with("scanned", self.scanned)
            .with("unloaded", self.unknown)
            .with("candidates", self.candidates.len())
            .with("unreachable", self.failed)
            .with("skipped", self.skipped)
            .with("missingSeeds", self.missing_seeds)
            .with("harvested", self.harvested)
            .with("harvestClicks", self.harvest_clicks)
            .with("harvestHoldTicks", self.harvest_holds)
            .with("lostAim", self.lost_aim)
            .with("replanted", self.planted)
            .with("serverState", self.last_update.clone())
            .with("lastProblem", self.last_problem)
            .with("navigation", self.nav.status())
    }
    fn finish(&mut self, why: Option<&'static str>) -> Controls {
        self.done = true;
        self.phase = if why.is_some() { "failed" } else { "completed" };
        self.reason = why;
        self.nav.stop();
        Controls::idle()
    }
    fn scan(&mut self, w: &dyn BlockView) -> bool {
        let height = self.vertical * 2 + 1;
        let end = (self.radius * 2 + 1).pow(2) * height;
        for _ in 0..READ_BUDGET {
            if self.cursor >= end {
                return true;
            }
            let column = self.cursor / height;
            let row = self.cursor % height;
            let (dx, dz) = spiral(column);
            if row == 0 && (self.kind == Kind::Locate || self.candidates.len() >= self.limit as usize) {
                // No later ring can beat an already seen closer target.
                let r = dx.abs().max(dz.abs()) as i64;
                if self.candidates.peek().is_some_and(|(d, _)| *d < r * r) {
                    return true;
                }
            }
            let dy = if row % 2 == 0 { row / 2 } else { -((row + 1) / 2) };
            self.cursor += 1;
            let p = self.origin.offset(dx, dy, dz);
            if p.y < w.min_y() || p.y >= w.max_y() {
                continue;
            }
            self.scanned += 1;
            let Some(b) = w.block(p) else {
                self.unknown += 1;
                // A missing center chunk cannot be searched at another Y.
                if row == 0 {
                    self.cursor += height - 1;
                }
                continue;
            };
            if self.selector.as_ref().is_some_and(|id| id.strip_prefix("minecraft:").unwrap_or(id) != b.id) {
                continue;
            }
            if self.kind == Kind::Farm && (crop(&b.id).is_none() || mature(w, p).is_none()) {
                continue;
            }
            // After a failed approach the same site is not tried again.
            self.candidates.push((self.origin.dist_sqr(p), p));
            if self.candidates.len() > MAX_CANDIDATES {
                self.candidates.pop();
            }
        }
        self.cursor >= end
    }
    fn begin(&mut self, p: Pos, goal: Goal) {
        self.target = Some(p);
        self.nav.start(
            goal,
            NavSettings {
                allow_break: false,
                allow_place: false,
                allow_parkour: false,
                allow_sprint: self.kind != Kind::Farm,
                allow_water: self.kind != Kind::Farm,
                max_fall: if self.kind == Kind::Farm { 0 } else { 3 },
                max_nodes: 8000,
                max_fruitless_replans: 2,
                ..Default::default()
            },
        );
        self.phase = "approaching";
    }
    fn choose(&mut self, s: &Snapshot, w: &dyn BlockView) -> Controls {
        if self.visited.len() >= self.limit as usize {
            return self.finish(None);
        }
        if self.failed >= MAX_FAILURES {
            return self.finish(Some("too_many_unreachable_targets"));
        }
        if self.kind == Kind::Explore {
            self.cursor += 1;
            let (x, z) = spiral(self.cursor);
            let p = self.origin.offset(x * self.spacing, 0, z * self.spacing);
            if p.x.abs() > 29_999_984 || p.z.abs() > 29_999_984 {
                return self.finish(Some("world_boundary"));
            }
            self.begin(p, Goal::Xz { x: p.x, z: p.z });
            return Controls::idle();
        }
        let Some((_, p)) = self.candidates.iter().min_by_key(|(_, p)| s.feet().dist_sqr(*p)).copied() else {
            // A nearby block disappeared or was inaccessible. Keep searching
            // outward from the saved cursor instead of rescanning the area.
            if self.cursor < (2 * self.radius + 1).pow(2) * (2 * self.vertical + 1) {
                self.phase = "scanning";
                return Controls::idle();
            }
            let why = if self.failed > 0 {
                Some("unreachable_targets")
            } else if self.missing_seeds > 0 {
                Some("missing_seeds")
            } else if !self.visited.is_empty() {
                None
            } else if self.kind == Kind::Farm {
                Some("no_mature_crops")
            } else {
                Some("block_not_found")
            };
            return self.finish(why);
        };
        self.candidates.retain(|(_, pos)| *pos != p);
        if self.kind == Kind::Locate {
            if !self.matches(w, p) {
                self.skipped += 1;
                return Controls::idle();
            }
            self.begin(p, Goal::GetTo(p));
        } else {
            let Some(c) = mature(w, p) else {
                self.skipped += 1;
                return Controls::idle();
            };
            if self.selector.is_some() && !self.matches(w, p) {
                self.skipped += 1;
                return Controls::idle();
            }
            if self.replant && s.count(c.seed) == 0 {
                self.missing_seeds += 1;
                return Controls::idle();
            }
            self.active_crop = Some(c);
            // Enter the crop's own cell on foot, avoiding jumps onto farmland.
            // This also lets the player collect drops while waiting for updates.
            self.begin(p, Goal::Block(p));
        }
        Controls::idle()
    }
    fn matches(&self, w: &dyn BlockView, p: Pos) -> bool {
        w.block(p).is_some_and(|b| self.selector.as_ref().is_some_and(|id| id.strip_prefix("minecraft:").unwrap_or(id) == b.id))
    }
    fn abandon(&mut self, reason: &'static str) -> Controls {
        self.last_problem = Some(reason);
        self.failed += 1;
        self.nav.stop();
        self.phase = "selecting";
        self.target = None;
        Controls::idle()
    }
    fn complete_site(&mut self, p: Pos) -> Controls {
        self.visited.push(p);
        self.nav.stop();
        if self.visited.len() >= self.limit as usize {
            return self.finish(None);
        }
        self.phase = "selecting";
        self.target = None;
        Controls::idle()
    }
    fn collect(&mut self, s: &Snapshot) -> Controls {
        // Drops have a pickup delay. Remain on the crop before proceeding,
        // and report inventory changes separately from server block receipts.
        self.phase = "collecting";
        self.action_tick = s.tick;
        Controls::idle()
    }
    fn work(&mut self, s: &Snapshot, w: &dyn BlockView, p: Pos) -> Controls {
        let c = self.active_crop.unwrap();
        let elapsed = s.tick.saturating_sub(self.action_tick);
        if !reachable(s, p) || !reachable(s, p.down()) {
            return self.finish(Some("moved_out_of_reach"));
        }
        if elapsed > 100 {
            return self.finish(Some(match self.phase {
                "harvesting" => "harvest_not_confirmed",
                "planting" => "plant_not_confirmed",
                _ => "crop_not_targetable",
            }));
        }
        let mut controls = Controls { active: true, ..Default::default() };
        if self.phase == "harvesting" || self.phase == "planting" {
            // The last server update wins over optimistic local predictions.
            if let Some((_, st)) = s.block_updates.iter().rev().find(|(pos, _)| *pos == p) {
                self.last_update = Some(st.clone());
                let b = classify(st);
                self.observed_air = b.is_air();
                self.observed_plant = self.phase == "planting" && self.attempts > 0 && b.id == c.id && stage(st) == Some(0);
            }
        }
        let Some(b) = w.block(p) else {
            return self.finish(Some("crop_unloaded"));
        };
        if self.phase == "harvesting" && self.observed_air && b.is_air() {
            self.harvested += 1;
            if !self.replant {
                return self.collect(s);
            }
            self.phase = "planting";
            self.attempts = 0;
            self.action_tick = s.tick;
            self.sent_swap = false;
            return controls;
        }
        if self.phase == "planting" {
            if self.attempts > 0
                && self.observed_plant
                && b.id == c.id
                && w.state_string(p).as_deref().and_then(stage) == Some(0)
            {
                self.planted += 1;
                return self.collect(s);
            }
            if !b.is_air() {
                if b.id != c.id {
                    return self.finish(Some("crop_site_occupied"));
                }
                return controls;
            }
            let Some(floor) = w.block(p.down()).filter(|b| b.id == c.soil) else {
                return self.finish(Some("soil_changed"));
            };
            match hold_item(s, c.seed) {
                Ok(Some(select)) => {
                    if !select.inventory.is_empty() {
                        if self.sent_swap {
                            return controls;
                        }
                        self.sent_swap = true;
                    }
                    return select;
                }
                Err(_) if self.attempts > 0 => return controls,
                Err(_) => return self.finish(Some("missing_seeds")),
                Ok(None) => {}
            }
            let at = p.bottom_center().add(Vec3::new(0., floor.collision as f64 - 1., 0.));
            let (yaw, pitch) = look_angles(s.eye(), at);
            controls.yaw = Some(yaw);
            controls.pitch = Some(pitch);
            if self.attempts < 3
                && elapsed >= self.attempts as u64 * 20
                && matches!(s.crosshair,Some(Crosshair::Block{pos,face}) if pos==p.down() && face==UP)
            {
                controls.use_click = true;
                self.attempts += 1;
            }
            return controls;
        }
        if b.is_air() && self.phase == "harvesting" {
            self.locked_since = None;
            return controls;
        }
        if mature(w, p) != Some(c) {
            return self.abandon("crop_changed");
        }
        if self.replant && s.count(c.seed) == 0 {
            return self.finish(Some("missing_seeds"));
        }
        let (yaw, pitch) = look_angles(s.eye(), p.bottom_center().add(Vec3::new(0., 0.25, 0.)));
        controls.yaw = Some(yaw);
        controls.pitch = Some(pitch);
        // Approaching farmland can put the crosshair on a crop while
        // the player is still coasting. Hold the aim across two samples
        // after landing before issuing any input. Never attack the soil.
        if !s.on_ground || s.vel.horizontal_length() > 0.04
            || !matches!(s.crosshair, Some(Crosshair::Block{pos,..}) if pos==p)
        {
            if self.locked_since.take().is_some() {
                self.lost_aim += 1;
            }
            return controls;
        }
        if self.last_sample.is_none_or(|t| s.tick.saturating_sub(t) > 1) {
            self.locked_since = None;
        }
        self.last_sample = Some(s.tick);
        let since = *self.locked_since.get_or_insert(s.tick);
        if s.tick == since || self.observed_air {
            return controls;
        }
        // A single tick of key-down can disappear between input polls.
        // Queue an explicit click for an instant-break crop. Only if the
        // crop is still present on a later retry, briefly sustain the key.
        let age = self.last_attack.map(|t| s.tick.saturating_sub(t));
        if self.attempts < 3 && age.is_none_or(|n| n >= 20) {
            self.phase = "harvesting";
            self.attempts += 1;
            self.last_attack = Some(s.tick);
            self.harvest_clicks += 1;
            controls.attack_click = true;
        } else if self.attempts >= 2 && matches!(age, Some(1..=3)) && self.last_attack.is_some_and(|t| since <= t) {
            self.harvest_holds += 1;
            controls.attack_hold = true;
        }
        controls
    }
    pub fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Controls {
        if self.done {
            return Controls::idle();
        }
        if !s.in_world || s.dead || !s.pos.is_finite() || s.dimension != self.dimension || s.vehicle.is_some() {
            return self.finish(Some("world_changed"));
        }
        if s.millis >= self.deadline {
            return self.finish(Some("timeout"));
        }
        if s.screen_open {
            return Controls::idle();
        }
        if self.kind == Kind::Farm {
            self.current_counts = PRODUCE.map(|id| s.count(id));
        }
        match self.phase {
            "collecting" => {
                if s.tick.saturating_sub(self.action_tick) < 14 {
                    return Controls::idle();
                }
                self.complete_site(self.target.unwrap())
            }
            "scanning" => {
                if self.scan(w) {
                    self.phase = "selecting";
                }
                Controls::idle()
            }
            "frontier" | "selecting" => self.choose(s, w),
            "approaching" => {
                let p = self.target.unwrap();
                if self.kind == Kind::Locate && !self.matches(w, p) {
                    return self.abandon("target_changed");
                }
                if self.kind == Kind::Farm && mature(w, p) != self.active_crop {
                    return self.abandon("crop_changed");
                }
                let controls = self.nav.tick(s, w);
                match self.nav.state {
                    NavState::Failed(_) => self.abandon("no_safe_route"),
                    NavState::Arrived => match self.kind {
                        Kind::Explore => self.complete_site(standing_pos(s, w)),
                        Kind::Locate => self.complete_site(p),
                        Kind::Farm => {
                            self.action_tick = s.tick;
                            self.attempts = 0;
                            self.locked_since = None;
                            self.last_sample = None;
                            self.last_attack = None;
                            self.last_update = None;
                            self.observed_air = false;
                            self.observed_plant = false;
                            self.phase = "aiming";
                            Controls::idle()
                        }
                    },
                    _ => controls,
                }
            }
            _ => self.work(s, w, self.target.unwrap()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::Crosshair;
    use std::collections::HashSet;
    fn sim() -> Sim {
        Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5))
    }
    fn start(sim: &Sim, tool: &str, args: Json) -> Expedition {
        Expedition::start(tool, &args, &sim.snapshot(), &sim.world).unwrap()
    }
    fn run(sim: &mut Sim, e: &mut Expedition, ticks: i32) {
        for _ in 0..ticks {
            if e.finished() {
                return;
            }
            let c = e.tick(&sim.snapshot(), &sim.world);
            assert!(!c.use_click && !c.attack_hold && !c.attack_click);
            sim.apply(&c);
        }
    }
    fn locate(sim: &Sim) -> Expedition {
        start(
            sim,
            "baritone.goto_block",
            Json::obj().with("block", "diamond_block").with("radius", 10).with("verticalRadius", 4),
        )
    }
    fn fixture(id: &str, age: i32, seed: bool) -> (Sim, Expedition) {
        let c = crop(id).unwrap();
        let mut sim = sim();
        let p = Pos::new(0, 64, 0);
        sim.world.set(p, &format!("minecraft:{id}[age={age}]"));
        sim.world.set(p.down(), c.soil);
        if seed {
            sim.give(0, c.seed, 3);
        }
        let e = start(&sim, "baritone.farm", Json::obj().with("radius", 3).with("maxCrops", 1));
        (sim, e)
    }
    fn setup_harvest(sim: &mut Sim, e: &mut Expedition) -> Snapshot {
        let mut s = sim.snapshot();
        let p = s.feet();
        s.crosshair = Some(Crosshair::Block { pos: p, face: UP });
        for _ in 0..8 {
            s.tick += 1;
            if e.tick(&s, &sim.world).attack_click {
                return s;
            }
        }
        panic!("No harvest input {}", e.status());
    }

    #[test]
    fn spiral_covers_each_ring_once() {
        let cells = (0..65 * 65).map(spiral).collect::<HashSet<_>>();
        assert_eq!(cells.len(), 65 * 65);
        assert!(cells.into_iter().all(|(x, z)| x.abs() <= 32 && z.abs() <= 32));
    }
    #[test]
    fn validates_inputs_before_driving() {
        let s = sim();
        for (tool, a) in [
            ("baritone.goto_block", Json::obj().with("block", "air")),
            ("baritone.goto_block", Json::obj().with("block", "")),
            ("baritone.goto_block", Json::obj().with("block", "bad id")),
            ("baritone.farm", Json::obj().with("radius", 257)),
            ("baritone.farm", Json::obj().with("x", 4)),
            ("baritone.farm", Json::obj().with("crop", "grass")),
            ("baritone.farm", Json::obj().with("replant", "yes")),
            ("baritone.explore", Json::obj().with("spacing", -8)),
            ("baritone.explore", Json::obj().with("x", 1.1)),
        ] {
            assert!(Expedition::start(tool, &a, &s.snapshot(), &s.world).is_err(), "{tool} {a}");
        }
    }
    #[test]
    fn exploration_visits_distinct_columns_without_mining() {
        let mut sim = sim();
        let mut e = start(&sim, "baritone.explore", Json::obj().with("waypoints", 12).with("spacing", 4));
        run(&mut sim, &mut e, 1000);
        assert_eq!(e.status().b("completed"), Some(true), "{}", e.status());
        for (i, p) in e.visited.iter().enumerate() {
            let (x, z) = spiral(i as i32 + 1);
            assert_eq!(*p, Pos::new(x * 4, 64, z * 4));
        }
        assert_eq!(e.visited.len(), 12);
    }
    #[test]
    fn locate_uses_exact_id_and_distance() {
        let mut sim = sim();
        let near = Pos::new(0, 64, 4);
        sim.world.set(Pos::new(1, 64, 1), "diamond_ore");
        sim.world.set(Pos::new(2, 68, 2), "diamond_block");
        sim.world.set(near, "diamond_block");
        let mut e = locate(&sim);
        run(&mut sim, &mut e, 100);
        assert_eq!(e.visited, vec![near], "{}", e.status());
        assert!(Goal::GetTo(near).is_in_goal(sim.snapshot().feet()));
    }
    #[test]
    fn target_changed_before_arrival_uses_remaining_candidates() {
        let mut sim = sim();
        let p = Pos::new(2, 64, 0);
        let q = Pos::new(8, 64, 0);
        sim.world.set(p, "diamond_block");
        sim.world.set(q, "diamond_block");
        let mut e = locate(&sim);
        run(&mut sim, &mut e, 2);
        assert_eq!(e.target, Some(p));
        sim.world.set(p, "air");
        run(&mut sim, &mut e, 200);
        assert_eq!(e.visited, vec![q], "{}", e.status());
        assert_eq!(e.failed, 1);
    }
    #[test]
    fn buried_target_does_not_block_accessible_alternative() {
        let mut sim = sim();
        let p = Pos::new(0, 61, 0);
        let q = Pos::new(-6, 64, 0);
        sim.world.limit = 8;
        sim.world.set(p, "diamond_block");
        sim.world.set(q, "diamond_block");
        let mut e = locate(&sim);
        run(&mut sim, &mut e, 180);
        assert_eq!(e.visited, vec![q], "{}", e.status());
        assert_eq!(e.failed, 1);
        assert_eq!(sim.broken, 0);
    }
    #[test]
    fn scanning_is_incremental_and_unloaded_is_not_a_match() {
        let mut sim = sim();
        let mut e = locate(&sim);
        e.tick(&sim.snapshot(), &sim.world);
        assert_eq!(e.scanned, READ_BUDGET as u32);
        assert_eq!(e.phase, "scanning");
        sim.world.limit = 3;
        sim.world.set(Pos::new(9, 64, 0), "diamond_block");
        run(&mut sim, &mut e, 8);
        assert_eq!(e.reason, Some("block_not_found"));
        assert!(e.unknown > 0);
    }
    #[test]
    fn no_interaction_on_world_change_or_timeout() {
        for switch in [true, false] {
            let (sim, mut e) = fixture("wheat", 7, true);
            let mut s = sim.snapshot();
            if switch {
                s.dimension = "minecraft:the_end".into();
            } else {
                s.millis = e.deadline;
            }
            assert_eq!(e.tick(&s, &sim.world), Controls::idle());
            assert_eq!(e.reason, Some(if switch { "world_changed" } else { "timeout" }));
            assert_eq!(e.tick(&sim.snapshot(), &sim.world), Controls::idle());
        }
    }
    #[test]
    fn seedless_immature_wrong_soil_and_missing_age_never_harvest() {
        for (age, seed, soil, why) in [
            (7, false, "farmland", "missing_seeds"),
            (6, true, "farmland", "no_mature_crops"),
            (7, true, "dirt", "no_mature_crops"),
            (-1, true, "farmland", "no_mature_crops"),
        ] {
            let (mut sim, mut e) = fixture("wheat", age, seed);
            sim.world.set(Pos::new(0, 63, 0), soil);
            if age < 0 {
                sim.world.set(Pos::new(0, 64, 0), "wheat");
            }
            run(&mut sim, &mut e, 10);
            assert_eq!(e.reason, Some(why), "{}", e.status());
        }
    }
    #[test]
    fn replaced_crop_does_not_bypass_the_filter() {
        let (mut sim, _) = fixture("wheat", 7, true);
        sim.give(1, "potato", 5);
        let mut e = start(&sim, "baritone.farm", Json::obj().with("radius", 3).with("crop", "wheat"));
        e.tick(&sim.snapshot(), &sim.world);
        sim.world.set(Pos::new(0, 64, 0), "potatoes[age=7]");
        run(&mut sim, &mut e, 10);
        assert_eq!(e.reason, Some("no_mature_crops"));
        assert_eq!(e.skipped, 1);
    }
    #[test]
    fn harvest_only_waits_for_drops_and_reports_real_inventory_change() {
        let (mut sim, _) = fixture("wheat", 7, false);
        let mut e = start(&sim, "baritone.farm", Json::obj().with("radius", 3).with("maxCrops", 1).with("replant", false));
        let mut s = setup_harvest(&mut sim, &mut e);
        let p = s.feet();
        sim.world.set(p, "air");
        s.block_updates = vec![(p, "air".into())];
        e.tick(&s, &sim.world);
        assert_eq!(e.phase, "collecting");
        s.tick += 20;
        s.inventory[0] = Some(crate::snapshot::Item::new("wheat", 1));
        e.tick(&s, &sim.world);
        assert_eq!(e.status().get("inventoryDelta").unwrap().i("wheat"), Some(1));
        assert_eq!((e.harvested, e.planted), (1, 0));
        assert!(e.finished());
    }

    #[test]
    fn waits_for_stationary_consecutive_crop_samples_after_coasting_or_pause() {
        let (sim, mut e) = fixture("potatoes", 7, true);
        let mut s = sim.snapshot();
        s.crosshair = Some(Crosshair::Block { pos: s.feet(), face: UP });
        for tick in 1..=12 {
            s.tick = tick;
            s.vel.x = if tick < 8 { 0.18 } else { 0. };
            s.on_ground = tick != 8;
            s.screen_open = tick == 10;
            let c = e.tick(&s, &sim.world);
            assert_eq!(c.attack_click, tick == 12);
            assert!(!c.attack_hold && !c.use_click);
        }
        assert_eq!(e.harvest_clicks, 1);
    }

    #[test]
    fn queued_click_retries_are_bounded_and_abort_immediately_when_aim_moves() {
        let (mut sim, mut e) = fixture("carrots", 7, true);
        let mut s = setup_harvest(&mut sim, &mut e);
        let p = s.feet();
        for n in 1..=101 {
            s.tick += 1;
            s.crosshair = Some(Crosshair::Block { pos: if n == 22 { p.down() } else { p }, face: UP });
            let c = e.tick(&s, &sim.world);
            assert_eq!(c.attack_click, matches!(n, 20 | 40));
            assert_eq!(c.attack_hold, matches!(n, 21 | 41..=43));
            assert!(!c.use_click);
        }
        assert_eq!(e.harvest_clicks, 3);
        assert_eq!(e.reason, Some("harvest_not_confirmed"));
        assert_eq!(e.harvested, 0);
    }

    #[test]
    fn local_air_during_retry_releases_attack_and_waits_for_the_server() {
        let (mut sim, mut e) = fixture("beetroots", 3, true);
        let mut s = setup_harvest(&mut sim, &mut e);
        let p = s.feet();
        for _ in 0..20 {
            s.tick += 1;
            e.tick(&s, &sim.world);
        }
        sim.world.set(p, "air");
        for _ in 0..8 {
            s.tick += 1;
            let c = e.tick(&s, &sim.world);
            assert!(!c.attack_click && !c.attack_hold && !c.use_click);
            assert_eq!(e.harvested, 0);
        }
        s.block_updates = vec![(p, "minecraft:air".into())];
        s.tick += 1;
        e.tick(&s, &sim.world);
        assert_eq!(e.phase, "planting");
        assert_eq!(e.harvested, 1);
    }

    #[test]
    fn wrong_crosshair_times_out_safely() {
        let (sim, mut e) = fixture("potatoes", 7, true);
        let mut s = sim.snapshot();
        s.crosshair = Some(Crosshair::Block { pos: s.feet().down(), face: UP });
        for tick in 0..120 {
            s.tick = tick;
            let c = e.tick(&s, &sim.world);
            assert!(!c.attack_click && !c.attack_hold && !c.use_click);
        }
        assert_eq!(e.reason, Some("crop_not_targetable"));
    }
    #[test]
    fn predicted_air_and_server_rollback_are_not_a_harvest() {
        let (mut sim, mut e) = fixture("wheat", 7, true);
        let mut s = setup_harvest(&mut sim, &mut e);
        let p = s.feet();
        sim.world.set(p, "air");
        s.block_updates = vec![(p, "air".into()), (p, "wheat[age=7]".into())];
        e.tick(&s, &sim.world);
        assert_eq!(e.harvested, 0);
        s.block_updates.clear();
        s.tick += 105;
        e.tick(&s, &sim.world);
        assert_eq!(e.reason, Some("harvest_not_confirmed"));
    }
    #[test]
    fn all_five_crops_require_server_receipts_for_harvest_and_replant() {
        for id in ["wheat", "carrots", "potatoes", "beetroots", "nether_wart"] {
            let (mut sim, mut e) = fixture(id, crop(id).unwrap().age, true);
            let mut s = setup_harvest(&mut sim, &mut e);
            let p = s.feet();
            sim.world.set(p, "air");
            s.block_updates = vec![(p, "minecraft:air".into())];
            s.tick += 2;
            e.tick(&s, &sim.world);
            assert_eq!(e.harvested, 1);
            s.block_updates.clear();
            s.crosshair = Some(Crosshair::Block { pos: p.down(), face: [1, 0, 0] });
            assert!(!e.tick(&s, &sim.world).use_click);
            s.crosshair = Some(Crosshair::Block { pos: p.down(), face: UP });
            s.tick += 1;
            assert!(e.tick(&s, &sim.world).use_click);
            let state = format!("minecraft:{id}[age=0]");
            sim.world.set(p, &state);
            s.tick += 1;
            e.tick(&s, &sim.world);
            assert_eq!(e.planted, 0);
            s.block_updates = vec![(p, state)];
            s.tick += 1;
            e.tick(&s, &sim.world);
            assert_eq!(e.planted, 1);
            assert_eq!(e.phase, "collecting");
            s.tick += 14;
            e.tick(&s, &sim.world);
            assert_eq!(e.status().b("completed"), Some(true));
        }
    }

    #[test]
    fn brain_exposes_pause_resume_cancel_and_one_terminal_event() {
        let mut sim = sim();
        let mut brain = crate::brain::Brain::new("test", "survey".into());
        let args = Json::obj().with("waypoints", 1).with("spacing", 5);
        let call = |brain: &mut crate::brain::Brain, sim: &Sim, tool: &str, args: &Json| {
            brain.call(tool, args, &sim.snapshot(), &sim.world)
        };
        assert_eq!(call(&mut brain, &sim, "baritone.explore", &args).b("started"), Some(true));
        call(&mut brain, &sim, "baritone.pause", &Json::obj());
        for _ in 0..10 {
            let c = brain.tick(&sim.snapshot(), &sim.world);
            assert!(!c.moving());
            sim.apply(&c);
        }
        call(&mut brain, &sim, "baritone.resume", &Json::obj());
        for _ in 0..80 {
            let c = brain.tick(&sim.snapshot(), &sim.world);
            sim.apply(&c);
        }
        let st = call(&mut brain, &sim, "baritone.get_status", &Json::obj());
        assert_eq!(st.get("expedition").unwrap().b("completed"), Some(true), "{st}");
        assert_eq!(brain.events.events.iter().filter(|e| e.kind == "expedition_ended").count(), 1);
        assert_eq!(call(&mut brain, &sim, "baritone.explore", &args).b("started"), Some(true));
        call(&mut brain, &sim, "baritone.cancel", &Json::obj());
        let st = call(&mut brain, &sim, "baritone.get_status", &Json::obj());
        assert!(st.get("expedition").is_none(), "{st}");
        assert!(!brain.tick(&sim.snapshot(), &sim.world).moving());
    }
}
