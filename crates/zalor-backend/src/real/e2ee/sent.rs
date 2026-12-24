//! What this computer sends encrypted is remembered in the shape a received message has: its
//! echo is dropped ("sender chain"), so nothing else would tell a forward or a pin what the
//! message holds.

use serde_json::{Value, json};
use zalo_client::api::{GroupMsg, NumStr};

use zalo_client::api::upload::Dest;
use zalo_e2ee::outgoing::{FileFields, Forward, GifFields, LinkFields, PhotoFields};
use zalo_realtime::ThreadKind;
use zalor_model::MsgId;

use super::{Live, Transport, map};

fn remember<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    msg_type: &str,
    content: Value,
) {
    let kind = if dest.group {
        ThreadKind::Group
    } else {
        ThreadKind::User
    };
    let message = GroupMsg {
        msg_id: NumStr::new(id.as_str()),
        cli_msg_id: NumStr::new(client_id.to_string()),
        msg_type: msg_type.to_owned(),
        uid_from: NumStr::new(live.uid.as_str()),
        id_to: NumStr::new(dest.id.as_str()),
        content,
        ..GroupMsg::default()
    };
    live.know(&map::conv_id(kind, &dest.id), [&message]);
}

pub(super) fn text<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    text: &str,
) {
    remember(live, dest, id, client_id, "webchat", json!(text));
}

pub(super) fn photo<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    p: &PhotoFields,
) {
    let params = json!({"hd": p.hd_url, "width": p.width, "height": p.height}).to_string();
    let content = json!({"href": p.normal_url, "thumb": p.thumb_url, "title": p.desc,
        "params": params});
    remember(live, dest, id, p.client_id, "chat.photo", content);
}

pub(super) fn file<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    f: &FileFields,
) {
    let ext = std::path::Path::new(&f.file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let params =
        json!({"fileSize": f.size, "checksum": f.checksum, "fileExt": ext, "fType": 1}).to_string();
    let content = json!({"href": f.file_url, "title": f.file_name, "params": params});
    remember(live, dest, id, f.client_id, "share.file", content);
}

pub(super) fn link<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    l: &LinkFields,
) {
    let content = json!({"action": "recommened.link", "href": l.href, "title": l.title,
        "thumb": l.thumb, "description": l.desc, "params": l.params});
    remember(live, dest, id, client_id, "chat.recommended", content);
}

pub(super) fn gif<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    g: &GifFields,
) {
    let params = json!({"width": g.width, "height": g.height}).to_string();
    let content = json!({"href": g.href, "thumb": g.thumb, "params": params});
    remember(live, dest, id, client_id, "chat.gif", content);
}

pub(super) fn sticker<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    (sticker, cate, kind): (i64, i64, i64),
) {
    let content = json!({"id": sticker, "catId": cate, "type": kind});
    remember(live, dest, id, client_id, "chat.sticker", content);
}

pub(super) fn forward<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    id: &MsgId,
    client_id: i64,
    what: &Forward,
) {
    let (msg_type, content) = match what {
        Forward::Contact {
            title,
            thumb,
            info,
            href,
        } => (
            "chat.recommended",
            json!({"action": "recommened.user", "title": title, "thumb": thumb,
                "description": info, "href": href}),
        ),
        Forward::Video {
            title,
            video_url,
            thumb_url,
            width,
            height,
            duration_ms,
            size,
        } => (
            "chat.video.msg",
            json!({"href": video_url, "thumb": thumb_url, "title": title,
            "params": json!({"duration": duration_ms, "video_width": width,
                "video_height": height, "fileSize": size}).to_string()}),
        ),
        Forward::Voice { voice_url } => ("chat.voice", json!({"href": voice_url})),
        Forward::Location {
            desc,
            title,
            lat,
            lon,
        } => (
            "chat.location.new",
            json!({"title": title, "description": desc,
                "params": json!({"latitude": lat, "longitude": lon}).to_string()}),
        ),
    };
    remember(live, dest, id, client_id, msg_type, content);
}
