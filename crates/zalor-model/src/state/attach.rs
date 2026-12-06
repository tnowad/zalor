//! The attachment intents and events of [`State`] (`crate::attach`).

use super::State;
use crate::attach::{AttachCommand, AttachEvent, BankCard, MediaSource, OutgoingItem, Upload};
use crate::domain::{Attachment, AttachmentKind, DeliveryStatus, Message, MessageBody};
use crate::event::{ClientEvent, Command};
use crate::ids::{ConvId, LocalId, Timestamp, UserId};

/// A photo picked for sending: where it is, its size in bytes and, when known, its pixel size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedPhoto {
    pub source: MediaSource,
    pub size: u64,
    pub dimensions: Option<(u32, u32)>,
}

impl State {
    /// Uploads in flight for `conv`, oldest first (the composer's progress chips).
    pub fn uploads(&self, conv: &ConvId) -> impl Iterator<Item = &Upload> {
        let conv = conv.clone();
        self.uploads.values().filter(move |u| u.conv == conv)
    }

    /// The bank list, once loaded ([`AttachCommand::LoadBanks`]).
    pub fn banks(&self) -> &[crate::attach::Bank] {
        &self.banks
    }

    /// Asks for the bank list unless it is loaded.
    pub fn load_banks(&self) -> Option<Command> {
        self.banks
            .is_empty()
            .then_some(Command::Attach(AttachCommand::LoadBanks))
    }

    /// Sends `photos` to `conv` (an album when there are two or more). Adds one pending image
    /// message and one upload chip per photo. `None` when signed out, `conv` is unknown or
    /// nothing was picked.
    pub fn send_photos(
        &mut self,
        conv: &ConvId,
        photos: Vec<PickedPhoto>,
        hd: bool,
        now: Timestamp,
    ) -> Option<Command> {
        if photos.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let mut items = Vec::with_capacity(photos.len());
        for p in photos {
            let (width, height) = p.dimensions.unwrap_or((0, 0));
            let item = self.start_upload(
                conv,
                p.source,
                p.size,
                AttachmentKind::Image { width, height },
                now,
            );
            items.push(item);
        }
        Some(Command::Attach(AttachCommand::SendPhotos {
            conv: conv.clone(),
            items,
            hd,
        }))
    }

    /// Sends each of `files` (source, size in bytes) to `conv` as a file message.
    pub fn send_files(
        &mut self,
        conv: &ConvId,
        files: Vec<(MediaSource, u64)>,
        now: Timestamp,
    ) -> Option<Command> {
        if files.is_empty() || !self.conversations.contains_key(conv) {
            return None;
        }
        self.account()?;
        let items = files
            .into_iter()
            .map(|(source, size)| self.start_upload(conv, source, size, AttachmentKind::File, now))
            .collect();
        Some(Command::Attach(AttachCommand::SendFiles {
            conv: conv.clone(),
            items,
        }))
    }

    /// Sends the name card of `contact` to `conv`.
    pub fn send_contact_card(
        &mut self,
        conv: &ConvId,
        contact: &UserId,
        now: Timestamp,
    ) -> Option<Command> {
        let text = format!("[Contact] {}", self.display_name(contact));
        let local_id = self.add_pending(conv, MessageBody::Text(text), now)?;
        Some(Command::Attach(AttachCommand::SendContactCard {
            conv: conv.clone(),
            local_id,
            contact: contact.clone(),
        }))
    }

    /// Sends `card` to `conv` as the official bank card.
    pub fn send_bank_card(
        &mut self,
        conv: &ConvId,
        card: BankCard,
        now: Timestamp,
    ) -> Option<Command> {
        if card.bin.is_empty() || card.account_number.is_empty() {
            return None;
        }
        let text = format!(
            "[Bank account] {} · {} · {}",
            card.bank_name, card.account_number, card.holder
        );
        let local_id = self.add_pending(conv, MessageBody::Text(text), now)?;
        Some(Command::Attach(AttachCommand::SendBankCard {
            conv: conv.clone(),
            local_id,
            card,
        }))
    }

    /// Cancels the upload `local_id`; its chip stays until the client reports the failure.
    pub fn cancel_upload(&self, local_id: LocalId) -> Option<Command> {
        self.uploads
            .contains_key(&local_id)
            .then_some(Command::Attach(AttachCommand::Cancel { local_id }))
    }

    /// The attachment events of [`State::apply`].
    pub(super) fn apply_attach(&mut self, event: AttachEvent) {
        match event {
            AttachEvent::Progress {
                conv: _,
                local_id,
                sent,
                total,
            } => {
                if let Some(u) = self.uploads.get_mut(&local_id) {
                    u.sent = sent;
                    u.total = total;
                }
            }
            AttachEvent::BanksLoaded(banks) => self.banks = banks,
        }
    }

    /// An ack or failure ends the upload of that local id.
    pub(super) fn end_upload(&mut self, event: &ClientEvent) {
        if let ClientEvent::SendAcked { local_id, .. } | ClientEvent::SendFailed { local_id, .. } =
            event
        {
            self.uploads.remove(local_id);
        }
    }

    fn start_upload(
        &mut self,
        conv: &ConvId,
        source: MediaSource,
        size: u64,
        kind: AttachmentKind,
        now: Timestamp,
    ) -> OutgoingItem {
        let name = source.name();
        let body = MessageBody::Attachment(Attachment {
            kind,
            name: name.clone(),
            size,
            url: None,
        });
        // Callers checked the account and the conversation.
        let local_id = self
            .add_pending(conv, body, now)
            .unwrap_or_else(|| self.next_local_id(now));
        self.uploads.insert(
            local_id,
            Upload {
                conv: conv.clone(),
                local_id,
                name,
                sent: 0,
                total: size,
            },
        );
        OutgoingItem {
            local_id,
            source,
            size,
        }
    }

    /// Adds an own pending message to `conv` and returns its local id.
    fn add_pending(&mut self, conv: &ConvId, body: MessageBody, now: Timestamp) -> Option<LocalId> {
        if !self.conversations.contains_key(conv) {
            return None;
        }
        let me = self.account()?.user_id.clone();
        let local_id = self.next_local_id(now);
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: Some(local_id),
            server_id: None,
            sender: me,
            outgoing: true,
            ts: now,
            body,
            status: DeliveryStatus::Pending,
            reactions: Vec::new(),
            rev: 0,
        };
        self.touch_preview(conv, &message);
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        Some(local_id)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::domain::{Account, Conversation, ConversationKind};
    use crate::ids::MsgId;

    fn state() -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("u1");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Alice",
        )]));
        (s, conv)
    }

    fn photo(name: &str) -> PickedPhoto {
        PickedPhoto {
            source: MediaSource::Path(PathBuf::from(format!("/tmp/{name}"))),
            size: 100,
            dimensions: Some((40, 30)),
        }
    }

    #[test]
    fn photos_become_pending_images_with_chips_until_acked() {
        let (mut s, conv) = state();
        let Some(Command::Attach(AttachCommand::SendPhotos { items, hd, .. })) = s.send_photos(
            &conv,
            vec![photo("a.jpg"), photo("b.png")],
            false,
            Timestamp(1000),
        ) else {
            panic!("no command");
        };
        assert!(!hd);
        assert_eq!(items.len(), 2);
        assert!(items[0].local_id < items[1].local_id);
        let chips: Vec<_> = s.uploads(&conv).map(|u| u.name.clone()).collect();
        assert_eq!(chips, ["a.jpg", "b.png"]);

        s.apply(ClientEvent::Attach(AttachEvent::Progress {
            conv: conv.clone(),
            local_id: items[0].local_id,
            sent: 50,
            total: 100,
        }));
        let first = s.uploads(&conv).next().unwrap();
        assert!((first.fraction() - 0.5).abs() < f32::EPSILON);

        s.apply(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id: items[0].local_id,
            server_id: MsgId::new("9"),
            ts: Timestamp(1001),
        });
        s.apply(ClientEvent::SendFailed {
            conv: conv.clone(),
            local_id: items[1].local_id,
            reason: "cancelled".into(),
        });
        assert_eq!(s.uploads(&conv).count(), 0);
        assert!(s.cancel_upload(items[1].local_id).is_none());
    }

    #[test]
    fn cancel_and_empty_picks() {
        let (mut s, conv) = state();
        assert!(
            s.send_photos(&conv, Vec::new(), false, Timestamp(1))
                .is_none()
        );
        assert!(
            s.send_files(
                &ConvId::new("nope"),
                vec![(photo("x").source, 1)],
                Timestamp(1)
            )
            .is_none()
        );
        let Some(Command::Attach(AttachCommand::SendFiles { items, .. })) =
            s.send_files(&conv, vec![(photo("x.pdf").source, 5)], Timestamp(2))
        else {
            panic!()
        };
        assert_eq!(
            s.cancel_upload(items[0].local_id),
            Some(Command::Attach(AttachCommand::Cancel {
                local_id: items[0].local_id
            }))
        );
    }

    #[test]
    fn cards_add_a_pending_line() {
        let (mut s, conv) = state();
        assert!(
            s.send_bank_card(&conv, BankCard::default(), Timestamp(5))
                .is_none()
        );
        let card = BankCard {
            bin: "970436".into(),
            bank_name: "Vietcombank".into(),
            account_number: "0123".into(),
            holder: "NGUYEN VAN A".into(),
        };
        let Some(Command::Attach(AttachCommand::SendBankCard { card: sent, .. })) =
            s.send_bank_card(&conv, card.clone(), Timestamp(5))
        else {
            panic!()
        };
        assert_eq!(sent, card);
        let Some(Command::Attach(AttachCommand::SendContactCard { contact, .. })) =
            s.send_contact_card(&conv, &UserId::new("42"), Timestamp(6))
        else {
            panic!()
        };
        assert_eq!(contact.as_str(), "42");
        assert_eq!(s.uploads(&conv).count(), 0);
        assert_eq!(
            s.load_banks(),
            Some(Command::Attach(AttachCommand::LoadBanks))
        );
        s.apply(ClientEvent::Attach(AttachEvent::BanksLoaded(vec![
            crate::attach::Bank::default(),
        ])));
        assert!(s.load_banks().is_none());
    }
}
