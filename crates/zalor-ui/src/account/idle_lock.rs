//! "Lock after a time without use": the app lock engages when no zalor window had a key, the
//! pointer or a touch for the chosen time. A running call and a playing video count as use.
//!
//! The time is the wall clock's, so that a computer's sleep counts. Nothing is polled: one repaint
//! is asked for the moment the lock is due.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use egui::{Context, Event, ImeEvent};

/// The choices, in minutes; 0 is off.
pub(crate) const CHOICES: [u16; 6] = [0, 1, 5, 15, 30, 60];

/// A wake this long after the lock was due was not the timer's: the computer slept, and what
/// seemed to be going on did not.
const LATE_MS: i64 = 60_000;

#[cfg(test)]
thread_local! {
    pub(crate) static MADE_UP_NOW: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn now_ms() -> i64 {
    #[cfg(test)]
    if let Some(now) = MADE_UP_NOW.get() {
        return now;
    }
    super::app_lock_tries::now_ms()
}

/// How long zalor has not been used.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Watch {
    last: i64,
    /// 0 while nothing is to be locked.
    limit: i64,
    busy: bool,
    due: bool,
}

impl Watch {
    /// Notices that the time ran out.
    fn check(&mut self, now: i64) {
        // A clock set back must not put the lock off.
        self.last = self.last.min(now);
        if self.limit == 0 || self.due {
            return;
        }
        let over = now - self.last - self.limit;
        if over >= 0 {
            if self.busy && over < LATE_MS {
                self.last = now;
            } else {
                self.due = true;
            }
        }
    }

    /// A key, the pointer or a touch. Too late if the time had run out before it.
    pub(crate) fn used(&mut self, now: i64) {
        self.check(now);
        if !self.due {
            self.last = now;
        }
    }

    /// Takes the current limit and whether a call or a video goes on. Returns true when zalor
    /// is to be locked now.
    pub(crate) fn follow(&mut self, now: i64, limit: i64, busy: bool) -> bool {
        if limit == 0 {
            *self = Self {
                last: now,
                ..Self::default()
            };
            return false;
        }
        if self.limit == 0 {
            self.last = now;
        }
        self.limit = limit;
        self.check(now);
        // The end of a call starts the time anew, like its course.
        if !self.due && (busy || self.busy) {
            self.last = now;
        }
        self.busy = busy;
        self.due
    }

    /// When the lock is to engage, for the timer.
    pub(crate) fn deadline(&self) -> Option<i64> {
        (self.limit > 0).then(|| self.last + self.limit)
    }

    /// When whatever hides content behind the lock is to do so even though no window has run.
    pub(crate) fn hide_from(&self) -> Option<i64> {
        let slack = if self.busy { LATE_MS } else { 0 };
        self.deadline().map(|at| at + slack)
    }
}

pub(crate) type Shared = Arc<Mutex<Watch>>;

pub(crate) fn locked(watch: &Shared) -> MutexGuard<'_, Watch> {
    watch.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the person did this: not what the system sends by itself.
pub(crate) fn by_a_person(event: &Event) -> bool {
    matches!(
        event,
        Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::Text(_)
            | Event::Key { pressed: true, .. }
            | Event::PointerMoved(_)
            | Event::PointerButton { .. }
            | Event::MouseWheel { .. }
            | Event::Zoom(_)
            | Event::Rotate(_)
            | Event::Touch { .. }
            | Event::AccessKitActionRequest(_)
    ) || matches!(
        event,
        // Not the input method coming and going, which the system does by itself.
        Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) if !text.is_empty()
    )
}

/// Listens to every window of `ctx`: each pass of each viewport starts here, popouts included.
pub(crate) fn listen(ctx: &Context, watch: Shared) {
    ctx.on_begin_pass(
        "zalor-idle-lock",
        Arc::new(move |ui| {
            let used = ui.input(|i| i.events.iter().any(by_a_person));
            let mut watch = locked(&watch);
            if used {
                watch.used(now_ms());
            } else {
                watch.check(now_ms());
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn watching(limit: i64) -> Watch {
        let mut w = Watch::default();
        assert!(!w.follow(0, limit, false));
        w
    }

    #[test]
    fn locks_after_the_time_without_use_and_not_before() {
        let mut w = watching(5 * MIN);
        assert!(!w.follow(5 * MIN - 1, 5 * MIN, false));
        w.used(5 * MIN - 1);
        assert!(!w.follow(10 * MIN - 2, 5 * MIN, false));
        assert!(w.follow(10 * MIN - 1, 5 * MIN, false));
    }

    #[test]
    fn input_after_a_sleep_is_too_late() {
        let mut w = watching(5 * MIN);
        w.used(120 * MIN);
        assert!(w.follow(120 * MIN, 5 * MIN, false));
    }

    #[test]
    fn a_call_or_video_puts_it_off_and_starts_it_anew() {
        let mut w = watching(MIN);
        assert!(!w.follow(MIN / 2, MIN, true));
        // The timer, a little late, while the call goes on.
        assert!(!w.follow(MIN / 2 + MIN + 20, MIN, true));
        let mut w = watching(MIN);
        assert!(!w.follow(10, MIN, true));
        assert!(!w.follow(40_000, MIN, false));
        assert!(!w.follow(99_999, MIN, false));
        assert!(w.follow(100_000, MIN, false));
    }

    #[test]
    fn sleeping_through_a_call_still_locks() {
        let mut w = watching(5 * MIN);
        assert!(!w.follow(MIN, 5 * MIN, true));
        assert!(w.follow(180 * MIN, 5 * MIN, true));
    }

    #[test]
    fn off_never_locks_and_turning_it_on_starts_now() {
        let mut w = watching(0);
        assert!(!w.follow(600 * MIN, 0, false));
        assert_eq!(w.deadline(), None);
        assert!(!w.follow(700 * MIN, MIN, false));
        assert_eq!(w.deadline(), Some(701 * MIN));
    }

    #[test]
    fn a_clock_set_back_does_not_put_it_off() {
        let mut w = Watch::default();
        w.follow(100 * MIN, 5 * MIN, false);
        assert!(!w.follow(MIN, 5 * MIN, false));
        assert!(w.follow(6 * MIN, 5 * MIN, false));
    }
}
