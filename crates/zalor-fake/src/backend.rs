//! The [`Backend`] trait: something that turns [`Command`]s into [`zalor_model::ClientEvent`]s.

use std::future::Future;

use tokio::sync::mpsc::UnboundedReceiver;
use zalor_model::Command;
use zalor_ui::EventSink;

/// Something that turns [`Command`]s into [`zalor_model::ClientEvent`]s: the real client
/// (`zalo-client`/`zalo-realtime`) or the scripted [`crate::FakeBackend`].
pub trait Backend: Send + 'static {
    /// Runs until [`Command::Shutdown`] arrives or the command channel closes.
    fn run(
        self,
        commands: UnboundedReceiver<Command>,
        events: EventSink,
    ) -> impl Future<Output = ()> + Send;
}
