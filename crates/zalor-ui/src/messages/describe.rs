//! Messages and chat rows in words, for a screen reader. Built only when one asks: callers
//! keep these inside a `widget_info` closure.

use zalor_model::{
    AttachmentKind, ConvId, DeliveryStatus, Message, MessageBody, State, format_duration,
    urgency::Urgency,
};

use crate::i18n::{t, tf};
use crate::time_fmt;

/// A screen reader is given this much of a long message; the rest is behind "Show more".
const MOST_CHARS: usize = 1000;

fn cut(text: &str) -> String {
    match text.char_indices().nth(MOST_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// "label, detail", or the label alone.
fn with(label: &str, detail: &str) -> String {
    if detail.trim().is_empty() {
        label.to_owned()
    } else {
        format!("{label}, {}", cut(detail.trim()))
    }
}

fn duration(label: &str, ms: u32) -> String {
    if ms == 0 {
        label.to_owned()
    } else {
        format!("{label}, {}", format_duration(ms / 1000))
    }
}

/// What a message is: its words, or what kind of thing it is and what names it.
pub(crate) fn body(body: &MessageBody) -> String {
    match body {
        MessageBody::Text(text) => cut(text),
        MessageBody::RichText(r) => cut(&r.text),
        MessageBody::Attachment(a) => {
            let caption = a.caption().unwrap_or_default();
            match a.kind {
                AttachmentKind::Image { .. } => with(t("common.photo"), caption),
                AttachmentKind::Video { .. } => {
                    with(&duration(t("preview.video"), a.duration_ms), caption)
                }
                AttachmentKind::Gif { .. } => t("preview.gif").to_owned(),
                AttachmentKind::Voice => duration(t("parts.voice_message"), a.duration_ms),
                AttachmentKind::File if a.folder => with(t("parts.folder"), a.title()),
                AttachmentKind::File => with(t("parts.file"), &a.name),
            }
        }
        MessageBody::Sticker(_) => t("preview.sticker").to_owned(),
        MessageBody::Link(l) if !l.text.trim().is_empty() => cut(&l.text),
        MessageBody::Link(l) => with(
            t("a11y.link"),
            if l.title.is_empty() { &l.url } else { &l.title },
        ),
        MessageBody::Contact(c) => with(t("parts.contact_card"), &c.name),
        MessageBody::Location(l) => with(t("parts.location"), &l.label),
        MessageBody::Poll(p) if p.event.is_none() => with(t("parts.poll"), &p.question),
        MessageBody::Todo(text) => with(t("preview.todo"), text),
        MessageBody::Task(c) => with(t("preview.todo"), &c.task.content),
        MessageBody::BankAccount(b) => with(t("parts.bank_account"), &b.bank_name),
        other => {
            let (_, text) = crate::chat_list::preview_parts(&other.preview_text());
            cut(&text)
        }
    }
}

fn status(status: &DeliveryStatus) -> &'static str {
    match status {
        DeliveryStatus::Pending => t("receipt.sending"),
        DeliveryStatus::Sent => t("receipt.sent"),
        DeliveryStatus::Delivered => t("receipt.received"),
        DeliveryStatus::Seen => t("receipt.seen"),
        DeliveryStatus::Failed { .. } => t("receipt.failed"),
    }
}

/// Who sent `m`, as a screen reader should say it.
pub(crate) fn sender(state: &State, m: &Message) -> String {
    if m.outgoing {
        t("chats.you").to_owned()
    } else {
        state.display_name(&m.sender).to_owned()
    }
}

/// One row of the message log in one sentence: who, when, what, and what happened to it.
/// `photos` is how many pictures the row's grid shows.
pub(crate) fn message(state: &State, conv: &ConvId, m: &Message, photos: usize) -> String {
    if m.body.is_notice() {
        return body(&m.body);
    }
    let mut what = body(&m.body);
    if photos > 1 {
        what = format!(
            "{}, {what}",
            tf("a11y.photos", &[("n", &photos.to_string())])
        );
    }
    let mut parts = vec![sender(state, m), time_fmt::clock(m.ts)];
    if let Some(urgency) = m.body.urgency() {
        parts.push(
            t(match urgency {
                Urgency::Urgent => "urgency.urgent",
                Urgency::Important => "urgency.important",
            })
            .to_owned(),
        );
    }
    if let Some(quote) = crate::message_parts::quote_of(&m.body) {
        parts.push(tf("a11y.reply_to", &[("text", &cut(&quote.text))]));
    }
    parts.push(what);
    if state.not_encrypted(m.server_id.as_ref(), &m.body) && state.conversation(conv).is_some() {
        parts.push(t("e2ee.plain_mark").to_owned());
    }
    let reactions = m.reactions.total();
    if reactions > 0 {
        parts.push(tf("a11y.reactions", &[("n", &reactions.to_string())]));
    }
    if m.outgoing {
        parts.push(status(&m.status).to_owned());
    }
    parts.join(", ")
}
