//! The Kiro accounts on the settings page, first choice first.
use crate::api::Api;
use crate::app::{Ask, Hydra};
use crate::format::{short_clock, text};
use crate::theme::{medium, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, dialog, heading, icon_button, input, muted, notice, segments, status, switch,
};
use eframe::egui::{self, Align, Layout, RichText, Ui};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Form {
    /// The account as the server has it; empty for a new one.
    entry: Value,
    kind: &'static str,
    name: String,
    key: String,
    error: Option<String>,
    saving: bool,
}
impl Form {
    fn new(entry: &Value) -> Form {
        let kinds = ["apiKey", "ide", "cli"];
        Form {
            kind: kinds.into_iter().find(|k| entry["kind"] == *k).unwrap_or("apiKey"),
            name: text(entry, "name").to_owned(),
            entry: entry.clone(),
            ..Default::default()
        }
    }
    fn is_new(&self) -> bool {
        self.entry.is_null()
    }
    fn body(&self) -> Value {
        let entry = json!({ "id": text(&self.entry, "id"), "name": self.name, "kind": self.kind, "off": self.entry["off"] == true });
        let key = Some(self.key.trim()).filter(|k| !k.is_empty() && self.kind == "apiKey");
        json!({ "entry": entry, "apiKey": key })
    }
}

#[derive(Debug, PartialEq)]
enum State {
    Off,
    Bad,
    Resting,
    Ready,
}
/// How an account is doing, and why.
fn state(a: &Value) -> (State, String) {
    if a["off"] == true {
        (State::Off, "Đang tắt".into())
    } else if let Some(problem) = a["problem"].as_str() {
        (State::Bad, problem.into())
    } else if let Some(until) = a["restingUntil"].as_i64() {
        let why = text(a, "restReason");
        (State::Resting, format!("Tạm nghỉ tới {}. {why}", short_clock(until)))
    } else {
        (State::Ready, "Sẵn sàng".into())
    }
}
fn kind(a: &Value) -> String {
    match (text(a, "kind"), text(a, "keySource")) {
        ("ide", _) => "Đăng nhập của Kiro IDE trên máy này".into(),
        ("cli", _) => "Đăng nhập của Kiro CLI trên máy này".into(),
        (_, "env") => format!("API key {} từ biến KIRO_API_KEY", text(a, "keyHint")),
        (_, "") => "API key".into(),
        _ => format!("API key {} trong Keychain của máy", text(a, "keyHint")),
    }
}

impl Hydra {
    fn accounts_changed(&mut self) {
        self.settings.kiro.refresh();
        self.overview.refresh_usage();
    }
    fn change_accounts(&mut self, method: &'static str, path: &str, body: Option<Value>) {
        self.run(method, path, body, |app, r| {
            app.accounts_changed();
            if let Err(e) = r {
                app.say(e, true);
            }
        });
    }

    pub fn accounts(&mut self, ui: &mut Ui, api: &Api) {
        let kiro = self.settings.kiro.show(api, "/api/kiro");
        let list = kiro
            .as_ref()
            .and_then(|k| k["accounts"].as_array().cloned())
            .unwrap_or_default();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                heading(ui, "Tài khoản Kiro");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Some(Icon::Plus), "Thêm tài khoản", Look::Normal).clicked() {
                        self.settings.form = Some(Form::new(&Value::Null));
                    }
                });
            });
            muted(
                ui,
                "Dùng tài khoản trên cùng. Hết credit hoặc lỗi đăng nhập thì chuyển sang tài khoản kế tiếp.",
            );
            if let Some(e) = &self.settings.kiro.error {
                notice(ui, e, true);
            }
            for (i, a) in list.iter().enumerate() {
                ui.separator();
                self.account_row(ui, &list, i, a);
            }
        });
        let ctx = ui.ctx().clone();
        self.account_form(&ctx);
    }

    fn account_row(&mut self, ui: &mut Ui, list: &[Value], place: usize, a: &Value) {
        let p = palette(ui);
        let (id, name) = (text(a, "id").to_owned(), text(a, "name").to_owned());
        let (state, why) = state(a);
        let no_key = a["kind"] == "apiKey" && text(a, "keySource").is_empty();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 390.0).max(200.0));
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(&name).font(medium(13.5))).truncate());
                ui.add(egui::Label::new(RichText::new(kind(a)).font(regular(12.0)).color(p.muted)).truncate());
                let color = match state {
                    State::Off => p.faint,
                    State::Bad => p.bad,
                    State::Resting => p.warn,
                    State::Ready => p.good,
                };
                if state == State::Ready || state == State::Off {
                    status(ui, color, &why);
                } else {
                    ui.label(RichText::new(why).font(regular(12.0)).color(color));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = a["off"] != true;
                if switch(ui, &mut on, &format!("Dùng {name}")).changed() {
                    let mut entry = a.clone();
                    entry["off"] = json!(!on);
                    self.change_accounts("POST", "/api/kiro/accounts", Some(json!({ "entry": entry })));
                }
                if button(ui, "Xoá", Look::Danger).clicked() {
                    self.ask_delete_account(a);
                }
                if button(
                    ui,
                    if no_key { "Dán key" } else { "Sửa" },
                    if no_key { Look::Primary } else { Look::Normal },
                )
                .clicked()
                {
                    self.settings.form = Some(Form::new(a));
                }
                if state != State::Bad
                    && button(ui, "Kiểm tra", Look::Normal)
                        .on_hover_text("Xem gói và credit, không tốn credit")
                        .clicked()
                {
                    self.test_account(&id);
                }
                if place > 0
                    && button(ui, "Lên đầu", Look::Normal)
                        .on_hover_text("Dùng tài khoản này trước")
                        .clicked()
                {
                    let rest = list.iter().map(|o| text(o, "id")).filter(|o| *o != id);
                    let ids: Vec<&str> = std::iter::once(id.as_str()).chain(rest).collect();
                    self.change_accounts("POST", "/api/kiro/order", Some(json!({ "ids": ids })));
                }
            });
        });
    }

    fn test_account(&mut self, id: &str) {
        self.run("GET", &format!("/api/usage?account={id}"), None, |app, r| {
            app.accounts_changed();
            match r {
                Ok(v) => {
                    let plan = v["plan"].as_str().unwrap_or("không rõ");
                    app.say(format!("Kiro nhận {}. Gói {plan}.", text(&v, "account")), false);
                }
                Err(e) => app.say(e, true),
            }
        });
    }

    fn ask_delete_account(&mut self, a: &Value) {
        let path = format!("/api/kiro/accounts/{}", text(a, "id"));
        self.ask = Some(Ask {
            title: format!("Xoá {}?", text(a, "name")),
            text: if a["kind"] == "apiKey" {
                "API key đã lưu của tài khoản này cũng bị xoá khỏi máy.".into()
            } else {
                "Chỉ bỏ khỏi danh sách. Đăng nhập của chương trình Kiro vẫn giữ nguyên.".into()
            },
            yes: "Xoá",
            danger: true,
            then: Box::new(move |app| app.change_accounts("DELETE", &path, None)),
        });
    }

    fn account_form(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.settings.form.take() else { return };
        let (mut save, mut close) = (false, false);
        let modal = dialog(ctx, "account", 440.0, |ui| {
            let head = if f.is_new() {
                "Thêm tài khoản Kiro"
            } else {
                "Sửa tài khoản Kiro"
            };
            ui.label(RichText::new(head).font(semibold(16.0)));
            ui.add_space(6.0);
            if f.is_new() {
                segments(
                    ui,
                    &mut f.kind,
                    &[("apiKey", "API key"), ("ide", "Kiro IDE"), ("cli", "Kiro CLI")],
                );
                ui.add_space(6.0);
            }
            ui.label(RichText::new("Tên").font(medium(12.5)));
            input(ui, &mut f.name, "Để phân biệt, ví dụ: Cá nhân", 440.0, false);
            ui.add_space(4.0);
            match f.kind {
                "ide" => drop(muted(
                    ui,
                    "Dùng đăng nhập có sẵn của Kiro IDE trên máy này. tg-hydra chỉ đọc.",
                )),
                "cli" => drop(muted(
                    ui,
                    "Dùng đăng nhập có sẵn của Kiro CLI trên máy này. tg-hydra chỉ đọc. Chưa đăng nhập thì chạy: kiro-cli login",
                )),
                _ => {
                    let saved = text(&f.entry, "keySource") == "keychain";
                    ui.label(RichText::new("API key").font(medium(12.5)));
                    input(
                        ui,
                        &mut f.key,
                        if saved {
                            "Đã lưu. Gõ để thay"
                        } else {
                            "Lưu trong Keychain của máy"
                        },
                        440.0,
                        true,
                    );
                    muted(ui, "Tạo key trong trang tài khoản Kiro.");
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
            self.run("POST", "/api/kiro/accounts", Some(f.body()), |app, r| match r {
                Ok(v) => {
                    app.settings.form = None;
                    app.test_account(text(&v, "id"));
                }
                Err(e) => {
                    if let Some(f) = &mut app.settings.form {
                        (f.saving, f.error) = (false, Some(e));
                    }
                }
            });
        }
        if !close && !modal.should_close() {
            self.settings.form = Some(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_says_why_it_is_not_used() {
        let s = |v: Value| state(&v);
        assert_eq!(s(json!({ "off": true, "problem": "x" })).0, State::Off);
        assert_eq!(
            s(json!({ "problem": "Chưa có key" })),
            (State::Bad, "Chưa có key".into())
        );
        let resting = s(json!({ "restingUntil": 1, "restReason": "Hết credit." }));
        assert!(resting.0 == State::Resting && resting.1.ends_with("Hết credit."));
        assert_eq!(s(json!({ "off": false, "problem": null })).0, State::Ready);
    }

    #[test]
    fn saving_without_typing_a_key_keeps_the_saved_one() {
        let mut f = Form::new(&json!({ "id": "a", "kind": "apiKey", "name": "Nhà", "off": true }));
        assert_eq!(f.body()["apiKey"], Value::Null);
        assert_eq!(
            f.body()["entry"],
            json!({ "id": "a", "name": "Nhà", "kind": "apiKey", "off": true })
        );
        f.key = " k ".into();
        assert_eq!(f.body()["apiKey"], "k");
        assert_eq!(Form::new(&Value::Null).body()["entry"]["id"], "");
    }
}
