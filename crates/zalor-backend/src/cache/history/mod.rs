//! The message history on this device (docs/history.md): every message the model has seen, and
//! every later change to it, in append-only segment files per conversation.
//!
//! ```text
//! <data dir>/messages/<uid>/salt
//! <data dir>/messages/<uid>/limits         the limits the user chose for it
//! <data dir>/messages/<uid>/cleared        a second copy of what each `meta` says was cleared
//! <data dir>/messages/<uid>/<hash>/meta            what the segments hold (rebuilt if stale)
//! <data dir>/messages/<uid>/<hash>/<number>.seg    one JSON line per message
//! ```
//!
//! A new message is appended and synced. A change to a stored one (recall, delete, reaction,
//! expiry) rewrites its segment, so that removed text leaves the disk. Whoever writes, removes
//! or reads holds [`super::files`] (a read repairs what it finds damaged).

mod archive;
mod codec;
pub(crate) mod index;
#[cfg(test)]
mod scale_tests;
#[cfg(test)]
mod sealed_tests;
mod segment;
#[cfg(test)]
mod tests;

pub use archive::{Exported, export, import};
pub use index::{Match, Searched, Wanted};

use crate::lock_order::{self, Rank};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use zalor_model::storage::HistoryKeep;
use zalor_model::{
    ConvId, HistoryOp, IncomingMessage, MessageBody, MsgId, Reactions, UserId, vanish,
};

use super::Pause;
use super::store::{self, private_dir, read_file, remove_path, sync_dir, write_file};
pub(crate) use codec::Codec;
use segment::{Info, Line, Seg, id_key};

/// Folder of the histories in the data directory.
pub const DIR_NAME: &str = "messages";
const SALT: &str = "salt";
/// Present once what was loaded before the history existed is in it.
const SEEDED: &str = "seeded";
/// Held while the history is written, so that a second zalor cannot cut off what this one wrote.
const LOCK: &str = "lock";
const LIMITS: &str = "limits";
const CLEARED: &str = "cleared";
const FORMAT: u32 = 1;

/// By conversation folder: (`cleared_before`, `deleted_before`).
type Cleared = BTreeMap<String, (i64, i64)>;

/// Histories in which something could not be read since [`take_damaged`] last asked.
static DAMAGED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Histories whose last write failed: a rename may be there without having been synced.
static UNSYNCED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// `file` of a conversation in a history is damaged: the user is to be told.
fn damaged(file: &Path) {
    log::warn!("part of the message history is damaged");
    if let Some(dir) = file.parent().and_then(Path::parent) {
        let mut all = DAMAGED.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(dir.to_path_buf());
    }
}

/// A [`Pause`] for work that keeps the files to itself.
#[expect(clippy::unnecessary_wraps)]
fn no_pause() -> io::Result<()> {
    Ok(())
}

/// How many conversations of one batch are written at the same time. Each is synced, and syncs
/// made together share their commits: a burst over many chats costs a few, not one a chat.
const TOGETHER: usize = 16;

/// [`TOGETHER`]; one while a test counts the steps of its own thread.
fn written_together() -> usize {
    #[cfg(test)]
    if fault::armed() {
        return 1;
    }
    TOGETHER
}

/// Writes and syncs each, all of them on the disk when this returns.
fn write_together(touched: &mut [(Conv, bool)], again: bool) -> io::Result<()> {
    let write = |open: &mut Conv| {
        open.write()?;
        // Also when nothing changed now.
        if again && store::is_real_dir(&open.dir) {
            sync_dir(&open.dir)?;
        }
        Ok(())
    };
    if let [(open, _)] = touched {
        return write(open);
    }
    std::thread::scope(|scope| {
        let writing: Vec<_> = touched
            .iter_mut()
            .map(|(open, _)| {
                std::thread::Builder::new()
                    .name("zalor-history-write".into())
                    .spawn_scoped(scope, move || write(open))
            })
            .collect();
        writing.into_iter().try_for_each(|thread| {
            thread?
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("a history write panicked")))
        })
    })
}

/// A place where a write can be interrupted.
#[cfg_attr(not(test), expect(clippy::unnecessary_wraps))]
fn step() -> io::Result<()> {
    #[cfg(test)]
    fault::step()?;
    Ok(())
}

/// What is kept (Settings, Data & storage). Zero means no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_age_ms: i64,
}

impl From<HistoryKeep> for Limits {
    fn from(keep: HistoryKeep) -> Self {
        Self {
            max_bytes: u64::from(keep.max_mb) << 20,
            max_age_ms: i64::from(keep.max_days) * 24 * 60 * 60 * 1000,
        }
    }
}

/// A page of stored messages, oldest first.
pub struct Page {
    pub messages: Vec<IncomingMessage>,
    pub has_older: bool,
    /// Those of them that are marked "Not encrypted".
    pub unencrypted: Vec<MsgId>,
    /// The disappearing time of those that have one: without it they would stay.
    pub ttls: Vec<(MsgId, i64)>,
}

/// The history of one account.
pub struct History {
    codec: Codec,
    dir: PathBuf,
}

/// Whether the limits of Settings may be applied to a history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agreed {
    /// The history has the same ones.
    Yes,
    /// It was kept with these: nothing is removed until the user chooses.
    Differs(HistoryKeep),
    /// Its record is lost or damaged: likewise.
    Unknown,
}

/// What was removed from a conversation by the user or a sender, not by a limit: copies of it
/// elsewhere on the disk are to go too.
pub struct Removal {
    pub conv: ConvId,
    pub ids: HashSet<MsgId>,
    /// The conversation was deleted up to this time.
    pub deleted_before: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Meta {
    format: u32,
    conv: ConvId,
    /// Nothing up to this time is stored again: the conversation was deleted, or a limit
    /// removed it.
    #[serde(default)]
    cleared_before: i64,
    /// The part of `cleared_before` that was the deletion of the conversation.
    #[serde(default)]
    deleted_before: i64,
    /// The synced copy of the conversation that was taken over ([`History::synced_at`]).
    #[serde(default)]
    synced_at: u64,
    segments: Vec<Info>,
}

/// One conversation's folder, opened.
struct Conv {
    codec: Codec,
    dir: PathBuf,
    meta: Meta,
    segments: Vec<Seg>,
    /// `meta` has to be written.
    changed: bool,
    /// Written beside sealed files that cannot be read now.
    beside: bool,
}

/// The account's history folder; `None` for a uid that is not a plain id.
pub fn path_for(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    super::plain(uid).then(|| data_dir.join(DIR_NAME).join(uid))
}

/// The bytes of everything under `dir`.
fn size_of(dir: &Path) -> u64 {
    fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => size_of(&e.path()),
                _ => e.metadata().map_or(0, |m| m.len()),
            })
            .sum()
    })
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The second copy; `None` when it is lost or damaged.
fn read_cleared(history: &Path) -> Option<Cleared> {
    serde_json::from_slice(&read_file(&history.join(CLEARED)).ok()?).ok()
}

/// The second copy made again from the `meta` files. A conversation whose own `meta` is gone as
/// well counts as cleared now: a deleted chat must not come back.
fn rebuild_cleared(history: &Path, codec: &Codec) -> io::Result<Cleared> {
    let mut cleared = Cleared::new();
    for entry in fs::read_dir(history)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let read = |codec: &Codec| {
            let bytes = codec.read_whole(&dir.join(codec.meta())).ok().flatten()?;
            serde_json::from_slice::<Meta>(&bytes).ok()
        };
        let marks = [Codec::default(), codec.clone()]
            .iter()
            .filter_map(read)
            .map(|meta| (meta.cleared_before, meta.deleted_before))
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)));
        let at = match marks {
            Some(at) => at,
            // Sealed and out of reach is not lost: nothing may be taken for deleted.
            None if codec::holds(&dir, true) => (0, 0),
            None => (crate::cache::now_ms(), 0),
        };
        if at != (0, 0) {
            cleared.insert(folder_name(&entry.path()), at);
        }
    }
    Ok(cleared)
}

impl Conv {
    /// Reads `meta` and whatever segments it does not describe.
    fn read(dir: PathBuf, conv: Option<&ConvId>, codec: &Codec) -> io::Result<Option<Self>> {
        let meta_path = dir.join(codec.meta());
        let mut meta_damaged = false;
        let meta = match codec.read_whole(&meta_path) {
            Ok(bytes) => {
                let meta: Option<Meta> =
                    bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok());
                let meta = meta.filter(|m| m.format == FORMAT);
                if meta.is_none() {
                    damaged(&meta_path);
                    meta_damaged = true;
                    store::set_aside(&meta_path);
                }
                meta
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut numbers: Vec<u64> = match fs::read_dir(&dir) {
            Ok(entries) => entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| codec.number(&e.file_name().into_string().ok()?))
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        numbers.sort_unstable();
        // Text an interrupted rewrite left, possibly of messages that are gone since.
        for name in store::temporary_files(&dir) {
            store::remove_path(&dir.join(name));
        }
        let mut changed = meta.is_none();
        let mut known = meta
            .as_ref()
            .map(|m| m.segments.clone())
            .unwrap_or_default();
        let mut owner = meta.as_ref().map(|m| m.conv.clone()).or(conv.cloned());
        let mut segments = Vec::with_capacity(numbers.len());
        for number in numbers {
            let path = dir.join(codec.segment(number));
            let len = fs::symlink_metadata(&path)?.len();
            let described = known
                .iter()
                .position(|i| i.number == number && i.len == len)
                .map(|at| known.swap_remove(at));
            if let Some(info) = described {
                segments.push(Seg::described(info));
            } else {
                // One that only grew needs no new `meta`: it is read again instead.
                changed |= !known.iter().any(|i| i.number == number);
                let (seg, conv) = Seg::scan(&path, number, codec)?;
                owner = owner.or(conv);
                segments.extend(seg);
            }
        }
        let Some(owner) = owner else {
            return Ok(None);
        };
        let lost = meta.is_none() && (meta_damaged || !segments.is_empty());
        let mut meta = meta.unwrap_or_else(|| Meta {
            format: FORMAT,
            conv: owner,
            cleared_before: 0,
            deleted_before: 0,
            synced_at: 0,
            segments: Vec::new(),
        });
        match dir.parent().and_then(read_cleared) {
            Some(cleared) => {
                if let Some(&(all, deleted)) = cleared.get(&folder_name(&dir)) {
                    meta.cleared_before = meta.cleared_before.max(all);
                    meta.deleted_before = meta.deleted_before.max(deleted);
                }
            }
            // Both copies are gone. In doubt, nothing older than what is here comes back.
            None if lost => {
                let oldest = segments.iter().map(|s| s.info.min_ts).min();
                meta.cleared_before =
                    oldest.map_or_else(crate::cache::now_ms, |ts| ts.saturating_sub(1));
            }
            None => {}
        }
        Ok(Some(Self {
            codec: codec.clone(),
            dir,
            meta,
            segments,
            changed,
            beside: false,
        }))
    }

    /// The ids removed or recalled.
    fn gone(&self) -> HashSet<MsgId> {
        self.segments
            .iter()
            .flat_map(|s| s.info.gone.iter().cloned())
            .collect()
    }

    fn path(&self, at: usize) -> PathBuf {
        self.dir
            .join(self.codec.segment(self.segments[at].info.number))
    }

    fn lines(&mut self, at: usize) -> io::Result<&mut Vec<Line>> {
        let path = self.path(at);
        self.segments[at].load(&path, &self.codec)
    }

    /// The segment and line of message `id`, newest segments first.
    fn find(&mut self, id: &MsgId) -> io::Result<Option<(usize, usize)>> {
        let key = id_key(id);
        for at in (0..self.segments.len()).rev() {
            if !self.segments[at].info.may_hold(key) {
                continue;
            }
            if let Some(line) = self.lines(at)?.iter().position(|l| l.id() == Some(id)) {
                return Ok(Some((at, line)));
            }
        }
        Ok(None)
    }

    /// Calls `f` with every message, one segment in memory at a time.
    fn visit(
        &mut self,
        now: i64,
        pause: Pause,
        f: &mut impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        self.visit_ttl(now, pause, &mut |conv, m, _, plain| f(conv, m, plain))
    }

    /// [`Self::visit`], with each message's disappearing time (0 = none).
    fn visit_ttl(
        &mut self,
        now: i64,
        pause: Pause,
        f: &mut impl FnMut(&ConvId, &IncomingMessage, i64, bool),
    ) -> io::Result<()> {
        for at in 0..self.segments.len() {
            if at > 0 {
                pause()?;
            }
            let conv = self.meta.conv.clone();
            let lines = match self.lines(at) {
                // Emptied by a write that had the files meanwhile.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                lines => lines?,
            };
            for line in lines.iter() {
                if let Line::M { m, ttl, plain } = line
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    f(&conv, m, *ttl, *plain);
                }
            }
            self.segments[at].unload();
        }
        Ok(())
    }

    fn append(&mut self, line: Line) -> io::Result<()> {
        if self.segments.last().is_none_or(Seg::full) {
            let number = self
                .segments
                .last()
                .map_or(1, |s| s.info.number.saturating_add(1));
            self.segments.push(Seg::new(number, &self.meta.conv));
            self.changed = true;
        }
        // Read first: a new line beside an unread segment would stand for all of it.
        if let Some(at) = self.segments.len().checked_sub(1) {
            self.lines(at)?;
            self.segments[at].push(line);
        }
        Ok(())
    }

    fn set(&mut self, at: usize, line: usize, new: Line) -> io::Result<()> {
        self.lines(at)?[line] = new;
        self.segments[at].rewrite();
        self.changed = true;
        Ok(())
    }

    fn apply(&mut self, op: &HistoryOp) -> io::Result<()> {
        match op {
            HistoryOp::Put {
                message,
                ttl,
                plain,
                ..
            } => self.put(message, *ttl, *plain),
            HistoryOp::React {
                msg,
                user,
                icon,
                action,
                ..
            } => {
                let Some((at, line)) = self.find(msg)? else {
                    return Ok(());
                };
                let Line::M { m, ttl, plain } = &self.lines(at)?[line] else {
                    return Ok(());
                };
                let (mut m, ttl, plain) = (m.clone(), *ttl, *plain);
                if m.body == MessageBody::Recalled
                    || action
                        .as_ref()
                        .is_some_and(|a| !m.reactions.note_applied(a))
                {
                    return Ok(());
                }
                match icon {
                    Some(icon) => m.reactions.add(icon, user, 1),
                    None => {
                        m.reactions.remove_user(user);
                    }
                }
                self.set(at, line, Line::M { m, ttl, plain })
            }
            HistoryOp::Recall { msg, .. } => {
                let Some((at, line)) = self.find(msg)? else {
                    self.append(Line::G(msg.clone()))?;
                    return Ok(());
                };
                let Line::M { m, ttl, plain } = &self.lines(at)?[line] else {
                    return Ok(());
                };
                if m.body == MessageBody::Recalled {
                    return Ok(());
                }
                let (mut m, ttl, plain) = (m.clone(), *ttl, *plain);
                m.body = MessageBody::Recalled;
                m.reactions = Reactions::default();
                self.set(at, line, Line::M { m, ttl, plain })
            }
            HistoryOp::Delete { msg, .. } => {
                let Some((at, line)) = self.find(msg)? else {
                    self.append(Line::G(msg.clone()))?;
                    return Ok(());
                };
                match self.lines(at)?[line] {
                    Line::M { .. } => self.set(at, line, Line::G(msg.clone())),
                    _ => Ok(()),
                }
            }
            HistoryOp::LiveEnd { end, .. } => {
                let Some((at, line)) = self.find(end.target())? else {
                    return Ok(());
                };
                let Line::M { m, ttl, plain } = &self.lines(at)?[line] else {
                    return Ok(());
                };
                let (mut m, ttl, plain) = (m.clone(), *ttl, *plain);
                if !end.apply(&m.sender, &mut m.body) {
                    return Ok(());
                }
                self.set(at, line, Line::M { m, ttl, plain })
            }
            HistoryOp::DropChat { up_to, .. } => {
                let up_to = up_to.millis();
                self.meta.cleared_before = self.meta.cleared_before.max(up_to);
                self.meta.deleted_before = self.meta.deleted_before.max(up_to);
                self.changed = true;
                self.retain(|line| !matches!(line, Line::M { m, .. } if m.ts.millis() <= up_to))
            }
        }
    }

    fn put(&mut self, new: &IncomingMessage, ttl: i64, plain: bool) -> io::Result<()> {
        let line = |m: IncomingMessage, plain: bool| Line::M { m, ttl, plain };
        let Some((at, i)) = self.find(&new.server_id)? else {
            if self.meta.cleared_before != 0 && new.ts.millis() <= self.meta.cleared_before {
                return Ok(());
            }
            return self.append(line(new.clone(), plain));
        };
        match &self.lines(at)?[i] {
            Line::M {
                m: old,
                ttl: had,
                plain: marked,
            } => {
                // The mark is never taken back.
                let plain = plain || *marked;
                let marked = *marked;
                // A recall is final.
                if old.body == MessageBody::Recalled {
                    return Ok(());
                }
                let mut merged = new.clone();
                // Over is over: a copy from before the end does not start it again.
                if ended(&old.body) && !ended(&merged.body) {
                    merged.body = old.body.clone();
                }
                // A copy from elsewhere (the phone, the cloud) may come without them.
                if merged.reactions.is_empty() {
                    merged.reactions = old.reactions.clone();
                }
                merged.local_id = merged.local_id.or(old.local_id);
                // An imported backup has the words only.
                if matches!(new.body, MessageBody::Text(_))
                    && !matches!(old.body, MessageBody::Text(_) | MessageBody::Notice(_))
                {
                    merged.body = old.body.clone();
                }
                if merged == *old && *had == ttl && marked == plain {
                    return Ok(());
                }
                self.set(at, i, line(merged, plain))
            }
            // It was recalled before it arrived; anything else that is gone stays gone.
            _ if new.body == MessageBody::Recalled => self.set(at, i, line(new.clone(), plain)),
            _ => Ok(()),
        }
    }

    /// Removes the lines `keep` refuses, from every segment.
    fn retain(&mut self, mut keep: impl FnMut(&Line) -> bool) -> io::Result<()> {
        for at in 0..self.segments.len() {
            let lines = self.lines(at)?;
            let before = lines.len();
            lines.retain(|l| matches!(l, Line::C(_)) || keep(l));
            if lines.len() != before {
                self.segments[at].rewrite();
                self.changed = true;
            }
        }
        Ok(())
    }

    /// Writes what changed. The data is on the disk when this returns.
    fn write(&mut self) -> io::Result<()> {
        private_dir(&self.dir)?;
        let mut renamed = false;
        let mut at = 0;
        while at < self.segments.len() {
            let path = self.path(at);
            if self.segments[at].empty() {
                step()?;
                index::drop_signature(&path);
                remove_path(&path);
                self.segments.remove(at);
                self.changed = true;
                renamed = true;
                continue;
            }
            renamed |= self.segments[at].write(&path, &self.codec)?;
            at += 1;
        }
        if self.changed {
            self.keep_cleared()?;
            self.meta.segments = self.segments.iter().map(|s| s.info.clone()).collect();
            let bytes = serde_json::to_vec(&self.meta).map_err(io::Error::other)?;
            step()?;
            self.codec.write(&self.dir.join(self.codec.meta()), bytes)?;
            self.changed = false;
            renamed = true;
        }
        if renamed {
            step()?;
            sync_dir(&self.dir)?;
        }
        Ok(())
    }

    /// Writes what was cleared to the second copy, before `meta`.
    fn keep_cleared(&self) -> io::Result<()> {
        let at = (self.meta.cleared_before, self.meta.deleted_before);
        let Some(history) = self.dir.parent() else {
            return Ok(());
        };
        let (mut cleared, mut write) = match read_cleared(history) {
            Some(cleared) => (cleared, false),
            None => (rebuild_cleared(history, &self.codec)?, true),
        };
        if at != (0, 0) {
            write |= cleared.insert(folder_name(&self.dir), at) != Some(at);
        }
        if write {
            step()?;
            let bytes = serde_json::to_vec(&cleared).map_err(io::Error::other)?;
            write_file(&history.join(CLEARED), &bytes)?;
            sync_dir(history)?;
        }
        Ok(())
    }

    /// Copies set aside as damaged may hold what has just been removed.
    fn forget_copies(&self) {
        forget_copies(&self.dir);
    }
}

fn forget_copies(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if zalo_client::seal::ASIDE_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
        {
            remove_path(&entry.path());
        }
    }
}

impl History {
    /// `None` for a uid that is not a plain id.
    pub fn open(data_dir: &Path, uid: &str) -> Option<Self> {
        Some(Self {
            dir: path_for(data_dir, uid)?,
            codec: Codec(zalo_client::at_rest::key(data_dir, uid)),
        })
    }

    pub fn exists(&self) -> bool {
        store::is_real_dir(&self.dir)
    }

    /// Whether what was loaded before the history existed has all been written.
    pub fn seeded(&self) -> bool {
        fs::symlink_metadata(self.dir.join(SEEDED)).is_ok()
    }

    pub fn set_seeded(&self) -> io::Result<()> {
        self.salt()?;
        write_file(&self.dir.join(SEEDED), b"")?;
        sync_dir(&self.dir)
    }

    /// Excludes another process from writing. Held until the file is dropped; never taken twice.
    fn lock(&self) -> io::Result<(fs::File, lock_order::Held)> {
        private_dir(&self.dir)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.dir.join(LOCK))?;
        let order = lock_order::enter(Rank::HistoryFile);
        match file.lock() {
            Err(e) if e.kind() != io::ErrorKind::Unsupported => Err(e),
            _ => Ok((file, order)),
        }
    }

    /// Whether something in it could not be read since this last asked.
    pub fn take_damaged(&self) -> bool {
        DAMAGED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.dir)
    }

    /// The bytes of the segments that hold messages: zero once everything was removed.
    pub(crate) fn messages_size(&self) -> u64 {
        let mut bytes = 0;
        let done = self.each_conv(true, &mut no_pause, |open, _| {
            let held = open.segments.iter().filter(|s| s.info.messages > 0);
            bytes += held.map(|s| s.info.len).sum::<u64>();
            Ok(())
        });
        if !matches!(done, Ok(Unread(0))) {
            // In doubt there is something to delete.
            return self.size();
        }
        bytes
    }

    /// The bytes on the disk.
    pub fn size(&self) -> u64 {
        size_of(&self.dir)
    }

    fn salt(&self) -> io::Result<String> {
        let path = self.dir.join(SALT);
        match read_file(&path) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if let Some(parent) = self.dir.parent() {
                    private_dir(parent)?;
                }
                private_dir(&self.dir)?;
                let salt = store::new_salt();
                // Before the salt: a history that has one has had this file.
                write_file(&self.dir.join(CLEARED), b"{}")?;
                write_file(&path, salt.as_bytes())?;
                sync_dir(&self.dir)?;
                if let Some(parent) = self.dir.parent() {
                    sync_dir(parent)?;
                    parent.parent().map_or(Ok(()), sync_dir)?;
                }
                Ok(salt)
            }
            Err(e) => Err(e),
        }
    }

    fn folder(&self, salt: &str, conv: &ConvId) -> PathBuf {
        // The name a chat cache file has, without its extension.
        let name = store::chat_name(salt, conv);
        self.dir
            .join(name.split_once('.').map_or(name.as_str(), |n| n.0))
    }

    /// Whether `dir` holds a sealed history that cannot be opened now: no key, or another.
    /// Without its `meta` a sealed one is a change that was not finished, and the plain files
    /// have all of it.
    fn unreadable(&self, dir: &Path) -> bool {
        let meta = dir.join(codec::SEALED_META);
        if !meta.exists() {
            return false;
        }
        self.codec.0.is_none()
            || Codec::read(&self.codec, &meta)
                .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
    }

    /// Whether messages of `conv` are stored that cannot be read now.
    pub(crate) fn conv_unreadable(&self, conv: &ConvId) -> io::Result<bool> {
        if !self.exists() {
            return Ok(false);
        }
        Ok(self.unreadable(&self.folder(&self.salt()?, conv)))
    }

    /// Removes the sealed files that cannot be opened and were last written by `up_to` (ms):
    /// deleting needs no key. What they held is not stored again.
    pub(crate) fn remove_unread(&self, up_to: i64) -> io::Result<()> {
        let until = std::time::UNIX_EPOCH
            + std::time::Duration::from_millis(u64::try_from(up_to).unwrap_or(0));
        let _lock = self.lock()?;
        for entry in fs::read_dir(&self.dir)? {
            let dir = entry?.path();
            if !dir.is_dir() || !self.unreadable(&dir) {
                continue;
            }
            // Said first: a crash between leaves files that are removed the next time.
            let mut cleared = read_cleared(&self.dir).unwrap_or_default();
            let marks = cleared.entry(folder_name(&dir)).or_default();
            *marks = (marks.0.max(up_to), marks.1.max(up_to));
            let bytes = serde_json::to_vec(&cleared).map_err(io::Error::other)?;
            write_file(&self.dir.join(CLEARED), &bytes)?;
            for file in fs::read_dir(&dir)? {
                let path = file?.path();
                let sealed = path.file_name().is_some_and(|n| n == codec::SEALED_META)
                    || path.extension().is_some_and(|x| x == "sseg" || x == "sidx");
                if sealed && fs::symlink_metadata(&path)?.modified()? <= until {
                    fs::remove_file(&path)?;
                }
            }
            sync_dir(&dir)?;
        }
        Ok(())
    }

    /// Whether `dir` holds plain files that belong in sealed ones.
    fn has_plain(&self, dir: &Path) -> bool {
        self.codec.0.is_some() && codec::holds(dir, false)
    }

    /// The conversation in `dir`, after plain files found beside a key were taken into the sealed
    /// ones. The caller holds the lock when there are any. When that cannot be done now (a full
    /// disk), the plain files stay and are read, or the sealed ones where both are there.
    fn open_absorbed(&self, dir: PathBuf, conv: Option<&ConvId>) -> io::Result<Option<Conv>> {
        // Never over what cannot be read: what is new goes to plain files beside it.
        if self.unreadable(&dir) {
            let open = Conv::read(dir, conv, &Codec::default())?;
            return Ok(open.map(|mut open| {
                open.beside = true;
                open
            }));
        }
        if self.has_plain(&dir)
            && let Err(e) = self.absorb(&dir)
        {
            log::warn!("cannot encrypt a stored chat yet: {}", e.kind());
            // Without their `meta` the sealed files are a change that was not finished: the
            // plain ones are all there.
            if !dir.join(codec::SEALED_META).exists() {
                return Conv::read(dir, conv, &Codec::default());
            }
        }
        let late = read_late(&dir);
        let Some(mut open) = Conv::read(dir, conv, &self.codec)? else {
            return Ok(None);
        };
        // What was recalled or reacted to while the message could not be read.
        if let Some(late) = late
            && let Some(conv) = conv
        {
            for op in late {
                open.apply(&op.into_op(conv))?;
            }
            open.write()?;
            fs::remove_file(open.dir.join(LATE))?;
        }
        Ok(Some(open))
    }

    fn absorb(&self, dir: &Path) -> io::Result<()> {
        while self.absorb_step(dir)? {}
        Ok(())
    }

    /// The change of a conversation that has nothing sealed of its own: every segment is
    /// sealed as it is and read back, `meta.s` is written last, and only then the plain files
    /// go. Until `meta.s` is there the plain ones are whole and are what is read. Whether it
    /// was that case.
    fn seal_whole(&self, dir: &Path, plain: &mut Conv) -> io::Result<bool> {
        if dir.join(codec::SEALED_META).exists() {
            return Ok(false);
        }
        let mut pairs = Vec::with_capacity(plain.segments.len());
        for at in 0..plain.segments.len() {
            let from = plain.path(at);
            let number = plain.segments[at].info.number;
            let to = dir.join(self.codec.segment(number));
            let bytes = store::read_file(&from)?;
            match self.codec.read_whole(&to) {
                Ok(Some(had)) if had == bytes => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                // Something else is there, or it cannot be read: line by line instead.
                _ => return Ok(false),
            }
            pairs.push((from, to, number, bytes));
        }
        let mut segments = Vec::with_capacity(pairs.len());
        for ((_, to, number, bytes), seg) in pairs.iter().zip(&plain.segments) {
            step()?;
            let len = self.codec.write(to, bytes.clone())?;
            if self.codec.read_whole(to)?.as_ref() != Some(bytes) {
                return Err(io::Error::other("the sealed copy differs"));
            }
            debug_assert_eq!(seg.info.number, *number);
            segments.push(Seg::described(Info {
                len,
                ..seg.info.clone()
            }));
        }
        let mut sealed = Conv {
            codec: self.codec.clone(),
            dir: dir.to_path_buf(),
            meta: plain.meta.clone(),
            segments,
            changed: true,
            beside: false,
        };
        sync_dir(dir)?;
        step()?;
        sealed.write()?;
        step()?;
        for (from, ..) in &pairs {
            index::drop_signature(from);
            remove_path(from);
        }
        plain.forget_copies();
        remove_path(&dir.join(codec::META));
        sync_dir(dir)?;
        Ok(true)
    }

    /// Takes one plain segment of the conversation in `dir` into the sealed files, checks that it
    /// is there, and only then removes it; after the last one the plain `meta`. Whether more is
    /// left. Interrupted anywhere, it goes on where it was. The caller holds the lock.
    ///
    /// What the plain files say counts as newer: they are what was written without the key, or
    /// by a version of zalor that does not know it.
    fn absorb_step(&self, dir: &Path) -> io::Result<bool> {
        let plain_codec = Codec::default();
        let marked = dir.join(codec::META).exists();
        let Some(mut plain) = Conv::read(dir.to_path_buf(), None, &plain_codec)? else {
            // No conversation in it: what is left holds no message.
            remove_path(&dir.join(codec::META));
            return Ok(false);
        };
        if self.seal_whole(dir, &mut plain)? {
            return Ok(false);
        }
        let conv = plain.meta.conv.clone();
        let Some(mut sealed) = Conv::read(dir.to_path_buf(), Some(&conv), &self.codec)? else {
            return Ok(false);
        };
        // Without a `meta` of their own the marks are guesses.
        if marked {
            let up_to = plain.meta.cleared_before;
            // Not only when the mark rose: reading the sealed files took it over already,
            // from the copy both share.
            if up_to > 0 {
                sealed.meta.cleared_before = sealed.meta.cleared_before.max(up_to);
                sealed
                    .retain(|line| !matches!(line, Line::M { m, .. } if m.ts.millis() <= up_to))?;
            }
            sealed.meta.deleted_before = sealed.meta.deleted_before.max(plain.meta.deleted_before);
            sealed.meta.synced_at = sealed.meta.synced_at.max(plain.meta.synced_at);
        }
        sealed.changed = true;
        let lines = if plain.segments.is_empty() {
            Vec::new()
        } else {
            std::mem::take(plain.lines(0)?)
        };
        for line in &lines {
            match line {
                Line::M { m, ttl, plain } => sealed.put(m, *ttl, *plain)?,
                Line::G(msg) => sealed.apply(&HistoryOp::Delete {
                    conv: conv.clone(),
                    msg: msg.clone(),
                })?,
                Line::C(_) => {}
            }
        }
        sealed.write()?;
        step()?;
        let Some(mut check) = Conv::read(dir.to_path_buf(), Some(&conv), &self.codec)? else {
            return Err(io::Error::other("the sealed copy is missing"));
        };
        for line in &lines {
            let Some(id) = line.id() else {
                continue;
            };
            let cleared = matches!(
                line,
                Line::M { m, .. } if m.ts.millis() <= check.meta.cleared_before
            );
            if !cleared && check.find(id)?.is_none() {
                return Err(io::Error::other("the sealed copy lacks a message"));
            }
        }
        if !plain.segments.is_empty() {
            let path = plain.path(0);
            index::drop_signature(&path);
            remove_path(&path);
        }
        step()?;
        let more = plain.segments.len() > 1;
        if !more {
            plain.forget_copies();
            remove_path(&dir.join(codec::META));
        }
        sync_dir(dir)?;
        Ok(more)
    }

    /// Takes every plain file into the sealed ones, a segment at a time, letting others in
    /// between. Does nothing without a key.
    pub(crate) fn encrypt_all(&self, pause: Pause) -> io::Result<()> {
        if self.codec.0.is_none() || !self.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let dir = entry.path();
            while self.has_plain(&dir) {
                pause()?;
                let _lock = self.lock()?;
                if !self.has_plain(&dir) || !self.absorb_step(&dir)? {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The conversation's folder, if it has one.
    fn conv(&self, conv: &ConvId) -> io::Result<Option<Conv>> {
        if !self.exists() {
            return Ok(None);
        }
        let dir = self.folder(&self.salt()?, conv);
        if !store::is_real_dir(&dir) {
            return Ok(None);
        }
        if self.unreadable(&dir) || self.has_plain(&dir) || dir.join(LATE).exists() {
            let _lock = self.lock()?;
            return self.open_absorbed(dir, Some(conv));
        }
        Conv::read(dir, Some(conv), &self.codec)
    }

    /// [`Self::conv`] for whoever holds the lock already.
    fn conv_held(&self, conv: &ConvId) -> io::Result<Option<Conv>> {
        if !self.exists() {
            return Ok(None);
        }
        let dir = self.folder(&self.salt()?, conv);
        if !store::is_real_dir(&dir) {
            return Ok(None);
        }
        self.open_absorbed(dir, Some(conv))
    }

    /// Calls `f` with every conversation, pausing between two. `locked` for an `f` that writes.
    fn each_conv(
        &self,
        locked: bool,
        pause: Pause,
        mut f: impl FnMut(Conv, Pause) -> io::Result<()>,
    ) -> io::Result<Unread> {
        let mut unread = 0;
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Unread(0)),
            Err(e) => return Err(e),
        };
        let mut dirs = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path());
            }
        }
        for (n, dir) in dirs.into_iter().enumerate() {
            if n > 0 {
                pause()?;
            }
            // Released before the next pause: whoever is let in may want it.
            let unreadable = self.unreadable(&dir);
            unread += usize::from(unreadable);
            let plain = unreadable || self.has_plain(&dir);
            let _lock = (locked || plain).then(|| self.lock()).transpose()?;
            if let Some(conv) = self.open_absorbed(dir, None)? {
                f(conv, pause)?;
            }
        }
        Ok(Unread(unread))
    }

    /// Applies `ops` in order. What they add or change is on the disk when this returns `Ok`;
    /// applying them again changes nothing. Returns about how many bytes were added.
    pub fn apply(&self, ops: &[HistoryOp]) -> io::Result<u64> {
        self.apply_pausing(ops, &mut no_pause)
    }

    /// [`Self::apply`], letting others in between two conversations.
    pub(crate) fn apply_pausing(&self, ops: &[HistoryOp], pause: Pause) -> io::Result<u64> {
        if ops.is_empty() {
            return Ok(0);
        }
        let unsynced = || UNSYNCED.lock().unwrap_or_else(PoisonError::into_inner);
        let again = unsynced().contains(&self.dir);
        let written = self.write_ops(ops, again, pause);
        match &written {
            Ok(_) => unsynced().remove(&self.dir),
            Err(_) => unsynced().insert(self.dir.clone()),
        };
        written
    }

    /// [`Self::apply`]; `again` after a failure, when every name touched is synced anew.
    fn write_ops(&self, ops: &[HistoryOp], again: bool, pause: Pause) -> io::Result<u64> {
        let salt = {
            let _lock = self.lock()?;
            self.salt()?
        };
        // By conversation, each in its own order.
        let mut order: Vec<&ConvId> = Vec::new();
        let mut by_conv: HashMap<&ConvId, Vec<&HistoryOp>> = HashMap::default();
        for op in ops {
            let conv = conv_of(op);
            by_conv
                .entry(conv)
                .or_insert_with(|| {
                    order.push(conv);
                    Vec::new()
                })
                .push(op);
        }
        let mut added = 0;
        let mut new_folder = false;
        for (n, group) in order.chunks(written_together()).enumerate() {
            if n > 0 {
                pause()?;
            }
            let _lock = self.lock()?;
            let mut touched = Vec::with_capacity(group.len());
            for conv in group {
                let dir = self.folder(&salt, conv);
                new_folder |= !store::is_real_dir(&dir);
                let Some(mut open) = self.open_absorbed(dir, Some(conv))? else {
                    continue;
                };
                let mut removes = false;
                let mut late = Vec::new();
                for op in &by_conv[conv] {
                    match Late::of(op) {
                        // Of a message that may be in the sealed files: taken in later.
                        Some((msg, kept)) if open.beside && open.find(msg)?.is_none() => {
                            late.push(kept);
                        }
                        _ => open.apply(op)?,
                    }
                    removes |= match op {
                        HistoryOp::Put { message, .. } => message.body == MessageBody::Recalled,
                        HistoryOp::React { .. } | HistoryOp::LiveEnd { .. } => false,
                        _ => true,
                    };
                }
                if !late.is_empty() {
                    keep_late(&open.dir, late)?;
                }
                added += open.segments.iter().map(Seg::unwritten).sum::<u64>();
                touched.push((open, removes));
            }
            write_together(&mut touched, again)?;
            for (open, removes) in &mut touched {
                if *removes {
                    open.forget_copies();
                }
            }
        }
        if new_folder || again {
            step()?;
            sync_dir(&self.dir)?;
        }
        if again && let Some(parent) = self.dir.parent() {
            sync_dir(parent)?;
        }
        Ok(added)
    }

    /// Up to `limit` messages older than `before` (the newest when `None`).
    pub fn page(
        &self,
        conv: &ConvId,
        before: Option<&MsgId>,
        limit: usize,
        now: i64,
    ) -> io::Result<Page> {
        let empty = Page {
            messages: Vec::new(),
            has_older: false,
            unencrypted: Vec::new(),
            ttls: Vec::new(),
        };
        let Some(mut open) = self.conv(conv)? else {
            return Ok(empty);
        };
        // The time of the cursor, when it is stored; else ids alone say what is older.
        let cursor = match before {
            Some(id) => {
                let ts = match open.find(id)? {
                    Some((at, line)) => match &open.lines(at)?[line] {
                        Line::M { m, .. } => Some(m.ts.millis()),
                        _ => None,
                    },
                    None => None,
                };
                Some((ts.unwrap_or(i64::MAX), id))
            }
            None => None,
        };
        let older = |m: &IncomingMessage| {
            cursor.is_none_or(|(ts, id)| {
                let below = id_key(&m.server_id) < id_key(id);
                if ts == i64::MAX {
                    below
                } else {
                    m.ts.millis() < ts || (m.ts.millis() == ts && below)
                }
            })
        };
        let mut segments: Vec<usize> = (0..open.segments.len()).collect();
        segments.sort_by_key(|&at| std::cmp::Reverse(open.segments[at].info.max_ts));
        let mut found: Vec<IncomingMessage> = Vec::new();
        let mut marked: HashSet<MsgId> = HashSet::new();
        let mut timed: HashMap<MsgId, i64> = HashMap::new();
        let newest_first = |a: &IncomingMessage, b: &IncomingMessage| {
            (b.ts, id_key(&b.server_id)).cmp(&(a.ts, id_key(&a.server_id)))
        };
        for at in segments {
            let info = &open.segments[at].info;
            if cursor.is_some_and(|(ts, _)| info.min_ts > ts) {
                continue;
            }
            if found.len() > limit {
                found.sort_by(newest_first);
                if info.max_ts < found[limit].ts.millis() {
                    break;
                }
            }
            for line in open.lines(at)?.iter() {
                if let Line::M { m, ttl, plain } = line
                    && older(m)
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    if *plain {
                        marked.insert(m.server_id.clone());
                    }
                    if *ttl > 0 {
                        timed.insert(m.server_id.clone(), *ttl);
                    }
                    found.push(m.clone());
                }
            }
        }
        found.sort_by(newest_first);
        let has_older = found.len() > limit;
        found.truncate(limit);
        found.reverse();
        let unencrypted = found
            .iter()
            .map(|m| &m.server_id)
            .filter(|id| marked.contains(id))
            .cloned()
            .collect();
        let ttls = found
            .iter()
            .filter_map(|m| Some((m.server_id.clone(), *timed.get(&m.server_id)?)))
            .collect();
        Ok(Page {
            messages: found,
            has_older,
            unencrypted,
            ttls,
        })
    }

    /// Everything from `context` messages before `msg` up to `before`; `None` when `msg` is not
    /// stored.
    pub fn until(
        &self,
        conv: &ConvId,
        msg: &MsgId,
        before: Option<&MsgId>,
        context: usize,
        now: i64,
    ) -> io::Result<Option<Page>> {
        let Some(mut open) = self.conv(conv)? else {
            return Ok(None);
        };
        let ts_of = |open: &mut Conv, id: &MsgId| -> io::Result<Option<i64>> {
            Ok(match open.find(id)? {
                Some((at, line)) => match &open.lines(at)?[line] {
                    Line::M { m, .. } => Some(m.ts.millis()),
                    _ => None,
                },
                None => None,
            })
        };
        let Some(from) = ts_of(&mut open, msg)? else {
            return Ok(None);
        };
        let to = match before {
            Some(id) => ts_of(&mut open, id)?.unwrap_or(i64::MAX),
            None => i64::MAX,
        };
        let mut page = self.page(conv, Some(msg), context, now)?;
        for at in 0..open.segments.len() {
            let info = &open.segments[at].info;
            if info.max_ts < from || info.min_ts > to {
                continue;
            }
            for line in open.lines(at)?.iter() {
                if let Line::M { m, ttl, plain } = line
                    && (from..=to).contains(&m.ts.millis())
                    && !(m.ts.millis() == from && id_key(&m.server_id) < id_key(msg))
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    if *plain {
                        page.unencrypted.push(m.server_id.clone());
                    }
                    if *ttl > 0 {
                        page.ttls.push((m.server_id.clone(), *ttl));
                    }
                    page.messages.push(m.clone());
                }
            }
        }
        page.messages
            .sort_by(|a, b| (a.ts, id_key(&a.server_id)).cmp(&(b.ts, id_key(&b.server_id))));
        Ok(Some(page))
    }

    /// Calls `f` with every stored message.
    pub fn scan(
        &self,
        now: i64,
        f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<Unread> {
        self.scan_pausing(now, &mut no_pause, f)
    }

    /// [`Self::scan`], letting others in between two segments.
    pub(crate) fn scan_pausing(
        &self,
        now: i64,
        pause: Pause,
        mut f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<Unread> {
        self.each_conv(false, pause, |mut open, pause| {
            open.visit(now, pause, &mut f)
        })
    }

    /// Every stored message with its disappearing time.
    pub(crate) fn scan_ttl_pausing(
        &self,
        now: i64,
        pause: Pause,
        mut f: impl FnMut(&ConvId, &IncomingMessage, i64),
    ) -> io::Result<Unread> {
        self.each_conv(false, pause, |mut open, pause| {
            open.visit_ttl(now, pause, &mut |conv, m, ttl, _| f(conv, m, ttl))
        })
    }

    /// [`Self::scan_conv`], letting others in between two segments.
    #[cfg(test)]
    pub(crate) fn scan_conv_pausing(
        &self,
        conv: &ConvId,
        now: i64,
        pause: Pause,
        mut f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        match self.conv(conv)? {
            Some(mut open) => open.visit(now, pause, &mut f),
            None => Ok(()),
        }
    }

    /// The conversations that have messages stored.
    pub fn convs(&self) -> io::Result<(Vec<ConvId>, Unread)> {
        let mut found = Vec::new();
        let unread = self.each_conv(false, &mut no_pause, |open, _| {
            if open.segments.iter().any(|s| s.info.lines > 0) {
                found.push(open.meta.conv);
            }
            Ok(())
        })?;
        Ok((found, unread))
    }

    /// Calls `f` with every stored message of `conv`.
    pub fn scan_conv(
        &self,
        conv: &ConvId,
        now: i64,
        mut f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        match self.conv(conv)? {
            Some(mut open) => open.visit(now, &mut no_pause, &mut f),
            None => Ok(()),
        }
    }

    /// The first message of `conv` sent at or after `since`, else its newest one.
    pub fn first_since(&self, conv: &ConvId, since: i64, now: i64) -> io::Result<Option<MsgId>> {
        let Some(mut open) = self.conv(conv)? else {
            return Ok(None);
        };
        let mut first: Option<(i64, MsgId)> = None;
        let mut newest: Option<(i64, MsgId)> = None;
        let key = |(ts, id): &(i64, MsgId)| (*ts, id.as_str().len(), id.as_str().to_owned());
        // Lines are in the order they arrived, so every segment that can matter is read.
        let top = open.segments.iter().map(|s| s.info.max_ts).max();
        for at in 0..open.segments.len() {
            let max_ts = open.segments[at].info.max_ts;
            if max_ts < since && Some(max_ts) != top {
                continue;
            }
            for line in open.lines(at)?.iter() {
                if let Line::M { m, ttl, .. } = line
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    let found = (m.ts.millis(), m.server_id.clone());
                    if found.0 >= since && first.as_ref().is_none_or(|b| key(&found) < key(b)) {
                        first = Some(found.clone());
                    }
                    if newest.as_ref().is_none_or(|b| key(&found) > key(b)) {
                        newest = Some(found);
                    }
                }
            }
            open.segments[at].unload();
        }
        Ok(first.or(newest).map(|(_, id)| id))
    }

    /// The messages of `conv` that were removed or recalled, and the time up to which all were
    /// removed: a copy kept elsewhere must not show them.
    pub fn removed(&self, conv: &ConvId) -> io::Result<(HashSet<MsgId>, i64)> {
        if let Some(open) = self.conv(conv)? {
            return Ok((open.gone(), open.meta.cleared_before));
        }
        Ok((HashSet::new(), self.cleared_copy(conv)?.0))
    }

    /// What the second copy says of a conversation that has no folder.
    fn cleared_copy(&self, conv: &ConvId) -> io::Result<(i64, i64)> {
        if !self.exists() {
            return Ok((0, 0));
        }
        let name = folder_name(&self.folder(&self.salt()?, conv));
        Ok(read_cleared(&self.dir)
            .and_then(|c| c.get(&name).copied())
            .unwrap_or_default())
    }

    /// What copies of `conv` kept elsewhere must lose.
    pub fn removal(&self, conv: &ConvId) -> io::Result<Removal> {
        let (ids, deleted_before) = match self.conv(conv)? {
            Some(open) => (open.gone(), open.meta.deleted_before),
            None => (HashSet::new(), self.cleared_copy(conv)?.1),
        };
        Ok(Removal {
            conv: conv.clone(),
            ids,
            deleted_before,
        })
    }

    /// The conversations something was removed from.
    pub(crate) fn removed_from(&self, pause: Pause) -> io::Result<Vec<ConvId>> {
        let mut found = Vec::new();
        let unread = self.each_conv(false, pause, |open, _| {
            if open.meta.deleted_before != 0
                || open.segments.iter().any(|s| !s.info.gone.is_empty())
            {
                found.push(open.meta.conv);
            }
            Ok(())
        })?;
        // Not all of them: whoever acts on this has to come back.
        if unread.0 > 0 {
            return Err(locked());
        }
        Ok(found)
    }

    /// The limits the history was kept with. An error when the record cannot be read.
    pub fn limits(&self) -> io::Result<Option<HistoryKeep>> {
        match read_file(&self.dir.join(LIMITS)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Records the limits the user chose.
    pub fn set_limits(&self, keep: HistoryKeep) -> io::Result<()> {
        let _lock = self.lock()?;
        let bytes = serde_json::to_vec(&keep).map_err(io::Error::other)?;
        write_file(&self.dir.join(LIMITS), &bytes)?;
        sync_dir(&self.dir)
    }

    /// Whether the limits of Settings, `set`, are the ones the history was kept with. A record
    /// that was never made is made when `set` removes nothing.
    pub fn agreed(&self, set: HistoryKeep) -> io::Result<Agreed> {
        Ok(match self.limits() {
            Ok(Some(kept)) if kept == set => Agreed::Yes,
            Ok(Some(kept)) => Agreed::Differs(kept),
            Ok(None) if set.keeps_everything() => {
                self.set_limits(set)?;
                Agreed::Yes
            }
            Ok(None) | Err(_) => Agreed::Unknown,
        })
    }

    /// The version of the synced copy of `conv` that was taken over (0 = none).
    pub fn synced_at(&self, conv: &ConvId) -> io::Result<u64> {
        Ok(self.conv(conv)?.map_or(0, |open| open.meta.synced_at))
    }

    pub fn set_synced_at(&self, conv: &ConvId, at: u64) -> io::Result<()> {
        if !self.exists() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let Some(mut open) = self.conv_held(conv)? else {
            return Ok(());
        };
        open.meta.synced_at = at;
        open.changed = true;
        open.write()
    }

    /// Removes every copy set aside as damaged: it may hold what has just been deleted.
    pub(crate) fn forget_damaged_copies(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                forget_copies(&entry.path());
            }
        }
    }

    /// Removes what has disappeared and what is over the limits, oldest first. What a limit
    /// removed is not stored again; ids removed before are still remembered.
    pub fn enforce(&self, limits: Limits, now: i64) -> io::Result<Unread> {
        self.enforce_pausing(limits, now, &mut no_pause)
    }

    /// [`Self::enforce`], letting others in between two conversations.
    pub(crate) fn enforce_pausing(
        &self,
        limits: Limits,
        now: i64,
        pause: Pause,
    ) -> io::Result<Unread> {
        if !self.exists() {
            return Ok(Unread(0));
        }
        let cutoff = if limits.max_age_ms > 0 {
            now.saturating_sub(limits.max_age_ms)
        } else {
            i64::MIN
        };
        // (newest time, bytes, segment file) of everything with messages.
        let mut all: Vec<(i64, u64, PathBuf)> = Vec::new();
        let mut total = 0;
        let unread = self.each_conv(true, pause, |mut open, _| {
            let due = open.segments.iter().any(|s| {
                (s.info.messages > 0 && s.info.min_ts < cutoff)
                    || s.info.expires.is_some_and(|at| at <= now)
            });
            if due {
                let mut aged = open.meta.cleared_before;
                open.retain(|line| {
                    let Line::M { m, ttl, .. } = line else {
                        return true;
                    };
                    let old = m.ts.millis() < cutoff;
                    if old {
                        aged = aged.max(m.ts.millis());
                    }
                    !old && !vanish::expired(*ttl, m.ts, now)
                })?;
                open.meta.cleared_before = aged;
                open.write()?;
                open.forget_copies();
            }
            // Not with files of the other kind in it: they are not this view's to remove.
            if open.segments.is_empty()
                && open.meta.cleared_before == 0
                && !codec::holds(&open.dir, open.codec.0.is_none())
            {
                remove_path(&open.dir);
                return Ok(());
            }
            for (at, seg) in open.segments.iter().enumerate() {
                total += seg.info.len;
                if seg.info.messages > 0 {
                    all.push((seg.info.max_ts, seg.info.len, open.path(at)));
                }
            }
            Ok(())
        })?;
        if limits.max_bytes == 0 || total <= limits.max_bytes {
            return Ok(unread);
        }
        all.sort();
        for (max_ts, len, path) in all {
            if total <= limits.max_bytes {
                break;
            }
            let Some(dir) = path.parent() else {
                continue;
            };
            pause()?;
            let _lock = self.lock()?;
            let Some(mut open) = Conv::read(dir.to_path_buf(), None, &self.codec)? else {
                continue;
            };
            let Some(at) = (0..open.segments.len()).find(|&at| open.path(at) == path) else {
                continue;
            };
            // So that a copy kept elsewhere does not put it back.
            open.meta.cleared_before = open.meta.cleared_before.max(max_ts);
            open.lines(at)?.retain(|l| !matches!(l, Line::M { .. }));
            open.segments[at].rewrite();
            open.changed = true;
            let number = open.segments[at].info.number;
            open.write()?;
            open.forget_copies();
            let left = open
                .segments
                .iter()
                .find(|s| s.info.number == number)
                .map_or(0, |s| s.info.len);
            total = total.saturating_sub(len.saturating_sub(left));
        }
        Ok(unread)
    }
}

/// How many conversations could not be read, for lack of their key. Whoever walks the history
/// says what it does about them.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unread(pub usize);

/// The error for what needed all of the history.
pub(crate) fn locked() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the message history is encrypted and cannot be read now",
    )
}

/// Whether `body` shows a live location that is over.
fn ended(body: &MessageBody) -> bool {
    matches!(body, MessageBody::Location(p) if p.live.as_ref().is_some_and(|l| l.ended_at.is_some()))
}

/// A recall or reaction for a message that could not be read when it came.
#[derive(Serialize, Deserialize)]
enum Late {
    Recall {
        msg: MsgId,
    },
    React {
        msg: MsgId,
        user: UserId,
        icon: Option<String>,
        action: Option<String>,
    },
}

/// Where a conversation keeps them, until its sealed files can be read.
const LATE: &str = "late.json";

impl Late {
    fn of(op: &HistoryOp) -> Option<(&MsgId, Self)> {
        match op {
            HistoryOp::Recall { msg, .. } => Some((msg, Self::Recall { msg: msg.clone() })),
            HistoryOp::React {
                msg,
                user,
                icon,
                action,
                ..
            } => Some((
                msg,
                Self::React {
                    msg: msg.clone(),
                    user: user.clone(),
                    icon: icon.clone(),
                    action: action.clone(),
                },
            )),
            _ => None,
        }
    }

    fn into_op(self, conv: &ConvId) -> HistoryOp {
        let conv = conv.clone();
        match self {
            Self::Recall { msg } => HistoryOp::Recall { conv, msg },
            Self::React {
                msg,
                user,
                icon,
                action,
            } => HistoryOp::React {
                conv,
                msg,
                user,
                icon,
                action,
            },
        }
    }
}

fn read_late(dir: &Path) -> Option<Vec<Late>> {
    serde_json::from_slice(&read_file(&dir.join(LATE)).ok()?).ok()
}

fn keep_late(dir: &Path, more: Vec<Late>) -> io::Result<()> {
    let mut all = read_late(dir).unwrap_or_default();
    all.extend(more);
    private_dir(dir)?;
    write_file(&dir.join(LATE), &serde_json::to_vec(&all)?)
}

fn conv_of(op: &HistoryOp) -> &ConvId {
    match op {
        HistoryOp::Put { conv, .. }
        | HistoryOp::React { conv, .. }
        | HistoryOp::Recall { conv, .. }
        | HistoryOp::Delete { conv, .. }
        | HistoryOp::DropChat { conv, .. }
        | HistoryOp::LiveEnd { conv, .. } => conv,
    }
}

/// The write steps left until one fails, to test an interruption at each.
#[cfg(test)]
pub(super) mod fault {
    use std::cell::Cell;
    use std::io;

    thread_local!(static LEFT: Cell<Option<u32>> = const { Cell::new(None) });

    pub fn after(steps: Option<u32>) {
        LEFT.set(steps);
    }

    pub fn armed() -> bool {
        LEFT.get().is_some()
    }

    pub fn step() -> io::Result<()> {
        match LEFT.get() {
            Some(0) => Err(io::Error::from(io::ErrorKind::StorageFull)),
            left => {
                LEFT.set(left.map(|n| n - 1));
                Ok(())
            }
        }
    }
}
