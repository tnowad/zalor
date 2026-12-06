//! [`Command::OpenFile`](zalor_model::Command::OpenFile) and
//! [`Command::SaveFile`](zalor_model::Command::SaveFile): download a video, voice message, file
//! or picture with the session's HTTP client, then save it or hand it to the system's app.
//!
//! Zalo's media CDNs (`*.zdn.vn`, `*.dlfl.vn`, `*.dlmd.me`) serve these URLs with a plain GET,
//! no cookies or referer needed (docs/re/message-types.md §3); the session's transport is used
//! anyway, as for pictures.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use zalo_client::Transport;
use zalor_model::ClientEvent;

use super::Live;
use super::platform::Platform;

/// The largest file downloaded (videos and documents; Zalo's own limit is 1 GB).
const MAX_FILE_BYTES: usize = 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_mins(10);

/// `name` made safe as a file name: no path separators or control characters, not empty.
pub(super) fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    if cleaned.is_empty() {
        "download".to_owned()
    } else {
        cleaned.chars().take(150).collect()
    }
}

/// `dir/name`, or `dir/stem (n).ext` for the first `n` that does not exist yet.
pub(super) fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..10_000)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

async fn fetch<T: Transport + 'static>(live: &Live<T>, url: &str) -> Result<Vec<u8>, String> {
    // An E2EE file (`?e2esession=<key>`) is fetched without its key and decrypted.
    let (target, key) = super::e2ee::media_target(url)?;
    let body = fetch_plain(live, &target).await?;
    super::e2ee::media_plain(key.as_ref(), body)
}

async fn fetch_plain<T: Transport + 'static>(live: &Live<T>, url: &str) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("bad URL: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(format!("unsupported scheme {}", parsed.scheme()));
    }
    let (status, body) = live
        .api
        .transport()
        .get_bytes(parsed, TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    match status {
        200..=299 if body.len() <= MAX_FILE_BYTES => Ok(body),
        200..=299 => Err(format!("too large ({} bytes)", body.len())),
        404 | 410 => Err("the file is no longer on Zalo's server".to_owned()),
        s => Err(format!("HTTP {s}")),
    }
}

/// Downloads `url` and saves it as `name` in the downloads folder (`open` false), or into the
/// open folder and hands it to the system's app (`open` true).
pub(super) async fn download<T: Transport + 'static, P: Platform>(
    live: Arc<Live<T>>,
    platform: Arc<P>,
    url: String,
    name: String,
    open: bool,
) {
    let result = async {
        let bytes = fetch(&live, &url).await?;
        let dir = if open {
            platform.open_dir()
        } else {
            platform
                .downloads_dir()
                .ok_or("there is no downloads folder")?
        };
        let name = safe_name(&name);
        let platform = platform.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            let path = unique_path(&dir, &name);
            std::fs::write(&path, &bytes)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            if open {
                platform.open_path(&path)?;
            }
            Ok::<_, String>(path)
        })
        .await
        .map_err(|e| format!("file task failed: {e}"))?
    }
    .await;
    live.emit(match result {
        Ok(path) => ClientEvent::FileDownloaded {
            url,
            path: path.display().to_string(),
            opened: open,
        },
        Err(reason) => {
            log::debug!("file download failed: {reason}");
            ClientEvent::FileFailed { url, reason }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("báo cáo.pdf"), "báo cáo.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(" .. "), "download");
        assert_eq!(safe_name("a\nb:c.txt"), "a_b_c.txt");
    }

    #[test]
    fn paths_are_made_unique() {
        let dir = zalo_client::testing::TempDir::new("zalor-files");
        assert_eq!(unique_path(dir.path(), "a.jpg"), dir.path().join("a.jpg"));
        std::fs::write(dir.path().join("a.jpg"), b"x").unwrap();
        assert_eq!(
            unique_path(dir.path(), "a.jpg"),
            dir.path().join("a (1).jpg")
        );
        std::fs::write(dir.path().join("a (1).jpg"), b"x").unwrap();
        assert_eq!(
            unique_path(dir.path(), "a.jpg"),
            dir.path().join("a (2).jpg")
        );
        std::fs::write(dir.path().join("noext"), b"x").unwrap();
        assert_eq!(
            unique_path(dir.path(), "noext"),
            dir.path().join("noext (1)")
        );
    }
}
