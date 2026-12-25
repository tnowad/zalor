//! One segment file of a conversation's history: JSON lines, the first naming the conversation.

use std::fs;
use std::io::{self, Seek as _, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zalor_model::{ConvId, IncomingMessage, MessageBody, MsgId};

use super::super::store;
use super::codec::Codec;

/// A segment takes no more lines past either of these; a change rewrites one segment.
const MAX_LINES: usize = 500;
const MAX_BYTES: u64 = 128 * 1024;

// Nearly every line is a message: boxing it would only add an allocation per line.
#[allow(clippy::large_enum_variant)]
#[derive(Serialize, Deserialize)]
pub(super) enum Line {
    /// The conversation: enough to rebuild a lost `meta`.
    C(ConvId),
    M {
        m: IncomingMessage,
        #[serde(default, skip_serializing_if = "is_zero")]
        ttl: i64,
        /// Marked "Not encrypted".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        plain: bool,
    },
    /// A message that was removed, or recalled before it arrived.
    G(MsgId),
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's shape
fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Line {
    pub(super) fn id(&self) -> Option<&MsgId> {
        match self {
            Self::C(_) => None,
            Self::M { m, .. } => Some(&m.server_id),
            Self::G(id) => Some(id),
        }
    }
}

/// Server ids are decimal numbers: by length then text is their numeric order.
pub(super) fn id_key(id: &MsgId) -> (usize, &str) {
    (id.as_str().len(), id.as_str())
}

/// What a segment holds, kept in `meta` so that it need not be read.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Info {
    pub number: u64,
    /// The file's size when this was made: another size means it has to be read.
    pub len: u64,
    pub lines: usize,
    pub messages: usize,
    pub min_ts: i64,
    pub max_ts: i64,
    /// The lowest and highest message id.
    pub ids: Option<(MsgId, MsgId)>,
    /// When the first disappearing message in it goes.
    #[serde(default)]
    pub expires: Option<i64>,
    #[serde(default)]
    pub gone: Vec<MsgId>,
}

impl Info {
    fn add(&mut self, line: &Line) {
        self.lines = self.lines.saturating_add(1);
        let Some(id) = line.id() else {
            return;
        };
        match &mut self.ids {
            Some((low, high)) => {
                if id_key(id) < id_key(low) {
                    low.clone_from(id);
                }
                if id_key(id) > id_key(high) {
                    high.clone_from(id);
                }
            }
            None => self.ids = Some((id.clone(), id.clone())),
        }
        match line {
            Line::M { m, ttl, .. } => {
                // A copy elsewhere may still have its words.
                if m.body == MessageBody::Recalled {
                    self.gone.push(m.server_id.clone());
                }
                let ts = m.ts.millis();
                if self.messages == 0 {
                    (self.min_ts, self.max_ts) = (ts, ts);
                }
                self.messages = self.messages.saturating_add(1);
                self.min_ts = self.min_ts.min(ts);
                self.max_ts = self.max_ts.max(ts);
                if *ttl > 0 {
                    let at = ts.saturating_add(*ttl);
                    self.expires = Some(self.expires.map_or(at, |e| e.min(at)));
                }
            }
            Line::G(id) => self.gone.push(id.clone()),
            Line::C(_) => {}
        }
    }

    pub(super) fn may_hold(&self, key: (usize, &str)) -> bool {
        self.ids
            .as_ref()
            .is_some_and(|(low, high)| id_key(low) <= key && key <= id_key(high))
    }
}

/// What the file needs.
enum Pending {
    Nothing,
    /// The lines from this one on are new.
    Append(usize),
    Replace,
}

pub(super) struct Seg {
    pub info: Info,
    /// `None` until something needs them.
    lines: Option<Vec<Line>>,
    pending: Pending,
    /// Bytes added since it was read, about.
    added: u64,
}

fn encode(out: &mut Vec<u8>, line: &Line) -> io::Result<()> {
    serde_json::to_writer(&mut *out, line).map_err(io::Error::other)?;
    out.push(b'\n');
    Ok(())
}

/// The whole lines of `bytes`, their length, and whether one of them could not be read. What
/// follows the last newline is an interrupted append.
fn parse(bytes: &[u8]) -> (Vec<Line>, u64, bool) {
    let whole = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1);
    let mut damaged = false;
    let lines = bytes[..whole]
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let line = serde_json::from_slice(l).ok();
            damaged |= line.is_none();
            line
        })
        .collect();
    (lines, whole as u64, damaged)
}

impl Seg {
    pub(super) fn described(info: Info) -> Self {
        Self {
            info,
            lines: None,
            pending: Pending::Nothing,
            added: 0,
        }
    }

    pub(super) fn new(number: u64, conv: &ConvId) -> Self {
        let mut seg = Self {
            info: Info {
                number,
                ..Info::default()
            },
            lines: Some(Vec::new()),
            pending: Pending::Replace,
            added: 0,
        };
        seg.push(Line::C(conv.clone()));
        seg
    }

    /// Reads the file. A damaged one is kept aside and its readable lines written again.
    pub(super) fn scan(
        path: &Path,
        number: u64,
        codec: &Codec,
    ) -> io::Result<(Option<Self>, Option<ConvId>)> {
        let content = codec.read(path)?;
        let (lines, len, mut damaged) = parse_content(&content);
        damaged |= content.damaged;
        let mut info = Info {
            number,
            len,
            ..Info::default()
        };
        for line in &lines {
            info.add(line);
        }
        let conv = lines.iter().find_map(|l| match l {
            Line::C(conv) => Some(conv.clone()),
            _ => None,
        });
        let mut pending = Pending::Nothing;
        if damaged {
            super::damaged(path);
            if !store::set_aside(path) {
                return Err(io::Error::other("a damaged file is in the way"));
            }
            if lines.is_empty() {
                return Ok((None, conv));
            }
            pending = Pending::Replace;
        }
        let mut seg = Self {
            info,
            lines: Some(lines),
            pending,
            added: 0,
        };
        if damaged {
            seg.write(path, codec)?;
        }
        Ok((Some(seg), conv))
    }

    pub(super) fn load(&mut self, path: &Path, codec: &Codec) -> io::Result<&mut Vec<Line>> {
        if self.lines.is_none() {
            self.lines = Some(parse_content(&codec.read(path)?).0);
        }
        Ok(self.lines.get_or_insert_default())
    }

    /// Frees the lines, unless they are still to be written.
    pub(super) fn unload(&mut self) {
        if matches!(self.pending, Pending::Nothing) {
            self.lines = None;
        }
    }

    pub(super) fn full(&self) -> bool {
        self.info.lines >= MAX_LINES || self.info.len.saturating_add(self.added) >= MAX_BYTES
    }

    pub(super) fn push(&mut self, line: Line) {
        // About the size of a line, so that a long batch still splits.
        self.added += match &line {
            Line::M { m, .. } => {
                200 + zalor_model::search::searchable_text(&m.body).map_or(200, |t| t.len() as u64)
            }
            Line::C(_) | Line::G(_) => 30,
        };
        self.info.add(&line);
        let lines = self.lines.get_or_insert_default();
        if matches!(self.pending, Pending::Nothing) {
            self.pending = Pending::Append(lines.len());
        }
        lines.push(line);
    }

    /// The lines were changed in place.
    pub(super) fn rewrite(&mut self) {
        self.pending = Pending::Replace;
        let mut info = Info {
            number: self.info.number,
            len: self.info.len,
            ..Info::default()
        };
        for line in self.lines.iter().flatten() {
            info.add(line);
        }
        self.info = info;
    }

    /// Nothing but the header is left.
    pub(super) fn empty(&self) -> bool {
        self.info.messages == 0 && self.info.gone.is_empty()
    }

    pub(super) fn unwritten(&self) -> u64 {
        self.added
    }

    /// Writes what is pending and syncs it. Returns whether a name in the folder changed.
    pub(super) fn write(&mut self, path: &Path, codec: &Codec) -> io::Result<bool> {
        let lines = self.lines.as_deref().unwrap_or_default();
        let mut bytes = Vec::new();
        let renamed = match self.pending {
            Pending::Nothing => return Ok(false),
            Pending::Append(from) => {
                if !fs::symlink_metadata(path)?.is_file() {
                    return Err(io::Error::other("not a file"));
                }
                for line in &lines[from..] {
                    encode(&mut bytes, line)?;
                }
                let bytes = codec.appended(path, self.info.len, bytes)?;
                // Not in append mode: Windows refuses to shorten a file opened that way.
                let mut file = fs::OpenOptions::new().write(true).open(path)?;
                // What an interrupted append left is cut off first.
                if file.metadata()?.len() > self.info.len {
                    file.set_len(self.info.len)?;
                }
                file.seek(io::SeekFrom::End(0))?;
                let written = super::step()
                    .and_then(|()| file.write_all(&bytes))
                    .and_then(|()| super::step())
                    .and_then(|()| {
                        #[cfg(test)]
                        store::synced(path);
                        file.sync_data()
                    });
                if let Err(e) = written {
                    // Left in place, the next try would take them as stored and never sync them.
                    drop(file.set_len(self.info.len));
                    return Err(e);
                }
                self.info.len = self.info.len.saturating_add(bytes.len() as u64);
                false
            }
            Pending::Replace => {
                for line in lines {
                    encode(&mut bytes, line)?;
                }
                super::step()?;
                // First: nothing made from what is being removed may outlive it.
                super::index::drop_signature(path);
                self.info.len = codec.write(path, bytes)?;
                true
            }
        };
        self.pending = Pending::Nothing;
        self.added = 0;
        Ok(renamed)
    }
}

/// The lines of a segment file as they are, for a reader that changes nothing.
pub(super) fn read_lines(path: &Path, codec: &Codec) -> io::Result<Vec<Line>> {
    Ok(parse_content(&codec.read(path)?).0)
}

/// [`parse`] of what a file holds; the length is the file's own. A sealed record holds whole
/// lines only, so a cut one is not an interrupted append.
fn parse_content(content: &super::codec::Content) -> (Vec<Line>, u64, bool) {
    let (lines, whole, damaged) = parse(&content.bytes);
    let len = if content.len == content.bytes.len() as u64 {
        whole
    } else {
        content.len
    };
    (lines, len, damaged)
}
