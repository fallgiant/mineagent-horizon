//! A solved column can be open sea. Leave the surface from stable land,
//! checking a single reversible stair at a time, never digging from a boat.
use super::*;
use crate::path::{self, Goal, PathContext};

pub(super) struct Approach {
    pub(super) surface: i32,
    origin: BlockPos,
    steps: usize,
}

fn healthy(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && s.pos.is_finite()
        && s.on_ground
        && !s.in_water
        && !s.eye_in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.health >= 12.
        && s.food >= 10
        && s.max_air > 0
        && s.air >= s.max_air - 10
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 49.
        })
}

fn supported(w: &dyn BlockView, mut p: BlockPos) -> bool {
    for _ in 0..=8 {
        let Some(b) = w.block(p) else {
            return false;
        };
        if !b.full() || !b.standable() || b.fluid != Fluid::None {
            return false;
        }
        if !b.falls {
            return true;
        }
        if !matches!(b.id.as_str(), "sand" | "red_sand" | "gravel") {
            return false;
        }
        p = p.down();
    }
    false
}

fn footing(w: &dyn BlockView, p: BlockPos) -> bool {
    [p, p.up()].into_iter().all(|q| {
        w.block(q).is_some_and(|b| {
            b.passable() && !b.dangerous && b.fluid == Fluid::None && !b.id.ends_with("_portal")
        })
    }) && w.block(p.down()).is_some_and(|b| {
        b.full()
            && b.standable()
            && !b.unsafe_floor
            && b.fluid == Fluid::None
            && (!b.falls || supported(w, p.down()))
    })
}

fn pick(s: &Snapshot, reserve: u32) -> bool {
    s.inventory.iter().take(36).flatten().any(|it| {
        it.count > 0
            && matches!(
                it.short(),
                "stone_pickaxe"
                    | "copper_pickaxe"
                    | "iron_pickaxe"
                    | "diamond_pickaxe"
                    | "netherite_pickaxe"
            )
            && it.durability_left().is_some_and(|n| n >= reserve)
    })
}

// Check the surface around the solved XZ, never use an inferred dungeon Y.
// Require a sizeable patch of open water and an actual shore on this side.
fn sea(s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<i32> {
    let delta = dest.sub(s.pos).horizontal();
    let d = delta.length();
    if !(1.0..=72.).contains(&d)
        || !healthy(s)
        || !pick(s, (3. * d.ceil()) as u32 + 12)
        || !footing(w, s.feet())
    {
        return None;
    }
    let p = BlockPos::new(dest.block().x, s.feet().y, dest.block().z);
    let open = |q: BlockPos| {
        w.block(q).is_some_and(|b| b.is_water())
            && w.block(q.up()).is_some_and(|b| b.is_air())
            && w.block(q.down()).is_some_and(|b| b.is_water())
    };
    let water = (-8..=0)
        .rev()
        .map(|y| p.offset(0, y, 0))
        .find(|&q| open(q))?;
    if [(4, 0), (-4, 0), (0, 4), (0, -4)]
        .into_iter()
        .filter(|&(x, z)| open(water.offset(x, 0, z)))
        .count()
        < 3
    {
        return None;
    }
    let dir = delta.normalize();
    (1..=12)
        .any(|i| {
            let q = s.pos.add(dir.scale(i as f64)).block();
            let q = BlockPos::new(q.x, water.y, q.z);
            w.block(q).is_some_and(|b| b.is_water())
                && w.block(q.up()).is_some_and(|b| b.is_air())
                && crate::combat::line_of_sight(w, s.eye(), q.up().center())
        })
        .then_some(water.y + 1)
}

// Sand may support a walk, but not a tunnel entrance. Step inland onto
// reachable stable footing before excavating. No bridges or water crossing.
fn inland(s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<Step> {
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut goals = Vec::new();
    let dir = s.pos.sub(dest).horizontal().normalize();
    for r in 2..=10 {
        for side in [0., -2., 2.] {
            let q = s
                .pos
                .add(dir.scale(r as f64))
                .add(Vec3::new(dir.z * side, 0., -dir.x * side))
                .block();
            for y in [0, 1, -1, 2, 3] {
                let p = q.offset(0, y, 0);
                if dry(w, p)
                    && footing(w, p)
                    && w.block(p.down().down())
                        .is_some_and(|b| b.full() && b.standable() && !b.falls)
                {
                    goals.push(Goal::Block(p));
                    break;
                }
            }
        }
    }
    if goals.is_empty() {
        return None;
    }
    let route = path::plan(&ctx, s.feet(), &Goal::Any(goals), 320);
    if !route.complete || route.moves.iter().any(|m| !footing(w, m.to)) {
        return None;
    }
    let (tool, args) = travel(route.end()?);
    Some((tool, args.with("allowSprint", false)))
}

impl Endgame {
    pub(crate) fn shore_approach(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.approach_target()
            .is_some_and(|dest| self.ocean.is_some() || sea(s, w, dest).is_some())
    }

    pub(super) fn sea_step(&mut self, s: &Snapshot, w: &dyn BlockView, dest: Vec3) -> Option<Step> {
        let f = s.feet();
        if !healthy(s)
            || !footing(w, f)
            || !pick(s, 10)
            || f.y <= w.min_y() + 8
            || self.room_steps.last() == Some(&f)
        {
            return None;
        }
        if self.ocean.is_none() {
            let surface = sea(s, w, dest)?;
            self.ocean = Some(Approach {
                surface,
                origin: f,
                steps: 0,
            });
            if !dry(w, f) {
                if let Some(step) = inland(s, w, dest) {
                    return Some(step);
                }
                self.ocean = None;
                return None;
            }
        }
        let a = self.ocean.as_ref()?;
        if a.steps >= 96 || a.origin.dist_sqr(f) > 96 * 96 || !dry(w, f) {
            return None;
        }
        let depth = a.surface - f.y;
        // Level out on long crossings. A submerged ravine is not reason to
        // remove the ceiling. room_cut verifies the whole opening and support.
        let anchor = dest.block();
        let point = |y| BlockPos::new(anchor.x, y, anchor.z);
        let step = if depth < 32 {
            self.room_cut(s, w, point(f.y - 1))
        } else {
            self.room_cut(s, w, point(f.y)).or_else(|| {
                (depth < 44)
                    .then(|| self.room_cut(s, w, point(f.y - 1)))
                    .flatten()
            })
        }?;
        self.ocean.as_mut()?.steps += 1;
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    fn beach() -> (Snapshot, GridWorld, Endgame, Json) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        let mut w = sim.world;
        for x in 1..=50 {
            for z in -6..=6 {
                for y in 60..=63 {
                    w.set(BlockPos::new(x, y, z), "water");
                }
            }
        }
        let policy = Endgame::solved_for_test(Vec3::new(40.5, 64., 0.5));
        let plan = Json::obj().with("kind", "locate").with("allowBreak", true);
        (s, w, policy, plan)
    }

    fn destination(args: &Json) -> BlockPos {
        BlockPos::new(
            args.i("x").unwrap() as i32,
            args.i("y").unwrap() as i32,
            args.i("z").unwrap() as i32,
        )
    }

    #[test]
    fn shore_stair_preserves_seabed_and_rejoins_column_survey() {
        let (mut s, mut w, mut policy, plan) = beach();
        let anchor = policy.destination.unwrap();
        assert!(policy.shore_approach(&s, &w));
        let mut horizontal = false;
        for _ in 0..80 {
            let (tool, args) = policy.locate(&s, &w, &plan).unwrap();
            assert_eq!(policy.destination, Some(anchor));
            if policy.room_search > 0 {
                assert_eq!(tool, "game.get_state");
                assert!(horizontal);
                assert!(anchor.sub(s.pos).horizontal_length() <= 6.);
                assert!(policy.ocean.is_none());
                return;
            }
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowWater"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let from = s.feet();
            let p = destination(&args);
            assert_eq!((p.x - from.x).abs() + (p.z - from.z).abs(), 1);
            assert!((0..=1).contains(&(from.y - p.y)));
            horizontal |= from.y == p.y;
            for y in p.y..=from.y + 1 {
                let q = BlockPos::new(p.x, y, p.z);
                let b = w.block(q).unwrap();
                assert!(b.id == "stone" || b.is_air());
                assert!(!w.block(q.up()).unwrap().is_water());
                w.set(q, "air");
            }
            assert!(dry(&w, p) && dry(&w, from));
            s.pos = p.bottom_center();
        }
        panic!("did not return to room survey");
    }

    #[test]
    fn no_ocean_excavation_while_wet_exhausted_unloaded_or_unauthorized() {
        let (mut s, mut w, mut policy, plan) = beach();
        let (_, args) = policy
            .locate(&s, &w, &plan.clone().with("allowBreak", false))
            .unwrap();
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(policy.ocean.is_none());
        s.in_water = true;
        assert!(!policy.shore_approach(&s, &w));
        s.in_water = false;
        s.air = 100;
        assert!(!policy.shore_approach(&s, &w));
        s.air = 300;
        s.inventory[0].as_mut().unwrap().damage = 242;
        assert!(!policy.shore_approach(&s, &w));
        s.inventory[0].as_mut().unwrap().damage = 0;
        w.limit = 20;
        assert!(!policy.shore_approach(&s, &w));
        w.limit = 100;
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert!(policy.locate(&s, &w, &plan).is_none());
        let p = destination(&args);
        s.pos = p.bottom_center();
        w.set(p, "air");
        assert!(
            policy
                .locate(&s, &w, &plan.clone().with("allowBreak", false))
                .is_none()
        );
        s.eye_in_water = true;
        assert!(policy.locate(&s, &w, &plan).is_none());
    }

    #[test]
    fn stable_inland_start_required_on_sand_and_normal_route_for_a_pond() {
        let (s, mut w, mut policy, plan) = beach();
        w.set(s.feet().down(), "sand");
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert_eq!(args.b("allowBreak"), Some(false));
        assert!(destination(&args).x < 0);
        let mut policy = Endgame::solved_for_test(policy.destination.unwrap());
        w.set(s.feet().down().down(), "air");
        assert!(!policy.shore_approach(&s, &w));
        w.set(s.feet().down(), "stone");
        for (x, z) in [(40, 4), (40, -4)] {
            w.set(BlockPos::new(x, 63, z), "stone");
        }
        assert!(!policy.shore_approach(&s, &w));
        let (_, args) = policy.locate(&s, &w, &plan).unwrap();
        assert!(args.get("y").is_none());
    }
}
