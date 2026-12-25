use super::*;
use zalor_model::list_actions::ListEvent;
use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, Profile};

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("7"),
        display_name: "Nguyễn Văn An".into(),
        avatar_url: None,
    }]));
    let mut unread = Conversation::new(
        ConvId::new("g:1"),
        ConversationKind::Group { member_count: 3 },
        "Gia đình",
    );
    unread.unread = 2;
    unread.last_activity = Timestamp(500);
    s.apply(ClientEvent::ConversationsLoaded(vec![unread]));
    s
}

fn filtered(state: &State, text: &str) -> (Filter, Vec<String>) {
    let mut filter = Filter::default();
    let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
    let chips = apply(state, &search_syntax::parse(text), &mut filter, today);
    (filter, chips.into_iter().map(|c| c.label).collect())
}

#[test]
fn typed_names_become_people_and_chats() {
    let s = state();
    let (filter, chips) = filtered(&s, "from:an in:\"gia dinh\" type:file is:unread");
    assert_eq!(filter.senders, Some(vec![UserId::new("7")]));
    assert_eq!(filter.kind, Some(Kind::File));
    assert_eq!(
        filter.convs,
        Some(vec![(ConvId::new("g:1"), Timestamp(500))])
    );
    assert_eq!(chips.len(), 4);
    // A name nobody has finds nothing, rather than everything.
    assert_eq!(filtered(&s, "from:zzz").0.senders, Some(Vec::new()));
}

#[test]
fn days_are_whole_days() {
    let s = state();
    let (on, _) = filtered(&s, "on:today");
    let (before, _) = filtered(&s, "before:25/12/2026");
    let (after, _) = filtered(&s, "after:yesterday");
    assert_eq!(on.from, after.from);
    assert_eq!(before.to.unwrap().millis() + 1, on.from.unwrap().millis());
}

#[test]
fn a_hidden_chat_is_never_named_or_offered() {
    let mut s = state();
    assert_eq!(suggestions(&s, "x in:gia")[0].text, "x in:\"Gia đình\" ");
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "g:1",
    )])));
    assert!(suggestions(&s, "x in:gia").is_empty());
    let (filter, _) = filtered(&s, "in:gia is:unread");
    assert_eq!(filter.convs, Some(Vec::new()));
}

#[test]
fn suggestions_follow_the_last_piece() {
    let s = state();
    assert_eq!(suggestions(&s, "type:po")[0].text, "type:poll ");
    assert_eq!(suggestions(&s, "from:\"nguyen v")[0].label, "Nguyễn Văn An");
    assert!(suggestions(&s, "from:an ").is_empty());
    assert!(suggestions(&s, "hello").is_empty());
}
