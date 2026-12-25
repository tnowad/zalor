//! A group call on a hopeless link: when to stop our video and take only the speaker's.
//!
//! The SFU is not known to report on what we send, so the link is judged by the sound that
//! does not arrive (`docs/re/calls.md` §10.5): one reading a second, as a share of 1.

use std::time::{Duration, Instant};

/// Readings in a row this bad before pausing.
const BAD: f32 = 0.15;
const PAUSE_AFTER: u32 = 4;
/// Readings in a row this clean before coming back.
const CLEAN: f32 = 0.03;
const RESUME_AFTER: u32 = 8;
/// The least time paused; doubled each time coming back fails.
const BACKOFF: Duration = Duration::from_secs(10);
const BACKOFF_MAX: Duration = Duration::from_mins(1);
/// Pausing again this soon after coming back counts as failing.
const TRIAL: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub struct WeakLink {
    bad: u32,
    clean: u32,
    paused: Option<Instant>,
    resumed: Option<Instant>,
    backoff: Duration,
}

impl Default for WeakLink {
    fn default() -> Self {
        Self {
            bad: 0,
            clean: 0,
            paused: None,
            resumed: None,
            backoff: BACKOFF,
        }
    }
}

impl WeakLink {
    pub fn is_weak(&self) -> bool {
        self.paused.is_some()
    }

    /// Takes a reading; `Some` when the verdict changes.
    pub fn sample(&mut self, lost: f32, now: Instant) -> Option<bool> {
        self.bad = if lost > BAD { self.bad + 1 } else { 0 };
        self.clean = if lost < CLEAN { self.clean + 1 } else { 0 };
        if let Some(since) = self.paused {
            if self.clean >= RESUME_AFTER && now.saturating_duration_since(since) >= self.backoff {
                self.paused = None;
                self.resumed = Some(now);
                self.bad = 0;
                return Some(false);
            }
            return None;
        }
        let trial = self
            .resumed
            .is_some_and(|t| now.saturating_duration_since(t) < TRIAL);
        if self.bad < if trial { 1 } else { PAUSE_AFTER } {
            return None;
        }
        self.backoff = if trial {
            (self.backoff * 2).min(BACKOFF_MAX)
        } else {
            BACKOFF
        };
        self.paused = Some(now);
        self.clean = 0;
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_on_a_hopeless_link_and_comes_back_without_swinging() {
        let t0 = Instant::now();
        let mut link = WeakLink::default();
        let mut changes = Vec::new();
        // A link that can never carry the video: good only while it is paused.
        for s in 0..600 {
            let lost = if link.is_weak() { 0.0 } else { 0.4 };
            if let Some(weak) = link.sample(lost, t0 + Duration::from_secs(s)) {
                changes.push((s, weak));
            }
        }
        assert_eq!(changes[0], (3, true));
        // Each try to come back is further from the last, up to a minute.
        let resumed: Vec<u64> = changes.iter().filter(|c| !c.1).map(|c| c.0).collect();
        assert!(resumed.len() <= 12, "{changes:?}");
        assert!(resumed.windows(2).last().unwrap().iter().is_sorted());
        assert!(resumed[resumed.len() - 1] - resumed[resumed.len() - 2] >= 60);
    }

    #[test]
    fn a_single_bad_second_changes_nothing() {
        let t0 = Instant::now();
        let mut link = WeakLink::default();
        for s in 0..100 {
            let lost = if s % 3 == 0 { 0.5 } else { 0.0 };
            assert_eq!(link.sample(lost, t0 + Duration::from_secs(s)), None);
        }
    }
}
