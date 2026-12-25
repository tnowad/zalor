//! Guards against work that grows with a large account. They count what was done, not how long
//! it took, so they say the same on any machine. Times are in `examples/scale.rs`.

use super::State;
use super::chat_order::tests::COMPARISONS;
use crate::chat::vanish::SCANNED;
use crate::domain::{
    Account, Conversation, ConversationKind, IncomingMessage, MessageBody, Preview,
};
use crate::event::ClientEvent;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::reactions::Reactions;
use crate::vanish::VanishEvent;

const CHATS: usize = 4096;

fn conv(i: usize) -> ConvId {
    ConvId::new(format!("u:{i}"))
}

fn message(n: usize) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("{n}")),
        local_id: None,
        sender: UserId::new("an"),
        ts: Timestamp(1_000_000 + i64::try_from(n).unwrap()),
        body: MessageBody::Text("hi".into()),
        reactions: Reactions::default(),
    }
}

fn large() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let chats = (0..CHATS)
        .map(|i| {
            let kind = ConversationKind::Direct {
                peer: UserId::new(format!("{i}")),
            };
            let mut c = Conversation::new(conv(i), kind, "chat");
            c.last_activity = Timestamp(i64::try_from(i).unwrap());
            c.last_message = Some(Preview {
                sender: UserId::new("an"),
                text: "hi".into(),
                ts: c.last_activity,
            });
            c
        })
        .collect();
    s.apply(ClientEvent::ConversationsLoaded(chats));
    s
}

fn receive(s: &mut State, chat: usize, n: usize) {
    s.apply(ClientEvent::MessageReceived {
        conv: conv(chat),
        message: message(n),
    });
}

/// A message moves its chat by two binary searches: one to find it, one to put it back.
#[test]
fn a_message_compares_a_handful_of_chats_not_all_of_them() {
    let mut s = large();
    let messages = 500;
    COMPARISONS.with(|n| n.set(0));
    for n in 0..messages {
        receive(&mut s, (n * 2_654_435_761) % CHATS, n);
    }
    let each = COMPARISONS.with(std::cell::Cell::get) / messages as u64;
    // 12 halvings of 4096 chats, twice. A sort of the list would be thousands.
    assert!(each <= 30, "{each} comparisons for each message");
}

/// While messages disappear somewhere, only the windows that changed are looked through again.
#[test]
fn the_next_disappearing_message_does_not_look_through_unchanged_windows() {
    let mut s = large();
    for n in 0..300 {
        receive(&mut s, n, n);
    }
    s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(vec![(
        MsgId::new("7"),
        3_600_000,
    )])));
    assert_eq!(s.next_vanish_ms(), Some(1_000_007 + 3_600_000));
    SCANNED.with(|n| n.set(0));
    for n in 0..10 {
        receive(&mut s, 5, 1000 + n);
        assert_eq!(s.next_vanish_ms(), Some(1_000_007 + 3_600_000));
        assert!(s.sweep_vanished(0).is_empty());
    }
    assert_eq!(SCANNED.with(std::cell::Cell::get), 10);
}

/// The set the chat list's label filter uses says what asking chat by chat would.
#[test]
fn the_chats_of_a_label_are_those_that_show_it() {
    let mut s = large();
    let labels = (1..5i64)
        .map(|id| crate::list_actions::Label {
            id,
            text: "label".into(),
            text_key: String::new(),
            color: String::new(),
            emoji: String::new(),
            offset: id,
            create_time: 0,
            // Overlapping: a chat shows the first label it is in.
            conversations: (0..CHATS)
                .step_by(usize::try_from(id).unwrap() + 1)
                .map(conv)
                .collect(),
        })
        .collect();
    s.apply(ClientEvent::List(
        crate::list_actions::ListEvent::LabelsLoaded { labels, version: 1 },
    ));
    for id in 0..6 {
        let set = s.chats_labelled(id);
        for i in 0..CHATS {
            let shows = s.label_of(&conv(i)).is_some_and(|l| l.id == id);
            assert_eq!(set.contains(&conv(i)), shows, "label {id}, chat {i}");
        }
    }
}
