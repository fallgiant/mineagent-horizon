//! Use an accepted blueprint as a hint only. A currently observed rim must
//! authorize each ignition step, even after a detour or a campaign handoff.
use super::*;
use crate::path::{self, Goal, PathContext};

const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn coordinate(v: &Json) -> Option<BlockPos> {
    let [x, y, z] = v.as_array()?.as_slice() else {
        return None;
    };
    let n = |x: &Json| {
        i32::try_from(x.as_i64()?)
            .ok()
            .filter(|v| v.unsigned_abs() <= 30_000_000)
    };
    Some(BlockPos::new(n(x)?, n(y)?, n(z)?))
}

impl Site {
    fn whole(self, w: &dyn BlockView) -> bool {
        // Probe a side and the lintel before walking a pool's bottom.
        [self.at(0, 1, 0), self.at(1, 4, 0)]
            .into_iter()
            .chain(self.rim())
            .all(|p| w.block(p).is_some_and(|b| b.id == "obsidian"))
    }
    fn bottom(self) -> BlockPos {
        self.at(1, 0, 0)
    }

    // A distance-only approach can select the far side of a sealed frame,
    // or a position from which the bottom face is still obscured. Test
    // visibility at the proposed feet and require a dry, no-edit approach.
    pub(super) fn approach(self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let drop = if s.feet().y >= self.base.y + 5
            && w.block(s.feet().down()).is_some_and(|b| b.id == "obsidian")
        {
            2
        } else {
            1
        };
        let mut candidates = Vec::new();
        for x in [1, 2] {
            for z in [-1, 1, -2, 2] {
                for y in [0, 1, 2, 3, -1] {
                    let p = self.at(x, y, z);
                    if p != s.feet()
                        && safe_floor(w, p.down())
                        && clear(w, p)
                        && clear(w, p.up())
                        && !occupied(s, p)
                    {
                        candidates.push(p)
                    }
                }
            }
        }
        candidates.sort_by_key(|p| p.dist_sqr(s.feet()));
        let mut proposed = s.clone();
        proposed.crosshair = None;
        proposed.eye_height = 1.62;
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_sprint = false;
        ctx.allow_water = false;
        ctx.max_fall = drop;
        let mut budget = 1000;
        for p in candidates {
            proposed.pos = p.bottom_center();
            if !(1..=2).any(|x| {
                let a = coords(self.at(x, 0, 0)).with("face", "up");
                crate::utility::command("world.use_block", &a, &proposed, w)
                    .is_some_and(|(r, _)| r.get("error").is_none())
            }) {
                continue;
            }
            let route = path::plan(&ctx, s.feet(), &Goal::Block(p), budget.min(320));
            if route.complete && !route.moves.is_empty() {
                return Some((
                    "baritone.goto".into(),
                    coords(p)
                        .with("radius", 0.)
                        .with("allowBreak", false)
                        .with("allowPlace", false)
                        .with("allowParkour", false)
                        .with("allowWater", false)
                        .with("allowSprint", false)
                        .with("maxFall", drop),
                ));
            }
            budget -= budget.min(320);
            if budget == 0 {
                break;
            }
        }
        None
    }
}

fn at_bottom(w: &dyn BlockView, p: BlockPos) -> Option<Site> {
    AXES.into_iter()
        .map(|axis| Site {
            base: p.offset(-axis.0, 0, -axis.1),
            axis,
        })
        .find(|f| f.whole(w))
}

// Local surveys retain obsidian in a six-block sphere. A player standing on
// the lintel, scaffold or one side may see only a post or the top row.
// Derive candidate bottoms from every rim position, not just the lowest pair.
pub(crate) fn find_frame(
    s: &Snapshot,
    w: &dyn BlockView,
    anchors: &[BlockPos],
    hint: Option<&Json>,
) -> Option<(BlockPos, Option<BlockPos>)> {
    let result = |f: Site| {
        let gate = (1..=2)
            .flat_map(|x| (1..=3).map(move |y| f.at(x, y, 0)))
            .find(|&q| w.block(q).is_some_and(|b| b.id == "nether_portal"));
        (f.bottom(), gate)
    };
    if let Some(p) = hint
        .and_then(coordinate)
        .filter(|p| p.dist_sqr(s.feet()) <= 64 * 64)
        && let Some(site) = at_bottom(w, p)
    {
        return Some(result(site));
    }
    for &p in anchors {
        // A complete post is three high. For top or bottom anchors choose
        // the horizontal partner first and require a connected diagonal.
        let vertical = [p.up(), p.down()]
            .into_iter()
            .any(|q| w.block(q).is_some_and(|b| b.id == "obsidian"));
        for axis in AXES {
            let (a, b) = axis;
            if vertical {
                for y in 1..=3 {
                    let site = Site {
                        base: p.offset(0, -y, 0),
                        axis,
                    };
                    if w.block(site.bottom()).is_some_and(|b| b.id == "obsidian") && site.whole(w) {
                        return Some(result(site));
                    }
                }
            }
            if w.block(p.offset(a, 0, b))
                .is_some_and(|b| b.id == "obsidian")
            {
                for y in [0, 4] {
                    let site = Site {
                        base: p.offset(-a, -y, -b),
                        axis,
                    };
                    if site.whole(w) {
                        return Some(result(site));
                    }
                }
            }
        }
    }
    None
}

#[derive(Default)]
pub(crate) struct Memory {
    bottom: Option<BlockPos>,
}

impl Memory {
    // Only called on successful dispatch of the native portal blueprint.
    pub(crate) fn building(&mut self, args: &Json) {
        self.bottom = args.get("cells").and_then(Json::as_array).and_then(|rows| {
            let p = rows.iter().find(|r| r.s("block") == Some("obsidian"))?;
            Some(BlockPos::new(
                p.i("x")? as _,
                p.i("y")? as _,
                p.i("z")? as _,
            ))
        });
    }
    pub(crate) fn hint(&self, s: &Snapshot, args: &mut Json) {
        if matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            && let Some(p) = self.bottom
            && p.dist_sqr(s.feet()) <= 64 * 64
        {
            args.set("portalFoot", p.arr());
        }
    }
    pub(crate) fn resume(&mut self, s: &Snapshot, w: &dyn BlockView, next: &Json) -> Option<Step> {
        let p = coordinate(next.get("portalFoot")?)?;
        if !s.in_world
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.vehicle.is_some()
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
            || p.dist_sqr(s.feet()) > 64 * 64
        {
            return None;
        }
        let site = at_bottom(w, p)?;
        self.bottom = Some(p);
        site.light(s, w, crate::speedcast::igniter(s)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn setup(axis: (i32, i32)) -> (Sim, Site) {
        let mut sim = Sim::new(GridWorld::flat(), BlockPos::new(0, 64, 0).bottom_center());
        sim.give(0, "flint_and_steel", 1);
        let site = Site {
            base: BlockPos::new(4, 64, 3),
            axis,
        };
        for p in site.rim() {
            sim.world.set(p, "obsidian");
        }
        for (x, y, z) in SUPPORTS {
            sim.world.set(site.at(x, y, z), "cobblestone");
        }
        (sim, site)
    }

    #[test]
    fn every_rim_anchor_identifies_all_ten_blocks_and_rejects_damaged_frames() {
        for axis in AXES {
            let (mut sim, site) = setup(axis);
            for p in site.rim() {
                assert!(
                    find_frame(&sim.snapshot(), &sim.world, &[p], None).is_some(),
                    "{axis:?} {p:?}"
                );
                sim.world.set(p, "crying_obsidian");
                assert!(find_frame(&sim.snapshot(), &sim.world, &[site.bottom()], None).is_none());
                sim.world.set(p, "obsidian");
            }
        }
    }

    #[test]
    fn walk_off_the_lintel_or_out_of_the_aperture_before_ignition() {
        for axis in AXES {
            let (mut sim, site) = setup(axis);
            for start in [site.at(2, 5, 0), site.at(1, 1, 0)] {
                sim.pos = start.bottom_center();
                let (tool, args) = next(&sim.snapshot(), &sim.world)
                    .unwrap_or_else(|| panic!("{axis:?} {start:?}"));
                assert_eq!(tool, "baritone.goto");
                for k in ["allowBreak", "allowPlace", "allowParkour", "allowWater"] {
                    assert_eq!(args.b(k), Some(false));
                }
                let to = BlockPos::new(
                    args.i("x").unwrap() as _,
                    args.i("y").unwrap() as _,
                    args.i("z").unwrap() as _,
                );
                sim.pos = to.bottom_center();
                assert_eq!(
                    next(&sim.snapshot(), &sim.world).unwrap().0,
                    "world.use_block"
                );
            }
        }
    }

    #[test]
    fn low_stone_gallery_builder_steps_out_before_relighting() {
        // The builder finished inside the left half of a low gallery
        // with one layer of scaffold behind the rim and a solid back wall.
        for axis in AXES {
            let mut w = GridWorld::flat();
            w.ground = -40;
            let site = Site {
                base: BlockPos::new(0, -40, 0),
                axis,
            };
            for x in -4..=6 {
                for z in -5..=2 {
                    for y in 0..=6 {
                        if z == 2 || (y >= 4 && !matches!((x, y, z), (1 | 2, 4, 0 | 1) | (1, 5, 1)))
                        {
                            w.set(site.at(x, y, z), "stone");
                        }
                    }
                }
            }
            for p in site.rim() {
                w.set(p, "obsidian");
            }
            for (x, y, z) in SUPPORTS {
                if y < 4 {
                    w.set(site.at(x, y, z), "cobblestone");
                }
            }
            let pos = site
                .at(1, 1, 0)
                .bottom_center()
                .add(crate::geom::Vec3::new(0.076, 0., -0.168));
            let mut sim = Sim::new(w, pos);
            sim.give(3, "flint_and_steel", 1);
            let mut memory = Memory::default();
            let hint = Json::obj().with("portalFoot", site.bottom().arr());
            let (tool, args) = memory.resume(&sim.snapshot(), &sim.world, &hint).unwrap();
            assert_eq!(tool, "baritone.goto");
            let to = BlockPos::new(
                args.i("x").unwrap() as _,
                args.i("y").unwrap() as _,
                args.i("z").unwrap() as _,
            );
            assert_eq!(to, site.at(1, 0, -1));
            sim.pos = to.bottom_center();
            assert_eq!(
                memory.resume(&sim.snapshot(), &sim.world, &hint).unwrap().0,
                "inventory.ensure_hotbar"
            );
            sim.selected = 3;
            assert_eq!(
                memory.resume(&sim.snapshot(), &sim.world, &hint).unwrap().0,
                "world.use_block"
            );
        }
    }

    #[test]
    fn saved_blueprint_needs_current_evidence_before_reacquisition() {
        let (mut sim, site) = setup((1, 0));
        let mut memory = Memory::default();
        let cells = site
            .rim()
            .map(|p| coords(p).with("block", "obsidian"))
            .collect::<Vec<_>>();
        memory.building(&Json::obj().with("cells", cells));
        sim.pos = site.at(1, 0, -14).bottom_center();
        let s = sim.snapshot();
        let mut args = Json::obj();
        memory.hint(&s, &mut args);
        let hint = args.get("portalFoot");
        assert_eq!(
            find_frame(&s, &sim.world, &[], hint),
            Some((site.bottom(), None))
        );
        assert_eq!(
            memory.resume(&s, &sim.world, &args).unwrap().0,
            "baritone.goto"
        );
        let gate = site.bottom().up();
        sim.world.set(gate, "nether_portal");
        assert_eq!(
            find_frame(&s, &sim.world, &[], hint),
            Some((site.bottom(), Some(gate)))
        );
        assert!(memory.resume(&s, &sim.world, &args).is_none());
        sim.world.set(site.bottom(), "air");
        assert!(find_frame(&s, &sim.world, &[], hint).is_none());
        sim.world.limit = 2;
        assert!(find_frame(&s, &sim.world, &[], hint).is_none());
    }
}
