use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, ListEvent, Timestamp, UserId,
};

use super::*;

fn chat(id: &str, unread: u32, at: i64) -> Conversation {
    let kind = ConversationKind::Direct {
        peer: UserId::new(id),
    };
    let mut chat = Conversation::new(ConvId::new(id), kind, format!("name {id}"));
    chat.unread = unread;
    chat.last_activity = Timestamp::from_millis(at);
    chat
}

fn state(chats: Vec<Conversation>) -> State {
    let mut state = State::default();
    let me = Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    };
    let _ = state.apply(ClientEvent::LoggedIn(me));
    let _ = state.apply(ClientEvent::ConversationsLoaded(chats));
    state
}

fn hide(state: &mut State, ids: &[&str]) {
    let ids = ids.iter().map(|id| ConvId::new(*id)).collect();
    let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(ids)));
}

fn names(chats: &[HomeChat]) -> Vec<&str> {
    chats.iter().map(|c| c.conv.as_str()).collect()
}

#[test]
fn hidden_and_muted_chats_stay_off_the_home_screen() {
    let mut state = state(vec![
        chat("old", 1, 1),
        chat("secret", 5, 9),
        chat("muted", 2, 5),
        chat("read", 0, 7),
    ]);
    let mut mutes = MuteList::default();
    mutes.mute("muted", i64::MAX);
    // The hidden ones are not known yet: nothing is named.
    let before = home(&state, &mutes, 0, false);
    assert!(before.pending && before.recent.is_empty() && before.total == 0);
    assert!(!home(&state, &mutes, 0, true).pending);
    hide(&mut state, &["secret"]);
    let shown = home(&state, &mutes, 0, false);
    assert_eq!(shown.total, 1);
    assert_eq!(shown.account, "me");
    assert_eq!(shown.hidden, [ConvId::new("secret")]);
    assert_eq!(names(&shown.unread), ["old"]);
    assert_eq!(names(&shown.recent), ["read", "muted", "old"]);
}

#[test]
fn an_app_passcode_keeps_every_name_in() {
    let mut state = state(vec![chat("a", 3, 1)]);
    hide(&mut state, &[]);
    let locked = home(&state, &MuteList::default(), 0, true);
    assert!(locked.locked);
    assert_eq!(locked.total, 3);
    assert!(locked.unread.is_empty() && locked.recent.is_empty());
    // Before the stored session is restored nothing is known, so nothing is taken away.
    assert!(home(&State::default(), &MuteList::default(), 0, false).pending);
}

#[test]
fn only_chats_hidden_since_the_last_time_are_taken_down() {
    let home = |hidden: &[&str]| Home {
        hidden: hidden.iter().map(|c| ConvId::new(*c)).collect(),
        ..Home::default()
    };
    let now = home(&["a", "b"]);
    assert_eq!(newly_hidden(None, &now), ["a", "b"]);
    assert_eq!(newly_hidden(Some(&home(&["a"])), &now), ["b"]);
    assert!(newly_hidden(Some(&now), &now).is_empty());
}
