//! Minecraft combat profiles. Both modes issue ordinary Controls, keeping
//! inventory, reach, terrain and cooldown checks in the same controller.
pub(super) mod dragon_bow;
use super::*;
use crate::geom::{Aabb, approach_angle, wrap_degrees};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Legit,
    Insane,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Style {
    #[default]
    Auto,
    Sword,
    Axe,
    Shield,
    Mace,
    Cobweb,
    Fire,
    Crystal,
    Elytra,
    Bow,
    Crossbow,
    Trident,
}
use Style::*;

const CROSSBOW_CHARGE: u64 = 27;

impl Style {
    const ALL: [Self; 12] = [
        Auto, Sword, Axe, Shield, Mace, Cobweb, Fire, Crystal, Elytra, Bow, Crossbow, Trident,
    ];
    pub(super) fn name(self) -> &'static str {
        match self {
            Auto => "auto",
            Sword => "sword",
            Axe => "axe",
            Shield => "shield",
            Mace => "mace",
            Cobweb => "cobweb",
            Fire => "fire",
            Crystal => "crystal",
            Elytra => "elytra",
            Bow => "bow",
            Crossbow => "crossbow",
            Trident => "trident",
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Tactics {
    pub mode: Mode,
    pub style: Style,
    pub active: Style,
    pub action: &'static str,
    draw: Option<(Style, u64)>,
    next_place: u64,
    snare: Option<(BlockPos, u64)>,
    next_shot: u64,
    pub(super) order_deadline: Option<u64>,
    last_bolt: Option<(u64, f32)>,
    load_tick: Option<u64>,
    close_until: u64,
    pub(super) incoming_at: Option<u64>,
    wind_at: u64,
    wind_flight: Option<(u64, i32)>,
    wind_retry_until: u64,
    boost_at: u64,
    crystal: Option<(BlockPos, u64)>,
    pub uses: u64,
    pub releases: u64,
    meal: Option<Meal>,
    eat_at: u64,
    meals: u64,
    dodges: u64,
}

#[derive(Debug)]
struct Meal {
    item: String,
    initial_count: u32,
    started: u64,
}

impl Combat {
    /// Validate both fields before updating either. Settings persist across
    /// rounds, while queued uses and draw timers belong to one target only.
    pub fn configure(&mut self, mode: Option<&str>, style: Option<&str>) -> Result<Json, String> {
        let mode = match mode {
            None => self.tactics.mode,
            Some("legit") => Mode::Legit,
            Some("insane") => Mode::Insane,
            _ => return Err("mode must be legit or insane".into()),
        };
        let style = match style {
            None => self.tactics.style,
            Some(name) => Style::ALL
                .into_iter()
                .find(|v| v.name() == name)
                .ok_or_else(|| format!("style must be one of {}", Style::ALL.map(Style::name).join(", ")))?,
        };
        if (self.tactics.mode, self.tactics.style) != (mode, style) {
            self.tactics.mode = mode;
            self.tactics.style = style;
            self.tactics.reset();
            self.crit = Crit::None;
            self.weapons.reset();
        }
        Ok(self.status_json())
    }
}

fn usable(s: &Snapshot, name: &str) -> Option<usize> {
    (0..36).find(|&i| {
        s.item(i)
            .is_some_and(|v| v.count > 0 && v.short() == name && v.durability_left().is_none_or(|d| d > 2))
    })
}

fn select(s: &Snapshot, c: &mut Controls, i: usize) -> bool {
    if i == s.selected as usize {
        return true;
    }
    let (slot, ops) = inventory::hold(s, i, inventory::staging_slot(s));
    c.select = slot;
    c.inventory = ops;
    false
}

fn collidable(e: &EntityInfo) -> bool {
    e.alive
        && !matches!(
            e.short_kind(),
            "item" | "experience_orb" | "area_effect_cloud" | "arrow" | "spectral_arrow" | "wind_charge" | "firework_rocket" | "trident"
        )
}

// The native feed keeps only the head hostile. Adjacent network IDs
// alone are not enough to authorize a strike on a second hitbox.
pub(super) fn dragon_neck<'a>(s: &'a Snapshot, h: &EntityInfo) -> Option<&'a EntityInfo> {
    if h.is_player || !h.hostile || !h.alive || h.custom_named || h.tamed
        || h.short_kind() != "ender_dragon" || !(0.99..=1.01).contains(&h.width)
        || !(0.99..=1.01).contains(&h.height)
    { return None; }
    let n = s.entity(h.id.checked_add(1)?)?;
    (n.short_kind() == "ender_dragon" && !n.hostile && n.alive && !n.is_player && !n.custom_named && !n.tamed
        && (2.99..=3.01).contains(&n.width) && (2.99..=3.01).contains(&n.height)
        && (0.6..=1.4).contains(&h.pos.distance(n.pos))).then_some(n)
}

pub(super) fn clear_entity_ray(s: &Snapshot, id: i32, point: Vec3) -> bool {
    let ray = point.sub(s.eye());
    let distance = ray.length();
    let dir = ray.normalize();
    // The 1x1 dragon head overlaps the 3x3 neck. A normal click can
    // connect with either part of that same mob. Every other obstruction,
    // especially another player, must still veto the swing.
    let neck = s.entity(id).and_then(|h| dragon_neck(s,h)).map(|n|n.id);
    !s.entities.iter().any(|e| {
        e.id != id && Some(e.id) != neck && collidable(e) && e.aabb().ray_hit(s.eye(), dir).is_some_and(|d| d + 0.001 < distance)
    })
}

fn open(world: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
    let delta = to.sub(from);
    let steps = (delta.length() * 8.0).ceil().clamp(1.0, 512.0) as i32;
    (1..=steps).all(|i| {
        world
            .block(from.add(delta.scale(i as f64 / steps as f64)).block())
            .is_some_and(|b| b.passable())
    })
}

// Keep facing the archer while sweeping both sides of the player's
// footprint. A diagonal is preferable to running up the line of fire.
pub(super) fn archer_lane(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, c: &mut Controls, forward: f32) -> bool {
    let yaw = c.yaw.unwrap_or(s.yaw);
    let side = if (s.tick / 13) % 2 == 0 { 1. } else { -1. };
    for (f, l) in [(forward, side), (forward, -side), (forward, 0.), (0., side), (0., -side)] {
        let dir = view_vector(yaw, 0.).scale(f as f64).add(view_vector(yaw - 90., 0.).scale(l as f64)).normalize();
        let across = Vec3::new(-dir.z, 0., dir.x);
        if ![0.36, 0.78, 1.3].into_iter().all(|d| {
            let at = s.pos.add(dir.scale(d));
            [-0.30, 0., 0.30].into_iter().all(|a| {
                let p = at.add(across.scale(a)).block();
                w.block(p.down()).is_some_and(|b| b.standable() && !b.falls && !b.is_water())
                    && [p, p.up()].into_iter().all(|q| w.block(q).is_some_and(|b| {
                        b.passable() && !b.is_water() && !matches!(b.id.as_str(), "nether_portal" | "end_portal" | "cobweb")
                    }))
            })
        }) || s.entities.iter().any(|e| e.alive && e.id != t.id && (e.hostile || e.fuse_lit || e.is_player)
            && e.pos.distance_sqr(s.pos.add(dir.scale(1.3))) < if e.fuse_lit { 36. } else { 4. })
        {
            continue;
        }
        c.forward = f;
        c.strafe = l;
        c.sprint = f > 0. && !c.use_hold && s.food > 6;
        return true;
    }
    false
}

// Direct combat footwork has no A* segment to check for us. Inspect both
// feet at the projected edge and reject movement into void, fire or lava.
pub(super) fn safe_step(world: &dyn BlockView, s: &Snapshot, yaw: f32, forward: f32, strafe: f32) -> bool {
    if !s.on_ground || s.in_water || s.gliding {
        return true;
    }
    let dir = view_vector(yaw, 0.0)
        .scale(forward as f64)
        .add(view_vector(yaw - 90.0, 0.0).scale(strafe as f64))
        .normalize();
    let axis = Vec3::new(-dir.z, 0.0, dir.x);
    [-0.29, 0.29].into_iter().all(|side| {
        let p = s.pos.add(dir.scale(0.77)).add(axis.scale(side)).block();
        world.block(p).is_some_and(|b| b.passable())
            && world.block(p.up()).is_some_and(|b| b.passable())
            && (world.block(p.down()).is_some_and(|b| b.standable())
                || (world.block(p.down()).is_some_and(|b| b.passable()) && world.block(p.down().down()).is_some_and(|b| b.standable())))
    })
}

// Leave time to equip and look down before first melee contact. At the
// outer edge only commit against an approaching opponent.
fn wind_site(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, gap: f64) -> bool {
    let away = t.pos.sub(s.pos).horizontal().normalize();
    let retreat = t.vel.dot(away);
    if !(1.3..=4.75).contains(&gap)
        || retreat > 0.09
        || (gap > 4. && retreat >= -0.08)
        || (t.pos.y - s.pos.y).abs() > 1.
        || t.blocking
        || t.short_kind() == "creeper"
        || t.health.is_some_and(|hp| hp <= 4.)
        || !s.on_ground
        || s.in_water
        || s.in_lava
        || s.gliding
        || s.vehicle.is_some()
        || s.using_item
        || s.hurt_time > 0
        || s.vel.horizontal().length() > 0.35
        || !line_of_sight(w, s.eye(), t.eye())
        || !clear_entity_ray(s, t.id, t.eye())
    {
        return false;
    }
    // Allow for momentum and a player straddling a block boundary. Reject
    // unknown cells, ledges, fluids and partial ceilings around takeoff.
    (-1..=1).all(|x| {
        (-1..=1).all(|z| {
            let p = s.feet().offset(x, 0, z);
            w.block(p.down()).is_some_and(|b| b.full() && b.standable())
                && (0..=7).all(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| b.is_air()))
        })
    })
}

impl Tactics {
    pub fn reset(&mut self) {
        self.snare = None;
        self.close_until = 0;
        self.last_bolt = None;
        self.load_tick = None;
        self.incoming_at = None;
        self.draw = None;
        self.wind_flight = None;
        self.wind_retry_until = 0;
        self.crystal = None;
        self.meal = None;
        self.active = Auto;
        self.action = "idle";
    }
    pub fn status(&self, j: Json) -> Json {
        j.with("mode", if self.mode == Mode::Legit { "legit" } else { "insane" })
            .with("style", self.style.name())
            .with("activeStyle", self.active.name())
            .with("tactic", if self.action.is_empty() { "idle" } else { self.action })
            .with("styleOptions", Style::ALL.map(Style::name).to_vec())
            .with("foodConsumed", self.meals)
            .with("projectileResponses", self.dodges)
            .with("utilityClicks", self.uses)
            .with("rangedReleases", self.releases)
    }
    pub fn aim(&self, s: &Snapshot, c: &mut Controls, point: Vec3) -> bool {
        let (yaw, pitch) = look_angles(s.eye(), point);
        let (turn, tilt) = if self.mode == Mode::Legit { (34., 24.) } else { (180., 180.) };
        let y = approach_angle(s.yaw, yaw, turn);
        let p = approach_angle(s.pitch, pitch, tilt).clamp(-90., 90.);
        c.yaw = Some(y);
        c.pitch = Some(p);
        wrap_degrees(yaw - y).abs() < 0.1 && (pitch - p).abs() < 0.1
    }
    pub fn preferred(&self, s: &Snapshot, axe: bool) -> Option<usize> {
        if axe || self.style == Axe {
            return best_weapon_for(s, |id| id.ends_with("_axe"));
        }
        if self.style == Mace || (self.style == Auto && s.fall_distance > 1.5 && !s.gliding) {
            return usable(s, "mace");
        }
        if self.style == Trident {
            return usable(s, "trident");
        }
        if matches!(self.style, Sword | Shield) {
            return best_weapon_for(s, |id| id.ends_with("_sword"));
        }
        None
    }

    // Consider incoming projectiles, not just their shooter. A projectile that is
    // stationary or moving away must not freeze combat when it sticks in a wall.
    fn projectile(&mut self, s: &Snapshot, w: &dyn BlockView, shield: bool, contact: Option<&EntityInfo>) -> Option<Controls> {
        let body = Aabb::entity(s.pos, 0.92, 1.95);
        let (threat, eta) = s
            .entities
            .iter()
            .filter_map(|e| {
                if !matches!(
                    e.short_kind(),
                    "arrow" | "spectral_arrow" | "trident" | "small_fireball" | "fireball" | "wither_skull" | "shulker_bullet"
                ) || !e.alive
                {
                    return None;
                }
                let relative = e.vel.sub(s.vel);
                let speed = relative.length();
                if e.vel.length() < 0.1 || speed < 0.1 || e.pos.distance(s.pos) > 18. {
                    return None;
                }
                let eta = body.ray_hit(e.pos, relative.normalize())? / speed;
                if eta < 0.05 || eta > 8. || !line_of_sight(w, s.eye(), e.pos) {
                    return None;
                }
                Some((e, eta))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        c.use_hold = shield && !s.offhand_cooldown && s.offhand().is_some_and(|v| v.short() == "shield");
        // Shield checks use horizontal facing. Cover both incoming directions
        // when turning all the way toward the arrow would expose our flank.
        // If the threats oppose each other or our turn cannot cover both
        // this tick, retain the ordinary projectile response.
        let mut shared = false;
        if c.use_hold && let Some(mob) = contact
            && s.automatic_threat(mob) && !archer(mob)
            && mob.pos.distance_sqr(s.pos) <= 2.8 * 2.8 && line_of_sight(w, s.eye(), mob.eye())
        {
            let melee = mob.pos.sub(s.pos).horizontal().normalize();
            let incoming = threat.pos.sub(s.pos).horizontal().normalize();
            if (-0.75..0.35).contains(&melee.dot(incoming)) {
                self.aim(s, &mut c, s.eye().add(melee.add(incoming)));
                let facing = crate::geom::view_vector(c.yaw.unwrap_or(s.yaw), 0.);
                shared = facing.dot(melee) > 0.20 && facing.dot(incoming) > 0.20;
            }
        }
        if !shared {
            self.aim(s, &mut c, threat.pos);
        }
        let yaw = c.yaw.unwrap_or(s.yaw);
        (c.forward, c.strafe) = footwork::dodge(s, w, yaw, threat, eta);
        if !c.use_hold && c.strafe == 0. && c.forward == 0. {
            return None;
        }
        self.dodges += 1;
        if c.use_hold {
            self.active = Shield;
            self.action = "projectile_block";
            if matches!(threat.short_kind(), "arrow" | "spectral_arrow") {
                self.incoming_at = Some(s.tick.saturating_add(eta.ceil() as u64));
            }
        } else {
            self.action = "projectile_dodge";
        }
        Some(c)
    }

    pub fn meal_slot(s: &Snapshot) -> Option<usize> {
        (0..36)
            .filter_map(|idx| {
                let it = s.item(idx)?;
                if it.count == 0 {
                    return None;
                }
                let (nutrition, saturation) = inventory::food_value(&it.id)?;
                let priority = match it.short() {
                    "enchanted_golden_apple" if s.health <= 6. => 100,
                    "golden_apple" if s.health <= 12. => 90,
                    "enchanted_golden_apple" | "golden_apple" | "chicken" => return None,
                    _ if s.food >= 18 => return None,
                    _ => nutrition + saturation as u32,
                };
                Some((idx, priority))
            })
            .max_by_key(|(_, p)| *p)
            .map(|(idx, _)| idx)
    }

    // Recovery owns a bounded use window. An item count change is the only
    // success signal. A hotbar switch or a new close threat cancels the attempt.
    fn recover(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, gap: f64) -> Option<Controls> {
        if let Some(meal) = &self.meal {
            let consumed = s.count(&meal.item) < meal.initial_count;
            if consumed || s.tick.saturating_sub(meal.started) > 48 || s.held().is_none_or(|it| it.id != meal.item) {
                if consumed {
                    self.meals += 1
                }
                self.meal = None;
                self.eat_at = s.tick + if consumed { 80 } else { 20 };
                return None;
            }
        }
        // A player crossing the buffer need not waste the last bites of
        // an apple. Require actual item use, and keep the hard cutoff for
        // a fresh attempt, other hostiles and environmental hazards.
        let finishing = t.is_player && s.using_item && !s.blocking && self.meal.as_ref().is_some_and(|m|
            m.item.ends_with("golden_apple") && (24..=34).contains(&s.tick.saturating_sub(m.started)));
        // Open ground six blocks from a skeleton is not a safe eating
        // window. Reconsider the meal after breaking its line of sight.
        let exposed = !t.is_player && s.entities.iter().any(|e| {
            (archer(e) || (!e.is_player && e.short_kind() == "witch"))
                && e.alive && (e.id == t.id || e.hostile || e.targeting_me)
                && e.pos.distance_sqr(s.pos) <= 16. * 16. && line_of_sight(w, s.eye(), e.eye())
        });
        if s.tick < self.eat_at
            || exposed
            || s.gliding
            || s.in_lava
            || s.in_water
            || t.fuse_lit
            || (gap < 3.75 && !finishing)
            || s.entities.iter().any(|e| e.alive && e.hostile && e.id != t.id && e.pos.distance(s.pos) < 3.75)
        {
            if self.meal.take().is_some() {
                self.eat_at = s.tick + 20
            }
            return None;
        }
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        if self.meal.is_none() {
            if gap < 6. || (s.health > 12. && s.food > 6) || (s.using_item && !s.blocking) {
                return None;
            }
            let slot = Self::meal_slot(s)?;
            self.action = "prepare_food";
            // Release offhand use before asking the client to eat.
            if !select(s, &mut c, slot) || s.blocking {
                self.aim(s, &mut c, t.eye());
                return Some(c);
            }
            let item = s.item(slot)?.id.clone();
            self.meal = Some(Meal {
                initial_count: s.count(&item),
                item,
                started: s.tick,
            });
        }
        self.action = "recover";
        self.aim(s, &mut c, t.eye());
        if gap < 10. && safe_step(w, s, c.yaw.unwrap_or(s.yaw), -1., 0.) {
            c.forward = -1.
        }
        c.use_hold = true;
        Some(c)
    }

    // A ground route cannot steer a launch above the navigator's direct
    // chase height. Predict the horizontal miss at the first descending
    // reach window instead. Keep aim on the actual box for a close hit.
    fn wind_follow(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView) -> Option<Controls> {
        let (at, ground) = self.wind_flight?;
        let elapsed = s.tick.saturating_sub(at);
        if elapsed > 42 || (s.on_ground && elapsed > 4) || s.in_water || s.in_lava || s.gliding || self.style != Mace || !t.is_player {
            self.wind_flight = None;
            return None;
        }
        let Some(slot) = usable(s, "mace") else {
            self.wind_flight = None;
            return None;
        };
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        let held = select(s, &mut c, slot);
        if held && !s.on_ground && s.vel.y < -0.05 && s.fall_distance > 1.5 {
            let reach = if s.entity_reach > 0. { s.entity_reach } else { 3. };
            if hitbox_contact(&t.aabb(), s.eye(), reach, |p| {
                line_of_sight(w, s.eye(), p) && clear_entity_ray(s, t.id, p)
            })
            .is_some()
            {
                // Reuse the regular reach, alignment, cadence and swing checks.
                return None;
            }
        }
        self.active = Mace;
        self.action = "wind_intercept";
        self.aim(s, &mut c, t.eye());
        let yaw = c.yaw.unwrap_or(s.yaw);
        let mut height = s.pos.y - t.pos.y;
        let mut vy = s.vel.y;
        let mut ticks = 0;
        while ticks < 20 && (vy >= 0. || height > 2.2) {
            height += vy;
            vy = (vy - 0.08) * 0.98;
            ticks += 1;
        }
        let lead = (ticks as f64).clamp(1., 6.);
        let miss = t
            .pos
            .sub(s.pos)
            .horizontal()
            .add(t.vel.horizontal().scale(lead))
            .sub(s.vel.horizontal().scale(lead * 0.78));
        if miss.length() > 0.38 {
            let dir = miss.normalize();
            let front = view_vector(yaw, 0.);
            let left = view_vector(yaw - 90., 0.);
            let axis = |dot: f64| if dot.abs() > 0.38 { dot.signum() as f32 } else { 0. };
            let f = axis(dir.dot(front));
            let l = axis(dir.dot(left));
            let step = front.scale(f as f64).add(left.scale(l as f64)).normalize();
            // Never accelerate toward an unknown or hazardous landing lane.
            let safe = [0.6, 1.2, 1.8].into_iter().all(|d| {
                let p = s.pos.add(step.scale(d)).block();
                let p = BlockPos::new(p.x, ground, p.z);
                w.block(p.down()).is_some_and(|b| b.standable() && b.full())
                    && [p, p.up()].into_iter().all(|q| w.block(q).is_some_and(|b| b.is_air()))
            });
            if safe {
                c.forward = f;
                c.strafe = l;
                c.sprint = f > 0. && s.food > 6 && miss.length() > 1.65;
            }
        }
        Some(c)
    }

    pub fn webbed(&self) -> bool {
        self.snare.is_some()
    }

    // Only cut a web intersecting our own body, never a trap merely
    // obstructing the route. Prioritize a web covering the camera.
    fn snaring_web(s: &Snapshot, w: &dyn BlockView) -> Option<BlockPos> {
        let lo = s.pos.add(Vec3::new(-0.299, 0.001, -0.299)).block();
        let hi = s.pos.add(Vec3::new(0.299, 1.799, 0.299)).block();
        let eye = s.eye().block();
        if w.block(eye).is_some_and(|b| b.id == "cobweb") {
            return Some(eye);
        }
        for y in (lo.y..=hi.y).rev() {
            for x in lo.x..=hi.x {
                for z in lo.z..=hi.z {
                    let p = BlockPos::new(x, y, z);
                    if p != eye && w.block(p).is_some_and(|b| b.id == "cobweb") {
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    fn cut_web(&mut self, s: &Snapshot, w: &dyn BlockView, pos: BlockPos, t: &EntityInfo) -> Option<Controls> {
        let slot = best_weapon_for(s, |id| id.ends_with("_sword")).or_else(|| usable(s, "shears"))?;
        let exposed = crate::interact::exposed_hit(w, s.eye(), pos)?;
        let center = pos.center();
        // Face the opponent while cutting. Aiming straight down at the
        // block center can require a 180-degree turn to defend the next hit.
        let ahead = s.eye().add(t.pos.sub(s.pos).horizontal().normalize().scale(0.65));
        let hit = Vec3::new(ahead.x.clamp(center.x - 0.43, center.x + 0.43),
            center.y + 0.36, ahead.z.clamp(center.z - 0.43, center.z + 0.43));
        let hit = if exposed == center { hit } else { exposed };
        if !clear_entity_ray(s, -1, hit) || !crate::interact::reachable(s, pos) {
            return None;
        }
        let mut c = Controls { active: true, ..Default::default() };
        self.action = "cut_web";
        let aligned = self.aim(s, &mut c, hit);
        c.attack_hold = select(s, &mut c, slot) && aligned && !s.using_item
            && matches!(s.crosshair, Some(crate::snapshot::Crosshair::Block { pos: p, .. }) if p == pos);
        Some(c)
    }

    pub fn special(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, allow_aerial: bool, shield: bool, explicit: bool) -> Option<Controls> {
        self.action = "melee";
        self.active = Auto;
        let gap = s.pos.distance(t.pos);
        if self.wind_flight.is_some() {
            let follow = self.wind_follow(s, t, w);
            if self.wind_flight.is_some() {
                return follow;
            }
        }
        if self.style == Crystal && self.crystal.is_some() {
            // Stay behind cover while waiting for a server entity. Blind
            // pursuit through a pending position can hit our own crystal.
            if let Some(c) = self.crystal_followup(s, t, w) {
                return Some(c);
            }
            return Some(Controls {
                active: true,
                sneak: true,
                ..Default::default()
            });
        }
        if self.draw.is_none() && !s.gliding && gap.is_finite() {
            if let Some(c) = self.projectile(s, w, shield, (!explicit).then_some(t)) {
                self.meal = None;
                return Some(c);
            }
            if let Some(c) = self.recover(s, t, w, gap) {
                return Some(c);
            }
        }
        let web = (explicit && t.is_player && !s.gliding && !s.creative && !s.screen_open
            && !s.in_lava && !s.in_water && s.vehicle.is_none() && gap.is_finite() && self.draw.is_none())
            .then(|| Self::snaring_web(s, w)).flatten();
        if self.snare.map(|(p, _)| p) != web {
            self.snare = web.map(|p| (p, s.tick));
        }
        if let Some((pos, since)) = self.snare {
            // When a foot web leaves a clear strike, fight immediately.
            // Avoid a crit jump or a second placement while immobilized.
            let reach = if s.entity_reach > 0. { s.entity_reach } else { 3. };
            let eye = s.eye();
            if hitbox_contact(&t.aabb(), eye, reach, |p| open(w, eye, p) && clear_entity_ray(s, t.id, p)).is_some() {
                return None;
            }
            // A foot web leaves our upper body free. Track a rushing player
            // through the last few ticks instead of looking down just as the
            // sword comes into reach.
            let toward = t.pos.sub(s.pos).horizontal().normalize();
            let closing = -t.vel.dot(toward);
            if pos.y < eye.block().y && closing > 0.12 && gap < reach + 0.3 + closing * 4.
                && open(w, eye, t.eye()) && s.attack_strength >= 0.8 {
                return None;
            }
            // Return to normal combat periodically if the server refuses
            // block changes. A held input is never a break confirmation.
            if s.tick.saturating_sub(since) % 60 < 40 {
                return self.cut_web(s, w, pos, t);
            }
        }
        if t.fuse_lit || s.health <= 6.0 || !gap.is_finite() {
            self.draw = None;
            self.crystal = None;
            return None;
        }
        // Gliding is always opt-in per order. Only boost along clear flight paths.
        if allow_aerial
            && self.style == Elytra
            && s.item(38)
                .is_some_and(|i| i.short() == "elytra" && i.durability_left().is_none_or(|n| n > 8))
            && gap > 4.
        {
            let mut c = Controls {
                active: true,
                ..Default::default()
            };
            if !s.gliding && !s.on_ground && s.vel.y < -0.1 && s.fall_distance > 0.5 && s.tick % 2 == 0 {
                self.active = Elytra;
                self.action = "open_wings";
                c.jump = true;
                return Some(c);
            }
            if s.gliding {
                self.active = Elytra;
                let predicted = t.pos.add(t.vel.scale(3.)).add(Vec3::new(0., 1.2, 0.));
                let flight = predicted.sub(s.eye()).normalize();
                let clear = [0., -0.65, 0.5].iter().all(|dy| {
                    let p = s.eye().add(Vec3::new(0., *dy, 0.));
                    open(w, p, p.add(flight.scale(gap.min(8.))))
                });
                let aim = if clear {
                    predicted
                } else {
                    s.eye().add(flight.horizontal()).add(Vec3::new(0., 1.5, 0.))
                };
                let aligned = self.aim(s, &mut c, aim);
                self.action = if clear { "glide_intercept" } else { "pull_up" };
                if aligned && clear && gap > 18. && s.tick >= self.boost_at && s.vel.length() < 1.1 {
                    if let Some(i) = usable(s, "firework_rocket") {
                        if select(s, &mut c, i) {
                            c.use_click = true;
                            self.boost_at = s.tick + 40;
                            self.uses += 1;
                            self.action = "boost";
                        }
                    }
                }
                return Some(c);
            }
        }
        // A second charge can be more useful than waiting for a grounded
        // mace to recharge. Only retry against an unblocked player from a
        // fresh approach, never on low health or in the middle of a trade.
        let reentry = t.is_player && self.wind_retry_until > s.tick && gap >= 2.95
            && (s.attack_strength < 0.86 || s.held().is_some_and(|i| i.short() == "wind_charge"))
            && s.hurt_time == 0;
        if self.style == Mace
            && s.health + s.absorption >= if reentry { 11. } else { 14. }
            && s.tick >= self.wind_at
            && usable(s, "mace").is_some()
            && let Some(i) = usable(s, "wind_charge")
            && wind_site(s, t, w, gap)
        {
            let mut c = Controls {
                active: true,
                ..Default::default()
            };
            self.active = Mace;
            self.action = "wind_launch";
            // Straight down has no unique yaw. Preserve facing for the
            // follow-up and equip during the bounded pitch turn.
            let pitch = if self.mode == Mode::Legit { (s.pitch + 24.).min(90.) } else { 90. };
            c.yaw = Some(s.yaw);
            c.pitch = Some(pitch);
            // Carry forward momentum into the vertical blast against a
            // moving player. Stop the run-up before crossing the target.
            if t.is_player
                && gap > 2.6
                && view_vector(s.yaw, 0.).dot(t.pos.sub(s.pos).horizontal().normalize()) > 0.85
                && safe_step(w, s, s.yaw, 1., 0.)
            {
                c.forward = 1.;
                c.sprint = s.food > 6;
            }
            if select(s, &mut c, i) && pitch == 90. {
                c.use_click = true;
                self.uses += 1;
                self.wind_at = s.tick + if t.is_player { 36 } else { 80 };
                self.wind_retry_until = if t.is_player && !reentry { self.wind_at + 22 } else { 0 };
                // A charging opponent can land a sprint hit before a flat
                // launch lifts us. Jump into the blast to preserve momentum
                // only when there is extra headroom and a clear approach.
                c.jump = t.is_player && c.sprint && gap >= 2.9
                    && (8..=13).all(|dy| {
                        let p = s.feet().offset(0, dy, 0);
                        let q = s.pos.add(view_vector(s.yaw, 0.).scale(1.5)).block().offset(0, dy, 0);
                        [p, q].into_iter().all(|v| w.block(v).is_some_and(|b| b.is_air()))
                    });
                if t.is_player {
                    self.wind_flight = Some((s.tick, s.feet().y));
                }
            }
            return Some(c);
        }

        // Area-changing actions require a specific style. Auto never lights
        // fixtures, places webs or crystals, or consumes wind charges.
        if matches!(self.style, Crystal | Fire | Cobweb)
            && (self.style != Fire || s.health + s.absorption >= 12.)
            && s.tick >= self.next_place
            && (1.7..=5.5).contains(&gap)
        {
            if let Some(c) = self.place(s, t, w) {
                return Some(c);
            }
        }
        if self.style == Crystal && explicit && t.is_player
            && let Some(c) = self.cross_duel_ledge(s, t, w)
        {
            return Some(c);
        }
        let ammo = ["arrow", "spectral_arrow", "tipped_arrow"].iter().any(|id| s.count(id) > 0);
        let style = match self.style {
            Auto if ammo && gap >= 7.0 && usable(s, "bow").is_some() => Bow,
            Auto if ammo && gap >= 7.0 && usable(s, "crossbow").is_some() => Crossbow,
            Trident if usable(s, "trident").is_some() => Trident,
            Bow | Crossbow if ammo || self.draw.is_some() => self.style,
            _ => Auto,
        };
        // Landing and perched heads present a melee opportunity. The
        // sitting dragon deflects arrows even with a clear line of sight.
        let perch = !t.is_player && t.short_kind() == "ender_dragon" &&
            (matches!(s.dragon_phase, Some(5..=7 | 9)) ||
                (t.pos.horizontal_length() < 12. && t.pos.y < s.pos.y + 9.));
        // Repeatedly drawing while backing up at six blocks gives a
        // shield user unlimited time to block. Finish an existing shot,
        // then commit to closing for a melee exchange if equipped.
        let melee_backup = t.is_player && best_weapon_for(s, |id| id.ends_with("_sword") || id.ends_with("_axe")).is_some();
        if let Some((tick, hp)) = self.last_bolt
            && (s.tick.saturating_sub(tick) > 95 || t.hurt_time > 0 || t.health.is_some_and(|h| h < hp))
        {
            self.last_bolt = None;
        }
        // Damage feedback clears the missed-bolt probe, but says nothing
        // about time to contact. Leave enough time to equip and recharge
        // the sword if a rush starts partway through a long draw.
        if melee_backup && style == Crossbow {
            let elapsed = self.draw.filter(|(kind, _)| *kind == Crossbow)
                .map_or(0, |(_, start)| s.tick.saturating_sub(start));
            let remaining = CROSSBOW_CHARGE.saturating_sub(elapsed);
            let closing = -t.vel.dot(t.pos.sub(s.pos).horizontal().normalize());
            if remaining > 4 && closing > 0.1 && gap < 12.
                && gap - closing * (remaining + 8) as f64 <= 3.5
            {
                self.close_until = s.tick + 40;
                self.draw = None;
                // Switching directly to the melee slot cancels use.
                return None;
            }
        }
        let commit_range = if style == Crossbow { 10.5 } else { 9. };
        let close = melee_backup && self.draw.is_none() && matches!(style, Bow | Crossbow)
            && (gap < 5.5 || (gap < 9. && t.blocking)
                || (gap < commit_range && s.tick < self.close_until));
        let max_range = if !t.is_player && t.short_kind() == "ender_dragon" && style == Bow { 48. } else { 32. };
        let loaded = style == Crossbow && self.draw.is_some_and(|(kind, start)| kind == Crossbow && s.tick.saturating_sub(start) >= CROSSBOW_CHARGE);
        let minimum = if loaded && t.is_player { 2. } else { 4. };
        if !perch && !close && matches!(style, Trident | Bow | Crossbow) && (minimum..=max_range).contains(&gap) && s.tick >= self.next_shot && !s.in_lava {
            if let Some(c) = self.ranged(s, t, w, style, gap) {
                return Some(c);
            }
        }
        // A ranged player who has committed to closing also needs to
        // be able to step off high ground, not orbit the upper edge.
        if explicit && melee_backup && matches!(self.style, Bow | Crossbow) && self.draw.is_none()
            && let Some(c) = self.cross_duel_ledge(s, t, w)
        {
            return Some(c);
        }
        if self.draw.take().is_some() {
            // Changing slots cancels item use if a bystander moves into the line.
            let mut c = Controls {
                active: true,
                ..Default::default()
            };
            c.select = Some((s.selected + 1) % 9);
            self.action = "cancel_draw";
            return Some(c);
        }
        None
    }

    fn ranged(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, style: Style, gap: f64) -> Option<Controls> {
        let slot = usable(s, style.name())?;
        // A melee hunt may auto-switch to archery before the dedicated
        // fortress volley starts. Recheck through release so a moving
        // blaze cannot invalidate the landing lane mid-draw.
        if self.style == Auto && s.integrated && !t.is_player && t.short_kind() == "blaze"
            && s.dimension.trim_start_matches("minecraft:") == "the_nether"
            && !crate::endgame::blaze_recoil_clear(s, w, t)
        {
            return None;
        }
        let (aim,charge) = if style == Bow && !t.is_player && t.short_kind() == "ender_dragon" {
            // A second draw in a two-second flyby otherwise ends with an
            // undercharged arrow when the order expires. Leave one input
            // frame to cancel a held draw if tracking or the lane changes.
            if self.order_deadline.is_some_and(|end|
                end.saturating_sub(s.millis) < if self.draw.is_some() {100} else {1200})
            { return None; }
            (dragon_bow::aim(s,t,w)?,21)
        } else {
            let (speed, charge) = match style {
                Crossbow => (3.15, CROSSBOW_CHARGE),
                Trident => (2.5, 12),
                _ => (3., if self.mode == Mode::Insane && gap < 12. { 18 } else { 21 }),
            };
            // At short range a single interpolation tick and the shooter's
            // own strafe are a large fraction of a moving player's hitbox.
            let duel = style == Bow && t.is_player && gap <= 12.;
            let speed = if duel && charge == 18 { 2.61 } else { speed };
            let relative = if duel { t.vel.sub(s.vel.horizontal()) } else { t.vel };
            let origin = if duel {
                t.aabb().center().add(t.vel.horizontal().scale(1.25))
            } else {
                t.aabb().center()
            };
            let mut flight = gap / speed;
            for _ in 0..3 {
                flight = s.eye().distance(origin.add(relative.scale(flight))) / speed
            }
            let aim = origin.add(relative.scale(flight)).add(Vec3::new(0., 0.025 * flight * flight, 0.));
            if !open(w, s.eye(), aim) || !clear_entity_ray(s, t.id, aim) || !clear_entity_ray(s, t.id, t.aabb().center()) {
                return None;
            }
            (aim,charge)
        };
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        self.active = style;
        self.action = "draw";
        let aligned = self.aim(s, &mut c, aim);
        if !select(s, &mut c, slot) {
            self.draw = None;
            return Some(c);
        }
        if !aligned && self.draw.is_none() {
            return Some(c);
        }
        if self.draw.is_none() {
            self.load_tick = None;
        }
        let (kind, start) = *self.draw.get_or_insert((style, s.tick));
        if kind != style {
            self.draw = None;
            return None;
        }
        let elapsed = s.tick.saturating_sub(start);
        if elapsed < charge || (!aligned && style != Crossbow) {
            c.use_hold = true;
            if gap < 7. && safe_step(w, s, c.yaw.unwrap(), -1., 0.) {
                c.forward = -1.
            }
        } else if style == Crossbow && self.load_tick.is_none() {
            // Even when ticks were skipped, release use for a full input
            // frame before trying to fire. Never hold use during tracking
            // after loading, since that can fire an unaimed bolt.
            self.load_tick = Some(s.tick);
            self.action = "load_crossbow";
        } else if style == Crossbow && (!aligned || self.load_tick == Some(s.tick)) {
            self.action = "align_crossbow";
        } else if style == Crossbow && t.is_player && t.blocking && self.last_bolt.is_some()
            && (3.8..=14.).contains(&gap) && self.load_tick.is_some_and(|at| s.tick.saturating_sub(at) < 19) && s.health > 6.
        {
            // The previous shot produced no observed damage. A loaded
            // crossbow allows unrestricted movement. Approach while the
            // guard is up, firing when it drops or the short window ends.
            self.action = "loaded_approach";
        } else {
            c.use_click = style == Crossbow;
            self.action = "release";
            self.draw = None;
            self.releases += 1;
            self.next_shot = s.tick + 5;
            if style == Crossbow && t.is_player {
                self.last_bolt = t.health.map(|hp| (s.tick, hp));
            }
            if t.is_player && (style == Crossbow || (style == Bow && (gap < 8. || t.blocking))) {
                self.close_until = s.tick + 50;
            }
        }
        Some(c)
    }

    fn place(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView) -> Option<Controls> {
        let item = match self.style {
            Cobweb => "cobweb",
            Fire => "flint_and_steel",
            Crystal => "end_crystal",
            _ => return None,
        };
        let slot = usable(s, item)?;
        // Switching away from a charged sword throws away the first hit.
        // In player fights fit the swap into the start of melee recovery,
        // leaving time to draw the sword again before the next exchange.
        if matches!(self.style, Cobweb | Fire) && t.is_player && s.attack_strength > 0.42
            && s.held().is_some_and(|it| inventory::is_weapon(&it.id)) {
            return None;
        }
        // A trap already holding the target should not spend another stack.
        if w.block(t.pos.block())
            .is_some_and(|b| matches!((self.style, b.id.as_str()), (Cobweb, "cobweb") | (Fire, "fire" | "soul_fire")))
        {
            return None;
        }
        let cell = t.pos.add(t.vel.horizontal().scale(2.)).block();
        let step = s.pos.sub(t.pos).horizontal();
        let (dx, dz) = if step.x.abs() > step.z.abs() {
            (step.x.signum() as i32, 0)
        } else {
            (0, step.z.signum() as i32)
        };
        let cells = [cell, cell.offset(dx, 0, dz), cell.offset(-dz, 0, dx), cell.offset(dz, 0, -dx)];
        // Knockback can move the projected cell out of reach while the
        // current cell is screened by the player. Cover their return lane.
        let return_lane = (self.style == Cobweb && t.is_player)
            .then(|| t.pos.block().offset(dx, 0, dz));
        // A moving target can occupy the inner cell while its outer
        // shoulders are beyond follow-up reach. Check the near corners too.
        let corners = [cell.offset(dx-dz, 0, dz+dx), cell.offset(dx+dz, 0, dz-dx)];
        let extra = corners.into_iter().take(if self.style == Crystal { 2 } else { 0 });
        for p in cells.into_iter().chain(return_lane).chain(extra) {
            let pos = p.bottom_center();
            if pos.distance(s.pos) < 1.45
                || pos.distance(s.eye()) > if s.block_reach > 0. { s.block_reach.min(4.5) } else { 4.5 }
                || !w.block(p).is_some_and(|b| b.is_air())
                || !w.block(p.down()).is_some_and(|b| b.full() && b.standable())
                || !open(w, s.eye(), pos.add(Vec3::new(0., 0.01, 0.)))
                || !clear_entity_ray(s, -1, pos)
            {
                continue;
            }
            if self.style == Crystal
                && (!w.block(p.down()).is_some_and(|b| matches!(b.id.as_str(), "obsidian" | "bedrock"))
                    || !w.block(p.up()).is_some_and(|b| b.is_air())
                    || !crystal_safe(s, t, w, pos)
                    || hitbox_contact(&Aabb::entity(pos, 2., 2.), s.eye(),
                        if s.entity_reach > 0. { s.entity_reach.min(3.) } else { 3. },
                        |q| open(w, s.eye(), q) && clear_entity_ray(s, -1, q)).is_none()
                    || s.entities
                        .iter()
                        .any(|e| e.alive && (e.aabb().intersects(&Aabb::block(p)) || e.aabb().intersects(&Aabb::block(p.up())))))
            {
                continue;
            }
            if self.style == Fire && !fire_safe(s, t, w, p) {
                continue;
            }
            if s.entities.iter().any(|e| e.id != t.id && collidable(e) && e.pos.distance(pos) < 2.) {
                continue;
            }
            let mut c = Controls {
                active: true,
                ..Default::default()
            };
            self.active = self.style;
            self.action = "aim_placement";
            let aligned = self.aim(s, &mut c, pos);
            if !aligned && self.style != Cobweb {
                return Some(c);
            }
            if select(s, &mut c, slot) && aligned {
                c.use_click = true;
                self.uses += 1;
                self.action = "place";
                self.next_place = s.tick + if self.mode == Mode::Insane { 24 } else { 46 };
                if self.style == Crystal {
                    // Reduce the exposed body above the protective lip
                    // before the entity arrives, and hold cover through use.
                    c.sneak = true;
                    self.crystal = Some((p, s.tick))
                }
            }
            return Some(c);
        }
        None
    }

    // Ordinary flat footwork deliberately rejects steps and drops. After
    // the crystal clears, cross a *single* validated rise or descent instead
    // of repeatedly strafing parallel to the lip out of melee range.
    fn cross_duel_ledge(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView) -> Option<Controls> {
        let gap = t.pos.sub(s.pos).horizontal();
        if !s.on_ground
            || s.in_water
            || s.in_lava
            || s.gliding
            || s.vehicle.is_some()
            || s.using_item
            || s.vel.horizontal_length() > 0.37
            || !(3.4..10.).contains(&gap.length())
            || (s.pos.y - t.pos.y).abs() > 1.6
            || !open(w, s.eye(), t.eye())
            || !clear_entity_ray(s, t.id, t.eye())
            || s.entities
                .iter()
                .any(|e| e.alive && e.short_kind() == "end_crystal" && e.pos.distance(s.pos) < 7.)
        {
            return None;
        }
        let dir = gap.normalize();
        let across = Vec3::new(-dir.z, 0., dir.x);
        let mut change = 0;
        let mut seen = [BlockPos::default(); 24];
        let mut used = 0;
        for distance in [0., 0.4, 0.8, 1.2, 1.6, 2., 2.4, 2.8] {
            for offset in [-0.31, 0., 0.31] {
                let p = s.pos.add(dir.scale(distance)).add(across.scale(offset)).block();
                if seen[..used].contains(&p) {
                    continue;
                }
                seen[used] = p;
                used += 1;
                let solid = |p| w.block(p).is_some_and(|b| b.standable() && b.full() && !b.falls);
                let dy = if solid(p) {
                    1
                } else if solid(p.down()) {
                    0
                } else if solid(p.down().down()) {
                    -1
                } else {
                    return None;
                };
                if !(dy..=3).all(|y| w.block(p.offset(0, y, 0)).is_some_and(|b| b.is_air())) {
                    return None;
                }
                if dy != 0 {
                    if (distance == 0. && dy > 0) || (change == 0 && distance > 1.6) || (change != 0 && change != dy) {
                        return None;
                    }
                    change = dy;
                } else if distance >= 2. && change != 0 {
                    return None;
                }
            }
        }
        if change == 0 {
            return None;
        }
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        if !self.aim(s, &mut c, t.eye()) {
            return None;
        }
        if let Some(slot) = best_weapon_for(s, |id| id.ends_with("_sword")) {
            select(s, &mut c, slot);
        }
        c.forward = 1.;
        c.jump = change > 0;
        self.active = self.style;
        self.action = if c.jump { "climb_ledge" } else { "descend_ledge" };
        Some(c)
    }

    fn crystal_followup(&mut self, s: &Snapshot, t: &EntityInfo, w: &dyn BlockView) -> Option<Controls> {
        let (p, start) = self.crystal?;
        self.active = Crystal;
        self.action = "wait_crystal";
        if s.tick.saturating_sub(start) > 16 || !crystal_safe(s, t, w, p.bottom_center()) {
            self.action = "crystal_uncertain";
            return None;
        }
        let crystal = s
            .entities
            .iter()
            .find(|e| e.short_kind() == "end_crystal" && e.alive && e.pos.distance(p.bottom_center()) < 0.7)?;
        let point = hitbox_contact(
            &crystal.aabb(),
            s.eye(),
            if s.entity_reach > 0. { s.entity_reach.min(3.) } else { 3. },
            |q| open(w, s.eye(), q) && clear_entity_ray(s, crystal.id, q),
        )?;
        let mut c = Controls {
            active: true,
            ..Default::default()
        };
        self.active = Crystal;
        self.action = "crystal_followup";
        c.sneak = true;
        if self.aim(s, &mut c, point) {
            c.attack_click = true;
            self.crystal = None
        }
        Some(c)
    }
}

// Only consider a protected position behind a one-block obsidian lip.
// An exposed flat arena is never accepted for this style.
fn crystal_safe(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, p: Vec3) -> bool {
    let armor: u32 = (36..40)
        .filter_map(|i| s.item(i))
        .filter(|it| it.count > 0 && it.durability_left().is_none_or(|n| n > 8))
        .map(|i| inventory::armor_points(&i.id))
        .sum();
    if armor < 18
        || !s.offhand().is_some_and(|i| i.short() == "totem_of_undying")
        || s.health + s.absorption < 16.
        || t.pos.distance(p) > 3.5
        || p.y < s.pos.y + 0.9
        || s.pos.distance(p) < 2.5
        || s.entities
            .iter()
            .any(|e| e.id != t.id && (e.is_player || e.tamed || e.custom_named) && e.pos.distance(p) < 12.)
    {
        return false;
    }
    let low = s.pos.add(Vec3::new(0., 0.35, 0.));
    let dir = p.sub(low);
    (1..12).any(|n| {
        w.block(low.add(dir.scale(n as f64 / 12.)).block())
            .is_some_and(|b| matches!(b.id.as_str(), "obsidian" | "bedrock"))
    })
}

fn fire_safe(s: &Snapshot, t: &EntityInfo, w: &dyn BlockView, p: BlockPos) -> bool {
    if s.in_water || t.pos.distance(p.bottom_center()) > 1.75 || s.pos.distance(p.bottom_center()) < 2. {
        return false;
    }
    for x in -2..=2 {
        for z in -2..=2 {
            for y in -1..=2 {
                if !w.block(p.offset(x, y, z)).is_some_and(|b| {
                    b.is_air()
                        || matches!(
                            b.id.as_str(),
                            "stone"
                                | "cobblestone"
                                | "deepslate"
                                | "stone_bricks"
                                | "obsidian"
                                | "bedrock"
                                | "sand"
                                | "dirt"
                                | "gravel"
                                | "glass"
                        )
                }) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};

    struct TrustAlice;
    impl Trust for TrustAlice {
        fn trusted_player(&self, key: &str) -> bool {
            key == "alice-uuid"
        }
    }
    fn setup(gap: f64) -> (Sim, Combat) {
        let mut sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        sim.entities.push(EntityInfo {
            id: 1,
            kind: "minecraft:zombie".into(),
            uuid: "test-target".into(),
            health: Some(20.),
            pos: Vec3::new(0.5, 64., gap + 0.5),
            height: 1.95,
            width: 0.6,
            alive: true,
            ..Default::default()
        });
        let mut b = Combat::default();
        b.start(CombatOrder {
            request_id: None,
            target: TargetSpec::Entity("test-target".into()),
            continuous: false,
            started_ms: 0,
            deadline_ms: None,
            rounds: 0,
            kills: 0,
            allow_aerial: true,
        });
        (sim, b)
    }

    fn step(b: &mut Combat, sim: &Sim) -> Controls {
        b.tick(&sim.snapshot(), &sim.world, &TrustAlice).unwrap_or_default()
    }

    #[test]
    fn automatic_blaze_archery_cancels_if_knockback_would_cross_lava() {
        for style in [Bow, Crossbow] {
            let (mut sim, mut b) = setup(9.);
            sim.entities[0].kind = "minecraft:blaze".into();
            sim.give(0, style.name(), 1);
            sim.give(1, "arrow", 12);
            let mut s = sim.snapshot();
            s.integrated = true;
            s.dimension = "minecraft:the_nether".into();
            let t = &s.entities[0];
            let shot = b.tactics.special(&s, t, &sim.world, false, false, true).unwrap();
            assert!(shot.use_hold);
            assert_eq!(b.tactics.draw.unwrap().0, style);
            sim.world.set(BlockPos::new(0, 63, 13), "lava");
            s.tick += 1;
            s.using_item = true;
            let cancel = b.tactics.special(&s, t, &sim.world, false, false, true).unwrap();
            assert_eq!(cancel.select, Some(1));
            assert!(!cancel.use_hold && !cancel.use_click);
            assert!(b.tactics.draw.is_none());
            s.using_item = false;
            assert!(b.tactics.special(&s, t, &sim.world, false, false, true).is_none());
            // Explicit orders remain available even when a drop would be lost.
            b.tactics.style = style;
            assert!(b.tactics.special(&s, t, &sim.world, false, false, true).is_some());
        }
    }

    #[test]
    fn cuts_only_confirmed_snare_then_closes_and_hits_in_both_modes() {
        for mode in ["legit", "insane"] {
            for pos in [BlockPos::new(0, 64, 0), BlockPos::new(0, 65, 0), BlockPos::new(1, 64, 0)] {
                let (mut sim, mut b) = setup(3.8);
                sim.entities[0].is_player = true;
                sim.pos.x = 0.77;
                sim.world.set(pos, "cobweb");
                sim.give(1, "diamond_sword", 1);
                sim.give(0, "cobweb", 4);
                b.configure(Some(mode), Some("cobweb")).unwrap();
                for _ in 0..12 {
                    let c = step(&mut b, &sim);
                    assert_eq!(b.state, "cut_web");
                    assert!(!c.attack_click && !c.use_click);
                    if c.attack_hold {
                        assert_eq!(sim.selected, 1);
                        // A stale pick must release the button even if the
                        // same web is still visible in the block view.
                        let mut stale = sim.snapshot();
                        stale.crosshair = None;
                        assert!(!b.tick(&stale, &sim.world, &TrustAlice).unwrap().attack_hold);
                        for _ in 0..6 {
                            sim.tick += 1;
                            assert!(step(&mut b, &sim).attack_hold);
                        }
                        sim.apply(&c);
                        break;
                    }
                    sim.apply(&c);
                }
                assert_eq!(sim.broken, 1);
                sim.inventory[0] = None;
                for _ in 0..35 {
                    let c = step(&mut b, &sim);
                    assert!(!c.attack_hold);
                    sim.apply(&c);
                    if !sim.attacks.is_empty() { break; }
                }
                assert_eq!(sim.attacks.first().and_then(|a| a.1), Some(1));
            }
        }
    }

    #[test]
    fn takes_clear_hit_from_foot_web_and_does_not_mine_for_mob_orders() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(2.5);
            sim.entities[0].is_player = true;
            sim.give(0, "diamond_sword", 1);
            sim.world.set(BlockPos::new(0, 64, 0), "cobweb");
            b.configure(Some(mode), Some("sword")).unwrap();
            let equip = step(&mut b, &sim);
            assert!(!equip.attack_hold && !equip.jump);
            sim.apply(&equip);
            let c = step(&mut b, &sim);
            assert!(c.attack_click && !c.jump && !c.attack_hold, "{mode} {} {:?}", b.state, c);
            sim.entities[0].is_player = false;
            sim.entities[0].pos.z += 2.;
            let c = step(&mut b, &sim);
            assert!(!c.attack_hold && !b.tactics.webbed());
        }
    }

    #[test]
    fn profile_update_is_atomic_and_persists_across_rounds() {
        let (_, mut b) = setup(2.);
        assert_eq!(b.status_json().s("mode"), Some("legit"));
        assert!(b.configure(Some("insane"), Some("typo")).is_err());
        assert_eq!(b.status_json().s("mode"), Some("legit"));
        b.configure(Some("insane"), Some("axe")).unwrap();
        assert!(b.configure(Some("invalid"), Some("auto")).is_err());
        b.stop_all("agent_stopped");
        assert_eq!(b.status_json().s("mode"), Some("insane"));
        assert_eq!(b.status_json().s("style"), Some("axe"));
    }

    #[test]
    fn mob_lock_tracks_immediately_in_either_player_profile() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(2.);
            sim.entities[0].hostile = true;
            sim.yaw = 175.;
            b.configure(Some(mode), None).unwrap();
            let c = step(&mut b, &sim);
            assert!(c.yaw.unwrap().abs()<0.1);
        }
    }

    #[test]
    fn legit_turns_before_attacking_and_insane_tracks_immediately() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(2.);
            sim.yaw = 175.;
            sim.entities[0].is_player = true;
            sim.entities[0].kind = "minecraft:player".into();
            b.configure(Some(mode), None).unwrap();
            let c = step(&mut b, &sim);
            let turn = (c.yaw.unwrap() - sim.yaw).abs();
            if mode == "legit" {
                assert_eq!(turn, 34.);
                assert!(!c.attack_click && !c.jump);
            } else {
                assert!(turn > 170.);
            }
        }
    }

    #[test]
    fn explicit_styles_choose_requested_tool_with_fallback() {
        for mode in ["legit", "insane"] {
            for (style, index) in [("sword", 1), ("axe", 2), ("mace", 3), ("trident", 4)] {
                let (mut sim, mut b) = setup(2.5);
                sim.give(1, "netherite_sword", 1);
                sim.give(2, "iron_axe", 1);
                sim.give(3, "mace", 1);
                sim.give(4, "trident", 1);
                b.configure(Some(mode), Some(style)).unwrap();
                let c = step(&mut b, &sim);
                assert_eq!(c.select, Some(index), "{style}");
                sim.inventory[index as usize] = None;
                assert_ne!(step(&mut b, &sim).select, Some(index));
            }
        }
    }

    #[test]
    fn automatic_witch_defense_escapes_the_high_bank_without_shield_or_digging() {
        let (mut sim, mut b) = setup(2.5);
        b.stop_all("automatic");
        sim.entities[0].kind = "minecraft:witch".into();
        sim.entities[0].hostile = true;
        sim.entities[0].pos.y = 61.;
        sim.give(0, "iron_sword", 1);
        sim.give(40, "shield", 1);
        // The player stands above a steep drop with a clear throw lane.
        for z in 1..=5 {
            for x in -3..=3 {
                for y in 61..=63 {
                    sim.world.set(BlockPos::new(x, y, z), "air");
                }
            }
        }
        let mut s = sim.snapshot();
        s.attacker = Some(1);
        let c = b.tick(&s, &sim.world, &TrustAlice).unwrap();
        assert_eq!(b.state, "evading_witch");
        assert!(b.nav.active());
        assert_eq!(b.nav.status().get("goal").unwrap().s("type"), Some("run_away"));
        assert_eq!(b.nav.status().b("allowBreak"), Some(false));
        assert_eq!(b.nav.status().b("allowPlace"), Some(false));
        assert!(!c.use_hold && !c.attack_hold && !c.attack_click && !c.use_click);
        assert!(c.forward != 0. || c.strafe != 0. || c.yaw.is_some());
    }

    #[test]
    fn lost_witch_does_not_restart_pursuit_or_disable_order_expiry() {
        let (mut sim, mut b) = setup(7.);
        sim.entities[0].kind = "minecraft:witch".into();
        sim.health = 8.;
        step(&mut b, &sim);
        assert_eq!(b.state, "evading_witch");
        sim.entities.clear();
        for tick in [1, 30, 300] {
            sim.tick = tick;
            step(&mut b, &sim);
            assert_eq!(b.state, "lost_witch");
            assert!(!b.nav.active());
        }
        sim.tick = 601;
        step(&mut b, &sim);
        assert!(b.order.is_none());
    }

    #[test]
    fn witch_evade_prefers_totem_then_releases_when_threat_is_gone() {
        let (mut sim, mut b) = setup(7.);
        sim.entities[0].kind = "minecraft:witch".into();
        sim.health = 7.;
        sim.give(0, "cooked_beef", 1);
        sim.give(2, "totem_of_undying", 1);
        sim.give(40, "shield", 1);
        assert_eq!(step(&mut b, &sim).inventory, [InvOp::Swap { index: 2, hotbar: 40 }]);
        sim.inventory.swap(2, 40);
        let c = step(&mut b, &sim);
        assert!(!c.use_hold && !c.attack_click);
        assert_eq!(b.state, "evading_witch");
        sim.entities[0].pos.z = 18.;
        sim.health = 20.;
        step(&mut b, &sim);
        assert_ne!(b.state, "evading_witch");
    }

    #[test]
    fn injured_archer_target_equips_fallback_shield_without_evicting_totem() {
        let (mut sim, mut b) = setup(8.);
        sim.entities[0].kind = "minecraft:skeleton".into();
        sim.health = 9.;
        sim.give(0, "stone_axe", 1);
        sim.give(9, "shield", 1);
        let c = step(&mut b, &sim);
        assert_eq!(c.inventory, [InvOp::Swap { index: 9, hotbar: 40 }]);
        sim.give(40, "totem_of_undying", 1);
        assert!(step(&mut b, &sim).inventory.is_empty());
    }

    #[test]
    fn main_hand_food_does_not_steal_offhand_guard_from_an_archer() {
        let (mut sim, mut b) = setup(7.);
        sim.entities[0].kind = "minecraft:skeleton".into();
        sim.health = 9.;
        sim.food = 12;
        sim.give(0, "cooked_beef", 1);
        sim.give(40, "shield", 1);
        let release = step(&mut b, &sim);
        assert_eq!(release.select, Some(1));
        assert!(!release.use_hold);
        sim.selected = 1;
        let guard = step(&mut b, &sim);
        assert!(guard.use_hold && !guard.attack_click && !guard.sprint);
        assert_eq!(b.tactics.action, "block");
    }

    #[test]
    fn visible_archer_interrupts_meal_and_low_health_retreat_faces_the_threat() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(8.);
            b.configure(Some(mode), Some("auto")).unwrap();
            sim.entities[0].kind = "minecraft:stray".into();
            sim.health = 5.;
            sim.food = 12;
            sim.give(0, "stone_axe", 1);
            sim.give(1, "cooked_beef", 1);
            sim.give(40, "shield", 1);
            let c = step(&mut b, &sim);
            assert!(c.use_hold && c.forward < 0. && c.strafe != 0. && !c.sprint);
            assert_eq!(b.movement, "guarded_retreat");
            assert_eq!(b.tactics.action, "block");
            for y in 64..=66 {
                sim.world.set(BlockPos::new(0, y, 4), "stone");
            }
            let c = step(&mut b, &sim);
            assert_eq!(c.select, Some(1));
            assert_eq!(b.tactics.action, "prepare_food");
        }
    }

    #[test]
    fn archer_guard_and_checked_strafe_resume_after_a_short_single_arrow_window() {
        let (mut sim, mut b) = setup(8.);
        sim.entities[0].kind = "minecraft:bogged".into();
        sim.give(0, "stone_axe", 1);
        sim.give(40, "shield", 1);
        let first = step(&mut b, &sim);
        assert!(first.use_hold && first.forward > 0. && first.strafe != 0. && !first.sprint);
        b.tactics.incoming_at = Some(20);
        for (tick, guard) in [(20, true), (22, true), (23, false), (31, false), (32, true)] {
            sim.tick = tick;
            let c = step(&mut b, &sim);
            assert_eq!(c.use_hold, guard, "{tick}");
            assert_eq!(c.sprint, !guard, "{tick}");
            assert!(c.forward > 0. && c.strafe != 0. && !c.attack_click);
        }
        sim.tick = 40;
        b.tactics.incoming_at = Some(36);
        sim.entities.push(EntityInfo {
            id: 2, kind: "minecraft:skeleton".into(), alive: true, hostile: true,
            pos: Vec3::new(3., 64., 8.), ..Default::default()
        });
        assert!(step(&mut b, &sim).use_hold);
    }

    #[test]
    fn archer_lane_rejects_lava_cliffs_and_unknown_cells() {
        let (mut sim, _) = setup(8.);
        sim.entities[0].kind = "minecraft:skeleton".into();
        let mut c = Controls::idle();
        let s = sim.snapshot();
        for z in -2..=2 {
            sim.world.set(BlockPos::new(1, 63, z), "lava");
        }
        assert!(archer_lane(&s, &sim.entities[0], &sim.world, &mut c, 1.));
        assert!(c.strafe < 0.);
        for x in -2..=2 {
            for z in -2..=2 {
                if x != 0 || z != 0 {
                    sim.world.set(BlockPos::new(x, 63, z), "air");
                }
            }
        }
        assert!(!archer_lane(&s, &sim.entities[0], &sim.world, &mut c, 1.));
        sim.world.limit = 0;
        assert!(!archer_lane(&s, &sim.entities[0], &sim.world, &mut c, 1.));
    }

    #[test]
    fn advance_between_volley_impacts_without_lowering_guard_early() {
        let (mut sim, mut b) = setup(7.);
        sim.give(0, "diamond_sword", 1);
        sim.give(40, "shield", 1);
        sim.entities[0].is_player = true;
        b.configure(None, Some("shield")).unwrap();
        step(&mut b, &sim); // Establish the target before the first observed arrow.
        b.tactics.incoming_at = Some(20);
        for (tick, guard) in [(19,true), (21,true), (24,false), (34,false), (42,true)] {
            sim.tick = tick;
            let c = step(&mut b, &sim);
            assert_eq!(c.use_hold, guard, "{tick}");
            if !guard { assert!(c.forward > 0.); }
        }
    }

    #[test]
    fn shield_is_raised_while_cooling_down() {
        let (mut sim, mut b) = setup(2.);
        sim.give(0, "diamond_sword", 1);
        sim.give(40, "shield", 1);
        b.configure(None, Some("shield")).unwrap();
        let c = step(&mut b, &sim);
        assert!(c.use_hold && !c.attack_click);
        assert_eq!(b.status_json().s("activeStyle"), Some("shield"));
    }

    #[test]
    fn shield_release_precedes_click_and_reblock_waits() {
        let (mut sim, mut b) = setup(2.);
        sim.give(0, "diamond_sword", 1);
        sim.give(40, "shield", 1);
        b.configure(None, Some("shield")).unwrap();
        let first = step(&mut b, &sim);
        assert!(first.use_hold);
        sim.apply(&first);
        for _ in 0..2 {
            let release = step(&mut b, &sim);
            assert!(!release.use_hold && !release.attack_click);
            sim.apply(&release);
        }
        let hit = step(&mut b, &sim);
        assert!(hit.attack_click && !hit.use_hold);
        sim.apply(&hit);
        let rest = step(&mut b, &sim);
        assert!(!rest.use_hold && !rest.attack_click);
        sim.apply(&rest);
        assert!(step(&mut b, &sim).use_hold);
    }

    #[test]
    fn melee_and_draw_reject_an_intervening_player() {
        for d in [2.5, 12.] {
            let (mut sim, mut b) = setup(d);
            sim.give(0, if d > 3. { "bow" } else { "diamond_sword" }, 1);
            sim.give(2, "arrow", 8);
            sim.entities.push(EntityInfo {
                id: 2,
                kind: "minecraft:player".into(),
                uuid: "alice-uuid".into(),
                is_player: true,
                alive: true,
                pos: Vec3::new(0.5, 64., 1.5),
                width: 1.,
                height: 2.,
                ..Default::default()
            });
            for i in 0..35 {
                sim.tick = i;
                let c = step(&mut b, &sim);
                assert!(!c.attack_click && !c.use_hold && !c.attack_hold);
            }
        }
    }

    #[test]
    fn auto_defense_rechecks_uuid_when_retaining_an_attacker() {
        let (mut sim, mut b) = setup(2.);
        b.stop_all("agent_stopped");
        let mut s = sim.snapshot();
        s.attacker = Some(1);
        s.entities[0].is_player = true;
        assert!(b.choose_target(&s, &TrustAlice).is_some());
        s.attacker = None;
        s.entities[0].uuid = "alice-uuid".into();
        assert!(b.choose_target(&s, &TrustAlice).is_none());
        sim.entities[0].tamed = true;
        s = sim.snapshot();
        s.attacker = Some(1);
        assert!(b.choose_target(&s, &TrustAlice).is_none());
    }

    #[test]
    fn crouching_over_void_does_not_step_back_into_it() {
        let (mut sim, mut b) = setup(1.);
        for x in -1..=1 {
            for y in 60..64 {
                sim.world.set(BlockPos::new(x, y, -1), "air");
            }
        }
        sim.health = 5.;
        let c = step(&mut b, &sim);
        assert_eq!(c.forward, 0.);
        assert_eq!(b.movement, "avoid_edge");
    }

    #[test]
    fn neck_overlaps_head_but_a_bystander_still_blocks_the_swing() {
        let (sim, _) = setup(2.8);
        let mut s = sim.snapshot();
        s.pos = Vec3::new(2.38, 64., -7.72);
        let head = EntityInfo { kind:"minecraft:ender_dragon".into(), id:246, hostile:true,
            pos:Vec3::new(1.0,64.8,-5.4), width:1., height:1., alive:true, ..Default::default() };
        let neck = EntityInfo { id:247, hostile:false, pos:Vec3::new(0.9,64.8,-4.4),
            width:3., height:3., ..head.clone() };
        s.entities = vec![head.clone(), neck];
        let aim = head.aabb().center();
        assert!(clear_entity_ray(&s,246,aim));
        s.entities.push(EntityInfo { id:35, kind:"minecraft:player".into(), is_player:true, alive:true,
            pos:Vec3::new(1.7,64.,-6.6), width:0.6, height:1.8, ..Default::default() });
        assert!(!clear_entity_ray(&s,246,aim));
    }

    #[test]
    fn close_on_a_perched_dragon_without_wasting_arrows() {
        let (mut sim, mut b) = setup(9.);
        sim.give(0, "bow", 1);
        sim.give(1, "arrow", 8);
        let mut t = sim.entities[0].clone();
        t.kind = "minecraft:ender_dragon".into();
        t.is_player = false;
        t.pos = Vec3::new(0.5, 65., 9.5);
        assert!(b.tactics.special(&sim.snapshot(), &t, &sim.world, false, false, true).is_none());
        t.pos = Vec3::new(0.5, 80., 9.5);
        assert!(b.tactics.special(&sim.snapshot(), &t, &sim.world, false, false, true).is_some());
    }

    #[test]
    fn bow_crossbow_and_trident_have_separate_release_sequences() {
        for mode in ["legit", "insane"] {
            for (style, hold) in [("bow", 21), ("crossbow", 27), ("trident", 12)] {
                let (mut sim, mut b) = setup(14.);
                sim.give(0, style, 1);
                sim.give(1, "arrow", 8);
                sim.entities[0].vel = Vec3::new(0.12, 0., 0.);
                b.configure(Some(mode), Some(style)).unwrap();
                for tick in 0..hold {
                    sim.tick = tick;
                    let c = step(&mut b, &sim);
                    assert!(c.use_hold && !c.attack_click && c.yaw.unwrap() < 0., "{mode} {style} {tick}");
                }
                sim.tick = hold;
                let release = step(&mut b, &sim);
                assert!(!release.use_hold && !release.use_click);
                if style == "crossbow" {
                    sim.tick += 1;
                    assert!(step(&mut b, &sim).use_click);
                }
                assert_eq!(b.tactics.releases, 1);
            }
        }
    }

    #[test]
    fn close_after_a_volley_with_melee_backup_but_preserve_long_shots() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(6.);
            sim.entities[0].is_player = true;
            sim.give(0, "crossbow", 1);
            sim.give(1, "arrow", 8);
            sim.give(2, "iron_sword", 1);
            b.configure(Some(mode), Some("crossbow")).unwrap();
            for tick in 0..=28 {
                sim.tick = tick;
                step(&mut b, &sim);
            }
            assert_eq!(b.tactics.releases, 1);
            sim.tick = 36;
            let c = step(&mut b, &sim);
            assert!(!c.use_hold && b.tactics.draw.is_none());
            sim.tick = 100;
            sim.entities[0].blocking = true;
            step(&mut b, &sim);
            assert!(b.tactics.draw.is_none());
            sim.entities[0].pos.z += 8.;
            assert!(step(&mut b, &sim).use_hold);
        }
    }

    #[test]
    fn blocked_draw_is_cancelled_without_using_another_item() {
        let (mut sim, mut b) = setup(9.);
        sim.give(0, "bow", 1);
        sim.give(1, "arrow", 5);
        assert!(step(&mut b, &sim).use_hold);
        sim.world.set(BlockPos::new(0, 65, 3), "stone");
        sim.tick += 1;
        let c = step(&mut b, &sim);
        assert_eq!(c.select, Some(1));
        assert!(!c.use_click && !c.use_hold && !c.attack_click);
        assert_eq!(b.tactics.releases, 0);
    }

    #[test]
    fn low_health_skips_risky_launch_and_fire_but_keeps_a_melee_fallback() {
        for mode in ["legit", "insane"] {
            for (style, item) in [("mace", "wind_charge"), ("fire", "flint_and_steel")] {
                let (mut sim, mut b) = setup(2.5);
                sim.give(0, item, 2);
                sim.give(1, "diamond_sword", 1);
                sim.give(2, "mace", 1);
                sim.health = 9.;
                b.configure(Some(mode), Some(style)).unwrap();
                let c = step(&mut b, &sim);
                assert!(!c.use_click && c.select.is_some());
            }
        }
    }

    #[test]
    fn worn_armor_and_missing_totem_each_prevent_crystal_placement() {
        let (mut sim, mut b) = setup(4.);
        protect(&mut sim);
        sim.entities[0].pos.y += 1.;
        sim.world.set(BlockPos::new(0, 64, 3), "obsidian");
        sim.give(0, "end_crystal", 1);
        b.configure(Some("insane"), Some("crystal")).unwrap();
        let chest = sim.inventory[38].as_mut().unwrap();
        chest.damage = chest.max_damage - 1;
        assert!(!step(&mut b, &sim).use_click);
        protect(&mut sim);
        sim.inventory[40] = None;
        assert!(!step(&mut b, &sim).use_click);
    }

    #[test]
    fn wind_opening_equips_while_aiming_then_returns_to_mace() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(4.);
            sim.give(0, "mace", 1);
            sim.give(1, "wind_charge", 3);
            sim.yaw = -90.;
            sim.entities[0].pos = Vec3::new(4.5, 64., 0.5);
            b.configure(Some(mode), Some("mace")).unwrap();
            for tick in 0..if mode == "legit" { 4 } else { 2 } {
                sim.tick = tick;
                let c = step(&mut b, &sim);
                assert_eq!(c.yaw, Some(-90.));
                assert_eq!(c.use_click, tick == if mode == "legit" { 3 } else { 1 });
                assert!(!c.jump && !c.attack_click);
                if tick == 0 {
                    assert_eq!(c.select, Some(1));
                    sim.selected = 1;
                }
                sim.pitch = c.pitch.unwrap();
            }
            assert_eq!(sim.pitch, 90.);
            let mut equipped = false;
            for _ in 0..4 {
                sim.tick += 1;
                let c = step(&mut b, &sim);
                assert!(!c.use_click);
                if c.select == Some(0) {
                    equipped = true;
                    break;
                }
                sim.pitch = c.pitch.unwrap();
            }
            assert!(equipped);
            assert_eq!(b.tactics.uses, 1);
        }
    }

    #[test]
    fn wind_duel_steers_above_chase_height_and_rejoins_melee_at_reach() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(4.);
            sim.entities[0].is_player = true;
            sim.entities[0].kind = "minecraft:player".into();
            sim.give(0, "mace", 1);
            sim.give(1, "wind_charge", 3);
            sim.selected = 1;
            sim.pitch = 90.;
            b.configure(Some(mode), Some("mace")).unwrap();
            let launch = step(&mut b, &sim);
            assert!(launch.use_click && launch.forward > 0. && launch.sprint);
            let mut s = sim.snapshot();
            s.tick = 1;
            s.on_ground = false;
            s.vel.y = 0.9;
            s.pos.y = 64.9;
            let equip = b.tick(&s, &sim.world, &TrustAlice).unwrap();
            assert_eq!(equip.select, Some(0));
            assert!(equip.forward > 0. && !equip.attack_click);
            s.selected = 0;
            for tick in 2..12 {
                s.tick = tick;
                b.tick(&s, &sim.world, &TrustAlice);
            }
            s.tick = 12;
            s.pos.y = 70.;
            s.vel.y = 0.02;
            s.pitch = 55.;
            s.entities[0].vel.x = 0.6;
            let c = b.tick(&s, &sim.world, &TrustAlice).unwrap();
            assert_eq!(b.state, "wind_intercept");
            assert!(c.forward > 0. && c.strafe > 0. && !c.attack_click && !b.nav.active());
            s.tick = 18;
            s.pos.y = 66.;
            s.vel.y = -0.65;
            s.fall_distance = 4.;
            s.attack_strength = 0.45;
            s.pos.z = 3.;
            s.entities[0].vel = Vec3::ZERO;
            let hit = b.tick(&s, &sim.world, &TrustAlice).unwrap();
            assert!(hit.attack_click && !hit.use_click);
            assert_eq!(b.tactics.action, "smash");
            s.tick += 1;
            assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().attack_click);
            s.on_ground = true;
            s.pos.y = 64.;
            s.tick += 3;
            b.tick(&s, &sim.world, &TrustAlice);
            assert!(b.tactics.wind_flight.is_none());
        }
    }

    #[test]
    fn wind_air_control_rejects_unknown_landings_and_blocked_hits() {
        let (mut sim, mut b) = setup(4.);
        sim.entities[0].is_player = true;
        sim.give(0, "mace", 1);
        sim.give(1, "wind_charge", 3);
        sim.selected = 1;
        sim.pitch = 90.;
        b.configure(Some("insane"), Some("mace")).unwrap();
        assert!(step(&mut b, &sim).use_click);
        let mut s = sim.snapshot();
        s.selected = 0;
        s.tick = 10;
        s.pos.y = 70.;
        s.on_ground = false;
        sim.world.set(BlockPos::new(0, 63, 1), "lava");
        assert_eq!(b.tick(&s, &sim.world, &TrustAlice).unwrap().forward, 0.);
        s.tick = 19;
        s.pos.y = 66.;
        s.pos.z = 2.7;
        s.fall_distance = 4.;
        s.vel.y = -0.7;
        for y in 64..=68 {
            sim.world.set(BlockPos::new(0, y, 3), "stone");
        }
        assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().attack_click);
        assert_eq!(b.state, "wind_intercept");
    }

    #[test]
    fn sprint_launch_requires_clear_skies_and_reentry_expires() {
        for mode in ["legit", "insane"] {
            for ceiling in [true, false] {
                let (mut sim, mut b) = setup(3.7);
                sim.entities[0].is_player = true;
                sim.entities[0].kind = "minecraft:player".into();
                sim.give(0, "mace", 1);
                sim.give(1, "wind_charge", 3);
                sim.selected = 1;
                sim.pitch = 90.;
                if ceiling {
                    sim.world.set(BlockPos::new(0, 75, 0), "stone");
                }
                b.configure(Some(mode), Some("mace")).unwrap();
                let launch = step(&mut b, &sim);
                assert!(launch.use_click && launch.sprint);
                assert_eq!(launch.jump, !ceiling);
                sim.tick = 35;
                sim.health = 12.;
                sim.selected = 0;
                sim.attack_strength_ticks = 8;
                assert!(!step(&mut b, &sim).use_click);
                sim.tick = 36;
                assert_eq!(step(&mut b, &sim).select, Some(1));
                sim.selected = 1;
                sim.tick = 37;
                assert!(step(&mut b, &sim).use_click);
                sim.tick = 77;
                assert!(!step(&mut b, &sim).use_click);
            }
        }
    }

    #[test]
    fn wind_rechecks_opportunity_before_consuming() {
        let (mut sim, mut b) = setup(4.5);
        sim.give(0, "mace", 1);
        sim.give(1, "wind_charge", 3);
        b.configure(Some("insane"), Some("mace")).unwrap();
        assert_ne!(step(&mut b, &sim).select, Some(1));
        sim.entities[0].vel.z = -0.2;
        assert_eq!(step(&mut b, &sim).select, Some(1));
        sim.selected = 1;
        sim.pitch = 90.;
        sim.entities[0].blocking = true;
        assert!(!step(&mut b, &sim).use_click);
        sim.entities[0].blocking = false;
        sim.entities[0].vel.z = 0.2;
        assert!(!step(&mut b, &sim).use_click);
        sim.entities[0].vel.z = -0.2;
        sim.world.set(BlockPos::new(1, 63, 0), "air");
        assert!(!step(&mut b, &sim).use_click);
        sim.world.set(BlockPos::new(1, 63, 0), "stone");
        sim.world.set(BlockPos::new(0, 65, 2), "stone");
        assert!(!step(&mut b, &sim).use_click);
        sim.world.set(BlockPos::new(0, 65, 2), "air");
        assert!(step(&mut b, &sim).use_click);
    }

    #[test]
    fn wind_launch_requires_headroom_and_mace() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(2.);
            sim.give(0, "wind_charge", 4);
            sim.give(1, "mace", 1);
            b.configure(Some(mode), Some("mace")).unwrap();
            sim.pitch = 90.;
            sim.world.set(BlockPos::new(0, 68, 0), "stone");
            assert!(!step(&mut b, &sim).use_click);
            sim.world.set(BlockPos::new(0, 68, 0), "air");
            sim.yaw = 0.;
            assert!(step(&mut b, &sim).use_click);
            assert!(!step(&mut b, &sim).use_click);
        }
    }

    #[test]
    fn utility_placements_use_reachable_top_faces_and_cooldowns() {
        for mode in ["legit", "insane"] {
            for (style, item) in [("cobweb", "cobweb"), ("fire", "flint_and_steel")] {
                let (mut sim, mut b) = setup(3.);
                sim.pitch = 35.;
                sim.give(0, item, 2);
                b.configure(Some(mode), Some(style)).unwrap();
                let c = step(&mut b, &sim);
                assert!(c.use_click, "{mode} {style}");
                assert!(!step(&mut b, &sim).use_click);
                assert_eq!(b.tactics.uses, 1);
            }
        }
    }

    #[test]
    fn switching_from_placement_to_crossbow_does_not_inherit_placement_delay() {
        let (mut sim, mut b) = setup(3.);
        sim.give(0, "cobweb", 2);
        sim.give(1, "crossbow", 1);
        sim.give(2, "arrow", 5);
        sim.pitch = 35.;
        b.configure(None, Some("cobweb")).unwrap();
        assert!(step(&mut b, &sim).use_click);
        sim.tick += 1;
        sim.entities[0].pos.z = 12.5;
        sim.selected = 1;
        sim.pitch = 0.;
        b.configure(None, Some("crossbow")).unwrap();
        assert!(step(&mut b, &sim).use_hold);
    }

    #[test]
    fn fire_rejects_nearby_wood_and_auto_never_places() {
        let (mut sim, mut b) = setup(3.);
        sim.give(0, "flint_and_steel", 1);
        sim.pitch = 35.;
        b.configure(Some("insane"), Some("fire")).unwrap();
        sim.world.set(BlockPos::new(1, 64, 3), "oak_planks");
        assert!(!step(&mut b, &sim).use_click);
        sim.world.set(BlockPos::new(1, 64, 3), "air");
        b.configure(None, Some("auto")).unwrap();
        assert!(!step(&mut b, &sim).use_click);
    }

    fn protect(sim: &mut Sim) {
        for (i, item) in [
            "diamond_boots",
            "diamond_leggings",
            "diamond_chestplate",
            "diamond_helmet",
            "totem_of_undying",
        ]
        .into_iter()
        .enumerate()
        {
            sim.give(36 + i, item, 1);
        }
    }

    #[test]
    fn descending_mace_has_one_attempt_even_if_wind_launch_reset_charge() {
        let (mut sim, mut b) = setup(1.5);
        sim.give(0, "mace", 1);
        b.configure(Some("insane"), Some("mace")).unwrap();
        let mut s = sim.snapshot();
        s.attack_strength = 0.55;
        s.vel.y = -0.6;
        s.on_ground = false;
        s.fall_distance = 2.5;
        s.pos.y += 2.;
        assert!(b.tick(&s, &sim.world, &TrustAlice).unwrap().attack_click);
        assert_eq!(b.tactics.action, "smash");
        s.tick += 1;
        assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().attack_click);
    }

    #[test]
    fn crystal_and_high_bow_pursuit_crosses_a_mirrored_ledge_and_reaches_the_player() {
        for role in ["crystal", "bow"] {
            for mode in ["legit", "insane"] {
                for sign in [-1, 1] {
                    for up in [false, true] {
                        let (mut sim, mut b) = setup(7.);
                        sim.give(0, "diamond_sword", 1);
                        sim.yaw = -90. * sign as f32;
                        b.configure(Some(mode), Some(role)).unwrap();
                        if role == "bow" {
                            sim.give(1, "bow", 1);
                            sim.give(2, "arrow", 8);
                        }
                        let target = &mut sim.entities[0];
                        target.is_player = true;
                        target.main_hand = Some("minecraft:bow".into());
                        target.pos = Vec3::new(0.5 + 7. * sign as f64, if up { 65. } else { 64. }, 0.5);
                        if !up {
                            sim.pos.y += 1.;
                        }
                        for x in -4..=10 {
                            if (x >= 3) == up {
                                for z in -5..=5 {
                                    sim.world.set(BlockPos::new(sign * x, 64, z), "obsidian");
                                }
                            }
                        }
                        let mut crossed = false;
                        let mut hit = false;
                        for _ in 0..80 {
                            let c = step(&mut b, &sim);
                            crossed |= b.state == if up { "climb_ledge" } else { "descend_ledge" };
                            if c.attack_click {
                                hit = true;
                                break;
                            }
                            sim.apply(&c);
                        }
                        assert!(
                            crossed && hit,
                            "{role} {mode} sign={sign} up={up} {:?} {} crossed={crossed}",
                            sim.pos,
                            b.state
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn high_bow_leads_opposing_strafes_and_accounts_for_own_motion() {
        let (mut sim, mut b) = setup(7.);
        sim.give(0, "bow", 1);
        sim.entities[0].is_player = true;
        sim.entities[0].vel.x = 0.17;
        let mut s = sim.snapshot();
        s.vel.x = -0.12;
        let c = b.tactics.ranged(&s, &sim.entities[0], &sim.world, Bow, 7.).unwrap();
        assert!(c.use_hold && c.yaw.unwrap() < -6.);
        s.vel.x = 0.17;
        let matched = b.tactics.ranged(&s, &sim.entities[0], &sim.world, Bow, 7.).unwrap();
        assert!(matched.yaw.unwrap().abs() < 3.);
    }

    #[test]
    fn crystal_pursuit_rejects_dangerous_landings_and_live_crystals() {
        let (mut sim, mut b) = setup(6.);
        sim.entities[0].pos.y += 1.;
        for z in 2..=6 {
            sim.world.set(BlockPos::new(0, 64, z), "obsidian");
        }
        let attempt = |sim: &Sim, b: &mut Combat| b.tactics.cross_duel_ledge(&sim.snapshot(), &sim.entities[0], &sim.world);
        assert!(attempt(&sim, &mut b).unwrap().jump);
        for (y, block) in [(65, "lava"), (66, "cobweb"), (67, "stone"), (64, "magma_block"), (64, "air")] {
            let p = BlockPos::new(0, y, 3);
            sim.world.set(p, block);
            assert!(attempt(&sim, &mut b).is_none(), "{block}");
            sim.world.set(p, if y == 64 { "obsidian" } else { "air" });
        }
        sim.entities.push(EntityInfo {
            id: 9,
            alive: true,
            kind: "end_crystal".into(),
            pos: Vec3::new(0.5, 65., 2.5),
            ..Default::default()
        });
        assert!(attempt(&sim, &mut b).is_none());
    }

    #[test]
    fn crystal_uses_reachable_near_corners_when_center_lane_is_blocked() {
        for sign in [-1, 1] {
            let (mut sim, mut b) = setup(4.);
            protect(&mut sim);
            sim.give(0, "end_crystal", 1);
            b.configure(Some("insane"), Some("crystal")).unwrap();
            sim.entities[0].pos.y += 1.;
            sim.world.set(BlockPos::new(sign, 64, 3), "obsidian");
            let place = step(&mut b, &sim);
            assert!(place.use_click && place.sneak);
            assert_eq!(b.tactics.crystal.unwrap().0, BlockPos::new(sign, 65, 3));
            sim.tick += 1;
            assert!(step(&mut b, &sim).sneak);
        }
    }

    #[test]
    fn unseen_crystal_holds_position_then_stops() {
        let (mut sim, mut b) = setup(4.);
        sim.give(0, "end_crystal", 1);
        b.configure(Some("insane"), Some("crystal")).unwrap();
        sim.entities[0].pos.y += 1.;
        sim.world.set(BlockPos::new(0, 64, 3), "obsidian");
        assert!(!step(&mut b, &sim).use_click);
        protect(&mut sim);
        assert!(step(&mut b, &sim).use_click);
        for tick in 1..=17 {
            sim.tick = tick;
            let c = step(&mut b, &sim);
            assert!(!c.attack_click && !c.use_click && !c.moving());
        }
        assert!(!b.engaged());
    }

    #[test]
    fn crystal_requires_cover_and_new_placement_then_observed_entity() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(4.);
            sim.give(0, "end_crystal", 3);
            protect(&mut sim);
            b.configure(Some(mode), Some("crystal")).unwrap();
            sim.entities[0].pos.y += 1.;
            assert!(!step(&mut b, &sim).use_click);
            sim.world.set(BlockPos::new(0, 64, 3), "obsidian");
            assert!(step(&mut b, &sim).use_click);
            sim.tick += 1;
            assert!(!step(&mut b, &sim).attack_click);
            sim.entities.push(EntityInfo {
                id: 8,
                kind: "minecraft:end_crystal".into(),
                alive: true,
                pos: Vec3::new(0.5, 65., 3.5),
                width: 2.,
                height: 2.,
                ..Default::default()
            });
            sim.tick += 1;
            assert!(step(&mut b, &sim).attack_click);
            assert_eq!(b.tactics.action, "crystal_followup");
        }
    }

    #[test]
    fn crystal_suppressed_for_bystanders_and_low_health() {
        let (mut sim, mut b) = setup(4.);
        sim.give(0, "end_crystal", 3);
        protect(&mut sim);
        b.configure(Some("insane"), Some("crystal")).unwrap();
        sim.entities[0].pos.y += 1.;
        sim.world.set(BlockPos::new(0, 64, 3), "obsidian");
        sim.health = 12.;
        assert!(!step(&mut b, &sim).use_click);
        sim.health = 20.;
        sim.entities.push(EntityInfo {
            id: 2,
            alive: true,
            is_player: true,
            pos: Vec3::new(3., 64., 4.),
            ..Default::default()
        });
        assert!(!step(&mut b, &sim).use_click);
    }

    #[test]
    fn gliding_boost_requires_aerial_order_clear_path_and_cooldown() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(22.);
            sim.give(38, "elytra", 1);
            sim.give(0, "firework_rocket", 3);
            b.configure(Some(mode), Some("elytra")).unwrap();
            let mut s = sim.snapshot();
            s.gliding = true;
            s.on_ground = false;
            b.order.as_mut().unwrap().allow_aerial = false;
            assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().use_click);
            b.order.as_mut().unwrap().allow_aerial = true;
            sim.world.set(BlockPos::new(0, 65, 4), "stone");
            assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().use_click);
            sim.world.set(BlockPos::new(0, 65, 4), "air");
            assert!(b.tick(&s, &sim.world, &TrustAlice).unwrap().use_click);
            assert!(!b.tick(&s, &sim.world, &TrustAlice).unwrap().use_click);
        }
    }

    #[test]
    fn emergency_meal_requires_observed_consumption_and_safe_separation() {
        let (mut sim, mut b) = setup(9.);
        sim.health = 6.;
        sim.give(0, "golden_apple", 2);
        assert!(step(&mut b, &sim).use_hold);
        assert_eq!(b.tactics.action, "recover");
        assert_eq!(b.tactics.meals, 0);
        sim.tick = 32;
        sim.give(0, "golden_apple", 1);
        assert!(!step(&mut b, &sim).use_hold);
        assert_eq!(b.tactics.meals, 1);
        sim.tick = 120;
        assert!(step(&mut b, &sim).use_hold);
        sim.entities[0].pos.z = 2.5;
        assert!(!step(&mut b, &sim).use_hold);
        assert_eq!(b.tactics.meals, 1);
    }

    #[test]
    fn shielding_an_arrow_keeps_close_melee_in_the_guard_arc() {
        let (mut sim, mut b) = setup(2.);
        sim.give(40, "shield", 1);
        sim.entities[0].hostile = true;
        sim.entities[0].pos = Vec3::new(2.5, 64., -0.5);
        sim.entities.push(EntityInfo {
            id: 7, kind: "minecraft:arrow".into(), alive: true,
            pos: Vec3::new(0.5, 65.5, 6.), vel: Vec3::new(0., 0., -1.3),
            ..Default::default()
        });
        let mut s = sim.snapshot();
        s.yaw = -30.;
        s.attacker = Some(1);
        let c = b.tactics.special(&s, &s.entities[0], &sim.world, false, true, false).unwrap();
        let facing = crate::geom::view_vector(c.yaw.unwrap(), 0.);
        assert!(c.use_hold && !c.attack_click);
        for e in &s.entities {
            assert!(facing.dot(e.pos.sub(s.pos).horizontal().normalize()) > 0.2);
        }
        for explicit in [true, false] {
            if !explicit {
                s.entities[0].pos = Vec3::new(0.5, 64., -1.5);
            }
            let c = b.tactics.special(&s, &s.entities[0], &sim.world, false, true, explicit).unwrap();
            assert!(c.use_hold && c.yaw.unwrap().abs() < 0.01);
        }
    }

    #[test]
    fn incoming_projectile_triggers_a_response_without_changing_target() {
        let (mut sim, mut b) = setup(10.);
        sim.give(40, "shield", 1);
        sim.entities.push(EntityInfo {
            id: 7,
            kind: "minecraft:arrow".into(),
            alive: true,
            pos: Vec3::new(0.5, 65.5, 6.),
            vel: Vec3::new(0., 0., -1.3),
            ..Default::default()
        });
        let c = step(&mut b, &sim);
        assert!(c.use_hold && c.strafe != 0. && !c.attack_click);
        assert_eq!(b.tactics.action, "projectile_block");
        assert_eq!(b.target_id, Some(1));
        sim.inventory[40] = None;
        assert_ne!(step(&mut b, &sim).strafe, 0.);
        assert_eq!(b.tactics.action, "projectile_dodge");
        sim.entities[1].vel.z = 1.3;
        step(&mut b, &sim);
        assert_eq!(b.tactics.dodges, 2);
    }

    #[test]
    fn deadline_stops_continuous_order_even_without_target() {
        let (mut sim, mut b) = setup(2.);
        sim.entities.clear();
        b.order.as_mut().unwrap().continuous = true;
        b.order.as_mut().unwrap().deadline_ms = Some(100);
        sim.tick = 2;
        assert!(!step(&mut b, &sim).active);
        assert!(!b.engaged());
    }
    #[test]
    fn strafe_through_draw_and_cancel_if_a_bystander_enters() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(9.);
            sim.entities[0].is_player = true;
            sim.entities[0].kind = "minecraft:player".into();
            sim.give(0, "bow", 1);
            sim.give(9, "arrow", 12);
            b.configure(Some(mode), Some("bow")).unwrap();
            let c = step(&mut b, &sim);
            assert!(c.use_hold && c.strafe != 0. && !c.sprint && !c.attack_click);
            assert_eq!(b.movement, "kite");
            let mut bystander = sim.entities[0].clone();
            bystander.id = 2;
            bystander.uuid = "alice-uuid".into();
            bystander.pos.z = 4.;
            sim.entities.push(bystander);
            let c = step(&mut b, &sim);
            assert!(!c.attack_click && !c.use_hold && c.select.is_some());
            assert_eq!(b.tactics.action, "cancel_draw");
        }
    }

    #[test]
    fn player_chase_leads_actual_hitbox_and_avoids_jump_when_target_is_fleeing() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(2.5);
            sim.entities[0].is_player = true;
            sim.entities[0].kind = "minecraft:player".into();
            sim.entities[0].vel = Vec3::new(0.2, 0., 0.2);
            sim.give(0, "diamond_sword", 1);
            b.configure(Some(mode), Some("sword")).unwrap();
            assert!(!step(&mut b, &sim).attack_click); // the equip tick
            sim.tick += 1;
            sim.entities[0].pos = sim.entities[0].pos.add(sim.entities[0].vel);
            let c = step(&mut b, &sim);
            assert!(c.attack_click && !c.jump);
            assert!(c.yaw.unwrap() < 0.);
            let ray = view_vector(c.yaw.unwrap(), c.pitch.unwrap());
            assert!(sim.entities[0].aabb().ray_hit(sim.snapshot().eye(), ray).is_some_and(|d| d <= 3.));
        }
    }
    #[test]
    fn cuts_and_rushes_take_the_charged_contact_without_a_jump_delay() {
        for mode in ["legit", "insane"] {
            for (dx, dz) in [(0., -0.26), (0.24, 0.), (-0.24, 0.)] {
                let (mut sim, mut b) = setup(2.55);
                sim.entities[0].is_player = true;
                sim.entities[0].kind = "minecraft:player".into();
                sim.entities[0].vel = Vec3::new(dx, 0., dz);
                sim.give(0, "diamond_sword", 1);
                b.configure(Some(mode), Some("sword")).unwrap();
                assert!(!step(&mut b, &sim).attack_click);
                sim.tick += 1;
                sim.entities[0].pos = sim.entities[0].pos.add(sim.entities[0].vel);
                let c = step(&mut b, &sim);
                assert!(c.attack_click && !c.jump);
                let ray = view_vector(c.yaw.unwrap(), c.pitch.unwrap());
                assert!(sim.entities[0].aabb().ray_hit(sim.snapshot().eye(), ray).is_some_and(|d| d <= 3.));
            }
        }
    }

    #[test]
    fn outer_reach_leads_inside_visible_box_without_extending_range() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut b) = setup(3.16);
            sim.entities[0].is_player = true;
            sim.entities[0].kind = "minecraft:player".into();
            sim.entities[0].vel = Vec3::new(0.38, 0., 0.);
            sim.give(0, "diamond_sword", 1);
            b.configure(Some(mode), Some("sword")).unwrap();
            step(&mut b, &sim);
            sim.tick += 1;
            let c = step(&mut b, &sim);
            let ray = view_vector(c.yaw.unwrap(), c.pitch.unwrap());
            assert!(c.attack_click && ray.x > 0.);
            assert!(sim.entities[0].aabb().ray_hit(sim.snapshot().eye(), ray).is_some_and(|d| d <= 3.));
            sim.tick += 30;
            sim.entities[0].pos.z += 0.2;
            assert!(!step(&mut b, &sim).attack_click);
        }
    }

    #[test]
    fn lone_wounded_opponent_does_not_pin_ordered_fighter_at_six_blocks() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(5.86);
            sim.health = 4.88;
            sim.entities[0].is_player = true;
            sim.entities[0].health = Some(8.66);
            sim.give(0, "diamond_sword", 1);
            sim.world.set(sim.entities[0].pos.block(), "cobweb");
            bot.configure(Some(mode), Some("cobweb")).unwrap();
            for tick in 0..80 {
                let c = step(&mut bot, &sim);
                if tick == 0 {
                    assert!(c.forward < 0.);
                }
                sim.apply(&c);
                if !sim.attacks.is_empty() { break; }
            }
            assert_eq!(sim.attacks.first().and_then(|a| a.1), Some(1), "{mode} {:?}", sim.pos);
        }
    }

    #[test]
    fn legit_closes_during_both_quarter_turns_without_exceeding_aim_limits() {
        for yaw in [-90., 90.] {
            let (mut sim, mut bot) = setup(7.);
            sim.entities[0].is_player = true;
            sim.give(0, "diamond_sword", 1);
            sim.yaw = yaw;
            let c = step(&mut bot, &sim);
            assert_eq!(bot.state, "tracking");
            assert!((c.yaw.unwrap() - yaw).abs() <= 34.);
            assert!(!c.attack_click && c.forward > 0. && c.strafe != 0.);
            sim.apply(&c);
            assert!(sim.pos.distance(sim.entities[0].pos) < 7.);
        }
    }

    #[test]
    fn web_user_opens_with_charged_strike_then_places_during_recovery() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(5.);
            sim.entities[0].is_player = true;
            sim.entities[0].vel.z = -0.24;
            sim.give(0, "diamond_sword", 1);
            sim.give(1, "cobweb", 4);
            bot.configure(Some(mode), Some("cobweb")).unwrap();
            let first = step(&mut bot, &sim);
            assert!(first.forward > 0. && first.select.is_none() && !first.use_click);
            sim.tick += 1;
            sim.entities[0].pos.z = 3.6;
            let hit = step(&mut bot, &sim);
            assert!(hit.attack_click && !hit.use_click, "{mode}");
            sim.apply(&hit);
            sim.entities[0].pos.z = 4.2;
            sim.entities[0].vel.z = 0.15;
            let swap = step(&mut bot, &sim);
            assert_eq!(swap.select, Some(1));
            sim.apply(&swap);
            let place = step(&mut bot, &sim);
            assert!(place.use_click && !place.attack_click, "{mode} {place:?}");
            sim.apply(&place);
            assert_eq!(step(&mut bot, &sim).select, Some(0));
        }
    }

    #[test]
    fn foot_web_tracks_incoming_rush_but_cuts_when_opponent_stops() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(3.95);
            sim.entities[0].is_player = true;
            sim.entities[0].vel.z = -0.24;
            sim.give(0, "diamond_sword", 1);
            sim.world.set(BlockPos::new(0,64,0), "cobweb");
            bot.configure(Some(mode), Some("sword")).unwrap();
            let c = step(&mut bot, &sim);
            assert!(c.pitch.unwrap().abs() < 20. && !c.attack_hold);
            sim.entities[0].vel.z = 0.;
            for _ in 0..10 {
                let c = step(&mut bot, &sim);
                assert!(c.yaw.unwrap().abs() < 1.);
                sim.apply(&c);
                if sim.broken > 0 { break; }
            }
            assert_eq!(sim.broken, 1);
        }
    }

    #[test]
    fn mirrored_low_health_duels_return_to_contact_when_no_healing_is_available() {
        for mode in ["legit", "insane"] {
            for hp in [Some(4.88), None] {
                let (mut a, mut one) = setup(5.8);
                let (mut b, mut two) = setup(5.8);
                b.pos = a.entities[0].pos;
                b.yaw = 180.;
                for (sim, bot) in [(&mut a, &mut one), (&mut b, &mut two)] {
                    sim.health = 4.88;
                    sim.give(0, "diamond_sword", 1);
                    sim.entities[0].is_player = true;
                    sim.entities[0].kind = "minecraft:player".into();
                    sim.entities[0].name = Some("DuelQA".into());
                    sim.entities[0].health = hp;
                    bot.order.as_mut().unwrap().target = TargetSpec::Player("DuelQA".into());
                    bot.configure(Some(mode), Some("sword")).unwrap();
                }
                for _ in 0..100 {
                    a.entities[0].pos = b.pos;
                    b.entities[0].pos = a.pos;
                    let c1 = step(&mut one, &a);
                    let c2 = step(&mut two, &b);
                    a.apply(&c1);
                    b.apply(&c2);
                    if !a.attacks.is_empty() && !b.attacks.is_empty() {
                        break;
                    }
                }
                for sim in [&a, &b] {
                    assert!(
                        sim.attacks.iter().any(|(_, target)| *target == Some(1)),
                        "{mode} {hp:?}: {:?} at {:?} {:?}",
                        sim.attacks,
                        a.pos,
                        b.pos
                    );
                }
            }
        }
    }
    #[test]
    fn food_stronger_targets_and_extra_hostiles_still_warrant_a_reset() {
        for mode in ["legit", "insane"] {
            for reason in ["food", "stronger", "mob", "self_defense"] {
                let (mut sim, mut bot) = setup(4.);
                sim.health = 4.88;
                sim.give(0, "diamond_sword", 1);
                sim.entities[0].is_player = true;
                sim.entities[0].health = Some(4.88);
                bot.configure(Some(mode), Some("sword")).unwrap();
                match reason {
                    "food" => sim.give(3, "golden_apple", 1),
                    "stronger" => sim.entities[0].health = Some(16.),
                    "mob" => sim.entities.push(EntityInfo {
                        id: 2,
                        hostile: true,
                        alive: true,
                        pos: sim.pos.add(Vec3::new(2., 0., 1.)),
                        ..Default::default()
                    }),
                    _ => {
                        bot.stop_all("test");
                        sim.entities[0].targeting_me = true;
                    }
                }
                let mut s = sim.snapshot();
                if reason == "self_defense" {
                    s.attacker = Some(1);
                }
                let c = bot.tick(&s, &sim.world, &TrustAlice).unwrap();
                assert!(c.forward < 0. && !c.attack_click, "{mode} {reason}");
            }
        }
    }
    #[test]
    fn live_auto_stall_at_349_closes_on_charge_and_rotates_to_axe() {
        for mode in ["legit", "insane"] {
            for visible in [true, false] {
                let (mut a, mut one) = setup(3.49);
                let (mut b, mut two) = setup(3.49);
                b.pos = a.entities[0].pos;
                b.yaw = 180.;
                for (sim, bot) in [(&mut a, &mut one), (&mut b, &mut two)] {
                    sim.health = 9.815;
                    sim.attack_strength_ticks = 1;
                    sim.give(0, "diamond_sword", 1);
                    sim.give(1, "diamond_axe", 1);
                    sim.give(40, "shield", 1);
                    sim.entities[0].is_player = true;
                    sim.entities[0].kind = "minecraft:player".into();
                    sim.entities[0].health = None;
                    bot.configure(Some(mode), Some("auto")).unwrap();
                }
                let mut swings = [vec![], vec![]];
                for _ in 0..140 {
                    a.entities[0].pos = b.pos;
                    b.entities[0].pos = a.pos;
                    a.entities[0].blocking = visible && b.blocking;
                    b.entities[0].blocking = visible && a.blocking;
                    let c1 = step(&mut one, &a);
                    let c2 = step(&mut two, &b);
                    for (i, c, sim) in [(0, &c1, &a), (1, &c2, &b)] {
                        if c.attack_click {
                            assert!(!c.use_hold && !sim.blocking);
                            assert!(sim.snapshot().attack_strength >= 0.95);
                            swings[i].push(sim.selected);
                        }
                    }
                    a.apply(&c1);
                    b.apply(&c2);
                }
                for (i, sim) in [a, b].iter().enumerate() {
                    let n = sim.attacks.iter().filter(|(_, id)| *id == Some(1)).count();
                    assert!(
                        n >= 3 && swings[i].contains(&1),
                        "{mode} visible={visible} n={n} slots={:?}",
                        swings[i]
                    );
                    if !visible {
                        assert_eq!(swings[i][..3], [0, 1, 0]);
                    }
                }
            }
        }
    }

    #[test]
    fn observed_damage_cancels_axe_probe() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(2.6);
            sim.give(0, "diamond_sword", 1);
            sim.give(1, "diamond_axe", 1);
            sim.give(40, "shield", 1);
            sim.entities[0].is_player = true;
            bot.configure(Some(mode), Some("auto")).unwrap();
            let mut hits = 0;
            for _ in 0..56 {
                let c = step(&mut bot, &sim);
                assert_ne!(c.select, Some(1));
                if c.attack_click {
                    hits += 1;
                    sim.entities[0].health = Some(20. - 2. * hits as f32);
                }
                sim.apply(&c);
            }
            assert!(hits >= 2);
        }
    }
    #[test]
    fn loaded_crossbow_closes_on_a_repeated_guard_and_fires_when_it_drops() {
        for mode in ["legit", "insane"] {
            for opening in ["drop", "timeout", "damage", "bystander"] {
                let (mut sim, mut bot) = setup(11.);
                sim.give(0, "crossbow", 1);
                sim.give(1, "iron_sword", 1);
                sim.give(2, "arrow", 8);
                sim.entities[0].is_player = true;
                sim.entities[0].blocking = true;
                bot.configure(Some(mode), Some("crossbow")).unwrap();
                for start in [0, 36] {
                    sim.tick = start;
                    assert!(step(&mut bot, &sim).use_hold);
                    sim.tick = start + 27;
                    let load = step(&mut bot, &sim);
                    assert!(!load.use_click && !load.use_hold);
                    sim.tick += 1;
                    let shot = step(&mut bot, &sim);
                    if start == 0 {
                        assert!(shot.use_click);
                    } else {
                        assert!(!shot.use_click && !shot.use_hold && shot.forward > 0.);
                        assert_eq!(bot.state, "loaded_approach");
                    }
                }
                sim.tick += 1;
                match opening {
                    "drop" => sim.entities[0].blocking = false,
                    "timeout" => sim.tick += 19,
                    "damage" => sim.entities[0].health = Some(17.),
                    _ => sim.entities.push(EntityInfo {
                        id: 9,
                        pos: Vec3::new(0.5, 64., 5.),
                        height: 1.8,
                        width: 0.6,
                        alive: true,
                        is_player: true,
                        ..Default::default()
                    }),
                }
                let c = step(&mut bot, &sim);
                assert_eq!(c.use_click, opening != "bystander", "{mode} {opening}");
                assert!(!c.use_hold && !c.attack_click);
            }
        }
    }

    #[test]
    fn skipped_load_frame_and_lost_aim_do_not_fire_a_loaded_bolt() {
        let (mut sim, mut bot) = setup(11.);
        sim.give(0, "crossbow", 1);
        sim.give(1, "arrow", 5);
        sim.entities[0].is_player = true;
        bot.configure(Some("legit"), Some("crossbow")).unwrap();
        assert!(step(&mut bot, &sim).use_hold);
        sim.tick = 29;
        for tick in [29, 29, 30] {
            sim.tick = tick;
            sim.yaw = if tick == 30 { 160. } else { 0. };
            let c = step(&mut bot, &sim);
            assert!(!c.use_hold && !c.use_click);
        }
        sim.tick = 31;
        sim.yaw = 0.;
        sim.entities[0].pos.z = 3.7;
        assert!(step(&mut bot, &sim).use_click);
    }

    #[test]
    fn shield_chases_after_a_swing_unless_the_next_impact_is_pending() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(5.9);
            sim.give(0, "diamond_sword", 1);
            sim.give(40, "shield", 1);
            sim.entities[0].is_player = true;
            sim.entities[0].vel.z = 0.2;
            bot.configure(Some(mode), Some("shield")).unwrap();
            assert!(step(&mut bot, &sim).use_hold);
            bot.last_swing_tick = Some(1);
            sim.tick = 5;
            sim.entities[0].pos.z += 1.;
            let c = step(&mut bot, &sim);
            assert!(c.forward > 0. && c.sprint && !c.use_hold);
            sim.tick += 1;
            sim.entities[0].main_hand = Some("minecraft:crossbow".into());
            assert!(step(&mut bot, &sim).use_hold);
            sim.entities[0].main_hand = None;
            bot.tactics.incoming_at = Some(14);
            sim.tick += 1;
            assert!(step(&mut bot, &sim).use_hold);
        }
    }

    #[test]
    fn rush_interrupts_an_early_draw_but_preserves_a_nearly_loaded_bolt() {
        for mode in ["legit", "insane"] {
            for tick in [5, 24] {
                let (mut sim, mut bot) = setup(8.);
                sim.give(0, "crossbow", 1);
                sim.give(1, "iron_sword", 1);
                sim.give(2, "arrow", 8);
                sim.entities[0].is_player = true;
                bot.configure(Some(mode), Some("crossbow")).unwrap();
                assert!(step(&mut bot, &sim).use_hold);
                sim.tick = tick;
                sim.entities[0].pos.z -= 1.5;
                sim.entities[0].vel.z = -0.28;
                let c = step(&mut bot, &sim);
                assert_eq!(c.select, (tick == 5).then_some(1));
                assert_eq!(c.use_hold, tick == 24);
            }
        }
    }

    #[test]
    fn guard_releases_for_food_and_finishes_only_an_observed_late_bite() {
        for mode in ["legit", "insane"] {
            for (elapsed, using, finish) in [(8, true, false), (27, false, false), (27, true, true)] {
                let (mut sim, mut bot) = setup(7.);
                sim.health = 10.;
                sim.give(0, "diamond_sword", 1);
                sim.give(1, "golden_apple", 1);
                sim.give(40, "shield", 1);
                sim.entities[0].is_player = true;
                bot.configure(Some(mode), Some("shield")).unwrap();
                let mut s = sim.snapshot();
                s.using_item = true;
                s.blocking = true;
                let c = bot.tick(&s, &sim.world, &TrustAlice).unwrap();
                assert_eq!(c.select, Some(1));
                assert!(!c.use_hold && c.forward < 0.);
                sim.tick = 1;
                sim.selected = 1;
                assert!(step(&mut bot, &sim).use_hold);
                sim.tick += elapsed;
                sim.entities[0].pos.z = 3.5;
                let mut s = sim.snapshot();
                s.using_item = using;
                let c = bot.tick(&s, &sim.world, &TrustAlice).unwrap();
                assert_eq!(bot.tactics.action == "recover" && c.use_hold, finish);
                assert_eq!(bot.tactics.meals, 0);
            }
        }
    }

    #[test]
    fn shield_closes_against_visible_melee_and_lowers_during_final_recharge() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(7.);
            sim.give(0, "diamond_sword", 1);
            sim.give(40, "shield", 1);
            sim.entities[0].is_player = true;
            sim.entities[0].main_hand = Some("minecraft:diamond_axe".into());
            bot.configure(Some(mode), Some("shield")).unwrap();
            let c = step(&mut bot, &sim);
            assert!(c.forward > 0. && c.sprint && !c.use_hold);
            bot.last_swing_tick = Some(0);
            sim.entities[0].pos.z = 3.3;
            for (tick, charge, block) in [(8, 0.65, true), (10, 0.82, false), (11, 0.9, false)] {
                sim.tick = tick;
                let mut s = sim.snapshot();
                s.attack_strength = charge;
                let c = bot.tick(&s, &sim.world, &TrustAlice).unwrap();
                assert_eq!(c.use_hold, block);
                assert!(!c.attack_click);
            }
            sim.tick = 13;
            assert!(step(&mut bot, &sim).attack_click);
        }
    }

    #[test]
    fn rush_keeps_a_charged_sword_even_after_confirmed_bolt_damage() {
        for mode in ["legit", "insane"] {
            let (mut sim, mut bot) = setup(8.);
            sim.give(0, "crossbow", 1);
            sim.give(1, "iron_sword", 1);
            sim.give(2, "arrow", 20);
            sim.entities[0].is_player = true;
            bot.configure(Some(mode), Some("crossbow")).unwrap();
            step(&mut bot, &sim);
            sim.selected = 1;
            sim.tick = 4;
            sim.entities[0].pos.z -= 0.9;
            bot.tactics.draw = None;
            bot.tactics.last_bolt = Some((0, 20.));
            let c = step(&mut bot, &sim);
            assert!(c.select.is_none() && c.forward > 0. && !c.use_hold);
            sim.tick += 1;
            sim.entities[0].pos.z -= 0.2;
            sim.entities[0].health = Some(14.);
            assert!(step(&mut bot, &sim).select.is_none());
            assert!(bot.tactics.last_bolt.is_none());
            sim.tick += 1;
            sim.entities[0].pos.z += 0.3;
            assert!(step(&mut bot, &sim).select.is_none());
        }
    }

    #[test]
    fn wounded_crossbow_and_healthy_guard_break_the_six_block_standoff() {
        for mode in ["legit", "insane"] {
            for (wounded, hp) in [(4.88, 13.8), (4.88, 20.), (1.1, 20.)] {
                let (mut a, mut one) = setup(5.86);
                let (mut b, mut two) = setup(5.86);
                b.pos = a.entities[0].pos;
                b.yaw = 180.;
                a.health = wounded;
                b.health = hp;
                a.give(0, "crossbow", 1);
                a.give(1, "iron_sword", 1);
                a.give(2, "arrow", 20);
                a.selected = 1;
                b.give(0, "diamond_sword", 1);
                b.give(40, "shield", 1);
                one.configure(Some(mode), Some("crossbow")).unwrap();
                two.configure(Some(mode), Some("shield")).unwrap();
                for sim in [&mut a, &mut b] {
                    sim.entities[0].is_player = true;
                    sim.entities[0].kind = "minecraft:player".into();
                }
                for tick in 0..100 {
                    a.entities[0].pos = b.pos;
                    a.entities[0].health = Some(b.health);
                    a.entities[0].blocking = b.blocking;
                    b.entities[0].pos = a.pos;
                    b.entities[0].health = Some(a.health);
                    let ca = step(&mut one, &a);
                    let cb = step(&mut two, &b);
                    if tick == 0 {
                        assert!(ca.forward < 0. && cb.use_hold);
                    }
                    a.apply(&ca);
                    b.apply(&cb);
                    if !a.attacks.is_empty() && !b.attacks.is_empty() { break; }
                }
                for sim in [&a, &b] {
                    assert!(sim.attacks.iter().any(|(_, id)| *id == Some(1)),
                            "{mode} {hp} {:?} {:?}", a.pos, b.pos);
                }
            }
        }
    }
}
