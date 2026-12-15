//! Trusted chat: who may instruct the bot, direct `!mineagent <bot> <tool> key=value` commands
//! (`ManualArguments` port), reply routing (whispers answer privately) and rate limits.

use crate::json::Json;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct TrustConfig {
    pub trusted_chat_only: bool,
    pub trusted_usernames: Vec<String>,
    pub trusted_uuids: Vec<String>,
    pub direct_commands: bool,
}

impl Default for TrustConfig {
    fn default() -> Self {
        TrustConfig { trusted_chat_only: true, trusted_usernames: Vec::new(), trusted_uuids: Vec::new(), direct_commands: true }
    }
}

impl TrustConfig {
    pub fn trusted(&self, username: Option<&str>, uuid: Option<&str>) -> bool {
        if !self.trusted_chat_only {
            return true;
        }
        username.is_some_and(|n| self.trusted_usernames.iter().any(|t| t.eq_ignore_ascii_case(n)))
            || uuid.is_some_and(|u| self.trusted_uuids.iter().any(|t| !t.is_empty() && t.replace('-',"").eq_ignore_ascii_case(&u.replace('-',""))))
    }
    pub fn from_json(j: &Json) -> Self {
        let list = |k: &str| j.get(k).and_then(Json::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        TrustConfig {
            trusted_chat_only: j.b("trustedChatOnly").unwrap_or(true),
            trusted_usernames: list("trustedUsernames"),
            trusted_uuids: list("trustedUuids"),
            direct_commands: j.b("directChatCommandsEnabled").unwrap_or(true),
        }
    }
    pub fn to_json(&self) -> Json {
        Json::obj()
            .with("trustedChatOnly", self.trusted_chat_only)
            .with("trustedUsernames", self.trusted_usernames.clone())
            .with("trustedUuids", self.trusted_uuids.clone())
            .with("directChatCommandsEnabled", self.direct_commands)
    }
}

/// Null means not addressed to this bot; callers must independently verify sender trust.
pub fn addressed_command(body: &str, bot: &str, whisper: bool) -> Option<String> {
    let rest = body.strip_prefix("!mineagent ")?.trim();
    let prefix = format!("{bot} ");
    if rest.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(&prefix)) {
        return Some(rest[prefix.len()..].trim().to_string());
    }
    whisper.then(|| rest.to_string())
}

pub fn tokens(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut quoted, mut escaped) = (0usize, 0i32, false, false);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, c) in chars.iter().copied() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
        } else if c == '"' {
            quoted = true;
        } else if c == '{' || c == '[' {
            depth += 1;
            if depth > 16 {
                return Err("Argument nesting exceeds 16".into());
            }
        } else if c == '}' || c == ']' {
            depth -= 1;
        } else if c.is_whitespace() && depth == 0 {
            if i > start {
                out.push(text[start..i].to_string());
            }
            start = i + c.len_utf8();
        }
    }
    if quoted || depth != 0 {
        return Err("Unbalanced quotes or brackets".into());
    }
    if start < text.len() {
        out.push(text[start..].to_string());
    }
    Ok(out)
}

/// Parse `tool key=value a.b=1 flag=true` or `tool {json}` into (tool, arguments).
pub fn parse_manual(input: &str) -> Result<(String, Json), String> {
    let input = input.trim();
    if input.len() > 32768 {
        return Err("Command exceeds 32768 characters".into());
    }
    let (tool, rest) = match input.find(' ') {
        Some(i) => (&input[..i], input[i + 1..].trim()),
        None => (input, ""),
    };
    let valid_tool = tool.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if !valid_tool {
        return Err("Expected a tool name; use help".into());
    }
    if rest.starts_with('{') {
        tokens(rest)?;
        let v = Json::parse(rest)?;
        if v.as_object().is_none() {
            return Err("Arguments must be a JSON object".into());
        }
        return Ok((tool.to_string(), v));
    }
    let mut args = Json::obj();
    for token in tokens(rest)? {
        let Some(eq) = token.find('=').filter(|e| *e >= 1) else {
            return Err("Expected key=value, e.g. targetPlayer=Bob".into());
        };
        let (key, raw) = (&token[..eq], &token[eq + 1..]);
        if raw.is_empty() {
            return Err(format!("Missing value for {key}"));
        }
        let looks_json = raw.starts_with('"') || raw.starts_with('{') || raw.starts_with('[') || matches!(raw, "true" | "false" | "null") || is_json_number(raw);
        let value = if looks_json { Json::parse(raw)? } else { Json::Str(raw.to_string()) };
        let path: Vec<&str> = key.split('.').collect();
        if path.len() > 16 {
            return Err("Argument nesting exceeds 16".into());
        }
        let mut at = &mut args;
        for (i, part) in path.iter().enumerate() {
            let ok = part.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !ok {
                return Err(format!("Invalid argument path: {key}"));
            }
            if i == path.len() - 1 {
                if at.get(part).is_some() {
                    return Err(format!("Duplicate argument: {key}"));
                }
                at.set(part, value.clone());
            } else {
                if at.get(part).is_none() {
                    at.set(part, Json::obj());
                }
                at = at.get_mut(part).unwrap();
                if at.as_object().is_none() {
                    return Err(format!("Conflicting argument: {key}"));
                }
            }
        }
    }
    Ok((tool.to_string(), args))
}

fn is_json_number(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (int, rest) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    if int.is_empty() || (int.len() > 1 && int.starts_with('0')) {
        return false;
    }
    let rest = match rest.strip_prefix('.') {
        Some(r) => {
            let n = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
            if n == 0 {
                return false;
            }
            &r[n..]
        }
        None => rest,
    };
    if rest.is_empty() {
        return true;
    }
    let Some(e) = rest.strip_prefix(['e', 'E']) else { return false };
    let e = e.strip_prefix(['+', '-']).unwrap_or(e);
    !e.is_empty() && e.chars().all(|c| c.is_ascii_digit())
}

/// Reply routing and per-sender rate limits for direct commands.
#[derive(Default)]
pub struct ChatRouter {
    last_command: BTreeMap<String, u64>,
    /// Replies queued for the chat box; rate-limited by the brain.
    pub outbox: Vec<String>,
    last_sent_ms: u64,
}

impl ChatRouter {
    /// Accept a direct command from `sender` (750 ms per sender).
    pub fn accept(&mut self, now_ms: u64, sender: &str) -> bool {
        let last = self.last_command.get(sender).copied().unwrap_or(0);
        if last != 0 && now_ms - last < 750 {
            return false;
        }
        self.last_command.insert(sender.to_string(), now_ms);
        if self.last_command.len() > 128 {
            self.last_command.retain(|_, t| now_ms - *t < 60_000);
        }
        true
    }
    /// Queue a reply: a whisper context answers with /msg, otherwise public chat.
    pub fn reply(&mut self, to: Option<&str>, whisper: bool, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).take(240).collect();
        if whisper {
            if let Some(name) = to {
                self.outbox.push(format!("/msg {name} {text}"));
                return;
            }
        }
        self.outbox.push(text);
    }
    /// One line per second at most, to stay below server spam limits.
    pub fn next_line(&mut self, now_ms: u64) -> Option<String> {
        if self.outbox.is_empty() || now_ms.saturating_sub(self.last_sent_ms) < 1000 {
            return None;
        }
        self.last_sent_ms = now_ms;
        Some(self.outbox.remove(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addressing() {
        assert_eq!(addressed_command("!mineagent Bot baritone.goto x=1", "bot", false).as_deref(), Some("baritone.goto x=1"));
        assert_eq!(addressed_command("!mineagent Other baritone.goto", "bot", false), None);
        assert_eq!(addressed_command("!mineagent baritone.goto", "bot", true).as_deref(), Some("baritone.goto"));
        assert_eq!(addressed_command("!mineagent a🦀 test", "bot", false), None);
        assert_eq!(addressed_command("hello", "bot", true), None);
    }
    #[test]
    fn manual_arguments() {
        let (tool, args) = parse_manual(r#"baritone.goto x=10 y=64 z=-3.5 sprint=true name="A B" req.tools=["axe"] mode=legit"#).unwrap();
        assert_eq!(tool, "baritone.goto");
        assert_eq!(args.i("x"), Some(10));
        assert_eq!(args.f("z"), Some(-3.5));
        assert_eq!(args.b("sprint"), Some(true));
        assert_eq!(args.s("name"), Some("A B"));
        assert_eq!(args.s("mode"), Some("legit"));
        assert!(args.get("req").unwrap().get("tools").unwrap().as_array().is_some());
        assert!(parse_manual("Bad").is_err());
        assert!(parse_manual("t x=1 x=2").is_err());
        assert!(parse_manual("t x").is_err());
        assert_eq!(parse_manual(r#"t {"a":1}"#).unwrap().1.i("a"), Some(1));
        assert_eq!(parse_manual("t v=007").unwrap().1.s("v"), Some("007"));
    }
    #[test]
    fn trust_and_routing() {
        let t = TrustConfig { trusted_usernames: vec!["Alice".into()], ..Default::default() };
        assert!(t.trusted(Some("alice"), None));
        assert!(!t.trusted(Some("bob"), None));
        let mut r = ChatRouter::default();
        assert!(r.accept(1000, "alice"));
        assert!(!r.accept(1500, "alice"));
        r.reply(Some("alice"), true, "ok");
        assert_eq!(r.next_line(5000).as_deref(), Some("/msg alice ok"));
    }
}
