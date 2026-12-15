//! Follow a dry corridor through an observed stronghold doorway. A click
//! does not authorize walking through a closed door.
use super::*;

#[derive(Default)]
pub(super) struct Doors {
    attempt: Option<(BlockPos, u8, Option<u64>)>,
    recent: std::collections::VecDeque<(BlockPos, u64)>,
}

fn property<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    state
        .split(['[', ',', ']'])
        .filter_map(|s| s.trim().split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}

fn masonry(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| {
        matches!(
            b.id.as_str(),
            "stone_bricks" | "mossy_stone_bricks" | "cracked_stone_bricks"
        )
    })
}

fn face(x: i32, z: i32) -> &'static str {
    match (x, z) {
        (1, 0) => "east",
        (-1, 0) => "west",
        (0, 1) => "south",
        _ => "north",
    }
}

// Require the wall-mounted button on each side of the same brick jamb.
// Neither a dangling button nor a lone switch is evidence of a return path.
fn buttons(w: &dyn BlockView, door: BlockPos, x: i32, z: i32) -> Option<BlockPos> {
    for sign in [-1, 1] {
        let jamb = door.offset(z * sign, 1, -x * sign);
        if !masonry(w, jamb) {
            continue;
        }
        if [-1, 1].into_iter().all(|k| {
            let p = jamb.offset(x * k, 0, z * k);
            w.block(p).is_some_and(|b| b.id == "stone_button")
                && w.state_string(p).is_some_and(|state| {
                    property(&state, "face") == Some("wall")
                        && property(&state, "facing") == Some(face(x * k, z * k))
                        && property(&state, "powered") == Some("false")
                })
        }) {
            return Some(jamb.offset(-x, 0, -z));
        }
    }
    None
}

impl Doors {
    fn pause(&mut self, p: BlockPos, tick: u64) {
        self.attempt = None;
        if self.recent.len() >= 12 {
            self.recent.pop_front();
        }
        self.recent.push_back((p, tick));
    }

    pub(super) fn next(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let f = s.feet();
        if !s.on_ground
            || s.in_water
            || s.eye_in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || !dry(w, f)
            || !masonry(w, f.down())
            || s.entities.iter().any(|e| {
                e.alive
                    && (e.hostile || e.targeting_me || e.fuse_lit)
                    && e.pos.distance_sqr(s.pos) < 49.
            })
        {
            return None;
        }
        self.recent
            .retain(|&(_, t)| s.tick >= t && s.tick - t < 400);
        // Only operate from the threshold, with a brick floor and a clear,
        // supported landing immediately across. Leave long approaches to
        // the ordinary corridor search.
        for distance in [1, 2] {
            for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let p = f.offset(x * distance, 0, z * distance);
                if distance == 2 && !dry(w, p.offset(-x, 0, -z)) {
                    continue;
                }
                let exit = p.offset(x, 0, z);
                if self.recent.iter().any(|&(q, _)| q == p)
                    || !masonry(w, p.down())
                    || !dry(w, exit)
                    || !masonry(w, exit.down())
                    || !stronghold_visible(s, w, p.up())
                {
                    continue;
                }
                let Some(door) = w.block(p) else {
                    continue;
                };
                if !matches!(door.id.as_str(), "oak_door" | "iron_door")
                    || !w.block(p.up()).is_some_and(|b| b.id == door.id)
                {
                    continue;
                }
                let (Some(lo), Some(hi)) = (w.state_string(p), w.state_string(p.up())) else {
                    continue;
                };
                let facing = property(&lo, "facing");
                if property(&lo, "half") != Some("lower")
                    || property(&hi, "half") != Some("upper")
                    || facing != property(&hi, "facing")
                    || (facing != Some(face(x, z)) && facing != Some(face(-x, -z)))
                    || property(&lo, "open") != property(&hi, "open")
                {
                    continue;
                }
                if property(&lo, "open") == Some("true") {
                    if !dry(w, p) || self.attempt.is_none_or(|(q, _, _)| q != p) {
                        continue;
                    }
                    self.pause(p, s.tick);
                    let (tool, args) = travel(exit);
                    return Some((tool, args.with("allowSprint", false)));
                }
                if property(&lo, "open") != Some("false") {
                    continue;
                }
                let (_, tries, click) = self
                    .attempt
                    .filter(|&(q, _, _)| q == p)
                    .unwrap_or((p, 0, None));
                if click.is_some_and(|t| s.tick >= t && s.tick - t < 8) {
                    return Some(observe());
                }
                if tries >= 5 {
                    self.pause(p, s.tick);
                    continue;
                }
                let use_at = if door.id == "oak_door" {
                    p.up()
                } else {
                    let Some(button) = buttons(w, p, x, z) else {
                        continue;
                    };
                    // From directly beside the button there is no usable ray
                    // to its outer face. Take one dry step back for the click.
                    if distance == 1 {
                        let back = f.offset(-x, 0, -z);
                        if !dry(w, back) || !masonry(w, back.down()) {
                            continue;
                        }
                        self.attempt = Some((p, tries + 1, None));
                        let (tool, args) = travel(back);
                        return Some((tool, args.with("allowSprint", false)));
                    }
                    button
                };
                let args = xyz(use_at).with("face", face(-x, -z));
                let Some((result, c)) = crate::utility::command("world.use_block", &args, s, w)
                else {
                    continue;
                };
                // The generic tool checks the outer face of a full cube.
                // A button recessed into the wall sits 14/16 farther back,
                // where it can be visible around the near edge of the jamb.
                let recessed = door.id == "iron_door" && result.s("error") == Some("occluded");
                if result.get("error").is_some() && !recessed {
                    continue;
                }
                self.attempt = Some((p, tries + 1, None));
                if s.held().is_some_and(|i| !i.short().ends_with("_pickaxe")) {
                    let item = s
                        .inventory
                        .iter()
                        .take(36)
                        .flatten()
                        .find(|i| i.count > 0 && i.short().ends_with("_pickaxe"))?;
                    return Some((
                        "inventory.ensure_hotbar".into(),
                        Json::obj().with("item", item.id.as_str()),
                    ));
                }
                if door.id == "iron_door" && !c.use_click {
                    // Buttons occupy only the inner two sixteenths of the cell.
                    let at = use_at
                        .center()
                        .add(Vec3::new(x as f64 * 0.375, 0., z as f64 * 0.375));
                    let reach = if s.block_reach > 0. {
                        s.block_reach.min(4.5)
                    } else {
                        4.5
                    };
                    if !crate::interact::clear_pick_in_reach(w, s.eye(), use_at, at, reach) {
                        continue;
                    }
                    if recessed
                        && matches!(s.crosshair,
                        Some(crate::snapshot::Crosshair::Block { pos, face })
                        if pos == use_at && face == [-x, 0, -z])
                    {
                        // Preserve the verified rotation. The next observation
                        // must still confirm both halves of the open door.
                        self.attempt = Some((p, tries + 1, Some(s.tick)));
                        return Some(("player.interact_crosshair".into(), Json::obj()));
                    }
                    let (yaw, pitch) = crate::geom::look_angles(s.eye(), at);
                    return Some((
                        "player.look".into(),
                        Json::obj().with("yaw", yaw).with("pitch", pitch),
                    ));
                }
                self.attempt = Some((p, tries + 1, c.use_click.then_some(s.tick)));
                return Some(("world.use_block".into(), args));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::{Crosshair, Item},
    };

    fn door(w: &mut GridWorld, p: BlockPos, kind: &str, open: bool) {
        for (q, half) in [(p, "lower"), (p.up(), "upper")] {
            w.set(q,&format!("minecraft:{kind}_door[facing=east,half={half},hinge=left,open={open},powered=false]"));
        }
    }

    fn corridor(kind: &str) -> (Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let s = sim.snapshot();
        let mut w = sim.world;
        for x in 0..=3 {
            w.set(BlockPos::new(x, 63, 0), "stone_bricks");
        }
        let p = s.feet().offset(2, 0, 0);
        door(&mut w, p, kind, false);
        (s, w, p)
    }

    #[test]
    fn corridor_opens_with_pick_and_crosses_after_both_halves_confirm() {
        let (mut s, mut w, p) = corridor("oak");
        let mut policy = Endgame::solved_for_test(s.pos);
        s.inventory[0] = Some(Item::new("ender_eye", 12));
        s.inventory[1] = Some(Item::new("stone_pickaxe", 1));
        let (tool, args) = policy.room(&s, &w, false).unwrap();
        assert_eq!(tool, "inventory.ensure_hotbar");
        assert_eq!(args.s("item"), Some("minecraft:stone_pickaxe"));
        s.selected = 1;
        s.crosshair = Some(Crosshair::Block {
            pos: p.up(),
            face: [-1, 0, 0],
        });
        assert_eq!(policy.room(&s, &w, false).unwrap().0, "world.use_block");
        assert_eq!(policy.room(&s, &w, false).unwrap().0, "game.get_state");
        w.set(p, "oak_door[half=lower,facing=east,open=true]");
        assert!(policy.doors.next(&s, &w).is_none());
        door(&mut w, p, "oak", true);
        let (tool, args) = policy.room(&s, &w, false).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(3));
        for key in ["allowWater", "allowPlace", "allowBreak", "allowParkour"] {
            assert_eq!(args.b(key), Some(false));
        }
        door(&mut w, p, "oak", false);
        assert!(policy.doors.next(&s, &w).is_none());
    }

    #[test]
    fn iron_requires_paired_jamb_buttons_and_matching_crosshair() {
        let (mut s, mut w, p) = corridor("iron");
        let mut doors = Doors::default();
        let jamb = p.offset(0, 1, 1);
        let button = jamb.offset(-1, 0, 0);
        w.set(jamb, "stone_bricks");
        w.set(button, "stone_button[face=wall,facing=west,powered=false]");
        assert!(doors.next(&s, &w).is_none());
        w.set(
            jamb.offset(1, 0, 0),
            "stone_button[face=wall,facing=east,powered=false]",
        );
        assert_eq!(doors.next(&s, &w).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [-1, 0, 0],
        });
        let (tool, args) = doors.next(&s, &w).unwrap();
        assert_eq!(tool, "world.use_block");
        assert_eq!(args.i("x"), Some(1));
        assert_eq!(args.i("z"), Some(1));
        assert_eq!(args.s("face"), Some("west"));
        door(&mut w, p, "iron", true);
        w.set(p.offset(1, -1, 0), "lava");
        assert!(doors.next(&s, &w).is_none());
    }

    #[test]
    fn recessed_button_after_oak_crossing_wins_over_previous_room() {
        let (mut s, mut w, oak) = corridor("oak");
        let mut policy = Endgame::solved_for_test(s.pos);
        policy.survey = Survey::with_test_ray(s.pos);
        s.inventory[0] = Some(Item::new("iron_pickaxe", 1));
        s.crosshair = Some(Crosshair::Block {
            pos: oak.up(),
            face: [-1, 0, 0],
        });
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "world.use_block"
        );
        door(&mut w, oak, "oak", true);
        let (_, exit) = policy.sight_room(&s, &w, false).unwrap();
        assert_eq!(exit.i("x"), Some(3));
        s.pos = Vec3::new(3.42, 64., 0.5);
        s.tick += 20;
        for x in 3..=6 {
            w.set(BlockPos::new(x, 63, 0), "stone_bricks");
            w.set(BlockPos::new(x, 65, 1), "stone_bricks");
        }
        let iron = oak.offset(3, 0, 0);
        door(&mut w, iron, "iron", false);
        let button = iron.offset(-1, 1, 1);
        w.set(button, "stone_button[face=wall,facing=west,powered=false]");
        w.set(
            iron.offset(1, 1, 1),
            "stone_button[face=wall,facing=east,powered=false]",
        );
        assert_eq!(policy.sight_room(&s, &w, false).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [0, 0, -1],
        });
        assert_eq!(policy.sight_room(&s, &w, false).unwrap().0, "player.look");
        s.crosshair = Some(Crosshair::Block {
            pos: button,
            face: [-1, 0, 0],
        });
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "player.interact_crosshair"
        );
        assert_eq!(
            policy.sight_room(&s, &w, false).unwrap().0,
            "game.get_state"
        );
        door(&mut w, iron, "iron", true);
        let (tool, exit) = policy.sight_room(&s, &w, false).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(exit.i("x"), Some(6));
        assert_eq!(exit.b("allowBreak"), Some(false));
    }

    #[test]
    fn missing_footing_or_unresponsive_door_does_not_capture_search() {
        let (mut s, mut w, p) = corridor("oak");
        let mut doors = Doors::default();
        w.set(s.feet().down(), "stone");
        assert!(doors.next(&s, &w).is_none());
        w.set(s.feet().down(), "stone_bricks");
        w.set(p.offset(1, 0, 0), "water");
        assert!(doors.next(&s, &w).is_none());
        w.set(p.offset(1, 0, 0), "air");
        for _ in 0..5 {
            assert_eq!(doors.next(&s, &w).unwrap().0, "world.use_block");
        }
        assert!(doors.next(&s, &w).is_none());
        s.tick += 401;
        assert!(doors.next(&s, &w).is_some());
    }
}
