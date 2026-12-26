//! `tg-hydra`: the local server and the commands around it.
mod logs;

use clap::{Parser, Subcommand, ValueEnum};
use hydra_core::app::App;
use hydra_core::config::{self, Config};
use hydra_core::db::Db;
use hydra_core::kiro::{Kiro, Places};
use hydra_core::lifecycle::{self, Found, find};
use hydra_core::{claude, desktop, secrets, server};
use serde_json::{Value, json};
use std::error::Error;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

type Outcome<T = ()> = Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(
    name = "tg-hydra",
    version,
    about = "Use Claude Code with Kiro through a server on your computer"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Connect Claude Code to tg-hydra: typing `claude` starts the server
    Setup {
        /// Local server port
        #[arg(long)]
        port: Option<u16>,
        /// Replace this computer's key, if someone else may have seen it. Restart open Claude sessions afterwards
        #[arg(long)]
        new_key: bool,
    },
    /// Disconnect Claude Code and restore settings.json
    Uninstall,
    /// Start the server if it isn't running (Claude Code calls this)
    Ensure {
        /// Copy the program to tg-hydra's folder first (used by the desktop app)
        #[arg(long, hide = true)]
        install: bool,
    },
    /// Start the server
    Start,
    /// Stop the server
    Stop,
    /// Show the server, Kiro sign-in and mode
    Status,
    /// Show the request log
    Logs(logs::Args),
    /// Show or edit Kiro accounts
    Account {
        #[command(subcommand)]
        command: Option<Account>,
    },
    /// Connect Claude Desktop to tg-hydra
    Desktop {
        /// Leave empty to show the status
        switch: Option<Switch>,
    },
    /// Start the server and print this computer's key (Claude Desktop calls this)
    #[command(name = desktop::KEY_COMMAND, hide = true)]
    DesktopKey,
    /// Kiro API key
    Key {
        #[command(subcommand)]
        command: Key,
    },
    /// Show or change the mode
    Mode {
        mode: Option<Mode>,
        /// Name of a saved proxy or gateway ("system" is the system proxy)
        name: Option<String>,
    },
    /// Open the desktop app
    Open,
    #[command(hide = true)]
    Serve,
}

#[derive(Subcommand)]
enum Account {
    /// Add an account to the end of the list
    Add {
        kind: Kind,
        /// A name to tell accounts apart
        #[arg(long)]
        name: Option<String>,
    },
    /// Use this account first
    First { name: String },
    /// Turn an account back on
    On { name: String },
    /// Turn an account off but keep it in the list
    Off { name: String },
    /// Delete an account and its saved key
    Remove { name: String },
}
#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    /// API key, entered in the next step
    Key,
    /// Kiro IDE sign-in on this computer
    Ide,
    /// Kiro CLI sign-in on this computer
    Cli,
}
#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
enum Key {
    /// Enter an API key and save it in the system keychain
    Set,
    /// Check the sign-in, plan and credits (uses no credits)
    Test {
        /// Also send Kiro a short question (uses a few credits)
        #[arg(long)]
        chat: bool,
    },
    /// Delete the saved API key
    Remove,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    /// Straight to Kiro
    Local,
    /// To Kiro through a proxy
    Proxy,
    /// Through another gateway
    Gateway,
    /// Claude Code doesn't use tg-hydra
    Off,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // `tg-hydra logs | head` ends quietly, like other commands. The server keeps Rust's
    // way: a client that leaves is an error to handle, not the end of the process.
    #[cfg(unix)]
    if !matches!(cli.command, Cmd::Serve) {
        // SAFETY: restores the default signal action before any thread exists.
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    }
    let ensure = matches!(cli.command, Cmd::Ensure { .. });
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tg-hydra: {e}");
            // From a hook, 2 blocks the prompt. Only when something else holds the port: Claude
            // Code would send it the prompt and the key.
            let taken = e
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse);
            ExitCode::from(if ensure && taken { 2 } else { 1 })
        }
    }
}

/// The program that serves: the installed copy, so the keychain always sees the same one.
fn program(dir: &Path) -> Outcome<PathBuf> {
    let installed = lifecycle::installed_path(dir);
    Ok(if installed.is_file() {
        installed
    } else {
        std::env::current_exe()?
    })
}
/// A running server and how to call it.
struct Client(Config);
impl Client {
    fn new(dir: &Path) -> Outcome<Client> {
        Ok(Client(lifecycle::ensure(dir, &program(dir)?)?))
    }
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Outcome<Value> {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let wait = Duration::from_secs(200);
        let (status, text) = lifecycle::call(self.0.port, method, path, &self.0.key, &body, wait)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        if status < 300 {
            return Ok(v);
        }
        let message = v.pointer("/error/message").and_then(Value::as_str);
        Err(message
            .map_or_else(|| format!("Server error: HTTP {status}."), str::to_owned)
            .into())
    }
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn run(command: Cmd) -> Outcome {
    let dir = config::data_dir()?;
    match command {
        Cmd::Serve => return serve(dir),
        Cmd::Ensure { install } => {
            let program = if install {
                lifecycle::install(&dir, &std::env::current_exe()?)?
            } else {
                program(&dir)?
            };
            lifecycle::ensure(&dir, &program)?;
        }
        Cmd::Setup { port, new_key } => setup(&dir, port, new_key)?,
        Cmd::Uninstall => {
            let path = claude::settings_path()?;
            if claude::disconnect(&dir)? {
                println!(
                    "Removed from {}. New Claude sessions connect as before.",
                    path.display()
                );
            } else {
                println!("Claude Code is not connected to tg-hydra.");
            }
            if desktop::disconnect(&dir)? {
                println!("Removed from Claude Desktop. Quit and reopen it to apply.");
            }
            println!(
                "Your data is still in {}. Delete that folder if you no longer need it.",
                dir.display()
            );
        }
        Cmd::Start => {
            let c = Client::new(&dir)?;
            println!("tg-hydra is running: {}", c.0.base_url());
        }
        Cmd::Stop => match Config::load(&dir)? {
            Some(c) if matches!(find(&c), Found::Ours { .. }) => {
                lifecycle::stop(&c, false)?;
                println!("Stopped.");
            }
            _ => println!("tg-hydra is not running."),
        },
        Cmd::Status => status(&dir)?,
        Cmd::Logs(args) => logs::show(&Client::new(&dir)?.0, &args)?,
        Cmd::Key { command } => key(&dir, command)?,
        Cmd::Account { command } => account(&dir, command)?,
        Cmd::Desktop { switch } => connect_desktop(&dir, switch)?,
        Cmd::DesktopKey => println!("{}", Client::new(&dir)?.0.key),
        Cmd::Mode { mode, name } => set_mode(&dir, mode, name)?,
        Cmd::Open => open_app()?,
    }
    Ok(())
}

fn setup(dir: &Path, port: Option<u16>, new_key: bool) -> Outcome {
    let mut config = Config::load_or_create(dir)?;
    let port = port.unwrap_or(config.port);
    if new_key || port != config.port {
        if matches!(find(&config), Found::Ours { .. }) {
            lifecycle::stop(&config, false)?;
        }
        config.port = port;
        if new_key {
            config.key = config::new_key();
        }
        config.save(dir)?;
    }
    let program = lifecycle::install(dir, &std::env::current_exe()?)?;
    let client = Client(lifecycle::ensure(dir, &program)?);
    // The server edits Claude Code's settings, as when a mode is chosen in the app.
    let c = client.call("GET", "/api/connections", None)?;
    let c = client.call("PUT", "/api/connections", Some(json!({ "mode": c["mode"], "id": "" })))?;
    println!("Claude Code is connected to tg-hydra ({}).", client.0.base_url());
    println!("  Edited {} (a backup was kept)", text(&c, "claudeSettings"));
    // Its address may have changed with the port.
    if desktop::wanted(dir) {
        client.call("PUT", "/api/desktop", Some(json!({ "on": true })))?;
    }
    let kiro = client.call("GET", "/api/kiro", None)?;
    match kiro["problem"].as_str() {
        Some(problem) => {
            println!("\n{problem}\nNext: tg-hydra key set (or use an existing sign-in: tg-hydra account add cli)")
        }
        None => println!("Open a new Claude session to use it."),
    }
    Ok(())
}

fn status(dir: &Path) -> Outcome {
    let Some(config) = Config::load(dir)? else {
        println!("Not set up. Run: tg-hydra setup");
        return Ok(());
    };
    let connected = claude::connected(dir, &config);
    println!(
        "Claude Code  {}",
        if connected {
            "uses tg-hydra"
        } else {
            "doesn't use tg-hydra (run: tg-hydra setup)"
        }
    );
    match find(&config) {
        Found::Nothing => println!("Server       off, starts when you use Claude"),
        Found::Other => println!("Server       port {} is used by another program", config.port),
        Found::Ours { version, pid, .. } => {
            println!(
                "Server       running, {} (version {version}, pid {pid})",
                config.base_url()
            );
            let client = Client(config);
            let c = client.call("GET", "/api/connections", None)?;
            println!("Mode         {}", describe(&c));
            let k = client.call("GET", "/api/kiro", None)?;
            print_accounts(&k);
            let d = client.call("GET", "/api/desktop", None)?;
            if d["connected"] == true {
                println!("Desktop      Claude Desktop uses tg-hydra");
            }
        }
    }
    Ok(())
}
fn print_accounts(k: &Value) {
    let list = k["accounts"].as_array().into_iter().flatten();
    for (i, a) in list.enumerate() {
        let state = if a["off"] == true {
            "off"
        } else {
            a["problem"].as_str().or(a["restReason"].as_str()).unwrap_or("ready")
        };
        let kind = match text(a, "kind") {
            "ide" => "Kiro IDE",
            "cli" => "Kiro CLI",
            _ => "API key",
        };
        let head = if i == 0 { "Account" } else { "" };
        println!("{head:<12} {}. {} ({kind}): {state}", i + 1, text(a, "name"));
    }
    if k["accounts"].as_array().is_none_or(Vec::is_empty) {
        println!("Accounts     none. Add one: tg-hydra account add key");
    }
}

fn account(dir: &Path, command: Option<Account>) -> Outcome {
    let client = Client::new(dir)?;
    let accounts = client.call("GET", "/api/kiro", None)?;
    let list = accounts["accounts"].as_array().cloned().unwrap_or_default();
    let find = |name: &str| {
        let found = list
            .iter()
            .find(|a| text(a, "name").to_lowercase() == name.to_lowercase());
        found
            .cloned()
            .ok_or_else(|| format!("No account named “{name}”. See the list: tg-hydra account"))
    };
    let turn = |name: &str, off: bool| -> Outcome {
        let mut a = find(name)?;
        a["off"] = json!(off);
        client.call("POST", "/api/kiro/accounts", Some(json!({ "entry": a })))?;
        Ok(())
    };
    match command {
        None => {}
        Some(Account::Add { kind, name }) => {
            let (kind, key) = match kind {
                Kind::Key => ("apiKey", Some(read_key()?)),
                Kind::Ide => ("ide", None),
                Kind::Cli => ("cli", None),
            };
            let entry = json!({ "kind": kind, "name": name.unwrap_or_default() });
            client.call(
                "POST",
                "/api/kiro/accounts",
                Some(json!({ "entry": entry, "apiKey": key })),
            )?;
        }
        Some(Account::First { name }) => {
            let first = find(&name)?["id"].clone();
            let rest = list.iter().map(|a| a["id"].clone()).filter(|id| *id != first);
            let ids: Vec<Value> = std::iter::once(first.clone()).chain(rest).collect();
            client.call("POST", "/api/kiro/order", Some(json!({ "ids": ids })))?;
        }
        Some(Account::On { name }) => turn(&name, false)?,
        Some(Account::Off { name }) => turn(&name, true)?,
        Some(Account::Remove { name }) => {
            let id = find(&name)?;
            client.call("DELETE", &format!("/api/kiro/accounts/{}", text(&id, "id")), None)?;
        }
    }
    print_accounts(&client.call("GET", "/api/kiro", None)?);
    Ok(())
}

fn connect_desktop(dir: &Path, switch: Option<Switch>) -> Outcome {
    let client = Client::new(dir)?;
    let body = switch.map(|s| json!({ "on": matches!(s, Switch::On) }));
    let method = if body.is_some() { "PUT" } else { "GET" };
    let changed = body.is_some();
    let d = client.call(method, "/api/desktop", body)?;
    println!(
        "Claude Desktop {}.",
        match (d["installed"] == true, d["connected"] == true) {
            (_, true) => "uses tg-hydra",
            (true, false) => "doesn't use tg-hydra",
            (false, false) => "not installed",
        }
    );
    if changed {
        println!("Quit Claude Desktop fully (including the tray icon) and reopen it to apply.");
    }
    Ok(())
}

fn describe(c: &Value) -> String {
    let name = |list: &str, id: &str| {
        let found = c[list].as_array().into_iter().flatten().find(|e| text(e, "id") == id);
        found.map_or(id.to_owned(), |e| text(e, "name").to_owned())
    };
    match text(c, "mode") {
        "proxy" => format!("through proxy {}", name("proxies", text(c, "proxy"))),
        "gateway" => format!("through gateway {}", name("gateways", text(c, "gateway"))),
        _ => "straight to Kiro".into(),
    }
}

fn set_mode(dir: &Path, mode: Option<Mode>, name: Option<String>) -> Outcome {
    let client = Client::new(dir)?;
    let c = client.call("GET", "/api/connections", None)?;
    let Some(mode) = mode else {
        let off = if c["connected"] == true {
            ""
        } else {
            " (Claude Code isn't using tg-hydra)"
        };
        println!("Mode: {}{off}", describe(&c));
        for (list, label) in [("proxies", "proxy"), ("gateways", "gateway")] {
            for e in c[list].as_array().into_iter().flatten() {
                println!("  {label:<8} {}  {}", text(e, "name"), text(e, "url"));
            }
        }
        return Ok(());
    };
    let (key, list) = match mode {
        Mode::Local => ("local", ""),
        Mode::Off => ("off", ""),
        Mode::Proxy => ("proxy", "proxies"),
        Mode::Gateway => ("gateway", "gateways"),
    };
    let id = match name {
        None => String::new(),
        Some(n) if n == "system" && key == "proxy" => n,
        Some(n) => {
            let entries = c[list].as_array().into_iter().flatten();
            let found = entries
                .into_iter()
                .find(|e| text(e, "name").to_lowercase() == n.to_lowercase() || text(e, "id") == n);
            let found = found.ok_or_else(|| format!("No {key} named “{n}”. See the list: tg-hydra mode"))?;
            text(found, "id").to_owned()
        }
    };
    let c = client.call("PUT", "/api/connections", Some(json!({ "mode": key, "id": id })))?;
    if key == "off" {
        println!("Off. New Claude sessions won't use tg-hydra.");
    } else {
        println!("From the next request: {}", describe(&c));
    }
    Ok(())
}

/// Piped input works too; the key is never an argument, which other programs could see.
fn read_key() -> Outcome<String> {
    let key = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Paste your Kiro API key (hidden): ")?
    } else {
        let mut key = String::new();
        std::io::stdin().take(10_000).read_to_string(&mut key)?;
        key
    };
    if key.trim().is_empty() {
        return Err("No key entered.".into());
    }
    Ok(key.trim().to_owned())
}

fn key(dir: &Path, command: Key) -> Outcome {
    let client = Client::new(dir)?;
    match command {
        Key::Set => {
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": read_key()? })))?;
            println!("Saved. Test it: tg-hydra key test");
        }
        Key::Remove => {
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": "" })))?;
            println!("API key deleted.");
        }
        Key::Test { chat } => {
            let u = client.call("GET", "/api/usage", None)?;
            println!(
                "Kiro accepted this sign-in ({}). Plan: {}",
                text(&u, "account"),
                u["plan"].as_str().unwrap_or("unknown")
            );
            for c in u["credits"].as_array().into_iter().flatten() {
                println!(
                    "  {}: {:.2} / {:.0}",
                    text(c, "label"),
                    c["used"].as_f64().unwrap_or(0.0),
                    c["limit"].as_f64().unwrap_or(0.0)
                );
            }
            if chat {
                let s = client.call("GET", "/api/settings", None)?;
                let models = s["settings"]["models"].as_array().cloned().unwrap_or_default();
                let small = models.iter().find(|m| m.as_str().is_some_and(|m| m.contains("haiku")));
                let body = json!({ "model": small.or(models.first()), "max_tokens": 50,
                    "messages": [{ "role": "user", "content": "Reply with one word: ok" }] });
                let a = client.call("POST", "/v1/messages", Some(body))?;
                println!(
                    "Kiro replied: {}",
                    a["content"][0]["text"].as_str().unwrap_or("(empty)").trim()
                );
            }
        }
    }
    Ok(())
}

/// The desktop app, found next to this program or where its installer puts it.
fn open_app() -> Outcome {
    let name = format!("tg-hydra-app{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()?.with_file_name(name);
    let mut command = if beside.is_file() {
        std::process::Command::new(beside)
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.args(["-a", "TG Hydra"]);
        c
    } else {
        std::process::Command::new("tg-hydra-app")
    };
    let started = command.stdin(std::process::Stdio::null()).spawn();
    started.map_err(|e| format!("Couldn't open TG Hydra: {e}"))?;
    Ok(())
}

fn serve(dir: PathBuf) -> Outcome {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .init();
    // The terminal that started it may close.
    #[cfg(unix)]
    // SAFETY: setting a signal to "ignore" before any thread exists.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    let config = Config::load_or_create(&dir)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async {
        // The port decides which of several servers started at once stays.
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                let c = config.clone();
                let found = tokio::task::spawn_blocking(move || find(&c)).await?;
                if matches!(found, Found::Ours { .. }) {
                    return Ok(());
                }
                return Err(format!("port {} is used by another program", config.port).into());
            }
            Err(e) => return Err(format!("can't open port {}: {e}", config.port).into()),
        };
        let store: Arc<dyn secrets::Secrets> = Arc::from(secrets::open(&dir));
        let kiro = Kiro::new(store.clone(), Places::on_this_machine()?);
        let db = Db::open(&dir.join("hydra.db"))?;
        let app = App::new(dir, config, db, store, kiro)?;
        tracing::info!("tg-hydra {} on {}", server::VERSION, app.config.base_url());
        let stop = app.shutdown.clone();
        tokio::spawn(async move {
            stop_signal().await;
            stop.cancel();
        });
        server::run(app, listener).await?;
        Ok(())
    })
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
