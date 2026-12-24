//! The message history on this device (docs/history.md): every message the model has seen, and
//! every later change to it, in append-only segment files per conversation.
//!
//! ```text
//! <data dir>/messages/<uid>/salt
//! <data dir>/messages/<uid>/<hash>/meta            what the segments hold (rebuilt if stale)
//! <data dir>/messages/<uid>/<hash>/<number>.seg    one JSON line per message
//! ```
//!
//! A new message is appended and synced. A change to a stored one (recall, delete, reaction,
//! expiry) rewrites its segment, so that removed text leaves the disk. Whoever writes, removes
//! or reads holds [`super::files`] (a read repairs what it finds damaged).

mod archive;
mod segment;
#[cfg(test)]
mod tests;

pub use archive::{Exported, export, import};

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zalor_model::{ConvId, HistoryOp, IncomingMessage, MessageBody, MsgId, Reactions, vanish};

use super::store::{self, private_dir, read_file, remove_path, sync_dir, write_file};
use segment::{Info, Line, Seg, id_key};

/// Folder of the histories in the data directory.
pub const DIR_NAME: &str = "messages";
const SALT: &str = "salt";
const META: &str = "meta";
const FORMAT: u32 = 1;

/// What is kept (Settings, Data & storage). Zero means no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_age_ms: i64,
}

/// A page of stored messages, oldest first.
pub struct Page {
    pub messages: Vec<IncomingMessage>,
    pub has_older: bool,
    /// Those of them that are marked "Not encrypted".
    pub unencrypted: Vec<MsgId>,
}

/// The history of one account.
pub struct History {
    dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Meta {
    format: u32,
    conv: ConvId,
    /// Nothing up to this time is stored again: the conversation was deleted, or a limit
    /// removed it.
    #[serde(default)]
    cleared_before: i64,
    /// The synced copy of the conversation that was taken over ([`History::synced_at`]).
    #[serde(default)]
    synced_at: u64,
    segments: Vec<Info>,
}

/// One conversation's folder, opened.
struct Conv {
    dir: PathBuf,
    meta: Meta,
    segments: Vec<Seg>,
    /// `meta` has to be written.
    changed: bool,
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

impl Conv {
    /// Reads `meta` and whatever segments it does not describe.
    fn read(dir: PathBuf, conv: Option<&ConvId>) -> io::Result<Option<Self>> {
        let meta_path = dir.join(META);
        let meta = match read_file(&meta_path) {
            Ok(bytes) => {
                let meta: Option<Meta> = serde_json::from_slice(&bytes).ok();
                let meta = meta.filter(|m| m.format == FORMAT);
                if meta.is_none() {
                    log::warn!("part of the message history is damaged");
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
                .filter_map(|e| segment::number(&e.file_name().into_string().ok()?))
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        numbers.sort_unstable();
        let mut changed = meta.is_none();
        let mut known = meta
            .as_ref()
            .map(|m| m.segments.clone())
            .unwrap_or_default();
        let mut owner = meta.as_ref().map(|m| m.conv.clone()).or(conv.cloned());
        let mut segments = Vec::with_capacity(numbers.len());
        for number in numbers {
            let path = dir.join(segment::name(number));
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
                let (seg, conv) = Seg::scan(&path, number)?;
                owner = owner.or(conv);
                segments.extend(seg);
            }
        }
        let Some(owner) = owner else {
            return Ok(None);
        };
        let meta = meta.unwrap_or_else(|| Meta {
            format: FORMAT,
            conv: owner,
            cleared_before: 0,
            synced_at: 0,
            segments: Vec::new(),
        });
        Ok(Some(Self {
            dir,
            meta,
            segments,
            changed,
        }))
    }

    fn path(&self, at: usize) -> PathBuf {
        self.dir.join(segment::name(self.segments[at].info.number))
    }

    fn lines(&mut self, at: usize) -> io::Result<&mut Vec<Line>> {
        let path = self.path(at);
        self.segments[at].load(&path)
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
        f: &mut impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        for at in 0..self.segments.len() {
            let conv = self.meta.conv.clone();
            for line in self.lines(at)?.iter() {
                if let Line::M { m, ttl, plain } = line
                    && !vanish::expired(*ttl, m.ts, now)
                {
                    f(&conv, m, *plain);
                }
            }
            self.segments[at].unload();
        }
        Ok(())
    }

    fn append(&mut self, line: Line) -> io::Result<()> {
        if self.segments.last().is_none_or(Seg::full) {
            let number = self.segments.last().map_or(1, |s| s.info.number + 1);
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
            HistoryOp::DropChat { up_to, .. } => {
                let up_to = up_to.millis();
                self.meta.cleared_before = self.meta.cleared_before.max(up_to);
                self.changed = true;
                self.retain(|line| !matches!(line, Line::M { m, .. } if m.ts.millis() <= up_to))
            }
        }
    }

    fn put(&mut self, new: &IncomingMessage, ttl: i64, plain: bool) -> io::Result<()> {
        if self.meta.cleared_before != 0 && new.ts.millis() <= self.meta.cleared_before {
            return Ok(());
        }
        let line = |m: IncomingMessage, plain: bool| Line::M { m, ttl, plain };
        let Some((at, i)) = self.find(&new.server_id)? else {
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
                remove_path(&path);
                self.segments.remove(at);
                self.changed = true;
                renamed = true;
                continue;
            }
            renamed |= self.segments[at].write(&path)?;
            at += 1;
        }
        if self.changed {
            self.meta.segments = self.segments.iter().map(|s| s.info.clone()).collect();
            let bytes = serde_json::to_vec(&self.meta).map_err(io::Error::other)?;
            write_file(&self.dir.join(META), &bytes)?;
            self.changed = false;
            renamed = true;
        }
        if renamed {
            sync_dir(&self.dir)?;
        }
        Ok(())
    }

    /// Copies set aside as damaged may hold what has just been removed.
    fn forget_copies(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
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
}

impl History {
    /// `None` for a uid that is not a plain id.
    pub fn open(data_dir: &Path, uid: &str) -> Option<Self> {
        Some(Self {
            dir: path_for(data_dir, uid)?,
        })
    }

    pub fn exists(&self) -> bool {
        store::is_real_dir(&self.dir)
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

    /// The conversation's folder, if it has one.
    fn conv(&self, conv: &ConvId) -> io::Result<Option<Conv>> {
        if !self.exists() {
            return Ok(None);
        }
        let dir = self.folder(&self.salt()?, conv);
        if !store::is_real_dir(&dir) {
            return Ok(None);
        }
        Conv::read(dir, Some(conv))
    }

    fn each_conv(&self, mut f: impl FnMut(Conv) -> io::Result<()>) -> io::Result<()> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            if let Some(conv) = Conv::read(entry.path(), None)? {
                f(conv)?;
            }
        }
        Ok(())
    }

    /// Applies `ops` in order. What they add or change is on the disk when this returns `Ok`;
    /// applying them again changes nothing. Returns about how many bytes were added.
    pub fn apply(&self, ops: &[HistoryOp]) -> io::Result<u64> {
        if ops.is_empty() {
            return Ok(0);
        }
        let salt = self.salt()?;
        // By conversation, each in its own order.
        let mut order: Vec<&ConvId> = Vec::new();
        let mut by_conv: std::collections::HashMap<&ConvId, Vec<&HistoryOp>> =
            std::collections::HashMap::default();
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
        for conv in order {
            let dir = self.folder(&salt, conv);
            new_folder |= !store::is_real_dir(&dir);
            let Some(mut open) = Conv::read(dir, Some(conv))? else {
                continue;
            };
            let mut removes = false;
            for op in &by_conv[conv] {
                open.apply(op)?;
                removes |= matches!(
                    op,
                    HistoryOp::Recall { .. }
                        | HistoryOp::Delete { .. }
                        | HistoryOp::DropChat { .. }
                );
            }
            added += open.segments.iter().map(Seg::unwritten).sum::<u64>();
            open.write()?;
            if removes {
                open.forget_copies();
            }
        }
        if new_folder {
            sync_dir(&self.dir)?;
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
        Ok(Page {
            messages: found,
            has_older,
            unencrypted,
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
        mut f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        self.each_conv(|mut open| open.visit(now, &mut f))
    }

    /// Calls `f` with every stored message of `conv`.
    pub fn scan_conv(
        &self,
        conv: &ConvId,
        now: i64,
        mut f: impl FnMut(&ConvId, &IncomingMessage, bool),
    ) -> io::Result<()> {
        match self.conv(conv)? {
            Some(mut open) => open.visit(now, &mut f),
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

    /// The messages of `conv` that were removed: a copy kept elsewhere must not show them.
    pub fn gone(&self, conv: &ConvId) -> io::Result<HashSet<MsgId>> {
        Ok(self.conv(conv)?.map_or_else(HashSet::new, |open| {
            open.segments
                .iter()
                .flat_map(|s| s.info.gone.iter().cloned())
                .collect()
        }))
    }

    /// The version of the synced copy of `conv` that was taken over (0 = none).
    pub fn synced_at(&self, conv: &ConvId) -> io::Result<u64> {
        Ok(self.conv(conv)?.map_or(0, |open| open.meta.synced_at))
    }

    pub fn set_synced_at(&self, conv: &ConvId, at: u64) -> io::Result<()> {
        let Some(mut open) = self.conv(conv)? else {
            return Ok(());
        };
        open.meta.synced_at = at;
        open.changed = true;
        open.write()
    }

    /// Removes what has disappeared and what is over the limits, oldest first.
    pub fn enforce(&self, limits: Limits, now: i64) -> io::Result<()> {
        let cutoff = if limits.max_age_ms > 0 {
            now.saturating_sub(limits.max_age_ms)
        } else {
            i64::MIN
        };
        // (newest time, bytes, segment file) of everything left.
        let mut all: Vec<(i64, u64, PathBuf)> = Vec::new();
        let mut total = 0;
        self.each_conv(|mut open| {
            let due = open.segments.iter().any(|s| {
                (s.info.messages > 0 && s.info.min_ts < cutoff)
                    || s.info.expires.is_some_and(|at| at <= now)
            });
            if due {
                open.retain(|line| {
                    !matches!(line, Line::M { m, ttl, .. }
                        if m.ts.millis() < cutoff || vanish::expired(*ttl, m.ts, now))
                })?;
                open.write()?;
                open.forget_copies();
            }
            if open.segments.is_empty() && open.meta.cleared_before == 0 {
                remove_path(&open.dir);
                return Ok(());
            }
            for (at, seg) in open.segments.iter().enumerate() {
                total += seg.info.len;
                all.push((seg.info.max_ts, seg.info.len, open.path(at)));
            }
            Ok(())
        })?;
        if limits.max_bytes == 0 || total <= limits.max_bytes {
            return Ok(());
        }
        all.sort();
        for (max_ts, len, path) in all {
            if total <= limits.max_bytes {
                break;
            }
            let Some(dir) = path.parent() else {
                continue;
            };
            // So that a copy kept elsewhere does not put it back.
            if let Some(mut open) = Conv::read(dir.to_path_buf(), None)? {
                open.meta.cleared_before = open.meta.cleared_before.max(max_ts);
                open.segments
                    .retain(|s| dir.join(segment::name(s.info.number)) != path);
                remove_path(&path);
                open.changed = true;
                open.write()?;
            }
            total -= len;
        }
        Ok(())
    }
}

fn conv_of(op: &HistoryOp) -> &ConvId {
    match op {
        HistoryOp::Put { conv, .. }
        | HistoryOp::React { conv, .. }
        | HistoryOp::Recall { conv, .. }
        | HistoryOp::Delete { conv, .. }
        | HistoryOp::DropChat { conv, .. } => conv,
    }
}
