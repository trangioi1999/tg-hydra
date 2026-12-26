use crate::app::{Hydra, elapsed, time};
use crate::format::{compact, ms, num, number, route, source, text};
use crate::theme::{medium, mono, palette, regular};
use crate::widgets::{
    Icon, Look, cell, empty, icon_button, model_colors, route_colors, search_input, segments, status_color, title,
};
use eframe::egui::{Color32, CornerRadius, CursorIcon, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2};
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
    (None, "All"),
    (Some("local"), "Local"),
    (Some("proxy"), "Proxy"),
    (Some("gateway"), "Gateway"),
];

impl Hydra {
    pub fn page_log(&mut self, ui: &mut Ui) {
        let mut toggle = false;
        let mut split_bottom = self.log_split_bottom;
        let paused = self.log.paused.is_some();
        title(
            ui,
            "Live log",
            "Requests appear as Claude sends them. Click one for details.",
            |ui| {
                let (icon, label) = if paused {
                    (Icon::Play, "Resume")
                } else {
                    (Icon::Pause, "Pause")
                };
                toggle = icon_button(ui, Some(icon), label, Look::Normal).clicked();
                segments(
                    ui,
                    &mut split_bottom,
                    &[(true, "Details below"), (false, "Details right")],
                );
            },
        );
        self.log_split_bottom = split_bottom;
        let selected = self.selected_id().map(str::to_owned);
        let focus_search = self.focus_search;
        let l = &mut self.log;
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
                    (State::All, "Any status"),
                    (State::Running, "Running"),
                    (State::Failed, "Failed"),
                ],
            );
            search_input(ui, &mut l.search, "Search model, mode or error", 280.0, focus_search);
        });
        ui.add_space(8.0);
        let wanted = l.search.trim().to_lowercase();
        let keep = |r: &&Value| {
            let state = r["status"].as_i64().unwrap_or(0);
            let found = || {
                ["model", "route", "agent", "error_code", "error_message"]
                    .iter()
                    .any(|k| text(r, k).to_lowercase().contains(&wanted))
                    || source(r).to_lowercase().contains(&wanted)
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

        // Keyboard Up/Down navigation across visible rows
        let mut arrow_open = None;
        if !ui.ctx().egui_wants_keyboard_input()
            && self.ask.is_none()
            && let Some(cur) = selected.as_deref()
            && let Some(idx) = rows.iter().position(|r| text(r, "id") == cur)
        {
            let (up, down) = ui.input(|i| {
                (
                    i.key_pressed(eframe::egui::Key::ArrowUp),
                    i.key_pressed(eframe::egui::Key::ArrowDown),
                )
            });
            if up && idx > 0 {
                arrow_open = Some(text(rows[idx - 1], "id").to_owned());
            } else if down && idx + 1 < rows.len() {
                arrow_open = Some(text(rows[idx + 1], "id").to_owned());
            }
        }

        let clicked = table(ui, "log", &rows, true, selected.as_deref());
        if let Some(id) = clicked.or(arrow_open) {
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
        name: "Time",
        width: 68.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Mode",
        width: 136.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Model",
        width: 136.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "Source",
        width: 160.0,
        right: false,
        from: 840.0,
    },
    Column {
        name: "Status",
        width: 92.0,
        right: false,
        from: 0.0,
    },
    Column {
        name: "First token",
        width: 86.0,
        right: true,
        from: 940.0,
    },
    Column {
        name: "Tokens",
        width: 108.0,
        right: true,
        from: 560.0,
    },
    Column {
        name: "Credits",
        width: 60.0,
        right: true,
        from: 620.0,
    },
    Column {
        name: "Total",
        width: 68.0,
        right: true,
        from: 0.0,
    },
];

fn short_model(name: &str, col_width: f32) -> &str {
    if col_width < 145.0 {
        name.strip_prefix("claude-").unwrap_or(name)
    } else {
        name
    }
}

/// Request rows; returns the id of the one clicked. Only the visible ones are laid out.
pub fn table(ui: &mut Ui, id: &str, rows: &[&Value], fill: bool, selected: Option<&str>) -> Option<String> {
    let p = palette(ui);
    let width = ui.available_width() - if fill { 12.0 } else { 0.0 };
    let columns: Vec<&Column> = COLUMNS.iter().filter(|c| width >= c.from).collect();
    let gap = 10.0;
    let fixed: f32 = columns.iter().map(|c| c.width + gap).sum::<f32>() + 10.0;
    let extra = ((width - fixed) / 2.0).max(-45.0);
    let size = |c: &Column| {
        if ["Mode", "Model"].contains(&c.name) {
            (c.width + extra).max(80.0)
        } else {
            c.width
        }
    };
    let (head, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let mut x = head.left() + 10.0;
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
        empty(ui, "No requests yet. Run claude in a terminal to see them here.");
        return None;
    }
    let mut clicked = None;
    let mut draw = |ui: &mut Ui, r: &Value| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, 33.0), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{} {}", time(r), text(r, "model"))));
        let is_selected = selected.is_some_and(|s| s == text(r, "id"));
        if is_selected {
            ui.painter().rect_filled(rect, CornerRadius::same(7), p.accent_soft);
            let bar = Rect::from_min_max(
                pos2(rect.left(), rect.top() + 4.0),
                pos2(rect.left() + 3.0, rect.bottom() - 4.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
        } else if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(7), p.fill_strong.gamma_multiply(0.55));
        }
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(text(r, "id").to_owned());
        }
        let state = r["status"].as_i64().unwrap_or(0);
        let mut x = rect.left() + 10.0;
        for c in &columns {
            let col_w = size(c);
            let (value, font, color): (String, _, Color32) = match c.name {
                "Time" => (time(r), mono(12.0), p.muted),
                "Mode" => {
                    let (_, rc) = route_colors(p, text(r, "mode"));
                    (route(r), medium(12.5), rc)
                }
                "Model" => {
                    let full = text(r, "model");
                    let (_, mc) = model_colors(p, full);
                    (short_model(full, col_w).to_owned(), mono(12.0), mc)
                }
                "Source" => (source(r), regular(12.0), p.muted),
                "Status" => {
                    let word = match state {
                        0 => "Running".to_owned(),
                        499 => "Canceled".into(),
                        s if s >= 400 => format!("Error {s}"),
                        _ => "Success".into(),
                    };
                    let color = if state == 499 { p.warn } else { status_color(p, state) };
                    let dot =
                        Rect::from_center_size(rect.left_center() + vec2(x - rect.left() + 4.0, 0.0), vec2(7.0, 7.0));
                    ui.painter().circle_filled(dot.center(), 3.5, color);
                    cell(
                        ui.painter(),
                        x + 14.0,
                        rect.center().y,
                        col_w - 14.0,
                        &word,
                        medium(12.5),
                        color,
                        false,
                    );
                    x += col_w + gap;
                    continue;
                }
                "First token" => (r["ttfb"].as_f64().map_or("—".into(), ms), mono(12.0), p.muted),
                "Tokens" => {
                    let tokens = format!(
                        "{}→{}",
                        compact(num(r, "input_tokens")),
                        compact(num(r, "output_tokens"))
                    );
                    (
                        if state == 0 {
                            format!("{}→…", compact(num(r, "input_tokens")))
                        } else {
                            tokens
                        },
                        mono(12.0),
                        if state == 0 { p.muted } else { p.ink },
                    )
                }
                "Credits" => match r["reported_credits"].as_f64() {
                    Some(c) if c == 0.0 && state > 0 && state < 400 => ("0,00".into(), mono(12.0), p.good),
                    Some(c) => (number(c, 2), mono(12.0), p.gold),
                    None => ("—".into(), mono(12.0), p.faint),
                },
                _ => (ms(elapsed(r)), mono(12.0), if state == 0 { p.accent } else { p.ink }),
            };
            cell(ui.painter(), x, rect.center().y, col_w, &value, font, color, c.right);
            x += col_w + gap;
        }
    };
    if fill {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink(false)
            .show_rows(ui, 33.0, rows.len(), |ui, range| {
                for r in &rows[range] {
                    draw(ui, r);
                }
            });
    } else {
        ui.vertical(|ui| rows.iter().for_each(|r| draw(ui, r)));
    }
    clicked
}
