//! The login password and two-step verification on the real client
//! (`zalor_model::account_security`). Unverified (`zalo_client::api::account_security`).

use std::sync::Arc;

use zalo_client::api::account_security::{
    OTP_INVALID, OTP_REQUIRED, SetTwoFactor, change_password_request, has_password,
    has_password_request,
};
use zalo_client::api::privacy::GetPrivacySettings;
use zalo_client::{Error, Transport};
use zalor_model::{ClientEvent, SecurityCommand, SecurityEvent};

use super::Live;

/// Runs one [`SecurityCommand`] in its own task.
pub(in crate::real) fn command<T: Transport + 'static>(
    live: Arc<Live<T>>,
    command: SecurityCommand,
) {
    tokio::spawn(async move {
        let event = run(&live, command).await;
        live.emit(ClientEvent::Security(event));
    });
}

/// What a failed two-step change asks for next.
fn two_factor_error(e: &Error, on: bool, had_code: bool) -> SecurityEvent {
    match e.api_code().map(zalo_client::ApiCode::code) {
        Some(c) if c == OTP_REQUIRED && !had_code => SecurityEvent::CodeNeeded { on, error: None },
        Some(c) if c == OTP_INVALID || c == OTP_REQUIRED => SecurityEvent::CodeNeeded {
            on,
            error: Some(zalor_ui::i18n::tf(
                "err.code_rejected",
                &[("e", &e.to_string())],
            )),
        },
        _ => SecurityEvent::Failed(zalor_ui::i18n::tf("err.two_step", &[("e", &e.to_string())])),
    }
}

/// The `setting_2FA_status` of `setting/me` (PC: any non-zero value is on).
fn two_factor_status(data: &serde_json::Map<String, serde_json::Value>) -> bool {
    match data.get("setting_2FA_status") {
        Some(serde_json::Value::Number(n)) => n.as_i64() != Some(0),
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => !matches!(s.as_str(), "" | "0"),
        _ => false,
    }
}

async fn run<T: Transport + 'static>(live: &Live<T>, command: SecurityCommand) -> SecurityEvent {
    match command {
        SecurityCommand::Load => {
            let request = has_password_request(live.api.info());
            let has_password = match live.api.call(&request, &live.codec).await {
                Ok(data) => has_password(&data),
                Err(e) => {
                    log::warn!("cannot ask whether there is a password: {e}");
                    None
                }
            };
            let two_factor = match live.api.call_api(&GetPrivacySettings, &live.codec).await {
                Ok(data) => Some(two_factor_status(&data)),
                Err(e) => {
                    log::warn!("cannot read the two-step setting: {e}");
                    None
                }
            };
            SecurityEvent::Loaded {
                has_password,
                two_factor,
            }
        }
        SecurityCommand::ChangePassword { old, new } => {
            let request =
                match change_password_request(live.api.info(), &live.codec, &old.0, &new.0) {
                    Ok(r) => r,
                    Err(e) => {
                        return SecurityEvent::Failed(zalor_ui::i18n::tf(
                            "err.encrypt",
                            &[("e", &e.to_string())],
                        ));
                    }
                };
            match live.api.call(&request, &live.codec).await {
                Ok(_) => SecurityEvent::PasswordChanged,
                Err(e) => {
                    log::warn!("cannot change the password: {e}");
                    SecurityEvent::Failed(zalor_ui::i18n::tf(
                        "err.password",
                        &[("e", &e.to_string())],
                    ))
                }
            }
        }
        SecurityCommand::SetTwoFactor { on, otp } => {
            let call = SetTwoFactor {
                on,
                otp: otp.map(|o| o.0),
            };
            match live.api.call_api_raw(&call, &live.codec).await {
                Ok(_) => SecurityEvent::TwoFactorChanged { on },
                Err(e) => {
                    log::warn!("two-step verification: {e}");
                    two_factor_error(&e, on, call.otp.is_some())
                }
            }
        }
    }
}
