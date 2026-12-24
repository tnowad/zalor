//! Where the open conversation's jump buttons lead (Zalo Android's "jump to mention", "jump to
//! reaction" and "jump to first unread"), over the loaded messages.

use super::State;
use crate::ids::{ConvId, MsgId};
use crate::notices::mention_kind;

/// The messages the jump buttons offer, each list oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JumpTargets {
    /// Row ids of messages that mention the account and were not read yet.
    pub mentions: Vec<u64>,
    /// Own messages with a reaction not seen yet: row id and server id.
    pub reactions: Vec<(u64, MsgId)>,
}

impl State {
    /// The jump targets of `conv`: unread notices, and mentions among the messages that were
    /// unread when it was opened. Messages outside the loaded window are left out.
    pub fn jump_targets(&self, conv: &ConvId) -> JumpTargets {
        let Some(window) = self.windows.get(conv) else {
            return JumpTargets::default();
        };
        let me = self.my_id();
        let first_unread = self.first_unread(conv);
        let noticed: Vec<&MsgId> = self
            .mention_notices()
            .iter()
            .filter(|n| n.unread && &n.conv == conv)
            .map(|n| &n.server_id)
            .collect();
        let mut after_divider = false;
        let mut targets = JumpTargets::default();
        for m in window.iter() {
            after_divider |= Some(m.uid) == first_unread;
            let unread = m.server_id.as_ref().is_some_and(|id| noticed.contains(&id))
                || (after_divider
                    && !m.outgoing
                    && me.is_some_and(|me| mention_kind(&m.body, me).is_some()));
            if unread {
                targets.mentions.push(m.uid);
            }
        }
        targets.reactions = self
            .notices
            .reactions()
            .iter()
            .filter(|r| r.unread && &r.conv == conv)
            .filter_map(|r| Some((window.uid_for_server(&r.server_id)?, r.server_id.clone())))
            .collect();
        targets
            .reactions
            .sort_by_key(|(uid, _)| window.iter().position(|m| m.uid == *uid));
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{Mention, MentionKind, RichText};
    use crate::domain::{Account, Conversation, ConversationKind, IncomingMessage, MessageBody};
    use crate::event::ClientEvent;
    use crate::ids::{Timestamp, UserId};
    use crate::reactions::Reactions;

    #[test]
    fn unread_mentions_and_reactions_are_offered_until_dismissed() {
        let conv = ConvId::new("g");
        let mut s = State::default();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "G",
        )]));
        assert_eq!(s.jump_targets(&conv), JumpTargets::default());
        let mention = MessageBody::RichText(RichText {
            text: "@Me hi".into(),
            mentions: vec![Mention {
                uid: "me".into(),
                pos: 0,
                len: 3,
                kind: MentionKind::User,
            }],
            ..RichText::default()
        });
        for (id, sender, body) in [
            ("m1", "bob", mention),
            ("m2", "me", MessageBody::Text("mine".into())),
        ] {
            s.apply(ClientEvent::MessageReceived {
                conv: conv.clone(),
                message: IncomingMessage {
                    server_id: MsgId::new(id),
                    local_id: None,
                    sender: UserId::new(sender),
                    ts: Timestamp(10),
                    body,
                    reactions: Reactions::default(),
                },
            });
        }
        s.apply(ClientEvent::ReactionChanged {
            conv: conv.clone(),
            msg: MsgId::new("m2"),
            user: UserId::new("bob"),
            emoji: Some("❤".into()),
            action: None,
        });
        let targets = s.jump_targets(&conv);
        assert_eq!(targets.mentions.len(), 1);
        assert_eq!(targets.reactions.len(), 1);
        s.dismiss_reaction(&conv, &MsgId::new("m2"));
        s.dismiss_mention(&conv, &MsgId::new("m1"));
        assert_eq!(s.jump_targets(&conv), JumpTargets::default());
    }
}
