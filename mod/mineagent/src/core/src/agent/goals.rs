//! Persistent goal and checklist (`GoalManager` port). Persistence is the adapter's job: it
//! saves `to_json()` and restores with `from_json()`.

use super::iso;
use crate::json::Json;

#[derive(Debug, PartialEq)]
pub struct GoalError {
    pub code: &'static str,
    pub message: String,
}

fn err(code: &'static str, message: impl Into<String>) -> GoalError {
    GoalError { code, message: message.into() }
}

#[derive(Default, Clone, Debug)]
pub struct Goals {
    pub active: Option<Json>,
    pub last_finished: Option<Json>,
    seq: u64,
}

fn step(id: &str, title: &str, kind: &str) -> Json {
    Json::obj().with("id", id).with("title", title).with("kind", kind).with("status", "pending")
}

fn default_checklist(extra: Option<&Json>) -> Result<Vec<Json>, GoalError> {
    let mut out = vec![step("assess", "Inspect inventory and assess requirements", "assess"), step("prepare", "Gather missing resources", "prepare")];
    match extra.and_then(Json::as_array) {
        Some(items) if !items.is_empty() => {
            let validated = validate_steps(items)?;
            out.extend(validated);
        }
        _ => out.push(step("execute", "Execute the task", "execute")),
    }
    out.push(step("verify", "Verify success criteria and cleanup", "verify"));
    Ok(out)
}

fn validate_steps(items: &[Json]) -> Result<Vec<Json>, GoalError> {
    if items.len() > 32 {
        return Err(err("invalid_arguments", "Maximum 32 additional steps"));
    }
    let mut ids: Vec<String> = vec!["assess".into(), "prepare".into(), "verify".into()];
    let mut out = Vec::new();
    for item in items {
        if item.as_object().is_none() {
            return Err(err("invalid_arguments", "Checklist entries must be objects"));
        }
        let id = item.s("id").filter(|s| !s.trim().is_empty()).ok_or_else(|| err("invalid_arguments", "Each step needs an id"))?;
        let title = item.s("title").filter(|s| !s.trim().is_empty()).ok_or_else(|| err("invalid_arguments", "Each step needs a title"))?;
        let kind = item.s("kind").unwrap_or("execute");
        if ids.iter().any(|i| i == id) {
            return Err(err(
                "invalid_arguments",
                format!("Step ID '{id}' is duplicate or reserved. Use a unique ID. MineAgent adds assess, prepare and verify automatically."),
            ));
        }
        if !matches!(kind, "prepare" | "execute" | "verify") {
            return Err(err("invalid_arguments", format!("For step '{id}' choose kind prepare, execute or verify.")));
        }
        ids.push(id.to_string());
        out.push(step(id, title, kind));
    }
    Ok(out)
}

impl Goals {
    pub fn to_json(&self) -> Json {
        Json::obj().with("active", self.active.clone()).with("lastFinished", self.last_finished.clone())
    }
    pub fn from_json(j: &Json) -> Self {
        Goals {
            active: j.get("active").filter(|v| !v.is_null()).cloned(),
            last_finished: j.get("lastFinished").filter(|v| !v.is_null()).cloned(),
            seq: 0,
        }
    }

    fn checklist(&self) -> Vec<Json> {
        self.active.as_ref().and_then(|a| a.get("checklist")).and_then(Json::as_array).cloned().unwrap_or_default()
    }
    fn set_checklist(&mut self, list: Vec<Json>, now: u64) {
        if let Some(a) = self.active.as_mut() {
            a.set("checklist", Json::Arr(list));
            a.set("updatedAt", iso(now));
        }
    }

    pub fn state(&self) -> Json {
        let next = self
            .checklist()
            .iter()
            .find(|s| s.s("status") != Some("completed"))
            .and_then(|s| s.s("id").map(str::to_string))
            .unwrap_or_else(|| "finish".into());
        Json::obj()
            .with("active", self.active.is_some())
            .with("goal", self.active.clone())
            .with("nextStep", if self.active.is_some() { Json::from(next) } else { Json::Null })
            .with("lastFinished", self.last_finished.clone())
    }

    pub fn set(&mut self, now: u64, objective: &str, success: Option<&str>, source: Option<&str>, checklist: Option<&Json>) -> Result<Json, GoalError> {
        if objective.trim().is_empty() {
            return Err(err("invalid_arguments", "Goal objective must not be blank"));
        }
        let list = default_checklist(checklist)?;
        self.seq += 1;
        let mut g = Json::obj()
            .with("id", format!("goal-{}-{}", now, self.seq))
            .with("objective", objective.trim())
            .with("successCriteria", success.map(str::trim).filter(|s| !s.is_empty()))
            .with("source", source.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("local_harness"))
            .with("status", "active")
            .with("createdAt", iso(now))
            .with("updatedAt", iso(now));
        g.set("checklist", Json::Arr(list));
        self.active = Some(g);
        Ok(self.state())
    }

    fn require_active(&self) -> Result<(), GoalError> {
        if self.active.is_none() {
            return Err(err("no_active_goal", "Set a concrete goal first"));
        }
        Ok(())
    }

    pub fn update_step(&mut self, now: u64, id: &str, status: &str, evidence: Option<&str>) -> Result<Json, GoalError> {
        self.require_active()?;
        if !matches!(status, "pending" | "active" | "completed") {
            return Err(err("invalid_arguments", "Step status must be pending, active or completed"));
        }
        if status == "completed" && evidence.is_none_or(|e| e.trim().is_empty()) {
            return Err(err("verification_required", "Completion requires observed evidence"));
        }
        let mut list = self.checklist();
        let Some(step) = list.iter_mut().find(|s| s.s("id") == Some(id)) else {
            let known: Vec<String> = list.iter().filter_map(|s| s.s("id").map(str::to_string)).collect();
            return Err(err("not_found", format!("Unknown checklist step {id}. Valid step IDs: {}", known.join(", "))));
        };
        // Execute steps need verified readiness first.
        if step.s("kind") == Some("execute") && status != "pending" {
            let ready = self.active.as_ref().and_then(|a| a.get("assessment")).and_then(|a| a.b("ready")).unwrap_or(false);
            if !ready {
                return Err(err("readiness_required", "Run agent.goal_assess and complete preparation before executing"));
            }
        }
        step.set("status", status);
        step.set("evidence", evidence.map(str::to_string));
        step.set("updatedAt", iso(now));
        self.set_checklist(list, now);
        Ok(self.state())
    }

    pub fn add_steps(&mut self, now: u64, steps: &Json) -> Result<Json, GoalError> {
        self.require_active()?;
        let items = steps.as_array().ok_or_else(|| err("invalid_arguments", "steps must be an array"))?;
        let additions = validate_steps(items)?;
        let list = self.checklist();
        if list.len() + additions.len() > 40 {
            return Err(err("invalid_arguments", "Maximum 40 checklist steps"));
        }
        for a in &additions {
            if list.iter().any(|s| s.s("id") == a.s("id")) {
                return Err(err("invalid_arguments", "Duplicate step ID"));
            }
        }
        // New preparation precedes unfinished execution and verification.
        let (prep, other): (Vec<Json>, Vec<Json>) = additions.into_iter().partition(|a| a.s("kind") == Some("prepare"));
        let mut merged = Vec::new();
        let mut inserted = false;
        for s in list {
            if !inserted && s.s("status") != Some("completed") && !matches!(s.s("kind"), Some("assess") | Some("prepare")) {
                merged.extend(prep.iter().cloned());
                inserted = true;
            }
            if s.s("id") == Some("verify") {
                if !inserted {
                    merged.extend(prep.iter().cloned());
                    inserted = true;
                }
                merged.extend(other.iter().cloned());
            }
            merged.push(s);
        }
        self.set_checklist(merged, now);
        Ok(self.state())
    }

    pub fn assess(&mut self, now: u64, requirements: &Json, evidence: &Json, reasoning: &str) -> Result<Json, GoalError> {
        self.require_active()?;
        let ready = evidence.b("ready").unwrap_or(false);
        let mut list = self.checklist();
        if !ready {
            for s in list.iter_mut() {
                if s.s("kind") == Some("execute") && s.s("status") == Some("active") {
                    s.set("status", "pending");
                    s.set("evidence", "Execution paused: readiness assessment failed");
                }
            }
        }
        for s in list.iter_mut() {
            match s.s("id") {
                Some("assess") => {
                    s.set("status", "completed");
                    s.set("evidence", format!("Inventory inspected: {reasoning}"));
                }
                Some("prepare") => {
                    s.set("status", if ready { "completed" } else { "active" });
                    s.set("evidence", if ready { "Declared resource requirements verified" } else { "Gather missing resources and reassess" });
                }
                _ => {}
            }
        }
        if let Some(a) = self.active.as_mut() {
            a.set(
                "assessment",
                Json::obj().with("requirements", requirements.clone()).with("evidence", evidence.clone()).with("reasoning", reasoning).with("ready", ready).with("assessedAt", iso(now)),
            );
        }
        self.set_checklist(list, now);
        Ok(self.state().with("inventoryAssessment", evidence.clone()))
    }

    pub fn finish(&mut self, now: u64, outcome: &str, summary: Option<&str>, clear: bool) -> Result<Json, GoalError> {
        let Some(mut g) = self.active.take() else {
            return Err(err("no_active_goal", "There is no active goal to finish"));
        };
        let status = if clear { "cleared" } else { outcome };
        if !clear && !matches!(outcome, "completed" | "failed") {
            self.active = Some(g);
            return Err(err("invalid_arguments", "outcome must be completed or failed"));
        }
        g.set("status", status);
        g.set("finishedAt", iso(now));
        if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
            g.set("summary", s.trim());
        }
        self.last_finished = Some(g);
        Ok(self.state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle() {
        let mut g = Goals::default();
        assert_eq!(g.update_step(0, "x", "active", None).unwrap_err().code, "no_active_goal");
        g.set(0, "build shelter", Some("roof"), None, None).unwrap();
        assert_eq!(g.state().s("nextStep"), Some("assess"));
        assert_eq!(g.update_step(0, "nope", "active", None).unwrap_err().code, "not_found");
        assert_eq!(g.update_step(0, "assess", "completed", None).unwrap_err().code, "verification_required");
        assert_eq!(g.update_step(0, "execute", "active", None).unwrap_err().code, "readiness_required");
        g.assess(1, &Json::obj(), &Json::obj().with("ready", false), "no wood").unwrap();
        g.add_steps(2, &Json::parse(r#"[{"id":"wood","title":"Get wood","kind":"prepare"}]"#).unwrap()).unwrap();
        let ids: Vec<String> = g.state().get("goal").unwrap().get("checklist").unwrap().as_array().unwrap().iter().map(|s| s.s("id").unwrap().to_string()).collect();
        assert_eq!(ids, ["assess", "prepare", "wood", "execute", "verify"]);
        assert_eq!(g.add_steps(2, &Json::parse(r#"[{"id":"verify","title":"x"}]"#).unwrap()).unwrap_err().code, "invalid_arguments");
        g.assess(3, &Json::obj(), &Json::obj().with("ready", true), "ok").unwrap();
        g.update_step(4, "execute", "active", None).unwrap();
        g.finish(5, "completed", Some("done"), false).unwrap();
        assert!(g.active.is_none() && g.last_finished.as_ref().unwrap().s("status") == Some("completed"));
        let round = Goals::from_json(&g.to_json());
        assert!(round.last_finished.is_some());
    }
}
