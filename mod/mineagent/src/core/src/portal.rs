//! Plan one overworld portal step. Builder verifies every placement; only
//! observed portal blocks in the world constitute a successful ignition.
mod casting;
mod recovery;
pub(crate) use recovery::{Memory, find_frame};
mod alcove;
pub(crate) use alcove::Alcove;
pub(crate) use casting::{Casting, hint as casting_hint};
use crate::{
    blocks::BlockView,
    builder::Builder,
    geom::{Aabb, BlockPos},
    inventory::is_throwaway,
    json::Json,
    snapshot::Snapshot,
};

type Step = (String, Json);
const RIM: [(i32, i32); 10] = [
    (1, 0),
    (2, 0),
    (0, 1),
    (3, 1),
    (0, 2),
    (3, 2),
    (0, 3),
    (3, 3),
    (1, 4),
    (2, 4),
];
// Builder must see the *upper* face to stack another block. The three
// ascending steps behind the portal let it reach the pillars and lintel.
// One top corner supports the two horizontal placements.
const SUPPORTS: [(i32, i32, i32); 9] = [
    (0, 0, 0),
    (3, 0, 0),
    (3, 0, 1),
    (2, 0, 1),
    (1, 0, 1),
    (2, 1, 1),
    (1, 1, 1),
    (1, 2, 1),
    (0, 4, 0),
];

#[derive(Clone, Copy)]
struct Site {
    base: BlockPos,
    axis: (i32, i32),
}
fn coords(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}
fn safe_floor(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && b.standable() && !b.falls)
}
fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.is_air())
}
impl Site {
    fn at(self, x: i32, y: i32, z: i32) -> BlockPos {
        let (a, b) = self.axis;
        self.base.offset(a * x - b * z, y, b * x + a * z)
    }
    fn rim(self) -> impl Iterator<Item = BlockPos> {
        RIM.into_iter().map(move |(x, y)| self.at(x, y, 0))
    }
    fn aperture(self, s: &Snapshot, w: &dyn BlockView) -> bool {
        (1..=2).all(|x| {
            (1..=3).all(|y| {
                let p = self.at(x, y, 0);
                clear(w, p) && !occupied(s, p)
            })
        })
    }

    fn light(self, s: &Snapshot, w: &dyn BlockView, igniter: &str) -> Option<Step> {
        if !self.aperture(s, w) {
            // A builder can finish while straddling the aperture. Step
            // outside before lighting, never click into a blocked frame.
            if (1..=2).any(|x| (1..=3).any(|y| {
                let p = self.at(x, y, 0);
                !clear(w, p) || s.entities.iter().any(|e| e.alive && e.short_kind() != "item"
                    && Aabb::block(p).intersects(&e.aabb()))
            })) { return None; }
            return self.approach(s, w);
        }
        for x in [1, 2] {
            let p = self.at(x, 0, 0);
            let args = coords(p).with("face", "up");
            if crate::utility::command("world.use_block", &args, s, w)?
                .0
                .get("error")
                .is_none()
            {
                return Some(
                    if s.held().is_some_and(|i| {
                        i.short() == igniter && i.count > 0 && i.durability_left() != Some(0)
                    }) {
                        ("world.use_block".into(), args)
                    } else {
                        (
                            "inventory.ensure_hotbar".into(),
                            Json::obj().with("item", igniter),
                        )
                    },
                );
            }
        }
        self.approach(s, w)
    }

    // A damaged rim with exposed supports can be patched from the bank.
    // Preserve all ten cells in the blueprint for revalidation and memory.
    fn patch(self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !self.aperture(s, w) || !safe_floor(w, s.feet().down()) || s.on_fire {
            return None;
        }
        for x in 1..=2 {
            if !safe_floor(w, self.at(x, -1, 0)) {
                return None;
            }
        }
        for p in self.rim() {
            let b = w.block(p)?;
            if b.id == "obsidian" {
                continue;
            }
            if !b.is_air() || occupied(s, p) {
                return None;
            }
            for (dx, dy, dz) in [(1,0,0),(-1,0,0),(0,0,1),(0,0,-1),(0,1,0),(0,-1,0)] {
                let near = w.block(p.offset(dx, dy, dz))?;
                if near.dangerous || near.fluid != crate::blocks::Fluid::None || dy == 1 && near.falls {
                    return None;
                }
            }
        }
        let rows: Vec<_> = self.rim().map(|p| coords(p).with("block", "obsidian")).collect();
        let args = Json::obj().with("cells", rows).with("timeoutSeconds", 30);
        let b = Builder::start("baritone.build", &args, s, w).ok()?;
        (!b.finished() && b.directly_reachable(s, w)).then(|| ("baritone.build".into(), args))
    }

    fn blueprint(self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.plan(s, w, false)
    }

    fn plan(self, s: &Snapshot, w: &dyn BlockView, terrace: bool) -> Option<Step> {
        if !self.aperture(s, w) {
            return None;
        }
        let mut fill = Vec::new();
        // Solid foundation, access from the front, clear stair headroom.
        for x in 0..4 {
            for z in -1..=1 {
                let p = self.at(x, 0, z);
                let mut floor = p.down();
                while !safe_floor(w, floor) {
                    // Only shallow air over known solid ground. Never span a
                    // hole, cover water or replace a hillside block.
                    if !terrace || p.y - floor.y > 2 || fill.len() >= 16
                        || !clear(w, floor) || occupied(s, floor)
                        || [(1,0),(-1,0),(0,1),(0,-1)].into_iter().any(|(dx,dz)|
                            w.block(floor.offset(dx,0,dz)).is_none_or(|b|
                                b.dangerous || b.fluid != crate::blocks::Fluid::None))
                    { return None; }
                    fill.push(floor);
                    floor = floor.down();
                }
                if terrace && w.block(floor).is_none_or(|b| b.fluid != crate::blocks::Fluid::None) {
                    return None;
                }
                if z < 0 && !(clear(w, p) && clear(w, p.up())) {
                    return None;
                }
                if z > 0 {
                    let high = if x == 0 { 0 } else { 4 - x };
                    for y in high..=(high + 2) {
                        if !clear(w, p.offset(0, y, 0)) {
                            return None;
                        }
                    }
                }
            }
        }
        let mut rows = Vec::new();
        let max_stock = 9 + fill.len() as u32;
        let mut stock = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|i| is_throwaway(&i.id))
            .flat_map(|i| std::iter::repeat_n(i.id.as_str(), i.count.min(max_stock) as usize));
        // The builder also sorts by height, confirming every foundation
        // placement before starting either the stair or the frame.
        fill.sort_by_key(|p| p.y);
        for p in fill {
            rows.push(coords(p).with("block", stock.next()?));
        }
        for (x, y, z) in SUPPORTS {
            let p = self.at(x, y, z);
            if safe_floor(w, p) {
                continue;
            }
            if !clear(w, p) || occupied(s, p) {
                return None;
            }
            rows.push(coords(p).with("block", stock.next()?));
        }
        for p in self.rim() {
            if occupied(s, p) {
                return None;
            }
            rows.push(coords(p).with("block", "obsidian"));
        }
        let args = Json::obj().with("cells", rows).with("timeoutSeconds", 180);
        let b = Builder::start("baritone.build", &args, s, w).ok()?;
        (!b.finished()).then(|| ("baritone.build".into(), args))
    }
}

// A few blocks of relief can invalidate every flat 4x3 site on a hill.
// Allow the player to stand on the access row and level a nearby slope
// only during fresh, funded, solo credits runs. Never bypass a known frame.
pub(crate) fn terrace(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Step> {
    let f = s.feet();
    if stage.s("goal") != Some("credits") || stage.b("freshWorld") != Some(true)
        || stage.b("allowPlace") == Some(false) || stage.b("explore") == Some(false)
        || !s.integrated || !s.in_world || !s.on_ground || s.dead || s.creative || s.screen_open
        || s.menu.is_some() || s.using_item || s.vehicle.is_some() || s.in_water || s.in_lava
        || s.gliding || s.on_fire || s.health < 16. || s.food < 12 || s.damage_taken > 0.
        || s.hurt_time > 0 || !s.pos.is_finite() || f.y < 48 || !safe_floor(w, f.down())
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player"
            || e.alive && (e.hostile || e.targeting_me || e.fuse_lit) && e.pos.distance_sqr(s.pos) < 144.)
        || s.count("obsidian") < 10 || crate::speedcast::igniter(s).is_none()
    {
        return None;
    }
    let mut best = None;
    let mut cost = usize::MAX;
    for d in [1, 2] {
        for (a, b) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            for shift in [1, 2, 0, 3] {
                let base = f.offset(-a * shift - b * d, 0, -b * shift + a * d);
                let site = Site { base, axis: (a, b) };
                if let Some(step) = site.plan(s, w, true) {
                    let count = step.1.get("cells")?.as_array()?.len();
                    if count < cost {
                        cost = count;
                        best = Some(step);
                    }
                }
            }
        }
    }
    best
}

fn occupied(s: &Snapshot, p: BlockPos) -> bool {
    let bounds = Aabb::block(p);
    bounds.intersects(&Aabb::entity(s.pos, 0.6, 1.8))
        || s.entities
            .iter()
            .any(|e| e.alive && e.short_kind() != "item" && e.aabb().intersects(&bounds))
}

pub fn next(s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
    if s.dead
        || !s.in_world
        || s.screen_open
        || s.menu.is_some()
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
    {
        return None;
    }
    let igniter = ["flint_and_steel", "fire_charge"].into_iter().find(|&id| {
        s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short() == id && i.count > 0 && i.durability_left() != Some(0))
    })?;
    let stock = s.count("obsidian");
    let mut sites = vec![];
    let f = s.feet();
    let axes = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    // Find earlier builds even if the builder ended on top of a step.
    for y in -5..=1 {
        for x in -5..=5 {
            for z in -5..=5 {
                let p = f.offset(x, y, z);
                let Some(b) = w.block(p) else {
                    continue;
                };
                if b.id == "nether_portal" {
                    return None;
                }
                if b.id != "obsidian" {
                    continue;
                }
                for axis in axes {
                    // An intact pair of columns can identify the base even
                    // when neither bottom block survived. Ignore massive
                    // obsidian floors and unpaired scraps.
                    if stock >= 2 && y >= -3
                        && clear(w, p.offset(axis.0, -1, axis.1))
                        && clear(w, p.offset(2 * axis.0, -1, 2 * axis.1))
                        && w.block(p.offset(3 * axis.0, 0, 3 * axis.1)).is_some_and(|b| b.id == "obsidian")
                    {
                        let site = Site { base: p.down(), axis };
                        if site.rim().skip(2).all(|q| w.block(q).is_some_and(|b| b.id == "obsidian")) {
                            sites.push((8, site));
                        }
                    }
                    let site = Site {
                        base: p.offset(-axis.0, 0, -axis.1),
                        axis,
                    };
                    let count = site
                        .rim()
                        .filter(|&q| w.block(q).is_some_and(|b| b.id == "obsidian"))
                        .count();
                    if count >= 2 {
                        sites.push((count, site));
                    }
                }
            }
        }
    }
    sites.sort_by_key(|(n, site)| (10 - n, site.base.dist_sqr(f)));
    if let Some((10, site)) = sites.first() {
        return site.light(s, w, igniter);
    }
    for (n, site) in sites {
        if stock >= 10 - n as u32 {
            if n >= 7 && let Some(action) = site.patch(s, w) {
                return Some(action);
            }
            if let Some(action) = site.blueprint(s, w) {
                return Some(action);
            }
        }
    }
    if stock < 10 {
        return None;
    }
    for d in 2..=4 {
        for axis in axes {
            for shift in [1, 2, 0, 3] {
                let base = f.offset(
                    -axis.0 * shift - axis.1 * d,
                    0,
                    -axis.1 * shift + axis.0 * d,
                );
                if let Some(action) = (Site { base, axis }).blueprint(s, w) {
                    return Some(action);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::Crosshair,
    };
    fn equipped() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "obsidian", 10);
        sim.give(1, "cobblestone", 9);
        sim.give(2, "flint_and_steel", 1);
        sim
    }
    fn frame(sim: &mut Sim, axis: (i32, i32)) -> Site {
        let site = Site {
            axis,
            base: sim
                .pos
                .block()
                .offset(-axis.0 - 2 * axis.1, 0, -axis.1 + 2 * axis.0),
        };
        for p in site.rim() {
            sim.world.set(p, "obsidian");
        }
        sim.inventory[0] = None;
        sim.inventory[1] = None;
        site
    }
    #[test]
    fn lit_gate_uses_the_supported_row_from_scaffold_or_lintel() {
        for axis in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut sim = equipped();
            let site = frame(&mut sim,axis);
            for (x,y,z) in SUPPORTS { sim.world.set(site.at(x,y,z),"cobblestone"); }
            for x in 1..=2 {
                for y in 1..=3 { sim.world.set(site.at(x,y,0),"nether_portal"); }
            }
            let mut policy = crate::endgame::Endgame::default();
            let plan = Json::obj().with("kind","enter_portal")
                .with("observedAt",site.at(2,3,0).arr());
            for (start,drop) in [(site.at(1,3,1),1),(site.at(2,3,1),1),(site.at(2,5,0),2)] {
                sim.pos = start.bottom_center();
                let mut s = sim.snapshot();
                s.on_ground = true;
                let (tool,args) = policy.next(&s,&sim.world,&plan)
                    .unwrap_or_else(|| panic!("missing gate route from {start:?} for {axis:?}"));
                assert_eq!(tool,"baritone.goto");
                let target = BlockPos::new(args.i("x").unwrap() as i32,
                    args.i("y").unwrap() as i32,args.i("z").unwrap() as i32);
                assert!([site.at(1,1,0),site.at(2,1,0)].contains(&target),"{args}");
                assert_eq!(args.i("maxFall"),Some(drop));
                for flag in ["allowBreak","allowPlace","allowSprint","allowParkour","allowWater"] {
                    assert_eq!(args.b(flag),Some(false),"{args}");
                }
            }
            sim.pos=site.at(2,1,0).bottom_center();
            assert_eq!(policy.next(&sim.snapshot(),&sim.world,&plan).unwrap().0,"game.get_state");
            sim.pos=site.at(1,3,1).bottom_center();
            for x in 1..=2 { sim.world.set(site.at(x,0,0),"lava"); }
            assert!(policy.next(&sim.snapshot(),&sim.world,&plan).is_none());
        }
    }

    #[test]
    fn no_click_on_incomplete_occupied_or_already_active_frame() {
        for axis in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut sim = equipped();
            let f = frame(&mut sim, axis);
            let p = f.at(1, 1, 0);
            for id in ["water", "fire", "stone", "nether_portal"] {
                sim.world.set(p, id);
                assert!(next(&sim.snapshot(), &sim.world).is_none());
            }
            sim.world.set(p, "air");
            sim.world.set(f.at(2, 4, 0), "crying_obsidian");
            assert!(next(&sim.snapshot(), &sim.world).is_none());
        }
    }
    #[test]
    fn observed_rim_then_real_top_face_then_observed_aperture() {
        for axis in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let mut sim = equipped();
            let f = frame(&mut sim, axis);
            let (tool, a) = next(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(tool, "inventory.ensure_hotbar");
            assert_eq!(a.s("item"), Some("flint_and_steel"));
            sim.selected = 2;
            let (tool, a) = next(&sim.snapshot(), &sim.world).unwrap();
            assert_eq!(tool, "world.use_block");
            assert_eq!(a.s("face"), Some("up"));
            let mut s = sim.snapshot();
            let pos = BlockPos::new(
                a.i("x").unwrap() as _,
                a.i("y").unwrap() as _,
                a.i("z").unwrap() as _,
            );
            assert!([f.at(1, 0, 0), f.at(2, 0, 0)].contains(&pos));
            s.crosshair = Some(Crosshair::Block {
                pos,
                face: [0, 1, 0],
            });
            let (_, c) = crate::utility::command(&tool, &a, &s, &sim.world).unwrap();
            assert!(c.use_click);
            assert!(next(&s, &sim.world).is_some());
            sim.world.set(pos.up(), "nether_portal");
            assert!(next(&s, &sim.world).is_none());
        }
    }
    #[test]
    fn stock_and_foundation_preflight() {
        let mut sim = equipped();
        for i in 0..3 {
            let item = sim.inventory[i].take();
            assert!(next(&sim.snapshot(), &sim.world).is_none());
            sim.inventory[i] = item;
        }
        sim.give(1, "stone", 5);
        sim.give(11, "dirt", 4);
        let (tool, a) = next(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(tool, "baritone.build");
        let rows = a.get("cells").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), 19);
        assert_eq!(
            rows.iter()
                .filter(|r| r.s("block") == Some("obsidian"))
                .count(),
            10
        );
        assert!(rows.iter().all(|r| r.get("replace").is_none()));
        sim.world.limit = 1;
        assert!(next(&sim.snapshot(), &sim.world).is_none());
        sim.world.limit = 32;
        sim.world.ground = 30;
        assert!(next(&sim.snapshot(), &sim.world).is_none());
    }
    #[test]
    fn hillside_terrace_uses_supported_air_only_and_budgets_the_whole_frame() {
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        for axis in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
            let mut sim = equipped();
            sim.give(1, "cobblestone", 19);
            sim.world.ground = 50;
            let site = Site {
                base: sim.pos.block().offset(-axis.0 * 3 - axis.1, 0, -axis.1 * 3 + axis.0),
                axis,
            };
            // Replay the mine-exit slope, including one natural bottom
            // corner and eleven air cells above the uneven dirt floor.
            for (x, depths) in [[2,2,2], [1,1,2], [0,0,1], [0,0,0]].into_iter().enumerate() {
                for (z, depth) in depths.into_iter().enumerate() {
                    sim.world.set(site.at(x as i32, -1-depth, z as i32 - 1), "dirt");
                }
            }
            sim.world.set(site.at(3, 0, 0), "grass_block");
            let mut s = sim.snapshot();
            s.integrated = true;
            s.food = 15;
            assert!(next(&s, &sim.world).is_none());
            let (tool, args) = terrace(&s, &sim.world, &stage).unwrap();
            assert_eq!(tool, "baritone.build");
            let rows = args.get("cells").unwrap().as_array().unwrap();
            assert_eq!(rows.len(), 29);
            assert_eq!(rows.iter().filter(|r| r.i("y").unwrap() < 64).count(), 11);
            assert_eq!(rows.iter().filter(|r| r.s("block") == Some("obsidian")).count(), 10);
            assert!(rows.iter().all(|r| r.get("replace").is_none()));
            assert!(terrace(&s, &sim.world, &stage.clone().with("allowPlace", false)).is_none());
            s.inventory[1].as_mut().unwrap().count = 18;
            assert!(terrace(&s, &sim.world, &stage).is_none());
            s.inventory[1].as_mut().unwrap().count = 19;
            for hazard in ["air", "gravel", "water", "lava"] {
                sim.world.set(site.at(0, -3, 0), hazard);
                assert!(terrace(&s, &sim.world, &stage).is_none(), "{hazard}");
            }
        }
    }

    #[test]
    fn exposed_repairs_reuse_columns_without_scaffolding() {
        for axis in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            for holes in [1, 2] {
                let mut sim = equipped();
                let site = frame(&mut sim, axis);
                for p in site.rim().take(holes) {
                    sim.world.set(p, "air");
                }
                sim.give(0, "obsidian", holes as u32);
                let plan = next(&sim.snapshot(), &sim.world).unwrap();
                assert_eq!(plan.1.get("cells").unwrap().as_array().unwrap().len(), 10);
                exercise_plan(sim, holes as u64, plan);
            }
        }
    }

    #[test]
    fn repair_requires_both_stock_and_visible_dry_support() {
        let mut sim = equipped();
        let site = frame(&mut sim, (1, 0));
        let a = site.at(1, 0, 0);
        let b = site.at(2, 0, 0);
        sim.world.set(a, "air");
        sim.world.set(b, "air");
        sim.give(0, "obsidian", 1);
        assert!(next(&sim.snapshot(), &sim.world).is_none());
        sim.give(0, "obsidian", 2);
        for (p, id) in [(a.down(), "air"), (a, "crying_obsidian"),
                        (a.up(), "stone"), (a.offset(0, 0, -1), "lava"),
                        (a.offset(0, 0, -1), "stone")] {
            sim.world.set(p, id);
            assert!(next(&sim.snapshot(), &sim.world).is_none(), "{p:?} {id}");
            sim.world.set(p, if p == a.down() { "stone" } else { "air" });
        }
    }

    #[test]
    fn resumes_a_partially_built_rim_with_mixed_stock() {
        let mut sim = equipped();
        let site = Site {
            base: BlockPos::new(-1, 64, 2),
            axis: (1, 0),
        };
        for p in site.rim().take(6) {
            sim.world.set(p, "obsidian");
        }
        sim.give(0, "obsidian", 4);
        sim.give(2, "fire_charge", 1);
        let (tool, a) = next(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(tool, "baritone.build");
        let builder = Builder::start(&tool, &a, &sim.snapshot(), &sim.world).unwrap();
        let status = builder.status();
        assert_eq!(
            status
                .get("materials")
                .unwrap()
                .get("minecraft:obsidian")
                .unwrap()
                .i("remaining"),
            Some(4)
        );
        for p in site.rim() {
            sim.world.set(p, "obsidian");
        }
        assert_eq!(
            next(&sim.snapshot(), &sim.world).unwrap().1.s("item"),
            Some("fire_charge")
        );
    }
    #[test]
    fn builder_can_reach_lintel_without_creative_flight() {
        exercise_builder(equipped(),19);
    }

    pub(super) fn exercise_builder(sim:Sim,placements:u64) {
        let plan = next(&sim.snapshot(), &sim.world).unwrap();
        exercise_plan(sim, placements, plan);
    }

    pub(super) fn exercise_plan(mut sim: Sim, placements: u64, (tool, a): Step) {
        let mut builder = Builder::start(&tool, &a, &sim.snapshot(), &sim.world).unwrap();
        let mut updates = vec![];
        for _ in 0..900 {
            let mut s = sim.snapshot();
            s.block_updates = std::mem::take(&mut updates);
            let c = builder.tick(&s, &sim.world);
            if builder.finished() {
                break;
            }
            let held = sim.selected as usize;
            // Sim only allows throwaway blocks. Keep its real raycast, collision
            // and inventory accounting; restore the actual material after the click.
            let obs = c.use_click && s.held().is_some_and(|i| i.short() == "obsidian");
            if obs {
                sim.inventory[held].as_mut().unwrap().id = "minecraft:stone".into();
            }
            let before = sim.placed;
            sim.apply(&c);
            if obs && let Some(item) = &mut sim.inventory[held] {
                item.id = "minecraft:obsidian".into();
            }
            if sim.placed > before {
                let Some(Crosshair::Block { pos, face }) = s.crosshair else {
                    panic!()
                };
                let dest = pos.offset(face[0], face[1], face[2]);
                if obs {
                    assert_eq!(sim.world.state(dest), "minecraft:stone");
                    sim.world.set(dest, "minecraft:obsidian");
                }
                updates.push((dest, sim.world.state(dest)));
            }
        }
        let status = builder.status();
        assert_eq!(
            status.b("completed"),
            Some(true),
            "after {} at {:?}: {} {:?} {:?}",
            sim.placed,
            sim.pos,
            status.s("phase").unwrap_or("?"),
            status.get("target"),
            status.s("reason")
        );
        assert_eq!(sim.placed, placements);
        assert_eq!(sim.broken, 0);
        assert_eq!(sim.snapshot().count("obsidian"), 0);
        for _ in 0..12 {
            if sim.on_ground {
                break;
            }
            sim.apply(&crate::snapshot::Controls::idle());
        }
        assert_ne!(
            next(&sim.snapshot(), &sim.world).unwrap().0,
            "baritone.build"
        );
    }
}
