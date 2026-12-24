//! Block sharing on [`State`] ([`crate::sharing`]).

use super::State;
use crate::ids::ConvId;
use crate::sharing::SharingEvent;

impl State {
    /// Whether `conv` has block sharing on: its messages are not forwarded or copied and its
    /// photos and videos are not saved.
    pub fn sharing_blocked(&self, conv: &ConvId) -> bool {
        self.sharing_blocked.contains(conv)
    }

    pub(super) fn apply_sharing(&mut self, event: SharingEvent) {
        match event {
            SharingEvent::Loaded(list) => self.sharing_blocked = list.into_iter().collect(),
            SharingEvent::Changed { conv, blocked } => {
                if blocked {
                    self.sharing_blocked.insert(conv);
                } else {
                    self.sharing_blocked.remove(&conv);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Account, ClientEvent, Conversation, ConversationKind, IncomingMessage, MessageBody, MsgId,
        Reactions, Timestamp, UserId,
    };

    #[test]
    fn block_sharing_stops_forwarding_until_it_is_off() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let (a, b) = (ConvId::new("a"), ConvId::new("b"));
        s.apply(ClientEvent::ConversationsLoaded(
            [&a, &b]
                .into_iter()
                .map(|c| {
                    Conversation::new(
                        c.clone(),
                        ConversationKind::Direct {
                            peer: UserId::new("bob"),
                        },
                        "Bob",
                    )
                })
                .collect(),
        ));
        s.apply(ClientEvent::MessageReceived {
            conv: a.clone(),
            message: IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("bob"),
                ts: Timestamp::from_millis(1),
                body: MessageBody::Text("hi".into()),
                reactions: Reactions::default(),
            },
        });
        let uid = s
            .messages(&a)
            .and_then(|w| w.by_server_id(&MsgId::new("m1")))
            .map(|m| m.uid)
            .unwrap();
        s.apply(ClientEvent::Sharing(SharingEvent::Loaded(vec![a.clone()])));
        assert!(s.sharing_blocked(&a) && !s.sharing_blocked(&b));
        assert!(!s.can_forward_all(&a, &[uid]));
        assert!(s.forward(&a, uid, std::slice::from_ref(&b), "").is_none());
        s.apply(ClientEvent::Sharing(SharingEvent::Changed {
            conv: a.clone(),
            blocked: false,
        }));
        assert!(s.forward(&a, uid, std::slice::from_ref(&b), "").is_some());
    }
}
