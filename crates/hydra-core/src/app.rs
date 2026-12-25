//! State shared by all requests of one server.
use crate::accounts::Accounts;
use crate::cache::{Cache, Locks};
use crate::config::Config;
use crate::db::{Db, now_ms};
use crate::error::{Result, err};
use crate::kiro::Kiro;
use crate::live::{LiveOutput, Trace};
use crate::routes::{Connections, ProxyEntry};
use crate::secrets::Secrets;
use crate::settings::Settings;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// A turn that waits for a tool result (or for the user to allow the tool) counts as open
/// for this long, so the server is still there when the answer comes.
const OPEN_TURN_MS: i64 = 12 * 3_600_000;

/// A request being served.
#[derive(Clone)]
pub struct Running {
    pub trace: Arc<Mutex<Trace>>,
    pub live: Arc<Mutex<LiveOutput>>,
    pub cancel: CancellationToken,
}

pub struct App {
    pub dir: PathBuf,
    pub config: Config,
    pub db: Db,
    pub secrets: Arc<dyn Secrets>,
    pub kiro: Kiro,
    pub settings: Mutex<Settings>,
    pub connections: Mutex<Connections>,
    pub accounts: Mutex<Accounts>,
    pub running: Mutex<HashMap<String, Running>>,
    pub cache: Cache,
    pub locks: Locks,
    /// Rows of `requests` as they change, for the log screen and `tg-hydra logs`.
    pub events: broadcast::Sender<Value>,
    /// Open log streams: while the app or a dashboard is open the server stays.
    pub viewers: AtomicUsize,
    pub shutdown: CancellationToken,
    clients: Mutex<HashMap<String, reqwest::Client>>,
    minute: Mutex<(i64, i64)>,
    last_used: AtomicI64,
    open_turns: Mutex<HashMap<String, i64>>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
    pub fn new(dir: PathBuf, config: Config, db: Db, secrets: Arc<dyn Secrets>, kiro: Kiro) -> Result<Arc<App>> {
        let settings = db.settings()?;
        let connections = Connections::stored(db.kv("connections")?);
        let accounts = Accounts::stored(db.kv("accounts")?, db.kv("settings")?);
        Ok(Arc::new(App {
            dir,
            config,
            db,
            secrets,
            kiro,
            settings: Mutex::new(settings),
            connections: Mutex::new(connections),
            accounts: Mutex::new(accounts),
            running: Default::default(),
            cache: Default::default(),
            locks: Default::default(),
            events: broadcast::channel(512).0,
            viewers: AtomicUsize::new(0),
            shutdown: CancellationToken::new(),
            clients: Default::default(),
            minute: Default::default(),
            last_used: AtomicI64::new(now_ms()),
            open_turns: Default::default(),
        }))
    }
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    pub fn connections(&self) -> Connections {
        lock(&self.connections).clone()
    }
    /// Changes the connections and saves them; the next request uses the result.
    pub fn change_connections<T>(&self, f: impl FnOnce(&mut Connections) -> Result<T>) -> Result<T> {
        let mut current = lock(&self.connections);
        let mut next = current.clone();
        let out = f(&mut next)?;
        self.db.set_kv("connections", &next.to_json())?;
        *current = next;
        lock(&self.clients).clear();
        drop(current);
        self.connections_changed();
        Ok(out)
    }
    pub fn accounts(&self) -> Accounts {
        lock(&self.accounts).clone()
    }
    /// Changes the Kiro accounts and saves them; the next request uses the result.
    pub fn change_accounts<T>(&self, f: impl FnOnce(&mut Accounts) -> Result<T>) -> Result<T> {
        let mut current = lock(&self.accounts);
        let mut next = current.clone();
        let out = f(&mut next)?;
        self.db.set_kv("accounts", &next.to_json())?;
        *current = next;
        self.kiro.wake();
        Ok(out)
    }
    /// The HTTP client for a way out, reused so connections stay open.
    pub fn client(&self, proxy: Option<&ProxyEntry>) -> Result<reqwest::Client> {
        let key = proxy.map_or_else(String::new, |p| {
            [&p.id, &p.url, &p.username, &p.no_proxy].map(String::as_str).join("\n")
        });
        if let Some(c) = lock(&self.clients).get(&key) {
            return Ok(c.clone());
        }
        let client = crate::routes::client(proxy, self.secrets.as_ref())?;
        lock(&self.clients).insert(key, client.clone());
        Ok(client)
    }
    pub fn rate_limit(&self, max: i64) -> Result<()> {
        let now = now_ms() / 60_000;
        let mut minute = lock(&self.minute);
        if minute.0 != now {
            *minute = (now, 0);
        }
        minute.1 += 1;
        if minute.1 > max {
            return Err(err(
                429,
                "rate_limit",
                format!("Over {max} requests per minute. Wait, or raise the limit in Settings."),
            ));
        }
        Ok(())
    }
    /// Sends the current row of a request to everyone watching the log.
    pub fn publish(&self, id: &str) {
        if self.events.receiver_count() > 0
            && let Ok(Some(row)) = self.db.request(id)
        {
            let _ = self.events.send(log_row(row));
        }
    }

    /// Tells everyone following the log to read the connections again.
    pub fn connections_changed(&self) {
        let _ = self.events.send(json!({ "type": "connections" }));
    }

    pub fn touch(&self) {
        self.last_used.store(now_ms(), Ordering::Relaxed);
    }
    /// Remembers whether a conversation is in the middle of a turn (the answer called tools).
    pub fn turn(&self, key: String, open: bool) {
        let mut turns = lock(&self.open_turns);
        if open {
            turns.insert(key, now_ms());
        } else {
            turns.remove(&key);
        }
    }
    /// Whether nothing needs this server any more.
    pub fn idle_for(&self, ms: i64) -> bool {
        let now = now_ms();
        lock(&self.open_turns).retain(|_, at| now - *at < OPEN_TURN_MS);
        lock(&self.running).is_empty()
            && self.viewers.load(Ordering::Relaxed) == 0
            && lock(&self.open_turns).is_empty()
            && now - self.last_used.load(Ordering::Relaxed) >= ms
    }
}

/// A row for the log: everything but the parts only the detail view needs.
pub fn log_row(mut row: Value) -> Value {
    if let Some(map) = row.as_object_mut() {
        map.shift_remove("steps");
        map.shift_remove("context");
    }
    json!({ "type": "request", "request": row })
}
