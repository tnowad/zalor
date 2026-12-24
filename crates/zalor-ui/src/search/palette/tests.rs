use zalor_model::{Account, ClientEvent, Conversation, ListEvent, Profile, Timestamp};

use super::*;
use crate::i18n::{Lang, with_lang};

fn state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let group = |id: &str, name: &str, at: i64| {
        let mut c = Conversation::new(
            ConvId::new(id),
            ConversationKind::Group { member_count: 3 },
            name,
        );
        c.last_activity = Timestamp(at);
        c
    };
    state.apply(ClientEvent::ConversationsLoaded(vec![
        group("g:1", "Gia đình Đặng", 1),
        group("g:2", "Gia đình Nguyễn", 2),
        group("g:3", "Bí mật", 3),
    ]));
    state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("u9"),
        display_name: "Đỗ Thị Hường".into(),
        avatar_url: None,
    }]));
    state.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "g:3",
    )])));
    state
}

fn titles(state: &State, query: &str, recent: &[Pick]) -> Vec<String> {
    rows(state, query, recent, &Context::default())
        .into_iter()
        .map(|i| i.title)
        .collect()
}

#[test]
fn accents_are_optional_and_the_newest_or_last_used_comes_first() {
    let state = state();
    assert_eq!(
        titles(&state, "gia dinh", &[]),
        ["Gia đình Nguyễn", "Gia đình Đặng"]
    );
    let used = [Pick::Chat(ConvId::new("g:1"))];
    assert_eq!(
        titles(&state, "gia dinh", &used),
        ["Gia đình Đặng", "Gia đình Nguyễn"]
    );
    assert_eq!(titles(&state, "", &used)[0], "Gia đình Đặng");
    assert_eq!(titles(&state, "do thi huong", &[]), ["Đỗ Thị Hường"]);
    assert_eq!(titles(&state, "gdn", &[]), ["Gia đình Nguyễn"]);
}

#[test]
fn settings_and_actions_are_listed() {
    let state = state();
    with_lang(Lang::Vi, || {
        assert!(titles(&state, "tao nhom", &[]).contains(&"Tạo nhóm".to_owned()));
    });
    with_lang(Lang::En, || {
        let found = rows(&state, "privacy", &[], &Context::default());
        assert!(
            found
                .iter()
                .any(|i| i.pick == Pick::Settings(Page::Privacy))
        );
    });
}

#[test]
fn a_hidden_chat_never_appears_even_as_a_recent_one() {
    let state = state();
    let used = [Pick::Chat(ConvId::new("g:3"))];
    assert!(!titles(&state, "", &used).contains(&"Bí mật".to_owned()));
    assert!(titles(&state, "bi mat", &used).is_empty());
}
