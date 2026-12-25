//! One request ("session"): cmd 590, the phone's 601 controls until every batch is announced,
//! the downloads and decryption, then cmd 591.
//!
//! [`Collector`] is the sans-IO part (control events in, a step and a timer out), modelled on
//! the official session (`Vo`, steps `Go`) with zca-js's timer handling; [`run_session`] does the
//! I/O around it.

use std::collections::BTreeMap;
use std::time::Duration;

use rand_core::OsRng;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use zalo_realtime::{Sync2Control, TransferStatus, UploadBatch};
use zalo_sync::chunks::{
    BatchType, DisposeReason, SyncDeviceStatus, batch_error_name, split_chunks,
};
use zalo_sync::keys::KeyPair;
use zalo_sync::sync::{SessionRecord, decrypt_message, decrypt_metadata};

use super::identity::SyncIdentity;
use super::run::BatchFailure;
use super::wire::{self, Query, short, url_shape};
use super::{RequestKind, SyncError, SyncEvent, SyncIo, SyncOptions, TimeoutKind};

/// What one request asks for.
pub(crate) struct SessionSpec {
    pub kind: RequestKind,
    pub priority: i64,
    pub queries: Vec<Query>,
    pub ussidx: u32,
    pub temp_key: String,
}

/// Decrypted and decompressed chunk payloads (protobuf bytes), and the parts the phone failed.
#[derive(Default)]
pub(crate) struct SessionOutput {
    pub chunks: Vec<Vec<u8>>,
    pub failures: Vec<BatchFailure>,
    /// The sender identity keys of the metadata ciphers.
    pub sender_keys: Vec<Vec<u8>>,
}

zalo_redact::redacted_debug!(
    struct SessionOutput {}
);

/// Shared state of a run that every session uses.
pub(crate) struct Ctx<'a, I> {
    pub io: &'a I,
    pub controls: &'a mut mpsc::UnboundedReceiver<Sync2Control>,
    pub identity: &'a mut SyncIdentity,
    pub options: &'a SyncOptions,
    pub cancel: Option<watch::Receiver<bool>>,
    pub on_event: &'a mut (dyn FnMut(SyncEvent) + Send),
}

impl<I> Ctx<'_, I> {
    pub fn emit(&mut self, event: SyncEvent) {
        (self.on_event)(event);
    }
}

/// What a control event did to the session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Not for this session, or nothing to do.
    Ignored,
    /// Progress; keep waiting.
    Continue,
    /// The phone is idle: send cmd 592 (once).
    WakeUp,
    /// Every batch up to `isLast` has been announced.
    Fulfilled,
    /// The phone ended the session.
    Failed(SyncDeviceStatus),
}

/// Collects the 601 controls of one `syncId` and keeps the timer.
pub(crate) struct Collector {
    pub sync_id: String,
    pub kind: RequestKind,
    pub batches: BTreeMap<i64, UploadBatch>,
    pub total: Option<i64>,
    pub confirmed: bool,
    pub wake_sent: bool,
    pub deadline: Instant,
    pub timer: TimeoutKind,
    confirm_timeout: Duration,
    batch_timeout: Duration,
    wakeup_timeout: Duration,
}

impl Collector {
    /// A collector right after the 590 answer: the confirm timer runs (the phone answers with
    /// its status first; silence means it is offline).
    pub fn new(sync_id: &str, kind: RequestKind, options: &SyncOptions, now: Instant) -> Self {
        Self {
            sync_id: sync_id.to_owned(),
            kind,
            batches: BTreeMap::new(),
            total: None,
            confirmed: false,
            wake_sent: false,
            deadline: now + options.confirm_timeout,
            timer: TimeoutKind::Confirm,
            confirm_timeout: options.confirm_timeout,
            batch_timeout: options.batch_timeout,
            wakeup_timeout: options.wakeup_timeout,
        }
    }

    fn arm(&mut self, kind: TimeoutKind, now: Instant) {
        self.timer = kind;
        self.deadline = now
            + match kind {
                TimeoutKind::Confirm => self.confirm_timeout,
                TimeoutKind::Batch => self.batch_timeout,
                TimeoutKind::WakeUp => self.wakeup_timeout,
            };
    }

    pub fn is_fulfilled(&self) -> bool {
        self.total
            .is_some_and(|t| usize::try_from(t).is_ok_and(|t| self.batches.len() >= t))
    }

    /// Applies one control. `events` receives the progress to report.
    pub fn on_control(
        &mut self,
        control: Sync2Control,
        now: Instant,
        events: &mut Vec<SyncEvent>,
    ) -> Step {
        match control {
            Sync2Control::Status(s) => self.on_status(&s, now, events),
            Sync2Control::UploadBatch(b) | Sync2Control::Error(b) => self.on_batch(b, now, events),
            _ => Step::Ignored,
        }
    }

    fn on_status(&mut self, s: &TransferStatus, now: Instant, events: &mut Vec<SyncEvent>) -> Step {
        if s.sync_id != self.sync_id {
            log::debug!(
                "sync2: status for another syncId ({}..), ignored",
                short(&s.sync_id)
            );
            return Step::Ignored;
        }
        if s.from_device.is_some_and(|d| d != wire::TO_MOBILE) {
            log::debug!(
                "sync2: status from device {:?}, not the phone; ignored",
                s.from_device
            );
            return Step::Ignored;
        }
        let Some(status) = s.status.and_then(SyncDeviceStatus::from_code) else {
            log::warn!("sync2: unknown phone status {:?}", s.status);
            return Step::Ignored;
        };
        log::debug!(
            "sync2: [{}..] phone status {} ({status:?})",
            short(&self.sync_id),
            s.status.unwrap_or_default()
        );
        events.push(SyncEvent::Phone(status));
        if status.is_fatal() {
            return Step::Failed(status);
        }
        match status {
            SyncDeviceStatus::WaitingConfirm => {
                events.push(SyncEvent::ApprovalNeeded);
                self.arm(TimeoutKind::Confirm, now);
            }
            SyncDeviceStatus::Idle => {
                self.arm(TimeoutKind::WakeUp, now);
                if !self.wake_sent {
                    self.wake_sent = true;
                    return Step::WakeUp;
                }
            }
            SyncDeviceStatus::Confirmed | SyncDeviceStatus::BypassConfirmed => {
                self.confirmed = true;
                self.arm(TimeoutKind::Batch, now);
            }
            _ => self.arm(TimeoutKind::Batch, now),
        }
        Step::Continue
    }

    fn on_batch(&mut self, b: UploadBatch, now: Instant, events: &mut Vec<SyncEvent>) -> Step {
        if b.sync_id != self.sync_id {
            log::debug!(
                "sync2: batch for another syncId ({}..), ignored",
                short(&b.sync_id)
            );
            return Step::Ignored;
        }
        let Some(idx) = b.idx else {
            log::warn!("sync2: batch without idx, ignored");
            return Step::Ignored;
        };
        log::debug!(
            "sync2: [{}..] batch idx {idx} isLast {} batchType {:?} err {} ({}) scopes {} url {}",
            short(&self.sync_id),
            b.is_last,
            b.batch_type,
            b.err,
            batch_error_name(b.err),
            b.scopes.len(),
            b.msg_url
                .as_deref()
                .map_or_else(|| "-".to_owned(), url_shape),
        );
        if b.is_last {
            self.total = Some(idx + 1);
        }
        let failed = b.err != 0;
        let new = !self.batches.contains_key(&idx);
        if new {
            self.batches.insert(idx, b);
        }
        events.push(SyncEvent::Batch {
            kind: self.kind,
            idx,
            received: self.batches.len(),
            total: self.total,
            failed,
        });
        if self.is_fulfilled() {
            return Step::Fulfilled;
        }
        self.arm(TimeoutKind::Batch, now);
        Step::Continue
    }
}

/// Waits until `cancel` says so; forever when there is no cancel channel or it is gone.
async fn cancelled(cancel: &mut Option<watch::Receiver<bool>>) {
    let Some(rx) = cancel else {
        return std::future::pending().await;
    };
    loop {
        if *rx.borrow_and_update() {
            return;
        }
        if rx.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

/// Runs one request end to end. On every outcome after the 590 answer, cmd 591 is sent with the
/// matching reason.
pub(crate) async fn run_session<I: SyncIo>(
    ctx: &mut Ctx<'_, I>,
    spec: SessionSpec,
) -> Result<SessionOutput, SyncError> {
    let sync_id = wire::new_sync_id();
    let ek = KeyPair::generate(&mut OsRng);
    let body = wire::request_body(
        &sync_id,
        &ek.public,
        ctx.identity.public_key(),
        &spec.temp_key,
        &ctx.options.device_name,
        spec.kind.wire(),
        spec.priority,
        &spec.queries,
        ctx.options.batch_size,
        spec.ussidx,
    );
    log::debug!(
        "sync2: cmd 590 [{}..] type {} priority {} queries {} ussidx {} tempKey {}",
        short(&sync_id),
        spec.kind.wire(),
        spec.priority,
        spec.queries.len(),
        spec.ussidx,
        if spec.temp_key.is_empty() {
            "no"
        } else {
            "yes"
        },
    );
    ctx.identity.add_pending(&sync_id);
    let answer = ctx
        .io
        .request(wire::CMD_REQUEST, body, ctx.options.request_timeout)
        .await;
    let answer = match answer {
        Ok(a) => a,
        Err(zalo_realtime::RequestError::Server { code, message }) => {
            log::debug!("sync2: cmd 590 answer: server error {code} ({message})");
            // The server answered, so there is no session to dispose.
            ctx.identity.remove_pending(&sync_id);
            return Err(if code == wire::NOT_SUPPORTED {
                SyncError::NotSupported
            } else {
                SyncError::Refused(code)
            });
        }
        Err(e) => {
            log::debug!("sync2: cmd 590 failed: {e}");
            // Unknown whether the server saw it: dispose to be safe (kept pending if that fails).
            dispose(ctx, &sync_id, DisposeReason::Error).await;
            return Err(e.into());
        }
    };
    log::debug!(
        "sync2: cmd 590 answer keys [{}] err {}",
        wire::keys_of(&answer),
        wire::answer_code(&answer)
    );
    if let Err(e) = wire::check_request_answer(&answer) {
        ctx.identity.remove_pending(&sync_id);
        return Err(e);
    }
    ctx.emit(SyncEvent::Requested {
        kind: spec.kind,
        index: spec.ussidx,
        partitions: spec
            .queries
            .iter()
            .filter(|q| !q.partition.is_empty())
            .count(),
    });

    let collected = collect(ctx, &sync_id, spec.kind).await;
    let result = match collected {
        Ok(batches) => process(ctx, spec.kind, &ek, batches).await,
        Err(e) => Err(e),
    };
    let reason = match &result {
        Ok(_) => DisposeReason::Success,
        Err(
            SyncError::Cancelled
            | SyncError::Phone(SyncDeviceStatus::UserReject | SyncDeviceStatus::UserCancel),
        ) => DisposeReason::UserCancel,
        Err(_) => DisposeReason::Error,
    };
    dispose(ctx, &sync_id, reason).await;
    result
}

/// Waits for the phone until every batch is announced.
async fn collect<I: SyncIo>(
    ctx: &mut Ctx<'_, I>,
    sync_id: &str,
    kind: RequestKind,
) -> Result<Vec<UploadBatch>, SyncError> {
    let mut c = Collector::new(sync_id, kind, ctx.options, Instant::now());
    let mut cancel = ctx.cancel.clone();
    loop {
        let control = tokio::select! {
            biased;
            () = cancelled(&mut cancel) => return Err(SyncError::Cancelled),
            control = ctx.controls.recv() => control.ok_or(SyncError::ControlsClosed)?,
            () = tokio::time::sleep_until(c.deadline) => {
                log::debug!("sync2: [{}..] timeout {:?}", short(sync_id), c.timer);
                return Err(SyncError::Timeout(c.timer));
            }
        };
        let mut events = Vec::new();
        let step = c.on_control(control, Instant::now(), &mut events);
        for e in events {
            ctx.emit(e);
        }
        match step {
            Step::Ignored | Step::Continue => {}
            Step::WakeUp => {
                log::debug!("sync2: cmd 592 [{}..]", short(sync_id));
                match ctx
                    .io
                    .request(
                        wire::CMD_WAKE_UP,
                        wire::wake_up_body(sync_id),
                        Duration::from_secs(3),
                    )
                    .await
                {
                    Ok(a) => log::debug!("sync2: cmd 592 answer keys [{}]", wire::keys_of(&a)),
                    Err(e) => log::debug!("sync2: cmd 592 failed: {e}"),
                }
                ctx.emit(SyncEvent::WakeUpSent);
            }
            Step::Fulfilled => {
                log::debug!(
                    "sync2: [{}..] fulfilled with {} batch(es)",
                    short(sync_id),
                    c.batches.len()
                );
                return Ok(c.batches.into_values().collect());
            }
            Step::Failed(status) => return Err(SyncError::Phone(status)),
        }
    }
}

/// Sends cmd 591; the `syncId` stays pending (disposed as `OutDated` by the next run) when the
/// request fails.
pub(crate) async fn dispose<I: SyncIo>(ctx: &mut Ctx<'_, I>, sync_id: &str, reason: DisposeReason) {
    log::debug!(
        "sync2: cmd 591 [{}..] reason {} ({reason:?})",
        short(sync_id),
        reason.code()
    );
    match ctx
        .io
        .request(
            wire::CMD_DISPOSE,
            wire::dispose_body(sync_id, reason),
            Duration::from_secs(3),
        )
        .await
    {
        Ok(a) => {
            log::debug!(
                "sync2: cmd 591 answer keys [{}] err {}",
                wire::keys_of(&a),
                wire::answer_code(&a)
            );
            ctx.identity.remove_pending(sync_id);
        }
        Err(e) => log::warn!(
            "sync2: closing sync session {}.. failed ({e}); it is closed on the next run",
            short(sync_id)
        ),
    }
}

async fn download<I: SyncIo>(
    io: &I,
    options: &SyncOptions,
    url: &str,
) -> Result<Vec<u8>, SyncError> {
    let attempts = options.download_attempts.max(1);
    let mut last = None;
    for attempt in 1..=attempts {
        match io.download(url, options.download_timeout).await {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                log::debug!(
                    "sync2: download {} attempt {attempt}/{attempts} failed: {e}",
                    url_shape(url)
                );
                last = Some(e);
                if attempt < attempts {
                    tokio::time::sleep(options.download_retry_delay).await;
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| SyncError::Download("no attempt made".into())))
}

/// Most decompressed history one sync session holds. A batch has 2000 messages at most, a few
/// megabytes; this is room for over a million messages.
const MAX_SESSION_BYTES: u64 = 1 << 30;

/// Decompresses the chunks, refusing them once together they pass `max` bytes: each one alone
/// is capped, but the phone chooses how many there are.
fn decompress_all(chunks: Vec<Vec<u8>>, max: u64) -> Result<Vec<Vec<u8>>, SyncError> {
    let mut room = max;
    let mut out = Vec::new();
    for chunk in chunks {
        let cap = room.min(zalo_sync::history::MAX_DECOMPRESSED);
        let bytes = zalo_redact::catching(|| zalo_sync::history::decompress_capped(&chunk, cap))
            .map_err(|_| SyncError::Decode("zstd: unreadable".into()))?
            .map_err(|e| SyncError::Decode(format!("zstd: {e}")))?;
        room -= bytes.len() as u64;
        if !bytes.is_empty() {
            out.push(bytes);
        }
    }
    Ok(out)
}

/// Downloads every usable batch (metadata first), decrypts and decompresses its chunks.
async fn process<I: SyncIo>(
    ctx: &mut Ctx<'_, I>,
    kind: RequestKind,
    ek: &KeyPair,
    batches: Vec<UploadBatch>,
) -> Result<SessionOutput, SyncError> {
    let mut out = SessionOutput::default();
    let mut usable: Vec<(i64, BatchType, String)> = Vec::new();
    for b in batches {
        let batch_type = b
            .batch_type
            .and_then(BatchType::from_code)
            .unwrap_or(BatchType::Message);
        match (&b.msg_url, b.err) {
            (Some(url), 0) if !url.is_empty() => {
                usable.push((b.idx.unwrap_or_default(), batch_type, url.clone()));
            }
            _ => {
                let code = if b.err == 0 { -1 } else { b.err };
                if batch_type == BatchType::MetadataEmbedded {
                    log::warn!(
                        "sync2: the metadata batch failed on the phone (err {code} {})",
                        batch_error_name(code)
                    );
                }
                out.failures.extend(b.scopes.iter().map(|s| BatchFailure {
                    partition: s.partition.clone(),
                    code,
                }));
                if b.scopes.is_empty() {
                    out.failures.push(BatchFailure {
                        partition: String::new(),
                        code,
                    });
                }
            }
        }
    }
    // Metadata batches first: they carry the session key of the message batches.
    usable.sort_by_key(|(idx, t, _)| (*t != BatchType::MetadataEmbedded, *idx));

    let total = usable.len();
    let mut session: Option<SessionRecord> = None;
    let mut plaintexts: Vec<Vec<u8>> = Vec::new();
    for (n, (idx, batch_type, url)) in usable.iter().enumerate() {
        ctx.emit(SyncEvent::Downloading {
            kind,
            done: n,
            total,
        });
        let file = download(ctx.io, ctx.options, url).await?;
        let chunks =
            split_chunks(&file).map_err(|e| SyncError::Decode(format!("batch {idx}: {e}")))?;
        log::debug!(
            "sync2: batch {idx} ({batch_type:?}): {} bytes, {} chunk(s)",
            file.len(),
            chunks.len()
        );
        for chunk in chunks {
            let plaintext = match batch_type {
                BatchType::MetadataEmbedded => {
                    let m = decrypt_metadata(chunk, ctx.identity.key_pair(), &ek.private)
                        .map_err(|e| SyncError::Crypto(format!("metadata of batch {idx}: {e}")))?;
                    log::debug!(
                        "sync2: metadata decrypted, payload {} bytes",
                        m.plaintext.len()
                    );
                    session = Some(m.session.clone());
                    let key = m.sender_identity.to_bytes().to_vec();
                    if !out.sender_keys.contains(&key) {
                        out.sender_keys.push(key);
                    }
                    m.plaintext
                }
                BatchType::Message => {
                    let s = session.as_ref().ok_or(SyncError::MissingSessionKeys)?;
                    decrypt_message(s, chunk)
                        .map_err(|e| SyncError::Crypto(format!("batch {idx}: {e}")))?
                }
            };
            if !plaintext.is_empty() {
                plaintexts.push(plaintext);
            }
        }
    }
    if total > 0 {
        ctx.emit(SyncEvent::Downloading {
            kind,
            done: total,
            total,
        });
    }
    out.chunks = decompress_all(plaintexts, MAX_SESSION_BYTES)?;
    log::debug!(
        "sync2: {} chunk payload(s), {} failed part(s)",
        out.chunks.len(),
        out.failures.len()
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_together_are_limited() {
        let chunk = zalo_sync::history::compress(&[7; 100]);
        let chunks = || vec![chunk.clone(), Vec::new(), chunk.clone()];
        assert_eq!(decompress_all(chunks(), 200).unwrap().len(), 2);
        assert!(decompress_all(chunks(), 199).is_err());
    }
}
