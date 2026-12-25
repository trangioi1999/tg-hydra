//! The icon in the notification area (Windows) or menu bar (macOS): what is going on, and a
//! quick change of route without opening the window.
use crate::app::mode_label;
use crate::format::text;
use eframe::egui;
use serde_json::Value;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum Command {
    Show,
    Quit,
    /// Ends the app and the server.
    StopAll,
    Mode(&'static str),
}
enum Event {
    Menu(MenuId),
    Click,
}

pub struct Tray {
    icon: TrayIcon,
    events: Receiver<Event>,
    state: MenuItem,
    show: MenuItem,
    quit: MenuItem,
    stop: MenuItem,
    modes: [(&'static str, CheckMenuItem); 4],
    shown: RefCell<String>,
}

impl Tray {
    /// None when the desktop offers no place for it; closing the window then ends the app.
    pub fn new(ctx: &egui::Context) -> Option<Tray> {
        let state = MenuItem::new("Starting…", false, None);
        let show = MenuItem::new("Open TG Hydra", true, None);
        let quit = MenuItem::new("Quit app, keep server", true, None);
        let stop = MenuItem::new("Quit and stop server", true, None);
        let modes = [
            ("local", "Local"),
            ("proxy", "Proxy"),
            ("gateway", "Gateway"),
            ("off", crate::app::OFF),
        ]
        .map(|(mode, label)| (mode, CheckMenuItem::new(label, true, false, None)));
        let menu = Menu::new();
        let line = PredefinedMenuItem::separator;
        menu.append_items(&[&state, &line()]).ok()?;
        for (_, item) in &modes {
            menu.append(item).ok()?;
        }
        menu.append_items(&[&line(), &show, &line(), &quit, &stop]).ok()?;
        let image = eframe::icon_data::from_png_bytes(include_bytes!("../assets/tray.png")).ok()?;
        let icon = TrayIconBuilder::new()
            .with_icon(tray_icon::Icon::from_rgba(image.rgba, image.width, image.height).ok()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .with_tooltip("TG Hydra")
            .build()
            .ok()?;
        let (tx, events) = channel();
        let (clicks, wake) = (tx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let _ = tx.send(Event::Menu(e.id));
            wake.request_repaint();
        })));
        let wake = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let left = matches!(
                e,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            );
            if left && cfg!(windows) {
                let _ = clicks.send(Event::Click);
                wake.request_repaint();
            }
        }));
        Some(Tray {
            icon,
            events,
            state,
            show,
            quit,
            stop,
            modes,
            shown: RefCell::default(),
        })
    }

    pub fn commands(&self) -> Vec<Command> {
        let read = |event| match event {
            Event::Click => Some(Command::Show),
            Event::Menu(id) if id == *self.show.id() => Some(Command::Show),
            Event::Menu(id) if id == *self.quit.id() => Some(Command::Quit),
            Event::Menu(id) if id == *self.stop.id() => Some(Command::StopAll),
            Event::Menu(id) => self
                .modes
                .iter()
                .find(|(_, item)| id == *item.id())
                .map(|(mode, _)| Command::Mode(mode)),
        };
        self.events.try_iter().filter_map(read).collect()
    }

    /// Shows the present state; called every frame, so it only touches the menu on a change.
    pub fn sync(&self, up: bool, asleep: bool, connections: Option<&Value>) {
        let connected = connections.is_some_and(|c| c["connected"] == true);
        let label = match connections {
            _ if asleep => "Server idle, starts when needed".to_owned(),
            _ if !up => "Server is off".to_owned(),
            Some(c) if connected => mode_label(c),
            Some(_) => "Off, Claude uses Anthropic".into(),
            None => "Starting…".into(),
        };
        let mode = connections.map_or("", |c| if connected { text(c, "mode") } else { "off" });
        let has = |list: &str| connections.is_some_and(|c| c[list].as_array().is_some_and(|l| !l.is_empty()));
        let (proxies, gateways) = (has("proxies"), has("gateways"));
        let now = format!("{label}|{mode}|{up}|{proxies}|{gateways}");
        // A click also ticks the item by itself, so the marks are set again on each change.
        if *self.shown.borrow() == now {
            return;
        }
        self.state.set_text(&label);
        let _ = self.icon.set_tooltip(Some(format!("TG Hydra · {label}")));
        for (name, item) in &self.modes {
            item.set_checked(*name == mode);
            item.set_enabled(up && (*name != "proxy" || proxies) && (*name != "gateway" || gateways));
        }
        *self.shown.borrow_mut() = now;
    }
    /// Marks follow the real state again after a click that changed nothing.
    pub fn reset(&self) {
        self.shown.borrow_mut().clear();
    }
}
