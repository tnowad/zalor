//! An MP4 file opened for playback: what is in it and its encoded samples.

use std::fs::File;
use std::io::{BufReader, Seek};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use mp4::{MediaType, Mp4Reader, Mp4Track, TrackType};
use zalo_call_media::video::limits::{nal_allowed, size_allowed};

use crate::quicktime::View;

/// Why a clip cannot be played in the app.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ClipError {
    #[error("cannot open the video: {0}")]
    Open(String),
    #[error("the video is not an MP4 with an H.264 track")]
    NoVideo,
    /// Over [`zalo_call_media::video::limits`].
    #[error("the video is too large to play here")]
    TooLarge,
    #[error("the video is damaged: {0}")]
    Damaged(&'static str),
    #[error("the video decoder failed: {0}")]
    Decoder(String),
}

/// What the player shows about a clip.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_ms: u64,
    /// The sound is AAC-LC and will play; false means the picture plays silently.
    pub has_audio: bool,
}

/// Most samples a track may name: more than four hours of video at 60 pictures a second.
const MAX_SAMPLES: u32 = 1_000_000;
/// Largest sample: a whole 4K picture stored with little compression is well under this.
const MAX_SAMPLE_BYTES: u32 = 32 << 20;

/// Refuses sample tables that would make reading them allocate without bound, spin, or divide
/// by zero: every number in them is the sender's.
fn check_tables(reader: &Mp4Reader<BufReader<View>>, size: u64) -> Result<(), ClipError> {
    let bad = Err(ClipError::Damaged("bad sample tables"));
    for track in reader.tracks().values() {
        let stbl = &track.trak.mdia.minf.stbl;
        let count = stbl.stsz.sample_count;
        let timed: u64 = stbl
            .stts
            .entries
            .iter()
            .map(|e| u64::from(e.sample_count))
            .sum();
        let largest = if stbl.stsz.sample_size > 0 {
            stbl.stsz.sample_size
        } else {
            stbl.stsz.sample_sizes.iter().copied().max().unwrap_or(0)
        };
        if track.timescale() == 0
            || track.trak.mdia.mdhd.duration > u64::MAX / 1_000_000
            || count > MAX_SAMPLES
            || timed < u64::from(count)
            || u64::from(largest) > size
            || largest > MAX_SAMPLE_BYTES
            || stbl
                .stsc
                .entries
                .iter()
                .any(|e| e.first_chunk == 0 || e.samples_per_chunk == 0)
        {
            return bad;
        }
    }
    Ok(())
}

/// The quarter turns clockwise a track header asks for. Flips and odd angles are left alone.
fn turn_of(a: i32, b: i32, c: i32, d: i32) -> u8 {
    match (a.signum(), b.signum(), c.signum(), d.signum()) {
        (0, 1, -1, 0) => 1,
        (-1, 0, 0, -1) => 2,
        (0, -1, 1, 0) => 3,
        _ => 0,
    }
}

/// The RGBA picture of `width` by `height` turned by `turn` quarter turns clockwise.
pub fn upright(turn: u8, width: u32, height: u32, pixels: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let (w, h) = (width as usize, height as usize);
    if turn.is_multiple_of(4) || w == 0 || h == 0 || pixels.len() != w * h * 4 {
        return (width, height, pixels);
    }
    let (to_w, to_h) = if turn % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(pixels.len());
    for y in 0..to_h {
        for x in 0..to_w {
            let (from_x, from_y) = match turn % 4 {
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let at = (from_y * w + from_x) * 4;
            out.extend_from_slice(&pixels[at..at + 4]);
        }
    }
    let size = |v: usize| u32::try_from(v).unwrap_or(0);
    (size(to_w), size(to_h), out)
}

/// A clip being read on a thread of its own: a large or slow file's header does not hold up
/// the caller.
#[derive(Debug)]
pub struct Opening(Receiver<Result<Clip, ClipError>>);

impl Opening {
    /// Starts reading `path`; `wake` is called once it is done.
    pub fn start(path: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::channel();
        let path = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("zalor-video-open".into())
            .spawn(move || {
                let _ = tx.send(Clip::open(&path));
                wake();
            });
        if let Err(e) = spawned {
            log::warn!("video header thread: {e}");
        }
        Self(rx)
    }

    /// The clip, once; `None` while it is being read.
    pub fn take(&mut self) -> Option<Result<Clip, ClipError>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(ClipError::Open("the reader stopped".into())))
            }
        }
    }
}

/// Presentation times of one track's samples.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timeline {
    /// Presentation time of each sample in milliseconds, in decode order.
    pub pts_ms: Vec<u64>,
    /// Whether each sample is a key frame (all true when the file has no sync table).
    pub sync: Vec<bool>,
    /// Duration of the last sample in milliseconds.
    pub last_duration_ms: u64,
}

impl Timeline {
    /// Builds the sample tables of `track` (`stts`, `ctts`, `stss`).
    pub fn of(track: &Mp4Track) -> Self {
        let stbl = &track.trak.mdia.minf.stbl;
        let scale = u64::from(track.timescale().max(1));
        let count = stbl.stsz.sample_count as usize;
        let mut dts = Vec::with_capacity(count);
        let mut t = 0u64;
        let mut last_delta = 0u64;
        for e in &stbl.stts.entries {
            for _ in 0..e.sample_count {
                if dts.len() == count {
                    break;
                }
                dts.push(t);
                t += u64::from(e.sample_delta);
            }
            last_delta = u64::from(e.sample_delta);
        }
        dts.truncate(count);
        let mut pts: Vec<i64> = dts.iter().map(|d| i64::try_from(*d).unwrap_or(0)).collect();
        if let Some(ctts) = &stbl.ctts {
            let mut rest = pts.iter_mut();
            for e in &ctts.entries {
                // Never more steps than there are samples, whatever the entry claims.
                for p in rest.by_ref().take(e.sample_count as usize) {
                    *p = p.saturating_add(i64::from(e.sample_offset));
                }
            }
        }
        let sync = match &stbl.stss {
            Some(stss) => {
                let mut s = vec![false; pts.len()];
                for n in &stss.entries {
                    if let Some(slot) = (*n as usize).checked_sub(1).and_then(|i| s.get_mut(i)) {
                        *slot = true;
                    }
                }
                s
            }
            None => vec![true; pts.len()],
        };
        let to_ms = |v: i64| u64::try_from(v.max(0)).unwrap_or(0).saturating_mul(1000) / scale;
        Self {
            pts_ms: pts.into_iter().map(to_ms).collect(),
            sync,
            last_duration_ms: last_delta * 1000 / scale,
        }
    }

    pub fn len(&self) -> usize {
        self.pts_ms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pts_ms.is_empty()
    }

    /// The end of the track in milliseconds.
    pub fn end_ms(&self) -> u64 {
        self.pts_ms.iter().copied().max().unwrap_or(0) + self.last_duration_ms
    }

    /// The index (0-based) of the last key frame whose presentation time is `<= ms` in decode
    /// order, or the first sample.
    pub fn key_before(&self, ms: u64) -> usize {
        (0..self.len())
            .rev()
            .find(|&i| self.sync[i] && self.pts_ms[i] <= ms)
            .unwrap_or(0)
    }

    /// How many pictures a decoder that outputs in decode order must hold back to sort them into
    /// presentation order: the most samples decoded just before another that show after it.
    pub fn reorder_depth(&self) -> usize {
        (0..self.len())
            .map(|i| {
                self.pts_ms[i.saturating_sub(16)..i]
                    .iter()
                    .filter(|p| **p > self.pts_ms[i])
                    .count()
            })
            .max()
            .unwrap_or(0)
    }

    /// The first audio-style sample (0-based) at or after `ms`: samples are in time order.
    pub fn first_at(&self, ms: u64) -> usize {
        self.pts_ms
            .partition_point(|p| *p < ms)
            .min(self.len().saturating_sub(1))
    }
}

/// The video track's decoder configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoConfig {
    pub track_id: u32,
    /// Bytes of the length prefix in front of each NAL unit of a sample (1, 2 or 4).
    pub nal_length: usize,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

/// The audio track's decoder configuration (AAC-LC, `AudioSpecificConfig`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioConfig {
    pub track_id: u32,
    pub asc: [u8; 2],
}

pub struct Clip {
    reader: Mp4Reader<BufReader<View>>,
    /// Quarter turns clockwise a picture takes to stand upright (a phone held upright films
    /// sideways and says so in the header). `info` has the upright size.
    pub turn: u8,
    /// The size of the pictures as they are stored.
    pub coded: (u32, u32),
    pub info: ClipInfo,
    pub video: VideoConfig,
    pub video_times: Timeline,
    /// Subtracted from video presentation times so the first picture is at 0 (what an edit list
    /// does for streams with B-frames).
    pub video_origin_ms: u64,
    pub audio: Option<AudioConfig>,
    pub audio_times: Timeline,
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clip")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl Clip {
    pub fn open(path: &Path) -> Result<Self, ClipError> {
        let file = File::open(path).map_err(|e| ClipError::Open(e.to_string()))?;
        let size = file
            .metadata()
            .map_err(|e| ClipError::Open(e.to_string()))?
            .len();
        // The demuxer and the tables it reads come from outside: what it trusts is checked
        // first, and a file it still panics on is damaged.
        zalo_redact::catching(std::panic::AssertUnwindSafe(move || {
            let mut view = View::new(file, size).map_err(|e| ClipError::Open(e.to_string()))?;
            zalor_audio::check_mp4(&mut BufReader::new(&mut view), size)
                .map_err(ClipError::Damaged)?;
            view.rewind().map_err(|e| ClipError::Open(e.to_string()))?;
            let reader = Mp4Reader::read_header(BufReader::with_capacity(256 * 1024, view), size)
                .map_err(|_| ClipError::Damaged("bad MP4 header"))?;
            check_tables(&reader, size)?;
            Self::from_reader(reader)
        }))
        .unwrap_or(Err(ClipError::Damaged("bad MP4 header")))
    }

    fn from_reader(reader: Mp4Reader<BufReader<View>>) -> Result<Self, ClipError> {
        let (video, video_times, width, height, fps, turn) = {
            let track = reader
                .tracks()
                .values()
                .filter(|t| {
                    matches!(t.track_type(), Ok(TrackType::Video))
                        && matches!(t.media_type(), Ok(MediaType::H264))
                })
                .min_by_key(|t| t.track_id())
                .ok_or(ClipError::NoVideo)?;
            let avc = track
                .trak
                .mdia
                .minf
                .stbl
                .stsd
                .avc1
                .as_ref()
                .ok_or(ClipError::NoVideo)?;
            let config = VideoConfig {
                track_id: track.track_id(),
                nal_length: usize::from(avc.avcc.length_size_minus_one & 3) + 1,
                sps: track
                    .sequence_parameter_set()
                    .map_err(|_| ClipError::Damaged("no H.264 parameter sets"))?
                    .to_vec(),
                pps: track
                    .picture_parameter_set()
                    .map_err(|_| ClipError::Damaged("no H.264 parameter sets"))?
                    .to_vec(),
            };
            let times = Timeline::of(track);
            (
                config,
                times,
                u32::from(track.width()),
                u32::from(track.height()),
                track.frame_rate() as f32,
                {
                    let m = &track.trak.tkhd.matrix;
                    turn_of(m.a, m.b, m.c, m.d)
                },
            )
        };
        // Before any decoder sees the file: the size the header gives, and what its parameter
        // sets ask for. Those inside the samples are checked by the decoder itself.
        if !size_allowed(width, height) || !nal_allowed(&video.sps) {
            return Err(ClipError::TooLarge);
        }
        if video_times.is_empty() {
            return Err(ClipError::Damaged("no video samples"));
        }
        let audio_track = reader
            .tracks()
            .values()
            .filter(|t| matches!(t.media_type(), Ok(MediaType::AAC)))
            .min_by_key(|t| t.track_id());
        let (audio, audio_times) = match audio_track {
            Some(track) => match zalor_audio::audio_specific_config(track) {
                // Only AAC-LC plays; anything else keeps the picture and drops the sound.
                Ok(asc) if zalor_audio::AacFrameDecoder::from_config(&asc).is_ok() => (
                    Some(AudioConfig {
                        track_id: track.track_id(),
                        asc,
                    }),
                    Timeline::of(track),
                ),
                _ => (None, Timeline::default()),
            },
            None => (None, Timeline::default()),
        };
        let origin = video_times.pts_ms.iter().copied().min().unwrap_or(0);
        let duration_ms = video_times.end_ms().saturating_sub(origin);
        let coded = (width, height);
        let (width, height) = if turn % 2 == 1 {
            (height, width)
        } else {
            coded
        };
        let info = ClipInfo {
            width,
            height,
            fps,
            duration_ms: duration_ms.max(audio_times.end_ms()),
            has_audio: audio.is_some(),
        };
        Ok(Self {
            reader,
            turn,
            coded,
            info,
            video,
            video_times,
            video_origin_ms: origin,
            audio,
            audio_times,
        })
    }

    pub(crate) fn reader_ref(&self) -> &Mp4Reader<BufReader<View>> {
        &self.reader
    }

    /// The reader, for copying a track's description ([`crate::trim`]).
    pub(crate) fn reader(&mut self) -> &mut Mp4Reader<BufReader<View>> {
        &mut self.reader
    }

    /// One sample of the file; an error when it cannot be read. The reader panics on some
    /// tables that contradict each other, which is caught here (it only reads).
    pub(crate) fn read(&mut self, track: u32, id: u32) -> Result<Option<mp4::Mp4Sample>, ()> {
        let reader = std::panic::AssertUnwindSafe(&mut self.reader);
        match zalo_redact::catching(move || { reader }.0.read_sample(track, id)) {
            Ok(Ok(sample)) => Ok(sample),
            _ => Err(()),
        }
    }

    /// Video sample `index` (0-based, decode order) as Annex-B, with the parameter sets in front
    /// when `with_params` (the first sample a fresh decoder gets).
    pub fn video_sample(&mut self, index: usize, with_params: bool) -> Result<Vec<u8>, ClipError> {
        let id = u32::try_from(index + 1).map_err(|_| ClipError::Damaged("sample index"))?;
        let sample = self
            .read(self.video.track_id, id)
            .map_err(|()| ClipError::Damaged("cannot read a video sample"))?
            .ok_or(ClipError::Damaged("missing video sample"))?;
        let mut out = Vec::with_capacity(sample.bytes.len() + 64);
        if with_params {
            for ps in [&self.video.sps, &self.video.pps] {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(ps);
            }
        }
        let n = self.video.nal_length;
        let mut at = 0;
        let data = &sample.bytes[..];
        while at + n <= data.len() {
            let len = data[at..at + n]
                .iter()
                .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
            at += n;
            let end = at.saturating_add(len).min(data.len());
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&data[at..end]);
            at = end;
        }
        Ok(out)
    }

    /// Audio sample `index` (0-based): one raw AAC frame.
    pub fn audio_sample(&mut self, index: usize) -> Result<Vec<u8>, ClipError> {
        let track = self
            .audio
            .as_ref()
            .ok_or(ClipError::Damaged("no audio track"))?
            .track_id;
        let id = u32::try_from(index + 1).map_err(|_| ClipError::Damaged("sample index"))?;
        let sample = self
            .read(track, id)
            .map_err(|()| ClipError::Damaged("cannot read an audio sample"))?
            .ok_or(ClipError::Damaged("missing audio sample"))?;
        Ok(sample.bytes.to_vec())
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use crate::testing::{TempClip, sample_clip};

    /// The clip with four bytes of the first box `name` changed, `at` bytes after its name.
    fn patched(name: [u8; 4], at: usize, value: u32) -> TempClip {
        let mut bytes = sample_clip(10, 10, 5, false);
        let found = bytes.windows(4).position(|w| w == name).unwrap();
        bytes[found + at..found + at + 4].copy_from_slice(&value.to_be_bytes());
        TempClip::new(&bytes)
    }

    /// The clip with its parameter set (in `avcC`) swapped for one claiming this size.
    fn with_sps(width: u32, height: u32) -> TempClip {
        use zalo_call_media::video::limits::testing::sps_nal;
        let mut bytes = sample_clip(10, 10, 5, false);
        let found = bytes.windows(4).position(|w| w == b"avcC").unwrap();
        // Version, profile, compatibility, level, NAL length, SPS count, SPS length.
        let at = found + 10;
        let len = usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
        let mut sps = sps_nal(width, height, 1);
        assert!(sps.len() <= len, "{} into {len}", sps.len());
        sps.resize(len, 0);
        bytes[at + 2..at + 2 + len].copy_from_slice(&sps);
        TempClip::new(&bytes)
    }

    #[test]
    fn a_video_over_the_limits_is_refused_before_it_is_decoded() {
        let clip = with_sps(8192, 8192);
        assert_eq!(Clip::open(clip.path()).err(), Some(ClipError::TooLarge));
        // The size in the header (`avc1`: 24 bytes in front of the width) is held to them too.
        let mut bytes = sample_clip(10, 10, 5, false);
        // The last `avc1`: the first is a brand in `ftyp`.
        let found = bytes.windows(4).rposition(|w| w == b"avc1").unwrap();
        bytes[found + 28..found + 32].copy_from_slice(&0x2000_2000_u32.to_be_bytes());
        let clip = TempClip::new(&bytes);
        assert_eq!(Clip::open(clip.path()).err(), Some(ClipError::TooLarge));
        let clip = with_sps(3840, 2160);
        assert!(Clip::open(clip.path()).is_ok());
    }

    #[test]
    fn hostile_sample_tables_are_refused_without_allocating_or_dividing_by_zero() {
        // `stsz`: flags, one size for all, count.
        for (name, at, value) in [
            (*b"stsz", 12, u32::MAX),
            (*b"stsz", 8, u32::MAX),
            // `stsc`: flags, count, first chunk, samples per chunk.
            (*b"stsc", 16, 0),
            (*b"stsc", 12, 0),
            // `mdhd`: flags, two times, timescale.
            (*b"mdhd", 16, 0),
        ] {
            let clip = patched(name, at, value);
            assert!(
                matches!(Clip::open(clip.path()), Err(ClipError::Damaged(_))),
                "{name:?} at {at}"
            );
        }
    }
}
