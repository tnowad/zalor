//! Stickers, replies, photos and files in E2EE 1-1 chats (`docs/re/e2ee.md` §5.4, §6.1).
//!
//! The composer and attachment flows call these when the peer is on E2EE; the rest of the
//! flow (preparing photos, chunked upload, progress, the optimistic row) is the plain one.
//! Photos and files are encrypted (AES-256-GCM) before upload, uploaded with `isE2EE`, and
//! the URL the upload returns gets `?e2esession=<key>`; that key value is what each device's
//! entry carries encrypted.
//!
//! zalor does not upload a separate thumbnail for a photo (PC draws one and uploads it with
//! its own key): the server cannot make thumbnails of encrypted data, so `thumbUrl` is the
//! photo itself with its key.

use zalo_client::Transport;
use zalo_client::api::e2ee::{E2eeKind, EncryptUserIds, id_map};
use zalo_client::api::upload::{Dest, PhotoUrls};
use zalo_e2ee::media::{self, MediaKey};
use zalo_e2ee::outgoing::{self, FileFields, PhotoFields, QuoteFields};
use zalo_e2ee::protocol::E2eeExt;
use zalor_model::{AttachEvent, ClientEvent, ConvId, LocalId, MsgId};

use super::{Live, send_to_peer};

/// The peer of `dest` when it is an E2EE 1-1 chat.
pub(in crate::real) fn peer<T: Transport + 'static>(live: &Live<T>, dest: &Dest) -> Option<String> {
    (!dest.group && live.e2ee.is_peer(&dest.id)).then(|| dest.id.clone())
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

/// What is said when photos or files are sent to an encrypted group.
pub(in crate::real) const NO_GROUP_MEDIA: &str =
    "photos, videos and files cannot be sent in an end-to-end encrypted group yet";

/// Whether `peer` is on E2EE.
pub(in crate::real) fn is_peer<T: Transport + 'static>(live: &Live<T>, peer: &str) -> bool {
    live.e2ee.is_peer(peer)
}

/// Said when encryption was turned on for a chat while a plain upload to it ran.
pub(in crate::real) const TURNED_ON: &str = "e2ee.turned_on";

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

/// Encrypts a file for an E2EE upload: the ciphertext and its key.
pub(in crate::real) fn encrypt_file(data: &[u8]) -> (Vec<u8>, MediaKey) {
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
}

/// The optimistic row gets the keyed URLs (fetched and decrypted like any E2EE picture), then
/// `/api/e2ee/pc/message/photo` goes out.
pub(in crate::real) async fn send_photo<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    photo: UploadedPhoto<'_>,
) -> Result<MsgId, String> {
    let (org, hd) = keyed_photo_urls(photo.urls, photo.key);
    live.emit(ClientEvent::Attach(AttachEvent::PhotoUploaded {
        conv: photo.conv.clone(),
        local_id: photo.local_id,
        url: org.clone(),
        thumb_url: org.clone(),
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
        thumb_url: org.clone(),
        normal_url: org,
        hd_url: hd,
    };
    let mut build =
        |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
         ext: &E2eeExt,
         to: &str,
         device: u32| outgoing::photo(enc, &fields, ext, to, device);
    send_to_peer(live, peer, client_id, E2eeKind::Photo, &mut build).await
}

/// `/api/e2ee/pc/message/file` for an uploaded encrypted file.
pub(in crate::real) async fn send_file<T: Transport + 'static>(
    live: &Live<T>,
    peer: &str,
    fields: FileFields,
) -> Result<MsgId, String> {
    let client_id = fields.client_id;
    let mut build = |enc: &mut dyn FnMut(&[u8]) -> zalo_e2ee::Result<String>,
                     ext: &E2eeExt,
                     to: &str,
                     device: u32| outgoing::file(enc, &fields, ext, to, device);
    send_to_peer(live, peer, client_id, E2eeKind::File, &mut build).await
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
    send_to_peer(live, peer, client_id, E2eeKind::Sticker, &mut build).await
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
    send_to_peer(live, peer, client_id, E2eeKind::Quote, &mut build).await
}
