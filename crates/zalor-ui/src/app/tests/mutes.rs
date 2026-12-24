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
