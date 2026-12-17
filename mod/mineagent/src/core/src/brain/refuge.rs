//! Stop an unarmed scout spending the entire food bar outrunning the
//! same walkers. Borrow exactly three blocks, then take them back in
//! reverse order. No path search, blind swings or off-column dismount.
use super::*;
use crate::{
    geom::{look_angles, yaw_of},
    snapshot::{Crosshair, EntityInfo},
};

#[derive(Default)]
pub(super) struct Refuge {
    contact: Option<(i32, BlockPos, u64, u64)>,
    run: Option<Tower>,
    retry: u64,
}
struct Tower {
    base: BlockPos,
    material: String,
    stock: u32,
    height: i32,
    started: u64,
    clicked: Option<u64>,
    last_hit: u64,
    quiet: Option<u64>,
    descending: bool,
    cutting: bool,
}

fn walker(s: &Snapshot, e: &EntityInfo) -> bool {
    s.automatic_threat(e)
        && matches!(e.short_kind(), "zombie" | "zombie_villager" | "husk")
        && (1.6..=2.1).contains(&e.height)
        && !e.fuse_lit
}

fn clear_ring(w: &dyn BlockView, f: BlockPos) -> bool {
    if f.y < 48 || f.y + 5 >= w.max_y() {
        return false;
    }
    for x in -1..=1 {
        for z in -1..=1 {
            let p = f.offset(x, 0, z);
            if !w.block(p.down()).is_some_and(|b| {
                b.full()
                    && b.standable()
                    && !b.falls
                    && !b.unsafe_floor
                    && !b.dangerous
                    && !b.avoid_break
                    && !b.climbable
                    && b.fluid == crate::blocks::Fluid::None
                    && (super::soil_or_rock(&b.id)
                        || b.id == "terracotta"
                        || b.id.ends_with("_terracotta"))
            }) {
                return false;
            }
            if (x != 0 || z != 0)
                && !(0..=4).all(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| b.is_air()))
            {
                return false;
            }
        }
    }
    true
}

fn hand(s: &Snapshot, attack: bool, wood: bool) -> Option<usize> {
    let tool = (0..36)
        .filter(|&i| {
            s.item(i).is_some_and(|it| {
                it.count > 0
                    && it.durability_left().is_some_and(|left| left > 8)
                    && (it.short().ends_with("_axe") && (wood || attack)
                        || attack && it.short().ends_with("_sword"))
            })
        })
        .max_by_key(|&i| inventory::attack_damage(s.item(i).unwrap().short()) as u32);
    tool.or_else(|| (0..9).find(|&i| s.item(i).is_none_or(|it| it.durability_left().is_none())))
}

fn select(s: &Snapshot, c: &mut Controls, slot: usize) -> bool {
    if slot == s.selected as usize {
        return true;
    }
    (c.select, c.inventory) = inventory::hold(s, slot, inventory::staging_slot(s));
    false
}

impl Refuge {
    pub(super) fn active(&self) -> bool {
        self.run.is_some()
    }
    fn tick(&mut self, s: &Snapshot, w: &dyn BlockView, retreating: bool) -> Option<Controls> {
        if self.run.is_none() {
            if s.tick < self.retry
                || s.food > 16
                || s.food == 0
                || s.health < 10.
                || s.count("shield") > 0
                || s.count("iron_chestplate") > 0
                || s.inventory
                    .iter()
                    .take(36)
                    .flatten()
                    .any(|it| it.count > 0 && inventory::food_value(&it.id).is_some())
            {
                self.contact = None;
                return None;
            }
            let prior = self
                .contact
                .filter(|&(_, _, _, last)| s.tick.saturating_sub(last) <= 35);
            let e = s
                .entities
                .iter()
                .filter(|e| walker(s, e) && e.pos.distance_sqr(s.pos) < 144.)
                .min_by_key(|e| {
                    (
                        Some(e.id) != prior.map(|p| p.0),
                        e.pos.distance_sqr(s.pos) as u32,
                    )
                })?;
            let Some((_, start, since, _)) = prior.filter(|p| p.0 == e.id) else {
                self.contact = retreating.then_some((e.id, s.feet(), s.tick, s.tick));
                return None;
            };
            self.contact = Some((e.id, start, since, s.tick));
            if s.tick.saturating_sub(since) < 160
                || horizontal_dist_sqr(start, s.feet()) < 36
                || !s.on_ground
                || !crate::combat::line_of_sight(w, s.eye(), e.eye())
                || !clear_ring(w, s.feet())
                || !(0..=5).all(|y| {
                    w.block(s.feet().offset(0, y, 0))
                        .is_some_and(|b| b.is_air())
                })
            {
                return None;
            }
            // Only materials recoverable by hand. Never spend a tool, table,
            // log, falling block or an irreplaceable portal component.
            let item = s
                .inventory
                .iter()
                .take(36)
                .flatten()
                .filter(|it| {
                    it.count >= 3 && (it.short() == "dirt" || it.short().ends_with("_planks"))
                })
                .min_by_key(|it| it.short() != "dirt")?;
            if s.entities
                .iter()
                .any(|e| e.alive && e.hostile && e.pos.sub(s.pos).horizontal_length() < 6.5)
                || hand(s, true, true).is_none()
            {
                return None;
            }
            self.run = Some(Tower {
                base: s.feet(),
                material: item.short().to_string(),
                stock: s.count(item.short()),
                height: 0,
                started: s.tick,
                clicked: None,
                last_hit: 0,
                quiet: None,
                descending: false,
                cutting: false,
            });
            self.contact = None;
        }
        let result = self.run.as_mut()?.tick(s, w);
        if result.is_none() {
            self.run = None;
            self.retry = s.tick + 400;
        }
        result
    }
}

impl Tower {
    fn tick(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Controls> {
        let elapsed = s.tick.saturating_sub(self.started);
        let f = self.base;
        let mut ctrl = Controls {
            active: true,
            sneak: true,
            ..Controls::idle()
        };
        let drift = f.bottom_center().sub(s.pos).horizontal();
        if elapsed > 1800
            || drift.horizontal_length() > 0.69
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !clear_ring(w, f)
            || s.entities.iter().any(|e| {
                e.alive
                    && e.hostile
                    && (!e.pos.is_finite()
                        || e.pos.distance_sqr(s.pos) < 24. * 24. && !walker(s, e))
            })
        {
            return None;
        }
        let mut h = 0;
        while h < 3
            && w.block(f.offset(0, h, 0))
                .is_some_and(|b| b.id == self.material && b.full() && b.standable())
        {
            h += 1;
        }
        if !(h..=5).all(|y| w.block(f.offset(0, y, 0)).is_some_and(|b| b.is_air())) {
            return None;
        }
        if h != self.height {
            if h == self.height + 1 && self.clicked.take().is_some() && !self.descending {
                self.height = h;
            } else if h == self.height - 1 && self.cutting {
                self.height = h;
                self.cutting = false;
            } else {
                return None;
            }
        }
        let top = f.offset(0, h, 0);
        let target = s
            .entities
            .iter()
            .filter(|e| walker(s, e) && e.pos.distance_sqr(s.pos) < 16. * 16.)
            .min_by(|a, b| {
                s.pos
                    .distance_sqr(a.pos)
                    .total_cmp(&s.pos.distance_sqr(b.pos))
            });
        if target.is_some() {
            self.quiet = None;
        }
        let clear =
            target.is_none() && s.tick.saturating_sub(*self.quiet.get_or_insert(s.tick)) >= 12;
        if h == 0 && (self.descending || clear) {
            return (self.descending
                && (s.count(&self.material) < self.stock || !s.on_ground)
                && self.quiet.is_some_and(|t| s.tick.saturating_sub(t) < 360))
            .then_some(ctrl);
        }
        if clear && s.on_ground {
            self.descending = true;
        }
        if s.inventory_pending {
            return Some(ctrl);
        }
        if !self.descending && h < 3 {
            if elapsed > 85
                || target.is_some_and(|e| {
                    e.pos.sub(s.pos).horizontal_length() < [4.9, 2.8, 1.15][h as usize]
                })
                || s.entities
                    .iter()
                    .any(|e| e.alive && e.aabb().intersects(&crate::geom::Aabb::block(top)))
            {
                return None;
            }
            ctrl.pitch = Some(90.);
            if s.on_ground {
                if s.feet() != top {
                    return None;
                }
                if drift.horizontal_length() > 0.15 || s.vel.horizontal_length() > 0.045 {
                    if drift.horizontal_length() > 0.15 {
                        ctrl.yaw = Some(yaw_of(drift));
                        ctrl.forward = 1.;
                    }
                    return Some(ctrl);
                }
                if s.count(&self.material) + h as u32 != self.stock {
                    return Some(ctrl);
                }
                let slot = (0..36).find(|&i| {
                    s.item(i)
                        .is_some_and(|it| it.short() == self.material && it.count >= 3 - h as u32)
                })?;
                if !select(s, &mut ctrl, slot) {
                    return Some(ctrl);
                }
                ctrl.jump = true;
            }
            ctrl.sneak = false;
            if !s.on_ground
                && s.pos.y >= top.y as f64 + 1.02
                && drift.horizontal_length() < 0.32
                && self.clicked.is_none_or(|t| s.tick.saturating_sub(t) > 4)
                && s.held()
                    .is_some_and(|it| it.short() == self.material && it.count > 0)
                && matches!(s.crosshair,Some(Crosshair::Block{pos,face:[0,1,0]}) if pos==top.down())
            {
                ctrl.use_click = true;
                self.clicked = Some(s.tick);
            }
            return Some(ctrl);
        }
        if !s.on_ground || s.feet() != top {
            return Some(ctrl);
        }
        if let Some(e) = target {
            if h < 3 {
                return None;
            }
            let aim = e.pos.add(Vec3::new(0., e.height - 0.05, 0.));
            let (yaw, pitch) = look_angles(s.eye(), aim);
            ctrl.yaw = Some(yaw);
            ctrl.pitch = Some(pitch);
            if !select(s, &mut ctrl, hand(s, true, true)?) {
                return Some(ctrl);
            }
            // Peek just far enough past the top edge to see a hugging
            // walker's head. Never step into the next horizontal cell.
            let outward = aim.sub(f.bottom_center()).horizontal();
            let length = outward.horizontal_length();
            if length > 0.6 && length < 2.5 {
                let correction = drift.add(outward.scale(0.31 / length));
                if correction.horizontal_length() > 0.08 {
                    ctrl.yaw = Some(yaw_of(correction));
                    ctrl.forward = 1.;
                    return Some(ctrl);
                }
            }
            if matches!(s.crosshair,Some(Crosshair::Entity{id}) if id==e.id)
                && e.hurt_time == 0
                && s.attack_strength >= 0.95
                && s.tick.saturating_sub(self.last_hit) >= 10
                && e.aabb().clamp(s.eye()).distance(s.eye()) <= s.entity_reach.min(3.)
            {
                ctrl.attack_click = true;
                self.last_hit = s.tick;
            }
        } else if clear {
            // Center and confirm the previous drop before cutting another.
            if drift.horizontal_length() > 0.12 || s.vel.horizontal_length() > 0.035 {
                if drift.horizontal_length() > 0.12 {
                    ctrl.yaw = Some(yaw_of(drift));
                    ctrl.forward = 1.;
                }
                return Some(ctrl);
            }
            ctrl.pitch = Some(90.);
            if s.count(&self.material) + (h as u32) < self.stock {
                return Some(ctrl);
            }
            if !select(
                s,
                &mut ctrl,
                hand(s, false, self.material.ends_with("_planks"))?,
            ) {
                return Some(ctrl);
            }
            if matches!(s.crosshair,Some(Crosshair::Block{pos,face:[0,1,0]}) if pos==top.down()) {
                ctrl.attack_hold = true;
                self.cutting = true;
            }
        }
        Some(ctrl)
    }
}

impl Brain {
    pub(in crate::brain) fn pillar_refuge(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
    ) -> Option<Controls> {
        let c = self.campaign.as_mut()?;
        let stage = c.stages.get(c.index)?;
        if stage.s("goal") != Some("credits")
            || stage.b("freshWorld") != Some(true)
            || ["allowBreak", "allowPlace", "autoShelter"]
                .iter()
                .any(|k| stage.b(k) == Some(false))
            || !self.combat.self_defense
            || self.combat.paused
            || self.combat.order.is_some()
            || self.combat.guard.is_some()
            || self.workshop.busy()
            || self.extra.paused
            || self.extra.busy()
            || self.jobs.running().is_some()
            || self.clear.is_some()
            || self.eating.is_some()
            || self
                .mission
                .as_ref()
                .is_some_and(|m| !c.awaiting || !m.can_pause_for_meal(s))
            || self.nav_task.is_some()
                && !(c.phase == "exploring" && matches!(self.nav_task, Some(NavTask::Goto)))
            || c.boat.active()
            || c.gravel.active()
            || c.speedcast.active()
            || c.reclaim.active()
            || !s.integrated
            || !s.in_world
            || s.creative
            || s.dead
            || s.screen_open
            || s.menu.is_some()
            || !matches!(s.dimension.as_str(), "minecraft:overworld" | "overworld")
            || !s.pos.is_finite()
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.gliding
            || s.vehicle.is_some()
            || s.vehicle_id.is_some()
            || s.using_item
            || s.sleeping_head.is_some()
            || s.entities
                .iter()
                .any(|e| e.is_player || e.short_kind() == "player")
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            c.refuge = Default::default();
            return None;
        }
        let active = c.refuge.active();
        let result = c.refuge.tick(s, w, c.evade.active());
        if result.is_some() {
            if !active {
                c.evade.stop();
                if self.nav_task.is_some() {
                    self.nav.stop();
                    self.nav_task = None;
                }
                c.last.set("interrupted", "walker_pursuit");
                c.phase = "pillar_refuge";
            }
            c.campaign_input = None;
            if let Some(run) = &c.refuge.run {
                c.last.set("refugeHeight", run.height);
                c.last.set(
                    "strategy",
                    if run.descending {
                        "recover_pillar"
                    } else if run.height == 3 {
                        "hold_pillar"
                    } else {
                        "raise_pillar"
                    },
                );
            }
        } else if active {
            c.phase = "replanning";
            c.next = s.millis;
            c.retry_evade = 0;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };
    fn chase() -> (Refuge, Snapshot, GridWorld) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.give(0, "acacia_planks", 3);
        sim.give(1, "wooden_pickaxe", 1);
        sim.give(2, "stick", 2);
        let mut s = sim.snapshot();
        s.integrated = true;
        s.entity_reach = 3.;
        s.food = 6;
        s.tick = 210;
        s.entities.push(EntityInfo {
            id: 3,
            kind: "minecraft:zombie".into(),
            pos: s.pos.add(Vec3::new(8., 0., 0.)),
            hostile: true,
            alive: true,
            height: 1.95,
            width: 0.6,
            ..Default::default()
        });
        let mut r = Refuge::default();
        r.contact = Some((3, s.feet().offset(9, 0, 0), 5, 209));
        (r, s, sim.world)
    }

    #[test]
    fn live_campaign_requires_prolonged_retreat_edit_consent_and_solo_scope() {
        for fault in [
            "ok",
            "new_contact",
            "multiplayer",
            "break",
            "place",
            "shelter",
            "explicit",
        ] {
            let (_, mut s, w) = chase();
            let mut b = Brain::new("qa", "session".into());
            let mut stage = Json::obj()
                .with("goal", "credits")
                .with("freshWorld", fault != "explicit");
            match fault {
                "break" => stage.set("allowBreak", false),
                "place" => stage.set("allowPlace", false),
                "shelter" => stage.set("autoShelter", false),
                _ => (),
            }
            let reply = b.call("agent.campaign_start", &stage, &s, &w);
            assert_eq!(reply.b("active"), Some(true), "{reply}");
            let c = b.campaign.as_mut().unwrap();
            c.evade.start(
                Goal::RunAway {
                    from: vec![s.entities[0].pos.block()],
                    distance: 16.,
                },
                NavSettings::default(),
            );
            if fault == "multiplayer" {
                s.integrated = false;
            }
            for tick in 0..=160 {
                s.tick = 210 + tick;
                s.pos.x = 0.5 - (tick as f64 * 0.05);
                s.entities[0].pos.x = s.pos.x + 8.;
                if tick == 155 && fault == "new_contact" {
                    s.entities[0].id = 10;
                }
                let input = b.pillar_refuge(&s, &w);
                assert_eq!(
                    input.is_some(),
                    fault == "ok" && tick == 160,
                    "{fault} {tick}"
                );
            }
            if fault == "ok" {
                let c = b.campaign.as_ref().unwrap();
                assert!(c.refuge.active() && !c.evade.active());
                assert_eq!(c.phase, "pillar_refuge");
            }
        }
    }

    #[test]
    fn repeated_ground_contact_needs_a_level_dry_crown_and_lead() {
        for fault in [
            "early",
            "stationary",
            "short",
            "near",
            "spider",
            "new",
            "ledge",
            "wet",
            "sand",
            "head",
            "ok",
        ] {
            let (mut r, mut s, mut w) = chase();
            let p = s.feet();
            match fault {
                "early" => r.contact = Some((3, p.offset(8, 0, 0), 200, 209)),
                "stationary" => r.contact = Some((3, p, 1, 209)),
                "short" => s.inventory[0] = Some(Item::new("oak_planks", 2)),
                "near" => s.entities[0].pos.x = 4.,
                "spider" => s.entities[0].kind = "spider".into(),
                "new" => s.entities[0].id = 12,
                "ledge" => w.set(p.offset(1, 0, -1), "stone"),
                "wet" => w.set(p.offset(0, 0, 1), "water"),
                "sand" => w.set(p.down(), "sand"),
                "head" => w.set(p.offset(0, 5, 0), "stone"),
                _ => w.set(p.down(), "orange_terracotta"),
            }
            let c = r.tick(&s, &w, true);
            assert_eq!(
                c.is_some_and(|c| c.jump && !c.use_click),
                fault == "ok",
                "{fault}"
            );
        }
    }
    fn build() -> (Refuge, Snapshot, GridWorld) {
        let (mut r, mut s, mut w) = chase();
        for n in 0..3 {
            let p = s.feet();
            assert!(r.tick(&s, &w, true).unwrap().jump);
            s.on_ground = false;
            s.pos.y += 1.12;
            s.tick += 5;
            s.crosshair = None;
            assert!(!r.tick(&s, &w, true).unwrap().use_click);
            s.crosshair = Some(Crosshair::Block {
                pos: p.down(),
                face: [0, 1, 0],
            });
            s.tick += 1;
            assert!(r.tick(&s, &w, true).unwrap().use_click);
            w.set(p, "acacia_planks");
            s.inventory[0] = (n < 2).then(|| Item::new("acacia_planks", 2 - n));
            s.on_ground = true;
            s.pos = p.up().bottom_center();
            s.tick += 5;
        }
        assert!(r.tick(&s, &w, false).unwrap().sneak);
        (r, s, w)
    }

    #[test]
    fn held_refuge_uses_confirmed_hit_then_recovers_every_borrowed_plank() {
        let (mut r, mut s, mut w) = build();
        s.pos.x += 0.31;
        s.eye_height = 1.27;
        s.entities[0].pos.x = 1.5;
        s.crosshair = Some(Crosshair::Entity { id: 4 });
        assert!(!r.tick(&s, &w, false).unwrap().attack_click);
        s.crosshair = Some(Crosshair::Entity { id: 3 });
        assert!(r.tick(&s, &w, false).unwrap().attack_click);
        assert!(!r.tick(&s, &w, false).unwrap().attack_click);
        s.pos.x -= 0.31;
        let z = s.entities.pop().unwrap();
        assert!(!r.tick(&s, &w, false).unwrap().attack_hold);
        s.tick += 15;
        s.crosshair = Some(Crosshair::Block {
            pos: s.feet().down(),
            face: [0, 1, 0],
        });
        assert!(r.tick(&s, &w, false).unwrap().attack_hold);
        s.entities.push(z);
        assert!(!r.tick(&s, &w, false).unwrap().attack_hold);
        s.entities.clear();
        r.tick(&s, &w, false);
        s.tick += 15;
        for n in 1..=3 {
            let p = s.feet().down();
            s.crosshair = Some(Crosshair::Block {
                pos: p,
                face: [0, 1, 0],
            });
            assert!(r.tick(&s, &w, false).unwrap().attack_hold);
            w.set(p, "air");
            s.pos = p.bottom_center();
            s.tick += 50;
            assert!(
                !r.tick(&s, &w, false).unwrap().attack_hold,
                "wait for pickup"
            );
            s.inventory[0] = Some(Item::new("acacia_planks", n));
        }
        assert!(r.tick(&s, &w, false).is_none());
        assert_eq!(s.count("acacia_planks"), 3);
        assert_eq!(s.item(1).unwrap().damage, 0);
        assert_eq!(s.feet().y, 64);
    }

    #[test]
    fn real_axe_wins_but_an_unverified_support_or_ranged_contact_aborts() {
        for danger in ["wet", "changed", "skeleton", "deadline"] {
            let (mut r, mut s, mut w) = build();
            s.inventory[5] = Some(Item::new("wooden_axe", 1));
            assert_eq!(r.tick(&s, &w, false).unwrap().select, Some(5));
            match danger {
                "wet" => w.set(s.feet().offset(1, -3, 0), "lava"),
                "changed" => w.set(s.feet().down(), "dirt"),
                "skeleton" => s.entities[0].kind = "skeleton".into(),
                _ => s.tick += 1801,
            }
            assert!(r.tick(&s, &w, false).is_none(), "{danger}");
            assert!(!r.active());
        }
    }
}
