//! The files of one account's cache folder: what is in each, how one is written and how the
//! folder is read back into a [`Snapshot`] (docs/chat-cache.md).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread;

use md5::{Digest as _, Md5};
use rand_core::{OsRng, RngCore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zalo_client::seal::ASIDE_SUFFIXES;
use zalor_model::notices::Saved;
use zalor_model::organizer::Organizer;
use zalor_model::segments::CloudSegment;
use zalor_model::starred::StarredMessage;
use zalor_model::vanish::VanishSnapshot;
use zalor_model::{
    Account, CachedMessages, ConvId, Conversation, IncomingMessage, MessageBody, MsgId, Profile,
    Rejected, SNAPSHOT_VERSION, Snapshot,
};

/// Bumped when the folder's files change incompatibly.
const FORMAT: u32 = 1;
pub(super) const INDEX: &str = "index";
pub(super) const ROWS: &str = "rows";
pub(super) const PEOPLE: &str = "people";
/// [`Organizer`], in a file of its own and never in `index`: a version that does not know it
/// rewrites `index` without what it cannot read, and leaves other files alone.
pub(super) const ORGANIZER: &str = "organizer";
/// [`Arrangement`], apart for the same reason.
pub(super) const ARRANGEMENT: &str = "arrangement";
const CHAT_EXT: &str = ".chat";
/// What the stub says it is.
const STUB_FORMAT: &str = "folder";
/// The most threads that read conversation files.
const READERS: usize = 8;

/// `index`: what belongs to the account as a whole.
#[derive(Serialize, Deserialize)]
pub(super) struct Index {
    pub format: u32,
    pub version: u32,
    /// Keys the file names, so that they name nobody.
    pub salt: String,
    pub account: Account,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Vec<ConvId>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starred: Vec<StarredMessage>,
    #[serde(default, skip_serializing_if = "Saved::is_empty")]
    pub notices: Saved,
    /// Lost under an older version, which costs one repeated notice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unshown: Vec<(ConvId, MsgId)>,
    #[serde(default, skip_serializing_if = "VanishSnapshot::is_empty")]
    pub vanish: VanishSnapshot,
}

impl Index {
    pub(super) fn of<M>(head: Snapshot<M>, salt: &str) -> Self {
        Self {
            format: FORMAT,
            version: head.version,
            salt: salt.to_owned(),
            account: head.account,
            hidden: head.hidden,
            starred: head.starred,
            notices: head.notices,
            unshown: head.unshown,
            vanish: head.vanish,
        }
    }
}

/// The chat-list row of a conversation and what the model keeps beside it. `rows` holds these.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Row {
    /// With `rev` 0: a restore starts its own count.
    pub conversation: Conversation,
    #[serde(default)]
    pub mentioned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<CloudSegment>,
}

/// One `<name>.chat` file.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Chat {
    #[serde(flatten)]
    pub row: Row,
    pub messages: Vec<IncomingMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ttls: Vec<(MsgId, i64)>,
    /// The messages that came in the clear ([`Snapshot::unencrypted`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unencrypted: Vec<MsgId>,
}

/// The single file of earlier versions, after the move: what they and `zalor chats` find.
#[derive(Serialize, Deserialize)]
struct Stub {
    format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hidden: Option<Vec<ConvId>>,
}

/// Where the messages that could not be applied are kept, in the account's folder, for a
/// later version to look at or try again.
pub(super) const ASIDE: &str = "set-aside";
/// The most of them kept, by number and by size.
const MAX_ASIDE: usize = 2048;
const MAX_ASIDE_BYTES: u64 = 16 << 20;

/// Writes one set-aside message into `dir`, the account's folder, drops the oldest beyond
/// the limits and says how many those were.
pub(super) fn keep_aside(dir: &Path, rejected: &Rejected) -> io::Result<u32> {
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Kept<'a> {
        Live {
            conv: &'a ConvId,
            message: &'a IncomingMessage,
        },
        Unparsed {
            conv: &'a ConvId,
            msg: &'a MsgId,
            raw: &'a str,
        },
    }
    let kept = match rejected {
        Rejected::Live { conv, message } => Kept::Live { conv, message },
        Rejected::Unparsed { conv, msg, raw } => Kept::Unparsed { conv, msg, raw },
    };
    let aside = dir.join(ASIDE);
    private_dir(&aside)?;
    let mut numbers: Vec<u64> = fs::read_dir(&aside)?
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
        .collect();
    numbers.sort_unstable();
    let next = numbers.last().map_or(0, |n| n + 1);
    write_file(&aside.join(format!("{next}.json")), &encode(&kept)?)?;
    numbers.push(next);
    let dropped = trim_aside(&aside, &numbers, MAX_ASIDE, MAX_ASIDE_BYTES);
    sync_dir(&aside)?;
    Ok(dropped)
}

/// Removes the oldest of the set-aside files `numbers` (ascending) until at most `files` of
/// them and `bytes` are left; the newest always stays.
pub(super) fn trim_aside(aside: &Path, numbers: &[u64], files: usize, bytes: u64) -> u32 {
    let path = |n: &u64| aside.join(format!("{n}.json"));
    let mut kept = 0;
    let mut size = 0;
    let mut dropped = 0;
    for n in numbers.iter().rev() {
        size += fs::symlink_metadata(path(n)).map_or(0, |m| m.len());
        if kept > 0 && (kept == files || size > bytes) {
            remove_path(&path(n));
            dropped += 1;
        } else {
            kept += 1;
        }
    }
    dropped
}

/// What `<uid>.json` holds.
pub(super) enum Single {
    Missing,
    /// The stub, with its hidden set.
    Stub(Option<Vec<ConvId>>),
    /// A whole cache, written by an earlier version: newer than the folder.
    Cache(Box<Snapshot>),
    /// Neither, or it cannot be read.
    Unreadable,
}

pub(super) fn read_single(path: &Path) -> Single {
    let bytes = match read_file(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Single::Missing,
        Err(e) => {
            log::warn!("cannot read the chat cache: {}", e.kind());
            return Single::Unreadable;
        }
    };
    if let Ok(stub) = serde_json::from_slice::<Stub>(&bytes)
        && stub.format == STUB_FORMAT
    {
        return Single::Stub(stub.hidden);
    }
    match serde_json::from_slice::<Snapshot>(&bytes) {
        Ok(s) if s.version == SNAPSHOT_VERSION => Single::Cache(Box::new(s)),
        Ok(_) => Single::Unreadable,
        Err(e) => {
            log::warn!(
                "the chat cache is not valid: {}",
                zalo_redact::scrub(&e.to_string())
            );
            Single::Unreadable
        }
    }
}

pub(super) fn stub(hidden: Option<Vec<ConvId>>) -> io::Result<Vec<u8>> {
    encode(&Stub {
        format: STUB_FORMAT.to_owned(),
        hidden,
    })
}

pub(super) fn encode<T: Serialize>(value: &T) -> io::Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(io::Error::other)
}

/// Tells whether a file has to be written: its length and a hash of its bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Digest(usize, u64);

impl Digest {
    pub(super) fn len(self) -> u64 {
        self.0 as u64
    }

    pub(super) fn of(bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(bytes);
        Self(bytes.len(), hasher.finish())
    }

    pub(super) fn of_file(path: &Path) -> Option<Self> {
        read_file(path).ok().map(|bytes| Self::of(&bytes))
    }
}

/// `path` with `suffix` added to its name.
pub(super) fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The names of what interrupted writes left in `dir`.
pub(super) fn temporary_files(dir: &Path) -> Vec<std::ffi::OsString> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| Path::new(name).extension().is_some_and(|x| x == "tmp"))
        .collect()
}

pub(super) fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// The bytes of a regular file, opened if it is a sealed file of the cache.
pub(super) fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    super::sealed::open(path, read_raw(path)?)
}

/// The bytes of a regular file as they are; a link is not followed.
pub(super) fn read_raw(path: &Path) -> io::Result<Vec<u8>> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if !kind.is_file() {
        return Err(io::Error::other("not a file"));
    }
    fs::read(path)
}

/// Makes `dir` and its parents for the owner only. `dir` and its parent (the cache folder) must
/// not be links.
pub(super) fn private_dir(dir: &Path) -> io::Result<()> {
    if is_link(dir) || dir.parent().is_some_and(is_link) {
        return Err(io::Error::other("a folder of the chat cache is a link"));
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    #[cfg(unix)]
    for dir in [Some(dir), dir.parent()].into_iter().flatten() {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes `bytes` beside `path`, readable by the owner only; [`fs::rename`] puts it in place.
fn write_beside(path: &Path, bytes: &[u8]) -> io::Result<(PathBuf, fs::File)> {
    let bytes = &super::sealed::seal(path, bytes)?;
    let tmp = beside(path, ".tmp");
    // What an interrupted write left, or a link somebody put there: never written through.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&tmp).and_then(|mut file| {
        file.write_all(bytes)?;
        Ok(file)
    });
    match written {
        Ok(file) => Ok((tmp, file)),
        Err(e) => {
            drop(fs::remove_file(&tmp));
            Err(e)
        }
    }
}

/// Replaces `path` with `bytes` in one step, readable by the owner only. The bytes are on the
/// disk before they take the name; the name itself is once [`sync_dir`] has run.
pub(super) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (tmp, file) = write_beside(path, bytes)?;
    #[cfg(test)]
    synced(path);
    let done = file.sync_all().and_then(|()| fs::rename(&tmp, path));
    if done.is_err() {
        drop(fs::remove_file(&tmp));
    }
    done
}

/// The most files [`write_files`] holds open and syncs together.
pub(super) const BATCH: usize = 64;

/// [`write_file`] for up to [`BATCH`] files of `dir`: all are written, then synced at the same
/// time (the file system commits them together), then renamed.
pub(super) fn write_files(dir: &Path, files: &[(&str, &[u8])]) -> io::Result<()> {
    let mut written = Vec::with_capacity(files.len());
    let done = files
        .iter()
        .try_for_each(|(name, bytes)| {
            let path = dir.join(name);
            let (tmp, file) = write_beside(&path, bytes)?;
            written.push((tmp, path, file));
            Ok(())
        })
        .and_then(|()| {
            #[cfg(test)]
            for (_, path, _) in &written {
                synced(path);
            }
            thread::scope(|scope| {
                let syncing: Vec<_> = written
                    .chunks(written.len().div_ceil(READERS).max(1))
                    .map(|part| {
                        scope
                            .spawn(move || part.iter().try_for_each(|(_, _, file)| file.sync_all()))
                    })
                    .collect();
                syncing.into_iter().try_for_each(|sync| {
                    sync.join()
                        .unwrap_or_else(|_| Err(io::Error::other("a sync thread panicked")))
                })
            })
        })
        .and_then(|()| {
            written
                .iter()
                .try_for_each(|(tmp, path, _)| fs::rename(tmp, path))
        });
    if done.is_err() {
        for (tmp, _, _) in &written {
            drop(fs::remove_file(tmp));
        }
    }
    done
}

/// Makes what was renamed into or removed from `dir` survive a power cut. Windows has no such
/// call for a folder; NTFS journals its names.
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    synced(dir);
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Removes a file, a link (not what it points at) or a folder with all in it.
pub(super) fn remove_path(path: &Path) {
    let removed = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    if let Err(e) = removed
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove part of the chat cache: {}", e.kind());
    }
}

/// Renames a file or folder that cannot be understood, so that nothing is written over it.
/// Returns whether it is out of the way.
pub(super) fn set_aside(path: &Path) -> bool {
    let [first, last] = ASIDE_SUFFIXES.map(|suffix| beside(path, suffix));
    let to = if first.exists() { last } else { first };
    if to.is_dir() {
        remove_path(&to);
    }
    match fs::rename(path, to) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("cannot keep part of the chat cache aside: {}", e.kind());
            false
        }
    }
}

pub(super) fn new_salt() -> String {
    format!("{:016x}{:016x}", OsRng.next_u64(), OsRng.next_u64())
}

/// The file name of `conv`'s messages.
pub(super) fn chat_name(salt: &str, conv: &ConvId) -> String {
    let hash = Md5::new()
        .chain_update(salt.as_bytes())
        .chain_update(conv.as_str().as_bytes())
        .finalize();
    let mut name = hash.iter().fold(String::new(), |mut name, byte| {
        let _ = write!(name, "{byte:02x}");
        name
    });
    name.push_str(CHAT_EXT);
    name
}

/// The names of the conversation files in `dir`.
pub(super) fn chat_files(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && name.ends_with(CHAT_EXT)
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// A folder read back.
pub(super) struct Folder {
    pub snapshot: Snapshot,
    /// The files that could not be understood.
    pub damaged: Vec<PathBuf>,
}

/// Why a folder gives nothing.
pub(super) enum Unusable {
    /// There is no `index`.
    Empty,
    /// `index` cannot be understood: nothing else can be placed.
    Damaged,
}

pub(super) fn read_index(dir: &Path) -> Result<Index, Unusable> {
    let bytes = match read_file(&dir.join(INDEX)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Unusable::Empty),
        Err(e) => {
            log::warn!("cannot read the chat cache: {}", e.kind());
            // Not to be written over either.
            return Err(Unusable::Damaged);
        }
    };
    match serde_json::from_slice::<Index>(&bytes) {
        Ok(index) if index.format == FORMAT && index.version == SNAPSHOT_VERSION => Ok(index),
        _ => Err(Unusable::Damaged),
    }
}

/// Parses `dir/<name>`. A file that is not there gives nothing; one that cannot be read or
/// understood is noted in `damaged`, so that it is not written over.
pub(super) fn read_part<T: DeserializeOwned>(
    dir: &Path,
    name: &str,
    damaged: &mut Vec<PathBuf>,
) -> Option<T> {
    let path = dir.join(name);
    let bytes = match read_file(&path) {
        Ok(bytes) => bytes,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read part of the chat cache: {}", e.kind());
                damaged.push(path);
            }
            return None;
        }
    };
    // A file that makes the parser panic would do so at every start: it is damaged too.
    let part = zalo_redact::catching(|| serde_json::from_slice(&bytes).ok())
        .ok()
        .flatten();
    if part.is_none() {
        log::warn!("part of the chat cache is damaged");
        damaged.push(path);
    }
    part
}

/// The conversation files, read on several threads.
fn read_chats(dir: &Path, damaged: &mut Vec<PathBuf>) -> Vec<Chat> {
    let names = chat_files(dir).unwrap_or_default();
    let threads = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(READERS);
    let read = |names: &[String]| {
        let mut damaged = Vec::new();
        let chats: Vec<Chat> = names
            .iter()
            .filter_map(|name| read_part(dir, name, &mut damaged))
            .collect();
        (chats, damaged)
    };
    let parts = thread::scope(|scope| {
        let readers: Vec<_> = names
            .chunks(names.len().div_ceil(threads).max(1))
            .map(|part| scope.spawn(move || read(part)))
            .collect();
        readers
            .into_iter()
            .filter_map(|reader| reader.join().ok())
            .collect::<Vec<_>>()
    });
    let mut chats = Vec::with_capacity(names.len());
    for (part, bad) in parts {
        chats.extend(part);
        damaged.extend(bad);
    }
    chats
}

pub(super) fn read_folder(dir: &Path) -> Result<Folder, Unusable> {
    if !is_real_dir(dir) || dir.parent().is_some_and(is_link) {
        return Err(Unusable::Empty);
    }
    let index = read_index(dir)?;
    let mut damaged = Vec::new();
    let rows: Vec<Row> = read_part(dir, ROWS, &mut damaged).unwrap_or_default();
    let profiles: Vec<Profile> = read_part(dir, PEOPLE, &mut damaged).unwrap_or_default();
    let chats = read_chats(dir, &mut damaged);
    let mut organizer: Organizer = read_part(dir, ORGANIZER, &mut damaged).unwrap_or_default();
    // A version that knows no collections may have run and seen a message recalled.
    for chat in &chats {
        for message in chat
            .messages
            .iter()
            .filter(|m| m.body == MessageBody::Recalled)
        {
            organizer
                .collections
                .drop_message(&chat.row.conversation.id, Some(&message.server_id));
        }
    }

    // A conversation's own file is never older than its row in `rows`.
    let mut all: HashMap<ConvId, Row> = rows
        .into_iter()
        .map(|row| (row.conversation.id.clone(), row))
        .collect();
    let mut messages = Vec::with_capacity(chats.len());
    let mut vanish = index.vanish;
    let mut unencrypted = Vec::new();
    for chat in chats {
        let conv = chat.row.conversation.id.clone();
        vanish.messages.extend(chat.ttls);
        unencrypted.extend(chat.unencrypted);
        messages.push(CachedMessages {
            conv: conv.clone(),
            messages: chat.messages,
        });
        all.insert(conv, chat.row);
    }
    messages.sort_by(|a, b| a.conv.cmp(&b.conv));
    vanish.messages.sort();
    unencrypted.sort();
    let mut rows: Vec<Row> = all.into_values().collect();
    rows.sort_by(|a, b| a.conversation.id.cmp(&b.conversation.id));
    let mentions = rows
        .iter()
        .filter(|r| r.mentioned)
        .map(|r| r.conversation.id.clone())
        .collect();
    let segments = rows
        .iter()
        .filter_map(|r| Some((r.conversation.id.clone(), r.segment.clone()?)))
        .collect();
    Ok(Folder {
        snapshot: Snapshot {
            version: index.version,
            account: index.account,
            profiles,
            conversations: rows.into_iter().map(|r| r.conversation).collect(),
            messages,
            mentions,
            unencrypted,
            segments,
            starred: index.starred,
            notices: index.notices,
            organizer,
            arrangement: read_part(dir, ARRANGEMENT, &mut damaged).unwrap_or_default(),
            unshown: index.unshown,
            vanish,
            hidden: index.hidden,
        },
        damaged,
    })
}

/// Writes `snapshot` as the files of the folder `dir`, which must be new.
pub(super) fn write_folder(dir: &Path, snapshot: &Snapshot) -> io::Result<()> {
    private_dir(dir)?;
    let salt = new_salt();
    let mut ttls: HashMap<&MsgId, i64> = snapshot
        .vanish
        .messages
        .iter()
        .map(|(id, ttl)| (id, *ttl))
        .collect();
    let mentions: HashSet<&ConvId> = snapshot.mentions.iter().collect();
    let unencrypted: HashSet<&MsgId> = snapshot.unencrypted.iter().collect();
    let messages: HashMap<&ConvId, &CachedMessages> =
        snapshot.messages.iter().map(|m| (&m.conv, m)).collect();
    let mut rows = Vec::new();
    let mut batch: Vec<(String, Vec<u8>)> = Vec::new();
    let flush = |batch: &mut Vec<(String, Vec<u8>)>| {
        let files: Vec<(&str, &[u8])> = batch
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        write_files(dir, &files).map(|()| batch.clear())
    };
    for conversation in &snapshot.conversations {
        let mut row = Row {
            conversation: conversation.clone(),
            mentioned: mentions.contains(&conversation.id),
            segment: snapshot.segments.get(&conversation.id).cloned(),
        };
        row.conversation.rev = 0;
        let Some(cached) = messages.get(&conversation.id) else {
            rows.push(row);
            continue;
        };
        let chat = Chat {
            row,
            messages: cached.messages.clone(),
            ttls: cached
                .messages
                .iter()
                .filter_map(|m| Some((m.server_id.clone(), ttls.remove(&m.server_id)?)))
                .collect(),
            unencrypted: cached
                .messages
                .iter()
                .filter(|m| unencrypted.contains(&m.server_id))
                .map(|m| m.server_id.clone())
                .collect(),
        };
        let name = chat_name(&salt, &conversation.id);
        batch.push((name, encode(&chat)?));
        if batch.len() == BATCH {
            flush(&mut batch)?;
        }
    }
    flush(&mut batch)?;
    let mut head = Index::of(snapshot.clone(), &salt);
    head.vanish.messages.retain(|(id, _)| ttls.contains_key(id));
    write_file(&dir.join(ROWS), &encode(&rows)?)?;
    write_file(&dir.join(PEOPLE), &encode(&snapshot.profiles)?)?;
    write_file(&dir.join(INDEX), &encode(&head)?)?;
    if !snapshot.organizer.is_empty() {
        write_file(&dir.join(ORGANIZER), &encode(&snapshot.organizer)?)?;
    }
    if !snapshot.arrangement.is_empty() {
        write_file(&dir.join(ARRANGEMENT), &encode(&snapshot.arrangement)?)?;
    }
    sync_dir(dir)
}

/// What a test runs at each file sync below a folder of its own: a slow disk, or something
/// that happens in the middle of a write.
#[cfg(test)]
pub(super) type OnSync = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
static ON_SYNC: std::sync::Mutex<Vec<(PathBuf, OnSync)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn on_sync(below: &Path, run: OnSync) {
    ON_SYNC.lock().unwrap().push((below.to_owned(), run));
}

#[cfg(test)]
pub(super) fn synced(path: &Path) {
    let run: Vec<OnSync> = ON_SYNC
        .lock()
        .unwrap()
        .iter()
        .filter(|(below, _)| path.starts_with(below))
        .map(|(_, run)| run.clone())
        .collect();
    for run in run {
        run();
    }
}
