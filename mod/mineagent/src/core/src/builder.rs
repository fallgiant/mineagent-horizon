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

struct Cell {
    pos: BlockPos,
    want: String,
    original: String,
    observed: Option<String>,
    removed: bool,
    placed: bool,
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
    Break { air_seen: bool },
    Place(Receipt),
}

pub struct Builder {
    cells: Vec<Cell>,
    dimension: String,
    deadline: u64,
    target: Option<usize>,
    pending: Option<Pending>,
    missed_face: Option<(usize, BlockPos, u8)>,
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
                    .with(
                        "verified",
                        c.matches() && (c.placed || c.original == c.want),
                    )
            })
            .collect::<Vec<_>>();
        Json::obj()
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
                Pending::Place(r) => {
                    r.observe(s);
                    if !r.confirmed(s) || !c.matches() {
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
        let reach = if s.block_reach > 0. {
            s.block_reach.min(6.)
        } else {
            4.5
        };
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
            input.use_click = true;
            self.missed_face = None;
            self.pending = Some(Pending::Place(Receipt::begin(s, p, &c.want)));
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
