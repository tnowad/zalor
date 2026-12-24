//! "Translate" on the real client (`zalor_model::translate`); unverified
//! ([`zalo_client::api::translate`]).

use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::translate::TranslateMessage;
use zalo_realtime::ThreadKind;
use zalor_model::ClientEvent;
use zalor_model::translate::{TranslateCommand, TranslateEvent};

use super::Live;
use super::map::parse_conv;

/// Runs one [`TranslateCommand`] in its own task.
pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: TranslateCommand,
) {
    tokio::spawn(run(live, command));
}

async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: TranslateCommand) {
    let result = match parse_conv(&command.conv) {
        None => Err(String::new()),
        Some((kind, id)) => {
            let call = TranslateMessage {
                req_id: command.req,
                thread_id: id.to_owned(),
                group: kind == ThreadKind::Group,
                source: command.source.wire().to_owned(),
                target: command.target.wire().to_owned(),
                text: command.text,
            };
            match live.api.call_api(&call, &live.codec).await {
                Ok(t) if !t.text.is_empty() => Ok(t.text),
                Ok(_) => Err(String::new()),
                Err(e) => {
                    log::warn!("cannot translate: {e}");
                    Err(e.to_string())
                }
            }
        }
    };
    live.emit(ClientEvent::Translate(TranslateEvent {
        req: command.req,
        result,
    }));
}
