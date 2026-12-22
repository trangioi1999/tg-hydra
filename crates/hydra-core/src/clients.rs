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

/// Which agent sent the request: an explicit `[agent:name]` marker, or a guess from Claude
/// Code's own prompts ("main", "background" side call, "subagent", "auto-mode" classifier).
pub fn detect_agent(body: &Value) -> Option<String> {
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
    } else if has("You are Claude Code, Anthropic's official CLI") {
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
