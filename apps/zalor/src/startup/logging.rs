//! Logging set-up: `env_logger` on stderr (`RUST_LOG`, default `info`), shaped for where stderr
//! goes.
//!
//! When stderr is connected to the systemd journal (`JOURNAL_STREAM` names its device and inode,
//! `systemd.exec(5)`), every line starts with a `<N>` syslog priority prefix, which journald
//! strips and stores as the entry's `PRIORITY`, and the timestamp is left out (the journal has
//! its own). `journalctl --user -u zalor -p warning` then shows only warnings and errors, and
//! errors are highlighted. Anywhere else (a terminal, runit's `svlogd`, s6-log, `OpenRC`'s log
//! file) the usual `env_logger` format is kept.
//!
//! The check compares the device and inode, not just the variable's presence: a program started
//! from a service's shell inherits `JOURNAL_STREAM` while writing somewhere else.

use std::io::Write;

use zalor_ui::diagnostics::ring::RingLogger;

/// Starts logging. Call first thing in `main`.
pub fn init() {
    zalo_redact::install_panic_hook();
    zalor_ui::diagnostics::crash::install_hook();
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if stderr_is_journal() {
        builder.format(|buf, record| {
            writeln!(
                buf,
                "<{}>{}: {}",
                syslog_priority(record.level()),
                record.target(),
                record.args()
            )
        });
    }
    quiet_libraries(&mut builder);
    let logger = builder.build();
    let max = logger.filter();
    RingLogger::init(Box::new(logger), max);
}

/// Caps the libraries that log payloads ([`zalo_redact::QUIET_TARGETS`]), unless `RUST_LOG`
/// names them.
fn quiet_libraries(builder: &mut env_logger::Builder) {
    let named = std::env::var("RUST_LOG").unwrap_or_default();
    for target in zalo_redact::QUIET_TARGETS {
        if !named.contains(target) {
            builder.filter_module(target, log::LevelFilter::Warn);
        }
    }
}

/// The syslog priority journald stores for a log level (`sd-daemon(3)`).
pub fn syslog_priority(level: log::Level) -> u8 {
    match level {
        log::Level::Error => 3,
        log::Level::Warn => 4,
        log::Level::Info => 6,
        log::Level::Debug | log::Level::Trace => 7,
    }
}

/// `JOURNAL_STREAM` is `<device>:<inode>`, both decimal.
pub fn parse_journal_stream(value: &str) -> Option<(u64, u64)> {
    let (dev, ino) = value.trim().split_once(':')?;
    Some((dev.parse().ok()?, ino.parse().ok()?))
}

/// Whether stderr is the journal stream systemd set up for this process.
fn stderr_is_journal() -> bool {
    let Some(expected) = std::env::var("JOURNAL_STREAM")
        .ok()
        .and_then(|v| parse_journal_stream(&v))
    else {
        return false;
    };
    stderr_identity().is_some_and(|actual| actual == expected)
}

#[cfg(target_os = "linux")]
fn stderr_identity() -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    // `stat` through the magic link reaches the socket itself.
    let meta = std::fs::metadata("/proc/self/fd/2").ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(target_os = "linux"))]
fn stderr_identity() -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_map_to_syslog_priorities() {
        assert_eq!(syslog_priority(log::Level::Error), 3);
        assert_eq!(syslog_priority(log::Level::Warn), 4);
        assert_eq!(syslog_priority(log::Level::Info), 6);
        assert_eq!(syslog_priority(log::Level::Debug), 7);
        assert_eq!(syslog_priority(log::Level::Trace), 7);
    }

    #[test]
    fn the_journal_stream_is_device_colon_inode() {
        assert_eq!(parse_journal_stream("8:12345"), Some((8, 12345)));
        assert_eq!(parse_journal_stream(" 0:7\n"), Some((0, 7)));
        assert_eq!(parse_journal_stream("8"), None);
        assert_eq!(parse_journal_stream("a:b"), None);
        assert_eq!(parse_journal_stream(""), None);
    }
}
