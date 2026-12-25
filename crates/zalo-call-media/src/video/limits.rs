//! What a stream may ask the H.264 decoder for. The video of a stranger reaches `OpenH264`, which
//! allocates its picture buffers from what the stream's sequence parameter sets claim, so those
//! are read here first and a stream over a limit never gets that far.
//!
//! Generous enough for phone video: 4K either way up (3840x2160, 2160x3840, 4096x2160) with a
//! few reference pictures, 1080p with all sixteen. That bounds the decoder's own pictures to
//! about 150 MB.

/// Longest side of a picture, in pixels.
pub const MAX_SIDE: u32 = 4096;
/// Most macroblocks (16x16 pixels) in a picture: the frame size of H.264 level 5.2.
const MAX_MBS: u64 = 36_864;
/// Most reference pictures (the standard's own limit).
const MAX_REFS: u64 = 16;
/// Most macroblocks in all reference pictures together: H.264 level 5.2.
const MAX_DPB_MBS: u64 = 184_320;

/// Whether a picture of this size may be decoded.
#[must_use]
pub fn size_allowed(width: u32, height: u32) -> bool {
    let mbs = u64::from(width.div_ceil(16)) * u64::from(height.div_ceil(16));
    width <= MAX_SIDE && height <= MAX_SIDE && mbs <= MAX_MBS
}

/// Whether every sequence parameter set in `annexb` is within the limits. One that cannot be
/// read is over them: what it asks for is unknown.
#[must_use]
pub fn stream_allowed(annexb: &[u8]) -> bool {
    let mut rest = annexb;
    while let Some(at) = rest.windows(3).position(|w| w == [0, 0, 1]) {
        rest = &rest[at + 3..];
        let end = rest
            .windows(3)
            .position(|w| w == [0, 0, 1])
            .unwrap_or(rest.len());
        if !nal_allowed(&rest[..end]) {
            return false;
        }
    }
    true
}

/// [`stream_allowed`] for one NAL unit, header byte first. Only parameter sets (7, and 15 of
/// scalable streams) are looked at.
#[must_use]
pub fn nal_allowed(nal: &[u8]) -> bool {
    match nal.first() {
        Some(header) if matches!(header & 0x1f, 7 | 15) => {
            sps(&nal[1..]).is_some_and(|s| s.allowed())
        }
        _ => true,
    }
}

struct Sps {
    width_mbs: u64,
    height_mbs: u64,
    refs: u64,
}

impl Sps {
    fn allowed(&self) -> bool {
        let side = u64::from(MAX_SIDE / 16);
        if self.width_mbs > side || self.height_mbs > side || self.refs > MAX_REFS {
            return false;
        }
        let mbs = self.width_mbs * self.height_mbs;
        mbs <= MAX_MBS && mbs * self.refs.max(1) <= MAX_DPB_MBS
    }
}

/// The bits of a NAL unit, without its emulation prevention bytes.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(payload: &[u8]) -> Self {
        // The fields read here end long before this.
        let mut bytes = Vec::new();
        let mut zeros = 0;
        for &b in payload.iter().take(4096) {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            bytes.push(b);
        }
        Self { bytes, at: 0 }
    }

    fn bit(&mut self) -> Option<u64> {
        let byte = *self.bytes.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u64::from(bit))
    }

    fn take(&mut self, n: u32) -> Option<u64> {
        (0..n).try_fold(0, |v, _| Some((v << 1) | self.bit()?))
    }

    /// Exp-Golomb, unsigned.
    fn ue(&mut self) -> Option<u64> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 32 {
                return None;
            }
        }
        Some((1u64 << zeros) - 1 + self.take(zeros)?)
    }

    /// Exp-Golomb, signed.
    fn se(&mut self) -> Option<i64> {
        let v = i64::try_from(self.ue()?).ok()?;
        Some(if v % 2 == 0 { -(v / 2) } else { v / 2 + 1 })
    }
}

/// The fields of a sequence parameter set up to the picture size (H.264 7.3.2.1.1).
fn sps(payload: &[u8]) -> Option<Sps> {
    let mut b = Bits::new(payload);
    let profile = b.take(8)?;
    b.take(16)?; // constraint flags, level
    b.ue()?; // id
    if matches!(
        profile,
        44 | 83 | 86 | 100 | 110 | 118 | 122 | 128 | 134 | 135 | 138 | 139 | 244
    ) {
        let chroma = b.ue()?;
        if chroma == 3 {
            b.bit()?;
        }
        b.ue()?; // luma depth
        b.ue()?; // chroma depth
        b.bit()?;
        if b.bit()? == 1 {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if b.bit()? == 1 {
                    scaling_list(&mut b, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    b.ue()?; // log2_max_frame_num
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        1 => {
            b.bit()?;
            b.se()?;
            b.se()?;
            let cycle = b.ue()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                b.se()?;
            }
        }
        _ => {}
    }
    let refs = b.ue()?;
    b.bit()?; // gaps allowed
    let width_mbs = b.ue()? + 1;
    let map_units = b.ue()? + 1;
    let frames_only = b.bit()?;
    Some(Sps {
        width_mbs,
        height_mbs: map_units * (2 - frames_only),
        refs,
    })
}

fn scaling_list(b: &mut Bits, size: u32) -> Option<()> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + b.se()?).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// Parameter sets made to order, for this crate's and the player's tests.
#[doc(hidden)]
pub mod testing {
    /// A Baseline sequence parameter set NAL (header byte first) claiming a picture of
    /// `width` by `height` pixels (rounded up to 16) with `refs` reference pictures.
    #[must_use]
    pub fn sps_nal(width: u32, height: u32, refs: u32) -> Vec<u8> {
        let mut bits = Vec::new();
        let fixed = |bits: &mut Vec<u8>, v: u64, n: u32| {
            bits.extend((0..n).rev().map(|i| u8::from((v >> i) & 1 == 1)));
        };
        let ue = |bits: &mut Vec<u8>, v: u32| {
            let code = u64::from(v) + 1;
            let len = 64 - code.leading_zeros();
            fixed(bits, 0, len - 1);
            fixed(bits, code, len);
        };
        fixed(&mut bits, 66, 8);
        fixed(&mut bits, 0, 8);
        fixed(&mut bits, 52, 8);
        ue(&mut bits, 0); // id
        ue(&mut bits, 0); // log2_max_frame_num
        ue(&mut bits, 2); // order count type
        ue(&mut bits, refs);
        fixed(&mut bits, 0, 1);
        ue(&mut bits, width.div_ceil(16) - 1);
        ue(&mut bits, height.div_ceil(16) - 1);
        // Frames only, direct inference, no cropping, no VUI, then the stop bit.
        fixed(&mut bits, 0b11001, 5);
        let mut nal = vec![0x67];
        let mut zeros = 0;
        for chunk in bits.chunks(8) {
            let byte = (0..8).fold(0, |v, i| (v << 1) | chunk.get(i).copied().unwrap_or(0));
            if zeros >= 2 && byte <= 3 {
                nal.push(3);
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            nal.push(byte);
        }
        nal
    }
}

#[cfg(test)]
mod tests {
    use super::testing::sps_nal;
    use super::*;

    fn stream(nal: &[u8]) -> Vec<u8> {
        [&[0, 0, 0, 1][..], nal].concat()
    }

    #[test]
    fn phone_video_is_allowed() {
        for (w, h, refs) in [
            (3840, 2160, 4),
            (2160, 3840, 4),
            (4096, 2160, 5),
            (1920, 1080, 16),
            (176, 144, 1),
        ] {
            assert!(size_allowed(w, h), "{w}x{h}");
            assert!(stream_allowed(&stream(&sps_nal(w, h, refs))), "{w}x{h}");
        }
    }

    #[test]
    fn what_asks_for_too_much_is_refused() {
        for (w, h, refs) in [
            (8192, 8192, 1),
            (4112, 16, 1),
            (16, 4112, 1),
            (4096, 4096, 1),
            (3840, 2160, 16),
            (640, 480, 17),
            (1 << 20, 1 << 20, 1),
        ] {
            assert!(
                !stream_allowed(&stream(&sps_nal(w, h, refs))),
                "{w}x{h} {refs}"
            );
        }
        // Behind an ordinary one, and cut short.
        let two = [
            stream(&sps_nal(640, 480, 1)),
            stream(&sps_nal(8192, 8192, 1)),
        ]
        .concat();
        assert!(!stream_allowed(&two));
        assert!(!stream_allowed(&stream(&sps_nal(640, 480, 1)[..3])));
        assert!(!size_allowed(8192, 8192));
    }

    /// What the encoder of calls (and so of a zalor peer) writes is read.
    #[test]
    fn the_encoders_own_streams_are_allowed() {
        use crate::video::{EncoderSettings, H264Encoder, I420Frame};
        for (width, height) in [(320, 240), (1280, 720)] {
            let mut encoder = H264Encoder::new(EncoderSettings {
                width,
                height,
                fps: 15,
                bitrate_bps: 500_000,
            })
            .unwrap();
            let out = encoder.encode(&I420Frame::new(width, height), true);
            assert!(stream_allowed(&out.unwrap().unwrap().data));
        }
    }
}
