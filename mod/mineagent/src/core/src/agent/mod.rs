//! The agent loop's bookkeeping: an event store with cursors and epochs (`agent.wait`,
//! `events.poll`), the persistent goal and checklist (`agent.goal_*`), detached jobs with
//! idempotent request IDs (`agent.job_*`) and condition watches (`agent.watch`, `agent.verify`).

pub mod goals;
pub mod watch;

use crate::json::Json;
use std::collections::VecDeque;

/// Unix milliseconds to an ISO-8601 UTC timestamp (no external crates).
pub fn iso(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem % 3600 / 60, rem % 60, ms % 1000)
}

#[derive(Clone, Debug)]
pub struct Event {
    pub id: u64,
    pub kind: String,
    pub at_ms: u64,
    pub data: Json,
    /// Decision events wake `agent.wait` (trusted chat, job/goal terminal events, danger...).
    pub decision: bool,
}

impl Event {
    pub fn to_json(&self) -> Json {
        Json::obj().with("id", self.id).with("type", self.kind.as_str()).with("timestamp", iso(self.at_ms)).with("data", self.data.clone())
    }
}

/// Events that wake a waiting agent. Untrusted chat is delivered only as context, never here.
pub fn is_decision(kind: &str, data: &Json) -> bool {
    match kind {
        "chat" => data.b("trusted") == Some(true) && data.b("agentAuthored") != Some(true),
        k => k.starts_with("job_")
            || k.starts_with("area_clear_")
            || k.starts_with("condition_")
            || matches!(
                k,
                "player_died" | "player_damaged" | "survival_started" | "survival_stalled" | "target_defeated" | "combat_ended"
                    | "combat_stopped" | "navigation_arrived" | "navigation_failed" | "goal_changed" | "disconnected"
                    | "aerial_landed" | "aerial_failed" | "station_failed" | "server_refused" | "explosion_threat_unprotected"
            ),
    }
}

pub struct EventStore {
    pub epoch: String,
    next: u64,
    pub events: VecDeque<Event>,
    cap: usize,
}

impl EventStore {
    pub fn new(epoch: String) -> Self {
        EventStore { epoch, next: 1, events: VecDeque::new(), cap: 512 }
    }
    pub fn push(&mut self, kind: &str, at_ms: u64, data: Json) -> u64 {
        let id = self.next;
        self.next += 1;
        let decision = is_decision(kind, &data);
        self.events.push_back(Event { id, kind: kind.to_string(), at_ms, data, decision });
        while self.events.len() > self.cap {
            self.events.pop_front();
        }
        id
    }
    pub fn cursor(&self) -> u64 {
        self.next - 1
    }
    /// Events after `after`, decisions only unless `all`; the cursor to continue from.
    pub fn since(&self, after: u64, all: bool, limit: usize) -> (Vec<Json>, u64) {
        let mut out = Vec::new();
        let mut cursor = after;
        for e in self.events.iter().filter(|e| e.id > after) {
            cursor = e.id;
            if all || e.decision {
                out.push(e.to_json());
                if out.len() >= limit {
                    break;
                }
            }
        }
        (out, cursor.max(after))
    }
    pub fn has_decision_after(&self, after: u64) -> bool {
        self.events.iter().any(|e| e.id > after && e.decision)
    }
    pub fn oldest(&self) -> u64 {
        self.events.front().map(|e| e.id).unwrap_or(self.next)
    }
}

/// Detached jobs: one inventory/station lane, retained results, idempotent request IDs.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: String,
    pub request_id: String,
    pub tool: String,
    pub args: Json,
    pub state: JobState,
    pub result: Json,
    pub started_ms: u64,
    pub cancel_requested: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn name(&self) -> &'static str {
        match self {
            JobState::Running => "running",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }
}

impl Job {
    pub fn to_json(&self, compact: bool) -> Json {
        let mut j = Json::obj()
            .with("id", self.id.as_str())
            .with("requestId", self.request_id.as_str())
            .with("tool", self.tool.as_str())
            .with("state", self.state.name())
            .with("startedAt", iso(self.started_ms));
        if !compact {
            j.set("arguments", self.args.clone());
            j.set("result", self.result.clone());
            j.set("cancelRequested", self.cancel_requested);
        }
        j
    }
}

pub const JOB_TOOLS: &[&str] = &["player.eat", "crafting.craft", "furnace.smelt", "station.open", "station.leave", "baritone.clear_area"];

#[derive(Default)]
pub struct Jobs {
    pub jobs: Vec<Job>,
    seq: u64,
}

impl Jobs {
    pub fn running(&self) -> Option<&Job> {
        self.jobs.iter().find(|j| j.state == JobState::Running)
    }
    pub fn running_mut(&mut self) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.state == JobState::Running)
    }
    /// Start a job, or return the existing one for a repeated request ID.
    pub fn start(&mut self, now_ms: u64, tool: &str, request_id: &str, args: Json) -> Result<(Job, bool), (String, String)> {
        if !JOB_TOOLS.contains(&tool) {
            return Err(("unsupported_job".into(), format!("Detached jobs support {}", JOB_TOOLS.join(", "))));
        }
        if request_id.is_empty() || request_id.len() > 128 {
            return Err(("invalid_arguments".into(), "requestId must contain 1-128 characters".into()));
        }
        if let Some(j) = self.jobs.iter().find(|j| j.request_id == request_id) {
            if j.tool != tool || j.args != args {
                return Err(("request_conflict".into(), "This requestId was used for a different operation; a changed plan needs a new ID".into()));
            }
            return Ok((j.clone(), false));
        }
        if self.running().is_some() {
            return Err(("job_busy".into(), "An inventory/station job is still active".into()));
        }
        self.seq += 1;
        let job = Job {
            id: format!("job-{}", self.seq),
            request_id: request_id.to_string(),
            tool: tool.to_string(),
            args,
            state: JobState::Running,
            result: Json::Null,
            started_ms: now_ms,
            cancel_requested: false,
        };
        self.jobs.push(job.clone());
        if self.jobs.len() > 32 {
            if let Some(i) = self.jobs.iter().position(|j| j.state != JobState::Running) {
                self.jobs.remove(i);
            }
        }
        Ok((job, true))
    }
    pub fn finish(&mut self, id: &str, state: JobState, result: Json) -> Option<Job> {
        let j = self.jobs.iter_mut().find(|j| j.id == id)?;
        j.state = state;
        j.result = result;
        Some(j.clone())
    }
    pub fn get(&self, id: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id || j.request_id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iso_dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_797_292_800_123), "2026-12-15T00:00:00.123Z");
    }
    #[test]
    fn decision_events_and_cursor() {
        let mut e = EventStore::new("ep".into());
        e.push("chat", 0, Json::obj().with("trusted", false));
        e.push("state", 0, Json::obj());
        let id = e.push("chat", 0, Json::obj().with("trusted", true));
        let (events, cursor) = e.since(0, false, 10);
        assert_eq!(events.len(), 1);
        assert_eq!(cursor, id);
        assert!(!e.has_decision_after(id));
    }
    #[test]
    fn jobs_are_idempotent_and_exclusive() {
        let mut j = Jobs::default();
        let (a, fresh) = j.start(0, "player.eat", "r1", Json::obj()).unwrap();
        assert!(fresh);
        let (b, fresh) = j.start(1, "player.eat", "r1", Json::obj()).unwrap();
        assert!(!fresh && a.id == b.id);
        assert_eq!(j.start(2, "crafting.craft", "r2", Json::obj()).unwrap_err().0, "job_busy");
        assert_eq!(j.start(2, "player.eat", "r1", Json::obj().with("x", 1)).unwrap_err().0, "request_conflict");
        j.finish(&a.id, JobState::Completed, Json::obj());
        assert!(j.start(3, "crafting.craft", "r2", Json::obj()).is_ok());
        assert_eq!(j.start(3, "game.get_state", "r3", Json::obj()).unwrap_err().0, "unsupported_job");
    }
}
