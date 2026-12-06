//! Pure conversions between zalo-client / zalo-realtime types and the app model.
//!
//! Conversation ids carry the thread kind (`g:<group id>`, `u:<user id>`) so that user and group
//! ids, which come from different number spaces, never collide in the model.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use zalo_client::api::{GroupMsg, MeResp, Profile as ApiProfile, from_value_lenient};
use zalo_client::compose::{ChatRow, is_self};
use zalo_client::content::{self, Content, SpanStyle};
use zalo_client::login::qr::QrCode;
use zalo_realtime::{ChatMessage, DisconnectReason, TerminalReason, ThreadKind};
use zalor_model::{
    Account, Album, Attachment, AttachmentKind, CallOutcome, CallRecord, ChatTab, ContactCard,
    ConvId, Conversation, ConversationKind, IncomingMessage, LinkPreview, LocalId, Location,
    MessageBody, MsgId, Poll, Preview, Profile, QrImage, Quote, RichText, Sticker, TextSpan,
    TextStyle, Timestamp, UserId,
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
    let mine = is_self(m.uid_from.as_str(), self_uid);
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
        body: body(m, mine),
        reactions: Vec::new(),
    }
}

fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn span(s: content::Span) -> TextSpan {
    TextSpan {
        start: s.start,
        len: s.len,
        style: match s.style {
            SpanStyle::Bold => TextStyle::Bold,
            SpanStyle::Italic => TextStyle::Italic,
            SpanStyle::Underline => TextStyle::Underline,
            SpanStyle::Strike => TextStyle::Strike,
            SpanStyle::Color(c) => TextStyle::Color(c),
            SpanStyle::Size(s) => TextStyle::Size(s),
            SpanStyle::Mention(uid) => TextStyle::Mention(uid.map(UserId::new)),
        },
    }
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
        album: m.album.map(|a| Album {
            id: a.id,
            index: a.index,
            total: a.total,
        }),
    }
}

/// The model body of a message: its typed content ([`content::parse`]), with the quote of a
/// reply. A call log's direction comes from who sent it (`mine`).
pub fn body(m: &GroupMsg, mine: bool) -> MessageBody {
    let parsed = content::parse(m);
    let quote = parsed.quote.map(|q| Quote {
        sender: opt(q.owner).map(UserId::new),
        msg: opt(q.msg_id).map(MsgId::new),
        text: q.text,
        thumb_url: opt(q.thumb),
    });
    match parsed.content {
        Content::Text { text, spans } if spans.is_empty() && quote.is_none() => {
            MessageBody::Text(text)
        }
        Content::Text { text, spans } => MessageBody::Rich(RichText {
            text,
            spans: spans.into_iter().map(span).collect(),
            quote,
        }),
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
        Content::Poll { question, event } => MessageBody::Poll(Poll { question, event }),
        Content::Todo(t) => MessageBody::Todo(t),
        Content::Notice(t) => MessageBody::Notice(t),
        Content::Recalled => MessageBody::Recalled,
        Content::Unsupported { msg_type } => MessageBody::Unsupported { msg_type },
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

/// A Zalo reaction icon as an emoji. The icon strings are zca-js's `Reactions` (unverified on the
/// wire); others are shown as they are. Empty means the reaction was removed.
pub fn reaction_emoji(icon: &str) -> Option<String> {
    let emoji = match icon {
        "" => return None,
        "/-heart" => "❤",
        "/-strong" => "👍",
        ":>" => "😆",
        ":o" => "😮",
        ":-((" => "😢",
        ":-h" => "😡",
        "/-ok" => "👌",
        "/-rose" => "🌹",
        other => other,
    };
    Some(emoji.to_owned())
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
        let MessageBody::Rich(r) = body(&reply, false) else {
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
    fn terminal_texts() {
        assert_eq!(
            terminal_text(&TerminalReason::SessionTakenOver).as_deref(),
            Some(TAKEN_OVER)
        );
        assert_eq!(terminal_text(&TerminalReason::Shutdown), None);
        assert_eq!(reaction_emoji("/-heart").as_deref(), Some("❤"));
        assert_eq!(reaction_emoji(""), None);
    }
}
