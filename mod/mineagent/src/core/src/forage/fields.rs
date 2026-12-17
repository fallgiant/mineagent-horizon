//! Approach only. Leave harvesting to a fresh pinned gather plan.
use super::*;
use crate::path::{self, Goal};
mod shallow;

fn ripe(w: &dyn BlockView, p: BlockPos, id: &str) -> bool {
    let age = match id {
        "melon" | "hay_block" => return true,
        "carrots" | "potatoes" | "wheat" => "age=7",
        "beetroots" => "age=3",
        _ => return false,
    };
    w.state_string(p)
        .is_some_and(|state| state.split(['[', ',', ']']).any(|prop| prop.trim() == age))
}

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

// Match the pinned gatherer's liquid and falling-block exclusions. Require
// known support even for a level approach.
fn harvestable(w: &dyn BlockView, p: BlockPos, gravel: bool) -> bool {
    // A gravel cap can rest on more gravel, but never trust a suspended stack.
    let mut floor = p.down();
    if gravel {
        for _ in 0..12 {
            if !w
                .block(floor)
                .is_some_and(|b| b.id == "gravel" && b.fluid == Fluid::None)
            {
                break;
            }
            floor = floor.down();
        }
    }
    supported(w, floor)
        && w.block(p.up())
            .is_some_and(|b| !b.falls && b.fluid == Fluid::None)
        && SIDES.into_iter().all(|(x, z)| {
            w.block(p.offset(x, 0, z))
                .is_some_and(|b| b.fluid == Fluid::None)
        })
}

fn sightings(s: &Snapshot, w: &dyn BlockView, gravel: bool) -> Vec<BlockPos> {
    let origin = if gravel { s.feet() } else { survey_feet(s, w) };
    let eye = s.eye();
    let mut hits = Vec::new();
    // Always sample level crops. Alternate downhill and raised beds
    // between bearings, keeping all heights on the main axes.
    // Shift intermediate rays over time to catch small patches.
    let rays = [(eye, -0.1), (origin.center(), 0.), (eye, 0.), (eye, 0.1)];
    let bank_rays = [
        // A 1:4 ray passes above a valley floor six blocks below at
        // fourteen blocks. Add steeper views without extending the range.
        (eye, -0.75),
        (eye, -0.5),
        (eye, -0.25),
        (eye, -0.1),
        (origin.center(), 0.),
        (eye, 0.),
        (eye, 0.1),
        (eye, 0.25),
    ];
    for i in 0..96 {
        let phase = if i % 12 == 0 {
            0.
        } else {
            (s.tick % 7) as f64 / 7.
        };
        let angle = (i as f64 + phase) * std::f64::consts::TAU / 96.;
        let (dz, dx) = angle.sin_cos();
        let samples = match i % 12 {
            0 if gravel => &bank_rays[..],
            n if gravel && n % 2 == 0 => &bank_rays[..6],
            _ if gravel => &bank_rays[4..],
            0 => &rays[..],
            n if n % 2 == 0 => &rays[..2],
            _ => &rays[1..],
        };
        for &(start, slope) in samples {
            let step = Vec3::new(dx, slope, dz);
            for r in 1..=48 {
                let p = start.add(step.scale(r as f64)).block();
                let Some(b) = w.block(p) else { break };
                if origin.dist_sqr(p) > 36
                    && b.breakable()
                    && !b.dangerous
                    && if gravel {
                        b.id == "gravel"
                    } else {
                        ripe(w, p, &b.id)
                    }
                {
                    hits.push((origin.dist_sqr(p), p));
                    break;
                }
                // A level ray passes over a flush beach. Probe the surface
                // below it even when the first gravel tile borders water.
                if gravel
                    && slope == 0.
                    && b.passable()
                    && origin.dist_sqr(p.down()) > 36
                    && w.block(p.down())
                        .is_some_and(|b| b.id == "gravel" && b.breakable() && !b.dangerous)
                {
                    hits.push((origin.dist_sqr(p.down()), p.down()));
                }
                if !b.passable() {
                    break;
                }
            }
        }
    }
    hits.sort_unstable();
    hits.dedup();
    let mut seen = Vec::new();
    for (_, p) in hits.into_iter().take(if gravel { 96 } else { 24 }) {
        if seen.iter().all(|q: &BlockPos| q.dist_sqr(p) > 16)
            && !near_threat(s, p.center())
            && harvestable(w, p, gravel)
            // The center of a flush block is hidden by the preceding floor.
            && (crate::clear_area::visible_target(w, eye, p)
                || (gravel && eye.y > (p.y + 1) as f64
                    && w.block(p.up()).is_some_and(|b| b.passable())
                    && line_of_sight(w, eye, p.up().bottom_center())))
        {
            seen.push(p);
            if seen.len() == 3 {
                break;
            }
        }
    }
    seen
}

impl Forage {
    /// Call during surface food scouting, after local provisioning and
    /// stair recovery. Return an exact dry stance within harvesting reach.
    pub(crate) fn field_waypoint(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        self.source_waypoint(s, w, false)
    }

    pub(crate) fn gravel_waypoint(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        self.source_waypoint(s, w, true).or_else(|| self.gravel_soil(s,w))
    }

    // A forest bank can hide a deposit under grass and one layer of dirt.
    // Only approach a loaded shallow seam if the existing local controller
    // can already prove a stair from the expected arrival. It will recompute
    // every cut on arrival using the normal campaign permission checks.
    fn gravel_soil(&mut self, s: &Snapshot, world: &dyn BlockView) -> Option<BlockPos> {
        let f = s.feet();
        if !self.allow_kitchen || !s.integrated || !can_survey(s,world,None)
            || s.health < 16. || s.food < 14 || s.hurt_time > 0 || s.damage_taken > 0.
            || s.on_fire || s.creative || s.vehicle.is_some() || s.gliding || s.screen_open
            || f.y < 48 || near_threat(s,s.pos) || s.count("iron_ingot")==0
            || s.count("gravel")+s.count("flint")+s.count("flint_and_steel")+s.count("fire_charge")>0
        { return None; }
        let view = frontier::View::new(world);
        let w = &view;
        if roofed(w,f) { return None; }
        let mut hints = Vec::new();
        // At most 96 columns, at most seven probes each on a miss.
        for i in 0..32 {
            let (dz,dx) = (i as f64 * std::f64::consts::TAU / 32.).sin_cos();
            for r in [8.,11.,14.] {
                let at = f.offset((dx*r).round() as i32,0,(dz*r).round() as i32);
                for y in -5..=1 {
                    let p = at.offset(0,y,0);
                    if !w.block(p).is_some_and(|b| b.id=="gravel" && b.breakable() && !b.avoid_break)
                        || !harvestable(w,p,true)
                    { continue; }
                    let soil = |q| w.block(q).is_some_and(|b|
                        matches!(b.id.as_str(),"grass_block"|"dirt"|"coarse_dirt"|"podzol")
                        && b.fluid==Fluid::None && !b.avoid_break);
                    if !soil(p.up()) { continue; }
                    let q = p.offset(0,if soil(p.up().up()) {3} else {2},0);
                    if q.y.abs_diff(f.y)>4 || !safe(w,q) || near_threat(s,q.center())
                        || roofed(w,q) || self.avoided(q)
                        || self.last_choice.is_some_and(|old|old.dist_sqr(q)<=16)
                        || self.surveys.iter().any(|old|old.dist_sqr(p)<=36)
                    { continue; }
                    hints.push((f.dist_sqr(q),q,p));
                    break;
                }
            }
        }
        hints.sort_unstable();
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let walk = |a,b| {
            let path = path::plan(&ctx,a,&Goal::Block(b),320);
            path.end()==Some(b) && path.moves.len()<=20 && safe_route(s,w,&path)
                && path.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()
                    && m.from.y.abs_diff(m.to.y)<=1
                    && w.block(m.to.down()).is_some_and(|b| !b.id.ends_with("_leaves")))
        };
        for (_,q,p) in hints.into_iter().take(2) {
            let mut arrival = s.clone();
            arrival.pos = q.bottom_center();
            if let Some((pin,_)) = Forage::default().shallow_gravel(&arrival,w)
                && pin.dist_sqr(p)<=4 && walk(f,q) && walk(q,f)
            {
                return self.issue_leg(f,q);
            }
        }
        None
    }

    // The local gather rejects falling support below the player. On a
    // stacked beach it may be possible to stand beside the top gravel
    // instead. The normal long-range survey deliberately skips this sphere.
    // No permission to cut here. Return one verified lower stance, then
    // let the pinned gather recheck the actual face and remaining stack.
    fn gravel_shelf(&self, s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        let origin = s.feet();
        if s.creative || s.gliding || s.on_fire || s.screen_open || s.vehicle.is_some()
            || s.hurt_time > 0 || s.food <= 6 || s.health <= 10. || near_threat(s,s.pos)
            || s.count("flint") > 0 || s.count("flint_and_steel") > 0
        { return None; }
        let view = frontier::View::new(w);
        let w = &view;
        let mut faces = Vec::new();
        for dy in [-1,-2] {
            for x in -5..=5 {
                for z in -5..=5 {
                    let p = origin.offset(x,dy,z);
                    if origin.dist_sqr(p) <= 36
                        && w.block(p).is_some_and(|b| b.id == "gravel" && b.breakable()
                            && !b.avoid_break && !b.dangerous && b.fluid == Fluid::None)
                        && w.block(p.down()).is_some_and(|b| b.id=="gravel" || sand(&b.id))
                        && w.block(p.up()).is_some_and(|b| b.passable() && b.fluid == Fluid::None)
                    {
                        faces.push((origin.dist_sqr(p),p));
                    }
                }
            }
        }
        faces.sort_unstable();
        let mut stands = Vec::new();
        for (_,p) in faces.into_iter().take(24) {
            if !harvestable(w,p,true) || near_threat(s,p.center())
                || !line_of_sight(w,s.eye(),p.up().bottom_center())
            { continue; }
            for (dx,dz) in SIDES {
                let q=p.offset(dx,0,dz);
                if self.last_choice == Some(q) || self.surveys.contains(&q)
                    || !safe(w,q) || near_threat(s,q.center())
                    || !w.block(q.down()).is_some_and(|b| b.full() && !b.falls && !b.unsafe_floor && !b.dangerous)
                    || interact::exposed_hit(w,q.bottom_center().add(s.eye().sub(s.pos)),p).is_none()
                {continue;}
                stands.push(Goal::Block(q));
            }
        }
        if stands.is_empty() {return None;}
        let mut ctx=dry_context(w);
        ctx.allow_sprint=false;
        let walk = |from,to:&Goal| {
            let path=path::plan(&ctx,from,to,192);
            path.end().filter(|&end| to.is_in_goal(end) && path.moves.len()<=8
                && safe_route(s,w,&path) && path.moves.iter().all(|m|
                    m.to.y>=origin.y-2 && m.to.y<=origin.y && m.place.is_none() && m.breaks.is_empty()
                    && matches!(m.kind,path::MoveKind::Traverse | path::MoveKind::Diagonal
                        | path::MoveKind::Ascend | path::MoveKind::Descend)))
        };
        let q=walk(origin,&Goal::Any(stands))?;
        walk(q,&Goal::Block(origin))?;
        Some(q)
    }

    /// No gravel sighting or remembered deposit. Look for a *survey*
    /// stance, without turning landscape clues into a mining target.
    pub(crate) fn gravel_valley(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<Vec<path::Move>> {
        if !can_survey(s,w,None) || s.creative || s.on_fire || s.gliding
            || s.vehicle.is_some() || s.screen_open || s.food <= 6 || s.health <= 8.
            || s.feet().y < 48 || roofed(w,s.feet()) || near_threat(s,s.pos)
            || s.count("flint") > 0 || s.count("flint_and_steel") > 0
        {
            return None;
        }
        self.record_survey(s);
        self.observe_leg(s);
        let origin = s.feet();
        let view = frontier::View::new(w);
        let w = &view;
        let eye = s.eye();
        let visible = |p: BlockPos| {
            eye.y > p.y as f64 + 1. && interact::clear_pick_in_reach(
                w,eye,p,p.center().add(Vec3::new(0.,0.499,0.)),42.)
        };
        let wet = |p: BlockPos| w.block(p).is_some_and(|b|
            b.id == "water" && matches!(b.fluid, Fluid::Water { source: true, .. }))
            && w.block(p.up()).is_some_and(|b| b.is_air()) && visible(p);
        let rock = |id: &str| matches!(id,"stone"|"andesite"|"diorite"|"granite"|"tuff");
        let mut choices = Vec::new();
        // Sample the first surface along each ray. Looking just below it
        // also catches level banks and slopes between the sampled pitches.
        for i in 0..32 {
            let (dz,dx) = (i as f64 * std::f64::consts::TAU / 32.).sin_cos();
            for slope in [0.06,0.17,0.32,0.5,0.75] {
                let step = Vec3::new(dx,-slope,dz);
                for r in 1..=32 {
                    let p = eye.add(step.scale(r as f64)).block();
                    let Some(cell) = w.block(p) else { break };
                    if !cell.passable() || cell.fluid != Fluid::None { break; }
                    if r < 10 { continue; }
                    let floor = p.down();
                    let Some(base) = w.block(floor) else { break };
                    if !base.full() || base.fluid != Fluid::None || base.unsafe_floor
                        || !(rock(&base.id) || sand(&base.id) || matches!(base.id.as_str(),
                            "grass_block"|"dirt"|"coarse_dirt"|"mud"|"clay"|"podzol"))
                        || near_threat(s,p.center())
                        || self.surveys.iter().any(|q| q.dist_sqr(p) <= 81)
                        || self.stalled.iter().any(|&(q,_)| q.dist_sqr(p) <= 64)
                        || self.avoided(p)
                    { continue; }
                    // A pair of exposed sources distinguishes a bank from
                    // a lone bucket spill. Never walk into the water itself.
                    let water = SIDES.iter().any(|&(x,z)| (1..=3).any(|n| {
                        let q = floor.offset(x*n,0,z*n);
                        wet(q) && SIDES.iter().any(|&(a,b)| wet(q.offset(a,0,b)))
                    }));
                    let drop = origin.y - p.y;
                    let priority = if water {
                        0
                    } else if drop >= 2 && rock(&base.id) && SIDES.iter().any(|&(x,z)| {
                        let q = floor.offset(x,0,z);
                        w.block(q).is_some_and(|b| rock(&b.id)) && visible(q)
                    }) {
                        1
                    } else if drop >= 4 && p.y >= 60 {
                        2
                    } else { continue };
                    if safe(w,p) && !roofed(w,p) && visible(floor) {
                        // An 18-block leg can retrace a bank while missing
                        // its previous endpoint by just over nine blocks.
                        // Favor new ground over an exact stride. Retain
                        // backward routes as a fallback at a dead end.
                        let outbound = p.bottom_center().sub(origin.bottom_center()).horizontal().normalize();
                        let turn = self.bearing.map_or(0, |heading|
                            ((1. - heading.dot(outbound).clamp(-1.,1.)) * 6.).round() as i32);
                        let clearance = self.surveys.iter().rev().take(16)
                            .filter(|q| q.dist_sqr(origin) > 16)
                            .map(|q| q.bottom_center().sub(p.bottom_center()).horizontal_length() as i32)
                            .min().unwrap_or(24);
                        let overlap = (22 - clearance).max(0);
                        let stale = clearance < 15 && turn > 6;
                        choices.push((stale,priority,turn + overlap,-drop.min(12),(r-18i32).abs(),p));
                    }
                }
            }
        }
        choices.sort_unstable();
        let mut tried = Vec::new();
        let mut ctx = dry_context(w);
        ctx.allow_sprint = false;
        let walk = |from,to| {
            let route = path::plan(&ctx,from,&Goal::Block(to),720);
            (route.end() == Some(to) && route.moves.len() <= 42 && safe_route(s,w,&route)
                && route.moves.iter().all(|m| m.breaks.is_empty() && m.place.is_none()
                    && matches!(m.kind,path::MoveKind::Traverse|path::MoveKind::Diagonal
                        |path::MoveKind::Descend|path::MoveKind::Ascend)
                    && m.from.y.abs_diff(m.to.y) <= 1))
                .then_some(route.moves)
        };
        for (_,_,_,_,_,p) in choices {
            if tried.iter().any(|q: &BlockPos| q.dist_sqr(p) <= 16) { continue; }
            tried.push(p);
            if let Some(moves) = walk(origin,p) && walk(p,origin).is_some() {
                self.issue_leg(origin,p)?;
                self.bearing = Some(p.bottom_center().sub(origin.bottom_center()).horizontal().normalize());
                return Some(moves);
            }
            if tried.len() >= 4 { break; }
        }
        None
    }

    fn source_waypoint(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        gravel: bool,
    ) -> Option<BlockPos> {
        let origin = if gravel { s.feet() } else { survey_feet(s, w) };
        if !can_survey_from(s, w, None, origin) {
            return None;
        }
        self.record_survey(s);
        if gravel && let Some(q)=self.gravel_shelf(s,w) {
            self.last_choice=Some(q);
            return Some(q);
        }
        let ctx = dry_context(w);
        for p in sightings(s, w, gravel) {
            // Don't keep returning to a field the local planner passed over.
            if self.surveys.iter().any(|q| q.dist_sqr(p) <= 36)
                || self.last_choice.is_some_and(|q| q.dist_sqr(p) <= 9)
            {
                continue;
            }
            let mut stands = Vec::new();
            // Prefer a stable lip to standing on a falling beach. Only the
            // cardinal neighbours can expose the pinned cap from above.
            if gravel && w.block(p.down()).is_some_and(|b| b.id == "gravel") {
                for (dx,dz) in SIDES {
                    let q = p.offset(dx,1,dz);
                    if shallow::cap_lip(s,w,p,q) { stands.push(Goal::Block(q)); }
                }
            }
            let heights: &[i32] = if !gravel {
                &[0, -1]
            } else if w.block(p.down()).is_some_and(|b| b.falls) {
                &[0, -1, -2]
            } else {
                &[0, -1, -2, 1]
            };
            let diagonals = [(1, 1), (-1, 1), (1, -1), (-1, -1)];
            for (x, z) in SIDES
                .into_iter()
                .chain(diagonals.into_iter().filter(|_| gravel))
            {
                for r in 1..=2 {
                    for &y in heights {
                        let q = p.offset(x * r, y, z * r);
                        let eye = q.bottom_center().add(s.eye().sub(s.pos));
                        if safe(w, q)
                            && !near_threat(s, q.center())
                            && interact::exposed_hit(w, eye, p).is_some()
                        {
                            stands.push(Goal::Block(q));
                        }
                    }
                }
            }
            if stands.is_empty() {
                continue;
            }
            let route = path::plan(&ctx, origin, &Goal::Any(stands), 800);
            if safe_route(s, w, &route)
                && let Some(last) = route.moves.last()
                && (!gravel || last.to.y != p.y+1 || !w.block(p.down()).is_some_and(|b| b.id=="gravel")
                    || safe_route(s,w,&path::plan(&ctx,last.to,&Goal::Block(s.feet()),800)))
            {
                self.last_choice = Some(last.to);
                return self.last_choice;
            }
        }
        None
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
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        (sim.snapshot(), sim.world)
    }

    #[test]
    fn visible_river_outranks_an_empty_stone_valley_and_does_not_loop() {
        let (s,mut w) = fixture();
        let f = s.feet();
        for x in 1..=28 {
            for z in -5..=5 {
                for d in 1..=x.min(4) {
                    w.set(f.offset(-x,-d,z),"air");
                }
            }
        }
        let stone = Forage::default().gravel_valley(&s,&w).unwrap();
        assert!(stone.last().unwrap().to.x < 0);
        for x in 18..=19 { w.set(f.offset(x,-1,0),"water"); }
        let mut scout = Forage::default();
        let route = scout.gravel_valley(&s,&w).unwrap();
        let end = route.last().unwrap().to;
        assert!(end.x >= 15 && end.y == f.y && safe(&w,end));
        assert!(route.iter().all(|m| m.breaks.is_empty() && m.place.is_none() && !m.sprint));
        // A refusal to move must not repeatedly target the same shoreline.
        let alternate = scout.gravel_valley(&s,&w).unwrap();
        assert!(alternate.last().unwrap().to.x < 0);
        let mut arrived = s.clone();
        arrived.pos = end.bottom_center();
        assert!(scout.gravel_valley(&arrived,&w)
            .is_none_or(|moves| moves.last().unwrap().to.dist_sqr(end) > 81));
    }

    #[test]
    fn gravel_survey_prefers_an_unvisited_bank_but_keeps_a_dry_retreat() {
        for sign in [-1, 1] {
            let (s,mut w) = fixture();
            let f = s.feet();
            // The back bank is one ideal stride away, but adjacent to
            // the ground just surveyed. The forward bank is farther.
            for x in [-19,-18,24,25] {
                w.set(f.offset(sign*x,-1,0),"water");
            }
            let run = |w: &GridWorld| {
                let mut scout = Forage::default();
                let mut prior = s.clone();
                prior.pos = f.offset(-16*sign,0,11).bottom_center();
                scout.record_survey(&prior);
                scout.bearing = Some(Vec3::new(sign as f64,0.,0.));
                scout.gravel_valley(&s,w).unwrap().last().unwrap().to
            };
            assert!((run(&w).x - f.x)*sign > 0);
            for x in [24,25] { w.set(f.offset(sign*x,-1,0),"stone"); }
            assert!((run(&w).x - f.x)*sign < 0);
        }
    }

    #[test]
    fn valley_needs_real_sight_dry_return_and_an_unfinished_flint_goal() {
        let (mut s,mut w) = fixture();
        let f = s.feet();
        let scout = |s: &Snapshot,w: &GridWorld| Forage::default().gravel_valley(s,w);
        let a = f.offset(16,-1,0);
        w.set(a,"water");
        w.set(a.offset(1,0,0),"water[level=1]");
        assert!(scout(&s,&w).is_none());
        w.set(a.offset(1,0,0),"water");
        assert!(scout(&s,&w).is_some());
        w.set(f.offset(8,0,0),"stone");
        w.set(f.offset(8,1,0),"stone");
        assert!(scout(&s,&w).is_none(), "hidden behind a ridge");
        w.set(f.offset(8,0,0),"air");
        w.set(f.offset(8,1,0),"air");
        s.inventory[0] = Some(Item::new("flint",1));
        assert!(scout(&s,&w).is_none());
        s.inventory[0] = None;
        for z in -40..=40 {
            w.set(f.offset(8,-1,z),"lava");
        }
        assert!(scout(&s,&w).is_none(), "no edit-free dry crossing");
    }

    #[test]
    fn valley_rejects_a_cliff_but_follows_a_visible_grassy_slope() {
        let (s,mut w) = fixture();
        let f = s.feet();
        for x in 1..=36 {
            for z in -36..=36 {
                for y in -4..=-1 { w.set(f.offset(x,y,z),"air"); }
                w.set(f.offset(x,-5,z),"grass_block");
            }
        }
        assert!(Forage::default().gravel_valley(&s,&w).is_none());
        for x in 1..=3 {
            for z in -1..=1 {
                for y in -4..=-x-1 { w.set(f.offset(x,y,z),"stone"); }
            }
        }
        let route = Forage::default().gravel_valley(&s,&w).unwrap();
        assert_eq!(route.last().unwrap().to.y,f.y-4);
        assert!(route.iter().all(|m| m.to.y.abs_diff(m.from.y) <= 1));
    }

    #[test]
    fn soil_probe_limits_empty_hillside_reads_and_skips_stocked_scouts() {
        use std::cell::Cell;
        struct Count(GridWorld,Cell<usize>);
        impl BlockView for Count {
            fn block(&self,p:BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get()+1);
                self.0.block(p)
            }
        }
        let (mut s,w)=fixture();
        let w=Count(w,Cell::new(0));
        s.integrated=true;
        s.inventory[0]=Some(Item::new("iron_ingot",1));
        let mut scout=Forage::default();
        scout.allow_kitchen=true;
        assert_eq!(scout.gravel_soil(&s,&w),None);
        assert!((600..=700).contains(&w.1.get()));
        for id in ["flint","gravel","flint_and_steel","fire_charge"] {
            w.1.set(0);
            s.inventory[1]=Some(Item::new(id,1));
            assert_eq!(scout.gravel_soil(&s,&w),None);
            assert!(w.1.get()<=5);
        }
    }

    #[test]
    fn approach_soil_covered_forest_seam_only_for_a_verified_local_stair() {
        for (dx,dz) in SIDES {
            let (mut s,mut w)=fixture();
            s.integrated=true;
            s.inventory[0]=Some(Item::new("iron_ingot",1));
            s.inventory[1]=Some(Item::new("stone_pickaxe",1));
            let f=s.feet();
            let p=f.offset(-6*dx-9*dz,0,9*dx-6*dz);
            let q=p.offset(0,3,0);
            // Same vertical section as the birch bank, rotated. Broad
            // soil treads lead to a buried patch outside the local sphere.
            for x in -17i32..=17 {
                for z in -17i32..=17 {
                    let rise=(x.abs().max(z.abs())-2).clamp(0,3);
                    for h in 0..rise { w.set(f.offset(x,h,z),if h+1==rise {"grass_block"}else{"dirt"}); }
                }
            }
            w.set(p,"gravel");
            let mut scout=Forage::default();
            assert_eq!(scout.gravel_soil(&s,&w),None);
            scout.allow_kitchen=true;
            assert_eq!(scout.gravel_waypoint(&s,&w),Some(q));
            assert_eq!(scout.gravel_waypoint(&s,&w),None);
            s.pos=q.bottom_center();
            assert_eq!(scout.shallow_gravel(&s,&w).unwrap().0,p);
            s.pos=f.bottom_center();
            for (bad,id) in [(p.down(),"air"),(p.up(),"water"),(p.offset(1,0,0),"lava"),
                             (q,"birch_log"),(q.down(),"sand")] {
                let mut altered=w.clone();
                altered.set(bad,id);
                let mut probe=Forage::default();
                probe.allow_kitchen=true;
                assert_eq!(probe.gravel_soil(&s,&altered),None,"{bad:?} {id}");
            }
        }
    }

    #[test]
    fn gravel_search_approaches_top_of_dry_bank_only() {
        let (s, mut w) = fixture();
        let p = s.feet().offset(16, 0, 0);
        w.set(p, "gravel");
        w.set(p.up(), "gravel");
        assert_eq!(Forage::default().field_waypoint(&s, &w), None);
        assert!(
            Forage::default()
                .gravel_waypoint(&s, &w)
                .unwrap()
                .dist_sqr(p)
                <= 5
        );
        w.set(p.up().offset(0, 0, 1), "lava");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
    }

    #[test]
    fn flush_beach_skips_wet_edge_and_hands_dry_gravel_to_gather() {
        let (mut s, mut w) = fixture();
        let edge = s.feet().offset(14, -1, 0);
        let p = edge.offset(1, 0, 0);
        w.set(edge.offset(-1, 0, 0), "water");
        w.set(edge, "gravel");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
        w.set(p, "gravel");
        let q = Forage::default().gravel_waypoint(&s, &w).unwrap();
        assert!(safe(&w, q));
        assert_eq!(q.y, p.y + 1);
        s.pos = q.bottom_center();
        assert!(interact::exposed_hit(&w, s.eye(), p).is_some());
        let args = Json::obj()
            .with("goal", "resource")
            .with("item", "flint")
            .with("count", 1)
            .with("allowBreak", true)
            .with("pinnedGather", true);
        let plan = progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
        assert_eq!(
            plan.get("next").unwrap().get("observedAt"),
            Some(&Json::from(p.arr())),
            "{plan}"
        );
    }

    #[test]
    fn local_stacked_beach_uses_a_dry_side_step_then_hands_off_to_real_gather() {
        for sign in [-1,1] {
            let (mut s,mut w)=fixture();
            let p=s.feet().offset(4*sign,-1,0);
            let shelf=p.offset(-sign,0,0);
            w.set(p,"gravel");
            w.set(p.down(),"gravel");
            w.set(shelf,"air");
            let args=Json::obj().with("goal","resource").with("item","flint")
                .with("pinnedGather",true).with("allowBreak",true);
            let events=EventStore::new("shelf".into());
            let before=progression::plan(&s,&w,&events,&args);
            assert_eq!(before.get("next").unwrap().s("kind"),Some("scout"),"{before}");
            let mut f=Forage::default();
            assert_eq!(f.gravel_waypoint(&s,&w),Some(shelf));
            assert_eq!(f.gravel_waypoint(&s,&w),None);
            s.pos=shelf.bottom_center();
            let after=progression::plan(&s,&w,&events,&args);
            assert_eq!(after.get("next").unwrap().get("observedAt"),Some(&Json::from(p.arr())),"{after}");
        }
    }

    #[test]
    fn local_shelf_rejects_wet_suspended_hidden_and_unsafe_gravel() {
        let (s,mut w)=fixture();
        let p=s.feet().offset(4,-1,0);
        let shelf=p.offset(-1,0,0);
        w.set(p,"gravel");
        w.set(p.down(),"gravel");
        w.set(shelf,"air");
        for (q,id) in [(p.up(),"water"), (p.offset(1,0,0),"water"),
            (p.down().down(),"air"),(shelf.down(),"gravel"),(shelf,"lava"),
            (s.feet().offset(2,0,0),"stone")] {
            let mut bad=w.clone();
            bad.set(q,id);
            assert_eq!(Forage::default().gravel_waypoint(&s,&bad),None,"{q:?} {id}");
        }
    }

    #[test]
    fn downhill_gravel_requires_a_visible_face_and_a_returnable_slope() {
        let (s, mut w) = fixture();
        let f = s.feet();
        let p = f.offset(14, -6, 0);
        for x in 1..=18 {
            for z in -3..=3 {
                for depth in 1..=x.min(5) {
                    w.set(f.offset(x, -depth, z), "air");
                }
            }
        }
        w.set(p, "gravel");
        let q = Forage::default().gravel_waypoint(&s, &w).unwrap();
        assert_eq!(q.y, p.y + 1);
        assert!(interact::exposed_hit(&w, q.bottom_center().add(s.eye().sub(s.pos)), p).is_some());
        w.set(p.offset(1, 0, 0), "water");
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
        w.set(p.offset(1, 0, 0), "stone");
        for y in -5..=2 {
            w.set(f.offset(7, y, 0), "stone");
        }
        assert_eq!(Forage::default().gravel_waypoint(&s, &w), None);
    }

    #[test]
    fn raised_gravel_needs_support_sight_and_a_dry_route() {
        let (mut s, mut w) = fixture();
        let p = s.feet().offset(10, 2, 0);
        w.set(p, "gravel");
        w.set(p.down(), "gravel");
        let scout = |w: &GridWorld| Forage::default().gravel_waypoint(&s, w);
        assert_eq!(scout(&w), None);
        w.set(p.down().down(), "stone");
        let q = scout(&w).unwrap();
        assert_eq!(q.y, p.y - 2);
        let wall = s.feet().offset(5, 2, 0);
        w.set(wall, "stone");
        assert_eq!(scout(&w), None);
        w.set(wall, "air");
        w.limit = 20;
        for z in -20..=20 {
            for x in 4..=6 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        assert_eq!(scout(&w), None);
        s.pos = q.bottom_center();
        assert!(interact::exposed_hit(&w, s.eye(), p).is_some());
    }

    #[test]
    fn stair_and_slab_approaches_reach_a_ripe_field_from_dry_farmland() {
        for (floor,dy) in [
            ("sandstone_stairs[half=bottom,facing=west,shape=outer_right,waterlogged=false]",0.5),
            ("smooth_sandstone_slab[type=bottom]",0.5),
            ("farmland[moisture=7]",0.0625),
        ] {
            let (mut s,mut w) = fixture();
            let start = s.feet();
            let crop = start.offset(16,0,0);
            w.set(start.down(),floor);
            s.pos = start.bottom_center().add(Vec3::new(0.37,-dy,0.48));
            for x in 1..=17 {
                for z in -2..=2 {
                    w.set(start.offset(x,-1,z),"farmland[moisture=7]");
                }
            }
            w.set(crop,"carrots[age=7]");
            let q = Forage::default().field_waypoint(&s,&w).unwrap_or_else(||panic!("{floor}"));
            assert_eq!(q.y,crop.y);
            assert!(q.dist_sqr(crop) <= 4);
            s.pos = q.bottom_center().add(Vec3::new(0.,-0.0625,0.));
            assert_eq!(survey_feet(&s,&w),q);
            let args = Json::obj().with("goal","food").with("pinnedGather",true);
            let plan = progression::plan(&s,&w,&EventStore::new("field".into()),&args);
            assert_eq!(plan.get("next").unwrap().get("observedAt"),Some(&Json::from(crop.arr())),"{plan}");
        }
    }

    #[test]
    fn distant_food_hands_off_to_pinned_gather_without_repeat_walks() {
        for state in [
            "minecraft:carrots[age=7]",
            "potatoes[age=7]",
            "beetroots[age=3]",
            "wheat[age=7]",
            "melon",
            "hay_block[axis=y]",
        ] {
            let (mut s, mut w) = fixture();
            let p = s.feet().offset(28, 0, 0);
            w.set(p, state);
            let mut f = Forage::default();
            let q = f.field_waypoint(&s, &w).unwrap();
            assert_eq!(f.field_waypoint(&s, &w), None);
            s.pos = q.bottom_center();
            assert_eq!(f.field_waypoint(&s, &w), None);
            let args = Json::obj().with("goal", "food").with("pinnedGather", true);
            let plan = progression::plan(&s, &w, &EventStore::new("qa".into()), &args);
            assert_eq!(
                plan.get("next").unwrap().s("tool"),
                Some("baritone.mine"),
                "{state}: {plan}"
            );
        }
    }

    #[test]
    fn bypass_a_threatened_route_and_remember_the_visited_field() {
        let (mut s, mut w) = fixture();
        let near = s.feet().offset(24, 0, 0);
        let far = s.feet().offset(0, 0, -32);
        w.set(near, "hay_block");
        w.set(far, "carrots[age=7]");
        w.set(far.down(), "farmland[moisture=7]");
        s.entities.push(EntityInfo {
            alive: true,
            hostile: true,
            pos: s.feet().offset(12, 0, 0).center(),
            ..Default::default()
        });
        let mut f = Forage::default();
        let start = s.pos;
        let q = f.field_waypoint(&s, &w).unwrap();
        assert!(q.dist_sqr(far) <= 5);
        s.pos = q.bottom_center();
        f.record_survey(&s);
        s.pos = start;
        f.last_choice = None;
        assert_eq!(f.field_waypoint(&s, &w), None);
        s.entities.clear();
        assert!(f.field_waypoint(&s, &w).unwrap().dist_sqr(near) <= 5);
    }

    #[test]
    fn ignore_unusable_hidden_and_unreachable_food() {
        let (s, mut w) = fixture();
        let p = s.feet().offset(24, 0, 0);
        let scout = |w: &GridWorld| Forage::default().field_waypoint(&s, w);
        for state in [
            "chest",
            "pumpkin",
            "wheat",
            "carrots[age=6]",
            "beetroots[age=2]",
            "sweet_berry_bush[age=3]",
        ] {
            w.set(p, state);
            assert_eq!(scout(&w), None);
        }
        w.set(p, "hay_block");
        w.limit = 20;
        assert_eq!(scout(&w), None);
        w.limit = 32;
        w.set(p.offset(0, 0, 1), "water");
        assert_eq!(scout(&w), None);
        w.set(p.offset(0, 0, 1), "air");
        w.set(s.feet().offset(8, 1, 0), "stone");
        assert_eq!(scout(&w), None);
        w.set(s.feet().offset(8, 1, 0), "air");
        assert!(scout(&w).is_some());
        for z in -32..=32 {
            for x in 12..=15 {
                w.set(BlockPos::new(x, 63, z), "water");
            }
        }
        assert_eq!(scout(&w), None);
    }
}
