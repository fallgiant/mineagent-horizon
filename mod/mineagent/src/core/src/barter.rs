//! One vanilla main-hand interaction per offer. Gold supply owns equipping.
//! 26.3 PiglinAi.mobInteract consumes one ingot, canAdmire requires an adult,
//! ADMIRE_DURATION = 119. gameplay/piglin_bartering awards 2–4 pearls.
use crate::{
    Json,
    blocks::{BlockView, Fluid},
    geom::{BlockPos, Vec3},
    snapshot::{Crosshair, EntityInfo, MAIN, Snapshot},
};

type Step = (String, Json);
const GOLD: &str = "gold_ingot";
const PEARL: &str = "ender_pearl";

#[derive(Default)]
pub(crate) struct Barter {
    session: Option<Session>,
    retry_after: u64,
    last_market: Option<Market>,
}

struct Market {
    stance: BlockPos,
    trader: String,
    paid_at: u64,
    previous: Option<BlockPos>,
    via: Option<BlockPos>,
    legs: u8,
}

struct Session {
    id: i32,
    uuid: String,
    origin: Vec3,
    required: u32,
    started: u64,
    prepare_until: u64,
    staged_last: Option<usize>,
    moves: u8,
    spent: u8,
    limit: u8,
    mixed_pearls: bool,
    offer: Option<Offer>,
}

fn solo(s: &Snapshot) -> bool {
    s.integrated
        && s.players.iter().all(|(id, _)| !id.is_empty() && id.eq_ignore_ascii_case(&s.player_uuid))
        && !s.entities.iter().any(|e| e.is_player || e.short_kind() == "player")
}

struct Offer {
    stance: BlockPos,
    merchant: Vec3,
    sent: u64,
    gold: u32,
    pearls: u32,
    carried: u32,
    old_drops: Vec<i32>,
    accepted: Option<u64>,
    walks: u8,
}

// A non-pearl pickup may release the next offer but never advances the pearl goal.
fn barter_loot(s: &Snapshot) -> u32 {
    s.inventory
        .iter()
        .flatten()
        .filter(|it| {
            matches!(
                it.short(),
                "enchanted_book"
                    | "iron_boots"
                    | "potion"
                    | "splash_potion"
                    | "iron_nugget"
                    | "dried_ghast"
                    | "string"
                    | "quartz"
                    | "obsidian"
                    | "crying_obsidian"
                    | "fire_charge"
                    | "leather"
                    | "soul_sand"
                    | "nether_brick"
                    | "spectral_arrow"
                    | "gravel"
                    | "blackstone"
            )
        })
        .map(|it| it.count)
        .sum()
}

fn observe() -> Step {
    ("game.get_state".into(), Json::obj())
}

fn walk(p: BlockPos) -> Step {
    (
        "baritone.goto".into(),
        Json::obj()
            .with("x", p.x)
            .with("y", p.y)
            .with("z", p.z)
            .with("allowBreak", false)
            .with("allowPlace", false)
            .with("allowParkour", false)
            .with("allowWater", false)
            .with("allowSprint", false)
            .with("maxFall", 0),
    )
}

pub(crate) fn protected(s: &Snapshot) -> bool {
    [
        "golden_boots",
        "golden_leggings",
        "golden_chestplate",
        "golden_helmet",
    ]
    .iter()
    .enumerate()
    .any(|(i, id)| {
        s.item(36 + i).is_some_and(|it| {
            it.short() == *id && it.count == 1 && it.durability_left().is_none_or(|n| n > 3)
        })
    })
}

fn room(s: &Snapshot) -> bool {
    // A partial pearl stack cannot accept boots, potions or other rolls.
    // A single remaining main-hand ingot frees its slot on acceptance.
    MAIN.into_iter().any(|i| s.item(i).is_none())
        || (s.count(GOLD) == 1
            && s.held().is_some_and(|it| it.short() == GOLD && it.count == 1))
}

// Crafting a final ingot can fill the pack with a sword still selected.
// Swapping it to the hotbar needs no spare slot. This authorizes staging
// only; the payment itself still requires room() on a new observation.
fn last_slot(s: &Snapshot) -> Option<usize> {
    if s.count(GOLD) != 1 || s.selected >= 9 {
        return None;
    }
    MAIN.into_iter().find(|&i| s.item(i).is_some_and(|it| it.short() == GOLD && it.count == 1))
}

// Keep a grounded retreat lane. Refuse blind corners, edge cells and adjacent
// fire, even if a pathfinder could reach the far side of the gap.
fn safe(w: &dyn BlockView, p: BlockPos) -> bool {
    checked_cell(w, p, false)
}

fn checked_cell(w: &dyn BlockView, p: BlockPos, thrown: bool) -> bool {
    [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .all(|(x, z)| {
            let q = p.offset(x, 0, z);
            let floor = |cell| {
                w.block(cell).is_some_and(|b| {
                    b.standable() && b.full() && !b.falls && b.fluid == Fluid::None
                })
            };
            (floor(q.down())
                || (thrown
                    && p != q
                    && w.block(q.down())
                        .is_some_and(|b| b.is_air() && b.id != "void_air")
                    && floor(q.down().down())))
                && [q, q.up()].into_iter().all(|a| {
                    w.block(a).is_some_and(|b| {
                        !b.dangerous
                            && b.fluid == Fluid::None
                            && b.id != "nether_portal"
                            && (p != q || b.passable())
                    })
                })
        })
}

pub(crate) fn lane(s: &Snapshot, w: &dyn BlockView, to: Vec3) -> bool {
    let delta = to.sub(s.pos);
    if !s.pos.is_finite() || !to.is_finite() || delta.length() > 8. || to.block().y != s.feet().y {
        return false;
    }
    let n = (delta.length() * 4.).ceil().max(1.) as i32;
    (0..=n).all(|i| safe(w, s.pos.add(delta.scale(i as f64 / n as f64)).block()))
}

// A trader may approach a dry stair on a raised bridge. Never walk to
// that lip. From an ordinary fully supported stance, permit a short direct
// throw across solid cells with a single block of relief on the sides.
pub(crate) fn trade_lane(s: &Snapshot, w: &dyn BlockView, to: Vec3) -> bool {
    if lane(s, w, to) {
        return true;
    }
    let d = to.sub(s.pos);
    if !s.pos.is_finite()
        || !to.is_finite()
        || !(1.55..=2.65).contains(&d.length())
        || to.block().y != s.feet().y
        || !safe(w, s.feet())
        || !clear_throw(w, s.pos, to)
    {
        return false;
    }
    let n = (d.length() * 4.).ceil() as i32;
    (1..=n).all(|i| checked_cell(w, s.pos.add(d.scale(i as f64 / n as f64)).block(), true))
}

// Only exempt a brute when a small volume is *completely* sealed. Do not
// mistake a single blocked sightline for a wall it cannot walk around.
pub(crate) fn enclosed(w: &dyn BlockView, e: &EntityInfo) -> bool {
    sealed_away(w, e, &[])
}

fn sealed_away(w: &dyn BlockView, e: &EntityInfo, outside: &[BlockPos]) -> bool {
    use std::collections::HashSet;
    if !e.pos.is_finite() || e.short_kind() != "piglin_brute" || e.targeting_me {
        return false;
    }
    let start = e.pos.block();
    let mut todo = vec![start];
    let mut seen = HashSet::new();
    while let Some(p) = todo.pop() {
        if !seen.insert(p) {
            continue;
        }
        if outside.contains(&p) || seen.len() > 384 || start.dist_sqr(p) > 12 * 12 {
            return false;
        }
        let Some(b) = w.block(p) else {
            return false;
        };
        if p != start
            && b.full()
            && !b.falls
            && matches!(
                b.id.as_str(),
                "glass"
                    | "obsidian"
                    | "stone"
                    | "blackstone"
                    | "polished_blackstone"
                    | "polished_blackstone_bricks"
                    | "netherrack"
                    | "basalt"
                    | "nether_bricks"
                    | "bedrock"
            )
        {
            continue;
        }
        todo.extend([
            p.up(),
            p.down(),
            p.offset(1, 0, 0),
            p.offset(-1, 0, 0),
            p.offset(0, 0, 1),
            p.offset(0, 0, -1),
        ]);
    }
    true
}

pub(crate) fn candidate(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    // hostile is usually an entity-type classification, not an anger signal.
    e.short_kind() == "piglin"
        && e.alive
        && !e.is_player
        && !e.tamed
        && (1.7..=2.1).contains(&e.height)
        && !e.targeting_me
        && e.hurt_time == 0
        && e.health.is_none_or(|h| h > 0.)
        && s.attacker != Some(e.id)
        && e.pos.is_finite()
        && !s.entities.iter().any(|other| {
            if other.id == e.id || !other.alive {
                return false;
            }
            let r = match other.short_kind() {
                "ghast" | "blaze" => 24.,
                "piglin_brute" | "hoglin" | "zoglin" => 16.,
                "piglin" | "zombified_piglin" | "player" => 8.,
                _ if other.hostile || other.is_player || other.targeting_me => 12.,
                _ => return false,
            };
            (other.pos.distance(s.pos) <= r || other.pos.distance(e.pos) <= r)
                && !sealed_away(w, other, &[s.feet(), e.pos.block()])
        })
}

fn reachable(s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> bool {
    e.pos.distance(s.pos) <= 8.
        && candidate(s, w, e)
        && crate::combat::line_of_sight(w, s.eye(), e.eye())
        && trade_lane(s, w, e.pos)
}

// Keep a dry escape route all the way to the pickup stance. A drop by a
// lava lip can still overlap the player's pickup box from the inner cell.
fn pickup(s: &Snapshot, w: &dyn BlockView, drop: Vec3) -> Option<BlockPos> {
    let at = drop.block();
    if !drop.is_finite()
        || at.y != s.feet().y
        || !w
            .block(at)
            .is_some_and(|b| b.passable() && b.fluid == Fluid::None)
        || !crate::combat::line_of_sight(w, s.eye(), drop)
    {
        return None;
    }
    let reachable = |x, z| {
        let p = at.offset(x, 0, z);
        let d = p.bottom_center().sub(drop);
        (p != s.feet() && d.x.abs() <= 1.15 && d.z.abs() <= 1.15 && lane(s, w, p.bottom_center()))
            .then_some(p)
    };
    // Pickup reach is an expanded box. Only try its corners if all
    // direct stances failed and the drop itself is on a stable floor.
    [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .filter_map(|(x, z)| reachable(x, z))
        .min_by_key(|p| (p.dist_sqr(at), p.dist_sqr(s.feet())))
        .or_else(|| {
            let floor = w.block(at.down())?;
            if floor.fluid != Fluid::None || floor.falls || !floor.full() || !floor.standable() {
                return None;
            }
            [(-1, -1), (-1, 1), (1, -1), (1, 1)]
                .into_iter()
                .filter_map(|(x, z)| reachable(x, z))
                .min_by_key(|p| p.dist_sqr(s.feet()))
        })
}

// A clear center ray can skim the corner of a buttress. Check the
// width of the return throw before surrendering an ingot.
fn clear_throw(w: &dyn BlockView, from: Vec3, to: Vec3) -> bool {
    let d = to.sub(from).horizontal().normalize();
    let side = Vec3::new(-d.z, 0., d.x).scale(0.2);
    let lift = Vec3::new(0., 1.15, 0.);
    [-1., 1.].into_iter().all(|k| {
        let offset = lift.add(side.scale(k));
        crate::combat::line_of_sight(w, from.add(offset), to.add(offset))
    })
}

// Horizon throws toward the player's position plus one Y. At pickup
// delay expiry the merchant also checks an axis-aligned box. A short
// diagonal therefore gives the merchant more opportunity to take back a
// throw than a clear, similarly sized axial toss. Compare the dominant
// component of the normalized throw vector; do not predict a receipt.
fn throw_separation(at: Vec3, merchant: Vec3) -> f64 {
    let d = at.sub(merchant);
    d.x.abs().max(d.z.abs()) / (1. + d.x * d.x + d.z * d.z).sqrt()
}

// A walking piglin can push us onto the lip while admiring the ingot.
// Back off before paying, never after sending an unconfirmed interaction.
fn spacing(s: &Snapshot, w: &dyn BlockView, merchant: Vec3) -> Option<BlockPos> {
    let mut stance = s.clone();
    let max_distance_sq = if s.pos.distance(merchant) < 1.25 {
        1
    } else {
        4
    };
    (-2..=2)
        .flat_map(|x| (-2..=2).map(move |z| (x, z)))
        .filter(|&(x, z)| (1..=max_distance_sq).contains(&(x * x + z * z)))
        .map(|(x, z)| s.feet().offset(x, 0, z))
        .filter(|p| {
            stance.pos = p.bottom_center();
            (1.55..=2.65).contains(&stance.pos.distance(merchant))
                && lane(s, w, stance.pos)
                && trade_lane(&stance, w, merchant)
                && clear_throw(w, stance.pos, merchant)
                && !s.entities.iter().any(|e| {
                    e.alive && (e.hostile || e.is_player) && e.pos.distance_sqr(stance.pos) < 1.
                })
        })
        .min_by(|a, b| {
            let cost = |p: BlockPos| {
                let at = p.bottom_center();
                (at.distance(merchant) - 2.35).abs() * 0.35 + p.dist_sqr(s.feet()) as f64 * 0.08
                    - throw_separation(at, merchant) * 3.
            };
            cost(*a).total_cmp(&cost(*b))
        })
}

impl Barter {
    pub(crate) fn active(&self) -> bool {
        self.session.is_some()
    }

    // The usual frontier avoids already visited terrain. After replenishing
    // an empty wallet, revisit a *paid* offer stance instead. Never target an
    // unseen entity or bypass the current sight and interaction checks.
    fn revisit(&mut self, s: &Snapshot, w: &dyn BlockView) -> Option<Step> {
        let mut market = self.last_market.take()?;
        let distance = market.stance.dist_sqr(s.feet());
        if !(9..=64 * 64).contains(&distance)
            || s.tick.checked_sub(market.paid_at)? > 2400
            || market.legs >= 4
            || market
                .previous
                .is_some_and(|prev| prev.dist_sqr(s.feet()) < 4)
            || !safe(w, market.stance)
            || !safe(w, s.feet())
        {
            return None;
        }
        let actor = s.entities.iter().find(|e| e.uuid == market.trader)?;
        if !candidate(s, w, actor)
            || actor.pos.distance(market.stance.bottom_center()) > 16.
            || s.entities.iter().any(|e| {
                e.alive
                    && e.id != actor.id
                    && (e.hostile || e.is_player || e.targeting_me)
                    && (e.pos.distance(s.pos) < 16.
                        || e.pos.distance(market.stance.bottom_center()) < 16.)
            })
        {
            return None;
        }
        // Prefer a known bend when a long return would cut straight
        // across intervening lava. Bound this to one route search per call.
        let target = market
            .via
            .take()
            .filter(|p| distance > 18 * 18 && p.dist_sqr(s.feet()) + 16 < distance && safe(w, *p))
            .unwrap_or(market.stance);
        let step = crate::endgame::outbound_leg(s, w, target)?;
        market.previous = Some(s.feet());
        market.legs += 1;
        self.last_market = Some(market);
        Some(step)
    }

    pub(crate) fn next(&mut self, s: &Snapshot, w: &dyn BlockView, plan: &Json) -> Option<Step> {
        let old = self.session.take();
        if old.is_some() {
            self.retry_after = s.tick.saturating_add(600);
        }
        if !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
            || !s.in_world
            || s.dead
            || s.creative
            || s.screen_open
            || s.menu.is_some()
            || s.using_item
            || s.sneaking
            || s.vehicle.is_some()
            || !s.on_ground
            || s.on_fire
            || s.in_lava
            || s.health < 14.
            || s.food <= 14
            || s.hurt_time > 0
            || s.damage_taken > 0.
            || !s.pos.is_finite()
            || !protected(s)
        {
            return None;
        }

        let mut session = if let Some(session) = old {
            session
        } else {
            if s.count(GOLD) == 0 {
                if let Some(market) = self.last_market.as_mut()
                    && (9 * 9..=18 * 18).contains(&s.feet().dist_sqr(market.stance))
                    && safe(w, s.feet())
                {
                    market.via = Some(s.feet());
                }
                return None;
            }
            if s.tick < self.retry_after || (!room(s) && last_slot(s).is_none()) {
                return None;
            }
            let required = u32::try_from(plan.i("required").unwrap_or(14)).ok()?;
            if s.count(PEARL) >= required {
                return None;
            }
            let Some(e) = s.entities.iter().find(|e| reachable(s, w, e)) else {
                return self.revisit(s, w);
            };
            self.last_market = None;
            Session {
                id: e.id,
                uuid: e.uuid.clone(),
                origin: s.pos,
                mixed_pearls: plan.b("mixedPearls") == Some(true) && plan.b("freshWorld") == Some(true) && solo(s),
                required,
                started: s.tick,
                prepare_until: s.tick + 120,
                staged_last: None,
                moves: 0,
                spent: 0,
                // A full set of eyes often takes more than 32 offers. Only an
                // explicit large solo goal can keep the same merchant longer.
                limit: if matches!(plan.i("required"), Some(12..=16)) && solo(s) {
                    128
                } else {
                    32
                },
                offer: None,
            }
        };
        if s.count(PEARL) >= session.required
            || s.tick < session.started
            || s.tick - session.started > u64::from(session.limit) * 200
            || session.limit > 32 && !solo(s)
            || s.pos.distance(session.origin) > 10.
        {
            return None;
        }
        let e = s.entity(session.id)?;
        // A mobile trader may step off the interaction lane after accepting
        // payment. Continue observing the one pending receipt, while retaining
        // the adult, identity and threat checks. No new offer from that state.
        if e.uuid != session.uuid || !candidate(s, w, e) {
            return None;
        }
        if let Some(o) = &session.offer
            && o.gold == 1
            && s.count(GOLD) == 0
            && o.accepted.is_none()
            && s.tick.saturating_sub(o.sent) < 32
            && !e.uuid.is_empty()
        {
            self.last_market = Some(Market {
                stance: o.stance,
                trader: e.uuid.clone(),
                paid_at: s.tick,
                previous: None,
                via: None,
                legs: 0,
            });
        }
        let step = session.advance(s, w, e)?;
        if step.1.b("recheckHunt") == Some(true) || step.1.b("restockGold") == Some(true) {
            // A paid receipt closed normally. The merchant is eligible
            // again if the sighting disappears or fresh gold is mined.
            self.retry_after = s.tick;
            return None;
        }
        self.session = Some(session);
        Some(step)
    }
}

impl Session {
    fn advance(&mut self, s: &Snapshot, w: &dyn BlockView, e: &EntityInfo) -> Option<Step> {
        let gold = s.count(GOLD);
        let pearls = s.count(PEARL);
        if let Some(o) = self.offer.as_mut() {
            if gold == o.gold && o.accepted.is_none() {
                return (s.tick.checked_sub(o.sent)? < 32).then(observe);
            }
            if gold != o.gold - 1 || pearls < o.pearls {
                return None;
            }
            let accepted = *o.accepted.get_or_insert(s.tick);
            let age = s.tick.checked_sub(accepted)?;
            if age < 120 {
                return Some(observe());
            }
            if pearls == o.pearls && barter_loot(s) <= o.carried {
                // Nearby item entities are pickup candidates only. Never credit
                // a vanished entity (or an unrelated barter result) as pearls.
                let drop = s
                    .entities
                    .iter()
                    .filter(|d| {
                        d.alive
                            && d.short_kind() == "item"
                            && !o.old_drops.contains(&d.id)
                            && (d.pos.distance(e.pos) < 5. || d.pos.distance(o.merchant) < 5.)
                            && d.pos.distance(s.pos) < 4.5
                    })
                    .min_by(|a, b| a.pos.distance(s.pos).total_cmp(&b.pos.distance(s.pos)));
                if let Some(d) = drop {
                    if age >= 190 {
                        return None;
                    }
                    if age >= 132
                        && o.walks < 2
                        && d.pos.block() != s.feet()
                        && d.vel.horizontal_length() < 0.08
                        && let Some(stance) = pickup(s, w, d.pos)
                    {
                        o.walks += 1;
                        return Some(walk(stance));
                    }
                    return Some(observe());
                }
                return (age < 190).then(observe);
            }
            self.offer = None;
            self.prepare_until = s.tick + 80;
            self.moves = 0;
            // Running out of gold after a verified pickup is a supply
            // handoff, not a failed trade. Keep the normal backoff for a
            // lost receipt or a completed session budget.
            if gold == 0 && self.spent < self.limit {
                return Some(("game.get_state".into(), Json::obj().with("restockGold", true)));
            }
            if gold > 0 && !room(s) && last_slot(s).is_none() {
                // Give the campaign a single maintenance window between
                // verified receipts. Revalidate inventory before any payment.
                return Some(("game.get_state".into(), Json::obj().with("barterPack", true)));
            }
            // After a verified roll, give the campaign a chance to choose a
            // visible target before another six-second commitment. Never
            // interrupt an outstanding payment or use this on trade trials.
            if self.mixed_pearls && gold > 0 && crate::endgame::pearls::opportunity(s,w).is_some() {
                return Some(("game.get_state".into(), Json::obj().with("recheckHunt", true)));
            }
        }
        if self.spent >= self.limit
            || gold == 0
            || s.tick >= self.prepare_until
            || !trade_lane(s, w, e.pos)
            || !crate::combat::line_of_sight(w, s.eye(), e.eye())
        {
            return None;
        }
        if !room(s) {
            // Allow one swap and then one selection as their respective
            // source slots become visible. Do not repeat an unacknowledged
            // swap: a delayed response could put the ingot straight back.
            let slot = last_slot(s)?;
            if let Some(prior) = self.staged_last {
                if prior == slot {
                    return Some(observe());
                }
                if prior < 9 || slot >= 9 {
                    return None;
                }
            }
            self.staged_last = Some(slot);
            return Some(("inventory.ensure_hotbar".into(), Json::obj().with("item", GOLD)));
        }
        if !MAIN.into_iter().any(|i| {
            s.item(i)
                .is_some_and(|it| it.short() == GOLD && it.count > 0)
        }) {
            return None;
        }
        if !s.held().is_some_and(|i| i.short() == GOLD && i.count > 0) {
            return Some((
                "inventory.ensure_hotbar".into(),
                Json::obj().with("item", GOLD),
            ));
        }
        if s.pos.distance(e.pos) <= 3. && !clear_throw(w, s.pos, e.pos) {
            if self.moves >= 3 {
                return None;
            }
            let stance = spacing(s, w, e.pos)?;
            self.moves += 1;
            return Some(walk(stance));
        }
        if s.pos.distance(e.pos) < 1.25
            && self.moves < 3
            && let Some(stance) = spacing(s, w, e.pos)
        {
            self.moves += 1;
            return Some(walk(stance));
        }
        let aim = e.eye();
        let reach = if s.entity_reach > 0. {
            s.entity_reach.min(3.)
        } else {
            3.
        };
        if s.eye().distance(aim) > reach {
            if self.moves >= 3 {
                return None;
            }
            let d = e.pos.sub(s.pos);
            let p = e.pos.sub(d.scale(1.8 / d.length())).block();
            if p == s.feet() || !lane(s, w, p.bottom_center()) {
                return None;
            }
            self.moves += 1;
            return Some(walk(p));
        }
        // At most one optional correction after walking into range.
        // Keep the original stance when the new throw is not clearly better.
        let gap = throw_separation(s.pos, e.pos);
        if self.moves < 2
            && gap < 0.76
            && s.pos.distance(e.pos) >= 1.25
            && let Some(at) = spacing(s, w, e.pos)
            && throw_separation(at.bottom_center(), e.pos) >= gap + 0.12
            && at.bottom_center().distance(e.pos) <= reach - 0.1
        {
            self.moves = 2;
            return Some(walk(at));
        }
        if s.vel.horizontal_length() > 0.07 {
            return Some(observe());
        }
        if s.crosshair != Some(Crosshair::Entity { id: e.id }) {
            return Some((
                "player.look".into(),
                Json::obj()
                    .with("x", aim.x)
                    .with("y", aim.y)
                    .with("z", aim.z),
            ));
        }
        self.spent += 1;
        self.offer = Some(Offer {
            stance: s.feet(),
            merchant: e.pos,
            sent: s.tick,
            gold,
            pearls,
            accepted: None,
            walks: 0,
            carried: barter_loot(s),
            old_drops: s
                .entities
                .iter()
                .filter(|d| d.short_kind() == "item")
                .map(|d| d.id)
                .collect(),
        });
        Some((
            "player.interact_crosshair".into(),
            Json::obj()
                .with("action", "interact")
                .with("item", GOLD)
                .with("hand", "main"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sim::{GridWorld, Sim},
        snapshot::Item,
    };

    fn scene() -> (Snapshot, GridWorld, Json) {
        let w = GridWorld::flat();
        let mut s = Sim::new(w.clone(), Vec3::new(0.5, 64., 0.5)).snapshot();
        s.dimension = "minecraft:the_nether".into();
        s.inventory[36] = Some(Item::new("golden_boots", 1));
        s.inventory[0] = Some(Item::new(GOLD, 3));
        s.entities.push(EntityInfo {
            id: 7,
            uuid: "merchant".into(),
            alive: true,
            kind: "minecraft:piglin".into(),
            pos: Vec3::new(2.5, 64., 0.5),
            height: 1.95,
            hostile: true,
            ..Default::default()
        });
        s.crosshair = Some(Crosshair::Entity { id: 7 });
        (s, w, Json::obj().with("required", 2))
    }

    fn resupplied() -> (Snapshot, GridWorld, Json, Barter) {
        let (mut s, w, plan) = scene();
        let mut b = Barter::default();
        s.inventory[0] = Some(Item::new(GOLD, 1));
        assert_eq!(
            b.next(&s, &w, &plan).unwrap().0,
            "player.interact_crosshair"
        );
        s.tick += 5;
        s.inventory[0] = None;
        assert_eq!(b.next(&s, &w, &plan).unwrap().0, "game.get_state");
        s.tick += 130;
        s.inventory[1] = Some(Item::new("quartz", 8));
        assert!(b.next(&s, &w, &plan).is_none());
        s.pos = Vec3::new(0.5, 64., 34.5);
        s.tick += 650;
        assert!(b.next(&s, &w, &plan).is_none());
        s.inventory[0] = Some(Item::new(GOLD, 1));
        (s, w, plan, b)
    }

    #[test]
    fn fast_resupply_requires_a_received_roll_and_unused_budget() {
        for mode in ["received", "missing", "limit", "unsafe"] {
            let (mut s, w, plan) = scene();
            s.inventory[0] = Some(Item::new(GOLD, 1));
            let mut b = Barter::default();
            assert_eq!(b.next(&s, &w, &plan).unwrap().0, "player.interact_crosshair");
            if mode == "limit" {
                let session = b.session.as_mut().unwrap();
                session.spent = session.limit;
            }
            s.tick += 2;
            s.inventory[0] = None;
            assert_eq!(b.next(&s, &w, &plan).unwrap().0, "game.get_state");
            s.tick += 130;
            if mode == "missing" {
                assert_eq!(b.next(&s, &w, &plan).unwrap().0, "game.get_state");
                s.tick += 61;
            } else {
                s.inventory[1] = Some(Item::new("quartz", 8));
            }
            assert!(b.next(&s, &w, &plan).is_none() && !b.active());
            s.tick += 180;
            s.pos.z = 34.5;
            s.inventory[0] = Some(Item::new(GOLD, 1));
            s.entities[0].targeting_me = mode == "unsafe";
            let step = b.next(&s, &w, &plan);
            if mode == "received" {
                assert_eq!(step.unwrap().0, "baritone.goto");
            } else {
                assert!(step.is_none(), "{mode}");
            }
        }
    }

    #[test]
    fn new_gold_reopens_a_validated_route_to_the_last_real_trade() {
        let (mut s, w, p, mut b) = resupplied();
        let (tool, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        assert_eq!(args.b("allowPlace"), Some(false));
        assert_eq!(args.i("z"), Some(16));
        s.pos.z = 16.5;
        assert_eq!(b.next(&s, &w, &p).unwrap().1.i("z"), Some(0));
        assert!(b.next(&s, &w, &p).is_none());
        assert!(b.last_market.is_none());
    }

    #[test]
    fn recheck_a_known_bend_when_returning_with_fresh_gold() {
        let (mut s, w, p, mut b) = resupplied();
        s.inventory[0] = None;
        s.pos = Vec3::new(2.5, 64., 16.5);
        assert!(b.next(&s, &w, &p).is_none());
        s.pos = Vec3::new(2.5, 64., 31.5);
        s.inventory[0] = Some(Item::new(GOLD, 1));
        let (_, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(args.i("x"), Some(2));
        assert_eq!(args.i("z"), Some(16));
        assert!(b.last_market.as_ref().unwrap().via.is_none());
    }

    #[test]
    fn refuse_a_stale_blocked_or_unconfirmed_market() {
        for change in 0..5 {
            let (mut s, mut w, p, mut b) = resupplied();
            match change {
                0 => s.entities[0].targeting_me = true,
                1 => s.entities.clear(),
                2 => s.tick += 2500,
                3 => w.set(BlockPos::new(0, 63, 0), "lava"),
                _ => s.entities[0].uuid = "other".into(),
            }
            assert!(b.next(&s, &w, &p).is_none());
            assert!(b.last_market.is_none());
        }
    }

    #[test]
    fn a_partial_pearl_stack_does_not_cover_an_unpredictable_reward() {
        let (mut s, w, plan) = scene();
        for i in 1..36 {
            s.inventory[i] = Some(Item::new("stone", 64));
        }
        s.inventory[1] = Some(Item::new(PEARL, 1));
        assert!(Barter::default().next(&s, &w, &plan).is_none());
        s.inventory[0] = Some(Item::new(GOLD, 1));
        assert_eq!(Barter::default().next(&s, &w, &plan).unwrap().0, "player.interact_crosshair");
        s.selected = 1;
        assert!(!room(&s));
        s.inventory[35] = None;
        assert!(room(&s));
    }

    #[test]
    fn final_ingot_stages_without_discard_and_leaves_room_for_a_real_roll() {
        for source in [2, 17, 35] {
            let (mut s,w,plan) = scene();
            s.inventory[..36].fill(Some(Item::new("stone",64)));
            s.inventory[source] = Some(Item::new(GOLD,1));
            let mut b = Barter::default();
            let mut sim = Sim::new(w.clone(),s.pos);
            sim.inventory.clone_from(&s.inventory);
            while !room(&s) {
                let (tool,args) = b.next(&s,&w,&plan).unwrap();
                assert_eq!(tool,"inventory.ensure_hotbar");
                s.tick += 1;
                assert_eq!(b.next(&s,&w,&plan).unwrap().0,"game.get_state");
                let (_,controls) = crate::utility::command(&tool,&args,&s,&w).unwrap();
                sim.apply(&controls);
                s.inventory.clone_from(&sim.inventory);
                s.selected = sim.selected;
                s.tick += 2;
                assert!(s.tick < 10);
                assert_eq!(s.count("stone"),35*64);
            }
            assert_eq!(b.next(&s,&w,&plan).unwrap().0,"player.interact_crosshair");
            s.tick += 2;
            s.inventory[s.selected as usize] = None;
            assert_eq!(b.next(&s,&w,&plan).unwrap().0,"game.get_state");
            s.tick += 130;
            s.inventory[s.selected as usize] = Some(Item::new("potion",1));
            assert!(b.next(&s,&w,&plan).is_none());
            assert!(!b.active());
            assert_eq!(b.retry_after,s.tick);
        }
    }

    #[test]
    fn packed_final_ingot_rechecks_stock_and_contact_before_any_payment() {
        for fault in ["offhand","quantity","threat","timeout"] {
            let (mut s,w,plan) = scene();
            s.inventory[..36].fill(Some(Item::new("stone",64)));
            s.inventory[2] = Some(Item::new(GOLD,1));
            let mut b = Barter::default();
            assert_eq!(b.next(&s,&w,&plan).unwrap().0,"inventory.ensure_hotbar");
            s.tick += 1;
            match fault {
                "offhand" => {
                    s.inventory[40] = s.inventory[2].clone();
                    s.inventory[2] = Some(Item::new("stone",64));
                }
                "quantity" => s.inventory[2] = Some(Item::new(GOLD,2)),
                "threat" => s.entities[0].targeting_me = true,
                _ => s.tick += 120,
            }
            s.selected = 2;
            assert!(b.next(&s,&w,&plan).is_none(),"{fault}");
            assert!(!b.active());
        }
    }

    #[test]
    fn packing_window_opens_once_only_after_a_confirmed_pickup() {
        let (mut s, w, plan) = scene();
        for i in 1..35 {
            s.inventory[i] = Some(Item::new("stone", 64));
        }
        let mut b = Barter::default();
        assert_eq!(b.next(&s, &w, &plan).unwrap().0, "player.interact_crosshair");
        s.inventory[0] = Some(Item::new(GOLD, 2));
        s.tick += 2;
        assert_eq!(b.next(&s, &w, &plan).unwrap().1.b("barterPack"), None);
        s.tick += 130;
        s.inventory[35] = Some(Item::new("potion", 1));
        assert_eq!(b.next(&s, &w, &plan).unwrap().1.b("barterPack"), Some(true));
        assert!(b.next(&s, &w, &plan).is_none());
    }

    #[test]
    fn long_runs_still_require_a_receipt_before_each_new_offer() {
        for mode in ["large", "small", "remote", "unspecified", "join", "satisfied"] {
            let (mut s,w,mut plan)=scene();
            s.integrated=mode!="remote";
            plan.set("required",12);
            if mode=="small" { plan.set("required", 4); }
            if mode=="unspecified" { plan=Json::Null; }
            for slot in 0..3 { s.inventory[slot]=Some(Item::new(GOLD,64)); }
            let mut b=Barter::default();
            let mut step=b.next(&s,&w,&plan);
            let limit=match mode {"large"=>128, "join"|"satisfied"=>50, _=>32};
            for n in 1..=limit {
                assert_eq!(step.unwrap().0,"player.interact_crosshair","{mode} {n}");
                s.tick+=2;
                let slot=(n-1)/64;
                if n%64==0 { s.inventory[slot]=None; s.selected+=1; }
                else { s.inventory[slot].as_mut().unwrap().count-=1; }
                assert_eq!(b.next(&s,&w,&Json::Null).unwrap().0,"game.get_state");
                s.tick+=135;
                s.inventory[3+slot]=Some(Item::new("quartz", ((n-1)%64+1) as u32));
                if n==limit && mode=="join" {s.players.push(("guest".into(),"visitor".into()));}
                if n==limit && mode=="satisfied" {s.inventory[6]=Some(Item::new(PEARL,12));}
                step=b.next(&s,&w,&Json::Null);
            }
            assert!(step.is_none() && !b.active(),"{mode}");
        }
    }

    fn hunting_party() -> (Snapshot,GridWorld,Json) {
        let (mut s,w,p)=scene();
        s.integrated=true;
        for (slot,id) in [(1,"iron_sword"),(37,"iron_leggings"),(38,"iron_chestplate"),
                          (39,"iron_helmet"),(40,"shield")] {
            s.inventory[slot]=Some(Item::new(id,1));
        }
        s.entities.push(EntityInfo {
            id:8, uuid:"hunter".into(), alive:true, hostile:true, kind:"minecraft:enderman".into(),
            pos:Vec3::new(-13.5,64.,0.5),height:2.9,..Default::default()
        });
        (s,w,p.with("required",12).with("freshWorld",true).with("mixedPearls",true))
    }

    #[test]
    fn fresh_merchant_yields_only_after_roll_then_rechecks_target() {
        for mode in ["fresh","trade_lab","no_consent","blocked","merchant_return"] {
            let (mut s,mut w,mut plan)=hunting_party();
            if mode=="trade_lab" {plan.set("mixedPearls",false);}
            if mode=="no_consent" {plan.set("freshWorld",false);}
            if mode=="blocked" {w.set(BlockPos::new(-9,63,1),"lava");}
            let mut b=Barter::default();
            assert_eq!(b.next(&s,&w,&plan).unwrap().0,"player.interact_crosshair");
            s.inventory[0]=Some(Item::new(GOLD,2));
            for tick in [1,120,130] {
                s.tick=tick;
                assert_eq!(b.next(&s,&w,&Json::Null).unwrap().0,"game.get_state");
            }
            s.inventory[2]=Some(Item::new("gravel",10));
            s.tick+=2;
            let step=b.next(&s,&w,&Json::Null);
            if !matches!(mode,"fresh"|"merchant_return") {
                assert_eq!(step.unwrap().0,"player.interact_crosshair");
                continue;
            }
            assert!(step.is_none() && !b.active());
            let mut policy=crate::endgame::Endgame::default();
            if mode=="merchant_return" {
                s.entities.pop();
                assert!(policy.pearl_opportunity(&s,&w).is_none());
                assert_eq!(b.next(&s,&w,&plan).unwrap().0,"player.interact_crosshair");
                continue;
            }
            let (tool,args)=policy.pearl_opportunity(&s,&w).unwrap();
            assert_eq!(tool,"baritone.goto");
            for flag in ["allowPlace","allowBreak","allowWater","allowParkour"] {
                assert_eq!(args.b(flag),Some(false));
            }
            assert!(policy.pearl_opportunity(&s,&w).is_none(),"no repeat approach");
            s.pos.x-=8.;
            let (tool,args)=policy.pearl_opportunity(&s,&w).unwrap();
            assert_eq!(tool,"combat.start_entity");
            assert_eq!(args.s("uuid"),Some("hunter"));
            assert!(policy.pearl_opportunity(&s,&w).is_none(),"failed hunt cooldown");
        }
    }

    #[test]
    fn incidental_pearls_require_a_dry_isolated_fight_and_space_for_the_drop() {
        let (s,w,_)=hunting_party();
        assert!(crate::endgame::pearls::opportunity(&s,&w).is_some());
        for fault in 0..10 {
            let mut t=s.clone();
            let mut map=w.clone();
            match fault {
                0=>t.health=16.,
                1=>t.inventory[40]=None,
                2=>t.inventory[1]=None,
                3=>t.inventory[38]=None,
                4=>t.entities[1].custom_named=true,
                5=>t.entities[0].pos.x=-2.5,
                6=>map.set(BlockPos::new(-6,65,0),"stone"),
                7=>t.entities.push(EntityInfo{id:9,kind:"blaze".into(),alive:true,pos:s.pos,..Default::default()}),
                8=>t.inventory[2..36].fill(Some(Item::new("iron_boots",1))),
                _=>t.integrated=false,
            }
            assert!(crate::endgame::pearls::opportunity(&t,&map).is_none(),"{fault}");
        }
    }

    #[test]
    fn one_offer_then_wait_for_receipt_and_inventory() {
        let (mut s, w, p) = scene();
        let mut b = Barter::default();
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.interact_crosshair");
        assert!(b.active());
        s.tick = 12;
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
        s.inventory[0] = Some(Item::new(GOLD, 2));
        for t in [13, 80, 132] {
            s.tick = t;
            assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
        }
        s.tick = 146;
        s.entities.push(EntityInfo {
            id: 8,
            alive: true,
            kind: "item".into(),
            pos: Vec3::new(1.5, 64., 1.5),
            ..Default::default()
        });
        let (tool, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.b("allowBreak"), Some(false));
        s.entities.pop();
        s.inventory[2] = Some(Item::new("dirt", 1));
        s.tick = 160;
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
        s.inventory[1] = Some(Item::new(PEARL, 2));
        assert!(b.next(&s, &w, &p).is_none());
        assert!(!b.active());
    }

    #[test]
    fn non_pearl_receipt_allows_one_more_trade_only_after_appraisal() {
        let (mut s, w, p) = scene();
        let mut b = Barter::default();
        b.next(&s, &w, &p).unwrap();
        s.inventory[0] = Some(Item::new(GOLD, 2));
        s.tick = 1;
        b.next(&s, &w, &p).unwrap();
        s.inventory[1] = Some(Item::new("gravel", 10));
        s.tick = 120;
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
        s.tick = 125;
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.interact_crosshair");
        s.tick = 158;
        assert!(b.next(&s, &w, &p).is_none());
        assert!(!b.active());
        assert!(b.next(&s, &w, &p).is_none());
    }

    #[test]
    fn refuses_babies_brutes_anger_missing_gold_and_hazards() {
        let (s, mut w, p) = scene();
        for change in 0..9 {
            let mut bad = s.clone();
            match change {
                0 => bad.entities[0].height = 0.98,
                1 => bad.entities[0].kind = "piglin_brute".into(),
                2 => bad.entities[0].targeting_me = true,
                3 => bad.inventory.swap(36, 1),
                4 => bad.attacker = Some(7),
                5 => bad.entities.push(EntityInfo {
                    id: 8,
                    ..bad.entities[0].clone()
                }),
                6 => bad.inventory[1..36].fill(Some(Item::new("stone", 64))),
                7 => bad.entities[0].height = 0.,
                _ => w.set(BlockPos::new(1, 63, 1), "lava"),
            }
            assert!(Barter::default().next(&bad, &w, &p).is_none(), "{change}");
        }
    }

    #[test]
    fn sealed_brute_exception_ends_at_first_opening() {
        let (mut s, mut w, p) = scene();
        let pos = BlockPos::new(5, 64, 0);
        let brute = EntityInfo {
            id: 9,
            kind: "piglin_brute".into(),
            pos: pos.bottom_center(),
            ..s.entities[0].clone()
        };
        for x in -1..=1 {
            for y in 0..=2 {
                for z in -1..=1 {
                    if x != 0 || z != 0 || y == 2 {
                        w.set(pos.offset(x, y, z), "glass");
                    }
                }
            }
        }
        assert!(enclosed(&w, &brute));
        s.entities.push(brute);
        let mut b = Barter::default();
        assert!(b.next(&s, &w, &p).is_some());
        w.set(pos.offset(1, 0, 0), "air");
        assert!(b.next(&s, &w, &p).is_none());
        assert!(!b.active());
    }

    #[test]
    fn exact_target_only_and_no_unverified_retries() {
        for left in [1, 2, 3] {
            let (mut s, w, p) = scene();
            let mut b = Barter::default();
            s.crosshair = Some(Crosshair::Entity { id: 42 });
            assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.look");
            s.crosshair = Some(Crosshair::Entity { id: 7 });
            assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.interact_crosshair");
            s.tick = 2;
            s.inventory[0] = Some(Item::new(GOLD, left));
            if left == 1 {
                assert!(b.next(&s, &w, &p).is_none());
            } else {
                assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
                s.tick = 200;
                assert!(b.next(&s, &w, &p).is_none());
            }
            assert!(!b.active());
        }
    }

    #[test]
    fn follows_the_receipt_after_the_merchant_walks_away_but_never_pays_again() {
        let (mut s, w, p) = scene();
        let mut b = Barter::default();
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.interact_crosshair");
        s.inventory[0] = Some(Item::new(GOLD, 2));
        s.tick += 2;
        s.entities[0].pos = Vec3::new(10.5, 64., 0.5);
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "game.get_state");
        s.tick += 135;
        s.entities.push(EntityInfo {
            id: 22,
            alive: true,
            kind: "item".into(),
            pos: Vec3::new(2.5, 64., 1.5),
            ..Default::default()
        });
        let (action, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(action, "baritone.goto");
        assert_eq!(args.i("x"), Some(2));
        s.inventory[1] = Some(Item::new("quartz", 5));
        s.tick += 6;
        assert!(b.next(&s, &w, &p).is_none());
        assert!(!b.active());
    }

    #[test]
    fn stationary_trade_at_dry_step_never_grants_walking_or_pit_access() {
        let (s, mut w, plan) = scene();
        let merchant = s.entities[0].pos;
        let step = merchant.block().offset(0, -1, -1);
        w.set(step, "air");
        w.set(step.down(), "stone");
        assert!(!lane(&s, &w, merchant));
        assert!(trade_lane(&s, &w, merchant));
        assert_eq!(
            Barter::default().next(&s, &w, &plan).unwrap().0,
            "player.interact_crosshair"
        );
        for hazard in ["lava", "air", "gravel"] {
            w.set(step.down(), hazard);
            assert!(!trade_lane(&s, &w, merchant), "{hazard}");
        }
        w.set(step.down(), "stone");
        w.set(s.feet().offset(0, -1, 1), "air");
        assert!(!trade_lane(&s, &w, merchant));
        w.set(s.feet().offset(0, -1, 1), "stone");
        w.set(merchant.block().down(), "air");
        assert!(!trade_lane(&s, &w, merchant));
    }

    #[test]
    fn stay_on_dry_inner_cell_when_recovering_a_lip_drop() {
        let (s, mut w, _) = scene();
        w.set(BlockPos::new(4, 63, 0), "lava");
        let edge = Vec3::new(3.5, 64., 0.5);
        assert!(!lane(&s, &w, edge));
        assert_eq!(pickup(&s, &w, edge), Some(BlockPos::new(2, 64, 0)));
        w.set(BlockPos::new(3, 63, 0), "lava");
        assert_eq!(pickup(&s, &w, edge), None);
        w.set(BlockPos::new(3, 64, 0), "lava");
        assert_eq!(pickup(&s, &w, edge), None);
    }

    #[test]
    fn diagonal_recovery_keeps_a_dry_lane_and_requires_box_overlap() {
        for x in [-1, 1] {
            for z in [-1, 1] {
                let (s, mut w, _) = scene();
                let at = BlockPos::new(3 * x, 64, 3 * z);
                let item = at.bottom_center();
                let corner = at.offset(-x, 0, -z);
                for (dx, dz) in [(1, 0), (0, 1), (1, -1), (-1, 1)] {
                    w.set(at.offset(dx * x, -1, dz * z), "lava");
                }
                assert_eq!(pickup(&s, &w, item), Some(corner));
                let far = item.add(Vec3::new(0.3 * x as f64, 0., 0.));
                assert_eq!(pickup(&s, &w, far), None);
                w.set(at.down(), "lava");
                assert_eq!(pickup(&s, &w, item), None);
                w.set(at.down(), "stone");
                w.set(corner.up(), "stone");
                assert_eq!(pickup(&s, &w, item), None);
            }
        }
    }

    #[test]
    fn make_space_before_payment_without_walking_onto_a_lava_lip() {
        let (mut s, mut w, p) = scene();
        s.entities[0].pos.x = 1.45;
        let mut b = Barter::default();
        let (t, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(t, "baritone.goto");
        assert_eq!(args.i("x"), Some(-1));
        assert_eq!(args.b("allowPlace"), Some(false));
        w.set(BlockPos::new(-2, 63, 0), "lava");
        assert!(spacing(&s, &w, s.entities[0].pos).is_none());
    }

    #[test]
    fn step_out_of_short_diagonal_throw_once_before_paying() {
        let (mut s, w, p) = scene();
        s.pos = Vec3::new(3.5, 64., 4.5);
        let merchant = Vec3::new(2.4, 64., 5.9);
        s.entities[0].pos = merchant;
        let mut b = Barter::default();
        let (tool, args) = b.next(&s, &w, &p).unwrap();
        assert_eq!(tool, "baritone.goto");
        let at = BlockPos::new(args.i("x").unwrap() as i32, 64, args.i("z").unwrap() as i32);
        assert!(
            throw_separation(at.bottom_center(), merchant)
                >= throw_separation(s.pos, merchant) + 0.12
        );
        assert!(lane(&s, &w, at.bottom_center()));
        assert!(clear_throw(&w, at.bottom_center(), merchant));
        s.pos = at.bottom_center();
        assert_eq!(b.next(&s, &w, &p).unwrap().0, "player.interact_crosshair");
    }

    #[test]
    fn shifts_away_from_quartz_corner_before_opening_a_trade() {
        let (mut s, mut w, p) = scene();
        s.pos = Vec3::new(6.210108582076229, 64., 6.208485573252959);
        s.entities[0].pos = Vec3::new(8.438232421875, 64., 7.1708984375);
        for y in [64, 65] {
            w.set(BlockPos::new(7, y, 7), "smooth_quartz");
        }
        let merchant = s.entities[0].pos;
        assert!(lane(&s, &w, merchant));
        assert!(!clear_throw(&w, s.pos, merchant));
        let (tool, args) = Barter::default().next(&s, &w, &p).unwrap();
        assert_eq!(tool, "baritone.goto");
        let at = BlockPos::new(args.i("x").unwrap() as i32, 64, args.i("z").unwrap() as i32);
        assert!(clear_throw(&w, at.bottom_center(), merchant));
        assert!(lane(&s, &w, at.bottom_center()));
    }
}
