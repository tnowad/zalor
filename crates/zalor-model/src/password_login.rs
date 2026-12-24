//! Signing in with a phone number and password (PC's "Sign in with phone number"): the form's
//! state, what it asks of the client and what comes back.
//!
//! The captcha is a picture the user reads; the client only fetches and shows it.

use crate::{Command, State};

/// A password. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// [`Command::Password`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordCommand {
    /// Fetch a (new) captcha.
    Captcha,
    SignIn(Box<SignIn>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub phone: String,
    /// Country code of the number (`VN`).
    pub iso: String,
    pub password: Secret,
    /// The captcha's text and token; empty when answering a security question.
    pub captcha: String,
    pub captcha_token: String,
    /// The picked choices of a [`SecurityQuestion`], with that question.
    pub answer: Option<(Vec<String>, SecurityQuestion)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub title: String,
    pub value: String,
    /// A picture URL, or empty.
    pub thumb: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecurityQuestion {
    pub content: String,
    pub choices: Vec<Choice>,
    pub question_type: i64,
    /// How many choices to pick.
    pub answer_type: i64,
    /// Stands in for the captcha when answering.
    pub captcha_cert: String,
}

/// [`crate::ClientEvent::Password`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordEvent {
    Captcha { png: Vec<u8>, token: String },
    Question(SecurityQuestion),
    Failed { reason: String },
}

/// The open form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PasswordForm {
    /// The captcha picture (PNG) and its token.
    pub captcha: Option<(Vec<u8>, String)>,
    /// Bumped with every captcha, so the UI knows to redraw and clear what was typed.
    pub generation: u64,
    /// A sign-in is on its way.
    pub busy: bool,
    pub error: Option<String>,
    pub question: Option<SecurityQuestion>,
}

impl State {
    /// The phone-and-password form, when it is open.
    pub fn password_form(&self) -> Option<&PasswordForm> {
        self.password_form.as_ref()
    }

    /// Opens the form: the QR login stops and a captcha is fetched.
    pub fn open_password_login(&mut self) -> Vec<Command> {
        self.password_form = Some(PasswordForm::default());
        vec![
            Command::CancelQrLogin,
            Command::Password(PasswordCommand::Captcha),
        ]
    }

    /// Back to the QR code.
    pub fn close_password_login(&mut self) -> Command {
        self.password_form = None;
        self.start_qr_login()
    }

    /// A new captcha (the reload button).
    pub fn reload_captcha(&mut self) -> Option<Command> {
        let form = self.password_form.as_mut()?;
        form.captcha = None;
        Some(Command::Password(PasswordCommand::Captcha))
    }

    /// Sends the form, unless one attempt is already on its way.
    pub fn sign_in_with_password(&mut self, request: SignIn) -> Option<Command> {
        let form = self.password_form.as_mut().filter(|f| !f.busy)?;
        form.busy = true;
        form.error = None;
        Some(Command::Password(PasswordCommand::SignIn(Box::new(
            request,
        ))))
    }

    pub(crate) fn apply_password(&mut self, event: PasswordEvent) {
        let Some(form) = self.password_form.as_mut() else {
            return;
        };
        match event {
            PasswordEvent::Captcha { png, token } => {
                form.captcha = Some((png, token));
                form.generation += 1;
            }
            PasswordEvent::Question(q) => {
                form.busy = false;
                form.question = Some(q);
            }
            PasswordEvent::Failed { reason } => {
                form.busy = false;
                form.question = None;
                form.error = Some(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ClientEvent;

    fn request() -> SignIn {
        SignIn {
            phone: "0900000000".into(),
            iso: "VN".into(),
            password: Secret("hunter22".into()),
            captcha: "abcd".into(),
            captcha_token: "t".into(),
            answer: None,
        }
    }

    #[test]
    fn one_attempt_at_a_time_and_the_password_stays_out_of_debug() {
        let mut s = State::new();
        assert_eq!(s.sign_in_with_password(request()), None);
        assert_eq!(s.open_password_login().len(), 2);
        s.apply(ClientEvent::Password(PasswordEvent::Captcha {
            png: vec![1],
            token: "t".into(),
        }));
        let command = s.sign_in_with_password(request()).unwrap();
        assert!(!format!("{command:?}").contains("hunter22"));
        assert_eq!(s.sign_in_with_password(request()), None);
        s.apply(ClientEvent::Password(PasswordEvent::Failed {
            reason: "wrong".into(),
        }));
        assert!(s.sign_in_with_password(request()).is_some());
        assert_eq!(s.close_password_login(), Command::StartQrLogin);
        assert!(s.password_form().is_none());
    }
}
