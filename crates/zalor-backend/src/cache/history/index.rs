//! The search index of the history: beside every segment a small signature of what its lines
//! hold, so that a search reads only the segments that can match.
//!
//! `<hash>/<number>.idx` is a Bloom filter over the letter groups of the folded words, of the
//! words with their marks, and of the senders, and the kinds of message present. It holds no
//! The synced copy of a phone sync has the same beside each of its files. A signature holds no
//! text, and no result comes from it: every hit is read from the segment, so nothing removed
//! from the history can be found through it. It is removed before its segment is rewritten,
//! made again when the segment's size or time changed or its own checksum does not match, and
//! goes with the folder on "Delete history" and sign-out. Files are 0600 like the segments
//! beside them.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use zalor_model::search::{Query, find_matches, searchable_text};
use zalor_model::search_filter::{Filter, is_kind};
use zalor_model::search_syntax::Kind;
use zalor_model::search_text::{Letter, letters};
use zalor_model::text::fold_vietnamese;
use zalor_model::{ConvId, IncomingMessage, MessageBody, Timestamp, UserId, vanish};

use super::super::Pause;
use super::super::store::remove_path;
use super::codec::{self, Codec};
use super::segment::{self, Line};
use super::{Conv, History};

const MAGIC: &[u8; 4] = b"zix1";
/// Bits per distinct entry, and probes: about 1 in 80 false hits per letter group.
const BITS: usize = 10;
const PROBES: u64 = 4;
/// The largest signature, in words of 64 bits (64 KiB): a segment has at most 500 lines.
const MAX_WORDS: usize = 8 * 1024;
/// Everything before the bits: magic, size, time, kinds.
const HEADER: usize = 37;
/// Segments read at the same time.
const THREADS: usize = 8;
/// A hit at least this good counts towards stopping early: the words stand in it as a phrase or
/// at the start of words.
const GOOD: u32 = 40;
/// The score of a hit that has the marks typed (`Query::score`).
const EXACT: u32 = 200;

/// Removes the signature of a segment that is about to change or go.
pub(super) fn drop_signature(segment: &Path) {
    remove_path(&codec::signature_path(segment));
}

fn fnv(seed: u64, parts: impl Iterator<Item = u64>) -> u64 {
    parts.fold(0xcbf2_9ce4_8422_2325 ^ seed, |h, p| {
        (h ^ p).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

const PLAIN: u64 = 1;
const MARKED: u64 = 2;
const SENDER: u64 = 3;

/// The hash of every group of `n` letters.
fn groups(of: &[char], n: usize) -> impl Iterator<Item = u64> + '_ {
    of.windows(n)
        .map(move |w| fnv(PLAIN ^ ((n as u64) << 8), w.iter().map(|&c| u64::from(c))))
}

/// The same for the groups that have a marked letter.
fn marked_groups(of: &[Letter], n: usize) -> impl Iterator<Item = u64> + '_ {
    of.windows(n)
        .filter(|w| w.iter().any(|l| l.1 != 0))
        .map(move |w| {
            fnv(
                MARKED ^ ((n as u64) << 8),
                w.iter().map(|&(c, m)| u64::from(c) | (u64::from(m) << 32)),
            )
        })
}

fn sender_hash(sender: &UserId) -> u64 {
    fnv(SENDER, sender.as_str().bytes().map(u64::from))
}

pub(crate) struct Signature {
    len: u64,
    mtime: u64,
    kinds: u8,
    /// The times of the oldest and newest message; `(0, 0)` for none.
    pub(crate) span: (i64, i64),
    bits: Vec<u64>,
}

fn probes(hash: u64, bits: u64) -> impl Iterator<Item = u64> {
    let step = hash.rotate_left(31).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..PROBES).map(move |i| hash.wrapping_add(i.wrapping_mul(step)) % bits)
}

impl Signature {
    pub(crate) fn of<'a>(
        messages: impl Iterator<Item = (&'a UserId, i64, &'a MessageBody)>,
        (len, mtime): (u64, u64),
    ) -> Self {
        let mut hashes: HashSet<u64> = HashSet::new();
        let mut kinds = 0;
        let (mut folded, mut marked) = (Vec::new(), Vec::new());
        let mut span = None;
        for (sender, ts, body) in messages {
            let (min, max) = span.unwrap_or((ts, ts));
            span = Some((ts.min(min), ts.max(max)));
            if *body == MessageBody::Recalled {
                continue;
            }
            hashes.insert(sender_hash(sender));
            for (at, kind) in Kind::ALL.into_iter().enumerate() {
                if is_kind(body, kind) {
                    kinds |= 1 << at;
                }
            }
            let Some(text) = searchable_text(body) else {
                continue;
            };
            // Across spaces too, for "hanoi".
            folded.clear();
            folded.extend(
                fold_vietnamese(&text)
                    .chars()
                    .filter(|c| c.is_alphanumeric()),
            );
            marked.clear();
            marked.extend(letters(&text).into_iter().filter(|l| l.0.is_alphanumeric()));
            for n in 1..=3 {
                hashes.extend(groups(&folded, n));
                hashes.extend(marked_groups(&marked, n));
            }
        }
        let words = (hashes.len() * BITS).div_ceil(64).clamp(1, MAX_WORDS);
        let mut bits = vec![0_u64; words];
        for hash in hashes {
            for bit in probes(hash, words as u64 * 64) {
                bits[usize::try_from(bit / 64).unwrap_or(0)] |= 1 << (bit % 64);
            }
        }
        Self {
            len,
            mtime,
            kinds,
            span: span.unwrap_or_default(),
            bits,
        }
    }

    fn may_hold(&self, hash: u64) -> bool {
        probes(hash, self.bits.len() as u64 * 64)
            .all(|bit| self.bits[usize::try_from(bit / 64).unwrap_or(0)] & (1 << (bit % 64)) != 0)
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + 8 + self.bits.len() * 8);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.len.to_le_bytes());
        out.extend_from_slice(&self.mtime.to_le_bytes());
        out.push(self.kinds);
        out.extend_from_slice(&self.span.0.to_le_bytes());
        out.extend_from_slice(&self.span.1.to_le_bytes());
        for word in &self.bits {
            out.extend_from_slice(&word.to_le_bytes());
        }
        let sum = checksum(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        out
    }

    /// `None` for a damaged file.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let (body, sum) = bytes.split_at(bytes.len().checked_sub(8)?);
        if body.len() <= HEADER || &body[..4] != MAGIC || checksum(body).to_le_bytes() != sum {
            return None;
        }
        let number = |at: usize| Some(u64::from_le_bytes(body.get(at..at + 8)?.try_into().ok()?));
        let words = &body[HEADER..];
        if words.len() % 8 != 0 || words.len() / 8 > MAX_WORDS {
            return None;
        }
        Some(Self {
            len: number(4)?,
            mtime: number(12)?,
            kinds: body[20],
            span: (number(21)?.cast_signed(), number(29)?.cast_signed()),
            bits: words
                .as_chunks::<8>()
                .0
                .iter()
                .map(|&c| u64::from_le_bytes(c))
                .collect(),
        })
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    let (chunks, rest) = bytes.as_chunks::<8>();
    let whole = fnv(0, chunks.iter().map(|&c| u64::from_le_bytes(c)));
    fnv(whole, rest.iter().map(|&b| u64::from(b)))
}

/// The size and time of a segment file: what its signature was made from.
pub(crate) fn stamp(path: &Path) -> io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    Ok((meta.len(), mtime))
}

/// Without a sync: a half written one is found by its checksum and made again.
pub(crate) fn write_signature(file: &Path, signature: &Signature, codec: &Codec) {
    let path = &codec::signature_path(file);
    let Ok(bytes) = codec.encode(path, signature.encode()) else {
        return;
    };
    // What is there, a link included, is not written through.
    remove_path(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(path).and_then(|mut f| f.write_all(&bytes));
    if written.is_err() {
        // A full disk costs speed only.
        remove_path(path);
    }
}

/// The signature kept for `segment`, when it still fits it.
pub(crate) fn kept(segment: &Path, (len, mtime): (u64, u64), codec: &Codec) -> Option<Signature> {
    let bytes = codec.read_whole(&codec::signature_path(segment)).ok()??;
    Signature::decode(&bytes).filter(|s| s.len == len && s.mtime == mtime)
}

fn of_lines(lines: &[Line], stamp: (u64, u64)) -> Signature {
    let messages = lines.iter().filter_map(|line| match line {
        Line::M { m, .. } => Some((&m.sender, m.ts.millis(), &m.body)),
        _ => None,
    });
    Signature::of(messages, stamp)
}

/// What a search looks for.
#[derive(Clone, Copy)]
pub struct Wanted<'a> {
    pub query: &'a Query,
    pub filter: &'a Filter,
    /// Hits returned at most.
    pub limit: usize,
    pub now: i64,
    /// The search inside a chat matches this phrase, not the words of `query`.
    pub phrase: Option<&'a str>,
    /// Every match is wanted: no stopping once enough are found.
    pub all: bool,
}

/// A stored message found.
pub struct Match {
    pub conv: ConvId,
    pub message: IncomingMessage,
    /// Marked "Not encrypted".
    pub plain: bool,
    pub score: u32,
    /// When it disappears, in milliseconds; 0 for one that stays.
    pub expires: i64,
}

/// What a search found and looked through.
#[derive(Default)]
pub struct Searched {
    /// Newest first.
    pub hits: Vec<Match>,
    /// The oldest message kept in the conversations asked about.
    pub oldest: Option<i64>,
    /// How many of them keep messages.
    pub chats: usize,
    /// There may be more matches than were returned.
    pub more: bool,
}

/// A segment that may be read.
struct Segment {
    codec: Codec,
    conv: ConvId,
    path: PathBuf,
}

/// What a signature must hold for its segment to be worth reading.
pub(crate) struct Needs {
    /// Per word, per reading, the letter groups.
    words: Vec<Vec<Vec<u64>>>,
    /// Of the words typed with marks.
    marked: Vec<u64>,
    senders: Option<Vec<u64>>,
    kind: u8,
}

fn word_groups(word: &str) -> Vec<u64> {
    let of: Vec<char> = word.chars().filter(|c| c.is_alphanumeric()).collect();
    match of.len().min(3) {
        0 => Vec::new(),
        n => groups(&of, n).collect(),
    }
}

impl Needs {
    pub(crate) fn of(wanted: &Wanted) -> Self {
        let words = if let Some(phrase) = wanted.phrase {
            // The phrase, and each of its words as keys left behind stand for it.
            let folded = fold_vietnamese(phrase);
            folded
                .split_whitespace()
                .map(|w| {
                    std::iter::once(w.to_owned())
                        .chain(zalor_model::search_text::from_keys(w))
                        .chain(zalor_model::search_text::stem(w))
                        .map(|r| word_groups(&r))
                        .collect()
                })
                .collect()
        } else {
            wanted
                .query
                .needles()
                .map(|readings| readings.map(word_groups).collect())
                .collect()
        };
        let marked = if wanted.phrase.is_some() {
            Vec::new()
        } else {
            wanted
                .query
                .marked()
                .iter()
                .flat_map(|word| {
                    let of: Vec<Letter> = word
                        .iter()
                        .copied()
                        .filter(|l| l.0.is_alphanumeric())
                        .collect();
                    let n = of.len().clamp(1, 3);
                    marked_groups(&of, n).collect::<Vec<_>>()
                })
                .collect()
        };
        let filter = wanted.filter;
        let senders = match &filter.sender {
            Some(sender) => Some(vec![sender_hash(sender)]),
            None => filter
                .senders
                .as_ref()
                .map(|s| s.iter().map(sender_hash).collect()),
        };
        let kind = filter
            .kind
            .and_then(|k| Kind::ALL.iter().position(|&a| a == k))
            .map_or(0, |at| 1 << at);
        Self {
            words,
            marked,
            senders,
            kind,
        }
    }

    pub(crate) fn met_by(&self, s: &Signature) -> bool {
        (self.kind == 0 || s.kinds & self.kind != 0)
            && self
                .senders
                .as_ref()
                .is_none_or(|any| any.iter().any(|&h| s.may_hold(h)))
            && self.words.iter().all(|readings| {
                readings
                    .iter()
                    .any(|grams| grams.iter().all(|&h| s.may_hold(h)))
            })
    }
}

/// What reading one file of messages gave.
#[derive(Default)]
pub(crate) struct Read {
    pub(crate) hits: Vec<Match>,
    /// It was not read: its signature lacks what only exact marks need.
    put_off: bool,
}

impl Read {
    /// Not to be read now: only exact marks are looked for and they are not in it.
    pub(crate) fn putting_off(needs: &Needs, signature: &Signature) -> Option<Self> {
        (!needs.marked.iter().all(|&h| signature.may_hold(h))).then(|| Self {
            hits: Vec::new(),
            put_off: true,
        })
    }
}

/// How well a stored message answers `wanted`.
pub(crate) fn score(wanted: &Wanted, conv: &ConvId, m: &IncomingMessage) -> Option<u32> {
    if m.body == MessageBody::Recalled
        || m.body.is_notice()
        || !wanted.filter.allows_message(conv, &m.sender, m.ts, &m.body)
    {
        return None;
    }
    let text = searchable_text(&m.body);
    if let Some(phrase) = wanted.phrase {
        return (!find_matches(&text?, phrase).is_empty()).then_some(GOOD);
    }
    // A voice message has no words: the filters alone find it.
    if wanted.query.is_everything() {
        return Some(GOOD);
    }
    wanted.query.score(&text?)
}

fn read_segment(wanted: &Wanted, needs: &Needs, candidate: &Segment, exact: bool) -> Read {
    let Ok((len, mtime)) = stamp(&candidate.path) else {
        return Read::default();
    };
    let signature = kept(&candidate.path, (len, mtime), &candidate.codec);
    if let Some(s) = &signature {
        if !needs.met_by(s) {
            return Read::default();
        }
        if exact && let Some(later) = Read::putting_off(needs, s) {
            return later;
        }
    }
    let Ok(lines) = segment::read_lines(&candidate.path, &candidate.codec) else {
        return Read::default();
    };
    if signature.is_none() {
        write_signature(
            &candidate.path,
            &of_lines(&lines, (len, mtime)),
            &candidate.codec,
        );
    }
    let hits = lines
        .into_iter()
        .filter_map(|line| {
            let Line::M { m, ttl, plain } = line else {
                return None;
            };
            if vanish::expired(ttl, m.ts, wanted.now) {
                return None;
            }
            let score = score(wanted, &candidate.conv, &m)?;
            Some(Match {
                conv: candidate.conv.clone(),
                expires: if ttl > 0 {
                    m.ts.millis().saturating_add(ttl)
                } else {
                    0
                },
                message: m,
                plain,
                score,
            })
        })
        .collect();
    Read {
        hits,
        put_off: false,
    }
}

/// `f` of each item, each on a thread of its own.
pub(crate) fn together<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 {
        return items.iter().map(f).collect();
    }
    let f = &f;
    std::thread::scope(|scope| {
        let running: Vec<_> = items
            .iter()
            .map(|item| {
                std::thread::Builder::new()
                    .name("zalor-search".into())
                    .spawn_scoped(scope, move || f(item))
                    .map_err(|_| item)
            })
            .collect();
        running
            .into_iter()
            .filter_map(|thread| match thread {
                Ok(thread) => thread.join().ok(),
                // No thread to be had: here then.
                Err(item) => Some(f(item)),
            })
            .collect()
    })
}

pub(crate) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .min(THREADS)
}

/// Keeps the best `limit`, newest first; whether any were let go.
pub(crate) fn keep_best(hits: &mut Vec<Match>, limit: usize) -> bool {
    let cut = hits.len() > limit;
    if cut {
        hits.sort_by_key(|m| std::cmp::Reverse((m.score, m.message.ts)));
        hits.truncate(limit);
    }
    hits.sort_by_key(|m| std::cmp::Reverse(m.message.ts));
    cut
}

/// Reads `candidates` (each with the time of its newest message) a few at a time, newest first,
/// until enough good matches are found that nothing unread is newer than; then keeps the best.
pub(crate) fn newest_first<T: Sync>(
    wanted: &Wanted,
    needs: &Needs,
    mut candidates: Vec<(i64, T)>,
    out: &mut Searched,
    pause: Pause,
    read: impl Fn(&T, bool) -> Read + Sync,
) -> io::Result<()> {
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
    let mut done = vec![false; candidates.len()];
    // With marks typed: first the files that can hold them exactly.
    let passes: &[bool] = if needs.marked.is_empty() {
        &[false]
    } else {
        &[true, false]
    };
    for &exact in passes {
        let good = if exact { EXACT } else { GOOD };
        let mut at = 0;
        while at < candidates.len() {
            // As many good ones as wanted, none older than what is still unread.
            let next = candidates[at].0;
            let enough = !wanted.all
                && out
                    .hits
                    .iter()
                    .filter(|m| m.score >= good && m.message.ts.millis() >= next)
                    .count()
                    >= wanted.limit;
            if enough {
                out.more = true;
                break;
            }
            let mut batch = Vec::with_capacity(threads());
            while at < candidates.len() && batch.len() < threads() {
                if !done[at] {
                    batch.push(at);
                }
                at += 1;
            }
            if batch.is_empty() {
                continue;
            }
            pause()?;
            let found = together(&batch, |&i| read(&candidates[i].1, exact));
            for (i, found) in batch.into_iter().zip(found) {
                done[i] = !found.put_off;
                out.hits.extend(found.hits);
            }
            if out.hits.len() > wanted.limit.saturating_mul(4) {
                out.more |= keep_best(&mut out.hits, wanted.limit.saturating_mul(2));
            }
        }
        if exact && out.hits.iter().filter(|m| m.score >= good).count() >= wanted.limit {
            out.more = true;
            break;
        }
    }
    out.more |= keep_best(&mut out.hits, wanted.limit);
    Ok(())
}

impl History {
    /// Every conversation folder, or the one of `conv`; no segment that its `meta` describes is
    /// read.
    fn opened(&self, conv: Option<&ConvId>) -> io::Result<Vec<Conv>> {
        if let Some(conv) = conv {
            return Ok(self.conv(conv)?.into_iter().collect());
        }
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut dirs = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path());
            }
        }
        let chunks: Vec<&[PathBuf]> = dirs.chunks(dirs.len().div_ceil(threads()).max(1)).collect();
        let open = together(&chunks, |some| {
            some.iter()
                .filter_map(|dir| {
                    self.open_for_search(dir)
                        .inspect_err(|e| log::warn!("cannot read a stored chat: {}", e.kind()))
                        .ok()
                        .flatten()
                })
                .collect::<Vec<_>>()
        });
        Ok(open.into_iter().flatten().collect())
    }

    /// A conversation as a search reads it. One whose files are all still plain is read as it
    /// is: a search does not wait for the whole history to be encrypted.
    fn open_for_search(&self, dir: &Path) -> io::Result<Option<Conv>> {
        if self.unreadable(dir) {
            // Said at sign-in; a search shows what it can read.
            return Conv::read(dir.to_path_buf(), None, &Codec::default());
        }
        if !self.has_plain(dir) {
            return Conv::read(dir.to_path_buf(), None, &self.codec);
        }
        if !dir.join(codec::SEALED_META).exists() {
            return Conv::read(dir.to_path_buf(), None, &Codec::default());
        }
        let _lock = self.lock()?;
        self.open_absorbed(dir.to_path_buf(), None)
    }

    /// The stored messages that match, newest first. Only the segments whose signature allows
    /// it are read, newest first, until enough are found. Missing signatures are made on the way.
    pub(crate) fn search(&self, wanted: &Wanted, pause: Pause) -> io::Result<Searched> {
        let mut out = Searched::default();
        let mut candidates = Vec::new();
        for conv in self.opened(wanted.filter.conv.as_ref())? {
            if !wanted.filter.allows_conv(&conv.meta.conv) {
                continue;
            }
            let mut held = false;
            for (at, seg) in conv.segments.iter().enumerate() {
                let info = &seg.info;
                if info.messages == 0 {
                    continue;
                }
                held = true;
                out.oldest = Some(out.oldest.map_or(info.min_ts, |o| o.min(info.min_ts)));
                let too_old = |t: Timestamp| info.max_ts < t.millis();
                if wanted.filter.from.is_some_and(too_old)
                    || wanted.filter.to.is_some_and(|t| info.min_ts > t.millis())
                {
                    continue;
                }
                candidates.push((
                    info.max_ts,
                    Segment {
                        codec: conv.codec.clone(),
                        conv: conv.meta.conv.clone(),
                        path: conv.path(at),
                    },
                ));
            }
            out.chats += usize::from(held);
        }
        let needs = Needs::of(wanted);
        newest_first(
            wanted,
            &needs,
            candidates,
            &mut out,
            pause,
            |segment, exact| read_segment(wanted, &needs, segment, exact),
        )?;
        Ok(out)
    }

    /// Makes the signatures that are missing and removes those left without their segment.
    /// Returns how many were made.
    pub(crate) fn build_index(&self, pause: Pause) -> io::Result<usize> {
        let mut missing = Vec::new();
        for conv in self.opened(None)? {
            let segments: Vec<PathBuf> = (0..conv.segments.len()).map(|at| conv.path(at)).collect();
            for entry in fs::read_dir(&conv.dir).into_iter().flatten().flatten() {
                let path = entry.path();
                // Of this kind of file only: the other one's belong to the other view.
                if let Some(segment) = codec::signed_segment(&path)
                    && !segment.exists()
                {
                    remove_path(&path);
                }
            }
            let codec = conv.codec.clone();
            missing.extend(
                segments
                    .into_iter()
                    .filter(|path| stamp(path).is_ok_and(|at| kept(path, at, &codec).is_none()))
                    .map(|path| (path, codec.clone())),
            );
        }
        // Half the threads of a search: nobody waits for this.
        for batch in missing.chunks((threads() / 2).max(1)) {
            pause()?;
            together(batch, |(path, codec)| {
                let Ok((len, mtime)) = stamp(path) else {
                    return;
                };
                if let Ok(lines) = segment::read_lines(path, codec) {
                    write_signature(path, &of_lines(&lines, (len, mtime)), codec);
                }
            });
        }
        Ok(missing.len())
    }
}

#[cfg(test)]
mod tests;
