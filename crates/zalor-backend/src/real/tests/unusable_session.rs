//! A stored session that cannot be used deletes nothing: only the user's sign-out does.

use super::*;

/// The account's chat cache, with one conversation in it.
fn put_cache(dir: &std::path::Path) {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(zalor_model::Account {
        user_id: zalor_model::UserId::new(UID),
        display_name: "Lan".into(),
        phone: None,
        avatar_url: None,
    }));
    let snapshot = state.snapshot(1).unwrap();
    crate::cache::save(&crate::cache::path_for(dir, UID).unwrap(), &snapshot).unwrap();
}

/// What the app does with the cache around the backend's events: restores it before them, and
/// saves after them.
fn cache_survives(h: &Harness) {
    let sink = |_: Command| true;
    let model = zalor_ui::SharedModel::new(
        Box::new(Sink(sink)),
        &zalor_ui::ModelOptions {
            auto_start_login: false,
            ..zalor_ui::ModelOptions::default()
        },
    );
    let dir = h.dir.path();
    let restored = crate::cache::restore(&model, dir);
    assert_eq!(restored.as_deref(), Some(UID));
    for event in &h.seen {
        model.lock().state_mut().apply(event.clone());
    }
    crate::cache::CacheSaver::spawn(model, dir.to_owned(), restored)
        .unwrap()
        .finish();
    let path = crate::cache::path_for(dir, UID).unwrap();
    assert!(path.exists(), "the chat cache was deleted");
}

struct Sink(fn(Command) -> bool);

impl zalor_ui::CommandSink for Sink {
    fn send(&self, command: Command) -> bool {
        (self.0)(command)
    }
}

fn until_qr(h: &mut Harness) {
    h.run_until("the QR screen", |_, seen| {
        seen.iter().any(|e| {
            matches!(
                e,
                ClientEvent::QrReady { .. } | ClientEvent::LoginFailed { .. }
            )
        })
    });
}

/// The reason the sign-in screen is given.
fn says_why(h: &Harness) -> bool {
    h.seen
        .iter()
        .any(|e| matches!(e, ClientEvent::SessionUnavailable { reason: Some(r) } if !r.is_empty()))
}

fn assert_kept(h: &Harness) {
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. })),
        "a failure is not a sign-out"
    );
    assert!(h.state.account().is_none(), "the sign-in screen");
    cache_survives(h);
}

#[test]
fn a_session_that_cannot_be_read_deletes_nothing_and_says_why() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |_| {},
        |dir| {
            put_cache(dir);
            std::fs::write(dir.join(BROKEN_SESSION_FILE), "").unwrap();
        },
    );
    until_qr(&mut h);
    assert!(says_why(&h), "the reason is shown");
    assert!(h.store.lock().unwrap().is_some());
    assert_kept(&h);
}

#[test]
fn no_stored_session_deletes_nothing() {
    let mut h = Harness::start_with(None, &device(), |_| {}, put_cache);
    until_qr(&mut h);
    assert_kept(&h);
}

#[test]
fn a_rejected_session_deletes_nothing_and_says_why() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| http.push_ok(&url::<GetMe>(), 200, &api_error(-1)),
        put_cache,
    );
    until_qr(&mut h);
    assert!(says_why(&h), "the reason is shown");
    assert_kept(&h);
}

/// The sync key of another account may be behind a key store that does not answer.
#[test]
fn a_sync_key_that_cannot_be_opened_survives_a_sign_out() {
    let device = device();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |dir| std::fs::write(dir.join("sync2.json"), "zalor-sealed-1\nabc").unwrap(),
    );
    h.run_until("signed in", |s, _| s.account().is_some());
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    // The removal follows the event; the client's shutdown waits for it.
    h.send(Command::Shutdown);
    let client = h.client.take().unwrap();
    client.join(WAIT);
    assert!(h.dir.path().join("sync2.json").exists());
}
