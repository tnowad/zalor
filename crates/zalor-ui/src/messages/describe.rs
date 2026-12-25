//! Messages and chat rows in words, for a screen reader. Built only when one asks: callers
//! keep these inside a `widget_info` closure.

use std::borrow::Cow;

use zalor_model::{
    AttachmentKind, ConvId, DeliveryStatus, Message, MessageBody, State, urgency::Urgency,
};

use crate::i18n::{t, tf};
use crate::time_fmt;

/// A screen reader is given this much of a long message; the rest is behind "Show more".
const MOST_CHARS: usize = 1000;

/// The most of a name or a quoted line that is said.
const MOST_NAME: usize = 100;

fn cut_to(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

fn cut(text: &str) -> String {
    cut_to(text, MOST_CHARS)
}

/// Characters that show nothing and change how what is around them is read or listed. The
/// joiners (U+200C, U+200D) stay: emoji and some scripts are built with them.
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Text from others as it may be handed to another program: line breaks kept, other control
/// characters as spaces, nothing unseen.
pub(crate) fn plain(text: &str) -> Cow<'_, str> {
    let odd = |c: char| unseen(c) || (c.is_control() && c != '\n');
    if !text.contains(odd) {
        return Cow::Borrowed(text);
    }
    let kept = text.chars().filter(|c| !unseen(*c));
    Cow::Owned(kept.map(|c| if odd(c) { ' ' } else { c }).collect())
}

/// A name or a title someone else chose, short enough to be listened to.
pub(crate) fn name(text: &str) -> String {
    let one_line = plain(text).replace('\n', " ");
    cut_to(one_line.trim(), MOST_NAME)
}

/// [`plain`] for every name and description of the tree, whatever screen made it. What is
/// typed in a field stays as it is.
pub(crate) fn clean_tree(update: &mut egui::accesskit::TreeUpdate) {
    for (_, node) in &mut update.nodes {
        if let Some(Cow::Owned(label)) = node.label().map(plain) {
            node.set_label(label);
        }
        if let Some(Cow::Owned(said)) = node.description().map(plain) {
            node.set_description(said);
        }
        if node.role() == egui::Role::Label
            && let Some(Cow::Owned(value)) = node.value().map(plain)
        {
            node.set_value(value);
        }
    }
}

/// A length of time in words: "0:12" is read as a time of day, or digit by digit.
fn spoken_duration(secs: u32) -> String {
    let count = |n: u32, one: &'static str, many: &'static str| {
        tf(if n == 1 { one } else { many }, &[("n", &n.to_string())])
    };
    let (m, s) = (secs / 60, secs % 60);
    let mut parts = Vec::new();
    if m > 0 {
        parts.push(count(m, "a11y.minute", "a11y.minutes"));
    }
    if s > 0 || m == 0 {
        parts.push(count(s, "a11y.second", "a11y.seconds"));
    }
    parts.join(" ")
}

/// "1 reaction", "3 reactions".
pub(crate) fn reactions(n: u64) -> String {
    let key = if n == 1 {
        "a11y.reaction"
    } else {
        "a11y.reactions"
    };
    tf(key, &[("n", &n.to_string())])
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
        format!("{label}, {}", spoken_duration(ms / 1000))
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
        name(state.display_name(&m.sender))
    }
}

/// One row of the message log in one sentence: who, when, what, and what happened to it.
/// `photos` is how many pictures the row's grid shows.
pub(crate) fn message(state: &State, conv: &ConvId, m: &Message, photos: usize) -> String {
    if m.body.is_notice() {
        return plain(&body(&m.body)).into_owned();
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
        // The line the quote's block shows, not all that was quoted.
        let line = quote.text.lines().next().unwrap_or_default();
        parts.push(tf("a11y.reply_to", &[("text", &cut_to(line, MOST_NAME))]));
    }
    parts.push(what);
    if state.not_encrypted(m.server_id.as_ref(), &m.body) && state.conversation(conv).is_some() {
        parts.push(t("e2ee.plain_mark").to_owned());
    }
    let count = m.reactions.total();
    if count > 0 {
        parts.push(reactions(u64::from(count)));
    }
    if m.outgoing {
        parts.push(status(&m.status).to_owned());
    }
    plain(&parts.join(", ")).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unseen_characters_and_endless_names_are_not_passed_on() {
        assert_eq!(plain("a\u{202e}b\u{7}c\nd\u{200b}"), "ab c\nd");
        // Emoji built with joiners stay whole.
        assert_eq!(plain("👩\u{200d}💻"), "👩\u{200d}💻");
        assert_eq!(name("\u{2066}Lan\n\u{2069}"), "Lan");
        assert_eq!(name(&"á".repeat(5000)).chars().count(), MOST_NAME + 1);
    }

    #[test]
    fn lengths_are_said_in_words() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(spoken_duration(1), "1 second");
            assert_eq!(spoken_duration(60), "1 minute");
            assert_eq!(spoken_duration(125), "2 minutes 5 seconds");
            assert_eq!(reactions(1), "1 reaction");
        });
        crate::i18n::with_lang(crate::i18n::Lang::Vi, || {
            assert_eq!(spoken_duration(65), "1 phút 5 giây");
        });
    }
}
