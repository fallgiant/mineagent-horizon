//! Compare complete, dry survey legs. Scores are penalties so the sorted
//! endpoint estimate remains a lower bound for early termination.
use super::*;
use crate::blocks::BlockInfo;
use crate::path::{PathContext, PlanResult, cost};
use std::{cell::RefCell, collections::HashMap};

// Repeated path searches and sight rays share one observation. Missing cells
// stay unknown, including when we run out of native reads.
const MAX_READS: usize = 12_000;
const LOCAL_RESERVE: usize = 2_500;

pub(super) struct View<'a> {
    limit: usize,
    world: &'a dyn BlockView,
    cells: RefCell<HashMap<BlockPos, Option<BlockInfo>>>,
}

impl<'a> View<'a> {
    pub(super) fn new(world: &'a dyn BlockView) -> Self {
        Self {
            world,
            limit: MAX_READS,
            cells: RefCell::default(),
        }
    }

    // Reserve fresh observations for nearby exits even when distant plans
    // fan out around a lake. Keep all observations across the handoff.
    pub(super) fn reserve_local(&mut self) {
        self.limit = MAX_READS - LOCAL_RESERVE;
    }

    pub(super) fn use_reserve(&mut self) {
        self.limit = MAX_READS;
    }
}

impl BlockView for View<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        let mut cells = self.cells.borrow_mut();
        if let Some(b) = cells.get(&p) {
            return b.clone();
        }
        if cells.len() >= self.limit {
            return None;
        }
        let b = self.world.block(p);
        cells.insert(p, b.clone());
        b
    }
    // A cached stair still needs its half property to resolve the
    // player's standing height. Never probe a new cell through this path.
    fn state_string(&self, p: BlockPos) -> Option<String> {
        if !self.cells.borrow().get(&p)?.as_ref()?.id.ends_with("_stairs") {
            return None;
        }
        self.world.state_string(p)
    }
    fn min_y(&self) -> i32 {
        self.world.min_y()
    }
    fn max_y(&self) -> i32 {
        self.world.max_y()
    }
}

impl Forage {
    // Keep actual surface observations across short interruptions. Do not
    // infer empty ground between remote arrivals or count repeated polling
    // at one stance as additional evidence of a depleted area.
    pub(super) fn missed_surface(&mut self, s: &Snapshot) {
        let here = s.feet();
        let distance = |p: BlockPos| p.bottom_center().sub(here.bottom_center()).horizontal_length();
        if self.empty_surface.back().is_some_and(|&(tick,p)|
            s.tick < tick || s.tick - tick > 1200 || distance(p) > 80.)
        {
            self.empty_surface.clear();
        }
        self.empty_surface.retain(|&(tick,p)| s.tick - tick < 4800 && distance(p) >= 5.);
        if self.empty_surface.len() >= 32 {
            self.empty_surface.pop_front();
        }
        self.empty_surface.push_back((s.tick,here));
    }

    pub(super) fn avoided(&self, p: BlockPos) -> bool {
        self.last_choice == Some(p) || self.stalled.iter().any(|&(q, _)| q.dist_sqr(p) <= 4)
    }

    // A displaced arrival is not evidence that the old bearing was
    // obstructed. Infer progress from a small coherent run of actual
    // survey origins, never from requested waypoints or unrelated travel.
    pub(super) fn resume_expedition(&mut self, s: &Snapshot) -> Option<Vec3> {
        let elapsed = s.tick.checked_sub(self.expedition_tick.replace(s.tick)?)?;
        let last = self.surveys.back()?.bottom_center();
        let offset = s.feet().bottom_center().sub(last).horizontal_length();
        if self.survey_dimension != s.dimension || elapsed > 3600 || offset > 192.
            || offset < 8. || (offset <= 22. && elapsed < 240)
        {
            return None;
        }
        let mut first = last;
        let mut distance = 0.;
        let mut legs = 0;
        for p in self.surveys.iter().rev().skip(1).take(6) {
            let step = p.bottom_center().sub(first).horizontal_length();
            if !(3.0..=22.).contains(&step) || p.y < 48 {
                break;
            }
            first = p.bottom_center();
            distance += step;
            legs += 1;
        }
        let delta = last.sub(first).horizontal();
        (legs >= 3 && delta.horizontal_length() >= (distance * 0.72).max(30.))
            .then(|| delta.normalize())
    }

    pub(super) fn observe_leg(&mut self, s: &Snapshot) {
        let origin = s.feet();
        self.stalled
            .retain(|&(_, tick)| s.tick >= tick && s.tick - tick < 600);
        if let Some((from, goal)) = self.pending_leg.take()
            && self.last_choice == Some(goal)
            && origin.dist_sqr(goal) > 4
            && origin.dist_sqr(goal) >= from.dist_sqr(goal)
        {
            self.bearing = None;
            // A solitary exit must become eligible again when the cooldown
            // expires, even if we never found an alternate leg.
            self.last_choice = None;
            self.avoid_stall(goal, s.tick);
        }
    }

    // An escape can succeed even after every ordinary frontier probe
    // failed here. Do not immediately choose that same empty pocket again.
    pub(crate) fn avoid_stall(&mut self, goal: BlockPos, tick: u64) {
        self.stalled.retain(|&(p, _)| p != goal);
        self.stalled.push_back((goal, tick));
        if self.stalled.len() > 8 {
            self.stalled.pop_front();
        }
    }

    pub(super) fn issue_leg(&mut self, origin: BlockPos, goal: BlockPos) -> Option<BlockPos> {
        self.pending_leg = Some((origin, goal));
        self.last_choice = Some(goal);
        Some(goal)
    }
}

// A distant herd probe and the fallback frontier share the same A* slice.
// When both fail, keep the checked moves of a small directional search.
// Never grant an attack from this hint; the normal local hunt revalidates it.
impl Forage {
    // Only a bearing. The local food planner still has to verify the
    // animal, the pursuit and the pickup after every survey leg.
    fn lower_pasture(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec3> {
        let kitchen = self.can_cook_chicken(s);
        let mut candidates = s.entities.iter().filter(|e| {
            let delta = e.pos.sub(s.pos);
            delta.y < 0. && e.pos.y >= 48. && (18.0..=64.0).contains(&delta.length())
                && prey(s, e, kitchen).is_some()
                && !same_id(&e.uuid, &s.player_uuid)
                && !near_threat(s, e.pos) && !self.spent_pasture(s,e.pos)
        }).collect::<Vec<_>>();
        candidates.sort_by_key(|e| e.pos.block().dist_sqr(s.feet()));
        candidates.into_iter().take(2).find(|e| safe(w, e.pos.block())
            && !roofed(w, e.pos.block()) && line_of_sight(w,s.eye(),e.eye())).map(|e|e.pos)
    }

    pub(crate) fn food_walk(
        &mut self, s: &Snapshot, world: &dyn BlockView, span: f64, repeated: bool,
        step: fn(&Snapshot, &dyn BlockView, BlockPos, BlockPos, crate::path::MoveKind) -> Option<crate::path::Move>,
    ) -> Option<Vec<crate::path::Move>> {
        use crate::path::MoveKind::{Ascend, Descend, Traverse};
        use std::collections::HashSet;
        let start = survey_feet(s,world);
        if !self.allow_kitchen || !s.integrated || self.food_miss != Some(s.tick)
            || !can_survey_from(s,world,None,start) || s.creative || s.health < 8.
            // A fed miner can still have no travel food. On a repeated
            // empty survey use the same reversible route before waiting
            // for hunger to fall or cycling through short local exits.
            || (s.food > 14 && !repeated)
            || s.hurt_time > 0 || s.damage_taken > 0. || s.on_fire || s.gliding || s.vehicle.is_some()
            || s.screen_open || s.menu.is_some() || start.y < 48 || span < 8.
            || s.players.iter().any(|(id,_)| id.is_empty() || !same_id(id,&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind()=="player")
            || near_threat(s,s.pos)
        { return None; }
        self.record_survey(s);
        self.observe_leg(s);
        self.missed_food(s);
        if !repeated && self.empty_ground.len() < 2 { return None; }
        let mut view = View::new(world);
        view.limit = 1800;
        let w = &view;
        if roofed(w,start) { return None; }
        // This bounded walk runs before the wider radial survey. Repeated
        // successful short walks can therefore bypass that survey indefinitely.
        // Apply the same empty-ground edge and stale-herd checks here too.
        let pasture = self.herd.recall(s).filter(|&at| !self.spent_pasture(s,at));
        let boundary = if pasture.is_none() && s.food <= 14 {
            Self::empty_boundary(s,&self.empty_ground)
        } else { None };
        // This short search runs before the larger survey, which already
        // penalizes climbing an empty snowy ridge. Apply that preference
        // here as well, even if the only way down first follows a contour.
        let high = pasture.is_none() && start.y >= 96 && s.food <= 14;
        let snow = high && [start,start.down()].into_iter().any(|q| w.block(q)
            .is_some_and(|b| matches!(b.id.as_str(), "snow" | "snow_block")));
        let lower = if high { self.lower_pasture(s,w) } else { None };
        // Six separate unsuccessful arrivals on a ridge, no useful herd.
        // With a five-block depth limit and a seven-step minimum, a
        // continuous downhill staircase otherwise never has an endpoint.
        let leave_ridge = high && lower.is_none() && boundary.is_some()
            && self.empty_ground.iter().rev().take(6).all(|(_,p)|p.y>=96);
        let mut ridge_exit = None;
        let toward = pasture.map(|at| at.sub(s.pos).horizontal().normalize());
        let direction = toward.or(self.bearing).or_else(|| self.surveys.iter().rev()
            .map(|p| start.bottom_center().sub(p.bottom_center()).horizontal())
            .find(|v| v.length_sqr() >= 16.).map(|v|v.normalize()));
        let mut seen = HashSet::from([start]);
        let mut layer = vec![(0.,start,Vec::new(),0u32)];
        let mut best = None;
        // Four prefixes at each of fourteen depths, four cardinal moves
        // each. Verify reverse headroom even on a single descending step.
        for _ in 0..span.min(14.) as usize {
            let mut next = Vec::new();
            for (_,from,path,rises) in layer {
                for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
                    for (dy,kind,back) in [(0,Traverse,Traverse),(-1,Descend,Ascend),(1,Ascend,Descend)] {
                        let p = from.offset(dx,dy,dz);
                        if p.y.abs_diff(start.y)>5 || seen.contains(&p)
                            || !w.block(p.down()).is_some_and(|b| b.standable() && !b.id.ends_with("_leaves"))
                            || near_threat(s,p.center())
                        { continue; }
                        let Some(m) = step(s,w,from,p,kind) else { continue; };
                        if step(s,w,p,from,back).is_none() { continue; }
                        seen.insert(p);
                        // Only commit the prefix: the next verified reversible
                        // tread is proof that the endpoint isn't a dead end.
                        // Don't gain elevation or turn back on that last step.
                        if leave_ridge && start.y-from.y >= 4 && dy<=0
                            && p.bottom_center().sub(start.bottom_center()).horizontal_length()
                                > from.bottom_center().sub(start.bottom_center()).horizontal_length()
                            && from.bottom_center().sub(start.bottom_center()).horizontal_length() >= 4.
                            && !self.avoided(from)
                            && self.surveys.iter().rev().take(16).all(|q|
                                from.bottom_center().sub(q.bottom_center()).horizontal_length()>=4.)
                            && !rock_above(w,from,2..=22) && !rock_above(w,p,2..=22)
                        {
                            let rank = (start.y-from.y, std::cmp::Reverse(rises), from.dist_sqr(start));
                            if ridge_exit.as_ref().is_none_or(|(old,_,_)| rank>*old) {
                                ridge_exit = Some((rank,from,path.clone()));
                            }
                        }
                        let mut walk = path.clone();
                        walk.push(m);
                        let up = rises + u32::from(dy>0);
                        let delta = p.bottom_center().sub(start.bottom_center()).horizontal();
                        let distance = delta.length();
                        let forward = direction.map_or(0.,|d| d.dot(delta));
                        let clearance = self.surveys.iter().rev().take(16)
                            .map(|q| p.bottom_center().sub(q.bottom_center()).horizontal_length())
                            .fold(14.,f64::min);
                        // Exiting an empty region must beat even an opposite
                        // stale heading (two points per block in either direction).
                        // Keep scoring every verified route when the outward
                        // side is blocked. No extra terrain reads or searches.
                        let outward = boundary.as_ref().map_or(0.,|edges|survey_gain(edges,delta));
                        // Live prey cannot demand a detour. A blocked or
                        // stale sighting leaves the ordinary frontier open.
                        let descent = if snow { 14. } else if high { 9. } else { 0. };
                        let gain = lower.map_or(0.,|at| s.pos.distance(at)-p.bottom_center().distance(at));
                        let score = 3.*distance + descent * f64::from(start.y-p.y) + 7.*gain
                            + if toward.is_some() { 7.*forward + clearance }
                            else { 2.*forward + 3.*clearance + 5.*outward }
                            - 2.*f64::from(up) - walk.len() as f64;
                        // A switchback may descend several treads while
                        // making less than seven blocks of horizontal progress.
                        if (distance >= 7. || high && start.y-p.y >= 3 && walk.len() >= 7)
                            && clearance >= 4. && !self.avoided(p)
                            && pasture.is_none_or(|at| p.bottom_center().distance(at)+4. <= s.pos.distance(at))
                            && best.as_ref().is_none_or(|(old,_,_)| score>*old)
                            && !roofed(w,p)
                        {
                            best = Some((score,p,walk.clone()));
                        }
                        next.push((score,p,walk,up));
                        break;
                    }
                }
            }
            if next.is_empty() { break; }
            next.sort_by(|a,b| b.0.total_cmp(&a.0));
            // Keep one lower branch in the same four-prefix search, even
            // when an old bearing and the empty-area edge favour a contour.
            if leave_ridge && next.len()>4
                && let Some((i, (_,p,_,_)))=next.iter().enumerate().min_by_key(|(_,(_,q,_,_))|q.y)
                && i>=4 && p.y<start.y
            {
                next.swap(3,i);
            }
            next.truncate(4);
            layer = next;
        }
        let (p,walk) = if let Some((_,p,walk))=ridge_exit {
            (p,walk)
        } else { let (_,p,walk)=best?; (p,walk) };
        if toward.is_none() {
            self.bearing = Some(p.bottom_center().sub(start.bottom_center()).horizontal().normalize());
        }
        self.issue_leg(start,p)?;
        Some(walk)
    }
}

fn penalty(
    s: &Snapshot,
    w: &dyn BlockView,
    ctx: &PathContext<'_>,
    route: &PlanResult,
) -> Option<f64> {
    let end = route.end()?;
    if !safe_route(s, w, route) {
        return None;
    }
    let origin = s.feet();
    let delta = end.bottom_center().sub(origin.bottom_center()).horizontal();
    let distance = delta.horizontal_length();
    let axis = delta.normalize();
    let mut retreat = 0.;
    let mut rise = 0.;
    let mut fall = 0.;
    for m in &route.moves {
        let step = m.to.bottom_center().sub(m.from.bottom_center());
        retreat += (-step.dot(axis)).max(0.);
        rise += step.y.max(0.);
        fall += (-step.y).max(0.);
    }
    // Compare travel time beyond an unobstructed leg. Equal-height endpoints
    // can hide repeated climbs or a switchback around an impassable wall.
    let pace = if ctx.allow_sprint {
        cost::SPRINT_ONE_BLOCK
    } else {
        cost::WALK_ONE_BLOCK
    };
    let excess = (route.cost - distance * pace).max(0.);
    let mut score = excess + 6. * retreat + 4. * fall + rise * if s.food <= 14 { 12. } else { 5. };

    // A path around a tree is legitimate. Prefer a visible stance with room
    // to continue when one exists, keeping narrow bridges as a fallback.
    let eye = end.bottom_center().add(s.eye().sub(s.pos));
    if !line_of_sight(w, s.eye(), eye) {
        score += 36.;
    }
    let mut exits = Vec::new();
    ctx.neighbours(end, &mut exits);
    let mut onward = 0;
    let mut forward = false;
    for m in exits {
        let step = m.to.bottom_center().sub(end.bottom_center());
        if step.dot(axis) >= 0.
            && step.horizontal_length() > 0.
            && safe(w, m.to)
            && !near_threat(s, m.to.center())
            && w.block(m.to.down())
                .is_some_and(|b| !b.id.ends_with("_leaves"))
        {
            onward += 1;
            forward |= step.dot(axis) > 0.25;
            if onward >= 2 && forward {
                break;
            }
        }
    }
    Some(
        score
            + match onward {
                0 => 160.,
                _ if !forward => 65.,
                1 => 40.,
                _ => 0.,
            },
    )
}

// Keep the short-range reserve. After a failed search, try another sector
// before spending the remaining plans on adjacent points behind the same wall.
// Both passes use the original sorted lower bounds and share all quotas.
pub(super) fn choose(
    s: &Snapshot,
    w: &dyn BlockView,
    ctx: &PathContext<'_>,
    candidates: &[(f64, BlockPos)],
) -> Option<BlockPos> {
    let origin = survey_feet(s,w);
    let mut remaining = [5, 3, 3];
    let mut blocked: [Vec<Vec3>; 3] = Default::default();
    let mut deferred = Vec::new();
    let mut best: Option<(f64, BlockPos)> = None;
    for retry in [false, true] {
        let postponed = std::mem::take(&mut deferred);
        for &(cost, p) in if retry {
            postponed.as_slice()
        } else {
            candidates
        } {
            if best.is_some_and(|(score, _)| cost >= score) {
                break;
            }
            let delta = p.bottom_center().sub(origin.bottom_center()).horizontal();
            let radius = delta.horizontal_length();
            let tier = if radius > 12. {
                0
            } else if radius > 7. {
                1
            } else {
                2
            };
            if remaining[tier] == 0 {
                continue;
            }
            let axis = delta.normalize();
            if !retry && blocked[tier].iter().any(|d| d.dot(axis) > 0.85) {
                deferred.push((cost, p));
                continue;
            }
            remaining[tier] -= 1;
            let route = crate::path::plan(ctx, origin, &crate::path::Goal::Block(p), 360);
            if let Some(extra) = penalty(s, w, ctx, &route) {
                let score = cost + extra;
                if best.is_none_or(|(prev, _)| score < prev) {
                    best = Some((score, p));
                }
            } else {
                blocked[tier].push(axis);
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    #[test]
    fn snowy_ledge_takes_the_reversible_switchback_before_another_empty_contour() {
        use crate::path::{Move,MoveKind};
        fn step(_: &Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
            (safe(w,from) && safe(w,to) && from.y.abs_diff(to.y)<=1
                && w.block(if to.y < from.y {to.up().up()} else {from.up().up()})
                    .is_some_and(|b| b.passable() && b.fluid==Fluid::None))
                .then_some(Move{from,to,kind,cost:1.,sprint:false,breaks:Vec::new(),place:None})
        }
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut w=GridWorld::flat();
            let mut s=Sim::new(w.clone(),Vec3::new(0.5,96.,0.5)).snapshot();
            s.integrated=true;
            s.food=11;
            s.health=8.;
            let at=s.feet();
            let p=|x,y,z| at.offset(x*dx-z*dz,y,z*dx+x*dz);
            // O24's eight witnessed treads, rotated. No inferred floor
            // below the scan. Offer a dry, straight alternate exit.
            for (x,y,z) in [(0,0,0),(0,0,-1),(0,0,-2),(0,0,-3),(0,-1,-4),
                (-1,-2,-4),(-1,-3,-5),(-1,-3,-6),(-1,-4,-7)] {
                w.set(p(x,y,z).down(),"grass_block");
                w.set(p(x,y,z),"snow[layers=1]");
            }
            for i in 1..=10 { w.set(p(0,0,i).down(),"grass_block"); }
            let choose=|w:&GridWorld| {
                let mut f=Forage {allow_kitchen:true,..Default::default()};
                f.record_survey(&s);
                f.food_miss=Some(s.tick);
                f.bearing=Some(Vec3::new(-f64::from(dz),0.,f64::from(dx)));
                f.food_walk(&s,w,16.,true,step).unwrap()
            };
            let route=choose(&w);
            assert_eq!(route.last().unwrap().to,p(-1,-4,-7));
            assert!(route.iter().all(|m|!m.sprint && m.breaks.is_empty() && m.place.is_none()));
            for (q,id) in [(p(-1,-3,-4),"lava"),(p(0,1,-4),"stone"),(p(-1,-3,-4),"air")] {
                let mut bad=w.clone();
                bad.set(q,id);
                assert_eq!(choose(&bad).last().unwrap().to,p(0,0,10));
            }
        }
    }

    #[test]
    fn empty_ridge_takes_a_short_proven_descent_before_a_flat_sweep() {
        use crate::path::{Move, MoveKind};
        fn step(_: &Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
            (safe(w,from) && safe(w,to) && from.y.abs_diff(to.y)<=1
                && w.block(if to.y < from.y {to.up().up()} else {from.up().up()})
                    .is_some_and(|b| b.passable() && b.fluid==Fluid::None))
                .then_some(Move{from,to,kind,cost:1.,sprint:false,breaks:Vec::new(),place:None})
        }
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for case in ["open","early","dead_end","cave","wet","unsupported","threat"] {
                let mut w=GridWorld::flat();
                let mut s=Sim::new(w.clone(),Vec3::new(0.5,138.,0.5)).snapshot();
                s.integrated=true;
                s.food=13;
                s.health=14.;
                let start=s.feet();
                let p=|x:i32| start.offset(dx*x,x.min(0),dz*x);
                for i in -5..=15 {w.set(p(i).down(),"snow_block");}
                match case {
                    "dead_end"=>w.set(p(-5).down(),"air"),
                    "cave"=>w.set(p(-5).offset(0,9,0),"stone"),
                    "wet"=>w.set(p(-3),"lava"),
                    "unsupported"=>w.set(p(-3).down(),"air"),
                    "threat"=>s.entities.push(EntityInfo{alive:true,hostile:true,
                        pos:p(-9).bottom_center(),..Default::default()}),
                    _=>{}
                }
                let mut f=Forage {allow_kitchen:true,..Default::default()};
                if case!="early" {
                    for i in (2..=6).rev() {
                        s.pos=p(i*10).bottom_center();
                        s.tick+=50;
                        f.record_survey(&s);
                        f.missed_food(&s);
                    }
                }
                s.pos=start.bottom_center();
                s.tick+=50;
                f.record_survey(&s);
                f.bearing=Some(Vec3::new(dx as f64,0.,dz as f64));
                f.food_miss=Some(s.tick);
                let route=f.food_walk(&s,&w,16.,true,step).unwrap();
                let end=route.last().unwrap().to;
                if case=="open" {assert_eq!(end,p(-4));}
                else {assert_eq!(end.y,start.y,"{case}");}
                assert!(route.iter().all(|m|m.breaks.is_empty() && m.place.is_none()
                    && !m.sprint && m.from.y.abs_diff(m.to.y)<=1));
            }
        }
    }

    #[test]
    fn lower_pasture_requires_current_visible_usable_prey() {
        let mut w=GridWorld::flat();
        w.ground=80;
        let mut s=Sim::new(w.clone(),Vec3::new(0.5,96.,0.5)).snapshot();
        s.integrated=true;
        s.food=11;
        s.health=8.;
        let f=Forage {allow_kitchen:true,..Default::default()};
        let rabbit=EntityInfo {id:42,kind:"minecraft:rabbit".into(),uuid:"rabbit-42".into(),
            width:0.4,height:0.5,alive:true,pos:Vec3::new(36.5,80.,0.5),..Default::default()};
        s.entities.push(rabbit.clone());
        assert_eq!(f.lower_pasture(&s,&w),Some(rabbit.pos));
        let mut blocked=w.clone();
        for y in 80..=100 { blocked.set(BlockPos::new(16,y,0),"stone"); }
        assert!(f.lower_pasture(&s,&blocked).is_none());
        s.entities[0].custom_named=true;
        assert!(f.lower_pasture(&s,&w).is_none());
        s.entities[0]=EntityInfo {kind:"minecraft:chicken".into(),height:0.7,..rabbit};
        assert!(f.lower_pasture(&s,&w).is_none(),"no kitchen for chicken");
    }

    #[test]
    fn hungry_short_walk_leaves_parallel_empty_tracks_even_against_its_bearing() {
        use crate::path::{Move,MoveKind};
        fn flat(_: &Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos,kind:MoveKind)->Option<Move> {
            (kind==MoveKind::Traverse && from.y==to.y && safe(w,from) && safe(w,to))
                .then_some(Move{from,to,kind,cost:1.,sprint:false,breaks:Vec::new(),place:None})
        }
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for case in ["open","blocked","stale"] {
                let mut w=GridWorld::flat();
                let mut s=Sim::new(w.clone(),Vec3::new(0.5,64.,0.5)).snapshot();
                s.integrated=true;
                s.food=7;
                s.health=14.4;
                let start=s.feet();
                let p=|x,z|start.offset(dx*x-dz*z,0,dz*x+dx*z);
                let mut f=Forage::default();
                f.allow_kitchen=true;
                // Across the valley and back along a parallel lane. The
                // nearest old stops are beyond the 14-step local search.
                for (x,z) in [(0,-42),(28,-42),(56,-28),(56,28),(28,42),(0,42)] {
                    s.pos=p(x,z).bottom_center();
                    s.tick+=70;
                    f.record_survey(&s);
                    f.missed_food(&s);
                }
                s.pos=start.bottom_center();
                s.tick+=if case=="stale" { 2400 } else { 70 };
                f.food_miss=Some(s.tick);
                f.bearing=Some(Vec3::new(dx as f64,0.,dz as f64));
                if case=="blocked" {
                    for z in -16..=16 { w.set(p(-2,z).down(),"lava"); }
                }
                let route=f.food_walk(&s,&w,16.,true,flat).unwrap();
                let end=route.last().unwrap().to;
                let advance=end.x*dx+end.z*dz;
                match case {
                    "open"=>assert!(advance<=-10,"{dx},{dz}: {end:?}"),
                    "blocked"=>assert!(route.iter().all(|m|m.to.x*dx+m.to.z*dz>=-1)),
                    _=>assert!(advance>=10,"{dx},{dz}: {end:?}"),
                }
                assert!(route.len()<=14 && route.iter().all(|m|safe(&w,m.to) && !m.sprint
                    && m.breaks.is_empty() && m.place.is_none()));
            }
        }
    }

    #[test]
    fn frozen_ocean_prefers_a_visible_shore_beyond_the_next_ice_leg() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5,64.,0.5));
            let s = sim.snapshot();
            for x in -18..=18 {
                for z in -18..=18 {
                    sim.world.set(s.feet().offset(x,-1,z),"ice");
                }
            }
            for side in -5..=5 {
                let q=s.feet().offset(46*dx+side*dz,0,46*dz+side*dx);
                sim.world.set(q.down(),"grass_block");
                sim.world.set(q,"spruce_log");
                sim.world.set(q.up(),"spruce_log");
            }
            let mut f=Forage::default();
            f.record_survey(&s);
            f.bearing=Some(Vec3::new(-f64::from(dx),0.,-f64::from(dz)));
            let end=f.frontier(&s,&sim.world,0,16.,None).unwrap();
            assert!(end.x*dx+end.z*dz >= 8, "{dx},{dz} {end:?}");
            assert!(safe(&sim.world,end));
        }
    }

    #[test]
    fn depleted_ice_shelf_keeps_the_verified_crown_bearing_across_food_legs() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut w=GridWorld::flat();
            w.ground=71;
            let mut s=Sim::new(w.clone(),Vec3::new(0.5,71.,0.5)).snapshot();
            s.food=6;
            s.health=2.;
            s.tick=1400;
            let origin=s.feet();
            let p=|r,y| origin.offset(dx*r,y,dz*r);
            w.set(p(0,-1),"snow_block");
            w.set(p(0,-2),"packed_ice");
            w.set(p(16,-1),"packed_ice");
            w.set(p(46,8),"spruce_leaves");
            let mut f=Forage::default();
            f.record_survey(&s);
            f.bearing=Some(Vec3::new(-f64::from(dx),0.,-f64::from(dz)));
            for n in 1..=6 {
                f.empty_ground.push_back((100*n as u64,p(94-10*n,0)));
            }
            for r in [16,32] {
                f.food_miss=Some(s.tick);
                let goal=f.frontier(&s,&w,0,16.,None).unwrap();
                assert_eq!(goal,p(r,0));
                assert!(f.bearing.unwrap().dot(Vec3::new(dx as f64,0.,dz as f64))>0.99);
                s.tick+=100;
                s.pos=goal.bottom_center();
            }
        }
    }

    #[test]
    fn frozen_survey_ignores_concealed_crowns_and_unrelated_coverage_searches() {
        for coverage in [false,true] {
            let mut w=GridWorld::flat();
            w.ground=67;
            let s=Sim::new(w.clone(),Vec3::new(0.5,67.,0.5)).snapshot();
            w.set(s.feet().down(),"packed_ice");
            w.set(s.feet().offset(46,8,0),"spruce_leaves");
            if !coverage {
                for y in 0..=9 { w.set(s.feet().offset(25,y,0),"packed_ice"); }
            }
            let mut f=Forage::default();
            // Initial dimension discovery clears bearings from older worlds.
            f.record_survey(&s);
            f.bearing=Some(Vec3::new(-1.,0.,0.));
            let penalty:CoveragePenalty<'_>=&|_,_,_|0.;
            let goal=f.scored_frontier(&s,&w,0,16.,None,coverage.then_some(penalty)).unwrap();
            assert!(goal.x < 0,"{goal:?}");
        }
    }

    #[test]
    fn compare_complete_routes_across_rotated_obstacles() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            for distance in [5, 9, 16] {
                let sim = Sim::new(GridWorld::flat(), Vec3::new(-3.5, 64., 7.5));
                let s = sim.snapshot();
                let at = |f, y, side| s.feet().offset(dx * f - dz * side, y, dz * f + dx * side);
                let preferred = at(distance, 0, 0);
                let alternative = at(0, 0, distance);
                let options = [(0., preferred), (2., alternative)];
                for obstacle in ["open", "wall", "ridge", "blind alley", "bank"] {
                    let mut w = GridWorld::flat();
                    match obstacle {
                        "wall" => {
                            for y in 0..3 {
                                w.set(at(distance / 2, y, 0), "stone");
                            }
                        }
                        "ridge" => {
                            for side in -3..=3 {
                                w.set(at(distance / 2, 0, side), "stone");
                            }
                        }
                        "blind alley" => {
                            for side in -1..=1 {
                                for f in distance..=distance + 1 {
                                    if f != distance || side != 0 {
                                        for y in 0..3 {
                                            w.set(at(f, y, side), "stone");
                                        }
                                    }
                                }
                            }
                        }
                        "bank" => {
                            for side in -3..=3 {
                                w.set(at(distance + 1, -1, side), "water");
                            }
                        }
                        _ => {}
                    }
                    let ctx = dry_context(&w);
                    // The old endpoint-only ordering accepted the first complete
                    // path in all these well-fed cases.
                    let first = crate::path::plan(
                        &ctx,
                        s.feet(),
                        &crate::path::Goal::Block(preferred),
                        360,
                    );
                    assert!(safe_route(&s, &w, &first), "{obstacle} {preferred:?}");
                    let expected = if obstacle == "open" {
                        preferred
                    } else {
                        alternative
                    };
                    assert_eq!(
                        choose(&s, &w, &ctx, &options),
                        Some(expected),
                        "{obstacle} {preferred:?}"
                    );
                    assert_eq!(choose(&s, &w, &ctx, &options[..1]), Some(preferred));
                }
            }
        }
    }

    #[test]
    fn unreachable_sector_cannot_spend_every_plan_or_hide_a_short_approach() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let s = sim.snapshot();
        let mut w = sim.world;
        for z in -32..=32 {
            w.set(s.feet().offset(7, -1, z), "water");
        }
        let ctx = dry_context(&w);
        let mut options: Vec<_> = [-6, -3, 0, 3, 6]
            .into_iter()
            .map(|z| (0., s.feet().offset(15, 0, z)))
            .collect();
        let near = s.feet().offset(5, 0, 0);
        let far = s.feet().offset(0, 0, 16);
        options.push((10., near));
        assert_eq!(choose(&s, &w, &ctx, &options), Some(near));
        options.insert(5, (5., far));
        assert_eq!(choose(&s, &w, &ctx, &options), Some(far));
    }

    #[test]
    fn distant_search_cannot_starve_the_dry_turn_under_a_canopy() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
            let s = sim.snapshot();
            let mut world = sim.world;
            let at = |f, y, side| s.feet().offset(dx * f - dz * side, y, dz * f + dx * side);
            for x in -10..=10 {
                for z in -10..=10 {
                    world.set(at(x, -1, z), "water");
                }
            }
            world.set(s.feet().down(), "grass_block");
            world.set(s.feet(), "leaf_litter[facing=north,segment_amount=3]");
            world.set(s.feet().up().up(), "oak_leaves");
            // Move out from beneath leaves, turn, then climb twice.
            for side in 0..=5 {
                let y = side.min(2);
                for h in -1..y {
                    world.set(at(1, h, side), "grass_block");
                }
                world.set(at(1, y, side), "leaf_litter");
            }
            let mut view = View::new(&world);
            view.reserve_local();
            for i in 0..MAX_READS {
                view.block(BlockPos::new((i % 120) as i32 + 100, 64, (i / 120) as i32));
            }
            let forage = Forage::default();
            assert_eq!(view.cells.borrow().len(), MAX_READS - LOCAL_RESERVE);
            assert_eq!(forage.local_leg(&s, &view, 9., false), None);
            view.use_reserve();
            assert_eq!(forage.local_leg(&s, &view, 9., false), Some(at(1, 2, 5)));
            assert!(view.cells.borrow().len() <= MAX_READS);
        }
    }

    #[test]
    fn local_checks_try_another_exit_after_a_gravel_shortcut() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let s = sim.snapshot();
        let mut world = sim.world;
        let at = |x, z| s.feet().offset(x, -1, z);
        for x in -10..=10 {
            for z in -10..=10 {
                world.set(at(x, z), "water");
            }
        }
        for x in -4..=9 {
            world.set(at(x, 0), "grass_block");
        }
        // Flood can walk around the gravel, but shortest routes to
        // all three distant eastern endpoints cross it.
        world.set(at(2, 0), "gravel");
        for x in 1..=3 {
            world.set(at(x, 1), "grass_block");
        }
        let ctx = dry_context(&world);
        for x in 7..=9 {
            let plan = crate::path::plan(&ctx, s.feet(), &crate::path::Goal::Block(at(x, 0).up()), 192);
            assert!(plan.complete && !safe_route(&s, &world, &plan));
        }
        assert_eq!(
            Forage::default().local_leg(&s, &world, 9., false),
            Some(at(-4, 0).up())
        );
    }

    #[test]
    fn read_limit_keeps_cached_cells_and_treats_new_cells_as_unknown() {
        let w = GridWorld::flat();
        let view = View::new(&w);
        for i in 0..12_000 {
            assert!(view.block(BlockPos::new(i % 120, 64, i / 120)).is_some());
        }
        assert!(view.block(BlockPos::new(0, 64, 0)).is_some());
        assert!(view.block(BlockPos::new(0, 64, 100)).is_none());
    }

    #[test]
    fn resupply_does_not_reverse_a_productive_survey_or_steer_through_a_cliff() {
        for (dx,dz) in [(1,0),(0,1),(-1,0),(0,-1)] {
            let at = |f,side| BlockPos::new(dx*f-dz*side,64,dz*f+dx*side);
            for cliff in [false,true] {
                let mut w = GridWorld::flat();
                let mut s = Sim::new(w.clone(),at(0,0).bottom_center()).snapshot();
                let mut f = Forage::default();
                for i in 0..=4 {
                    s.tick += 90;
                    s.pos = at(16*i,0).bottom_center();
                    f.record_survey(&s);
                }
                f.issue_leg(s.feet(),at(80,0));
                f.expedition_tick = Some(s.tick);
                s.tick += 600;
                s.pos = at(32,48).bottom_center();
                if cliff {
                    for side in 25..=71 {
                        for depth in 1..=5 {w.set(at(34,side).offset(0,-depth,0),"air");}
                    }
                }
                let target = f.scored_frontier(&s,&w,27,16.,None,Some(&|_,_,_|0.)).unwrap();
                let gain = (target.x-s.feet().x)*dx + (target.z-s.feet().z)*dz;
                if cliff { assert!(gain < 2, "{target:?}"); }
                else { assert!(gain >= 12, "{target:?}"); }
            }
        }
    }

    #[test]
    fn recovered_heading_prefers_a_fresh_oblique_lane_to_the_penalized_axis() {
        for sign in [-1,1] {
            let w = GridWorld::flat();
            let mut s = Sim::new(w.clone(),Vec3::new(0.5,64.,0.5)).snapshot();
            let mut f = Forage::default();
            for x in [0,16,32,48] {
                s.tick+=90;
                s.pos=BlockPos::new(sign*x,64,0).bottom_center();
                f.record_survey(&s);
            }
            f.expedition_tick=Some(s.tick);
            f.issue_leg(s.feet(),s.feet().offset(16*sign,0,0));
            s.tick+=300;
            s.pos=BlockPos::new(0,64,48).bottom_center();
            // Even a small positive coverage penalty must survive the
            // direction bonus. Fully fresh alternatives remain available.
            let q=f.scored_frontier(&s,&w,0,16.,None,Some(&|from,p,_|
                if (p.z-from.z).abs()<8 { 1. } else { 0. })).unwrap();
            assert!((q.z-48).abs()>=8 && sign*q.x>0,"{q:?}");
        }
    }

    #[test]
    fn recovery_expires_and_rejects_stationary_or_circling_surveys() {
        let sim = Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5));
        let mut s = sim.snapshot();
        for case in 0..6 {
            let mut f = Forage::default();
            let points = if case==0 {[(0,0),(16,0),(16,16),(0,16)]}
                else {[(0,0),(16,0),(32,0),(48,0)]};
            for (x,z) in points {
                s.pos=BlockPos::new(x,64,z).bottom_center();
                f.record_survey(&s);
            }
            s.tick=1000;
            f.expedition_tick=Some(s.tick);
            s.tick+=300;
            s.pos=BlockPos::new(48,64,40).bottom_center();
            match case {
                1=>s.tick+=3600,
                2=>s.tick=10,
                3=>s.pos=BlockPos::new(48,64,2).bottom_center(),
                4=>s.pos=BlockPos::new(48,64,300).bottom_center(),
                5=>s.dimension="minecraft:the_nether".into(),
                _=>{}
            }
            assert!(f.resume_expedition(&s).is_none(),"{case}");
        }
    }

    #[test]
    fn repeated_pocket_exit_avoids_immediate_return_without_eviction() {
        let mut s = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5)).snapshot();
        let mut f = Forage::default();
        let start = s.feet();
        let other = start.offset(14, 0, 0);
        f.avoid_stall(other, s.tick);
        for _ in 0..16 {
            s.tick += 1;
            f.avoid_stall(start, s.tick);
        }
        s.pos = start.offset(0, 0, 5).bottom_center();
        f.observe_leg(&s);
        assert!(f.avoided(start) && f.avoided(other));
        assert!(!f.avoided(s.feet()));
        s.tick += 600;
        f.observe_leg(&s);
        assert!(!f.avoided(start) && !f.avoided(other));
    }

    #[test]
    fn stalled_neighborhood_expires_and_partial_progress_is_not_failure() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        let mut f = Forage::default();
        let start = s.feet();
        let first = start.offset(14, 0, 0);
        let second = start.offset(0, 0, 14);
        assert_eq!(f.issue_leg(start, first), Some(first));
        f.observe_leg(&s);
        assert_eq!(f.issue_leg(start, second), Some(second));
        s.pos = start.offset(0, 0, 3).bottom_center();
        f.observe_leg(&s);
        assert!(f.avoided(first.offset(1, 0, 0)));
        assert!(!f.avoided(second.offset(1, 0, 0)));
        s.tick += 600;
        f.observe_leg(&s);
        assert!(!f.avoided(first));
    }
}
