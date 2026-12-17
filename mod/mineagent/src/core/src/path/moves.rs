//! Movement generation: from a feet position, every reachable neighbour with its cost in ticks,
//! the blocks that must be broken first and the block that must be placed.

use super::cost::{self, INF};
use crate::blocks::{BlockInfo, BlockView, Fluid};
use crate::geom::BlockPos;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveKind {
    Traverse,
    Diagonal,
    Ascend,
    Descend,
    Fall,
    Downward,
    Pillar,
    Bridge,
    Parkour,
    Swim,
    Climb,
}

impl MoveKind {
    pub fn name(self) -> &'static str {
        match self {
            MoveKind::Traverse => "traverse",
            MoveKind::Diagonal => "diagonal",
            MoveKind::Ascend => "ascend",
            MoveKind::Descend => "descend",
            MoveKind::Fall => "fall",
            MoveKind::Downward => "downward",
            MoveKind::Pillar => "pillar",
            MoveKind::Bridge => "bridge",
            MoveKind::Parkour => "parkour",
            MoveKind::Swim => "swim",
            MoveKind::Climb => "climb",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub from: BlockPos,
    pub to: BlockPos,
    pub kind: MoveKind,
    pub cost: f64,
    /// Blocks to break before (or while) moving, in order.
    pub breaks: Vec<BlockPos>,
    /// A block to place (scaffold) to make the move possible.
    pub place: Option<BlockPos>,
    /// Sprinting is worthwhile for this move.
    pub sprint: bool,
}

/// Region (inclusive corners) the planner must never break or place in (another worker's area,
/// a protected build...).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub min: BlockPos,
    pub max: BlockPos,
}

impl Region {
    pub fn new(a: BlockPos, b: BlockPos) -> Self {
        Region {
            min: BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            max: BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        }
    }
    pub fn contains(&self, p: BlockPos) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y && p.z >= self.min.z && p.z <= self.max.z
    }
}

#[derive(Clone)]
pub struct PathContext<'a> {
    pub world: &'a dyn BlockView,
    pub allow_break: bool,
    pub allow_place: bool,
    pub allow_parkour: bool,
    pub surface_parkour: bool,
    pub allow_sprint: bool,
    pub allow_water: bool,
    /// Highest fall onto solid ground (3 is damage-free).
    pub max_fall: i32,
    /// Highest fall into water.
    pub max_fall_water: i32,
    /// Scaffold blocks carried; 0 disables placement moves.
    pub throwaway: u32,
    /// Ticks to break a block with the best carried tool (None = cannot).
    pub break_ticks: &'a dyn Fn(&BlockInfo) -> Option<f64>,
    pub no_break: Vec<Region>,
    /// Extra ticks for a node next to lava or fire.
    pub hazard_penalty: f64,
    /// A block the move into the current node placed: solid for this expansion.
    pub virtual_solid: std::cell::Cell<Option<BlockPos>>,
}

impl<'a> PathContext<'a> {
    pub fn new(world: &'a dyn BlockView, break_ticks: &'a dyn Fn(&BlockInfo) -> Option<f64>) -> Self {
        PathContext {
            world,
            allow_break: true,
            allow_place: true,
            allow_parkour: true,
            surface_parkour: false,
            allow_sprint: true,
            allow_water: true,
            max_fall: 3,
            max_fall_water: 23,
            throwaway: 64,
            break_ticks,
            no_break: Vec::new(),
            hazard_penalty: 40.0,
            virtual_solid: std::cell::Cell::new(None),
        }
    }

    fn get(&self, p: BlockPos) -> Option<BlockInfo> {
        if self.virtual_solid.get() == Some(p) {
            return Some(crate::blocks::classify("minecraft:cobblestone"));
        }
        if p.y < self.world.min_y() || p.y >= self.world.max_y() {
            return if p.y < self.world.min_y() { None } else { Some(BlockInfo::air()) };
        }
        self.world.block(p)
    }

    /// The body may be in this cell: air-like, or water when swimming is allowed.
    pub fn occupiable(&self, p: BlockPos) -> bool {
        match self.get(p) {
            Some(b) => b.passable() && (self.allow_water || !b.is_water()),
            None => false,
        }
    }

    pub fn standable(&self, p: BlockPos) -> bool {
        self.get(p).is_some_and(|b| b.standable() && b.collision <= 1.0)
    }

    fn tower_base(&self, p: BlockPos) -> bool {
        self.get(p).is_some_and(|b| b.collision == 1.0 && b.standable() && !b.avoid_break
            && !matches!(b.id.as_str(), "ice" | "blue_ice" | "packed_ice" | "slime_block"))
    }

    fn is_water(&self, p: BlockPos) -> bool {
        self.get(p).is_some_and(|b| b.is_water())
    }

    fn climbable(&self, p: BlockPos) -> bool {
        self.get(p).is_some_and(|b| b.climbable)
    }

    /// Ticks to make `p` occupiable: 0 if it already is, the break time if it may be mined,
    /// INF otherwise. Refuses breaks that would release lava/water into the path or drop a
    /// falling column on the player.
    pub fn clear_cost(&self, p: BlockPos) -> f64 {
        self.cut_cost(p, false)
    }

    fn cut_cost(&self, p: BlockPos, sand_removed_first: bool) -> f64 {
        let Some(b) = self.get(p) else { return INF };
        if b.passable() && (self.allow_water || !b.is_water()) {
            return 0.0;
        }
        if b.dangerous || !self.allow_break || !b.breakable() || self.no_break.iter().any(|r| r.contains(p)) {
            return INF;
        }
        // Liquid next to the cell would flow in once it is opened.
        for n in [p.up(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)] {
            match self.get(n) {
                Some(nb) if nb.is_lava() => return INF,
                Some(nb) if nb.is_water() && !self.allow_water => return INF,
                None => return INF,
                _ => {}
            }
        }
        // No move may rely on clearing an unstable column blindly.
        // Clearing the upper block first is still allowed.
        if !sand_removed_first && self.get(p.up()).is_some_and(|b| b.falls) { return INF; }
        let Some(ticks) = (self.break_ticks)(&b) else { return INF };
        ticks + cost::BREAK_ADDITIONAL
    }

    fn hazard(&self, p: BlockPos) -> f64 {
        let mut c = 0.0;
        for n in [p.down(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1), p.up().up()] {
            if self.get(n).is_some_and(|b| b.dangerous || b.unsafe_floor) {
                c += self.hazard_penalty;
            }
        }
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            if self.get(p.offset(dx,1,dz)).is_some_and(|b| b.is_lava() || b.id == "cactus") {
                c += self.hazard_penalty;
            }
        }
        c
    }

    /// Can a scaffold block be placed at `p` (replaceable, with a solid neighbour to click)?
    pub fn placeable(&self, p: BlockPos) -> bool {
        if !self.allow_place || self.throwaway == 0 || self.no_break.iter().any(|r| r.contains(p)) {
            return false;
        }
        let Some(b) = self.get(p) else { return false };
        if !(b.collision <= 0.0 && !b.is_lava() && !b.dangerous && (self.allow_water || !b.is_water())) {
            return false;
        }
        [p.down(), p.up(), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)]
            .iter()
            .any(|n| self.get(*n).is_some_and(|nb| nb.full()))
    }

    fn walk_cost(&self, from: BlockPos, to: BlockPos) -> (f64, bool) {
        if self.is_water(from) || self.is_water(to) || self.is_water(to.up()) {
            (cost::WALK_IN_WATER, false)
        } else if self.get(to.down()).is_some_and(|b| b.id == "soul_sand" || b.id.contains("honey")) {
            (cost::WALK_ONE_BLOCK * 2.0, false)
        } else if self.allow_sprint {
            (cost::SPRINT_ONE_BLOCK, true)
        } else {
            (cost::WALK_ONE_BLOCK, false)
        }
    }

    /// Supported here: on a standable floor, in water, or on a climbable.
    pub fn supported(&self, p: BlockPos) -> bool {
        self.standable(p.down()) || self.is_water(p) || self.climbable(p) || self.is_water(p.down())
    }

    /// Every move out of `p`; `placed` is the scaffold the move into `p` put down.
    pub fn neighbours_after(&self, p: BlockPos, placed: Option<BlockPos>, out: &mut Vec<Move>) {
        self.virtual_solid.set(placed);
        self.neighbours(p, out);
        self.virtual_solid.set(None);
    }

    pub fn neighbours(&self, p: BlockPos, out: &mut Vec<Move>) {
        out.clear();
        let in_water = self.is_water(p);
        let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        for (dx, dz) in dirs {
            let n = p.offset(dx, 0, dz);
            self.traverse_family(p, n, in_water, out);
            self.ascend(p, n.up(), out);
            if self.allow_parkour && !in_water {
                self.parkour(p, dx, dz, out);
            }
        }
        for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            self.diagonal(p, dx, dz, out);
        }
        self.vertical(p, in_water, out);
    }

    fn push(&self, out: &mut Vec<Move>, mut m: Move) {
        if self.surface_parkour && m.kind == MoveKind::Parkour && !super::surface::clear(self.world, &m, self.max_fall) {
            return;
        }
        if m.cost < INF {
            m.cost += self.hazard(m.to);
            out.push(m);
        }
    }

    fn traverse_family(&self, p: BlockPos, n: BlockPos, in_water: bool, out: &mut Vec<Move>) {
        let clear = self.clear_cost(n) + self.clear_cost(n.up());
        if clear >= INF {
            return;
        }
        let mut breaks = Vec::new();
        for c in [n.up(), n] {
            if self.clear_cost(c) > 0.0 {
                breaks.push(c);
            }
        }
        let (walk, sprint) = self.walk_cost(p, n);
        // Cut the adjacent step before leaving the old support. Unlike
        // mining straight down, this leaves a walkable return staircase.
        if self.allow_break && !in_water && self.max_fall >= 1
            && self.standable(n.down()) && self.standable(n.down().down())
        {
            let step = self.clear_cost(n.down());
            if step < INF && step > 0.0 {
                let mut cuts = breaks.clone();
                cuts.push(n.down());
                self.push(out, Move {
                    from: p, to: n.down(), kind: MoveKind::Descend,
                    cost: walk + clear + step + cost::fall_ticks(1.0),
                    breaks: cuts, place: None, sprint: false,
                });
            }
        }
        if self.standable(n.down()) || self.is_water(n) || self.climbable(n) {
            let kind = if in_water || self.is_water(n) { MoveKind::Swim } else { MoveKind::Traverse };
            self.push(out, Move { from: p, to: n, kind, cost: walk + clear, breaks, place: None, sprint: sprint && clear == 0.0 });
            return;
        }
        // No floor: fall, or bridge.
        if breaks.is_empty() {
            let mut landed = None;
            let mut y = n.y - 1;
            let limit = self.max_fall.max(self.max_fall_water);
            while n.y - y <= limit {
                let c = BlockPos::new(n.x, y, n.z);
                match self.get(c) {
                    None => break,
                    Some(b) if b.is_water() => {
                        if self.allow_water && b.passable() && n.y - y <= self.max_fall_water {
                            landed = Some((c, true));
                        }
                        break;
                    }
                    Some(b) if b.passable() => {
                        if self.standable(c.down()) {
                            // The extra depth is for missed jumps with a verified exit only.
                            if n.y - c.y <= self.max_fall && (!self.surface_parkour || n.y - c.y <= 1) {
                                landed = Some((c, false));
                            }
                            break;
                        }
                        y -= 1;
                    }
                    Some(_) => break,
                }
            }
            if let Some((to, _water)) = landed {
                let h = (n.y - to.y) as f64;
                let kind = if h <= 1.0 { MoveKind::Descend } else { MoveKind::Fall };
                self.push(out, Move {
                    from: p,
                    to,
                    kind,
                    cost: cost::WALK_ONE_BLOCK * 0.8 + cost::fall_ticks(h) + if h > 3.0 { 2.0 * h } else { 0.0 },
                    breaks: Vec::new(),
                    place: None,
                    sprint: false,
                });
            }
        }
        if !in_water && self.standable(p.down()) && self.placeable(n.down()) {
            self.push(out, Move {
                from: p,
                to: n,
                kind: MoveKind::Bridge,
                cost: cost::SNEAK_ONE_BLOCK + cost::PLACE_ONE_BLOCK + clear,
                breaks,
                place: Some(n.down()),
                sprint: false,
            });
        }
    }

    fn ascend(&self, p: BlockPos, to: BlockPos, out: &mut Vec<Move>) {
        if !(self.standable(p.down()) || self.is_water(p) || self.climbable(p)) {
            return;
        }
        let floor = to.down();
        let head_room = self.clear_cost(p.up().up());
        let clear = head_room + self.clear_cost(to) + self.clear_cost(to.up());
        if clear >= INF {
            return;
        }
        // Near a wall, particularly while sneaking, the lower block hides
        // the upper block's center. Clear the eye-level wall before looking
        // up through it. clear_cost already rejected any falling column.
        let mut breaks: Vec<BlockPos> = [p.up().up(), to, to.up()].into_iter().filter(|c| self.clear_cost(*c) > 0.0).collect();
        let mut place = None;
        let mut extra = 0.0;
        if !self.standable(floor) {
            // The floor of the step is the neighbour at our feet level; it must be solid or placed.
            match self.get(floor) {
                Some(b) if b.collision > 1.0 => return, // fences/walls can't be stepped onto
                _ => {}
            }
            if self.placeable(floor) {
                place = Some(floor);
                extra = cost::PLACE_ONE_BLOCK;
            } else {
                return;
            }
        }
        breaks.dedup();
        let (walk, _) = self.walk_cost(p, to);
        self.push(out, Move {
            from: p,
            to,
            kind: MoveKind::Ascend,
            cost: walk + cost::jump_one_block() + clear + extra,
            breaks,
            place,
            sprint: false,
        });
    }

    fn diagonal(&self, p: BlockPos, dx: i32, dz: i32, out: &mut Vec<Move>) {
        let to = p.offset(dx, 0, dz);
        let (a, b) = (p.offset(dx, 0, 0), p.offset(0, 0, dz));
        let side_clear = |c: BlockPos| self.occupiable(c) && self.occupiable(c.up());
        if !(self.occupiable(to) && self.occupiable(to.up()) && side_clear(a) && side_clear(b)) {
            return;
        }
        if !(self.standable(to.down()) || self.is_water(to)) {
            return;
        }
        let (walk, sprint) = self.walk_cost(p, to);
        self.push(out, Move {
            from: p,
            to,
            kind: if self.is_water(to) { MoveKind::Swim } else { MoveKind::Diagonal },
            cost: walk * std::f64::consts::SQRT_2,
            breaks: Vec::new(),
            place: None,
            sprint,
        });
    }

    fn parkour(&self, p: BlockPos, dx: i32, dz: i32, out: &mut Vec<Move>) {
        if !self.standable(p.down()) || !self.occupiable(p.up().up()) || !self.occupiable(p.up().up().up()) {
            return;
        }
        let first = p.offset(dx, 0, dz);
        // Only a gap starts a jump: the next floor must be missing and not water.
        if self.standable(first.down()) || self.is_water(first.down()) || self.is_water(first) {
            return;
        }
        let max = if self.allow_sprint { 4 } else { 2 };
        for k in 1..=max {
            let c = p.offset(dx * k, 0, dz * k);
            // Ascending parkour lands on a solid block. Check it before
            // testing body clearance at the original Y.
            if k == 2 && self.allow_sprint && self.standable(c)
                && (1..=3).all(|h| self.occupiable(c.offset(0, h, 0)))
            {
                self.push(out, Move {
                    from: p, to: c.up(), kind: MoveKind::Parkour,
                    cost: cost::SPRINT_ONE_BLOCK * 2.0 + cost::jump_one_block() * 2.0 + 4.0,
                    breaks: Vec::new(), place: None, sprint: true,
                });
                return;
            }
            if !(0..=3).all(|h| self.occupiable(c.offset(0,h,0))) {
                return;
            }
            // Lava, unknown terrain and hazards are not safe missed jumps.
            if self.get(c.down()).is_none_or(|b| b.dangerous || b.unsafe_floor) {
                return;
            }
            if k >= 2 && self.standable(c.down()) {
                let sprint = k == 4;
                self.push(out, Move {
                    from: p,
                    to: c,
                    kind: MoveKind::Parkour,
                    cost: cost::SPRINT_ONE_BLOCK * k as f64 + cost::jump_one_block() + if sprint { 5.0 } else { 2.0 },
                    breaks: Vec::new(),
                    place: None,
                    sprint: self.allow_sprint,
                });
                return;
            }
        }
    }

    // Pinned dune stairs list every cut from the exposed top down. The
    // executor attacks only the first uncleared cell, then revalidates
    // before each swing. Never relax the cost of that first cut or of
    // any terrain edit considered by the route planner.
    fn ordered_sand_stair(&self, m: &Move) -> bool {
        if m.kind != MoveKind::Descend || m.from.y != m.to.y + 1
            || m.from.x.abs_diff(m.to.x) + m.from.z.abs_diff(m.to.z) != 1
            || !(2..=7).contains(&m.breaks.len()) || m.place.is_some() || self.allow_water
            || !crate::forage::supported(self.world, m.to.down()) || !crate::forage::safe(self.world, m.from)
        {
            return false;
        }
        let mut sand_above = false;
        let mut pending = false;
        for (i, &p) in m.breaks.iter().enumerate() {
            if p != m.to.offset(0, (m.breaks.len() - 1 - i) as i32, 0) { return false; }
            let Some(b) = self.get(p) else { return false; };
            if b.is_air() {
                if pending { return false; }
                continue;
            }
            if !matches!(b.id.as_str(), "sand" | "red_sand" | "sandstone" | "red_sandstone")
                || b.avoid_break || self.cut_cost(p, sand_above) >= INF
            { return false; }
            pending = true;
            sand_above = matches!(b.id.as_str(), "sand" | "red_sand");
        }
        true
    }

    /// Recheck the swept cells of the next move against current world data.
    /// Newly appeared blocks must trigger a new plan, never an implicit dig.
    pub(super) fn valid_step(&self, m: &Move) -> bool {
        let sand_stair = m.kind == MoveKind::Descend && m.breaks.len() >= 2
            && (m.breaks.len() > 3 || m.breaks.iter().any(|&p| self.get(p).is_some_and(|b| b.falls)));
        if sand_stair && !self.ordered_sand_stair(m) { return false; }
        let clear = |p| self.occupiable(p) || (m.breaks.contains(&p) && (sand_stair || self.clear_cost(p) < INF));
        let supports = |p| self.standable(p) || (m.place == Some(p) && self.placeable(p));
        if !clear(m.to) || !clear(m.to.up()) { return false; }
        let floor = m.to.down();
        let dx = m.to.x - m.from.x;
        let dz = m.to.z - m.from.z;
        if dx != 0 && dz != 0 {
            for side in [m.from.offset(dx, 0, 0), m.from.offset(0, 0, dz)] {
                if !self.occupiable(side) || !self.occupiable(side.up()) { return false; }
            }
        }
        match m.kind {
            MoveKind::Fall | MoveKind::Descend => {
                let drop = m.from.y - m.to.y;
                let landing = self.allow_water && self.is_water(m.to) && drop <= self.max_fall_water
                    || self.standable(floor) && drop <= self.max_fall && (!self.surface_parkour || drop <= 1);
                landing && (m.to.y + 2..=m.from.y + 1)
                    .all(|y| clear(BlockPos::new(m.to.x, y, m.to.z)))
            }
            MoveKind::Parkour => {
                if self.surface_parkour && (!self.allow_parkour || !super::surface::clear(self.world, m, self.max_fall)) {
                    return false;
                }
                if !self.standable(m.from.down()) || !self.standable(floor) || (m.sprint && !self.allow_sprint) { return false; }
                (0..=dx.abs().max(dz.abs())).all(|k| {
                    let c = m.from.offset(k * dx.signum(), 0, k * dz.signum());
                    let start = if c == floor {1} else {0};
                    (start..=3).all(|h| self.occupiable(c.offset(0,h,0)))
                        && self.get(c.down()).is_some_and(|b| !b.dangerous && !b.unsafe_floor)
                })
            }
            MoveKind::Ascend => clear(m.from.up().up()) && supports(floor),
            MoveKind::Bridge => self.standable(m.from.down()) && supports(floor),
            MoveKind::Pillar => self.tower_base(m.from.down()) && supports(floor),
            MoveKind::Downward => self.max_fall >= 1 && (self.standable(floor) || self.allow_water && self.is_water(floor)),
            MoveKind::Swim => self.supported(m.to) || self.is_water(m.from),
            MoveKind::Climb => self.climbable(m.to) && (m.to.y < m.from.y || self.climbable(m.from)),
            _ => self.standable(floor) || self.climbable(m.to),
        }
    }

    fn vertical(&self, p: BlockPos, in_water: bool, out: &mut Vec<Move>) {
        let up = p.up();
        let head = up.up();
        // Swim or climb up.
        if (in_water || self.climbable(p) && self.climbable(up)) && self.occupiable(up) {
            let c = self.clear_cost(head);
            if c < INF {
                self.push(out, Move {
                    from: p,
                    to: up,
                    kind: if in_water { MoveKind::Swim } else { MoveKind::Climb },
                    cost: if in_water { cost::WALK_IN_WATER } else { cost::LADDER_UP_ONE } + c.min(INF - 1.0),
                    breaks: if c > 0.0 && c < INF { vec![head] } else { Vec::new() },
                    place: None,
                    sprint: false,
                });
            }
        } else if !self.climbable(p) && self.tower_base(p.down()) && self.placeable(p) {
            // Pillar: jump and place under ourselves.
            let c = self.clear_cost(head);
            if c < INF {
                self.push(out, Move {
                    from: p,
                    to: up,
                    kind: MoveKind::Pillar,
                    cost: cost::jump_one_block() + cost::PLACE_ONE_BLOCK + c + 2.0,
                    breaks: if c > 0.0 { vec![head] } else { Vec::new() },
                    place: Some(p),
                    sprint: false,
                });
            }
        }
        let down = p.down();
        // Swim or climb down.
        if (in_water && self.occupiable(down)) || self.climbable(down) {
            self.push(out, Move {
                from: p,
                to: down,
                kind: if in_water { MoveKind::Swim } else { MoveKind::Climb },
                cost: if in_water { cost::WALK_IN_WATER } else { cost::LADDER_DOWN_ONE },
                breaks: Vec::new(),
                place: None,
                sprint: false,
            });
        } else if self.max_fall >= 1 && !in_water && self.get(down).is_some_and(|b| b.breakable() && !b.passable()) {
            // Mine straight down onto the block below it (or into water).
            let below = down.down();
            if self.standable(below) || self.allow_water && self.is_water(below) {
                let c = self.clear_cost(down);
                self.push(out, Move {
                    from: p,
                    to: down,
                    kind: MoveKind::Downward,
                    cost: c + cost::fall_ticks(1.0),
                    breaks: vec![down],
                    place: None,
                    sprint: false,
                });
            }
        }
    }

    pub fn fluid_at(&self, p: BlockPos) -> Fluid {
        self.get(p).map(|b| b.fluid).unwrap_or(Fluid::None)
    }
}

#[cfg(test)]
mod sand_stair_tests {
    use super::*;
    use crate::sim::GridWorld;

    #[test]
    fn only_a_supported_top_down_sand_cut_can_precede_a_descent() {
        let mut w = GridWorld::flat();
        let from = BlockPos::new(0,64,0);
        let to = from.offset(1,-1,0);
        let mut m = Move { from, to, kind: MoveKind::Descend, cost: 1., place: None,
            sprint: false, breaks: vec![to.up(), to] };
        let valid = |w: &GridWorld, m: &Move, protected: bool| {
            let mut ctx = PathContext::new(w, &|_| Some(1.));
            ctx.allow_water = false;
            if protected { ctx.no_break.push(Region::new(to, to)); }
            ctx.valid_step(m)
        };
        for h in [1, 6] {
            m.breaks = (0..=h).rev().map(|y|to.offset(0,y,0)).collect();
            for &p in &m.breaks {
                w.set(p, if p.y <= to.y + h - 4 { "sandstone" } else { "sand" });
            }
            let top = m.breaks[0];
            assert_eq!(PathContext::new(&w,&|_| Some(1.)).clear_cost(top.down()), INF);
            assert!(!valid(&w,&m,true));
            m.breaks.reverse();
            assert!(!valid(&w,&m,false));
            m.breaks.reverse();
            for (p,id) in [(top.up(),"sand"),(to.offset(0,0,1),"water"),(to.down(),"air")] {
                let mut changed = w.clone();
                changed.set(p,id);
                assert!(!valid(&changed,&m,false));
            }
            for &p in &m.breaks {
                assert!(valid(&w,&m,false));
                assert!(!w.block(p.up()).unwrap().falls);
                w.set(p,"air");
            }
            assert!(valid(&w,&m,false));
        }
    }
}
