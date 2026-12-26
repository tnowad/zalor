use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, ListEvent, Timestamp, UserId,
};

use super::*;

const ON: Gate = Gate {
    enabled: true,
    permitted: true,
    direct: false,
    passcode: false,
};

fn chat(id: &str, unread: u32) -> Conversation {
    let kind = ConversationKind::Direct {
        peer: UserId::new(id),
    };
    let mut chat = Conversation::new(ConvId::new(id), kind, format!("name {id}"));
    chat.unread = unread;
    chat.last_activity = Timestamp::from_millis(1);
    chat
}

fn sign_in(state: &mut State, user: &str, chats: &[&str]) {
    let me = Account {
        user_id: UserId::new(user),
        display_name: user.into(),
        phone: None,
        avatar_url: None,
    };
    let _ = state.apply(ClientEvent::LoggedIn(me));
    let chats = chats.iter().map(|id| chat(id, 2)).collect();
    let _ = state.apply(ClientEvent::ConversationsLoaded(chats));
}

fn hide(state: &mut State, ids: &[&str]) {
    let ids = ids.iter().map(|id| ConvId::new(*id)).collect();
    let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(ids)));
}

fn state() -> State {
    let mut state = State::default();
    sign_in(&mut state, "me", &["a", "b", "c", "d"]);
    hide(&mut state, &[]);
    state
}

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn ids(heads: &mut Heads, state: &State, gate: Gate) -> Vec<String> {
    let shown = heads.shown(state, &MuteList::default(), 0, gate);
    shown.iter().map(|h| h.conv.as_str().to_owned()).collect()
}

#[test]
fn floated_chats_have_heads_and_the_oldest_of_four_goes() {
    let state = state();
    let mut heads = Heads::default();
    for id in ["a", "b", "c", "a", "d"] {
        heads.float(&state, &conv(id), ON);
    }
    assert_eq!(ids(&mut heads, &state, ON), ["c", "a", "d"]);
    heads.dismiss(&conv("a"));
    assert_eq!(ids(&mut heads, &state, ON), ["c", "d"]);
    let off = Gate {
        enabled: false,
        ..ON
    };
    assert!(ids(&mut heads, &state, off).is_empty());
    // Turning it off forgot them.
    assert!(ids(&mut heads, &state, ON).is_empty());
}

#[test]
fn the_opened_chat_is_never_the_one_pushed_out() {
    let state = state();
    let mut heads = Heads::default();
    for id in ["a", "b", "c"] {
        heads.float(&state, &conv(id), ON);
    }
    heads.set_opened(Some(conv("a")));
    heads.float(&state, &conv("d"), ON);
    assert_eq!(ids(&mut heads, &state, ON), ["a", "c", "d"]);
    // Closed again, it is the oldest like any other.
    heads.set_opened(None);
    heads.float(&state, &conv("b"), ON);
    assert_eq!(ids(&mut heads, &state, ON), ["c", "d", "b"]);
}

#[test]
fn a_new_message_adds_a_head_only_where_asked() {
    let state = state();
    let mut heads = Heads::default();
    heads.arrived(&state, &conv("a"), ON);
    assert!(ids(&mut heads, &state, ON).is_empty());
    let direct = Gate { direct: true, ..ON };
    heads.arrived(&state, &conv("a"), direct);
    assert_eq!(ids(&mut heads, &state, direct), ["a"]);
    // One already there counts as the newest again, whatever the setting.
    heads.float(&state, &conv("b"), ON);
    heads.arrived(&state, &conv("a"), ON);
    assert_eq!(ids(&mut heads, &state, ON), ["b", "a"]);
    let forbidden = Gate {
        permitted: false,
        ..direct
    };
    heads.arrived(&state, &conv("c"), forbidden);
    assert_eq!(ids(&mut heads, &state, direct), ["b", "a"]);
}

#[test]
fn a_passcode_leaves_no_head_behind() {
    let state = state();
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    let locked = Gate {
        passcode: true,
        ..ON
    };
    assert!(ids(&mut heads, &state, locked).is_empty());
    heads.float(&state, &conv("a"), locked);
    heads.arrived(
        &state,
        &conv("a"),
        Gate {
            direct: true,
            ..locked
        },
    );
    assert!(ids(&mut heads, &state, ON).is_empty());
}

#[test]
fn a_hidden_chat_loses_its_head_and_gets_none() {
    let mut state = state();
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    heads.float(&state, &conv("b"), ON);
    hide(&mut state, &["a"]);
    assert_eq!(ids(&mut heads, &state, ON), ["b"]);
    heads.float(&state, &conv("a"), ON);
    heads.arrived(&state, &conv("a"), Gate { direct: true, ..ON });
    assert_eq!(ids(&mut heads, &state, ON), ["b"]);
    // Shown again, it does not come back by itself.
    hide(&mut state, &[]);
    assert_eq!(ids(&mut heads, &state, ON), ["b"]);
}

#[test]
fn nothing_shows_before_the_hidden_chats_are_known() {
    let mut state = State::default();
    sign_in(&mut state, "me", &["a"]);
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    assert!(ids(&mut heads, &state, ON).is_empty());
    assert!(!may_float(&state, &conv("a")));
    hide(&mut state, &[]);
    assert!(may_float(&state, &conv("a")));
}

#[test]
fn without_the_permission_the_set_waits() {
    let state = state();
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    let forbidden = Gate {
        permitted: false,
        ..ON
    };
    assert!(ids(&mut heads, &state, forbidden).is_empty());
    assert_eq!(ids(&mut heads, &state, ON), ["a"]);
}

#[test]
fn signing_out_or_switching_forgets_the_heads() {
    let mut state = state();
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    state.begin_account_switch();
    assert!(ids(&mut heads, &state, ON).is_empty());
    // Another account with a chat of the same id.
    let mut other = State::default();
    sign_in(&mut other, "you", &["a"]);
    hide(&mut other, &[]);
    heads.float(&state, &conv("a"), ON);
    assert!(ids(&mut heads, &other, ON).is_empty());
    heads.float(&other, &conv("a"), ON);
    assert!(ids(&mut heads, &State::default(), ON).is_empty());
    assert!(ids(&mut heads, &other, ON).is_empty());
}

#[test]
fn a_muted_chat_has_no_badge() {
    let state = state();
    let mut heads = Heads::default();
    heads.float(&state, &conv("a"), ON);
    heads.float(&state, &conv("b"), ON);
    let mut mutes = MuteList::default();
    mutes.mute("a", i64::MAX);
    let shown = heads.shown(&state, &mutes, 0, ON);
    let badges: Vec<u32> = shown.iter().map(|h| h.unread).collect();
    assert_eq!(badges, [0, 2]);
    assert_eq!(shown[0].name, "name a");
}
