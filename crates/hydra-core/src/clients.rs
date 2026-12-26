//! Coarse client, agent and session detection, for display and grouping only: headers are
//! self-reported, so nothing here drives auth or limits.
use crate::protocol::{get_str, head, list};
use axum::http::HeaderMap;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

pub fn detect_client(h: &HeaderMap) -> &'static str {
    static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        [
            // "claude-cli/2.1.325 (external, cli|sdk-cli|claude-vscode|...)"
            (r"(?i)claude-cli/[^(]*\([^)]*(vscode|jetbrains|ide)", "claude-code-ide"),
            // Claude Desktop: the Claude Code it runs, and calls of the app itself.
            (
                r"(?i)claude-cli/[^(]*\([^)]*(local-agent|claude-desktop)",
                "claude-desktop",
            ),
            (r"(?i)\bClaude/\d[^ ]* .*Electron/", "claude-desktop"),
            (r"(?i)claude-cli/|claude-code", "claude-code"),
            (r"(?i)cursor", "cursor"),
            (r"(?i)\broo[- ]?code|roo-cline", "roo-code"),
            (r"(?i)kilo[- ]?code", "kilo-code"),
            (r"(?i)\bcline\b", "cline"),
            (r"(?i)continue", "continue"),
            (r"(?i)opencode", "opencode"),
            (r"(?i)aider|litellm", "aider"),
            (r"(?i)gemini[- ]?cli", "gemini-cli"),
            (r"(?i)openrouter", "openrouter"),
            (r"(?i)anthropic", "anthropic-sdk"),
            (r"(?i)openai", "openai-sdk"),
            (r"(?i)^curl/", "curl"),
        ]
        .map(|(p, id)| (Regex::new(p).unwrap(), id))
        .into()
    });
    let app = header(h, "x-title").or(header(h, "http-referer")).unwrap_or_default();
    let probe = format!("{} {app}", header(h, "user-agent").unwrap_or_default());
    if let Some((_, id)) = RULES.iter().find(|(r, _)| r.is_match(&probe)) {
        return id;
    }
    match (header(h, "x-stainless-lang"), header(h, "anthropic-version")) {
        (Some(_), Some(_)) => "anthropic-sdk",
        (Some(_), None) => "openai-sdk",
        _ => "other",
    }
}

fn system_text(body: &Value) -> String {
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|b| get_str(b, "text").unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let mut parts = vec![text(body.get("system"))];
    for m in list(body, "messages") {
        if matches!(get_str(m, "role"), Some("system" | "developer")) {
            parts.push(text(m.get("content")));
        }
    }
    head(&parts.join("\n"), 200_000).to_owned()
}

/// Which agent sent the request: an explicit `[agent:name]` marker, Claude Code's header for
/// subagents, or a guess from its own prompts ("main", "background" side call, "subagent",
/// "auto-mode" classifier).
pub fn detect_agent(h: &HeaderMap, body: &Value) -> Option<String> {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\[agent:\s*([A-Za-z0-9_.-]{1,40})\s*\]").unwrap());
    let system = system_text(body);
    if system.is_empty() {
        return None;
    }
    if let Some(m) = MARKER.captures(&system) {
        return Some(m[1].to_lowercase());
    }
    let has = |t: &str| system.contains(t);
    let agent = if has("You are a security monitor for autonomous AI coding agents") {
        "auto-mode"
    } else if h.contains_key("x-claude-code-agent-id") {
        "subagent"
    } else if has("You are Claude Code, Anthropic's official CLI")
        // The same program run by the SDK or by Claude Desktop. Its prompt can mention Claude
        // Code too, which does not make it a subagent.
        || has("You are a Claude agent, built on Anthropic's Claude Agent SDK")
        || detect_client(h) == "claude-desktop"
    {
        // Claude Code's small side calls carry the same prompt opening but no tools.
        if list(body, "tools").is_empty() {
            "background"
        } else {
            "main"
        }
    } else if has("Claude Code") || has("Anthropic's official CLI for Claude") {
        "subagent"
    } else {
        return None;
    };
    Some(agent.into())
}

/// Claude Code session (the name of its transcript file), from the
/// x-claude-code-session-id header or metadata.user_id.
pub fn detect_session(h: &HeaderMap, body: &Value) -> Option<String> {
    const UUID: &str = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
    static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i)^{UUID}$")).unwrap());
    static USER_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r#"(?i)session(?:_id)?["']?\s*[:_=]\s*["']?({UUID})"#)).unwrap());
    if let Some(id) = header(h, "x-claude-code-session-id")
        .map(str::trim)
        .filter(|v| HEADER.is_match(v))
    {
        return Some(id.to_lowercase());
    }
    let user = body.pointer("/metadata/user_id")?.as_str()?;
    USER_ID.captures(user).map(|c| c[1].to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// As Claude Desktop and Claude Code 2.1.358 send them.
    #[test]
    fn claude_desktop_is_told_from_the_terminal_and_a_chat_from_a_subagent() {
        let headers = |agent: &str, sub: bool| {
            let mut h = HeaderMap::new();
            h.insert("user-agent", agent.parse().unwrap());
            if sub {
                h.insert("x-claude-code-agent-id", "aa2d65f93cfe1ddc6".parse().unwrap());
            }
            h
        };
        let chat = "claude-cli/2.1.358 (external, local-agent, agent-sdk/0.3.358)";
        let code = "claude-cli/2.1.358 (external, claude-desktop)";
        let app = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Claude/20.3155.1 Chrome/156.0.8078.159 Electron/45.8.2 Safari/537.36";
        for ua in [chat, code, app] {
            assert_eq!(detect_client(&headers(ua, false)), "claude-desktop", "{ua}");
        }
        let terminal = "claude-cli/2.1.358 (external, sdk-cli)";
        assert_eq!(detect_client(&headers(terminal, false)), "claude-code");

        let sdk = "You are a Claude agent, built on Anthropic's Claude Agent SDK.";
        let body = |system: &str, tools: Value| json!({ "system": system, "tools": tools });
        let agent = |ua, sub, body: &Value| detect_agent(&headers(ua, sub), body);
        let main = body(
            "Helps in the app. Claude Code is one of its features.",
            json!([{ "name": "Read" }]),
        );
        assert_eq!(agent(chat, false, &main).as_deref(), Some("main"));
        assert_eq!(agent(chat, true, &main).as_deref(), Some("subagent"));
        assert_eq!(
            agent(app, false, &body("Write a title.", json!([]))).as_deref(),
            Some("background")
        );
        let main = body(&format!("{sdk}\nMade for Claude Code"), json!([{ "name": "Read" }]));
        assert_eq!(agent(terminal, false, &main).as_deref(), Some("main"));
        assert_eq!(agent(terminal, true, &main).as_deref(), Some("subagent"));
    }
}
