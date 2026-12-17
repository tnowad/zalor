//! Disappearing messages in the demo backend: nothing has a time on load, every change succeeds
//! at once, and the account's own change is told back like the real client does.

use std::sync::Arc;

use zalor_model::{ClientEvent, Timestamp, TtlChange, UserId, VanishCommand, VanishEvent};

use crate::fake::Shared;

pub(super) fn command(shared: &Arc<Shared>, command: VanishCommand, me: &str) {
    match command {
        VanishCommand::Load => shared.emit(ClientEvent::Vanish(VanishEvent::Loaded(Vec::new()))),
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
