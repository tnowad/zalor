//! Decompression with a limit on what comes out, so that a small file cannot fill the memory.

use std::io::Write;

/// The most a backup's payload may unpack to, however much memory there is. It is held in
/// memory, so [`memory_budget`] lowers this to what the device has free.
#[cfg(all(target_pointer_width = "64", not(target_os = "android")))]
pub const MAX_PAYLOAD: u64 = 4 << 30;
#[cfg(not(all(target_pointer_width = "64", not(target_os = "android"))))]
pub const MAX_PAYLOAD: u64 = 1 << 30;

/// What a small file may always unpack to.
const FLOOR: u64 = 256 << 20;
/// How much larger than the file a payload may be: databases shrink some ten times, a file
/// made to fill the memory thousands.
const RATIO: u64 = 200;

/// What is taken for the free memory where the system does not say (Windows, macOS).
const UNKNOWN_BUDGET: u64 = 2 << 30;

/// The most a payload may unpack to now. Reading it takes about three times its size at the
/// peak (the file, its decrypted copy, the unpacked databases and the messages read from them),
/// so a third of the free memory, where the system says how much that is.
pub fn memory_budget() -> u64 {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok();
    budget(meminfo.as_deref().and_then(available))
}

fn budget(free: Option<u64>) -> u64 {
    free.map_or(UNKNOWN_BUDGET, |free| free / 3)
        .clamp(FLOOR, MAX_PAYLOAD)
}

/// `MemAvailable` of `/proc/meminfo`, in bytes.
fn available(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib.saturating_mul(1024))
}

/// The most `packed` bytes may unpack to.
fn limit(packed: usize) -> u64 {
    (packed as u64)
        .saturating_mul(RATIO)
        .clamp(FLOOR, MAX_PAYLOAD)
}

/// A writer that stops at its limit.
struct Capped<'a>(&'a mut Vec<u8>, u64);

impl Write for Capped<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if (self.0.len() + buf.len()) as u64 > self.1 {
            return Err(std::io::Error::other("the payload is too large"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An `.lzma` stream into `out`, at most `budget` bytes.
pub fn lzma(mut data: &[u8], out: &mut Vec<u8>, budget: u64) -> bool {
    let max = limit(data.len()).min(budget);
    let options = lzma_rs::decompress::Options {
        memlimit: usize::try_from(max).ok(),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(&mut data, &mut Capped(out, max), &options).is_ok()
}

/// An `.xz` stream into `out`. The decoder keeps a whole block in memory before it writes it,
/// so the sizes the chunks declare are added up first.
pub fn xz(mut data: &[u8], out: &mut Vec<u8>, budget: u64) -> bool {
    let max = limit(data.len()).min(budget);
    xz_size(data).is_some_and(|size| size <= max)
        && lzma_rs::xz_decompress(&mut data, &mut Capped(out, max)).is_ok()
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
    fn the_limit_grows_with_the_file_up_to_the_most() {
        assert_eq!(limit(4096), FLOOR);
        assert_eq!(limit(100 << 20), (200 * (100_u64 << 20)).min(MAX_PAYLOAD));
        assert_eq!(limit(usize::MAX), MAX_PAYLOAD);
    }

    #[test]
    fn the_budget_follows_the_free_memory() {
        let meminfo = "MemTotal:       16000000 kB\nMemAvailable:    9000000 kB\n";
        assert_eq!(available(meminfo), Some(9_000_000 * 1024));
        assert_eq!(budget(available(meminfo)), 3_000_000 * 1024);
        assert_eq!(budget(Some(0)), FLOOR);
        assert_eq!(budget(Some(u64::MAX)), MAX_PAYLOAD);
        assert_eq!(budget(None), UNKNOWN_BUDGET.min(MAX_PAYLOAD));
    }

    #[test]
    fn declared_sizes_are_added_up_and_a_bomb_is_refused() {
        let text = vec![7_u8; 300_000];
        let mut packed = Vec::new();
        lzma_rs::xz_compress(&mut &text[..], &mut packed).unwrap();
        assert_eq!(xz_size(&packed), Some(text.len() as u64));
        let mut out = Vec::new();
        assert!(xz(&packed, &mut out, MAX_PAYLOAD));
        assert!(!xz(&packed, &mut Vec::new(), 299_999), "over the budget");
        assert_eq!(out, text);
        // 5000 chunks of 2 MiB each, a handful of bytes apiece.
        let mut bomb = b"\xfd7zXZ\0\0\0\0\0\0\0".to_vec();
        bomb.extend_from_slice(&[2, 0, 0x21, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        for _ in 0..5000 {
            bomb.extend_from_slice(&[0xff, 0xff, 0xff, 0, 0, 0x5d, 0]);
        }
        assert!(xz_size(&bomb).unwrap() > limit(bomb.len()));
        assert!(!xz(&bomb, &mut Vec::new(), MAX_PAYLOAD));
    }
}
