//! Four-source rim pour. Local x runs along the bank, z into the lake,
//! y=0 is the lava layer. A step is completed by its receipts, never time.
use super::*;
pub(super) mod fire;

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
    // Only one side outlet at the source height, above the second drain.
    // The front pocket replaces the verified dirt plug after the columns set.
    fn collar(self, w: &dyn BlockView, src: BlockPos, material: &str) -> bool {
        let cobble = |x, z| {
            w.block(self.p(x, 4, z))
                .is_some_and(|b| b.id == "cobblestone")
        };
        if src == self.p(1, 4, 0) {
            cobble(1, 1)
                && cobble(0, 0)
                && cobble(2, 1)
                && w.block(self.p(1, 4, -1)).is_some_and(|b| b.id == material)
                && w.block(self.p(2, 4, 0)).is_some_and(|b| {
                    b.is_air()
                        || b.id == "obsidian"
                        || matches!(b.fluid, Fluid::Water { source: false, .. })
                })
        } else if src == self.p(1, 4, -1) {
            cobble(0, -1) && cobble(1, 1) && obs(w, self.p(2, 4, 0))
        } else {
            false
        }
    }
    fn leak(self, w: &dyn BlockView) -> bool {
        // The failed unguarded run wet x=1,z=-1 and x=0,z=0 at y=4
        // ten ticks after the source appeared. Recheck before every trip.
        (1..=4).any(|y| {
            [(0, 0), (1, -1), (2, -1), (3, 0), (1, 1), (2, 1)]
                .into_iter()
                .any(|(x, z)| w.block(self.p(x, y, z)).is_none_or(|b| b.is_water()))
        })
    }
    fn dry(self, w: &dyn BlockView, x: i32, z: i32) -> bool {
        let p = self.p(x, 0, z);
        bank(w, p) && transit(w, p.up()) && air(w, p.up().up())
    }
    fn plan(self, s: &Snapshot, w: &dyn BlockView) -> Option<Plan> {
        self.inspect(s, w).ok()
    }
    fn inspect(self, s: &Snapshot, w: &dyn BlockView) -> Result<Plan, &'static str> {
        let mut trim = Vec::new();
        // Only the plug needs a bottom click during setup. On the other
        // side water clicks the plug itself and may cool a source below.
        let deep_drain = source(w, self.p(2, -1, 0), false);
        for x in 0..4 {
            if !source(w, self.p(x, 0, 0), false) {
                return Err("rimSource");
            }
            if !self.dry(w, x, -1) {
                return Err(if w.block(self.p(x, 2, -1)).is_some_and(|b| {
                    matches!(b.id.as_str(), "fire" | "soul_fire")
                }) {
                    "shoreFire"
                } else {
                    "shoreClearance"
                });
            }
            if (1..=2).contains(&x)
                && (!(x == 2 && deep_drain) && !bank(w, self.p(x, -1, 0))
                    || !source(w, self.p(x, 0, 1), false))
            {
                return Err("supportOrDrain");
            }
            for z in [-2, -1, 0, 1] {
                if z < 0 && !bank(w, self.p(x, 0, z)) {
                    return Err("rearFloor");
                }
                for y in 1..=5 {
                    let p = self.p(x, y, z);
                    if !air(w, p) {
                        if z >= 0 || y != 1 {
                            return Err("clearance");
                        }
                        let id = plant(w, p).ok_or("obstruction")?;
                        // The two step bases are building cells. The front
                        // row supplies our close-range block and bucket rays.
                        // Leave outer transit cells untouched.
                        if z == -1 || (1..=2).contains(&x) {
                            if trim.len() == 2 {
                                return Err("trimLimit");
                            }
                            trim.push((p, id));
                        }
                    }
                    if z >= 0 && occupied(s, p) && p != s.feet() && p != s.feet().up() {
                        return Err("occupied");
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
        // A completed bank approach normally ends one step behind the
        // lip. Prove that step directly, even when the earlier survey has
        // consumed this tick's A* allowance. Keep the normal search for
        // other approaches and never assume a walk across an obstruction.
        let mut moves = Vec::new();
        if s.feet() == self.p(1, 1, -2) {
            ctx.neighbours(s.feet(), &mut moves);
        }
        if s.feet() != start && !moves.iter().any(|m| {
            m.to == start && m.kind == crate::path::MoveKind::Traverse
                && m.breaks.is_empty() && m.place.is_none()
        }) {
            let route = crate::path::plan(&ctx, s.feet(), &crate::path::Goal::Block(start), 160);
            if !route.complete {
                return Err(route.reason);
            }
        }
        // Keep the actual shore paired with each scoop. Never predict that
        // cooling the pool will create a safe new walking surface.
        let mut supply = Vec::new();
        let mut shores = [(4, 0), (-1, 0)];
        for (side, end) in &mut shores {
            let side = *side;
            for z in -1..=8 {
                if !self.dry(w, side, z) {
                    break;
                }
                if z < 1 {
                    continue;
                }
                *end = z;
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
        // Nine perpendicular donors already suffice with the proven
        // opening salvage. Preserve that plan before considering a fan.
        let direct = supply.len();
        if direct < 9 {
            self.donor_fan(s, w, shores, &mut supply);
        }
        if supply.len() < 9 {
            self.wide_donors(s, w, &mut supply);
        }
        let fan_donors = supply.len() - direct;
        trim.sort_by_key(|(q, _)| q.dist_sqr(start));
        // A narrow pool can still fund all ten pours. After the plug is
        // set, the second center is about to be replaced by water. Save
        // that source first, from the same dry stance as the water click.
        if supply.len() == 9 {
            let mut preview = s.clone();
            preview.pos = self.p(2, 1, -1).bottom_center();
            if !can_collect(&preview, w, self.p(2, 0, 0)) {
                return Err("rimRay");
            }
        }
        (supply.len() >= 9).then_some(Plan {
            rim: self,
            deep_drain,
            supply,
            fan_donors,
            trim,
        }).ok_or("supplyRays")
    }

    // On a widening lake the normal side paths enter lava immediately.
    // Travel along the dry front row before turning onto a parallel shore.
    // Never detour around an unknown cell or a blocked walk on a narrow lake.
    fn wide_donors(self, s: &Snapshot, w: &dyn BlockView, supply: &mut Vec<(BlockPos, BlockPos)>) {
        let mut preview = s.clone();
        for (edge, sign) in [(4, 1), (-1, -1)] {
            if !source(w, self.p(edge, 0, 1), false) || !self.dry(w, edge, -1) {
                continue;
            }
            for shift in 1..=2 {
                let x = edge + shift * sign;
                if !self.dry(w, x, -1) {
                    break;
                }
                for z in 0..=4 {
                    if !self.dry(w, x, z) {
                        break;
                    }
                    if z == 0 {
                        continue;
                    }
                    let stand = self.p(x, 1, z);
                    preview.pos = stand.bottom_center();
                    // The two central cells on row 1 become water stops.
                    // Keep rays parallel there. Farther out a diagonal
                    // scoop may reach the next row before the shore turns.
                    for (depth, advance) in [(1, 0), (2, 0), (1, 1), (2, 1)] {
                        if z == 1 && advance != 0 {
                            continue;
                        }
                        let q = self.p(x - sign * depth, 0, z + advance);
                        if !supply.iter().any(|&(_, p)| p == q)
                            && source(w, q, false) && air(w, q.up()) && can_collect(&preview, w, q)
                        {
                            supply.push((stand, q));
                            if supply.len() >= 12 {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    fn bank_xz(self, q: BlockPos) -> (i32, i32) {
        let (a, b) = self.inward;
        let (dx, dz) = (q.x - self.origin.x, q.z - self.origin.z);
        (b * dx - a * dz, a * dx + b * dz)
    }

    fn connected(self, w: &dyn BlockView, x: i32, z: i32) -> bool {
        let turn = if x < 0 { x..=-1 } else { 4..=x };
        turn.into_iter().all(|a| self.dry(w, a, -1))
            && (0..=z).all(|row| self.dry(w, x, row))
    }

    // A bend or boulder can end a walkable shore before its last reachable
    // donor. Use only the uninterrupted bank already proved by inspect().
    // All rays stay beyond the built mould (z >= 2), except from z=1 where
    // they stay in the outermost lane (x=0 or 3), clear of both backstops.
    fn donor_fan(
        self, s: &Snapshot, w: &dyn BlockView, shores: [(i32, i32); 2],
        supply: &mut Vec<(BlockPos, BlockPos)>,
    ) {
        let mut budget = 24;
        let mut preview = s.clone();
        for (side, end) in shores {
            for z in 1..=end {
                let stand = self.p(side, 1, z);
                preview.pos = stand.bottom_center();
                for offset in [1, 2, -1, -2] {
                    let row = z + offset;
                    if !(2..=8).contains(&row) {
                        continue;
                    }
                    for depth in 1..=if z == 1 { 1 } else { 2 } {
                        let x = if side == 4 { side - depth } else { side + depth };
                        let q = self.p(x, 0, row);
                        if supply.iter().any(|&(_, p)| p == q)
                            || !source(w, q, false) || !air(w, q.up())
                        {
                            continue;
                        }
                        budget -= 1;
                        if can_collect(&preview, w, q) {
                            supply.push((stand, q));
                        }
                        // Two alternate sources for off-center misses. The
                        // ordinary click and receipt checks remain mandatory.
                        if supply.len() >= 12 || budget == 0 {
                            return;
                        }
                    }
                }
            }
        }
    }
}

fn plant(w: &dyn BlockView, p: BlockPos) -> Option<&'static str> {
    let b = w.block(p)?;
    if !b.passable() || b.fluid != Fluid::None || b.unsafe_floor {
        return None;
    }
    match b.id.as_str() {
        "short_grass" => Some("short_grass"),
        "fern" => Some("fern"),
        "leaf_litter" => Some("leaf_litter"),
        _ => None,
    }
}

fn transit(w: &dyn BlockView, p: BlockPos) -> bool {
    air(w, p) || plant(w, p).is_some()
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
        "water_bucket",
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
fn pick(s: &Snapshot, uses: u32) -> Option<&'static str> {
    [
        "stone_pickaxe",
        "iron_pickaxe",
        "diamond_pickaxe",
        "netherite_pickaxe",
    ]
    .into_iter()
    .find(|id| {
        let mut stock = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .filter(|i| i.short() == *id && i.count > 0);
        // Hotbar selection is by ID. Every matching pick must be usable.
        stock.clone().next().is_some()
            && stock.all(|i| i.durability_left().is_some_and(|n| n >= uses))
    })
}
fn material(s: &Snapshot) -> Option<&'static str> {
    let dirt = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short() == "dirt")
        .map(|i| i.count)
        .sum::<u32>();
    if dirt >= 2 {
        Some("dirt")
    } else {
        pick(s, 2).map(|_| "cobblestone")
    }
}
struct Plan {
    rim: Rim,
    deep_drain: bool,
    supply: Vec<(BlockPos, BlockPos)>,
    fan_donors: usize,
    trim: Vec<(BlockPos, &'static str)>,
}
impl Plan {
    fn salvage(&self) -> bool {
        self.supply.len() == 9
    }

    fn donors_intact(&self, w: &dyn BlockView) -> bool {
        self.supply.iter().all(|&(stand, q)| {
            let (x, z) = self.rim.bank_xz(stand);
            source(w, q, false) && air(w, q.up()) && bank(w, stand.down())
                && transit(w, stand) && air(w, stand.up())
                && (matches!(x, -1 | 4) || self.rim.connected(w, x, z))
        })
    }

    fn trim_json(&self) -> Json {
        Json::from(
            self.trim
                .iter()
                .map(|&(q, id)| xyz(q).with("expected", id))
                .collect::<Vec<_>>(),
        )
    }
}
pub(super) fn ready_after_fill(s: &Snapshot, w: &dyn BlockView) -> bool {
    s.count("water_bucket") == 0 && choose_for(s, w, true).is_some()
}
fn choose(s: &Snapshot, w: &dyn BlockView) -> Option<Plan> {
    choose_for(s, w, false)
}
pub(super) fn stocked(s: &Snapshot) -> bool {
    kit(s, false).is_some()
}
pub(super) fn kit(s: &Snapshot, before_fill: bool) -> Option<()> {
    if !eligible(s)
        || igniter(s) != Some("flint_and_steel")
        || plug_hand(s).is_none()
        || s.count("lava_bucket") > 0
        || s.inventory.iter().take(36).filter(|v| v.is_none()).count()
            < if before_fill { 3 } else { 2 }
        || [
            ("water_bucket", if before_fill { 0 } else { 1 }),
            ("bucket", if before_fill { 2 } else { 1 }),
            ("cobblestone", if material(s)? == "dirt" { 12 } else { 14 }),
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
    Some(())
}
fn choose_for(s: &Snapshot, w: &dyn BlockView, before_fill: bool) -> Option<Plan> {
    inspect_bank(s, w, before_fill).ok()
}
fn inspect_bank(s: &Snapshot, w: &dyn BlockView, before_fill: bool) -> Result<Plan, &'static str> {
    kit(s, before_fill).ok_or(if !eligible(s) { "ineligible" } else { "supplies" })?;
    let f = s.feet();
    let mut candidates = Vec::new();
    collect_rims(w, f, -1, &mut candidates);
    // A bucket fill can leave the player one step above the lake. Only
    // rescan on a real downhill lip and only if no level rim was found.
    // inspect() proves an edit-free walk from the original player position.
    if candidates.is_empty() && DIR.into_iter().any(|(x, z)| {
        let p = f.offset(x, -1, z);
        transit(w, p) && air(w, p.up()) && bank(w, p.down())
    }) {
        collect_rims(w, f, -2, &mut candidates);
    }
    candidates.sort_by_key(|k| k.0);
    let mut rejection = "noRim";
    for (_, r) in candidates.into_iter().take(12) {
        match r.inspect(s, w) {
            Ok(p) => return Ok(p),
            Err(reason) if rejection == "noRim" => rejection = reason,
            Err(_) => {}
        }
    }
    Err(rejection)
}

fn collect_rims(w: &dyn BlockView, f: BlockPos, dy: i32, candidates: &mut Vec<(i64, Rim)>) {
    for dx in -5..=5 {
        for dz in -5..=5 {
            let water = f.offset(dx, dy, dz);
            if !source(w, water, false) {
                continue;
            }
            for inward in DIR {
                let (a, b) = inward;
                let stand = water.offset(-a, 1, -b);
                if bank(w, stand.down()) && transit(w, stand) {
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
}
pub(super) fn hint(s: &Snapshot, w: &dyn BlockView) -> Option<Json> {
    preview(s, w).ok()
}
pub(super) fn preview(s: &Snapshot, w: &dyn BlockView) -> Result<Json, &'static str> {
    let plan = inspect_bank(s, w, false)?;
    Ok(
        Json::obj()
            .with("kind", "speedcast")
            .with("compactEdge", true)
            .with("plug", material(s).ok_or("plug")?)
            .with("observedAt", plan.rim.p(1, 1, -1).arr())
            .with("base", plan.rim.origin.arr())
            .with("blocksNeeded", 14)
            .with("trim", plan.trim_json())
            .with("salvageRim", plan.salvage())
            .with("fanDonors", plan.fan_donors)
            .with("deepDrain", plan.deep_drain)
            .with("sources", plan.supply.len() + usize::from(plan.salvage())),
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

impl Act {
    fn describe(self) -> Json {
        let (kind, q, support) = match self {
            Self::Place(q, anchor, item) => (item, q, Some(anchor)),
            Self::Cast(q, anchor, _) => ("cast", q, Some(anchor)),
            Self::Ignite(q) => ("ignite", q, Some(q.down())),
            Self::Scoop(q, true) => ("recoverWater", q, None),
            Self::Scoop(q, false) => ("collectLava", q, None),
            Self::Remove(q) => ("removePlug", q, None),
        };
        Json::obj()
            .with("kind", kind)
            .with("target", q.arr())
            .with("support", support.map(|p| p.arr()))
            .with("face", support.and_then(|p| face(p, q)))
    }
}

// Diagnostics do not participate in click authorization. Keep the last
// three commands so a paired pickup survives the next placement and a
// relatively slow external observer can still distinguish the two losses.
#[derive(Default)]
struct Trace {
    tick: u64,
    stage: &'static str,
    selected: Option<Act>,
    clicks: Vec<Json>,
    pool: Vec<BlockPos>,
    opening_swings: u32,
    opening_cut: Option<u64>,
    opening_result: Option<&'static str>,
    opening_result_tick: Option<u64>,
}
impl Trace {
    fn opening_result(&mut self, tick: u64, result: &'static str) {
        self.opening_result = Some(result);
        self.opening_result_tick = Some(tick);
    }

    fn click(&mut self, s: &Snapshot, w: &dyn BlockView, r: Rim, act: Act) {
        let mut record = act
            .describe()
            .with("tick", s.tick)
            .with("feet", s.pos.arr())
            .with("yaw", s.yaw)
            .with("pitch", s.pitch)
            .with("emptyBefore", s.count("bucket"))
            .with("lavaBefore", s.count("lava_bucket"));
        if let Some(Crosshair::Block { pos, face }) = s.crosshair {
            record.set("crosshair", pos.arr());
            record.set("normal", face);
        }
        self.pool.clear();
        if let Act::Scoop(q, false) = act {
            if q == r.p(2, 0, 0) {
                self.pool.push(q);
            }
            for x in 0..4 {
                for z in 1..=8 {
                    let p = r.p(x, 0, z);
                    if source(w, p, false) {
                        self.pool.push(p);
                    }
                }
            }
            record.set("sourcesBefore", self.pool.len());
        }
        if self.clicks.len() == 3 {
            self.clicks.remove(0);
        }
        self.clicks.push(record);
    }
    fn observe(&mut self, s: &Snapshot, w: &dyn BlockView, confirmed: bool) {
        let Some(record) = self.clicks.last_mut() else {
            return;
        };
        record.set("observedTick", s.tick);
        record.set("confirmed", confirmed);
        record.set("emptyAfter", s.count("bucket"));
        record.set("lavaAfter", s.count("lava_bucket"));
        if !self.pool.is_empty() {
            let mut lost = Json::arr();
            let mut unknown = 0;
            for &p in &self.pool {
                match w.block(p) {
                    None => unknown += 1,
                    Some(b) if !matches!(b.fluid, Fluid::Lava { source: true }) => {
                        lost.push(p.arr())
                    }
                    _ => {}
                }
            }
            record.set("lostSources", lost);
            record.set("unloadedSources", unknown);
        }
    }
}

fn cooled(r: Rim, w: &dyn BlockView) -> bool {
    [(0, 0), (3, 0), (1, 1), (2, 1)]
        .into_iter()
        .all(|(x, z)| obs(w, r.p(x, 0, z)))
}

type Job = (BlockPos, Act);
fn program(r: Rim, material: &'static str) -> Vec<Job> {
    let p = |x, y, z| r.p(x, y, z);
    let edge = |x| p(x, 1, -1);
    let high = p(1, 3, -2);
    let low = p(2, 2, -2);
    let mut v = vec![
        (edge(1), Act::Place(p(1, 0, 0), p(1, -1, 0), material)),
        (edge(2), Act::Place(p(2, 0, 0), p(1, 0, 0), "water_bucket")),
        (edge(1), Act::Remove(p(1, 0, 0))),
        (edge(2), Act::Scoop(p(2, 0, 0), true)),
    ];
    for (stand, x, y, z) in [
        // Set the low rear stop from the same stance before raising
        // the post. The top face stays visible across the open drain.
        (edge(1), 2, 1, 1),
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
    // The source can spread horizontally when it is reticked over its
    // own falling column. Leave exactly one sideways outlet into the other
    // open drain. A removable front guard permits the final pour.
    for x in [2, 0] {
        v.push((edge(x), Act::Place(p(x, 4, 1), p(1, 4, 1), "cobblestone")));
    }
    let corner = p(1, 4, -1);
    let src = p(1, 4, 0);
    v.extend([
        (edge(0), Act::Place(p(0, 4, 0), p(0, 4, 1), "cobblestone")),
        (edge(0), Act::Place(p(0, 4, -1), p(0, 4, 0), "cobblestone")),
        (edge(1), Act::Place(corner, p(0, 4, -1), material)),
        (edge(1), Act::Place(src, p(1, 4, 1), "water_bucket")),
    ]);
    for (side, wx) in [(0, 1), (3, 2)] {
        for y in 1..=3 {
            let cell = p(side, y, 0);
            v.push((
                if y == 3 { low } else { edge(side) },
                Act::Cast(cell, cell.down(), p(wx, y, 0)),
            ));
        }
    }
    // Shut the secondary waterfall at the top. The primary flow down
    // x=1 keeps both drains wet while the last two buckets are collected.
    v.extend([
        (edge(2), Act::Cast(p(2, 4, 0), p(2, 4, 1), src)),
        (edge(1), Act::Cast(p(2, 0, 0), p(2, -1, 0), p(1, 0, 0))),
        (edge(1), Act::Cast(p(1, 0, 0), p(1, -1, 0), p(1, 1, 0))),
        (edge(1), Act::Scoop(src, true)),
        // Keep the player on the raised bank while the final pour runs.
        // Use the left shoulder so the finished right lintel cannot clip
        // an oblique ray aimed through the aperture at the rear beam.
        (low, Act::Remove(corner)),
        (low, Act::Place(corner, p(0, 4, -1), "water_bucket")),
        (low, Act::Cast(src, p(0, 4, 0), corner)),
        (low, Act::Scoop(corner, true)),
    ]);
    v.push((edge(2), Act::Ignite(p(2, 1, 0))));
    v
}

// From the raised step the middle of the header is hidden by the
// temporary front plug. Aim beneath the plug into the bottom of our
// source. As with ordinary scoops the actual view ray must also pass.
fn header_aim(r: Rim, s: &Snapshot, w: &dyn BlockView, src: BlockPos) -> Option<Vec3> {
    if src != r.p(1, 4, 0) || s.feet() != r.p(2, 2, -2) || !source(w, src, true) {
        return None;
    }
    let aim = src.bottom_center().add(Vec3::new(0., 0.045, 0.));
    ray(s, w, src, aim.sub(s.eye()).normalize()).then_some(aim)
}

// Seal the last floor from the same raised step used by the top pour.
// The floor's lower support is occluded here. Its exposed left footing
// offers a side click instead. Both views are checked before walking and
// again from the actual stance, and the standard click checks still run.
fn dry_finish(r: Rim, s: &Snapshot, w: &dyn BlockView) -> Option<Job> {
    let stand = r.p(2, 2, -2);
    let target = r.p(1, 0, 0);
    let support = r.p(0, 0, 0);
    if !obs(w, support)
        || !obs(w, r.p(2, 0, 0))
        || !obs(w, r.p(2, 4, 0))
        || !bank(w, stand.down())
        || !air(w, stand)
        || !air(w, stand.up())
        || s.in_water
        || s.eye_in_water
        || !s.on_ground
    {
        return None;
    }
    let mut preview;
    let at = if s.feet() == stand {
        s
    } else {
        preview = s.clone();
        preview.pos = stand.bottom_center();
        &preview
    };
    header_aim(r, at, w, r.p(1, 4, 0))?;
    let args = xyz(support).with("face", face(support, target)?);
    let (reply, _) = crate::utility::command("world.use_block", &args, at, w)?;
    if reply.get("error").is_some() {
        return None;
    }
    Some((stand, Act::Cast(target, support, target.up())))
}

// A diagonal bucket ray can cross a second source at a cell boundary.
// Capture only still-exposed neighbours within the same usable lake before
// the click. A changed fluid level alone cannot authorize another action.
fn scoop_neighbours(r: Rim, s: &Snapshot, w: &dyn BlockView, q: BlockPos) -> Vec<BlockPos> {
    let mut out = Vec::new();
    for x in 0..4 {
        for z in 1..=8 {
            let p = r.p(x, 0, z);
            if p != q
                && p.dist_sqr(q) <= 2
                && !(z == 1 && (1..=2).contains(&x))
                && Aabb::block(p).distance_sqr(s.eye()) <= 4.5 * 4.5
                && source(w, p, false)
                && air(w, p.up())
            {
                out.push(p);
            }
        }
    }
    out
}
struct Receipt {
    nearby: Vec<BlockPos>,
    act: Act,
    clicked: u64,
    before: u32,
    empty: u32,
}
impl Receipt {
    fn one_adjacent_pickup(&self, w: &dyn BlockView) -> bool {
        let mut changed = 0;
        for &p in &self.nearby {
            let Some(b) = w.block(p) else { return false };
            if b.is_air() || matches!(b.fluid, Fluid::Lava { source: false }) {
                changed += 1;
            } else if !source(w, p, false) {
                return false;
            }
        }
        changed == 1
    }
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
                    && (!source(w, p, water) || !water && self.one_adjacent_pickup(w))
            }
            Act::Ignite(p) => w.block(p).is_some_and(|b| b.id == "nether_portal"),
            Act::Remove(_) => false,
        }
    }
}
pub(super) struct Run {
    trace: Trace,
    plan: Plan,
    jobs: Vec<Job>,
    i: usize,
    started: u64,
    progress: u64,
    receipt: Option<Receipt>,
    water: Option<BlockPos>,
    plug: &'static str,
    owned: Option<BlockPos>,
    cut: Option<u64>,
    opening_return: Option<u64>,
    opening_ready: Option<u64>,
    opening_gap: Option<u64>,
    opening_recut: bool,
    trim_sent: Option<u64>,
    ledge_rejected: bool,
    ledge_requested: bool,
    salvaged: bool,
    drain_cooled: bool,
}
impl Run {
    pub(super) fn report(&self, status: &str) -> Json {
        let complete =
            self.i == self.jobs.len() && matches!(self.jobs.last(), Some((_, Act::Ignite(_))));
        Json::obj()
            .with("status", if complete { "completed" } else { status })
            .with("tick", self.trace.tick)
            .with("stage", self.trace.stage)
            .with("index", self.i)
            .with("salvageRim", self.plan.salvage())
            .with("fanDonors", self.plan.fan_donors)
            .with("salvaged", self.salvaged)
            .with("deepDrain", self.plan.deep_drain)
            .with("drainCooled", self.drain_cooled)
            .with("started", self.started)
            .with("job", self.jobs.get(self.i).map(|(_, act)| act.describe()))
            .with("selected", self.trace.selected.map(Act::describe))
            .with("openingSwings", self.trace.opening_swings)
            .with("openingCutTick", self.trace.opening_cut)
            .with("openingResult", self.trace.opening_result)
            .with("openingResultTick", self.trace.opening_result_tick)
            .with("openingReturnTick", self.opening_return)
            .with("openingReadyTick", self.opening_ready)
            .with("openingGapTick", self.opening_gap)
            .with("openingRecut", self.opening_recut)
            .with("clicks", self.trace.clicks.clone())
    }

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
        let plug = material(s)?;
        if j.s("plug") != Some(plug)
            || j.get("trim") != Some(&plan.trim_json())
            || j.get("base") != Some(&Json::from(r.origin.arr()))
            || j.get("observedAt") != Some(&Json::from(r.p(1, 1, -1).arr()))
        {
            return None;
        }
        Some(Self::from_inspection(s, plan, plug))
    }

    fn from_inspection(s: &Snapshot, plan: Plan, plug: &'static str) -> Self {
        let r = plan.rim;
        Self {
            plan,
            trace: Trace::default(),
            jobs: program(r, plug),
            plug,
            owned: None,
            i: 0,
            started: s.tick,
            progress: s.tick,
            receipt: None,
            water: None,
            cut: None,
            opening_return: None,
            opening_ready: None,
            opening_gap: None,
            opening_recut: false,
            trim_sent: None,
            ledge_rejected: false,
            ledge_requested: false,
            salvaged: false,
            drain_cooled: false,
        }
    }

    // No plug or liquid is authorized while the named working cells
    // are occupied. A missing plant is a receipt only after our own
    // targeted swing. New obstructions never extend the original plan.
    fn prepare_bank(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let &(q, id) = self.plan.trim.first()?;
        let r = self.plan.rim;
        let at = r.p(1, 1, -1);
        let rear = r.p(1, 1, -2);
        self.trace.stage = "trimSafety";
        if !eligible(s) || s.eye_in_water {
            return None;
        }
        if let Some(sent) = self.trim_sent {
            self.trace.stage = "trimReceipt";
            let block = w.block(q)?;
            if let Some(record) = self.trace.clicks.last_mut() {
                record.set("observedTick", s.tick);
                record.set("observedFeet", s.pos.arr());
                record.set("observedEyeHeight", s.eye_height);
                record.set("observedBlock", block.id.as_str());
            }
            let age = s.tick.checked_sub(sent)?;
            if !block.is_air() {
                if age >= 12 {
                    self.trace.stage = "trimTimeout";
                    return None;
                }
                return (plant(w, q) == Some(id)).then(pause);
            }
            // edge.trim sneaks during the swing. Rim::plan uses the live eye
            // height for every prospective bucket ray. At crouching height a
            // second-row ray can hit the nearer source first. Wait for an
            // actual standing snapshot, never manufacture a higher eye.
            if s.sneaking || (s.eye_height > 0. && s.eye_height < 1.5) {
                self.trace.stage = "trimStand";
                return (age < 12).then(pause);
            }
            self.trace.stage = "trimRecheck";
            let checked = r.plan(s, w)?;
            if checked.trim != self.plan.trim[1..] {
                self.trace.stage = "trimChanged";
                return None;
            }
            if let Some(record) = self.trace.clicks.last_mut() {
                record.set("confirmed", true);
            }
            self.plan = checked;
            self.trim_sent = None;
            self.progress = s.tick;
            self.trace.stage = "trimConfirmed";
            return Some(pause());
        }
        self.trace.stage = "trimTarget";
        if plant(w, q) != Some(id) || !bank(w, q.down()) || !r.dry(w, 1, -1) {
            return None;
        }
        // A survey normally ends one block behind the lip. Trim from that
        // dry stance if possible. Fall back to the original stand if the
        // plant shape cannot be picked from here.
        if s.feet() != at
            && !(s.feet() == rear && r.dry(w, 1, -2) && s.tick - self.progress < 24)
        {
            self.trace.stage = "trimApproach";
            return Some(walk(at));
        }
        self.trace.stage = "trimEquip";
        if !held(s, "cobblestone") {
            return Some(ready("cobblestone"));
        }
        self.trace.stage = "trimReach";
        if !crate::interact::reachable(s, q)
            || s.entities.iter().any(|e| {
                e.alive && e.short_kind() != "item" && e.aabb().intersects(&Aabb::block(q))
            })
        {
            return None;
        }
        self.trace.stage = "trimAim";
        if !matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==q) {
            if s.tick - self.progress > 100 {
                return None;
            }
            // Litter can occupy a single rotated quadrant, only one pixel
            // tall. The actual crosshair must still confirm this exact cell.
            let aim = if id == "leaf_litter" {
                let i = s.tick / 2;
                q.bottom_center().add(Vec3::new(
                    if i & 1 == 0 { -0.25 } else { 0.25 },
                    0.03,
                    if i & 2 == 0 { -0.25 } else { 0.25 },
                ))
            } else {
                q.bottom_center().add(Vec3::new(0., 0.35, 0.))
            };
            return Some((
                "player.look".into(),
                Json::obj()
                    .with("x", aim.x)
                    .with("y", aim.y)
                    .with("z", aim.z),
            ));
        }
        self.trace.stage = "trimPreflight";
        if r.plan(s, w)?.trim != self.plan.trim {
            return None;
        }
        self.trace.stage = "trimSwing";
        if self.trace.clicks.len() == 3 {
            self.trace.clicks.remove(0);
        }
        self.trace.clicks.push(
            Json::obj()
                .with("kind", "trim")
                .with("target", q.arr())
                .with("expected", id)
                .with("feet", s.pos.arr())
                .with("eyeHeight", s.eye_height)
                .with("tick", s.tick)
                .with("confirmed", false),
        );
        self.trim_sent = Some(s.tick);
        Some(("edge.trim".into(), xyz(q).with("expected", id)))
    }

    // Local coordinates relative to the chosen rim. A shorter approach can
    // only use the already inspected flat bank on this same side.
    fn bank_xz(&self, q: BlockPos) -> (i32, i32) {
        self.plan.rim.bank_xz(q)
    }

    // The last floor needs two filled buckets before taking the water
    // back. Its next job is water recovery, so the usual consecutive-pour
    // pairing cannot help. A short fan may reach both remaining donors
    // from one bank, even if the original survey assigned one to the other.
    fn final_fan_scoop(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Job> {
        let r = self.plan.rim;
        let filled = s.count("lava_bucket");
        if self.plan.fan_donors == 0 || filled >= 2 || s.count("bucket") < 2 - filled
            || self.water != Some(r.p(1, 4, 0)) || !source(w, r.p(1, 4, 0), true)
        {
            return None;
        }
        let (x, z) = self.bank_xz(s.feet());
        let side = if x < 2 { -1 } else { 4 };
        if !(-1..=2).contains(&z) || z >= 0 && x != side {
            return None;
        }
        // Consider only a connected part of the inspected shore. Never
        // return to an earlier stance after a real off-centre miss.
        let end = self.plan.supply.iter().map(|&(at,_)| self.bank_xz(at))
            .filter(|&(a,_)| a == side).map(|(_,b)| b).max()?.min(2);
        let mut preview = s.clone();
        for row in -1..=end {
            if !r.dry(w, side, row) {
                break;
            }
            if row < z.max(0) {
                continue;
            }
            let at = r.p(side, 1, row);
            // Prefer the measured pick if already aligned. A walk should
            // go to the inspected end, not stop on a ray grazing the rear
            // mould at the preceding cell's mathematical centre.
            if row != end && s.feet() != at {
                continue;
            }
            preview.pos = if s.feet() == at { s.pos } else { at.bottom_center() };
            let mut first = None;
            for &(original, q) in &self.plan.supply {
                let (a, b) = self.bank_xz(original);
                if !source(w, q, false) || !air(w, q.up())
                    || !r.connected(w, a, b)
                    || !can_collect(&preview, w, q)
                {
                    continue;
                }
                if filled == 1 {
                    return Some((at, Act::Scoop(q, false)));
                }
                if let Some(other) = first {
                    if other != q {
                        return Some((at, Act::Scoop(other, false)));
                    }
                } else {
                    first = Some(q);
                }
            }
        }
        None
    }

    fn ledge_window(&self, s: &Snapshot) -> bool {
        let elapsed = s.tick.saturating_sub(self.progress);
        elapsed < 65 || (self.ledge_requested && elapsed < 90
            && s.feet() == self.plan.rim.p(2, 2, -2))
    }

    fn scoop(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Job> {
        let mut best = None;
        let mut score = i64::MAX;
        let mut preview = s.clone();
        let (here_x, here_z) = self.bank_xz(s.feet());
        for &(stand, q) in &self.plan.supply {
            let (x, z) = self.bank_xz(stand);
            if self.plan.fan_donors > 0 && !self.plan.rim.connected(w, x, z) {
                continue;
            }
            if !source(w, q, false)
                || !air(w, q.up())
                || !bank(w, stand.down())
                || !transit(w, stand)
                || !air(w, stand.up())
            {
                continue;
            }
            if can_collect(s, w, q) {
                return Some((s.feet(), Act::Scoop(q, false)));
            }
            // After the first pickup the actual off-centre ray can clip
            // the mould. Try the intervening dry step before walking all
            // the way to the original station. Always advance on this
            // bank: a missed preview cannot send us back to the same cell.
            let skip = if here_z < 0 {
                z.min(2)
            } else if s.count("lava_bucket") == 1
                && s.count("bucket") > 0
                && here_x == x
                && z == here_z + 2
            {
                1
            } else {
                0
            };
            for back in (0..=skip).rev() {
                let at = self.plan.rim.p(x, 1, z - back);
                let cost = at.dist_sqr(s.feet());
                if cost == 0 || cost >= score || !self.plan.rim.dry(w, x, z - back) {
                    continue;
                }
                preview.pos = at.bottom_center();
                if can_collect(&preview, w, q) {
                    best = Some((at, Act::Scoop(q, false)));
                    score = cost;
                    break;
                }
            }
        }
        // Prefer a shared station for an upcoming pair of pours. Going
        // one step farther on the outbound walk can remove a second walk
        // and settle between scoops. Never change the source, switch banks
        // or alter the upper pillar and water recovery schedules.
        if here_z < 0
            && s.count("lava_bucket") == 0
            && s.count("bucket") >= 2
            && let Some((at, Act::Scoop(first, false))) = best
            && let Some((_, Act::Cast(q, _, _))) = self.jobs.get(self.i)
            && ![self.plan.rim.p(0, 3, 0), self.plan.rim.p(3, 3, 0)].contains(q)
            && matches!(self.jobs.get(self.i + 1), Some((_, Act::Cast(..))))
        {
            let (x, z) = self.bank_xz(at);
            let next = self.plan.rim.p(x, 1, z + 1);
            let paired = |s: &Snapshot| {
                self.plan
                    .supply
                    .iter()
                    .filter(|(stand, other)| {
                        *other != first
                            && self.bank_xz(*stand).0 == x
                            && stand.dist_sqr(s.feet()) <= 4
                    })
                    .take(6)
                    .any(|&(stand, other)| {
                        bank(w, stand.down())
                            && transit(w, stand)
                            && air(w, stand.up())
                            && source(w, other, false)
                            && air(w, other.up())
                            && can_collect(s, w, other)
                    })
            };
            preview.pos = at.bottom_center();
            if z >= 0
                && z < self.bank_xz(first).1
                && self.plan.rim.dry(w, x, z + 1)
                && !paired(&preview)
            {
                preview.pos = next.bottom_center();
                if can_collect(&preview, w, first) && paired(&preview) {
                    return Some((next, Act::Scoop(first, false)));
                }
            }
        }
        best
    }

    // Horizon 7ec3f5b level/fluids.rs: neighborChanged queues lava
    // after 30 Overworld ticks. Opening the plug just before that update
    // lets lava beat the five-tick water flow and form cobble. Keep the
    // plug until the queued update has passed. Never infer cooling by age.
    fn settle_opening(&mut self, tick: u64) {
        self.opening_ready = Some(tick.saturating_add(31));
    }

    fn cut_material(&self) -> &'static str {
        if self.i == 2 && self.opening_recut { "cobblestone" } else { self.plug }
    }

    // Only the exact dirt plug can be repaired. The first swing must
    // have exposed an actual gap before a new server-reported cobble
    // appears next to our water and the still-live left lava sources.
    fn refill_intact(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        let r = self.plan.rim;
        let src = r.p(2, 0, 0);
        let q = r.p(1, 0, 0);
        self.plug == "dirt" && self.water == Some(src) && source(w, src, true)
            && s.count("bucket") > 0 && pick(s, 1).is_some()
            && bank(w, q.down()) && air(w, q.up()) && !occupied(s, q)
            && w.block(q).is_some_and(|b| b.id == "cobblestone")
            && [(0,0),(1,1)].into_iter().all(|(x,z)| source(w, r.p(x,0,z), false))
            && [(3,0),(2,1)].into_iter().all(|(x,z)| obs(w, r.p(x,0,z)))
            && [1,2].into_iter().all(|x| r.dry(w, x, -1))
            && self.plan.donors_intact(w)
    }

    // Stay on the dry opening-water stance for the cut, the pickup
    // and the low mould. Reprove each ray at the observed offset. If
    // it clips the growing mould, the normal first-column route resumes.
    fn opening_stance(&self, s: &Snapshot, w: &dyn BlockView, act: Act) -> bool {
        let r = self.plan.rim;
        if s.feet() != r.p(2, 1, -1)
            || !s.on_ground || s.in_water || s.eye_in_water
            || !r.dry(w, 2, -1) || !air(w, s.feet())
            || matches!(s.crosshair, Some(Crosshair::Entity { .. }))
        {
            return false;
        }
        match act {
            Act::Remove(q) if q == r.p(1, 0, 0) => {
                let src = r.p(2, 0, 0);
                if self.water != Some(src) || !source(w, src, true) {
                    return false;
                }
                if !w.block(q).is_some_and(|b| b.id == self.cut_material()) {
                    // The cut succeeded. Observe cooling here, even if
                    // fluid propagation takes longer than a shovel swing.
                    return self.cut.is_some();
                }
                // A hand cut can take fifteen uninterrupted swings. Use
                // the existing lava-settling interval to get into the direct
                // stance instead of restarting that cut after a side miss.
                if self.cut.is_none() && self.cut_material() == "dirt"
                    && !plug_hand(s).is_some_and(|id| id.ends_with("_shovel"))
                {
                    return false;
                }
                // A visible side ray can leave the plug intact. Return
                // to the prescribed dry cell before the 40-tick deadline,
                // keeping the original cut timer and ownership checks.
                let limit = if s.held().is_some_and(|i| i.short().ends_with("_shovel")) {
                    6
                } else {
                    18
                };
                self.owned == Some(q)
                    && self.opening_return.is_none()
                    && self.cut.map_or_else(|| s.tick.saturating_sub(self.opening_ready.unwrap_or(self.progress).max(self.progress)) < 12,
                        |t| s.tick.saturating_sub(t) < limit)
                    && crate::interact::exposed_hit(w, s.eye(), q).is_some()
            }
            Act::Place(q, support, "cobblestone") if self.water.is_none()
                && support == q.down() && s.tick.saturating_sub(self.progress) < 12
                && [r.p(2,1,1), r.p(1,1,1), r.p(1,2,1), r.p(1,1,-2), r.p(1,2,-2)].contains(&q)
                && air(w, q) && bank(w, support) && !occupied(s, q) =>
            {
                let args = xyz(support).with("face", "up");
                crate::utility::command("world.use_block", &args, s, w)
                    .is_some_and(|(reply, _)| reply.get("error").is_none())
            }
            _ => false,
        }
    }

    // After a scoop, the low pillars can often be poured directly from the
    // lateral bank. The first drain may also be visible from the lintel
    // stance. Never move to a new shortcut or change the prescribed face.
    // A preview skips only the walk. The actual pick, coolant, containment,
    // inventory and receipt checks still run, including after every swap.
    fn bank_cast(&self, s: &Snapshot, w: &dyn BlockView, act: Act) -> bool {
        let Act::Cast(q, support, coolant) = act else {
            return false;
        };
        let rim = self.plan.rim;
        let (x, z) = self.bank_xz(s.feet());
        let (side, depth) = self.bank_xz(q);
        let low_pillar = matches!(side, 0 | 3)
            && (1..=2).contains(&(q.y - rim.origin.y))
            && ((z == -1 && (0..=3).contains(&x))
                || ((x, side) == (-1, 0) || (x, side) == (4, 3)) && (0..=2).contains(&z));
        let first_drain = q == rim.p(2, 0, 0) && (1..=2).contains(&x) && z == -1;
        if depth != 0
            || !(low_pillar || first_drain)
            || !w.block(q).is_some_and(|b| {
                b.is_air() || matches!(b.fluid, Fluid::Water { source: false, .. })
            })
            || s.tick.saturating_sub(self.progress) >= 12
            || s.feet() != rim.p(x, 1, z)
            || !s.on_ground
            || s.in_water
            || s.eye_in_water
            || !rim.dry(w, x, z)
            || !air(w, s.feet())
            || matches!(s.crosshair, Some(Crosshair::Entity { .. }))
            || occupied(s, q)
            || support != q.down()
            || !bank(w, support)
            || !w.block(coolant).is_some_and(|b| b.is_water())
        {
            return false;
        }
        let args = xyz(support).with("face", "up");
        crate::utility::command("world.use_block", &args, s, w)
            .is_some_and(|(reply, _)| reply.get("error").is_none())
    }

    fn pair(&self, s: &Snapshot, w: &dyn BlockView, act: Act) -> Option<Job> {
        if s.count("lava_bucket") != 1
            || s.count("bucket") == 0
            || !matches!(act, Act::Cast(q,_,_) if q.y>self.plan.rim.origin.y)
            || !matches!(self.jobs.get(self.i + 1), Some((_, Act::Cast(..))))
        {
            return None;
        }
        // A second-tier pour can leave us at the scoop site with one
        // bucket already filled for the upper pillar. Spend it from the
        // raised step before choosing another source. Topping up here
        // splits the lintel / first drain pair and strands a single pour
        // behind another trip across the rim.
        let r = self.plan.rim;
        if matches!(act, Act::Cast(q, _, _) if q == r.p(0, 3, 0) || q == r.p(3, 3, 0)) {
            return None;
        }
        let (x, z) = self.bank_xz(s.feet());
        if !matches!(x, -3..=-1 | 4..=6) || z < 0 {
            return None;
        }
        let (stand, extra) = self.scoop(s, w)?;
        // Prefer one trip for the lintel and first drain too. Never send
        // the second bucket around the pool, or delay the last water pickup.
        (stand.dist_sqr(s.feet()) <= 4).then_some((stand, extra))
    }

    fn advance(&mut self, s: &Snapshot) {
        self.i += 1;
        self.cut = None;
        self.progress = s.tick;
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.trace.tick = s.tick;
        self.trace.selected = None;
        self.trace.stage = "safetyOrDeadline";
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
        self.trace.stage = "settling";
        let source_in_reach = self.water.is_some_and(|src| {
            can_collect(s, w, src) || header_aim(self.plan.rim, s, w, src).is_some()
        });
        let reclaim = source_in_reach && matches!(self.jobs.get(self.i), Some((_, Act::Scoop(_, true))));
        if s.screen_open
            || s.menu.is_some()
            || !reclaim && (!s.on_ground || s.vel.horizontal_length() > 0.08)
        {
            return Some(pause());
        }
        if self.i == 0 && !self.plan.trim.is_empty() {
            self.trace.stage = "trim";
            return self.prepare_bank(s, w);
        }
        if let Some(receipt) = &self.receipt {
            let age = s.tick.checked_sub(receipt.clicked)?;
            self.trace.stage = "receipt";
            self.trace.selected = Some(receipt.act);
            let confirmed = receipt.done(s, w);
            self.trace.observe(s, w, confirmed);
            if !confirmed {
                if age >= 26 {
                    self.trace.stage = "receiptTimeout";
                }
                return (age < 26).then(pause);
            }
            if age < 4 {
                return Some(pause());
            }
            let action = receipt.act;
            match action {
                Act::Place(p, _, "water_bucket") => self.water = Some(p),
                Act::Place(p, _, id)
                    if id == self.plug
                        && (p == self.plan.rim.p(1, 0, 0) || p == self.plan.rim.p(1, 4, -1)) =>
                {
                    self.owned = Some(p);
                    if self.i == 0 {
                        self.settle_opening(s.tick);
                    }
                }
                Act::Scoop(_, true) => self.water = None,
                Act::Scoop(q, false) if q == self.plan.rim.p(2, 0, 0) => {
                    self.salvaged = true;
                }
                _ => {}
            }
            if !matches!(action, Act::Scoop(_, false)) {
                self.advance(s);
            } else {
                self.progress = s.tick;
            }
            self.receipt = None;
        }
        self.trace.stage = "waterSource";
        if self.water.is_some_and(|q| !source(w, q, true)) {
            return None;
        }
        let r = self.plan.rim;
        let p = |x, y, z| r.p(x, y, z);
        let floor = p(2, -1, 0);
        if self.i == 1 {
            let intact = if self.plan.deep_drain {
                source(w, floor, false)
            } else {
                bank(w, floor)
            };
            if !intact {
                self.trace.stage = "drainChanged";
                return None;
            }
        }
        // Confirm the solid floor while the plug still contains the water.
        // Missing cooling or lost donors must lead to water recovery, never
        // a blind cut, and never a second attempt at the same pickup.
        if self.i == 2 && matches!(self.jobs.get(2), Some((_, Act::Remove(_)))) {
            let mut supported = bank(w, floor);
            if self.plan.deep_drain {
                self.drain_cooled = obs(w, floor);
                supported = self.drain_cooled;
                if !supported && source(w, floor, false)
                    && s.tick.saturating_sub(self.progress) < 24
                {
                    self.trace.stage = "coolDrain";
                    return Some(pause());
                }
            }
            if !supported || (self.salvaged || self.plan.fan_donors > 0) && !self.plan.donors_intact(w) {
                let src = p(2, 0, 0);
                if self.water != Some(src) {
                    return None;
                }
                self.trace.opening_result(s.tick, if supported { "donorsChanged" } else { "drainChanged" });
                self.jobs.truncate(3);
                self.jobs[2] = (p(2, 1, -1), Act::Scoop(src, true));
            }
        }
        if self.i == 2 && matches!(self.jobs.get(2), Some((_, Act::Remove(_)))) {
            let q = p(1,0,0);
            if self.opening_recut {
                // A second gap is success pending the four cooling receipts.
                // Any other change before the swing cancels the repair.
                if self.owned == Some(q)
                    && !(self.cut.is_some() && w.block(q).is_some_and(|b| b.is_air() || b.is_water()))
                    && !self.refill_intact(s, w)
                {
                    self.trace.opening_result(s.tick, "refillChanged");
                    self.jobs.truncate(3);
                    self.jobs[2] = (p(2,1,-1), Act::Scoop(p(2,0,0), true));
                }
            } else if self.cut.is_some_and(|start| s.tick.saturating_sub(start) < 40)
                && self.opening_ready.is_some() && self.plug == "dirt" {
                if air(w, q) && self.owned == Some(q) {
                    self.opening_gap = Some(s.tick);
                } else if self.opening_gap.is_some_and(|tick| (1..=8).contains(&s.tick.saturating_sub(tick)))
                    && s.block_updates.iter().any(|(pos,id)| *pos == q
                        && matches!(id.as_str(), "minecraft:cobblestone" | "cobblestone"))
                    && self.refill_intact(s,w)
                {
                    self.opening_recut = true;
                    self.owned = Some(q);
                    self.cut = None;
                    self.settle_opening(s.tick);
                }
            }
        }
        // Stop all attacks at forty ticks. A late break can still be
        // followed by a block update and a five-tick water spread. Give
        // that opening a short observation window, never another swing.
        // Test actual wet footings before truncating the mould programme.
        if self.i == 2 && matches!(self.jobs.get(2), Some((_, Act::Remove(_))))
            && let Some(start) = self.cut
            && s.tick.saturating_sub(start) >= 40
            && self.water == Some(p(2, 0, 0))
        {
            let elapsed = s.tick.saturating_sub(start);
            let plug = p(1,0,0);
            let live = w.block(plug);
            let wet = live.as_ref().is_some_and(|b| b.is_water());
            let cleared = wet || live.as_ref().is_some_and(|b| b.is_air());
            let pending = elapsed < 43 && self.owned == Some(plug)
                && self.opening_ready.is_some()
                && live.as_ref().is_some_and(|b| b.id == self.cut_material());
            if elapsed <= 52 && wet && cooled(r,w) {
                self.trace.opening_result(s.tick, "cooled");
                self.owned = None;
                self.advance(s);
            } else if elapsed < 52 && (cleared || pending) {
                self.trace.stage = "awaitOpeningUpdate";
                return Some(pause());
            } else {
                self.trace.opening_result(s.tick, if cleared { "coolingTimeout" } else { "cutTimeout" });
                self.jobs.truncate(3);
                self.jobs[2] = (p(2, 1, -1), Act::Scoop(p(2, 0, 0), true));
            }
        }
        self.trace.stage = "programEnd";
        let (mut stand, mut act) = *self.jobs.get(self.i)?;
        self.trace.selected = Some(act);
        self.trace.stage = "drain";
        // A source pickup does not immediately clear falling columns.
        // Wait through the actual runoff before requesting a dry route,
        // starting an overhead cut, or walking down to light the frame.
        if (matches!(act,Act::Remove(q) if q==p(1,4,-1)) || matches!(act, Act::Ignite(_)))
            && (s.in_water
                || s.eye_in_water
                || !(1..=2).all(|x| (1..=3).all(|y| air(w, p(x, y, 0)) && air(w, p(x, y, -1)))))
        {
            return (s.tick - self.progress < 180).then(pause);
        }
        // A changed guard or unexpected lateral flow invalidates the lake
        // route. Keep only retrieval of this run's observed source.
        self.trace.stage = "containment";
        if let Some(src) = self.water
            && src.y == r.origin.y + 4
            && !matches!(act, Act::Scoop(_, true))
            && (!r.collar(w, src, self.plug)
                || (src == p(1, 4, 0) && r.leak(w))
                || s.tick - self.progress > 150)
        {
            if s.count("bucket") == 0 {
                return None;
            }
            act = Act::Scoop(src, true);
            stand = if src == p(1, 4, 0) {
                p(1, 1, -1)
            } else {
                p(0, 1, -1)
            };
            self.jobs.truncate(self.i);
            self.jobs.push((stand, act));
            self.progress = s.tick;
        }
        // Confirming a cast can advance to a pickup in this very tick.
        // Reuse the verified source ray, not the previous job's kind, or
        // we step down into the runoff before trying the raised pickup.
        if source_in_reach && matches!(act, Act::Scoop(src, true) if self.water == Some(src)) {
            stand = s.feet();
        }
        self.trace.stage = "footings";
        if self.i >= 4
            && !matches!(act, Act::Scoop(_, true))
            && (self.plan.deep_drain && !obs(w, floor) || !cooled(r,w))
        {
            return None;
        }
        // Keep an empty bucket available for the source after each batch.
        // Reserve two casts for the drain pair and the last full bucket for
        // the corner, which cannot be left running while walking to the bank.
        let want = match act {
            Act::Cast(q, _, _) if q == p(1, 0, 0) => 2,
            Act::Cast(_, _, _) => 1,
            Act::Place(q, _, "water_bucket") if q == p(1, 4, -1) => 1,
            _ => 0,
        };
        // Keep the normal schedule on larger lakes. Salvage has its own
        // exact receipt; a neighbouring loss can never fund a tenth cast.
        if self.i == 1 && self.plan.salvage() {
            self.trace.stage = "salvageRim";
            let plug = p(1, 0, 0);
            let donor = p(2, 0, 0);
            if self.owned != Some(plug)
                || !w.block(plug).is_some_and(|b| b.id == self.plug)
                || !self.plan.donors_intact(w)
                || ![p(0, 0, 0), p(3, 0, 0), p(1, 0, 1), p(2, 0, 1)]
                    .into_iter().all(|q| source(w, q, false))
            {
                return None;
            }
            if !self.salvaged {
                if s.count("lava_bucket") != 0 {
                    return None;
                }
                act = Act::Scoop(donor, false);
            } else if s.count("lava_bucket") != 1
                || !w.block(donor).is_some_and(|b| {
                    b.is_air() || matches!(b.fluid, Fluid::Lava { source: false })
                })
            {
                return None;
            }
        }
        self.trace.stage = "supply";
        if s.count("lava_bucket") < want {
            if s.count("bucket") == 0 {
                return None;
            }
            (stand, act) = (want == 2).then(|| self.final_fan_scoop(s, w)).flatten()
                .or_else(|| self.scoop(s, w))?;
        } else if let Some(extra) = self.pair(s, w, act) {
            (stand, act) = extra;
        } else if matches!(act,Act::Cast(q,_,_) if q==p(1,0,0))
            && self.water == Some(p(1, 4, 0))
            && self.ledge_window(s)
            && !self.ledge_rejected
        {
            if let Some(raised) = dry_finish(r, s, w) {
                // A long return from the opposite bank can consume the
                // aim window. Allow settling and one live face check only
                // at the requested ledge, never a late second departure.
                self.ledge_requested |= s.feet() != raised.0;
                (stand, act) = raised;
            } else {
                // A centering preview must not start another round trip
                // after the real view at the step failed.
                self.ledge_rejected = true;
            }
        }
        self.trace.selected = Some(act);
        self.trace.stage = "approach";
        if s.feet() != stand {
            if !solid(w, stand.down()) || !transit(w, stand) || !air(w, stand.up()) {
                return Some(pause());
            }
            if !self.bank_cast(s, w, act) && !self.opening_stance(s, w, act) {
                if self.i == 2 && self.cut.is_some() && matches!(act, Act::Remove(_)) {
                    self.opening_return.get_or_insert(s.tick);
                }
                return Some(walk(stand));
            }
        }
        // A descent from the ledge may leave the player's collision box
        // over one sill. Both cells light the same checked aperture. Choose
        // the free one before calculating the face, aim and click receipt.
        if let Act::Ignite(q) = act {
            if Aabb::block(q).intersects(&Aabb::entity(s.pos, 0.6, 1.8)) {
                act = Act::Ignite(p(1, 1, 0));
                self.trace.selected = Some(act);
            }
        }
        self.trace.stage = "validateAction";
        let (id, step) = match act {
            Act::Remove(q) => {
                self.trace.stage = "removePlug";
                if !w.block(q).is_some_and(|b| b.id == self.cut_material()) {
                    self.owned = None;
                    if self.cut.is_none() {
                        return None;
                    }
                    if q == p(1, 4, -1) {
                        if !air(w, q) {
                            return None;
                        }
                        self.advance(s);
                        return Some(pause());
                    }
                    if w.block(q).is_some_and(|b| b.is_water()) && cooled(r,w) {
                        self.trace.opening_result(s.tick, "cooled");
                        self.advance(s);
                    }
                    return Some(pause());
                }
                if self
                    .cut
                    .is_some_and(|tick| s.tick.saturating_sub(tick) >= 40)
                {
                    return None;
                }
                if self.owned != Some(q) {
                    return None;
                }
                let material = self.cut_material();
                let tool = if material == "cobblestone" {
                    pick(s, if q.y == r.origin.y && !self.opening_recut { 2 } else { 1 })?
                } else {
                    plug_hand(s)?
                };
                if !held(s, tool) {
                    return Some(ready(tool));
                }
                // The opening bucket was poured against the plug's
                // side. Do not reuse that grazing pick through water when
                // sneak lowers the eye. Aim inside the top face instead.
                let oblique = self.i == 2 && s.feet() != stand;
                if !matches!(s.crosshair, Some(Crosshair::Block{pos, face})
                    if pos == q && (!oblique || face == [0,1,0]))
                {
                    let at = if oblique {
                        q.bottom_center().add(Vec3::new(0., 0.9, 0.))
                    } else {
                        q.center()
                    };
                    return Some((
                        "player.look".into(),
                        Json::obj().with("x", at.x).with("y", at.y).with("z", at.z),
                    ));
                }
                if self.i == 2 {
                    if self.opening_ready.is_some_and(|tick| s.tick < tick) {
                        self.trace.stage = "settleOpening";
                        return Some(pause());
                    }
                    self.trace.opening_cut.get_or_insert(s.tick);
                    self.trace.opening_swings += 1;
                }
                self.cut.get_or_insert(s.tick);
                return Some(("edge.break".into(), xyz(q).with("expected", material)));
            }
            Act::Scoop(q, water) => {
                self.trace.stage = "scoopRay";
                if s.count("bucket") == 0 || !source(w, q, water) || water && self.water != Some(q)
                {
                    return None;
                }
                if matches!(s.crosshair, Some(Crosshair::Entity { .. })) {
                    return None;
                }
                let low = water.then(|| header_aim(r, s, w, q)).flatten();
                if low.is_none() && !can_collect(s, w, q) {
                    return None;
                }
                if let Some(step) = prepare_collection(s, w, q) {
                    if let Some(aim) = low
                        && step.0 == "player.look"
                    {
                        return Some((
                            step.0,
                            Json::obj()
                                .with("x", aim.x)
                                .with("y", aim.y)
                                .with("z", aim.z),
                        ));
                    }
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
                        self.trace.stage = "placeTarget";
                        if id == "water_bucket"
                            && q.y == r.origin.y + 4
                            && !r.collar(w, q, self.plug)
                        {
                            return None;
                        }
                        if q == p(1, 0, 0) || q == p(2, 0, 0) {
                            if !(self.salvaged && q == p(2, 0, 0)) && !source(w, q, false) {
                                return None;
                            }
                        } else if !air(w, q) {
                            return (s.tick - self.progress < 70).then(pause);
                        }
                        (q, support, id)
                    }
                    Act::Cast(q, support, coolant) => {
                        // The primary chute continuously replenishes the
                        // second from the side, even after its cap sets.
                        // A flowing chute is safe above a supported pour,
                        // provided the low backstop still protects the pool.
                        self.trace.stage = "castTarget";
                        if q == p(2, 0, 0)
                            && (!obs(w, p(2, 4, 0))
                                || !(1..=2).all(|x| {
                                    w.block(p(x, 1, 1)).is_some_and(|b| b.id == "cobblestone")
                                })
                                || !(1..=3).all(|y| {
                                    w.block(p(2, y, 0)).is_some_and(|b| {
                                        b.is_air()
                                            || matches!(b.fluid, Fluid::Water { source: false, .. })
                                    })
                                }))
                        {
                            return None;
                        }
                        if self.water.is_none()
                            || !w.block(q).is_some_and(|b| {
                                b.is_air() || matches!(b.fluid, Fluid::Water { source: false, .. })
                            })
                        {
                            return None;
                        }
                        self.trace.stage = "coolant";
                        if !w.block(coolant).is_some_and(|b| b.id == "water") {
                            return (s.tick - self.progress < 90).then(pause);
                        }
                        (q, support, "lava_bucket")
                    }
                    Act::Ignite(q) => {
                        self.trace.stage = "ignite";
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
                self.trace.stage = "occupied";
                if occupied(s, q) {
                    return None;
                }
                self.trace.stage = "supportOrStock";
                if !bank(w, support) || s.count(id) == 0 {
                    return None;
                }
                if !held(s, id) {
                    return Some(ready(id));
                }
                self.trace.stage = "supportRay";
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
        if self.i == 0 {
            // Recheck after movement, inventory swaps and vegetation
            // removal. Never use an air projection for the real plug.
            kit(s, false)?;
            let actual = r.plan(s, w)?;
            if !actual.trim.is_empty() || material(s) != Some(self.plug) {
                return None;
            }
            self.plan = actual;
        }
        self.trace.stage = "click";
        self.trace.click(s, w, r, act);
        self.receipt = Some(Receipt {
            nearby: match act {
                Act::Scoop(q, false) if q != r.p(2, 0, 0) => scoop_neighbours(r, s, w, q),
                _ => Vec::new(),
            },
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
            sim.give(
                slot,
                id,
                match slot {
                    0 => 2,
                    1 => 12,
                    _ => 1,
                },
            );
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
    fn narrow(inward: (i32, i32)) -> (Rim, Sim) {
        let (r, mut sim) = fixture(inward);
        for x in 0..4 {
            for z in 4..6 {
                sim.world.set(r.p(x, 0, z), "stone");
            }
        }
        sim.world.set(r.p(3, 0, 3), "stone");
        (r, sim)
    }

    #[test]
    fn raised_fill_step_reaches_a_widening_lake_on_rotated_dry_banks() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            // One step above a wooded shore. Both usual banks become
            // sources at row one and widen again at different depths.
            sim.world.set(r.p(6, 1, -3), "grass_block");
            sim.pos = r.p(6, 2, -3).bottom_center();
            for (z, lo, hi) in [(1, -1, 4), (2, -1, 5), (3, -2, 7), (4, -2, 8)] {
                for x in lo..=hi {
                    sim.world.set(r.p(x, 0, z), "lava");
                }
            }
            for (x, z) in [(-1, -1), (-2, -1), (-2, 1)] {
                sim.world.set(r.p(x, 1, z), "leaf_litter");
            }
            sim.world.set(r.p(-3, 1, 2), "short_grass");
            let mut run = launch(&sim);
            assert_eq!(run.plan.rim.origin, r.origin);
            assert!(run.plan.supply.len() >= 9);
            assert!(run.plan.trim.is_empty());
            let mut seen = std::collections::HashSet::new();
            for &(stand, q) in &run.plan.supply {
                let (x, z) = run.bank_xz(stand);
                assert!(matches!(x, -3..=-2 | 5..=6) && r.connected(&sim.world, x, z));
                assert!(seen.insert(q));
                assert!(![r.p(1, 0, 1), r.p(2, 0, 1)].contains(&q));
                sim.pos = stand.bottom_center();
                assert!(can_collect(&snapshot(&sim), &sim.world, q));
            }
            // Lava has consumed the outside turn. A distant dry
            // destination and a currently valid ray no longer suffice.
            let (stand, q) = run.plan.supply[0];
            sim.pos = stand.bottom_center();
            run.plan.supply = vec![(stand, q)];
            let edge = if run.bank_xz(stand).0 < 0 { -1 } else { 4 };
            sim.world.set(r.p(edge, 0, -1), "lava");
            assert!(!run.plan.donors_intact(&sim.world));
            assert!(run.scoop(&snapshot(&sim), &sim.world).is_none());
        }
    }

    #[test]
    fn wooded_lake_after_bucket_fill_selects_a_compact_walk_before_any_pour() {
        // Relative crop of a partially tapped lake. Columns start at x=-3,
        // rows at z=-4. Keep the raised fill platform, tree, litter and
        // flowing cells. The two stem supports beneath the rim are stone.
        let r = Rim { origin: BlockPos::new(0, 63, 0), inward: (0, 1) };
        let mut sim = Sim::new(GridWorld::flat(), r.p(6, 2, -3).bottom_center());
        let rows = [
            ("ggggggggdgdgggg", ".l.....cccc...."),
            ("ggggggggggggggg", "..l.....cc....."),
            ("dgggggggggggggd", "tll.......ll..t"),
            ("gggssssgggggggg", "ill.........l.."),
            ("ggsLLLLsggggggg", "............l.."),
            ("gsLLLLLLssggggg", ".l.........l..."),
            ("gsLLLLLL~ssgggg", "l.............."),
            ("sLLLLLLLL~~ssgg", "..............."),
            ("sLLLLLLLL~~Lsgg", "..............."),
            ("gsLLLLLLLL~Lsgg", "..............."),
        ];
        for (row, (floor, cover)) in rows.into_iter().enumerate() {
            for (y, cells) in [(0, floor), (1, cover)] {
                assert_eq!(cells.len(), 15);
                for (col, cell) in cells.bytes().enumerate() {
                    let id = match cell {
                        b'g' => "grass_block",
                        b'd' => "dirt",
                        b's' => "stone",
                        b'L' => "lava",
                        b'~' => "lava[level=2]",
                        b'c' => "cobblestone",
                        b'l' => "leaf_litter",
                        b'i' => "short_grass",
                        b't' => "oak_log",
                        b'.' => continue,
                        _ => unreachable!(),
                    };
                    sim.world.set(r.p(col as i32 - 3, y, row as i32 - 4), id);
                }
            }
        }
        for x in 4..=7 {
            sim.world.set(r.p(x, 2, -4), "cobblestone");
        }
        for y in 2..=5 {
            sim.world.set(r.p(-3, y, -2), "oak_log");
        }
        for (slot, (item, n)) in [
            ("stone_axe", 1), ("stone_pickaxe", 1), ("water_bucket", 1),
            ("bucket", 1), ("flint_and_steel", 1), ("dirt", 40),
            ("cobblestone", 64), ("cobblestone", 22),
        ].into_iter().enumerate() {
            sim.give(slot, item, n);
        }
        let s = snapshot(&sim);
        let mut level = vec![];
        collect_rims(&sim.world, s.feet(), -1, &mut level);
        assert!(level.is_empty());
        let plan = hint_with_break(&s, &sim.world, true).unwrap()
            .with("allowBreak", true).with("allowPlace", true);
        assert_eq!(plan.b("compactEdge"), Some(true), "{plan}");
        assert_eq!(plan.i("blocksNeeded"), Some(14));
        assert!(plan.i("sources").unwrap() >= 10);
        let mut controller = Speedcast::default();
        assert_eq!(controller.start(&s, &sim.world, &plan), Some(walk(r.p(1, 1, -1))));
        assert!(controller.compact_active());
        // A captured plan is never permission to use a changed bank.
        sim.world.set(r.p(1, -1, 0), "lava");
        assert!(Run::start(&s, &sim.world, &plan).is_none());
    }

    #[test]
    fn low_litter_needs_an_exact_pick_and_a_receipt_before_casting() {
        let (r, mut sim) = fixture((0, 1));
        let q = r.p(1, 1, -1);
        sim.world.set(q, "leaf_litter");
        let mut run = launch(&sim);
        assert_eq!(run.plan.trim, [(q, "leaf_litter")]);
        let mut s = snapshot(&sim);
        s.selected = 1;
        s.crosshair = Some(Crosshair::Block { pos: q.down(), face: [0, 1, 0] });
        let (cmd, aim) = run.next(&s, &sim.world).unwrap();
        assert_eq!(cmd, "player.look");
        assert!(aim.f("y").unwrap() < q.y as f64 + 0.0625);
        s.crosshair = Some(Crosshair::Block { pos: q, face: [0, 1, 0] });
        assert_eq!(run.next(&s, &sim.world), Some(("edge.trim".into(), xyz(q).with("expected", "leaf_litter"))));
        s.tick += 1;
        assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
        sim.world.set(q, "sweet_berry_bush");
        assert!(run.next(&s, &sim.world).is_none());
    }

    #[test]
    fn oblique_donors_on_short_shores_stay_visible_after_building_the_mould() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            assert_eq!(launch(&sim).plan.fan_donors, 0);
            for x in [-1, 4] {
                sim.world.set(r.p(x, 1, 3), "stone");
            }
            let run = launch(&sim);
            let plan = &run.plan;
            assert_eq!(plan.rim.origin, r.origin);
            assert!(plan.fan_donors >= 4 && !plan.salvage());
            assert_eq!(plan.supply.len() - plan.fan_donors, 6);
            assert_eq!(hint(&snapshot(&sim), &sim.world).unwrap().i("fanDonors"),
                Some(plan.fan_donors as i64));
            // Include the filled frame and both water stops. No supply ray
            // may rely on a corner of the not-yet-built mould staying open.
            for x in 0..4 {
                for y in 0..=4 {
                    sim.world.set(r.p(x, y, 0), "obsidian");
                }
            }
            for x in 1..=2 {
                for y in 0..=4 {
                    sim.world.set(r.p(x, y, 1), "cobblestone");
                }
            }
            let mut distinct = std::collections::HashSet::new();
            for &(stand, q) in &plan.supply {
                let (x, z) = run.bank_xz(stand);
                assert!(matches!(x, -1 | 4) && (1..=2).contains(&z));
                assert!(distinct.insert(q) && source(&sim.world, q, false));
                sim.pos = stand.bottom_center();
                assert!(can_collect(&snapshot(&sim), &sim.world, q), "{dir:?} {stand:?} {q:?}");
            }
            assert!(distinct.iter().filter(|&&p| run.bank_xz(p).1 >= 3).count() >= 4);
        }
    }

    #[test]
    fn oblique_donors_require_intact_shores_sources_and_live_rays() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            for x in [-1, 4] {
                sim.world.set(r.p(x, 1, 3), "stone");
            }
            let mut run = launch(&sim);
            let stand = r.p(4, 1, 2);
            let q = r.p(2, 0, 3);
            assert!(run.plan.supply.contains(&(stand, q)));
            run.plan.supply = vec![(stand, q)];
            run.plan.fan_donors = 1;
            sim.pos = stand.bottom_center();
            assert!(matches!(run.scoop(&snapshot(&sim), &sim.world),
                Some((p, Act::Scoop(t, false))) if p == stand && t == q));
            for (p, id) in [(r.p(4, 0, 1), "lava"), (q, "lava[level=3]"), (q.up(), "stone")] {
                let mut changed = sim.world.clone();
                changed.set(p, id);
                assert!(run.scoop(&snapshot(&sim), &changed).is_none());
            }
            // A solid second obstruction on each side removes the z=2
            // stances. Never extrapolate the coast past either obstacle.
            for x in [-1, 4] {
                sim.world.set(r.p(x, 1, 2), "stone");
            }
            sim.pos = r.p(1, 1, -2).bottom_center();
            assert!(matches!(r.inspect(&snapshot(&sim), &sim.world), Err("supplyRays")));
        }
    }

    #[test]
    fn nine_external_donors_need_an_exact_center_pickup_in_each_rotation() {
        for d in DIR {
            let (r, mut sim) = narrow(d);
            let mut run = launch(&sim);
            assert_eq!(run.plan.supply.len(), 9);
            assert_eq!(run.plan.fan_donors, 0);
            let plug = r.p(1, 0, 0);
            let donor = r.p(2, 0, 0);
            run.i = 1;
            run.owned = Some(plug);
            sim.world.set(plug, "dirt");
            sim.pos = r.p(2, 1, -1).bottom_center();
            sim.selected = 3;
            (sim.yaw, sim.pitch) = crate::geom::look_angles(snapshot(&sim).eye(), point(donor));
            assert_eq!(run.next(&snapshot(&sim), &sim.world).unwrap().0, "player.use_item");
            assert!(run.receipt.as_ref().unwrap().nearby.is_empty());

            sim.tick = 5;
            sim.give(3, "lava_bucket", 1);
            assert_eq!(run.next(&snapshot(&sim), &sim.world).unwrap().0, "game.get_state");
            assert!(!run.salvaged);
            sim.world.set(donor, "air");
            sim.give(3, "bucket", 1);
            assert_eq!(run.next(&snapshot(&sim), &sim.world).unwrap().0, "game.get_state");
            assert!(!run.salvaged);
            sim.give(3, "lava_bucket", 1);
            let step = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(step.0, "inventory.ensure_hotbar");
            assert_eq!(step.1.s("item"), Some("water_bucket"));
            assert!(run.salvaged);
            assert_eq!(run.i, 1);
            sim.world.set(donor, "lava");
            assert!(run.next(&snapshot(&sim), &sim.world).is_none());
            sim.world.set(donor, "air");
            sim.world.set(run.plan.supply[0].1, "stone");
            assert!(run.next(&snapshot(&sim), &sim.world).is_none());
        }
    }

    #[test]
    fn a_tenth_external_source_keeps_the_standard_opening_and_eight_are_short() {
        for d in DIR {
            let (r, mut sim) = narrow(d);
            sim.world.set(r.p(3, 0, 3), "lava");
            assert!(!r.plan(&snapshot(&sim), &sim.world).unwrap().salvage());
            for x in 2..4 {
                sim.world.set(r.p(x, 0, 3), "stone");
            }
            assert!(matches!(r.inspect(&snapshot(&sim), &sim.world), Err("supplyRays")));
        }
    }

    #[test]
    fn deep_second_drain_requires_a_source_then_observed_obsidian_before_cutting() {
        for d in DIR {
            let (r, mut sim) = fixture(d);
            let plug = r.p(1, 0, 0);
            let src = r.p(2, 0, 0);
            for id in ["air", "water", "lava[level=1]", "sand"] {
                sim.world.set(src.down(), id);
                assert!(r.plan(&snapshot(&sim), &sim.world).is_none(), "{d:?} {id}");
            }
            sim.world.set(src.down(), "lava");
            sim.world.set(plug.down(), "lava");
            assert!(r.plan(&snapshot(&sim), &sim.world).is_none());
            sim.world.set(plug.down(), "stone");
            let mut run = launch(&sim);
            assert!(run.plan.deep_drain && !run.plan.salvage());
            run.i = 1;
            run.owned = Some(plug);
            sim.world.set(plug, "dirt");
            sim.world.set(src.down(), "air");
            assert!(run.next(&snapshot(&sim), &sim.world).is_none());
            sim.world.set(src.down(), "lava");
            sim.world.set(src, "water");
            sim.inventory[2] = None;
            sim.tick = 6;
            sim.pos = r.p(1, 1, -1).bottom_center();
            run.i = 2;
            run.water = Some(src);
            assert_eq!(run.next(&snapshot(&sim), &sim.world).unwrap().0, "game.get_state");
            assert!(!run.drain_cooled);
            assert!(run.cut.is_none());
            sim.world.set(src.down(), "obsidian");
            let step = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(step.1.s("item"), Some("iron_shovel"));
            assert!(run.drain_cooled);
            assert!(matches!(run.jobs[2].1, Act::Remove(_)));
        }
    }

    #[test]
    fn failed_cooling_reclaims_the_owned_source_instead_of_breaking_the_plug() {
        for (id, tick) in [("lava", 24), ("cobblestone", 6), ("air", 6)] {
            let (r, mut sim) = fixture((0, 1));
            let src = r.p(2, 0, 0);
            sim.world.set(src.down(), "lava");
            let mut run = launch(&sim);
            sim.world.set(src.down(), id);
            sim.world.set(src, "water");
            sim.world.set(r.p(1, 0, 0), "dirt");
            sim.tick = tick;
            sim.pos = r.p(2, 1, -1).bottom_center();
            sim.inventory[2] = None;
            run.i = 2;
            run.water = Some(src);
            let step = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(step.1.s("item"), Some("bucket"));
            assert!(run.cut.is_none());
            assert_eq!(run.jobs.len(), 3);
            assert!(matches!(run.jobs[2].1, Act::Scoop(q, true) if q == src));
        }
    }

    #[test]
    fn confirmed_rear_step_does_not_need_another_path_search() {
        for d in DIR {
            let (r, mut sim) = fixture(d);
            for x in 1..=2 {
                sim.world.set(r.p(x, 0, -1), "coarse_dirt");
                sim.world.set(r.p(x, 1, -1), "short_grass");
            }
            sim.give(1, "cobblestone", 64);
            let s = snapshot(&sim);
            crate::path::with_tick_budget(std::time::Duration::ZERO, || {
                let plan = preview(&s, &sim.world).unwrap();
                assert_eq!(plan.b("compactEdge"), Some(true));
                assert_eq!(plan.get("trim").unwrap().as_array().unwrap().len(), 2);
                sim.world.set(r.p(1, 2, -1), "stone");
                assert!(preview(&s, &sim.world).is_err());
            });
        }
    }

    fn deep_rim(d: (i32, i32)) -> (Rim, Sim) {
        let (r, mut sim) = fixture(d);
        let lip = r.p(1, 1, -1);
        for x in 0..4 {
            for z in 0..6 {
                if z != 0 || !(1..=2).contains(&x) {
                    sim.world.set(r.p(x, -1, z), "lava");
                }
            }
        }
        sim.world.set(lip, "short_grass");
        sim.world.set(r.p(2, 1, -1), "short_grass");
        (r, sim)
    }

    #[test]
    fn fire_over_intact_grass_invalidates_an_earlier_bank_preview() {
        let (r, mut sim) = deep_rim((0, 1));
        let lip = r.p(1, 1, -1);
        let s = snapshot(&sim);
        let initial = hint(&s, &sim.world).unwrap()
            .with("allowPlace", true).with("allowBreak", true);
        sim.world.set(lip.up(), "fire");
        assert_eq!(preview(&s, &sim.world).err(), Some("shoreFire"));
        assert!(Run::start(&s, &sim.world, &initial).is_none());
    }

    fn fire_plan(s: &Snapshot, w: &GridWorld) -> Json {
        let plan = super::hint_with_break(s, w, true).unwrap();
        assert!(plan.get("waitForShoreFire").is_some());
        plan.with("allowPlace", true).with("allowBreak", true)
    }

    #[test]
    fn extinguished_bank_starts_only_after_a_fresh_approved_inspection() {
        for d in DIR {
            let (r, mut sim) = deep_rim(d);
            let fire = r.p(1, 2, -1);
            sim.world.set(fire, "fire");
            let mut s = snapshot(&sim);
            let plan = fire_plan(&s, &sim.world);
            let mut caster = Speedcast::default();
            for permission in ["allowPlace", "allowBreak"] {
                assert!(caster.start(&s, &sim.world, &plan.clone().with(permission, false)).is_none());
            }
            assert_eq!(caster.start(&s, &sim.world, &plan), Some(pause()));
            assert!(caster.active() && !caster.compact_active());
            s.tick += 38;
            assert_eq!(caster.resume(&s, &sim.world), Some(pause()));
            sim.world.set(fire, "air");
            sim.world.set(fire.down(), "air");
            s.tick += 1;
            let step = caster.resume(&s, &sim.world).unwrap();
            assert!(caster.compact_active());
            assert_eq!(caster.edge.as_ref().unwrap().plan.trim.len(), 1);
            assert_eq!(step.0, "inventory.ensure_hotbar");
        }
    }

    #[test]
    fn a_burning_shore_wait_has_one_deadline_and_no_stale_clicks() {
        for fault in ["timeout", "spread", "support", "moved", "trim", "hurt", "obstructed"] {
            let (r, mut sim) = deep_rim((0, 1));
            let fire = r.p(1, 2, -1);
            sim.world.set(fire, "fire");
            let mut s = snapshot(&sim);
            let plan = fire_plan(&s, &sim.world);
            let mut caster = Speedcast::default();
            assert_eq!(caster.start(&s, &sim.world, &plan), Some(pause()));
            s.tick += 1;
            match fault {
                "timeout" => s.tick += 99,
                "spread" => sim.world.set(r.p(2, 2, -1), "fire"),
                "moved" => s.pos = r.p(0, 1, -2).bottom_center(),
                "hurt" => s.damage_taken = 2.,
                "support" => {
                    sim.world.set(fire, "air");
                    sim.world.set(r.p(1, -1, 0), "lava");
                }
                "trim" => {
                    sim.world.set(fire, "air");
                    sim.world.set(fire.down(), "fern");
                }
                _ => sim.world.set(fire, "stone"),
            }
            assert!(caster.resume(&s, &sim.world).is_none(), "{fault}");
            assert!(!caster.active());
            if fault == "timeout" {
                assert_eq!(caster.edge_report().s("status"), Some("shoreFireTimeout"));
                assert_eq!(caster.edge_report().i("ended"), Some(s.tick as i64));
                assert!(caster.start(&s, &sim.world, &plan).is_none());
            }
        }
    }

    #[test]
    fn ignition_uses_the_free_sill_after_a_close_landing() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            run.i = run.jobs.len() - 1;
            for (x, y, _) in CAST {
                sim.world.set(r.p(x, y, 0), "obsidian");
            }
            for (x, z) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
                sim.world.set(r.p(x, 0, z), "obsidian");
            }
            let near = r.p(2, 1, 0);
            let other = r.p(1, 1, 0);
            sim.pos = r.p(2, 1, -1).bottom_center().add(Vec3::new(
                f64::from(dir.0) * 0.35, 0., f64::from(dir.1) * 0.35,
            ));
            let s = snapshot(&sim);
            assert!(occupied(&s, near) && !occupied(&s, other));
            assert_eq!(run.next(&s, &sim.world).unwrap().0, "inventory.ensure_hotbar");
            assert!(matches!(run.trace.selected, Some(Act::Ignite(q)) if q == other));
            sim.world.set(other, "stone");
            assert_ne!(run.next(&s, &sim.world).unwrap().0, "world.use_block");
        }
    }

    #[test]
    fn diagnostics_keep_both_pickups_and_label_unloaded_cells_separately() {
        let (r, mut sim) = fixture((0, 1));
        let mut trace = Trace::default();
        let q = r.p(2, 0, 2);
        let adjacent = r.p(1, 0, 3);
        trace.click(&snapshot(&sim), &sim.world, r, Act::Scoop(q, false));
        sim.world.set(adjacent, "air");
        sim.world.limit = 4;
        trace.observe(&snapshot(&sim), &sim.world, false);
        assert_eq!(trace.clicks[0].i("unloadedSources"), Some(4));
        sim.world.limit = 10000;
        trace.click(&snapshot(&sim), &sim.world, r, Act::Scoop(q, false));
        sim.world.set(q, "air");
        trace.observe(&snapshot(&sim), &sim.world, true);
        let mut s = snapshot(&sim);
        let support = r.p(0, 0, 0);
        s.crosshair = Some(Crosshair::Block {
            pos: support,
            face: [0, 1, 0],
        });
        trace.click(&s, &sim.world, r, Act::Cast(support.up(), support, q));
        for (i, p) in [adjacent, q].into_iter().enumerate() {
            assert_eq!(trace.clicks[i].get("target"), Some(&Json::from(q.arr())));
            assert_eq!(
                trace.clicks[i].get("lostSources"),
                Some(&Json::from(vec![p.arr()]))
            );
        }
        assert_eq!(trace.clicks[2].s("face"), Some("up"));
        assert_eq!(trace.clicks[2].get("normal"), Some(&Json::from([0, 1, 0])));
        trace.click(&s, &sim.world, r, Act::Ignite(support.up()));
        assert_eq!(trace.clicks.len(), 3);
        assert_eq!(trace.clicks[0].b("confirmed"), Some(true));
    }

    #[test]
    fn failed_receipt_stays_visible_after_replan() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        let act = Act::Scoop(r.p(2, 0, 2), false);
        run.trace.click(&snapshot(&sim), &sim.world, r, act);
        run.receipt = Some(Receipt {
            act,
            nearby: Vec::new(),
            clicked: sim.tick,
            before: 0,
            empty: 1,
        });
        let mut controller = Speedcast::default();
        assert!(controller.edge_report().is_null());
        controller.edge = Some(run);
        sim.tick += 26;
        assert!(controller.resume(&snapshot(&sim), &sim.world).is_none());
        assert!(!controller.active());
        let report = controller.edge_report();
        assert_eq!(report.s("status"), Some("stopped"));
        assert_eq!(report.s("stage"), Some("receiptTimeout"));
        assert_eq!(
            report.get("selected").unwrap().s("kind"),
            Some("collectLava")
        );
        assert_eq!(
            report.get("clicks").unwrap().as_array().unwrap()[0].b("confirmed"),
            Some(false)
        );
        controller.abort();
        assert_eq!(controller.edge_report(), report);
    }

    #[test]
    fn trims_only_named_work_plants_once_and_rechecks_each_change() {
        let (r, mut sim) = fixture((0, 1));
        let work = [(r.p(1, 1, -1), "short_grass"), (r.p(2, 1, -2), "fern")];
        sim.pos = work[0].0.bottom_center();
        let transit_only = r.p(0, 1, -2);
        sim.world.set(transit_only, "fern");
        sim.world.set(r.p(4, 1, 0), "short_grass");
        for (q, id) in work {
            sim.world.set(q, id);
        }
        let mut run = launch(&sim);
        assert_eq!(run.plan.trim, work);
        for (q, id) in work {
            let mut s = snapshot(&sim);
            s.selected = 1;
            s.crosshair = None;
            assert_eq!(run.next(&s, &sim.world).unwrap().0, "player.look");
            s.crosshair = Some(Crosshair::Block {
                pos: q,
                face: [0, 1, 0],
            });
            let (cmd, args) = run.next(&s, &sim.world).unwrap();
            assert_eq!(cmd, "edge.trim");
            assert_eq!(args, xyz(q).with("expected", id));
            s.tick += 1;
            assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
            sim.world.set(q, "air");
            sim.tick = s.tick + 1;
            assert!(run.next(&snapshot(&sim), &sim.world).is_some());
            assert_eq!(run.i, 0);
        }
        assert!(run.plan.trim.is_empty());
        assert_eq!(plant(&sim.world, transit_only), Some("fern"));
        assert!(run.next(&snapshot(&sim), &sim.world).is_some());
    }

    #[test]
    fn mixed_shore_keeps_the_first_trim_pending_until_standing_scoop_rays_return() {
        for d in DIR {
            let (r, mut sim) = fixture(d);
            for (x, z) in [(0, 4), (0, 5), (1, 5)] {
                sim.world.set(r.p(x, 0, z), "andesite");
            }
            let work = [(r.p(1, 1, -1), "short_grass"), (r.p(2, 1, -2), "fern")];
            for (q, id) in work {
                sim.world.set(q, id);
            }
            sim.world.set(r.p(0, 1, -2), "fern");
            sim.world.set(r.p(3, 1, -2), "short_grass");
            let mut run = launch(&sim);
            let mut s = snapshot(&sim);
            s.selected = 1;
            assert_eq!(s.feet(), r.p(1, 1, -2));
            for (q, id) in work {
                s.crosshair = Some(Crosshair::Block { pos: q, face: [0, 1, 0] });
                assert_eq!(run.next(&s, &sim.world).unwrap(), ("edge.trim".into(), xyz(q).with("expected", id)));
                sim.world.set(q, "air");
                s.tick += 1;
                s.eye_height = 1.27;
                assert!(r.plan(&s, &sim.world).is_none());
                assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
                assert_eq!(run.trace.stage, "trimStand");
                assert_eq!(run.plan.trim[0].0, q);
                s.tick += 1;
                s.eye_height = 1.62;
                assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
                assert_eq!(run.trace.stage, "trimConfirmed");
                assert_eq!(run.trace.clicks.last().unwrap().b("confirmed"), Some(true));
            }
            assert!(run.plan.trim.is_empty());
            assert_eq!(run.next(&s, &sim.world).unwrap().0, "baritone.goto");
        }
    }

    #[test]
    fn trim_recheck_never_accepts_a_changed_site_or_unbounded_crouch() {
        for changed in [false, true] {
            let (r, mut sim) = fixture((0, 1));
            let q = r.p(1, 1, -1);
            sim.world.set(q, "fern");
            let mut run = launch(&sim);
            let mut s = snapshot(&sim);
            s.selected = 1;
            s.crosshair = Some(Crosshair::Block { pos: q, face: [0, 1, 0] });
            assert_eq!(run.next(&s, &sim.world).unwrap().0, "edge.trim");
            sim.world.set(q, "air");
            s.tick += 1;
            s.eye_height = 1.27;
            assert!(run.next(&s, &sim.world).is_some());
            if changed {
                sim.world.set(r.p(2, 1, -1), "short_grass");
                s.eye_height = 1.62;
            }
            s.tick += 12;
            assert!(run.next(&s, &sim.world).is_none());
            assert_eq!(run.i, 0);
            assert_eq!(run.trace.clicks.len(), 1);
            assert_eq!(run.trace.clicks[0].b("confirmed"), Some(false));
        }
    }

    #[test]
    fn rejects_stale_or_unapproved_trims_and_excessive_or_unsafe_growth() {
        let (r, mut sim) = fixture((0, 1));
        let q = r.p(1, 1, -1);
        sim.pos = q.bottom_center();
        sim.world.set(q, "fern");
        let s = snapshot(&sim);
        let plan = hint(&s, &sim.world)
            .unwrap()
            .with("allowPlace", true)
            .with("allowBreak", false);
        assert!(Run::start(&s, &sim.world, &plan).is_none());
        let mut run = launch(&sim);
        sim.world.set(q, "short_grass");
        assert!(Run::start(&s, &sim.world, &plan.with("allowBreak", true)).is_none());
        assert!(run.next(&s, &sim.world).is_none());
        sim.world.set(r.p(2, 1, -1), "fern");
        sim.world.set(r.p(1, 1, -2), "fern");
        assert!(r.plan(&s, &sim.world).is_none());
        sim.world.set(r.p(2, 1, -1), "air");
        sim.world.set(r.p(1, 1, -2), "air");
        for id in [
            "tall_grass",
            "wheat",
            "sweet_berry_bush",
            "water",
            "dead_bush",
        ] {
            sim.world.set(q, id);
            assert!(r.plan(&s, &sim.world).is_none(), "{id}");
        }
    }

    #[test]
    fn diagonal_pickup_requires_one_observed_lake_change_and_both_bucket_deltas() {
        let (r, mut sim) = fixture((0, 1));
        sim.pos = r.p(4, 1, 0).bottom_center();
        let q = r.p(2, 0, 3);
        let actual = r.p(1, 0, 3);
        let receipt = Receipt {
            nearby: scoop_neighbours(r, &snapshot(&sim), &sim.world, q),
            act: Act::Scoop(q, false),
            clicked: 0,
            before: 1,
            empty: 1,
        };
        assert!(receipt.nearby.contains(&actual));
        sim.give(2, "lava_bucket", 2);
        sim.world.set(actual, "air");
        assert!(!receipt.done(&snapshot(&sim), &sim.world));
        sim.inventory[3] = None;
        assert!(receipt.done(&snapshot(&sim), &sim.world));
        sim.world.set(r.p(3, 0, 3), "air");
        assert!(!receipt.done(&snapshot(&sim), &sim.world));
        sim.world.set(r.p(3, 0, 3), "lava");
        sim.world.set(actual, "obsidian");
        assert!(!receipt.done(&snapshot(&sim), &sim.world));
        sim.world.set(actual, "lava");
        assert!(!receipt.done(&snapshot(&sim), &sim.world));
    }

    #[test]
    fn preview_requires_two_empty_buckets_three_slots_and_an_intact_rim() {
        let (r, mut sim) = fixture((0, 1));
        assert!(!ready_after_fill(&snapshot(&sim), &sim.world));
        sim.inventory[2] = None;
        assert!(!ready_after_fill(&snapshot(&sim), &sim.world));
        sim.give(3, "bucket", 2);
        for i in 6..34 {
            sim.give(i, "stone", 1);
        }
        assert!(ready_after_fill(&snapshot(&sim), &sim.world));
        assert!(hint(&snapshot(&sim), &sim.world).is_none());
        sim.give(34, "stone", 1);
        assert!(!ready_after_fill(&snapshot(&sim), &sim.world));
        sim.inventory[34] = None;
        sim.world.set(r.p(1, 0, 0), "stone");
        sim.world.set(r.p(2, 0, 0), "stone");
        assert!(!r.plan(&snapshot(&sim), &sim.world).is_some());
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
            nearby: Vec::new(),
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
            nearby: Vec::new(),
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
        for (x, z) in [(1, 1), (0, 0), (2, 1)] {
            sim.world.set(r.p(x, 4, z), "cobblestone");
        }
        sim.world.set(r.p(1, 4, -1), "dirt");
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
    fn spill_at_the_header_retrieves_water_before_dispatching_to_lava() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        let src = r.p(1, 4, 0);
        run.i = run
            .jobs
            .iter()
            .position(|(_, a)| matches!(a, Act::Cast(..)))
            .unwrap();
        run.water = Some(src);
        sim.world.set(src, "water");
        sim.pos = r.p(1, 1, -1).bottom_center();
        sim.inventory[2] = None;
        for (x, z) in [(1, 1), (0, 0), (2, 1)] {
            sim.world.set(r.p(x, 4, z), "cobblestone");
        }
        sim.world.set(r.p(1, 4, -1), "dirt");
        assert!(r.collar(&sim.world, src, "dirt"));
        assert!(!r.leak(&sim.world));
        sim.world.set(r.p(1, 4, -1), "water[level=1]");
        assert!(!r.collar(&sim.world, src, "dirt"));
        assert!(r.leak(&sim.world));
        let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(tool, "inventory.ensure_hotbar");
        assert_eq!(args.s("item"), Some("bucket"));
        assert_eq!(run.i + 1, run.jobs.len());
    }

    #[test]
    fn rotated_bank_shortcuts_preserve_real_source_rays_and_original_fallback() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let direct = r.p(4, 1, 3);
            let q = r.p(3, 0, 3);
            run.plan.supply = vec![(direct, q)];
            sim.pos = r.p(2, 2, -2).bottom_center();
            let (early, _) = run.scoop(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(early, r.p(4, 1, 1));
            assert!(early.dist_sqr(sim.pos.block()) < direct.dist_sqr(sim.pos.block()));
            sim.pos = early.bottom_center();
            assert!(can_collect(&snapshot(&sim), &sim.world, q));
            sim.world.set(r.p(4, 2, 2), "stone");
            sim.world.set(r.p(3, 1, 2), "stone");
            assert!(!can_collect(&snapshot(&sim), &sim.world, q));
            assert_eq!(run.scoop(&snapshot(&sim), &sim.world).unwrap().0, direct);
            sim.world.set(q, "lava[level=3]");
            assert!(run.scoop(&snapshot(&sim), &sim.world).is_none());
        }
    }

    #[test]
    fn final_fan_pair_uses_one_shore_and_rechecks_each_actual_pick() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            for side in [-1, 4] {
                sim.world.set(r.p(side, 1, 3), "stone");
            }
            let mut run = launch(&sim);
            assert!(run.plan.fan_donors > 0);
            let shared = r.p(4, 1, 2);
            let other = r.p(-1, 1, 2);
            let near = r.p(1, 0, 2);
            let far = r.p(2, 0, 4);
            // In the failing run the first pickup was visible from the
            // lip, but the other was assigned to the opposite shore.
            run.plan.supply = vec![(other, near), (shared, far)];
            for x in 0..4 {
                for z in 1..=4 {
                    sim.world.set(r.p(x, 0, z), "air");
                }
            }
            for q in [near, far] {
                sim.world.set(q, "lava");
            }
            for x in 1..=2 {
                for h in 1..=3 {
                    sim.world.set(r.p(x, h, 1), "cobblestone");
                }
            }
            let src = r.p(1, 4, 0);
            sim.world.set(src, "water");
            run.water = Some(src);
            sim.give(2, "bucket", 1);
            sim.pos = r.p(2, 1, -1).bottom_center();
            let select = |sim: &Sim| run.final_fan_scoop(&snapshot(sim), &sim.world);
            assert_eq!(select(&sim).unwrap().0, shared);
            sim.pos = r.p(4, 1, 0).bottom_center();
            assert_eq!(select(&sim).unwrap().0, shared);
            sim.world.set(r.p(4, 1, 1), "water");
            assert!(select(&sim).is_none());
            sim.world.set(r.p(4, 1, 1), "air");
            sim.world.set(other.down(), "air");
            assert!(select(&sim).is_none());
            sim.world.set(other.down(), "stone");
            sim.pos = shared.bottom_center().add(Vec3::new(
                0.1 * dir.0 as f64, 0., 0.1 * dir.1 as f64,
            ));
            assert!(matches!(select(&sim), Some((at, Act::Scoop(q, false))) if at == shared && q == near));
            sim.world.set(near, "air");
            sim.give(2, "lava_bucket", 1);
            assert!(matches!(select(&sim), Some((at, Act::Scoop(q, false))) if at == shared && q == far));
            sim.world.set(far, "lava[level=3]");
            assert!(select(&sim).is_none());
            sim.world.set(far, "lava");
            sim.world.set(far.up(), "stone");
            assert!(select(&sim).is_none());
        }
    }

    #[test]
    fn ledge_grace_requires_a_prior_request_and_actual_arrival() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        sim.tick = run.progress + 64;
        assert!(run.ledge_window(&snapshot(&sim)));
        sim.tick += 1;
        sim.pos = r.p(2, 2, -2).bottom_center();
        assert!(!run.ledge_window(&snapshot(&sim)));
        run.ledge_requested = true;
        assert!(run.ledge_window(&snapshot(&sim)));
        sim.pos = r.p(2, 1, -1).bottom_center();
        assert!(!run.ledge_window(&snapshot(&sim)));
        sim.pos = r.p(2, 2, -2).bottom_center();
        sim.tick = run.progress + 90;
        assert!(!run.ledge_window(&snapshot(&sim)));
    }

    #[test]
    fn two_donors_share_a_verified_departure_and_recheck_after_pickup() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let near = r.p(3, 0, 2);
            let far = r.p(3, 0, 3);
            let shared = r.p(4, 1, 1);
            let lip = r.p(4, 1, 0);
            run.i = run
                .jobs
                .iter()
                .position(|(_, act)| matches!(act, Act::Cast(q, _, _) if *q == r.p(3, 2, 0)))
                .unwrap();
            run.plan.supply = vec![(r.p(4, 1, 2), near), (r.p(4, 1, 3), far)];
            sim.world.set(r.p(3, 1, 0), "obsidian");
            sim.pos = r.p(3, 1, -1).bottom_center();
            sim.give(2, "bucket", 1);
            let s = snapshot(&sim);
            assert_eq!(s.count("bucket"), 2);
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, shared);
            sim.world.set(far, "lava[level=3]");
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, lip);
            sim.world.set(far, "lava");
            // Missing footing invalidates the shared stance but leaves
            // the ray from the lip unobstructed. A raised block there
            // also occludes that ray, requiring the original station.
            sim.world.set(shared.down(), "air");
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, lip);
            sim.world.set(shared.down(), "stone");
            sim.world.set(shared, "stone");
            let mut from_lip = s.clone();
            from_lip.pos = lip.bottom_center();
            assert!(!can_collect(&from_lip, &sim.world, near));
            let direct = r.p(4, 1, 2);
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, direct);
            let mut from_direct = s.clone();
            from_direct.pos = direct.bottom_center();
            assert!(can_collect(&from_direct, &sim.world, near));
            sim.world.set(shared, "air");
            sim.pos = shared.bottom_center();
            assert!(can_collect(&snapshot(&sim), &sim.world, near));
            sim.world.set(near, "air");
            sim.give(2, "lava_bucket", 1);
            let s = snapshot(&sim);
            assert_eq!(
                run.pair(&s, &sim.world, run.jobs[run.i].1).unwrap().0,
                shared
            );
            sim.world.set(far, "air");
            assert!(run.pair(&s, &sim.world, run.jobs[run.i].1).is_none());
        }
    }

    #[test]
    fn clipped_second_ray_uses_one_dry_intermediate_without_backtracking() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let source = r.p(2, 0, 2);
            let direct = r.p(4, 1, 2);
            let middle = r.p(4, 1, 1);
            run.plan.supply = vec![(direct, source)];
            // A stop short of centre clips the low rear stop. The next
            // cell changes the angle enough to clear that same block.
            sim.pos = r.p(4, 1, 0).bottom_center().add(Vec3::new(
                -0.25 * dir.0 as f64, 0., -0.25 * dir.1 as f64,
            ));
            sim.give(2, "lava_bucket", 1);
            sim.world.set(r.p(2, 1, 1), "cobblestone");
            let s = snapshot(&sim);
            assert!(!can_collect(&s, &sim.world, source));
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, middle);
            sim.world.set(middle, "water");
            assert_eq!(run.scoop(&s, &sim.world).unwrap().0, direct);
            sim.world.set(middle, "air");
            sim.pos = middle.bottom_center();
            assert_eq!(run.scoop(&snapshot(&sim), &sim.world).unwrap().0, middle);
        }
    }

    #[test]
    fn paired_pours_keep_the_real_scoop_stance_and_verified_pick_in_each_rotation() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let run = launch(&sim);
            for (side, x, wet) in [(0, -1, 1), (3, 4, 2)] {
                sim.pos = r.p(x, 1, 0).bottom_center();
                for y in 1..=2 {
                    let q = r.p(side, y, 0);
                    let coolant = r.p(wet, y, 0);
                    sim.world.set(q.down(), "obsidian");
                    sim.world.set(coolant, "water[level=1]");
                    let act = Act::Cast(q, q.down(), coolant);
                    let s = block_pick(&sim);
                    assert!(run.bank_cast(&s, &sim.world, act), "{dir:?} {act:?}");
                    let args = xyz(q.down()).with("face", "up");
                    let (_, c) =
                        crate::utility::command("world.use_block", &args, &s, &sim.world).unwrap();
                    if !c.use_click {
                        sim.yaw = c.yaw.unwrap();
                        sim.pitch = c.pitch.unwrap();
                    }
                    let (_, pick) = crate::utility::command(
                        "world.use_block",
                        &args,
                        &block_pick(&sim),
                        &sim.world,
                    )
                    .unwrap();
                    assert!(pick.use_click, "{dir:?} {act:?}");
                }
            }
        }
    }

    #[test]
    fn shortcut_expires_and_rejects_changed_bank_coolant_or_support_ray() {
        let (r, mut sim) = fixture((0, 1));
        let run = launch(&sim);
        sim.pos = r.p(-1, 1, 0).bottom_center();
        let q = r.p(0, 2, 0);
        let coolant = r.p(1, 2, 0);
        let act = Act::Cast(q, q.down(), coolant);
        sim.world.set(q.down(), "obsidian");
        let mut s = snapshot(&sim);
        assert!(!run.bank_cast(&s, &sim.world, act));
        sim.world.set(coolant, "water");
        assert!(run.bank_cast(&s, &sim.world, act));
        sim.world.set(s.feet().down(), "lava");
        assert!(!run.bank_cast(&s, &sim.world, act));
        sim.world.set(s.feet().down(), "stone");
        sim.world.set(q.down(), "air");
        assert!(!run.bank_cast(&s, &sim.world, act));
        sim.world.set(q.down(), "obsidian");
        s.tick = run.progress + 12;
        assert!(!run.bank_cast(&s, &sim.world, act));
    }

    #[test]
    fn reuse_lintel_for_first_drain_only_if_the_lower_face_is_exposed() {
        let (r, mut sim) = fixture((0, 1));
        let run = launch(&sim);
        sim.pos = r.p(2, 1, -1).bottom_center();
        let q = r.p(2, 0, 0);
        let coolant = r.p(1, 0, 0);
        let act = Act::Cast(q, q.down(), coolant);
        sim.world.set(q, "water[level=1]");
        sim.world.set(coolant, "water");
        assert!(run.bank_cast(&snapshot(&sim), &sim.world, act));
        sim.world.set(q.up(), "stone");
        assert!(!run.bank_cast(&snapshot(&sim), &sim.world, act));
        assert!(!run.bank_cast(
            &snapshot(&sim),
            &sim.world,
            Act::Cast(coolant, coolant.down(), coolant.up())
        ));
    }

    #[test]
    fn lateral_scoop_pairs_the_two_pillar_pours_but_never_tops_up_before_the_step() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            sim.give(2, "lava_bucket", 1);
            for (side, x) in [(0, -1), (3, 4)] {
                let stand = r.p(x, 1, 2);
                let source = r.p(side, 0, 2);
                run.plan.supply = vec![(stand, source)];
                sim.pos = stand.bottom_center();
                let s = snapshot(&sim);
                for y in [2, 3] {
                    run.i = run
                        .jobs
                        .iter()
                        .position(
                            |(_, act)| matches!(act, Act::Cast(q, _, _) if *q == r.p(side, y, 0)),
                        )
                        .unwrap();
                    // The source is still reachable for both decisions.
                    assert_eq!(run.scoop(&s, &sim.world).unwrap().0, stand);
                    let extra = run.pair(&s, &sim.world, run.jobs[run.i].1);
                    assert_eq!(extra.is_some(), y == 2, "{dir:?} side {side} y {y}");
                }
            }
        }
    }

    #[test]
    fn lintel_and_first_floor_share_a_short_supply_trip_but_never_cross_a_scoop() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        sim.give(2, "lava_bucket", 1);
        sim.pos = r.p(4, 1, 2).bottom_center();
        run.i = run
            .jobs
            .iter()
            .position(|(_, act)| matches!(act,Act::Cast(q,_,_) if *q==r.p(2,4,0)))
            .unwrap();
        let s = snapshot(&sim);
        let extra = run.pair(&s, &sim.world, run.jobs[run.i].1).unwrap();
        assert_eq!(extra.0, s.feet());
        assert!(matches!(extra.1, Act::Scoop(_, false)));
        run.plan.supply = vec![(r.p(-1, 1, 5), r.p(0, 0, 5))];
        assert!(run.pair(&s, &sim.world, run.jobs[run.i].1).is_none());
        run.i = run
            .jobs
            .iter()
            .rposition(|(_, act)| matches!(act, Act::Cast(..)))
            .unwrap();
        assert!(run.pair(&s, &sim.world, run.jobs[run.i].1).is_none());
    }

    #[test]
    fn delayed_runoff_prevents_landing_in_the_cut_or_ignition_window() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        let front = r.p(1, 4, -1);
        sim.world.set(front, "dirt");
        sim.world.set(r.p(2, 1, -2), "cobblestone");
        sim.pos = r.p(1, 1, -1).bottom_center();
        for ignition in [false, true] {
            run.i = run
                .jobs
                .iter()
                .position(|(_, act)| {
                    if ignition {
                        matches!(act, Act::Ignite(_))
                    } else {
                        matches!(act,Act::Remove(q) if *q==front)
                    }
                })
                .unwrap();
            for q in [r.p(1, 1, -1), r.p(2, 1, -1), r.p(2, 3, 0)] {
                sim.world.set(q, "water[level=2]");
                let s = snapshot(&sim);
                assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
                assert!(run.cut.is_none());
                sim.world.set(q, "air");
            }
        }
        for (x, z) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
            sim.world.set(r.p(x, 0, z), "obsidian");
        }
        run.i = run
            .jobs
            .iter()
            .position(|(_, act)| matches!(act,Act::Remove(q) if *q==front))
            .unwrap();
        let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("y"), Some(65));
    }

    #[test]
    fn raised_finish_seals_floor_and_recovers_water_beneath_the_guard() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let low = r.p(2, 2, -2);
            let q = r.p(1, 0, 0);
            let src = r.p(1, 4, 0);
            for (i, (stand, act)) in run.jobs.iter().copied().enumerate() {
                if matches!(act,Act::Cast(p,_,_) if p==q) {
                    run.i = i;
                    sim.pos = stand.bottom_center();
                    break;
                }
                match act {
                    Act::Place(p, _, id) => sim
                        .world
                        .set(p, if id == "water_bucket" { "water" } else { id }),
                    Act::Remove(p) => sim.world.set(p, "air"),
                    Act::Cast(p, _, _) => sim.world.set(p, "obsidian"),
                    Act::Scoop(p, true) => sim.world.set(p, "air"),
                    _ => {}
                }
            }
            for (x, z) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
                sim.world.set(r.p(x, 0, z), "obsidian");
            }
            for y in 0..4 {
                sim.world.set(q.offset(0, y, 0), "water[level=8]");
            }
            run.water = Some(src);
            sim.give(2, "lava_bucket", 1);
            sim.give(3, "lava_bucket", 1);
            sim.selected = 2;
            let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(tool, "baritone.goto", "{dir:?}");
            assert_eq!(args.i("y"), Some(low.y.into()));
            assert_eq!(args.b("allowWater"), Some(false));
            sim.pos = low.bottom_center();
            let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(tool, "player.look", "{dir:?}");
            sim.yaw = args.f("yaw").unwrap() as f32;
            sim.pitch = args.f("pitch").unwrap() as f32;
            let (tool, args) = run.next(&block_pick(&sim), &sim.world).unwrap();
            assert_eq!(tool, "world.use_block", "{dir:?}");
            assert_eq!(args.s("face"), face(r.p(0, 0, 0), q));
            sim.world.set(q, "obsidian");
            sim.give(2, "bucket", 1);
            sim.tick += 5;
            let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(tool, "player.look", "{dir:?}");
            let aim = Vec3::new(
                args.f("x").unwrap(),
                args.f("y").unwrap(),
                args.f("z").unwrap(),
            );
            assert!(aim.y < src.y as f64 + 0.1);
            (sim.yaw, sim.pitch) = crate::geom::look_angles(snapshot(&sim).eye(), aim);
            assert_eq!(
                run.next(&snapshot(&sim), &sim.world).unwrap().0,
                "player.use_item"
            );
            sim.world.set(src, "air");
            sim.give(2, "water_bucket", 1);
            sim.tick += 5;
            assert_eq!(
                run.next(&snapshot(&sim), &sim.world).unwrap().0,
                "game.get_state"
            );
            assert_eq!(run.trace.stage, "drain");
            assert!(run.cut.is_none());
            sim.world.set(src, "water");
            sim.world.set(r.p(1, 3, 0), "stone");
            assert!(dry_finish(r, &snapshot(&sim), &sim.world).is_none());
        }
    }

    #[test]
    fn capped_column_can_remain_wet_until_source_pickup() {
        let (r, mut sim) = fixture((0, 1));
        let mut run = launch(&sim);
        let src = r.p(1, 4, 0);
        let target = r.p(2, 0, 0);
        run.i = run
            .jobs
            .iter()
            .position(|(_, a)| matches!(a,Act::Cast(q,_,_) if *q==target))
            .unwrap();
        run.water = Some(src);
        sim.pos = run.jobs[run.i].0.bottom_center();
        sim.give(2, "lava_bucket", 1);
        sim.selected = 2;
        for (x, z) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
            sim.world.set(r.p(x, 0, z), "obsidian");
        }
        for x in [1, 2] {
            sim.world.set(r.p(x, 1, 1), "cobblestone");
            sim.world.set(r.p(x, 4, 1), "cobblestone");
            for y in 0..4 {
                sim.world.set(r.p(x, y, 0), "water[level=8]");
            }
        }
        sim.world.set(r.p(1, 4, -1), "dirt");
        sim.world.set(r.p(0, 4, 0), "cobblestone");
        sim.world.set(src, "water");
        sim.world.set(r.p(2, 4, 0), "obsidian");
        let (tool, _) = run.next(&snapshot(&sim), &sim.world).unwrap();
        assert!(matches!(tool.as_str(), "player.look" | "world.use_block"));
        sim.world.set(r.p(2, 1, 1), "air");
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
        run.owned = Some(q);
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
    fn cobble_alternative_requires_durable_pick_and_own_confirmed_placement() {
        let (r, mut sim) = fixture((0, 1));
        sim.inventory[0] = None;
        sim.give(1, "cobblestone", 14);
        assert!(hint(&snapshot(&sim), &sim.world).is_none());
        sim.give(4, "stone_pickaxe", 1);
        let pick = sim.inventory[4].as_mut().unwrap();
        pick.damage = pick.max_damage - 1;
        assert!(hint(&snapshot(&sim), &sim.world).is_none());
        sim.inventory[4].as_mut().unwrap().damage -= 1;
        let mut run = launch(&sim);
        let q = r.p(1, 0, 0);
        assert_eq!(run.plug, "cobblestone");
        assert!(matches!(run.jobs[0].1,Act::Place(pos,_,"cobblestone") if pos==q));
        sim.world.set(q, "cobblestone");
        sim.give(1, "cobblestone", 13);
        sim.pos = r.p(1, 1, -1).bottom_center();
        sim.tick = 5;
        run.receipt = Some(Receipt {
            nearby: Vec::new(),
            act: run.jobs[0].1,
            clicked: 0,
            before: 14,
            empty: 1,
        });
        run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(run.owned, Some(q));
        run.i = 2;
        let mut s = snapshot(&sim);
        s.selected = 4;
        s.crosshair = Some(Crosshair::Block {
            pos: q,
            face: [0, 1, 0],
        });
        assert_eq!(run.next(&s, &sim.world).unwrap().0, "game.get_state");
        assert_eq!(run.trace.stage, "settleOpening");
        s.tick = 36;
        let (tool, args) = run.next(&s, &sim.world).unwrap();
        assert_eq!(tool, "edge.break");
        assert_eq!(args.s("expected"), Some("cobblestone"));
        // A replacement at the same coordinates is never ours again.
        sim.world.set(q, "air");
        run.next(&s, &sim.world).unwrap();
        sim.world.set(q, "cobblestone");
        assert!(run.next(&s, &sim.world).is_none());
    }

    fn opening_race(dir: (i32, i32)) -> (Rim, Sim, Run) {
        let (r, mut sim) = fixture(dir);
        sim.give(6, "iron_pickaxe", 1);
        let mut run = launch(&sim);
        let q = r.p(1,0,0);
        sim.world.set(q, "dirt");
        sim.give(0, "dirt", 1);
        sim.pos = r.p(1,1,-1).bottom_center();
        run.receipt = Some(Receipt {
            nearby: vec![], act: run.jobs[0].1, clicked: 228, before: 2, empty: 1,
        });
        sim.tick = 232;
        run.next(&snapshot(&sim), &sim.world).unwrap();
        assert_eq!(run.owned, Some(q));
        assert_eq!(run.opening_ready, Some(263));
        sim.inventory[2] = None;
        sim.give(3, "bucket", 2);
        sim.selected = 4;
        sim.world.set(r.p(2,0,0), "water");
        for (x,z) in [(3,0),(2,1)] { sim.world.set(r.p(x,0,z), "obsidian"); }
        run.receipt = Some(Receipt {
            nearby: vec![], act: run.jobs[1].1, clicked: 242, before: 1, empty: 1,
        });
        sim.pos = r.p(2,1,-1).bottom_center();
        (sim.yaw,sim.pitch) = crate::geom::look_angles(snapshot(&sim).eye(), q.bottom_center().add(Vec3::new(0.,0.9,0.)));
        for tick in [246,251,255,258,262] {
            sim.tick = tick;
            assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0,"game.get_state");
            assert_eq!(run.trace.stage, "settleOpening");
            assert!(run.cut.is_none());
        }
        sim.tick = 263;
        assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0,"edge.break");
        (r,sim,run)
    }

    #[test]
    fn observed_lava_refill_permits_one_new_cut_then_requires_wet_footings() {
        for dir in DIR {
            let (r,mut sim,mut run) = opening_race(dir);
            let q = r.p(1,0,0);
            sim.tick += 4;
            sim.world.set(q,"air");
            run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(run.opening_gap, Some(sim.tick));
            sim.world.set(q,"cobblestone");
            sim.tick += 2;
            let mut s = block_pick(&sim);
            s.block_updates.push((q,"minecraft:cobblestone".into()));
            let (tool,args) = run.next(&s,&sim.world).unwrap();
            assert_eq!(tool,"inventory.ensure_hotbar");
            assert_eq!(args.s("item"),Some("iron_pickaxe"));
            assert!(run.opening_recut);
            assert_eq!(run.plug, "dirt");
            sim.selected = 6;
            sim.tick += 30;
            assert_eq!(run.next(&block_pick(&sim),&sim.world).unwrap().0,"game.get_state");
            sim.tick += 1;
            let (tool,args) = run.next(&block_pick(&sim),&sim.world).unwrap();
            assert_eq!(tool,"edge.break");
            assert_eq!(args.s("expected"),Some("cobblestone"));
            sim.tick += 8;
            sim.world.set(q,"water[level=1]");
            run.next(&snapshot(&sim),&sim.world).unwrap();
            assert_eq!(run.i,2);
            for (x,z) in [(0,0),(1,1)] { sim.world.set(r.p(x,0,z),"obsidian"); }
            sim.tick += 1;
            run.next(&snapshot(&sim),&sim.world).unwrap();
            assert_eq!(run.i,3);
            assert_eq!(run.cut_material(),"dirt");
        }
    }

    #[test]
    fn no_opening_recut_on_ambiguous_replacement_or_unsafe_bank() {
        for case in ["noGap","late","wrongUpdate","wrongBlock","floor","left","right","pick"] {
            let (r,mut sim,mut run) = opening_race((0,1));
            let q = r.p(1,0,0);
            if case != "noGap" {
                sim.tick += 4;
                sim.world.set(q,"air");
                run.next(&snapshot(&sim),&sim.world).unwrap();
            }
            sim.tick += if case=="late" { 9 } else { 1 };
            sim.world.set(q,if case=="wrongBlock" { "stone" } else { "cobblestone" });
            match case {
                "pick" => sim.inventory[6] = None,
                "floor" => sim.world.set(q.down(),"lava"),
                "left" => sim.world.set(r.p(1,0,1),"air"),
                "right" => sim.world.set(r.p(3,0,0),"air"),
                _ => {}
            }
            let mut s = block_pick(&sim);
            s.block_updates.push((if case=="wrongUpdate" { q.up() } else { q }, "minecraft:cobblestone".into()));
            let step = run.next(&s,&sim.world).unwrap();
            assert_ne!(step.0,"edge.break","{case}");
            assert!(!run.opening_recut,"{case}");
        }
    }

    #[test]
    fn hand_opening_uses_the_lava_wait_to_align_before_the_first_cut() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            sim.inventory[4] = None;
            sim.give(6, "stone_pickaxe", 1);
            let mut run = launch(&sim);
            let plug = r.p(1, 0, 0);
            let src = r.p(2, 0, 0);
            let direct = r.p(1, 1, -1);
            sim.inventory[2] = None;
            sim.give(3, "bucket", 2);
            sim.selected = 1;
            sim.world.set(plug, "dirt");
            sim.world.set(src, "water");
            sim.pos = r.p(2, 1, -1).bottom_center();
            sim.tick = 20;
            run.i = 2;
            run.water = Some(src);
            run.owned = Some(plug);
            run.settle_opening(3);
            let (tool, args) = run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.i("x"), Some(direct.x.into()));
            assert_eq!(args.i("z"), Some(direct.z.into()));
            for flag in ["allowWater", "allowParkour", "allowBreak", "allowPlace"] {
                assert_eq!(args.b(flag), Some(false));
            }
            sim.pos = direct.bottom_center();
            (sim.yaw, sim.pitch) = crate::geom::look_angles(snapshot(&sim).eye(), plug.center());
            sim.tick = 30;
            assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0, "game.get_state");
            assert!(run.cut.is_none());
            for tick in 34..49 {
                sim.tick = tick;
                let (tool, args) = run.next(&block_pick(&sim), &sim.world).unwrap();
                assert_eq!(tool, "edge.break");
                assert_eq!(args.s("expected"), Some("dirt"));
            }
            assert_eq!(run.trace.opening_cut, Some(34));
            assert_eq!(run.trace.opening_swings, 15);
            assert!(run.opening_return.is_none());
        }
    }

    #[test]
    fn late_opening_requires_water_and_all_four_footings_before_continuing() {
        for dir in DIR {
            for outcome in ["cooled", "incomplete", "dry", "intact", "changed"] {
                let (r, mut sim, mut run) = opening_race(dir);
                let q = r.p(1, 0, 0);
                let start = run.cut.unwrap();
                let count = run.jobs.len();
                sim.tick = start + 40;
                assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0, "game.get_state");
                assert_eq!(run.trace.stage, "awaitOpeningUpdate");
                for dt in 41..=52 {
                    sim.tick = start + dt;
                    if dt == 41 && outcome != "intact" {
                        sim.world.set(q, if outcome == "changed" { "stone" } else { "air" });
                    }
                    if dt == 46 && outcome != "dry" {
                        sim.world.set(q, "water[level=1]");
                        sim.world.set(r.p(0, 0, 0), "obsidian");
                    }
                    if dt == 48 && outcome != "incomplete" {
                        sim.world.set(r.p(1, 0, 1), "obsidian");
                    }
                    let (tool,_) = run.next(&snapshot(&sim), &sim.world).unwrap();
                    assert_ne!(tool, "edge.break");
                    if run.i == 3 || run.jobs.len() == 3 { break; }
                    assert_eq!(tool, "game.get_state");
                }
                assert_eq!(run.trace.opening_swings, 1);
                if outcome == "cooled" {
                    assert_eq!(run.i, 3);
                    assert_eq!(run.jobs.len(), count);
                    assert_eq!(run.trace.opening_result, Some("cooled"));
                    assert_eq!(run.trace.opening_result_tick, Some(start + 48));
                } else {
                    assert_eq!(run.i, 2, "{outcome}");
                    assert_eq!(run.jobs.len(), 3);
                    assert!(matches!(run.jobs[2].1, Act::Scoop(p,true) if p == r.p(2,0,0)));
                    assert_ne!(run.trace.opening_result, Some("cooled"));
                }
            }
        }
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
    fn opening_stays_on_water_bank_through_six_receipted_placements() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let plug = r.p(1, 0, 0);
            let src = r.p(2, 0, 0);
            // Opening water click in the supplied fan trial was 0.17
            // towards the plug and 0.02 back from cell centre.
            sim.pos = r.p(2, 1, -1).bottom_center()
                .add(Vec3::new(-0.17 * dir.1 as f64, 0., 0.17 * dir.0 as f64))
                .add(Vec3::new(-0.02 * dir.0 as f64, 0., -0.02 * dir.1 as f64));
            sim.world.set(plug, "dirt");
            sim.world.set(src, "water");
            sim.selected = 4;
            sim.inventory[2] = None;
            sim.give(3, "bucket", 2);
            run.i = 2;
            run.water = Some(src);
            run.owned = Some(plug);
            let s = snapshot(&sim);
            assert!(run.opening_stance(&s, &sim.world, run.jobs[2].1));
            let (yaw, pitch) = crate::geom::look_angles(s.eye(), plug.center());
            sim.yaw = yaw;
            sim.pitch = pitch;
            assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0, "edge.break");
            sim.world.set(plug, "water[level=1]");
            sim.tick += 1;
            run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(run.i, 2, "Four cooled supports are required");
            for (x,z) in [(0,0),(3,0),(1,1),(2,1)] {
                sim.world.set(r.p(x,0,z), "obsidian");
            }
            run.next(&snapshot(&sim), &sim.world).unwrap();
            assert_eq!(run.i, 3);
            assert!(can_collect(&snapshot(&sim), &sim.world, src));
            sim.world.set(src, "air");
            sim.world.set(plug, "air");
            sim.selected = 1;
            sim.give(2, "water_bucket", 1);
            sim.give(3, "bucket", 1);
            run.receipt = Some(Receipt {
                nearby: vec![], act: run.jobs[3].1, clicked: sim.tick, before: 0, empty: 2,
            });
            for i in 4..=9 {
                sim.tick += 5;
                let mut step = run.next(&block_pick(&sim), &sim.world).unwrap();
                assert_eq!(run.i, i);
                if step.0 == "player.look" {
                    sim.yaw = step.1.f("yaw").unwrap() as f32;
                    sim.pitch = step.1.f("pitch").unwrap() as f32;
                    sim.tick += 1;
                    step = run.next(&block_pick(&sim), &sim.world).unwrap();
                }
                assert_eq!(step.0, "world.use_block", "{dir:?} step {i}");
                let Act::Place(q, _, id) = run.receipt.as_ref().unwrap().act else { panic!() };
                assert_eq!(id, "cobblestone");
                sim.world.set(q, id);
                sim.inventory[1].as_mut().unwrap().count -= 1;
                assert!(run.receipt.as_ref().unwrap().done(&snapshot(&sim), &sim.world));
            }
        }
    }

    #[test]
    fn bucket_side_pick_is_reaimed_and_intact_plug_returns_to_direct_stance() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut run = launch(&sim);
            let plug = r.p(1, 0, 0);
            let src = r.p(2, 0, 0);
            sim.pos = r.p(2, 1, -1).bottom_center()
                .add(Vec3::new(-0.17 * dir.1 as f64, 0., 0.17 * dir.0 as f64));
            sim.world.set(plug, "dirt");
            sim.world.set(src, "water");
            sim.inventory[2] = None;
            sim.give(3, "bucket", 2);
            sim.selected = 4;
            run.i = 2;
            run.water = Some(src);
            run.owned = Some(plug);
            let mut s = snapshot(&sim);
            s.crosshair = Some(Crosshair::Block { pos: plug, face: [dir.1, 0, -dir.0] });
            let (look, at) = run.next(&s, &sim.world).unwrap();
            assert_eq!(look, "player.look");
            assert!(run.cut.is_none());
            let aim = Vec3::new(at.f("x").unwrap(), at.f("y").unwrap(), at.f("z").unwrap());
            (sim.yaw, sim.pitch) = crate::geom::look_angles(s.eye(), aim);
            assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0, "edge.break");
            let first = run.cut.unwrap();
            sim.tick = first + 6;
            let (tool, args) = run.next(&block_pick(&sim), &sim.world).unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowWater"), Some(false));
            assert_eq!(run.opening_return, Some(sim.tick));
            sim.pos = r.p(1, 1, -1).bottom_center();
            sim.tick += 8;
            (sim.yaw, sim.pitch) = crate::geom::look_angles(snapshot(&sim).eye(), plug.center());
            assert_eq!(run.next(&block_pick(&sim), &sim.world).unwrap().0, "edge.break");
            assert_eq!(run.cut, Some(first));
            assert_eq!(run.trace.opening_swings, 2);
            assert_eq!(run.i, 2);
        }
    }

    #[test]
    fn opening_stance_expires_and_rejects_changed_terrain_or_ownership() {
        let (r, mut sim) = fixture((0,1));
        let mut run = launch(&sim);
        let plug = r.p(1,0,0);
        let src = r.p(2,0,0);
        sim.pos = r.p(2,1,-1).bottom_center();
        sim.world.set(plug, "dirt");
        sim.world.set(src, "water");
        run.water = Some(src);
        let act = Act::Remove(plug);
        let mut s = snapshot(&sim);
        assert!(!run.opening_stance(&s, &sim.world, act));
        run.owned = Some(plug);
        assert!(run.opening_stance(&s, &sim.world, act));
        sim.world.set(s.feet().down(), "lava");
        assert!(!run.opening_stance(&s, &sim.world, act));
        sim.world.set(s.feet().down(), "stone");
        sim.world.set(src, "air");
        assert!(!run.opening_stance(&s, &sim.world, act));
        sim.world.set(src, "water");
        s.tick = run.progress + 12;
        assert!(!run.opening_stance(&s, &sim.world, act));
    }

    #[test]
    fn every_edge_click_has_a_visible_support_in_all_four_rotations() {
        for dir in DIR {
            let (r, mut sim) = fixture(dir);
            let mut casts = 0;
            for (stand, act) in program(r, "dirt") {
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
