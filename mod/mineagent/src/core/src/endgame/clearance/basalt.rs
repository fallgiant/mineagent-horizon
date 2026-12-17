//! A basalt pillar can rise from an isolated apron beside the arrival
//! aperture. Stage at its sheltered foot without asking the navigator to
//! accept lava-adjacent routes in general.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Walk {
    start: BlockPos,
    first: BlockPos,
    end: BlockPos,
    until: u64,
    turned: bool,
}

fn tread(w: &dyn BlockView, p: BlockPos) -> bool {
    safe(w, p)
        && clear(w, p)
        && clear(w, p.up())
        && w.block(p.down()).is_some_and(|b| b.id == "basalt")
}

// Require a full ring of loaded, solid floor, even underneath the pillar
// and frame. The aperture alone never qualifies as an observation post.
fn sheltered(w: &dyn BlockView, p: BlockPos) -> bool {
    let mut pillar = false;
    for x in -1..=1 {
        for z in -1..=1 {
            let q = p.offset(x, 0, z);
            if !stable(w, q)
                || !(0..=2).all(|y| {
                    w.block(q.offset(0, y, 0)).is_some_and(|b| {
                        !b.dangerous
                            && !b.unsafe_floor
                            && !b.falls
                            && b.fluid == Fluid::None
                            && b.id != "void_air"
                    })
                })
            {
                return false;
            }
            pillar |= (0..=5).all(|y| w.block(q.offset(0, y, 0)).is_some_and(|b| b.id == "basalt"));
        }
    }
    pillar
}

impl Walk {
    pub(super) fn plan(s: &Snapshot, w: &dyn BlockView, gate: BlockPos) -> Option<Self> {
        let start = s.feet();
        if start.y != gate.y
            || start.dist_sqr(gate) > 1
            || !aperture(w, start)
            || !aperture(w, gate)
        {
            return None;
        }
        for (x, z) in DIRS {
            let first = start.offset(x, 0, z);
            if !tread(w, first) {
                continue;
            }
            for side in [0, -1, 1] {
                let end = first.offset(side * z, 0, side * x);
                if tread(w, end) && sheltered(w, end) {
                    return Some(Self {
                        start,
                        first,
                        end,
                        until: s.tick + 75,
                        turned: false,
                    });
                }
            }
        }
        None
    }

    pub(super) fn advance(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if s.tick > self.until
            || ![self.start, self.first, self.end].contains(&s.feet())
            || !aperture(w, self.start)
            || !tread(w, self.first)
            || !tread(w, self.end)
            || !sheltered(w, self.end)
            || (s.pos.y - self.start.y as f64).abs() > 0.02
        {
            return None;
        }
        if s.pos.distance(self.first.bottom_center()) < 0.13 {
            self.turned = true;
        }
        let to = if self.turned { self.end } else { self.first };
        let target = to.bottom_center();
        let d = target.sub(s.pos);
        if d.horizontal_length() < 0.13 {
            return None;
        }
        // Walk only to the next centre. Keep sneak held through the turn,
        // with no acceleration towards a distant waypoint across lava.
        Some(Controls {
            active: true,
            sneak: true,
            forward: 1.,
            yaw: Some(crate::geom::look_angles(s.pos, target).0),
            pitch: Some(0.),
            ..Controls::idle()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;

    fn fixture(dx: i32, dz: i32) -> (Endgame, Snapshot, GridWorld, Json, BlockPos, BlockPos) {
        let gate = BlockPos::new(0, 64, 0);
        let local = |x, y, z| gate.offset(x * dz + z * dx, y, z * dz - x * dx);
        let mut w = GridWorld::flat();
        // The nearest two rows of the arrival islet. A lava gap behind
        // the western aperture and the bent rim prevent a broad exit.
        for x in -4..=4 {
            for z in -4..=4 {
                let id = match (x, z) {
                    (-2..=1, 0) => "obsidian",
                    (-4..=1, -2..=-1) | (0..=1, 1) | (-4..=-2, 1) => "basalt",
                    _ => "lava",
                };
                w.set(local(x, -1, z), id);
            }
        }
        for x in -2..=1 {
            for y in 0..=3 {
                w.set(
                    local(x, y, 0),
                    if y == 3 || x == 1 || x == -2 {
                        "obsidian"
                    } else {
                        "nether_portal"
                    },
                );
            }
        }
        w.set(local(-2, 0, -1), "basalt");
        for y in 0..=7 {
            w.set(local(-2, y, -2), "basalt");
        }
        let s = Snapshot {
            pos: gate.bottom_center(),
            dimension: "minecraft:the_nether".into(),
            on_ground: true,
            in_world: true,
            integrated: true,
            health: 20.,
            food: 20,
            ..Default::default()
        };
        let mut e = Endgame::default();
        e.return_portal = Some(gate);
        e.clearance.probe(&s);
        let stage = Json::obj()
            .with("goal", "credits")
            .with("freshWorld", true)
            .with("allowBreak", false)
            .with("allowPlace", false);
        (e, s, w, stage, local(0, 0, -1), local(-1, 0, -1))
    }

    #[test]
    fn crouch_to_buttressed_pillar_and_release_without_edits() {
        for (dx, dz) in DIRS {
            let (mut e, mut s, w, a, first, end) = fixture(dx, dz);
            for p in [first, end] {
                let c = e.clearance_tick(&s, &w, &a).unwrap();
                assert!(
                    c.sneak
                        && c.forward > 0.
                        && !c.jump
                        && !c.sprint
                        && !c.use_click
                        && !c.attack_hold
                );
                assert_eq!(
                    c.yaw,
                    Some(crate::geom::look_angles(s.pos, p.bottom_center()).0)
                );
                s.pos = p.bottom_center();
                s.tick += 15;
            }
            assert!(e.clearance_tick(&s, &w, &a).is_none());
            e.clearance.probe(&s);
            assert!(e.clearance_tick(&s, &w, &a).is_none());
        }
    }

    #[test]
    fn halt_if_shoulders_collapse_pillar_ends_or_motion_becomes_unsafe() {
        for case in 0..6 {
            let (mut e, mut s, mut w, a, first, end) = fixture(0, 1);
            assert!(e.clearance_tick(&s, &w, &a).is_some());
            s.pos = first.bottom_center();
            match case {
                0 => w.set(end.offset(-1, -1, -1), "lava"),
                1 => w.set(end.offset(-1, 5, -1), "air"),
                2 => w.set(end.up(), "fire"),
                3 => s.tick = 76,
                4 => s.hurt_time = 2,
                _ => s.vel.x = 0.2,
            }
            assert!(e.clearance_tick(&s, &w, &a).is_none(), "{case}");
        }
    }
}
