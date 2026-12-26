//! What belongs to the window and not to the server: kept in `app.json`.
use crate::format::text;
use crate::theme::{Scheme, set_scheme};
use eframe::egui::{self, ThemePreference};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Prefs {
    pub theme: ThemePreference,
    pub scheme: Scheme,
    /// Closing the window ends the app instead of leaving it in the background.
    pub close_quits: bool,
    /// The user has been told that a closed window keeps running, and how to get it back.
    pub close_explained: bool,
}

impl Prefs {
    fn read(v: &Value) -> Prefs {
        Prefs {
            theme: match text(v, "theme") {
                "light" => ThemePreference::Light,
                "dark" => ThemePreference::Dark,
                _ => ThemePreference::System,
            },
            scheme: Scheme::from_str(text(v, "scheme")),
            close_quits: v["closeQuits"] == true,
            close_explained: v["closeExplained"] == true,
        }
    }
    fn to_json(self) -> Value {
        let theme = match self.theme {
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
            ThemePreference::System => "system",
        };
        json!({ "theme": theme, "scheme": self.scheme.as_str(),
            "closeQuits": self.close_quits, "closeExplained": self.close_explained })
    }
    pub fn load(dir: &Path) -> Prefs {
        let saved = std::fs::read_to_string(dir.join("app.json")).unwrap_or_default();
        Prefs::read(&serde_json::from_str(&saved).unwrap_or_default())
    }
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::write(dir.join("app.json"), self.to_json().to_string())
    }
    pub fn apply(&self, ctx: &egui::Context) {
        set_scheme(ctx, self.scheme);
        ctx.set_theme(self.theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_a_restart_and_old_files_still_read() {
        let old = Prefs::read(&json!({ "theme": "dark", "scheme": "warm" }));
        assert_eq!((old.theme, old.scheme), (ThemePreference::Dark, Scheme::Warm));
        assert!(!old.close_quits && !old.close_explained);
        let new = Prefs {
            close_quits: true,
            close_explained: true,
            ..old
        };
        assert_eq!(Prefs::read(&new.to_json()), new);
    }
}
