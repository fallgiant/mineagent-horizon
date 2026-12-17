//! Incidental observations on existing surface trips. A bank is a place to
//! stand and replan; this module never selects an item or edits the world.
use super::*;
use crate::path::{self, Goal, Move, MoveKind};
use std::collections::VecDeque;

const TTL: u64 = 6000;
const RANGE: i64 = 32;

#[derive(Clone, Copy)]
struct Site {
    stand: BlockPos,
    target: BlockPos,
    water: bool,
    tick: u64,
}

#[derive(Default)]
pub(super) struct Memory {
    dimension: String,
    tick: u64,
    scan: Option<(u64, BlockPos)>,
    sites: VecDeque<Site>,
    quarry: Option<(Site, QuarryFace)>,
    quarry_scan: Option<u64>,
}

impl Memory {
    pub(super) fn refresh(&mut self, s: &Snapshot) {
        if !s.in_world || s.dead || self.dimension != s.dimension || s.tick < self.tick {
            self.sites.clear();
            self.quarry = None;
            self.quarry_scan = None;
            self.scan = None;
            self.dimension.clone_from(&s.dimension);
        }
        self.tick = s.tick;
        while self
            .sites
            .front()
            .is_some_and(|site| s.tick - site.tick > TTL)
        {
            self.sites.pop_front();
        }
    }
}

fn ready(s: &Snapshot, w: &dyn BlockView) -> bool {
    !s.on_fire
        && !s.screen_open
        && !s.creative
        && !s.gliding
        && s.vehicle.is_none()
        && s.health > 8.
        && can_survey(s, w, None)
        && s.feet().y >= 48
        && !near_threat(s, s.pos)
}

fn visible(s: &Snapshot, w: &dyn BlockView, eye: Vec3, site: Site) -> bool {
    let p = site.target;
    if near_threat(s, p.center()) || !w.block(p.up()).is_some_and(|b| b.is_air()) {
        return false;
    }
    if site.water {
        return crate::speedcast::Speedcast::mining_source(w, p, true)
            && line_of_sight(w, eye, p.center());
    }
    dry_gravel(w, p) && interact::exposed_hit(w, eye, p).is_some()
}

fn dry_gravel(w: &dyn BlockView, p: BlockPos) -> bool {
    if !w
        .block(p)
        .is_some_and(|b| b.id == "gravel" && b.breakable() && b.fluid == Fluid::None)
        || ![(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                w.block(p.offset(x, 0, z))
                    .is_some_and(|b| b.fluid == Fluid::None && !b.dangerous)
            })
    {
        return false;
    }
    let mut floor = p.down();
    for _ in 0..12 {
        if !w
            .block(floor)
            .is_some_and(|b| b.id == "gravel" && b.fluid == Fluid::None)
        {
            break;
        }
        floor = floor.down();
    }
    supported(w, floor)
}

fn quarry_ready(s: &Snapshot, w: &dyn BlockView) -> bool {
    s.health >= 16.
        && s.food >= 16
        && !s.creative
        && !s.screen_open
        && s.vehicle.is_none()
        && !s.on_fire
        && s.hurt_time == 0
        && !s.gliding
        && s.damage_taken == 0.
        && can_survey(s, w, None)
        && !near_threat(s, s.pos)
        && ["flint", "gravel", "flint_and_steel", "fire_charge"]
            .iter()
            .all(|id| s.count(id) == 0)
}

#[derive(Clone, Copy, PartialEq)]
enum QuarryFace {
    Open,
    Side,
}

fn quarry_face(s: &Snapshot, w: &dyn BlockView, site: Site, eye: Vec3) -> Option<QuarryFace> {
    let p = site.target;
    let q = site.stand;
    if !w
        .block(p)
        .is_some_and(|b| b.id == "gravel" && !b.avoid_break)
        || near_threat(s, p.center())
        || !safe(w, q)
        || near_threat(s, q.center())
        || !w.block(q.down()).is_some_and(|b| b.full() && !b.falls)
        || p.y != q.y
            && [q.up().up(), p.up().up()]
                .into_iter()
                .any(|at| !w.block(at).is_some_and(|b| b.is_air()))
    {
        return None;
    }
    // A level seam can be seen and mined from the side even in a
    // two-high gallery. Match the funded ignition planner's side pin:
    // a solid non-falling cap, never an overhead cut or an open pit.
    let cap = w.block(p.up())?;
    let face = if cap.is_air() {
        QuarryFace::Open
    } else if p.y == q.y
        && cap.full()
        && !cap.falls
        && !cap.dangerous
        && !cap.unsafe_floor
        && cap.fluid == Fluid::None
        && w.block(p.down()).is_some_and(|b| {
            b.full()
                && b.standable()
                && !b.unsafe_floor
                && !b.dangerous
                && !b.falls
                && b.fluid == Fluid::None
        })
    {
        QuarryFace::Side
    } else {
        return None;
    };
    (dry_gravel(w, p)
        && interact::exposed_hit(w, eye, p).is_some_and(|hit| eye.distance(hit) <= s.block_reach))
    .then_some(face)
}

impl Forage {
    // During ordinary mining, remember one exposed side face or floor cap.
    // Keep this distinct from surface banks. A sighting inside a mine never
    // authorizes a return underground or a cut to reopen a blocked corridor.
    pub(crate) fn observe_quarry_gravel(&mut self, s: &Snapshot, w: &dyn BlockView) {
        self.banks.refresh(s);
        if self
            .banks
            .quarry_scan
            .is_some_and(|t| s.tick.saturating_sub(t) < 6)
            || !quarry_ready(s, w)
        {
            return;
        }
        self.banks.quarry_scan = Some(s.tick);
        let stand = s.feet();
        for y in [0, -1] {
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let site = Site {
                    stand,
                    target: stand.offset(x, y, z),
                    water: false,
                    tick: s.tick,
                };
                if let Some(face) = quarry_face(s, w, site, s.eye()) {
                    self.banks.quarry = Some((site, face));
                    return;
                }
            }
        }
    }

    pub(crate) fn quarry_gravel(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        self.banks.refresh(s);
        let (site, face) = self.banks.quarry?;
        let origin = s.feet();
        if !quarry_ready(s, w)
            || s.tick.saturating_sub(site.tick) > 3600
            || !(4..=16 * 16).contains(&origin.dist_sqr(site.stand))
            || site.stand.y < origin.y
            || self.avoided(site.stand)
            || quarry_face(
                s,
                w,
                site,
                site.stand.bottom_center().add(s.eye().sub(s.pos)),
            ) != Some(face)
        {
            return None;
        }
        self.banks.quarry = None;
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let walk = |a, b| {
            let route = path::plan(&ctx, a, &Goal::Block(b), 192);
            (route.end() == Some(b)
                && route.moves.len() <= 18
                && safe_route(s, w, &route)
                && route.moves.iter().all(|m| {
                    m.breaks.is_empty()
                        && m.place.is_none()
                        && m.to.y >= origin.y
                        && m.to.y <= site.stand.y
                        && m.to.down() != site.target
                        && matches!(
                            m.kind,
                            MoveKind::Traverse
                                | MoveKind::Diagonal
                                | MoveKind::Ascend
                                | MoveKind::Descend
                        )
                }))
            .then_some(route.moves)
        };
        let forward = walk(origin, site.stand)?;
        walk(site.stand, origin)?;
        Some(forward)
    }

    /// Sample only the bank immediately visible from the current dry footing.
    pub(crate) fn observe_bank(&mut self, s: &Snapshot, w: &dyn BlockView) {
        self.banks.refresh(s);
        if !s.pos.is_finite() || !s.in_world || s.dead || !s.on_ground {
            return;
        }
        let stand = s.feet();
        if let Some((tick, pos)) = self.banks.scan
            && (s.tick - tick < 10 || (s.tick - tick < 40 && pos.dist_sqr(stand) < 4))
        {
            return;
        }
        self.banks.scan = Some((s.tick, stand));
        if !ready(s, w) || roofed(w, stand) {
            return;
        }
        let mut found = [false; 2];
        for radius in 1..=2 {
            for (x, z) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                for dy in [-1, 0, -2] {
                    let target = stand.offset(x * radius, dy, z * radius);
                    let Some(block) = w.block(target) else {
                        continue;
                    };
                    let water = match block.id.as_str() {
                        "water" if dy < 0 => true,
                        "gravel" => false,
                        _ => continue,
                    };
                    let site = Site {
                        stand,
                        target,
                        water,
                        tick: s.tick,
                    };
                    if found[water as usize] || !visible(s, w, s.eye(), site) {
                        continue;
                    }
                    let sites = &mut self.banks.sites;
                    sites.retain(|old| old.water != water || old.stand.dist_sqr(stand) > 16);
                    if sites.len() == 12 {
                        sites.pop_front();
                    }
                    sites.push_back(site);
                    found[water as usize] = true;
                    if found == [true, true] {
                        return;
                    }
                }
            }
        }
    }

    /// Called only when the current task already needs this resource and
    /// immediate live searches have failed. Consume attempted sites so an
    /// interrupted leg cannot keep pulling the frontier back to the same bank.
    pub(crate) fn bank_route(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        id: &str,
    ) -> Option<Vec<Move>> {
        self.banks.refresh(s);
        let water = match id.strip_prefix("minecraft:").unwrap_or(id) {
            "water" if s.count("bucket") > 0 && s.count("water_bucket") == 0 => true,
            "gravel" if s.count("flint") == 0 && s.count("flint_and_steel") == 0 => false,
            _ => return None,
        };
        if self.banks.sites.is_empty() || s.food <= 6 || !ready(s, w) {
            return None;
        }
        let origin = s.feet();
        // A roof prevents seeing a new bank, not walking an existing
        // stair back to a known one. Never route downhill from a cave.
        let view = frontier::View::new(w);
        let covered = roofed(&view, origin);
        if covered && !water {
            return None;
        }
        let mut candidates = Vec::new();
        for &site in &self.banks.sites {
            let p = site.stand;
            if site.water == water
                && (!covered || p.y > origin.y)
                && (10..=RANGE * RANGE).contains(&origin.dist_sqr(p))
                && !self.avoided(p)
                && safe(&view, p)
                && !near_threat(s, p.center())
                && !roofed(&view, p)
                && visible(s, &view, p.bottom_center().add(s.eye().sub(s.pos)), site)
            {
                candidates.push(Goal::Block(p));
            }
        }
        if candidates.is_empty() {
            return None;
        }
        let mut ctx = dry_context(&view);
        ctx.allow_sprint = false;
        let goal = Goal::Any(candidates);
        let route = path::plan(&ctx, origin, &goal, 800);
        let end = route.end();
        let good = route.moves.len() <= 36
            && safe_route(s, &view, &route)
            && route.moves.iter().all(|m| {
                m.breaks.is_empty()
                    && (!covered || m.to.y >= m.from.y)
                    && m.place.is_none()
                    && matches!(
                        m.kind,
                        MoveKind::Traverse
                            | MoveKind::Diagonal
                            | MoveKind::Ascend
                            | MoveKind::Descend
                    )
            })
            && end.is_some_and(|p| goal.is_in_goal(p));
        // A sealed stair may become reachable after the campaign cuts a
        // return step. Do not forget surface observations before emergence.
        if covered && !good {
            return None;
        }
        self.banks.sites.retain(|site| {
            site.water != water
                || if good {
                    Some(site.stand) != end
                } else {
                    !goal.is_in_goal(site.stand)
                }
        });
        good.then_some(route.moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn shore() -> (Forage, Sim) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.world.set(BlockPos::new(1, 63, 0), "water");
        sim.world.set(BlockPos::new(-1, 63, 0), "gravel");
        sim.tick = 50;
        let mut forage = Forage::default();
        forage.observe_bank(&sim.snapshot(), &sim.world);
        sim.tick = 120;
        sim.pos.z = 10.5;
        (forage, sim)
    }

    #[test]
    fn remembers_one_exposed_quarry_site_only_on_a_reversible_route() {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 40., 0.5));
        let start = sim.pos.block();
        for z in 0..=10 {
            for y in 0..=2 {
                sim.world.set(start.offset(0, y, z), "air");
            }
        }
        let target = start.offset(1, 0, 0);
        sim.world.set(target, "gravel");
        sim.world.set(target.up(), "air");
        let mut initial = sim.snapshot();
        initial.block_reach = 4.5;
        for issue in [
            "none",
            "wet",
            "sealed",
            "buried",
            "removed",
            "late",
            "lower",
            "injured",
            "fulfilled",
        ] {
            let mut w = sim.world.clone();
            let mut f = Forage::default();
            if issue == "buried" {
                w.set(target.up(), "stone");
            }
            f.observe_quarry_gravel(&initial, &w);
            let mut s = initial.clone();
            s.pos = start.offset(0, 0, 9).bottom_center();
            match issue {
                "wet" => w.set(target.offset(1, 0, 0), "water"),
                "sealed" => w.set(start.offset(0, 1, 5), "stone"),
                "buried" => w.set(target.up(), "air"),
                "removed" => w.set(target, "air"),
                "late" => s.tick += 3601,
                "lower" => {
                    s.pos.y += 1.;
                    w.set(start.offset(0, 0, 9), "stone");
                }
                "injured" => s.health = 10.,
                "fulfilled" => s.inventory[0] = Some(crate::snapshot::Item::new("gravel", 1)),
                _ => {}
            }
            let path = f.quarry_gravel(&s, &w);
            assert_eq!(path.is_some(), issue == "none", "{issue}");
            if let Some(path) = path {
                assert_eq!(path.last().unwrap().to, start);
                assert!(
                    path.iter()
                        .all(|m| m.breaks.is_empty() && m.place.is_none())
                );
                assert!(f.quarry_gravel(&s, &w).is_none());
            }
        }
    }

    #[test]
    fn iron_gallery_remembers_only_reachable_side_gravel_beneath_a_stable_roof() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 60., 0.5));
            let stand = sim.pos.block();
            let target = stand.offset(x, 0, z);
            for i in 0..=9 {
                let p = stand.offset(z * i, 0, -x * i);
                sim.world.set(p, "air");
                sim.world.set(p.up(), "air");
            }
            sim.world.set(target, "gravel");
            let mut miner = sim.snapshot();
            miner.block_reach = 4.5;
            let mut ready = miner.clone();
            ready.pos = stand.offset(z * 9, 0, -x * 9).bottom_center();
            ready.tick += 1200;
            ready.inventory[0] = Some(crate::snapshot::Item::new("bucket", 2));
            ready.inventory[1] = Some(crate::snapshot::Item::new("iron_ingot", 1));
            let mut scout = Forage::default();
            assert!(scout.quarry_gravel(&ready, &sim.world).is_none());
            scout.observe_quarry_gravel(&miner, &sim.world);
            let walk = scout
                .quarry_gravel(&ready, &sim.world)
                .expect("dry gallery");
            assert_eq!(walk.last().unwrap().to, stand);
            assert!(
                walk.iter()
                    .all(|m| m.breaks.is_empty() && m.place.is_none() && m.to.down() != target)
            );
            assert!(scout.quarry_gravel(&ready, &sim.world).is_none());

            for (at, id) in [
                (target.up(), "sand"),
                (target.up(), "gravel"),
                (target.down(), "air"),
                (target.offset(x, 0, z), "water"),
                (target.offset(-z, 0, x), "lava"),
            ] {
                let mut altered = sim.world.clone();
                altered.set(at, id);
                let mut scout = Forage::default();
                scout.observe_quarry_gravel(&miner, &altered);
                assert!(scout.banks.quarry.is_none(), "{at:?} {id}");
                let mut scout = Forage::default();
                scout.observe_quarry_gravel(&miner, &sim.world);
                assert!(
                    scout.quarry_gravel(&ready, &altered).is_none(),
                    "{at:?} {id}"
                );
            }
            let mut scout = Forage::default();
            scout.observe_quarry_gravel(&miner, &sim.world);
            ready.entities.push(crate::snapshot::EntityInfo {
                alive: true,
                hostile: true,
                pos: stand.center(),
                ..Default::default()
            });
            assert!(scout.quarry_gravel(&ready, &sim.world).is_none());
        }
    }

    #[test]
    fn shoreline_is_passive_then_offers_one_dry_walk_per_requested_resource() {
        let (mut f, mut sim) = shore();
        assert_eq!(f.banks.sites.len(), 2);
        assert!(f.last_choice.is_none() && f.pending_leg.is_none());
        assert!(f.bank_route(&sim.snapshot(), &sim.world, "lava").is_none());
        assert!(f.bank_route(&sim.snapshot(), &sim.world, "water").is_none());
        sim.give(0, "bucket", 1);
        for resource in ["minecraft:water", "gravel"] {
            let moves = f.bank_route(&sim.snapshot(), &sim.world, resource).unwrap();
            assert_eq!(moves.last().unwrap().to, BlockPos::new(0, 64, 0));
            assert!(moves.iter().all(|m| m.breaks.is_empty()
                && m.place.is_none()
                && !m.sprint
                && safe(&sim.world, m.to)));
            assert!(
                f.bank_route(&sim.snapshot(), &sim.world, resource)
                    .is_none()
            );
        }
        assert_eq!(sim.snapshot().count("bucket"), 1);
    }

    #[test]
    fn ignores_flowing_water_wet_gravel_and_depleted_sites() {
        let (mut f, mut sim) = shore();
        sim.give(0, "bucket", 1);
        sim.world.set(BlockPos::new(1, 63, 0), "water[level=3]");
        sim.world.set(BlockPos::new(-2, 63, 0), "water");
        assert!(f.bank_route(&sim.snapshot(), &sim.world, "water").is_none());
        assert!(
            f.bank_route(&sim.snapshot(), &sim.world, "gravel")
                .is_none()
        );
        sim.world.set(BlockPos::new(-1, 63, 0), "air");
        sim.world.set(BlockPos::new(-2, 63, 0), "stone");
        assert!(
            f.bank_route(&sim.snapshot(), &sim.world, "gravel")
                .is_none()
        );
    }

    #[test]
    fn ravine_declines_partial_plan_and_prefers_reachable_alternative() {
        for alternate in [false, true] {
            let (mut f, mut sim) = shore();
            sim.world.limit = 14;
            for x in -14..=14 {
                for y in 59..64 {
                    sim.world.set(BlockPos::new(x, y, 5), "air");
                }
            }
            if alternate {
                sim.pos = Vec3::new(12.5, 64., 10.5);
                sim.world.set(BlockPos::new(13, 63, 10), "gravel");
                f.observe_bank(&sim.snapshot(), &sim.world);
                sim.pos.x = 0.5;
                sim.tick += 60;
            }
            let path = f.bank_route(&sim.snapshot(), &sim.world, "gravel");
            if alternate {
                assert_eq!(path.unwrap().last().unwrap().to, BlockPos::new(12, 64, 10));
            } else {
                assert!(path.is_none());
                assert!(f.banks.sites.iter().all(|site| site.water));
            }
        }
    }

    #[test]
    fn a_sealed_shore_stays_a_scout_goal_until_a_dry_stair_connects_it() {
        let (mut f, mut sim) = shore();
        let bank = BlockPos::new(0, 64, 0);
        let foot = bank.offset(0, -5, 5);
        sim.pos = foot.bottom_center();
        sim.world.set(foot, "air");
        sim.world.set(foot.up(), "air");
        sim.give(0, "stone_pickaxe", 1);
        sim.give(1, "bucket", 2);
        sim.give(2, "flint_and_steel", 1);
        sim.give(3, "cobblestone", 48);
        let s = sim.snapshot();
        let plan = crate::progression::plan(
            &s,
            &sim.world,
            &crate::agent::EventStore::new("qa".into()),
            &Json::obj()
                .with("goal", "portal")
                .with("pinnedGather", true)
                .with("allowBreak", true)
                .with("allowPlace", true)
                .with("surveyLakes", true),
        );
        let next = plan.get("next").unwrap();
        assert_eq!(next.s("kind"), Some("scout"), "{plan}");
        assert_eq!(next.b("seekLake"), Some(true), "{plan}");
        assert_eq!(next.get("lookFor"), Some(&Json::from(vec!["water"])));
        assert!(f.bank_route(&s, &sim.world, "water").is_none());
        assert!(f.banks.sites.iter().any(|site| site.water));

        for i in 0..5 {
            for height in 0..=2 {
                sim.world.set(foot.offset(0, i + height, -i), "air");
            }
        }
        assert!(roofed(&sim.world, foot));
        let moves = f.bank_route(&s, &sim.world, "water").unwrap();
        assert_eq!(moves.last().unwrap().to, bank);
        assert!(moves.iter().all(|m| m.to.y == m.from.y + 1
            && m.breaks.is_empty() && m.place.is_none() && !m.sprint));
        assert!(f.bank_route(&s, &sim.world, "water").is_none());
    }

    #[test]
    fn a_covered_approach_does_not_dip_into_another_cave_to_reach_water() {
        let (mut f, mut sim) = shore();
        sim.give(0, "bucket", 1);
        sim.pos = Vec3::new(0.5, 63., 6.5);
        let foot = sim.pos.block();
        for i in 0..=5 {
            let y = match i {
                0 | 4 => 0,
                5 => 1,
                _ => -1,
            };
            for h in 0..=2 {
                sim.world.set(foot.offset(0, y+h, -i), "air");
            }
        }
        sim.world.set(foot.up().up(), "stone");
        let s = sim.snapshot();
        assert!(roofed(&sim.world, foot));
        let route = path::plan(&dry_context(&sim.world), foot, &Goal::Block(BlockPos::new(0,64,0)), 320);
        assert!(route.complete && route.moves.iter().any(|m| m.to.y < m.from.y));
        assert!(f.bank_route(&s, &sim.world, "water").is_none());
    }

    #[test]
    fn discards_stale_shores_even_when_food_tracking_is_idle() {
        for case in 0..5 {
            let (mut f, sim) = shore();
            let mut s = sim.snapshot();
            match case {
                0 => s.tick = 1,
                1 => s.tick += TTL,
                2 => s.dimension = "minecraft:the_nether".into(),
                3 => s.dead = true,
                _ => s.in_world = false,
            }
            f.observe(&s);
            assert!(f.banks.sites.is_empty());
            assert!(
                f.bank_route(&sim.snapshot(), &sim.world, "gravel")
                    .is_none()
            );
        }
    }

    #[test]
    fn stays_local_and_respects_fulfilled_needs() {
        let (mut f, mut sim) = shore();
        sim.pos.z = 34.5;
        assert!(
            f.bank_route(&sim.snapshot(), &sim.world, "gravel")
                .is_none()
        );
        sim.pos.z = 12.5;
        sim.give(0, "bucket", 1);
        sim.give(1, "water_bucket", 1);
        sim.give(2, "flint", 1);
        assert!(f.bank_route(&sim.snapshot(), &sim.world, "water").is_none());
        assert!(
            f.bank_route(&sim.snapshot(), &sim.world, "gravel")
                .is_none()
        );
    }
}
