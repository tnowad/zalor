//! The keyring is reached through libdbus, which starts a session bus of its own when it finds
//! none and an X display is there (`dbus-launch`). That daemon stays behind after zalor has
//! gone, one for every run, and the keyring on it is empty. So without a bus there is no keyring.
//! A bus it started earlier and that is still running is found again, so its keyring is used.

use crate::error::Result;

/// An error where asking the keyring would start a bus.
pub(crate) fn required() -> Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if !found(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
    ) && !autolaunched_here()
    {
        return Err(crate::error::Error::Storage(
            "no session bus, so no keyring".into(),
        ));
    }
    Ok(())
}

/// Where libdbus looks before it starts one: the address, then the user's bus socket.
#[cfg(all(unix, not(target_os = "macos")))]
fn found(address: Option<&std::ffi::OsStr>, runtime_dir: Option<&std::ffi::OsStr>) -> bool {
    use std::os::unix::fs::FileTypeExt;

    match address.filter(|a| !a.is_empty()) {
        Some(a) => !a.to_string_lossy().starts_with("autolaunch:"),
        None => runtime_dir.is_some_and(|dir| {
            std::fs::metadata(std::path::Path::new(dir).join("bus"))
                .is_ok_and(|m| m.file_type().is_socket())
        }),
    }
}

/// Whether libdbus would find a bus it started before, for this machine, display and user.
#[cfg(all(unix, not(target_os = "macos")))]
fn autolaunched_here() -> bool {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    let (Some(home), Ok(display), Ok(me)) = (
        std::env::var_os("HOME"),
        std::env::var("DISPLAY"),
        std::fs::metadata("/proc/self"),
    ) else {
        return false;
    };
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|f| std::fs::read_to_string(f).ok())
        .is_some_and(|machine| {
            recorded(
                Path::new(&home),
                machine.trim(),
                &display,
                Path::new("/proc"),
                me.uid(),
            )
        })
}

/// `~/.dbus/session-bus/<machine>-<display number>` names a bus daemon that is running and
/// belongs to user `me`. A record left by one that is gone does not count.
///
/// `dbus-launch` itself finds that bus through the X server, so a daemon left alive by an earlier
/// X server passes here and a new one is still started, once.
#[cfg(all(unix, not(target_os = "macos")))]
fn recorded(
    home: &std::path::Path,
    machine: &str,
    display: &str,
    proc: &std::path::Path,
    me: u32,
) -> bool {
    use std::os::unix::fs::MetadataExt;

    // ":0.0" and "host:10" are displays 0 and 10.
    let Some(number) = display
        .rsplit_once(':')
        .and_then(|(_, n)| n.split('.').next())
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    else {
        return false;
    };
    let file = home
        .join(".dbus/session-bus")
        .join(format!("{machine}-{number}"));
    let Ok(record) = std::fs::read_to_string(file) else {
        return false;
    };
    record
        .lines()
        .find_map(|l| l.strip_prefix("DBUS_SESSION_BUS_PID="))
        .and_then(|pid| pid.trim().parse::<u32>().ok())
        .is_some_and(|pid| {
            let dir = proc.join(pid.to_string());
            std::fs::metadata(&dir).is_ok_and(|m| m.uid() == me)
                // The number may have gone to another program since.
                && std::fs::read_to_string(dir.join("comm"))
                    .is_ok_and(|name| name.starts_with("dbus-"))
        })
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::{found, recorded};
    use crate::session::{KeyringBackend, SecretBackend};

    #[test]
    fn a_bus_is_an_address_or_the_users_socket() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Some(dir.path().as_os_str());
        assert!(!found(None, None));
        assert!(!found(None, runtime));
        assert!(!found(Some(OsStr::new("")), runtime));
        assert!(!found(Some(OsStr::new("autolaunch:")), runtime));
        assert!(found(Some(OsStr::new("unix:path=/x")), None));
        let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("bus")).unwrap();
        assert!(found(None, runtime));
    }

    #[test]
    fn a_bus_started_earlier_counts_while_it_runs_and_is_ours() {
        use std::os::unix::fs::MetadataExt;

        let home = tempfile::tempdir().unwrap();
        let proc = tempfile::tempdir().unwrap();
        let me = std::fs::metadata(home.path()).unwrap().uid();
        let records = home.path().join(".dbus/session-bus");
        std::fs::create_dir_all(&records).unwrap();
        let record = "# comment\nDBUS_SESSION_BUS_ADDRESS='unix:abstract=/tmp/x'\n\
                      DBUS_SESSION_BUS_PID=42\nDBUS_SESSION_BUS_WINDOWID=7\n";
        std::fs::write(records.join("abc-10"), record).unwrap();
        let found = |display: &str, me| recorded(home.path(), "abc", display, proc.path(), me);
        assert!(!found(":10", me), "the daemon is gone");
        std::fs::create_dir(proc.path().join("42")).unwrap();
        std::fs::write(proc.path().join("42/comm"), "firefox\n").unwrap();
        assert!(!found(":10", me), "another program has the number now");
        std::fs::write(proc.path().join("42/comm"), "dbus-daemon\n").unwrap();
        assert!(found(":10", me));
        assert!(found("somewhere:10.0", me));
        assert!(!found(":10", me + 1), "somebody else's");
        assert!(!found(":1", me), "another display");
        assert!(!found("", me));
    }

    /// Runs itself again with no bus to be found, and no display, so that nothing can be
    /// started even if the check is gone.
    #[test]
    fn the_keyring_is_not_asked_without_a_bus() {
        const INSIDE: &str = "ZALOR_TEST_NO_BUS";
        if std::env::var_os(INSIDE).is_some() {
            let keyring = KeyringBackend::new("zalor-test-no-bus");
            let refused = keyring.get("nobody").unwrap_err().to_string();
            assert!(refused.contains("no session bus"), "{refused}");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "session_bus::tests::the_keyring_is_not_asked_without_a_bus",
                "--exact",
            ])
            .env(INSIDE, "1")
            .env("HOME", "/nonexistent")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
    }

    fn sources(dir: &Path, into: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != "target" {
                    sources(&path, into);
                }
            } else if path.extension().is_some_and(|e| e == "rs") {
                into.push(path);
            }
        }
    }

    /// The check stands at the one place that opens the keyring: nothing goes around it.
    #[test]
    fn the_keyring_has_one_door() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for part in ["crates", "apps"] {
            sources(&root.join(part), &mut files);
        }
        // Split, so that this file does not count itself.
        let opens = ["keyring::Entry", "::new"].concat();
        let doors: Vec<_> = files
            .iter()
            .flat_map(|f| {
                let text = std::fs::read_to_string(f).unwrap_or_default();
                std::iter::repeat_n(f, text.matches(&opens).count())
            })
            .collect();
        assert_eq!(doors.len(), 1, "{doors:?}");
    }
}
