//! Collect fresh water and cool the shallow edge of a surface lava pool.
//! No block is treated as mineable until the normal gather survey sees it
//! as dry obsidian with a stable floor and an accessible mining position.
use super::{BlockPos, BlockView, Json, Snapshot, Step, clear, coords, occupied, safe_floor};
use crate::{
    blocks::Fluid,
    geom::{Vec3, view_vector},
    snapshot::Crosshair,
};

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
    if d.length() > reach || eye.y <= point.y || !source(w, water, true) {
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

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    safe_floor(w, p.down()) && clear(w, p) && clear(w, p.up())
}

// Place on the *bank*, never directly in the pool. Water spreads into
// the air cell over the lava. Deep pools would leave lava under a mined
// block and are rejected even when the visible top layer looks solid.
fn pour_site(s: &Snapshot, w: &dyn BlockView, lava: BlockPos, bank: BlockPos) -> bool {
    if !source(w, lava, false)
        || !safe_floor(w, lava.down())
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

fn choose(s: &Snapshot, w: &dyn BlockView, water: bool, pinned: Option<&Json>) -> Option<Site> {
    if !safe(s) || !s.on_ground || s.in_water {
        return None;
    }
    let feet = s.feet();
    let mut best = None;
    for y in [-1, 0, -2, -3, 1] {
        for dx in -9..=9 {
            for dz in -9..=9 {
                let p = feet.offset(dx, y, dz);
                let cost = p.dist_sqr(feet);
                if cost > 90
                    || best.is_some_and(|(score, _)| score <= cost)
                    || !source(w, p, water)
                    || !clear(w, p.up())
                    || pinned.is_some_and(|target| target != &Json::from(p.arr()))
                {
                    continue;
                }
                for (x, z) in SIDES {
                    let bank = p.offset(x, 1, z);
                    if !dry(w, bank) || !water && !pour_site(s, w, p, bank) {
                        continue;
                    }
                    let at = if water { bank } else { bank.offset(x, 0, z) };
                    if !dry(w, at) || at != feet && occupied(s, at) {
                        continue;
                    }
                    let reach = if s.block_reach > 0. { s.block_reach.min(4.5) } else { 4.5 };
                    let here = if water {
                        water_ray(s.eye(), w, p, reach).is_some()
                    } else {
                        let point = bank.bottom_center().add(Vec3::new(0., 0.001, 0.));
                        s.eye().distance(point) < reach
                            && s.eye().y > point.y
                            && crate::combat::line_of_sight(w, s.eye(), point)
                            && s.pos.sub(bank.bottom_center()).horizontal_length() >= 0.8
                    };
                    let stand = if here { feet } else { at };
                    let score = cost + if here { 0 } else { 100 + at.dist_sqr(feet) };
                    if best.is_none_or(|(old, _)| score < old) {
                        best = Some((score, Site { source: p, bank: (!water).then_some(bank), stand }));
                    }
                }
            }
        }
    }
    best.map(|(_, site)| site)
}

pub(crate) fn hint(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    let water = !carried(s, "water_bucket");
    let site = choose(s, w, water, None)?;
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
        let water = plan.s("operation") == Some("fill_bucket");
        // One last walking tick can change the nearest source between the
        // survey and handoff. Recheck the exact planned water cell from
        // the current footing, never substitute another source or lava pour.
        let pinned = if water { Some(plan.get("observedAt")?) } else { None };
        let site = choose(s, w, water, pinned)?;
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
                    || !pour_site(s, w, p, bank)
                    || !carried(s, "water_bucket")
                {
                    return None;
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
                    return Some(("player.look".into(), Json::obj().with("yaw", c.yaw?).with("pitch", c.pitch?)));
                }
                self.poured = Some(s.tick);
                self.click = Some(s.tick);
                return Some(("world.use_block".into(), args));
            }
        } else {
            if !s.on_ground || s.in_water || !dry(w, s.feet()) || s.feet().dist_sqr(self.site.stand) > 1 {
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
}
