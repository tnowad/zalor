//! The attachment intents and events of [`State`] (`crate::attach`).

use super::State;
use crate::attach::{AttachCommand, AttachEvent, BankCard, MediaSource, OutgoingItem, Upload};
use crate::content::ContactCard;
use crate::domain::{Attachment, AttachmentKind, MessageBody};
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
        let card = ContactCard {
            user_id: Some(contact.clone()),
            name: self.display_name(contact).to_owned(),
            avatar_url: self.profile(contact).and_then(|p| p.avatar_url.clone()),
            detail: String::new(),
        };
        let local_id = self.insert_pending(conv, MessageBody::Contact(card), now)?;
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
        let body = MessageBody::BankAccount(card.clone());
        let local_id = self.insert_pending(conv, body, now)?;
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
            ..Attachment::default()
        });
        // Callers checked the account and the conversation.
        let local_id = self
            .insert_pending(conv, body, now)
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
}
