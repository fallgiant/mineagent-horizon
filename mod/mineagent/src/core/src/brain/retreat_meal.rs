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

impl Brain {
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
            "retreat_meal",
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
