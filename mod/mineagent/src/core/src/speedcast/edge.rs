//! Four-source rim pour. Local x runs along the bank, z into the lake,
//! y=0 is the lava layer. A step is completed by its receipts, never time.
use super::*;

#[derive(Clone, Copy, Debug)]
struct Rim {
    origin: BlockPos,
    inward: (i32, i32),
}
impl Rim {
    fn p(self, x: i32, y: i32, z: i32) -> BlockPos {
        let (dx, dz) = self.inward;
        self.origin.offset(dz * x + dx * z, y, dx * (-x) + dz * z)
    }
    fn dry(self, w: &dyn BlockView, x: i32, z: i32) -> bool {
        let p = self.p(x, 0, z);
        bank(w, p) && air(w, p.up()) && air(w, p.up().up())
    }
    fn plan(self, s: &Snapshot, w: &dyn BlockView) -> Option<Plan> {
        for x in 0..4 {
            if !source(w, self.p(x, 0, 0), false) || !self.dry(w, x, -1) {
                return None;
            }
            if (1..=2).contains(&x)
                && (!bank(w, self.p(x, -1, 0)) || !source(w, self.p(x, 0, 1), false))
            {
                return None;
            }
            for z in [-2, -1, 0, 1] {
                if z < 0 && !bank(w, self.p(x, 0, z)) {
                    return None;
                }
                for y in 1..=5 {
                    let p = self.p(x, y, z);
                    if !air(w, p) || occupied(s, p) && p != s.feet() && p != s.feet().up() && z >= 0
                    {
                        return None;
                    }
                }
            }
        }
        let start = self.p(1, 1, -1);
        let mut ctx = crate::path::PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_parkour = false;
        ctx.allow_water = false;
        ctx.max_fall = 1;
        if !crate::path::plan(&ctx, s.feet(), &crate::path::Goal::Block(start), 160).complete {
            return None;
        }
        // Keep the actual shore paired with each scoop. Never predict that
        // cooling the pool will create a safe new walking surface.
        let mut supply = Vec::new();
        for side in [4, -1] {
            for z in -1..=8 {
                if !self.dry(w, side, z) {
                    break;
                }
                if z < 1 {
                    continue;
                }
                let stand = self.p(side, 1, z);
                let mut preview = s.clone();
                preview.pos = stand.bottom_center();
                for depth in 1..=3 {
                    let x = if side == 4 {
                        side - depth
                    } else {
                        side + depth
                    };
                    if z == 1 && (1..=2).contains(&x) {
                        continue;
                    }
                    let q = self.p(x, 0, z);
                    if source(w, q, false)
                        && air(w, q.up())
                        && can_collect(&preview, w, q)
                        && !supply.iter().any(|&(_, p)| p == q)
                    {
                        supply.push((stand, q));
                    }
                }
            }
            if supply.len() >= 10 {
                break;
            }
        }
        (supply.len() >= 10).then_some(Plan { rim: self, supply })
    }
}

fn bank(w: &dyn BlockView, p: BlockPos) -> bool {
    solid(w, p)
        && w.block(p).is_some_and(|b| {
            matches!(
                b.id.as_str(),
                "stone"
                    | "grass_block"
                    | "dirt"
                    | "coarse_dirt"
                    | "andesite"
                    | "granite"
                    | "diorite"
                    | "sandstone"
                    | "deepslate"
                    | "clay"
                    | "tuff"
                    | "podzol"
                    | "obsidian"
                    | "cobblestone"
            )
        })
}
fn eligible(s: &Snapshot) -> bool {
    safe(s)
        && s.integrated
        && s.health >= 16.
        && !s.in_water
        && s.on_ground
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.vehicle.is_none()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
}
fn plug_hand(s: &Snapshot) -> Option<&'static str> {
    [
        "netherite_shovel",
        "diamond_shovel",
        "iron_shovel",
        "stone_shovel",
        // Hand-speed digging with a building block preserves tool durability.
        "cobblestone",
        "dirt",
    ]
    .into_iter()
    .find(|id| {
        s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short() == *id && i.count > 0 && i.durability_left() != Some(0))
    })
}
struct Plan {
    rim: Rim,
    supply: Vec<(BlockPos, BlockPos)>,
}
fn choose(s: &Snapshot, w: &dyn BlockView) -> Option<Plan> {
    if !eligible(s)
        || igniter(s) != Some("flint_and_steel")
        || plug_hand(s).is_none()
        || s.count("lava_bucket") > 0
        || s.inventory.iter().take(36).filter(|v| v.is_none()).count() < 2
        || [
            ("water_bucket", 1),
            ("bucket", 1),
            ("dirt", 1),
            ("cobblestone", 9),
        ]
        .iter()
        .any(|&(id, n)| {
            s.inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|i| i.short() == id)
                .map(|i| i.count)
                .sum::<u32>()
                < n
        })
    {
        return None;
    }
    let f = s.feet();
    let mut candidates = Vec::new();
    for dx in -5..=5 {
        for dz in -5..=5 {
            let water = f.offset(dx, -1, dz);
            if !source(w, water, false) {
                continue;
            }
            for inward in DIR {
                let (a, b) = inward;
                let stand = water.offset(-a, 1, -b);
                if bank(w, stand.down()) && air(w, stand) {
                    candidates.push((
                        stand.dist_sqr(f),
                        Rim {
                            origin: water.offset(-b, 0, a),
                            inward,
                        },
                    ));
                }
            }
        }
    }
    candidates.sort_by_key(|k| k.0);
    candidates
        .into_iter()
        .take(12)
        .find_map(|(_, r)| r.plan(s, w))
}
pub(super) fn hint(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    let plan = choose(s, w)?;
    Some(
        Json::obj()
            .with("kind", "speedcast")
            .with("compactEdge", true)
            .with("observedAt", plan.rim.p(1, 1, -1).arr())
            .with("base", plan.rim.origin.arr())
            .with("blocksNeeded", 10)
            .with("sources", plan.supply.len()),
    )
}

// Each face is selected from the two world cells and verified against
// the game's current pick by world.use_block before issuing a click.
fn face(from: BlockPos, to: BlockPos) -> Option<&'static str> {
    Some(match (to.x - from.x, to.y - from.y, to.z - from.z) {
        (0, 1, 0) => "up",
        (1, 0, 0) => "east",
        (-1, 0, 0) => "west",
        (0, 0, 1) => "south",
        (0, 0, -1) => "north",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Place(BlockPos, BlockPos, &'static str),
    Remove(BlockPos),
    Scoop(BlockPos, bool),
    Cast(BlockPos, BlockPos, BlockPos),
    Ignite(BlockPos),
}

type Job = (BlockPos, Act);
fn program(r: Rim) -> Vec<Job> {
    let p = |x, y, z| r.p(x, y, z);
    let edge = |x| p(x, 1, -1);
    let high = p(1, 3, -2);
    let low = p(2, 2, -2);
    let mut v = vec![
        (edge(1), Act::Place(p(1, 0, 0), p(1, -1, 0), "dirt")),
        (edge(2), Act::Place(p(2, 0, 0), p(1, 0, 0), "water_bucket")),
        (edge(1), Act::Remove(p(1, 0, 0))),
        (edge(2), Act::Scoop(p(2, 0, 0), true)),
    ];
    for (stand, x, y, z) in [
        (edge(1), 1, 1, 1),
        (edge(1), 1, 2, 1),
        (edge(1), 1, 1, -2),
        (edge(1), 1, 2, -2),
        (edge(2), 2, 1, -2),
        (low, 1, 3, 1),
        (high, 1, 4, 1),
    ] {
        let q = p(x, y, z);
        v.push((stand, Act::Place(q, q.down(), "cobblestone")));
    }
    for x in [2, 3] {
        v.push((
            edge(x),
            Act::Place(p(x, 4, 1), p(x - 1, 4, 1), "cobblestone"),
        ));
    }
    for (side, wx, step) in [(0, 1, high), (3, 2, low)] {
        let src = p(wx, 4, 0);
        v.push((edge(wx), Act::Place(src, p(wx, 4, 1), "water_bucket")));
        for y in 1..=3 {
            let cell = p(side, y, 0);
            v.push((
                if y == 3 { step } else { edge(side) },
                Act::Cast(cell, cell.down(), p(wx, y, 0)),
            ));
        }
        if side == 3 {
            v.push((edge(1), Act::Cast(p(1, 4, 0), p(1, 4, 1), src)));
            v.push((edge(1), Act::Cast(p(1, 0, 0), p(1, -1, 0), p(2, 0, 0))));
            v.push((edge(2), Act::Cast(p(2, 0, 0), p(2, -1, 0), p(2, 1, 0))));
        }
        v.push((edge(wx), Act::Scoop(src, true)));
    }
    // The last pour sits on a completed post. Draw the last lava first
    // and recover the source immediately after the obsidian receipt.
    let corner = p(3, 4, 0);
    v.push((low, Act::Place(corner, p(3, 4, 1), "water_bucket")));
    v.push((low, Act::Cast(p(2, 4, 0), p(2, 4, 1), corner)));
    v.push((low, Act::Scoop(corner, true)));
    v.push((edge(2), Act::Ignite(p(2, 1, 0))));
    v
}

struct Receipt {
    act: Act,
    clicked: u64,
    before: u32,
    empty: u32,
}
impl Receipt {
    fn done(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let used = |id: &str| s.count(id) + 1 == self.before;
        match self.act {
            Act::Place(q, _, "water_bucket") => {
                used("water_bucket") && s.count("bucket") == self.empty + 1 && source(w, q, true)
            }
            Act::Place(q, _, id) => used(id) && w.block(q).is_some_and(|b| b.id == id),
            Act::Cast(q, _, _) => {
                used("lava_bucket") && s.count("bucket") == self.empty + 1 && obs(w, q)
            }
            Act::Scoop(p, water) => {
                s.count("bucket") + 1 == self.empty
                    && s.count(if water { "water_bucket" } else { "lava_bucket" })
                        == self.before + 1
                    && w.block(p).is_some()
                    && !source(w, p, water)
            }
            Act::Ignite(p) => w.block(p).is_some_and(|b| b.id == "nether_portal"),
            Act::Remove(_) => false,
        }
    }
}
pub(super) struct Run {
    plan: Plan,
    jobs: Vec<Job>,
    i: usize,
    started: u64,
    progress: u64,
    receipt: Option<Receipt>,
    water: Option<BlockPos>,
    cut: Option<u64>,
}
impl Run {
    pub(super) fn start(s: &Snapshot, w: &dyn BlockView, j: &Json) -> Option<Self> {
        if j.s("kind") != Some("speedcast")
            || j.b("compactEdge") != Some(true)
            || j.b("allowBreak") != Some(true)
            || j.b("allowPlace") != Some(true)
        {
            return None;
        }
        let plan = choose(s, w)?;
        let r = plan.rim;
        if j.get("base") != Some(&Json::from(r.origin.arr()))
            || j.get("observedAt") != Some(&Json::from(r.p(1, 1, -1).arr()))
        {
            return None;
        }
        Some(Self {
            plan,
            jobs: program(r),
            i: 0,
            started: s.tick,
            progress: s.tick,
            receipt: None,
            water: None,
            cut: None,
        })
    }

    fn scoop(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Job> {
        let mut best = None;
        let mut score = i64::MAX;
        for &(stand, q) in &self.plan.supply {
            if !source(w, q, false)
                || !air(w, q.up())
                || !bank(w, stand.down())
                || !air(w, stand)
                || !air(w, stand.up())
            {
                continue;
            }
            if can_collect(s, w, q) {
                return Some((s.feet(), Act::Scoop(q, false)));
            }
            let cost = stand.dist_sqr(s.feet());
            if cost < score {
                let mut preview = s.clone();
                preview.pos = stand.bottom_center();
                if can_collect(&preview, w, q) {
                    best = Some((stand, Act::Scoop(q, false)));
                    score = cost;
                }
            }
        }
        best
    }

    fn advance(&mut self, s: &Snapshot) {
        self.i += 1;
        self.progress = s.tick;
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if !safe(s)
            || !s.integrated
            || s.tick.checked_sub(self.started)? > 2400
            || s.tick.checked_sub(self.progress)? > 360
            || s.health < 16.
            || s.damage_taken > 0.
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| {
                e.is_player
                    || e.short_kind() == "player"
                    || e.alive
                        && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(s.pos) < 144.
            })
        {
            return None;
        }
        if s.screen_open || s.menu.is_some() || !s.on_ground || s.vel.horizontal_length() > 0.08 {
            return Some(pause());
        }
        if let Some(receipt) = &self.receipt {
            let age = s.tick.checked_sub(receipt.clicked)?;
            if !receipt.done(s, w) {
                return (age < 26).then(pause);
            }
            if age < 4 {
                return Some(pause());
            }
            match receipt.act {
                Act::Place(p, _, "water_bucket") => self.water = Some(p),
                Act::Scoop(_, true) => self.water = None,
                _ => {}
            }
            if !matches!(receipt.act, Act::Scoop(_, false)) {
                self.advance(s);
            } else {
                self.progress = s.tick;
            }
            self.receipt = None;
        }
        if self.water.is_some_and(|q| !source(w, q, true)) {
            return None;
        }
        let r = self.plan.rim;
        let p = |x, y, z| r.p(x, y, z);
        // If the plug won't break or its replacement never wets both sides,
        // reclaim our own source before abandoning the mould. Do not keep
        // attacking indefinitely or start excavating a cobblestone plug.
        if self.i == 2
            && self
                .cut
                .is_some_and(|tick| s.tick.saturating_sub(tick) >= 40)
            && self.water == Some(p(2, 0, 0))
        {
            self.jobs.truncate(3);
            self.jobs[2] = (p(2, 1, -1), Act::Scoop(p(2, 0, 0), true));
        }
        let (mut stand, mut act) = *self.jobs.get(self.i)?;
        if self.i >= 4
            && ![(0, 0), (3, 0), (1, 1), (2, 1)]
                .into_iter()
                .all(|(x, z)| obs(w, p(x, 0, z)))
        {
            return None;
        }
        // Keep an empty bucket available for the source after each batch.
        // Reserve two casts for the drain pair and the last full bucket for
        // the corner, which cannot be left running while walking to the bank.
        let want = match act {
            Act::Cast(q, _, _) if q == p(1, 0, 0) => 2,
            // Pair adjacent pours while already collecting at the lake.
            // Never carry the spare load across a water recovery.
            Act::Cast(q, _, _)
                if q.y > r.origin.y
                    && s.count("bucket") > 0
                    && self.plan.supply.iter().any(|(at, _)| *at == s.feet())
                    && matches!(self.jobs.get(self.i+1),Some((_,Act::Cast(next,_,_))) if next.y>r.origin.y) =>
            {
                2
            }
            Act::Cast(_, _, _) => 1,
            Act::Place(q, _, "water_bucket") if q == p(3, 4, 0) => 1,
            _ => 0,
        };
        if s.count("lava_bucket") < want {
            if s.count("bucket") == 0 {
                return None;
            }
            (stand, act) = self.scoop(s, w)?;
        }
        if s.feet() != stand {
            if !solid(w, stand.down()) || !air(w, stand) || !air(w, stand.up()) {
                return Some(pause());
            }
            return Some(walk(stand));
        }
        let (id, step) = match act {
            Act::Remove(q) => {
                if !w.block(q).is_some_and(|b| b.id == "dirt") {
                    if self.cut.is_none() {
                        return None;
                    }
                    if w.block(q).is_some_and(|b| b.is_water())
                        && [(0, 0), (3, 0), (1, 1), (2, 1)]
                            .into_iter()
                            .all(|(x, z)| obs(w, p(x, 0, z)))
                    {
                        self.advance(s);
                    }
                    return Some(pause());
                }
                let tool = plug_hand(s)?;
                if !held(s, tool) {
                    return Some(ready(tool));
                }
                if !matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==q) {
                    let at = q.center();
                    return Some((
                        "player.look".into(),
                        Json::obj().with("x", at.x).with("y", at.y).with("z", at.z),
                    ));
                }
                self.cut.get_or_insert(s.tick);
                return Some(("edge.break".into(), xyz(q)));
            }
            Act::Scoop(q, water) => {
                if s.count("bucket") == 0 || !source(w, q, water) || water && self.water != Some(q)
                {
                    return None;
                }
                if !can_collect(s, w, q) || matches!(s.crosshair, Some(Crosshair::Entity { .. })) {
                    return None;
                }
                if let Some(step) = prepare_collection(s, w, q) {
                    return Some(step);
                }
                (
                    if water { "water_bucket" } else { "lava_bucket" },
                    ("player.use_item".into(), Json::obj().with("item", "bucket")),
                )
            }
            _ => {
                let (q, support, id) = match act {
                    Act::Place(q, support, id) => {
                        if q == p(1, 0, 0) || q == p(2, 0, 0) {
                            if !source(w, q, false) {
                                return None;
                            }
                        } else if !air(w, q) {
                            return (s.tick - self.progress < 70).then(pause);
                        }
                        (q, support, id)
                    }
                    Act::Cast(q, support, coolant) => {
                        if self.water.is_none()
                            || !w.block(q).is_some_and(|b| {
                                b.is_air() || matches!(b.fluid, Fluid::Water { source: false, .. })
                            })
                        {
                            return None;
                        }
                        if !w.block(coolant).is_some_and(|b| b.id == "water") {
                            return (s.tick - self.progress < 90).then(pause);
                        }
                        (q, support, "lava_bucket")
                    }
                    Act::Ignite(q) => {
                        if self.water.is_some()
                            || s.count("water_bucket") == 0
                            || !CAST.iter().all(|&(x, y, _)| obs(w, p(x, y, 0)))
                        {
                            return None;
                        }
                        if !(1..=2).all(|x| (1..=3).all(|y| air(w, p(x, y, 0)))) {
                            return (s.tick - self.progress < 140).then(pause);
                        }
                        (q, q.down(), "flint_and_steel")
                    }
                    _ => unreachable!(),
                };
                if occupied(s, q) || !bank(w, support) || s.count(id) == 0 {
                    return None;
                }
                if !held(s, id) {
                    return Some(ready(id));
                }
                let args = xyz(support).with("face", face(support, q)?);
                let (reply, c) = crate::utility::command("world.use_block", &args, s, w)?;
                if reply.get("error").is_some() {
                    return None;
                }
                if !c.use_click {
                    return Some((
                        "player.look".into(),
                        Json::obj().with("yaw", c.yaw?).with("pitch", c.pitch?),
                    ));
                }
                (id, ("world.use_block".into(), args))
            }
        };
        self.receipt = Some(Receipt {
            act,
            clicked: s.tick,
            before: s.count(id),
            empty: s.count("bucket"),
        });
        Some(step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    fn fixture(inward: (i32, i32)) -> (Rim, Sim) {
        let r = Rim {
            origin: BlockPos::new(0, 63, 0),
            inward,
        };
        let mut sim = Sim::new(GridWorld::flat(), r.p(1, 1, -2).bottom_center());
        for x in 0..4 {
            for z in 0..6 {
                sim.world.set(r.p(x, 0, z), "lava");
            }
        }
        for (slot, id) in [
            "dirt",
            "cobblestone",
            "water_bucket",
            "bucket",
            "iron_shovel",
            "flint_and_steel",
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(slot, id, if slot == 1 { 9 } else { 1 });
        }
        (r, sim)
    }
    fn snapshot(sim: &Sim) -> Snapshot {
        let mut s = sim.snapshot();
        s.integrated = true;
        s
    }
    fn launch(sim: &Sim) -> Run {
        let s = snapshot(sim);
        let j = hint(&s, &sim.world)
            .unwrap()
            .with("allowBreak", true)
            .with("allowPlace", true);
        Run::start(&s, &sim.world, &j).unwrap()
    }
    #[test]
    fn compact_rim_revalidates_authority_bank_and_tool() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let s = snapshot(&sim);
            let j = hint(&s, &sim.world).unwrap();
            assert_eq!(j.get("base"), Some(&Json::from(r.origin.arr())));
            assert!(Run::start(&s, &sim.world, &j).is_none());
            let authorized = j.with("allowBreak", true).with("allowPlace", true);
            assert!(Run::start(&s, &sim.world, &authorized).is_some());
            sim.world.set(r.p(1, -1, 0), "lava");
            assert!(Run::start(&s, &sim.world, &authorized).is_none());
            sim.inventory[1] = None;
            assert!(hint(&snapshot(&sim), &sim.world).is_none());
        }
    }
    #[test]
    fn one_sided_receipts_never_authorize_break_or_another_pour() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        sim.pos = r.p(1, 1, -1).bottom_center();
        let p = r.p(1, 0, 0);
        run.receipt = Some(Receipt {
            act: run.jobs[0].1,
            clicked: 0,
            before: 1,
            empty: 1,
        });
        sim.world.set(p, "dirt");
        sim.tick = 10;
        assert_eq!(
            run.next(&snapshot(&sim), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.inventory[0] = None;
        sim.world.set(p, "air");
        sim.tick = 27;
        assert!(run.next(&snapshot(&sim), &sim.world).is_none());
        assert_eq!(run.i, 0);
        let receipt = Receipt {
            act: Act::Cast(p, p.down(), p.up()),
            clicked: 0,
            before: 1,
            empty: 0,
        };
        sim.world.set(p, "cobblestone");
        assert!(!receipt.done(&snapshot(&sim), &sim.world));
        sim.world.set(p, "obsidian");
        assert!(receipt.done(&snapshot(&sim), &sim.world));
    }
    #[test]
    fn no_conversion_without_observed_coolant_or_both_footings() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        run.i = 2;
        run.cut = Some(0);
        let water = r.p(2, 0, 0);
        run.water = Some(water);
        sim.pos = r.p(1, 1, -1).bottom_center();
        sim.world.set(water, "water");
        sim.world.set(r.p(1, 0, 0), "water[level=1]");
        for (x, z) in [(0, 0), (3, 0), (2, 1)] {
            sim.world.set(r.p(x, 0, z), "obsidian");
        }
        assert_eq!(
            run.next(&snapshot(&sim), &sim.world).unwrap().0,
            "game.get_state"
        );
        assert_eq!(run.i, 2);
        sim.world.set(r.p(1, 0, 1), "obsidian");
        run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(run.i, 3);
        run.i = run
            .jobs
            .iter()
            .position(|(_, a)| matches!(a, Act::Cast(..)))
            .unwrap();
        sim.pos = run.jobs[run.i].0.bottom_center();
        let src = r.p(1, 4, 0);
        run.water = Some(src);
        sim.world.set(src, "water");
        sim.give(2, "lava_bucket", 1);
        sim.selected = 2;
        assert_eq!(
            run.next(&snapshot(&sim), &sim.world).unwrap().0,
            "game.get_state"
        );
        sim.tick = 91;
        assert!(run.next(&snapshot(&sim), &sim.world).is_none());
    }

    #[test]
    fn untooled_runner_can_only_cut_the_confirmed_plug() {
        let (r, mut sim) = fixture((0, 1));
        assert_eq!(plug_hand(&snapshot(&sim)), Some("iron_shovel"));
        sim.inventory[4] = None;
        let mut run = launch(&sim);
        let q = r.p(1, 0, 0);
        let src = r.p(2, 0, 0);
        sim.pos = r.p(1, 1, -1).bottom_center();
        sim.world.set(q, "dirt");
        sim.world.set(src, "water");
        sim.inventory[0] = None;
        sim.inventory[2] = None;
        sim.selected = 1;
        run.i = 2;
        run.water = Some(src);
        let mut s = snapshot(&sim);
        s.crosshair = Some(Crosshair::Block {
            pos: q.up(),
            face: [0, 1, 0],
        });
        assert_eq!(run.next(&s, &sim.world).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: q,
            face: [0, 1, 0],
        });
        assert_eq!(run.next(&s, &sim.world).unwrap().0, "edge.break");
        sim.world.set(q, "cobblestone");
        s.tick += 1;
        assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
        assert_eq!(run.i, 2);
    }

    #[test]
    fn lost_break_input_recovers_the_source_instead_of_swinging_forever() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        let src = r.p(2, 0, 0);
        run.i = 2;
        run.cut = Some(2);
        run.water = Some(src);
        sim.world.set(r.p(1, 0, 0), "dirt");
        sim.world.set(src, "water");
        sim.tick = 42;
        sim.pos = r.p(2, 1, -1).bottom_center();
        sim.inventory[2] = None;
        let next = run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(next.0, "inventory.ensure_hotbar");
        assert_eq!(next.1.s("item"), Some("bucket"));
        assert_eq!(run.jobs.len(), 3);
        assert!(matches!(run.jobs[2].1,Act::Scoop(q,true) if q==src));
    }

    // Horizon 7ec3f5b Game::pick ignores standalone liquids for normal block
    // use. Sim::crosshair intentionally treats lava as a solid obstacle for
    // its mining tests. Correct only the pick ray here, never the world
    // passed to utility::command or the separate SOURCE_ONLY bucket ray.
    fn block_pick(sim: &Sim) -> Snapshot {
        let mut s = snapshot(sim);
        let mut grid = sim.world.clone();
        for id in grid.blocks.values_mut() {
            if id == "lava" {
                *id = "air".into();
            }
        }
        let mut caster = Sim::new(grid, sim.pos);
        caster.yaw = sim.yaw;
        caster.pitch = sim.pitch;
        s.crosshair = caster.crosshair();
        s
    }

    // Geometry only. The simulated world cannot model vanilla fluid ticks.
    // Check actual ray picks from all prescribed stances after each edit.
    #[test]
    fn every_edge_click_has_a_visible_support_in_all_four_rotations() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut casts = 0;
            for (stand, act) in program(r) {
                sim.pos = stand.bottom_center();
                assert!(
                    solid(&sim.world, stand.down()) && air(&sim.world, stand),
                    "{dir:?} {act:?}"
                );
                let (q, b, id) = match act {
                    Act::Place(q, b, id) => (q, b, if id == "water_bucket" { "water" } else { id }),
                    Act::Cast(q, b, _) => {
                        casts += 1;
                        (q, b, "obsidian")
                    }
                    Act::Ignite(q) => (q, q.down(), "nether_portal"),
                    Act::Remove(q) => {
                        sim.world.set(q, "air");
                        for (x, z) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
                            sim.world.set(r.p(x, 0, z), "obsidian");
                        }
                        continue;
                    }
                    Act::Scoop(q, true) => {
                        assert!(
                            can_collect(&snapshot(&sim), &sim.world, q),
                            "{dir:?} {act:?}"
                        );
                        sim.world.set(q, "air");
                        continue;
                    }
                    _ => unreachable!(),
                };
                assert!(bank(&sim.world, b), "{dir:?} {act:?}");
                let args = xyz(b).with("face", face(b, q).unwrap());
                let (reply, c) = crate::utility::command(
                    "world.use_block",
                    &args,
                    &block_pick(&sim),
                    &sim.world,
                )
                .unwrap();
                assert!(reply.get("error").is_none(), "{dir:?} {act:?}: {reply}");
                if !c.use_click {
                    sim.yaw = c.yaw.unwrap();
                    sim.pitch = c.pitch.unwrap();
                    let (_, click) = crate::utility::command(
                        "world.use_block",
                        &args,
                        &block_pick(&sim),
                        &sim.world,
                    )
                    .unwrap();
                    assert!(
                        click.use_click,
                        "{dir:?} {act:?} {:?}",
                        block_pick(&sim).crosshair
                    );
                }
                sim.world.set(q, id);
            }
            assert_eq!(casts, 10);
            assert!(CAST.iter().all(|&(x, y, _)| obs(&sim.world, r.p(x, y, 0))));
        }
    }
}
