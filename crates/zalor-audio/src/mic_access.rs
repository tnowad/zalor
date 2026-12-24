//! Whether the platform lets the app use the microphone. Android asks the user the first time;
//! the other platforms have nothing to ask and install no gate.

use std::sync::OnceLock;

use crate::record::RecordError;

/// What the platform says about the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicAccess {
    Granted,
    /// The user is being asked now.
    Asking,
    /// Refused, and the platform will not ask again.
    Denied,
}

/// Looks at the permission and asks for it when it can.
pub type MicGate = fn() -> MicAccess;

static GATE: OnceLock<MicGate> = OnceLock::new();

/// Installs the gate; call it once, at start-up.
pub fn set_mic_gate(gate: MicGate) {
    if GATE.set(gate).is_err() {
        log::warn!("the microphone gate was already set");
    }
}

/// Run before the microphone is opened.
pub(crate) fn check() -> Result<(), RecordError> {
    verdict(GATE.get().map_or(MicAccess::Granted, |gate| gate()))
}

fn verdict(access: MicAccess) -> Result<(), RecordError> {
    match access {
        MicAccess::Granted => Ok(()),
        MicAccess::Asking => Err(RecordError::AskingPermission),
        MicAccess::Denied => Err(RecordError::NoPermission),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_granted_microphone_is_opened() {
        assert_eq!(verdict(MicAccess::Granted), Ok(()));
        assert_eq!(
            verdict(MicAccess::Asking),
            Err(RecordError::AskingPermission)
        );
        assert_eq!(verdict(MicAccess::Denied), Err(RecordError::NoPermission));
    }
}
