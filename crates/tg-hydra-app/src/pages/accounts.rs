//! Dedicated Kiro accounts page (Mission Control), first choice first.
use super::overview::USAGE_EVERY;
use crate::api::{Api, Load};
use crate::app::{Ask, Hydra};
use crate::format::{num, number, short_clock, text};
use crate::theme::{medium, palette, regular, semibold};
use crate::widgets::{
    Icon, Look, button, card, centered, dialog, icon_button, input, kiro_logo, meter, muted, notice, pill, scroll,
    segments, status, switch, title,
};
use eframe::egui::{self, Align, Layout, RichText, Ui};
use serde_json::{Value, json};
use std::time::Instant;

/// The credits of one account.
#[derive(Default)]
pub struct Credits {
    load: Load,
    asked: Option<Instant>,
}
impl Credits {
    /// `spent`: when the credits of the account in use were last asked for elsewhere in the
    /// app, so that both places show the same number.
    fn show(&mut self, ui: &mut Ui, api: &Api, id: &str, spent: Option<Instant>) {
        let now = Instant::now();
        let old = |at: Instant| now.duration_since(at) >= USAGE_EVERY || spent.is_some_and(|s| s > at);
        if self.asked.is_none_or(old) {
            self.load.refresh();
            self.asked = Some(now);
        }
        ui.ctx().request_repaint_after(USAGE_EVERY);
        let value = self.load.show(api, &format!("/api/usage?account={id}"));
        if let Some(e) = &self.load.error {
            let p = palette(ui);
            let e = RichText::new(e).font(regular(12.0)).color(p.muted);
            ui.add(egui::Label::new(e).truncate());
            return;
        }
        let Some(value) = value else {
            muted(ui, "Checking credits…");
            return;
        };
        for c in value["credits"].as_array().into_iter().flatten() {
            let (used, limit, share) = spent_of(c);
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(360.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(RichText::new(used).font(semibold(15.0)));
                    muted(ui, limit);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        muted(ui, format!("{}%", (share * 100.0).round() as i32));
                    });
                });
                meter(ui, share);
                if let Some(at) = c["resetAt"].as_i64().and_then(chrono::DateTime::from_timestamp_millis) {
                    let ends = if text(c, "label") == "Credits" {
                        "Resets"
                    } else {
                        "Expires"
                    };
                    let day = at.with_timezone(&chrono::Local).date_naive();
                    muted(ui, format!("{ends} {}", until(day, chrono::Local::now().date_naive())));
                }
            });
        }
    }
}
/// What is used, the limit in words, and the share that is used.
fn spent_of(c: &Value) -> (String, String, f32) {
    let (used, limit) = (num(c, "used"), num(c, "limit"));
    let kind = match text(c, "label") {
        "Trial" => "trial credits",
        "Bonus" => "bonus credits",
        _ => "credits",
    };
    let share = if limit > 0.0 { (used / limit) as f32 } else { 0.0 };
    (number(used, 1), format!("/ {} {kind}", number(limit, 0)), share)
}
/// A day as how far off it is, and its date.
fn until(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    let date = day.format("%b %-d");
    match (day - today).num_days() {
        0 => format!("today ({date})"),
        1 => format!("tomorrow ({date})"),
        n if n > 1 => format!("in {n} days ({date})"),
        _ => date.to_string(),
    }
}
/// Whether to ask for the credits by itself. Asking can renew a sign-in, which may sign its
/// own program out, so one that is switched off is left alone.
fn asks(a: &Value) -> bool {
    a["problem"].is_null() && (a["off"] != true || a["kind"] == "apiKey")
}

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
        (State::Off, "Off".into())
    } else if let Some(problem) = a["problem"].as_str() {
        (State::Bad, problem.into())
    } else if let Some(until) = a["restingUntil"].as_i64() {
        let why = text(a, "restReason");
        (State::Resting, format!("Resting until {}. {why}", short_clock(until)))
    } else {
        (State::Ready, "Ready".into())
    }
}
/// The account the next request uses: the first that can be, as the server picks it.
fn in_use(list: &[Value]) -> Option<usize> {
    list.iter().position(|a| state(a).0 == State::Ready)
}
/// Where a sign-in comes from. Nothing about an API key is shown, not even its last letters.
fn sign_in(a: &Value) -> Option<&'static str> {
    match text(a, "kind") {
        "ide" => Some("Kiro IDE sign-in on this computer"),
        "cli" => Some("Kiro CLI sign-in on this computer"),
        _ => None,
    }
}

impl Hydra {
    fn accounts_changed(&mut self) {
        self.settings.kiro.refresh();
        for c in self.settings.credits.values_mut() {
            c.asked = None;
        }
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

    pub fn page_accounts(&mut self, ui: &mut Ui, api: &Api) {
        let mut open_add = false;
        title(
            ui,
            "Accounts",
            "Used from top to bottom. The next one takes over when credits run out or sign-in fails.",
            |ui| {
                open_add = icon_button(ui, Some(Icon::Plus), "Add account", Look::Primary).clicked();
            },
        );
        if open_add {
            self.settings.form = Some(Form::new(&Value::Null));
        }
        let kiro = self.settings.kiro.show(api, "/api/kiro");
        let list = kiro
            .as_ref()
            .and_then(|k| k["accounts"].as_array().cloned())
            .unwrap_or_default();
        if let Some(e) = &self.settings.kiro.error {
            notice(ui, e, true);
        }
        self.settings
            .credits
            .retain(|id, _| list.iter().any(|a| text(a, "id") == id));
        // A gateway answers with an account of its own.
        let gateway = self.connections.value.as_ref().is_some_and(|c| c["mode"] == "gateway");
        let used = in_use(&list).filter(|_| !gateway);
        scroll().show(ui, |ui| {
            centered(ui, 1080.0, |ui| {
                if list.is_empty() && self.settings.kiro.error.is_none() {
                    card(ui, |ui| {
                        muted(ui, "No accounts yet. Add an API key or a Kiro IDE / CLI sign-in.");
                    });
                }
                for i in 0..list.len() {
                    card(ui, |ui| {
                        self.account_row(ui, api, &list, i, used == Some(i));
                    });
                    ui.add_space(10.0);
                }
            });
        });
        let ctx = ui.ctx().clone();
        self.account_form(&ctx);
    }

    fn account_row(&mut self, ui: &mut Ui, api: &Api, list: &[Value], place: usize, used: bool) {
        let (p, a) = (palette(ui), &list[place]);
        let (id, name) = (text(a, "id").to_owned(), text(a, "name").to_owned());
        let (state, why) = state(a);
        let no_key = a["kind"] == "apiKey" && text(a, "keySource").is_empty();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 390.0).max(200.0));
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    kiro_logo(ui, 22.0);
                    if place == 0 {
                        pill(ui, "First", p.gold_soft, p.gold);
                    } else {
                        pill(ui, &format!("#{}", place + 1), p.fill, p.muted);
                    }
                    ui.add(egui::Label::new(RichText::new(&name).font(semibold(14.0))).truncate());
                });
                if let Some(from) = sign_in(a) {
                    ui.add(egui::Label::new(RichText::new(from).font(regular(12.0)).color(p.muted)).truncate());
                }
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
                if asks(a) {
                    ui.add_space(3.0);
                    let spent = self.overview.usage_asked().filter(|_| used);
                    let credits = self.settings.credits.entry(id.clone()).or_default();
                    credits.show(ui, api, &id, spent);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = a["off"] != true;
                if switch(ui, &mut on, &format!("Use {name}")).changed() {
                    let mut entry = a.clone();
                    entry["off"] = json!(!on);
                    self.change_accounts("POST", "/api/kiro/accounts", Some(json!({ "entry": entry })));
                }
                if button(ui, "Delete", Look::Danger).clicked() {
                    self.ask_delete_account(a);
                }
                if button(
                    ui,
                    if no_key { "Add key" } else { "Edit" },
                    if no_key { Look::Primary } else { Look::Normal },
                )
                .clicked()
                {
                    self.settings.form = Some(Form::new(a));
                }
                if state != State::Bad
                    && button(ui, "Test", Look::Normal)
                        .on_hover_text("Uses no credits")
                        .clicked()
                {
                    self.test_account(&id);
                }
                if used {
                    status(ui, p.accent, "In use");
                }
                if place > 0
                    && button(ui, "Use first", Look::Normal)
                        .on_hover_text("Move this account to the top")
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
                    let plan = v["plan"].as_str().unwrap_or("unknown");
                    app.say(format!("{} works. Plan: {plan}.", text(&v, "account")), false);
                }
                Err(e) => app.say(e, true),
            }
        });
    }

    fn ask_delete_account(&mut self, a: &Value) {
        let path = format!("/api/kiro/accounts/{}", text(a, "id"));
        self.ask = Some(Ask {
            title: format!("Delete {}?", text(a, "name")),
            text: if a["kind"] == "apiKey" {
                "Its saved API key is deleted too.".into()
            } else {
                "Only removes it from this list. You stay signed in to Kiro.".into()
            },
            yes: "Delete",
            danger: true,
            then: Box::new(move |app| app.change_accounts("DELETE", &path, None)),
        });
    }

    fn account_form(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.settings.form.take() else { return };
        let (mut save, mut close) = (false, false);
        let modal = dialog(ctx, "account", 440.0, |ui| {
            let head = if f.is_new() { "Add account" } else { "Edit account" };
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
            ui.label(RichText::new("Name").font(medium(12.5)));
            input(ui, &mut f.name, "e.g. Personal", 440.0, false);
            ui.add_space(4.0);
            match f.kind {
                "ide" => drop(muted(ui, "Uses your Kiro IDE sign-in, read-only.")),
                "cli" => drop(muted(
                    ui,
                    "Uses your Kiro CLI sign-in, read-only. Not signed in? Run: kiro-cli login",
                )),
                _ => {
                    let saved = text(&f.entry, "keySource") == "keychain";
                    ui.label(RichText::new("API key").font(medium(12.5)));
                    input(
                        ui,
                        &mut f.key,
                        if saved {
                            "Saved. Type to replace"
                        } else {
                            "Stored in the system keychain"
                        },
                        440.0,
                        true,
                    );
                    muted(ui, "Create a key on your Kiro account page.");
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
        assert_eq!(s(json!({ "problem": "No key" })), (State::Bad, "No key".into()));
        let resting = s(json!({ "restingUntil": 1, "restReason": "Out of credits." }));
        assert!(resting.0 == State::Resting && resting.1.ends_with("Out of credits."));
        assert_eq!(s(json!({ "off": false, "problem": null })).0, State::Ready);
    }

    #[test]
    fn the_account_in_use_is_the_first_that_can_be() {
        let (off, resting, ready) = (json!({ "off": true }), json!({ "restingUntil": 1 }), json!({}));
        assert_eq!(in_use(&[off.clone(), resting.clone(), ready.clone(), ready]), Some(2));
        assert_eq!(in_use(&[off, resting]), None);
    }

    #[test]
    fn credits_show_what_is_used_of_the_limit() {
        let (used, limit, share) = spent_of(&json!({ "label": "Credits", "used": 7503, "limit": 10000 }));
        assert_eq!((used.as_str(), limit.as_str()), ("7,503", "/ 10,000 credits"));
        assert!((share - 0.7503).abs() < 1e-6);
        let day = |d| chrono::NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
        assert_eq!(until(day(3), day(1)), "in 2 days (Jan 3)");
        assert_eq!(until(day(2), day(1)), "tomorrow (Jan 2)");
        assert_eq!(until(day(1), day(1)), "today (Jan 1)");
        assert_eq!(until(day(1), day(2)), "Jan 1");
    }

    #[test]
    fn a_sign_in_that_is_off_is_not_asked_for_credits() {
        assert!(asks(&json!({ "kind": "ide", "problem": null })));
        assert!(!asks(&json!({ "kind": "ide", "off": true })));
        assert!(asks(&json!({ "kind": "apiKey", "off": true })));
        assert!(!asks(&json!({ "kind": "apiKey", "problem": "No key" })));
    }

    #[test]
    fn nothing_about_an_api_key_is_shown() {
        let key = json!({ "kind": "apiKey", "keySource": "keychain", "keyHint": "…Ab6B" });
        assert_eq!(sign_in(&key), None);
        assert!(sign_in(&json!({ "kind": "ide" })).is_some());
    }

    #[test]
    fn saving_without_typing_a_key_keeps_the_saved_one() {
        let mut f = Form::new(&json!({ "id": "a", "kind": "apiKey", "name": "Home", "off": true }));
        assert_eq!(f.body()["apiKey"], Value::Null);
        assert_eq!(
            f.body()["entry"],
            json!({ "id": "a", "name": "Home", "kind": "apiKey", "off": true })
        );
        f.key = " k ".into();
        assert_eq!(f.body()["apiKey"], "k");
        assert_eq!(Form::new(&Value::Null).body()["entry"]["id"], "");
    }
}
