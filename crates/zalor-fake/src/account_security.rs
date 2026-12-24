//! The fake account security: a current password containing "wrong" fails; two-step
//! verification asks for a code, and 000000 is the wrong one.

use std::sync::Arc;

use zalor_model::{ClientEvent, SecurityCommand, SecurityEvent};

use crate::fake::Shared;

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

pub(crate) fn command(shared: &Arc<Shared>, command: SecurityCommand) {
    shared.emit(ClientEvent::Security(answer(command)));
}
