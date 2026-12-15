use super::*;
use crate::combat::policy::Authorization;

fn same_uuid(a: &str, b: &str) -> bool {
    !a.is_empty()
        && a.bytes()
            .filter(|c| *c != b'-')
            .map(|c| c.to_ascii_lowercase())
            .eq(b
                .bytes()
                .filter(|c| *c != b'-')
                .map(|c| c.to_ascii_lowercase()))
}

impl Brain {
    pub(super) fn authorize_target(&mut self, target: &TargetSpec, s: &Snapshot) -> Authorization {
        let (name, id) = match target {
            TargetSpec::Player(name) => {
                let id = s.player_named(name).map(|e| e.uuid.as_str()).or_else(|| {
                    s.players
                        .iter()
                        .find(|(_, n)| n.eq_ignore_ascii_case(name))
                        .map(|(id, _)| id.as_str())
                });
                (Some(name.as_str()), id)
            }
            TargetSpec::Entity(id) => {
                let e = s.entities.iter().find(|e| same_uuid(&e.uuid, id));
                if e.is_some_and(|e| !e.is_player) && !same_uuid(id, &s.player_uuid) {
                    return assess(false, false, false);
                }
                let name = e.and_then(|e| e.name.as_deref()).or_else(|| {
                    s.players
                        .iter()
                        .find(|(u, _)| same_uuid(u, id))
                        .map(|(_, n)| n.as_str())
                });
                (name, Some(id.as_str()))
            }
        };
        let is_self = name.is_some_and(|n| n.eq_ignore_ascii_case(&s.player_name))
            || id.is_some_and(|id| same_uuid(id, &s.player_uuid));
        let trusted = self.trust.trusted(name, id)
            || id.is_some_and(|id| self.trust.trusted_uuids.iter().any(|u| same_uuid(id, u)));
        let granted = if let Some(id) = id.filter(|id| !id.is_empty()) {
            self.consent.allows(s.millis, id) || self.consent.allows(s.millis, &id.replace('-', ""))
        } else {
            name.is_some_and(|n| self.consent.allows(s.millis, n))
        };
        assess(trusted, is_self, granted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{GridWorld, Sim};
    #[test]
    fn both_identifiers_and_late_joins_are_checked() {
        let sim = Sim::new(GridWorld::flat(), Vec3::new(0.5, 64., 0.5));
        let mut s = sim.snapshot();
        let mut b = Brain::new("test", "test".into());
        b.trust.trusted_usernames.push("Friend".into());
        let args = Json::obj().with("uuid", "aabbccdd");
        b.call("combat.start_entity", &args, &s, &sim.world);
        assert!(b.combat.order.is_some());
        s.players.push(("aabb-ccdd".into(), "Friend".into()));
        b.tick(&s, &sim.world);
        assert!(b.combat.order.is_none());
        assert_eq!(
            b.call("combat.start_entity", &args, &s, &sim.world)
                .s("error"),
            Some("consent_required")
        );
        b.trust.trusted_usernames.clear();
        b.trust.trusted_uuids.push("aabbccdd".into());
        assert_eq!(
            b.call(
                "combat.start",
                &Json::obj().with("player", "Friend"),
                &s,
                &sim.world
            )
            .s("error"),
            Some("consent_required")
        );
        assert_eq!(
            b.call(
                "combat.start_entity",
                &Json::obj().with("uuid", s.player_uuid.clone()),
                &s,
                &sim.world
            )
            .s("error"),
            Some("invalid_target")
        );
    }
}
