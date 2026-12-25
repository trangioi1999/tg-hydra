//! Connecting Claude Desktop: a configuration of its own in the app's "third-party
//! inference" library, chosen and un-chosen at the user's request.
//!
//! The app has no hooks, but it runs a program to get the key: `tg-hydra desktop-key`, which
//! starts the server first. So the key is not in the app's files, and plain HTTP will do,
//! which the app takes for this machine's own address.
//! Format: claude.com/docs/third-party/claude-desktop (configuration-format, data-storage).
use crate::claude::{parse, pretty, read, replace};
use crate::config::{Config, write_private};
use crate::protocol::model_id;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const ID: &str = "6f3b1c9e-2d47-4a58-9c10-746768796472";
const NAME: &str = "TG Hydra";
const STATE: &str = "desktop.json";
pub const KEY_COMMAND: &str = "desktop-key";
/// The app asks for the key again before a turn when the last one is older than this. The
/// server must outlive it, or a turn could find it stopped. Up to 120 the app does not ask.
const KEY_SECONDS: i64 = 300;
pub const MIN_IDLE_MS: i64 = (KEY_SECONDS + 60) * 1000;

/// Folders of the app. Windows can have several: the Store package sees its own copy.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// With `claude_desktop_config.json`.
    normal: Vec<PathBuf>,
    /// The same for third-party mode, with `configLibrary`.
    third: Vec<PathBuf>,
    installed: bool,
}
impl Places {
    pub fn on_this_machine() -> io::Result<Places> {
        let home = crate::config::home_dir()?;
        let set = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        Ok(if cfg!(windows) {
            let local = set("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
            let roaming = set("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
            Self::windows(&local, &roaming)
        } else if cfg!(target_os = "macos") {
            let app = "Applications/Claude.app";
            let programs = [Path::new("/").join(app), home.join(app)];
            Self::unix(&home.join("Library/Application Support"), &programs)
        } else {
            let config = set("XDG_CONFIG_HOME").filter(|p| p.is_absolute());
            Self::unix(&config.unwrap_or_else(|| home.join(".config")), &[])
        })
    }
    fn unix(base: &Path, programs: &[PathBuf]) -> Places {
        let (normal, third) = (base.join("Claude"), base.join("Claude-3p"));
        let installed = normal.is_dir() || third.is_dir() || programs.iter().any(|p| p.is_dir());
        Places {
            normal: vec![normal],
            third: vec![third],
            installed,
        }
    }
    fn windows(local: &Path, roaming: &Path) -> Places {
        let package = local.join("Packages/Claude_pzs8sxrjxfjjc");
        let mut normal = vec![local.join("Claude")];
        let mut third = vec![local.join("Claude-3p")];
        let copies = ["Local", "Roaming"].map(|d| package.join("LocalCache").join(d));
        let is_dir = |p: &PathBuf| p.is_dir();
        normal.extend(Some(roaming.join("Claude")).filter(is_dir));
        normal.extend(copies.iter().map(|c| c.join("Claude")).filter(is_dir));
        third.extend(copies.iter().map(|c| c.join("Claude-3p")).filter(is_dir));
        let installed = package.is_dir()
            || local.join("AnthropicClaude").is_dir()
            || normal.iter().chain(&third).any(|p| p.is_dir());
        Places {
            normal,
            third,
            installed,
        }
    }
}

/// A key of one of the app's files that was changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Change {
    path: PathBuf,
    key: String,
    before: Option<Value>,
    ours: Value,
    /// There was no such file.
    created: bool,
}
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    changes: Vec<Change>,
    profiles: Vec<PathBuf>,
}
fn state(dir: &Path) -> io::Result<Option<State>> {
    Ok(read(&dir.join(STATE))?.and_then(|t| serde_json::from_str(&t).ok()))
}

/// Names the app accepts: `claude-<family>-…`. One it does not know makes it refuse all.
fn names(models: &[String]) -> Vec<String> {
    static KNOWN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^claude-(?:sonnet|opus|haiku|fable)-\d+(?:\.\d+)?$").unwrap());
    let ids = models.iter().map(|m| model_id(m).to_ascii_lowercase());
    let mut out: Vec<String> = Vec::new();
    for name in ids.filter(|m| KNOWN.is_match(m)).map(|m| m.replace('.', "-")) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}
fn profile(config: &Config, models: &[String], program: &Path) -> Value {
    json!({
        "inferenceProvider": "gateway",
        "inferenceGatewayBaseUrl": config.base_url(),
        "inferenceGatewayAuthScheme": "bearer",
        "inferenceCredentialKind": "helper-script",
        "inferenceCredentialHelper": program,
        "inferenceCredentialHelperArgs": [KEY_COMMAND],
        "inferenceCredentialHelperTtlSec": KEY_SECONDS,
        "inferenceModels": models,
    })
}

fn ours(entry: &Value) -> bool {
    entry["id"] == ID
}

/// Adds or refreshes our configuration and makes it the one in use. The app reads it at its
/// next start.
pub fn connect(places: &Places, dir: &Path, config: &Config, models: &[String], program: &Path) -> io::Result<()> {
    if !places.installed {
        return Err(io::Error::other(
            "Chưa thấy Claude Desktop trên máy này. Cài rồi mở app một lần, sau đó thử lại.",
        ));
    }
    let models = names(models);
    if models.is_empty() {
        return Err(io::Error::other(
            "Claude Desktop chỉ nhận model Claude. Thêm ít nhất một model claude-… trong Cài đặt.",
        ));
    }
    let mut state = state(dir)?.unwrap_or_default();
    // Every file is read before the first one is written.
    let mut edits: Vec<(PathBuf, Map<String, Value>)> = Vec::new();
    let mut edit = |path: PathBuf, key: &str, value: &str, also: fn(&mut Map<String, Value>) -> io::Result<()>| {
        let text = read(&path)?;
        let mut map = parse(&path, text.as_deref())?;
        also(&mut map)?;
        let before = map.insert(key.into(), json!(value));
        let known = state.changes.iter().any(|c| c.path == path && c.key == key);
        // What the user chose since our last visit is what to go back to.
        if !known || before != Some(json!(value)) {
            state.changes.retain(|c| c.path != path || c.key != key);
            state.changes.push(Change {
                path: path.clone(),
                key: key.into(),
                before,
                ours: json!(value),
                created: text.is_none(),
            });
        }
        edits.push((path, map));
        io::Result::Ok(())
    };
    for folder in places.normal.iter().chain(&places.third) {
        edit(
            folder.join("claude_desktop_config.json"),
            "deploymentMode",
            "3p",
            |_| Ok(()),
        )?;
    }
    for folder in &places.third {
        edit(folder.join("configLibrary/_meta.json"), "appliedId", ID, |map| {
            let entries = map.entry("entries").or_insert_with(|| json!([]));
            let entries = entries
                .as_array_mut()
                .ok_or_else(|| io::Error::other("_meta.json của Claude Desktop có dạng lạ."))?;
            entries.retain(|e| !ours(e));
            entries.push(json!({ "id": ID, "name": NAME }));
            Ok(())
        })?;
    }
    let library = |f: &PathBuf| f.join("configLibrary").join(format!("{ID}.json"));
    state.profiles = places.third.iter().map(library).collect();
    // The state goes first: it is what undoes the change.
    write_private(&dir.join(STATE), serde_json::to_string_pretty(&state)?.as_bytes())?;
    let text = serde_json::to_string_pretty(&profile(config, &models, program))?;
    for path in &state.profiles {
        write_private(path, text.as_bytes())?;
    }
    for (path, map) in edits {
        replace(&path, &pretty(&map))?;
    }
    Ok(())
}

/// Takes our configuration out and puts back what was in use. Returns whether there was one.
pub fn disconnect(dir: &Path) -> io::Result<bool> {
    let Some(state) = state(dir)? else { return Ok(false) };
    let mut edits = Vec::new();
    for c in &state.changes {
        let Some(text) = read(&c.path)? else { continue };
        let mut map = parse(&c.path, Some(&text))?;
        if let Some(Value::Array(entries)) = map.get_mut("entries").filter(|_| c.key == "appliedId") {
            entries.retain(|e| !ours(e));
        }
        // Something else chosen since then stays.
        if map.get(&c.key) == Some(&c.ours) {
            let listed = |id: &Value| {
                c.key != "appliedId"
                    || crate::protocol::list(&json!(map), "entries")
                        .iter()
                        .any(|e| e["id"] == *id)
            };
            match c.before.clone().filter(listed) {
                Some(v) => drop(map.insert(c.key.clone(), v)),
                None => drop(map.shift_remove(&c.key)),
            }
        }
        let empty = map.values().all(|v| v.as_array().is_some_and(Vec::is_empty));
        edits.push((&c.path, (!(c.created && empty)).then(|| pretty(&map))));
    }
    for (path, text) in edits {
        match text {
            Some(text) => replace(path, &text)?,
            None => std::fs::remove_file(path)?,
        }
    }
    for path in &state.profiles {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    std::fs::remove_file(dir.join(STATE))?;
    Ok(true)
}

/// Whether the user connected the app and did not take it back here.
pub fn wanted(dir: &Path) -> bool {
    dir.join(STATE).is_file()
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Status {
    pub installed: bool,
    pub connected: bool,
}
/// Connected means: our configuration is still the one the app uses.
pub fn status(places: &Places, dir: &Path) -> Status {
    let value = |path: PathBuf| {
        read(&path)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    };
    let chosen = |folder: &PathBuf| {
        value(folder.join("configLibrary/_meta.json")).is_some_and(|m| m["appliedId"] == ID)
            && value(folder.join("claude_desktop_config.json")).is_none_or(|c| c["deploymentMode"] != "1p")
    };
    Status {
        installed: places.installed,
        connected: wanted(dir) && places.third.iter().any(chosen),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        temp: tempfile::TempDir,
        places: Places,
        config: Config,
    }
    impl Case {
        fn new() -> Case {
            let temp = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(temp.path().join("Claude")).unwrap();
            let places = Places::unix(temp.path(), &[]);
            let config = Config {
                port: 8787,
                key: "local-secret".into(),
            };
            Case { temp, places, config }
        }
        fn connect(&self, models: &[&str]) -> io::Result<()> {
            let models: Vec<String> = models.iter().map(|m| m.to_string()).collect();
            connect(
                &self.places,
                &self.temp.path().join("hydra"),
                &self.config,
                &models,
                Path::new("/x/tg-hydra"),
            )
        }
        fn disconnect(&self) -> bool {
            disconnect(&self.temp.path().join("hydra")).unwrap()
        }
        fn connected(&self) -> bool {
            status(&self.places, &self.temp.path().join("hydra")).connected
        }
        fn write(&self, path: &str, v: &Value) {
            let path = self.temp.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, v.to_string()).unwrap();
        }
        fn json(&self, path: &str) -> Value {
            serde_json::from_str(&std::fs::read_to_string(self.temp.path().join(path)).unwrap()).unwrap()
        }
        fn exists(&self, path: &str) -> bool {
            self.temp.path().join(path).exists()
        }
    }
    const META: &str = "Claude-3p/configLibrary/_meta.json";
    const NORMAL: &str = "Claude/claude_desktop_config.json";
    const THIRD: &str = "Claude-3p/claude_desktop_config.json";

    #[test]
    fn the_app_gets_a_configuration_that_starts_the_server_and_holds_no_key() {
        let c = Case::new();
        c.connect(&[
            "claude-sonnet-4.5",
            "auto",
            "claude-opus-4.7",
            "deepseek-3.2",
            "claude-sonnet-4-5-20250929",
        ])
        .unwrap();
        let path = format!("Claude-3p/configLibrary/{ID}.json");
        let p = c.json(&path);
        assert_eq!(p["inferenceGatewayBaseUrl"], "http://127.0.0.1:8787");
        assert_eq!(p["inferenceCredentialHelper"], "/x/tg-hydra");
        assert_eq!(p["inferenceCredentialHelperArgs"], json!(["desktop-key"]));
        // One name the app does not know would make it refuse the whole list.
        assert_eq!(p["inferenceModels"], json!(["claude-sonnet-4-5", "claude-opus-4-7"]));
        assert!(!p.to_string().contains("local-secret"));
        assert_eq!(
            c.json(META),
            json!({ "entries": [{ "id": ID, "name": NAME }], "appliedId": ID })
        );
        assert_eq!(
            (&c.json(NORMAL)["deploymentMode"], &c.json(THIRD)["deploymentMode"]),
            (&json!("3p"), &json!("3p"))
        );
        assert!(c.connected());
    }

    #[test]
    fn disconnecting_puts_everything_back() {
        let c = Case::new();
        let normal = json!({ "mcpServers": { "a": {} } });
        let meta = json!({ "appliedId": "work", "entries": [{ "id": "work", "name": "Công ty" }] });
        c.write(NORMAL, &normal);
        c.write(META, &meta);
        // Twice, as after a change of models: our own values are not what was there before.
        c.connect(&["claude-sonnet-4.5"]).unwrap();
        c.connect(&["claude-haiku-4.5"]).unwrap();
        assert_eq!(c.json(META)["entries"].as_array().unwrap().len(), 2);
        assert_eq!(c.json(NORMAL)["mcpServers"], normal["mcpServers"]);
        assert!(c.disconnect());
        assert_eq!((c.json(NORMAL), c.json(META)), (normal, meta));
        assert!(!c.exists(THIRD) && !c.exists(&format!("Claude-3p/configLibrary/{ID}.json")));
        assert!(!c.connected() && !c.disconnect());
    }

    #[test]
    fn a_choice_made_in_the_app_later_stays() {
        let c = Case::new();
        c.connect(&["claude-sonnet-4.5"]).unwrap();
        c.write(
            META,
            &json!({ "appliedId": "new", "entries": [{ "id": ID, "name": NAME }, { "id": "new", "name": "x" }] }),
        );
        assert!(!c.connected());
        c.disconnect();
        assert_eq!(
            c.json(META),
            json!({ "appliedId": "new", "entries": [{ "id": "new", "name": "x" }] })
        );
    }

    #[test]
    fn nothing_is_written_when_the_app_is_missing_or_a_file_is_broken() {
        let mut c = Case::new();
        std::fs::create_dir_all(c.temp.path().join("Claude-3p/configLibrary")).unwrap();
        std::fs::write(c.temp.path().join(META), "{ broken").unwrap();
        assert!(c.connect(&["claude-sonnet-4.5"]).is_err());
        assert!(!c.exists(NORMAL) && !c.exists("hydra"));
        assert!(c.connect(&["auto"]).unwrap_err().to_string().contains("model Claude"));
        c.places.installed = false;
        assert!(
            c.connect(&["claude-sonnet-4.5"])
                .unwrap_err()
                .to_string()
                .contains("Chưa thấy")
        );
    }

    #[test]
    fn the_store_package_on_windows_has_folders_of_its_own() {
        let temp = tempfile::tempdir().unwrap();
        let (local, roaming) = (temp.path().join("Local"), temp.path().join("Roaming"));
        assert!(!Places::windows(&local, &roaming).installed);
        let own = local.join("Packages/Claude_pzs8sxrjxfjjc/LocalCache/Local/Claude-3p");
        std::fs::create_dir_all(&own).unwrap();
        let p = Places::windows(&local, &roaming);
        assert!(p.installed);
        assert_eq!(p.third, [local.join("Claude-3p"), own]);
        assert_eq!(p.normal, [local.join("Claude")]);
    }
}
