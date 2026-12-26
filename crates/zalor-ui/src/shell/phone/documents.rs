//! zalor in the system's file picker: the downloaded files, by date, never by chat.
//!
//! This is a way into the app for other apps, so it says little and fails closed. It is off
//! until turned on for the signed-in account, and offers nothing while the server has ended the
//! session or the connection was taken over. What `ZalorDocuments.java` may list is the index
//! written here, `documents/index` in the app's private files; no index, nothing to list. There
//! is none while the account has an app passcode, while nobody is signed in, and until the
//! hidden chats and the chats that block sharing are known. A file of a hidden chat, of a chat
//! that blocks sharing or of a disappearing message is never in it, even where the same file is
//! also in another chat. A recall, a deletion, expiry or a cleared chat withdraws the list at
//! once, with or without a window, and it is made anew without them. A dead process learns of
//! none, so the index is offered only for a day after it was last written or, while connected,
//! confirmed. A document is named by a random id that says nothing of its path.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::{
    Command, ConnectionState, ConvId, MessageBody, MsgId, PhotoGone, Session, State,
};

use super::Bridge;
use crate::export_ui::LocalData;

/// The folder of downloads the backend keeps (`download_index::downloads_dir`); only files
/// under one are offered, never a cached picture or anything else of the app's.
const DOWNLOADS: &str = "ZaloDownloads";
const HEADER: &str = "zalor-documents 1";
/// New downloads join the index this often, while the app is drawn.
const REFRESH: Duration = Duration::from_secs(60);
/// While connected, an index this old is marked as still right: `ZalorDocuments.java` offers one
/// for a day after that (`DocumentIndex.FRESH_MS`).
const CONFIRM: Duration = Duration::from_secs(600);

/// What makes an index stale at once.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    account: String,
    /// The hidden chats and those that block sharing.
    withheld: BTreeSet<ConvId>,
}

fn key(state: &State) -> Option<Key> {
    let account = state.account()?;
    if !state.hidden_known() || state.sharing_read() != Some(true) {
        return None;
    }
    Some(Key {
        account: account.user_id.as_str().to_owned(),
        withheld: withheld(state),
    })
}

fn withheld(state: &State) -> BTreeSet<ConvId> {
    state
        .conversations()
        .filter(|c| state.is_hidden(&c.id) || state.sharing_blocked(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

/// Whether nobody is signed in any more. Before the stored session is restored nobody is
/// either, and that is not this.
pub(super) fn signed_out(state: &State) -> bool {
    state.account().is_none()
        && (matches!(state.session(), Session::QrLogin(_)) || state.data_epoch() > 0)
}

/// Whether it was the user who signed out, or a new sign-in is asked for: the setting goes.
fn forget_setting(state: &State) -> bool {
    matches!(state.session(), Session::QrLogin(_)) && !state.signing_in_again()
        || state.signed_out_by_user().is_some()
}

/// The server ended the session or the connection was taken over: the account still shows, but
/// its files are not offered until it is signed in again. The setting stays.
fn revoked(state: &State) -> bool {
    state.session_expired() || state.terminated().is_some()
}

/// What the index was made for, kept beside it: a process started without a screen must know
/// when what it finds is out of date.
fn made_text(key: &Key) -> String {
    key.withheld
        .iter()
        .fold(format!("{}\n", key.account), |mut out, conv| {
            out.push_str(conv.as_str());
            out.push('\n');
            out
        })
}

fn read_made(dir: &Path) -> Option<Key> {
    let text = std::fs::read_to_string(dir.join("made")).ok()?;
    let mut lines = text.lines();
    Some(Key {
        account: lines.next()?.to_owned(),
        withheld: lines.map(ConvId::new).collect(),
    })
}

/// What a message holds that could be a downloaded file.
struct Item {
    msg: Option<MsgId>,
    url: String,
    millis: i64,
    /// A disappearing message's: it must not outlive it outside the app.
    timed: bool,
}

/// What the model knows, taken for a thread to read the rest from the device.
struct Source {
    uid: String,
    chats: Vec<ConvId>,
    withheld: BTreeSet<ConvId>,
    loaded: HashMap<ConvId, Vec<Item>>,
    /// Removed in this process: the stored history may not have caught up.
    removed: HashSet<PhotoGone>,
}

fn items(
    msg: Option<&MsgId>,
    body: &MessageBody,
    millis: i64,
    timed: bool,
) -> impl Iterator<Item = Item> {
    let urls = match body {
        MessageBody::Attachment(a) => [a.url.clone(), a.full_url.clone()],
        _ => [None, None],
    };
    urls.into_iter().flatten().map(move |url| Item {
        msg: msg.cloned(),
        url,
        millis,
        timed,
    })
}

impl Source {
    fn take(state: &State, key: &Key) -> Self {
        let chats: Vec<ConvId> = state.conversations().map(|c| c.id.clone()).collect();
        let loaded = chats
            .iter()
            .filter_map(|conv| {
                let window = state.messages(conv)?;
                let found = window.iter().flat_map(|m| {
                    let timed = state.message_ttl(m) > 0;
                    items(m.server_id.as_ref(), &m.body, m.ts.millis(), timed)
                });
                Some((conv.clone(), found.collect()))
            })
            .collect();
        Self {
            uid: key.account.clone(),
            chats,
            withheld: key.withheld.clone(),
            loaded,
            removed: state.removed().cloned().unwrap_or_default(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Found {
    path: PathBuf,
    millis: i64,
    size: u64,
}

/// The downloaded files that may be offered. `None` where what must be left out cannot be told.
fn build(mut source: Source, local: &LocalData) -> Option<Vec<Found>> {
    let mut history = |conv: &ConvId| -> std::io::Result<Vec<Item>> {
        let mut found: Vec<Item> = (local.history)(&source.uid, conv)?
            .iter()
            .flat_map(|m| items(Some(&m.server_id), &m.body, m.ts.millis(), false))
            .collect();
        found.extend(source.loaded.remove(conv).unwrap_or_default());
        Ok(found)
    };
    // What is kept back comes first: its files are left out wherever else they are.
    let mut kept_back = HashSet::new();
    let mut kept_paths = HashSet::new();
    let uid = source.uid.clone();
    for conv in &source.withheld {
        for item in history(conv).ok()? {
            kept_paths.extend((local.file)(&uid, &item.url).and_then(|p| downloaded(&p)));
            kept_back.insert(item.url);
        }
    }
    let mut offered = Vec::new();
    for conv in source.chats.iter().filter(|c| !source.withheld.contains(c)) {
        // A chat whose history cannot be read now offers nothing.
        let Ok(found) = history(conv) else {
            continue;
        };
        for item in found {
            if item.timed {
                kept_paths.extend((local.file)(&uid, &item.url).and_then(|p| downloaded(&p)));
                kept_back.insert(item.url);
            } else if !was_removed(&source.removed, conv, &item) {
                offered.push(item);
            }
        }
    }
    let mut by_path: BTreeMap<PathBuf, Found> = BTreeMap::new();
    for item in offered {
        if kept_back.contains(&item.url) {
            continue;
        }
        let Some(path) = (local.file)(&uid, &item.url).and_then(|p| downloaded(&p)) else {
            continue;
        };
        if kept_paths.contains(&path) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let found = by_path.entry(path.clone()).or_insert(Found {
            path,
            millis: item.millis,
            size: meta.len(),
        });
        found.millis = found.millis.max(item.millis);
    }
    Some(by_path.into_values().collect())
}

fn was_removed(removed: &HashSet<PhotoGone>, conv: &ConvId, item: &Item) -> bool {
    removed.iter().any(|gone| match gone {
        PhotoGone::Message(c, msg) => c == conv && item.msg.as_ref() == Some(msg),
        PhotoGone::Chat(c, up_to) => c == conv && item.millis <= up_to.millis(),
    })
}

/// `path` with its links followed, if it is a file in a folder of downloads.
fn downloaded(path: &Path) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    let inside = real
        .parent()
        .is_some_and(|dir| dir.components().any(|c| c.as_os_str() == DOWNLOADS));
    (inside && real.is_file()).then_some(real)
}

fn mime(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "aac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("zip") => "application/zip",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

fn day(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
        .date_naive()
        .to_string()
}

fn new_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(bytes.iter().fold(String::new(), |mut id, b| {
        let _ = write!(id, "{b:02x}");
        id
    }))
}

/// One line per document: id, day, time, size, type, name, path.
fn render(files: &[Found], ids: &mut HashMap<PathBuf, String>) -> String {
    let mut out = format!("{HEADER}\n");
    for f in files {
        let (Some(path), Some(name)) =
            (f.path.to_str(), f.path.file_name().and_then(|n| n.to_str()))
        else {
            continue;
        };
        // A tab or a line end in a path would be read as another field or another file.
        if path.chars().any(char::is_control) {
            continue;
        }
        let id = if let Some(id) = ids.get(&f.path) {
            id.clone()
        } else {
            let Some(id) = new_id() else { continue };
            ids.insert(f.path.clone(), id.clone());
            id
        };
        let _ = writeln!(
            out,
            "{id}\t{}\t{}\t{}\t{}\t{name}\t{path}",
            day(f.millis),
            f.millis,
            f.size,
            mime(name)
        );
    }
    out
}

/// The ids and paths of an index.
fn ids_of(index: &str) -> HashMap<PathBuf, String> {
    let mut lines = index.lines();
    if lines.next() != Some(HEADER) {
        return HashMap::new();
    }
    lines
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            (fields.len() == 7).then(|| (PathBuf::from(fields[6]), fields[0].to_owned()))
        })
        .collect()
}

#[derive(Default)]
struct Inner {
    /// The files and ids of what is or was offered; an id stays with its file.
    ids: HashMap<PathBuf, String>,
    /// What the index is being made or was made for.
    made_for: Option<Key>,
    made_at: Option<Instant>,
    /// [`State::removals_mark`] when the last list was started.
    removals: u64,
    /// What the system was last told: offering or not.
    on: Option<bool>,
    /// Moves on whenever what was being made must not be written any more.
    generation: u64,
    building: bool,
    /// The account the blocked-sharing list was asked for.
    asked: Option<String>,
    /// The account signed in, and whether it has a passcode, at the last frame.
    account: Option<String>,
    passcode: bool,
}

#[derive(Clone)]
pub(crate) struct Documents {
    dir: PathBuf,
    bridge: Arc<dyn Bridge>,
    inner: Arc<Mutex<Inner>>,
    local: Option<LocalData>,
    /// Tests build on the calling thread.
    inline: bool,
}

impl Documents {
    pub(crate) fn new(files: &Path, bridge: Arc<dyn Bridge>) -> Self {
        let dir = files.join("documents");
        // What an earlier process left listed.
        let mut inner = Inner::default();
        if let Ok(index) = std::fs::read_to_string(dir.join("index")) {
            inner.made_for = read_made(&dir);
            if inner.made_for.is_some() {
                inner.ids = ids_of(&index);
                inner.on = Some(true);
            } else {
                let _ = std::fs::remove_file(dir.join("index"));
            }
        }
        Self {
            dir,
            bridge,
            inner: Arc::new(Mutex::new(inner)),
            local: None,
            inline: false,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account it was turned on for.
    fn turned_on_for(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("on")).ok()
    }

    /// Turns it on for the account of the last frame, or off. It stays off under a passcode.
    pub(crate) fn set_enabled(&self, on: bool) {
        let (account, passcode) = {
            let inner = self.lock();
            (inner.account.clone(), inner.passcode)
        };
        if let Some(account) = account.filter(|_| on && !passcode) {
            let written = std::fs::create_dir_all(&self.dir)
                .and_then(|()| std::fs::write(self.dir.join("on"), account));
            if written.is_err() {
                log::warn!("cannot remember the file picker setting");
            }
        } else {
            let _ = std::fs::remove_file(self.dir.join("on"));
            self.off(&mut self.lock());
        }
    }

    /// Whether it is on for the signed-in account.
    pub(crate) fn enabled(&self) -> bool {
        let account = self.lock().account.clone();
        account.is_some() && self.turned_on_for() == account
    }

    /// Whether the account has a passcode, which keeps it off.
    pub(crate) fn blocked(&self) -> bool {
        self.lock().passcode
    }

    /// The app is being left, maybe for the picker: what was just downloaded should be in it.
    pub(crate) fn left(&self) {
        self.lock().made_at = None;
    }

    /// Nothing is listed from here on.
    fn unlist(&self, inner: &mut Inner) {
        inner.generation += 1;
        inner.made_for = None;
        inner.made_at = None;
        let index = self.dir.join("index");
        if index.exists() && std::fs::remove_file(&index).is_err() {
            log::warn!("cannot withdraw the documents");
            // At least nothing is left in it.
            let _ = std::fs::write(&index, "");
        }
    }

    /// Nothing is listed, and every grant and the entry in the picker go.
    fn off(&self, inner: &mut Inner) {
        self.unlist(inner);
        if inner.on != Some(false) {
            inner.on = Some(false);
            let ids = inner.ids.drain().map(|(_, id)| id).collect();
            self.bridge.documents(false, ids);
        }
    }

    pub(crate) fn frame(&self, state: &mut State, passcode: bool) -> Option<Command> {
        if forget_setting(state) {
            let _ = std::fs::remove_file(self.dir.join("on"));
        }
        // Not restored yet: nothing can be said, and nothing is listed.
        if state.account().is_none() && !signed_out(state) {
            self.unlist(&mut self.lock());
            return None;
        }
        let account = state.account().map(|a| a.user_id.as_str().to_owned());
        let wanted = {
            let mut inner = self.lock();
            inner.account.clone_from(&account);
            inner.passcode = passcode;
            let wanted = account.is_some()
                && self.turned_on_for() == account
                && !passcode
                && !revoked(state);
            if !wanted {
                self.off(&mut inner);
            }
            wanted
        };
        if !wanted {
            return None;
        }
        if state.sharing_read().is_none() {
            let mut inner = self.lock();
            self.unlist(&mut inner);
            // Once: asking again while it is on its way would ask every frame.
            if inner.asked != account {
                inner.asked = account;
                return state.request_sharing();
            }
            return None;
        }
        self.refresh(state);
        None
    }

    fn refresh(&self, state: &State) {
        // Too many removals to leave out: nothing is offered.
        let Some(key) = key(state).filter(|_| state.removed().is_some()) else {
            self.unlist(&mut self.lock());
            return;
        };
        let Some(local) = self.local.or_else(crate::export_ui::local_data) else {
            return;
        };
        let generation = {
            let mut inner = self.lock();
            if inner.made_for.as_ref() != Some(&key) || inner.removals != state.removals_mark() {
                self.unlist(&mut inner);
            } else if inner.building || inner.made_at.is_some_and(|at| at.elapsed() < REFRESH) {
                return;
            }
            inner.made_for = Some(key.clone());
            inner.made_at = Some(Instant::now());
            inner.removals = state.removals_mark();
            inner.building = true;
            inner.generation
        };
        let source = Source::take(state, &key);
        let this = self.clone();
        let work = move || {
            let files = build(source, &local);
            this.publish(generation, files);
        };
        if self.inline {
            work();
        } else if std::thread::Builder::new()
            .name("zalor-documents".into())
            .spawn(work)
            .is_err()
        {
            self.lock().building = false;
        }
    }

    fn publish(&self, generation: u64, files: Option<Vec<Found>>) {
        let mut inner = self.lock();
        inner.building = false;
        // Withdrawn, or made anew, while this was read: it is old.
        if inner.generation != generation {
            inner.made_at = None;
            return;
        }
        let Some(files) = files else {
            self.unlist(&mut inner);
            return;
        };
        let kept: HashSet<&PathBuf> = files.iter().map(|f| &f.path).collect();
        let gone: Vec<PathBuf> = inner
            .ids
            .keys()
            .filter(|p| !kept.contains(p))
            .cloned()
            .collect();
        let gone: Vec<String> = gone.iter().filter_map(|p| inner.ids.remove(p)).collect();
        let index = render(&files, &mut inner.ids);
        let Some(made) = inner.made_for.as_ref().map(made_text) else {
            return;
        };
        let part = self.dir.join("index.part");
        let written = std::fs::create_dir_all(&self.dir)
            .and_then(|()| std::fs::write(self.dir.join("made"), made))
            .and_then(|()| std::fs::write(&part, index))
            .and_then(|()| std::fs::rename(&part, self.dir.join("index")));
        if written.is_err() {
            log::warn!("cannot offer the documents");
            self.unlist(&mut inner);
            return;
        }
        inner.on = Some(true);
        self.bridge.documents(true, gone);
    }

    /// Connected, so removals reach us, and none has: the index is right as of now.
    fn confirm(&self) {
        let index = self.dir.join("index");
        let old = std::fs::metadata(&index)
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= CONFIRM));
        if old {
            let touched = std::fs::File::options()
                .write(true)
                .open(index)
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
            if touched.is_err() {
                log::warn!("cannot keep the documents listed");
            }
        }
    }

    /// The model changed with or without a frame: a hidden chat, a removed message, a sign-out or
    /// another account take the list away at once. After a removal it is made anew here.
    pub(crate) fn model_changed(&self, state: &State) {
        let mut inner = self.lock();
        if signed_out(state) || revoked(state) {
            if forget_setting(state) {
                let _ = std::fs::remove_file(self.dir.join("on"));
            }
            self.off(&mut inner);
            return;
        }
        let Some(account) = state.account() else {
            return;
        };
        if let Some(made_for) = &inner.made_for {
            if account.user_id.as_str() != made_for.account {
                self.off(&mut inner);
                return;
            }
            if state.hidden_known() && !withheld(state).is_subset(&made_for.withheld) {
                // More is to be kept back than the list was made with.
                self.unlist(&mut inner);
            }
        }
        if inner.removals == state.removals_mark() {
            if inner.made_for.is_some() && state.connection() == ConnectionState::Online {
                self.confirm();
            }
            return;
        }
        // Nothing is listed until it is read anew, without the removed.
        self.unlist(&mut inner);
        let wanted = inner.on == Some(true)
            && !inner.passcode
            && self.turned_on_for().as_deref() == Some(account.user_id.as_str());
        drop(inner);
        if wanted {
            self.refresh(state);
        }
    }
}

#[cfg(test)]
mod tests;
