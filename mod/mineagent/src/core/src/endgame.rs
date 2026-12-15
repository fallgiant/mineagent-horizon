//! Late-game actions from the dragon planner's next step and client observations.
//! Keep one instance per mission. A tool request is never evidence of success.
use crate::{
    Json,
    blocks::BlockView,
    geom::{BlockPos, Vec3},
    snapshot::Snapshot,
};

type Step = (String, Json);

fn xyz(p: BlockPos) -> Json {
    Json::obj().with("x", p.x).with("y", p.y).with("z", p.z)
}

fn position(j: &Json) -> Option<BlockPos> {
    let [x, y, z] = j.as_array()?.as_slice() else {
        return None;
    };
    Some(BlockPos::new(
        x.as_i64()?.try_into().ok()?,
        y.as_i64()?.try_into().ok()?,
        z.as_i64()?.try_into().ok()?,
    ))
}

fn approach(p: BlockPos, radius: f64) -> Step {
    ("baritone.goto".into(), xyz(p).with("radius", radius))
}

fn observe() -> Step {
    ("game.get_state".into(), Json::obj())
}

fn ready_eye(s: &Snapshot) -> Option<Step> {
    (!s.held()
        .is_some_and(|i| i.short() == "ender_eye" && i.count > 0))
    .then(|| {
        (
            "inventory.ensure_hotbar".into(),
            Json::obj().with("item", "ender_eye"),
        )
    })
}

fn portal_near(s: &Snapshot, w: &dyn BlockView, id: &str, radius: i32) -> Option<BlockPos> {
    let mut best = None;
    let f = s.feet();
    let mut distance = i64::MAX;
    for y in -6..=6 {
        for x in -radius..=radius {
            for z in -radius..=radius {
                let p = f.offset(x, y, z);
                let d = f.dist_sqr(p);
                if d < distance && w.block(p).is_some_and(|b| b.id == id) {
                    best = Some(p);
                    distance = d;
                }
            }
        }
    }
    best
}

fn enter(s: &Snapshot, w: &dyn BlockView, p: BlockPos, id: &str) -> Option<Step> {
    if w.block(p)?.id != id {
        return None;
    }
    // Walk into the aperture only on the final approach. Stay put during transit.
    let delta = p.center().sub(s.pos);
    if s.feet() == p {
        return Some(observe());
    }
    if delta.horizontal_length() <= 2.25 && delta.y.abs() <= 1.6 {
        return Some(("walk".into(), xyz(p)));
    }
    Some(approach(p, 1.75))
}

fn fight(s: &Snapshot, kind: &str, uuid: Option<&str>) -> Option<Step> {
    let target = s
        .entities
        .iter()
        .filter(|e| {
            e.short_kind() == kind
                && !e.is_player
                && e.alive
                && e.health.is_none_or(|h| h > 0.)
                && !e.uuid.trim().is_empty()
                && uuid.is_none_or(|u| u == e.uuid)
        })
        .min_by(|a, b| {
            a.pos
                .distance_sqr(s.pos)
                .total_cmp(&b.pos.distance_sqr(s.pos))
        })?;
    Some((
        "combat.start_entity".into(),
        Json::obj()
            .with("uuid", target.uuid.as_str())
            .with("continuous", false),
    ))
}

fn fill(s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
    let sockets = plan.get("emptySockets")?.as_array()?;
    if sockets.is_empty() || s.count("ender_eye") < sockets.len() as u32 {
        return None;
    }
    let mut cells: Vec<_> = sockets
        .iter()
        .filter_map(position)
        .filter(|&p| {
            w.state_string(p).is_some_and(|state| {
                let mut parts = state.split(['[', ',', ']']);
                matches!(
                    parts.next(),
                    Some("minecraft:end_portal_frame" | "end_portal_frame")
                ) && parts.any(|v| v.trim() == "eye=false")
            })
        })
        .collect();
    cells.sort_by_key(|p| p.dist_sqr(s.feet()));
    for &p in &cells {
        let args = xyz(p);
        // Dry-run the same visibility, reach and crosshair checks as call_inner.
        if crate::utility::command("world.use_block", &args, s, w)?
            .0
            .get("error")
            .is_none()
        {
            return Some(ready_eye(s).unwrap_or_else(|| ("world.use_block".into(), args)));
        }
    }
    let p = *cells.first()?;
    (p.dist_sqr(s.feet()) > 4).then(|| approach(p, 2.0))
}

#[derive(Clone, Copy)]
struct Bearing {
    origin: Vec3,
    dir: Vec3,
}

impl Bearing {
    fn intersection(self, other: Self) -> Option<Vec3> {
        let cross = |a: Vec3, b: Vec3| a.x * b.z - a.z * b.x;
        let det = cross(self.dir, other.dir);
        if det.abs() < 0.01 {
            return None;
        }
        let offset = other.origin.sub(self.origin);
        let t = cross(offset, other.dir) / det;
        let u = cross(offset, self.dir) / det;
        if !(0.0..=8192.).contains(&t) || !(0.0..=8192.).contains(&u) {
            return None;
        }
        Some(self.origin.add(self.dir.scale(t)))
    }
}

struct Flight {
    origin: Vec3,
    tick: u64,
    id: Option<i32>,
    last: Option<Vec3>,
}

#[derive(Default)]
pub struct Endgame {
    return_portal: Option<BlockPos>,
    flight: Option<Flight>,
    bearing: Option<Bearing>,
    destination: Option<Vec3>,
    triangulated: bool,
}

impl Endgame {
    fn track(&mut self, s: &Snapshot) -> Option<Step> {
        let flight = self.flight.as_mut()?;
        let age = s.tick.saturating_sub(flight.tick);
        if let Some(eye) = s
            .entities
            .iter()
            .filter(|e| {
                e.short_kind() == "eye_of_ender"
                    && e.alive
                    && e.pos.is_finite()
                    && flight.id.is_none_or(|id| e.id == id)
                    && e.pos.distance(flight.origin) < 24.
            })
            .min_by(|a, b| {
                a.pos
                    .distance_sqr(flight.origin)
                    .total_cmp(&b.pos.distance_sqr(flight.origin))
            })
            && age < 110
        {
            flight.id = Some(eye.id);
            flight.last = Some(eye.pos);
            return Some(observe());
        }
        if flight.last.is_none() && age < 40 {
            return Some(observe());
        }
        let flight = self.flight.take()?;
        let last = flight.last?;
        let delta = last.sub(flight.origin).horizontal();
        if delta.length() < 1. {
            return None;
        }
        let current = Bearing {
            origin: flight.origin,
            dir: delta.normalize(),
        };
        let estimate = self.bearing.and_then(|b| b.intersection(current));
        self.triangulated = estimate.is_some();
        // Take the next reading off-axis. Parallel or backward rays cannot
        // establish a target, so extend the baseline instead of guessing.
        self.destination = Some(estimate.unwrap_or_else(|| {
            let d = current.dir;
            current
                .origin
                .add(d.scale(64.))
                .add(Vec3::new(-d.z, 0., d.x).scale(96.))
        }));
        self.bearing = Some(current);
        // A drop near the end of the flight is a pickup candidate only.
        // Inventory in the next snapshot decides whether it was recovered.
        s.entities
            .iter()
            .find(|e| {
                e.short_kind() == "item"
                    && e.alive
                    && e.pos.sub(last).horizontal_length() < 2.5
                    && (e.pos.y - last.y).abs() < 10.
            })
            .map(|e| approach(e.pos.block(), 1.0))
    }

    fn locate(&mut self, s: &Snapshot) -> Option<Step> {
        if let Some(dest) = self.destination {
            let delta = dest.sub(s.pos).horizontal();
            if delta.length() > 6. {
                let p = s.pos.add(delta.normalize().scale(delta.length().min(128.)));
                return Some((
                    "baritone.goto".into(),
                    Json::obj().with("x", p.x).with("z", p.z),
                ));
            }
            // Bearings give a column, never a room or depth. Let exploration
            // survey the area for actual frames before using more eyes.
            if self.triangulated {
                self.destination = None;
                return None;
            }
        }
        if self.triangulated || s.count("ender_eye") <= 12 {
            return None;
        }
        if let Some(step) = ready_eye(s) {
            return Some(step);
        }
        if s.entities
            .iter()
            .any(|e| e.alive && e.short_kind() == "eye_of_ender")
        {
            return Some(observe());
        }
        if s.crosshair.is_some() {
            return Some((
                "player.look".into(),
                Json::obj().with("yaw", s.yaw).with("pitch", -65),
            ));
        }
        self.flight = Some(Flight {
            origin: s.pos,
            tick: s.tick,
            id: None,
            last: None,
        });
        Some((
            "player.use_item".into(),
            Json::obj().with("item", "ender_eye"),
        ))
    }

    pub fn next(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<(String, Json)> {
        if !s.in_world || s.dead || s.screen_open {
            return None;
        }
        let dim = s
            .dimension
            .strip_prefix("minecraft:")
            .unwrap_or(&s.dimension);
        let kind = plan.s("kind")?;
        if dim != "overworld" {
            self.flight = None
        }
        if matches!(
            kind,
            "escape" | "respawn" | "join" | "close_screen" | "eat" | "forage"
        ) {
            return None;
        }
        if dim == "the_nether" && self.return_portal.is_none() {
            self.return_portal = portal_near(s, w, "nether_portal", 4);
        }
        match (dim, kind) {
            ("the_end", "done")
                if !s.entities.iter().any(|e| {
                    e.short_kind() == "ender_dragon" && e.alive && e.health != Some(0.)
                }) =>
            {
                enter(s, w, portal_near(s, w, "end_portal", 12)?, "end_portal")
            }
            ("the_end", "dragon") => fight(s, "ender_dragon", Some(plan.s("uuid")?)),
            ("the_nether", "fortress") => fight(s, "blaze", None),
            ("the_nether", "return") => {
                let p = self
                    .return_portal
                    .or_else(|| portal_near(s, w, "nether_portal", 12))?;
                match w.block(p) {
                    None if p.dist_sqr(s.feet()) > 36 => Some(approach(p, 2.)),
                    Some(b) if b.id == "nether_portal" => enter(s, w, p, "nether_portal"),
                    _ => {
                        self.return_portal = None;
                        None
                    }
                }
            }
            ("overworld", "enter_end") => {
                enter(s, w, position(plan.get("observedAt")?)?, "end_portal")
            }
            ("overworld", "activate_portal") => fill(s, w, plan),
            ("overworld", "inspect_frames") => {
                let p = position(plan.get("observedAt")?)?;
                (p.dist_sqr(s.feet()) > 4).then(|| approach(p, 2.))
            }
            ("overworld", _)
                if self.flight.is_some()
                    || kind == "locate"
                    || (self.bearing.is_some()
                        && s.count("ender_eye") >= 12
                        && plan.get("frameCenter").is_none()) =>
            {
                self.track(s).or_else(|| self.locate(s))
            }
            ("overworld", "enter_portal") => {
                self.return_portal = None;
                enter(s, w, position(plan.get("observedAt")?)?, "nether_portal")
            }
            ("overworld" | "the_nether", "pearls") => fight(s, "enderman", None),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        sim::GridWorld,
        snapshot::{EntityInfo, Item},
    };

    fn player(dim: &str) -> Snapshot {
        Snapshot {
            in_world: true,
            dimension: format!("minecraft:{dim}"),
            pos: Vec3::new(0., 64., 0.),
            food: 20,
            health: 20.,
            on_ground: true,
            inventory: vec![
                Some(Item::new("ender_eye", 14)),
                Some(Item::new("bread", 8)),
            ],
            ..Default::default()
        }
    }

    fn mob(kind: &str, id: i32) -> EntityInfo {
        EntityInfo {
            kind: format!("minecraft:{kind}"),
            id,
            uuid: id.to_string(),
            alive: true,
            ..Default::default()
        }
    }

    fn hint(kind: &str) -> Json {
        Json::obj().with("kind", kind)
    }

    #[test]
    fn exact_targets_and_verified_exit() {
        let mut s = player("the_nether");
        let mut w = GridWorld::flat();
        let mut policy = Endgame::default();
        s.entities = vec![mob("player", 1), mob("blaze", 2), mob("enderman", 3)];
        s.entities[0].is_player = true;
        for (kind, id) in [("fortress", "2"), ("pearls", "3")] {
            let (tool, args) = policy.next(&s, &w, &hint(kind)).unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert_eq!(args.s("uuid"), Some(id));
        }
        s.dimension = "the_end".into();
        s.entities.push(mob("ender_dragon", 4));
        let p = s.feet().offset(1, 0, 0);
        w.set(p, "end_portal");
        let mut events = EventStore::new("test".into());
        let next = |s: &Snapshot, ev: &EventStore| {
            crate::progression::plan(s, &w, ev, &Json::obj())
                .get("next")
                .unwrap()
                .clone()
        };
        assert_eq!(
            policy.next(&s, &w, &next(&s, &events)).unwrap().1.s("uuid"),
            Some("4")
        );
        assert!(
            policy
                .next(&s, &w, &hint("dragon").with("uuid", "3"))
                .is_none()
        );
        s.entities.clear();
        assert!(policy.next(&s, &w, &next(&s, &events)).is_none());
        events.push(
            "target_defeated",
            10,
            Json::obj().with(
                "target",
                Json::obj().with("type", "ender_dragon").with("uuid", "4"),
            ),
        );
        assert_eq!(policy.next(&s, &w, &next(&s, &events)).unwrap().0, "walk");
    }

    #[test]
    fn portal_must_still_exist() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        let p = s.feet().offset(1, 0, 0);
        let plan = hint("enter_portal").with("observedAt", p.arr());
        let mut policy = Endgame::default();
        assert!(policy.next(&s, &w, &plan).is_none());
        w.set(p, "nether_portal");
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "walk");
        s.dimension = "the_nether".into();
        policy.next(&s, &w, &hint("fortress"));
        s.pos.x = 50.;
        assert_eq!(
            policy.next(&s, &w, &hint("return")).unwrap().1.i("x"),
            Some(1)
        );
        w.set(p, "air");
        assert!(policy.next(&s, &w, &hint("return")).is_none());
    }

    #[test]
    fn only_use_empty_socket_after_selecting_eye() {
        let mut s = player("overworld");
        let mut w = GridWorld::flat();
        let p = s.feet().offset(2, 0, 0);
        let plan = hint("activate_portal").with("emptySockets", vec![p.arr()]);
        let mut policy = Endgame::default();
        w.set(p, "minecraft:end_portal_frame[eye=false,facing=west]");
        s.selected = 1;
        assert_eq!(
            policy.next(&s, &w, &plan).unwrap().0,
            "inventory.ensure_hotbar"
        );
        s.selected = 0;
        assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "world.use_block");
        w.set(p, "minecraft:end_portal_frame[eye=true,facing=west]");
        assert!(policy.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn throws_once_per_bearing_even_when_plan_changes() {
        let mut s = player("overworld");
        let w = GridWorld::flat();
        let mut policy = Endgame::default();
        let target = Vec3::new(400., 64., 0.);
        let mut plan = hint("locate");
        for id in 1..=2 {
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "player.use_item");
            s.inventory[0].as_mut().unwrap().count -= 1;
            plan = hint("pearls");
            s.tick += 2;
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
            let mut e = mob("eye_of_ender", id);
            e.pos = s
                .pos
                .add(target.sub(s.pos).normalize().scale(10.))
                .add(Vec3::new(0., 6., 0.));
            s.entities.push(e);
            s.tick += 40;
            assert_eq!(policy.next(&s, &w, &plan).unwrap().0, "game.get_state");
            s.entities.clear();
            s.tick += 45;
            let (tool, args) = policy.next(&s, &w, &plan).unwrap();
            assert_eq!(tool, "baritone.goto");
            s.pos = Vec3::new(args.f("x").unwrap(), 64., args.f("z").unwrap());
        }
        assert!(policy.triangulated);
        assert!(policy.destination.unwrap().distance(target) < 0.001);
    }
}
