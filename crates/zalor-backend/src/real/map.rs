//! Pure conversions between zalo-client / zalo-realtime types and the app model.
//!
//! Conversation ids carry the thread kind (`g:<group id>`, `u:<user id>`) so that user and group
//! ids, which come from different number spaces, never collide in the model.

use std::time::{SystemTime, UNIX_EPOCH};
use zalor_ui::i18n::{t as translate, tf};

use base64::Engine as _;
use zalo_client::api::pins::{Topic, TopicParams};
use zalo_client::api::reaction_icons;
use zalo_client::api::unverified::Reaction;
use zalo_client::api::{GroupMsg, MeResp, Profile as ApiProfile, from_value_lenient};
use zalo_client::compose::{ChatRow, is_self};
use zalo_client::content::{self, Content};
use zalo_client::login::qr::QrCode;
use zalo_realtime::{ChatMessage, DisconnectReason, TerminalReason, ThreadKind};
use zalor_model::emoji_set::REACTION_EMOJI;
use zalor_model::{
    Account, Album, Attachment, AttachmentKind, CallOutcome, CallRecord, ChatTab, ContactCard,
    ConvId, Conversation, ConversationKind, IncomingMessage, LinkPreview, LocalId, Location,
    MessageBody, MsgId, PinnedMessage, Poll, Preview, Profile, QrImage, Reactions, ReplyQuote,
    RichText, SpecialChat, Sticker, Timestamp, Urgency, UserId,
};

/// What the UI shows when the server ends the realtime connection with cmd 3000.
pub const TAKEN_OVER: &str = "another Zalo Web/PC session took over";

/// Shown for a 1-1 chat with no synced history (Zalo's server keeps none for 1-1 chats).
pub const ONE_TO_ONE_HISTORY: &str = "Earlier messages of this chat are only on your phone. Use \
     \u{201c}Sync messages from phone\u{201d} to copy them here. New messages appear as they arrive.";

/// Shown when `getrecentv2` returns no messages and `isFiltered` 1: the server hides this group's
/// history from the account (the PC client stops there too).
pub const GROUP_HISTORY_HIDDEN: &str = "Zalo's server does not return this group's earlier \
     messages to this account. New messages appear here as they arrive.";

/// Shown when `getrecentv2` returns no messages without saying why.
pub const GROUP_HISTORY_EMPTY: &str = "Zalo's server returned no earlier messages for this group. \
     New messages appear here as they arrive.";

pub fn now() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp(ms)
}

/// [`now`] as unsigned milliseconds, the form the on-disk caches take.
pub(super) fn now_ms() -> u64 {
    u64::try_from(now().millis()).unwrap_or(0)
}

pub fn conv_id(kind: ThreadKind, id: &str) -> ConvId {
    match kind {
        ThreadKind::Group => ConvId::new(format!("g:{id}")),
        ThreadKind::User => ConvId::new(format!("u:{id}")),
    }
}

/// The thread kind and Zalo id of a conversation id made by [`conv_id`].
pub fn parse_conv(conv: &ConvId) -> Option<(ThreadKind, &str)> {
    let s = conv.as_str();
    if let Some(id) = s.strip_prefix("g:") {
        Some((ThreadKind::Group, id))
    } else {
        s.strip_prefix("u:").map(|id| (ThreadKind::User, id))
    }
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

/// The sender as the model sees it: the account's own uid for `"0"`.
pub fn sender(uid: &str, self_uid: &str) -> UserId {
    if is_self(uid, self_uid) {
        UserId::new(self_uid)
    } else {
        UserId::new(uid)
    }
}

/// A message in the `groupMsgs[]` shape (history, `get-last-msgs`, cmd 521, and 1-1 by
/// assumption). The `cliMsgId` is passed on only for own messages, where it is the `local_id` of
/// an optimistic send; a foreign client id could collide with one.
pub fn incoming(m: &GroupMsg, self_uid: &str) -> IncomingMessage {
    incoming_named(m, self_uid, &|_| None)
}

/// [`incoming`], with `names` for the users a system line mentions without naming them.
pub fn incoming_named(m: &GroupMsg, self_uid: &str, names: content::Names<'_>) -> IncomingMessage {
    let mine = is_self(m.uid_from.as_str(), self_uid);
    super::vanish::note(m);
    IncomingMessage {
        server_id: MsgId::new(m.msg_id.as_str()),
        local_id: if mine {
            m.cli_msg_id.as_u64().filter(|id| *id != 0).map(LocalId)
        } else {
            None
        },
        sender: sender(m.uid_from.as_str(), self_uid),
        ts: m
            .ts_ms()
            .and_then(|t| i64::try_from(t).ok())
            .map_or_else(now, Timestamp),
        body: body_named(m, mine, names),
        reactions: Reactions::default(),
    }
}

fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn media(kind: AttachmentKind, m: content::Media) -> Attachment {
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
/// mentions ([`super::composer::rich_text`]) and the quote of a reply. A call log's direction comes from who sent it (`mine`).
#[cfg(test)]
pub fn body(m: &GroupMsg, mine: bool) -> MessageBody {
    body_named(m, mine, &|_| None)
}

/// `names`, but the account's own messages name their sender "You" (PC `STR_YOU`) in the lines
/// they make ("You voted in the poll: ...").
fn own_name<'a>(
    m: &'a GroupMsg,
    mine: bool,
    names: content::Names<'a>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |uid: &str| {
        if mine && (uid == m.uid_from.as_str() || uid == "0") {
            Some("You".to_owned())
        } else {
            names(uid)
        }
    }
}

/// A `chat.todo` line that carries its task: a card; without a readable task, an empty line.
fn task_body(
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
        task: super::todo::task_of(&t, None),
    }))
}

/// The sender's "Important" / "Urgent" mark (`specialMsgType`).
fn urgency_of(m: &GroupMsg) -> Option<Urgency> {
    m.extra
        .get("specialMsgType")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .and_then(Urgency::from_wire)
}

/// Puts the mark on the bodies that show one: text and photos.
fn mark(body: &mut MessageBody, urgency: Option<Urgency>) {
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
    let parsed = content::parse_named(m, &own);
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
            let mut rich = super::composer::rich_text(m).unwrap_or_else(|| RichText::plain(text));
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
            event,
            poll_id,
        }),
        Content::Todo(t) => MessageBody::Todo(t),
        Content::Task { action, item } => task_body(action, &item, &own),
        Content::Template(t) => {
            MessageBody::Template(Box::new(template(birthday(m, mine, t, &own))))
        }
        Content::Notice(t) => MessageBody::Notice(t),
        Content::Recalled => MessageBody::Recalled,
        Content::Unsupported { msg_type } => MessageBody::Unsupported { msg_type },
    };
    mark(&mut body, urgency);
    if let MessageBody::Template(t) = &mut body {
        t.quick_replies = quick_replies;
    }
    body
}

/// A birthday e-card says whose birthday it is and offers to greet them (PC
/// `STR_ECARD_BIRTHDAY_TODAY`). In a 1-1 chat the card is about the other side.
fn birthday(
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
fn template(t: zalo_client::content::Template) -> zalor_model::Template {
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

fn card_action(a: zalo_client::content::CardAction) -> zalor_model::CardAction {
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

/// The item of a realtime message as a [`GroupMsg`] (the same shape, verified for groups).
pub fn group_msg(m: &ChatMessage) -> GroupMsg {
    let mut g: GroupMsg = from_value_lenient(m.raw.clone()).unwrap_or_default();
    // The typed fields are normalised (ids as strings); prefer them.
    g.msg_id = m.msg_id.as_str().into();
    g.cli_msg_id = m.cli_msg_id.as_str().into();
    g.uid_from = m.uid_from.as_str().into();
    if g.msg_type.is_empty() {
        g.msg_type.clone_from(&m.msg_type);
    }
    if let Some(ts) = m.ts {
        g.ts = ts.to_string().into();
    }
    g
}

/// A chat-list row as a model conversation. A row without a message gets no preview, only its
/// activity time.
pub fn conversation(row: &ChatRow) -> Conversation {
    let (kind, thread) = if row.group {
        (
            ConversationKind::Group {
                member_count: row.members.and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
            },
            ThreadKind::Group,
        )
    } else {
        (
            ConversationKind::Direct {
                peer: UserId::new(&row.id),
            },
            ThreadKind::User,
        )
    };
    let mut c = Conversation::new(conv_id(thread, &row.id), kind, &row.name);
    c.avatar_url = non_empty(&row.avatar);
    c.special = if row.send_to_me {
        SpecialChat::MyCloud
    } else if let Some(verified) = row.official {
        SpecialChat::Official { verified }
    } else {
        SpecialChat::None
    };
    if let Some(ts) = row.ts.and_then(|t| i64::try_from(t).ok()) {
        c.last_activity = Timestamp(ts);
        if row.has_message() {
            c.last_message = Some(Preview {
                sender: UserId::new(if row.from_uid.is_empty() {
                    &row.id
                } else {
                    &row.from_uid
                }),
                text: row.preview.lines().next().unwrap_or_default().to_owned(),
                ts: Timestamp(ts),
            });
        }
    }
    c.unread = row
        .unread
        .and_then(|n| u32::try_from(n.max(0)).ok())
        .unwrap_or(0);
    c.marked_unread = row.marked_unread;
    c.pin_ts = row.pin_ts.and_then(|p| i64::try_from(p).ok());
    c.tab = if row.other_tab {
        ChatTab::Other
    } else {
        ChatTab::Focused
    };
    c.stranger = row.stranger;
    c
}

pub fn profile(p: &ApiProfile) -> Profile {
    Profile {
        user_id: UserId::new(p.user_id.as_str()),
        display_name: p.name().to_owned(),
        avatar_url: non_empty(&p.avatar),
    }
}

/// The signed-in account from `me-v2` (the uid alone when it failed).
pub fn account(uid: &str, me: Option<&MeResp>) -> Account {
    let p = me.map(|m| &m.profile);
    Account {
        user_id: UserId::new(uid),
        display_name: p
            .map(ApiProfile::name)
            .filter(|n| !n.is_empty() && *n != uid)
            .unwrap_or(uid)
            .to_owned(),
        phone: p.and_then(|p| non_empty(p.phone_number.as_str())),
        avatar_url: p.and_then(|p| non_empty(&p.avatar)),
    }
}

/// The QR code for the login screen: the server's PNG when it sent one, else the payload drawn as
/// a module matrix.
pub fn qr_image(code: &QrCode) -> Result<QrImage, String> {
    if let Some(png) = code
        .image_base64
        .as_deref()
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
    {
        return Ok(QrImage::Png(png));
    }
    let content = code
        .content
        .as_deref()
        .ok_or("the server sent no usable QR image")?;
    let qr = qrcode::QrCode::new(content.as_bytes()).map_err(|e| format!("QR payload: {e}"))?;
    Ok(QrImage::Modules {
        size: qr.width(),
        dark: qr
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    })
}

/// The text for a terminal realtime reason; `None` for a shutdown we asked for.
pub fn terminal_text(reason: &TerminalReason) -> Option<String> {
    Some(match reason {
        TerminalReason::Shutdown => return None,
        TerminalReason::SessionTakenOver => TAKEN_OVER.to_owned(),
        TerminalReason::ServerClosed { code, .. } => {
            format!("the server closed the realtime connection (code {code}); sign in again")
        }
        TerminalReason::RetriesExhausted { last } => {
            format!("could not reconnect to Zalo ({})", disconnect_text(last))
        }
        TerminalReason::SessionExpired => "your session has expired; log in again".to_owned(),
        other => format!("realtime stopped: {other:?}"),
    })
}

fn disconnect_text(reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::Connect(e) | DisconnectReason::Io(e) => e.clone(),
        DisconnectReason::HttpStatus(s) => format!("HTTP {s}"),
        other => format!("{other:?}"),
    }
}

/// A reaction (`rIcon`, with its `rType` for icons sent as a number only) as the model's emoji.
/// `None` means the reactions were taken back (`rType` -1 or an empty icon).
pub fn reaction_emoji(icon: &str, r_type: Option<i64>) -> Option<String> {
    let icon = match icon {
        _ if r_type == Some(reaction_icons::REMOVE_TYPE) => return None,
        "" => reaction_icons::icon(r_type?)?,
        icon => icon,
    };
    let emoji = REACTION_EMOJI
        .iter()
        .find(|(i, _)| *i == icon)
        .map_or(icon, |(_, e)| *e);
    Some(emoji.to_owned())
}

/// The reaction to send for a model emoji (or a raw icon text the model shows as it is).
pub fn reaction_for(emoji: &str) -> Option<Reaction> {
    let icon = REACTION_EMOJI
        .iter()
        .find(|(_, e)| *e == emoji)
        .map_or(emoji, |(i, _)| *i);
    Reaction::from_icon(icon)
}

/// One line for a pinned topic's message: its text, or the kind of content.
fn pin_preview(p: &TopicParams) -> String {
    use zalo_client::api::pins::cli_msg_type as t;
    let title = p.title.lines().next().unwrap_or_default().trim();
    let with = |kind: &str| {
        if title.is_empty() {
            kind.to_owned()
        } else {
            format!("{kind} {title}")
        }
    };
    match p.msg_type.as_i64() {
        Some(t::PHOTO | t::DOODLE) => with("[Photo]"),
        Some(t::GIF) => "[GIF]".to_owned(),
        Some(t::STICKER) => "[Sticker]".to_owned(),
        Some(t::VIDEO) => with("[Video]"),
        Some(t::VOICE) => "[Voice message]".to_owned(),
        Some(t::FILE) => with("[File]"),
        Some(t::LOCATION) => with("[Location]"),
        Some(t::LINK | t::CONTACT) => with("[Link]"),
        _ if title.is_empty() => "[Message]".to_owned(),
        _ => title.to_owned(),
    }
}

/// A board topic as a pinned message; `None` for notes, polls and reminders.
pub fn pinned(topic: &Topic, self_uid: &str) -> Option<PinnedMessage> {
    if !topic.is_message() {
        return None;
    }
    let p = topic.params.as_ref()?;
    let creator = topic.creator_id.as_str();
    Some(PinnedMessage {
        msg: MsgId::new(p.global_msg_id.as_str()),
        sender: if p.sender_uid.is_empty() {
            UserId::new("")
        } else {
            sender(p.sender_uid.as_str(), self_uid)
        },
        sender_name: p.sender_name.clone(),
        preview: pin_preview(p),
        ts: Timestamp(0),
        pinned_at: Timestamp(topic.create_time.as_i64().unwrap_or(0)),
        pinned_by: (!creator.is_empty() && creator != "0").then(|| sender(creator, self_uid)),
    })
}

/// The pinned message for `m` when the server's answer does not describe it.
pub fn pinned_from_message(m: &GroupMsg, self_uid: &str) -> PinnedMessage {
    let (params, _) = TopicParams::for_message(m, self_uid);
    PinnedMessage {
        msg: MsgId::new(m.msg_id.as_str()),
        sender: sender(m.uid_from.as_str(), self_uid),
        sender_name: m.d_name.clone(),
        preview: pin_preview(&params),
        ts: m
            .ts_ms()
            .and_then(|t| i64::try_from(t).ok())
            .map_or(Timestamp(0), Timestamp),
        pinned_at: now(),
        pinned_by: Some(UserId::new(self_uid)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn conv_ids_round_trip() {
        let g = conv_id(ThreadKind::Group, "123");
        assert_eq!(g.as_str(), "g:123");
        assert_eq!(parse_conv(&g), Some((ThreadKind::Group, "123")));
        assert_eq!(
            parse_conv(&conv_id(ThreadKind::User, "9")),
            Some((ThreadKind::User, "9"))
        );
        assert_eq!(parse_conv(&ConvId::new("lan")), None);
    }

    #[test]
    fn own_messages_keep_their_client_id() {
        let m: GroupMsg = from_value_lenient(json!({
            "msgId": "77", "cliMsgId": "1700000000123", "uidFrom": "0", "idTo": "5",
            "msgType": "webchat", "content": "hi", "ts": "1700000000200"
        }))
        .unwrap();
        let i = incoming(&m, "me");
        assert_eq!(i.local_id, Some(LocalId(1_700_000_000_123)));
        assert_eq!(i.sender, UserId::new("me"));
        assert_eq!(i.ts, Timestamp(1_700_000_000_200));
        let mut other = m.clone();
        other.uid_from = "42".into();
        assert_eq!(incoming(&other, "me").local_id, None);
        let mut photo = m;
        photo.content = json!({"title": "ảnh", "href": "https://p.test/jxl/a.jxl",
            "params": "{\"width\":4,\"height\":3,\"group_layout_id\":9,\"is_group_layout\":1,\
                       \"id_in_group\":1,\"total_item_in_group\":2}"});
        photo.msg_type = "chat.photo".into();
        assert_eq!(
            incoming(&photo, "me").body,
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 4,
                    height: 3
                },
                name: "ảnh".into(),
                url: Some("https://p.test/jpg/a.jpg".into()),
                album: Some(Album {
                    id: "9".into(),
                    index: 1,
                    total: 2
                }),
                ..Attachment::default()
            })
        );
    }

    /// A poll notice names its actor; the account's own read "You" (PC `STR_YOU`).
    #[test]
    fn poll_notices_name_the_actor() {
        let m = from_value_lenient::<GroupMsg>(json!({
            "msgId": "1", "uidFrom": "42", "msgType": "group.poll", "ts": "1",
            "content": {"action": "vote", "params": {"pollId": "5", "question": "Địa điểm",
                "msg": {"en": "%1$s voted in the poll: %2$s"}}},
        }))
        .unwrap();
        let line = |mine, name: &str| {
            let names = |_: &str| Some(name.to_owned());
            match body_named(&m, mine, &names) {
                MessageBody::Poll(p) => (p.event.unwrap_or_default(), p.poll_id),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            line(true, "Lan"),
            ("You voted in the poll: Địa điểm".into(), Some(5))
        );
        assert_eq!(
            line(false, "Lan"),
            ("Lan voted in the poll: Địa điểm".into(), Some(5))
        );
    }

    /// Every content type maps to its model body; quotes and spans make rich text, and a call
    /// log's direction follows the sender.
    #[test]
    fn content_types_map_to_bodies() {
        let msg = |msg_type: &str, content: serde_json::Value, extra: serde_json::Value| {
            let mut v = json!({"msgId": "1", "uidFrom": "42", "msgType": msg_type,
                "content": content, "ts": "1"});
            if let (serde_json::Value::Object(o), serde_json::Value::Object(e)) = (&mut v, extra) {
                o.extend(e);
            }
            from_value_lenient::<GroupMsg>(v).unwrap()
        };
        let none = json!({});
        assert_eq!(
            body(&msg("webchat", json!("hi"), none.clone()), false),
            MessageBody::Text("hi".into())
        );
        let reply = msg(
            "webchat",
            json!("ok"),
            json!({"quote": {"ownerId": "7", "globalMsgId": "5", "msg": "trước"}}),
        );
        let MessageBody::RichText(r) = body(&reply, false) else {
            panic!("a reply is rich text")
        };
        assert_eq!(
            r.quote.map(|q| (q.sender, q.msg, q.text)),
            Some((
                Some(UserId::new("7")),
                Some(MsgId::new("5")),
                "trước".to_owned()
            ))
        );
        let video = msg(
            "chat.video.msg",
            json!({"href": "https://v.test/a", "thumb": "https://v.test/a.jpg",
                   "params": "{\"duration\":3000,\"video_width\":640,\"video_height\":360}"}),
            none.clone(),
        );
        let MessageBody::Attachment(a) = body(&video, false) else {
            panic!("a video is an attachment")
        };
        assert_eq!(
            a.kind,
            AttachmentKind::Video {
                width: 640,
                height: 360
            }
        );
        assert_eq!(
            (a.duration_ms, a.preview_url()),
            (3000, Some("https://v.test/a.jpg"))
        );
        let voice = msg(
            "chat.voice",
            json!({"href": "https://v.test/b"}),
            none.clone(),
        );
        assert!(matches!(
            body(&voice, false),
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Voice,
                ..
            })
        ));
        let missed = msg(
            "chat.recommended",
            json!({"action": "recommened.misscall", "params": "{\"calltype\":1}"}),
            none.clone(),
        );
        assert!(matches!(
            body(&missed, false),
            MessageBody::Call(CallRecord {
                outcome: CallOutcome::Missed,
                video: true,
                outgoing: false,
                ..
            })
        ));
        assert!(matches!(
            body(&missed, true),
            MessageBody::Call(CallRecord {
                outcome: CallOutcome::NoAnswer,
                outgoing: true,
                ..
            })
        ));
        assert_eq!(
            body(
                &msg("chat.undo", json!({"globalMsgId": 1}), none.clone()),
                false
            ),
            MessageBody::Recalled
        );
        assert_eq!(
            body(&msg("chat.mystery", json!({"x": 1}), none), false),
            MessageBody::Unsupported {
                msg_type: "chat.mystery".into()
            }
        );
    }

    /// Rows without a message get no preview; pin, tab, stranger and mark carry over.
    #[test]
    fn rows_become_conversations() {
        let mut row = zalo_client::compose::empty_row(false, "42", "Cloud");
        row.ts = Some(1_700_000_000_000);
        row.pin_ts = Some(3);
        row.other_tab = true;
        row.stranger = true;
        row.marked_unread = true;
        let c = conversation(&row);
        assert_eq!(c.last_message, None);
        assert_eq!(c.last_activity, Timestamp(1_700_000_000_000));
        assert_eq!(c.pin_ts, Some(3));
        assert_eq!(c.tab, ChatTab::Other);
        assert!(c.stranger && c.marked_unread);
        row.preview = "[Image]".into();
        row.from_uid = "7".into();
        let c = conversation(&row);
        let p = c.last_message.unwrap();
        assert_eq!((p.sender.as_str(), p.text.as_str()), ("7", "[Image]"));
    }

    /// Typed bodies preview as labels in the chat list, not raw `msgType` tags.
    #[test]
    fn bodies_preview_as_labels() {
        let m = |kind: &str, content: serde_json::Value| -> GroupMsg {
            from_value_lenient(json!({"msgType": kind, "content": content})).unwrap()
        };
        let sticker = body(&m("chat.sticker", json!({"id": 5, "catId": 2})), false);
        assert_eq!(sticker.preview_text(), "[Sticker]");
        let file = body(
            &m(
                "share.file",
                json!({"title": "a.pdf", "params": "{\"fileSize\":\"12\"}"}),
            ),
            false,
        );
        assert_eq!(file.preview_text(), "[File] a.pdf");
    }

    #[test]
    fn qr_png_or_payload() {
        let code = QrCode {
            image_base64: Some("iVBORw0KGgo=".into()),
            content: None,
            token_id: String::new(),
            expires_in: Duration::from_mins(3),
        };
        assert_eq!(
            qr_image(&code).unwrap(),
            QrImage::Png(b"\x89PNG\r\n\x1a\n".to_vec())
        );
        let code = QrCode {
            image_base64: None,
            content: Some("http://zaloapp.com/qr/l?tk=x".into()),
            ..code
        };
        let QrImage::Modules { size, dark } = qr_image(&code).unwrap() else {
            panic!("expected modules")
        };
        assert_eq!(dark.len(), size * size);
    }

    #[test]
    fn reaction_table_matches_zalo() {
        // The palette comes first, in Zalo's order, and every icon is one Zalo knows.
        let palette: Vec<&str> = REACTION_EMOJI.iter().take(6).map(|(i, _)| *i).collect();
        let official: Vec<&str> = reaction_icons::PALETTE.iter().map(|(i, _)| *i).collect();
        assert_eq!(palette, official);
        for (icon, emoji) in REACTION_EMOJI {
            assert!(reaction_icons::r_type(icon).is_some(), "{icon}");
            assert_eq!(emoji.chars().count(), 1, "{emoji:?}");
            // Each emoji sends back the icon it came from.
            assert_eq!(reaction_for(emoji).unwrap().icon, *icon, "{emoji}");
        }
        // The extended picker's other icons are all ones Zalo takes.
        for icon in zalor_model::emoji_set::EXTRA_REACTIONS {
            assert_eq!(reaction_for(icon).unwrap().icon, *icon);
        }
        assert_eq!(reaction_for("👍").unwrap().r_type, 3);
        // An icon with no emoji is shown, and sent back, as its text.
        assert_eq!(reaction_emoji(":-dig", Some(42)).as_deref(), Some(":-dig"));
        assert_eq!(reaction_for(":-dig").unwrap().r_type, 42);
        assert!(reaction_for("🦀").is_none());
        // An icon sent as its number only.
        assert_eq!(reaction_emoji("", Some(3)).as_deref(), Some("👍"));
        assert_eq!(reaction_emoji("/-strong", Some(-1)), None);
    }

    #[test]
    fn pinned_topics_become_pins() {
        let topic: Topic = from_value_lenient(json!({
            "id": "t1", "type": 2, "creatorId": "0", "createTime": 5,
            "params": "{\"global_msg_id\":\"9\",\"senderUid\":\"0\",\"senderName\":\"Me\",\"title\":\"cap\",\"msg_type\":32}"
        }))
        .unwrap();
        let pin = pinned(&topic, "me").unwrap();
        assert_eq!(pin.msg, MsgId::new("9"));
        assert_eq!(pin.sender, UserId::new("me"));
        assert_eq!(pin.preview, "[Photo] cap");
        assert_eq!(pin.pinned_at, Timestamp(5));
        assert_eq!(pin.pinned_by, None);
        let note: Topic =
            from_value_lenient(json!({"id": "n", "type": 0, "params": "{\"title\":\"x\"}"}))
                .unwrap();
        assert!(pinned(&note, "me").is_none());
        let m: GroupMsg = from_value_lenient(json!({
            "msgId": "77", "cliMsgId": "1", "uidFrom": "42", "dName": "An",
            "msgType": "chat.sticker", "content": {"id": 1}, "ts": "1700000000200"
        }))
        .unwrap();
        let pin = pinned_from_message(&m, "me");
        assert_eq!(
            (pin.preview.as_str(), pin.ts),
            ("[Sticker]", Timestamp(1_700_000_000_200))
        );
    }

    #[test]
    fn terminal_texts() {
        assert_eq!(
            terminal_text(&TerminalReason::SessionTakenOver).as_deref(),
            Some(TAKEN_OVER)
        );
        assert_eq!(terminal_text(&TerminalReason::Shutdown), None);
        assert_eq!(reaction_emoji("/-heart", Some(5)).as_deref(), Some("❤"));
        assert_eq!(reaction_emoji("", Some(-1)), None);
    }
}

#[cfg(test)]
mod birthday_tests {
    use super::*;

    #[test]
    fn a_birthday_card_names_who_and_offers_a_greeting() {
        let m: GroupMsg = from_value_lenient(serde_json::json!({
            "msgType": "chat.ecard", "uidFrom": "0", "idTo": "g",
            "content": {"type": 1, "title": "x", "params": {"descInfo": [{"uid": "7"}]}}
        }))
        .unwrap_or_default();
        let MessageBody::Template(t) =
            body_named(&m, false, &|u| (u == "7").then(|| "Lan".to_owned()))
        else {
            panic!("a card");
        };
        assert!(t.header.is_some_and(|h| h.title.contains("Lan")));
        assert_eq!(t.buttons[0].url.as_deref(), Some(zalor_ui::GREET_URL));
    }
}

#[cfg(test)]
mod card_action_tests {
    use super::*;

    #[test]
    fn a_text_with_quick_replies_keeps_its_chips() {
        let m: GroupMsg = from_value_lenient(serde_json::json!({
            "msgType": "webchat",
            "content": "Chào bạn",
            "quickReply": [
                {"title": "Giá", "actionType": "action.query.show", "actionData": "#gia"}
            ],
        }))
        .unwrap();
        let body = body(&m, false);
        assert_eq!(
            body.quick_replies(),
            [zalor_model::QuickReply {
                title: "Giá".into(),
                action: zalor_model::CardAction::Send(vec!["#gia".into()]),
            }]
        );
    }

    #[test]
    fn an_oa_row_and_button_carry_their_actions() {
        let m: GroupMsg = from_value_lenient(serde_json::json!({
            "msgType": "chat.list.action",
            "content": [
                {"type": "l.a.header.only", "title": "T", "action": "action.query.show",
                 "params": "{\"data\":\"#a\"}"},
                {"type": "l.a.child.full", "title": "C", "action": "action.open.phone",
                 "params": "{\"data\":{\"phoneNumber\":\"19001000\"}}"},
            ],
        }))
        .unwrap();
        let MessageBody::Template(t) = body(&m, false) else {
            panic!("a card");
        };
        assert_eq!(
            t.header.unwrap().action,
            Some(zalor_model::CardAction::Send(vec!["#a".into()]))
        );
        assert_eq!(
            t.rows[0].action,
            Some(zalor_model::CardAction::Call("19001000".into()))
        );
    }
}
