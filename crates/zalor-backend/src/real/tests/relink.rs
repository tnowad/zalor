//! Which account the QR code's trusted-device link may be for.
//!
//! The stored link here is damaged, so a login that tries to use it drops it from `trust.json`
//! (and one that does not leaves it): that shows whether the account was passed on.

use super::*;
use zalo_client::login::trust::{TrustRecord, TrustStore};

fn link_of(dir: &std::path::Path) {
    TrustStore::open(dir.join("trust.json"))
        .save(TrustRecord {
            master_id: "m1".into(),
            uid: UID.into(),
            companion_id: 1,
            linking_secret: "!!".into(),
            identity_public: String::new(),
            identity_private: String::new(),
            primary_identity: String::new(),
            link_id: 1,
            linking_timestamp: 1,
            device_list: String::new(),
            dormant: false,
        })
        .unwrap();
}

fn linked(dir: &std::path::Path) -> bool {
    TrustStore::open(dir.join("trust.json"))
        .latest_of(UID)
        .is_some()
}

/// A server that has device linking on, up to the first QR code.
fn linking_qr(http: &ScriptedTransport) {
    http.push_ok(
        &format!("{AUTH}/api/login/getServerInfo"),
        200,
        &ok(&json!({"zpw_service_map_v3": service_map(),
            "setttings": {"authentication": {"trusted_device":
                {"self_g": 1, "qr_format_trust_device": 1}}}})),
    );
    http.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &ok(
            &json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM, "qr_timeout": 120,
            "qr_retry": 3, "token_id": "zaloqr:v2_X"}),
        ),
    );
}

fn qr_shown(state: &State) -> bool {
    matches!(state.session(), ModelSession::QrLogin(q) if q.image.is_some())
}

#[test]
fn after_an_expired_session_the_account_is_expected_again() {
    let (mut h, _conn) = restored();
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    link_of(h.dir.path());
    linking_qr(&h.http);
    let command = h.state.log_in_again().expect("expired");
    h.send(command);
    h.run_until("the QR code", |s, _| qr_shown(s));
    assert!(!linked(h.dir.path()), "its link was taken up");
}

#[test]
fn after_a_sign_out_no_account_is_expected() {
    let (mut h, _conn) = restored();
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    link_of(h.dir.path());
    linking_qr(&h.http);
    let command = h.state.start_qr_login();
    h.send(command);
    h.run_until("the QR code", |s, _| qr_shown(s));
    assert!(linked(h.dir.path()), "left alone");
}

#[test]
fn a_start_without_a_session_expects_no_account() {
    let device = device();
    let mut h = Harness::start_with(None, &device, linking_qr, link_of);
    h.run_until("the QR code", |s, _| qr_shown(s));
    assert!(linked(h.dir.path()));
}
