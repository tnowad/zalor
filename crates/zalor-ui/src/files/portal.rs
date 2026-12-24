//! Handing a file to the desktop: "Open with..." and "Show in folder".
//!
//! On Linux these go over D-Bus: `org.freedesktop.FileManager1.ShowItems` (selects the file in the
//! user's file manager) and the `OpenURI` portal (`OpenFile` with `ask`, the app chooser, works from
//! a sandbox too). Without them the file (or its folder) goes to `xdg-open`. Both run on a thread
//! because D-Bus calls and a missing portal's timeout must not stall a frame.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Shows `path` selected in the file manager.
pub fn show_in_folder(path: &Path) {
    let path = path.to_path_buf();
    spawn("zalor-show-in-folder", move || {
        if let Err(e) = show_items(&path) {
            log::debug!("FileManager1.ShowItems failed ({e}); opening the folder instead");
            let dir = path.parent().unwrap_or(&path);
            if let Err(e) = open_default(dir) {
                log::warn!("cannot show {} in a folder: {e}", path.display());
            }
        }
    });
}

/// Lets the user pick the application to open `path` with.
pub fn open_with(path: &Path) {
    let path = path.to_path_buf();
    spawn("zalor-open-with", move || {
        if let Err(e) = app_chooser(&path) {
            log::debug!("OpenURI portal failed ({e}); using the default application");
            if let Err(e) = open_default(&path) {
                log::warn!("cannot open {}: {e}", path.display());
            }
        }
    });
}

/// Opens `path` in the desktop's default app for it.
pub fn open(path: &Path) {
    let path = path.to_owned();
    spawn("zalor-open", move || {
        if let Err(e) = open_default(&path) {
            log::warn!("could not open the file: {e}");
        }
    });
}

fn spawn(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(job) {
        log::warn!("cannot start {name}: {e}");
    }
}

#[cfg(target_os = "linux")]
fn show_items(path: &Path) -> Result<(), String> {
    use ashpd::zbus;
    let uri = super::uri::uri_from_path(path);
    pollster::block_on(async {
        let connection = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        connection
            .call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                "ShowItems",
                &(vec![uri.as_str()], ""),
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

#[cfg(not(target_os = "linux"))]
fn show_items(_path: &Path) -> Result<(), String> {
    Err("no file manager service on this platform".into())
}

#[cfg(target_os = "linux")]
fn app_chooser(path: &Path) -> Result<(), String> {
    use ashpd::desktop::open_uri::OpenFileRequest;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    pollster::block_on(async {
        OpenFileRequest::default()
            .ask(true)
            .send_file(&file)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

#[cfg(not(target_os = "linux"))]
fn app_chooser(_path: &Path) -> Result<(), String> {
    Err("no application chooser on this platform".into())
}

/// The platform's "open this" command, detached.
fn open_default(path: &Path) -> Result<(), String> {
    let opener = opener();
    let mut cmd = Command::new(opener.first().ok_or("no opener")?);
    cmd.args(&opener[1..])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Reap it without blocking the caller.
    spawn("zalor-opener-wait", move || {
        let _ = child.wait();
    });
    Ok(())
}

fn opener() -> Vec<PathBuf> {
    let words: &[&str] = if cfg!(target_os = "macos") {
        &["open"]
    } else if cfg!(windows) {
        &["explorer"]
    } else {
        &["xdg-open"]
    };
    words.iter().map(PathBuf::from).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn there_is_an_opener() {
        assert!(!super::opener().is_empty());
    }
}
