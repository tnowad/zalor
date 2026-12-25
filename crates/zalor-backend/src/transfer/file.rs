//! The same move by way of a file, for devices without a common network: an encrypted backup
//! ([`crate::backup::archive`]) of the parts a move takes, read back into the same merge.

use std::fs;
use std::io::{self, Read as _, Seek as _};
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
/// The largest file read, a part at a time.
const MAX_FILE: u64 = 600 << 20;
/// The largest file with a password: it is opened in memory.
const MAX_SEALED: u64 = 256 << 20;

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
    if !payload.list.unread.is_empty() {
        let unread = serde_json::to_vec(&payload.list.unread).map_err(|_| Failure::Disk)?;
        files.push((archive::MOVE_UNREAD.to_owned(), unread));
    }
    // The parts are read one at a time, as they go into the file.
    let parts = payload
        .list
        .items
        .iter()
        .zip(&payload.sources)
        .filter_map(|(item, source)| {
            let name = match PARTS.iter().find(|(kind, _)| *kind == item.kind) {
                Some((_, dir)) => format!("{dir}/{uid}.json"),
                None if item.kind == Kind::Prefs => archive::MOVE_PREFS.to_owned(),
                None => return None,
            };
            Some(source.read(0, item.size).map(|bytes| (name, bytes)))
        });
    watch.check()?;
    let created = chrono::Utc::now().timestamp_millis();
    let all = files.into_iter().map(Ok).chain(parts);
    let mut bytes = archive::write_archive_in_pieces(all, created).map_err(|_| Failure::Disk)?;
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
    let uid = watch.uid.as_str();
    let staging = Staging::new(&watch.transfer.data, uid)?;
    staging.clear()?;
    let read = stage(watch, staging.path(), path, password)?;
    // Nothing of this account in it.
    if !read.items.iter().any(|i| i.kind != Kind::Prefs) {
        return Err(Failure::OtherAccount);
    }
    let manifest = Manifest {
        version: VERSION,
        id: String::new(),
        uid: uid.to_owned(),
        cut: false,
        items: read.items,
        unread: read.unread,
    };
    // The same limits as for what comes over the network.
    if !manifest.sound(uid) {
        return Err(Failure::NotBackup);
    }
    staging.list(&manifest)?;
    watch.shared.set_unread(payload::parts(&manifest.unread));
    watch.shared.set(Stage::Received {
        prefs: Arc::new(read.prefs),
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
    if archive::had_app_lock(&read.notes, uid) {
        zalor_ui::restored_lock::ask(uid);
    }
    merge::apply(watch, staging.path(), &manifest)?;
    watch.shared.set(Stage::Done { cut: false });
    Ok(())
}

/// What a file held, its parts written into the staging folder.
#[derive(Default)]
struct Held {
    items: Vec<Item>,
    prefs: Vec<u8>,
    unread: Vec<Kind>,
    /// The entries that say whether there was an app lock.
    notes: Vec<(String, Vec<u8>)>,
}

/// Unpacks the file at `path` into `into`, a part at a time.
fn stage(watch: &Watch, into: &Path, path: &Path, password: &Password) -> Result<Held, Failure> {
    let uid = watch.uid.as_str();
    let mut file = fs::File::open(path).map_err(|_| Failure::Disk)?;
    let size = file.metadata().map_err(|_| Failure::Disk)?.len();
    let mut start = Vec::new();
    (&mut file)
        .take(16)
        .read_to_end(&mut start)
        .map_err(|_| Failure::Disk)?;
    file.rewind().map_err(|_| Failure::Disk)?;
    let source: Box<dyn io::Read> = if archive::is_sealed(&start) {
        // Opened whole: nothing of it can be trusted before all of it is.
        if size > MAX_SEALED {
            return Err(Failure::NotBackup);
        }
        let mut bytes = Vec::new();
        file.take(MAX_SEALED)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Disk)?;
        let bytes = archive::open_in_place(bytes, &password.0).ok_or(Failure::WrongPassword)?;
        Box::new(io::Cursor::new(bytes))
    } else {
        Box::new(file.take(MAX_FILE))
    };
    let mut held = Held::default();
    let mut failed = None;
    let done = archive::read_archive_in_pieces(source, payload::MAX_PART, &mut |name, data| {
        if let Err(failure) = watch.check() {
            failed = Some(failure);
            return Err(io::ErrorKind::Interrupted.into());
        }
        let own = |dir: &str| name == format!("{dir}/{uid}.json");
        let kind = if name == archive::MOVE_PREFS {
            held.prefs.clone_from(&data);
            Kind::Prefs
        } else if name == archive::MOVE_UNREAD {
            held.unread = serde_json::from_slice(&data).unwrap_or_default();
            return Ok(());
        } else if name == archive::LOCK_NOTE || name == "settings.json" {
            held.notes.push((name.to_owned(), data));
            return Ok(());
        } else if let Some((kind, _)) = PARTS.iter().find(|(_, dir)| own(dir)) {
            *kind
        } else {
            return Ok(());
        };
        let to = into.join(held.items.len().to_string());
        fs::write(to, &data).inspect_err(|_| failed = Some(Failure::Disk))?;
        held.items.push(Item {
            kind,
            size: data.len() as u64,
            url: String::new(),
            name: String::new(),
            saved: false,
        });
        Ok(())
    });
    match (failed, done) {
        (Some(failure), _) => Err(failure),
        (None, Err(_)) => Err(Failure::NotBackup),
        (None, Ok(())) => Ok(held),
    }
}
