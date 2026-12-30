//! The window: side bar, top command bar, the open page, the request detail inspector, questions and messages.
use crate::api::{Answer, Api, Event, Load, watch};
use crate::format::{clock, hint, moment, ms, num, route, text};
use crate::pages::{Connect, History, Log, Overview, SettingsPage};
use crate::prefs::Prefs;
use crate::theme::{medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, cell, dialog, icon_button, kiro_logo, mark, meter, model_colors, muted, notice, paint_icon,
    paint_kiro_logo, pill, route_colors, status, status_color,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Panel, Rect, RichText, Role, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, ViewportCommand, WidgetInfo, pos2, vec2,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

const ROWS: usize = 1000;
/// How often an open window tells the server that it is in use.
const TOUCH: Duration = Duration::from_secs(30);
/// The one name for Claude working as if tg-hydra was not there.
pub const OFF: &str = "Off";

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Overview,
    Log,
    History,
    Connect,
    Accounts,
    Settings,
}
type Then = Box<dyn FnOnce(&mut Hydra, Answer)>;

/// A question before something that cannot be undone, or that edits another program's files.
pub struct Ask {
    pub title: String,
    pub text: String,
    pub yes: &'static str,
    pub danger: bool,
    pub then: Box<dyn FnOnce(&mut Hydra)>,
}

#[derive(Default)]
struct Detail {
    id: String,
    path: String,
    load: Load,
    fetched: Option<Instant>,
    live: String,
    since: u64,
}

pub struct Hydra {
    pub dir: PathBuf,
    events: Receiver<Event>,
    restart: Sender<()>,
    pub api: Option<Api>,
    down: Option<String>,
    /// Newest first.
    pub rows: VecDeque<Value>,
    pub page: Page,
    pub overview: Overview,
    pub log: Log,
    pub history: History,
    pub connect: Connect,
    pub settings: SettingsPage,
    pub connections: Load,
    detail: Option<Detail>,
    pub log_split_bottom: bool,
    pub focus_search: bool,
    pub ask: Option<Ask>,
    /// The question is on screen already, so its default button has been chosen.
    ask_shown: bool,
    /// With the time it was first seen: a closed window shows it when it is opened.
    message: Option<(String, bool, Option<Instant>)>,
    waiting: Vec<(Receiver<Answer>, Then)>,
    #[cfg(any(windows, target_os = "macos"))]
    tray: Option<crate::tray::Tray>,
    pub prefs: Prefs,
    ctx: egui::Context,
    /// Frames until the window is put away, after a start without one.
    hide_in: Option<u8>,
    #[cfg(any(windows, target_os = "macos"))]
    explain_close: bool,
    /// The server stopped while the window was closed; it starts again with the window.
    asleep: bool,
    touched: Option<Instant>,
}

/// Puts the window away. macOS keeps it in the Dock: a click there cannot bring back a window
/// that is hidden altogether.
#[cfg(any(windows, target_os = "macos"))]
fn put_away(ctx: &egui::Context) {
    ctx.send_viewport_cmd(if cfg!(target_os = "macos") {
        ViewportCommand::Minimized(true)
    } else {
        ViewportCommand::Visible(false)
    });
}

pub fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

impl Hydra {
    pub fn new(dir: PathBuf, ctx: egui::Context, hidden: bool) -> Hydra {
        let (events, restart) = watch(dir.clone(), ctx.clone());
        let prefs = Prefs::load(&dir);
        prefs.apply(&ctx);
        let page = match std::env::var("TG_HYDRA_PAGE").as_deref() {
            Ok("log") => Page::Log,
            Ok("history") => Page::History,
            Ok("connect") => Page::Connect,
            Ok("accounts") => Page::Accounts,
            Ok("settings") => Page::Settings,
            _ => Page::Overview,
        };
        Hydra {
            #[cfg(any(windows, target_os = "macos"))]
            tray: crate::tray::Tray::new(&ctx),
            dir,
            events,
            restart,
            api: None,
            down: None,
            rows: VecDeque::new(),
            page,
            overview: Default::default(),
            log: Default::default(),
            history: Default::default(),
            connect: Default::default(),
            settings: Default::default(),
            connections: Default::default(),
            detail: None,
            log_split_bottom: false,
            focus_search: false,
            ask: None,
            ask_shown: false,
            message: None,
            waiting: vec![],
            prefs,
            ctx,
            hide_in: hidden.then_some(2),
            #[cfg(any(windows, target_os = "macos"))]
            explain_close: false,
            asleep: false,
            touched: None,
        }
    }
    pub fn save_prefs(&mut self) {
        self.prefs.apply(&self.ctx);
        if let Err(e) = self.prefs.save(&self.dir) {
            self.say(format!("Couldn't save preferences: {e}"), true);
        }
    }
    /// Whether nobody can see the window.
    fn hidden(&self) -> bool {
        self.ctx.input(|i| i.viewport().visible() == Some(false))
    }

    /// Calls the server and hands its answer to `then` in a later frame.
    pub fn run(
        &mut self,
        method: &'static str,
        path: &str,
        body: Option<Value>,
        then: impl FnOnce(&mut Hydra, Answer) + 'static,
    ) {
        if let Some(api) = &self.api {
            self.waiting.push((api.call(method, path, body), Box::new(then)));
        }
    }
    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.message = Some((text.into(), bad, None));
        // Something chosen from the tray menu went wrong.
        if bad && self.hidden() {
            show_window(&self.ctx);
        }
    }
    pub fn restart_server(&mut self) {
        self.down = None;
        let _ = self.restart.send(());
    }
    pub fn ask_stop_server(&mut self) {
        let running = match self.running() {
            0 => String::new(),
            n => format!("Requests in progress will be cut off: {n}. "),
        };
        self.ask = Some(Ask {
            title: "Stop the server?".into(),
            text: format!("{running}If Claude is connected, its next prompt starts the server again."),
            yes: "Stop server",
            danger: true,
            then: Box::new(|app| {
                app.run("POST", "/api/shutdown", None, |app, r| {
                    if let Err(e) = r {
                        app.say(e, true);
                    }
                });
            }),
        });
    }
    pub fn open(&mut self, id: &str) {
        self.detail = Some(Detail {
            id: id.to_owned(),
            ..Default::default()
        });
    }
    pub fn selected_id(&self) -> Option<&str> {
        self.detail.as_ref().map(|d| d.id.as_str())
    }
    pub fn running(&self) -> usize {
        self.rows.iter().take(100).filter(|r| r["status"] == 0).count()
    }
    pub fn stop_request(&mut self, id: &str) {
        self.run("POST", &format!("/api/requests/{id}/cancel"), None, |app, r| {
            if let Err(e) = r {
                app.say(e, true);
            }
        });
    }

    /// Changes the way out for every program that is connected. Asks first when that edits a
    /// program's settings.
    pub fn use_mode(&mut self, mode: &'static str, id: &str) {
        let is = |key: &str| self.connections.value.as_ref().is_some_and(|c| c[key] == true);
        match (is("connected"), is("desktop"), mode) {
            (false, true, "off") => self.ask_desktop(false),
            // Claude Code stays as it is; it is connected on the Connect page.
            (false, true, _) => self.set_mode(mode, id, false),
            _ => self.set_mode(mode, id, true),
        }
    }
    /// Connects or disconnects Claude Code; the way out stays the same.
    pub fn ask_claude(&mut self, on: bool) {
        let mode = match self.connections.value.as_ref().map(|c| text(c, "mode")) {
            _ if !on => "off",
            Some("proxy") => "proxy",
            Some("gateway") => "gateway",
            _ => "local",
        };
        self.set_mode(mode, "", true);
    }
    fn set_mode(&mut self, mode: &'static str, id: &str, claude: bool) {
        let is = |key: &str| self.connections.value.as_ref().is_some_and(|c| c[key] == true);
        let (connected, desktop) = (is("connected"), is("desktop"));
        let id = id.to_owned();
        let change = move |app: &mut Hydra| {
            app.run(
                "PUT",
                "/api/connections",
                Some(json!({ "mode": mode, "id": id, "connect": claude })),
                move |app, r| match r {
                    Ok(v) => {
                        let login = |c: &Value| c["claudeLogin"] == true;
                        let before = app.connections.value.as_ref().is_some_and(|c| login(c));
                        let changed = before != login(&v);
                        app.connections.value = Some(Arc::new(v));
                        let done = if mode == "off" {
                            "Disconnected. New Claude sessions use Anthropic."
                        } else if changed {
                            "Switched. Open a new Claude Code session to use it."
                        } else {
                            "Switched. Applies from the next request."
                        };
                        app.say(done, false);
                    }
                    Err(e) => app.say(e, true),
                },
            );
        };
        if !claude || connected != (mode == "off") {
            return change(self);
        }
        self.ask = Some(if mode == "off" {
            Ask {
                title: "Disconnect Claude Code?".into(),
                text: format!(
                    "New sessions will use Anthropic, not Kiro. Open sessions won't change.{}",
                    if desktop {
                        " Claude Desktop stays connected."
                    } else {
                        ""
                    }
                ),
                yes: "Disconnect",
                danger: false,
                then: Box::new(change),
            }
        } else {
            Ask {
                title: "Connect Claude Code?".into(),
                text: "This edits Claude Code's settings and keeps a backup.".into(),
                yes: "Connect",
                danger: false,
                then: Box::new(change),
            }
        });
    }

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Starting => (self.api, self.down) = (None, None),
                Event::Down(why) => {
                    // "Stopped" right after a failed start would hide the reason.
                    if self.down.is_none() {
                        self.down = Some(why);
                    }
                    self.api = None;
                    self.asleep |= self.hidden();
                }
                Event::Connections => self.connections.refresh(),
                Event::Ready(api) => {
                    self.rows.clear();
                    self.connections.refresh();
                    self.overview.refresh_usage();
                    (self.api, self.down) = (Some(api), None);
                    self.asleep = false;
                }
                Event::Row(row) => self.add(row),
            }
        }
        let waiting = std::mem::take(&mut self.waiting);
        for (rx, then) in waiting {
            match rx.try_recv() {
                Ok(answer) => then(self, answer),
                Err(std::sync::mpsc::TryRecvError::Empty) => self.waiting.push((rx, then)),
                Err(_) => {}
            }
        }
    }
    fn add(&mut self, row: Value) {
        let found = self.rows.iter().take(300).position(|r| r["id"] == row["id"]);
        let done = row["status"] != 0;
        match found {
            Some(i) => self.rows[i] = row,
            None => self.rows.push_front(row),
        }
        self.rows.truncate(ROWS);
        if done {
            self.overview.refresh();
            self.overview.credits_spent();
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.ask.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (page, slash) = ctx.input(|i| {
            let p = if i.key_pressed(egui::Key::Num1) {
                Some(Page::Overview)
            } else if i.key_pressed(egui::Key::Num2) {
                Some(Page::Log)
            } else if i.key_pressed(egui::Key::Num3) {
                Some(Page::History)
            } else if i.key_pressed(egui::Key::Num4) {
                Some(Page::Connect)
            } else if i.key_pressed(egui::Key::Num5) {
                Some(Page::Accounts)
            } else if i.key_pressed(egui::Key::Num6) {
                Some(Page::Settings)
            } else {
                None
            };
            (p, i.key_pressed(egui::Key::Slash))
        });
        if let Some(next) = page {
            self.page = next;
            self.detail = None;
            self.connections.refresh();
            self.history.refresh();
        }
        if slash && matches!(self.page, Page::Log | Page::History) {
            self.focus_search = true;
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        // Clean brand header (no version clutter near the logo)
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            mark(ui, 46.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("TG Hydra").font(semibold(15.5)));
                ui.label(RichText::new("Local AI Router").font(regular(11.5)).color(p.muted));
            });
        });
        ui.add_space(14.0);
        ui.separator();
        ui.add_space(10.0);

        ui.spacing_mut().item_spacing.y = 2.0;
        for (idx, (page, label, icon)) in [
            (Page::Overview, "Overview", Icon::Grid),
            (Page::Log, "Live log", Icon::Terminal),
            (Page::History, "History", Icon::Clock),
            (Page::Connect, "Connect", Icon::Plug),
            (Page::Accounts, "Accounts", Icon::User),
            (Page::Settings, "Settings", Icon::Sliders),
        ]
        .into_iter()
        .enumerate()
        {
            let on = self.page == page;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
            let fill = if on {
                p.accent_soft
            } else if r.hovered() {
                p.fill
            } else {
                Color32::TRANSPARENT
            };
            let line = if r.has_focus() { p.accent } else { Color32::TRANSPARENT };
            ui.painter().rect(
                rect,
                CornerRadius::same(9),
                fill,
                Stroke::new(1.0, line),
                StrokeKind::Inside,
            );
            let icon_ink = if on { p.accent } else { p.muted };
            let text_ink = if on { p.ink } else { p.muted };
            paint_icon(ui.painter(), icon, rect.left_center() + vec2(17.0, 0.0), 16.0, icon_ink);
            cell(
                ui.painter(),
                rect.left() + 34.0,
                rect.center().y,
                136.0,
                label,
                medium(13.0),
                text_ink,
                false,
            );
            let running = self.running();
            if page == Page::Log && running > 0 {
                let badge =
                    egui::Rect::from_min_size(pos2(rect.right() - 32.0, rect.center().y - 9.0), vec2(24.0, 18.0));
                ui.painter().rect_filled(badge, CornerRadius::same(6), p.accent);
                cell(
                    ui.painter(),
                    badge.left(),
                    badge.center().y,
                    badge.width(),
                    &running.to_string(),
                    mono(11.0),
                    p.on_accent,
                    false,
                );
            } else {
                let key = (idx + 1).to_string();
                let krect =
                    egui::Rect::from_min_size(pos2(rect.right() - 24.0, rect.center().y - 8.5), vec2(18.0, 17.0));
                ui.painter().rect(
                    krect,
                    CornerRadius::same(4),
                    p.fill,
                    Stroke::new(1.0, p.line),
                    StrokeKind::Inside,
                );
                let kg = ui.painter().layout_no_wrap(key, mono(10.0), p.faint);
                ui.painter().galley(krect.center() - kg.size() / 2.0, kg, p.faint);
            }
            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.page = page;
                self.detail = None;
                self.connections.refresh();
                self.history.refresh();
            }
        }

        // Bottom footer: Version + Port on last line, and Kiro Credit mini card
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            // Subtle bottom status + version line
            ui.horizontal(|ui| {
                let port = self.api.as_ref().map(|api| api.config.port);
                let (color, label, tip) = match port {
                    Some(port) => (p.good, format!("Running · {port}"), "Click to stop the server"),
                    None if self.down.is_some() => (p.bad, "Server is off".into(), "Click to start the server"),
                    None => (p.warn, "Starting…".into(), ""),
                };
                let r = status(ui, color, &label).interact(Sense::click());
                if !tip.is_empty() && r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                    if port.is_some() {
                        self.ask_stop_server();
                    } else {
                        self.restart_server();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                            .font(mono(11.0))
                            .color(p.faint),
                    );
                });
            });

            // Clickable Kiro Credit Mini Card (fixed compact height so bottom_up never stretches it)
            if let Some(usage) = self.overview.usage_value()
                && let Some(first_credit) = usage["credits"].as_array().and_then(|a| a.first())
            {
                let used = num(first_credit, "used");
                let limit = num(first_credit, "limit");
                let share = if limit > 0.0 { (used / limit) as f32 } else { 0.0 };
                let account = usage["account"].as_str().unwrap_or("Kiro");
                // Placed by hand: the column is filled from the bottom, where a card that
                // turns out taller than its place would cover the line below it.
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::click());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(10),
                    p.surface,
                    Stroke::new(1.0, p.line),
                    StrokeKind::Inside,
                );
                let inner = rect.shrink(12.0);
                let (top, bottom) = (inner.top() + 8.0, inner.bottom() - 7.0);
                let icon = egui::Rect::from_center_size(pos2(inner.left() + 8.0, top), vec2(16.0, 16.0));
                paint_kiro_logo(ui.painter(), icon);
                let percent = format!("{}%", (share * 100.0).round() as i32);
                let color = match share {
                    s if s >= 0.82 => p.bad,
                    s if s >= 0.6 => p.gold,
                    _ => p.muted,
                };
                let (left, half) = (inner.left(), inner.width() / 2.0);
                let name = inner.width() - 24.0 - 44.0;
                cell(
                    ui.painter(),
                    left + 24.0,
                    top,
                    name,
                    account,
                    medium(12.5),
                    p.ink,
                    false,
                );
                cell(
                    ui.painter(),
                    inner.right() - 40.0,
                    top,
                    40.0,
                    &percent,
                    medium(12.5),
                    color,
                    true,
                );
                let bar = egui::Rect::from_min_size(pos2(left, inner.top() + 24.0), vec2(inner.width(), 10.0));
                meter(&mut ui.new_child(egui::UiBuilder::new().max_rect(bar)), share);
                let used = crate::format::number(used, 1);
                let limit = format!("/ {} cr", crate::format::number(limit, 0));
                cell(ui.painter(), left, bottom, half, &used, mono(11.0), p.ink, false);
                cell(
                    ui.painter(),
                    left + half,
                    bottom,
                    half,
                    &limit,
                    mono(11.0),
                    p.muted,
                    true,
                );
                if r.on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Manage accounts")
                    .clicked()
                {
                    self.page = Page::Accounts;
                    self.detail = None;
                }
            }
        });
    }

    fn top_command_bar(&mut self, ui: &mut Ui) {
        let Some(c) = self.connections.value.clone() else {
            return;
        };
        let p = palette(ui);
        let off = !in_use(&c);
        let now = if off { "off" } else { text(&c, "mode") };
        let first = |list: &str, key: &str| {
            let saved = text(&c, key).to_owned();
            let any = c[list]
                .as_array()
                .and_then(|l| l.first())
                .map(|e| text(e, "id").to_owned());
            if saved.is_empty() { any } else { Some(saved) }
        };
        let system = !text(&c, "systemProxy").is_empty();
        let proxy_id = first("proxies", "proxy").or(system.then(|| "system".to_owned()));
        let gateway_id = first("gateways", "gateway");

        let mut picked: Option<(&'static str, Option<String>)> = None;
        let size = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            // One strip of equal cells, so nothing moves when the mode changes.
            let (cell, gap) = (vec2(98.0, 30.0), 13.0);
            let (strip, _) = ui.allocate_exact_size(vec2(cell.x * 4.0 + gap + 6.0, 36.0), Sense::hover());
            ui.painter().rect_filled(strip, CornerRadius::same(10), p.fill);
            let rule = strip.left() + 3.0 + cell.x * 3.0 + gap / 2.0;
            ui.painter()
                .vline(rule, strip.shrink(10.0).y_range(), Stroke::new(1.0, p.fill_strong));
            for (n, (mode, label, hint, icon, id)) in [
                ("local", "Local", "Straight to Kiro", Icon::Bolt, Some(String::new())),
                ("proxy", "Proxy", "To Kiro through a proxy", Icon::Shield, proxy_id),
                ("gateway", "Gateway", "Through another gateway", Icon::Globe, gateway_id),
                ("off", OFF, "Claude uses Anthropic", Icon::Power, Some(String::new())),
            ]
            .into_iter()
            .enumerate()
            {
                let on = now == mode;
                let x = strip.left() + 3.0 + cell.x * n as f32 + if n == 3 { gap } else { 0.0 };
                let rect = Rect::from_min_size(pos2(x, strip.top() + 3.0), cell);
                let r = ui
                    .interact(rect, ui.scope_id().with(("mode", mode)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(hint);
                r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, label));
                let (fill, ink) = match (on, mode) {
                    (true, "off") => (p.fill_strong, p.ink),
                    (true, _) => (p.accent_soft, p.accent),
                    _ if r.hovered() => (p.fill_strong, p.ink),
                    _ => (Color32::TRANSPARENT, p.muted),
                };
                let edge = match (r.has_focus(), on) {
                    (true, _) => Stroke::new(1.5, p.accent),
                    (_, true) => Stroke::new(1.0, ink.gamma_multiply(0.35)),
                    _ => Stroke::NONE,
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(7), fill, edge, StrokeKind::Inside);
                let name = ui.painter().layout_no_wrap(label.to_owned(), medium(13.0), ink);
                let left = rect.center().x - (name.size().x + 21.0) / 2.0;
                paint_icon(ui.painter(), icon, pos2(left + 7.0, rect.center().y), 14.0, ink);
                ui.painter()
                    .galley(pos2(left + 21.0, rect.center().y - name.size().y / 2.0), name, ink);
                if r.clicked() && !on {
                    picked = Some((mode, id));
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if let Some(usage) = self.overview.usage_value()
                    && let Some(account) = usage["account"].as_str()
                {
                    let name = ui.painter().layout_no_wrap(account.to_owned(), medium(13.0), p.ink);
                    let (rect, r) = ui.allocate_exact_size(vec2(name.size().x + 42.0, 36.0), Sense::click());
                    let r = r
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Manage accounts");
                    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, account));
                    let fill = if r.hovered() { p.fill_strong } else { p.fill };
                    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
                    let mark = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(18.0, 18.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(mark), |ui| kiro_logo(ui, 18.0));
                    ui.painter().galley(
                        pos2(rect.left() + 34.0, rect.center().y - name.size().y / 2.0),
                        name,
                        p.ink,
                    );
                    if r.clicked() {
                        self.page = Page::Accounts;
                        self.detail = None;
                    }
                }
                let running = self.running();
                if running > 0 {
                    status(ui, p.accent, &format!("{running} running"));
                }
            });
        });

        match picked {
            Some((mode, Some(id))) => self.use_mode(mode, &id),
            Some((_, None)) => {
                self.page = Page::Connect;
                self.say("Not set up yet. Add it here first.", false);
            }
            None => {}
        }
    }

    fn body(&mut self, ui: &mut Ui) {
        let Some(api) = self.api.clone() else {
            ui.add_space(ui.available_height() * 0.3);
            ui.vertical_centered(|ui| match self.down.clone() {
                Some(why) => {
                    ui.label(RichText::new("Server is off").font(semibold(18.0)));
                    muted(ui, why);
                    ui.add_space(10.0);
                    if button(ui, "Start server", Look::Primary).clicked() {
                        self.restart_server();
                    }
                }
                None => {
                    ui.spinner();
                    muted(ui, "Starting…");
                }
            });
            return;
        };
        match self.page {
            Page::Overview => self.page_overview(ui, &api),
            Page::Log => self.page_log(ui),
            Page::History => self.page_history(ui, &api),
            Page::Connect => self.page_connect(ui, &api),
            Page::Accounts => self.page_accounts(ui, &api),
            Page::Settings => self.page_settings(ui, &api),
        }
        self.focus_search = false;
    }

    fn detail_panel(&mut self, ui: &mut Ui, horizontal_layout: bool) {
        let Some(mut d) = self.detail.take() else { return };
        let Some(api) = self.api.clone() else { return };
        let p = palette(ui);
        let fresh = self.rows.iter().find(|r| r["id"] == d.id.as_str()).cloned();
        let running = fresh.as_ref().is_some_and(|r| r["status"] == 0);
        if d.path.is_empty() {
            d.path = format!("/api/requests/{}?since=0", d.id);
            d.fetched = Some(Instant::now());
        }
        let answer = d.load.show(&api, &d.path);
        if !d.load.loading()
            && let Some(v) = &answer
            && let Some(live) = v["live"].as_object()
        {
            let total = live["total"].as_u64().unwrap_or(0);
            if total != d.since {
                d.live.push_str(live["text"].as_str().unwrap_or_default());
                d.since = total;
            }
        }
        let finished = answer.as_ref().is_some_and(|v| v["request"]["status"] != 0);
        let every = Duration::from_millis(100);
        if !finished && !d.load.loading() {
            if d.fetched.is_none_or(|t| t.elapsed() >= every) {
                d.path = format!("/api/requests/{}?since={}", d.id, d.since);
                d.load.refresh();
                d.fetched = Some(Instant::now());
            }
            ui.ctx().request_repaint_after(every);
        }
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape)) && self.ask.is_none();
        let copy_text = if !d.live.is_empty() {
            Some(d.live.clone())
        } else {
            answer.as_ref().and_then(|v| {
                let resp = text(&v["payload"], "response");
                let err_msg = text(&v["request"], "error_message");
                if !resp.is_empty() {
                    Some(resp.to_owned())
                } else if !err_msg.is_empty() {
                    Some(err_msg.to_owned())
                } else {
                    None
                }
            })
        };

        ui.horizontal(|ui| {
            ui.label(RichText::new("Request details").font(semibold(15.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close |= icon_button(ui, Some(Icon::X), "", Look::Quiet)
                    .on_hover_text("Close (Esc)")
                    .clicked();
                if running && icon_button(ui, Some(Icon::Stop), "Stop", Look::Danger).clicked() {
                    self.stop_request(&d.id);
                }
                if let Some(txt) = &copy_text
                    && icon_button(ui, Some(Icon::Copy), "Copy", Look::Normal).clicked()
                {
                    ui.ctx().copy_text(txt.clone());
                    self.say("Copied.", false);
                }
            });
        });
        if let Some(e) = &d.load.error {
            notice(ui, e, true);
        }
        let row = fresh.or_else(|| answer.as_ref().map(|v| v["request"].clone()));
        if let (Some(r), Some(v)) = (row, &answer) {
            ScrollArea::vertical()
                .id_salt("detail")
                .auto_shrink(false)
                .show(ui, |ui| {
                    let state = r["status"].as_i64().unwrap_or(0);
                    let word = match state {
                        0 => "Running".to_owned(),
                        499 => "Canceled".to_owned(),
                        s if s >= 400 => format!("Error {s}"),
                        _ => "Success".to_owned(),
                    };
                    ui.horizontal(|ui| {
                        status(ui, status_color(p, state), &word);
                        let (mbg, mfg) = model_colors(p, text(&r, "model"));
                        pill(ui, text(&r, "model"), mbg, mfg);
                        let (rbg, rfg) = route_colors(p, text(&r, "mode"));
                        pill(ui, &route(&r), rbg, rfg);
                    });
                    if state >= 400 {
                        ui.add_space(4.0);
                        let code = text(&r, "error_code");
                        let mut message = format!("{}\n{code}", text(&r, "error_message"));
                        if let Some(h) = hint(code) {
                            message = format!("{}\n{h}\n{code}", text(&r, "error_message"));
                        }
                        notice(ui, message.trim(), true);
                    }
                    ui.add_space(6.0);

                    let draw_facts = |ui: &mut Ui| {
                        let credit = r["reported_credits"].as_f64();
                        let saved = num(&r, "saved_tokens");
                        let facts = [
                            ("Time", moment(r["started"].as_i64().unwrap_or(0)), p.ink),
                            ("Source", crate::format::source(&r), p.ink),
                            (
                                "Tokens in → out",
                                format!(
                                    "{} → {}",
                                    crate::format::number(num(&r, "input_tokens"), 0),
                                    crate::format::number(num(&r, "output_tokens"), 0)
                                ),
                                p.ink,
                            ),
                            (
                                "Kiro credits",
                                credit.map_or("—".into(), |c| crate::format::number(c, 3)),
                                if credit.is_some_and(|c| c > 0.0) {
                                    p.gold
                                } else {
                                    p.good
                                },
                            ),
                            (
                                "Saved",
                                if saved > 0.0 {
                                    format!("{} tokens", crate::format::compact(saved))
                                } else {
                                    "—".into()
                                },
                                if saved > 0.0 { p.good } else { p.muted },
                            ),
                            (
                                "TTFB / Total",
                                format!(
                                    "{} / {}",
                                    r["ttfb"].as_f64().map_or("—".into(), ms),
                                    r["latency"].as_f64().filter(|_| state != 0).map_or("—".into(), ms)
                                ),
                                p.ink,
                            ),
                        ];
                        let account = r["account"].as_str().map(|a| ("Account", a.to_owned(), p.violet));
                        for (name, value, color) in facts.into_iter().chain(account) {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(108.0, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_width(108.0);
                                        muted(ui, name);
                                    },
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(value).font(medium(12.5)).color(color))
                                        .truncate()
                                        .selectable(true),
                                );
                            });
                        }
                    };

                    let draw_steps = |ui: &mut Ui| {
                        ui.label(RichText::new("Steps").font(semibold(13.0)));
                        let steps: Vec<&Value> = v["steps"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|s| s["state"] != "pending")
                            .collect();
                        let len = steps.len();
                        for (idx, s) in steps.into_iter().enumerate() {
                            let (name, what) = crate::format::step(s);
                            let color = match text(s, "state") {
                                "error" => p.bad,
                                "active" => p.accent,
                                "skip" => p.faint,
                                _ => p.good,
                            };
                            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                            let painter = ui.painter();
                            let dot_center = rect.left_top() + vec2(6.0, 11.0);
                            // Vertical timeline rail connecting steps
                            if idx + 1 < len {
                                painter.line_segment(
                                    [dot_center + vec2(0.0, 5.0), pos2(dot_center.x, rect.bottom() + 4.0)],
                                    Stroke::new(1.5, p.line),
                                );
                            }
                            painter.circle_filled(dot_center, 3.8, color);
                            let width = rect.width() - 88.0;
                            cell(
                                painter,
                                rect.left() + 18.0,
                                rect.top() + 11.0,
                                width,
                                name,
                                medium(12.5),
                                p.ink,
                                false,
                            );
                            cell(
                                painter,
                                rect.left() + 18.0,
                                rect.top() + 26.0,
                                rect.width() - 18.0,
                                &what,
                                regular(11.5),
                                p.muted,
                                false,
                            );
                            let time = match text(s, "state") {
                                "skip" => "skipped".into(),
                                _ => s["dur"].as_f64().filter(|d| *d > 0.0).map_or(String::new(), ms),
                            };
                            cell(
                                painter,
                                rect.right() - 68.0,
                                rect.top() + 11.0,
                                68.0,
                                &time,
                                mono(11.0),
                                p.muted,
                                true,
                            );
                        }
                    };

                    if horizontal_layout {
                        ui.columns(2, |cols| {
                            draw_facts(&mut cols[0]);
                            draw_steps(&mut cols[1]);
                        });
                    } else {
                        draw_facts(ui);
                        ui.add_space(10.0);
                        draw_steps(ui);
                    }

                    let payload = &v["payload"];
                    let blocks = [
                        ("Reply in progress", d.live.as_str()),
                        ("Request body", text(payload, "request")),
                        ("Response body", text(payload, "response")),
                    ];
                    for (name, body) in blocks.into_iter().filter(|(_, b)| !b.is_empty()) {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(if name.starts_with("Reply") && !running {
                                "Reply"
                            } else {
                                name
                            })
                            .font(semibold(13.0)),
                        );
                        Frame::new()
                            .fill(p.fill)
                            .corner_radius(8)
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ScrollArea::vertical()
                                    .id_salt(name)
                                    .max_height(if horizontal_layout { 140.0 } else { 240.0 })
                                    .stick_to_bottom(running)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(RichText::new(tail(body, 20_000)).font(mono(11.5)))
                                                .wrap()
                                                .selectable(true),
                                        );
                                    });
                            });
                    }
                    ui.add_space(8.0);
                    muted(ui, format!("ID {}", d.id));
                });
        } else if d.load.error.is_none() {
            ui.spinner();
        }
        if !close && self.detail.is_none() {
            self.detail = Some(d);
        }
    }

    /// Said once, before the first time a closed window stays in the background.
    #[cfg(any(windows, target_os = "macos"))]
    fn closing(&mut self, ctx: &egui::Context) {
        if !self.explain_close {
            return;
        }
        let place = if cfg!(target_os = "macos") {
            "Reopen it from the Dock or the menu bar."
        } else {
            "Reopen it from the tray, next to the clock."
        };
        let mut quits = None;
        let modal = dialog(ctx, "closing", 420.0, |ui| {
            ui.label(RichText::new("Keep TG Hydra running?").font(semibold(16.0)));
            ui.add_space(4.0);
            let text = format!("{place} You can change this in Settings.");
            ui.label(RichText::new(text).color(palette(ui).muted));
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Run in background", Look::Primary).clicked() {
                    quits = Some(false);
                }
                if button(ui, "Quit", Look::Normal).clicked() {
                    quits = Some(true);
                }
            });
        });
        if let Some(quits) = quits {
            self.explain_close = false;
            self.prefs.close_quits = quits;
            self.prefs.close_explained = true;
            self.save_prefs();
            if quits {
                self.tray = None;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                put_away(ctx);
            }
        } else if modal.should_close() {
            self.explain_close = false;
        }
    }

    fn questions(&mut self, ctx: &egui::Context) {
        self.ask_shown &= self.ask.is_some();
        if let Some(ask) = self.ask.take() {
            let mut answer = None;
            let modal = dialog(ctx, "ask", 400.0, |ui| {
                ui.label(RichText::new(&ask.title).font(semibold(16.0)));
                ui.add_space(4.0);
                ui.label(RichText::new(&ask.text).color(palette(ui).muted));
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let yes = button(ui, ask.yes, if ask.danger { Look::Danger } else { Look::Primary });
                    let no = button(ui, "Cancel", Look::Normal);
                    // Enter answers at once, but never with something that cannot be undone.
                    if !std::mem::replace(&mut self.ask_shown, true) {
                        if ask.danger { &no } else { &yes }.request_focus();
                    }
                    if yes.clicked() {
                        answer = Some(true);
                    }
                    if no.clicked() {
                        answer = Some(false);
                    }
                });
            });
            match answer {
                Some(true) => (ask.then)(self),
                Some(false) => {}
                None if modal.should_close() => {}
                None => self.ask = Some(ask),
            }
        }
        if let Some((text, bad, at)) = &mut self.message {
            let life = Duration::from_secs(if *bad { 9 } else { 4 });
            let seen = at.get_or_insert_with(Instant::now).elapsed();
            let Some(left) = life.checked_sub(seen) else {
                self.message = None;
                return;
            };
            ctx.request_repaint_after(left);
            let mut close = false;
            egui::Area::new(egui::Id::unique("message"))
                .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let p = palette(ui);
                    let line = if *bad { p.bad } else { p.accent };
                    let frame = Frame::popup(ui.style())
                        .stroke(Stroke::new(1.0, line))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(16, 12));
                    let r = frame.show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.label(RichText::new(text.as_str()).color(if *bad { p.bad } else { p.ink }));
                    });
                    close = r.response.interact(Sense::click()).clicked();
                });
            if close {
                self.message = None;
            }
        }
    }
}

fn tail(text: &str, max: usize) -> &str {
    let cut = text.len().saturating_sub(max);
    let cut = (cut..text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    &text[cut..]
}

/// The name of the saved proxy or gateway in use.
pub fn chosen(c: &Value) -> Option<&Value> {
    let (list, key) = match text(c, "mode") {
        "proxy" => ("proxies", "proxy"),
        "gateway" => ("gateways", "gateway"),
        _ => return None,
    };
    c[list].as_array()?.iter().find(|e| e["id"] == c[key])
}
#[cfg(any(windows, target_os = "macos"))]
pub fn mode_label(c: &Value) -> String {
    match (text(c, "mode"), chosen(c)) {
        ("proxy", Some(e)) => format!("Through proxy {}", text(e, "name")),
        ("proxy", None) => "System proxy".into(),
        ("gateway", Some(e)) => format!("Through gateway {}", text(e, "name")),
        _ => "Direct to Kiro".into(),
    }
}
/// Whether Claude Code or Claude Desktop goes through this server.
pub fn in_use(c: &Value) -> bool {
    c["connected"] == true || c["desktop"] == true
}
/// The stops between Claude and the model, for the path drawing.
pub fn stops(c: &Value) -> Vec<(String, String)> {
    let host = |url: &str| url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_owned();
    let first = match (c["connected"] == true, c["desktop"] == true) {
        (true, true) => ("Claude", "Code and Desktop"),
        (false, true) => ("Claude Desktop", "this computer"),
        _ => ("Claude Code", "this computer"),
    };
    let mut out = vec![(first.0.to_owned(), first.1.to_owned())];
    if !in_use(c) {
        out.push(("Anthropic".into(), "without Kiro".into()));
        return out;
    }
    out.push(("tg-hydra".into(), format!("127.0.0.1:{}", c["port"])));
    let proxy = |id: &str| match id {
        "system" => Some(("System proxy".to_owned(), text(c, "systemProxy").to_owned())),
        id => c["proxies"]
            .as_array()?
            .iter()
            .find(|e| e["id"] == id)
            .map(|e| (text(e, "name").to_owned(), host(text(e, "url")))),
    };
    match (text(c, "mode"), chosen(c)) {
        ("proxy", _) => out.extend(proxy(text(c, "proxy"))),
        ("gateway", Some(g)) => {
            out.extend(proxy(text(g, "proxy")));
            out.push((text(g, "name").to_owned(), host(text(g, "url"))));
            return out;
        }
        _ => {}
    }
    out.push(("Kiro".into(), "your account".into()));
    out
}

impl eframe::App for Hydra {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
        // Here and not with the page, so the tray menu is right while the window is closed.
        if let Some(api) = self.api.clone() {
            self.connections.show(&api, "/api/connections");
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(tray) = self.tray.take() {
            for command in tray.commands() {
                match command {
                    crate::tray::Command::Show => show_window(ctx),
                    crate::tray::Command::Quit => {
                        self.tray = None;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                    crate::tray::Command::StopAll => {
                        if let Some(api) = &self.api {
                            let answer = api.call("POST", "/api/shutdown", None);
                            let _ = answer.recv_timeout(Duration::from_secs(2));
                        }
                        self.tray = None;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                    crate::tray::Command::Mode(mode) => {
                        tray.reset();
                        self.use_mode(mode, "");
                        if self.ask.is_some() {
                            show_window(ctx);
                        }
                    }
                }
            }
            tray.sync(self.api.is_some(), self.asleep, self.connections.value.as_deref());
            if ctx.input(|i| i.viewport().close_requested()) && !self.prefs.close_quits {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if self.prefs.close_explained {
                    put_away(ctx);
                } else {
                    self.explain_close = true;
                }
            }
            self.tray = Some(tray);
        }
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Only an open window gets here: it is use, and wakes a server that went to sleep.
        if std::mem::take(&mut self.asleep) && self.api.is_none() {
            self.restart_server();
        }
        if let Some(api) = &self.api
            && self.touched.is_none_or(|t| t.elapsed() >= TOUCH)
        {
            self.touched = Some(Instant::now());
            drop(api.call("GET", "/health?touch=1", None));
        }
        ctx.request_repaint_after(TOUCH);
        if let Some(api) = self.api.clone() {
            self.overview.keep_usage(&api, &ctx);
        }
        if let Some(left) = self.hide_in {
            // The window is always shown with its first frame.
            self.hide_in = left.checked_sub(1);
            if left == 0 {
                #[cfg(any(windows, target_os = "macos"))]
                if self.tray.is_some() {
                    put_away(&ctx);
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            ctx.request_repaint();
        }
        self.handle_shortcuts(&ctx);
        let p = palette(ui);
        let side = Frame::new()
            .fill(p.panel)
            .stroke(Stroke::new(1.0, p.line))
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 16,
                bottom: 14,
            });
        Panel::left("side")
            .exact_size(236.0)
            .resizable(false)
            .frame(side)
            .show(ui, |ui| self.sidebar(ui));

        if self.api.is_some() {
            let top = Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.line))
                .inner_margin(Margin::symmetric(24, 8));
            Panel::top("command_bar")
                .resizable(false)
                .frame(top)
                .show(ui, |ui| self.top_command_bar(ui));
        }

        if self.detail.is_some() && self.api.is_some() {
            let use_bottom = matches!(self.page, Page::Log | Page::History) && self.log_split_bottom;
            let frame = Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.line))
                .inner_margin(Margin::same(16));
            if use_bottom {
                Panel::bottom("detail_bottom")
                    .default_size(255.0)
                    .size_range(180.0..=420.0)
                    .frame(frame)
                    .show(ui, |ui| self.detail_panel(ui, true));
            } else {
                Panel::right("detail_right")
                    .default_size(385.0)
                    .size_range(320.0..=560.0)
                    .frame(frame)
                    .show(ui, |ui| self.detail_panel(ui, false));
            }
        }

        let frame = Frame::new().fill(p.bg).inner_margin(Margin {
            left: 24,
            right: 24,
            top: 18,
            bottom: 16,
        });
        egui::CentralPanel::no_frame().frame(frame).show(ui, |ui| self.body(ui));
        self.questions(&ctx);
        #[cfg(any(windows, target_os = "macos"))]
        self.closing(&ctx);
        if self.running() > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

pub fn elapsed(row: &Value) -> f64 {
    match row["status"].as_i64() {
        Some(0) => (hydra_core::db::now_ms() - row["started"].as_i64().unwrap_or(0)).max(0) as f64,
        _ => num(row, "latency"),
    }
}
pub fn time(row: &Value) -> String {
    clock(row["started"].as_i64().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_program_alone_counts_as_connected() {
        let c =
            |code: bool, desktop: bool| json!({ "connected": code, "desktop": desktop, "mode": "local", "port": 1 });
        let names = |c: &Value| stops(c).into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(names(&c(false, true)), ["Claude Desktop", "tg-hydra", "Kiro"]);
        assert_eq!(names(&c(true, false)), ["Claude Code", "tg-hydra", "Kiro"]);
        assert_eq!(names(&c(true, true)), ["Claude", "tg-hydra", "Kiro"]);
        assert_eq!(names(&c(false, false)), ["Claude Code", "Anthropic"]);
        assert!(in_use(&c(false, true)) && !in_use(&c(false, false)));
    }
}
