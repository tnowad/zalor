//! The client side of the app: a [`Backend`] running on a tokio runtime on its own thread.
//!
//! The UI thread stays the eframe/winit main thread and never blocks on the runtime
//! (docs/architecture.md). Commands go UI and model → client over an unbounded tokio channel;
//! events go client → model thread through [`EventSink`] (`zalor_ui::ModelThread` applies them,
//! then wakes the UI).

use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{self, UnboundedSender};
use zalor_model::Command;
use zalor_ui::{CommandSink, EventSink};

pub use zalor_fake::Backend;

/// The UI's end of the command channel.
pub struct TokioCommandSink(UnboundedSender<Command>);

impl CommandSink for TokioCommandSink {
    fn send(&self, command: Command) -> bool {
        self.0.send(command).is_ok()
    }
}

/// The running client thread.
pub struct ClientThread {
    handle: JoinHandle<()>,
}

impl ClientThread {
    /// Starts a multi-thread tokio runtime on a new thread and runs `backend` on it.
    pub fn spawn<B: Backend>(
        backend: B,
        events: EventSink,
    ) -> std::io::Result<(Self, TokioCommandSink)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let handle = thread::Builder::new()
            .name("zalor-client".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("zalor-rt")
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        log::error!("cannot start the tokio runtime: {e}");
                        return;
                    }
                };
                runtime.block_on(backend.run(rx, events));
                runtime.shutdown_timeout(Duration::from_secs(2));
                log::debug!("client thread finished");
            })?;
        Ok((Self { handle }, TokioCommandSink(tx)))
    }

    /// Waits up to `timeout` for the client thread to finish. Returns whether it did.
    pub fn join(self, timeout: Duration) -> bool {
        let ended = wait_out(&self.handle, timeout, crate::real::taking_back);
        if !ended {
            log::warn!("client thread did not stop within {timeout:?}; leaving it");
            return false;
        }
        self.handle.join().is_ok()
    }
}

/// Waits for the thread of `handle`, then for what `writing` says is still being written by
/// threads of their own: what the user took back gets longer to reach the disk (past that, the
/// next start asks before it sends anything).
fn wait_out(
    handle: &thread::JoinHandle<()>,
    timeout: Duration,
    writing: impl Fn() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    let longest = deadline + Duration::from_secs(20);
    loop {
        // The thread first: once it has ended it starts no write, so none is missed after.
        let ended = handle.is_finished();
        let writing = writing();
        if ended && !writing {
            return true;
        }
        let now = Instant::now();
        if now >= longest || (now >= deadline && !writing) {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_finished_thread_is_not_left_while_a_take_back_is_being_written() {
        let handle = thread::spawn(|| {});
        while !handle.is_finished() {
            thread::yield_now();
        }
        let looks = Cell::new(0);
        let writing = || {
            looks.set(looks.get() + 1);
            looks.get() < 4
        };
        assert!(wait_out(&handle, Duration::ZERO, writing));
        assert_eq!(looks.get(), 4, "waited until the write ended");
    }

    /// A write begun, and the thread ended, just after the look at the writes: forced by doing
    /// both inside the first look.
    #[test]
    fn a_write_begun_as_the_thread_ends_is_waited_for() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let _ = wait.recv();
        });
        let looks = Cell::new(0);
        let writing = || {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                go.send(()).unwrap();
                while !handle.is_finished() {
                    thread::yield_now();
                }
                return false;
            }
            looks.get() < 4
        };
        assert!(wait_out(&handle, Duration::from_secs(10), writing));
        assert_eq!(looks.get(), 4);
    }
}
