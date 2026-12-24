mod calls;
mod events;
mod history;
mod replay;
mod sending;
mod snapshot;

use crate::*;

fn me() -> UserId {
    UserId::new("me")
}

fn account() -> Account {
    Account {
        user_id: me(),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }
}

fn direct(id: &str, peer: &str, activity: i64) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Direct {
            peer: UserId::new(peer),
        },
        peer,
    );
    c.last_activity = Timestamp(activity);
    c
}

pub(crate) fn incoming(server: &str, sender: &str, ts: i64, text: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new(sender),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: Reactions::default(),
    }
}

/// Signed in, with conversations `a` (peer alice) and `b` (peer bob).
pub(crate) fn signed_in() -> State {
    let mut s = State::new();
    let follow = s.apply(ClientEvent::LoggedIn(account()));
    assert_eq!(follow, vec![Command::LoadConversations]);
    s.apply(ClientEvent::ConversationsLoaded(vec![
        direct("a", "alice", 100),
        direct("b", "bob", 200),
    ]));
    s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    s
}

pub(crate) fn conv(id: &str) -> ConvId {
    ConvId::new(id)
}

fn texts(s: &State, c: &str) -> Vec<String> {
    s.messages(&conv(c))
        .map(|w| {
            w.iter()
                .map(|m| match &m.body {
                    MessageBody::Text(t) => t.clone(),
                    other => other.preview_text(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn order(s: &State) -> Vec<&str> {
    s.conversations().map(|c| c.id.as_str()).collect()
}

fn send(s: &mut State, c: &str, text: &str, now: i64) -> LocalId {
    match s.send_text(&conv(c), text, Timestamp(now)) {
        Some(Command::SendText { local_id, .. }) => local_id,
        other => panic!("expected SendText, got {other:?}"),
    }
}
