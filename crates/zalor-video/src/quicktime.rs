//! What Apple's files (iPhone `.mov`) hold that the `mp4` reader does not take, put right in a
//! view of the file: the reader is shown `meta` and `udta` boxes as free space, and a `QuickTime`
//! sound description (version 1 or 2, `esds` inside `wave`) as the MPEG-4 one. Nothing moves, so
//! every chunk offset stays right, and the file itself is only read.
//!
//! Layout: Apple, *`QuickTime` File Format*, "Metadata atoms" and "Sound sample descriptions".

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use crate::scrub::{Atom, Header, load, top_level};

/// The file with its header replaced.
pub(crate) struct View {
    file: File,
    at: u64,
    /// Where the replaced bytes start, and what is read there.
    patch: (u64, Vec<u8>),
}

impl View {
    pub(crate) fn new(mut file: File, len: u64) -> std::io::Result<Self> {
        let patch = patched_header(&mut file, len).unwrap_or_default();
        file.seek(SeekFrom::Start(0))?;
        Ok(Self { file, at: 0, patch })
    }
}

impl Read for View {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        let (start, bytes) = &self.patch;
        let end = start + bytes.len() as u64;
        let from = self.at.max(*start);
        let to = (self.at + n as u64).min(end);
        if from < to {
            let index = |v: u64| usize::try_from(v).unwrap_or(usize::MAX);
            buf[index(from - self.at)..index(to - self.at)]
                .copy_from_slice(&bytes[index(from - start)..index(to - start)]);
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for View {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = self.file.seek(to)?;
        Ok(self.at)
    }
}

/// The `moov` of the file as the reader is to see it, and where it starts.
fn patched_header(file: &mut File, len: u64) -> Option<(u64, Vec<u8>)> {
    let (boxes, _) = top_level(file, len).ok()?;
    let moov = boxes.into_iter().find(|b| &b.kind == b"moov")?;
    let header = load(file, &moov).ok()?;
    let mut out = header.data.clone();
    walk(&header, &moov, &mut out, 0);
    Some((moov.start, out))
}

/// Puts right what is under `parent`. A box that cannot be walked is left as it is.
fn walk(header: &Header, parent: &Atom, out: &mut [u8], depth: u8) {
    let Ok(children) = header.children(parent) else {
        return;
    };
    for child in children {
        match &child.kind {
            b"meta" | b"udta" => free(header, &child, out),
            b"trak" | b"mdia" | b"minf" | b"stbl" if depth < 4 => {
                walk(header, &child, out, depth + 1);
            }
            b"stsd" => {
                let entries = Atom {
                    body: (child.body + 8).min(child.end),
                    ..child
                };
                for entry in header.children(&entries).unwrap_or_default() {
                    if &entry.kind == b"mp4a" {
                        sound_entry(header, &entry, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn index(header: &Header, at: u64) -> usize {
    usize::try_from(at.saturating_sub(header.at)).unwrap_or(usize::MAX)
}

/// The box becomes free space in the view.
fn free(header: &Header, b: &Atom, out: &mut [u8]) {
    let (kind, body, end) = (
        index(header, b.start + 4),
        index(header, b.body),
        index(header, b.end),
    );
    if let Some(name) = out.get_mut(kind..kind + 4) {
        name.copy_from_slice(b"free");
    }
    if let Some(rest) = out.get_mut(body..end) {
        rest.fill(0);
    }
}

/// Moves the `esds` of a `QuickTime` sound description to where MPEG-4 has it: right after the
/// 28 bytes of fixed fields.
fn sound_entry(header: &Header, entry: &Atom, out: &mut [u8]) {
    let fixed = entry.body + 28;
    // Version 1 adds 16 bytes to the fixed fields, version 2 adds 36.
    let extra = match header.bytes(entry.body + 8..entry.body + 10) {
        [0, 1] => 16,
        [0, 2] => 36,
        _ => return,
    };
    let inside = Atom {
        body: (fixed + extra).min(entry.end),
        ..*entry
    };
    let Ok(children) = header.children(&inside) else {
        return;
    };
    let esds = children.iter().find(|c| &c.kind == b"esds").copied();
    let esds = esds.or_else(|| {
        let wave = children.iter().find(|c| &c.kind == b"wave")?;
        header.child(wave, *b"esds").ok().flatten()
    });
    let Some(esds) = esds else {
        return;
    };
    let bytes = header.bytes(esds.start..esds.end).to_vec();
    let (from, end) = (index(header, fixed), index(header, entry.end));
    let version = index(header, entry.body + 8);
    let Some(room) = out.get_mut(from..end) else {
        return;
    };
    let Some(rest) = room.len().checked_sub(bytes.len()).filter(|r| *r >= 8) else {
        return;
    };
    room.fill(0);
    room[..bytes.len()].copy_from_slice(&bytes);
    room[bytes.len()..][..4].copy_from_slice(&u32::try_from(rest).unwrap_or(0).to_be_bytes());
    room[bytes.len() + 4..][..4].copy_from_slice(b"free");
    out[version..version + 2].fill(0);
}
