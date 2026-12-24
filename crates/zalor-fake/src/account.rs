//! The fake account settings: privacy and account security.

use std::sync::Arc;

use zalor_model::{
    ClientEvent, PrivacyCommand, PrivacyEvent, PrivacyKey, SecurityCommand, SecurityEvent,
};

use crate::fake::Shared;

// The fake account security: a current password containing "wrong" fails; two-step verification asks for a code, and 000000 is the wrong one.

fn answer(command: SecurityCommand) -> SecurityEvent {
    match command {
        SecurityCommand::Load => SecurityEvent::Loaded {
            has_password: Some(true),
            two_factor: Some(false),
        },
        SecurityCommand::ChangePassword { old, .. } if old.0.contains("wrong") => {
            SecurityEvent::Failed("Wrong current password.".into())
        }
        SecurityCommand::ChangePassword { .. } => SecurityEvent::PasswordChanged,
        SecurityCommand::SetTwoFactor { on, otp: None } => {
            SecurityEvent::CodeNeeded { on, error: None }
        }
        SecurityCommand::SetTwoFactor { on, otp: Some(otp) } if otp.0 == "000000" => {
            SecurityEvent::CodeNeeded {
                on,
                error: Some("Wrong code.".into()),
            }
        }
        SecurityCommand::SetTwoFactor { on, .. } => SecurityEvent::TwoFactorChanged { on },
    }
}

pub(crate) fn security(shared: &Arc<Shared>, command: SecurityCommand) {
    shared.emit(ClientEvent::Security(answer(command)));
}

// Privacy settings in the demo backend: defaults on load, every change succeeds.

pub(crate) fn privacy(shared: &Arc<Shared>, command: &PrivacyCommand) {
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
