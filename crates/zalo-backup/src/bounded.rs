//! Decompression with a limit on what comes out, so that a small file cannot fill the memory.

use std::io::Write;

/// The most a backup's payload may unpack to.
pub const MAX_PAYLOAD: u64 = 1 << 30;

/// A writer that stops at [`MAX_PAYLOAD`].
struct Capped<'a>(&'a mut Vec<u8>);

impl Write for Capped<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if (self.0.len() + buf.len()) as u64 > MAX_PAYLOAD {
            return Err(std::io::Error::other("the payload is too large"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An `.lzma` stream into `out`.
pub fn lzma(mut data: &[u8], out: &mut Vec<u8>) -> bool {
    let options = lzma_rs::decompress::Options {
        memlimit: usize::try_from(MAX_PAYLOAD).ok(),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut data, &mut Capped(out), &options).is_ok()
}

/// An `.xz` stream into `out`. The decoder keeps a whole block in memory before it writes it,
/// so the sizes the chunks declare are added up first.
pub fn xz(mut data: &[u8], out: &mut Vec<u8>) -> bool {
    xz_size(data).is_some_and(|size| size <= MAX_PAYLOAD)
        && lzma_rs::xz_decompress(&mut data, &mut Capped(out)).is_ok()
}

/// The bytes the chunks of an XZ stream say they unpack to; `None` for a stream that cannot be
/// followed, or that filters its data twice (which would multiply what is declared).
fn xz_size(data: &[u8]) -> Option<u64> {
    let check = match data.get(7)? & 0x0f {
        0 => 0,
        1 => 4,
        4 => 8,
        10 => 32,
        _ => return None,
    };
    let byte = |at: usize| data.get(at).copied();
    let be16 = |at: usize| Some((usize::from(byte(at)?) << 8) | usize::from(byte(at + 1)?));
    let mut at = 12;
    let mut total = 0_u64;
    // A block header starts with its length; the index after the last one with zero.
    while byte(at)? != 0 {
        if byte(at + 1)? & 0x03 != 0 {
            return None;
        }
        at += (usize::from(byte(at)?) + 1) * 4;
        loop {
            let control = byte(at)?;
            at += 1;
            let size = match control {
                0 => break,
                1 | 2 => {
                    let size = be16(at)? + 1;
                    at += 2 + size;
                    size
                }
                0x80.. => {
                    let size = ((usize::from(control & 0x1f) << 16) | be16(at)?) + 1;
                    let packed = be16(at + 2)? + 1;
                    at += 4 + usize::from(control >= 0xc0) + packed;
                    size
                }
                _ => return None,
            };
            total += size as u64;
            if total > MAX_PAYLOAD {
                return Some(total);
            }
        }
        at = at.next_multiple_of(4) + check;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_sizes_are_added_up_and_a_bomb_is_refused() {
        let text = vec![7_u8; 300_000];
        let mut packed = Vec::new();
        lzma_rs::xz_compress(&mut &text[..], &mut packed).unwrap();
        assert_eq!(xz_size(&packed), Some(text.len() as u64));
        let mut out = Vec::new();
        assert!(xz(&packed, &mut out));
        assert_eq!(out, text);
        // 600 chunks of 2 MiB each, a handful of bytes apiece.
        let mut bomb = b"\xfd7zXZ\0\0\0\0\0\0\0".to_vec();
        bomb.extend_from_slice(&[2, 0, 0x21, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        for _ in 0..600 {
            bomb.extend_from_slice(&[0xff, 0xff, 0xff, 0, 0, 0x5d, 0]);
        }
        assert!(xz_size(&bomb).unwrap() > MAX_PAYLOAD);
        assert!(!xz(&bomb, &mut Vec::new()));
    }
}
