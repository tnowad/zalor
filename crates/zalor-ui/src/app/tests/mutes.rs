//! Tests of the mute list sync and of notification requests.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

pub(super) fn set_commands(rig: &Rig) -> Vec<(String, Option<i64>)> {
    rig.commands
        .try_iter()
        .filter_map(|c| match c {
            Command::List(zalor_model::ListCommand::SetMute { conv, until_ms, .. }) => {
                Some((conv.as_str().to_owned(), until_ms))
            }
            _ => None,
        })
        .collect()
}

/// A signed-in app whose settings hold `local` mutes (`synced`: the server list was read).
pub(super) fn mute_rig(local: &[(&str, i64)], synced: bool) -> Rig {
    let mut rig = Rig::new();
    rig.signed_in();
    rig.pump();
    let mut mutes = crate::mute::MuteList::default();
    for (conv, until) in local {
        mutes.mute(conv, *until);
    }
    let model = rig.app.model().clone();
    rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
        account: Some("me".into()),
        mutes: Arc::new(mutes),
        mutes_synced: synced,
        ..AppPrefs::default()
    });
    rig.commands.try_iter().for_each(drop);
    rig
}

pub(super) fn server_mutes(rig: &Rig, entries: &[(&str, i64)]) {
    rig.events
        .send(ClientEvent::List(zalor_model::ListEvent::MutesLoaded(
            entries
                .iter()
                .map(|(conv, until)| zalor_model::MuteEntry {
                    conv: ConvId::new(*conv),
                    until_ms: *until,
                })
                .collect(),
        )));
    rig.pump();
}

/// The first server list joins the local mutes and pushes the ones it lacks, once.
#[test]
fn the_first_server_mute_list_merges_and_pushes_the_local_ones_once() {
    use crate::mute::FOREVER;
    let mut rig = mute_rig(&[("u:old", FOREVER), ("g:both", FOREVER)], false);
    server_mutes(&rig, &[("g:both", FOREVER), ("g:new", FOREVER)]);
    rig.app.sync();
    let mutes = &rig.app.app_prefs.mutes;
    let now = time_fmt::now().millis();
    for conv in ["u:old", "g:both", "g:new"] {
        assert!(mutes.is_muted(conv, now), "{conv}");
    }
    assert!(rig.app.app_prefs.mutes_synced);
    assert_eq!(set_commands(&rig), [("u:old".to_owned(), Some(FOREVER))]);
    // Nothing more on the next pass.
    rig.app.sync();
    assert!(set_commands(&rig).is_empty());
}

/// Later lists are the server's word: a mute another device took off goes here too.
#[test]
fn a_later_server_list_replaces_the_local_mutes() {
    use crate::mute::FOREVER;
    let mut rig = mute_rig(&[("u:old", FOREVER)], true);
    server_mutes(&rig, &[("g:new", FOREVER)]);
    rig.app.sync();
    let now = time_fmt::now().millis();
    assert!(!rig.app.app_prefs.mutes.is_muted("u:old", now));
    assert!(rig.app.app_prefs.mutes.is_muted("g:new", now));
    assert!(
        set_commands(&rig).is_empty(),
        "the server's list is not echoed back"
    );
    // Two conversations changed on another device.
    rig.events
        .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
            conv: ConvId::new("g:new"),
            until_ms: None,
        }));
    rig.events
        .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
            conv: ConvId::new("u:a"),
            until_ms: Some(now + 60_000),
        }));
    rig.pump();
    rig.app.sync();
    let mutes = &rig.app.app_prefs.mutes;
    assert!(!mutes.is_muted("g:new", now) && mutes.is_muted("u:a", now));
    assert!(set_commands(&rig).is_empty());
}

/// A mute or unmute the user makes (row menu, info panel, Settings) is written once.
#[test]
fn the_users_mutes_and_unmutes_are_written_to_the_server() {
    use crate::mute::FOREVER;
    let mut rig = mute_rig(&[], true);
    let now = time_fmt::now().millis();
    {
        let mutes = Arc::make_mut(&mut rig.app.app_prefs.mutes);
        mutes.mute("u:a", now + 3_600_000);
        mutes.mute("g:b", FOREVER);
        // One that has run out is not worth sending.
        mutes.mute("u:expired", now - 1);
    }
    rig.app.sync();
    let mut sent = set_commands(&rig);
    sent.sort();
    assert_eq!(
        sent,
        [
            ("g:b".to_owned(), Some(FOREVER)),
            ("u:a".to_owned(), Some(now + 3_600_000))
        ]
    );
    rig.app.sync();
    assert!(set_commands(&rig).is_empty(), "once");
    Arc::make_mut(&mut rig.app.app_prefs.mutes).unmute("u:a");
    rig.app.sync();
    assert_eq!(set_commands(&rig), [("u:a".to_owned(), None)]);
}

fn sign_in_as(rig: &mut Rig, uid: &str) {
    rig.events.send(ClientEvent::LoggedOut { reason: None });
    rig.events.send(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(uid),
        display_name: uid.into(),
        phone: None,
        avatar_url: None,
    }));
    rig.pump();
}

/// One account's mutes, quick contacts and consent are never another's, and none of its
/// mutes is written to the other's server settings.
#[test]
fn another_account_gets_none_of_the_mutes_and_none_are_sent_for_it() {
    use crate::mute::FOREVER;
    // Not yet synced: its first server list is what would push local mutes up.
    let mut rig = mute_rig(&[("u:mine", FOREVER)], false);
    Arc::make_mut(&mut rig.app.app_prefs.translate_allowed).insert("u:mine".into());
    Arc::make_mut(&mut rig.app.app_prefs.favorites).insert("u:mine".into());
    rig.app.sync();
    // The news of a mute the first account's server sent last, not yet applied.
    rig.events
        .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
            conv: ConvId::new("u:late"),
            until_ms: Some(FOREVER),
        }));
    rig.pump();
    sign_in_as(&mut rig, "other");
    rig.commands.try_iter().for_each(drop);
    rig.app.sync();
    let prefs = &rig.app.app_prefs;
    assert!(prefs.mutes.is_empty() && !prefs.mutes_synced);
    assert!(prefs.translate_allowed.is_empty() && prefs.favorites.is_empty());
    server_mutes(&rig, &[("g:theirs", FOREVER)]);
    rig.app.sync();
    assert!(
        set_commands(&rig).is_empty(),
        "nothing of the first account"
    );
    let prefs = &rig.app.app_prefs;
    assert_eq!(prefs.mutes.len(), 1);
    assert_eq!(prefs.accounts["me"].mutes.len(), 1);
    // Back to the first: everything is as it was, and still nothing to send.
    sign_in_as(&mut rig, "me");
    rig.commands.try_iter().for_each(drop);
    rig.app.sync();
    let prefs = &rig.app.app_prefs;
    assert!(prefs.mutes.is_muted("u:mine", 0) && !prefs.mutes.is_muted("g:theirs", 0));
    assert!(prefs.translate_allowed.contains("u:mine"));
    assert!(set_commands(&rig).is_empty());
}

fn account_prefs(mutes: &[&str]) -> crate::AccountPrefs {
    let mut prefs = crate::AccountPrefs::default();
    for conv in mutes {
        prefs.mutes.mute(conv, crate::mute::FOREVER);
    }
    prefs
}

/// A session that expired and is signed in again by somebody else: nothing of the first
/// account is sent, before, during or after.
#[test]
fn another_account_after_an_expired_session_is_sent_none_of_the_mutes() {
    let mut rig = mute_rig(&[("u:mine", crate::mute::FOREVER)], false);
    rig.app.sync();
    rig.events.send(ClientEvent::SessionExpired);
    rig.pump();
    rig.app.sync();
    assert!(rig.app.model().lock().state_mut().log_in_again().is_some());
    rig.app.sync();
    assert!(rig.app.app_prefs.mutes.is_empty(), "nobody is signed in");
    rig.events.send(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("other"),
        display_name: "Khác".into(),
        phone: None,
        avatar_url: None,
    }));
    rig.pump();
    rig.app.sync();
    server_mutes(&rig, &[("g:theirs", crate::mute::FOREVER)]);
    rig.app.sync();
    assert!(set_commands(&rig).is_empty());
    assert_eq!(rig.app.app_prefs.mutes.len(), 1);
    assert!(rig.app.app_prefs.accounts["me"].mutes.is_muted("u:mine", 0));
}

/// At start, before and after the cached account is known and until the server's list is
/// read, however late: only that account's own mutes are ever held, and nothing is sent
/// while offline.
#[test]
fn a_slow_or_offline_start_sends_nothing_of_another_account() {
    let mut rig = Rig::new();
    let accounts = [
        ("me".to_owned(), account_prefs(&["u:mine"])),
        ("other".to_owned(), account_prefs(&["u:theirs"])),
    ];
    let model = rig.app.model().clone();
    rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
        accounts: Arc::new(accounts.into()),
        ..AppPrefs::default()
    });
    for _ in 0..3 {
        rig.app.sync();
    }
    assert!(rig.app.app_prefs.mutes.is_empty() && set_commands(&rig).is_empty());
    rig.events.send(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("other"),
        display_name: "Khác".into(),
        phone: None,
        avatar_url: None,
    }));
    rig.pump();
    for _ in 0..3 {
        rig.app.sync();
    }
    assert!(rig.app.app_prefs.mutes.is_muted("u:theirs", 0));
    assert!(!rig.app.app_prefs.mutes.is_muted("u:mine", 0));
    assert!(set_commands(&rig).is_empty(), "no list from the server yet");
    server_mutes(&rig, &[]);
    rig.app.sync();
    let sent: Vec<String> = set_commands(&rig).into_iter().map(|c| c.0).collect();
    assert_eq!(sent, ["u:theirs"]);
}

/// A window signed in as "me" with one quick contact and one bank account of an earlier
/// version waiting for an owner.
fn ownerless_rig(dir: &std::path::Path) -> (Rig, Headless) {
    use crate::attach::store::PrefsStore;
    let file = dir.join("attachments.json");
    std::fs::write(
        &file,
        r#"{"bank_accounts":[{"bin":"970436","bank_name":"Vietcombank",
                "account_number":"0123456789","holder":"NGUYEN VAN A","is_default":true}]}"#,
    )
    .unwrap();
    PrefsStore::at(&file).migrate().unwrap();
    let mut unowned = crate::AccountPrefs::default();
    unowned.favorites.insert("u:c".into());
    let mut rig = Rig::new();
    let model = rig.app.model().clone();
    rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
        unowned: Some(Arc::new(unowned)),
        ..AppPrefs::default()
    });
    rig.app.attach = AttachUi::new(
        PrefsStore::at(&file),
        Box::new(crate::attach::capture::NoCapture),
    );
    rig.signed_in();
    let mut ui = Headless::new();
    for _ in 0..3 {
        ui.frame(&mut rig, Vec::new());
    }
    (rig, ui)
}

fn press_text(rig: &mut Rig, ui: &mut Headless, text: &str) {
    let shown = ui.painted(rig);
    let pos = *shown
        .get(text)
        .unwrap_or_else(|| panic!("{text}: {:?}", shown.keys()));
    ui.click(rig, pos);
    ui.frame(rig, Vec::new());
}

#[test]
fn data_without_an_owner_is_asked_about_once_and_taken_only_on_a_yes() {
    use crate::i18n::t;
    for yes in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut rig, mut ui) = ownerless_rig(dir.path());
        let shown = ui.painted(&mut rig);
        let joined: String = shown.keys().cloned().collect();
        assert!(joined.contains("\u{2022}\u{2022}6789"), "{joined}");
        assert!(!joined.contains("0123456789") && !joined.contains("NGUYEN"));
        assert!(rig.app.app_prefs.favorites.is_empty(), "not before a yes");
        let answer = if yes {
            t("ownerless.mine")
        } else {
            t("ownerless.not_mine")
        };
        press_text(&mut rig, &mut ui, answer);
        assert!(!ui.painted(&mut rig).contains_key(t("ownerless.not_mine")));
        assert_eq!(rig.app.app_prefs.favorites.contains("u:c"), yes);
        assert_eq!(rig.app.attach.unowned_banks().is_empty(), yes);
        let unowned = rig.app.app_prefs.unowned.clone().unwrap();
        assert_eq!(unowned.favorites.is_empty(), yes, "kept aside on a no");
        assert_eq!(rig.app.app_prefs.unowned_declined.is_empty(), yes);
        // The settings card still reaches it, and only a confirmed delete removes it.
        let found = rig.app.ownerless(false);
        assert_eq!(found.any(), !yes);
        if !yes {
            rig.app.delete_ownerless();
            assert!(!rig.app.ownerless(false).any());
            assert!(!dir.path().join("attachments/unowned-data.json").exists());
        }
    }
}

#[test]
fn closing_the_question_answers_nothing_and_another_account_is_asked_too() {
    use crate::i18n::t;
    let dir = tempfile::tempdir().unwrap();
    let (mut rig, mut ui) = ownerless_rig(dir.path());
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    ui.frame(&mut rig, vec![escape]);
    assert!(!ui.painted(&mut rig).contains_key(t("ownerless.mine")));
    assert!(rig.app.app_prefs.unowned_declined.is_empty());
    assert_eq!(rig.app.attach.unowned_banks().len(), 1);
    sign_in_as(&mut rig, "other");
    for _ in 0..3 {
        ui.frame(&mut rig, Vec::new());
    }
    press_text(&mut rig, &mut ui, t("ownerless.not_mine"));
    // Back to the first account: it has not said no.
    sign_in_as(&mut rig, "me");
    for _ in 0..3 {
        ui.frame(&mut rig, Vec::new());
    }
    assert!(ui.painted(&mut rig).contains_key(t("ownerless.mine")));
}

/// Text typed and not sent, and a search, stay with the account that typed them, also for
/// a conversation both accounts have.
#[test]
fn unsent_text_does_not_reach_the_next_account() {
    let mut rig = Rig::new();
    let mut ui = Headless::new();
    let conv = ConvId::new("u:both");
    let open = |rig: &mut Rig, ui: &mut Headless| {
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                ConvId::new("u:both"),
                ConversationKind::Direct {
                    peer: UserId::new("both"),
                },
                "Bạn chung",
            )]));
        rig.events.send(ClientEvent::DraftsLoaded(Vec::new()));
        rig.pump();
        rig.app
            .model()
            .lock()
            .state_mut()
            .open_conversation(&ConvId::new("u:both"));
        for _ in 0..3 {
            ui.frame(rig, Vec::new());
        }
    };
    rig.signed_in();
    open(&mut rig, &mut ui);
    rig.app.model().lock().state_mut().open_conversation(&conv);
    crate::composer::request_prefill(&ui.ctx, conv.clone(), "riêng của tôi".into());
    for _ in 0..3 {
        ui.frame(&mut rig, Vec::new());
    }
    let first = ui.painted(&mut rig);
    assert!(first.contains_key("riêng của tôi"), "{:?}", first.keys());

    sign_in_as(&mut rig, "other");
    ui.frame(&mut rig, Vec::new());
    open(&mut rig, &mut ui);
    let shown = ui.painted(&mut rig);
    assert!(shown.contains_key("Bạn chung"), "{:?}", shown.keys());
    assert!(!shown.contains_key("riêng của tôi"), "{:?}", shown.keys());
}

/// A friend request raises a desktop notice of its own kind.
#[test]
fn a_friend_request_makes_a_request_notice() {
    let rig = Rig::new();
    rig.signed_in();
    rig.pump();
    let request = zalor_model::FriendRequest {
        user: UserId::new("x"),
        name: "Châu".into(),
        avatar_url: None,
        message: "Chào bạn".into(),
        at: Some(Timestamp(5)),
        source: None,
    };
    let mut core = rig.app.model().lock();
    let notice = core
        .apply(ClientEvent::Contacts(
            zalor_model::ContactsEvent::RequestReceived(request),
        ))
        .map(|(n, _)| n)
        .expect("a notice");
    assert!(notice.request);
    assert_eq!(
        (notice.sender_name.as_str(), notice.preview.as_str()),
        ("Châu", "Chào bạn")
    );
    assert_eq!(notice.conv, ConvId::new("u:x"));
    assert_eq!(core.state().contacts().unseen_count(), 1);
}

/// A notification's Decline reaches the model only for the call that rings.
#[test]
fn call_notification_buttons() {
    let h = Headless::new();
    let (mut rig, shell, _seen) = with_desktop(Rig::new());
    rig.signed_in();
    rig.events.send(ClientEvent::CallIncoming {
        call_id: 9,
        conv: ConvId::new("u:lan"),
        peer: UserId::new("lan"),
        peer_name: "Lan".into(),
        video: false,
    });
    rig.pump();
    rig.commands.try_iter().for_each(drop);
    shell.send(ShellRequest::DeclineCall { call_id: 8 });
    rig.app.shell_logic(&h.ctx);
    assert_eq!(rig.commands.try_iter().count(), 0);
    shell.send(ShellRequest::AnswerCall { call_id: 9 });
    rig.app.shell_logic(&h.ctx);
    assert_eq!(
        rig.commands.try_iter().collect::<Vec<_>>(),
        [Command::AnswerCall]
    );
    assert!(rig.app.window_open());
}
