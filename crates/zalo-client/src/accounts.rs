//! Which accounts have had data on this computer.
//!
//! zalor wrote some files for every account together. Whose they are can only be told when one
//! account has ever had data here, so every account that signs in is noted in
//! `<data dir>/accounts.json`, which sign-out keeps. For what happened before that file existed,
//! the traces the accounts left are read: their per-account files, the stored session, the
//! trusted-device links, the sync key and the queue cursors.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::seal::{ASIDE_SUFFIXES, is_unopenable, peek_private};
use crate::session::{
    FileSessionStore, SESSION_FILE, SIGNED_OUT_DIR, is_account_id, write_private_with,
};

/// The list of accounts, in the data directory.
pub const ACCOUNTS_FILE: &str = "accounts.json";

/// Folders of the data directory with one entry per account: `<uid>`, `<uid>.json` and the like.
const PER_ACCOUNT: &[&str] = &[
    "attachments",
    "chat-cache",
    "download-index",
    "drafts",
    "e2ee",
    "history",
    "imported-history",
    "list-cache",
    "media",
    "queues",
    "recent-search",
    "search-index",
    crate::roster::SESSIONS_DIR,
    "settings-cache",
    "sticker-store",
    "todo",
    SIGNED_OUT_DIR,
];

/// Folder of the config directory with each account's preferences.
pub const PREFS_DIR: &str = "accounts";

/// Folder of the data directory with the notes of accounts the command line removed, whose
/// entries in the app's settings the app still has to drop.
pub const REMOVED_DIR: &str = "removed";

/// The app's config directory: `ZALOR_CONFIG_DIR`, else the system's.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("ZALOR_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            directories::ProjectDirs::from("io.github", "tnowad", "zalor")
                .map(|p| p.config_dir().to_owned())
        })
}

/// The app's cache directory.
pub fn cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "zalor").map(|p| p.cache_dir().to_owned())
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The chat cache of `uid` below `data`: its folder, its stub and what stands beside them.
pub fn chat_cache_paths(data: &Path, uid: &str) -> Vec<PathBuf> {
    if !is_account_id(uid) {
        return Vec::new();
    }
    let folder = data.join("chat-cache").join(uid);
    let single = beside(&folder, ".json");
    let mut paths = vec![beside(&single, ".tmp")];
    paths.extend(ASIDE_SUFFIXES.map(|suffix| beside(&single, suffix)));
    paths.extend(ASIDE_SUFFIXES.map(|suffix| beside(&folder, suffix)));
    paths.push(beside(&folder, ".new"));
    paths.push(beside(&folder, ".old"));
    // The folder before the stub: a folder without its stub is removed at the next start.
    paths.push(folder);
    paths.push(single);
    paths
}

/// Everything `uid` has on disk besides its login and keys: what "Remove from this device"
/// deletes.
pub fn account_files(data: &Path, config: Option<&Path>, uid: &str) -> Vec<PathBuf> {
    if !is_account_id(uid) {
        return Vec::new();
    }
    let mut files: Vec<PathBuf> = [
        "search-index",
        "sticker-store",
        "chat-cache",
        "list-cache",
        "settings-cache",
        "drafts",
        "todo",
        "download-index",
        "recent-search",
        "imported-history",
        "attachments",
        "queues",
    ]
    .map(|dir| data.join(dir).join(format!("{uid}.json")))
    .into();
    files.push(data.join("recent-search").join(format!("{uid}.words.json")));
    if let Some(config) = config {
        files.push(config.join(PREFS_DIR).join(format!("{uid}.json")));
    }
    // The chat cache is more than its `<uid>.json`.
    let mut paths = chat_cache_paths(data, uid);
    files.retain(|file| !paths.contains(file));
    for file in files {
        // What a killed process left while writing it, and what was set aside as damaged.
        let [first, last] = ASIDE_SUFFIXES;
        for suffix in [".tmp", ".bad", ".bad2", first, last] {
            paths.push(beside(&file, suffix));
        }
        paths.push(file);
    }
    paths.push(data.join("history").join(uid));
    paths.push(data.join("media").join(uid));
    paths
}

/// Notes below `data` that the app's settings still name `uid`.
pub fn note_removed(data: &Path, uid: &str) -> Result<()> {
    if !is_account_id(uid) {
        return Ok(());
    }
    write_private_with(&data.join(REMOVED_DIR).join(uid), b"", false)
}

/// The accounts [noted](note_removed) since the last call, and forgets the notes.
pub fn take_removed(data: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(data.join(REMOVED_DIR)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let uid = e.file_name().into_string().ok()?;
            fs::remove_file(e.path()).ok()?;
            is_account_id(&uid).then_some(uid)
        })
        .collect()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&peek_private(path)?).ok()
}

/// Stands for the accounts of a list that cannot be read: with it, no account is the only one.
const LOST: &str = "unknown";

fn listed(root: &Path) -> BTreeSet<String> {
    let lost = || BTreeSet::from([LOST.to_owned()]);
    match fs::read(root.join(ACCOUNTS_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| lost()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(_) => lost(),
    }
}

/// Notes that the accounts `uids` have had data below `root`.
pub fn remember_accounts<'a>(root: &Path, uids: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let mut all = listed(root);
    let before = all.len();
    all.extend(
        uids.into_iter()
            .filter(|uid| is_account_id(uid))
            .map(str::to_owned),
    );
    if all.len() == before {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&all).map_err(|e| Error::Storage(format!("accounts: {e}")))?;
    write_private_with(&root.join(ACCOUNTS_FILE), &bytes, true)
}

/// Every account that has had data below the data directory `root`, as far as it can be told.
pub fn known_accounts(root: &Path) -> BTreeSet<String> {
    let mut found = listed(root);
    for dir in PER_ACCOUNT {
        let Ok(entries) = fs::read_dir(root.join(dir)) else {
            continue;
        };
        found.extend(entries.flatten().filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.split('.').next().map(str::to_owned)
        }));
    }
    found.extend(FileSessionStore::new(root.join(SESSION_FILE)).stored_uid());
    let field = |file: &str, pointer: &str| {
        read_json(&root.join(file))?
            .pointer(pointer)?
            .as_str()
            .map(str::to_owned)
    };
    // A key file that cannot be opened may be any account's.
    let trust = crate::login::trust::TRUST_FILE;
    if ["sync2.json", trust]
        .iter()
        .any(|file| is_unopenable(&root.join(file)))
    {
        found.insert(LOST.to_owned());
    }
    // The files of one account at a time, and the chat cache of earlier versions.
    found.extend(field("queues.json", "/uid"));
    found.extend(field("sync2.json", "/uid"));
    found.extend(field("chat-cache.json", "/account/user_id"));
    if let Some(trust) = read_json(&root.join(crate::login::trust::TRUST_FILE)) {
        let records = trust.get("records").and_then(Value::as_array);
        found.extend(
            records
                .into_iter()
                .flatten()
                .filter_map(|r| r.get("uid")?.as_str().map(str::to_owned)),
        );
    }
    found.retain(|uid| is_account_id(uid));
    found
}

/// The only account that has had data here; `None` when there was none or more than one.
pub fn sole_account(known: &BTreeSet<String>) -> Option<&str> {
    match known.len() {
        1 => known.first().map(String::as_str),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn one_account_is_sole_and_stays_listed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(known_accounts(root).is_empty());
        put(root, "drafts/111.json", "{}");
        put(root, "recent-search/111.words.json", "[]");
        put(root, "attachments/unowned-data.json", "[]");
        let known = known_accounts(root);
        assert_eq!(sole_account(&known), Some("111"));
        remember_accounts(root, known.iter().map(String::as_str)).unwrap();
        // Its files go, as at sign-out: it is still counted.
        fs::remove_dir_all(root.join("drafts")).unwrap();
        fs::remove_dir_all(root.join("recent-search")).unwrap();
        put(root, "chat-cache/222.json", "{}");
        let known = known_accounts(root);
        assert_eq!(known.iter().collect::<Vec<_>>(), ["111", "222"]);
        assert_eq!(sole_account(&known), None);
    }

    #[test]
    fn a_damaged_list_leaves_no_account_the_only_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, ACCOUNTS_FILE, "[\"11");
        put(root, "drafts/222.json", "{}");
        assert_eq!(sole_account(&known_accounts(root)), None);
        remember_accounts(root, ["222"]).unwrap();
        fs::remove_dir_all(root.join("drafts")).unwrap();
        assert_eq!(sole_account(&known_accounts(root)), None);
    }

    #[test]
    fn traces_of_every_kind_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("media/1")).unwrap();
        put(root, "e2ee/2.json", "x");
        put(root, "queues.json", r#"{"uid":"3"}"#);
        put(root, "sync2.json", r#"{"uid":"4"}"#);
        put(root, "chat-cache.json", r#"{"account":{"user_id":"5"}}"#);
        put(root, "trust.json", r#"{"records":[{"uid":"6"}]}"#);
        put(root, "signed-out/7", "");
        assert_eq!(known_accounts(root).len(), 7);
    }

    /// A sealed file nobody can open may name any account.
    #[test]
    fn a_key_file_that_cannot_be_opened_leaves_no_account_the_only_one() {
        for file in ["sync2.json", "trust.json"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            put(root, "drafts/222.json", "{}");
            put(root, file, "zalor-sealed-1\nabc");
            assert_eq!(sole_account(&known_accounts(root)), None, "{file}");
        }
    }
}
