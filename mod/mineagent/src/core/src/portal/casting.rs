//! Collect fresh water and cool the shallow edge of a lava pool.
//! No block is treated as mineable until the normal gather survey sees it
//! as dry obsidian with a stable floor and an accessible mining position.
use super::{BlockPos, BlockView, Json, Snapshot, Step, clear, coords, occupied, safe_floor};
use crate::{
    blocks::Fluid,
    geom::{Vec3, view_vector},
    snapshot::Crosshair,
};

mod backing;

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn source(w: &dyn BlockView, p: BlockPos, water: bool) -> bool {
    w.block(p).is_some_and(|b| {
        if water {
            b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. })
        } else {
            b.id == "lava" && b.fluid == Fluid::Lava { source: true }
        }
    })
}

fn held(s: &Snapshot, item: &str) -> bool {
    s.held().is_some_and(|it| it.count > 0 && it.short() == item)
}

fn carried(s: &Snapshot, item: &str) -> bool {
    s.inventory.iter().take(36).flatten().any(|it| it.count > 0 && it.short() == item)
}

fn safe(s: &Snapshot) -> bool {
    s.in_world
        && !s.dead
        && !s.creative
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && !s.in_lava
        && !s.on_fire
        && s.health > 9.
        && !s.entities.iter().any(|e| e.alive && e.hostile && e.pos.distance_sqr(s.pos) < 36.)
}

// An empty bucket ray picks source fluids before the solid block under
// them. A normal block crosshair therefore cannot verify a water pickup.
fn water_ray(eye: Vec3, w: &dyn BlockView, water: BlockPos, reach: f64) -> Option<Vec3> {
    let point = water.bottom_center().add(Vec3::new(0., 0.75, 0.));
    let d = point.sub(eye);
    if d.length() > reach || !source(w, water, true) {
        return None;
    }
    let n = (d.length() * 24.).ceil() as i32;
    for step in 0..n {
        let p = eye.add(d.scale(step as f64 / n as f64)).block();
        if p == water {
            break;
        }
        let block = w.block(p)?;
        if !block.is_air() && !matches!(block.fluid, Fluid::Water { source: false, .. }) {
            return None;
        }
    }
    Some(point)
}

// The current can move the player between aim and use. A ray that
// still hits the owned source is valid even if it misses the exact center.
fn aimed(s: &Snapshot, w: &dyn BlockView, water: BlockPos, reach: f64) -> bool {
    let view = view_vector(s.yaw, s.pitch);
    for i in 0..=(reach * 32.) as i32 {
        let point = s.eye().add(view.scale(i as f64 / 32.));
        let cell = point.block();
        if cell == water {
            if point.y < water.y as f64 + 0.84 {
                return source(w, water, true);
            }
            continue;
        }
        if !w.block(cell).is_some_and(|b| b.is_air() || matches!(b.fluid, Fluid::Water { source: false, .. })) {
            return false;
        }
    }
    false
}

// A ray grazing a corner can pass the sampled visibility test while
// vanilla's exact hit test selects the wall. Prefer an interior point
// with a margin on both axes, then require the actual top-face hit.
fn pour_aim(s: &Snapshot, w: &dyn BlockView, bank: BlockPos) -> Option<Vec3> {
    let center = bank.bottom_center().add(Vec3::new(0., 0.001, 0.));
    let reach = if s.block_reach > 0. { s.block_reach.min(4.5) } else { 4.5 };
    [(0., 0.), (0.24, 0.24), (0.24, -0.24), (-0.24, 0.24), (-0.24, -0.24)]
        .into_iter()
        .map(|(x, z)| center.add(Vec3::new(x, 0., z)))
        .find(|&p| {
            s.eye().distance(p) < reach
                && crate::combat::line_of_sight(w, s.eye(), p)
                && SIDES.into_iter().all(|(x, z)| {
                    crate::combat::line_of_sight(w, s.eye(), p.add(Vec3::new(x as f64 * 0.12, 0., z as f64 * 0.12)))
                })
        })
}

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    safe_floor(w, p.down()) && clear(w, p) && clear(w, p.up())
}

// Natural water collection can safely stand on a fully supported dune.
// Lava work, including retrieving poured water, keeps the solid floor rule.
fn water_stand(w: &dyn BlockView, p: BlockPos) -> bool {
    dry(w, p) || (clear(w, p) && clear(w, p.up())
        && crate::speedcast::Speedcast::supported_beach(w, p))
}

// Place on the *bank*, never directly in the pool. Water spreads into
// the air cell over the lava. Deep pools would leave lava under a mined
// block and are rejected even when the visible top layer looks solid.
fn pour_site(s: &Snapshot, w: &dyn BlockView, lava: BlockPos, bank: BlockPos) -> bool {
    safe_floor(w, lava.down()) && pour_lip(s, w, lava, bank)
}

// Shared geometric checks only. The actual water click always goes
// through pour_site, including its independent solid-floor check.
fn pour_lip(s: &Snapshot, w: &dyn BlockView, lava: BlockPos, bank: BlockPos) -> bool {
    if !source(w, lava, false)
        || !clear(w, lava.up())
        || !dry(w, bank)
        || occupied(s, bank)
        || w.block(bank.down()).is_none_or(|b| b.fluid != Fluid::None || b.avoid_break)
        || bank.down().dist_sqr(lava) != 1
        || bank.y != lava.y + 1
    {
        return false;
    }
    // Reject pools fed by flowing lava, and banks with fragile plants,
    // redstone, fire or other non-solid contents next to the pour.
    SIDES.into_iter().all(|(dx, dz)| {
        let q = lava.offset(dx, 0, dz);
        let neighbor = bank.offset(dx, 0, dz);
        w.block(q).is_some_and(|b| b.fluid == Fluid::None || (source(w, q, false) && clear(w, q.up())))
            && w.block(neighbor).is_some_and(|b| b.is_air() || b.full() && !b.dangerous && b.fluid == Fluid::None)
    })
}

#[derive(Clone, Copy, Debug)]
struct Site {
    source: BlockPos,
    // None when collecting a naturally occurring water source.
    bank: Option<BlockPos>,
    stand: BlockPos,
}

fn choose(s: &Snapshot, w: &dyn BlockView, water: bool, pinned: Option<BlockPos>) -> Option<Site> {
    if !safe(s) || !s.on_ground || s.in_water {
        return None;
    }
    let feet = s.feet();
    let reach = if s.block_reach > 0. { s.block_reach.min(4.5) } else { 4.5 };
    let grounded = if water { water_stand(w, feet) } else { dry(w, feet) };
    let mut best = None;
    let mut approaches = Vec::new();
    for y in [-1, 0, -2, -3, 1, 2, 3, 4] {
        if !water && y > 1 || pinned.is_some_and(|p| p.y != feet.y + y) {
            continue;
        }
        for dx in -9..=9 {
            for dz in -9..=9 {
                let p = feet.offset(dx, y, dz);
                let cost = p.dist_sqr(feet);
                if cost > 90
                    || best.is_some_and(|(score, _)| score <= cost)
                    || pinned.is_some_and(|target| target != p)
                    || !source(w, p, water)
                    || (!water && !clear(w, p.up()))
                {
                    continue;
                }
                // A spring can be in a wall, under an overhang or over
                // flowing water. A dry stance and an unobstructed bucket
                // ray suffice, even without a walkable lip at spring height.
                if water && grounded && water_ray(s.eye(), w, p, reach).is_some() {
                    best = Some((cost, Site { source: p, bank: None, stand: feet }));
                    continue;
                }
                for (x, z) in SIDES {
                    let bank = p.offset(x, 1, z);
                    if water {
                        // Prefer the level shore. Also check one step back
                        // from a flowing spring and a lowered cave ledge.
                        for (back, down) in [(0, 0), (1, 0), (0, 1), (1, 1), (1, 2)] {
                            let at = bank.offset(x * back, -down, z * back);
                            let score = cost + 100 + at.dist_sqr(feet);
                            if at == feet || best.is_some_and(|(old, _)| score >= old) || !water_stand(w, at) || occupied(s, at)
                            {
                                continue;
                            }
                            let eye = at.bottom_center().add(Vec3::new(0., 1.62, 0.));
                            if water_ray(eye, w, p, reach).is_some() {
                                approaches.push((score, Site { source: p, bank: None, stand: at }));
                            }
                        }
                        continue;
                    }
                    // Standing on the only pour lip invalidates an
                    // immediate pour, not a single dry step back. Verify
                    // that the player alone occupies the lip, the source
                    // is visible, and a real approach is possible below.
                    // Run::next checks the live, vacated lip before use.
                    if bank == feet && grounded && feet.y < 48 {
                        let stand = bank.offset(x, 0, z);
                        if dry(w, stand)
                            && !occupied(s, stand)
                            && crate::combat::line_of_sight(
                                w,
                                s.eye(),
                                p.bottom_center().add(Vec3::new(0., 0.88, 0.)),
                            )
                            && SIDES.into_iter().all(|(a, b)| {
                                let side = stand.offset(a, 0, b);
                                safe_floor(w, side.down())
                                    && w.block(side).is_some_and(|v| {
                                        !v.dangerous && !v.falls && v.fluid == Fluid::None
                                    })
                            })
                        {
                            let mut back = s.clone();
                            back.pos = stand.bottom_center();
                            if pour_site(&back, w, p, bank) && pour_aim(&back, w, bank).is_some() {
                                approaches.push((
                                    cost + 101,
                                    Site {
                                        source: p,
                                        bank: Some(bank),
                                        stand,
                                    },
                                ));
                            }
                        }
                        continue;
                    }
                    if !pour_site(s, w, p, bank) {
                        continue;
                    }
                    // A corner or a wall behind the pour does not matter
                    // when the current dry shelf already exposes the face.
                    let point = bank.bottom_center().add(Vec3::new(0., 0.001, 0.));
                    let here = grounded
                        && s.eye().distance(point) < reach
                        && crate::interact::reachable(s, bank.down())
                        && s.eye().y > point.y
                        && crate::combat::line_of_sight(w, s.eye(), point)
                        && s.pos.sub(bank.bottom_center()).horizontal_length() >= 0.8;
                    let stand = if here { feet } else { bank.offset(x, 0, z) };
                    // A shallow cluster gives usable edges even after
                    // nearby deep sources cool above a second lava layer.
                    let yield_penalty = SIDES
                        .into_iter()
                        .filter(|&(a, b)| {
                            let q = p.offset(a, 0, b);
                            !source(w, q, false) || !safe_floor(w, q.down())
                        })
                        .count() as i64
                        * 3;
                    let score = cost + yield_penalty + if here { 0 } else { 100 + stand.dist_sqr(feet) };
                    let site = Site { source: p, bank: Some(bank), stand };
                    if !here && (stand == feet || !dry(w, stand) || occupied(s, stand)) {
                        // A low cave roof can block the approach directly
                        // behind a usable lip. Stand beside it instead. Both
                        // columns must be entirely clear to eye height, so
                        // the top-face and recovery rays stay in those two
                        // cells even if the roof continues over the player.
                        for (a, b) in [(z, -x), (-z, x)] {
                            let side = bank.offset(a, 0, b);
                            if side == feet || !dry(w, side) || occupied(s, side) {
                                continue;
                            }
                            let eye = side.bottom_center().add(Vec3::new(0., 1.62, 0.));
                            if eye.distance(point) + 0.25 > reach {
                                continue;
                            }
                            let score = cost + yield_penalty + 100 + side.dist_sqr(feet);
                            approaches.push((score, Site { stand: side, ..site }));
                        }
                    } else if !here {
                        approaches.push((score, site));
                    } else if best.is_none_or(|(old, _)| score < old) {
                        best = Some((score, site));
                    }
                }
            }
        }
    }
    if let Some((_, site)) = best {
        return Some(site);
    }
    // The lip of a lake may be just above the roof of a mine. Bucket
    // reach from that lip says nothing about getting there from below.
    // Check exact dry approaches, sharing a bounded budget across sources.
    approaches.sort_by_key(|entry| entry.0);
    let mut seen = std::collections::HashSet::new();
    let mut ctx = crate::path::PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_water = false;
    ctx.allow_parkour = false;
    ctx.max_fall = 1;
    approaches.into_iter().map(|(_, site)| site)
        .filter(|site| seen.insert(site.stand)).take(6)
        .find(|site| {
            let path = crate::path::plan(&ctx, feet, &crate::path::Goal::Block(site.stand), 320);
            path.complete && (!water || path.moves.iter().all(|m| {
                w.block(m.to.down()).is_some_and(|b| {
                    !b.falls || crate::speedcast::Speedcast::supported_beach(w, m.to)
                })
            }))
        })
}

pub(crate) fn hint(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    let water = !carried(s, "water_bucket");
    let Some(site) = choose(s, w, water, None) else {
        return if water { None } else { backing::Run::find(s, w).map(|r| r.hint()) };
    };
    Some(
        Json::obj()
            .with("kind", "cast_obsidian")
            .with("operation", if water { "fill_bucket" } else { "cool_pool" })
            .with("observedAt", site.source.arr())
            .with("bank", site.bank.map(|p| p.arr()))
            .with("stand", site.stand.arr()),
    )
}

#[derive(Default)]
pub(crate) struct Casting {
    active: Option<Run>,
    backing: Option<backing::Run>,
    failed: Option<(BlockPos, u64)>,
}

struct Run {
    site: Site,
    started: u64,
    filled: u32,
    poured: Option<u64>,
    click: Option<u64>,
    recovering: bool,
}

fn wait() -> Step {
    ("game.get_state".into(), Json::obj())
}
fn select(item: &str) -> Step {
    ("inventory.ensure_hotbar".into(), Json::obj().with("item", item))
}

impl Casting {
    pub(crate) fn start(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        if plan.s("operation") == Some("support_pool") {
            let run = backing::Run::find(s, w)?;
            let fresh = run.hint();
            if self.active.is_some() || self.backing.is_some()
                || ["observedAt", "stand", "columns"].into_iter().any(|k| fresh.get(k) != plan.get(k))
                || self.failed.is_some_and(|(p, t)| p == run.primary && s.tick < t)
            {
                return None;
            }
            self.backing = Some(run);
            return self.resume(s, w);
        }
        let water = match plan.s("operation")? {
            "fill_bucket" => true,
            "cool_pool" => false,
            _ => return None,
        };
        // One last walking tick can change the nearest source between the
        // survey and handoff. Recheck the exact planned fluid cell from
        // the current footing, never substitute another source or lava pour.
        let [x, y, z] = plan.get("observedAt")?.as_array()?.as_slice() else {
            return None;
        };
        let pinned = BlockPos::new(x.as_i64()? as i32, y.as_i64()? as i32, z.as_i64()? as i32);
        let site = choose(s, w, water, Some(pinned))?;
        if plan.get("observedAt") != Some(&Json::from(site.source.arr()))
            || self.failed.is_some_and(|(p, t)| p == site.source && s.tick < t)
            || !carried(s, if water { "bucket" } else { "water_bucket" })
        {
            return None;
        }
        self.active = Some(Run {
            site,
            started: s.tick,
            filled: s.count("water_bucket"),
            poured: None,
            click: None,
            recovering: false,
        });
        if site.stand != s.feet() {
            return Some((
                "baritone.goto".into(),
                coords(site.stand)
                    .with("allowBreak", false)
                    .with("allowPlace", false)
                    .with("allowWater", false)
                    .with("allowParkour", false)
                    .with("maxFall", 1),
            ));
        }
        self.resume(s, w)
    }

    pub(crate) fn resume(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if let Some(mut run) = self.backing.take() {
            let step = run.next(s, w);
            if step.is_some() {
                self.backing = Some(run);
            } else if !run.primary_confirmed() {
                self.failed = Some((run.primary, s.tick.saturating_add(200)));
            }
            return step;
        }
        let mut run = self.active.take()?;
        let site = run.site;
        if !safe(s) || s.tick < run.started || s.tick - run.started > 240 {
            self.failed = Some((site.source, s.tick + 200));
            return None;
        }
        let step = run.next(s, w);
        if step.is_some() {
            self.active = Some(run);
        } else if !run.complete(s, w) {
            self.failed = Some((site.source, s.tick + 200));
        }
        step
    }
}

impl Run {
    fn complete(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if let Some(bank) = self.site.bank {
            self.recovering
                && s.count("water_bucket") >= self.filled
                && clear(w, bank)
                && w.block(self.site.source).is_some_and(|b| b.id == "obsidian")
                && clear(w, self.site.source.up())
        } else {
            s.count("water_bucket") > self.filled
        }
    }

    fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if self.complete(s, w) {
            return None;
        }
        let p = self.site.source;
        if s.screen_open || s.menu.is_some() || self.click.is_some_and(|t| s.tick.saturating_sub(t) < 6) {
            return Some(wait());
        }
        let water = if let Some(bank) = self.site.bank {
            if let Some(t) = self.poured {
                // Let the sheet cross the shore before picking the water
                // back up. Recover the source even if cooling failed.
                if self.recovering && s.count("water_bucket") >= self.filled {
                    return (s.tick - t < 110).then(wait);
                }
                if !source(w, bank, true) || s.count("water_bucket") >= self.filled || !carried(s, "bucket") {
                    return (s.tick - t < 24).then(wait);
                }
                if s.tick - t < 21 && (s.tick - t < 10 || !w.block(p).is_some_and(|b| b.id == "obsidian")) {
                    return Some(wait());
                }
                self.recovering = true;
                bank
            } else {
                if !s.on_ground
                    || s.in_water
                    || s.feet() != self.site.stand
                    || !dry(w, s.feet())
                    || !pour_site(s, w, p, bank)
                    || !carried(s, "water_bucket")
                {
                    return None;
                }
                if s.vel.horizontal_length() > 0.07 {
                    return Some(wait());
                }
                if !held(s, "water_bucket") {
                    return Some(select("water_bucket"));
                }
                let args = coords(bank.down()).with("face", "up");
                let (reply, c) = crate::utility::command("world.use_block", &args, s, w)?;
                if reply.get("error").is_some() {
                    return None;
                }
                // world.use_block can internally retry an aim and click after
                // the command returns. Aim separately until the exact face
                // is already selected so the pour clock starts on the click.
                if !c.use_click {
                    let aim = pour_aim(s, w, bank)?;
                    return Some((
                        "player.look".into(),
                        Json::obj().with("x", aim.x).with("y", aim.y).with("z", aim.z),
                    ));
                }
                self.poured = Some(s.tick);
                self.click = Some(s.tick);
                return Some(("world.use_block".into(), args));
            }
        } else {
            if !s.on_ground || s.in_water || !water_stand(w, s.feet()) || s.feet().dist_sqr(self.site.stand) > 1 {
                return None;
            }
            // Arrival momentum may carry us one cell along the bank.
            // Settle before confirming the live source ray below.
            if s.vel.horizontal_length() > 0.07 {
                return Some(wait());
            }
            p
        };
        if !carried(s, "bucket") {
            return None;
        }
        if !held(s, "bucket") {
            return Some(select("bucket"));
        }
        let reach = if s.block_reach > 0. { s.block_reach.min(4.5) } else { 4.5 };
        let point = water_ray(s.eye(), w, water, reach)?;
        if !aimed(s, w, water, reach) {
            return Some(("player.look".into(), Json::obj().with("x", point.x).with("y", point.y).with("z", point.z)));
        }
        if matches!(s.crosshair, Some(Crosshair::Entity { .. })) {
            return None;
        }
        self.click = Some(s.tick);
        Some(("player.use_item".into(), Json::obj().with("item", "bucket")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        brain::Brain,
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    fn setup() -> Sim {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "diamond_pickaxe", 1);
        sim.give(3, "bucket", 1);
        sim.world.set(BlockPos::new(-2, 63, 0), "water[level=0]");
        for x in 3..=5 {
            for z in -1..=1 {
                sim.world.set(BlockPos::new(x, 63, z), "lava[level=0]");
            }
        }
        sim
    }
    fn goal() -> Json {
        Json::obj().with("goal", "portal").with("pinnedGather", true).with("allowBreak", true).with("allowPlace", true)
    }

    #[test]
    fn bank_visible_to_survey_above_a_mine_must_have_a_dry_route() {
        let mut sim = setup();
        sim.world.set(BlockPos::new(-2,63,0), "stone");
        let source = BlockPos::new(-5,68,1);
        for x in -8..=8 {
            for z in -8..=8 {
                sim.world.set(BlockPos::new(x,68,z),"stone");
            }
        }
        sim.world.set(source,"water[level=0]");
        let s = sim.snapshot();
        assert!(hint(&s,&sim.world).is_none());
        let spring = BlockPos::new(-6,63,0);
        sim.world.set(spring,"water[level=0]");
        let plan = hint(&s,&sim.world).expect("reachable spring under the roof");
        assert_eq!(plan.get("observedAt"), Some(&Json::from(spring.arr())));
        sim.world.set(spring,"stone");
        assert!(Casting::default().start(&s,&sim.world,&plan).is_none());
    }

    #[test]
    fn campaign_selects_fills_pours_recovers_then_mines_observed_obsidian() {
        let mut sim = setup();
        let mut brain = Brain::new("qa", "campaign".into());
        let start = brain.call("agent.campaign_start", &goal(), &sim.snapshot(), &sim.world);
        assert_eq!(start.b("active"), Some(true), "{start}");
        let mut clicks = 0;
        let mut poured = None;
        let spring = BlockPos::new(-2, 63, 0);
        let bank = BlockPos::new(2, 64, 0);
        // Sim has no fluid physics. Only supply vanilla inventory and world
        // updates after the real campaign has selected, aimed and clicked.
        for _ in 0..500 {
            if let Some(t) = poured
                && sim.tick == t + 12
            {
                for x in 3..=5 {
                    for z in -1..=1 {
                        sim.world.set(BlockPos::new(x, 63, z), "obsidian");
                        sim.world.set(BlockPos::new(x, 64, z), "water[level=2]");
                    }
                }
            }
            let s = sim.snapshot();
            let c = brain.tick(&s, &sim.world);
            if c.attack_hold {
                assert_eq!(clicks, 3);
                assert!(held(&s, "diamond_pickaxe"));
                assert_eq!(s.count("water_bucket"), 1);
                let Some(Crosshair::Block { pos, .. }) = s.crosshair else { panic!() };
                assert_eq!(sim.world.state(pos), "obsidian");
                return;
            }
            if c.use_click {
                match clicks {
                    0 | 2 => {
                        assert!(held(&s, "bucket"));
                        let q = if clicks == 0 { spring } else { bank };
                        assert!(aimed(&s, &sim.world, q, 4.5));
                        sim.world.set(q, "air");
                        sim.give(sim.selected as usize, "water_bucket", 1);
                        if clicks == 2 {
                            assert!(s.tick >= poured.unwrap() + 12);
                            for x in 3..=5 {
                                for z in -1..=1 {
                                    sim.world.set(BlockPos::new(x, 64, z), "air");
                                }
                            }
                        }
                    }
                    1 => {
                        assert!(held(&s, "water_bucket"));
                        assert!(matches!(s.crosshair,Some(Crosshair::Block{pos,face:[0,1,0]}) if pos==bank.down()));
                        sim.give(sim.selected as usize, "bucket", 1);
                        sim.world.set(bank, "water[level=0]");
                        poured = Some(sim.tick);
                    }
                    _ => panic!("repeated click"),
                }
                clicks += 1;
            }
            sim.apply(&c);
        }
        panic!("clicks {clicks} {}", brain.call("agent.campaign_status", &Json::obj(), &sim.snapshot(), &sim.world));
    }

    #[test]
    fn surface_casting_requires_permissions_and_an_actual_source() {
        let mut sim = setup();
        let plan = |s: &Sim, a: &Json| {
            crate::progression::plan(&s.snapshot(), &s.world, &EventStore::new("test".into()), a)
                .get("next")
                .unwrap()
                .clone()
        };
        assert_eq!(plan(&sim, &goal()).s("operation"), Some("fill_bucket"));
        for flag in ["allowBreak", "allowPlace", "pinnedGather"] {
            assert_ne!(plan(&sim, &goal().with(flag, false)).s("kind"), Some("cast_obsidian"));
        }
        for id in ["water[level=1]", "kelp", "stone_slab[waterlogged=true]", "bubble_column"] {
            sim.world.set(BlockPos::new(-2, 63, 0), id);
            assert_ne!(plan(&sim, &goal()).s("kind"), Some("cast_obsidian"));
        }
        sim.give(3, "water_bucket", 1);
        assert_eq!(plan(&sim, &goal()).s("operation"), Some("cool_pool"));
        for x in 3..=5 {
            for z in -1..=1 {
                sim.world.set(BlockPos::new(x, 62, z), "lava");
            }
        }
        assert_ne!(plan(&sim, &goal()).s("kind"), Some("cast_obsidian"));
        sim.give(0, "iron_pickaxe", 1);
        assert_ne!(plan(&sim, &goal()).s("kind"), Some("cast_obsidian"));
    }

    #[test]
    fn approaching_a_bank_preserves_the_observed_water_even_when_the_nearest_source_changes() {
        let mut sim = setup();
        let source = BlockPos::new(-2, 63, 0);
        sim.world.set(source.offset(0, 0, 1), "water");
        let plan = hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(plan.get("observedAt"), Some(&Json::from(source.arr())));
        sim.pos.z += 1.;
        sim.selected = 3;
        let mut s = sim.snapshot();
        assert_ne!(hint(&s, &sim.world).unwrap().get("observedAt"), plan.get("observedAt"));
        s.vel.z = 0.1;
        let mut casting = Casting::default();
        assert_eq!(casting.start(&s, &sim.world, &plan).unwrap().0, "game.get_state");
        s.pos.x -= 1.;
        s.vel.z = 0.;
        let (tool, aim) = casting.resume(&s, &sim.world).unwrap();
        assert_eq!(tool, "player.look");
        assert_eq!(aim.f("z"), Some(0.5));
        sim.world.set(source, "air");
        assert!(casting.resume(&s, &sim.world).is_none());
        assert!(Casting::default().start(&s, &sim.world, &plan).is_none());
    }

    #[test]
    fn natural_water_pickup_rechecks_the_entire_beach_before_use() {
        let mut sim = setup();
        let feet = sim.snapshot().feet();
        for depth in 1..=3 {
            sim.world.set(feet.offset(0, -depth, 0), "red_sand");
        }
        let plan = hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(plan.get("stand"), Some(&Json::from(feet.arr())));
        assert!(!dry(&sim.world, feet));
        let mut casting = Casting::default();
        assert_eq!(casting.start(&sim.snapshot(), &sim.world, &plan).unwrap().0, "inventory.ensure_hotbar");
        sim.selected = 3;
        sim.world.set(feet.offset(0, -4, 0), "air");
        assert!(casting.resume(&sim.snapshot(), &sim.world).is_none());
    }

    #[test]
    fn no_click_after_a_lost_source_or_unsafe_change() {
        let mut sim = setup();
        let mut casting = Casting::default();
        let plan = hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(casting.start(&sim.snapshot(), &sim.world, &plan).unwrap().0, "inventory.ensure_hotbar");
        sim.selected = 3;
        sim.world.set(BlockPos::new(-2, 63, 0), "lava");
        assert!(casting.resume(&sim.snapshot(), &sim.world).is_none());
        sim.world.set(BlockPos::new(-2, 63, 0), "stone");
        sim.give(3, "water_bucket", 1);
        let pour = hint(&sim.snapshot(), &sim.world).unwrap();
        assert_eq!(casting.start(&sim.snapshot(), &sim.world, &pour).unwrap().0, "player.look");
        sim.world.set(BlockPos::new(2, 64, 0), "torch");
        assert!(casting.resume(&sim.snapshot(), &sim.world).is_none());
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        assert!(hint(&s, &sim.world).is_none());
    }

    #[test]
    fn needs_a_bucket_before_filling_without_using_held_lava() {
        let mut sim = setup();
        sim.inventory[3] = Some(Item::new("lava_bucket", 1));
        sim.give(1, "iron_ingot", 3);
        sim.give(2, "crafting_table", 1);
        let mut s = sim.snapshot();
        s.recipes = vec![crate::snapshot::RecipeInfo {
            id: "minecraft:bucket".into(),
            result: "minecraft:bucket".into(),
            result_count: 1,
            ingredients: vec![vec!["minecraft:iron_ingot".into()]; 3],
            width: 3,
            height: 2,
        }]
        .into();
        let plan = crate::progression::plan(&s, &sim.world, &EventStore::new("test".into()), &goal());
        assert_eq!(plan.get("next").unwrap().get("arguments").unwrap().s("item"), Some("minecraft:bucket"), "{plan}");
    }

    #[test]
    fn pickup_accepts_off_center_source_ray_before_current_pushes_out_of_reach() {
        let sim = setup();
        let mut s = sim.snapshot();
        let mut w = sim.world;
        let bank = BlockPos::new(2, 64, 0);
        w.set(bank, "water[level=0]");
        s.yaw = -90.;
        s.pitch = 38.99;
        s.pos.x -= 0.08;
        assert!(aimed(&s, &w, bank, 4.5));
        s.pitch = 23.51;
        assert!(aimed(&s, &w, bank, 4.5));
        w.set(BlockPos::new(1, 65, 0), "lava");
        assert!(!aimed(&s, &w, bank, 4.5));
    }

    #[test]
    fn raised_spring_under_a_ceiling_uses_a_real_bucket_ray_from_dry_ground() {
        let mut sim = setup();
        sim.world.ground = -19;
        sim.pos.y = -19.;
        sim.selected = 3;
        let spring = BlockPos::new(2, -17, 0);
        sim.world.set(spring, "water[level=0]");
        sim.world.set(spring.up(), "deepslate");
        sim.world.set(spring.down(), "water[level=8]");
        sim.world.set(spring.down().down(), "water[level=8]");
        let mut s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        assert_eq!(plan.get("stand"), Some(&Json::from(s.feet().arr())));
        let mut casting = Casting::default();
        assert_eq!(casting.start(&s, &sim.world, &plan).unwrap().0, "player.look");
        (s.yaw, s.pitch) = crate::geom::look_angles(s.eye(), spring.bottom_center().add(Vec3::new(0., 0.75, 0.)));
        assert_eq!(casting.resume(&s, &sim.world).unwrap().0, "player.use_item");
        s.tick += 7;
        sim.world.set(spring.offset(-1, 0, 0), "stone");
        assert!(casting.resume(&s, &sim.world).is_none());
    }

    #[test]
    fn approach_a_spring_from_a_lower_dry_shelf_not_the_waterfall() {
        let mut sim = setup();
        sim.world = GridWorld::flat();
        let spring = BlockPos::new(7, 65, 0);
        sim.world.set(spring, "water");
        sim.world.set(spring.down(), "water[level=8]");
        sim.world.set(spring.offset(-1, -1, 0), "water[level=1]");
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        assert_eq!(plan.get("stand"), Some(&Json::from([5, 64, 0])));
        let (tool, args) = Casting::default().start(&s, &sim.world, &plan).unwrap();
        assert_eq!(tool, "baritone.goto");
        for flag in ["allowBreak", "allowPlace", "allowWater", "allowParkour"] {
            assert_eq!(args.b(flag), Some(false));
        }
    }

    #[test]
    fn offset_cave_pour_keeps_its_source_and_rechecks_footing_before_use() {
        let mut sim = setup();
        sim.world.ground = -40;
        sim.pos.y = -40.;
        sim.pos.z = -1.5;
        sim.give(3, "water_bucket", 1);
        sim.selected = 3;
        let source = BlockPos::new(3, -41, 0);
        sim.world.set(source, "lava");
        for (x, z) in [(1, 0), (0, 1), (0, -1), (-2, 0)] {
            sim.world.set(source.offset(x, 1, z), "deepslate");
        }
        let mut s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        assert_eq!(plan.get("stand"), Some(&Json::from(s.feet().arr())));
        assert_eq!(plan.get("bank"), Some(&Json::from(source.offset(-1, 1, 0).arr())));
        sim.world.set(BlockPos::new(-2, -41, -2), "lava");
        assert_ne!(hint(&s, &sim.world).unwrap().get("observedAt"), plan.get("observedAt"));
        s.vel.z = 0.12;
        let mut cast = Casting::default();
        assert_eq!(cast.start(&s, &sim.world, &plan).unwrap().0, "game.get_state");
        s.vel.z = 0.;
        let (tool, aim) = cast.resume(&s, &sim.world).unwrap();
        assert_eq!(tool, "player.look");
        // The center ray runs exactly through the corner of the buttress.
        // Cross x=2 before z=0 to miss the wall at (1,-40,0).
        let x = aim.f("x").unwrap();
        let z = aim.f("z").unwrap();
        assert!(1.5 / (x - s.pos.x) < 1.5 / (z - s.pos.z), "{aim}");
        sim.world.set(s.feet().down(), "gravel");
        assert!(cast.resume(&s, &sim.world).is_none());
    }

    #[test]
    fn deep_cave_lip_uses_a_dry_side_approach_under_a_low_roof() {
        for (x, z) in SIDES {
            let mut sim = setup();
            sim.world = GridWorld::flat();
            sim.world.ground = -54;
            sim.pos.y = -54.;
            sim.give(3, "water_bucket", 1);
            sim.selected = 3;
            let lava = BlockPos::new(7 * x, -55, 7 * z);
            let bank = lava.offset(-x, 1, -z);
            let side = bank.offset(z, 0, -x);
            sim.world.set(lava, "lava");
            for (a, b) in SIDES {
                let q = lava.offset(a, 1, b);
                if q != bank {
                    sim.world.set(q, "deepslate");
                }
            }
            // The only pour has a one-high passage behind it and a
            // two-high shelf on one side. No terrain edits are needed.
            sim.world.set(bank.offset(-x, 1, -z), "deepslate");
            sim.world.set(bank.offset(-z, 1, x), "deepslate");
            sim.world.set(side.offset(0, 2, 0), "deepslate");
            sim.world.set(bank.offset(0, 2, 0), "deepslate");
            let start = sim.snapshot();
            let plan = hint(&start, &sim.world).expect("side shelf");
            assert_eq!(plan.get("stand"), Some(&Json::from(side.arr())));
            let mut cast = Casting::default();
            let (tool, args) = cast.start(&start, &sim.world, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            for flag in ["allowBreak", "allowPlace", "allowWater", "allowParkour"] {
                assert_eq!(args.b(flag), Some(false));
            }
            sim.pos = side.bottom_center();
            let arrived = sim.snapshot();
            assert!(pour_aim(&arrived, &sim.world, bank).is_some());
            sim.world.set(bank, "water");
            assert!(water_ray(arrived.eye(), &sim.world, bank, 4.5).is_some());
            sim.world.set(bank, "air");
            sim.world.set(lava.down(), "lava");
            assert!(cast.resume(&arrived, &sim.world).is_none());
            assert!(hint(&start, &sim.world).is_none());
            sim.world.set(lava.down(), "deepslate");
            sim.world.set(side.up(), "deepslate");
            assert!(hint(&start, &sim.world).is_none());
        }
    }

    #[test]
    fn leave_the_only_pour_lip_and_revalidate_it_before_the_click() {
        for (x, z) in SIDES {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, -54., 0.5));
            sim.give(0, "water_bucket", 1);
            sim.give(1, "diamond_pickaxe", 1);
            let lip = sim.snapshot().feet();
            let stand = lip.offset(-x, 0, -z);
            let lava = lip.offset(x, -1, z);
            for p in [stand, lip, lava.up()] {
                sim.world.set(p, "air");
                sim.world.set(p.up(), "air");
            }
            sim.world.set(lava, "lava");
            let s = sim.snapshot();
            let plan = hint(&s, &sim.world).unwrap();
            assert_eq!(plan.get("stand"), Some(&Json::from(stand.arr())));
            let mut cast = Casting::default();
            let (tool, args) = cast.start(&s, &sim.world, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            sim.pos = stand.bottom_center();
            sim.world.set(lip, "deepslate");
            assert!(cast.resume(&sim.snapshot(), &sim.world).is_none());
            sim.world.set(lip, "air");
            sim.world.set(stand.down(), "lava");
            assert!(hint(&s, &sim.world).is_none());
        }
    }

    #[test]
    fn prefer_several_coolable_shallow_sources_over_one_nearer_pocket() {
        let mut sim = setup();
        sim.give(3, "water_bucket", 1);
        sim.world.set(BlockPos::new(-2, 63, 0), "lava");
        let s = sim.snapshot();
        let site = choose(&s, &sim.world, false, None).unwrap();
        assert_eq!(site.source, BlockPos::new(3, 63, 0));
        for x in 3..=5 {
            for z in -1..=1 {
                sim.world.set(BlockPos::new(x, 62, z), "lava");
            }
        }
        assert_eq!(choose(&s, &sim.world, false, None).unwrap().source, BlockPos::new(-2, 63, 0));
    }

    #[test]
    fn handoff_rechecks_only_the_planned_fluid_and_rejects_unknown_operations() {
        struct LocalView(GridWorld);
        impl BlockView for LocalView {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                assert!(p.z == 0 && (-2..=0).contains(&p.x), "unexpected resurvey at {p:?}");
                self.0.block(p)
            }
        }
        let mut sim = setup();
        let s = sim.snapshot();
        let plan = hint(&s, &sim.world).unwrap();
        let view = LocalView(sim.world.clone());
        assert_eq!(Casting::default().start(&s, &view, &plan).unwrap().0, "inventory.ensure_hotbar");
        sim.give(3, "water_bucket", 1);
        let s = sim.snapshot();
        let invalid = hint(&s, &sim.world).unwrap().with("operation", "unknown");
        assert!(Casting::default().start(&s, &sim.world, &invalid).is_none());
    }
}
