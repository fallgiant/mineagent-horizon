//! Local Nether approaches. Structure templates give clues, never coordinates.
//! The caller owns bartering and extraction. Recheck at every corner, elevation change and after at most two dry steps.
use crate::{
    Json, barter,
    blocks::{BlockView, Fluid},
    geom::{BlockPos, Vec3},
    snapshot::{EntityInfo, Snapshot},
};
use std::collections::{HashSet, VecDeque};

#[derive(Default)]
pub(crate) struct Bastion {
    trail: Vec<BlockPos>,
    pending: Option<(BlockPos, BlockPos)>,
    middle: Option<BlockPos>,
    withdrawing: bool,
    failed: u8,
}

#[derive(Debug, PartialEq)]
enum Layout {
    Bridge,
    Housing,
    Stable,
    Treasure,
    Unknown,
}

#[derive(Default)]
struct Scene {
    masonry: usize,
    quartz: bool,
    wart: bool,
    pen: bool,
    cage: Option<BlockPos>,
    gold: Vec<BlockPos>,
}

// Traverse block boundaries, stopping at unknown cells and *first* contact.
// Each ray visits at most 49 cells. A missed landmark costs a route, never
// permission to assume air or infer a buried gold block.
fn first(w: &dyn BlockView, eye: Vec3, dir: Vec3) -> Option<(BlockPos, String)> {
    let mut cell = eye.block().arr();
    let delta = dir.normalize().arr();
    let step = delta.map(|v| if v < 0. { -1 } else { 1 });
    let stride = delta.map(|v| v.abs().recip());
    let mut next = [f64::INFINITY; 3];
    for i in 0..3 {
        if delta[i] != 0. {
            next[i] = (f64::from(cell[i] + i32::from(step[i] > 0)) - eye.arr()[i]) / delta[i];
        }
    }
    for _ in 0..49 {
        let p = BlockPos::from_arr(cell);
        let b = w.block(p)?;
        if !b.is_air() {
            return Some((p, b.id));
        }
        let i = if next[0] <= next[1] && next[0] <= next[2] {
            0
        } else if next[1] <= next[2] {
            1
        } else {
            2
        };
        if next[i] > 16. {
            break;
        }
        cell[i] += step[i];
        next[i] += stride[i];
    }
    None
}

impl Scene {
    fn observe(s: &Snapshot, w: &dyn BlockView) -> Self {
        let mut seen = HashSet::new();
        let mut scene = Self::default();
        for i in 0..64 {
            let (x, z) = (std::f64::consts::TAU * i as f64 / 64.).sin_cos();
            for slope in [-1., -0.5, -0.25, -0.125, 0., 0.125, 0.25, 0.5] {
                let Some((p, id)) = first(w, s.eye(), Vec3::new(x, slope, z)) else {
                    continue;
                };
                if !seen.insert(p) {
                    continue;
                }
                match id.as_str() {
                    "polished_blackstone_bricks"
                    | "cracked_polished_blackstone_bricks"
                    | "chiseled_polished_blackstone"
                    | "gilded_blackstone"
                    | "polished_blackstone_brick_stairs" => scene.masonry += 1,
                    "smooth_quartz" | "smooth_quartz_slab" | "quartz_block" => scene.quartz = true,
                    "nether_wart" => scene.wart = true,
                    "blackstone_wall" | "soul_sand" => scene.pen = true,
                    "spawner" => scene.cage = Some(p),
                    "gold_block" => scene.gold.push(p),
                    _ => {}
                }
            }
        }
        scene
    }

    // 26.3 structure/bastion: quartz snout, units courtyard crop,
    // hoglin pens and treasure's magma-cube spawner. Ambiguous ruins
    // only qualify for a direct, dry approach to an observed target.
    fn layout(&self, s: &Snapshot) -> Layout {
        if self.cage.is_some() {
            Layout::Treasure
        } else if self.wart {
            Layout::Housing
        } else if self.quartz
            || self
                .gold
                .iter()
                .any(|p| self.gold.iter().any(|q| p.y == q.y && p.dist_sqr(*q) == 1))
        {
            Layout::Bridge
        } else if self.pen
            && s.entities
                .iter()
                .any(|e| e.alive && e.short_kind() == "hoglin" && e.pos.distance(s.pos) < 20.)
        {
            Layout::Stable
        } else {
            Layout::Unknown
        }
    }
}

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn air(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.is_air() && b.id != "void_air" && b.fluid == Fluid::None && b.passable())
}

fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    air(w, p)
        && air(w, p.up())
        && w.block(p.down()).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.falls
                && b.fluid == Fluid::None
                && !matches!(
                    b.id.as_str(),
                    "gold_block" | "chest" | "spawner" | "soul_sand"
                )
        })
        && SIDES.iter().all(|&(x, z)| {
            let q = p.offset(x, 0, z);
            // Reject exposed lips. A wall or a one-block step is a safe flank.
            let Some(side) = w.block(q) else { return false };
            if side.dangerous || side.unsafe_floor || side.fluid != Fluid::None {
                return false;
            }
            if !w
                .block(q.up())
                .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None)
            {
                return false;
            }
            side.full()
                || [q.down(), q.down().down()]
                    .into_iter()
                    .find_map(|f| {
                        let Some(b) = w.block(f) else {
                            return Some(false);
                        };
                        (!b.is_air()).then_some(b.standable() && !b.falls && b.fluid == Fluid::None)
                    })
                    .unwrap_or(false)
        })
}

fn reversible(w: &dyn BlockView, a: BlockPos, b: BlockPos) -> bool {
    (a.x - b.x).abs() + (a.z - b.z).abs() == 1
        && (a.y - b.y).abs() <= 1
        && (a.y == b.y || air(w, if a.y < b.y { a.up().up() } else { b.up().up() }))
        && safe(w, b)
}

fn danger(e: &EntityInfo, armored: bool) -> f64 {
    match e.short_kind() {
        "piglin_brute" => 18.,
        "hoglin" | "zoglin" => 16.,
        "ghast" | "blaze" => 24.,
        "player" | "zombified_piglin" => 8.,
        "piglin" if armored && !e.targeting_me => 0.,
        "piglin" => 16.,
        _ if e.targeting_me || e.hostile || e.is_player => 12.,
        _ => 0.,
    }
}

fn walk(p: BlockPos) -> (String, Json) {
    (
        "baritone.goto".into(),
        Json::obj()
            .with("x", p.x)
            .with("y", p.y)
            .with("z", p.z)
            .with("allowPlace", false)
            .with("allowBreak", false)
            .with("allowWater", false)
            .with("allowParkour", false)
            .with("allowSprint", false)
            .with("avoidHostiles", true)
            .with("maxFall", 1),
    )
}

impl Bastion {
    pub(crate) fn next(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        plan: &Json,
    ) -> Option<(String, Json)> {
        if s.dimension
            .strip_prefix("minecraft:")
            .unwrap_or(&s.dimension)
            != "the_nether"
            || s.dead
            || !s.in_world
            || s.creative
            || !s.pos.is_finite()
        {
            *self = Self::default();
            return None;
        }
        if s.using_item
            || s.vehicle.is_some()
            || s.sneaking
            || !s.on_ground
            || s.in_lava
            || s.in_water
            || s.on_fire
            || s.menu.is_some()
            || s.screen_open
        {
            return None;
        }
        let f = s.feet();
        let mut advanced = false;
        if let Some((from, to)) = self.pending.take() {
            let middle = self.middle.take();
            if f == to {
                self.failed = 0;
                if self.withdrawing {
                    self.trail.pop();
                } else {
                    // Record only traversed cells. Retreat still rechecks each
                    // step separately, even if this dry straight took one job.
                    self.trail.extend(middle);
                    advanced = true;
                }
            } else if middle == Some(f) {
                self.failed = 0;
            } else if f == from {
                self.failed += 1;
            } else {
                *self = Self::default();
            }
        }
        // Another controller may have moved since the last handoff.
        if self.trail.last().is_some_and(|p| p.dist_sqr(f) > 2) {
            *self = Self::default();
        }
        if self.failed >= 2 || !safe(w, f) {
            return None;
        }
        let armored = barter::protected(s);
        if self.trail.is_empty() && (!armored || s.count("gold_ingot") == 0) {
            return None;
        }
        let threats: Vec<_> = s
            .entities
            .iter()
            .filter(|e| e.alive)
            .filter_map(|e| {
                let r = danger(e, armored);
                (r > 0. && e.pos.distance(s.pos) <= 44. && !barter::enclosed(w, e))
                    .then_some((e.pos, r))
            })
            .collect();
        let unsafe_at = |p: BlockPos| {
            threats
                .iter()
                .any(|&(q, r)| p.bottom_center().distance(q) <= r)
        };
        if self.withdrawing
            || unsafe_at(f)
            || s.hurt_time > 0
            || s.health < 14.
            || s.damage_taken > 0.
            || s.food <= 14
            || !armored
            || self.trail.len() >= 24
        {
            self.withdrawing = true;
            while self.trail.last() == Some(&f) {
                self.trail.pop();
            }
            let Some(&back) = self.trail.last() else {
                *self = Self::default();
                return None;
            };
            if !reversible(w, f, back)
                || threats.iter().any(|&(q, r)| {
                    back.bottom_center().distance(q) <= r
                        && back.bottom_center().distance(q) < f.bottom_center().distance(q)
                })
            {
                return None;
            }
            self.pending = Some((f, back));
            return Some(walk(back));
        }
        if s.count("gold_ingot") == 0
            || s.count("ender_pearl") as i64 >= plan.i("required").unwrap_or(14)
        {
            return None;
        }
        let adults: Vec<_> = s
            .entities
            .iter()
            .filter(|e| e.short_kind() == "piglin" && e.pos.distance(s.pos) <= 16.)
            .take(16)
            .filter(|e| {
                barter::candidate(s, w, e) && crate::combat::line_of_sight(w, s.eye(), e.eye())
            })
            .collect();
        if adults.is_empty() {
            return None;
        }
        let scene = Scene::observe(s, w);
        if scene.masonry < 3 {
            return None;
        }
        let layout = scene.layout(s);
        let mut stance = s.clone();
        let mut queue = VecDeque::from([(f, f, None, 0)]);
        let mut rejected = HashSet::new();
        let mut seen = HashSet::from([f]);
        // Search only dry, reversible cardinal moves. Never drop through
        // housing floors, descend into the treasure pit or enter a hoglin pen.
        while let Some((p, hop, second, depth)) = queue.pop_front() {
            stance.pos = if p == f { s.pos } else { p.bottom_center() };
            if adults.iter().any(|e| {
                stance.pos.distance(e.pos) <= 8.
                    && barter::trade_lane(&stance, w, e.pos)
                    && crate::combat::line_of_sight(w, stance.eye(), e.eye())
                    && barter::candidate(&stance, w, e)
            }) {
                if p == f {
                    return None;
                }
                if self.trail.last() != Some(&f) {
                    self.trail.push(f);
                }
                // The normal campaign handoff stops and rescans at each
                // block. Coalesce only a proven flat, straight prefix after
                // a successful step, away from patrols and exposed ledges.
                let goal = second.filter(|&q: &BlockPos| {
                    advanced
                        && self.trail.len() < 23
                        && hop.y == f.y
                        && q.y == f.y
                        && q == hop.offset(hop.x - f.x, 0, hop.z - f.z)
                        && threats.iter().all(|&(pos, radius)| {
                            [f, hop, q]
                                .iter()
                                .all(|p| p.bottom_center().distance(pos) > radius + 3.)
                        })
                        && barter::lane(s, w, q.bottom_center())
                });
                self.middle = goal.map(|_| hop);
                let target = goal.unwrap_or(hop);
                self.pending = Some((f, target));
                return Some(walk(target));
            }
            if depth >= 14 || seen.len() >= 420 {
                continue;
            }
            for (x, z) in SIDES {
                for dy in [0, 1, -1] {
                    let q = p.offset(x, dy, z);
                    if seen.contains(&q)
                        || rejected.contains(&q)
                        || self.trail.contains(&q)
                        || unsafe_at(q)
                        || adults
                            .iter()
                            .all(|e| q.bottom_center().distance(e.pos) > 22. - depth as f64)
                    {
                        continue;
                    }
                    let blocked = match layout {
                        Layout::Treasure => {
                            q.y < f.y || scene.cage.is_some_and(|c| c.dist_sqr(q) <= 16 * 16)
                        }
                        Layout::Stable => {
                            q.y < f.y
                                || SIDES.iter().any(|&(a, b)| {
                                    w.block(q.offset(a, 0, b))
                                        .is_some_and(|v| v.id == "blackstone_wall")
                                })
                        }
                        Layout::Housing => {
                            q.y < f.y - 1 || w.block(q.down()).is_some_and(|b| b.id == "soul_sand")
                        }
                        Layout::Bridge => q.y < f.y || !air(w, q.up().up()),
                        Layout::Unknown => q.y != f.y,
                    };
                    if blocked || !safe(w, q) {
                        rejected.insert(q);
                        continue;
                    }
                    if dy == 0 || air(w, if dy > 0 { p.up().up() } else { q.up().up() }) {
                        seen.insert(q);
                        queue.push_back((
                            q,
                            if depth == 0 { q } else { hop },
                            if depth == 1 { Some(q) } else { second },
                            depth + 1,
                        ));
                        break;
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        brain::Brain,
        sim::{GridWorld, Sim},
    };

    fn pos(x: i32, z: i32) -> BlockPos {
        BlockPos::new(x, 64, z)
    }
    fn mob(id: i32, kind: &str, x: i32, z: i32) -> EntityInfo {
        EntityInfo {
            id,
            kind: format!("minecraft:{kind}"),
            alive: true,
            height: 1.95,
            width: 0.6,
            pos: pos(x, z).bottom_center(),
            ..Default::default()
        }
    }
    fn ruins() -> Sim {
        let mut w = GridWorld::flat();
        for x in -6..=16 {
            for z in -4..=4 {
                w.set(pos(x, z).down(), "polished_blackstone_bricks")
            }
        }
        let mut sim = Sim::new(w, pos(0, 0).bottom_center());
        sim.give(36, "golden_boots", 1);
        sim.give(0, "gold_ingot", 5);
        sim.entities.push(mob(1, "piglin", 12, 0));
        sim
    }
    fn nether(sim: &Sim) -> Snapshot {
        Snapshot {
            dimension: "minecraft:the_nether".into(),
            ..sim.snapshot()
        }
    }
    fn step(policy: &mut Bastion, sim: &Sim) -> Option<(String, Json)> {
        policy.next(&nether(sim), &sim.world, &Json::obj())
    }
    #[test]
    fn navigates_until_barter_has_a_dry_lane() {
        let mut sim = ruins();
        sim.world.set(pos(4, 3).up(), "smooth_quartz");
        let mut policy = Bastion::default();
        let mut brain = Brain::new("local", "1".into());
        for _ in 0..9 {
            let Some((tool, a)) = step(&mut policy, &sim) else {
                break;
            };
            assert_eq!(tool, "baritone.goto");
            for flag in [
                "allowBreak",
                "allowPlace",
                "allowParkour",
                "allowSprint",
                "allowWater",
            ] {
                assert_eq!(a.b(flag), Some(false));
            }
            let s = nether(&sim);
            let goal = BlockPos::new(
                a.i("x").unwrap() as i32,
                a.i("y").unwrap() as i32,
                a.i("z").unwrap() as i32,
            );
            if goal.manhattan(s.feet()) == 2 {
                assert_eq!(goal.y, s.feet().y);
                assert!(goal.x == s.feet().x || goal.z == s.feet().z);
                assert!(barter::lane(&s, &sim.world, goal.bottom_center()));
            } else {
                assert_eq!(goal.manhattan(s.feet()), 1);
            }
            brain.call(&tool, &a, &s, &sim.world);
            for _ in 0..50 {
                let ctrl = brain.tick(&nether(&sim), &sim.world);
                sim.apply(&ctrl);
                if sim.pos.block() == goal {
                    break;
                }
            }
            assert_eq!(sim.pos.block(), goal);
        }
        assert!(barter::lane(&nether(&sim), &sim.world, sim.entities[0].pos));
        assert_eq!((sim.broken, sim.placed), (0, 0));
    }

    #[test]
    fn first_surface_only_and_template_cues() {
        let mut sim = ruins();
        let mark = pos(0, 4).up();
        for (id, layout) in [
            ("quartz_block", Layout::Bridge),
            ("nether_wart", Layout::Housing),
            ("spawner", Layout::Treasure),
            ("blackstone_wall", Layout::Stable),
        ] {
            sim.world.set(mark, id);
            sim.entities.push(mob(2, "hoglin", -18, 0));
            let s = nether(&sim);
            assert_eq!(Scene::observe(&s, &sim.world).layout(&s), layout);
            sim.entities.pop();
        }
        sim.world.set(mark, "gold_block");
        assert!(
            Scene::observe(&nether(&sim), &sim.world)
                .gold
                .contains(&mark)
        );
        sim.world.set(pos(0, 3).up(), "blackstone");
        assert!(Scene::observe(&nether(&sim), &sim.world).gold.is_empty());
        sim.world = GridWorld::flat();
        assert!(step(&mut Bastion::default(), &sim).is_none());
    }

    #[test]
    fn chooses_layout_specific_detours_and_avoids_treasure_core() {
        // A low beam is fine for a flat courtyard, but not at the exposed bridge.
        let mut sim = ruins();
        sim.world.set(pos(1, 0).up().up(), "basalt");
        let cue = pos(0, 4).up();
        sim.world.set(cue, "nether_wart");
        assert_eq!(
            step(&mut Bastion::default(), &sim).unwrap().1.i("x"),
            Some(1)
        );
        sim.world.set(cue, "smooth_quartz");
        assert_ne!(
            step(&mut Bastion::default(), &sim).unwrap().1.i("z"),
            Some(0)
        );
        sim.world.set(cue, "spawner");
        assert!(step(&mut Bastion::default(), &sim).is_none());
        sim.world.set(cue, "air");
        sim.world.set(pos(1, 1), "blackstone_wall");
        sim.entities.push(mob(2, "hoglin", -18, 0));
        assert_eq!(
            step(&mut Bastion::default(), &sim).unwrap().1.i("z"),
            Some(-1)
        );
    }

    #[test]
    fn rejects_unsupported_hazardous_and_unknown_crossings() {
        for id in ["lava", "magma_block", "fire", "soul_fire", "gravel", "air"] {
            let mut sim = ruins();
            for z in -18..=18 {
                let p = pos(3, z);
                if id.ends_with("fire") {
                    sim.world.set(p, id)
                } else {
                    sim.world.set(p.down(), id)
                }
                if id == "air" {
                    sim.world.set(p.down().down(), "air")
                }
            }
            assert!(step(&mut Bastion::default(), &sim).is_none(), "{id}");
        }
        let mut sim = ruins();
        sim.world.limit = 4;
        assert!(step(&mut Bastion::default(), &sim).is_none());
    }

    #[test]
    fn aborts_on_competition_babies_bad_armor_and_anger() {
        for kind in ["piglin_brute", "piglin", "player", "hoglin", "ghast"] {
            let mut sim = ruins();
            sim.entities.push(mob(2, kind, 13, 1));
            assert!(step(&mut Bastion::default(), &sim).is_none(), "{kind}");
        }
        let mut sim = ruins();
        sim.entities[0].height = 0.98;
        assert!(step(&mut Bastion::default(), &sim).is_none());
        sim.entities[0].height = 1.95;
        sim.entities[0].targeting_me = true;
        assert!(step(&mut Bastion::default(), &sim).is_none());
        sim.entities[0].targeting_me = false;
        sim.inventory[36] = None;
        assert!(step(&mut Bastion::default(), &sim).is_none());
    }

    #[test]
    fn straight_approach_retains_each_retreat_cell_and_rejects_damaged_floor() {
        for cut in [true, false] {
            let mut sim = ruins();
            let mut route = Bastion::default();
            assert_eq!(step(&mut route, &sim).unwrap().1.i("x"), Some(1));
            sim.pos = pos(1, 0).bottom_center();
            assert_eq!(step(&mut route, &sim).unwrap().1.i("x"), Some(3));
            sim.pos = pos(3, 0).bottom_center();
            sim.entities.push(mob(2, "piglin_brute", 8, 0));
            if cut {
                sim.world.set(pos(2, 0).down(), "lava");
            }
            assert_eq!(
                step(&mut route, &sim).and_then(|(_, a)| a.i("x")),
                (!cut).then_some(2)
            );
        }
    }

    #[test]
    fn shortened_straight_does_not_record_an_unreached_cell() {
        let mut sim = ruins();
        let mut route = Bastion::default();
        step(&mut route, &sim).unwrap();
        sim.pos = pos(1, 0).bottom_center();
        assert_eq!(step(&mut route, &sim).unwrap().1.i("x"), Some(3));
        sim.pos = pos(2, 0).bottom_center();
        sim.entities.push(mob(2, "piglin_brute", 8, 0));
        assert_eq!(step(&mut route, &sim).unwrap().1.i("x"), Some(1));
    }

    #[test]
    fn rechecks_retreat_and_bounds_repeated_failures() {
        for cut in [true, false] {
            let mut sim = ruins();
            let mut route = Bastion::default();
            assert_eq!(step(&mut route, &sim).unwrap().1.i("x"), Some(1));
            sim.pos = pos(1, 0).bottom_center();
            sim.entities.push(mob(2, "piglin_brute", 7, 0));
            if cut {
                sim.world.set(pos(0, 0).down(), "lava")
            }
            assert_eq!(
                step(&mut route, &sim).and_then(|(_, a)| a.i("x")),
                (!cut).then_some(0)
            );
        }
        let sim = ruins();
        let mut route = Bastion::default();
        assert!(step(&mut route, &sim).is_some());
        assert!(step(&mut route, &sim).is_some());
        assert!(step(&mut route, &sim).is_none());
    }
}
