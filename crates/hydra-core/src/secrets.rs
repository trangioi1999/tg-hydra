//! Secret values (Kiro API key, refreshed Kiro tokens, proxy and gateway passwords) in the
//! OS keychain. Never written to the database or a log.
use crate::error::{Result, err};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const KIRO_KEY: &str = "kiro/api-key";
pub const KIRO_IDE_TOKEN: &str = "kiro/ide-token";
pub const KIRO_CLI_TOKEN: &str = "kiro/cli-token";

pub trait Secrets: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>>;
    fn set(&self, name: &str, value: &str) -> Result<()>;
    fn delete(&self, name: &str) -> Result<()>;
}

fn failed(e: impl std::fmt::Display) -> crate::HttpError {
    err(503, "keychain_failed", format!("Can't use the system keychain: {e}"))
}

/// macOS Keychain, Windows Credential Manager, Linux Secret Service.
pub struct KeyringStore;

/// Windows allows 2560 bytes (UTF-16) per entry, so longer values are split.
const CHUNK: usize = 1000;
const SPLIT: &str = "tg-hydra-chunks:";

impl KeyringStore {
    fn entry(name: &str) -> Result<keyring::Entry> {
        keyring::Entry::new("tg-hydra", name).map_err(failed)
    }
    fn read(name: &str) -> Result<Option<String>> {
        match Self::entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }
}
impl Secrets for KeyringStore {
    fn get(&self, name: &str) -> Result<Option<String>> {
        let Some(value) = Self::read(name)? else {
            return Ok(None);
        };
        let Some(n) = value.strip_prefix(SPLIT).and_then(|n| n.parse::<usize>().ok()) else {
            return Ok(Some(value));
        };
        let mut out = String::new();
        for i in 0..n {
            match Self::read(&format!("{name}#{i}"))? {
                Some(part) => out += &part,
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        if value.len() <= CHUNK {
            return Self::entry(name)?.set_password(value).map_err(failed);
        }
        let parts = chunks(value, CHUNK);
        for (i, part) in parts.iter().enumerate() {
            Self::entry(&format!("{name}#{i}"))?
                .set_password(part)
                .map_err(failed)?;
        }
        Self::entry(name)?
            .set_password(&format!("{SPLIT}{}", parts.len()))
            .map_err(failed)
    }
    fn delete(&self, name: &str) -> Result<()> {
        let split = Self::read(name)?.and_then(|v| v.strip_prefix(SPLIT)?.parse::<usize>().ok());
        for i in 0..split.unwrap_or(0) {
            let _ = Self::entry(&format!("{name}#{i}"))?.delete_credential();
        }
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(failed(e)),
        }
    }
}

fn chunks(value: &str, size: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = value;
    while !rest.is_empty() {
        let (a, b) = rest.split_at(rest.floor_char_boundary(size));
        out.push(a);
        rest = b;
    }
    out
}

/// A private file, for machines without a keychain (headless Linux) and for tests.
pub struct FileStore {
    path: PathBuf,
    lock: Mutex<()>,
}
impl FileStore {
    pub fn new(dir: &Path) -> Self {
        FileStore {
            path: dir.join("secrets.json"),
            lock: Mutex::new(()),
        }
    }
    fn load(&self) -> Result<BTreeMap<String, String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| failed(format!("secrets.json is corrupt: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(failed(e)),
        }
    }
    fn change(&self, f: impl FnOnce(&mut BTreeMap<String, String>)) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.load()?;
        f(&mut map);
        crate::config::write_private(&self.path, crate::protocol::to_json(&map).as_bytes()).map_err(failed)
    }
}
impl Secrets for FileStore {
    fn get(&self, name: &str) -> Result<Option<String>> {
        Ok(self.load()?.remove(name))
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        self.change(|m| drop(m.insert(name.into(), value.into())))
    }
    fn delete(&self, name: &str) -> Result<()> {
        self.change(|m| drop(m.remove(name)))
    }
}

/// The keychain, or a private file when `TG_HYDRA_SECRETS=file`.
pub fn open(dir: &Path) -> Box<dyn Secrets> {
    if std::env::var("TG_HYDRA_SECRETS").as_deref() == Ok("file") {
        Box::new(FileStore::new(dir))
    } else {
        Box::new(KeyringStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_round_trip_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        assert_eq!(s.get("a").unwrap(), None);
        s.set("a", "1").unwrap();
        s.set("b", "2").unwrap();
        s.delete("a").unwrap();
        assert_eq!((s.get("a").unwrap(), s.get("b").unwrap().as_deref()), (None, Some("2")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("secrets.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn long_values_split_on_character_boundaries() {
        let text = "ế".repeat(1500);
        let parts = chunks(&text, CHUNK);
        assert!(parts.iter().all(|p| p.len() <= CHUNK));
        assert_eq!(parts.concat(), text);
    }
}
