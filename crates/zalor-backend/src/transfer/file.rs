//! The same move by way of a file, for devices without a common network: an encrypted backup
//! ([`crate::backup::archive`]) of the parts a move takes, read back into the same merge.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use zalor_ui::Password;
use zalor_ui::move_api::{Failure, SendOptions, Stage, What};

use super::payload::{self, Item, Kind, Manifest};
use super::receive::Staging;
use super::wire::VERSION;
use super::{Watch, merge};
use crate::backup::archive::{self, Dirs};
use crate::backup::{
    CACHE_DIR, DRAFTS_DIR, HISTORY_DIR, MESSAGES_DIR, MY_STICKERS_DIR, OWN_STICKERS_DIR,
};

/// The folder a phone writes a file in before the user says where it goes.
pub const OUT_DIR: &str = "move-out";
/// The largest file read: the same as a restore takes.
const MAX_FILE: u64 = 600 << 20;

/// The parts a file holds, under the names a restore knows them by.
const PARTS: [(Kind, &str); 6] = [
    (Kind::Snapshot, CACHE_DIR),
    (Kind::History, MESSAGES_DIR),
    (Kind::Imported, HISTORY_DIR),
    (Kind::Drafts, DRAFTS_DIR),
    (Kind::OwnStickers, OWN_STICKERS_DIR),
    (Kind::MyStickers, MY_STICKERS_DIR),
];

/// Writes what a move would take to `path`, sealed with `password` unless it is empty.
pub(super) fn save(
    watch: &Watch,
    path: &Path,
    password: &Password,
    options: &SendOptions,
) -> Result<(), Failure> {
    let transfer = &watch.transfer;
    let uid = watch.uid.as_str();
    // Downloaded files are not in a backup.
    let options = SendOptions {
        what: match options.what {
            What::All => What::NoFiles,
            other => other,
        },
        ..options.clone()
    };
    let payload = payload::collect(&transfer.model, &transfer.data, uid, &options, &|| {
        watch.check()
    })?;
    watch
        .shared
        .set_unread(payload::parts(&payload.list.unread));
    let dirs = Dirs {
        data: None,
        config: transfer.config.clone(),
    };
    // The settings as this computer keeps them, so that "Restore" takes them too, and whether
    // there is an app lock.
    let mut files: Vec<(String, Vec<u8>)> = archive::collect_files(&dirs, uid)
        .map_err(|_| Failure::Disk)?
        .into_iter()
        .map(|(name, bytes)| {
            let bytes = payload.hidden.scrub_bytes(bytes);
            (name, bytes)
        })
        .collect();
    if zalor_ui::restored_lock::has(uid) && !files.iter().any(|(n, _)| n == archive::LOCK_NOTE) {
        files.push((archive::LOCK_NOTE.to_owned(), b"true".to_vec()));
    }
    for (item, source) in payload.list.items.iter().zip(&payload.sources) {
        let name = match PARTS.iter().find(|(kind, _)| *kind == item.kind) {
            Some((_, dir)) => format!("{dir}/{uid}.json"),
            None if item.kind == Kind::Prefs => archive::MOVE_PREFS.to_owned(),
            None => continue,
        };
        let bytes = source.read(0, item.size).map_err(|_| Failure::Disk)?;
        files.push((name, bytes));
    }
    watch.check()?;
    let created = chrono::Utc::now().timestamp_millis();
    let mut bytes = archive::write_archive(&files, created).map_err(|_| Failure::Disk)?;
    if !password.0.is_empty() {
        bytes = archive::seal(&bytes, &password.0).ok_or(Failure::Disk)?;
    }
    // Beside it first, so that no half a backup is left under the name.
    let mut part = path.as_os_str().to_owned();
    part.push(".zalor-part");
    let part = PathBuf::from(part);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|_| Failure::Disk)?;
    }
    zalo_client::session::write_private_with(&part, &bytes, true).map_err(|_| Failure::Disk)?;
    let renamed = crate::cache::unless_signed_out(&transfer.data, uid, watch.session, || {
        fs::rename(&part, path)
    });
    if !matches!(renamed, Some(Ok(()))) {
        let _ = fs::remove_file(&part);
        return Err(renamed.map_or(Failure::NotSignedIn, |_| Failure::Disk));
    }
    watch.shared.set(Stage::Done {
        cut: payload.list.cut,
    });
    Ok(())
}

/// Reads the backup at `path`, asks as a move does, and merges it.
pub(super) fn open(watch: &Watch, path: &Path, password: &Password) -> Result<(), Failure> {
    let size = fs::metadata(path).map_err(|_| Failure::Disk)?.len();
    if size > MAX_FILE {
        return Err(Failure::NotBackup);
    }
    let mut bytes = fs::read(path).map_err(|_| Failure::Disk)?;
    if archive::is_sealed(&bytes) {
        bytes = archive::open(&bytes, &password.0).ok_or(Failure::WrongPassword)?;
    }
    let files = archive::read_archive(&bytes).map_err(|_| Failure::NotBackup)?;
    let uid = watch.uid.as_str();
    let staging = Staging::new(&watch.transfer.data, uid)?;
    staging.clear()?;
    let mut items = Vec::new();
    let mut prefs = Vec::new();
    for (name, data) in &files {
        let kind = if name == archive::MOVE_PREFS {
            prefs.clone_from(data);
            Kind::Prefs
        } else {
            let own = |dir: &str| *name == format!("{dir}/{uid}.json");
            match PARTS.iter().find(|(_, dir)| own(dir)) {
                Some((kind, _)) => *kind,
                None => continue,
            }
        };
        fs::write(staging.path().join(items.len().to_string()), data).map_err(|_| Failure::Disk)?;
        items.push(Item {
            kind,
            size: data.len() as u64,
            url: String::new(),
            name: String::new(),
            saved: false,
        });
    }
    // Nothing of this account in it.
    if !items.iter().any(|i| i.kind != Kind::Prefs) {
        return Err(Failure::OtherAccount);
    }
    let manifest = Manifest {
        version: VERSION,
        id: String::new(),
        uid: uid.to_owned(),
        cut: false,
        items,
        unread: Vec::new(),
    };
    watch.shared.set(Stage::Received {
        prefs: Arc::new(prefs),
    });
    let until = Instant::now() + watch.transfer.limits.total;
    while !watch.shared.apply.load(Ordering::SeqCst) {
        watch.check()?;
        if Instant::now() >= until {
            return Err(Failure::Expired);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    watch.shared.set(Stage::Applying);
    // Before anything of it is on the screen.
    if archive::had_app_lock(&files, uid) {
        zalor_ui::restored_lock::ask(uid);
    }
    merge::apply(watch, staging.path(), &manifest)?;
    watch.shared.set(Stage::Done { cut: false });
    Ok(())
}
