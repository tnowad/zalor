//! Message bodies: from a wire message to what the model shows.

use super::{
    Album, Attachment, AttachmentKind, CallOutcome, CallRecord, ContactCard, Content, GroupMsg,
    LinkPreview, Live, Location, MessageBody, MsgId, Poll, ReplyQuote, RichText, Sticker, Urgency,
    UserId, content, tf, translate,
};

pub(super) fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub(super) fn media(kind: AttachmentKind, m: content::Media) -> Attachment {
    Attachment {
        kind,
        name: m.caption,
        size: m.size,
        url: opt(m.url),
        thumb_url: opt(m.thumb),
        full_url: opt(m.hd),
        duration_ms: m.duration_ms,
        folder: false,
        album: m.album.map(|a| Album {
            id: a.id,
            index: a.index,
            total: a.total,
        }),
        urgency: None,
    }
}

/// The model body of a message: its typed content ([`content::parse`]), formatted text and
/// mentions ([`super::super::composer::rich_text`]) and the quote of a reply. A call log's direction comes from who sent it (`mine`).
#[cfg(test)]
pub fn body(m: &GroupMsg, mine: bool) -> MessageBody {
    body_named(m, mine, &|_| None)
}

/// `names`, but the account's own messages name their sender "You" (PC `STR_YOU`, in the
/// window's language) in the lines they make ("You voted in the poll: ...").
pub(super) fn own_name<'a>(
    m: &'a GroupMsg,
    mine: bool,
    names: content::Names<'a>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |uid: &str| {
        if mine && (uid == m.uid_from.as_str() || uid == "0") {
            Some(zalor_ui::i18n::t("event.you").to_owned())
        } else {
            names(uid)
        }
    }
}

/// A `chat.todo` line that carries its task: a card; without a readable task, an empty line.
pub(super) fn task_body(
    action: String,
    item: &serde_json::Value,
    names: &dyn Fn(&str) -> Option<String>,
) -> MessageBody {
    let Some(t) = zalo_client::api::todo::TodoItem::from_value(item) else {
        return MessageBody::Todo(String::new());
    };
    MessageBody::Task(Box::new(zalor_model::TaskCard {
        action,
        names: t
            .assignees
            .iter()
            .map(|a| names(&a.user_id).unwrap_or_default())
            .collect(),
        task: super::super::todo::task_of(&t, None),
    }))
}

/// The sender's "Important" / "Urgent" mark (`specialMsgType`).
pub(super) fn urgency_of(m: &GroupMsg) -> Option<Urgency> {
    m.extra
        .get("specialMsgType")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .and_then(Urgency::from_wire)
}

/// Puts the mark on the bodies that show one: text and photos.
pub(super) fn mark(body: &mut MessageBody, urgency: Option<Urgency>) {
    match body {
        MessageBody::RichText(r) => r.urgency = urgency,
        MessageBody::Attachment(a) if matches!(a.kind, AttachmentKind::Image { .. }) => {
            a.urgency = urgency;
        }
        _ => {}
    }
}

/// `body`, with `names` for the users a system line mentions without naming them.
#[expect(clippy::too_many_lines, reason = "one arm per kind of content")]
pub fn body_named(m: &GroupMsg, mine: bool, names: content::Names<'_>) -> MessageBody {
    let own = own_name(m, mine, names);
    // The server's sentences for cards follow the app's language as they are now.
    let code = zalor_ui::i18n::language().code();
    let parsed = content::with_language(code, || content::parse_named(m, &own));
    let quote = parsed.quote.map(|q| ReplyQuote {
        sender: opt(q.owner).map(UserId::new),
        msg: opt(q.msg_id).map(MsgId::new),
        text: q.text,
        thumb_url: opt(q.thumb),
    });
    let urgency = urgency_of(m);
    let quick_replies: Vec<zalor_model::QuickReply> = parsed
        .quick_replies
        .into_iter()
        .map(|r| zalor_model::QuickReply {
            title: r.title,
            action: card_action(r.action),
        })
        .collect();
    let mut body = match parsed.content {
        // Styles and mentions come from the composer's parser (it keeps list and indent lines
        // and UTF-16 offsets, as message_job draws them); the quote from content::parse.
        Content::Text { text, .. } => {
            let mut rich =
                super::super::composer::rich_text(m).unwrap_or_else(|| RichText::plain(text));
            rich.quote = quote;
            rich.quick_replies.clone_from(&quick_replies);
            if rich.is_plain()
                && rich.quote.is_none()
                && urgency.is_none()
                && quick_replies.is_empty()
            {
                MessageBody::Text(rich.text)
            } else {
                MessageBody::RichText(rich)
            }
        }
        Content::Photo(p) => {
            let (width, height) = (p.width, p.height);
            MessageBody::Attachment(media(AttachmentKind::Image { width, height }, p))
        }
        Content::Video(v) => {
            let (width, height) = (v.width, v.height);
            let mut a = media(AttachmentKind::Video { width, height }, v);
            if a.name.is_empty() {
                "video.mp4".clone_into(&mut a.name);
            }
            MessageBody::Attachment(a)
        }
        Content::Gif(g) => {
            let (width, height) = (g.width, g.height);
            MessageBody::Attachment(media(AttachmentKind::Gif { width, height }, g))
        }
        Content::Voice(v) => {
            let mut a = media(AttachmentKind::Voice, v);
            "voice.m4a".clone_into(&mut a.name);
            MessageBody::Attachment(a)
        }
        Content::File(f) => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: f.name,
            size: f.size,
            url: opt(f.url),
            thumb_url: opt(f.thumb),
            folder: f.folder,
            ..Attachment::default()
        }),
        Content::Sticker(s) => MessageBody::Sticker(Sticker {
            id: s.id,
            category: s.cat_id,
            url: opt(s.url),
        }),
        Content::Link(l) => MessageBody::Link(LinkPreview {
            url: l.url,
            title: l.title,
            description: l.description,
            thumb_url: opt(l.thumb),
            site: l.site,
            sticker_pack: (l.sticker_pack != 0).then_some(l.sticker_pack),
            text: l.text,
        }),
        Content::Contact(c) => MessageBody::Contact(ContactCard {
            user_id: opt(c.uid).map(UserId::new),
            name: c.name,
            avatar_url: opt(c.avatar),
            detail: c.detail,
        }),
        Content::Location(l) => MessageBody::Location(Location {
            lat: l.lat,
            lng: l.lng,
            label: l.label,
            address: l.address,
            thumb_url: opt(l.thumb),
            live: l.live.then(|| Live {
                ended_at: None,
                update_of: l.update_of.map(MsgId::new),
            }),
        }),
        Content::Call(c) => MessageBody::Call(CallRecord {
            outgoing: mine,
            video: c.video,
            outcome: match (c.missed, mine) {
                (false, _) => CallOutcome::Completed,
                (true, false) => CallOutcome::Missed,
                (true, true) => CallOutcome::NoAnswer,
            },
            duration_s: c.duration_s,
        }),
        Content::Poll {
            question,
            event,
            poll_id,
        } => MessageBody::Poll(Poll {
            question,
            event: event.map(|line| {
                system_line_of(m, mine, names)
                    .unwrap_or_else(|| zalor_model::system_line::plain(&line))
            }),
            poll_id,
        }),
        Content::Todo(t) => MessageBody::Todo(t),
        Content::Task { action, item } => task_body(action, &item, &own),
        Content::Template(t) => {
            MessageBody::Template(Box::new(template(birthday(m, mine, t, &own))))
        }
        Content::Notice(t) => MessageBody::Notice(
            system_line_of(m, mine, names).unwrap_or_else(|| zalor_model::system_line::plain(&t)),
        ),
        Content::Recalled => MessageBody::Recalled,
        Content::Unsupported { msg_type } => MessageBody::Unsupported { msg_type },
    };
    mark(&mut body, urgency);
    if let MessageBody::Template(t) = &mut body {
        t.quick_replies = quick_replies;
    }
    body
}

/// The system line or poll notice of `m` in both of the server's languages, with the account
/// as a word that is put in when the line is shown.
fn system_line_of(m: &GroupMsg, mine: bool, names: content::Names<'_>) -> Option<String> {
    let actor = move |uid: &str| {
        if mine && (uid == m.uid_from.as_str() || uid == "0") {
            Some(zalor_model::system_line::token("chats.you"))
        } else {
            names(uid)
        }
    };
    let line = |code| {
        content::with_language(code, || match content::parse_named(m, &actor).content {
            Content::Notice(line) => Some(line),
            Content::Poll { event, .. } => event,
            _ => None,
        })
    };
    Some(zalor_ui::system_line::bilingual(&line("en")?, &line("vi")?))
}

/// A birthday e-card says whose birthday it is and offers to greet them (PC
/// `STR_ECARD_BIRTHDAY_TODAY`). In a 1-1 chat the card is about the other side.
pub(super) fn birthday(
    m: &GroupMsg,
    mine: bool,
    mut t: zalo_client::content::Template,
    names: content::Names<'_>,
) -> zalo_client::content::Template {
    let Some(uid) = t.birthday.clone() else {
        return t;
    };
    let uid = if !uid.is_empty() {
        uid
    } else if mine {
        m.id_to.to_string()
    } else {
        m.uid_from.to_string()
    };
    if let (Some(name), Some(header)) = (names(&uid), t.header.as_mut()) {
        header.title = tf("birthday.today", &[("name", &name)]);
    }
    t.buttons = vec![zalo_client::content::TemplateButton {
        label: translate("birthday.send").to_owned(),
        url: zalor_ui::GREET_URL.to_owned(),
        action: None,
    }];
    t
}

/// A parsed template as the model's.
pub(super) fn template(t: zalo_client::content::Template) -> zalor_model::Template {
    use zalo_client::content::TemplateKind as K;
    use zalor_model::{TemplateButton, TemplateItem, TemplateKind};
    let item = |i: zalo_client::content::TemplateItem| TemplateItem {
        title: i.title,
        description: i.description,
        thumb_url: opt(i.thumb),
        url: opt(i.url),
        action: i.action.map(card_action),
    };
    zalor_model::Template {
        kind: match t.kind {
            K::OaList => TemplateKind::OaList,
            K::Ecard => TemplateKind::Ecard,
            K::Widget => TemplateKind::Widget,
            K::Generic => TemplateKind::Generic,
        },
        header: t.header.map(item),
        rows: t.rows.into_iter().map(item).collect(),
        buttons: t
            .buttons
            .into_iter()
            .map(|b| TemplateButton {
                label: b.label,
                url: opt(b.url),
                action: b.action.map(card_action),
            })
            .collect(),
        avatar_url: opt(t.avatar),
        preview: t.preview,
        data_url: opt(t.data_url),
        quick_replies: Vec::new(),
    }
}

pub(super) fn card_action(a: zalo_client::content::CardAction) -> zalor_model::CardAction {
    use zalo_client::content::CardAction as C;
    use zalor_model::CardAction as M;
    match a {
        C::Open(url) => M::Open(url),
        C::Send(texts) => M::Send(texts),
        C::Copy(text) => M::Copy(text),
        C::Profile(id) => M::Profile(UserId::new(id)),
        C::Chat(id) => M::Chat(UserId::new(id)),
        C::Call(number) => M::Call(number),
        C::Sms { number, body } => M::Sms { number, body },
    }
}
