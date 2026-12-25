//! The preferences that are one account's: its mutes, who may not ring it, its quick contacts and
//! the chats it let be translated. Kept in `accounts/<uid>.json` (0600) in the config directory,
//! apart from the app's own settings, so that another account never sees or uploads them.
//!
//! What earlier versions kept for every account together is moved by [`migrate`]. Only the mutes
//! go to an account by themselves, to the only one ever used on this computer: the server keeps
//! each account's own list and replaces them. Everything else waits in
//! `accounts/unowned-data.json`, as an account that signed out of an earlier version may have left
//! no trace: the user is asked about the quick contacts and call exceptions ([`claim`]). Mutes set
//! aside are not claimed, as they are written to the account on the server, nor is the consent to
//! translate, which is asked again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::mute::{ExceptionList, MuteList};

/// The folder of the files, in the config directory.
pub const DIR: &str = "accounts";
/// What waits for its owner. The name is not an account id.
const UNOWNED: &str = "unowned-data.json";
/// The names these preferences had in the file of every account together.
pub const FIELDS: [&str; 6] = [
    "mutes",
    "mute_exceptions",
    "muted_callers",
    "favorites",
    "translate_allowed",
    "mutes_synced",
];

/// One account's preferences.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountPrefs {
    /// Muted conversations and when each mute ends.
    pub mutes: MuteList,
    /// What still notifies from muted conversations.
    pub mute_exceptions: ExceptionList,
    /// People whose calls make no ringtone and no notification (conversation ids).
    pub muted_callers: BTreeSet<String>,
    /// Conversations in the quick contacts strip.
    pub favorites: BTreeSet<String>,
    /// Conversations allowed to be translated by Zalo AI.
    pub translate_allowed: BTreeSet<String>,
    /// Chats with a background of their own.
    pub backdrops: crate::look::ChatBackdrops,
    /// The gallery's choices.
    pub gallery: crate::gallery::GalleryPrefs,
    /// The mutes were reconciled with the server's list once.
    pub mutes_synced: bool,
    /// What waited for an owner when this account said it was not theirs: it is not asked
    /// about it again.
    pub unowned_declined: String,
}

/// Counts only: the keys are who the account talks to.
impl std::fmt::Debug for AccountPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountPrefs")
            .field("mutes", &self.mutes.len())
            .field("muted_callers", &self.muted_callers.len())
            .field("favorites", &self.favorites.len())
            .field("translate_allowed", &self.translate_allowed.len())
            .field("backdrops", &self.backdrops.len())
            .finish_non_exhaustive()
    }
}

impl AccountPrefs {
    /// Whether there is nothing here worth keeping.
    pub(crate) fn holds_nothing(&self) -> bool {
        self.mutes.is_empty()
            && self.translate_allowed.is_empty()
            && self.backdrops.is_empty()
            && self.gallery == crate::gallery::GalleryPrefs::default()
            && !self.claimable()
    }

    /// Whether there is something here its owner could take back.
    pub fn claimable(&self) -> bool {
        !self.favorites.is_empty()
            || !self.muted_callers.is_empty()
            || !self.mute_exceptions.is_empty()
    }

    /// Adds what `other` holds and this does not.
    fn add(&mut self, other: Self) {
        for (conv, until) in other.mutes.iter() {
            if self.mutes.end_of(conv).is_none() {
                self.mutes.mute(conv, *until);
            }
        }
        for (conv, exceptions) in other.mute_exceptions {
            self.mute_exceptions.entry(conv).or_insert(exceptions);
        }
        self.muted_callers.extend(other.muted_callers);
        self.favorites.extend(other.favorites);
        self.translate_allowed.extend(other.translate_allowed);
    }
}

/// Moves into `into` what of `unowned` may be claimed; the rest stays where it is.
pub fn claim(into: &mut AccountPrefs, unowned: &mut AccountPrefs) {
    into.add(AccountPrefs {
        mute_exceptions: std::mem::take(&mut unowned.mute_exceptions),
        muted_callers: std::mem::take(&mut unowned.muted_callers),
        favorites: std::mem::take(&mut unowned.favorites),
        ..AccountPrefs::default()
    });
}

/// An account id that can name a file.
fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| io::Error::other(zalo_redact::scrub(&e.to_string()).clone())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    crate::private_file::write(path, &bytes)
}

/// Writes `prefs` to `path` when it holds something else; nothing to say makes no new file.
fn update(path: &Path, prefs: &AccountPrefs) -> io::Result<()> {
    match read::<AccountPrefs>(path) {
        Ok(Some(old)) if old == *prefs => return Ok(()),
        Ok(None) if *prefs == AccountPrefs::default() => return Ok(()),
        Ok(_) => {}
        // Unreadable: kept, not written over.
        Err(_) => crate::private_file::keep_aside(path)?,
    }
    write(path, prefs)
}

/// Every account's preferences in `dir` (the config directory), and those waiting for an owner.
pub fn load(dir: &Path) -> (BTreeMap<String, AccountPrefs>, Option<AccountPrefs>) {
    let dir = dir.join(DIR);
    let one = |path: PathBuf| {
        path.exists()
            .then(|| crate::stored::load::<AccountPrefs>(&path))
    };
    let accounts = accounts_in(&dir)
        .into_iter()
        .filter_map(|uid| {
            let prefs = one(dir.join(format!("{uid}.json")))?;
            Some((uid, prefs))
        })
        .collect();
    (accounts, one(dir.join(UNOWNED)))
}

fn accounts_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_suffix(".json")
                .filter(|uid| plain(uid))
                .map(str::to_owned)
        })
        .collect()
}

/// Writes what changed. No file is removed.
pub fn save(
    dir: &Path,
    accounts: &BTreeMap<String, AccountPrefs>,
    unowned: Option<&AccountPrefs>,
) -> io::Result<()> {
    let dir = dir.join(DIR);
    for (uid, prefs) in accounts {
        if plain(uid) {
            update(&dir.join(format!("{uid}.json")), prefs)?;
        }
    }
    if let Some(unowned) = unowned {
        update(&dir.join(UNOWNED), unowned)?;
    }
    Ok(())
}

/// The accounts that `file` (the settings of earlier versions) or `dir` name.
pub fn accounts_named(dir: &Path, file: &Path) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = accounts_in(&dir.join(DIR)).into_iter().collect();
    let settings: Value = read(file).ok().flatten().unwrap_or_default();
    if let Some(lock) = settings.get("app_lock").and_then(Value::as_object) {
        found.extend(lock.keys().cloned());
    }
    let handled = settings.get("sync_handled").and_then(Value::as_array);
    found.extend(
        handled
            .into_iter()
            .flatten()
            .filter_map(|uid| uid.as_str().map(str::to_owned)),
    );
    found.retain(|uid| plain(uid));
    found
}

/// Takes the account preferences out of `file` (`settings.json`, or Android's `notify.json`):
/// the mutes into those of the only account `known` here, the rest (all of it without one) aside.
/// They are written there before they leave `file`, so a move cut short is done again.
pub fn migrate(dir: &Path, file: &Path, known: &BTreeSet<String>) -> io::Result<()> {
    let Some(mut settings) = read::<Map<String, Value>>(file)? else {
        return Ok(());
    };
    let old: Map<String, Value> = FIELDS
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), settings.remove(*key)?)))
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    let mut rest: AccountPrefs =
        serde_json::from_value(Value::Object(old)).map_err(io::Error::other)?;
    let sole = (known.len() == 1).then(|| known.first()).flatten();
    if let Some(uid) = sole.filter(|uid| plain(uid)) {
        let mutes = AccountPrefs {
            mutes: std::mem::take(&mut rest.mutes),
            mutes_synced: std::mem::take(&mut rest.mutes_synced),
            ..AccountPrefs::default()
        };
        merge_into(&dir.join(DIR).join(format!("{uid}.json")), mutes)?;
    }
    // A note that the mutes were synced is nothing to keep by itself.
    if !rest.holds_nothing() {
        merge_into(&dir.join(DIR).join(UNOWNED), rest)?;
    }
    write(file, &settings)
}

/// Adds `old` to the preferences in `target`; nothing to say makes no new file.
fn merge_into(target: &Path, old: AccountPrefs) -> io::Result<()> {
    if old == AccountPrefs::default() {
        return Ok(());
    }
    let new = match read::<AccountPrefs>(target)? {
        Some(mut there) => {
            there.add(old);
            there
        }
        None => old,
    };
    write(target, &new)
}
