//! Empty-handed ocean departure and short supply crossings to observed banks.
//! A prefix with no visible bank is a probe, never a promised landing.
//! Every outward edge has a dry or open-water reverse and a finite budget.
use super::{BlockPos, BlockView, Controls, Json, Snapshot, shore};
use crate::blocks::Fluid;
use std::collections::VecDeque;

const HEADINGS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];
const FAN: usize = 32;
const LIMIT: usize = 96;
const TRIPS: usize = 3;
#[derive(Default)]
pub(super) struct Island {
    failed: Vec<(BlockPos, usize)>,
    next: u64,
    route: Vec<BlockPos>,
    index: usize,
    heading: usize,
    landed: bool,
    returning: bool,
    progress: u64,
    deadline: u64,
    status: &'static str,
}

fn solo(s: &Snapshot) -> bool {
    s.in_world
        && s.integrated
        && !s.creative
        && !s.dead
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        && !s.screen_open
        && s.menu.is_none()
        && !s.gliding
        && !s.in_lava
        && !s.on_fire
        && s.vehicle.is_none()
        && s.vehicle_id.is_none()
        && !s.using_item
        && s.max_air > 0
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

fn unsafe_near(s: &Snapshot, p: BlockPos) -> bool {
    s.entities.iter().any(|e| {
        e.alive
            && (e.fuse_lit
                || e.targeting_me
                || e.hostile
                || matches!(
                    e.short_kind(),
                    "drowned" | "guardian" | "elder_guardian" | "pufferfish" | "polar_bear"
                ))
            && e.pos.distance_sqr(p.center())
                < if e.short_kind() == "pufferfish" {
                    36.
                } else {
                    256.
                }
    })
}

fn water(w: &dyn BlockView, p: BlockPos) -> bool {
    // Floating kelp and seagrass are passable. Waterlogged slabs, bubbles,
    // flowing lips, magma, ice ceilings and unloaded cells are not.
    let source = |b: &crate::blocks::BlockInfo| {
        matches!(
            b.id.as_str(),
            "water" | "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass"
        ) && matches!(b.fluid, Fluid::Water { source: true, .. })
            && b.passable()
            && !b.dangerous
    };
    w.block(p.down()).is_some_and(|b| source(&b))
        && [p, p.up()]
            .into_iter()
            .all(|q| w.block(q).is_some_and(|b| b.is_air()))
        && w.block(p.down().down())
            .is_some_and(|b| source(&b) || b.full() && b.standable() && b.fluid == Fluid::None)
}

fn edge(s: &Snapshot, w: &dyn BlockView, a: BlockPos, b: BlockPos) -> bool {
    if unsafe_near(s, b) || !(shore::landing(s, w, b) || water(w, b)) {
        return false;
    }
    if a.y != b.y {
        // One natural dry stair down to the beach, never a drop into
        // water off a high lip. Keep the standing jump back clear.
        let lower = if a.y < b.y { a } else { b };
        return (a.y - b.y).abs() == 1
            && (a.x == b.x || a.z == b.z)
            && shore::landing(s, w, a)
            && shore::landing(s, w, b)
            && w.block(lower.up().up()).is_some_and(|b| b.is_air());
    }
    // Both shoulders are swept when two grid planes are crossed together.
    a.x == b.x
        || a.z == b.z
        || [BlockPos::new(a.x, b.y, b.z), BlockPos::new(b.x, b.y, a.z)]
            .into_iter()
            .all(|p| water(w, p) || shore::landing(s, w, p))
}

struct Ray {
    path: Vec<BlockPos>,
    dry: bool,
    score: i32,
    heading: usize,
}

fn ray(
    s: &Snapshot,
    w: &dyn BlockView,
    start: BlockPos,
    heading: usize,
    launch: bool,
    budget: usize,
) -> Option<Ray> {
    let (x, z) = HEADINGS[heading];
    let mut end = start;
    let mut path = Vec::new();
    let mut wet = 0;
    let mut coast = 0;
    for _ in 0..budget.min(FAN) {
        let mut p = end.offset(x, 0, z);
        if !edge(s, w, end, p) {
            if launch && wet == 0 && p.y == start.y && edge(s, w, end, p.down()) {
                p = p.down();
            } else {
                return None;
            }
        }
        if water(w, p) {
            wet += 1;
        } else if wet == 0 && launch {
            coast += 1;
            if coast > 4 {
                return None;
            }
        } else {
            if launch && wet < 6 {
                return None;
            }
            // Avoid beaching on single pillars. A natural landing needs
            // two further connected dry treads and stable headroom.
            let mut q = p;
            let mut green = false;
            for _ in 0..2 {
                green |= w.block(q.down()).is_some_and(|b| {
                    matches!(
                        b.id.as_str(),
                        "grass_block" | "podzol" | "dirt" | "moss_block"
                    )
                });
                let next = q.offset(x, 0, z);
                q = [next, next.up()]
                    .into_iter()
                    .find(|&q| shore::landing(s, w, q) && !unsafe_near(s, q))?;
            }
            path.push(p);
            return Some(Ray {
                path,
                dry: true,
                score: 200 + if green { 80 } else { 0 } - wet,
                heading,
            });
        }
        path.push(p);
        end = p;
    }
    (wet >= 24).then_some(Ray {
        path,
        dry: false,
        score: wet,
        heading,
    })
}

impl Island {
    pub(super) fn report(&self) -> Json {
        Json::obj()
            .with("decision", self.status)
            .with("attempts", self.failed.len())
            .with("steps", self.index)
            .with("length", self.route.len())
            .with("heading", self.heading)
            .with("returning", self.returning)
            .with("bankVisible", self.landed)
    }

    fn ready(&self, s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<()> {
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("explore") == Some(false)
            || stage.b("allowWater") == Some(false)
            || !solo(s)
            || !s.on_ground
            || s.in_water
            || s.eye_in_water
            || s.air < s.max_air
            || s.health < 16.
            || s.food < 12
            || s.hurt_time != 0
            || s.damage_taken > 0.
            || !(62..=66).contains(&s.feet().y)
            || self.failed.len() >= TRIPS
            || s.tick < self.next
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.short_kind().ends_with("_boat") || e.short_kind().ends_with("_raft"))
                    && e.pos.distance_sqr(s.pos) < 144.
            })
            || unsafe_near(s, s.feet())
            || !shore::landing(s, w, s.feet())
        {
            return None;
        }
        Some(())
    }

    // A supplied survey can be trapped on a spit too small to establish
    // long-range history. Never launch an open-water probe with this kit.
    // Follow at most four dry steps along the spit to a perpendicular lane.
    pub(super) fn supply_exit(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<BlockPos> {
        if !s.inventory.iter().flatten().any(|item| item.count > 0) {
            return None;
        }
        self.ready(s, w, stage)?;
        let f = s.feet();
        self.next = s.tick + 40;
        let mut best: Option<Ray> = None;
        for heading in [0, 2, 4, 6] {
            let (x, z) = HEADINGS[heading];
            for sign in [-1, 1] {
                let mut approach = Vec::new();
                let mut at = f;
                for n in 0..=4 {
                    if n > 0 {
                        at = at.offset(-sign * z, 0, sign * x);
                        if !shore::landing(s, w, at) || unsafe_near(s, at) {
                            break;
                        }
                        approach.push(at);
                    } else if sign == 1 {
                        continue;
                    }
                    // Require water on both sides of the narrow strip.
                    if !(1..=2).any(|d| water(w, at.offset(-d * x, 0, -d * z))) {
                        continue;
                    }
                    let lip = at.offset(x, 0, z);
                    let mut path = approach.clone();
                    if shore::landing(s, w, lip) && !unsafe_near(s, lip) {
                        path.push(lip);
                    }
                    let start = path.last().copied().unwrap_or(f);
                    for i in 1..=17 {
                        let q = start.offset(i * x, 0, i * z);
                        if unsafe_near(s, q) {
                            break;
                        }
                        if water(w, q) {
                            path.push(q);
                            continue;
                        }
                        // Three connected dry treads with an exposed soil
                        // landing, never a lone gravel pillar or the old spit.
                        if i >= 4
                            && self.failed.iter().all(|&(p, _)| q.dist_sqr(p) >= 25)
                            && w.block(q.down()).is_some_and(|b| {
                                matches!(
                                    b.id.as_str(),
                                    "grass_block" | "dirt" | "podzol" | "moss_block"
                                )
                            })
                            && (0..3).all(|d| {
                                let p = q.offset(x * d, 0, z * d);
                                shore::landing(s, w, p) && !unsafe_near(s, p)
                            })
                        {
                            path.push(q);
                            let score = -(path.len() as i32 + i);
                            if best.as_ref().is_none_or(|r| score > r.score) {
                                best = Some(Ray {
                                    path,
                                    dry: true,
                                    score,
                                    heading,
                                });
                            }
                        }
                        break;
                    }
                }
            }
        }
        let target = self.depart(s, best?)?;
        self.status = "supply_crossing";
        Some(target)
    }

    // The boat scout saw this meadow on this tick but exhausted its local
    // supply attempts. Check a complete reversible lane to the beach before
    // committing equipment to the water. Never extend into unknown chunks.
    pub(super) fn forage_exit(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        meadow: BlockPos,
    ) -> Option<BlockPos> {
        self.ready(s, w, stage)?;
        let f = s.feet();
        if f.dist_sqr(meadow) > 64 * 64
            || !w
                .block(meadow.down())
                .is_some_and(|b| b.id == "grass_block")
            || !shore::landing(s, w, meadow)
            || unsafe_near(s, meadow)
        {
            return None;
        }
        let (dx, dz) = (meadow.x - f.x, meadow.z - f.z);
        let steps = dx.abs().max(dz.abs());
        let heading = (((dz as f64).atan2(dx as f64) / std::f64::consts::FRAC_PI_4).round() as i32)
            .rem_euclid(8) as usize;
        if self
            .failed
            .iter()
            .any(|&(p, h)| h == heading && p.dist_sqr(f) < 32 * 32)
        {
            return None;
        }
        let mut path = Vec::new();
        let mut wet = 0;
        let mut at = f;
        let mut lip = None;
        for i in 1..=steps {
            let offset = |d: i32| (d as f64 * i as f64 / steps as f64).round() as i32;
            let mut q = BlockPos::new(f.x + offset(dx), at.y, f.z + offset(dz));
            if !edge(s, w, at, q) {
                // One dry tread down to the water, or up past the landing.
                if wet == 0 && at.y == f.y && edge(s, w, at, q.down()) {
                    q = q.down();
                } else if lip.is_some() && edge(s, w, at, q.up()) {
                    q = q.up();
                } else {
                    return None;
                }
            }
            if water(w, q) {
                if lip.is_some() {
                    return None;
                }
                wet += 1;
            } else if wet == 0 {
                if i > 4 {
                    return None;
                }
            } else if lip.is_none() {
                if wet < 6 {
                    return None;
                }
                lip = Some(q);
            }
            if lip.is_none() || lip == Some(q) {
                path.push(q);
            }
            at = q;
        }
        let end = lip?;
        if at != meadow
            || !HEADINGS.iter().any(|&(x, z)| {
                x * dx + z * dz > 0
                    && (1..=2).all(|n| {
                        let q = meadow.offset(x * n, 0, z * n);
                        shore::landing(s, w, q) && edge(s, w, q.offset(-x, 0, -z), q)
                    })
            })
        {
            return None;
        }
        let to = self.depart(
            s,
            Ray {
                path,
                dry: true,
                score: 0,
                heading,
            },
        )?;
        debug_assert_eq!(end, to);
        self.status = "supply_crossing";
        Some(to)
    }

    pub(super) fn start(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
        past: &VecDeque<(BlockPos, u64)>,
    ) -> Option<BlockPos> {
        if s.inventory.iter().flatten().any(|it| it.count > 0) {
            return None;
        }
        self.ready(s, w, stage)?;
        let mut history = Vec::new();
        for &(p, tick) in past.iter().rev().take(16) {
            if s.tick.checked_sub(tick).is_some_and(|n| n < 600)
                && !history.iter().any(|&(q, _)| p.dist_sqr(q) < 9)
            {
                history.push((p, tick));
            }
        }
        if history.len() < 5
            || !history
                .iter()
                .any(|&(p, t)| s.tick - t >= 160 && p.dist_sqr(s.feet()) >= 18 * 18)
        {
            return None;
        }
        self.next = s.tick + 60;
        self.status = "no_departure";
        let f = s.feet();
        let mut best = None;
        for h in 0..8 {
            if self.failed.iter().any(|&(p, old)| {
                p.dist_sqr(f) < 64 * 64 && (old == h || (old + 1) % 8 == h || (old + 7) % 8 == h)
            }) {
                continue;
            }
            let Some(mut r) = ray(s, w, f, h, true, LIMIT) else {
                continue;
            };
            let end = *r.path.last()?;
            if history.iter().any(|&(p, _)| p.dist_sqr(end) < 144) {
                continue;
            }
            // Favor the side facing away from the walked coastline.
            r.score += history
                .iter()
                .filter(|(p, _)| p.dist_sqr(end) > p.dist_sqr(f) + end.dist_sqr(f))
                .count() as i32;
            if best.as_ref().is_none_or(|b: &Ray| b.score < r.score) {
                best = Some(r);
            }
        }
        self.depart(s, best?)
    }

    fn depart(&mut self, s: &Snapshot, r: Ray) -> Option<BlockPos> {
        let f = s.feet();
        self.failed.push((f, r.heading));
        self.heading = r.heading;
        self.route = vec![f];
        self.route.extend(r.path);
        self.index = 0;
        self.landed = r.dry;
        self.returning = false;
        self.progress = s.tick;
        self.deadline = s.tick + 1800;
        self.next = s.tick + 1200;
        self.status = "depart";
        self.route.last().copied()
    }

    fn finish(&mut self, reason: &'static str) -> Option<Controls> {
        self.status = reason;
        self.route.clear();
        self.index = 0;
        None
    }

    fn turn(&mut self, s: &Snapshot, reason: &'static str) -> bool {
        if self.returning || self.index == 0 {
            return false;
        }
        self.route.truncate(self.index + 1);
        self.route.reverse();
        self.index = 0;
        self.landed = true;
        self.returning = true;
        self.progress = s.tick;
        self.deadline = s.tick + 1800;
        self.status = reason;
        true
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let end = *self.route.last()?;
        if !solo(s)
            || (s.pos.y - end.y as f64).abs() > 2.
            || s.tick < self.progress
            || s.hurt_time != 0
            || s.damage_taken > 0.
            || s.health < 12.
        {
            return self.finish("survival");
        }
        if s.on_ground && !s.in_water && s.feet() == end && self.landed && shore::landing(s, w, end)
        {
            return self.finish(if self.returning { "returned" } else { "landed" });
        }
        if s.eye_in_water || s.air < s.max_air * 3 / 4 {
            if s.tick.saturating_sub(self.progress) > 40 {
                return self.finish("breath");
            }
            return Some(Controls {
                active: true,
                jump: true,
                pitch: Some(-12.),
                ..Controls::idle()
            });
        }
        if s.tick >= self.deadline || s.tick - self.progress > 50 || s.food < 9 || s.health < 16. {
            if self.returning && (s.tick >= self.deadline || s.tick - self.progress > 50) {
                return self.finish("stalled");
            }
            if !self.returning && !self.turn(s, "recall") {
                return self.finish("abort");
            }
        }
        let here = self.route[self.index];
        if here.bottom_center().sub(s.pos).horizontal_length() > 1.85 {
            return self.finish("drift");
        }
        if let Some(&next) = self.route.get(self.index + 1)
            && next.bottom_center().sub(s.pos).horizontal_length() < 0.55
        {
            self.index += 1;
            self.progress = s.tick;
        }
        let from = self.route[self.index];
        if !self.landed && self.index + 2 >= self.route.len() {
            // Probe the new horizon only at a handoff. A diagonal bank
            // beats continuing straight. Never leave the observed trail
            // without a checked connection for the return swim.
            let left = LIMIT - self.index;
            let best = [self.heading, (self.heading + 1) % 8, (self.heading + 7) % 8]
                .into_iter()
                .filter_map(|h| ray(s, w, from, h, false, left))
                .filter(|r| r.dry || r.heading == self.heading)
                .max_by_key(|r| r.score);
            if let Some(r) = best {
                self.route.truncate(self.index + 1);
                self.route.extend(r.path);
                self.landed = r.dry;
                self.heading = r.heading;
                self.status = if self.landed { "approach" } else { "extend" };
            } else if !self.turn(s, "no_bank") {
                return self.finish("no_bank");
            }
        }
        let next = *self.route.get(self.index + 1).unwrap_or(&from);
        if (self.status == "supply_crossing" && (!shore::landing(s, w, end) || unsafe_near(s, end)))
            || !edge(s, w, from, next)
            || (next == *self.route.last()? && self.landed && !shore::landing(s, w, next))
        {
            if !self.turn(s, "blocked") {
                return self.finish("blocked");
            }
            return self.tick(s, w);
        }
        let delta = next.bottom_center().sub(s.pos);
        Some(Controls {
            active: true,
            yaw: Some(crate::geom::yaw_of(delta)),
            pitch: Some(0.),
            forward: if delta.horizontal_length() > 0.15 {
                1.
            } else {
                0.
            },
            jump: s.in_water || next.y > s.feet().y && s.on_ground,
            ..Controls::idle()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };

    fn coast(h: usize, width: i32) -> (Snapshot, GridWorld, Json, VecDeque<(BlockPos, u64)>) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.tick = 800;
        let mut w = sim.world;
        let f = s.feet();
        let (x, z) = HEADINGS[h];
        let history = (0..6)
            .map(|i| (f.offset(-i * x * 5, 0, -i * z * 5), s.tick - i as u64 * 55))
            .collect();
        for i in 1..=width {
            let p = f.offset(i * x, -1, i * z);
            w.set(p, if i % 3 == 0 { "kelp" } else { "water" });
            w.set(p.down(), "water");
            if x * z != 0 {
                for q in [p.offset(-x, 0, 0), p.offset(0, 0, -z)] {
                    w.set(q, "water");
                }
            }
        }
        for i in width + 1..=width + 3 {
            w.set(f.offset(i * x, -1, i * z), "grass_block");
        }
        let stage = Json::obj().with("goal", "credits").with("freshWorld", true);
        (s, w, stage, history)
    }

    fn swim_to(s: &mut Snapshot, pos: BlockPos) {
        s.tick += 8;
        s.in_water = true;
        s.on_ground = false;
        s.pos = pos.bottom_center().add(Vec3::new(0., -0.85, 0.));
    }

    #[test]
    fn stranded_forage_requires_a_checked_swim_and_recalls_on_changed_landing() {
        for h in 0..8 {
            let (mut s, mut w, stage, _) = coast(h, 40);
            s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
            let (x, z) = HEADINGS[h];
            let f = s.feet();
            let end = f.offset(41 * x, 0, 41 * z);
            let mut island = Island::default();
            assert_eq!(island.forage_exit(&s, &w, &stage, end), Some(end));
            assert!(island.landed);
            assert_eq!(island.route.len(), 42);
            swim_to(&mut s, f.offset(x, 0, z));
            assert!(island.tick(&s, &w).unwrap().jump);
            w.set(end.down(), "magma_block");
            swim_to(&mut s, f.offset(2 * x, 0, 2 * z));
            assert!(island.tick(&s, &w).unwrap().jump);
            assert!(island.returning);
            assert_eq!(island.route.last(), Some(&f));
        }
    }

    #[test]
    fn stranded_forage_rejects_blind_or_unpermitted_routes() {
        let (mut s, mut w, stage, _) = coast(0, 48);
        let f = s.feet();
        let end = f.offset(49, 0, 0);
        let probe = |s: &Snapshot, w: &GridWorld, stage: &Json| {
            Island::default().forage_exit(s, w, stage, end)
        };
        assert_eq!(
            probe(&s, &w, &stage.clone().with("allowWater", false)),
            None
        );
        w.set(f.offset(17, 0, 0), "stone");
        assert_eq!(probe(&s, &w, &stage), None);
        w.set(f.offset(17, 0, 0), "air");
        w.set(f.offset(27, -1, 0), "bubble_column");
        assert_eq!(probe(&s, &w, &stage), None);
        w.set(f.offset(27, -1, 0), "water");
        s.entities.push(EntityInfo {
            alive: true,
            kind: "minecraft:guardian".into(),
            pos: f.offset(27, 0, 0).center(),
            ..Default::default()
        });
        assert_eq!(probe(&s, &w, &stage), None);
        s.entities.clear();
        assert_eq!(probe(&s, &w, &stage), Some(end));
    }

    #[test]
    fn equipped_survey_turns_on_a_spit_and_crosses_only_to_confirmed_turf() {
        for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let (mut s, _, stage, _) = coast(0, 0);
            let mut w = GridWorld::flat();
            s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
            s.inventory[1] = Some(Item::new("lava_bucket", 1));
            let f = s.feet();
            let p = |i, j| f.offset(i * x + j * z, 0, i * z - j * x);
            // Rotated narrow island. Walk four along the spine before a
            // five-source gap and a grassy bank with stable onward footing.
            for i in -2..=10 {
                for j in -1..=6 {
                    let floor = match (i, j) {
                        (0, 0..=2) | (-2..=-1, 0) | (7..=9, 4..=6) => "grass_block",
                        (0, 3..=6) | (1, 3..=5) => "sand",
                        _ => "water",
                    };
                    w.set(p(i, j).down(), floor);
                    w.set(
                        p(i, j).down().down(),
                        if floor == "sand" { "sand" } else { "dirt" },
                    );
                }
            }
            for i in 3..=5 {
                w.set(p(i, 4).down().down(), "water");
            }
            let end = p(7, 4);
            for (cell, id) in [
                (p(4, 4).down(), "water[level=4]"),
                (p(4, 4).down().down(), "magma_block"),
                (p(4, 4).up(), "stone"),
                (p(9, 4).down(), "water"),
            ] {
                let mut bad = w.clone();
                bad.set(cell, id);
                assert!(
                    Island::default().supply_exit(&s, &bad, &stage).is_none(),
                    "{id}"
                );
            }
            assert!(
                Island::default()
                    .supply_exit(&s, &w, &stage.clone().with("allowWater", false))
                    .is_none()
            );
            let mut pilot = Island::default();
            assert_eq!(pilot.supply_exit(&s, &w, &stage), Some(end));
            assert!(pilot.landed && pilot.route.len() == 12);
            for &q in &pilot.route.clone()[1..11] {
                if water(&w, q) {
                    swim_to(&mut s, q);
                } else {
                    s.pos = q.bottom_center();
                    s.tick += 5;
                }
                let input = pilot.tick(&s, &w).unwrap();
                assert!(input.forward > 0. && !input.use_click && !input.attack_click);
            }
            w.set(end.down(), "water");
            assert!(pilot.tick(&s, &w).is_some());
            assert!(pilot.returning);
            assert_eq!(pilot.route.last(), Some(&f));
        }
    }

    #[test]
    fn every_heading_reaches_verified_land_without_sprint_or_edits() {
        for h in 0..8 {
            let (mut s, w, stage, hist) = coast(h, 16);
            let mut pilot = Island::default();
            let f = s.feet();
            let (x, z) = HEADINGS[h];
            let end = pilot.start(&s, &w, &stage, &hist).unwrap();
            assert_eq!(end, f.offset(x * 17, 0, z * 17));
            assert!(pilot.landed);
            for i in 0..=16 {
                if i > 0 {
                    swim_to(&mut s, f.offset(i * x, 0, i * z));
                }
                let c = pilot.tick(&s, &w).unwrap();
                assert!(c.forward > 0. && !c.sprint && !c.use_click && !c.attack_click);
                assert_eq!(c.jump, i > 0);
            }
            s.pos = end.bottom_center();
            s.on_ground = true;
            s.in_water = false;
            assert!(pilot.tick(&s, &w).is_none());
            assert_eq!(pilot.status, "landed");
        }
    }

    #[test]
    fn raised_beach_requires_a_real_dry_tread_back() {
        let (mut s, mut w, stage, hist) = coast(0, 20);
        let f = s.feet();
        w.set(f, "sand");
        s.pos = f.up().bottom_center();
        assert!(Island::default().start(&s, &w, &stage, &hist).is_none());
        w.set(f.offset(1, -1, 0), "stone");
        assert!(Island::default().start(&s, &w, &stage, &hist).is_some());
        w.set(f.offset(1, 2, 0), "stone");
        assert!(Island::default().start(&s, &w, &stage, &hist).is_none());
    }

    #[test]
    fn probes_reveal_beyond_initial_horizon_and_recall_in_open_water() {
        for width in [49, 180] {
            let (mut s, mut w, stage, hist) = coast(0, width);
            let f = s.feet();
            // Open sea on the flanks as well. A one-block-wide strip
            // would correctly let the swimmer step sideways onto land.
            for x in 20..=width {
                for z in -33..=33 {
                    w.set(f.offset(x, -1, z), "water");
                }
            }
            let mut pilot = Island::default();
            assert_eq!(
                pilot.start(&s, &w, &stage, &hist),
                Some(f.offset(FAN as i32, 0, 0))
            );
            assert!(!pilot.landed);
            for i in 1..=LIMIT as i32 {
                swim_to(&mut s, f.offset(i, 0, 0));
                let c = pilot.tick(&s, &w).unwrap();
                assert!(c.jump && !c.sprint);
                if pilot.landed {
                    break;
                }
            }
            if width == 49 {
                assert!(!pilot.returning);
                assert_eq!(pilot.route.last().copied(), Some(f.offset(50, 0, 0)));
            } else {
                assert!(pilot.returning);
                assert_eq!(pilot.route.last().copied(), Some(f));
                assert!(pilot.route.len() <= LIMIT + 1);
            }
        }
    }

    #[test]
    fn draws_breath_then_retraces_when_route_changes() {
        for hazard in ["magma_block", "stone", "drowned", "flow", "hunger"] {
            let (mut s, mut w, stage, hist) = coast(0, 30);
            let f = s.feet();
            let mut pilot = Island::default();
            pilot.start(&s, &w, &stage, &hist).unwrap();
            for i in 1..=5 {
                swim_to(&mut s, f.offset(i, 0, 0));
                assert!(pilot.tick(&s, &w).is_some());
            }
            s.eye_in_water = true;
            s.air = 30;
            let breath = pilot.tick(&s, &w).unwrap();
            assert!(breath.jump && breath.forward == 0. && !breath.sprint);
            s.eye_in_water = false;
            s.air = s.max_air;
            match hazard {
                "drowned" => s.entities.push(EntityInfo {
                    kind: "drowned".into(),
                    alive: true,
                    pos: f.offset(21, 0, 0).center(),
                    ..Default::default()
                }),
                "magma_block" => w.set(f.offset(6, -2, 0), hazard),
                "flow" => w.set(f.offset(6, -1, 0), "water[level=4]"),
                "hunger" => s.food = 8,
                _ => w.set(f.offset(6, 1, 0), hazard),
            }
            let back = pilot.tick(&s, &w).unwrap();
            assert!(
                pilot.returning && back.forward > 0. && !back.sprint,
                "{hazard}"
            );
            assert_eq!(pilot.route.last().copied(), Some(f));
        }
    }

    #[test]
    fn refuses_unproven_or_repeated_departures() {
        for fault in [
            "short", "owned", "nearby", "air", "blocked", "hidden", "disabled", "solo", "same",
        ] {
            let (mut s, mut w, mut stage, mut hist) = coast(1, 30);
            let mut pilot = Island::default();
            match fault {
                "short" => hist.truncate(4),
                "owned" => s.inventory[0] = Some(Item::new("oak_boat", 1)),
                "nearby" => s.entities.push(EntityInfo {
                    alive: true,
                    kind: "oak_boat".into(),
                    pos: s.pos,
                    ..Default::default()
                }),
                "air" => s.air -= 1,
                "blocked" => w.set(s.feet().offset(8, 0, 7), "stone"),
                "hidden" => w.limit = 10,
                "disabled" => stage.set("allowWater", false),
                "solo" => s.entities.push(EntityInfo {
                    is_player: true,
                    ..Default::default()
                }),
                _ => pilot.failed.push((s.feet(), 1)),
            }
            assert!(pilot.start(&s, &w, &stage, &hist).is_none(), "{fault}");
        }
    }
}
