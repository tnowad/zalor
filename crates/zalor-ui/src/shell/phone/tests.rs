use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, ListEvent, UserId};

use super::*;

pub(super) fn signed_in() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

pub(super) fn chat(id: &str, direct: bool) -> Conversation {
    let kind = if direct {
        ConversationKind::Direct {
            peer: UserId::new(id),
        }
    } else {
        ConversationKind::Group { member_count: 3 }
    };
    Conversation::new(ConvId::new(id), kind, id.to_owned())
}

#[test]
fn shortcuts_lose_their_names_under_a_passcode_hidden_chats_and_signing_out() {
    assert_eq!(unnamed(&State::new(), false), None, "not restored yet");
    let mut state = signed_in();
    assert_eq!(unnamed(&state, true), Some(Unname::All));
    assert_eq!(unnamed(&state, false), None, "hidden chats not known");
    state.apply(ClientEvent::ConversationsDiscovered(vec![chat(
        "u:3", true,
    )]));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "u:3",
    )])));
    assert_eq!(
        unnamed(&state, false),
        Some(Unname::Chats(BTreeSet::from(["u:3".to_owned()])))
    );
    state.apply(ClientEvent::LoggedOut { reason: None });
    state.start_qr_login();
    assert_eq!(unnamed(&state, false), Some(Unname::All));
}

#[test]
fn a_phone_contact_is_one_line_of_text() {
    assert_eq!(contact_line("Lan\n", "0900 000 000"), "Lan: 0900 000 000");
    assert_eq!(contact_line("", "0900"), "0900");
    assert_eq!(contact_line("0900", "0900"), "0900");
}

/// The bridge is kept for the life of the process, which outlives activities: what it holds is
/// the application's context. A kept `AndroidApp` would hold a destroyed activity.
#[test]
fn the_android_bridge_keeps_nothing_of_an_activity() {
    let source = include_str!("../../platform/android_phone.rs");
    let (before, bridge) = source
        .split_once("struct Android {")
        .expect("the bridge is there");
    let (fields, methods) = bridge.split_once('}').expect("its fields end");
    assert!(!fields.contains("AndroidApp"), "no activity is kept");
    // The activity is read once, to get the application's context from it.
    assert_eq!(before.matches("activity_as_ptr").count(), 0);
    assert_eq!(methods.matches("activity_as_ptr").count(), 1);
    assert!(methods.contains("getApplicationContext"));
}
