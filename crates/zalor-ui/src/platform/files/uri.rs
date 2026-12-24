//! File URIs copied from a file manager (`text/uri-list`, GNOME's `x-special/gnome-copied-files`)
//! as they arrive in a text paste.

#[cfg(any(not(target_os = "android"), test))]
use std::fmt::Write as _;
#[cfg(any(not(target_os = "android"), test))]
use std::path::Path;
use std::path::PathBuf;

/// The files named by pasted `text`, or empty when the text is not a list of `file://` URIs of
/// files that exist (ordinary text must stay ordinary text).
///
/// Accepts one URI per line, with the `x-special/...` header and the `copy` / `cut` line GNOME
/// and Nautilus put before them, and `#` comments of `text/uri-list`.
pub fn paths_from_paste(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with('#') || line.starts_with("x-special/") || matches!(line, "copy" | "cut")
        {
            continue;
        }
        let Some(path) = path_from_uri(line) else {
            return Vec::new();
        };
        if !path.is_file() {
            return Vec::new();
        }
        paths.push(path);
    }
    paths
}

/// The local path of a `file://` URI (host empty or `localhost`), percent-decoded.
pub fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = if rest.starts_with('/') {
        rest
    } else {
        rest.strip_prefix("localhost")
            .filter(|p| p.starts_with('/'))?
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let bytes = percent_decode(path)?;
    #[cfg(unix)]
    let path = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes);
    #[cfg(not(unix))]
    let path = without_drive_slash(String::from_utf8(bytes).ok()?);
    Some(PathBuf::from(path))
}

/// `file://` URI of an absolute `path`, percent-encoded. Only the desktop hands these out.
#[cfg(any(not(target_os = "android"), test))]
pub fn uri_from_path(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(not(unix))]
    let bytes = drive_uri_path(&path.to_string_lossy()).into_bytes();
    let mut out = String::from("file://");
    for b in bytes {
        // The drive's colon stays as it is on Windows: `file:///C:/...`.
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) || (cfg!(windows) && b == b':') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A Windows path as the path part of a URI: `C:\a` is `/C:/a`.
#[cfg(any(not(unix), test))]
fn drive_uri_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    }
}

/// The other way: a URI's `/C:/a` is the Windows path `C:/a`.
#[cfg(any(not(unix), test))]
fn without_drive_slash(mut path: String) -> String {
    if matches!(path.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic()) {
        path.remove(0);
    }
    path
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_decode_to_paths() {
        assert_eq!(
            path_from_uri("file:///home/a/My%20File%C3%A9.png"),
            Some(PathBuf::from("/home/a/My Fileé.png"))
        );
        assert_eq!(path_from_uri("file://localhost/x"), Some("/x".into()));
        assert_eq!(path_from_uri("file://other/x"), None);
        assert_eq!(path_from_uri("https://x/y"), None);
        assert_eq!(path_from_uri("file:///bad%2"), None);
    }

    #[test]
    fn windows_drives_in_uris() {
        assert_eq!(drive_uri_path(r"C:\a b\c.txt"), "/C:/a b/c.txt");
        assert_eq!(drive_uri_path("/tmp/x"), "/tmp/x");
        assert_eq!(without_drive_slash("/C:/a b/c.txt".into()), "C:/a b/c.txt");
        assert_eq!(without_drive_slash("/tmp/x".into()), "/tmp/x");
    }

    #[test]
    fn uris_round_trip() {
        let p = PathBuf::from("/tmp/a b/ü#1.txt");
        assert_eq!(path_from_uri(&uri_from_path(&p)), Some(p));
    }

    #[test]
    fn a_paste_of_existing_files_is_a_file_list() {
        let dir = std::env::temp_dir().join(format!("zalor-uri-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a b.txt"), dir.join("b.png"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "y").unwrap();
        let (ua, ub) = (uri_from_path(&a), uri_from_path(&b));
        assert_eq!(
            paths_from_paste(&format!("{ua}\r\n{ub}\r\n")),
            [a.clone(), b.clone()]
        );
        assert_eq!(
            paths_from_paste(&format!("x-special/gnome-copied-files\ncopy\n{ua}")),
            [a]
        );
        // Text, a missing file or a mix stays ordinary text.
        assert!(paths_from_paste("hello").is_empty());
        assert!(paths_from_paste("file:///nonexistent/zalor").is_empty());
        assert!(paths_from_paste(&format!("{ub}\nhello")).is_empty());
        assert!(paths_from_paste("").is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
