//! Data and storage management: measuring what zalor keeps on disk and deleting what the user
//! asks to ("Data & storage" in Settings; `docs/re/storage-management.md`).
//!
//! Zalo PC splits its data folder into conversation data (the media of chats), the Zalo Received
//! Files folder, cache, system data and other accounts' data. zalor's storage maps onto the same
//! five parts:
//!
//! | Part | Zalo PC | zalor |
//! |---|---|---|
//! | chat data | `media/<uid>/` photos, videos, files, voice | `<data>/media/<uid>/ZaloDownloads/`: files opened, auto-downloaded or kept (`real::download_index`) |
//! | saved files | `Zalo Received Files` (ZARF) | files saved to the user's own folder; counted, never deleted |
//! | cache | Chromium cache, `Zalo Temp`, stickers, the old search index | `<cache>/media` (pictures and avatars), `<cache>/resp_cache`, `<cache>/tmp/<process>` (videos), `sticker-store/`, `search-index/` |
//! | system data | databases, settings | `chat-cache/`, `list-cache/`, `settings-cache/`, drafts, to-dos, sessions, keys, settings |
//! | other accounts | `<other uid>` folders | every per-account file of an account that is not signed in (chats, synced history, imported history, drafts, saved bank accounts, preferences); its login and keys stay |
//!
//! Everything here is plain file work on a [`Dirs`], so the tests run on a temporary directory.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zalo_client::accounts::{AccountDir, Holds, PER_ACCOUNT, account_entries};
use zalo_client::sync2::HistoryStore;
use zalor_model::storage::{
    ConvKind, ConvUsage, DiskSpace, HistoryAsk, HistoryKeep, MediaItem, MediaType, StorageReport,
};
use zalor_model::{AttachmentKind, ConvId, MessageBody, SpecialChat};
use zalor_ui::{
    CopyGroup, LeftFiles, StorageJob, StorageJobKind, StorageOutcome, StorageRequest,
    StorageStatus, Waker,
};

use crate::cache::history::{History, Limits};
use crate::lock_order::{self, Rank};
use crate::real::download_index::{self, DownloadIndex};

/// Finds a history imported by an earlier desktop version that is not `account`'s: whose it is
/// and its file. Only the desktop app reads imported histories.
pub type OldHistory = fn(data: &Path, account: &str) -> Option<(String, PathBuf)>;

/// Where zalor keeps things.
#[derive(Clone, Debug)]
pub struct Dirs {
    /// `session::data_dir()`.
    pub data: PathBuf,
    /// The XDG cache directory (`media/`, `resp_cache/`).
    pub cache: PathBuf,
    /// Where videos for the in-app player and files being opened go (`<cache>/tmp/<process>`).
    pub temp: PathBuf,
    /// Where the accounts' preferences are (`settings.json`'s directory).
    pub config: Option<PathBuf>,
    pub old_history: Option<OldHistory>,
}

impl Dirs {
    /// The real directories; `None` without a home directory.
    pub fn system() -> Option<Self> {
        let project = directories::ProjectDirs::from("", "", "zalor")?;
        Some(Self {
            data: project.data_dir().to_path_buf(),
            cache: project.cache_dir().to_path_buf(),
            temp: crate::real::temp_dir(),
            config: None,
            old_history: None,
        })
    }
}

/// A plain account id, never a path.
fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// ---- measuring -------------------------------------------------------------------------------

/// The size of a file, or of everything under a directory. Missing paths and symbolic links
/// count as nothing.
fn size_of(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(path).map_or(0, |entries| {
        entries.flatten().map(|e| size_of(&e.path())).sum()
    })
}

/// Deletes a file or a directory tree; returns the bytes it held. A missing path is fine.
fn remove_counted(path: &Path) -> io::Result<u64> {
    let bytes = size_of(path);
    let result = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => Err(e),
    };
    result.map(|()| bytes)
}

/// The ids the files and folders of `dir` are named for.
fn named_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let uid = name.split('.').next().unwrap_or_default();
            plain(uid).then(|| uid.to_owned())
        })
        .collect()
}

/// The folders of the accounts' files here that a removal may take.
fn account_dirs() -> impl Iterator<Item = &'static AccountDir> {
    PER_ACCOUNT.iter().filter(|d| d.holds != Holds::Keys)
}

/// Every account that has files here.
fn known_accounts(dirs: &Dirs) -> HashSet<String> {
    let mut found: HashSet<String> = account_dirs()
        .flat_map(|dir| named_in(&dirs.data.join(dir.name)))
        .collect();
    if let Some(config) = &dirs.config {
        found.extend(named_in(&config.join(zalor_ui::account_prefs::DIR)));
    }
    found
}

/// Everything `uid` has on disk besides its login and keys.
fn account_paths(dirs: &Dirs, uid: &str) -> Vec<PathBuf> {
    let data = &dirs.data;
    // The chat cache first: its folder goes before the stub.
    let mut paths = crate::cache::account_paths(data, uid);
    let config = dirs
        .config
        .iter()
        .map(|c| c.join(zalor_ui::account_prefs::DIR));
    for folder in account_dirs().map(|d| data.join(d.name)).chain(config) {
        for path in account_entries(&folder, uid) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// The copies of `account`'s messages beside the long history: synced from the phone, imported,
/// and those that could not be applied.
fn history_copies(data: &Path, account: &str) -> Vec<PathBuf> {
    let Some(set_aside) = crate::cache::set_aside_dir(data, account) else {
        return Vec::new();
    };
    let imported = data.join("imported-history");
    vec![
        HistoryStore::dir_in(data, account),
        imported.join(format!("{account}.json")),
        // What an interrupted write of it left.
        imported.join(format!("{account}.json.tmp")),
        set_aside,
        data.join(crate::aside::DIR).join(account),
    ]
}

/// The bytes [`clear_history`] is after.
fn history_size(data: &Path, account: &str) -> u64 {
    let long = crate::cache::history::path_for(data, account);
    let copies = history_copies(data, account);
    long.iter().chain(&copies).map(|p| size_of(p)).sum()
}

/// Deletes the message history of `account` on this device, and the search index made from it.
/// What was recalled or deleted stays remembered, and nothing as old as what went is stored
/// again. The newest messages of each chat stay in the chat cache. Returns the bytes freed.
///
/// The copies go first: stopped half-way, what is left is still shown in the sizes and none of
/// it comes back into what is already deleted.
pub fn clear_history(dirs: &Dirs, account: &str, now_ms: i64) -> io::Result<u64> {
    delete_history(&dirs.data, account, Deletion::Asked(now_ms))
}

/// Where a deletion that was asked for and has not finished is noted, with its time.
pub(crate) fn pending_history_deletion(data: &Path, account: &str) -> Option<PathBuf> {
    plain(account).then(|| data.join(HISTORY_DELETION).join(account))
}

/// Folder of the notes of [`pending_history_deletion`].
const HISTORY_DELETION: &str = "history-deletion";

/// The notes this process has acted on: a deletion is taken up again once per start, however
/// often the history is read, and held so that whoever reads meanwhile waits.
static TRIED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Finishes a deletion that a killed process or an error left half done. Only what was there
/// when it was asked for goes: what came later (a phone sync, an import, new messages) was
/// never meant. Not while a copy of the history is being made.
pub(crate) fn finish_history_deletion(data: &Path, account: &str) {
    let Some(note) = pending_history_deletion(data, account) else {
        return;
    };
    let mut tried = lock_order::ranked(Rank::Deletions, || {
        TRIED.lock().unwrap_or_else(PoisonError::into_inner)
    });
    if tried.contains(&note) {
        return;
    }
    let Ok(asked) = fs::read_to_string(&note) else {
        return;
    };
    // A note that does not say when says nothing about what may go.
    let Ok(asked) = asked.parse() else {
        return;
    };
    // Held by the deletion itself while it runs, and by an export or a backup.
    let Some(_alone) = zalor_model::storage::delete_history_use(account) else {
        return;
    };
    tried.insert(note);
    if let Err(e) = delete_history(data, account, Deletion::Finish(asked)) {
        log::warn!("cannot finish deleting the message history: {}", e.kind());
    }
}

/// Removes the files under `path` last written no later than `until`, and the folders that
/// leaves empty.
fn remove_older(path: &Path, until: SystemTime) -> io::Result<()> {
    let found = match fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if found.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_older(&entry?.path(), until)?;
        }
        // Stays while something newer is in it.
        let _ = fs::remove_dir(path);
    } else if found.modified()? <= until {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Takes the messages no newer than `asked` out of the imported history at `path`. An import
/// or a restore since rewrites the file with the old ones still in it, so the file's own time
/// says nothing. One that cannot be read goes when it was last written by then.
fn forget_imported(path: &Path, asked: i64) -> io::Result<()> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
    let Some((mut history, conversations)) = parsed.and_then(|mut history| {
        let conversations = history.get_mut("conversations")?.as_object_mut()?;
        let conversations = std::mem::take(conversations);
        Some((history, conversations))
    }) else {
        return remove_older(path, time_of(asked));
    };
    let mut kept = serde_json::Map::new();
    for (conversation, mut messages) in conversations {
        if let Some(list) = messages.as_array_mut() {
            list.retain(|m| m["ts_ms"].as_i64().is_some_and(|ts| ts > asked));
            if !list.is_empty() {
                kept.insert(conversation, messages);
            }
        }
    }
    if kept.is_empty() {
        return fs::remove_file(path);
    }
    history["conversations"] = kept.into();
    let bytes = serde_json::to_vec(&history).map_err(io::Error::other)?;
    zalo_client::session::write_private_with(path, &bytes, true).map_err(io::Error::other)
}

fn time_of(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

#[derive(Clone, Copy)]
enum Deletion {
    /// Asked for now: all there is.
    Asked(i64),
    /// Taken up again: what was there at the time it was asked for.
    Finish(i64),
}

fn delete_history(data: &Path, account: &str, deletion: Deletion) -> io::Result<u64> {
    let Some(note) = pending_history_deletion(data, account) else {
        return Ok(0);
    };
    let (Deletion::Asked(now_ms) | Deletion::Finish(now_ms)) = deletion;
    if matches!(deletion, Deletion::Asked(_)) {
        // Should it fail now, the next start takes it up, not the next read.
        let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
        tried.insert(note.clone());
    }
    let note_it =
        || zalo_client::session::write_private_with(&note, now_ms.to_string().as_bytes(), true);
    // On a full disk there may be no room for the note: what goes first makes it.
    let noted = note_it().is_ok();
    // What a move has brought and not added yet, and a file written for one.
    for dir in [crate::transfer::DIR, crate::transfer::OUT_DIR] {
        match fs::remove_dir_all(data.join(dir).join(account)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    // A sync or a search that started before this must not write what it read.
    crate::real::scrub::history_deleting(data, account);
    let before = history_size(data, account);
    {
        // Not between a sync's read and write of the synced copy.
        let _synced = crate::real::scrub::synced();
        let mut files = crate::cache::files(data);
        files.removing();
        let synced = HistoryStore::dir_in(data, account);
        for path in history_copies(data, account) {
            match deletion {
                Deletion::Asked(_) => {
                    remove_counted(&path)?;
                }
                Deletion::Finish(asked) if path == synced => {
                    HistoryStore::open(&path)
                        .forget_until(u64::try_from(asked).unwrap_or(0))
                        .map_err(io::Error::other)?;
                }
                Deletion::Finish(asked) if path.extension().is_some_and(|e| e == "json") => {
                    forget_imported(&path, asked)?;
                }
                Deletion::Finish(asked) => remove_older(&path, time_of(asked))?,
            }
        }
        if !noted && let Err(e) = note_it() {
            // Gone on regardless: a failure from here on is reported to who asked.
            log::warn!("cannot note the deletion of the history: {e}");
        }
        // Again: a search may have listed the copies while they were being removed.
        crate::real::scrub::history_deleting(data, account);
        crate::real::scrub::forget_search_index(data, account)?;
    }
    if let Some(history) = History::open(data, account).filter(History::exists) {
        // Asked now: everything older than a day from now, all of it whatever the clocks say.
        // Taken up again: what is as old as the request, and nothing that came since.
        let all = Limits {
            max_bytes: 0,
            max_age_ms: 1,
        };
        let now = now_ms.saturating_add(match deletion {
            Deletion::Asked(_) => 24 * 60 * 60 * 1000,
            Deletion::Finish(_) => 1,
        });
        let mut files = crate::cache::files(data);
        files.removing();
        // Arriving messages and reads go on between two conversations of a long history.
        let (done, _) = files.with_pauses(|pause| history.enforce_pausing(all, now, pause));
        // Those that cannot be opened go unread; what was asked for is that they go.
        if done?.0 > 0 {
            history.remove_unread(now_ms)?;
        }
        let _files = crate::cache::files(data);
        history.forget_damaged_copies();
    }
    remove_counted(&note)?;
    Ok(before.saturating_sub(history_size(data, account)))
}

/// Deletes every file downloaded or opened from chats for `account`; saved files stay, and so
/// does one changed since it was downloaded.
pub fn clear_downloads(dirs: &Dirs, account: &str) -> io::Result<u64> {
    let urls: Vec<String> = download_index::load(&dirs.data, account)
        .entries()
        .filter(|(_, e)| !e.saved)
        .map(|(url, _)| url.to_owned())
        .collect();
    delete_items(dirs, account, &urls)
}

/// What the cache is: pictures and avatars, the "not found" list, temporary videos, and the
/// search index and sticker store of `account`. Other accounts' files count as theirs.
fn cache_paths(dirs: &Dirs, account: &str) -> Vec<PathBuf> {
    let mut paths = vec![
        dirs.cache.join("media"),
        dirs.cache.join("resp_cache"),
        dirs.temp.clone(),
    ];
    paths.extend(
        account_dirs()
            .filter(|d| d.holds == Holds::Cache)
            .map(|d| dirs.data.join(d.name).join(format!("{account}.json"))),
    );
    paths
}

/// The conversations of `account` and the downloaded URLs of each, from its chat cache.
struct Chats {
    kinds: BTreeMap<ConvId, ConvKind>,
    /// URL to the conversation and kind of attachment.
    urls: HashMap<String, (ConvId, AttachmentKind)>,
}

impl Chats {
    fn load(data: &Path, account: &str) -> Self {
        let mut chats = Self {
            kinds: BTreeMap::new(),
            urls: HashMap::new(),
        };
        let Some(snapshot) =
            crate::cache::path_for(data, account).and_then(|path| crate::cache::load(&path))
        else {
            return chats;
        };
        for c in &snapshot.conversations {
            let kind = if matches!(c.special, SpecialChat::Official { .. }) {
                ConvKind::Official
            } else if c.id.as_str().starts_with("g:") {
                ConvKind::Group
            } else {
                ConvKind::Person
            };
            chats.kinds.insert(c.id.clone(), kind);
        }
        for cached in &snapshot.messages {
            for m in &cached.messages {
                if let MessageBody::Attachment(a) = &m.body {
                    for url in [&a.url, &a.full_url].into_iter().flatten() {
                        chats
                            .urls
                            .insert(url.clone(), (cached.conv.clone(), a.kind));
                    }
                }
            }
        }
        chats
    }
}

/// Measures everything. `account` is the signed-in account (its data is chat data and system
/// data; the rest is "other accounts").
pub fn scan(dirs: &Dirs, account: &str, now_ms: u64) -> StorageReport {
    let data = &dirs.data;
    let mut report = StorageReport {
        at_ms: now_ms,
        ..StorageReport::default()
    };
    let mut others: HashSet<String> = known_accounts(dirs);
    others.remove(account);
    let mut other_paths: Vec<PathBuf> =
        others.iter().flat_map(|u| account_paths(dirs, u)).collect();
    if let Some((owner, path)) = dirs.old_history.and_then(|find| find(data, account)) {
        others.insert(owner);
        other_paths.push(path);
    }
    report.other_account_count = others.len();
    report.other_accounts = other_paths.iter().map(|p| size_of(p)).sum();
    let others_in_data: u64 = other_paths
        .iter()
        .filter(|p| p.starts_with(data))
        .map(|p| size_of(p))
        .sum();
    report.chat_data = download_index::downloads_dir(data, account).map_or(0, |d| size_of(&d));
    let cache = cache_paths(dirs, account);
    report.cache = cache.iter().map(|p| size_of(p)).sum();
    let cache_in_data: u64 = cache
        .iter()
        .filter(|p| p.starts_with(data))
        .map(|p| size_of(p))
        .sum();
    report.history = crate::cache::history::path_for(data, account).map_or(0, |p| size_of(&p));
    report.history_synced = history_copies(data, account)
        .iter()
        .map(|p| size_of(p))
        .sum();
    report.history_messages =
        History::open(data, account)
            .filter(History::exists)
            .map_or(0, |history| {
                let _files = crate::cache::files(data);
                history.messages_size()
            });
    report.history_ask = history_ask(data, account);
    report.system = size_of(data)
        .saturating_sub(report.history)
        .saturating_sub(report.chat_data)
        .saturating_sub(others_in_data)
        .saturating_sub(cache_in_data);

    let index = download_index::load(data, account);
    let chats = Chats::load(data, account);
    let mut per_conv: BTreeMap<ConvId, ConvUsage> = BTreeMap::new();
    let mut items = Vec::new();
    for (url, entry) in index.entries() {
        let present = fs::metadata(&entry.path).is_ok_and(|m| m.is_file());
        if !present {
            continue;
        }
        if entry.saved {
            report.saved_files += entry.size;
            continue;
        }
        let Some((conv, kind)) = chats.urls.get(url) else {
            continue;
        };
        let usage = per_conv.entry(conv.clone()).or_insert_with(|| ConvUsage {
            conv: conv.clone(),
            kind: chats.kinds.get(conv).copied(),
            ..ConvUsage::default()
        });
        let media = MediaType::from(*kind);
        let slot = match media {
            MediaType::Photos => &mut usage.photos,
            MediaType::Videos => &mut usage.videos,
            MediaType::Voice => &mut usage.voice,
            MediaType::Files => &mut usage.files,
        };
        *slot += entry.size;
        items.push(MediaItem {
            url: url.to_owned(),
            conv: conv.clone(),
            media,
            name: Path::new(&entry.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            size: entry.size,
        });
    }
    items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.url.cmp(&b.url)));
    report.items = items;
    report.disk = disk_space(data);
    let mut conversations: Vec<ConvUsage> = per_conv.into_values().collect();
    conversations.sort_by(|a, b| b.total().cmp(&a.total()).then_with(|| a.conv.cmp(&b.conv)));
    report.conversations = conversations;
    report
}

/// The free and total bytes of the disk `path` (or its closest existing parent) is on.
fn disk_space(path: &Path) -> Option<DiskSpace> {
    let existing = path.ancestors().find(|p| p.exists())?;
    Some(DiskSpace {
        free: fs4::available_space(existing).ok()?,
        total: fs4::total_space(existing).ok()?,
    })
}

// ---- deleting --------------------------------------------------------------------------------

/// Clears the cache ([`cache_paths`]). Chat history is not touched. Returns the bytes freed.
pub fn clear_cache(dirs: &Dirs, account: &str) -> io::Result<u64> {
    let mut freed = 0;
    let mut failure = None;
    for path in cache_paths(dirs, account) {
        // A folder put there as a link holds someone else's files.
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            log::warn!("a cache folder is a link: what it holds is left");
            continue;
        }
        // The directories stay (the picture cache writes into `media/` without creating it first
        // in some paths); only what is inside goes.
        let result = if path.is_dir() {
            fs::read_dir(&path).and_then(|entries| {
                entries
                    .flatten()
                    .try_fold(0, |sum, e| remove_counted(&e.path()).map(|n| sum + n))
            })
        } else {
            remove_counted(&path)
        };
        match result {
            Ok(n) => freed += n,
            Err(e) => failure = Some(e),
        }
    }
    failure.map_or(Ok(freed), Err)
}

/// Deletes the downloaded media of `types` of `convs` for `account`. Messages stay. Returns the
/// bytes freed.
pub fn clear_conversations(
    dirs: &Dirs,
    account: &str,
    convs: &[ConvId],
    types: &[MediaType],
) -> io::Result<u64> {
    let chats = Chats::load(&dirs.data, account);
    let index = download_index::load(&dirs.data, account);
    let wanted: HashSet<&ConvId> = convs.iter().collect();
    let urls: Vec<String> = index
        .entries()
        .filter(|(url, e)| {
            !e.saved
                && chats.urls.get(*url).is_some_and(|(conv, kind)| {
                    wanted.contains(conv) && types.contains(&MediaType::from(*kind))
                })
        })
        .map(|(url, _)| url.to_owned())
        .collect();
    delete_items(dirs, account, &urls)
}

/// Deletes these downloaded files of `account`; a file the user saved is left, as is one outside
/// the account's download folder or no longer what was downloaded
/// ([`download_index::DownloadIndex::may_delete`]). One that cannot be removed now (Windows,
/// while another program has it open) stays in the index, to be tried again. Returns the bytes
/// freed.
pub fn delete_items(dirs: &Dirs, account: &str, urls: &[String]) -> io::Result<u64> {
    let removal = delete_listed(dirs, account, urls)?;
    removal.failure.map_or(Ok(removal.bytes), Err)
}

/// What became of a list of downloads that were to be removed.
#[derive(Default)]
pub struct Removal {
    pub bytes: u64,
    pub removed: usize,
    /// Still on the device.
    pub left: Vec<String>,
    failure: Option<io::Error>,
}

impl Removal {
    fn outcome(self) -> StorageOutcome {
        if self.left.is_empty() {
            return StorageOutcome::Cleared {
                job: StorageJobKind::Conversations,
                bytes: self.bytes,
            };
        }
        let detail = self.failure.map(|e| e.to_string()).unwrap_or_default();
        StorageOutcome::Partly {
            removed: self.removed,
            left: LeftFiles(self.left),
            detail,
        }
    }
}

fn delete_listed(dirs: &Dirs, account: &str, urls: &[String]) -> io::Result<Removal> {
    let Some(kept) = download_index::downloads_dir(&dirs.data, account) else {
        return Ok(Removal::default());
    };
    download_index::update(&dirs.data, account, |index| {
        Ok(remove_entries(index, &kept, urls))
    })
}

/// Removes the downloads of `urls` that are ours to remove, and takes them off `index`.
fn remove_entries(index: &mut DownloadIndex, kept: &Path, urls: &[String]) -> Removal {
    let wanted: HashSet<&str> = urls.iter().map(String::as_str).collect();
    let urls: Vec<String> = index
        .entries()
        .filter(|(url, e)| !e.saved && wanted.contains(url) && Path::new(&e.path).starts_with(kept))
        .map(|(url, _)| url.to_owned())
        .collect();
    let mut removal = Removal::default();
    for url in urls {
        let Some(entry) = index.forget(&url) else {
            continue;
        };
        if !index.may_delete(&entry) {
            continue;
        }
        match remove_counted(Path::new(&entry.path)) {
            Ok(n) => {
                removal.bytes += n;
                removal.removed += 1;
            }
            Err(e) => {
                removal.failure = Some(e);
                removal.left.push(url.clone());
                index.restore(url, entry);
            }
        }
    }
    removal
}

/// [`delete_items`] for duplicates: what each group would remove is looked at again first, and
/// one readable copy of every content (of every group, when they only look alike) stays. The
/// review that chose them may be old.
pub fn delete_copies(dirs: &Dirs, account: &str, groups: &[CopyGroup]) -> io::Result<Removal> {
    let Some(kept) = download_index::downloads_dir(&dirs.data, account) else {
        return Ok(Removal::default());
    };
    // Under the index's lock: nothing changes between the look and the deletion.
    download_index::update(&dirs.data, account, |index| {
        let (urls, mut kept_after_all) = choose_copies(index, groups);
        let mut removal = remove_entries(index, &kept, &urls);
        removal.left.append(&mut kept_after_all);
        Ok(removal)
    })
}

fn missing(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// What of `groups` may go, and what has to stay after all.
fn choose_copies(index: &DownloadIndex, groups: &[CopyGroup]) -> (Vec<String>, Vec<String>) {
    let going: HashSet<&str> = groups
        .iter()
        .flat_map(|g| g.remove.iter().map(String::as_str))
        .collect();
    let path_of: HashMap<&str, (&str, u64)> = index
        .entries()
        .map(|(url, e)| (url, (e.path.as_str(), e.size)))
        .collect();
    // Two names may be one file.
    let going_paths: HashSet<&str> = going
        .iter()
        .filter_map(|u| path_of.get(u).map(|p| p.0))
        .collect();
    let read = |url: &str| {
        let (path, size) = path_of.get(url)?;
        let meta = std::fs::symlink_metadata(path).ok()?;
        (meta.is_file() && meta.len() == *size)
            .then(|| std::fs::read(path).ok())
            .flatten()
    };
    let mut urls = Vec::new();
    // Kept after all: the last copy of its content.
    let mut kept_after_all = Vec::new();
    for group in groups {
        let kept: Vec<Vec<u8>> = group
            .keep
            .iter()
            .filter(|u| {
                !going.contains(u.as_str())
                    && path_of
                        .get(u.as_str())
                        .is_some_and(|p| !going_paths.contains(p.0))
            })
            .filter_map(|u| read(u))
            .collect();
        // Contents of which a copy has been left in place.
        let mut left: Vec<Vec<u8>> = Vec::new();
        let mut one_left = !kept.is_empty();
        for url in &group.remove {
            let Some(content) = read(url) else {
                // Gone already: it only leaves the index. There but not readable: it stays.
                match path_of.get(url.as_str()) {
                    Some((path, _)) if missing(path) => urls.push(url.clone()),
                    Some(_) => kept_after_all.push(url.clone()),
                    None => {}
                }
                continue;
            };
            let has_copy = if group.exact {
                kept.contains(&content) || left.contains(&content)
            } else {
                one_left
            };
            if has_copy {
                urls.push(url.clone());
            } else {
                left.push(content);
                one_left = true;
                kept_after_all.push(url.clone());
            }
        }
    }
    (urls, kept_after_all)
}

/// Removes the data of every account but `account`. Their login and keys (`session.json`,
/// `e2ee/`, trust links) stay, so signing in to one again still works.
pub fn clear_other_accounts(dirs: &Dirs, account: &str) -> io::Result<u64> {
    // Without knowing who is signed in, every account would be another one.
    if !plain(account) {
        return Err(io::Error::other("no account is signed in"));
    }
    // Not under a cache write that is still of an account signed in a moment ago.
    let mut files = crate::cache::files(&dirs.data);
    files.removing();
    let mut paths: Vec<PathBuf> = known_accounts(dirs)
        .iter()
        .filter(|uid| *uid != account)
        .flat_map(|uid| account_paths(dirs, uid))
        .collect();
    paths.extend(
        dirs.old_history
            .and_then(|find| find(&dirs.data, account))
            .map(|(_, path)| path),
    );
    let mut freed = 0;
    let mut failure = None;
    for path in paths {
        match remove_counted(&path) {
            Ok(n) => freed += n,
            Err(e) => failure = Some(e),
        }
    }
    failure.map_or(Ok(freed), Err)
}

fn record_limits(data: &Path, keep: HistoryKeep) {
    let Ok(entries) = fs::read_dir(data.join(crate::cache::history::DIR_NAME)) else {
        return;
    };
    let _files = crate::cache::files(data);
    for entry in entries.flatten() {
        let uid = entry.file_name().into_string().unwrap_or_default();
        if let Some(history) = History::open(data, &uid)
            && history.exists()
            && let Err(e) = history.set_limits(keep)
        {
            log::warn!("cannot record the history limits: {}", e.kind());
        }
    }
}

/// Whether the account's history and Settings disagree on the limits.
fn history_ask(data: &Path, account: &str) -> Option<HistoryAsk> {
    let history = History::open(data, account).filter(History::exists)?;
    let set = crate::real::file_prefs::current().history_keep();
    match history.limits() {
        Ok(Some(kept)) => (kept != set).then_some(HistoryAsk::Differs(kept)),
        Ok(None) if set.keeps_everything() => None,
        _ => Some(HistoryAsk::Unknown),
    }
}

/// Removes everything of account `uid` but its login and keys.
pub fn forget(dirs: &Dirs, uid: &str) -> io::Result<()> {
    if !plain(uid) {
        return Ok(());
    }
    // Not under a cache write that is still of that account.
    let _files = crate::cache::files(&dirs.data);
    let mut failure = None;
    for path in account_paths(dirs, uid) {
        if let Err(e) = remove_counted(&path) {
            failure = Some(e);
        }
    }
    failure.map_or(Ok(()), Err)
}

// ---- the runner ------------------------------------------------------------------------------

/// Runs storage jobs for the Settings page and reports their status.
#[derive(Clone)]
pub struct StorageRunner {
    status: Arc<Mutex<StorageStatus>>,
    dirs: Dirs,
    waker: Waker,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

impl StorageRunner {
    pub fn new(dirs: Dirs, waker: Waker) -> Self {
        Self {
            status: Arc::default(),
            dirs,
            waker,
        }
    }

    pub fn status(&self) -> StorageStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn update(&self, f: impl FnOnce(&mut StorageStatus)) {
        f(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
        self.waker.wake();
    }

    /// Removes, on its own thread, what an account removed from this device leaves besides what
    /// signing out removes: everything but its login and keys ([`forget`]).
    pub fn forget_account(&self, uid: &str) {
        let (dirs, uid) = (self.dirs.clone(), uid.to_owned());
        let spawned = std::thread::Builder::new()
            .name("zalor-forget".into())
            .spawn(move || {
                if let Err(e) = forget(&dirs, &uid) {
                    log::warn!("cannot remove an account's files: {}", e.kind());
                }
            });
        if let Err(e) = spawned {
            log::warn!("cannot remove an account's files: {e}");
        }
    }

    /// Starts `request` on its own thread. Ignored while another job runs.
    pub fn start(&self, request: StorageRequest) {
        if let StorageJob::HistoryLimits(keep) = request.job {
            return self.record_limits(keep);
        }
        {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            if status.busy {
                return;
            }
            status.busy = true;
            status.outcome = None;
        }
        self.waker.wake();
        // Read where the user asked: the report is for that sign-in only.
        let session = crate::cache::sign_outs(&self.dirs.data, &request.account);
        let runner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-storage".into())
            .spawn(move || runner.run(&request, session));
        if let Err(e) = spawned {
            self.update(|s| {
                s.busy = false;
                s.outcome = Some(StorageOutcome::Failed {
                    job: StorageJobKind::Cache,
                    detail: e.to_string(),
                });
            });
        }
    }

    /// Records the chosen limits with every account's history, also while a job runs.
    fn record_limits(&self, keep: HistoryKeep) {
        let (data, runner) = (self.dirs.data.clone(), self.clone());
        let spawned = std::thread::Builder::new()
            .name("zalor-storage".into())
            .spawn(move || {
                record_limits(&data, keep);
                runner.update(|s| {
                    if let Some(report) = &mut s.report {
                        report.history_ask = None;
                    }
                });
            });
        if let Err(e) = spawned {
            log::warn!("cannot record the history limits: {e}");
        }
    }

    /// Ends a job that removed named downloads.
    fn removed(&self, request: &StorageRequest, removal: io::Result<Removal>) {
        let outcome = match removal {
            Ok(removal) => {
                if let Some(e) = &removal.failure {
                    log::warn!("some downloads could not be removed: {e}");
                }
                removal.outcome()
            }
            Err(e) => {
                log::warn!("storage clean-up failed: {e}");
                StorageOutcome::Failed {
                    job: StorageJobKind::Conversations,
                    detail: e.to_string(),
                }
            }
        };
        let report = scan(&self.dirs, request.account.as_str(), now_ms());
        self.update(|s| {
            s.busy = false;
            s.report = Some(report);
            s.outcome = Some(outcome);
        });
    }

    fn run(&self, request: &StorageRequest, session: u64) {
        let (dirs, account) = (&self.dirs, request.account.as_str());
        let cleared = match &request.job {
            StorageJob::Scan | StorageJob::HistoryLimits(_) => None,
            StorageJob::ClearCache => Some((StorageJobKind::Cache, clear_cache(dirs, account))),
            StorageJob::ClearConversations { convs, types } => Some((
                StorageJobKind::Conversations,
                clear_conversations(dirs, account, convs, types),
            )),
            StorageJob::DeleteItems(urls) => {
                return self.removed(request, delete_listed(dirs, account, urls));
            }
            StorageJob::DeleteCopies(groups) => {
                return self.removed(request, delete_copies(dirs, account, groups));
            }
            StorageJob::ClearHistory => {
                let Some(_alone) = zalor_model::storage::delete_history_use(account) else {
                    let report = scan(dirs, account, now_ms());
                    return self.update(|s| {
                        s.busy = false;
                        s.report = Some(report);
                        s.outcome = Some(StorageOutcome::HistoryInUse);
                    });
                };
                let now = i64::try_from(now_ms()).unwrap_or(i64::MAX);
                Some((StorageJobKind::History, clear_history(dirs, account, now)))
            }
            StorageJob::StartOver => {
                let done = crate::cache::system_store()
                    .ok_or_else(|| io::Error::other("no secret store"))
                    .and_then(|store| crate::aside::start_over(&dirs.data, account, &*store));
                let report = scan(dirs, account, now_ms());
                return self.update(|s| {
                    s.busy = false;
                    s.report = Some(report);
                    s.outcome = Some(match done {
                        Ok(_) => StorageOutcome::StartedOver,
                        Err(e) => {
                            log::warn!("cannot start over: {e}");
                            StorageOutcome::Failed {
                                job: StorageJobKind::History,
                                detail: e.to_string(),
                            }
                        }
                    });
                });
            }
            StorageJob::ClearDownloads => Some((
                StorageJobKind::Conversations,
                clear_downloads(dirs, account),
            )),
            StorageJob::ClearOtherAccounts => Some((
                StorageJobKind::OtherAccounts,
                clear_other_accounts(dirs, account),
            )),
        };
        let outcome = cleared.map(|(job, result)| match result {
            Ok(bytes) => StorageOutcome::Cleared { job, bytes },
            Err(e) => {
                log::warn!("storage clean-up failed: {e}");
                StorageOutcome::Failed {
                    job,
                    detail: e.to_string(),
                }
            }
        });
        let report = scan(dirs, account, now_ms());
        let gone = crate::cache::sign_outs(&dirs.data, account) != session;
        self.update(|s| {
            s.busy = false;
            account.clone_into(&mut s.account);
            s.report = (!gone).then_some(report);
            s.outcome = outcome.filter(|_| !gone);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real::download_index::DownloadIndex;
    use zalo_client::testing::TempDir;

    fn dirs(root: &TempDir) -> Dirs {
        Dirs {
            data: root.path().join("data"),
            cache: root.path().join("cache"),
            temp: root.path().join("tmp"),
            config: Some(root.path().join("config")),
            old_history: None,
        }
    }

    #[test]
    fn forgetting_an_account_takes_all_of_its_files_and_no_other() {
        let root = TempDir::new("zalor-forget");
        let d = dirs(&root);
        let of = |uid: &str| {
            [
                d.data.join(format!("imported-history/{uid}.json")),
                d.data.join(format!("attachments/{uid}.json")),
                d.data.join(format!("drafts/{uid}.json")),
                d.data.join(format!("media/{uid}/ZaloDownloads/a.pdf")),
                d.config
                    .as_ref()
                    .unwrap()
                    .join(format!("accounts/{uid}.json")),
            ]
        };
        let keys = d.data.join("e2ee/old.json");
        for file in of("old").iter().chain(&of("me")).chain([&keys]) {
            put(file, 1);
        }
        forget(&d, "old").unwrap();
        for file in of("old") {
            assert!(!file.exists(), "{}", file.display());
        }
        for file in of("me").iter().chain([&keys]) {
            assert!(file.exists(), "{}", file.display());
        }
    }

    #[test]
    fn the_names_shared_with_the_command_line_match() {
        assert_eq!(
            zalo_client::accounts::PREFS_DIR,
            zalor_ui::account_prefs::DIR
        );
    }

    fn put(path: &Path, len: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; len]).unwrap();
    }

    /// Account `me` with a chat cache of two conversations (a group, a person), downloaded
    /// files of both, a saved file; account `old` with some data; some cache.
    fn setup(d: &Dirs) {
        use zalor_model::{Attachment, Conversation, ConversationKind, IncomingMessage};
        let msg = |id: &str, url: &str, kind| IncomingMessage {
            server_id: zalor_model::MsgId::new(id),
            local_id: None,
            sender: zalor_model::UserId::new("x"),
            ts: zalor_model::Timestamp(1),
            body: MessageBody::Attachment(Attachment {
                kind,
                url: Some(url.to_owned()),
                ..Attachment::default()
            }),
            reactions: zalor_model::Reactions::default(),
        };
        let mut snapshot: zalor_model::Snapshot = serde_json::from_value(serde_json::json!({
            "version": zalor_model::SNAPSHOT_VERSION,
            "account": {"user_id": "me", "display_name": "Me", "phone": null, "avatar_url": null},
            "profiles": [], "conversations": [], "messages": []
        }))
        .unwrap();
        snapshot.conversations = vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 3 },
                "Team",
            ),
            Conversation::new(
                ConvId::new("u:2"),
                ConversationKind::Direct {
                    peer: zalor_model::UserId::new("2"),
                },
                "An",
            ),
        ];
        snapshot.messages = vec![
            zalor_model::CachedMessages {
                conv: ConvId::new("g:1"),
                messages: vec![msg("a", "https://x/doc.pdf", AttachmentKind::File)],
            },
            zalor_model::CachedMessages {
                conv: ConvId::new("u:2"),
                messages: vec![
                    msg("b", "https://x/v.m4a", AttachmentKind::Voice),
                    msg("c", "https://x/big.pdf", AttachmentKind::File),
                ],
            },
        ];
        let path = d.data.join("chat-cache").join("me.json");
        put(&path, 0);
        fs::write(&path, serde_json::to_vec(&snapshot).unwrap()).unwrap();

        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        let mut index = DownloadIndex::default();
        for (url, name, len) in [
            ("https://x/doc.pdf", "doc.pdf", 1000),
            ("https://x/v.m4a", "v.m4a", 300),
            ("https://x/big.pdf", "big.pdf", 5000),
        ] {
            put(&kept.join(name), len);
            index.record(url, &kept.join(name), len as u64, false, now_ms());
        }
        let saved = d.data.join("..").join("Downloads").join("mine.zip");
        put(&saved, 700);
        index.record("https://x/mine.zip", &saved, 700, true, 1);
        download_index::save(&d.data, "me", &index);

        put(&d.data.join("session.json"), 50);
        put(&d.data.join("drafts").join("me.json"), 20);
        put(&d.data.join("search-index").join("me.json"), 40);
        put(&d.data.join("recent-search").join("old.json"), 5);
        put(&d.data.join("sticker-store").join("old.json"), 60);
        put(&d.data.join("chat-cache").join("old.json"), 90);
        put(&d.data.join("chat-cache").join("old").join("index"), 7);
        put(
            &d.data
                .join("media")
                .join("old")
                .join("ZaloDownloads")
                .join("f"),
            400,
        );
        put(&d.data.join("e2ee").join("old.json"), 10);
        put(&d.cache.join("media").join("pic"), 200);
        put(&d.cache.join("resp_cache").join("404.json"), 30);
        put(&d.temp.join("video").join("v.mp4"), 500);
    }

    /// Another account's unsent messages, the copies of their files and the pictures of its
    /// drafts go with the rest, also when that is all it left; the signed-in account's stay.
    #[test]
    fn removing_other_accounts_takes_their_unsent_messages() {
        let root = TempDir::new("zalor-storage-outbox");
        let d = dirs(&root);
        let of = |uid: &str| {
            [
                format!("outbox/{uid}.json"),
                format!("outbox/{uid}.json.tmp"),
                format!("outbox/{uid}.json.bad"),
                format!("outbox/{uid}.times.json"),
                format!("outbox/{uid}/a/photo.jpg"),
                format!("drafts/{uid}/pasted.png"),
            ]
            .map(|p| d.data.join(p))
        };
        for path in of("you").iter().chain(&of("me")) {
            put(path, 3);
        }
        let report = scan(&d, "me", 0);
        assert_eq!((report.other_account_count, report.other_accounts), (1, 18));
        clear_other_accounts(&d, "me").unwrap();
        for path in of("you") {
            assert!(!path.exists(), "{}", path.display());
        }
        for path in of("me") {
            assert!(path.exists(), "{}", path.display());
        }
    }

    #[test]
    fn the_history_is_deleted_with_the_synced_copies_and_stays_deleted() {
        use zalor_model::{HistoryOp, IncomingMessage};
        let root = TempDir::new("privacy-history");
        let d = dirs(&root);
        setup(&d);
        let conv = ConvId::new("g:1");
        let message = |id: &str| HistoryOp::Put {
            conv: conv.clone(),
            message: Box::new(IncomingMessage {
                server_id: zalor_model::MsgId::new(id),
                local_id: None,
                sender: zalor_model::UserId::new("x"),
                ts: zalor_model::Timestamp(1_000),
                body: MessageBody::Text("a secret line".into()),
                reactions: zalor_model::Reactions::default(),
            }),
            ttl: 0,
            plain: false,
        };
        let history = History::open(&d.data, "me").unwrap();
        history.apply(&[message("1")]).unwrap();
        let synced = HistoryStore::dir_in(&d.data, "me").join("chat.jsonl");
        put(&synced, 900);
        put(&d.data.join("history").join("old").join("chat.jsonl"), 11);
        let said = || {
            let page = history.page(&conv, None, 10, 2_000).unwrap();
            page.messages.len()
        };
        assert_eq!(said(), 1);
        assert!(scan(&d, "me", 1).history_synced >= 900);
        // The search signatures beside both copies.
        assert!(history.build_index(&mut || Ok(())).unwrap() > 0);
        let signature = synced.with_extension("idx");
        put(&signature, 30);
        let index = d.data.join("search-index").join("me.json");
        let imported = d.data.join("imported-history").join("me.json");
        let refused = d.data.join("chat-cache").join("me").join("set-aside");
        put(&imported, 8);
        put(&refused.join("1.json"), 8);
        assert!(index.exists());

        assert!(clear_history(&d, "me", 2_000).unwrap() > 900);
        assert_eq!(said(), 0);
        for gone in [&synced, &signature, &index, &imported, &refused] {
            assert!(!gone.exists(), "{}", gone.display());
        }
        assert_eq!(scan(&d, "me", 1).history_synced, 0);
        assert_eq!(history.build_index(&mut || Ok(())).unwrap(), 0);
        // A copy that comes by again is not taken back; another account keeps its own.
        history.apply(&[message("1")]).unwrap();
        assert_eq!(said(), 0);
        assert!(
            d.data
                .join("history")
                .join("old")
                .join("chat.jsonl")
                .exists()
        );
        assert!(d.data.join("chat-cache").join("me.json").exists());
    }

    fn one_message(data: &Path, uid: &str) -> History {
        use zalor_model::{HistoryOp, IncomingMessage};

        let history = History::open(data, uid).unwrap();
        history
            .apply(&[HistoryOp::Put {
                conv: ConvId::new("g:1"),
                message: Box::new(IncomingMessage {
                    server_id: zalor_model::MsgId::new("1"),
                    local_id: None,
                    sender: zalor_model::UserId::new("x"),
                    ts: zalor_model::Timestamp(1_000),
                    body: MessageBody::Text("a secret line".into()),
                    reactions: zalor_model::Reactions::default(),
                }),
                ttl: 0,
                plain: false,
            }])
            .unwrap();
        history
    }

    #[test]
    fn a_deletion_cut_short_is_finished_at_the_next_start() {
        let root = TempDir::new("privacy-killed");
        let d = dirs(&root);
        let history = one_message(&d.data, "killed");
        // As a killed process leaves it: asked, and nothing removed yet.
        let note = pending_history_deletion(&d.data, "killed").unwrap();
        put(&note, 0);
        fs::write(&note, "2000").unwrap();
        assert!(scan(&d, "killed", 1).history_messages > 0);
        crate::real::scrub::at_start(&d.data, "killed");
        assert!(!note.exists());
        assert!(
            history
                .page(&ConvId::new("g:1"), None, 10, 2_000)
                .unwrap()
                .messages
                .is_empty()
        );
        // The record of what was removed stays; no message does.
        let report = scan(&d, "killed", 1);
        assert_eq!((report.history_messages, report.history_synced), (0, 0));
        assert!(report.history > 0);
    }

    #[test]
    fn the_history_is_not_deleted_while_a_copy_of_it_is_made() {
        let root = TempDir::new("privacy-busy");
        let d = dirs(&root);
        one_message(&d.data, "busy");
        let runner = StorageRunner::new(d.clone(), Waker::new());
        let request = StorageRequest {
            account: "busy".into(),
            job: StorageJob::ClearHistory,
        };
        let copying = zalor_model::storage::use_history("busy");
        let session = crate::cache::sign_outs(&d.data, "busy");
        runner.run(&request, session);
        assert!(matches!(
            runner.status().outcome,
            Some(StorageOutcome::HistoryInUse)
        ));
        assert!(scan(&d, "busy", 1).history_messages > 0);
        drop(copying);
        runner.run(&request, session);
        assert_eq!(scan(&d, "busy", 1).history_messages, 0);
    }

    fn written_at(path: &Path, at_ms: u64) {
        let at = UNIX_EPOCH + Duration::from_millis(at_ms);
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(at).unwrap();
    }

    /// What was synced or imported after a deletion that failed is not part of it.
    #[cfg(unix)]
    #[test]
    fn a_deletion_taken_up_again_leaves_what_came_later() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = TempDir::new("privacy-retry");
        let d = dirs(&root);
        let history = one_message(&d.data, "retry");
        let synced = HistoryStore::dir_in(&d.data, "retry");
        let imported = d.data.join("imported-history").join("retry.json");
        let asked = now_ms() - 60_000;
        put(&synced.join("old.jsonl"), 9);
        written_at(&synced.join("old.jsonl"), asked - 60_000);
        let mode = |m| fs::set_permissions(&synced, fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        // Root removes it all the same: nothing to see then.
        if fs::write(synced.join("probe"), b"").is_ok() {
            return;
        }
        // Noted as asked a minute ago, and it fails.
        let request = Deletion::Asked(i64::try_from(asked).unwrap());
        assert!(delete_history(&d.data, "retry", request).is_err());
        mode(0o700);
        put(&synced.join("new.jsonl"), 9);
        put(&imported, 9);
        let note = pending_history_deletion(&d.data, "retry").unwrap();
        // In the same run it is left alone.
        crate::real::scrub::at_start(&d.data, "retry");
        assert!(note.exists() && synced.join("old.jsonl").exists());
        // The next start, but not while a backup reads the history.
        TRIED.lock().unwrap().remove(&note);
        let copying = zalor_model::storage::use_history("retry");
        crate::real::scrub::at_start(&d.data, "retry");
        assert!(note.exists() && synced.join("old.jsonl").exists());
        drop(copying);
        crate::real::scrub::at_start(&d.data, "retry");
        assert!(!note.exists() && !synced.join("old.jsonl").exists());
        assert!(synced.join("new.jsonl").exists() && imported.exists());
        // Its message is from long before the request.
        let page = history.page(&ConvId::new("g:1"), None, 10, 2_000).unwrap();
        assert!(page.messages.is_empty());
    }

    #[test]
    fn another_accounts_outbox_and_stickers_are_counted_and_removed() {
        let root = TempDir::new("privacy-new-files");
        let d = dirs(&root);
        let theirs = [
            d.data.join("own-stickers").join("old.json"),
            d.data.join("own-stickers").join("old.json.damaged"),
            d.data.join("my-stickers").join("old.json"),
            d.data.join("outbox").join("old.json"),
            d.data.join("chat-cache").join("old").join("arrangement"),
            d.data.join("history-deletion").join("old"),
        ];
        for path in &theirs {
            put(path, 10);
        }
        let mine = d.data.join("own-stickers").join("me.json");
        put(&mine, 10);
        assert_eq!(scan(&d, "me", 1).other_accounts, 60);
        assert_eq!(clear_other_accounts(&d, "me").unwrap(), 60);
        assert!(theirs.iter().all(|p| !p.exists()) && mine.exists());
    }

    #[test]
    fn deleting_all_downloads_keeps_what_the_user_saved() {
        let root = TempDir::new("privacy-downloads");
        let d = dirs(&root);
        setup(&d);
        assert_eq!(clear_downloads(&d, "me").unwrap(), 6_300);
        assert_eq!(scan(&d, "me", 1).chat_data, 0);
        assert!(
            d.data
                .join("..")
                .join("Downloads")
                .join("mine.zip")
                .exists()
        );
    }

    #[test]
    fn only_zalors_own_downloads_are_deleted() {
        let root = TempDir::new("privacy-outside");
        let d = dirs(&root);
        setup(&d);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        // An entry that does not say the file is the user's, though it is not in the folder.
        let theirs = root.path().join("Documents").join("theirs.pdf");
        put(&theirs, 9);
        let mut index = download_index::load(&d.data, "me");
        index.record("https://x/theirs", &theirs, 9, false, now_ms() + 60_000);
        download_index::save(&d.data, "me", &index);
        // And a download the user has written into since.
        put(&kept.join("doc.pdf"), 1001);
        assert_eq!(clear_downloads(&d, "me").unwrap(), 5_300);
        assert!(theirs.exists());
        assert!(kept.join("doc.pdf").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_download_that_cannot_be_removed_is_tried_again() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = TempDir::new("privacy-stuck");
        let d = dirs(&root);
        setup(&d);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        let mode = |m| fs::set_permissions(&kept, fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        // Root removes it all the same: nothing to see then.
        if fs::write(kept.join("probe"), b"").is_err() {
            assert!(clear_downloads(&d, "me").is_err());
            mode(0o700);
            assert_eq!(clear_downloads(&d, "me").unwrap(), 6_300);
        }
        mode(0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_cache_folder_that_is_a_link_is_left() {
        let root = TempDir::new("privacy-link");
        let d = dirs(&root);
        setup(&d);
        let theirs = root.path().join("Pictures");
        put(&theirs.join("holiday.jpg"), 9);
        fs::remove_dir_all(d.cache.join("media")).unwrap();
        std::os::unix::fs::symlink(&theirs, d.cache.join("media")).unwrap();
        clear_cache(&d, "me").unwrap();
        assert!(theirs.join("holiday.jpg").exists());
    }

    #[test]
    fn a_scan_sorts_bytes_into_the_five_parts() {
        let root = TempDir::new("zalor-storage");
        let d = dirs(&root);
        setup(&d);
        let r = scan(&d, "me", 9);
        assert_eq!(r.at_ms, 9);
        assert_eq!(r.chat_data, 6300);
        assert_eq!(r.saved_files, 700);
        assert_eq!(
            r.cache,
            200 + 30 + 500 + 40,
            "pictures, 404 list, videos, search index"
        );
        assert_eq!(r.other_account_count, 1);
        assert_eq!(
            r.other_accounts,
            60 + 90 + 7 + 400 + 5,
            "the old account's files; its keys stay"
        );
        // System: session, drafts, both chat caches' own (me.json is the snapshot), index, e2ee.
        assert!(r.system >= 50 + 20 + 10, "{}", r.system);
        let big = &r.conversations[0];
        assert_eq!(big.conv, ConvId::new("u:2"));
        assert_eq!((big.files, big.voice, big.total()), (5000, 300, 5300));
        assert_eq!(big.kind, Some(ConvKind::Person));
        assert_eq!(r.conversations[1].conv, ConvId::new("g:1"));
        assert_eq!(r.conversations[1].kind, Some(ConvKind::Group));
    }

    #[test]
    fn clearing_the_cache_keeps_chats_and_downloads() {
        let root = TempDir::new("zalor-storage-cache");
        let d = dirs(&root);
        setup(&d);
        let freed = clear_cache(&d, "me").unwrap();
        assert_eq!(freed, 200 + 30 + 500 + 40);
        assert!(
            d.data.join("sticker-store").join("old.json").exists(),
            "another account's"
        );
        assert_eq!(size_of(&d.cache.join("media")), 0);
        assert!(d.cache.join("media").is_dir(), "the directory stays");
        assert!(!d.temp.join("video").join("v.mp4").exists());
        assert!(d.data.join("chat-cache").join("me.json").exists());
        assert!(d.data.join("drafts").join("me.json").exists());
        assert_eq!(scan(&d, "me", 0).chat_data, 6300);
        assert_eq!(clear_cache(&d, "me").unwrap(), 0, "nothing left");
    }

    #[test]
    fn clearing_conversations_deletes_their_media_only() {
        let root = TempDir::new("zalor-storage-convs");
        let d = dirs(&root);
        setup(&d);
        let freed = clear_conversations(&d, "me", &[ConvId::new("u:2")], &MediaType::ALL).unwrap();
        assert_eq!(freed, 5300);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        assert!(kept.join("doc.pdf").exists());
        assert!(!kept.join("big.pdf").exists() && !kept.join("v.m4a").exists());
        let index = download_index::load(&d.data, "me");
        assert_eq!(
            index.entries().count(),
            2,
            "the group's file and the saved one"
        );
        assert!(
            d.data.join("chat-cache").join("me.json").exists(),
            "messages stay"
        );
        let r = scan(&d, "me", 0);
        assert_eq!(r.conversations.len(), 1);
        assert_eq!(r.saved_files, 700, "a saved file is never deleted");
        assert!(
            d.data
                .join("..")
                .join("Downloads")
                .join("mine.zip")
                .exists()
        );
    }

    #[test]
    fn single_types_and_items_can_be_deleted() {
        let root = TempDir::new("zalor-storage-items");
        let d = dirs(&root);
        setup(&d);
        let r = scan(&d, "me", 0);
        assert_eq!(r.items[0].name, "big.pdf");
        assert!(r.disk.is_some());
        let conv = [ConvId::new("u:2")];
        let freed = clear_conversations(&d, "me", &conv, &[MediaType::Voice]).unwrap();
        assert_eq!(freed, 300);
        let urls = [
            "https://x/big.pdf".to_owned(),
            "https://x/mine.zip".to_owned(),
        ];
        assert_eq!(
            delete_items(&d, "me", &urls).unwrap(),
            5000,
            "not the saved file"
        );
        assert_eq!(scan(&d, "me", 0).chat_data, 1000);
    }

    /// Everything the confirmation names goes, for the other accounts only.
    #[test]
    fn another_accounts_bank_accounts_preferences_and_history_go_too() {
        let root = TempDir::new("storage-others");
        let d = dirs(&root);
        let config = d.config.clone().unwrap();
        let files = |uid: &str| {
            [
                d.data.join("attachments").join(format!("{uid}.json")),
                d.data.join("imported-history").join(format!("{uid}.json")),
                d.data
                    .join("recent-search")
                    .join(format!("{uid}.words.json")),
                d.data.join("history").join(uid).join("part"),
                d.data.join("queues").join(format!("{uid}.json")),
                config.join("accounts").join(format!("{uid}.json")),
            ]
        };
        for file in files("me").iter().chain(&files("old")) {
            put(file, 10);
        }
        let kept = [
            d.data.join("attachments/unowned-data.json"),
            config.join("accounts/unowned-data.json"),
            d.data.join("e2ee/old.json"),
        ];
        for file in &kept {
            put(file, 10);
        }
        let report = scan(&d, "me", 0);
        assert_eq!((report.other_account_count, report.other_accounts), (1, 60));
        assert!(clear_other_accounts(&d, "").is_err());
        assert_eq!(clear_other_accounts(&d, "me").unwrap(), 60);
        assert!(files("old").iter().all(|file| !file.exists()));
        assert!(files("me").iter().chain(&kept).all(|file| file.exists()));
    }

    #[test]
    fn other_accounts_go_but_their_keys_stay() {
        let root = TempDir::new("zalor-storage-others");
        let d = dirs(&root);
        setup(&d);
        let freed = clear_other_accounts(&d, "me").unwrap();
        assert_eq!(freed, 60 + 90 + 7 + 400 + 5);
        assert!(!d.data.join("chat-cache").join("old.json").exists());
        assert!(!d.data.join("chat-cache").join("old").exists());
        assert!(!d.data.join("recent-search").join("old.json").exists());
        assert!(!d.data.join("media").join("old").exists());
        assert!(d.data.join("e2ee").join("old.json").exists());
        assert!(d.data.join("chat-cache").join("me.json").exists());
        let r = scan(&d, "me", 0);
        assert_eq!((r.other_account_count, r.other_accounts), (0, 0));
    }

    #[test]
    fn nothing_on_disk_scans_as_zero() {
        let root = TempDir::new("zalor-storage-empty");
        let r = scan(&dirs(&root), "me", 1);
        assert_eq!(r.total(), 0);
        assert!(r.conversations.is_empty());
    }

    #[test]
    fn account_ids_are_never_paths() {
        assert!(plain("123_abc"));
        assert!(!plain("../x") && !plain("") && !plain("a/b"));
    }

    #[test]
    fn the_runner_scans_and_reports() {
        let root = TempDir::new("zalor-storage-runner");
        let d = dirs(&root);
        setup(&d);
        let runner = StorageRunner::new(d, Waker::new());
        runner.run(
            &StorageRequest {
                account: "me".into(),
                job: StorageJob::ClearOtherAccounts,
            },
            0,
        );
        let status = runner.status();
        assert!(!status.busy);
        assert_eq!(
            status.outcome,
            Some(StorageOutcome::Cleared {
                job: StorageJobKind::OtherAccounts,
                bytes: 562
            })
        );
        assert_eq!(status.report.unwrap().other_account_count, 0);
    }

    #[test]
    fn what_could_not_be_removed_is_named_with_what_was() {
        let removal = Removal {
            bytes: 4,
            removed: 1,
            left: vec!["b".to_owned()],
            failure: Some(io::Error::other("denied")),
        };
        assert_eq!(
            removal.outcome(),
            StorageOutcome::Partly {
                removed: 1,
                left: LeftFiles(vec!["b".to_owned()]),
                detail: "denied".to_owned(),
            }
        );
    }

    #[test]
    fn duplicates_leave_one_copy_however_often_the_review_asks() {
        let root = TempDir::new("zalor-storage-copies");
        let d = dirs(&root);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        let mut index = DownloadIndex::default();
        for name in ["a", "b", "c"] {
            put(&kept.join(name), 10);
            index.record(name, &kept.join(name), 10, false, now_ms());
        }
        download_index::save(&d.data, "me", &index);
        let group = |remove: &[&str], keep: &[&str], exact| CopyGroup {
            exact,
            remove: remove.iter().map(|s| (*s).to_owned()).collect(),
            keep: keep.iter().map(|s| (*s).to_owned()).collect(),
        };
        let there = || {
            ["a", "b", "c"]
                .into_iter()
                .filter(|n| kept.join(n).exists())
                .collect::<Vec<_>>()
        };
        delete_copies(&d, "me", &[group(&["b"], &["a"], true)]).unwrap();
        assert_eq!(there(), ["a", "c"]);
        // An old review: what it kept is gone, so one of what it removes stays.
        delete_copies(&d, "me", &[group(&["a", "c"], &["b"], true)]).unwrap();
        assert_eq!(there(), ["a"]);
        delete_copies(&d, "me", &[group(&["a"], &["c"], false)]).unwrap();
        assert_eq!(there(), ["a"]);
    }

    #[test]
    fn two_names_of_one_file_are_no_copy_and_a_changed_file_is_looked_at_again() {
        let root = TempDir::new("zalor-storage-names");
        let d = dirs(&root);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        put(&kept.join("a"), 10);
        put(&kept.join("b"), 10);
        put(&kept.join("c"), 10);
        // As indexes from before names were unique per entry have it.
        let entry = |file: &str| serde_json::json!({"path": kept.join(file).display().to_string(), "size": 10, "at_ms": now_ms()});
        let index = serde_json::json!({
            "version": 1,
            "files": {"a": entry("a"), "b": entry("b"), "c": entry("c"), "other-a": entry("a")},
        });
        let file = d.data.join("download-index/me.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, serde_json::to_vec(&index).unwrap()).unwrap();
        let group = |remove: &str, keep: &str| CopyGroup {
            exact: true,
            remove: vec![remove.to_owned()],
            keep: vec![keep.to_owned()],
        };
        // The copy said to stay is the same file under another name.
        delete_copies(&d, "me", &[group("a", "other-a")]).unwrap();
        assert!(kept.join("a").exists());
        // The copy has changed since the review, not in size.
        fs::write(kept.join("b"), [1; 10]).unwrap();
        let removal = delete_copies(&d, "me", &[group("c", "b")]).unwrap();
        assert!(kept.join("c").exists() && kept.join("b").exists());
        assert_eq!(removal.left, ["c"]);
    }

    #[test]
    fn a_duplicate_that_cannot_be_read_stays_and_is_counted_as_not_removed() {
        let root = TempDir::new("zalor-storage-unreadable");
        let d = dirs(&root);
        let kept = download_index::downloads_dir(&d.data, "me").unwrap();
        let mut index = DownloadIndex::default();
        for name in ["a", "short", "folder", "gone"] {
            put(&kept.join(name), 10);
            index.record(name, &kept.join(name), 10, false, now_ms());
        }
        download_index::save(&d.data, "me", &index);
        put(&kept.join("short"), 5);
        fs::remove_file(kept.join("folder")).unwrap();
        fs::create_dir(kept.join("folder")).unwrap();
        fs::remove_file(kept.join("gone")).unwrap();
        let group = CopyGroup {
            exact: true,
            remove: ["short", "folder", "gone"].map(str::to_owned).to_vec(),
            keep: vec!["a".to_owned()],
        };
        let removal = delete_copies(&d, "me", &[group]).unwrap();
        assert_eq!(removal.left, ["short", "folder"]);
        assert!(kept.join("short").exists() && kept.join("folder").exists());
        // The one already gone only leaves the index.
        let left = download_index::load(&d.data, "me");
        assert!(left.entries().all(|(url, _)| url != "gone"));
    }

    /// An index from before names were unique per entry: two URLs on one file. Deleting the
    /// stale one leaves the file of the other.
    #[test]
    fn deleting_a_stale_entry_spares_the_file_of_the_one_that_replaced_it() {
        let root = TempDir::new("zalor-storage-stale");
        let d = dirs(&root);
        let path = d.data.join("media/me/ZaloDownloads/a.pdf");
        put(&path, 4);
        let now = now_ms();
        let entry = |at_ms: u64| serde_json::json!({"path": path.display().to_string(), "size": 4, "at_ms": at_ms});
        let index = serde_json::json!({
            "version": 1,
            "files": {"old": entry(now - 60_000), "new": entry(now)},
        });
        let file = d.data.join("download-index/me.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, serde_json::to_vec(&index).unwrap()).unwrap();

        assert_eq!(delete_items(&d, "me", &["old".to_owned()]).unwrap(), 0);
        assert!(path.exists());
        assert_eq!(delete_items(&d, "me", &["new".to_owned()]).unwrap(), 4);
        assert!(!path.exists());
    }

    /// A file rewritten since the request holds old messages beside new ones: the messages'
    /// own times say which go.
    #[test]
    fn a_deletion_taken_up_again_goes_by_the_messages_in_a_rewritten_file() {
        let root = TempDir::new("zalor-delete-rewritten");
        let data = root.path();
        let synced = HistoryStore::dir_in(data, "me").join("u_1.json");
        let imported = data.join("imported-history").join("me.json");
        let message = |ts: u64, text: &str| {
            serde_json::json!({"msgId": ts.to_string(), "cliMsgId": "", "fromId": "1",
                "ts": ts, "msgType": 1, "status": 3, "content": text})
        };
        let put = |path: &Path, value: serde_json::Value| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value.to_string()).unwrap();
        };
        put(
            &synced,
            serde_json::json!({"version": 1, "group": false, "threadId": "1", "partition": "",
                "lastTs": 3000, "syncedAt": 3000,
                "messages": [message(500, "old"), message(3000, "new")]}),
        );
        put(
            &imported,
            serde_json::json!({"version": 1, "conversations": {
                "1": [{"id": "a", "sender": "1", "ts_ms": 500, "text": "old"},
                      {"id": "b", "sender": "1", "ts_ms": 3000, "text": "new"}],
                "2": [{"id": "c", "sender": "2", "ts_ms": 500, "text": "old"}]}}),
        );
        let note = pending_history_deletion(data, "me").unwrap();
        fs::create_dir_all(note.parent().unwrap()).unwrap();
        fs::write(&note, "1000").unwrap();
        finish_history_deletion(data, "me");
        for path in [&synced, &imported] {
            let left = fs::read_to_string(path).unwrap();
            assert!(left.contains("new") && !left.contains("old"), "{left}");
        }
        assert!(!note.exists());
    }

    #[test]
    fn what_an_interrupted_write_of_the_imported_history_left_goes_too() {
        let root = TempDir::new("zalor-delete-tmp");
        let d = dirs(&root);
        let left = d.data.join("imported-history").join("me.json.tmp");
        fs::create_dir_all(left.parent().unwrap()).unwrap();
        fs::write(&left, "text").unwrap();
        clear_history(&d, "me", 2_000).unwrap();
        assert!(!left.exists());
    }

    /// No room for the note (here: it cannot be written at all) keeps nothing from going.
    #[cfg(unix)]
    #[test]
    fn a_deletion_goes_on_when_its_note_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = TempDir::new("zalor-delete-full");
        let d = dirs(&root);
        let imported = d.data.join("imported-history").join("me.json");
        fs::create_dir_all(imported.parent().unwrap()).unwrap();
        fs::write(&imported, "text").unwrap();
        let notes = d.data.join(HISTORY_DELETION);
        fs::create_dir_all(&notes).unwrap();
        fs::set_permissions(&notes, fs::Permissions::from_mode(0o500)).unwrap();
        let done = clear_history(&d, "me", 2_000);
        fs::set_permissions(&notes, fs::Permissions::from_mode(0o700)).unwrap();
        done.unwrap();
        assert!(!imported.exists());
    }

    /// A job whose account signed out meanwhile publishes nothing of it.
    #[test]
    fn a_report_is_not_published_for_a_sign_in_that_ended() {
        let root = TempDir::new("zalor-storage-signout");
        let dirs = dirs(&root);
        setup(&dirs);
        let runner = StorageRunner::new(dirs.clone(), Waker::default());
        let request = StorageRequest {
            account: "me".into(),
            job: StorageJob::Scan,
        };
        let session = crate::cache::sign_outs(&dirs.data, "me");
        runner.run(&request, session);
        assert!(runner.status().report.is_some());
        crate::cache::mark_signed_out(&dirs.data, "me");
        runner.run(&request, session);
        assert!(runner.status().report.is_none());
    }
}
