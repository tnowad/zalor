//! The user's saved bank accounts, per account, and the attachment switches of this device, in
//! JSON files readable only by the owner (0600), next to the session in zalor's data directory.
//!
//! Zalo PC keeps bank accounts on the server (`transfer/list`, `transfer/create`; see
//! `docs/re/attachments.md` §6); zalor keeps them locally so nothing is written to the account.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use zalor_model::BankCard;

#[cfg(not(any(target_arch = "wasm32", test)))]
const FILE_NAME: &str = "attachments.json";

/// One saved account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedAccount {
    pub bin: String,
    pub bank_name: String,
    pub account_number: String,
    pub holder: String,
    /// The account the dialog starts with (the PC's "Default").
    pub is_default: bool,
}

impl SavedAccount {
    pub fn card(&self) -> BankCard {
        BankCard {
            bin: self.bin.clone(),
            bank_name: self.bank_name.clone(),
            account_number: self.account_number.clone(),
            holder: self.holder.clone(),
        }
    }
}

/// The file's contents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub bank_accounts: Vec<SavedAccount>,
    /// Minimise the zalor window while a screenshot is taken (Zalo PC's "capture without Zalo",
    /// localStorage `z_capzalo` = false; its default keeps the window).
    pub hide_window_on_capture: bool,
    /// Send photos in HD (Android's HD / Standard choice); remembered until switched off.
    pub hd_photos: bool,
}

impl Prefs {
    /// Saves a new account; the first one is the default.
    pub fn add_account(&mut self, mut account: SavedAccount) {
        account.is_default = self.bank_accounts.is_empty();
        self.bank_accounts.push(account);
    }

    /// Replaces account `i`, which stays the default if it was.
    pub fn update_account(&mut self, i: usize, mut account: SavedAccount) {
        if let Some(old) = self.bank_accounts.get_mut(i) {
            account.is_default = old.is_default;
            *old = account;
        }
    }

    pub fn make_default(&mut self, i: usize) {
        if i < self.bank_accounts.len() {
            for (k, a) in self.bank_accounts.iter_mut().enumerate() {
                a.is_default = k == i;
            }
        }
    }

    /// Whether the PC would refuse to delete account `i`: the default one, while there are
    /// others to make default instead.
    pub fn may_delete(accounts: &[SavedAccount], i: usize) -> bool {
        accounts
            .get(i)
            .is_some_and(|a| !a.is_default || accounts.len() == 1)
    }

    pub fn delete_account(&mut self, i: usize) {
        if Self::may_delete(&self.bank_accounts, i) {
            self.bank_accounts.remove(i);
        }
    }
}

/// Saved bank accounts of an earlier version whose owner is not known. The name is not an
/// account id.
const UNOWNED: &str = "unowned-data.json";

/// Where [`Prefs`] live: the switches of this device in `attachments.json`, the bank accounts in
/// `attachments/<uid>.json`. A `None` path keeps them in memory only (tests, the web, no home
/// directory).
#[derive(Clone, Debug, Default)]
pub struct PrefsStore {
    path: Option<PathBuf>,
    memory: Arc<Mutex<Memory>>,
}

#[derive(Debug, Default)]
struct Memory {
    device: Prefs,
    accounts: BTreeMap<String, Vec<SavedAccount>>,
}

/// An account id that can name a file.
fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What is in `path`; the default when there is no file.
fn read<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::other(zalo_redact::scrub(&e.to_string()).clone())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

fn read_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    read(path).unwrap_or_else(|e| {
        log::warn!("ignoring unreadable {}: {e}", zalo_redact::file_label(path));
        T::default()
    })
}

fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    crate::private_file::write(path, &bytes)
}

/// Writes over `path`; a file there that cannot be read is kept aside first.
fn replace<T: Serialize + serde::de::DeserializeOwned + Default>(
    path: &Path,
    value: &T,
) -> io::Result<()> {
    if read::<T>(path).is_err() {
        crate::private_file::keep_aside(path)?;
    }
    write(path, value)
}

/// Adds the bank accounts of `from` that `into` does not hold. `into` keeps its default.
fn merge(into: &mut Vec<SavedAccount>, from: Vec<SavedAccount>) {
    for mut account in from {
        if into
            .iter()
            .any(|a| a.bin == account.bin && a.account_number == account.account_number)
        {
            continue;
        }
        account.is_default &= !into.iter().any(|a| a.is_default);
        into.push(account);
    }
}

impl PrefsStore {
    /// Below the data directory (`~/.local/share/zalor` on Linux, as the session).
    #[cfg(not(any(target_arch = "wasm32", test)))]
    pub fn locate() -> Self {
        directories::ProjectDirs::from("", "", "zalor")
            .map_or_else(Self::memory, |d| Self::at(d.data_dir().join(FILE_NAME)))
    }

    /// There is no local data directory on the web: saved bank accounts stay in memory. Tests
    /// never touch the real one.
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn locate() -> Self {
        Self::memory()
    }

    /// The device's switches in the file at `path`, the accounts' beside it.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
            memory: Arc::default(),
        }
    }

    pub fn memory() -> Self {
        Self::default()
    }

    fn memory_lock(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dir(path: &Path) -> PathBuf {
        path.with_extension("")
    }

    fn account_path(path: &Path, uid: &str) -> Option<PathBuf> {
        plain(uid).then(|| Self::dir(path).join(format!("{uid}.json")))
    }

    fn unowned_path(path: &Path) -> PathBuf {
        Self::dir(path).join(UNOWNED)
    }

    /// The device's switches and the bank accounts of `account` (none for nobody).
    pub fn load(&self, account: Option<&str>) -> Prefs {
        let Some(path) = &self.path else {
            let memory = self.memory_lock();
            let mut prefs = memory.device.clone();
            prefs.bank_accounts = account
                .and_then(|uid| memory.accounts.get(uid).cloned())
                .unwrap_or_default();
            return prefs;
        };
        let mut prefs: Prefs = read_or_default(path);
        // What is still in the old place names no account: it is nobody's until it moves.
        prefs.bank_accounts = account
            .and_then(|uid| Self::account_path(path, uid))
            .map(|file| read_or_default(&file))
            .unwrap_or_default();
        prefs
    }

    /// Writes the switches, and the bank accounts as those of `account`.
    pub fn save(&self, account: Option<&str>, prefs: &Prefs) -> Result<(), String> {
        let Some(path) = &self.path else {
            let mut memory = self.memory_lock();
            memory.device = prefs.clone();
            memory.device.bank_accounts.clear();
            if let Some(uid) = account {
                memory
                    .accounts
                    .insert(uid.to_owned(), prefs.bank_accounts.clone());
            }
            return Ok(());
        };
        let report = |file: &Path, e: io::Error| format!("{}: {e}", file.display());
        // Accounts of an earlier version that have not moved yet stay.
        let mut device = prefs.clone();
        device.bank_accounts = read::<Prefs>(path).unwrap_or_default().bank_accounts;
        replace(path, &device).map_err(|e| report(path, e))?;
        if let Some(file) = account.and_then(|uid| Self::account_path(path, uid))
            && (!prefs.bank_accounts.is_empty() || file.exists())
        {
            replace(&file, &prefs.bank_accounts).map_err(|e| report(&file, e))?;
        }
        Ok(())
    }

    /// Sets aside the bank accounts an earlier version kept for every account together, until
    /// somebody says they are theirs ([`Self::claim`]): that only one account ever left a trace
    /// here does not show they are its. The new file is written before the old one is changed,
    /// so a move cut short is done again.
    pub fn migrate(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut old: Prefs = read(path)?;
        if old.bank_accounts.is_empty() {
            return Ok(());
        }
        let target = Self::unowned_path(path);
        let mut accounts: Vec<SavedAccount> = read(&target)?;
        merge(&mut accounts, std::mem::take(&mut old.bank_accounts));
        write(&target, &accounts)?;
        write(path, &old)
    }

    /// The bank accounts that wait for their owner.
    pub fn unowned(&self) -> Vec<SavedAccount> {
        self.path
            .as_ref()
            .map_or_else(Vec::new, |path| read_or_default(&Self::unowned_path(path)))
    }

    /// Deletes the bank accounts without an owner, also a damaged copy of their file.
    pub fn delete_unowned(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = Self::unowned_path(path);
        for suffix in ["", ".bad", ".tmp"] {
            let mut name = file.clone().into_os_string();
            name.push(suffix);
            match fs::remove_file(PathBuf::from(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        Ok(())
    }

    /// The user says the bank accounts without an owner are those of `uid`.
    pub fn claim(&self, uid: &str) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let claim = || -> io::Result<()> {
            let unowned = Self::unowned_path(path);
            let file = Self::account_path(path, uid)
                .ok_or_else(|| io::Error::other("not an account id"))?;
            let mut accounts: Vec<SavedAccount> = read(&file)?;
            merge(&mut accounts, read(&unowned)?);
            write(&file, &accounts)?;
            fs::remove_file(unowned)
        };
        claim().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_keep_one_default_which_cannot_be_deleted_while_there_are_others() {
        let account = |n: &str| SavedAccount {
            account_number: n.into(),
            ..SavedAccount::default()
        };
        let mut p = Prefs::default();
        p.add_account(account("1"));
        p.add_account(account("2"));
        assert!(p.bank_accounts[0].is_default && !p.bank_accounts[1].is_default);
        p.delete_account(0);
        assert_eq!(p.bank_accounts.len(), 2, "the default stays");
        p.make_default(1);
        assert!(!p.bank_accounts[0].is_default && p.bank_accounts[1].is_default);
        p.update_account(1, account("3"));
        assert_eq!(p.bank_accounts[1].account_number, "3");
        assert!(p.bank_accounts[1].is_default);
        p.delete_account(0);
        p.delete_account(0);
        assert!(p.bank_accounts.is_empty(), "the last one may go");
    }

    fn bank(number: &str) -> SavedAccount {
        SavedAccount {
            bin: "970436".into(),
            bank_name: "Vietcombank".into(),
            account_number: number.into(),
            holder: "NGUYEN VAN A".into(),
            is_default: true,
        }
    }

    fn with(banks: &[&str]) -> Prefs {
        Prefs {
            bank_accounts: banks.iter().map(|n| bank(n)).collect(),
            hide_window_on_capture: true,
            hd_photos: true,
        }
    }

    fn numbers(store: &PrefsStore, uid: &str) -> Vec<String> {
        let prefs = store.load(Some(uid));
        prefs
            .bank_accounts
            .into_iter()
            .map(|a| a.account_number)
            .collect()
    }

    /// The file of earlier versions, in `dir`.
    fn old_file(dir: &Path, banks: &[&str]) -> PrefsStore {
        let path = dir.join("attachments.json");
        write(&path, &with(banks)).unwrap();
        PrefsStore::at(path)
    }

    #[test]
    fn each_account_has_its_own_bank_accounts_and_the_switches_are_the_devices() {
        let dir = tempfile::tempdir().unwrap();
        for store in [
            PrefsStore::at(dir.path().join("attachments.json")),
            PrefsStore::memory(),
        ] {
            assert_eq!(store.load(Some("1")), Prefs::default());
            store.save(Some("1"), &with(&["111"])).unwrap();
            store.save(Some("2"), &with(&["222"])).unwrap();
            assert_eq!(numbers(&store, "1"), ["111"]);
            assert_eq!(numbers(&store, "2"), ["222"]);
            let nobody = store.load(None);
            assert!(nobody.bank_accounts.is_empty() && nobody.hd_photos);
            // Deleting the last one stays deleted.
            store.save(Some("1"), &with(&[])).unwrap();
            assert!(numbers(&store, "1").is_empty());
            assert_eq!(numbers(&store, "2"), ["222"]);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.path().join("attachments/2.json");
            let mode = fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_damaged_file_is_kept_aside_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let store = PrefsStore::at(dir.path().join("attachments.json"));
        let file = dir.path().join("attachments/1.json");
        write(&file, &Vec::<SavedAccount>::new()).unwrap();
        fs::write(&file, b"{not json").unwrap();
        assert!(numbers(&store, "1").is_empty());
        store.save(Some("1"), &with(&["111"])).unwrap();
        assert_eq!(numbers(&store, "1"), ["111"]);
        assert_eq!(
            fs::read(dir.path().join("attachments/1.json.bad")).unwrap(),
            b"{not json"
        );
    }

    /// Also with one account known here: another may have left no trace.
    #[test]
    fn old_bank_accounts_wait_to_be_claimed() {
        let dir = tempfile::tempdir().unwrap();
        let store = old_file(dir.path(), &["111"]);
        assert!(numbers(&store, "1").is_empty(), "not shown before the move");
        store.migrate().unwrap();
        assert!(numbers(&store, "1").is_empty() && numbers(&store, "2").is_empty());
        assert_eq!(store.unowned().len(), 1);
        let device: Prefs = read(&dir.path().join("attachments.json")).unwrap();
        assert!(device.bank_accounts.is_empty() && device.hd_photos);
        store.migrate().unwrap();
        store.claim("1").unwrap();
        assert_eq!(numbers(&store, "1"), ["111"]);
        assert!(numbers(&store, "2").is_empty());
        assert!(store.unowned().is_empty());
    }

    #[test]
    fn bank_accounts_without_an_owner_can_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = old_file(dir.path(), &["111"]);
        store.migrate().unwrap();
        store.save(Some("1"), &with(&["222"])).unwrap();
        fs::write(dir.path().join("attachments/unowned-data.json.bad"), b"x").unwrap();
        store.delete_unowned().unwrap();
        store.delete_unowned().unwrap();
        assert!(store.unowned().is_empty());
        assert!(
            !dir.path()
                .join("attachments/unowned-data.json.bad")
                .exists()
        );
        assert_eq!(numbers(&store, "1"), ["222"]);
    }

    #[test]
    fn a_move_cut_short_is_finished_without_doubling() {
        let dir = tempfile::tempdir().unwrap();
        let store = old_file(dir.path(), &["111", "222"]);
        // The new file was written, the old one not yet emptied.
        write(
            &dir.path().join("attachments/unowned-data.json"),
            &vec![bank("111")],
        )
        .unwrap();
        store.migrate().unwrap();
        store.migrate().unwrap();
        assert_eq!(store.unowned().len(), 2);
        store.claim("1").unwrap();
        assert_eq!(numbers(&store, "1"), ["111", "222"]);
        let defaults = store.load(Some("1")).bank_accounts;
        assert_eq!(defaults.iter().filter(|a| a.is_default).count(), 1);
    }

    /// A damaged, or unwritable, new place leaves the old file as it was.
    #[test]
    fn a_move_that_cannot_be_made_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = old_file(dir.path(), &["111"]);
        let old = fs::read(dir.path().join("attachments.json")).unwrap();
        fs::write(dir.path().join("attachments"), b"a file, not a folder").unwrap();
        assert!(store.migrate().is_err());
        assert_eq!(fs::read(dir.path().join("attachments.json")).unwrap(), old);
    }

    /// An earlier version run again writes its own file only, and what it writes moves too.
    #[test]
    fn going_back_and_forth_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = old_file(dir.path(), &["111"]);
        store.migrate().unwrap();
        store.claim("1").unwrap();
        old_file(dir.path(), &["333"]);
        store.migrate().unwrap();
        assert_eq!(numbers(&store, "1"), ["111"]);
        assert_eq!(store.unowned().len(), 1);
    }
}
