//! Talking to the service manager that started zalor, whichever one it is.
//!
//! Every piece is optional and found through the environment, so the same binary behaves on
//! systemd, `OpenRC`, runit, s6, dinit, a desktop's own autostart, or a terminal:
//!
//! - **systemd** (`NOTIFY_SOCKET`, the `sd_notify(3)` protocol): `READY=1` once the instance is
//!   up ([`ready`]), `STATUS=` with the connection state ([`status`]), `STOPPING=1` on the way out
//!   ([`stopping`]) and `WATCHDOG=1` keep-alives while `WatchdogSec=` is set ([`Watchdog`]). A unit
//!   uses it with `Type=notify` (the one zalor writes, the desktop app's `autostart`, does).
//! - **s6, s6-rc, 66, dinit** (a readiness file descriptor): `--ready-fd N` or
//!   `ZALOR_READY_FD=N` makes [`ready`] write one newline to descriptor `N`. s6's
//!   `notification-fd` file names the number; dinit passes it with
//!   `ready-notification = pipevar:ZALOR_READY_FD`.
//! - **`OpenRC`, runit and the rest** have no readiness protocol: nothing is sent.
//!
//! Without either variable every function here does nothing, cheaply. All of it is plain
//! `std`: a Unix datagram for systemd, a write to `/dev/fd/N` for the descriptor.
//!
//! The watchdog does not ping from a thread of its own, which would prove nothing: the client
//! loop calls [`beat`] on its resume timer, and a ping goes out only after a beat since the last
//! one. A hung client loop therefore stops the pings, and systemd restarts the unit
//! (`Restart=on-failure`). The fake backend has no such loop, and its watchdog does not wait for
//! beats.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Command-line flag naming the readiness descriptor (s6 `notification-fd`, dinit `pipefd`).
pub const READY_FD_FLAG: &str = "--ready-fd";
/// The environment variable naming the readiness descriptor (dinit `pipevar`).
pub const READY_FD_ENV: &str = "ZALOR_READY_FD";

/// Bumped by [`beat`]; the watchdog pings only after it moves.
static BEATS: AtomicU64 = AtomicU64::new(0);

/// The client loop is alive. Called every few seconds from the real backend's loop.
pub fn beat() {
    BEATS.fetch_add(1, Ordering::Relaxed);
}

/// The instance is up: the single-instance socket listens and every thread started. Tells
/// systemd (`READY=1`) and writes the newline to a readiness descriptor.
pub fn ready() {
    notify("READY=1\nSTATUS=Starting");
    if let Some(fd) = ready_fd(std::env::args().skip(1), std::env::var(READY_FD_ENV).ok()) {
        if let Err(e) = write_ready_fd(fd) {
            log::warn!("cannot write readiness to descriptor {fd}: {e}");
        } else {
            log::debug!("readiness written to descriptor {fd}");
        }
    }
}

/// The app is on its way out (`STOPPING=1`).
pub fn stopping() {
    notify("STOPPING=1\nSTATUS=Stopping");
}

/// A one-line status for `systemctl status`.
pub fn status(text: &str) {
    if text.contains('\n') {
        return;
    }
    notify(&format!("STATUS={text}"));
}

/// Sends `message` to systemd, if it is listening. Failures are logged at debug level only: a
/// stale `NOTIFY_SOCKET` (zalor started from a service's shell) is not worth a warning.
fn notify(message: &str) {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    #[cfg(unix)]
    if let Err(e) = unix::send(&socket, message) {
        log::debug!("sd_notify {message:?}: {e}");
    }
    #[cfg(not(unix))]
    let _ = (socket, message);
}

/// The readiness descriptor from `--ready-fd N` (or `--ready-fd=N`), else from the
/// environment. Descriptors 0 to 2 are never used: writing there would only corrupt a stream.
pub fn ready_fd(args: impl IntoIterator<Item = String>, env: Option<String>) -> Option<u32> {
    let mut args = args.into_iter();
    let mut from_args = None;
    while let Some(arg) = args.next() {
        if arg == READY_FD_FLAG {
            from_args = args.next();
        } else if let Some(value) = arg
            .strip_prefix(READY_FD_FLAG)
            .and_then(|v| v.strip_prefix('='))
        {
            from_args = Some(value.to_owned());
        }
    }
    from_args
        .or(env)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&fd| fd > 2)
}

#[cfg(unix)]
fn write_ready_fd(fd: u32) -> std::io::Result<()> {
    use std::io::Write;
    // Opening `/dev/fd/N` gives a descriptor of our own on the same pipe, without unsafe code.
    let mut pipe = std::fs::OpenOptions::new()
        .write(true)
        .open(format!("/dev/fd/{fd}"))?;
    pipe.write_all(b"\n")
}

#[cfg(not(unix))]
fn write_ready_fd(_fd: u32) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "readiness descriptors exist only on Unix",
    ))
}

/// How often to ping, from `WATCHDOG_USEC` and `WATCHDOG_PID` (`sd_watchdog_enabled(3)`): half
/// the timeout, as systemd recommends. `None` when the watchdog is off or meant for another
/// process.
pub fn watchdog_interval(usec: Option<&str>, pid: Option<&str>, own_pid: u32) -> Option<Duration> {
    let usec: u64 = usec?.trim().parse().ok().filter(|&u| u > 0)?;
    if let Some(pid) = pid
        && pid.trim().parse::<u32>().ok() != Some(own_pid)
    {
        return None;
    }
    Some(Duration::from_micros(usec / 2))
}

/// Pings systemd's watchdog from a thread while the client loop beats.
pub struct Watchdog;

impl Watchdog {
    /// Starts the pings if the unit asked for them. `needs_beats` is false for the fake backend,
    /// which has no loop to watch.
    pub fn spawn(needs_beats: bool) {
        let interval = watchdog_interval(
            std::env::var("WATCHDOG_USEC").ok().as_deref(),
            std::env::var("WATCHDOG_PID").ok().as_deref(),
            std::process::id(),
        );
        let Some(interval) = interval else {
            return;
        };
        log::info!("systemd watchdog on: pinging every {interval:?} while the client runs");
        let started = std::thread::Builder::new()
            .name("zalor-watchdog".into())
            .spawn(move || {
                let mut seen = BEATS.load(Ordering::Relaxed);
                loop {
                    std::thread::sleep(interval);
                    let now = BEATS.load(Ordering::Relaxed);
                    if !needs_beats || now != seen {
                        notify("WATCHDOG=1");
                    } else {
                        log::warn!("the client loop has not run for {interval:?}; withholding the watchdog ping");
                    }
                    seen = now;
                }
            });
        if let Err(e) = started {
            log::warn!("cannot start the watchdog thread: {e}");
        }
    }
}

/// The `STATUS=` text for a connection state.
pub fn connection_text(state: zalor_model::ConnectionState) -> &'static str {
    use zalor_model::ConnectionState;
    match state {
        ConnectionState::Offline => "Offline",
        ConnectionState::Connecting => "Connecting",
        ConnectionState::Online => "Online",
        ConnectionState::Reconnecting { .. } => "Connection lost; reconnecting",
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsStr;
    use std::io;
    use std::os::unix::net::UnixDatagram;

    /// One datagram to the notify socket: a path, or on Linux an abstract name (`@name`).
    pub(super) fn send(socket: &OsStr, message: &str) -> io::Result<()> {
        let sock = UnixDatagram::unbound()?;
        let bytes = socket.as_encoded_bytes();
        if let Some(name) = bytes.strip_prefix(b"@") {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                #[cfg(target_os = "android")]
                use std::os::android::net::SocketAddrExt;
                #[cfg(target_os = "linux")]
                use std::os::linux::net::SocketAddrExt;
                let addr = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                sock.send_to_addr(message.as_bytes(), &addr)?;
                return Ok(());
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            {
                let _ = name;
                return Err(io::Error::other("abstract sockets exist only on Linux"));
            }
        }
        if !bytes.starts_with(b"/") {
            // `vsock:` and other forms are for VMs and containers, not a desktop app.
            return Err(io::Error::other("unsupported NOTIFY_SOCKET address"));
        }
        sock.send_to(message.as_bytes(), socket)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&s| s.to_owned()).collect()
    }

    #[test]
    fn the_ready_fd_comes_from_the_flag_then_the_environment() {
        assert_eq!(ready_fd(args(&["--ready-fd", "5"]), None), Some(5));
        assert_eq!(
            ready_fd(args(&["--minimized", "--ready-fd=7"]), None),
            Some(7)
        );
        assert_eq!(
            ready_fd(args(&["--ready-fd", "5"]), Some("9".into())),
            Some(5)
        );
        assert_eq!(ready_fd(args(&[]), Some(" 9\n".into())), Some(9));
        assert_eq!(ready_fd(args(&[]), None), None);
    }

    #[test]
    fn the_standard_streams_and_junk_are_never_a_ready_fd() {
        for bad in ["0", "1", "2", "-3", "x", ""] {
            assert_eq!(ready_fd(args(&["--ready-fd", bad]), None), None, "{bad:?}");
        }
        // The flag with nothing after it.
        assert_eq!(ready_fd(args(&["--ready-fd"]), None), None);
    }

    #[test]
    fn the_watchdog_pings_at_half_the_timeout_for_this_process_only() {
        assert_eq!(
            watchdog_interval(Some("30000000"), None, 42),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            watchdog_interval(Some("30000000"), Some("42"), 42),
            Some(Duration::from_secs(15))
        );
        assert_eq!(watchdog_interval(Some("30000000"), Some("41"), 42), None);
        assert_eq!(watchdog_interval(Some("0"), None, 42), None);
        assert_eq!(watchdog_interval(Some("soon"), None, 42), None);
        assert_eq!(watchdog_interval(None, Some("42"), 42), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn notifications_reach_a_listening_socket() {
        let dir = std::env::temp_dir().join(format!("zalor-notify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notify");
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        unix::send(path.as_os_str(), "READY=1").unwrap();
        let mut buf = [0u8; 64];
        let n = listener.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"READY=1");
        assert!(unix::send(std::ffi::OsStr::new("vsock:2:9"), "READY=1").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_ready_newline_goes_down_the_descriptor() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        // A pipe's write end, as s6 or dinit would hand it over.
        let (mut reader, writer) = std::io::pipe().unwrap();
        let fd = u32::try_from(writer.as_raw_fd()).unwrap();
        write_ready_fd(fd).unwrap();
        drop(writer);
        let mut got = String::new();
        reader.read_to_string(&mut got).unwrap();
        assert_eq!(got, "\n");
    }
}
