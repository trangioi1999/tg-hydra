use crate::api::{Api, Load};
use crate::app::{Ask, Hydra};
use crate::autostart;
use crate::format::{number, text};
use crate::theme::{Scheme, palette, semibold};
use crate::widgets::{
    Icon, Look, button, card, centered, heading, icon_button, keycap, muted, notice, row, scroll, segments, status,
    switch, title,
};
use eframe::egui::{self, Align, ComboBox, DragValue, Frame, Layout, Margin, RichText, Stroke, ThemePreference, Ui};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub struct SettingsPage {
    load: Load,
    pub kiro: Load,
    pub form: Option<super::accounts::Form>,
    /// By account id, asked for while the Accounts page is shown.
    pub credits: HashMap<String, super::accounts::Credits>,
    /// What the server has, and what is on screen.
    saved: Value,
    draft: Value,
    models: String,
    port_draft: Option<u16>,
    port_busy: bool,
    busy: bool,
    /// Asked from the system once, then followed.
    autostart: Option<bool>,
}

impl SettingsPage {
    fn take(&mut self, v: &Value) {
        let list = v["models"].as_array().into_iter().flatten().filter_map(Value::as_str);
        self.models = list.collect::<Vec<_>>().join("\n");
        (self.saved, self.draft) = (v.clone(), v.clone());
    }
    fn changed(&self) -> bool {
        self.saved != self.draft
    }
}

/// A whole number in the draft: typed, dragged, or changed by `step` with the buttons.
fn whole(ui: &mut Ui, draft: &mut Value, key: &str, range: std::ops::RangeInclusive<i64>, step: i64, unit: &str) {
    let before = draft[key].as_i64().unwrap_or(0);
    let mut n = before;
    let speed = ((range.end() - range.start()) as f64 / 400.0).max(0.1);
    let format = |n: f64, _: std::ops::RangeInclusive<usize>| number(n, 0);
    let parse = |s: &str| s.replace(['.', ' '], "").parse::<f64>().ok();
    let edit = DragValue::new(&mut n)
        .range(range.clone())
        .speed(speed)
        .suffix(unit)
        .custom_formatter(format)
        .custom_parser(parse);
    // Settings rows are laid out from the right.
    ui.spacing_mut().item_spacing.x = 4.0;
    let more = icon_button(ui, Some(Icon::Plus), "", Look::Normal).on_hover_text("Increase");
    ui.add_sized([116.0, 30.0], edit)
        .on_hover_text("Click to type, or drag");
    let less = icon_button(ui, Some(Icon::Minus), "", Look::Normal).on_hover_text("Decrease");
    if more.clicked() {
        n = (n + step).min(*range.end());
    }
    if less.clicked() {
        n = (n - step).max(*range.start());
    }
    if n != before {
        draft[key] = json!(n);
    }
}

/// How much is given up to save credit, as one choice.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Saving {
    Off,
    Balanced,
    Most,
    Custom,
}
impl Saving {
    /// Tokens from which old tool results go, from which a summary is made, and seconds an
    /// answer is remembered.
    fn values(self) -> Option<(i64, i64, i64)> {
        match self {
            Saving::Balanced => Some((60_000, 120_000, 300)),
            Saving::Most => Some((40_000, 80_000, 600)),
            Saving::Off | Saving::Custom => None,
        }
    }
    fn of(d: &Value) -> Saving {
        let (clear, compact) = (d["clearToolResults"] == true, d["compactEnabled"] == true);
        if !clear && !compact && d["responseCacheSeconds"] == 0 {
            return Saving::Off;
        }
        let same = |s: &Saving| {
            s.values().is_some_and(|(from, long, cache)| {
                clear
                    && compact
                    && d["clearTriggerTokens"] == from
                    && d["compactTriggerTokens"] == long
                    && d["responseCacheSeconds"] == cache
            })
        };
        [Saving::Balanced, Saving::Most]
            .into_iter()
            .find(same)
            .unwrap_or(Saving::Custom)
    }
    fn apply(self, d: &mut Value) {
        if self == Saving::Custom {
            return;
        }
        let values = self.values();
        d["clearToolResults"] = json!(values.is_some());
        d["compactEnabled"] = json!(values.is_some());
        d["responseCacheSeconds"] = json!(values.map_or(0, |v| v.2));
        if let Some((from, long, _)) = values {
            d["clearTriggerTokens"] = json!(from);
            d["compactTriggerTokens"] = json!(long);
            // The server refuses a kept part that is not smaller.
            if d["compactKeepTokens"].as_i64().is_none_or(|keep| keep >= long) {
                d["compactKeepTokens"] = json!(30_000);
            }
        }
    }
}
fn flag(ui: &mut Ui, draft: &mut Value, key: &str, label: &str) {
    let mut on = draft[key] == true;
    if switch(ui, &mut on, label).changed() {
        draft[key] = json!(on);
    }
}
fn choice(ui: &mut Ui, draft: &mut Value, key: &str, options: &[(&'static str, &str)]) {
    let mut now = options
        .iter()
        .map(|o| o.0)
        .find(|o| draft[key] == *o)
        .unwrap_or(options[0].0);
    if segments(ui, &mut now, options) {
        draft[key] = json!(now);
    }
}
fn model(ui: &mut Ui, draft: &mut Value, key: &str, none: Option<&str>) {
    let list: Vec<String> = draft["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().map(str::to_owned))
        .collect();
    let now = text(draft, key).to_owned();
    let mut next = now.clone();
    let shown = if now.is_empty() { none.unwrap_or("—") } else { &now };
    ComboBox::from_id_salt(key)
        .width(200.0)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if let Some(none) = none {
                ui.selectable_value(&mut next, String::new(), none);
            }
            if !now.is_empty() && !list.contains(&now) {
                ui.selectable_value(&mut next, now.clone(), &now);
            }
            for m in &list {
                ui.selectable_value(&mut next, m.clone(), m);
            }
        });
    if next != now {
        draft[key] = json!(next);
    }
}

impl Hydra {
    pub fn page_settings(&mut self, ui: &mut Ui, api: &Api) {
        let data = self.settings.load.show(api, "/api/settings");
        if let Some(d) = &data
            && !self.settings.changed()
            && self.settings.saved != d["settings"]
            && !self.settings.busy
        {
            self.settings.take(&d["settings"]);
        }
        let (mut save, mut discard) = (false, false);
        let changed = self.settings.changed();
        if changed && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            save = true;
        }
        title(ui, "Settings", "", |ui| {
            if changed {
                save |= button(ui, "Save", Look::Primary).clicked();
                discard |= button(ui, "Discard", Look::Normal).clicked();
            }
        });
        if let Some(e) = &self.settings.load.error {
            notice(ui, e, true);
        }
        let Some(data) = data else { return };

        let mut change_port_to: Option<u16> = None;
        let (mut stop_server, mut prefs_changed) = (false, false);
        let mut start_at_login: Option<bool> = None;
        let current_port = api.config.port;
        if self.settings.port_draft.is_none() {
            self.settings.port_draft = Some(current_port);
        }
        let bottom_reserve = if changed { 56.0 } else { 0.0 };
        let avail_h = (ui.available_height() - bottom_reserve).max(120.0);
        ui.allocate_ui(egui::vec2(ui.available_width(), avail_h), |ui| {
            scroll().show(ui, |ui| {
                centered(ui, 1080.0, |ui| {
                    card(ui, |ui| {
                        heading(ui, "Run in background");
                        ui.add_space(6.0);
                        row(
                            ui,
                            "Server",
                            "Handles Claude's requests, even with this window closed.",
                            |ui| {
                                if button(ui, "Stop", Look::Normal).clicked() {
                                    stop_server = true;
                                }
                                ui.add_space(4.0);
                                status(ui, palette(ui).good, "Running");
                            },
                        );
                        row(
                            ui,
                            "Open at login",
                            "Starts without a window.",
                            |ui| {
                                let mut on = *self.settings.autostart.get_or_insert_with(autostart::enabled);
                                if switch(ui, &mut on, "Open at login").changed() {
                                    start_at_login = Some(on);
                                }
                            },
                        );
                        #[cfg(any(windows, target_os = "macos"))]
                        row(
                            ui,
                            "When the window closes",
                            if cfg!(target_os = "macos") {
                                "Reopen it from the Dock or the menu bar."
                            } else {
                                "Reopen it from the tray, next to the clock."
                            },
                            |ui| {
                                let options = [(false, "Run in background"), (true, "Quit app")];
                                prefs_changed |= segments(ui, &mut self.prefs.close_quits, &options);
                            },
                        );
                        row(
                            ui,
                            "Stop server after",
                            "Idle time with the window closed. Claude starts it again. 0 = never. At least 6 min with Claude Desktop.",
                            |ui| whole(ui, &mut self.settings.draft, "idleShutdownMinutes", 0..=1440, 5, " min"),
                        );
                    });
                    ui.add_space(12.0);
                    let s = &mut self.settings;
                    let d = &mut s.draft;
                    card(ui, |ui| {
                        heading(ui, "Save credits");
                        ui.add_space(6.0);
                        row(ui, "Saving level", "", |ui| {
                            let mut level = Saving::of(d);
                            let mut options = vec![
                                (Saving::Off, "None"),
                                (Saving::Balanced, "Balanced"),
                                (Saving::Most, "Maximum"),
                            ];
                            if level == Saving::Custom {
                                options.push((Saving::Custom, "Custom"));
                            }
                            if segments(ui, &mut level, &options) {
                                level.apply(d);
                            }
                        });
                        ui.separator();
                        ui.add_space(4.0);
                        row(
                            ui,
                            "Remove old tool results",
                            "In long chats, keep only the latest ones.",
                            |ui| {
                                flag(ui, d, "clearToolResults", "Remove old tool results");
                            },
                        );
                        if d["clearToolResults"] == true {
                            row(ui, "Start at", "", |ui| {
                                whole(ui, d, "clearTriggerTokens", 1000..=2_000_000, 5000, " tokens")
                            });
                            row(ui, "Results to keep", "", |ui| {
                                whole(ui, d, "clearKeepToolUses", 0..=100, 1, "")
                            });
                        }
                        row(
                            ui,
                            "Summarize long chats",
                            "Each summary costs one extra call.",
                            |ui| {
                                flag(ui, d, "compactEnabled", "Summarize long chats");
                            },
                        );
                        if d["compactEnabled"] == true {
                            row(ui, "Start at", "", |ui| {
                                whole(ui, d, "compactTriggerTokens", 10_000..=2_000_000, 10000, " tokens")
                            });
                            row(ui, "Keep the latest", "", |ui| {
                                whole(ui, d, "compactKeepTokens", 1000..=1_000_000, 5000, " tokens")
                            });
                            row(ui, "Summary model", "", |ui| model(ui, d, "compactModel", None));
                        }
                        row(
                            ui,
                            "Reply cache",
                            "Repeats of the same request cost nothing. 0 = off.",
                            |ui| {
                                whole(ui, d, "responseCacheSeconds", 0..=3600, 60, " s");
                            },
                        );
                        row(
                            ui,
                            "Monthly credit goal",
                            "Shown in Overview, never blocks. 0 = none.",
                            |ui| {
                                let mut n = d["monthlyCreditBudget"].as_f64().unwrap_or(0.0);
                                if ui
                                    .add(DragValue::new(&mut n).range(0.0..=1e9).speed(10.0).max_decimals(0))
                                    .changed()
                                {
                                    d["monthlyCreditBudget"] = json!(n);
                                }
                            },
                        );
                    });
                    ui.add_space(12.0);
                    card(ui, |ui| {
                        heading(ui, "Models for small tasks");
                        ui.add_space(6.0);
                        row(
                            ui,
                            "Titles and short summaries",
                            "A smaller model costs less.",
                            |ui| {
                                model(ui, d, "backgroundModel", Some("Same as Claude"));
                            },
                        );
                        row(
                            ui,
                            "Auto mode checks",
                            "Approves commands before Claude Code runs them.",
                            |ui| {
                                model(ui, d, "autoModeModel", Some("Same as Claude"));
                            },
                        );
                    });
                    ui.add_space(12.0);
                    card(ui, |ui| {
                        heading(ui, "Connection and limits");
                        ui.add_space(6.0);
                        row(
                            ui,
                            "Port",
                            "1024 to 65535. Restart open sessions after changing.",
                            |ui| {
                                let port = s.port_draft.get_or_insert(current_port);
                                ui.add_enabled_ui(!s.port_busy, |ui| {
                                    if *port != current_port
                                        && button(
                                            ui,
                                            if s.port_busy {
                                                "Changing…"
                                            } else {
                                                "Change port"
                                            },
                                            Look::Primary,
                                        )
                                        .clicked()
                                    {
                                        change_port_to = Some(*port);
                                    }
                                    ui.add(DragValue::new(port).range(1024..=65535).speed(1.0));
                                });
                            },
                        );
                        row(
                            ui,
                            "Kiro API server",
                            "q.amazonaws.com reports exact credits; runtime.kiro.dev is the fallback.",
                            |ui| {
                                choice(
                                    ui,
                                    d,
                                    "kiroEndpoint",
                                    &[("q", "q.amazonaws.com"), ("runtime", "runtime.kiro.dev")],
                                );
                            },
                        );
                        row(
                            ui,
                            "Block the wrap_up tool",
                            "Prevents doubled replies in Claude Desktop.",
                            |ui| {
                                const WRAP_UP: &str = "mcp__ccd_turn__wrap_up";
                                let mut blocked = d["toolDenylist"]
                                    .as_array()
                                    .is_some_and(|a| a.iter().any(|v| v == WRAP_UP));
                                if switch(ui, &mut blocked, "Block mcp__ccd_turn__wrap_up").changed() {
                                    let mut list: Vec<String> = d["toolDenylist"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|v| v.as_str().map(str::to_owned))
                                        .filter(|t| t != WRAP_UP)
                                        .collect();
                                    if blocked {
                                        list.push(WRAP_UP.to_owned());
                                    }
                                    d["toolDenylist"] = json!(list);
                                }
                            },
                        );
                        row(
                            ui,
                            "Silence timeout",
                            "Fail when nothing arrives for this long.",
                            |ui| {
                                whole(ui, d, "timeoutSeconds", 10..=600, 10, " s");
                            },
                        );
                        row(
                            ui,
                            "Requests per minute",
                            "Stops runaway loops.",
                            |ui| whole(ui, d, "requestsPerMinute", 1..=1000, 10, ""),
                        );
                        row(
                            ui,
                            "Model",
                            "One Kiro model per line.",
                            |ui| {
                                let edit = egui::TextEdit::multiline(&mut s.models)
                                    .font(crate::theme::mono(12.5))
                                    .desired_rows(4)
                                    .desired_width(230.0);
                                if ui.add(edit).changed() {
                                    d["models"] = s.models.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                                }
                            },
                        );
                    });
                    ui.add_space(12.0);
                    let mut clear = false;
                    card(ui, |ui| {
                        heading(ui, "Data on this computer");
                        ui.add_space(6.0);
                        row(ui, "Keep history", "", |ui| {
                            whole(ui, d, "retentionDays", 1..=365, 1, " days")
                        });
                        let note = if d["capturePayloads"] == "off" && s.saved["capturePayloads"] != "off" {
                            "Saving will delete all stored content."
                        } else {
                            "Prompts and replies, for debugging. May include private code."
                        };
                        row(ui, "Keep content", note, |ui| {
                            choice(
                                ui,
                                d,
                                "capturePayloads",
                                &[("off", "None"), ("errors", "On error"), ("all", "All")],
                            );
                        });
                        if d["capturePayloads"] != "off" {
                            row(ui, "Keep content for", "", |ui| {
                                whole(ui, d, "payloadRetentionDays", 1..=30, 1, " days")
                            });
                        }
                        row(ui, "Clear history", "", |ui| {
                            clear = button(ui, "Clear history", Look::Danger).clicked()
                        });
                        muted(ui, format!("Folder: {}", text(&data, "dataDir")));
                    });
                    if clear {
                        self.ask_clear();
                    }
                    ui.add_space(12.0);
                    card(ui, |ui| {
                        heading(ui, "Appearance");
                        ui.add_space(6.0);
                        row(ui, "Theme", "", |ui| {
                            let options = [
                                (ThemePreference::System, "System"),
                                (ThemePreference::Light, "Light"),
                                (ThemePreference::Dark, "Dark"),
                            ];
                            prefs_changed |= segments(ui, &mut self.prefs.theme, &options);
                        });
                        row(ui, "Color", "", |ui| {
                            let options = [
                                (Scheme::Royal, "Graphite"),
                                (Scheme::Warm, "Warm"),
                                (Scheme::Cyber, "Green"),
                            ];
                            prefs_changed |= segments(ui, &mut self.prefs.scheme, &options);
                        });
                    });
                });
            });
        });

        // Sticky Unsaved Save Bar at the bottom of Settings
        if changed {
            let p = palette(ui);
            ui.add_space(6.0);
            centered(ui, 1080.0, |ui| {
                Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.5, p.accent))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Unsaved changes").font(semibold(13.0)));
                            keycap(ui, if cfg!(target_os = "macos") { "⌘S" } else { "Ctrl+S" });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                save |= button(ui, "Save", Look::Primary).clicked();
                                discard |= button(ui, "Discard", Look::Normal).clicked();
                            });
                        });
                    });
            });
        }

        if stop_server {
            self.ask_stop_server();
        }
        if prefs_changed {
            self.save_prefs();
        }
        if let Some(on) = start_at_login {
            if let Err(e) = autostart::set(on) {
                self.say(format!("Couldn't change it: {e}"), true);
            }
            self.settings.autostart = None;
        }
        if let Some(port) = change_port_to {
            match self.running() {
                0 => self.change_port(port, current_port, false),
                n => {
                    self.ask = Some(Ask {
                        title: format!("Change to port {port}?"),
                        text: format!("Requests in progress will be cut off: {n}."),
                        yes: "Change port",
                        danger: true,
                        then: Box::new(move |app| app.change_port(port, current_port, true)),
                    });
                }
            }
        }
        if discard {
            let saved = self.settings.saved.clone();
            self.settings.take(&saved);
        }
        if save {
            self.save_settings();
        }
    }

    fn change_port(&mut self, port: u16, current: u16, force: bool) {
        self.settings.port_busy = true;
        let body = json!({ "port": port, "force": force });
        self.run("PUT", "/api/port", Some(body), move |app, r| {
            app.settings.port_busy = false;
            match r {
                Ok(_) => {
                    app.settings.port_draft = Some(port);
                    app.say(format!("Changing to port {port}…"), false);
                    app.restart_server();
                }
                Err(e) => {
                    app.settings.port_draft = Some(current);
                    app.say(e, true);
                }
            }
        });
    }

    fn save_settings(&mut self) {
        self.settings.busy = true;
        self.run("PUT", "/api/settings", Some(self.settings.draft.clone()), |app, r| {
            app.settings.busy = false;
            match r {
                Ok(v) => {
                    app.settings.take(&v["settings"]);
                    app.settings.load.refresh();
                    app.settings.kiro.refresh();
                    app.overview.refresh_usage();
                    app.say("Saved.", false);
                }
                Err(e) => app.say(e, true),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_saving_level_is_recognised_and_a_change_makes_it_custom() {
        let mut d = json!({ "compactKeepTokens": 90_000 });
        for level in [Saving::Balanced, Saving::Most, Saving::Off] {
            level.apply(&mut d);
            assert_eq!(Saving::of(&d), level);
        }
        assert_eq!(d["compactKeepTokens"], 30_000, "smaller than where the summary starts");
        d["responseCacheSeconds"] = json!(10);
        assert_eq!(Saving::of(&d), Saving::Custom);
    }
}
