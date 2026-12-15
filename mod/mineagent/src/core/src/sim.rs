//! A crude kinematic world for tests: grid blocks, a 0.6×1.8 player box with gravity,
//! jumping, sneaking at edges, swimming, mining by crosshair raycast and block placement.
//! It is not vanilla physics; it checks that controllers produce inputs that make progress.

use crate::blocks::{break_ticks, classify, BlockInfo, BlockView};
use crate::geom::{view_vector, Aabb, BlockPos, Vec3};
use crate::snapshot::{Controls, Crosshair, EntityInfo, InvOp, Item, Snapshot};
use std::collections::HashMap;

#[derive(Clone)]
pub struct GridWorld {
    pub blocks: HashMap<BlockPos, String>,
    /// Stone below this Y, air above (unless listed).
    pub ground: i32,
    /// Columns with |x| or |z| above this are unloaded.
    pub limit: i32,
}

impl GridWorld {
    pub fn flat() -> Self {
        GridWorld { blocks: HashMap::new(), ground: 64, limit: 10_000 }
    }
    pub fn set(&mut self, p: BlockPos, b: &str) {
        self.blocks.insert(p, b.to_string());
    }
    pub fn state(&self, p: BlockPos) -> String {
        match self.blocks.get(&p) {
            Some(s) => s.clone(),
            None if p.y < self.ground => "minecraft:stone".into(),
            None => "minecraft:air".into(),
        }
    }
}

impl BlockView for GridWorld {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if p.x.abs() > self.limit || p.z.abs() > self.limit {
            return None;
        }
        Some(classify(&self.state(p)))
    }
    fn state_string(&self, p: BlockPos) -> Option<String> {
        Some(self.state(p))
    }
}

pub struct Sim {
    pub world: GridWorld,
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub tick: u64,
    pub inventory: Vec<Option<Item>>,
    pub selected: u8,
    pub health: f32,
    pub food: u32,
    pub air: i32,
    pub entities: Vec<EntityInfo>,
    pub broken: u64,
    pub placed: u64,
    mining: Option<(BlockPos, f32)>,
    pub attacks: Vec<(u64, Option<i32>)>,
    pub blocking: bool,
    pub attack_strength_ticks: u32,
    pub chat_out: Vec<String>,
    pub fire_ticks: i32,
}

const W: f64 = 0.3;
const H: f64 = 1.8;

impl Sim {
    pub fn new(world: GridWorld, pos: Vec3) -> Self {
        Sim {
            world,
            pos,
            vel: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            tick: 0,
            inventory: vec![None; 41],
            selected: 0,
            health: 20.0,
            food: 20,
            air: 300,
            entities: Vec::new(),
            broken: 0,
            placed: 0,
            mining: None,
            attacks: Vec::new(),
            blocking: false,
            attack_strength_ticks: 100,
            chat_out: Vec::new(),
            fire_ticks: 0,
        }
    }
    pub fn give(&mut self, index: usize, id: &str, count: u32) {
        self.inventory[index] = Some(Item::new(id, count));
    }

    fn block(&self, p: BlockPos) -> BlockInfo {
        self.world.block(p).unwrap_or_else(|| classify("minecraft:barrier"))
    }

    fn solid_boxes_hit(&self, b: &Aabb) -> bool {
        let (x0, x1) = (b.min.x.floor() as i32, (b.max.x - 1e-7).floor() as i32);
        let (y0, y1) = ((b.min.y - 0.5).floor() as i32, (b.max.y - 1e-7).floor() as i32);
        let (z0, z1) = (b.min.z.floor() as i32, (b.max.z - 1e-7).floor() as i32);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let info = self.block(BlockPos::new(x, y, z));
                    if info.collision > 0.0 && !info.passable() {
                        let top = y as f64 + info.collision.min(1.5) as f64;
                        let cell = Aabb::new(Vec3::new(x as f64, y as f64, z as f64), Vec3::new(x as f64 + 1.0, top, z as f64 + 1.0));
                        if cell.intersects(b) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn box_at(&self, p: Vec3) -> Aabb {
        Aabb::new(Vec3::new(p.x - W, p.y, p.z - W), Vec3::new(p.x + W, p.y + H, p.z + W))
    }

    fn in_water(&self) -> bool {
        self.block(self.pos.block()).is_water() || self.block(self.pos.add(Vec3::new(0.0, 0.5, 0.0)).block()).is_water()
    }

    pub fn snapshot(&self) -> Snapshot {
        let eye = self.pos.add(Vec3::new(0.0, 1.62, 0.0));
        let held = self.inventory[self.selected as usize].as_ref().map(|i| i.id.clone()).unwrap_or_else(|| "minecraft:air".into());
        let delay = (20.0 / crate::inventory::attack_speed(&held)) as f32;
        Snapshot {
            tick: self.tick,
            millis: self.tick * 50,
            in_world: true,
            dimension: "minecraft:overworld".into(),
            player_name: "Bot".into(),
            player_uuid: "00000000-0000-0000-0000-000000000001".into(),
            pos: self.pos,
            vel: self.vel,
            yaw: self.yaw,
            pitch: self.pitch,
            eye_height: 1.62,
            on_ground: self.on_ground,
            health: self.health,
            max_health: 20.0,
            food: self.food,
            saturation: 5.0,
            air: self.air,
            max_air: 300,
            in_water: self.in_water(),
            eye_in_water: self.block(eye.block()).is_water(),
            in_lava: self.block(self.pos.block()).is_lava(),
            on_fire: self.fire_ticks > 0 || self.block(self.pos.block()).is_lava(),
            selected: self.selected,
            inventory: self.inventory.clone(),
            blocking: self.blocking,
            attack_strength: (self.attack_strength_ticks as f32 / delay).min(1.0),
            attack_delay: delay,
            entities: self.entities.clone(),
            difficulty: 2,
            crosshair: self.crosshair(),
            ..Default::default()
        }
    }

    /// The block under the crosshair and the face hit (the normal toward the eye).
    pub fn crosshair(&self) -> Option<Crosshair> {
        let (hit, before) = self.raycast()?;
        let face = [before.x - hit.x, before.y - hit.y, before.z - hit.z];
        let face = if face.iter().map(|v| v.abs()).sum::<i32>() == 1 { face } else { [0, 1, 0] };
        Some(Crosshair::Block { pos: hit, face })
    }

    fn raycast(&self) -> Option<(BlockPos, BlockPos)> {
        let eye = self.pos.add(Vec3::new(0.0, 1.62, 0.0));
        let dir = view_vector(self.yaw, self.pitch);
        let mut prev = eye.block();
        let mut t = 0.0;
        while t < 4.5 {
            let p = eye.add(dir.scale(t)).block();
            if p != prev || t == 0.0 {
                let info = self.block(p);
                if !info.passable() && !info.is_water() || info.is_lava() {
                    return Some((p, prev));
                }
                prev = p;
            }
            t += 0.02;
        }
        None
    }

    pub fn apply(&mut self, c: &Controls) {
        self.tick += 1;
        self.attack_strength_ticks += 1;
        for op in &c.inventory {
            match op {
                InvOp::Swap { index, hotbar } => {
                    let h = *hotbar as usize;
                    if *index < self.inventory.len() && h < self.inventory.len() {
                        self.inventory.swap(*index, h);
                    }
                }
                InvOp::QuickMove { index } => {
                    if let Some(item) = self.inventory[*index].clone() {
                        if let Some(slot) = crate::inventory::armor_slot(&item.id) {
                            if self.inventory[slot].is_none() {
                                self.inventory[slot] = self.inventory[*index].take();
                            }
                        }
                    }
                }
                InvOp::Throw { index, .. } => self.inventory[*index] = None,
                _ => {}
            }
        }
        if let Some(s) = c.select {
            self.selected = s.min(8);
        }
        if let Some(y) = c.yaw {
            self.yaw = y;
        }
        if let Some(p) = c.pitch {
            self.pitch = p.clamp(-90.0, 90.0);
        }
        self.chat_out.extend(c.chat.iter().cloned());
        self.blocking = c.use_hold && self.inventory[40].as_ref().is_some_and(|i| i.short() == "shield");
        // Mining.
        if c.attack_hold {
            if let Some((target, _)) = self.raycast() {
                let held = self.inventory[self.selected as usize].as_ref().map(|i| i.id.clone()).unwrap_or_default();
                let ticks = break_ticks(&self.block(target), &held).unwrap_or(f32::INFINITY);
                let progress = match self.mining {
                    Some((p, prog)) if p == target => prog + 1.0 / ticks,
                    _ => 1.0 / ticks,
                };
                if progress >= 1.0 {
                    self.world.set(target, "minecraft:air");
                    self.broken += 1;
                    self.mining = None;
                } else {
                    self.mining = Some((target, progress));
                }
            }
        } else {
            self.mining = None;
        }
        if c.attack_click {
            let target = self.entity_under_crosshair();
            self.attacks.push((self.tick, target));
            self.attack_strength_ticks = 0;
        }
        if c.use_click {
            if let Some((_hit, before)) = self.raycast() {
                let idx = self.selected as usize;
                let placeable = self.inventory[idx].as_ref().is_some_and(|i| crate::inventory::is_throwaway(&i.id));
                if placeable && self.block(before).passable() && !self.box_at(self.pos).intersects(&Aabb::block(before)) {
                    let id = self.inventory[idx].as_ref().unwrap().id.clone();
                    self.world.set(before, &id);
                    self.placed += 1;
                    let item = self.inventory[idx].as_mut().unwrap();
                    item.count -= 1;
                    if item.count == 0 {
                        self.inventory[idx] = None;
                    }
                }
            }
        }
        // Movement.
        let water = self.in_water();
        let speed = if c.sneak { 0.065 } else if c.sprint { 0.28 } else { 0.216 } * if water { 0.5 } else { 1.0 };
        let yaw = (self.yaw as f64).to_radians();
        let (fx, fz) = (-yaw.sin(), yaw.cos());
        let (lx, lz) = (yaw.cos(), yaw.sin());
        let dx = (fx * c.forward as f64 + lx * c.strafe as f64) * speed;
        let dz = (fz * c.forward as f64 + lz * c.strafe as f64) * speed;
        if water {
            self.vel.y = if c.jump { 0.12 } else if c.sneak { -0.1 } else { -0.03 };
        } else if c.jump && self.on_ground {
            self.vel.y = 0.42;
        }
        // Axis-separated collision.
        let mut p = self.pos;
        let try_x = Vec3::new(p.x + dx, p.y, p.z);
        if !self.solid_boxes_hit(&self.box_at(try_x)) && !(c.sneak && self.on_ground && !self.has_floor(try_x)) {
            p = try_x;
        }
        let try_z = Vec3::new(p.x, p.y, p.z + dz);
        if !self.solid_boxes_hit(&self.box_at(try_z)) && !(c.sneak && self.on_ground && !self.has_floor(try_z)) {
            p = try_z;
        }
        let try_y = Vec3::new(p.x, p.y + self.vel.y, p.z);
        if self.solid_boxes_hit(&self.box_at(try_y)) {
            if self.vel.y < 0.0 {
                // Land on the top of the highest solid block below.
                let mut y = p.y;
                while y > try_y.y && !self.solid_boxes_hit(&self.box_at(Vec3::new(p.x, y - 0.01, p.z))) {
                    y -= 0.01;
                }
                p.y = y;
                self.on_ground = true;
            }
            self.vel.y = 0.0;
        } else {
            p = try_y;
            self.on_ground = self.solid_boxes_hit(&self.box_at(Vec3::new(p.x, p.y - 0.02, p.z)));
            if self.on_ground && self.vel.y < 0.0 {
                self.vel.y = 0.0;
            }
        }
        if !water {
            // Vanilla order: move with this tick's velocity, then apply gravity and drag.
            self.vel.y = (self.vel.y - 0.08) * 0.98;
        }
        self.vel.x = p.x - self.pos.x;
        self.vel.z = p.z - self.pos.z;
        self.pos = p;
        // Air and hazards.
        let eye = self.pos.add(Vec3::new(0.0, 1.62, 0.0)).block();
        if self.block(eye).is_water() {
            self.air -= 1;
            if self.air < -20 {
                self.health -= 2.0;
                self.air = 0;
            }
        } else {
            self.air = (self.air + 4).min(300);
        }
        if self.block(self.pos.block()).is_lava() {
            self.health -= 0.2;
            self.fire_ticks = 160;
        } else if self.fire_ticks > 0 {
            self.fire_ticks -= 1;
            if water {
                self.fire_ticks = 0;
            }
        }
    }

    fn has_floor(&self, p: Vec3) -> bool {
        for (ox, oz) in [(-W, -W), (-W, W), (W, -W), (W, W)] {
            let c = Vec3::new(p.x + ox * 0.99, p.y - 0.5, p.z + oz * 0.99).block();
            if self.block(c).standable() {
                return true;
            }
        }
        false
    }

    fn entity_under_crosshair(&self) -> Option<i32> {
        let eye = self.pos.add(Vec3::new(0.0, 1.62, 0.0));
        let dir = view_vector(self.yaw, self.pitch);
        let mut t = 0.0;
        while t < 3.0 {
            let p = eye.add(dir.scale(t));
            if let Some(e) = self.entities.iter().find(|e| e.aabb().distance_sqr(p) < 1e-6) {
                return Some(e.id);
            }
            t += 0.05;
        }
        None
    }
}
