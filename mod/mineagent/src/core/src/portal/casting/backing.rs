//! Give an exposed two-deep lava edge a real floor before the normal water
//! pour. A full block replaces the lower fluid against the client's actual
//! top-face pick. Nothing here can pour, mine, or claim an obsidian drop.
use super::*;
use crate::speedcast::Speedcast;

pub(super) struct Run {
    pub(super) primary: BlockPos,
    lip: BlockPos,
    started: u64,
    columns: Vec<BlockPos>,
    pending: Option<(u64, &'static str, u32)>,
    confirmed: usize,
}

fn ready(s: &Snapshot, w: &dyn BlockView, lip: BlockPos, p: BlockPos) -> bool {
    if !safe(s)
        || !s.integrated
        || !s.on_ground
        || s.in_water
        || s.eye_in_water
        || s.health < 16.
        || s.food < 14
        || s.hurt_time > 0
        || s.damage_taken > 0.
        || !s.yaw.is_finite()
        || !s.pitch.is_finite()
        || !s.eye().is_finite()
        || s.vehicle.is_some()
        || s.gliding
        || s.feet() != lip
        || s.pos.distance(lip.bottom_center()) > 0.29
        || !carried(s, "water_bucket")
        || s.count("obsidian") == 0 && s.inventory.iter().take(36).all(Option::is_some)
        || s.players
            .iter()
            .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        || s.entities.iter().any(|e| {
            e.is_player
                || e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) <= 144.
        })
        || !Speedcast::visible_lava(s, w, p)
    {
        return false;
    }
    let (x, z) = (lip.x - p.x, lip.z - p.z);
    let rear = lip.offset(x, 0, z);
    if !dry(w, rear)
        || occupied(s, rear)
        || ![lip, rear].into_iter().all(|at| {
            [-1, 1].into_iter().all(|n| {
                let q = at.offset(z * n, 0, -x * n);
                safe_floor(w, q.down())
                    && w.block(q).is_some_and(|b| {
                        !b.dangerous
                            && !b.falls
                            && b.fluid == Fluid::None
                            && (b.full() || b.is_air())
                    })
            })
        })
        || !SIDES.into_iter().all(|(dx, dz)| {
            let q = rear.offset(dx, 0, dz);
            safe_floor(w, q.down())
                && w.block(q)
                    .is_some_and(|b| !b.dangerous && !b.falls && b.fluid == Fluid::None)
        })
    {
        return false;
    }
    // The player currently occupies the lip. Verify the same one-block
    // retreat and bucket face used by the ordinary low-ceiling policy.
    let mut back = s.clone();
    back.pos = rear.bottom_center();
    pour_lip(&back, w, p, lip) && pour_aim(&back, w, lip).is_some()
}

// Horizon's normal block pick skips fluids. The ray must enter the visible
// surface inside its edges and remain in that column down to the anchor.
// A centred aim from the bank can clip the near rim, so aim farther across.
fn aim(s: &Snapshot, w: &dyn BlockView, p: BlockPos) -> Option<Vec3> {
    let f = s.feet();
    let (x, z) = ((p.x - f.x) as f64, (p.z - f.z) as f64);
    let anchor = p.down().down();
    if !Speedcast::visible_lava(s, w, p)
        || !clear(w, p.up().up())
        || !crate::interact::reachable(s, anchor)
        || [p, p.down(), p.up()].into_iter().any(|q| occupied(s, q))
    {
        return None;
    }
    let reach = if s.block_reach > 0. {
        s.block_reach.min(4.5)
    } else {
        4.5
    };
    let eye = s.eye();
    [0.30, 0.39, 0.18].into_iter().find_map(|shift| {
        let at = p
            .down()
            .bottom_center()
            .add(Vec3::new(x * shift, 0.001, z * shift));
        let ray = at.sub(eye);
        let entry = eye.add(ray.scale((p.y as f64 + 1. - eye.y) / ray.y));
        let delta = entry.sub(p.center());
        (delta.x.abs() < 0.465
            && delta.z.abs() < 0.465
            && ray.length() <= reach - 0.1
            && crate::combat::line_of_sight(w, eye, at))
        .then_some(at)
    })
}

impl Run {
    pub(super) fn find(s: &Snapshot, w: &dyn BlockView) -> Option<Self> {
        let lip = s.feet();
        for (x, z) in SIDES {
            let primary = lip.offset(x, -1, z);
            let Some(item) = Speedcast::backing_material(s, w, primary) else {
                continue;
            };
            let limit = 10u32
                .saturating_sub(s.count("obsidian"))
                .min(s.count(item).saturating_sub(12));
            if limit == 0 || !ready(s, w, lip, primary) || aim(s, w, primary).is_none() {
                continue;
            }
            // Water can cover the adjacent row in a single pour. Prepare
            // at most two visible neighbours from the same stationary tile.
            let mut columns = vec![primary];
            for n in [-1, 1] {
                if columns.len() >= limit as usize {
                    break;
                }
                let q = primary.offset(n * z, 0, -n * x);
                if Speedcast::backing_material(s, w, q).is_some() && aim(s, w, q).is_some() {
                    columns.push(q);
                }
            }
            return Some(Self {
                primary,
                lip,
                started: s.tick,
                columns,
                pending: None,
                confirmed: 0,
            });
        }
        None
    }

    pub(super) fn hint(&self) -> Json {
        Json::obj()
            .with("kind", "cast_obsidian")
            .with("operation", "support_pool")
            .with("observedAt", self.primary.arr())
            .with("stand", self.lip.arr())
            .with(
                "columns",
                self.columns.iter().map(|p| p.arr()).collect::<Vec<_>>(),
            )
    }

    pub(super) fn primary_confirmed(&self) -> bool {
        self.confirmed > 0
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        if s.tick.checked_sub(self.started)? > 100
            || !ready(s, w, self.lip, self.primary)
            || self.columns[..self.confirmed]
                .iter()
                .any(|p| !safe_floor(w, p.down()) || !source(w, *p, false))
        {
            return None;
        }
        if s.screen_open
            || s.menu.is_some()
            || s.inventory_pending
            || s.vel.horizontal_length() > 0.025
        {
            return Some(wait());
        }
        let p = *self.columns.get(self.confirmed)?;
        if let Some((tick, id, before)) = self.pending {
            if s.count(id).checked_add(1) == Some(before)
                && w.block(p.down())
                    .is_some_and(|b| b.id == id && b.fluid == Fluid::None)
                && safe_floor(w, p.down())
                && source(w, p, false)
            {
                self.pending = None;
                self.confirmed += 1;
                return (self.confirmed < self.columns.len()).then(wait);
            }
            return (s.tick.checked_sub(tick)? < 15).then(wait);
        }
        let id = Speedcast::backing_material(s, w, p)?;
        let at = aim(s, w, p)?;
        if !held(s, id) {
            return Some(select(id));
        }
        if !s.held()?.plain_stack || matches!(s.crosshair, Some(Crosshair::Entity { .. })) {
            return None;
        }
        let (yaw, pitch) = crate::geom::look_angles(s.eye(), at);
        if !matches!(s.crosshair, Some(Crosshair::Block { pos, face: [0, 1, 0] }) if pos == p.down().down())
            || crate::geom::wrap_degrees(yaw - s.yaw).abs() > 0.5
            || (pitch - s.pitch).abs() > 0.5
        {
            return Some((
                "player.look".into(),
                Json::obj().with("x", at.x).with("y", at.y).with("z", at.z),
            ));
        }
        self.pending = Some((s.tick, id, s.count(id)));
        Some((
            "player.interact_crosshair".into(),
            Json::obj().with("item", id),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::EventStore,
        geom::look_angles,
        progression::obsidian,
        sim::{GridWorld, Sim},
    };

    fn edge(dx: i32, dz: i32) -> (Snapshot, GridWorld, BlockPos) {
        let mut w = GridWorld::flat();
        w.ground = -54;
        let mut sim = Sim::new(w, Vec3::new(0.5, -54., 0.5));
        sim.give(0, "cobbled_deepslate", 64);
        sim.give(1, "diamond_pickaxe", 1);
        sim.give(2, "water_bucket", 1);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.crosshair = None;
        let p = s.feet().offset(dx, -1, dz);
        sim.world.set(p, "lava");
        sim.world.set(p.down(), "lava");
        (s, sim.world, p)
    }

    fn align(s: &mut Snapshot, look: Step, p: BlockPos) {
        assert_eq!(look.0, "player.look");
        let a = look.1;
        let at = Vec3::new(a.f("x").unwrap(), a.f("y").unwrap(), a.f("z").unwrap());
        (s.yaw, s.pitch) = look_angles(s.eye(), at);
        // The core simulator's pick counts lava as opaque. Reproduce the
        // native fluid-skipping outline pick only after checking the ray.
        let ray = view_vector(s.yaw, s.pitch);
        for (y, cell) in [(p.y as f64 + 0.99, p), (p.y as f64 - 0.99, p.down())] {
            let t = (y - s.eye().y) / ray.y;
            assert!(t > 0. && t < 4.5);
            assert_eq!(s.eye().add(ray.scale(t)).block(), cell);
        }
        s.crosshair = Some(Crosshair::Block {
            pos: p.down().down(),
            face: [0, 1, 0],
        });
        s.tick += 1;
    }

    #[test]
    fn two_deep_edge_requires_a_real_floor_and_inventory_receipt_before_cooling() {
        for (dx, dz) in SIDES {
            let (mut s, mut w, p) = edge(dx, dz);
            let stage = Json::obj()
                .with("goal", "portal")
                .with("pinnedGather", true)
                .with("allowBreak", true)
                .with("allowPlace", true);
            let plan = |s: &Snapshot, w: &GridWorld, args: &Json| {
                crate::progression::plan(s, w, &EventStore::new("test".into()), args)
                    .get("next")
                    .unwrap()
                    .clone()
            };
            let request = plan(&s, &w, &stage);
            assert_eq!(request.s("operation"), Some("support_pool"), "{request}");
            for flag in ["pinnedGather", "allowBreak", "allowPlace"] {
                assert_ne!(
                    plan(&s, &w, &stage.clone().with(flag, false)).s("operation"),
                    Some("support_pool")
                );
            }
            assert!(!obsidian::safe(&w, p));
            assert!(!Speedcast::mining_source(&w, p, false));
            let mut casting = Casting::default();
            let look = casting.start(&s, &w, &request).unwrap();
            align(&mut s, look, p);
            assert_eq!(
                casting.resume(&s, &w).unwrap().0,
                "player.interact_crosshair"
            );
            s.tick += 1;
            w.set(p.down(), "cobbled_deepslate");
            assert_eq!(casting.resume(&s, &w).unwrap().0, "game.get_state");
            s.inventory[0].as_mut().unwrap().count -= 1;
            s.tick += 1;
            assert!(casting.resume(&s, &w).is_none());
            assert!(casting.failed.is_none());
            assert!(Speedcast::mining_source(&w, p, false));
            assert_eq!(hint(&s, &w).unwrap().s("operation"), Some("cool_pool"));
            w.set(p, "obsidian");
            assert!(obsidian::safe(&w, p) && obsidian::stance(&w, p, s.feet()));
            assert_eq!(plan(&s, &w, &stage).s("kind"), Some("gather"));
            assert_eq!(s.count("obsidian"), 0);
            w.set(p.down(), "lava");
            assert!(!obsidian::safe(&w, p));
            assert_ne!(plan(&s, &w, &stage).s("kind"), Some("gather"));
        }
    }

    #[test]
    fn unsupported_column_never_accepts_a_blind_click_or_changed_anchor() {
        let (mut s, w, p) = edge(1, 0);
        let mut r = Run::find(&s, &w).unwrap();
        let look = r.next(&s, &w).unwrap();
        align(&mut s, look, p);
        let good = s.clone();
        for pos in [p, p.down(), p.down().down()] {
            s.crosshair = Some(Crosshair::Block {
                pos,
                face: [1, 0, 0],
            });
            assert_eq!(r.next(&s, &w).unwrap().0, "player.look");
        }
        for (q, id) in [
            (p, "lava[level=1]"),
            (p.up(), "stone"),
            (p.down(), "water"),
            (p.down().down(), "lava"),
            (p.down().down(), "gravel"),
            (p.down().down(), "chest"),
            (s.feet().down(), "air"),
            (s.feet().offset(-1, -1, 0), "lava"),
        ] {
            let mut changed = w.clone();
            changed.set(q, id);
            assert!(r.next(&good, &changed).is_none(), "{q:?} {id}");
            assert!(r.pending.is_none());
        }
        s = good.clone();
        s.inventory[0].as_mut().unwrap().plain_stack = false;
        assert!(r.next(&s, &w).is_none());
        s = good.clone();
        s.block_reach = 3.;
        assert!(r.next(&s, &w).is_none());
        s = good.clone();
        s.pos = p.up().bottom_center();
        assert!(r.next(&s, &w).is_none());
        s = good;
        assert_eq!(r.next(&s, &w).unwrap().0, "player.interact_crosshair");
        s.inventory[0].as_mut().unwrap().count -= 1;
        s.tick += 5;
        assert_eq!(r.next(&s, &w).unwrap().0, "game.get_state");
        s.tick += 11;
        assert!(r.next(&s, &w).is_none() && !r.primary_confirmed());
        assert!(!obsidian::safe(&w, p));
    }

    #[test]
    fn backing_survey_routes_to_visible_dry_lip_only_with_tools_and_material() {
        let (mut s, mut w, p) = edge(1, 0);
        let lip = s.feet();
        s.pos.x -= 5.;
        assert_eq!(Speedcast::mining_bank(&s, &w), Some(lip));
        for slot in [0, 1, 2] {
            let mut missing = s.clone();
            missing.inventory[slot] = None;
            assert_eq!(Speedcast::mining_bank(&missing, &w), None, "slot {slot}");
        }
        w.set(lip.offset(-2, 0, 0), "stone");
        w.set(lip.offset(-2, 1, 0), "stone");
        assert!(!Speedcast::visible_lava(&s, &w, p));
        assert_eq!(Speedcast::mining_bank(&s, &w), None);
    }

    #[test]
    fn adjacent_columns_each_need_their_own_pick_and_receipt() {
        let (mut s, mut w, p) = edge(1, 0);
        for side in [-1, 1] {
            let q = p.offset(0, 0, side);
            w.set(q, "lava");
            w.set(q.down(), "lava");
        }
        let mut r = Run::find(&s, &w).unwrap();
        assert_eq!(r.columns.len(), 3);
        let mut scarce = s.clone();
        scarce.inventory[0].as_mut().unwrap().count = 13;
        assert_eq!(Run::find(&scarce, &w).unwrap().columns.len(), 1);
        scarce.inventory[0].as_mut().unwrap().count = 12;
        assert!(Run::find(&scarce, &w).is_none());
        let mut finishing = s.clone();
        finishing.inventory[4] = Some(crate::snapshot::Item::new("obsidian", 9));
        assert_eq!(Run::find(&finishing, &w).unwrap().columns.len(), 1);
        let feet = s.feet();
        for (i, q) in r.columns.clone().into_iter().enumerate() {
            let look = r.next(&s, &w).unwrap();
            align(&mut s, look, q);
            assert_eq!(r.next(&s, &w).unwrap().0, "player.interact_crosshair");
            w.set(q.down(), "cobbled_deepslate");
            s.inventory[0].as_mut().unwrap().count -= 1;
            s.tick += 1;
            assert_eq!(r.next(&s, &w).is_none(), i == 2);
            assert_eq!(s.feet(), feet);
        }
        assert_eq!(r.confirmed, 3);
        assert_eq!(s.count("cobbled_deepslate"), 61);
        // A mineable floor never waives the dry-neighbour requirement.
        w.set(p, "obsidian");
        assert!(!obsidian::safe(&w, p));
    }
}
