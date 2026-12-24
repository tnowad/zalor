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
//! -> arg <percent-encoded>\n        zero or more: the second launch's command line (links, files,
//!                                  desktop actions), see `crate::startup::launch`
//! -> end\n
//! <- zalor/1 ok\n
//! ```
//!
//! The first line alone was the whole request before arguments were added. A primary of that
//! version answers `ok` right after it and closes; the newer second launch ignores a failed
//! write of the rest, so the two interoperate across an upgrade.
//!
//! craft-ipc (docs/stage2-ui.md §1.5) covers the same ground with discovery records and token
//! auth; this is the small version until craft-libs is adopted.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};

const MAGIC: &str = "zalor/1";
/// Longest line either side accepts.
const MAX_LINE: u64 = 16384;
/// Most arguments a second launch hands over.
pub const MAX_ARGS: usize = 64;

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
#[derive(Clone, PartialEq, Eq)]
pub struct Activation {
    /// The launcher's activation token, for focus hand-off on Wayland (xdg-activation) and X11
    /// (startup notification). The windowing layer has no way to apply it to a window that
    /// exists already (see docs/launch.md), so it is only logged.
    pub token: Option<String>,
    /// The second launch's command line without the program name.
    pub args: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct Activation {}
);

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
/// How long it waits for the answer on one connection.
const REPLY_PATIENCE: Duration = Duration::from_secs(2);

/// Becomes the primary, calling `on_activate` (on a listener thread) for every later launch, or
/// hands off to the running primary.
pub fn acquire(
    paths: &InstancePaths,
    token: Option<&str>,
    args: &[String],
    on_activate: impl Fn(Activation) + Send + 'static,
) -> Result<Instance, InstanceError> {
    acquire_with(paths, token, args, CONNECT_PATIENCE, on_activate)
}

fn acquire_with(
    paths: &InstancePaths,
    token: Option<&str>,
    args: &[String],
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
            activate_running(paths, token, args, patience).map_err(InstanceError::NoAnswer)?;
            Ok(Instance::Secondary)
        }
        Err(TryLockError::Error(e)) => Err(InstanceError::Io(e)),
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // The mode above only applies to a new directory. This also fails, and so turns single
        // instance off, for a directory that is someone else's.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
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
    // A thread per connection: where reads have no timeout (see `bound_reads`), a silent client
    // must not keep the next launch waiting.
    let on_activate = Arc::new(Mutex::new(on_activate));
    thread::Builder::new()
        .name("zalor-instance".into())
        .spawn(move || {
            for conn in listener.incoming() {
                let conn = match conn {
                    Ok(conn) => conn,
                    Err(e) => {
                        log::warn!("single-instance accept failed: {e}");
                        continue;
                    }
                };
                let on_activate = Arc::clone(&on_activate);
                let spawned = thread::Builder::new()
                    .name("zalor-instance-conn".into())
                    .spawn(move || match answer(conn) {
                        Ok(activation) => {
                            (on_activate.lock().unwrap_or_else(PoisonError::into_inner))(
                                activation,
                            );
                        }
                        Err(e) => log::warn!("bad single-instance request: {e}"),
                    });
                if let Err(e) = spawned {
                    log::warn!("cannot answer another launch: {e}");
                }
            }
        })?;
    Ok(())
}

fn answer(conn: Stream) -> io::Result<Activation> {
    bound_reads(&conn, REPLY_PATIENCE)?;
    let mut reader = BufReader::new(conn);
    let line = read_line(&mut reader)?;
    let mut activation = parse_request(&line)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a launch request"))?;
    // The arguments, up to `end`. A second launch of the version before arguments sends none
    // and waits for `ok` at once, so a closed or silent connection simply ends the list.
    // (so a short wait for them, not the full timeout).
    bound_reads(reader.get_ref(), Duration::from_millis(300))?;
    while activation.args.len() < MAX_ARGS {
        let Ok(line) = read_line(&mut reader) else {
            break;
        };
        if let Some(arg) = line.strip_prefix("arg ") {
            activation.args.push(percent_decode(arg));
        } else {
            break;
        }
    }
    reader
        .get_mut()
        .write_all(format!("{MAGIC} ok\n").as_bytes())?;
    Ok(activation)
}

/// Bounds the following reads where the OS can. Windows named pipes have no receive timeout and
/// asking for one is an `Unsupported` error; a request there ends with `end` or a closed pipe.
fn bound_reads(conn: &Stream, timeout: Duration) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    conn.set_recv_timeout(Some(timeout))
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

/// The whole request: the activation line, the arguments and `end`.
fn request_text(token: Option<&str>, args: &[String]) -> String {
    let mut text = request_line(token);
    for arg in args.iter().take(MAX_ARGS) {
        text.push_str("arg ");
        text.push_str(&percent_encode(arg));
        text.push('\n');
    }
    text.push_str("end\n");
    text
}

/// Escapes everything but unreserved characters and `/`, `:`: one line, no spaces.
fn percent_encode(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).and_then(|b| hex(*b)),
                bytes.get(i + 2).and_then(|b| hex(*b)),
            )
        {
            out.push(u8::try_from(hi * 16 + lo).unwrap_or(b'?'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_request(line: &str) -> Option<Activation> {
    let mut words = line.split(' ');
    if (words.next(), words.next()) != (Some(MAGIC), Some("activate")) {
        return None;
    }
    let token = words.next().filter(|t| *t != "-").map(str::to_owned);
    words.next().is_none().then_some(Activation {
        token,
        args: Vec::new(),
    })
}

/// Asks the running primary to show itself, retrying while it starts up.
fn activate_running(
    paths: &InstancePaths,
    token: Option<&str>,
    args: &[String],
    patience: Duration,
) -> io::Result<()> {
    let deadline = Instant::now() + patience;
    loop {
        match try_activate(paths, token, args) {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(e) => {
                log::debug!("waiting for the running instance: {e}");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn try_activate(paths: &InstancePaths, token: Option<&str>, args: &[String]) -> io::Result<()> {
    let conn = Stream::connect(paths.name()?)?;
    let request = request_text(token, args);
    // On a thread of its own: a hung primary must not hang this launch, and a named pipe has no
    // receive timeout.
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("zalor-hand-off".into())
        .spawn(move || {
            let _ = tx.send(exchange(conn, &request));
        })?;
    rx.recv_timeout(REPLY_PATIENCE)
        .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "no reply")))
}

/// Sends the request and reads the answer.
fn exchange(conn: Stream, request: &str) -> io::Result<()> {
    let mut reader = BufReader::new(conn);
    // A primary of the version before arguments answers after the first line and closes, which
    // can make the rest of this write fail; the reply is still there to read.
    if let Err(e) = reader.get_mut().write_all(request.as_bytes()) {
        log::debug!("the running instance closed early: {e}");
    }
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
                token: Some("abc_123".into()),
                args: vec![]
            })
        );
        assert_eq!(
            parse_request(request_line(None).trim_end()),
            Some(Activation {
                token: None,
                args: vec![]
            })
        );
        // A token with spaces would break the line format; it is dropped.
        assert_eq!(request_line(Some("a b")), "zalor/1 activate -\n");
        assert_eq!(parse_request("zalor/2 activate -"), None);
        assert_eq!(parse_request("zalor/1 activate - extra"), None);
        assert_eq!(parse_request(""), None);
    }

    #[test]
    fn arguments_survive_the_wire_format() {
        let tricky = "a b%20/é\n\"x\"".to_owned();
        assert_eq!(percent_decode(&percent_encode(&tricky)), tricky);
        assert!(!percent_encode(&tricky).contains(char::is_whitespace));
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
        let text = request_text(Some("t"), &["x".into()]);
        assert_eq!(text, "zalor/1 activate t\narg x\nend\n");
    }

    #[test]
    fn second_launch_activates_the_first() {
        let (dir, paths) = paths("handoff");
        let (tx, rx) = mpsc::channel();
        let Ok(Instance::Primary(guard)) = acquire(&paths, None, &[], move |a| {
            let _ = tx.send(a);
        }) else {
            panic!("first launch should be primary");
        };

        let args = vec![
            "https://zalo.me/g/x y".to_owned(),
            "/tmp/a b/é.txt".to_owned(),
        ];
        let second = acquire(&paths, Some("tok"), &args, |_| panic!("not primary"));
        assert!(matches!(second, Ok(Instance::Secondary)));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Activation {
                token: Some("tok".into()),
                args
            }
        );

        // And again: the listener keeps serving.
        assert!(matches!(
            acquire(&paths, None, &[], |_| {}),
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
        let first = acquire(&paths, None, &[], |_| {});
        assert!(matches!(first, Ok(Instance::Primary(_))));
        drop(first);
        // The guard cleaned up, so the next start is primary again. Unix only: a named pipe
        // lasts as long as the listener thread, which in the app ends with the process.
        #[cfg(unix)]
        {
            assert!(!Path::new(&paths.socket).exists());
            assert!(matches!(
                acquire(&paths, None, &[], |_| {}),
                Ok(Instance::Primary(_))
            ));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_silent_client_does_not_block_the_next_launch() {
        let (dir, paths) = paths("mute");
        let Ok(Instance::Primary(guard)) = acquire(&paths, None, &[], |_| {}) else {
            panic!("first launch should be primary");
        };
        let silent = Stream::connect(paths.name().unwrap()).unwrap();
        assert!(matches!(
            acquire(&paths, None, &[], |_| {}),
            Ok(Instance::Secondary)
        ));
        drop(silent);
        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_primary_that_listens_but_never_answers_is_an_error() {
        let (dir, paths) = paths("hung");
        fs::create_dir_all(&dir).unwrap();
        let holder = File::create(&paths.lock).unwrap();
        holder.lock().unwrap();
        let listener = ListenerOptions::new()
            .name(paths.name().unwrap())
            .create_sync()
            .unwrap();
        let result = acquire_with(&paths, None, &[], Duration::ZERO, |_| {});
        assert!(matches!(result, Err(InstanceError::NoAnswer(_))));
        drop(listener);
        drop(holder);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_but_silent_primary_is_an_error() {
        let (dir, paths) = paths("silent");
        fs::create_dir_all(&dir).unwrap();
        let holder = File::create(&paths.lock).unwrap();
        holder.lock().unwrap();
        let result = acquire_with(&paths, None, &[], Duration::from_millis(300), |_| {});
        assert!(matches!(result, Err(InstanceError::NoAnswer(_))));
        drop(holder);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Who can reach the socket is decided by its directory: one left open by an earlier start
    /// (or by a umask) is closed to other users.
    #[cfg(unix)]
    #[test]
    fn an_open_runtime_directory_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, paths) = paths("open-dir");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        let primary = acquire(&paths, None, &[], |_| {}).unwrap();
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(primary);
        let _ = fs::remove_dir_all(&dir);
    }
}
