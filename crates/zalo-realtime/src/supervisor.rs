//! Reconnect policy, connection status and resume detection.
//!
//! The policy is a reimplementation of the official PC client's socket retry
//! logic (`docs/re/pc-network.md`, "Reconnect"): per-failure round-one delays
//! of 2, 3, 5 and 8 s for up to 8 retries, then a round two of Fibonacci
//! multiples of 2 s capped at 60 s, every delay stretched by up to
//! `retry_noise_factor` (20 %) of noise. Close codes 3000 and 3003 are retried
//! (`close_and_retry_codes`), 3003 after the official 60 s fallback delay;
//! only a cmd 3000 frame (`MAX_CONNECTION`) ends the client. Endpoints are
//! rotated on connect, establish and ping failures (`rotate_error_codes`
//! 4001, 5011, 5012) and the client goes back to the first one after
//! `reset_endpoint` (300 s).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crate::event::{DisconnectReason, RealtimeEvent, TerminalReason};

/// When to retry, and when to move to another `zpw_ws` endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Round-one delays: retry `n` (1-based) waits `steps[n - 1]`, or the
    /// last step once `n` runs past the list. Official: 2, 3, 5, 8 s.
    pub steps: Vec<Duration>,
    /// Retries in round one before round two starts. Official: 8.
    pub round_one: u32,
    /// Round two waits `fib(k) * round_two_unit` (fib 1, 2, 3, 5, 8, ...)
    /// for its `k`-th retry, capped at `max_delay`. Official: 2 s.
    pub round_two_unit: Duration,
    /// Cap of round two (before noise). Official: 60 s.
    pub max_delay: Duration,
    /// Delay after the server kicked the connection (close 3001/3003), for
    /// every retry. The official client has no schedule for 3003 and falls
    /// back to its 60 s default.
    pub kicked_delay: Duration,
    /// Each delay is stretched by a random 0..=`noise_percent` % (official
    /// `retry_noise_factor` 0.2: `delay * (1 + 0.2 * random)`).
    pub noise_percent: u8,
    /// Consecutive endpoint failures (connect, establish timeout, ping
    /// timeout) on one endpoint before moving to the next. The official
    /// client moves only after round one of that error; zalor moves sooner.
    pub rotate_after: u32,
    /// After moving away from the first endpoint, go back to it on the next
    /// connect once this long has passed (official `reset_endpoint` 300 s).
    pub reset_endpoint: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            steps: [2, 3, 5, 8].map(Duration::from_secs).to_vec(),
            round_one: 8,
            round_two_unit: Duration::from_secs(2),
            max_delay: Duration::from_mins(1),
            kicked_delay: Duration::from_mins(1),
            noise_percent: 20,
            rotate_after: 2,
            reset_endpoint: Duration::from_mins(5),
        }
    }
}

/// Whether the system says there is no network at all.
static OFFLINE: AtomicBool = AtomicBool::new(false);

/// The longest wait while offline: the system says when a network is back, and asks for a
/// reconnect then.
const OFFLINE_DELAY: Duration = Duration::from_mins(5);

/// Told by an app that hears about the network (Android). Offline, retries are far apart.
pub fn set_offline(offline: bool) {
    OFFLINE.store(offline, Ordering::Relaxed);
}

impl RetryPolicy {
    /// Delay before retry number `failures` (1-based, consecutive failures)
    /// after a disconnect for `reason`. `random` is any u64, for the noise.
    pub fn delay(&self, reason: &DisconnectReason, failures: u32, random: u64) -> Duration {
        let base = match FailureClass::of(reason) {
            FailureClass::Immediate => return Duration::ZERO,
            FailureClass::Kicked => self.kicked_delay,
            FailureClass::Endpoint | FailureClass::Other => self.base_delay(failures),
        };
        let base = if OFFLINE.load(Ordering::Relaxed) {
            OFFLINE_DELAY
        } else {
            base
        };
        self.with_noise(base, random)
    }

    /// The delay before noise: round one, then round two.
    pub fn base_delay(&self, failures: u32) -> Duration {
        let n = failures.max(1);
        if n <= self.round_one {
            let i = (n as usize - 1).min(self.steps.len().saturating_sub(1));
            return self.steps.get(i).copied().unwrap_or(self.max_delay);
        }
        let k = n - self.round_one;
        let fib = fibonacci(k);
        let ms = self
            .round_two_unit
            .as_millis()
            .saturating_mul(u128::from(fib))
            .min(self.max_delay.as_millis());
        Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }

    fn with_noise(&self, base: Duration, random: u64) -> Duration {
        let spread = base.as_millis() * u128::from(self.noise_percent.min(100)) / 100;
        if spread == 0 {
            return base;
        }
        let ms = base.as_millis() + u128::from(random) % (spread + 1);
        Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }

    /// Whether `reason` counts toward moving to another endpoint.
    pub fn counts_for_rotation(reason: &DisconnectReason) -> bool {
        FailureClass::of(reason) == FailureClass::Endpoint
    }

    /// Whether `reason` counts as a failure at all (a requested reconnect
    /// does not grow the backoff).
    pub fn is_failure(reason: &DisconnectReason) -> bool {
        FailureClass::of(reason) != FailureClass::Immediate
    }
}

/// `fib(1) = 1, fib(2) = 2, fib(3) = 3, 5, 8, ...` (the official cache starts
/// at `[1, 2]`), saturating.
fn fibonacci(k: u32) -> u64 {
    let (mut a, mut b) = (1u64, 2u64);
    for _ in 1..k {
        (a, b) = (b, a.saturating_add(b));
    }
    a
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureClass {
    /// Reconnect right away (requested, or a stale connection after sleep).
    Immediate,
    /// The endpoint could not be reached or stopped answering.
    Endpoint,
    /// The server kicked this connection.
    Kicked,
    Other,
}

impl FailureClass {
    fn of(reason: &DisconnectReason) -> Self {
        match reason {
            DisconnectReason::Requested
            | DisconnectReason::StalePong
            | DisconnectReason::Backlog => Self::Immediate,
            DisconnectReason::Connect(_)
            | DisconnectReason::HttpStatus(_)
            | DisconnectReason::EstablishTimeout
            | DisconnectReason::PingTimeout
            | DisconnectReason::Eof
            | DisconnectReason::Io(_) => Self::Endpoint,
            DisconnectReason::Closed {
                code: Some(3001 | 3003),
                ..
            } => Self::Kicked,
            _ => Self::Other,
        }
    }
}

/// What a [`SessionCheck`] found out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionVerdict {
    /// An authenticated call worked: the session is fine, so the rejections
    /// were a glitch.
    Valid,
    /// The server says the session is gone (`error_code` 600 or 102).
    Expired,
    /// The check could not tell (no network, a server error).
    Unknown,
}

/// A cheap authenticated HTTP call the client makes after repeated
/// authentication rejections, to tell an expired session from a transient
/// failure. The websocket cannot tell: the official socket code never reads
/// the reason for a rejected cmd 1 (`docs/re/pc-network.md`, "Session expiry").
pub trait SessionCheck: Send + Sync {
    fn check(&self) -> Pin<Box<dyn Future<Output = SessionVerdict> + Send + '_>>;
}

/// The connection as a UI shows it, derived from [`RealtimeEvent`]s with
/// [`RealtimeEvent::connection_status`].
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    /// Opening a socket or waiting for the cmd 1 handshake.
    Connecting { attempt: u32 },
    /// Authenticated.
    Connected,
    /// Lost; retry number `attempt` (consecutive failures) starts in `next_in`.
    Reconnecting {
        attempt: u32,
        next_in: Duration,
        reason: DisconnectReason,
    },
    /// Stopped for good (shut down, retries exhausted, a terminal close code).
    Disconnected { reason: TerminalReason },
    /// cmd 3000: another Zalo Web/PC session took the realtime connection.
    /// Not retried; reconnecting would take it back from that session.
    TakenOver,
}

zalo_redact::redacted_debug!(
    enum ConnectionStatus {
        Connecting,
        Connected,
        Reconnecting,
        Disconnected,
        TakenOver,
    }
);

impl RealtimeEvent {
    /// The connection status this event moves to, for the lifecycle events
    /// (`Connecting`, `Connected`, `Disconnected`, `Terminated`).
    pub fn connection_status(&self) -> Option<ConnectionStatus> {
        Some(match self {
            Self::Connecting { attempt, .. } => ConnectionStatus::Connecting { attempt: *attempt },
            Self::Connected { .. } => ConnectionStatus::Connected,
            Self::Disconnected {
                reason,
                retry_in,
                attempt,
            } => ConnectionStatus::Reconnecting {
                attempt: *attempt,
                next_in: *retry_in,
                reason: reason.clone(),
            },
            Self::Terminated(TerminalReason::SessionTakenOver) => ConnectionStatus::TakenOver,
            Self::Terminated(reason) => ConnectionStatus::Disconnected {
                reason: reason.clone(),
            },
            _ => return None,
        })
    }
}

/// Notices a system suspend: the wall clock moved much further than the
/// monotonic clock between two checks (Linux `CLOCK_MONOTONIC`, which
/// `Instant` and tokio's timers use, stops while suspended). A wall-clock
/// step (NTP, a manual change) looks the same; reconnecting then is harmless.
///
/// The detector is pure: callers pass both readings, so it can be driven by
/// any clock.
#[derive(Debug, Clone)]
pub struct ResumeDetector {
    threshold: Duration,
    last: Option<(SystemTime, std::time::Instant)>,
}

impl ResumeDetector {
    /// Reports a resume when the wall clock ran ahead of the monotonic one
    /// by more than `threshold`.
    pub fn new(threshold: Duration) -> Self {
        Self {
            threshold,
            last: None,
        }
    }

    /// Record a reading; `Some(gap)` (how far the wall clock ran ahead) when
    /// it suggests the system slept since the previous one.
    pub fn check(&mut self, wall: SystemTime, mono: std::time::Instant) -> Option<Duration> {
        let prev = self.last.replace((wall, mono))?;
        let wall_elapsed = wall.duration_since(prev.0).unwrap_or_default();
        let mono_elapsed = mono.saturating_duration_since(prev.1);
        let gap = wall_elapsed.saturating_sub(mono_elapsed);
        (gap > self.threshold).then_some(gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> RetryPolicy {
        RetryPolicy {
            noise_percent: 0,
            ..RetryPolicy::default()
        }
    }

    #[test]
    fn official_schedule() {
        let p = quiet();
        let secs: Vec<u64> = (1..=16)
            .map(|n| p.delay(&DisconnectReason::Eof, n, 0).as_secs())
            .collect();
        // Round one 2, 3, 5, 8 (x5 to 8 retries), then fib * 2 s capped at 60.
        assert_eq!(secs, [2, 3, 5, 8, 8, 8, 8, 8, 2, 4, 6, 10, 16, 26, 42, 60]);
        assert_eq!(
            p.delay(&DisconnectReason::Eof, 1000, 0),
            Duration::from_mins(1)
        );
    }

    #[test]
    fn classes() {
        let p = quiet();
        assert_eq!(p.delay(&DisconnectReason::Requested, 5, 0), Duration::ZERO);
        assert_eq!(p.delay(&DisconnectReason::StalePong, 1, 0), Duration::ZERO);
        let kick = DisconnectReason::Closed {
            code: Some(3003),
            reason: String::new(),
        };
        assert_eq!(p.delay(&kick, 1, 0), Duration::from_mins(1));
        let not_auth = DisconnectReason::Closed {
            code: Some(3000),
            reason: String::new(),
        };
        assert_eq!(p.delay(&not_auth, 1, 0), Duration::from_secs(2));
        assert!(RetryPolicy::counts_for_rotation(
            &DisconnectReason::PingTimeout
        ));
        assert!(!RetryPolicy::counts_for_rotation(&not_auth));
        assert!(!RetryPolicy::is_failure(&DisconnectReason::Requested));
    }

    #[test]
    fn noise_only_stretches() {
        let p = RetryPolicy::default();
        for r in [0, 1, 399, 400, u64::MAX, 12345] {
            let d = p.delay(&DisconnectReason::Eof, 1, r).as_millis();
            assert!((2000..=2400).contains(&d), "{d}");
        }
    }

    #[test]
    fn resume_detection() {
        let mut d = ResumeDetector::new(Duration::from_secs(30));
        let (w, m) = (SystemTime::UNIX_EPOCH, std::time::Instant::now());
        assert_eq!(d.check(w, m), None);
        let s = Duration::from_secs;
        // Normal ticking.
        assert_eq!(d.check(w + s(5), m + s(5)), None);
        // Small drift.
        assert_eq!(d.check(w + s(15), m + s(10)), None);
        // An hour asleep: wall +3600 s, monotonic +5 s.
        assert_eq!(d.check(w + s(3615), m + s(15)), Some(s(3595)));
        // A backwards wall step is not a resume.
        assert_eq!(d.check(w + s(10), m + s(20)), None);
    }
}
