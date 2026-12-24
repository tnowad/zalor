//! What of zalor's data, and of an archive, belongs to one account: an export holds the
//! signed-in account's only, and a restore writes nothing of anybody else's.

use std::collections::BTreeSet;

use serde_json::Value;
use zalor_model::Snapshot;

use crate::backup::{CACHE_DIR, CACHE_FILE, DRAFTS_DIR, HISTORY_DIR, HISTORY_FILE, History};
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

/// `settings.json` without what is other accounts'. `None` when it cannot be read, as it cannot
/// then be told apart.
pub fn own_settings(bytes: &[u8], uid: &str) -> Option<Vec<u8>> {
    let mut settings: Value = serde_json::from_slice(bytes).ok()?;
    let fields = settings.as_object_mut()?;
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
            n if own.iter().any(|file| file == n) => {
                // The name says whose; a chat cache says it too, and both must.
                match (n == own_cache).then(|| cache_owner(&data)).flatten() {
                    Some(owner) if owner != uid => {
                        scoped.others.insert(owner);
                    }
                    _ => scoped.files.push((name, data)),
                }
            }
            n => {
                let owner = n
                    .split_once('/')
                    .and_then(|(_, file)| file.strip_suffix(".json"));
                scoped.others.extend(owner.map(str::to_owned));
            }
        }
    }
    if let Some(data) = legacy_cache
        && !scoped.files.iter().any(|(n, _)| n == own_cache)
    {
        scoped.files.push((own_cache.clone(), data));
    }
    if legacy_history.message_count() > 0 {
        match scoped.files.iter_mut().find(|(n, _)| n == own_history) {
            Some((_, data)) => {
                if let Ok(mut history) = serde_json::from_slice::<History>(data) {
                    history.absorb(&legacy_history);
                    if let Ok(merged) = serde_json::to_vec(&history) {
                        *data = merged;
                    }
                }
            }
            None => {
                if let Ok(data) = serde_json::to_vec(&legacy_history) {
                    scoped.files.push((own_history.clone(), data));
                }
            }
        }
    }
    scoped
}

/// The settings after a restore by `uid`: the archive's for the app, this computer's for the
/// machine and for every account.
pub fn restored_settings(kept: &Settings, mut restored: Settings, uid: &str) -> Settings {
    restored.autostart = kept.autostart;
    restored.start_minimized = kept.start_minimized;
    // Where this machine keeps the login is not the backup's to decide.
    restored.store_in_keyring = kept.store_in_keyring;
    // A passcode set here stays; one of the account's own from the archive can only add a lock.
    let mut lock = kept.app_lock.clone();
    if lock.get(uid).is_none()
        && let Some(entry) = restored.app_lock.get(uid)
    {
        lock.set(uid, entry.clone());
    }
    restored.app_lock = lock;
    let handled = restored.sync_handled.contains(uid);
    restored.sync_handled.clone_from(&kept.sync_handled);
    if handled {
        restored.sync_handled.insert(uid.to_owned());
    }
    restored
}
