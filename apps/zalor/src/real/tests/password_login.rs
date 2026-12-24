//! Signing in with a phone number and password: the captcha, a wrong password (the server's
//! message and a new captcha), then the session and the chat list.

use zalor_model::password_login::SignIn;
use zalor_model::{PasswordCommand, Secret};

use zalo_client::http::TransportError;

use super::*;

fn request(token: &str, password: &str) -> SignIn {
    SignIn {
        phone: "0900000000".into(),
        iso: "VN".into(),
        password: Secret(password.into()),
        captcha: "abcd".into(),
        captcha_token: token.into(),
        answer: None,
    }
}

fn token(h: &Harness) -> String {
    let form = h.state.password_form().unwrap();
    form.captcha.as_ref().unwrap().1.clone()
}

#[test]
fn password_login_reaches_the_chat_list_after_a_wrong_password() {
    let device = device();
    let mut h = Harness::start(None, &device, |http| {
        let auth = |p: &str| format!("{AUTH}/api/login/{p}");
        http.route(&auth("getServerInfo"), |_| {
            Ok(reply(ok(&json!({"zpw_service_map_v3": service_map()}))))
        });
        http.route(&auth("reqqr"), |_| {
            Ok(reply(ok(
                &json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
                "base64_qr": "iVBORw0KGgo=", "qr_timeout": 120, "qr_retry": 3,
                "token_id": "zaloqr:v2_X"}),
            )))
        });
        // Never scanned.
        http.route(SCAN, |_| Err(TransportError::Timeout));
        let captchas = std::sync::atomic::AtomicUsize::new(0);
        http.route(&auth("getCaptcha"), move |_| {
            let n = captchas.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(reply(ok(
                &json!({"captcha_img": "iVBORw0KGgo=", "token": format!("t{n}")}),
            )))
        });
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        http.route(&auth("loginByPasswv2"), move |_| {
            let first = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
            Ok(reply(if first {
                json!({"error_code": 18017, "error_message": "Invalid phone number or password",
                       "data": null})
                .to_string()
            } else {
                ok(&json!({"uid": UID, "zpw_sek": "SEK"}))
            }))
        });
        http.route(&auth("getLoginInfo"), |_| {
            Ok(reply(ok(&json!({"uid": UID, "zpw_enk": ENK,
                "zpw_service_map_v3": service_map(), "zpw_ws": [WS]}))))
        });
        me_reply(http);
        chat_list_replies(http);
    });
    h.run_until("the QR code", |s, _| {
        matches!(s.session(), ModelSession::QrLogin(_))
    });
    for c in h.state.open_password_login() {
        h.send(c);
    }
    h.run_until("the captcha", |s, _| {
        s.password_form().is_some_and(|f| f.captcha.is_some())
    });
    let t = token(&h);
    let command = h
        .state
        .submit_password(PasswordCommand::SignIn(Box::new(request(&t, "wrong"))))
        .unwrap();
    h.send(command);
    h.run_until("a new captcha after the refusal", |s, _| {
        s.password_form()
            .is_some_and(|f| f.generation == 2 && !f.busy)
    });
    assert_eq!(
        h.state.password_form().unwrap().error.as_deref(),
        Some("Invalid phone number or password")
    );
    let t = token(&h);
    let command = h
        .state
        .submit_password(PasswordCommand::SignIn(Box::new(request(&t, "right"))))
        .unwrap();
    h.send(command);
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.state.password_form().is_none());
    let saved = h.store.lock().unwrap().clone().expect("session saved");
    assert_eq!(saved.uid, UID);
    assert!(saved.cookies.iter().any(|c| c.value == "SEK"));
}
