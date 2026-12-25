use super::log::{MODES, table};
use super::overview::period_bar;
use crate::api::{Api, Load};
use crate::app::{Ask, Hydra};
use crate::format::{Period, encode, num, number, period};
use crate::widgets::{Icon, Look, icon_button, muted, notice, search_input, segments, title};
use eframe::egui::{Align, Layout, ScrollArea, Ui, vec2};
use serde_json::Value;
use std::sync::mpsc::Receiver;

pub struct History {
    period: Period,
    back: u32,
    mode: Option<&'static str>,
    status: Option<&'static str>,
    search: String,
    page: i64,
    filter: String,
    load: Load,
    export: Option<Receiver<Result<String, String>>>,
}
impl Default for History {
    fn default() -> Self {
        History {
            period: Period::Week,
            back: 0,
            mode: None,
            status: None,
            search: String::new(),
            page: 1,
            filter: String::new(),
            load: Load::default(),
            export: None,
        }
    }
}
impl History {
    pub fn refresh(&mut self) {
        self.load.refresh();
    }
}
const SIZE: i64 = 50;

impl Hydra {
    pub fn page_history(&mut self, ui: &mut Ui, api: &Api) {
        let (mut export, mut clear, mut refresh) = (false, false, false);
        let mut split_bottom = self.log_split_bottom;
        title(ui, "History", "Stored only on this computer.", |ui| {
            clear = icon_button(ui, None, "Clear history", Look::Danger).clicked();
            export = icon_button(ui, Some(Icon::Download), "Export CSV", Look::Normal).clicked();
            refresh = icon_button(ui, Some(Icon::Refresh), "", Look::Normal)
                .on_hover_text("Refresh")
                .clicked();
            segments(
                ui,
                &mut split_bottom,
                &[(true, "Details below"), (false, "Details right")],
            );
        });
        self.log_split_bottom = split_bottom;
        let focus_search = self.focus_search;
        let selected = self.selected_id().map(str::to_owned);
        let h = &mut self.history;
        ui.horizontal_wrapped(|ui| {
            period_bar(ui, &mut h.period, &mut h.back);
        });
        ui.horizontal_wrapped(|ui| {
            segments(ui, &mut h.mode, &MODES);
            segments(
                ui,
                &mut h.status,
                &[
                    (None, "All results"),
                    (Some("ok"), "Success"),
                    (Some("error"), "Failed"),
                ],
            );
            search_input(ui, &mut h.search, "Search model, error or ID", 280.0, focus_search);
        });
        ui.add_space(8.0);
        let mut filter = period(h.period, h.back).0;
        for (key, value) in [
            ("mode", h.mode),
            ("status", h.status),
            ("q", Some(h.search.trim()).filter(|s| !s.is_empty())),
        ] {
            if let Some(v) = value {
                filter += &format!("&{key}={}", encode(v));
            }
        }
        if filter != h.filter {
            (h.filter, h.page) = (filter.clone(), 1);
        }
        if refresh {
            h.load.refresh();
        }
        let data = h
            .load
            .show(api, &format!("/api/requests?{filter}&page={}&pageSize={SIZE}", h.page));
        if export && h.export.is_none() {
            h.export = Some(api.text(&format!("/api/export?{filter}")));
        }
        let exported = h.export.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(e) = &h.load.error {
            notice(ui, e, true);
        }
        let mut open = None;
        if let Some(d) = &data {
            let total = num(d, "total") as i64;
            let pages = ((total + SIZE - 1) / SIZE).max(1);
            ui.allocate_ui(vec2(ui.available_width(), ui.available_height() - 40.0), |ui| {
                ScrollArea::vertical()
                    .id_salt("history")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let rows: Vec<&Value> = d["items"].as_array().into_iter().flatten().collect();
                        open = table(ui, "history", &rows, false, selected.as_deref());
                    });
            });
            ui.horizontal(|ui| {
                muted(ui, format!("{} requests", number(total as f64, 0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(h.page < pages, |ui| {
                        if icon_button(ui, Some(Icon::Right), "", Look::Normal)
                            .on_hover_text("Next page")
                            .clicked()
                        {
                            h.page += 1;
                        }
                    });
                    muted(ui, format!("Page {} of {pages}", h.page));
                    ui.add_enabled_ui(h.page > 1, |ui| {
                        if icon_button(ui, Some(Icon::Left), "", Look::Normal)
                            .on_hover_text("Previous page")
                            .clicked()
                        {
                            h.page -= 1;
                        }
                    });
                });
            });
        }
        if let Some(result) = exported {
            self.history.export = None;
            match result.and_then(|csv| save(&csv)) {
                Ok(path) => self.say(format!("Saved to {path}"), false),
                Err(e) => self.say(e, true),
            }
        }
        if let Some(id) = open {
            self.open(&id);
        }
        if clear {
            self.ask_clear();
        }
    }

    pub fn ask_clear(&mut self) {
        self.ask = Some(Ask {
            title: "Clear all history?".into(),
            text: "Deletes requests and saved content. Usage totals stay. This can't be undone.".into(),
            yes: "Clear history",
            danger: true,
            then: Box::new(|app| {
                app.run("DELETE", "/api/requests", None, |app, r| match r {
                    Ok(v) => {
                        app.rows.retain(|r| r["status"] == 0);
                        app.history.load.refresh();
                        app.say(format!("Requests deleted: {}.", number(num(&v, "deleted"), 0)), false);
                    }
                    Err(e) => app.say(e, true),
                });
            }),
        });
    }
}

/// Into the Downloads folder, without replacing an earlier export.
fn save(csv: &str) -> Result<String, String> {
    let home = hydra_core::config::home_dir().map_err(|e| e.to_string())?;
    let folder = Some(home.join("Downloads")).filter(|d| d.is_dir()).unwrap_or(home);
    let file = folder.join(format!("tg-hydra-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&file, csv).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
    Ok(file.display().to_string())
}
