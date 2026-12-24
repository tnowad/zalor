//! Expired sessions.

use super::*;

// --- an expired session --------------------------------------------------------------------

/// The calls of a QR login that ends signed in as `uid`, and of the chat list after it.
pub(super) fn qr_login_replies(http: &ScriptedTransport, uid: &str) {
    qr_confirm_replies(http, uid);
    http.push_ok(
        &url::<GetMe>(),
        200,
        &ok(&json!({"profile": {"userId": uid, "displayName": "Tôi"}})),
    );
    chat_list_replies(http);
}

/// The QR login itself, up to the stored session.
pub(super) fn qr_confirm_replies(http: &ScriptedTransport, uid: &str) {
    http.push_ok(
        &format!("{AUTH}/api/login/getServerInfo"),
        200,
        &ok(&json!({"zpw_service_map_v3": service_map()})),
    );
    http.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &ok(&json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
            "base64_qr": "iVBORw0KGgo=", "qr_timeout": 120, "qr_retry": 3,
            "token_id": "zaloqr:v2_X"})),
    );
    http.push_ok(
        SCAN,
        200,
        &ok(&json!({"display_name": "Lan", "avatar": ""})),
    );
    http.push_with_cookies(
        CFIRM,
        200,
        &ok(&json!({"uid": uid, "zpw_sek": "SEK2", "zpw_kt": "KT"})),
        &[],
    );
    http.push_ok(
        &format!("{AUTH}/api/login/getLoginInfo"),
        200,
        &ok(
            &json!({"uid": uid, "zpw_enk": ENK, "zpw_service_map_v3": service_map(),
            "zpw_ws": [WS]}),
        ),
    );
}

pub(super) fn session_expired_events(h: &Harness) -> usize {
    h.seen
        .iter()
        .filter(|e| matches!(e, ClientEvent::SessionExpired))
        .count()
}

/// A call answered with `error_code` 600 ends the session: the realtime client stops for good,
/// the chats stay on screen, the stored session stays until the user says "Log in", and then
/// the QR login runs; signing in as the same account keeps the chats.
#[test]
fn an_expired_session_waits_for_the_user_and_keeps_the_chats_for_the_same_account() {
    let (mut h, mut conn) = restored();
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert_eq!(h.state.terminated(), None, "not the takeover banner");
    assert!(h.state.account().is_some());
    assert_eq!(h.state.conversations().len(), 2, "the chats stay");
    assert!(
        h.store.lock().unwrap().is_some(),
        "the session stays until the user agrees"
    );
    // The socket was closed, and nothing reconnects.
    let closed = h.rt.block_on(async {
        tokio::time::timeout(WAIT, async {
            while let Some(f) = conn.next_frame().await {
                drop(f);
            }
        })
        .await
    });
    assert!(closed.is_ok(), "the realtime socket was left open");
    let mut server = std::mem::replace(&mut h.server, fake_connector().1);
    let again = h.rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(300), server.accept()).await
    });
    assert!(again.is_err(), "the client reconnected after expiry");
    h.server = server;
    assert_eq!(session_expired_events(&h), 1);

    // "Log in": the stored session goes, the QR login starts, the chats stay in the model (and
    // in what the cache saver writes).
    assert_eq!(h.cleared.load(std::sync::atomic::Ordering::SeqCst), 0);
    qr_login_replies(&h.http, UID);
    let command = h.state.log_in_again().expect("expired");
    assert_eq!(command, Command::LogInAgain);
    h.send(command);
    h.run_until(
        "the QR code",
        |s, _| matches!(s.session(), ModelSession::QrLogin(q) if q.image.is_some()),
    );
    assert_eq!(
        h.cleared.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the stored session was cleared"
    );
    assert_eq!(h.state.conversations().len(), 2);
    assert!(
        h.state.snapshot(10).is_some(),
        "the cache keeps being written"
    );

    // The same account signs in again: the cached chats are still there at once.
    h.run_until("signed in again", |s, _| s.account().is_some());
    assert_eq!(h.state.conversations().len(), 2);
    assert!(!h.state.session_expired());
    let saved = h.store.lock().unwrap().clone().expect("the new session");
    assert!(saved.cookies.iter().any(|c| c.value == "SEK2"));
    let _conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
}

/// Repeated rejected connections ask `me-v2`; its 600 ends the client for good.
#[test]
fn repeated_auth_rejections_with_a_dead_session_ask_for_a_new_login() {
    let (mut h, conn) = restored();
    h.http.push_ok(&url::<GetMe>(), 200, &api_error(600));
    for _ in 0..12 {
        h.server.refuse_next(401);
    }
    drop(conn);
    h.run_until("the expiry", |s, _| s.session_expired());
    assert_eq!(
        h.http.requests_to(&url::<GetMe>()).len(),
        2,
        "sign-in + check"
    );
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert_eq!(h.state.terminated(), None);
    assert_eq!(h.state.conversations().len(), 2);
    assert_eq!(session_expired_events(&h), 1);
}

/// The same rejections with a session that still works are a glitch: the check passes and the
/// client keeps retrying until it gets in.
#[test]
fn a_transient_auth_glitch_does_not_log_the_user_out() {
    let (mut h, conn) = restored();
    me_reply(&h.http);
    for _ in 0..3 {
        h.server.refuse_next(401);
    }
    drop(conn);
    let _conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert!(!h.state.session_expired());
    assert_eq!(
        h.http.requests_to(&url::<GetMe>()).len(),
        2,
        "sign-in + check"
    );
    assert_eq!(session_expired_events(&h), 0);
}

/// A stored session the server refuses at start-up asks for a login instead of falling back to
/// the QR screen silently.
#[test]
fn a_stored_session_that_expired_while_closed_asks_for_a_new_login() {
    let device = device();
    let mut h = Harness::start(Some(stored_session(&device)), &device, |http| {
        http.push_ok(&url::<GetMe>(), 200, &api_error(102));
    });
    h.run_until("the expiry", |s, _| s.session_expired());
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::QrReady { .. })),
        "no QR before the user agrees"
    );
    assert!(h.store.lock().unwrap().is_some());
}
