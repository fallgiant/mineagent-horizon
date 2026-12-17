//! Finish a pinned iron load during the first cook. No roaming or
//! opportunistic retargeting. A one-cell pickup keeps the furnace in sight.
use super::*;

const RAW: &str = "minecraft:raw_iron";
const INGOT: &str = "minecraft:iron_ingot";

pub(super) enum PlankLoad {
    Ready,
    Settling { tick: u64 },
    Pending { left: u32, amount: u32, tick: u64 },
    Confirmed,
}

// Cover the entire original stack and one extra drop, with no refuel
// while the player is mining. Keep the same handle reserve as mixed iron.
fn boards_needed(ore: u32) -> u32 {
    ((ore + 1) * 200).div_ceil(300)
}

fn funded(s: &Snapshot, id: &str, ore: u32) -> bool {
    let needed = boards_needed(ore);
    id.ends_with("_planks")
        && automatic_fuel(id, RAW)
        && s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.id == id && i.count >= needed)
        && plank_supply(s).iter().map(|(_, n)| *n).sum::<u32>() >= needed
}

fn overlap_fuel(s: &Snapshot, ore: u32) -> Option<&str> {
    let stock = || s.inventory.iter().take(36).flatten();
    ["minecraft:coal", "minecraft:charcoal"]
        .into_iter()
        .find(|id| stock().any(|i| i.id == *id && i.count > 0))
        .or_else(|| {
            stock()
                .filter(|i| funded(s, &i.id, ore))
                .max_by_key(|i| i.count)
                .map(|i| i.id.as_str())
        })
}

// Once an armor cook is funded, keep at most one
// neighboring column for the next batch. Never refill this furnace.
struct Stockpile {
    stance: BlockPos,
    lower: Option<BlockPos>,
    collected: u32,
    opened_at: Option<u64>,
}

pub(super) struct Vein {
    spare: Option<Stockpile>,
    target: BlockPos,
    origin: Option<BlockPos>,
    fuel_left: u32,
    sent: Option<(u32, u64)>,
    returning: bool,
}

fn quiet(s: &Snapshot) -> bool {
    Interrupted::solo(s)
        && s.on_ground
        && !s.in_lava
        && !s.in_water
        && !s.on_fire
        && s.vehicle.is_none()
        && !s.using_item
        && s.health >= 16.
        && s.food >= 16
        && s.hurt_time == 0
        && s.damage_taken <= 0.
        && !s.entities.iter().any(|e| {
            e.alive
                && (e.hostile || e.targeting_me || e.fuse_lit)
                && (!e.pos.is_finite() || e.pos.distance_sqr(s.pos) < 256.)
        })
}

fn safe_face(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    checked_face(s, w, p, false)
}

// A shorter load can cover a single previously exposed head-height face.
// Its lower block was already mined. Never cut another block to reach it,
// walk for its drop, or extend the cook. Keep the ordinary overlap and
// full-column policies unchanged.
fn checked_face(s: &Snapshot, w: &dyn BlockView, p: BlockPos, open_below: bool) -> bool {
    let Some(b) = w.block(p) else { return false };
    if !matches!(b.id.as_str(), "iron_ore" | "deepslate_iron_ore") {
        return false;
    }
    let f = s.feet();
    let supported = if open_below {
        p.y == f.y + 1
            && w.block(p.down()).is_some_and(|b| b.is_air())
            && w.block(p.down().down()).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && !b.unsafe_floor
                    && !b.dangerous
                    && !b.falls
                    && b.fluid == crate::blocks::Fluid::None
            })
            && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .all(|(x, z)| {
                    w.block(p.offset(x, -1, z))
                        .is_some_and(|b| !b.dangerous && b.fluid == crate::blocks::Fluid::None)
                })
    } else {
        stable_floor(w, p.down())
    };
    if !(f.y..=f.y + 1).contains(&p.y)
        || (p.x - f.x).abs() + (p.z - f.z).abs() != 1
        || !dry_stance(w, f)
        || !supported
        || [
            p.up(),
            p.offset(1, 0, 0),
            p.offset(-1, 0, 0),
            p.offset(0, 0, 1),
            p.offset(0, 0, -1),
        ]
        .into_iter()
        .any(|q| {
            w.block(q).is_none_or(|b| {
                b.fluid != crate::blocks::Fluid::None || b.dangerous || q == p.up() && b.falls
            })
        })
        || interact::exposed_hit(w, s.eye(), p).is_none()
    {
        return false;
    }
    b.breakable()
        && !b.dangerous
        && crate::inventory::best_tool_for(s, &b)
            .and_then(|slot| s.item(slot))
            .is_some_and(|i| {
                matches!(
                    i.short(),
                    "stone_pickaxe"
                        | "copper_pickaxe"
                        | "iron_pickaxe"
                        | "diamond_pickaxe"
                        | "netherite_pickaxe"
                ) && i.durability_left().is_none_or(|d| d >= 3)
            })
}

pub(crate) fn iron_overlap(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Json> {
    let n = s.count(RAW);
    if !(2..8).contains(&n)
        || !s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.id == RAW && i.count == n)
        || !quiet(s)
        || s.menu.is_some()
        || s.screen_open
        || s.count("furnace") == 0
        || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 4
        || !safe_face(s, w, p)
        || station_site(s, w, &[]).is_none()
    {
        return None;
    }
    let fuel = overlap_fuel(s, n)?;
    let args = Json::obj()
        .with("input", RAW)
        .with("output", INGOT)
        .with("count", n)
        .with("privateFurnace", true)
        .with("cleanupAfter", true)
        .with("fuel", fuel);
    let verify = Json::obj()
        .with("kind", "inventory")
        .with("item", INGOT)
        .with("count", s.count(INGOT) + n);
    Some(
        Json::obj()
            .with("kind", "smelt")
            .with("tool", "furnace.smelt")
            .with("arguments", args)
            .with("verify", vec![verify])
            .with("mineWhileLit", p.arr()),
    )
}

fn armor_shortfall(s: &Snapshot, load: u32) -> bool {
    use crate::inventory::{armor_points, armor_slot};
    let due: u32 = [(38, 6, 8), (37, 5, 7), (39, 2, 5), (36, 2, 4)]
        .into_iter()
        .filter_map(|(slot, points, cost)| {
            (!s.inventory.iter().flatten().any(|it| {
                it.count > 0
                    && armor_slot(&it.id) == Some(slot)
                    && armor_points(&it.id) >= points
                    && it.durability_left().is_none_or(|d| d >= 3)
            }))
            .then_some(cost)
        })
        .sum();
    due > load + s.count(INGOT)
}

impl Workshop {
    pub(crate) fn stockpile_while_lit(&mut self, s: &Snapshot, w: &dyn BlockView) {
        let Some((_, Work::Station(st))) = &mut self.active else {
            return;
        };
        if st.op != Operation::Smelt
            || !st.private_furnace
            || !st.extract
            || st.mixed.is_some()
            || st.input.as_deref() != Some(RAW)
            || st.output.as_deref() != Some(INGOT)
            || !(4..=8).contains(&st.count)
            || s.count(RAW) != st.count
            || st.count < 8
                && (!armor_shortfall(s, st.count)
                    || !st.fuel.as_deref().is_some_and(|id| {
                        (matches!(id, "minecraft:coal" | "minecraft:charcoal")
                            || id.ends_with("_planks"))
                            && s.inventory.iter().take(36).flatten().any(|it| {
                                it.id == id
                                    && it.count * burn_ticks(id).unwrap_or(0) >= 200 * st.count
                            })
                    }))
            || st.vein.is_some()
            || !quiet(s)
            || s.menu.is_some()
            || s.screen_open
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 4
        {
            return;
        }
        let stance = s.feet();
        let Some((target, lower)) = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .filter_map(|(x, z)| {
                let p = stance.offset(x, 0, z);
                if st.count < 8 {
                    return checked_face(s, w, p.up(), true).then_some((p.up(), None));
                }
                let bottom = safe_face(s, w, p);
                if safe_face(s, w, p.up()) {
                    Some((p.up(), bottom.then_some(p)))
                } else {
                    bottom.then_some((p, None))
                }
            })
            .max_by_key(|(_, lower)| lower.is_some())
        else {
            return;
        };
        st.vein = Some(Vein {
            spare: Some(Stockpile {
                stance,
                lower,
                collected: 0,
                opened_at: None,
            }),
            target,
            origin: None,
            fuel_left: 0,
            sent: None,
            returning: false,
        });
    }

    pub(crate) fn mine_while_lit(&mut self, target: BlockPos) {
        if let Some((_, Work::Station(st))) = &mut self.active
            && st.op == Operation::Smelt
            && st.private_furnace
            && st.extract
            && st.mixed.is_none()
            && st.input.as_deref() == Some(RAW)
            && st.output.as_deref() == Some(INGOT)
            && st.fuel.as_deref().is_some_and(|id| {
                matches!(id, "minecraft:coal" | "minecraft:charcoal")
                    || id.ends_with("_planks") && automatic_fuel(id, RAW)
            })
            && (2..8).contains(&st.count)
        {
            if st.fuel.as_deref().is_some_and(|id| id.ends_with("_planks")) {
                st.plank_load = Some(PlankLoad::Ready);
            }
            st.vein = Some(Vein {
                spare: None,
                target,
                origin: None,
                fuel_left: 0,
                sent: None,
                returning: false,
            });
        }
    }
}

impl StationJob {
    fn owned_here(&self, s: &Snapshot, w: &dyn BlockView, l: &Ledger) -> bool {
        self.placed_here
            && self.pos.is_some_and(|p| {
                l.owns_station(&s.dimension, p, "furnace")
                    && block_is(w, p, "furnace")
                    && interact::reachable(s, p)
            })
    }

    pub(super) fn load_overlap_planks(
        &mut self,
        s: &Snapshot,
        m: &MenuView,
        w: &dyn BlockView,
        l: &Ledger,
    ) -> Step {
        let id = self.fuel.as_deref().unwrap();
        if (m.slot(0).is_none() || s.count(RAW) != 0) && self.since() < 40 {
            return Step::Wait;
        }
        if !self.owned_here(s, w, l)
            || !Interrupted::solo(s)
            || m.kind != "minecraft:furnace"
            || m.container != 3
            || m.slots.len() != 39
            || !matches!(
                self.plank_load,
                Some(PlankLoad::Ready | PlankLoad::Settling { .. })
            )
            || !funded(s, id, self.count)
            || !m
                .slot(0)
                .is_some_and(|i| i.id == RAW && i.count == self.count)
            || m.slot(2).is_some()
        {
            return self.abandon_mixed("overlap_plank_load_changed");
        }
        // The menu can reflect the iron input on the first feed after the
        // click. The adapter still suppresses single clicks for two feeds.
        // In particular an exact fuel stack uses one quick move, and Pending
        // must never wait for acknowledgement of a discarded request.
        if matches!(self.plank_load, Some(PlankLoad::Ready)) {
            self.plank_load = Some(PlankLoad::Settling { tick: self.ticks });
            return Step::Wait;
        }
        if matches!(self.plank_load, Some(PlankLoad::Settling { tick }) if self.ticks - tick < 2) {
            return Step::Wait;
        }
        let amount = boards_needed(self.count);
        let Some(c) = transfer(m, id, amount, 1) else {
            return self.abandon_mixed("overlap_plank_transfer_unavailable");
        };
        self.plank_load = Some(PlankLoad::Pending {
            left: s.count(id) - amount,
            amount,
            tick: self.ticks,
        });
        self.enter("smelting");
        Step::Run(c)
    }

    // The adapter may still be placing individual planks. Never close
    // the menu until the cursor is empty and the first board has ignited.
    pub(super) fn check_overlap_planks(
        &mut self,
        s: &Snapshot,
        m: &MenuView,
        w: &dyn BlockView,
        l: &Ledger,
    ) -> Option<Step> {
        let Some(PlankLoad::Pending { left, amount, tick }) = self.plank_load else {
            return if matches!(
                self.plank_load,
                Some(PlankLoad::Ready | PlankLoad::Settling { .. })
            ) {
                Some(self.abandon_mixed("overlap_plank_load_interrupted"))
            } else {
                None
            };
        };
        let id = self.fuel.as_deref().unwrap();
        if !self.owned_here(s, w, l)
            || !Interrupted::solo(s)
            || m.kind != "minecraft:furnace"
            || m.container != 3
            || m.slots.len() != 39
            || m.slot(1).is_some_and(|i| i.id != id || i.count > amount)
            || !m
                .slot(0)
                .is_some_and(|i| i.id == RAW && i.count == self.count)
            || m.slot(2).is_some()
            || self.ticks.saturating_sub(tick) > 80
        {
            return Some(self.abandon_mixed("overlap_plank_transfer_unconfirmed"));
        }
        if m.carried.is_some()
            || s.count(id) != left
            || !m.slot(1).is_some_and(|i| i.count == amount - 1)
            || !furnace_lit(w, self.pos.unwrap())
        {
            return Some(Step::Wait);
        }
        self.plank_load = Some(PlankLoad::Confirmed);
        self.last_load = self.ticks;
        None
    }

    pub(super) fn overlap_tick(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        l: &Ledger,
        m: &MenuView,
    ) -> Option<Step> {
        let mut v = self.vein.take()?;
        let stored = m.slot(0).map_or(0, |i| i.count) + m.slot(2).map_or(0, |i| i.count);
        let fuel = m.slot(1).map_or(0, |i| i.count);
        let valid = self.owned_here(s, w, l)
            && Interrupted::solo(s)
            && m.kind == "minecraft:furnace"
            && m.container == 3
            && m.slots.len() == 39
            && m.carried.is_none()
            && m.slot(0).is_none_or(|i| i.id == RAW)
            && m.slot(2).is_none_or(|i| i.id == INGOT)
            && m.slot(1).is_none_or(|i| Some(&i.id) == self.fuel.as_ref());
        if v.origin.is_none() {
            if let Some(spare) = &v.spare {
                if spare.stance != s.feet() || self.pos == Some(v.target.up()) {
                    return None;
                }
                // One unit is burning. Check the actual remaining stack
                // before closing the menu, not only the preflight inventory.
                if self.count < 8
                    && (!armor_shortfall(s, self.count)
                        || self
                            .fuel
                            .as_deref()
                            .and_then(burn_ticks)
                            .is_none_or(|ticks| ticks.saturating_mul(fuel + 1) < self.count * 200))
                {
                    return None;
                }
                // The fuel click can be visible one feed before the lit state.
                if valid && self.since() < 10 && !furnace_lit(w, self.pos?) {
                    self.vein = Some(v);
                    return Some(Step::Wait);
                }
            }
            if !valid
                || !quiet(s)
                || stored != self.count
                || s.count(RAW) != 0
                || !checked_face(s, w, v.target, v.spare.is_some() && self.count < 8)
                || !furnace_lit(w, self.pos?)
            {
                return None;
            }
            v.origin = Some(s.feet());
            v.fuel_left = fuel;
            self.events
                .push(("iron_overlap_started".into(), v.target.arr().into()));
            self.vein = Some(v);
            self.enter("mining_while_lit");
            return Some(Step::Run(Controls {
                actions: vec![Action::CloseScreen],
                active: true,
                ..Controls::idle()
            }));
        }
        if !valid || fuel > v.fuel_left {
            return Some(self.abandon_mixed("overlap_station_changed"));
        }
        if let Some((n, t)) = v.sent {
            if stored == self.count + n && s.count(RAW) == 0 {
                self.count += n;
                self.events
                    .push(("iron_overlap_loaded".into(), Json::obj().with("extra", n)));
                return None;
            }
            if self.ticks - t > 30 {
                return Some(self.abandon_mixed("overlap_transfer_unconfirmed"));
            }
            self.vein = Some(v);
            return Some(Step::Wait);
        }
        if stored != self.count {
            return Some(self.abandon_mixed("overlap_contents_changed"));
        }
        let n = s.count(RAW);
        if let Some(spare) = &v.spare {
            let broken = spare.collected + u32::from(w.block(v.target).is_some_and(|b| b.is_air()));
            if n > 0 && n <= broken {
                self.events.push((
                    "iron_overlap_stockpiled".into(),
                    Json::obj().with("extra", n),
                ));
            }
            return None;
        }
        if n == 0
            || self.count + n > 8
            || self.plank_load.is_some() && n > 1
            || !quiet(s)
            || !furnace_lit(w, self.pos?)
            || m.slot(m.player_slot_with(RAW)?)?.count != n
        {
            return None;
        }
        let c = self.quick_move_player(m, RAW)?;
        v.sent = Some((n, self.ticks));
        self.vein = Some(v);
        self.last_load = self.ticks;
        Some(Step::Run(c))
    }

    pub(super) fn mine_ore(&mut self, s: &Snapshot, w: &dyn BlockView, l: &Ledger) -> Step {
        if !self.owned_here(s, w, l) || !Interrupted::solo(s) {
            return self.finish_abandoned(s, l);
        }
        let age = self.since();
        let v = self.vein.as_mut().unwrap();
        let base = v.origin.unwrap();
        if s.menu.is_some() {
            if age < 6 {
                return Step::Wait;
            }
            // No closed menu was observed. Consume the single opportunity
            // rather than reopening or transferring an unrelated pickup.
            self.vein = None;
            self.enter("smelting");
            return Step::Wait;
        }
        if age < 110 && quiet(s) && !s.screen_open && dry_stance(w, s.feet()) {
            if s.feet() != base {
                v.returning = true;
                if s.feet().dist_sqr(base) == 1 && pickup_path(w, s.feet(), base, false) {
                    return Step::Run(interact::walk_to(s, base.bottom_center()));
                }
            } else if !v.returning && age < 90 {
                let held = s.count(RAW);
                let mut expected = 0;
                if let Some(spare) = &mut v.spare {
                    // Only a confirmed break and pickup authorize the second
                    // pinned block. Both breaks share one time and move budget.
                    // Item pickups can lag the block update by several feeds.
                    if held == 0
                        && (spare.lower.is_some() || self.count < 8)
                        && w.block(v.target).is_some_and(|b| b.is_air())
                        && age - *spare.opened_at.get_or_insert(age) < 18
                    {
                        return Step::Wait;
                    }
                    if held == 1
                        && spare.collected == 0
                        && w.block(v.target).is_some_and(|b| b.is_air())
                        && let Some(lower) = spare.lower.take()
                    {
                        spare.collected = held;
                        v.target = lower;
                    }
                    expected = spare.collected;
                }
                let p = v.target;
                if held != expected || !self.pos.is_some_and(|at| furnace_lit(w, at)) {
                    self.enter("opening");
                    return Step::Wait;
                }
                if checked_face(s, w, p, v.spare.is_some() && self.count < 8) {
                    return self.equip_or_act(interact::break_block(s, w, p));
                }
                if w.block(p).is_some_and(|b| b.is_air())
                    && age < 75
                    && p.y == base.y
                    && pickup_path(w, base, p, false)
                {
                    return Step::Run(interact::walk_to(s, p.bottom_center()));
                }
            }
        }
        self.enter("opening");
        Step::Wait
    }

    fn finish_abandoned(&mut self, s: &Snapshot, l: &Ledger) -> Step {
        self.failure = Some("overlap_ownership_lost".into());
        self.finish(s, l, "failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::tests::Bench;

    fn bench() -> (Bench, BlockPos) {
        let mut b = Bench::new();
        b.sim.give(0, "minecraft:furnace", 1);
        b.sim.give(1, RAW, 2);
        b.sim.give(2, "minecraft:coal", 1);
        b.sim.give(3, "minecraft:stone_pickaxe", 1);
        let p = BlockPos::new(1, 64, 0);
        b.sim.world.set(p, "minecraft:iron_ore");
        (b, p)
    }

    fn full_load(unsafe_face: bool) -> (Bench, Workshop, BlockPos) {
        let (mut b, p) = bench();
        b.sim.give(1, RAW, 8);
        b.sim.give(2, OAK, 7);
        b.sim.give(4, "minecraft:stick", 2);
        b.sim.world.set(p.up(), "minecraft:iron_ore");
        if unsafe_face {
            for q in [p, p.up()] {
                b.sim.world.set(q.offset(1, 0, 0), "minecraft:water");
            }
        }
        let s = b.snapshot();
        let mut ws = Workshop::default();
        let args = Json::obj()
            .with("input", RAW)
            .with("output", INGOT)
            .with("count", 8)
            .with("privateFurnace", true)
            .with("cleanupAfter", true)
            .with("fuel", OAK);
        ws.start("armor", "furnace.smelt", &args, &s, &b.sim.world)
            .unwrap();
        ws.stockpile_while_lit(&s, &b.sim.world);
        (b, ws, p)
    }

    #[test]
    fn full_armor_load_gathers_one_column_without_reloading_or_repeated_reopens() {
        for (flood, changed, extra) in [(false, false, 2), (true, false, 0), (false, true, 1)] {
            let (mut b, mut ws, p) = full_load(flood);
            let mut starts = 0;
            let mut receipts = 0;
            let mut opens = 0;
            let mut open = false;
            let mut done = false;
            let mut head_broken = None;
            let mut picked = 0;
            for tick in 0..2100 {
                let s = b.snapshot();
                let furnace = s.menu.as_ref().is_some_and(|m| m.is_furnace());
                if !open && furnace {
                    opens += 1;
                }
                open = furnace;
                let result = ws.tick(&s, &b.sim.world);
                for (event, data) in result.events {
                    match event.as_str() {
                        "iron_overlap_started" => starts += 1,
                        "iron_overlap_stockpiled" => {
                            assert_eq!(data.i("extra"), Some(extra as i64));
                            receipts += 1;
                        }
                        "iron_overlap_loaded" => panic!("full cook was extended"),
                        _ => {}
                    }
                }
                b.step(&result.controls.unwrap_or_default());
                if b.sim.world.block(p.up()).unwrap().is_air() && picked == 0 {
                    assert_eq!(starts, 1);
                    if tick - *head_broken.get_or_insert(tick) >= 10 {
                        b.add(Item::new(RAW, 1));
                        picked += 1;
                        if changed {
                            b.sim.world.set(p.offset(1, 0, 0), "minecraft:water");
                        }
                    }
                }
                if b.sim.world.block(p).unwrap().is_air() && picked == 1 {
                    assert!(!changed);
                    b.add(Item::new(RAW, 1));
                    picked += 1;
                }
                if let Some((_, ok, r)) = result.finished {
                    assert!(ok, "{r}");
                    done = true;
                    break;
                }
            }
            assert!(done);
            assert_eq!(
                (starts, receipts, opens),
                if flood { (0, 0, 1) } else { (1, 1, 2) }
            );
            let s = b.snapshot();
            assert_eq!(
                (
                    s.count(INGOT),
                    s.count(RAW),
                    s.count(OAK),
                    s.count("furnace")
                ),
                (8, extra, 1, 1)
            );
        }
    }

    fn short_load(planks: u32, ingots: u32) -> (Bench, Workshop, BlockPos) {
        let (mut b, p) = bench();
        b.sim.give(1, RAW, 5);
        b.sim.give(2, OAK, planks);
        b.sim.give(4, "stick", 2);
        b.sim.give(5, INGOT, ingots);
        b.sim.give(38, "iron_chestplate", 1);
        b.sim.world.set(p, "air");
        b.sim.world.set(p.up(), "iron_ore");
        let s = b.snapshot();
        let mut ws = Workshop::default();
        let args = Json::obj()
            .with("input", RAW)
            .with("output", INGOT)
            .with("count", 5)
            .with("privateFurnace", true)
            .with("cleanupAfter", true)
            .with("fuel", OAK);
        ws.start("armor", "furnace.smelt", &args, &s, &b.sim.world)
            .unwrap();
        (b, ws, p)
    }

    #[test]
    fn short_load_requires_unfunded_armor_paid_cook_and_dry_drop() {
        for (boards, ingots, hazard) in [
            (3, 2, None),
            (4, 11, None),
            (4, 2, Some("water")),
            (4, 2, Some("air")),
            (4, 2, Some("gravel")),
            (4, 2, Some("magma_block")),
        ] {
            let (mut b, mut ws, p) = short_load(boards, ingots);
            if let Some(block) = hazard {
                b.sim.world.set(p.down(), block);
            }
            let s = b.snapshot();
            ws.stockpile_while_lit(&s, &b.sim.world);
            let Some((_, Work::Station(st))) = &ws.active else {
                panic!()
            };
            assert!(st.vein.is_none(), "{boards} {ingots} {hazard:?}");
        }
    }

    #[test]
    fn short_load_keeps_original_job_and_never_walks_for_a_drop() {
        for flood in [false, true] {
            let (mut b, mut ws, p) = short_load(4, 2);
            let s = b.snapshot();
            ws.stockpile_while_lit(&s, &b.sim.world);
            let mut started = false;
            let mut receipt = false;
            let mut added = false;
            let mut done = false;
            let mut broken_at = None;
            for tick in 0..1500 {
                let s = b.snapshot();
                let result = ws.tick(&s, &b.sim.world);
                for (event, data) in result.events {
                    match event.as_str() {
                        "iron_overlap_started" => {
                            assert!(!started);
                            started = true;
                            if flood {
                                b.sim.world.set(p.offset(1, 0, 0), "water");
                            }
                        }
                        "iron_overlap_stockpiled" => {
                            assert!(!receipt);
                            assert_eq!(data.i("extra"), Some(1));
                            receipt = true;
                        }
                        "iron_overlap_loaded" => panic!("extended the original armor cook"),
                        _ => {}
                    }
                }
                let controls = result.controls.unwrap_or_default();
                if started && s.count(INGOT) == 2 {
                    assert_eq!((controls.forward, controls.strafe), (0., 0.));
                }
                b.step(&controls);
                if !added && b.sim.world.block(p.up()).unwrap().is_air() {
                    assert!(!flood && started);
                    if tick - *broken_at.get_or_insert(tick) >= 10 {
                        b.add(Item::new(RAW, 1));
                        added = true;
                    }
                }
                if let Some((_, ok, r)) = result.finished {
                    assert!(ok, "{r}");
                    done = true;
                    break;
                }
            }
            assert!(started && done);
            assert_eq!((receipt, added), (!flood, !flood));
            let s = b.snapshot();
            assert_eq!(
                (s.count(INGOT), s.count(RAW), s.count("furnace")),
                (7, u32::from(!flood), 1)
            );
        }
    }

    #[test]
    fn cancelling_the_armor_detour_never_resumes_mining() {
        let (mut b, mut ws, p) = full_load(false);
        for _ in 0..180 {
            let s = b.snapshot();
            let result = ws.tick(&s, &b.sim.world);
            b.step(&result.controls.unwrap_or_default());
            if result
                .events
                .iter()
                .any(|(e, _)| e == "iron_overlap_started")
            {
                let s = b.snapshot();
                assert!(ws.cancel(&s, "cancelled").is_some());
                assert!(ws.tick(&s, &b.sim.world).controls.is_none());
                assert!(
                    block_is(&b.sim.world, p, "iron_ore")
                        && block_is(&b.sim.world, p.up(), "iron_ore")
                );
                return;
            }
        }
        panic!("no full-load detour");
    }

    #[test]
    fn reject_hazardous_ore_and_full_load() {
        let (mut b, p) = bench();
        let mut s = b.snapshot();
        assert!(iron_overlap(&s, &b.sim.world, p).is_some());
        s.inventory[1] = Some(Item::new(RAW, 1));
        s.inventory[4] = Some(Item::new(RAW, 1));
        assert!(iron_overlap(&s, &b.sim.world, p).is_none());
        s.inventory[4] = None;
        s.inventory[1] = Some(Item::new(RAW, 8));
        assert!(iron_overlap(&s, &b.sim.world, p).is_none());
        for (q, id) in [
            (p.up(), "gravel"),
            (p.down(), "air"),
            (p.offset(0, 0, 1), "lava"),
        ] {
            let (mut b, p) = bench();
            b.sim.world.set(q, id);
            let s = b.snapshot();
            assert!(iron_overlap(&s, &b.sim.world, p).is_none(), "{id}");
        }
    }

    const OAK: &str = "minecraft:oak_planks";

    #[test]
    fn reserve_handles_and_fund_the_extra_drop_in_one_stack() {
        let (mut b, _) = bench();
        b.sim.give(4, OAK, 12);
        assert_eq!(overlap_fuel(&b.snapshot(), 7), Some("minecraft:coal"));
        b.sim.give(2, "minecraft:crimson_planks", 64);
        for n in 2..8 {
            let needed = boards_needed(n);
            assert!(needed * 300 >= (n + 1) * 200 && (needed - 1) * 300 < (n + 1) * 200);
            b.sim.give(4, OAK, needed + 1);
            assert_eq!(overlap_fuel(&b.snapshot(), n), None);
            b.sim.give(4, OAK, needed + 2);
            assert_eq!(overlap_fuel(&b.snapshot(), n), Some(OAK));
        }
        b.sim.give(4, OAK, 3);
        b.sim.give(5, OAK, 3);
        b.sim.give(6, "minecraft:stick", 2);
        assert_eq!(overlap_fuel(&b.snapshot(), 7), None);
        assert_eq!(overlap_fuel(&b.snapshot(), 3), Some(OAK));
    }

    #[test]
    fn finish_private_load_with_confirmed_pickup_or_abort_on_live_flood() {
        finish_load(0, false, 1);
        finish_load(0, true, 1);
    }

    #[test]
    fn planks_are_capped_even_with_surplus_wood_or_extra_ore() {
        finish_load(12, false, 1);
        finish_load(12, true, 1);
        finish_load(12, false, 3);
    }

    #[test]
    fn exact_plank_quick_move_survives_native_input_settle_window() {
        finish_load(2, false, 1);
    }

    fn finish_load(planks: u32, flood: bool, drop_count: u32) {
        let (mut b, p) = bench();
        if planks > 0 {
            b.sim.give(2, OAK, planks);
            if planks == 2 {
                b.sim.give(4, "minecraft:stick", 2);
            }
        }
        let mut ws = Workshop::default();
        let s = b.snapshot();
        let plan = iron_overlap(&s, &b.sim.world, p).unwrap();
        ws.start(
            "ore",
            "furnace.smelt",
            plan.get("arguments").unwrap(),
            &s,
            &b.sim.world,
        )
        .unwrap();
        ws.mine_while_lit(p);
        let mut started = false;
        let mut added = false;
        let mut receipt = false;
        let mut completed = false;
        let mut settle_until = 0;
        for tick in 0..1400 {
            let s = b.snapshot();
            let result = ws.tick(&s, &b.sim.world);
            for (event, _) in result.events {
                if event == "iron_overlap_started" {
                    started = true;
                    if planks > 0 {
                        assert_eq!(s.count(OAK), planks - 2);
                    }
                    if flood {
                        b.sim.world.set(p.offset(1, 0, 0), "water");
                    }
                }
                if event == "iron_overlap_loaded" {
                    receipt = true;
                }
            }
            let mut controls = result.controls.unwrap_or_default();
            if planks == 2 && controls.inventory.len() == 1 {
                // Model the native adapter declining a single operation
                // until it has seen two more feeds since the last click.
                if tick < settle_until {
                    controls.inventory.clear();
                } else {
                    settle_until = tick + 2;
                }
            }
            b.step(&controls);
            if !added && b.sim.world.block(p).unwrap().is_air() {
                assert!(started && !flood);
                // The simulator omits ordinary mining drops.
                b.add(Item::new(RAW, drop_count));
                added = true;
            }
            if let Some((_, ok, r)) = result.finished {
                assert!(ok, "{r}");
                completed = true;
                break;
            }
        }
        assert!(started && completed);
        let extended = !flood && drop_count == 1;
        assert_eq!(receipt, extended);
        let s = b.snapshot();
        assert_eq!(s.count(INGOT), if extended { 3 } else { 2 });
        assert_eq!(s.count("furnace"), 1);
        assert_eq!(s.count(RAW), if flood || extended { 0 } else { drop_count });
        if planks > 0 {
            assert_eq!(s.count(OAK), planks - 2);
        }
    }
}
