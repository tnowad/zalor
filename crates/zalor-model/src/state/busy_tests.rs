//! The busy-mode summary's counts.

use crate::*;

fn receive(s: &mut State, id: &str, sender: &str) {
    s.apply(ClientEvent::MessageReceived {
        conv: ConvId::new("a"),
        message: IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(1),
            body: MessageBody::Text("hi".into()),
            reactions: Reactions::default(),
        },
    });
}

#[test]
fn only_messages_from_others_while_busy_are_counted() {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("a"),
        ConversationKind::Direct {
            peer: UserId::new("bob"),
        },
        "Bob",
    )]));
    receive(&mut s, "1", "bob");
    assert!(s.busy_stats().is_empty());
    assert!(s.set_user_mode(UserMode::Busy).is_some());
    receive(&mut s, "2", "bob");
    receive(&mut s, "2", "bob");
    receive(&mut s, "3", "me");
    assert_eq!(s.busy_stats().chats()[0].1.messages, 1);
    s.mark_conversation_read(&ConvId::new("a"));
    assert!(s.busy_stats().is_empty());
}
