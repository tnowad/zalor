//! What is not plain text in encrypted chats, 1-1 and group (`docs/re/e2ee.md` §5.4-5.6, §6.1).
//!
//! The composer and attachment flows call these when the chat is encrypted; the rest of the
//! flow (preparing photos, chunked upload, progress, cancel, the optimistic row) is the plain
//! one. Media is encrypted (AES-256-GCM) before upload, and the URL the upload returns gets
//! `?e2esession=<key>`; that key value is what each entry carries encrypted. Files are
//! encrypted into an unnamed temporary file, so a large one is never held in memory.
//! **Unverified against Zalo.**

use crate::real::attach::Stream;
use std::fmt::Write as _;
use std::io::{Read, Seek};
use std::path::PathBuf;
use std::sync::Arc;

use md5::{Digest, Md5};
use zalo_client::Transport;
use zalo_client::api::e2ee::{E2eeKind, EncryptUserIds, id_map};
use zalo_client::api::upload::{
    CancelToken, Dest, PhotoUrls, UploadData, UploadJob, UploadKind, Uploaded,
};
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{
    self, Entry, FileFields, Forward, GifFields, LinkFields, PhotoFields, QuoteFields, Tail,
};
use zalo_e2ee::protocol::E2eeExt;
use zalor_model::{AttachEvent, ClientEvent, ConvId, LocalId, MsgId};

use super::group::Enc;
use super::{Live, group, send_to_peer, sent, user};

/// One message's entry, for a device of a 1-1 chat or for a group.
pub(in crate::real) type Build<'a> =
    dyn FnMut(&mut Enc<'_>, Tail<'_>) -> zalo_e2ee::Result<Entry> + Send + 'a;

/// Sends the message `build` makes to the encrypted chat `dest`.
pub(in crate::real) async fn send<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    client_id: i64,
    kind: E2eeKind,
    build: &mut Build<'_>,
) -> Result<MsgId, String> {
    reachable(live, dest)?;
    if dest.group {
        let grid = dest.id.as_str();
        let mut entry = |enc: &mut Enc<'_>| build(enc, Tail::Group { grid, client_id });
        group::send_entry(live, grid, kind, client_id, &mut entry).await
    } else {
        let mut entry = |enc: &mut Enc<'_>, ext: &E2eeExt, to: &str, device: u32| {
            build(enc, Tail::Device { ext, to, device })
        };
        send_to_peer(live, &dest.id, client_id, kind, &mut entry).await
    }
}

/// Whether `dest` is an encrypted chat, 1-1 or group: what has no encrypted form must not be
/// sent there.
pub(in crate::real) fn encrypted<T: Transport + 'static>(live: &Live<T>, dest: &Dest) -> bool {
    if dest.group {
        encrypted_group(live, &dest.id)
    } else {
        live.e2ee.is_peer(&dest.id)
    }
}

/// Whether `group` is an encrypted group.
pub(in crate::real) fn encrypted_group<T: Transport + 'static>(
    live: &Live<T>,
    group: &str,
) -> bool {
    live.e2ee.store().is_group(group)
}

/// Whether `peer` is on E2EE.
pub(in crate::real) fn is_peer<T: Transport + 'static>(live: &Live<T>, peer: &str) -> bool {
    live.e2ee.is_peer(peer)
}

/// Said when encryption was turned on for a chat while a plain upload to it ran.
pub(in crate::real) const TURNED_ON: &str = "e2ee.turned_on";

/// Fails when nothing may go to the chat of `dest` now ([`crate::real::outbox`]'s reach). Asked
/// right before each upload and each message.
pub(in crate::real) fn reachable<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
) -> Result<(), String> {
    let kind = if dest.group {
        zalo_realtime::ThreadKind::Group
    } else {
        zalo_realtime::ThreadKind::User
    };
    let conv = crate::real::map::conv_id(kind, &dest.id);
    live.outbox.may_send(&conv).map_err(str::to_owned)
}

/// Refuses a send without encryption when `chat` became encrypted, or was turned off and not
/// yet confirmed, since the command was given (during a plain upload, say).
pub(in crate::real) fn still_plain<T: Transport + 'static>(
    live: &Live<T>,
    chat: &ConvId,
) -> Result<(), String> {
    match super::trust::plain_refusal(live, chat) {
        Some(why) => Err(why.to_owned()),
        None => Ok(()),
    }
}

/// Encrypts bytes for an upload: the ciphertext and its key.
pub(in crate::real) fn encrypt_bytes(data: &[u8]) -> (Vec<u8>, MediaKey) {
    media::encrypt(&mut rand_core::OsRng, data)
}

/// The uploaded URL with its key (`createE2eeUrlFromAesKey`).
pub(in crate::real) fn keyed_url(url: &str, key: &MediaKey) -> String {
    if url.is_empty() {
        String::new()
    } else {
        media::url_with_key(url, key)
    }
}

/// The name an upload of an encrypted chat goes under. The server can read the upload, so the
/// file's own name stays inside the encrypted message; only a short extension is kept. PC
/// sends the real name here (`docs/re/e2ee.md` §5.6).
pub(in crate::real) fn upload_name(stem: &str, name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 5 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map_or_else(
            || stem.to_owned(),
            |e| format!("{stem}.{}", e.to_ascii_lowercase()),
        )
}

/// What is to be encrypted for an upload.
pub(in crate::real) enum Plain {
    Bytes(Arc<[u8]>),
    Path(PathBuf),
    /// A file cleaned as it is read.
    Clean(Stream),
}

/// A file encrypted and waiting in a temporary file.
pub(in crate::real) struct Encrypted {
    pub data: UploadData,
    pub key: MediaKey,
    /// Of the plaintext.
    pub md5: String,
    pub size: u64,
}

/// Encrypts `plain` a piece at a time into a file without a name, in the data folder.
pub(in crate::real) async fn encrypt_to_disk<T: Transport + 'static>(
    live: &Live<T>,
    plain: Plain,
    cancel: &CancelToken,
) -> Result<Encrypted, String> {
    let dir = live.sync_root.clone().unwrap_or_else(std::env::temp_dir);
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let stopped = || cancel.is_cancelled();
        let mut from: Box<dyn Read> = match plain {
            Plain::Bytes(b) => Box::new(std::io::Cursor::new(b)),
            Plain::Path(p) => Box::new(std::fs::File::open(p).map_err(|e| e.to_string())?),
            Plain::Clean(s) => Box::new(s.reader().map_err(|e| e.to_string())?),
        };
        let cannot = |e: std::io::Error| {
            if stopped() {
                "cancelled".to_owned()
            } else {
                format!("cannot encrypt the file: {e}")
            }
        };
        std::fs::create_dir_all(&dir).map_err(cannot)?;
        let mut out = tempfile::tempfile_in(&dir).map_err(cannot)?;
        let mut md5 = Md5::new();
        let mut size = 0u64;
        let key = media::encrypt_stream(
            &mut rand_core::OsRng,
            &mut from,
            &mut out,
            |piece| {
                md5.update(piece);
                size += piece.len() as u64;
            },
            stopped,
        )
        .map_err(cannot)?;
        out.rewind().map_err(cannot)?;
        Ok(Encrypted {
            data: UploadData::from_file(out).map_err(cannot)?,
            key,
            md5: md5.finalize().iter().fold(String::new(), |mut hex, b| {
                let _ = write!(hex, "{b:02x}");
                hex
            }),
            size,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Encrypts `jpeg` (a thumbnail or a video's poster) and uploads it: its keyed URL.
pub(in crate::real) async fn upload_preview<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    kind: UploadKind,
    client_id: i64,
    jpeg: &[u8],
    cancel: &CancelToken,
) -> Result<String, String> {
    let (data, key) = encrypt_bytes(jpeg);
    let job = UploadJob {
        e2ee: true,
        kind,
        dest: dest.clone(),
        file_name: "thumb.jpg".to_owned(),
        // A fresh id: the message's own client id waits for its upload to finish.
        client_id: client_id.saturating_add(1),
        data: data.into(),
        chunk_size: live.chunk_size().await,
    };
    reachable(live, dest)?;
    let uploaded = zalo_client::api::upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        |_, _| {},
    )
    .await
    .map_err(|e| {
        if zalo_client::api::upload::is_cancelled(&e) {
            "cancelled".to_owned()
        } else {
            e.to_string()
        }
    })?;
    let Uploaded::Photo { urls, .. } = uploaded else {
        return Err(zalor_ui::i18n::t("err.poster_back").to_owned());
    };
    [urls.normal, urls.hd, urls.thumb]
        .into_iter()
        .find(|u| !u.is_empty())
        .map(|u| keyed_url(&u, &key))
        .ok_or_else(|| "the thumbnail upload answered without a link".into())
}

/// The photo URLs an E2EE upload answered, keyed: the original for every size (the server
/// cannot resize ciphertext).
pub(in crate::real) fn keyed_photo_urls(urls: &PhotoUrls, key: &MediaKey) -> (String, String) {
    let org = if urls.normal.is_empty() {
        &urls.hd
    } else {
        &urls.normal
    };
    let hd = if urls.hd.is_empty() { org } else { &urls.hd };
    (keyed_url(org, key), keyed_url(hd, key))
}

/// An encrypted photo the upload accepted.
pub(in crate::real) struct UploadedPhoto<'a> {
    pub conv: &'a ConvId,
    pub local_id: LocalId,
    pub client_id: i64,
    pub photo_id: String,
    pub width: u32,
    pub height: u32,
    pub urls: &'a PhotoUrls,
    pub key: &'a MediaKey,
    /// The separately encrypted thumbnail, when one went up.
    pub thumb_url: Option<String>,
}

/// The optimistic row gets the keyed URLs (fetched and decrypted like any E2EE picture), then
/// the photo message goes out.
pub(in crate::real) async fn send_photo<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    photo: UploadedPhoto<'_>,
) -> Result<MsgId, String> {
    let (org, hd) = keyed_photo_urls(photo.urls, photo.key);
    let thumb = photo.thumb_url.unwrap_or_else(|| org.clone());
    live.emit(ClientEvent::Attach(AttachEvent::PhotoUploaded {
        conv: photo.conv.clone(),
        local_id: photo.local_id,
        url: org.clone(),
        thumb_url: thumb.clone(),
        full_url: hd.clone(),
    }));
    let client_id = photo.client_id;
    let fields = PhotoFields {
        photo_id: photo.photo_id,
        client_id,
        desc: String::new(),
        width: photo.width,
        height: photo.height,
        raw_url: org.clone(),
        thumb_url: thumb,
        normal_url: org,
        hd_url: hd,
    };
    let mut build = |enc: &mut Enc<'_>, tail: Tail<'_>| outgoing::photo(enc, &fields, tail);
    let id = send(live, dest, client_id, E2eeKind::Photo, &mut build).await?;
    sent::photo(live, dest, &id, &fields);
    Ok(id)
}

/// An uploaded encrypted file.
pub(in crate::real) async fn send_file<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    fields: FileFields,
) -> Result<MsgId, String> {
    let client_id = fields.client_id;
    let mut build = |enc: &mut Enc<'_>, tail: Tail<'_>| outgoing::file(enc, &fields, tail);
    let id = send(live, dest, client_id, E2eeKind::File, &mut build).await?;
    sent::file(live, dest, &id, &fields);
    Ok(id)
}

/// A link with its preview card.
pub(in crate::real) async fn send_link<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    client_id: i64,
    link: LinkFields,
) -> Result<MsgId, String> {
    let mut build = |enc: &mut Enc<'_>, tail: Tail<'_>| outgoing::link(enc, &link, tail);
    let id = send(live, dest, client_id, E2eeKind::Link, &mut build).await?;
    sent::link(live, dest, &id, client_id, &link);
    Ok(id)
}

/// A GIF of the picker.
pub(in crate::real) async fn send_gif<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    client_id: i64,
    gif: GifFields,
) -> Result<MsgId, String> {
    let mut build = |enc: &mut Enc<'_>, tail: Tail<'_>| outgoing::gif(enc, &gif, tail);
    let id = send(live, dest, client_id, E2eeKind::Gif, &mut build).await?;
    sent::gif(live, dest, &id, client_id, &gif);
    Ok(id)
}

/// What goes as an encrypted forward: a contact card, a video, a voice message, a place.
pub(in crate::real) async fn send_forward<T: Transport + 'static>(
    live: &Live<T>,
    dest: &Dest,
    client_id: i64,
    what: Forward,
) -> Result<MsgId, String> {
    let kind = E2eeKind::Forward(what.msg_type());
    let mut build = |enc: &mut Enc<'_>, tail: Tail<'_>| outgoing::forward(enc, &what, tail);
    let id = send(live, dest, client_id, kind, &mut build).await?;
    sent::forward(live, dest, &id, client_id, &what);
    Ok(id)
}

/// `/api/e2ee/pc/message/sticker`.
pub(in crate::real) async fn send_sticker<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    id: i64,
    cate_id: i64,
    kind: i64,
) -> Result<MsgId, String> {
    let mut build = |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
                     ext: &E2eeExt,
                     to: &str,
                     device: u32| {
        let mut e = outgoing::sticker(enc, id, cate_id, kind, client_id)?;
        e.device_tail(ext, to, device);
        Ok(e)
    };
    let sent_id = send_to_peer(live, peer, client_id, E2eeKind::Sticker, &mut build).await?;
    sent::sticker(live, &user(peer), &sent_id, client_id, (id, cate_id, kind));
    Ok(sent_id)
}

/// `/api/e2ee/pc/message/quote`: a reply. The quoted message's owner goes as a global id
/// (`/api/gid/encrypt`).
pub(in crate::real) async fn send_quote<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    client_id: i64,
    text: &str,
    styles: Option<&str>,
    owner: &str,
    mut quote: QuoteFields,
) -> Result<MsgId, String> {
    let call = EncryptUserIds {
        user_ids: vec![owner.to_owned()],
    };
    let ids = live.api.call_api(&call, &live.codec).await.map_err(|e| {
        live.outbox
            .note(u64::try_from(client_id).unwrap_or_default(), &e);
        format!("cannot look up the quoted message's owner: {e}")
    })?;
    quote.owner_global_id = id_map(&ids)
        .remove(owner)
        .ok_or("the server gave no global id for the quoted message's owner")?;
    let mut build =
        |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
         ext: &E2eeExt,
         to: &str,
         device: u32| outgoing::quote(enc, text, styles, &quote, ext, to, device);
    let id = send_to_peer(live, peer, client_id, E2eeKind::Quote, &mut build).await?;
    sent::text(live, &user(peer), &id, client_id, text);
    Ok(id)
}
