//! Small absolute blueprints. Only an explicitly named, initially observed
//! material may be removed. Navigation never edits the world.
use crate::{
    blocks::{BlockView, Fluid},
    geom::{Aabb, BlockPos, Vec3, look_angles},
    interact::{self, Receipt},
    inventory::{is_throwaway, normalize},
    json::Json,
    path::{
        Goal,
        executor::{NavSettings, NavState, Navigator},
    },
    snapshot::{Controls, Crosshair, Snapshot},
};
use std::collections::{BTreeMap, BTreeSet};

#[rustfmt::skip]
pub const TOOLS: &[(&str, &str, &[&str], &[&str])] = &[
    ("baritone.build", "Build or repair 1-64 loaded cells. Each cell is {x,y,z,block,replace?} with absolute integer coordinates and simple solid vanilla material IDs. Air is filled and matches kept. Only replace an occupied cell if replace names its exact original material. Supply all missing blocks. Poll baritone.get_status.builder.", &["cells:array","timeoutSeconds:integer"], &["cells"]),
];

const FACES: [[i32; 3]; 6] = [
    [0, 1, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 0, 1],
    [0, 0, -1],
    [0, -1, 0],
];

fn material(id: &str) -> Result<String, String> {
    let id = normalize(id);
    let name = id.strip_prefix("minecraft:").unwrap_or("");
    if is_throwaway(name)
        || matches!(
            name,
            "glass"
                | "bricks"
                | "stone_bricks"
                | "smooth_stone"
                | "mossy_cobblestone"
                | "obsidian"
                | "terracotta"
                | "bookshelf"
                | "clay"
                | "glowstone"
                | "sea_lantern"
                | "snow_block"
                | "iron_block"
                | "gold_block"
                | "diamond_block"
        )
        || [
            "oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry",
            "bamboo", "pale_oak", "poplar", "crimson", "warped",
        ]
        .contains(&name.strip_suffix("_planks").unwrap_or(""))
        || ["_wool", "_concrete", "_terracotta", "_stained_glass"]
            .iter()
            .any(|suffix| {
                name.strip_suffix(suffix).is_some_and(|color| {
                    matches!(
                        color,
                        "white"
                            | "orange"
                            | "magenta"
                            | "light_blue"
                            | "yellow"
                            | "lime"
                            | "pink"
                            | "gray"
                            | "light_gray"
                            | "cyan"
                            | "purple"
                            | "blue"
                            | "brown"
                            | "green"
                            | "red"
                            | "black"
                    )
                })
            })
    {
        Ok(id)
    } else {
        Err(format!("unsupported building material: {id}"))
    }
}

fn integer(a: &Json, key: &str, min: i32, max: i32) -> Result<i32, String> {
    match a.get(key) {
        Some(Json::Num(v)) if v.fract() == 0. && *v >= min as f64 && *v <= max as f64 => {
            Ok(*v as i32)
        }
        _ => Err(format!("{key} must be an integer in {min}..={max}")),
    }
}

#[derive(Clone, Copy)]
struct PlacementClick {
    support: BlockPos,
    face: [i32; 3],
    tick: u64,
    stance: BlockPos,
    before: u32,
}

struct Cell {
    pos: BlockPos,
    want: String,
    original: String,
    observed: Option<String>,
    removed: bool,
    placed: bool,
    click: Option<PlacementClick>,
}

impl Cell {
    fn matches(&self) -> bool {
        self.observed.as_ref() == Some(&self.want)
    }
    fn needs_break(&self) -> bool {
        !self.matches() && self.observed.as_deref() != Some("minecraft:air")
    }
}

enum Pending {
    Break {
        air_seen: bool,
    },
    Place {
        receipt: Receipt,
        clicked: u64,
        carried: u32,
        elapsed: u64,
    },
}

pub struct Builder {
    cells: Vec<Cell>,
    dimension: String,
    deadline: u64,
    target: Option<usize>,
    pending: Option<Pending>,
    missed_face: Option<(usize, BlockPos, u8)>,
    // The approach or a preceding break can leave material in pickup range.
    settled_at: Option<(BlockPos, Vec<i32>, u64)>,
    nav: Navigator,
    phase: &'static str,
    reason: Option<&'static str>,
    materials: Json,
}

fn observed(w: &dyn BlockView, p: BlockPos) -> Option<String> {
    let b = w.block(p)?;
    Some(if b.is_air() {
        "minecraft:air".into()
    } else {
        normalize(&b.id)
    })
}

fn solid(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && !b.dangerous && !b.unsafe_floor && b.fluid == Fluid::None)
}

fn supports(w: &dyn BlockView, p: BlockPos) -> impl Iterator<Item = (BlockPos, [i32; 3])> + '_ {
    FACES.into_iter().filter_map(move |f| {
        let q = p.offset(-f[0], -f[1], -f[2]);
        solid(w, q).then_some((q, f))
    })
}

fn safe_break(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.breakable() && !b.dangerous)
        && FACES.iter().all(|[x, y, z]| {
            w.block(p.offset(*x, *y, *z))
                .is_some_and(|b| b.fluid == Fluid::None && (*y != 1 || !b.falls))
        })
}

struct Aim {
    support: BlockPos,
    face: [i32; 3],
    at: Vec3,
}

fn aim(w: &dyn BlockView, c: &Cell, feet: Vec3, eye: Vec3, reach: f64) -> Option<Aim> {
    let p = c.pos;
    if c.needs_break() {
        return (feet.block().down() != p
            && eye.distance(p.center()) <= reach
            && crate::clear_area::visible_target(w, eye, p))
        .then_some(Aim {
            support: p,
            face: [0; 3],
            at: p.center(),
        });
    }
    if Aabb::entity(feet, 0.6, 1.8).intersects(&Aabb::block(p)) {
        return None;
    }
    supports(w, p).find_map(|(support, face)| {
        let normal = Vec3::new(face[0] as f64, face[1] as f64, face[2] as f64);
        let center = support.center().add(normal.scale(0.5));
        if eye.sub(center).dot(normal) <= 0.
            || eye.distance(center) > reach
            || ((eye.y - feet.y) > 1.5 && !crate::combat::line_of_sight(w, eye, center))
        {
            return None;
        }
        // A sampled ray can miss a thin corner of an adjacent block. Check
        // the exact view ray before waiting for the crosshair, then displace
        // along the same face, never onto a different placement cell.
        let a = if face[0] == 0 {
            Vec3::new(0.24, 0., 0.)
        } else {
            Vec3::new(0., 0., 0.24)
        };
        let b = if face[1] == 0 {
            Vec3::new(0., 0.24, 0.)
        } else {
            Vec3::new(0., 0., 0.24)
        };
        [
            center,
            center.add(a),
            center.sub(a),
            center.add(b),
            center.sub(b),
        ]
        .into_iter()
        .find(|&at| interact::clear_pick_in_reach(w, eye, support, at, reach))
        .map(|at| Aim { support, face, at })
    })
}

// Use the same visibility test at candidate feet positions as at the live eye.
// A near-goal can otherwise stop on top of the target or behind its support.
fn viewpoints(w: &dyn BlockView, c: &Cell, s: &Snapshot, reach: f64) -> Vec<Goal> {
    let mut goals = vec![];
    for dy in [-1, 0, -2, 1, -3, 2] {
        for (x, z) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (-1, -1),
            (2, 0),
            (-2, 0),
            (0, 2),
            (0, -2),
        ] {
            let p = c.pos.offset(x, dy, z);
            if p == s.feet()
                || !solid(w, p.down())
                || ![p, p.up()].iter().all(|q| {
                    w.block(*q)
                        .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
                })
            {
                continue;
            }
            let feet = p.center().sub(Vec3::new(0., 0.5, 0.));
            if aim(w, c, feet, feet.add(Vec3::new(0., 1.62, 0.)), reach).is_some() {
                goals.push(Goal::Block(p))
            }
        }
    }
    goals
}

impl Builder {
    fn reach(s: &Snapshot) -> f64 {
        if s.block_reach > 0. {
            s.block_reach.min(6.)
        } else {
            4.5
        }
    }

    /// A portal repair may skip its staircase only if every missing cell
    /// already has a visible supporting face from this exact stance.
    pub(crate) fn directly_reachable(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let reach = Self::reach(s);
        self.cells.iter().filter(|c| !c.matches()).all(|c| {
            !c.needs_break() && aim(w, c, s.pos, s.eye(), reach).is_some()
        })
    }

    pub fn start(tool: &str, a: &Json, s: &Snapshot, w: &dyn BlockView) -> Result<Self, String> {
        if tool != "baritone.build" || !s.in_world || s.dead {
            return Err("expected baritone.build in a live world".into());
        }
        let rows = a
            .get("cells")
            .and_then(Json::as_array)
            .filter(|v| (1..=64).contains(&v.len()))
            .ok_or("expected 1..64 cells")?;
        let seconds = if a.get("timeoutSeconds").is_some() {
            integer(a, "timeoutSeconds", 1, 600)?
        } else {
            120
        };
        let mut cells = Vec::new();
        let mut seen = BTreeSet::new();
        for row in rows {
            let pos = BlockPos::new(
                integer(row, "x", -29999984, 29999984)?,
                integer(row, "y", w.min_y(), w.max_y() - 1)?,
                integer(row, "z", -29999984, 29999984)?,
            );
            if !seen.insert(pos) {
                return Err(format!("duplicate cell {:?}", pos.arr()));
            }
            let want = material(row.s("block").ok_or("missing block")?)?;
            let replace = row
                .get("replace")
                .map(|v| {
                    // Low wild vegetation is only valid as the explicitly
                    // named old state. It is not a material we can build with.
                    let id = normalize(v.as_str().unwrap_or(""));
                    match id.as_str() {
                        "minecraft:short_grass" | "minecraft:fern" | "minecraft:dead_bush" => {
                            Ok(id)
                        }
                        _ => material(&id),
                    }
                })
                .transpose()?;
            let original =
                observed(w, pos).ok_or_else(|| format!("unloaded cell {:?}", pos.arr()))?;
            if original != want
                && original != "minecraft:air"
                && (replace.as_ref() != Some(&original) || !safe_break(w, pos))
            {
                return Err(format!(
                    "occupied or unsafe cell {:?}: {original}",
                    pos.arr()
                ));
            }
            cells.push(Cell {
                pos,
                want,
                observed: Some(original.clone()),
                original,
                removed: false,
                placed: false,
                click: None,
            });
        }
        cells.sort_by_key(|c| c.pos.y);
        let mut b = Self {
            cells,
            dimension: s.dimension.clone(),
            deadline: s.millis.saturating_add(seconds as u64 * 1000),
            target: None,
            pending: None,
            missed_face: None,
            settled_at: None,
            nav: Navigator::default(),
            phase: "ready",
            reason: None,
            materials: Json::obj(),
        };
        if !b.stock(s) {
            b.stop("missing_materials");
        } else {
            // Flood from existing neighbours. A disconnected floating component
            // must be rejected before even the first supported cell is changed.
            let mut anchored: BTreeSet<_> = b
                .cells
                .iter()
                .filter(|c| c.matches() || supports(w, c.pos).next().is_some())
                .map(|c| c.pos)
                .collect();
            while anchored.len() < b.cells.len() {
                let before = anchored.len();
                for c in &b.cells {
                    if FACES
                        .iter()
                        .any(|[x, y, z]| anchored.contains(&c.pos.offset(*x, *y, *z)))
                    {
                        anchored.insert(c.pos);
                    }
                }
                if anchored.len() == before {
                    b.stop("no_support");
                    break;
                }
            }
        }
        Ok(b)
    }

    fn stock(&mut self, s: &Snapshot) -> bool {
        let mut need = BTreeMap::new();
        for c in &self.cells {
            if !c.matches() {
                *need.entry(&c.want).or_insert(0u32) += 1;
            }
        }
        self.materials = Json::obj();
        let mut ready = true;
        for (id, n) in need {
            let available = s.count(id);
            let required = if s.creative { 1 } else { n };
            ready &= available >= required;
            self.materials.set(
                id,
                Json::obj()
                    .with("remaining", n)
                    .with("available", available)
                    .with("missing", required.saturating_sub(available)),
            );
        }
        ready
    }

    pub fn finished(&self) -> bool {
        self.reason.is_some() || self.phase == "completed"
    }
    fn stop(&mut self, why: &'static str) -> Controls {
        self.nav.stop();
        self.phase = "failed";
        self.reason = Some(why);
        Controls::idle()
    }

    pub(crate) fn visual_target(&self) -> (&Navigator, Option<BlockPos>) {
        (&self.nav, self.target.and_then(|i| self.cells.get(i)).map(|c| c.pos))
    }

    pub fn status(&self) -> Json {
        let cells = self
            .cells
            .iter()
            .map(|c| {
                Json::obj()
                    .with("pos", c.pos.arr())
                    .with("block", &c.want)
                    .with("original", &c.original)
                    .with("observed", c.observed.clone())
                    .with("breakConfirmed", c.removed)
                    .with("placementConfirmed", c.placed)
                    .with("clickedSupport", c.click.map(|a| a.support.arr()))
                    .with("clickedFace", c.click.map(|a| a.face))
                    .with("clickedTick", c.click.map(|a| a.tick))
                    .with("clickedFrom", c.click.map(|a| a.stance.arr()))
                    .with("beforeCount", c.click.map(|a| a.before))
                    .with(
                        "verified",
                        c.matches() && (c.placed || c.original == c.want),
                    )
            })
            .collect::<Vec<_>>();
        let receipt = match &self.pending {
            Some(Pending::Place {
                receipt,
                clicked,
                carried,
                elapsed,
            }) => Json::obj()
                .with("clickedTick", *clicked)
                .with("elapsedTicks", *elapsed)
                .with("serverBlockSeen", receipt.block_seen)
                .with("before", receipt.item_count)
                .with("carried", *carried),
            _ => Json::Null,
        };
        Json::obj()
            .with("receipt", receipt)
            .with("tool", "baritone.build")
            .with("phase", self.phase)
            .with("finished", self.finished())
            .with("completed", self.phase == "completed")
            .with("reason", self.reason)
            .with("cells", cells)
            .with("target", self.target.map(|i| self.cells[i].pos.arr()))
            .with("materials", self.materials.clone())
            .with("navigation", self.nav.status())
    }

    pub fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Controls {
        if self.finished() {
            return Controls::idle();
        }
        if !s.in_world || s.dead || s.dimension != self.dimension {
            return self.stop("world_changed");
        }
        if s.millis >= self.deadline {
            return self.stop("timeout");
        }
        for c in &mut self.cells {
            c.observed = observed(w, c.pos);
            if c.observed.is_none() {
                return self.stop("unloaded");
            }
        }

        // Never retry a click on the strength of a predicted world change.
        // Updates and inventory changes may arrive on different ticks.
        if matches!(self.pending, Some(Pending::Break { .. })) && !self.stock(s) {
            return self.stop("missing_materials");
        }
        if let Some(pending) = &mut self.pending {
            let i = self.target.unwrap();
            let c = &mut self.cells[i];
            match pending {
                Pending::Place {
                    receipt: r,
                    clicked,
                    carried,
                    elapsed,
                } => {
                    r.observe(s);
                    *carried = s.count(&r.block);
                    *elapsed = s.tick.saturating_sub(*clicked);
                    if !r.confirmed(s) || !c.matches() {
                        // A pickup can mask the debit permanently. Never claim
                        // this cell or retry the click. End the request so its
                        // owner can survey the actual site and the remaining kit.
                        if *elapsed >= 40 {
                            let reason = if !r.block_seen {
                                "placement_update_missing"
                            } else if !c.matches() {
                                "placement_changed"
                            } else {
                                "placement_inventory_mismatch"
                            };
                            return self.stop(reason);
                        }
                        return Controls::idle();
                    }
                    c.placed = true;
                }
                Pending::Break { air_seen } => {
                    if let Some((_, state)) =
                        s.block_updates.iter().rev().find(|(p, _)| *p == c.pos)
                    {
                        let block = crate::blocks::classify(state);
                        *air_seen = block.is_air();
                        if !*air_seen && normalize(&block.id) != c.original {
                            return self.stop("target_changed");
                        }
                    }
                    if !*air_seen || c.observed.as_deref() != Some("minecraft:air") {
                        if *air_seen || !c.needs_break() {
                            return Controls::idle();
                        }
                        if c.observed.as_ref() != Some(&c.original)
                            || !safe_break(w, c.pos)
                            || c.pos == s.feet().down()
                        {
                            return self.stop("unsafe_break");
                        }
                        if s.screen_open || !interact::reachable(s, c.pos) {
                            return Controls::idle();
                        }
                        return interact::break_block(s, w, c.pos);
                    }
                    c.removed = true;
                }
            }
            self.pending = None;
            self.target = None;
        }

        for c in &self.cells {
            if c.matches() {
                if !c.placed && c.original != c.want {
                    return self.stop("unconfirmed_change");
                }
            } else if c.placed
                || c.original == c.want
                || (c.removed && c.needs_break())
                || (!c.removed && c.observed.as_ref() != Some(&c.original))
            {
                return self.stop("target_changed");
            }
        }
        if !self.stock(s) {
            return self.stop("missing_materials");
        }
        if s.screen_open || s.menu.is_some() {
            return Controls::idle();
        }
        if self.target.is_none() {
            if self.cells.iter().all(Cell::matches) {
                self.phase = "completed";
                return Controls::idle();
            }
            // Defer floating cells until their neighbours are in place.
            self.target = self
                .cells
                .iter()
                .position(|c| !c.matches() && supports(w, c.pos).next().is_some());
            if self.target.is_none() {
                return self.stop("no_support");
            }
        }
        let i = self.target.unwrap();
        let c = &self.cells[i];
        let p = c.pos;
        if !c.needs_break()
            && s.entities.iter().any(|e| {
                e.alive && e.short_kind() != "item" && e.aabb().intersects(&Aabb::block(p))
            })
        {
            return self.stop("target_obstructed");
        }
        let reach = Self::reach(s);
        // A block shape or a delayed crouch can disagree with the estimated
        // ray. Relocate instead of repeating an unconfirmed pick indefinitely.
        let relocate = self
            .missed_face
            .is_some_and(|(index, feet, misses)| index == i && feet == s.feet() && misses >= 12);
        let Some(a) = aim(w, c, s.pos, s.eye(), reach).filter(|_| !relocate) else {
            if matches!(self.nav.state, NavState::Failed(_)) {
                return self.stop("unreachable");
            }
            if !self.nav.active() {
                let goals = viewpoints(w, c, s, reach);
                if goals.is_empty() {
                    return self.stop("no_viewpoint");
                }
                self.nav.start(
                    Goal::Any(goals),
                    NavSettings {
                        allow_break: false,
                        allow_place: false,
                        allow_parkour: false,
                        max_nodes: 6000,
                        max_fruitless_replans: 3,
                        ..Default::default()
                    },
                );
            }
            self.phase = "navigating";
            return self.nav.tick(s, w);
        };
        self.nav.stop();
        if c.needs_break() {
            if !safe_break(w, p) {
                return self.stop("unsafe_break");
            }
            self.phase = "breaking";
            let controls = interact::break_block(s, w, p);
            if controls.attack_hold {
                self.pending = Some(Pending::Break { air_seen: false });
            }
            return controls;
        }
        self.phase = "placing";
        match interact::hold_item(s, &c.want) {
            Ok(Some(input)) => return input,
            Err(_) => return self.stop("missing_materials"),
            Ok(None) => {}
        }
        let mut input = Controls {
            active: true,
            sneak: true,
            ..Controls::idle()
        };
        if matches!(s.crosshair,Some(Crosshair::Block{pos,face}) if pos==a.support && face==a.face)
        {
            // Loose drops from clearing headroom may arrive just after
            // the first support. Wait out the ordinary pickup delay once
            // per stance and set of nearby drops, not once per block.
            if !s.creative {
                let mut drops: Vec<_> = s
                    .entities
                    .iter()
                    .filter(|e| {
                        e.alive && e.short_kind() == "item" && e.pos.distance_sqr(s.pos) <= 12.25
                    })
                    .map(|e| e.id)
                    .take(32)
                    .collect();
                drops.sort_unstable();
                if drops.is_empty() {
                    self.settled_at = None;
                } else {
                    let feet = s.feet();
                    if self.settled_at.as_ref().is_none_or(|(q, ids, _)| {
                        *q != feet || drops.iter().any(|id| !ids.contains(id))
                    }) {
                        self.settled_at = Some((feet, drops, s.tick));
                    }
                    if self
                        .settled_at
                        .as_ref()
                        .is_some_and(|(_, _, start)| s.tick.saturating_sub(*start) < 12)
                    {
                        self.phase = "settling_drops";
                        return input;
                    }
                }
            }
            // Bind the observed face to this exact authorized gap on the
            // dispatch tick. A click is separate from a confirmed receipt.
            let [dx, dy, dz] = a.face;
            if a.support.offset(dx, dy, dz) != p || !solid(w, a.support)
                || !w.block(p).is_some_and(|b| b.is_air())
            {
                return self.stop("target_changed");
            }
            input.use_click = true;
            self.missed_face = None;
            let receipt = Receipt::begin(s, p, &c.want);
            self.cells[i].click = Some(PlacementClick {
                support: a.support,
                face: a.face,
                tick: s.tick,
                stance: s.feet(),
                before: receipt.item_count,
            });
            self.pending = Some(Pending::Place {
                clicked: s.tick,
                carried: receipt.item_count,
                elapsed: 0,
                receipt,
            });
            self.phase = "confirming";
        } else {
            let n = match self.missed_face {
                Some((index, feet, n)) if index == i && feet == s.feet() => n.saturating_add(1),
                _ => 1,
            };
            self.missed_face = Some((i, s.feet(), n));
            let (yaw, pitch) = look_angles(s.eye(), a.at);
            input.yaw = Some(yaw);
            input.pitch = Some(pitch);
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn sim() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(11, "minecraft:cobblestone", 3);
        sim
    }
    fn cell(x: i32, y: i32) -> Json {
        Json::obj()
            .with("x", x)
            .with("y", y)
            .with("z", 0)
            .with("block", "cobblestone")
    }
    fn start(sim: &Sim, cells: Vec<Json>) -> Result<Builder, String> {
        Builder::start(
            "baritone.build",
            &Json::obj().with("cells", cells),
            &sim.snapshot(),
            &sim.world,
        )
    }

    #[test]
    fn repairs_navigates_and_extends_from_a_side() {
        let mut sim = sim();
        sim.world.set(BlockPos::new(8, 64, 0), "minecraft:dirt");
        sim.world
            .set(BlockPos::new(9, 64, 0), "minecraft:cobblestone");
        let mut b = start(
            &sim,
            vec![
                cell(7, 65),
                cell(8, 65),
                cell(8, 64).with("replace", "dirt"),
                cell(9, 64),
            ],
        )
        .unwrap();
        let mut updates = vec![];
        for _ in 0..400 {
            let mut s = sim.snapshot();
            s.block_updates = std::mem::take(&mut updates);
            let input = b.tick(&s, &sim.world);
            if b.finished() {
                break;
            }
            let before = (sim.broken, sim.placed);
            sim.apply(&input);
            if before != (sim.broken, sim.placed) {
                let p = b.cells[b.target.unwrap()].pos;
                updates.push((p, sim.world.state(p)));
            }
        }
        assert_eq!(b.phase, "completed", "{}", b.status().to_string());
        assert_eq!((sim.broken, sim.placed), (1, 3));
        assert!(b.cells.iter().all(Cell::matches));
        assert!(b.cells[0].removed && b.cells[0].placed);
        assert!(!b.cells[1].placed);
    }

    #[test]
    fn repair_click_requires_current_support_and_the_exact_authorized_face() {
        let mut sim = sim();
        sim.give(0, "cobblestone", 2);
        let mut s = sim.snapshot();
        s.selected = 0;
        let support = BlockPos::new(2, 63, 0);
        let plan = || start(&sim, vec![cell(2, 64)]).unwrap();
        let mut b = plan();
        s.crosshair = Some(Crosshair::Block { pos: support, face: [1, 0, 0] });
        assert!(!b.tick(&s, &sim.world).use_click && b.cells[0].click.is_none());
        s.crosshair = Some(Crosshair::Block { pos: support, face: [0, 1, 0] });
        let mut lost = sim.world.clone();
        lost.set(support, "air");
        assert!(!b.tick(&s, &lost).use_click && b.cells[0].click.is_none());
        let mut b = plan();
        assert!(b.tick(&s, &sim.world).use_click);
        let report = b.status();
        let gap = &report.get("cells").unwrap().as_array().unwrap()[0];
        assert_eq!(gap.get("clickedSupport"), Some(&Json::from(support.arr())));
        assert_eq!(gap.get("clickedFace"), Some(&Json::from([0i32, 1, 0])));
        assert_eq!(gap.i("clickedTick"), Some(s.tick as i64));
        assert_eq!(gap.b("placementConfirmed"), Some(false));
    }

    #[test]
    fn predicted_placement_needs_server_update_and_inventory_delta() {
        let mut sim = sim();
        let p = BlockPos::new(2, 64, 0);
        let mut b = start(&sim, vec![cell(2, 64)]).unwrap();
        for _ in 0..10 {
            let input = b.tick(&sim.snapshot(), &sim.world);
            sim.apply(&input);
            if input.use_click {
                break;
            }
        }
        assert_eq!(sim.placed, 1);
        assert!(!b.tick(&sim.snapshot(), &sim.world).use_click);
        assert!(!b.finished());
        let mut s = sim.snapshot();
        s.block_updates.push((p, sim.world.state(p)));
        s.inventory[s.selected as usize].as_mut().unwrap().count += 1;
        b.tick(&s, &sim.world);
        assert!(!b.finished());
        b.tick(&sim.snapshot(), &sim.world);
        assert_eq!(b.phase, "completed");
    }

    #[test]
    fn nearby_ceiling_drops_settle_once_before_taking_inventory_baseline() {
        let mut sim = sim();
        // Collinear supports at +2 and +3 occlude the second pick, forcing
        // navigation to a new stance where a second delay is intentional.
        // Both opposite supports are reachable from the same stance.
        let feet = sim.pos.block();
        let mut b = start(&sim, vec![cell(2, 64), cell(-2, 64)]).unwrap();
        let mut waiting = 0;
        let mut first = None;
        let mut updates = vec![];
        let mut clicks = vec![];
        for _ in 0..80 {
            let mut s = sim.snapshot();
            assert_eq!(s.feet(), feet);
            s.entities.push(crate::snapshot::EntityInfo {
                alive: true,
                id: 158,
                kind: "item".into(),
                pos: s.pos.add(Vec3::new(0., 2.24, 0.)),
                ..Default::default()
            });
            s.block_updates = std::mem::take(&mut updates);
            let input = b.tick(&s, &sim.world);
            if b.phase == "settling_drops" {
                waiting += 1;
                first.get_or_insert(s.tick);
                assert!(!input.use_click);
            }
            if input.use_click {
                clicks.push(s.tick);
                let pos = b.cells[b.target.unwrap()].pos;
                updates.push((pos, "minecraft:cobblestone".into()));
            }
            sim.apply(&input);
            if b.finished() {
                break;
            }
        }
        assert_eq!(b.phase, "completed");
        assert_eq!(clicks.len(), 2);
        assert_eq!(waiting, 12);
        assert!(clicks[0] >= first.unwrap() + 12);
        assert!(clicks[1] - clicks[0] < 12);
    }

    #[test]
    fn ambiguous_second_support_stops_then_a_new_plan_preserves_the_actual_frame() {
        for received in [false, true] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            sim.give(0, "obsidian", 10);
            sim.give(1, "cobblestone", 48);
            sim.give(2, "flint_and_steel", 1);
            let (tool, args) = crate::portal::next(&sim.snapshot(), &sim.world).unwrap();
            let mut b = Builder::start(&tool, &args, &sim.snapshot(), &sim.world).unwrap();
            let mut updates = vec![];
            let mut clicked = vec![];
            for _ in 0..120 {
                let mut s = sim.snapshot();
                s.block_updates = std::mem::take(&mut updates);
                let input = b.tick(&s, &sim.world);
                if input.use_click {
                    let p = b.cells[b.target.unwrap()].pos;
                    clicked.push(p);
                    if received || clicked.len() == 1 {
                        updates.push((p, "minecraft:cobblestone".into()));
                    }
                }
                sim.apply(&input);
                if input.use_click && clicked.len() == 2 && received {
                    // One matching roof drop exactly replaces the debit.
                    sim.inventory[1].as_mut().unwrap().count += 1;
                }
                if b.finished() {
                    break;
                }
            }
            assert_eq!(sim.placed, 2);
            assert_eq!(clicked.len(), 2);
            assert_eq!(
                b.reason,
                Some(if received {
                    "placement_inventory_mismatch"
                } else {
                    "placement_update_missing"
                })
            );
            assert!(b.cells[0].placed && !b.cells[1].placed);
            let status = b.status();
            let receipt = status.get("receipt").unwrap();
            assert_eq!(receipt.i("before"), Some(47));
            assert_eq!(receipt.i("elapsedTicks"), Some(40));
            assert_eq!(receipt.b("serverBlockSeen"), Some(received));
            assert!(!b.tick(&sim.snapshot(), &sim.world).use_click);
            let (tool, args) = crate::portal::next(&sim.snapshot(), &sim.world).unwrap();
            let resumed = Builder::start(&tool, &args, &sim.snapshot(), &sim.world).unwrap();
            assert_eq!(resumed.cells.len(), b.cells.len() - 2);
            assert!(resumed.cells.iter().all(|c| !clicked.contains(&c.pos)));
        }
    }

    #[test]
    fn disconnected_blueprint_and_unloaded_targets_stop_before_input() {
        let mut sim = sim();
        let b = start(&sim, vec![cell(1, 64), cell(4, 67), cell(5, 67)]).unwrap();
        assert_eq!(b.reason, Some("no_support"));
        let mut b = start(&sim, vec![cell(1, 64), cell(4, 64)]).unwrap();
        sim.world.limit = 3;
        assert!(!b.tick(&sim.snapshot(), &sim.world).active);
        assert_eq!(b.reason, Some("unloaded"));
    }

    #[test]
    fn predicted_air_cannot_authorize_placement() {
        let mut sim = sim();
        let p = BlockPos::new(2, 64, 0);
        sim.world.set(p, "minecraft:dirt");
        let mut b = start(&sim, vec![cell(2, 64).with("replace", "dirt")]).unwrap();
        for _ in 0..100 {
            let input = b.tick(&sim.snapshot(), &sim.world);
            sim.apply(&input);
            if sim.broken > 0 {
                break;
            }
        }
        assert_eq!(sim.broken, 1);
        for _ in 0..4 {
            assert!(!b.tick(&sim.snapshot(), &sim.world).active);
        }
        assert!(!b.cells[0].removed);
        let mut s = sim.snapshot();
        s.block_updates.push((p, "minecraft:air".into()));
        b.tick(&s, &sim.world);
        assert!(b.cells[0].removed);
    }

    #[test]
    fn preflight_and_changed_cells_fail_closed() {
        let mut sim = sim();
        sim.world.limit = 10;
        for rows in [
            vec![cell(11, 64)],
            vec![cell(2, 64), cell(2, 64)],
            vec![cell(2, 64).with("x", 1.5)],
            vec![cell(2, 64).with("block", "bucket")],
        ] {
            assert!(start(&sim, rows).is_err());
        }
        let mut b = start(&sim, (1..=4).map(|x| cell(x, 64)).collect()).unwrap();
        assert_eq!(b.reason, Some("missing_materials"));
        assert!(!b.tick(&sim.snapshot(), &sim.world).active);
        let mut b = start(&sim, vec![cell(2, 64).with("replace", "dirt")]).unwrap();
        sim.world.set(BlockPos::new(2, 64, 0), "minecraft:dirt");
        assert!(!b.tick(&sim.snapshot(), &sim.world).active);
        assert_eq!(b.reason, Some("target_changed"));
        assert!(start(&sim, vec![cell(2, 64)]).is_err());
        sim.world.set(BlockPos::new(2, 64, 0), "minecraft:chest");
        assert!(start(&sim, vec![cell(2, 64).with("replace", "chest")]).is_err());
    }

    #[test]
    fn crouched_builder_aims_around_a_corner_that_the_sampled_ray_misses() {
        let mut sim = sim();
        sim.world.ground = 156;
        let neighbor = BlockPos::new(-37, 156, 1);
        sim.world.set(neighbor, "cobblestone");
        sim.pos = Vec3::new(-34.85710997046005, 156., 0.8436717713082874);
        let mut s = sim.snapshot();
        s.eye_height = 1.2699999809265;
        let target = BlockPos::new(-37, 156, 2);
        let b = start(
            &sim,
            vec![
                Json::obj()
                    .with("x", target.x)
                    .with("y", target.y)
                    .with("z", target.z)
                    .with("block", "cobblestone"),
            ],
        );
        let center = target.bottom_center();
        assert!(crate::combat::line_of_sight(&sim.world, s.eye(), center));
        assert!(!interact::clear_pick_in_reach(
            &sim.world,
            s.eye(),
            target.down(),
            center,
            4.5
        ));
        let a = aim(&sim.world, &b.unwrap().cells[0], s.pos, s.eye(), 4.5).unwrap();
        assert_eq!(a.support, target.down());
        assert_eq!(a.face, [0, 1, 0]);
        assert_ne!(a.at, center);
        let dir = a.at.sub(s.eye()).normalize();
        assert!(Aabb::block(neighbor).ray_hit(s.eye(), dir).is_none());
    }

    #[test]
    fn an_unconfirmed_face_relocates_without_clicking_or_editing_terrain() {
        let mut sim = sim();
        sim.give(0, "cobblestone", 4);
        let mut b = start(&sim, vec![cell(2, 64)]).unwrap();
        for t in 0..13 {
            let mut s = sim.snapshot();
            s.tick = t;
            s.millis = t * 50;
            s.crosshair = None;
            let c = b.tick(&s, &sim.world);
            assert!(!c.use_click && !c.attack_hold && !c.attack_click);
        }
        assert_eq!(b.phase, "navigating");
        assert!(b.pending.is_none());
    }

    #[test]
    fn crouch_can_pick_a_lower_neighbor_from_the_completed_wall() {
        let mut sim = sim();
        sim.world.ground = 158;
        sim.world.set(BlockPos::new(-37, 158, 0), "cobblestone");
        sim.pos = Vec3::new(-36.76210581870149, 159., 0.7689243725280857);
        let target = BlockPos::new(-37, 158, -1);
        let b = start(
            &sim,
            vec![
                Json::obj()
                    .with("x", target.x)
                    .with("y", target.y)
                    .with("z", target.z)
                    .with("block", "cobblestone"),
            ],
        )
        .unwrap();
        for height in [1.62, 1.27] {
            let eye = sim.pos.add(Vec3::new(0., height, 0.));
            let pick = aim(&sim.world, &b.cells[0], sim.pos, eye, 4.5).unwrap();
            assert_eq!(pick.support, target.down());
            assert_eq!(pick.face, [0, 1, 0]);
            assert!(interact::clear_pick_in_reach(
                &sim.world,
                eye,
                pick.support,
                pick.at,
                4.5
            ));
            if height < 1.5 {
                assert!(pick.at.z < target.center().z)
            }
        }
    }

    #[test]
    fn vegetation_requires_exact_replacement_and_is_never_a_building_block() {
        let mut sim = sim();
        let p = BlockPos::new(2, 64, 0);
        for name in ["short_grass", "fern", "dead_bush"] {
            sim.world.set(p, name);
            assert!(start(&sim, vec![cell(2, 64)]).is_err());
            assert!(start(&sim, vec![cell(2, 64).with("replace", "dirt")]).is_err());
            assert!(start(&sim, vec![cell(2, 64).with("replace", name)]).is_ok());
            assert!(start(&sim, vec![cell(2, 64).with("block", name)]).is_err());
            sim.world.set(p.offset(0, 0, -1), "lava");
            assert!(start(&sim, vec![cell(2, 64).with("replace", name)]).is_err());
            sim.world.set(p.offset(0, 0, -1), "air");
        }
    }
}
