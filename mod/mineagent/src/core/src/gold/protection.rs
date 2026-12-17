//! Optional local boots before the first fortress. Search the dry walkable
//! component only. A distant ore is never a mining authorization.
use super::*;
use crate::path::{Move, MoveKind, cost};
use std::collections::{HashSet, VecDeque};

pub(super) fn authorized(s: &Snapshot, plan: &Json) -> bool {
    plan.b("freshWorld") == Some(true)
        && solo(s)
        && s.health >= 16.
        && s.food >= 16
        && s.damage_taken <= 0.
        && !s.entities.iter().any(|e| {
            e.alive
                && matches!(e.short_kind(), "piglin" | "piglin_brute")
                && e.pos.distance_sqr(s.pos) < 16. * 16.
        })
}

fn solo(s: &Snapshot) -> bool {
    s.integrated
        && s.in_world
        && !s.creative
        && !s.dead
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "the_nether" | "minecraft:the_nether")
        && s.players
            .iter()
            .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s
            .entities
            .iter()
            .any(|e| e.is_player || e.short_kind() == "player")
}

pub(crate) fn safe_pin(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    solo(s)
        && s.health >= 16.
        && s.food >= 16
        && s.damage_taken <= 0.
        && !wearing(s)
        && ore_pin(s, w, p, true)
}

fn clear(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p)
        .is_some_and(|b| b.passable() && !suspect(&b) && b.id != "nether_portal")
}

fn tread(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p.down())
        .is_some_and(|b| b.standable() && b.full() && !suspect(&b))
        && clear(w, p)
        && clear(w, p.up())
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(dx, dz)| {
                (-1..=1).all(|dy| w.block(p.offset(dx, dy, dz)).is_some_and(|b| !suspect(&b)))
            })
}

// Both directions must fit. Never use an uncontrolled drop or a diagonal
// that clips the corner of a wall.
fn edges(w: &dyn BlockView, p: BlockPos) -> impl Iterator<Item = Move> + '_ {
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .filter_map(move |(dx, dz)| {
            for dy in [0, 1, -1] {
                let q = p.offset(dx, dy, dz);
                if !tread(w, q)
                    || (dy != 0 && !clear(w, if dy > 0 { p.up().up() } else { q.up().up() }))
                {
                    continue;
                }
                let kind = match dy {
                    1 => MoveKind::Ascend,
                    -1 => MoveKind::Descend,
                    _ => MoveKind::Traverse,
                };
                return Some(Move {
                    from: p,
                    to: q,
                    kind,
                    breaks: vec![],
                    place: None,
                    sprint: false,
                    cost: cost::WALK_ONE_BLOCK,
                });
            }
            None
        })
}

impl Drop {
    // A floor nugget settles one level down, outside ordinary pickup height.
    // Enter only the single observed cut and only with an intact exit.
    pub(super) fn floor_pickup(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if self.steps != 0
            || !self.floor
            || !solo(s)
            || !tread(w, s.feet())
            || piglins_near(s, self.ore)
            || !w.block(self.ore)?.is_air()
            || !edges(w, s.feet()).any(|m| m.to == self.ore && m.kind == MoveKind::Descend)
            || !s.entities.iter().any(|e| {
                e.alive
                    && e.short_kind() == "item"
                    && !self.old.contains(&e.id)
                    && e.pos.is_finite()
                    && e.pos.block() == self.ore
                    && crate::combat::line_of_sight(w, s.eye(), e.pos)
            })
        {
            return None;
        }
        self.steps = 1;
        let mut step = walk(self.ore);
        step.1.set("maxFall", 1);
        Some(step)
    }
}

impl Gold {
    pub(super) fn protect_ore(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        plan: &Json,
    ) -> Option<Step> {
        let f = s.feet();
        if s.tick < self.next_probe
            || self.ores >= 16
            || !replaceable(s, 36)
            || piglins_near(s, f)
            || !tread(w, f)
            || !(stock(s, "crafting_table") > 0 && plan.b("allowPlace") == Some(true)
                || table(s, w, plan))
            || workshop::find_recipe(s, "golden_boots").is_none()
            || s.inventory.iter().take(36).filter(|i| i.is_none()).count()
                + usize::from(stock(s, NUGGET) > 0)
                + usize::from(stock(s, INGOT) > 0)
                < 3
        {
            return None;
        }
        self.next_probe = s.tick + 12;
        let mut queue = VecDeque::from([(f, None, 0)]);
        let mut seen = HashSet::from([f]);
        let mut stance = s.clone();
        while let Some((q, first, n)) = queue.pop_front() {
            if seen.len() > 144 {
                break;
            }
            if q != f {
                stance.pos = q.bottom_center();
            }
            if piglins_near(&stance, q) || !calm(&stance) {
                continue;
            }
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                for dy in [0, 1, -1] {
                    let p = q.offset(dx, dy, dz);
                    if !w.block(p).is_some_and(|b| b.id == "nether_gold_ore")
                        || !safe_pin(&stance, w, p)
                    {
                        continue;
                    }
                    let Some(step): Option<&Move> = first.as_ref() else {
                        self.next_probe = 0;
                        return self.mine(s, p);
                    };
                    let face = if dy < 0 {
                        p.up()
                            .bottom_center()
                            .add(crate::geom::Vec3::new(0., -0.01, 0.))
                    } else {
                        p.center()
                    };
                    if !interact::clear_pick_in_reach(w, s.eye(), p, face, 10.) {
                        continue;
                    }
                    self.defense_walks += 1;
                    self.next_probe = 0;
                    let mut order = walk(step.to);
                    order.1.set("maxFall", 1);
                    return Some(order);
                }
            }
            if n < MAX_STEPS && self.defense_walks < 24 {
                for step in edges(w, q) {
                    if seen.insert(step.to) {
                        queue.push_back((step.to, first.clone().or(Some(step)), n + 1));
                    }
                }
            }
        }
        None
    }
}

fn exposed(s: &Snapshot, w: &dyn BlockView, e: &crate::snapshot::EntityInfo) -> bool {
    e.alive
        && e.pos.is_finite()
        && e.health.is_none_or(|h| h > 0.)
        && matches!(e.short_kind(), "piglin" | "piglin_brute")
        && !crate::progression::neutral_piglin(s, e)
        && e.pos.distance_sqr(s.pos) < 16. * 16.
        && (e.targeting_me
            || s.attacker == Some(e.id)
            || crate::combat::line_of_sight(w, s.eye(), e.eye()))
}

pub(crate) fn danger(s: &Snapshot, w: &dyn BlockView) -> bool {
    solo(s) && s.entities.iter().any(|e| exposed(s, w, e))
}

pub(crate) fn retreat_safe(s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
    if !m.breaks.is_empty()
        || m.place.is_some()
        || !edges(w, m.from).any(|step| step.to == m.to && step.kind == m.kind)
    {
        return false;
    }
    spacing(s, m, false)
        || spacing(s, m, true)
            && s.entities
                .iter()
                .any(|e| e.pos.distance_sqr(m.from.bottom_center()) < 36. && exposed(s, w, e))
}

fn spacing(s: &Snapshot, m: &Move, flank: bool) -> bool {
    let from = m.from.bottom_center();
    let to = m.to.bottom_center();
    s.entities
        .iter()
        .filter(|e| {
            e.alive
                && e.pos.is_finite()
                && (e.hostile
                    || e.fuse_lit
                    || e.targeting_me
                    || matches!(e.short_kind(), "piglin" | "piglin_brute"))
        })
        .all(|e| {
            let d = to.distance_sqr(e.pos);
            let old = from.distance_sqr(e.pos);
            // Keep closing threats, brutes and other mobs under the usual
            // rule. A flanking step can concede at most one block to an
            // ordinary piglin outside the six-block danger zone.
            if flank
                && old >= 36.
                && d >= 36.
                && e.short_kind() == "piglin"
                && !e.targeting_me
                && s.attacker != Some(e.id)
                && !e.fuse_lit
                && m.to.y == m.from.y
            {
                return true;
            }
            (d >= 16. * 16. || d >= old) && (d >= 36. || d > old)
        })
}

pub(crate) fn retreat(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
    if !s.on_ground || !tread(w, s.feet()) {
        return None;
    }
    let enemies: Vec<_> = s
        .entities
        .iter()
        .filter(|e| exposed(s, w, e))
        .map(|e| e.pos)
        .collect();
    if enemies.is_empty() {
        return None;
    }
    let distance = |p: BlockPos| {
        enemies
            .iter()
            .map(|e| p.bottom_center().distance_sqr(*e))
            .fold(f64::INFINITY, f64::min)
    };
    let mut best = distance(s.feet());
    let mut result = None;
    let mut queue = VecDeque::from([(s.feet(), vec![])]);
    let mut seen = HashSet::from([s.feet()]);
    while let Some((p, path)) = queue.pop_front() {
        if seen.len() > 96 {
            break;
        }
        for step in edges(w, p) {
            let q = step.to;
            if seen.contains(&q) || !spacing(s, &step, false) {
                continue;
            }
            seen.insert(q);
            let mut moves = path.clone();
            moves.push(step);
            let d = distance(q);
            if d >= 18. * 18. {
                return Some(moves);
            }
            if d > best {
                best = d;
                result = Some(moves.clone());
            }
            if moves.len() < 8 {
                queue.push_back((q, moves));
            }
        }
    }
    // Several piglins can surround a portal or a crimson forest clearing.
    // Prefer the full strict retreat. If every direction loses distance to
    // one of the outer ring, open space from the nearest piglin for one
    // flat step and reconsider the live pack before moving any farther.
    if result.is_none() && best < 36. {
        for step in edges(w, s.feet()) {
            let d = distance(step.to);
            if d > best && spacing(s, &step, true) {
                best = d;
                result = Some(vec![step]);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::EntityInfo,
    };

    fn surrounded() -> (Snapshot, GridWorld) {
        let w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.integrated = true;
        s.dimension = "minecraft:the_nether".into();
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        s.inventory[1] = Some(Item::new("bucket", 1));
        s.inventory[2] = Some(Item::new("cooked_porkchop", 1));
        s.inventory[38] = Some(Item::new("iron_chestplate", 1));
        s.inventory[40] = Some(Item::new("shield", 1));
        // Rounded relative bearings of the six piglins in a crimson forest.
        for (id, (x, y, z)) in [
            (0., 1., 5.),
            (3.7, 3.28, -5.1),
            (-4.6, 2., 6.2),
            (-2.1, 4., -7.1),
            (-10.4, 3., -3.3),
            (-12.7, 3., 4.),
        ]
        .into_iter()
        .enumerate()
        {
            s.entities.push(EntityInfo {
                id: id as i32 + 1,
                kind: "piglin".into(),
                hostile: true,
                pos: s.pos.add(Vec3::new(x, y, z)),
                alive: true,
                height: 1.9,
                width: 0.6,
                ..Default::default()
            });
        }
        (s, w)
    }

    #[test]
    fn surrounded_scout_flanks_once_then_rechecks_live_piglins() {
        let (mut s, mut w) = surrounded();
        // Three sides of the pocket rise by one. Only the east step is level.
        for (x, z) in [(-1, 0), (0, -1), (0, 1)] {
            w.set(s.feet().offset(x, 0, z), "crimson_nylium");
        }
        assert!(edges(&w, s.feet()).all(|m| !spacing(&s, &m, false)));
        let path = retreat(&s, &w).unwrap();
        assert_eq!(path.len(), 1);
        let m = &path[0];
        assert_eq!(m.to, s.feet().offset(1, 0, 0));
        assert!(retreat_safe(&s, &w, m));
        s.entities[1].targeting_me = true;
        assert!(!retreat_safe(&s, &w, m));
        s.entities[1].targeting_me = false;
        s.entities[1].kind = "piglin_brute".into();
        assert!(!retreat_safe(&s, &w, m));
        s.entities[1].kind = "piglin".into();
        let old = s.entities[1].pos;
        s.entities[1].pos = s.pos.add(Vec3::new(5., 0., -4.));
        assert!(!retreat_safe(&s, &w, m));
        s.entities[1].pos = old;
        w.set(m.to.down(), "lava");
        assert!(!retreat_safe(&s, &w, m));
    }

    #[test]
    fn keep_direct_retreat_when_it_is_available() {
        let (mut s, w) = surrounded();
        s.entities.truncate(1);
        let path = retreat(&s, &w).unwrap();
        assert!(path.len() > 1);
        assert!(path.iter().all(|m| spacing(&s, m, false)));
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        assert!(retreat(&s, &w).is_none());
    }
}
