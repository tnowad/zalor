//! "Translate" in the demo backend: answers with the text tagged by the target language.

use std::sync::Arc;

use zalor_model::ClientEvent;
use zalor_model::translate::{TranslateCommand, TranslateEvent};

use crate::fake::Shared;

pub(super) fn command(shared: &Arc<Shared>, command: &TranslateCommand) {
    shared.emit(ClientEvent::Translate(TranslateEvent {
        req: command.req,
        result: Ok(format!("[{}] {}", command.target.wire(), command.text)),
    }));
}
