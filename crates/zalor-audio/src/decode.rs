//! Decoded audio and the decoders.

use crate::format::{Format, detect};
use crate::{aac, ogg_opus};

/// Why a file could not be decoded.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// A format with no decoder in zalor (AMR, Ogg Vorbis, HE-AAC, ...).
    #[error("{} audio cannot be played in zalor yet", .0.name())]
    Unsupported(Format),
    #[error("the audio is damaged: {0}")]
    Damaged(&'static str),
}

/// Decoded audio: interleaved samples in -1.0..=1.0.
#[derive(Clone, Debug, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Pcm {
    /// Sample frames (one sample per channel).
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// The length in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        if self.rate == 0 {
            return 0;
        }
        u64::try_from(self.frames()).unwrap_or(u64::MAX) * 1000 / u64::from(self.rate)
    }
}

/// The most samples one file decodes to (about twenty minutes of stereo, 400 MB of memory).
/// A small file can hold days of near-silence; longer ones go to the system's player.
pub(crate) const MAX_PCM_SAMPLES: usize = 100_000_000;

/// Decodes `bytes`, whatever the format is.
pub fn decode(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    // Somebody else's file: a panic (an overflow is one) is a damaged file.
    zalo_redact::catching(|| by_format(bytes))
        .unwrap_or(Err(DecodeError::Damaged("unreadable file")))
}

fn by_format(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    match detect(bytes) {
        Format::Wav => wav(bytes),
        Format::Mp3 => mp3(bytes),
        Format::Aac => aac::adts(bytes),
        Format::Mp4 => aac::m4a(bytes),
        Format::Ogg => ogg_opus::decode(bytes),
        other => Err(DecodeError::Unsupported(other)),
    }
}

fn mp3(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    // Counted before decoding: walking the frames allocates nothing.
    let samples: usize = nanomp3::frames(bytes)
        .map(|f| f.samples * usize::from(f.channels.num()))
        .try_fold(0_usize, |sum, n| {
            sum.checked_add(n).filter(|sum| *sum <= MAX_PCM_SAMPLES)
        })
        .ok_or(DecodeError::Unsupported(Format::Mp3))?;
    if samples == 0 {
        return Err(DecodeError::Damaged("no MP3 frames"));
    }
    let decoded = nanomp3::decode_all::<f32>(bytes);
    let channels = decoded
        .channels
        .ok_or(DecodeError::Damaged("no MP3 frames"))?;
    let channels = u16::from(channels.num());
    if decoded.samples.is_empty() || decoded.sample_rate == 0 {
        return Err(DecodeError::Damaged("no MP3 frames"));
    }
    Ok(Pcm {
        rate: decoded.sample_rate,
        channels,
        samples: decoded.samples,
    })
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// RIFF/WAVE with 8, 16, 24 or 32-bit integer or 32-bit float samples.
#[expect(
    clippy::cast_precision_loss,
    reason = "24 and 32-bit samples are scaled to -1.0..1.0"
)]
fn wav(b: &[u8]) -> Result<Pcm, DecodeError> {
    let bad = DecodeError::Damaged("bad WAV header");
    let mut at = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = le32(b, at + 4).ok_or(DecodeError::Damaged("bad WAV chunk"))? as usize;
        let body = at + 8;
        if id == b"fmt " {
            fmt = Some((
                le16(b, body).ok_or(DecodeError::Damaged("bad WAV format"))?,
                le16(b, body + 2).ok_or(DecodeError::Damaged("bad WAV format"))?,
                le32(b, body + 4).ok_or(DecodeError::Damaged("bad WAV format"))?,
                le16(b, body + 14).ok_or(DecodeError::Damaged("bad WAV format"))?,
            ));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = fmt.ok_or(bad)?;
            let end = (body + len).min(b.len());
            let data = &b[body..end];
            if channels == 0 || rate == 0 {
                return Err(DecodeError::Damaged("bad WAV format"));
            }
            let samples: Vec<f32> = match (tag, bits) {
                (1, 8) => data
                    .iter()
                    .map(|s| (f32::from(*s) - 128.0) / 128.0)
                    .collect(),
                (1, 16) => data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
                    .collect(),
                (1, 24) => data
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| {
                        let v = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                        v as f32 / 8_388_608.0
                    })
                    .collect(),
                (1, 32) => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
                    .collect(),
                (3, 32) => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect(),
                _ => return Err(DecodeError::Damaged("unsupported WAV sample format")),
            };
            return Ok(Pcm {
                rate,
                channels,
                samples,
            });
        }
        // Chunks are word-aligned.
        at = body + len + (len & 1);
    }
    Err(bad)
}

/// `bars` peak levels (0.0..=1.0) across `pcm`, for a waveform. The loudest bar is 1.0 unless
/// the audio is silent.
pub fn peaks(pcm: &Pcm, bars: usize) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    let frames = pcm.frames();
    let channels = usize::from(pcm.channels.max(1));
    let mut out = vec![0.0_f32; bars];
    if frames == 0 {
        return out;
    }
    for (bar, peak) in out.iter_mut().enumerate() {
        let from = bar * frames / bars;
        let to = ((bar + 1) * frames / bars).max(from + 1).min(frames);
        for frame in from..to {
            for c in 0..channels {
                *peak = peak.max(pcm.samples[frame * channels + c].abs());
            }
        }
    }
    let loudest = out.iter().copied().fold(0.0_f32, f32::max);
    if loudest > 0.0 {
        for p in &mut out {
            *p /= loudest;
        }
    }
    out
}

#[cfg(test)]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "tone checks on small sample counts"
)]
mod tests {
    use super::*;

    /// A 16-bit PCM WAV file.
    pub(crate) fn wav_bytes(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data_len = u32::try_from(samples.len() * 2).unwrap();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn decodes_wav() {
        let bytes = wav_bytes(8000, 1, &[0, 16384, -16384, 32767]);
        let pcm = decode(&bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (8000, 1));
        assert_eq!(pcm.samples.len(), 4);
        assert!((pcm.samples[1] - 0.5).abs() < 1e-4);
        assert!((pcm.samples[2] + 0.5).abs() < 1e-4);
        assert_eq!(pcm.duration_ms(), 0);
        let long = wav_bytes(8000, 2, &vec![0; 16000]);
        assert_eq!(decode(&long).unwrap().duration_ms(), 1000);
    }

    #[test]
    fn decodes_mp3_frames() {
        // Eight silent MPEG-1 layer III frames: 128 kbps, 44.1 kHz, stereo, 417 bytes each.
        let mut bytes = Vec::new();
        for _ in 0..8 {
            bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            bytes.extend_from_slice(&[0; 413]);
        }
        let pcm = decode(&bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (44_100, 2));
        // 1152 frames per MPEG-1 layer III frame.
        assert!(pcm.frames() >= 1152 * 6, "{}", pcm.frames());
        assert!(pcm.samples.iter().all(|s| s.abs() < 1e-3));
        assert!(matches!(
            decode(&[0xFF, 0xFB, 0x90, 0x00, 0, 0]),
            Err(DecodeError::Damaged(_))
        ));
    }

    #[test]
    fn wav_chunks_before_data_are_skipped() {
        let mut bytes = wav_bytes(8000, 1, &[1000, 2000]);
        // A LIST chunk (odd length, padded) between fmt and data.
        let data_at = bytes.windows(4).position(|w| w == b"data").unwrap();
        let mut extra = Vec::new();
        extra.extend_from_slice(b"LIST");
        extra.extend_from_slice(&3u32.to_le_bytes());
        extra.extend_from_slice(&[1, 2, 3, 0]);
        bytes.splice(data_at..data_at, extra);
        let pcm = decode(&bytes).unwrap();
        assert_eq!(pcm.samples.len(), 2);
    }

    #[test]
    fn damaged_and_unsupported_files_are_refused() {
        assert_eq!(
            decode(b"RIFF\0\0\0\0WAVE"),
            Err(DecodeError::Damaged("bad WAV header"))
        );
        assert!(matches!(
            decode(&[0xFF, 0xF1, 0x50, 0x80, 0, 0]),
            Err(DecodeError::Damaged(_))
        ));
        // No permissive AMR decoder exists: it stays on the system's player.
        assert_eq!(
            decode(b"#!AMR\n"),
            Err(DecodeError::Unsupported(Format::Amr))
        );
        assert_eq!(
            decode(b"nothing"),
            Err(DecodeError::Unsupported(Format::Unknown))
        );
        assert!(matches!(decode(b"OggS...."), Err(DecodeError::Damaged(_))));
        assert!(matches!(
            decode(b"\0\0\0\x20ftypM4A \0\0\0\0"),
            Err(DecodeError::Damaged(_) | DecodeError::Unsupported(_))
        ));
        // An Ogg file that is not Opus (Vorbis) is unsupported, not damaged.
        let mut vorbis = Vec::new();
        {
            let mut w = ogg::PacketWriter::new(&mut vorbis);
            w.write_packet(
                b"\x01vorbis-not-opus-header".to_vec(),
                1,
                ogg::PacketWriteEndInfo::EndPage,
                0,
            )
            .unwrap();
        }
        assert_eq!(decode(&vorbis), Err(DecodeError::Unsupported(Format::Ogg)));
        let err = DecodeError::Unsupported(Format::Ogg);
        assert_eq!(err.to_string(), "Ogg audio cannot be played in zalor yet");
    }

    /// Mean absolute value and the number of sign changes: a 440 Hz tone is loud and crosses
    /// zero about 880 times a second.
    fn tone_stats(pcm: &Pcm) -> (f32, usize) {
        let ch = usize::from(pcm.channels);
        let mono: Vec<f32> = pcm.samples.chunks(ch).map(|f| f[0]).collect();
        let mean = mono.iter().map(|s| s.abs()).sum::<f32>() / mono.len() as f32;
        let crossings = mono.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
        (mean, crossings)
    }

    #[test]
    fn decodes_adts_aac() {
        let bytes = include_bytes!("../tests/fixtures/tone.aac");
        assert_eq!(detect(bytes), Format::Aac);
        let pcm = decode(bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (16_000, 1));
        // Half a second, within a frame or two of encoder padding.
        assert!(
            (pcm.duration_ms() as i64 - 500).abs() < 140,
            "{}",
            pcm.duration_ms()
        );
        let (mean, crossings) = tone_stats(&pcm);
        assert!(mean > 0.04, "{mean}");
        let hz = crossings as f32 / 2.0 / (pcm.frames() as f32 / 16_000.0);
        assert!((hz - 440.0).abs() < 60.0, "{hz}");
    }

    #[test]
    fn decodes_m4a_aac() {
        let bytes = include_bytes!("../tests/fixtures/tone.m4a");
        assert_eq!(detect(bytes), Format::Mp4);
        let pcm = decode(bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (16_000, 1));
        assert!(
            (pcm.duration_ms() as i64 - 500).abs() < 140,
            "{}",
            pcm.duration_ms()
        );
        let (mean, _) = tone_stats(&pcm);
        assert!(mean > 0.04, "{mean}");
        // The same audio as ADTS and as M4A decodes to the same length (give or take priming).
        let adts = decode(include_bytes!("../tests/fixtures/tone.aac")).unwrap();
        assert!(adts.frames().abs_diff(pcm.frames()) < 2200);
    }

    #[test]
    fn truncated_aac_still_plays_what_is_there() {
        let bytes = include_bytes!("../tests/fixtures/tone.aac");
        let pcm = decode(&bytes[..bytes.len() / 2]).unwrap();
        assert!(pcm.duration_ms() > 100);
    }

    /// An Ogg Opus file: a 440 Hz tone, mono, 48 kHz, 20 ms packets, pre-skip 312.
    fn ogg_opus_bytes(pre_skip: u16, channels: u8) -> Vec<u8> {
        use ogg::{PacketWriteEndInfo, PacketWriter};
        use opus_pure::{Application, MAX_PACKET_BYTES, OpusEncoder};
        let ch = usize::from(channels);
        let mut enc = OpusEncoder::new(48_000, ch, Application::Voip).unwrap();
        let mut out = Vec::new();
        {
            let mut w = PacketWriter::new(&mut out);
            let mut head = b"OpusHead".to_vec();
            head.extend_from_slice(&[1, channels]);
            head.extend_from_slice(&pre_skip.to_le_bytes());
            head.extend_from_slice(&48_000u32.to_le_bytes());
            head.extend_from_slice(&0i16.to_le_bytes());
            head.push(0);
            w.write_packet(head, 7, PacketWriteEndInfo::EndPage, 0)
                .unwrap();
            w.write_packet(
                b"OpusTags\x04\0\0\0test\0\0\0\0".to_vec(),
                7,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .unwrap();
            let frames = 25; // 0.5 s
            let mut t = 0usize;
            for i in 0..frames {
                let mut pcm = Vec::with_capacity(960 * ch);
                for _ in 0..960 {
                    let v = (f64::from(u32::try_from(t).unwrap()) * 440.0 * std::f64::consts::TAU
                        / 48_000.0)
                        .sin()
                        * 12_000.0;
                    for _ in 0..ch {
                        pcm.push(v as i16);
                    }
                    t += 1;
                }
                let mut buf = vec![0u8; MAX_PACKET_BYTES];
                let n = enc.encode_s16(&pcm, 960, &mut buf).unwrap();
                let end = if i + 1 == frames {
                    PacketWriteEndInfo::EndStream
                } else {
                    PacketWriteEndInfo::NormalPacket
                };
                w.write_packet(buf[..n].to_vec(), 7, end, u64::try_from(t).unwrap())
                    .unwrap();
            }
        }
        out
    }

    #[test]
    fn decodes_ogg_opus() {
        let bytes = ogg_opus_bytes(312, 1);
        assert_eq!(detect(&bytes), Format::Ogg);
        let pcm = decode(&bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (48_000, 1));
        // 25 packets of 960 minus the pre-skip.
        assert_eq!(pcm.frames(), 25 * 960 - 312);
        let (mean, crossings) = tone_stats(&pcm);
        assert!(mean > 0.1, "{mean}");
        let hz = crossings as f32 / 2.0 / (pcm.frames() as f32 / 48_000.0);
        assert!((hz - 440.0).abs() < 40.0, "{hz}");
        let stereo = decode(&ogg_opus_bytes(0, 2)).unwrap();
        assert_eq!((stereo.rate, stereo.channels), (48_000, 2));
        assert_eq!(stereo.frames(), 25 * 960);
    }

    #[test]
    fn peaks_are_normalised() {
        let pcm = Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.0, 0.1, 0.0, -0.4, 0.2, 0.0, 0.0, 0.0],
        };
        let p = peaks(&pcm, 4);
        assert_eq!(p.len(), 4);
        assert!((p[1] - 1.0).abs() < 1e-6);
        assert!((p[0] - 0.25).abs() < 1e-6);
        assert!((p[2] - 0.5).abs() < 1e-6);
        assert!(p[3].abs() < f32::EPSILON);
        let silent = Pcm {
            rate: 1000,
            channels: 1,
            samples: vec![0.0; 10],
        };
        assert!(peaks(&silent, 3).iter().all(|p| p.abs() < f32::EPSILON));
        assert!(peaks(&pcm, 0).is_empty());
    }
}
