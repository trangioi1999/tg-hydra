//! Connecting Claude Code: a few entries in its `settings.json`, added and removed at the
//! user's request. Everything else in the file is kept, and removal restores it exactly.
use crate::config::{Config, write_private};
use crate::context::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::io;
use std::path::{Path, PathBuf};

/// Carries our key when Claude Code keeps its own login in `Authorization`.
pub const KEY_HEADER: &str = "x-tg-hydra-key";
const CUSTOM_HEADERS: &str = "ANTHROPIC_CUSTOM_HEADERS";

/// SessionStart covers a new session; UserPromptSubmit brings the server back when it
/// stopped while an open session was idle.
const HOOKS: [&str; 2] = ["SessionStart", "UserPromptSubmit"];
const STATE: &str = "claude.json";
const BACKUP: &str = "settings.json.tg-hydra-backup";

/// What was in the file before, kept in the private data folder.
#[derive(Debug, Serialize, Deserialize)]
struct State {
    path: PathBuf,
    /// The file as it was; null when there was none.
    original: Option<String>,
    /// Digest of what was written: unchanged since then means it can be restored whole.
    written: String,
    /// Our values, to recognise them after other programs edited the file.
    env: Map<String, Value>,
    command: String,
    /// Permissions the file had before it held our key.
    #[serde(default)]
    mode: Option<u32>,
}

/// Permission bits of a file; None where there are none to speak of.
fn mode(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path).ok()?.permissions()).into();
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode & 0o7777))?;
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}
/// Whether other users of this computer may open the file.
fn is_open(mode: Option<u32>) -> bool {
    mode.is_some_and(|m| m & 0o077 != 0)
}

/// Keeps the file with our key private: versions up to 1.0.0 left it as open as it was, and
/// other programs may write it anew. Runs with every `ensure`.
pub fn protect(dir: &Path, config: &Config) -> io::Result<()> {
    let Some(mut s) = state(dir)? else { return Ok(()) };
    let now = mode(&s.path);
    if !is_open(now) || !read(&s.path)?.is_some_and(|t| t.contains(&config.key)) {
        return Ok(());
    }
    if s.mode.is_none() {
        s.mode = now;
        write_private(&dir.join(STATE), serde_json::to_string_pretty(&s)?.as_bytes())?;
    }
    set_mode(&s.path, 0o600)
}

/// `$CLAUDE_CONFIG_DIR/settings.json`, else `~/.claude/settings.json`.
pub fn settings_path() -> io::Result<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir).join("settings.json")),
        None => Ok(crate::config::home_dir()?.join(".claude").join("settings.json")),
    }
}

/// The hook that starts the server. On Windows Claude Code runs it through Git Bash or
/// PowerShell; a bare path with `/` runs in both, while PowerShell takes a quoted one for
/// text, so it is only quoted when it has to be.
pub fn hook_command(exe: &Path) -> String {
    let path = exe.display().to_string();
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path };
    let special = |c: char| c.is_whitespace() || "\"'`$&|;<>()^%!#*?[]{}~\\".contains(c);
    if !path.chars().any(special) {
        format!("{path} ensure")
    } else if cfg!(windows) {
        format!("\"{path}\" ensure")
    } else {
        format!("'{}' ensure", path.replace('\'', r"'\''"))
    }
}

pub(crate) fn read(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::other(format!("Can't read {}: {e}", path.display()))),
    }
}
pub(crate) fn parse(path: &Path, text: Option<&str>) -> io::Result<Map<String, Value>> {
    let text = text.unwrap_or_default().trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(io::Error::other(format!(
            "{} is not valid JSON. Fix the file and try again; nothing was changed.",
            path.display()
        ))),
    }
}
/// Replaces the file, keeping a symbolic link (dotfiles) and the file's permissions.
pub(crate) fn replace(path: &Path, text: &str) -> io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let permissions = std::fs::metadata(&target).ok().map(|m| m.permissions());
    write_private(&target, text.as_bytes())?;
    if let Some(p) = permissions {
        std::fs::set_permissions(&target, p)?;
    }
    Ok(())
}
fn state(dir: &Path) -> io::Result<Option<State>> {
    Ok(read(&dir.join(STATE))?.and_then(|t| serde_json::from_str(&t).ok()))
}

fn is_ours(hook: &Value, command: &str) -> bool {
    hook.get("command").and_then(Value::as_str) == Some(command)
}

/// Takes our entries out, putting back what they replaced.
fn remove(map: &mut Map<String, Value>, s: &State) -> io::Result<()> {
    let original = parse(&s.path, s.original.as_deref())?;
    let before = original.get("env").and_then(Value::as_object);
    if let Some(Value::Object(env)) = map.get_mut("env") {
        for (key, ours) in &s.env {
            // A value the user changed since then is theirs. Null marks a key we removed.
            let current = env.get(key).unwrap_or(&Value::Null);
            if current != ours {
                continue;
            }
            match before.and_then(|b| b.get(key)) {
                Some(old) => drop(env.insert(key.clone(), old.clone())),
                None => drop(env.shift_remove(key)),
            }
        }
        if env.is_empty() && before.is_none() {
            map.shift_remove("env");
        }
    }
    if let Some(Value::Object(hooks)) = map.get_mut("hooks") {
        for event in HOOKS {
            let Some(Value::Array(groups)) = hooks.get_mut(event) else {
                continue;
            };
            groups.retain_mut(|g| {
                let Some(Value::Array(list)) = g.get_mut("hooks") else {
                    return true;
                };
                let had = list.len();
                list.retain(|h| !is_ours(h, &s.command));
                had == list.len() || !list.is_empty()
            });
            if groups.is_empty() && original.get("hooks").and_then(|h| h.get(event)).is_none() {
                hooks.shift_remove(event);
            }
        }
        if hooks.is_empty() && !original.contains_key("hooks") {
            map.shift_remove("hooks");
        }
    }
    Ok(())
}

/// The values Claude Code needs. Null removes a key that would override them.
/// `login`: it stays signed in to claude.ai, so it gets neither a token, which would replace
/// the login, nor Kiro's model names.
fn wanted(config: &Config, models: &[String], login: bool, env: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let mut set = |k: &str, v: Value| drop(out.insert(k.into(), v));
    set("ANTHROPIC_BASE_URL", json!(config.base_url()));
    if login {
        let theirs = env
            .get(CUSTOM_HEADERS)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let ours = format!("{KEY_HEADER}: {}", config.key);
        let lines = if theirs.is_empty() {
            ours
        } else {
            format!("{theirs}\n{ours}")
        };
        set(CUSTOM_HEADERS, json!(lines));
        if env.contains_key("ANTHROPIC_AUTH_TOKEN") {
            set("ANTHROPIC_AUTH_TOKEN", Value::Null);
        }
    } else {
        let pick = |tier: &str| models.iter().find(|m| m.contains(tier));
        let main = pick("sonnet").or(models.first()).cloned().unwrap_or_default();
        set("ANTHROPIC_AUTH_TOKEN", json!(config.key));
        set("ANTHROPIC_MODEL", json!(main));
        for (key, tier) in [
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "opus"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "sonnet"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "haiku"),
        ] {
            set(key, json!(pick(tier).unwrap_or(&main)));
        }
    }
    if env.contains_key("ANTHROPIC_API_KEY") {
        set("ANTHROPIC_API_KEY", Value::Null);
    }
    // A proxy set for Claude Code must not catch its calls to this machine.
    let text = |k: &str| {
        env.get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| std::env::var(k).ok())
    };
    let proxied = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
        .iter()
        .any(|k| text(k).is_some());
    if proxied {
        let mut list = text("NO_PROXY").or_else(|| text("no_proxy")).unwrap_or_default();
        for host in ["127.0.0.1", "localhost"] {
            if !list.split(',').any(|h| h.trim() == host) {
                list = if list.is_empty() {
                    host.into()
                } else {
                    format!("{list},{host}")
                };
            }
        }
        set("NO_PROXY", json!(list));
        if env.contains_key("no_proxy") {
            set("no_proxy", json!(list));
        }
    }
    out
}

/// Adds or refreshes our entries (see [`wanted`]). Returns whether the file changed.
pub fn connect(
    path: &Path,
    dir: &Path,
    config: &Config,
    models: &[String],
    login: bool,
    command: &str,
) -> io::Result<bool> {
    let current = read(path)?;
    let mut map = parse(path, current.as_deref())?;
    let mut original = current.clone();
    let mut before = mode(path);
    if let Some(old) = state(dir)?.filter(|s| s.path == path) {
        remove(&mut map, &old)?;
        before = old.mode.or(before);
        // Our own work is not the original.
        original = if current.as_deref().map(sha256_hex).as_ref() == Some(&old.written) {
            old.original
        } else if current.is_none() {
            None
        } else {
            Some(pretty(&map))
        };
    }
    if !map.get("env").is_none_or(Value::is_object) || !map.get("hooks").is_none_or(Value::is_object) {
        return Err(io::Error::other(format!(
            "Unexpected env or hooks format in {}.",
            path.display()
        )));
    }
    let empty = Map::new();
    let ours = wanted(
        config,
        models,
        login,
        map.get("env").and_then(Value::as_object).unwrap_or(&empty),
    );
    let env = map.entry("env").or_insert_with(|| json!({}));
    for (k, v) in &ours {
        if v.is_null() {
            env.as_object_mut().map(|e| e.shift_remove(k));
        } else {
            env[k] = v.clone();
        }
    }
    let hooks = map.entry("hooks").or_insert_with(|| json!({}));
    for event in HOOKS {
        let hook = json!({ "hooks": [{ "type": "command", "command": command, "timeout": 30 }] });
        match hooks.get_mut(event) {
            Some(Value::Array(groups)) => groups.push(hook),
            _ => hooks[event] = json!([hook]),
        }
    }
    let text = pretty(&map);
    let state = State {
        path: path.to_owned(),
        original,
        written: sha256_hex(&text),
        env: ours,
        command: command.into(),
        mode: before,
    };
    if current.as_deref() == Some(&text) {
        protect(dir, config)?;
        return Ok(false);
    }
    if let Some(original) = &state.original {
        write_private(&path.with_file_name(BACKUP), original.as_bytes())?;
    }
    // The state goes first: it is what undoes the change.
    write_private(&dir.join(STATE), serde_json::to_string_pretty(&state)?.as_bytes())?;
    // It holds the key now, so only its owner may read it, whatever it was before.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    write_private(&target, text.as_bytes())?;
    Ok(true)
}
pub(crate) fn pretty(map: &Map<String, Value>) -> String {
    let mut text = serde_json::to_string_pretty(map).unwrap_or_default();
    text.push('\n');
    text
}

/// Removes our entries. Returns whether there were any.
pub fn disconnect(dir: &Path) -> io::Result<bool> {
    let Some(s) = state(dir)? else { return Ok(false) };
    let current = read(&s.path)?;
    if let Some(current) = &current {
        if sha256_hex(current) == s.written {
            match &s.original {
                Some(original) => replace(&s.path, original)?,
                None => std::fs::remove_file(&s.path)?,
            }
        } else {
            let mut map = parse(&s.path, Some(current))?;
            remove(&mut map, &s)?;
            replace(&s.path, &pretty(&map))?;
        }
        // The key is out of it.
        if let Some(mode) = s.mode.filter(|_| s.path.exists()) {
            set_mode(&s.path, mode)?;
        }
    }
    let _ = std::fs::remove_file(s.path.with_file_name(BACKUP));
    std::fs::remove_file(dir.join(STATE))?;
    Ok(true)
}

/// Whether Claude Code's settings point at this server.
pub fn connected(dir: &Path, config: &Config) -> bool {
    let Ok(Some(s)) = state(dir) else { return false };
    let Ok(map) = read(&s.path).and_then(|t| parse(&s.path, t.as_deref())) else {
        return false;
    };
    let url = map.get("env").and_then(|e| e.get("ANTHROPIC_BASE_URL"));
    url.and_then(Value::as_str) == Some(&config.base_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS: [&str; 2] = ["claude-sonnet-4.5", "claude-haiku-4.5"];
    fn models() -> Vec<String> {
        MODELS.map(String::from).to_vec()
    }
    fn config() -> Config {
        Config {
            port: 8787,
            key: "local".into(),
        }
    }
    struct Case {
        _temp: tempfile::TempDir,
        dir: PathBuf,
        path: PathBuf,
    }
    fn case(text: Option<&str>) -> Case {
        let temp = tempfile::tempdir().unwrap();
        let (dir, claude) = (temp.path().join("hydra"), temp.path().join("claude"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&claude).unwrap();
        let path = claude.join("settings.json");
        if let Some(t) = text {
            std::fs::write(&path, t).unwrap();
        }
        Case { _temp: temp, dir, path }
    }
    impl Case {
        fn connect(&self) -> bool {
            self.connect_as(false)
        }
        fn connect_as(&self, login: bool) -> bool {
            connect(&self.path, &self.dir, &config(), &models(), login, "/x/tg-hydra ensure").unwrap()
        }
        fn text(&self) -> String {
            std::fs::read_to_string(&self.path).unwrap()
        }
        fn json(&self) -> Value {
            serde_json::from_str(&self.text()).unwrap()
        }
    }

    const MINE: &str = "\u{feff}{ \"model\": \"opus\",\r\n \"env\": {\"ANTHROPIC_API_KEY\":\"sk\",\"ANTHROPIC_BASE_URL\":\"https://old\",\"HTTPS_PROXY\":\"http://p\",\"NO_PROXY\":\"a.vn\"},\n \"hooks\":{\"SessionStart\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"mine\"}]}]} }";

    #[test]
    fn the_original_file_comes_back_byte_for_byte() {
        let c = case(Some(MINE));
        assert!(c.connect());
        assert!(!c.connect(), "a second setup changes nothing");
        let v = c.json();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8787");
        assert_eq!(v["env"]["NO_PROXY"], "a.vn,127.0.0.1,localhost");
        assert!(v["env"].get("ANTHROPIC_API_KEY").is_none());
        assert_eq!(v["hooks"]["SessionStart"][0]["hooks"][0]["command"], "mine");
        assert_eq!(
            v["hooks"]["SessionStart"][1]["hooks"][0]["command"],
            "/x/tg-hydra ensure"
        );
        assert!(connected(&c.dir, &config()));
        assert!(disconnect(&c.dir).unwrap());
        assert_eq!(c.text(), MINE);
        assert!(!disconnect(&c.dir).unwrap());
        assert!(!connected(&c.dir, &config()));
        assert_eq!(
            std::fs::read_dir(c.path.parent().unwrap()).unwrap().count(),
            1,
            "no backup left"
        );
    }

    #[test]
    fn claude_code_can_keep_its_own_login() {
        const THEIRS: &str =
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"t","ANTHROPIC_MODEL":"opusplan","ANTHROPIC_CUSTOM_HEADERS":"X-A: b"}}"#;
        let c = case(Some(THEIRS));
        c.connect();
        assert!(c.connect_as(true));
        assert!(!c.connect_as(true), "a second time changes nothing");
        let env = c.json()["env"].clone();
        assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8787");
        assert_eq!(env["ANTHROPIC_CUSTOM_HEADERS"], "X-A: b\nx-tg-hydra-key: local");
        assert!(env.get("ANTHROPIC_AUTH_TOKEN").is_none(), "it would replace the login");
        assert_eq!(env["ANTHROPIC_MODEL"], "opusplan");
        assert!(env.get("ANTHROPIC_DEFAULT_OPUS_MODEL").is_none());
        // Back to a token, without our header.
        c.connect();
        let env = c.json()["env"].clone();
        assert_eq!(
            (&env["ANTHROPIC_AUTH_TOKEN"], &env["ANTHROPIC_CUSTOM_HEADERS"]),
            (&json!("local"), &json!("X-A: b"))
        );
        c.connect_as(true);
        disconnect(&c.dir).unwrap();
        assert_eq!(c.text(), THEIRS);
    }

    #[test]
    fn edits_made_meanwhile_are_kept() {
        let c = case(Some(MINE));
        c.connect();
        let mut v = c.json();
        v["theme"] = json!("dark");
        v["env"]["ANTHROPIC_MODEL"] = json!("theirs");
        std::fs::write(&c.path, v.to_string()).unwrap();
        c.connect();
        c.connect();
        assert_eq!(c.json()["hooks"]["UserPromptSubmit"].as_array().unwrap().len(), 1);
        disconnect(&c.dir).unwrap();
        let v = c.json();
        assert_eq!(
            (&v["theme"], &v["env"]["ANTHROPIC_MODEL"]),
            (&json!("dark"), &json!("theirs"))
        );
        assert_eq!(
            (&v["env"]["ANTHROPIC_BASE_URL"], &v["env"]["ANTHROPIC_API_KEY"]),
            (&json!("https://old"), &json!("sk"))
        );
        assert_eq!(
            v["hooks"],
            json!({ "SessionStart": [{ "hooks": [{ "type": "command", "command": "mine" }] }] })
        );
        assert_eq!(v["env"]["NO_PROXY"], "a.vn");
    }

    #[test]
    fn a_missing_file_is_removed_again_and_a_broken_one_is_left_alone() {
        let c = case(None);
        c.connect();
        disconnect(&c.dir).unwrap();
        assert!(!c.path.exists());
        let c = case(Some("{ broken"));
        assert!(connect(&c.path, &c.dir, &config(), &models(), false, "x").is_err());
        assert_eq!(c.text(), "{ broken");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_kept_and_the_file_is_private_while_it_holds_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let bits = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let c = case(None);
        let real = c.dir.join("dotfile.json");
        std::fs::write(&real, "{}").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &c.path).unwrap();
        c.connect();
        assert!(c.path.is_symlink());
        assert_eq!(bits(&real), 0o600);
        c.connect();
        assert_eq!(bits(&real), 0o600);
        disconnect(&c.dir).unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{}");
        assert_eq!(bits(&real), 0o640, "as it was before");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_an_older_version_left_open_is_closed() {
        use std::os::unix::fs::PermissionsExt;
        let bits = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let open = |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let c = case(Some("{}"));
        c.connect();
        // As 1.0.0 left it: open, and no word of it in the state.
        open(&c.path);
        let file = c.dir.join(STATE);
        let mut s: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        s.as_object_mut().unwrap().shift_remove("mode");
        std::fs::write(&file, s.to_string()).unwrap();
        protect(&c.dir, &config()).unwrap();
        assert_eq!(bits(&c.path), 0o600);
        // Opened again by another program: closed by connecting too.
        open(&c.path);
        assert!(!c.connect());
        assert_eq!(bits(&c.path), 0o600);
        disconnect(&c.dir).unwrap();
        assert_eq!((c.text().as_str(), bits(&c.path)), ("{}", 0o644));
        // Without our key the file is not ours to close.
        protect(&c.dir, &config()).unwrap();
        assert_eq!(bits(&c.path), 0o644);
    }

    #[cfg(unix)]
    #[test]
    fn hook_paths_are_quoted_only_when_needed() {
        assert_eq!(hook_command(Path::new("/a/tg-hydra")), "/a/tg-hydra ensure");
        assert_eq!(hook_command(Path::new("/a b/it's")), r"'/a b/it'\''s' ensure");
    }
}
