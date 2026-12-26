//! Talking to the local server from the window: every call runs on its own thread and its
//! answer is picked up by the next frame, so the window never waits.
use eframe::egui;
use hydra_core::config::Config;
use hydra_core::lifecycle::{self, Found};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

pub type Answer = Result<Value, String>;

/// A server that is up, and how to call it.
#[derive(Clone)]
pub struct Api {
    pub config: Arc<Config>,
    ctx: egui::Context,
}
impl Api {
    pub fn call(&self, method: &'static str, path: &str, body: Option<Value>) -> Receiver<Answer> {
        let (tx, rx) = channel();
        let (config, ctx, path) = (self.config.clone(), self.ctx.clone(), path.to_owned());
        std::thread::spawn(move || {
            let _ = tx.send(call(&config, method, &path, body));
            ctx.request_repaint();
        });
        rx
    }
    /// Like `call`, for an answer that is text.
    pub fn text(&self, path: &str) -> Receiver<Result<String, String>> {
        let (tx, rx) = channel();
        let (config, ctx, path) = (self.config.clone(), self.ctx.clone(), path.to_owned());
        std::thread::spawn(move || {
            let _ = tx.send(raw(&config, "GET", &path, ""));
            ctx.request_repaint();
        });
        rx
    }
}
fn raw(config: &Config, method: &str, path: &str, body: &str) -> Result<String, String> {
    let wait = Duration::from_secs(60);
    let (status, text) = lifecycle::call(config.port, method, path, &config.key, body, wait)
        .map_err(|e| format!("Can't reach the local server: {e}"))?;
    if status < 300 {
        return Ok(text);
    }
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    let message = v.pointer("/error/message").and_then(Value::as_str);
    Err(message.map_or_else(|| format!("Server error: HTTP {status}."), str::to_owned))
}
fn call(config: &Config, method: &str, path: &str, body: Option<Value>) -> Answer {
    let text = raw(config, method, path, &body.map(|b| b.to_string()).unwrap_or_default())?;
    serde_json::from_str(&text).map_err(|e| format!("Can't read the server's reply: {e}"))
}

/// What the background thread tells the window.
pub enum Event {
    Starting,
    Ready(Api),
    /// Not running: why, in words for the user.
    Down(String),
    /// The log stream (re)started: older rows are about to come again.
    Row(Value),
    /// The way out was changed, maybe by the command line.
    Connections,
}

/// Starts the server, follows its log, and notices when it goes away or comes back.
/// Send on the returned channel to start it again.
pub fn watch(dir: PathBuf, ctx: egui::Context) -> (Receiver<Event>, Sender<()>) {
    let (tx, rx) = channel();
    let (restart, wanted) = channel();
    std::thread::spawn(move || {
        let send = |e: Event| {
            let alive = tx.send(e).is_ok();
            ctx.request_repaint();
            alive
        };
        let mut start = true;
        loop {
            if start {
                send(Event::Starting);
                if let Err(e) = ensure(&dir) {
                    send(Event::Down(e));
                }
            }
            start = false;
            let up = Config::load(&dir)
                .ok()
                .flatten()
                .filter(|c| matches!(lifecycle::find(c), Found::Ours { .. }));
            if let Some(config) = up {
                let config = Arc::new(config);
                send(Event::Ready(Api {
                    config: config.clone(),
                    ctx: ctx.clone(),
                }));
                let _ = lifecycle::follow(&config, 300, true, |v| match v["type"].as_str() {
                    Some("request") => send(Event::Row(v["request"].clone())),
                    Some("connections") => send(Event::Connections),
                    _ => true,
                });
                if !send(Event::Down("Server stopped.".into())) {
                    return;
                }
            }
            // It comes back by itself when Claude Code starts it.
            if wanted.recv_timeout(Duration::from_secs(1)).is_ok() {
                start = true;
            }
        }
    });
    (rx, restart)
}

/// The server program lies next to this one; it copies itself to its own folder.
fn ensure(dir: &Path) -> Result<(), String> {
    let name = format!("tg-hydra{}", std::env::consts::EXE_SUFFIX);
    let here = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(name);
    let program = if here.is_file() {
        here
    } else {
        lifecycle::installed_path(dir)
    };
    let mut command = Command::new(&program);
    command
        .args(["ensure", "--install"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let out = command
        .output()
        .map_err(|e| format!("Can't run {}: {e}", program.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    Err(text.trim().trim_start_matches("tg-hydra: ").to_owned())
}

/// One GET the window shows: the last good answer stays while a new one is on its way.
#[derive(Default)]
pub struct Load {
    pub value: Option<Arc<Value>>,
    pub error: Option<String>,
    path: String,
    pending: Option<Receiver<Answer>>,
}
impl Load {
    /// Call once per frame. Fetches when `path` changed or `refresh` was called.
    pub fn show(&mut self, api: &Api, path: &str) -> Option<Arc<Value>> {
        if self.path != path {
            self.path = path.to_owned();
            self.pending = Some(api.call("GET", path, None));
        }
        if let Some(answer) = self.pending.as_ref().and_then(|p| p.try_recv().ok()) {
            self.pending = None;
            match answer {
                Ok(v) => (self.value, self.error) = (Some(Arc::new(v)), None),
                Err(e) => self.error = Some(e),
            }
        }
        self.value.clone()
    }
    pub fn refresh(&mut self) {
        self.path.clear();
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
}
