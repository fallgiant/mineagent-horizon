//! `agent.verify` / `agent.watch` conditions (VerificationController port): inventory,
//! health, block, position and exact-target defeat after a pre-fight event cursor.

use super::EventStore;
use crate::blocks::BlockView;
use crate::geom::BlockPos;
use crate::inventory::normalize;
use crate::json::Json;
use crate::snapshot::Snapshot;

pub struct Watch {
    pub id: String,
    pub conditions: Vec<Json>,
    pub deadline_ms: u64,
}

pub fn evaluate(s: &Snapshot, world: &dyn BlockView, events: &EventStore, conditions: &[Json]) -> Result<Json, (String, String)> {
    if conditions.is_empty() || conditions.len() > 64 {
        return Err(("invalid_arguments".into(), "1 to 64 conditions".into()));
    }
    let mut all = true;
    let mut evidence = Vec::new();
    for c in conditions {
        let kind = c.s("kind").ok_or(("invalid_arguments".to_string(), "condition kind is required".to_string()))?;
        let (passed, observed): (bool, Json) = match kind {
            "entity_defeated" => {
                let uuid = c.s("uuid").ok_or(("invalid_arguments".into(), "entity_defeated requires uuid".into()))?;
                let epoch = c.s("epoch").ok_or(("invalid_arguments".into(), "entity_defeated requires epoch".into()))?;
                let after = c.i("afterEventId").ok_or(("invalid_arguments".into(), "entity_defeated requires a pre-combat afterEventId".into()))?;
                let fact = if epoch == events.epoch {
                    events.events.iter().find(|e| {
                        e.id as i64 > after
                            && (e.kind == "target_defeated" || e.kind == "entity_died")
                            && e.data.get("target").and_then(|t| t.s("uuid")).or(e.data.s("uuid")).is_some_and(|u| u.eq_ignore_ascii_case(uuid))
                    })
                } else {
                    None
                };
                (fact.is_some(), fact.map(|f| f.to_json()).unwrap_or(Json::Null))
            }
            "inventory" => {
                let item = normalize(c.s("item").ok_or(("invalid_arguments".into(), "inventory requires item".into()))?);
                let count = c.i("count").unwrap_or(1).clamp(0, 1_000_000) as u32;
                let actual = s.count(&item);
                (actual >= count, Json::from(actual))
            }
            "health" => {
                let min = c.f("minimum").unwrap_or(20.0);
                (!s.dead && s.health as f64 >= min, Json::from(s.health))
            }
            "block" | "position" => {
                for axis in ["x", "y", "z", "dimension"] {
                    if c.get(axis).is_none() {
                        return Err(("invalid_arguments".into(), format!("{kind} requires {axis}")));
                    }
                }
                let target = BlockPos::new(c.i("x").unwrap_or(0) as i32, c.i("y").unwrap_or(0) as i32, c.i("z").unwrap_or(0) as i32);
                let dimension = c.s("dimension").unwrap_or("");
                if s.dimension != dimension {
                    (false, Json::Null)
                } else if kind == "block" {
                    let want = normalize(c.s("block").ok_or(("invalid_arguments".into(), "block requires block".into()))?);
                    match world.block(target) {
                        Some(b) => {
                            let id = format!("minecraft:{}", b.id);
                            (id == want, Json::from(id))
                        }
                        None => (false, Json::Null),
                    }
                } else {
                    let d = s.pos.distance(target.bottom_center());
                    (d <= c.f("radius").unwrap_or(2.0), Json::from((d * 100.0).round() / 100.0))
                }
            }
            "food" => {
                let min = c.i("minimum").unwrap_or(20);
                (s.food as i64 >= min, Json::from(s.food))
            }
            _ => return Err(("invalid_arguments".into(), "Unknown condition kind".into())),
        };
        all &= passed;
        evidence.push(Json::obj().with("condition", c.clone()).with("observed", observed).with("passed", passed));
    }
    Ok(Json::obj().with("passed", all).with("evidence", evidence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::GridWorld;
    use crate::snapshot::Item;
    #[test]
    fn conditions() {
        let mut s = Snapshot { dimension: "minecraft:overworld".into(), health: 20.0, inventory: vec![None; 41], ..Default::default() };
        s.inventory[0] = Some(Item::new("oak_log", 5));
        let w = GridWorld::flat();
        let mut ev = EventStore::new("e1".into());
        let conds = Json::parse(r#"[{"kind":"inventory","item":"oak_log","count":4},{"kind":"block","x":0,"y":63,"z":0,"dimension":"minecraft:overworld","block":"stone"}]"#).unwrap();
        let r = evaluate(&s, &w, &ev, conds.as_array().unwrap()).unwrap();
        assert_eq!(r.b("passed"), Some(true));
        let before = ev.cursor() as i64;
        let defeat = Json::parse(&format!(r#"[{{"kind":"entity_defeated","uuid":"abc","epoch":"e1","afterEventId":{before}}}]"#)).unwrap();
        assert_eq!(evaluate(&s, &w, &ev, defeat.as_array().unwrap()).unwrap().b("passed"), Some(false));
        ev.push("target_defeated", 0, Json::obj().with("target", Json::obj().with("uuid", "ABC")));
        assert_eq!(evaluate(&s, &w, &ev, defeat.as_array().unwrap()).unwrap().b("passed"), Some(true));
        assert!(evaluate(&s, &w, &ev, Json::parse(r#"[{"kind":"weird"}]"#).unwrap().as_array().unwrap()).is_err());
    }
}
