//! Keeping the picture with the sound.
//!
//! The audio clock ([`zalor_audio::Feed::clock_ms`]) is the master while sound plays: it only
//! moves as samples reach the speaker. A picture early for it waits, a picture late for it is
//! dropped (up to a few in a row), one in time is shown. Without sound, or once the sound has
//! run out before the picture, the wall clock takes over from where the audio clock was.

use std::time::{Duration, Instant};

/// A picture up to this early (ms) is shown now.
pub const EARLY_MS: i64 = 12;
/// A picture later than this (ms) is dropped to catch up.
pub const LATE_MS: i64 = 90;
/// Pictures dropped in a row before one is shown anyway (a slow machine still shows motion).
pub const MAX_DROPS: u32 = 8;

/// What to do with a decoded picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Draw it now.
    Show,
    /// Not yet: look again after this long.
    Wait(Duration),
    /// Too late: skip it.
    Drop,
}

/// What to do with a picture due at `pts_ms` when the clock reads `clock_ms`. `drops` is how many
/// pictures were dropped in a row just before.
pub fn verdict(pts_ms: u64, clock_ms: u64, drops: u32) -> Verdict {
    let ahead = i64::try_from(pts_ms).unwrap_or(i64::MAX) - i64::try_from(clock_ms).unwrap_or(0);
    if ahead > EARLY_MS {
        Verdict::Wait(Duration::from_millis(
            u64::try_from(ahead - EARLY_MS).unwrap_or(0),
        ))
    } else if ahead < -LATE_MS && drops < MAX_DROPS {
        Verdict::Drop
    } else {
        Verdict::Show
    }
}

/// The clock the pictures follow.
#[derive(Clone, Debug)]
pub struct MasterClock {
    /// The last reading, in media milliseconds.
    last_ms: u64,
    /// While running without audio: `last_ms` at `since`.
    since: Option<Instant>,
    /// Media milliseconds per millisecond of the wall clock.
    speed: f64,
}

impl MasterClock {
    /// Stopped at `ms`.
    pub fn new(ms: u64) -> Self {
        Self {
            last_ms: ms,
            since: None,
            speed: 1.0,
        }
    }

    /// Runs the wall clock at `speed` times real time from `now`.
    pub fn set_speed(&mut self, speed: f64, now: Instant) {
        if self.since.is_some() {
            self.read(None, now);
        }
        self.speed = speed;
    }

    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn start(&mut self, now: Instant) {
        self.since = Some(now);
    }

    /// Freezes at the current reading.
    pub fn stop(&mut self, now: Instant) {
        self.last_ms = self.read(None, now);
        self.since = None;
    }

    /// Jumps to `ms` (a seek), keeping the running state.
    pub fn seek(&mut self, ms: u64, now: Instant) {
        self.last_ms = ms;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }

    /// The time now. `audio_ms` is the audio clock while sound is playing (it wins), `None` when
    /// there is no sound or it has run out (the wall clock continues from the last reading).
    pub fn read(&mut self, audio_ms: Option<u64>, now: Instant) -> u64 {
        match (audio_ms, self.since) {
            (Some(a), Some(_)) => {
                self.last_ms = a;
                self.since = Some(now);
            }
            (Some(a), None) => self.last_ms = a,
            (None, Some(since)) => {
                let real = now.saturating_duration_since(since).as_secs_f64();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a few seconds of milliseconds, never negative"
                )]
                let elapsed = (real * 1000.0 * self.speed) as u64;
                // Keeps the fraction of a millisecond for the next reading.
                if elapsed > 0 {
                    self.last_ms = self.last_ms.saturating_add(elapsed);
                    self.since = Some(now);
                }
            }
            (None, None) => {}
        }
        self.last_ms
    }

    /// The last reading, without moving the clock.
    pub fn last(&self) -> u64 {
        self.last_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_in_time_are_shown_early_ones_wait_late_ones_drop() {
        assert_eq!(verdict(1000, 1000, 0), Verdict::Show);
        assert_eq!(verdict(1010, 1000, 0), Verdict::Show);
        assert_eq!(verdict(1000, 1050, 0), Verdict::Show);
        assert_eq!(
            verdict(1100, 1000, 0),
            Verdict::Wait(Duration::from_millis(100 - EARLY_MS as u64))
        );
        assert_eq!(verdict(1000, 1100, 0), Verdict::Drop);
        // After too many drops in a row one is shown anyway.
        assert_eq!(verdict(1000, 5000, MAX_DROPS - 1), Verdict::Drop);
        assert_eq!(verdict(1000, 5000, MAX_DROPS), Verdict::Show);
    }

    #[test]
    fn the_audio_clock_wins_while_there_is_sound() {
        let t0 = Instant::now();
        let mut c = MasterClock::new(0);
        assert!(!c.running());
        // Stopped: audio readings are followed, wall time does nothing.
        assert_eq!(c.read(None, t0 + Duration::from_secs(5)), 0);
        c.start(t0);
        assert_eq!(c.read(Some(40), t0 + Duration::from_millis(10)), 40);
        // The audio stalls (underrun): the clock stalls with it, not the wall clock.
        assert_eq!(c.read(Some(40), t0 + Duration::from_millis(500)), 40);
    }

    #[test]
    fn the_wall_clock_continues_when_the_sound_runs_out_or_is_absent() {
        let t0 = Instant::now();
        let mut c = MasterClock::new(0);
        c.start(t0);
        assert_eq!(c.read(None, t0 + Duration::from_millis(100)), 100);
        assert_eq!(c.read(None, t0 + Duration::from_millis(350)), 350);
        // Sound ended at 1000 ms of media time while the picture goes on.
        assert_eq!(c.read(Some(1000), t0 + Duration::from_millis(400)), 1000);
        assert_eq!(c.read(None, t0 + Duration::from_millis(650)), 1250);
    }

    #[test]
    fn pause_freezes_and_seek_jumps() {
        let t0 = Instant::now();
        let mut c = MasterClock::new(0);
        c.start(t0);
        c.stop(t0 + Duration::from_millis(200));
        assert_eq!(c.last(), 200);
        assert_eq!(c.read(None, t0 + Duration::from_secs(9)), 200);
        c.seek(5000, t0 + Duration::from_secs(9));
        assert_eq!(c.read(None, t0 + Duration::from_secs(10)), 5000);
        c.start(t0 + Duration::from_secs(10));
        c.seek(100, t0 + Duration::from_secs(11));
        assert_eq!(c.read(None, t0 + Duration::from_millis(11_250)), 350);
    }
}
