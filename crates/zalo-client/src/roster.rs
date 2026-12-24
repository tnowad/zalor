//! The accounts remembered besides the active one (docs/accounts.md): one session file each in
//! `<data dir>/sessions/`, in the format of `session.json`, with a name to list them by. Their
//! secrets stay where they were, under the same keyring names, so moving an account between
//! `session.json` and here moves a file and nothing else.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::session::{SESSION_FILE, SecretBackend, is_account_id, write_private};

/// The folder of the other accounts' sessions, in the data directory.
pub const SESSIONS_DIR: &str = "sessions";

/// An account that can be switched to.
#[derive(Clone, PartialEq, Eq)]
pub struct Remembered {
    pub uid: String,
    /// Empty when it was never signed in by the app (`zalor login --add`).
    pub name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct Remembered { uid });

/// The keys of the label in a parked session file.
const NAME: &str = "name";
const AVATAR: &str = "avatar_url";

fn read(path: &Path) -> Result<Option<Map<String, Value>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn uid_of(file: &Map<String, Value>) -> Option<&str> {
    let uid = file.get("session")?.get("uid")?.as_str()?;
    is_account_id(uid).then_some(uid)
}

fn write(path: &Path, file: &Map<String, Value>) -> Result<()> {
    write_private(path, &serde_json::to_vec_pretty(file)?)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The remembered accounts below a data directory.
#[derive(Debug, Clone)]
pub struct Roster {
    root: PathBuf,
}

impl Roster {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn active(&self) -> PathBuf {
        self.root.join(SESSION_FILE)
    }

    /// The parked session file of `uid`; `None` for a uid that is not a plain id.
    pub fn path(&self, uid: &str) -> Option<PathBuf> {
        is_account_id(uid).then(|| self.root.join(SESSIONS_DIR).join(format!("{uid}.json")))
    }

    pub fn contains(&self, uid: &str) -> bool {
        self.path(uid).is_some_and(|p| p.is_file())
    }

    /// The account of `session.json`.
    pub fn active_uid(&self) -> Option<String> {
        uid_of(&read(&self.active()).ok()??).map(str::to_owned)
    }

    /// The parked accounts, by name.
    pub fn list(&self) -> Vec<Remembered> {
        let Ok(entries) = fs::read_dir(self.root.join(SESSIONS_DIR)) else {
            return Vec::new();
        };
        let mut found: Vec<Remembered> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let uid = name.strip_suffix(".json")?;
                let file = read(&self.path(uid)?).ok()??;
                // The file names the account it holds.
                if uid_of(&file) != Some(uid) {
                    return None;
                }
                let text = |key| file.get(key).and_then(Value::as_str).map(str::to_owned);
                Some(Remembered {
                    uid: uid.to_owned(),
                    name: text(NAME).unwrap_or_default(),
                    avatar_url: text(AVATAR),
                })
            })
            .collect();
        found.sort_by(|a, b| (&a.name, &a.uid).cmp(&(&b.name, &b.uid)));
        found
    }

    /// Copies the active session here, keeping `session.json`: what is saved over it next does
    /// not lose this account. `label` renames it when it is the active account's.
    pub fn park(&self, label: Option<&Remembered>) -> Result<()> {
        let Some(mut file) = read(&self.active())? else {
            return Ok(());
        };
        let Some(uid) = uid_of(&file).map(str::to_owned) else {
            return Ok(());
        };
        let Some(path) = self.path(&uid) else {
            return Ok(());
        };
        // The name the file already carries, unless an earlier parked copy has one.
        let old = read(&path).ok().flatten().unwrap_or_default();
        for key in [NAME, AVATAR] {
            if let Some(value) = old.get(key) {
                file.insert(key.to_owned(), value.clone());
            }
        }
        if let Some(label) = label.filter(|l| l.uid == uid && !l.name.is_empty()) {
            file.insert(NAME.to_owned(), label.name.clone().into());
            if let Some(avatar) = &label.avatar_url {
                file.insert(AVATAR.to_owned(), avatar.clone().into());
            }
        }
        write(&path, &file)
    }

    /// Makes the parked `uid` the active account, parking the one that was.
    pub fn activate(&self, uid: &str) -> Result<()> {
        if self.active_uid().as_deref() == Some(uid) {
            return self.unpark(uid);
        }
        let path = self
            .path(uid)
            .ok_or_else(|| Error::Storage("not an account id".into()))?;
        // Its name stays in the file, for a sign-in that never gets as far as asking it again.
        let next = read(&path)?
            .filter(|f| uid_of(f) == Some(uid))
            .ok_or_else(|| {
                Error::Storage("that account is not remembered on this computer".into())
            })?;
        self.park(None)?;
        // Written before the parked copy goes: stopped in between, both are there.
        write(&self.active(), &next)?;
        remove(&path)
    }

    /// Drops the parked copy of the active account.
    pub fn unpark(&self, uid: &str) -> Result<()> {
        match self.path(uid) {
            Some(path) if self.active_uid().as_deref() == Some(uid) => remove(&path),
            _ => Ok(()),
        }
    }

    /// Removes the login of `uid`, parked or active, and its keyring item.
    pub fn forget(&self, uid: &str, secrets: Option<&dyn SecretBackend>) -> Result<()> {
        let Some(path) = self.path(uid) else {
            return Ok(());
        };
        if let Some(secrets) = secrets
            && secrets.delete(&format!("session:{uid}")).is_err()
        {
            log::warn!("the keyring entry could not be removed");
        }
        if self.active_uid().as_deref() == Some(uid) {
            remove(&self.active())?;
        }
        remove(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{FileSessionStore, SessionStore as _, SplitSessionStore};
    use crate::testing::{MemorySecrets, TempDir};

    fn session(uid: &str) -> crate::Session {
        serde_json::from_value(serde_json::json!({
            "uid": uid, "imei": "i", "zpw_enk": format!("enk-{uid}"), "cookies": [],
            "refresh_token": null, "hosts": crate::HostMap::new(), "created_at": 0,
        }))
        .unwrap()
    }

    fn label(uid: &str, name: &str) -> Remembered {
        Remembered {
            uid: uid.into(),
            name: name.into(),
            avatar_url: None,
        }
    }

    #[test]
    fn a_second_login_keeps_the_first_and_switching_brings_each_back() {
        let dir = TempDir::new("roster");
        let secrets = MemorySecrets::default();
        let file = FileSessionStore::new(dir.path().join(SESSION_FILE));
        let store = SplitSessionStore::new(file, secrets.clone());
        let roster = Roster::new(dir.path());

        store.save(&session("1")).unwrap();
        assert!(roster.list().is_empty());
        roster.park(Some(&label("1", "An"))).unwrap();
        store.save(&session("2")).unwrap();
        // The first one's secrets were not thrown away with its file.
        assert!(secrets.get("session:1").unwrap().is_some());
        assert_eq!(roster.list(), [label("1", "An")]);

        roster.park(Some(&label("2", "Bình"))).unwrap();
        roster.activate("1").unwrap();
        assert_eq!(store.load().unwrap(), Some(session("1")));
        assert_eq!(roster.list(), [label("2", "Bình")]);
        roster.activate("2").unwrap();
        assert_eq!(store.load().unwrap(), Some(session("2")));
        assert_eq!(roster.list(), [label("1", "An")]);
    }

    #[test]
    fn signing_out_and_forgetting_touch_one_account() {
        let dir = TempDir::new("roster-forget");
        let secrets = MemorySecrets::default();
        let file = FileSessionStore::new(dir.path().join(SESSION_FILE));
        let store = SplitSessionStore::new(file, secrets.clone());
        let roster = Roster::new(dir.path());
        store.save(&session("1")).unwrap();
        roster.park(None).unwrap();
        store.save(&session("2")).unwrap();

        // An expired login cleared to sign in again stays switchable.
        roster.park(None).unwrap();
        store.clear().unwrap();
        assert!(secrets.get("session:2").unwrap().is_some());
        roster.activate("2").unwrap();
        assert_eq!(store.load().unwrap(), Some(session("2")));

        roster.forget("1", Some(&secrets)).unwrap();
        assert!(secrets.get("session:1").unwrap().is_none());
        assert!(roster.list().is_empty());
        assert_eq!(store.load().unwrap(), Some(session("2")));
        roster.forget("2", Some(&secrets)).unwrap();
        assert_eq!(store.load().unwrap(), None);
        assert!(secrets.is_empty());
    }

    #[test]
    fn a_name_that_is_not_an_account_id_is_no_path() {
        let roster = Roster::new("/nonexistent");
        assert_eq!(roster.path("../x"), None);
        assert!(roster.activate("../x").is_err());
    }
}
