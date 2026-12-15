//! A wood resupply can interrupt an iron prospect. Keep the last proven
//! landing, not a stale route through a changing mine.
use crate::blocks::{BlockView, Fluid};
use crate::geom::BlockPos;
use crate::path::{self, Goal, Move, MoveKind, PathContext};
use crate::snapshot::Snapshot;

#[derive(Default)]
pub(super) struct Revisit {
    site: Option<Site>,
}

struct Site {
    floor: BlockPos,
    dimension: String,
    tick: u64,
    millis: u64,
    boards: u32,
}

fn boards(s: &Snapshot) -> u32 {
    s.inventory
        .iter()
        .take(36)
        .flatten()
        .map(|i| {
            let name = i.short();
            if name.ends_with("_log") || matches!(name, "warped_stem" | "crimson_stem") {
                i.count * 4
            } else if name.ends_with("_planks") {
                i.count
            } else {
                0
            }
        })
        .sum()
}

fn clear(s: &Snapshot, p: BlockPos) -> bool {
    !s.entities.iter().any(|e| {
        e.alive
            && (e.hostile || e.targeting_me || e.fuse_lit)
            && e.pos.distance_sqr(p.center())
                < if e.targeting_me || e.fuse_lit {
                    144.
                } else {
                    36.
                }
    })
}

fn eligible(s: &Snapshot) -> bool {
    s.in_world
        && !s.creative
        && !s.dead
        && s.health > 0.
        && s.pos.is_finite()
        && matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        && !s.in_lava
        && !s.on_fire
        && !s.gliding
        && s.vehicle_id.is_none()
        && s.vehicle.is_none()
        && s.hurt_time == 0
        && s.damage_taken <= 0.
        && s.attacker.is_none()
        && clear(s, s.feet())
}

fn safe(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> bool {
    clear(s, p)
        && w.block(p.down()).is_some_and(|b| {
            b.full() && b.standable() && !b.falls && !b.climbable && b.fluid == Fluid::None
        })
        && [p, p.up()].into_iter().all(|q| {
            w.block(q).is_some_and(|b| {
                b.passable() && !b.climbable && b.fluid == Fluid::None && !b.id.ends_with("_portal")
            }) && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .into_iter()
                .all(|(x, z)| {
                    w.block(q.offset(x, 0, z))
                        .is_some_and(|b| !b.dangerous && b.fluid == Fluid::None)
                })
        })
}

fn standing(s: &Snapshot) -> bool {
    s.on_ground
        && !s.in_water
        && !s.eye_in_water
        && !s.screen_open
        && s.menu.is_none()
        && (s.pos.y - s.feet().y as f64).abs() < 0.05
}

impl Revisit {
    pub(super) fn observe(&mut self, s: &Snapshot) {
        if let Some(site) = &self.site
            && (site.dimension != s.dimension
                || s.tick < site.tick
                || s.millis < site.millis
                || s.tick - site.tick >= 3600
                || s.millis - site.millis >= 180_000
                || !eligible(s))
        {
            self.site = None;
        }
    }

    // Called only on a wood request during an underground return. Preserve
    // the original depth across intermediate turns and workshop handoffs.
    pub(super) fn remember(&mut self, s: &Snapshot, w: &dyn BlockView) {
        self.observe(s);
        if self.site.is_some()
            || !eligible(s)
            || !standing(s)
            || !safe(s, w, s.feet())
            || s.count("raw_iron") == 0
                && s.count("iron_ore") == 0
                && s.count("deepslate_iron_ore") == 0
        {
            return;
        }
        self.site = Some(Site {
            floor: s.feet(),
            dimension: s.dimension.clone(),
            tick: s.tick,
            millis: s.millis,
            boards: boards(s),
        });
    }

    // Only the first subsequent iron survey may claim this return. A changed
    // tunnel or depleted kit must fall through to normal exploration.
    pub(super) fn route(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Move>> {
        self.observe(s);
        let site = self.site.take()?;
        let start = s.feet();
        let stock = boards(s);
        if !standing(s)
            || s.health < 14.
            || s.food < 12
            || stock < 2
            || stock <= site.boards
            || start.y - site.floor.y < 8
            || start.dist_sqr(site.floor) > 96 * 96
            || !s.inventory.iter().take(36).flatten().any(|i| {
                i.count > 0
                    && matches!(
                        i.short(),
                        "stone_pickaxe"
                            | "copper_pickaxe"
                            | "iron_pickaxe"
                            | "diamond_pickaxe"
                            | "netherite_pickaxe"
                    )
                    && i.durability_left().is_some_and(|n| n > 6)
            })
            || !safe(s, w, start)
            || !safe(s, w, site.floor)
        {
            return None;
        }
        // Search uphill first. The narrow bottom has few branches, while
        // searching down from a broad surface can exhaust the node budget.
        let mut ctx = PathContext::new(w, &|_| None);
        ctx.allow_break = false;
        ctx.allow_place = false;
        ctx.allow_sprint = false;
        ctx.allow_water = false;
        ctx.allow_parkour = false;
        ctx.max_fall = 1;
        let path = path::plan(&ctx, site.floor, &Goal::Block(start), 4096);
        if !path.complete || path.moves.is_empty() || path.moves.len() > 96 {
            return None;
        }
        let walk = |m: &Move| {
            m.place.is_none()
                && m.breaks.is_empty()
                && !m.sprint
                && matches!(
                    m.kind,
                    MoveKind::Traverse | MoveKind::Diagonal | MoveKind::Ascend | MoveKind::Descend
                )
                && (m.to.y - m.from.y).abs() <= 1
        };
        let mut down = Vec::with_capacity(path.moves.len());
        let mut options = Vec::new();
        for up in path.moves.iter().rev() {
            if !walk(up) || !safe(s, w, up.from) {
                return None;
            }
            if up.kind == MoveKind::Diagonal
                && (!safe(s, w, BlockPos::new(up.to.x, up.from.y, up.from.z))
                    || !safe(s, w, BlockPos::new(up.from.x, up.from.y, up.to.z)))
            {
                return None;
            }
            ctx.neighbours(up.to, &mut options);
            let back = options.iter().find(|m| m.to == up.from && walk(m))?;
            down.push(back.clone());
        }
        Some(down)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item};

    fn mine() -> (Snapshot, GridWorld, BlockPos) {
        let mut w = GridWorld::flat();
        let low = BlockPos::new(0, 21, 0);
        for i in 0..43 {
            for dy in 0..=2 {
                w.set(low.offset(i, i + dy, 0), "air");
            }
        }
        let mut sim = Sim::new(w, low.bottom_center());
        sim.give(0, "stone_pickaxe", 1);
        sim.give(1, "raw_iron", 2);
        (sim.snapshot(), sim.world, low)
    }

    fn resupply(s: &mut Snapshot, low: BlockPos) {
        s.pos = low.offset(45, 43, 0).bottom_center();
        s.tick += 880;
        s.millis += 44_000;
        s.inventory[2] = Some(Item::new("acacia_log", 2));
        s.inventory[3] = Some(Item::new("acacia_planks", 2));
    }

    #[test]
    fn wood_resupply_returns_to_original_depth_once_without_edits() {
        let (mut s, w, low) = mine();
        let mut r = Revisit::default();
        r.remember(&s, &w);
        s.pos = low.offset(10, 10, 0).bottom_center();
        r.remember(&s, &w);
        resupply(&mut s, low);
        let moves = r.route(&s, &w).unwrap();
        assert_eq!(moves.first().unwrap().from, s.feet());
        assert_eq!(moves.last().unwrap().to, low);
        assert_eq!(
            moves.iter().filter(|m| m.kind == MoveKind::Descend).count(),
            43
        );
        assert!(
            moves
                .iter()
                .all(|m| m.breaks.is_empty() && m.place.is_none() && !m.sprint)
        );
        assert!(r.route(&s, &w).is_none());
    }

    #[test]
    fn flooded_blocked_or_guarded_mine_rejects_entire_walk() {
        for danger in ["water", "lava", "stone", "mob"] {
            let (mut s, mut w, low) = mine();
            let mut r = Revisit::default();
            r.remember(&s, &w);
            resupply(&mut s, low);
            let middle = low.offset(21, 21, 0);
            if danger == "mob" {
                s.entities.push(EntityInfo {
                    hostile: true,
                    alive: true,
                    pos: middle.center(),
                    ..Default::default()
                });
            } else {
                w.set(middle, danger);
            }
            assert!(r.route(&s, &w).is_none(), "{danger}");
            s.entities.clear();
            w.set(middle, "air");
            assert!(r.route(&s, &w).is_none());
        }
    }

    #[test]
    fn death_world_change_damage_or_expiry_forgets_the_mine() {
        for condition in ["death", "dimension", "left", "expired", "damage", "reset"] {
            let (mut s, w, low) = mine();
            let mut r = Revisit::default();
            s.tick = 10;
            r.remember(&s, &w);
            let mut interrupted = s.clone();
            match condition {
                "death" => interrupted.dead = true,
                "dimension" => interrupted.dimension = "minecraft:the_nether".into(),
                "left" => interrupted.in_world = false,
                "expired" => interrupted.millis = 180_000,
                "damage" => interrupted.hurt_time = 3,
                _ => interrupted.tick = 0,
            }
            r.observe(&interrupted);
            resupply(&mut s, low);
            assert!(r.route(&s, &w).is_none(), "{condition}");
        }
    }

    #[test]
    fn require_iron_evidence_usable_pick_and_actual_wood_gain() {
        for condition in ["no_ore", "spent_pick", "same_wood", "hungry"] {
            let (mut s, w, low) = mine();
            let mut r = Revisit::default();
            if condition == "no_ore" {
                s.inventory[1] = None;
            }
            if condition == "same_wood" {
                s.inventory[2] = Some(Item::new("oak_planks", 10));
            }
            r.remember(&s, &w);
            resupply(&mut s, low);
            if condition == "spent_pick" {
                s.inventory[0].as_mut().unwrap().damage = 130;
            }
            if condition == "hungry" {
                s.food = 7;
            }
            assert!(r.route(&s, &w).is_none(), "{condition}");
        }
    }
}
