//! "Start zalor when I log in".
//!
//! - Linux: an XDG autostart entry, `$XDG_CONFIG_HOME/autostart/io.github.tnowad.Zalor.desktop`
//!   (freedesktop.org Desktop Application Autostart Specification). Inside a Flatpak or Snap the
//!   desktop environment does not read that directory; the sandbox's own autostart portal is not
//!   used yet.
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

/// The app id, also the `.desktop` file's name (packaging/linux).
pub const APP_ID: &str = "io.github.tnowad.Zalor";
/// Command-line flag: start with the window closed to the tray.
pub const MINIMIZED_FLAG: &str = "--minimized";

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
    let exe = std::env::current_exe()?;
    platform::set(&exe, enabled, minimized)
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
