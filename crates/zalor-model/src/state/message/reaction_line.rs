//! "X reacted …" in a chat row: somebody reacted to one of my messages (Zalo Android
//! `str_tab_msg_reaction_content`). The line stands until a newer message arrives, and the
//! conversation moves to the top of its part of the list.

use super::State;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

/// The reaction a chat row shows in place of its preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionLine {
    pub user: UserId,
    pub icon: String,
    /// The preview's time when the reaction arrived: a newer message ends the line.
    over: Timestamp,
    /// The newest activity of the list then, which the row sorts at.
    pub(in crate::state) bumped: Timestamp,
}

fn preview_ts(c: &crate::domain::Conversation) -> Timestamp {
    c.last_message.as_ref().map(|m| m.ts).unwrap_or_default()
}

impl State {
    /// The reaction line of `conv`, while no newer message has replaced it.
    pub fn reaction_line(&self, conv: &ConvId) -> Option<&ReactionLine> {
        let line = self.list.reaction_lines.get(conv)?;
        (preview_ts(self.conversations.get(conv)?) <= line.over).then_some(line)
    }

    /// `user` reacted to (`Some`) or took the reactions off (`None`) the message `msg`.
    pub(crate) fn note_reaction_line(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        user: &UserId,
        icon: Option<&str>,
    ) {
        if self.my_id() == Some(user) {
            return;
        }
        let Some(icon) = icon else {
            if self
                .list
                .reaction_lines
                .get(conv)
                .is_some_and(|l| &l.user == user)
            {
                self.list.reaction_lines.remove(conv);
                self.bump_row(conv);
            }
            return;
        };
        let mine = self.windows.get(conv).is_some_and(|w| {
            w.by_server_id(msg)
                .map_or_else(|| w.forgot(msg) == Some(true), |m| m.outgoing)
        });
        let Some(c) = self.conversations.get(conv).filter(|_| mine) else {
            return;
        };
        let line = ReactionLine {
            user: user.clone(),
            icon: icon.to_owned(),
            over: preview_ts(c),
            bumped: self
                .conversations
                .values()
                .map(|c| c.last_activity)
                .max()
                .unwrap_or_default(),
        };
        self.list.reaction_lines.insert(conv.clone(), line);
        self.bump_row(conv);
    }

    fn bump_row(&mut self, conv: &ConvId) {
        if let Some(c) = self.conversations.get_mut(conv) {
            c.rev += 1;
        }
        self.reposition(conv);
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::{
        Account, Conversation, ConversationKind, IncomingMessage, MessageBody, Preview,
    };
    use crate::event::ClientEvent;
    use crate::ids::{ConvId, MsgId, Timestamp, UserId};
    use crate::reactions::Reactions;
    use crate::state::State;

    fn conv(id: &str, ts: i64) -> Conversation {
        let mut c = Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(id),
            },
            id,
        );
        c.last_activity = Timestamp(ts);
        c.last_message = Some(Preview {
            sender: UserId::new("me"),
            text: "hi".into(),
            ts: Timestamp(ts),
        });
        c
    }

    fn message(id: &str, sender: &str, ts: i64) -> IncomingMessage {
        IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new(sender),
            ts: Timestamp(ts),
            body: MessageBody::Text("hi".into()),
            reactions: Reactions::default(),
        }
    }

    fn react(s: &mut State, user: &str, emoji: Option<&str>) {
        s.apply(ClientEvent::ReactionChanged {
            conv: ConvId::new("a"),
            msg: MsgId::new("1"),
            user: UserId::new(user),
            emoji: emoji.map(str::to_owned),
            action: None,
        });
    }

    #[test]
    fn a_reaction_to_my_message_lifts_the_row_until_a_newer_message() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![
            conv("a", 100),
            conv("b", 200),
        ]));
        let a = ConvId::new("a");
        s.apply(ClientEvent::MessageReceived {
            conv: a.clone(),
            message: message("1", "me", 100),
        });
        let first = |s: &State| s.conversations().next().unwrap().id.clone();
        assert_eq!(first(&s), ConvId::new("b"));

        react(&mut s, "me", Some("❤️"));
        assert_eq!(s.reaction_line(&a), None, "my own reactions say nothing");
        react(&mut s, "x", Some("❤️"));
        assert_eq!(s.reaction_line(&a).unwrap().icon, "❤️");
        assert_eq!(first(&s), a);

        react(&mut s, "x", None);
        assert_eq!(s.reaction_line(&a), None);
        assert_eq!(first(&s), ConvId::new("b"));

        react(&mut s, "x", Some("👍"));
        s.apply(ClientEvent::MessageReceived {
            conv: a.clone(),
            message: message("2", "x", 300),
        });
        assert_eq!(s.reaction_line(&a), None);
    }
}
