//! One running zalor per user: a second launch focuses the first and exits.
//!
//! A lock file decides who is first; a local socket carries the hand-off.
//!
//! 1. Open `zalor.lock` in the runtime dir and try to take an exclusive lock
//!    ([`std::fs::File::try_lock`]: `flock` on Unix, `LockFileEx` on Windows). The OS drops the lock
//!    when the process dies, so a crash never leaves a stale lock behind.
//! 2. The lock holder is the primary. It listens on the socket (a Unix domain socket file next to
//!    the lock on Linux and macOS, a named pipe on Windows). A socket file left by a crashed
//!    primary is overwritten, which is safe because only the lock holder binds.
//! 3. Anyone else connects, sends one `activate` line and waits for `ok`. The primary may still be
//!    between taking the lock and listening, so connecting is retried for a short while.
//!
//! The wire format is one line each way, UTF-8:
//!
//! ```text
//! -> zalor/1 activate <token>\n     token: XDG_ACTIVATION_TOKEN / DESKTOP_STARTUP_ID or "-"
//! <- zalor/1 ok\n
//! ```
//!
//! craft-ipc (docs/stage2-ui.md §1.5) covers the same ground with discovery records and token
//! auth; this is the small version until craft-libs is adopted.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};

const MAGIC: &str = "zalor/1";
/// Longest line either side accepts.
const MAX_LINE: u64 = 4096;

/// Where the lock and socket live.
#[derive(Clone, Debug)]
pub struct InstancePaths {
    pub lock: PathBuf,
    /// A file path on Unix, a pipe name on Windows.
    pub socket: String,
}

impl InstancePaths {
    /// Lock and socket for app `name` in `dir`.
    pub fn in_dir(dir: &Path, name: &str) -> Self {
        let lock = dir.join(format!("{name}.lock"));
        #[cfg(unix)]
        let socket = dir
            .join(format!("{name}.sock"))
            .to_string_lossy()
            .into_owned();
        // Named pipes live in one machine-wide namespace; make the name per user and per dir.
        #[cfg(windows)]
        let socket = format!(
            "{name}-{:016x}.sock",
            fnv1a(dir.to_string_lossy().as_bytes())
        );
        Self { lock, socket }
    }

    fn name(&self) -> io::Result<Name<'_>> {
        #[cfg(unix)]
        {
            use interprocess::local_socket::GenericFilePath;
            self.socket.as_str().to_fs_name::<GenericFilePath>()
        }
        #[cfg(windows)]
        {
            use interprocess::local_socket::GenericNamespaced;
            self.socket.as_str().to_ns_name::<GenericNamespaced>()
        }
    }
}

#[cfg(windows)]
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A second launch asked the primary to come forward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activation {
    /// The launcher's activation token, for focus hand-off on Wayland (xdg-activation) and X11
    /// (startup notification). egui does not expose a way to apply it yet, so it is only logged.
    pub token: Option<String>,
}

/// The result of [`acquire`].
pub enum Instance {
    /// This process is the first; keep the guard alive for the app's lifetime.
    Primary(PrimaryGuard),
    /// Another instance is running and was asked to show itself.
    Secondary,
}

/// Held by the primary. Dropping it releases the lock; the listener thread stops with the
/// process.
pub struct PrimaryGuard {
    _lock: File,
    /// The socket file to remove (Unix); named pipes vanish with the process.
    socket_file: Option<PathBuf>,
}

impl Drop for PrimaryGuard {
    fn drop(&mut self) {
        // Remove the socket file so the next start does not have to overwrite it. Still holding
        // the lock here, so no other primary can own it yet.
        if let Some(path) = &self.socket_file {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Debug)]
pub enum InstanceError {
    Io(io::Error),
    /// Another instance holds the lock but did not answer in time (hung or still starting).
    NoAnswer(io::Error),
}

impl std::fmt::Display for InstanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "single-instance setup failed: {e}"),
            Self::NoAnswer(e) => write!(f, "another zalor is running but did not answer: {e}"),
        }
    }
}

impl std::error::Error for InstanceError {}

/// How long a second instance keeps trying to reach the first.
const CONNECT_PATIENCE: Duration = Duration::from_secs(3);

/// Becomes the primary, calling `on_activate` (on a listener thread) for every later launch, or
/// hands off to the running primary.
pub fn acquire(
    paths: &InstancePaths,
    token: Option<&str>,
    on_activate: impl Fn(Activation) + Send + 'static,
) -> Result<Instance, InstanceError> {
    acquire_with(paths, token, CONNECT_PATIENCE, on_activate)
}

fn acquire_with(
    paths: &InstancePaths,
    token: Option<&str>,
    patience: Duration,
    on_activate: impl Fn(Activation) + Send + 'static,
) -> Result<Instance, InstanceError> {
    if let Some(dir) = paths.lock.parent() {
        create_private_dir(dir).map_err(InstanceError::Io)?;
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&paths.lock)
        .map_err(InstanceError::Io)?;
    match lock.try_lock() {
        Ok(()) => {
            serve(paths, on_activate).map_err(InstanceError::Io)?;
            Ok(Instance::Primary(PrimaryGuard {
                _lock: lock,
                socket_file: cfg!(unix).then(|| PathBuf::from(&paths.socket)),
            }))
        }
        Err(TryLockError::WouldBlock) => {
            activate_running(paths, token, patience).map_err(InstanceError::NoAnswer)?;
            Ok(Instance::Secondary)
        }
        Err(TryLockError::Error(e)) => Err(InstanceError::Io(e)),
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Starts listening and answers activations on a background thread.
fn serve(
    paths: &InstancePaths,
    on_activate: impl Fn(Activation) + Send + 'static,
) -> io::Result<()> {
    let listener = ListenerOptions::new()
        .name(paths.name()?)
        // We hold the lock, so an existing socket file belongs to a dead primary.
        .try_overwrite(true)
        .max_spin_time(Duration::from_secs(1))
        // `PrimaryGuard` removes the file while it still holds the lock.
        .reclaim_name(false)
        .create_sync()?;
    thread::Builder::new()
        .name("zalor-instance".into())
        .spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(conn) => match answer(conn) {
                        Ok(activation) => on_activate(activation),
                        Err(e) => log::warn!("bad single-instance request: {e}"),
                    },
                    Err(e) => log::warn!("single-instance accept failed: {e}"),
                }
            }
        })?;
    Ok(())
}

fn answer(conn: Stream) -> io::Result<Activation> {
    conn.set_recv_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(conn);
    let line = read_line(&mut reader)?;
    let activation = parse_request(&line)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{line:?}")))?;
    reader
        .get_mut()
        .write_all(format!("{MAGIC} ok\n").as_bytes())?;
    Ok(activation)
}

fn read_line(reader: &mut BufReader<Stream>) -> io::Result<String> {
    let mut line = String::new();
    io::Read::take(&mut *reader, MAX_LINE).read_line(&mut line)?;
    Ok(line.trim_end().to_owned())
}

fn request_line(token: Option<&str>) -> String {
    let token = token
        .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
        .unwrap_or("-");
    format!("{MAGIC} activate {token}\n")
}

fn parse_request(line: &str) -> Option<Activation> {
    let mut words = line.split(' ');
    if (words.next(), words.next()) != (Some(MAGIC), Some("activate")) {
        return None;
    }
    let token = words.next().filter(|t| *t != "-").map(str::to_owned);
    words.next().is_none().then_some(Activation { token })
}

/// Asks the running primary to show itself, retrying while it starts up.
fn activate_running(
    paths: &InstancePaths,
    token: Option<&str>,
    patience: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + patience;
    loop {
        match try_activate(paths, token) {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(e) => {
                log::debug!("waiting for the running instance: {e}");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn try_activate(paths: &InstancePaths, token: Option<&str>) -> io::Result<()> {
    let conn = Stream::connect(paths.name()?)?;
    conn.set_recv_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(conn);
    reader.get_mut().write_all(request_line(token).as_bytes())?;
    let reply = read_line(&mut reader)?;
    if reply == format!("{MAGIC} ok") {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected reply {reply:?}"),
        ))
    }
}

/// The activation token the launcher gave this process, if any.
pub fn launch_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|v| !v.is_empty()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn paths(test: &str) -> (PathBuf, InstancePaths) {
        // Short: Unix socket paths are limited to ~100 bytes.
        let dir = std::env::temp_dir().join(format!("zi-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = InstancePaths::in_dir(&dir, "zalor");
        (dir, paths)
    }

    #[test]
    fn protocol_lines() {
        assert_eq!(
            parse_request(request_line(Some("abc_123")).trim_end()),
            Some(Activation {
                token: Some("abc_123".into())
            })
        );
        assert_eq!(
            parse_request(request_line(None).trim_end()),
            Some(Activation { token: None })
        );
        // A token with spaces would break the line format; it is dropped.
        assert_eq!(request_line(Some("a b")), "zalor/1 activate -\n");
        assert_eq!(parse_request("zalor/2 activate -"), None);
        assert_eq!(parse_request("zalor/1 activate - extra"), None);
        assert_eq!(parse_request(""), None);
    }

    #[test]
    fn second_launch_activates_the_first() {
        let (dir, paths) = paths("handoff");
        let (tx, rx) = mpsc::channel();
        let Ok(Instance::Primary(guard)) = acquire(&paths, None, move |a| {
            let _ = tx.send(a);
        }) else {
            panic!("first launch should be primary");
        };

        let second = acquire(&paths, Some("tok"), |_| panic!("not primary"));
        assert!(matches!(second, Ok(Instance::Secondary)));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Activation {
                token: Some("tok".into())
            }
        );

        // And again: the listener keeps serving.
        assert!(matches!(
            acquire(&paths, None, |_| {}),
            Ok(Instance::Secondary)
        ));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().token, None);

        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_socket_from_a_crash_is_replaced() {
        let (dir, paths) = paths("stale");
        fs::create_dir_all(&dir).unwrap();
        // A crashed primary leaves its socket file (Unix) but not its lock.
        #[cfg(unix)]
        {
            let stale = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
            drop(stale);
            assert!(Path::new(&paths.socket).exists());
        }
        let first = acquire(&paths, None, |_| {});
        assert!(matches!(first, Ok(Instance::Primary(_))));
        drop(first);
        // The guard cleaned up, so the next start is primary again.
        #[cfg(unix)]
        assert!(!Path::new(&paths.socket).exists());
        assert!(matches!(
            acquire(&paths, None, |_| {}),
            Ok(Instance::Primary(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_but_silent_primary_is_an_error() {
        let (dir, paths) = paths("silent");
        fs::create_dir_all(&dir).unwrap();
        let holder = File::create(&paths.lock).unwrap();
        holder.lock().unwrap();
        let result = acquire_with(&paths, None, Duration::from_millis(300), |_| {});
        assert!(matches!(result, Err(InstanceError::NoAnswer(_))));
        drop(holder);
        let _ = fs::remove_dir_all(&dir);
    }
}
