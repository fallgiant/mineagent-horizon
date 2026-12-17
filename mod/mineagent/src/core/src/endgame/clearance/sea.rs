//! Prove a reversible route from the sheltered foot of a basalt pillar
//! before committing the first scaffold. Every dispatch pins one real step.
use super::*;
use crate::{
    inventory,
    path::{Move, MoveKind, PathContext},
};

#[derive(Default)]
pub(crate) struct Crossing {
    route: Vec<BlockPos>,
    survey: Option<(BlockPos, i32, u64)>,
    shelf_scanned: bool,
    issued: Option<(BlockPos, BlockPos, u8)>,
    blocked: Option<(BlockPos, u64)>,
    retreat: bool,
    reached: bool,
    apron: bool,
    height: i32,
    max_rise: i32,
    rays: u32,
    offset: usize,
    reason: &'static str,
    repeats: u32,
}

fn ready(s: &Snapshot) -> bool {
    s.in_world
        && s.integrated
        && !s.creative
        && !s.dead
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
        && s.health >= 16.
        && s.food >= 12
        && s.hurt_time == 0
        && !s.on_fire
        && !s.in_lava
        && !s.in_water
        && !s.screen_open
        && s.menu.is_none()
        && !s.using_item
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| clearance_threat(s, e))
}

fn apron(w: &dyn BlockView, f: BlockPos) -> Option<BlockPos> {
    if !w.block(f.down()).is_some_and(|b| b.id == "basalt") || !safe(w, f) || !clear(w, f) {
        return None;
    }
    let mut portal = false;
    let mut pillar = None;
    for dx in -1..=1 {
        for dz in -1..=1 {
            let q = f.offset(dx, 0, dz);
            if !stable(w, q) {
                return None;
            }
            portal |= aperture(w, q);
            if dx != 0
                && dz != 0
                && (0..6).all(|h| w.block(q.offset(0, h, 0)).is_some_and(|b| b.id == "basalt"))
            {
                pillar = Some(q);
            }
        }
    }
    if !portal {
        return None;
    }
    pillar
}

fn funded(s: &Snapshot) -> usize {
    (inventory::throwaway_count(s) as usize).saturating_sub(32)
}

fn vacant(s: &Snapshot, to: BlockPos) -> bool {
    !s.entities
        .iter()
        .any(|e| e.alive && e.short_kind() != "item" && e.pos.distance_sqr(to.center()) < 2.25)
}

// Same margin as safe() except for the still-air support being placed.
// Reject fluid flowing in from beside the next tread before clicking.
pub(super) fn margin(w: &dyn BlockView, to: BlockPos) -> bool {
    DIRS.into_iter().chain([(0, 0)]).all(|(x, z)| {
        (-1..=2).all(|y| {
            w.block(to.offset(x, y, z)).is_some_and(|b| {
                b.fluid == Fluid::None
                    && !b.dangerous
                    && !b.unsafe_floor
                    && !b.falls
                    && b.id != "void_air"
            })
        })
    })
}

fn step(w: &dyn BlockView, from: BlockPos, to: BlockPos, outbound: bool) -> Option<Move> {
    if !safe(w, from)
        || !clear(w, from)
        || !clear(w, from.up())
        || !clear(w, to)
        || !clear(w, to.up())
    {
        return None;
    }
    let place = !stable(w, to);
    if place
        && (!outbound
            || !margin(w, to)
            || !clear(w, to.down())
            || !w.block(to.down().down()).is_some_and(|b| {
                !b.dangerous
                    && !b.unsafe_floor
                    && b.fluid == Fluid::None
                    && !b.falls
                    && b.id != "void_air"
            }))
    {
        return None;
    }
    if !place && !safe(w, to) {
        return None;
    }
    let mut ctx = PathContext::new(w, &|_| None);
    ctx.allow_break = false;
    ctx.allow_place = place;
    ctx.throwaway = u32::from(place);
    ctx.allow_parkour = false;
    ctx.allow_water = false;
    ctx.allow_sprint = false;
    ctx.max_fall = 1;
    let mut list = Vec::new();
    ctx.neighbours(from, &mut list);
    list.into_iter().find(|m| {
        m.to == to
            && m.breaks.is_empty()
            && m.place == place.then_some(to.down())
            && matches!(
                m.kind,
                MoveKind::Bridge
                    | MoveKind::Ascend
                    | MoveKind::Descend
                    | MoveKind::Traverse
                    | MoveKind::Fall
            )
    })
}

impl Crossing {
    pub(crate) fn report(&self) -> Json {
        Json::obj()
            .with("apron", self.apron)
            .with("height", self.height)
            .with("maxRise", self.max_rise)
            .with("shoreAttempts", self.rays)
            .with(
                "reason",
                if self.reason.is_empty() {
                    "idle"
                } else {
                    self.reason
                },
            )
            .with("attempts", self.issued.map_or(0, |(_, _, n)| u32::from(n)))
            .with("repeats", self.repeats)
            .with("offset", self.offset as u32)
            .with("pathLength", self.route.len() as u32)
            .with("retreat", self.retreat)
            .with("reached", self.reached)
    }

    fn survey(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<BlockPos>> {
        let f = s.feet();
        let Some(axis) = apron(w, f) else {
            self.apron = false;
            self.reason = "no_apron";
            return None;
        };
        self.apron = true;
        let budget = funded(s);
        let start = match self.survey {
            Some((p, _, t)) if p == f && s.tick < t => return None,
            Some((p, n, _)) if p == f && n <= 48 => n,
            _ => 1,
        };
        self.survey = Some((f, start + 2, s.tick + if start >= 47 { 200 } else { 1 }));
        let mut climbs = Vec::with_capacity(4);
        // Reuse each verified stair across all rays. A missing pillar
        // anchor rules out every higher turn until the terrain refreshes.
        self.reason = "no_spiral";
        for rise in start..start + 2 {
            self.height = rise;
            if !w
                .block(axis.offset(0, rise - 1, 0))
                .is_some_and(|b| b.id == "basalt")
            {
                self.survey = Some((f, 1, s.tick + 200));
                self.reason = "pillar_end";
                break;
            }
            for cw in [true, false] {
                let Some(path) = spiral::route(w, f, axis, cw, rise) else {
                    continue;
                };
                self.max_rise = self.max_rise.max(rise);
                let used = path.iter().filter(|&&q| !stable(w, q)).count();
                let Some(left) = budget.checked_sub(used) else {
                    self.reason = "stair_stock";
                    continue;
                };
                climbs.push((path, cw, left));
            }
        }
        // Both straight rays at both heights precede any corner launch.
        // The extra lanes do not expand the 64-block support budget.
        for offset in [0, 1, 4, 9] {
            for (path, cw, left) in &climbs {
                let summit = *path.last()?;
                for sideways in [false, true] {
                    if offset == 0 && sideways {
                        continue;
                    }
                    let (spur, dir) = if offset == 0 {
                        (Vec::new(), (summit.x - axis.x, summit.z - axis.z))
                    } else {
                        let Some(candidate) = spiral::spur(summit, axis, *cw, sideways, offset)
                        else {
                            continue;
                        };
                        candidate
                    };
                    let remaining = (*left).min(64);
                    let launch = spur.last().copied().unwrap_or(summit);
                    self.rays = self.rays.saturating_add(1);
                    let Some(span) = shore::span(w, launch, dir, remaining) else {
                        self.reason = "no_landing";
                        continue;
                    };
                    let Some(cost) = spiral::spur_cost(w, &spur) else {
                        self.reason = "corner_obstructed";
                        continue;
                    };
                    if cost + span.iter().filter(|&&q| !stable(w, q)).count() > remaining {
                        self.reason = "corner_stock";
                        continue;
                    }
                    if path.iter().chain(&spur).chain(&span).any(|p| {
                        s.entities
                            .iter()
                            .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 144.)
                    }) {
                        self.reason = "threat";
                        continue;
                    }
                    self.offset = offset;
                    self.height = summit.y - f.y;
                    self.reason = "verified";
                    let mut route = Vec::with_capacity(1 + path.len() + spur.len() + span.len());
                    route.push(f);
                    route.extend_from_slice(path);
                    route.extend(spur);
                    route.extend(span);
                    return Some(route);
                }
            }
        }
        None
    }

    // A save reloaded at the last corner has no campaign memory. Recover
    // only an existing stair leading to a live apron and a dry, fully built
    // bridge. Never infer a click, a support or a portal from cobble alone.
    fn recover(&mut self, s: &Snapshot, w: &dyn BlockView, at: BlockPos) {
        if !s.on_ground || !w.block(at.down()).is_some_and(|b| {
            matches!(b.id.as_str(), "cobblestone" | "cobbled_deepslate")
        }) || !ready(s) || !safe(w, at) {
            return;
        }
        for (x, z) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let top = at.offset(x, 0, z);
            for rise in 1..=48 {
                let axis = top.offset(0, -rise, 0);
                if !w.block(axis).is_some_and(|b| b.id == "basalt") {
                    break;
                }
                if rise < 3 { continue; }
                for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                    let base = axis.offset(dx, 0, dz);
                    if apron(w, base) != Some(axis) { continue; }
                    for cw in [true, false] {
                        let Some(climb) = spiral::route(w, base, axis, cw, rise) else {
                            continue;
                        };
                        if !climb.iter().all(|&q| stable(w, q)) { continue; }
                        let summit = *climb.last().unwrap();
                        for offset in [1, 4, 9] {
                            for sideways in [false, true] {
                                let Some((spur, dir)) = spiral::spur(summit, axis, cw, sideways, offset)
                                else { continue; };
                                if spur.first() != Some(&at) || spiral::spur_cost(w, &spur) != Some(0) {
                                    continue;
                                }
                                let Some(span) = shore::span(w, *spur.last().unwrap(), dir, 0)
                                else { continue; };
                                if span.iter().chain(&spur).any(|p| s.entities.iter()
                                    .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 144.))
                                {
                                    continue;
                                }
                                self.route.push(base);
                                self.route.extend(climb);
                                self.route.extend(spur);
                                self.route.extend(span);
                                self.apron = true;
                                self.height = rise;
                                self.offset = offset;
                                self.reason = "recovered";
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    // On a mainland reload, look for a suspended lane once, not on every
    // fortress poll. Two short cross-sections per direction (392 floor
    // reads at most) cover a landing and the first ledge beyond it.
    fn recover_shelf(&mut self, s:&Snapshot, w:&dyn BlockView) {
        let f=s.feet();
        if self.shelf_scanned || !s.on_ground || !ready(s) ||
            !w.block(f.down()).is_some_and(|b|matches!(b.id.as_str(),
                "netherrack"|"soul_soil"|"basalt"|"blackstone"|"crimson_nylium"|"warped_nylium"))
        {return;}
        self.shelf_scanned=true;
        let cobble=|p:BlockPos|w.block(p.down()).is_some_and(|b|matches!(b.id.as_str(),
            "cobblestone"|"cobbled_deepslate"));
        let mut lanes=0;
        for (x,z) in DIRS {
            for reach in [6,12] {
                for side in -3..=3 {
                    for dy in [0,-1,1,-2,2,-3,3] {
                        let q=f.offset(x*reach-z*side,dy,z*reach+x*side);
                        if !cobble(q) || !(1..=2).all(|i| cobble(q.offset(x*i,0,z*i)))
                            || ![-1,1].into_iter().all(|i| clear(w,q.offset(-z*i,-1,x*i)))
                        {continue;}
                        lanes+=1;
                        if lanes>2 {return;}
                        let mut corner=q;
                        for _ in 0..64 {
                            let next=corner.offset(x,0,z);
                            if !cobble(next){break;}
                            corner=next;
                        }
                        for turn in [-1,1] {
                            for i in 0..=8 {
                                let apex=corner.offset(-z*turn*i,0,x*turn*i);
                                if !cobble(apex){break;}
                                // The bend is only a lead. Rebuild and verify
                                // the complete original stair, gate and shore.
                                if ![(1,1),(-1,1),(1,-1),(-1,-1)].into_iter()
                                    .any(|(a,b)|w.block(apex.offset(a,-1,b)).is_some_and(|v|v.id=="basalt"))
                                {continue;}
                                let mut candidate=Self::default();
                                candidate.recover(s,w,apex);
                                if candidate.route.contains(&q)
                                    && candidate.route.last().is_some_and(|p|p.dist_sqr(f)<=16*16) {
                                    candidate.reached=true;
                                    candidate.shelf_scanned=true;
                                    candidate.reason="shore_recovered";
                                    *self=candidate;
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn landed_route(&self) -> Option<&[BlockPos]> {
        self.reached.then_some(&self.route)
    }

    // As soon as the first supports appear the generic fortress survey can
    // see a route back to the gate. Keep ownership until the verified shelf.
    pub(crate) fn underway(&mut self, s: &Snapshot, w: &dyn BlockView, back: bool) -> bool {
        let f = s.feet();
        if self.route.is_empty() {
            if !back { self.recover(s, w, f); }
            if self.route.is_empty() { self.recover_shelf(s, w); }
        }
        if !self.route.contains(&f) {
            return false;
        }
        // The final walking tick can hand off straight to a fortress action
        // without another next(). Remember arrival even on that handoff.
        if !self.reached
            && self.route.last() == Some(&f)
            && s.on_ground
            && safe(w, f)
            && clear(w, f)
            && clear(w, f.up())
            && (s.pos.y - f.y as f64).abs() < 0.02
        {
            self.reached = true;
            self.reason = "landed";
            self.blocked = None;
        }
        if back && self.route.first() == Some(&f) && s.on_ground && stable(w, f) {
            self.blocked = None;
            return false;
        }
        ready(s) && (back || !self.reached)
    }

    // With sneak held the player may still stand on the previous lip even
    // though the centre has crossed into the empty target cell. Recenter
    // only on the immediately issued horizontal step, never a guessed tile.
    pub(crate) fn edge(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let (from, to, _) = self.issued?;
        if !ready(s)
            || !s.on_ground
            || from.y != to.y
            || from.dist_sqr(to) != 1
            || s.feet() != to
            || stable(w, to)
            || !safe(w, from)
            || !clear(w, from)
            || !clear(w, from.up())
            || !clear(w, to)
            || !clear(w, to.up())
            || !vacant(s, from)
            || (s.pos.y - from.y as f64).abs() > 0.02
        {
            return None;
        }
        let target = from.bottom_center();
        let d = target.sub(s.pos);
        if d.x.abs() >= 0.80 || d.z.abs() >= 0.80 || self.blocked_ticks(s) >= 20 {
            return None;
        }
        Some(Controls {
            active: true,
            sneak: true,
            forward: 1.,
            yaw: Some(crate::geom::look_angles(s.pos, target).0),
            pitch: Some(0.),
            ..Controls::idle()
        })
    }

    fn blocked_ticks(&mut self, s: &Snapshot) -> u64 {
        let at = s.feet();
        self.reason = "blocked";
        if self.blocked.is_none_or(|(p, _)| p != at) {
            self.blocked = Some((at, s.tick));
        }
        s.tick.saturating_sub(self.blocked.unwrap().1)
    }

    pub(crate) fn stranded(&self, s: &Snapshot) -> bool {
        self.blocked
            .is_some_and(|(p, t)| p == s.feet() && s.tick.saturating_sub(t) >= 180)
    }

    pub(crate) fn next(&mut self, s: &Snapshot, w: &dyn BlockView, back: bool) -> Option<Move> {
        if !ready(s) || !s.on_ground {
            self.reason = "not_ready";
            return None;
        }
        let from = s.feet();
        if self.route.is_empty() {
            if back {
                return None;
            }
            let prior = self.reason;
            let route = self.survey(s, w);
            self.repeats = if prior == self.reason {
                self.repeats.saturating_add(1)
            } else {
                0
            };
            self.route = route?;
        }
        if !self.underway(s, w, back) {
            return None;
        }
        let i = self.route.iter().position(|&q| q == from)?;
        if !back && !self.retreat {
            if let Some(m) = self.dispatch(s, w, i, false) {
                return Some(m);
            }
            // Allow a moving entity or delayed terrain receipt to clear.
            // Repeated rejection never authorizes another support.
            if self.blocked_ticks(s) < 20 {
                return None;
            }
            self.retreat = true;
            self.issued = None;
            self.blocked = None;
        }
        if i == 0 && stable(w, from) {
            // Only resume surveying from the original apron. Keep the
            // survey cursor so the same blocked height isn't retried first.
            self.route.clear();
            self.retreat = false;
            self.issued = None;
            self.blocked = None;
            return None;
        }
        let m = self.dispatch(s, w, i, true);
        if m.is_none() {
            self.blocked_ticks(s);
        }
        m
    }

    fn dispatch(&mut self, s: &Snapshot, w: &dyn BlockView, i: usize, back: bool) -> Option<Move> {
        let from = s.feet();
        let j = if back { i.checked_sub(1)? } else { i + 1 };
        let to = *self.route.get(j)?;
        if !back && self.route[j..].iter().filter(|&&q| !stable(w, q)).count() > funded(s) {
            return None;
        }
        if !vacant(s, to) {
            return None;
        }
        let m = step(w, from, to, !back)?;
        let n = match self.issued {
            Some((p, q, n)) if p == from && q == to => {
                if n >= 3 {
                    return None;
                }
                n + 1
            }
            _ => 1,
        };
        self.reason = if back { "return" } else { "crossing" };
        self.repeats = 0;
        self.issued = Some((from, to, n));
        self.blocked = None;
        Some(m)
    }

    pub(crate) fn valid(&self, s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
        if !ready(s)
            || !vacant(s, m.to)
            || !safe(w, m.from)
            || !clear(w, m.from)
            || !clear(w, m.from.up())
            || !clear(w, m.to)
            || !clear(w, m.to.up())
            || m.from.y < m.to.y && !clear(w, m.from.up().up())
            || m.from.y > m.to.y && !clear(w, m.to.up().up())
        {
            return false;
        }
        if stable(w, m.to) {
            return safe(w, m.to);
        }
        m.place == Some(m.to.down())
            && funded(s) > 0
            && clear(w, m.to.down())
            && step(w, m.from, m.to, true).is_some_and(|v| v.kind == m.kind && v.place == m.place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim::GridWorld, snapshot::Item};
    fn setup() -> (Snapshot, GridWorld) {
        let mut w = GridWorld::flat();
        w.ground = 32;
        for x in -5..=5 {
            for z in -5..=5 {
                w.set(BlockPos::new(x, 31, z), "basalt");
            }
        }
        for x in -2..=1 {
            w.set(BlockPos::new(x, 31, 0), "obsidian");
            for y in 32..=35 {
                w.set(
                    BlockPos::new(x, y, 0),
                    if y == 35 || x == 1 || x == -2 {
                        "obsidian"
                    } else {
                        "nether_portal"
                    },
                );
            }
        }
        for y in 32..=45 {
            w.set(BlockPos::new(-2, y, -2), "basalt");
        }
        for z in [-3, -1] {
            w.set(BlockPos::new(-2, 32, z), "basalt");
        }
        w.set(BlockPos::new(-1, 31, -3), "lava");
        let s = Snapshot {
            pos: BlockPos::new(-1, 32, -1).bottom_center(),
            dimension: "minecraft:the_nether".into(),
            on_ground: true,
            in_world: true,
            integrated: true,
            health: 20.,
            food: 20,
            inventory: vec![Some(Item::new("cobblestone", 64)); 2],
            ..Default::default()
        };
        (s, w)
    }
    fn straight() -> (Snapshot, GridWorld, Crossing) {
        let (mut s, w) = setup();
        let start = BlockPos::new(1, 32, 3);
        s.pos = start.bottom_center();
        let c = Crossing {
            route: (0..4).map(|i| start.offset(i, 0, 0)).collect(),
            ..Default::default()
        };
        (s, w, c)
    }

    #[test]
    fn only_a_distant_neutral_strider_pair_relaxes_the_outer_guard() {
        let (mut s, w, mut c) = straight();
        let pos = s.pos.add(crate::geom::Vec3::new(0., 0., 19.67));
        s.entities = vec![
            EntityInfo {
                id: 41,
                kind: "strider".into(),
                pos,
                alive: true,
                ..Default::default()
            },
            EntityInfo {
                id: 42,
                kind: "zombified_piglin".into(),
                pos,
                alive: true,
                hostile: true,
                ..Default::default()
            },
        ];
        let m = c.next(&s, &w, false).unwrap();
        assert!(c.valid(&s, &w, &m));
        s.entities[1].pos.y += 1.6;
        assert!(c.valid(&s, &w, &m));
        for fault in 0..11 {
            let mut risk = s.clone();
            match fault {
                0 => risk.entities[1].targeting_me = true,
                1 => risk.attacker = Some(42),
                2 => risk.entities[1].kind = "piglin_brute".into(),
                3 => risk.entities[0].alive = false,
                4 => risk.entities[0].pos.x += 1.,
                5 => risk.entities[1].hurt_time = 1,
                6 => risk.damage_taken = 1.,
                7 => risk.entities[0].targeting_me = true,
                8 => risk.entities[1].fuse_lit = true,
                9 => risk.entities.iter_mut().for_each(|e| e.pos.z -= 5.),
                _ => risk.entities.push(EntityInfo {
                    id: 43,
                    pos,
                    kind: "blaze".into(),
                    alive: true,
                    hostile: true,
                    ..Default::default()
                }),
            }
            assert!(!c.valid(&risk, &w, &m), "fault {fault}");
        }
    }

    #[test]
    fn landing_releases_outbound_before_another_dispatch_but_preserves_return() {
        let (mut s, mut w, mut c) = straight();
        let end = c.route[3];
        s.pos = end.bottom_center();
        s.on_ground = false;
        assert!(c.underway(&s, &w, false));
        s.on_ground = true;
        w.set(end.down(), "air");
        assert!(c.underway(&s, &w, false));
        w.set(end.down(), "netherrack");
        assert!(!c.underway(&s, &w, false));
        s.pos = c.route[2].bottom_center();
        assert!(!c.underway(&s, &w, false));
        assert!(c.underway(&s, &w, true));
        assert_eq!(c.next(&s, &w, true).unwrap().to, c.route[1]);
    }

    #[test]
    fn incomplete_support_rechecks_sides_and_recovers_from_sneaking_edge() {
        let (mut s, mut w, mut c) = straight();
        let to = c.route[1];
        w.set(to.down(), "air");
        let m = c.next(&s, &w, false).unwrap();
        assert_eq!(m.place, Some(to.down()));
        assert!(c.valid(&s, &w, &m));
        let side = to.offset(0, 0, 1);
        w.set(side, "lava");
        assert!(!c.valid(&s, &w, &m));
        w.set(side, "air");
        s.pos.x = to.x as f64 + 0.16;
        let input = c.edge(&s, &w).unwrap();
        assert!(input.sneak && input.forward > 0. && !input.use_click);
        w.set(to.down(), "cobblestone");
        assert!(c.edge(&s, &w).is_none());
        assert!(c.valid(&s, &w, &m));
        s.entities.push(crate::snapshot::EntityInfo {
            alive: true,
            kind: "minecraft:pig".into(),
            pos: to.bottom_center(),
            ..Default::default()
        });
        assert!(!c.valid(&s, &w, &m));
        s.entities.clear();
        w.set(m.from.up(), "basalt");
        assert!(!c.valid(&s, &w, &m));
    }

    #[test]
    fn depleted_stock_unwinds_only_confirmed_prefix_and_releases_at_apron() {
        let (mut s, mut w, mut c) = straight();
        s.pos = c.route[2].bottom_center();
        w.set(c.route[3].down(), "air");
        s.inventory.clear();
        assert!(c.next(&s, &w, false).is_none());
        s.tick += 21;
        for j in [1, 0] {
            let m = c.next(&s, &w, false).unwrap();
            assert_eq!(m.to, c.route[j]);
            assert!(m.place.is_none() && m.breaks.is_empty());
            s.pos = m.to.bottom_center();
        }
        assert!(c.next(&s, &w, false).is_none());
        assert!(c.route.is_empty());
    }

    #[test]
    fn retry_cap_unwinds_from_last_tread_instead_of_reissuing_forever() {
        let (mut s, w, mut c) = straight();
        s.pos = c.route[1].bottom_center();
        for _ in 0..3 {
            assert_eq!(c.next(&s, &w, false).unwrap().to, c.route[2]);
            s.tick += 10;
        }
        assert!(c.next(&s, &w, false).is_none());
        s.tick += 20;
        let reverse = c.next(&s, &w, false).unwrap();
        assert_eq!(reverse.to, c.route[0]);
        assert!(reverse.place.is_none());
    }

    #[test]
    fn missing_return_tread_never_authorizes_edits_or_generic_walk() {
        let (mut s, mut w, mut c) = straight();
        s.pos = c.route[3].bottom_center();
        w.set(c.route[2].down(), "air");
        assert!(c.underway(&s, &w, true));
        assert!(c.next(&s, &w, true).is_none());
        s.tick += 181;
        assert!(c.underway(&s, &w, true));
        assert!(c.next(&s, &w, true).is_none());
        assert!(c.stranded(&s));
        w.set(c.route[2].down(), "basalt");
        assert!(c.next(&s, &w, true).unwrap().place.is_none());
        assert!(!c.stranded(&s));
    }

    #[test]
    fn no_island_of_blind_scaffolding() {
        let (mut s, w) = setup();
        let mut a = Crossing::default();
        for i in 0..30 {
            s.tick = i;
            assert!(a.next(&s, &w, false).is_none());
        }
        assert!(a.route.is_empty());
    }
    #[test]
    fn shifted_landing_requires_a_verified_spur_in_both_directions() {
        let (mut s, mut w) = setup();
        let start = s.feet();
        // Direct eastern line at z=-2 passes by the entire shore.
        for x in 9..=15 {
            for z in 1..=3 {
                for y in 32..=39 {
                    w.set(BlockPos::new(x, y, z), "netherrack");
                }
            }
        }
        let mut c = Crossing::default();
        for tick in 0..3 {
            s.tick = tick;
            assert!(c.next(&s, &w, false).is_none());
        }
        s.tick = 3;
        let path = c.survey(&s, &w).unwrap();
        assert_eq!(c.offset, 4);
        assert_eq!(path.last(), Some(&BlockPos::new(10, 40, 2)));
        assert!(path.contains(&BlockPos::new(-1, 40, 2)));
        let count = path.iter().skip(1).filter(|&&p| !stable(&w, p)).count();
        for fault in ["lava", "short", "obstructed"] {
            let (mut low, mut blocked) = (s.clone(), w.clone());
            match fault {
                "lava" => blocked.set(BlockPos::new(-1, 38, 1), "lava"),
                "short" => {
                    low.inventory = vec![Some(Item::new("cobblestone", (count + 31) as u32))]
                }
                _ => blocked.set(BlockPos::new(-1, 41, 1), "basalt"),
            }
            let mut other = Crossing {
                survey: Some((start, 7, 3)),
                ..Default::default()
            };
            assert!(other.survey(&low, &blocked).is_none(), "{fault}");
        }
        c.route = path.clone();
        for &q in path.iter().skip(1) {
            let m = c.next(&s, &w, false).unwrap();
            assert_eq!(m.to, q);
            assert!(c.valid(&s, &w, &m));
            if let Some(at) = m.place {
                w.set(at, "cobblestone");
            }
            s.pos = q.bottom_center();
            s.tick += 20;
        }
        assert!(!c.underway(&s, &w, false));
        // Resume at the diagonal apex without inventory or route history.
        let apex = path.iter().position(|&p| p == BlockPos::new(-1, 40, -1)).unwrap();
        s.pos = path[apex].bottom_center();
        s.inventory.clear();
        for obstruction in ["missing", "portal", "hot", "stair"] {
            let mut damaged = w.clone();
            match obstruction {
                "missing" => damaged.set(path[apex + 2].down(), "air"),
                "portal" => {
                    for x in [-1, 0] { damaged.set(BlockPos::new(x, 32, 0), "air"); }
                }
                "hot" => damaged.set(path[apex + 5].up(), "lava"),
                _ => damaged.set(path[apex - 2].down(), "air"),
            }
            assert!(!Crossing::default().underway(&s, &damaged, false), "{obstruction}");
        }
        let mut c = Crossing::default();
        assert!(c.underway(&s, &w, false));
        assert_eq!(c.route, path);
        for &q in &path[apex + 1..] {
            let m = c.next(&s, &w, false).unwrap();
            assert_eq!(m.to, q);
            assert!(m.place.is_none() && m.breaks.is_empty());
            s.pos = q.bottom_center();
            s.tick += 20;
        }
        assert!(!c.underway(&s, &w, false));
        // Starting the campaign several blocks inland has no recorded
        // portal position or route. It must rediscover the same deck,
        // protect it from outbound exploration and keep a working return.
        let landing = s.pos;
        s.pos = BlockPos::new(12,40,2).bottom_center();
        let mut invalid = w.clone();
        invalid.set(path[apex+2].down(),"air");
        let mut lost = Crossing::default();
        assert!(!lost.underway(&s,&invalid,false));
        assert!(lost.landed_route().is_none());
        assert!(lost.shelf_scanned);
        let mut c=Crossing::default();
        assert!(!c.underway(&s,&w,false));
        assert_eq!(c.landed_route(), Some(path.as_slice()));
        s.pos=landing;
        for &q in path.iter().rev().skip(1) {
            let m = c.next(&s, &w, true).unwrap();
            assert_eq!(m.to, q);
            assert!(m.place.is_none() && m.breaks.is_empty());
            s.pos = q.bottom_center();
            s.tick += 20;
        }
        assert_eq!(s.feet(), start);
    }

    #[test]
    fn empty_sea_checks_at_most_seven_headings_per_climb_and_report_is_passive() {
        use std::cell::Cell;
        struct Count(GridWorld, Cell<usize>);
        impl BlockView for Count {
            fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.1.set(self.1.get() + 1);
                self.0.block(p)
            }
        }
        let (s, w) = setup();
        let w = Count(w, Cell::new(0));
        let mut c = Crossing {
            survey: Some((s.feet(), 7, 0)),
            ..Default::default()
        };
        assert!(c.next(&s, &w, false).is_none());
        let reads = w.1.get();
        assert!(reads < 5000, "{reads} reads");
        let report = c.report();
        assert_eq!(report.b("apron"), Some(true));
        assert_eq!(report.i("maxRise"), Some(8));
        assert!((7..=28).contains(&report.i("shoreAttempts").unwrap()));
        assert_eq!(reads, w.1.get());
    }

    #[test]
    fn round_trip_uses_confirmed_risers_and_spans() {
        let (mut s, mut w) = setup();
        let start = s.feet();
        for x in 9..=15 {
            for z in -9..=5 {
                for y in 32..=39 {
                    w.set(BlockPos::new(x, y, z), "netherrack");
                }
            }
        }
        let mut a = Crossing::default();
        for n in 0..3 {
            s.tick = n;
            assert!(a.next(&s, &w, false).is_none());
        }
        for tick in 3..80 {
            s.tick = tick;
            let m = a
                .next(&s, &w, false)
                .unwrap_or_else(|| panic!("stopped at {:?}, route {:?}", s.feet(), a.route));
            assert!(a.valid(&s, &w, &m));
            assert!(a.underway(&s, &w, false));
            assert!(m.breaks.is_empty());
            s.on_fire = true;
            assert!(!a.valid(&s, &w, &m));
            s.on_fire = false;
            if let Some(p) = m.place {
                assert_eq!(p, m.to.down());
                assert!(!a.next(&s, &w, true).is_some_and(|r| r.place.is_some()));
                w.set(p, "cobblestone");
                s.inventory[0].as_mut().unwrap().count -= 1;
            }
            s.pos = m.to.bottom_center();
            if s.feet().x >= 10 {
                break;
            }
        }
        assert_eq!(s.feet(), BlockPos::new(10, 40, -2));
        assert!(!a.underway(&s, &w, false));
        assert!(a.next(&s, &w, false).is_none());
        for tick in 80..160 {
            s.tick = tick;
            let m = a
                .next(&s, &w, true)
                .unwrap_or_else(|| panic!("return at {:?}", s.feet()));
            assert!(m.breaks.is_empty() && m.place.is_none());
            s.pos = m.to.bottom_center();
            if s.feet() == start {
                break;
            }
        }
        assert_eq!(s.feet(), start);
    }
}
