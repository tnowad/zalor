//! [`Command::OpenFile`](zalor_model::Command::OpenFile) and
//! [`Command::SaveFile`](zalor_model::Command::SaveFile): download a video, voice message, file
//! or picture with the session's HTTP client, then save it or hand it to the system's app.
//!
//! Zalo's media CDNs (`*.zdn.vn`, `*.dlfl.vn`, `*.dlmd.me`) serve these URLs with a plain GET,
//! no cookies or referer needed (docs/re/message-types.md §3); the session's transport is used
//! anyway, as for pictures.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use zalo_client::Transport;
use zalor_model::ClientEvent;

use super::platform::Platform;
use super::{Live, download_index};

/// The largest file downloaded (videos and documents; Zalo's own limit is 1 GB).
const MAX_FILE_BYTES: usize = 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_mins(10);

/// The largest video the in-app player downloads; bigger ones open in the system's player.
const MAX_VIDEO_BYTES: u64 = 256 * 1024 * 1024;
/// Progress events are sent at most this often (and at least this many bytes apart).
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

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

pub(super) async fn fetch<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
) -> Result<Vec<u8>, String> {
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
/// open folder and hands it to the system's app (`open` true). A URL downloaded before, whose
/// file is still there ([`download_index`]), is not downloaded again.
pub(super) async fn download<T: Transport + 'static, P: Platform>(
    live: Arc<Live<T>>,
    platform: Arc<P>,
    url: String,
    name: String,
    open: bool,
) {
    let result = async {
        let dir = if open {
            // `media/<uid>/ZaloDownloads` like the original, else the platform's folder.
            live.sync_root
                .as_deref()
                .and_then(|root| download_index::downloads_dir(root, &live.uid))
                .unwrap_or_else(|| platform.open_dir())
        } else {
            platform
                .downloads_dir()
                .ok_or("there is no downloads folder")?
        };
        let name = safe_name(&name);
        let known = known_file(&live, &url).await;
        // Opening reuses any indexed copy; saving reuses one already in the downloads folder
        // and copies one kept elsewhere.
        let reuse = known
            .clone()
            .filter(|p| open || p.parent() == Some(dir.as_path()));
        let bytes = match (&reuse, known) {
            (Some(_), _) => None,
            (None, Some(from)) => {
                let read = tokio::task::spawn_blocking(move || std::fs::read(from))
                    .await
                    .map_err(|e| format!("file task failed: {e}"))?;
                Some(read.map_err(|e| format!("cannot read the downloaded file: {e}"))?)
            }
            (None, None) => Some(fetch(&live, &url).await?),
        };
        let (platform, live, url) = (platform.clone(), live.clone(), url.clone());
        tokio::task::spawn_blocking(move || {
            let path = match (reuse, bytes) {
                (Some(path), _) => path,
                (None, Some(bytes)) => {
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                    let path = unique_path(&dir, &name);
                    std::fs::write(&path, &bytes)
                        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                    // A file in the user's own folder is theirs: it does not expire.
                    remember(&live, &url, &path, bytes.len() as u64, !open);
                    path
                }
                (None, None) => return Err("nothing to save".to_owned()),
            };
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

fn now_ms() -> u64 {
    u64::try_from(super::map::now().millis()).unwrap_or(0)
}

/// The file `url` was downloaded to before, if the index still has it. Expired kept files are
/// deleted on the way ([`download_index::SHELF_LIFE_MS`]).
pub(super) async fn known_file<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
) -> Option<PathBuf> {
    let root = live.sync_root.clone()?;
    let (uid, url) = (live.uid.clone(), url.to_owned());
    tokio::task::spawn_blocking(move || {
        let mut index = download_index::load(&root, &uid);
        let before = index.clone();
        for path in index.prune(now_ms()) {
            let _ = std::fs::remove_file(path);
        }
        if index != before {
            download_index::save(&root, &uid, &index);
        }
        index.lookup(&url, now_ms())
    })
    .await
    .ok()
    .flatten()
}

/// Records a downloaded file in the index (`saved`: it is in the user's own folder).
pub(super) fn remember<T>(live: &Live<T>, url: &str, path: &Path, size: u64, saved: bool) {
    let Some(root) = live.sync_root.as_deref() else {
        return;
    };
    let mut index = download_index::load(root, &live.uid);
    index.record(url, path, size, saved, now_ms());
    download_index::save(root, &live.uid, &index);
}

/// Where the video at `url` goes: a file of its own in the temp folder, so two videos never
/// share one and the same video reuses its name.
fn video_path(dir: &Path, url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    dir.join(format!("video-{:016x}.mp4", h.finish()))
}

/// [`Command::FetchVideo`](zalor_model::Command::FetchVideo): downloads the video to a temporary
/// file with progress events, for the in-app player.
pub(super) async fn fetch_video<T: Transport + 'static, P: Platform>(
    live: Arc<Live<T>>,
    platform: Arc<P>,
    url: String,
) {
    let result = async {
        // A video of an E2EE chat (`?e2esession=<key>`) is fetched without its key and
        // decrypted in place once it is all here.
        let (target, key) = super::e2ee::media_target(&url)?;
        let parsed = url::Url::parse(&target).map_err(|e| format!("bad URL: {e}"))?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(format!("unsupported scheme {}", parsed.scheme()));
        }
        let dir = platform.open_dir().join("video");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let path = video_path(&dir, &url);
        let last = std::sync::Mutex::new(Instant::now());
        let report = |done: u64, total: Option<u64>| {
            let mut at = last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if at.elapsed() >= PROGRESS_EVERY || total == Some(done) {
                *at = Instant::now();
                live.emit(ClientEvent::VideoProgress {
                    url: url.clone(),
                    done,
                    total,
                });
            }
        };
        let status = live
            .api
            .transport()
            .download(parsed, TIMEOUT, &path, MAX_VIDEO_BYTES, &report)
            .await
            .map_err(|e| {
                let _ = std::fs::remove_file(&path);
                match e.to_string() {
                    m if m.starts_with("too large") => format!(
                        "this video is {m}, over the {} MB the player takes: open it in the system player",
                        MAX_VIDEO_BYTES / (1024 * 1024)
                    ),
                    m => m,
                }
            })?;
        match status {
            200..=299 => {}
            404 | 410 => return Err("the video is no longer on Zalo's server".to_owned()),
            s => return Err(format!("HTTP {s}")),
        }
        if key.is_some() {
            let decrypted = std::fs::read(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))
                .and_then(|body| super::e2ee::media_plain(key.as_ref(), body))
                .and_then(|plain| {
                    std::fs::write(&path, plain)
                        .map_err(|e| format!("cannot write {}: {e}", path.display()))
                });
            if let Err(e) = decrypted {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        }
        Ok(path)
    }
    .await;
    live.emit(match result {
        Ok(path) => ClientEvent::VideoReady {
            url,
            path: path.display().to_string(),
        },
        Err(reason) => {
            log::debug!("video fetch failed: {reason}");
            ClientEvent::VideoFailed { url, reason }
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
