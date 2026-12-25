//! The threads of a video call (`docs/re/calls.md` §9), shared by the real call driver
//! (`real::call`) and the fake backend.
//!
//! ```text
//! camera thread:  CameraIo -> I420 -> preview (RGBA, VideoFeed Local)
//!                                 -> VideoSender (OpenH264) -> EncodedFrame -> call task -> relay
//! decode thread:  relay -> call task -> VideoPacket -> VideoReceiver (assembly, OpenH264)
//!                                 -> RGBA (VideoFeed Remote); "want a key frame" -> call task -> PLI
//! ```
//!
//! Colour conversion and decoding run on these threads, never on the UI thread: the UI only
//! uploads the latest RGBA picture of the [`VideoFeed`] as a texture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::UnboundedSender;
use zalo_call::video::{DELTA_PT, KEY_PT, MAX_CHUNK, VideoPacket, packetize};
use zalo_call_media::video::pipeline::{SenderConfig, SenderStats};
use zalo_call_media::video::{EncodedFrame, I420Frame, TestPattern, VideoReceiver, VideoSender};
use zalor_model::{VideoFeed, VideoImage, VideoSource};

/// Longest side of our preview picture (it is shown small).
const PREVIEW_MAX_SIDE: u32 = 480;
/// One stats line per this, per direction.
const STATS_EVERY: Duration = Duration::from_secs(5);

/// Something that keeps a capture running while alive.
pub trait CaptureGuard: Send {}

impl<T: Send> CaptureGuard for T {}

/// Where camera pictures go (called on the camera's thread).
pub type FrameSink = Box<dyn FnMut(I420Frame) + Send>;

/// Opens a camera. Errors (no camera, it stopped) go to `errors`.
pub trait CameraIo: Send + 'static {
    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard>;

    /// Whether starting it may put a question of the system's in front of the user, so that only
    /// something the user did may start it: not a call that somebody else makes ring.
    fn asks_first(&self) -> bool {
        false
    }
}

/// The default camera through nokhwa.
pub struct SystemCamera;

#[cfg(feature = "call-camera")]
impl CameraIo for SystemCamera {
    #[cfg(target_os = "linux")]
    fn asks_first(&self) -> bool {
        use zalo_call_media::video::camera::list_cameras;
        crate::platform_media::camera().is_none() && list_cameras().is_empty()
    }

    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        use zalo_call_media::video::camera::{CameraCapture, CameraChoice, index_of, list_cameras};
        if let Some(open) = crate::platform_media::camera() {
            return open_platform_camera(open, frames, errors);
        }
        let errs = errors.clone();
        // The camera picked in Settings > Calls; the default one when it is not plugged in.
        let wanted = zalor_audio::devices::current().camera;
        let cameras = list_cameras();
        #[cfg(target_os = "linux")]
        if cameras.is_empty() {
            // The portal, only where no camera can be opened directly (the Flatpak): every
            // other install opens its camera as before.
            return open_portal_camera(wanted, frames, errors);
        }
        let choice = CameraChoice {
            index: index_of(wanted.as_deref(), &cameras),
            ..CameraChoice::default()
        };
        let (frames, running) = note_frames(frames);
        match CameraCapture::start(&choice, frames, move |e| {
            let _ = errs.send(camera_error(&running, &e.to_string()));
        }) {
            Ok(capture) => {
                log::info!("call video: camera opened");
                Box::new(capture)
            }
            Err(e) => {
                let _ = errors.send(format!("{CAMERA_OPEN_FAILED}: {e}"));
                Box::new(())
            }
        }
    }
}

/// How the errors of a camera that does not open begin.
pub const CAMERA_OPEN_FAILED: &str = "cannot open the camera";

/// A camera that was running stopped giving pictures (unplugged, taken by another program).
pub const CAMERA_STOPPED: &str = "the camera stopped";

/// A sink that notes that pictures came.
#[cfg(feature = "call-camera")]
fn note_frames(mut frames: FrameSink) -> (FrameSink, Arc<AtomicBool>) {
    let running = Arc::new(AtomicBool::new(false));
    let seen = running.clone();
    let sink: FrameSink = Box::new(move |f| {
        seen.store(true, Ordering::Relaxed);
        frames(f);
    });
    (sink, running)
}

/// A camera that failed before its first picture did not open; after it, it stopped.
#[cfg_attr(not(feature = "call-camera"), allow(dead_code))]
fn camera_error(running: &AtomicBool, e: &str) -> String {
    if running.load(Ordering::Relaxed) {
        format!("{CAMERA_STOPPED}: {e}")
    } else {
        format!("{CAMERA_OPEN_FAILED}: {e}")
    }
}

/// Camera names for the Settings > Calls picker (registered at start-up).
#[cfg(feature = "call-camera")]
pub fn camera_names() -> Vec<String> {
    let direct = zalo_call_media::video::camera::list_cameras();
    #[cfg(target_os = "linux")]
    if direct.is_empty() {
        // What was seen when the camera was last switched on: listing does not ask.
        return zalo_call_media::video::portal::known_cameras();
    }
    direct.into_iter().map(|(_, n)| n).collect()
}

#[cfg(all(target_os = "linux", feature = "call-camera"))]
fn open_portal_camera(
    wanted: Option<String>,
    frames: FrameSink,
    errors: UnboundedSender<String>,
) -> Box<dyn CaptureGuard> {
    use zalo_call_media::video::portal::{DesktopPortal, PortalCapture, Trouble};
    let report = move |trouble| {
        let _ = errors.send(match trouble {
            // The call says it in the user's language, like a phone's refusal.
            Trouble::Refused => crate::platform_media::CAMERA_DENIED.to_owned(),
            Trouble::Failed(e) => format!("cannot open the camera: {e}"),
        });
    };
    match PortalCapture::start(DesktopPortal, wanted, frames, report.clone()) {
        Ok(capture) => Box::new(capture),
        Err(trouble) => {
            report(trouble);
            Box::new(())
        }
    }
}

/// Lean dev build (`cargo dev`): no camera capture is compiled in.
#[cfg(not(feature = "call-camera"))]
impl CameraIo for SystemCamera {
    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        if let Some(open) = crate::platform_media::camera() {
            return open_platform_camera(open, frames, errors);
        }
        let _ = errors.send("this build has no camera support (feature call-camera)".to_owned());
        Box::new(())
    }
}

/// The platform's own camera (`platform_media`), as a [`CaptureGuard`].
fn open_platform_camera(
    open: crate::platform_media::CameraOpener,
    frames: FrameSink,
    errors: UnboundedSender<String>,
) -> Box<dyn CaptureGuard> {
    Box::new(open(
        frames,
        Box::new(move |e| {
            let _ = errors.send(e);
        }),
    ))
}

/// A synthetic camera: the test pattern at `fps`, on a thread of its own.
pub struct PatternCamera {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Shifts the colours, to tell two pattern cameras apart.
    pub tint: u8,
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl CameraIo for PatternCamera {
    fn start(
        &mut self,
        mut frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let pattern = TestPattern::new(self.width, self.height, self.tint);
        let period = Duration::from_secs_f64(1.0 / f64::from(self.fps.max(1)));
        let spawned = std::thread::Builder::new()
            .name("zalor-pattern-camera".into())
            .spawn(move || {
                let mut n = 0u32;
                let mut next = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    frames(pattern.frame(n));
                    n = n.wrapping_add(1);
                    next += period;
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            });
        if let Err(e) = spawned {
            let _ = errors.send(format!("cannot start the test pattern: {e}"));
        }
        Box::new(StopOnDrop(stop))
    }
}

/// How long a shared screen's picture is held before it goes anywhere. A pause for something
/// private throws away what is held, so what was captured before the pause arrived never leaves.
const SCREEN_HOLD: Duration = Duration::from_millis(200);
/// Pictures held at most (the hold times any capture rate we ask for, and some).
const HELD_MAX: usize = 16;

/// What goes on from the capture: the picture itself, an older one, black, or nothing yet.
#[derive(Default)]
struct Held {
    delay: Duration,
    queue: std::collections::VecDeque<(Instant, I420Frame)>,
    blank: bool,
    /// Just resumed: what is captured before this may still show the private thing.
    clear_at: Option<Instant>,
}

impl Held {
    fn new(delay: Duration, blank: bool) -> Self {
        Self {
            delay,
            blank,
            ..Self::default()
        }
    }

    fn pass(&mut self, frame: I420Frame, now: Instant) -> Option<I420Frame> {
        if self.blank || self.clear_at.is_some_and(|t| now < t) {
            return Some(I420Frame::new(frame.width(), frame.height()));
        }
        if self.delay.is_zero() {
            return Some(frame);
        }
        if self.queue.len() >= HELD_MAX {
            self.queue.pop_front();
        }
        self.queue.push_back((now, frame));
        let mut ready = None;
        while self
            .queue
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= self.delay)
        {
            ready = self.queue.pop_front().map(|(_, f)| f);
        }
        ready
    }

    fn set_blank(&mut self, on: bool, now: Instant) {
        if on {
            self.queue.clear();
        } else if self.blank && !self.delay.is_zero() {
            self.clear_at = Some(now + self.delay);
        }
        self.blank = on;
    }
}

/// Our camera while it is on: preview into the feed, H.264 frames out.
pub struct Uplink {
    force_key: Arc<AtomicBool>,
    /// A new rung (or the screen's profile), taken by the camera thread at its next picture.
    next_config: Arc<std::sync::Mutex<Option<SenderConfig>>>,
    feed: VideoFeed,
    /// Cleared (under its lock) before the preview is removed, so a picture still on its way
    /// from the camera thread cannot bring it back.
    alive: Arc<std::sync::Mutex<bool>>,
    /// Whether the pictures go to the local preview (a camera that runs next to a shared screen
    /// leaves the preview to the screen).
    show: Arc<AtomicBool>,
    /// Holds back a shared screen, and sends black instead while it is paused.
    held: Arc<std::sync::Mutex<Held>>,
    capture: Option<Box<dyn CaptureGuard>>,
}

impl Uplink {
    /// Opens `camera`; its pictures are previewed and encoded with `cfg`, and the encoded frames
    /// go to `out`.
    pub fn start(
        camera: &mut dyn CameraIo,
        cfg: SenderConfig,
        feed: VideoFeed,
        out: UnboundedSender<EncodedFrame>,
        errors: UnboundedSender<String>,
    ) -> Self {
        Self::start_with(camera, cfg, feed, out, errors, true)
    }

    /// Like [`Self::start`]; `preview` says whether the pictures are shown locally.
    pub fn start_with(
        camera: &mut dyn CameraIo,
        cfg: SenderConfig,
        feed: VideoFeed,
        out: UnboundedSender<EncodedFrame>,
        errors: UnboundedSender<String>,
        preview: bool,
    ) -> Self {
        let held = Held::new(Duration::ZERO, false);
        Self::open(camera, cfg, feed, out, errors, preview, held)
    }

    /// A shared screen: held back a moment (see [`SCREEN_HOLD`]), and black from the first
    /// picture when `paused`.
    pub fn start_screen(
        screen: &mut dyn CameraIo,
        cfg: SenderConfig,
        feed: VideoFeed,
        out: UnboundedSender<EncodedFrame>,
        errors: UnboundedSender<String>,
        paused: bool,
    ) -> Self {
        let held = Held::new(SCREEN_HOLD, paused);
        Self::open(screen, cfg, feed, out, errors, true, held)
    }

    #[expect(clippy::too_many_lines, reason = "the capture thread and its wiring")]
    fn open(
        camera: &mut dyn CameraIo,
        cfg: SenderConfig,
        feed: VideoFeed,
        out: UnboundedSender<EncodedFrame>,
        errors: UnboundedSender<String>,
        preview: bool,
        held: Held,
    ) -> Self {
        log::info!(
            "call video: sending {}x{} at {} fps, {} kb/s, key frame at least every {:?}",
            cfg.width,
            cfg.height,
            cfg.fps,
            cfg.bitrate_bps / 1000,
            cfg.key_interval
        );
        let force_key = Arc::new(AtomicBool::new(false));
        let next_config = Arc::new(std::sync::Mutex::new(None::<SenderConfig>));
        let pending = next_config.clone();
        let alive = Arc::new(std::sync::Mutex::new(true));
        let live = alive.clone();
        let show = Arc::new(AtomicBool::new(preview));
        let showing = show.clone();
        let mut sender = VideoSender::new(cfg);
        let key = force_key.clone();
        let preview = feed.clone();
        let errs = errors.clone();
        let mut failed = false;
        let mut stats_at = Instant::now();
        let mut last = SenderStats::default();
        let mut first = true;
        let held = Arc::new(std::sync::Mutex::new(held));
        let holding = held.clone();
        let sink: FrameSink = Box::new(move |frame: I420Frame| {
            let passed = holding
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pass(frame, Instant::now());
            let Some(frame) = passed else { return };
            if first {
                first = false;
                log::info!(
                    "call video: first camera picture {}x{}",
                    frame.width(),
                    frame.height()
                );
            }
            // No preview is made while nobody can see it; the picture still goes out.
            let small = (!preview.unseen()).then(|| frame.scale_to_fit(PREVIEW_MAX_SIDE).to_rgba());
            if let Some(rgba) = small
                && let Some(img) = VideoImage::new(rgba.width, rgba.height, rgba.pixels)
            {
                let on = live
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !*on {
                    return;
                }
                if showing.load(Ordering::Relaxed) {
                    preview.publish(VideoSource::Local, img);
                }
            }
            if let Some(cfg) = pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                log::info!(
                    "call video: now sending {}x{} at {} fps, {} kb/s",
                    cfg.width,
                    cfg.height,
                    cfg.fps,
                    cfg.bitrate_bps / 1000
                );
                // A new size restarts the encoder with a key frame.
                sender.set_config(cfg);
            }
            if key.swap(false, Ordering::Relaxed) {
                sender.request_key();
            }
            let now = Instant::now();
            match sender.push(&frame, now) {
                Ok(Some(encoded)) => {
                    let _ = out.send(encoded);
                }
                Ok(None) => {}
                Err(e) => {
                    if !failed {
                        failed = true;
                        let _ = errs.send(format!("video encoder: {e}"));
                    }
                }
            }
            #[allow(clippy::cast_precision_loss)] // counters, for a log line
            if now.duration_since(stats_at) >= STATS_EVERY {
                let s = sender.stats();
                let secs = now.duration_since(stats_at).as_secs_f64();
                log::info!(
                    "call video tx: {:.1} fps encoded, {} key, {} skipped for the frame rate, {:.0} kb/s",
                    (s.encoded - last.encoded) as f64 / secs,
                    s.keys - last.keys,
                    s.rate_skipped - last.rate_skipped,
                    (s.bytes - last.bytes) as f64 * 8.0 / 1000.0 / secs
                );
                last = s;
                stats_at = now;
            }
        });
        let capture = camera.start(sink, errors);
        Self {
            force_key,
            next_config,
            feed,
            alive,
            show,
            held,
            capture: Some(capture),
        }
    }

    /// Shows the pictures locally or not. The local picture of a camera that stops showing is
    /// the caller's to clear (or replace).
    pub fn set_preview(&self, on: bool) {
        self.show.store(on, Ordering::Relaxed);
    }

    /// Sends black instead of what is captured, and drops what is held back.
    pub fn set_blank(&self, on: bool) {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_blank(on, Instant::now());
        self.request_key();
    }

    /// The next encoded frame is a key frame.
    pub fn request_key(&self) {
        self.force_key.store(true, Ordering::Relaxed);
    }

    /// Encode with `cfg` from the next picture on (a new rung of the ladder). A new size or
    /// frame rate restarts the encoder, so the next frame is a key frame.
    pub fn set_config(&self, cfg: SenderConfig) {
        *self
            .next_config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cfg);
    }
}

impl Drop for Uplink {
    fn drop(&mut self) {
        *self
            .alive
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.capture = None;
        if self.show.load(Ordering::Relaxed) {
            self.feed.clear(VideoSource::Local);
        }
    }
}

/// The peer's video while the call runs: packets in, pictures into the feed.
pub struct Downlink {
    tx: Option<std_mpsc::Sender<VideoPacket>>,
    thread: Option<JoinHandle<()>>,
}

impl Downlink {
    /// Starts the decode thread. `want_key` gets a message whenever the peer should be asked for
    /// a key frame.
    pub fn start(feed: VideoFeed, want_key: UnboundedSender<()>) -> std::io::Result<Self> {
        Self::start_for(
            feed,
            VideoSource::Remote,
            false,
            Box::new(move || {
                let _ = want_key.send(());
            }),
        )
    }

    /// The decode thread of one stream, publishing as `source`. `svc`: a group call member's
    /// stream (SVC units dropped).
    pub fn start_for(
        feed: VideoFeed,
        source: VideoSource,
        svc: bool,
        want_key: Box<dyn Fn() + Send>,
    ) -> std::io::Result<Self> {
        let (tx, rx) = std_mpsc::channel::<VideoPacket>();
        let thread = std::thread::Builder::new()
            .name("zalor-video-rx".into())
            .spawn(move || decode_loop(&rx, &feed, source, svc, want_key.as_ref()))?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    pub fn push(&self, packet: VideoPacket) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(packet);
        }
    }
}

impl Drop for Downlink {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn decode_loop(
    rx: &std_mpsc::Receiver<VideoPacket>,
    feed: &VideoFeed,
    source: VideoSource,
    svc: bool,
    want_key: &dyn Fn(),
) {
    let mut receiver = match VideoReceiver::new() {
        Ok(r) if svc => r.with_svc_filter(),
        Ok(r) => r,
        Err(e) => {
            log::warn!("call video: no H.264 decoder: {e}");
            return;
        }
    };
    let mut stats_at = Instant::now();
    let mut shown = 0u64;
    let mut first = true;
    // Nobody could see the pictures: the decoder starts afresh from a key frame after.
    let mut asleep = false;
    loop {
        let wait = receiver
            .poll_timeout()
            .map_or(Duration::from_millis(100), |t| {
                t.saturating_duration_since(Instant::now())
            });
        match rx.recv_timeout(wait) {
            Ok(p) => {
                if feed.unseen() {
                    asleep = true;
                    continue;
                }
                if std::mem::take(&mut asleep) {
                    let Ok(fresh) = VideoReceiver::new() else {
                        return;
                    };
                    receiver = if svc { fresh.with_svc_filter() } else { fresh };
                    want_key();
                }
                if first {
                    first = false;
                    log::info!(
                        "call video rx: first packet from {} (PT {}{})",
                        p.ssrc,
                        p.pt,
                        if p.pt == KEY_PT { ", key frame" } else { "" }
                    );
                }
                receiver.push(p, Instant::now());
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        receiver.handle_timeout(now);
        while let Some(picture) = receiver.poll_picture() {
            let picture = zalo_call_media::video::limits::to_show(picture);
            if shown == 0 {
                log::info!(
                    "call video rx: first picture decoded, {}x{}",
                    picture.width(),
                    picture.height()
                );
            }
            shown += 1;
            let rgba = picture.to_rgba();
            if let Some(img) = VideoImage::new(rgba.width, rgba.height, rgba.pixels) {
                feed.publish(source, img);
            }
        }
        if receiver.take_key_request() {
            want_key();
        }
        if now.duration_since(stats_at) >= STATS_EVERY {
            let s = receiver.stats();
            log::info!(
                "call video rx: {} packets, {} frames ({} key), {} gaps, {} dropped, {} late; {} decoded, {} decode errors, {} key frame requests",
                s.assembler.packets,
                s.assembler.frames,
                s.assembler.keys,
                s.assembler.gaps,
                s.assembler.dropped,
                s.assembler.late,
                s.decoded,
                s.decode_errors,
                s.key_wanted
            );
            stats_at = now;
        }
    }
    feed.clear(source);
}

/// A simulated peer for the fake backend: its pattern camera is encoded, cut into RTP payloads
/// and put back together and decoded by a [`Downlink`], exactly as the peer's real video would
/// be (only the network is missing). Dropping it stops everything.
pub struct FakePeerVideo {
    _uplink: Uplink,
    _pump: JoinHandle<()>,
}

impl FakePeerVideo {
    pub fn start(feed: &VideoFeed) -> std::io::Result<Self> {
        let (frames_tx, mut frames_rx) = tokio::sync::mpsc::unbounded_channel::<EncodedFrame>();
        let (errors_tx, _errors_rx) = tokio::sync::mpsc::unbounded_channel();
        let (key_tx, mut key_rx) = tokio::sync::mpsc::unbounded_channel();
        // The peer's preview goes to a feed nobody shows.
        let uplink = Uplink::start(
            &mut PatternCamera {
                width: 640,
                height: 360,
                fps: 15,
                tint: 90,
            },
            SenderConfig::default(),
            VideoFeed::new(),
            frames_tx,
            errors_tx,
        );
        let downlink = Downlink::start(feed.clone(), key_tx)?;
        let force = uplink.force_key.clone();
        let pump = std::thread::Builder::new()
            .name("zalor-fake-peer".into())
            .spawn(move || {
                let mut index = 0u64;
                let start = Instant::now();
                while let Some(frame) = frames_rx.blocking_recv() {
                    if key_rx.try_recv().is_ok() {
                        force.store(true, Ordering::Relaxed);
                    }
                    let ts = (start.elapsed().as_millis() as u64 * 90) as u32;
                    let chunks = packetize(&frame.data, MAX_CHUNK);
                    let n = chunks.len();
                    for (i, payload) in chunks.into_iter().enumerate() {
                        downlink.push(VideoPacket {
                            index,
                            ts,
                            pt: if frame.key { KEY_PT } else { DELTA_PT },
                            marker: i + 1 == n,
                            ssrc: 1,
                            payload,
                        });
                        index += 1;
                    }
                }
            })?;
        Ok(Self {
            _uplink: uplink,
            _pump: pump,
        })
    }
}

/// Frames a second of a shared screen (zcall: 10).
pub const SCREEN_FPS: u32 = 10;

/// The encoder profile of a shared screen: at most 1280x720 (text stays readable; 480 px was
/// too blurred on the phone and the Mac, zcall 2026-10-08), 10 fps and `max_kbps`
/// (`zrtc_config.maxShrScreenBr`, 1500 by default).
pub fn screen_config(max_kbps: Option<u32>) -> SenderConfig {
    SenderConfig {
        width: 1280,
        height: 720,
        fps: SCREEN_FPS,
        bitrate_bps: max_kbps.unwrap_or(1500).clamp(300, 4000) * 1000,
        key_interval: Duration::from_secs(5),
    }
}

/// A shared screen as a camera: a monitor through xcap's video recorder (X11, or the
/// xdg-desktop-portal screencast over `PipeWire` on Wayland, where the portal asks the user which
/// screen), or a window grabbed [`SCREEN_FPS`] times a second.
pub struct ScreenCamera {
    pub source: zalor_model::ScreenSource,
}

impl CameraIo for ScreenCamera {
    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let source = self.source.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-screen".into())
            .spawn(move || screen_loop(&source, frames, &flag, &errors));
        if let Err(e) = spawned {
            log::warn!("call video: cannot start the screen capture thread: {e}");
        }
        Box::new(StopOnDrop(stop))
    }
}

#[cfg(not(feature = "screen-share"))]
fn screen_loop(
    _source: &zalor_model::ScreenSource,
    _frames: FrameSink,
    _stop: &AtomicBool,
    errors: &UnboundedSender<String>,
) {
    let _ = errors.send("this build has no screen sharing (feature screen-share)".to_owned());
}

#[cfg(feature = "screen-share")]
fn screen_loop(
    source: &zalor_model::ScreenSource,
    mut frames: FrameSink,
    stop: &AtomicBool,
    errors: &UnboundedSender<String>,
) {
    use zalor_model::ScreenSource;
    let period = Duration::from_secs_f64(1.0 / f64::from(SCREEN_FPS));
    match source {
        ScreenSource::Monitor { id, .. } => {
            let monitor = xcap::Monitor::all()
                .ok()
                .and_then(|all| all.into_iter().find(|m| m.id().ok() == Some(*id)));
            let Some(monitor) = monitor else {
                let _ = errors.send("the screen to share is gone".to_owned());
                return;
            };
            let (recorder, rx) = match monitor.video_recorder() {
                Ok(r) => r,
                Err(e) => {
                    let _ = errors.send(format!("cannot record the screen: {e}"));
                    return;
                }
            };
            if let Err(e) = recorder.start() {
                let _ = errors.send(format!("cannot record the screen: {e}"));
                return;
            }
            log::info!("call video: screen recording started");
            let mut next = Instant::now();
            // The newest picture, said twice more when the screen goes still: the first time it is
            // only queued (see `SCREEN_HOLD`), the second releases it.
            let mut last = None;
            let mut again = 0u8;
            while !stop.load(Ordering::Relaxed) {
                match rx.recv_timeout(SCREEN_HOLD + Duration::from_millis(20)) {
                    Ok(frame) => {
                        let now = Instant::now();
                        if now >= next {
                            next = now + period;
                            if let Some(f) =
                                I420Frame::from_rgba(frame.width, frame.height, &frame.raw)
                            {
                                frames(f);
                            }
                        }
                        last = Some(frame);
                        again = 2;
                    }
                    Err(std_mpsc::RecvTimeoutError::Timeout) => {
                        if again > 0
                            && let Some(frame) = &last
                            && let Some(f) =
                                I420Frame::from_rgba(frame.width, frame.height, &frame.raw)
                        {
                            frames(f);
                            again -= 1;
                        }
                    }
                    Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = errors.send("the screen recording stopped".to_owned());
                        break;
                    }
                }
            }
            let _ = recorder.stop();
            log::info!("call video: screen recording stopped");
        }
        ScreenSource::Window { id, .. } => {
            let mut next = Instant::now();
            let mut failed = false;
            while !stop.load(Ordering::Relaxed) {
                let window = xcap::Window::all()
                    .ok()
                    .and_then(|all| all.into_iter().find(|w| w.id().ok() == Some(*id)));
                match window.map(|w| w.capture_image()) {
                    Some(Ok(img)) if img.width() > 0 && img.height() > 0 => {
                        if let Some(f) =
                            I420Frame::from_rgba(img.width(), img.height(), img.as_raw())
                        {
                            frames(f);
                        }
                    }
                    Some(Err(e)) if !failed => {
                        failed = true;
                        let _ = errors.send(format!("cannot capture the window: {e}"));
                    }
                    None => {
                        let _ = errors.send("the shared window is gone".to_owned());
                        return;
                    }
                    _ => {}
                }
                next += period;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        }
    }
}

#[cfg(test)]
mod held_tests {
    use super::{Held, I420Frame, SCREEN_HOLD};
    use std::time::{Duration, Instant};

    /// Told apart by width.
    fn shot(width: u32) -> I420Frame {
        I420Frame::new(width, 16)
    }

    #[test]
    fn what_was_captured_before_a_pause_never_leaves() {
        let (t0, ms) = (Instant::now(), Duration::from_millis(1));
        let mut held = Held::new(SCREEN_HOLD, false);
        assert!(held.pass(shot(32), t0).is_none(), "held");
        let out = held.pass(shot(48), t0 + SCREEN_HOLD);
        assert_eq!(out.map(|f| f.width()), Some(32));
        // 64 is the private one; the pause arrives a few milliseconds later.
        held.pass(shot(64), t0 + SCREEN_HOLD + 10 * ms);
        held.set_blank(true, t0 + SCREEN_HOLD + 15 * ms);
        held.set_blank(false, t0 + SCREEN_HOLD + 20 * ms);
        for n in 1..40u32 {
            let at = t0 + SCREEN_HOLD + (20 + 50 * n) * ms;
            let out = held.pass(shot(80), at);
            assert_ne!(out.map(|f| f.width()), Some(64));
        }
    }

    #[test]
    fn a_share_that_starts_paused_is_black_from_the_first_picture() {
        let mut held = Held::new(SCREEN_HOLD, true);
        let private = I420Frame::from_rgba(32, 16, &[200; 32 * 16 * 4]).unwrap();
        let bright = private.y()[0];
        let out = held.pass(private, Instant::now()).unwrap();
        assert!(out.y().iter().all(|&p| p != bright));
    }
}

#[cfg(test)]
mod unseen_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::{Downlink, VideoFeed, VideoPacket, VideoSource};

    #[test]
    fn a_camera_that_does_not_open_is_not_one_that_stopped() {
        let running = std::sync::atomic::AtomicBool::new(false);
        let failed = super::camera_error(&running, "busy");
        assert!(failed.starts_with(super::CAMERA_OPEN_FAILED), "{failed}");
        running.store(true, Ordering::SeqCst);
        assert!(super::camera_error(&running, "gone").starts_with(super::CAMERA_STOPPED));
    }

    #[test]
    fn nothing_is_decoded_that_nobody_can_see() {
        let feed = VideoFeed::new();
        feed.set_unseen(true);
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let down = Downlink::start_for(
            feed.clone(),
            VideoSource::Remote,
            false,
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .unwrap();
        let packet = |n: u16| VideoPacket {
            ssrc: 1,
            pt: 97,
            index: u64::from(n),
            ts: u32::from(n) * 3000,
            marker: true,
            payload: vec![0x65, 1, 2, 3],
        };
        down.push(packet(1));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        // Seen again: a key frame is asked for.
        feed.set_unseen(false);
        down.push(packet(2));
        drop(down);
        assert!(asked.load(Ordering::SeqCst) >= 1);
    }
}
