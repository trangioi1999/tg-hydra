//! The window: side bar, the open page, the request in detail, questions and messages.
use crate::api::{Answer, Api, Event, Load, watch};
use crate::format::{clock, hint, moment, ms, num, route, step, text};
use crate::pages::{Connect, History, Log, Overview, SettingsPage};
use crate::theme::{medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, cell, dialog, icon_button, logo, muted, notice, paint_icon, status, status_color,
};
use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Frame, Layout, Margin, Panel, RichText, Role, ScrollArea, Sense, Stroke, Ui,
    ViewportCommand, WidgetInfo, vec2,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

const ROWS: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Overview,
    Log,
    History,
    Connect,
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
    pub ask: Option<Ask>,
    message: Option<(String, bool, Instant)>,
    waiting: Vec<(Receiver<Answer>, Then)>,
    #[cfg(any(windows, target_os = "macos"))]
    tray: Option<crate::tray::Tray>,
}

pub fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

impl Hydra {
    pub fn new(dir: PathBuf, ctx: egui::Context) -> Hydra {
        let (events, restart) = watch(dir.clone(), ctx.clone());
        crate::pages::SettingsPage::apply_theme(&dir, &ctx);
        let page = match std::env::var("TG_HYDRA_PAGE").as_deref() {
            Ok("log") => Page::Log,
            Ok("history") => Page::History,
            Ok("connect") => Page::Connect,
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
            ask: None,
            message: None,
            waiting: vec![],
        }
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
        self.message = Some((text.into(), bad, Instant::now()));
    }
    pub fn open(&mut self, id: &str) {
        self.detail = Some(Detail {
            id: id.to_owned(),
            ..Default::default()
        });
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

    /// Changes the way out. Asks first when that edits Claude Code's settings.
    pub fn use_mode(&mut self, mode: &'static str, id: &str) {
        let connected = self.connections.value.as_ref().is_some_and(|c| c["connected"] == true);
        let id = id.to_owned();
        let change = move |app: &mut Hydra| {
            app.run(
                "PUT",
                "/api/connections",
                Some(json!({ "mode": mode, "id": id })),
                move |app, r| match r {
                    Ok(v) => {
                        app.connections.value = Some(Arc::new(v));
                        let done = if mode == "off" {
                            "Đã tắt. Phiên Claude mới sẽ không đi qua tg-hydra."
                        } else {
                            "Đã đổi. Áp dụng từ yêu cầu tiếp theo."
                        };
                        app.say(done, false);
                    }
                    Err(e) => app.say(e, true),
                },
            );
        };
        if connected != (mode == "off") {
            return change(self);
        }
        let file = self
            .connections
            .value
            .as_ref()
            .map(|c| text(c, "claudeSettings").to_owned())
            .unwrap_or_default();
        self.ask = Some(if mode == "off" {
            Ask {
                title: "Tắt tg-hydra cho Claude Code?".into(),
                text: format!(
                    "Trả {file} về như trước khi nối. Phiên Claude đang mở vẫn dùng tg-hydra tới khi bạn mở phiên mới."
                ),
                yes: "Tắt",
                danger: false,
                then: Box::new(change),
            }
        } else {
            Ask {
                title: "Nối Claude Code vào tg-hydra?".into(),
                text: format!(
                    "Sửa {file} để Claude Code gọi server trên máy này và tự bật server khi cần. Bản hiện tại được giữ lại để khôi phục."
                ),
                yes: "Nối",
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
                }
                Event::Ready(api) => {
                    self.rows.clear();
                    self.connections.refresh();
                    (self.api, self.down) = (Some(api), None);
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
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            logo(ui, 28.0);
            ui.label(RichText::new("TG Hydra").font(semibold(16.0)));
        });
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (page, label, icon) in [
            (Page::Overview, "Tổng quan", Icon::Grid),
            (Page::Log, "Log trực tiếp", Icon::Terminal),
            (Page::History, "Lịch sử", Icon::Clock),
            (Page::Connect, "Kết nối", Icon::Plug),
            (Page::Settings, "Cài đặt", Icon::Sliders),
        ] {
            let on = self.page == page;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
            let fill = if on {
                p.surface
            } else if r.hovered() {
                p.fill_strong
            } else {
                egui::Color32::TRANSPARENT
            };
            let line = if r.has_focus() {
                p.accent
            } else if on {
                p.line
            } else {
                egui::Color32::TRANSPARENT
            };
            ui.painter().rect(
                rect,
                CornerRadius::same(9),
                fill,
                Stroke::new(1.0, line),
                egui::StrokeKind::Inside,
            );
            let ink = if on { p.accent } else { p.muted };
            paint_icon(ui.painter(), icon, rect.left_center() + vec2(20.0, 0.0), 18.0, ink);
            let color = if on { p.ink } else { p.muted };
            cell(
                ui.painter(),
                rect.left() + 38.0,
                rect.center().y,
                150.0,
                label,
                medium(13.5),
                color,
                false,
            );
            let running = self.running();
            if page == Page::Log && running > 0 {
                cell(
                    ui.painter(),
                    rect.right() - 46.0,
                    rect.center().y,
                    34.0,
                    &running.to_string(),
                    mono(12.0),
                    p.accent,
                    true,
                );
            }
            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.page = page;
                self.detail = None;
                // The command line may have changed them.
                self.connections.refresh();
                self.history.refresh();
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            muted(ui, format!("Bản {}", env!("CARGO_PKG_VERSION")));
            if let Some(api) = &self.api {
                status(ui, p.good, &format!("Server chạy ở cổng {}", api.config.port));
            } else if self.down.is_some() {
                status(ui, p.bad, "Server đang tắt");
            } else {
                status(ui, p.warn, "Đang bật server…");
            }
            if let Some(c) = self.connections.value.clone() {
                let off = c["connected"] != true;
                let label = if off {
                    "Claude không đi qua đây".into()
                } else {
                    mode_label(&c)
                };
                status(ui, if off { p.faint } else { p.accent }, &label);
            }
        });
    }

    fn body(&mut self, ui: &mut Ui) {
        let Some(api) = self.api.clone() else {
            ui.add_space(ui.available_height() * 0.3);
            ui.vertical_centered(|ui| match self.down.clone() {
                Some(why) => {
                    ui.label(RichText::new("Server đang tắt").font(semibold(18.0)));
                    muted(ui, why);
                    ui.add_space(10.0);
                    if button(ui, "Bật server", Look::Primary).clicked() {
                        let _ = self.restart.send(());
                    }
                }
                None => {
                    ui.spinner();
                    muted(ui, "Đang bật server…");
                }
            });
            return;
        };
        self.connections.show(&api, "/api/connections");
        match self.page {
            Page::Overview => self.page_overview(ui, &api),
            Page::Log => self.page_log(ui),
            Page::History => self.page_history(ui, &api),
            Page::Connect => self.page_connect(ui, &api),
            Page::Settings => self.page_settings(ui, &api),
        }
    }

    fn detail_panel(&mut self, ui: &mut Ui) {
        let Some(mut d) = self.detail.take() else { return };
        let Some(api) = self.api.clone() else { return };
        let p = palette(ui);
        // The live row is newer than what was fetched.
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
            // Only what is new since the last look is sent.
            let total = live["total"].as_u64().unwrap_or(0);
            if total != d.since {
                d.live.push_str(live["text"].as_str().unwrap_or_default());
                d.since = total;
            }
        }
        let finished = answer.as_ref().is_some_and(|v| v["request"]["status"] != 0);
        let every = Duration::from_millis(400);
        if !finished && !d.load.loading() {
            if d.fetched.is_none_or(|t| t.elapsed() >= every) {
                d.path = format!("/api/requests/{}?since={}", d.id, d.since);
                d.load.refresh();
                d.fetched = Some(Instant::now());
            }
            ui.ctx().request_repaint_after(every);
        }
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape)) && self.ask.is_none();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Chi tiết yêu cầu").font(semibold(15.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close |= icon_button(ui, Some(Icon::X), "", Look::Quiet)
                    .on_hover_text("Đóng")
                    .clicked();
                if running && icon_button(ui, Some(Icon::Stop), "Dừng", Look::Danger).clicked() {
                    self.stop_request(&d.id);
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
                        0 => "Đang chạy".to_owned(),
                        499 => "Đã ngắt".to_owned(),
                        s if s >= 400 => format!("Lỗi {s}"),
                        _ => "Thành công".to_owned(),
                    };
                    status(ui, status_color(p, state), &word);
                    if state >= 400 {
                        let code = text(&r, "error_code");
                        let mut message = format!("{}\n{code}", text(&r, "error_message"));
                        if let Some(h) = hint(code) {
                            message = format!("{}\n{h}\n{code}", text(&r, "error_message"));
                        }
                        notice(ui, message.trim(), true);
                    }
                    ui.add_space(4.0);
                    let credit = r["reported_credits"].as_f64();
                    let facts = [
                        ("Lúc", moment(r["started"].as_i64().unwrap_or(0))),
                        ("Đường đi", route(&r)),
                        ("Model", text(&r, "model").to_owned()),
                        ("Nguồn", crate::format::agent(text(&r, "agent")).to_owned()),
                        (
                            "Token",
                            format!(
                                "{} vào · {} ra",
                                crate::format::number(num(&r, "input_tokens"), 0),
                                crate::format::number(num(&r, "output_tokens"), 0)
                            ),
                        ),
                        ("Credit", credit.map_or("—".into(), |c| crate::format::number(c, 3))),
                        ("Phản hồi đầu tiên", r["ttfb"].as_f64().map_or("—".into(), ms)),
                        (
                            "Tổng thời gian",
                            r["latency"].as_f64().filter(|_| state != 0).map_or("—".into(), ms),
                        ),
                    ];
                    let account = r["account"].as_str().map(|a| ("Tài khoản", a.to_owned()));
                    for (name, value) in facts.into_iter().chain(account) {
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(vec2(120.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_width(120.0);
                                muted(ui, name);
                            });
                            ui.add(
                                egui::Label::new(RichText::new(value).font(medium(13.0)))
                                    .truncate()
                                    .selectable(true),
                            );
                        });
                    }
                    ui.add_space(10.0);
                    ui.label(RichText::new("Các bước").font(semibold(13.5)));
                    for s in v["steps"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["state"] != "pending")
                    {
                        let (name, what) = step(s);
                        let color = match text(s, "state") {
                            "error" => p.bad,
                            "active" => p.accent,
                            "skip" => p.faint,
                            _ => p.good,
                        };
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                            let painter = ui.painter();
                            painter.circle_filled(rect.left_top() + vec2(5.0, 11.0), 3.5, color);
                            let width = rect.width() - 90.0;
                            cell(
                                painter,
                                rect.left() + 18.0,
                                rect.top() + 11.0,
                                width,
                                name,
                                medium(13.0),
                                p.ink,
                                false,
                            );
                            cell(
                                painter,
                                rect.left() + 18.0,
                                rect.top() + 27.0,
                                rect.width() - 18.0,
                                &what,
                                regular(12.0),
                                p.muted,
                                false,
                            );
                            let time = match text(s, "state") {
                                "skip" => "bỏ qua".into(),
                                _ => s["dur"].as_f64().filter(|d| *d > 0.0).map_or(String::new(), ms),
                            };
                            cell(
                                painter,
                                rect.right() - 70.0,
                                rect.top() + 11.0,
                                70.0,
                                &time,
                                mono(11.5),
                                p.muted,
                                true,
                            );
                        });
                    }
                    let payload = &v["payload"];
                    let blocks = [
                        ("Câu trả lời đang chạy", d.live.as_str()),
                        ("Nội dung gửi đi", text(payload, "request")),
                        ("Nội dung nhận về", text(payload, "response")),
                    ];
                    for (name, body) in blocks.into_iter().filter(|(_, b)| !b.is_empty()) {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(if name.starts_with("Câu") && !running {
                                "Câu trả lời"
                            } else {
                                name
                            })
                            .font(semibold(13.5)),
                        );
                        Frame::new()
                            .fill(p.fill)
                            .corner_radius(8)
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ScrollArea::vertical()
                                    .id_salt(name)
                                    .max_height(260.0)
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
                    ui.add_space(10.0);
                    muted(ui, format!("Mã {}", d.id));
                });
        } else if d.load.error.is_none() {
            ui.spinner();
        }
        // Another request may have been opened meanwhile.
        if !close && self.detail.is_none() {
            self.detail = Some(d);
        }
    }

    fn questions(&mut self, ctx: &egui::Context) {
        if let Some(ask) = self.ask.take() {
            let mut answer = None;
            let modal = dialog(ctx, "ask", 400.0, |ui| {
                ui.label(RichText::new(&ask.title).font(semibold(16.0)));
                ui.add_space(4.0);
                ui.label(RichText::new(&ask.text).color(palette(ui).muted));
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, ask.yes, if ask.danger { Look::Danger } else { Look::Primary }).clicked() {
                        answer = Some(true);
                    }
                    if button(ui, "Để sau", Look::Normal).clicked() {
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
        if let Some((text, bad, at)) = &self.message {
            let life = Duration::from_secs(if *bad { 9 } else { 4 });
            let Some(left) = life.checked_sub(at.elapsed()) else {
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
                    let line = if *bad { p.bad } else { p.line };
                    let frame = Frame::popup(ui.style())
                        .stroke(Stroke::new(1.0, line))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(16, 12));
                    let r = frame.show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.label(RichText::new(text).color(if *bad { p.bad } else { p.ink }));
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
pub fn mode_label(c: &Value) -> String {
    match (text(c, "mode"), chosen(c)) {
        ("proxy", Some(e)) => format!("Qua proxy {}", text(e, "name")),
        ("proxy", None) => "Qua proxy hệ thống".into(),
        ("gateway", Some(e)) => format!("Qua gateway {}", text(e, "name")),
        _ => "Thẳng tới Kiro".into(),
    }
}
/// The stops between Claude Code and the model, for the path drawing.
pub fn stops(c: &Value) -> Vec<(String, String)> {
    let host = |url: &str| url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_owned();
    let mut out = vec![("Claude Code".into(), "máy này".to_owned())];
    if c["connected"] != true {
        out.push(("Anthropic".into(), "như khi chưa cài tg-hydra".into()));
        return out;
    }
    out.push(("tg-hydra".into(), format!("127.0.0.1:{}", c["port"])));
    let proxy = |id: &str| match id {
        "system" => Some(("Proxy hệ thống".to_owned(), text(c, "systemProxy").to_owned())),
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
    out.push(("Kiro".into(), "tài khoản của bạn".into()));
    out
}

impl eframe::App for Hydra {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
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
                    crate::tray::Command::Mode(mode) => {
                        tray.reset();
                        // An empty id keeps the proxy or gateway used last.
                        self.use_mode(mode, "");
                        if self.ask.is_some() {
                            show_window(ctx);
                        }
                    }
                }
            }
            tray.sync(self.api.is_some(), self.connections.value.as_deref());
            // Closing the window leaves the tray icon; "Thoát" there ends the app.
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                // On macOS a hidden window could not be reopened from the Dock.
                let away = if cfg!(target_os = "macos") {
                    ViewportCommand::Minimized(true)
                } else {
                    ViewportCommand::Visible(false)
                };
                ctx.send_viewport_cmd(away);
            }
            self.tray = Some(tray);
        }
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let p = palette(ui);
        let side = Frame::new().fill(p.panel).inner_margin(Margin {
            left: 14,
            right: 14,
            top: 18,
            bottom: 14,
        });
        Panel::left("side")
            .exact_size(214.0)
            .resizable(false)
            .frame(side)
            .show(ui, |ui| self.sidebar(ui));
        if self.detail.is_some() && self.api.is_some() {
            let frame = Frame::new().fill(p.surface).inner_margin(Margin::same(16));
            Panel::right("detail")
                .default_size(380.0)
                .size_range(320.0..=560.0)
                .frame(frame)
                .show(ui, |ui| self.detail_panel(ui));
        }
        let frame = Frame::new().fill(p.bg).inner_margin(Margin {
            left: 24,
            right: 24,
            top: 20,
            bottom: 16,
        });
        egui::CentralPanel::no_frame().frame(frame).show(ui, |ui| self.body(ui));
        let ctx = ui.ctx().clone();
        self.questions(&ctx);
        if self.running() > 0 {
            // Running times count up.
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
