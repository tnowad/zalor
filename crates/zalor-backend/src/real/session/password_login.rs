//! The phone-and-password login task (`zalo_client::login::password`): one per open form, so
//! the captcha, the attempts and a security question share one cookie jar.

use std::sync::Arc;

use base64::Engine as _;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use zalo_client::login::password::{Answer, Credentials, PasswordLogin, PasswordOutcome};
use zalo_client::{
    ApiClient, CookieJar, Error, HostMap, LoginCodecs, ParamCodec, SignedPlainCodec,
};
use zalor_model::password_login::{Choice, SignIn};
use zalor_model::{ClientEvent, PasswordCommand, PasswordEvent, SecurityQuestion};

use super::{EventSink, LoggedIn, Platform, blocking, emit_to, signed_in};

pub(in crate::real) async fn flow<P: Platform>(
    platform: Arc<P>,
    events: EventSink,
    mut commands: UnboundedReceiver<PasswordCommand>,
    done: UnboundedSender<LoggedIn>,
) {
    let fail = |reason: String| {
        emit_to(
            &events,
            ClientEvent::Password(PasswordEvent::Failed { reason }),
        );
    };
    let p = platform.clone();
    let device = match blocking(move || p.login_device()).await {
        Ok(d) => d,
        Err(e) => {
            return fail(zalor_ui::i18n::tf("err.device_id", &[("e", &e.clone())]));
        }
    };
    let transport = match platform.transport(&device.user_agent, CookieJar::new()) {
        Ok(t) => t,
        Err(e) => {
            return fail(zalor_ui::i18n::tf("err.http_client", &[("e", &e.clone())]));
        }
    };
    let client = ApiClient::new(transport, device.client_info(), HostMap::new());
    let pre_login = ParamCodec::new(client.info());
    let codecs = LoginCodecs {
        pre_login: &pre_login,
        signed_plain: &SignedPlainCodec,
    };
    let mut login = PasswordLogin::new(&client, codecs, platform.qr_options(&device));
    while let Some(command) = commands.recv().await {
        match command {
            PasswordCommand::Captcha => captcha(&mut login, &events).await,
            PasswordCommand::SignIn(request) => {
                let (who, answer) = credentials(*request);
                match login.sign_in(&who, answer.as_ref()).await {
                    Ok(PasswordOutcome::LoggedIn(result)) => {
                        return signed_in(platform, &events, device, *result, &done).await;
                    }
                    Ok(PasswordOutcome::Question(q)) => emit_to(
                        &events,
                        ClientEvent::Password(PasswordEvent::Question(question(q))),
                    ),
                    Err(e) => {
                        fail(reason(&e));
                        // A captcha is good for one attempt.
                        captcha(&mut login, &events).await;
                    }
                }
            }
            PasswordCommand::SendCode {
                phone,
                iso,
                captcha: text,
                captcha_token,
            } => {
                match login
                    .send_reset_code(&phone, &iso, &text, &captcha_token)
                    .await
                {
                    Ok(()) => emit_to(&events, ClientEvent::Password(PasswordEvent::CodeSent)),
                    Err(e) => {
                        fail(reason(&e));
                        captcha(&mut login, &events).await;
                    }
                }
            }
            PasswordCommand::CheckCode { code } => {
                match login.check_reset_code(&code, &time_zone()).await {
                    Ok(q) => emit_to(
                        &events,
                        ClientEvent::Password(PasswordEvent::CodeAccepted(q.map(question))),
                    ),
                    Err(e) => fail(reason(&e)),
                }
            }
            PasswordCommand::NewPassword { password, answer } => {
                let answer = answer.map(picked);
                match login
                    .reset_password(&password.0, &time_zone(), answer.as_ref())
                    .await
                {
                    Ok(result) => {
                        return signed_in(platform, &events, device, result, &done).await;
                    }
                    Err(e) => fail(reason(&e)),
                }
            }
        }
    }
}

/// The server's own message, as PC shows it.
fn reason(e: &Error) -> String {
    match e {
        Error::Api { message, .. } if !message.is_empty() => message.clone(),
        other => zalor_ui::i18n::tf("err.sign_in", &[("e", &other.to_string())]),
    }
}

/// `+07:00`, the whole hours of this computer's offset (PC's `time_zone`).
fn time_zone() -> String {
    let hours = chrono::Local::now().offset().local_minus_utc() / 3600;
    format!("{}{:02}:00", if hours < 0 { '-' } else { '+' }, hours.abs())
}

async fn captcha<T: zalo_client::Transport>(login: &mut PasswordLogin<'_, T>, events: &EventSink) {
    let event = match login.captcha().await {
        Ok(c) => match base64::engine::general_purpose::STANDARD.decode(
            c.image_base64
                .rsplit_once(',')
                .map_or(c.image_base64.as_str(), |(_, b)| b),
        ) {
            Ok(png) => PasswordEvent::Captcha {
                png,
                token: c.token,
            },
            Err(e) => PasswordEvent::Failed {
                reason: zalor_ui::i18n::tf("err.captcha_picture", &[("e", &e.to_string())]),
            },
        },
        Err(e) => PasswordEvent::Failed {
            reason: zalor_ui::i18n::tf("err.captcha", &[("e", &e.to_string())]),
        },
    };
    emit_to(events, ClientEvent::Password(event));
}

fn credentials(request: SignIn) -> (Credentials, Option<Answer>) {
    let answer = request.answer.map(picked);
    let who = Credentials {
        phone: request.phone,
        iso: request.iso,
        password: request.password.0,
        captcha: request.captcha,
        captcha_token: request.captcha_token,
    };
    (who, answer)
}

fn picked((values, q): (Vec<String>, SecurityQuestion)) -> Answer {
    Answer {
        values,
        question_type: q.question_type,
        answer_type: q.answer_type,
        captcha_cert: q.captcha_cert,
    }
}

fn question(q: zalo_client::login::password::SecurityQuestion) -> SecurityQuestion {
    SecurityQuestion {
        content: q.content,
        choices: q
            .choices
            .into_iter()
            .map(|c| Choice {
                title: c.title,
                value: c.value,
                thumb: c.thumb,
            })
            .collect(),
        question_type: q.question_type,
        answer_type: q.answer_type,
        captcha_cert: q.captcha_cert,
    }
}
