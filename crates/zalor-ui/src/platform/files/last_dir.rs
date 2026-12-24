//! The folder the last file dialog ended in, kept across runs so the next dialog opens there.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `(loaded from disk yet, folder)`.
static LAST: Mutex<(bool, Option<PathBuf>)> = Mutex::new((false, None));

#[cfg(not(target_arch = "wasm32"))]
fn file() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "zalor").map(|d| d.data_dir().join("last_dir"))
}

#[cfg(target_arch = "wasm32")]
fn file() -> Option<PathBuf> {
    None
}

/// The remembered folder, if it still exists. Android's pickers have no folder to start in.
#[cfg(not(target_os = "android"))]
pub fn get() -> Option<PathBuf> {
    let mut last = LAST.lock().ok()?;
    if !last.0 {
        *last = (true, file().and_then(|f| read(&f)));
    }
    last.1.clone().filter(|d| d.is_dir())
}

/// Remembers the folder of `picked` (a file or a folder the user chose).
pub fn remember(picked: &Path) {
    let Some(dir) = dir_of(picked) else { return };
    if let Ok(mut last) = LAST.lock() {
        if last.0 && last.1.as_ref() == Some(&dir) {
            return;
        }
        if let Some(f) = file() {
            write(&f, &dir);
        }
        *last = (true, Some(dir));
    }
}

/// `path` itself when it is a folder, else its parent.
pub fn dir_of(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        Some(path.to_path_buf())
    } else {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    }
}

#[cfg(any(not(target_os = "android"), test))]
fn read(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}

fn write(file: &Path, dir: &Path) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(file, dir.to_string_lossy().as_bytes()) {
        log::warn!("cannot save the last folder: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_remembered_by_its_folder() {
        let dir = std::env::temp_dir().join(format!("zalor-lastdir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, "x").unwrap();
        assert_eq!(dir_of(&f), Some(dir.clone()));
        assert_eq!(dir_of(&dir), Some(dir.clone()));
        assert_eq!(
            dir_of(Path::new("/nonexistent/zalor/x.bin")),
            Some("/nonexistent/zalor".into())
        );
        assert_eq!(dir_of(Path::new("x.bin")), None);

        let store = dir.join("state").join("last_dir");
        write(&store, &dir);
        assert_eq!(read(&store), Some(dir.clone()));
        assert_eq!(read(&dir.join("missing")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
