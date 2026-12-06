//! Decoded audio and the decoders.

use crate::format::{Format, detect};

/// Why a file could not be decoded.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// A format with no decoder in zalor yet (AAC, AMR, Opus in Ogg, ...).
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

/// Decodes `bytes`, whatever the format is.
pub fn decode(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    match detect(bytes) {
        Format::Wav => wav(bytes),
        Format::Mp3 => mp3(bytes),
        other => Err(DecodeError::Unsupported(other)),
    }
}

fn mp3(bytes: &[u8]) -> Result<Pcm, DecodeError> {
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
                    .chunks_exact(2)
                    .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
                    .collect(),
                (1, 24) => data
                    .chunks_exact(3)
                    .map(|c| {
                        let v = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                        v as f32 / 8_388_608.0
                    })
                    .collect(),
                (1, 32) => data
                    .chunks_exact(4)
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
                    .collect(),
                (3, 32) => data
                    .chunks_exact(4)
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
        assert_eq!(
            decode(&[0xFF, 0xF1, 0x50, 0x80, 0, 0]),
            Err(DecodeError::Unsupported(Format::Aac))
        );
        assert_eq!(
            decode(b"#!AMR\n"),
            Err(DecodeError::Unsupported(Format::Amr))
        );
        assert_eq!(
            decode(b"nothing"),
            Err(DecodeError::Unsupported(Format::Unknown))
        );
        let err = decode(b"OggS....").unwrap_err();
        assert_eq!(err.to_string(), "Ogg audio cannot be played in zalor yet");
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
