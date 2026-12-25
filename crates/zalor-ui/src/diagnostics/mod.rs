//! Diagnostics: the log kept on disk, crash records, self-checks, the report the user can
//! share, and the pages under Settings, Help.
//!
//! Nothing here sends anything anywhere. What is written is private to the user
//! (mode 0600) and removed at sign-out ([`clear`]). Without [`install`] (tests, the web)
//! nothing is written at all.

pub mod checks;
pub mod crash;
pub(crate) mod device_check;
pub(crate) mod features;
pub(crate) mod hints;
pub(crate) mod live;
pub(crate) mod page;
pub(crate) mod report;
pub mod ring;
#[cfg(test)]
mod tests;
pub mod vitals;
pub(crate) mod welcome;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use zalo_redact::report::ACCOUNT_FILES;

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the files go; `None` until [`install`].
pub(crate) fn dir() -> Option<PathBuf> {
    lock(&DIR).clone()
}

/// Starts keeping the log and crash records in `dir`, which is created private. A second
/// call does nothing: this run's own records must not be taken for the last run's.
pub fn install(dir: &Path) {
    let mut current = lock(&DIR);
    if current.is_some() {
        return;
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    if let Err(e) = builder.create(dir) {
        drop(current);
        log::warn!("diagnostics are not kept: {e}");
        return;
    }
    // Before anything here can panic.
    crash::keep_previous(dir);
    *current = Some(dir.to_path_buf());
    drop(current);
    ring::attach(dir);
}

/// Opens a file only the user can read.
pub(crate) fn private(path: &Path, append: bool) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.create(true).write(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Writes `name` in the diagnostics folder `dir`.
pub(crate) fn save_in(dir: &Path, name: &str, text: &str) {
    if private(&dir.join(name), false)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .is_err()
    {
        log::warn!("a diagnostics file could not be written");
    }
}

pub(crate) fn read_in(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

/// [`save_in`] the installed folder, if there is one.
pub(crate) fn save(name: &str, text: &str) {
    if let Some(dir) = dir() {
        save_in(&dir, name, text);
    }
}

pub(crate) fn read(name: &str) -> Option<String> {
    read_in(&dir()?, name)
}

pub(crate) fn remove(name: &str) {
    if let Some(dir) = dir() {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// The bytes of the log, the crash records and the report; `None` where nothing is kept.
pub(crate) fn size() -> Option<u64> {
    let dir = dir()?;
    Some(
        ACCOUNT_FILES
            .iter()
            .filter_map(|name| fs::metadata(dir.join(name)).ok())
            .map(|m| m.len())
            .sum(),
    )
}

/// What sign-out removes ([`ACCOUNT_FILES`]): the log, the crash records and the check
/// results. The welcome and "What's new" marks stay.
pub fn clear() {
    ring::clear();
    report::forget();
    for name in ACCOUNT_FILES {
        // The log was emptied above and is being written.
        if *name != ring::NOW {
            remove(name);
        }
    }
}

/// Seconds since 1970.
pub(crate) fn now_secs() -> i64 {
    crate::time_fmt::now().millis() / 1000
}

/// A local date and time.
pub(crate) fn stamp(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M:%S").to_string())
}
