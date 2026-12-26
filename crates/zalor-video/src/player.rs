//! The player: a decode thread that runs ahead of the picture, and the audio side on the UI
//! thread. The UI calls [`VideoPlayer::frame`] each repaint and uploads the picture when its
//! generation changed.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zalor_audio::{Feed, Output, Player};

use crate::clip::{Clip, ClipError, ClipInfo};
use crate::pipeline::{AudioStream, DecodedFrame, VideoStream};
use crate::sync::{MasterClock, Verdict, verdict};

/// How much sound is decoded ahead of the speaker.
const AUDIO_AHEAD_MS: u64 = 400;
/// The longest the thread sleeps while waiting for a picture's time (so a seek or a pause is
/// answered quickly even though they also wake it).
const MAX_WAIT: Duration = Duration::from_millis(20);

/// The output of a silent player: never opened, as it has no sound to pull.
struct Silent;

impl Output for Silent {
    fn open(&mut self, _: Arc<Feed>) -> Result<(), zalor_audio::OutputError> {
        Err(zalor_audio::OutputError::NoDevice)
    }

    fn close(&mut self) {}
}

/// One picture, RGBA.
#[derive(Debug)]
pub struct VideoFrame {
    /// Grows with every picture shown; the UI re-uploads when it changed.
    pub generation: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub pts_ms: u64,
}

#[derive(Default)]
struct Shared {
    frame: Mutex<Option<Arc<VideoFrame>>>,
    generation: AtomicU64,
    position_ms: AtomicU64,
    playing: AtomicBool,
    ended: AtomicBool,
    /// Whether the sound card took the audio; when it did not the picture runs on the wall clock.
    audio_ok: AtomicBool,
    error: Mutex<Option<String>>,
    /// Turns of the decode thread.
    #[cfg(test)]
    turns: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
enum Ctl {
    Play,
    Pause,
    Seek(u64),
    Speed(f32),
    Quit,
}

/// Plays one clip.
pub struct VideoPlayer {
    info: ClipInfo,
    shared: Arc<Shared>,
    tx: Sender<Ctl>,
    audio: Player,
    feed: Option<Arc<Feed>>,
    speed: f32,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for VideoPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoPlayer")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl VideoPlayer {
    /// Opens `path` and starts the decode thread, paused at the first picture. `wake` is called
    /// from the thread when something changed (a new picture, the end, an error).
    pub fn open(
        path: &Path,
        output: Box<dyn Output>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, ClipError> {
        Self::open_with(path, output, wake, true)
    }

    /// [`Self::open`] for a picture without sound: no audio is decoded and no device opened.
    pub fn open_silent(path: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, ClipError> {
        Self::open_with(path, Box::new(Silent), wake, false)
    }

    fn open_with(
        path: &Path,
        output: Box<dyn Output>,
        wake: Arc<dyn Fn() + Send + Sync>,
        sound: bool,
    ) -> Result<Self, ClipError> {
        Self::start(Clip::open(path)?, output, wake, sound)
    }

    /// [`Self::open`] for a clip already read ([`crate::Opening`]).
    pub fn from_clip(
        clip: Clip,
        output: Box<dyn Output>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, ClipError> {
        Self::start(clip, output, wake, true)
    }

    /// [`Self::open_silent`] for a clip already read.
    pub fn from_clip_silent(
        clip: Clip,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, ClipError> {
        Self::start(clip, Box::new(Silent), wake, false)
    }

    fn start(
        clip: Clip,
        output: Box<dyn Output>,
        wake: Arc<dyn Fn() + Send + Sync>,
        sound: bool,
    ) -> Result<Self, ClipError> {
        let video = VideoStream::new()?;
        let audio_stream = sound.then(|| AudioStream::new(&clip)).flatten();
        let mut audio = Player::new(output);
        let feed = audio_stream
            .as_ref()
            .map(|a| audio.load_stream(a.rate(), a.channels()));
        let shared = Arc::new(Shared::default());
        shared.audio_ok.store(feed.is_some(), Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        let info = clip.info.clone();
        let engine = Engine {
            clip,
            video,
            audio: audio_stream,
            feed: feed.clone(),
            shared: shared.clone(),
            wake,
            rx,
        };
        let thread = std::thread::Builder::new()
            .name("zalor-video".into())
            .spawn(move || engine.run())
            .map_err(|e| ClipError::Open(e.to_string()))?;
        Ok(Self {
            info,
            shared,
            tx,
            audio,
            feed,
            speed: 1.0,
            thread: Some(thread),
        })
    }

    pub fn info(&self) -> &ClipInfo {
        &self.info
    }

    /// The newest picture, if any was decoded yet.
    pub fn frame(&self) -> Option<Arc<VideoFrame>> {
        lock(&self.shared.frame).clone()
    }

    /// The generation of the newest picture (cheap, for deciding whether to upload).
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    pub fn position_ms(&self) -> u64 {
        self.shared.position_ms.load(Ordering::SeqCst)
    }

    pub fn duration_ms(&self) -> u64 {
        self.info.duration_ms
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::SeqCst)
    }

    /// Playback reached the end (press play to start over).
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::SeqCst)
    }

    /// Why the video cannot go on, if it cannot.
    pub fn error(&self) -> Option<String> {
        lock(&self.shared.error).clone()
    }

    /// The sound, for whoever must stop it where no frame is drawn ([`Feed::hush`]); none for
    /// a picture without sound.
    pub fn sound(&self) -> Option<Arc<Feed>> {
        self.feed.clone()
    }

    /// Call every UI frame: stops the sound when the video ended.
    pub fn poll(&mut self) {
        // The sound device went away: the picture stops with the sound, and play resumes both.
        if self.feed.as_ref().is_some_and(|f| f.output_lost()) && self.is_playing() {
            self.pause();
        }
        if self.ended() || self.error().is_some() {
            self.audio.pause();
            self.shared.playing.store(false, Ordering::SeqCst);
        }
    }

    pub fn play(&mut self) {
        if self.ended() {
            self.seek_ms(0);
        }
        if self.feed.is_some()
            && self.shared.audio_ok.load(Ordering::SeqCst)
            && let Err(e) = self.audio.play()
        {
            // No sound card: the picture runs on the wall clock.
            log::warn!("video sound: {e}");
            self.shared.audio_ok.store(false, Ordering::SeqCst);
        }
        self.shared.playing.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Ctl::Play);
    }

    pub fn pause(&mut self) {
        self.audio.pause();
        self.shared.playing.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Ctl::Pause);
    }

    pub fn toggle(&mut self) {
        if self.is_playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    /// Moves to `ms` (the nearest key frame before it is decoded from, the pictures up to `ms`
    /// are skipped).
    pub fn seek_ms(&mut self, ms: u64) {
        let ms = ms.min(self.info.duration_ms.saturating_sub(1));
        self.shared.position_ms.store(ms, Ordering::SeqCst);
        self.shared.ended.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Ctl::Seek(ms));
    }

    /// Moves to `fraction` (0.0..=1.0) of the clip.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "milliseconds of a video fit f64; the target is never negative"
    )]
    pub fn seek_fraction(&mut self, fraction: f32) {
        let ms = (f64::from(fraction.clamp(0.0, 1.0)) * self.info.duration_ms as f64) as u64;
        self.seek_ms(ms);
    }

    /// Plays `speed` times as fast (0.25..=4.0); the sound's pitch follows.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.25, 4.0);
        let _ = self.tx.send(Ctl::Speed(self.speed));
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// The volume, 0.0..=1.0.
    pub fn set_volume(&mut self, volume: f32) {
        self.audio.set_volume(volume);
    }

    pub fn volume(&self) -> f32 {
        self.feed.as_ref().map_or(1.0, |f| f.volume())
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        let _ = self.tx.send(Ctl::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The decode thread.
struct Engine {
    clip: Clip,
    video: VideoStream,
    audio: Option<AudioStream>,
    feed: Option<Arc<Feed>>,
    shared: Arc<Shared>,
    wake: Arc<dyn Fn() + Send + Sync>,
    rx: Receiver<Ctl>,
}

/// Where the thread is between two loop turns.
struct Run {
    clock: MasterClock,
    /// The next picture, decoded and waiting for its time.
    pending: Option<DecodedFrame>,
    /// After a seek: pictures before this time are skipped.
    target: Option<u64>,
    /// The last picture skipped (shown when the clip ends before the target).
    held: Option<DecodedFrame>,
    /// Show the next picture at once, even while paused (after a seek or the first one).
    show_now: bool,
    drops: u32,
    video_done: bool,
    audio_done: bool,
}

impl Engine {
    fn run(mut self) {
        let result = zalo_redact::catching(std::panic::AssertUnwindSafe(|| self.main()));
        if result.is_err() {
            self.fail("the video player crashed".into());
        }
    }

    fn fail(&self, reason: String) {
        *lock(&self.shared.error) = Some(reason);
        self.shared.playing.store(false, Ordering::SeqCst);
        (self.wake)();
    }

    fn seek(&mut self, run: &mut Run, ms: u64) {
        let now = Instant::now();
        if let Err(e) = self.video.seek(&self.clip, ms) {
            self.fail(e.to_string());
            return;
        }
        if let (Some(audio), Some(feed)) = (&mut self.audio, &self.feed) {
            let from = audio.seek(&self.clip, ms);
            feed.restart(from);
        }
        run.pending = None;
        run.held = None;
        run.target = Some(ms);
        run.show_now = true;
        run.drops = 0;
        run.video_done = false;
        run.audio_done = self.audio.is_none();
        run.clock.seek(ms, now);
        self.shared.position_ms.store(ms, Ordering::SeqCst);
        self.shared.ended.store(false, Ordering::SeqCst);
    }

    /// `false` to stop the thread.
    fn control(&mut self, run: &mut Run, ctl: Ctl) -> bool {
        match ctl {
            Ctl::Quit => return false,
            Ctl::Play => {
                if !run.clock.running() {
                    run.clock.start(Instant::now());
                }
            }
            Ctl::Pause => {
                let now = Instant::now();
                run.clock.read(self.audio_clock(), now);
                run.clock.stop(now);
            }
            Ctl::Seek(ms) => self.seek(run, ms),
            Ctl::Speed(speed) => {
                run.clock.set_speed(f64::from(speed), Instant::now());
                if let Some(feed) = &self.feed {
                    feed.set_speed(speed);
                }
            }
        }
        true
    }

    fn publish(&self, frame: &DecodedFrame) {
        let image = &frame.image;
        let rgba = if image.width().max(image.height()) > 4096 {
            zalo_call_media::video::limits::to_show(image.clone()).to_rgba()
        } else {
            image.to_rgba()
        };
        let (width, height, pixels) =
            crate::clip::upright(self.clip.turn, rgba.width, rgba.height, rgba.pixels);
        let generation = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        *lock(&self.shared.frame) = Some(Arc::new(VideoFrame {
            generation,
            width,
            height,
            rgba: pixels,
            pts_ms: frame.pts_ms,
        }));
        (self.wake)();
    }

    fn audio_clock(&self) -> Option<u64> {
        let feed = self.feed.as_ref()?;
        (self.shared.audio_ok.load(Ordering::SeqCst) && !feed.drained()).then(|| feed.clock_ms())
    }

    fn refill_audio(&mut self, run: &mut Run) {
        let (Some(audio), Some(feed)) = (&mut self.audio, &self.feed) else {
            return;
        };
        let mut chunk = Vec::new();
        while !run.audio_done && feed.buffered_ms() < AUDIO_AHEAD_MS {
            chunk.clear();
            if audio.next_chunk(&mut self.clip, &mut chunk) {
                feed.push(&chunk);
            } else {
                run.audio_done = true;
                feed.finish();
            }
        }
    }

    /// Decodes until a picture at or after the seek target is `pending`.
    fn fetch(&mut self, run: &mut Run) {
        while run.pending.is_none() && !run.video_done {
            match self.video.next_frame(&mut self.clip) {
                Ok(Some(f)) => match run.target {
                    Some(t) if f.pts_ms < t => run.held = Some(f),
                    _ => {
                        run.target = None;
                        run.held = None;
                        run.pending = Some(f);
                    }
                },
                Ok(None) => {
                    run.video_done = true;
                    run.target = None;
                    // The clip ends before the target: the last picture stays.
                    run.pending = run.held.take();
                }
                Err(e) => {
                    self.fail(e.to_string());
                    run.video_done = true;
                }
            }
        }
    }

    fn main(&mut self) {
        let mut run = Run {
            clock: MasterClock::new(0),
            pending: None,
            target: None,
            held: None,
            show_now: true,
            drops: 0,
            video_done: false,
            audio_done: self.audio.is_none(),
        };
        self.seek(&mut run, 0);
        loop {
            #[cfg(test)]
            self.shared.turns.fetch_add(1, Ordering::SeqCst);
            // `None`: nothing moves until a control arrives, so the thread sleeps until then.
            let mut wait = Some(Duration::ZERO);
            self.refill_audio(&mut run);
            self.fetch(&mut run);
            if run.clock.running() {
                let clock = run.clock.read(self.audio_clock(), Instant::now());
                self.shared.position_ms.store(clock, Ordering::SeqCst);
            }
            if let Some(f) = run.pending.take() {
                if run.show_now {
                    self.publish(&f);
                    run.show_now = false;
                    run.drops = 0;
                    self.shared.position_ms.store(f.pts_ms, Ordering::SeqCst);
                } else if !run.clock.running() {
                    run.pending = Some(f);
                    wait = None;
                } else {
                    let now = Instant::now();
                    let clock = run.clock.read(self.audio_clock(), now);
                    match verdict(f.pts_ms, clock, run.drops) {
                        Verdict::Show => {
                            self.publish(&f);
                            run.drops = 0;
                        }
                        Verdict::Drop => run.drops += 1,
                        Verdict::Wait(d) => {
                            run.pending = Some(f);
                            wait = Some(d.min(MAX_WAIT));
                        }
                    }
                }
            } else if run.video_done {
                if run.clock.running() {
                    // The last picture is up; let the sound play out.
                    let now = Instant::now();
                    let clock = run.clock.read(self.audio_clock(), now);
                    self.shared.position_ms.store(clock, Ordering::SeqCst);
                    let sound_left = self.audio_clock().is_some();
                    if sound_left {
                        wait = Some(MAX_WAIT);
                    } else {
                        run.clock.stop(now);
                        self.shared
                            .position_ms
                            .store(self.clip.info.duration_ms, Ordering::SeqCst);
                        self.shared.ended.store(true, Ordering::SeqCst);
                        self.shared.playing.store(false, Ordering::SeqCst);
                        (self.wake)();
                    }
                } else {
                    wait = None;
                }
            }
            let ctl = match wait {
                Some(Duration::ZERO) => self.rx.try_recv().map_err(|e| match e {
                    mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                    mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                }),
                Some(wait) => self.rx.recv_timeout(wait),
                None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match ctl {
                Ok(c) => {
                    if !self.control(&mut run, c) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TempClip, sample_clip};
    use zalor_audio::FakeOutput;

    /// The turns the decode thread has made once it has stopped making them.
    fn settled(player: &VideoPlayer) -> u64 {
        let turns = || player.shared.turns.load(Ordering::SeqCst);
        for _ in 0..50 {
            let before = turns();
            std::thread::sleep(Duration::from_millis(300));
            if turns() == before {
                return before;
            }
        }
        panic!("the thread keeps turning");
    }

    #[test]
    fn the_speed_is_kept_and_bounded() {
        let file = TempClip::new(&sample_clip(10, 20, 5, false));
        let mut player = VideoPlayer::open_silent(file.path(), Arc::new(|| {})).unwrap();
        assert!((player.speed() - 1.0).abs() < 1e-6);
        player.set_speed(2.0);
        assert!((player.speed() - 2.0).abs() < 1e-6);
        player.set_speed(100.0);
        assert!((player.speed() - 4.0).abs() < 1e-6);
    }

    #[test]
    fn a_paused_player_sleeps() {
        let file = TempClip::new(&sample_clip(10, 20, 5, true));
        let mut player = VideoPlayer::open(
            file.path(),
            Box::new(FakeOutput::default()),
            Arc::new(|| {}),
        )
        .unwrap();
        let opened = settled(&player);
        assert!(player.generation() > 0, "the first picture is up");
        // A control wakes it, and it goes back to sleep.
        player.seek_ms(300);
        assert!(settled(&player) > opened);
    }
}
