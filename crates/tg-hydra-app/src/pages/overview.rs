use super::table;
use crate::api::{Api, Load};
use crate::app::{Hydra, Page, stops};
use crate::format::{Period, compact, ms, num, number, period, short_clock, text};
use crate::theme::{medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, cell, heading, icon_button, meter, muted, notice, path, scroll, segments, title,
};
use eframe::egui::{self, Align, CornerRadius, Layout, Rect, RichText, Sense, Ui, vec2};
use serde_json::Value;

pub struct Overview {
    period: Period,
    back: u32,
    load: Load,
    usage: Load,
}
impl Default for Overview {
    fn default() -> Self {
        Overview {
            period: Period::Day,
            back: 0,
            load: Load::default(),
            usage: Load::default(),
        }
    }
}
impl Overview {
    /// New numbers are fetched when the page is shown next.
    pub fn refresh(&mut self) {
        if !self.load.loading() {
            self.load.refresh();
        }
    }
    pub fn refresh_usage(&mut self) {
        self.usage.refresh();
    }
}

/// Day, week or month, and stepping back in time.
pub fn period_bar(ui: &mut Ui, kind: &mut Period, back: &mut u32) {
    if segments(
        ui,
        kind,
        &[(Period::Day, "Ngày"), (Period::Week, "Tuần"), (Period::Month, "Tháng")],
    ) {
        *back = 0;
    }
    if icon_button(ui, Some(Icon::Left), "", Look::Quiet)
        .on_hover_text("Trước đó")
        .clicked()
    {
        *back = (*back + 1).min(400);
    }
    ui.label(RichText::new(period(*kind, *back).1).font(medium(13.5)));
    ui.add_enabled_ui(*back > 0, |ui| {
        if icon_button(ui, Some(Icon::Right), "", Look::Quiet)
            .on_hover_text("Sau đó")
            .clicked()
        {
            *back -= 1;
        }
    });
}

impl Hydra {
    pub fn page_overview(&mut self, ui: &mut Ui, api: &Api) {
        let (query, _) = period(self.overview.period, self.overview.back);
        let data = self.overview.load.show(api, &format!("/api/overview?{query}"));
        let usage = self.overview.usage.show(api, "/api/usage");
        let connections = self.connections.value.clone();
        let lead = match data.as_ref().map(|d| d["firstPromptToday"].as_i64()) {
            Some(Some(at)) => format!("Hôm nay bắt đầu lúc {}", short_clock(at)),
            Some(None) => "Hôm nay chưa có prompt nào".into(),
            None => String::new(),
        };
        title(ui, "Tổng quan", &lead, |_| {});
        scroll().show(ui, |ui| {
            if let Some(c) = &connections {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        heading(ui, "Đường đi hiện tại");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let off = c["connected"] != true;
                            if button(
                                ui,
                                if off { "Nối Claude Code" } else { "Đổi đường" },
                                if off { Look::Primary } else { Look::Normal },
                            )
                            .clicked()
                            {
                                self.page = Page::Connect;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    path(ui, &stops(c), c["connected"] != true, self.running() > 0);
                });
                ui.add_space(10.0);
            }
            ui.horizontal(|ui| period_bar(ui, &mut self.overview.period, &mut self.overview.back));
            ui.add_space(6.0);
            if let Some(e) = &self.overview.load.error {
                notice(ui, e, true);
            }
            if let Some(d) = &data {
                numbers(ui, d);
                ui.add_space(12.0);
                ui.columns(2, |c| {
                    credits(&mut c[0], usage.as_deref(), self.overview.usage.error.as_deref(), d);
                    models(&mut c[1], d);
                });
                ui.add_space(12.0);
            }
            card(ui, |ui| {
                heading(ui, "Yêu cầu gần nhất");
                ui.add_space(4.0);
                let rows: Vec<&Value> = self.rows.iter().take(8).collect();
                if let Some(id) = table(ui, "recent", &rows, false) {
                    self.open(&id);
                }
            });
        });
    }
}

fn numbers(ui: &mut Ui, d: &Value) {
    let (t, before) = (&d["totals"], &d["previous"]);
    let p = palette(ui);
    let requests = num(t, "requests");
    let ok = |t: &Value| {
        if num(t, "requests") > 0.0 {
            num(t, "successful") / num(t, "requests") * 100.0
        } else {
            0.0
        }
    };
    let change = |now: f64, then: f64| match then {
        0.0 => "kỳ trước chưa có".into(),
        _ => format!(
            "{}{}% so với kỳ trước",
            if now >= then { "+" } else { "" },
            number((now - then) / then * 100.0, 0)
        ),
    };
    let success = if requests > 0.0 {
        format!("{}%", number(ok(t), 1))
    } else {
        "—".into()
    };
    let cells = [
        (
            "Yêu cầu",
            number(requests, 0),
            change(requests, num(before, "requests")),
        ),
        (
            "Credit Kiro báo",
            number(num(t, "reported_credits"), 2),
            change(num(t, "reported_credits"), num(before, "reported_credits")),
        ),
        (
            "Token vào",
            compact(num(t, "input_tokens")),
            format!("ra {}", compact(num(t, "output_tokens"))),
        ),
        (
            "Token tiết kiệm",
            compact(num(t, "saved_tokens")),
            format!("{} lần trả từ bộ nhớ", number(num(t, "cache_hits"), 0)),
        ),
        (
            "Thành công",
            success,
            format!("trung bình {}", ms(num(t, "avg_latency"))),
        ),
    ];
    // One band rather than five boxes: the numbers belong together.
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
    let stroke = egui::Stroke::new(1.0, p.line);
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        p.surface,
        stroke,
        egui::StrokeKind::Inside,
    );
    let width = rect.width() / cells.len() as f32;
    for (i, (name, value, note)) in cells.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        if i > 0 {
            ui.painter().vline(x, rect.top() + 16.0..=rect.bottom() - 16.0, stroke);
        }
        let inner = width - 28.0;
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 21.0,
            inner,
            name,
            regular(12.5),
            p.muted,
            false,
        );
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 46.0,
            inner,
            value,
            semibold(22.0),
            p.ink,
            false,
        );
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 72.0,
            inner,
            note,
            regular(11.5),
            p.faint,
            false,
        );
    }
}

fn credits(ui: &mut Ui, usage: Option<&Value>, error: Option<&str>, d: &Value) {
    card(ui, |ui| {
        ui.set_min_height(148.0);
        let plan = usage.map(|u| text(u, "plan")).unwrap_or_default();
        heading(ui, if plan.is_empty() { "Hạn mức Kiro" } else { plan });
        if let Some(account) = usage.and_then(|u| u["account"].as_str()) {
            muted(ui, format!("Tài khoản: {account}"));
        }
        if let Some(e) = error {
            muted(ui, e);
        }
        for c in usage.and_then(|u| u["credits"].as_array()).into_iter().flatten() {
            let (used, limit) = (num(c, "used"), num(c, "limit"));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(number(used, 1)).font(semibold(18.0)));
                muted(ui, format!("/ {} {}", number(limit, 0), text(c, "label")));
            });
            meter(ui, if limit > 0.0 { (used / limit) as f32 } else { 0.0 });
            if let Some(at) = c["resetAt"].as_i64() {
                let day = chrono::DateTime::from_timestamp_millis(at)
                    .map(|t| t.with_timezone(&chrono::Local).format("%d/%m").to_string());
                muted(ui, format!("Làm mới ngày {}", day.unwrap_or_default()));
            }
        }
        let budget = num(&d["settings"], "monthlyCreditBudget");
        if budget > 0.0 {
            let used = num(&d["month"], "reported_credits");
            ui.add_space(4.0);
            muted(
                ui,
                format!(
                    "Tháng này qua tg-hydra: {} / {} credit bạn đặt",
                    number(used, 1),
                    number(budget, 0)
                ),
            );
            meter(ui, (used / budget) as f32);
        }
    });
}

fn models(ui: &mut Ui, d: &Value) {
    let p = palette(ui);
    card(ui, |ui| {
        ui.set_min_height(148.0);
        heading(ui, "Theo model");
        let list = d["models"].as_array().map(Vec::as_slice).unwrap_or_default();
        if list.is_empty() {
            muted(ui, "Chưa có yêu cầu nào trong khoảng này.");
        }
        let most = list.iter().map(|m| num(m, "requests")).fold(1.0, f64::max);
        for m in list.iter().take(5) {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
            let share = (num(m, "requests") / most) as f32;
            let painter = ui.painter();
            cell(
                painter,
                rect.left(),
                rect.top() + 9.0,
                rect.width() - 150.0,
                text(m, "model"),
                regular(12.5),
                p.ink,
                false,
            );
            let value = format!(
                "{} · {} credit",
                number(num(m, "requests"), 0),
                number(num(m, "reported_credits"), 2)
            );
            cell(
                painter,
                rect.right() - 150.0,
                rect.top() + 9.0,
                150.0,
                &value,
                mono(11.5),
                p.muted,
                true,
            );
            let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 20.0), vec2(rect.width(), 3.0));
            painter.rect_filled(bar, CornerRadius::same(2), p.fill_strong);
            painter.rect_filled(
                Rect::from_min_size(bar.min, vec2(bar.width() * share, 3.0)),
                CornerRadius::same(2),
                p.accent,
            );
        }
    });
}
