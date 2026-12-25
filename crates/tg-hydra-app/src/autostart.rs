//! Starting the app, without its window, when the user logs in to this computer.
use std::io;
#[cfg(not(windows))]
use std::path::{Path, PathBuf};

/// Given to the app when the system starts it.
pub const HIDDEN: &str = "--hidden";

#[cfg(target_os = "macos")]
const ID: &str = "io.github.trangioi1999.tg-hydra.login";

/// The file whose presence turns it on.
#[cfg(target_os = "macos")]
fn file() -> io::Result<PathBuf> {
    let home = hydra_core::config::home_dir()?;
    Ok(home.join("Library/LaunchAgents").join(format!("{ID}.plist")))
}
#[cfg(all(unix, not(target_os = "macos")))]
fn file() -> io::Result<PathBuf> {
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = match set.filter(|p| p.is_absolute()) {
        Some(p) => p,
        None => hydra_core::config::home_dir()?.join(".config"),
    };
    Ok(config.join("autostart/tg-hydra.desktop"))
}

/// The server has a process group of its own, so it stays when this job ends.
#[cfg(target_os = "macos")]
fn content(exe: &Path) -> String {
    let exe = exe.display().to_string();
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{ID}</string>
  <key>ProgramArguments</key><array><string>{exe}</string><string>{HIDDEN}</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>AbandonProcessGroup</key><true/>
</dict></plist>
"#
    )
}
#[cfg(all(unix, not(target_os = "macos")))]
fn content(exe: &Path) -> String {
    // Quoting rules of the desktop entry format, whose strings are themselves escaped once.
    let mut path = String::new();
    for c in exe.display().to_string().chars() {
        match c {
            '\\' => path.push_str("\\\\\\\\"),
            '"' | '`' | '$' => path.extend(["\\\\", &c.to_string()]),
            '%' => path.push_str("%%"),
            c => path.push(c),
        }
    }
    format!("[Desktop Entry]\nType=Application\nName=TG Hydra\nExec=\"{path}\" {HIDDEN}\nTerminal=false\n")
}

/// Whether this program, where it lies now, starts at login. An app that was moved shows as
/// off, and turning it on again names the new place.
#[cfg(not(windows))]
pub fn enabled() -> bool {
    let wanted = std::env::current_exe().map(|exe| content(&exe));
    let saved = file().and_then(std::fs::read_to_string);
    matches!((wanted, saved), (Ok(a), Ok(b)) if a == b)
}
#[cfg(not(windows))]
pub fn set(on: bool) -> io::Result<()> {
    let file = file()?;
    if on {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(file, content(&std::env::current_exe()?));
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(windows)]
fn reg(args: &[&str]) -> io::Result<bool> {
    let mut command = std::process::Command::new("reg.exe");
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    Ok(command.args(args).output()?.status.success())
}
#[cfg(windows)]
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
pub fn enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let data = format!("\"{}\" {HIDDEN}", exe.display());
    // `/f` with `/e` finds this exact text.
    reg(&["query", RUN, "/f", &data, "/d", "/e"]).unwrap_or(false)
}
#[cfg(windows)]
pub fn set(on: bool) -> io::Result<()> {
    let command = format!("\"{}\" {HIDDEN}", std::env::current_exe()?.display());
    let done = if on {
        reg(&["add", RUN, "/v", "TG Hydra", "/t", "REG_SZ", "/d", &command, "/f"])?
    } else {
        reg(&["delete", RUN, "/v", "TG Hydra", "/f"])?
    };
    if done {
        Ok(())
    } else {
        Err(io::Error::other("Windows blocked the change to startup apps."))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_login_item_names_the_program_and_is_valid_xml() {
        let text = content(Path::new("/Applications/A & B.app/tg-hydra-app"));
        assert!(text.contains("<string>/Applications/A &amp; B.app/tg-hydra-app</string><string>--hidden</string>"));
    }
}
