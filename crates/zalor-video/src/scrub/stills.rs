//! JPEG, PNG and WebP without their metadata, the pixels as they were: the parts that say
//! something about the picture are left out, and so is whatever follows the picture's end
//! (second pictures and motion photos carry their own location).

use super::{Unclean, be32};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Whether `head` starts one of the three.
pub(super) fn is_still(head: &[u8]) -> bool {
    head.starts_with(&[0xff, 0xd8, 0xff])
        || head.starts_with(PNG)
        || head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP")
}

pub(super) fn clean(data: &[u8]) -> Result<Vec<u8>, Unclean> {
    if data.starts_with(PNG) {
        png(data)
    } else if data.starts_with(b"RIFF") {
        webp(data)
    } else {
        jpeg(data)
    }
}

fn jpeg(data: &[u8]) -> Result<Vec<u8>, Unclean> {
    let bad = Unclean("a broken JPEG");
    let mut out = vec![0xff, 0xd8];
    let mut at = 2;
    while at < data.len() {
        if data[at] != 0xff {
            return Err(bad);
        }
        let Some(&marker) = data.get(at + 1) else {
            break;
        };
        match marker {
            // A fill byte.
            0xff => at += 1,
            0xd9 => {
                out.extend_from_slice(&[0xff, 0xd9]);
                break;
            }
            0x01 | 0xd0..=0xd7 => {
                out.extend_from_slice(&data[at..at + 2]);
                at += 2;
            }
            _ => {
                let len = data
                    .get(at + 2..at + 4)
                    .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
                    .filter(|&n| n >= 2)
                    .ok_or(bad)?;
                let end = at + 2 + len;
                let segment = data.get(at..end).ok_or(bad)?;
                let body = &segment[4..];
                match marker {
                    0xe1 => {
                        if let Some(turn) = orientation(body) {
                            out.extend_from_slice(&turned(turn));
                        }
                    }
                    // Colours; anything else there points at further pictures.
                    0xe2 if !body.starts_with(b"ICC_PROFILE\0") => {}
                    0xe3..=0xed | 0xef | 0xfe => {}
                    _ => out.extend_from_slice(segment),
                }
                at = end;
                if marker == 0xda {
                    // The coded picture, up to the next marker that is not part of it.
                    let next = data[at..]
                        .windows(2)
                        .position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xd0..=0xd7 | 0xff))
                        .map_or(data.len(), |n| at + n);
                    out.extend_from_slice(&data[at..next]);
                    at = next;
                }
            }
        }
    }
    Ok(out)
}

/// The orientation an Exif segment asks for, if it turns or mirrors the picture.
fn orientation(body: &[u8]) -> Option<u8> {
    let tiff = body.strip_prefix(b"Exif\0\0")?;
    let little = tiff.starts_with(b"II");
    let number = |at: usize, len: usize| -> Option<usize> {
        let bytes = tiff.get(at..at.checked_add(len)?)?;
        let fold = |v: usize, b: &u8| (v << 8) | usize::from(*b);
        Some(if little {
            bytes.iter().rev().fold(0, fold)
        } else {
            bytes.iter().fold(0, fold)
        })
    };
    let ifd = number(4, 4)?;
    let entry = (0..number(ifd, 2)?)
        .map(|i| ifd.saturating_add(2 + i * 12))
        .find(|&e| number(e, 2) == Some(0x0112))?;
    u8::try_from(number(entry + 8, 2)?)
        .ok()
        .filter(|v| (2..=8).contains(v))
}

/// An Exif segment that says the orientation and nothing else.
fn turned(turn: u8) -> [u8; 36] {
    let mut s =
        *b"\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
    s[29] = turn;
    s
}

fn png(data: &[u8]) -> Result<Vec<u8>, Unclean> {
    /// The ancillary chunks that are about how the picture looks.
    const LOOKS: [&[u8; 4]; 16] = [
        b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"bKGD", b"pHYs", b"hIST", b"sPLT",
        b"acTL", b"fcTL", b"fdAT", b"cICP", b"mDCv", b"cLLi",
    ];
    let bad = Unclean("a broken PNG");
    let mut out = PNG.to_vec();
    let mut at = PNG.len();
    loop {
        let head = data.get(at..at + 8).ok_or(bad)?;
        let kind = [head[4], head[5], head[6], head[7]];
        let end = (at + 12).saturating_add(be32(head, 0) as usize);
        let chunk = data.get(at..end).ok_or(bad)?;
        // A capital first letter: the picture cannot be read without it.
        if kind[0].is_ascii_uppercase() || LOOKS.contains(&&kind) {
            out.extend_from_slice(chunk);
        }
        if &kind == b"IEND" {
            return Ok(out);
        }
        at = end;
    }
}

fn webp(data: &[u8]) -> Result<Vec<u8>, Unclean> {
    let bad = Unclean("a broken WebP");
    let le = |at: usize| {
        data.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(|b| u32::from_le_bytes(b) as usize)
    };
    let stop = le(4)
        .map(|n| n.saturating_add(8))
        .filter(|&n| n <= data.len())
        .ok_or(bad)?;
    let mut out = data.get(..12).ok_or(bad)?.to_vec();
    let mut at = 12;
    while at + 8 <= stop {
        let size = le(at + 4).ok_or(bad)?;
        let end = (at + 8).saturating_add(size).saturating_add(size & 1);
        let chunk = data.get(at..end.min(stop)).ok_or(bad)?;
        if chunk.len() < 8 + size {
            return Err(bad);
        }
        match &data[at..at + 4] {
            b"VP8X" => {
                let start = out.len();
                out.extend_from_slice(chunk);
                // It no longer has Exif or XMP.
                if let Some(flags) = out.get_mut(start + 8) {
                    *flags &= !0x0c;
                }
            }
            b"VP8 " | b"VP8L" | b"ALPH" | b"ANIM" | b"ANMF" | b"ICCP" => {
                out.extend_from_slice(chunk);
            }
            _ => {}
        }
        at = end;
    }
    let len = u32::try_from(out.len() - 8).map_err(|_| bad)?;
    out[4..8].copy_from_slice(&len.to_le_bytes());
    Ok(out)
}
