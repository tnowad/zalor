//! What of zalor's data, and of an archive, belongs to one account: an export holds the
//! signed-in account's only, and a restore writes nothing of anybody else's.

use std::collections::BTreeSet;

use serde_json::Value;
use zalor_model::Snapshot;
use zalor_ui::AccountPrefs;
use zalor_ui::account_prefs::{DIR as PREFS_DIR, FIELDS};

use super::history::History;
use super::{CACHE_DIR, CACHE_FILE, DRAFTS_DIR, HISTORY_DIR, HISTORY_FILE};
use crate::settings::Settings;

const SETTINGS_FILE: &str = "settings.json";

/// The per-account folders an archive holds, and where each keeps the file of `uid`.
pub fn account_files(uid: &str) -> [String; 3] {
    [CACHE_DIR, DRAFTS_DIR, HISTORY_DIR].map(|dir| format!("{dir}/{uid}.json"))
}

fn cache_owner(bytes: &[u8]) -> Option<String> {
    let snapshot: Snapshot = serde_json::from_slice(bytes).ok()?;
    Some(snapshot.account.user_id.as_str().to_owned())
}

/// The account's own preferences, in the config directory.
pub fn prefs_file(uid: &str) -> String {
    format!("{PREFS_DIR}/{uid}.json")
}

/// `settings.json` without what is other accounts'. `None` when it cannot be read, as it cannot
/// then be told apart.
pub fn own_settings(bytes: &[u8], uid: &str) -> Option<Vec<u8>> {
    let mut settings: Value = serde_json::from_slice(bytes).ok()?;
    let fields = settings.as_object_mut()?;
    // What an earlier version kept for every account together.
    for field in FIELDS {
        fields.remove(field);
    }
    if let Some(lock) = fields.get_mut("app_lock").and_then(Value::as_object_mut) {
        lock.retain(|owner, _| owner == uid);
    }
    if let Some(handled) = fields.get_mut("sync_handled").and_then(Value::as_array_mut) {
        handled.retain(|owner| owner.as_str() == Some(uid));
    }
    serde_json::to_vec_pretty(&settings).ok()
}

/// What a restore takes from an archive for one account.
#[derive(Default)]
pub struct Scoped {
    /// The account's files, under the names they are written to.
    pub files: Vec<(String, Vec<u8>)>,
    /// Imported messages that name no account: kept aside, to be claimed.
    pub unowned_history: Option<History>,
    pub settings: Option<Settings>,
    /// The account's mutes and the like.
    pub prefs: Option<AccountPrefs>,
    /// The archive's settings hold such preferences without saying whose: they were left.
    pub unowned_prefs: bool,
    /// The other accounts whose data was left in the archive.
    pub others: BTreeSet<String>,
}

/// Sorts the files of an archive for the signed-in account `uid`.
pub fn scope(files: Vec<(String, Vec<u8>)>, uid: &str) -> Scoped {
    let mut scoped = Scoped::default();
    let own = account_files(uid);
    let [own_cache, _, own_history] = &own;
    let mut legacy_cache = None;
    let mut legacy_history = History::default();
    let own_prefs = prefs_file(uid);
    // Whether anything in the archive is this account's.
    let mut named = false;
    for (name, data) in files {
        match name.as_str() {
            SETTINGS_FILE => {
                if let Ok(settings) = serde_json::from_slice::<Settings>(&data) {
                    scoped.others.extend(
                        settings
                            .app_lock
                            .0
                            .keys()
                            .chain(&settings.sync_handled)
                            .filter(|owner| *owner != uid)
                            .cloned(),
                    );
                    named |=
                        settings.app_lock.get(uid).is_some() || settings.sync_handled.contains(uid);
                    scoped.settings = Some(settings);
                }
            }
            CACHE_FILE => match cache_owner(&data) {
                Some(owner) if owner == uid => legacy_cache = Some(data),
                Some(owner) => {
                    scoped.others.insert(owner);
                }
                None => log::warn!("the backup's chat cache does not say whose it is: left out"),
            },
            HISTORY_FILE => {
                let Ok(history) = serde_json::from_slice::<History>(&data) else {
                    log::warn!("the backup's imported history cannot be read: left out");
                    continue;
                };
                match history.owner() {
                    Some(owner) if owner == uid => legacy_history = history,
                    Some(owner) => {
                        scoped.others.insert(owner);
                    }
                    None if history.message_count() > 0 => {
                        scoped.unowned_history = Some(history);
                    }
                    None => {}
                }
            }
            n if n == own_prefs => match serde_json::from_slice(&data) {
                Ok(prefs) => scoped.prefs = Some(prefs),
                Err(_) => log::warn!("the backup's account settings cannot be read: left out"),
            },
            n if n == own_cache => match cache_owner(&data) {
                // The name says whose; the chat cache says it too, and both must.
                Some(owner) if owner == uid => scoped.files.push((name, data)),
                Some(owner) => {
                    scoped.others.insert(owner);
                }
                None => log::warn!("the backup's chat cache does not say whose it is: left out"),
            },
            n if n == own_history => {
                let Ok(history) = serde_json::from_slice::<History>(&data) else {
                    log::warn!("the backup's imported history cannot be read: left out");
                    continue;
                };
                match history.owner() {
                    // Named for this account, holding another's.
                    Some(owner) if owner != uid => {
                        scoped.others.insert(owner);
                    }
                    _ => scoped.files.push((name, data)),
                }
            }
            n if own.iter().any(|file| file == n) => scoped.files.push((name, data)),
            n => {
                let owner = n
                    .split_once('/')
                    .and_then(|(_, file)| file.strip_suffix(".json"));
                scoped.others.extend(owner.map(str::to_owned));
            }
        }
    }
    named |=
        !scoped.files.is_empty() || legacy_cache.is_some() || legacy_history.message_count() > 0;
    // An archive of an earlier version holds these for every account together: they are this
    // account's only when the archive names no other.
    if let Some(settings) = &scoped.settings
        && let Some(old) = legacy_prefs(&settings.extra)
    {
        if named && scoped.others.is_empty() {
            scoped.prefs.get_or_insert(old);
        } else {
            scoped.unowned_prefs = true;
        }
    }
    add_legacy_files(&mut scoped, &own, legacy_cache, &legacy_history);
    scoped
}

/// Puts what an earlier version kept in one file for every account, and is this account's, under
/// the names it has now.
fn add_legacy_files(
    scoped: &mut Scoped,
    own: &[String; 3],
    legacy_cache: Option<Vec<u8>>,
    legacy_history: &History,
) {
    let [own_cache, _, own_history] = own;
    if let Some(data) = legacy_cache
        && !scoped.files.iter().any(|(n, _)| n == own_cache)
    {
        scoped.files.push((own_cache.clone(), data));
    }
    if legacy_history.message_count() > 0 {
        match scoped.files.iter_mut().find(|(n, _)| n == own_history) {
            Some((_, data)) => {
                if let Ok(mut history) = serde_json::from_slice::<History>(data) {
                    history.absorb(legacy_history);
                    if let Ok(merged) = serde_json::to_vec(&history) {
                        *data = merged;
                    }
                }
            }
            None => {
                if let Ok(data) = serde_json::to_vec(legacy_history) {
                    scoped.files.push((own_history.clone(), data));
                }
            }
        }
    }
}

fn legacy_prefs(fields: &serde_json::Map<String, Value>) -> Option<AccountPrefs> {
    let old: serde_json::Map<String, Value> = FIELDS
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), fields.get(*key)?.clone())))
        .collect();
    let old: AccountPrefs = serde_json::from_value(Value::Object(old)).ok()?;
    (old != AccountPrefs::default()).then_some(old)
}

/// The settings after a restore by `uid`: the archive's for the app, this computer's for the
/// machine and for every account.
pub fn restored_settings(kept: &Settings, mut restored: Settings, uid: &str) -> Settings {
    restored.autostart = kept.autostart;
    restored.start_minimized = kept.start_minimized;
    // Where this machine keeps the login is not the backup's to decide.
    restored.store_in_keyring = kept.store_in_keyring;
    // So are the folder files are saved to and the types that open without asking: an archive
    // can come from anyone.
    restored.files.save_dir.clone_from(&kept.files.save_dir);
    restored
        .files
        .trusted_extensions
        .clone_from(&kept.files.trusted_extensions);
    // A passcode set here stays; one of the account's own from the archive can only add a lock.
    let mut lock = kept.app_lock.clone();
    if lock.get(uid).is_none()
        && let Some(entry) = restored.app_lock.get(uid)
    {
        lock.set(uid, entry.clone());
    }
    restored.app_lock = lock;
    // Every account's preferences stay; the restore's own are put in afterwards.
    let mine = kept.app_prefs();
    let mut theirs = restored.app_prefs();
    theirs.account = mine.account;
    theirs.unowned_declined = mine.unowned_declined;
    theirs.accounts = mine.accounts;
    theirs.unowned = mine.unowned;
    theirs.mutes = mine.mutes;
    theirs.mute_exceptions = mine.mute_exceptions;
    theirs.muted_callers = mine.muted_callers;
    theirs.favorites = mine.favorites;
    theirs.translate_allowed = mine.translate_allowed;
    theirs.mutes_synced = mine.mutes_synced;
    restored.set_app_prefs(&theirs);
    restored.extra.clone_from(&kept.extra);
    let handled = restored.sync_handled.contains(uid);
    restored.sync_handled.clone_from(&kept.sync_handled);
    if handled {
        restored.sync_handled.insert(uid.to_owned());
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::archive::place_of;
    use crate::backup::testing::history;

    /// A file named for the signed-in account is not taken on its name alone, and no name
    /// reaches outside the folders of the archive.
    #[test]
    fn a_hostile_archive_cannot_pass_as_this_accounts() {
        let other = history(&[("1", &["1", "other"])]);
        let scoped = scope(
            vec![
                (
                    "imported-history/me.json".to_owned(),
                    serde_json::to_vec(&other).unwrap(),
                ),
                (
                    "chat-cache/me.json".to_owned(),
                    b"not a chat cache".to_vec(),
                ),
                ("accounts/me.json".to_owned(), b"{half".to_vec()),
            ],
            "me",
        );
        assert!(scoped.files.is_empty() && scoped.prefs.is_none());
        assert_eq!(scoped.others.iter().collect::<Vec<_>>(), ["other"]);
        for name in [
            "accounts/../settings.json",
            "accounts/unowned-data.json",
            "drafts/..\\x.json",
            "drafts//etc/passwd.json",
            "/chat-cache/me.json",
            "attachments/me.json",
            "e2ee/me.json",
            "accountsx/me.json",
        ] {
            assert_eq!(place_of(name), None, "{name}");
        }
    }

    /// Where files go and which file types open without asking are this computer's choice:
    /// a crafted archive must not make a program file open unasked.
    #[test]
    fn a_restore_keeps_this_machines_save_folder_and_trusted_types() {
        let kept = Settings::default();
        let mut archived = Settings::default();
        archived.files.save_dir = Some("/somewhere/else".into());
        archived.files.trusted_extensions = vec!["sh".into()];
        archived.files.auto_download = false;
        let restored = restored_settings(&kept, archived, "me");
        assert_eq!(restored.files.save_dir, None);
        assert!(restored.files.trusted_extensions.is_empty());
        // The rest of the choices do travel.
        assert!(!restored.files.auto_download);
    }
}
