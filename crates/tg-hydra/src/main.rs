//! `tg-hydra`: the local server and the commands around it.
mod logs;

use clap::{Parser, Subcommand, ValueEnum};
use hydra_core::app::App;
use hydra_core::config::{self, Config};
use hydra_core::db::Db;
use hydra_core::kiro::{Kiro, Places};
use hydra_core::lifecycle::{self, Found, find};
use hydra_core::{claude, secrets, server};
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
    let kiro = client.call("GET", "/api/kiro", None)?;
    match kiro["problem"].as_str() {
        Some(problem) => println!("\n{problem}\nBước tiếp theo: tg-hydra key set"),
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
            let way = if text(&k, "signIn") == "ide" {
                "Kiro IDE"
            } else {
                "API key"
            };
            println!(
                "Kiro         {way}: {}",
                k["problem"].as_str().unwrap_or("đã có đăng nhập")
            );
        }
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

fn key(dir: &Path, command: Key) -> Outcome {
    let client = Client::new(dir)?;
    match command {
        Key::Set => {
            // Piped input works too; the key is never an argument, which other programs could see.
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
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": key.trim() })))?;
            println!("Đã lưu. Kiểm tra thử: tg-hydra key test");
        }
        Key::Remove => {
            client.call("PUT", "/api/kiro", Some(json!({ "apiKey": "" })))?;
            println!("Đã xoá API key.");
        }
        Key::Test { chat } => {
            let u = client.call("GET", "/api/usage", None)?;
            println!(
                "Kiro nhận đăng nhập này. Gói: {}",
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
