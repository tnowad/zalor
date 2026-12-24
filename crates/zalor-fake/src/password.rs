//! The fake phone-and-password login: a password containing "wrong" fails, one containing
//! "question" asks a security question first, anything else signs in.

use std::sync::Arc;

use zalor_model::password_login::Choice;
use zalor_model::{ClientEvent, PasswordCommand, PasswordEvent, SecurityQuestion};

use crate::fake::Shared;

/// A 1x1 grey PNG standing in for the captcha picture.
const CAPTCHA_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a, 0x7e, 0x9b,
    0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x68, 0x00, 0x00, 0x00,
    0x82, 0x00, 0x81, 0x77, 0xcd, 0x72, 0xb6, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

fn captcha(shared: &Shared) {
    shared.emit(ClientEvent::Password(PasswordEvent::Captcha {
        png: CAPTCHA_PNG.to_vec(),
        token: "demo".into(),
    }));
}

pub(crate) fn command(shared: &Arc<Shared>, command: PasswordCommand) {
    match command {
        PasswordCommand::Captcha => captcha(shared),
        PasswordCommand::SendCode { .. } => {
            shared.emit(ClientEvent::Password(PasswordEvent::CodeSent));
        }
        PasswordCommand::CheckCode { code } => {
            shared.emit(ClientEvent::Password(if code == "000000" {
                PasswordEvent::Failed {
                    reason: "Code invalid or expired.".into(),
                }
            } else {
                PasswordEvent::CodeAccepted(None)
            }));
        }
        PasswordCommand::NewPassword { .. } => {
            crate::rt::spawn(crate::fake::signed_in(shared.clone()));
        }
        PasswordCommand::SignIn(who) => {
            if who.password.0.contains("wrong") {
                shared.emit(ClientEvent::Password(PasswordEvent::Failed {
                    reason: "Invalid phone number or password.".into(),
                }));
                captcha(shared);
            } else if who.password.0.contains("question") && who.answer.is_none() {
                shared.emit(ClientEvent::Password(PasswordEvent::Question(
                    SecurityQuestion {
                        content: "Which of these is your friend?".into(),
                        choices: ["Lan", "Minh"]
                            .into_iter()
                            .map(|n| Choice {
                                title: n.into(),
                                value: n.into(),
                                thumb: String::new(),
                            })
                            .collect(),
                        question_type: 1,
                        answer_type: 1,
                        captcha_cert: "cert".into(),
                    },
                )));
            } else {
                crate::rt::spawn(crate::fake::signed_in(shared.clone()));
            }
        }
    }
}
