//! A visible food-search destination, independent of any stronghold bearing.
//! Supply, launch, boarding, landing and recovery still belong to Boat.
use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Coast {
    goal: Option<(BlockPos, BlockPos, u64)>,
    next_probe: u64,
}

fn recent(history: &VecDeque<(BlockPos, u64)>, p: BlockPos, tick: u64) -> bool {
    history.iter().any(|&(q, t)| {
        tick >= t && tick - t < 600 && (q.x - p.x).abs() <= 16 && (q.z - p.z).abs() <= 16
    })
}

fn grass(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down()).is_some_and(|b| b.id == "grass_block") && dry(w, p)
}

// Reject isolated green pixels and pillars. An exit must lead to another
// dry grass tile, with the neighbouring water and dismount both clear.
fn meadow(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    grass(w, p)
        && !hazard(s, p.center())
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .any(|(x, z)| {
                let q = p.offset(x, 0, z);
                grass(w, q) && !hazard(s, q.center())
            })
}

// Sight the grass surface, not the air half a block above it. A low
// intervening ledge can leave that air visible while hiding the grass.
fn visible_surface(w: &dyn BlockView, eye: Vec3, p: BlockPos) -> bool {
    let delta = p.bottom_center().sub(eye);
    let steps = (delta.length() * 8.).ceil() as i32;
    let mut last = None;
    for i in 0..steps {
        let q = eye.add(delta.scale(i as f64 / steps as f64)).block();
        if last == Some(q) {
            continue;
        }
        if w.block(q).is_none_or(|b| !b.passable()) {
            return false;
        }
        last = Some(q);
    }
    true
}

fn green_bank(s: &Snapshot, w: &dyn BlockView, dir: Vec3, span: i32) -> Option<BlockPos> {
    let origin = s.feet().bottom_center();
    let at = |i: i32| origin.add(dir.scale(i as f64)).block();
    let depth = (1..=4).find(|&d| {
        [10, 18, 26, span + 2]
            .into_iter()
            .all(|i| water(w, at(i).offset(0, -d, 0)))
    })?;
    let wet = |i| {
        w.block(at(i).offset(0, -depth, 0)).is_some_and(|b| {
            b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. })
        })
    };
    // Coarse samples only select a candidate. Reject any interruption
    // in the final approach and sight through the actual water corridor.
    let mut i = span + 2;
    while i < 96 && wet(i + 3) {
        i += 3;
    }
    if i >= 96 {
        return None;
    }
    while i < 96 && wet(i + 1) {
        i += 1;
    }
    if i < 35
        || i >= 96
        || !(i - 4..=i).all(|j| water(w, at(j).offset(0, -depth, 0)))
        || !(10..=i).all(wet)
    {
        return None;
    }
    let landing = at(i + 1).offset(0, 1 - depth, 0);
    let landing = if dry(w, landing) {
        landing
    } else if dry(w, landing.up()) {
        landing.up()
    } else {
        return None;
    };
    if hazard(s, landing.center()) {
        return None;
    }
    // A few blocks of sand can separate an observed meadow from the water.
    let mut last = landing;
    for k in 0..=5 {
        let p = BlockPos::new(at(i + 1 + k).x, last.y, at(i + 1 + k).z);
        let p = if dry(w, p) {
            p
        } else if dry(w, p.up()) {
            p.up()
        } else {
            break;
        };
        if hazard(s, p.center()) {
            break;
        }
        if meadow(s, w, p) && visible_surface(w, s.eye(), p) {
            return Some(p);
        }
        last = p;
    }
    None
}

impl Boat {
    pub(crate) fn forage_target(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        history: &VecDeque<(BlockPos, u64)>,
        gather: bool,
    ) -> Option<Vec3> {
        if self.active()
            || !s.integrated
            || s.creative
            || !s.in_world
            || s.dead
            || !s.on_ground
            || s.in_water
            || s.on_fire
            || s.in_lava
            || s.screen_open
            || s.menu.is_some()
            || !s.vehicle_observed
            || s.vehicle.is_some()
            || s.health < 16.
            || s.food < 10
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || hazard(s, s.pos)
            || !dry(w, s.feet())
        {
            return None;
        }
        let supplied = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.count > 0 && hull(i.short()));
        if !supplied
            && ((!gather && !enough_wood(s)) || s.inventory.iter().take(36).flatten().count() > 33)
        {
            return None;
        }
        if let Some((from, p, until)) = self.food_coast.goal {
            if s.tick <= until
                && s.feet().dist_sqr(from) <= 24 * 24
                && !recent(history, p, s.tick)
                && meadow(s, w, p)
                && self.wants(s, w, p.bottom_center())
            {
                return Some(p.bottom_center());
            }
            self.food_coast.goal = None;
        }
        if s.tick < self.food_coast.next_probe || s.tick < self.retry_after && !self.new_area(s) {
            return None;
        }
        self.food_coast.next_probe = s.tick.saturating_add(40);
        let span = crossing_span(s);
        let mut goals = Vec::new();
        for n in 0..24 {
            let theta = std::f64::consts::TAU * n as f64 / 24.;
            let dir = Vec3::new(theta.cos(), 0., theta.sin());
            if let Some(p) = green_bank(s, w, dir, span)
                && !recent(history, p, s.tick)
            {
                goals.push(p);
                if goals.len() == 4 {
                    break;
                }
            }
        }
        goals.sort_by_key(|p| p.dist_sqr(s.feet()));
        let p = goals
            .into_iter()
            .find(|p| self.wants(s, w, p.bottom_center()))?;
        self.food_coast.goal = Some((s.feet(), p, s.tick.saturating_add(900)));
        Some(p.bottom_center())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::GridWorld,
        snapshot::{EntityInfo, Item},
    };

    fn channel(end: i32, dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos) {
        let s = Snapshot {
            integrated: true,
            on_ground: true,
            vehicle_observed: true,
            health: 20.,
            food: 20,
            tick: 700,
            in_world: true,
            dimension: "minecraft:overworld".into(),
            pos: Vec3::new(0.5, 64., 0.5),
            inventory: vec![Some(Item::new("oak_boat", 1))],
            ..Default::default()
        };
        let mut w = GridWorld::flat();
        for i in 1..end {
            for j in -4..=4 {
                w.set(
                    s.feet().offset(dx * i + dz * j, -1, dz * i - dx * j),
                    "water",
                );
            }
        }
        let p = s.feet().offset(dx * end, 0, dz * end);
        w.set(p.down(), "grass_block");
        w.set(p.offset(dx, -1, dz), "grass_block");
        (s, w, p)
    }
    #[test]
    fn observed_food_coast_hands_off_to_normal_boat_launch() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let (mut s, w, p) = channel(52, dx, dz);
            s.food = 10;
            let mut b = Boat::default();
            let goal = b.forage_target(&s, &w, &VecDeque::new(), false).unwrap();
            assert_eq!(goal, p.bottom_center());
            assert!(b.start(&s, &w, goal, true, true).is_some());
            assert!(b.active());
        }
    }
    #[test]
    fn no_hidden_hazardous_recent_or_short_coasts() {
        let (mut s, mut w, p) = channel(52, 1, 0);
        let choose = |s: &Snapshot, w: &GridWorld, h: &VecDeque<_>| {
            Boat::default().forage_target(s, w, h, true)
        };
        assert!(choose(&s, &w, &VecDeque::from([(p, 120)])).is_none());
        assert!(choose(&s, &w, &VecDeque::from([(p, 100)])).is_some());
        let h = VecDeque::new();
        w.set(s.feet().offset(31, 0, 0), "stone");
        assert!(choose(&s, &w, &h).is_none());
        w.set(s.feet().offset(31, 0, 0), "air");
        w.set(p.offset(1, -1, 0), "sand");
        assert!(choose(&s, &w, &h).is_none());
        w.set(p.offset(1, -1, 0), "grass_block");
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: p.center(),
            ..Default::default()
        });
        assert!(choose(&s, &w, &h).is_none());
        let (s, w, _) = channel(23, 0, -1);
        assert!(choose(&s, &w, &h).is_none());
    }
    #[test]
    fn lean_timber_needs_permission_and_retains_goal_across_supplies() {
        let (mut s, mut w, p) = channel(58, 0, 1);
        s.inventory = vec![
            Some(Item::new("acacia_planks", 1)),
            Some(Item::new("crafting_table", 1)),
        ];
        let mut b = Boat::default();
        let h = VecDeque::new();
        assert!(b.forage_target(&s, &w, &h, false).is_none());
        assert_eq!(b.forage_target(&s, &w, &h, true), Some(p.bottom_center()));
        s.tick += 2;
        s.inventory[0] = Some(Item::new("acacia_planks", 5));
        assert_eq!(b.forage_target(&s, &w, &h, false), Some(p.bottom_center()));
        w.set(p, "fire");
        assert!(b.forage_target(&s, &w, &h, true).is_none());
    }
}
