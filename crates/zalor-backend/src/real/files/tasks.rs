//! The downloads under way: cancelling them, fencing them off at sign-out and not running two
//! of one URL.

use super::*;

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
}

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
    /// Set at sign-out: read while sending an event.
    signed_out: RwLock<bool>,
}

impl Fence {
    /// Runs `write` (which blocks), unless the fence is closed. `write` must not call this again:
    /// that deadlocks with [`Self::wait`].
    pub(in crate::real) fn write<R>(&self, write: impl FnOnce() -> R) -> Option<R> {
        let _writing = self
            .0
            .writing
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        (!*self.0.closed.borrow()).then(write)
    }

    /// Runs `send` (an event of this sign-in, which must not block), unless signed out: the
    /// model has forgotten the account, and would keep what comes late for the next one.
    pub(in crate::real) fn send(&self, send: impl FnOnce()) {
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
    pub(in crate::real) fn mute(&self) {
        *self
            .0
            .signed_out
            .write()
            .unwrap_or_else(PoisonError::into_inner) = true;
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

    /// No write starts after this. Does not block: see [`Self::wait`].
    pub(in crate::real) fn close(&self) {
        self.0.closed.send_replace(true);
    }

    /// Blocks until the writes under way at [`Self::close`] have finished: call before removing
    /// what they write.
    pub(in crate::real) fn wait(&self) {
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
