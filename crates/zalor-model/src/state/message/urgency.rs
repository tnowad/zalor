//! Important and urgent marks on [`State`] ([`crate::urgency`]).

use super::State;
use crate::compose::{Quote, RichText};
use crate::event::Command;
use crate::ids::{ConvId, Timestamp};
use crate::urgency::{Urgency, UrgencyRefused};

impl State {
    /// Whether marking is offered in `conv`: the server turned it on, and the chat is not end to
    /// end encrypted (the encrypted message has no place for the mark).
    pub fn may_mark(&self, conv: &ConvId) -> bool {
        self.urgency.config.enabled && self.e2ee(conv).is_none()
    }

    /// The mark armed for `conv`'s next message.
    pub fn armed_urgency(&self, conv: &ConvId) -> Option<Urgency> {
        self.urgency.armed(conv).filter(|_| self.may_mark(conv))
    }

    /// Picking a mark in the menu: arms it, or disarms it when it is already armed.
    pub fn toggle_urgency(&mut self, conv: &ConvId, mark: Option<Urgency>) {
        self.urgency.toggle(conv, mark);
    }

    /// Sends `text` with the armed mark, which is then disarmed. `day` numbers the local calendar
    /// day. `Err` when nothing is armed (send as usual) or a limit is reached (send as usual and
    /// say why).
    pub fn send_marked(
        &mut self,
        conv: &ConvId,
        text: &RichText,
        quote: Option<&Quote>,
        now: Timestamp,
        day: i64,
    ) -> Result<Command, Option<UrgencyRefused>> {
        let mark = self.armed_urgency(conv).ok_or(None)?;
        let group = self
            .conversation(conv)
            .is_some_and(crate::domain::Conversation::is_group);
        if let Err(why) = self.urgency.check(conv, group, day, now.0) {
            self.urgency.toggle(conv, None);
            return Err(Some(why));
        }
        let command = self
            .send_rich(conv, text.clone(), quote.cloned(), now)
            .ok_or(None)?;
        let (local_id, text, quote) = match command {
            Command::SendText { local_id, text, .. } => (local_id, RichText::plain(text), None),
            Command::SendRich {
                local_id,
                text,
                quote,
                ..
            } => (local_id, text, quote),
            other => return Ok(other),
        };
        self.urgency.record(conv, group, now.0, local_id, mark);
        self.urgency.toggle(conv, None);
        Ok(Command::SendUrgent {
            conv: conv.clone(),
            local_id,
            text,
            quote,
            urgency: mark,
        })
    }

    /// The retry `command` with the message's mark, when it was sent with one.
    pub(in crate::state) fn retry_marked(&self, conv: &ConvId, command: Command) -> Command {
        let (local_id, text, quote) = match &command {
            Command::SendText { local_id, text, .. } => {
                (*local_id, RichText::plain(text.clone()), None)
            }
            Command::SendRich {
                local_id,
                text,
                quote,
                ..
            } => (*local_id, text.clone(), quote.clone()),
            _ => return command,
        };
        match self.urgency.sent(local_id) {
            Some(urgency) => Command::SendUrgent {
                conv: conv.clone(),
                local_id,
                text,
                quote,
                urgency,
            },
            None => command,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Account, Conversation, ConversationKind, DeliveryStatus};
    use crate::ids::UserId;
    use crate::urgency::UrgencyConfig;
    use crate::{ClientEvent, E2eeStatus};

    fn signed_in() -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "me".into(),
            phone: None,
            avatar_url: None,
        }));
        let id = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            id.clone(),
            ConversationKind::Direct {
                peer: UserId::new("alice"),
            },
            "alice",
        )]));
        (s, id)
    }

    fn enable(s: &mut State, per_day: i64) {
        s.apply(ClientEvent::UrgencyConfig(UrgencyConfig {
            enabled: true,
            per_day,
            gap_ms: 1000,
        }));
    }

    #[test]
    fn a_mark_applies_to_one_message_and_survives_a_retry() {
        let (mut s, conv) = signed_in();
        s.toggle_urgency(&conv, Some(Urgency::Urgent));
        assert_eq!(
            s.armed_urgency(&conv),
            None,
            "the server has not enabled it"
        );
        enable(&mut s, 30);
        assert_eq!(s.armed_urgency(&conv), Some(Urgency::Urgent));
        let text = RichText::plain("now");
        let Ok(Command::SendUrgent {
            local_id, urgency, ..
        }) = s.send_marked(&conv, &text, None, Timestamp(10), 1)
        else {
            panic!("not marked");
        };
        assert_eq!(urgency.code(), 2);
        assert_eq!(s.armed_urgency(&conv), None);
        assert_eq!(
            s.send_marked(&conv, &text, None, Timestamp(11), 1),
            Err(None)
        );
        s.apply(ClientEvent::SendFailed {
            conv: conv.clone(),
            local_id,
            reason: "offline".into(),
        });
        assert!(matches!(
            s.messages(&conv).unwrap().iter().last().unwrap().status,
            DeliveryStatus::Failed { .. }
        ));
        assert!(matches!(
            s.retry_send(&conv, local_id),
            Some(Command::SendUrgent {
                urgency: Urgency::Urgent,
                ..
            })
        ));
    }

    #[test]
    fn the_gap_and_the_daily_allowance_drop_the_mark() {
        let (mut s, conv) = signed_in();
        enable(&mut s, 2);
        let text = RichText::plain("x");
        let send = |s: &mut State, at: i64, day: i64| {
            s.toggle_urgency(&conv, Some(Urgency::Important));
            s.send_marked(&conv, &text, None, Timestamp(at), day)
        };
        assert!(send(&mut s, 10_000, 1).is_ok());
        assert_eq!(
            send(&mut s, 10_500, 1),
            Err(Some(UrgencyRefused::TooSoon(1000)))
        );
        assert!(send(&mut s, 20_000, 1).is_ok());
        assert_eq!(
            send(&mut s, 30_000, 1),
            Err(Some(UrgencyRefused::DailyLimit(2)))
        );
        assert!(send(&mut s, 40_000, 2).is_ok(), "a new day");
    }

    #[test]
    fn picking_the_armed_mark_again_disarms_and_encrypted_chats_offer_none() {
        let (mut s, conv) = signed_in();
        enable(&mut s, 30);
        s.toggle_urgency(&conv, Some(Urgency::Important));
        s.toggle_urgency(&conv, Some(Urgency::Important));
        assert_eq!(s.armed_urgency(&conv), None);
        s.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: Some(E2eeStatus::Ready),
        });
        assert!(!s.may_mark(&conv));
    }
}
