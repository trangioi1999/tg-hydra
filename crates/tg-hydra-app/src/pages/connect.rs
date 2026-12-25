use crate::api::{Api, Load};
use crate::app::{Ask, Hydra, stops};
use crate::format::{moment, num, number, text};
use crate::theme::{medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, cell, dialog, heading, icon_button, input, muted, notice, path, scroll, segments, status,
    switch, title,
};
use eframe::egui::{
    self, Align, ComboBox, CornerRadius, CursorIcon, Layout, RichText, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    vec2,
};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default)]
pub struct Connect {
    testing: HashSet<String>,
    form: Option<Form>,
    desktop: Load,
}
#[derive(Default)]
struct Form {
    gateway: bool,
    id: String,
    name: String,
    url: String,
    username: String,
    no_proxy: String,
    /// None: keep the saved one.
    secret: Option<String>,
    has_secret: bool,
    api_key_header: bool,
    proxy: String,
    map: [String; 4],
    models: Vec<String>,
    paste: bool,
    env: String,
    error: Option<String>,
    saving: bool,
}
impl Form {
    fn new(gateway: bool, e: &Value) -> Form {
        let s = |k: &str| text(e, k).to_owned();
        let map = ["default", "opus", "sonnet", "haiku"].map(|k| text(&e["map"], k).to_owned());
        let list = e["models"].as_array().into_iter().flatten();
        Form {
            gateway,
            id: s("id"),
            name: s("name"),
            url: s("url"),
            username: s("username"),
            no_proxy: s("noProxy"),
            has_secret: e["hasPassword"] == true || e["hasToken"] == true,
            api_key_header: e["apiKeyHeader"] == true,
            proxy: s("proxy"),
            map,
            models: list.filter_map(|m| m.as_str().map(str::to_owned)).collect(),
            ..Default::default()
        }
    }
    fn body(&self) -> Value {
        if self.gateway && self.paste {
            return json!({ "entry": { "id": self.id, "name": self.name, "proxy": self.proxy }, "env": self.env });
        }
        if self.gateway {
            let [default, opus, sonnet, haiku] = &self.map;
            let map = json!({ "default": default, "opus": opus, "sonnet": sonnet, "haiku": haiku });
            let entry = json!({ "id": self.id, "name": self.name, "url": self.url, "apiKeyHeader": self.api_key_header,
                "proxy": self.proxy, "map": map, "models": self.models });
            return json!({ "entry": entry, "token": self.secret });
        }
        let entry = json!({ "id": self.id, "name": self.name, "url": self.url, "username": self.username, "noProxy": self.no_proxy });
        json!({ "entry": entry, "password": self.secret })
    }
}

impl Hydra {
    fn test(&mut self, kind: &'static str, id: &str) {
        let key = format!("{kind}/{id}");
        if !self.connect.testing.insert(key.clone()) {
            return;
        }
        let local = kind == "local" || id == "system";
        self.run(
            "POST",
            "/api/connections/test",
            Some(json!({ "kind": kind, "id": id })),
            move |app, r| {
                app.connect.testing.remove(&key);
                match r {
                    Ok(v) if local => app.say(text(&v, "message"), v["ok"] != true),
                    Ok(_) => app.connections.refresh(),
                    Err(e) => app.say(e, true),
                }
            },
        );
    }

    pub fn page_connect(&mut self, ui: &mut Ui, api: &Api) {
        title(
            ui,
            "Kết nối",
            "Chọn đường yêu cầu của Claude đi ra ngoài. Đổi được giữa chừng, không cần mở lại phiên.",
            |_| {},
        );
        if let Some(e) = self.connections.error.clone() {
            notice(ui, &e, true);
        }
        let Some(c) = self.connections.value.clone() else {
            return;
        };
        scroll().show(ui, |ui| {
            let off = c["connected"] != true;
            card(ui, |ui| {
                path(ui, &stops(&c), off, self.running() > 0);
                ui.add_space(10.0);
                self.modes(ui, &c, off);
            });
            ui.add_space(12.0);
            self.entries(ui, &c, false);
            ui.add_space(12.0);
            self.entries(ui, &c, true);
            ui.add_space(12.0);
            self.desktop(ui, api);
            ui.add_space(12.0);
            card(ui, |ui| {
                heading(ui, "Nối công cụ khác");
                muted(
                    ui,
                    "Công cụ nào dùng được địa chỉ Anthropic hoặc OpenAI tuỳ chỉnh đều đi qua đây được.",
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new(api.config.base_url()).font(mono(12.5)));
                    if button(ui, "Chép địa chỉ", Look::Normal).clicked() {
                        ui.ctx().copy_text(api.config.base_url());
                        self.say("Đã chép địa chỉ.", false);
                    }
                    if button(ui, "Chép khoá", Look::Normal)
                        .on_hover_text("Khoá chỉ dùng trên máy này, không phải API key của Kiro")
                        .clicked()
                    {
                        ui.ctx().copy_text(api.config.key.clone());
                        self.say("Đã chép khoá. Khoá này chỉ dùng được trên máy này.", false);
                    }
                });
            });
        });
        let ctx = ui.ctx().clone();
        self.entry_form(&ctx, &c);
    }

    fn desktop(&mut self, ui: &mut Ui, api: &Api) {
        let d = self.connect.desktop.show(api, "/api/desktop");
        let p = palette(ui);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, "Claude Desktop");
                let Some(d) = &d else { return };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if d["connected"] == true {
                        if button(ui, "Gỡ", Look::Danger).clicked() {
                            self.ask_desktop(false);
                        }
                        status(ui, p.good, "Đã nối");
                    } else {
                        if d["installed"] == true {
                            if button(ui, "Nối", Look::Primary).clicked() {
                                self.ask_desktop(true);
                            }
                        } else if button(ui, "Kiểm tra lại", Look::Normal).clicked() {
                            self.connect.desktop.refresh();
                        }
                    }
                });
            });
            muted(
                ui,
                match &d {
                    Some(d) if d["connected"] == true => {
                        "App đi theo Local, Proxy hoặc Gateway chọn ở trên. Đổi giữa chừng không cần mở lại app."
                    }
                    Some(d) if d["installed"] != true => {
                        "Chưa thấy Claude Desktop trên máy này. Cài rồi mở app một lần, sau đó kiểm tra lại."
                    }
                    _ => "Cho Cowork và Code trong app Claude Desktop dùng chung server và tài khoản Kiro này.",
                },
            );
            if let Some(e) = &self.connect.desktop.error {
                notice(ui, e, true);
            }
        });
    }
    fn ask_desktop(&mut self, on: bool) {
        let after = "Thoát hẳn Claude Desktop (cả biểu tượng ở khay) rồi mở lại để áp dụng.";
        let what = if on {
            "Thêm một cấu hình TG Hydra vào Claude Desktop và chọn nó. App sẽ chuyển sang chế độ dùng server riêng, không dùng tài khoản Claude của bạn cho tới khi gỡ."
        } else {
            "Xoá cấu hình TG Hydra khỏi Claude Desktop và trả lại lựa chọn trước đó."
        };
        self.ask = Some(Ask {
            title: if on {
                "Nối Claude Desktop?"
            } else {
                "Gỡ khỏi Claude Desktop?"
            }
            .into(),
            text: format!("{what} {after}"),
            yes: if on { "Nối" } else { "Gỡ" },
            danger: !on,
            then: Box::new(move |app| {
                app.run("PUT", "/api/desktop", Some(json!({ "on": on })), move |app, r| {
                    app.connect.desktop.refresh();
                    match r {
                        Ok(_) => app.say(after, false),
                        Err(e) => app.say(e, true),
                    }
                });
            }),
        });
    }

    fn modes(&mut self, ui: &mut Ui, c: &Value, off: bool) {
        let p = palette(ui);
        let now = if off { "off" } else { text(c, "mode") };
        let first = |list: &str, key: &str| {
            let saved = text(c, key).to_owned();
            let any = c[list]
                .as_array()
                .and_then(|l| l.first())
                .map(|e| text(e, "id").to_owned());
            if saved.is_empty() { any } else { Some(saved) }
        };
        let system = !text(c, "systemProxy").is_empty();
        let proxy = first("proxies", "proxy").or(system.then(|| "system".to_owned()));
        let options = [
            ("local", "Local", "Từ máy này thẳng tới Kiro", Some(String::new())),
            ("proxy", "Proxy", "Tới Kiro qua một proxy", proxy),
            (
                "gateway",
                "Gateway",
                "Chuyển cho một gateway khác",
                first("gateways", "gateway"),
            ),
            ("off", "Không đi", "Claude chạy như khi chưa cài", Some(String::new())),
        ];
        let gap = 10.0;
        // Two by two when there is little room.
        let per_row = if ui.available_width() < 640.0 { 2 } else { 4 };
        let width = (ui.available_width() - gap * (per_row - 1) as f32) / per_row as f32;
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for (mode, name, note, id) in options {
                let on = mode == now;
                let (rect, r) = ui.allocate_exact_size(vec2(width - 0.5, 62.0), Sense::click());
                r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
                let line = if on || r.has_focus() {
                    Stroke::new(1.5, p.accent)
                } else {
                    Stroke::new(1.0, p.line)
                };
                let fill = if on {
                    p.accent_soft
                } else if r.hovered() {
                    p.fill
                } else {
                    p.surface
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(10), fill, line, StrokeKind::Inside);
                let ring = rect.left_top() + vec2(19.0, 21.0);
                ui.painter()
                    .circle_stroke(ring, 6.5, Stroke::new(1.5, if on { p.accent } else { p.faint }));
                if on {
                    ui.painter().circle_filled(ring, 3.5, p.accent);
                }
                let note = if id.is_none() {
                    "Chưa có, bấm để thêm"
                } else {
                    note
                };
                cell(
                    ui.painter(),
                    rect.left() + 34.0,
                    rect.top() + 21.0,
                    width - 42.0,
                    name,
                    medium(13.5),
                    p.ink,
                    false,
                );
                cell(
                    ui.painter(),
                    rect.left() + 34.0,
                    rect.top() + 42.0,
                    width - 42.0,
                    note,
                    regular(11.5),
                    p.muted,
                    false,
                );
                if r.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                    pick = Some((mode, id));
                }
            }
        });
        match pick {
            Some((mode, Some(id))) => self.use_mode(mode, &id),
            Some((mode, None)) => self.connect.form = Some(Form::new(mode == "gateway", &Value::Null)),
            None => {}
        }
        if now == "local" {
            ui.add_space(6.0);
            let testing = self.connect.testing.contains("local/");
            if testing {
                muted(ui, "Đang kiểm tra…");
            } else if button(ui, "Kiểm tra đường tới Kiro", Look::Normal).clicked() {
                self.test("local", "");
            }
        }
    }

    fn entries(&mut self, ui: &mut Ui, c: &Value, gateway: bool) {
        let (list, kind, key) = if gateway {
            ("gateways", "gateway", "gateway")
        } else {
            ("proxies", "proxy", "proxy")
        };
        let mut items: Vec<Value> = c[list].as_array().cloned().unwrap_or_default();
        let system = text(c, "systemProxy");
        if !gateway && !system.is_empty() {
            items.insert(
                0,
                json!({ "id": "system", "name": "Proxy của hệ điều hành", "url": system }),
            );
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, if gateway { "Gateway" } else { "Proxy" });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(
                        ui,
                        Some(Icon::Plus),
                        if gateway { "Thêm gateway" } else { "Thêm proxy" },
                        Look::Normal,
                    )
                    .clicked()
                    {
                        self.connect.form = Some(Form::new(gateway, &Value::Null));
                    }
                });
            });
            if items.is_empty() {
                muted(
                    ui,
                    if gateway {
                        "tg-gateway, LiteLLM hay địa chỉ nào tương thích Anthropic đều dùng được."
                    } else {
                        "Dành cho máy ở sau tường lửa. Nhận http, https, socks5 và socks5h."
                    },
                );
            }
            for e in &items {
                let p = palette(ui);
                let id = text(e, "id");
                let used = c["connected"] == true && c["mode"] == kind && c[key] == id;
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 330.0).max(180.0));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(text(e, "name")).font(medium(13.5))).truncate());
                        ui.add(
                            egui::Label::new(RichText::new(text(e, "url")).font(mono(11.5)).color(p.muted)).truncate(),
                        );
                        self.result(ui, e, &format!("{kind}/{id}"));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if id != "system" {
                            if button(ui, "Xoá", Look::Danger).clicked() {
                                self.ask_delete(kind, list, e, used);
                            }
                            if button(ui, "Sửa", Look::Normal).clicked() {
                                self.connect.form = Some(Form::new(gateway, e));
                            }
                        }
                        if button(ui, "Kiểm tra", Look::Normal).clicked() {
                            self.test(kind, id);
                        }
                        if used {
                            status(ui, p.accent, "Đang dùng");
                        } else if button(ui, "Dùng", Look::Primary).clicked() {
                            self.use_mode(kind, id);
                        }
                    });
                });
            }
        });
    }
    fn result(&self, ui: &mut Ui, e: &Value, key: &str) {
        let p = palette(ui);
        let t = &e["tested"];
        if self.connect.testing.contains(key) {
            status(ui, p.accent, "Đang kiểm tra…");
        } else if t["ok"] == true {
            let note = format!("{} · lúc {}", text(t, "message"), moment(t["at"].as_i64().unwrap_or(0)));
            status(ui, p.good, &format!("Sẵn sàng · {} ms", number(num(t, "ms"), 0))).on_hover_text(note);
        } else if t.is_object() {
            status(ui, p.bad, "Lỗi");
            ui.label(RichText::new(text(t, "message")).font(regular(12.0)).color(p.bad));
        } else {
            status(ui, p.faint, "Chưa kiểm tra");
        }
    }
    fn ask_delete(&mut self, kind: &'static str, list: &'static str, e: &Value, used: bool) {
        let id = text(e, "id").to_owned();
        let name = text(e, "name");
        self.ask = Some(Ask {
            title: format!("Xoá {name}?"),
            text: if used {
                format!("Đang dùng {kind} này. Xoá xong, yêu cầu tiếp theo sẽ đi thẳng tới Kiro.")
            } else {
                "Mật khẩu hoặc token đã lưu cũng bị xoá.".into()
            },
            yes: "Xoá",
            danger: true,
            then: Box::new(move |app| {
                app.run("DELETE", &format!("/api/connections/{list}/{id}"), None, |app, r| {
                    if let Err(e) = r {
                        app.say(e, true);
                    }
                    app.connections.refresh();
                });
            }),
        });
    }

    fn entry_form(&mut self, ctx: &egui::Context, c: &Value) {
        let Some(mut f) = self.connect.form.take() else { return };
        let mut save = false;
        let mut close = false;
        let modal = dialog(ctx, "entry", 460.0, |ui| {
            let what = if f.gateway { "gateway" } else { "proxy" };
            ui.label(
                RichText::new(format!("{} {what}", if f.id.is_empty() { "Thêm" } else { "Sửa" })).font(semibold(16.0)),
            );
            ui.add_space(6.0);
            let field = |ui: &mut Ui, label: &str, text: &mut String, hint: &str, secret: bool| {
                ui.label(RichText::new(label).font(medium(12.5)));
                let r = input(ui, text, hint, 460.0, secret);
                ui.add_space(4.0);
                r
            };
            field(
                ui,
                "Tên",
                &mut f.name,
                if f.gateway {
                    "tg-gateway của tôi"
                } else {
                    "Proxy văn phòng"
                },
                false,
            );
            if f.gateway {
                segments(ui, &mut f.paste, &[(false, "Điền từng ô"), (true, "Dán JSON")]);
                ui.add_space(6.0);
            }
            if f.gateway && f.paste {
                muted(ui, "Dán khối \"env\" giống trong settings.json của Claude Code.");
                let hint = "{\n  \"ANTHROPIC_BASE_URL\": \"https://…\",\n  \"ANTHROPIC_AUTH_TOKEN\": \"…\"\n}";
                let edit = egui::TextEdit::multiline(&mut f.env)
                    .hint_text(hint)
                    .font(mono(12.0))
                    .desired_rows(7)
                    .desired_width(440.0);
                ui.add(edit);
            } else {
                let hint = if f.gateway {
                    "https://gateway.cua-ban.vn"
                } else {
                    "http://proxy.congty.vn:3128 hoặc socks5://…"
                };
                field(ui, "Địa chỉ", &mut f.url, hint, false);
                if !f.gateway {
                    field(
                        ui,
                        "Tài khoản",
                        &mut f.username,
                        "Bỏ trống nếu proxy không cần đăng nhập",
                        false,
                    );
                }
                let mut secret = f.secret.clone().unwrap_or_default();
                let hint = if f.has_secret {
                    "Đã lưu. Gõ để thay"
                } else {
                    "Lưu trong Keychain của máy"
                };
                if field(
                    ui,
                    if f.gateway { "Token" } else { "Mật khẩu" },
                    &mut secret,
                    hint,
                    true,
                )
                .changed()
                {
                    f.secret = Some(secret).filter(|s| !s.is_empty());
                }
                if f.gateway {
                    let label = "Gửi token bằng header x-api-key";
                    ui.horizontal(|ui| {
                        switch(ui, &mut f.api_key_header, label);
                        ui.label(label);
                    });
                } else {
                    field(
                        ui,
                        "Không qua proxy",
                        &mut f.no_proxy,
                        "Tên máy cách nhau bằng dấu phẩy",
                        false,
                    );
                }
            }
            if f.gateway {
                ui.add_space(4.0);
                ui.label(RichText::new("Tới gateway qua proxy").font(medium(12.5)));
                let proxies = c["proxies"].as_array().cloned().unwrap_or_default();
                let mut choices = vec![
                    (String::new(), "Không".to_owned()),
                    ("system".into(), "Proxy của hệ điều hành".into()),
                ];
                choices.extend(
                    proxies
                        .iter()
                        .map(|e| (text(e, "id").to_owned(), text(e, "name").to_owned())),
                );
                let now = choices
                    .iter()
                    .find(|(id, _)| *id == f.proxy)
                    .map_or("Không", |(_, n)| n.as_str())
                    .to_owned();
                ComboBox::from_id_salt("gateway-proxy")
                    .width(260.0)
                    .selected_text(now)
                    .show_ui(ui, |ui| {
                        for (id, name) in &choices {
                            ui.selectable_value(&mut f.proxy, id.clone(), name);
                        }
                    });
                if !f.paste {
                    egui::CollapsingHeader::new("Đổi tên model")
                        .id_salt("map")
                        .show(ui, |ui| {
                            muted(ui, "Khi gateway dùng tên khác. Bỏ trống là giữ tên Claude Code gửi.");
                            for (label, value) in ["Mặc định", "Opus", "Sonnet", "Haiku"].iter().zip(&mut f.map) {
                                ui.horizontal(|ui| {
                                    ui.allocate_ui(vec2(70.0, 28.0), |ui| ui.label(*label));
                                    input(ui, value, "", 230.0, false);
                                    if !f.models.is_empty() {
                                        ComboBox::from_id_salt(("model", *label))
                                            .width(110.0)
                                            .selected_text("Chọn")
                                            .show_ui(ui, |ui| {
                                                for m in &f.models {
                                                    ui.selectable_value(value, m.clone(), m);
                                                }
                                            });
                                    }
                                });
                            }
                        });
                }
            }
            if let Some(e) = &f.error {
                ui.add_space(4.0);
                notice(ui, e, true);
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!f.saving, |ui| {
                    save = button(
                        ui,
                        if f.saving {
                            "Đang lưu…"
                        } else {
                            "Lưu và kiểm tra"
                        },
                        Look::Primary,
                    )
                    .clicked();
                    close = button(ui, "Huỷ", Look::Normal).clicked();
                });
            });
        });
        if save {
            (f.saving, f.error) = (true, None);
            let gateway = f.gateway;
            let path = if gateway {
                "/api/connections/gateways"
            } else {
                "/api/connections/proxies"
            };
            self.run("POST", path, Some(f.body()), move |app, r| match r {
                Ok(v) => {
                    app.connect.form = None;
                    app.connections.refresh();
                    app.test(if gateway { "gateway" } else { "proxy" }, text(&v, "id"));
                }
                Err(e) => {
                    if let Some(f) = &mut app.connect.form {
                        (f.saving, f.error) = (false, Some(e));
                    }
                }
            });
        }
        if !close && !modal.should_close() {
            self.connect.form = Some(f);
        }
    }
}
