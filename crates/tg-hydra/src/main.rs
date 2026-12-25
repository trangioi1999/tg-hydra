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
    about = "Dùng Claude Code với Kiro qua server chạy ngay trên máy bạn"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Nối Claude Code vào tg-hydra: gõ `claude` là server tự bật
    Setup {
        /// Cổng của server trên máy này
        #[arg(long)]
        port: Option<u16>,
    },
    /// Gỡ khỏi Claude Code, trả settings.json về như cũ
    Uninstall,
    /// Bật server nếu chưa chạy (Claude Code tự gọi lệnh này)
    Ensure {
        /// Chép chương trình vào thư mục của tg-hydra trước (app desktop dùng)
        #[arg(long, hide = true)]
        install: bool,
    },
    /// Bật server
    Start,
    /// Dừng server
    Stop,
    /// Xem trạng thái server, đăng nhập Kiro và cách kết nối
    Status,
    /// Xem log các yêu cầu
    Logs(logs::Args),
    /// Xem hoặc đổi danh sách tài khoản Kiro
    Account {
        #[command(subcommand)]
        command: Option<Account>,
    },
    /// Nối Claude Desktop vào tg-hydra
    Desktop {
        /// Bỏ trống để xem trạng thái
        switch: Option<Switch>,
    },
    /// Bật server rồi in khoá của máy này (Claude Desktop tự gọi lệnh này)
    #[command(name = desktop::KEY_COMMAND, hide = true)]
    DesktopKey,
    /// API key của Kiro
    Key {
        #[command(subcommand)]
        command: Key,
    },
    /// Xem hoặc đổi cách kết nối
    Mode {
        mode: Option<Mode>,
        /// Tên proxy hoặc gateway đã lưu ("system" là proxy của hệ điều hành)
        name: Option<String>,
    },
    /// Mở app desktop
    Open,
    #[command(hide = true)]
    Serve,
}

#[derive(Subcommand)]
enum Account {
    /// Thêm tài khoản vào cuối danh sách
    Add {
        kind: Kind,
        /// Tên để phân biệt các tài khoản
        #[arg(long)]
        name: Option<String>,
    },
    /// Dùng tài khoản này trước
    First { name: String },
    /// Dùng lại tài khoản đã tắt
    On { name: String },
    /// Không dùng tài khoản này, nhưng giữ trong danh sách
    Off { name: String },
    /// Xoá tài khoản và key đã lưu của nó
    Remove { name: String },
}
#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    /// API key, nhập ở bước sau
    Key,
    /// Đăng nhập của Kiro IDE trên máy này
    Ide,
    /// Đăng nhập của Kiro CLI trên máy này
    Cli,
}
#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
enum Key {
    /// Nhập và lưu API key vào Keychain của máy
    Set,
    /// Kiểm tra đăng nhập bằng cách xem gói và credit (không tốn credit)
    Test {
        /// Gửi thêm một câu hỏi ngắn tới Kiro (tốn một ít credit)
        #[arg(long)]
        chat: bool,
    },
    /// Xoá API key đã lưu
    Remove,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    /// Thẳng tới Kiro
    Local,
    /// Tới Kiro qua proxy
    Proxy,
    /// Qua một gateway khác
    Gateway,
    /// Claude Code không đi qua tg-hydra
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
    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tg-hydra: {e}");
            // Never 2: from a hook that would block the prompt.
            ExitCode::from(1)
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
            .map_or_else(|| format!("Server trả lỗi HTTP {status}."), str::to_owned)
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
        Cmd::Setup { port } => setup(&dir, port)?,
        Cmd::Uninstall => {
            let path = claude::settings_path()?;
            if claude::disconnect(&dir)? {
                println!("Đã gỡ khỏi {}. Phiên Claude mới sẽ kết nối như trước.", path.display());
            } else {
                println!("Claude Code chưa được nối vào tg-hydra.");
            }
            if desktop::disconnect(&dir)? {
                println!("Đã gỡ khỏi Claude Desktop. Thoát hẳn rồi mở lại app để áp dụng.");
            }
            println!(
                "Dữ liệu vẫn còn trong {}. Xoá thư mục đó nếu không dùng nữa.",
                dir.display()
            );
        }
        Cmd::Start => {
            let c = Client::new(&dir)?;
            println!("tg-hydra đang chạy: {}", c.0.base_url());
        }
        Cmd::Stop => match Config::load(&dir)? {
            Some(c) if matches!(find(&c), Found::Ours { .. }) => {
                lifecycle::stop(&c, false)?;
                println!("Đã dừng.");
            }
            _ => println!("tg-hydra không chạy."),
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

fn setup(dir: &Path, port: Option<u16>) -> Outcome {
    let mut config = Config::load_or_create(dir)?;
    if let Some(port) = port.filter(|p| *p != config.port) {
        if matches!(find(&config), Found::Ours { .. }) {
            lifecycle::stop(&config, false)?;
        }
        config.port = port;
        config.save(dir)?;
    }
    let program = lifecycle::install(dir, &std::env::current_exe()?)?;
    let client = Client(lifecycle::ensure(dir, &program)?);
    // The server edits Claude Code's settings, as when a mode is chosen in the app.
    let c = client.call("GET", "/api/connections", None)?;
    let c = client.call("PUT", "/api/connections", Some(json!({ "mode": c["mode"], "id": "" })))?;
    println!("Đã nối Claude Code vào tg-hydra ({}).", client.0.base_url());
    println!(
        "  Đã sửa {} (bản cũ được giữ lại để khôi phục)",
        text(&c, "claudeSettings")
    );
    // Its address may have changed with the port.
    if desktop::wanted(dir) {
        client.call("PUT", "/api/desktop", Some(json!({ "on": true })))?;
    }
    let kiro = client.call("GET", "/api/kiro", None)?;
    match kiro["problem"].as_str() {
        Some(problem) => println!(
            "\n{problem}\nBước tiếp theo: tg-hydra key set (hoặc dùng đăng nhập có sẵn: tg-hydra account add cli)"
        ),
        None => println!("Mở phiên Claude mới để dùng."),
    }
    Ok(())
}

fn status(dir: &Path) -> Outcome {
    let Some(config) = Config::load(dir)? else {
        println!("Chưa cài. Chạy: tg-hydra setup");
        return Ok(());
    };
    let connected = claude::connected(dir, &config);
    println!(
        "Claude Code  {}",
        if connected {
            "đi qua tg-hydra"
        } else {
            "không đi qua tg-hydra (chạy: tg-hydra setup)"
        }
    );
    match find(&config) {
        Found::Nothing => println!("Server       đang tắt, tự bật khi dùng Claude"),
        Found::Other => println!("Server       cổng {} đang bị chương trình khác dùng", config.port),
        Found::Ours { version, pid } => {
            println!(
                "Server       đang chạy, {} (bản {version}, pid {pid})",
                config.base_url()
            );
            let client = Client(config);
            let c = client.call("GET", "/api/connections", None)?;
            println!("Kết nối      {}", describe(&c));
            let k = client.call("GET", "/api/kiro", None)?;
            print_accounts(&k);
            let d = client.call("GET", "/api/desktop", None)?;
            if d["connected"] == true {
                println!("Desktop      Claude Desktop đi qua tg-hydra");
            }
        }
    }
    Ok(())
}
fn print_accounts(k: &Value) {
    let list = k["accounts"].as_array().into_iter().flatten();
    for (i, a) in list.enumerate() {
        let state = if a["off"] == true {
            "đang tắt"
        } else {
            a["problem"].as_str().or(a["restReason"].as_str()).unwrap_or("sẵn sàng")
        };
        let kind = match text(a, "kind") {
            "ide" => "Kiro IDE",
            "cli" => "Kiro CLI",
            _ => "API key",
        };
        let head = if i == 0 { "Tài khoản" } else { "" };
        println!("{head:<12} {}. {} ({kind}): {state}", i + 1, text(a, "name"));
    }
    if k["accounts"].as_array().is_none_or(Vec::is_empty) {
        println!("Tài khoản    chưa có. Thêm: tg-hydra account add key");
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
            .ok_or_else(|| format!("Không có tài khoản tên “{name}”. Xem danh sách: tg-hydra account"))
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
            (_, true) => "đi qua tg-hydra",
            (true, false) => "không đi qua tg-hydra",
            (false, false) => "chưa có trên máy này",
        }
    );
    if changed {
        println!("Thoát hẳn Claude Desktop (cả biểu tượng ở khay) rồi mở lại để áp dụng.");
    }
    Ok(())
}

fn describe(c: &Value) -> String {
    let name = |list: &str, id: &str| {
        let found = c[list].as_array().into_iter().flatten().find(|e| text(e, "id") == id);
        found.map_or(id.to_owned(), |e| text(e, "name").to_owned())
    };
    match text(c, "mode") {
        "proxy" => format!("qua proxy {}", name("proxies", text(c, "proxy"))),
        "gateway" => format!("qua gateway {}", name("gateways", text(c, "gateway"))),
        _ => "thẳng tới Kiro".into(),
    }
}

fn set_mode(dir: &Path, mode: Option<Mode>, name: Option<String>) -> Outcome {
    let client = Client::new(dir)?;
    let c = client.call("GET", "/api/connections", None)?;
    let Some(mode) = mode else {
        let off = if c["connected"] == true {
            ""
        } else {
            " (Claude Code đang không đi qua tg-hydra)"
        };
        println!("Đang đi {}{off}", describe(&c));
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
            let found = found.ok_or_else(|| format!("Không có {key} tên “{n}”. Xem danh sách: tg-hydra mode"))?;
            text(found, "id").to_owned()
        }
    };
    let c = client.call("PUT", "/api/connections", Some(json!({ "mode": key, "id": id })))?;
    if key == "off" {
        println!("Đã tắt. Phiên Claude mới sẽ không đi qua tg-hydra.");
    } else {
        println!("Từ yêu cầu tiếp theo: {}", describe(&c));
    }
    Ok(())
}

/// Piped input works too; the key is never an argument, which other programs could see.
fn read_key() -> Outcome<String> {
    let key = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("Dán API key của Kiro (không hiện ra): ")?
    } else {
        let mut key = String::new();
        std::io::stdin().take(10_000).read_to_string(&mut key)?;
        key
    };
    if key.trim().is_empty() {
        return Err("Chưa nhập key.".into());
    }
    Ok(key.trim().to_owned())
}

fn key(dir: &Path, command: Key) -> Outcome {
    let client = Client::new(dir)?;
    match command {
        Key::Set => {
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": read_key()? })))?;
            println!("Đã lưu. Kiểm tra thử: tg-hydra key test");
        }
        Key::Remove => {
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": "" })))?;
            println!("Đã xoá API key.");
        }
        Key::Test { chat } => {
            let u = client.call("GET", "/api/usage", None)?;
            println!(
                "Kiro nhận đăng nhập này ({}). Gói: {}",
                text(&u, "account"),
                u["plan"].as_str().unwrap_or("không rõ")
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
                    "messages": [{ "role": "user", "content": "Trả lời đúng một từ: ok" }] });
                let a = client.call("POST", "/v1/messages", Some(body))?;
                println!(
                    "Kiro trả lời: {}",
                    a["content"][0]["text"].as_str().unwrap_or("(trống)").trim()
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
    started.map_err(|e| format!("Không mở được app TG Hydra: {e}"))?;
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
                return Err(format!("cổng {} đang được chương trình khác dùng", config.port).into());
            }
            Err(e) => return Err(format!("không mở được cổng {}: {e}", config.port).into()),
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
