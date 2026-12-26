//! `tg-hydra logs`: one line per request, as they happen with `-f`.
use crate::Outcome;
use chrono::{Local, TimeZone};
use hydra_core::config::Config;
use hydra_core::lifecycle;
use serde_json::Value;
use std::io::Write;

#[derive(clap::Args)]
pub struct Args {
    /// Wait and print new requests as they arrive
    #[arg(short, long)]
    follow: bool,
    /// Number of latest lines
    #[arg(short = 'n', long, default_value_t = 30)]
    lines: u16,
    /// Show one mode only: local, proxy or gateway
    #[arg(long)]
    mode: Option<String>,
    /// Show errors only
    #[arg(long)]
    errors: bool,
}

pub fn show(config: &Config, args: &Args) -> Outcome {
    let mut out = std::io::stdout();
    let mut done = false;
    lifecycle::follow(config, args.lines, false, |v| {
        if v["type"] == "ready" {
            done = !args.follow;
            return args.follow;
        }
        if v["type"] != "request" {
            return true;
        }
        let r = &v["request"];
        let hidden = args.mode.as_deref().is_some_and(|m| r["mode"] != m)
            || (args.errors && r["status"].as_i64().unwrap_or(0) < 400);
        hidden || writeln!(out, "{}", format_row(r)).is_ok()
    })?;
    if done { Ok(()) } else { Err("Server stopped.".into()) }
}

fn tokens(v: &Value) -> String {
    match v.as_f64().unwrap_or(0.0) {
        n if n >= 1000.0 => format!("{:.1}k", n / 1000.0),
        n => format!("{n:.0}"),
    }
}

pub fn format_row(r: &Value) -> String {
    let text = |k: &str| r[k].as_str().filter(|t| !t.is_empty()).unwrap_or("-").to_owned();
    let seconds = |k: &str| r[k].as_f64().map_or("-".into(), |ms| format!("{:.1}s", ms / 1000.0));
    let time = r["started"]
        .as_i64()
        .and_then(|t| Local.timestamp_millis_opt(t).single());
    let time = time.map_or_else(String::new, |t| t.format("%H:%M:%S").to_string());
    let route = match r["mode"].as_str() {
        Some("local") => "local".to_owned(),
        _ => format!("{}:{}", text("mode"), text("route")),
    };
    let head = format!(
        "{time}  {route:<18} {:<20} {:<15} {:<10}",
        text("model"),
        text("client"),
        text("agent")
    );
    let status = r["status"].as_i64().unwrap_or(0);
    if status == 0 {
        return format!("{head} … running");
    }
    let credit = r["reported_credits"]
        .as_f64()
        .map_or(String::new(), |c| format!("  {c:.3} credit"));
    let error = match r["error_code"].as_str() {
        Some(code) if status >= 400 => format!("  ✕ {code}: {}", text("error_message")),
        _ => String::new(),
    };
    format!(
        "{head} {status}  TTFB {}  total {}  {}→{} tokens{credit}{error}",
        seconds("ttfb"),
        seconds("latency"),
        tokens(&r["input_tokens"]),
        tokens(&r["output_tokens"])
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_say_where_and_why() {
        let r = json!({ "mode": "proxy", "route": "Văn phòng", "model": "m", "client": "claude-desktop", "status": 502, "latency": 1500,
            "input_tokens": 12_345, "output_tokens": 0, "error_code": "proxy_auth", "error_message": "sai mật khẩu" });
        let line = format_row(&r);
        assert!(
            line.contains("proxy:Văn phòng") && line.contains("claude-desktop") && line.contains("12.3k→0"),
            "{line}"
        );
        assert!(line.ends_with("✕ proxy_auth: sai mật khẩu"));
    }
}
