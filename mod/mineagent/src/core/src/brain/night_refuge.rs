use super::*;
#[derive(Default)]
pub(super) struct Refuge {
    next: u64,
    retry: u64,
    attempts: u8,
    cutting: Option<(BlockPos, u64)>,
}
impl Refuge {
    pub(super) fn has_walkout(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        self.attempts < 3 && s.tick >= self.retry && retreat(s, w).is_some()
    }
}

impl BedSupply {
    pub(in super::super) fn pause(&mut self, s: &Snapshot, stage: &Json) -> bool {
        if !s.integrated
            || !ready(s)
            || stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("allowPlace") == Some(false)
            || s.tick < self.retry
            || self.owned.is_some()
            || s.tick < self.refuge.next
        {
            return false;
        }
        let bed = portable(s) > 0;
        let wool = s
            .inventory
            .iter()
            .take(36)
            .flatten()
            .any(|i| i.short().ends_with("_wool") && i.count >= 3);
        let opportunity = match (s.day_time, s.can_sleep_now) {
            (Some(12000..24000), Some(true)) => bed || wool || self.cover.opportunity(s, stage),
            (Some(10500..13000), Some(false)) => !bed && wool,
            (Some(0..12000), Some(false)) => {
                !bed && !wool
                    && stage.b("endBeds") != Some(false)
                    // Daylight work can only use a sheep with shears or
                    // the first-bed hunt's station and weapon. An empty
                    // starter inventory cannot act on this sighting.
                    && (s.count("shears") > 0 || s.count("crafting_table") > 0
                        && s.inventory.iter().take(36).flatten()
                            .any(|i| crate::inventory::attack_damage(i.short()) >= 5.))
                    && s.entities.iter().any(|e| {
                        e.alive && e.short_kind() == "sheep" && e.pos.distance_sqr(s.pos) <= 16.
                    })
            }
            _ => false,
        };
        if opportunity {
            self.refuge.next = s.tick + 200;
        }
        opportunity
    }
    // Favor a dry escape over construction. Dig only when the whole aisle
    // and a viable sleeping site are already known and no threats are nearby.
    pub(super) fn refuge_step(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        stage: &Json,
    ) -> Option<Step> {
        if !s.integrated
            || !ready(s)
            || stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || stage.b("allowPlace") == Some(false)
            || s.tick < self.retry
            || s.tick < self.refuge.retry
            || self.owned.is_some()
            || self.pending.is_some()
            || self.aim.is_some()
            || self.clicks >= 3
            || s.food < 14
            || s.health < 14.
            || s.can_sleep_now != Some(true)
            || !s.day_time.is_some_and(|t| (12000..22200).contains(&t))
            || portable(s) == 0
            || s.count("ender_pearl") + s.count("blaze_rod") + s.count("ender_eye") > 0
            || !w
                .block(s.feet().down())
                .is_some_and(|b| b.full() && b.standable() && !b.falls)
        {
            return None;
        }
        let quiet = safe(s);
        if quiet && site(s, w).is_some() {
            self.refuge.cutting = None;
            return None;
        }
        if self.refuge.cutting.is_none()
            && self.refuge.attempts < 3
            && let Some(p) = retreat(s, w)
        {
            self.refuge.attempts += 1;
            self.refuge.retry = s.tick + 80;
            self.status = Some("seeking_sleep_site");
            return Some(Step::Tool(
                "baritone.goto",
                Json::obj()
                    .with("x", p.x)
                    .with("y", p.y)
                    .with("z", p.z)
                    .with("radius", 0)
                    .with("allowBreak", false)
                    .with("allowPlace", false)
                    .with("allowWater", false)
                    .with("allowParkour", false)
                    .with("maxFall", 1)
                    .with("allowSprint", !quiet)
                    .with("avoidHostiles", true),
            ));
        }
        if !quiet || stage.b("allowBreak") == Some(false) || self.refuge.attempts >= 3 {
            self.refuge.cutting = None;
            return None;
        }
        let (base, start) = *self.refuge.cutting.get_or_insert((s.feet(), s.tick));
        if s.feet() == base
            && s.tick.saturating_sub(start) < 240
            && let Some(p) = cut(s, w)
        {
            self.status = Some("clearing_sleep_site");
            return Some(Step::Input(interact::break_block(s, w, p)));
        }
        self.refuge.attempts += 1;
        self.refuge.cutting = None;
        self.refuge.retry = s.tick + 200;
        None
    }
}

const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn retreat(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let threats: Vec<_> = s
        .entities
        .iter()
        .filter(|e| {
            e.alive
                && (e.hostile
                    || e.targeting_me
                    || e.fuse_lit
                    || matches!(
                        e.short_kind(),
                        "arrow" | "fireball" | "small_fireball" | "trident"
                    ))
        })
        .collect();
    if threats.iter().any(|e| {
        !e.pos.is_finite()
            || e.pos.distance_sqr(s.pos) < 100.
            || e.pos.distance_sqr(s.pos) < 256.
                && !matches!(
                    e.short_kind(),
                    "zombie" | "husk" | "zombie_villager" | "spider"
                )
    }) {
        return None;
    }
    let mut view = s.clone();
    let mut best = None;
    for (x, z) in DIRS {
        for n in 1..=10 {
            let p = s.feet().offset(n * x, 0, n * z);
            let pos = p.bottom_center();
            if !w.block(p.down()).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && !b.falls
                    && b.fluid == Fluid::None
                    && !b.id.ends_with("ice")
            }) || ![p, p.up()]
                .into_iter()
                .all(|q| w.block(q).is_some_and(|b| b.is_air()))
                || threats
                    .iter()
                    .any(|e| e.pos.distance_sqr(pos) < e.pos.distance_sqr(s.pos).min(18. * 18.))
            {
                break;
            }
            if threats.iter().any(|e| e.pos.distance_sqr(pos) < 18. * 18.) {
                continue;
            }
            view.pos = pos;
            if site(&view, w).is_some() {
                if best.is_none_or(|(d, _)| n < d) {
                    best = Some((n, p));
                }
                break;
            }
        }
    }
    best.map(|(_, p)| p)
}

struct Cleared<'a>(&'a dyn BlockView, &'a [BlockPos]);
impl BlockView for Cleared<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        if self.1.contains(&p) {
            Some(crate::blocks::BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
}
fn cut(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
    let mut best = None;
    for (x, z) in DIRS {
        let mut cells = Vec::new();
        let mut total = 0.;
        for n in 1..=3 {
            let q = s.feet().offset(n * x, 0, n * z);
            for p in [q.up(), q] {
                let b = w.block(p)?;
                if b.is_air() {
                    continue;
                }
                let cost = crate::inventory::route_break_ticks(s, &b);
                if !matches!(
                    b.id.as_str(),
                    "stone"
                        | "dirt"
                        | "grass_block"
                        | "tuff"
                        | "andesite"
                        | "granite"
                        | "diorite"
                        | "deepslate"
                ) || !b.breakable()
                    || b.falls
                    || b.dangerous
                    || !cost.is_some_and(|t| t <= 42.)
                    || w.block(p.up()).is_none_or(|above| {
                        above.falls || above.dangerous || above.fluid != Fluid::None
                    })
                {
                    total = f64::INFINITY;
                    continue;
                }
                total += cost?;
                cells.push(p);
            }
        }
        if total > 180. || cells.is_empty() || best.is_some_and(|(cost, _)| cost <= total) {
            continue;
        }
        let preview = Cleared(w, &cells);
        if site(s, &preview).is_some_and(|a| a.head == s.feet().offset(3 * x, 0, 3 * z))
            && interact::exposed_hit(w, s.eye(), cells[0]).is_some()
            && interact::reachable(s, cells[0])
        {
            best = Some((total, cells[0]));
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        geom::Vec3,
        sim::{GridWorld, Sim},
        snapshot::{EntityInfo, Item},
    };
    fn fixture() -> (Snapshot, GridWorld, Json) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.day_time = Some(13000);
        s.integrated = true;
        s.block_reach = 4.5;
        s.can_sleep_now = Some(true);
        s.inventory[0] = Some(Item::new("stone_pickaxe", 1));
        s.inventory[1] = Some(Item::new("white_bed", 1));
        (
            s,
            sim.world,
            Json::obj().with("goal", "credits").with("freshWorld", true),
        )
    }
    #[test]
    fn daylight_sheep_does_not_interrupt_empty_handed_gathering() {
        let (mut s, _, stage) = fixture();
        s.day_time = Some(1481);
        s.can_sleep_now = Some(false);
        s.inventory.fill(None);
        s.entities.push(EntityInfo {
            kind: "minecraft:sheep".into(),
            alive: true,
            pos: Vec3::new(2.5, 64., 0.5),
            ..Default::default()
        });
        let mut b = BedSupply::default();
        assert!(!b.pause(&s, &stage));
        s.inventory[0] = Some(Item::new("crafting_table", 1));
        assert!(!b.pause(&s, &stage));
        s.inventory[1] = Some(Item::new("stone_axe", 1));
        assert!(b.pause(&s, &stage));
        s.inventory.fill(None);
        s.inventory[0] = Some(Item::new("shears", 1));
        assert!(BedSupply::default().pause(&s, &stage));
    }
    #[test]
    fn walks_out_of_monster_range_without_editing_or_repeated_orders() {
        let (mut s, w, stage) = fixture();
        s.entities.push(EntityInfo {
            kind: "minecraft:zombie".into(),
            alive: true,
            hostile: true,
            pos: Vec3::new(-10.5, 64., 0.5),
            ..Default::default()
        });
        let mut b = BedSupply::default();
        assert!(b.pause(&s, &stage));
        assert!(!b.pause(&s, &stage));
        let Some(Step::Tool("baritone.goto", a)) = b.tick(&s, &w, &stage, true) else {
            panic!("no retreat")
        };
        assert!(a.i("x").unwrap() >= 7);
        assert_eq!(a.b("allowBreak"), Some(false));
        assert_eq!(a.b("allowPlace"), Some(false));
        assert!(b.tick(&s, &w, &stage, true).is_none());
        s.entities[0].kind = "minecraft:skeleton".into();
        assert!(BedSupply::default().tick(&s, &w, &stage, true).is_none());
    }
    #[test]
    fn excavates_a_proven_aisle_only_with_permission_and_a_stable_roof() {
        let (s, mut w, stage) = fixture();
        for (x, z) in DIRS {
            for n in 1..=3 {
                let p = s.feet().offset(n * x, 0, n * z);
                w.set(p, "stone");
                w.set(p.up(), "stone");
                if x != 1 {
                    w.set(p.up().up(), "gravel");
                }
            }
        }
        assert!(
            BedSupply::default()
                .tick(&s, &w, &stage.clone().with("allowBreak", false), true)
                .is_none()
        );
        let mut b = BedSupply::default();
        assert!(matches!(b.tick(&s, &w, &stage, true), Some(Step::Input(_))));
        assert_eq!(b.status, Some("clearing_sleep_site"));
        let hazard = s.feet().offset(3, 2, 0);
        w.set(hazard, "gravel");
        assert!(b.tick(&s, &w, &stage, true).is_none());
        w.set(hazard, "air");
        for _ in 0..6 {
            let p = cut(&s, &w).unwrap();
            assert!(p.x > 0);
            w.set(p, "air");
        }
        assert!(site(&s, &w).is_some());
    }
}
