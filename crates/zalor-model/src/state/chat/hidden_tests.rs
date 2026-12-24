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
            ListEntry::Strangers { .. } => None,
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
    }));
    assert!(!crate::search::search(&s, "secret").is_empty());
    s.apply(hidden_set(&["h"]));
    assert!(crate::search::search(&s, "secret").is_empty());
    assert!(crate::search::search(&s, "Hoa").is_empty());
}
