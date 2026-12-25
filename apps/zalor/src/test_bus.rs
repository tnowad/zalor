//! A private session bus for a test: never the user's own.

const INSIDE: &str = "ZALOR_TEST_PRIVATE_BUS";

/// Runs the test `name` (its full path below the crate) again inside `dbus-run-session`, where
/// `run` is then called. Skipped where there is no `dbus-run-session`.
pub(crate) fn on_a_private_bus(name: &str, run: impl FnOnce()) {
    if std::env::var_os(INSIDE).is_some() {
        run();
        return;
    }
    let out = std::process::Command::new("dbus-run-session")
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env(INSIDE, "1")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output();
    let Ok(out) = out else {
        eprintln!("skipped: no dbus-run-session here");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
