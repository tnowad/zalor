//! Phone number and password login of the PC client (`signInPasswordV2`): `getServerInfo`, a
//! picture captcha the user reads (`getCaptcha`), `loginByPasswv2`, at times a security
//! question (error 18036), then the same `getLoginInfo` as after a QR login.
//!
//! Built from the bundle and never seen on the wire (`unverified-api`). The captcha is only
//! shown to the user; nothing here reads or guesses it.

use serde_json::Value;
use zalo_proto::password::encrypt_password;

use crate::codec::{LoginCodecs, Params};
use crate::error::{Error, Result};
use crate::http::{ApiClient, Method, Transport};

use super::qr::{LoginResult, QrLogin, QrOptions};

/// `SECURITY_QUESTION_REQUIRED`.
const SECURITY_QUESTION: i64 = 18036;

/// A captcha to show the user.
#[derive(Clone, PartialEq, Eq)]
pub struct Captcha {
    /// Base64 PNG (`captcha_img`).
    pub image_base64: String,
    /// Sent back with the text the user typed.
    pub token: String,
}

zalo_redact::redacted_debug!(
    struct Captcha {}
);

/// One choice of a security question.
#[derive(Clone, PartialEq, Eq)]
pub struct Choice {
    pub title: String,
    pub value: String,
    pub thumb: String,
}

zalo_redact::redacted_debug!(
    struct Choice {}
);

/// "Which of these are your friends?" and the like: pick `answers` choices.
#[derive(Clone, PartialEq, Eq)]
pub struct SecurityQuestion {
    pub content: String,
    pub choices: Vec<Choice>,
    pub question_type: i64,
    /// How many choices to pick (PC shows it under the question).
    pub answer_type: i64,
    /// `cptch_cert`: stands in for the captcha when answering.
    pub captcha_cert: String,
}

zalo_redact::redacted_debug!(struct SecurityQuestion { question_type, answer_type });

impl SecurityQuestion {
    pub(super) fn parse(data: &Value) -> Option<Self> {
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
        let choices: Vec<Choice> = data["choices"]
            .as_array()?
            .iter()
            .map(|c| Choice {
                title: text(c, "title"),
                value: match &c["value"] {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                },
                thumb: text(c, "thumb"),
            })
            .collect();
        (!choices.is_empty()).then(|| Self {
            content: text(data, "content"),
            choices,
            question_type: data["questionType"].as_i64().unwrap_or(0),
            answer_type: data["answerType"].as_i64().unwrap_or(0),
            captcha_cert: text(data, "cptch_cert"),
        })
    }
}

/// The answer to a [`SecurityQuestion`].
#[derive(Clone, PartialEq, Eq)]
pub struct Answer {
    /// The picked choices' values.
    pub values: Vec<String>,
    pub question_type: i64,
    pub answer_type: i64,
    /// The question's [`SecurityQuestion::captcha_cert`].
    pub captcha_cert: String,
}

zalo_redact::redacted_debug!(struct Answer { question_type, answer_type });

/// What the user typed. `Debug` leaves the password out.
#[derive(Clone)]
pub struct Credentials {
    pub phone: String,
    /// Country code of the number, `VN`.
    pub iso: String,
    pub password: String,
    /// The captcha's text and token; empty when answering a security question.
    pub captcha: String,
    pub captcha_token: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

/// How a sign-in attempt ended, short of an error.
#[derive(Debug)]
pub enum PasswordOutcome {
    LoggedIn(Box<LoginResult>),
    /// Sign in again with an [`Answer`].
    Question(SecurityQuestion),
}

/// One password login: keeps the client's cookies across the captcha and the attempts.
pub struct PasswordLogin<'a, T> {
    pub(super) client: &'a ApiClient<T>,
    pub(super) flow: QrLogin<'a, T>,
    server_info: bool,
    /// The number and country a reset code was asked for.
    pub(super) phone: (String, String),
    /// Set once a reset code was accepted.
    pub(super) ticket: Option<super::reset::ResetTicket>,
}

impl<'a, T: Transport> PasswordLogin<'a, T> {
    pub fn new(client: &'a ApiClient<T>, codecs: LoginCodecs<'a>, opts: QrOptions) -> Self {
        Self {
            client,
            flow: QrLogin::new(client, codecs, opts),
            server_info: false,
            phone: Default::default(),
            ticket: None,
        }
    }

    pub(super) async fn prepare(&mut self) -> Result<()> {
        if !self.server_info {
            self.flow.server_info().await?;
            self.server_info = true;
        }
        Ok(())
    }

    /// `getLoginCaptcha`: a new captcha.
    pub async fn captcha(&mut self) -> Result<Captcha> {
        self.prepare().await?;
        let info = self.client.info();
        let params = Params::new()
            .with("client_time", unix_secs())
            .with("imei", info.imei.as_str())
            .with("computer_name", info.computer_name.as_str());
        let data = self
            .flow
            .login_request(
                Method::Get,
                "/api/login/getCaptcha",
                "getcaptcha",
                params,
                &[],
            )
            .await?;
        let text = |k: &str| data[k].as_str().filter(|s| !s.is_empty());
        match (text("captcha_img"), text("token")) {
            (Some(image), Some(token)) => Ok(Captcha {
                image_base64: image.to_owned(),
                token: token.to_owned(),
            }),
            _ => Err(Error::Login("getCaptcha: no picture or token".into())),
        }
    }

    /// `signInPasswordV2`, then the session.
    pub async fn sign_in(
        &mut self,
        who: &Credentials,
        answer: Option<&Answer>,
    ) -> Result<PasswordOutcome> {
        self.prepare().await?;
        let info = self.client.info();
        let mut salt = [0u8; 4];
        getrandom::getrandom(&mut salt).map_err(|e| Error::Login(format!("getrandom: {e}")))?;
        let salt = format!("{:08x}", u32::from_be_bytes(salt));
        let password = encrypt_password(&who.phone, &info.imei, &salt, &who.password);
        let mut params = Params::new()
            .with("phone_num", who.phone.as_str())
            .with("iso_country_code", who.iso.as_str())
            .with("password", password)
            .with("cptch_token", who.captcha_token.as_str())
            .with("cptch_answer", who.captcha.as_str())
            .with("make_answer", u8::from(answer.is_some()))
            .with("language", info.language.as_str())
            .with("logged_uids", "")
            .with("computer_name", info.computer_name.as_str())
            .with("imei", info.imei.as_str())
            .with("salt", salt);
        if let Some(a) = answer {
            if who.captcha.is_empty() && !a.captcha_cert.is_empty() {
                params = params.with("cptch_cert", a.captcha_cert.as_str());
            }
            params = params
                .with("question_type", a.question_type)
                .with("answer_type", a.answer_type)
                .with("answers", a.values.join(","));
        }
        let data = self
            .flow
            .login_request(
                Method::Post,
                "/api/login/loginByPasswv2",
                "loginbypasswv2",
                params,
                &[],
            )
            .await;
        let data = match data {
            Ok(data) => data,
            Err(Error::Api {
                code,
                message,
                data,
            }) if code.code() == SECURITY_QUESTION => {
                return match data.as_ref().and_then(SecurityQuestion::parse) {
                    Some(q) => Ok(PasswordOutcome::Question(q)),
                    None => Err(Error::Api {
                        code,
                        message,
                        data,
                    }),
                };
            }
            Err(e) => return Err(e),
        };
        let result = self.finish(data).await?;
        Ok(PasswordOutcome::LoggedIn(Box::new(result)))
    }

    /// The session of a sign-in answer: its cookie, then `getLoginInfo`.
    pub(super) async fn finish(&mut self, data: Value) -> Result<LoginResult> {
        let Some(sek) = data["zpw_sek"].as_str().filter(|s| !s.is_empty()) else {
            return Err(Error::Login("sign-in answer without zpw_sek".into()));
        };
        self.client.cookie_jar().set_session_cookie(sek);
        self.flow.finish_sign_in(data).await
    }
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;
    use crate::hosts::HostMap;
    use crate::http::ClientInfo;
    use crate::testing::{FakePlain, FakePreLogin, ScriptedTransport};

    const AUTH: &str = "https://wpa.zaloapp.com";

    pub(crate) fn client() -> ApiClient<ScriptedTransport> {
        let mut info = ClientInfo::new("imei-1", "box");
        info.zpw_type = 25;
        ApiClient::new(ScriptedTransport::new(), info, HostMap::new())
    }

    pub(crate) fn reply(c: &ApiClient<ScriptedTransport>, api: &str, code: i64, data: &Value) {
        // As PC reads it: only a success answer's `data` is encrypted.
        let data = if code == 0 {
            json!(format!("p:{data}"))
        } else {
            data.clone()
        };
        let body = json!({"error_code": code, "error_message": "m", "data": data});
        c.transport()
            .push_ok(&format!("{AUTH}/{api}"), 200, &body.to_string());
    }

    pub(crate) fn server_info(c: &ApiClient<ScriptedTransport>) {
        c.transport().push_ok(
            &format!("{AUTH}/api/login/getServerInfo"),
            200,
            &json!({"error_code": 0, "data": {}}).to_string(),
        );
    }

    pub(crate) fn codecs() -> LoginCodecs<'static> {
        LoginCodecs {
            pre_login: &FakePreLogin,
            signed_plain: &FakePlain,
        }
    }

    fn who() -> Credentials {
        Credentials {
            phone: "0900000000".into(),
            iso: "VN".into(),
            password: "secret".into(),
            captcha: "abcd".into(),
            captcha_token: "tok".into(),
        }
    }

    /// The plaintext params of the request to `api`, from its form body or query.
    pub(crate) fn sent(c: &ApiClient<ScriptedTransport>, api: &str) -> String {
        let requests = c.transport().requests_to(&format!("{AUTH}/{api}"));
        // The wire, field by field: `HttpRequest`'s own `Debug` hides it.
        let r = requests.last().expect("a request");
        format!("{} {:?} {:?}", r.url, r.headers, r.form)
    }

    #[tokio::test]
    async fn captcha_question_and_session() {
        let c = client();
        server_info(&c);
        reply(
            &c,
            "api/login/getCaptcha",
            0,
            &json!({"captcha_img": "aW1n", "token": "tok"}),
        );
        reply(
            &c,
            "api/login/loginByPasswv2",
            18036,
            &json!({"content": "Who?", "questionType": 1, "answerType": 2,
                    "choices": [{"title": "A", "value": 7, "thumb": ""}]}),
        );
        reply(
            &c,
            "api/login/loginByPasswv2",
            0,
            &json!({"uid": "1", "zpw_sek": "SEK"}),
        );
        reply(
            &c,
            "api/login/getLoginInfo",
            0,
            &json!({"uid": "1", "zpw_enk": "ENK"}),
        );
        let mut login = PasswordLogin::new(&c, codecs(), QrOptions::default());
        let captcha = login.captcha().await.unwrap();
        assert_eq!(captcha.token, "tok");
        let PasswordOutcome::Question(q) = login.sign_in(&who(), None).await.unwrap() else {
            panic!("expected the question");
        };
        assert_eq!((q.answer_type, q.choices[0].value.as_str()), (2, "7"));
        let first = sent(&c, "api/login/loginByPasswv2");
        assert!(!first.contains("secret"), "the password is encrypted");
        let answer = Answer {
            values: vec!["7".into(), "8".into()],
            question_type: q.question_type,
            answer_type: q.answer_type,
            captcha_cert: q.captcha_cert,
        };
        let outcome = login.sign_in(&who(), Some(&answer)).await.unwrap();
        let PasswordOutcome::LoggedIn(result) = outcome else {
            panic!("expected a session");
        };
        assert_eq!(result.session.uid, "1");
        assert_eq!(result.session.zpw_enk, "ENK");
        assert_eq!(
            c.transport()
                .requests_to(&format!("{AUTH}/api/login/getServerInfo"))
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn a_wrong_password_is_the_servers_error() {
        let c = client();
        server_info(&c);
        reply(&c, "api/login/loginByPasswv2", 18017, &json!({}));
        let mut login = PasswordLogin::new(&c, codecs(), QrOptions::default());
        let e = login.sign_in(&who(), None).await.unwrap_err();
        assert_eq!(e.api_code().map(crate::error::ApiCode::code), Some(18017));
    }
}
