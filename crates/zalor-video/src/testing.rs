//! Sample clips for tests (feature `testing`): a tiny H.264 + AAC MP4 built in memory. The
//! pictures are encoded by `OpenH264` and muxed by the `mp4` writer; the sound is the ADTS tone
//! fixture of `zalor-audio` re-wrapped. Picture `n` is a flat grey of luma `40 + 8 n`, so a test
//! can tell which one it is looking at.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use bytes::Bytes;
use mp4::{
    AacConfig, AudioObjectType, AvcConfig, ChannelConfig, MediaConfig, Mp4Config, Mp4Sample,
    Mp4Writer, SampleFreqIndex, TrackConfig, TrackType,
};
use zalo_call_media::video::{EncoderSettings, H264Encoder, I420Frame};

/// The picture size of the sample clips.
pub const WIDTH: u32 = 64;
pub const HEIGHT: u32 = 48;

const ADTS_TONE: &[u8] = include_bytes!("../../zalor-audio/tests/fixtures/tone.aac");
/// An H.264 High profile clip with B-frames (x264), 64x48, 16 pictures at 20 fps, picture `n`
/// has luma `16 + 12 n`; with AAC sound.
pub const BFRAMES_MP4: &[u8] = include_bytes!("../tests/fixtures/bframes.mp4");

/// The luma of picture `n` of a sample clip.
pub fn luma_of(n: u32) -> u8 {
    u8::try_from(40 + 8 * n).unwrap_or(255)
}

/// The picture number a grey picture shows (the inverse of [`luma_of`]).
pub fn picture_number(luma: u8) -> u32 {
    (u32::from(luma).saturating_sub(40) + 4) / 8
}

/// [`picture_number`] of a grey pixel after the conversion to RGB (limited range to full).
pub fn picture_number_of_rgb(grey: u8) -> u32 {
    let luma = (u32::from(grey) * 219 + 127) / 255 + 16;
    picture_number(u8::try_from(luma).unwrap_or(255))
}

/// The NAL units of an Annex-B buffer.
fn nal_units(annexb: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= annexb.len() {
        if annexb[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &s)| {
            let mut end = starts.get(n + 1).map_or(annexb.len(), |next| next - 3);
            while end > s && annexb[end - 1] == 0 {
                end -= 1;
            }
            &annexb[s..end]
        })
        .collect()
}

/// The raw AAC frames of an ADTS file.
fn adts_frames(adts: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 7 <= adts.len() && adts[at] == 0xFF {
        let header = if adts[at + 1] & 1 == 0 { 9 } else { 7 };
        let len = (usize::from(adts[at + 3] & 3) << 11)
            | (usize::from(adts[at + 4]) << 3)
            | usize::from(adts[at + 5] >> 5);
        if len < header || at + len > adts.len() {
            break;
        }
        out.push(&adts[at + header..at + len]);
        at += len;
    }
    out
}

/// An MP4 of `frames` pictures at `fps` with a key frame every `gop`, and (with `audio`) the
/// sound track: the 16 kHz mono AAC tone.
pub fn sample_clip(frames: u32, fps: u32, gop: u32, audio: bool) -> Vec<u8> {
    let mut enc = H264Encoder::new(EncoderSettings {
        width: WIDTH,
        height: HEIGHT,
        fps,
        bitrate_bps: 4_000_000,
    })
    .expect("encoder");
    let mut sps = Vec::new();
    let mut pps = Vec::new();
    let mut samples: Vec<(Vec<u8>, bool)> = Vec::new();
    for n in 0..frames {
        let mut picture = I420Frame::new(WIDTH, HEIGHT);
        let (luma, cb, cr) = picture.planes_mut();
        luma.fill(luma_of(n));
        cb.fill(128);
        cr.fill(128);
        let encoded = enc
            .encode(&picture, n % gop == 0)
            .expect("encode")
            .expect("the encoder skipped a picture");
        let mut avcc = Vec::new();
        for nal in nal_units(&encoded.data) {
            match nal[0] & 0x1F {
                7 => sps = nal.to_vec(),
                8 => pps = nal.to_vec(),
                _ => {
                    avcc.extend_from_slice(&u32::try_from(nal.len()).unwrap().to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
            }
        }
        samples.push((avcc, encoded.key));
    }

    let mut w = Mp4Writer::write_start(
        Cursor::new(Vec::new()),
        &Mp4Config {
            major_brand: "isom".parse().unwrap(),
            minor_version: 512,
            compatible_brands: vec!["isom".parse().unwrap(), "avc1".parse().unwrap()],
            timescale: 1000,
        },
    )
    .expect("writer");
    w.add_track(&TrackConfig {
        track_type: TrackType::Video,
        timescale: 600,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig {
            width: u16::try_from(WIDTH).unwrap(),
            height: u16::try_from(HEIGHT).unwrap(),
            seq_param_set: sps,
            pic_param_set: pps,
        }),
    })
    .expect("video track");
    if audio {
        w.add_track(&TrackConfig {
            track_type: TrackType::Audio,
            timescale: 16_000,
            language: "und".into(),
            media_conf: MediaConfig::AacConfig(AacConfig {
                bitrate: 24_000,
                profile: AudioObjectType::AacLowComplexity,
                freq_index: SampleFreqIndex::Freq16000,
                chan_conf: ChannelConfig::Mono,
            }),
        })
        .expect("audio track");
    }
    let step = u64::from(600 / fps);
    for (n, (data, key)) in samples.into_iter().enumerate() {
        w.write_sample(
            1,
            &Mp4Sample {
                start_time: n as u64 * step,
                duration: u32::try_from(step).unwrap(),
                rendering_offset: 0,
                is_sync: key,
                bytes: Bytes::from(data),
            },
        )
        .expect("video sample");
    }
    if audio {
        for (n, frame) in adts_frames(ADTS_TONE).into_iter().enumerate() {
            w.write_sample(
                2,
                &Mp4Sample {
                    start_time: n as u64 * 1024,
                    duration: 1024,
                    rendering_offset: 0,
                    is_sync: true,
                    bytes: Bytes::from(frame.to_vec()),
                },
            )
            .expect("audio sample");
        }
    }
    w.write_end().expect("write end");
    w.into_writer().into_inner()
}

/// A file in the temp directory that goes away with the value.
#[derive(Debug)]
pub struct TempClip(PathBuf);

impl TempClip {
    pub fn new(bytes: &[u8]) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "zalor-video-test-{}-{}.mp4",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::write(&path, bytes).expect("write the test clip");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempClip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
