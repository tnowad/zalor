//! A forward into an encrypted chat: the message is sent again, encrypted for that chat, by
//! its kind (`docs/re/message-actions.md`). Media is downloaded (and decrypted, when it came
//! from an encrypted chat) to a temporary folder and goes through the usual encrypted send.
//! **Unverified against Zalo.**

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::GroupMsg;
use zalo_client::api::upload::Dest;
use zalo_e2ee::outgoing::{Forward, GifFields, LinkFields};
use zalo_realtime::ThreadKind;
use zalor_model::{ClientEvent, ConvId, IncomingMessage, MsgId, Reactions, UserId};

use super::super::attach::{Resend, resend};
use super::super::e2ee::{attach, contact, group};
use super::super::files::{fetch_into, safe_name};
use super::{Live, map};

/// The kind of `m` cannot be sent encrypted.
fn cannot() -> String {
    zalor_ui::i18n::t("err.e2ee_forward_kind").to_owned()
}

/// The content field `key` as text.
fn text<'a>(m: &'a GroupMsg, key: &str) -> &'a str {
    m.content
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The JSON object a content field holds as text.
fn object(m: &GroupMsg, key: &str) -> Value {
    match m.content.get(key) {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
        Some(v) => v.clone(),
        None => Value::Null,
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}

fn int(m: &GroupMsg, key: &str) -> i64 {
    m.content
        .get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or_default()
}

/// Downloads the message's media and sends it to `conv` as a new attachment.
async fn media<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    m: &GroupMsg,
    kind: Resend,
) -> Result<String, String> {
    let url = text(m, "href");
    if url.is_empty() {
        return Err(cannot());
    }
    let name = match kind {
        Resend::Photo => "photo.jpg".to_owned(),
        Resend::Voice => "voice.m4a".to_owned(),
        Resend::Video => "video.mp4".to_owned(),
        Resend::File => safe_name(text(m, "title")),
    };
    std::fs::create_dir_all(&live.passing).map_err(|e| format!("cannot write the file: {e}"))?;
    // A folder of its own, so the file keeps its name; removed with what is in it. What a
    // killed process leaves of a decrypted file goes at sign-out or the next start.
    let dir = tempfile::Builder::new()
        .prefix(".forward-")
        .tempdir_in(&live.passing)
        .map_err(|e| format!("cannot write the file: {e}"))?;
    let got = fetch_into(live, url, dir.path(), &|_, _| {}).await?;
    let path = dir.path().join(name);
    got.persist(&path)
        .map_err(|e| format!("cannot write the file: {e}"))?;
    resend(live, conv, &path, kind).await
}

/// A contact card or a link card.
async fn card<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    m: &GroupMsg,
    client_id: i64,
) -> Result<MsgId, String> {
    match text(m, "action") {
        "recommened.user" | "recommend.user" => {
            let info = object(m, "description");
            if info.get("gUid").and_then(Value::as_str).is_some() {
                let what = Forward::Contact {
                    title: text(m, "title").to_owned(),
                    thumb: text(m, "thumb").to_owned(),
                    info: info.to_string(),
                    href: text(m, "href").to_owned(),
                };
                attach::send_forward(live, dest, client_id, what).await
            } else {
                // The card names a uid of this account: look the person up again.
                let uid = match m.content.get("params") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => return Err(cannot()),
                };
                let qr = info["qrCodeUrl"].as_str().unwrap_or_default();
                contact::send(live, dest, client_id, &uid, qr).await
            }
        }
        "recommened.link" | "" if !text(m, "href").is_empty() => {
            let href = text(m, "href").to_owned();
            let params = object(m, "params");
            let src = url::Url::parse(&href)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default();
            let link = LinkFields {
                msg: href.clone(),
                src,
                title: text(m, "title").to_owned(),
                desc: text(m, "description").to_owned(),
                thumb: text(m, "thumb").to_owned(),
                params: if params.is_object() {
                    params.to_string()
                } else {
                    "{}".to_owned()
                },
                kind: params["type"].as_i64().unwrap_or_default(),
                href,
            };
            attach::send_link(live, dest, client_id, link).await
        }
        _ => Err(cannot()),
    }
}

async fn send<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    m: &GroupMsg,
    client_id: i64,
) -> Result<MsgId, String> {
    let (kind, id) = map::parse_conv(conv).ok_or_else(cannot)?;
    let dest = Dest {
        group: kind == ThreadKind::Group,
        id: id.to_owned(),
    };
    match m.msg_type.as_str() {
        "chat.photo" | "chat.photo.2" | "chat.doodle" => {
            return media(live, conv, m, Resend::Photo).await.map(MsgId::new);
        }
        "share.file" => return media(live, conv, m, Resend::File).await.map(MsgId::new),
        "chat.video.msg" => return media(live, conv, m, Resend::Video).await.map(MsgId::new),
        "chat.voice" => return media(live, conv, m, Resend::Voice).await.map(MsgId::new),
        "chat.sticker" => {
            let numbers = (int(m, "id"), int(m, "catId"), int(m, "type"));
            if numbers.0 == 0 {
                return Err(cannot());
            }
            if dest.group {
                group::send_sticker(live, &dest.id, client_id, numbers).await
            } else {
                let (id, cate, kind) = numbers;
                attach::send_sticker(live, &dest.id, client_id, id, cate, kind).await
            }
        }
        "chat.gif" => {
            let params = object(m, "params");
            let size = |k: &str| {
                params
                    .get(k)
                    .and_then(number)
                    .and_then(|n| format!("{n:.0}").parse().ok())
                    .unwrap_or(0)
            };
            let gif = GifFields {
                href: text(m, "href").to_owned(),
                thumb: text(m, "thumb").to_owned(),
                width: size("width"),
                height: size("height"),
                source: zalor_model::gif::SOURCE_CHATBAR,
            };
            attach::send_gif(live, &dest, client_id, gif).await
        }
        "chat.location.new" => {
            let params = object(m, "params");
            let at = |k: &str| params.get(k).and_then(number).ok_or_else(cannot);
            let what = Forward::Location {
                desc: text(m, "description").to_owned(),
                title: text(m, "title").to_owned(),
                lat: at("latitude")?,
                lon: at("longitude")?,
            };
            attach::send_forward(live, &dest, client_id, what).await
        }
        "chat.recommended" | "chat.link" => card(live, &dest, m, client_id).await,
        _ => Err(cannot()),
    }
}

/// Forwards `source` (not a plain text) to the encrypted chat `conv`, adding the row as our
/// own message.
pub(super) async fn forward<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    source: &GroupMsg,
    drop_caption: bool,
) -> Result<(), String> {
    let now = map::now();
    let sent = send(live, conv, source, now.millis()).await?;
    let body = live.to_incoming(source).body;
    // The row disappears with the chat's setting, like the copy that was sent.
    if let Some((kind, id)) = map::parse_conv(conv) {
        super::vanish::note(&GroupMsg {
            msg_id: zalo_client::api::NumStr::new(sent.as_str()),
            ttl: live.ttl_of(kind, id),
            ..GroupMsg::default()
        });
    }
    live.emit(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: IncomingMessage {
            server_id: sent,
            local_id: None,
            sender: UserId::new(live.uid.as_str()),
            ts: now,
            body,
            reactions: Reactions::default(),
        },
    });
    // A photo's or video's caption follows as a text of its own.
    let caption = text(source, "title");
    let captioned =
        source.msg_type.starts_with("chat.photo") || source.msg_type == "chat.video.msg";
    // Its failure is not the forward's: the media is there, and a forward done again would
    // send it twice.
    if !drop_caption
        && captioned
        && !caption.is_empty()
        && let Err(reason) = super::super::e2ee::send_text_to(live, conv, caption).await
    {
        live.emit(ClientEvent::CaptionFailed {
            conv: conv.clone(),
            text: caption.to_owned(),
            reason,
            at: map::now(),
        });
    }
    Ok(())
}
