//! Opt-in private pair. Only furnace clocks overlap. The player, menu,
//! transfer receipts and station cleanup always have a single owner.
use super::*;

const ORE: &str = "minecraft:raw_iron";
const INGOT: &str = "minecraft:iron_ingot";
const FURNACE: &str = "minecraft:furnace";

// Start the longer load first. Two equal batches of two would
// burn four planks, so use three plus one for a four-ingot order.
pub(crate) fn split_loads(total: u32) -> Option<[u32; 2]> {
    if !(4..=8).contains(&total) {
        return None;
    }
    let first = total.div_ceil(2).max(3);
    Some([first, total - first])
}

pub(crate) fn split_boards(ore: u32) -> u32 {
    (ore * 2).div_ceil(3)
}

fn ready(s: &Snapshot) -> bool {
    s.in_world
        && !s.creative
        && !s.dead
        && s.health >= 18.
        && s.food >= 18
        && matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        && s.on_ground
        && !s.in_water
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle.is_none()
        && !s.using_item
        && s.menu.is_none()
        && !s.screen_open
        && s.hurt_time == 0
        && s.damage_taken <= 0.
        && !s.entities.iter().any(|e| {
            e.is_player
                || (e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 256.)
        })
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && s.inventory.iter().take(36).filter(|i| i.is_none()).count() >= 4
        && s.inventory.iter().take(36).flatten().any(|i| {
            i.short().ends_with("_pickaxe")
                && i.count > 0
                && i.durability_left().is_some_and(|n| n >= 6)
        })
}

fn exclusions(f: BlockPos, a: BlockPos) -> Vec<BlockPos> {
    let (x, z) = (a.x - f.x, a.z - f.z);
    vec![a, f.offset(z, 0, x), f.offset(-z, 0, -x)]
}
pub(crate) fn split_sites(s: &Snapshot, w: &dyn BlockView) -> Option<[BlockPos; 2]> {
    if !ready(s) {
        return None;
    }
    let a = station_site(s, w, &[])?;
    let b = station_site(s, w, &exclusions(s.feet(), a))?;
    let f = s.feet();
    // Opposite sides of a dry aisle keep both floor clicks visible and
    // leave the centre clear after walking to the second drop.
    ([a, b].iter().all(|p| p.y == f.y && p.dist_sqr(f) == 1)
        && a.dist_sqr(b) == 4
        && pickup_path(w, b, a, false))
    .then_some([a, b])
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    LoadFirst,
    Closing,
    Second,
    CollectFirst,
    RecoverFirst,
}

pub struct Pair {
    jobs: [StationJob; 2],
    sites: [BlockPos; 2],
    origin: BlockPos,
    phase: Phase,
    age: u64,
    fuel: String,
    boards: u32,
    ingots: u32,
    stations: u32,
    ore: u32,
}

impl Pair {
    pub(super) fn start(
        s: &Snapshot,
        w: &dyn BlockView,
        a: &Json,
        job: &StationJob,
    ) -> Option<Self> {
        if ![
            "splitFurnace",
            "freshWorld",
            "fastStart",
            "privateFurnace",
            "cleanupAfter",
        ]
        .into_iter()
        .all(|flag| a.b(flag) == Some(true))
            || !job.explicit_fuel
            || job.input.as_deref() != Some(ORE)
            || job.output.as_deref() != Some(INGOT)
            || s.count(FURNACE) < 2
        {
            return None;
        }
        let loads = split_loads(job.count)?;
        let fuel = job.fuel.as_deref()?;
        let stack = |id: &str, n| {
            s.inventory
                .iter()
                .take(36)
                .flatten()
                .any(|it| it.id == id && it.count >= n)
        };
        if !fuel.ends_with("_planks")
            || burn_ticks(fuel) != Some(300)
            || !stack(fuel, split_boards(job.count))
            || !stack(ORE, job.count)
            || !stack(FURNACE, 2)
        {
            return None;
        }
        let sites = super::split_sites(s, w)?;
        let half = |count| {
            let mut part = StationJob::smelt(s, a).ok()?;
            part.events.clear();
            part.count = count;
            part.mixed = Some(MixedBatch {
                boards: vec![(fuel.into(), split_boards(count))],
                remaining: split_boards(count),
                pending: None,
                fuel_sent: 0,
                input_sent: false,
                output_sent: false,
            });
            Some(part)
        };
        let mut second = half(loads[1])?;
        second.rejected = exclusions(s.feet(), sites[0]);
        Some(Self {
            jobs: [half(loads[0])?, second],
            sites,
            origin: s.feet(),
            phase: Phase::LoadFirst,
            age: 0,
            fuel: fuel.into(),
            boards: s.count(fuel),
            ingots: s.count(INGOT),
            stations: s.count(FURNACE),
            ore: s.count(ORE),
        })
    }

    fn index(&self) -> usize {
        usize::from(self.phase == Phase::Second)
    }

    pub(super) fn active(&self) -> &StationJob {
        &self.jobs[self.index()]
    }

    pub(super) fn status(&self, s: &Snapshot, ledger: &Ledger) -> Json {
        self.active()
            .status(s, ledger)
            .with("splitFurnace", true)
            .with(
                "positions",
                self.sites.map(|p| Json::from(p.arr())).to_vec(),
            )
            .with("requestedOutput", self.jobs[0].count + self.jobs[1].count)
            .with(
                "collectedOutput",
                s.count(INGOT).saturating_sub(self.ingots),
            )
            .with("ticks", self.age)
    }

    pub(super) fn failure(&self, s: &Snapshot, l: &Ledger, why: &str) -> Json {
        self.status(s, l)
            .with("active", false)
            .with("failure", why)
            .with("phase", "failed")
            .with("cleanupComplete", false)
    }

    fn stop(&self, s: &Snapshot, l: &Ledger, why: &str) -> Step {
        let mut result = self.failure(s, l, why);
        if s.menu
            .as_ref()
            .is_some_and(|m| m.kind == FURNACE && m.carried.is_none())
            && self.active().loaded
        {
            result.set("closedScreen", true);
        }
        Step::Done(false, result)
    }

    pub(super) fn tick(&mut self, s: &Snapshot, w: &dyn BlockView, l: &mut Ledger) -> Step {
        self.age += 1;
        let i = self.index();
        let first = self.jobs[0].count;
        let second = self.jobs[1].count;
        let total = first + second;
        let first_boards = split_boards(first);
        let j = &self.jobs[i];
        if self.age > 3200
            || !s.in_world
            || s.dead
            || s.dimension != j.dimension
            || s.in_lava
            || s.on_fire
            || s.entities.iter().any(|e| e.is_player)
            || !s.action_errors.is_empty()
        {
            return self.stop(s, l, "split_interrupted");
        }
        // Both receipts must survive the entire overlap, not just opening.
        for k in 0..=i {
            let part = &self.jobs[k];
            if part.placed
                && !matches!(part.phase.as_str(), "breaking" | "pickup" | "done")
                && (!l.owns_station(&s.dimension, self.sites[k], FURNACE)
                    || !block_is(w, self.sites[k], FURNACE))
            {
                return self.stop(s, l, "split_station_lost");
            }
        }
        if self.phase == Phase::Closing {
            if s.screen_open || s.menu.is_some() {
                if self.age.saturating_sub(j.ticks) > 20 {
                    return self.stop(s, l, "split_close_refused");
                }
                return Step::Wait;
            }
            self.phase = Phase::Second;
            return Step::Wait;
        }
        if j.phase == "locating"
            && j.staging_until <= j.ticks
            && (s.feet() != self.origin
                || !ready(s)
                || station_site(s, w, &j.rejected) != Some(self.sites[i]))
        {
            // B has not been clicked. If its site was obstructed, finish
            // and recover A, then expose the shortfall for a fresh plan.
            if i == 1
                && ready(s)
                && s.feet() == self.origin
                && j.receipt.is_none()
                && s.count(FURNACE) == self.stations - 1
                && pickup_path(w, self.origin, self.sites[0], true)
                && interact::reachable(s, self.sites[0])
            {
                self.phase = Phase::RecoverFirst;
                self.jobs[0].enter("opening");
                return Step::Wait;
            }
            return self.stop(s, l, "split_site_changed");
        }
        if j.phase == "opening" && s.menu.is_some()
            || matches!(j.phase.as_str(), "loading" | "smelting")
                && !s
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.kind == FURNACE && m.container == 3 && m.slots.len() == 39)
        {
            return self.stop(s, l, "split_unexpected_menu");
        }
        // Only hand off after the cursor, player deltas and server furnace
        // contents agree. Leave the first output inside until B is recovered.
        if self.phase == Phase::LoadFirst
            && j.phase == "smelting"
            && j.mixed
                .as_ref()
                .is_some_and(|b| b.pending.is_none() && b.remaining == 0 && b.fuel_sent == first_boards)
            && let Some(m) = s.menu.as_ref()
            && m.carried.is_none()
            && m.slot(0).is_some_and(|it| it.id == ORE && it.count == first)
            && m.slot(1)
                .is_some_and(|it| it.id == self.fuel && it.count == first_boards - 1)
            && m.slot(2).is_none()
            && furnace_lit(w, self.sites[0])
            && s.count(ORE) == self.ore - first
            && s.count(&self.fuel) == self.boards - first_boards
            && s.count(FURNACE) == self.stations - 1
            && s.count(INGOT) == self.ingots
        {
            self.phase = Phase::Closing;
            return Step::Run(Controls {
                actions: vec![Action::CloseScreen],
                active: true,
                ..Controls::idle()
            });
        }
        let action = self.jobs[i].tick(s, w, l);
        let j = &self.jobs[i];
        if j.failure.is_some()
            || j.pos.is_some_and(|p| p != self.sites[i])
            || j.phase == "extracting"
            || self.phase == Phase::LoadFirst && j.ticks > 360
        {
            return self.stop(s, l, j.failure.as_deref().unwrap_or("split_unconfirmed"));
        }
        let Step::Done(ok, _) = action else {
            return action;
        };
        if self.phase == Phase::RecoverFirst {
            let cleaned = ok
                && s.count(ORE) == self.ore - first
                && s.count(&self.fuel) == self.boards - first_boards
                && s.count(INGOT) == self.ingots + first
                && s.count(FURNACE) == self.stations
                && s.menu.is_none()
                && !s.screen_open
                && !l.owns_station(&s.dimension, self.sites[0], FURNACE);
            return Step::Done(
                false,
                self.failure(s, l, "split_second_site_obstructed")
                    .with("cleanupComplete", cleaned),
            );
        }
        if !ok
            || s.count(ORE) != self.ore - total
            || s.count(&self.fuel) != self.boards - split_boards(total)
            || s.count(FURNACE) != self.stations - i as u32
            || s.count(INGOT) != self.ingots + if i == 1 { second } else { total }
            || s.menu.is_some()
            || s.screen_open
            || l.owns_station(&s.dimension, self.sites[i], FURNACE)
        {
            return self.stop(s, l, "split_inventory_mismatch");
        }
        if i == 1 {
            self.phase = Phase::CollectFirst;
            self.jobs[0].starting_output = self.ingots + second;
            self.jobs[0].enter("opening");
            Step::Wait
        } else {
            Step::Done(
                true,
                self.status(s, l)
                    .with("active", false)
                    .with("phase", "cleaned")
                    .with("cleanupComplete", true),
            )
        }
    }
}
