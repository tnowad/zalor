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
}

/// The default camera through nokhwa.
pub struct SystemCamera;

#[cfg(feature = "call-camera")]
impl CameraIo for SystemCamera {
    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        use zalo_call_media::video::camera::{CameraCapture, CameraChoice};
        let errs = errors.clone();
        match CameraCapture::start(&CameraChoice::default(), frames, move |e| {
            let _ = errs.send(e.to_string());
        }) {
            Ok(capture) => {
                log::info!("call video: camera opened");
                Box::new(capture)
            }
            Err(e) => {
                let _ = errors.send(format!("cannot open the camera: {e}"));
                Box::new(())
            }
        }
    }
}

/// Lean dev build (`cargo dev`): no camera capture is compiled in.
#[cfg(not(feature = "call-camera"))]
impl CameraIo for SystemCamera {
    fn start(
        &mut self,
        _frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        let _ = errors.send("this build has no camera support (feature call-camera)".to_owned());
        Box::new(())
    }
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

/// Our camera while it is on: preview into the feed, H.264 frames out.
pub struct Uplink {
    force_key: Arc<AtomicBool>,
    feed: VideoFeed,
    /// Cleared (under its lock) before the preview is removed, so a picture still on its way
    /// from the camera thread cannot bring it back.
    alive: Arc<std::sync::Mutex<bool>>,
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
        log::info!(
            "call video: sending {}x{} at {} fps, {} kb/s, key frame at least every {:?}",
            cfg.width,
            cfg.height,
            cfg.fps,
            cfg.bitrate_bps / 1000,
            cfg.key_interval
        );
        let force_key = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(std::sync::Mutex::new(true));
        let live = alive.clone();
        let mut sender = VideoSender::new(cfg);
        let key = force_key.clone();
        let preview = feed.clone();
        let errs = errors.clone();
        let mut failed = false;
        let mut stats_at = Instant::now();
        let mut last = SenderStats::default();
        let mut first = true;
        let sink: FrameSink = Box::new(move |frame: I420Frame| {
            if first {
                first = false;
                log::info!(
                    "call video: first camera picture {}x{}",
                    frame.width(),
                    frame.height()
                );
            }
            let small = frame.scale_to_fit(PREVIEW_MAX_SIDE);
            let rgba = small.to_rgba();
            if let Some(img) = VideoImage::new(rgba.width, rgba.height, rgba.pixels) {
                let on = live
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !*on {
                    return;
                }
                preview.publish(VideoSource::Local, img);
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
            feed,
            alive,
            capture: Some(capture),
        }
    }

    /// The next encoded frame is a key frame.
    pub fn request_key(&self) {
        self.force_key.store(true, Ordering::Relaxed);
    }
}

impl Drop for Uplink {
    fn drop(&mut self) {
        *self
            .alive
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.capture = None;
        self.feed.clear(VideoSource::Local);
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
        let (tx, rx) = std_mpsc::channel::<VideoPacket>();
        let thread = std::thread::Builder::new()
            .name("zalor-video-rx".into())
            .spawn(move || decode_loop(&rx, &feed, &want_key))?;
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
    want_key: &UnboundedSender<()>,
) {
    let mut receiver = match VideoReceiver::new() {
        Ok(r) => r,
        Err(e) => {
            log::warn!("call video: no H.264 decoder: {e}");
            return;
        }
    };
    let mut stats_at = Instant::now();
    let mut shown = 0u64;
    let mut first = true;
    loop {
        let wait = receiver
            .poll_timeout()
            .map_or(Duration::from_millis(100), |t| {
                t.saturating_duration_since(Instant::now())
            });
        match rx.recv_timeout(wait) {
            Ok(p) => {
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
                feed.publish(VideoSource::Remote, img);
            }
        }
        if receiver.take_key_request() {
            let _ = want_key.send(());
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
    feed.clear(VideoSource::Remote);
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
