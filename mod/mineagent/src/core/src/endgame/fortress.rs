//! Outbound scouting beyond the local search for standable fortress floors.
//! A visible bridge, wall or mob is a bearing, never a walk or attack goal.
use super::*;
pub(super) mod egress;
mod frontier;
pub(super) use frontier::notched;
pub(super) mod ranged;
pub(super) mod farm;

// Outbound coverage is independent of the reversible route to the gate.
// Returning to a junction loop-erases that route, not the explored valley.
// It also works on a resumed expedition with no gate in the loaded area.
#[derive(Default)]
pub(super) struct Coverage {
    samples: std::collections::VecDeque<BlockPos>,
    gold_lanes: std::collections::VecDeque<(BlockPos, BlockPos)>,
    last: Option<BlockPos>,
    pending: Option<(BlockPos, BlockPos, u64)>,
    probe_tick: Option<u64>,
    missed_frontiers: std::collections::VecDeque<(BlockPos, BlockPos, u64)>,
    retraced: u8,
    next_pocket: u64,
    pocket_phase: usize,
    deck_retry: u64,
    bend: Option<frontier::Bend>,
    shelf_probe: Option<(u64, &'static str)>,
    shelf_wait: Option<(BlockPos, u64, u8)>,
    shelf_turns: std::collections::VecDeque<(BlockPos, u64)>,
}

impl Coverage {
    pub(super) fn shelf_report(&self, visits: usize) -> Json {
        let Some((tick, reason)) = self.shelf_probe else {
            return Json::Null;
        };
        Json::obj()
            .with("tick", tick)
            .with("reason", reason)
            .with("visits", visits)
            .with("pending", self.bend.is_some())
            .with("nextPhase", self.shelf_wait.map(|(_, _, phase)| u32::from(phase)))
    }

    pub(super) fn record(&mut self, s: &Snapshot, w: &dyn BlockView) {
        if self.shelf_wait.is_some_and(|(at, _, _)| at != s.feet()) {
            self.shelf_wait = None;
        }
        if !s.in_world
            || s.dead
            || !s.on_ground
            || s.in_water
            || s.in_lava
            || s.on_fire
            || !s.pos.is_finite()
            || s.vehicle.is_some()
            || self.last.is_some_and(|p| p.dist_sqr(s.feet()) < 25)
        {
            return;
        }
        let here = travel_origin(s, w);
        if !dry(w, here) {
            return;
        }
        // Reaching another *different* cell of a well-travelled shelf
        // is not progress. Count actual five-block walks, never polls.
        self.retraced = if self.last.is_some_and(|from| self.covered(from, here)) {
            self.retraced.saturating_add(1)
        } else {
            0
        };
        self.last = Some(here);
        if self.samples.iter().rev().any(|p| p.dist_sqr(here) < 9) {
            return;
        }
        if self.samples.len() >= 256 {
            self.samples.pop_front();
        }
        self.samples.push_back(here);
        // Only sample from a genuinely occupied stance, once per new
        // coverage cell. A sighting is a bearing for leaving a spawner,
        // never a mining pin. Gold still has to prove its own approach.
        if s.integrated
            && here == s.feet()
            && s.dimension.trim_start_matches("minecraft:") == "the_nether"
        {
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for n in 1..=5 {
                    let side = here.offset(n * dx, 1, n * dz);
                    let Some(b) = w.block(side) else { break };
                    let ore = if b.id == "nether_gold_ore" {
                        Some(side)
                    } else {
                        w.block(side.down())
                            .filter(|q| q.id == "nether_gold_ore")
                            .map(|_| side.down())
                    };
                    if let Some(ore) = ore
                        && sight(w, s.eye(), ore.center(), Some(ore))
                    {
                        if self.gold_lanes.len() == 8 {
                            self.gold_lanes.pop_front();
                        }
                        self.gold_lanes.push_back((here, ore));
                        return;
                    }
                    if !b.passable() || b.fluid != Fluid::None {
                        break;
                    }
                }
            }
        }
    }

    // This is a ranking cost only. A blind alley must still permit
    // backtracking, and the homebound policy never consults this history.
    pub(super) fn covered(&self, from: BlockPos, to: BlockPos) -> bool {
        self.samples
            .iter()
            .rev()
            .any(|p| p.dist_sqr(from) >= 25 && p.y.abs_diff(to.y) <= 3 && p.dist_sqr(to) <= 49)
    }
}

fn masonry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "nether_bricks" | "nether_brick_stairs" | "nether_brick_slab" | "nether_brick_fence"
        )
    })
}

// Read each traversed voxel only once, even at shallow angles.
// Include the final voxel for a mob or the space above a deck. For
// masonry, sight stops at the first surface of the intended block.
fn sight(w: &dyn BlockView, from: Vec3, to: Vec3, face: Option<BlockPos>) -> bool {
    let ray = to.sub(from);
    if !ray.is_finite() || ray.length() > 90. {
        return false;
    }
    let n = (ray.length() * 20.).ceil().max(1.) as i32;
    let mut previous = None;
    for i in 0..=n {
        let p = from.add(ray.scale(i as f64 / n as f64)).block();
        if Some(p) == face {
            return true;
        }
        if previous == Some(p) {
            continue;
        }
        previous = Some(p);
        if !w
            .block(p)
            .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
        {
            return false;
        }
    }
    face.is_none()
}

fn visible(w: &dyn BlockView, s: &Snapshot, p: BlockPos) -> bool {
    // A level bridge hides the centre of its own deck. A top face is
    // visible only with a clear approach from above and clear space over it.
    sight(w, s.eye(), p.center(), Some(p))
        || (s.eye().y > f64::from(p.y + 1)
            && w.block(p.up()).is_some_and(|b| b.is_air())
            && sight(
                w,
                s.eye(),
                p.up().bottom_center().add(Vec3::new(0., 0.01, 0.)),
                None,
            ))
}

fn connected(w: &dyn BlockView, p: BlockPos) -> bool {
    // A single stray block should not pull the route sideways.
    [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 0, 1),
        (0, 0, -1),
        (0, -1, 0),
        (0, 1, 0),
    ]
    .iter()
    .any(|&(a, b, c)| masonry(w, p.offset(a, b, c)))
}

fn landmarks(s: &Snapshot, w: &dyn BlockView, phase: u32) -> Vec<BlockPos> {
    let f = travel_origin(s,w);
    let mut leads = Vec::new();
    for e in s
        .entities
        .iter()
        .filter(|e| {
            !e.is_player
                && e.alive
                && !e.tamed
                && !e.custom_named
                && e.pos.is_finite()
                && e.health.is_none_or(|hp| hp > 0.)
                && matches!(e.short_kind(), "blaze" | "wither_skeleton")
                && (20.0..=80.0).contains(&e.pos.distance(s.pos))
        })
        .take(6)
    {
        if sight(w, s.eye(), e.eye(), None) {
            leads.push((if e.short_kind() == "blaze" { 0 } else { 1 }, e.pos.block()));
        }
    }
    // Sweep the horizon with interleaved samples. Keep cardinal and
    // diagonal lines stable. Rotate intermediate lines between observations.
    // Keep the level deck sample on every scan. Interleave the other
    // heights so a one-block-thick span between bands is not invisible
    // forever. This still costs nine probes per column.
    let heights = [
        [-1, 1, 4, 8, 12, 16, -5, -9, -13],
        [-1, 0, 3, 7, 11, 15, -4, -8, -12],
        [-1, 2, 6, 10, 14, -3, -7, -11, -15],
        [-1, 5, 9, 13, 17, -2, -6, -10, -14],
    ][(phase % 4) as usize];
    let mut checks = 0;
    'rings: for r in (20..=80).step_by(4) {
        // Low valleys and high shelves can put a whole bridge outside
        // the local vertical band. On alternating rings replace four
        // probes with far bands. Swap the rings every four phases, so
        // all original near heights still get a turn at each radius.
        let mut bands = heights;
        if (r / 4 + phase / 4 % 2) % 2 == 1 {
            let k = (phase % 4 + 4 * (phase / 8 % 2)) as i32;
            bands[5..].copy_from_slice(&[18 + k, 26 + k, -16 - k, -24 - k]);
        }
        // A narrow wall can lie strictly between two four-block rings.
        // Keep the original grid for a full height sweep, then offset
        // subsequent passes. Never extend the outer observation radius.
        let radius = (r + phase / 16 % 4).min(80);
        for i in 0..40 {
            let shift = if i % 5 == 0 {
                0.
            } else {
                f64::from((phase % 5 + r / 4) % 5) / 5.
            };
            let (z, x) = ((f64::from(i) + shift) * std::f64::consts::TAU / 40.).sin_cos();
            let col = f.offset(
                (x * f64::from(radius)).round() as i32,
                0,
                (z * f64::from(radius)).round() as i32,
            );
            for y in bands {
                let p = col.offset(0, y, 0);
                if !masonry(w, p) {
                    continue;
                }
                if checks >= 20 || leads.len() >= 10 {
                    break 'rings;
                }
                checks += 1;
                if connected(w, p) && visible(w, s, p) {
                    leads.push((2, p));
                    break;
                }
            }
        }
    }
    leads.sort_by_key(|&(rank, p)| (rank, p.dist_sqr(f)));
    let mut bearings = Vec::new();
    for (_, p) in leads {
        let d = p.center().sub(s.pos).horizontal().normalize();
        if bearings
            .iter()
            .all(|q: &BlockPos| q.center().sub(s.pos).horizontal().normalize().dot(d) < 0.92)
            && p.center().sub(s.pos).horizontal_length() >= 16.
        {
            bearings.push(p);
        }
    }
    bearings
}

// An endpoint can be clear even if the approach runs directly through
// a group of mobs. Avoid committing to that bearing. The navigator still
// checks the actual path for moving threats and terrain detours.
fn exposed(s: &Snapshot, to: BlockPos) -> bool {
    let leg = to.center().sub(s.pos);
    let length_sq = leg.length_sqr().max(0.001);
    s.entities.iter().any(|e| {
        if !e.alive || !(e.hostile || e.fuse_lit || e.targeting_me) || !e.pos.is_finite() {
            return false;
        }
        let t = (e.pos.sub(s.pos).dot(leg) / length_sq).clamp(0., 1.);
        e.pos.distance_sqr(to.center()) < 64. || e.pos.distance_sqr(s.pos.add(leg.scale(t))) < 25.
    })
}

// Avoid leading a scout into an unprotected encounter. When a piglin
// is already close, still permit a route that holds or opens the gap.
pub(super) fn piglin_exposure(s: &Snapshot, to: BlockPos) -> bool {
    near_piglin(s, to, true)
}

// The survival controller interrupts at 16 blocks. Leave four more for
// movement during a walk and project observed motion by up to two blocks.
// A patrol turning towards the route should invalidate it before aggro.
const STANDOFF: f64 = 20.;

fn patrol(s: &Snapshot) -> impl Iterator<Item = &crate::snapshot::EntityInfo> {
    s.entities.iter().filter(|e| {
        e.alive
            && !e.is_player
            && e.pos.is_finite()
            && e.health.is_none_or(|h| h > 0.)
            && matches!(e.short_kind(), "piglin" | "piglin_brute")
            && !crate::progression::neutral_piglin(s, e)
    })
}

fn near_piglin(s: &Snapshot, to: BlockPos, segment: bool) -> bool {
    let leg = to.bottom_center().sub(s.pos);
    patrol(s).any(|e| {
        let v = e.vel.horizontal();
        let projected = if v.is_finite() {
            e.pos.add(v.normalize().scale((v.length() * 12.).min(2.)))
        } else {
            e.pos
        };
        [e.pos, projected].into_iter().any(|pos| {
            let t = if segment {
                (pos.sub(s.pos).dot(leg) / leg.length_sqr().max(0.001)).clamp(0., 1.)
            } else {
                1.
            };
            let gap = pos.distance_sqr(s.pos.add(leg.scale(t)));
            gap < STANDOFF * STANDOFF && gap + 0.01 < pos.distance_sqr(s.pos)
        })
    })
}

// A cliff or inside corner can leave the player trapped as a patrol moves.
// Require a reversible level run back and a separate way onward, including
// right-angle turns. The normal route validator checks the approach itself.
fn open_turn(s: &Snapshot, w: &dyn BlockView, q: BlockPos) -> bool {
    open_turn_from(s, w, q, s.pos)
}

fn open_turn_from(s: &Snapshot, w: &dyn BlockView, q: BlockPos, from: Vec3) -> bool {
    let arrival = q.bottom_center().sub(from);
    let mut back = false;
    let mut onward = false;
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let end = q.offset(2 * x, 0, 2 * z);
        if near_piglin(s, end, false)
            || !(1..=2).all(|n| {
                let p = q.offset(n * x, 0, n * z);
                dry(w, p)
                    && !near_piglin(s, p, false)
                    && w.block(p.down()).is_some_and(|b| b.full())
                    && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .into_iter()
                        .all(|(dx, dz)| {
                            (-1..=1).all(|dy| {
                                w.block(p.offset(dx, dy, dz)).is_some_and(|b| {
                                    !b.is_lava() && !matches!(b.id.as_str(), "fire" | "soul_fire")
                                })
                            })
                        })
            })
        {
            continue;
        }
        if arrival.x * f64::from(x) + arrival.z * f64::from(z) < -0.5 {
            back = true;
        } else {
            onward = true;
        }
        if back && onward {
            return true;
        }
    }
    false
}

// A one-wide broken fortress span can be traversable to A* with a
// lava ocean far below. Check the shoulders on masonry as well as the
// destination itself. Allow a single open side at the edge of a broad deck.
fn protected_deck(w: &dyn BlockView, p: BlockPos) -> bool {
    !masonry(w, p.down())
        || [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .filter(|&(x, z)| {
                let side = p.offset(x, 0, z);
                dry(w, side)
                    || dry(w, side.down())
                    || dry(w, side.up())
                    || w.block(side).is_some_and(|b| {
                        b.full() && b.standable() && b.fluid == Fluid::None
                            || b.id == "nether_brick_fence"
                    })
            })
            .take(3)
            .count()
            == 3
}

// A chamber corner can have plenty of valid-looking dry goal cells on
// the other side of both walls. Do not spend every bounded path check
// on those before considering a reachable turn. This is ranking only:
// an occluded destination can still be reached around an obstacle.
pub(super) fn open_bearing(w: &dyn BlockView, feet: BlockPos, angle: f64) -> bool {
    let (dz, dx) = angle.sin_cos();
    let mut q = feet;
    for n in [1., 2., 3.] {
        let p = BlockPos::new(
            feet.x + (dx * n).round() as i32,
            q.y,
            feet.z + (dz * n).round() as i32,
        );
        if p == q {
            continue;
        }
        let Some(next) = [p, p.up(), p.down()].into_iter().find(|&t| dry(w, t)) else {
            return false;
        };
        q = next;
    }
    true
}

pub(crate) fn outbound_leg(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Step> {
    checked_leg(s, w, p, false, |route| {
        let Some(dest) = route.moves.iter().take(18).last().map(|m| m.to) else {
            return false;
        };
        if piglin_exposure(s, dest)
            || (patrol(s).any(|e| {
                let gap = e.pos.distance_sqr(dest.bottom_center());
                gap < 26. * 26. && e.pos.distance_sqr(s.pos) >= 16. * 16.
            }) && !open_turn(s, w, dest))
        {
            return false;
        }
        route
            .moves
            .iter()
            .take(18)
            .all(|m| !near_piglin(s, m.to, false) && protected_deck(w, m.to))
    })
}

// Radial samples miss the only open axis of a narrow corridor. When
// every ordinary survey failed, permit a short retrace to an observed
// side opening, including previously visited tiles. No destination is
// accepted in the narrow part, so this cannot ping-pong in a sealed run.
pub(super) fn alley_exit(s: &Snapshot, w: &dyn BlockView) -> Option<(BlockPos, Step)> {
    let f = s.feet();
    if !s.on_ground || s.in_lava || s.in_water || s.on_fire || s.health <= 10. || !dry(w, f) {
        return None;
    }
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        if ![-1, 1].into_iter().all(|k| {
            w.block(f.offset(z * k, 0, x * k))
                .is_some_and(|b| b.full() && b.standable())
        }) {
            continue;
        }
        for n in 1..=14 {
            let p = f.offset(n * x, 0, n * z);
            if !dry(w, p)
                || !protected_deck(w, p)
                || !w.block(p.down()).is_some_and(|b| b.full() && !b.falls)
            {
                break;
            }
            if ![-1, 1]
                .into_iter()
                .any(|k| (1..=2).all(|j| dry(w, p.offset(z * k * j, 0, x * k * j))))
            {
                continue;
            }
            if exposed(s, p) || !open_turn(s, w, p) {
                continue;
            }
            if let Some(step) = outbound_leg(s, w, p) {
                return Some((p, step));
            }
            break;
        }
    }
    None
}

// A rod can settle beneath a floating spawner. The entity fits but a
// two-block player cannot walk into that cell. Keep the usual kill and
// freshness checks in Hunt, and approach the nearest dry adjacent cell
// whose centre overlaps the item pickup box with a margin.
pub(super) fn under_cage(w: &dyn BlockView, drop: Vec3) -> bool {
    let p = drop.block();
    drop.is_finite()
        && w.block(p.up()).is_some_and(|b| b.id == "spawner")
        && w.block(p)
            .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
        && w.block(p.down())
            .is_some_and(|b| b.full() && b.standable() && !b.falls && b.fluid == Fluid::None)
}

pub(super) fn cage_pickup(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Option<Step> {
    let at = drop.block();
    if !under_cage(w, drop)
        || s.dimension.trim_start_matches("minecraft:") != "the_nether"
        || s.in_lava
        || s.in_water
        || s.on_fire
        || s.health <= 10.
        || s.entities.iter().any(|e| {
            e.alive
                && (e.is_player || e.hostile || e.fuse_lit || e.targeting_me)
                && (e.pos.distance_sqr(s.pos) < 64. || e.pos.distance_sqr(drop) < 64.)
        })
    {
        return None;
    }
    if !s.on_ground || drop.y - at.y as f64 > 0.25 {
        return Some(observe());
    }
    let mut options = Vec::new();
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let q = at.offset(x, 0, z);
        let d = q.bottom_center().sub(drop);
        if d.x.abs() <= 1.15
            && d.z.abs() <= 1.15
            && dry(w, q)
            && protected_deck(w, q)
            && !piglin_exposure(s, q)
            && crate::combat::line_of_sight(
                w,
                q.bottom_center().add(Vec3::new(0., 0.65, 0.)),
                drop.add(Vec3::new(0., 0.1, 0.)),
            )
        {
            options.push(q);
        }
    }
    options.sort_by_key(|p| p.dist_sqr(s.feet()));
    for q in options.into_iter().take(2) {
        if q == s.feet() && (s.pos.x - drop.x).abs() < 1.3 && (s.pos.z - drop.z).abs() < 1.3 {
            return Some(observe());
        }
        if let Some(step) = outbound_leg(s, w, q) {
            return Some(step);
        }
    }
    None
}

impl Endgame {
    // The moving search may run for several seconds after a blaze
    // becomes visible. Stop before walking past a verified fight, while
    // preserving loot recovery and safety decisions made at dispatch.
    pub(crate) fn intercept_blaze(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if self.hunt.is_some()
            || !s.integrated
            || s.creative
            || s.dead
            || !s.on_ground
            || s.health <= 10.
            || s.in_lava
            || s.in_water
            || s.on_fire
            || s.vehicle.is_some()
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !s
                .inventory
                .iter()
                .flatten()
                .any(|i| i.short().ends_with("_axe") || i.short().ends_with("_sword"))
        {
            return None;
        }
        if let Some(step) = self.bow_hunt(s, w) {
            return Some(step);
        }
        let target = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == "blaze"
                    && e.alive
                    && e.health.is_none_or(|v| v > 0.)
                    && !e.is_player
                    && !e.custom_named
                    && !e.tamed
                    && !e.uuid.trim().is_empty()
                    && e.pos.distance_sqr(s.pos) <= 81.
                    && !self
                        .cooldown
                        .as_ref()
                        .is_some_and(|(id, t)| id == &e.uuid && s.tick < *t)
            })
            .min_by_key(|e| e.pos.block().dist_sqr(s.feet()))?;
        if !dry(w, s.feet())
            || !protected_deck(w, s.feet())
            || s.entities.iter().any(|e| {
                e.id != target.id
                    && e.alive
                    && (e.is_player || e.targeting_me || e.hostile || e.fuse_lit)
                    && (e.pos.distance_sqr(s.pos) < 100. || e.pos.distance_sqr(target.pos) < 100.)
            })
            || piglin_exposure(s, target.pos.block())
            || !safe_chase(s, w, target)
        {
            return None;
        }
        let action = fight(s, "blaze", Some(&target.uuid), None)?;
        self.record_hunt(s, "blaze", &action)?;
        self.arm_blaze(s, w, &action);
        Some(action)
    }

    // A nearby blaze on another floor is outside both the direct melee
    // test and the distant mob survey. Find a reachable fighting stance,
    // never an attack through the ceiling or a remembered mob coordinate.
    pub(super) fn blaze_landing(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<(BlockPos, Step)> {
        if !s.on_ground
            || s.in_lava
            || s.in_water
            || s.on_fire
            || s.health <= 10.
            || !s.pos.is_finite()
            || !dry(w, s.feet())
        {
            return None;
        }
        let blaze = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == "blaze"
                    && !e.is_player
                    && e.alive
                    && !e.tamed
                    && !e.custom_named
                    && !e.uuid.trim().is_empty()
                    && Some(e.uuid.as_str()) != skip
                    && e.health.is_none_or(|hp| hp > 0.)
                    && e.pos.is_finite()
                    && e.pos.distance_sqr(s.pos) <= 22. * 22.
                    && ((e.pos.y - s.pos.y).abs() > 2. || !safe_chase(s, w, e))
            })
            .take(4)
            .find(|e| e.pos.distance_sqr(s.pos) < 144. && sight(w, s.eye(), e.eye(), None)
                || self.blaze_farm.as_ref().is_some_and(|farm| farm.nearby_target(s,w,e)))?;
        if s.entities.iter().any(|e| {
            e.id != blaze.id
                && e.alive
                && (e.hostile || e.fuse_lit || e.targeting_me || e.is_player)
                && (e.pos.distance_sqr(s.pos) < 100. || e.pos.distance_sqr(blaze.pos) < 100.)
        }) {
            return None;
        }
        let mut options = Vec::new();
        for r in [3, 4, 5] {
            for (dx, dz) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (-1, 1),
                (1, -1),
                (-1, -1),
            ] {
                for dy in [0, -1, 1] {
                    let p = blaze.pos.block().offset(dx * r, dy, dz * r);
                    if !masonry(w, p.down())
                        || !connected(w, p.down())
                        || !dry(w, p)
                        || !protected_deck(w, p)
                        || self.visited.iter().any(|q| q.dist_sqr(p) < 4)
                        || piglin_exposure(s, p)
                    {
                        continue;
                    }
                    options.push((p.dist_sqr(s.feet()), p));
                }
            }
        }
        options.sort_unstable();
        let mut preview = s.clone();
        let mut attempts = 0;
        for (_, p) in options.into_iter().take(12) {
            preview.pos = p.bottom_center();
            if !safe_chase(&preview, w, blaze) {
                continue;
            }
            if let Some(step) = outbound_leg(s, w, p)
                && step.1.i("x") == Some(p.x.into())
                && step.1.i("y") == Some(p.y.into())
                && step.1.i("z") == Some(p.z.into())
            {
                return Some((p, step));
            }
            attempts += 1;
            if attempts >= 2 {
                break;
            }
        }
        None
    }

    pub(super) fn stale_frontier(&self, feet: BlockPos, p: BlockPos) -> bool {
        self.trail
            .iter()
            .rev()
            .take(64)
            .chain(self.visited.iter())
            .chain(self.return_portal.iter())
            .any(|q| q.dist_sqr(feet) >= 16 && q.dist_sqr(p) <= 49)
    }

    pub(super) fn fortress_leg(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !s.on_ground
            || s.in_lava
            || s.on_fire
            || s.in_water
            || s.health <= 6.
            || !s.pos.is_finite()
            || !dry(w, travel_origin(s,w))
        {
            return None;
        }
        let f = travel_origin(s,w);
        // A lateral leg can put a thin deck between the next ring's rays.
        // Re-observe the previous masonry itself if the new scan missed it.
        // Never reuse a mob location, an occluded lead or an unloaded chunk.
        let mut cues = landmarks(s, w, self.nether_bearing);
        if cues.is_empty()
            && let Some(p) = self.fortress_hint.take()
        {
            let range = p.center().sub(s.pos).horizontal_length();
            if (16.0..=80.0).contains(&range)
                && masonry(w, p)
                && connected(w, p)
                && visible(w, s, p)
            {
                cues.push(p);
            }
        }
        for cue in cues.into_iter().take(2) {
            let d = cue.center().sub(s.pos);
            let mut options = Vec::new();
            let blocked = piglin_exposure(s, cue);
            // Cardinal tangents matter when the fortress cue is off-axis.
            // Permit a sideways leg even if it initially costs distance.
            let mut angles: Vec<_> = [0, 1, -1, 2, -2]
                .map(|k| d.z.atan2(d.x) + f64::from(k) * std::f64::consts::FRAC_PI_6)
                .into();
            if blocked {
                angles.extend((0..16).map(|k| f64::from(k) * std::f64::consts::FRAC_PI_8));
            }
            for angle in angles {
                let (z, x) = angle.sin_cos();
                for r in [if blocked { 13. } else { 16. }, 10., 6.] {
                    let col = f.offset((x * r).round() as i32, 0, (z * r).round() as i32);
                    for y in [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6] {
                        let q = col.offset(0, y, 0);
                        if !dry(w, q)
                            || self.visited.iter().any(|v| v.dist_sqr(q) < 20)
                            || self.trail.iter().rev().take(8).any(|v| v.dist_sqr(q) < 16)
                            || exposed(s, q)
                            || piglin_exposure(s, q)
                        {
                            continue;
                        }
                        let progress =
                            f.center().distance(cue.center()) - q.center().distance(cue.center());
                        if progress > 2. || (blocked && progress > -0.65 * r) {
                            let mut score = progress - 0.5 * f64::from(y.abs());
                            if self.nether_coverage.covered(f, q) {
                                score -= 5.;
                            }
                            if blocked {
                                let margin = patrol(s)
                                    .map(|e| e.pos.distance(q.bottom_center()))
                                    .fold(26., f64::min)
                                    - STANDOFF;
                                score += 0.65 * r + margin * 0.8;
                                if self.survey_origin.is_some_and(|o| o.dist_sqr(q) <= 36) {
                                    continue;
                                }
                            }
                            options.push((score, q));
                        }
                        break;
                    }
                }
            }
            options.sort_by(|a, b| b.0.total_cmp(&a.0));
            options.dedup_by_key(|(_, p)| *p);
            // Reserve a check for shorter legs around fire or a ravine.
            let mut attempts = [0; 3];
            for (_, q) in options {
                let tier = match f.dist_sqr(q) {
                    0..=64 => 0,
                    65..=160 => 1,
                    _ => 2,
                };
                if attempts[tier] >= 2 {
                    continue;
                }
                attempts[tier] += 1;
                if let Some(step) = outbound_leg(s, w, q) {
                    // The planner truncates long detours to 18 moves.
                    // Check and remember the actual stopping point.
                    let dest = BlockPos::new(
                        step.1.i("x")? as i32,
                        step.1.i("y")? as i32,
                        step.1.i("z")? as i32,
                    );
                    if dest != q && (exposed(s, dest) || self.visited.contains(&dest)) {
                        continue;
                    }
                    self.visit(dest);
                    self.fortress_hint = masonry(w, cue).then_some(cue);
                    self.last_survey = Some(dest);
                    self.survey_origin = Some(f);
                    return Some(step);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::EntityInfo;
    fn valley() -> (Snapshot, GridWorld) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        (s, sim.world)
    }
    #[test]
    fn rod_below_a_cage_is_collected_from_the_nearest_clear_adjacent_tile() {
        use crate::snapshot::Item;
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = valley();
            let at = s.feet().offset(3 * dx, 0, 3 * dz);
            w.set(at.up(), "spawner");
            let drop = at.bottom_center().add(Vec3::new(-0.08, 0., 0.05));
            s.entities.push(EntityInfo {
                id: 77,
                kind: "minecraft:item".into(),
                pos: drop,
                alive: true,
                ..Default::default()
            });
            let mut h = Hunt {
                dimension: s.dimension.clone(),
                kind: "blaze",
                uuid: "killed".into(),
                seen: s.tick,
                at: drop,
                old_drops: vec![],
                stock: 0,
                pickup_attempts: 0,
                confirmed_death: false,
            };
            let (tool, a) = h.pickup(&s, &w).expect("adjacent pickup");
            assert_eq!(tool, "baritone.goto");
            let stand = at.offset(-dx, 0, -dz);
            assert_eq!(a.i("x"), Some(stand.x.into()));
            assert_eq!(a.i("z"), Some(stand.z.into()));
            assert_eq!(a.b("allowPlace"), Some(false));
            assert_eq!(a.b("allowBreak"), Some(false));
            s.pos = stand.bottom_center();
            assert_eq!(h.pickup(&s, &w).unwrap().0, "game.get_state");
            s.inventory[0] = Some(Item::new("blaze_rod", 1));
            assert!(h.pickup(&s, &w).is_none());
        }
    }

    #[test]
    fn cage_pickup_does_not_chase_unsafe_or_old_drops() {
        let (mut s, mut w) = valley();
        let at = s.feet().offset(3, 0, 0);
        let drop = at.bottom_center();
        w.set(at.up(), "spawner");
        s.entities.push(EntityInfo {
            id: 77,
            kind: "minecraft:item".into(),
            pos: drop,
            alive: true,
            ..Default::default()
        });
        let mut h = Hunt {
            dimension: s.dimension.clone(),
            kind: "blaze",
            uuid: "killed".into(),
            seen: s.tick.saturating_sub(20),
            at: drop,
            old_drops: vec![77],
            stock: 0,
            pickup_attempts: 0,
            confirmed_death: false,
        };
        s.tick += 21;
        assert!(h.pickup(&s, &w).is_none());
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            w.set(at.offset(x, -1, z), "lava");
        }
        assert!(cage_pickup(&s, &w, drop).is_none());
    }

    #[test]
    fn a_same_deck_blaze_across_lava_needs_a_reversible_flank() {
        let (mut s, mut w) = valley();
        for x in -3..=13 {
            for z in -8..=8 {
                w.set(BlockPos::new(x, 63, z), "nether_bricks");
            }
        }
        w.set(BlockPos::new(3, 63, 0), "lava");
        s.entities.push(EntityInfo {
            kind: "minecraft:blaze".into(),
            id: 34,
            uuid: "hot".into(),
            pos: Vec3::new(8.5, 64., 0.5),
            height: 1.8,
            width: 0.6,
            alive: true,
            hostile: true,
            health: Some(20.),
            ..Default::default()
        });
        assert!(!safe_chase(&s, &w, &s.entities[0]));
        let origin = s.feet();
        let (landing, (_, args)) = Endgame::default()
            .blaze_landing(&s, &w, None)
            .expect("safe flank");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        s.pos = landing.bottom_center();
        assert!(safe_chase(&s, &w, &s.entities[0]));
        assert!(outbound_leg(&s, &w, origin).is_some());
    }

    #[test]
    fn stair_to_live_blaze_rechecks_the_landing_before_fighting() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = valley();
            let at =
                |x: i32, y: i32, z: i32| BlockPos::new(x * dx - z * dz, 64 + y, x * dz + z * dx);
            for x in 6..=13 {
                for z in -3..=5 {
                    w.set(at(x, 3, z), "nether_bricks");
                }
            }
            w.set(at(11, 4, 2), "spawner");
            s.entities.push(EntityInfo {
                kind: "minecraft:blaze".into(),
                id: 21,
                uuid: "active".into(),
                pos: at(10, 4, 0).bottom_center().add(Vec3::new(0., 0.7, 0.)),
                height: 1.8,
                width: 0.6,
                alive: true,
                hostile: true,
                health: Some(20.),
                ..Default::default()
            });
            let mut policy = Endgame::default();
            assert!(sight(&w, s.eye(), s.entities[0].eye(), None));
            assert!(
                policy.blaze_landing(&s, &w, None).is_none(),
                "isolated balcony"
            );
            for x in 1..=5 {
                for z in 2..=4 {
                    for y in 0..x.min(4) {
                        w.set(at(x, y, z), "netherrack");
                    }
                }
            }
            assert!(policy.blaze_landing(&s, &w, Some("active")).is_none());
            let (landing, step) = policy
                .blaze_landing(&s, &w, None)
                .expect("stairs to spawner deck");
            assert_eq!(landing.y, 68);
            assert_eq!(step.0, "baritone.goto");
            for key in [
                "allowParkour",
                "allowBreak",
                "allowPlace",
                "allowWater",
                "allowSprint",
            ] {
                assert_eq!(step.1.b(key), Some(false));
            }
            assert_eq!(policy.acquire(&s, &w, "blaze").unwrap().0, "baritone.goto");
            assert!(policy.hunt.is_none());
            s.pos = landing.bottom_center();
            let (tool, a) = policy.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(a.s("uuid"), Some("active"));
        }
    }

    #[test]
    fn loaded_one_wide_fortress_bridge_needs_shoulders_above_a_drop() {
        let (s, mut w) = valley();
        w.ground = 0;
        for x in 0..=10 {
            w.set(BlockPos::new(x, 63, 0), "nether_bricks");
        }
        let target = BlockPos::new(9, 64, 0);
        assert!(nether_leg(&s, &w, target, false).is_some());
        assert!(outbound_leg(&s, &w, target).is_none());
        for x in 0..=10 {
            for z in [-1, 1] {
                w.set(BlockPos::new(x, 63, z), "nether_bricks");
            }
        }
        assert!(outbound_leg(&s, &w, target).is_some());
    }

    #[test]
    fn new_short_shelf_beats_long_retrace_but_dead_end_can_backtrack() {
        let (s, mut w) = valley();
        w.ground = 0;
        for x in -16..=8 {
            w.set(BlockPos::new(x, 63, 0), "netherrack");
        }
        let mut policy = Endgame {
            last_survey: Some(s.feet()),
            survey_origin: Some(BlockPos::new(-8, 64, 0)),
            ..Default::default()
        };
        policy.visit(s.feet());
        for x in [-16, -12, -8, -4, 0] {
            policy.trail.push_back(BlockPos::new(x, 64, 0));
        }
        let (dest, (_, args)) = policy.surface_leg(&s, &w, None).unwrap();
        assert_eq!(dest, BlockPos::new(8, 64, 0));
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        w.set(BlockPos::new(1, 64, 0), "netherrack");
        w.set(BlockPos::new(1, 65, 0), "netherrack");
        assert!(policy.surface_leg(&s, &w, None).unwrap().0.x < 0);
    }

    #[test]
    fn pearl_survey_can_turn_out_of_the_last_rod_corridor() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = valley();
            w.ground = 0;
            let start = s.feet();
            let at = |x, z| start.offset(dx*x - dz*z, 0, dx*z + dz*x);
            // The exit lies one block off every long survey ray. Its
            // guard walls exclude a diagonal shortcut through the bend.
            for x in -1..=1 { w.set(at(x,0).down(), "netherrack"); }
            for z in 1..=12 { w.set(at(1,z).down(), "netherrack"); }
            for z in [-1,1] {
                w.set(at(0,z), "blackstone");
                w.set(at(0,z).up(), "blackstone");
            }
            let mut policy = Endgame {
                last_survey: Some(start),
                survey_origin: Some(at(-8,0)),
                ..Default::default()
            };
            policy.visit(start);
            assert!(policy.surface_leg(&s,&w,None).is_none());
            let pearls = Json::obj().with("kind","pearls");
            let goal = |j: &Json| BlockPos::new(j.i("x").unwrap() as i32,
                j.i("y").unwrap() as i32,j.i("z").unwrap() as i32);
            let (tool,args)=policy.next(&s,&w,&pearls).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(goal(&args),at(1,0));
            for k in ["allowPlace","allowBreak","allowWater","allowParkour","allowSprint"] {
                assert_eq!(args.b(k),Some(false));
            }
            // A failed dispatch must not pin planning to the same turn.
            let mut short = w.clone();
            for z in 3..=12 { short.set(at(1,z).down(),"air"); }
            let mut failed = Endgame::default();
            assert_eq!(failed.next(&s,&short,&pearls).unwrap().0,"baritone.goto");
            s.tick+=1;
            assert_eq!(failed.next(&s,&short,&pearls).unwrap().0,"game.get_state");
            s.pos=at(1,0).bottom_center();
            s.tick+=12;
            let (tool,args)=policy.next(&s,&w,&pearls).unwrap();
            assert_eq!(tool,"baritone.goto");
            assert_eq!(goal(&args),at(1,8));
        }
    }

    #[test]
    fn short_frontier_only_exempts_the_current_landing() {
        let (s,mut w)=valley();
        let origin=s.feet();
        w.ground=0;
        for x in 0..=4 { w.set(origin.offset(x,-1,0),"netherrack"); }
        let mut policy=Endgame::default();
        policy.visit(origin);
        let target=origin.offset(4,0,0);
        assert_eq!(policy.surface_leg(&s,&w,None).unwrap().0,target);
        policy.trail.push_back(target);
        assert!(policy.surface_leg(&s,&w,None).is_none());
        policy.trail.clear();
        w.set(origin.offset(2,-1,1),"lava");
        assert!(policy.surface_leg(&s,&w,None).is_none());
        w.set(origin.offset(2,-1,1),"air");
        policy.visit(target);
        assert!(policy.surface_leg(&s,&w,None).is_none());
    }

    #[test]
    fn behind_a_railing_retrace_only_to_a_verified_dry_opening() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (s, mut w) = valley();
            let at = |x: i32, z: i32| s.feet().offset(dx * x - dz * z, 0, dx * z + dz * x);
            for i in -14..=14 {
                w.set(at(i, 1), "blackstone");
                if i < 8 {
                    w.set(at(i, -1), "nether_bricks");
                }
            }
            let (p, (_, args)) = alley_exit(&s, &w).unwrap();
            assert_eq!(p, at(8, 0));
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            w.set(at(3, 0).down(), "lava");
            assert!(alley_exit(&s, &w).is_none());
            w.set(at(3, 0).down(), "netherrack");
            for i in 8..=14 {
                w.set(at(i, -1), "nether_bricks");
            }
            assert!(alley_exit(&s, &w).is_none());
        }
    }

    #[test]
    fn blind_corner_reserves_a_check_for_the_open_side_in_all_rotations() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (s, mut w) = valley();
            let at = |x: i32, z: i32| s.feet().offset(dx * x - dz * z, 0, dx * z + dz * x);
            for i in -18..=18 {
                for q in [at(1, i), at(i, 1)] {
                    for y in 0..=6 {
                        w.set(q.offset(0, y, 0), "blackstone");
                    }
                }
            }
            let mut e = Endgame {
                last_survey: Some(s.feet()),
                survey_origin: Some(at(-13, -3)),
                ..Default::default()
            };
            e.visit(s.feet());
            let (dest, (_, a)) = e.surface_leg(&s, &w, None).expect("turn on the open side");
            assert!(dest.x * dx + dest.z * dz <= 0 && dest.z * dx - dest.x * dz <= 0);
            assert!(s.feet().dist_sqr(dest) > 25);
            assert_eq!(a.b("allowBreak"), Some(false));
            assert_eq!(a.b("allowPlace"), Some(false));
        }
    }

    #[test]
    fn failed_survey_releases_the_heading_for_the_next_pass() {
        let (s, mut w) = valley();
        w.ground = 0;
        w.set(s.feet().down(), "netherrack");
        let mut e = Endgame {
            last_survey: Some(s.feet()),
            survey_origin: Some(s.feet().offset(7, 0, 2)),
            ..Default::default()
        };
        assert_eq!(e.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
        assert!(e.last_survey.is_none() && e.survey_origin.is_none());
    }

    #[test]
    fn successful_short_leg_preserves_heading_despite_last_trail_bend() {
        let (s, w) = valley();
        let mut policy = Endgame {
            last_survey: Some(s.feet()),
            survey_origin: Some(BlockPos::new(0, 64, -4)),
            ..Default::default()
        };
        policy.trail.push_back(BlockPos::new(-10, 64, 0));
        assert_eq!(
            policy.surface_leg(&s, &w, None).unwrap().0,
            BlockPos::new(0, 64, 14)
        );
    }

    #[test]
    fn unprotected_survey_avoids_piglins_on_route_and_allows_escape() {
        let (mut s, w) = valley();
        s.entities.push(EntityInfo {
            kind: "minecraft:piglin".into(),
            alive: true,
            hostile: true,
            pos: Vec3::new(7.5, 64., 0.5),
            ..Default::default()
        });
        assert!(outbound_leg(&s, &w, BlockPos::new(14, 64, 0)).is_none());
        assert!(outbound_leg(&s, &w, BlockPos::new(-14, 64, 0)).is_some());
        let (dest, _) = Endgame::default().surface_leg(&s, &w, None).unwrap();
        assert!(dest.x <= 0);
    }

    fn guard(pos: Vec3) -> EntityInfo {
        EntityInfo {
            kind: "minecraft:piglin".into(),
            alive: true,
            hostile: true,
            pos,
            ..Default::default()
        }
    }

    #[test]
    fn moving_patrol_reserves_reaction_room_outside_escape_radius() {
        let (mut s, w) = valley();
        s.entities.push(guard(Vec3::new(0.5, 64., 26.5)));
        let p = BlockPos::new(0, 64, 5);
        assert!(outbound_leg(&s, &w, p).is_some());
        s.entities[0].vel = Vec3::new(0., 0., -0.2);
        assert!(piglin_exposure(&s, p));
        assert!(outbound_leg(&s, &w, p).is_none());
        s.entities[0].vel = Vec3::ZERO;
        assert!(outbound_leg(&s, &w, BlockPos::new(0, 64, 10)).is_none());
    }

    #[test]
    fn patrol_corner_needs_room_to_turn_and_reverse() {
        let (s, mut w) = valley();
        let q = s.feet().offset(6, 0, 0);
        w.ground = 0;
        for dx in -6..=0 {
            w.set(q.offset(dx, -1, 0), "netherrack");
        }
        assert!(!open_turn(&s, &w, q));
        for dz in 1..=2 {
            w.set(q.offset(0, -1, dz), "netherrack");
        }
        assert!(open_turn(&s, &w, q));
        w.set(q.offset(1, 0, 2), "fire");
        assert!(!open_turn(&s, &w, q));
        w.set(q.offset(1, 0, 2), "air");
        w.set(q.offset(-2, -1, 0), "air");
        assert!(!open_turn(&s, &w, q));
    }

    #[test]
    fn fortress_can_turn_sideways_then_advance_around_both_patrol_flanks() {
        for side in [-1, 1] {
            let (mut s, mut w) = valley();
            deck(&mut w);
            s.entities.push(guard(Vec3::new(0.5, 64., 21.5)));
            for z in -20..=20 {
                for y in 64..=67 {
                    w.set(BlockPos::new(-side * 3, y, z), "blackstone");
                }
            }
            let mut policy = Endgame::default();
            let bend = step(&mut policy, &s, &w);
            assert!(side * bend.x >= 9 && !piglin_exposure(&s, bend), "{bend:?}");
            s.pos = bend.bottom_center();
            let onward = step(&mut policy, &s, &w);
            assert!(
                onward.z > bend.z && !piglin_exposure(&s, onward),
                "{bend:?} -> {onward:?}"
            );
        }
    }

    #[test]
    fn sighted_fortress_hint_expires_when_the_deck_disappears() {
        let (mut s, mut w) = valley();
        deck(&mut w);
        let mut policy = Endgame::default();
        let q = step(&mut policy, &s, &w);
        assert!(policy.fortress_hint.is_some());
        s.pos = q.bottom_center();
        assert!(policy.fortress_leg(&s, &GridWorld::flat()).is_none());
        assert!(policy.fortress_hint.is_none());
    }

    fn deck(w: &mut GridWorld) {
        for z in 52..=70 {
            for x in -2..=2 {
                w.set(BlockPos::new(x, 63, z), "nether_bricks");
            }
        }
    }
    fn step(policy: &mut Endgame, s: &Snapshot, w: &GridWorld) -> BlockPos {
        let (tool, a) = policy.fortress_leg(s, w).unwrap();
        assert_eq!(tool, "baritone.goto");
        for k in [
            "allowPlace",
            "allowBreak",
            "allowWater",
            "allowParkour",
            "allowSprint",
        ] {
            assert_eq!(a.b(k), Some(false));
        }
        assert_eq!(a.b("avoidHostiles"), Some(true));
        assert_eq!(a.i("maxFall"), Some(1));
        BlockPos::new(
            a.i("x").unwrap() as i32,
            a.i("y").unwrap() as i32,
            a.i("z").unwrap() as i32,
        )
    }
    #[test]
    fn deck_beyond_local_floor_search_guides_multiple_verified_legs() {
        let (mut s, mut w) = valley();
        deck(&mut w);
        let mut policy = Endgame::default();
        for _ in 0..3 {
            let q = step(&mut policy, &s, &w);
            assert!(q.z - s.feet().z >= 13 && q.x.abs() <= 2, "{q:?}");
            assert_eq!(policy.last_survey, Some(q));
            assert_eq!(policy.visited.back(), Some(&q));
            s.pos = q.bottom_center();
        }
    }
    #[test]
    fn acquire_uses_distant_deck_before_arbitrary_scouting_and_retraces_to_portal() {
        let (mut s, mut w) = valley();
        deck(&mut w);
        let portal = BlockPos::new(-2, 64, 0);
        for y in 0..3 {
            w.set(portal.offset(0, y, 0), "nether_portal");
        }
        let mut policy = Endgame::default();
        policy.observe(&s, &w);
        let (_, a) = policy.acquire(&s, &w, "blaze").unwrap();
        assert!(a.i("z").unwrap() >= 13);
        for z in (4..=48).step_by(4) {
            s.pos = BlockPos::new(0, 64, z).bottom_center();
            s.tick += 20;
            policy.observe(&s, &w);
        }
        for _ in 0..6 {
            let (_, a) = policy.return_home(&s, &w).unwrap();
            let q = BlockPos::new(
                a.i("x").unwrap() as i32,
                a.i("y").unwrap() as i32,
                a.i("z").unwrap() as i32,
            );
            assert!(q.dist_sqr(portal) < s.feet().dist_sqr(portal));
            if q == portal {
                return;
            }
            s.pos = q.bottom_center();
        }
        panic!("missed original portal");
    }

    #[test]
    fn elevated_diagonal_bridge_is_a_bearing_not_a_climb_order() {
        let (s, mut w) = valley();
        for x in 40..=48 {
            for z in -45..=-40 {
                w.set(BlockPos::new(x, 76, z), "nether_bricks");
            }
        }
        let q = step(&mut Endgame::default(), &s, &w);
        assert!(q.x >= 9 && q.z <= -9 && q.y == 64, "{q:?}");
    }
    #[test]
    fn occluded_unloaded_or_isolated_brick_is_not_evidence() {
        let (s, mut w) = valley();
        w.set(BlockPos::new(0, 63, 52), "nether_bricks");
        assert!(landmarks(&s, &w, 0).is_empty());
        deck(&mut w);
        w.limit = 48;
        assert!(landmarks(&s, &w, 0).is_empty());
        w.limit = 100;
        for x in -5..=5 {
            for y in 64..=68 {
                w.set(BlockPos::new(x, y, 20), "netherrack");
            }
        }
        assert!(landmarks(&s, &w, 0).is_empty());
    }
    #[test]
    fn resumed_expedition_prefers_a_fresh_turn_but_keeps_its_only_exit() {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w) = valley();
            let f = s.feet();
            let at = |x, z| f.offset(x * dx - z * dz, 0, x * dz + z * dx);
            w.ground = 0;
            for k in 0..=14 {
                w.set(at(k, 0).down(), "netherrack");
                w.set(at(0, k).down(), "netherrack");
            }
            let mut policy = Endgame {
                last_survey: Some(f),
                survey_origin: Some(at(-12, 0)),
                ..Default::default()
            };
            policy.observe(&s, &w);
            assert_eq!(policy.surface_leg(&s, &w, None).unwrap().0, at(14, 0));
            // No gate observed after the initial scan. A prior valley is useful
            // for exploration without claiming to know how to return home.
            for x in [6, 12, 6, 0] {
                s.pos = at(x, 0).bottom_center();
                s.tick += 80;
                policy.observe(&s, &w);
            }
            assert!(policy.return_portal.is_none());
            assert!(!policy.trail.contains(&at(12, 0)));
            assert_eq!(policy.surface_leg(&s, &w, None).unwrap().0, at(0, 14));
            assert_eq!(
                policy.surface_leg(&s, &w, Some(at(14, 0))).unwrap().0,
                at(14, 0)
            );
            for k in 1..=14 {
                w.set(at(0, k).down(), "air");
            }
            assert_eq!(policy.surface_leg(&s, &w, None).unwrap().0, at(14, 0));
        }
    }

    #[test]
    fn coverage_needs_a_real_landing_and_preserves_other_levels() {
        let (mut s, w) = valley();
        let mut memory = Coverage::default();
        let f = s.feet();
        s.on_ground = false;
        memory.record(&s, &w);
        assert!(memory.samples.is_empty());
        s.on_ground = true;
        for k in 0..300 {
            s.pos = f.offset(6 * k, 0, 0).bottom_center();
            memory.record(&s, &w);
        }
        assert_eq!(memory.samples.len(), 256);
        assert!(memory.covered(f, s.feet()));
        assert!(!memory.covered(f, s.feet().offset(0, 5, 0)));
        assert!(!memory.covered(s.feet(), f));
    }

    #[test]
    fn valley_and_high_shelf_discover_the_same_distant_visible_bridge() {
        for (height, dy) in [(40, 26), (90, -24)] {
            let (mut s, mut w) = valley();
            s.pos = BlockPos::new(0, height, 0).bottom_center();
            w.ground = 0;
            for z in 0..=20 {
                for x in -10..=10 {
                    // From the upper shelf the player sees down a ravine
                    // and can walk either bank, never across the gap.
                    if dy < 0 && z >= 2 && (-1..=1).contains(&x) {
                        continue;
                    }
                    w.set(BlockPos::new(x, height - 1, z), "netherrack");
                }
            }
            for z in 52..=56 {
                for x in -2..=2 {
                    w.set(BlockPos::new(x, height + dy, z), "nether_bricks");
                }
            }
            let dest = step(&mut Endgame::default(), &s, &w);
            assert!(dest.z >= 13 && dest.y == height);
            for x in -4..=4 {
                for y in height - 26..=height + 28 {
                    w.set(BlockPos::new(x, y, 24), "blackstone");
                }
            }
            assert!(landmarks(&s, &w, 0).is_empty());
        }
    }

    #[test]
    fn narrow_connected_wall_between_rings_requires_a_new_sighting() {
        let (s, mut w) = valley();
        for x in -1..=1 {
            w.set(BlockPos::new(x, 65, 53), "nether_bricks");
        }
        assert!(landmarks(&s, &w, 0).is_empty());
        assert!(!landmarks(&s, &w, 16).is_empty());
        w.set(BlockPos::new(0, 65, 25), "blackstone");
        assert!(landmarks(&s, &w, 16).is_empty());
    }

    #[test]
    fn empty_horizon_uses_a_fixed_number_of_probes() {
        use std::cell::Cell;
        struct Empty(Cell<usize>);
        impl BlockView for Empty {
            fn block(&self, _: BlockPos) -> Option<crate::blocks::BlockInfo> {
                self.0.set(self.0.get() + 1);
                None
            }
        }
        let (s, _) = valley();
        for phase in [0, 2, 4, 8, 15, u32::MAX] {
            let w = Empty(Cell::new(0));
            assert!(landmarks(&s, &w, phase).is_empty());
            assert!(w.0.get() <= 16 * 40 * 9 + 1);
        }
    }

    #[test]
    fn thin_span_between_scan_heights_is_discovered_on_a_later_sweep() {
        let (s, mut w) = valley();
        for x in -2..=2 {
            for z in 52..=64 {
                w.set(BlockPos::new(x, 70, z), "nether_bricks");
            }
        }
        assert!(landmarks(&s, &w, 0).is_empty());
        let mut policy = Endgame {
            nether_bearing: 2,
            ..Default::default()
        };
        let q = step(&mut policy, &s, &w);
        assert!(q.z >= 13 && q.y == 64, "{q:?}");
    }

    #[test]
    fn route_skirts_a_threat_even_when_the_direct_arrival_is_clear() {
        let (mut s, mut w) = valley();
        deck(&mut w);
        let straight = BlockPos::new(0, 64, 16);
        s.entities.push(EntityInfo {
            kind: "minecraft:wither_skeleton".into(),
            alive: true,
            hostile: true,
            pos: Vec3::new(0.5, 64., 8.5),
            ..Default::default()
        });
        assert!(s.entities[0].pos.distance_sqr(straight.center()) >= 64.);
        assert!(exposed(&s, straight));
        let q = step(&mut Endgame::default(), &s, &w);
        assert!(!exposed(&s, q) && q.z > 0 && q.x.abs() >= 5, "{q:?}");
        s.entities[0].alive = false;
        assert!(!exposed(&s, straight));
        s.on_fire = true;
        assert!(Endgame::default().fortress_leg(&s, &w).is_none());
    }

    #[test]
    fn lava_shelf_blocks_all_bearings() {
        let (s, mut w) = valley();
        deck(&mut w);
        for x in -1..=1 {
            for z in -1..=1 {
                if (x, z) != (0, 0) {
                    w.set(BlockPos::new(x, 63, z), "lava");
                }
            }
        }
        assert!(Endgame::default().fortress_leg(&s, &w).is_none());
    }
    #[test]
    fn distant_mob_is_only_a_bearing_and_unsafe_arrivals_are_skipped() {
        let (mut s, w) = valley();
        s.entities.push(EntityInfo {
            kind: "minecraft:blaze".into(),
            alive: true,
            hostile: true,
            height: 1.8,
            width: 0.6,
            pos: Vec3::new(-59.5, 65., 0.5),
            ..Default::default()
        });
        let mut policy = Endgame::default();
        assert!(step(&mut policy, &s, &w).x <= -14);
        assert!(policy.hunt.is_none());
        s.entities[0].custom_named = true;
        assert!(policy.fortress_leg(&s, &w).is_none());
        s.entities[0].custom_named = false;
        s.health = 5.;
        assert!(policy.fortress_leg(&s, &w).is_none());
    }
}
