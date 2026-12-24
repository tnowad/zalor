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

/// What an encrypted chat has to tell the user until they close it
/// ([`crate::ClientEvent::E2eeNotice`]; `docs/re/e2ee.md` §13).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecurityNotice {
    /// End-to-end encryption was turned off. Sends wait until the user closes the notice.
    pub off: bool,
    /// People whose security key changed (the account's own id: one of its devices).
    pub changed: Vec<crate::UserId>,
    /// People with a new device that receives encrypted messages.
    pub added: Vec<crate::UserId>,
}

impl SecurityNotice {
    pub fn is_empty(&self) -> bool {
        !self.off && self.changed.is_empty() && self.added.is_empty()
    }
}

zalo_redact::redacted_debug!(struct SecurityNotice { off });

/// Where this device stands with the account's encrypted chats, and what setting it up is
/// doing ([`crate::ClientEvent::E2eeSetup`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct E2eeSetup {
    pub keys: SetupKeys,
    pub step: SetupStep,
}

impl E2eeSetup {
    /// Whether a request is under way: nothing more can be asked until it ends.
    pub fn busy(&self) -> bool {
        matches!(self.step, SetupStep::Sending | SetupStep::AskingPhone)
    }
}

/// The keys of this device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SetupKeys {
    /// Not known yet (no connection since sign-in).
    #[default]
    Unknown,
    None,
    /// Another device registered keys in this one's place.
    Replaced,
    Registered {
        since: Option<crate::Timestamp>,
        /// The account's other devices as Zalo listed them last (0 phone, 1 Web, 2 PC).
        devices: Vec<u32>,
    },
    /// The key store cannot be opened.
    Locked,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SetupStep {
    #[default]
    Idle,
    /// New keys are on their way to Zalo.
    Sending,
    /// Asking the phone to include this device (again).
    AskingPhone,
    /// Zalo has the keys; the phone has not answered yet.
    WaitingForPhone,
    Done,
    Failed(SetupProblem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupProblem {
    /// Not connected: nothing was sent.
    Offline,
    /// Zalo refused the keys, with this error code.
    Refused(i64),
    /// No answer to the keys: the next connection checks whether Zalo took them.
    NoAnswer,
    /// The keys cannot be kept safely on this device: nothing was sent.
    Storage,
    /// Zalo has the keys, but the request to the phone did not get through.
    Phone,
    /// Registered too often lately: not before this time.
    TooSoon(crate::Timestamp),
}

/// What the user asks for, after confirming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupCommand {
    /// Make keys for this device and register them with Zalo.
    Register,
    /// Ask the phone again, with the keys already registered.
    AskPhone,
}

/// Unencrypted messages remembered at most; the lowest ids (the oldest) go first.
pub const MAX_UNENCRYPTED: usize = 5000;

/// Whether `body` is something a person wrote or sent. System lines, calls, polls, tasks,
/// recalls and template cards (greetings, official accounts) are made by the server and are
/// never encrypted, so they are not marked.
fn from_a_person(body: &crate::MessageBody) -> bool {
    use crate::MessageBody as B;
    matches!(
        body,
        B::Text(_)
            | B::RichText(_)
            | B::Attachment(_)
            | B::Sticker(_)
            | B::Link(_)
            | B::Contact(_)
            | B::Location(_)
            | B::BankAccount(_)
    )
}

/// Zalo's member limit for an end-to-end encrypted group (`e2ee.group.max_members`).
pub const GROUP_MAX_MEMBERS: u32 = 10;

impl crate::State {
    /// Where setting this device up for encrypted chats stands.
    pub fn e2ee_setup(&self) -> &E2eeSetup {
        &self.e2ee_setup
    }

    /// The command for what the user confirmed, unless a request is already under way.
    pub fn start_e2ee_setup(&mut self, command: SetupCommand) -> Option<crate::Command> {
        if self.e2ee_setup.busy() || self.account().is_none() {
            return None;
        }
        self.e2ee_setup.step = match command {
            SetupCommand::Register => SetupStep::Sending,
            SetupCommand::AskPhone => SetupStep::AskingPhone,
        };
        Some(crate::Command::E2eeSetup(command))
    }

    /// The chat whose "turn encryption off?" question is open.
    pub fn e2ee_offer(&self) -> Option<&crate::ConvId> {
        self.e2ee_offer.as_ref()
    }

    /// The user's answer to that question: the command to send when they accept.
    pub fn answer_e2ee_offer(&mut self, accept: bool) -> Option<crate::Command> {
        let conv = self.e2ee_offer.take()?;
        accept.then_some(crate::Command::DisableE2ee(conv))
    }

    /// Whether message `id` of an encrypted chat came without encryption and is to be marked.
    pub fn not_encrypted(&self, id: Option<&crate::MsgId>, body: &crate::MessageBody) -> bool {
        id.is_some_and(|id| self.unencrypted.contains(id)) && from_a_person(body)
    }

    /// As [`Self::not_encrypted`], where only the id is at hand (a quote, a search hit).
    pub fn is_unencrypted(&self, id: &crate::MsgId) -> bool {
        self.unencrypted.contains(id)
    }

    pub(crate) fn mark_unencrypted(&mut self, msgs: Vec<crate::MsgId>) {
        self.unencrypted.extend(msgs);
        while self.unencrypted.len() > MAX_UNENCRYPTED {
            self.unencrypted.pop_first();
        }
    }

    /// The notice of `conv`, when there is something to tell.
    pub fn security_notice(&self, conv: &crate::ConvId) -> Option<&SecurityNotice> {
        self.e2ee_notices.get(conv)
    }

    pub(crate) fn set_security_notice(&mut self, conv: crate::ConvId, notice: SecurityNotice) {
        if notice.is_empty() {
            self.e2ee_notices.remove(&conv);
        } else {
            self.e2ee_notices.insert(conv, notice);
        }
    }

    /// The user closed the notice: the command to send. `saw_off`: what they closed said
    /// encryption was off, so they accept sending without it; else that part stays.
    pub fn acknowledge_security(
        &mut self,
        conv: &crate::ConvId,
        saw_off: bool,
    ) -> Option<crate::Command> {
        let notice = self.e2ee_notices.remove(conv)?;
        if notice.off && !saw_off {
            let kept = SecurityNotice {
                off: true,
                ..SecurityNotice::default()
            };
            self.e2ee_notices.insert(conv.clone(), kept);
        }
        Some(crate::Command::AcknowledgeSecurity {
            conv: conv.clone(),
            off: saw_off,
        })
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
    fn only_what_a_person_sent_is_marked_and_the_marks_are_bounded() {
        use crate::{MessageBody, MsgId};
        let mut s = State::new();
        let id = MsgId::new("1000000");
        s.apply(ClientEvent::Unencrypted {
            msgs: vec![id.clone()],
        });
        assert!(s.not_encrypted(Some(&id), &MessageBody::Text("a".into())));
        assert!(!s.not_encrypted(Some(&id), &MessageBody::Notice("joined".into())));
        assert!(!s.not_encrypted(Some(&id), &MessageBody::Recalled));
        assert!(!s.not_encrypted(None, &MessageBody::Text("a".into())));
        s.apply(ClientEvent::Unencrypted {
            msgs: (0..MAX_UNENCRYPTED)
                .map(|i| MsgId::new(format!("2{i:06}")))
                .collect(),
        });
        assert!(!s.not_encrypted(Some(&id), &MessageBody::Text("a".into())));
    }

    #[test]
    fn a_notice_is_closed_once() {
        let mut s = State::new();
        let conv = ConvId::new("u:42");
        s.apply(ClientEvent::E2eeNotice {
            conv: conv.clone(),
            notice: SecurityNotice {
                off: true,
                ..SecurityNotice::default()
            },
        });
        assert!(s.security_notice(&conv).is_some_and(|n| n.off));
        // Closed before "off" was shown: it keeps standing.
        assert!(s.acknowledge_security(&conv, false).is_some());
        assert!(s.security_notice(&conv).is_some_and(|n| n.off));
        assert_eq!(
            s.acknowledge_security(&conv, true),
            Some(crate::Command::AcknowledgeSecurity {
                conv: conv.clone(),
                off: true
            })
        );
        assert_eq!(s.acknowledge_security(&conv, true), None);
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

    #[test]
    fn encryption_state_does_not_pass_to_another_account() {
        let account = |id: &str| {
            ClientEvent::LoggedIn(crate::Account {
                user_id: crate::UserId::new(id),
                display_name: String::new(),
                phone: None,
                avatar_url: None,
            })
        };
        let mut s = State::new();
        s.apply(account("1"));
        assert!(s.start_e2ee_setup(SetupCommand::Register).is_some());
        assert_eq!(s.start_e2ee_setup(SetupCommand::Register), None);
        let conv = ConvId::new("u:2");
        s.apply(ClientEvent::E2eeStatus {
            conv: conv.clone(),
            status: Some(E2eeStatus::Ready),
        });
        s.apply(account("3"));
        assert_eq!(*s.e2ee_setup(), E2eeSetup::default());
        assert!(s.e2ee(&conv).is_none());
    }
}
