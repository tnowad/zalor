//! The keyring is reached through libdbus, which starts a session bus of its own when it finds
//! none and an X display is there (`dbus-launch`). That daemon stays behind after zalor has
//! gone, one for every run, and the keyring on it is empty. So without a bus there is no keyring.

use crate::error::Result;

/// An error where asking the keyring would start a bus.
pub(crate) fn required() -> Result<()> {
    #[cfg(all(unix, not(target_os = "macos")))]
    if !found(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
    ) {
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

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::found;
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
