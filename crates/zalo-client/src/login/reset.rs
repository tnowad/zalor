//! "Password recovery" of the PC client's login page: `verifyPhone` (with a captcha) has the
//! code sent to the phone, `validateActiveCode` checks it and hands out a key and a token, and
//! `loginByResetPwd` sets the new password and signs in. At times a security question has to be
//! answered along with the new password.
//!
//! Built from the bundle and never seen on the wire (`unverified-api`).

use zalo_proto::SessionCipher;

use crate::codec::Params;
use crate::error::{Error, Result};
use crate::http::{Method, Transport};

use super::password::{Answer, PasswordLogin, SecurityQuestion};
use super::qr::LoginResult;

/// `REJECTED_OTP`: no new code was sent (PC goes on to the code page all the same).
const REJECTED_OTP: i64 = 18073;

/// What `validateActiveCode` handed out. `Debug` shows nothing of it.
pub(super) struct ResetTicket {
    cipher: SessionCipher,
    token: String,
}

impl<T: Transport> PasswordLogin<'_, T> {
    /// `verifyPhoneNumber`: has the activation code sent to `phone`.
    pub async fn send_reset_code(
        &mut self,
        phone: &str,
        iso: &str,
        captcha: &str,
        captcha_token: &str,
    ) -> Result<()> {
        self.prepare().await?;
        let info = self.client.info();
        let params = Params::new()
            .with("imei", info.imei.as_str())
            .with("phone_num", phone)
            .with("iso_code", iso)
            .with("active_type", 1)
            .with("computer_name", info.computer_name.as_str())
            .with("language", info.language.as_str())
            .with("context", 2)
            .with("cptch_token", captcha_token)
            .with("cptch_answer", captcha);
        let sent = self
            .flow
            .login_request(
                Method::Get,
                "/api/register/verifyPhone",
                "verifyphone",
                params,
                &[],
            )
            .await;
        match sent {
            Err(e) if e.api_code().is_some_and(|c| c.code() == REJECTED_OTP) => {}
            other => {
                other?;
            }
        }
        self.phone = (phone.to_owned(), iso.to_owned());
        self.ticket = None;
        Ok(())
    }

    /// `validateActiveCode` for a reset. Returns the security question to answer along with the
    /// new password, when there is one.
    pub async fn check_reset_code(
        &mut self,
        code: &str,
        time_zone: &str,
    ) -> Result<Option<SecurityQuestion>> {
        let info = self.client.info();
        let params = Params::new()
            .with("imei", info.imei.as_str())
            .with("computer_name", info.computer_name.as_str())
            .with("phone_num", self.phone.0.as_str())
            .with("iso_code", self.phone.1.as_str())
            .with("otp_code", code)
            .with("time_zone", time_zone)
            .with("reset_passw", 1)
            .with("active_type", 3)
            .with("language", info.language.as_str());
        let data = self
            .flow
            .login_request(
                Method::Get,
                "/api/register/validateActiveCode",
                "validateactivecode",
                params,
                &[],
            )
            .await?;
        let text = |k: &str| data[k].as_str().filter(|s| !s.is_empty());
        let (Some(enk), Some(token)) = (text("enk"), text("token")) else {
            return Err(Error::Login("validateActiveCode: no key or token".into()));
        };
        let cipher = SessionCipher::from_enk(enk)
            .map_err(|e| Error::Login(format!("validateActiveCode: bad key: {e}")))?;
        let question = if data["requireSEQ"].as_i64() == Some(1) {
            let q = SecurityQuestion::parse(&data["question"])
                .ok_or_else(|| Error::Login("validateActiveCode: unreadable question".into()))?;
            Some(q)
        } else {
            None
        };
        self.ticket = Some(ResetTicket {
            cipher,
            token: token.to_owned(),
        });
        Ok(question)
    }

    /// `loginByResetPassword`: sets `password` and signs in.
    pub async fn reset_password(
        &mut self,
        password: &str,
        time_zone: &str,
        answer: Option<&Answer>,
    ) -> Result<LoginResult> {
        let ticket = self
            .ticket
            .as_ref()
            .ok_or_else(|| Error::Login("check the activation code first".into()))?;
        let encrypted = ticket.cipher.encrypt(password.trim());
        let info = self.client.info();
        let mut params = Params::new()
            .with("phone_num", self.phone.0.as_str())
            .with("iso_code", self.phone.1.as_str())
            .with("passwd", encrypted.as_str())
            .with("re_passwd", encrypted.as_str())
            .with("imei", info.imei.as_str())
            .with("time_zone", time_zone)
            .with("language", info.language.as_str())
            .with("computer_name", info.computer_name.as_str())
            .with("resetpwd_token", ticket.token.as_str());
        if let Some(a) = answer {
            params = params
                .with("question_type", a.question_type)
                .with("answer_type", a.answer_type)
                .with("answers", a.values.join(","));
        }
        let data = self
            .flow
            .login_request(
                Method::Get,
                "/api/login/loginByResetPwd",
                "loginbyresetpwd",
                params,
                &[],
            )
            .await?;
        self.finish(data).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::password::tests::{client, codecs, reply, sent, server_info};
    use crate::login::password::PasswordLogin;
    use crate::login::qr::QrOptions;

    #[tokio::test]
    async fn code_then_new_password_then_session() {
        let c = client();
        server_info(&c);
        reply(&c, "api/register/verifyPhone", 18073, &json!({}));
        reply(
            &c,
            "api/register/validateActiveCode",
            0,
            &json!({"enk": "AAAAAAAAAAAAAAAAAAAAAA==", "token": "rt", "requireSEQ": 0}),
        );
        reply(
            &c,
            "api/login/loginByResetPwd",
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
        login
            .send_reset_code("0900000000", "VN", "abcd", "tok")
            .await
            .unwrap();
        assert!(
            login
                .check_reset_code("123456", "+07:00")
                .await
                .unwrap()
                .is_none()
        );
        let result = login
            .reset_password("new-secret", "+07:00", None)
            .await
            .unwrap();
        assert_eq!(result.session.uid, "1");
        let request = sent(&c, "api/login/loginByResetPwd");
        assert!(request.contains("rt") && !request.contains("new-secret"));
    }
}
