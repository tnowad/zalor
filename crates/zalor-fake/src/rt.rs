//! A tiny runtime shim, so the fake backend runs on both a tokio runtime (desktop) and the
//! browser's event loop (wasm).
//!
//! WebAssembly has no `std::thread` and no OS timer/executor: `std::thread::spawn` and
//! `std::time::SystemTime::now` panic at runtime on `wasm32-unknown-unknown`. Everything the
//! backend needs from a runtime — spawning a background task, sleeping, reading the wall clock —
//! goes through this module instead.

use std::future::Future;
use std::time::Duration;

/// A spawned task that can be cancelled.
pub struct Task {
    #[cfg(not(target_arch = "wasm32"))]
    handle: tokio::task::JoinHandle<()>,
    #[cfg(target_arch = "wasm32")]
    handle: futures_util::future::AbortHandle,
}

impl Task {
    /// Stop the task at its next suspension point.
    pub fn abort(&self) {
        self.handle.abort();
    }
}

/// Spawn a background task.
///
/// The future must be `Send` on the desktop because tokio's multi-threaded runtime needs it. On
/// wasm the executor is single-threaded (`wasm_bindgen_futures::spawn_local`), so the `Send`
/// bound is dropped there — the futures genuinely are not `Send` once they hold a
/// [`gloo_timers::future::TimeoutFuture`].
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn<F>(f: F) -> Task
where
    F: Future<Output = ()> + Send + 'static,
{
    Task {
        handle: tokio::spawn(f),
    }
}

#[cfg(target_arch = "wasm32")]
pub fn spawn<F>(f: F) -> Task
where
    F: Future<Output = ()> + 'static,
{
    let (handle, registration) = futures_util::future::AbortHandle::new_pair();
    let abortable = futures_util::future::Abortable::new(f, registration);
    wasm_bindgen_futures::spawn_local(async move {
        let _ = abortable.await;
    });
    Task { handle }
}

/// Sleep for `d`.
#[cfg(not(target_arch = "wasm32"))]
pub fn sleep(d: Duration) -> impl Future<Output = ()> + Send + 'static {
    tokio::time::sleep(d)
}

#[cfg(target_arch = "wasm32")]
pub fn sleep(d: Duration) -> impl Future<Output = ()> + 'static {
    let millis = u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
    gloo_timers::future::TimeoutFuture::new(millis)
}

/// Wall-clock time as milliseconds since the Unix epoch.
#[cfg(not(target_arch = "wasm32"))]
pub fn now_millis() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(target_arch = "wasm32")]
pub fn now_millis() -> i64 {
    js_sys::Date::now() as i64
}
