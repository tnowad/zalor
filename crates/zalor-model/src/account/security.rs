//! Account security: the login password and two-step verification (Zalo Android's "Account and
//! security"; the PC's requests). Nothing changes without the user confirming it in the dialog.

use crate::{Command, Secret, State};

/// [`Command::Security`].
#[derive(Clone, PartialEq, Eq)]
pub enum SecurityCommand {
    /// Whether there is a password, and whether two-step verification is on.
    Load,
    /// `old` is empty for an account without a password.
    ChangePassword { old: Secret, new: Secret },
    /// `otp`: the code the server sent, on the second step.
    SetTwoFactor { on: bool, otp: Option<Secret> },
}

zalo_redact::redacted_debug!(
    enum SecurityCommand {
        Load,
        ChangePassword,
        SetTwoFactor,
    }
);

/// What the client answers.
#[derive(Clone, PartialEq, Eq)]
pub enum SecurityEvent {
    /// `None`: the server did not say.
    Loaded {
        has_password: Option<bool>,
        two_factor: Option<bool>,
    },
    PasswordChanged,
    TwoFactorChanged {
        on: bool,
    },
    /// The server sent a code to the phone (again with `error` when the last one was wrong).
    CodeNeeded {
        on: bool,
        error: Option<String>,
    },
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum SecurityEvent {
        Loaded,
        PasswordChanged,
        TwoFactorChanged,
        CodeNeeded,
        Failed,
    }
);

/// How the last change went.
#[derive(Clone, PartialEq, Eq)]
pub enum SecurityOutcome {
    PasswordChanged,
    TwoFactorChanged,
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum SecurityOutcome {
        PasswordChanged,
        TwoFactorChanged,
        Failed,
    }
);

/// The state behind the card.
#[derive(Clone, Debug, Default)]
pub struct Security {
    pub has_password: Option<bool>,
    pub two_factor: Option<bool>,
    /// A change is on its way.
    pub busy: bool,
    /// A code is asked for, to turn two-step verification on (`true`) or off.
    pub code_for: Option<bool>,
    pub outcome: Option<SecurityOutcome>,
    requested: bool,
}

impl State {
    pub fn security(&self) -> &Security {
        &self.security
    }

    /// Asks for the current state, once per session.
    pub fn load_security(&mut self) -> Option<Command> {
        if self.security.requested || self.account().is_none() {
            return None;
        }
        self.security.requested = true;
        Some(Command::Security(SecurityCommand::Load))
    }

    /// A confirmed change. `None` while another is on its way.
    pub fn change_security(&mut self, command: SecurityCommand) -> Option<Command> {
        if self.security.busy || self.account().is_none() || command == SecurityCommand::Load {
            return None;
        }
        self.security.busy = true;
        self.security.outcome = None;
        Some(Command::Security(command))
    }

    /// The user gave up on entering the code, or closed the outcome.
    pub fn dismiss_security(&mut self) {
        self.security.code_for = None;
        self.security.outcome = None;
    }

    pub(crate) fn apply_security(&mut self, event: SecurityEvent) {
        let s = &mut self.security;
        match event {
            SecurityEvent::Loaded {
                has_password,
                two_factor,
            } => {
                s.has_password = has_password;
                s.two_factor = two_factor;
                return;
            }
            SecurityEvent::PasswordChanged => {
                s.has_password = Some(true);
                s.outcome = Some(SecurityOutcome::PasswordChanged);
            }
            SecurityEvent::TwoFactorChanged { on } => {
                s.two_factor = Some(on);
                s.code_for = None;
                s.outcome = Some(SecurityOutcome::TwoFactorChanged);
            }
            SecurityEvent::CodeNeeded { on, error } => {
                s.code_for = Some(on);
                s.outcome = error.map(SecurityOutcome::Failed);
            }
            SecurityEvent::Failed(reason) => s.outcome = Some(SecurityOutcome::Failed(reason)),
        }
        s.busy = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Account, ClientEvent, UserId};

    #[test]
    fn one_change_at_a_time_and_the_code_step() {
        let mut s = State::new();
        let on = SecurityCommand::SetTwoFactor {
            on: true,
            otp: None,
        };
        assert!(s.change_security(on.clone()).is_none(), "signed out");
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(s.load_security().is_some() && s.load_security().is_none());
        assert!(s.change_security(on.clone()).is_some());
        assert!(s.change_security(on.clone()).is_none(), "busy");
        s.apply(ClientEvent::Security(SecurityEvent::CodeNeeded {
            on: true,
            error: None,
        }));
        assert_eq!(
            (s.security().code_for, s.security().busy),
            (Some(true), false)
        );
        assert!(s.change_security(on).is_some());
        s.apply(ClientEvent::Security(SecurityEvent::TwoFactorChanged {
            on: true,
        }));
        assert_eq!(s.security().two_factor, Some(true));
        assert_eq!(s.security().code_for, None);
    }
}
