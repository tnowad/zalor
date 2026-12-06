//! Adaptive jitter buffer for 20 ms Opus frames.
//!
//! Packets are keyed by the extended RTP sequence number (`roc << 16 | seq`,
//! [`zalo_call::relay::AudioPacket::index`]). The playout clock (the sound
//! card) calls [`JitterBuffer::pull`] every 20 ms. The target depth follows the
//! measured arrival jitter (RFC 3550 §6.4.1 estimator) between
//! [`JitterConfig::min_delay`] and [`JitterConfig::max_delay`]; the native
//! engine uses the server's `minAudioDelayMs` (80-100 ms) as the floor.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::codec::FRAME_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitterConfig {
    /// Least buffer depth (`zrtc_config.minAudioDelayMs`; 100 ms by default).
    pub min_delay: Duration,
    /// Most buffer depth (`maxAudioDelayMs` / `audioJitterMax`; 200 ms).
    pub max_delay: Duration,
    /// Frames of concealment before the buffer goes quiet and rebuffers.
    pub max_conceal: u32,
    /// A sequence jump of more than this many frames is a restart: flush.
    pub reset_gap: u32,
}

impl Default for JitterConfig {
    fn default() -> Self {
        Self {
            min_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(200),
            max_conceal: 5,
            reset_gap: 250,
        }
    }
}

/// What to play for the next 20 ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Playout {
    /// The packet due now.
    Packet(Vec<u8>),
    /// The packet due now is missing but the next one is here: decode its
    /// in-band FEC.
    Fec(Vec<u8>),
    /// Missing: conceal (Opus PLC).
    Conceal,
    /// Nothing to play (buffering, or the stream stopped).
    Silence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JitterStats {
    pub received: u64,
    pub played: u64,
    pub late: u64,
    pub duplicate: u64,
    pub fec: u64,
    pub concealed: u64,
    /// Frames dropped to shrink the buffer.
    pub dropped: u64,
    pub underruns: u64,
    pub resets: u64,
}

#[derive(Debug)]
pub struct JitterBuffer {
    cfg: JitterConfig,
    packets: BTreeMap<u32, Vec<u8>>,
    /// The index played next.
    next: Option<u32>,
    playing: bool,
    concealed_run: u32,
    since_drop: u32,
    /// Interarrival jitter estimate, ms.
    jitter_ms: f64,
    last_arrival: Option<(u32, Instant)>,
    target: u32,
    stats: JitterStats,
}

const FRAME_MS_F: f64 = FRAME_MS as f64;

fn frames(d: Duration) -> u32 {
    u32::try_from(d.as_millis().div_ceil(u128::from(FRAME_MS))).unwrap_or(u32::MAX)
}

/// `a - b` as a signed frame distance.
fn dist(a: u32, b: u32) -> i64 {
    i64::from(a.wrapping_sub(b).cast_signed())
}

impl JitterBuffer {
    pub fn new(cfg: JitterConfig) -> Self {
        let min = frames(cfg.min_delay).max(1);
        Self {
            cfg,
            packets: BTreeMap::new(),
            next: None,
            playing: false,
            concealed_run: 0,
            since_drop: 0,
            jitter_ms: 0.0,
            last_arrival: None,
            target: min,
            stats: JitterStats::default(),
        }
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    /// Current target depth in frames.
    pub fn target_frames(&self) -> u32 {
        self.target
    }

    /// Frames buffered from the next due one to the newest.
    pub fn depth_frames(&self) -> u32 {
        let first = self.next.or_else(|| self.packets.keys().next().copied());
        match (first, self.packets.last_key_value()) {
            (Some(n), Some((&last, _))) if dist(last, n) >= 0 => {
                u32::try_from(dist(last, n) + 1).unwrap_or(u32::MAX)
            }
            _ => 0,
        }
    }

    pub fn push(&mut self, index: u32, payload: Vec<u8>, now: Instant) {
        self.stats.received += 1;
        if let Some(n) = self.next {
            let d = dist(index, n);
            if d.unsigned_abs() > u64::from(self.cfg.reset_gap) {
                self.reset();
            } else if d < 0 {
                self.stats.late += 1;
                return;
            }
        }
        if self.packets.contains_key(&index) {
            self.stats.duplicate += 1;
            return;
        }
        self.packets.insert(index, payload);
        self.note_arrival(index, now);
    }

    pub fn pull(&mut self) -> Playout {
        if !self.playing {
            // Buffering: start from the oldest packet once deep enough.
            if self.packets.is_empty() || self.depth_frames() < self.target {
                return Playout::Silence;
            }
            self.next = self.packets.keys().next().copied();
            self.playing = true;
        }
        let Some(n) = self.next else {
            return Playout::Silence;
        };
        // Too deep: skip one frame, at most every 10 pulls.
        self.since_drop = self.since_drop.saturating_add(1);
        if self.depth_frames() > self.target + 2
            && self.since_drop >= 10
            && self.packets.remove(&n).is_some()
        {
            self.stats.dropped += 1;
            self.since_drop = 0;
            self.next = Some(n.wrapping_add(1));
            return self.pull_due();
        }
        self.pull_due()
    }

    fn pull_due(&mut self) -> Playout {
        let Some(n) = self.next else {
            return Playout::Silence;
        };
        if let Some(p) = self.packets.remove(&n) {
            self.next = Some(n.wrapping_add(1));
            self.concealed_run = 0;
            self.stats.played += 1;
            return Playout::Packet(p);
        }
        if self.packets.is_empty() {
            self.stats.underruns += 1;
            if self.concealed_run >= self.cfg.max_conceal {
                // The stream stopped (mute, DTX, network): go quiet and
                // rebuffer from whatever comes next.
                self.playing = false;
                self.next = None;
                return Playout::Silence;
            }
        }
        self.concealed_run += 1;
        self.next = Some(n.wrapping_add(1));
        if let Some(next) = self.packets.get(&n.wrapping_add(1)) {
            self.stats.fec += 1;
            Playout::Fec(next.clone())
        } else {
            self.stats.concealed += 1;
            Playout::Conceal
        }
    }

    fn reset(&mut self) {
        self.packets.clear();
        self.next = None;
        self.playing = false;
        self.concealed_run = 0;
        self.last_arrival = None;
        self.stats.resets += 1;
    }

    fn note_arrival(&mut self, index: u32, now: Instant) {
        if let Some((li, lt)) = self.last_arrival {
            let di = dist(index, li);
            if di <= 0 {
                return;
            }
            #[allow(clippy::cast_precision_loss)]
            let expected = di as f64 * FRAME_MS_F;
            let got = now.saturating_duration_since(lt).as_secs_f64() * 1000.0;
            self.jitter_ms += ((got - expected).abs() - self.jitter_ms) / 16.0;
            let min = frames(self.cfg.min_delay).max(1);
            let max = frames(self.cfg.max_delay).max(min);
            // One frame plus four times the jitter.
            #[allow(clippy::cast_sign_loss)]
            let want = ((FRAME_MS_F + 4.0 * self.jitter_ms) / FRAME_MS_F).ceil() as u32;
            self.target = want.clamp(min, max);
        }
        self.last_arrival = Some((index, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(min_ms: u64) -> JitterConfig {
        JitterConfig {
            min_delay: Duration::from_millis(min_ms),
            ..JitterConfig::default()
        }
    }

    fn pkt(i: u32) -> Vec<u8> {
        i.to_be_bytes().to_vec()
    }

    #[test]
    fn buffers_to_target_then_plays_in_order() {
        let t = Instant::now();
        let mut j = JitterBuffer::new(cfg(60));
        assert_eq!(j.target_frames(), 3);
        for (k, i) in [11u32, 10, 12].into_iter().enumerate() {
            assert_eq!(j.pull(), Playout::Silence);
            j.push(i, pkt(i), t + Duration::from_millis(20 * k as u64));
        }
        assert_eq!(j.pull(), Playout::Packet(pkt(10)));
        assert_eq!(j.pull(), Playout::Packet(pkt(11)));
        assert_eq!(j.pull(), Playout::Packet(pkt(12)));
    }

    #[test]
    fn loss_uses_fec_then_plc_then_goes_quiet() {
        let t = Instant::now();
        let mut j = JitterBuffer::new(cfg(20));
        let at = |i: u32| t + Duration::from_millis(20 * u64::from(i));
        j.push(1, pkt(1), at(1));
        j.push(3, pkt(3), at(3));
        assert_eq!(j.pull(), Playout::Packet(pkt(1)));
        assert_eq!(j.pull(), Playout::Fec(pkt(3)));
        assert_eq!(j.pull(), Playout::Packet(pkt(3)));
        // Late arrival of 2 is dropped.
        j.push(2, pkt(2), at(4));
        assert_eq!(j.stats().late, 1);
        for _ in 0..5 {
            assert_eq!(j.pull(), Playout::Conceal);
        }
        assert_eq!(j.pull(), Playout::Silence);
        // Restarts with the next packet.
        j.push(40, pkt(40), at(40));
        assert_eq!(j.target_frames(), 1);
        assert_eq!(j.pull(), Playout::Packet(pkt(40)));
        let s = j.stats();
        assert_eq!((s.fec, s.concealed, s.played), (1, 5, 3));
    }

    #[test]
    fn duplicates_and_resets() {
        let t = Instant::now();
        let mut j = JitterBuffer::new(cfg(20));
        j.push(5, pkt(5), t);
        j.push(5, pkt(5), t);
        assert_eq!(j.stats().duplicate, 1);
        assert_eq!(j.pull(), Playout::Packet(pkt(5)));
        // The peer restarted its sequence far away.
        j.push(70_000, pkt(70_000), t);
        assert_eq!(j.stats().resets, 1);
        assert_eq!(j.pull(), Playout::Packet(pkt(70_000)));
    }

    #[test]
    fn target_follows_jitter_and_drops_when_deep() {
        let t0 = Instant::now();
        let mut j = JitterBuffer::new(JitterConfig {
            min_delay: Duration::from_millis(40),
            max_delay: Duration::from_millis(200),
            ..JitterConfig::default()
        });
        // Bursty arrivals: 5 frames every 100 ms.
        for i in 0..100u32 {
            j.push(
                i,
                pkt(i),
                t0 + Duration::from_millis(u64::from(i / 5) * 100),
            );
        }
        assert!(j.target_frames() > 2, "{}", j.target_frames());
        assert!(j.target_frames() <= 10);
        // 100 frames queued against a small target: the buffer shrinks.
        for _ in 0..100 {
            j.pull();
        }
        assert!(j.stats().dropped > 0);
    }
}
