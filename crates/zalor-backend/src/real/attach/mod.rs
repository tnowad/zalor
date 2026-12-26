//! [`Command::Attach`](zalor_model::Command::Attach): photos, files, contact cards and bank cards
//! (`docs/re/attachments.md`). All of these calls are unverified on the wire.
//!
//! | Command | Zalo calls |
//! |---|---|
//! | `SendPhotos` | per photo: resize ([`super::photo`]) → `photo_original/upload` chunks → `photo_success` control → `photo_original/send` (album fields when 2+) |
//! | `SendFiles` | per file: `asyncfile/upload` chunks → `file_done` control → `asyncfile/msg` |
//! | `SendVideos` | per video ([`video`]): `video/file/upload` chunks → `file_done`, `video/thumb/upload` poster → `photo_success`, then `forward` msgType 5; a file message when it cannot |
//! | `SendVoice` | `asyncfile/upload` chunks → `file_done` control → `forward` msgType 3 |
//! | `SendContactCard` | `friend/mget-qr` → `message/forward` / `group/forward` msgType 6 |
//! | `SendBankCard` | `transfer/card` |
//! | `LoadBanks` | `transfer/conf` |
//! | `Cancel` | stops the upload; it ends with `SendFailed` |
//!
//! `photo_success` / `file_done` controls (cmd 601) reach the waiting upload through
//! [`Attachments::control`].

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::upload::{
    self, CHUNK_SIZE, CancelToken, Dest, DoneHub, FILE_MAX_BYTES, GetQr, SendBankCard,
    SendContactCard, SendFile, SendPhoto, UploadDone, UploadJob, UploadKind, Uploaded, send_source,
};
use zalo_realtime::{ControlEvent, ThreadKind};
use zalor_model::{
    AttachCommand, AttachEvent, Bank, BankCard, ClientEvent, ConvId, LocalId, MediaSource, MsgId,
    OutgoingItem,
};

use super::outbox::failure_log::{self, Stage};
use super::outbox::{NO_MESSAGE_ID, classify};
use super::{Live, map};

mod folder;
pub(super) mod photo;
mod stream;
pub(super) mod video;

pub(super) use stream::Stream;

/// The cancel switches of the uploads.
#[derive(Default)]
struct Switches {
    running: HashMap<LocalId, CancelToken>,
    /// What the user cancelled, also before its upload started and after it could be
    /// stopped.
    asked: std::collections::HashSet<LocalId>,
    /// Whose sending request is made: a cancel no longer stops it.
    out: std::collections::HashSet<LocalId>,
    /// Signed out: nothing more starts.
    closed: bool,
}

/// The uploads of the signed-in account: the control router and the cancel switches.
#[derive(Default)]
pub(super) struct Attachments {
    pub(super) hub: DoneHub,
    switches: Mutex<Switches>,
    /// Bytes per upload chunk, once known ([`Live::chunk_size`]).
    chunk_size: tokio::sync::OnceCell<usize>,
}

/// How long an upload waits to learn the server's chunk size.
const CHUNK_SIZE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl<T: Transport + 'static> Live<T> {
    /// Bytes per upload chunk: the server's (`sharefile.chunk_size_file`), asked for at the
    /// first upload of the run, as PC asks `getServerInfo` at every start. PC's own default
    /// while the server cannot be asked; the next upload then asks again.
    pub(super) async fn chunk_size(&self) -> usize {
        let hints = zalo_client::login::qr::ServerHints::default();
        let ask = self.attachments.chunk_size.get_or_try_init(|| async move {
            let codec = zalo_client::SignedPlainCodec;
            let info = zalo_client::login::qr::fetch_server_info(&self.api, &codec, hints).await?;
            let size = upload::chunk_size_of_server_info(&info);
            // Two server switches for upload paths PC has and zalor does not, values only:
            // photos to `{up_file}/api/message/upload/photo`, and the multi-site upload.
            let switch = |at: &str| info.pointer(at).filter(|v| v.is_boolean() || v.is_number());
            let photo =
                switch("/setttings/features/file_photo_limit/enable_new_endpoint_upload_photo");
            let multi_site = switch("/setttings/features/multi_site_upload/enable_multi_site_api");
            log::info!(
                "the server's upload chunk size: {size} bytes; new photo path: {photo:?}; \
                 multi-site upload: {multi_site:?}"
            );
            Ok::<_, zalo_client::Error>(size)
        });
        if let Ok(Ok(size)) = tokio::time::timeout(CHUNK_SIZE_WAIT, ask).await {
            *size
        } else {
            log::warn!("the server's upload chunk size is not known; using {CHUNK_SIZE} bytes");
            CHUNK_SIZE
        }
    }
}

impl Attachments {
    /// With `chunk_size` given, the server is not asked for it.
    pub(super) fn new(chunk_size: Option<usize>) -> Self {
        Self {
            chunk_size: tokio::sync::OnceCell::new_with(chunk_size),
            ..Self::default()
        }
    }

    /// Routes a `photo_success` / `file_done` control. Returns whether it was one.
    pub(super) fn control(&self, c: &ControlEvent) -> bool {
        match UploadDone::from_control(&c.act_type, &c.act, &c.data, &c.raw) {
            Some(done) => {
                log::debug!("upload control received: {}", c.act_type);
                self.hub.deliver(done);
                true
            }
            None => false,
        }
    }

    fn start(&self, id: LocalId) -> CancelToken {
        let token = CancelToken::new();
        let mut switches = self.lock();
        if switches.closed || switches.asked.contains(&id) {
            token.cancel();
        }
        switches.out.remove(&id);
        switches.running.insert(id, token.clone());
        token
    }

    fn finish(&self, id: LocalId) {
        self.lock().running.remove(&id);
    }

    /// Stops the upload of `id`. Returns whether that came too late: its sending request is
    /// made, and it may arrive all the same.
    pub(super) fn cancel(&self, id: LocalId) -> bool {
        self.cancel_all(&[id]).contains(&id)
    }

    /// [`Self::cancel`] for several, all marked before any task can go on: one stopped wakes
    /// the task that sends the next of its batch. Returns those it was too late for.
    pub(super) fn cancel_all(&self, ids: &[LocalId]) -> Vec<LocalId> {
        let late = {
            let mut switches = self.lock();
            switches.asked.extend(ids);
            for id in ids {
                if let Some(token) = switches.running.get(id) {
                    token.cancel();
                }
            }
            let late = ids.iter().filter(|id| switches.out.contains(id));
            late.copied().collect()
        };
        #[cfg(test)]
        slow_cancel::wait(ids);
        late
    }

    /// Signed out: every upload stops, and none starts after this.
    pub(super) fn stop_all(&self) {
        let mut switches = self.lock();
        switches.closed = true;
        switches.running.values().for_each(CancelToken::cancel);
    }

    /// Whether `id` was cancelled before anything of it could arrive: whatever its upload or
    /// request says after that, it is cancelled.
    fn stopped(&self, id: LocalId) -> bool {
        let switches = self.lock();
        switches.asked.contains(&id) && !switches.out.contains(&id)
    }

    /// The last look before the sending request of `id`: fails if it was cancelled. Both are
    /// decided under one lock, so a cancel either stops it or is told that it did not.
    fn commit(&self, id: LocalId, token: &CancelToken) -> Result<(), String> {
        let mut switches = self.lock();
        if token.is_cancelled() {
            return Err("cancelled".to_owned());
        }
        switches.out.insert(id);
        Ok(())
    }

    /// Whether the sending request of `id` is made.
    pub(super) fn is_out(&self, id: LocalId) -> bool {
        self.lock().out.contains(&id)
    }

    /// The server did not take the sending request of `id`.
    fn not_out(&self, id: LocalId) {
        self.lock().out.remove(&id);
    }

    /// Whether `id` was cancelled.
    fn asked(&self, id: LocalId) -> bool {
        self.lock().asked.contains(&id)
    }

    pub(super) fn forget(&self, id: LocalId) {
        let mut switches = self.lock();
        switches.asked.remove(&id);
        switches.out.remove(&id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Switches> {
        self.switches.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether a realtime control is an upload control (handled by [`Attachments::control`]).
pub(super) fn is_upload_control(c: &ControlEvent) -> bool {
    matches!(c.act_type.as_str(), "photo_success" | "file_done")
}

/// Runs one attachment command.
pub(super) fn command<T: Transport + 'static>(live: &Arc<Live<T>>, command: AttachCommand) {
    match command {
        AttachCommand::SendPhotos { conv, items, hd } => {
            tokio::spawn(send_photos(live.clone(), conv, items, hd));
        }
        AttachCommand::SendFiles { conv, items } => {
            tokio::spawn(send_files(live.clone(), conv, items));
        }
        AttachCommand::SendVideos {
            conv,
            items,
            cover_ms,
        } => {
            tokio::spawn(video::send_videos(live.clone(), conv, items, cover_ms));
        }
        AttachCommand::SendVoice { conv, item, .. } => {
            tokio::spawn(send_voice(live.clone(), conv, item));
        }
        AttachCommand::SendContactCard {
            conv,
            local_id,
            contact,
        } => {
            tokio::spawn(send_contact(live.clone(), conv, local_id, contact.0));
        }
        AttachCommand::SendBankCard {
            conv,
            local_id,
            card,
        } => {
            tokio::spawn(send_bank(live.clone(), conv, local_id, card));
        }
        AttachCommand::Cancel { local_id } => {
            live.attachments.cancel(local_id);
        }
        AttachCommand::LoadBanks => {
            tokio::spawn(load_banks(live.clone()));
        }
    }
}

/// The failure for every item of a command that cannot run.
pub(super) fn refuse(events: &zalor_ui::EventSink, command: AttachCommand, reason: &str) {
    let fail = |conv: ConvId, local_id: LocalId| {
        super::emit_to(
            events,
            ClientEvent::SendFailed {
                conv,
                local_id,
                reason: reason.to_owned(),
            },
        );
    };
    match command {
        AttachCommand::SendPhotos { conv, items, .. }
        | AttachCommand::SendVideos { conv, items, .. }
        | AttachCommand::SendFiles { conv, items } => {
            for i in items {
                fail(conv.clone(), i.local_id);
            }
        }
        AttachCommand::SendVoice { conv, item, .. } => fail(conv, item.local_id),
        AttachCommand::SendContactCard { conv, local_id, .. }
        | AttachCommand::SendBankCard { conv, local_id, .. } => fail(conv, local_id),
        AttachCommand::Cancel { .. } | AttachCommand::LoadBanks => {}
    }
}

fn dest(conv: &ConvId) -> Option<Dest> {
    match map::parse_conv(conv)? {
        (ThreadKind::Group, id) => Some(Dest::group(id)),
        (ThreadKind::User, id) => Some(Dest::user(id)),
    }
}

fn client_id(local_id: LocalId) -> i64 {
    // The model's local ids are millisecond timestamps, the shape of Zalo's clientId.
    i64::try_from(local_id.0).unwrap_or(i64::MAX)
}

use super::e2ee::attach::Plain;

/// Reads a source's bytes off the runtime.
async fn read_source(source: &MediaSource) -> Result<Arc<[u8]>, String> {
    match source {
        MediaSource::Bytes { data, .. } => Ok(data.clone()),
        MediaSource::Path(path) => {
            let path = path.clone();
            tokio::task::spawn_blocking(move || std::fs::read(&path))
                .await
                .map_err(|e| e.to_string())?
                .map(Into::into)
                .map_err(|e| e.to_string())
        }
    }
}

/// What goes out of `source` in place of it, without its location and device details
/// ([`zalor_video::scrub`]): a file is cleaned as it is read, one that is rewritten and bytes
/// already in memory are cleaned there. Fails when they cannot be removed: nothing is then sent.
async fn cleaned_source(source: &MediaSource) -> Result<Plain, String> {
    if let MediaSource::Path(path) = source {
        let path = path.clone();
        let stream = tokio::task::spawn_blocking(move || Stream::open(&path))
            .await
            .map_err(|e| e.to_string())??;
        if let Some(stream) = stream {
            return Ok(Plain::Clean(stream));
        }
    }
    Ok(Plain::Bytes(cleaned(read_source(source).await?).await?))
}

fn unclean(e: &zalor_video::scrub::Unclean) -> String {
    log::info!("a file is not sent: {e}");
    zalor_ui::i18n::t("err.video_unclean").to_owned()
}

/// Bytes without their location and device details.
async fn cleaned(data: Arc<[u8]>) -> Result<Arc<[u8]>, String> {
    tokio::task::spawn_blocking(move || {
        let mut bytes = data.to_vec();
        drop(data);
        match zalor_video::scrub::scrub(&mut bytes) {
            Ok(()) => Ok(bytes.into()),
            Err(e) => Err(unclean(&e)),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `jcp.sendSource` for a source: pasted / captured bytes or a picked file.
fn source_code(source: &MediaSource) -> i64 {
    match source {
        MediaSource::Bytes { name, .. } if name.starts_with("screenshot") => {
            send_source::SEND_FROM_SCREENSHOT
        }
        MediaSource::Bytes { .. } => send_source::COPY_PASTE_TEXT_BOX,
        MediaSource::Path(_) => send_source::CLICK_ICON_SEND_PHOTO,
    }
}

/// [`error_text`] of a request of the send of `local_id`, whose kind the queue is told.
fn failed<T: Transport + 'static>(
    live: &Live<T>,
    local_id: LocalId,
    e: &zalo_client::Error,
) -> String {
    live.outbox.note(local_id.0, e);
    if matches!(
        classify::of_error(e).outcome,
        classify::Kind::NotSent | classify::Kind::Refused
    ) {
        live.attachments.not_out(local_id);
    }
    error_text(e)
}

struct Outcome {
    msg_id: Option<String>,
}

fn msg_id_of(data: &Value) -> Option<String> {
    match data.get("msgId")? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Emits the ack or the failure of `local_id`.
fn report<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    local_id: LocalId,
    result: Result<Outcome, String>,
) {
    let event = match result {
        Ok(Outcome { msg_id: Some(id) }) => ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id,
            server_id: MsgId::new(id),
            ts: map::now(),
        },
        Ok(Outcome { msg_id: None }) => {
            // Bank cards answer without a message id (unverified); the realtime echo carries the
            // client id and settles the pending message.
            log::info!("send of {local_id} accepted without a message id");
            return;
        }
        Err(reason) => {
            let reason = if live.attachments.stopped(local_id) {
                "cancelled".to_owned()
            } else {
                reason
            };
            // Failed before anything was asked, or turned away: nothing of it arrives.
            if !live.outbox.gave_up(local_id.0, &reason) {
                live.attachments.not_out(local_id);
            }
            ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id,
                reason,
            }
        }
    };
    let went = matches!(event, ClientEvent::SendAcked { .. });
    live.emit(event);
    // Cancelled too late: it left all the same, and the user is told.
    if went && live.attachments.asked(local_id) {
        live.emit(ClientEvent::OutboxRemoved {
            local_id,
            removed: false,
        });
    }
}

/// The optimistic row of a file or voice message gets its server URL.
fn uploaded_at<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    local_id: LocalId,
    url: &str,
) {
    live.emit(ClientEvent::Attach(AttachEvent::Uploaded {
        conv: conv.clone(),
        local_id,
        url: url.to_owned(),
    }));
}

fn progress<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    local_id: LocalId,
) -> impl FnMut(u64, u64) {
    let events = live.events.clone();
    let conv = conv.clone();
    move |sent, total| {
        super::emit_to(
            &events,
            ClientEvent::Attach(AttachEvent::Progress {
                conv: conv.clone(),
                local_id,
                sent,
                total,
            }),
        );
    }
}

/// The look before anything of a file is uploaded.
fn not_cancelled(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        return Err("cancelled".to_owned());
    }
    Ok(())
}

fn error_text(e: &zalo_client::Error) -> String {
    if upload::is_cancelled(e) {
        "cancelled".to_owned()
    } else {
        e.to_string()
    }
}

pub(in crate::real) async fn send_photos<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    items: Vec<OutgoingItem>,
    hd: bool,
) {
    let Some(dest) = dest(&conv) else {
        for i in items {
            report(
                &live,
                &conv,
                i.local_id,
                Err(zalor_ui::i18n::t("err.no_such_conv").to_owned()),
            );
        }
        return;
    };
    // Prepare every photo first: the album counts the non-GIF photos (PC `_uploadImg`).
    let mut prepared = Vec::with_capacity(items.len());
    for item in &items {
        let token = live.attachments.start(item.local_id);
        let traces = &live.outbox.traces;
        let name = item.source.name();
        traces.about(item.local_id.0, failure_log::mime(&[], &name), item.size);
        traces.stage(item.local_id.0, Stage::Read);
        let result = match read_source(&item.source).await {
            Ok(bytes) => {
                let mime = failure_log::mime(&bytes, &name);
                traces.about(item.local_id.0, mime, bytes.len() as u64);
                traces.stage(item.local_id.0, Stage::Decode);
                tokio::task::spawn_blocking(move || photo::prepare(&bytes, &name, hd))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            }
            Err(e) => Err(e),
        };
        #[cfg(test)]
        crate::real::outbox::wait_at_gate(&item.source.name()).await;
        prepared.push((token, result));
    }
    let album_len = prepared
        .iter()
        .filter(|(_, p)| p.as_ref().is_ok_and(|p| !p.gif))
        .count();
    let layout_id = map::now().millis();
    let mut albums = upload::album(layout_id, album_len).into_iter();
    for (item, (token, prepared)) in items.into_iter().zip(prepared) {
        let result = match prepared {
            Ok(p) => {
                let album = if p.gif { None } else { albums.next().flatten() };
                send_one_photo(&live, &conv, &dest, &item, p, album, &token).await
            }
            Err(e) => Err(e),
        };
        live.attachments.finish(item.local_id);
        report(&live, &conv, item.local_id, result);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one upload, from the file to the send"
)]
async fn send_one_photo<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    dest: &Dest,
    item: &OutgoingItem,
    p: photo::Prepared,
    album: Option<upload::AlbumInfo>,
    cancel: &CancelToken,
) -> Result<Outcome, String> {
    // All photos of a batch are prepared first: what fails from here on is past decoding.
    live.outbox.traces.stage(item.local_id.0, Stage::Check);
    not_cancelled(cancel)?;
    let chunk_size = live.chunk_size().await;
    log::debug!(
        "photo upload: {} bytes, {}x{}, {} chunk(s) of up to {}, album {}",
        p.data.len(),
        p.width,
        p.height,
        upload::chunk_count(p.data.len(), chunk_size),
        chunk_size,
        album.is_some(),
    );
    // An encrypted chat: the photo and a thumbnail of it are encrypted before upload
    // (docs/re/e2ee.md §5.4).
    let encrypted = super::e2ee::attach::encrypted(live, dest);
    let thumb = if encrypted && !p.gif {
        let full = p.data.clone();
        tokio::task::spawn_blocking(move || photo::thumbnail(&full))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    if !encrypted {
        // Before the upload: that already takes the picture out in clear.
        super::e2ee::attach::still_plain(live, conv)?;
    }
    let (data, key) = if encrypted {
        let (c, k) = super::e2ee::attach::encrypt_bytes(&p.data);
        (c, Some(k))
    } else {
        (p.data, None)
    };
    let job = UploadJob {
        e2ee: encrypted,
        kind: UploadKind::Photo,
        dest: dest.clone(),
        file_name: if encrypted {
            super::e2ee::attach::upload_name("photo", &p.file_name)
        } else {
            p.file_name
        },
        client_id: client_id(item.local_id),
        data: data.into(),
        chunk_size,
    };
    super::e2ee::attach::reachable(live, dest)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        progress(live, conv, item.local_id),
    )
    .await
    .map_err(|e| failed(live, item.local_id, &e))?;
    let Uploaded::Photo { photo_id, urls } = uploaded else {
        return Err(zalor_ui::i18n::t("err.file_back").to_owned());
    };
    log::debug!(
        "photo uploaded: urls thumb {} org {} hd {}, sizes {:?}/{:?}/{:?}",
        !urls.thumb.is_empty(),
        !urls.normal.is_empty(),
        !urls.hd.is_empty(),
        urls.thumb_size,
        urls.file_size,
        urls.hd_size,
    );
    if let Some(key) = &key {
        // Without its own thumbnail the message's thumbnail is the photo itself.
        let thumb_url = match thumb {
            Some(jpeg) => super::e2ee::attach::upload_preview(
                live,
                dest,
                UploadKind::PhotoThumb,
                job.client_id,
                &jpeg,
                cancel,
            )
            .await
            .inspect_err(|e| log::warn!("a thumbnail was not uploaded: {e}"))
            .ok(),
            None => None,
        };
        live.attachments.commit(item.local_id, cancel)?;
        live.outbox.traces.stage(item.local_id.0, Stage::Send);
        let photo = super::e2ee::attach::UploadedPhoto {
            conv,
            local_id: item.local_id,
            client_id: job.client_id,
            photo_id,
            width: p.width,
            height: p.height,
            urls: &urls,
            key,
            thumb_url,
        };
        let id = super::e2ee::attach::send_photo(live, dest, photo).await?;
        return Ok(Outcome {
            msg_id: Some(id.as_str().to_owned()),
        });
    }
    super::e2ee::attach::still_plain(live, conv)?;
    // The optimistic row shows the picture from now on.
    live.emit(ClientEvent::Attach(AttachEvent::PhotoUploaded {
        conv: conv.clone(),
        local_id: item.local_id,
        url: urls.normal.clone(),
        thumb_url: urls.thumb.clone(),
        full_url: urls.hd.clone(),
    }));
    let ttl = live.ttl_of_dest(dest);
    live.attachments.commit(item.local_id, cancel)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Send);
    let send = SendPhoto {
        dest: dest.clone(),
        photo_id,
        client_id: job.client_id,
        desc: String::new(),
        width: p.width,
        height: p.height,
        album,
        urls,
        send_source: source_code(&item.source),
        ttl,
    };
    let data = live
        .api
        .call(&send.request(live.api.info()), &live.codec)
        .await
        .map_err(|e| failed(live, item.local_id, &e))?;
    log::debug!(
        "photo sent: answer keys {:?}",
        data.as_object().map(|o| o.keys().collect::<Vec<_>>())
    );
    Ok(Outcome {
        msg_id: Some(msg_id_of(&data).ok_or(NO_MESSAGE_ID)?),
    })
}

pub(in crate::real) async fn send_files<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    items: Vec<OutgoingItem>,
) {
    for item in items {
        let token = live.attachments.start(item.local_id);
        let result = send_one_file(&live, &conv, &item, &token, false).await;
        live.attachments.finish(item.local_id);
        report(&live, &conv, item.local_id, result);
    }
}

/// A recorded voice message: uploaded as a file, then sent as PC forwards a voice message
/// ([`zalo_client::api::voice`], unverified). The answer's message id acks the row; without one
/// it stays pending until the realtime echo (matched by `clientId`) settles it.
pub(in crate::real) async fn send_voice<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    item: OutgoingItem,
) {
    let result = match dest(&conv) {
        Some(dest) => {
            let token = live.attachments.start(item.local_id);
            let sent = if super::e2ee::attach::encrypted(&live, &dest) {
                send_voice_encrypted(&live, &conv, &dest, &item, &token).await
            } else {
                send_voice_plain(&live, &conv, &dest, &item, &token).await
            };
            live.attachments.finish(item.local_id);
            sent
        }
        None => Err("unknown conversation".to_owned()),
    };
    report(&live, &conv, item.local_id, result);
}

async fn send_voice_plain<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    dest: &Dest,
    item: &OutgoingItem,
    cancel: &CancelToken,
) -> Result<Outcome, String> {
    not_cancelled(cancel)?;
    let traces = &live.outbox.traces;
    traces.stage(item.local_id.0, Stage::Read);
    let data = read_source(&item.source).await?;
    let file_size = data.len() as u64;
    // Before the upload: that already takes the recording out in clear.
    super::e2ee::attach::still_plain(live, conv)?;
    let job = UploadJob {
        e2ee: false,
        kind: UploadKind::File,
        dest: dest.clone(),
        file_name: super::e2ee::attach::upload_name("voice", &item.source.name()),
        client_id: client_id(item.local_id),
        data: data.into(),
        chunk_size: live.chunk_size().await,
    };
    super::e2ee::attach::reachable(live, dest)?;
    traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        progress(live, conv, item.local_id),
    )
    .await
    .map_err(|e| failed(live, item.local_id, &e))?;
    let Uploaded::File { url, .. } = uploaded else {
        return Err(zalor_ui::i18n::t("err.photo_back").to_owned());
    };
    super::e2ee::attach::still_plain(live, conv)?;
    uploaded_at(live, conv, item.local_id, &url);
    let send = zalo_client::api::voice::SendVoice {
        dest: dest.clone(),
        voice_url: url,
        file_size,
        client_id: job.client_id,
        ttl: live.ttl_of_dest(dest),
    };
    live.attachments.commit(item.local_id, cancel)?;
    traces.stage(item.local_id.0, Stage::Send);
    let data = live
        .api
        .call(&send.request(live.api.info()), &live.codec)
        .await
        .map_err(|e| failed(live, item.local_id, &e))?;
    Ok(Outcome {
        msg_id: msg_id_of(&data),
    })
}

/// A voice message of an encrypted chat: the recording is encrypted and uploaded as a file,
/// then sent as PC forwards a voice message (PC has no encrypted send of a new recording of
/// its own). **Unverified.**
async fn send_voice_encrypted<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    dest: &Dest,
    item: &OutgoingItem,
    cancel: &CancelToken,
) -> Result<Outcome, String> {
    not_cancelled(cancel)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Read);
    let (data, key) = super::e2ee::attach::encrypt_bytes(&read_source(&item.source).await?);
    let job = UploadJob {
        e2ee: true,
        kind: UploadKind::File,
        dest: dest.clone(),
        file_name: super::e2ee::attach::upload_name("voice", &item.source.name()),
        client_id: client_id(item.local_id),
        data: data.into(),
        chunk_size: live.chunk_size().await,
    };
    super::e2ee::attach::reachable(live, dest)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        progress(live, conv, item.local_id),
    )
    .await
    .map_err(|e| {
        live.outbox.traces.cause(item.local_id.0, &e);
        error_text(&e)
    })?;
    let Uploaded::File { url, .. } = uploaded else {
        return Err(zalor_ui::i18n::t("err.photo_back").to_owned());
    };
    if url.is_empty() {
        return Err("the upload answered without a link".into());
    }
    let voice_url = super::e2ee::attach::keyed_url(&url, &key);
    uploaded_at(live, conv, item.local_id, &voice_url);
    let what = zalo_e2ee::outgoing::Forward::Voice { voice_url };
    live.attachments.commit(item.local_id, cancel)?;
    live.outbox.traces.stage(item.local_id.0, Stage::Send);
    let id = super::e2ee::attach::send_forward(live, dest, job.client_id, what).await?;
    Ok(Outcome {
        msg_id: Some(id.as_str().to_owned()),
    })
}

/// What [`resend`] sends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::real) enum Resend {
    Photo,
    File,
    Video,
    Voice,
}

/// Sends the file at `path` to `conv` as a new message of `kind`, with no optimistic row: a
/// forward into an encrypted chat.
pub(in crate::real) async fn resend<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    path: &Path,
    kind: Resend,
) -> Result<String, String> {
    let dest = dest(conv).ok_or("unknown conversation")?;
    let item = OutgoingItem {
        local_id: LocalId(u64::try_from(map::now().millis()).unwrap_or_default()),
        source: MediaSource::Path(path.to_owned()),
        size: file_len(path),
    };
    let token = live.attachments.start(item.local_id);
    let sent = match kind {
        Resend::Photo => match read_source(&item.source).await {
            Ok(bytes) => {
                let name = item.source.name();
                let prepared =
                    tokio::task::spawn_blocking(move || photo::prepare(&bytes, &name, true))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()));
                match prepared {
                    Ok(p) => send_one_photo(live, conv, &dest, &item, p, None, &token).await,
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        },
        Resend::File => send_one_file(live, conv, &item, &token, false).await,
        Resend::Video => video::send_one(live, conv, &item, 0, &token).await,
        Resend::Voice => send_voice_encrypted(live, conv, &dest, &item, &token).await,
    };
    live.attachments.finish(item.local_id);
    sent?
        .msg_id
        .ok_or_else(|| zalor_ui::i18n::t("err.no_message_id").to_owned())
}

/// Why a file cannot be sent before uploading it, per the PC defaults.
pub(super) fn file_refusal(name: &str, size: u64) -> Option<String> {
    if upload::is_blocked_file(name) {
        Some(zalor_ui::i18n::tf(
            "err.file_kind",
            &[("e", upload::extension(name))],
        ))
    } else if size > FILE_MAX_BYTES {
        Some(zalor_ui::i18n::tf(
            "err.file_big",
            &[("mb", &(FILE_MAX_BYTES / 1024 / 1024).to_string())],
        ))
    } else {
        None
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one upload, from the file to the send"
)]
async fn send_one_file<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    item: &OutgoingItem,
    cancel: &CancelToken,
    clean: bool,
) -> Result<Outcome, String> {
    not_cancelled(cancel)?;
    let dest = dest(conv).ok_or("unknown conversation")?;
    // An encrypted chat: the file is encrypted before upload (docs/re/e2ee.md §5.4).
    let encrypted = super::e2ee::attach::encrypted(live, &dest);
    let mut name = item.source.name();
    let traces = &live.outbox.traces;
    traces.about(item.local_id.0, failure_log::mime(&[], &name), item.size);
    traces.stage(item.local_id.0, Stage::Read);
    // A folder goes zipped, with what its message says about it.
    let mut folder_info = None;
    let plain = match &item.source {
        MediaSource::Path(p) if p.is_dir() => {
            let p = p.clone();
            let zipped = tokio::task::spawn_blocking(move || folder::zip(&p, clean))
                .await
                .map_err(|e| e.to_string())??;
            name = zipped.name;
            folder_info = Some(zipped.info);
            Plain::Bytes(zipped.data.into())
        }
        MediaSource::Path(p) => {
            if let Some(why) = file_refusal(&name, file_len(p)) {
                return Err(why);
            }
            if clean {
                // Cleaned all the same, before anything is made of it (a checksum, the
                // ciphertext, the upload).
                cleaned_source(&item.source).await?
            } else if encrypted {
                // Encrypted a piece at a time, never whole in memory.
                Plain::Path(p.clone())
            } else {
                Plain::Bytes(read_source(&item.source).await?)
            }
        }
        MediaSource::Bytes { .. } if clean => cleaned_source(&item.source).await?,
        MediaSource::Bytes { data, .. } => Plain::Bytes(data.clone()),
    };
    let size = match &plain {
        Plain::Bytes(b) => b.len() as u64,
        Plain::Path(p) => file_len(p),
        Plain::Clean(s) => s.len,
    };
    if let Some(why) = file_refusal(&name, size) {
        return Err(why);
    }
    let (data, key, checksum, plain_size) = if encrypted {
        let e = super::e2ee::attach::encrypt_to_disk(live, plain, cancel).await?;
        (e.data, Some(e.key), e.md5, e.size)
    } else {
        super::e2ee::attach::still_plain(live, conv)?;
        let (data, checksum) = match plain {
            Plain::Bytes(data) => tokio::task::spawn_blocking(move || {
                let checksum = upload::md5_hex(&data);
                (data.into(), checksum)
            })
            .await
            .map_err(|e| e.to_string()),
            Plain::Clean(stream) => tokio::task::spawn_blocking(move || {
                let checksum = stream.md5()?;
                Ok((stream.upload_data()?, checksum))
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e: std::io::Error| e.to_string()),
            Plain::Path(_) => Err("the file was not read".to_owned()),
        }?;
        (data, None, checksum, size)
    };
    // NFC, as PC sends it (docs/re/attachments.md): macOS names files in pieces.
    let file_name = zalor_model::text::nfc(&name).into_owned();
    let job = UploadJob {
        e2ee: encrypted,
        kind: UploadKind::File,
        dest: dest.clone(),
        file_name: if encrypted {
            super::e2ee::attach::upload_name("file", &file_name)
        } else {
            file_name
        },
        client_id: client_id(item.local_id),
        data,
        chunk_size: live.chunk_size().await,
    };
    super::e2ee::attach::reachable(live, &dest)?;
    traces.stage(item.local_id.0, Stage::Upload);
    let uploaded = upload::upload(
        &live.api,
        &live.codec,
        &live.attachments.hub,
        &job,
        cancel,
        progress(live, conv, item.local_id),
    )
    .await
    .map_err(|e| failed(live, item.local_id, &e))?;
    let Uploaded::File { file_id, url } = uploaded else {
        return Err(zalor_ui::i18n::t("err.photo_back").to_owned());
    };
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    if let Some(key) = &key {
        let file_url = super::e2ee::attach::keyed_url(&url, key);
        // A folder's row has another name than the zip that went up: it gets no link.
        if folder_info.is_none() {
            uploaded_at(live, conv, item.local_id, &file_url);
        }
        let fields = zalo_e2ee::outgoing::FileFields {
            file_id,
            client_id: job.client_id,
            file_name: name,
            file_url,
            size: plain_size,
            checksum,
        };
        live.attachments.commit(item.local_id, cancel)?;
        traces.stage(item.local_id.0, Stage::Send);
        let id = super::e2ee::attach::send_file(live, &dest, fields).await?;
        return Ok(Outcome {
            msg_id: Some(id.as_str().to_owned()),
        });
    }
    super::e2ee::attach::still_plain(live, conv)?;
    if folder_info.is_none() {
        uploaded_at(live, conv, item.local_id, &url);
    }
    let ttl = live.ttl_of_dest(&dest);
    live.attachments.commit(item.local_id, cancel)?;
    traces.stage(item.local_id.0, Stage::Send);
    let send = SendFile {
        dest,
        file_id,
        checksum,
        total_size: job.data.len() as u64,
        file_name: name,
        client_id: job.client_id,
        file_url: url,
        send_source: send_source::DEFAULT,
        ttl,
        folder: folder_info,
    };
    let data = live
        .api
        .call(&send.request(live.api.info()), &live.codec)
        .await
        .map_err(|e| failed(live, item.local_id, &e))?;
    Ok(Outcome {
        msg_id: Some(msg_id_of(&data).ok_or(NO_MESSAGE_ID)?),
    })
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

pub(in crate::real) async fn send_contact<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    contact: String,
) {
    let result = async {
        let dest = dest(&conv).ok_or("unknown conversation")?;
        let qr = GetQr {
            uids: vec![contact.clone()],
        };
        let data = live
            .api
            .call(&qr.request(live.api.info()), &live.codec)
            .await
            .map_err(|e| {
                live.outbox.note(local_id.0, &e);
                format!("could not get the contact's QR code: {e}")
            })?;
        let qr_code_url = GetQr::url_of(&data, &contact).unwrap_or_default();
        if super::e2ee::attach::encrypted(&live, &dest) {
            let client_id = client_id(local_id);
            let id =
                super::e2ee::contact::send(&live, &dest, client_id, &contact, &qr_code_url).await?;
            return Ok(Outcome {
                msg_id: Some(id.as_str().to_owned()),
            });
        }
        super::e2ee::attach::still_plain(&live, &conv)?;
        let ttl = live.ttl_of_dest(&dest);
        let send = SendContactCard {
            dest,
            contact_uid: contact,
            qr_code_url,
            phone: None,
            client_id: client_id(local_id),
            ttl,
        };
        let data = live
            .api
            .call(&send.request(live.api.info()), &live.codec)
            .await
            .map_err(|e| failed(&live, local_id, &e))?;
        Ok::<_, String>(Outcome {
            msg_id: msg_id_of(&data),
        })
    }
    .await;
    report(&live, &conv, local_id, result);
}

pub(in crate::real) async fn send_bank<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    local_id: LocalId,
    card: BankCard,
) {
    let result = async {
        let dest = dest(&conv).ok_or("unknown conversation")?;
        // No E2EE form of this yet; never send it in the clear into an encrypted chat.
        if super::e2ee::attach::encrypted(&live, &dest) {
            return Err(zalor_ui::i18n::t("err.bank_e2ee").to_owned());
        }
        super::e2ee::attach::still_plain(&live, &conv)?;
        let send = SendBankCard {
            dest,
            bin: card.bin,
            account_number: card.account_number,
            holder: upload::normalize_holder(&card.holder),
            cli_msg_id: client_id(local_id),
            ts: map::now().millis(),
        };
        let data = live
            .api
            .call(&send.request(live.api.info()), &live.codec)
            .await
            .map_err(|e| failed(&live, local_id, &e))?;
        Ok::<_, String>(Outcome {
            msg_id: msg_id_of(&data),
        })
    }
    .await;
    report(&live, &conv, local_id, result);
}

async fn load_banks<T: Transport + 'static>(live: Arc<Live<T>>) {
    match live
        .api
        .call(&upload::bank_list_request(), &live.codec)
        .await
    {
        Ok(data) => {
            let banks = upload::parse_bank_list(&data)
                .into_iter()
                .map(|b| Bank {
                    bin: b.bin,
                    short_name: b.short_name,
                    name: b.name,
                    logo_url: b.logo,
                })
                .collect();
            live.emit(ClientEvent::Attach(AttachEvent::BanksLoaded(banks)));
        }
        Err(e) => log::warn!("could not load the bank list: {e}"),
    }
}

/// For a test: holds up whoever cancels one of these ids, after it is marked and its task is
/// woken, as a busy machine can.
#[cfg(test)]
pub(in crate::real) mod slow_cancel {
    use super::{LocalId, Mutex, PoisonError};

    pub(in crate::real) static IDS: Mutex<Vec<LocalId>> = Mutex::new(Vec::new());

    /// Uploads whose send the queue drops late after a sign-out.
    pub(in crate::real) static LATE_DROP: Mutex<Vec<u64>> = Mutex::new(Vec::new());

    pub(in crate::real) async fn before_drop(ids: &[u64]) {
        let late = LATE_DROP
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if ids.iter().any(|id| late.contains(id)) {
            std::future::pending::<()>().await;
        }
    }

    pub(super) fn wait(cancelled: &[LocalId]) {
        let slow = IDS.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if cancelled.iter().any(|id| slow.contains(id)) {
            // In place of this worker, so that the task it just woke does not wait for it too.
            tokio::task::block_in_place(|| {
                std::thread::sleep(std::time::Duration::from_millis(500));
            });
        }
    }
}
