//! What the render thread does when the screen or the memory does not oblige: rules only, so
//! that they are tested on the desktop.

use std::time::{Duration, Instant};

/// Presents that may fail in a row before a surface is given up.
const FAILURES: u32 = 6;

/// How asking the screen for a frame went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Present {
    Shown,
    /// Covered: no frame for now.
    Away,
    /// The screen did not hand a frame over in time.
    Late,
    /// Out of date, lost or refused.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// Nothing until something happens.
    Wait,
    /// Draw again, no sooner than this.
    Retry(Duration),
    /// This surface cannot present: it shows its fallback. The others and the device stay.
    GiveUp,
}

/// A late frame is asked for again: the first of a quiet chat may have nothing after it.
const LATE: Duration = Duration::from_millis(250);

/// When to draw what is `due`, held back until `not_before` after a failure: neither input nor
/// egui asking for a repaint brings it forward.
pub(crate) fn draw_at(due: Option<Instant>, not_before: Option<Instant>) -> Option<Instant> {
    due.map(|due| not_before.map_or(due, |held| due.max(held)))
}

/// `failures` is the surface's count of presents failed in a row.
pub(crate) fn after_present(failures: &mut u32, present: Present) -> Next {
    match present {
        Present::Shown => {
            *failures = 0;
            Next::Wait
        }
        Present::Away => Next::Wait,
        Present::Late => Next::Retry(LATE),
        Present::Failed => {
            *failures = failures.saturating_add(1);
            if *failures >= FAILURES {
                Next::GiveUp
            } else {
                Next::Retry(Duration::from_millis(16 << *failures))
            }
        }
    }
}

/// When memory is short every surface gives its pictures back. One that is not on screen draws
/// no frame that would free them on the graphics device, so that is done by hand.
pub(crate) fn frees_by_hand(on_screen: bool, has_textures: bool) -> bool {
    !on_screen && has_textures
}

#[cfg(test)]
#[path = "recover_tests.rs"]
mod tests;
