//! "Start zalor when I log in".
//!
//! - Linux under a systemd user manager with an active `graphical-session.target` (GNOME, KDE
//!   Plasma and others that start their session through systemd): a user unit,
//!   `$XDG_CONFIG_HOME/systemd/user/zalor.service` ([`service_unit`]), enabled with
//!   `systemctl --user enable`. It is `Type=notify`, restarts zalor if it crashes or hangs (the
//!   watchdog, [`crate::service`]), stops it with the graphical session and keeps its log under
//!   `journalctl --user -u zalor`. Only a unit zalor wrote ([`UNIT_MARKER`]) is ever changed or
//!   removed; one the user wrote is left alone. An XDG entry goes with it ([`fallback_entry`]),
//!   for the next login into a session that never starts the target: it hides from systemd's
//!   own autostart generator, and where something else runs it while the unit starts too,
//!   the zalor it started exits at once ([`left_to_unit`]).
//! - Linux otherwise (`OpenRC`, runit, s6, dinit, a window manager session that never starts
//!   `graphical-session.target`, or `systemctl` failing): an XDG autostart entry,
//!   `$XDG_CONFIG_HOME/autostart/io.github.tnowad.Zalor.desktop` (freedesktop.org Desktop
//!   Application Autostart Specification), which every desktop and most session starters read.
//!   A bare window manager reads it only if its configuration runs a starter such as `dex`
//!   (docs/linux.md).
//! - Flatpak: the same directory is private to the sandbox and never read by the host, so the
//!   freedesktop `org.freedesktop.portal.Background` interface is used instead ([`set_flatpak`]).
//! - Snap: start at login is not supported; the Snap confinement has no equivalent portal and the
//!   XDG entry would be invisible to the host, so the setting reports an error.
//! - macOS: a `LaunchAgent`, `~/Library/LaunchAgents/io.github.tnowad.Zalor.plist`, loaded by the
//!   system at the next login.
//! - Windows: a value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, written with
//!   `reg.exe` so no registry crate is needed.
//!
//! The contents of each ([`desktop_entry`], [`launch_agent`], [`run_command`]) are pure functions
//! so they can be tested on any platform. With "start minimised" the program is started with
//! `--minimized`, which closes the window to the tray as soon as the tray is up
//! ([`MINIMIZED_FLAG`]).

use std::io;
use std::path::{Path, PathBuf};

use crate::settings::SharedSettings;

/// The app id, also the `.desktop` file's name (packaging/linux).
pub const APP_ID: &str = "io.github.tnowad.Zalor";
/// Command-line flag: start with the window closed to the tray.
pub const MINIMIZED_FLAG: &str = "--minimized";
/// Command-line flag of the XDG entry that goes with the user unit: exit if the unit starts
/// zalor in this session ([`left_to_unit`]).
pub const AUTOSTART_FLAG: &str = "--autostart";
/// The binary the Flatpak background portal launches (the portal adds `flatpak run` itself).
#[cfg(target_os = "linux")]
const FLATPAK_BINARY: &str = "zalor-desktop";

/// Which sandbox the running app is in, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sandbox {
    Flatpak,
    Snap,
}

/// The sandbox the app is running in, or `None` on the host.
///
/// Detection is deliberately narrower than `ashpd::is_sandboxed`: that also reports a sandbox
/// when `GTK_USE_PORTAL=1` is set on the host, where the XDG entry is the right mechanism.
pub fn sandbox() -> Option<Sandbox> {
    #[cfg(target_os = "linux")]
    let (flatpak, snap) = (is_flatpak(), is_snap());
    #[cfg(not(target_os = "linux"))]
    let (flatpak, snap) = (false, false);
    sandbox_from(flatpak, snap)
}

/// Pure decision function so the detection itself can be tested.
fn sandbox_from(flatpak: bool, snap: bool) -> Option<Sandbox> {
    if flatpak {
        Some(Sandbox::Flatpak)
    } else if snap {
        Some(Sandbox::Snap)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
        || std::env::var_os("FLATPAK_ID").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn is_snap() -> bool {
    ["SNAP", "SNAP_NAME"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
}

/// Quotes one argument for an `Exec=` line (Desktop Entry Specification, "The Exec key").
pub fn exec_quote(arg: &str) -> String {
    let special = |c: char| " \t\n\"'\\><~|&;$*?#()`".contains(c);
    if !arg.chars().any(special) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The user unit's file name (`systemctl --user status zalor`).
pub const UNIT_NAME: &str = "zalor.service";
/// First line of a unit zalor wrote; a unit without it belongs to the user.
pub const UNIT_MARKER: &str =
    "# Written by zalor's \"Start at login\" setting; changes here are replaced.";

/// Quotes one word of an `ExecStart=` line (`systemd.service(5)`, "Command lines"): `%` and `$`
/// are doubled so no specifier or variable is expanded, and a word with spaces or quotes is
/// put in double quotes with C escapes.
pub fn systemd_quote(arg: &str) -> String {
    let escaped = arg.replace('%', "%%").replace('$', "$$");
    let special = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';');
    if !escaped.chars().any(special) && !escaped.is_empty() {
        return escaped;
    }
    let mut out = String::from("\"");
    for c in escaped.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The systemd user unit for `exe`.
pub fn service_unit(exe: &Path, minimized: bool) -> String {
    // A path setting, not a command line: only `%` needs escaping.
    let program = exe.to_string_lossy().replace('%', "%%");
    let mut exec = systemd_quote(&exe.to_string_lossy());
    if minimized {
        exec.push(' ');
        exec.push_str(MINIMIZED_FLAG);
    }
    format!(
        "{UNIT_MARKER}\n\
         [Unit]\n\
         Description=zalor, an unofficial Zalo client\n\
         Documentation=https://github.com/tnowad/zalor\n\
         # Only inside a graphical session: the window and the tray need its display.\n\
         Requisite=graphical-session.target\n\
         After=graphical-session.target\n\
         PartOf=graphical-session.target\n\
         # Skipped, not failed, after zalor is uninstalled.\n\
         ConditionFileIsExecutable={program}\n\
         \n\
         [Service]\n\
         Type=notify\n\
         NotifyAccess=main\n\
         ExecStart={exec}\n\
         Restart=on-failure\n\
         RestartSec=5s\n\
         # The client loop proves it runs every few seconds; a hung zalor is restarted.\n\
         WatchdogSec=60s\n\
         # SIGTERM quits like the tray's Quit (the chats are saved); helpers left after that\n\
         # are killed.\n\
         KillMode=mixed\n\
         TimeoutStopSec=15s\n\
         Slice=app-graphical.slice\n\
         NoNewPrivileges=yes\n\
         LockPersonality=yes\n\
         RestrictSUIDSGID=yes\n\
         \n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

/// `<config home>/systemd/user/zalor.service`.
pub fn service_unit_path(config_home: &Path) -> PathBuf {
    config_home.join("systemd").join("user").join(UNIT_NAME)
}

/// The XDG autostart file's contents for `exe`.
pub fn desktop_entry(exe: &Path, minimized: bool) -> String {
    // `TryExec`: after zalor is uninstalled the entry is skipped instead of failing at login.
    // It is a plain path, not a quoted command line.
    let program = exe.to_string_lossy();
    let mut exec = exec_quote(&exe.to_string_lossy());
    if minimized {
        exec.push(' ');
        exec.push_str(MINIMIZED_FLAG);
    }
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=zalor\n\
         Comment=Unofficial native Zalo client\n\
         TryExec={program}\n\
         Exec={exec}\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Network;InstantMessaging;\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// The XDG autostart file beside the user unit: [`desktop_entry`] with [`AUTOSTART_FLAG`], and
/// `X-systemd-skip` so that `systemd-xdg-autostart-generator` makes no second service of it.
pub fn fallback_entry(exe: &Path, minimized: bool) -> String {
    let entry = desktop_entry(exe, minimized);
    let mut out = String::new();
    for line in entry.lines() {
        out.push_str(line);
        if line.starts_with("Exec=") {
            out.push(' ');
            out.push_str(AUTOSTART_FLAG);
        }
        out.push('\n');
    }
    out.push_str("X-systemd-skip=true\n");
    out
}

/// Whether the zalor the fallback entry started should leave this login to the user unit.
pub fn left_to_unit() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    return sandbox().is_none() && platform::unit_will_start();
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    false
}

/// `target` is what `systemctl is-active` says of `graphical-session.target`. A desktop may
/// run its autostart entries while the target is still on its way up.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn unit_starts(ours: bool, enabled: bool, target: &str) -> bool {
    ours && enabled && matches!(target.trim(), "active" | "activating" | "reloading")
}

/// `<config home>/autostart/io.github.tnowad.Zalor.desktop`.
pub fn desktop_entry_path(config_home: &Path) -> PathBuf {
    config_home
        .join("autostart")
        .join(format!("{APP_ID}.desktop"))
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The macOS `LaunchAgent` property list for `exe`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn launch_agent(exe: &Path, minimized: bool) -> String {
    let mut args = format!(
        "        <string>{}</string>\n",
        xml_escape(&exe.to_string_lossy())
    );
    if minimized {
        args.push_str("        <string>");
        args.push_str(MINIMIZED_FLAG);
        args.push_str("</string>\n");
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20   <key>Label</key>\n\
         \x20   <string>{APP_ID}</string>\n\
         \x20   <key>ProgramArguments</key>\n\
         \x20   <array>\n\
         {args}\
         \x20   </array>\n\
         \x20   <key>RunAtLoad</key>\n\
         \x20   <true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// `~/Library/LaunchAgents/io.github.tnowad.Zalor.plist`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{APP_ID}.plist"))
}

/// The command line stored in the Windows `Run` key: the quoted path, then the flag.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn run_command(exe: &Path, minimized: bool) -> String {
    let mut command = format!("\"{}\"", exe.to_string_lossy());
    if minimized {
        command.push(' ');
        command.push_str(MINIMIZED_FLAG);
    }
    command
}

/// The registry key and value name of the Windows entry.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const RUN_VALUE: &str = "zalor";

/// The program to start at login: the `.AppImage` file itself when running from one
/// (`$APPIMAGE`; `current_exe` is then a mount point that is gone after the next login), else
/// the running binary.
fn program() -> io::Result<PathBuf> {
    if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from)
        && image.is_absolute()
        && image.is_file()
    {
        return Ok(image);
    }
    std::env::current_exe()
}

/// Turns start-at-login on or off for the running program.
pub fn set(enabled: bool, minimized: bool) -> io::Result<()> {
    match sandbox() {
        None => platform::set(&program()?, enabled, minimized),
        Some(Sandbox::Flatpak) => set_flatpak(enabled, minimized).map_err(io::Error::other),
        Some(Sandbox::Snap) => Err(io::Error::other(
            "start at login is not supported in the Snap package",
        )),
    }
}

/// Applies a change from the Settings dialog, and reverts it if the sandbox refuses.
///
/// The Flatpak portal asks the user for permission, and `send` waits for that dialog, so it runs
/// on a thread: the UI must not block while it is open. The host paths stay synchronous, as before.
pub fn apply(enabled: bool, minimized: bool, settings: SharedSettings) {
    match sandbox() {
        Some(Sandbox::Flatpak) => {
            std::thread::spawn(move || {
                let done = set_flatpak(enabled, minimized);
                zalor_ui::desktop_facts::set_autostart_refused(enabled && done.is_err());
                if let Err(e) = done {
                    log::warn!("cannot change start at login: {e}");
                    if enabled {
                        settings.update(|s| s.autostart = false);
                    }
                }
            });
        }
        Some(Sandbox::Snap) => {
            log::warn!(
                "cannot change start at login: start at login is not supported in the Snap package"
            );
            zalor_ui::desktop_facts::set_autostart_refused(enabled);
            if enabled {
                settings.update(|s| s.autostart = false);
            }
        }
        None => {
            if let Err(e) = set(enabled, minimized) {
                log::warn!("cannot change start at login: {e}");
            }
        }
    }
}

/// Asks the Flatpak background portal to start the app at login.
#[cfg(target_os = "linux")]
fn set_flatpak(enabled: bool, minimized: bool) -> Result<(), String> {
    use ashpd::desktop::background::Background;

    let mut request = Background::request()
        .reason(zalor_ui::i18n::t("system.autostart_reason"))
        .auto_start(enabled);
    if minimized {
        request = request.command([FLATPAK_BINARY, MINIMIZED_FLAG]);
    }
    // `send` waits for the permission dialog and the `Response` signal; `response` then returns
    // the answer. The binary name is enough: the portal adds `flatpak run <app-id>` itself.
    let response = pollster::block_on(request.send())
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    if enabled && !response.auto_start() {
        return Err("the background request was denied".to_owned());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_flatpak(_enabled: bool, _minimized: bool) -> Result<(), String> {
    Err("start at login through the background portal is only available on Linux".to_owned())
}

/// Replaces the file at `path` in one step: a login, or systemd, never reads half of one. A
/// link there (the user's dotfiles) stays, and what it points to is replaced.
#[cfg(unix)]
fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNT: AtomicU32 = AtomicU32::new(0);
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut tmp = target.clone().into_os_string();
    // Neither systemd nor the desktop reads a name ending like this.
    tmp.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    let written = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, &target));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::{
        UNIT_MARKER, UNIT_NAME, desktop_entry, desktop_entry_path, fallback_entry, service_unit,
        service_unit_path, unit_starts,
    };

    fn config_home() -> Option<std::path::PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))
    }

    pub(super) fn unit_will_start() -> bool {
        let Some(unit) = config_home().map(|c| service_unit_path(&c)) else {
            return false;
        };
        let target = Command::new("systemctl")
            .args(["--user", "is-active", "graphical-session.target"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        unit_starts(
            unit_is_ours(&unit) == Some(true),
            systemctl(&["is-enabled", "--quiet", UNIT_NAME]),
            &target,
        )
    }

    pub(super) fn set(exe: &Path, enabled: bool, minimized: bool) -> io::Result<()> {
        let config_home = config_home().ok_or_else(|| io::Error::other("no home directory"))?;
        let entry = desktop_entry_path(&config_home);
        let unit = service_unit_path(&config_home);
        let ours = unit_is_ours(&unit);
        if enabled && unit_wanted(ours) {
            match enable_unit(&unit, exe, minimized) {
                Ok(()) => {
                    log::debug!("start at login: systemd user unit {}", unit.display());
                    // For a later login where the target never starts.
                    return write_entry(&entry, Some(&fallback_entry(exe, minimized)));
                }
                Err(e) => log::warn!(
                    "cannot use a systemd user unit to start at login ({e}); using the XDG \
                     autostart entry"
                ),
            }
        }
        if ours == Some(true) {
            remove_unit(&unit);
        }
        write_entry(
            &entry,
            enabled.then(|| desktop_entry(exe, minimized)).as_deref(),
        )
    }

    /// `Some(true)`: a unit zalor wrote; `Some(false)`: the user's own; `None`: no unit.
    fn unit_is_ours(path: &Path) -> Option<bool> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(text.lines().next() == Some(UNIT_MARKER))
    }

    /// Whether to start through systemd: a user manager runs and the graphical session is a
    /// systemd target (not true of every window manager session), and the user has no unit of
    /// their own by that name.
    fn unit_wanted(ours: Option<bool>) -> bool {
        ours != Some(false) && systemctl(&["is-active", "--quiet", "graphical-session.target"])
    }

    fn systemctl(args: &[&str]) -> bool {
        Command::new("systemctl")
            .arg("--user")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn enable_unit(path: &Path, exe: &Path, minimized: bool) -> io::Result<()> {
        let text = service_unit(exe, minimized);
        if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            super::write_atomically(path, &text)?;
            if !systemctl(&["daemon-reload"]) {
                return Err(io::Error::other("systemctl --user daemon-reload failed"));
            }
        }
        if !systemctl(&["enable", UNIT_NAME]) {
            return Err(io::Error::other("systemctl --user enable failed"));
        }
        Ok(())
    }

    /// Disables and deletes a unit zalor wrote. The running instance is not stopped: only the
    /// next login changes.
    fn remove_unit(path: &Path) {
        let _ = systemctl(&["disable", UNIT_NAME]);
        match std::fs::remove_file(path) {
            Ok(()) => {
                let _ = systemctl(&["daemon-reload"]);
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn!("cannot remove {}: {e}", zalo_redact::file_label(path));
            }
            Err(_) => {}
        }
    }

    /// Writes the entry `text`, or removes the entry with `None`.
    pub(super) fn write_entry(path: &Path, text: Option<&str>) -> io::Result<()> {
        if let Some(text) = text {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            super::write_atomically(path, text)
        } else {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::io;
    use std::path::Path;

    use super::{launch_agent, launch_agent_path};

    pub(super) fn set(exe: &Path, enabled: bool, minimized: bool) -> io::Result<()> {
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| io::Error::other("no home directory"))?;
        let path = launch_agent_path(&home);
        if enabled {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            super::write_atomically(&path, &launch_agent(exe, minimized))
        } else {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::path::Path;
    use std::process::Command;

    use super::{RUN_KEY, RUN_VALUE, run_command};

    pub(super) fn set(exe: &Path, enabled: bool, minimized: bool) -> io::Result<()> {
        let mut reg = Command::new("reg");
        if enabled {
            reg.args(["add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d"])
                .arg(run_command(exe, minimized))
                .arg("/f");
        } else {
            reg.args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"]);
        }
        let output = reg.output()?;
        // Deleting a value that is not there is not an error for us.
        if output.status.success() || !enabled {
            Ok(())
        } else {
            Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_detection_recognises_flatpak_and_snap() {
        assert_eq!(sandbox_from(false, false), None);
        assert_eq!(sandbox_from(true, false), Some(Sandbox::Flatpak));
        assert_eq!(sandbox_from(false, true), Some(Sandbox::Snap));
        // A Flatpak is never also reported as a Snap.
        assert_eq!(sandbox_from(true, true), Some(Sandbox::Flatpak));
    }

    #[test]
    fn the_desktop_entry_names_the_app_and_starts_it() {
        let text = desktop_entry(Path::new("/opt/zalor/zalor-desktop"), false);
        assert!(text.starts_with("[Desktop Entry]\n"));
        assert!(text.contains("\nType=Application\n"));
        assert!(text.contains("\nExec=/opt/zalor/zalor-desktop\n"));
        assert!(text.contains("\nIcon=io.github.tnowad.Zalor\n"));
        assert!(text.contains("\nTerminal=false\n"));
        assert!(text.contains("\nX-GNOME-Autostart-enabled=true\n"));
        assert!(!text.contains("--minimized"));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn minimised_start_adds_the_flag() {
        let text = desktop_entry(Path::new("/usr/bin/zalor-desktop"), true);
        assert!(text.contains("\nExec=/usr/bin/zalor-desktop --minimized\n"));
    }

    #[test]
    fn the_entry_beside_the_unit_is_flagged_and_skipped_by_systemd() {
        let text = fallback_entry(Path::new("/usr/bin/zalor-desktop"), true);
        assert!(text.contains("\nExec=/usr/bin/zalor-desktop --minimized --autostart\n"));
        assert!(text.ends_with("\nX-systemd-skip=true\n"));
        assert!(text.contains("\nTryExec=/usr/bin/zalor-desktop\n"));
        let plain = desktop_entry(Path::new("/usr/bin/zalor-desktop"), true);
        assert!(!plain.contains("--autostart") && !plain.contains("X-systemd-skip"));
    }

    #[test]
    fn the_fallback_stands_aside_only_when_the_unit_starts() {
        for state in ["active\n", "activating\n", "reloading\n"] {
            assert!(unit_starts(true, true, state), "{state}");
        }
        // Bare sway or i3, or no systemd at all.
        for state in ["inactive\n", "failed\n", ""] {
            assert!(!unit_starts(true, true, state), "{state}");
        }
        assert!(!unit_starts(false, true, "active"), "no unit of ours");
        assert!(!unit_starts(true, false, "active"), "disabled by hand");
    }

    #[test]
    fn exec_paths_with_spaces_and_specials_are_quoted() {
        assert_eq!(exec_quote("/usr/bin/zalor"), "/usr/bin/zalor");
        assert_eq!(exec_quote("/home/a b/zalor"), "\"/home/a b/zalor\"");
        assert_eq!(exec_quote("/x/$HOME/z"), "\"/x/\\$HOME/z\"");
        assert_eq!(exec_quote("a\"b"), "\"a\\\"b\"");
        let text = desktop_entry(Path::new("/home/a b/zalor"), true);
        assert!(text.contains("\nExec=\"/home/a b/zalor\" --minimized\n"));
    }

    #[test]
    fn the_unit_is_a_notify_service_of_the_graphical_session() {
        let text = service_unit(Path::new("/usr/bin/zalor-desktop"), true);
        assert!(text.starts_with(&format!("{UNIT_MARKER}\n[Unit]\n")));
        for line in [
            "ExecStart=/usr/bin/zalor-desktop --minimized",
            "Type=notify",
            "NotifyAccess=main",
            "Restart=on-failure",
            "WatchdogSec=60s",
            "KillMode=mixed",
            "PartOf=graphical-session.target",
            "Requisite=graphical-session.target",
            "WantedBy=graphical-session.target",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}");
        }
        let plain = service_unit(Path::new("/usr/bin/zalor-desktop"), false);
        assert!(
            plain
                .lines()
                .any(|l| l == "ExecStart=/usr/bin/zalor-desktop")
        );
        assert_eq!(
            service_unit_path(Path::new("/home/u/.config")),
            Path::new("/home/u/.config/systemd/user/zalor.service")
        );
    }

    #[test]
    fn exec_start_words_are_quoted_for_systemd() {
        assert_eq!(systemd_quote("/usr/bin/zalor"), "/usr/bin/zalor");
        assert_eq!(systemd_quote("/home/a b/zalor"), "\"/home/a b/zalor\"");
        // No specifier or variable expansion.
        assert_eq!(systemd_quote("/x/100%/$HOME"), "/x/100%%/$$HOME");
        assert_eq!(systemd_quote("/a \"b\""), "\"/a \\\"b\\\"\"");
        assert_eq!(systemd_quote(""), "\"\"");
    }

    #[test]
    fn the_file_lives_in_the_autostart_directory() {
        assert_eq!(
            desktop_entry_path(Path::new("/home/u/.config")),
            Path::new("/home/u/.config/autostart/io.github.tnowad.Zalor.desktop")
        );
    }

    #[test]
    fn the_launch_agent_is_a_plist_that_runs_at_load() {
        let text = launch_agent(
            Path::new("/Applications/zalor.app/Contents/MacOS/zalor-desktop"),
            true,
        );
        assert!(text.contains("<key>Label</key>\n    <string>io.github.tnowad.Zalor</string>"));
        assert!(text.contains("<key>RunAtLoad</key>\n    <true/>"));
        assert!(
            text.contains("<string>/Applications/zalor.app/Contents/MacOS/zalor-desktop</string>")
        );
        assert!(text.contains("<string>--minimized</string>"));
        assert!(!launch_agent(Path::new("/a&b"), false).contains("--minimized"));
        assert!(launch_agent(Path::new("/a&b"), false).contains("/a&amp;b"));
        assert_eq!(
            launch_agent_path(Path::new("/Users/u")),
            Path::new("/Users/u/Library/LaunchAgents/io.github.tnowad.Zalor.plist")
        );
    }

    #[test]
    fn the_run_key_value_quotes_the_path() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\zalor\zalor-desktop.exe"), true),
            r#""C:\Program Files\zalor\zalor-desktop.exe" --minimized"#
        );
        assert_eq!(run_command(Path::new(r"C:\z.exe"), false), r#""C:\z.exe""#);
        assert!(RUN_KEY.ends_with(r"CurrentVersion\Run"));
        assert_eq!(RUN_VALUE, "zalor");
    }

    /// The uninstaller removes the entry only when it is exactly what this module writes for
    /// the installed copy, and not while a newer installer is replacing it.
    #[test]
    fn the_uninstaller_removes_only_its_own_run_entry() {
        let manifest = include_str!("../../Cargo.toml");
        let installed = Path::new(r"$INSTDIR\zalor-desktop.exe");
        for minimized in [false, true] {
            // As written in a TOML string.
            let compare =
                format!("$R7 == '{}'", run_command(installed, minimized)).replace('\\', r"\\");
            assert!(manifest.contains(&compare), "{compare}");
        }
        // Nothing goes until the uninstaller has succeeded: the user may still cancel it.
        let (before, uninstall) = manifest.split_once("Function un.onUninstSuccess").unwrap();
        assert!(!before.contains("Section \"un."));
        for removal in ["Delete \"$SENDTO", "DeleteRegValue", "DeleteRegKey"] {
            assert!(!before.contains(removal), "{removal}");
            assert!(uninstall.contains(removal), "{removal}");
        }
        let guard = uninstall.find("$PassiveMode != 1").unwrap();
        let delete = uninstall.find("DeleteRegValue").unwrap();
        assert!(guard < delete);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn enabling_and_disabling_writes_and_removes_the_file() {
        let dir = std::env::temp_dir().join(format!("zalor-autostart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = desktop_entry_path(&dir);
        let exe = Path::new("/opt/zalor-desktop");
        platform::write_entry(&path, Some(&desktop_entry(exe, true))).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            desktop_entry(exe, true)
        );
        // Changing the flag rewrites it.
        platform::write_entry(&path, Some(&desktop_entry(exe, false))).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("--minimized")
        );
        platform::write_entry(&path, None).unwrap();
        assert!(!path.exists());
        // Turning off when it is not there is fine.
        platform::write_entry(&path, None).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The old file is never cut short: it is replaced whole, and a link to it stays.
    #[cfg(unix)]
    #[test]
    fn a_rewrite_replaces_the_file_in_one_step() {
        use std::io::Read as _;
        let dir = std::env::temp_dir().join(format!("zalor-atomic-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (real, link) = (dir.join("zalor.service"), dir.join("link.service"));
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut reader = std::fs::File::open(&real).unwrap();
        write_atomically(&link, "new").unwrap();
        let mut seen = String::new();
        reader.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "old");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
