//! Backup and restore inside the app (Settings, Sync & backup).
//!
//! Two things, both run on a thread of their own so the window never waits:
//!
//! 1. **Import a Zalo PC backup** (`ZDB4.0`, [`zalo_backup`]). The backup is decrypted with the
//!    private key the official app asks for, the text messages are read out of its databases
//!    ([`zalo_backup::messages`]), merged into the signed-in account's
//!    `imported-history/<uid>.json` in the data directory and shown in its conversations at once.
//!    The file is read again whenever that account is signed in
//!    ([`BackupRunner::follow_account`]), and for no other. Only text is imported.
//!    `imported-history.json`, which earlier versions wrote, does not say whose it is: it goes to
//!    the account its messages identify ([`History::owner`]), else it stays hidden until a user
//!    claims it in Settings. It is never deleted unless its messages are first saved elsewhere.
//! 2. **Export and restore zalor's own data**, of the signed-in account only
//!    ([`crate::backup_scope`]): its chat cache (`chat-cache/<uid>.json`), imported history,
//!    composer drafts (`drafts/<uid>.json`), its mutes and the like (`accounts/<uid>.json`) and
//!    `settings.json` without other accounts' parts,
//!    in one gzip-compressed JSON file ([`write_archive`], [`read_archive`]). An archive of an
//!    earlier version, which holds every account, restores the signed-in one's part only. The login session and everything else in the data directory are never put
//!    in it. The other per-account caches (`list-cache`, `settings-cache`, `sticker-store`,
//!    `search-index`, `download-index`, `queues`, the media cache) are derived from the server or
//!    from this machine's files and are rebuilt by the next sign-in, so they stay out: restoring a
//!    stale copy would only delay their version checks, and the download index points at paths
//!    that do not exist on another computer.
//!
//! The pieces that touch no window or model ([`History`], the archive) are plain functions and
//! have their own tests.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zalo_backup::BackupError;
use zalo_backup::messages::Extracted;
use zalor_model::{
    ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
    Reactions, Timestamp, UserId,
};
use zalor_ui::{BackupOutcome, BackupRequest, BackupStatus, LeftOut, SharedModel, Waker};

use crate::settings::SharedSettings;

/// The imported history of earlier versions, which has no owner, in the data directory.
pub const HISTORY_FILE: &str = "imported-history.json";
/// The imported histories by account.
pub(crate) const HISTORY_DIR: &str = "imported-history";
/// How often the signed-in account is looked at.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(250);
/// The chat cache's file name ([`crate::cache`]).
pub(crate) const CACHE_FILE: &str = "chat-cache.json";
/// The per-account chat caches' directory in the data directory ([`crate::cache::path_for`]).
pub(crate) const CACHE_DIR: &str = "chat-cache";
/// The per-account composer drafts ([`crate::real`]'s `draft_store`): unlike the derived caches
/// they cannot be rebuilt, so the archive holds them.
pub(crate) const DRAFTS_DIR: &str = "drafts";
const ARCHIVE_FORMAT: &str = "zalor-backup";
const ARCHIVE_VERSION: u32 = 1;
/// Messages per `HistoryLoaded` event when the history is put into the model.
const CHUNK: usize = 500;
/// The most a restored archive may unpack to.
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

// ---- imported history ------------------------------------------------------------------------

/// One imported message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    pub sender: String,
    pub ts_ms: i64,
    pub text: String,
}

zalo_redact::redacted_debug!(struct StoredMessage { ts_ms });

/// The messages imported from backups, by conversation id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub version: u32,
    pub conversations: BTreeMap<String, Vec<StoredMessage>>,
}

impl History {
    /// Adds what a backup holds; messages already there (same id) are kept once. Returns how
    /// many were new.
    pub fn merge(&mut self, found: &Extracted) -> usize {
        self.version = 1;
        let mut added = 0;
        for message in &found.messages {
            let list = self
                .conversations
                .entry(message.conversation.clone())
                .or_default();
            if list.iter().any(|m| m.id == message.id) {
                continue;
            }
            list.push(StoredMessage {
                id: message.id.clone(),
                sender: message.sender.clone(),
                ts_ms: message.ts_ms,
                text: message.text.clone(),
            });
            added += 1;
        }
        for list in self.conversations.values_mut() {
            list.sort_by(|a, b| (a.ts_ms, &a.id).cmp(&(b.ts_ms, &b.id)));
        }
        added
    }

    /// Adds the messages of `other` that are not here yet.
    pub fn absorb(&mut self, other: &Self) {
        self.version = 1;
        for (conversation, messages) in &other.conversations {
            let list = self.conversations.entry(conversation.clone()).or_default();
            let known: BTreeSet<&str> = list.iter().map(|m| m.id.as_str()).collect();
            let new: Vec<StoredMessage> = messages
                .iter()
                .filter(|m| !known.contains(m.id.as_str()))
                .cloned()
                .collect();
            list.extend(new);
            list.sort_by(|a, b| (a.ts_ms, &a.id).cmp(&(b.ts_ms, &b.id)));
        }
    }

    /// The account the messages were imported from, when they show it beyond doubt. In a
    /// 1-1 chat the other person writes under the chat's own id, so anyone else writing there
    /// is the account; group ids are never senders. `None` when no chat shows it, or two
    /// accounts do.
    pub fn owner(&self) -> Option<String> {
        let mut found = BTreeSet::new();
        for (conversation, messages) in &self.conversations {
            if messages.iter().any(|m| m.sender == *conversation) {
                found.extend(
                    messages
                        .iter()
                        .map(|m| m.sender.as_str())
                        // Zalo writes "0" for "me" in places: that names nobody.
                        .filter(|s| *s != conversation && !s.is_empty() && *s != "0"),
                );
            }
        }
        (found.len() == 1)
            .then(|| found.pop_first().map(str::to_owned))
            .flatten()
    }

    pub fn message_count(&self) -> usize {
        self.conversations.values().map(Vec::len).sum()
    }

    /// The events that put this history into a model: the conversations it does not know, then
    /// the messages, in chunks.
    pub fn events(&self, known_name: impl Fn(&str) -> String) -> Vec<ClientEvent> {
        let mut events = Vec::new();
        let conversations: Vec<Conversation> = self
            .conversations
            .keys()
            .map(|id| {
                Conversation::new(
                    ConvId::new(id.as_str()),
                    ConversationKind::Direct {
                        peer: UserId::new(id.as_str()),
                    },
                    known_name(id),
                )
            })
            .collect();
        events.push(ClientEvent::ConversationsDiscovered(conversations));
        for (id, list) in &self.conversations {
            for chunk in list.chunks(CHUNK) {
                events.push(ClientEvent::HistoryLoaded {
                    conv: ConvId::new(id.as_str()),
                    messages: chunk.iter().map(incoming).collect(),
                    has_older: false,
                });
            }
        }
        events
    }
}

fn incoming(m: &StoredMessage) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("zdb:{}", m.id)),
        local_id: None,
        sender: UserId::new(m.sender.as_str()),
        ts: Timestamp(m.ts_ms),
        body: MessageBody::Text(m.text.clone()),
        reactions: Reactions::default(),
    }
}

/// `<data dir>/imported-history.json`.
pub fn history_path(data_dir: &Path) -> PathBuf {
    data_dir.join(HISTORY_FILE)
}

/// The imported history of earlier versions, when its messages show it is not `account`'s:
/// whose it is and its file, for Settings, Data & storage ([`zalor_backend::storage`]).
pub fn others_old_history(data_dir: &Path, account: &str) -> Option<(String, PathBuf)> {
    let path = history_path(data_dir);
    let owner = load_history(&path).ok()?.owner()?;
    (owner != account && account_history_path(data_dir, &owner).is_some()).then_some((owner, path))
}

/// `<data dir>/imported-history/<uid>.json`; `None` for a uid that is not a plain id.
pub fn account_history_path(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    crate::cache::path_for(Path::new(""), uid)?;
    Some(data_dir.join(HISTORY_DIR).join(format!("{uid}.json")))
}

/// Reads an imported history: empty when there is none. A file that cannot be read is an error,
/// so that nothing is written over it.
pub fn load_history(path: &Path) -> io::Result<History> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            io::Error::other(format!(
                "not an imported history: {}",
                zalo_redact::scrub(&e.to_string())
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(History::default()),
        Err(e) => Err(e),
    }
}

pub fn save_history(path: &Path, history: &History) -> io::Result<()> {
    let bytes = serde_json::to_vec(history).map_err(io::Error::other)?;
    zalo_client::session::write_private_with(path, &bytes, false).map_err(io::Error::other)
}

/// Moves the history without an owner into that of `uid`: removed only once saved there.
fn adopt_unowned(data_dir: &Path, uid: &str) -> io::Result<()> {
    let unowned = history_path(data_dir);
    let Some(path) = account_history_path(data_dir, uid) else {
        return Err(io::Error::other("not an account id"));
    };
    let mut history = load_history(&path)?;
    history.absorb(&load_history(&unowned)?);
    save_history(&path, &history)?;
    fs::remove_file(unowned)
}

/// Removes the history of earlier versions that names no account; one that does stays.
fn delete_unowned_history(data_dir: &Path) -> io::Result<()> {
    let path = history_path(data_dir);
    if load_history(&path)?.owner().is_some() {
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The history to show to `uid`, and whether there is one that nothing assigns to anybody.
fn history_of(data_dir: &Path, uid: &str) -> (History, bool) {
    let warn = |e: io::Error| {
        log::warn!("cannot read the imported history: {e}");
        History::default()
    };
    let unowned = load_history(&history_path(data_dir)).unwrap_or_else(warn);
    let owner = unowned.owner();
    if owner.as_deref() == Some(uid)
        && let Err(e) = adopt_unowned(data_dir, uid)
    {
        log::warn!("cannot assign the imported history: {e}");
    }
    let own = account_history_path(data_dir, uid)
        .map(|path| load_history(&path).unwrap_or_else(warn))
        .unwrap_or_default();
    (own, owner.is_none() && unowned.message_count() > 0)
}

/// Reads a Zalo PC backup into `history`. Returns `(new messages, conversations touched)`.
pub fn import_zalo(
    bytes: &[u8],
    key: &str,
    history: &mut History,
    mut step: impl FnMut(&'static str, f32),
) -> Result<(usize, usize), BackupOutcome> {
    step("backup.step_decrypt", 0.1);
    let found = zalo_backup::messages::extract_from_backup(bytes, key, |name| {
        log::debug!("backup: reading {name}");
    })
    .map_err(|e| match e {
        BackupError::BadMagic | BackupError::BadCiphertext => BackupOutcome::WrongKeyOrFile,
        BackupError::NoDatabase => BackupOutcome::NothingFound,
        other => BackupOutcome::Failed(other.to_string()),
    })?;
    step("backup.step_read", 0.6);
    if found.messages.is_empty() {
        return Err(BackupOutcome::NothingFound);
    }
    let conversations: BTreeSet<&str> = found
        .messages
        .iter()
        .map(|m| m.conversation.as_str())
        .collect();
    let touched = conversations.len();
    let added = history.merge(&found);
    Ok((added, touched))
}

// ---- own archive -----------------------------------------------------------------------------

/// Which directory a file of the archive belongs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Data,
    Config,
}

/// The fixed files an archive may hold, besides the per-account chat caches ([`place_of`]).
const ARCHIVE_FILES: &[(&str, Place)] = &[
    (CACHE_FILE, Place::Data),
    (HISTORY_FILE, Place::Data),
    ("settings.json", Place::Config),
];
/// The accounts' own preferences in the config directory.
const PREFS_DIR: &str = zalor_ui::account_prefs::DIR;

/// Where an archive entry goes, or `None` for a name that is not allowed. Nothing else is ever
/// written or read, so the session and other secrets in the data directory stay out, and a
/// hostile archive cannot name a path (a cache name is `chat-cache/<plain id>.json` only).
pub fn place_of(name: &str) -> Option<Place> {
    if let Some((_, place)) = ARCHIVE_FILES.iter().find(|(n, _)| *n == name) {
        return Some(*place);
    }
    let prefs = name.starts_with(PREFS_DIR);
    let uid = name
        .strip_prefix(CACHE_DIR)
        .or_else(|| name.strip_prefix(PREFS_DIR))
        .or_else(|| name.strip_prefix(DRAFTS_DIR))
        .or_else(|| name.strip_prefix(HISTORY_DIR))?
        .strip_prefix('/')?
        .strip_suffix(".json")?;
    crate::cache::path_for(Path::new(""), uid)?;
    Some(if prefs { Place::Config } else { Place::Data })
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("not a zalor backup")]
    NotArchive,
    #[error("this backup is from a newer version of zalor (format {0})")]
    Newer(u32),
    #[error("the backup is damaged: {0}")]
    Damaged(String),
    #[error("the backup is too large")]
    TooLarge,
}

#[derive(Serialize, Deserialize)]
struct ArchiveFile {
    format: String,
    version: u32,
    created_ms: i64,
    files: BTreeMap<String, String>,
}

/// Packs `files` (name, bytes) into an archive. Names outside [`ARCHIVE_FILES`] are left out.
pub fn write_archive(files: &[(String, Vec<u8>)], created_ms: i64) -> io::Result<Vec<u8>> {
    let archive = ArchiveFile {
        format: ARCHIVE_FORMAT.to_owned(),
        version: ARCHIVE_VERSION,
        created_ms,
        files: files
            .iter()
            .filter(|(name, _)| place_of(name).is_some())
            .map(|(name, data)| (name.clone(), STANDARD.encode(data)))
            .collect(),
    };
    let json = serde_json::to_vec(&archive).map_err(io::Error::other)?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&json)?;
    gz.finish()
}

/// Unpacks an archive into `(name, bytes)` of the files [`place_of`] allows.
pub fn read_archive(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let mut json = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_ARCHIVE_BYTES + 1)
        .read_to_end(&mut json)
        .map_err(|_| ArchiveError::NotArchive)?;
    if json.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(ArchiveError::TooLarge);
    }
    let archive: ArchiveFile =
        serde_json::from_slice(&json).map_err(|_| ArchiveError::NotArchive)?;
    if archive.format != ARCHIVE_FORMAT {
        return Err(ArchiveError::NotArchive);
    }
    if archive.version > ARCHIVE_VERSION {
        return Err(ArchiveError::Newer(archive.version));
    }
    let mut files = Vec::new();
    for (name, data) in archive.files {
        // Unknown names are ignored, not trusted.
        if place_of(&name).is_none() {
            continue;
        }
        let data = STANDARD
            .decode(data)
            .map_err(|e| ArchiveError::Damaged(format!("{name}: {e}")))?;
        files.push((name, data));
    }
    Ok(files)
}

/// Where zalor keeps its files.
#[derive(Clone, Debug)]
pub struct Dirs {
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
}

impl Dirs {
    fn of(&self, place: Place) -> Option<&Path> {
        match place {
            Place::Data => self.data.as_deref(),
            Place::Config => self.config.as_deref(),
        }
    }
}

/// Reads from `dirs` the files of account `uid` an archive holds. Missing files are left out.
/// Nothing of another account is read, nor the files of earlier versions that name no account.
pub fn collect_files(dirs: &Dirs, uid: &str) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    if crate::cache::path_for(Path::new(""), uid).is_none() {
        return files;
    }
    if let Some(data) = &dirs.data {
        files.extend(
            crate::backup_scope::account_files(uid)
                .into_iter()
                .filter_map(|name| {
                    // The chat cache is a folder; the archive holds it as one document.
                    let bytes = if name.starts_with("chat-cache/") {
                        crate::cache::export(data, uid)?
                    } else {
                        fs::read(data.join(&name)).ok()?
                    };
                    Some((name, bytes))
                }),
        );
    }
    if let Some(config) = &dirs.config
        && let Ok(bytes) = fs::read(config.join("settings.json"))
        && let Some(own) = crate::backup_scope::own_settings(&bytes, uid)
    {
        files.push(("settings.json".to_owned(), own));
    }
    if let Some(config) = &dirs.config {
        let name = crate::backup_scope::prefs_file(uid);
        if let Ok(bytes) = fs::read(config.join(&name)) {
            files.push((name, bytes));
        }
    }
    files
}

/// Writes unpacked archive files into `dirs`.
pub fn write_files(dirs: &Dirs, files: &[(String, Vec<u8>)]) -> io::Result<()> {
    for (name, data) in files {
        let Some(place) = place_of(name) else {
            continue;
        };
        let Some(dir) = dirs.of(place) else {
            continue;
        };
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap_or(dir))?;
        zalo_client::session::write_private_with(&path, data, false).map_err(io::Error::other)?;
    }
    Ok(())
}

// ---- the runner ------------------------------------------------------------------------------

/// Runs backup jobs for the Settings dialog and reports their status.
#[derive(Clone)]
pub struct BackupRunner {
    status: Arc<Mutex<BackupStatus>>,
    model: SharedModel,
    dirs: Dirs,
    settings: SharedSettings,
    waker: Waker,
    /// The account whose imported history is in the model. Held while history files change.
    shown: Arc<Mutex<Option<String>>>,
}

impl BackupRunner {
    pub fn new(model: SharedModel, dirs: Dirs, settings: SharedSettings, waker: Waker) -> Self {
        Self {
            status: Arc::default(),
            model,
            dirs,
            settings,
            waker,
            shown: Arc::default(),
        }
    }

    /// Follows the signed-in account on a thread of its own, for as long as the app runs.
    pub fn follow(&self) {
        let runner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-history".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(FOLLOW_INTERVAL);
                    runner.follow_account();
                }
            });
        if let Err(e) = spawned {
            log::warn!("imported history is shown only at start: {e}");
        }
    }

    fn account(&self) -> Option<String> {
        let core = self.model.lock();
        core.state()
            .account()
            .map(|a| a.user_id.as_str().to_owned())
    }

    /// Shows the imported history of the account that has signed in since the last call.
    pub fn follow_account(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let account = self.account();
        if *shown == account {
            return;
        }
        shown.clone_from(&account);
        let (history, unowned) = match (&account, &self.dirs.data) {
            (Some(uid), Some(data_dir)) => history_of(data_dir, uid),
            _ => (History::default(), false),
        };
        if let Some(uid) = &account
            && history.message_count() > 0
        {
            self.show(uid, &history);
        }
        self.update(|s| s.unowned_history = unowned);
    }

    /// Puts `history` into the model, unless another account is signed in by now.
    fn show(&self, uid: &str, history: &History) {
        let mut core = self.model.lock();
        if core
            .state()
            .account()
            .is_none_or(|a| a.user_id.as_str() != uid)
        {
            return;
        }
        let events = history.events(|id| core.state().display_name(&UserId::new(id)).to_owned());
        for event in events {
            let follow_ups = core.state_mut().apply(event);
            core.dispatch_all(follow_ups);
        }
    }

    pub fn status(&self) -> BackupStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn update(&self, f: impl FnOnce(&mut BackupStatus)) {
        f(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
        self.waker.wake();
    }

    /// Starts `request` on its own thread. Ignored while another job runs.
    pub fn start(&self, request: BackupRequest) {
        let started = {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            if status.busy {
                false
            } else {
                *status = BackupStatus {
                    busy: true,
                    fraction: Some(0.0),
                    step: Some("backup.step_decrypt"),
                    outcome: None,
                    unowned_history: status.unowned_history,
                };
                true
            }
        };
        if !started {
            return;
        }
        let runner = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-backup".into())
            .spawn(move || {
                let outcome = runner.run(request);
                log::info!("backup job finished: {outcome:?}");
                runner.update(|s| {
                    *s = BackupStatus {
                        busy: false,
                        fraction: None,
                        step: None,
                        outcome: Some(outcome),
                        unowned_history: s.unowned_history,
                    };
                });
            });
        if let Err(e) = spawned {
            self.update(|s| {
                *s = BackupStatus {
                    outcome: Some(BackupOutcome::Failed(e.to_string())),
                    unowned_history: s.unowned_history,
                    ..BackupStatus::default()
                };
            });
        }
    }

    fn step(&self, step: &'static str, fraction: f32) {
        self.update(|s| {
            s.step = Some(step);
            s.fraction = Some(fraction);
        });
    }

    fn run(&self, request: BackupRequest) -> BackupOutcome {
        match request {
            BackupRequest::ImportZalo { path, key } => self.run_import(&path, &key),
            BackupRequest::ClaimHistory => self.run_claim(),
            BackupRequest::DeleteUnownedHistory => self.run_delete_unowned(),
            BackupRequest::Export { path, password } => {
                self.run_export(&path, &password.0).map_or_else(
                    |e| BackupOutcome::Failed(e.to_string()),
                    |()| BackupOutcome::Exported,
                )
            }
            BackupRequest::Restore { path, password } => self
                .run_restore(&path, &password.0)
                .unwrap_or_else(|e| BackupOutcome::Failed(e.to_string())),
        }
    }

    fn run_import(&self, path: &Path, key: &str) -> BackupOutcome {
        let Some(data_dir) = &self.dirs.data else {
            return BackupOutcome::Failed("no data directory".into());
        };
        // The import is this account's, whoever is signed in when it ends.
        let Some(uid) = self.account() else {
            return BackupOutcome::Failed("not signed in".into());
        };
        let Some(file) = account_history_path(data_dir, &uid) else {
            return BackupOutcome::Failed("not an account id".into());
        };
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) => return BackupOutcome::Failed(format!("{}: {e}", path.display())),
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let mut history = match load_history(&file) {
            Ok(history) => history,
            Err(e) => return BackupOutcome::Failed(format!("{}: {e}", file.display())),
        };
        let (_, conversations) =
            match import_zalo(&bytes, key, &mut history, |s, f| self.step(s, f)) {
                Ok(done) => done,
                Err(outcome) => return outcome,
            };
        self.step("backup.step_apply", 0.8);
        if let Err(e) = save_history(&file, &history) {
            return BackupOutcome::Failed(format!("{}: {e}", file.display()));
        }
        self.show(&uid, &history);
        BackupOutcome::Imported {
            messages: history.message_count(),
            conversations,
        }
    }

    /// The user says the history without an owner is the signed-in account's.
    fn run_claim(&self) -> BackupOutcome {
        let (Some(data_dir), Some(uid)) = (&self.dirs.data, self.account()) else {
            return BackupOutcome::Failed("not signed in".into());
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = adopt_unowned(data_dir, &uid) {
            return BackupOutcome::Failed(e.to_string());
        }
        self.update(|s| s.unowned_history = false);
        let (history, _) = history_of(data_dir, &uid);
        self.show(&uid, &history);
        BackupOutcome::Imported {
            messages: history.message_count(),
            conversations: history.conversations.len(),
        }
    }

    /// Deletes the history that no account can be told to own.
    fn run_delete_unowned(&self) -> BackupOutcome {
        let Some(data_dir) = &self.dirs.data else {
            return BackupOutcome::Failed("no data directory".into());
        };
        let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = delete_unowned_history(data_dir) {
            return BackupOutcome::Failed(e.to_string());
        }
        self.update(|s| s.unowned_history = false);
        BackupOutcome::Deleted
    }

    fn run_export(&self, path: &Path, password: &str) -> io::Result<()> {
        self.step("backup.step_export", 0.3);
        let uid = self
            .account()
            .ok_or_else(|| io::Error::other("not signed in"))?;
        // Not while a history file is being moved or written.
        let files = {
            let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            collect_files(&self.dirs, &uid)
        };
        let created = chrono::Utc::now().timestamp_millis();
        let mut archive = write_archive(&files, created)?;
        if !password.is_empty() {
            archive = crate::backup_crypt::seal(&archive, password)
                .ok_or_else(|| io::Error::other("the archive could not be encrypted"))?;
        }
        self.step("backup.step_export", 0.8);
        zalo_client::session::write_private_with(path, &archive, true).map_err(io::Error::other)
    }

    fn run_restore(&self, path: &Path, password: &str) -> io::Result<BackupOutcome> {
        self.step("backup.step_restore", 0.2);
        let mut bytes = fs::read(path)?;
        if crate::backup_crypt::is_sealed(&bytes) {
            let Some(open) = crate::backup_crypt::open(&bytes, password) else {
                return Ok(BackupOutcome::WrongPassword);
            };
            bytes = open;
        }
        let files = match read_archive(&bytes) {
            Ok(files) => files,
            Err(ArchiveError::NotArchive) => return Ok(BackupOutcome::WrongKeyOrFile),
            Err(e) => return Ok(BackupOutcome::Failed(e.to_string())),
        };
        self.step("backup.step_restore", 0.5);
        // The restore is this account's, whoever is signed in when it ends.
        let Some(uid) = self.account() else {
            return Ok(BackupOutcome::Failed("not signed in".into()));
        };
        let scoped = crate::backup_scope::scope(files, &uid);
        {
            // Not while a history without an owner is being moved.
            let _files = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            // The chat cache goes into the running app below, which saves it. Written here it
            // would pass for the newest cache at the next start.
            let signed_in = self.account().as_deref() == Some(uid.as_str());
            let files: Vec<(String, Vec<u8>)> = scoped
                .files
                .iter()
                .filter(|(name, _)| !(signed_in && name.starts_with("chat-cache/")))
                .cloned()
                .collect();
            write_files(&self.dirs, &files)?;
            if let (Some(unowned), Some(data_dir)) = (&scoped.unowned_history, &self.dirs.data) {
                // Added to what already waits there, never written over it.
                let path = history_path(data_dir);
                let mut history = load_history(&path)?;
                history.absorb(unowned);
                save_history(&path, &history)?;
            }
        }
        self.step("backup.step_restore", 0.8);
        // Into the running app: no restart needed.
        for (name, data) in &scoped.files {
            if name.starts_with("chat-cache/")
                && let Ok(snapshot) = serde_json::from_slice::<zalor_model::Snapshot>(data)
            {
                let mut core = self.model.lock();
                if core
                    .state()
                    .account()
                    .is_some_and(|a| a.user_id.as_str() == uid)
                {
                    let follow_ups = core
                        .state_mut()
                        .apply(ClientEvent::Restored(Box::new(snapshot)));
                    core.dispatch_all(follow_ups);
                }
            }
        }
        self.settings.update(|s| {
            if let Some(restored) = scoped.settings {
                *s = crate::backup_scope::restored_settings(s, restored, &uid);
            }
            if let Some(prefs) = scoped.prefs {
                let mut all = s.app_prefs();
                all.put_account(&uid, prefs);
                s.set_app_prefs(&all);
            }
        });
        // Restored imported history: read again, for the account it belongs to only.
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.follow_account();
        Ok(BackupOutcome::Restored(LeftOut {
            other_accounts: scoped.others.len(),
            history_aside: scoped.unowned_history.is_some(),
            account_settings: scoped.unowned_prefs,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    use zalo_backup::Entry;
    use zalor_model::{Account, Command, State};
    use zalor_ui::{ModelOptions, event_channel};

    use super::*;
    use crate::settings::Settings;

    /// The fixture `crates/zalo-backup/tests/fixtures/msg.db`: a `SQLite` file with 400 text
    /// messages (two conversations), one very long one and one blank one.
    const FIXTURE: &[u8] = include_bytes!("../../../crates/zalo-backup/tests/fixtures/msg.db");

    fn backup_file(key: &str) -> Vec<u8> {
        zalo_backup::build(
            &[
                Entry {
                    name: "msg.db".into(),
                    data: FIXTURE.to_vec(),
                },
                Entry {
                    name: "readme.txt".into(),
                    data: b"x".to_vec(),
                },
            ],
            key,
        )
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-backup-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn signed_in_state() -> State {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        state
    }

    #[test]
    fn importing_the_fixture_backup_reads_every_text_message() {
        let mut history = History::default();
        let mut steps = Vec::new();
        let (added, conversations) =
            import_zalo(&backup_file("secret"), "SECRET", &mut history, |s, f| {
                steps.push((s, f));
            })
            .unwrap();
        assert_eq!((added, conversations), (401, 2));
        assert_eq!(history.message_count(), 401);
        assert_eq!(history.conversations["g-77"].len(), 80);
        assert_eq!(history.conversations["1001"].len(), 321);
        // Steps run in order, as language keys, and the fraction only grows.
        assert_eq!(steps[0].0, "backup.step_decrypt");
        assert!(steps.windows(2).all(|w| w[0].1 <= w[1].1));
        // The same backup again adds nothing.
        let (again, _) =
            import_zalo(&backup_file("secret"), "secret", &mut history, |_, _| {}).unwrap();
        assert_eq!(again, 0);
        assert_eq!(history.message_count(), 401);
    }

    #[test]
    fn a_wrong_key_or_a_foreign_file_is_reported() {
        let mut history = History::default();
        let err =
            import_zalo(&backup_file("secret"), "other", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::WrongKeyOrFile);
        let err =
            import_zalo(b"not a backup at all, no", "k", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::WrongKeyOrFile);
        // A backup with no database in it.
        let empty = zalo_backup::build(
            &[Entry {
                name: "a.txt".into(),
                data: b"hi".to_vec(),
            }],
            "k",
        );
        let err = import_zalo(&empty, "k", &mut history, |_, _| {}).unwrap_err();
        assert_eq!(err, BackupOutcome::NothingFound);
        assert_eq!(history.message_count(), 0);
    }

    #[test]
    fn imported_messages_show_in_their_conversations() {
        let mut history = History::default();
        import_zalo(&backup_file("k"), "k", &mut history, |_, _| {}).unwrap();
        let mut state = signed_in_state();
        for event in history.events(|id| format!("Chat {id}")) {
            state.apply(event);
        }
        let group = state
            .conversation(&ConvId::new("g-77"))
            .expect("discovered");
        assert_eq!(group.name, "Chat g-77");
        let window = state
            .messages(&ConvId::new("g-77"))
            .expect("messages loaded");
        assert_eq!(window.len(), 80);
        // Oldest first, and the text is the backup's.
        let texts: Vec<String> = window
            .iter()
            .map(|m| match &m.body {
                MessageBody::Text(t) => t.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(texts[0], "Tin nhắn số 5 — xin chào, ăn cơm chưa?");
        assert_eq!(
            texts.last().unwrap(),
            "Tin nhắn số 400 — xin chào, ăn cơm chưa?"
        );
        // Loading the same history twice does not double it.
        for event in history.events(ToOwned::to_owned) {
            state.apply(event);
        }
        assert_eq!(state.messages(&ConvId::new("g-77")).unwrap().len(), 80);
    }

    #[test]
    fn the_history_file_round_trips() {
        let dir = temp("history");
        let path = history_path(&dir);
        assert_eq!(load_history(&path).unwrap(), History::default());
        let mut history = History::default();
        import_zalo(&backup_file("k"), "k", &mut history, |_, _| {}).unwrap();
        save_history(&path, &history).unwrap();
        assert_eq!(load_history(&path).unwrap(), history);
        fs::write(&path, b"{ nope").unwrap();
        assert!(load_history(&path).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn archives_round_trip_and_keep_secrets_out() {
        let files = vec![
            ("chat-cache.json".to_owned(), br#"{"version":1}"#.to_vec()),
            ("settings.json".to_owned(), b"{}".to_vec()),
            // Not on the list: dropped on the way in...
            ("session.json".to_owned(), b"SECRET COOKIES".to_vec()),
            ("../../etc/passwd".to_owned(), b"x".to_vec()),
        ];
        let archive = write_archive(&files, 1_700_000_000_000).unwrap();
        assert!(!archive.windows(14).any(|w| w == b"SECRET COOKIES"));
        let back = read_archive(&archive).unwrap();
        let names: Vec<_> = back.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["chat-cache.json", "settings.json"]);
        assert_eq!(back[0].1, br#"{"version":1}"#);
    }

    #[test]
    fn per_account_caches_are_archived_and_nothing_else_is_named() {
        for ok in [
            "chat-cache/123.json",
            "chat-cache/a_b.json",
            "chat-cache.json",
            "drafts/123.json",
        ] {
            assert_eq!(place_of(ok), Some(Place::Data), "{ok}");
        }
        for bad in [
            "chat-cache/../session.json",
            "chat-cache/a/b.json",
            "chat-cache/.json",
            "chat-cache/x.txt",
            "drafts/../session.json",
            "drafts/x.txt",
            "drafts.json",
            "list-cache/123.json",
            "download-index/123.json",
            "/chat-cache/123.json",
        ] {
            assert_eq!(place_of(bad), None, "{bad}");
        }
        let root = temp("percache");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: None,
        };
        let data = dirs.data.as_ref().unwrap();
        fs::create_dir_all(data.join("chat-cache")).unwrap();
        fs::write(data.join("chat-cache/1.json"), b"one").unwrap();
        fs::write(data.join("chat-cache/2.json"), b"two").unwrap();
        fs::write(data.join("chat-cache/notes.txt"), b"skip").unwrap();
        fs::create_dir_all(data.join("list-cache")).unwrap();
        fs::write(data.join("list-cache/1.json"), b"derived").unwrap();
        // Drafts cannot be rebuilt, so they are archived.
        fs::create_dir_all(data.join("drafts")).unwrap();
        fs::write(data.join("drafts/1.json"), b"draft").unwrap();
        let files = collect_files(&dirs, "1");
        let names: Vec<_> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["chat-cache/1.json", "drafts/1.json"]);
        let back = read_archive(&write_archive(&files, 1).unwrap()).unwrap();
        assert_eq!(back, files);
        // Restoring into an empty data directory recreates the per-account files.
        let fresh = Dirs {
            data: Some(root.join("fresh")),
            config: None,
        };
        write_files(&fresh, &back).unwrap();
        let fresh_data = fresh.data.as_ref().unwrap();
        assert!(!fresh_data.join("chat-cache/2.json").exists());
        assert_eq!(
            fs::read(fresh_data.join("drafts/1.json")).unwrap(),
            b"draft"
        );
        assert!(!fresh_data.join("list-cache").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn foreign_and_newer_archives_are_refused() {
        assert!(matches!(
            read_archive(b"hello"),
            Err(ArchiveError::NotArchive)
        ));
        let gz = |json: &str| {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(json.as_bytes()).unwrap();
            enc.finish().unwrap()
        };
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"other","version":1,"created_ms":0,"files":{}}"#
            )),
            Err(ArchiveError::NotArchive)
        ));
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"zalor-backup","version":9,"created_ms":0,"files":{}}"#
            )),
            Err(ArchiveError::Newer(9))
        ));
        // A hostile archive naming a path outside the list gets nothing written for it.
        let hostile = gz(
            r#"{"format":"zalor-backup","version":1,"created_ms":0,"files":{"../x":"aGk=","settings.json":"e30="}}"#,
        );
        let files = read_archive(&hostile).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "settings.json");
        assert!(matches!(
            read_archive(&gz(
                r#"{"format":"zalor-backup","version":1,"created_ms":0,"files":{"settings.json":"***"}}"#
            )),
            Err(ArchiveError::Damaged(_))
        ));
    }

    fn new_runner(dirs: &Dirs, settings: &SharedSettings) -> (BackupRunner, SharedModel) {
        let (tx, _rx) = mpsc::channel::<Command>();
        let (_events, _) = event_channel();
        let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
        model
            .lock()
            .state_mut()
            .apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Tôi".into(),
                phone: None,
                avatar_url: None,
            }));
        (
            BackupRunner::new(model.clone(), dirs.clone(), settings.clone(), Waker::new()),
            model,
        )
    }

    fn wait(runner: &BackupRunner) -> BackupStatus {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let status = runner.status();
            if !status.busy && status.outcome.is_some() {
                return status;
            }
            assert!(Instant::now() < deadline, "the job did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The whole flow through the runner: import a Zalo backup, then export zalor's data,
    /// lose it, and restore it into a fresh run.
    /// Starred messages live in the per-account chat cache, so the archive carries them and a
    /// restore puts them back into the running model.
    #[test]
    fn starred_messages_travel_in_the_backup() {
        use zalor_model::{
            Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId, Reactions, State,
            Timestamp,
        };
        let root = temp("stars");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        let settings = SharedSettings::new(Settings::default(), dirs.config.clone());
        // The account's cache as the app writes it, with one starred message.
        let mut source = State::new();
        source.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        source.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("bob"),
            },
            "Bob",
        )]));
        source.apply(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![IncomingMessage {
                server_id: MsgId::new("7"),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp(500),
                body: MessageBody::Text("keep this".into()),
                reactions: Reactions::default(),
            }],
            has_older: false,
        });
        let uid = source
            .messages(&conv)
            .unwrap()
            .by_server_id(&MsgId::new("7"))
            .unwrap()
            .uid;
        assert!(source.set_starred(&conv, uid, true, Timestamp(900)));
        let data = dirs.data.as_ref().unwrap();
        fs::create_dir_all(data.join("chat-cache")).unwrap();
        crate::cache::save(
            &crate::cache::path_for(data, "me").unwrap(),
            &source.snapshot(50).unwrap(),
        )
        .unwrap();

        let (runner, _) = new_runner(&dirs, &settings);
        let archive = root.join("stars.zalorbak");
        runner.start(BackupRequest::Export {
            path: archive.clone(),
            password: zalor_ui::Password::default(),
        });
        assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));

        // A fresh app without the cache: the restore brings the star back.
        fs::remove_dir_all(data.join("chat-cache")).unwrap();
        let (fresh_runner, fresh_model) = new_runner(&dirs, &settings);
        assert!(fresh_model.lock().state().starred().is_empty());
        fresh_runner.start(BackupRequest::Restore {
            path: archive,
            password: zalor_ui::Password::default(),
        });
        assert_eq!(
            wait(&fresh_runner).outcome,
            Some(BackupOutcome::Restored(LeftOut::default()))
        );
        let model = fresh_model.lock();
        let stars = model.state().starred();
        assert_eq!(stars.len(), 1);
        assert_eq!(stars[0].server_id, MsgId::new("7"));
        assert_eq!(stars[0].body, MessageBody::Text("keep this".into()));
        assert_eq!(stars[0].starred_at, Timestamp(900));
        drop(model);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one flow, step by step")]
    fn import_export_and_restore_round_trip() {
        let root = temp("flow");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        fs::create_dir_all(&root).unwrap();
        let settings = SharedSettings::new(
            Settings {
                language: "vi".into(),
                notify_sound: false,
                ..Settings::default()
            },
            dirs.config.clone(),
        );
        // Cache files the app wrote earlier (two accounts), derived caches and a session file
        // that must stay out.
        let data = dirs.data.as_ref().unwrap();
        fs::create_dir_all(data.join("chat-cache")).unwrap();
        fs::write(data.join("chat-cache/me.json"), b"not a snapshot").unwrap();
        fs::write(data.join("chat-cache/other.json"), b"other").unwrap();
        for derived in [
            "list-cache",
            "settings-cache",
            "sticker-store",
            "search-index",
            "download-index",
        ] {
            fs::create_dir_all(data.join(derived)).unwrap();
            fs::write(data.join(derived).join("me.json"), b"derived").unwrap();
        }
        fs::write(
            dirs.data.as_ref().unwrap().join("session.json"),
            b"SECRET COOKIES",
        )
        .unwrap();
        settings.update(|s| s.notify_calls = false);

        let (runner, model) = new_runner(&dirs, &settings);
        let zalo = root.join("zalo.zdb");
        fs::write(&zalo, backup_file("topsecret")).unwrap();

        // A wrong key first: reported, nothing written.
        runner.start(BackupRequest::ImportZalo {
            path: zalo.clone(),
            key: "wrong".into(),
        });
        assert_eq!(wait(&runner).outcome, Some(BackupOutcome::WrongKeyOrFile));
        assert!(
            !account_history_path(dirs.data.as_ref().unwrap(), "me")
                .unwrap()
                .exists()
        );

        runner.start(BackupRequest::ImportZalo {
            path: zalo,
            key: "topsecret".into(),
        });
        assert_eq!(
            wait(&runner).outcome,
            Some(BackupOutcome::Imported {
                messages: 401,
                conversations: 2
            })
        );
        // It is in the running model and on disk.
        assert_eq!(
            model
                .lock()
                .state()
                .messages(&ConvId::new("g-77"))
                .unwrap()
                .len(),
            80
        );
        assert_eq!(
            load_history(&account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap())
                .unwrap()
                .message_count(),
            401
        );

        // Export.
        let archive = root.join("mine.zalorbak");
        runner.start(BackupRequest::Export {
            path: archive.clone(),
            password: zalor_ui::Password::default(),
        });
        assert_eq!(wait(&runner).outcome, Some(BackupOutcome::Exported));
        let bytes = fs::read(&archive).unwrap();
        assert!(!bytes.windows(14).any(|w| w == b"SECRET COOKIES"));
        let names: Vec<String> = read_archive(&bytes)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(
            names,
            [
                "chat-cache/me.json",
                "imported-history/me.json",
                "settings.json"
            ]
        );

        // Lose the data, then restore into a fresh app.
        fs::remove_file(account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap()).unwrap();
        fs::remove_file(data.join("chat-cache/me.json")).unwrap();
        let fresh = SharedSettings::new(Settings::default(), dirs.config.clone());
        let (fresh_runner, fresh_model) = new_runner(&dirs, &fresh);
        fresh_runner.start(BackupRequest::Restore {
            path: archive,
            password: zalor_ui::Password::default(),
        });
        assert_eq!(
            wait(&fresh_runner).outcome,
            Some(BackupOutcome::Restored(LeftOut::default()))
        );
        assert_eq!(
            load_history(&account_history_path(dirs.data.as_ref().unwrap(), "me").unwrap())
                .unwrap()
                .message_count(),
            401
        );
        assert_eq!(
            fresh_model
                .lock()
                .state()
                .messages(&ConvId::new("1001"))
                .unwrap()
                .len(),
            321
        );
        // The settings came back, live and on disk.
        assert_eq!(fresh.get().language, "vi");
        assert!(!fresh.get().notify_sound && !fresh.get().notify_calls);
        assert_eq!(
            crate::settings::load(dirs.config.as_ref().unwrap()).language,
            "vi"
        );

        // Not an archive: reported, nothing changes.
        let junk = root.join("junk.zalorbak");
        fs::write(&junk, b"junk").unwrap();
        fresh_runner.start(BackupRequest::Restore {
            path: junk,
            password: zalor_ui::Password::default(),
        });
        assert_eq!(
            wait(&fresh_runner).outcome,
            Some(BackupOutcome::WrongKeyOrFile)
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn restoring_keeps_this_machines_startup_switches() {
        let root = temp("startup");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        let theirs = Settings {
            autostart: true,
            start_minimized: true,
            ..Settings::default()
        };
        let archive = write_archive(
            &[(
                "settings.json".to_owned(),
                serde_json::to_vec(&theirs).unwrap(),
            )],
            0,
        )
        .unwrap();
        fs::create_dir_all(&root).unwrap();
        let file = root.join("theirs.zalorbak");
        fs::write(&file, archive).unwrap();
        let mine = SharedSettings::new(Settings::default(), dirs.config.clone());
        let (runner, _model) = new_runner(&dirs, &mine);
        runner.start(BackupRequest::Restore {
            path: file,
            password: zalor_ui::Password::default(),
        });
        assert_eq!(
            wait(&runner).outcome,
            Some(BackupOutcome::Restored(LeftOut::default()))
        );
        assert!(!mine.get().autostart && !mine.get().start_minimized);
        fs::remove_dir_all(&root).unwrap();
    }

    fn message(id: &str, sender: &str) -> StoredMessage {
        StoredMessage {
            id: id.into(),
            sender: sender.into(),
            ts_ms: 1,
            text: "private".into(),
        }
    }

    fn history(chats: &[(&str, &[&str])]) -> History {
        let conversations = chats.iter().map(|(chat, senders)| {
            let messages = senders.iter().enumerate();
            let messages = messages.map(|(n, s)| message(&format!("{chat}-{n}"), s));
            ((*chat).to_owned(), messages.collect())
        });
        History {
            version: 1,
            conversations: conversations.collect(),
        }
    }

    #[test]
    fn the_owner_of_a_history_is_who_answers_in_its_direct_chats() {
        let owner = |chats| history(chats).owner();
        let mine = Some("7".to_owned());
        assert_eq!(owner(&[("1", &["1", "7"]), ("g", &["2", "3"])]), mine);
        // Nobody answered, "me" is written "0", or only a group: no telling.
        assert_eq!(owner(&[("1", &["1"])]), None);
        assert_eq!(owner(&[("1", &["1", "0", ""])]), None);
        assert_eq!(owner(&[("g", &["7", "3"])]), None);
        // Two accounts' imports mixed together.
        assert_eq!(owner(&[("1", &["1", "7"]), ("2", &["2", "8"])]), None);
    }

    fn sign_in(model: &SharedModel, uid: &str) {
        let mut core = model.lock();
        let _ = core
            .state_mut()
            .apply(ClientEvent::LoggedOut { reason: None });
        let _ = core.state_mut().apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(uid),
            display_name: uid.into(),
            phone: None,
            avatar_url: None,
        }));
    }

    fn shows(model: &SharedModel, chat: &str) -> bool {
        model.lock().state().messages(&ConvId::new(chat)).is_some()
    }

    fn runner_in(root: &Path) -> (BackupRunner, SharedModel, PathBuf) {
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        let settings = SharedSettings::new(Settings::default(), dirs.config.clone());
        let (runner, model) = new_runner(&dirs, &settings);
        (runner, model, root.join("data"))
    }

    #[test]
    fn an_accounts_imported_history_is_shown_to_it_only() {
        let root = temp("owned");
        let (runner, model, data) = runner_in(&root);
        let path = account_history_path(&data, "me").unwrap();
        save_history(&path, &history(&[("1", &["1"])])).unwrap();
        runner.follow_account();
        assert!(shows(&model, "1"));
        sign_in(&model, "other");
        runner.follow_account();
        assert!(!shows(&model, "1"));
        assert!(!runner.status().unowned_history);
        sign_in(&model, "me");
        runner.follow_account();
        assert!(shows(&model, "1"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_old_history_that_identifies_its_account_goes_to_that_account() {
        let root = temp("identified");
        let (runner, model, data) = runner_in(&root);
        let old = history_path(&data);
        save_history(&old, &history(&[("1", &["1", "7"])])).unwrap();
        runner.follow_account();
        assert!(!shows(&model, "1"), "another account's");
        assert!(!runner.status().unowned_history, "and not to be claimed");
        assert!(old.exists());
        sign_in(&model, "7");
        runner.follow_account();
        assert!(shows(&model, "1"));
        assert!(!old.exists());
        let moved = load_history(&account_history_path(&data, "7").unwrap()).unwrap();
        assert_eq!(moved.message_count(), 2);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_old_history_of_nobody_is_hidden_until_it_is_claimed() {
        let root = temp("unowned");
        let (runner, model, data) = runner_in(&root);
        let old = history_path(&data);
        save_history(&old, &history(&[("1", &["1"])])).unwrap();
        runner.follow_account();
        assert!(!shows(&model, "1"));
        assert!(runner.status().unowned_history);
        assert!(old.exists(), "kept");
        runner.start(BackupRequest::ClaimHistory);
        assert_eq!(
            wait(&runner).outcome,
            Some(BackupOutcome::Imported {
                messages: 1,
                conversations: 1
            })
        );
        assert!(shows(&model, "1"));
        assert!(!runner.status().unowned_history);
        assert!(!old.exists() && account_history_path(&data, "me").unwrap().exists());
        sign_in(&model, "other");
        runner.follow_account();
        assert!(!shows(&model, "1"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// A history that cannot be read is neither written over nor removed.
    #[test]
    fn a_damaged_history_is_left_as_it_is() {
        let root = temp("damaged");
        let (runner, _, data) = runner_in(&root);
        let path = account_history_path(&data, "me").unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{ nope").unwrap();
        fs::write(history_path(&data), b"{ nor this").unwrap();
        let zalo = root.join("zalo.zdb");
        fs::write(&zalo, backup_file("k")).unwrap();
        runner.start(BackupRequest::ImportZalo {
            path: zalo,
            key: "k".into(),
        });
        assert!(matches!(
            wait(&runner).outcome,
            Some(BackupOutcome::Failed(_))
        ));
        runner.start(BackupRequest::ClaimHistory);
        assert!(matches!(
            wait(&runner).outcome,
            Some(BackupOutcome::Failed(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"{ nope");
        assert_eq!(fs::read(history_path(&data)).unwrap(), b"{ nor this");
        fs::remove_dir_all(&root).unwrap();
    }

    fn snapshot(uid: &str) -> Vec<u8> {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(uid),
            display_name: uid.into(),
            phone: None,
            avatar_url: None,
        }));
        serde_json::to_vec(&state.snapshot(5).unwrap()).unwrap()
    }

    fn lock_entry() -> zalor_model::app_lock::LockEntry {
        zalor_model::app_lock::LockEntry::with_iterations("1234", [1; 16], 10)
    }

    #[test]
    fn an_export_holds_the_signed_in_accounts_data_only() {
        let root = temp("export-own");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        let data = dirs.data.as_ref().unwrap();
        for uid in ["me", "other"] {
            for name in crate::backup_scope::account_files(uid) {
                fs::create_dir_all(data.join(&name).parent().unwrap()).unwrap();
                fs::write(data.join(name), uid).unwrap();
            }
        }
        fs::write(data.join(CACHE_FILE), snapshot("other")).unwrap();
        save_history(&history_path(data), &history(&[("1", &["1"])])).unwrap();
        let mut settings = Settings::default();
        settings.app_lock.set("me", lock_entry());
        settings.app_lock.set("other", lock_entry());
        settings.sync_handled = ["me".to_owned(), "other".to_owned()].into();
        crate::settings::save(dirs.config.as_ref().unwrap(), &settings).unwrap();

        let files = collect_files(&dirs, "me");
        let names: Vec<_> = files.iter().map(|(n, _)| n.as_str()).collect();
        let mut own = crate::backup_scope::account_files("me").to_vec();
        own.push("settings.json".to_owned());
        assert_eq!(names, own);
        assert!(files[..3].iter().all(|(_, bytes)| bytes == b"me"));
        let exported: Settings = serde_json::from_slice(&files[3].1).unwrap();
        assert_eq!(exported.app_lock.0.keys().collect::<Vec<_>>(), ["me"]);
        assert_eq!(exported.sync_handled.iter().collect::<Vec<_>>(), ["me"]);
        assert!(collect_files(&dirs, "../other").is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    /// An archive of an earlier version holds every account's data.
    #[test]
    fn a_restore_takes_the_signed_in_accounts_part_and_touches_no_other() {
        let root = temp("restore-own");
        let dirs = Dirs {
            data: Some(root.join("data")),
            config: Some(root.join("config")),
        };
        let data = dirs.data.as_ref().unwrap();
        fs::create_dir_all(data.join("drafts")).unwrap();
        fs::write(data.join("drafts/other.json"), b"keep").unwrap();
        save_history(&history_path(data), &history(&[("5", &["5"])])).unwrap();

        let mut theirs = Settings::default();
        theirs.app_lock.set("other", lock_entry());
        theirs.sync_handled = ["other".to_owned()].into();
        let nobodys = history(&[("9", &["9"])]);
        let files = [
            ("chat-cache/other.json".to_owned(), snapshot("other")),
            // Named for one account, holding another's.
            ("chat-cache/me.json".to_owned(), snapshot("third")),
            ("chat-cache.json".to_owned(), snapshot("me")),
            ("drafts/other.json".to_owned(), b"theirs".to_vec()),
            ("drafts/me.json".to_owned(), b"mine".to_vec()),
            ("imported-history/other.json".to_owned(), b"x".to_vec()),
            (
                HISTORY_FILE.to_owned(),
                serde_json::to_vec(&nobodys).unwrap(),
            ),
            (
                "settings.json".to_owned(),
                serde_json::to_vec(&theirs).unwrap(),
            ),
        ];
        fs::create_dir_all(&root).unwrap();
        let file = root.join("old.zalorbak");
        fs::write(&file, write_archive(&files, 0).unwrap()).unwrap();
        let mine = SharedSettings::new(Settings::default(), dirs.config.clone());
        mine.update(|s| s.app_lock.set("me", lock_entry()));
        let (runner, model) = new_runner(&dirs, &mine);
        runner.start(BackupRequest::Restore {
            path: file,
            password: zalor_ui::Password::default(),
        });
        assert_eq!(
            wait(&runner).outcome,
            Some(BackupOutcome::Restored(LeftOut {
                other_accounts: 2,
                history_aside: true,
                account_settings: false,
            }))
        );
        assert_eq!(fs::read(data.join("drafts/other.json")).unwrap(), b"keep");
        assert_eq!(fs::read(data.join("drafts/me.json")).unwrap(), b"mine");
        // Its chats went into the running app, which saves them: a file written here would
        // pass for the newest cache at the next start.
        let restored: zalor_model::Snapshot = serde_json::from_slice(&snapshot("me")).unwrap();
        assert_eq!(
            model.lock().state().conversations().len(),
            restored.conversations.len()
        );
        for absent in [
            "chat-cache/me.json",
            "chat-cache/other.json",
            "imported-history/other.json",
            CACHE_FILE,
        ] {
            assert!(!data.join(absent).exists(), "{absent}");
        }
        // The waiting messages of nobody are added to, not replaced.
        assert_eq!(
            load_history(&history_path(data)).unwrap().message_count(),
            2
        );
        assert!(runner.status().unowned_history);
        // No other account's passcode comes in, and this one's stays.
        assert_eq!(mine.get().app_lock.0.keys().collect::<Vec<_>>(), ["me"]);
        assert!(mine.get().sync_handled.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    /// A file named for the signed-in account is not taken on its name alone, and no name
    /// reaches outside the folders of the archive.
    #[test]
    fn a_hostile_archive_cannot_pass_as_this_accounts() {
        let other = history(&[("1", &["1", "other"])]);
        let scoped = crate::backup_scope::scope(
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

    #[test]
    fn only_a_history_nobody_can_be_told_to_own_is_deleted() {
        let root = temp("delete-unowned");
        let path = history_path(&root);
        save_history(&path, &history(&[("1", &["1", "7"])])).unwrap();
        delete_unowned_history(&root).unwrap();
        assert!(path.exists(), "it has an owner");
        save_history(&path, &history(&[("9", &["9"])])).unwrap();
        delete_unowned_history(&root).unwrap();
        delete_unowned_history(&root).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
