//! Block interaction with vanilla inputs: aim at a face, confirm the game's own crosshair pick
//! is on it, then click `key.use` (place / open) or hold `key.attack` (break). Also the
//! workstation site choice (`StationPlacement` port) and its placement receipt.

use crate::blocks::BlockView;
use crate::geom::{look_angles, Aabb, BlockPos, Vec3};
use crate::inventory::{self, normalize};
use crate::snapshot::{Controls, Crosshair, Snapshot};

pub const UP: [i32; 3] = [0, 1, 0];

fn aim(s: &Snapshot, at: Vec3) -> Controls {
    let (yaw, pitch) = look_angles(s.eye(), at);
    Controls { yaw: Some(yaw), pitch: Some(pitch), active: true, ..Controls::idle() }
}

fn on_block(s: &Snapshot, pos: BlockPos, face: Option<[i32; 3]>) -> bool {
    matches!(&s.crosshair, Some(Crosshair::Block { pos: p, face: f }) if *p == pos && face.is_none_or(|want| want == *f))
}

/// Within block reach of the eye.
pub fn reachable(s: &Snapshot, pos: BlockPos) -> bool {
    let reach = if s.block_reach > 0.0 { s.block_reach } else { 4.5 };
    Aabb::block(pos).distance_sqr(s.eye()) <= (reach - 0.25).powi(2)
}

/// Select the inventory slot holding `item` into the hand. `None` once it is held.
pub fn hold_item(s: &Snapshot, item: &str) -> Result<Option<Controls>, String> {
    let id = normalize(item);
    if s.held().is_some_and(|h| normalize(&h.id) == id) {
        return Ok(None);
    }
    let Some(i) = inventory::find(s, |it| normalize(&it.id) == id) else {
        return Err(format!("missing_item: {id}"));
    };
    let (sel, ops) = inventory::hold(s, i, inventory::staging_slot(s));
    Ok(Some(Controls { select: sel, inventory: ops, active: true, ..Controls::idle() }))
}

/// Right-click a block (open a station). Aims at the top face, clicks once the pick is on it.
pub fn use_block(s: &Snapshot, pos: BlockPos) -> Controls {
    let mut c = aim(s, Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.9, pos.z as f64 + 0.5));
    if on_block(s, pos, None) {
        c.use_click = true;
    }
    c
}

/// Place the held block at `target` against the top face of the block under it. Sneaks so an
/// interactive floor (a chest, a table) is not opened instead.
pub fn place_on_floor(s: &Snapshot, target: BlockPos) -> Controls {
    let floor = target.down();
    let mut c = aim(s, Vec3::new(target.x as f64 + 0.5, target.y as f64 + 0.001, target.z as f64 + 0.5));
    c.sneak = true;
    if on_block(s, floor, Some(UP)) {
        c.use_click = true;
    }
    c
}

/// Hold attack on a block with the best tool selected.
pub fn break_block(s: &Snapshot, world: &dyn BlockView, pos: BlockPos) -> Controls {
    if let Some(info) = world.block(pos) {
        if let Some(i) = inventory::best_tool_for(s, &info) {
            if i != s.selected as usize {
                let (sel, ops) = inventory::hold(s, i, inventory::staging_slot(s));
                return Controls { select: sel, inventory: ops, active: true, ..Controls::idle() };
            }
        }
    }
    let mut c = aim(s, pos.center());
    c.attack_hold = on_block(s, pos, None);
    c
}

/// Walk at a point on flat ground (pickup of a station's drop).
pub fn walk_to(s: &Snapshot, at: Vec3) -> Controls {
    let d = at.sub(s.pos).horizontal();
    let yaw = crate::geom::yaw_of(d);
    Controls { yaw: Some(yaw), pitch: Some(20.0), forward: if d.length() > 0.4 { 1.0 } else { 0.0 }, active: true, ..Controls::idle() }
}

/// `StationPlacement.choose`: the first usable site in rings around the player, rotated by a
/// per-player seed so simultaneous helpers spread out.
pub fn choose_site(center: BlockPos, seed: u32, valid: impl Fn(BlockPos) -> bool) -> Option<BlockPos> {
    // north, east, south, west, and each one's clockwise neighbour
    let sides = [(0, -1), (1, 0), (0, 1), (-1, 0)];
    for y in [0, 1, -1] {
        for ring in 0..3 {
            for i in 0..4 {
                let k = (seed as usize + i) & 3;
                let (dx, dz) = sides[k];
                let dist = if ring == 2 { 2 } else { 1 };
                let mut p = center.offset(dx * dist, y, dz * dist);
                if ring == 1 {
                    let (cx, cz) = sides[(k + 1) & 3];
                    p = p.offset(cx, 0, cz);
                }
                if valid(p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// `StationPlacement.usable`: air with a sturdy, safe, dry floor, outside the player's box,
/// both within reach, the floor's top visible, and no gap to cross for cleanup.
pub fn usable_site(s: &Snapshot, world: &dyn BlockView, pos: BlockPos, excluded: &[BlockPos]) -> bool {
    if excluded.contains(&pos) {
        return false;
    }
    let (Some(b), Some(floor)) = (world.block(pos), world.block(pos.down())) else { return false };
    if !b.is_air() || !floor.full() || floor.dangerous || floor.unsafe_floor || floor.fluid != crate::blocks::Fluid::None {
        return false;
    }
    let player = Aabb::entity(s.pos, 0.6, 1.8);
    if player.intersects(&Aabb::block(pos)) {
        return false;
    }
    if s.entities.iter().any(|e| e.alive && !e.kind.ends_with("item") && Aabb::entity(e.pos, e.width.max(0.3), e.height.max(0.3)).intersects(&Aabb::block(pos))) {
        return false;
    }
    if !reachable(s, pos) || !reachable(s, pos.down()) {
        return false;
    }
    let top = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.01, pos.z as f64 + 0.5);
    if !crate::combat::line_of_sight(world, s.eye(), top) {
        return false;
    }
    let delta = pos.center().sub(s.pos).horizontal().length();
    delta <= 1.5 || (pos.y - s.feet().y).abs() <= 1 && delta <= 2.6
}

pub fn find_site(s: &Snapshot, world: &dyn BlockView, excluded: &[BlockPos]) -> Option<BlockPos> {
    let seed = s.player_uuid.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    choose_site(s.feet(), seed, |p| usable_site(s, world, p, excluded))
}

/// Placement receipt: the block is confirmed only by a server block update showing it, and
/// (outside creative) by the carried stack going down by one.
#[derive(Clone, Debug)]
pub struct Receipt {
    pub target: BlockPos,
    pub block: String,
    pub item_count: u32,
    pub creative: bool,
    pub block_seen: bool,
}

impl Receipt {
    pub fn begin(s: &Snapshot, target: BlockPos, item: &str) -> Self {
        let item = normalize(item);
        Receipt { target, block: item.clone(), item_count: s.count(&item), creative: s.creative, block_seen: false }
    }
    pub fn observe(&mut self, s: &Snapshot) {
        for (p, state) in &s.block_updates {
            if *p == self.target {
                let id = state.split('[').next().unwrap_or("");
                self.block_seen = normalize(id) == self.block;
            }
        }
    }
    pub fn confirmed(&self, s: &Snapshot) -> bool {
        self.block_seen && (self.creative || s.count(&self.block) + 1 == self.item_count)
    }
}

/// The nearest block of `id` within `radius` (±3 vertically) that is within reach.
pub fn nearest_block(s: &Snapshot, world: &dyn BlockView, id: &str, radius: i32) -> Option<BlockPos> {
    let want = normalize(id);
    let f = s.feet();
    let mut best: Option<(f64, BlockPos)> = None;
    for dy in -3..=3 {
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                let p = f.offset(dx, dy, dz);
                let Some(b) = world.block(p) else { continue };
                if normalize(&b.id) != want || !reachable(s, p) {
                    continue;
                }
                let d = p.center().distance_sqr(s.eye());
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn rings_rotate_per_seed_and_skip_invalid() {
        let c = BlockPos::new(0, 64, 0);
        let a = choose_site(c, 0, |_| true).unwrap();
        let b = choose_site(c, 1, |_| true).unwrap();
        assert_ne!(a, b);
        assert_eq!(a, BlockPos::new(0, 64, -1));
        // Only diagonal sites valid: ring 1 is found before ring 2.
        let d = choose_site(c, 0, |p| p.x != 0 && p.z != 0 && p.y == 64).unwrap();
        assert_eq!((d.x.abs(), d.z.abs()), (1, 1));
    }

    #[test]
    fn site_needs_floor_reach_and_clear_box() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        let s = sim.snapshot();
        let site = find_site(&s, &sim.world, &[]).expect("a site on flat ground");
        assert_eq!(site.y, 64);
        assert!(site.manhattan(s.feet()) <= 2 && site != s.feet());
        // Over water no site is usable.
        let mut w = GridWorld::flat();
        for x in -4..=4 {
            for z in -4..=4 {
                if (x, z) != (0, 0) {
                    w.set(BlockPos::new(x, 63, z), "minecraft:water");
                }
            }
        }
        let sim = Sim::new(w, Vec3::new(0.5, 64.0, 0.5));
        assert_eq!(find_site(&sim.snapshot(), &sim.world, &[]), None);
    }

    #[test]
    fn receipt_needs_server_block_and_stack_decrease() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64.0, 0.5));
        sim.give(0, "minecraft:crafting_table", 2);
        let s = sim.snapshot();
        let t = BlockPos::new(1, 64, 0);
        let mut r = Receipt::begin(&s, t, "crafting_table");
        let mut s2 = s.clone();
        s2.block_updates = vec![(t, "minecraft:crafting_table".into())];
        r.observe(&s2);
        assert!(!r.confirmed(&s2), "stack not consumed yet");
        s2.inventory[0].as_mut().unwrap().count = 1;
        assert!(r.confirmed(&s2));
        let mut other = Receipt::begin(&s, t, "crafting_table");
        let mut s3 = s.clone();
        s3.block_updates = vec![(BlockPos::new(2, 64, 0), "minecraft:crafting_table".into())];
        s3.inventory[0].as_mut().unwrap().count = 1;
        other.observe(&s3);
        assert!(!other.confirmed(&s3), "a table elsewhere is not ours");
    }
}

// Test the actual f32 view angles against every cell the short ray could
// enter. Sampling at a fixed stride missed a 0.0176-block slice of dirt
// above a live target and kept the crosshair on that dirt indefinitely.
pub(crate) fn clear_pick_in_reach(world: &dyn BlockView, eye: Vec3, target: BlockPos, at: Vec3, reach: f64) -> bool {
    clear_pick_using(&mut |p| world.block(p).is_some_and(|b| b.passable()), eye, target, at, reach)
}

fn clear_pick_using(passable: &mut impl FnMut(BlockPos) -> bool, eye: Vec3, target: BlockPos, at: Vec3, reach: f64) -> bool {
    if eye.distance_sqr(at) > reach * reach {
        return false;
    }
    let (yaw, pitch) = look_angles(eye, at);
    let dir = crate::geom::view_vector(yaw, pitch);
    let Some(entry) = Aabb::block(target).ray_hit(eye, dir) else {
        return false;
    };
    if entry > reach {
        return false;
    }
    let start = eye.block();
    for y in start.y.min(target.y)..=start.y.max(target.y) {
        for x in start.x.min(target.x)..=start.x.max(target.x) {
            for z in start.z.min(target.z)..=start.z.max(target.z) {
                let cell = BlockPos::new(x, y, z);
                if cell != target
                    && Aabb::block(cell).ray_hit(eye, dir).is_some_and(|d| d <= entry + 1e-6)
                    && !passable(cell)
                {
                    return false;
                }
            }
        }
    }
    true
}

/// Target the exposed part of a face when an overhang hides the block centre.
/// A ray must enter this exact cell without crossing solid terrain.
pub fn exposed_hit(world: &dyn BlockView, eye: Vec3, target: BlockPos) -> Option<Vec3> {
    let center = target.center();
    if !eye.is_finite() || center.distance_sqr(eye) > 5.1 * 5.1 {
        return None;
    }
    // At most 5.1 blocks to the centre means at most six cells per
    // axis, including both endpoints. Faces are probed only on the eye
    // side, inside that same box. Cache just this call, never across ticks.
    let start = eye.block();
    let lo = BlockPos::new(start.x.min(target.x), start.y.min(target.y), start.z.min(target.z));
    let mut cache = [[[None; 6]; 6]; 6];
    exposed_hit_using(eye, target, |p| {
        let slot = &mut cache[(p.x - lo.x) as usize][(p.y - lo.y) as usize][(p.z - lo.z) as usize];
        *slot.get_or_insert_with(|| world.block(p).is_some_and(|b| b.passable()))
    })
}

fn exposed_hit_using(eye: Vec3, target: BlockPos, mut passable: impl FnMut(BlockPos) -> bool) -> Option<Vec3> {
    let center = target.center();
    if clear_pick_using(&mut passable, eye, target, center, 4.2) {
        return Some(center);
    }
    for (x, y, z) in [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
        let normal = Vec3::new(x as f64, y as f64, z as f64);
        if eye.sub(center).dot(normal) <= 0.5 || !passable(target.offset(x, y, z)) {
            continue;
        }
        let face = center.add(normal.scale(0.498));
        let tangent = if x != 0 {
            Vec3::new(0., 0., 1.)
        } else {
            Vec3::new(1., 0., 0.)
        };
        let vertical = if y == 0 {
            Vec3::new(0., 1., 0.)
        } else {
            Vec3::new(0., 0., 1.)
        };
        for (u, v) in [(0., 0.), (0., 0.33), (0., -0.33), (0.33, 0.), (-0.33, 0.)] {
            let hit = face.add(tangent.scale(u)).add(vertical.scale(v));
            if clear_pick_using(&mut passable, eye, target, hit, 4.2) {
                return Some(hit);
            }
        }
    }
    None
}

#[cfg(test)]
mod face_test {
    use super::*;
    use crate::sim::GridWorld;
    #[test]
    fn face_retries_reuse_cell_reads_without_changing_hits() {
        use std::cell::Cell;
        struct Counter(GridWorld, Cell<usize>);
        impl BlockView for Counter {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let t = BlockPos::new(-2, 70, -1);
        let mut w = Counter(GridWorld::flat(), Cell::new(0));
        w.0.set(t, "stone");
        for sign in [-1, 1] {
            for blocker in ["air", "dirt", "lava"] {
                w.0.set(t.offset(sign, 0, 0), blocker);
                w.0.set(t.up(), "dirt");
                for (x, y, z) in [(0.8, 1.12, 0.), (2., 2., 2.), (4., 0., 0.), (5.1, 0., 0.)] {
                    let eye = t.center().add(Vec3::new(sign as f64 * x, y, z));
                    w.1.set(0);
                    let reference = exposed_hit_using(eye, t, |p| w.block(p).is_some_and(|b| b.passable()));
                    let raw = w.1.replace(0);
                    assert_eq!(exposed_hit(&w, eye, t), reference);
                    assert!(w.1.get() <= raw);
                    if x == 4. && blocker == "dirt" {
                        assert!(reference.is_none());
                        assert!(w.1.get() < raw, "cached {} vs {raw}", w.1.get());
                    }
                }
            }
            w.0.set(t.offset(sign, 0, 0), "air");
        }
    }

    #[test]
    fn live_dirt_lip_and_mirrored_packed_ice_pick_the_stone_face() {
        for (target, dz, cover) in [
            (BlockPos::new(802, 68, 719), -1., "dirt"),
            (BlockPos::new(17, 145, -12), 1., "packed_ice"),
        ] {
            let mut w = GridWorld::flat();
            w.set(target, "stone");
            w.set(target.up(), cover);
            let eye = target
                .center()
                .add(Vec3::new(-0.00005208492, 1.12000000476837, dz * 1.081980966276));
            assert!(!clear_pick_in_reach(&w, eye, target, target.center(), 4.2));
            let hit = exposed_hit(&w, eye, target).unwrap();
            let (yaw, pitch) = look_angles(eye, hit);
            let dir = crate::geom::view_vector(yaw, pitch);
            let distance = Aabb::block(target).ray_hit(eye, dir).unwrap();
            assert!(Aabb::block(target.up()).ray_hit(eye, dir).is_none_or(|d| d > distance));
            assert!(eye.add(dir.scale(distance)).y < target.y as f64 + 0.9);
        }
    }

    #[test]
    fn dig_side_under_overhang_but_never_through_cover() {
        let mut w = GridWorld::flat();
        let t = BlockPos::new(0, 64, 0);
        w.set(t, "stone");
        w.set(t.up(), "dirt");
        let eye = Vec3::new(1.3, 65.62, 0.5);
        assert!(!crate::clear_area::visible_target(&w, eye, t));
        assert!(exposed_hit(&w, eye, t).unwrap().x > 0.99);
        w.set(t.offset(1, 0, 0), "dirt");
        assert!(exposed_hit(&w, eye, t).is_none());
    }
}
