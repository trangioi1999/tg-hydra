//! `tg-hydra logs`: one line per request, as they happen with `-f`.
use crate::Outcome;
use chrono::{Local, TimeZone};
use hydra_core::config::Config;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;

#[derive(clap::Args)]
pub struct Args {
    /// Chờ và in tiếp khi có yêu cầu mới
    #[arg(short, long)]
    follow: bool,
    /// Số dòng gần nhất
    #[arg(short = 'n', long, default_value_t = 30)]
    lines: u16,
    /// Chỉ hiện một cách kết nối: local, proxy hoặc gateway
    #[arg(long)]
    mode: Option<String>,
    /// Chỉ hiện lỗi
    #[arg(long)]
    errors: bool,
}

pub fn show(config: &Config, args: &Args) -> Outcome {
    let mut s = TcpStream::connect(("127.0.0.1", config.port))?;
    // HTTP/1.0: the answer is plain lines until the connection closes.
    write!(
        s,
        "GET /api/logs?tail={} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\r\n",
        args.lines, config.port, config.key
    )?;
    let mut out = std::io::stdout();
    for line in BufReader::new(s).lines() {
        let line = line?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let v: Value = serde_json::from_str(data.trim())?;
        if v["type"] == "ready" {
            if args.follow {
                continue;
            }
            return Ok(());
        }
        let r = &v["request"];
        let status = r["status"].as_i64().unwrap_or(0);
        if args.mode.as_deref().is_some_and(|m| r["mode"] != m) || (args.errors && status < 400) {
            continue;
        }
        // A closed pipe (`| head`) ends the command quietly.
        if writeln!(out, "{}", format_row(r)).is_err() {
            return Ok(());
        }
    }
    if args.follow {
        Err("Server đã dừng.".into())
    } else {
        Ok(())
    }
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
    let head = format!("{time}  {route:<18} {:<20} {:<10}", text("model"), text("agent"));
    let status = r["status"].as_i64().unwrap_or(0);
    if status == 0 {
        return format!("{head} … đang chạy");
    }
    let credit = r["reported_credits"]
        .as_f64()
        .map_or(String::new(), |c| format!("  {c:.3} credit"));
    let error = match r["error_code"].as_str() {
        Some(code) if status >= 400 => format!("  ✕ {code}: {}", text("error_message")),
        _ => String::new(),
    };
    format!(
        "{head} {status}  TTFB {}  tổng {}  {}→{} token{credit}{error}",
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
        let r = json!({ "mode": "proxy", "route": "Văn phòng", "model": "m", "status": 502, "latency": 1500,
            "input_tokens": 12_345, "output_tokens": 0, "error_code": "proxy_auth", "error_message": "sai mật khẩu" });
        let line = format_row(&r);
        assert!(line.contains("proxy:Văn phòng") && line.contains("12.3k→0"), "{line}");
        assert!(line.ends_with("✕ proxy_auth: sai mật khẩu"));
    }
}
