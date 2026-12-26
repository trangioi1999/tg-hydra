use super::activity::calendar;
use crate::api::{Api, Load};
use crate::app::{Hydra, Page, stops};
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

pub struct Overview {
    period: Period,
    back: u32,
    load: Load,
    usage: Load,
    desktop: Load,
    hide_onboarding: bool,
    chart_credits: bool,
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
            desktop: Load::default(),
            hide_onboarding: false,
            chart_credits: false,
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
        self.usage.refresh();
    }
    pub fn usage_value(&self) -> Option<Arc<Value>> {
        self.usage.value.clone()
    }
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
                app.overview.usage.refresh();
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
        let usage = self.overview.usage.show(api, "/api/usage");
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
        let mut check_claude = false;
        let mut check_desktop = false;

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

                    // Onboarding banner when Kiro account or Claude Code is not ready yet
                    let has_account = usage.is_some() && self.overview.usage.error.is_none();
                    let connected = connections.as_ref().is_some_and(|c| c["connected"] == true);
                    if !self.overview.hide_onboarding && (!has_account || !connected) {
                        let p = palette(ui);
                        Frame::new()
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0, p.accent))
                            .corner_radius(12)
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let done = usize::from(has_account) + usize::from(connected);
                                    ui.label(RichText::new(format!("Setup · {done} of 2 done")).font(semibold(13.0)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if button(ui, "Hide", Look::Quiet).clicked() {
                                            self.overview.hide_onboarding = true;
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                // Only the next step stands out.
                                let second = if has_account { Look::Primary } else { Look::Normal };
                                ui.horizontal_wrapped(|ui| {
                                    if has_account {
                                        status(ui, p.good, "Kiro account added");
                                    } else if button(ui, "1. Add Kiro account", Look::Primary).clicked() {
                                        open_accounts = true;
                                    }
                                    if connected {
                                        status(ui, p.good, "Claude Code connected");
                                    } else if button(ui, "2. Connect Claude Code", second).clicked() {
                                        open_connect = true;
                                    }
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

                    let mut draw_left = |ui: &mut Ui| {
                        if let Some(c) = &connections {
                            card(ui, |ui| {
                                ui.horizontal(|ui| {
                                    heading(ui, "Current route");
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if button(ui, "Change", Look::Normal).clicked() {
                                            open_connect = true;
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                path(ui, &stops(c), c["connected"] != true, is_running);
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
                            if credits(ui, usage.as_deref(), self.overview.usage.error.as_deref(), d) {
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

                            // 3. Claude Code
                            let cc_ok = connections.as_ref().is_some_and(|c| c["connected"] == true);
                            let (cc_col, cc_txt) = if cc_ok {
                                (p.good, "Connected")
                            } else {
                                (p.muted, "Not connected")
                            };
                            if diag_row(ui, "Claude Code", cc_txt, "", cc_col, false) {
                                check_claude = true;
                            }

                            // 4. Claude Desktop
                            let (cd_col, cd_txt) = match desktop.as_deref() {
                                Some(d) if d["connected"] == true => (p.good, "Connected"),
                                Some(d) if d["installed"] == true => (p.muted, "Not connected"),
                                Some(_) => (p.faint, "Not installed"),
                                None => (p.faint, "Not tested"),
                            };
                            if diag_row(ui, "Claude Desktop", cd_txt, "", cd_col, false) {
                                check_desktop = true;
                            }
                        });
                        // Last, because its length changes with the period.
                        if let Some(d) = &data {
                            ui.add_space(12.0);
                            models(ui, d, left_over(ui) - 34.0);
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
        if check_claude {
            self.connections.refresh();
            self.say("Claude Code checked.", false);
        }
        if check_desktop {
            self.overview.desktop.refresh();
            self.say("Claude Desktop checked.", false);
        }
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

fn credits(ui: &mut Ui, usage: Option<&Value>, error: Option<&str>, d: &Value) -> bool {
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
                muted(ui, format!("Resets {}", day.unwrap_or_default()));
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

fn models(ui: &mut Ui, d: &Value, height: f32) {
    let p = palette(ui);
    card(ui, |ui| {
        ui.set_min_height(height);
        heading(ui, "Models");
        let list = d["models"].as_array().map(Vec::as_slice).unwrap_or_default();
        if list.is_empty() {
            muted(ui, "No data for this period.");
        }
        let most = list.iter().map(|m| num(m, "requests")).fold(1.0, f64::max);
        for m in list.iter().take(((height - 28.0) / 34.0).clamp(1.0, 8.0) as usize) {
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
    });
}
