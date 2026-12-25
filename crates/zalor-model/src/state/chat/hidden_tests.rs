//! A hidden chat never shows before the hidden set is known: the set is stored with the
//! snapshot, and without it the chats are withheld.

use crate::*;

fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn direct(id: &str, unread: u32) -> Conversation {
    let mut c = Conversation::new(
        conv(id),
        ConversationKind::Direct {
            peer: UserId::new(id),
        },
        id,
    );
    c.unread = unread;
    c
}

fn signed_in() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        direct("a", 1),
        direct("h", 4),
    ]));
    s
}

fn hidden_set(ids: &[&str]) -> ClientEvent {
    ClientEvent::List(ListEvent::HiddenSet(ids.iter().map(|i| conv(i)).collect()))
}

fn listed(s: &State) -> Vec<&str> {
    s.chat_list(ChatTab::Focused)
        .iter()
        .filter_map(|e| match e {
            ListEntry::Conversation(c) => Some(c.id.as_str()),
            ListEntry::Strangers { .. } | ListEntry::MediaBox { .. } => None,
        })
        .collect()
}

/// What the next start reads from disk.
fn restarted(s: &State) -> State {
    let json = serde_json::to_string(&s.snapshot(10).unwrap()).unwrap();
    let mut next = State::new();
    next.apply(ClientEvent::Restored(Box::new(
        serde_json::from_str(&json).unwrap(),
    )));
    next
}

#[test]
fn a_known_hidden_chat_stays_out_from_the_first_frame() {
    let mut s = signed_in();
    s.apply(hidden_set(&["h"]));
    let next = restarted(&s);
    assert!(next.is_hidden(&conv("h")));
    assert_eq!(listed(&next), ["a"]);
}

/// A cache from before the set was stored (or written before the set arrived).
#[test]
fn a_cache_without_the_set_shows_no_chat_until_the_set_arrives() {
    let mut next = restarted(&signed_in());
    assert!(listed(&next).is_empty(), "{:?}", listed(&next));
    assert_eq!(next.total_unread(), 0);
    assert_eq!(next.unread_in(ChatTab::Focused), 0);
    assert!(next.open_conversation(&conv("h")).is_empty());
    assert_eq!(next.active(), None);
    // Saved again while unknown, it still does not claim that nothing is hidden.
    assert!(listed(&restarted(&next)).is_empty());

    next.apply(hidden_set(&["h"]));
    assert_eq!(listed(&next), ["a"]);
}

#[test]
fn a_chat_found_to_be_hidden_is_closed() {
    let mut s = signed_in();
    s.apply(hidden_set(&[]));
    let mut next = restarted(&s);
    next.open_conversation(&conv("h"));
    next.apply(hidden_set(&["h"]));
    assert_eq!(next.active(), None);
}

#[test]
fn search_finds_no_chat_person_or_stored_message_that_may_be_hidden() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("h"),
        display_name: "Hoa".into(),
        avatar_url: None,
    }]));
    s.apply(ClientEvent::List(ListEvent::StoredHits {
        query: "secret".into(),
        hits: vec![StoredHit {
            expires: 0,
            conv: conv("h"),
            message: IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("h"),
                ts: Timestamp(1),
                body: MessageBody::Text("secret".into()),
                reactions: Reactions::default(),
            },
        }],
        scope: crate::list_actions::SearchScope::default(),
    }));
    assert!(!crate::search::search(&s, "secret").is_empty());
    s.apply(hidden_set(&["h"]));
    assert!(crate::search::search(&s, "secret").is_empty());
    assert!(crate::search::search(&s, "Hoa").is_empty());
}

#[test]
fn the_chats_show_anyway_only_after_a_failure_and_only_until_sign_out() {
    let mut s = restarted(&signed_in());
    s.show_chats_anyway();
    assert!(s.hidden_withheld(), "not while still asking");
    s.apply(ClientEvent::List(ListEvent::HiddenUnavailable));
    assert!(s.hidden_withheld(), "never by itself");
    s.show_chats_anyway();
    assert_eq!(listed(&s).len(), 2);
    assert!(s.hidden_settled() && !s.hidden_known());
    // A new attempt does not take them away again.
    s.apply(ClientEvent::List(ListEvent::HiddenPending));
    s.apply(ClientEvent::List(ListEvent::HiddenUnavailable));
    assert!(!s.hidden_withheld());
    // Nothing about it is stored: the next start withholds again.
    assert!(restarted(&s).hidden_withheld());
    // An answer that arrives later still counts.
    s.apply(hidden_set(&["h"]));
    assert_eq!(listed(&s), ["a"]);

    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(!s.hidden_settled());
}

#[test]
fn a_hidden_chat_is_not_counted() {
    let mut s = signed_in();
    assert_eq!(s.total_unread(), 5);
    assert_eq!(s.unread_in(ChatTab::Focused), 2);
    s.apply(hidden_set(&["h"]));
    assert_eq!(s.total_unread(), 1);
    assert_eq!(s.unread_in(ChatTab::Focused), 1);
}

#[test]
fn a_hidden_chat_opens_only_with_its_pin() {
    let mut s = signed_in();
    s.apply(hidden_set(&["h"]));
    assert!(s.open_conversation(&conv("h")).is_empty());
    assert_eq!(s.active(), None);
    assert_eq!(s.pin_request(), Some(&conv("h")));
    // The PIN is not known yet: nothing matches.
    assert!(s.answer_pin_request("1234").is_none());

    s.apply(ClientEvent::List(ListEvent::HiddenPin(Some(pin_hash(
        "1234",
    )))));
    assert!(s.answer_pin_request("9999").is_none());
    assert_eq!(s.active(), None);
    assert_eq!(s.answer_pin_request("1234"), Some(conv("h")));
    assert_eq!(s.pin_request(), None);
    assert_eq!(s.active(), None, "the caller opens it");
    s.allow_hidden(&conv("h"));
    let commands = s.open_conversation(&conv("h"));
    assert!(!commands.is_empty(), "its history is asked for");
    assert_eq!(s.active(), Some(&conv("h")));
    assert_eq!(s.pin_request(), None);
    // Open already: a jump inside it asks nothing.
    s.open_conversation(&conv("h"));
    assert_eq!(s.pin_request(), None);
    // Left and opened again: asked again.
    s.open_conversation(&conv("a"));
    s.open_conversation(&conv("h"));
    assert_eq!(s.pin_request(), Some(&conv("h")));
    s.cancel_pin_request();

    // From the hidden chats' own viewer, which is behind the PIN already.
    s.allow_hidden(&conv("h"));
    s.open_conversation(&conv("h"));
    assert_eq!(s.active(), Some(&conv("h")));
}

/// The chat was gone when the pass was to be used, or another one was opened instead: the pass
/// does not wait for it.
#[test]
fn an_unused_pin_pass_does_not_outlive_the_next_open() {
    let mut s = signed_in();
    s.apply(hidden_set(&["h", "late"]));
    s.allow_hidden(&conv("late"));
    assert!(s.open_conversation(&conv("late")).is_empty());
    s.apply(ClientEvent::ConversationsLoaded(vec![direct("late", 0)]));
    s.open_conversation(&conv("late"));
    assert_eq!(s.active(), None);
    assert_eq!(s.pin_request(), Some(&conv("late")));

    s.allow_hidden(&conv("h"));
    s.open_conversation(&conv("late"));
    assert_eq!(s.pin_request(), Some(&conv("late")), "not h's pass");
    s.open_conversation(&conv("h"));
    assert_eq!(s.active(), None);
    assert_eq!(s.pin_request(), Some(&conv("h")));
}

/// "Message" on a contact whose chat is hidden, which the server's chat list leaves out.
#[test]
fn messaging_a_hidden_contact_asks_for_the_pin() {
    let mut s = signed_in();
    s.apply(hidden_set(&["u:x"]));
    let (id, commands) = s.open_direct(&UserId::new("x"), Some("X"), None).unwrap();
    assert!(commands.is_empty());
    assert_eq!(s.active(), None);
    assert_eq!(s.pin_request(), Some(&id));
}
