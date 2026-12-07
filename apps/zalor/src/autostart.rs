//! "Start zalor when I log in".
//!
//! - Linux: an XDG autostart entry, `$XDG_CONFIG_HOME/autostart/io.github.tnowad.Zalor.desktop`
//!   (freedesktop.org Desktop Application Autostart Specification).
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

/// The XDG autostart file's contents for `exe`.
pub fn desktop_entry(exe: &Path, minimized: bool) -> String {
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
         Exec={exec}\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Network;InstantMessaging;\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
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

/// Turns start-at-login on or off for the running program.
pub fn set(enabled: bool, minimized: bool) -> io::Result<()> {
    match sandbox() {
        None => {
            let exe = std::env::current_exe()?;
            platform::set(&exe, enabled, minimized)
        }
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
                if let Err(e) = set_flatpak(enabled, minimized) {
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
        .reason("Start zalor when you log in to receive messages")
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

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::io;
    use std::path::Path;

    use super::{desktop_entry, desktop_entry_path};

    pub(super) fn set(exe: &Path, enabled: bool, minimized: bool) -> io::Result<()> {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))
            .ok_or_else(|| io::Error::other("no home directory"))?;
        write_entry(&desktop_entry_path(&config_home), exe, enabled, minimized)
    }

    pub(super) fn write_entry(
        path: &Path,
        exe: &Path,
        enabled: bool,
        minimized: bool,
    ) -> io::Result<()> {
        if enabled {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, desktop_entry(exe, minimized))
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
            std::fs::write(&path, launch_agent(exe, minimized))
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
    fn exec_paths_with_spaces_and_specials_are_quoted() {
        assert_eq!(exec_quote("/usr/bin/zalor"), "/usr/bin/zalor");
        assert_eq!(exec_quote("/home/a b/zalor"), "\"/home/a b/zalor\"");
        assert_eq!(exec_quote("/x/$HOME/z"), "\"/x/\\$HOME/z\"");
        assert_eq!(exec_quote("a\"b"), "\"a\\\"b\"");
        let text = desktop_entry(Path::new("/home/a b/zalor"), true);
        assert!(text.contains("\nExec=\"/home/a b/zalor\" --minimized\n"));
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

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn enabling_and_disabling_writes_and_removes_the_file() {
        let dir = std::env::temp_dir().join(format!("zalor-autostart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = desktop_entry_path(&dir);
        let exe = Path::new("/opt/zalor-desktop");
        platform::write_entry(&path, exe, true, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            desktop_entry(exe, true)
        );
        // Changing the flag rewrites it.
        platform::write_entry(&path, exe, true, false).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("--minimized")
        );
        platform::write_entry(&path, exe, false, false).unwrap();
        assert!(!path.exists());
        // Turning off when it is not there is fine.
        platform::write_entry(&path, exe, false, false).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
