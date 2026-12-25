//! The per-frame steps of a video call: [`VideoSender`] between the camera and
//! [`zalo_call::relay::RelaySession::send_video_frame`], [`VideoReceiver`] between
//! [`zalo_call::relay::RelayEvent::Video`] and the screen.

use std::time::{Duration, Instant};

use zalo_call::video::{AssemblerStats, FrameAssembler, VideoPacket, VideoPlan};

use super::codec::{EncodedFrame, EncoderSettings, H264Decoder, H264Encoder, VideoError};
use super::frame::I420Frame;

/// What the sender aims for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SenderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    /// A key frame at least this often.
    pub key_interval: Duration,
}

impl Default for SenderConfig {
    /// Zalo PC's camera profile before the server's ladder is known: 640x360, 15 fps, 300 kb/s.
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            fps: 15,
            bitrate_bps: 300_000,
            key_interval: Duration::from_secs(10),
        }
    }
}

impl SenderConfig {
    /// The start rung of the call's plan ([`zalo_call::video::plan_from_zrtc_config`]).
    pub fn from_plan(plan: &VideoPlan) -> Self {
        let r = plan.start_rung();
        Self {
            width: r.width & !1,
            height: r.height & !1,
            fps: r.fps.max(1),
            bitrate_bps: r.kbps.saturating_mul(1000),
            key_interval: plan.key_interval,
        }
    }
}

/// Counters of a [`VideoSender`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SenderStats {
    /// Pictures offered.
    pub offered: u64,
    /// Pictures skipped to keep the frame rate.
    pub rate_skipped: u64,
    pub encoded: u64,
    pub keys: u64,
    pub bytes: u64,
}

/// Camera pictures → H.264 frames for the relay: frame-rate gate, scaling to the rung size
/// (centre cut, no bars), key frames on the first frame, on request, and every key interval.
#[derive(Debug)]
pub struct VideoSender {
    cfg: SenderConfig,
    encoder: Option<H264Encoder>,
    /// The size `encoder` was made for.
    size: (u32, u32),
    next_due: Option<Instant>,
    last_key: Option<Instant>,
    force_key: bool,
    stats: SenderStats,
    /// Encoding lighter on a computer that cannot keep up.
    load: LoadGovernor,
}

impl VideoSender {
    pub fn new(cfg: SenderConfig) -> Self {
        Self {
            cfg,
            encoder: None,
            size: (0, 0),
            next_due: None,
            last_key: None,
            force_key: true,
            stats: SenderStats::default(),
            load: LoadGovernor::default(),
        }
    }

    pub fn config(&self) -> SenderConfig {
        self.cfg
    }

    pub fn stats(&self) -> SenderStats {
        self.stats
    }

    /// The next encoded frame is a key frame (the peer's PLI / FIR, or the relay's
    /// [`zalo_call::relay::KeyRequest::Start`]).
    pub fn request_key(&mut self) {
        self.force_key = true;
    }

    /// Another rung: the encoder restarts at the next picture (with a key frame).
    pub fn set_config(&mut self, cfg: SenderConfig) {
        if cfg != self.cfg {
            self.cfg = cfg;
            self.encoder = None;
            self.force_key = true;
        }
    }

    /// One camera picture taken at `now`. `None` when it was skipped (frame rate) or the encoder
    /// gave nothing.
    pub fn push(
        &mut self,
        frame: &I420Frame,
        now: Instant,
    ) -> Result<Option<EncodedFrame>, VideoError> {
        self.stats.offered += 1;
        // A schedule, not "at least 1/fps since the last one": a 15 fps camera has frames 55 to
        // 75 ms apart, and a minimum gap let only 9 of every 15 through (zcall).
        let cfg = self.load.lighten(self.cfg);
        let interval = Duration::from_secs_f64(1.0 / f64::from(cfg.fps.max(1)));
        if let Some(due) = self.next_due {
            if now + interval / 2 < due {
                self.stats.rate_skipped += 1;
                return Ok(None);
            }
            self.next_due =
                Some((due + interval).max(now.checked_sub(interval / 2).unwrap_or(now)));
        } else {
            self.next_due = Some(now + interval);
        }
        let (width, height) = oriented(&cfg, frame, cfg!(target_os = "android"));
        if self.encoder.is_none() || self.size != (width, height) {
            self.size = (width, height);
            self.encoder = Some(H264Encoder::new(EncoderSettings {
                width,
                height,
                fps: cfg.fps,
                bitrate_bps: cfg.bitrate_bps,
            })?);
            self.force_key = true;
        }
        let key = self.force_key
            || self
                .last_key
                .is_none_or(|t| now.saturating_duration_since(t) >= self.cfg.key_interval);
        let started = Instant::now();
        let scaled = frame.scale_cover(width, height);
        let encoder = self.encoder.as_mut().expect("created above");
        let out = encoder.encode(&scaled, key)?;
        if self.load.observe(started.elapsed(), interval) {
            // Another size or rate: the next picture starts a new encoder.
            self.encoder = None;
        }
        if let Some(e) = &out {
            self.stats.encoded += 1;
            self.stats.bytes += e.data.len() as u64;
            if e.key {
                self.stats.keys += 1;
                self.last_key = Some(now);
                self.force_key = false;
            }
        }
        Ok(out)
    }
}

/// The steps down a slow computer takes: (frame rate, side length) as thirds and quarters.
const LIGHTER: [(u32, u32); 3] = [(3, 4), (2, 4), (2, 3)];
/// Frames averaged before a step is taken.
const LOAD_WINDOW: u32 = 45;

/// Watches how long a picture takes to encode against the time there is for one, and asks for
/// fewer and smaller pictures when the computer cannot keep up, so that the call's sound and
/// the window stay smooth.
#[derive(Debug, Default)]
pub struct LoadGovernor {
    level: usize,
    spent: Duration,
    budget: Duration,
    frames: u32,
    calm: u32,
}

impl LoadGovernor {
    /// One encoded picture: how long it took and how long there is between two. `true` when the
    /// level changed.
    pub fn observe(&mut self, took: Duration, interval: Duration) -> bool {
        self.spent += took;
        self.budget += interval;
        self.frames += 1;
        if self.frames < LOAD_WINDOW {
            return false;
        }
        let share = self.spent.as_secs_f64() / self.budget.as_secs_f64().max(1e-6);
        (self.spent, self.budget, self.frames) = (Duration::ZERO, Duration::ZERO, 0);
        // Over 60 % of the time: a step down. Under 20 % several times: a step back up.
        if share > 0.6 && self.level < LIGHTER.len() {
            self.level += 1;
            self.calm = 0;
            return true;
        }
        self.calm = if share < 0.2 { self.calm + 1 } else { 0 };
        if self.calm >= 5 && self.level > 0 {
            self.level -= 1;
            self.calm = 0;
            return true;
        }
        false
    }

    /// `cfg` as this computer can encode it.
    pub fn lighten(&self, mut cfg: SenderConfig) -> SenderConfig {
        let Some(&(rate, side)) = self.level.checked_sub(1).and_then(|i| LIGHTER.get(i)) else {
            return cfg;
        };
        cfg.fps = (cfg.fps * rate / 4).max(5);
        cfg.width = (cfg.width * side / 4).max(160) & !1;
        cfg.height = (cfg.height * side / 4).max(90) & !1;
        cfg
    }
}

/// The size to encode `frame` at. A phone held upright sends an upright picture (`upright`):
/// the rung's sides are swapped, not most of the picture cut away.
fn oriented(cfg: &SenderConfig, frame: &I420Frame, upright: bool) -> (u32, u32) {
    if upright && frame.height() > frame.width() && cfg.width > cfg.height {
        (cfg.height, cfg.width)
    } else {
        (cfg.width, cfg.height)
    }
}

/// Counters of a [`VideoReceiver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReceiverStats {
    pub assembler: AssemblerStats,
    pub decoded: u64,
    pub decode_errors: u64,
    /// Times the receiver wanted a key frame from the peer.
    pub key_wanted: u64,
}

/// The peer's video packets → decoded pictures. It wants a key frame from the peer (ask with
/// [`zalo_call::relay::RelaySession::request_key_frame`], which keeps it to one a second) when
/// the stream started without one, after a hole, and after a decoder error. Damaged frames are
/// still decoded: the phone sends key frames rarely, and waiting for the next one would freeze
/// the picture for many seconds.
#[derive(Debug)]
pub struct VideoReceiver {
    assembler: FrameAssembler,
    decoder: H264Decoder,
    want_key: bool,
    /// Drop the H.264 SVC units first (group call members).
    strip_svc: bool,
    stats: ReceiverStats,
}

impl VideoReceiver {
    pub fn new() -> Result<Self, VideoError> {
        Ok(Self {
            assembler: FrameAssembler::default(),
            decoder: H264Decoder::new()?,
            want_key: false,
            strip_svc: false,
            stats: ReceiverStats::default(),
        })
    }

    pub fn stats(&self) -> ReceiverStats {
        ReceiverStats {
            assembler: self.assembler.stats(),
            ..self.stats
        }
    }

    /// A group call member's stream: drop the H.264 SVC units (14, 15, 20) before decoding, so
    /// the base layer decodes as plain AVC.
    #[must_use]
    pub fn with_svc_filter(mut self) -> Self {
        self.strip_svc = true;
        self
    }

    pub fn push(&mut self, packet: VideoPacket, now: Instant) {
        self.assembler.push(packet, now);
        if !self.assembler.started() {
            self.want(); // video without a key frame so far
        }
    }

    pub fn handle_timeout(&mut self, now: Instant) {
        self.assembler.handle_timeout(now);
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        self.assembler.poll_timeout()
    }

    /// The next decoded picture.
    pub fn poll_picture(&mut self) -> Option<I420Frame> {
        while let Some(frame) = self.assembler.poll_frame() {
            if frame.after_gap {
                self.want();
            }
            let data = if self.strip_svc {
                zalo_call::group_media::strip_svc(&frame.data)
            } else {
                frame.data
            };
            match self.decoder.decode(&data) {
                Ok(Some(picture)) => {
                    self.stats.decoded += 1;
                    return Some(picture);
                }
                Ok(None) => {}
                Err(_) => {
                    self.stats.decode_errors += 1;
                    self.want();
                }
            }
        }
        None
    }

    /// Whether to ask the peer for a key frame now (once per reason).
    pub fn take_key_request(&mut self) -> bool {
        std::mem::take(&mut self.want_key)
    }

    fn want(&mut self) {
        if !self.want_key {
            self.stats.key_wanted += 1;
        }
        self.want_key = true;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_slow_computer_encodes_less_and_recovers() {
        use super::{LoadGovernor, SenderConfig};
        use std::time::Duration;
        let cfg = SenderConfig {
            width: 640,
            height: 360,
            fps: 20,
            ..SenderConfig::default()
        };
        let ms = Duration::from_millis;
        let mut g = LoadGovernor::default();
        let changes = (0..45 * 5).filter(|_| g.observe(ms(45), ms(50))).count();
        assert_eq!(changes, 3, "three steps and no further");
        let light = g.lighten(cfg);
        assert_eq!((light.width, light.height, light.fps), (480, 270, 10));
        for _ in 0..45 * 15 {
            g.observe(ms(2), ms(100));
        }
        assert_eq!(g.lighten(cfg), cfg);
    }

    use super::*;

    #[test]
    fn an_upright_picture_keeps_its_shape_on_a_phone() {
        let cfg = SenderConfig::default();
        let portrait = I420Frame::new(480, 640);
        assert_eq!(oriented(&cfg, &portrait, true), (360, 640));
        assert_eq!(oriented(&cfg, &portrait, false), (640, 360));
        assert_eq!(oriented(&cfg, &I420Frame::new(640, 480), true), (640, 360));
    }
}
