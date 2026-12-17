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
    issued: Option<(BlockPos, u64, u8)>,
    reached: bool,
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
        && !s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.targeting_me
                        || e.fuse_lit
                        || e.hostile && e.pos.distance_sqr(s.pos) < 24. * 24.)
        })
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
            || !clear(w, to.down())
            || !w.block(to.down().down()).is_some_and(|b| {
                !b.dangerous && !b.unsafe_floor && b.fluid == Fluid::None && !b.falls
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
    fn survey(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<BlockPos>> {
        let f = s.feet();
        let axis = apron(w, f)?;
        let budget = funded(s);
        let start = match self.survey {
            Some((p, _, t)) if p == f && s.tick < t => return None,
            Some((p, n, _)) if p == f && n <= 48 => n,
            _ => 1,
        };
        self.survey = Some((f, start + 2, s.tick + if start >= 47 { 200 } else { 1 }));
        // Two heights per poll bound the cost of a tall, shoreless pillar.
        for rise in start..start + 2 {
            for cw in [true, false] {
                let Some(mut path) = spiral::route(w, f, axis, cw, rise) else {
                    continue;
                };
                let launch = *path.last()?;
                let dir = (launch.x - axis.x, launch.z - axis.z);
                let used = path.iter().filter(|&&q| !stable(w, q)).count();
                let Some(left) = budget.checked_sub(used) else {
                    continue;
                };
                let Some(span) = shore::span(w, launch, dir, left) else {
                    continue;
                };
                path.extend(span);
                if path.iter().any(|p| {
                    s.entities
                        .iter()
                        .any(|e| e.alive && e.hostile && e.pos.distance_sqr(p.center()) < 144.)
                }) {
                    continue;
                }
                path.insert(0, f);
                return Some(path);
            }
        }
        None
    }

    // As soon as the first supports appear the generic fortress survey can
    // see a route back to the gate. Keep ownership until the verified shelf.
    pub(crate) fn underway(&self, s: &Snapshot) -> bool {
        !self.reached && ready(s) && self.route.contains(&s.feet())
            && self.route.last() != Some(&s.feet())
    }

    pub(crate) fn next(&mut self, s: &Snapshot, w: &dyn BlockView, back: bool) -> Option<Move> {
        if !ready(s) || !s.on_ground {
            return None;
        }
        let from = s.feet();
        if self.route.is_empty() {
            if back {
                return None;
            }
            self.route = self.survey(s, w)?;
        }
        let i = self.route.iter().position(|&q| q == from)?;
        if i + 1 == self.route.len() {
            self.reached = true;
        }
        if self.reached && !back {
            return None;
        }
        let j = if back { i.checked_sub(1)? } else { i + 1 };
        let to = *self.route.get(j)?;
        if !back && self.route[j..].iter().filter(|&&q| !stable(w, q)).count() > funded(s) {
            return None;
        }
        if s.entities
            .iter()
            .any(|e| e.alive && e.short_kind() != "item" && e.pos.distance_sqr(to.center()) < 2.25)
        {
            return None;
        }
        let m = step(w, from, to, !back)?;
        let n = match self.issued {
            Some((p, t, n)) if p == from && s.tick.saturating_sub(t) < 180 => {
                if n >= 3 {
                    return None;
                }
                n + 1
            }
            _ => 1,
        };
        self.issued = Some((from, s.tick, n));
        Some(m)
    }

    pub(crate) fn valid(&self, s: &Snapshot, w: &dyn BlockView, m: &Move) -> bool {
        if !ready(s) || !stable(w, m.from) || !clear(w, m.to) || !clear(w, m.to.up()) {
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
            assert!(a.underway(&s));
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
        assert!(!a.underway(&s));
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
