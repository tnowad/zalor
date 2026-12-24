//! [`Command::OpenFile`](zalor_model::Command::OpenFile) and
//! [`Command::SaveFile`](zalor_model::Command::SaveFile): download a video, voice message, file
//! or picture with the session's HTTP client, then save it or hand it to the system's app.
//!
//! Zalo's media CDNs (`*.zdn.vn`, `*.dlfl.vn`, `*.dlmd.me`) serve these URLs with a plain GET,
//! no cookies or referer needed (docs/re/message-types.md §3); the session's transport is used
//! anyway, as for pictures.

use std::collections::HashMap;
use std::fs::File;
use std::future::Future;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::task::AbortHandle;

use zalo_client::Transport;
use zalor_model::ClientEvent;

use super::map::now_ms;
use super::platform::Platform;
use super::{Live, download_index};

/// The largest file downloaded (videos and documents; Zalo's own limit is 1 GB).
const MAX_FILE_BYTES: usize = 1024 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_mins(10);

/// The largest video the in-app player downloads; bigger ones open in the system's player.
const MAX_VIDEO_BYTES: u64 = 256 * 1024 * 1024;
/// Progress events are sent at most this often (and at least this many bytes apart).
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

/// The downloads that can be cancelled: file saves and opens, and video fetches, by URL.
static RUNNING: Mutex<Option<HashMap<String, AbortHandle>>> = Mutex::new(None);

fn running() -> std::sync::MutexGuard<'static, Option<HashMap<String, AbortHandle>>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `task` (the download of `url`) so [`cancel`] can stop it. A second download of the same
/// URL replaces the first's entry (the model never starts two at once).
pub(super) fn spawn_tracked(url: &str, task: impl Future<Output = ()> + Send + 'static) {
    let key = url.to_owned();
    let handle = tokio::spawn(async move {
        task.await;
        untrack(&key);
    });
    running()
        .get_or_insert_with(HashMap::new)
        .insert(url.to_owned(), handle.abort_handle());
    if handle.is_finished() {
        untrack(url);
    }
}

fn untrack(url: &str) {
    if let Some(map) = running().as_mut() {
        map.remove(url);
    }
}

/// [`Command::CancelDownload`](zalor_model::Command::CancelDownload): stops the download of
/// `url` if it still runs (what it already wrote is removed by the task's guards as it is
/// dropped) and tells the model. Returns whether a download was stopped.
pub(super) fn cancel<T: Transport + 'static>(live: &Live<T>, url: String) -> bool {
    let stopped = stop(&url);
    live.emit(ClientEvent::FileCancelled { url });
    stopped
}

/// Aborts the tracked download of `url`. Returns whether there was one.
fn stop(url: &str) -> bool {
    let handle = running().as_mut().and_then(|m| m.remove(url));
    let found = handle.is_some();
    if let Some(handle) = handle {
        handle.abort();
    }
    found
}

/// Ends the writes of one sign-in: once [closed](Self::close), its downloads are dropped and its
/// background tasks write nothing more for the account.
#[derive(Clone, Default)]
pub(super) struct Fence(Arc<FenceState>);

#[derive(Default)]
struct FenceState {
    closed: watch::Sender<bool>,
    /// Read while writing; taken for writing to wait for the writes under way.
    writing: RwLock<()>,
    /// Set at sign-out: read while sending an event.
    signed_out: RwLock<bool>,
}

impl Fence {
    /// Runs `write` (which blocks), unless the fence is closed. `write` must not call this again:
    /// that deadlocks with [`Self::wait`].
    pub(super) fn write<R>(&self, write: impl FnOnce() -> R) -> Option<R> {
        let _writing = self
            .0
            .writing
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        (!*self.0.closed.borrow()).then(write)
    }

    /// Runs `send` (an event of this sign-in, which must not block), unless signed out: the
    /// model has forgotten the account, and would keep what comes late for the next one.
    pub(super) fn send(&self, send: impl FnOnce()) {
        let signed_out = self
            .0
            .signed_out
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if !*signed_out {
            send();
        }
    }

    /// Nothing is sent after this returns. Not for an expired session, whose chats stay.
    pub(super) fn mute(&self) {
        *self
            .0
            .signed_out
            .write()
            .unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// Runs `task` until it is done or the fence closes, which drops it. Returns whether it
    /// was done.
    pub(super) async fn run(&self, task: impl Future<Output = ()>) -> bool {
        let mut closed = self.0.closed.subscribe();
        tokio::select! {
            biased;
            _ = closed.wait_for(|closed| *closed) => false,
            () = task => true,
        }
    }

    /// No write starts after this. Does not block: see [`Self::wait`].
    pub(super) fn close(&self) {
        self.0.closed.send_replace(true);
    }

    /// Blocks until the writes under way at [`Self::close`] have finished: call before removing
    /// what they write.
    pub(super) fn wait(&self) {
        drop(
            self.0
                .writing
                .write()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// [`Fence::run`] for a download the UI asked for: one cut off is reported as cancelled.
pub(super) async fn fenced<T: Transport + 'static>(
    live: Arc<Live<T>>,
    url: String,
    task: impl Future<Output = ()>,
) {
    if !live.fence.run(task).await {
        live.emit(ClientEvent::FileCancelled { url });
    }
}

/// The URLs being downloaded into the index, so that a second path wanting one waits for it
/// instead of downloading it again. The index only has a file once it is written and recorded.
#[derive(Clone, Default)]
pub(super) struct InFlight(Arc<Mutex<HashMap<String, watch::Receiver<()>>>>);

/// The right to download one URL. Dropping it (done, failed or aborted) wakes the waiters.
pub(super) struct Claim {
    all: InFlight,
    url: String,
    _done: watch::Sender<()>,
}

impl InFlight {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, watch::Receiver<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until nobody is downloading `url`.
    pub(super) async fn wait(&self, url: &str) {
        let running = self.map().get(url).cloned();
        if let Some(mut done) = running {
            // Nothing is ever sent: this returns when the claim is dropped.
            let _ = done.changed().await;
        }
    }

    /// Waits for whoever is downloading `url`, then claims it: look in the index after this.
    pub(super) async fn claim(&self, url: &str) -> Claim {
        loop {
            self.wait(url).await;
            let mut map = self.map();
            if !map.contains_key(url) {
                let (tx, rx) = watch::channel(());
                map.insert(url.to_owned(), rx);
                return Claim {
                    all: self.clone(),
                    url: url.to_owned(),
                    _done: tx,
                };
            }
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.all.map().remove(&self.url);
    }
}

/// Removes its file when dropped, unless disarmed: a download aborted half way leaves nothing.
struct Partial(Option<PathBuf>);

impl Partial {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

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

/// `name` made safe as a file name: no path separators or control characters, not empty.
pub(super) fn safe_name(name: &str) -> String {
    zalor_model::storage::disk_name(name)
}

/// Whether the copy downloaded before may be opened or saved for a file now called `name`. The
/// same link can come again under another name, and only the name was checked before opening
/// ([`zalor_model::storage::FilePrefs::open_check`]): an `x.exe` must not open as `x.pdf`.
fn same_type(path: &Path, name: &str) -> bool {
    let kept = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    zalor_model::storage::extension_of(&kept) == zalor_model::storage::extension_of(name)
        || zalor_model::storage::FilePrefs::default().open_check(&kept)
            == zalor_model::storage::OpenCheck::Open
}

/// `name`, then `stem (n).ext` for `n` from 1.
fn candidates(name: &str) -> impl Iterator<Item = String> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let numbered = (1..10_000).map(move |n| format!("{stem} ({n}){ext}"));
    std::iter::once(name.to_owned()).chain(numbered)
}

/// Creates the first of [`candidates`] that is free in `dir`. Creating the file is what takes
/// the name, so two downloads finishing together never share one.
fn create_unique(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    for candidate in candidates(name) {
        let path = dir.join(candidate);
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            // Taken. Windows answers "access denied" for a folder in the way.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists || path.is_dir() => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A hidden file in `dir` to write a download into, removed when dropped.
fn temp_in(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(TEMP_PREFIX)
        .suffix(TEMP_SUFFIX)
        .rand_bytes(TEMP_RANDOM);
    // Like any new file (less the umask), not the owner-only default of a temporary one.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(dir)
}

const TEMP_PREFIX: &str = ".zalor-";
const TEMP_SUFFIX: &str = ".part";
/// The random middle of a [`temp_in`] name, as `tempfile` makes it.
const TEMP_RANDOM: usize = 6;
/// A temporary file older than this was left by a process that died: a write takes seconds.
const TEMP_STALE: Duration = Duration::from_hours(1);

/// Removes the temporary files a killed process left in the folders of kept downloads under
/// `root`. The user's own folders are not swept. Blocks.
pub(super) fn sweep_partial(root: &Path) {
    let Ok(accounts) = std::fs::read_dir(root.join("media")) else {
        return;
    };
    // Links are not followed: what they point at is not zalor's to clean.
    let is_folder = |path: &Path| path.symlink_metadata().is_ok_and(|m| m.is_dir());
    for account in accounts.flatten() {
        if !account.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let uid = account.file_name();
        let Some(dir) = uid
            .to_str()
            .and_then(|uid| download_index::downloads_dir(root, uid))
            .filter(|dir| is_folder(dir))
        else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let ours = name.to_str().is_some_and(|name| {
                name.strip_prefix(TEMP_PREFIX)
                    .and_then(|rest| rest.strip_suffix(TEMP_SUFFIX))
                    .is_some_and(|random| {
                        random.len() == TEMP_RANDOM
                            && random.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
            });
            // Of the entry itself: a link is not one of ours.
            let stale = file.metadata().is_ok_and(|meta| {
                meta.is_file()
                    && meta
                        .modified()
                        .ok()
                        .and_then(|at| at.elapsed().ok())
                        .is_some_and(|age| age >= TEMP_STALE)
            });
            if ours && stale {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// Writes `bytes` to a new file of `dir` called `name` or close to it ([`candidates`]) and
/// returns its path. Nothing is overwritten, and a failed write leaves no file. The bytes go to
/// a temporary file that takes the name once complete, so a killed process leaves no cut-off
/// file under it.
pub(super) fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let failed = |e: io::Error| format!("cannot write {}: {e}", dir.join(name).display());
    let mut temp = temp_in(dir).map_err(failed)?;
    temp.write_all(bytes).map_err(failed)?;
    for candidate in candidates(name) {
        let path = dir.join(candidate);
        temp = match temp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e)
                if e.error.kind() == io::ErrorKind::AlreadyExists
                    || path.symlink_metadata().is_ok() =>
            {
                e.file
            }
            // The file system cannot rename without overwriting.
            Err(e) => {
                drop(e);
                return write_in_place(dir, name, bytes);
            }
        };
    }
    Err(failed(io::ErrorKind::AlreadyExists.into()))
}

/// [`write_new`] straight into the file that takes the name.
fn write_in_place(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let (path, mut file) = create_unique(dir, name)
        .map_err(|e| format!("cannot write {}: {e}", dir.join(name).display()))?;
    let written = file.write_all(bytes);
    // Closed before it may be removed (Windows).
    drop(file);
    match written {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(format!("cannot write {}: {e}", path.display()))
        }
    }
}

pub(super) async fn fetch<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
) -> Result<Vec<u8>, String> {
    // An E2EE file (`?e2esession=<key>`) is fetched without its key and decrypted.
    let (target, key) = super::e2ee::media_target(url)?;
    let progress = reporter(live, 0, |done, total| ClientEvent::FileProgress {
        url: url.to_owned(),
        done,
        total,
    });
    let body = fetch_plain(live, &target, &progress).await?;
    super::e2ee::media_plain(key.as_ref(), body)
}

async fn fetch_plain<T: Transport + 'static>(
    live: &Live<T>,
    url: &str,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("bad URL: {e}"))?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(format!("unsupported scheme {}", parsed.scheme()));
    }
    let (status, body) = live
        .api
        .transport()
        .get_bytes_progress(parsed, TIMEOUT, MAX_FILE_BYTES as u64, progress)
        .await
        .map_err(|e| e.to_string())?;
    match status {
        200..=299 => Ok(body),
        404 | 410 => Err("the file is no longer on Zalo's server".to_owned()),
        s => Err(format!("HTTP {s}")),
    }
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
                (None, None) => return Err("nothing to save".to_owned()),
            };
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
        // A video already downloaded (auto-download) is copied, as closing the player deletes
        // its file. One still being downloaded is waited for.
        live.in_flight.wait(&url).await;
        if let Some(kept) = known_file(&live, &url).await
            && live.fence.write(|| std::fs::copy(&kept, &path).is_ok()) == Some(true)
        {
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
            log::debug!("video fetch failed: {reason}");
            ClientEvent::VideoFailed { url, reason }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cancelled download stops at its next await and its partial file goes with it.
    #[tokio::test]
    async fn cancel_aborts_a_tracked_download_and_removes_its_partial_file() {
        let dir = zalo_client::testing::TempDir::new("zalor-cancel");
        let path = dir.path().join("half.part");
        std::fs::write(&path, b"half").unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let guard = Partial(Some(path.clone()));
        let url = "https://f.test/cancel-me".to_owned();
        spawn_tracked(&url, async move {
            let _guard = guard;
            let _ = started_tx.send(());
            std::future::pending::<()>().await;
        });
        started_rx.await.unwrap();
        assert!(path.exists());
        assert!(stop(&url));
        for _ in 0..100 {
            if !path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!path.exists(), "the partial file is removed");
        assert!(!stop(&url), "nothing left to stop");
    }

    /// A finished download leaves the registry, and a kept file survives its guard.
    #[tokio::test]
    async fn a_finished_download_untracks_itself() {
        let dir = zalo_client::testing::TempDir::new("zalor-keep");
        let path = dir.path().join("whole.bin");
        std::fs::write(&path, b"x").unwrap();
        let guard = Partial(Some(path.clone()));
        let url = "https://f.test/finish".to_owned();
        let (tx, rx) = tokio::sync::oneshot::channel();
        spawn_tracked(&url, async move {
            guard.keep();
            let _ = tx.send(());
        });
        rx.await.unwrap();
        for _ in 0..100 {
            if !stop(&url) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!stop(&url));
        assert!(path.exists());
    }

    /// An aborted download frees its URL: the waiter takes it over.
    #[tokio::test]
    async fn an_aborted_claim_passes_to_the_waiter() {
        let all = InFlight::default();
        let held = all.claim("u").await;
        let owner = tokio::spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
        let other = all.claim("another").await;
        let waiter = tokio::spawn({
            let all = all.clone();
            async move { drop(all.claim("u").await) }
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        owner.abort();
        waiter.await.unwrap();
        drop(other);
        assert!(all.map().is_empty());
    }

    #[test]
    fn a_copy_is_not_opened_under_a_name_of_another_type() {
        let kept = Path::new("/d/invoice.exe");
        assert!(!same_type(kept, "invoice.pdf"));
        assert!(same_type(kept, "other.exe"));
        // A harmless copy may be reused whatever it is now called.
        assert!(same_type(Path::new("/d/a.jpg"), "photo"));
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("báo cáo.pdf"), "báo cáo.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(" .. "), "download");
        assert_eq!(safe_name("a\nb:c.txt"), "a_b_c.txt");
    }

    /// The longest name kept still fits the file system, numbered too.
    #[test]
    fn a_long_vietnamese_or_emoji_name_can_be_saved() {
        let dir = zalo_client::testing::TempDir::new("zalor-long-name");
        for name in ["ệ".repeat(300), "🙂".repeat(100)] {
            let name = safe_name(&format!("{name}.pdf"));
            for _ in 0..2 {
                let path = write_new(dir.path(), &name, b"x").unwrap();
                assert_eq!(path.extension().unwrap(), "pdf");
            }
        }
    }

    /// A name is taken as soon as it is chosen, before anything is written to it.
    #[test]
    fn a_name_is_reserved_when_chosen() {
        let dir = zalo_client::testing::TempDir::new("zalor-reserve");
        let (a, _a) = create_unique(dir.path(), "voice.m4a").unwrap();
        let (b, _b) = create_unique(dir.path(), "voice.m4a").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn downloads_of_one_name_finishing_together_keep_their_own_content() {
        let dir = zalo_client::testing::TempDir::new("zalor-same-name");
        let start = std::sync::Barrier::new(8);
        let paths: Vec<(u8, PathBuf)> = std::thread::scope(|s| {
            let writers: Vec<_> = (0..8u8)
                .map(|i| {
                    let (start, dir) = (&start, dir.path());
                    s.spawn(move || {
                        start.wait();
                        (i, write_new(dir, "voice.m4a", &[i; 64]).unwrap())
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        for (i, path) in paths {
            assert_eq!(std::fs::read(path).unwrap(), [i; 64]);
        }
    }

    #[test]
    fn paths_are_made_unique() {
        let dir = zalo_client::testing::TempDir::new("zalor-files");
        let write = |name: &str| write_new(dir.path(), name, b"x").unwrap();
        assert_eq!(write("a.jpg"), dir.path().join("a.jpg"));
        assert_eq!(write("a.jpg"), dir.path().join("a (1).jpg"));
        assert_eq!(write("a.jpg"), dir.path().join("a (2).jpg"));
        // A folder of that name is in the way too.
        std::fs::create_dir(dir.path().join("noext")).unwrap();
        assert_eq!(write("noext"), dir.path().join("noext (1)"));
    }

    /// The temporary file is gone, and the download is as readable as any other new file.
    #[test]
    fn a_written_file_is_the_only_one_and_has_the_usual_permissions() {
        let dir = zalo_client::testing::TempDir::new("zalor-written");
        let path = write_new(dir.path(), "a.pdf", b"x").unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let usual = dir.path().join("usual");
        std::fs::write(&usual, b"x").unwrap();
        let permissions = |p: &Path| std::fs::metadata(p).unwrap().permissions();
        assert_eq!(permissions(&path), permissions(&usual));
    }

    /// The way for file systems that cannot rename without overwriting.
    #[test]
    fn writing_in_place_overwrites_nothing() {
        let dir = zalo_client::testing::TempDir::new("zalor-in-place");
        let first = write_in_place(dir.path(), "a.pdf", b"1").unwrap();
        let second = write_in_place(dir.path(), "a.pdf", b"2").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(first).unwrap(), b"1");
    }

    #[test]
    fn nothing_is_left_where_a_file_cannot_be_written() {
        let dir = zalo_client::testing::TempDir::new("zalor-unwritable");
        let missing = dir.path().join("no-such-folder");
        assert!(write_new(&missing, "a.jpg", b"x").is_err());
        assert!(!missing.exists());
    }
}
