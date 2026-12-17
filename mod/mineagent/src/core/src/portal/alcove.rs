//! Permit a single low-roof adjustment to a verified conventional portal
//! blueprint. All five possible cuts are overhead from the original stance.
use super::*;
use crate::{
    blocks::{BlockInfo, Fluid},
    geom::Vec3,
    interact::clear_pick_in_reach,
};

#[derive(Default)]
pub(crate) struct Alcove {
    spent: bool,
    cleared: Option<(Site, BlockPos)>,
    run: Option<Run>,
}
struct Run {
    site: Site,
    feet: BlockPos,
    tick: u64,
    cuts: Vec<(BlockPos, String)>,
    index: usize,
}

struct Preview<'a>(&'a dyn BlockView, &'a [(BlockPos, String)]);
impl BlockView for Preview<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if self.1.iter().any(|cut| cut.0 == p) {
            Some(BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
}

fn ready(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
    let f = s.feet();
    stage.s("goal") == Some("credits")
        && stage.b("freshWorld") == Some(true)
        && ["allowBreak", "allowPlace", "explore"]
            .into_iter()
            .all(|key| stage.get(key).is_none() || stage.b(key) == Some(true))
        && s.integrated
        && s.in_world
        && !s.dead
        && !s.creative
        && s.on_ground
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && f.y <= -8
        && s.pos.is_finite()
        && !s.screen_open
        && s.menu.is_none()
        && s.health >= 18.
        && s.food >= 16
        && s.damage_taken <= 0.
        && s.hurt_time == 0
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && !s.using_item
        && s.vel.horizontal_length() < 0.05
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && s.entities.iter().all(|e| {
            !e.is_player
                && (!e.alive || e.short_kind() == "item" || e.pos.distance_sqr(s.pos) > 144.)
        })
        && crate::speedcast::igniter(s).is_some()
        && s.count("obsidian") >= 10
        && s.inventory.iter().take(36).flatten().any(|i| {
            matches!(i.short(), "diamond_pickaxe" | "netherite_pickaxe")
                && i.durability_left().is_some_and(|n| n >= 16)
        })
        && stable(w, f.down())
        && clear(w, f)
        && clear(w, f.up())
}

fn stable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
}
fn room(site: Site, w: &dyn BlockView) -> bool {
    (0..4).all(|x| {
        (-1..=1).all(|z| {
            let q = site.at(x, 0, z);
            stable(w, q.down()) && (0..4).all(|h| clear(w, q.offset(0, h, 0)))
        })
    })
}
fn stone(w: &dyn BlockView, p: BlockPos) -> Option<String> {
    let b = w.block(p)?;
    if !matches!(
        b.id.as_str(),
        "deepslate" | "stone" | "tuff" | "andesite" | "granite" | "diorite"
    ) || !b.breakable()
        || !b.full()
        || b.dangerous
        || !safe_floor(w, p.up())
        || [
            (0, 1, 0),
            (1, 0, 0),
            (-1, 0, 0),
            (0, 0, 1),
            (0, 0, -1),
            (0, -1, 0),
        ]
        .into_iter()
        .any(|(x, y, z)| {
            w.block(p.offset(x, y, z))
                .is_none_or(|n| n.fluid != Fluid::None || n.falls || n.dangerous)
        })
    {
        return None;
    }
    Some(b.id)
}
fn hit(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Vec3> {
    let reach = if s.block_reach > 0. {
        s.block_reach.min(4.5)
    } else {
        4.5
    };
    let at = p.bottom_center().add(Vec3::new(0., 0.002, 0.));
    let offset = s.pos.sub(at);
    [
        at,
        at.add(Vec3::new(
            offset.x.clamp(-0.32, 0.32),
            0.,
            offset.z.clamp(-0.32, 0.32),
        )),
    ]
    .into_iter()
    .find(|&v| clear_pick_in_reach(w, s.eye(), p, v, reach))
}
impl Alcove {
    pub(crate) fn active(&self) -> bool {
        self.run.is_some()
    }

    pub(crate) fn may_relocate(&self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
        !self.spent && ready(s, w, stage)
    }

    // A compact ledge can put the builder on the clear access row, one
    // block closer than the ordinary planner searches. Only reuse this
    // exact footprint after observing the last authorized cut.
    pub(crate) fn cleared_plan(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Step> {
        let (site, feet) = self.cleared?;
        if feet != s.feet() || !ready(s, w, stage) || !room(site, w) {
            return None;
        }
        site.blueprint(s, w)
    }

    pub(crate) fn start(&mut self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> bool {
        if self.spent || !ready(s, w, stage) {
            return false;
        }
        let f = s.feet();
        // Prefer the normal setback. A three-deep ledge also works when
        // the builder stands on the clear front row, outside the aperture.
        for d in [2, 1] {
            for (a, b) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                'sites: for shift in [1, 2] {
                    let site = Site {
                        base: f.offset(-a * shift - b * d, 0, -b * shift + a * d),
                        axis: (a, b),
                    };
                    if !room(site, w) {
                        continue;
                    }
                    let mut cuts = Vec::new();
                    for (x, y, z) in [(1, 4, 0), (2, 4, 0), (1, 4, 1), (2, 4, 1), (1, 5, 1)] {
                        let p = site.at(x, y, z);
                        if clear(w, p) {
                            continue;
                        }
                        let Some(id) = stone(w, p) else {
                            continue 'sites;
                        };
                        if hit(s, &Preview(w, &cuts), p).is_none() {
                            continue 'sites;
                        }
                        cuts.push((p, id));
                    }
                    if cuts.is_empty() || site.blueprint(s, &Preview(w, &cuts)).is_none() {
                        continue;
                    }
                    self.spent = true;
                    self.run = Some(Run {
                        site,
                        feet: f,
                        tick: s.tick,
                        cuts,
                        index: 0,
                    });
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn target(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<(BlockPos, Vec3)> {
        let mut run = self.run.take()?;
        if s.tick < run.tick
            || s.tick - run.tick >= 160
            || run.feet != s.feet()
            || !ready(s, w, stage)
            || !room(run.site, w)
        {
            return None;
        }
        if clear(w, run.cuts[run.index].0) {
            run.index += 1;
        }
        if run.index == run.cuts.len() {
            if run.cuts.iter().all(|(q, _)| clear(w, *q)) {
                self.cleared = Some((run.site, run.feet));
            }
            return None;
        }
        let p = run.cuts.get(run.index)?.0;
        // Never mine a replacement or a previously cleared cell.
        if run.cuts[..run.index].iter().any(|(q, _)| !clear(w, *q))
            || run.cuts[run.index..]
                .iter()
                .any(|(q, id)| stone(w, *q).as_ref() != Some(id))
            || run.site.blueprint(s, &Preview(w, &run.cuts)).is_none()
        {
            return None;
        }
        let at = hit(s, w, p)?;
        let tool = crate::inventory::best_tool_for(s, &w.block(p)?).and_then(|i| s.item(i))?;
        if !tool.short().ends_with("_pickaxe") || tool.durability_left()? <= 4 {
            return None;
        }
        self.run = Some(run);
        Some((p, at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    fn cave() -> (Sim, Snapshot, Json) {
        let mut w = GridWorld::flat();
        w.ground = -54;
        for x in -10..=10 {
            for z in -10..=10 {
                for y in -50..=-48 {
                    w.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        let mut sim = Sim::new(w, Vec3::new(0.5, -54., 0.5));
        for (i, item, n) in [
            (0, "obsidian", 10),
            (1, "cobblestone", 9),
            (2, "flint_and_steel", 1),
            (3, "diamond_pickaxe", 1),
        ] {
            sim.give(i, item, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        (
            sim,
            s,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }

    #[test]
    fn five_overhead_faces_leave_the_actual_builder_a_reachable_lintel() {
        let (mut sim, s, a) = cave();
        assert!(super::super::next(&s, &sim.world).is_none());
        let mut alcove = Alcove::default();
        assert!(alcove.start(&s, &sim.world, &a));
        let mut cuts = vec![];
        while let Some((p, aim)) = alcove.target(&s, &sim.world, &a) {
            assert!(!cuts.contains(&p) && cuts.len() < 5);
            assert!(clear_pick_in_reach(&sim.world, s.eye(), p, aim, 4.5));
            assert!(p.y >= s.feet().y + 4);
            cuts.push(p);
            sim.world.set(p, "air");
        }
        assert_eq!(cuts.len(), 5);
        assert!(!alcove.start(&s, &sim.world, &a));
        // Ceiling stone already supplies the top corner.
        super::super::tests::exercise_builder(sim, 18);
    }

    #[test]
    fn narrow_shoulder_can_finish_the_actual_frame_from_its_access_row() {
        let (mut sim, mut s, stage) = cave();
        for x in -4i32..=4 {
            for z in -4i32..=4 {
                if x.abs() == 4 || z.abs() == 4 {
                    for y in -54..-50 {
                        sim.world.set(BlockPos::new(x, y, z), "deepslate");
                    }
                } else if (0..=1).contains(&x) && (-2..=2).contains(&z) {
                    sim.world.set(BlockPos::new(x, -55, z), "air");
                }
            }
        }
        sim.pos = BlockPos::new(-1, -54, 2).bottom_center();
        s.pos = sim.pos;
        let mut alcove = Alcove::default();
        assert!(alcove.start(&s, &sim.world, &stage));
        while let Some((q, _)) = alcove.target(&s, &sim.world, &stage) {
            sim.world.set(q, "air");
        }
        let plan = alcove.cleared_plan(&s, &sim.world, &stage).unwrap();
        super::super::tests::exercise_plan(sim, 18, plan);
    }

    #[test]
    fn one_unsafe_update_aborts_the_entire_roof_without_a_second_footprint() {
        for hazard in ["lava", "water", "gravel", "sand", "air", "chest"] {
            let (mut sim, s, a) = cave();
            let mut alcove = Alcove::default();
            assert!(alcove.start(&s, &sim.world, &a));
            let (p, _) = alcove.target(&s, &sim.world, &a).unwrap();
            if hazard == "chest" {
                sim.world.set(p, hazard);
            } else {
                sim.world.set(p.up(), hazard);
            }
            assert!(alcove.target(&s, &sim.world, &a).is_none(), "{hazard}");
            assert!(!alcove.active());
            assert!(!alcove.start(&s, &sim.world, &a));
        }
    }

    #[test]
    fn roof_needs_a_funded_solo_build_and_unchanged_floor() {
        let (mut sim, s, a) = cave();
        for key in ["allowBreak", "allowPlace", "freshWorld", "explore"] {
            assert!(!Alcove::default().start(&s, &sim.world, &a.clone().with(key, false)));
        }
        let mut short = s.clone();
        short.inventory[1] = None;
        assert!(!Alcove::default().start(&short, &sim.world, &a));
        let mut c = Alcove::default();
        assert!(c.start(&s, &sim.world, &a));
        let base = c.run.as_ref().unwrap().site.base;
        sim.world.set(base.down(), "air");
        assert!(c.target(&s, &sim.world, &a).is_none());
        let mut others = s.clone();
        others.players.push(("guest".into(), "Other".into()));
        assert!(!Alcove::default().start(&others, &sim.world, &a));
    }
}
