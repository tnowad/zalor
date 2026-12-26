//! Attachments: chunked photo and file upload, photo / file / contact card /
//! bank card send (`docs/re/attachments.md`).
//!
//! **Unverified on the wire.** Nothing here was captured. Shapes come from the
//! official Zalo PC 26.11.20 renderer bundle (cited as `PC@<byte offset>` in
//! `attachments.md`), cross-checked with zca-js@7d514b9c (`uploadAttachment.ts`,
//! `sendMessage.ts`, `sendCard.ts`, `sendBankCard.ts`, `getListBank.ts`; MIT,
//! Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`) where
//! PC is silent. Where they differ, PC wins (`extension`, not zca's
//! `extention`; the URLs come from the `photo_success` / `file_done` control).
//!
//! The flow (PC `RawFile` handler, `__waitAsyncFileInfo`):
//!
//! 1. [`UploadChunk`] posts the file in slices of the server's chunk size
//!    ([`chunk_size_of_server_info`]) to
//!    `photo_original/upload` or `asyncfile/upload` (multipart field
//!    `chunkContent`, encrypted params in the query). `chunkId` is 1-based.
//! 2. The last chunk's answer has `finished` and the `photoId` / `fileId`.
//! 3. The server then pushes a cmd 601 control, `photo_success` (photo URLs)
//!    or `file_done` (file URL); [`DoneHub`] hands it to the waiting upload.
//!    If none comes in [`REPLAY_AFTER`], the last chunk is sent again once;
//!    after [`WAIT_CONTROL`] the upload fails.
//! 4. [`SendPhoto`] / [`SendFile`] send the message.
//!
//! [`upload`] runs steps 1-3 with progress and cancel.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

use crate::codec::{Params, RequestCodec};
use crate::error::{Error, Result};
use crate::hosts::DomainType;
use crate::http::{ApiClient, ApiRequest, ClientInfo, Method, Multipart, Part, Transport};

mod data;
pub use data::{Patch, UploadData};

/// `getDefaultChunkSize()`: bytes per upload chunk when the server sets no
/// `sharefile.chunk_size_file` (PC).
pub const CHUNK_SIZE: usize = 256_000;
/// The smallest `chunk_size_file` taken from the server (PC `getDefaultChunkSize`).
const MIN_CHUNK_SIZE: u64 = 64_000;
/// `upload_file_timeout_replay_last_chunk[0]`: seconds without the control
/// before the last chunk is sent again (PC).
pub const REPLAY_AFTER: Duration = Duration::from_secs(30);
/// `upload_file_timeout_wait_ctrl_event`: total wait for the control (PC).
pub const WAIT_CONTROL: Duration = Duration::from_mins(2);
/// How long a photo waits for `photo_success` when the last chunk already
/// carried URLs (zca-js uses those directly; zalor's choice).
pub const WAIT_PHOTO_WITH_URLS: Duration = Duration::from_secs(10);

/// `DEFAULT_SEND_PHOTO_CONFIG` (PC): photos are fitted into this box...
pub const PHOTO_MAX_DIMENSION: u32 = 2560;
/// ...and re-encoded as JPEG until they are at most this big.
pub const PHOTO_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// First JPEG quality tried (PC `quality: 0.9`); each retry multiplies by
/// [`PHOTO_QUALITY_STEP`].
pub const PHOTO_START_QUALITY: f32 = 0.9;
pub const PHOTO_QUALITY_STEP: f32 = 0.9;
/// `maxInputSize`: a bigger photo is offered as a file instead (PC).
pub const PHOTO_MAX_INPUT_BYTES: u64 = 100 * 1024 * 1024;
/// `maxInputWidth` / `maxInputHeight` (PC).
pub const PHOTO_MAX_INPUT_DIMENSION: u32 = 30_000;
/// `maxFileSize` 300 MB, before the server's `sharefile.max_size_share_file_v3` (PC).
pub const FILE_MAX_BYTES: u64 = 300 * 1024 * 1024;
/// `maxNumberOfFile`: files or photos per pick, before `sharefile.max_file` (PC).
pub const MAX_FILES_PER_SEND: usize = 9;
/// `unsupportFile` (PC), before the server's `restricted_ext_file`.
pub const BLOCKED_EXTENSIONS: &[&str] = &["exe", "cmd", "bat", "com", "lnk", "vbs"];
/// `max_mem` of the share-contact picker (PC).
pub const MAX_CONTACTS_PER_SEND: usize = 9;

/// `jcp.sendSource` codes (PC, `300 + n`).
pub mod send_source {
    pub const DEFAULT: i64 = 300;
    pub const CLICK_ICON_SEND_PHOTO: i64 = 301;
    pub const DRAG_DROP_CHAT_VIEW: i64 = 302;
    pub const DRAG_DROP_INPUT_BOX: i64 = 303;
    pub const COPY_PASTE_TEXT_BOX: i64 = 304;
    pub const SEND_FROM_SCREENSHOT: i64 = 309;
}

/// `msgType` of a forwarded contact card (PC `MSGTYPE_FORWARD_CONTACT`).
pub const MSG_TYPE_CONTACT: i64 = 6;

/// `msgType` of a forwarded or freshly uploaded video (PC `MSGTYPE_FORWARD_VIDEO`, 5).
pub const MSG_TYPE_VIDEO: i64 = 5;

/// A video message needs the video, so a video sent as one is capped like a file (PC has no
/// separate cap for it; `maxFileSize`).
pub const VIDEO_MAX_BYTES: u64 = FILE_MAX_BYTES;

/// Where a message goes: a user (`toid`) or a group (`grid`, without the
/// `g` prefix PC strips).
#[derive(Clone, PartialEq, Eq)]
pub struct Dest {
    pub group: bool,
    pub id: String,
}

zalo_redact::redacted_debug!(struct Dest { group });

impl Dest {
    pub fn user(id: impl Into<String>) -> Self {
        Self {
            group: false,
            id: id.into(),
        }
    }

    pub fn group(id: impl Into<String>) -> Self {
        Self {
            group: true,
            id: id.into(),
        }
    }

    /// `type` in the upload query: 2 for users, 11 for groups.
    pub(crate) fn upload_type(&self) -> &'static str {
        if self.group { "11" } else { "2" }
    }
}

/// Photo or file upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    Photo,
    File,
    /// The video of a video message (PC `uploadMainType` Video, `getInfoUploadVideoFromData`).
    /// Chunks and the `file_done` control work as for a file.
    Video,
    /// The poster of a video message (PC `VideoThumb`, `getInfoUploadVideoThumbFromData`). Works as a
    /// photo: `photoId`, `photo_success`.
    VideoThumb,
    /// The thumbnail of an encrypted photo (PC `PhotoThumb`): a photo upload, `eeType
    /// "thumb"`. **Unverified.**
    PhotoThumb,
}

impl UploadKind {
    fn upload_path(self, group: bool) -> &'static str {
        match (self, group) {
            (Self::Photo | Self::PhotoThumb, false) => "/api/message/photo_original/upload",
            (Self::Photo | Self::PhotoThumb, true) => "/api/group/photo_original/upload",
            (Self::File, false) => "/api/message/asyncfile/upload",
            (Self::File, true) => "/api/group/asyncfile/upload",
            (Self::Video, false) => "/api/message/video/file/upload",
            (Self::Video, true) => "/api/group/video/file/upload",
            (Self::VideoThumb, false) => "/api/message/video/thumb/upload",
            (Self::VideoThumb, true) => "/api/group/video/thumb/upload",
        }
    }

    /// Whether the upload is answered with a `photoId` (and `photo_success`) rather than a `fileId`.
    fn is_photo_like(self) -> bool {
        matches!(self, Self::Photo | Self::VideoThumb | Self::PhotoThumb)
    }
}

/// Bytes per upload chunk by a `getServerInfo` answer: `setttings.features.sharefile.
/// chunk_size_file` when it is at least 64000, else [`CHUNK_SIZE`] (PC `getDefaultChunkSize`,
/// `PC@4066080`; the settings are merged at `PC@8381912`).
pub fn chunk_size_of_server_info(server_info: &Value) -> usize {
    ["setttings", "settings"]
        .into_iter()
        .find_map(|k| {
            let size = server_info
                .get(k)?
                .get("features")?
                .get("sharefile")?
                .get("chunk_size_file")?;
            size.as_u64().or_else(|| size.as_str()?.parse().ok())
        })
        .filter(|n| *n >= MIN_CHUNK_SIZE)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(CHUNK_SIZE)
}

/// The number of chunks for `size` bytes (at least one, for empty files).
pub fn chunk_count(size: usize, chunk_size: usize) -> u32 {
    u32::try_from(size.div_ceil(chunk_size.max(1)).max(1)).unwrap_or(u32::MAX)
}

/// `[start, end)` of 1-based chunk `chunk_id`.
pub fn chunk_range(size: usize, chunk_size: usize, chunk_id: u32) -> (usize, usize) {
    let start = (chunk_id.saturating_sub(1) as usize).saturating_mul(chunk_size);
    (start.min(size), start.saturating_add(chunk_size).min(size))
}

/// One chunk of an upload: `POST {file}/api/{message|group}/{photo_original|asyncfile}/upload`
/// (11772 / 11820 / 11776 / 13000), query `params=<AES>&type=<2|11>`, body
/// `chunkContent`. Params (PC): `totalChunk, fileName, clientId, totalSize,
/// imei, chunkId, toid|grid`. An E2EE upload (the chunks are ciphertext, `docs/re/e2ee.md`
/// §5.4; PC `E2EEFile`, `PC@4068648`) adds `isE2EE: 1` before the destination and
/// `eeType: "normal"` after it (the default config `e2ee.force_upload_normal`).
#[derive(Clone)]
pub struct UploadChunk {
    pub kind: UploadKind,
    pub dest: Dest,
    pub e2ee: bool,
    pub file_name: String,
    pub client_id: i64,
    pub total_size: u64,
    pub total_chunk: u32,
    pub chunk_id: u32,
    pub data: Arc<[u8]>,
}

zalo_redact::redacted_debug!(struct UploadChunk { e2ee, client_id, total_size, total_chunk, chunk_id });

impl UploadChunk {
    pub fn params(&self, info: &ClientInfo) -> Params {
        let p = Params::new()
            .with("totalChunk", self.total_chunk)
            .with("fileName", self.file_name.as_str())
            .with("clientId", self.client_id)
            .with("totalSize", self.total_size)
            .with("imei", info.imei.as_str())
            .with("chunkId", self.chunk_id);
        if self.e2ee {
            let ee = if self.kind == UploadKind::PhotoThumb {
                "thumb"
            } else {
                "normal"
            };
            with_dest(p.with("isE2EE", 1), &self.dest, "toid").with("eeType", ee)
        } else {
            with_dest(p, &self.dest, "toid")
        }
    }

    /// The request, with a fresh multipart boundary.
    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        self.request_with(info, Multipart::new())
    }

    fn request_with(&self, info: &ClientInfo, body: Multipart) -> ApiRequest {
        // PC appends `new File([chunk], fileName)`; a File with no type is sent
        // as application/octet-stream.
        let body = body.part(Part::file(
            "chunkContent",
            self.file_name.as_str(),
            "application/octet-stream",
            self.data.clone(),
        ));
        ApiRequest::post(DomainType::File, self.kind.upload_path(self.dest.group))
            .params(self.params(info))
            .query("type", self.dest.upload_type())
            .multipart(body)
            .timeout(Duration::from_mins(1))
    }
}

fn with_dest(p: Params, dest: &Dest, user_key: &str) -> Params {
    if dest.group {
        p.with("grid", dest.id.as_str())
    } else {
        p.with(user_key, dest.id.as_str())
    }
}

/// The URLs of an uploaded photo (`photo_success` `data`, or the last chunk's
/// answer in zca-js).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PhotoUrls {
    pub thumb: String,
    /// `org`: the uploaded (resized) photo.
    pub normal: String,
    pub hd: String,
    pub thumb_size: Option<i64>,
    pub file_size: Option<i64>,
    pub hd_size: Option<i64>,
}

zalo_redact::redacted_debug!(struct PhotoUrls { thumb_size, file_size, hd_size });

impl PhotoUrls {
    /// PC fills missing URLs from each other (`photo_success` handler).
    fn filled(mut self) -> Self {
        let any = [&self.normal, &self.hd, &self.thumb]
            .into_iter()
            .find(|u| !u.is_empty())
            .cloned()
            .unwrap_or_default();
        for u in [&mut self.normal, &mut self.hd, &mut self.thumb] {
            if u.is_empty() {
                u.clone_from(&any);
            }
        }
        self
    }

    fn is_empty(&self) -> bool {
        self.normal.is_empty() && self.hd.is_empty() && self.thumb.is_empty()
    }
}

/// The answer to one chunk.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ChunkAnswer {
    /// `finished` / `isFinish`: the last chunk was stored.
    pub finished: bool,
    pub photo_id: Option<String>,
    pub file_id: Option<String>,
    /// URLs some answers carry (zca-js reads `normalUrl`, `hdUrl`, `thumbUrl`).
    pub urls: PhotoUrls,
}

zalo_redact::redacted_debug!(struct ChunkAnswer { finished });

impl ChunkAnswer {
    pub fn parse(data: &Value) -> Self {
        let s = |k: &str| id_str(data.get(k)).unwrap_or_default();
        Self {
            finished: truthy(data.get("finished")) || truthy(data.get("isFinish")),
            photo_id: id_str(data.get("photoId")).filter(|i| i != "-1" && i != "0"),
            file_id: id_str(data.get("fileId")).filter(|i| i != "-1" && i != "0"),
            urls: PhotoUrls {
                thumb: s("thumbUrl"),
                normal: s("normalUrl"),
                hd: s("hdUrl"),
                ..PhotoUrls::default()
            },
        }
    }
}

fn id_str(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
        Some(Value::String(s)) => s == "1" || s == "true",
        _ => false,
    }
}

/// A `photo_success` or `file_done` control, routed by its `fileId`.
#[derive(Clone, PartialEq, Eq)]
pub enum UploadDone {
    /// `act_type: "photo_success"`, `act: "photo"`: `content.fileId` is the
    /// `photoId`, `content.data` = `{thumb, org, hd, thumbSize, fileSize, hdSize}`.
    Photo { photo_id: String, urls: PhotoUrls },
    /// `act_type: "file_done"`: `content.fileId`, `content.data.url`.
    File { file_id: String, url: String },
}

zalo_redact::redacted_debug!(
    enum UploadDone {
        Photo,
        File,
    }
);

impl UploadDone {
    /// Reads a cmd 601 control: `act_type`, `act`, the parsed `data`, and the
    /// control item (`{controlId, content:{act_type, act, fileId, data}}`).
    pub fn from_control(act_type: &str, act: &str, data: &Value, raw: &Value) -> Option<Self> {
        let content = raw.get("content").unwrap_or(raw);
        let file_id = id_str(content.get("fileId")).or_else(|| id_str(data.get("fileId")))?;
        match act_type {
            "file_done" => Some(Self::File {
                file_id,
                url: id_str(data.get("url"))?,
            }),
            "photo_success" if act.is_empty() || act == "photo" => {
                let s = |k: &str| id_str(data.get(k)).unwrap_or_default();
                let urls = PhotoUrls {
                    thumb: s("thumb"),
                    normal: s("org"),
                    hd: s("hd"),
                    thumb_size: int(data.get("thumbSize")),
                    file_size: int(data.get("fileSize")),
                    hd_size: int(data.get("hdSize")),
                };
                (!urls.is_empty()).then(|| Self::Photo {
                    photo_id: file_id,
                    urls: urls.filled(),
                })
            }
            _ => None,
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Photo { photo_id, .. } => photo_id,
            Self::File { file_id, .. } => file_id,
        }
    }
}

/// Routes [`UploadDone`] controls to the uploads waiting for them. A control
/// that arrives before its upload starts waiting is kept until it does.
#[derive(Clone, Default)]
pub struct DoneHub(Arc<Mutex<HubInner>>);

#[derive(Default)]
struct HubInner {
    early: HashMap<String, UploadDone>,
    waiting: HashMap<String, oneshot::Sender<UploadDone>>,
}

impl DoneHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hands `done` to its waiter, or keeps it for a later [`Self::wait`].
    pub fn deliver(&self, done: UploadDone) {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let id = done.id().to_owned();
        if let Some(tx) = inner.waiting.remove(&id) {
            let _ = tx.send(done);
        } else {
            // Bounded: controls for uploads of other devices pile up here.
            if inner.early.len() >= 64 {
                inner.early.clear();
            }
            inner.early.insert(id, done);
        }
    }

    /// Waits up to `timeout` for the control of upload `id`.
    pub async fn wait(&self, id: &str, timeout: Duration) -> Option<UploadDone> {
        let rx = {
            let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(done) = inner.early.remove(id) {
                return Some(done);
            }
            let (tx, rx) = oneshot::channel();
            inner.waiting.insert(id.to_owned(), tx);
            rx
        };
        let got = tokio::time::timeout(timeout, rx).await.ok()?.ok();
        if got.is_none() {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .waiting
                .remove(id);
        }
        got
    }
}

/// Cancels an upload from another task.
#[derive(Clone, Debug)]
pub struct CancelToken(Arc<watch::Sender<bool>>);

impl CancelToken {
    pub fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once [`Self::cancel`] was called.
    pub async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|c| *c).await;
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

/// What to upload.
#[derive(Clone)]
pub struct UploadJob {
    pub kind: UploadKind,
    pub dest: Dest,
    /// The data is already encrypted for an E2EE chat ([`UploadChunk::e2ee`]).
    pub e2ee: bool,
    pub file_name: String,
    pub client_id: i64,
    pub data: UploadData,
    pub chunk_size: usize,
}

zalo_redact::redacted_debug!(struct UploadJob { e2ee, client_id, chunk_size });

/// A finished upload.
#[derive(Clone, PartialEq, Eq)]
pub enum Uploaded {
    Photo { photo_id: String, urls: PhotoUrls },
    File { file_id: String, url: String },
}

zalo_redact::redacted_debug!(
    enum Uploaded {
        Photo,
        File,
    }
);

/// Why an upload stopped, besides API and transport errors.
pub fn cancelled_error() -> Error {
    Error::Storage("upload cancelled".into())
}

/// Whether `e` is [`cancelled_error`].
pub fn is_cancelled(e: &Error) -> bool {
    matches!(e, Error::Storage(m) if m == "upload cancelled")
}

/// Which chunk the server refused, in numbers only: the first of several points at the chunk
/// size or the request, a later one at the counting.
fn log_failed_chunk(e: &Error, job: &UploadJob, chunk_id: u32, total_chunk: u32) {
    if !is_cancelled(e) {
        log::warn!(
            "upload chunk {chunk_id} of {total_chunk} failed: up to {} bytes each, {} in all",
            job.chunk_size,
            job.data.len(),
        );
    }
}

/// Uploads `job` chunk by chunk, then waits for its control on `hub`.
/// `progress(sent, total)` is called after each chunk. Chunks go one at a
/// time (PC sends up to 12 of a 20 MB part in parallel).
pub async fn upload<T: Transport>(
    api: &ApiClient<T>,
    codec: &dyn RequestCodec,
    hub: &DoneHub,
    job: &UploadJob,
    cancel: &CancelToken,
    mut progress: impl FnMut(u64, u64),
) -> Result<Uploaded> {
    let size = job.data.len();
    let total = size as u64;
    let total_chunk = chunk_count(size, job.chunk_size);
    let chunk = |chunk_id: u32| {
        let (a, b) = chunk_range(size, job.chunk_size, chunk_id);
        Ok::<_, Error>(UploadChunk {
            kind: job.kind,
            dest: job.dest.clone(),
            e2ee: job.e2ee,
            file_name: job.file_name.clone(),
            client_id: job.client_id,
            total_size: total,
            total_chunk,
            chunk_id,
            data: job.data.read(a, b)?,
        })
    };
    let send = |c: UploadChunk| async move {
        let req = c.request(api.info());
        tokio::select! {
            r = api.call(&req, codec) => r.map(|d| ChunkAnswer::parse(&d)),
            () = cancel.cancelled() => Err(cancelled_error()),
        }
    };

    let mut last = ChunkAnswer::default();
    for chunk_id in 1..=total_chunk {
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        last = send(chunk(chunk_id)?)
            .await
            .inspect_err(|e| log_failed_chunk(e, job, chunk_id, total_chunk))?;
        log::debug!(
            "upload chunk {chunk_id}/{total_chunk} ({} of {total} bytes) answered: finished {}, id {}",
            chunk_range(size, job.chunk_size, chunk_id).1,
            last.finished,
            last.photo_id.is_some() || last.file_id.is_some(),
        );
        progress(chunk_range(size, job.chunk_size, chunk_id).1 as u64, total);
    }
    let id = if job.kind.is_photo_like() {
        last.photo_id.clone()
    } else {
        last.file_id.clone()
    };
    let Some(id) = id.filter(|_| last.finished) else {
        return Err(Error::Envelope(
            "the last chunk's answer has no finished flag (ECLIENT_NO_FINISH_FLAG)".into(),
        ));
    };

    let id_ref = id.as_str();
    let wait = |t: Duration| async move {
        tokio::select! {
            d = hub.wait(id_ref, t) => Ok(d),
            () = cancel.cancelled() => Err(cancelled_error()),
        }
    };
    let chunk_urls = (!last.urls.is_empty()).then(|| last.urls.clone().filled());
    let first_wait = match (job.kind.is_photo_like(), &chunk_urls) {
        (true, Some(_)) => WAIT_PHOTO_WITH_URLS,
        _ => REPLAY_AFTER,
    };
    let mut done = wait(first_wait).await?;
    log::debug!(
        "upload control after the last chunk: {} (chunk urls {})",
        done.is_some(),
        chunk_urls.is_some()
    );
    if done.is_none() && chunk_urls.is_none() {
        log::info!("no upload control after {REPLAY_AFTER:?}; sending the last chunk again");
        // A failed replay is not fatal: the control may still come.
        if let Err(e) = send(chunk(total_chunk)?).await {
            if is_cancelled(&e) {
                return Err(e);
            }
            log::warn!("replaying the last chunk failed: {e}");
        }
        done = wait(WAIT_CONTROL.saturating_sub(REPLAY_AFTER)).await?;
    }
    match (done, job.kind.is_photo_like(), chunk_urls) {
        (Some(UploadDone::Photo { photo_id, urls }), true, _) => {
            Ok(Uploaded::Photo { photo_id, urls })
        }
        (Some(UploadDone::File { file_id, url }), false, _) => Ok(Uploaded::File { file_id, url }),
        (None, true, Some(urls)) => Ok(Uploaded::Photo {
            photo_id: id.clone(),
            urls,
        }),
        _ => Err(Error::Envelope(format!(
            "no upload control (photo_success/file_done) for {id}"
        ))),
    }
}

/// Album fields of one photo (`photoBundle`, PC `_uploadImg`), sent at the
/// top level when two or more photos go together.
#[derive(Clone, PartialEq, Eq)]
pub struct AlbumInfo {
    /// A fresh client id, as a string, shared by the album.
    pub group_layout_id: String,
    pub total_item_in_group: u32,
    /// 0-based position in the album.
    pub id_in_group: u32,
}

zalo_redact::redacted_debug!(struct AlbumInfo { total_item_in_group, id_in_group });

/// Album fields for `count` photos (none for a single photo).
pub fn album(group_layout_id: i64, count: usize) -> Vec<Option<AlbumInfo>> {
    let total = u32::try_from(count).unwrap_or(u32::MAX);
    (0..total)
        .map(|i| {
            (count > 1).then(|| AlbumInfo {
                group_layout_id: group_layout_id.to_string(),
                total_item_in_group: total,
                id_in_group: i,
            })
        })
        .collect()
}

/// `POST {file}/api/{message|group}/photo_original/send` (11773 / 11826).
///
/// Params (PC `sendMsgPhotoAsync` + `getFileAsyncItem` + `buildParams`):
/// `photoId, clientId, desc, width, height, [groupLayoutId,
/// totalItemInGroup, isGroupLayout, idInGroup], toid|grid, rawUrl,
/// thumbUrl, normalUrl|oriUrl, hdUrl, thumbSize, fileSize, hdSize, language,
/// zsource, jcp, ttl, imei`. `previewThumb`, `skeletonLayout` and
/// `extMsgProp` are not sent (their shapes are unknown).
#[derive(Clone)]
pub struct SendPhoto {
    pub dest: Dest,
    pub photo_id: String,
    pub client_id: i64,
    pub desc: String,
    pub width: u32,
    pub height: u32,
    pub album: Option<AlbumInfo>,
    pub urls: PhotoUrls,
    pub send_source: i64,
    pub ttl: i64,
}

zalo_redact::redacted_debug!(struct SendPhoto { client_id, width, height, send_source, ttl });

impl SendPhoto {
    pub fn params(&self, info: &ClientInfo) -> Params {
        let mut p = Params::new()
            .with("photoId", self.photo_id.as_str())
            .with("clientId", self.client_id)
            .with("desc", self.desc.as_str())
            .with("width", self.width)
            .with("height", self.height);
        if let Some(a) = &self.album {
            p = p
                .with("groupLayoutId", a.group_layout_id.as_str())
                .with("totalItemInGroup", a.total_item_in_group)
                .with("isGroupLayout", 1)
                .with("idInGroup", a.id_in_group);
        }
        p = with_dest(p, &self.dest, "toid")
            .with("rawUrl", self.urls.normal.as_str())
            .with("thumbUrl", self.urls.thumb.as_str());
        p = p.with(
            if self.dest.group {
                "oriUrl"
            } else {
                "normalUrl"
            },
            self.urls.normal.as_str(),
        );
        p = p.with("hdUrl", self.urls.hd.as_str());
        for (k, v) in [
            ("thumbSize", self.urls.thumb_size),
            ("fileSize", self.urls.file_size),
            ("hdSize", self.urls.hd_size),
        ] {
            if let Some(v) = v {
                p = p.with(k, v);
            }
        }
        p.with("language", info.language.as_str())
            .with("zsource", -1)
            .with("jcp", json!({"sendSource": self.send_source}).to_string())
            .with("ttl", self.ttl)
            .with("imei", info.imei.as_str())
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/photo_original/send"
        } else {
            "/api/message/photo_original/send"
        };
        ApiRequest::post(DomainType::File, path).params(self.params(info))
    }
}

/// `MD5` of the whole file, lowercase hex (PC: `SparkMD5` over 2 MB slices).
pub use zalo_proto::md5_hex;

/// `getExtension(name)`: the text after the last dot, or "".
pub fn extension(file_name: &str) -> &str {
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

/// Whether PC refuses to send a file with this name (`unsupportFile`).
pub fn is_blocked_file(file_name: &str) -> bool {
    let ext = extension(file_name).to_ascii_lowercase();
    BLOCKED_EXTENSIONS.contains(&ext.as_str())
}

/// `POST {file}/api/{message|group}/asyncfile/msg` (11777 / 13001).
///
/// Params (PC `sendMsgFileAsync` + `getFileAsyncItem`): `fileId, checksum,
/// checksumSha, extension, totalSize, fileName, clientId, fType, fileCount,
/// fdata, toid|grid, fileUrl, zsource, jcp, ttl[, imei]` (`imei` for 1-1
/// only).
#[derive(Clone)]
pub struct SendFile {
    pub dest: Dest,
    pub file_id: String,
    /// [`md5_hex`] of the file.
    pub checksum: String,
    pub total_size: u64,
    pub file_name: String,
    pub client_id: i64,
    pub file_url: String,
    pub send_source: i64,
    pub ttl: i64,
    /// Set when the file is a zipped folder.
    pub folder: Option<FolderInfo>,
}

zalo_redact::redacted_debug!(struct SendFile { total_size, client_id, send_source, ttl });

/// What a folder's file message says about it (`fType` 2, `FILE_FTYPE.FOLDER`).
#[derive(Clone, PartialEq, Eq)]
pub struct FolderInfo {
    pub file_count: usize,
    /// JSON text: `{type, cntImg, total, ver, suffix}`.
    pub fdata: String,
}

zalo_redact::redacted_debug!(struct FolderInfo { file_count });

impl SendFile {
    pub fn params(&self, info: &ClientInfo) -> Params {
        let p = Params::new()
            .with("fileId", self.file_id.as_str())
            .with("checksum", self.checksum.as_str())
            .with("checksumSha", "")
            .with("extension", extension(&self.file_name))
            .with("totalSize", self.total_size)
            .with("fileName", self.file_name.as_str())
            .with("clientId", self.client_id)
            .with("fType", if self.folder.is_some() { 2 } else { 1 })
            .with(
                "fileCount",
                self.folder.as_ref().map_or(0, |f| f.file_count),
            )
            .with(
                "fdata",
                self.folder.as_ref().map_or("{}", |f| f.fdata.as_str()),
            );
        let p = with_dest(p, &self.dest, "toid")
            .with("fileUrl", self.file_url.as_str())
            .with("zsource", -1)
            .with("jcp", json!({"sendSource": self.send_source}).to_string())
            .with("ttl", self.ttl);
        if self.dest.group {
            p
        } else {
            p.with("imei", info.imei.as_str())
        }
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/asyncfile/msg"
        } else {
            "/api/message/asyncfile/msg"
        };
        ApiRequest::post(DomainType::File, path).params(self.params(info))
    }
}

/// `POST {friend}/api/friend/mget-qr` (12128) `{fids:[uid, ...]}`: the
/// profile QR image URL of each user, as `{uid: url}` (PC `getQRProfileUser`).
#[derive(Clone)]
pub struct GetQr {
    pub uids: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct GetQr {}
);

impl GetQr {
    pub fn request(&self, _info: &ClientInfo) -> ApiRequest {
        ApiRequest::post(DomainType::Friend, "/api/friend/mget-qr")
            .params(Params::new().with("fids", self.uids.clone()))
    }

    /// The URL of `uid` in the answer.
    pub fn url_of(data: &Value, uid: &str) -> Option<String> {
        id_str(data.get(uid))
    }
}

/// A contact card: `POST {file}/api/{message|group}/forward` (11199 / 11818).
///
/// Params (PC `forwardMessage`, share-contact branch): 1-1 `toId, imei,
/// ttl, msgType, clientId, msgInfo`; group `grid, visibility, ttl, msgType,
/// clientId, msgInfo`. `msgInfo` = JSON string of `{contactUid, qrCodeUrl[,
/// phone]}`. No `zsource`, no `nretry`.
#[derive(Clone)]
pub struct SendContactCard {
    pub dest: Dest,
    pub contact_uid: String,
    pub qr_code_url: String,
    /// Sent only when the user ticks "send with phone number".
    pub phone: Option<String>,
    pub client_id: i64,
    pub ttl: i64,
}

zalo_redact::redacted_debug!(struct SendContactCard { client_id, ttl });

impl SendContactCard {
    pub fn msg_info(&self) -> String {
        let mut info = Params::new()
            .with("contactUid", self.contact_uid.as_str())
            .with("qrCodeUrl", self.qr_code_url.as_str());
        if let Some(phone) = &self.phone {
            info = info.with("phone", phone.as_str());
        }
        info.to_json()
    }

    pub fn params(&self, info: &ClientInfo) -> Params {
        let p = if self.dest.group {
            Params::new()
                .with("grid", self.dest.id.as_str())
                .with("visibility", 0)
        } else {
            Params::new()
                .with("toId", self.dest.id.as_str())
                .with("imei", info.imei.as_str())
        };
        p.with("ttl", self.ttl)
            .with("msgType", MSG_TYPE_CONTACT)
            .with("clientId", self.client_id)
            .with("msgInfo", self.msg_info())
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/forward"
        } else {
            "/api/message/forward"
        };
        ApiRequest::post(DomainType::File, path).params(self.params(info))
    }
}

/// A video message: `POST {file}/api/{message|group}/forward` (11199 / 11818), `msgType` 5.
///
/// PC `sendVideoMessage` uploads the video (`video/file/upload`) and its poster
/// (`video/thumb/upload`), then calls `_forwardMessages(..., MSGTYPE_FORWARD_VIDEO)` ->
/// `forwardMessage`. Params as [`SendContactCard`]; `msgInfo` is the JSON string of
/// `{videoUrl, thumbUrl, duration (ms), width, height, fileSize, title}`. PC defaults the duration
/// to 1 when unknown. `properties` and `videoRotation` are left out (`videoRotation` is behind
/// `enable_forward_video_rotation`). **Unverified on the wire.**
#[derive(Clone)]
pub struct SendVideo {
    pub dest: Dest,
    pub video_url: String,
    pub thumb_url: String,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub file_size: u64,
    /// The caption; empty for none.
    pub title: String,
    pub client_id: i64,
    pub ttl: i64,
}

zalo_redact::redacted_debug!(struct SendVideo { duration_ms, width, height, file_size, client_id, ttl });

impl SendVideo {
    pub fn msg_info(&self) -> String {
        Params::new()
            .with("videoUrl", self.video_url.as_str())
            .with("thumbUrl", self.thumb_url.as_str())
            .with("duration", self.duration_ms.max(1))
            .with("width", self.width)
            .with("height", self.height)
            .with("fileSize", self.file_size)
            .with("title", self.title.as_str())
            .to_json()
    }

    pub fn params(&self, info: &ClientInfo) -> Params {
        let p = if self.dest.group {
            Params::new()
                .with("grid", self.dest.id.as_str())
                .with("visibility", 0)
        } else {
            Params::new()
                .with("toId", self.dest.id.as_str())
                .with("imei", info.imei.as_str())
        };
        p.with("ttl", self.ttl)
            .with("msgType", MSG_TYPE_VIDEO)
            .with("clientId", self.client_id)
            .with("msgInfo", self.msg_info())
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        let path = if self.dest.group {
            "/api/group/forward"
        } else {
            "/api/message/forward"
        };
        ApiRequest::post(DomainType::File, path).params(self.params(info))
    }
}

/// A bank card: `POST {zimsg}/api/transfer/card` (15220).
///
/// Params (PC, the "send bank account" menu): `binBank` (number),
/// `numAccBank`, `nameAccBank`, `cliMsgId` (number), `tsMsg` (number),
/// `destUid`, `destType` (0 user, 1 group). No `imei`. The server builds the
/// card message.
#[derive(Clone)]
pub struct SendBankCard {
    pub dest: Dest,
    pub bin: String,
    pub account_number: String,
    pub holder: String,
    pub cli_msg_id: i64,
    pub ts: i64,
}

zalo_redact::redacted_debug!(struct SendBankCard { cli_msg_id, ts });

impl SendBankCard {
    pub fn params(&self, _info: &ClientInfo) -> Params {
        let bin: Value = self
            .bin
            .parse::<i64>()
            .map_or_else(|_| Value::from(self.bin.as_str()), Value::from);
        Params::new()
            .with("binBank", bin)
            .with("numAccBank", self.account_number.as_str())
            .with("nameAccBank", self.holder.as_str())
            .with("cliMsgId", self.cli_msg_id)
            .with("tsMsg", self.ts)
            .with("destUid", self.dest.id.as_str())
            .with("destType", i64::from(self.dest.group))
    }

    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        ApiRequest::post(DomainType::ZinstantMsg, "/api/transfer/card").params(self.params(info))
    }
}

/// `GET {zimsg}/api/transfer/conf` (15309), no params: the bank list,
/// `{banks:[{bin, logo, name, name_eng, short_name, search_key_word}]}`.
pub fn bank_list_request() -> ApiRequest {
    ApiRequest::new(
        Method::Get,
        crate::http::Target::Domain(DomainType::ZinstantMsg, "/api/transfer/conf".into()),
    )
}

/// One bank of `transfer/conf`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct BankEntry {
    pub bin: String,
    pub short_name: String,
    pub name: String,
    pub logo: Option<String>,
}

zalo_redact::redacted_debug!(
    struct BankEntry {}
);

/// The banks of a `transfer/conf` answer.
pub fn parse_bank_list(data: &Value) -> Vec<BankEntry> {
    data.get("banks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some(BankEntry {
                bin: id_str(b.get("bin"))?,
                short_name: id_str(b.get("short_name")).unwrap_or_default(),
                name: id_str(b.get("name")).unwrap_or_default(),
                logo: id_str(b.get("logo")),
            })
        })
        .collect()
}

/// Holder name as the official form keeps it: upper case, Vietnamese
/// diacritics removed, single spaces (`/^[A-Za-z0-9]+( [A-Za-z0-9]+)*$/`).
pub fn normalize_holder(name: &str) -> String {
    let folded: String = name.chars().map(fold_vietnamese).collect();
    folded
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn fold_vietnamese(c: char) -> char {
    const GROUPS: &[(&str, char)] = &[
        ("àáạảãâầấậẩẫăằắặẳẵ", 'a'),
        ("ÀÁẠẢÃÂẦẤẬẨẪĂẰẮẶẲẴ", 'A'),
        ("èéẹẻẽêềếệểễ", 'e'),
        ("ÈÉẸẺẼÊỀẾỆỂỄ", 'E'),
        ("ìíịỉĩ", 'i'),
        ("ÌÍỊỈĨ", 'I'),
        ("òóọỏõôồốộổỗơờớợởỡ", 'o'),
        ("ÒÓỌỎÕÔỒỐỘỔỖƠỜỚỢỞỠ", 'O'),
        ("ùúụủũưừứựửữ", 'u'),
        ("ÙÚỤỦŨƯỪỨỰỬỮ", 'U'),
        ("ỳýỵỷỹ", 'y'),
        ("ỲÝỴỶỸ", 'Y'),
        ("đ", 'd'),
        ("Đ", 'D'),
    ];
    GROUPS
        .iter()
        .find(|(set, _)| set.contains(c))
        .map_or(c, |(_, base)| *base)
}

/// Whether the official form would accept these (`/^[A-Za-z0-9]{1,19}$/`
/// for the number, 5-50 chars of `[A-Za-z0-9 ]` for the holder).
pub fn valid_bank_account(number: &str, holder: &str) -> bool {
    let number_ok =
        (1..=19).contains(&number.len()) && number.chars().all(|c| c.is_ascii_alphanumeric());
    let holder_ok = (5..=50).contains(&holder.len())
        && holder == holder.trim()
        && !holder.contains("  ")
        && holder
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ');
    number_ok && holder_ok
}

#[cfg(test)]
mod tests;
