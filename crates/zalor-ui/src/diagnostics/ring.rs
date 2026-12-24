//! The bounded log on disk, and the switch for more detail.
//!
//! [`RingLogger`] sits in front of the app's own logger (stderr, logcat), which gets every
//! record as before. What is kept here is reduced first ([`zalo_redact::report`]): a message
//! is stored as it is only when it is a literal of the source.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use log::{Level, LevelFilter, Log, Metadata, Record};
use zalo_redact::report::{Codes, short_path};

use super::{lock, now_secs, private, read, remove, save, stamp};

pub(super) const NOW: &str = "log.txt";
const OLD: &str = "log.old.txt";
/// When the detailed level ends, in seconds since 1970.
const UNTIL: &str = "detail-until";
/// Each of the two files.
const FILE_LIMIT: u64 = 256 * 1024;
/// Lines kept until there is a folder to write them to.
const EARLY: usize = 200;
/// How long the detailed level lasts.
pub const DETAIL_SECS: i64 = 24 * 60 * 60;

struct Sink {
    file: Option<(PathBuf, File, u64)>,
    early: VecDeque<String>,
}

static SINK: Mutex<Sink> = Mutex::new(Sink {
    file: None,
    early: VecDeque::new(),
});
/// 0 while the level is the usual one.
static DETAIL_UNTIL: AtomicI64 = AtomicI64::new(0);
/// The usual `log::max_level`.
static USUAL: OnceLock<LevelFilter> = OnceLock::new();

/// The salt of the codes in the stored lines: a new one for every run.
pub(crate) fn codes() -> &'static Codes {
    static CODES: OnceLock<Codes> = OnceLock::new();
    CODES.get_or_init(Codes::new)
}

pub struct RingLogger {
    inner: Box<dyn Log>,
}

impl RingLogger {
    /// Makes `inner`, which filters by `max`, the process's logger, with the ring behind it.
    pub fn init(inner: Box<dyn Log>, max: LevelFilter) {
        let _ = USUAL.set(max);
        if log::set_boxed_logger(Box::new(Self { inner })).is_ok() {
            log::set_max_level(max);
        }
    }
}

impl Log for RingLogger {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        if self.inner.enabled(record.metadata()) {
            self.inner.log(record);
        }
        let until = DETAIL_UNTIL.load(Ordering::Relaxed);
        if until != 0 && now_secs() >= until {
            set_detailed(false);
        }
        let top = if DETAIL_UNTIL.load(Ordering::Relaxed) == 0 {
            Level::Info
        } else {
            Level::Debug
        };
        let quiet = zalo_redact::QUIET_TARGETS
            .iter()
            .any(|t| record.target().starts_with(t));
        if record.level() <= top && !(quiet && record.level() > Level::Warn) {
            push(line(record));
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// The stored form of a record.
pub(crate) fn line(record: &Record<'_>) -> String {
    let message = match record.args().as_str() {
        Some(literal) => literal.to_owned(),
        None => zalo_redact::report::reduce(&record.args().to_string(), codes()),
    };
    let place = record.file().map_or_else(String::new, |file| {
        format!(" {}:{}", short_path(file), record.line().unwrap_or(0))
    });
    format!(
        "{} {} {}{place}: {message}",
        stamp(now_secs()),
        record.level().as_str().chars().next().unwrap_or('?'),
        record.target(),
    )
}

fn push(line: String) {
    let mut sink = lock(&SINK);
    let Some((dir, file, size)) = &mut sink.file else {
        if sink.early.len() >= EARLY {
            sink.early.pop_front();
        }
        sink.early.push_back(line);
        return;
    };
    if *size >= FILE_LIMIT {
        let _ = std::fs::rename(dir.join(NOW), dir.join(OLD));
        match private(&dir.join(NOW), false) {
            Ok(new) => (*file, *size) = (new, 0),
            Err(_) => return,
        }
    }
    // Not reported when it fails: a log line about the log would come back here.
    if writeln!(file, "{line}").is_ok() {
        *size += line.len() as u64 + 1;
    }
}

pub(super) fn attach(dir: &Path) {
    let early = {
        let mut sink = lock(&SINK);
        let Ok(file) = private(&dir.join(NOW), true) else {
            return;
        };
        let size = file.metadata().map_or(0, |m| m.len());
        sink.file = Some((dir.to_path_buf(), file, size));
        std::mem::take(&mut sink.early)
    };
    early.into_iter().for_each(push);
    let until = read(UNTIL).and_then(|s| s.trim().parse::<i64>().ok());
    apply(until.filter(|u| *u > now_secs()).unwrap_or(0));
}

fn apply(until: i64) {
    DETAIL_UNTIL.store(until, Ordering::Relaxed);
    if let Some(usual) = USUAL.get() {
        let more = if until == 0 {
            LevelFilter::Info
        } else {
            LevelFilter::Debug
        };
        log::set_max_level((*usual).max(more));
    }
}

/// Keeps debug records too, for a day.
pub(crate) fn set_detailed(on: bool) {
    let until = if on { now_secs() + DETAIL_SECS } else { 0 };
    apply(until);
    if on {
        save(UNTIL, &until.to_string());
    } else {
        remove(UNTIL);
    }
}

/// When the detailed level ends, if it is on.
pub(crate) fn detailed_until() -> Option<i64> {
    Some(DETAIL_UNTIL.load(Ordering::Relaxed)).filter(|u| *u > now_secs())
}

/// The last `max` stored lines, oldest first.
pub(crate) fn tail(max: usize) -> Vec<String> {
    let sink = lock(&SINK);
    let mut lines: Vec<String> = match &sink.file {
        Some((dir, ..)) => [OLD, NOW]
            .iter()
            .filter_map(|n| std::fs::read_to_string(dir.join(n)).ok())
            .flat_map(|t| t.lines().map(str::to_owned).collect::<Vec<_>>())
            .collect(),
        None => sink.early.iter().cloned().collect(),
    };
    lines.split_off(lines.len().saturating_sub(max))
}

pub(super) fn clear() {
    let mut sink = lock(&SINK);
    sink.early.clear();
    if let Some((dir, file, size)) = &mut sink.file {
        let _ = std::fs::remove_file(dir.join(OLD));
        let _ = std::fs::remove_file(dir.join(NOW));
        match private(&dir.join(NOW), false) {
            Ok(new) => (*file, *size) = (new, 0),
            Err(_) => sink.file = None,
        }
    }
}
