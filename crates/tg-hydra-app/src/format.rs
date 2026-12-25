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
            out.push('.');
        }
        out.push(ch);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out.push(',');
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
    t.format(if today { "%H:%M:%S" } else { "%d/%m %H:%M" }).to_string()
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
        (Period::Day, 0) => "Hôm nay".into(),
        (Period::Day, 1) => "Hôm qua".into(),
        (Period::Day, _) => day.format("%d/%m/%Y").to_string(),
        (Period::Week, 0) => "Tuần này".into(),
        (Period::Week, _) => {
            let monday = day - Days::new(day.weekday().num_days_from_monday().into());
            format!(
                "{} – {}",
                monday.format("%d/%m"),
                (monday + Days::new(6)).format("%d/%m")
            )
        }
        (Period::Month, 0) => "Tháng này".into(),
        (Period::Month, _) => format!("Tháng {}", day.format("%m/%Y")),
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
        "claude-code" => "Từ Claude Code",
        "claude-code-ide" => "Từ Claude Code trong IDE",
        "other" => "Từ công cụ khác",
        other => other,
    }
}
pub fn agent(name: &str) -> &str {
    match name {
        "main" => "Phiên chính",
        "background" => "Nền",
        "subagent" => "Subagent",
        "auto-mode" => "Auto mode",
        "" => "—",
        other => other,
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
        "received" => "Nhận yêu cầu",
        "optimize" => "Tiết kiệm context",
        "cache" => "Bộ nhớ trả lời",
        "local" => "Trả lời tại chỗ",
        "queue" => "Chờ lượt trong phiên",
        "upstream" => "Gửi đi",
        "stream" => "Nhận câu trả lời",
        "done" => "Hoàn tất",
        "error" => "Kết thúc vì lỗi",
        other => other,
    };
    let words = |code: &str| match code.split_once(':') {
        Some(("cleared", n)) => format!("Bỏ {n} kết quả tool cũ"),
        Some(("tools_dropped", n)) => format!("Không gửi {n} tool"),
        _ => match code {
            "below_threshold" => "Prompt còn ngắn, giữ nguyên",
            "not_kiro" => "Gateway tự lo",
            "compact" => "Dùng bản tóm tắt đã có",
            "compact_new" => "Tóm tắt phần đầu hội thoại",
            "auto_mode_model" => "Dùng model rẻ hơn cho auto mode",
            "miss" => "Chưa có câu trả lời này",
            "hit" => "Trả lời từ bộ nhớ, không tốn credit",
            "max_tokens_1" => "Chỉ kiểm tra quota, không cần gọi Kiro",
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
        "credentials_missing" => "Mở Cài đặt, mục Tài khoản Kiro, để thêm hoặc dán API key.",
        "proxy_auth" => "Mở Kết nối, sửa tài khoản hoặc mật khẩu của proxy rồi bấm Kiểm tra.",
        "proxy_unreachable" | "proxy_refused" => "Kiểm tra địa chỉ, cổng của proxy trong Kết nối.",
        "gateway_unreachable" => "Kiểm tra địa chỉ gateway trong Kết nối.",
        "gateway_token" => "Sửa token của gateway trong Kết nối.",
        "client_disconnect" => "Claude Code tự ngắt, thường do bạn bấm Esc.",
        "interrupted" => "Server dừng khi yêu cầu đang chạy.",
        "kiro_http_402" => "Đợi kỳ credit mới, hoặc thêm tài khoản khác trong Cài đặt.",
        "upstream_http_429" => "Kiro đang giới hạn. Đợi một lúc rồi thử lại.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_the_vietnamese_way() {
        assert_eq!(number(1_234_567.5, 1), "1.234.567,5");
        assert_eq!(number(100.0, 2), "100");
        assert_eq!(number(-0.04, 1), "0");
        assert_eq!(compact(21_649.0), "21,6K");
        assert_eq!((ms(94.0), ms(1500.0)), ("94 ms".into(), "1,5 s".into()));
    }
    #[test]
    fn steps_and_queries() {
        let s = json!({ "key": "optimize", "detail": "cleared:12,compact" });
        assert_eq!(step(&s).1, "Bỏ 12 kết quả tool cũ · Dùng bản tóm tắt đã có");
        assert_eq!(encode("a b/ề"), "a%20b%2F%E1%BB%81");
        assert!(period(Period::Month, 3).0.starts_with("period=month&anchor=20"));
    }
}
