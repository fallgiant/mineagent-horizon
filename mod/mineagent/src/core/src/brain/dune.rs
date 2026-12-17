//! Funded first-stone route through a natural sand and sandstone cap.
//! Each cut is adjacent and top-down. Keep the entire return above the
//! original treads, so a failed drop never strands a tool-less starter.
use super::{BlockPos, BlockView, Json, Snapshot, return_path};
use crate::{
    blocks::Fluid,
    path::{Move, MoveKind, cost},
};

const DEPTH: i32 = 23;
const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn sand(id: &str) -> bool {
    matches!(id, "sand" | "red_sand")
}
fn rock(id: &str) -> bool {
    matches!(id, "stone" | "sandstone" | "red_sandstone")
}
fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    AXES.into_iter().all(|(x, z)| {
        w.block(p.offset(x, 0, z)).is_some_and(|b| {
            b.fluid == Fluid::None && !b.dangerous && !b.climbable && !b.unsafe_floor
        })
    })
}
fn support(w: &dyn BlockView, p: BlockPos) -> bool {
    for y in 1..=6 {
        let Some(b) = w.block(p.offset(0, -y, 0)) else {
            return false;
        };
        if !b.full()
            || !b.standable()
            || b.unsafe_floor
            || b.dangerous
            || b.avoid_break
            || b.fluid != Fluid::None
        {
            return false;
        }
        if !sand(&b.id) {
            return rock(&b.id) && !b.falls;
        }
    }
    false
}

// Repeat before a swing and on the landing that can start the next one.
pub(super) fn valid(w: &dyn BlockView, m: &Move) -> bool {
    if !support(w, m.from) || !support(w, m.to) {
        return false;
    }
    let mut above = None;
    for h in (0..=6).rev() {
        let q = m.to.offset(0, h, 0);
        if h > 2 && !m.breaks.contains(&q) {
            continue;
        }
        let Some(b) = w.block(q) else { return false };
        if b.fluid != Fluid::None || b.dangerous || !dry(w, q) {
            return false;
        }
        if !b.is_air()
            && (!m.breaks.contains(&q)
                || b.avoid_break
                || !b.breakable()
                || !(sand(&b.id) || rock(&b.id))
                || !b.full())
        {
            return false;
        }
        if above.is_none() {
            if !w.block(q.up()).is_some_and(|t| {
                t.is_air()
                    || rock(&t.id) && t.full() && !t.falls && t.fluid == Fluid::None && !t.dangerous
            }) {
                return false;
            }
        } else if b.is_air() && above == Some(true) {
            return false;
        }
        above = Some(b.falls);
    }
    true
}

fn preview(
    w: &dyn BlockView,
    origin: BlockPos,
    dx: i32,
    dz: i32,
    budget: u32,
) -> Option<(u32, Vec<Move>)> {
    let mut moves = Vec::new();
    let mut hard = 0;
    for k in 1..=DEPTH {
        let to = origin.offset(k * dx, -k, k * dz);
        // Strip only sand above the opening. Never punch through a
        // gravity column or assume the player can reach an overhead cap.
        let mut high = 2;
        while w
            .block(to.offset(0, high + 1, 0))
            .is_some_and(|b| sand(&b.id))
        {
            high += 1;
            if high > 6 {
                return None;
            }
        }
        let mut breaks = Vec::new();
        for h in (0..=high).rev() {
            let q = to.offset(0, h, 0);
            let b = w.block(q)?;
            if b.is_air() {
                continue;
            }
            if rock(&b.id) {
                hard += 1;
            }
            breaks.push(q);
        }
        let m = Move {
            from: to.offset(-dx, 1, -dz),
            to,
            kind: MoveKind::Descend,
            cost: cost::WALK_ONE_BLOCK + cost::fall_ticks(1.),
            breaks,
            place: None,
            sprint: false,
        };
        if hard > budget || !valid(w, &m) {
            return None;
        }
        moves.push(m);
        // End at the first mineable wall. Its floor and roof must survive
        // both the stair and the first pickup. Do not mine underfoot.
        let face = to.offset(dx, 0, dz);
        if [face, face.up(), face.down()].iter().all(|q| {
            w.block(*q)
                .is_some_and(|b| b.id == "stone" && b.full() && b.breakable())
        }) && dry(w, face)
            && dry(w, face.up())
            && w.block(face.up().up()).is_some_and(|b| rock(&b.id))
        {
            return Some((hard, moves));
        }
    }
    None
}

pub(super) fn route(
    s: &Snapshot,
    w: &dyn BlockView,
    stage: &Json,
    heading: u32,
) -> Option<Vec<Move>> {
    let start = s.feet();
    if stage.s("goal") != Some("credits")
        || stage.b("freshWorld") != Some(true)
        || ["allowBreak", "allowPlace", "explore"]
            .iter()
            .any(|k| stage.b(k) == Some(false))
        || !s.integrated
        || !s.in_world
        || s.dead
        || s.creative
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.on_fire
        || s.gliding
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.using_item
        || s.screen_open
        || s.menu.is_some()
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || s.health < 14.
        || s.food < 15
        || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        || start.y < 48
        || s.count("crafting_table") == 0
        || s.inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short().ends_with("_pickaxe") && i.short() != "wooden_pickaxe")
        || s.count("furnace") > 0
        || s.count("cobblestone") >= 8
        || !w
            .block(start.down())
            .is_some_and(|b| sand(&b.id) || matches!(b.id.as_str(), "sandstone" | "red_sandstone"))
        || !crate::forage::safe(w, start)
        || !dry(w, start)
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.short_kind() == "player"
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 144.
        })
        || s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 5
        || !s
            .inventory
            .iter()
            .take(9)
            .any(|i| i.as_ref().is_none_or(|it| it.max_damage == 0))
    {
        return None;
    }
    let wear = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| i.short() == "wooden_pickaxe" && i.plain_pick)
        .filter_map(|i| i.durability_left())
        .max()?;
    // Reserve three stone for a replacement where the handles are
    // already in the pack. Otherwise fund a furnace as well.
    let reserve = if s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .any(|i| i.short() == "stick" && i.count >= 2)
    {
        3
    } else {
        11
    };
    let budget = wear.checked_sub(reserve)?;
    let mut best = None;
    for n in 0..4 {
        let (dx, dz) = AXES[(heading as usize + n) % 4];
        if let Some((cost, moves)) = preview(w, start, dx, dz, budget)
            && best
                .as_ref()
                .is_none_or(|(p, len, _): &(u32, usize, Vec<Move>)| {
                    (cost, moves.len()) < (*p, *len)
                })
            && !s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && moves
                        .iter()
                        .any(|m| m.to.center().distance_sqr(e.pos) < 100.)
            })
        {
            best = Some((cost, moves.len(), moves));
        }
    }
    best.map(|(_, _, moves)| moves)
}

pub(super) fn back(s: &Snapshot, w: &dyn BlockView, entry: &[BlockPos]) -> Option<Vec<Move>> {
    let i = entry.iter().position(|p| *p == s.feet())?;
    if i == 0 || !s.on_ground || !crate::forage::safe(w, s.feet()) {
        return None;
    }
    entry[..=i]
        .windows(2)
        .rev()
        .map(|pair| return_path::surface_step(s, w, pair[1], pair[0], MoveKind::Ascend))
        .collect()
}

// The bottom of an old dune stair can be mined out while gathering ore.
// Look for the *open risers* first. Approach their low end from the side
// so the horizontal cuts never remove any of the surviving treads.
pub(super) fn roof(w: &dyn BlockView, p: BlockPos) -> bool {
    (2..=4).any(|h| {
        w.block(p.offset(0, h, 0))
            .is_some_and(|b| matches!(b.id.as_str(), "sandstone" | "red_sandstone"))
    })
}

fn stable(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        rock(&b.id)
            && b.full()
            && b.standable()
            && !b.avoid_break
            && !b.falls
            && b.fluid == Fluid::None
    })
}

fn safe_cut(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.is_air() || b.breakable() && stable(w, p))
        && dry(w, p)
}

fn step(w: &dyn BlockView, from: BlockPos, to: BlockPos) -> Option<Move> {
    if !stable(w, from.down()) || !stable(w, to.down()) {
        return None;
    }
    let mut cells = vec![to.up(), to];
    let rise = to.y > from.y;
    if rise {
        cells = vec![from.up().up(), to, to.up()];
    }
    // Both ceilings must be fixed before any swing. A sand/gravel cap
    // cannot be safely stripped from below even when adjacent to the exit.
    for p in [from.offset(0, if rise { 3 } else { 2 }, 0), to.up().up()] {
        if !w.block(p).is_some_and(|b| b.is_air() || stable(w, p)) {
            return None;
        }
    }
    if !cells.iter().all(|&p| safe_cut(w, p)) {
        return None;
    }
    let breaks = cells
        .into_iter()
        .filter(|&p| w.block(p).is_some_and(|b| !b.is_air()))
        .collect();
    Some(Move {
        from,
        to,
        kind: if rise {
            MoveKind::Ascend
        } else {
            MoveKind::Traverse
        },
        cost: cost::WALK_ONE_BLOCK,
        breaks,
        place: None,
        sprint: false,
    })
}

pub(super) fn retain(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    if s.entities.iter().any(|e| {
        e.alive
            && (e.hostile || e.targeting_me || e.fuse_lit || e.is_player)
            && e.pos.distance_sqr(m.to.center()) < 64.
    }) {
        return false;
    }
    if m.kind == MoveKind::Pillar {
        return stable(w, m.from.down())
            && w.block(m.from).is_some_and(|b| {
                b.is_air()
                    || crate::inventory::is_throwaway(&b.id)
                        && b.full()
                        && b.standable()
                        && !b.falls
                        && b.fluid == Fluid::None
            })
            && [m.to, m.to.up(), m.to.up().up()]
                .into_iter()
                .all(|p| w.block(p).is_some_and(|b| b.is_air()) && dry(w, p));
    }
    if m.breaks.is_empty() {
        return support(w, m.to) && return_path::surface_step(s, w, m.from, m.to, m.kind).is_some();
    }
    step(w, m.from, m.to).is_some_and(|checked| checked.breaks.iter().all(|p| m.breaks.contains(p)))
}

fn stair(s: &Snapshot, w: &dyn BlockView, base: BlockPos, x: i32, z: i32) -> Option<Vec<Move>> {
    if !stable(w, base.down()) || !w.block(base).is_some_and(|b| b.is_air()) {
        return None;
    }
    let lift = Move {
        from: base,
        to: base.up(),
        kind: MoveKind::Pillar,
        cost: cost::PLACE_ONE_BLOCK + cost::jump_one_block(),
        breaks: vec![],
        place: Some(base),
        sprint: false,
    };
    if !retain(s, w, &lift) {
        return None;
    }
    let mut moves = vec![lift];
    let mut from = base.up();
    for i in 1..=10 {
        let to = from.offset(-x, 1, -z);
        if !support(w, to) {
            return None;
        }
        moves.push(return_path::surface_step(s, w, from, to, MoveKind::Ascend)?);
        if i >= 3
            && (i == 10 || !w.block(to.offset(-x, 0, -z)).is_some_and(|b| b.full()))
            && (2..=7).all(|h| w.block(to.offset(0, h, 0)).is_some_and(|b| b.is_air()))
        {
            return Some(moves);
        }
        from = to;
    }
    None
}

pub(super) fn rejoin(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Vec<Move>> {
    reconnect(s, w, stage, true)
}

pub(super) fn repair(s: &Snapshot, w: &dyn BlockView, stage: &Json) -> Option<Vec<Move>> {
    reconnect(s, w, stage, false)
}

fn reconnect(s: &Snapshot, w: &dyn BlockView, stage: &Json, side_cuts: bool) -> Option<Vec<Move>> {
    let start = s.feet();
    if !s.integrated
        || !s.in_world
        || !s.on_ground
        || s.creative
        || s.dead
        || s.screen_open
        || s.menu.is_some()
        || s.on_fire
        || s.gliding
        || s.in_water
        || s.in_lava
        || s.vehicle.is_some()
        || s.vehicle_id.is_some()
        || s.using_item
        || s.damage_taken > 0.
        || s.hurt_time > 0
        || s.health < 12.
        || s.food < 12
        || start.y < 48
        || !matches!(s.dimension.as_str(), "overworld" | "minecraft:overworld")
        || stage.s("goal") != Some("credits")
        || stage.b("freshWorld") != Some(true)
        || ["allowBreak", "allowPlace", "explore"]
            .iter()
            .any(|k| stage.b(k) == Some(false))
        || !stable(w, start.down())
        || !return_path::safe(s, w, start)
        || crate::inventory::throwaway_count(s) == 0
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
    {
        return None;
    }
    // Gathering the last stone can lower the original landing by one.
    // If we are already standing there, prove the entire open flight and
    // replace only that lost tread. A food request cannot start a side cut.
    if let Some(exit) = AXES.into_iter().find_map(|(x, z)| stair(s, w, start, x, z)) {
        return Some(exit);
    }
    if !side_cuts {
        return None;
    }
    let wear = s
        .inventory
        .iter()
        .take(36)
        .flatten()
        .filter(|i| {
            matches!(
                i.short(),
                "stone_pickaxe" | "iron_pickaxe" | "diamond_pickaxe" | "netherite_pickaxe"
            )
        })
        .filter_map(|i| i.durability_left())
        .max()?;
    let mut best = None;
    let mut cost = usize::MAX;
    for (x, z) in AXES {
        for rise in 0..=1 {
            for len in 3..=8 {
                let base = start.offset(x * len, rise, z * len);
                if !w.block(base).is_some_and(|b| b.is_air()) {
                    continue;
                }
                let Some(exit) = stair(s, w, base, x, z) else {
                    continue;
                };
                for side in [-1, 1] {
                    let at = |n, b| start.offset(x * n - z * b, rise, z * n + x * b);
                    let route = std::iter::once(at(1, 0))
                        .chain((1..=len).map(|n| at(n, side)))
                        .chain([base]);
                    let mut from = start;
                    let Some(mut path) = route
                        .map(|to| {
                            let m = step(w, from, to)?;
                            from = to;
                            retain(s, w, &m).then_some(m)
                        })
                        .collect::<Option<Vec<_>>>()
                    else {
                        continue;
                    };
                    let cuts = path.iter().map(|m| m.breaks.len()).sum::<usize>();
                    if cuts > 14 || cuts + 3 > wear as usize || cuts >= cost {
                        continue;
                    }
                    cost = cuts;
                    path.extend(exit.iter().cloned());
                    best = Some(path);
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    fn desert() -> (Snapshot, GridWorld, Json) {
        let mut w = GridWorld::flat();
        w.ground = 75;
        let mut s = Sim::new(w.clone(), BlockPos::new(0, 75, 0).bottom_center()).snapshot();
        s.integrated = true;
        s.food = 17;
        for (i, (id, count)) in [
            ("wooden_pickaxe", 1),
            ("stick", 2),
            ("oak_planks", 3),
            ("crafting_table", 1),
        ]
        .into_iter()
        .enumerate()
        {
            s.inventory[i] = Some(Item::new(id, count));
        }
        // S27 profile, four sand over twelve sandstone, then stone.
        for x in -24..=24 {
            for z in -24..=24 {
                if x != 0 && z != 0 {
                    continue;
                }
                for h in 1..=16 {
                    w.set(
                        s.feet().offset(x, -h, z),
                        if h <= 4 { "sand" } else { "sandstone" },
                    );
                }
            }
        }
        (
            s,
            w,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }

    #[test]
    fn supported_desert_stair_reaches_stone_and_returns_without_any_drop() {
        for (heading, (x, z)) in AXES.into_iter().enumerate() {
            let (mut s, mut w, stage) = desert();
            let mouth = s.feet();
            let flight = route(&s, &w, &stage, heading as u32).unwrap();
            let mut steps = vec![mouth];
            assert_eq!(flight.len(), 18);
            for m in &flight {
                assert_eq!(s.feet(), m.from);
                assert!(valid(&w, m));
                for &p in &m.breaks {
                    assert!(w.block(p.up()).is_some_and(|b| !b.falls));
                    assert_ne!(p, s.feet().down());
                    w.set(p, "air");
                    assert!(valid(&w, m));
                }
                s.pos = m.to.bottom_center();
                steps.push(m.to);
                let reverse = back(&s, &w, &steps).unwrap();
                assert_eq!(reverse.last().unwrap().to, mouth);
                assert!(
                    reverse
                        .iter()
                        .all(|m| m.breaks.is_empty() && m.place.is_none())
                );
            }
            assert_eq!(s.feet(), mouth.offset(18 * x, -18, 18 * z));
            assert_eq!(w.block(s.feet().offset(x, 0, z)).unwrap().id, "stone");
        }
    }

    #[test]
    fn desert_stair_stops_on_unauthorized_unstable_or_unfunded_terrain() {
        let (s, w, stage) = desert();
        let selected = route(&s, &w, &stage, 0).unwrap();
        for key in ["freshWorld", "allowBreak", "allowPlace", "explore"] {
            assert!(route(&s, &w, &stage.clone().with(key, false), 0).is_none());
        }
        for hazard in ["lava", "water", "air", "gravel", "chest", "suspicious_sand"] {
            let mut changed = w.clone();
            for (x, z) in AXES {
                changed.set(s.feet().offset(5 * x, -6, 5 * z), hazard);
            }
            assert!(!valid(&changed, &selected[4]));
            assert!(route(&s, &changed, &stage, 0).is_none(), "{hazard}");
        }
        let mut worn = s.clone();
        worn.inventory[0].as_mut().unwrap().damage = 40;
        assert!(route(&worn, &w, &stage, 0).is_none());
        let mut hungry = s.clone();
        hungry.food = 10;
        assert!(route(&hungry, &w, &stage, 0).is_none());
        let mut wet = w.clone();
        wet.set(s.feet().offset(4, -4, 1), "water");
        assert!(!valid(&wet, &selected[3]));
    }

    fn pocket(x: i32, z: i32) -> (Snapshot, GridWorld, Json) {
        let (mut s, _, stage) = desert();
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        s.inventory[1] = Some(Item::new("cobblestone", 17));
        let mut w = GridWorld::flat();
        w.ground = s.feet().y;
        let at = |a, b, h| s.feet().offset(a * x - b * z, h, a * z + b * x);
        // Vertical columns from a mined-out pocket and the adjacent
        // gallery. # is stone, S sandstone, s sand and . open air.
        for (b, columns) in [
            (
                0,
                [
                    "..SSSsss.",
                    "##SSSss..",
                    "##SSSs...",
                    "###SS....",
                    "#SSS.....",
                    "#.S......",
                    "#........",
                ],
            ),
            (
                1,
                [
                    "#SSSSssss",
                    "###SSSsss",
                    "##SSSssss",
                    "###SSSsss",
                    "###SSSsss",
                    "#.#SSSsss",
                    "#..SSSsss",
                ],
            ),
        ] {
            for (a, col) in columns.iter().enumerate() {
                for (h, id) in col.bytes().enumerate() {
                    w.set(
                        at(a as i32, b, h as i32),
                        match id {
                            b'#' => "stone",
                            b'S' => "sandstone",
                            b's' => "sand",
                            _ => "air",
                        },
                    );
                }
            }
        }
        (s, w, stage)
    }

    #[test]
    fn forage_repairs_one_mined_tread_and_follows_the_open_sandstone_flight() {
        for (x, z) in AXES {
            let (mut s, _, stage) = desert();
            s.inventory[..36].fill(None);
            for (slot, (id, n)) in [
                ("stone_pickaxe", 1),
                ("crafting_table", 1),
                ("cobblestone", 3),
                ("sandstone", 15),
                ("sand", 13),
                ("stick", 2),
                ("stone_axe", 1),
                ("wooden_pickaxe", 1),
                ("oak_planks", 1),
            ]
            .into_iter()
            .enumerate()
            {
                s.inventory[slot] = Some(Item::new(id, n));
            }
            let start = BlockPos::new(0, 55, 0);
            s.pos = start.bottom_center();
            s.food = 20;
            let mut w = GridWorld::flat();
            w.ground = 64;
            let at = |n: i32, y: i32| start.offset(n * x, y - 55, n * z);
            // O8 centre strip. A missing stone leaves the player one below
            // the flight. Its lower roof has a load of three sand blocks.
            for n in 0..=8 {
                for y in 55..=63 {
                    let id = match n {
                        0 if y <= 58 => "air",
                        1 if (57..=59).contains(&y) => "air",
                        0..=1 if y >= 61 => "sand",
                        2..=5 if y >= 56 + n => "air",
                        6..=8 if y >= (56 + n).min(63) => "air",
                        6..=8 if y >= 60 => "sand",
                        _ => "sandstone",
                    };
                    w.set(at(n, y), id);
                }
            }
            let mut brain = crate::brain::Brain::new("qa", "session".into());
            let reply = brain.call("agent.campaign_start", &stage, &s, &w);
            assert_eq!(reply.b("active"), Some(true), "{reply}");
            let mut campaign = brain.campaign.take().unwrap();
            campaign.last = Json::obj();
            let hint = Json::obj()
                .with("kind", "forage")
                .with("lookFor", vec!["melon", "hay_block"]);
            brain.scout(&mut campaign, &s, &w, &stage, &hint);
            assert_eq!(
                campaign.last.b("duneReturn"),
                Some(true),
                "{}",
                campaign.last
            );
            let path = &brain.nav.moves;
            assert_eq!(path.len(), 8);
            assert_eq!(path[0].kind, MoveKind::Pillar);
            assert_eq!(path[0].place, Some(start));
            assert!(brain.nav.settings.allow_place && !brain.nav.settings.allow_water);
            assert!(path.iter().all(|m| m.breaks.is_empty()));
            let mut live = w.clone();
            for m in path {
                assert!(retain(&s, &live, m));
                if let Some(p) = m.place {
                    live.set(p, "cobblestone");
                }
                assert!(retain(&s, &live, m));
                s.pos = m.to.bottom_center();
            }
            assert_eq!(s.feet(), at(7, 63));
            s.pos = start.bottom_center();
            for (q, id) in [
                (at(0, 58), "sandstone"),
                (at(2, 58), "water"),
                (at(6, 59), "air"),
            ] {
                let mut bad = w.clone();
                bad.set(q, id);
                assert!(repair(&s, &bad, &stage).is_none(), "{id} {q:?}");
            }
            assert!(repair(&s, &w, &stage.clone().with("allowPlace", false)).is_none());
            s.inventory[2] = None;
            s.inventory[3] = None;
            assert!(repair(&s, &w, &stage).is_none());
        }
    }

    #[test]
    fn campaign_preserves_the_exit_across_gravel_and_timber_handoffs() {
        let (s, w, stage) = pocket(-1, 0);
        for (ids, lake, handles, flint) in [
            (vec!["gravel"], true, false, true),
            (vec!["minecraft:gravel"], false, false, true),
            (vec!["oak_log", "warped_stem"], false, true, false),
            (vec!["birch_log", "crimson_stem"], false, false, false),
        ] {
            let mut brain = crate::brain::Brain::new("qa", "session".into());
            let reply = brain.call("agent.campaign_start", &stage, &s, &w);
            assert_eq!(reply.b("active"), Some(true), "{reply}");
            let mut campaign = brain.campaign.take().unwrap();
            campaign.last = Json::obj();
            let hint = Json::obj()
                .with("kind", "scout")
                .with("lookFor", ids)
                .with("seekLake", lake)
                .with("forFlint", flint)
                .with("returnForHandles", handles);
            brain.scout(&mut campaign, &s, &w, &stage, &hint);
            assert_eq!(campaign.last.b("duneReturn"), Some(true), "{hint}");
            assert_eq!(campaign.lake_legs, 0);
            assert_eq!(brain.nav.moves, rejoin(&s, &w, &stage).unwrap());
            assert!(!brain.nav.settings.allow_water && !brain.nav.settings.allow_parkour);
        }
    }

    #[test]
    fn sandstone_shoulder_rejoins_mined_stair_without_disturbing_sand() {
        for (x, z) in AXES {
            let (s, w, stage) = pocket(x, z);
            let at = |a, b, h| s.feet().offset(a * x - b * z, h, a * z + b * x);
            assert!(roof(&w, s.feet()));
            let path = rejoin(&s, &w, &stage).unwrap();
            assert_eq!(
                path.iter().filter_map(|m| m.place).collect::<Vec<_>>(),
                vec![at(6, 0, 1)]
            );
            assert_eq!(path.last().unwrap().to, at(0, 0, 8));
            assert_eq!(path.iter().map(|m| m.breaks.len()).sum::<usize>(), 12);
            let mut live = w.clone();
            for m in &path {
                assert!(retain(&s, &live, m));
                for &p in &m.breaks {
                    assert!(stable(&live, p));
                    assert!(!path.iter().any(|other| other.to.down() == p));
                    live.set(p, "air");
                    assert!(retain(&s, &live, m));
                }
                if let Some(p) = m.place {
                    live.set(p, "cobblestone");
                }
            }
            for (p, id) in [
                (at(1, 0, 3), "sand"),
                (at(3, 1, 3), "gravel"),
                (at(3, 1, 2), "chest"),
                (at(3, 2, 1), "water"),
                (at(6, 0, 0), "air"),
                (at(5, 0, 2), "air"),
                (at(4, 0, 3), "lava"),
            ] {
                let mut bad = w.clone();
                bad.set(p, id);
                assert!(rejoin(&s, &bad, &stage).is_none(), "{id} {p:?}");
            }
            for key in ["allowPlace", "allowBreak", "explore"] {
                assert!(rejoin(&s, &w, &stage.clone().with(key, false)).is_none());
            }
        }
    }
}
