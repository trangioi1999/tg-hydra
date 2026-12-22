use crate::app::{Hydra, elapsed, time};
use crate::format::{agent, compact, ms, num, number, route, text};
use crate::theme::{medium, mono, palette, regular};
use crate::widgets::{Icon, Look, cell, empty, icon_button, input, segments, status_color, title};
use eframe::egui::{Color32, CornerRadius, CursorIcon, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use serde_json::Value;

#[derive(Default)]
pub struct Log {
    mode: Option<&'static str>,
    state: State,
    search: String,
    /// While paused the list stays as it was, so a line can be read.
    paused: Option<Vec<Value>>,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    All,
    Running,
    Failed,
}
pub const MODES: [(Option<&str>, &str); 4] = [
    (None, "Tất cả"),
    (Some("local"), "Local"),
    (Some("proxy"), "Proxy"),
    (Some("gateway"), "Gateway"),
];

impl Hydra {
    pub fn page_log(&mut self, ui: &mut Ui) {
        let l = &mut self.log;
        let mut toggle = false;
        title(
            ui,
            "Log trực tiếp",
            "Mỗi yêu cầu một dòng, hiện ngay khi Claude gửi. Bấm vào dòng để xem từng bước.",
            |ui| {
                let (icon, label) = if l.paused.is_some() {
                    (Icon::Play, "Chạy tiếp")
                } else {
                    (Icon::Pause, "Tạm dừng")
                };
                toggle = icon_button(ui, Some(icon), label, Look::Normal).clicked();
            },
        );
        if toggle {
            l.paused = if l.paused.is_some() {
                None
            } else {
                Some(self.rows.iter().cloned().collect())
            };
        }
        ui.horizontal_wrapped(|ui| {
            segments(ui, &mut l.mode, &MODES);
            segments(
                ui,
                &mut l.state,
                &[
                    (State::All, "Mọi trạng thái"),
                    (State::Running, "Đang chạy"),
                    (State::Failed, "Lỗi"),
                ],
            );
            input(ui, &mut l.search, "Lọc theo model, tên đường đi, lỗi", 240.0, false);
        });
        ui.add_space(8.0);
        let wanted = l.search.trim().to_lowercase();
        let keep = |r: &&Value| {
            let state = r["status"].as_i64().unwrap_or(0);
            let found = || {
                ["model", "route", "agent", "error_code", "error_message"]
                    .iter()
                    .any(|k| text(r, k).to_lowercase().contains(&wanted))
            };
            l.mode.is_none_or(|m| r["mode"] == m)
                && match l.state {
                    State::All => true,
                    State::Running => state == 0,
                    State::Failed => state >= 400,
                }
                && (wanted.is_empty() || found())
        };
        let rows: Vec<&Value> = match &l.paused {
            Some(rows) => rows.iter().filter(keep).collect(),
            None => self.rows.iter().filter(keep).collect(),
        };
        if let Some(id) = table(ui, "log", &rows, true) {
            self.open(&id);
        }
    }
}

struct Column {
    name: &'static str,
    width: f32,
    right: bool,
    /// Hidden when the table is narrower than this.
    from: f32,
}
const COLUMNS: [Column; 9] = [
    Column {
        name: "Lúc",
        width: 72.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Đường đi",
        width: 150.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Model",
        width: 150.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Nguồn",
        width: 92.0,
        right: false,
        from: 960.0,
    },
    Column {
        name: "Trạng thái",
        width: 96.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Phản hồi đầu",
        width: 92.0,
        right: true,
        from: 860.0,
    },
    Column {
        name: "Tổng",
        width: 74.0,
        right: true,
        from: 0.0,
    },
    Column {
        name: "Token",
        width: 112.0,
        right: true,
        from: 640.0,
    },
    Column {
        name: "Credit",
        width: 62.0,
        right: true,
        from: 700.0,
    },
];

/// Request rows; returns the id of the one clicked. Only the visible ones are laid out.
pub fn table(ui: &mut Ui, id: &str, rows: &[&Value], fill: bool) -> Option<String> {
    let p = palette(ui);
    // Beside a scrolling list there is its bar.
    let width = ui.available_width() - if fill { 12.0 } else { 0.0 };
    let columns: Vec<&Column> = COLUMNS.iter().filter(|c| width >= c.from).collect();
    let gap = 12.0;
    let fixed: f32 = columns.iter().map(|c| c.width + gap).sum::<f32>() + 8.0;
    // Room left over goes to the names, or they give some up.
    let extra = ((width - fixed) / 2.0).max(-60.0);
    let size = |c: &Column| {
        if ["Đường đi", "Model"].contains(&c.name) {
            c.width + extra
        } else {
            c.width
        }
    };
    let (head, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let mut x = head.left() + 8.0;
    for c in &columns {
        cell(
            ui.painter(),
            x,
            head.center().y,
            size(c),
            c.name,
            medium(11.5),
            p.faint,
            c.right,
        );
        x += size(c) + gap;
    }
    ui.painter().hline(head.x_range(), head.bottom(), (1.0, p.line));
    if rows.is_empty() {
        empty(
            ui,
            "Chưa có yêu cầu nào. Gõ claude trong terminal, yêu cầu sẽ hiện ở đây.",
        );
        return None;
    }
    let mut clicked = None;
    let mut draw = |ui: &mut Ui, r: &Value| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} {}", time(r), text(r, "model"))));
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(7), p.fill_strong.gamma_multiply(0.6));
        }
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(text(r, "id").to_owned());
        }
        let state = r["status"].as_i64().unwrap_or(0);
        let mut x = rect.left() + 8.0;
        for c in &columns {
            let (value, font, color): (String, _, Color32) = match c.name {
                "Lúc" => (time(r), mono(12.0), p.muted),
                "Đường đi" => (route(r), regular(13.0), p.ink),
                "Model" => (text(r, "model").to_owned(), regular(13.0), p.ink),
                "Nguồn" => (agent(text(r, "agent")).to_owned(), regular(12.5), p.muted),
                "Trạng thái" => {
                    let word = match state {
                        0 => "Đang chạy".to_owned(),
                        499 => "Đã ngắt".into(),
                        s if s >= 400 => format!("Lỗi {s}"),
                        _ => "Xong".into(),
                    };
                    let color = if state == 499 { p.warn } else { status_color(p, state) };
                    let dot =
                        Rect::from_center_size(rect.left_center() + vec2(x - rect.left() + 4.0, 0.0), vec2(7.0, 7.0));
                    ui.painter().circle_filled(dot.center(), 3.5, color);
                    cell(
                        ui.painter(),
                        x + 14.0,
                        rect.center().y,
                        size(c) - 14.0,
                        &word,
                        medium(12.5),
                        color,
                        false,
                    );
                    x += size(c) + gap;
                    continue;
                }
                "Phản hồi đầu" => (r["ttfb"].as_f64().map_or("—".into(), ms), mono(12.0), p.muted),
                "Tổng" => (ms(elapsed(r)), mono(12.0), if state == 0 { p.accent } else { p.ink }),
                "Token" => {
                    let tokens = format!(
                        "{}→{}",
                        compact(num(r, "input_tokens")),
                        compact(num(r, "output_tokens"))
                    );
                    (if state == 0 { "—".into() } else { tokens }, mono(12.0), p.muted)
                }
                _ => (
                    r["reported_credits"].as_f64().map_or("—".into(), |c| number(c, 2)),
                    mono(12.0),
                    p.muted,
                ),
            };
            cell(ui.painter(), x, rect.center().y, size(c), &value, font, color, c.right);
            x += size(c) + gap;
        }
    };
    if fill {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink(false)
            .show_rows(ui, 32.0, rows.len(), |ui, range| {
                for r in &rows[range] {
                    draw(ui, r);
                }
            });
    } else {
        ui.vertical(|ui| rows.iter().for_each(|r| draw(ui, r)));
    }
    clicked
}
