//! What is kept of a crash, and offering it once at the next start.
//!
//! A panic writes its place and stack, never its message. The record is dropped again when
//! the run ends normally ([`clean_exit`]), and a panic that is caught
//! ([`zalo_redact::catching`]) writes none: it is in the log but is not a crash. At the next
//! start what is left becomes the last crash, to be offered ([`keep_previous`]). The
//! system's own reason for the last exit (Android) is added by [`system_exit`].

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use zalo_redact::report::{reduce, short_path};

use super::{dir, now_secs, read, read_in, ring, save_in, stamp};

/// The panics of this run.
pub(super) const PENDING: &str = "crash.txt";
pub(super) const LAST: &str = "last-crash.txt";
/// Present while the last crash has not been offered.
const OFFER: &str = "crash-offer";
/// The time of the newest system exit record already looked at.
const SEEN: &str = "exit-seen";
const FRAMES: usize = 60;
/// Panics of one run that are recorded: a helper thread's first, and the one that ends it.
const RECORDS: usize = 3;

static RECORDED: AtomicUsize = AtomicUsize::new(0);

/// Records panics, then runs the hook that was there. Call after
/// [`zalo_redact::install_panic_hook`].
pub fn install_hook() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !zalo_redact::is_catching() {
            if let Some(dir) = dir() {
                let message = info
                    .payload()
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| info.payload().downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                let location = info.location().map(|l| (l.file(), l.line()));
                let thread = std::thread::current();
                let count = RECORDED.fetch_add(1, Ordering::SeqCst);
                if count < RECORDS {
                    let trace = std::backtrace::Backtrace::force_capture().to_string();
                    let name = thread.name().unwrap_or("");
                    let text = describe(name, location, &message, &trace);
                    record(&dir, count == 0, &text);
                }
            }
        }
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

pub(crate) fn record(dir: &Path, first: bool, text: &str) {
    let mut all = if first {
        String::new()
    } else {
        read_in(dir, PENDING).unwrap_or_default()
    };
    all.push_str(text);
    save_in(dir, PENDING, &all);
}

/// The run ended as it should.
pub fn clean_exit() {
    if let Some(dir) = dir() {
        clean_exit_in(&dir);
    }
}

pub(crate) fn clean_exit_in(dir: &Path) {
    let _ = fs::remove_file(dir.join(PENDING));
}

/// At start, before this run can record anything: what the last run left is the last crash.
pub(crate) fn keep_previous(dir: &Path) {
    if fs::rename(dir.join(PENDING), dir.join(LAST)).is_ok() {
        save_in(dir, OFFER, "");
    }
}

/// Why the system says the last process ended. `reason` is a fixed word; `serious` ones
/// are offered to the user like a crash. Each is taken once. Call after [`super::install`].
pub fn system_exit(reason: &'static str, at_ms: i64, serious: bool) {
    if let Some(dir) = dir() {
        system_exit_in(&dir, reason, at_ms, serious);
    }
}

pub(crate) fn system_exit_in(dir: &Path, reason: &'static str, at_ms: i64, serious: bool) {
    let seen = read_in(dir, SEEN).and_then(|s| s.trim().parse::<i64>().ok());
    if seen.is_some_and(|s| at_ms <= s) {
        return;
    }
    save_in(dir, SEEN, &at_ms.to_string());
    log::info!("the system's reason for the last exit: {reason}");
    if serious {
        // Added to the panic of the same run, never to an older crash.
        let mut text = if dir.join(OFFER).exists() {
            read_in(dir, LAST).unwrap_or_default()
        } else {
            String::new()
        };
        let _ = writeln!(text, "system exit: {reason} at {}", stamp(at_ms / 1000));
        save_in(dir, LAST, &text);
        save_in(dir, OFFER, "");
    }
}

/// Whether there is a crash the user has not been offered. Answers once.
pub(crate) fn take_pending(dir: &Path) -> bool {
    fs::remove_file(dir.join(OFFER)).is_ok()
}

/// The last crash, for the report and the page.
pub(crate) fn last() -> Option<String> {
    read(LAST)
}
