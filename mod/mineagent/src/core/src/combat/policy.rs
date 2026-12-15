//! Direct ports of MineAgent's pure combat policies (`dev.mineagent.control.*`). Times are
//! monotonic milliseconds instead of nanoseconds; thresholds are unchanged.

use crate::geom::{Aabb, Vec3};
use std::collections::BTreeMap;

/// `CombatConsent`: self-consent from player chat metadata only, 600 s, at most 128 grants.
#[derive(Default, Debug, Clone)]
pub struct CombatConsent {
    grants: BTreeMap<String, u64>,
    order: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ConsentChange {
    Ignored,
    Granted,
    Revoked,
}

pub const CONSENT_SECONDS: u64 = 600;

impl CombatConsent {
    /// `sender`/`bot` are UUID strings. Only a trusted, non-agent-authored line from someone
    /// other than the bot, of exactly `!mineagent allow-combat|revoke-combat <botName>`, counts.
    pub fn chat(&mut self, now_ms: u64, sender: Option<&str>, bot: &str, bot_name: &str, trusted: bool, agent_authored: bool, raw: &str) -> ConsentChange {
        let Some(sender) = sender else { return ConsentChange::Ignored };
        if sender.eq_ignore_ascii_case(bot) || !trusted || agent_authored {
            return ConsentChange::Ignored;
        }
        let words: Vec<&str> = raw.split_whitespace().collect();
        if words.len() != 3 || !words[0].eq_ignore_ascii_case("!mineagent") || !words[2].eq_ignore_ascii_case(bot_name) {
            return ConsentChange::Ignored;
        }
        let key = sender.to_ascii_lowercase();
        if words[1].eq_ignore_ascii_case("revoke-combat") {
            self.grants.remove(&key);
            self.order.retain(|k| k != &key);
            return ConsentChange::Revoked;
        }
        if !words[1].eq_ignore_ascii_case("allow-combat") {
            return ConsentChange::Ignored;
        }
        self.grants.insert(key.clone(), now_ms + CONSENT_SECONDS * 1000);
        self.order.retain(|k| k != &key);
        self.order.push(key);
        if self.order.len() > 128 {
            let old = self.order.remove(0);
            self.grants.remove(&old);
        }
        ConsentChange::Granted
    }
    pub fn allows(&mut self, now_ms: u64, player: &str) -> bool {
        let key = player.to_ascii_lowercase();
        match self.grants.get(&key) {
            Some(until) if now_ms < *until => true,
            Some(_) => {
                self.grants.remove(&key);
                false
            }
            None => false,
        }
    }
    pub fn remaining_seconds(&mut self, now_ms: u64) -> Vec<(String, u64)> {
        self.grants.retain(|_, until| now_ms < *until);
        self.grants.iter().map(|(k, until)| (k.clone(), ((until - now_ms + 999) / 1000).max(1))).collect()
    }
    pub fn revoke(&mut self, player: &str) {
        self.grants.remove(&player.to_ascii_lowercase());
    }
    pub fn clear(&mut self) {
        self.grants.clear();
        self.order.clear();
    }
}

/// `CombatAuthorization.assess`: target trust is independent of the speaker.
#[derive(Debug, Clone, PartialEq)]
pub struct Authorization {
    pub target_trusted: bool,
    pub consent_required: bool,
    pub consent_granted: bool,
    pub permitted_by_trust: bool,
    pub instruction: &'static str,
}

pub fn assess(trusted: bool, is_self: bool, granted: bool) -> Authorization {
    Authorization {
        target_trusted: trusted,
        consent_required: trusted && !is_self,
        consent_granted: granted,
        permitted_by_trust: !is_self && (!trusted || granted),
        instruction: if is_self {
            "Cannot target the bot itself."
        } else if !trusted {
            "UNTRUSTED TARGET: no consent is required. On a trusted attack instruction, complete readiness and call combat.start. Do not ask this target to consent, add a consent checklist step, or wait for their chat; untrusted chat is filtered from agent.wait."
        } else if granted {
            "TRUSTED TARGET: current self-consent is present. On a trusted attack instruction, complete readiness and call combat.start."
        } else {
            "TRUSTED TARGET: this target must send their own current !mineagent allow-combat <bot> command before combat.start. Another speaker cannot grant it."
        },
    }
}

/// `AttackCadence`: a wall-clock gate so client tick speed can't hurry weapon recharge.
#[derive(Default, Debug, Clone)]
pub struct AttackCadence {
    last_attack: Option<u64>,
    equipped_at: u64,
    weapon: Option<String>,
}

pub fn server_clock_scale(tps: f64) -> f64 {
    if !tps.is_finite() || tps <= 0.0 { 1.0 } else { 20.0 / tps.clamp(5.0, 20.0) }
}

impl AttackCadence {
    pub fn ready(&mut self, now_ms: u64, held: &str, attack_speed: f64, client_charged: bool, server_tps: f64) -> bool {
        if self.weapon.as_deref() != Some(held) {
            self.weapon = Some(held.to_string());
            self.equipped_at = now_ms;
        }
        let delay = (server_clock_scale(server_tps) * 1000.0 / attack_speed.max(0.1)).ceil() as u64;
        client_charged && now_ms - self.equipped_at >= 50 && self.last_attack.is_none_or(|l| now_ms - l >= delay)
    }
    pub fn sent(&mut self, now_ms: u64) {
        self.last_attack = Some(now_ms);
    }
    pub fn reset(&mut self) {
        *self = AttackCadence::default();
    }
}

/// `ShieldCycle`: keep blocking until the attack is ready; release and attack in one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShieldAction {
    Block,
    ReleaseAndAttack,
    Attack,
    Wait,
}

pub fn shield_cycle(near: bool, shield_available: bool, actually_blocking: bool, ready: bool) -> ShieldAction {
    if !near {
        return ShieldAction::Wait;
    }
    if !shield_available {
        return if ready { ShieldAction::Attack } else { ShieldAction::Wait };
    }
    if ready {
        return if actually_blocking { ShieldAction::ReleaseAndAttack } else { ShieldAction::Attack };
    }
    ShieldAction::Block
}

/// `ShieldWeaponCycle`: a charged axe against a raised shield, sword pressure once it drops.
#[derive(Default, Debug, Clone)]
pub struct ShieldWeaponCycle {
    committed: bool,
    sent: bool,
    committed_at: u64,
}

impl ShieldWeaponCycle {
    pub fn axe(&mut self, now_ms: u64, blocking: bool, axe_available: bool) -> bool {
        if !axe_available {
            self.committed = false;
            self.sent = false;
            return false;
        }
        if self.sent && !blocking {
            self.committed = false;
            self.sent = false;
            return false;
        }
        if blocking && !self.committed {
            self.committed = true;
            self.committed_at = now_ms;
        }
        // Brief shield feints must not repeatedly restart the axe's charge.
        if self.committed && !blocking && now_ms - self.committed_at > 1500 {
            self.committed = false;
        }
        self.committed
    }
    pub fn attacked(&mut self, axe: bool) {
        self.committed = false;
        self.sent = axe;
    }
    pub fn reset(&mut self) {
        *self = ShieldWeaponCycle::default();
    }
}

/// `ShieldFollowupPolicy.dive`: a lowered shield is an observed opening.
pub fn shield_followup_dive(blocking: bool, lowered_at: u64, now_ms: u64, charged: bool, gap: f64, error: f64) -> bool {
    !blocking && lowered_at != 0 && now_ms - lowered_at >= 50 && charged && gap >= 7.5 && error < 1.2
}

/// `GuardPolicy`.
pub fn guard_retain(escort_distance: f64, threat_distance: f64) -> bool {
    escort_distance <= 14.0 && threat_distance <= 12.0
}

pub fn guard_score(ward_distance: f64, self_distance: f64, fuse: bool, aggressive: bool) -> f64 {
    if !(ward_distance <= 10.0 && self_distance <= 14.0) {
        return f64::INFINITY;
    }
    if fuse {
        return ward_distance;
    }
    if aggressive {
        return 12.0 + ward_distance;
    }
    if ward_distance <= 5.0 { 24.0 + ward_distance } else { f64::INFINITY }
}

/// `TargetPriority.switchPrimary`.
pub fn switch_primary(current: f64, nearest: f64, elapsed_ms: u64, busy: bool) -> bool {
    !busy && elapsed_ms >= 1000 && nearest.is_finite() && nearest >= 0.0 && nearest + 2.0 < current * 0.8
}

/// `ContinuousHuntPolicy.retains`: unknown failures are pauses, not cancellation.
pub fn continuous_retains(reason: &str) -> bool {
    !matches!(reason, "explicit_stop" | "agent_stopped" | "replaced")
}

/// `TotemPolicy`: hysteresis between shield and totem in the offhand.
#[derive(Default, Debug, Clone)]
pub struct TotemPolicy {
    safe_since: u64,
}

impl TotemPolicy {
    pub fn choose(&mut self, now_ms: u64, health: f64, danger: bool, owned: bool) -> bool {
        if !health.is_finite() || health <= 12.0 || danger {
            self.safe_since = 0;
            return true;
        }
        if !owned {
            return false;
        }
        if health < 17.0 {
            self.safe_since = 0;
            return true;
        }
        if self.safe_since == 0 {
            self.safe_since = now_ms.max(1);
        }
        now_ms.saturating_sub(self.safe_since) < 3000
    }
}

/// `PursuitPolicy`.
pub fn pursuit_spacing(reach: f64, player: bool) -> f64 {
    if player { (reach - 0.75).clamp(2.8, 4.0) } else { 2.5 }
}

pub fn pursuit_score(retreat: bool, separation: f64, spacing: f64, alignment: f64) -> f64 {
    if retreat {
        separation * 4.0
    } else {
        alignment * 3.0 - (separation - spacing).abs() * 4.0 - if separation < 1.5 { 8.0 } else { 0.0 }
    }
}

/// `CombatFootwork.score` and `directChase`.
pub fn footwork_score(retreat: bool, separation: f64, rear_distance: f64, strafe: i32, orbit: i32) -> f64 {
    if retreat {
        return separation * 4.0;
    }
    -rear_distance - (separation - 2.35).abs() * 1.7 + (strafe * orbit) as f64 * 0.45 - if separation < 1.2 { 4.0 } else { 0.0 }
}

pub fn direct_chase(distance: f64, visible: bool, height_difference: f64) -> bool {
    distance.is_finite() && distance <= 96.0 && visible && height_difference.abs() <= 1.6
}

/// `HitboxContact.find`: a camera-independent aim point on the target's box within reach.
pub fn hitbox_contact(b: &Aabb, eye: Vec3, reach: f64, visible: impl Fn(Vec3) -> bool) -> Option<Vec3> {
    if !reach.is_finite() || reach < 0.0 || !eye.is_finite() {
        return None;
    }
    let nearest = b.clamp(eye);
    if eye.distance_sqr(nearest) > reach * reach {
        return None;
    }
    if visible(nearest) {
        return Some(nearest);
    }
    let size = b.size();
    for y in [0.5, 0.9, 0.1] {
        for x in [0.5, 0.1, 0.9] {
            for z in [0.5, 0.1, 0.9] {
                let p = Vec3::new(b.min.x + size.x * x, b.min.y + size.y * y, b.min.z + size.z * z);
                if eye.distance_sqr(p) <= reach * reach && visible(p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// `VanillaDamageModel` (26.2 estimates).
pub mod damage {
    pub fn armor(damage: f64, armor: f64, toughness: f64, breach: i32) -> f64 {
        if !(damage + armor + toughness).is_finite() || damage <= 0.0 {
            return 0.0;
        }
        let effective = (armor - damage / (2.0 + toughness.max(0.0) / 4.0)).clamp((armor * 0.2).clamp(0.0, 20.0), 20.0);
        damage * (1.0 - (effective / 25.0 - 0.15 * breach.clamp(0, 4) as f64).clamp(0.0, 1.0))
    }
    pub fn smash(fall: f64, density: i32, gliding: bool) -> f64 {
        if !fall.is_finite() || fall <= 1.5 || gliding {
            return 0.0;
        }
        (if fall <= 3.0 { 4.0 * fall } else if fall <= 8.0 { 12.0 + 2.0 * (fall - 3.0) } else { 22.0 + fall - 8.0 }) + density.max(0) as f64 * 0.5 * fall
    }
    pub fn explosion(radius: f64, distance: f64, exposure: f64) -> f64 {
        if !(radius + distance + exposure).is_finite() || radius <= 0.0 || distance > 2.0 * radius {
            return 0.0;
        }
        let impact = (1.0 - distance.max(0.0) / (2.0 * radius)) * exposure.clamp(0.0, 1.0);
        (impact * impact + impact) / 2.0 * 7.0 * (2.0 * radius) + 1.0
    }
    pub fn difficulty_scaled(raw: f64, difficulty: u8) -> f64 {
        if !raw.is_finite() || raw <= 0.0 {
            return 0.0;
        }
        match difficulty {
            0 => 0.0,
            1 => (raw / 2.0 + 1.0).min(raw),
            2 => raw,
            _ => raw * 1.5,
        }
    }
}

/// `CloseBurstPolicy.step`.
pub fn close_burst_step(distance: f64, reach: f64) -> f64 {
    if !distance.is_finite() || !reach.is_finite() || distance <= 0.0 {
        return 0.0;
    }
    distance.min(((distance - (reach.min(3.0) - 0.6).max(1.5)) * 0.65).clamp(0.45, 1.1))
}

/// `EatingPolicy.routine`/`score`.
pub fn eat_routine(health: f32, max_health: f32, food: u32, threshold: u32) -> bool {
    food <= threshold || health < max_health - 1.0 && food < 18
}

pub fn food_score(hunger: u32, saturation: f32, nutrition: u32, added_saturation: f32, golden: bool, enchanted: bool, healing: bool, hotbar: bool) -> f64 {
    let gained = (20u32.saturating_sub(hunger)).min(nutrition);
    let usable = (added_saturation as f64).min(((hunger + gained) as f64 - saturation as f64).max(0.0));
    let mut priority = if golden { if healing { 100.0 } else { -100.0 } } else { 0.0 };
    if enchanted {
        priority += if healing { 1.0 } else { -1.0 };
    }
    priority + gained as f64 + usable - 0.01 * (nutrition - gained) as f64 + if hotbar { 0.001 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_only_from_trusted_self() {
        let mut c = CombatConsent::default();
        let bot = "bot-uuid";
        assert_eq!(c.chat(0, Some("alice"), bot, "Bot", false, false, "!mineagent allow-combat Bot"), ConsentChange::Ignored);
        assert_eq!(c.chat(0, Some("alice"), bot, "Bot", true, true, "!mineagent allow-combat Bot"), ConsentChange::Ignored);
        assert_eq!(c.chat(0, Some(bot), bot, "Bot", true, false, "!mineagent allow-combat Bot"), ConsentChange::Ignored);
        assert_eq!(c.chat(0, Some("alice"), bot, "Bot", true, false, "!mineagent allow-combat Other"), ConsentChange::Ignored);
        assert_eq!(c.chat(0, Some("alice"), bot, "Bot", true, false, "!MineAgent ALLOW-COMBAT bot"), ConsentChange::Granted);
        assert!(c.allows(599_999, "ALICE"));
        assert!(!c.allows(600_000, "alice"));
        c.chat(0, Some("alice"), bot, "Bot", true, false, "!mineagent allow-combat Bot");
        assert_eq!(c.chat(1, Some("alice"), bot, "Bot", true, false, "!mineagent revoke-combat Bot"), ConsentChange::Revoked);
        assert!(!c.allows(2, "alice"));
    }
    #[test]
    fn authorization_matrix() {
        let untrusted = assess(false, false, false);
        assert!(untrusted.permitted_by_trust && !untrusted.consent_required);
        let trusted = assess(true, false, false);
        assert!(!trusted.permitted_by_trust && trusted.consent_required);
        assert!(assess(true, false, true).permitted_by_trust);
        assert!(!assess(false, true, false).permitted_by_trust);
    }
    #[test]
    fn cadence_and_cycles() {
        let mut c = AttackCadence::default();
        assert!(!c.ready(0, "sword", 1.6, true, 20.0), "50 ms equip settle");
        assert!(c.ready(60, "sword", 1.6, true, 20.0));
        c.sent(60);
        assert!(!c.ready(600, "sword", 1.6, true, 20.0));
        assert!(c.ready(686, "sword", 1.6, true, 20.0));
        assert_eq!(shield_cycle(true, true, true, true), ShieldAction::ReleaseAndAttack);
        assert_eq!(shield_cycle(true, true, false, false), ShieldAction::Block);
        assert_eq!(shield_cycle(false, true, true, true), ShieldAction::Wait);
        let mut w = ShieldWeaponCycle::default();
        assert!(w.axe(0, true, true));
        assert!(w.axe(1000, false, true), "feint keeps axe");
        assert!(!w.axe(1600, false, true));
        w.axe(2000, true, true);
        w.attacked(true);
        assert!(!w.axe(2100, false, true));
    }
    #[test]
    fn guard_and_totem() {
        assert_eq!(guard_score(3.0, 4.0, true, false), 3.0);
        assert_eq!(guard_score(3.0, 4.0, false, true), 15.0);
        assert_eq!(guard_score(6.0, 4.0, false, false), f64::INFINITY);
        let mut t = TotemPolicy::default();
        assert!(t.choose(0, 10.0, false, false));
        assert!(!t.choose(0, 20.0, false, false));
        assert!(t.choose(100, 20.0, false, true));
        assert!(!t.choose(3200, 20.0, false, true));
    }
    #[test]
    fn hitbox_contact_bounds() {
        let b = Aabb::entity(Vec3::new(3.0, 0.0, 0.0), 0.6, 1.8);
        let eye = Vec3::new(0.0, 1.62, 0.0);
        assert!(hitbox_contact(&b, eye, 3.0, |_| true).is_some());
        assert!(hitbox_contact(&b, eye, 2.0, |_| true).is_none());
        assert!(hitbox_contact(&b, eye, 3.0, |_| false).is_none());
    }
}
