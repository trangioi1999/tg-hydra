//! Numbers and words as Vietnamese readers expect them.
use chrono::{Datelike, Local, TimeZone};
use serde_json::Value;

/// 1.234,5
pub fn number(n: f64, digits: usize) -> String {
    let text = format!("{:.digits$}", n.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out.push('.');
        out.push_str(part);
    }
    if n < 0.0 && out != "0" {
        format!("−{out}")
    } else {
        out
    }
}
pub fn compact(n: f64) -> String {
    match n.abs() {
        a if a >= 1e6 => number(n / 1e6, 1) + "M",
        a if a >= 1e3 => number(n / 1e3, 1) + "K",
        _ => number(n, 0),
    }
}
pub fn ms(n: f64) -> String {
    if n < 1000.0 {
        number(n, 0) + " ms"
    } else {
        number(n / 1000.0, 1) + " s"
    }
}
fn local(at: i64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_millis_opt(at).single()
}
pub fn clock(at: i64) -> String {
    local(at).map_or_else(String::new, |t| t.format("%H:%M:%S").to_string())
}
pub fn short_clock(at: i64) -> String {
    local(at).map_or_else(String::new, |t| t.format("%H:%M").to_string())
}
/// Today: only the time. Another day: with the date.
pub fn moment(at: i64) -> String {
    let Some(t) = local(at) else { return String::new() };
    let today = Local::now().date_naive() == t.date_naive();
    t.format(if today { "%H:%M:%S" } else { "%b %-d %H:%M" }).to_string()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Period {
    Day,
    Week,
    Month,
}
/// `back` steps before now: the query for the server and a name for the reader.
pub fn period(p: Period, back: u32) -> (String, String) {
    use chrono::{Days, Months};
    let now = Local::now();
    let today = now.date_naive();
    let (name, day) = match p {
        Period::Day => ("day", today - Days::new(back.into())),
        Period::Week => ("week", today - Days::new(u64::from(back) * 7)),
        Period::Month => ("month", today - Months::new(back)),
    };
    let label = match (p, back) {
        (Period::Day, 0) => "Today".into(),
        (Period::Day, 1) => "Yesterday".into(),
        (Period::Day, _) => day.format("%b %-d, %Y").to_string(),
        (Period::Week, 0) => "This week".into(),
        (Period::Week, _) => {
            let monday = day - Days::new(day.weekday().num_days_from_monday().into());
            format!(
                "{} – {}",
                monday.format("%b %-d"),
                (monday + Days::new(6)).format("%b %-d")
            )
        }
        (Period::Month, 0) => "This month".into(),
        (Period::Month, _) => day.format("%b %Y").to_string(),
    };
    let tz = now.offset().local_minus_utc() / 60;
    (
        format!("period={name}&anchor={}&tz={tz}", day.format("%Y-%m-%d")),
        label,
    )
}

/// For a query string.
pub fn encode(text: &str) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    text.bytes()
        .map(|b| {
            if keep(b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub fn num(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or(0.0)
}

fn client(id: &str) -> &str {
    match id {
        "claude-code" => "Claude CLI",
        "claude-desktop" => "Claude Desktop",
        "claude-code-ide" => "Claude Code in IDE",
        "other" => "Other tool",
        other => other,
    }
}
fn agent(name: &str) -> &str {
    match name {
        "main" => "Main",
        "background" => "Background",
        "subagent" => "Subagent",
        "auto-mode" => "Auto mode",
        "" => "—",
        other => other,
    }
}
/// The program a request came from, and which part of it: the chat itself is "Main".
pub fn source(row: &Value) -> String {
    let name = client(text(row, "client"));
    match text(row, "agent") {
        "" => name.to_owned(),
        part => format!("{name} · {}", agent(part)),
    }
}
pub fn route(row: &Value) -> String {
    match (text(row, "mode"), text(row, "route")) {
        ("proxy", name) => format!("Proxy · {name}"),
        ("gateway", name) => format!("Gateway · {name}"),
        _ => "Local".into(),
    }
}

/// A step of a request: its name and what happened, in words.
pub fn step(s: &Value) -> (&str, String) {
    let detail = text(s, "detail");
    let name = match text(s, "key") {
        "received" => "Received",
        "optimize" => "Context saving",
        "cache" => "Reply cache",
        "local" => "Answered locally",
        "queue" => "Waiting in session",
        "upstream" => "Sent",
        "stream" => "Receiving reply",
        "done" => "Done",
        "error" => "Failed",
        other => other,
    };
    let words = |code: &str| match code.split_once(':') {
        Some(("cleared", n)) => format!("{n} old tool results removed"),
        Some(("tools_dropped", n)) => format!("{n} tools left out"),
        _ => match code {
            "below_threshold" => "Short prompt, unchanged",
            "not_kiro" => "Handled by the gateway",
            "compact" => "Used an existing summary",
            "compact_new" => "Summarized earlier messages",
            "auto_mode_model" => "Used a cheaper model for auto mode",
            "miss" => "Not cached",
            "hit" => "From cache, no credits used",
            "max_tokens_1" => "Quota check only, Kiro not called",
            other => other,
        }
        .to_owned(),
    };
    let split = if detail.contains(" · ") { " · " } else { "," };
    let detail = match text(s, "key") {
        "received" => client(detail).to_owned(),
        "upstream" | "queue" => detail.to_owned(),
        _ => detail.split(split).map(words).collect::<Vec<_>>().join(" · "),
    };
    (name, detail)
}

/// What to do about an error, when there is something to do.
pub fn hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "credentials_missing" => "Add an account or API key in Accounts.",
        "proxy_auth" => "Fix the proxy login in Connect, then test it.",
        "proxy_unreachable" | "proxy_refused" => "Check the proxy address and port in Connect.",
        "gateway_unreachable" => "Check the gateway URL in Connect.",
        "claude_login" => "Open a new Claude Code session. Sign in with /login if asked.",
        "gateway_token" => "Fix the gateway token in Connect.",
        "client_disconnect" => "Claude Code canceled it, usually because you pressed Esc.",
        "interrupted" => "The server stopped during this request.",
        "kiro_http_402" => "Wait for your credits to reset, or add another account.",
        "upstream_http_429" => "Kiro is rate limiting. Try again later.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_the_english_way() {
        assert_eq!(number(1_234_567.5, 1), "1,234,567.5");
        assert_eq!(number(100.0, 2), "100");
        assert_eq!(number(-0.04, 1), "0");
        assert_eq!(compact(21_649.0), "21.6K");
        assert_eq!((ms(94.0), ms(1500.0)), ("94 ms".into(), "1.5 s".into()));
    }
    #[test]
    fn the_source_names_the_program() {
        let of = |client: &str, agent: Value| source(&json!({ "client": client, "agent": agent }));
        assert_eq!(of("claude-desktop", json!("main")), "Claude Desktop · Main");
        assert_eq!(of("claude-desktop", json!("subagent")), "Claude Desktop · Subagent");
        assert_eq!(of("claude-code", json!("main")), "Claude CLI · Main");
        assert_eq!(of("claude-code", json!("subagent")), "Claude CLI · Subagent");
        assert_eq!(of("other", Value::Null), "Other tool");
    }
    #[test]
    fn steps_and_queries() {
        let s = json!({ "key": "optimize", "detail": "cleared:12,compact" });
        assert_eq!(step(&s).1, "12 old tool results removed · Used an existing summary");
        assert_eq!(encode("a b/ề"), "a%20b%2F%E1%BB%81");
        assert!(period(Period::Month, 3).0.starts_with("period=month&anchor=20"));
    }
}
