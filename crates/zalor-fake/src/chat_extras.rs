//! Per-chat extras in the demo backend: translation and disappearing messages.

use std::sync::Arc;

use zalor_model::translate::{TranslateCommand, TranslateEvent};
use zalor_model::{ClientEvent, Timestamp, TtlChange, UserId, VanishCommand, VanishEvent};

use crate::fake::Shared;

// "Translate" in the demo backend: answers with the text tagged by the target language.

pub(crate) fn translate(shared: &Arc<Shared>, command: &TranslateCommand) {
    shared.emit(ClientEvent::Translate(TranslateEvent {
        req: command.req,
        result: Ok(format!("[{}] {}", command.target.wire(), command.text)),
    }));
}

// Disappearing messages in the demo backend: nothing has a time on load, every change succeeds at once, and the account's own change is told back like the real client does.

pub(crate) fn vanish(shared: &Arc<Shared>, command: VanishCommand, me: &str) {
    match command {
        VanishCommand::Load => shared.emit(ClientEvent::Vanish(VanishEvent::Loaded(Vec::new()))),
        VanishCommand::LoadSharing => shared.emit(ClientEvent::Sharing(
            zalor_model::sharing::SharingEvent::Loaded(Vec::new()),
        )),
        VanishCommand::Set { conv, ttl_ms } => {
            shared.emit(ClientEvent::Vanish(VanishEvent::Changed(TtlChange {
                conv,
                ttl_ms,
                actor: UserId::new(me),
                ts: Timestamp(crate::rt::now_millis()),
                sub_act: 0,
                show_line: true,
            })));
        }
        VanishCommand::Purge { .. } => {}
    }
}
