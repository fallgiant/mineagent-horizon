//! Emergency cover built from the player's standing position. Keep a two-high
//! walk-out route even if construction stops after any individual placement.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    builder::Builder,
    geom::{Aabb, BlockPos},
    inventory::{is_throwaway, normalize},
    snapshot::{MAIN, Snapshot},
};

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn solid(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.full() && !b.dangerous && !b.unsafe_floor && !b.falls && b.fluid == Fluid::None
    })
}

fn empty(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.is_air() && b.fluid == Fluid::None && !b.dangerous)
        && !s
            .entities
            .iter()
            .any(|e| e.alive && e.short_kind() != "item" && e.aabb().intersects(&Aabb::block(p)))
}

fn walkable(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    solid(w, p.down()) && empty(s, w, p) && empty(s, w, p.up())
}

// A side face at ceiling height or the underside of an overhang is visible
// from inside. Clicking on top of a two-high wall would require leaving cover.
fn roof_support(w: &dyn BlockView, p: BlockPos) -> bool {
    solid(w, p.up()) || SIDES.iter().any(|&(x, z)| solid(w, p.offset(x, 0, z)))
}

pub fn plan(s: &Snapshot, w: &dyn BlockView, args: &Json) -> Result<Json, String> {
    let p = s.feet();
    if !s.in_world
        || s.dead
        || !s.on_ground
        || s.in_water
        || s.eye_in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || s.screen_open
        || s.menu.is_some()
        || (s.pos.y - p.y as f64).abs() > 0.001
        || p.y <= w.min_y()
        || p.y > w.max_y() - 3
        || (s.block_reach > 0. && s.block_reach < 2.2)
        || !walkable(s, w, p)
    {
        return Err("shelter requires dry, clear, level footing and room to stand".into());
    }
    let roof = match args.get("roof") {
        None => None,
        Some(Json::Bool(v)) => Some(*v),
        _ => return Err("roof must be boolean".into()),
    };
    let requested = match args.get("block") {
        None => None,
        Some(Json::Str(id)) => Some(normalize(id)),
        _ => return Err("block must be a material id".into()),
    };
    let mut stock = MAIN
        .filter_map(|i| s.item(i))
        .filter(|it| {
            it.count > 0
                && requested
                    .as_ref()
                    .map_or_else(|| is_throwaway(&it.id), |id| id == &it.id)
        })
        .flat_map(|it| {
            std::iter::repeat_n(
                &it.id,
                if s.creative {
                    7
                } else {
                    it.count.min(7) as usize
                },
            )
        });

    // Put the most exposed wall first within each builder layer. Prefer an
    // exit whose entire approach stays far from the closest threat.
    let mut sides = SIDES.map(|(x, z)| {
        let near = p.offset(x, 0, z);
        let far = p.offset(2 * x, 0, 2 * z);
        let distance = s
            .entities
            .iter()
            .filter(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit))
            .map(|e| {
                e.pos
                    .distance_sqr(near.center())
                    .min(e.pos.distance_sqr(far.center()))
            })
            .fold(f64::INFINITY, f64::min);
        (near, far, distance)
    });
    sides.sort_by(|a, b| a.2.total_cmp(&b.2));
    // If the player straddles a boundary, only that direction can stay
    // open. Straddling a corner leaves two conflicting walls and fails below.
    let body = Aabb::entity(s.pos, 0.6, 1.8);
    let overlap = sides
        .iter()
        .find(|(q, _, _)| body.intersects(&Aabb::block(*q)));
    let &(exit, beyond, _) = sides
        .iter()
        .rev()
        .find(|&&(a, b, distance)| {
            overlap.is_none_or(|side| side.0 == a)
                && distance > 2.25
                && walkable(s, w, a)
                && walkable(s, w, b)
        })
        .ok_or("no clear two-block shelter exit")?;

    let mut positions = Vec::new();
    for (side, _, _) in sides {
        if side == exit {
            continue;
        }
        for q in [side, side.up()] {
            if body.intersects(&Aabb::block(q)) {
                return Err("move fully inside a block before building shelter".into());
            }
            if solid(w, q) {
                continue;
            }
            if !empty(s, w, q) || (q == side && !solid(w, q.down())) {
                return Err(format!("unsafe or obstructed shelter wall {:?}", q.arr()));
            }
            positions.push(q);
        }
    }
    let top = p.up().up();
    let covered = solid(w, top);
    if !covered && !empty(s, w, top) {
        return Err("unsafe shelter ceiling".into());
    }
    let add_roof = !covered && roof != Some(false) && roof_support(w, top);
    if roof == Some(true) && !covered && !add_roof {
        return Err("roof needs a reachable overhead support".into());
    }
    let mut cells = Vec::new();
    let mut roofed = covered;
    for q in positions.into_iter().chain(add_roof.then_some(top)) {
        let Some(block) = stock.next() else {
            if q == top && roof.is_none() {
                break;
            }
            return Err("missing_materials for shelter".into());
        };
        roofed |= q == top;
        cells.push(
            Json::obj()
                .with("x", q.x)
                .with("y", q.y)
                .with("z", q.z)
                .with("block", block),
        );
    }
    if cells.is_empty() {
        return Err("already sheltered".into());
    }
    let a = Json::obj()
        .with("cells", cells)
        .with("exit", exit.arr())
        .with("beyond", beyond.arr())
        .with("roofed", roofed)
        .with(
            "timeoutSeconds",
            args.get("timeoutSeconds")
                .cloned()
                .unwrap_or(Json::Num(15.)),
        );
    // Keep material, coordinate, timeout and anchoring rules owned by Builder.
    let builder = Builder::start("baritone.build", &a, s, w)?;
    if builder.finished() {
        return Err(builder
            .status()
            .s("reason")
            .unwrap_or("invalid shelter")
            .into());
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn setup() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(11, "cobblestone", 4);
        sim.give(12, "dirt", 3);
        sim
    }

    #[test]
    fn builds_in_place_with_escape_at_every_step() {
        for roof in [false, true] {
            let mut sim = setup();
            let start = sim.pos;
            let p = start.block();
            for z in [-1., 0., 1.] {
                sim.entities.push(EntityInfo {
                    alive: true,
                    hostile: true,
                    kind: "zombie".into(),
                    pos: Vec3::new(3.5, 64., z + 0.5),
                    ..Default::default()
                });
            }
            if roof {
                sim.world.set(p.offset(1, 2, 0), "minecraft:stone");
            }
            let a = plan(&sim.snapshot(), &sim.world, &Json::obj()).unwrap();
            assert_eq!(a.b("roofed"), Some(roof));
            assert_eq!(a.get("exit"), Some(&Json::from(p.offset(-1, 0, 0).arr())));
            let mut builder =
                Builder::start("baritone.build", &a, &sim.snapshot(), &sim.world).unwrap();
            let mut updates = vec![];
            for _ in 0..100 {
                let mut s = sim.snapshot();
                s.block_updates = std::mem::take(&mut updates);
                let input = builder.tick(&s, &sim.world);
                if builder.finished() {
                    break;
                }
                let before = sim.placed;
                sim.apply(&input);
                if before != sim.placed {
                    for (&q, state) in &sim.world.blocks {
                        updates.push((q, state.clone()));
                    }
                }
                assert_eq!(sim.pos, start);
                for x in -2..=0 {
                    assert!(walkable(&sim.snapshot(), &sim.world, p.offset(x, 0, 0)));
                }
            }
            assert_eq!(
                builder.status().b("completed"),
                Some(true),
                "{}",
                builder.status().to_string()
            );
            assert_eq!(sim.broken, 0);
            assert_eq!(sim.placed, if roof { 7 } else { 6 });
            assert_eq!(solid(&sim.world, p.up().up()), roof);
        }
    }

    #[test]
    fn rejects_hazards_obstructions_and_no_exit() {
        let sim = setup();
        let p = sim.pos.block();
        let rejected =
            |sim: &Sim| assert!(plan(&sim.snapshot(), &sim.world, &Json::obj()).is_err());
        for (q, b) in [
            (p.down(), "magma_block"),
            (p.up(), "stone"),
            (p.up().up(), "gravel"),
            (p.offset(1, 0, 0), "lava"),
        ] {
            let mut sim = setup();
            sim.world.set(q, b);
            rejected(&sim);
        }
        let mut sim = setup();
        sim.pos.x = 0.95;
        let a = plan(&sim.snapshot(), &sim.world, &Json::obj()).unwrap();
        assert_eq!(a.get("exit"), Some(&Json::from(p.offset(1, 0, 0).arr())));
        sim.pos.z = 0.95;
        rejected(&sim);
        sim.pos.z = 0.5;
        sim.pos.x = 0.5;
        sim.world.limit = 1;
        rejected(&sim);
        sim.world.limit = 10;
        for (x, z) in SIDES {
            sim.world.set(p.offset(2 * x, -1, 2 * z), "air");
        }
        rejected(&sim);
        let mut sim = setup();
        sim.entities.push(EntityInfo {
            alive: true,
            kind: "cow".into(),
            pos: Vec3::new(1.5, 64., 0.5),
            ..Default::default()
        });
        rejected(&sim);
    }

    #[test]
    fn requires_stock_and_reachable_roof_reuses_existing_walls() {
        let mut sim = setup();
        let p = sim.pos.block();
        let args = Json::obj().with("block", "cobblestone");
        assert!(plan(&sim.snapshot(), &sim.world, &args).is_err());
        sim.world.set(p.offset(1, 0, 0), "stone");
        sim.world.set(p.offset(1, 1, 0), "stone");
        let a = plan(&sim.snapshot(), &sim.world, &args).unwrap();
        assert_eq!(a.get("cells").unwrap().as_array().unwrap().len(), 4);
        let args = args.with("roof", true);
        assert!(plan(&sim.snapshot(), &sim.world, &args).is_err());
        sim.world.set(p.offset(1, 2, 0), "stone");
        assert!(plan(&sim.snapshot(), &sim.world, &args).is_err());
        let mut s = sim.snapshot();
        s.creative = true;
        assert_eq!(plan(&s, &sim.world, &args).unwrap().b("roofed"), Some(true));
        assert!(plan(&s, &sim.world, &args.with("timeoutSeconds", 0)).is_err());
    }
}
