//! Send-side bandwidth estimation for 1-1 video (`docs/re/calls.md` §9.4, §9.5), sans-IO.
//!
//! [`RateController`] picks the rung of the server's ladder (`zrtc_config.bwProfiles`, see
//! [`crate::video::plan_from_zrtc_config`]) our camera is encoded at. The official clients run
//! webrtc's send-side estimator (`GoogCC`); this follows the coarser behaviour of zcall's
//! `native-engine/send-rate.js` (a reimplementation from its behaviour, not a translation), with
//! three signals:
//!
//! - **queueing delay** from transport-cc: every packet we send (audio and video share the
//!   transport-wide sequence) is noted with its send time; the peer's feedback says when each
//!   one arrived. `arrival - send` mixes the two clocks, so only its rise above its own minimum
//!   over the last [`BweConfig::base_window`] counts: the median of a window minus that minimum
//!   is the queue on the path;
//! - **loss**: the share of packets the transport-cc of the window reports missing (when it
//!   covers at least [`BweConfig::min_twcc_packets`]), else the highest `fraction lost` of the
//!   peer's report blocks about our stream;
//! - **no feedback**: no transport-cc for [`BweConfig::feedback_timeout`] while we send video.
//!
//! Every [`RateController::tick`] (once a second) closes a window and decides:
//!
//! - **step down** one rung (two when the loss is at least [`BweConfig::severe_loss`]) when the
//!   feedback timed out, the loss is above [`BweConfig::high_loss`] or the queue above
//!   [`BweConfig::queue_down`]; at most one step per [`BweConfig::down_gap`];
//! - **hold** (reset the clean count) when the window had too little transport-cc, the loss is
//!   at least [`BweConfig::low_loss`] or the queue above [`BweConfig::queue_hold`];
//! - **step up** one rung after [`BweConfig::up_hold`] clean windows in a row, and not within
//!   the backoff after the last step down. The backoff is [`BweConfig::backoff_min`]; a step
//!   down that comes within [`BweConfig::backoff_window`] of a step up (the rung was too much)
//!   doubles it, up to [`BweConfig::backoff_max`]; the first step down after a rung that held
//!   longer resets it.
//!
//! Report blocks alone can make it step down, never up. Nothing moves while no video is sent.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::rtcp::TwccFeedback;
use crate::video::{Rung, VideoPlan, plan_from_zrtc_config};

/// Thresholds and timings of [`RateController`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BweConfig {
    /// Loss above this steps down (`zrtc_config.bweSendSideHighLoss`, 10 %).
    pub high_loss: f64,
    /// Loss at or above this stops steps up (`zrtc_config.bweSendSideLowLoss`, 2 %).
    pub low_loss: f64,
    /// Loss at or above this steps down two rungs at once.
    pub severe_loss: f64,
    /// Queueing delay above this stops steps up.
    pub queue_hold: Duration,
    /// Queueing delay above this steps down.
    pub queue_down: Duration,
    /// At most one step down per this (`vidBweMinResetMs`).
    pub down_gap: Duration,
    /// Clean windows in a row before a step up.
    pub up_hold: u32,
    /// No step up for this long after a step down ...
    pub backoff_min: Duration,
    /// ... doubled, up to this, when the step down came soon after a step up.
    pub backoff_max: Duration,
    /// "Soon after a step up".
    pub backoff_window: Duration,
    /// No transport-cc for this long while sending video steps down.
    pub feedback_timeout: Duration,
    /// The minimum `arrival - send` is taken over this long.
    pub base_window: Duration,
    /// A window whose transport-cc covers fewer packets says nothing about loss.
    pub min_twcc_packets: u32,
    /// Send times kept (by transport-wide sequence number).
    pub sent_keep: usize,
}

impl Default for BweConfig {
    fn default() -> Self {
        Self {
            high_loss: 0.10,
            low_loss: 0.02,
            severe_loss: 0.30,
            queue_hold: Duration::from_millis(40),
            queue_down: Duration::from_millis(150),
            down_gap: Duration::from_secs(2),
            up_hold: 4,
            backoff_min: Duration::from_secs(10),
            backoff_max: Duration::from_mins(1),
            backoff_window: Duration::from_secs(15),
            feedback_timeout: Duration::from_secs(2),
            base_window: Duration::from_secs(15),
            min_twcc_packets: 10,
            sent_keep: 4000,
        }
    }
}

/// A positive percentage (number or numeric string) of `zrtc_config`, as a fraction.
fn percent(v: Option<&Value>) -> Option<f64> {
    let n = v.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })?;
    (n.is_finite() && n > 0.0 && n <= 100.0).then_some(n / 100.0)
}

impl BweConfig {
    /// The defaults with `bweSendSideHighLoss` / `bweSendSideLowLoss` (percent) of a call's
    /// `zrtc_config` (`Value::Null` when there is none).
    pub fn from_zrtc_config(cfg: &Value) -> Self {
        let mut c = Self::default();
        if let Some(h) = percent(cfg.get("bweSendSideHighLoss")) {
            c.high_loss = h;
        }
        if let Some(l) = percent(cfg.get("bweSendSideLowLoss")) {
            c.low_loss = l;
        }
        c.low_loss = c.low_loss.min(c.high_loss);
        c.severe_loss = c.severe_loss.max(c.high_loss);
        c
    }
}

/// Where a window's loss figure came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossSource {
    /// Transport-cc about our packets.
    Twcc,
    /// The peer's RTCP report blocks about our stream (no usable transport-cc).
    ReportBlock,
}

/// Why the rung changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepReason {
    /// [`BweConfig::up_hold`] clean windows.
    Clean,
    Loss(LossSource),
    Queue,
    FeedbackTimeout,
}

/// One change of rung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub at: Instant,
    pub from: Rung,
    pub to: Rung,
    pub reason: StepReason,
}

/// What the controller saw, for logging.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BweStats {
    /// Loss of the last window (0..1), `None` when it had no usable feedback.
    pub loss: Option<f64>,
    pub loss_source: Option<LossSource>,
    /// Queueing delay of the last window, `None` when no send time matched.
    pub queue: Option<Duration>,
    /// What we sent in the last window (audio and video packets noted), kb/s.
    pub send_kbps: u32,
    pub steps_up: u64,
    pub steps_down: u64,
    /// The current wait after a step down before a step up.
    pub backoff: Duration,
    /// Clean windows in a row so far.
    pub clean: u32,
    /// Packets the transport-cc covered / reported missing, in all.
    pub twcc_packets: u64,
    pub twcc_lost: u64,
    /// Report blocks about our stream, in all.
    pub report_blocks: u64,
    pub last_step: Option<Step>,
}

#[derive(Debug, Default)]
struct Window {
    recv: u32,
    lost: u32,
    /// Highest report-block loss of the window (0..1).
    rr: Option<f64>,
    rr_count: u32,
    /// `arrival - send` (ms) of the packets the peer got.
    delays: Vec<f64>,
    bytes: u64,
}

/// The send-side rate controller of one 1-1 video call. Feed it every packet sent and every
/// feedback, call [`Self::tick`] once a second, and encode at [`Self::current`].
#[derive(Debug)]
pub struct RateController {
    cfg: BweConfig,
    ladder: Vec<Rung>,
    level: usize,
    /// Origin of the millisecond clock of the send times.
    epoch: Option<Instant>,
    sent: HashMap<u16, f64>,
    sent_order: VecDeque<u16>,
    /// Highest unwrapped transport-cc reference time (64 ms units, 24 bits on the wire).
    ref_top: Option<i64>,
    win: Window,
    /// `(tick, smallest arrival - send of that window)`.
    bases: VecDeque<(Instant, f64)>,
    last_tick: Option<Instant>,
    last_feedback: Option<Instant>,
    sending_since: Option<Instant>,
    last_down: Option<Instant>,
    last_up: Option<Instant>,
    changes: VecDeque<Rung>,
    stats: BweStats,
    /// Video is off altogether: even the lowest rung did not get through.
    paused: bool,
    /// Bad windows in a row on the lowest rung.
    hopeless: u32,
    paused_at: Option<Instant>,
    pause_change: Option<bool>,
}

/// Bad windows in a row on the lowest rung before video stops, so that the sound has the link.
pub const PAUSE_AFTER: u32 = 4;
/// Clean windows in a row before it comes back.
pub const RESUME_AFTER: u32 = 8;

impl RateController {
    /// Starts on `plan.start` of `plan.ladder` (lowest bitrate first, as
    /// [`plan_from_zrtc_config`] builds it). An empty ladder is replaced by the default one.
    pub fn new(plan: &VideoPlan, cfg: BweConfig) -> Self {
        let plan = if plan.ladder.is_empty() {
            &plan_from_zrtc_config(&Value::Null)
        } else {
            plan
        };
        Self {
            cfg,
            ladder: plan.ladder.clone(),
            level: plan.start.min(plan.ladder.len() - 1),
            epoch: None,
            sent: HashMap::new(),
            sent_order: VecDeque::new(),
            ref_top: None,
            win: Window::default(),
            bases: VecDeque::new(),
            last_tick: None,
            last_feedback: None,
            sending_since: None,
            last_down: None,
            last_up: None,
            changes: VecDeque::new(),
            paused: false,
            hopeless: 0,
            paused_at: None,
            pause_change: None,
            stats: BweStats {
                backoff: cfg.backoff_min,
                ..BweStats::default()
            },
        }
    }

    /// From a call's `zrtc_config`: its ladder and loss thresholds.
    pub fn from_zrtc_config(cfg: &Value) -> Self {
        Self::new(
            &plan_from_zrtc_config(cfg),
            BweConfig::from_zrtc_config(cfg),
        )
    }

    pub fn config(&self) -> &BweConfig {
        &self.cfg
    }

    pub fn ladder(&self) -> &[Rung] {
        &self.ladder
    }

    /// The rung to encode at.
    pub fn current(&self) -> Rung {
        self.ladder[self.level]
    }

    /// Its index in [`Self::ladder`].
    pub fn index(&self) -> usize {
        self.level
    }

    pub fn stats(&self) -> BweStats {
        self.stats
    }

    /// The next rung change not yet taken (in order).
    pub fn poll_change(&mut self) -> Option<Rung> {
        self.changes.pop_front()
    }

    /// Whether video should not be sent at all now.
    pub fn video_paused(&self) -> bool {
        self.paused
    }

    /// The pause beginning (`true`) or ending, once.
    pub fn poll_pause(&mut self) -> Option<bool> {
        self.pause_change.take()
    }

    /// Stops the video (the lowest rung was too much for [`PAUSE_AFTER`] windows).
    fn pause(&mut self, now: Instant) {
        // Soon after it came back: it was too early, wait longer this time.
        if let Some(up) = self.last_up {
            self.stats.backoff = if now.saturating_duration_since(up) < self.cfg.backoff_window {
                (self.stats.backoff * 2).min(self.cfg.backoff_max)
            } else {
                self.cfg.backoff_min
            };
        }
        self.paused = true;
        self.paused_at = Some(now);
        self.pause_change = Some(true);
        self.stats.clean = 0;
        self.hopeless = 0;
        log::info!("bwe: video paused so that the sound gets through");
    }

    /// While paused only the sound is sent, and its feedback says how the link is.
    fn try_resume(&mut self, now: Instant, clean: bool) {
        self.stats.clean = if clean { self.stats.clean + 1 } else { 0 };
        let waited = self
            .paused_at
            .is_none_or(|t| now.saturating_duration_since(t) >= self.stats.backoff);
        if self.stats.clean >= RESUME_AFTER && waited {
            self.paused = false;
            self.pause_change = Some(false);
            self.stats.clean = 0;
            self.last_up = Some(now);
            log::info!("bwe: video resumes");
        }
    }

    fn ms(&mut self, now: Instant) -> f64 {
        let epoch = *self.epoch.get_or_insert(now);
        if now >= epoch {
            now.duration_since(epoch).as_secs_f64() * 1000.0
        } else {
            -epoch.duration_since(now).as_secs_f64() * 1000.0
        }
    }

    /// A packet we sent (audio or video) with transport-wide sequence `tw_seq`, `size` bytes.
    pub fn on_packet_sent(&mut self, tw_seq: u16, size: usize, now: Instant) {
        let ms = self.ms(now);
        if self.sent.insert(tw_seq, ms).is_none() {
            self.sent_order.push_back(tw_seq);
        }
        while self.sent_order.len() > self.cfg.sent_keep.max(1) {
            if let Some(old) = self.sent_order.pop_front() {
                self.sent.remove(&old);
            }
        }
        self.win.bytes += size as u64;
    }

    fn unwrap_ref(&mut self, r: u32) -> i64 {
        let r = i64::from(r & 0xff_ffff);
        let u = match self.ref_top {
            None => r,
            Some(top) => {
                let mut u = r + (top - (top & 0xff_ffff));
                if u - top > 0x80_0000 {
                    u -= 0x100_0000;
                } else if top - u > 0x80_0000 {
                    u += 0x100_0000;
                }
                u
            }
        };
        if self.ref_top.is_none_or(|t| u > t) {
            self.ref_top = Some(u);
        }
        u
    }

    /// Transport-cc feedback about our packets (from the peer, not one of ours).
    pub fn on_twcc(&mut self, fb: &TwccFeedback, now: Instant) {
        #[allow(clippy::cast_precision_loss)] // 24 bits plus a few wraps
        let mut arrival = self.unwrap_ref(fb.ref_units) as f64 * 64.0;
        let mut deltas = fb.delta_q.iter();
        let (mut recv, mut lost) = (0u32, 0u32);
        for (i, &st) in fb.status.iter().enumerate() {
            match st {
                0 => lost += 1,
                1 | 2 => {
                    let Some(&d) = deltas.next() else { break };
                    arrival += f64::from(d) / 4.0;
                    recv += 1;
                    let seq = fb.base.wrapping_add(i as u16);
                    if let Some(&sent) = self.sent.get(&seq) {
                        self.win.delays.push(arrival - sent);
                    }
                }
                _ => {}
            }
        }
        if recv + lost == 0 {
            return;
        }
        self.win.recv += recv;
        self.win.lost += lost;
        self.last_feedback = Some(now);
    }

    /// A report block of the peer about our stream: its `fraction lost` (n / 256).
    pub fn on_report_block(&mut self, fraction_lost: u8, _now: Instant) {
        let f = f64::from(fraction_lost) / 256.0;
        self.win.rr = Some(self.win.rr.map_or(f, |m: f64| m.max(f)));
        self.win.rr_count += 1;
    }

    fn set(&mut self, level: usize, reason: StepReason, now: Instant) {
        let from = self.current();
        self.level = level;
        let to = self.current();
        self.stats.last_step = Some(Step {
            at: now,
            from,
            to,
            reason,
        });
        self.changes.push_back(to);
        log::info!(
            "bwe: {}x{} {} fps {} kb/s -> {}x{} {} fps {} kb/s ({reason:?}; loss {:?}, queue {:?})",
            from.width,
            from.height,
            from.fps,
            from.kbps,
            to.width,
            to.height,
            to.fps,
            to.kbps,
            self.stats.loss,
            self.stats.queue,
        );
    }

    /// Closes the window: its loss, queueing delay and send rate into the stats. Returns
    /// whether its transport-cc covered enough packets.
    fn measure(&mut self, now: Instant) -> bool {
        let w = std::mem::take(&mut self.win);
        let total = w.recv + w.lost;
        self.stats.twcc_packets += u64::from(total);
        self.stats.twcc_lost += u64::from(w.lost);
        self.stats.report_blocks += u64::from(w.rr_count);
        let elapsed = self
            .last_tick
            .map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64());
        self.last_tick = Some(now);
        self.stats.send_kbps = if elapsed > 0.0 {
            #[allow(clippy::cast_precision_loss, clippy::cast_sign_loss)] // positive, small
            let kbps = (w.bytes as f64 * 8.0 / elapsed / 1000.0).round() as u32;
            kbps
        } else {
            0
        };
        let twcc = total >= self.cfg.min_twcc_packets.max(1);
        let (loss, source) = if twcc {
            (
                Some(f64::from(w.lost) / f64::from(total)),
                Some(LossSource::Twcc),
            )
        } else if let Some(rr) = w.rr {
            (Some(rr), Some(LossSource::ReportBlock))
        } else {
            (None, None)
        };
        let mut delays = w.delays;
        let queue = if delays.is_empty() {
            None
        } else {
            delays.sort_by(f64::total_cmp);
            self.bases.push_back((now, delays[0]));
            while self
                .bases
                .front()
                .is_some_and(|&(t, _)| now.saturating_duration_since(t) > self.cfg.base_window)
            {
                self.bases.pop_front();
            }
            let base = self
                .bases
                .iter()
                .map(|&(_, v)| v)
                .fold(f64::INFINITY, f64::min);
            let q = (delays[delays.len() / 2] - base).max(0.0);
            Some(Duration::from_secs_f64(q / 1000.0))
        };
        self.stats.loss = loss;
        self.stats.loss_source = source;
        self.stats.queue = queue;
        twcc
    }

    /// Closes the window (call once a second) and moves on the ladder. `sending_video`: our
    /// camera was sent during the window; nothing moves otherwise.
    pub fn tick(&mut self, now: Instant, sending_video: bool) {
        let twcc = self.measure(now);
        let (loss, source, queue) = (self.stats.loss, self.stats.loss_source, self.stats.queue);

        if !sending_video && !self.paused {
            self.hopeless = 0;
            self.sending_since = None;
            self.stats.clean = 0;
            return;
        }
        let since = *self.sending_since.get_or_insert(now);
        let fb_ref = self.last_feedback.map_or(since, |f| f.max(since));
        let timed_out = now.saturating_duration_since(fb_ref) >= self.cfg.feedback_timeout;
        let loss_v = loss.unwrap_or(0.0);
        let down = if timed_out {
            Some(StepReason::FeedbackTimeout)
        } else if loss_v > self.cfg.high_loss {
            Some(StepReason::Loss(source.unwrap_or(LossSource::Twcc)))
        } else if queue.is_some_and(|q| q > self.cfg.queue_down) {
            Some(StepReason::Queue)
        } else {
            None
        };
        let hold =
            !twcc || loss_v >= self.cfg.low_loss || queue.is_some_and(|q| q > self.cfg.queue_hold);
        if self.paused {
            self.try_resume(now, down.is_none() && !hold);
            return;
        }
        self.hopeless = if down.is_some() && self.level == 0 {
            self.hopeless + 1
        } else {
            0
        };
        // Video that has just come back is on trial: one bad window is enough.
        let trial = self.paused_at.is_some()
            && self
                .last_up
                .is_some_and(|t| now.saturating_duration_since(t) < self.cfg.backoff_window);
        if self.hopeless >= if trial { 1 } else { PAUSE_AFTER } {
            self.pause(now);
            return;
        }
        if let Some(reason) = down {
            self.stats.clean = 0;
            let gap_ok = self
                .last_down
                .is_none_or(|t| now.saturating_duration_since(t) >= self.cfg.down_gap);
            if self.level > 0 && gap_ok {
                let steps =
                    if matches!(reason, StepReason::Loss(_)) && loss_v >= self.cfg.severe_loss {
                        2
                    } else {
                        1
                    };
                // The first step down since a step up: soon after it, that rung was too much
                // (wait longer next time); long after it, the rung held (back to the minimum).
                if let Some(up) = self.last_up
                    && self.last_down.is_none_or(|d| up > d)
                {
                    self.stats.backoff =
                        if now.saturating_duration_since(up) < self.cfg.backoff_window {
                            (self.stats.backoff * 2).min(self.cfg.backoff_max)
                        } else {
                            self.cfg.backoff_min
                        };
                }
                self.last_down = Some(now);
                self.stats.steps_down += 1;
                self.set(self.level.saturating_sub(steps), reason, now);
            }
            return;
        }
        if hold {
            self.stats.clean = 0;
            return;
        }
        self.stats.clean += 1;
        let backoff_ok = self
            .last_down
            .is_none_or(|t| now.saturating_duration_since(t) >= self.stats.backoff);
        if self.stats.clean >= self.cfg.up_hold && self.level + 1 < self.ladder.len() && backoff_ok
        {
            self.stats.clean = 0;
            self.last_up = Some(now);
            self.stats.steps_up += 1;
            self.set(self.level + 1, StepReason::Clean, now);
        }
    }
}
