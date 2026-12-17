//! A gap between scout retreats can be shorter than the workshop cooldown.
//! Start food here, but leave the actual use and receipt to Brain::arbitrate.
use super::*;

// Use horizontal range so a drop from a ledge cannot erase the margin.
// This early handoff is deliberately limited to an all-melee pursuit.
// A second spider, even concealed behind a tree, needs the same clearance.
pub(super) fn pack_gap(s: &Snapshot) -> bool {
    s.entities.iter().filter(|e| e.alive && e.hostile).all(|e| {
        let distance = e.pos.sub(s.pos).horizontal_length();
        e.pos.is_finite() && match e.short_kind() {
            "spider" | "zombie" | "husk" | "zombie_villager" => distance >= 14.,
            _ => distance >= 24.,
        }
    })
}

// A pending resource survey can continue while menus and stationary work
// remain unsafe. Prefer a long dry sprint away from the pack. At the end of
// a clearing, compare both flanks instead of braking against the boundary.
pub(super) fn dry(w: &dyn BlockView, p: BlockPos) -> bool {
    footing(w, p)
        && w.block(p.down()).is_some_and(|b| {
            b.full()
                && !b.dangerous
                && !b.unsafe_floor
                && !matches!(b.id.as_str(), "soul_sand" | "honey_block")
        })
        && [p, p.up()].into_iter().all(|q| {
            w.block(q)
                .is_some_and(|b| !b.dangerous && !b.climbable && b.is_air())
        })
}

fn lane(s: &Snapshot, w: &dyn BlockView) -> Option<Vec<crate::path::Move>> {
    let mut choices = Vec::new();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for n in 1..=12 {
            let p = s.feet().offset(dx * n, 0, dz * n);
            if !dry(w, p) {
                break;
            }
            // Allow the pack to close about two thirds of each sprinted
            // block. Actual positions are checked again on every tick.
            let margin = s
                .entities
                .iter()
                .filter(|e| e.alive && e.hostile)
                .map(|e| e.pos.sub(p.bottom_center()).horizontal_length())
                .fold(24., f64::min)
                - 0.67 * f64::from(n);
            if margin < 5.25 {
                break;
            }
            if n >= 8 {
                choices.push((margin.min(10.) + 0.25 * f64::from(n), p));
            }
        }
    }
    let (_, to) = choices.into_iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    let cost = |_: &crate::blocks::BlockInfo| None;
    let mut ctx = crate::path::PathContext::new(w, &cost);
    ctx.allow_break = false;
    ctx.allow_place = false;
    ctx.allow_parkour = false;
    ctx.allow_water = false;
    ctx.max_fall = 1;
    let path = crate::path::plan(&ctx, s.feet(), &Goal::Block(to), 96);
    let f = s.feet();
    let (dx, dz) = ((to.x - f.x).signum(), (to.z - f.z).signum());
    (path.complete
        && !path.moves.is_empty()
        && path.moves.iter().all(|m| {
            m.to == m.from.offset(dx, 0, dz) && m.sprint && m.breaks.is_empty() && m.place.is_none()
        }))
    .then_some(path.moves)
}

pub(super) fn resume_survey(
    c: &mut Campaign,
    nav: &mut Navigator,
    task: &mut Option<NavTask>,
    result: &Json,
    events: &EventStore,
    s: &Snapshot,
    w: &dyn BlockView,
) -> bool {
    let active = c.phase == "exploring"
        && c.last.s("strategy") == Some("flank_survey")
        && matches!(task, Some(NavTask::Goto));
    let ready = s.on_ground
        && s.food > 14
        && s.health > 16.5
        && !s.on_fire
        && s.hurt_time == 0
        && s.damage_taken == 0.
        && !s.using_item
        && s.entities.iter().filter(|e| e.alive && e.hostile).all(|e| {
            let d = e.pos.sub(s.pos).horizontal_length();
            e.pos.is_finite()
                && !e.fuse_lit
                && (d >= 28.
                    || matches!(
                        e.short_kind(),
                        "spider" | "zombie" | "husk" | "zombie_villager"
                    ) && d >= if active { 5.25 } else { 6.75 })
        });
    if active {
        if ready
            && nav.active()
            && nav.replans == 0
            && nav.index < nav.moves.len()
            && nav.moves[nav.index..].iter().take(3).all(|m| {
                dry(w, m.to)
                    && s.entities
                        .iter()
                        .filter(|e| e.alive && e.hostile)
                        .all(|e| e.pos.sub(m.to.bottom_center()).horizontal_length() >= 5.)
            })
        {
            return true;
        }
        nav.stop();
        *task = None;
        c.phase = "replanning";
        c.retry_evade = 0;
        return false;
    }
    if !ready
        || !c.awaiting
        || task.is_some()
        || c.attempts >= c.limit
        || result.s("phase") != Some("needs_assistance")
        || result.s("goal") != Some("dragon")
        || !c.melee_runner.is_some_and(|(id, until)| {
            s.millis < until.saturating_add(4000)
                && s.entity(id)
                    .is_some_and(|e| e.alive && e.hostile && e.pos.distance_sqr(s.pos) < 16. * 16.)
        })
    {
        return false;
    }
    let Some(hint) = result.get("next").filter(|n| {
        matches!(n.s("kind"), Some("scout" | "forage"))
            && n.get("lookFor")
                .and_then(Json::as_array)
                .is_some_and(|ids| !ids.is_empty())
    }) else {
        return false;
    };
    let mut history = events
        .events
        .iter()
        .rev()
        .take(24)
        .take_while(|e| s.millis.saturating_sub(e.at_ms) < 5000)
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "retreat_meal" | "ate" | "eat_failed" | "campaign_started"
            )
        });
    if !history.next().is_some_and(|e| e.kind == "ate")
        || !history.next().is_some_and(|e| e.kind == "retreat_meal")
    {
        return false;
    }
    let Some(steps) = lane(s, w) else {
        return false;
    };
    let end = steps.last().unwrap().to;
    c.evade.stop();
    c.retry_evade = 0;
    c.awaiting = false;
    c.steps += result.i("steps").unwrap_or(0) as u32;
    c.last = result
        .clone()
        .with("strategy", "flank_survey")
        .with("destination", end.arr());
    c.scout_hint = hint.clone();
    c.last_survey = Some(s.feet());
    c.resurvey = s.millis + 600;
    c.next = s.millis;
    c.phase = "exploring";
    nav.start(
        Goal::Block(end),
        NavSettings {
            allow_break: false,
            allow_place: false,
            allow_water: false,
            allow_parkour: false,
            allow_sprint: true,
            max_fall: 1,
            max_nodes: 96,
            max_fruitless_replans: 1,
            ..Default::default()
        },
    );
    nav.moves = steps;
    nav.segment_complete = true;
    *task = Some(NavTask::Goto);
    true
}

impl Brain {
    // A survey can run for several seconds without a mission handoff.
    // Crossing into melee range below 18 food then loses the regeneration
    // window for the entire chase. Pause only for a visible slow walker
    // on the route ahead. The destination and navigation task stay intact.
    pub(in crate::brain) fn approach_bite(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        if !(15..=17).contains(&s.food) || !matches!(self.nav_task, Some(NavTask::Goto))
            || !self.nav.active() || self.mission.is_some() || self.eating.is_some()
            || self.eat_job.is_some() || self.combat.order.is_some() || self.combat.guard.is_some()
            || self.jobs.running().is_some() || self.workshop.busy() || self.extra.paused
            || self.extra.busy() || !self.pending_inventory.is_empty()
            || self.pending_select.is_some() || self.pending_look.is_some()
            || !s.integrated || !s.on_ground || s.health < 18. || s.on_fire
            || s.screen_open || s.menu.is_some() || s.in_water || s.in_lava || s.eye_in_water
            || s.using_item || s.blocking || s.hurt_time > 0 || s.damage_taken > 0.
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
        {
            return None;
        }
        let c = self.campaign.as_ref()?;
        let stage = c.stages.get(c.index)?;
        if stage.s("goal") != Some("credits") || stage.b("freshWorld") != Some(true)
            || c.phase != "exploring" || c.awaiting || c.last.s("strategy") != Some("surface_forage")
            || c.evade.active() || c.campaign_input.is_some() || c.death.is_some()
            || c.reclaim.active() || c.boat.active() || c.entry.is_some() || c.work_after > s.millis
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            return None;
        }
        let Goal::Block(to) = self.nav.goal.as_ref()? else { return None };
        let mut approaching = None;
        for e in &s.entities {
            if e.is_player { return None; }
            if !e.hostile || !e.alive { continue; }
            let d = e.pos.sub(s.pos).horizontal_length();
            if !d.is_finite() || d < 14. { return None; }
            if d >= 24. { continue; }
            if !matches!(e.short_kind(), "zombie" | "zombie_villager" | "husk")
                || !(1.7..=2.1).contains(&e.height)
            {
                return None;
            }
            if d <= 20. && (e.pos.y - s.pos.y).abs() <= 5.
                && e.pos.sub(to.bottom_center()).horizontal_length() < 8.
            {
                approaching = Some(e);
            }
        }
        let walker = approaching?;
        if self.events.events.iter().rev().take_while(|e| s.millis.saturating_sub(e.at_ms) < 30_000)
                .any(|e| e.kind == "approach_meal")
        {
            return None;
        }
        // Prefer saturation for the imminent fight. Require a second safe
        // ration so this preventive stop cannot consume the final meal.
        let mut units = 0;
        let slot = (0..36).filter_map(|i| {
            let item = s.item(i)?;
            if item.count == 0 || matches!(item.short(), "chicken" | "golden_apple" | "enchanted_golden_apple") {
                return None;
            }
            let (value, saturation) = inventory::food_value(&item.id)?;
            if value >= 3 { units += item.count; }
            (value + s.food >= 20 && saturation >= 6.).then_some(((saturation * 10.) as u32, i < 9, i))
        }).max()?.2;
        if units < 2 || !dry(w, s.feet()) || !crate::combat::line_of_sight(w, s.eye(), walker.eye()) {
            return None;
        }
        self.stage_gap_meal(s, slot, "approach_meal")
    }

    pub(super) fn retreat_meal(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let c = self.campaign.as_ref()?;
        let stage = c.stages.get(c.index)?;
        let ration = c.pillager_gap.filter(|&(_,until)| s.food <= 13 && s.millis < until);
        // A well-armored runner can burn the entire sprint reserve without
        // losing much health. Require a recent tracked pursuit, not merely
        // a cooldown left by an unrelated job or a generic hunger reading.
        let chase = s.food <= 14 && c.melee_runner.is_some_and(|(_,until)|
            s.millis < until.saturating_add(4000));
        // A sustained sprint may have carried us past the normal quiet
        // interval. Do not turn this into a general-purpose auto-eater.
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || c.work_after == 0
            || s.millis > c.work_after.saturating_add(3000)
            || match &self.mission {
                Some(m) => !c.awaiting || !m.can_pause_for_meal(s),
                // A failed furnace job can be awaiting collection for the
                // entire pursuit. Do not clear its result or restart work.
                None => c.awaiting && !(chase
                    && self.mission_result.b("active") == Some(false)
                    && self.mission_result.s("goal") == Some("dragon")
                    && matches!(self.mission_result.s("phase"),Some("job_failed"|"needs_assistance"))),
            }
            || c.evade.active()
            || c.death.is_some()
            || c.campaign_input.is_some()
            || c.gold_pin.is_some()
            || c.gravel.active()
            || c.boat.active()
            || c.reclaim.active()
            || c.entry.is_some()
            || self.nav_task.is_some()
            || self.clear.is_some()
            || self.jobs.running().is_some()
            || self.eating.is_some()
            || self.eat_job.is_some()
            || !self.pending_inventory.is_empty()
            || self.pending_select.is_some()
            || self.pending_look.is_some()
            || self.combat.order.is_some()
            || self.combat.guard.is_some()
            || self.workshop.busy()
            || self.extra.paused
            || self.extra.busy()
            || !s.integrated
            || s.entities.iter().any(|e| e.is_player)
            || !s
                .players
                .iter()
                .all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
            || !s.on_ground
            || s.on_fire
            || s.in_water
            || s.in_lava
            || s.eye_in_water
            || s.using_item
            || s.blocking
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !(0.0 < s.health && (ration.is_some() || chase || s.health <= 16.5 && s.health < s.max_health))
            || s.food > 17
            || !w.block(s.feet().down()).is_some_and(|b| b.standable())
            || ![s.feet(), s.feet().up()]
                .iter()
                .all(|&p| w.block(p).is_some_and(|b| b.passable()))
        {
            return None;
        }
        // A corner can hide an approaching mob for a single frame. Count
        // concealed threats too, and allow more room for fast/ranged mobs.
        for e in s.entities.iter().filter(|e| e.hostile && e.alive) {
            // Only this recently observed pursuer can be screened by the wall.
            // Other shooters retain the full margin, even behind terrain.
            if ration.is_some_and(|(id,_)| e.id==id) && e.short_kind()=="pillager"
                && protected_gap(w,s.pos,e.eye()) { continue; }
            let radius = match e.short_kind() {
                "zombie" | "zombie_villager" | "husk" if e.height >= 1.7 => 9.,
                "skeleton" | "stray" | "bogged" | "pillager" | "witch" | "drowned" => 21.,
                _ => 13.,
            };
            if !e.pos.is_finite() || e.pos.distance_sqr(s.pos) < radius * radius {
                return None;
            }
        }
        // Prefer reaching regeneration in one meal, then minimize overflow.
        // Preserve exceptional foods and never take the shield out of offhand.
        let slot = (0..36)
            .filter_map(|i| {
                let item = s.item(i)?;
                if item.count == 0
                    || matches!(
                        item.short(),
                        "chicken" | "golden_apple" | "enchanted_golden_apple"
                    )
                {
                    return None;
                }
                let (value, saturation) = inventory::food_value(&item.id)?;
                let after = s.food + value;
                Some((
                    (
                        after.min(18),
                        std::cmp::Reverse(after.saturating_sub(20)),
                        (saturation * 10.) as u32,
                        i < 9,
                    ),
                    i,
                ))
            })
            .max_by_key(|(score, _)| *score)?
            .1;
        self.stage_gap_meal(s, slot, "retreat_meal")
    }

    pub(super) fn stage_gap_meal(&mut self, s: &Snapshot, slot: usize, kind: &str) -> Option<Controls> {
        let staging = if slot < 9 {
            slot as u8
        } else {
            // Only stage over non-edibles. A delayed inventory update must
            // never present raw chicken or an exceptional food to use_hold.
            (0..9)
                .rev()
                .filter(|&i| {
                    s.item(i).is_none_or(|it| {
                        !matches!(it.short(), "shield" | "totem_of_undying")
                            && !inventory::is_weapon(&it.id)
                            && inventory::food_value(&it.id).is_none()
                    })
                })
                .max_by_key(|&i| s.item(i).is_none())? as u8
        };
        let (select, ops) = inventory::hold(s, slot, staging);
        self.eating = Some((s.millis, s.food, select));
        self.pending_inventory.extend(ops);
        self.event(
            kind,
            Json::obj().with("food", s.food).with("slot", slot as u32),
        );
        // Drain the queued swap before selecting, even if the previous
        // staging slot contained a different edible item.
        (!self.pending_inventory.is_empty()).then(Controls::idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item, OFFHAND};

    fn gap() -> (Brain, Snapshot, GridWorld) {
        let mut b = Brain::new("qa", "session".into());
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.integrated = true;
        s.health = 12.72;
        s.food = 13;
        s.millis = 9000;
        s.inventory[3] = Some(Item::new("cooked_porkchop", 1));
        s.inventory[OFFHAND] = Some(Item::new("shield", 1));
        let args = Json::obj().with("goal", "credits").with("freshWorld", true);
        let result = b.call("agent.campaign_start", &args, &s, &sim.world);
        assert_eq!(result.b("active"), Some(true), "{result}");
        b.campaign.as_mut().unwrap().work_after = 11000;
        (b, s, sim.world)
    }

    fn crossing() -> (Brain, Snapshot, GridWorld) {
        let (mut b,mut s,w)=gap();
        s.food=17;
        s.health=20.;
        s.inventory[4]=Some(Item::new("porkchop",1));
        s.entities.push(EntityInfo {
            id: 47, kind:"minecraft:zombie".into(), hostile:true, alive:true, height:1.95,
            pos:Vec3::new(15.,64.,0.5), ..Default::default()
        });
        let c=b.campaign.as_mut().unwrap();
        c.work_after=0;
        c.phase="exploring";
        c.last=Json::obj().with("strategy","surface_forage");
        b.nav_task=Some(NavTask::Goto);
        b.nav.start(Goal::Block(s.feet().offset(13,0,5)),NavSettings::default());
        (b,s,w)
    }

    #[test]
    fn surface_survey_preserves_route_and_fills_saturation_ahead_of_contact() {
        let (mut b,mut s,w)=crossing();
        let goal=b.nav.goal.clone();
        b.mission_escape(&s,&w);
        assert_eq!(b.eating,Some((s.millis,17,Some(3))));
        assert_eq!(b.nav.goal,goal);
        assert!(b.nav.active() && b.pending_inventory.is_empty());
        // A failed use may not freeze an active survey by retrying forever.
        b.eating=None;
        s.millis+=6_100;
        b.approach_bite(&s,&w);
        assert!(b.eating.is_none());
    }

    #[test]
    fn surface_survey_does_not_stop_for_an_unsafe_or_irrelevant_meal() {
        for case in 0..11 {
            let (mut b,mut s,mut w)=crossing();
            match case {
                0 => s.entities[0].height=0.97,
                1 => s.entities[0].pos.x=14.,
                2 => s.entities[0].pos.x=-14.,
                3 => s.entities[0].kind="minecraft:skeleton".into(),
                4 => s.inventory[4]=None,
                5 => s.inventory[4]=Some(Item::new("chicken",1)),
                6 => s.food=18,
                7 => w.set(s.feet().down(),"air"),
                8 => w.set(s.feet().offset(5,1,0),"stone"),
                9 => s.integrated=false,
                _ => s.entities.push(EntityInfo {id:48,kind:"minecraft:spider".into(),hostile:true,
                    alive:true,pos:Vec3::new(18.,64.,0.),..Default::default()}),
            }
            b.approach_bite(&s,&w);
            assert!(b.eating.is_none() && b.pending_inventory.is_empty(),"case {case}");
        }
    }

    #[test]
    fn fresh_credits_child_sprints_before_first_hit_then_eats_without_losing_mission() {
        let (mut b, mut s, w) = gap();
        b.campaign.as_mut().unwrap().work_after = 0;
        s.food = 15;
        for (id, x, z) in [(41, 4.8, -0.5), (42, 6.3, 1.5)] {
            s.entities.push(EntityInfo {
                id,
                kind: "minecraft:zombie".into(),
                alive: true,
                hostile: true,
                pos: Vec3::new(x, 64., z),
                height: 1.95,
                ..Default::default()
            });
        }
        // Run normal arbitration. campaign_tick starts a child mission
        // before the very first safety decision, unlike direct escape tests.
        b.tick(&s, &w);
        assert!(b.mission.is_some());
        assert_eq!(b.campaign_status(&s).s("phase"), Some("evading_mobs"));
        assert!(b.campaign.as_ref().unwrap().evade.settings.allow_sprint);
        for i in 1..=5 {
            s.millis += 1000;
            s.pos.x -= 4.;
            for e in &mut s.entities {
                e.pos.x -= 2.1;
            }
            b.tick(&s, &w);
            assert!(b.eating.is_none(), "unsafe meal at leg {i}");
        }
        s.millis += 1000;
        s.pos.x -= 4.;
        for e in &mut s.entities {
            e.pos.x -= 2.1;
        }
        // Block separation reaches 16 while physical distance is still
        // 15.73. The guarded handoff must win over ordinary mission eating.
        let separation = s.pos.distance_sqr(s.entities[0].pos);
        assert!((225.0..256.0).contains(&separation));
        assert_eq!(b.tick(&s, &w).select, Some(3));
        assert!(b.events.events.iter().any(|e| e.kind == "retreat_meal"));
        assert!(b.mission.is_some());
        s.millis += 50;
        s.selected = 3;
        s.pitch = -65.;
        assert!(b.tick(&s, &w).use_hold);
        s.food = 20;
        s.millis += 1650;
        b.tick(&s, &w);
        assert!(b.eating.is_none() && b.mission.is_some());
    }

    #[test]
    fn armored_runner_makes_a_gap_before_collecting_a_failed_furnace_result() {
        let (mut b, mut s, w) = gap();
        s.food = 14;
        s.health = 17.24;
        s.inventory[3] = Some(Item::new("cooked_mutton", 1));
        s.entities.push(EntityInfo {
            id: 41, kind: "minecraft:zombie".into(), alive: true, hostile: true,
            pos: Vec3::new(7.5, 64., 0.5), height: 1.95, ..Default::default()
        });
        b.campaign.as_mut().unwrap().awaiting = true;
        b.mission_result = Json::obj().with("active",false).with("phase","job_failed")
            .with("goal","dragon").with("job","job-56");
        assert!(b.campaign_escape(&s,&w).is_some());
        assert!(matches!(b.campaign.as_ref().unwrap().evade.goal,Some(Goal::RunAway{distance:16.,..})));
        assert!(b.eating.is_none());
        s.millis += 1500;
        s.entities[0].pos.x = 11.;
        assert!(b.campaign_escape(&s,&w).is_some());
        assert!(b.eating.is_none());
        s.millis += 2000;
        s.entities[0].pos.x = 17.;
        assert_eq!(b.tick(&s,&w).select,Some(3));
        assert!(b.campaign.as_ref().unwrap().awaiting);
        assert_eq!(b.mission_result.s("job"),Some("job-56"));
        s.selected = 3;
        s.pitch = -65.;
        s.millis += 50;
        assert!(b.tick(&s,&w).use_hold);
        s.millis += 1650;
        s.food = 20;
        b.tick(&s,&w);
        assert!(b.eating.is_none());
        assert!(b.events.events.iter().any(|e|e.kind=="ate"));
    }

    #[test]
    fn hungry_spider_chase_drops_stale_forage_and_needs_room_from_both() {
        let (mut b,mut s,w)=gap();
        s.health=20.;
        s.food=12;
        s.inventory[3]=Some(Item::new("cooked_chicken",1));
        let c=b.campaign.as_mut().unwrap();
        c.phase="foraging";
        c.last=Json::obj().with("action","baritone.goto").with("next",Json::obj().with("kind","forage"));
        b.nav_task=Some(NavTask::Goto);
        b.nav.start(Goal::Block(s.feet().offset(10,0,0)),NavSettings::default());
        for (id,x) in [(10,5.5),(11,6.5)] {
            s.entities.push(EntityInfo{id,kind:"minecraft:spider".into(),alive:true,hostile:true,
                pos:Vec3::new(x,64.,0.5),height:0.9,..Default::default()});
        }
        assert!(b.campaign_escape(&s,&w).is_some());
        assert!(b.nav_task.is_none());
        assert!(matches!(b.campaign.as_ref().unwrap().evade.goal,Some(Goal::RunAway{distance:16.,..})));
        s.millis+=2000;
        s.entities[0].pos.x=17.;
        s.entities[1].pos.x=12.5;
        b.campaign_escape(&s,&w);
        assert!(b.eating.is_none());
        s.entities[1].pos.x=14.;
        s.millis+=50;
        b.campaign_escape(&s,&w);
        assert!(b.eating.is_some());
    }

    #[test]
    fn takes_the_spider_gap_before_a_forced_turn_and_finishes_one_bite() {
        let (mut b,mut s,w) = gap();
        s.health=20.;
        s.food=10;
        s.inventory[0]=Some(Item::new("cooked_beef",2));
        s.inventory[3]=None;
        b.campaign.as_mut().unwrap().work_after=0;
        for (id,x) in [(41,3.8),(42,6.)] {
            s.entities.push(EntityInfo{id,kind:"minecraft:spider".into(),alive:true,hostile:true,
                pos:Vec3::new(x,64.,0.5),height:0.9,..Default::default()});
        }
        b.tick(&s,&w);
        assert!(b.campaign.as_ref().unwrap().evade.active());
        // Both pursuers are on the same side of a bounded clearing.
        // The runner must not wait for the unreachable 16-block endpoint.
        for (delta,first,other) in [(1200,6.,8.),(1100,9.,11.),(1500,13.6,15.1),(300,14.2,13.9)] {
            s.millis+=delta;
            s.tick+=delta/50;
            s.entities[0].pos.x=s.pos.x+first;
            s.entities[1].pos.x=s.pos.x+other;
            b.tick(&s,&w);
            assert!(b.eating.is_none());
        }
        s.entities[1].pos.x=s.pos.x+16.3;
        s.food=9;
        s.pitch=-65.;
        s.tick+=1;
        s.millis+=50;
        assert!(b.tick(&s,&w).use_hold);
        s.using_item=true;
        for i in 1..=32 {
            s.tick+=1;
            s.millis+=50;
            s.entities[0].pos.x-=0.2;
            s.entities[1].pos.x-=0.17;
            assert!(b.tick(&s,&w).use_hold,"interrupted on bite tick {i}");
        }
        s.using_item=false;
        s.tick+=1;
        s.millis+=50;
        s.food=17;
        b.tick(&s,&w);
        assert!(b.eating.is_none());
        assert_eq!(b.events.events.iter().filter(|e|e.kind=="ate").count(),1);
        assert_eq!(b.events.events.iter().filter(|e|e.kind=="retreat_meal").count(),1);
    }

    #[test]
    fn resumed_wood_survey_turns_away_from_both_pursuers_and_aborts_if_cut_off() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut b, mut s, mut w) = gap();
            s.food = 15;
            s.health = 20.;
            let f = s.feet();
            w.set(f.offset(-2 * x, 0, -2 * z), "stone");
            for (id, d, swing) in [(41, 8, 0), (42, 9, 3)] {
                s.entities.push(EntityInfo {
                    id,
                    kind: "minecraft:spider".into(),
                    alive: true,
                    hostile: true,
                    pos: f
                        .offset(x * d - z * swing, 0, z * d + x * swing)
                        .bottom_center(),
                    height: 0.9,
                    ..Default::default()
                });
            }
            let c = b.campaign.as_mut().unwrap();
            c.awaiting = true;
            c.melee_runner = Some((41, s.millis + 1500));
            let hint = Json::obj()
                .with("kind", "scout")
                .with("lookFor", vec!["oak_log"]);
            b.mission_result = Json::obj()
                .with("phase", "needs_assistance")
                .with("goal", "dragon")
                .with("next", hint.clone())
                .with("steps", 3);
            b.events.push("retreat_meal", s.millis - 1700, Json::obj());
            b.events.push("ate", s.millis - 50, Json::obj());
            b.campaign_escape(&s, &w);
            let c = b.campaign.as_ref().unwrap();
            assert_eq!(c.phase, "exploring");
            assert_eq!(c.scout_hint, hint);
            assert!(!c.awaiting && !c.evade.active() && c.steps == 3);
            assert!(b.campaign_work_unsafe(&s));
            assert!(
                b.nav.moves.len() >= 8
                    && b.nav.moves.iter().all(|m| m.sprint
                        && m.to == m.from.offset(z, 0, -x)
                        && m.breaks.is_empty()
                        && m.place.is_none())
            );
            s.millis += 50;
            s.entities[1].pos = f.offset(z * 4, 0, -x * 4).bottom_center();
            b.campaign_escape(&s, &w);
            assert!(b.nav_task.is_none() && !b.nav.active());
            assert_eq!(b.campaign.as_ref().unwrap().steps, 3);
        }
    }

    #[test]
    fn flank_requires_real_scout_receipts_and_a_dry_exit() {
        let (mut b, mut s, mut w) = gap();
        s.food = 15;
        s.health = 20.;
        s.entities.push(EntityInfo {
            id: 41,
            kind: "minecraft:spider".into(),
            alive: true,
            hostile: true,
            pos: s.feet().offset(8, 0, 0).bottom_center(),
            height: 0.9,
            ..Default::default()
        });
        let c = b.campaign.as_mut().unwrap();
        c.awaiting = true;
        c.melee_runner = Some((41, s.millis + 1500));
        let hint = Json::obj()
            .with("kind", "scout")
            .with("lookFor", vec!["oak_log"]);
        let result = Json::obj()
            .with("phase", "needs_assistance")
            .with("goal", "dragon")
            .with("next", hint);
        b.events.push("retreat_meal", s.millis - 1700, Json::obj());
        assert!(!resume_survey(
            c,
            &mut b.nav,
            &mut b.nav_task,
            &result,
            &b.events,
            &s,
            &w
        ));
        b.events.push("ate", s.millis, Json::obj());
        assert!(!resume_survey(
            c,
            &mut b.nav,
            &mut b.nav_task,
            &Json::Null,
            &b.events,
            &s,
            &w
        ));
        for (x, z) in [(-1, 0), (0, 1), (0, -1)] {
            w.set(s.feet().offset(x * 4, -1, z * 4), "lava");
        }
        assert!(!resume_survey(
            c,
            &mut b.nav,
            &mut b.nav_task,
            &result,
            &b.events,
            &s,
            &w
        ));
        assert!(c.awaiting && b.nav_task.is_none());
    }

    #[test]
    fn spider_gap_uses_the_closest_horizontal_threat_even_on_a_hidden_ledge() {
        let (_,mut s,_)=gap();
        let mob=|id,kind:&str,x|EntityInfo{id,kind:kind.into(),alive:true,hostile:true,
            pos:Vec3::new(x,72.,0.5),..Default::default()};
        s.entities.push(mob(1,"spider",14.7));
        assert!(pack_gap(&s));
        s.entities.push(mob(2,"spider",14.1));
        assert!(!pack_gap(&s));
        s.entities[1]=mob(2,"skeleton",21.5);
        assert!(!pack_gap(&s));
        s.entities[1]=mob(2,"zombie",16.5);
        assert!(pack_gap(&s));
    }

    #[test]
    fn healthy_runner_requires_recent_pursuit_and_an_eligible_meal() {
        for case in 0..5 {
            let (mut b,mut s,w)=gap();
            s.health=20.;
            s.food=13;
            b.campaign.as_mut().unwrap().melee_runner=Some((41,s.millis+2000));
            match case {
                0 => b.campaign.as_mut().unwrap().melee_runner=None,
                1 => s.food=15,
                2 => s.inventory[3]=Some(Item::new("chicken",1)),
                3 => s.players.push(("visitor".into(),String::new())),
                _ => b.campaign.as_mut().unwrap().awaiting=true,
            }
            b.retreat_meal(&s,&w);
            assert!(b.eating.is_none(),"{case}");
        }
    }

    #[test]
    fn unrelated_mission_cannot_receive_a_campaign_meal() {
        let (mut b, s, w) = gap();
        b.mission_start(
            &Json::obj().with("goal", "dragon").with("freshWorld", true),
            &s,
            &w,
        );
        assert!(b.mission.is_some());
        b.campaign.as_mut().unwrap().awaiting = true;
        assert!(b.retreat_meal(&s, &w).is_none());
        assert!(b.eating.is_none());
    }

    #[test]
    fn scout_eats_during_quiet_interval_and_yields_to_renewed_pressure() {
        let (mut b, mut s, w) = gap();
        let first = b.tick(&s, &w);
        assert_eq!(first.select, Some(3));
        s.millis += 50;
        s.selected = 3;
        s.pitch = -65.;
        assert!(b.tick(&s, &w).use_hold);
        s.millis += 50;
        s.entities.push(EntityInfo {
            id: 42,
            kind: "skeleton".into(),
            alive: true,
            hostile: true,
            pos: Vec3::new(9., 64., 0.5),
            height: 1.9,
            ..Default::default()
        });
        assert!(!b.tick(&s, &w).use_hold);
        assert!(b.campaign.as_ref().unwrap().evade.active());
    }

    #[test]
    fn no_food_swap_while_threatened_hurt_busy_or_already_regenerating() {
        for case in 0..7 {
            let (mut b, mut s, w) = gap();
            match case {
                0 | 1 => s.entities.push(EntityInfo {
                    id: 7,
                    alive: true,
                    hostile: true,
                    kind: if case == 0 { "zombie" } else { "stray" }.into(),
                    height: 1.9,
                    pos: Vec3::new(if case == 0 { 9. } else { 20. }, 64., 0.5),
                    ..Default::default()
                }),
                2 => s.hurt_time = 1,
                3 => s.food = 18,
                4 => s.millis = 14001,
                5 => b.pending_select = Some(1),
                _ => s.inventory[3] = Some(Item::new("chicken", 1)),
            }
            assert!(b.retreat_meal(&s, &w).is_none());
            assert!(
                b.eating.is_none() && b.pending_inventory.is_empty(),
                "case {case}"
            );
        }
    }

    #[test]
    fn conserve_pork_when_smaller_meal_fills_the_bar_and_confirm_receipt() {
        let (mut b, mut s, w) = gap();
        s.food = 15;
        s.inventory[13] = Some(Item::new("bread", 1));
        let swap = b.tick(&s, &w);
        assert!(matches!(
            swap.inventory.as_slice(),
            [InvOp::Swap { index: 13, .. }]
        ));
        assert!(!swap.use_hold && swap.select.is_none());
        s.food = 20;
        s.millis += 1700;
        b.tick(&s, &w);
        assert!(b.eating.is_none());
    }
}
