//! What is kept of a crash, and offering it once at the next start.
//!
//! A panic writes its place and stack, never its message. The record is dropped again when
//! the run ends normally ([`clean_exit`]): a panic that was caught, or that only ended one
//! helper thread, is in the log but is not a crash. The system's own reason for the last
//! exit (Android) is added by [`system_exit`].

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use zalo_redact::report::{reduce, short_path};

use super::{now_secs, read, remove, ring, save, stamp};

pub(super) const PENDING: &str = "crash.txt";
pub(super) const LAST: &str = "last-crash.txt";
/// The time of the newest system exit record already looked at.
const SEEN: &str = "exit-seen";
const FRAMES: usize = 60;

static PANICKED: AtomicBool = AtomicBool::new(false);

/// Records panics, then runs the hook that was there. Call after
/// [`zalo_redact::install_panic_hook`].
pub fn install_hook() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let location = info.location().map(|l| (l.file(), l.line()));
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        let thread = std::thread::current();
        record(thread.name().unwrap_or(""), location, &message, &trace);
        before(info);
    }));
}

/// The record of a panic. Only the place, the stack's names and listed error words.
pub(crate) fn describe(
    thread: &str,
    location: Option<(&str, u32)>,
    message: &str,
    trace: &str,
) -> String {
    let thread: String = thread
        .chars()
        .filter(|c| c.is_ascii_alphabetic() || *c == '-')
        .take(40)
        .collect();
    let mut out = format!(
        "crash at {} in zalor {}\nthread: {thread}\n",
        stamp(now_secs()),
        env!("CARGO_PKG_VERSION")
    );
    if let Some((file, line)) = location {
        let _ = writeln!(out, "place: {}:{line}", short_path(file));
    }
    let _ = writeln!(out, "reason: {}", reduce(message, ring::codes()));
    out.push_str("stack:\n");
    for line in trace.lines().take(FRAMES * 2) {
        let line = line.trim();
        if let Some(at) = line.strip_prefix("at ") {
            let _ = writeln!(out, "    at {}", short_path(at));
        } else {
            let _ = writeln!(out, "  {line}");
        }
    }
    out
}

fn record(thread: &str, location: Option<(&str, u32)>, message: &str, trace: &str) {
    // The first panic is the one that matters; later ones often follow from it.
    if !PANICKED.swap(true, Ordering::SeqCst) {
        save(PENDING, &describe(thread, location, message, trace));
    }
}

/// The run ended as it should.
pub fn clean_exit() {
    if PANICKED.load(Ordering::SeqCst) {
        remove(PENDING);
    }
}

/// Why the system says the last process ended. `reason` is a fixed word; `serious` ones
/// are offered to the user like a crash. Each is taken once.
pub fn system_exit(reason: &'static str, at_ms: i64, serious: bool) {
    let seen = read(SEEN).and_then(|s| s.trim().parse::<i64>().ok());
    if seen.is_some_and(|s| at_ms <= s) {
        return;
    }
    save(SEEN, &at_ms.to_string());
    log::info!("the system's reason for the last exit: {reason}");
    if serious {
        let mut text = read(PENDING).unwrap_or_default();
        let _ = writeln!(text, "system exit: {reason} at {}", stamp(at_ms / 1000));
        save(PENDING, &text);
    }
}

/// Whether the last run left a crash the user has not been offered. Answers once.
pub(crate) fn take_pending() -> bool {
    let Some(text) = read(PENDING) else {
        return false;
    };
    save(LAST, &text);
    remove(PENDING);
    true
}

/// The last crash, for the report and the page.
pub(crate) fn last() -> Option<String> {
    read(LAST)
}
