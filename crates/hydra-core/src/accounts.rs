//! Kiro accounts, first choice first. A request uses the first one that works: the next is
//! tried only when an account is out of credit or its sign-in fails, never on a rate limit.
use crate::error::{Result, err};
use crate::kiro::SignIn;
use crate::protocol::{chars, to_json};
use crate::secrets::{KIRO_KEY, Secrets};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The account made on first use. Its key is where versions with one account kept it.
pub const MAIN: &str = "main";
const MAX_ACCOUNTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: SignIn,
    pub off: bool,
}
impl Account {
    /// Where the keychain holds this account's API key.
    pub fn key_name(&self) -> String {
        if self.id == MAIN {
            KIRO_KEY.into()
        } else {
            format!("{KIRO_KEY}/{}", self.id)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Accounts(pub Vec<Account>);

impl Accounts {
    /// The saved list. Before there was one, settings held a single `kiroAuth`.
    pub fn stored(json: Option<String>, settings: Option<String>) -> Accounts {
        if let Some(list) = json.and_then(|j| serde_json::from_str(&j).ok()) {
            return list;
        }
        let settings: Value = settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let ide = settings["kiroAuth"] == "ide";
        let account = |id: &str, kind: SignIn, off| Account {
            id: id.into(),
            name: kind.label().into(),
            kind,
            off,
        };
        // A key saved earlier stays visible, but is not used without being asked for.
        let mut list = vec![account(MAIN, SignIn::ApiKey, ide)];
        if ide {
            list.insert(0, account("ide", SignIn::Ide, false));
        }
        Accounts(list)
    }
    pub fn to_json(&self) -> String {
        to_json(self)
    }
    pub fn get(&self, id: &str) -> Result<&Account> {
        self.0.iter().find(|a| a.id == id).ok_or_else(not_found)
    }

    /// Adds an account at the end, or changes one. Returns its id.
    pub fn save(&mut self, mut a: Account, key: Option<&str>, secrets: &dyn Secrets) -> Result<String> {
        let bad = |m: &str| err(400, "invalid_account", m);
        a.name = a.name.trim().to_owned();
        if a.name.is_empty() {
            a.name = a.kind.label().into();
        }
        if chars(&a.name) > 60 {
            return Err(bad("Account names can have up to 60 characters."));
        }
        let place = if a.id.is_empty() {
            None
        } else {
            Some(self.0.iter().position(|o| o.id == a.id).ok_or_else(not_found)?)
        };
        let others = || self.0.iter().filter(|o| a.id.is_empty() || o.id != a.id);
        if others().any(|o| o.name.to_lowercase() == a.name.to_lowercase()) {
            return Err(bad("An account with this name already exists."));
        }
        if a.kind != SignIn::ApiKey && others().any(|o| o.kind == a.kind) {
            return Err(bad("This sign-in is already in the list."));
        }
        match place {
            Some(i) if self.0[i].kind != a.kind => {
                return Err(bad("The sign-in type can't be changed. Add a new account."));
            }
            None if self.0.len() >= MAX_ACCOUNTS => return Err(bad("Limit of 20 accounts reached.")),
            None if a.kind == SignIn::ApiKey && key.is_none_or(|k| k.trim().is_empty()) => {
                return Err(bad("Enter an API key for this account."));
            }
            None => a.id = uuid::Uuid::new_v4().simple().to_string(),
            Some(_) => {}
        }
        if let Some(key) = key.filter(|_| a.kind == SignIn::ApiKey) {
            save_key(&a, key, secrets)?;
        }
        let id = a.id.clone();
        match place {
            Some(i) => self.0[i] = a,
            None => self.0.push(a),
        }
        Ok(id)
    }
    pub fn delete(&mut self, id: &str, secrets: &dyn Secrets) -> Result<()> {
        let account = self.get(id)?;
        if account.kind == SignIn::ApiKey {
            secrets.delete(&account.key_name())?;
        }
        self.0.retain(|a| a.id != id);
        Ok(())
    }
    /// Puts the accounts in the order of `ids`, which must name each of them once.
    pub fn reorder(&mut self, ids: &[String]) -> Result<()> {
        let mut next = Vec::new();
        for id in ids {
            next.push(self.get(id)?.clone());
        }
        let mut seen: Vec<&String> = ids.iter().collect();
        seen.sort();
        seen.dedup();
        if seen.len() != self.0.len() || next.len() != self.0.len() {
            return Err(err(409, "list_changed", "The account list just changed. Try again."));
        }
        self.0 = next;
        Ok(())
    }
}
fn not_found() -> crate::HttpError {
    err(404, "account_missing", "Account not found.")
}

/// Saves an API key; an empty one removes it.
pub fn save_key(account: &Account, key: &str, secrets: &dyn Secrets) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return secrets.delete(&account.key_name());
    }
    if key.len() > 4096 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(err(
            400,
            "invalid_key",
            "The API key can't contain spaces or special characters.",
        ));
    }
    secrets.set(&account.key_name(), key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::FileStore;

    fn new(name: &str, kind: SignIn) -> Account {
        Account {
            name: name.into(),
            kind,
            ..Default::default()
        }
    }

    #[test]
    fn the_single_sign_in_of_earlier_versions_is_kept() {
        let old = |s: &str| Accounts::stored(None, Some(s.into()));
        let fresh = Accounts::stored(None, None);
        assert_eq!((fresh.0.len(), fresh.0[0].key_name().as_str()), (1, KIRO_KEY));
        assert_eq!(old(r#"{"kiroAuth":"apiKey"}"#), fresh);
        let ide = old(r#"{"kiroAuth":"ide"}"#);
        assert_eq!((ide.0[0].kind, ide.0[0].off), (SignIn::Ide, false));
        assert_eq!((ide.0[1].id.as_str(), ide.0[1].off), (MAIN, true));
        assert_eq!(Accounts::stored(Some(ide.to_json()), None), ide);
        // Someone who deleted every account does not get one back.
        assert_eq!(Accounts::stored(Some("[]".into()), None).0, []);
    }

    #[test]
    fn each_key_has_its_own_place_and_goes_with_its_account() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut a = Accounts::stored(None, None);
        save_key(&a.0[0], "k1", &s).unwrap();
        let id = a.save(new("Phụ", SignIn::ApiKey), Some(" k2 "), &s).unwrap();
        let place = a.get(&id).unwrap().key_name();
        assert_eq!(s.get(KIRO_KEY).unwrap().as_deref(), Some("k1"));
        assert_eq!(s.get(&place).unwrap().as_deref(), Some("k2"));
        // A new name leaves the key alone.
        let renamed = Account {
            name: "Nhà".into(),
            ..a.get(&id).unwrap().clone()
        };
        a.save(renamed, None, &s).unwrap();
        assert_eq!(s.get(&place).unwrap().as_deref(), Some("k2"));
        a.delete(&id, &s).unwrap();
        assert_eq!(s.get(&place).unwrap(), None);
        assert_eq!(a.0.len(), 1);
    }

    #[test]
    fn entries_that_make_no_sense_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut a = Accounts::stored(None, None);
        a.save(new("", SignIn::Cli), None, &s).unwrap();
        assert_eq!(a.0[1].name, "Kiro CLI");
        for (account, key) in [
            (new("khác", SignIn::Cli), None),
            (new("kiro cli", SignIn::ApiKey), Some("k")),
            (new("không key", SignIn::ApiKey), None),
            (new("key lạ", SignIn::ApiKey), Some("a b")),
            (
                Account {
                    id: "nope".into(),
                    ..new("x", SignIn::ApiKey)
                },
                Some("k"),
            ),
        ] {
            assert!(a.save(account.clone(), key, &s).is_err(), "{account:?}");
        }
        assert_eq!(a.0.len(), 2);
    }

    #[test]
    fn the_order_changes_only_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileStore::new(dir.path());
        let mut a = Accounts::stored(None, None);
        let id = a.save(new("", SignIn::Cli), None, &s).unwrap();
        a.reorder(&[id.clone(), MAIN.into()]).unwrap();
        assert_eq!(a.0[0].id, id);
        assert!(a.reorder(&[MAIN.into()]).is_err());
        assert!(a.reorder(&[MAIN.into(), MAIN.into()]).is_err());
        assert_eq!(a.0[0].id, id);
    }
}
