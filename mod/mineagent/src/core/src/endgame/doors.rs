//! Follow a dry corridor through an observed stronghold doorway. A click
//! does not authorize walking through a closed door.
use super::*;
mod entrances;

#[derive(Clone, Copy)]
struct Attempt {
    door: BlockPos,
    tries: u8,
    click: Option<u64>,
    stepped_back: bool,
    rays: usize,
}

#[derive(Default)]
pub(super) struct Doors {
    attempt: Option<Attempt>,
    entrances: Vec<entrances::Entrance>,
    alignment: Option<(BlockPos, u64)>,
    crossing: Option<(BlockPos, BlockPos, u64)>,
    arrival: Option<(BlockPos, BlockPos, u64)>,
    recess: Option<(BlockPos, BlockPos, u64)>,
    rim_walk: Option<(BlockPos, BlockPos, u64)>,
    recent: std::collections::VecDeque<(BlockPos, u64)>,
    // First successful exit and timestamp of a completed round trip.
    passages: std::collections::VecDeque<(BlockPos, BlockPos, Option<u64>)>,
}

fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    state
        .split(['[', ',', ']'])
        .filter_map(|s| s.trim().split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}

fn masonry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "stone_bricks" | "mossy_stone_bricks" | "cracked_stone_bricks"
        )
    })
}

// These variants have the same solid top. Walking and pressing a button
// do not mine the block. The jamb itself still needs ordinary masonry.
fn footing(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| matches!(
        b.id.strip_prefix("infested_").unwrap_or(&b.id),
        "stone_bricks" | "mossy_stone_bricks" | "cracked_stone_bricks"
    ))
}

// Strongholds can intersect a mineshaft that cuts the last floor
// block on either side of an oak door. Require a reversible one-step
// descent onto dry stone and standing headroom for the jump back.
fn recessed_tread(w:&dyn BlockView, p:BlockPos)->bool {
    dry(w,p.down())
        && w.block(p.down().down()).is_some_and(|b| matches!(b.id.as_str(),"stone"|"deepslate"|"tuff"))
        && w.block(p.up()).is_some_and(|b| b.passable() && b.fluid==Fluid::None)
        && [(1,0),(-1,0),(0,1),(0,-1)].into_iter().all(|(dx,dz)|
            (-1..=1).all(|dy|w.block(p.offset(dx,dy,dz)).is_some_and(|b| !b.dangerous && b.fluid==Fluid::None)))
}

fn face(x: i32, z: i32) -> &'static str {
    match (x, z) {
        (1, 0) => "east",
        (-1, 0) => "west",
        (0, 1) => "south",
        _ => "north",
    }
}

// The adapter classifies a stair by its highest surface. At the foot
// of a straight flight the player can instead be on the low half, two
// blocks from an iron door and level with the operating button.
fn falling_tread(w:&dyn BlockView, f:BlockPos, dx:i32, dz:i32)->bool {
    w.block(f).is_some_and(|b|b.id=="cobblestone_stairs" && b.fluid==Fluid::None)
        && w.state_string(f).is_some_and(|state|
            property(&state,"half")==Some("bottom")
            && property(&state,"shape")==Some("straight")
            && property(&state,"facing")==Some(face(-dx,-dz))
            && property(&state,"waterlogged")==Some("false"))
        && gallery::stair_center(w,f.up())
        && footing(w,f.down()) && dry(w,f.offset(dx,0,dz))
        && footing(w,f.offset(dx,-1,dz))
}

// Require the wall-mounted button on each side of the same brick jamb.
// Neither a dangling button nor a lone switch is evidence of a return path.
fn buttons(w: &dyn BlockView, door: BlockPos, x: i32, z: i32) -> Option<BlockPos> {
    for sign in [-1, 1] {
        let jamb = door.offset(z * sign, 1, -x * sign);
        if !masonry(w, jamb) {
            continue;
        }
        if [-1, 1].into_iter().all(|k| {
            let p = jamb.offset(x * k, 0, z * k);
            w.block(p).is_some_and(|b| b.id == "stone_button")
                && w.state_string(p).is_some_and(|state| {
                    property(&state, "face") == Some("wall")
                        && property(&state, "facing") == Some(face(x * k, z * k))
                        && property(&state, "powered") == Some("false")
                })
        }) {
            return Some(jamb.offset(-x, 0, -z));
        }
    }
    None
}

impl Doors {
    fn crossed(&mut self, p: BlockPos, exit: BlockPos, tick: u64) {
        if let Some((_, first, returned)) = self.passages.iter_mut().find(|e| e.0 == p) {
            if *first != exit {
                *returned = Some(tick);
            }
        } else {
            if self.passages.len() == 16 {
                self.passages.pop_front();
            }
            self.passages.push_back((p, exit, None));
        }
    }

    // Avoid volunteering for a second tour of a visited wing. A return
    // through the same door from inside, or operating it directly at the
    // threshold while retracing a route, remains possible.
    fn toured(&self, p: BlockPos, from: BlockPos, tick: u64) -> bool {
        self.passages.iter().any(|&(door, first, returned)| {
            door == p
                && returned.and_then(|t| tick.checked_sub(t)).is_some_and(|dt| dt < 1200)
                && (first.x - p.x) * (from.x - p.x) + (first.z - p.z) * (from.z - p.z) < 0
        })
    }

    fn pause(&mut self, p: BlockPos, tick: u64) {
        self.attempt = None;
        self.forget(p);
        if self.arrival.is_some_and(|(q, _, _)| q == p) { self.arrival = None; }
        if self.recent.len() >= 12 {
            self.recent.pop_front();
        }
        self.recent.push_back((p, tick));
    }

    // A successful button crossing can end in a short blind stair. The
    // normal pause prevents a bounce, but need not strand us on the far
    // side after checking the other legs. Never reopen a failed attempt.
    pub(super) fn return_from_dead_end(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let (p, exit, tick) = self.arrival?;
        let (dx, dz) = (exit.x-p.x, exit.z-p.z);
        if !(60..400).contains(&s.tick.checked_sub(tick)?)
            || self.crossing.is_some() || self.attempt.is_some()
            || ![exit, exit.offset(dx, 0, dz)].contains(&s.feet())
            || !self.recent.contains(&(p,tick))
            || ![p, p.up()].into_iter().all(|q| {
                w.block(q).is_some_and(|b| b.id == "iron_door")
                    && w.state_string(q).is_some_and(|v| property(&v,"open") == Some("false"))
            })
            || buttons(w,p,-dx,-dz).is_none()
        {
            return None;
        }
        self.recent.retain(|&v| v != (p,tick));
        // Delegate to the ordinary controller, including its live safety,
        // look, click, and subsequent open-pulse checks.
        if let Some(step) = self.next(s,w) {
            self.arrival = None;
            return Some(step);
        }
        if self.arrival.is_some() {
            self.recent.push_back((p,tick));
        }
        None
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        let on_stair = !dry(w,f);
        if !s.on_ground
            || s.in_water
            || s.eye_in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || on_stair && (s.pos.y - f.y as f64 - 0.5).abs()>0.01
            || !footing(w, f.down())
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 49.
            })
        {
            return None;
        }
        if self.crossing.is_none() && self.attempt.is_some_and(|a|a.door.dist_sqr(f)>9) { self.attempt=None; }
        self.recent
            .retain(|&(_, t)| s.tick >= t && s.tick - t < 400);
        // Only operate from the threshold, with a brick floor and a clear,
        // supported landing immediately across. Leave long approaches to
        // the ordinary corridor search.
        for distance in [1, 2] {
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let p = f.offset(x * distance, 0, z * distance);
                let near = p.offset(-x,0,-z);
                let exit = p.offset(x, 0, z);
                if on_stair && (distance!=2 || !falling_tread(w,f,x,z)
                    || !w.block(p).is_some_and(|b|b.id=="iron_door")) {continue;}
                if self.recent.iter().any(|&(q, _)| q == p)
                    || !footing(w, p.down())
                    || !w.block(p).is_some_and(|b| matches!(b.id.as_str(),"oak_door"|"iron_door"))
                    || !stronghold_visible(s, w, p.up())
                {
                    continue;
                }
                let Some(door) = w.block(p) else {
                    continue;
                };
                if !matches!(door.id.as_str(), "oak_door" | "iron_door")
                    || !w.block(p.up()).is_some_and(|b| b.id == door.id)
                {
                    continue;
                }
                let step_in = distance == 2 && !dry(w, near);
                let step_out = !dry(w, exit);
                if step_in && !recessed_tread(w,near)
                    || step_out && !recessed_tread(w,exit)
                    || !step_out && !footing(w,exit.down())
                    || (step_in || step_out) && (door.id!="oak_door"
                        || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                            && e.pos.distance_sqr(exit.center()) <49.)) {continue;}
                let (Some(lo), Some(hi)) = (w.state_string(p), w.state_string(p.up())) else {
                    continue;
                };
                let facing = property(&lo, "facing");
                if property(&lo, "half") != Some("lower")
                    || property(&hi, "half") != Some("upper")
                    || facing != property(&hi, "facing")
                    || (facing != Some(face(x, z)) && facing != Some(face(-x, -z)))
                    || property(&lo, "open") != property(&hi, "open")
                {
                    continue;
                }
                if property(&lo, "open") == Some("true") {
                    if !dry(w, p) || self.attempt.is_none_or(|a| a.door != p) {
                        continue;
                    }
                    self.pause(p, s.tick);
                    if step_in || step_out {
                        let to=if step_out {exit.down()} else {exit};
                        let step = checked_leg(s,w,to,false,|r| r.moves.len()==(distance + 1) as usize
                            && r.moves.iter().any(|m|m.to==p))?;
                        self.recess = step_out.then_some((p, to, s.tick));
                        return Some(step);
                    }
                    let (tool, args) = travel(exit);
                    return Some((tool, args.with("allowSprint", false)));
                }
                if property(&lo, "open") != Some("false") {
                    continue;
                }
                let mut attempt = self.attempt.filter(|a| a.door == p).unwrap_or(Attempt {
                    door: p, tries: 0, click: None, stepped_back: false, rays: 0,
                });
                if attempt.click.is_some_and(|t| s.tick >= t && s.tick - t < 8) {
                    return Some(observe());
                }
                if attempt.tries >= 5 {
                    self.pause(p, s.tick);
                    continue;
                }
                let use_at = if door.id == "oak_door" {
                    p.up()
                } else {
                    let Some(button) = buttons(w, p, x, z) else {
                        continue;
                    };
                    // From directly beside the button there is no usable ray
                    // to its outer face. Take one dry step back for the click.
                    if distance == 1 {
                        let back = f.offset(-x, 0, -z);
                        if !dry(w, back) || !footing(w, back.down()) {
                            continue;
                        }
                        // One completed navigation handoff must leave us on
                        // the approach tile. Do not keep dispatching a stalled leg.
                        if attempt.stepped_back {
                            self.pause(p, s.tick);
                            continue;
                        }
                        attempt.stepped_back = true;
                        self.attempt = Some(attempt);
                        let (tool, args) = travel(back);
                        return Some((tool, args.with("allowSprint", false)));
                    }
                    button
                };
                let args = xyz(use_at).with("face", face(-x, -z));
                let Some((result, c)) = crate::utility::command("world.use_block", &args, s, w)
                else {
                    continue;
                };
                // The generic tool checks the outer face of a full cube.
                // A button recessed into the wall sits 14/16 farther back,
                // where it can be visible around the near edge of the jamb.
                let recessed = door.id == "iron_door" && result.s("error") == Some("occluded");
                if result.get("error").is_some() && !recessed {
                    continue;
                }
                if s.held().is_some_and(|i| !i.short().ends_with("_pickaxe")) {
                    let item = s
                        .inventory
                        .iter()
                        .take(36)
                        .flatten()
                        .find(|i| i.count > 0 && i.short().ends_with("_pickaxe"))?;
                    attempt.tries += 1;
                    self.attempt = Some(attempt);
                    return Some((
                        "inventory.ensure_hotbar".into(),
                        Json::obj().with("item", item.id.as_str()),
                    ));
                }
                if door.id == "iron_door" && !c.use_click {
                    // Buttons occupy only the inner two sixteenths of the cell.
                    let center = use_at
                        .center()
                        .add(Vec3::new(x as f64 * 0.375, 0., z as f64 * 0.375));
                    let reach = if s.block_reach > 0. {
                        s.block_reach.min(4.5)
                    } else {
                        4.5
                    };
                    // Shift toward the aisle and above/below centre, staying
                    // inside the button face on either side of the corridor.
                    // The last aim must still get a chance to produce a click.
                    let inward = p.offset(-x, 1, -z).center().sub(use_at.center());
                    let aims = [
                        center,
                        center.add(inward.scale(0.125)),
                        center.add(inward.scale(0.0625)).add(Vec3::new(0., 0.0625, 0.)),
                        center.add(inward.scale(0.0625)).add(Vec3::new(0., -0.0625, 0.)),
                    ];
                    let clear = |at| crate::interact::clear_pick_in_reach(w, s.eye(), use_at, at, reach);
                    if recessed
                        && aims.iter().copied().any(clear)
                        && matches!(s.crosshair,
                        Some(crate::snapshot::Crosshair::Block { pos, face })
                        if pos == use_at && face == [-x, 0, -z])
                    {
                        // Preserve the verified rotation. The next observation
                        // must still confirm both halves of the open door.
                        attempt.tries += 1;
                        attempt.click = Some(s.tick);
                        self.crossing = Some((p, exit, s.tick));
                        self.attempt = Some(attempt);
                        return Some(("player.interact_crosshair".into(), Json::obj()));
                    }
                    let Some((index, at)) = aims.into_iter().enumerate()
                        .skip(attempt.rays).find(|&(_, at)| clear(at))
                    else {
                        self.pause(p, s.tick);
                        continue;
                    };
                    attempt.rays = index + 1;
                    self.attempt = Some(attempt);
                    let (yaw, pitch) = crate::geom::look_angles(s.eye(), at);
                    return Some((
                        "player.look".into(),
                        Json::obj().with("yaw", yaw).with("pitch", pitch),
                    ));
                }
                attempt.tries += 1;
                attempt.click = c.use_click.then_some(s.tick);
                if door.id == "iron_door" && c.use_click {
                    self.crossing = Some((p, exit, s.tick));
                }
                self.attempt = Some(attempt);
                return Some(("world.use_block".into(), args));
            }
        }
        if on_stair {return None;}
        self.align_threshold(s,w)
    }

    // The ordinary room scan excludes the adjacent upper tread as too
    // close. At an undercut threshold this can send us back through the
    // door before the new room is visible from floor level. Spend the
    // crossing receipt once, only on a witnessed rise straight ahead.
    pub(super) fn leave_recess(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let previous = self.rim_walk.take();
        let Some((door, low, tick)) = self.recess.take() else {
            let (door, rim, tick) = previous?;
            if s.feet() != rim || !s.on_ground || s.tick.checked_sub(tick)? > 60
                || s.health < 12. || s.hurt_time > 0 || s.using_item || s.menu.is_some()
                || s.screen_open || s.in_water || s.in_lava || s.on_fire || s.vehicle.is_some()
                || self.attempt.is_some() || self.crossing.is_some()
                || !footing(w,rim.down()) || !dry(w,rim)
            { return None; }
            // The lower tread cannot see the corridor floor. Give the
            // grounded rim exactly one look straight ahead before a distant
            // remembered door wins. Do not cross another door, approach a
            // pack or assume an unseen continuation behind a corner.
            let (dx,dz) = ((rim.x-door.x).signum(), (rim.z-door.z).signum());
            let contested = |p: BlockPos| s.entities.iter().any(|e|
                e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(p.center()) < 49.);
            if contested(rim) { return None; }
            let mut length = 0;
            for n in 1..=8 {
                let q = rim.offset(n*dx,0,n*dz);
                if contested(q) || !footing(w,q.down()) || !dry(w,q)
                    || ![q,q.up()].into_iter().all(|p| w.block(p).is_some_and(|b| b.is_air()))
                    || !stronghold_visible(s,w,q.down())
                { break; }
                length = n;
            }
            if length < 2 { return None; }
            let end = rim.offset(length*dx,0,length*dz);
            return checked_leg(s,w,end,false,|r| !gallery::runs_into_pack(s,w,r)
                && r.moves.len() == length as usize
                && r.moves.iter().all(|m| m.to == m.from.offset(dx,0,dz)));
        };
        let dx = low.x - door.x;
        let dz = low.z - door.z;
        let rim = low.offset(dx, 1, dz);
        if s.feet() != low || !s.on_ground || s.tick.checked_sub(tick)? > 120
            || s.health < 12. || s.hurt_time > 0 || s.using_item || s.menu.is_some() || s.screen_open
            || !recessed_tread(w, low.up()) || !footing(w, rim.down()) || !dry(w, rim)
            || !stronghold_visible(s, w, rim.down()) || !dry(w, door)
            || ![door, door.up()].into_iter().all(|p| {
                w.block(p).is_some_and(|b| b.id == "oak_door")
                    && w.state_string(p).is_some_and(|state| property(&state,"open") == Some("true"))
            })
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && (e.pos.distance_sqr(rim.center()) < 49. || e.pos.distance_sqr(s.pos) < 49.))
        {
            return None;
        }
        let step = checked_leg(s, w, rim, false, |r| r.moves.len() == 1)?;
        self.rim_walk = Some((door,rim,s.tick));
        Some(step)
    }

    // Stepping out of an iron door often reveals an open room and a
    // closer side door. Check the open span once before paying for another
    // threshold. A click alone, an old arrival or a walk back cannot arm it.
    pub(super) fn fresh_exit(&self, s:&Snapshot) -> Option<BlockPos> {
        let (door,exit,tick)=self.arrival?;
        let f=s.feet();
        if self.attempt.is_some() || self.crossing.is_some() || f.y!=exit.y
            || f.dist_sqr(exit)>2 || s.tick.checked_sub(tick)? > 30
            || !self.passages.iter().any(|&(d,e,returned)|d==door && e==exit && returned.is_none())
        {return None;}
        Some(door)
    }

    pub(super) fn remember_visible(&mut self,s:&Snapshot,w:&dyn BlockView) {
        let _ = self.scan_approaches(s,w,true);
    }

    // A familiar floor is not a visited doorway. Approach the exact
    // operating stance only if both the door and stance have been seen.
    pub(super) fn approach(&mut self, s:&Snapshot, w:&dyn BlockView) -> Option<Step> {
        self.scan_approaches(s,w,false)
    }

    fn scan_approaches(&mut self, s:&Snapshot,w:&dyn BlockView, remember_only:bool) -> Option<Step> {
        let f = s.feet();
        if !footing(w,f.down()) || s.using_item || s.screen_open || s.menu.is_some()
            || self.attempt.is_some() {return None;}
        let mut choices=Vec::new();
        for dx in -10..=10 {
            for dz in -10..=10 {
                let p=f.offset(dx,0,dz);
                let Some(b)=w.block(p) else {continue;};
                let iron=b.id=="iron_door";
                if !(iron || b.id=="oak_door") {continue;}
                // From a raised gallery or fountain rim our feet can line
                // up with the top half. Normalize the paired blocks before
                // testing the visible jamb and the lower operating stance.
                let p = if w.block(p.down()).is_some_and(|lo| lo.id == b.id) {
                    p.down()
                } else {
                    p
                };
                if f.dist_sqr(p)<=4
                    || iron && self.toured(p,f,s.tick)
                    || self.recent.iter().any(|(q,_)|*q==p)
                    || self.alignment.is_some_and(|(q,t)|q==p && s.tick.saturating_sub(t)<120)
                    || !footing(w,p.down()) || !w.block(p.up()).is_some_and(|h|h.id==b.id)
                    || !stronghold_visible(s,w,p.up()) {continue;}
                let Some((lo,hi))=w.state_string(p).zip(w.state_string(p.up())) else {continue;};
                if property(&lo,"open")!=Some("false") || property(&hi,"open")!=Some("false")
                    || property(&lo,"half")!=Some("lower") || property(&hi,"half")!=Some("upper")
                    || property(&lo,"facing")!=property(&hi,"facing") {continue;}
                for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
                    if dx*x+dz*z<=0 || ![Some(face(x,z)),Some(face(-x,-z))].contains(&property(&lo,"facing"))
                        || iron && buttons(w,p,x,z).is_none() {continue;}
                    let near=p.offset(-x,0,-z);
                    let click = if iron || !dry(w,near) {p.offset(-2*x,0,-2*z)} else {near};
                    if !dry(w,click) || !footing(w,click.down())
                        || ![click,p.offset(x,0,z),near].iter().all(|&q|
                        (dry(w,q) && footing(w,q.down()) || !iron && recessed_tread(w,q))
                            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                                && e.pos.distance_sqr(q.center())<49.)) {continue;}
                    if stronghold_visible(s,w,click.down()) {
                        self.remember(p,iron,click,click);
                        choices.push((false,f.dist_sqr(click),p,click));
                    } else if f.dist_sqr(click)>9 {
                        // A fountain rim may hide the operating tile while
                        // leaving the door visible. Move around it on seen
                        // floor, then reacquire both surfaces before use.
                        // A fixed clockwise order can send us across the
                        // fountain when both rims are visible. Save the
                        // closest verified lookout for this doorway.
                        let mut offsets = [1,-1,2,-2,3,-3];
                        offsets.sort_by_key(|&offset| f.dist_sqr(click.offset(z*offset,0,-x*offset)));
                        for offset in offsets {
                            let side=click.offset(z*offset,0,-x*offset);
                            if f.dist_sqr(side)<4 || !dry(w,side) || !footing(w,side.down())
                                || !stronghold_visible(s,w,side.down()) {continue;}
                            let eye=side.bottom_center().add(Vec3::new(0.,1.62,0.));
                            if crate::interact::clear_pick_in_reach(w,eye,click.down(),click.bottom_center().sub(Vec3::new(0.,0.001,0.)),6.) {
                                self.remember(p,iron,side,click);
                                choices.push((true,f.dist_sqr(side),p,side));
                                break;
                            }
                        }
                    }
                }
            }
        }
        if remember_only {return None;}
        choices.sort_unstable();
        for (lookout,_,door,click) in choices.into_iter().take(2) {
            if let Some(step)=checked_leg(s,w,click,false,|r| r.moves.len()<=10 && r.moves.iter().all(|m|
                !s.entities.iter().any(|e|e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(m.to.center())<49.)))
            {
                if !lookout {self.alignment=Some((door,s.tick));}
                return Some(step);
            }
        }
        None
    }

    // A walk to the last visible piece of a stair often finishes beside
    // the jamb. Step one tile sideways onto a witnessed threshold, then
    // let the ordinary controller validate the door again before use.
    fn align_threshold(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        for (x,z) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for side in [-1,1] {
                let approach = f.offset(z*side,0,-x*side);
                for distance in [1,2] {
                    let door = approach.offset(x*distance,0,z*distance);
                    let Some(lower) = w.block(door) else { continue; };
                    let iron = lower.id == "iron_door";
                    if !(iron || lower.id == "oak_door")
                        || iron && self.toured(door,f,s.tick)
                        || self.recent.iter().any(|(q,_)| *q == door)
                        || self.alignment.is_some_and(|(p,t)| p==door && s.tick.saturating_sub(t)<120)
                        || !footing(w, door.down())
                        || !w.block(door.up()).is_some_and(|b| b.id==lower.id)
                        || !(stronghold_visible(s,w,door.up())
                            || crate::interact::exposed_hit(w,s.eye(),door.up()).is_some())
                    { continue; }
                    let Some((lo,hi)) = w.state_string(door).zip(w.state_string(door.up()))
                        else {continue;};
                    let facing = property(&lo,"facing");
                    if property(&lo,"half")!=Some("lower") || property(&hi,"half")!=Some("upper")
                        || facing!=property(&hi,"facing")
                        || !(facing==Some(face(x,z)) || facing==Some(face(-x,-z)))
                        || property(&lo,"open")!=Some("false") || property(&hi,"open")!=Some("false")
                        || ![approach,door.offset(-x,0,-z),door.offset(x,0,z)].iter().all(|&q|
                            dry(w,q) && footing(w, q.down())
                            && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                                && e.pos.distance_sqr(q.center())<49.))
                    { continue; }
                    if iron {
                        // A hand-operated iron door needs a usable button
                        // from two blocks away and a reciprocal way back.
                        let click = door.offset(-2*x, 0, -2*z);
                        if buttons(w,door,x,z).is_none()
                            || !dry(w,click) || !footing(w,click.down())
                            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                                && e.pos.distance_sqr(click.center())<49.) {
                            continue;
                        }
                    }
                    let Some(step) = checked_leg(s,w,approach,false,|route| route.moves.len()==1)
                        else {continue;};
                    self.alignment = Some((door,s.tick));
                    return Some(step);
                }
            }
        }
        None
    }
}

impl Endgame {
    // A long detour can outlast the ordinary door cooldown. Before
    // approaching a completed round trip again, spend one path query
    // on a witnessed alternative on this side of the closed door.
    pub(super) fn fresh_wing_before_repeat(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if self.room_branches.is_empty() || self.doors.attempt.is_some()
            || self.doors.crossing.is_some() || s.screen_open || s.menu.is_some()
            || s.using_item || s.eye_in_water || self.gallery.retries(s) != 0
            || s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                && e.pos.distance_sqr(s.pos) < 49.)
        {
            return None;
        }
        let &(door, exit, _) = self.doors.passages.iter().rev().find(|&&(p, first, returned)| {
            returned.and_then(|t| s.tick.checked_sub(t)).is_some_and(|dt| (1200..6000).contains(&dt))
                && p.y == f.y && p.dist_sqr(f) <= 64
                && (first.x-p.x)*(f.x-p.x) + (first.z-p.z)*(f.z-p.z) < 0
                && w.block(p).is_some_and(|b| b.id == "iron_door")
                && w.state_string(p).is_some_and(|v| property(&v,"open") == Some("false"))
                && stronghold_visible(s,w,p.up())
        })?;
        let same_side = |q: BlockPos| {
            (exit.x-door.x)*(q.x-door.x) + (exit.z-door.z)*(q.z-door.z) < 0
        };
        let (i, &q) = self.room_branches.iter().enumerate().filter(|&(_, &q)| {
            same_side(q) && (16..=144).contains(&f.dist_sqr(q))
                && Self::room_cue(w,q) == Some(1)
                && !self.gallery.known(w,q) && !self.gallery.walked_near(w,q)
                && !self.visited.iter().any(|&v| gallery::nearby(w,v,q))
        }).min_by_key(|(_, q)| f.dist_sqr(**q))?;
        let (tool, args) = checked_leg(s,w,q,false,|route| {
            route.moves.len() <= 14 && !gallery::runs_into_pack(s,w,route)
                && route.moves.iter().all(|m| same_side(m.to) && gallery::steady_tread(w,m.to)
                    && !s.entities.iter().any(|e| e.alive && (e.hostile || e.targeting_me || e.fuse_lit)
                        && e.pos.distance_sqr(m.to.center()) < 49.))
        })?;
        self.room_branches.remove(i);
        self.visit(f);
        self.visit(q);
        Some((tool, args.with("galleryFreshWing", true)))
    }

    // A stone button's pulse barely covers the three-block walk from
    // clicking distance. Start on the first observed open tick, without
    // another campaign planning round or pausing to recenter in the door.
    pub(crate) fn door_crossing(&mut self, s:&Snapshot, w:&dyn BlockView) -> Option<crate::snapshot::Controls> {
        let (p, exit, tick) = self.doors.crossing?;
        let f = s.feet();
        let dx = exit.x-p.x;
        let dz = exit.z-p.z;
        // Permit only the half-block transition onto the already checked
        // near tile. No jump, missing support, or continuation past it.
        let settling = !s.on_ground && f==p.offset(-dx,0,-dz) && (-0.35..=0.).contains(&s.vel.y)
            && (0.0..=0.501).contains(&(s.pos.y-f.y as f64))
            && falling_tread(w,p.offset(-2*dx,0,-2*dz),dx,dz);
        if s.tick<tick || s.tick-tick>=20 || (!s.on_ground && !settling) || s.dead || s.creative
            || s.in_lava || s.in_water || s.on_fire || s.screen_open || s.vehicle.is_some()
            || s.damage_taken>0. || s.hurt_time>0 || s.using_item || s.health<12.
            || !matches!(s.dimension.as_str(),"minecraft:overworld"|"overworld")
            || !(-2..=1).any(|k| f==p.offset(dx*k,0,dz*k))
            || ![f,p,exit,p.offset(-dx,0,-dz)].into_iter().all(|q|footing(w, q.down()))
            || !dry(w,exit) || !dry(w,p.offset(-dx,0,-dz))
            || s.entities.iter().any(|e|e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
                && (e.pos.distance_sqr(s.pos)<49. || e.pos.distance_sqr(exit.center())<49.))
        {
            self.doors.crossing=None;
            return None;
        }
        if f==exit {
            self.doors.crossing=None;
            self.doors.pause(p,s.tick);
            self.doors.crossed(p,exit,s.tick);
            self.doors.arrival=Some((p,exit,s.tick));
            return None;
        }
        if !dry(w,p) || ![(p,"lower"),(p.up(),"upper")].into_iter().all(|(q,half)|
            w.block(q).is_some_and(|b| b.id=="iron_door")
            && w.state_string(q).is_some_and(|state|
                property(&state,"half")==Some(half) && property(&state,"open")==Some("true")
                && [face(dx,dz),face(-dx,-dz)].contains(&property(&state,"facing").unwrap_or(""))))
        {
            return None;
        }
        let offset = exit.bottom_center().sub(s.pos);
        Some(crate::snapshot::Controls {
            active:true, forward:1., yaw:Some(crate::geom::yaw_of(offset)),
            sprint:s.food>6 && f!=p, ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::{Crosshair, Item},
    };

    fn door(w: &mut GridWorld, p: BlockPos, kind: &str, open: bool) {
        for (q, half) in [(p, "lower"), (p.up(), "upper")] {
            w.set(q,&format!("minecraft:{kind}_door[facing=east,half={half},hinge=left,open={open},powered=false]"));
        }
    }

    fn corridor(kind: &str) -> (Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let s = sim.snapshot();
        let mut w = sim.world;
        for x in 0..=3 {
            w.set(BlockPos::new(x, 63, 0), "stone_bricks");
        }
        let p = s.feet().offset(2, 0, 0);
        door(&mut w, p, kind, false);
        (s, w, p)
    }

    #[test]
    fn witnessed_exit_checks_an_open_level_gallery_before_the_side_door() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let mut s=Sim::new(GridWorld::flat(),Vec3::new(0.5,64.,0.5)).snapshot();
            s.tick=70;
            let f=s.feet();
            let side=f.offset(-4*dz,0,4*dx);
            let entry=f.offset(-dx,0,-dz);
            let end=f.offset(10*dx,0,10*dz);
            let mut w=GridWorld::flat();
            for i in 0..=10 {
                w.set(f.offset(i*dx,-1,i*dz),"stone_bricks");
            }
            for i in 0..=5 {
                w.set(f.offset(-i*dz,-1,i*dx),"mossy_stone_bricks");
            }
            for (q,half) in [(side,"lower"),(side.up(),"upper")] {
                w.set(q,&format!("minecraft:oak_door[facing={},half={half},hinge=left,open=false,powered=false]",face(-dz,dx)));
            }
            let mut policy=Endgame{sight_corridor:true,..Default::default()};
            policy.doors.arrival=Some((entry,f,60));
            assert_eq!(policy.doors.fresh_exit(&s),None,"no physical crossing");
            policy.doors.crossed(entry,f,60);
            let (tool,args)=policy.sight_room(&s,&w,false).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.b("openGallery"),Some(true));
            assert_eq!(args.i("x"),Some(end.x as i64));
            assert_eq!(args.i("z"),Some(end.z as i64));
            assert_eq!(args.b("allowPlace"),Some(false));
            assert_eq!(args.b("allowBreak"),Some(false));
            assert_eq!(policy.doors.entrances.len(),1,"keep the side entrance");
            assert_eq!(policy.gallery.report().i("openExits"),Some(1));
            s.tick=91;
            assert_eq!(policy.doors.fresh_exit(&s),None,"expired crossing");
        }
    }

    #[test]
    fn diagonal_gallery_landing_aligns_once_and_requires_a_fresh_door_receipt() {
        for side in [-1,1] {
            for distance in [1,2] {
                let (mut s,mut w,p) = corridor("oak");
                let at = p.offset(-distance,0,side);
                w.set(at.down(),"stone_bricks");
                w.set(p.offset(0,1,side),"stone_bricks");
                s.pos = at.bottom_center();
                s.inventory[0] = Some(Item::new("ender_eye",12));
                s.inventory[1] = Some(Item::new("diamond_pickaxe",1));
                let mut doors = Doors::default();
                let exit = p.offset(1,0,0);
                w.set(exit,"water");
                assert!(doors.next(&s,&w).is_none());
                w.set(exit,"air");
                let (tool,args) = doors.next(&s,&w).unwrap();
                assert_eq!(tool,"baritone.goto");
                assert_eq!(args.i("x"),Some((p.x-distance) as i64));
                assert_eq!(args.i("z"),Some(0));
                assert_eq!(args.b("allowBreak"),Some(false));
                assert!(doors.next(&s,&w).is_none());
                s.pos = p.offset(-distance,0,0).bottom_center();
                w.set(p.up(),"stone_bricks");
                assert!(doors.next(&s,&w).is_none());
                door(&mut w,p,"oak",false);
                assert_eq!(doors.next(&s,&w).unwrap().0,"inventory.ensure_hotbar");
            }
        }
    }

    #[test]
    fn undercut_gallery_door_uses_visible_side_before_press_and_safe_one_step_descent() {
        let (mut s,mut w,p)=corridor("oak");
        for x in -8..=3 {
            for z in -2..=5 {w.set(p.offset(x,-1,z),"stone_bricks");}
        }
        s.pos=p.offset(-9,0,4).bottom_center().add(Vec3::new(-0.29,0.,-0.24));
        w.set(s.feet().down(),"stone_bricks");
        for x in -8..=-4 {
            w.set(p.offset(x,0,2),"stone_bricks");
        }
        for dx in [-1,1] {
            w.set(p.offset(dx,-1,0),"air");
            w.set(p.offset(dx,-2,0),"deepslate");
        }
        let mut doors=Doors::default();
        let stance=p.offset(-2,0,0);
        assert!(stronghold_visible(&s,&w,p.up()));
        assert!(!stronghold_visible(&s,&w,stance.down()));
        w.set(p.offset(1,-1,0),"water");
        assert!(doors.approach(&s,&w).is_none());
        w.set(p.offset(1,-1,0),"air");
        let (_,side)=doors.approach(&s,&w).unwrap();
        assert_eq!(side.i("z"),Some(3));
        s.pos=stance.offset(0,0,3).bottom_center();
        let (_,approach)=doors.approach(&s,&w).unwrap();
        assert_eq!(approach.i("z"),Some(0));
        s.pos=stance.bottom_center();
        s.inventory[0]=Some(Item::new("stone_pickaxe",1));
        s.crosshair=Some(Crosshair::Block {pos:p.up(),face:[-1,0,0]});
        assert_eq!(doors.next(&s,&w).unwrap().0,"world.use_block");
        door(&mut w,p,"oak",true);
        w.set(p.offset(1,-2,0),"air");
        assert!(doors.next(&s,&w).is_none());
        w.set(p.offset(1,-2,0),"deepslate");
        let (_,go)=doors.next(&s,&w).unwrap();
        assert_eq!((go.i("x"),go.i("y")),(Some(3),Some(63)));
        assert_eq!(go.b("allowBreak"),Some(false));
        assert_eq!(go.i("maxFall"),Some(1));
        assert_eq!(doors.recess, Some((p, p.offset(1,-1,0), s.tick)));
    }

    #[test]
    fn an_open_recess_finishes_the_crossing_before_an_old_branch() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            for case in ["clear","late","wet","closed","missing","threat","frame","headroom","lintel"] {
                let mut w = GridWorld::flat();
                let door = BlockPos::new(0,64,0);
                let low = door.offset(dx,-1,dz);
                let rim = door.offset(2*dx,0,2*dz);
                let old = door.offset(-9*dx,0,-9*dz);
                let mut s = Snapshot {
                    pos: low.bottom_center(), tick: 50, on_ground: true, health: 20.,
                    ..Default::default()
                };
                let mut policy = Endgame {
                    sight_corridor: true, room_branches: vec![old], ..Default::default()
                };
                for p in [rim, door, old] { w.set(p.down(),"stone_bricks"); }
                w.set(low, "air");
                for (p,half) in [(door,"lower"), (door.up(),"upper")] {
                    w.set(p, &format!("oak_door[facing={},half={half},hinge=left,open={},powered=false]",
                        face(dx,dz),case!="closed"));
                }
                policy.doors.recess = Some((door,low,1));
                let frame = low.offset(-5*dz,1,5*dx);
                match case {
                    "late" => s.tick=122,
                    "headroom" => w.set(rim.up(),"stone_bricks"),
                    "lintel" => w.set(low.up().up(),"stone_bricks"),
                    "wet" => w.set(rim,"water"),
                    "missing" => w.set(rim.down(),"air"),
                    "threat" => s.entities.push(crate::snapshot::EntityInfo {
                        alive:true, hostile:true, pos:rim.center(), ..Default::default()
                    }),
                    "frame" => w.set(frame.down(),"end_portal_frame"),
                    _ => {}
                }
                if matches!(case,"clear"|"frame") {
                    let (_,args) = policy.sight_room(&s,&w,false).unwrap();
                    let to = if case=="frame" {frame} else {rim};
                    assert_eq!((args.i("x"),args.i("z")),(Some(to.x.into()),Some(to.z.into())));
                    assert_eq!(args.b("allowPlace"),Some(false));
                    assert_eq!(args.b("allowBreak"),Some(false));
                    if case=="clear" { assert!(policy.doors.leave_recess(&s,&w).is_none()); }
                } else {
                    assert!(policy.doors.leave_recess(&s,&w).is_none(),"{case}");
                }
            }
        }
    }

    #[test]
    fn recessed_door_walks_the_newly_visible_hall_once_before_returning() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let door = BlockPos::new(0,64,0);
            let low = door.offset(dx,-1,dz);
            let rim = door.offset(2*dx,0,2*dz);
            let at = |n| rim.offset(n*dx,0,n*dz);
            let mut w = GridWorld::flat();
            w.set(door.down(),"stone_bricks");
            w.set(low,"air");
            for (p,half) in [(door,"lower"),(door.up(),"upper")] {
                w.set(p,&format!("oak_door[facing={},half={half},hinge=left,open=true,powered=false]",face(dx,dz)));
            }
            for n in 0..=8 { w.set(at(n).down(),"mossy_stone_bricks"); }
            for side in [-1,1] {
                for h in 0..=2 { w.set(at(5).offset(side*dz,h,-side*dx),"iron_bars"); }
            }
            w.set(at(5).up().up(),"iron_bars");
            let mut s = Snapshot { pos:low.bottom_center(), tick:50, on_ground:true, health:20.,
                eye_height:1.62, ..Default::default() };
            let mut policy = Endgame { sight_corridor:true, ..Default::default() };
            policy.doors.recess = Some((door,low,1));
            assert!(policy.doors.leave_recess(&s,&w).is_some());
            let receipt = policy.doors.rim_walk;
            s.pos = rim.bottom_center();
            s.tick += 15;
            let (_,args) = policy.sight_room(&s,&w,false).unwrap();
            assert_eq!((args.i("x"),args.i("z")),(Some(at(8).x.into()),Some(at(8).z.into())));
            assert_eq!(args.b("allowBreak"),Some(false));
            assert_eq!(args.b("allowPlace"),Some(false));
            assert!(policy.doors.rim_walk.is_none());
            for case in ["expired","reversed","airborne","threat","low","water","gap","short","pack"] {
                let mut t=s.clone();
                let mut map=w.clone();
                policy.doors.rim_walk=receipt;
                match case {
                    "expired"=>t.tick=111,
                    "reversed"=>t.pos=low.bottom_center(),
                    "airborne"=>t.on_ground=false,
                    "low"=>map.set(at(2).up(),"stone_bricks"),
                    "water"=>map.set(at(2),"water"),
                    "gap"=>map.set(at(2).down(),"air"),
                    "short"=>map.set(at(2).down(),"stone"),
                    "threat"|"pack"=>for n in [0,1] {
                        t.entities.push(crate::snapshot::EntityInfo {
                            id:n, kind:"minecraft:silverfish".into(), alive:true,hostile:true,
                            pos:at(if case=="pack" {10+n} else {7+n}).center(),..Default::default()
                        });
                    },
                    _=>unreachable!(),
                }
                let step=policy.doors.leave_recess(&t,&map);
                if case=="pack" {
                    let (_,args)=step.unwrap();
                    assert_eq!((args.i("x"),args.i("z")),(Some(at(3).x.into()),Some(at(3).z.into())));
                } else {assert!(step.is_none(),"{case}");}
                assert!(policy.doors.leave_recess(&s,&w).is_none());
            }
        }
    }

    #[test]
    fn raised_rim_sees_the_upper_half_of_a_recessed_gallery_door() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let p = BlockPos::new(0,64,0);
            let at = |u,v| p.offset(dx*u-dz*v,0,dz*u+dx*v);
            let mut w = GridWorld::flat();
            for u in -6..=2 {
                for v in -3..=3 {
                    w.set(at(u,v).down(),"stone_bricks");
                }
            }
            for sign in [-1,1] {
                w.set(at(sign,0).down(),"air");
                w.set(at(sign,0).down().down(),"deepslate");
                for y in 0..=2 { w.set(at(0,sign).offset(0,y,0),"stone_bricks"); }
            }
            let facing = face(dx,dz);
            let half = |h| format!("oak_door[facing={facing},half={h},hinge=left,open=false,powered=false]");
            w.set(p,&half("lower"));
            w.set(p.up(),&half("upper"));
            w.set(at(-4,-2),"stone_bricks");
            let s = Sim::new(GridWorld::flat(),at(-4,-2).up().bottom_center()).snapshot();
            let stance = at(-2,0);
            assert!(stronghold_visible(&s,&w,p.up()));
            assert!(stronghold_visible(&s,&w,stance.down()));
            let (tool,args)=Doors::default().approach(&s,&w).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.i("x"),Some(stance.x.into()));
            assert_eq!(args.i("z"),Some(stance.z.into()));
            assert_eq!(args.i("y"),Some(stance.y.into()));
            assert_eq!(args.b("allowBreak"),Some(false));
            assert_eq!(args.b("allowPlace"),Some(false));
            assert_eq!(args.i("maxFall"),Some(1));
            w.set(at(1,0).down(),"water");
            assert!(Doors::default().approach(&s,&w).is_none());
            w.set(at(1,0).down(),"air");
            w.set(p,&half("upper"));
            assert!(Doors::default().approach(&s,&w).is_none());
            w.set(p,&half("lower"));
            for y in 0..=3 { for v in -3..=3 { w.set(at(-3,v).offset(0,y,0),"stone_bricks"); } }
            assert!(Doors::default().approach(&s,&w).is_none());
        }
    }

    #[test]
    fn fountain_witness_reaches_the_operating_tile_after_the_jamb_hides_the_door() {
        for bank in [-1,1] {
            let (mut s,mut w,p)=corridor("oak");
            for x in -9..=3 {
                for z in -5..=5 {w.set(p.offset(x,-1,z),"stone_bricks");}
            }
            for sign in [-1,1] {
                for h in 0..=2 {w.set(p.offset(0,h,sign),"stone_bricks");}
                w.set(p.offset(sign,-1,0),"air");
                w.set(p.offset(sign,-2,0),"deepslate");
            }
            for x in -8..=-4 {w.set(p.offset(x,0,2*bank),"stone_bricks");}
            s.pos=p.offset(-9,0,4*bank).bottom_center().add(Vec3::new(-0.29,0.,-0.24*f64::from(bank)));
            let mut d=Doors::default();
            let stance=p.offset(-2,0,0);
            assert!(stronghold_visible(&s,&w,p.up()));
            assert!(!stronghold_visible(&s,&w,stance.down()));
            let (_,side)=d.approach(&s,&w).unwrap();
            assert_eq!(side.i("z"),Some(i64::from(3*bank)));
            s.pos=stance.offset(0,0,3*bank).bottom_center();
            assert!(!stronghold_visible(&s,&w,p.up()));
            assert!(Doors::default().revisit(&s,&w).is_none());
            w.set(p.offset(1,-1,0),"lava");
            assert!(d.revisit(&s,&w).is_none());
            w.set(p.offset(1,-1,0),"air");
            let (tool,args)=d.revisit(&s,&w).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.i("x"),Some(stance.x.into()));
            assert_eq!(args.i("z"),Some(stance.z.into()));
            assert_eq!(args.b("allowBreak"),Some(false));
            assert!(d.revisit(&s,&w).is_none());
            s.pos=stance.bottom_center();
            door(&mut w,p,"oak",true);
            assert!(d.next(&s,&w).is_none());
        }
    }

    #[test]
    fn a_visible_paired_iron_door_requests_only_a_checked_operating_stance() {
        let (mut s, mut w, p) = corridor("iron");
        s.pos=p.offset(-6,0,0).bottom_center();
        for i in 3..=6 { w.set(p.offset(-i,-1,0),"stone_bricks"); }
        let mut d=Doors::default();
        let jamb=p.offset(0,1,1);
        w.set(jamb,"stone_bricks");
        w.set(jamb.offset(-1,0,0),"stone_button[face=wall,facing=west,powered=false]");
        assert!(d.approach(&s,&w).is_none());
        w.set(jamb.offset(1,0,0),"stone_button[face=wall,facing=east,powered=false]");
        w.set(p.offset(-3,1,0),"stone_bricks");
        assert!(d.approach(&s,&w).is_none());
        w.set(p.offset(-3,1,0),"air");
        let (tool,args)=d.approach(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.i("x"),Some(0));
        assert_eq!(args.i("z"),Some(0));
        assert_eq!(args.b("allowBreak"),Some(false));
        assert!(d.approach(&s,&w).is_none());
    }

    #[test]
    fn diagonal_iron_approach_uses_a_dry_infested_tread_only_with_return_switch() {
        let (mut s, mut w, p) = corridor("iron");
        let stance = p.offset(-2,0,0);
        let side = p.offset(-1,0,-1);
        let jamb = p.offset(0,1,1);
        w.set(side.down(), "stone_bricks");
        w.set(stance.down(), "infested_stone_bricks");
        w.set(jamb, "stone_bricks");
        w.set(jamb.offset(-1,0,0), "stone_button[face=wall,facing=west,powered=false]");
        s.pos = side.bottom_center();
        let mut doors = Doors::default();
        assert!(doors.next(&s,&w).is_none());
        w.set(jamb.offset(1,0,0),"stone_button[face=wall,facing=east,powered=false]");
        w.set(stance, "water");
        assert!(doors.next(&s,&w).is_none());
        w.set(stance, "air");
        let (tool,align)=doors.next(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(align.i("z"), Some(0));
        assert_eq!(align.b("allowBreak"), Some(false));
        s.pos=p.offset(-1,0,0).bottom_center();
        let (tool,back)=doors.next(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(back.i("x"),Some(0));
        assert_eq!(back.b("allowBreak"),Some(false));
        s.pos=stance.bottom_center();
        s.inventory[0]=Some(Item::new("ender_eye",12));
        s.inventory[1]=Some(Item::new("iron_pickaxe",1));
        assert_eq!(doors.next(&s,&w).unwrap().0,"inventory.ensure_hotbar");
    }

    #[test]
    fn corridor_opens_with_pick_and_crosses_after_both_halves_confirm() {
        let (mut s, mut w, p) = corridor("oak");
        let mut policy = Endgame::solved_for_test(s.pos);
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        s.inventory[1] = Some(Item::new("stone_pickaxe", 1));
        let (tool, args) = policy.room(&s, &w, false).unwrap();
        assert_eq!(tool, "inventory.ensure_hotbar");
        assert_eq!(args.s("item"), Some("minecraft:stone_pickaxe"));
        s.selected = 1;
        s.crosshair = Some(Crosshair::Block {
            pos: p.up(),
            face: [-1, 0, 0],
        });
        assert_eq!(policy.room(&s, &w, false).unwrap().0, "world.use_block");
        assert_eq!(policy.room(&s, &w, false).unwrap().0, "game.get_state");
        w.set(p, "oak_door[half=lower,facing=east,open=true]");
        assert!(policy.doors.next(&s, &w).is_none());
        door(&mut w, p, "oak", true);
        let (tool, args) = policy.room(&s, &w, false).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(3));
        for key in ["allowWater", "allowPlace", "allowBreak", "allowParkour"] {
            assert_eq!(args.b(key), Some(false));
        }
        door(&mut w, p, "oak", false);
        assert!(policy.doors.next(&s, &w).is_none());
    }

    #[test]
    fn crossing_uses_only_the_confirmed_open_pulse_and_stops_on_the_exit() {
        let (mut s,mut w,p) = corridor("iron");
        let mut policy = Endgame::default();
        let exit = p.offset(1,0,0);
        policy.doors.crossing = Some((p,exit,s.tick));
        assert!(policy.door_crossing(&s,&w).is_none());
        w.set(p,"iron_door[half=lower,facing=east,open=true]");
        assert!(policy.door_crossing(&s,&w).is_none());
        door(&mut w,p,"iron",true);
        let c = policy.door_crossing(&s,&w).unwrap();
        assert!(c.forward>0. && c.sprint && !c.attack_hold && !c.use_click);
        s.pos=p.bottom_center();
        assert!(policy.door_crossing(&s,&w).unwrap().forward>0.);
        s.pos=exit.bottom_center();
        assert!(policy.door_crossing(&s,&w).is_none());
        assert!(policy.doors.crossing.is_none());
        s.pos=p.offset(-2,0,0).bottom_center();
        policy.doors.crossing=Some((p,exit,s.tick));
        s.tick+=20;
        assert!(policy.door_crossing(&s,&w).is_none());
        policy.doors.crossing=Some((p,exit,s.tick));
        w.set(exit.down(),"lava");
        assert!(policy.door_crossing(&s,&w).is_none());
    }

    #[test]
    fn old_iron_round_trip_yields_to_a_checked_same_side_wing() {
        for (dx,dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s, mut w, old) = corridor("iron");
            w.set(old,"air");
            w.set(old.up(),"air");
            s.tick = 1800;
            let f = s.feet();
            let p = f.offset(2*dx,0,2*dz);
            let exit = p.offset(dx,0,dz);
            let near = p.offset(-dx,0,-dz);
            let wing = f.offset(-6*dz,0,6*dx);
            for i in 0..=6 {
                w.set(f.offset(-i*dz,-1,i*dx),"stone_bricks");
                w.set(f.offset(i*dx,-1,i*dz),"stone_bricks");
            }
            for (q,half) in [(p,"lower"),(p.up(),"upper")] {
                w.set(q,&format!("iron_door[facing={},half={half},hinge=left,open=false,powered=false]",face(dx,dz)));
            }
            let mut policy = Endgame{sight_corridor:true,..Default::default()};
            policy.room_branches.push(f.offset(6*dx,0,6*dz));
            policy.doors.crossed(p,exit,100);
            policy.room_branches.push(wing);
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
            policy.doors.crossed(p,near,400);
            w.set(wing.down(),"lava");
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
            w.set(wing.down(),"stone_bricks");
            s.pos = exit.bottom_center();
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
            s.pos = f.bottom_center();
            s.tick = 6500;
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
            s.tick = 1800;
            assert_eq!(policy.room_branches.len(),2);
            let (tool,args) = policy.sight_room(&s,&w,false).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(args.b("galleryFreshWing"),Some(true));
            assert_eq!(args.i("x"),Some(wing.x as i64));
            assert_eq!(args.i("z"),Some(wing.z as i64));
            assert_eq!(args.b("allowPlace"),Some(false));
            assert_eq!(args.b("allowBreak"),Some(false));
            assert_eq!(policy.room_branches.len(),1);
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
            policy.room_branches.push(wing);
            assert!(policy.fresh_wing_before_repeat(&s,&w).is_none());
        }
    }

    #[test]
    fn only_a_confirmed_round_trip_defers_a_second_approach_to_the_same_wing() {
        let (mut s, mut w, p) = corridor("iron");
        let mut policy = Endgame::default();
        let jamb = p.offset(0, 1, 1);
        w.set(jamb, "stone_bricks");
        w.set(jamb.offset(-1,0,0),"stone_button[face=wall,facing=west,powered=false]");
        w.set(jamb.offset(1,0,0),"stone_button[face=wall,facing=east,powered=false]");
        for i in -5..=5 { w.set(p.offset(i,-1,0), "stone_bricks"); }
        let outside = p.offset(-5,0,0);
        let inside = p.offset(5,0,0);
        let exit = p.offset(1,0,0);
        door(&mut w, p, "iron", true);
        for to in [exit, p.offset(-1,0,0)] {
            policy.doors.crossing = Some((p,to,s.tick));
            assert!(!policy.doors.toured(p,outside,s.tick));
            s.pos = to.bottom_center();
            assert!(policy.door_crossing(&s,&w).is_none());
            s.tick += 500;
        }
        door(&mut w, p, "iron", false);
        assert!(policy.doors.toured(p,outside,s.tick));
        assert!(!policy.doors.toured(p,inside,s.tick));
        s.pos = outside.bottom_center();
        assert!(policy.doors.next(&s,&w).is_none());
        assert!(policy.doors.approach(&s,&w).is_none());
        s.tick += 700;
        assert!(policy.doors.approach(&s,&w).is_some());
    }

    #[test]
    fn blind_stair_releases_only_the_successful_reverse_side_after_exploration() {
        let (mut s,mut w,p) = corridor("iron");
        let mut policy = Endgame::default();
        let exit = p.offset(1,0,0);
        let jamb = p.offset(0,1,1);
        w.set(exit.offset(1,-1,0),"stone_bricks");
        w.set(jamb,"stone_bricks");
        w.set(jamb.offset(-1,0,0),"stone_button[face=wall,facing=west,powered=false]");
        w.set(jamb.offset(1,0,0),"stone_button[face=wall,facing=east,powered=false]");
        policy.doors.crossing = Some((p,exit,s.tick));
        door(&mut w,p,"iron",true);
        assert!(policy.door_crossing(&s,&w).is_some());
        s.pos=exit.bottom_center();
        assert!(policy.door_crossing(&s,&w).is_none());
        door(&mut w,p,"iron",false);
        let d = &mut policy.doors;
        s.tick+=59;
        assert!(d.return_from_dead_end(&s,&w).is_none());
        s.tick+=100;
        s.pos=p.offset(-1,0,0).bottom_center();
        assert!(d.return_from_dead_end(&s,&w).is_none());
        s.pos=exit.bottom_center();
        assert!(d.next(&s,&w).is_none());
        w.set(jamb.offset(-1,0,0),"air");
        assert!(d.return_from_dead_end(&s,&w).is_none());
        w.set(jamb.offset(-1,0,0),"stone_button[face=wall,facing=west,powered=false]");
        w.set(p.offset(-1,-1,0),"lava");
        assert!(d.return_from_dead_end(&s,&w).is_none());
        w.set(p.offset(-1,-1,0),"stone_bricks");
        assert!(d.next(&s,&w).is_none());
        let (tool,args)=d.return_from_dead_end(&s,&w).unwrap();
        assert_eq!(tool,"baritone.goto");
        assert_eq!(args.i("x"),Some(4));
        d.pause(p,s.tick);
        s.tick+=120;
        assert!(d.return_from_dead_end(&s,&w).is_none());
        assert!(d.next(&s,&w).is_none());
    }

    #[test]
    fn low_stair_alignment_preserves_closed_door_and_short_fall_guards() {
        let (mut s, mut w, p) = corridor("iron");
        let f=s.feet();
        let jamb=p.offset(0,1,1);
        let button=jamb.offset(-1,0,0);
        w.set(jamb,"stone_bricks");
        w.set(button,"stone_button[face=wall,facing=west,powered=false]");
        for side in [-2,2] {w.set(f.offset(0,1,side),"stone_bricks");}
        let stair="cobblestone_stairs[facing=west,half=bottom,shape=straight,waterlogged=false]";
        for side in -1..=1 {w.set(f.offset(0,0,side),stair);}
        s.pos=f.bottom_center().add(Vec3::new(0.4,0.5,0.));
        let mut policy=Endgame {sight_corridor:true,..Default::default()};
        assert!(policy.sight_room(&s,&w,false).is_none());
        w.set(jamb.offset(1,0,0),"stone_button[face=wall,facing=east,powered=false]");
        w.set(f,"cobblestone_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]");
        assert!(policy.sight_room(&s,&w,false).is_none());
        w.set(f,stair);
        s.crosshair=Some(Crosshair::Block{pos:button,face:[-1,0,0]});
        let (tool,_)=policy.sight_room(&s,&w,false).unwrap();
        assert!(matches!(tool.as_str(),"player.interact_crosshair"|"world.use_block"));
        assert!(policy.door_crossing(&s,&w).is_none());
        door(&mut w,p,"iron",true);
        assert!(policy.door_crossing(&s,&w).unwrap().forward>0.);
        s.pos=f.bottom_center().add(Vec3::new(0.9,0.42,0.));
        s.on_ground=false;
        s.vel.y= -0.08;
        assert!(policy.door_crossing(&s,&w).unwrap().forward>0.);
        s.vel.y=0.2;
        assert!(policy.door_crossing(&s,&w).is_none());
        assert!(policy.doors.crossing.is_none());
    }

    #[test]
    fn iron_requires_paired_jamb_buttons_and_matching_crosshair() {
        let (mut s, mut w, p) = corridor("iron");
        let mut doors = Doors::default();
        let jamb = p.offset(0, 1, 1);
        let button = jamb.offset(-1, 0, 0);
        w.set(jamb, "stone_bricks");
        w.set(button, "stone_button[face=wall,facing=west,powered=false]");
        assert!(doors.next(&s, &w).is_none());
        w.set(
            jamb.offset(1, 0, 0),
            "stone_button[face=wall,facing=east,powered=false]",
        );
        assert_eq!(doors.next(&s, &w).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [-1, 0, 0],
        });
        let (tool, args) = doors.next(&s, &w).unwrap();
        assert_eq!(tool, "world.use_block");
        assert_eq!(args.i("x"), Some(1));
        assert_eq!(args.i("z"), Some(1));
        assert_eq!(args.s("face"), Some("west"));
        door(&mut w, p, "iron", true);
        w.set(p.offset(1, -1, 0), "lava");
        assert!(doors.next(&s, &w).is_none());
    }

    fn recessed_corridor() -> (Snapshot, GridWorld, BlockPos) {
        let (mut s, mut w, p) = corridor("iron");
        s.pos.x = 0.42;
        for x in 0..=3 {
            w.set(BlockPos::new(x, 65, 1), "stone_bricks");
        }
        let button = p.offset(-1, 1, 1);
        w.set(button, "stone_button[face=wall,facing=west,powered=false]");
        w.set(
            p.offset(1, 1, 1),
            "stone_button[face=wall,facing=east,powered=false]",
        );
        s.crosshair = Some(Crosshair::Block { pos: button, face: [0, 0, -1] });
        (s, w, p)
    }

    #[test]
    fn failed_button_picks_change_aim_then_release_corridor_search() {
        let (mut s, w, _) = recessed_corridor();
        let mut doors = Doors::default();
        let mut angles = Vec::new();
        for _ in 0..4 {
            let (tool, args) = doors.next(&s, &w).unwrap();
            assert_eq!(tool, "player.look");
            let rotation = (args.f("yaw").unwrap(), args.f("pitch").unwrap());
            assert!(!angles.contains(&rotation));
            angles.push(rotation);
            s.tick += 3;
        }
        assert!(doors.next(&s, &w).is_none());
        s.tick += 399;
        assert!(doors.next(&s, &w).is_none());
        s.tick += 1;
        assert_eq!(doors.next(&s, &w).unwrap().0, "player.look");
    }

    #[test]
    fn stalled_step_back_yields_and_successful_step_preserves_last_aim() {
        let (mut s, mut w, p) = recessed_corridor();
        let mut doors = Doors::default();
        let from = s.pos;
        s.pos.x += 1.;
        let (tool, back) = doors.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(back.i("x"), Some(0));
        assert_eq!(back.b("allowBreak"), Some(false));
        assert_eq!(back.b("allowPlace"), Some(false));
        s.tick += 20;
        assert!(doors.next(&s, &w).is_none());
        s.tick += 401;
        assert_eq!(doors.next(&s, &w).unwrap().0, "baritone.goto");
        s.pos = from;
        for _ in 0..4 {
            s.tick += 5;
            assert_eq!(doors.next(&s, &w).unwrap().0, "player.look");
        }
        s.crosshair = Some(Crosshair::Block { pos: p.offset(-1, 1, 1), face: [-1, 0, 0] });
        assert_eq!(doors.next(&s, &w).unwrap().0, "player.interact_crosshair");
        assert_eq!(doors.next(&s, &w).unwrap().0, "game.get_state");
        door(&mut w, p, "iron", true);
        let (tool, exit) = doors.next(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(exit.i("x"), Some(3));
    }

    #[test]
    fn recessed_button_after_oak_crossing_wins_over_previous_room() {
        let (mut s, mut w, oak) = corridor("oak");
        let mut policy = Endgame::solved_for_test(s.pos);
        policy.survey = Survey::with_test_ray(s.pos);
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.crosshair = Some(Crosshair::Block {
            pos: oak.up(),
            face: [-1, 0, 0],
        });
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "world.use_block"
        );
        door(&mut w, oak, "oak", true);
        let (_, exit) = policy.sight_room(&s, &w, false).unwrap();
        assert_eq!(exit.i("x"), Some(3));
        s.pos = Vec3::new(3.42, 64., 0.5);
        s.tick += 20;
        for x in 3..=6 {
            w.set(BlockPos::new(x, 63, 0), "stone_bricks");
            w.set(BlockPos::new(x, 65, 1), "stone_bricks");
        }
        let iron = oak.offset(3, 0, 0);
        door(&mut w, iron, "iron", false);
        let button = iron.offset(-1, 1, 1);
        w.set(button, "stone_button[face=wall,facing=west,powered=false]");
        w.set(
            iron.offset(1, 1, 1),
            "stone_button[face=wall,facing=east,powered=false]",
        );
        assert_eq!(policy.sight_room(&s, &w, false).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [0, 0, -1],
        });
        assert_eq!(policy.sight_room(&s, &w, false).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [-1, 0, 0],
        });
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "player.interact_crosshair"
        );
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "game.get_state"
        );
        door(&mut w, iron, "iron", true);
        let (tool, exit) = policy.sight_room(&s, &w, false).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(exit.i("x"), Some(6));
        assert_eq!(exit.b("allowBreak"), Some(false));
    }

    #[test]
    fn missing_footing_or_unresponsive_door_does_not_capture_search() {
        let (mut s, mut w, p) = corridor("oak");
        let mut doors = Doors::default();
        w.set(s.feet().down(), "stone");
        assert!(doors.next(&s, &w).is_none());
        w.set(s.feet().down(), "stone_bricks");
        w.set(p.offset(1, 0, 0), "water");
        assert!(doors.next(&s, &w).is_none());
        w.set(p.offset(1, 0, 0), "air");
        for _ in 0..5 {
            assert_eq!(doors.next(&s, &w).unwrap().0, "world.use_block");
        }
        assert!(doors.next(&s, &w).is_none());
        s.tick += 401;
        assert!(doors.next(&s, &w).is_some());
    }
}
