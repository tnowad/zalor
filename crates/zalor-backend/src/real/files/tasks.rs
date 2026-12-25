//! The downloads under way: cancelling them, fencing them off at sign-out and not running two
//! of one URL.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::lock_order::{self, Rank};

/// The downloads that can be cancelled: file saves and opens, and video fetches, by URL.
pub(super) static RUNNING: Mutex<Option<HashMap<String, AbortHandle>>> = Mutex::new(None);

pub(super) fn running() -> std::sync::MutexGuard<'static, Option<HashMap<String, AbortHandle>>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `task` (the download of `url`) so [`cancel`] can stop it. A second download of the same
/// URL replaces the first's entry (the model never starts two at once).
pub(in crate::real) fn spawn_tracked(url: &str, task: impl Future<Output = ()> + Send + 'static) {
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

pub(super) fn untrack(url: &str) {
    if let Some(map) = running().as_mut() {
        map.remove(url);
    }
}

/// [`Command::CancelDownload`](zalor_model::Command::CancelDownload): stops the download of
/// `url` if it still runs (what it already wrote is removed by the task's guards as it is
/// dropped) and tells the model. Returns whether a download was stopped.
pub(in crate::real) fn cancel<T: Transport + 'static>(live: &Live<T>, url: String) -> bool {
    let stopped = stop(&url);
    live.emit(ClientEvent::FileCancelled { url });
    stopped
}

/// Aborts the tracked download of `url`. Returns whether there was one.
pub(super) fn stop(url: &str) -> bool {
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
pub(in crate::real) struct Fence(Arc<FenceState>);

#[derive(Default)]
pub(super) struct FenceState {
    closed: watch::Sender<bool>,
    /// Read while writing; taken for writing to wait for the writes under way.
    writing: RwLock<()>,
    /// The fence closed because the server ended the session.
    expired: std::sync::atomic::AtomicBool,
    /// Set at sign-out: read while sending an event.
    signed_out: RwLock<bool>,
    /// Set when another account signs in: nothing more is said or asked, but what is the
    /// earlier account's is still written.
    silenced: AtomicBool,
    /// The attachment copies under way.
    copies: watch::Sender<usize>,
}

/// An attachment copy under way ([`Fence::copying`]).
pub(in crate::real) struct Copying(Fence);

impl Drop for Copying {
    fn drop(&mut self) {
        self.0.0.copies.send_modify(|n| *n -= 1);
    }
}

impl Fence {
    /// Runs `write` (which blocks), unless the fence is closed. `write` must not call this again:
    /// that deadlocks with [`Self::wait`].
    pub(in crate::real) fn write<R>(&self, write: impl FnOnce() -> R) -> Option<R> {
        let _order = lock_order::enter(Rank::Writing);
        let _writing = self
            .0
            .writing
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        // Not held over `write`: [`Self::close`] would wait for it, and it must not block.
        let closed = *self.0.closed.borrow();
        (!closed).then(write)
    }

    /// Runs `write` (which blocks), unless signed out. Unlike [`Self::write`] it also runs for
    /// a sign-in that ended otherwise (the app closing, an expired session): what it writes
    /// then is still the account's, and [`Self::wait`] still waits for it.
    pub(in crate::real) fn write_unless_signed_out<R>(
        &self,
        write: impl FnOnce() -> R,
    ) -> Option<R> {
        let _order = lock_order::enter(Rank::Writing);
        let _writing = self
            .0
            .writing
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let signed_out = *self
            .0
            .signed_out
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        (!signed_out).then(write)
    }

    /// Whether [`Self::mute`] was called: for long writes to stop between two steps.
    pub(in crate::real) fn is_signed_out(&self) -> bool {
        *self
            .0
            .signed_out
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `send` (an event of this sign-in, which must not block), unless signed out: the
    /// model has forgotten the account, and would keep what comes late for the next one.
    pub(in crate::real) fn send(&self, send: impl FnOnce()) {
        let _order = lock_order::enter(Rank::SignedOut);
        let signed_out = self
            .0
            .signed_out
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if !*signed_out && !self.0.silenced.load(Ordering::SeqCst) {
            send();
        }
    }

    /// Nothing is sent after this returns. Not for an expired session, whose chats stay.
    pub(in crate::real) fn mute(&self) {
        let _order = lock_order::enter(Rank::SignedOut);
        *self
            .0
            .signed_out
            .write()
            .unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// [`Self::mute`] for an account that is not signed out but has given way to another:
    /// its writes go on, so that nothing of it is lost.
    pub(in crate::real) fn silence(&self) {
        let _order = lock_order::enter(Rank::SignedOut);
        // Held, so that no event is half way out when this returns.
        let _signed_out = self
            .0
            .signed_out
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        self.0.silenced.store(true, Ordering::SeqCst);
    }

    /// Whether nothing is asked of the server any more: signed out or silenced.
    pub(in crate::real) fn is_quiet(&self) -> bool {
        self.0.silenced.load(Ordering::SeqCst) || self.is_signed_out()
    }

    /// Notes an attachment copy until the guard is dropped. Copies are not under the write
    /// fence: logging in again does not wait for a large one. Sign-out does ([`Self::copied`])
    /// and stops it first ([`Self::mute`]).
    pub(in crate::real) fn copying(&self) -> Copying {
        self.0.copies.send_modify(|n| *n += 1);
        Copying(self.clone())
    }

    /// Returns when no copy is under way.
    pub(in crate::real) async fn copied(&self) {
        let mut copies = self.0.copies.subscribe();
        let _ = copies.wait_for(|n| *n == 0).await;
    }

    /// Runs `task` until it is done or the fence closes, which drops it. Returns whether it
    /// was done.
    pub(in crate::real) async fn run(&self, task: impl Future<Output = ()>) -> bool {
        let mut closed = self.0.closed.subscribe();
        tokio::select! {
            biased;
            _ = closed.wait_for(|closed| *closed) => false,
            () = task => true,
        }
    }

    /// The server ended the session: said before [`Self::close`].
    pub(in crate::real) fn expire(&self) {
        self.0
            .expired
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(in crate::real) fn is_expired(&self) -> bool {
        self.0.expired.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// No write starts after this. Does not block: see [`Self::wait`].
    pub(in crate::real) fn close(&self) {
        self.0.closed.send_replace(true);
    }

    /// Blocks until the writes under way at [`Self::close`] have finished: call before removing
    /// what they write.
    pub(in crate::real) fn wait(&self) {
        let _order = lock_order::enter(Rank::Writing);
        drop(
            self.0
                .writing
                .write()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// [`Fence::run`] for a download the UI asked for: one cut off is reported as cancelled.
pub(in crate::real) async fn fenced<T: Transport + 'static>(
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
pub(in crate::real) struct InFlight(Arc<Mutex<HashMap<String, watch::Receiver<()>>>>);

/// The right to download one URL. Dropping it (done, failed or aborted) wakes the waiters.
pub(in crate::real) struct Claim {
    all: InFlight,
    url: String,
    _done: watch::Sender<()>,
}

impl InFlight {
    pub(super) fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, watch::Receiver<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until nobody is downloading `url`.
    pub(in crate::real) async fn wait(&self, url: &str) {
        let running = self.map().get(url).cloned();
        if let Some(mut done) = running {
            // Nothing is ever sent: this returns when the claim is dropped.
            let _ = done.changed().await;
        }
    }

    /// Waits for whoever is downloading `url`, then claims it: look in the index after this.
    pub(in crate::real) async fn claim(&self, url: &str) -> Claim {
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
pub(super) struct Partial(pub(super) Option<PathBuf>);

impl Partial {
    pub(super) fn keep(mut self) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Logging in again waits for the writes, not for a copy; sign-out waits for both. A
    /// silenced sign-in still writes.
    #[tokio::test]
    async fn a_copy_under_way_holds_up_only_who_asks_for_it() {
        let fence = Fence::default();
        let copying = fence.copying();
        fence.close();
        fence.wait();
        fence.silence();
        assert!(fence.is_quiet() && !fence.is_signed_out());
        assert_eq!(fence.write_unless_signed_out(|| 1), Some(1));
        fence.send(|| panic!("said after being silenced"));
        let waiting = tokio::spawn({
            let fence = fence.clone();
            async move { fence.copied().await }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        drop(copying);
        waiting.await.unwrap();
    }
    use crate::real::files::media::{keep_missing, keep_picture};
    use crate::real::files::{media_cache::MediaCache, resp_cache::RespCache};

    /// What a download brings after the sign-in ended is not written: the picture cache, the
    /// "not found" list and a decrypted video.
    #[test]
    fn nothing_is_written_once_the_fence_is_closed() {
        let dir = zalo_client::testing::TempDir::new("zalor-fence");
        let cache = MediaCache::new(dir.path().join("media"));
        let missing = RespCache::open(Some(dir.path().join("404.json")));
        let video = dir.path().join("video.mp4");
        std::fs::write(&video, b"encrypted").unwrap();
        let open = Fence::default();
        let closed = Fence::default();
        closed.close();

        keep_picture(&closed, &cache, "late", b"picture");
        keep_missing(&closed, &missing, "https://f.test/late", 100);
        let plain = || {
            let mut f = temp_in(dir.path()).unwrap();
            std::io::Write::write_all(&mut f, b"plain").unwrap();
            f
        };
        assert_eq!(
            write_decrypted(&closed, &video, plain()),
            Err("signed out".to_owned())
        );
        assert_eq!(cache.get("late"), None);
        assert!(!missing.has("https://f.test/late", 100));
        assert!(!dir.path().join("404.json").exists());
        assert_eq!(std::fs::read(&video).unwrap(), b"encrypted");

        keep_picture(&open, &cache, "late", b"picture");
        keep_missing(&open, &missing, "https://f.test/late", 100);
        write_decrypted(&open, &video, plain()).unwrap();
        assert_eq!(cache.get("late"), Some(b"picture".to_vec()));
        assert!(missing.has("https://f.test/late", 100));
        assert_eq!(std::fs::read(&video).unwrap(), b"plain");
    }

    /// Closing does not wait for a write under way (it runs on the backend's loop); waiting
    /// does, so that sign-out removes files only after it has finished.
    #[test]
    fn waiting_lasts_until_the_write_under_way_has_finished() {
        let fence = Fence::default();
        let (started_tx, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let writing = {
            let fence = fence.clone();
            std::thread::spawn(move || {
                fence.write(|| {
                    started_tx.send(()).unwrap();
                    released.recv().unwrap();
                })
            })
        };
        started.recv().unwrap();
        let (closed_tx, closed) = std::sync::mpsc::channel();
        let (done_tx, done) = std::sync::mpsc::channel();
        let signing_out = {
            let fence = fence.clone();
            std::thread::spawn(move || {
                fence.close();
                closed_tx.send(()).unwrap();
                fence.wait();
                done_tx.send(()).unwrap();
            })
        };
        closed
            .recv_timeout(Duration::from_secs(10))
            .expect("closing does not wait for the write");
        assert!(done.recv_timeout(Duration::from_millis(50)).is_err());
        release.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(10)).unwrap();
        writing.join().unwrap();
        signing_out.join().unwrap();
    }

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
}
