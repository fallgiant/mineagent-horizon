//! A missing drop does not make a working fortress spawner a spent landmark.
//! A sighting near a visible cage can start a screened watch but never renew it.
use super::*;
pub(in crate::endgame) mod trench;
mod withdraw;

pub(in crate::endgame) struct Farm {
    cage: BlockPos,
    uuid: String,
    engaged: u64,
    waiting: Option<u64>,
    airborne: Option<u64>,
    unreachable: Option<u64>,
    screen_only: bool,
    walks: u8,
    angles: Vec<BlockPos>,
    bank_orders: u8,
    bank_walks: u8,
    bank_next: u64,
    settled_arrow: Option<(i32, Vec3, u64)>,
    withdrawal: withdraw::Exit,
    next_angle: u64,
}

fn supported(w: &dyn BlockView, p: BlockPos) -> bool {
    w.block(p).is_some_and(|b| b.id == "spawner")
        && [p.down(), p.down().down()]
            .into_iter()
            .any(|q| masonry(w, q) && connected(w, q))
}

fn deck(w: &dyn BlockView, p: BlockPos) -> bool {
    masonry(w, p.down())
        && connected(w, p.down())
        && dry(w, p)
        && protected_deck(w, p)
        && [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .all(|(x, z)| {
                let side = p.offset(x, 0, z);
                [side.down(), side, side.up()].into_iter().all(|q| {
                    w.block(q).is_some_and(|b| {
                        b.fluid == Fluid::None
                            && !matches!(b.id.as_str(), "fire" | "soul_fire" | "magma_block")
                    })
                })
            })
}

impl Endgame {
    // Preserve a hard-won retreat through the next salvo. A generic
    // exploration leg can otherwise run back into the firing lane before
    // the shield warms up or the meal controller observes a safe gap.
    pub(in crate::endgame) fn keep_blaze_gap(&mut self, s: &Snapshot, w: &dyn BlockView) -> bool {
        if s.health >= 15. || s.food >= 18 {
            self.blaze_rest = None;
            return false;
        }
        if !s.integrated || !s.in_world || s.dead || s.creative || !s.on_ground
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || s.in_lava || s.in_water || s.on_fire || s.vehicle.is_some() || s.gliding
            || s.offhand_cooldown || !s.offhand().is_some_and(|i| i.short() == "shield"
                && i.count > 0 && i.durability_left().is_none_or(|n| n > 0))
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || !s.inventory.iter().take(36).flatten().any(|i| i.count > 0
                && (i.short().starts_with("cooked_") || matches!(i.short(), "bread" | "golden_carrot" | "baked_potato")))
            || !dry(w, s.feet())
        {
            return false;
        }
        let mut caster = None;
        for e in s.entities.iter().filter(|e| e.alive && e.health != Some(0.)) {
            if e.is_player || e.short_kind() == "player" || !e.pos.is_finite() { return false; }
            let d = e.pos.distance_sqr(s.pos);
            if e.short_kind() == "blaze" && d <= 48. * 48. {
                if caster.is_some() || !(225.0..=1024.0).contains(&d)
                    || !crate::combat::line_of_sight(w, s.eye(), e.eye())
                { return false; }
                caster = Some(e.id);
            } else if e.short_kind() != "small_fireball"
                && (e.targeting_me || e.fuse_lit || e.hostile && d <= 24. * 24.)
            {
                return false;
            }
        }
        let Some(id) = caster else { return false; };
        if self.blaze_rest.is_none_or(|(old, _)| old != id) {
            self.blaze_rest = Some((id, s.tick));
        }
        self.blaze_rest.is_some_and(|(_, start)| s.tick.saturating_sub(start) < 240)
    }

    // Only previously observed, still supported spawners may constrain a
    // post-hunt route. Do not scan hidden blocks for an unseen landmark.
    pub(crate) fn hunted_spawner(&self, w: &dyn BlockView) -> Option<BlockPos> {
        let cage = self.blaze_farm.as_ref()?.cage;
        supported(w, cage).then_some(cage)
    }


    // A moving blaze can leave the spawner's search square between
    // observation and engagement. A second order on the same mob must
    // neither erase this evidence nor restart a spent watch.
    pub(in crate::endgame) fn arm_blaze(&mut self, s: &Snapshot, w: &dyn BlockView, action: &Step) {
        if let Some(farm) = self.blaze_farm.as_mut()
            && action.1.s("uuid") == Some(farm.uuid.as_str())
        {
            // This is a new combat order, not a voluntary release.
            // Keep the engagement deadline, walk count and wait budget.
            farm.screen_only = false;
            farm.unreachable = None;
            return;
        }
        self.blaze_farm = Farm::armed(s, w, action);
    }

    // Consume only a real, recently tracked hunt. Last position can
    // help locate a *visible* spawner, never authorize chasing a stale
    // entity. A knockback into a trench can put the last observation
    // one block below deck (two below the spawner).
    pub(in crate::endgame) fn finish_blaze(&mut self, s: &Snapshot, w: &dyn BlockView, old: &Hunt) {
        if !s.integrated
            || !s.in_world
            || s.creative
            || s.dead
            || !s.on_ground
            || s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || old.dimension != s.dimension
            || old.kind != "blaze"
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            || old.uuid.is_empty()
            || s.tick.checked_sub(old.seen).is_none_or(|age| age > 180)
            || s.count("blaze_rod") != old.stock
            || !old.at.is_finite()
            || old.at.distance_sqr(s.pos) > 12. * 12.
        {
            return;
        }
        // The pursuit can outlive both watch timers and finish on dry
        // natural footing just beyond the deck. A confirmed death ends
        // that pursuit. Spend this consumed hunt once on a new spawn
        // interval, only after independently verifying the cage again.
        // stage() still requires a checked, edit-free walk back to masonry.
        if old.confirmed_death
            && s.entity_by_uuid(&old.uuid).is_none_or(|e| !e.alive)
            && dry(w, s.feet()) && protected_deck(w, s.feet())
            && !piglin_exposure(s, s.feet())
            && let Some(fresh) = Farm::scan(s, w, old.at.block(), &old.uuid, true, old.seen)
        {
            self.blaze_farm = Some(fresh);
            return;
        }
        if !deck(w, s.feet()) {
            return;
        }
        if let Some(farm) = self.blaze_farm.as_mut().filter(|f| f.uuid == old.uuid) {
            // A still-living target is subject to the existing attack
            // cooldown. Re-stage behind cover rather than pursue it.
            farm.screen_only = true;
            return;
        }
        self.blaze_farm = Farm::scan(s, w, old.at.block(), &old.uuid, true, old.seen);
    }

    // After rod pickup a nearby active blaze can prevent a safe gold
    // approach. Clear a single exposed attacker before scouting away.
    // Never initiate a new fortress search or follow one over a trench.
    pub(in crate::endgame) fn defend_deck(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        self.remember_rod(s, w);
        if !s.integrated || !s.in_world || s.dead || s.creative
            || !s.on_ground || s.in_lava || s.in_water || s.on_fire || s.using_item
            || !s.health.is_finite() || s.food < 16 || s.screen_open || s.menu.is_some()
            || s.count("blaze_rod") + s.count("blaze_powder") == 0
            || !s.offhand().is_some_and(|it| it.short() == "shield") || s.offhand_cooldown
            || s.players.iter().any(|(id,_)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
            || s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
            || self.hunt.as_ref().is_some_and(|h| h.kind == "enderman")
        { return None; }
        // A recovering player can already scout at eight health. Use that
        // window for a verified quiet retreat instead of a random survey
        // toward the entry gate. Combat still requires its full reserve.
        if (s.health >= 15. || (s.health >= 8. && s.food >= 18))
            && let Some(step) = self.leave_cage(s, w)
        {
            return Some(step);
        }
        if s.tick < self.next_deck_defense || s.health < 15. || !deck(w, s.feet()) { return None; }
        let mut hostiles = s.entities.iter().filter(|e| e.alive && (e.hostile || e.targeting_me)
            && e.pos.distance_sqr(s.pos) <= 12. * 12.);
        let e = hostiles.next()?;
        if hostiles.next().is_some() || e.short_kind() != "blaze"
            || e.pos.distance_sqr(s.pos) > 36. || !safe_chase(s, w, e) || drop_risk(s, w, e.pos)
        { return None; }
        let mut step = fight(s, "blaze", Some(&e.uuid), None)?;
        let farm = Farm::armed(s, w, &step)?;
        step.1.set("seconds", 6);
        self.record_hunt(s, "blaze", &step)?;
        self.blaze_farm = Some(farm);
        self.next_deck_defense = s.tick.saturating_add(300);
        Some(step)
    }
}

// Only the campaign's own one-shot spawner hunt can be released. The
// combat controller remains free to block projectiles or defend itself.
impl Endgame {
    pub(crate) fn release_blaze(&mut self, s: &Snapshot, w: &dyn BlockView, uuid: &str) -> bool {
        let Some(farm) = self.blaze_farm.as_mut() else {
            return false;
        };
        if s.dimension.trim_start_matches("minecraft:") != "the_nether"
            || !s.in_world
            || s.dead
            || !s.integrated
            || !s.on_ground
            || s.in_lava
            || s.on_fire
            || s.health <= 10.
            || s.hurt_time > 0
            || farm.uuid != uuid
            || s.pos.distance_sqr(farm.cage.center()) > 16. * 16.
            || !self
                .hunt
                .as_ref()
                .is_some_and(|h| h.kind == "blaze" && h.uuid == uuid)
        {
            return false;
        }
        let Some(e) = s.entity_by_uuid(uuid).filter(|e| {
            e.alive && e.health != Some(0.) && e.short_kind() == "blaze" && e.pos.is_finite()
        }) else {
            return false;
        };
        if !deck(w, s.feet()) || !supported(w, farm.cage) {
            return false;
        }
        // A hit can push a valid target off the deck during the order.
        // Stop immediately above lava. Allow ordinary short flights over
        // solid ground to settle before giving up a live pursuit.
        let mut molten = false;
        for depth in 0..=5 {
            let Some(b) = w.block(e.pos.block().offset(0, -depth, 0)) else {
                break;
            };
            if b.is_lava() {
                molten = true;
                break;
            }
            if !b.passable() {
                break;
            }
        }
        if !molten {
            // Full chase proof is costlier than the column check and is
            // only needed for the sustained-hover timer.
            if farm.unreachable.is_none() && (s.tick.saturating_sub(farm.engaged) % 4) != 0 {
                return false;
            }
            if e.pos.distance_sqr(s.pos) < 9. || safe_chase(s, w, e) {
                farm.unreachable = None;
                return false;
            }
            if s.tick
                .saturating_sub(*farm.unreachable.get_or_insert(s.tick))
                < 20
            {
                return false;
            }
        }
        farm.screen_only = true;
        true
    }
}

// Prefer a drop lane that still has a floor after ordinary knockback.
// This is a tie-break between already authorized, reachable targets.
pub(in crate::endgame) fn drop_risk(s: &Snapshot, w: &dyn BlockView, pos: Vec3) -> bool {
    let dir = pos.sub(s.pos).horizontal().normalize();
    [1., 2.].into_iter().any(|d| {
        let p = pos.add(dir.scale(d)).block();
        ![p, p.down(), p.up()].into_iter().any(|q| dry(w, q))
    })
}

impl Farm {
    pub(in crate::endgame) fn released(&self, uuid: &str) -> bool {
        self.screen_only && self.uuid == uuid
    }

    pub(in crate::endgame) fn armed(
        s: &Snapshot,
        w: &dyn BlockView,
        action: &Step,
    ) -> Option<Self> {
        let e = s.entity_by_uuid(action.1.s("uuid")?)?;
        Self::near(s, w, e, false)
    }

    pub(in crate::endgame) fn sighted(
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<Self> {
        if !s.integrated || !deck(w, s.feet()) {
            return None;
        }
        let e = s.entities.iter().find(|e| {
            e.short_kind() == "blaze"
                && e.alive
                && e.health != Some(0.)
                && !e.custom_named
                && !e.is_player
                && !e.tamed
                && !e.uuid.trim().is_empty()
                && skip != Some(e.uuid.as_str())
                && e.pos.distance_sqr(s.pos) <= 144.
                && sight(w, s.eye(), e.eye(), None)
        })?;
        Self::near(s, w, e, true)
    }

    fn near(
        s: &Snapshot,
        w: &dyn BlockView,
        e: &crate::snapshot::EntityInfo,
        screen_only: bool,
    ) -> Option<Self> {
        if e.short_kind() != "blaze" || !e.pos.is_finite() || !s.on_ground {
            return None;
        }
        Self::scan(s,w,e.pos.block(),&e.uuid,screen_only,s.tick)
    }

    fn scan(s: &Snapshot, w: &dyn BlockView, origin: BlockPos, uuid: &str,
            screen_only: bool, engaged: u64) -> Option<Self> {
        // At most 486 probes on a handoff, never every combat tick.
        for dy in [0, 1, -1, -2, -3, 2] {
            for dx in -4..=4 {
                for dz in -4..=4 {
                    let cage = origin.offset(dx, dy, dz);
                    if cage.center().distance_sqr(s.pos) <= 16. * 16.
                        && supported(w, cage)
                        && visible(w, s, cage)
                    {
                        return Some(Self {
                            cage,
                            uuid: uuid.into(),
                            engaged,
                            waiting: None,
                            airborne: None,
                            unreachable: None,
                            screen_only,
                            walks: 0,
                            angles: Vec::new(),
                            bank_orders: 0,
                            bank_walks: 0,
                            bank_next: 0,
                            settled_arrow: None,
                            withdrawal: Default::default(),
                            next_angle: 0,
                        });
                    }
                }
            }
        }
        None
    }

    // A recently witnessed cage and the same live entity may justify
    // previewing another dry deck angle through a temporary obstruction.
    // Eligibility to fight still requires sight from the actual landing.
    pub(super) fn nearby_target(
        &self,
        s: &Snapshot,
        w: &dyn BlockView,
        e: &crate::snapshot::EntityInfo,
    ) -> bool {
        s.integrated
            && !s.creative
            && s.health >= 16.
            && s.food >= 16
            && s.hurt_time == 0
            && s.damage_taken == 0.
            && s.tick
                .checked_sub(self.engaged)
                .is_some_and(|age| age <= 1800)
            && e.uuid == self.uuid
            && e.pos.distance_sqr(self.cage.center()) <= 64.
            && (s.pos.y - e.pos.y).abs() <= 1.5
            && supported(w, self.cage)
            && [0, 1, -1]
                .into_iter()
                .any(|dy| dry(w, e.pos.block().offset(0, dy, 0)))
    }

    // One living blaze above a trench can occupy the cage indefinitely.
    // Try two distinct lines of sight from the deck while the original
    // watch is live. A vantage is never an attack or a drop destination.
    fn change_angle(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        e: &crate::snapshot::EntityInfo,
    ) -> Option<Step> {
        if !self.screen_only
            || self.uuid != e.uuid
            || !s.integrated
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || s.health < 18.
            || s.food < 17
            || s.using_item && !s.blocking
            || s.offhand_cooldown
            || !s
                .offhand()
                .is_some_and(|i| i.short() == "shield" && i.durability_left().is_none_or(|d| d > 8))
            || !deck(w, s.feet())
            || !supported(w, self.cage)
            || e.pos.distance_sqr(self.cage.center()) > 64.
            || (e.pos.y - s.pos.y).abs() > 1.5
            || safe_chase(s, w, e)
            || s.entities
                .iter()
                .any(|other| other.alive && (other.is_player || other.short_kind() == "player"))
            || s.players
                .iter()
                .any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
        {
            return None;
        }
        let current = e.pos.distance_sqr(s.pos);
        if current < 36. || s.tick.saturating_sub(self.waiting?) < 120 {
            return None;
        }
        // Give the normal idle shield controller time to cover one volley
        // and let the target float back onto land. A fresh safe chase
        // always runs before this code on every policy handoff.
        if self.angles.last() == Some(&s.feet()) && s.tick < self.next_angle {
            return Some(observe());
        }
        if self.angles.len() >= 2
            || s.tick < self.next_angle
            || s.entities.iter().any(|other| {
                other.alive && matches!(other.short_kind(), "small_fireball" | "fireball" | "arrow")
            })
        {
            return None;
        }
        self.next_angle = s.tick.saturating_add(60);
        let mut candidates = Vec::new();
        let feet = s.feet();
        for dx in -6..=6 {
            for dz in -6..=6 {
                let p = BlockPos::new(self.cage.x + dx, feet.y, self.cage.z + dz);
                let gap = e.pos.distance_sqr(p.bottom_center());
                if !(36.0..=81.0).contains(&gap)
                    || !(9..=121).contains(&p.dist_sqr(feet))
                    || !(12..=64).contains(&p.dist_sqr(self.cage))
                    || self.angles.iter().any(|q| q.dist_sqr(p) < 16)
                    || !deck(w, p)
                    || piglin_exposure(s, p)
                    || !sight(
                        w,
                        p.bottom_center().add(Vec3::new(0., 1.6, 0.)),
                        e.eye(),
                        None,
                    )
                    || ![(1, 0), (-1, 0), (0, 1), (0, -1)]
                        .into_iter()
                        .all(|(x, z)| dry(w, p.offset(x, 0, z)))
                {
                    continue;
                }
                let dir = p.center().sub(e.pos).horizontal().normalize();
                let same = dir.dot(s.pos.sub(e.pos).horizontal().normalize()) > 0.91;
                if same && current < gap + 25. {
                    continue;
                }
                candidates.push((same, (gap as i32 - 49).abs(), p.dist_sqr(feet), p));
            }
        }
        candidates.sort_unstable();
        for (_, _, _, p) in candidates.into_iter().take(4) {
            // Only level, reversible steps on broad fortress masonry.
            // Keep both the old deck and the new one between us and lava.
            if let Some(walk) = checked_leg(s, w, p, false, |route| {
                route.moves.len() <= 12
                    && route.moves.iter().all(|m| {
                        m.to.y == feet.y
                            && deck(w, m.to)
                            && !near_piglin(s, m.to, false)
                            && e.pos.distance_sqr(m.to.bottom_center()) >= 25.
                    })
            }) {
                self.angles.push(p);
                self.next_angle = s.tick.saturating_add(160);
                return Some(walk);
            }
        }
        None
    }

    pub(in crate::endgame) fn stage(
        &mut self,
        s: &Snapshot,
        w: &dyn BlockView,
        skip: Option<&str>,
    ) -> Option<Step> {
        if (!self.screen_only && skip == Some(self.uuid.as_str()))
            || s.tick.checked_sub(self.engaged)? > 20 * 90
            || s.tick.checked_sub(*self.waiting.get_or_insert(s.tick))? > 20 * 53
            || !s.on_ground
            || s.dead
            || s.health <= 10.
            || s.food <= 6
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || s.in_water
            || s.in_lava
            || s.on_fire
            || s.vehicle.is_some()
            || !s.pos.is_finite()
            || s.pos.distance_sqr(self.cage.center()) > 20. * 20.
            || !supported(w, self.cage)
            || !dry(w, s.feet())
            || !s
                .inventory
                .iter()
                .flatten()
                .any(|i| i.short().ends_with("_sword") || i.short().ends_with("_axe"))
        {
            return None;
        }
        let mut hovering = None;
        for e in &s.entities {
            if !e.alive
                || e.health == Some(0.)
                || !(e.hostile
                    || e.targeting_me
                    || e.is_player
                    || e.fuse_lit
                    || e.short_kind() == "blaze")
                || e.pos.distance_sqr(s.pos) > 14. * 14.
                    && e.pos.distance_sqr(self.cage.center()) > 12. * 12.
            {
                continue;
            }
            if e.short_kind() != "blaze"
                || e.custom_named
                || e.tamed
                || e.is_player
                || e.uuid.is_empty()
                || !e.pos.is_finite()
                || (e.uuid == self.uuid || Some(e.uuid.as_str()) == skip)
                    && !(self.screen_only && e.uuid == self.uuid)
                || hovering.is_some()
            {
                return None;
            }
            hovering = Some(e);
        }
        if let Some(e) = hovering
            && let Some(step) = self.change_angle(s,w,e)
        {
            return Some(step);
        }
        // Never stand under fire waiting for a flying mob to come down.
        // Seek a screened stance behind the cage or masonry, with no new
        // attack permission. Ordinary pursuit runs first on every replan.
        let sheltered = |p: BlockPos| {
            hovering.is_none_or(|e| {
                let ray = e.eye().sub(p.bottom_center().add(Vec3::new(0., 1.5, 0.)));
                e.pos.distance_sqr(p.bottom_center()) >= 16.
                    && (1..32).any(|i| {
                        let q = e.eye().sub(ray.scale(f64::from(i) / 32.)).block();
                        w.block(q).is_some_and(|b| {
                            b.full() && b.standable() && !b.falls && b.fluid == Fluid::None
                        })
                    })
            })
        };
        let screened = self.screen_only && sheltered(s.feet());
        if !screened
            && hovering.is_some()
            && s.tick.checked_sub(*self.airborne.get_or_insert(s.tick))? > 20 * 8
        {
            return None;
        }
        if (16.0..=100.0).contains(&s.pos.distance_sqr(self.cage.center()))
            && deck(w, s.feet())
            && sheltered(s.feet())
            && !piglin_exposure(s, s.feet())
        {
            return Some(observe());
        }
        // An airborne chase can spend all three flanks. Allow exactly
        // one final screened return to the deck after the sky clears.
        let limit = if hovering.is_none() && self.airborne.is_some() { 4 } else { 3 };
        if self.walks >= limit {
            return None;
        }
        let mut candidates = Vec::new();
        for r in [4, 6, 8] {
            for (x, z) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                for dy in [-1, 0] {
                    let p = self.cage.offset(x * r, dy, z * r);
                    if p != s.feet()
                        && p.dist_sqr(self.cage) <= 100
                        && deck(w, p)
                        && !piglin_exposure(s, p)
                    {
                        let exposed = !sheltered(p);
                        // Open deck: keep moving across its line of fire, not
                        // into the mob or off the deck to a distant landmark.
                        if exposed
                            && (p.dist_sqr(s.feet()) > 64
                                || p.dist_sqr(s.feet()) < 9
                                || hovering
                                    .is_some_and(|e| e.pos.distance_sqr(p.bottom_center()) < 25.))
                        {
                            continue;
                        }
                        candidates.push((exposed, p.dist_sqr(s.feet()), p));
                    }
                }
            }
        }
        // A narrow deck may offer a single shielded lane directly
        // behind a one-block plinth. Check the loaded line through it.
        if self.screen_only
            && let Some(e) = hovering
        {
            let away = self.cage.center().sub(e.eye()).horizontal().normalize();
            for r in [4., 5., 6., 7., 8.] {
                let p = self.cage.center().add(away.scale(r)).block().down();
                if p != s.feet() && deck(w, p) && !piglin_exposure(s, p) && sheltered(p) {
                    candidates.push((false, p.dist_sqr(s.feet()), p));
                }
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        for (_, _, p) in candidates.into_iter().take(4) {
            let walk = if let Some(e) = hovering {
                checked_leg(s, w, p, false, |route| {
                    route.moves.len() <= 12
                        && route.moves.iter().all(|m| {
                            deck(w, m.to)
                                && !near_piglin(s, m.to, false)
                                && e.pos.distance_sqr(m.to.bottom_center()) >= 16.
                        })
                })
            } else {
                outbound_leg(s, w, p)
            };
            if let Some(step) = walk
                && step.1.i("x") == Some(p.x.into())
                && step.1.i("y") == Some(p.y.into())
                && step.1.i("z") == Some(p.z.into())
            {
                self.walks += 1;
                return Some(step);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    use crate::snapshot::{EntityInfo, Item};

    fn deck_hunt(x: i32, z: i32) -> (Snapshot, GridWorld, BlockPos) {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.on_ground = true;
        s.inventory[0] = Some(Item::new("iron_sword", 1));
        let mut w = sim.world;
        for a in -12..=12 {
            for b in -12..=12 {
                w.set(s.feet().offset(a, -1, b), "nether_bricks");
            }
        }
        let cage = s.feet().offset(5 * x - z, 1, 5 * z + x);
        w.set(cage.down(), "nether_bricks");
        w.set(cage, "spawner");
        s.entities.push(EntityInfo {
            id: 77,
            uuid: "first".into(),
            kind: "minecraft:blaze".into(),
            height: 1.8,
            width: 0.6,
            alive: true,
            hostile: true,
            health: Some(20.),
            pos: s.feet().offset(3 * x, 0, 3 * z).bottom_center(),
            ..Default::default()
        });
        (s, w, cage)
    }

    #[test]
    fn wounded_hunter_keeps_the_gap_for_one_salvo_without_a_new_approach() {
        for (x, z) in [(1,0), (-1,0), (0,1), (0,-1)] {
            let (mut s, w, _) = deck_hunt(x, z);
            s.health = 6.6;
            s.food = 16;
            s.integrated = true;
            s.inventory[1] = Some(Item::new("cooked_beef", 9));
            s.inventory[crate::snapshot::OFFHAND] = Some(Item::new("shield",1));
            s.entities[0].pos = s.feet().offset(18*x, 0, 18*z).bottom_center();
            let mut bot = Endgame::default();
            assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
            let mut danger = s.clone();
            danger.entities[0].pos = danger.feet().offset(10*x, 0, 10*z).bottom_center();
            assert!(!bot.keep_blaze_gap(&danger, &w));
            let mut no_meal = s.clone();
            no_meal.inventory[1] = None;
            assert!(!bot.keep_blaze_gap(&no_meal, &w));
            let mut no_shield = s.clone();
            no_shield.offhand_cooldown = true;
            assert!(!bot.keep_blaze_gap(&no_shield, &w));
            s.tick += 239;
            assert!(bot.keep_blaze_gap(&s, &w));
            s.tick += 1;
            assert!(!bot.keep_blaze_gap(&s, &w));
            s.health = 18.;
            assert!(!bot.keep_blaze_gap(&s, &w));
        }
    }

    #[test]
    fn pearl_handoff_defends_one_open_deck_without_restarting_a_hunt_loop() {
        for (dx, dz) in [(1,0),(-1,0),(0,1),(0,-1)] {
            let (mut s, mut w, _) = deck_hunt(dx, dz);
            s.integrated = true;
            s.inventory[1] = Some(Item::new("blaze_rod",1));
            s.inventory[crate::snapshot::OFFHAND] = Some(Item::new("shield",1));
            let mut bot = Endgame::default();
            let step = bot.defend_deck(&s, &w).unwrap();
            assert_eq!(step.0,"combat.start_entity");
            assert_eq!(step.1.i("seconds"),Some(6));
            assert!(bot.defend_deck(&s, &w).is_none());
            s.tick += 301;
            s.health = 10.;
            assert!(bot.defend_deck(&s, &w).is_none());
            s.health = 20.;
            let mut other = s.entities[0].clone();
            other.id += 1;
            s.entities.push(other);
            assert!(bot.defend_deck(&s, &w).is_none());
            s.entities.pop();
            w.set(s.feet().offset(2*dx,-1,2*dz),"lava");
            assert!(bot.defend_deck(&s, &w).is_none());
        }
    }

    #[test]
    fn knockback_across_a_trench_ends_only_the_confirmed_hunt_and_keeps_the_cage() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, cage) = deck_hunt(x, z);
            s.integrated = true;
            let mut bot = Endgame::default();
            let (tool, _) = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "combat.start_entity");
            assert!(!bot.release_blaze(&s, &w, "first"));
            let pit = s.feet().offset(8 * x, 0, 8 * z);
            w.set(pit.down(), "lava");
            s.entities[0].pos = pit.up().bottom_center();
            assert!(!bot.release_blaze(&s, &w, "different"));
            assert!(bot.release_blaze(&s, &w, "first"));
            s.tick += 1;
            let (tool, args) = bot.acquire(&s, &w, "blaze").unwrap();
            let farm = bot.blaze_farm.as_ref().unwrap();
            assert_eq!(farm.cage, cage);
            assert!(farm.screen_only);
            assert_eq!(s.count("blaze_rod"), 0);
            if tool == "baritone.goto" {
                assert_eq!(farm.walks, 1);
                assert_eq!(args.b("allowBreak"), Some(false));
                assert_eq!(args.b("allowPlace"), Some(false));
            } else {
                assert_eq!(tool, "game.get_state");
                assert!(farm.waiting.is_some());
            }
            s.tick += 60;
            s.entities[0].pos = s.feet().offset(3 * x, 0, 3 * z).bottom_center();
            assert_eq!(
                bot.acquire(&s, &w, "blaze").unwrap().1.s("uuid"),
                Some("first")
            );
        }
    }

    #[test]
    fn screened_trench_watch_tries_a_visible_deck_angle_then_rechecks_the_blaze() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, cage) = deck_hunt(x, z);
            s.integrated = true;
            s.inventory[40] = Some(Item::new("shield", 1));
            let mut farm = Farm::sighted(&s, &w, None).unwrap();
            farm.waiting = Some(10);
            farm.walks = 3;
            farm.airborne = Some(10);
            s.tick = 410;
            let cell = |a: i32, b: i32| cage.offset(a * x - b * z, -1, a * z + b * x);
            s.pos = cell(-6, 6).bottom_center();
            for i in -7..=-3 {
                for y in 0..=1 {
                    w.set(cell(i, 5).offset(0, y, 0), "nether_bricks");
                }
            }
            for i in 3..=5 {
                for j in -4..=0 {
                    w.set(cell(i, j).down(), "lava");
                }
            }
            s.entities[0].pos = cell(4, -1).down().bottom_center();
            assert!(!sight(&w, s.eye(), s.entities[0].eye(), None));
            assert!(!safe_chase(&s, &w, &s.entities[0]));
            let (tool, args) = farm.stage(&s, &w, None).expect("first deck angle");
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let p = farm.angles[0];
            assert!(deck(&w, p));
            s.pos = p.bottom_center();
            s.tick += 65;
            assert!(sight(&w, s.eye(), s.entities[0].eye(), None));
            assert!(!safe_chase(&s, &w, &s.entities[0]));
            assert_eq!(farm.stage(&s, &w, None).unwrap().0, "game.get_state");
            s.tick += 100;
            if let Some(step) = farm.change_angle(&s, &w, &s.entities[0]) {
                assert_eq!(step.0, "baritone.goto");
                assert!(farm.angles[1].dist_sqr(p) >= 16);
                s.tick += 170;
                assert!(farm.change_angle(&s, &w, &s.entities[0]).is_none());
            }
            s.entities[0].pos = s.pos;
            let mut bot = Endgame::default();
            bot.blaze_farm = Some(farm);
            assert_eq!(
                bot.acquire(&s, &w, "blaze").unwrap().0,
                "combat.start_entity"
            );
        }
    }

    #[test]
    fn known_cage_can_restore_a_distant_deck_approach_above_or_below_the_target() {
        for height in [-1, 1] {
            let (mut s, mut w, cage) = deck_hunt(1, 0);
            s.integrated = true;
            let mut bot = Endgame::default();
            bot.blaze_farm = Farm::sighted(&s, &w, None);
            let target = s.entities[0].pos.block();
            if height < 0 {
                w.set(target.down(), "air");
            }
            s.entities[0].pos.y += height as f64;
            s.pos = cage.offset(-16, -1, -1).bottom_center();
            w.set(target.offset(-8, 0, 0), "nether_bricks");
            w.set(target.offset(-8, 1, 0), "nether_bricks");
            w.set(target.offset(-8, 2, 0), "nether_bricks");
            assert!(!sight(&w, s.eye(), s.entities[0].eye(), None));
            assert!(Endgame::default().blaze_landing(&s, &w, None).is_none());
            assert!(bot.blaze_landing(&s, &w, Some("first")).is_none());
            let (landing, (tool, args)) =
                bot.blaze_landing(&s, &w, None).expect("clear lateral deck");
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(landing.y, 64);
            let mut preview = s.clone();
            preview.pos = landing.bottom_center();
            assert!(safe_chase(&preview, &w, &s.entities[0]));
            w.set(cage, "air");
            assert!(bot.blaze_landing(&s, &w, None).is_none());
        }
    }

    #[test]
    fn no_new_angle_without_shield_or_during_volley_or_after_expiry() {
        let (mut s, mut w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        let mut farm = Farm::sighted(&s, &w, None).unwrap();
        farm.waiting = Some(1);
        farm.walks = 3;
        farm.airborne = Some(1);
        s.tick = 221;
        let pit = cage.offset(4, -2, 0);
        w.set(pit, "lava");
        s.entities[0].pos = pit.bottom_center();
        assert!(farm.change_angle(&s, &w, &s.entities[0]).is_none());
        s.inventory[40] = Some(Item::new("shield", 1));
        s.entities.push(EntityInfo {
            alive: true,
            kind: "minecraft:small_fireball".into(),
            ..Default::default()
        });
        assert!(farm.change_angle(&s, &w, &s.entities[0]).is_none());
        s.entities.pop();
        s.tick = 1070;
        assert!(farm.stage(&s, &w, None).is_none());
        assert!(farm.angles.is_empty());
    }

    #[test]
    fn sustained_hover_can_start_a_watch_without_a_kill_but_never_renew_it() {
        let (mut s, w, _) = deck_hunt(1, 0);
        s.integrated = true;
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        s.entities[0].pos.y += 3.;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.tick += 19;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.tick += 1;
        assert!(bot.release_blaze(&s, &w, "first"));
        let mut fresh = Endgame::default();
        let step = fresh.acquire(&s, &w, "blaze").unwrap();
        assert_ne!(step.0, "combat.start_entity");
        assert!(fresh.hunt.is_none());
        let started = fresh.blaze_farm.as_ref().unwrap().engaged;
        s.tick += 1801;
        fresh.acquire(&s, &w, "blaze");
        assert_eq!(fresh.blaze_farm.as_ref().unwrap().engaged, started);
    }

    #[test]
    fn an_unverified_cage_or_exposed_player_cannot_release_a_hunt() {
        let (mut s, mut w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        let pit = s.feet().offset(8, 0, 0);
        w.set(pit.down(), "lava");
        s.entities[0].pos = pit.bottom_center();
        s.on_fire = true;
        assert!(!bot.release_blaze(&s, &w, "first"));
        s.on_fire = false;
        w.set(cage, "air");
        assert!(!bot.release_blaze(&s, &w, "first"));
        assert!(!bot.blaze_farm.unwrap().screen_only);
    }

    #[test]
    fn a_clear_drop_lane_beats_a_nearer_target_at_a_trench() {
        let (mut s, mut w, _) = deck_hunt(1, 0);
        w.set(s.feet().offset(5, -1, 0), "lava");
        let mut other = s.entities[0].clone();
        other.id += 1;
        other.uuid = "dry".into();
        other.pos = s.feet().offset(0, 0, 5).bottom_center();
        assert!(safe_chase(&s, &w, &s.entities[0]));
        assert!(drop_risk(&s, &w, s.entities[0].pos));
        s.entities.push(other);
        let step = Endgame::default().acquire(&s, &w, "blaze").unwrap();
        assert_eq!(step.1.s("uuid"), Some("dry"));
    }

    #[test]
    fn moving_target_does_not_erase_or_renew_the_original_watch() {
        let (mut s, w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        s.tick = 10;
        let mut bot = Endgame::default();
        bot.blaze_farm = Farm::sighted(&s, &w, None);
        let farm = bot.blaze_farm.as_mut().unwrap();
        farm.waiting = Some(s.tick);
        farm.walks = 1;
        s.pos = cage.offset(-8, -1, -1).bottom_center();
        s.entities[0].pos = cage.offset(-5, -1, 0).bottom_center();
        s.tick += 120;
        let attack = bot.intercept_blaze(&s, &w).unwrap();
        assert!(Farm::armed(&s, &w, &attack).is_none());
        let farm = bot.blaze_farm.as_ref().unwrap();
        assert_eq!((farm.engaged, farm.waiting, farm.walks), (10, Some(10), 1));
        // An interrupted order on the live blaze keeps its attack cooldown.
        let _ = bot.acquire(&s, &w, "blaze");
        let until = bot.cooldown.as_ref().unwrap().1;
        assert_eq!(until, s.tick + 600);
        s.entities.clear();
        s.tick += 20;
        assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
        let farm = bot.blaze_farm.as_mut().unwrap();
        assert_eq!((farm.engaged, farm.waiting), (10, Some(10)));
        s.tick = 1071;
        assert!(farm.stage(&s, &w, None).is_none());
    }

    #[test]
    fn witnessed_empty_kill_after_long_chase_returns_from_adjacent_natural_ground() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, cage) = deck_hunt(x, z);
            s.integrated = true;
            let mut bot = Endgame::default();
            bot.acquire(&s, &w, "blaze").unwrap();
            let farm = bot.blaze_farm.as_mut().unwrap();
            farm.walks = 4;
            farm.waiting = Some(s.tick);
            s.tick += 2100;
            s.pos = cage.offset(5*x-4*z, -1, 5*z+4*x).bottom_center();
            for i in 3..=6 {
                for j in -5..=5 {
                    w.set(cage.offset(i*x-j*z, -2, i*z+j*x), "netherrack");
                }
            }
            assert!(!deck(&w, s.feet()));
            s.entities[0].pos = cage.offset(x-2*z, -1, z+2*x).bottom_center();
            bot.observe(&s, &w);
            let last = s.tick;
            s.tick += 1;
            s.entities[0].alive = false;
            s.entities[0].health = Some(0.);
            bot.observe(&s, &w);
            s.entities.clear();
            s.tick += 20;
            let (action, args) = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(action, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let end = BlockPos::new(args.i("x").unwrap() as i32, args.i("y").unwrap() as i32,
                                    args.i("z").unwrap() as i32);
            assert!(deck(&w, end) && end.dist_sqr(cage) <= 100);
            let farm = bot.blaze_farm.as_mut().unwrap();
            assert_eq!((farm.engaged, farm.walks), (last, 1));
            s.pos = end.bottom_center();
            s.tick += 50;
            assert_eq!(farm.stage(&s, &w, None).unwrap().0, "game.get_state");
            s.tick += 1061;
            assert!(farm.stage(&s, &w, None).is_none());
        }
    }

    #[test]
    fn disappearance_or_unverified_death_cannot_reopen_an_expired_watch() {
        for case in ["gone", "stale", "paid", "occluded", "other"] {
            let (mut s, mut w, cage) = deck_hunt(1, 0);
            s.integrated = true;
            let mut bot = Endgame::default();
            bot.acquire(&s, &w, "blaze").unwrap();
            let origin = s.tick;
            s.tick += 2000;
            bot.observe(&s, &w);
            s.tick += if case == "stale" { 21 } else { 1 };
            s.entities[0].alive = false;
            s.entities[0].health = Some(0.);
            match case {
                "gone" => s.entities.clear(),
                "paid" => s.inventory[2] = Some(Item::new("blaze_rod", 1)),
                "occluded" => w.set(cage.offset(-1, 0, 0), "nether_bricks"),
                "other" => s.entities[0].uuid = "another".into(),
                _ => {}
            }
            bot.observe(&s, &w);
            s.entities.clear();
            let old = bot.hunt.take().unwrap();
            bot.finish_blaze(&s, &w, &old);
            assert_eq!(bot.blaze_farm.unwrap().engaged, origin, "{case}");
        }
    }

    #[test]
    fn last_seen_over_a_trench_restages_at_a_witnessed_cage_without_new_sightings() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, mut w, cage) = deck_hunt(x, z);
            s.integrated = true;
            s.pos = cage.offset(-8 * x, -1, -8 * z).bottom_center();
            s.entities[0].pos = cage.offset(-5 * x, -1, -5 * z).bottom_center();
            let mut bot = Endgame::default();
            assert_eq!(
                bot.acquire(&s, &w, "blaze").unwrap().0,
                "combat.start_entity"
            );
            assert!(bot.blaze_farm.is_none());
            s.tick += 240;
            s.pos = cage.offset(-z, -1, x).bottom_center();
            let pit = cage.offset(3 * x - 3 * z, -2, 3 * z + 3 * x);
            w.set(pit, "lava");
            s.entities[0].pos = pit.bottom_center();
            bot.observe(&s, &w);
            let last = s.tick;
            let mut next = s.entities.pop().unwrap();
            s.tick += 12;
            assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
            s.tick += 65;
            let (tool, args) = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(tool, "baritone.goto");
            assert_eq!(args.b("allowBreak"), Some(false));
            assert_eq!(args.b("allowPlace"), Some(false));
            let farm = bot.blaze_farm.as_ref().unwrap();
            assert_eq!((farm.cage, farm.engaged, farm.walks), (cage, last, 1));
            let p = BlockPos::new(
                args.i("x").unwrap() as i32,
                args.i("y").unwrap() as i32,
                args.i("z").unwrap() as i32,
            );
            assert!(deck(&w, p));
            s.pos = p.bottom_center();
            s.tick += 75;
            assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
            next.uuid = "respawned".into();
            next.id += 1;
            next.pos = s.pos;
            next.pos.x += 0.5;
            s.entities.push(next);
            assert_eq!(
                bot.acquire(&s, &w, "blaze").unwrap().1.s("uuid"),
                Some("respawned")
            );
        }
    }

    #[test]
    fn spent_flanks_get_only_one_final_quiet_deck_walk() {
        let (mut s, w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        let mut farm = Farm::sighted(&s, &w, None).unwrap();
        farm.walks = 3;
        farm.airborne = Some(0);
        s.tick = 250;
        s.pos = cage.offset(0, -1, 1).bottom_center();
        assert!(farm.stage(&s, &w, None).is_none());
        s.entities.clear();
        assert_eq!(farm.stage(&s, &w, None).unwrap().0, "baritone.goto");
        assert!(farm.stage(&s, &w, None).is_none());
        assert_eq!(farm.walks, 4);
    }

    #[test]
    fn last_target_does_not_authorize_a_blind_stale_or_paid_watch() {
        let (mut s, w, cage) = deck_hunt(1, 0);
        s.integrated = true;
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        let old = bot.hunt.take().unwrap();
        s.entities.clear();
        for case in ["stale", "blind", "paid", "air", "gone", "shared"] {
            let mut state = s.clone();
            let mut world = w.clone();
            match case {
                "stale" => state.tick += 181,
                "blind" => world.set(cage.offset(-1, 0, 0), "nether_bricks"),
                "paid" => state.inventory[2] = Some(Item::new("blaze_rod", 1)),
                "air" => state.on_ground = false,
                "gone" => world.set(cage, "air"),
                "shared" => state.integrated = false,
                _ => unreachable!(),
            }
            let mut candidate = Endgame::default();
            candidate.finish_blaze(&state, &world, &old);
            assert!(candidate.blaze_farm.is_none(), "{case}");
        }
    }

    #[test]
    fn empty_drop_keeps_cage_active_then_reacquires_only_the_new_blaze() {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (mut s, w, _) = deck_hunt(x, z);
            let mut bot = Endgame::default();
            let first = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(first.1.s("uuid"), Some("first"));
            let mut next = s.entities.pop().unwrap();
            s.tick += 18;
            for elapsed in [0, 300, 600, 990] {
                s.tick = 18 + elapsed;
                assert_eq!(bot.acquire(&s, &w, "blaze").unwrap().0, "game.get_state");
                assert_eq!(s.count("blaze_rod"), 0);
            }
            next.id = 78;
            next.uuid = "new".into();
            s.entities.push(next);
            let second = bot.acquire(&s, &w, "blaze").unwrap();
            assert_eq!(second.1.s("uuid"), Some("new"));
            assert_eq!(second.0, "combat.start_entity");
        }
    }

    #[test]
    fn hovering_blaze_prompts_a_dry_flank_instead_of_a_blind_attack() {
        let (mut s, w, _) = deck_hunt(1, 0);
        let mut bot = Endgame::default();
        bot.acquire(&s, &w, "blaze").unwrap();
        s.tick += 25;
        s.entities[0].uuid = "above".into();
        s.entities[0].pos = Vec3::new(5.5, 66.5, 0.5);
        let (tool, args) = bot.acquire(&s, &w, "blaze").unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(bot.blaze_farm.as_ref().unwrap().walks, 1);
        s.tick += 161;
        assert!(
            bot.blaze_farm
                .as_mut()
                .unwrap()
                .stage(&s, &w, None)
                .is_none()
        );
    }

    #[test]
    fn a_watch_is_finite_requires_a_visible_cage_and_yields_to_danger() {
        let (mut s, mut w, cage) = deck_hunt(1, 0);
        let action = fight(&s, "blaze", None, None).unwrap();
        let mut f = Farm::armed(&s, &w, &action).unwrap();
        s.entities.clear();
        assert!(f.stage(&s, &w, Some("first")).is_none());
        assert!(f.stage(&s, &w, None).is_some());
        s.hurt_time = 3;
        assert!(f.stage(&s, &w, None).is_none());
        s.hurt_time = 0;
        w.set(cage, "air");
        assert!(f.stage(&s, &w, None).is_none());
        w.set(cage, "spawner");
        s.tick += 1061;
        assert!(f.stage(&s, &w, None).is_none());
        let (s, mut w, cage) = deck_hunt(1, 0);
        w.set(cage.offset(-1, 0, 0), "nether_bricks");
        assert!(Farm::armed(&s, &w, &action).is_none());
    }
}
