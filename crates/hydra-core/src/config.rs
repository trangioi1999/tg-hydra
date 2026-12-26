//! Files in `~/.tg-hydra`: port and local key. Settings and history live in the database.
use crate::context::sha256_hex;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 8787;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub port: u16,
    /// Key Claude Code and this CLI use to talk to the local server.
    pub key: String,
}

impl Config {
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    /// Shown by /health. Anyone can read it there and repeat it, so it proves nothing.
    pub fn key_id(&self) -> String {
        sha256_hex(&format!("tg-hydra key id {}", self.key))[..16].to_owned()
    }
    /// Answer to a random `nonce` that only a holder of the key can give. The port is part of
    /// it, so an answer cannot be fetched from a server on another port.
    pub fn proof(&self, nonce: &str) -> String {
        use hmac::Mac;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(self.key.as_bytes()).expect("any key length works");
        mac.update(format!("tg-hydra health\n{}\n{nonce}", self.port).as_bytes());
        mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Reads the configuration, creating it on first use. Several first runs at once agree
    /// on one file: it appears complete or not at all, and only one creation wins.
    pub fn load_or_create(dir: &Path) -> io::Result<Config> {
        let path = dir.join("config.json");
        if let Some(c) = Self::load(dir)? {
            return Ok(c);
        }
        let config = Config {
            port: DEFAULT_PORT,
            key: new_key(),
        };
        private_dir(dir)?;
        let temp = temp_name(&path);
        write_new(&temp, serde_json::to_string_pretty(&config)?.as_bytes())?;
        let linked = std::fs::hard_link(&temp, &path);
        let _ = std::fs::remove_file(&temp);
        match linked {
            Ok(()) => Ok(config),
            Err(_) if path.exists() => Self::load(dir)?.ok_or_else(|| io::Error::other("config.json is missing")),
            // File systems without hard links.
            Err(_) => config.save(dir).map(|()| config),
        }
    }
    pub fn load(dir: &Path) -> io::Result<Option<Config>> {
        match std::fs::read_to_string(dir.join("config.json")) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| io::Error::other(format!("{} is corrupt: {e}", dir.join("config.json").display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        write_private(&dir.join("config.json"), serde_json::to_string_pretty(self)?.as_bytes())
    }
}

pub fn new_key() -> String {
    let part = || uuid::Uuid::new_v4().simple();
    format!("hydra-{}{}", part(), part())
}

/// `$TG_HYDRA_HOME`, else `~/.tg-hydra`.
pub fn data_dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("TG_HYDRA_HOME").filter(|d| !d.is_empty()) {
        return std::path::absolute(dir);
    }
    home_dir().map(|h| h.join(".tg-hydra"))
}
pub fn home_dir() -> io::Result<PathBuf> {
    std::env::home_dir()
        .filter(|h| !h.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("Home folder not found."))
}

pub fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn temp_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    path.with_file_name(name)
}
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
/// Replaces `path` in one step with a file only its owner can read.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = temp_name(path);
    write_new(&temp, bytes)
        .and_then(|()| std::fs::rename(&temp, path))
        .inspect_err(|_| drop(std::fs::remove_file(&temp)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_first_runs_agree_on_one_key() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("h");
        let keys: Vec<Config> = std::thread::scope(|s| {
            let runs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| Config::load_or_create(&home).unwrap()))
                .collect();
            runs.into_iter().map(|r| r.join().unwrap()).collect()
        });
        assert!(keys.iter().all(|k| k == &keys[0]));
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1, "no temporary files left");
    }
}
