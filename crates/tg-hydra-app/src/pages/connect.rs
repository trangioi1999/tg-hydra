use crate::api::{Api, Load};
use crate::app::{Ask, Hydra, in_use, stops};
use crate::format::{moment, num, number, text};
use crate::theme::{medium, mono, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, cell, centered, claude_logo, dialog, heading, icon_button, input, muted, notice,
    paint_icon, path, route_colors, scroll, segments, status, switch, title,
};
use eframe::egui::{
    self, Align, Color32, ComboBox, CornerRadius, CursorIcon, Layout, Rect, RichText, Role, Sense, Stroke, StrokeKind,
    Ui, WidgetInfo, pos2, vec2,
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
    claude_login: bool,
    /// None: keep the saved ones. An empty text removes them.
    headers: Option<String>,
    header_names: String,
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
            claude_login: e["claudeLogin"] == true,
            header_names: {
                let names = e["headers"].as_array().into_iter().flatten();
                names.filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
            },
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
            let entry = json!({ "id": self.id, "name": self.name, "url": self.url, "apiKeyHeader": self.api_key_header, "claudeLogin": self.claude_login,
                "proxy": self.proxy, "map": map, "models": self.models });
            return json!({ "entry": entry, "token": self.secret, "headers": self.headers });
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
            "Connect",
            "Choose how Claude reaches its models. Switch any time.",
            |_| {},
        );
        if let Some(e) = self.connections.error.clone() {
            notice(ui, &e, true);
        }
        let Some(c) = self.connections.value.clone() else {
            return;
        };
        scroll().show(ui, |ui| {
            centered(ui, 1080.0, |ui| {
                let off = !in_use(&c);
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
                self.claude_code(ui, &c);
                ui.add_space(12.0);
                self.desktop(ui, api);
                ui.add_space(12.0);
                card(ui, |ui| {
                    heading(ui, "Other tools");
                    muted(ui, "For any tool that accepts a custom Anthropic or OpenAI URL.");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(api.config.base_url()).font(mono(12.5)));
                        if button(ui, "Copy URL", Look::Normal).clicked() {
                            ui.ctx().copy_text(api.config.base_url());
                            self.say("URL copied.", false);
                        }
                        if button(ui, "Copy key", Look::Normal)
                            .on_hover_text("Works on this computer only. Not your Kiro API key")
                            .clicked()
                        {
                            ui.ctx().copy_text(api.config.key.clone());
                            self.say("Key copied.", false);
                        }
                    });
                });
            });
        });
        let ctx = ui.ctx().clone();
        self.entry_form(&ctx, &c);
    }

    fn claude_code(&mut self, ui: &mut Ui, c: &Value) {
        let p = palette(ui);
        let on = c["connected"] == true;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                claude_logo(ui, 22.0, true);
                heading(ui, "Claude Code");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if on {
                        if button(ui, "Disconnect", Look::Danger).clicked() {
                            self.ask_claude(false);
                        }
                        status(ui, p.good, "Connected");
                    } else if button(ui, "Connect", Look::Primary).clicked() {
                        self.ask_claude(true);
                    }
                });
            });
            muted(
                ui,
                if on {
                    "Follows the mode chosen above."
                } else {
                    "Use this server for claude in a terminal and in VS Code."
                },
            );
        });
    }

    fn desktop(&mut self, ui: &mut Ui, api: &Api) {
        let d = self.connect.desktop.show(api, "/api/desktop");
        let p = palette(ui);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                claude_logo(ui, 22.0, false);
                heading(ui, "Claude Desktop");
                let Some(d) = &d else { return };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if d["connected"] == true {
                        if button(ui, "Disconnect", Look::Danger).clicked() {
                            self.ask_desktop(false);
                        }
                        status(ui, p.good, "Connected");
                    } else if d["installed"] == true {
                        if button(ui, "Connect", Look::Primary).clicked() {
                            self.ask_desktop(true);
                        }
                    } else if button(ui, "Check again", Look::Normal).clicked() {
                        self.connect.desktop.refresh();
                    }
                });
            });
            muted(
                ui,
                match &d {
                    Some(d) if d["connected"] == true => "Follows the mode chosen above.",
                    Some(d) if d["installed"] != true => {
                        "Not found. Install Claude Desktop, open it once, then check again."
                    }
                    _ => "Use this server for Cowork and Code in Claude Desktop.",
                },
            );
            if let Some(e) = &self.connect.desktop.error {
                notice(ui, e, true);
            }
        });
    }
    pub fn ask_desktop(&mut self, on: bool) {
        let after = "Quit and reopen Claude Desktop to apply.";
        let what = if on {
            "Claude Desktop will use this server instead of your Claude account."
        } else {
            "Claude Desktop goes back to its previous setup."
        };
        self.ask = Some(Ask {
            title: if on {
                "Connect Claude Desktop?"
            } else {
                "Disconnect Claude Desktop?"
            }
            .into(),
            text: format!("{what} {after}"),
            yes: if on { "Connect" } else { "Disconnect" },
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
            (
                "local",
                "Local",
                "Straight to Kiro. Lowest latency.",
                Icon::Bolt,
                Some(String::new()),
            ),
            (
                "proxy",
                "Proxy",
                "To Kiro through an HTTP or SOCKS5 proxy.",
                Icon::Shield,
                proxy,
            ),
            (
                "gateway",
                "Gateway",
                "To tg-gateway, LiteLLM or a compatible endpoint.",
                Icon::Globe,
                first("gateways", "gateway"),
            ),
            (
                "off",
                crate::app::OFF,
                "Claude uses Anthropic, without Kiro.",
                Icon::Power,
                Some(String::new()),
            ),
        ];
        // Spacious 2x2 grid so descriptions are never clipped.
        let gap = 10.0;
        let width = (ui.available_width() - gap) / 2.0;
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for (mode, name, note, icon, id) in options {
                let on = mode == now;
                let (soft, color) = route_colors(p, mode);
                let (rect, r) = ui.allocate_exact_size(vec2(width - 0.5, 68.0), Sense::click());
                r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
                let line = if on || r.has_focus() {
                    Stroke::new(1.5, color)
                } else {
                    Stroke::new(1.0, p.line)
                };
                let fill = if on {
                    soft
                } else if r.hovered() {
                    p.fill
                } else {
                    p.surface
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(11), fill, line, StrokeKind::Inside);
                // Colored icon badge on the left
                let badge = Rect::from_min_size(pos2(rect.left() + 12.0, rect.center().y - 16.0), vec2(32.0, 32.0));
                ui.painter()
                    .rect_filled(badge, CornerRadius::same(9), if on { color } else { soft });
                paint_icon(
                    ui.painter(),
                    icon,
                    badge.center(),
                    16.0,
                    if on { Color32::WHITE } else { color },
                );
                let note = if id.is_none() { "Not set up. Click to add" } else { note };
                cell(
                    ui.painter(),
                    rect.left() + 54.0,
                    rect.top() + 23.0,
                    width - 66.0,
                    name,
                    semibold(13.5),
                    p.ink,
                    false,
                );
                cell(
                    ui.painter(),
                    rect.left() + 54.0,
                    rect.top() + 45.0,
                    width - 66.0,
                    note,
                    regular(11.8),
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
                muted(ui, "Testing…");
            } else if button(ui, "Test Kiro", Look::Normal).clicked() {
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
            items.insert(0, json!({ "id": "system", "name": "System proxy", "url": system }));
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, if gateway { "Gateway" } else { "Proxy" });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(
                        ui,
                        Some(Icon::Plus),
                        if gateway { "Add gateway" } else { "Add proxy" },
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
                        "Any Anthropic-compatible URL works."
                    } else {
                        "Supports http, https, socks5 and socks5h."
                    },
                );
            }
            for e in &items {
                let p = palette(ui);
                let id = text(e, "id");
                let used = in_use(c) && c["mode"] == kind && c[key] == id;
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
                            if button(ui, "Delete", Look::Danger).clicked() {
                                self.ask_delete(kind, list, e, used);
                            }
                            if button(ui, "Edit", Look::Normal).clicked() {
                                self.connect.form = Some(Form::new(gateway, e));
                            }
                        }
                        if button(ui, "Test", Look::Normal).clicked() {
                            self.test(kind, id);
                        }
                        if used {
                            status(ui, p.accent, "In use");
                        } else if button(ui, "Use", Look::Primary).clicked() {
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
            status(ui, p.accent, "Testing…");
        } else if t["ok"] == true {
            let note = format!("{} · at {}", text(t, "message"), moment(t["at"].as_i64().unwrap_or(0)));
            status(ui, p.good, &format!("Ready · {} ms", number(num(t, "ms"), 0))).on_hover_text(note);
        } else if t.is_object() {
            status(ui, p.bad, "Failed");
            ui.label(RichText::new(text(t, "message")).font(regular(12.0)).color(p.bad));
        } else {
            status(ui, p.faint, "Not tested");
        }
    }
    fn ask_delete(&mut self, kind: &'static str, list: &'static str, e: &Value, used: bool) {
        let id = text(e, "id").to_owned();
        let name = text(e, "name");
        self.ask = Some(Ask {
            title: format!("Delete {name}?"),
            text: if used {
                format!("This {kind} is in use. The next request will go straight to Kiro.")
            } else {
                "Its saved password or token is deleted too.".into()
            },
            yes: "Delete",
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
                RichText::new(format!("{} {what}", if f.id.is_empty() { "Add" } else { "Edit" })).font(semibold(16.0)),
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
                "Name",
                &mut f.name,
                if f.gateway { "My gateway" } else { "Office proxy" },
                false,
            );
            if f.gateway {
                segments(ui, &mut f.paste, &[(false, "Form"), (true, "Paste JSON")]);
                ui.add_space(6.0);
            }
            if f.gateway && f.paste {
                muted(ui, "Paste the \"env\" block from Claude Code's settings.json.");
                let hint = "{\n  \"ANTHROPIC_BASE_URL\": \"https://…\",\n  \"ANTHROPIC_AUTH_TOKEN\": \"…\"\n}";
                let edit = egui::TextEdit::multiline(&mut f.env)
                    .hint_text(hint)
                    .font(mono(12.0))
                    .desired_rows(7)
                    .desired_width(440.0);
                ui.add(edit);
            } else {
                let hint = if f.gateway {
                    "https://gateway.example.com"
                } else {
                    "http://proxy.company.com:3128 or socks5://…"
                };
                field(ui, "URL", &mut f.url, hint, false);
                if !f.gateway {
                    field(ui, "Username", &mut f.username, "Optional", false);
                }
                if f.gateway {
                    let label = "Use my Claude login";
                    ui.horizontal(|ui| {
                        switch(ui, &mut f.claude_login, label);
                        ui.label(label);
                    });
                    if f.claude_login {
                        muted(
                            ui,
                            "Claude Code's sign-in is passed on, never saved. Not for Claude Desktop.",
                        );
                    }
                    ui.add_space(4.0);
                }
                let login = f.gateway && f.claude_login;
                let mut secret = f.secret.clone().unwrap_or_default();
                let hint = if f.has_secret {
                    "Saved. Type to replace"
                } else {
                    "Stored in the system keychain"
                };
                let label = if f.gateway { "Token" } else { "Password" };
                if !login && field(ui, label, &mut secret, hint, true).changed() {
                    f.secret = Some(secret).filter(|s| !s.is_empty());
                }
                if f.gateway {
                    if !login {
                        let label = "Send the token as x-api-key";
                        ui.horizontal(|ui| {
                            switch(ui, &mut f.api_key_header, label);
                            ui.label(label);
                        });
                        ui.add_space(4.0);
                    }
                    extra_headers(ui, &mut f);
                } else {
                    field(
                        ui,
                        "Bypass proxy for",
                        &mut f.no_proxy,
                        "Hosts, separated by commas",
                        false,
                    );
                }
            }
            if f.gateway {
                ui.add_space(4.0);
                ui.label(RichText::new("Proxy for this gateway").font(medium(12.5)));
                let proxies = c["proxies"].as_array().cloned().unwrap_or_default();
                let mut choices = vec![
                    (String::new(), "None".to_owned()),
                    ("system".into(), "System proxy".into()),
                ];
                choices.extend(
                    proxies
                        .iter()
                        .map(|e| (text(e, "id").to_owned(), text(e, "name").to_owned())),
                );
                let now = choices
                    .iter()
                    .find(|(id, _)| *id == f.proxy)
                    .map_or("None", |(_, n)| n.as_str())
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
                    egui::CollapsingHeader::new("Model names")
                        .id_salt("map")
                        .show(ui, |ui| {
                            muted(ui, "Only if the gateway uses different names.");
                            for (label, value) in ["Default", "Opus", "Sonnet", "Haiku"].iter().zip(&mut f.map) {
                                ui.horizontal(|ui| {
                                    ui.allocate_ui(vec2(70.0, 28.0), |ui| ui.label(*label));
                                    input(ui, value, "", 230.0, false);
                                    if !f.models.is_empty() {
                                        ComboBox::from_id_salt(("model", *label))
                                            .width(110.0)
                                            .selected_text("Choose")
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
                    save = button(ui, if f.saving { "Saving…" } else { "Save and test" }, Look::Primary).clicked();
                    close = button(ui, "Cancel", Look::Normal).clicked();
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
                    if let Some(note) = unused(&v) {
                        app.say(note, false);
                    }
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

/// Headers some gateways want besides the token, as in `ANTHROPIC_CUSTOM_HEADERS`.
fn extra_headers(ui: &mut Ui, f: &mut Form) {
    ui.label(RichText::new("Extra headers").font(medium(12.5)));
    let saved = !f.header_names.is_empty() && f.headers.is_none();
    if saved {
        ui.horizontal(|ui| {
            muted(ui, format!("Saved: {}. Type to replace.", f.header_names));
            if button(ui, "Remove", Look::Quiet).clicked() {
                f.headers = Some(String::new());
            }
        });
    }
    let mut lines = f.headers.clone().unwrap_or_default();
    let edit = egui::TextEdit::multiline(&mut lines)
        .hint_text("Name: value, one per line")
        .font(mono(12.0))
        .desired_rows(2)
        .desired_width(440.0);
    if ui.add(edit).changed() {
        // Emptied again, it is as if nothing had been typed.
        f.headers = Some(lines).filter(|l| !l.trim().is_empty());
    }
}
/// Says what of a pasted block the gateway has no use for.
fn unused(saved: &Value) -> Option<String> {
    let list: Vec<&str> = saved["unused"].as_array()?.iter().filter_map(Value::as_str).collect();
    (!list.is_empty()).then(|| format!("Saved. Not used here, only by Claude Code itself: {}.", list.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_keeps_the_saved_headers_until_others_are_typed() {
        let e = json!({ "id": "g", "headers": ["x-proxy-token", "x-b"] });
        let mut f = Form::new(true, &e);
        assert_eq!(
            (f.header_names.as_str(), &f.body()["headers"]),
            ("x-proxy-token, x-b", &Value::Null)
        );
        f.headers = Some(String::new());
        assert_eq!(f.body()["headers"], "");
    }

    #[test]
    fn what_a_pasted_block_has_too_much_is_said() {
        assert_eq!(unused(&json!({ "id": "g", "unused": [] })), None);
        // An older server says nothing about it.
        assert_eq!(unused(&json!({ "id": "g" })), None);
        let note = unused(&json!({ "unused": ["A", "ANTHROPIC_MODEL (opusplan)"] })).unwrap();
        assert!(note.ends_with("A, ANTHROPIC_MODEL (opusplan)."));
    }
}
