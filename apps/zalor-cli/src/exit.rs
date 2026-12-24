//! How a failed command ends: the message on stderr and the exit code.
//!
//! An expired or revoked session is not an error to debug, it is the user's cue to run
//! `zalor login`. It gets its own message and exit code, so scripts can tell it from other
//! failures.

use std::process::ExitCode;

/// Exit code of a command that failed because the stored session is no longer valid.
/// (clap uses 2 for bad arguments; 1 is every other failure.)
pub const EXIT_SESSION_EXPIRED: u8 = 3;
/// Exit code of every other failure.
pub const EXIT_FAILURE: u8 = 1;

pub const EXIT_NOT_LOGGED_IN: u8 = 4;
pub const EXIT_NOT_FOUND: u8 = 5;
pub const EXIT_OFFLINE: u8 = 6;
pub const EXIT_HIDDEN: u8 = 7;
pub const EXIT_CANCELLED: u8 = 130;

/// A failure with its own exit code ([`crate::cli::EXIT_HELP`]).
#[derive(Debug)]
pub struct Failure {
    pub code: u8,
    pub message: String,
}

impl Failure {
    pub fn err(code: u8, message: impl Into<String>) -> anyhow::Error {
        Self {
            code,
            message: message.into(),
        }
        .into()
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// What is printed when the session expired.
pub const SESSION_EXPIRED_MESSAGE: &str = "Session expired — run `zalor login`";

/// The error a command returns when the server says the session is gone. Wrapping it in
/// context keeps it findable by [`is_session_expired`].
#[derive(Debug)]
pub struct SessionExpired;

impl std::fmt::Display for SessionExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(SESSION_EXPIRED_MESSAGE)
    }
}

impl std::error::Error for SessionExpired {}

/// Whether anything in `error`'s chain says the session expired.
pub fn is_session_expired(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.is::<SessionExpired>()
            || e.downcast_ref::<zalo_client::Error>()
                .is_some_and(zalo_client::Error::is_session_expired)
    })
}

/// The text for stderr and the exit code of a failed command.
pub fn describe(error: &anyhow::Error) -> (String, u8) {
    if is_session_expired(error) {
        (SESSION_EXPIRED_MESSAGE.to_owned(), EXIT_SESSION_EXPIRED)
    } else if let Some(f) = error.downcast_ref::<Failure>() {
        (f.message.clone(), f.code)
    } else {
        (format!("Error: {error:?}"), EXIT_FAILURE)
    }
}

/// Prints [`describe`]'s text and returns its code.
pub fn report(error: &anyhow::Error) -> ExitCode {
    let (text, code) = describe(error);
    eprintln!("{text}");
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use anyhow::Context as _;

    use super::*;

    #[test]
    fn expired_sessions_get_the_message_and_their_own_code() {
        let typed: anyhow::Error = zalo_client::Error::api(600, "kicked", None).into();
        let wrapped = Err::<(), _>(typed)
            .context("listing groups failed")
            .unwrap_err();
        for e in [wrapped, SessionExpired.into()] {
            assert_eq!(
                describe(&e),
                ("Session expired — run `zalor login`".to_owned(), 3)
            );
        }
    }

    #[test]
    fn other_errors_keep_their_text_and_code_one() {
        let e = anyhow::Error::new(zalo_client::Error::api(114, "nope", None)).context("failed");
        let (text, code) = describe(&e);
        assert_eq!(code, 1);
        assert!(text.starts_with("Error: failed"), "{text}");
        assert!(!is_session_expired(&anyhow::anyhow!("session expired")));
    }
}
