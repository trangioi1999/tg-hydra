//! TG Hydra's window. It only shows and changes what the local server holds; requests keep
//! flowing when it is closed.
#![windows_subsystem = "windows"]

mod api;
mod app;
mod format;
mod pages;
mod theme;
#[cfg(any(windows, target_os = "macos"))]
mod tray;
mod widgets;

use eframe::egui;
use hydra_core::config;
use std::path::Path;

fn main() -> eframe::Result {
    let dir = config::data_dir().unwrap_or_else(|_| std::env::temp_dir().join("tg-hydra"));
    // One window: a second start brings the first to the front.
    let _ = config::private_dir(&dir);
    let show = dir.join("app.show");
    let lock = std::fs::File::create(dir.join("app.lock"));
    if lock
        .as_ref()
        .is_ok_and(|l| matches!(l.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    {
        let _ = std::fs::write(&show, "");
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let viewport = egui::ViewportBuilder::default()
        .with_title("TG Hydra")
        .with_app_id("tg-hydra")
        .with_inner_size([1120.0, 740.0])
        .with_min_inner_size([820.0, 520.0])
        .with_icon(icon);
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "TG Hydra",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            bring_back(cc.egui_ctx.clone(), &show);
            Ok(Box::new(app::Hydra::new(dir, cc.egui_ctx.clone())))
        }),
    )
}

/// Shows the window again when a second start asks for it.
fn bring_back(ctx: egui::Context, file: &Path) {
    let file = file.to_owned();
    let _ = std::fs::remove_file(&file);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            if std::fs::remove_file(&file).is_ok() {
                app::show_window(&ctx);
            }
        }
    });
}
