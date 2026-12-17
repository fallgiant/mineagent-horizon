//! A compact, read-only digest of what the brain is doing, for the in-game debug overlay
//! (toggled in the client with the mod's key mapping, F8 by default). Nothing here changes
//! state or writes to the trace, so drawing the overlay never alters the bot's decisions.
use super::*;

/// One overlay line: a short label and its text.
pub struct OverlayLine {
    pub label: &'static str,
    pub text: String,
}

fn short(j: &Json, max: usize) -> String {
    let text = match j {
        Json::Null => "-".to_string(),
        Json::Str(s) => s.clone(),
        other => other.to_string(),
    };
    if text.chars().count() > max {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        text
    }
}

fn pos(p: &Json) -> String {
    match p.as_array() {
        Some(a) if a.len() >= 3 => format!(
            "{} {} {}",
            a[0].as_f64().unwrap_or(0.0).round(),
            a[1].as_f64().unwrap_or(0.0).round(),
            a[2].as_f64().unwrap_or(0.0).round()
        ),
        _ => short(p, 40),
    }
}

/// A navigation goal as `x y z`, `x z` or `y`, else compact JSON.
fn goal_text(g: &Json) -> String {
    if g.is_null() {
        return "-".into();
    }
    let n = |k: &str| g.f(k).map(|v| format!("{}", v.round() as i64));
    match (n("x"), n("y"), n("z")) {
        (Some(x), Some(y), Some(z)) => format!("{x} {y} {z}"),
        (Some(x), None, Some(z)) => format!("{x} ~ {z}"),
        (None, Some(y), None) => format!("y={y}"),
        _ => short(g, 40),
    }
}

impl Brain {
    /// The overlay's lines for the current snapshot. `trace_lines` caps the recent decisions shown.
    pub fn overlay_lines(&self, s: &Snapshot, trace_lines: usize) -> Vec<OverlayLine> {
        let mut out = Vec::new();
        let mut line = |label: &'static str, text: String| out.push(OverlayLine { label, text });

        line("bot", format!("{} · {} · {}", self.instance, VERSION, if s.in_world { s.dimension.trim_start_matches("minecraft:") } else { "not in world" }));
        if s.in_world {
            line(
                "self",
                format!(
                    "hp {:.1}/{:.0}  food {}  air {}  xyz {:.1} {:.1} {:.1}{}{}",
                    s.health, s.max_health, s.food, s.air, s.pos.x, s.pos.y, s.pos.z,
                    if s.on_ground { "" } else { "  airborne" },
                    if s.dead { "  DEAD" } else { "" }
                ),
            );
        }

        // Highest-level order first: campaign, then mission, then the goal checklist.
        match &self.campaign {
            Some(_) => {
                let c = self.campaign_status(s);
                let current = c.get("current").and_then(|v| v.s("goal")).unwrap_or("?").to_string();
                line(
                    "campaign",
                    format!(
                        "{} · stage {}/{} ({current}) · steps {} · attempts {}",
                        c.s("phase").unwrap_or("?"),
                        c.i("stage").unwrap_or(0) + 1,
                        c.i("stageCount").unwrap_or(0),
                        c.i("steps").unwrap_or(0),
                        c.i("attempts").unwrap_or(0)
                    ),
                );
            }
            None => {
                let r = &self.campaign_result;
                if let Some(phase) = r.s("phase").filter(|p| *p != "idle") {
                    line("campaign", format!("ended: {phase} · {}", short(r.get("reason").unwrap_or(&Json::Null), 60)));
                }
            }
        }
        let m = self.mission_status();
        if m.b("active") == Some(true) {
            line(
                "mission",
                format!(
                    "{} · {} · step {}/{} · next {}",
                    m.s("goal").unwrap_or("?"),
                    m.s("phase").unwrap_or("?"),
                    m.i("steps").unwrap_or(0),
                    m.i("maxSteps").unwrap_or(0),
                    short(m.get("next").unwrap_or(&Json::Null), 60)
                ),
            );
        }
        let g = self.goals.state();
        if g.b("active") == Some(true) {
            let objective = g.get("goal").and_then(|v| v.s("objective")).unwrap_or("?");
            line("goal", format!("{} · next {}", short(&Json::from(objective), 70), short(g.get("nextStep").unwrap_or(&Json::Null), 30)));
        }
        if let Some(job) = self.jobs.running() {
            let j = job.to_json(true);
            line("job", format!("{} · {}", j.s("tool").unwrap_or("?"), short(j.get("progress").unwrap_or(&Json::Null), 80)));
        }

        // Controllers.
        let nav = self.nav.status();
        let task = match &self.nav_task {
            None => "none".to_string(),
            Some(NavTask::Goto) => "goto".to_string(),
            Some(NavTask::Follow { player, .. }) => format!("follow {player}"),
            Some(NavTask::Mine { blocks, quantity, mined, .. }) => format!("mine {}/{} {}", mined, quantity, blocks.join(",")),
            #[allow(unreachable_patterns)]
            Some(_) => "other".to_string(),
        };
        line(
            "nav",
            format!(
                "{} · task {task} · goal {} · path {}/{} · replans {}",
                nav.s("state").unwrap_or("?"),
                nav.get("goal").map(goal_text).unwrap_or_else(|| "-".into()),
                nav.i("index").unwrap_or(0),
                nav.i("pathLength").unwrap_or(0),
                nav.i("replans").unwrap_or(0)
            ),
        );
        let c = self.combat.status_json();
        if c.b("active") == Some(true) || c.get("order").is_some_and(|o| !o.is_null()) || c.get("guard").is_some_and(|o| !o.is_null()) {
            line(
                "combat",
                format!(
                    "{} / {} · target {} · attacks {} crits {}",
                    c.s("attackState").unwrap_or("?"),
                    c.s("movementState").unwrap_or("?"),
                    short(c.get("targetId").unwrap_or(&Json::Null), 12),
                    c.i("attacks").unwrap_or(0),
                    c.i("crits").unwrap_or(0)
                ),
            );
        }
        let r = self.reflexes.status();
        if let Some(h) = r.s("hazard") {
            line("reflex", format!("{h} · target {}", pos(r.get("target").unwrap_or(&Json::Null))));
        }

        // The most recent decisions, newest last. Read-only queries (status polls from the CLI or
        // an MCP client) are left out so they don't push the bot's own decisions off the panel.
        let mut recent: Vec<&Json> = self.trace.iter().rev().filter(|t| !is_query_entry(t)).take(trace_lines).collect();
        recent.reverse();
        for t in recent {
            let at = t.s("at").map(|a| a.get(11..19).unwrap_or(a).to_string()).unwrap_or_default();
            line("trace", format!("{at} {} {}", t.s("kind").unwrap_or("?"), short(t.get("data").unwrap_or(&Json::Null), 90)));
        }
        out
    }
}

/// A trace entry for a tool call that only reads state.
fn is_query_entry(t: &Json) -> bool {
    t.s("kind") == Some("tool") && t.get("data").and_then(|d| d.s("tool")).is_some_and(is_query_tool)
}

fn is_query_tool(tool: &str) -> bool {
    let name = tool.rsplit('.').next().unwrap_or(tool);
    name.starts_with("get")
        || name.ends_with("_get")
        || name.ends_with("status")
        || name.ends_with("readiness")
        || matches!(
            name,
            "trace_tail" | "summary" | "wait" | "poll" | "tools" | "find" | "list_recipes" | "settings" | "instances"
                | "debug_overlay" | "progression" | "verify" | "list_modules" | "scan_blocks" | "inspect_movement"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_text_is_compact() {
        assert_eq!(goal_text(&Json::Null), "-");
        assert_eq!(goal_text(&Json::obj().with("type", "xz").with("x", -10.0).with("z", 4.4)), "-10 ~ 4");
        assert_eq!(goal_text(&Json::obj().with("x", 1.0).with("y", 64.0).with("z", 2.0)), "1 64 2");
        assert_eq!(goal_text(&Json::obj().with("y", 12.0)), "y=12");
    }

    #[test]
    fn status_polls_are_not_decisions() {
        for q in ["agent.campaign_status", "baritone.get_status", "agent.goal_get", "inventory.summary", "agent.trace_tail", "mineagent.debug_overlay", "game.get_state"] {
            assert!(is_query_tool(q), "{q}");
        }
        for a in ["baritone.goto", "agent.campaign_start", "combat.engage", "agent.goal_set", "crafting.craft", "agent.stop"] {
            assert!(!is_query_tool(a), "{a}");
        }
    }

    #[test]
    fn idle_brain_overlay_has_identity_and_nav_lines() {
        let brain = Brain::new("unit", "epoch".into());
        let s = Snapshot { in_world: true, ..Snapshot::default() };
        let lines = brain.overlay_lines(&s, 3);
        let labels: Vec<&str> = lines.iter().map(|l| l.label).collect();
        assert_eq!(&labels[..3], &["bot", "self", "nav"]);
        assert!(lines[2].text.starts_with("idle"));
    }
}
