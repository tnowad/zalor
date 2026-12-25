//! Several accounts: switching, adding and removing (`session::switch`).

use std::path::Path;

use zalor_model::{Account, AccountsCommand, Conversation, ConversationKind, RememberedAccount};

use zalo_client::api::unverified::SendText;

use super::expiry::{qr_confirm_replies, qr_login_replies};
use super::*;

const OTHER: &str = "222";

/// Parks a session of [`OTHER`], as "Add account" left it.
fn remember_other(h: &Harness) {
    let mut session = h.store.lock().unwrap().clone().expect("signed in");
    session.uid = OTHER.into();
    let label = Remembered {
        uid: OTHER.into(),
        name: "Hai".into(),
        avatar_url: None,
    };
    h.parked
        .lock()
        .unwrap()
        .insert(OTHER.into(), (session, label));
}

fn others(state: &State) -> Vec<&str> {
    state
        .other_accounts()
        .iter()
        .map(|a: &RememberedAccount| a.user_id.as_str())
        .collect()
}

fn me_is(http: &ScriptedTransport, uid: &str) {
    http.push_ok(
        &url::<GetMe>(),
        200,
        &ok(&json!({"profile": {"userId": uid, "displayName": "Hai"}})),
    );
}

fn signed_in_as(uid: &str) -> impl Fn(&State, &[ClientEvent]) -> bool + '_ {
    move |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == uid) && s.conversations().len() == 2
    }
}

fn exists(root: &Path, file: &str) -> bool {
    root.join(file).exists()
}

#[test]
fn switching_signs_in_the_other_account_and_keeps_the_first_ones_data() {
    let (mut h, mut conn) = restored();
    remember_other(&h);
    let draft = h.dir.path().join("drafts").join(format!("{UID}.json"));
    std::fs::create_dir_all(draft.parent().unwrap()).unwrap();
    std::fs::write(&draft, b"{}").unwrap();
    me_is(&h.http, OTHER);
    chat_list_replies(&h.http);

    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(
        OTHER,
    ))));
    h.run_until("the other account", signed_in_as(OTHER));
    h.run_until("the list of the rest", |s, _| others(s) == [UID]);
    assert_eq!(
        h.store.lock().unwrap().as_ref().map(|s| s.uid.clone()),
        Some(OTHER.into())
    );
    assert!(draft.exists(), "nothing of the first account is removed");
    assert_eq!(h.cleared.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    );
    // The old connection is closed, and a new one is made.
    let closed = h.rt.block_on(async {
        tokio::time::timeout(WAIT, async { while conn.next_frame().await.is_some() {} }).await
    });
    assert!(closed.is_ok(), "the first account's socket was left open");
}

#[test]
fn adding_keeps_the_account_and_a_new_login_leaves_both() {
    let (mut h, _conn) = restored();
    h.send(Command::Accounts(AccountsCommand::Add));
    h.run_until("the sign-in screen", |s, _| {
        s.account().is_none() && others(s) == [UID]
    });
    assert_eq!(h.state.conversations().len(), 0);
    assert!(
        h.store.lock().unwrap().is_some(),
        "still the stored session"
    );

    qr_login_replies(&h.http, OTHER);
    let command = h.state.start_qr_login();
    h.send(command);
    // Only the sign-in: what its chat list loads is the sign-in tests' matter.
    h.run_until("the new account", |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == OTHER)
    });
    h.run_until("the list", |s, _| others(s) == [UID]);
    assert!(h.parked.lock().unwrap().contains_key(UID));
}

#[test]
fn signing_out_one_account_leaves_the_others_listed() {
    let (mut h, _conn) = restored();
    remember_other(&h);
    h.send(Command::Logout);
    h.run_until("signed out with the other listed", |s, seen| {
        others(s) == [OTHER]
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    assert!(h.store.lock().unwrap().is_none());
    assert!(h.parked.lock().unwrap().contains_key(OTHER));
}

#[test]
fn removing_another_account_takes_its_files_and_only_them() {
    let (mut h, _conn) = restored();
    remember_other(&h);
    let root = h.dir.path().to_owned();
    for uid in [UID, OTHER] {
        let file = root.join("drafts").join(format!("{uid}.json"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"{}").unwrap();
    }
    h.send(Command::Accounts(AccountsCommand::Remove(UserId::new(
        OTHER,
    ))));
    h.run_until("gone from the list", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Accounts(a) if a.is_empty()))
    });
    assert!(!exists(&root, &format!("drafts/{OTHER}.json")));
    assert!(exists(&root, &format!("drafts/{UID}.json")));
    assert!(h.parked.lock().unwrap().is_empty());
    assert!(h.store.lock().unwrap().is_some());
}

/// Conversation ids repeat across accounts: what was asked before the model heard of the
/// switch must not reach the account that took over.
#[test]
fn a_send_asked_before_the_switch_is_not_sent_by_the_other_account() {
    let (mut h, _conn) = restored();
    remember_other(&h);
    let late = h
        .state
        .send_text(&u3(), "của tài khoản một", Timestamp(1_800_000_000_000))
        .expect("a send");
    h.http.route(&url::<SendText>(), |_| {
        Ok(reply(ok(&json!({"msgId": "901"}))))
    });
    me_is(&h.http, OTHER);
    chat_list_replies(&h.http);
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(
        OTHER,
    ))));
    h.send(late);
    h.run_until("the other account", signed_in_as(OTHER));
    // Its messages are queued and go once it is online.
    let _theirs = h.accept();
    h.run_until("online", |s, _| {
        s.connection() == zalor_model::ConnectionState::Online
    });
    // What the new account asks for is carried out, so the client has been past the late one.
    let own = h
        .state
        .send_text(&u3(), "của tài khoản hai", Timestamp(1_800_000_000_001))
        .expect("a send");
    h.send(own);
    h.run_until("its ack", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.iter().any(|m| m.server_id == Some(MsgId::new("901"))))
    });
    let sent = h.http.requests_to(&url::<SendText>());
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(params(&sent[0])["message"], "của tài khoản hai");
}

/// `zalor login --add` may make another account the stored one while the app runs.
#[test]
fn logging_out_leaves_a_login_another_process_stored() {
    let (mut h, _conn) = restored();
    let mut theirs = h.store.lock().unwrap().clone().expect("signed in");
    theirs.uid = OTHER.into();
    *h.store.lock().unwrap() = Some(theirs);
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    assert_eq!(
        h.store.lock().unwrap().as_ref().map(|s| s.uid.clone()),
        Some(OTHER.into())
    );
}

/// A QR login that finishes while another account is being switched to belongs to the screen
/// that goes away.
#[test]
fn a_login_finished_during_a_switch_does_not_take_over() {
    let (mut h, _conn) = restored();
    h.send(Command::Accounts(AccountsCommand::Add));
    h.run_until("the sign-in screen", |s, _| {
        s.account().is_none() && others(s) == [UID]
    });
    let confirm = h.http.hold(CFIRM);
    qr_confirm_replies(&h.http, "333");
    let command = h.state.start_qr_login();
    h.send(command);
    // The switch stands still while the login finishes behind it.
    let (at_gate, switch_on) = h.gates.remembered.hold();
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(UID))));
    at_gate.recv_timeout(WAIT).expect("the switch");
    let (saving, saved) = h.gates.save_session.hold();
    let _ = confirm.send(());
    saving.recv_timeout(WAIT).expect("the login");
    let _ = saved.send(());
    let deadline = Instant::now() + WAIT;
    while h
        .store
        .lock()
        .unwrap()
        .as_ref()
        .is_none_or(|s| s.uid != "333")
    {
        assert!(Instant::now() < deadline, "the login was not stored");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Only the profile is scripted: the chat list is not what is looked at here.
    me_is(&h.http, UID);
    let _ = switch_on.send(());
    h.run_until("the chosen account", |_, seen| {
        let after = seen
            .iter()
            .rev()
            .take_while(|e| !matches!(e, ClientEvent::AccountSwitched { .. }));
        after
            .into_iter()
            .any(|e| matches!(e, ClientEvent::LoggedIn(a) if a.user_id.as_str() == UID))
    });
    // Questions asked and answered afterwards, so the client has been past the login. The
    // switch reports the accounts twice itself.
    let reports = |seen: &[ClientEvent]| {
        seen.iter()
            .rev()
            .take_while(|e| !matches!(e, ClientEvent::AccountSwitched { .. }))
            .filter(|e| matches!(e, ClientEvent::Accounts(_)))
            .count()
    };
    h.run_until("the switch's reports", |_, seen| reports(seen) >= 2);
    for asked in 1..=3 {
        h.send(Command::Accounts(AccountsCommand::Remove(UserId::new(
            "999",
        ))));
        h.run_until("the answer", |_, seen| reports(seen) >= 2 + asked);
    }
    assert_eq!(h.state.account().map(|a| a.user_id.as_str()), Some(UID));
    // Signed in once at the start and once after the switch: never for the login.
    assert_eq!(h.http.requests_to(&url::<GetMe>()).len(), 2);
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::LoggedIn(a) if a.user_id.as_str() == "333"))
    );
}

/// The to-do setting is saved with the session when it arrives: not over the account that is
/// switched to meanwhile.
#[test]
fn a_setting_being_saved_does_not_land_over_the_next_account() {
    let device = device();
    let mut session = stored_session(&device);
    session.task_setting = None;
    let server_info = format!("{AUTH}/api/login/getServerInfo");
    let mut release = None;
    let mut h = Harness::start(Some(session), &device, |http| {
        release = Some(http.hold(&server_info));
        http.route(&server_info, |_| {
            Ok(reply(ok(&json!({
                "zpw_service_map_v3": service_map(),
                "setttings": {"features": {"task_setting": {"enable_feature": 1}}},
            }))))
        });
        me_reply(http);
        chat_list_replies(http);
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    remember_other(&h);
    let (saving, saved) = h.gates.save_session.hold();
    let _ = release.expect("held").send(());
    saving.recv_timeout(WAIT).expect("the save");
    me_is(&h.http, OTHER);
    chat_list_replies(&h.http);
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(
        OTHER,
    ))));
    // Nothing of the switch happens while the save is under way. (A switch that does not wait
    // is there at once; a slow machine can only make this pass when it should not.)
    let until = Instant::now() + Duration::from_millis(300);
    while let Ok(event) = h
        .events
        .recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        h.seen.push(event);
    }
    let waited = !h
        .seen
        .iter()
        .any(|e| matches!(e, ClientEvent::AccountSwitched { .. }));
    let _ = saved.send(());
    assert!(waited, "switched over a session being saved");
    h.run_until("the other account", signed_in_as(OTHER));
    assert_eq!(
        h.store.lock().unwrap().as_ref().map(|s| s.uid.clone()),
        Some(OTHER.into())
    );
}

/// The other account's cache is sealed and its key is only in the secret store: the key is had
/// before the switch, so that its chats show at once and the folder stays where it is.
#[test]
fn switching_to_an_account_with_a_sealed_cache_fetches_its_key_first() {
    use zalo_client::session::SecretBackend as _;

    let (mut h, _conn) = restored();
    remember_other(&h);
    let root = h.dir.path().to_owned();
    std::fs::write(root.join(KEYRING_FILE), b"").unwrap();
    zalo_client::at_rest::account::turn_sealing_on(&root);
    zalo_client::at_rest::account::open(&root, OTHER, Some(&h.keyring)).unwrap();
    let mut theirs = State::new();
    theirs.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(OTHER),
        display_name: "Hai".into(),
        phone: None,
        avatar_url: None,
    }));
    theirs.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("u:9"),
        ConversationKind::Direct {
            peer: UserId::new("9"),
        },
        "of the other",
    )]));
    let folder = crate::cache::path_for(&root, OTHER).unwrap();
    let snapshot = theirs.snapshot(zalor_model::CACHED_MESSAGES).unwrap();
    crate::cache::save(&folder, &snapshot).unwrap();
    let index = std::fs::read(folder.join("index")).unwrap();
    assert!(zalo_client::at_rest::is_sealed(&index));
    zalo_client::at_rest::set_key(&root, OTHER, None);

    me_is(&h.http, OTHER);
    chat_list_replies(&h.http);
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(
        OTHER,
    ))));
    h.run_until("the other account", |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == OTHER) && s.conversation(&g1()).is_some()
    });
    let cached = h.seen.iter().find_map(|e| match e {
        ClientEvent::AccountSwitched { cache, .. } => cache.as_ref(),
        _ => None,
    });
    let cached = cached.expect("its chats came with the switch");
    assert_eq!(cached.conversations.len(), 1);
    assert!(folder.is_dir());
    assert!(h.keyring.get(&format!("data:{OTHER}")).unwrap().is_some());
}

/// The next connection whose client is still there: those of sign-ins that were left unanswered
/// are passed over.
fn live_connection(h: &mut Harness) -> ServerConn {
    let server = &mut h.server;
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, async {
            loop {
                if let Some(conn) = server.connected().await {
                    break conn;
                }
            }
        })
        .await
        .expect("a live connection")
    })
}

/// What waits to be sent stays with its account: it does not hold up a switch, the other
/// account does not send it, and it goes once when the first one is back.
#[test]
fn a_waiting_message_stays_with_its_account_across_a_switch_and_back() {
    use super::outbox::{acks, offline, say, sent};

    let mut h = offline(|_| {}, acks);
    say(&mut h, &u3(), "của tài khoản một");
    h.run_until("queued", |s, _| s.outbox_queued() == 1);
    assert!(!h.state.sending(), "a waiting message holds nothing up");
    remember_other(&h);
    me_is(&h.http, OTHER);
    chat_list_replies(&h.http);
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(
        OTHER,
    ))));
    h.run_until("the other account", signed_in_as(OTHER));
    let _theirs = live_connection(&mut h);
    h.run_until("online", |s, _| {
        s.connection() == zalor_model::ConnectionState::Online
    });
    assert_eq!(h.state.outbox().len(), 0);
    assert!(sent(&h).is_empty());

    me_is(&h.http, UID);
    chat_list_replies(&h.http);
    h.send(Command::Accounts(AccountsCommand::Switch(UserId::new(UID))));
    h.run_until("back", |s, _| {
        s.account().is_some_and(|a| a.user_id.as_str() == UID) && s.outbox().len() == 1
    });
    let _mine = live_connection(&mut h);
    h.run_until("sent", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["của tài khoản một"]);
}
