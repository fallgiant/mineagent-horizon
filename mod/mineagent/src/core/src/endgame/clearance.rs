//! A single reversible doorway through the wall of a sealed arrival pocket.
//! Never delegate an edit to a pathfinder that could change the target.
use super::{BlockPos, BlockView, Endgame, Fluid, Json, Snapshot, Step, dry, nether_leg};
use crate::snapshot::{Controls, Crosshair, EntityInfo};

mod basalt;
mod spiral;
mod shore;
pub(crate) mod sea;

const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

// On a portal rebound the player's 10-tick delay is refreshed by every
// contact. Normal Overworld entry still needs an uninterrupted charging
// interval. Only re-arm on a confirmed return or overdue contact.
#[derive(Default)]
pub(super) struct Rearm {
    nether: bool,
    contact: Option<u64>,
    ready_after: Option<u64>,
    attempts: u8,
    retry: u64,
}

impl Rearm {
    pub(super) fn observe(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if !s.in_world || !s.pos.is_finite() || s.dimension.is_empty() {
            return false;
        }
        let nether = matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether");
        let changed = self.nether != nether;
        if changed || s.dead {
            *self = Self {
                nether,
                ready_after: (!nether && !s.dead).then_some(s.tick + 12),
                ..Default::default()
            };
        }
        if nether
            || s.dead
            || !s.integrated
            || s.creative
            || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        {
            return changed;
        }
        if self.ready_after.is_none()
            && self.contact.is_none()
            && !w.block(s.feet()).is_some_and(|b| b.id == "nether_portal")
        {
            return changed;
        }
        if super::food_return::touching_gate(s, w) {
            let first = *self.contact.get_or_insert(s.tick);
            if self.ready_after.is_some()
                || s.tick.saturating_sub(first) >= 130 && self.attempts < 2
            {
                self.ready_after = Some(s.tick + 12);
            }
        } else {
            self.contact = None;
            if self.ready_after.is_some_and(|until| s.tick >= until) {
                self.ready_after = None;
            }
        }
        changed
    }

    pub(super) fn exit(&mut self, s: &Snapshot, w: &dyn BlockView, gate: BlockPos) -> Option<Step> {
        self.ready_after?;
        if self.nether
            || !s.integrated
            || s.creative
            || !s.in_world
            || s.dead
            || gate.dist_sqr(s.feet()) > 25
            || !w.block(gate).is_some_and(|b| b.id == "nether_portal")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            return None;
        }
        let tag = |(tool, args): Step| (tool, args.with("gateExit", true).with("gateReuse", true));
        if self.attempts < 2
            && s.tick >= self.retry
            && s.on_ground
            && !s.in_water
            && !s.in_lava
            && !s.on_fire
            && s.hurt_time == 0
            && !s.using_item
            && s.vehicle.is_none()
            && super::food_return::touching_gate(s, w)
        {
            self.retry = s.tick + 25;
            // The Overworld builder leaves its sill one block above the
            // surrounding ground. Prefer level exits, then allow the first
            // step to descend onto a dry apron. The lower tread needs three
            // clear cells so we can jump back onto the same obsidian sill.
            for dy in [0, -1] {
                if dy == -1 && !aperture(w, s.feet()) {
                    continue;
                }
                for n in [2, 1] {
                    for (dx, dz) in DIRS {
                        let p = s.feet().offset(dx * n, dy, dz * n);
                        if (1..=n).all(|i| {
                            let q = s.feet().offset(dx * i, dy, dz * i);
                            safe(w, q)
                                && dry(w, q)
                                && (dy == 0 || i > 1 || clear(w, q.up().up()))
                                && s.entities.iter().all(|e| {
                                    !e.alive
                                        || !(e.targeting_me || e.hostile || e.fuse_lit)
                                        || e.pos.distance_sqr(q.center()) > 64.
                                })
                        }) && let Some(step) = nether_leg(s, w, p, false)
                        {
                            self.attempts += 1;
                            return Some(tag(step));
                        }
                    }
                }
            }
        }
        Some(tag(super::observe()))
    }
}

#[derive(Default)]
pub(super) struct Clearance {
    probe: Option<(u64, BlockPos)>,
    basalt: Option<basalt::Walk>,
    staged: bool,
    active: Option<Cut>,
    spent: bool,
    opened: Option<Cut>,
    shift: Option<BlockPos>,
    shifted: bool,
    landing: Option<(BlockPos, u64)>,
}

#[derive(Clone, Copy)]
struct Cut {
    from: BlockPos,
    gate: BlockPos,
    wall: BlockPos,
    exit: BlockPos,
    health: f32,
    until: u64,
    // Never recut replacements or a cell originally observed as air.
    remaining: [bool; 2],
    canopy: Option<BlockPos>,
    approach: Option<BlockPos>,
}

// The feed classifies zombified piglins by species and exposes no mount
// ID. A strider passenger can appear at its mount's exact packet position
// or at seat height. Only narrow the outer precaution ring for this pair.
// Targeting, contact, recent injuries and the 12-block route guard remain.
fn clearance_threat(s: &Snapshot, e: &EntityInfo) -> bool {
    if e.is_player {
        return true;
    }
    if !e.alive {
        return false;
    }
    if e.targeting_me || e.fuse_lit || s.attacker == Some(e.id) {
        return true;
    }
    let distance = e.pos.distance_sqr(s.pos);
    if !e.hostile || distance >= 24. * 24. {
        return false;
    }
    if e.short_kind() != "zombified_piglin"
        || !distance.is_finite()
        || distance < 16. * 16.
        || e.hurt_time > 0
        || s.damage_taken > 0.
        || s.automatic_threat(e)
    {
        return true;
    }
    !s.entities.iter().any(|mount| {
        let delta = e.pos.sub(mount.pos);
        mount.id != e.id
            && mount.short_kind() == "strider"
            && mount.alive
            && !mount.hostile
            && !mount.is_player
            && !mount.targeting_me
            && !mount.fuse_lit
            && mount.hurt_time == 0
            && mount.pos.distance_sqr(s.pos) >= 16. * 16.
            && (0.0..=2.0).contains(&delta.y)
            && delta.x * delta.x + delta.z * delta.z <= 0.25 * 0.25
    })
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| matches!(b.id.as_str(), "air" | "cave_air") && b.fluid == Fluid::None)
}

fn stable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.standable() && b.full() && !b.falls && b.fluid == Fluid::None)
}

fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    stable(w, p)
        && DIRS.into_iter().chain([(0, 0)]).all(|(dx, dz)| {
            (-1..=2).all(|dy| {
                w.block(p.offset(dx, dy, dz)).is_some_and(|b| {
                    !b.dangerous
                        && !b.unsafe_floor
                        && !b.falls
                        && b.fluid == Fluid::None
                        && b.id != "void_air"
                })
            })
        })
}

// A small dry chamber can include both portal cells. If an existing path
// leads out of this pocket, leave it to ordinary navigation, even if that
// path was skipped by the radial exploration samples.
fn sealed(w: &dyn BlockView, from: BlockPos) -> bool {
    let mut seen = vec![from];
    let mut i = 0;
    while i < seen.len() {
        let p = seen[i];
        i += 1;
        for (x, z) in DIRS {
            for dy in [0, 1, -1] {
                let q = p.offset(x, dy, z);
                if seen.contains(&q)
                    || !(dry(w, q)
                        || (stable(w, q) && w.block(q).is_some_and(|b| b.id == "nether_portal")))
                {
                    continue;
                }
                if dy != 0 || q.dist_sqr(from) > 4 {
                    return false;
                }
                seen.push(q);
            }
        }
    }
    true
}

// A floating frame can be flush against a crimson canopy above a lava
// ocean. Keep the bottom wart block as a stair. Only trim the two cells
// over it if a same-level ledge and onward footing are both reachable.
// The return jump needs three cells of clearance over the lower footing.
fn aperture(w: &dyn BlockView, p: BlockPos) -> bool {
    (0..3).all(|y| {
        w.block(p.offset(0, y, 0))
            .is_some_and(|b| b.id == "nether_portal")
    }) && w.block(p.down()).is_some_and(|b| b.id == "obsidian")
        && safe(w, p)
}

fn canopy(w: &dyn BlockView, gate: BlockPos, from: BlockPos, s: &Snapshot) -> Option<Cut> {
    if gate.dist_sqr(from) > 1 || gate.y != from.y || !aperture(w, gate) || !aperture(w, from) {
        return None;
    }
    for (dx, dz) in DIRS {
        let wall = from.offset(dx, 1, dz);
        let remaining = [wall.up(), wall].map(|p| !clear(w, p));
        if !remaining.contains(&true) {
            continue;
        }
        for sign in [1, -1] {
            let ledge = wall.offset(dz * sign, -1, dx * sign);
            let exit = ledge.offset(dx, 0, dz);
            let cut = Cut {
                from,
                gate,
                wall,
                exit,
                health: s.health,
                until: s.tick + 160,
                remaining,
                canopy: Some(ledge),
                approach: None,
            };
            if cut.canopy_valid(w, ledge) {
                return Some(cut);
            }
        }
    }
    None
}

// After a floating portal exit, one low bough can seal the landing.
// Only take a head block within reach across at most two dry treads.
// Keep the descent reversible and require a further usable landing.
fn bough(w: &dyn BlockView, gate: BlockPos, s: &Snapshot) -> Option<Cut> {
    let from = s.feet();
    for (dx, dz) in DIRS {
        for n in 0..=2 {
            let approach = from.offset(n * dx, 0, n * dz);
            if !dry(w, approach) || !safe(w, approach) {
                break;
            }
            for (x, z) in DIRS {
                let wall = approach.offset(x, 0, z);
                if !w
                    .block(wall.up())
                    .is_some_and(|b| b.id == "nether_wart_block")
                {
                    continue;
                }
                for (u, v) in DIRS {
                    let exit = wall.offset(u, -1, v);
                    let cut = Cut {
                        from,
                        gate,
                        wall,
                        exit,
                        health: s.health,
                        until: s.tick + 80,
                        remaining: [true, false],
                        canopy: None,
                        approach: Some(approach),
                    };
                    if cut.valid(s, w)
                        && crate::interact::exposed_hit(w, s.eye(), wall.up()).is_some()
                    {
                        return Some(cut);
                    }
                }
            }
        }
    }
    None
}

impl Cut {
    fn canopy_valid(&self, w: &dyn BlockView, ledge: BlockPos) -> bool {
        aperture(w, self.from)
            && aperture(w, self.gate)
            && w.block(self.wall.down())
                .is_some_and(|b| b.id == "nether_wart_block")
            && safe(w, self.wall)
            && [ledge, self.exit]
                .into_iter()
                .all(|p| dry(w, p) && safe(w, p))
            && clear(w, ledge.up().up())
            && [self.wall.up(), self.wall]
                .into_iter()
                .enumerate()
                .all(|(i, p)| {
                    clear(w, p)
                        || (self.remaining[i]
                            && w.block(p)
                                .is_some_and(|b| b.id == "nether_wart_block" && b.breakable()))
                })
    }

    fn valid(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if let Some(a) = self.approach {
            let d = (a.x - self.from.x, a.z - self.from.z);
            return s.feet() == self.from
                && s.tick <= self.until
                && s.health >= self.health
                && aperture(w, self.gate)
                && (0..=d.0.abs().max(d.1.abs())).all(|i| {
                    let q = self.from.offset(i * d.0.signum(), 0, i * d.1.signum());
                    dry(w, q) && safe(w, q)
                })
                && clear(w, self.wall)
                && safe(w, self.wall)
                && (clear(w, self.wall.up())
                    || self.remaining[0]
                        && w.block(self.wall.up())
                            .is_some_and(|b| b.id == "nether_wart_block" && b.breakable()))
                && dry(w, self.exit)
                && safe(w, self.exit)
                && clear(w, self.exit.up().up())
                && DIRS.into_iter().any(|(x, z)| {
                    let p = self.exit.offset(x, 0, z);
                    (dry(w, p) && safe(w, p))
                        || (dry(w, p.down()) && safe(w, p.down()) && clear(w, p.up()))
                });
        }
        if let Some(ledge) = self.canopy {
            return self.from == s.feet()
                && s.tick <= self.until
                && s.health >= self.health
                && self.canopy_valid(w, ledge);
        }
        self.from == s.feet()
            && s.tick <= self.until
            && s.health >= self.health
            && self.gate.y == self.from.y
            && self.gate.dist_sqr(self.from) <= 1
            && [self.gate, self.gate.up()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.id == "nether_portal"))
            && w.block(self.gate.down())
                .is_some_and(|b| b.id == "obsidian")
            && (dry(w, self.from)
                || ([self.from, self.from.up()]
                    .into_iter()
                    .all(|p| w.block(p).is_some_and(|b| b.id == "nether_portal"))
                    && w.block(self.from.down())
                        .is_some_and(|b| b.id == "obsidian")))
            && (self.wall.dist_sqr(self.from) == 1 || {
                let middle =
                    self.wall
                        .offset(self.wall.x - self.exit.x, 0, self.wall.z - self.exit.z);
                dry(w, middle) && safe(w, middle)
            })
            && [self.gate, self.from, self.wall, self.exit]
                .into_iter()
                .all(|p| safe(w, p))
            && dry(w, self.exit)
            && {
                let next =
                    self.exit
                        .offset(self.exit.x - self.wall.x, 0, self.exit.z - self.wall.z);
                dry(w, next) && safe(w, next)
            }
            && [self.wall.up(), self.wall]
                .into_iter()
                .enumerate()
                .all(|(i, p)| {
                    clear(w, p)
                        || (self.remaining[i]
                            && w.block(p)
                                .is_some_and(|b| b.id == "netherrack" && b.breakable()))
                })
    }
}

impl Clearance {
    pub(super) fn probe(&mut self, s: &Snapshot) {
        if !self.spent || self.landing.is_some() {
            self.probe = Some((s.tick, s.feet()));
        }
    }
    pub(super) fn exit(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if let Some(q) = self.shift.take() {
            if q.dist_sqr(s.feet()) == 1 && aperture(w, s.feet()) && aperture(w, q) {
                return nether_leg(s, w, q, true);
            }
            return None;
        }
        let cut = self.opened.take()?;
        if !cut.valid(s, w) {
            return None;
        }
        let step = nether_leg(s, w, cut.exit, false)?;
        if cut.canopy.is_some() {
            self.landing = Some((cut.exit, s.tick + 240));
        }
        Some(step)
    }
}

impl Endgame {
    pub(crate) fn clearance_tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Controls> {
        let state = &mut self.clearance;
        let probe = state.probe.take();
        let previous = state.active.take();
        let mut basalt = state.basalt.take();
        if previous.is_none() && probe.is_none() && basalt.is_none() {
            return None;
        }
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("explore") == Some(false)
            || !s.in_world
            || !s.integrated
            || s.creative
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || !matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
            || !s.on_ground
            || !s.pos.is_finite()
            || !s.vel.is_finite()
            || s.vel.horizontal_length() > if basalt.is_some() { 0.105 } else { 0.06 }
            || s.health < 16.
            || s.food < 12
            || s.hurt_time > 0
            || s.on_fire
            || s.in_lava
            || s.in_water
            || s.using_item
            || s.vehicle.is_some()
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| {
                clearance_threat(s, e)
                    || e.alive && e.pos.distance_sqr(s.pos) < 4. * 4. && e.short_kind() != "item"
            })
        {
            return None;
        }
        let gate = self.return_portal?;
        if !state.staged
            && previous.is_none()
            && probe.is_some_and(|(t, p)| s.tick.abs_diff(t) <= 3 && p == s.feet())
        {
            basalt = basalt::Walk::plan(s, w, gate);
            state.staged = basalt.is_some();
        }
        if let Some(mut walk) = basalt {
            let input = walk.advance(s, w)?;
            state.basalt = Some(walk);
            return Some(input);
        }
        if stage.get("allowBreak").is_some() && stage.b("allowBreak") != Some(true) {
            return None;
        }
        let slot = s.inventory.iter().take(9).position(|v| {
            v.as_ref().is_some_and(|i| {
                i.count == 1
                    && i.short().ends_with("_pickaxe")
                    && i.durability_left().is_some_and(|n| n > 5)
            })
        })?;
        let mut cut = if let Some(c) = previous {
            if gate != c.gate || !c.valid(s, w) {
                return None;
            }
            c
        } else {
            let (tick, from) = probe?;
            if s.tick.abs_diff(tick) > 3 || from != s.feet() {
                return None;
            }
            if state.spent {
                let (landing, until) = state.landing?;
                if s.tick > until {
                    state.landing = None;
                    return None;
                }
                if landing.y != from.y || landing.dist_sqr(from) > 1 {
                    return None;
                }
                state.landing = None;
                bough(w, gate, s)?
            } else {
                if !sealed(w, from) {
                    return None;
                }
                let c = DIRS
                    .into_iter()
                    .find_map(|(x, z)| {
                        let near = from.offset(x, 0, z);
                        let wall = if dry(w, near) {
                            near.offset(x, 0, z)
                        } else {
                            near
                        };
                        let exit = wall.offset(x, 0, z);
                        let remaining = [wall.up(), wall].map(|p| !clear(w, p));
                        let cut = Cut {
                            from,
                            gate,
                            wall,
                            exit,
                            health: s.health,
                            until: s.tick + 60,
                            remaining,
                            canopy: None,
                            approach: None,
                        };
                        (remaining.contains(&true)
                            && cut.valid(s, w)
                            && dry(w, exit.offset(x, 0, z))
                            && safe(w, exit.offset(x, 0, z)))
                        .then_some(cut)
                    })
                    .or_else(|| canopy(w, gate, from, s));
                let Some(c) = c else {
                    // Shift inside the same frame before cutting. Never step
                    // out over air and never repeat an unsuccessful handoff.
                    if !state.shifted && aperture(w, from) {
                        let q = DIRS
                            .into_iter()
                            .map(|(x, z)| from.offset(x, 0, z))
                            .find(|q| canopy(w, gate, *q, s).is_some())?;
                        state.shifted = true;
                        state.shift = Some(q);
                        return Some(Controls::idle());
                    }
                    return None;
                };
                state.spent = true;
                c
            }
        };
        let mut input = Controls {
            active: true,
            ..Controls::idle()
        };
        let mut target = None;
        for (i, p) in [cut.wall.up(), cut.wall].into_iter().enumerate() {
            if clear(w, p) {
                cut.remaining[i] = false;
            } else if target.is_none() {
                target = Some(p);
            }
        }
        let Some(p) = target else {
            state.opened = Some(cut);
            return Some(input);
        };
        if cut.approach.is_none() && !sealed(w, cut.from) {
            return None;
        }
        // A portal has no walking collision, but its thin outline catches
        // picks from the middle of the aperture. Shift only toward the
        // verified wall, never the open side. The retained stair is a full
        // block, so it physically stops us before our body leaves obsidian.
        if cut.canopy.is_some()
            && matches!(s.crosshair,Some(Crosshair::Block{pos,..})
            if pos.x==cut.from.x && pos.z==cut.from.z && w.block(pos).is_some_and(|b|b.id=="nether_portal"))
        {
            let dx = cut.wall.x - cut.from.x;
            let dz = cut.wall.z - cut.from.z;
            let offset = s.pos.sub(cut.from.bottom_center());
            let progress = offset.x * f64::from(dx) + offset.z * f64::from(dz);
            let drift = offset.x * f64::from(dz) - offset.z * f64::from(dx);
            if progress < 0.16
                && drift.abs() <= 0.199
                && dx.abs() + dz.abs() == 1
                && aperture(w, cut.from)
                && stable(w, cut.wall)
            {
                input.sneak = true;
                input.forward = 1.;
                input.yaw =
                    Some(crate::geom::look_angles(cut.from.center(), cut.wall.down().center()).0);
                input.pitch = Some(0.);
                state.active = Some(cut);
                return Some(input);
            }
        }
        let hit = crate::interact::exposed_hit(w, s.eye(), p)?;
        let (yaw, pitch) = crate::geom::look_angles(s.eye(), hit);
        input.yaw = Some(yaw);
        input.pitch = Some(pitch);
        if slot != s.selected as usize {
            input.select = Some(slot as u8);
        } else {
            input.attack_hold = matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==p);
        }
        state.active = Some(cut);
        Some(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sim::GridWorld, snapshot::Item};
    fn pocket() -> (Endgame, Snapshot, GridWorld, Json, BlockPos) {
        let mut w = GridWorld::flat();
        let gate = BlockPos::new(0, 64, 0);
        w.set(gate.down(), "obsidian");
        for dy in 0..3 {
            w.set(gate.offset(0, dy, 0), "nether_portal");
            for (x, z) in DIRS {
                w.set(gate.offset(x, dy, z), "netherrack");
            }
        }
        let wall = gate.offset(1, 0, 0);
        let s = Snapshot {
            integrated: true,
            in_world: true,
            on_ground: true,
            health: 20.,
            food: 20,
            pos: gate.bottom_center(),
            dimension: "minecraft:the_nether".into(),
            inventory: vec![Some(Item::new("iron_pickaxe", 1))],
            crosshair: Some(Crosshair::Block {
                pos: wall.up(),
                face: [-1, 0, 0],
            }),
            ..Default::default()
        };
        let mut e = Endgame::default();
        e.return_portal = Some(gate);
        e.clearance.probe(&s);
        (
            e,
            s,
            w,
            Json::obj()
                .with("goal", "credits")
                .with("freshWorld", true)
                .with("allowBreak", true),
            wall,
        )
    }

    #[test]
    fn distant_strider_passenger_does_not_block_clearance_but_new_aggression_does() {
        let (mut e, mut s, w, a, _) = pocket();
        let pos = s.pos.add(crate::geom::Vec3::new(19.67, 0., 0.));
        s.entities = vec![
            EntityInfo { id: 7, kind: "minecraft:strider".into(), alive: true, pos, ..Default::default() },
            EntityInfo { id: 8, kind: "minecraft:zombified_piglin".into(), alive: true,
                hostile: true, pos, ..Default::default() },
        ];
        assert!(e.clearance_tick(&s, &w, &a).is_some());
        s.entities[1].targeting_me = true;
        assert!(e.clearance_tick(&s, &w, &a).is_none());
    }

    #[test]
    fn rebound_releases_the_gate_then_waits_twelve_full_ticks_without_contact() {
        let (mut e, mut s, mut w, _, _) = pocket();
        let gate = s.feet();
        for dy in 0..3 {
            w.set(gate.offset(1, dy, 0), "air");
        }
        e.observe(&s, &w);
        e.clearance.spent = true;
        s.dimension = "minecraft:overworld".into();
        s.tick = 15;
        e.observe(&s, &w);
        assert!(!e.clearance.spent);
        let (t, a) = e.rearm.exit(&s, &w, gate).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(a.b("gateExit"), Some(true));
        assert_eq!(a.b("gateReuse"), Some(true));
        assert_eq!(a.b("allowBreak"), Some(false));
        assert_eq!(a.b("allowPlace"), Some(false));
        s.pos = gate.offset(1, 0, 0).bottom_center();
        s.pos.x -= 0.35; // feet clear but body still in contact
        s.tick = 25;
        e.observe(&s, &w);
        s.pos = gate.offset(2, 0, 0).bottom_center();
        for tick in 26..37 {
            s.tick = tick;
            e.observe(&s, &w);
            assert_eq!(e.rearm.exit(&s, &w, gate).unwrap().0, "game.get_state");
        }
        s.tick = 37;
        e.observe(&s, &w);
        assert!(e.rearm.exit(&s, &w, gate).is_none());
    }

    #[test]
    fn initial_charge_is_uninterrupted_and_bad_landings_are_never_used() {
        let (mut e, mut s, mut w, _, _) = pocket();
        let gate = s.feet();
        s.dimension = "minecraft:overworld".into();
        for tick in 0..130 {
            s.tick = tick;
            e.observe(&s, &w);
            assert!(e.rearm.exit(&s, &w, gate).is_none());
        }
        s.tick = 130;
        e.observe(&s, &w);
        assert_eq!(e.rearm.exit(&s, &w, gate).unwrap().0, "game.get_state");
        for dy in 0..3 {
            w.set(gate.offset(1, dy, 0), "air");
        }
        for tick in [155, 180, 205] {
            s.tick = tick;
            e.observe(&s, &w);
            assert_eq!(
                e.rearm.exit(&s, &w, gate).unwrap().0,
                if tick == 205 {
                    "game.get_state"
                } else {
                    "baritone.goto"
                }
            );
        }
    }

    // O1 rebound: the build scaffold fills one side, and the opposite
    // grass apron is one lower. Fire four blocks away is off the route.
    fn raised_gate(x: i32, z: i32) -> (Endgame, Snapshot, GridWorld, BlockPos) {
        let (mut e, mut s, _, _, _) = pocket();
        let mut w = GridWorld::flat();
        let gate = s.feet().up();
        let local = |side: i32, y: i32, out: i32| gate.offset(side * z + x * out, y, side * x - z * out);
        for i in -2..=1 {
            for y in -1..=3 {
                let id = if i == 1 || i == -2 {
                    if y == -1 || y == 3 {
                        "cobblestone"
                    } else {
                        "obsidian"
                    }
                } else if y == -1 || y == 3 {
                    "obsidian"
                } else {
                    "nether_portal"
                };
                w.set(local(i, y, 0), id);
            }
        }
        for i in [-1, 0] {
            for y in -1..=-i {
                w.set(local(i, y, -1), "cobblestone");
            }
        }
        for n in 1..=3 {
            w.set(local(0, -2, n), "grass_block");
        }
        w.set(local(0, -1, 4), "fire");
        e.observe(&s, &w);
        s.pos = gate.bottom_center();
        s.dimension = "minecraft:overworld".into();
        s.tick = 15;
        e.observe(&s, &w);
        (e, s, w, local(0, -1, 1))
    }

    #[test]
    fn raised_gate_leaves_sill_and_can_reenter_after_cooldown() {
        for (x, z) in DIRS {
            let (mut e, mut s, w, lip) = raised_gate(x, z);
            let gate = s.feet();
            let (tool, args) = e.rearm.exit(&s, &w, gate).unwrap();
            assert_eq!(tool, "baritone.goto");
            let landing = lip.offset(x, 0, -z);
            assert_eq!(args.i("x"), Some(landing.x as i64));
            assert_eq!(args.i("y"), Some(landing.y as i64));
            assert_eq!(args.i("z"), Some(landing.z as i64));
            assert_eq!(args.b("gateExit"), Some(true));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert_eq!(args.b("allowBreak"), Some(false));
            s.pos = landing.bottom_center();
            s.tick += 13;
            e.observe(&s, &w);
            assert!(e.rearm.exit(&s, &w, gate).is_none());
            assert!(nether_leg(&s, &w, gate, true).is_some());
        }
    }

    #[test]
    fn rebound_does_not_drop_without_clear_safe_return() {
        for (dy, id) in [
            (-1, "air"),
            (-1, "gravel"),
            (-1, "magma_block"),
            (0, "water"),
            (1, "fire"),
            (2, "stone"),
        ] {
            let (mut e, s, mut w, lip) = raised_gate(0, 1);
            w.set(lip.offset(0, dy, 0), id);
            assert_eq!(
                e.rearm.exit(&s, &w, s.feet()).unwrap().0,
                "game.get_state",
                "{dy} {id}"
            );
        }
    }

    fn overhang(
        dx: i32,
        dz: i32,
    ) -> (
        Endgame,
        Snapshot,
        GridWorld,
        Json,
        BlockPos,
        BlockPos,
        BlockPos,
    ) {
        let (e, s, _, a, _) = pocket();
        let mut w = GridWorld::flat();
        let f = s.feet();
        let at =
            |side: i32, y: i32, out: i32| f.offset(-dz * side + dx * out, y, dx * side + dz * out);
        // Rotated local crop. Portal ends at side 1, the three-deep
        // ledge is tucked around its obsidian upright at side 2.
        for i in -4..=4 {
            for j in -4..=4 {
                for h in -4..=-1 {
                    w.set(at(i, h, j), "air");
                }
            }
        }
        for x in -1..=2 {
            for h in -1..=3 {
                w.set(
                    at(x, h, 0),
                    if (0..=1).contains(&x) && (0..=2).contains(&h) {
                        "nether_portal"
                    } else {
                        "obsidian"
                    },
                );
            }
        }
        for i in 0..=1 {
            for j in 1..=2 {
                for h in 0..=2 {
                    w.set(at(i, h, j), "nether_wart_block");
                }
            }
        }
        for j in 1..=3 {
            w.set(at(2, -1, j), "nether_wart_block");
        }
        (e, s, w, a, at(1, 0, 0), at(1, 1, 1), at(2, 0, 2))
    }

    #[test]
    fn floating_aperture_shifts_then_keeps_the_step_and_return_clearance() {
        for (dx, dz) in DIRS {
            let (mut e, mut s, mut w, a, side, wall, exit) = overhang(dx, dz);
            assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            let (_, shift) = e.clearance.exit(&s, &w).expect("shift within frame");
            assert_eq!(shift.i("x"), Some(side.x as i64));
            assert_eq!(shift.i("z"), Some(side.z as i64));
            s.pos = side.bottom_center();
            e.clearance.probe(&s);
            for p in [wall.up(), wall] {
                s.crosshair = Some(Crosshair::Block {
                    pos: p,
                    face: [-dx, 0, -dz],
                });
                assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
                w.set(p, "air");
            }
            assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            let (_, args) = e
                .clearance
                .exit(&s, &w)
                .expect("checked step, landing and exit");
            assert_eq!(args.i("x"), Some(exit.x as i64));
            assert_eq!(args.i("z"), Some(exit.z as i64));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            assert_eq!(w.block(wall.down()).unwrap().id, "nether_wart_block");
        }
    }

    #[test]
    fn single_low_bough_after_landing_requires_a_reversible_step() {
        for (dx, dz) in DIRS {
            let (mut e, mut s, mut w, a, _, _, landing) = overhang(dx, dz);
            let approach = landing.offset(dx * 2, 0, dz * 2);
            let wall = approach.offset(dz, 0, -dx);
            let exit = wall.offset(dx, -1, dz);
            w.set(approach.down(), "nether_wart_block");
            w.set(wall.down(), "nether_wart_block");
            w.set(wall.up(), "nether_wart_block");
            w.set(exit.offset(-dz, 0, dx), "air");
            for p in [exit, exit.offset(-dz, -1, dx)] {
                w.set(p, "air");
                w.set(p.down(), "netherrack");
            }
            s.pos = landing.bottom_center();
            s.crosshair = Some(Crosshair::Block {
                pos: wall.up(),
                face: [-dz, 0, dx],
            });
            e.clearance.spent = true;
            e.clearance.landing = Some((landing, s.tick + 240));
            e.clearance.probe(&s);
            w.set(exit.up().up(), "stone");
            assert!(bough(&w, e.return_portal.unwrap(), &s).is_none());
            w.set(exit.up().up(), "air");
            assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            w.set(wall.up(), "air");
            assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            let (_, args) = e.clearance.exit(&s, &w).unwrap();
            assert_eq!(args.i("y"), Some(exit.y as i64));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert!(e.clearance.landing.is_none());
        }
    }

    #[test]
    fn portal_outline_blocks_the_pick_until_a_supported_crouch_toward_the_stair() {
        for (dx, dz) in DIRS {
            let (mut e, mut s, mut w, a, side, wall, _) = overhang(dx, dz);
            s.pos = side.bottom_center();
            e.clearance.probe(&s);
            s.crosshair = Some(Crosshair::Block {
                pos: side.up(),
                face: [-dx, 0, -dz],
            });
            let step = e.clearance_tick(&s, &w, &a).unwrap();
            assert!(step.sneak && step.forward == 1. && !step.jump && !step.attack_hold);
            assert_eq!(
                step.yaw,
                Some(crate::geom::look_angles(side.center(), wall.down().center()).0)
            );
            s.pos.x += f64::from(dx) * 0.19;
            s.pos.z += f64::from(dz) * 0.19;
            let aim = e.clearance_tick(&s, &w, &a).unwrap();
            assert!(!aim.moving() && !aim.attack_hold);
            s.crosshair = Some(Crosshair::Block {
                pos: wall.up(),
                face: [-dx, 0, -dz],
            });
            assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            w.set(wall.down(), "air");
            assert!(e.clearance_tick(&s, &w, &a).is_none());
        }
    }

    #[test]
    fn no_canopy_trim_without_supported_landing_and_clean_return() {
        for case in 0..5 {
            let (mut e, s, mut w, a, _, wall, exit) = overhang(0, 1);
            match case {
                0 => w.set(exit.down(), "air"),
                1 => w.set(wall.down(), "lava"),
                2 => w.set(exit.offset(0, 2, -1), "stone"),
                3 => w.set(wall, "crimson_stem"),
                _ => w.set(exit.offset(1, 0, 0), "fire"),
            }
            assert!(e.clearance_tick(&s, &w, &a).is_none(), "{case}");
            assert!(e.clearance.exit(&s, &w).is_none());
        }
    }

    #[test]
    fn cuts_only_observed_wall_then_uses_an_edit_free_exit() {
        let (mut e, mut s, mut w, a, p) = pocket();
        assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        w.set(p.up(), "air");
        assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        s.crosshair = Some(Crosshair::Block {
            pos: p,
            face: [-1, 0, 0],
        });
        assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        w.set(p, "air");
        assert!(!e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
        let (tool, args) = e.clearance.exit(&s, &w).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.i("x"), Some(2));
    }
    #[test]
    fn rejects_unsafe_changes_and_never_retargets() {
        for (delta, id) in [
            ((0, 1, 0), "obsidian"),
            ((0, 2, 0), "gravel"),
            ((0, 0, 1), "lava"),
            ((1, -1, 0), "air"),
            ((-1, 0, 0), "air"),
        ] {
            let (mut e, s, mut w, a, p) = pocket();
            assert!(e.clearance_tick(&s, &w, &a).unwrap().attack_hold);
            w.set(p.offset(delta.0, delta.1, delta.2), id);
            assert!(e.clearance_tick(&s, &w, &a).is_none());
            e.clearance.probe(&s);
            assert!(e.clearance_tick(&s, &w, &a).is_none());
        }
    }
    #[test]
    fn requires_sealed_fresh_solo_arrival_and_continuing_consent() {
        for case in 0..9 {
            let (mut e, mut s, mut w, mut a, p) = pocket();
            match case {
                0 => a.set("allowBreak", false),
                1 => a.set("freshWorld", false),
                2 => a.set("goal", "dragon"),
                3 => s.integrated = false,
                4 => s.players.push(("visitor".into(), String::new())),
                5 => {
                    w.set(p, "air");
                    w.set(p.up(), "air");
                }
                6 => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    s.health -= 1.;
                }
                7 => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    s.tick += 61;
                }
                _ => {
                    e.clearance_tick(&s, &w, &a).unwrap();
                    a.set("allowBreak", false);
                }
            }
            assert!(e.clearance_tick(&s, &w, &a).is_none(), "{case}");
        }
    }
}
