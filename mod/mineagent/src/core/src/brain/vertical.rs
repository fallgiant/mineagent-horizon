//! Short pinned alternatives to cutting a staircase. All reads fail closed.
//! Never count future drops as climbing stock.
use super::{BlockPos, BlockView, Snapshot, soil_or_rock};
use crate::{
    blocks::BlockInfo,
    inventory,
    path::{Move, MoveKind, PathContext, cost},
};

const SIDES: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn stable(b: &BlockInfo) -> bool {
    b.full()
        && b.standable()
        && !b.falls
        && !b.is_water()
        && !b.is_lava()
        && !b.id.ends_with("_leaves")
        && !matches!(
            b.id.as_str(),
            "slime_block" | "ice" | "blue_ice" | "packed_ice"
        )
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.is_air())
}

fn clear_stance(s: &Snapshot, w: &dyn BlockView) -> bool {
    let p = s.feet();
    s.in_world
        && !s.creative
        && !s.dead
        && s.on_ground
        && !s.screen_open
        && s.menu.is_none()
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.health >= 8.
        && s.pos.is_finite()
        && clear(w, p)
        && clear(w, p.up())
        && !s
            .entities
            .iter()
            .any(|e| e.alive && (e.hostile || e.is_player) && e.pos.distance_sqr(s.pos) < 64.)
}

fn at_floor(s: &Snapshot) -> bool {
    (s.pos.y - s.feet().y as f64).abs() < 0.01
}

fn ready(s: &Snapshot, w: &dyn BlockView) -> bool {
    at_floor(s) && clear_stance(s, w)
}

fn safe_ring(w: &dyn BlockView, p: BlockPos) -> bool {
    SIDES.into_iter().all(|(x, z)| {
        w.block(p.offset(x, 0, z))
            .is_some_and(|b| !b.dangerous && !b.unsafe_floor && !b.is_water() && !b.is_lava())
    })
}

// Rechecked before every swing. Digital movement often arrives near the
// leading edge of a stair. The downward executor sneaks back to center and
// waits for a stationary stance before swinging, so accept ordinary drift
// here while still aborting rapid displacement or a change of support.
pub(super) fn can_cut(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    at_floor(s) && checked_column(s, w, p)
}

// During a one-cell fall the host can retain on_ground for the first
// fractional frame. Preserve the pin only. The executor checks physical
// landing separately before advancing or swinging again.
pub(super) fn retain_descent(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    if m.from != s.feet() || m.kind != MoveKind::Downward || m.to != m.from.down() {
        return false;
    }
    if at_floor(s) {
        return can_cut(s, w, m.to);
    }
    s.vel.y <= 0.
        && s.pos.sub(m.from.bottom_center()).horizontal_length() <= 0.16
        && s.vel.horizontal_length() < 0.035
        && checked_column(s, w, m.to)
}

fn checked_column(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    p == s.feet().down()
        && clear_stance(s, w)
        && s.vel.horizontal_length() < 0.3
        && w.block(p)
            .is_some_and(|b| stable(&b) && soil_or_rock(&b.id) && b.breakable())
        && w.block(p.down())
            .is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
        && safe_ring(w, p)
        && !super::super::prospect::cave_exposure(s, w, p)
}

pub(super) fn down(
    s: &Snapshot,
    w: &dyn BlockView,
    end: BlockPos,
    exit: Option<BlockPos>,
    ids: &[&str],
) -> Option<Vec<Move>> {
    let origin = s.feet();
    let depth = origin.y - end.y;
    if !(2..=4).contains(&depth)
        || !can_cut(s, w, origin.down())
        || s.food < 12
        || s.health < 12.
        || !ids
            .iter()
            .any(|id| matches!(*id, "iron_ore" | "diamond_ore" | "coal_ore"))
    {
        return None;
    }
    let climb = exit.map_or(0, |p| (p.y - origin.y).max(0));
    if inventory::throwaway_count(s) < (climb + depth + 4) as u32 {
        return None;
    }
    let ticks = |b: &BlockInfo| inventory::route_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &ticks);
    ctx.allow_water = false;
    let mut moves = Vec::new();
    let dx = (end.x - origin.x).signum();
    let dz = (end.z - origin.z).signum();
    for i in 1..=depth {
        let to = origin.offset(0, -i, 0);
        let tread = to.offset(i * dx, 0, i * dz);
        // Never replace a walkable descent or an approach to exposed ore.
        if !w
            .block(tread)
            .is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
            || SIDES.into_iter().any(|(x, z)| {
                w.block(tread.offset(x, 0, z))
                    .is_none_or(|b| ids.contains(&b.id.as_str()))
            })
        {
            return None;
        }
        let b = w.block(to)?;
        let cut = ctx.clear_cost(to);
        if !stable(&b)
            || !soil_or_rock(&b.id)
            || cut >= 60.
            || !safe_ring(w, to)
            || !w
                .block(to.down())
                .is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
            || super::super::prospect::cave_exposure(s, w, to)
        {
            return None;
        }
        moves.push(Move {
            from: to.up(),
            to,
            kind: MoveKind::Downward,
            cost: cut + cost::fall_ticks(1.),
            breaks: vec![to],
            place: None,
            sprint: false,
        });
    }
    Some(moves)
}

struct AfterStep<'a>(&'a dyn BlockView, &'a [BlockPos]);
impl BlockView for AfterStep<'_> {
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        if self.1.contains(&p) {
            Some(BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
}

// Rank at most four legal stair landings, in the caller's usual order.
// Forecast only their pinned cuts. No future drops count as scaffolding.
// The campaign commits the stair alone and reruns up() on the real landing.
pub(super) fn shaft_landing(
    s: &Snapshot,
    w: &dyn BlockView,
    steps: &[Move],
    exit: BlockPos,
) -> Option<usize> {
    let climb = exit.y - s.feet().y;
    if !(6..=129).contains(&climb)
        || inventory::throwaway_count(s) < (climb - 1) as u32
        || !ready(s, w)
    {
        return None;
    }
    let mut arrival = s.clone();
    steps.iter().take(4).position(|m| {
        // A shortcut must not spend an ore vein, even where the normal
        // emergency stair policy could legally harvest it.
        if m.breaks
            .iter()
            .any(|&p| w.block(p).is_none_or(|b| !soil_or_rock(&b.id)))
        {
            return false;
        }
        arrival.pos = m.to.bottom_center();
        let projected = AfterStep(w, &m.breaks);
        up(&arrival, &projected, Some(exit)).is_some()
    })
}

// Gravel collection can strand the player beneath a one-high overhang.
// Permit only a short, placement-only climb on a verified solid foundation.
// No loose floor is ever accepted by the general shaft or mining policies.
fn gravel_base(w: &dyn BlockView, origin: BlockPos) -> bool {
    gravel_base_on(w, origin, false)
}

fn gravel_base_on(w: &dyn BlockView, origin: BlockPos, ore_floor: bool) -> bool {
    let mut floor = origin.down();
    for _ in 0..=8 {
        let Some(b) = w.block(floor) else {
            return false;
        };
        if b.id != "gravel" {
            return floor != origin.down() && stable(&b) && (soil_or_rock(&b.id)
                || ore_floor && matches!(b.id.as_str(), "coal_ore" | "copper_ore" | "iron_ore"));
        }
        if !b.full()
            || !b.standable()
            || b.avoid_break
            || b.fluid != crate::blocks::Fluid::None
            || !safe_ring(w, floor)
        {
            return false;
        }
        floor = floor.down();
    }
    false
}

// A furnace or gravel survey can leave us one step below an existing
// underground return. This does not make gravel a general mining floor.
fn dry_tread(s:&Snapshot,w:&dyn BlockView,p:BlockPos)->bool {
    clear(w,p) && clear(w,p.up()) && safe_ring(w,p) && safe_ring(w,p.up())
        && w.block(p.down()).is_some_and(|b| if b.id=="gravel" {
            gravel_base(w,p)
        } else {stable(&b)})
        && !super::return_path::exposed(s,w,p)
        && !s.entities.iter().any(|e|e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
            && e.pos.distance_sqr(p.center())<36.)
}

// A player may be on ground with their centre over a hole and their
// heel still on the previous gravel column. Only walk onto the actual
// supporting face. Do not invent a diagonal shortcut or jump off the lip.
fn heel(s:&Snapshot,w:&dyn BlockView,to:BlockPos)->bool{
    let from=s.feet();
    let d=to.bottom_center().sub(s.pos);
    s.on_ground && at_floor(s) && d.x.abs()<0.8 && d.z.abs()<0.8
        && from.y==to.y && from.x.abs_diff(to.x)+from.z.abs_diff(to.z)==1
        && clear(w,from.down()) && safe_ring(w,from) && safe_ring(w,from.up())
        && w.block(from.down().down()).is_some_and(|b|stable(&b))
        && gravel_base(w,to) && dry_tread(s,w,to)
}

// A separate replan from the higher tread may find a low roof blocking
// an otherwise open exit. Clear only the one natural stone above our
// head, never the furnace or the support of a falling block.
fn roof(s:&Snapshot,w:&dyn BlockView,p:BlockPos)->bool{
    safe_ring(w,p) && w.block(p.up()).is_some_and(|b|stable(&b) && soil_or_rock(&b.id))
        && w.block(p).is_some_and(|b|b.is_air() ||
            matches!(b.id.as_str(),"stone"|"andesite"|"granite"|"diorite"|"deepslate"|"tuff")
            && stable(&b) && b.breakable() && !b.avoid_break
            && inventory::best_tool_for(s,&b).is_some())
}

fn quiet_gravel(s:&Snapshot)->bool{
    s.integrated && s.in_world && !s.dead && !s.creative && s.health>=8. && s.pos.is_finite()
        && matches!(s.dimension.as_str(),"overworld"|"minecraft:overworld")
        && !s.in_water && !s.in_lava && !s.on_fire && !s.gliding && !s.using_item
        && !s.screen_open && s.menu.is_none() && s.vehicle.is_none() && s.vehicle_id.is_none()
        && s.hurt_time==0 && s.damage_taken==0.
        && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e|e.is_player || e.short_kind()=="player")
}

// A gravel floor cannot fund an ordinary rising cut. Permit one level
// move onto a solid floor only if the newly opened stance can launch a
// normal stair. Never commit that stair until the real landing is seen.
fn gravel_passage(
    s: &Snapshot,
    w: &dyn BlockView,
    from: BlockPos,
    to: BlockPos,
    allow_open: bool,
) -> Option<f64> {
    let head = to.up();
    if from.y != to.y || from.x.abs_diff(to.x) + from.z.abs_diff(to.z) != 1
        || (s.feet() != from && s.feet() != to)
        || !gravel_base(w, from) || !dry_tread(s, w, from)
        || !clear(w, to) || !safe_ring(w, head)
        || !w.block(to.down()).is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
        || !w.block(head.up()).is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
    { return None; }
    let b = w.block(head)?;
    let cut = if b.is_air() && allow_open {
        0.
    } else {
        if s.feet() != from || !ready(s,w) || b.id != "dirt" || !stable(&b) || !b.breakable() || b.avoid_break
            || crate::interact::exposed_hit(w, s.eye(), head).is_none()
        { return None; }
        inventory::route_break_ticks(s, &b)? + cost::BREAK_ADDITIONAL
    };
    let pins = [head];
    let view = AfterStep(w, &pins);
    if !dry_tread(s, &view, to) { return None; }
    let mut landed = s.clone();
    landed.pos = to.bottom_center();
    super::upwards_step(&landed, &view, 0, None)?;
    Some(cut)
}

// Walk the open flight first. Even a confirmed obstruction must be
// observed again on the final landing before a separate cut can start.
pub(super) fn gravel_walk(s:&Snapshot,w:&dyn BlockView,allow_cut:bool)->Option<Vec<Move>>{
    let mut from=s.feet();
    if !quiet_gravel(s) || !ready(s,w) {return None;}
    let mut steps=Vec::new();
    if clear(w,from.down()){
        let to=SIDES.into_iter().map(|(x,z)|from.offset(x,0,z)).find(|&q|heel(s,w,q))?;
        steps.push(Move{from,to,kind:MoveKind::Traverse,cost:cost::WALK_ONE_BLOCK,
            breaks:vec![],place:None,sprint:false});
        from=to;
    }
    for _ in 0..3{
        let loose=gravel_base(w,from);
        if !loose && (!steps.is_empty() || !SIDES.into_iter().any(|(x,z)|
            w.block(from.offset(x,0,z)).is_some_and(|b|b.id=="gravel"))){break;}
        if !dry_tread(s,w,from){break;}
        let head=from.up().up();
        let cut=!clear(w,head);
        if cut && !(allow_cut && steps.is_empty() && loose && roof(s,w,head)){break;}
        let Some(to)=SIDES.into_iter().map(|(x,z)|from.offset(x,1,z))
            .filter(|&q|w.block(q.down()).is_some_and(|b|if b.id=="gravel" {!cut}
                else {loose && (soil_or_rock(&b.id)|| b.id=="furnace")}))
            .filter(|&q|dry_tread(s,w,q))
            .min_by_key(|q|w.block(q.down()).is_none_or(|b|b.falls))
        else{break};
        steps.push(Move{from,to,kind:MoveKind::Ascend,cost:cost::WALK_ONE_BLOCK+cost::jump_one_block(),
            breaks:if cut {vec![head]}else{vec![]},place:None,sprint:false});
        from=to;
        if cut{break;}
    }
    if steps.is_empty() && allow_cut && gravel_base(w, from) {
        for (x,z) in SIDES {
            let to = from.offset(x,0,z);
            if let Some(cut) = gravel_passage(s,w,from,to,false) {
                return Some(vec![Move { from, to, kind: MoveKind::Traverse,
                    cost: cost::WALK_ONE_BLOCK + cut, breaks: vec![to.up()], place: None, sprint: false }]);
            }
        }
    }
    (!steps.is_empty()).then_some(steps)
}

pub(super) fn retain_gravel_walk(s:&Snapshot,w:&dyn BlockView,m:&Move)->bool{
    if !quiet_gravel(s) || m.place.is_some() || m.sprint {return false;}
    if m.kind == MoveKind::Traverse && m.breaks == [m.to.up()] {
        return gravel_passage(s,w,m.from,m.to,true).is_some();
    }
    if !dry_tread(s,w,m.to){return false;}
    if m.kind==MoveKind::Traverse {
        return m.breaks.is_empty() && gravel_base(w,m.to)
            && (s.feet()==m.to || s.feet()==m.from && heel(s,w,m.to));
    }
    let head=m.from.up().up();
    m.kind==MoveKind::Ascend && m.to.y==m.from.y+1
        && m.from.x.abs_diff(m.to.x)+m.from.z.abs_diff(m.to.z)==1
        && dry_tread(s,w,m.from) && if m.breaks.is_empty(){clear(w,head)} else {
            m.breaks==[head] && gravel_base(w,m.from) && roof(s,w,head)
                && w.block(m.to.down()).is_some_and(|b|stable(&b)&& (soil_or_rock(&b.id)||b.id=="furnace"))
        }
}

// A low gravel lip can hide a shallow, already dug gallery. Permit a
// short dip only when we can walk back up onto solid terrain at the
// original height. Never authorize mining on the buried ore supports.
fn gallery_tread(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    clear(w,p) && clear(w,p.up()) && safe_ring(w,p) && safe_ring(w,p.up())
        && w.block(p.down()).is_some_and(|b| if b.id=="gravel" {
            gravel_base_on(w,p,true)
        } else { stable(&b) && soil_or_rock(&b.id) })
        && !super::return_path::exposed(s,w,p)
        && !s.entities.iter().any(|e| e.alive && (e.hostile || e.fuse_lit || e.targeting_me)
            && e.pos.distance_sqr(p.center()) < 36.)
}

fn gallery_step(s: &Snapshot, w: &dyn BlockView, from: BlockPos, to: BlockPos) -> Option<Move> {
    if from.x.abs_diff(to.x)+from.z.abs_diff(to.z)!=1 || !gallery_tread(s,w,to) {return None;}
    // The lower tread needs clearance both for the jump and when
    // traversing the same edge in reverse.
    let (kind, extra) = match to.y-from.y {
        0 => (MoveKind::Traverse,0.),
        -1 if clear(w,to.up().up()) && safe_ring(w,to.up().up()) =>
            (MoveKind::Descend,cost::fall_ticks(1.)),
        1 if clear(w,from.up().up()) && safe_ring(w,from.up().up()) =>
            (MoveKind::Ascend,cost::jump_one_block()),
        _ => return None,
    };
    Some(Move{from,to,kind,cost:cost::WALK_ONE_BLOCK+extra,breaks:vec![],place:None,sprint:false})
}

// Gravel extraction can leave only a heel on the old face. The cell
// under the centre is already open, so neither standing on that gravel
// nor mining it is necessary. Prove a separate solid exit before moving.
pub(super) fn heel_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    let from = s.feet();
    let to = from.down();
    if !quiet_gravel(s) || !ready(s, w) || !s.vel.is_finite()
        || s.vel.horizontal_length() > 0.055
        || !SIDES.into_iter().any(|(x,z)| heel(s,w,from.offset(x,0,z)))
        || !gallery_tread(s,w,to) || !w.block(to.down()).is_some_and(|b|stable(&b))
    { return None; }
    let exit = SIDES.into_iter().filter_map(|(x,z)| {
        let lip = from.offset(x,0,z);
        if !w.block(lip.down()).is_some_and(|b|stable(&b)) {return None;}
        let step = gallery_step(s,w,to,lip)?;
        // Prefer a lip with another clear walk beyond this shallow pocket.
        let options = SIDES.into_iter().filter(|&(dx,dz)| {
            let p = lip.offset(dx,0,dz);
            p != from && w.block(p.down()).is_some_and(|b|stable(&b)) && gallery_tread(s,w,p)
        }).count();
        Some((options,step))
    }).max_by_key(|(options,_)|*options)?.1;
    Some(vec![Move { from, to, kind:MoveKind::Descend,
        cost:cost::WALK_ONE_BLOCK + cost::fall_ticks(1.), breaks:vec![], place:None, sprint:false }, exit])
}

pub(super) fn retain_heel_exit(s:&Snapshot,w:&dyn BlockView,moves:&[Move])->bool {
    let [drop,exit] = moves else {return false;};
    quiet_gravel(s) && drop.kind==MoveKind::Descend && drop.to==drop.from.down()
        && exit.from==drop.to && exit.kind==MoveKind::Ascend
        && moves.iter().all(|m|m.breaks.is_empty() && m.place.is_none() && !m.sprint
            && w.block(m.to.down()).is_some_and(|b|stable(&b)))
        && gallery_tread(s,w,drop.to)
        && gallery_step(s,w,exit.from,exit.to).is_some_and(|m|m.kind==MoveKind::Ascend)
}

// A two-block lip into an old shaft needs one cut from stable rock.
// The entire ascent remains reversible. Never cut the gravel, its base,
// the ceiling or a supporting cell under a falling block.
fn gallery_lip(s:&Snapshot,w:&dyn BlockView,from:BlockPos,to:BlockPos)->Option<Move>{
    if from.y+1!=to.y || s.health<14. || s.food<12
        || !w.block(from.down()).is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
        || !(1..=3).all(|y|clear(w,to.offset(0,y,0)) && safe_ring(w,to.offset(0,y,0)))
    {return None;}
    let b=w.block(to)?;
    if !stable(&b) || b.avoid_break || !b.breakable()
        || !matches!(b.id.as_str(),"stone"|"andesite"|"granite"|"diorite"|"deepslate"|"tuff")
        || !inventory::best_tool_for(s,&b).and_then(|slot|s.item(slot)).is_some_and(|it|
            it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|left|left>1))
    {return None;}
    let cut=[to];
    let view=AfterStep(w,&cut);
    let mut step=gallery_step(s,&view,from,to)?;
    step.breaks.push(to);
    step.cost+=inventory::route_break_ticks(s,&b)? +cost::BREAK_ADDITIONAL;
    Some(step)
}

// A spent mine can have a low, unbroken roof over a pocket of settled
// gravel. Walk to a verified stone riser before cutting. Never promote
// gravel to generic mining footing, especially for a downward probe.
fn ramp_tread(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    gravel_base(w, p) && dry_tread(s, w, p)
}

fn ramp_clearance(s: &Snapshot, w: &dyn BlockView, from: BlockPos, to: BlockPos) -> bool {
    let cells = [from.up().up(), to, to.up()];
    let solid = |p| {
        w.block(p)
            .is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
    };
    from.x.abs_diff(to.x) + from.z.abs_diff(to.z) == 1
        && to.y == from.y + 1
        && solid(to.down())
        && cells.iter().all(|&p| {
            safe_ring(w, p)
                && (clear(w, p)
                    || solid(p) && w.block(p).is_some_and(|b| b.breakable() && !b.avoid_break))
        })
        && [from.up().up().up(), to.up().up()]
            .into_iter()
            .all(|p| clear(w, p) || solid(p))
        && !super::return_path::exposed(s, &AfterStep(w, &cells), to)
}

pub(super) fn retain_ramp(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    quiet_gravel(s)
        && !m.sprint
        && m.place.is_none()
        && ramp_tread(s, w, m.from)
        && match m.kind {
            MoveKind::Traverse => {
                m.from.dist_sqr(m.to) == 1
                    && m.to.y == m.from.y
                    && m.breaks.is_empty()
                    && ramp_tread(s, w, m.to)
            }
            MoveKind::Ascend => {
                ramp_clearance(s, w, m.from, m.to)
                    && [m.from.up().up(), m.to, m.to.up()]
                        .into_iter()
                        .all(|p| clear(w, p) || m.breaks.contains(&p))
            }
            _ => false,
        }
}

pub(super) fn gravel_ramp(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    use std::collections::{BTreeMap, VecDeque};
    let start = s.feet();
    if !quiet_gravel(s)
        || !ready(s, w)
        || !ramp_tread(s, w, start)
        || !s.inventory.iter().take(36).flatten().any(|it| {
            it.short().ends_with("_pickaxe") && it.durability_left().is_some_and(|n| n >= 8)
        })
    {
        return None;
    }
    let cost = |b: &BlockInfo| {
        (soil_or_rock(&b.id) && stable(b) && !b.avoid_break)
            .then(|| inventory::best_break_ticks(s, b))
            .flatten()
    };
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    ctx.allow_parkour = false;
    ctx.allow_sprint = false;
    let mut queue = VecDeque::from([(start, 0)]);
    let mut prev = BTreeMap::<BlockPos, Move>::new();
    for _ in 0..12 {
        let (from, n) = queue.pop_front()?;
        let mut moves = Vec::new();
        ctx.neighbours(from, &mut moves);
        if let Some(step) = moves
            .into_iter()
            .filter(|m| {
                m.kind == MoveKind::Ascend && m.place.is_none() && ramp_clearance(s, w, from, m.to)
            })
            .min_by_key(|m| m.breaks.len())
        {
            if from == start {
                return Some(vec![step]);
            }
            let mut path = Vec::new();
            let mut p = from;
            while p != start {
                let m = prev.remove(&p)?;
                p = m.from;
                path.push(m);
            }
            path.reverse();
            return Some(path);
        }
        if n >= 3 {
            continue;
        }
        for (x, z) in SIDES {
            let to = from.offset(x, 0, z);
            if to == start || prev.contains_key(&to) || !ramp_tread(s, w, to) {
                continue;
            }
            prev.insert(
                to,
                Move {
                    from,
                    to,
                    kind: MoveKind::Traverse,
                    cost: cost::WALK_ONE_BLOCK,
                    breaks: vec![],
                    place: None,
                    sprint: false,
                },
            );
            queue.push_back((to, n + 1));
        }
    }
    None
}

pub(super) fn gravel_gallery(s: &Snapshot,w: &dyn BlockView,allow_cut:bool) -> Option<Vec<Move>> {
    use std::collections::{BTreeMap, VecDeque};
    let start=s.feet();
    if !quiet_gravel(s) || !ready(s,w) || !gravel_base_on(w,start,true)
        || !gallery_tread(s,w,start) {return None;}
    let mut queue=VecDeque::from([(start,0)]);
    let mut prev=BTreeMap::<BlockPos,Move>::new();
    for _ in 0..24 {
        let (from,n)=queue.pop_front()?;
        let low=from.y<start.y;
        for dy in [if low {1} else {-1},0] {
            for (x,z) in SIDES {
                let to=from.offset(x,dy,z);
                if to==start || prev.contains_key(&to) || (dy!=1 && !clear(w,to)) {continue;}
                // Stay on the gravel lip before dipping. The lower lane
                // and its exit must have independent, solid supports.
                if !w.block(to.down()).is_some_and(|b| (b.id=="gravel")==(!low && dy==0)) {continue;}
                let Some(m)=gallery_step(s,w,from,to).or_else(||
                    (allow_cut && dy==1).then(||gallery_lip(s,w,from,to)).flatten()
                ) else {continue};
                prev.insert(to,m);
                if dy==1 {
                    let mut path=Vec::new();
                    let mut p=to;
                    while p!=start {
                        let step=prev.remove(&p)?;
                        p=step.from;
                        path.push(step);
                    }
                    path.reverse();
                    return Some(path);
                }
                if n<4 {queue.push_back((to,n+1));}
            }
        }
    }
    None
}

pub(super) fn retain_gallery(s:&Snapshot,w:&dyn BlockView,moves:&[Move],index:usize)->bool {
    quiet_gravel(s) && (2..=5).contains(&moves.len())
        && gravel_base_on(w,moves[0].from,true) && gallery_tread(s,w,moves[0].from)
        && moves.iter().enumerate().all(|(i,m)| m.place.is_none() && !m.sprint
            && w.block(m.to.down()).is_some_and(|b| (b.id=="gravel")==
                (m.kind==MoveKind::Traverse && m.to.y==moves[0].from.y))
            && if m.breaks.is_empty() || clear(w,m.to) {
                gallery_step(s,w,m.from,m.to).is_some_and(|step|step.kind==m.kind)
            } else {
                i+1==moves.len() && m.breaks==[m.to] && m.kind==MoveKind::Ascend
                    && gallery_lip(s,w,m.from,m.to).is_some()
                    && (index<i || (s.feet()==m.from && ready(s,w)
                        && crate::interact::exposed_hit(w,s.eye(),m.to).is_some()))
            })
}

// A shaft can end directly on a supported gravel lens. Never treat it
// as a diggable floor. Raise the landing inside the empty shaft only
// when a fresh three-step staircase through solid rock clears the lens.
// The ordinary prospect planner chooses the actual cuts after landing.
pub(super) fn gravel_branch(
    s: &Snapshot, w: &dyn BlockView, recent: &[BlockPos],
) -> Option<Vec<Move>> {
    let f = s.feet();
    if f.y >= 0 || f.y < w.min_y() + 6 || !gravel_base(w, f)
        || !quiet_gravel(s) || !ready(s, w) || s.health < 12. || s.food < 12
        || !s.inventory.iter().take(36).flatten().any(|item| item.count > 0
            && matches!(item.short(), "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe")
            && item.durability_left().is_some_and(|n| n >= 16))
        || !SIDES.into_iter().all(|(x,z)| w.block(f.offset(x,0,z))
            .is_some_and(|b| stable(&b)))
    {
        return None;
    }
    let cost = |b: &BlockInfo| inventory::route_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &cost);
    ctx.allow_water = false;
    ctx.allow_place = false;
    let rock = |q| w.block(q).is_some_and(|b| stable(&b) && !b.avoid_break
        && matches!(b.id.as_str(), "deepslate" | "stone" | "granite" | "andesite" | "diorite" | "tuff"));
    let mut moves = vec![];
    for rise in 1..=3 {
        let top = f.offset(0, rise, 0);
        if inventory::throwaway_count(s) < (rise + 4) as u32
            || !clear(w, top.up()) || !safe_ring(w, top) || !safe_ring(w, top.up())
            || super::super::prospect::cave_exposure(s, w, top)
        {
            return None;
        }
        moves.push(Move {
            from: top.down(), to: top, kind: MoveKind::Pillar,
            cost: cost::PLACE_ONE_BLOCK + cost::jump_one_block(),
            breaks: vec![], place: Some(top.down()), sprint: false,
        });
        if clear(w, top.up().up()) && SIDES.into_iter().any(|(x, z)| {
            let last = top.offset(3*x, -3, 3*z);
            recent.iter().all(|p| p.dist_sqr(last) > 4)
                && (1..=3).all(|i| {
                    let q = top.offset(i*x, -i, i*z);
                    rock(q.down()) && !super::super::prospect::cave_exposure(s,w,q)
                        && [q, q.up(), q.up().up()].into_iter().all(|p|
                            rock(p) && safe_ring(w,p) && ctx.clear_cost(p) < cost::INF)
                })
        }) {
            return Some(moves);
        }
    }
    None
}

pub(super) fn retain_gravel_branch(s: &Snapshot, w: &dyn BlockView, moves: &[Move]) -> bool {
    let Some(first) = moves.first() else { return false };
    gravel_base(w, first.from) && quiet_gravel(s)
        && !s.entities.iter().any(|e|e.alive && e.hostile && e.pos.distance_sqr(s.pos)<64.)
        && moves.iter().all(|m| m.kind == MoveKind::Pillar && m.to == m.from.up()
            && m.place == Some(m.from) && m.breaks.is_empty()
            && safe_ring(w,m.from) && safe_ring(w,m.to) && safe_ring(w,m.to.up())
            && !super::super::prospect::cave_exposure(s,w,m.to)
            && w.block(m.from).is_some_and(|b| b.is_air() || stable(&b) && inventory::is_throwaway(&b.id)))
        && moves.last().is_some_and(|m| clear(w,m.to) && clear(w,m.to.up()) && clear(w,m.to.up().up()))
}

pub(super) fn gravel_exit(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    let origin = s.feet();
    if !gravel_base(w, origin)
        || !ready(s, w)
        || !s.integrated
        || s.health < 12.
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
        || !safe_ring(w, origin)
        || SIDES.into_iter().any(|(x, z)| {
            // A dip beneath an overhang need not have a usable onward step.
            // Defer to dry walks and open ascents at this level or above.
            let side = origin.offset(x, 0, z);
            super::return_path::dry_step(s, w, origin, side, MoveKind::Traverse).is_some()
                || super::return_path::dry_step(s, w, origin, side.up(), MoveKind::Ascend).is_some()
        })
    {
        return None;
    }
    for (x, z) in SIDES {
        let dip = origin.offset(x, -1, z);
        if let Some(step) = super::return_path::dry_step(s, w, origin, dip, MoveKind::Descend)
            && !super::super::prospect::cave_exposure(s, w, dip)
        {
            let mut preview = s.clone();
            preview.pos = dip.bottom_center();
            if super::upwards_step(&preview, w, 0, None).is_some() {
                return Some(vec![step]);
            }
        }
    }
    let mut moves = Vec::new();
    for i in 1..=inventory::throwaway_count(s).min(4) as i32 {
        let to = origin.offset(0, i, 0);
        if !clear(w, to.up())
            || !safe_ring(w, to)
            || !safe_ring(w, to.up())
            || super::super::prospect::cave_exposure(s, w, to)
        {
            return None;
        }
        moves.push(Move {
            from: to.down(),
            to,
            kind: MoveKind::Pillar,
            cost: cost::PLACE_ONE_BLOCK + cost::jump_one_block(),
            breaks: vec![],
            place: Some(to.down()),
            sprint: false,
        });
        for (x, z) in SIDES {
            let exit = to.offset(x, 0, z);
            if w.block(exit.down()).is_some_and(|b| stable(&b))
                && !super::super::prospect::cave_exposure(s, w, exit)
                && let Some(step) = super::return_path::dry_step(s, w, to, exit, MoveKind::Traverse)
            {
                moves.push(step);
                return Some(moves);
            }
        }
    }
    None
}

pub(super) fn retain_gravel_exit(s: &Snapshot, w: &dyn BlockView, moves: &[Move]) -> bool {
    let (Some(first), Some(last)) = (moves.first(), moves.last()) else {
        return false;
    };
    gravel_base(w, first.from)
        && super::return_path::still_safe(s, w, last)
        && !super::super::prospect::cave_exposure(s, w, last.to)
        && moves[..moves.len() - 1].iter().all(|m| {
            safe_ring(w, m.to)
                && safe_ring(w, m.to.up())
                && !super::super::prospect::cave_exposure(s, w, m.to)
                && w.block(m.from)
                    .is_some_and(|b| b.is_air() || stable(&b) && inventory::is_throwaway(&b.id))
        })
}

// A restarted mission has no breadcrumb at the mouth. Reconstruct only
// an open narrow shaft, never dig for a hypothetical exit through a roof.
pub(super) fn open_mouth(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let origin = s.feet();
    if !s.integrated
        || !ready(s, w)
        || !SIDES.iter().all(|&(x, z)| {
            let q = origin.offset(x, 0, z);
            w.block(q).is_some_and(|b| b.full()) && w.block(q.up()).is_some_and(|b| b.full())
        })
    {
        return None;
    }
    first_landing(w, origin)
}

fn first_landing(w: &dyn BlockView, origin: BlockPos) -> Option<BlockPos> {
    for dy in 1..=16 {
        let to = origin.offset(0, dy, 0);
        if !clear(w, to.up()) || !safe_ring(w, to) || !safe_ring(w, to.up()) {
            return None;
        }
        if SIDES.iter().any(|&(x, z)| {
            let q = to.offset(x, 0, z);
            clear(w, q) && clear(w, q.up()) && w.block(q.down()).is_some_and(|b| stable(&b))
        }) {
            return Some(to);
        }
    }
    None
}

// One step below the foot of a vertical probe, the ceiling no longer
// leads to its mouth. Only rejoin a narrow open column with a paid,
// cut-free climb and a dry step off the top. Commit the stair alone.
pub(super) fn rejoin_shaft(s: &Snapshot, w: &dyn BlockView) -> Option<(Move, BlockPos)> {
    if !s.integrated || !ready(s, w) {
        return None;
    }
    let from = s.feet();
    let mut arrival = s.clone();
    SIDES.into_iter().find_map(|(dx, dz)| {
        let to = from.offset(dx, 1, dz);
        let step = super::return_path::dry_step(s, w, from, to, MoveKind::Ascend)?;
        super::return_path::dry_step(s, w, to, from, MoveKind::Descend)?;
        if !SIDES.into_iter().all(|(x, z)| {
            let q = to.offset(x, 0, z);
            q == from.up() || [q, q.up()].into_iter().all(|p| w.block(p).is_some_and(|b| stable(&b)))
        }) {
            return None;
        }
        arrival.pos = to.bottom_center();
        let mouth = first_landing(w, to)?;
        ore_return(&arrival, w, mouth)?;
        Some((step, mouth))
    })
}

fn can_disembark(s: &Snapshot, w: &dyn BlockView, mouth: BlockPos) -> bool {
    SIDES.into_iter().any(|(x, z)| {
        let q = mouth.offset(x, 0, z);
        w.block(q.down()).is_some_and(|b| stable(&b))
            && super::return_path::dry_step(s, w, mouth, q, MoveKind::Traverse).is_some()
            && !super::super::prospect::cave_exposure(s, w, q)
    })
}

// Ore probes can bottom out above water. Honor the entire observed
// opening through each four-block handoff, including stepping off the cap.
// No cutting to recover a remembered mouth if the world has changed.
pub(super) fn ore_return(s: &Snapshot, w: &dyn BlockView, mouth: BlockPos) -> Option<Vec<Move>> {
    let p = s.feet();
    if p.x != mouth.x
        || p.z != mouth.z
        || !(0..=128).contains(&(mouth.y - p.y))
        || !ready(s, w)
        || !safe_ring(w, mouth)
        || !safe_ring(w, mouth.up())
        || !(0..=mouth.y - p.y + 1).all(|dy| clear(w, p.offset(0, dy, 0)))
    {
        return None;
    }
    if p != mouth {
        // Recheck the actual landing and remaining column before each
        // pillar leg, including after a lateral handoff.
        if !can_disembark(s, w, mouth) {
            return None;
        }
        return up(s, w, Some(mouth));
    }
    if !w.block(p.down()).is_some_and(|b| stable(&b)) {
        return None;
    }
    // Prefer a corridor to a one-cell recess. Each landing has a dry
    // support and an edit-free return across the newly filled shaft.
    SIDES
        .into_iter()
        .filter_map(|(x, z)| {
            let mut route = Vec::new();
            for n in 1..=4 {
                let q = p.offset(x * n, 0, z * n);
                let Some(step) =
                    super::return_path::dry_step(s, w, q.offset(-x, 0, -z), q, MoveKind::Traverse)
                        .filter(|_| {
                            w.block(q.down()).is_some_and(|b| stable(&b))
                                && !super::super::prospect::cave_exposure(s, w, q)
                        })
                else {
                    break;
                };
                route.push(step);
            }
            (!route.is_empty()).then_some(route)
        })
        .max_by_key(Vec::len)
}

pub(super) fn up(s: &Snapshot, w: &dyn BlockView, exit: Option<BlockPos>) -> Option<Vec<Move>> {
    climb(s, w, exit, false)
}

// Called only for a failed long-range, solved travel leg. Unlike a mine
// return, require a near-surface opening and enough tool wear for the column.
pub(super) fn travel_up(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    climb(s, w, None, true)
}

fn climb(
    s: &Snapshot,
    w: &dyn BlockView,
    exit: Option<BlockPos>,
    travel: bool,
) -> Option<Vec<Move>> {
    let origin = s.feet();
    if !ready(s, w)
        || !w
            .block(origin.down())
            .is_some_and(|b| stable(&b) && !b.avoid_break)
    {
        return None;
    }
    let limit = if travel { 32 } else { 128 };
    let available = inventory::throwaway_count(s).min(limit) as i32;
    let mut cuts = 0;
    let ticks = |b: &BlockInfo| inventory::route_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &ticks);
    ctx.allow_water = false;
    let mut moves = Vec::new();
    for i in 1..=available {
        let to = origin.offset(0, i, 0);
        let head = to.up();
        let b = w.block(head)?;
        let space = b.is_air() || travel && walk_through(&b);
        if head.y >= w.max_y()
            || !(space || stable(&b) && soil_or_rock(&b.id))
            || !safe_ring(w, head)
            || !safe_ring(w, to)
            || super::super::prospect::cave_exposure(s, w, to)
        {
            return None;
        }
        if !space {
            cuts += 1;
        }
        let cut = ctx.clear_cost(head);
        if cut >= 60. {
            return None;
        }
        if i <= 4 {
            moves.push(Move {
                from: to.down(),
                to,
                kind: MoveKind::Pillar,
                cost: cut + cost::PLACE_ONE_BLOCK + cost::jump_one_block(),
                breaks: if space { vec![] } else { vec![head] },
                place: Some(to.down()),
                sprint: false,
            });
        }
        // Prove there is a way off this column before committing even the first block.
        if travel {
            if to.y >= 48
                && space
                && w.block(to).is_some_and(|floor| walk_through(&floor))
                && SIDES.into_iter().any(|(x, z)| {
                    let q = to.offset(x, 0, z);
                    super::return_path::safe(s, w, q)
                        && !super::super::prospect::cave_exposure(s, w, q)
                })
                && s.inventory.iter().take(36).flatten().any(|it| {
                    it.short().ends_with("_pickaxe")
                        && it.durability_left().is_some_and(|n| n > cuts + 2)
                })
            {
                return Some(moves);
            }
            continue;
        }
        if (exit.is_none_or(|p| to.y >= p.y)
            || to.y >= 48 && (2..=7).all(|dy| clear(w, to.offset(0, dy, 0))))
            && SIDES.into_iter().any(|(x, z)| {
                let q = to.offset(x, 0, z);
                clear(w, q) && clear(w, q.up()) && w.block(q.down()).is_some_and(|b| stable(&b))
            })
        {
            return Some(moves);
        }
    }
    None
}

fn walk_through(b: &BlockInfo) -> bool {
    b.passable()
        && !b.is_water()
        && (b.is_air()
            || matches!(
                b.id.as_str(),
                "leaf_litter"
                    | "short_grass"
                    | "tall_grass"
                    | "fern"
                    | "large_fern"
                    | "pink_petals"
                    | "wildflowers"
            ))
}

// Below the crown, anchored foliage is no longer visible beside a trunk.
// Require an uninterrupted upright column rooted in soil and a dry way off
// it. Only cut one log, then test the shorter side drop on the next survey.
pub(super) fn trunk(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    ready(s, w).then_some(())?;
    rooted_step(s, w, s.feet())
}

// A natural leaf cap immediately above an upright trunk is safe to remove
// underfoot. A suspended crown with air underneath is never a dig target.
fn rooted_step(s: &Snapshot, w: &dyn BlockView, from: BlockPos) -> Option<Move> {
    let first = from.down();
    let support = w.block(first)?;
    let cap = support.id.ends_with("_leaves");
    let log = if cap {
        if !support.breakable()
            || !support.standable()
            || !support.full()
            || !safe_ring(w, first)
            || !w.state_string(first)?.contains("persistent=false")
        {
            return None;
        }
        w.block(first.down())?
    } else {
        support.clone()
    };
    if !log.id.ends_with("_log") {
        return None;
    }
    for depth in (if cap { 2 } else { 1 })..=32 {
        let p = from.offset(0, -depth, 0);
        let b = w.block(p)?;
        if b.id != log.id
            || !stable(&b)
            || !b.breakable()
            || !safe_ring(w, p)
            || !w.state_string(p)?.contains("axis=y")
            || super::super::prospect::cave_exposure(s, w, p)
        {
            return None;
        }
        let under = w.block(p.down())?;
        if under.id == log.id {
            continue;
        }
        if !stable(&under)
            || !matches!(
                under.id.as_str(),
                "dirt" | "grass_block" | "coarse_dirt" | "podzol" | "rooted_dirt" | "mycelium"
            )
            || !SIDES.into_iter().any(|(x, z)| {
                let q = p.offset(x, 0, z);
                w.block(q.down()).is_some_and(|b| stable(&b))
                    && [q, q.up()]
                        .into_iter()
                        .all(|v| w.block(v).is_some_and(|b| walk_through(&b)))
            })
        {
            return None;
        }
        return Some(Move {
            from,
            to: first,
            kind: MoveKind::Downward,
            cost: inventory::route_break_ticks(s, &support)? + cost::fall_ticks(1.),
            breaks: vec![first],
            place: None,
            sprint: false,
        });
    }
    None
}

// When the block directly below would drop us through thin leaves, walk
// along a continuous natural cap toward a proven trunk instead of selecting
// another arbitrary bearing. Only dispatch the first step on each survey.
fn approach(s: &Snapshot, w: &dyn BlockView) -> Option<Move> {
    let from = s.feet();
    SIDES
        .into_iter()
        .filter_map(|(x, z)| {
            for distance in 1..=4 {
                let q = from.offset(x * distance, 0, z * distance);
                if !clear(w, q) || !clear(w, q.up()) || !safe_ring(w, q) {
                    return None;
                }
                if rooted_step(s, w, q).is_some() {
                    return Some((
                        distance,
                        Move {
                            from,
                            to: from.offset(x, 0, z),
                            kind: MoveKind::Traverse,
                            cost: cost::WALK_ONE_BLOCK,
                            breaks: Vec::new(),
                            place: None,
                            sprint: false,
                        },
                    ));
                }
                let b = w.block(q.down())?;
                let state = w.state_string(q.down())?;
                if !b.standable()
                    || !b.full()
                    || !b.id.ends_with("_leaves")
                    || b.is_water()
                    || !state.contains("persistent=false")
                    || state.contains("distance=7")
                {
                    return None;
                }
            }
            None
        })
        .min_by_key(|(n, _)| *n)
        .map(|(_, m)| m)
}

// A tree spawn can have no other connected tread. Check the entire drop
// and the ground one block beyond it, including digital movement overshoot.
pub(super) fn crown(s: &Snapshot, w: &dyn BlockView, allow_break: bool) -> Option<Move> {
    let from = s.feet();
    if !ready(s, w)
        || !w
            .block(from.down())
            .is_some_and(|b| b.id.ends_with("_leaves") || b.id.ends_with("_log"))
    {
        return None;
    }
    let ticks = |b: &BlockInfo| inventory::route_break_ticks(s, b);
    let mut ctx = PathContext::new(w, &ticks);
    ctx.allow_water = false;
    SIDES
        .into_iter()
        .filter_map(|(x, z)| {
            let next = from.offset(x, 0, z);
            let mut breaks = Vec::new();
            for dy in (-3..=1).rev() {
                let p = next.offset(0, dy, 0);
                let b = w.block(p)?;
                if !walk_through(&b) {
                    if !allow_break
                        || !b.id.ends_with("_leaves")
                        || !breaks.is_empty()
                        || ctx.clear_cost(p) >= cost::INF
                        || crate::interact::exposed_hit(w, s.eye(), p).is_none()
                    {
                        return None;
                    }
                    breaks.push(p);
                }
                if dy >= 0
                    || !w
                        .block(p.down())
                        .is_some_and(|b| stable(&b) && soil_or_rock(&b.id))
                {
                    continue;
                }
                let runout = p.offset(x, 0, z);
                if !w.block(runout).is_some_and(|b| walk_through(&b))
                    || !w.block(runout.up()).is_some_and(|b| walk_through(&b))
                    || !w.block(runout.down()).is_some_and(|b| stable(&b))
                    || !safe_ring(w, p)
                {
                    return None;
                }
                return Some(Move {
                    from,
                    to: p,
                    kind: if dy == -1 {
                        MoveKind::Descend
                    } else {
                        MoveKind::Fall
                    },
                    cost: cost::WALK_ONE_BLOCK + cost::fall_ticks((-dy) as f64),
                    breaks,
                    place: None,
                    sprint: false,
                });
            }
            None
        })
        .min_by_key(|m| (m.breaks.len(), from.y - m.to.y))
        .or_else(|| super::super::canopy::spruce_exit(s, w))
        .or_else(|| {
            allow_break
                .then(|| trunk(s, w).or_else(|| approach(s, w)))
                .flatten()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::{
        Goal,
        executor::{NavSettings, NavState, Navigator},
    };
    use crate::sim::{GridWorld, Sim};

    fn rig(y: i32) -> Sim {
        let start = BlockPos::new(0, y, 0);
        let mut sim = Sim::new(GridWorld::flat(), start.bottom_center());
        sim.world.set(start, "air");
        sim.world.set(start.up(), "air");
        sim.give(0, "iron_pickaxe", 1);
        sim.give(1, "cobblestone", 32);
        sim
    }

    fn descent(sim: &Sim) -> Option<Vec<Move>> {
        let s = sim.snapshot();
        down(
            &s,
            &sim.world,
            s.feet().offset(4, -4, 0),
            None,
            &["iron_ore"],
        )
    }

    #[test]
    fn rejects_traps_and_unaffordable_returns() {
        let mut sim = rig(64);
        let p = sim.snapshot().feet();
        assert_eq!(descent(&sim).unwrap().len(), 4);
        for (at, id) in [
            (p.offset(0, -5, 0), "air"),
            (p.offset(0, -3, 0), "gravel"),
            (p.offset(1, -4, 0), "lava"),
            (p.offset(0, -1, -1), "water"),
            (p.offset(4, -4, 1), "iron_ore"),
        ] {
            let mut w = sim.world.clone();
            w.set(at, id);
            assert!(
                down(&sim.snapshot(), &w, p.offset(4, -4, 0), None, &["iron_ore"]).is_none(),
                "{id}"
            );
        }
        sim.world.limit = 0;
        assert!(descent(&sim).is_none());
        sim.world.limit = 12;
        sim.give(1, "dirt", 7);
        assert!(descent(&sim).is_none());
    }

    #[test]
    fn rejects_changed_support_and_knockback() {
        let mut sim = rig(64);
        let p = sim.snapshot().feet().down();
        assert!(can_cut(&sim.snapshot(), &sim.world, p));
        sim.vel.x = 0.42;
        assert!(!can_cut(&sim.snapshot(), &sim.world, p));
        sim.vel.x = 0.;
        sim.world.set(p.down(), "magma_block");
        assert!(!can_cut(&sim.snapshot(), &sim.world, p));
    }

    #[test]
    fn off_center_stair_arrival_recenters_before_digging() {
        let mut sim = rig(64);
        sim.pos.x += 0.38;
        sim.vel.x = 0.12;
        let moves = descent(&sim).unwrap();
        let mut nav = Navigator::default();
        nav.start(
            Goal::Block(moves.last().unwrap().to),
            NavSettings {
                allow_water: false,
                ..Default::default()
            },
        );
        nav.moves = moves;
        nav.segment_complete = true;
        let c = nav.tick(&sim.snapshot(), &sim.world);
        assert!(!c.attack_hold && c.sneak && c.forward > 0.);
        for _ in 0..80 {
            let c = nav.tick(&sim.snapshot(), &sim.world);
            if c.attack_hold {
                assert!(
                    sim.pos
                        .sub(sim.snapshot().feet().bottom_center())
                        .horizontal_length()
                        <= 0.16
                );
                assert!(sim.vel.horizontal_length() < 0.035);
                return;
            }
            sim.apply(&c);
        }
        panic!("never reached a valid centered dig stance");
    }

    #[test]
    fn survey_entire_climb_before_first_cut() {
        let mut sim = rig(57);
        let p = sim.snapshot().feet();
        let moves = up(&sim.snapshot(), &sim.world, None).unwrap();
        assert_eq!(moves.len(), 4);
        assert!(
            moves
                .iter()
                .all(|m| m.breaks == [m.from.up().up()] && m.place == Some(m.from))
        );
        for (at, id) in [
            (p.offset(0, 6, 0), "sand"),
            (p.offset(1, 6, 0), "water"),
            (p.offset(0, 5, 0), "chest"),
        ] {
            let mut w = sim.world.clone();
            w.set(at, id);
            assert!(up(&sim.snapshot(), &w, None).is_none(), "{id}");
        }
        sim.give(1, "dirt", 6);
        assert!(up(&sim.snapshot(), &sim.world, None).is_none());
    }

    #[test]
    fn short_tree_drop_demands_stable_runout_and_permission() {
        for (x, z) in SIDES {
            let mut sim = rig(67);
            let p = sim.snapshot().feet();
            sim.world.set(p.down(), "oak_leaves");
            for (a, b) in SIDES {
                if (x, z) != (a, b) {
                    sim.world.set(p.offset(a, 0, b), "stone")
                }
            }
            let q = p.offset(x, -3, z);
            let m = crown(&sim.snapshot(), &sim.world, false).unwrap();
            assert_eq!(m.to, q);
            assert_eq!(m.kind, MoveKind::Fall);
            sim.world.set(p.offset(x, 0, z), "oak_leaves");
            assert!(crown(&sim.snapshot(), &sim.world, false).is_none());
            assert_eq!(
                crown(&sim.snapshot(), &sim.world, true).unwrap().breaks,
                [p.offset(x, 0, z)]
            );
            sim.world.set(q.offset(x, -1, z), "air");
            assert!(crown(&sim.snapshot(), &sim.world, true).is_none());
        }
    }

    #[test]
    fn walks_on_a_connected_cap_before_cutting_only_the_leaf_on_a_rooted_trunk() {
        for (x, z) in SIDES {
            let mut sim = rig(73);
            let p = sim.snapshot().feet();
            for i in 0..=3 {
                sim.world.set(
                    p.offset(x * i, -1, z * i),
                    "birch_leaves[distance=3,persistent=false,waterlogged=false]",
                );
            }
            let q = p.offset(x * 3, 0, z * 3);
            for i in 2..=9 {
                sim.world.set(q.offset(0, -i, 0), "birch_log[axis=y]");
            }
            sim.world.set(q.offset(0, -10, 0), "grass_block");
            let first = crown(&sim.snapshot(), &sim.world, true).unwrap();
            assert_eq!(first.to, p.offset(x, 0, z));
            assert!(first.breaks.is_empty());
            sim.pos = q.bottom_center();
            let cap = crown(&sim.snapshot(), &sim.world, true).unwrap();
            assert_eq!(cap.kind, MoveKind::Downward);
            assert_eq!(cap.breaks, [q.down()]);
            sim.world.set(
                q.down(),
                "birch_leaves[distance=1,persistent=true,waterlogged=false]",
            );
            assert!(trunk(&sim.snapshot(), &sim.world).is_none());
            sim.pos = p.bottom_center();
            sim.world.set(p.offset(x, -1, z), "air");
            assert!(crown(&sim.snapshot(), &sim.world, true).is_none());
        }
    }

    #[test]
    fn grounded_trunk_switches_to_short_drop_at_first_dry_litter_landing() {
        for (x, z) in SIDES {
            let mut sim = rig(68);
            let p = sim.snapshot().feet();
            for i in 1..=4 {
                sim.world.set(p.offset(0, -i, 0), "dark_oak_log[axis=y]")
            }
            sim.world.set(p.offset(0, -5, 0), "dirt");
            for (a, b) in SIDES {
                if (a, b) != (x, z) {
                    sim.world.set(p.offset(a, -4, b), "dark_oak_log[axis=y]")
                }
            }
            sim.world.set(
                p.offset(x, -4, z),
                "leaf_litter[facing=west,segment_amount=2]",
            );
            assert!(crown(&sim.snapshot(), &sim.world, false).is_none());
            let m = crown(&sim.snapshot(), &sim.world, true).unwrap();
            assert_eq!(m.kind, MoveKind::Downward);
            sim.pos.x += 0.32;
            execute(&mut sim, vec![m]);
            let drop = crown(&sim.snapshot(), &sim.world, true).unwrap();
            assert_eq!(drop.to, p.offset(x, -4, z));
            assert_eq!(drop.kind, MoveKind::Fall);
            assert!(drop.breaks.is_empty());
        }
    }

    #[test]
    fn never_hollow_an_unsupported_or_horizontal_trunk() {
        for (dy, id) in [
            (-2, "oak_log[axis=x]"),
            (-3, "air"),
            (-3, "water"),
            (-3, "gravel"),
            (-3, "chest"),
        ] {
            let mut sim = rig(66);
            let p = sim.snapshot().feet();
            for i in 1..=2 {
                sim.world.set(p.offset(0, -i, 0), "oak_log[axis=y]")
            }
            sim.world.set(p.offset(0, -3, 0), "dirt");
            sim.world.set(p.offset(0, dy, 0), id);
            assert!(trunk(&sim.snapshot(), &sim.world).is_none(), "{id}");
        }
    }

    fn execute(sim: &mut Sim, moves: Vec<Move>) {
        let mut nav = Navigator::default();
        nav.start(
            Goal::Block(moves.last().unwrap().to),
            NavSettings {
                allow_water: false,
                ..Default::default()
            },
        );
        nav.moves = moves;
        nav.segment_complete = true;
        for _ in 0..400 {
            let c = nav.tick(&sim.snapshot(), &sim.world);
            sim.apply(&c);
            if !nav.active() {
                break;
            }
        }
        assert_eq!(nav.replans, 0, "{}", nav.status());
        assert_eq!(nav.state, NavState::Arrived, "{}", nav.status());
    }

    #[test]
    fn low_gravel_gallery_rejoins_the_open_mine_on_all_bearings() {
        for (dx,dz) in SIDES {
            let mut sim=rig(59);
            let mut s=sim.snapshot();
            s.integrated=true;
            let start=s.feet();
            let at=|side,y,along|start.offset(side*dz+along*dx,y,along*dz-side*dx);
            // Captured iron pocket. The first stack is on coal, the
            // second on diorite. The west lane dips onto andesite with
            // two open treads before it rises to the existing shaft.
            let w=&mut sim.world;
            for (side,along,base,rock,gravel,top) in [
                (0,0,-4,"coal_ore",3,1),
                (0,1,-3,"diorite",2,1),
                (1,1,-2,"andesite",0,2),
                (2,1,-2,"andesite",0,3),
                (3,1,-1,"andesite",0,5),
            ] {
                w.set(at(side,base,along),rock);
                for y in base+1..=base+gravel {w.set(at(side,y,along),"gravel");}
                for y in base+gravel+1..=top {w.set(at(side,y,along),"air");}
            }
            w.set(at(1,0,0),"air");
            w.set(at(1,-1,0),"gravel");
            w.set(at(1,-2,0),"gravel");
            w.set(at(2,-1,0),"air");
            w.set(at(2,-2,0),"air");
            assert!(!gravel_base(w,start));
            let path=gravel_gallery(&s,w,false).unwrap();
            assert_eq!(path.iter().map(|m|m.to).collect::<Vec<_>>(),
                [at(0,0,1),at(1,-1,1),at(2,-1,1),at(3,0,1)]);
            for step in &path {
                let mut at_tread=s.clone();
                at_tread.pos=step.to.bottom_center();
                assert!(retain_gallery(&at_tread,w,&path,0));
                assert!(gallery_step(&s,w,step.to,step.from).is_some());
            }
            for (p,id) in [
                (at(0,-4,0),"air"),(at(0,-3,1),"sand"),(at(0,1,1),"stone"),
                (at(1,1,1),"stone"),(at(1,-2,1),"water"),(at(2,0,1),"lava"),
                (at(2,1,1),"stone"),(at(3,-1,1),"gravel"),(at(3,1,1),"stone"),
                (at(2,0,2),"lava"),
            ] {
                let mut changed=w.clone();
                changed.set(p,id);
                assert!(!retain_gallery(&s,&changed,&path,0),"{p:?} {id}");
                assert!(gravel_gallery(&s,&changed,false).is_none(),"{p:?} {id}");
            }
            // On the captured shaft, an extra andesite block seals
            // the last tread. Prove that exact level before authorizing
            // only the final rock cut, never a blind multi-cell tunnel.
            let lip=at(3,0,1);
            w.set(lip,"andesite");
            assert!(gravel_gallery(&s,w,false).is_none());
            let cut=gravel_gallery(&s,w,true).unwrap();
            assert_eq!(cut.len(),4);
            assert_eq!(cut[3].to,lip);
            assert_eq!(cut[3].breaks,[lip]);
            assert!(cut[..3].iter().all(|m|m.breaks.is_empty()));
            for (i,m) in cut.iter().enumerate() {
                let mut here=s.clone();
                here.pos=m.from.bottom_center();
                assert!(retain_gallery(&here,w,&cut,i));
                for (p,id) in [(lip,"chest"),(lip.up(),"gravel"),(lip.down(),"water"),
                    (at(3,0,2),"lava"),(at(0,-4,0),"air")]{
                    let mut changed=w.clone();
                    changed.set(p,id);
                    assert!(!retain_gallery(&here,&changed,&cut,i));
                }
            }
            assert!(!retain_gallery(&s,w,&cut,3));
            w.set(lip,"air");
            assert!(retain_gallery(&s,w,&cut,3));
            let mut danger=s.clone();
            danger.entities.push(crate::snapshot::EntityInfo{
                alive:true,hostile:true,pos:at(3,0,1).center(),..Default::default()
            });
            assert!(!retain_gallery(&danger,w,&path,0));
            assert!(gravel_gallery(&danger,w,true).is_none());
        }
    }

    #[test]
    fn gravel_bank_clears_only_the_level_dirt_head_before_rechecking_the_stair() {
        for (dx,dz) in SIDES {
            let mut sim = rig(63);
            let mut s = sim.snapshot();
            s.integrated = true;
            let from = s.feet();
            let at = |side, y, along| from.offset(side * dz + along * dx, y, along * dz - side * dx);
            let to = at(0,0,1);
            let rise = at(-1,1,1);
            // S32. Gravel at our feet and under the other open cell.
            // The forward stone tread faces a hollow, but the left
            // column has a solid first step underneath its rock face.
            let w = &mut sim.world;
            for side in -2..=2 {
                for along in -1..=2 {
                    for y in 1..=3 { w.set(at(side,y,along),"dirt"); }
                }
            }
            for y in [-1,-2] { w.set(at(0,y,0),"gravel"); }
            w.set(from.up(),"air");
            w.set(at(0,0,-1),"gravel");
            w.set(at(0,1,-1),"gravel");
            w.set(at(-1,0,0),"gravel");
            w.set(at(-1,1,0),"air");
            for along in 0..=1 {
                w.set(at(1,-1,along),"gravel");
                w.set(at(1,0,along),"air");
                w.set(at(1,1,along),"air");
            }
            w.set(to,"air");
            w.set(at(0,0,2),"air");
            w.set(at(0,-1,2),"air");
            w.set(rise,"stone");
            assert!(gravel_walk(&s,w,false).is_none());
            let moves = gravel_walk(&s,w,true).unwrap();
            assert_eq!(moves.len(),1);
            let step = &moves[0];
            assert_eq!(step.kind,MoveKind::Traverse);
            assert_eq!(step.to,to);
            assert_eq!(step.breaks,[to.up()]);
            assert!(step.place.is_none() && !step.sprint);
            assert!(retain_gravel_walk(&s,w,step));
            for (p,id) in [
                (to.up(),"chest"), (to.up(),"furnace"), (to.up(),"stone"),
                (to.up().up(),"gravel"), (to.down(),"gravel"), (to.down(),"air"),
                (at(0,-3,0),"water"), (at(0,-3,0),"air"),
                (at(1,1,1),"water"), (at(1,0,1),"lava"),
                (rise,"chest"), (rise.down(),"air"), (rise.up(),"water")
            ] {
                let mut changed = w.clone();
                changed.set(p,id);
                assert!(!retain_gravel_walk(&s,&changed,step),"{p:?} {id}");
                assert!(gravel_walk(&s,&changed,true).is_none(),"{p:?} {id}");
            }
            w.set(to.up(),"air");
            assert!(retain_gravel_walk(&s,w,step));
            s.pos=to.bottom_center();
            assert!(retain_gravel_walk(&s,w,step));
            assert_eq!(super::super::upwards_step(&s,w,0,None).unwrap().to,rise);
        }
    }

    #[test]
    fn gravel_pocket_pillars_only_to_a_clear_side_shelf_over_a_solid_base() {
        for (dx, dz) in SIDES {
            let mut sim = rig(39);
            let mut s = sim.snapshot();
            s.integrated = true;
            let feet = s.feet();
            let shelf = feet.offset(dx, 2, dz);
            sim.world.set(feet.down(), "gravel");
            for (x, z) in SIDES {
                sim.world.set(feet.offset(x, 0, z), "air");
                sim.world.set(feet.offset(x, -1, z), "air");
            }
            for p in [feet.up().up(), feet.up().up().up(), shelf, shelf.up()] {
                sim.world.set(p, "air");
            }
            let moves = gravel_exit(&s, &sim.world).unwrap();
            assert_eq!(moves.len(), 3);
            assert_eq!(moves.last().unwrap().to, shelf);
            assert!(moves[..2].iter().all(|m| m.kind == MoveKind::Pillar
                && m.place == Some(m.from)
                && m.breaks.is_empty()
                && !m.sprint));
            assert!(retain_gravel_exit(&s, &sim.world, &moves));
            for (p, block) in [
                (feet.down().down(), "air"),
                (feet.down().down(), "lava"),
                (shelf.up(), "water"),
                (shelf.down(), "sand"),
                (shelf, "stone"),
                (feet.offset(-dx, 2, -dz), "water"),
            ] {
                let mut changed = sim.world.clone();
                changed.set(p, block);
                assert!(gravel_exit(&s, &changed).is_none(), "{p:?} {block}");
                assert!(!retain_gravel_exit(&s, &changed, &moves), "{p:?} {block}");
            }
            s.inventory[1] = None;
            assert!(gravel_exit(&s, &sim.world).is_none());
            execute(&mut sim, moves);
            assert_eq!(sim.snapshot().feet(), shelf);
            assert_eq!(sim.broken, 0);
            assert_eq!(sim.placed, 2);
        }
    }

    #[test]
    fn stale_ground_between_shaft_cuts_retains_the_pin_without_attacking() {
        let mut sim = rig(64);
        let moves = descent(&sim).unwrap();
        let mut nav = Navigator::default();
        nav.start(
            Goal::Block(moves.last().unwrap().to),
            NavSettings {
                allow_water: false,
                ..Default::default()
            },
        );
        nav.moves = moves.clone();
        nav.segment_complete = true;
        for (i, m) in moves.iter().enumerate() {
            sim.world.set(m.to, "air");
            for fraction in [0.92, 0.77, 0.23] {
                let mut s = sim.snapshot();
                s.pos.y = m.to.y as f64 + fraction;
                s.vel.y = -0.08;
                s.on_ground = true;
                if let Some(next) = moves.get(i + 1) {
                    assert!(!can_cut(&s, &sim.world, next.to));
                    assert!(retain_descent(&s, &sim.world, next));
                    let mut danger = sim.world.clone();
                    danger.set(next.to.down(), "lava");
                    assert!(!retain_descent(&s, &danger, next));
                    let mut drifting = s.clone();
                    drifting.vel.x = 0.1;
                    assert!(!retain_descent(&drifting, &sim.world, next));
                }
                let c = nav.tick(&s, &sim.world);
                assert!(nav.active() && !c.attack_hold && !c.use_click);
                assert_eq!(nav.index, i);
                sim.tick += 1;
            }
            sim.pos = m.to.bottom_center();
            let mut s = sim.snapshot();
            s.on_ground = true;
            s.crosshair = None;
            let c = nav.tick(&s, &sim.world);
            if let Some(next) = moves.get(i + 1) {
                assert!(can_cut(&s, &sim.world, next.to));
                assert!(c.attack_hold);
                assert_eq!(nav.index, i + 1);
            }
        }
        assert_eq!(nav.replans, 0);
        assert_eq!(nav.state, NavState::Arrived);
    }

    #[test]
    fn pinned_mine_and_climb_round_trip() {
        let mut sim = rig(64);
        let moves = descent(&sim).unwrap();
        execute(&mut sim, moves);
        assert_eq!(sim.broken, 4);
        let moves = up(&sim.snapshot(), &sim.world, Some(BlockPos::new(0, 64, 0))).unwrap();
        execute(&mut sim, moves);
        assert_eq!(sim.placed, 4);
        assert_eq!(sim.snapshot().feet(), BlockPos::new(0, 64, 0));
    }
}
