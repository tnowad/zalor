//! How long the start took and how often the app was woken, for a tester to read in the
//! diagnostics page and its report. Numbers and fixed words only.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

static MARKS: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
static FRAMES: AtomicU64 = AtomicU64::new(0);
static WAKES: AtomicU64 = AtomicU64::new(0);

/// Notes that `what` is reached; only the first time counts.
pub fn mark(what: &'static str) {
    let now = Instant::now();
    let mut marks = MARKS.lock().unwrap_or_else(PoisonError::into_inner);
    if !marks.iter().any(|(name, _)| *name == what) {
        marks.push((what, now));
    }
}

/// A frame was drawn.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "Android counts them")
)]
pub(crate) fn frame() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// Something outside the window asked for a frame.
pub(crate) fn woken() {
    WAKES.fetch_add(1, Ordering::Relaxed);
}

/// The marks, each with the time since the first, then what was counted since it. Empty where
/// nothing was marked.
pub(crate) fn lines() -> Vec<String> {
    let marks = MARKS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(&(_, first)) = marks.first() else {
        return Vec::new();
    };
    let mut lines: Vec<String> = marks
        .iter()
        .map(|(what, at)| format!("{what}: {} ms", at.duration_since(first).as_millis()))
        .collect();
    let minutes = first.elapsed().as_secs() / 60;
    lines.push(format!(
        "frames drawn: {} in {minutes} min",
        FRAMES.load(Ordering::Relaxed)
    ));
    lines.push(format!(
        "woken from outside: {}",
        WAKES.load(Ordering::Relaxed)
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_counts_once_and_the_counts_are_listed() {
        mark("main");
        mark("window");
        mark("main");
        frame();
        woken();
        let lines = lines();
        assert_eq!(lines.iter().filter(|l| l.starts_with("main:")).count(), 1);
        assert!(lines.iter().any(|l| l.starts_with("window: ")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("frames drawn: ")));
    }
}
