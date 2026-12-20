//! A bank is only a hint. Prefer a verified, reversible approach to a
//! local seam when the pinned gather cannot yet reach the gravel.
use super::*;
use path::{Move, MoveKind, cost};
use std::collections::{HashMap, VecDeque};

fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.fluid == Fluid::None && !b.dangerous && !b.unsafe_floor && !b.climbable)
}

fn solid(w: &dyn BlockView, p: BlockPos) -> bool {
    dry(w, p)
        && w.block(p)
            .is_some_and(|b| b.full() && b.standable() && !b.falls && !b.id.ends_with("_leaves"))
}

fn landing(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    solid(w, p.down())
        && !near_threat(s, p.center())
        // A dry leaf layer can cover the entire approach to a seam.
        // Walking across it never authorizes clearing it or digging its
        // support. Keep overhead clearance and each actual cut strict.
        && w.block(p).is_some_and(|b| b.is_air() || b.id == "leaf_litter"
            && b.passable() && !b.unsafe_floor && !b.dangerous && b.fluid == Fluid::None)
        && w.block(p.up()).is_some_and(|b| b.is_air())
}

fn seam(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    if !w
        .block(p)
        .is_some_and(|b| b.id == "gravel" && b.breakable() && !b.avoid_break)
        || near_threat(s, p.center())
        || !dry(w, p)
        || !dry(w, p.up())
        || !w.block(p.up()).is_some_and(|b| !b.falls)
        || !SIDES.into_iter().all(|(x, z)| dry(w, p.offset(x, 0, z)))
    {
        return false;
    }
    let mut q = p.down();
    for _ in 0..=12 {
        if solid(w, q) {
            return true;
        }
        if !dry(w, q)
            || !w
                .block(q)
                .is_some_and(|b| b.id == "gravel" && b.full() && b.standable())
        {
            return false;
        }
        q = q.down();
    }
    false
}

// Approach from the side whether the exposed gravel is one layer or
// several. seam proves support through every layer. After the cut the
// drop is one step down with room for a dry jump back to the lip.
pub(super) fn cap_lip(s: &Snapshot, w: &dyn BlockView, p: BlockPos, q: BlockPos) -> bool {
    if q.y != p.y + 1
        || q.dist_sqr(p) != 2
        || !landing(s, w, q)
        || !seam(s, w, p)
        || ![p.up(), p.up().up(), q.up().up()]
            .into_iter()
            .all(|r| w.block(r).is_some_and(|b| b.is_air()))
        || !SIDES.into_iter().all(|(x, z)| dry(w, p.offset(x, 1, z)))
    {
        return false;
    }
    let eye = q.bottom_center().add(s.eye().sub(s.pos));
    interact::exposed_hit(w, eye, p).is_some_and(|hit| eye.distance(hit) <= s.block_reach)
}

// Each tread leaves three cells of clearance to jump back to the
// preceding one. The previous tread's support is never a mining target.
fn descent(s: &Snapshot, w: &dyn BlockView, from: BlockPos, dx: i32, dz: i32) -> Option<Move> {
    let to = from.offset(dx, -1, dz);
    if !solid(w, to.down()) || near_threat(s, to.center()) {
        return None;
    }
    let mut breaks = Vec::new();
    let mut cost = cost::WALK_ONE_BLOCK + cost::fall_ticks(1.);
    for p in [to.up().up(), to.up(), to] {
        let b = w.block(p)?;
        if !dry(w, p) || !SIDES.into_iter().all(|(x, z)| dry(w, p.offset(x, 0, z))) {
            return None;
        }
        if b.is_air() {
            continue;
        }
        if !b.breakable() || b.avoid_break || !solid(w, p) {
            return None;
        }
        match b.id.as_str() {
            "dirt" | "grass_block" | "coarse_dirt" | "podzol" => {}
            "stone" | "andesite" | "diorite" | "granite" | "tuff" | "deepslate" => {
                let pick = s.item(inventory::best_tool_for(s, &b)?)?;
                if !pick.short().ends_with("_pickaxe")
                    || pick.durability_left().is_some_and(|n| n <= 3)
                {
                    return None;
                }
            }
            _ => return None,
        }
        cost += inventory::best_break_ticks(s, &b)?;
        breaks.push(p);
    }
    let roof = to.offset(0, 3, 0);
    if !dry(w, roof) || w.block(roof)?.falls {
        return None;
    }
    Some(Move {
        kind: MoveKind::Descend,
        from,
        to,
        cost,
        breaks,
        place: None,
        sprint: false,
    })
}

// A seam below four soil layers is still in the six-block survey,
// but the entrance of every straight five-step stair lies outside it.
// Prove a compact, non-crossing descent from the current stance. Only
// the first step is issued. The next decision gets fresh observations.
fn turning_stair(
    forage: &Forage, s: &Snapshot, w: &dyn BlockView, target: BlockPos, path: &mut Vec<BlockPos>,
    remaining: &mut usize, cost: f64,
) -> Option<Move> {
    let from = *path.last()?;
    let depth = from.y - target.y;
    if !(1..=5).contains(&depth) || *remaining == 0 {
        return None;
    }
    let mut sides = SIDES;
    sides.sort_by_key(|&(x,z)| from.offset(x,-1,z).dist_sqr(target));
    for (x,z) in sides {
        let to = from.offset(x,-1,z);
        let horizontal = (to.x-target.x).abs() + (to.z-target.z).abs();
        // Finish at an adjacent face. Never stand above the seam,
        // undermine a prior stair, or move out of the gather radius.
        if horizontal == 0 || horizontal > depth || (depth-horizontal)%2 != 0
            || to.dist_sqr(target) > 36
            || path.iter().any(|p| p.x == to.x && p.z == to.z)
        { continue; }
        *remaining = remaining.checked_sub(1)?;
        let Some(m) = descent(s,w,from,x,z) else { continue };
        // At most 15 natural cuts, including headroom for the climb
        // back up. No air jumps, placements or exposed drop shafts.
        if m.breaks.is_empty() || cost + m.cost > 300.
            || forage.cuts_return(s,&m)
        { continue; }
        if depth == 1 {
            return Some(m);
        }
        path.push(to);
        let proved = turning_stair(forage,s,w,target,path,remaining,cost+m.cost).is_some();
        path.pop();
        if proved { return Some(m); }
    }
    None
}

impl Forage {
    fn cuts_return(&self, s: &Snapshot, m: &Move) -> bool {
        self.surveys.iter().rev().take(6)
            .any(|q| q.y > s.feet().y && m.breaks.contains(&q.down()))
    }

    pub(crate) fn gravel_step_valid(
        s: &Snapshot,
        w: &dyn BlockView,
        m: &Move,
        p: BlockPos,
    ) -> bool {
        let (dx, dz) = (m.to.x - m.from.x, m.to.z - m.from.z);
        SIDES.contains(&(dx, dz))
            && solid(w, m.from.down())
            && seam(s, w, p)
            && descent(s, w, m.from, dx, dz).is_some_and(|checked| {
                checked.to == m.to && checked.breaks.iter().all(|q| m.breaks.contains(q))
            })
    }

    // The gather rejects a falling support below our feet. A change in
    // elevation can expose its top from a stable lip or a side face under
    // a solid roof. Prove both walks before spending a single terrain edit.
    fn gravel_face_walk(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        sources: &[(i32, BlockPos)],
    ) -> Option<(BlockPos, Vec<Move>)> {
        let origin = s.feet();
        let mut stands = Vec::new();
        let mut targets = HashMap::new();
        for &(_, p) in sources.iter().take(32) {
            for (dx, dz) in SIDES {
                for q in [p.offset(dx, 0, dz), p.offset(dx, 1, dz)] {
                    if q == origin || self.avoided(q) || self.surveys.contains(&q)
                        || targets.contains_key(&q) || !landing(s, w, q)
                    {
                        continue;
                    }
                    if q.y == p.y {
                        let eye = q.bottom_center().add(s.eye().sub(s.pos));
                        if !interact::exposed_hit(w, eye, p)
                            .is_some_and(|hit| eye.distance(hit) <= s.block_reach)
                        {
                            continue;
                        }
                    } else if !cap_lip(s, w, p, q) {
                        continue;
                    }
                    stands.push(Goal::Block(q));
                    targets.insert(q, p);
                }
            }
        }
        if stands.is_empty() { return None; }
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let route = |from, goal: Goal| {
            let plan = path::plan(&ctx, from, &goal, 128);
            let end = plan.end()?;
            (goal.is_in_goal(end) && plan.complete && plan.moves.len() <= 8
                && plan.moves.iter().all(|m| m.place.is_none() && m.breaks.is_empty()
                    && m.to.y.abs_diff(m.from.y) <= 1 && m.to.y.abs_diff(origin.y) <= 4
                    && landing(s, w, m.to)
                    && matches!(m.kind, MoveKind::Traverse | MoveKind::Diagonal
                        | MoveKind::Ascend | MoveKind::Descend)))
                .then_some((end, plan.moves))
        };
        let (end, moves) = route(origin, Goal::Any(stands))?;
        route(end, Goal::Block(origin))?;
        Some((*targets.get(&end)?, moves))
    }

    // An optional diversion from a blind mining trip cannot justify a
    // staircase. Consider visible banks only and prove the return as well.
    pub(crate) fn ignition_bank(
        &self, s: &Snapshot, world: &dyn BlockView, banks: &[Json],
    ) -> Option<(BlockPos, Vec<Move>)> {
        let view = frontier::View::new(world);
        let w = &view;
        let f = s.feet();
        if !landing(s, w, f) { return None; }
        let mut sources = Vec::new();
        for bank in banks.iter().take(32) {
            let [x, y, z] = bank.as_array()?.as_slice() else { return None };
            let p = BlockPos::new(
                i32::try_from(x.as_i64()?).ok()?,
                i32::try_from(y.as_i64()?).ok()?,
                i32::try_from(z.as_i64()?).ok()?,
            );
            if f.dist_sqr(p) > 36 || !seam(s, w, p) { continue; }
            if crate::clear_area::visible_target(w, s.eye(), p)
                || (s.eye().y > p.y as f64 + 1.
                    && w.block(p.up()).is_some_and(|b| b.is_air())
                    && line_of_sight(w, s.eye(), p.up().bottom_center()))
            {
                sources.push((f.y - p.y, p));
            }
        }
        self.gravel_face_walk(s, w, &sources)
    }

    // Approach on level ground or issue ONE checked cut. Recompute from
    // observed terrain at the next handoff, including the final gather.
    pub(crate) fn shallow_gravel(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<(BlockPos, Vec<Move>)> {
        let f = s.feet();
        if !s.integrated
            || !s.in_world
            || s.creative
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || !s.on_ground
            || s.vehicle.is_some()
            || s.in_lava
            || s.in_water
            || s.on_fire
            || s.hurt_time > 0
            || s.health < 14.
            || s.food < 12
            || !s.inventory.iter().take(36).any(Option::is_none)
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || s.count("gravel") > 0
            || s.count("flint") > 0
            || crate::speedcast::igniter(s).is_some()
            || near_threat(s, s.pos)
        {
            return None;
        }
        let view = frontier::View::new(w);
        let w = &view;
        // When spawning or walking onto the deposit, step onto a firm
        // neighbouring lip before the gather is allowed to touch the cap.
        if seam(s, w, f.down())
            && [f, f.up()]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| b.is_air()))
        {
            self.record_survey(s);
            self.observe_leg(s);
            for (dx, dz) in SIDES {
                let to = f.offset(dx, 0, dz);
                if landing(s, w, to)
                    && !self.avoided(to)
                    && w.block(to.up().up()).is_some_and(|b| b.is_air())
                {
                    self.issue_leg(f, to)?;
                    return Some((
                        f.down(),
                        vec![Move {
                            kind: MoveKind::Traverse,
                            from: f,
                            to,
                            cost: cost::WALK_ONE_BLOCK,
                            breaks: vec![],
                            place: None,
                            sprint: false,
                        }],
                    ));
                }
            }
            return None;
        }
        if !landing(s, w, f) {
            return None;
        }
        let mut sources = Vec::new();
        for depth in 1..=5 {
            for x in -5..=5 {
                for z in -5..=5 {
                    let p = f.offset(x, -depth, z);
                    if f.dist_sqr(p) <= 36 && seam(s, w, p) {
                        sources.push((depth, p));
                    }
                }
            }
        }
        if sources.is_empty() {
            return None;
        }
        self.record_survey(s);
        // Ordinary survey memory coalesces adjacent arrivals. Keep each
        // actual stair landing so replanning cannot cut an earlier riser.
        if self.surveys.back() != Some(&f) {
            self.surveys.push_back(f);
            if self.surveys.len() > 64 { self.surveys.pop_front(); }
        }
        self.observe_leg(s);
        // A bounded level flood gives an exact retreat from every possible
        // stair entrance without running a path search for every gravel tile.
        let mut queue = VecDeque::from([f]);
        let mut walks = HashMap::from([(f, Vec::<Move>::new())]);
        while let Some(from) = queue.pop_front() {
            if walks[&from].len() >= 6 {
                continue;
            }
            for (dx, dz) in SIDES {
                let to = from.offset(dx, 0, dz);
                if walks.contains_key(&to) || !landing(s, w, to) {
                    continue;
                }
                let mut moves = walks[&from].clone();
                moves.push(Move {
                    kind: MoveKind::Traverse,
                    from,
                    to,
                    cost: cost::WALK_ONE_BLOCK,
                    breaks: vec![],
                    place: None,
                    sprint: false,
                });
                walks.insert(to, moves);
                queue.push_back(to);
            }
        }
        // Prefer an existing lip to digging a staircase into the bank.
        // The level flood already proved a reversible, unedited walk.
        let mut shortest = None;
        for &(depth, p) in &sources {
            if depth != 1 {
                continue;
            }
            for (dx, dz) in SIDES {
                let q = p.offset(dx, 1, dz);
                let Some(walk) = walks.get(&q) else {
                    continue;
                };
                if !cap_lip(s, w, p, q) {
                    continue;
                }
                if walk.is_empty() {
                    return None;
                }
                if self.avoided(q) {
                    continue;
                }
                if shortest.is_none_or(|(n, _, _)| walk.len() < n) {
                    shortest = Some((walk.len(), p, q));
                }
            }
        }
        if let Some((_, p, q)) = shortest {
            self.issue_leg(f, q)?;
            return Some((p, walks.remove(&q)?));
        }
        if let Some((target, moves)) = self.gravel_face_walk(s, w, &sources) {
            self.issue_leg(f, moves.last()?.to)?;
            return Some((target, moves));
        }
        let mut best = None;
        for &(depth, p) in &sources {
            if depth > 4 { continue; }
            for (dx, dz) in SIDES {
                for (ax, az) in SIDES {
                    // Approaching from the target would mine the return riser.
                    if ax == -dx && az == -dz {
                        continue;
                    }
                    let end = p.offset(-ax, 0, -az);
                    let start = end.offset(-dx * depth, depth, -dz * depth);
                    if start.dist_sqr(p) > 36 {
                        continue;
                    }
                    let Some(walk) = walks.get(&start) else {
                        continue;
                    };
                    if start != f && (self.avoided(start) || self.surveys.contains(&start)) {
                        continue;
                    }
                    let mut score = walk.len() as f64 * 8.;
                    let mut from = start;
                    let mut first = None;
                    for _ in 0..depth {
                        let Some(m) = descent(s, w, from, dx, dz) else {
                            break;
                        };
                        if self.cuts_return(s,&m) { break; }
                        from = m.to;
                        score += m.cost;
                        first.get_or_insert(m);
                    }
                    if from != end
                        || score > 220.
                        || best.as_ref().is_some_and(|(prior, _, _)| score >= *prior)
                    {
                        continue;
                    }
                    let moves = if walk.is_empty() {
                        let m = first?;
                        if self.avoided(m.to) {
                            continue;
                        }
                        vec![m]
                    } else {
                        walk.clone()
                    };
                    best = Some((score, p, moves));
                }
            }
        }
        if best.is_none() && s.health >= 16. && s.food >= 14
            && s.damage_taken == 0. && s.inventory.iter().take(36).flatten().any(|it|
                it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|n| n > 16)
            )
            && w.block(f.up().up()).is_some_and(|b| b.is_air())
        {
            let mut budget = 96;
            sources.sort_by_key(|&(_,p)| f.dist_sqr(p));
            for (_,p) in sources.into_iter().take(16) {
                if !solid(w,p.down()) || ![p.up(),p.up().up()].into_iter().all(|q|
                    w.block(q).is_some_and(|b| !b.falls && b.fluid == Fluid::None && !b.dangerous))
                { continue; }
                if let Some(m) = turning_stair(self,s,w,p,&mut vec![f],&mut budget,0.)
                    && !self.avoided(m.to)
                {
                    self.issue_leg(f,m.to)?;
                    return Some((p,vec![m]));
                }
            }
        }
        let (_, p, moves) = best?;
        self.issue_leg(f, moves.last()?.to)?;
        Some((p, moves))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        progression,
        sim::{GridWorld, Sim},
    };

    fn fixture() -> (Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "minecraft:stone_pickaxe", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        (s, sim.world)
    }

    #[test]
    fn leaf_litter_on_a_hillside_does_not_hide_a_covered_gravel_seam() {
        for (dx,dz) in SIDES {
            let (mut s,mut w) = fixture();
            let f = s.feet();
            let at = |x:i32,y:i32,z:i32| f.offset(x*dx-z*dz,y,x*dz+z*dx);
            // Relative section of the wooded S25 slope. Exposed leaf
            // litter covers both the origin and the next level tread.
            let p = at(-2,-1,1);
            for z in [0,1] {
                w.set(at(0,-1,z),"grass_block");
                w.set(at(0,0,z),"leaf_litter[facing=north,segment_amount=3]");
                w.set(at(-1,-1,z),"dirt");
                w.set(at(-2,0,z),"dirt");
                w.set(at(-2,1,z),"dirt");
                w.set(at(-2,2,z),"grass_block");
            }
            w.set(at(-1,0,0),"dirt");
            w.set(at(-1,1,0),"grass_block");
            w.set(at(-1,0,1),"grass_block");
            w.set(at(0,0,-1),"short_grass");
            w.set(at(0,-1,2),"air");
            w.set(at(1,-1,0),"air");
            w.set(at(1,0,1),"oak_leaves");
            w.set(p,"gravel");
            w.set(p.down(),"gravel");
            let mut forage = Forage::default();
            let mut cuts = 0;
            for _ in 0..2 {
                let (target,moves) = forage.shallow_gravel(&s,&w).expect("dry approach");
                assert_eq!(target,p);
                for m in moves {
                    assert_eq!(m.from,s.feet());
                    if !m.breaks.is_empty() {
                        assert!(Forage::gravel_step_valid(&s,&w,&m,p));
                        let mut wet = w.clone();
                        wet.set(at(-3,-1,1),"water");
                        assert!(!Forage::gravel_step_valid(&s,&wet,&m,p));
                        for q in m.breaks {
                            assert_ne!(q,m.from.down());
                            assert_ne!(q,m.to.down());
                            assert!(matches!(w.block(q).unwrap().id.as_str(),"grass_block" | "dirt"));
                            w.set(q,"air");
                            cuts += 1;
                        }
                    }
                    s.pos = m.to.bottom_center();
                    s.tick += 10;
                }
                if cuts > 0 { break; }
            }
            assert!((2..=3).contains(&cuts));
            assert!(w.block(f).is_some_and(|b| b.id=="leaf_litter"));
            let args = Json::obj().with("goal","resource").with("item","flint")
                .with("pinnedGather",true).with("allowBreak",true);
            let plan = progression::plan(&s,&w,&EventStore::new("shore".into()),&args);
            assert_eq!(plan.get("next").unwrap().get("observedAt"),Some(&Json::from(p.arr())), "{plan}");
            for id in ["water","powder_snow","sweet_berry_bush","oak_leaves"] {
                w.set(f,id);
                assert!(!landing(&s,&w,f), "{id}");
            }
        }
    }

    #[test]
    fn rotated_stairs_reach_the_real_pinned_gather_without_cutting_any_support() {
        for (dx, dz) in SIDES {
            for below in [true, false] {
                let (mut s, mut w) = fixture();
                let f = s.feet();
                let p = if below {
                    f.offset(0, -3, 0)
                } else {
                    f.offset(4 * dx, -3, 4 * dz)
                };
                w.set(p, "gravel");
                let mut forage = Forage::default();
                let mut stairs = 0;
                for _ in 0..4 {
                    let (target, moves) = forage.shallow_gravel(&s, &w).expect("verified descent");
                    assert_eq!(target, p);
                    for m in moves {
                        assert_eq!(s.feet(), m.from);
                        if m.kind == MoveKind::Descend {
                            stairs += 1;
                            assert!(Forage::gravel_step_valid(&s, &w, &m, p));
                            for cut in m.breaks {
                                assert_ne!(cut, m.from.down());
                                assert_ne!(cut, m.to.down());
                                assert_ne!(cut, p);
                                w.set(cut, "air");
                            }
                            assert!(w.block(m.to.up().up()).unwrap().is_air());
                        } else {
                            assert!(m.breaks.is_empty() && m.kind == MoveKind::Traverse);
                        }
                        assert!(landing(&s, &w, m.to));
                        s.pos = m.to.bottom_center();
                        s.tick += 10;
                    }
                    if stairs == 3 {
                        break;
                    }
                }
                assert_eq!(stairs, 3);
                assert_eq!(s.feet().dist_sqr(p), 1);
                let args = Json::obj()
                    .with("goal", "resource")
                    .with("item", "flint")
                    .with("pinnedGather", true)
                    .with("allowBreak", true);
                let plan = progression::plan(&s, &w, &EventStore::new("seam".into()), &args);
                assert_eq!(
                    plan.get("next").unwrap().get("observedAt"),
                    Some(&Json::from(p.arr())),
                    "{plan}"
                );
            }
        }
    }

    #[test]
    fn dry_single_layer_shore_reaches_a_pinned_drop_without_cutting_a_stair() {
        for (dx,dz) in SIDES {
            let (mut s,mut w) = fixture();
            s.block_reach=4.5;
            let p=s.feet().offset(5*dx,-1,5*dz);
            let lip=p.offset(-dx,1,-dz);
            w.set(p,"gravel");
            w.set(p.down(),"stone");
            w.set(p.offset(2*dx,0,2*dz),"water");
            let (target,moves)=Forage::default().shallow_gravel(&s,&w).unwrap();
            assert_eq!(target,p);
            assert_eq!(moves.last().unwrap().to,lip);
            assert!(moves.iter().all(|m|m.kind==MoveKind::Traverse && m.breaks.is_empty()
                && m.place.is_none() && !m.sprint));
            s.pos=lip.bottom_center();
            let args=Json::obj().with("goal","resource").with("item","flint")
                .with("allowBreak",true).with("pinnedGather",true);
            let result=progression::plan(&s,&w,&EventStore::new("bank".into()),&args);
            assert_eq!(result.get("next").unwrap().get("observedAt"),Some(&Json::from(p.arr())),"{result}");
            for (cell,id) in [(p.up(),"water"),(p.down(),"sand"),(p.offset(dx,0,dz),"water"),
                (lip.up().up(),"stone"),(p.down(),"air")] {
                let mut bad=w.clone();
                bad.set(cell,id);
                assert!(!cap_lip(&s,&bad,p,lip),"{cell:?} {id}");
            }
            w.set(p,"air");
            assert!(landing(&s,&w,p) && landing(&s,&w,lip));
            assert!(w.block(p.up().up()).unwrap().is_air());
        }
    }

    #[test]
    fn near_and_distant_compact_beaches_reach_a_real_cap_gather_without_access_cuts() {
        for (dx, dz) in SIDES {
            for distance in [4, 16] {
                let (mut s, mut w) = fixture();
                s.block_reach = 4.5;
                let p = s.feet().offset(dx * distance, -1, dz * distance);
                for depth in 0..4 {
                    w.set(p.offset(0, -depth, 0), "gravel");
                }
                let mut forage = Forage::default();
                let q = if distance == 4 {
                    let (pin, moves) = forage.shallow_gravel(&s, &w).unwrap();
                    assert_eq!(pin, p);
                    assert!(moves.iter().all(|m| m.kind == MoveKind::Traverse
                        && m.breaks.is_empty()
                        && m.place.is_none()));
                    moves.last().unwrap().to
                } else {
                    forage.gravel_waypoint(&s, &w).unwrap()
                };
                assert_eq!(q, p.offset(-dx, 1, -dz));
                assert!(cap_lip(&s, &w, p, q));
                s.pos = q.bottom_center();
                assert!(forage.shallow_gravel(&s, &w).is_none());
                let args = Json::obj()
                    .with("goal", "resource")
                    .with("item", "flint")
                    .with("pinnedGather", true)
                    .with("allowBreak", true);
                let plan = progression::plan(&s, &w, &EventStore::new("lip".into()), &args);
                let next = plan.get("next").unwrap();
                assert_eq!(next.get("observedAt"), Some(&Json::from(p.arr())), "{plan}");
                assert_eq!(next.b("gravelCap"), Some(true), "{plan}");
                assert_eq!(next.b("noTerrainEdits"), Some(true));
            }
        }
    }

    #[test]
    fn hillside_walk_hands_an_exposed_stack_to_pinned_gather_before_excavating() {
        for (dx, dz) in SIDES {
            for roof in [false, true] {
                let (mut s, mut w) = fixture();
                s.block_reach = 4.5;
                let f = s.feet();
                let p = f.offset(dx * 5, -2, dz * 5);
                let q = p.offset(-dx, i32::from(!roof), -dz);
                for i in 2..5 {
                    w.set(f.offset(dx * i, -1, dz * i), "air");
                }
                w.set(p, "gravel");
                w.set(p.down(), "gravel");
                if roof {
                    w.set(q, "air");
                } else {
                    w.set(p.up(), "air");
                }
                let args = Json::obj().with("goal","resource").with("item","flint")
                    .with("allowBreak",true).with("pinnedGather",true);
                let events = EventStore::new("hillside".into());
                let before = progression::plan(&s,&w,&events,&args);
                assert_eq!(before.get("next").unwrap().s("kind"),Some("scout"),"{before}");
                let (pin, moves) = Forage::default().shallow_gravel(&s,&w).unwrap();
                assert_eq!(pin, p);
                assert_eq!(moves.last().unwrap().to, q);
                assert!(moves.iter().all(|m| m.place.is_none() && m.breaks.is_empty()));
                assert!(moves.iter().any(|m| m.kind == MoveKind::Descend));
                s.pos = q.bottom_center();
                let after = progression::plan(&s,&w,&events,&args);
                assert_eq!(after.get("next").unwrap().get("observedAt"),Some(&Json::from(p.arr())),"{after}");
            }
        }
    }

    #[test]
    fn a_visible_side_requires_a_real_return_walk_and_no_nearby_hazards() {
        let (mut s, mut w) = fixture();
        s.block_reach = 4.5;
        let p = s.feet().offset(4,-2,0);
        w.set(p,"gravel");
        w.set(p.down(),"gravel");
        let q = p.offset(-1,0,0);
        w.set(q, "air");
        w.set(q.up(), "air");
        let f = Forage::default();
        assert!(f.gravel_face_walk(&s,&w,&[(2,p)]).is_none());
        w.set(q.offset(-1,1,0), "air");
        assert!(f.gravel_face_walk(&s,&w,&[(2,p)]).is_some());
        w.set(q.down(), "sand");
        assert!(f.gravel_face_walk(&s,&w,&[(2,p)]).is_none());
    }

    #[test]
    fn compact_lip_requires_stable_footing_stack_and_return_clearance() {
        let (mut s, mut w) = fixture();
        s.block_reach = 4.5;
        let p = s.feet().offset(16, -1, 0);
        let q = p.offset(-1, 1, 0);
        w.set(p, "gravel");
        w.set(p.down(), "gravel");
        assert!(cap_lip(&s, &w, p, q));
        for (cell, id) in [
            (q.down(), "gravel"),
            (p.down().down(), "air"),
            (p.down().down(), "sand"),
            (p.up(), "water"),
            (p.up().up(), "leaves"),
            (q.up().up(), "stone"),
            (p.offset(0, 0, 1), "water"),
            (p.offset(0, 1, 1), "lava"),
        ] {
            let mut bad = w.clone();
            bad.set(cell, id);
            assert!(!cap_lip(&s, &bad, p, q), "{cell:?} {id}");
        }
        s.block_reach = 1.;
        assert!(!cap_lip(&s, &w, p, q));
    }

    #[test]
    fn step_off_an_anchored_gravel_cap_before_mining_it() {
        let (s, mut w) = fixture();
        let p = s.feet().down();
        w.set(p, "gravel");
        w.set(p.down(), "gravel");
        let (target, moves) = Forage::default().shallow_gravel(&s, &w).unwrap();
        assert_eq!(target, p);
        assert_eq!(moves.len(), 1);
        assert!(moves[0].breaks.is_empty() && landing(&s, &w, moves[0].to));
        w.set(p.down().down(), "air");
        assert!(Forage::default().shallow_gravel(&s, &w).is_none());
    }

    #[test]
    fn four_layers_of_soil_allow_a_short_reversible_turn_to_gravel() {
        for (x,z) in SIDES {
            let (mut s,mut w) = fixture();
            let f = s.feet();
            let p = f.offset(3*x-z,-5,3*z+x);
            for dx in -5..=5 {
                for dz in -5..=5 {
                    for dy in -4..= -1 {
                        w.set(f.offset(dx,dy,dz),if dy == -1 {"grass_block"} else {"dirt"});
                    }
                }
            }
            // The S43 bank includes short grass one column before the
            // seam and a hard upper stone layer underneath the soil.
            for side in [0,1] {
                w.set(f.offset(2*x-side*z,0,2*z+side*x),"short_grass");
                w.set(f.offset(2*x-side*z,-5,2*z+side*x),"diorite");
            }
            w.set(p,"gravel");
            s.block_reach=4.5;
            let mut scout = Forage::default();
            let mut trail = vec![f];
            for _ in 0..5 {
                let (pin,moves) = scout.shallow_gravel(&s,&w).expect("supported stair");
                assert_eq!(pin,p);
                assert_eq!(moves.len(),1);
                let m=&moves[0];
                assert_eq!(m.kind,MoveKind::Descend);
                assert!(Forage::gravel_step_valid(&s,&w,m,p));
                for q in &m.breaks {
                    assert!(!trail.iter().any(|at| at.down() == *q));
                    w.set(*q,"air");
                    assert!(Forage::gravel_step_valid(&s,&w,m,p));
                }
                s.pos=m.to.bottom_center();
                s.tick+=40;
                trail.push(m.to);
            }
            assert_eq!(s.feet().dist_sqr(p),1);
            let args=Json::obj().with("goal","resource").with("item","flint")
                .with("pinnedGather",true).with("allowBreak",true);
            let plan=progression::plan(&s,&w,&EventStore::new("spur".into()),&args);
            assert_eq!(plan.get("next").unwrap().get("observedAt"),Some(&Json::from(p.arr())), "{plan}");
            w.set(p,"air");
            for pair in trail.windows(2).rev() {
                assert!(landing(&s,&w,pair[0]) && landing(&s,&w,pair[1]));
                assert!(w.block(pair[1].up().up()).unwrap().is_air());
                assert_eq!(pair[1].y+1,pair[0].y);
                assert_eq!(pair[1].dist_sqr(pair[0]),2);
            }
        }
    }

    #[test]
    fn deep_turn_requires_a_dry_exit_pick_and_stable_drop() {
        let (s,mut w) = fixture();
        let f=s.feet();
        let p=f.offset(3,-5,1);
        w.set(p,"gravel");
        for (q,id) in [(p.down(),"air"),(p.down(),"gravel"),(p.up(),"sand"),
            (p.offset(1,0,0),"lava"),(p.up().up(),"water"),(f.up().up(),"stone")] {
            let mut bad=w.clone();
            bad.set(q,id);
            assert!(Forage::default().shallow_gravel(&s,&bad).is_none(),"{q:?} {id}");
        }
        let mut weak=s.clone();
        weak.inventory[0]=None;
        assert!(Forage::default().shallow_gravel(&weak,&w).is_none());
        for (dx,dz) in SIDES {
            w.set(f.offset(dx,-1,dz),"water");
        }
        assert!(Forage::default().shallow_gravel(&s,&w).is_none());
    }

    #[test]
    fn first_cut_rechecks_floods_risers_falling_roofs_and_target_loss() {
        let (s, mut w) = fixture();
        let f = s.feet();
        let p = f.offset(3, -2, 0);
        w.set(p, "gravel");
        let (_, moves) = Forage::default().shallow_gravel(&s, &w).unwrap();
        let m = &moves[0];
        assert_eq!(m.to, f.offset(1, -1, 0));
        for (q, id) in [
            (m.to.down(), "air"),
            (m.to, "barrel"),
            (m.to.offset(0, 3, 0), "sand"),
            (m.to.offset(0, 0, 1), "water"),
            (p, "stone"),
            (p.down(), "air"),
            (p.up(), "gravel"),
            (p.offset(0, 0, 1), "lava"),
        ] {
            let mut bad = w.clone();
            bad.set(q, id);
            assert!(!Forage::gravel_step_valid(&s, &bad, m, p), "{q:?} {id}");
        }
    }

    #[test]
    fn rejects_submerged_unstable_or_unknown_ore_and_unnecessary_cuts() {
        let (s, mut w) = fixture();
        let p = s.feet().offset(3, -2, 0);
        w.set(p, "gravel");
        for (q, id) in [
            (p.down(), "water"),
            (p.up(), "sand"),
            (p.down(), "air"),
            (p.offset(-1, 0, 0), "lava"),
        ] {
            let mut bad = w.clone();
            bad.set(q, id);
            assert!(Forage::default().shallow_gravel(&s, &bad).is_none());
        }
        for reason in ["stocked", "no_pick", "remote", "hurt", "unknown"] {
            let mut b = s.clone();
            let mut world = w.clone();
            match reason {
                "stocked" => b.inventory[1] = Some(Item::new("minecraft:gravel", 1)),
                "no_pick" => b.inventory[0] = None,
                "remote" => b.integrated = false,
                "hurt" => b.hurt_time = 1,
                _ => world.limit = 3,
            }
            assert!(
                Forage::default().shallow_gravel(&b, &world).is_none(),
                "{reason}"
            );
        }
    }
}
