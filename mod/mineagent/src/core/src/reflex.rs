//! Environmental survival reflexes that pre-empt every other controller: lava, fire,
//! suffocation, drowning and fall clutches. Each reflex owns the inputs only while the hazard
//! lasts and reports when it starts and stalls (`survival_started`, `survival_stalled`).

use crate::blocks::{BlockView, Fluid};
use crate::geom::{BlockPos, Vec3, look_angles, yaw_of};
use crate::inventory;
use crate::json::Json;
use crate::snapshot::{Controls, Snapshot};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hazard {
    Lava,
    Fire,
    Suffocation,
    Doorway,
    Drowning,
    Falling,
}

impl Hazard {
    pub fn name(self) -> &'static str {
        match self {
            Hazard::Lava => "lava",
            Hazard::Fire => "fire",
            Hazard::Suffocation => "suffocation",
            Hazard::Doorway => "doorway",
            Hazard::Drowning => "drowning",
            Hazard::Falling => "falling",
        }
    }
}

struct Pour {
    pos: BlockPos,
    dimension: String,
    slot: usize,
    tick: u64,
    pickup: Option<u64>,
}

#[derive(Default)]
pub struct Reflexes {
    pub enabled: bool,
    pub active: Option<Hazard>,
    started_ms: u64,
    stalled_reported: bool,
    target: Option<BlockPos>,
    /// A water source we placed (clutch / extinguish) to pick back up.
    placed_water: Option<Pour>,
    /// Keep the landing column while a placed slime block is still bouncing us.
    slime: Option<(BlockPos, String, u64)>,
    progress: Option<(Vec3, i32)>,
    door_attempt: Option<(BlockPos, u64)>,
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
        if world.block(head).is_some_and(|b| b.full() && !b.passable()
            && !b.id.ends_with("_door") && b.fluid == crate::blocks::Fluid::None) && !s.creative {
            return Some(Hazard::Suffocation);
        }
        if !s.on_ground
            && !s.in_water
            && !s.gliding
            && !s.creative
            && s.vehicle.is_none()
            && s.vel.y < -0.5
            && (s.fall_distance > 3.0 || s.vel.y < -0.85)
            && clutch_item(s).is_some()
        {
            return Some(Hazard::Falling);
        }
        if self.active == Some(Hazard::Lava) && !s.on_ground && !s.in_water && world.block(s.feet().down()).is_some_and(|b| b.is_lava()) {
            return Some(Hazard::Lava);
        }
        if self.lava_bank(s, world).is_some() {
            return Some(Hazard::Lava);
        }
        if s.on_fire && !s.in_water {
            return Some(Hazard::Fire);
        }
        let low_air = s.max_air > 0 && s.air < s.max_air * 2 / 5;
        // Keep surfacing until air is full, not just above the threshold: a bot bobbing at the
        // threshold never refills (the fleet's air loop).
        // In Horizon the swimmer briefly rises entirely above the surface.
        // Releasing jump at that instant makes the player sink again at half air.
        let recovering = self.active == Some(Hazard::Drowning)
            && s.air < s.max_air
            && (s.in_water || s.eye_in_water || (!s.on_ground && world.block(s.feet().down()).is_some_and(|b| b.is_water())));
        if (s.eye_in_water && low_air) || recovering {
            return Some(Hazard::Drowning);
        }
        if self.door_attempt.is_none_or(|(p,t)| p != s.feet() || s.tick < t || s.tick-t < 12)
            && door_exit(s, world).is_some()
        {
            return Some(Hazard::Doorway);
        }
        None
    }

    // Water can push us back over newly cooled lava or lift us a block
    // above the exit. Never re-run the nearest-cell search in this phase.
    fn lava_bank(&self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        let p = self.placed_water.as_ref()?;
        let bank = p.pos;
        if self.active != Some(Hazard::Lava)
            || self.target != Some(bank)
            || !safe_cell(w, bank)
            || near_lava(w, bank)
            || !crate::combat::line_of_sight(w, Vec3::new(s.pos.x, bank.y as f64 + 0.5, s.pos.z), bank.center())
        {
            return None;
        }
        let water = w.block(bank).is_some_and(|b| b.is_water());
        let bucket = s.item(p.slot).map(|i| i.short());
        if !water && bucket == Some("water_bucket") && s.tick.saturating_sub(p.tick) >= 4
            && (p.pickup.is_none() || (s.feet() == bank && s.on_ground && !s.in_water))
        {
            return None;
        }
        Some(bank)
    }

    /// Returns the inputs when a hazard is being handled.
    pub fn tick(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<Controls> {
        if !self.enabled || s.dead || !s.in_world {
            self.active = None;
            self.target = None;
            self.slime = None;
            self.placed_water = None;
            return None;
        }
        if self.placed_water.as_ref().is_some_and(|p| {
            if p.dimension != s.dimension || s.tick < p.tick || p.pos.dist_sqr(s.feet()) > 36 {
                return true;
            }
            // A swimmer can spend the entire clutch timeout clearing a
            // one-block lip. Keep a short recovery window on the original
            // bank only while the source and empty bucket are observable.
            // Never extend a stale claim on unrelated water.
            let age = s.tick - p.tick;
            age > 60 && (age > 100 || self.lava_bank(s, world) != Some(p.pos)
                || !s.item(p.slot).is_some_and(|i| i.short() == "bucket")
                || !water_source(world, p.pos))
        }) {
            self.placed_water = None;
        }
        if self.slime.as_ref().is_some_and(|(pos, dim, tick)| {
            *dim != s.dimension || s.tick < *tick || s.tick - tick > 200 || pos.x != s.feet().x || pos.z != s.feet().z
        }) {
            self.slime = None;
        }
        if self.door_attempt.is_some_and(|(p,t)| p!=s.feet() || s.tick<t
            || world.block(p).is_some_and(|b| b.passable()))
        {
            self.door_attempt=None;
        }
        let hazard = self.detect(s, world);
        if hazard != self.active {
            self.target = None;
            self.progress = Some((s.pos, s.air));
            if let Some(h) = hazard {
                self.started_ms = s.millis;
                self.stalled_reported = false;
                self.handled += 1;
                self.events.push(("survival_started".into(), Json::obj().with("hazard", h.name()).with("health", s.health).with("air", s.air)));
            } else if let Some(prev) = self.active {
                if prev == Hazard::Drowning && s.max_air > 0 && s.air >= s.max_air {
                    self.refills += 1;
                }
                self.events.push(("survival_ended".into(), Json::obj().with("hazard", prev.name()).with("health", s.health)));
            }
            self.active = hazard;
        }
        let Some(hazard) = hazard else {
            return self.settle_slime(s, world).or_else(|| self.recover_water(s, world));
        };
        // Refilling, rising or closing on the bank are progress. A fire's normal
        // burn time on dry land isn't a failed escape.
        if self.progress.is_some_and(|(pos, air)| match hazard {
            Hazard::Drowning => s.air > air || s.pos.y > pos.y + 0.5,
            Hazard::Falling => s.pos.y < pos.y - 0.5,
            _ => self.target.is_some_and(|t| s.pos.distance(t.bottom_center()) + 0.4 < pos.distance(t.bottom_center())),
        }) {
            self.progress = Some((s.pos, s.air));
            self.started_ms = s.millis;
        }
        if !self.stalled_reported
            && s.millis.saturating_sub(self.started_ms) > 8000
            && !(hazard == Hazard::Fire && safe_cell(world, s.feet()) && water_slot(s).is_none() && self.target.is_none())
        {
            self.stalled_reported = true;
            self.events.push(("survival_stalled".into(), Json::obj().with("hazard", hazard.name()).with("health", s.health).with("air", s.air)));
        }
        let mut c = Controls { active: true, ..Controls::idle() };
        match hazard {
            Hazard::Lava => {
                if let Some(bank) = self.lava_bank(s, world) {
                    let to = bank.bottom_center().sub(s.pos);
                    let distance = to.horizontal_length();
                    c.yaw = Some(yaw_of(to));
                    c.pitch = Some(0.0);
                    c.jump = s.in_lava || to.y > 0.1 || (s.in_water && !s.on_ground && distance > 0.65 && to.y > -0.1);
                    if distance > 0.24 {
                        c.forward = 1.0;
                        c.sprint = distance > 0.8;
                    } else if s.feet() == bank && !s.in_lava
                        && let Some(pickup) = self.recover_water(s, world)
                    {
                        return Some(pickup);
                    }
                    return Some(c);
                }
                // Do not choose a cave under the pool. Keep swimming even when
                // there is no loaded bank in search range.
                let start = s.feet();
                let bank = self.escape_to(
                    s,
                    world,
                    &mut c,
                    |w, p| {
                        p.y >= start.y
                            && safe_cell(w, p)
                            && !near_lava(w, p)
                            && crate::combat::line_of_sight(w, Vec3::new(s.pos.x, p.y as f64 + 0.5, s.pos.z), p.center())
                    },
                    6,
                );
                // Keep sprint held through the transition out of the fluid.
                c.sprint = bank && c.forward > 0.0;
                c.jump = true;
                // Over a shallow pool with no bank, jump clear of the source
                // before placing a disposable block against the submerged floor.
                let below = start.down();
                if !bank
                    && world.block(below).is_some_and(|b| b.is_lava())
                    && s.pos.y >= start.y as f64
                    && s.eye().y - below.y as f64 <= reach(s)
                    && solid_support(world, below.down())
                    && let Some(slot) = (0..9).find(|i| s.item(*i).is_some_and(|it| inventory::is_throwaway(&it.id)))
                {
                    equip(s, slot, &mut c);
                    c.pitch = Some(90.0);
                    c.use_click = slot == s.selected as usize && !s.screen_open;
                } else if let Some(slot) = water_slot(s).filter(|i| *i < 9) {
                    c.select = Some(slot as u8);
                    // Jump alone can settle just below the fluid climb probe
                    // at a one-block lip. Pour onto the verified dry bank so
                    // water reaches us while we continue swimming toward it.
                    if let Some(p) = self.target
                        && s.in_lava && p.y == start.y + 1
                        && (p.bottom_center().sub(s.pos).horizontal_length() <= 1.35
                            || shallow_approach(world, start, p))
                        && s.eye().y > p.y as f64
                        && pour_floor(world, p)
                        && s.eye().distance(p.bottom_center()) <= reach(s)
                    {
                        let (yaw,pitch) = look_angles(s.eye(),p.bottom_center());
                        if matches!(s.crosshair,Some(crate::snapshot::Crosshair::Block{pos,face:[0,1,0]}) if pos==p.down()) {
                            self.pour(s,slot,p,&mut c);
                        }
                        c.yaw=Some(yaw);
                        c.pitch=Some(pitch);
                    }
                }
            }
            Hazard::Fire => {
                // Stop on the bank before pouring. Never replace the lava under
                // our body with a solid block or chase water back through lava.
                if s.on_ground
                    && pour_floor(world, s.feet())
                    && let Some(slot) = water_slot(s)
                {
                    self.pour(s, slot, s.feet(), &mut c);
                } else if !self.escape_to(
                    s,
                    world,
                    &mut c,
                    |w, p| w.block(p).is_some_and(|b| b.is_water()) && !near_lava(w, p) && crate::combat::line_of_sight(w, s.eye(), p.center()),
                    5,
                ) && !safe_cell(world, s.feet())
                {
                    self.escape_to(s, world, &mut c, |w, p| safe_cell(w, p) && !near_lava(w, p), 4);
                }
            }
            Hazard::Doorway => {
                let exit = door_exit(s,world)?;
                self.door_attempt.get_or_insert((s.feet(),s.tick));
                self.target = Some(exit);
                c.yaw = Some(yaw_of(exit.bottom_center().sub(s.pos)));
                c.forward = 1.;
                c.sneak = true;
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
                let slot = clutch_item(s)?;
                let water = s.item(slot)?.short() == "water_bucket";
                // Arm early, including the inventory swap and screen close on
                // long drops. Sneaking lowers the eyes, but cancels slime bounce.
                equip(s, slot, &mut c);
                c.pitch = Some(90.0);
                c.sneak = water;
                if let Some(pos) = landing_cell(s, world, water) {
                    let support = world.block(pos.down())?;
                    let clearance = if water { 0.0 } else { 1.0 };
                    if support.is_water() || support.id == "slime_block" {
                        c.sneak = false;
                    } else if s.pos.y >= pos.y as f64 + clearance && pour_floor(world, pos) {
                        let Some(face) = clutch_face(s, world, pos) else { return Some(c) };
                        if water {
                            self.pour(s, slot, pos, &mut c);
                        } else if slot == s.selected as usize && !s.screen_open {
                            c.use_click = true;
                            if s.item(slot)?.short() == "slime_block" {
                                self.slime = Some((pos, s.dimension.clone(), s.tick));
                            }
                        }
                        if face.x != s.pos.x || face.z != s.pos.z {
                            let (yaw, pitch) = look_angles(s.eye(), face);
                            c.yaw = Some(yaw);
                            c.pitch = Some(pitch);
                        }
                    }
                }
            }
        }
        Some(c)
    }

    fn settle_slime(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let (pos, _, _) = self.slime.as_ref()?;
        // Sneak cancels all impact protection. Wait for a small, slow descent
        // right above the pad, even if a larger bounce briefly reports ground.
        let gap = s.pos.y - (pos.y + 1) as f64;
        if !(0.0..=0.35).contains(&gap) || !(-0.35..=0.0).contains(&s.vel.y)
            || s.fall_distance > 1.0 || !w.block(*pos).is_some_and(|b| b.id == "slime_block")
        {
            return None;
        }
        if s.on_ground && gap < 0.001 {
            self.slime = None;
        }
        Some(Controls { active: true, sneak: true, ..Controls::idle() })
    }

    fn pour(&mut self, s: &Snapshot, slot: usize, pos: BlockPos, c: &mut Controls) {
        equip(s, slot, c);
        c.pitch = Some(90.0);
        // The feed is copied after client_tick_pre. A repeat click on the
        // following tick could use the now-empty bucket before we land.
        if slot != s.selected as usize
            || s.screen_open
            || s.creative
            || s.eye().y - pos.y as f64 > reach(s)
            || self.placed_water.as_ref().is_some_and(|p| s.tick - p.tick < 3)
        {
            return;
        }
        c.use_click = true;
        self.placed_water = Some(Pour { pos, dimension: s.dimension.clone(), slot, tick: s.tick, pickup: None });
    }

    fn recover_water(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let p = self.placed_water.as_mut()?;
        let age = s.tick - p.tick;
        if age < 8 || !s.on_ground || s.on_fire || s.eye_in_water || s.creative || s.screen_open {
            return None;
        }
        // Require both halves of the placement, including a real source, not
        // a waterlogged block or flowing water. A missed pickup can be retried.
        let source = water_source(w, p.pos);
        // Block updates and the inventory feed can arrive on different ticks.
        // Keep the bounded claim through an incomplete placement snapshot.
        let held = s.item(p.slot).map(|i| i.short());
        if !source || held != Some("bucket") {
            if p.pickup.is_some() && (!source || held == Some("water_bucket")) {
                self.placed_water = None;
            }
            return None;
        }
        let point = p.pos.center();
        // Empty buckets pick the first source along the ray, including lava.
        let delta = point.sub(s.eye());
        let steps = (delta.length() * 16.0).ceil() as i32;
        if delta.length() > reach(s)
            || (0..steps).any(|n| {
                let q = s.eye().add(delta.scale(n as f64 / steps as f64)).block();
                q != p.pos && w.block(q).is_none_or(|b| !b.is_air() && !matches!(b.fluid, Fluid::Water { source: false, .. }))
            })
            || p.pickup.is_some_and(|t| s.tick - t < 5)
        {
            return None;
        }
        let mut c = Controls { active: true, ..Controls::idle() };
        equip(s, p.slot, &mut c);
        let (yaw, pitch) = look_angles(s.eye(), point);
        c.yaw = Some(yaw);
        c.pitch = Some(pitch);
        if p.slot == s.selected as usize {
            p.pickup = Some(s.tick);
            c.use_click = true;
        }
        Some(c)
    }

    /// Walk (and jump) toward the nearest cell satisfying `good`; false when none is found.
    fn escape_to(
        &mut self,
        s: &Snapshot,
        world: &dyn BlockView,
        c: &mut Controls,
        good: impl Fn(&dyn BlockView, BlockPos) -> bool,
        radius: i32,
    ) -> bool {
        let start = s.feet();
        if self.target.is_none_or(|t| !good(world, t) || t.dist_sqr(start) > (radius * radius * 2) as i64 || good(world, start) && t == start) {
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

// Coast without movement input. A solid pad catches us one block sooner
// than the floor. Check higher ledges first, including corner-only contact.
fn landing_cell(s: &Snapshot, w: &dyn BlockView, water: bool) -> Option<BlockPos> {
    let mut at = s.pos;
    let mut before = at;
    let mut vel = s.vel;
    for d in 0..=5 {
        let y = s.feet().y - d;
        let top = (y + 1) as f64;
        let impact = if water { top } else { top + 1.0 };
        while at.y > impact {
            before = at;
            at = at.add(vel);
            vel = Vec3::new(vel.x * 0.91, (vel.y - 0.08) * 0.98, vel.z * 0.91);
        }
        // Vertical collision precedes horizontal movement. Water can also
        // catch the player at the end of the move, unlike a solid pad.
        let moved = at.x != before.x || at.z != before.z;
        for point in (water && moved).then_some(at).into_iter().chain([before]) {
            let mut edge = None;
            // Prefer the centre when several blocks support the 0.6-wide player.
            let centre = BlockPos::new(point.x.floor() as i32, y, point.z.floor() as i32);
            for x in (point.x - 0.299).floor() as i32..=(point.x + 0.299).floor() as i32 {
                for z in (point.z - 0.299).floor() as i32..=(point.z + 0.299).floor() as i32 {
                    let floor = BlockPos::new(x, y, z);
                    if w.block(floor)?.is_air() {
                        continue;
                    }
                    if floor == centre {
                        return Some(floor.up());
                    }
                    edge.get_or_insert(floor.up());
                }
            }
            if edge.is_some() {
                return edge;
            }
        }
    }
    None
}

// Aim just inside the top face to keep diagonal placements within reach.
// Reject intervening cells, including unknown terrain and partial blocks.
fn clutch_face(s: &Snapshot, w: &dyn BlockView, pos: BlockPos) -> Option<Vec3> {
    let eye = s.eye();
    let mut face = pos.bottom_center();
    if s.feet().x == pos.x && s.feet().z == pos.z {
        face.x = eye.x;
        face.z = eye.z;
    } else {
        face.x = eye.x.clamp(face.x - 0.35, face.x + 0.35);
        face.z = eye.z.clamp(face.z - 0.35, face.z + 0.35);
    }
    let delta = face.sub(eye);
    let distance = delta.length();
    if distance > reach(s) {
        return None;
    }
    let steps = (distance * 16.0).ceil() as i32;
    (0..steps).all(|i| {
        let p = eye.add(delta.scale(i as f64 / steps as f64)).block();
        w.block(p).is_some_and(|b| b.is_air())
    }).then_some(face)
}

fn reach(s: &Snapshot) -> f64 {
    if s.block_reach > 0.0 { s.block_reach } else { 4.5 }
}

fn water_source(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }))
}

fn water_slot(s: &Snapshot) -> Option<usize> {
    if s.dimension.ends_with("the_nether") {
        return None;
    }
    inventory::find(s, |i| i.short() == "water_bucket")
}

fn clutch_item(s: &Snapshot) -> Option<usize> {
    let water = water_slot(s);
    if water.is_some_and(|i| i < 9) {
        return water;
    }
    // Only use impact-absorbing blocks. Ordinary blocks don't reset a fall.
    ["slime_block", "hay_block", "honey_block"]
        .into_iter()
        .find_map(|id| (0..9).find(|i| s.item(*i).is_some_and(|it| it.short() == id)))
        .or(water)
}

fn equip(s: &Snapshot, slot: usize, c: &mut Controls) {
    if slot != s.selected as usize {
        (c.select, c.inventory) = inventory::hold(s, slot, inventory::staging_slot(s));
    }
}

// Start the flow one cell before reaching the lip. Aiming and waiting for
// crosshair confirmation also cost ticks. Extend the normal close-range
// pour only across a straight, open lane over supported shallow lava, so a
// falling stream, a deeper pool or a low ceiling keeps the close approach.
fn shallow_approach(w: &dyn BlockView, start: BlockPos, bank: BlockPos) -> bool {
    let dx = bank.x - start.x;
    let dz = bank.z - start.z;
    if bank.y != start.y + 1 || !matches!((dx.abs(), dz.abs()), (2, 0) | (0, 2)) {
        return false;
    }
    [start, start.offset(dx / 2, 0, dz / 2)].into_iter().all(|p| {
        w.block(p).is_some_and(|b| matches!(b.fluid, Fluid::Lava { source: true }))
            && solid_support(w, p.down())
            && [p.up(), p.up().up()].into_iter().all(|q| w.block(q).is_some_and(|b| b.is_air()))
    })
}

fn pour_floor(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.is_air()) && solid_support(w, p.down())
}

fn solid_support(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.full() && b.standable() && b.fluid == Fluid::None && !b.avoid_break && !b.id.ends_with("_stairs") && !b.id.ends_with("_slab")
    })
}

// A door panel closes on one side of a cell, not across the whole
// player's head. Its facing points into the remaining free space.
// Never swing a tool or force a step toward the solid panel.
fn door_exit(s:&Snapshot, w:&dyn BlockView) -> Option<BlockPos> {
    let p = s.feet();
    if !s.on_ground || s.in_water || s.creative || s.screen_open || s.menu.is_some()
        || s.vehicle.is_some() || s.eye().block()!=p.up() { return None; }
    let door = w.block(p)?;
    if !door.id.ends_with("_door") || door.passable() || w.block(p.up())?.id!=door.id {
        return None;
    }
    let state = w.state_string(p)?;
    let (dx,dz) = match state.split(['[',',',']']).find_map(|f| f.trim().strip_prefix("facing="))? {
        "east" => (1,0), "west" => (-1,0), "north" => (0,-1), "south" => (0,1), _ => return None,
    };
    let out = p.offset(dx,0,dz);
    let floor = w.block(out.down())?;
    (floor.full() && floor.standable() && !floor.dangerous && !floor.falls
        && floor.fluid == Fluid::None && !near_lava(w,out)
        && [out,out.up()].into_iter().all(|q|w.block(q).is_some_and(|b|
            b.passable() && !b.dangerous && b.fluid==Fluid::None))
        && !s.entities.iter().any(|e|e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
            && e.pos.distance_sqr(out.center()) < 16.)).then_some(out)
}

fn safe_cell(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.passable()) && w.block(p.up()).is_some_and(|b| b.passable()) && w.block(p.down()).is_some_and(|b| b.standable())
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
    fn closing_door_steps_off_panel_without_mining_and_releases_on_stall() {
        for (face,x,z) in [("north",0,-1),("east",1,0),("south",0,1),("west",-1,0)] {
            let mut w = GridWorld::flat();
            let mut s = Sim::new(w.clone(),Vec3::new(0.5,64.,0.5)).snapshot();
            let p = s.feet();
            for (q,half) in [(p,"lower"),(p.up(),"upper")] {
                w.set(q,&format!("iron_door[facing={face},half={half},open=false]"));
            }
            let q = p.offset(x,0,z);
            let mut r = Reflexes::new();
            w.set(q.down(),"air");
            assert!(r.tick(&s,&w).is_none());
            w.set(q.down(),"stone");
            let c = r.tick(&s,&w).unwrap();
            assert_eq!(r.active,Some(Hazard::Doorway));
            assert_eq!(r.target,Some(q));
            assert!(c.forward>0. && !c.attack_hold && !c.attack_click && !c.use_click);
            s.tick += 12;
            assert!(r.tick(&s,&w).is_none() && r.active.is_none());
        }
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
        for y in 124..132 {
            w.set(BlockPos::new(-37, y, 6), "minecraft:water");
        }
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

    fn fall_snapshot(height: f64, item: &str) -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0 + height, 0.5));
        sim.give(0, item, 1);
        let mut s = sim.snapshot();
        s.on_ground = false;
        s.vel.y = -1.5;
        s.fall_distance = 15.0;
        (s, sim.world)
    }

    #[test]
    fn moving_clutch_aims_at_the_projected_source_and_tracks_it() {
        let (mut s, w) = fall_snapshot(2.5, "water_bucket");
        s.pos.x = 0.85;
        s.vel.x = 0.28;
        let mut r = Reflexes::new();
        let c = r.tick(&s, &w).unwrap();
        assert!(c.use_click && c.pitch.unwrap() < 90.0);
        let source = BlockPos::new(1, 64, 0);
        assert_eq!(r.placed_water.as_ref().unwrap().pos, source);
        let ray = crate::geom::view_vector(c.yaw.unwrap(), c.pitch.unwrap());
        let hit = s.eye().add(ray.scale((64.0 - s.eye().y) / ray.y));
        assert_eq!(hit.block().x, source.x);
        assert_eq!(hit.block().z, source.z);
    }

    #[test]
    fn corner_contact_catches_the_higher_ledge_but_a_clean_miss_does_not() {
        let (mut s, mut w) = fall_snapshot(2.5, "water_bucket");
        w.set(BlockPos::new(-1, 64, -1), "stone");
        for (offset, expected) in [(0.22, BlockPos::new(-1, 65, -1)), (0.31, BlockPos::new(0, 64, 0))] {
            s.pos.x = offset;
            s.pos.z = offset;
            let mut r = Reflexes::new();
            assert!(r.tick(&s, &w).unwrap().use_click);
            assert_eq!(r.placed_water.unwrap().pos, expected);
        }
    }

    #[test]
    fn diagonal_clutch_requires_clear_ray_and_full_reach() {
        let (mut s, mut w) = fall_snapshot(2.5, "water_bucket");
        s.vel.x = 0.4;
        s.block_reach = s.eye().y - 64.0;
        let mut r = Reflexes::new();
        assert!(!r.tick(&s, &w).unwrap().use_click);
        s.block_reach = 4.5;
        w.set(BlockPos::new(0, 67, 0), "oak_slab");
        assert!(!r.tick(&s, &w).unwrap().use_click);
        assert!(r.placed_water.is_none());
    }

    #[test]
    fn first_reachable_tick_for_both_drops() {
        for h in [20.0, 30.0] {
            let (mut s, w) = fall_snapshot(h, "water_bucket");
            s.selected = 5;
            let mut r = Reflexes::new();
            let mut vy = 0.0;
            let mut clicks = vec![];
            while s.pos.y > 64.0 {
                s.fall_distance = (64.0 + h - s.pos.y) as f32;
                if let Some(c) = r.tick(&s, &w) {
                    if let Some(slot) = c.select {
                        s.selected = slot;
                    }
                    if c.use_click {
                        assert_eq!(s.selected, 0);
                        assert_eq!(c.pitch, Some(90.0));
                        assert!(s.eye().y <= 68.5 && s.eye().y - s.vel.y > 68.5);
                        clicks.push(s.pos.y);
                    }
                }
                // Horizon's feed samples velocity before this tick's move;
                // leave the bucket feed stale for the rest of the drop.
                s.pos.y += vy;
                s.vel.y = vy;
                vy = (vy - 0.08) * 0.98;
                s.tick += 1;
            }
            assert_eq!(clicks.len(), 1, "{h}: {clicks:?}");
        }
    }

    #[test]
    fn recover_confirmed_source_while_wet_and_retry_only_after_delay() {
        let (mut s, mut w) = fall_snapshot(1.48, "water_bucket");
        let mut r = Reflexes::new();
        assert!(r.tick(&s, &w).unwrap().use_click);
        s.pos.y = 64.0;
        s.vel.y = 0.0;
        s.in_water = true;
        w.set(s.feet(), "water[level=0]");
        s.inventory[0] = Some(crate::snapshot::Item::new("bucket", 1));
        s.tick = 10;
        assert!(r.tick(&s, &w).is_none());
        s.on_ground = true;
        assert!(r.tick(&s, &w).unwrap().use_click);
        s.tick += 1;
        assert!(r.tick(&s, &w).is_none());
        s.tick += 5;
        assert!(r.tick(&s, &w).unwrap().use_click);
        w.set(s.feet(), "air");
        s.tick += 5;
        assert!(r.tick(&s, &w).is_none() && r.placed_water.is_none());
    }

    #[test]
    fn pickup_waits_for_both_placement_updates_in_either_order() {
        for source_first in [false, true] {
            let (mut s, mut w) = fall_snapshot(3.22, "water_bucket");
            s.eye_height = 1.27;
            let mut r = Reflexes::new();
            assert!(r.tick(&s, &w).unwrap().use_click);
            s.pos.y = 64.0;
            s.on_ground = true;
            s.vel.y = -0.01;
            s.tick += 8;
            let empty = Some(crate::snapshot::Item::new("bucket", 1));
            if source_first {
                w.set(s.feet(), "water[level=0]");
            } else {
                s.inventory[0] = empty.clone();
            }
            assert!(r.tick(&s, &w).is_none());
            s.tick += 3;
            s.in_water = true;
            w.set(s.feet(), "water[level=0]");
            s.inventory[0] = empty;
            assert!(r.tick(&s, &w).unwrap().use_click);
        }
    }

    #[test]
    fn no_pickup_of_unowned_or_obstructed_sources() {
        for block in ["air", "water[level=2]", "oak_slab[waterlogged=true]", "lava", "water"] {
            let (mut s, mut w) = fall_snapshot(2.0, "water_bucket");
            let mut r = Reflexes::new();
            assert!(r.tick(&s, &w).unwrap().use_click);
            s.pos.y = 64.0;
            w.set(s.feet(), block);
            s.pos.x = 2.5;
            w.set(BlockPos::new(1, 65, 0), "water");
            w.set(BlockPos::new(1, 64, 0), "water");
            s.tick = 10;
            s.on_ground = true;
            s.inventory[0] = Some(crate::snapshot::Item::new("bucket", 1));
            assert!(r.tick(&s, &w).is_none(), "{block}");
        }
    }

    #[test]
    fn shallow_pool_aims_from_center_and_pours_only_after_confirmed_bank_hit() {
        let (mut s, mut w) = fall_snapshot(-1., "water_bucket");
        s.vel = Vec3::ZERO;
        s.fall_distance = 0.;
        s.in_lava = true;
        for x in -1..=1 {
            for z in -1..=1 {
                w.set(BlockPos::new(x, 63, z), "lava[level=0]");
            }
        }
        let mut r = Reflexes::new();
        let aim = r.tick(&s, &w).unwrap();
        let bank = r.target.unwrap();
        assert_eq!(bank.bottom_center().sub(s.pos).horizontal_length(), 2.);
        assert!(aim.pitch.unwrap() > 0. && !aim.use_click && aim.jump && aim.sprint);
        s.crosshair = Some(crate::snapshot::Crosshair::Block { pos: bank.down(), face: [0, 1, 0] });
        s.tick += 1;
        s.block_reach = 1.9;
        assert!(!r.tick(&s, &w).unwrap().use_click);
        s.block_reach = 4.5;
        s.tick += 1;
        let pour = r.tick(&s, &w).unwrap();
        assert!(pour.use_click && pour.sprint && pour.forward > 0. && pour.jump);
        assert_eq!(r.placed_water.as_ref().unwrap().pos, bank);
        s.tick += 1;
        assert!(!r.tick(&s, &w).unwrap().use_click);
    }

    #[test]
    fn early_bank_pour_requires_a_clear_supported_shallow_lane() {
        let start = BlockPos::new(0, 63, 0);
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut w = GridWorld::flat();
            let mid = start.offset(dx, 0, dz);
            let bank = start.offset(2 * dx, 1, 2 * dz);
            w.set(start, "lava[level=0]");
            w.set(mid, "lava[level=0]");
            assert!(shallow_approach(&w, start, bank));
            assert!(!shallow_approach(&w, start, start.offset(1, 1, 1)));
            w.set(mid.up().up(), "stone");
            assert!(!shallow_approach(&w, start, bank));
            w.set(mid.up().up(), "air");
            w.set(mid, "lava[level=2]");
            assert!(!shallow_approach(&w, start, bank));
            w.set(mid, "lava[level=0]");
            w.set(mid.down(), "lava[level=0]");
            assert!(!shallow_approach(&w, start, bank));
        }
    }

    #[test]
    fn shallow_lava_lip_pours_over_bank_then_swims_and_recovers_source() {
        let (mut s, mut w) = fall_snapshot(0., "water_bucket");
        // Stalled live position relative to the pool: 0.30 from the wall,
        // feet 0.587 below the bank. The collision jump never triggered.
        s.pos = Vec3::new(1.7, 63.413046797, 0.5);
        s.vel = Vec3::new(0., -0.04, 0.);
        s.fall_distance = 0.;
        s.in_lava = true;
        for x in -1..=1 {
            for z in -1..=1 {
                w.set(BlockPos::new(x,63,z),"lava");
            }
        }
        let bank=BlockPos::new(2,64,0);
        let mut r=Reflexes::new();
        let aim=r.tick(&s,&w).unwrap();
        assert_eq!(r.target,Some(bank));
        assert!(aim.pitch.unwrap()>0. && !aim.use_click && aim.jump && aim.forward>0.);
        s.crosshair=Some(crate::snapshot::Crosshair::Block{pos:bank.down(),face:[-1,0,0]});
        assert!(!r.tick(&s,&w).unwrap().use_click);
        s.crosshair=Some(crate::snapshot::Crosshair::Block{pos:bank.down(),face:[0,1,0]});
        let pour=r.tick(&s,&w).unwrap();
        assert!(pour.use_click && pour.jump && pour.sprint && pour.forward>0.);
        assert!(pour.pitch.unwrap()<90.);
        s.tick+=1;
        assert!(!r.tick(&s,&w).unwrap().use_click);
        s.inventory[0]=Some(crate::snapshot::Item::new("bucket",1));
        w.set(bank,"water[level=0]");
        s.in_lava=false;
        s.in_water=true;
        s.pos.y=64.05;
        s.tick+=5;
        let swim=r.tick(&s,&w).unwrap();
        assert!(swim.jump && swim.forward>0. && !swim.use_click);
        // The jump lifts our feet above bank level. An unconstrained
        // nearest-cell search would discard the exit at this point.
        s.pos.y=65.05;
        s.tick+=2;
        s.in_water=false;
        let air=r.tick(&s,&w).unwrap();
        assert!(air.forward>0. && !air.jump && !air.use_click);
        assert_eq!(r.target,Some(bank));
        s.pos=Vec3::new(1.5,64.,1.1);
        s.in_water=true;
        s.on_ground=true;
        s.tick+=4;
        w.set(s.feet().down(),"obsidian");
        let pushed=r.tick(&s,&w).unwrap();
        assert!(pushed.forward>0. && !pushed.use_click);
        assert_eq!(r.target,Some(bank));
        s.pos=bank.bottom_center();
        s.tick+=8;
        let pickup=r.tick(&s,&w).unwrap();
        assert!(pickup.use_click && !pickup.jump);
        assert_eq!(r.active,Some(Hazard::Lava));
        s.inventory[0]=Some(crate::snapshot::Item::new("water_bucket",1));
        w.set(bank,"air");
        s.tick+=1;
        assert!(r.tick(&s,&w).is_some());
        s.in_water=false;
        s.tick+=1;
        assert!(r.tick(&s,&w).is_none());
        assert_eq!(r.active,None);
    }

    #[test]
    fn slow_bank_crossing_keeps_ownership_until_grounded() {
        let (mut s, mut w) = fall_snapshot(0., "bucket");
        let bank = s.feet();
        let mut r = Reflexes::new();
        r.active = Some(Hazard::Lava);
        r.target = Some(bank);
        r.placed_water = Some(Pour { pos: bank, dimension: s.dimension.clone(), slot: 0, tick: 1, pickup: None });
        w.set(bank, "water[level=0]");
        s.in_water = true;
        s.fall_distance = 0.;
        s.vel.y = -0.01;
        s.pos.x -= 0.75;
        for tick in 60..=68 {
            s.tick = tick;
            let c = r.tick(&s, &w).unwrap();
            assert!(c.forward > 0. && !c.use_click);
            assert_eq!(r.target, Some(bank));
        }
        // Matching the final offset in both failed FleetLab runs.
        s.pos = bank.bottom_center().add(Vec3::new(0.03022, 0., 0.00913));
        s.on_ground = true;
        s.tick = 69;
        assert!(r.tick(&s, &w).unwrap().use_click);
        s.tick += 1;
        assert!(!r.tick(&s, &w).unwrap().use_click);
        s.inventory[0] = Some(crate::snapshot::Item::new("water_bucket", 1));
        w.set(bank, "air");
        s.in_water = false;
        s.tick += 1;
        assert!(r.tick(&s, &w).is_none());
        assert!(r.active.is_none() && r.placed_water.is_none());
    }

    #[test]
    fn extra_bank_time_requires_a_live_source_bucket_and_matching_target() {
        for (age, id, item, matching) in [
            (101, "water[level=0]", "bucket", true),
            (61, "water[level=3]", "bucket", true),
            (61, "water[level=0]", "water_bucket", true),
            (61, "water[level=0]", "bucket", false),
        ] {
            let (mut s, mut w) = fall_snapshot(0., item);
            let bank = s.feet();
            let mut r = Reflexes::new();
            r.active = Some(Hazard::Lava);
            r.target = matching.then_some(bank);
            r.placed_water = Some(Pour { pos: bank, dimension: s.dimension.clone(), slot: 0, tick: 0, pickup: None });
            w.set(bank, id);
            s.in_water = true;
            s.on_ground = true;
            s.tick = age;
            assert!(r.tick(&s, &w).is_none());
            assert!(r.placed_water.is_none());
        }
    }

    #[test]
    fn lava_lip_keeps_swimming_without_water_in_nether() {
        let (mut s,mut w)=fall_snapshot(0.,"water_bucket");
        s.dimension="minecraft:the_nether".into();
        s.pos=Vec3::new(0.7,63.4,0.5);
        s.in_lava=true;
        w.set(s.feet(),"lava");
        s.crosshair=Some(crate::snapshot::Crosshair::Block{pos:BlockPos::new(1,63,0),face:[0,1,0]});
        let c=Reflexes::new().tick(&s,&w).unwrap();
        assert!(c.jump && c.forward>0. && !c.use_click);
    }

    #[test]
    fn lava_prepares_bucket_but_pours_only_on_bank() {
        let (mut s, mut w) = fall_snapshot(0.0, "water_bucket");
        s.in_lava = true;
        s.on_fire = true;
        s.on_ground = true;
        s.selected = 4;
        w.set(s.feet(), "lava");
        let mut r = Reflexes::new();
        let c = r.tick(&s, &w).unwrap();
        assert!(c.jump && c.sprint && c.forward > 0.0 && !c.use_click && c.select == Some(0));
        s.pos.x = 2.5;
        s.selected = 0;
        s.in_lava = false;
        assert!(r.tick(&s, &w).unwrap().use_click);
    }

    #[test]
    fn swim_when_surrounded_and_do_not_report_progress_as_a_stall() {
        let (mut s, mut w) = fall_snapshot(0.0, "water_bucket");
        w.limit = 0;
        w.set(s.feet(), "lava");
        s.in_lava = true;
        let mut r = Reflexes::new();
        assert!(r.tick(&s, &w).unwrap().jump);
        s.in_lava = false;
        s.on_fire = true;
        s.on_ground = true;
        s.inventory[0] = None;
        w.set(s.feet(), "air");
        r.tick(&s, &w);
        s.millis = 9000;
        r.tick(&s, &w);
        assert!(!r.stalled_reported);
        s.on_fire = false;
        s.in_water = true;
        s.eye_in_water = true;
        s.air = 50;
        r.tick(&s, &w);
        s.millis += 9000;
        s.air = 100;
        r.tick(&s, &w);
        assert!(!r.stalled_reported);
        s.millis += 9000;
        r.tick(&s, &w);
        assert!(r.stalled_reported);
    }

    #[test]
    fn lava_bailout_waits_until_clear_of_block() {
        let (mut s, mut w) = fall_snapshot(0.2, "cobblestone");
        w.limit = 0;
        w.set(s.feet(), "lava");
        s.in_lava = true;
        s.vel.y = 0.1;
        let mut r = Reflexes::new();
        assert!(!r.tick(&s, &w).unwrap().use_click);
        s.pos.y = 65.1;
        s.in_lava = false;
        let c = r.tick(&s, &w).unwrap();
        assert!(c.jump && c.use_click && c.pitch == Some(90.0));
    }

    #[test]
    fn settle_only_a_low_rebound_over_our_slime_pad() {
        let (mut s, mut w) = fall_snapshot(2.68, "slime_block");
        let mut r = Reflexes::new();
        let c = r.tick(&s, &w).unwrap();
        assert!(c.use_click && !c.sneak);
        s.inventory[0] = None;
        w.set(BlockPos::new(0, 64, 0), "slime_block");
        s.pos.y = 65.09;
        assert!(r.tick(&s, &w).is_none());
        s.pos.y = 65.0;
        s.on_ground = true;
        s.vel.y = 1.4;
        s.fall_distance = 0.0;
        assert!(r.tick(&s, &w).is_none());
        s.tick += 100;
        s.on_ground = false;
        s.pos.y = 65.09;
        s.vel.y = -0.17;
        s.fall_distance = 0.1;
        assert!(r.tick(&s, &w).unwrap().sneak);
        s.pos.y = 65.0;
        s.on_ground = true;
        s.vel.y = -0.08;
        assert!(r.tick(&s, &w).unwrap().sneak);
        assert!(r.tick(&s, &w).is_none());
    }

    #[test]
    fn alternate_clutch_needs_free_space_and_never_sneaks_on_slime() {
        for item in ["slime_block", "hay_block", "honey_block"] {
            let (mut s, w) = fall_snapshot(1.48, item);
            let mut r = Reflexes::new();
            let c = r.tick(&s, &w).unwrap();
            assert!(c.use_click && !c.sneak);
            s.pos.y = 64.8;
            assert!(!r.tick(&s, &w).unwrap().use_click);
        }
        let (mut s, mut w) = fall_snapshot(1.48, "water_bucket");
        let mut r = Reflexes::new();
        s.dimension = "minecraft:the_nether".into();
        assert!(r.tick(&s, &w).is_none());
        s.dimension = "minecraft:overworld".into();
        for floor in ["slime_block", "water", "lava", "oak_stairs", "chest"] {
            w.set(BlockPos::new(0, 63, 0), floor);
            let c = r.tick(&s, &w).unwrap();
            assert!(!c.use_click && (floor != "slime_block" || !c.sneak));
        }
    }
}
