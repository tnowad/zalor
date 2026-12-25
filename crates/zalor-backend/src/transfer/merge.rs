//! Merges what arrived into this device. Nothing here is replaced: what exists stays, and what
//! the other device had besides is added.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use zalor_model::writing::{WritingData, WritingOp};
use zalor_model::{ClientEvent, Command, ConvId, Snapshot, StoredDraft, Timestamp};
use zalor_ui::move_api::{Added, Failure};

use super::Watch;
use super::payload::{Item, Kind, Manifest};
use crate::backup::{HISTORY_DIR, MY_STICKERS_DIR, OWN_STICKERS_DIR, without_old_snoozes};
use crate::real::download_index;

type Drafts = std::collections::BTreeMap<String, StoredDraft>;

pub(super) fn apply(watch: &Watch, staging: &Path, manifest: &Manifest) -> Result<(), Failure> {
    let transfer = &watch.transfer;
    let (data, uid) = (transfer.data.as_path(), watch.uid.as_str());
    let item = |i: usize| staging.join(i.to_string());
    let read = |i: usize| fs::read(item(i)).map_err(|_| Failure::Disk);
    // Only while the account is still signed in: nothing of it is written after.
    let write = |work: &dyn Fn() -> Result<(), Failure>| {
        crate::cache::unless_signed_out(data, uid, watch.session, work)
            .ok_or(Failure::NotSignedIn)?
    };
    let has_history = manifest.items.iter().any(|i| i.kind == Kind::History);
    // What can be unreadable is read before anything changes: a move is added whole or not at
    // all.
    let mut chats = None;
    let mut unsent = None;
    let mut writing = None;
    for (i, part) in manifest.items.iter().enumerate() {
        match part.kind {
            Kind::Snapshot => chats = Some(snapshot_of(read(i)?, uid, has_history)?),
            Kind::Drafts => unsent = Some(read_drafts(&read(i)?)?),
            Kind::Writing => {
                writing = Some(WritingData::from_file(&read(i)?).map_err(|_| Failure::Damaged)?);
            }
            Kind::Imported => {
                serde_json::from_slice::<Value>(&read(i)?).map_err(|_| Failure::Damaged)?;
                // As is the one here that theirs are added to.
                let here = data.join(HISTORY_DIR).join(format!("{uid}.json"));
                if let Ok(bytes) = fs::read(here) {
                    serde_json::from_slice::<Value>(&bytes).map_err(|_| Failure::Damaged)?;
                }
            }
            _ => {}
        }
    }
    let mut added = Added::default();
    let mut adding = || -> Result<(), Failure> {
        for (i, part) in manifest.items.iter().enumerate() {
            watch.check()?;
            match part.kind {
                Kind::History => {
                    crate::cache::history::import(data, uid, watch.session, &read(i)?)
                        .map_err(|_| Failure::Disk)?;
                    // What was removed here since does not come back through another copy.
                    crate::real::scrub_restored(data, uid);
                    added.history = true;
                }
                Kind::Imported => {
                    let path = data.join(HISTORY_DIR).join(format!("{uid}.json"));
                    let new = read(i)?;
                    write(&|| imported(&path, &new))?;
                    added.imported = true;
                }
                Kind::OwnStickers | Kind::MyStickers => {
                    let own = part.kind == Kind::OwnStickers;
                    let dir = if own {
                        OWN_STICKERS_DIR
                    } else {
                        MY_STICKERS_DIR
                    };
                    let path = data.join(dir).join(format!("{uid}.json"));
                    let new = read(i)?;
                    write(&|| {
                        fs::create_dir_all(data.join(dir)).map_err(|_| Failure::Disk)?;
                        // What is here stays as it is when theirs cannot be read.
                        if let Err(e) = crate::real::restore_stickers(&path, own, &new) {
                            log::warn!("the stickers are not added: {}", e.kind());
                        }
                        Ok(())
                    })?;
                    added.stickers = true;
                }
                // The settings are the user's to decide: the window merges them. The chats,
                // drafts and writing data go into the running app, below.
                Kind::Prefs | Kind::Snapshot | Kind::Drafts | Kind::Writing => {}
                Kind::File => {
                    write(&|| file(data, uid, &item(i), part))?;
                    added.files += 1;
                }
            }
        }
        watch.check()
    };
    if let Err(failure) = adding() {
        return Err(if added == Added::default() {
            failure
        } else {
            Failure::Partly(added)
        });
    }
    if let Some(snapshot) = chats {
        add_snapshot(watch, snapshot);
    }
    if let Some(drafts) = unsent {
        add_drafts(watch, drafts);
    }
    if let Some(writing) = writing {
        add_writing(watch, writing);
    }
    transfer.dispatch(Command::MyStickers(
        zalor_model::my_stickers::MyStickersCommand::Load,
    ));
    Ok(())
}

fn snapshot_of(mut bytes: Vec<u8>, uid: &str, has_history: bool) -> Result<Snapshot, Failure> {
    // One of another shape would be dropped without a word by the running app.
    let version = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("version")?.as_u64());
    if version != Some(u64::from(zalor_model::SNAPSHOT_VERSION)) {
        return Err(Failure::Version);
    }
    let now = zalor_model::Timestamp(chrono::Utc::now().timestamp_millis());
    without_old_snoozes(&mut bytes, now);
    let mut snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(|e| {
        log::warn!(
            "the chats cannot be read: {:?} at {}",
            e.classify(),
            e.column()
        );
        Failure::Damaged
    })?;
    if snapshot.account.user_id.as_str() != uid {
        return Err(Failure::Damaged);
    }
    // The history has the messages, and knows which ones were removed here.
    if has_history {
        snapshot.messages.clear();
    }
    Ok(snapshot)
}

/// Chats, names, stars, folders and notes go into the running app, which keeps its own where
/// both have one, and saves them.
fn add_snapshot(watch: &Watch, snapshot: Snapshot) {
    let mut core = watch.transfer.model.lock();
    let follow_ups = core
        .state_mut()
        .apply(ClientEvent::Restored(Box::new(snapshot)));
    core.dispatch_all(follow_ups);
}

/// Adds the imported messages that are not here, by id.
fn imported(path: &Path, new: &[u8]) -> Result<(), Failure> {
    let new: Value = serde_json::from_slice(new).map_err(|_| Failure::Damaged)?;
    let mut here = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| Failure::Damaged)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({"version": 1, "conversations": {}})
        }
        Err(_) => return Err(Failure::Disk),
    };
    let from = new.get("conversations").and_then(Value::as_object);
    let into = here.get_mut("conversations").and_then(Value::as_object_mut);
    let (Some(from), Some(into)) = (from, into) else {
        return Err(Failure::Damaged);
    };
    for (conv, messages) in from {
        let list = into
            .entry(conv.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let (Some(list), Some(messages)) = (list.as_array_mut(), messages.as_array()) else {
            continue;
        };
        let ids: BTreeSet<String> = list
            .iter()
            .filter_map(|m| m.get("id")?.as_str().map(str::to_owned))
            .collect();
        let added = messages.iter().filter(|m| {
            m.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !ids.contains(id))
        });
        list.extend(added.cloned());
    }
    let bytes = serde_json::to_vec(&here).map_err(|_| Failure::Damaged)?;
    fs::create_dir_all(path.parent().ok_or(Failure::Disk)?).map_err(|_| Failure::Disk)?;
    zalo_client::session::write_private_with(path, &bytes, true).map_err(|_| Failure::Disk)
}

/// Own quick messages and words are added; planned messages arrive switched off, so that
/// the two devices never both send one.
fn add_writing(watch: &Watch, theirs: WritingData) {
    let mut core = watch.transfer.model.lock();
    let now = Timestamp(chrono::Utc::now().timestamp_millis());
    let merge = WritingOp::Merge(Box::new(theirs));
    let save = core.state_mut().writing_op(merge, now);
    core.dispatch_all(save);
}

fn read_drafts(bytes: &[u8]) -> Result<Drafts, Failure> {
    serde_json::from_slice(bytes).map_err(|_| Failure::Damaged)
}

/// A draft is added where there is none here. The pictures pasted into one stay behind.
fn add_drafts(watch: &Watch, theirs: Drafts) {
    let mut core = watch.transfer.model.lock();
    let new: Vec<(ConvId, StoredDraft)> = theirs
        .into_iter()
        .map(|(conv, mut draft)| {
            draft.images.clear();
            (ConvId::new(conv), draft)
        })
        .filter(|(conv, d)| {
            core.state().draft(conv).is_none() && (d.has_text() || d.quote.is_some())
        })
        .collect();
    let follow_ups = core
        .state_mut()
        .apply(ClientEvent::DraftsLoaded(new.clone()));
    core.dispatch_all(follow_ups);
    for (conv, draft) in new {
        core.dispatch(Command::SaveDraft {
            conv,
            draft: Some(draft),
        });
    }
}

/// Puts a downloaded file into this account's downloads under a name of its own, unless this
/// device has one for that address.
fn file(data: &Path, uid: &str, from: &Path, item: &Item) -> Result<(), Failure> {
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
    if download_index::load(data, uid)
        .lookup(&item.url, now)
        .is_some()
    {
        return Ok(());
    }
    let dir = download_index::downloads_dir(data, uid).ok_or(Failure::Disk)?;
    fs::create_dir_all(&dir).map_err(|_| Failure::Disk)?;
    let to = free_name(&dir, &item.name).ok_or(Failure::Disk)?;
    fs::rename(from, &to).map_err(|_| Failure::Disk)?;
    download_index::update(data, uid, |index| {
        index.record(&item.url, &to, item.size, item.saved, now);
    });
    Ok(())
}

/// A name in `dir` that nothing has, made from one another device sent: never a path.
fn free_name(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = crate::real::safe_name(name);
    crate::real::candidates(&name)
        .map(|n| dir.join(n))
        .find(|p| fs::symlink_metadata(p).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_of_another_version_is_said_so_and_not_dropped() {
        let other = zalor_model::SNAPSHOT_VERSION + 1;
        let bytes = format!(r#"{{"version":{other}}}"#).into_bytes();
        assert_eq!(snapshot_of(bytes, "1", false).err(), Some(Failure::Version));
    }

    #[test]
    fn no_name_from_outside_leaves_the_folder() {
        let dir = zalo_client::testing::TempDir::new("zalor-move-names");
        fs::write(dir.path().join("a.pdf"), b"mine").unwrap();
        for name in [
            "a.pdf",
            "../../etc/passwd",
            "/etc/passwd",
            "..",
            "",
            "c:\\x\\y.exe",
            "a\0b",
        ] {
            let to = free_name(dir.path(), name).expect("a name");
            assert_eq!(to.parent(), Some(dir.path()), "{name:?} -> {to:?}");
            assert!(!to.exists(), "{name:?} would replace a file");
        }
    }

    #[test]
    fn imported_messages_are_added_and_none_replaced() {
        let dir = zalo_client::testing::TempDir::new("zalor-move-imported");
        let path = dir.path().join("h/1.json");
        let file = |id: &str, text: &str| {
            format!(
                r#"{{"version":1,"conversations":{{"u:1":[{{"id":"{id}","text":"{text}"}}]}}}}"#
            )
        };
        imported(&path, file("1", "mine").as_bytes()).unwrap();
        imported(&path, file("1", "theirs").as_bytes()).unwrap();
        imported(&path, file("2", "new").as_bytes()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("mine") && text.contains("new") && !text.contains("theirs"));
    }
}
