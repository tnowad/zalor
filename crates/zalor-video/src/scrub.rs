//! Takes the personal details out of an MP4 or MOV before it is sent: where it was filmed, the
//! device, the times, and any track that is neither picture nor sound (the location and sensor
//! tracks of phones and action cameras). Nothing is encoded again and nothing moves: the boxes
//! that hold them become `free` space filled with zeros, so the file keeps its size and every
//! chunk offset stays right.
//!
//! What is inside the encoded pictures and sound themselves is not looked at.
//!
//! The pictures that go out as they are (HEIF, AVIF, JPEG XL, GIF) are cleaned in `scrub/picture.rs`;
//! which a file is, its first bytes say. A large file need not be held in memory: [`plan_file`]
//! works out from its headers what changes, and [`Plan::apply_at`] or [`CleanRead`] makes the
//! changes to the bytes as they are read.
//!
//! JPEG, PNG, WebP and GIF are rewritten without their metadata (`scrub/stills.rs`,
//! `scrub/picture.rs`), so only [`scrub`], with the whole file, cleans those.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// The largest header (`moov`, `moof`) read into memory.
const MAX_HEADER: u64 = 64 * 1024 * 1024;
/// Most samples or chunks of one track that are walked.
const MAX_ENTRIES: usize = 2_000_000;
/// Most boxes at the top level of one file.
const MAX_BOXES: usize = 200_000;

mod picture;
mod stills;

/// The extensions of the pictures and videos [`scrub`] can clean.
pub const CLEANABLE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "heic", "heif", "hif", "avif", "jxl", "mp4", "mov", "m4v",
    "3gp", "3g2", "3gpp",
];

/// The file's details cannot be removed for certain, so it must not go out as if they had been.
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
#[error("the file's details cannot be removed: {0}")]
pub struct Unclean(&'static str);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Edit {
    /// The box type at this position becomes `free`.
    Free(u64),
    Zero(Range<u64>),
    /// The range is filled with `fill`, after `stub` if that fits.
    Put {
        range: Range<u64>,
        stub: &'static [u8],
        fill: u8,
    },
}

impl Edit {
    fn range(&self) -> Range<u64> {
        match self {
            Self::Free(pos) => *pos..pos.saturating_add(4),
            Self::Zero(range) | Self::Put { range, .. } => range.clone(),
        }
    }
}

/// Ranges sorted for asking which of them meet another.
#[derive(Debug, Default, PartialEq, Eq)]
struct Spans {
    /// Start, end and the number the range was given in.
    by_start: Vec<(u64, u64, usize)>,
    /// The furthest end up to each of those.
    reach: Vec<u64>,
}

impl Spans {
    fn new(ranges: impl Iterator<Item = Range<u64>>) -> Self {
        let mut by_start: Vec<_> = ranges
            .enumerate()
            .map(|(i, r)| (r.start, r.end, i))
            .collect();
        by_start.sort_unstable();
        let mut furthest = 0;
        let reach = by_start
            .iter()
            .map(|r| {
                furthest = furthest.max(r.1);
                furthest
            })
            .collect();
        Self { by_start, reach }
    }

    /// The numbers of the ranges that start before `range` ends and end after it starts.
    fn meeting(&self, range: Range<u64>) -> impl Iterator<Item = usize> + '_ {
        let before = self.by_start.partition_point(|r| r.0 < range.end);
        (0..before)
            .rev()
            .take_while(move |&i| self.reach[i] > range.start)
            .filter(move |&i| self.by_start[i].1 > range.start)
            .map(|i| self.by_start[i].2)
    }
}

/// The changes that clean one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    edits: Vec<Edit>,
    /// Where the edits are, once all are known.
    spans: Spans,
}

/// A file read with a [`Plan`]'s changes made to it, up to the length it had then. Reading
/// fails if the file has become shorter.
pub struct CleanRead<R> {
    inner: R,
    plan: Arc<Plan>,
    at: u64,
    len: u64,
}

impl<R: Read> CleanRead<R> {
    /// `inner` must be at the file's first byte.
    pub fn new(inner: R, plan: Arc<Plan>, len: u64) -> Self {
        Self {
            inner,
            plan,
            at: 0,
            len,
        }
    }
}

impl<R: Read> Read for CleanRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = usize::try_from(self.len - self.at).unwrap_or(usize::MAX);
        let room = buf.len().min(left);
        let n = self.inner.read(&mut buf[..room])?;
        if n == 0 && room > 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.plan.apply_at(self.at, &mut buf[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

/// The changes that clean the file of `len` bytes behind `r`, found from its headers alone.
/// `None` for a picture that only [`scrub`] can clean, being rewritten.
pub fn plan_file<R: Read + Seek>(r: &mut R, len: u64) -> Result<Option<Plan>, Unclean> {
    let read = |_| Unclean("it cannot be read");
    r.seek(SeekFrom::Start(0)).map_err(read)?;
    let mut head = Vec::new();
    r.by_ref().take(64).read_to_end(&mut head).map_err(read)?;
    if rewritten(&head) {
        return Ok(None);
    }
    plan(r, len, &head).map(Some)
}

/// Whether a file starting with `head` is cleaned by writing it anew.
fn rewritten(head: &[u8]) -> bool {
    head.starts_with(b"GIF8") || stills::is_still(head)
}

/// Whether [`scrub`] can clean the file at `path`. Reads only its headers.
pub fn can_clean(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    let mut r = BufReader::new(file);
    let mut head = Vec::new();
    if (&mut r).take(64).read_to_end(&mut head).is_err() {
        return false;
    }
    rewritten(&head) || plan(&mut r, len, &head).is_ok()
}

/// Cleans the whole file held in `data`.
pub fn scrub(data: &mut Vec<u8>) -> Result<(), Unclean> {
    if data.starts_with(b"GIF8") {
        *data = picture::gif(data);
        return Ok(());
    }
    if stills::is_still(data) {
        *data = stills::clean(data)?;
        return Ok(());
    }
    let len = data.len() as u64;
    let head = data[..data.len().min(64)].to_vec();
    let plan = plan(&mut std::io::Cursor::new(&data[..]), len, &head)?;
    plan.apply_at(0, data);
    Ok(())
}

/// The changes for the file of `len` bytes behind `r`, which starts with `head`.
fn plan<R: Read + Seek>(r: &mut R, len: u64, head: &[u8]) -> Result<Plan, Unclean> {
    let mut plan = if head.starts_with(&picture::JXL_BARE) {
        Ok(Plan::default())
    } else if head.get(4..8) == Some(b"JXL ") {
        picture::jxl(r, len)
    } else if picture::is_heif(head) {
        picture::heif(r, len)
    } else {
        video(r, len)
    }?;
    plan.spans = Spans::new(plan.edits.iter().map(Edit::range));
    Ok(plan)
}

impl Plan {
    /// Makes the changes that fall in `data`, the file's bytes from `offset` on.
    pub fn apply_at(&self, offset: u64, data: &mut [u8]) {
        let end = offset.saturating_add(data.len() as u64);
        let mut here: Vec<usize> = self.spans.meeting(offset..end).collect();
        // In the order they were made: a later one has the last word.
        here.sort_unstable();
        for i in here {
            let edit = &self.edits[i];
            let range = edit.range();
            let at = |v: u64| usize::try_from(v.clamp(offset, end) - offset).unwrap_or_default();
            let (from, to) = (at(range.start), at(range.end));
            if from >= to {
                continue;
            }
            // How far into the edit's own range `data[from]` is.
            let skip = usize::try_from(offset + from as u64 - range.start).unwrap_or_default();
            let part = &mut data[from..to];
            match edit {
                Edit::Free(_) => part.copy_from_slice(&b"free"[skip..skip + part.len()]),
                Edit::Zero(_) => part.fill(0),
                Edit::Put { stub, fill, .. } => {
                    part.fill(*fill);
                    // A stub that does not fit the whole range is left out.
                    if stub.len() as u64 <= range.end - range.start {
                        for (byte, stub) in part.iter_mut().zip(stub.iter().skip(skip)) {
                            *byte = *stub;
                        }
                    }
                }
            }
        }
    }

    /// The box becomes empty space.
    fn blank(&mut self, b: &Atom) {
        self.edits.push(Edit::Free(b.start + 4));
        self.zero(b.body..b.end);
    }

    fn zero(&mut self, range: Range<u64>) {
        if range.start < range.end {
            self.edits.push(Edit::Zero(range));
        }
    }
}

/// One box: where it starts, where what it holds starts, and where it ends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Atom {
    pub(crate) kind: [u8; 4],
    pub(crate) start: u64,
    pub(crate) body: u64,
    pub(crate) end: u64,
}

/// A header read into memory, and where it is in the file.
pub(crate) struct Header {
    pub(crate) at: u64,
    pub(crate) data: Vec<u8>,
}

impl Header {
    pub(crate) fn bytes(&self, range: Range<u64>) -> &[u8] {
        let index = |v: u64| usize::try_from(v.saturating_sub(self.at)).unwrap_or(usize::MAX);
        self.data
            .get(index(range.start)..index(range.end))
            .unwrap_or_default()
    }

    /// The boxes inside `parent`, which must fill it (up to a few bytes of padding).
    pub(crate) fn children(&self, parent: &Atom) -> Result<Vec<Atom>, Unclean> {
        let mut out = Vec::new();
        let mut at = parent.body;
        while parent.end.saturating_sub(at) >= 8 {
            let head = self.bytes(at..at + 8);
            let kind = [head[4], head[5], head[6], head[7]];
            let (mut size, mut header) = (u64::from(be32(head, 0)), 8);
            if size == 1 {
                if parent.end - at < 16 {
                    return Err(Unclean("a box is cut off"));
                }
                size = be64(self.bytes(at + 8..at + 16), 0);
                header = 16;
            }
            if size == 0 {
                // QuickTime ends a list with a zero word.
                break;
            }
            if size < header || size > parent.end - at {
                return Err(Unclean("a box does not fit"));
            }
            out.push(Atom {
                kind,
                start: at,
                body: at + header,
                end: at + size,
            });
            at += size;
        }
        Ok(out)
    }

    pub(crate) fn child(&self, parent: &Atom, kind: [u8; 4]) -> Result<Option<Atom>, Unclean> {
        Ok(self.children(parent)?.into_iter().find(|b| b.kind == kind))
    }
}

fn be32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

fn be64(data: &[u8], at: usize) -> u64 {
    data.get(at..at + 8)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u64::from_be_bytes)
}

/// The boxes of the file, and the bytes after the last whole one.
pub(crate) fn top_level<R: Read + Seek>(
    r: &mut R,
    len: u64,
) -> Result<(Vec<Atom>, Range<u64>), Unclean> {
    let read = |_| Unclean("it cannot be read");
    let mut out = Vec::new();
    let mut at = 0;
    while len - at >= 8 {
        if out.len() == MAX_BOXES {
            return Err(Unclean("too many boxes"));
        }
        let mut head = [0; 16];
        r.seek(SeekFrom::Start(at)).map_err(read)?;
        r.read_exact(&mut head[..8]).map_err(read)?;
        let kind = [head[4], head[5], head[6], head[7]];
        let (mut size, mut header) = (u64::from(be32(&head, 0)), 8);
        if size == 1 && len - at >= 16 {
            r.read_exact(&mut head[8..]).map_err(read)?;
            size = be64(&head, 8);
            header = 16;
        }
        if size == 0 || (&kind == b"mdat" && size > len - at) {
            // To the end: a recording that was cut short still plays.
            size = len - at;
        }
        if size < header || size > len - at {
            if &kind == b"moov" {
                return Err(Unclean("the header is cut off"));
            }
            break;
        }
        out.push(Atom {
            kind,
            start: at,
            body: at + header,
            end: at + size,
        });
        at += size;
    }
    Ok((out, at..len))
}

pub(crate) fn load<R: Read + Seek>(r: &mut R, b: &Atom) -> Result<Header, Unclean> {
    let read = |_| Unclean("it cannot be read");
    let size = b.end - b.start;
    if size > MAX_HEADER {
        return Err(Unclean("the header is too large"));
    }
    let mut data = vec![0; usize::try_from(size).map_err(|_| Unclean("too large"))?];
    r.seek(SeekFrom::Start(b.start)).map_err(read)?;
    r.read_exact(&mut data).map_err(read)?;
    Ok(Header { at: b.start, data })
}

/// The tables that say where a track's samples are.
struct Track {
    stbl: Option<Atom>,
    kept: bool,
}

/// What has to change in an MP4, MOV or 3GP.
fn video<R: Read + Seek>(r: &mut R, len: u64) -> Result<Plan, Unclean> {
    let (boxes, rest) = top_level(r, len)?;
    let mut plan = Plan::default();
    let mut moov = None;
    let mut fragmented = false;
    for b in &boxes {
        match &b.kind {
            b"moov" => {
                if moov.is_some() {
                    return Err(Unclean("two headers"));
                }
                moov = Some(*b);
            }
            b"moof" => {
                fragmented = true;
                let header = load(r, b)?;
                for child in header.children(b)? {
                    match &child.kind {
                        b"mfhd" => {}
                        b"traf" => {
                            for c in header.children(&child)? {
                                if matches!(&c.kind, b"udta" | b"meta") {
                                    plan.blank(&c);
                                }
                            }
                        }
                        _ => plan.blank(&child),
                    }
                }
            }
            b"ftyp" | b"mdat" | b"mfra" | b"sidx" | b"styp" | b"wide" | b"ssix" | b"pdin" => {}
            b"free" | b"skip" => plan.zero(b.body..b.end),
            _ => plan.blank(b),
        }
    }
    let moov = moov.ok_or(Unclean("it is not an MP4 or MOV"))?;
    movie(&mut plan, r, &moov, fragmented, rest)?;
    for edit in &mut plan.edits {
        if let Edit::Zero(range) = edit {
            *range = range.start.min(len)..range.end.min(len);
        }
    }
    Ok(plan)
}

/// The changes inside the movie header `moov`, and to the samples of the tracks that go and to
/// `rest`, the bytes after the last whole box.
fn movie<R: Read + Seek>(
    plan: &mut Plan,
    r: &mut R,
    moov: &Atom,
    fragmented: bool,
    rest: Range<u64>,
) -> Result<(), Unclean> {
    let header = load(r, moov)?;
    let mut tracks = Vec::new();
    for child in header.children(moov)? {
        match &child.kind {
            b"mvhd" => times(plan, &header, &child),
            b"trak" => tracks.push(track(plan, &header, &child)?),
            b"mvex" | b"iods" => {}
            b"cmov" => return Err(Unclean("its header is compressed")),
            _ => plan.blank(&child),
        }
    }
    // The samples of the tracks that go are wiped too, unless a track that stays shares them.
    let removed = tracks.iter().any(|t| !t.kept);
    if removed && fragmented {
        return Err(Unclean("it has a data track in fragments"));
    }
    if removed || rest.start < rest.end {
        let mut keep = Vec::new();
        let mut wipe = Vec::new();
        for t in &tracks {
            let Some(stbl) = &t.stbl else { continue };
            let into = if t.kept { &mut keep } else { &mut wipe };
            chunks(&header, stbl, into)?;
        }
        wipe.push(rest);
        let keep = Spans::new(keep.into_iter());
        for range in &wipe {
            if range.start < range.end && keep.meeting(range.clone()).next().is_some() {
                return Err(Unclean("its data is shared between tracks"));
            }
        }
        for range in wipe {
            plan.zero(range);
        }
    }
    Ok(())
}

/// Zeroes the creation and modification times of `mvhd`, `tkhd` and `mdhd`.
fn times(plan: &mut Plan, header: &Header, b: &Atom) {
    let wide = header.bytes(b.body..b.end).first() == Some(&1);
    let end = b.body + if wide { 20 } else { 12 };
    plan.zero(b.body + 4..end.min(b.end));
}

/// The name in a `hdlr` box, which some cameras fill with their own.
fn handler_name(plan: &mut Plan, b: &Atom) {
    plan.zero((b.body + 24).min(b.end)..b.end);
}

fn track(plan: &mut Plan, header: &Header, trak: &Atom) -> Result<Track, Unclean> {
    let mdia = header
        .child(trak, *b"mdia")?
        .ok_or(Unclean("a track has no media"))?;
    let kind = header
        .child(&mdia, *b"hdlr")?
        .map(|h| header.bytes(h.body + 8..(h.body + 12).min(h.end)).to_vec())
        .ok_or(Unclean("a track has no handler"))?;
    let minf = header.child(&mdia, *b"minf")?;
    let stbl = match &minf {
        Some(minf) => header.child(minf, *b"stbl")?,
        None => None,
    };
    let kept = matches!(kind.as_slice(), b"vide" | b"soun");
    if !kept {
        plan.blank(trak);
        return Ok(Track { stbl, kept });
    }
    for child in header.children(trak)? {
        match &child.kind {
            b"tkhd" => times(plan, header, &child),
            b"mdia" | b"edts" => {}
            _ => plan.blank(&child),
        }
    }
    for child in header.children(&mdia)? {
        match &child.kind {
            b"mdhd" => times(plan, header, &child),
            b"hdlr" => handler_name(plan, &child),
            b"minf" | b"elng" => {}
            _ => plan.blank(&child),
        }
    }
    if let Some(minf) = &minf {
        for child in header.children(minf)? {
            match &child.kind {
                b"hdlr" => handler_name(plan, &child),
                b"vmhd" | b"smhd" | b"hmhd" | b"nmhd" | b"sthd" | b"gmhd" | b"dinf" | b"stbl" => {}
                _ => plan.blank(&child),
            }
        }
    }
    if let Some(stbl) = &stbl {
        for child in header.children(stbl)? {
            match &child.kind {
                b"udta" | b"meta" | b"uuid" => plan.blank(&child),
                b"stsd" if kind.as_slice() == b"vide" => {
                    encoder_names(plan, header, &child)?;
                }
                _ => {}
            }
        }
    }
    Ok(Track { stbl, kept })
}

/// The encoder's name in each picture format of `stsd`.
fn encoder_names(plan: &mut Plan, header: &Header, stsd: &Atom) -> Result<(), Unclean> {
    let entries = Atom {
        body: (stsd.body + 8).min(stsd.end),
        ..*stsd
    };
    for entry in header.children(&entries)? {
        // Six reserved bytes, the data reference, sixteen more, the size, the resolution, four
        // reserved, the frame count, then 32 bytes of name.
        let from = entry.body + 42;
        if from + 32 <= entry.end {
            plan.zero(from..from + 32);
        }
    }
    Ok(())
}

/// Adds where each chunk of the track is to `into`.
fn chunks(header: &Header, stbl: &Atom, into: &mut Vec<Range<u64>>) -> Result<(), Unclean> {
    let bad = Unclean("bad sample tables");
    let mut offsets = Vec::new();
    let mut runs = Vec::new();
    let mut sizes = None;
    for b in header.children(stbl)? {
        let data = header.bytes(b.body..b.end);
        match &b.kind {
            b"stco" | b"co64" => {
                let width = if &b.kind == b"stco" { 4 } else { 8 };
                let n = be32(data, 4) as usize;
                if n > MAX_ENTRIES || data.len() < 8 + n * width {
                    return Err(bad);
                }
                offsets = (0..n)
                    .map(|i| {
                        if width == 4 {
                            u64::from(be32(data, 8 + i * 4))
                        } else {
                            be64(data, 8 + i * 8)
                        }
                    })
                    .collect();
            }
            b"stsc" => {
                let n = be32(data, 4) as usize;
                if n > MAX_ENTRIES || data.len() < 8 + n * 12 {
                    return Err(bad);
                }
                runs = (0..n)
                    .map(|i| (be32(data, 8 + i * 12), be32(data, 12 + i * 12)))
                    .collect();
            }
            b"stsz" => {
                let (one, n) = (be32(data, 4), be32(data, 8) as usize);
                if n > MAX_ENTRIES || (one == 0 && data.len() < 12 + n * 4) {
                    return Err(bad);
                }
                sizes = Some((one, n, data));
            }
            b"stz2" => return Err(bad),
            _ => {}
        }
    }
    // A fragmented file's header lists no samples.
    let Some((one, count, table)) = sizes else {
        return if offsets.is_empty() { Ok(()) } else { Err(bad) };
    };
    let mut sample = 0;
    let mut run = 0;
    for (index, &offset) in offsets.iter().enumerate() {
        let chunk = index as u64 + 1;
        while runs.get(run + 1).is_some_and(|r| u64::from(r.0) <= chunk) {
            run += 1;
        }
        let in_chunk = runs.get(run).map_or(0, |r| r.1) as usize;
        let take = in_chunk.min(count - sample);
        let size: u64 = if one > 0 {
            u64::from(one) * take as u64
        } else {
            (sample..sample + take)
                .map(|i| u64::from(be32(table, 12 + i * 4)))
                .sum()
        };
        sample += take;
        into.push(offset..offset.saturating_add(size));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
