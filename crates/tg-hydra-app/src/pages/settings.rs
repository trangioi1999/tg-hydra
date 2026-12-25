use crate::api::{Api, Load};
use crate::app::Hydra;
use crate::format::{number, text};
use crate::widgets::{Look, button, card, heading, muted, notice, row, scroll, segments, switch, title};
use eframe::egui::{self, ComboBox, DragValue, ThemePreference, Ui};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default)]
pub struct SettingsPage {
    load: Load,
    pub kiro: Load,
    pub form: Option<super::accounts::Form>,
    /// What the server has, and what is on screen.
    saved: Value,
    draft: Value,
    models: String,
    busy: bool,
}

fn theme_file(dir: &Path) -> std::path::PathBuf {
    dir.join("app.json")
}

impl SettingsPage {
    pub fn apply_theme(dir: &Path, ctx: &egui::Context) {
        let saved = std::fs::read_to_string(theme_file(dir)).unwrap_or_default();
        let v: Value = serde_json::from_str(&saved).unwrap_or_default();
        ctx.set_theme(match text(&v, "theme") {
            "light" => ThemePreference::Light,
            "dark" => ThemePreference::Dark,
            _ => ThemePreference::System,
        });
    }
    fn take(&mut self, v: &Value) {
        let list = v["models"].as_array().into_iter().flatten().filter_map(Value::as_str);
        self.models = list.collect::<Vec<_>>().join("\n");
        (self.saved, self.draft) = (v.clone(), v.clone());
    }
    fn changed(&self) -> bool {
        self.saved != self.draft
    }
}

/// A whole number in the draft.
fn whole(ui: &mut Ui, draft: &mut Value, key: &str, range: std::ops::RangeInclusive<i64>, unit: &str) {
    let mut n = draft[key].as_i64().unwrap_or(0);
    let speed = ((range.end() - range.start()) as f64 / 400.0).max(0.1);
    let format = |n: f64, _: std::ops::RangeInclusive<usize>| number(n, 0);
    let parse = |s: &str| s.replace(['.', ' '], "").parse::<f64>().ok();
    let edit = DragValue::new(&mut n)
        .range(range)
        .speed(speed)
        .suffix(unit)
        .custom_formatter(format)
        .custom_parser(parse);
    if ui.add(edit).changed() {
        draft[key] = json!(n);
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
        title(
            ui,
            "Cài đặt",
            if changed { "Có thay đổi chưa lưu" } else { "" },
            |ui| {
                if changed {
                    save = button(ui, "Lưu", Look::Primary).clicked();
                    discard = button(ui, "Bỏ thay đổi", Look::Normal).clicked();
                }
            },
        );
        if let Some(e) = &self.settings.load.error {
            notice(ui, e, true);
        }
        let Some(data) = data else { return };
        scroll().show(ui, |ui| {
            ui.set_max_width(820.0);
            self.accounts(ui, api);
            ui.add_space(12.0);
            let s = &mut self.settings;
            let d = &mut s.draft;
            card(ui, |ui| {
                heading(ui, "Server trên máy");
                ui.add_space(6.0);
                row(
                    ui,
                    "Tự tắt khi không dùng",
                    "Sau bấy nhiêu phút không có yêu cầu nào. 0 là không tắt.",
                    |ui| {
                        whole(ui, d, "idleShutdownMinutes", 0..=1440, " phút");
                    },
                );
                row(
                    ui,
                    "Ngắt khi im lặng",
                    "Kiro hoặc gateway không gửi gì trong bấy lâu thì báo lỗi.",
                    |ui| {
                        whole(ui, d, "timeoutSeconds", 10..=600, " giây");
                    },
                );
                row(
                    ui,
                    "Số yêu cầu mỗi phút",
                    "Chặn vòng lặp chạy quá tay.",
                    |ui| whole(ui, d, "requestsPerMinute", 1..=1000, ""),
                );
                row(
                    ui,
                    "Model",
                    "Mỗi dòng một model Kiro mà Claude được chọn.",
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
            card(ui, |ui| {
                heading(ui, "Tiết kiệm credit");
                ui.add_space(6.0);
                row(
                    ui,
                    "Bỏ kết quả tool cũ",
                    "Khi hội thoại dài, chỉ giữ những kết quả mới nhất.",
                    |ui| {
                        flag(ui, d, "clearToolResults", "Bỏ kết quả tool cũ");
                    },
                );
                if d["clearToolResults"] == true {
                    row(ui, "Bắt đầu bỏ từ", "", |ui| {
                        whole(ui, d, "clearTriggerTokens", 1000..=2_000_000, " token")
                    });
                    row(ui, "Số kết quả giữ lại", "", |ui| {
                        whole(ui, d, "clearKeepToolUses", 0..=100, "")
                    });
                }
                row(
                    ui,
                    "Tóm tắt hội thoại dài",
                    "Gộp phần đầu thành một bản tóm tắt. Tốn thêm một lượt gọi mỗi lần tóm tắt.",
                    |ui| {
                        flag(ui, d, "compactEnabled", "Tóm tắt hội thoại dài");
                    },
                );
                if d["compactEnabled"] == true {
                    row(ui, "Tóm tắt từ", "", |ui| {
                        whole(ui, d, "compactTriggerTokens", 10_000..=2_000_000, " token")
                    });
                    row(ui, "Giữ nguyên phần cuối", "", |ui| {
                        whole(ui, d, "compactKeepTokens", 1000..=1_000_000, " token")
                    });
                    row(ui, "Model tóm tắt", "", |ui| model(ui, d, "compactModel", None));
                }
                row(
                    ui,
                    "Nhớ câu trả lời",
                    "Yêu cầu giống hệt trong khoảng này được trả lời ngay, không tốn credit. 0 là tắt.",
                    |ui| {
                        whole(ui, d, "responseCacheSeconds", 0..=3600, " giây");
                    },
                );
                row(
                    ui,
                    "Model cho auto mode",
                    "Claude Code hỏi model này để duyệt lệnh ở auto mode.",
                    |ui| {
                        model(ui, d, "autoModeModel", Some("Giữ model Claude gửi"));
                    },
                );
                row(
                    ui,
                    "Mục tiêu credit mỗi tháng",
                    "Chỉ để theo dõi ở Tổng quan, không chặn. 0 là không đặt.",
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
            let mut clear = false;
            card(ui, |ui| {
                heading(ui, "Dữ liệu trên máy");
                ui.add_space(6.0);
                row(ui, "Giữ lịch sử", "", |ui| {
                    whole(ui, d, "retentionDays", 1..=365, " ngày")
                });
                let note = if d["capturePayloads"] == "off" && s.saved["capturePayloads"] != "off" {
                    "Lưu cài đặt này sẽ xoá mọi nội dung đã giữ."
                } else {
                    "Prompt và câu trả lời, để tìm lỗi. Có thể chứa code và dữ liệu riêng của bạn."
                };
                row(ui, "Giữ cả nội dung", note, |ui| {
                    choice(
                        ui,
                        d,
                        "capturePayloads",
                        &[("off", "Không"), ("errors", "Khi lỗi"), ("all", "Tất cả")],
                    );
                });
                if d["capturePayloads"] != "off" {
                    row(ui, "Giữ nội dung trong", "", |ui| {
                        whole(ui, d, "payloadRetentionDays", 1..=30, " ngày")
                    });
                }
                row(ui, "Xoá lịch sử", "", |ui| {
                    clear = button(ui, "Xoá lịch sử", Look::Danger).clicked()
                });
                muted(ui, format!("Thư mục dữ liệu: {}", text(&data, "dataDir")));
            });
            if clear {
                self.ask_clear();
            }
            ui.add_space(12.0);
            card(ui, |ui| {
                heading(ui, "Giao diện");
                ui.add_space(6.0);
                row(ui, "Màu nền", "", |ui| {
                    let mut theme = ui.ctx().options(|o| o.theme_preference);
                    let options = [
                        (ThemePreference::System, "Theo máy"),
                        (ThemePreference::Light, "Sáng"),
                        (ThemePreference::Dark, "Tối"),
                    ];
                    if segments(ui, &mut theme, &options) {
                        ui.ctx().set_theme(theme);
                        let name = match theme {
                            ThemePreference::Light => "light",
                            ThemePreference::Dark => "dark",
                            ThemePreference::System => "system",
                        };
                        if let Err(e) = std::fs::write(theme_file(&self.dir), json!({ "theme": name }).to_string()) {
                            self.say(format!("Không lưu được giao diện: {e}"), true);
                        }
                    }
                });
            });
        });
        if discard {
            let saved = self.settings.saved.clone();
            self.settings.take(&saved);
        }
        if save {
            self.save_settings();
        }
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
                    app.say("Đã lưu.", false);
                }
                Err(e) => app.say(e, true),
            }
        });
    }
}
