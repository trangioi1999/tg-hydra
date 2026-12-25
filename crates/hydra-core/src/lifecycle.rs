//! Starting and finding the server. `ensure` runs before every Claude Code prompt, so its
//! usual path (the server is up) is one small request on this machine.
use crate::config::{Config, private_dir};
use crate::server::{SERVICE, VERSION};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(15);

/// What answers on the configured port.
#[derive(Debug, PartialEq)]
pub enum Found {
    Nothing,
    /// This configuration's server.
    Ours {
        version: String,
        pid: u32,
    },
    /// Another program, or tg-hydra with another configuration.
    Other,
}

/// One blocking HTTP call to this machine; no client library, so `ensure` starts fast.
pub fn call(port: u16, method: &str, path: &str, key: &str, body: &str, wait: Duration) -> io::Result<(u16, String)> {
    exchange(connect(port)?, port, method, path, key, body, wait)
}
/// Whether someone listens is known at once on this machine, except that Windows tries a
/// closed port again for two seconds before it says so.
fn connect(port: u16) -> io::Result<TcpStream> {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    )
}
fn exchange(
    mut s: TcpStream,
    port: u16,
    method: &str,
    path: &str,
    key: &str,
    body: &str,
    wait: Duration,
) -> io::Result<(u16, String)> {
    s.set_read_timeout(Some(wait))?;
    s.set_write_timeout(Some(wait))?;
    let auth = if key.is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {key}\r\n")
    };
    let length = body.len();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Connection: close\r\nContent-Length: {length}\r\n\r\n{body}"
    );
    s.write_all(request.as_bytes())?;
    let mut answer = Vec::new();
    s.take(64 * 1024 * 1024).read_to_end(&mut answer)?;
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.split(' ').nth(1).and_then(|c| c.parse().ok());
    let body = answer
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    Ok((status.ok_or_else(|| io::Error::other("not HTTP"))?, body))
}

/// Follows `/api/logs`: the last `tail` rows, a `ready` mark, then every change. Ends when
/// `each` returns false or the server goes away. A `passive` one does not keep an idle server up.
pub fn follow(config: &Config, tail: u16, passive: bool, mut each: impl FnMut(Value) -> bool) -> io::Result<()> {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, config.port))?;
    // HTTP/1.0: the answer is plain lines until the connection closes.
    let passive = if passive { "&passive=1" } else { "" };
    write!(
        s,
        "GET /api/logs?tail={tail}{passive} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\n\r\n",
        config.port, config.key
    )?;
    for line in io::BufReader::new(s).lines() {
        let line = line?;
        let row = line
            .strip_prefix("data:")
            .and_then(|d| serde_json::from_str(d.trim()).ok());
        if row.is_some_and(|v| !each(v)) {
            break;
        }
    }
    Ok(())
}

pub fn find(config: &Config) -> Found {
    let Ok(stream) = connect(config.port) else {
        return Found::Nothing;
    };
    // `touch` counts as use: a server about to stop for idleness stays.
    let path = "/health?touch=1";
    match exchange(stream, config.port, "GET", path, "", "", Duration::from_secs(2)) {
        Ok((200, body)) => {
            let v: Value = serde_json::from_str(&body).unwrap_or_default();
            let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
            if text("service") == SERVICE && text("keyId") == config.key_id() {
                let pid = v.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
                Found::Ours {
                    version: text("version"),
                    pid,
                }
            } else {
                Found::Other
            }
        }
        // A server that is just closing.
        Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Found::Nothing,
        _ => Found::Other,
    }
}

fn version(v: &str) -> Vec<u32> {
    v.split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

fn busy_port(port: u16) -> io::Error {
    io::Error::other(format!(
        "Port {port} is used by another program. Close it, or change port: tg-hydra setup --port <port>"
    ))
}

/// Makes sure this configuration's server is running. An older idle one is replaced.
pub fn ensure(dir: &Path, exe: &Path) -> io::Result<Config> {
    let config = Config::load_or_create(dir)?;
    match find(&config) {
        Found::Other => return Err(busy_port(config.port)),
        Found::Ours { version: v, .. } if version(&v) >= version(VERSION) => return Ok(config),
        Found::Ours { .. } => {
            // Refused while requests are running: the older server then simply stays.
            if !stop(&config, true)? {
                return Ok(config);
            }
        }
        Found::Nothing => {}
    }
    let mut child = spawn(dir, exe)?;
    let clock = Instant::now();
    let mut ended = None;
    while clock.elapsed() < START_TIMEOUT {
        match find(&config) {
            Found::Ours { .. } => return Ok(config),
            Found::Other if ended.is_some() => return Err(busy_port(config.port)),
            _ => {}
        }
        // Another `ensure` may have won the port; its server then answers shortly.
        if ended.is_none() && child.try_wait()?.is_some() {
            ended = Some(Instant::now());
        }
        if ended.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = log_path(dir);
    let last = std::fs::read_to_string(&log).unwrap_or_default();
    let last = last
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no details")
        .to_owned();
    Err(io::Error::other(format!(
        "tg-hydra couldn't start: {last} (see {})",
        log.display()
    )))
}

pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("server.log")
}

/// Starts the server on its own: it outlives the hook, the terminal and Claude Code.
fn spawn(dir: &Path, exe: &Path) -> io::Result<Child> {
    private_dir(dir)?;
    let log = log_path(dir);
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1024 * 1024) {
        std::fs::rename(&log, dir.join("server.old.log"))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut command = Command::new(exe);
    // Not in the caller's folder, which could then not be removed on Windows.
    command
        .arg("serve")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(options.open(&log)?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    {
        const DETACHED: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, DETACHED);
        keep_own_pipes();
    }
    command
        .spawn()
        .map_err(|e| io::Error::other(format!("Can't run {}: {e}", exe.display())))
}

/// A new process on Windows receives every handle marked as inheritable, among them the pipes
/// this program was given. The server would hold them open, and whoever started the hook
/// would wait for their end until the server stops.
#[cfg(windows)]
fn keep_own_pipes() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        // SAFETY: changes a flag on this process's own handles; an invalid one only fails.
        unsafe { SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Stops the server and waits for the port to be free. False when it refused because
/// requests are running (`if_idle`).
pub fn stop(config: &Config, if_idle: bool) -> io::Result<bool> {
    let body = format!("{{\"ifIdle\":{if_idle}}}");
    let (status, _) = call(
        config.port,
        "POST",
        "/api/shutdown",
        &config.key,
        &body,
        Duration::from_secs(5),
    )?;
    if status == 409 {
        return Ok(false);
    }
    if status != 200 {
        return Err(io::Error::other(format!(
            "The server returned HTTP {status} when asked to stop."
        )));
    }
    let clock = Instant::now();
    while clock.elapsed() < Duration::from_secs(8) {
        if find(config) == Found::Nothing {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Err(io::Error::other("The server didn't stop within 8 seconds."))
}

/// Where the program Claude Code's hook runs is kept: a stable place, whatever happens to
/// the app or the download it came from.
pub fn installed_path(dir: &Path) -> PathBuf {
    dir.join("bin")
        .join(format!("tg-hydra{}", std::env::consts::EXE_SUFFIX))
}
/// Copies this program there. A running copy is moved aside, which Windows allows.
pub fn install(dir: &Path, exe: &Path) -> io::Result<PathBuf> {
    let target = installed_path(dir);
    let same = |a: &Path, b: &Path| {
        std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).ok() == Some(a))
    };
    // A server can outlive the file it was started from (a download that was moved).
    if !exe.is_file() && target.is_file() {
        return Ok(target);
    }
    if same(exe, &target) || (target.is_file() && std::fs::read(exe)? == std::fs::read(&target)?) {
        return Ok(target);
    }
    let bin = dir.join("bin");
    private_dir(dir)?;
    std::fs::create_dir_all(&bin)?;
    for old in std::fs::read_dir(&bin)?
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("old-"))
    {
        let _ = std::fs::remove_file(old.path());
    }
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let fresh = bin.join(format!("new-{unique}"));
    std::fs::copy(exe, &fresh)?;
    if target.exists() {
        std::fs::rename(&target, bin.join(format!("old-{unique}")))?;
    }
    std::fs::rename(&fresh, &target)?;
    let _ = std::fs::remove_file(bin.join(format!("old-{unique}")));
    Ok(target)
}

/// Gives Claude Desktop a configuration that uses this server.
pub fn connect_desktop(dir: &Path, config: &Config, models: &[String]) -> io::Result<()> {
    let program = install(dir, &std::env::current_exe()?)?;
    let places = crate::desktop::Places::on_this_machine()?;
    crate::desktop::connect(&places, dir, config, models, &program)
}

/// Points Claude Code at this server and adds the hooks that start it.
pub fn connect_claude(dir: &Path, config: &Config, models: &[String]) -> io::Result<bool> {
    let program = install(dir, &std::env::current_exe()?)?;
    let command = crate::claude::hook_command(&program);
    crate::claude::connect(&crate::claude::settings_path()?, dir, config, models, &command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_whose_file_was_moved_away_uses_the_installed_copy() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("download");
        std::fs::write(&exe, "program").unwrap();
        let data = dir.path().join("hydra");
        let installed = install(&data, &exe).unwrap();
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(install(&data, &exe).unwrap(), installed);
        // With no copy either there is nothing to go on with.
        std::fs::remove_file(&installed).unwrap();
        assert!(install(&data, &exe).is_err());
    }
}
