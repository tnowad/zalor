//! The user's saved bank accounts and attachment preferences, in one JSON file readable only by
//! the owner (0600), next to the session in zalor's data directory.
//!
//! Zalo PC keeps bank accounts on the server (`transfer/list`, `transfer/create`; see
//! `docs/re/attachments.md` §6); zalor keeps them locally so nothing is written to the account.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zalor_model::BankCard;

#[cfg(not(target_arch = "wasm32"))]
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

/// Where [`Prefs`] live; `None` path keeps them in memory only (tests, no home directory).
#[derive(Clone, Debug, Default)]
pub struct PrefsStore {
    path: Option<PathBuf>,
}

impl PrefsStore {
    /// `<data dir>/attachments.json` (`~/.local/share/zalor` on Linux, as the session).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn locate() -> Self {
        Self {
            path: directories::ProjectDirs::from("", "", "zalor")
                .map(|d| d.data_dir().join(FILE_NAME)),
        }
    }

    /// There is no local data directory on the web: saved bank accounts stay in memory.
    #[cfg(target_arch = "wasm32")]
    pub fn locate() -> Self {
        Self::memory()
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
        }
    }

    pub fn memory() -> Self {
        Self::default()
    }

    /// The saved prefs; defaults when the file is missing or unreadable.
    pub fn load(&self) -> Prefs {
        let Some(path) = &self.path else {
            return Prefs::default();
        };
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!(
                    "ignoring unreadable {}: {}",
                    path.display(),
                    zalo_redact::scrub(&e.to_string())
                );
                Prefs::default()
            }),
            Err(_) => Prefs::default(),
        }
    }

    pub fn save(&self, prefs: &Prefs) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let bytes = serde_json::to_vec_pretty(prefs).map_err(|e| e.to_string())?;
        write_private(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Writes atomically with mode 0600 (directory 0700) on Unix.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    {
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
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

    #[test]
    fn round_trip_with_private_permissions() {
        let dir = std::env::temp_dir().join(format!("zalor-ui-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = PrefsStore::at(dir.join("sub").join(FILE_NAME));
        assert_eq!(store.load(), Prefs::default());
        let prefs = Prefs {
            bank_accounts: vec![SavedAccount {
                bin: "970436".into(),
                bank_name: "Vietcombank".into(),
                account_number: "0123456789".into(),
                holder: "NGUYEN VAN A".into(),
                is_default: true,
            }],
            hide_window_on_capture: true,
            hd_photos: true,
        };
        store.save(&prefs).unwrap();
        assert_eq!(store.load(), prefs);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("sub").join(FILE_NAME))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(prefs.bank_accounts[0].card().bin, "970436");
        fs::write(dir.join("sub").join(FILE_NAME), b"{not json").unwrap();
        assert_eq!(store.load(), Prefs::default());
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(PrefsStore::memory().load(), Prefs::default());
        assert!(PrefsStore::memory().save(&prefs).is_ok());
    }
}
