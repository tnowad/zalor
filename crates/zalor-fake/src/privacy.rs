//! Privacy settings in the demo backend: defaults on load, every change succeeds.

use std::sync::Arc;

use zalor_model::{ClientEvent, PrivacyCommand, PrivacyEvent, PrivacyKey};

use crate::fake::Shared;

pub(super) fn command(shared: &Arc<Shared>, command: &PrivacyCommand) {
    let event = match *command {
        PrivacyCommand::Load => PrivacyEvent::Loaded(
            PrivacyKey::ALL
                .into_iter()
                .map(|key| {
                    let value = match key {
                        PrivacyKey::AcceptStrangerCall => 2,
                        _ => 1,
                    };
                    (key, value)
                })
                .collect(),
        ),
        PrivacyCommand::Set { key, value } => PrivacyEvent::Updated { key, value },
    };
    shared.emit(ClientEvent::Privacy(event));
}
