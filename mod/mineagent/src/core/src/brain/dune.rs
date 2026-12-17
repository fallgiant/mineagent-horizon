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
}
