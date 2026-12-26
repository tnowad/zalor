//! The player: position, play/pause, seeking, and the [`Feed`] an [`Output`] pulls samples from.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::decode::Pcm;
use crate::stream::Stream;
use crate::stretch::{Rates, Stretch};

/// Why an output could not start.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum OutputError {
    #[error("no sound output is available")]
    NoDevice,
    #[error("the sound output failed: {0}")]
    Device(String),
}

#[derive(Debug)]
#[expect(
    clippy::struct_field_names,
    reason = "playing and not paused is what it says"
)]
pub(crate) struct Playing {
    /// Position in source frames (fractional while resampling).
    pub(crate) pos: f64,
    pub(crate) playing: bool,
    /// The joins of a speed other than the recorded one.
    pub(crate) stretch: Stretch,
}

/// What an [`Output`] pulls from: the decoded audio and where playback is.
#[derive(Debug)]
pub struct Feed {
    pub(crate) pcm: Pcm,
    pub(crate) state: Mutex<Playing>,
    /// Set for a stream (a video's audio) instead of a whole decoded file.
    pub(crate) stream: Option<Stream>,
    /// The output volume, `f32` bits.
    volume: AtomicU32,
    /// How fast a decoded file plays, `f32` bits.
    pub(crate) speed: AtomicU32,
    /// A [`crate::Tap`] takes the samples: the output opened on this hears silence.
    pub(crate) tapped: AtomicBool,
    /// The device playing this went away: it has to be opened again.
    lost: AtomicBool,
    /// A [`crate::Remote`] has an output of its own on this: the player opens none beside it.
    pub(crate) borrowed: AtomicBool,
    /// How often a device asked for samples: a feed that is not asked has no device.
    pub(crate) pulls: AtomicUsize,
    /// How many devices were lost.
    pub(crate) losses: AtomicUsize,
}

impl Feed {
    fn new(pcm: Pcm) -> Self {
        Self::with(pcm, None)
    }

    pub(crate) fn with(pcm: Pcm, stream: Option<Stream>) -> Self {
        Self {
            pcm,
            state: Mutex::new(Playing {
                pos: 0.0,
                playing: false,
                stretch: Stretch::default(),
            }),
            stream,
            volume: AtomicU32::new(1.0_f32.to_bits()),
            speed: AtomicU32::new(1.0_f32.to_bits()),
            tapped: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            borrowed: AtomicBool::new(false),
            pulls: AtomicUsize::new(0),
            losses: AtomicUsize::new(0),
        }
    }

    /// Called by an [`Output`] whose device went away (a headset unplugged): playback pauses
    /// where it is, and the next [`Player::play`] opens the output again.
    pub fn lose_output(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.losses.fetch_add(1, Ordering::SeqCst);
        // With a tap, the output that went was not the one heard (routing to the earpiece).
        if !self.tapped.load(Ordering::SeqCst) {
            self.lock().playing = false;
        }
    }

    /// Whether the output was lost and not opened again since.
    pub fn output_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    pub fn is_playing(&self) -> bool {
        self.playing()
    }

    /// Stops the sound at once, from any thread. The player that holds the feed is told the
    /// next time it is looked at.
    pub fn hush(&self) {
        self.lock().playing = false;
    }

    /// The output volume, 0.0..=1.0.
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// How fast a decoded file plays ([`Feed::set_speed`]); 1.0 is as recorded.
    fn file_speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }

    pub(crate) fn playing(&self) -> bool {
        self.lock().playing
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Playing> {
        // A panic in an audio callback must not silence the app for good.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fills `out` (interleaved, `out_channels` wide, at `out_rate`) with the next samples,
    /// resampled linearly and mixed to the output's channels; silence while paused. At the end
    /// of the audio playback stops and goes back to the start.
    pub fn fill(&self, out: &mut [f32], out_rate: u32, out_channels: usize) {
        self.pulls.fetch_add(1, Ordering::Relaxed);
        out.fill(0.0);
        if !self.tapped.load(Ordering::SeqCst) {
            self.render(out, out_rate, out_channels);
        }
    }

    /// The samples of [`Feed::fill`], whoever asks for them.
    pub(crate) fn render(&self, out: &mut [f32], out_rate: u32, out_channels: usize) {
        if let Some(stream) = &self.stream {
            stream.fill(self, out, out_rate, out_channels);
        } else {
            self.fill_fixed(out, out_rate, out_channels);
        }
        let volume = self.volume();
        if (volume - 1.0).abs() > f32::EPSILON {
            for s in out.iter_mut() {
                *s *= volume;
            }
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is never negative"
    )]
    fn fill_fixed(&self, out: &mut [f32], out_rate: u32, out_channels: usize) {
        let mut st = self.lock();
        let src_ch = usize::from(self.pcm.channels.max(1));
        let frames = self.pcm.frames();
        if !st.playing || out_channels == 0 || out_rate == 0 || frames == 0 {
            return;
        }
        let speed = f64::from(self.file_speed());
        if (speed - 1.0).abs() > 1e-3 {
            let st = &mut *st;
            let rates = Rates {
                out: out_rate,
                channels: out_channels,
                speed,
            };
            if !st.stretch.fill(&self.pcm, &mut st.pos, out, rates) {
                st.playing = false;
                st.pos = 0.0;
            }
            return;
        }
        st.stretch.reset();
        let step = f64::from(self.pcm.rate) / f64::from(out_rate);
        let sample = |frame: usize, c: usize| -> f32 {
            let frame = frame.min(frames - 1);
            if out_channels == 1 && src_ch > 1 {
                let sum: f32 = (0..src_ch)
                    .map(|k| self.pcm.samples[frame * src_ch + k])
                    .sum();
                sum / src_ch as f32
            } else {
                self.pcm.samples[frame * src_ch + c % src_ch]
            }
        };
        for chunk in out.chunks_exact_mut(out_channels) {
            let i = st.pos as usize;
            if i >= frames {
                st.playing = false;
                st.pos = 0.0;
                return;
            }
            let frac = (st.pos - i as f64) as f32;
            for (c, slot) in chunk.iter_mut().enumerate() {
                let a = sample(i, c);
                let b = sample(i + 1, c);
                *slot = a + (b - a) * frac;
            }
            st.pos += step;
        }
    }
}

/// Somewhere to play a [`Feed`]: the sound card, or a fake in tests.
pub trait Output {
    /// Starts pulling from `feed` (silence while it is paused).
    fn open(&mut self, feed: Arc<Feed>) -> Result<(), OutputError>;
    /// Stops pulling.
    fn close(&mut self);
    /// Whether it still has the device it opened. An output may let go of it after a while with
    /// nothing to play, and [`Player::play`] then opens it again.
    fn holds_device(&self) -> bool {
        true
    }
}

/// The device stream of an output, which another thread lets go of when it has had nothing to
/// play: an open stream keeps the sound card awake.
#[cfg(any(feature = "cpal", test))]
#[derive(Debug)]
pub(crate) struct DeviceSlot<S>(Arc<Mutex<Option<S>>>);

#[cfg(any(feature = "cpal", test))]
impl<S> Clone for DeviceSlot<S> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

#[cfg(any(feature = "cpal", test))]
impl<S> Default for DeviceSlot<S> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

#[cfg(any(feature = "cpal", test))]
impl<S> DeviceSlot<S> {
    fn lock(&self) -> MutexGuard<'_, Option<S>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set(&self, stream: Option<S>) {
        *self.lock() = stream;
    }

    pub(crate) fn is_held(&self) -> bool {
        self.lock().is_some()
    }

    /// Drops the stream unless `feed` is playing again; `true` when it did. Checked under the
    /// slot's lock, so [`Player::play`] either keeps the stream or sees it gone.
    pub(crate) fn release_if_idle(&self, feed: &Feed) -> bool {
        let mut stream = self.lock();
        let idle = !feed.playing();
        if idle {
            *stream = None;
        }
        idle
    }
}

/// Counts, in the device's callback, how long there has been nothing to play.
#[cfg(any(feature = "cpal", test))]
#[derive(Debug, Default)]
pub(crate) struct IdleTime {
    frames: u64,
}

#[cfg(any(feature = "cpal", test))]
impl IdleTime {
    /// `true` once, when a second has passed without anything to play.
    pub(crate) fn passed(&mut self, playing: bool, frames: usize, rate: u32) -> bool {
        if playing {
            self.frames = 0;
            return false;
        }
        let before = self.frames;
        self.frames = before.saturating_add(frames as u64);
        before < u64::from(rate) && self.frames >= u64::from(rate)
    }
}

/// No sound output: [`Output::open`] always fails.
#[derive(Debug, Default)]
pub struct NullOutput;

impl Output for NullOutput {
    fn open(&mut self, _: Arc<Feed>) -> Result<(), OutputError> {
        Err(OutputError::NoDevice)
    }

    fn close(&mut self) {}
}

/// An [`Output`] for tests: nothing plays until the test calls [`FakeOutput::pull`], standing in
/// for the device's callback. Clones share their state.
#[derive(Clone, Debug, Default)]
pub struct FakeOutput {
    feed: Arc<Mutex<Option<Arc<Feed>>>>,
    opens: Arc<AtomicUsize>,
    fail: bool,
}

impl FakeOutput {
    /// An output that cannot open (no sound card).
    pub fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    /// What a device at `rate` with `channels` would get for its next `frames` frames.
    pub fn pull(&self, frames: usize, rate: u32, channels: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * channels];
        let feed = self
            .feed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(feed) = feed {
            feed.fill(&mut out, rate, channels);
        }
        out
    }

    /// How many times the player opened this output.
    pub fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }

    pub fn is_open(&self) -> bool {
        self.feed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl Output for FakeOutput {
    fn open(&mut self, feed: Arc<Feed>) -> Result<(), OutputError> {
        if self.fail {
            return Err(OutputError::NoDevice);
        }
        self.opens.fetch_add(1, Ordering::SeqCst);
        *self.feed.lock().unwrap_or_else(PoisonError::into_inner) = Some(feed);
        Ok(())
    }

    fn close(&mut self) {
        *self.feed.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn holds_device(&self) -> bool {
        self.is_open()
    }
}

/// Plays one decoded voice message at a time.
pub struct Player {
    out: Box<dyn Output>,
    feed: Option<Arc<Feed>>,
    open: bool,
    volume: f32,
}

impl Player {
    pub fn new(out: Box<dyn Output>) -> Self {
        Self {
            out,
            feed: None,
            open: false,
            volume: 1.0,
        }
    }

    /// Lets go of what is loaded: whoever else pulls it hears nothing more.
    fn leave(&mut self) {
        if let Some(feed) = &self.feed {
            feed.lock().playing = false;
        }
        self.out.close();
        self.open = false;
    }

    /// Makes `pcm` the audio to play, stopped at the start.
    pub fn load(&mut self, pcm: Pcm) {
        self.leave();
        let feed = Arc::new(Feed::new(pcm));
        feed.set_volume(self.volume);
        self.feed = Some(feed);
    }

    /// Makes an empty audio stream the audio to play (a video's soundtrack, pushed by the
    /// caller with [`Feed::push`]), stopped. The feed is the audio clock too.
    pub fn load_stream(&mut self, rate: u32, channels: u16) -> Arc<Feed> {
        self.leave();
        let feed = Arc::new(Feed::with(
            Pcm {
                rate,
                channels,
                samples: Vec::new(),
            },
            Some(Stream::new()),
        ));
        feed.set_volume(self.volume);
        self.feed = Some(feed.clone());
        feed
    }

    /// The volume of what is loaded and of what is loaded next, 0.0..=1.0.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(feed) = &self.feed {
            feed.set_volume(self.volume);
        }
    }

    pub(crate) fn take_feed(&mut self) -> Option<Arc<Feed>> {
        self.feed.take()
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> Option<Arc<Feed>> {
        self.feed.clone()
    }

    /// Takes up what another thread carried on with ([`crate::Remote`]) as the loaded audio,
    /// playing or not as it is.
    pub fn adopt(&mut self, remote: &crate::Remote) {
        let feed = remote.feed();
        if !self.feed.as_ref().is_some_and(|f| Arc::ptr_eq(f, feed)) {
            self.leave();
            feed.set_volume(self.volume);
            self.feed = Some(feed.clone());
        }
    }

    /// A handle to the loaded audio for another thread.
    pub fn remote(&self) -> Option<crate::Remote> {
        self.feed
            .as_ref()
            .filter(|f| f.stream.is_none())
            .map(|f| crate::Remote::new(f.clone()))
    }

    /// Whether any audio is loaded.
    pub fn is_loaded(&self) -> bool {
        self.feed.is_some()
    }

    /// Starts or resumes playback (from the start after it ended).
    pub fn play(&mut self) -> Result<(), OutputError> {
        let Some(feed) = &self.feed else {
            return Ok(());
        };
        if feed.lost.swap(false, Ordering::SeqCst) {
            self.out.close();
            self.open = false;
        }
        // Playing first: an output idle until now keeps its device, or has let it go by the
        // time it is asked.
        feed.lock().playing = true;
        if feed.borrowed.load(Ordering::SeqCst) {
            return Ok(());
        }
        if !self.open || !self.out.holds_device() {
            if let Err(e) = self.out.open(feed.clone()) {
                feed.lock().playing = false;
                self.open = false;
                return Err(e);
            }
            self.open = true;
        }
        Ok(())
    }

    pub fn pause(&mut self) {
        if let Some(feed) = &self.feed {
            feed.lock().playing = false;
        }
    }

    /// Plays when paused, pauses when playing.
    pub fn toggle(&mut self) -> Result<(), OutputError> {
        if self.is_playing() {
            self.pause();
            Ok(())
        } else {
            self.play()
        }
    }

    /// Stops and goes back to the start.
    pub fn stop(&mut self) {
        if let Some(feed) = &self.feed {
            let mut st = feed.lock();
            st.playing = false;
            st.pos = 0.0;
        }
    }

    /// Moves to `fraction` (0.0..=1.0) of the audio.
    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    pub fn seek(&mut self, fraction: f32) {
        if let Some(feed) = &self.feed {
            let frames = feed.pcm.frames() as f64;
            feed.lock().pos = (f64::from(fraction.clamp(0.0, 1.0)) * frames)
                .min(frames - 1.0)
                .max(0.0);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.feed.as_ref().is_some_and(|f| f.lock().playing)
    }

    /// How far playback is, 0.0..=1.0.
    #[expect(
        clippy::cast_precision_loss,
        reason = "frame counts are far below 2^52"
    )]
    pub fn progress(&self) -> f32 {
        let Some(feed) = &self.feed else { return 0.0 };
        let frames = feed.pcm.frames();
        if frames == 0 {
            return 0.0;
        }
        (feed.lock().pos / frames as f64) as f32
    }

    /// The position in milliseconds.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is never negative"
    )]
    pub fn position_ms(&self) -> u64 {
        self.feed.as_ref().map_or(0, |f| {
            let pos = f.lock().pos;
            if f.pcm.rate == 0 {
                0
            } else {
                (pos * 1000.0 / f64::from(f.pcm.rate)) as u64
            }
        })
    }

    /// The length of the loaded audio in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        self.feed.as_ref().map_or(0, |f| f.pcm.duration_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::cast_precision_loss, reason = "small test ramps")]
    fn ramp(rate: u32, channels: u16, frames: usize) -> Pcm {
        let mut samples = Vec::new();
        for f in 0..frames {
            for c in 0..channels {
                samples.push((f as f32 + f32::from(c) * 0.5) / 1000.0);
            }
        }
        Pcm {
            rate,
            channels,
            samples,
        }
    }

    #[test]
    fn nothing_plays_until_play_and_pausing_goes_silent() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 100));
        assert!(!out.is_open(), "the device opens on first play");
        p.play().unwrap();
        assert_eq!(out.opens(), 1);
        assert!(p.is_playing());
        let first = out.pull(10, 1000, 1);
        assert!((first[3] - 0.003).abs() < 1e-6);
        assert_eq!(p.position_ms(), 10);
        p.pause();
        assert!(!p.is_playing());
        assert!(out.pull(10, 1000, 1).iter().all(|s| *s == 0.0));
        // Resumes where it stopped, without opening the device again.
        p.play().unwrap();
        assert_eq!(out.opens(), 1);
        let next = out.pull(2, 1000, 1);
        assert!((next[0] - 0.010).abs() < 1e-6);
    }

    #[test]
    fn a_lost_output_pauses_and_is_opened_again() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 100));
        p.play().unwrap();
        out.pull(10, 1000, 1);
        let feed = out.feed.lock().unwrap().clone().unwrap();
        feed.lose_output();
        assert!(!p.is_playing() && feed.output_lost());
        p.play().unwrap();
        assert_eq!(out.opens(), 2);
        assert!(!feed.output_lost());
        assert_eq!(p.position_ms(), 10, "resumes where it was");
    }

    #[test]
    fn it_stops_at_the_end_and_starts_over() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 5));
        p.play().unwrap();
        let all = out.pull(8, 1000, 1);
        assert!((all[4] - 0.004).abs() < 1e-6);
        assert!(all[5..].iter().all(|s| *s == 0.0));
        assert!(!p.is_playing());
        assert_eq!(p.position_ms(), 0);
        p.play().unwrap();
        assert!((out.pull(1, 1000, 1)[0]).abs() < 1e-6);
    }

    #[test]
    fn seeking_moves_the_position_and_progress_follows() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 1000));
        assert_eq!(p.duration_ms(), 1000);
        p.seek(0.5);
        assert!((p.progress() - 0.5).abs() < 1e-3);
        assert_eq!(p.position_ms(), 500);
        p.play().unwrap();
        let s = out.pull(1, 1000, 1);
        assert!((s[0] - 0.5).abs() < 1e-3);
        p.seek(2.0);
        assert!(p.progress() <= 1.0);
        p.stop();
        assert_eq!(p.position_ms(), 0);
        assert!(!p.is_playing());
    }

    #[test]
    fn output_is_resampled_and_mixed_to_the_device() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        // 1 kHz stereo into a 2 kHz mono device: twice the frames, channels averaged.
        p.load(ramp(1000, 2, 100));
        p.play().unwrap();
        let mono = out.pull(8, 2000, 1);
        // Frame 0 averages 0.0 and 0.0005; frame 1 is half way between frames 0 and 1.
        assert!((mono[0] - 0.00025).abs() < 1e-6);
        assert!((mono[2] - 0.00125).abs() < 1e-6);
        // A mono file on a stereo device plays on both channels.
        let mut q = Player::new(Box::new(out.clone()));
        q.load(ramp(1000, 1, 100));
        q.play().unwrap();
        let st = out.pull(2, 1000, 2);
        assert!((st[0] - st[1]).abs() < f32::EPSILON);
        assert!((st[2] - st[3]).abs() < f32::EPSILON);
    }

    #[test]
    fn loading_again_closes_the_old_output_and_failures_are_reported() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 10));
        p.play().unwrap();
        p.load(ramp(1000, 1, 10));
        assert!(!out.is_open());
        assert!(!p.is_playing());
        p.play().unwrap();
        assert_eq!(out.opens(), 2);
        let mut broken = Player::new(Box::new(FakeOutput::failing()));
        broken.load(ramp(1000, 1, 10));
        assert_eq!(broken.play(), Err(OutputError::NoDevice));
        assert!(!broken.is_playing());
        // Nothing loaded: playing is a no-op.
        let mut empty = Player::new(Box::new(NullOutput));
        assert!(empty.play().is_ok());
        assert!(!empty.is_loaded());
    }

    #[test]
    fn a_second_with_nothing_to_play_is_reported_once() {
        let mut idle = IdleTime::default();
        assert!(!idle.passed(true, 1_000, 1000));
        assert!(!idle.passed(false, 999, 1000));
        assert!(idle.passed(false, 1, 1000));
        assert!(!idle.passed(false, 1_000, 1000));
        // Playing again starts it over.
        assert!(!idle.passed(true, 10, 1000));
        assert!(idle.passed(false, 2_000, 1000));
    }

    #[test]
    fn an_idle_device_is_let_go_and_opened_again() {
        let out = FakeOutput::default();
        let mut p = Player::new(Box::new(out.clone()));
        p.load(ramp(1000, 1, 100));
        p.play().unwrap();
        out.pull(10, 1000, 1);
        let feed = out.feed.lock().unwrap().clone().unwrap();
        let slot = DeviceSlot::default();
        slot.set(Some(()));
        assert!(!slot.release_if_idle(&feed), "kept while playing");
        p.pause();
        assert!(slot.release_if_idle(&feed));
        assert!(!slot.is_held());
        // What a real output does then.
        out.clone().close();
        p.play().unwrap();
        assert_eq!(out.opens(), 2);
        assert_eq!(p.position_ms(), 10, "resumes where it was");
    }
}
