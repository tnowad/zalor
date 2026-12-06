//! The client side of the app: a [`Backend`] running on a tokio runtime on its own thread.
//!
//! The UI thread stays the eframe/winit main thread and never blocks on the runtime
//! (docs/stage2-ui.md §4.2). Commands go UI and model → client over an unbounded tokio channel;
//! events go client → model thread through [`EventSink`] (`zalor_ui::ModelThread` applies them,
//! then wakes the UI).

use std::future::Future;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zalor_model::Command;
use zalor_ui::{CommandSink, EventSink};

/// Something that turns [`Command`]s into [`zalor_model::ClientEvent`]s:
/// [`crate::real::RealBackend`] (zalo-client) or [`crate::fake::FakeBackend`] (scripted).
pub trait Backend: Send + 'static {
    /// Runs until [`Command::Shutdown`] arrives or the command channel closes.
    fn run(
        self,
        commands: UnboundedReceiver<Command>,
        events: EventSink,
    ) -> impl Future<Output = ()> + Send;
}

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
        let deadline = Instant::now() + timeout;
        while !self.handle.is_finished() {
            if Instant::now() >= deadline {
                log::warn!("client thread did not stop within {timeout:?}; leaving it");
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.handle.join().is_ok()
    }
}
