//! Optional rear-row preparation from the actual approach stance. A virtual
//! clearance proves that the work is worthwhile but never authorizes a pour.
use super::*;

type Cut = (BlockPos, String);
struct Clear<'a>(&'a dyn BlockView, &'a [Cut]);
impl BlockView for Clear<'_> {
    fn block(&self, p: BlockPos) -> Option<crate::blocks::BlockInfo> {
        if self.1.iter().any(|(q, _)| *q == p) {
            Some(crate::blocks::BlockInfo::air())
        } else {
            self.0.block(p)
        }
    }
    fn min_y(&self) -> i32 {
        self.0.min_y()
    }
    fn max_y(&self) -> i32 {
        self.0.max_y()
    }
}

fn soil(id: &str) -> bool {
    matches!(id, "dirt" | "coarse_dirt" | "grass_block")
}
fn ground(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        b.full()
            && b.standable()
            && b.fluid == Fluid::None
            && (soil(&b.id)
                || matches!(
                    b.id.as_str(),
                    "stone" | "andesite" | "granite" | "diorite" | "clay" | "podzol"
                ))
    })
}

pub(super) enum Action {
    Input(Step),
    Ready(Box<edge::Run>),
}
use Action::{Input, Ready};
pub(super) struct Grade {
    start: BlockPos,
    dir: (i32, i32),
    pending: Vec<Cut>,
    cleared: Vec<BlockPos>,
    since: u64,
    swing: Option<u64>,
}
impl Grade {
    // Coordinates relative to the rear approach. Forward two is lava,
    // forward one is the untouched walking and bucket row.
    fn at(&self, x: i32, z: i32) -> BlockPos {
        let (a, b) = self.dir;
        self.start.offset(x * b + z * a, 0, z * b - x * a)
    }
    fn cells(&self, s: &Snapshot, w: &dyn BlockView) -> Option<Vec<Cut>> {
        let mut out = Vec::new();
        if s.feet() != self.start
            || !s.vel.is_finite()
            || s.pos.add(s.vel.horizontal().scale(3.)).block() != self.start
            || s.food < 16
            || s.damage_taken > 0.
            || s.hurt_time > 0
            || s.gliding
            || s.eye_in_water
            || !air(w, self.start)
            || !air(w, self.start.up())
            || !ground(w, self.start.down())
            || !air(w, self.at(0, -1))
            || !air(w, self.at(0, -1).up())
            || !ground(w, self.at(0, -1).down())
        {
            return None;
        }
        for x in -1..=2 {
            if !source(w, self.at(x, 2).down(), false) || !ground(w, self.at(x, 1).down()) {
                return None;
            }
        }
        // Reject unknown surroundings, fluids, structures and hanging blocks.
        // An empty retreat behind our feet stays untouched throughout.
        for x in -2..=3 {
            for z in -1..=1 {
                let p = self.at(x, z);
                if !ground(w, p.down()) || !air(w, p.up()) {
                    return None;
                }
                let b = w.block(p)?;
                if b.is_air() {
                    continue;
                }
                if !soil(&b.id)
                    || !b.breakable()
                    || !b.full()
                    || z != 0
                    || !matches!(x, -1 | 1 | 2)
                    || out.len() >= 2
                    || !crate::interact::reachable(s, p)
                    || s.entities.iter().any(|e| {
                        e.alive
                            && e.short_kind() != "item"
                            && (e.aabb().intersects(&Aabb::block(p))
                                || e.aabb().intersects(&Aabb::block(p.up())))
                    })
                {
                    return None;
                }
                out.push((p, b.id));
            }
        }
        out.sort_by_key(|(p, _)| p.dist_sqr(self.start));
        Some(out)
    }
    fn matches(&self, hint: &Json) -> bool {
        hint.get("observedAt") == Some(&Json::from(self.at(0, 1).arr()))
            && hint.get("base") == Some(&Json::from(self.at(-1, 2).down().arr()))
    }
    fn worthwhile(&self, s: &Snapshot, w: &dyn BlockView) -> bool {
        edge::hint(s, &Clear(w, &self.pending)).is_some_and(|h| self.matches(&h))
    }
    // Called only after a failed clean preview. One projected bank at most.
    pub(super) fn find(s: &Snapshot, w: &dyn BlockView) -> Option<Self> {
        edge::kit(s, false)?;
        if s.inventory.iter().take(36).filter(|i| i.is_none()).count() < 3 {
            return None;
        }
        for dir in DIR {
            let mut g = Self {
                start: s.feet(),
                dir,
                pending: vec![],
                cleared: vec![],
                since: s.tick,
                swing: None,
            };
            if !source(w, g.at(0, 2).down(), false) {
                continue;
            }
            let Some(cells) = g.cells(s, w) else { continue };
            let Some((q, _)) = cells.first() else {
                continue;
            };
            crate::interact::exposed_hit(w, s.eye(), *q)?;
            g.pending = cells;
            return g.worthwhile(s, w).then_some(g);
        }
        None
    }
    pub(super) fn hint(&self) -> Json {
        Json::obj()
            .with("kind", "speedcast")
            .with(
                "gradeRear",
                self.pending
                    .iter()
                    .map(|(p, id)| xyz(*p).with("expected", id.as_str()))
                    .collect::<Vec<_>>(),
            )
            .with("observedAt", self.at(0, 1).arr())
            .with("base", self.at(-1, 2).down().arr())
    }
    pub(super) fn report(&self, status: &str) -> Json {
        self.hint()
            .with("status", status)
            .with("confirmedCuts", self.cleared.len())
            .with("started", self.since)
    }
    pub(super) fn authorizes(&self, p: BlockPos, id: &str) -> bool {
        self.swing.is_some()
            && self
                .pending
                .first()
                .is_some_and(|(q, name)| *q == p && name == id)
    }
    pub(super) fn poll(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Action> {
        edge::kit(s, false)?;
        if s.tick.checked_sub(self.since)? > 120 || self.cleared.iter().any(|p| !air(w, *p)) {
            return None;
        }
        let live = self.cells(s, w)?;
        let (q, id) = self.pending.first()?;
        let q = *q;
        if air(w, q) {
            let age = s.tick.checked_sub(self.swing?)?;
            if age == 0 || live != self.pending[1..] {
                return None;
            }
            if s.sneaking || (s.eye_height > 0. && s.eye_height < 1.5) {
                return (age < 45).then(|| Input(pause()));
            }
            self.cleared.push(q);
            self.pending = live;
            self.swing = None;
            if self.pending.is_empty() {
                // Obtain an independent live plan and repeat the controller's
                // normal start checks. No plan from Clear is ever dispatched.
                let h = edge::hint(s, w)?
                    .with("allowBreak", true)
                    .with("allowPlace", true);
                if !self.matches(&h) {
                    return None;
                }
                return Some(Ready(Box::new(edge::Run::start(s, w, &h)?)));
            }
            if edge::hint(s, w).is_some() || !self.worthwhile(s, w) {
                return None;
            }
            return Some(Input(pause()));
        }
        if live != self.pending || self.swing.is_some_and(|t| s.tick.saturating_sub(t) >= 35) {
            return None;
        }
        let aim = crate::interact::exposed_hit(w, s.eye(), q)?;
        if !held(s, "cobblestone") {
            return self.swing.is_none().then(|| Input(ready("cobblestone")));
        }
        if !matches!(s.crosshair,Some(Crosshair::Block{pos,..}) if pos==q) {
            return Some(Input((
                "player.look".into(),
                Json::obj()
                    .with("x", aim.x)
                    .with("y", aim.y)
                    .with("z", aim.z),
            )));
        }
        if self.swing.is_none() {
            if !self.worthwhile(s, w) {
                return None;
            }
            self.swing = Some(s.tick);
        }
        Some(Input((
            "edge.grade".into(),
            xyz(q).with("expected", id.as_str()),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    fn rim((a, b): (i32, i32)) -> (Snapshot, GridWorld, [BlockPos; 2]) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let p = |x, z| BlockPos::new(x * b + z * a, 64, z * b - x * a);
        for x in -1..=2 {
            for z in 2..=7 {
                sim.world.set(p(x, z).down(), "lava");
            }
        }
        // The long sides can now fund a clean perpendicular cast via
        // wider donor lanes. Obstruct their rear strips, leaving the
        // actual walking shores and all intended grade cells untouched.
        for x in [-3, 4] {
            sim.world.set(p(x, 4), "stone");
        }
        for (i, (id, n)) in [
            ("cobblestone", 12),
            ("dirt", 2),
            ("bucket", 1),
            ("water_bucket", 1),
            ("flint_and_steel", 1),
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(i, id, n);
        }
        let mut s = sim.snapshot();
        s.integrated = true;
        let caps = [p(-1, 0), p(1, 0)];
        sim.world.set(caps[0], "grass_block");
        sim.world.set(caps[1], "coarse_dirt");
        (s, sim.world, caps)
    }
    fn aim(s: &mut Snapshot, p: BlockPos) {
        s.crosshair = Some(Crosshair::Block {
            pos: p,
            face: [0, 1, 0],
        });
    }
    fn plan(s: &Snapshot, w: &GridWorld) -> Json {
        let h = hint_with_break(s, w, true).unwrap();
        assert!(h.get("gradeRear").is_some(), "{h}");
        h.with("freshWorld", true)
            .with("allowPlace", true)
            .with("allowBreak", true)
    }

    #[test]
    fn open_perpendicular_bank_preempts_unnecessary_grading() {
        for (a, b) in DIR {
            let (s, mut w, _) = rim((a, b));
            assert!(edge::hint(&s, &w).is_none());
            for x in [-3, 4] {
                w.set(BlockPos::new(x * b + 4 * a, 64, 4 * b - x * a), "air");
            }
            let h = hint_with_break(&s, &w, true).unwrap();
            assert_eq!(h.b("compactEdge"), Some(true));
            assert!(h.get("gradeRear").is_none());
        }
    }

    #[test]
    fn two_pinned_rear_receipts_then_live_preview_in_every_orientation() {
        for d in DIR {
            let (mut s, mut w, [a, b]) = rim(d);
            let h = plan(&s, &w);
            let mut c = Speedcast::default();
            aim(&mut s, a);
            assert_eq!(c.start(&s, &w, &h).unwrap().0, "edge.grade");
            assert!(c.grading(a, "grass_block") && !c.grading(b, "coarse_dirt"));
            assert!(!c.compact_active());
            s.tick += 1;
            s.sneaking = true;
            w.set(a, "air");
            assert_eq!(c.resume(&s, &w).unwrap(), pause());
            s.tick += 1;
            s.sneaking = false;
            assert_eq!(c.resume(&s, &w).unwrap(), pause());
            aim(&mut s, b);
            s.tick += 1;
            assert_eq!(c.resume(&s, &w).unwrap().0, "edge.grade");
            assert!(c.grading(b, "coarse_dirt"));
            s.tick += 1;
            w.set(b, "air");
            assert_eq!(c.resume(&s, &w).unwrap(), pause());
            assert!(c.compact_active() && !c.grading(b, "coarse_dirt"));
            assert_eq!(
                hint_with_break(&s, &w, true).unwrap().b("compactEdge"),
                Some(true)
            );
        }
    }

    #[test]
    fn only_dry_single_natural_caps_off_the_entry_are_eligible() {
        let (mut s, mut w, [a, b]) = rim((0, 1));
        w.set(b, "air");
        w.set(a, "dirt");
        let h = plan(&s, &w);
        for key in ["allowBreak", "allowPlace", "freshWorld"] {
            assert!(
                Speedcast::default()
                    .start(&s, &w, &h.clone().with(key, false))
                    .is_none()
            );
        }
        for (p, id) in [
            (a, "oak_planks"),
            (a.up(), "sand"),
            (a.down(), "air"),
            (a.down(), "cobblestone"),
            (a.offset(0, 0, -1), "water"),
            (b.offset(0, 0, 1), "dirt"),
            (s.feet(), "dirt"),
            (b.up(), "torch"),
        ] {
            let mut changed = w.clone();
            changed.set(p, id);
            assert!(Grade::find(&s, &changed).is_none(), "{id} at {p:?}");
        }
        s.block_reach = 0.7;
        assert!(Grade::find(&s, &w).is_none());
        s.block_reach = 4.5;
        w.set(b, "dirt");
        w.set(b.offset(1, 0, 0), "dirt");
        assert!(Grade::find(&s, &w).is_none());
    }

    #[test]
    fn interrupted_grade_never_swings_on_a_new_cap_or_uses_a_projected_bucket() {
        for i in 0..6 {
            let (mut s, mut w, [a, b]) = rim((0, 1));
            let h = plan(&s, &w);
            aim(&mut s, a);
            let mut c = Speedcast::default();
            assert_eq!(c.start(&s, &w, &h).unwrap().0, "edge.grade");
            s.tick += 1;
            w.set(a, "air");
            match i {
                0 => w.set(b, "dirt"),
                1 => w.set(a.offset(0, 0, -1), "lava"),
                2 => s.hurt_time = 1,
                3 => w.set(b.offset(0, -1, 3), "stone"),
                4 => w.set(b, "air"),
                _ => {
                    w.set(a, "grass_block");
                    s.tick += 40;
                }
            }
            assert!(c.resume(&s, &w).is_none(), "{i}");
            assert!(!c.active());
            assert!(c.start(&s, &w, &h).is_none());
        }
    }
}
