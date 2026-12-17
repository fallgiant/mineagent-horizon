//! Shield only during short ranged threats. Keep the navigator's exact
//! movement keys in world space, including diagonals on narrow treads.
use super::*;

#[derive(Default)]
pub(super) struct Watch {
    sighting: Option<(u64, u64)>,
    draw: Option<(i32, u64, u64)>,
}

pub(super) fn arrow_time(s: &Snapshot, e: &EntityInfo) -> Option<f64> {
    if !e.alive
        || !matches!(e.short_kind(), "arrow" | "spectral_arrow")
        || !e.pos.is_finite()
        || !e.vel.is_finite()
        || e.vel.length_sqr() < 0.04
        || e.pos.distance_sqr(s.pos) > 24. * 24.
    {
        return None;
    }
    // Predict the closest horizontal pass to our moving body. Finite
    // width allows for drag, interpolation, and slowing under guard.
    let offset = e.pos.sub(s.pos);
    let v = e.vel.sub(s.vel).horizontal();
    if v.length_sqr() < 0.04 {
        return None;
    }
    let t = -offset.dot(v) / v.length_sqr();
    if !(0.0..=13.).contains(&t) || offset.horizontal().add(v.scale(t)).length_sqr() > 1.5 * 1.5 {
        return None;
    }
    let y = offset.y + e.vel.y * t - 0.025 * t * (t - 1.);
    (-0.8..=2.8).contains(&y).then_some(t)
}

// A diving phantom closes before the ordinary melee counter can face it.
// Estimate the closest pass to a shield-slowed runner. Horizontal circling,
// an outbound climb and a stale stationary contact never request a block.
fn dive_time(s: &Snapshot, e: &EntityInfo) -> Option<f64> {
    if e.short_kind() != "phantom" || !s.automatic_threat(e)
        || !e.pos.is_finite() || !e.vel.is_finite() || e.vel.y >= -0.04
        || e.health.is_some_and(|h| !(h > 0.))
    { return None; }
    let delta = e.pos.sub(s.pos).sub(Vec3::new(0.,1.,0.));
    if delta.length_sqr() > 144. || delta.y < -0.6 || delta.horizontal_length() < 0.15 {
        return None;
    }
    let velocity = e.vel.sub(s.vel.horizontal().scale(0.25));
    if velocity.length_sqr() < 0.04 { return None; }
    let t = -delta.dot(velocity) / velocity.length_sqr();
    ((0.0..=11.).contains(&t) && delta.add(velocity.scale(t)).length_sqr() < 1.6 * 1.6)
        .then_some(t)
}

fn face(s: &Snapshot, c: &mut Controls, aim: Vec3) {
    let yaw = c.yaw.unwrap_or(s.yaw);
    let target = look_angles(s.pos, aim).0;
    let quarter = (crate::geom::wrap_degrees(target - yaw) / 90.).round() as i32;
    let (f, l) = (c.forward, c.strafe);
    (c.forward, c.strafe) = match quarter {
        1 => (-l, f),
        -1 => (l, -f),
        2 | -2 => (-f, -l),
        _ => (f, l),
    };
    c.yaw = Some(crate::geom::wrap_degrees(yaw + 90. * quarter as f32));
    c.pitch = Some(-25.);
    c.use_hold = true;
    c.sprint = false;
}

pub(super) fn drawing(e: &EntityInfo) -> Option<bool> {
    match e.short_kind() {
        "skeleton" | "stray" | "bogged" | "parched" => e.using_item,
        _ => None,
    }
}

impl Combat {
    pub(in crate::combat) fn guard_hand(s: &Snapshot, c: &mut Controls) -> bool {
        let free = |slot| {
            s.item(slot).is_none_or(|i| {
                i.short().ends_with("_sword")
                    || i.short().ends_with("_pickaxe")
                    || i.short() == "stick"
            })
        };
        if !s.blocking && !free(s.selected as usize) {
            c.select = (0..9).find(|&i| free(i)).map(|i| i as u8);
            return false;
        }
        true
    }

    // A held bite consumes Use before the offhand. Release and select
    // together, but never infer that the new slot is active on this tick.
    pub(crate) fn release_meal(&self, s: &Snapshot, c: &mut Controls) {
        if s.blocking || !s.item(s.selected as usize)
            .is_some_and(|i| inventory::food_value(&i.id).is_some())
        { return; }
        c.active = true;
        c.use_hold = false;
        c.use_click = false;
        if self.self_defense && self.shield_enabled && !s.offhand_cooldown
            && s.offhand().is_some_and(|i| i.short() == "shield" && i.count > 0
                && i.durability_left().is_none_or(|n| n > 0))
            && c.select.is_none() && c.inventory.is_empty() && c.actions.is_empty()
        {
            Self::guard_hand(s, c);
        }
    }

    pub(crate) fn guard_retreat(&mut self, s: &Snapshot, w: &dyn BlockView, c: &mut Controls) {
        if self.counter_runner(s, w, c) { return; }
        if !self.self_defense
            || !self.shield_enabled
            || self.paused
            || self.guard.is_some()
            || self.order.is_some()
            || !s.in_world
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || !s.pos.is_finite()
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || !c.active
            || c.use_hold
            || c.use_click
            || c.attack_hold
            || c.attack_click
            || c.select.is_some()
            || !c.inventory.is_empty()
            || !c.actions.is_empty()
            || s.offhand_cooldown
            || s.using_item
                && !s.blocking
                && self
                    .last_block_tick
                    .is_none_or(|t| s.tick.checked_sub(t) != Some(1))
            || !s.offhand().is_some_and(|i| {
                i.short() == "shield" && i.count > 0 && i.durability_left().is_none_or(|n| n > 0)
            })
        {
            return;
        }
        let dive = if s.integrated && s.on_ground && !c.jump && !c.sneak
            && c.interact_entity.is_none() && !s.inventory_pending
            && s.players.iter().all(|(id,_)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            && !s.entities.iter().any(|e| e.is_player || e.short_kind()=="player")
        {
            s.entities.iter().filter_map(|e| Some((e,dive_time(s,e)?)))
                .filter(|(e,_)| line_of_sight(w,s.eye(),e.eye()))
                .min_by(|a,b| a.1.total_cmp(&b.1))
        } else { None };
        // Never sacrifice sprint separation to a melee pursuer or lit fuse.
        // The dedicated creeper guard has already had first refusal.
        if s.entities.iter().any(|e| {
            e.alive
                && (e.fuse_lit
                    || !archer(e)
                        && !(dive.is_some() && e.short_kind() == "phantom")
                        && (e.hostile || e.targeting_me || e.is_player)
                        && e.pos.distance_sqr(s.pos) < 64.)
        }) {
            return;
        }
        let shot = s
            .entities
            .iter()
            .filter_map(|e| Some((e, arrow_time(s, e)?)))
            .filter(|(e, _)| line_of_sight(w, s.eye(), e.pos))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let shooter = s
            .entities
            .iter()
            .filter(|e| {
                archer(e)
                    && s.automatic_threat(e)
                    && e.pos.distance_sqr(s.pos) <= 16. * 16.
                    && e.health.is_none_or(|hp| hp > 0.)
                    && line_of_sight(w, s.eye(), e.eye())
            })
            .min_by_key(|e| (drawing(e) != Some(true), e.pos.block().dist_sqr(s.feet())));
        // A close bow can release an arrow too late for five ticks of shield
        // warmup. Cover one opening draw per encounter, not a held slowdown
        // for the entire chase. Actual incoming arrows override that window.
        let watch = &mut self.survival.retreat;
        let opening = shooter.is_some_and(|e| {
            let first = watch
                .sighting
                .filter(|&(_, last)| matches!(s.tick.checked_sub(last), Some(0..=10)))
                .map_or(s.tick, |(first, _)| first);
            watch.sighting = Some((first, s.tick));
            match drawing(e) {
                // The first observed draw can already be near release.
                // Guard immediately on that observation. A later complete
                // draw has a 20-tick pull, so keep sprinting for its start.
                Some(true) => {
                    let begin = watch
                        .draw
                        .filter(|&(id, _, last)| {
                            id == e.id && matches!(s.tick.checked_sub(last), Some(0..=1))
                        })
                        .map_or(s.tick, |(_, begin, _)| begin);
                    watch.draw = Some((e.id, begin, s.tick));
                    let elapsed = s.tick - begin;
                    elapsed <= 25 && (first == begin || elapsed >= 9)
                }
                Some(false) => watch.draw.is_some_and(|(id, _, last)| {
                    id == e.id && matches!(s.tick.checked_sub(last), Some(1..=10))
                }),
                None => matches!(s.tick - first, 11..=31),
            }
        });
        let aim = if let Some((e, _)) = shot {
            e.pos
        } else if let Some((e,_)) = dive {
            e.pos
        } else if let Some(e) = shooter
            && (opening || !c.moving())
        {
            e.pos
        } else {
            return;
        };
        // Main hand uses take priority over offhand blocking. Never issue
        // Use until a free hand or inert tool is actually observed.
        if !Self::guard_hand(s, c) { return; }
        face(s, c, aim);
        self.last_block_tick = Some(s.tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    fn fixture() -> (Combat, Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(40, "shield", 1);
        sim.give(0, "stone_pickaxe", 1);
        sim.give(38, "iron_chestplate", 1);
        sim.entities.push(EntityInfo {
            id: 4,
            kind: "minecraft:skeleton".into(),
            hostile: true,
            pos: Vec3::new(0.5, 64., 10.5),
            height: 1.9,
            alive: true,
            using_item: Some(true),
            ..Default::default()
        });
        (Combat::default(), sim.snapshot(), sim.world)
    }

    fn route() -> Controls {
        Controls {
            active: true,
            sprint: true,
            forward: 1.,
            yaw: Some(180.),
            ..Controls::idle()
        }
    }

    fn movement(c: &Controls) -> Vec3 {
        let yaw = c.yaw.unwrap();
        view_vector(yaw, 0.)
            .scale(c.forward as f64)
            .add(view_vector(yaw - 90., 0.).scale(c.strafe as f64))
    }

    #[test]
    fn charged_counter_preserves_escape_and_does_not_repeat_or_interrupt_use() {
        for case in ["hit","diagonal","click","remote","named","fuse","food","recharge","player","short","off_axis"] {
            let (mut combat,mut s,w)=fixture();
            s.integrated=case!="remote";
            s.attack_strength=if case=="recharge"{0.5}else{1.};
            s.inventory[0]=Some(Item::new("stone_axe",1));
            let e=&mut s.entities[0];
            e.kind="minecraft:zombie".into();
            e.pos=Vec3::new(if case=="diagonal"{2.}else if case=="off_axis"{1.3}else{0.5},64.,if case=="diagonal"{2.}else{2.9});
            e.width=0.6;
            e.custom_named=case=="named";
            e.fuse_lit=case=="fuse";
            e.is_player=case=="player";
            if case=="short" {s.entity_reach=1.5;}
            let mut input=route();
            input.use_hold=case=="food";
            input.use_click=case=="click";
            let mut c=input.clone();
            combat.guard_retreat(&s,&w,&mut c);
            assert!(!c.attack_click);
            s.millis+=60;
            let mut c=input.clone();
            combat.guard_retreat(&s,&w,&mut c);
            assert_eq!(c.attack_click,matches!(case,"hit"|"diagonal"),"{case}");
            assert!(movement(&c).normalize().dot(movement(&input).normalize())>0.999);
            s.millis+=60;
            combat.guard_retreat(&s,&w,&mut input);
            assert!(!input.attack_click);
        }
    }
    #[test]
    fn diving_phantom_guard_tracks_impact_then_releases_without_turning_the_escape() {
        for case in ["dive","outbound","circling","miss","zombie","jump","roof","remote","fuse","arrow"] {
            let (mut combat,mut s,mut w)=fixture();
            s.integrated=case!="remote";
            s.health=5.2;
            s.entities[0].kind="minecraft:phantom".into();
            s.entities[0].height=0.5;
            s.entities[0].pos=s.pos.add(Vec3::new(5.,4.,0.));
            s.entities[0].vel=Vec3::new(-0.625,-0.375,0.);
            let mut input=Controls { strafe:1., ..route() };
            match case {
                "outbound"=>s.entities[0].vel=Vec3::new(0.625,0.375,0.),
                "circling"=>s.entities[0].vel=Vec3::new(-0.6,0.,0.),
                "miss"=>s.entities[0].vel.z=0.6,
                "zombie"|"fuse"=>s.entities.push(EntityInfo {
                    id:7,hostile:true,alive:true,kind:"minecraft:zombie".into(),fuse_lit:case=="fuse",
                    pos:s.pos.add(Vec3::new(0.,0.,if case=="fuse"{10.}else{6.})),..Default::default()
                }),
                "jump"=>input.jump=true,
                "roof"=>{ for x in 1..=4 { w.set(s.feet().offset(x,3,0),"stone"); } }
                "arrow"=>s.entities.push(EntityInfo {
                    id:8,alive:true,kind:"minecraft:arrow".into(),
                    pos:s.pos.add(Vec3::new(0.,1.5,6.)),vel:Vec3::new(0.,0.,-1.5),..Default::default()
                }),
                _=>{}
            }
            let path=movement(&input);
            combat.guard_retreat(&s,&w,&mut input);
            assert_eq!(input.use_hold,matches!(case,"dive"|"arrow"),"{case}");
            assert_eq!(input.sprint,!input.use_hold,"{case}");
            assert!(movement(&input).distance(path)<1e-5 && !input.attack_click,"{case}");
            if case=="arrow" { assert!(view_vector(input.yaw.unwrap(),0.).z>0.99); }
            if case=="dive" {
                assert!(view_vector(input.yaw.unwrap(),0.).x>0.99);
                s.tick+=1;
                s.entities[0].vel.y=0.3;
                let mut escape=route();
                combat.guard_retreat(&s,&w,&mut escape);
                assert!(escape.sprint && !escape.use_hold);
            }
        }
    }

    #[test]
    fn guard_preserves_signed_world_input_during_turns() {
        let (mut combat, s, w) = fixture();
        for yaw in [-179., -125., -90., -31., 0., 43., 89., 137., 185.] {
            for strafe in [-1., 0., 1.] {
                let mut c = Controls {
                    strafe,
                    yaw: Some(yaw),
                    ..route()
                };
                let path = movement(&c);
                combat.guard_retreat(&s, &w, &mut c);
                assert!(c.use_hold && !c.sprint && !c.attack_click);
                assert!(view_vector(c.yaw.unwrap(), 0.).z > 0.7);
                assert!(movement(&c).distance(path) < 1e-5);
            }
        }
    }

    #[test]
    fn seen_draw_covers_warmup_and_release_then_sprints_between_shots() {
        let (mut combat, mut s, w) = fixture();
        for tick in 0..90 {
            s.tick = tick;
            s.entities[0].using_item = Some(tick < 20 || (60..80).contains(&tick));
            // A shield is in use before the block delay has elapsed.
            s.using_item = (1..5).contains(&tick);
            let mut c = route();
            combat.guard_retreat(&s, &w, &mut c);
            assert_eq!(c.use_hold, tick < 30 || tick >= 69, "tick {tick}");
            assert_eq!(c.sprint, !c.use_hold);
        }
    }

    #[test]
    fn missing_draw_signal_is_bounded_and_real_arrow_interrupts_sprint() {
        let (mut combat, mut s, w) = fixture();
        s.entities[0].using_item = None;
        for tick in 0..50 {
            s.tick = tick;
            let mut c = route();
            combat.guard_retreat(&s, &w, &mut c);
            assert_eq!(c.use_hold, (11..=31).contains(&tick));
        }
        s.entities[0].using_item = Some(false);
        s.entities.push(EntityInfo {
            id: 8,
            alive: true,
            kind: "minecraft:arrow".into(),
            pos: s.pos.add(Vec3::new(10., 1.5, 0.)),
            ..Default::default()
        });
        for (vel, guard) in [(0., false), (1.6, false), (-1.6, true)] {
            s.entities[1].vel = Vec3::new(vel, 0., 0.);
            let mut c = route();
            combat.guard_retreat(&s, &w, &mut c);
            assert_eq!(c.use_hold, guard);
            if guard {
                assert!(view_vector(c.yaw.unwrap(), 0.).x > 0.99);
            }
        }
    }

    #[test]
    fn creeper_and_melee_separation_come_first_and_block_requires_a_safe_hand() {
        let (mut combat, mut s, mut w) = fixture();
        for kind in ["creeper", "spider", "zombie"] {
            s.entities.push(EntityInfo {
                id: 9,
                alive: true,
                hostile: true,
                kind: kind.into(),
                pos: s.pos.add(Vec3::new(5., 0., -1.)),
                ..Default::default()
            });
            let mut c = route();
            combat.guard_retreat(&s, &w, &mut c);
            assert!(c.sprint && !c.use_hold && c.forward == 1.);
            s.entities.pop();
        }
        s.inventory[0] = Some(Item::new("water_bucket", 1));
        let mut c = route();
        combat.guard_retreat(&s, &w, &mut c);
        assert!(c.select.is_some() && !c.use_hold);
        s.selected = c.select.unwrap();
        s.offhand_cooldown = true;
        let mut c = route();
        combat.guard_retreat(&s, &w, &mut c);
        assert!(!c.use_hold);
        s.offhand_cooldown = false;
        w.set(s.feet().offset(0, 1, 3), "stone");
        combat.guard_retreat(&s, &w, &mut c);
        assert!(!c.use_hold);
    }
}
