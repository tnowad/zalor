//! Still pictures that go out as they are: HEIF and AVIF (ISO BMFF: the Exif and XMP are items
//! that `iinf` names and `iloc` places), JPEG XL (boxes), and GIF (comment and application
//! blocks).

use std::io::{Read, Seek};

use super::{Atom, Edit, Header, Plan, Unclean, be32, load, movie, top_level};

/// Exif that says nothing: the TIFF header starts at once and lists no entry. Readers refuse a
/// picture whose Exif item is only zeros.
const NO_EXIF: &[u8] = b"\0\0\0\0MM\0*\0\0\0\x08\0\0\0\0\0\0";
/// XMP that says nothing.
const NO_XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"/>"#;

/// Most items and extents of one picture that are walked.
const MAX_ITEMS: usize = 100_000;
/// The first bytes of a JPEG XL codestream without boxes, which has nowhere to say anything.
pub(super) const JXL_BARE: [u8; 2] = [0xff, 0x0a];

/// Whether an `ftyp` of these bytes is a HEIF or AVIF picture's.
pub(super) fn is_heif(head: &[u8]) -> bool {
    const BRANDS: [&[u8; 4]; 9] = [
        b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis",
    ];
    if head.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let size = usize::try_from(be32(head, 0)).unwrap_or(0).min(head.len());
    // The major brand, then (after the version) the compatible ones.
    let major = head.get(8..12).and_then(|b| <[u8; 4]>::try_from(b).ok());
    let rest = head.get(16..size).unwrap_or_default().as_chunks::<4>().0;
    major
        .iter()
        .chain(rest)
        .any(|brand| BRANDS.contains(&brand))
}

pub(super) fn jxl<R: Read + Seek>(r: &mut R, len: u64) -> Result<Plan, Unclean> {
    let (boxes, rest) = top_level(r, len)?;
    let mut plan = Plan::default();
    for b in &boxes {
        match &b.kind {
            b"JXL " | b"ftyp" | b"jxll" | b"jxlc" | b"jxlp" | b"jxli" => {}
            _ => plan.blank(b),
        }
    }
    plan.zero(rest);
    Ok(plan)
}

pub(super) fn heif<R: Read + Seek>(r: &mut R, len: u64) -> Result<Plan, Unclean> {
    let (boxes, rest) = top_level(r, len)?;
    let mut plan = Plan::default();
    let mut meta = None;
    for b in &boxes {
        match &b.kind {
            b"meta" => {
                if meta.is_some() {
                    return Err(Unclean("two item tables"));
                }
                meta = Some(*b);
            }
            // A burst or a moving picture has a movie header as well.
            b"moov" => movie(&mut plan, r, b, false, 0..0)?,
            b"ftyp" | b"mdat" | b"wide" => {}
            b"free" | b"skip" => plan.zero(b.body..b.end),
            _ => plan.blank(b),
        }
    }
    let meta = meta.ok_or(Unclean("it has no item table"))?;
    let header = load(r, &meta)?;
    // A version and flags come before the boxes inside.
    let inside = Atom {
        body: (meta.body + 4).min(meta.end),
        ..meta
    };
    let (mut iinf, mut iloc, mut idat) = (None, None, None);
    for child in header.children(&inside)? {
        match &child.kind {
            b"iinf" => iinf = Some(child),
            b"iloc" => iloc = Some(child),
            b"idat" => idat = Some(child),
            b"udta" | b"uuid" => plan.blank(&child),
            _ => {}
        }
    }
    let secret = metadata_items(&header, &iinf.ok_or(Unclean("it has no item list"))?)?;
    let (mut wipe, mut keep) = (Vec::new(), Vec::new());
    let iloc = iloc.ok_or(Unclean("it does not say where its items are"))?;
    for (id, range) in places(&header, &iloc, idat.as_ref())? {
        match secret.iter().find(|s| s.0 == id) {
            Some(&(_, exif)) => {
                let (stub, fill) = if exif { (NO_EXIF, 0) } else { (NO_XMP, b' ') };
                // Only an item's first extent starts with a header.
                let stub = if wipe.iter().any(|w: &(u32, _, _, _)| w.0 == id) {
                    &[]
                } else {
                    stub
                };
                wipe.push((id, range, stub, fill));
            }
            None => keep.push(range),
        }
    }
    let shared = |range: &std::ops::Range<u64>| {
        range.start < range.end
            && keep
                .iter()
                .any(|k| k.start < range.end && range.start < k.end)
    };
    if wipe.iter().any(|w| shared(&w.1)) || shared(&rest) {
        return Err(Unclean("its details share data with the picture"));
    }
    for (_, range, stub, fill) in wipe {
        let range = range.start.min(len)..range.end.min(len);
        plan.edits.push(Edit::Put { range, stub, fill });
    }
    plan.zero(rest);
    Ok(plan)
}

/// The ids of the items that describe the picture: Exif (`true`), XMP (a `mime` item) and
/// `uri`.
fn metadata_items(header: &Header, iinf: &Atom) -> Result<Vec<(u32, bool)>, Unclean> {
    let wide = header.bytes(iinf.body..iinf.end).first() != Some(&0);
    let entries = Atom {
        body: (iinf.body + if wide { 8 } else { 6 }).min(iinf.end),
        ..*iinf
    };
    let mut out = Vec::new();
    for infe in header.children(&entries)?.into_iter().take(MAX_ITEMS) {
        let data = header.bytes(infe.body..infe.end);
        let (id, kind) = match data.first() {
            Some(2) => (u32::from(be16(data, 4)), data.get(8..12)),
            Some(3) => (be32(data, 4), data.get(10..14)),
            _ => return Err(Unclean("an item of unknown kind")),
        };
        match kind {
            Some(b"Exif") => out.push((id, true)),
            Some(b"mime" | b"uri ") => out.push((id, false)),
            Some(_) => {}
            None => return Err(Unclean("an item is cut off")),
        }
    }
    Ok(out)
}

fn be16(data: &[u8], at: usize) -> u16 {
    data.get(at..at + 2)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u16::from_be_bytes)
}

/// Where each extent of each item is in the file.
fn places(
    header: &Header,
    iloc: &Atom,
    idat: Option<&Atom>,
) -> Result<Vec<(u32, std::ops::Range<u64>)>, Unclean> {
    let data = header.bytes(iloc.body..iloc.end);
    let bad = Unclean("bad item places");
    let mut at = 0;
    // The next `size` bytes (0, 2, 4 or 8) as a number.
    let mut next = |size: usize| -> Result<u64, Unclean> {
        let bytes = data.get(at..at + size).ok_or(bad)?;
        at += size;
        match size {
            0 => Ok(0),
            2 | 4 | 8 => Ok(bytes.iter().fold(0, |v, b| (v << 8) | u64::from(*b))),
            _ => Err(bad),
        }
    };
    let version = next(4)? >> 24;
    let sizes = next(2)?;
    let size_of = |shift: u32| usize::try_from((sizes >> shift) & 15).unwrap_or(0);
    let (offset_size, length_size) = (size_of(12), size_of(8));
    let (base_size, index_size) = (size_of(4), if version > 0 { size_of(0) } else { 0 });
    if version > 2 {
        return Err(bad);
    }
    let id_size = if version == 2 { 4 } else { 2 };
    let count = usize::try_from(next(id_size)?).map_err(|_| bad)?;
    if count > MAX_ITEMS {
        return Err(bad);
    }
    let mut out = Vec::new();
    for _ in 0..count {
        let id = u32::try_from(next(id_size)?).map_err(|_| bad)?;
        let method = if version > 0 { next(2)? & 15 } else { 0 };
        if next(2)? != 0 {
            return Err(Unclean("an item is in another file"));
        }
        let base = next(base_size)?;
        let from = match method {
            0 => base,
            1 => idat.ok_or(bad)?.body.checked_add(base).ok_or(bad)?,
            _ => return Err(bad),
        };
        for _ in 0..next(2)? {
            next(index_size)?;
            let start = from.checked_add(next(offset_size)?).ok_or(bad)?;
            let length = next(length_size)?;
            if length == 0 || out.len() >= MAX_ITEMS {
                return Err(bad);
            }
            out.push((id, start..start.checked_add(length).ok_or(bad)?));
        }
    }
    Ok(out)
}

/// The GIF in `data` without its comments and without application blocks other than those that
/// say how it repeats or which colours it means. Stops at the first thing that is not a GIF
/// block, so nothing hidden behind the picture goes along.
pub(super) fn gif(data: &[u8]) -> Vec<u8> {
    /// The length of the sub-blocks from `at`, the closing empty one included.
    fn blocks(data: &[u8], mut at: usize) -> Option<usize> {
        let from = at;
        loop {
            let size = usize::from(*data.get(at)?);
            at += 1 + size;
            if size == 0 {
                return Some(at - from);
            }
        }
    }
    let table = |flags: u8| {
        if flags & 0x80 == 0 {
            0
        } else {
            3 << ((flags & 7) + 1)
        }
    };
    let mut at = 13 + data.get(10).map_or(0, |f| table(*f));
    let Some(head) = data.get(..at) else {
        return data.to_vec();
    };
    let mut out = head.to_vec();
    loop {
        let (end, keep) = match data.get(at) {
            // A picture: its place, its own colours, the code size, then the data.
            Some(0x2c) => {
                let Some(&flags) = data.get(at + 9) else {
                    break;
                };
                let data_at = at + 11 + table(flags);
                match blocks(data, data_at) {
                    Some(n) => (data_at + n, true),
                    None => break,
                }
            }
            Some(0x21) => {
                let Some(n) = blocks(data, at + 2) else {
                    break;
                };
                let keep = match data.get(at + 1) {
                    Some(0xfe) => false,
                    Some(0xff) => [&b"NETSCAPE2.0"[..], b"ANIMEXTS1.0", b"ICCRGBG1012"]
                        .iter()
                        .any(|name| data.get(at + 3..at + 14) == Some(*name)),
                    _ => true,
                };
                (at + 2 + n, keep)
            }
            _ => break,
        };
        if keep {
            out.extend_from_slice(&data[at..end]);
        }
        at = end;
    }
    out.push(0x3b);
    out
}
