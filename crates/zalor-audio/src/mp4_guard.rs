//! A look at an MP4 file before the `mp4` crate reads it. That crate trusts the numbers in the
//! file: a box of size 0 inside another makes it loop for ever, a size or a count larger than the
//! file makes it allocate gigabytes (which aborts the app, and cannot be caught), and zeros
//! where it divides make it panic. A file that passes here has none of those.

use std::io::{Read, Seek, SeekFrom};

/// Boxes nested deeper than any real file's.
const MAX_DEPTH: u32 = 16;
/// Boxes in one file.
const MAX_BOXES: u32 = 50_000;
/// Samples of one track: over nine hours of video at 60 pictures a second.
pub const MAX_SAMPLES: u64 = 2_000_000;
/// The reader walks the sample tables again for every sample: the most steps that may add up
/// to for a file whose samples are all read in one go (a sound file). A video is read one
/// sample at a time, where the limit on the samples already keeps each walk short: a long one
/// adds up to far more steps than this and plays well.
pub(crate) const MAX_STEPS_AT_ONCE: u64 = 4_000_000_000;

struct Walk<'a, R> {
    file: &'a mut R,
    len: u64,
    boxes: u32,
    /// The most samples of a track, and the longest walk one of them takes.
    samples: u64,
    longest: u64,
}

type Checked = Result<(), &'static str>;

impl<R: Read + Seek> Walk<'_, R> {
    fn bytes<const N: usize>(&mut self, at: u64) -> Result<[u8; N], &'static str> {
        let mut out = [0; N];
        self.file
            .seek(SeekFrom::Start(at))
            .and_then(|_| self.file.read_exact(&mut out))
            .map_err(|_| "a box ends early")?;
        Ok(out)
    }

    fn u32(&mut self, at: u64) -> Result<u32, &'static str> {
        Ok(u32::from_be_bytes(self.bytes(at)?))
    }

    /// The boxes from `at` to `end`.
    fn boxes(&mut self, mut at: u64, end: u64, depth: u32) -> Checked {
        if depth > MAX_DEPTH {
            return Err("boxes nested too deeply");
        }
        while at < end {
            self.boxes += 1;
            if self.boxes > MAX_BOXES {
                return Err("too many boxes");
            }
            let mut size = u64::from(self.u32(at)?);
            let kind: [u8; 4] = self.bytes(at + 4)?;
            let mut header = 8;
            if size == 1 {
                size = u64::from_be_bytes(self.bytes(at + 8)?);
                header = 16;
            } else if size == 0 && depth == 0 {
                // The reader stops here.
                return Ok(());
            }
            if size < header || size > end - at {
                return Err("a box does not fit in what holds it");
            }
            self.one(kind, at + header, at + size, depth)?;
            at += size;
        }
        Ok(())
    }

    /// The count of a table whose entries are `each` bytes, after `before` bytes of the box.
    /// The reader goes through such a table from its start for a sample.
    fn table(&mut self, at: u64, end: u64, before: u64, each: u64) -> Result<u64, &'static str> {
        let count = self.indexed(at, end, before, each)?;
        self.longest = self.longest.max(count);
        Ok(count)
    }

    /// A table the reader only looks single entries up in.
    fn indexed(&mut self, at: u64, end: u64, before: u64, each: u64) -> Result<u64, &'static str> {
        let count = u64::from(self.u32(at + before)?);
        if count > MAX_SAMPLES || count * each > (end - at).saturating_sub(before + 4) {
            return Err("a table is larger than its box");
        }
        Ok(count)
    }

    /// What the box of `kind` holds, between `at` and `end`.
    fn one(&mut self, kind: [u8; 4], at: u64, end: u64, depth: u32) -> Checked {
        let body = end - at;
        let need = |n: u64| {
            if body < n {
                Err("a box is cut off")
            } else {
                Ok(())
            }
        };
        match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"edts" | b"udta"
            | b"mvex" | b"moof" | b"traf" | b"ilst" => self.boxes(at, end, depth + 1),
            b"meta" => {
                need(4)?;
                // With or without the version and flags, as the reader takes either.
                let skip = if self.u32(at)? == 0 { 4 } else { 0 };
                self.boxes(at + skip, end, depth + 1)
            }
            b"stsd" | b"dref" => {
                need(8)?;
                self.boxes(at + 8, end, depth + 1)
            }
            b"avc1" => {
                need(78)?;
                self.boxes(at + 78, end, depth + 1)
            }
            b"mp4a" => {
                need(28)?;
                self.boxes(at + 28, end, depth + 1)
            }
            // Fixed fields the reader subtracts from the size without looking.
            b"hdlr" => need(24),
            b"data" | b"ftyp" => need(8),
            b"mvhd" | b"mdhd" => {
                need(4)?;
                let wide = self.bytes::<1>(at)?[0] == 1;
                if self.u32(at + if wide { 20 } else { 12 })? == 0 {
                    return Err("a time scale of zero");
                }
                // The reader multiplies the length by a million.
                if wide && u64::from_be_bytes(self.bytes(at + 24)?) > u64::MAX / 1_000_000 {
                    return Err("a length out of range");
                }
                Ok(())
            }
            b"stts" | b"ctts" => {
                let count = self.table(at, end, 4, 8)?;
                let mut samples = 0u64;
                for i in 0..count {
                    samples += u64::from(self.u32(at + 8 + i * 8)?);
                    if samples > MAX_SAMPLES {
                        return Err("too many samples");
                    }
                }
                self.samples = self.samples.max(samples);
                Ok(())
            }
            b"stsc" => {
                let count = self.table(at, end, 4, 12)?;
                for i in 0..count {
                    let entry = at + 8 + i * 12;
                    let in_chunk = u64::from(self.u32(entry + 4)?);
                    if self.u32(entry)? == 0 || in_chunk == 0 {
                        return Err("an empty chunk");
                    }
                    self.longest = self.longest.max(in_chunk.min(MAX_SAMPLES));
                }
                Ok(())
            }
            b"stsz" => {
                need(12)?;
                self.samples = self
                    .samples
                    .max(u64::from(self.u32(at + 8)?).min(MAX_SAMPLES));
                if self.u32(at + 4)? == 0 {
                    let count = self.indexed(at, end, 8, 4)?;
                    for i in 0..count {
                        if u64::from(self.u32(at + 12 + i * 4)?) > self.len {
                            return Err("a sample larger than the file");
                        }
                    }
                } else if u64::from(self.u32(at + 4)?) > self.len
                    || u64::from(self.u32(at + 8)?) > MAX_SAMPLES
                {
                    return Err("samples larger than the file");
                }
                Ok(())
            }
            b"stco" | b"stss" => self.table(at, end, 4, 4).map(drop),
            b"co64" => self.table(at, end, 4, 8).map(drop),
            b"elst" => {
                need(4)?;
                let each = if self.bytes::<1>(at)?[0] == 1 { 20 } else { 12 };
                self.table(at, end, 4, each).map(drop)
            }
            // A fragmented file, which the reader cannot play anyway. Event messages (`emsg`)
            // belong to live streams, and the reader sizes them without looking.
            b"trun" | b"emsg" => Err("a fragmented file"),
            _ => Ok(()),
        }
    }
}

/// Refuses a file that the `mp4` crate cannot read safely. `len` is the file's length; the
/// reader is left anywhere. Returns how many steps reading every sample takes, for who does
/// that in one go (`MAX_STEPS_AT_ONCE`).
pub fn check_mp4(file: &mut (impl Read + Seek), len: u64) -> Result<u64, &'static str> {
    let mut walk = Walk {
        file,
        len,
        boxes: 0,
        samples: 0,
        longest: 0,
    };
    walk.boxes(0, len, 0)?;
    Ok(walk.samples.saturating_mul(walk.longest.min(walk.samples)))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn boxed(kind: [u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(&kind);
        out.extend_from_slice(body);
        out
    }

    /// The header of a video of `samples` pictures, each with its own composition offset, as
    /// phones write one with B-frames.
    fn long_video(samples: u32) -> Vec<u8> {
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
        let mut stsz = words(&[0, 0, samples]);
        stsz.extend(words(&vec![1; samples as usize]));
        let mut ctts = words(&[0, samples]);
        for _ in 0..samples {
            ctts.extend(words(&[1, 0]));
        }
        let mut stbl = boxed(*b"stsz", &stsz);
        stbl.extend(boxed(*b"ctts", &ctts));
        for kind in [b"stbl", b"minf", b"mdia", b"trak", b"moov"] {
            stbl = boxed(*kind, &stbl);
        }
        stbl
    }

    /// An hour of video at 30 pictures a second is not refused.
    #[test]
    fn a_long_video_passes() {
        let file = long_video(108_000);
        let steps = check_mp4(&mut Cursor::new(&file), file.len() as u64).unwrap();
        assert!(steps > MAX_STEPS_AT_ONCE);
    }
}
