//! [`Command::OpenFile`](zalor_model::Command::OpenFile) and
//! [`Command::SaveFile`](zalor_model::Command::SaveFile): download a video, voice message, file
//! or picture with the session's HTTP client, then save it or hand it to the system's app.
//!
//! Zalo's media CDNs (`*.zdn.vn`, `*.dlfl.vn`, `*.dlmd.me`) serve these URLs with a plain GET,
//! no cookies or referer needed (docs/re/message-types.md §3); the session's transport is used
//! anyway, as for pictures.

pub(super) mod autodl;
mod decrypted;
pub mod download_index;
pub mod file_prefs;
pub(super) mod media;
pub(super) mod media_cache;
mod partial;
pub(super) mod resp_cache;
pub(super) mod sign_out;
mod tasks;
pub(super) mod temp;
mod write;
use super::files;
pub(super) use decrypted::fetch_into;
pub(super) use partial::sweep_staging;
use std::collections::HashMap;
use std::fs::File;
use std::future::Future;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};
pub(super) use tasks::*;
pub(super) use write::*;
pub(crate) use write::{candidates, safe_name};

use tokio::sync::watch;
use tokio::task::AbortHandle;

use zalo_client::Transport;
use zalor_model::ClientEvent;

use super::Live;
use super::map::now_ms;
use super::platform::Platform;

/// The largest file downloaded (videos and documents; Zalo's own limit is 1 GB).
const MAX_FILE_BYTES: usize = 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_mins(10);

/// The largest video the in-app player downloads; bigger ones open in the system's player.
const MAX_VIDEO_BYTES: u64 = 256 * 1024 * 1024;
/// Progress events are sent at most this often (and at least this many bytes apart).
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

/// A progress callback for `transport` downloads: sends the event `make` builds, at most every
/// [`PROGRESS_EVERY`] (and at the end), and not at all for bodies known to be under `min_total`
/// bytes (they arrive before a progress bar would show).
pub(super) fn reporter<T: Transport + 'static>(
    live: &Live<T>,
    min_total: u64,
    make: impl Fn(u64, Option<u64>) -> ClientEvent + Send + Sync,
) -> impl Fn(u64, Option<u64>) + Send + Sync {
    let last = Mutex::new(None::<Instant>);
    move |done, total| {
        if total.is_some_and(|t| t < min_total) {
            return;
        }
        let mut at = last.lock().unwrap_or_else(PoisonError::into_inner);
        if at.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) || total == Some(done) {
            *at = Some(Instant::now());
            live.emit(make(done, total));
        }
    }
}

/// [`fetch`] for a download no press asked for (auto-download, the files of an export): only
/// from Zalo, redirects included, and no more than `max` bytes. Anything else would tell
/// whoever sent the message that it arrived, and from where.
pub(super) async fn fetch_unasked<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    max: u64,
) -> Result<Vec<u8>, String> {
    if !zalor_model::links::is_zalo_media(url) {
        return Err("not from Zalo: only a press downloads it".to_owned());
    }
    // The key of an E2EE file is in the query, which this keeps.
    fetch_as(live, url, Some(max)).await
}

pub(super) async fn fetch<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
) -> Result<Vec<u8>, String> {
    fetch_as(live, url, None).await
}

async fn fetch_as<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    unasked: Option<u64>,
) -> Result<Vec<u8>, String> {
    // An E2EE file (`?e2esession=<key>`) is fetched without its key and decrypted.
    let (target, key) = super::e2ee::media_target(url)?;
    let progress = reporter(live, 0, |done, total| ClientEvent::FileProgress {
        url: url.to_owned(),
        done,
        total,
    });
    let (target, max) = match unasked {
        // The size a message claims is the sender's: the download itself stops at the limit.
        Some(max) => (
            zalor_model::links::zalo_only(&target),
            max.min(MAX_FILE_BYTES as u64),
        ),
        None => (target, MAX_FILE_BYTES as u64),
    };
    let body = fetch_plain(live, &target, max, &progress).await?;
    super::e2ee::media_plain(key.as_ref(), body)
}

async fn fetch_plain<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    max: u64,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("bad URL: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(format!("unsupported scheme {}", parsed.scheme()));
    }
    let (status, body) = live
        .api
        .transport()
        .get_bytes_progress(parsed, TIMEOUT, max, progress)
        .await
        .map_err(|e| e.to_string())?;
    match status {
        200..=299 => Ok(body),
        404 | 410 => Err("the file is no longer on Zalo's server".to_owned()),
        s => Err(format!("HTTP {s}")),
    }
}

/// What is at `url`: of a voice message not uploaded, the queue's copy of the recording.
async fn contents<T: Transport + 'static>(live: &Live<T>, url: &str) -> Result<Vec<u8>, String> {
    let Some(local_id) = zalor_model::local_voice_id(url) else {
        return fetch(live, url).await;
    };
    let audio = live.outbox.recording(local_id).await;
    Ok(audio.ok_or("the recording is not on this device")?.to_vec())
}

/// Downloads `url` and saves it as `name` in the downloads folder (`open` false), or into the
/// open folder and hands it to the system's app (`open` true). A URL downloaded before, whose
/// file is still there ([`download_index`]), is not downloaded again. One being downloaded ahead
/// ([`super::autodl`]) is waited for.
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
        let claim = live.in_flight.claim(&url).await;
        let known = known_file(&live, &url).await;
        // Opening reuses any indexed copy; saving reuses one already in the downloads folder
        // and copies one kept elsewhere.
        let reuse = known
            .clone()
            .filter(|p| (open || p.parent() == Some(dir.as_path())) && same_type(p, &name));
        // A file of an encrypted chat not here yet is decrypted on disk, not in memory.
        let keyed = super::e2ee::media_target(&url)?.1.is_some();
        // In the user's own folder, what is decrypted is written where a crash does not leave
        // it behind.
        let staged = !open && keyed && reuse.is_none();
        let staging = partial::staging(staged, &dir, live.sync_root.as_deref())?;
        let work = staging
            .as_ref()
            .map_or(dir.as_path(), partial::Staging::path);
        let mut decrypted = if reuse.is_none() && known.is_none() && keyed {
            let progress = reporter(&live, 0, |done, total| ClientEvent::FileProgress {
                url: url.clone(),
                done,
                total,
            });
            Some(fetch_into(&live, &url, work, &progress).await?)
        } else {
            None
        };
        let mut bytes = match (&reuse, known) {
            (Some(_), _) => None,
            (None, Some(from)) => {
                let read = tokio::task::spawn_blocking(move || std::fs::read(from))
                    .await
                    .map_err(|e| format!("file task failed: {e}"))?;
                Some(read.map_err(|e| format!("cannot read the downloaded file: {e}"))?)
            }
            (None, None) if decrypted.is_some() => None,
            (None, None) => Some(contents(&live, &url).await?),
        };
        // A copy of a decrypted file is as private as the download of one.
        if staging.is_some()
            && let Some(copy) = bytes.take()
        {
            decrypted = Some(partial::write_in(work, &copy)?);
        }
        let (platform, live, url) = (platform.clone(), live.clone(), url.clone());
        let fence = live.fence.clone();
        let store = move || {
            let path = match (reuse, bytes) {
                (Some(path), _) => path,
                (None, Some(bytes)) => {
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                    let path = write_new(&dir, &name, &bytes)?;
                    // A file in the user's own folder is theirs: it does not expire.
                    remember(&live, &url, &path, bytes.len() as u64, !open);
                    path
                }
                (None, None) => match decrypted {
                    Some(plain) => {
                        let (path, size) = partial::persist(plain, &dir, &name)?;
                        remember(&live, &url, &path, size, !open);
                        path
                    }
                    None => return Err(zalor_ui::i18n::t("err.nothing_save").to_owned()),
                },
            };
            drop(staging);
            // Indexed: the waiters can have it.
            drop(claim);
            if open {
                platform.open_path(&path)?;
            }
            Ok::<_, String>(path)
        };
        tokio::task::spawn_blocking(move || {
            fence
                .write(store)
                .unwrap_or_else(|| Err("signed out".to_owned()))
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

/// Tells the UI which downloads of earlier sessions are still there.
pub(super) async fn announce_known<T: Transport + 'static>(live: Arc<Live<T>>) {
    let Some(root) = live.sync_root.clone() else {
        return;
    };
    let uid = live.uid.clone();
    let found = tokio::task::spawn_blocking(move || {
        let index = download_index::load(&root, &uid);
        let now = now_ms();
        index
            .entries()
            .filter_map(|(url, _)| {
                let path = index.lookup(url, now)?;
                Some((url.to_owned(), path.display().to_string()))
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    if !found.is_empty() {
        live.emit(ClientEvent::FilesOnDevice { files: found });
    }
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
        download_index::update(&root, &uid, |index| {
            for path in index.prune(now_ms()) {
                let _ = std::fs::remove_file(path);
            }
            index.lookup(&url, now_ms())
        })
    })
    .await
    .ok()
    .flatten()
}

/// Records a downloaded file in the index (`saved`: it is in the user's own folder). Blocks:
/// call it from a blocking thread.
pub(super) fn remember<T>(live: &Live<T>, url: &str, path: &Path, size: u64, saved: bool) {
    let Some(root) = live.sync_root.as_deref() else {
        return;
    };
    download_index::update(root, &live.uid, |index| {
        index.record(url, path, size, saved, now_ms());
    });
}

/// Where the video at `url` goes: a file of its own in the temp folder, so two videos never
/// share one and the same video reuses its name.
fn video_path(dir: &Path, url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    dir.join(format!("video-{:016x}.mp4", h.finish()))
}

/// Puts the decrypted video over the one as served, unless the sign-in has ended: it would
/// stay when the folder has been emptied.
fn write_decrypted(
    fence: &Fence,
    path: &Path,
    plain: tempfile::NamedTempFile,
) -> Result<(), String> {
    fence
        .write(|| plain.persist(path))
        .ok_or_else(|| "signed out".to_owned())?
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(())
}

/// [`Command::FollowRedirect`](zalor_model::Command::FollowRedirect).
pub(super) fn allow_redirect<T>(live: &Live<T>, url: String) {
    let mut allowed = live
        .redirects
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    allowed.insert(url);
}

/// Where to fetch `url` from at `target` without a press: a Zalo address stays with Zalo
/// through its redirects, unless the user let this one go on.
fn unasked_target<T>(live: &Live<T>, url: &str, target: String) -> String {
    let allowed = live
        .redirects
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if allowed.contains(url) {
        target
    } else {
        zalor_model::links::keep_on_zalo(&target)
    }
}

/// The host a Zalo address sent the download on to, from the transport's refusal.
fn moved_host(reason: &str) -> Option<&str> {
    let (_, host) = reason.split_once(zalo_client::http::NOT_ZALO)?;
    Some(host).filter(|h| !h.is_empty())
}

fn report_moved<T: Transport + 'static>(live: &Live<T>, url: &str, reason: &str) {
    if let Some(host) = moved_host(reason) {
        live.emit(ClientEvent::MediaMoved {
            url: url.to_owned(),
            host: host.to_owned(),
        });
    }
}

/// `reason` as it may be logged: without the host a message's address led to.
fn without_host(reason: &str) -> &str {
    moved_host(reason).map_or(reason, |_| "sent on to a site that is not Zalo's")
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
        // A video can play by itself: a redirect does not take it from Zalo to another site.
        let parsed = url::Url::parse(&unasked_target(&live, &url, target))
            .map_err(|e| format!("bad URL: {e}"))?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(format!("unsupported scheme {}", parsed.scheme()));
        }
        let dir = platform.open_dir().join("video");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let path = video_path(&dir, &url);
        // A video already downloaded (auto-download) is copied, as closing the player deletes
        // its file. One still being downloaded is waited for.
        live.in_flight.wait(&url).await;
        if let Some(kept) = known_file(&live, &url).await
            && live.fence.write(|| std::fs::copy(&kept, &path).is_ok()) == Some(true)
        {
            zalor_model::origin::mark_received(&path);
            return Ok(path);
        }
        // A fetch cancelled half way drops this guard and takes the partial file with it.
        let partial = Partial(Some(path.clone()));
        let report = reporter(&live, 0, |done, total| ClientEvent::VideoProgress {
            url: url.clone(),
            done,
            total,
        });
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
        if let Some(key) = key {
            let (fence, to) = (live.fence.clone(), path.clone());
            let done = tokio::task::spawn_blocking(move || {
                let plain = decrypted::decrypt(&key, &to, &dir)?;
                write_decrypted(&fence, &to, plain)
            })
            .await
            .map_err(|e| format!("file task failed: {e}"))
            .and_then(|r| r);
            if let Err(e) = done {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        }
        // The player can hand this file to the system's player.
        zalor_model::origin::mark_received(&path);
        partial.keep();
        Ok(path)
    }
    .await;
    live.emit(match result {
        Ok(path) => ClientEvent::VideoReady {
            url,
            path: path.display().to_string(),
        },
        Err(reason) => {
            report_moved(&live, &url, &reason);
            log::debug!("video fetch failed: {}", without_host(&reason));
            ClientEvent::VideoFailed { url, reason }
        }
    });
}

#[cfg(test)]
mod moved_tests {
    use super::{moved_host, without_host};

    #[test]
    fn the_refusal_names_the_host_and_the_log_does_not() {
        let reason = format!("network: {}other.test", zalo_client::http::NOT_ZALO);
        assert_eq!(moved_host(&reason), Some("other.test"));
        assert!(!without_host(&reason).contains("other.test"));
        assert_eq!(moved_host("HTTP 404"), None);
        assert_eq!(without_host("HTTP 404"), "HTTP 404");
    }
}
