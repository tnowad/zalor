//! End-to-end encryption state of 1-1 chats (`docs/re/e2ee.md`).
//!
//! The backend reports, per conversation, whether Zalo has it on end-to-end
//! encryption and whether this computer can take part
//! ([`crate::ClientEvent::E2eeStatus`]). The UI draws a lock for both, and the
//! notice when this computer cannot read or send yet.

/// What this computer can do in an end-to-end encrypted chat.
#[derive(Clone, PartialEq, Eq)]
pub enum E2eeStatus {
    /// Encrypted, and this computer has the keys: messages are decrypted and sent encrypted.
    Ready,
    /// Encrypted, but this computer cannot take part yet. The text says why and what to do.
    NotReady(String),
}

zalo_redact::redacted_debug!(
    enum E2eeStatus {
        Ready,
        NotReady,
    }
);

impl E2eeStatus {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }

    /// The notice to show, when there is one.
    pub fn notice(&self) -> Option<&str> {
        match self {
            Self::Ready => None,
            Self::NotReady(text) => Some(text),
        }
    }
}

/// Zalo's member limit for an end-to-end encrypted group (`e2ee.group.max_members`).
pub const GROUP_MAX_MEMBERS: u32 = 10;

impl crate::State {
    /// The chat whose "turn encryption off?" question is open.
    pub fn e2ee_offer(&self) -> Option<&crate::ConvId> {
        self.e2ee_offer.as_ref()
    }

    /// The user's answer to that question: the command to send when they accept.
    pub fn answer_e2ee_offer(&mut self, accept: bool) -> Option<crate::Command> {
        let conv = self.e2ee_offer.take()?;
        accept.then_some(crate::Command::DisableE2ee(conv))
    }

    /// Whether adding members to `conv` is refused because it is a full encrypted group.
    pub fn e2ee_group_full(&self, conv: &crate::ConvId) -> bool {
        self.e2ee(conv).is_some()
            && self.conversation(conv).is_some_and(|c| {
                matches!(c.kind, crate::ConversationKind::Group { member_count }
                    if member_count >= GROUP_MAX_MEMBERS)
            })
    }
}

/// Shown in place of an encrypted group message this computer cannot decrypt (no sender key
/// from that member yet).
pub const GROUP_UNREADABLE_TEXT: &str = "Encrypted group message: this computer has no key \
     from this member yet. Open it on your phone.";

/// Shown in place of an encrypted message this computer cannot decrypt.
pub const UNREADABLE_TEXT: &str = "Encrypted message: this computer cannot read it. Open it on \
     your phone.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientEvent, ConvId, State};

    #[test]
    fn downgrade_offer_is_answered_once() {
        let mut s = State::new();
        let conv = ConvId::new("u:42");
        s.apply(ClientEvent::E2eeDowngradeOffer { conv: conv.clone() });
        assert_eq!(s.e2ee_offer(), Some(&conv));
        assert_eq!(
            s.answer_e2ee_offer(true),
            Some(crate::Command::DisableE2ee(conv.clone()))
        );
        assert_eq!(s.answer_e2ee_offer(true), None);
        s.apply(ClientEvent::E2eeDowngradeOffer { conv });
        assert_eq!(s.answer_e2ee_offer(false), None);
        assert!(s.e2ee_offer().is_none());
    }

    #[test]
    fn status_is_set_and_cleared() {
        let mut s = State::new();
        let conv = ConvId::new("u:42");
        assert!(s.e2ee(&conv).is_none());
        s.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: Some(E2eeStatus::NotReady("set up on the phone".into())),
        });
        assert_eq!(s.e2ee(&conv).unwrap().notice(), Some("set up on the phone"));
        s.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: Some(E2eeStatus::Ready),
        });
        assert!(s.e2ee(&conv).unwrap().is_ready());
        s.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: None,
        });
        assert!(s.e2ee(&conv).is_none());
    }
}
