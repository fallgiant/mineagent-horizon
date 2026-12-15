//! Environmental survival reflexes that pre-empt every other controller: lava, fire,
//! suffocation, drowning and fall clutches. Each reflex owns the inputs only while the hazard
//! lasts and reports when it starts and stalls (`survival_started`, `survival_stalled`).

use crate::blocks::BlockView;
use crate::geom::{look_angles, yaw_of, BlockPos, Vec3};
use crate::inventory;
use crate::json::Json;
use crate::snapshot::{Controls, Snapshot};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hazard {
    Lava,
    Fire,
    Suffocation,
    Drowning,
    Falling,
}

impl Hazard {
    pub fn name(self) -> &'static str {
        match self {
            Hazard::Lava => "lava",
            Hazard::Fire => "fire",
            Hazard::Suffocation => "suffocation",
            Hazard::Drowning => "drowning",
            Hazard::Falling => "falling",
        }
    }
}

#[derive(Default)]
pub struct Reflexes {
    pub enabled: bool,
    pub active: Option<Hazard>,
    started_ms: u64,
    stalled_reported: bool,
    target: Option<BlockPos>,
    /// A water source we placed (clutch / extinguish) to pick back up.
    placed_water: Option<(BlockPos, u64)>,
    pub events: Vec<(String, Json)>,
    pub handled: u64,
    /// Air-refill loop guard (fleet 2026-12-15): surfacing repeatedly at one work face.
    pub refills: u32,
}

impl Reflexes {
    pub fn new() -> Self {
        Reflexes { enabled: true, ..Default::default() }
    }

    pub fn status(&self) -> Json {
        Json::obj()
            .with("enabled", self.enabled)
            .with("hazard", self.active.map(Hazard::name))
            .with("target", self.target.map(|t| Json::from(t.arr())))
            .with("handled", self.handled)
            .with("airRefills", self.refills)
    }

    fn detect(&self, s: &Snapshot, world: &dyn BlockView) -> Option<Hazard> {
        if s.in_lava || world.block(s.feet()).is_some_and(|b| b.is_lava()) {
            return Some(Hazard::Lava);
        }
        let head = s.eye().block();
        if world.block(head).is_some_and(|b| b.full() && !b.passable() && b.fluid == crate::blocks::Fluid::None) && !s.creative {
            return Some(Hazard::Suffocation);
        }
        if s.on_fire && !s.in_water {
            return Some(Hazard::Fire);
        }
        let low_air = s.max_air > 0 && s.air < s.max_air * 2 / 5;
        // Keep surfacing until air is full, not just above the threshold: a bot bobbing at the
        // threshold never refills (the fleet's air loop).
        // In Horizon the swimmer briefly rises entirely above the surface.
        // Releasing jump at that instant makes the player sink again at half air.
        let recovering = self.active == Some(Hazard::Drowning) && s.air < s.max_air
            && (s.in_water || s.eye_in_water
                || (!s.on_ground && world.block(s.feet().down()).is_some_and(|b| b.is_water())));
        if (s.eye_in_water && low_air) || recovering {
            return Some(Hazard::Drowning);
        }
        if !s.on_ground && !s.in_water && !s.gliding && s.vel.y < -0.6 && s.fall_distance > 4.0 && !s.creative {
            if inventory::find(s, |i| i.short() == "water_bucket").is_some() {
                return Some(Hazard::Falling);
            }
        }
        None
    }

    /// Returns the inputs when a hazard is being handled.
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<Controls> {
        if !self.enabled || s.dead || !s.in_world {
            return None;
        }
        // Pick up clutch water once safely landed.
        if let Some((pos, at)) = self.placed_water {
            if s.on_ground && !s.in_water && s.millis - at > 300 && s.millis - at < 4000 {
                if let Some(b) = inventory::find(s, |i| i.short() == "bucket") {
                    let mut c = Controls { active: true, ..Controls::idle() };
                    if b != s.selected as usize {
                        let (sel, ops) = inventory::hold(s, b, inventory::staging_slot(s));
                        c.select = sel;
                        c.inventory = ops;
                    } else {
                        let (yaw, pitch) = look_angles(s.eye(), pos.center());
                        c.yaw = Some(yaw);
                        c.pitch = Some(pitch);
                        c.use_click = true;
                        self.placed_water = None;
                    }
                    return Some(c);
                }
                self.placed_water = None;
            } else if s.millis - at >= 4000 {
                self.placed_water = None;
            }
        }
        let hazard = self.detect(s, world);
        if hazard != self.active {
            if let Some(h) = hazard {
                self.started_ms = s.millis;
                self.stalled_reported = false;
                self.handled += 1;
                self.target = None;
                self.events.push(("survival_started".into(), Json::obj().with("hazard", h.name()).with("health", s.health).with("air", s.air)));
            } else if let Some(prev) = self.active {
                if prev == Hazard::Drowning && s.max_air > 0 && s.air >= s.max_air {
                    self.refills += 1;
                }
                self.events.push(("survival_ended".into(), Json::obj().with("hazard", prev.name()).with("health", s.health)));
            }
            self.active = hazard;
        }
        let hazard = hazard?;
        if !self.stalled_reported && s.millis - self.started_ms > 8000 {
            self.stalled_reported = true;
            self.events.push(("survival_stalled".into(), Json::obj().with("hazard", hazard.name()).with("health", s.health).with("air", s.air)));
        }
        let mut c = Controls { active: true, ..Controls::idle() };
        match hazard {
            Hazard::Lava => {
                self.escape_to(s, world, &mut c, |w, p| safe_cell(w, p) && !near_lava(w, p), 6);
            }
            Hazard::Fire => {
                // Water nearby puts the fire out; otherwise a water bucket at our feet does.
                if !self.escape_to(s, world, &mut c, |w, p| w.block(p).is_some_and(|b| b.is_water()), 6) {
                    if let Some(b) = inventory::find(s, |i| i.short() == "water_bucket") {
                        if s.on_ground {
                            if b != s.selected as usize {
                                let (sel, ops) = inventory::hold(s, b, inventory::staging_slot(s));
                                c.select = sel;
                                c.inventory = ops;
                            } else {
                                c.pitch = Some(90.0);
                                c.use_click = true;
                                self.placed_water = Some((s.feet(), s.millis));
                            }
                        }
                    } else {
                        // Keep moving out of any burning block.
                        self.escape_to(s, world, &mut c, |w, p| safe_cell(w, p) && !w.block(p).is_some_and(|b| b.id.ends_with("fire")), 4);
                    }
                }
            }
            Hazard::Suffocation => {
                let head = s.eye().block();
                if !self.escape_to(s, world, &mut c, safe_cell, 2) {
                    let (yaw, pitch) = look_angles(s.eye(), head.center());
                    c.yaw = Some(yaw);
                    c.pitch = Some(pitch);
                    c.attack_hold = true;
                    if let Some(t) = world.block(head).and_then(|b| inventory::best_tool_for(s, &b)) {
                        if t < 9 {
                            c.select = Some(t as u8);
                        }
                    }
                }
            }
            Hazard::Drowning => {
                // Straight up when open water is above; else the nearest air pocket.
                let up_clear = (1..=12).map(|d| s.eye().block().offset(0, d, 0)).find(|p| world.block(*p).is_none_or(|b| !b.is_water()));
                let direct = up_clear.is_some_and(|p| world.block(p).is_some_and(|b| b.passable()));
                if direct {
                    c.jump = true;
                    c.pitch = Some(-60.0);
                    c.forward = 0.0;
                } else if !self.escape_to(s, world, &mut c, |w, p| w.block(p.up()).is_some_and(|b| b.passable() && !b.is_water()), 10) {
                    // Dig upward toward air.
                    let above = s.eye().block().up();
                    c.pitch = Some(-90.0);
                    c.jump = true;
                    if world.block(above).is_some_and(|b| !b.passable()) {
                        c.attack_hold = true;
                    }
                }
            }
            Hazard::Falling => {
                let ground = (1..=24).map(|d| s.feet().offset(0, -d, 0)).find(|p| world.block(*p).is_some_and(|b| b.standable() || b.is_water()));
                if let Some(g) = ground {
                    if world.block(g).is_some_and(|b| b.is_water()) {
                        return None; // landing in water already
                    }
                    let b = inventory::find(s, |i| i.short() == "water_bucket").unwrap();
                    if b != s.selected as usize {
                        if b < 9 {
                            c.select = Some(b as u8);
                        } else {
                            let (sel, ops) = inventory::hold(s, b, inventory::staging_slot(s));
                            c.select = sel;
                            c.inventory = ops;
                        }
                    }
                    c.pitch = Some(90.0);
                    let height = s.pos.y - (g.y as f64 + 1.0);
                    // Click at the first tick the ground is within block reach: the water must
                    // exist a server tick before landing, and a fast fall covers ~1.8 blocks a
                    // tick, so a lower threshold often lands in the same tick as the click.
                    let reach = if s.block_reach > 0.0 { s.block_reach } else { 4.5 };
                    if height <= reach - s.eye_height - 0.05 && b == s.selected as usize {
                        c.use_click = true;
                        self.placed_water = Some((g.up(), s.millis));
                    }
                }
            }
        }
        Some(c)
    }

    /// Walk (and jump) toward the nearest cell satisfying `good`; false when none is found.
    fn escape_to(&mut self, s: &Snapshot, world: &dyn BlockView, c: &mut Controls, good: impl Fn(&dyn BlockView, BlockPos) -> bool, radius: i32) -> bool {
        let start = s.feet();
        if self.target.is_none_or(|t| t.dist_sqr(start) > (radius * radius * 2) as i64 || good(world, start) && t == start) {
            self.target = nearest(world, start, radius, &good);
        }
        let Some(t) = self.target else { return false };
        let to = t.bottom_center().sub(s.pos);
        if to.horizontal_length() > 0.2 {
            c.yaw = Some(yaw_of(to));
            c.forward = 1.0;
            c.sprint = !s.in_water && !s.in_lava;
        }
        c.pitch = Some(0.0);
        c.jump = s.in_lava || s.in_water || to.y > 0.2;
        true
    }
}

fn safe_cell(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.passable())
        && w.block(p.up()).is_some_and(|b| b.passable())
        && w.block(p.down()).is_some_and(|b| b.standable())
}

/// Lava in the cell, beside it, under it, or over the head (where it would pour in): a pocket
/// right under the pool being escaped is no refuge.
fn near_lava(w: &dyn BlockView, p: BlockPos) -> bool {
    [p, p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1), p.down(), p.up(), p.up().up()]
        .iter()
        .any(|q| w.block(*q).is_some_and(|b| b.is_lava()))
}

/// Breadth-first search over cells the body can pass through (water and lava included, the
/// hazard being what we escape) for the nearest cell satisfying `good`.
fn nearest(w: &dyn BlockView, start: BlockPos, radius: i32, good: &dyn Fn(&dyn BlockView, BlockPos) -> bool) -> Option<BlockPos> {
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(start);
    seen.insert(start);
    while let Some(p) = queue.pop_front() {
        if p != start && good(w, p) {
            return Some(p);
        }
        for n in [p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1), p.up(), p.down()] {
            if (n.x - start.x).abs() > radius || (n.z - start.z).abs() > radius || (n.y - start.y).abs() > radius {
                continue;
            }
            let ok = w.block(n).is_some_and(|b| b.passable() || b.is_lava() || b.is_water());
            if ok && seen.insert(n) {
                queue.push_back(n);
            }
        }
    }
    None
}

/// Returns the eye direction vector expected for a pitch looking straight down (test helper).
pub fn down() -> Vec3 {
    Vec3::new(0.0, -1.0, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn escapes_lava_pool() {
        let mut w = GridWorld::flat();
        for x in -1..=1 {
            for z in -1..=1 {
                w.set(BlockPos::new(x, 63, z), "minecraft:lava[level=0]");
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 63.2, 0.5));
        let mut r = Reflexes::new();
        let mut escaped = false;
        for _ in 0..200 {
            let s = sim.snapshot();
            let c = r.tick(&s, &sim.world);
            sim.apply(&c.unwrap_or_default());
            if !sim.snapshot().in_lava && sim.on_ground && r.active.is_none() {
                escaped = true;
                break;
            }
        }
        assert!(escaped, "pos {:?}", sim.pos);
        assert!(r.events.iter().any(|(e, _)| e == "survival_started"));
    }

    #[test]
    fn surfaces_when_drowning() {
        let mut w = GridWorld::flat();
        for y in 56..70 {
            for x in -3..=3 {
                for z in -3..=3 {
                    w.set(BlockPos::new(x, y, z), if y < 66 { "minecraft:water[level=0]" } else { "minecraft:air" });
                }
            }
        }
        for y in 56..64 {
            w.set(BlockPos::new(0, y - 1, 0), "minecraft:water[level=0]");
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 58.0, 0.5));
        sim.air = 60;
        let mut r = Reflexes::new();
        let (mut max_air, mut min_air) = (0, i32::MAX);
        for _ in 0..600 {
            let s = sim.snapshot();
            let c = r.tick(&s, &sim.world);
            sim.apply(&c.unwrap_or_default());
            max_air = max_air.max(sim.air);
            min_air = min_air.min(sim.air);
        }
        // It surfaces, refills completely (not just past the threshold) and never drowns.
        assert_eq!(max_air, 300, "refilled to full");
        assert!(min_air > 0 && sim.health == 20.0, "min air {min_air}");
    }

    #[test]
    fn mines_out_of_suffocation() {
        let mut w = GridWorld::flat();
        // Encased: stone all round the head and feet.
        for y in 64..67 {
            for x in -1..=1 {
                for z in -1..=1 {
                    if !(x == 0 && z == 0 && y == 64) {
                        w.set(BlockPos::new(x, y, z), "minecraft:stone");
                    }
                }
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:diamond_pickaxe", 1);
        let mut r = Reflexes::new();
        for _ in 0..100 {
            let s = sim.snapshot();
            let c = r.tick(&s, &sim.world);
            sim.apply(&c.unwrap_or_default());
        }
        assert!(sim.broken >= 1, "mined the block at head height");
    }

    #[test]
    fn surface_bob_keeps_refilling_until_full() {
        // Recorded in the Horizon 26.3 FleetLab source-water column.
        let mut w = GridWorld::flat();
        for y in 124..132 { w.set(BlockPos::new(-37, y, 6), "minecraft:water"); }
        let mut reflex = Reflexes::new();
        let mut s = Sim::new(w.clone(), Vec3::new(-36.5, 124.0, 6.5)).snapshot();
        s.on_ground = false;
        for (y, air) in [(124.0, 119), (130.3, 80), (132.05, 120), (132.239, 128), (131.93, 140)] {
            s.pos.y = y;
            s.in_water = y < 132.0;
            s.eye_in_water = y < 130.27;
            s.air = air;
            assert!(reflex.tick(&s, &w).unwrap().jump);
            assert_eq!(reflex.refills, 0);
        }
        s.air = 300;
        assert!(reflex.tick(&s, &w).is_none());
        assert_eq!((reflex.handled, reflex.refills), (1, 1));
    }

}
