use super::activity::calendar;
use crate::api::{Api, Load};
use crate::app::{Hydra, Page, in_use, stops};
use crate::format::{Period, compact, ms, num, number, period, short_clock, text};
use crate::theme::{Palette, medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, cell, heading, icon_button, kiro_logo, meter, model_colors, muted, notice, path, pill,
    scroll, segments, status, title,
};
use eframe::egui::{self, Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, vec2};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Credits are also spent outside this app, so they are asked for again while it is open.
pub const USAGE_EVERY: Duration = Duration::from_secs(60);
/// Sooner after a request, but not after each one of a busy run.
const USAGE_GAP: Duration = Duration::from_secs(15);
/// Kiro needs a moment to count a request.
const USAGE_COUNTED: Duration = Duration::from_secs(4);

pub struct Overview {
    period: Period,
    back: u32,
    load: Load,
    usage: Load,
    usage_asked: Option<Instant>,
    /// When a request ended that the shown credits do not include yet.
    spent: Option<Instant>,
    /// When the shown credits came, in milliseconds.
    usage_came: i64,
    desktop: Load,
    hide_onboarding: bool,
    chart_credits: bool,
    /// The last card shows accounts instead of models.
    by_account: bool,
    diag_busy: HashSet<&'static str>,
    diag_kiro: Option<(bool, String)>,
    diag_route: Option<(bool, String)>,
}
impl Default for Overview {
    fn default() -> Self {
        Overview {
            period: Period::Day,
            back: 0,
            load: Load::default(),
            usage: Load::default(),
            usage_asked: None,
            spent: None,
            usage_came: 0,
            desktop: Load::default(),
            hide_onboarding: false,
            chart_credits: false,
            by_account: false,
            diag_busy: HashSet::new(),
            diag_kiro: None,
            diag_route: None,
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
        self.usage_asked = None;
    }
    pub fn usage_asked(&self) -> Option<Instant> {
        self.usage_asked
    }
    /// A request ended, so there are fewer credits than shown.
    pub fn credits_spent(&mut self) {
        self.spent = Some(Instant::now());
    }
    /// Called in every frame of an open window, whatever its page: the side bar shows credits.
    pub fn keep_usage(&mut self, api: &Api, ctx: &egui::Context) {
        let now = Instant::now();
        let due = self.usage_asked.map_or(now, |asked| usage_due(asked, self.spent));
        if due <= now {
            self.usage.refresh();
            (self.usage_asked, self.spent) = (Some(now), None);
        }
        let before = self.usage.value.clone();
        let after = self.usage.show(api, "/api/usage");
        if after.as_ref().map(Arc::as_ptr) != before.as_ref().map(Arc::as_ptr) {
            self.usage_came = chrono::Local::now().timestamp_millis();
        }
        let next = usage_due(self.usage_asked.unwrap_or(now), self.spent);
        ctx.request_repaint_after(next.saturating_duration_since(now));
    }
    pub fn usage_value(&self) -> Option<Arc<Value>> {
        self.usage.value.clone()
    }
}

fn usage_due(asked: Instant, spent: Option<Instant>) -> Instant {
    let regular = asked + USAGE_EVERY;
    spent.map_or(regular, |at| (at + USAGE_COUNTED).max(asked + USAGE_GAP).min(regular))
}

/// Day, week or month, and stepping back in time.
pub fn period_bar(ui: &mut Ui, kind: &mut Period, back: &mut u32) {
    if segments(
        ui,
        kind,
        &[(Period::Day, "Day"), (Period::Week, "Week"), (Period::Month, "Month")],
    ) {
        *back = 0;
    }
    if icon_button(ui, Some(Icon::Left), "", Look::Quiet)
        .on_hover_text("Previous")
        .clicked()
    {
        *back = (*back + 1).min(400);
    }
    // One width for every name, so the buttons stay where they are.
    let (rect, _) = ui.allocate_exact_size(vec2(116.0, 30.0), Sense::hover());
    let ink = palette(ui).ink;
    let name = ui.painter().layout_no_wrap(period(*kind, *back).1, medium(13.5), ink);
    ui.painter().galley(rect.center() - name.size() / 2.0, name, ink);
    ui.add_enabled_ui(*back > 0, |ui| {
        if icon_button(ui, Some(Icon::Right), "", Look::Quiet)
            .on_hover_text("Next")
            .clicked()
        {
            *back -= 1;
        }
    });
}

impl Hydra {
    fn run_diag_kiro(&mut self) {
        if !self.overview.diag_busy.insert("kiro") {
            return;
        }
        self.run(
            "POST",
            "/api/connections/test",
            Some(json!({ "kind": "local", "id": "" })),
            |app, r| {
                app.overview.diag_busy.remove("kiro");
                app.overview.refresh_usage();
                match r {
                    Ok(v) => app.overview.diag_kiro = Some((v["ok"] == true, text(&v, "message").to_owned())),
                    Err(e) => app.overview.diag_kiro = Some((false, e)),
                }
            },
        );
    }

    fn run_diag_route(&mut self, kind: &'static str, id: String) {
        if !self.overview.diag_busy.insert("route") {
            return;
        }
        self.run(
            "POST",
            "/api/connections/test",
            Some(json!({ "kind": kind, "id": id })),
            |app, r| {
                app.overview.diag_busy.remove("route");
                app.connections.refresh();
                match r {
                    Ok(v) => app.overview.diag_route = Some((v["ok"] == true, text(&v, "message").to_owned())),
                    Err(e) => app.overview.diag_route = Some((false, e)),
                }
            },
        );
    }

    pub fn page_overview(&mut self, ui: &mut Ui, api: &Api) {
        let (query, _) = period(self.overview.period, self.overview.back);
        let data = self.overview.load.show(api, &format!("/api/overview?{query}"));
        let usage = self.overview.usage_value();
        let desktop = self.overview.desktop.show(api, "/api/desktop");
        let connections = self.connections.value.clone();
        let lead = match data.as_ref().map(|d| d["firstPromptToday"].as_i64()) {
            Some(Some(at)) => format!("First prompt today at {}", short_clock(at)),
            Some(None) => "No prompts today".into(),
            // Keeps the line, so nothing below moves when the answer comes.
            None => " ".into(),
        };
        title(ui, "Overview", &lead, |ui| {
            ui.allocate_ui_with_layout(vec2(380.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                period_bar(ui, &mut self.overview.period, &mut self.overview.back);
            });
        });

        let mut open_connect = false;
        let mut open_accounts = false;
        let mut check_kiro = false;
        let mut check_route: Option<(&'static str, String)> = None;

        // The page fills the window and no more: the last card of each column takes what is left.
        let room = ui.available_height();
        scroll().show(ui, |ui| {
            let start = ui.cursor().top();
            let left_over = move |ui: &Ui| room - (ui.cursor().top() - start) - 2.0;
            let max_w = ui.available_width().min(1440.0);
            let pad = ((ui.available_width() - max_w) * 0.5).max(0.0);
            let orig_spacing = ui.spacing().item_spacing;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if pad > 0.0 {
                    ui.add_space(pad);
                }
                ui.allocate_ui_with_layout(vec2(max_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing = orig_spacing;
                    ui.set_width(max_w);

                    // Only without a usable Kiro account. Being disconnected is a choice, and the
                    // route below shows it.
                    if !self.overview.hide_onboarding && usage.is_none() && self.overview.usage.error.is_some() {
                        let p = palette(ui);
                        Frame::new()
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0, p.accent))
                            .corner_radius(12)
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Set up a Kiro account").font(semibold(13.0)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if button(ui, "Hide", Look::Quiet).clicked() {
                                            self.overview.hide_onboarding = true;
                                        }
                                        if button(ui, "Open Accounts", Look::Primary).clicked() {
                                            open_accounts = true;
                                        }
                                    });
                                });
                            });
                        ui.add_space(12.0);
                    }

                    if let Some(e) = &self.overview.load.error {
                        notice(ui, e, true);
                        ui.add_space(8.0);
                    }

                    let wide = ui.available_width() >= 960.0;
                    let gap = 16.0;
                    let right_w = if wide {
                        (ui.available_width() * 0.32).clamp(320.0, 410.0)
                    } else {
                        ui.available_width()
                    };
                    let left_w = if wide {
                        ui.available_width() - right_w - gap
                    } else {
                        ui.available_width()
                    };
                    let is_running = self.running() > 0;
                    let mut chart_credits = self.overview.chart_credits;
                    let mut by_account = self.overview.by_account;

                    let mut draw_left = |ui: &mut Ui| {
                        if let Some(c) = &connections {
                            card(ui, |ui| {
                                ui.horizontal(|ui| {
                                    heading(ui, "Current route");
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (label, look) = if in_use(c) {
                                            ("Change", Look::Normal)
                                        } else {
                                            ("Connect", Look::Primary)
                                        };
                                        if button(ui, label, look).clicked() {
                                            open_connect = true;
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                path(ui, &stops(c), !in_use(c), is_running);
                                ui.add_space(8.0);
                                programs(ui, c, desktop.as_deref().is_some_and(|d| d["installed"] == true));
                            });
                            ui.add_space(12.0);
                        }
                        if let Some(d) = &data {
                            numbers(ui, d, self.overview.period, self.overview.back);
                            ui.add_space(12.0);
                            card(ui, |ui| {
                                ui.horizontal(|ui| {
                                    heading(ui, "Activity");
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        segments(ui, &mut chart_credits, &[(false, "Requests"), (true, "Credits")]);
                                    });
                                });
                                ui.add_space(6.0);
                                // Less the card's own edge below.
                                let height = (left_over(ui) - 17.0).clamp(150.0, 360.0);
                                let Some(days) = d["days"].as_array() else {
                                    // An older server is still running.
                                    muted(ui, "Restart the server to see your activity.");
                                    return;
                                };
                                let shown = (self.overview.period, self.overview.back);
                                if let Some(back) = calendar(ui, days, chart_credits, shown, height) {
                                    (self.overview.period, self.overview.back) = (Period::Day, back);
                                }
                            });
                        }
                    };

                    let mut draw_right = |ui: &mut Ui| {
                        if let Some(d) = &data {
                            if credits(
                                ui,
                                usage.as_deref(),
                                self.overview.usage.error.as_deref(),
                                self.overview.usage_came,
                                d,
                            ) {
                                open_accounts = true;
                            }
                            ui.add_space(12.0);
                        }
                        // Action-driven Quick Diagnostics (only runs when clicked)
                        card(ui, |ui| {
                            heading(ui, "Connection tests");
                            let p = palette(ui);

                            // 1. Kiro API
                            let kiro_state = if self.overview.diag_busy.contains("kiro") {
                                (p.accent, "Testing…".to_owned(), "")
                            } else if let Some((ok, msg)) = &self.overview.diag_kiro {
                                (tested(p, *ok).0, tested(p, *ok).1.to_owned(), msg.as_str())
                            } else {
                                (p.faint, "Not tested".to_owned(), "")
                            };
                            if diag_row(
                                ui,
                                "Kiro API",
                                &kiro_state.1,
                                kiro_state.2,
                                kiro_state.0,
                                self.overview.diag_busy.contains("kiro"),
                            ) {
                                check_kiro = true;
                            }

                            // 2. Active Proxy / Gateway (if configured)
                            if let Some(c) = &connections {
                                let mode = text(c, "mode");
                                if mode == "proxy" || mode == "gateway" {
                                    let kind = if mode == "proxy" { "proxy" } else { "gateway" };
                                    let id = text(c, kind).to_owned();
                                    let r_state = if self.overview.diag_busy.contains("route") {
                                        (p.accent, "Testing…".to_owned(), "")
                                    } else if let Some((ok, msg)) = &self.overview.diag_route {
                                        (tested(p, *ok).0, tested(p, *ok).1.to_owned(), msg.as_str())
                                    } else {
                                        (p.faint, "Not tested".to_owned(), "")
                                    };
                                    if diag_row(
                                        ui,
                                        if mode == "proxy" {
                                            "Proxy in use"
                                        } else {
                                            "Gateway in use"
                                        },
                                        &r_state.1,
                                        r_state.2,
                                        r_state.0,
                                        self.overview.diag_busy.contains("route"),
                                    ) {
                                        check_route = Some((kind, id));
                                    }
                                }
                            }
                        });
                        // Last, because its length changes with the period.
                        if let Some(d) = &data {
                            ui.add_space(12.0);
                            // Nothing is left in a small window, where the page scrolls.
                            used_by(ui, d, &mut by_account, (left_over(ui) - 34.0).max(0.0));
                        }
                    };

                    if wide {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            ui.allocate_ui_with_layout(vec2(left_w, 0.0), Layout::top_down(Align::Min), |ui| {
                                ui.set_width(left_w);
                                draw_left(ui);
                            });
                            ui.allocate_ui_with_layout(vec2(right_w, 0.0), Layout::top_down(Align::Min), |ui| {
                                ui.set_width(right_w);
                                draw_right(ui);
                            });
                        });
                    } else {
                        draw_left(ui);
                        ui.add_space(12.0);
                        draw_right(ui);
                    }
                    self.overview.chart_credits = chart_credits;
                    self.overview.by_account = by_account;
                });
            });
        });

        if open_connect {
            self.page = Page::Connect;
        }
        if open_accounts {
            self.page = Page::Accounts;
        }
        if check_kiro {
            self.run_diag_kiro();
        }
        if let Some((kind, id)) = check_route {
            self.run_diag_route(kind, id);
        }
    }
}

/// Which programs use this server, and by which way.
fn programs(ui: &mut Ui, c: &Value, desktop_installed: bool) {
    let p = palette(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (name, on, shown) in [
            ("Claude Desktop", c["desktop"] == true, desktop_installed),
            ("Claude Code", c["connected"] == true, true),
        ] {
            if on {
                status(ui, p.good, &format!("{name}: connected via {}", way(c)));
            } else if shown {
                status(ui, p.muted, &format!("{name}: not connected"));
            }
        }
    });
}
fn way(c: &Value) -> &'static str {
    match text(c, "mode") {
        "proxy" => "Proxy",
        "gateway" => "Gateway",
        _ => "Local",
    }
}

/// The result of a test in one word; the server's own words are in the tooltip.
fn tested(p: &Palette, ok: bool) -> (egui::Color32, &'static str) {
    if ok { (p.good, "Ready") } else { (p.bad, "Failed") }
}

fn diag_row(ui: &mut Ui, label: &str, state: &str, more: &str, color: egui::Color32, busy: bool) -> bool {
    let mut clicked = false;
    ui.separator();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 88.0).max(120.0));
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).font(medium(12.5)));
            let state = ui.label(RichText::new(state).font(regular(11.5)).color(color));
            if !more.is_empty() {
                state.on_hover_text(more);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                clicked = button(ui, if busy { "…" } else { "Test" }, Look::Normal).clicked();
            });
        });
    });
    clicked
}

fn numbers(ui: &mut Ui, d: &Value, kind: Period, back: u32) {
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
    let then_name = match (kind, back) {
        (Period::Day, 0) => "yesterday",
        (Period::Day, _) => "prior day",
        (Period::Week, _) => "prior week",
        (Period::Month, _) => "prior month",
    };
    // A period without requests says so with its zeros.
    let note = |text: String| if requests > 0.0 { text } else { String::new() };
    let change = |now: f64, then: f64| match then {
        _ if requests <= 0.0 || then <= 0.0 => String::new(),
        _ => format!(
            "{}{}% vs {then_name}",
            if now >= then { "+" } else { "" },
            number((now - then) / then * 100.0, 0)
        ),
    };
    let success = if requests > 0.0 {
        format!("{}%", number(ok(t), 1))
    } else {
        "—".into()
    };
    let saved = num(t, "saved_tokens");
    let cells = [
        (
            "Requests",
            number(requests, 0),
            change(requests, num(before, "requests")),
            p.ink,
        ),
        (
            "Credits used",
            number(num(t, "reported_credits"), 2),
            change(num(t, "reported_credits"), num(before, "reported_credits")),
            p.ink,
        ),
        (
            "Tokens sent",
            compact(num(t, "input_tokens")),
            note(format!("{} received", compact(num(t, "output_tokens")))),
            p.ink,
        ),
        (
            "Tokens saved",
            compact(saved),
            note(format!("{} cache hits", number(num(t, "cache_hits"), 0))),
            p.ink,
        ),
        (
            "Success",
            success,
            note(format!("{} on average", ms(num(t, "avg_latency")))),
            if requests > 0.0 && ok(t) >= 90.0 { p.good } else { p.ink },
        ),
    ];
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 114.0), Sense::hover());
    let stroke = egui::Stroke::new(1.0, p.line);
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        p.surface,
        stroke,
        egui::StrokeKind::Inside,
    );
    cell(
        ui.painter(),
        rect.left() + 16.0,
        rect.top() + 22.0,
        rect.width() - 32.0,
        &period(kind, back).1,
        semibold(14.0),
        p.ink,
        false,
    );
    let width = rect.width() / cells.len() as f32;
    for (i, (name, value, note, val_color)) in cells.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        if i > 0 {
            ui.painter().vline(x, rect.top() + 42.0..=rect.bottom() - 14.0, stroke);
        }
        let inner = width - 28.0;
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 48.0,
            inner,
            name,
            regular(12.0),
            p.muted,
            false,
        );
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 72.0,
            inner,
            value,
            semibold(21.0),
            *val_color,
            false,
        );
        cell(
            ui.painter(),
            x + 16.0,
            rect.top() + 96.0,
            inner,
            note,
            regular(11.5),
            p.faint,
            false,
        );
    }
}

fn credits(ui: &mut Ui, usage: Option<&Value>, error: Option<&str>, came: i64, d: &Value) -> bool {
    let mut open_accounts = false;
    let p = palette(ui);
    card(ui, |ui| {
        let plan = usage.map(|u| text(u, "plan")).unwrap_or_default();
        ui.horizontal(|ui| {
            kiro_logo(ui, 20.0);
            heading(ui, if plan.is_empty() { "Kiro credits" } else { plan });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Manage", Look::Quiet).clicked() {
                    open_accounts = true;
                }
            });
        });
        if let Some(account) = usage.and_then(|u| u["account"].as_str()) {
            muted(ui, format!("Account: {account}"));
        }
        if let Some(e) = error {
            muted(ui, e);
        }
        for c in usage.and_then(|u| u["credits"].as_array()).into_iter().flatten() {
            let (used, limit) = (num(c, "used"), num(c, "limit"));
            let share = if limit > 0.0 { (used / limit) as f32 } else { 0.0 };
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(number(used, 1)).font(semibold(19.0)));
                muted(ui, format!("/ {} {}", number(limit, 0), text(c, "label")));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    pill(ui, &format!("{}%", (share * 100.0).round() as i32), p.fill, p.muted);
                });
            });
            meter(ui, share);
            if let Some(at) = c["resetAt"].as_i64() {
                let day = chrono::DateTime::from_timestamp_millis(at)
                    .map(|t| t.with_timezone(&chrono::Local).format("%b %-d").to_string());
                muted(
                    ui,
                    format!("Resets {} · Updated {}", day.unwrap_or_default(), short_clock(came)),
                );
            }
        }
        let budget = num(&d["settings"], "monthlyCreditBudget");
        if budget > 0.0 {
            let used = num(&d["month"], "reported_credits");
            ui.add_space(4.0);
            muted(
                ui,
                format!("This month: {} / {} credits", number(used, 1), number(budget, 0)),
            );
            meter(ui, (used / budget) as f32);
        }
    });
    open_accounts
}

/// What the period went to: models or Kiro accounts.
fn used_by(ui: &mut Ui, d: &Value, by_account: &mut bool, height: f32) {
    card(ui, |ui| {
        ui.set_min_height(height);
        ui.horizontal(|ui| {
            heading(ui, "Usage");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                segments(ui, by_account, &[(false, "Models"), (true, "Accounts")]);
            });
        });
        ui.add_space(6.0);
        let Some(list) = d[if *by_account { "accounts" } else { "models" }].as_array() else {
            // An older server is still running.
            muted(ui, "Restart the server to see this.");
            return;
        };
        if list.is_empty() {
            muted(ui, "No data for this period.");
        } else if *by_account {
            accounts(ui, list);
        } else {
            models(ui, list, height - 46.0);
        }
    });
}

/// Every account, however many: the page scrolls. The bar is its share of the credits.
fn accounts(ui: &mut Ui, list: &[Value]) {
    let p = palette(ui);
    let total: f64 = list.iter().map(|a| num(a, "reported_credits")).sum();
    for a in list {
        let used = num(a, "reported_credits");
        let share = if total > 0.0 { used / total } else { 0.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        let painter = ui.painter();
        let line = |y: f32, left: &str, right: &str, room: f32, fonts: [egui::FontId; 2], ink| {
            let y = rect.top() + y;
            cell(
                painter,
                rect.left(),
                y,
                rect.width() - room - 8.0,
                left,
                fonts[0].clone(),
                ink,
                false,
            );
            cell(
                painter,
                rect.right() - room,
                y,
                room,
                right,
                fonts[1].clone(),
                p.muted,
                true,
            );
        };
        let credits = format!("{} cr", number(used, 2));
        line(
            9.0,
            text(a, "account"),
            &credits,
            90.0,
            [medium(12.5), mono(11.5)],
            p.ink,
        );
        let tokens = format!(
            "{} sent · {} received · {} req",
            compact(num(a, "input_tokens")),
            compact(num(a, "output_tokens")),
            number(num(a, "requests"), 0)
        );
        let percent = format!("{}%", number(share * 100.0, 0));
        line(25.0, &tokens, &percent, 34.0, [regular(11.5), mono(11.5)], p.muted);
        let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 37.0), vec2(rect.width(), 4.0));
        painter.rect_filled(bar, CornerRadius::same(2), p.fill);
        painter.rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * share as f32, 4.0)),
            CornerRadius::same(2),
            p.accent,
        );
    }
}

fn models(ui: &mut Ui, list: &[Value], height: f32) {
    let p = palette(ui);
    let most = list.iter().map(|m| num(m, "requests")).fold(1.0, f64::max);
    for m in list.iter().take((height / 34.0).clamp(1.0, 8.0) as usize) {
        let name = text(m, "model");
        let (soft, bar_color) = model_colors(p, name);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let share = (num(m, "requests") / most) as f32;
        let painter = ui.painter();
        painter.circle_filled(egui::pos2(rect.left() + 4.0, rect.top() + 9.0), 3.2, bar_color);
        cell(
            painter,
            rect.left() + 13.0,
            rect.top() + 9.0,
            rect.width() - 153.0,
            name,
            mono(12.0),
            p.ink,
            false,
        );
        let value = format!(
            "{} · {} cr",
            number(num(m, "requests"), 0),
            number(num(m, "reported_credits"), 2)
        );
        cell(
            painter,
            rect.right() - 140.0,
            rect.top() + 9.0,
            140.0,
            &value,
            mono(11.5),
            p.muted,
            true,
        );
        let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 21.0), vec2(rect.width(), 4.0));
        painter.rect_filled(bar, CornerRadius::same(2), soft);
        painter.rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * share, 4.0)),
            CornerRadius::same(2),
            bar_color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_are_asked_for_again_and_sooner_after_a_request() {
        let asked = Instant::now();
        let at = |s: u64| asked + Duration::from_secs(s);
        assert_eq!(usage_due(asked, None), at(60));
        assert_eq!(usage_due(asked, Some(at(30))), at(34));
        assert_eq!(usage_due(asked, Some(at(1))), at(15));
        assert_eq!(usage_due(asked, Some(at(59))), at(60));
    }
}
