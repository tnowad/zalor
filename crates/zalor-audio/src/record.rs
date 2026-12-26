//! Voice message recording: the capture buffer, the level meter and the MP3 encoder.
//!
//! Zalo PC has no recorder (`isOffVoiceRecord: true` in the renderer's config, `sendVoice` is
//! never called), so none of the limits here come from it; they are zalor's choices and are
//! marked so. The pieces are device-free, so tests feed synthetic samples:
//!
//! ```text
//! cpal callback -> Capture::push (mono, i16, device rate) -> Capture::finish -> MP3 44.1 kHz mono
//! ```

#![allow(clippy::cast_precision_loss, clippy::cast_sign_loss)]

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use audio2mp3_core::{Bitrate, EncoderConfig, Mp3Encoder};

/// The longest recording: it stops by itself and waits to be sent or cancelled (zalor's choice;
/// PC has none).
pub const MAX_DURATION_MS: u64 = 5 * 60 * 1000;
/// A shorter recording is dropped as an accidental click (zalor's choice).
pub const MIN_DURATION_MS: u64 = 1000;
/// The MP3 sample rate. MPEG-1 Layer III takes 32, 44.1 and 48 kHz only.
pub const MP3_RATE: u32 = 44_100;
/// CBR bitrate of the mono voice MP3: 64 kbps is the lowest MPEG-1 Layer III rate and about
/// 480 KB per minute.
pub const MP3_KBPS: u16 = 64;
/// Level bars kept for the recording bar's meter.
pub const METER_BARS: usize = 40;
/// One meter bar covers this many milliseconds.
const BAR_MS: u64 = 60;

/// Why a recording could not start or be used.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RecordError {
    /// No microphone: no input device, or the named one is gone.
    #[error("no microphone found")]
    NoDevice,
    /// The sound server refused the microphone (denied, or busy).
    #[error("the microphone is not available: {0}")]
    Denied(String),
    #[error("microphone error: {0}")]
    Device(String),
    /// Shorter than [`MIN_DURATION_MS`].
    #[error("the recording is too short")]
    TooShort,
    /// Every sample is zero: the microphone gave nothing.
    #[error("the microphone recorded only silence")]
    Silent,
    #[error("cannot encode the recording: {0}")]
    Encode(String),
    /// The platform is asking the user for the microphone (Android, first use).
    #[error("waiting for the microphone permission")]
    AskingPermission,
    /// The user refused the microphone.
    #[error("the app may not use the microphone")]
    NoPermission,
}

#[derive(Default)]
struct Inner {
    rate: u32,
    /// Mono samples at `rate`.
    samples: Vec<i16>,
    /// Peak of each [`BAR_MS`] window, newest last (at most [`METER_BARS`]).
    bars: Vec<f32>,
    window_peak: f32,
    window_count: usize,
    /// The recording reached [`MAX_DURATION_MS`].
    full: bool,
    /// The stream failed (the device was unplugged).
    error: Option<String>,
    source: Source,
    stats: Stats,
}

/// What the samples come from, for the log: never a device's name.
#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub kind: &'static str,
    pub format: &'static str,
    pub channels: usize,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            kind: "unknown",
            format: "unknown",
            channels: 1,
        }
    }
}

/// Numbers about what arrived, never the audio itself.
#[derive(Default)]
struct Stats {
    callbacks: u64,
    /// Largest absolute mono level, 0.0..=1.0.
    peak: f32,
    sum_squares: f64,
    errors: u32,
}

/// The samples captured so far, shared between the audio thread and the UI.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Inner>>);

impl Capture {
    pub fn new(rate: u32) -> Self {
        let c = Self::default();
        c.lock().rate = rate.max(1);
        c
    }

    /// Says what the samples come from.
    #[must_use]
    pub fn from_source(self, source: Source) -> Self {
        self.lock().source = source;
        self
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds interleaved `data` of `channels` channels (the audio callback). The channels are
    /// averaged into one. Samples after [`MAX_DURATION_MS`] are dropped.
    pub fn push(&self, data: &[f32], channels: usize) {
        let channels = channels.max(1);
        let mut g = self.lock();
        g.stats.callbacks += 1;
        let max = usize::try_from(MAX_DURATION_MS * u64::from(g.rate) / 1000).unwrap_or(usize::MAX);
        let window = usize::try_from(BAR_MS * u64::from(g.rate) / 1000)
            .unwrap_or(1)
            .max(1);
        for frame in data.chunks_exact(channels) {
            if g.samples.len() >= max {
                g.full = true;
                break;
            }
            let mono = frame.iter().sum::<f32>() / channels as f32;
            let mono = mono.clamp(-1.0, 1.0);
            g.samples.push((mono * f32::from(i16::MAX)) as i16);
            g.stats.peak = g.stats.peak.max(mono.abs());
            g.stats.sum_squares += f64::from(mono) * f64::from(mono);
            g.window_peak = g.window_peak.max(mono.abs());
            g.window_count += 1;
            if g.window_count >= window {
                let peak = g.window_peak;
                g.bars.push(peak);
                if g.bars.len() > METER_BARS {
                    g.bars.remove(0);
                }
                g.window_peak = 0.0;
                g.window_count = 0;
            }
        }
    }

    /// [`Self::push`] of 16-bit samples.
    pub fn push_i16(&self, data: &[i16], channels: usize) {
        let data: Vec<f32> = data
            .iter()
            .map(|s| f32::from(*s) / f32::from(i16::MAX))
            .collect();
        self.push(&data, channels);
    }

    /// Notes a stream failure (the device went away).
    pub fn fail(&self, reason: impl Into<String>) {
        let mut g = self.lock();
        g.stats.errors += 1;
        g.error = Some(reason.into());
    }

    /// The log line about this recording: numbers only.
    fn summary(&self, how: &str) -> String {
        let g = self.lock();
        let rms = (g.stats.sum_squares / g.samples.len().max(1) as f64).sqrt();
        format!(
            "voice recording {how}: source={} format={} rate={} channels={} callbacks={} \
             samples={} peak={:.4} rms={rms:.4} errors={} last_error={}",
            g.source.kind,
            g.source.format,
            g.rate,
            g.source.channels,
            g.stats.callbacks,
            g.samples.len(),
            g.stats.peak,
            g.stats.errors,
            g.error.as_deref().unwrap_or("none"),
        )
    }

    /// Logs one line when the microphone is done with; `how` is how the recording ended.
    pub fn log_end(&self, how: &str) {
        log::info!("{}", self.summary(how));
    }

    /// What was recorded so far, for the bar.
    pub fn snapshot(&self) -> Meter {
        let g = self.lock();
        let rate = u64::from(g.rate.max(1));
        let mut bars = vec![0.0; METER_BARS.saturating_sub(g.bars.len())];
        bars.extend(g.bars.iter().map(|p| p.sqrt().min(1.0)));
        Meter {
            duration_ms: g.samples.len() as u64 * 1000 / rate,
            bars,
            full: g.full,
            error: g.error.clone(),
        }
    }

    /// Encodes everything captured into a [`Recorded`] MP3.
    pub fn finish(&self) -> Result<Recorded, RecordError> {
        let (samples, rate) = {
            let g = self.lock();
            (g.samples.clone(), g.rate)
        };
        let long_enough = samples.len() as u64 * 1000 / u64::from(rate.max(1)) >= MIN_DURATION_MS;
        if long_enough && samples.iter().all(|s| *s == 0) {
            return Err(RecordError::Silent);
        }
        encode(&samples, rate)
    }
}

/// What keeps a microphone stream open; emptied by [`release_microphones`].
type Guard = Mutex<Option<Box<dyn std::any::Any + Send>>>;

/// The guards of the recordings that are alive.
static OPEN: Mutex<Vec<Weak<Guard>>> = Mutex::new(Vec::new());

/// Closes the microphone of every running recording, from any thread, for a platform that must
/// not wait for the UI (Android's pause). What was captured stays in its [`Recorder`].
pub fn release_microphones() {
    let open = std::mem::take(&mut *OPEN.lock().unwrap_or_else(PoisonError::into_inner));
    for guard in open.iter().filter_map(Weak::upgrade) {
        let stream = guard.lock().unwrap_or_else(PoisonError::into_inner).take();
        drop(stream);
    }
}

/// A running recording: the capture and what keeps the microphone stream open. Dropping it
/// stops the microphone.
pub struct Recorder {
    pub capture: Capture,
    _guard: Arc<Guard>,
}

impl Recorder {
    pub fn new(capture: Capture, guard: Box<dyn std::any::Any + Send>) -> Self {
        let guard = Arc::new(Mutex::new(Some(guard)));
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|g| g.strong_count() > 0);
        open.push(Arc::downgrade(&guard));
        Self {
            capture,
            _guard: guard,
        }
    }
}

/// A platform's own microphone, where cpal's will not do.
pub type MicOpener = fn() -> Result<Recorder, RecordError>;

static OPENER: OnceLock<MicOpener> = OnceLock::new();

/// Installs the platform's microphone for voice messages; call it once, at start-up. It takes
/// no device: the platform routes the input.
pub fn set_mic_opener(opener: MicOpener) {
    if OPENER.set(opener).is_err() {
        log::warn!("the platform's microphone was already set");
    }
}

/// Starts recording from the input device called `device` (`None`: the default one). Without
/// the `cpal` feature there is no microphone: [`RecordError::NoDevice`].
pub fn start_recording(device: Option<&str>) -> Result<Recorder, RecordError> {
    crate::mic_access::check()?;
    if let Some(open) = OPENER.get() {
        return open();
    }
    #[cfg(feature = "cpal")]
    {
        crate::cpal_in::start(device)
    }
    #[cfg(not(feature = "cpal"))]
    {
        let _ = device;
        Err(RecordError::NoDevice)
    }
}

/// Names of the input devices (for a microphone picker); none without the `cpal` feature.
pub fn input_devices() -> Vec<String> {
    #[cfg(feature = "cpal")]
    {
        crate::cpal_in::input_devices()
    }
    #[cfg(not(feature = "cpal"))]
    {
        Vec::new()
    }
}

/// The recording bar's numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub duration_ms: u64,
    /// [`METER_BARS`] levels 0.0..=1.0, the newest last.
    pub bars: Vec<f32>,
    /// Stopped by itself at [`MAX_DURATION_MS`].
    pub full: bool,
    /// The stream failed.
    pub error: Option<String>,
}

/// A finished recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub mp3: Arc<[u8]>,
    pub duration_ms: u64,
}

/// Linear resampling of mono `samples` from `from` Hz to `to` Hz.
pub fn resample(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || samples.is_empty() || from == 0 {
        return samples.to_vec();
    }
    let out_len = (samples.len() as u64 * u64::from(to) / u64::from(from)) as usize;
    let step = f64::from(from) / f64::from(to);
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * step;
            let a = pos as usize;
            let frac = pos - a as f64;
            let s0 = f64::from(samples[a.min(samples.len() - 1)]);
            let s1 = f64::from(samples[(a + 1).min(samples.len() - 1)]);
            (s0 + (s1 - s0) * frac) as i16
        })
        .collect()
}

/// Encodes mono `samples` recorded at `rate` Hz as a [`MP3_RATE`] mono [`MP3_KBPS`] MP3.
pub fn encode(samples: &[i16], rate: u32) -> Result<Recorded, RecordError> {
    let duration_ms = samples.len() as u64 * 1000 / u64::from(rate.max(1));
    if duration_ms < MIN_DURATION_MS {
        return Err(RecordError::TooShort);
    }
    let pcm = resample(samples, rate, MP3_RATE);
    let enc_err = |e: audio2mp3_core::Error| RecordError::Encode(format!("{e:?}"));
    let bitrate = Bitrate::from_kbps(MP3_KBPS).map_err(enc_err)?;
    let mut enc = Mp3Encoder::new(EncoderConfig {
        sample_rate: MP3_RATE,
        channels: 1,
        bitrate,
    })
    .map_err(enc_err)?;
    let mut out = Vec::new();
    enc.encode(&pcm, &mut out).map_err(enc_err)?;
    enc.flush(&mut out).map_err(enc_err)?;
    Ok(Recorded {
        mp3: out.into(),
        duration_ms,
    })
}

/// Names the microphone errors the way the UI words them: the sound server's text decides
/// whether it was a refusal.
#[cfg(any(feature = "cpal", test))]
pub fn classify_device_error(text: &str) -> RecordError {
    let lower = text.to_lowercase();
    if ["permission", "denied", "not permitted", "busy", "in use"]
        .iter()
        .any(|k| lower.contains(k))
    {
        RecordError::Denied(text.to_owned())
    } else {
        RecordError::Device(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_closes_the_stream_and_keeps_the_samples() {
        let open = Arc::new(());
        let capture = Capture::new(16_000);
        capture.push(&vec![0.2; 32_000], 1);
        let recorder = Recorder::new(capture, Box::new(Arc::clone(&open)));
        assert_eq!(Arc::strong_count(&open), 2);
        std::thread::spawn(release_microphones).join().unwrap();
        assert_eq!(Arc::strong_count(&open), 1);
        assert_eq!(recorder.capture.finish().unwrap().duration_ms, 2000);
    }
    use crate::{Format, decode, detect};

    fn sine(rate: u32, ms: u64, amp: f32) -> Vec<f32> {
        let n = (u64::from(rate) * ms / 1000) as usize;
        (0..n)
            .map(|i| amp * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
            .collect()
    }

    #[test]
    fn stereo_input_is_averaged_to_mono() {
        let c = Capture::new(8000);
        c.push(&[0.5, -0.5, 0.5, 0.5], 2);
        let g = c.lock();
        assert_eq!(g.samples.len(), 2);
        assert_eq!(g.samples[0], 0);
        assert!(g.samples[1] > 16000);
    }

    #[test]
    fn the_duration_and_the_meter_follow_the_samples() {
        let c = Capture::new(16_000);
        c.push(&sine(16_000, 1500, 0.8), 1);
        let m = c.snapshot();
        assert_eq!(m.duration_ms, 1500);
        assert_eq!(m.bars.len(), METER_BARS);
        assert!(m.bars.iter().all(|b| (0.0..=1.0).contains(b)));
        assert!(m.bars.last().copied().unwrap_or(0.0) > 0.5);
        assert!(!m.full);
    }

    #[test]
    fn silence_has_flat_bars() {
        let c = Capture::new(16_000);
        c.push(&vec![0.0; 16_000], 1);
        assert!(c.snapshot().bars.iter().all(|b| *b == 0.0));
    }

    #[test]
    fn recording_stops_at_the_maximum() {
        let c = Capture::new(1000);
        c.push(&vec![0.1; 400_000], 1);
        let m = c.snapshot();
        assert_eq!(m.duration_ms, MAX_DURATION_MS);
        assert!(m.full);
    }

    #[test]
    fn a_failure_is_reported_in_the_snapshot() {
        let c = Capture::new(8000);
        c.fail("device unplugged");
        assert_eq!(c.snapshot().error.as_deref(), Some("device unplugged"));
    }

    #[test]
    fn pure_silence_is_refused_but_a_faint_signal_is_not() {
        let c = Capture::new(16_000);
        c.push_i16(&vec![0; 32_000], 1);
        assert_eq!(c.finish(), Err(RecordError::Silent));
        c.push_i16(&[1], 1);
        assert!(c.finish().is_ok());
        assert_eq!(Capture::new(16_000).finish(), Err(RecordError::TooShort));
    }

    #[test]
    fn the_log_line_counts_what_arrived() {
        let c = Capture::new(8000).from_source(Source {
            kind: "test",
            format: "i16",
            channels: 2,
        });
        c.push_i16(&[i16::MAX, i16::MAX, 0, 0], 2);
        c.push_i16(&[0, 0], 2);
        c.fail("gone");
        assert_eq!(
            c.summary("failed"),
            "voice recording failed: source=test format=i16 rate=8000 channels=2 callbacks=2 \
             samples=3 peak=1.0000 rms=0.5774 errors=1 last_error=gone"
        );
    }

    #[test]
    fn a_short_recording_is_refused() {
        let c = Capture::new(16_000);
        c.push(&sine(16_000, 500, 0.5), 1);
        assert_eq!(c.finish(), Err(RecordError::TooShort));
    }

    #[test]
    fn resampling_scales_the_length() {
        let s = vec![1000_i16; 4800];
        assert_eq!(resample(&s, 48_000, 44_100).len(), 4410);
        assert_eq!(resample(&s, 44_100, 44_100), s);
        assert!(resample(&[], 48_000, 44_100).is_empty());
    }

    #[test]
    fn the_mp3_decodes_back_with_about_the_same_length() {
        for rate in [16_000, 44_100, 48_000] {
            let c = Capture::new(rate);
            c.push(&sine(rate, 2000, 0.6), 1);
            let r = c.finish().expect("encodes");
            assert_eq!(r.duration_ms, 2000);
            assert_eq!(detect(&r.mp3), Format::Mp3);
            // 64 kbps mono: about 8 KB per second.
            assert!(
                (14_000..20_000).contains(&r.mp3.len()),
                "{} bytes",
                r.mp3.len()
            );
            let pcm = decode(&r.mp3).expect("decodes");
            assert_eq!(pcm.channels, 1);
            assert_eq!(pcm.rate, MP3_RATE);
            assert!(
                pcm.duration_ms().abs_diff(2000) < 120,
                "{} ms",
                pcm.duration_ms()
            );
            let loudest = pcm.samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
            assert!(loudest > 0.3, "the tone survives: {loudest}");
        }
    }

    #[test]
    fn device_errors_are_classified() {
        assert!(matches!(
            classify_device_error("Permission denied"),
            RecordError::Denied(_)
        ));
        assert!(matches!(
            classify_device_error("Device or resource busy"),
            RecordError::Denied(_)
        ));
        assert!(matches!(
            classify_device_error("stream config not supported"),
            RecordError::Device(_)
        ));
    }
}
