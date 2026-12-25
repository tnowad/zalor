//! A stored item as the model shows it.

use std::path::Path;

use zalor_model::outbox::{OutboxEntry, OutboxRow, OutboxState};
use zalor_model::{
    Attachment, AttachmentKind, ContactCard, ConvId, LocalId, MessageBody, ReplyQuote, RichText,
    Sticker, Timestamp, UserId,
};

use super::{Item, Saved};
use crate::real::stores::outbox_store::{Payload, QueuedFile};

fn text_body(text: &RichText, quote: Option<&zalor_model::Quote>) -> MessageBody {
    let shown = RichText {
        quote: quote.map(|q| ReplyQuote {
            sender: Some(q.owner.clone()),
            msg: Some(q.msg.clone()),
            text: q.preview.clone(),
            thumb_url: None,
        }),
        ..text.clone()
    };
    if shown.is_plain() && shown.quote.is_none() {
        MessageBody::Text(shown.text)
    } else {
        MessageBody::RichText(shown)
    }
}

fn file_body(file: &QueuedFile, kind: AttachmentKind, duration_ms: u32) -> MessageBody {
    // A photo's or video's name is the caption; a file's name is not one.
    let name = if kind == AttachmentKind::File {
        file.name.clone()
    } else {
        String::new()
    };
    MessageBody::Attachment(Attachment {
        kind,
        name,
        size: file.size,
        duration_ms,
        ..Attachment::default()
    })
}

fn bodies(item: &Item) -> Vec<OutboxRow> {
    let row = |id: u64, body| OutboxRow {
        local_id: LocalId(id),
        body,
    };
    let first = item.ids.first().copied().unwrap_or_default();
    let files = |files: &[QueuedFile], kind: fn(&QueuedFile) -> AttachmentKind| {
        files
            .iter()
            .map(|f| row(f.local_id, file_body(f, kind(f), 0)))
            .collect()
    };
    let body = match &item.payload {
        Payload::Text(text) => MessageBody::Text(text.clone()),
        Payload::Rich { text, quote, .. } => text_body(text, quote.as_ref()),
        Payload::Sticker { sticker, .. } => MessageBody::Sticker(Sticker {
            id: sticker.id,
            category: sticker.cate_id,
            url: sticker.url.clone(),
        }),
        Payload::Photos { files: f, .. } => {
            return files(f, |f| AttachmentKind::Image {
                width: f.width,
                height: f.height,
            });
        }
        Payload::Videos { files: f, .. } => {
            return files(f, |f| {
                // A HEIC picture or a 3GP comes this way too, to be cleaned: a file.
                let video = Path::new(&f.name).extension().is_some_and(|e| {
                    ["mp4", "mov", "m4v"]
                        .iter()
                        .any(|v| e.eq_ignore_ascii_case(v))
                });
                if video {
                    AttachmentKind::Video {
                        width: f.width,
                        height: f.height,
                    }
                } else {
                    AttachmentKind::File
                }
            });
        }
        Payload::Files(f) => return files(f, |_| AttachmentKind::File),
        Payload::Voice { file, duration_ms } => {
            file_body(file, AttachmentKind::Voice, *duration_ms)
        }
        Payload::ContactCard { contact } => MessageBody::Contact(ContactCard {
            user_id: Some(UserId::new(contact.as_str())),
            name: String::new(),
            avatar_url: None,
            detail: String::new(),
        }),
        Payload::BankCard(card) => MessageBody::BankAccount(card.clone()),
        Payload::Link { text, link } => MessageBody::Link(link.card(&text.text)),
        Payload::Gif(gif) => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Gif {
                width: gif.width,
                height: gif.height,
            },
            url: Some(gif.original_url.clone()).filter(|u| !u.is_empty()),
            thumb_url: Some(gif.normal_url.clone()).filter(|u| !u.is_empty()),
            ..Attachment::default()
        }),
    };
    vec![row(first, body)]
}

pub(super) fn entry(item: &Item) -> OutboxEntry {
    let editable = match &item.payload {
        Payload::Text(text) => Some((RichText::plain(text.clone()), None)),
        Payload::Rich { text, quote, .. } => Some((text.clone(), quote.clone())),
        _ => None,
    };
    OutboxEntry {
        conv: ConvId::new(item.conv.as_str()),
        queued_at: Timestamp(item.queued_at),
        state: match &item.state {
            Saved::Waiting => OutboxState::Waiting,
            Saved::Sending => OutboxState::Sending,
            Saved::Unconfirmed => OutboxState::Unconfirmed,
            Saved::Held => OutboxState::Held,
            Saved::AskTime(ttl_ms) => OutboxState::AskTime(*ttl_ms),
            Saved::Failed(reason) => OutboxState::Failed(reason.clone()),
        },
        rows: bodies(item),
        editable: editable.map(Box::new),
    }
}

/// `payload` without the file of `local_id` (it arrived).
pub(super) fn without(payload: &Payload, local_id: u64) -> Payload {
    let mut payload = payload.clone();
    if let Payload::Photos { files, .. } | Payload::Files(files) | Payload::Videos { files, .. } =
        &mut payload
    {
        files.retain(|f| f.local_id != local_id);
    }
    payload
}
