//! Takes the send commands into the queue and sends from it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::JoinHandle;
use tokio::time::Instant;
use zalo_client::Transport;
use zalo_client::compose::fetch_group_history;
use zalo_realtime::ThreadKind;
use zalor_model::gif::GifCommand;
use zalor_model::link_preview::LinkCommand;
use zalor_model::list_actions::ListCommand;
use zalor_model::{
    AttachCommand, ClientEvent, Command, ContactsCommand, ConvId, LocalId, MediaSource, MsgId,
    OutgoingItem,
};

use super::{
    BLOCKED, CHAT_DELETED, CLOCK_SLACK_MS, FILE_GONE, FULL, Inner, Item, Live, MAX_QUEUED, Outbox,
    Saved, WAS_ENCRYPTED, announce, map,
};
use crate::real::attach;
use crate::real::composer::{self, gif, link};
use crate::real::e2ee;
use crate::real::stores::outbox_store::{self as store, Payload, QueuedFile};

/// Messages looked through when a lost answer is checked against a group's history.
const CHECK_PAGE: u32 = 50;

pub(super) fn known_encrypted<T: Transport + 'static>(live: &Live<T>, conv: &ConvId) -> bool {
    e2ee::is_e2ee_chat(live, conv) || e2ee::trust::held(live, conv).is_some()
}

fn queued_file(item: &OutgoingItem) -> (QueuedFile, Option<Arc<[u8]>>) {
    let (path, pasted, data) = match &item.source {
        MediaSource::Path(path) => (path.clone(), false, None),
        MediaSource::Bytes { data, .. } => (PathBuf::new(), true, Some(data.clone())),
    };
    let file = QueuedFile {
        local_id: item.local_id.0,
        name: item.source.name(),
        size: item.size,
        path,
        pasted,
        modified: None,
        width: 0,
        height: 0,
    };
    (file, data)
}

type Bytes = Vec<Option<Arc<[u8]>>>;

/// What the send command `command` asks for, or gives it back when it is no send.
fn payload(command: Command) -> Result<(ConvId, Vec<u64>, Payload, Bytes), Box<Command>> {
    let one = |conv, local_id: LocalId, payload| Ok((conv, vec![local_id.0], payload, Vec::new()));
    let files = |conv, items: Vec<OutgoingItem>, wrap: &dyn Fn(Vec<QueuedFile>) -> Payload| {
        let ids = items.iter().map(|i| i.local_id.0).collect();
        let (files, bytes) = items.iter().map(queued_file).unzip();
        Ok((conv, ids, wrap(files), bytes))
    };
    match command {
        Command::SendText {
            conv,
            local_id,
            text,
        } => one(conv, local_id, Payload::Text(text)),
        Command::SendRich {
            conv,
            local_id,
            text,
            quote,
        } => one(
            conv,
            local_id,
            Payload::Rich {
                text,
                quote,
                urgency: None,
            },
        ),
        Command::SendUrgent {
            conv,
            local_id,
            text,
            quote,
            urgency,
        } => one(
            conv,
            local_id,
            Payload::Rich {
                text,
                quote,
                urgency: Some(urgency),
            },
        ),
        Command::SendSticker {
            conv,
            local_id,
            sticker,
            source,
        } => one(conv, local_id, Payload::Sticker { sticker, source }),
        Command::Link(LinkCommand::Send {
            conv,
            local_id,
            text,
            link,
        }) => one(
            conv,
            local_id,
            Payload::Link {
                text: *text,
                link: *link,
            },
        ),
        Command::Gif(GifCommand::Send {
            conv,
            local_id,
            gif,
        }) => one(conv, local_id, Payload::Gif(gif)),
        Command::Attach(command) => match command {
            AttachCommand::SendPhotos { conv, items, hd } => {
                files(conv, items, &|files| Payload::Photos { files, hd })
            }
            AttachCommand::SendFiles { conv, items } => files(conv, items, &Payload::Files),
            AttachCommand::SendVideos { conv, items } => files(conv, items, &Payload::Videos),
            AttachCommand::SendVoice {
                conv,
                item,
                duration_ms,
            } => {
                let (file, bytes) = queued_file(&item);
                Ok((
                    conv,
                    vec![item.local_id.0],
                    Payload::Voice { file, duration_ms },
                    vec![bytes],
                ))
            }
            AttachCommand::SendContactCard {
                conv,
                local_id,
                contact,
            } => one(conv, local_id, Payload::ContactCard { contact: contact.0 }),
            AttachCommand::SendBankCard {
                conv,
                local_id,
                card,
            } => one(conv, local_id, Payload::BankCard(card)),
            other => Err(Box::new(Command::Attach(other))),
        },
        other => Err(Box::new(other)),
    }
}

/// Takes a send (and the queue's own commands) out of the runner's hands. Gives back every
/// other command.
pub(in crate::real) fn intercept<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    command: Command,
) -> Option<Command> {
    match command {
        Command::Outbox(command) => {
            live.outbox.command(live, command);
            return None;
        }
        Command::Attach(AttachCommand::Cancel { local_id })
            if live.outbox.cancel_waiting(live, local_id) =>
        {
            return None;
        }
        // What waits for a chat that is deleted or whose person is blocked stays, unsent.
        Command::List(ListCommand::Delete { ref conv, .. }) => {
            live.outbox
                .stop_chat(conv, CHAT_DELETED, &live.events, &live.fence);
        }
        Command::Contacts(ContactsCommand::Block { ref user }) => {
            let conv = map::conv_id(ThreadKind::User, user.as_str());
            live.outbox
                .stop_chat(&conv, BLOCKED, &live.events, &live.fence);
        }
        _ => {}
    }
    match payload(command) {
        Ok((conv, ids, payload, bytes)) => {
            queue(live, &conv, ids, payload, bytes);
            None
        }
        Err(command) => Some(*command),
    }
}

fn queue<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    ids: Vec<u64>,
    payload: Payload,
    bytes: Bytes,
) {
    let Some(&key) = ids.first() else {
        return;
    };
    let encrypted = known_encrypted(live, conv);
    let outbox = &live.outbox;
    let mut inner = outbox.lock();
    // The same id again is the same message.
    if ids.iter().any(|id| inner.find(*id).is_some()) {
        return;
    }
    if inner.items.len() >= MAX_QUEUED {
        drop(inner);
        for id in ids {
            live.emit(ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id: LocalId(id),
                reason: FULL.to_owned(),
            });
        }
        return;
    }
    let now = map::now().millis();
    let has_files = !payload.files().is_empty();
    let backlog = !inner.online
        || inner
            .items
            .iter()
            .any(|i| i.backlog && i.state == Saved::Waiting);
    inner.items.push(Item {
        conv: conv.as_str().to_owned(),
        ids,
        queued_at: now,
        waiting_since: now,
        encrypted,
        backlog,
        state: Saved::Waiting,
        payload: payload.clone(),
    });
    let copy = has_files && outbox.root.is_some();
    if copy {
        inner.preparing.insert(key);
    }
    // A pasted picture is only in memory until it is copied, so it waits for that.
    drop(outbox.save(&inner));
    announce(&inner, &live.events, &live.fence);
    drop(inner);
    if copy {
        tokio::spawn(prepare(live.clone(), key, payload, bytes));
    } else {
        outbox.wake.notify_one();
    }
}

fn modified(meta: &std::fs::Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    since.ok().and_then(|d| u64::try_from(d.as_millis()).ok())
}

/// The bytes of the files below `dir`.
fn dir_size(dir: &Path) -> u64 {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Copies `file` (or writes its `data`) into the queue's folder. A folder, a file too large to
/// copy, or one that cannot be, keeps its path.
fn keep(dir: &Path, file: &mut QueuedFile, data: Option<&[u8]>) {
    // The name is the sender's own, and becomes one path component. Kept relative to the
    // queue's folder, which moves with the data directory.
    let relative =
        Path::new(&file.local_id.to_string()).join(zalor_model::storage::disk_name(&file.name));
    let to = dir.join(&relative);
    let folder = dir.join(file.local_id.to_string());
    let kept = (|| -> std::io::Result<bool> {
        if let Some(data) = data {
            zalo_client::session::write_private_with(&to, data, true)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            return Ok(true);
        }
        let meta = std::fs::metadata(&file.path)?;
        file.modified = modified(&meta);
        if meta.is_dir()
            || meta.len() > store::MAX_COPY_BYTES
            || dir_size(dir).saturating_add(meta.len()) > store::MAX_COPIES_BYTES
        {
            return Ok(false);
        }
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&folder)?;
        std::fs::copy(&file.path, &to)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))?;
        }
        // A kill now must not leave a queue that names a copy which is not all there.
        std::fs::File::open(&to)?.sync_all()?;
        Ok(true)
    })();
    match kept {
        Ok(true) => file.path = relative,
        Ok(false) => {}
        Err(e) => log::warn!("cannot keep a queued file: {}", e.kind()),
    }
    if let Ok((w, h)) = image::image_dimensions(dir.join(&file.path)) {
        (file.width, file.height) = (w, h);
    }
}

async fn prepare<T: Transport + 'static>(
    live: Arc<Live<T>>,
    key: u64,
    mut payload: Payload,
    bytes: Bytes,
) {
    let outbox = live.outbox.clone();
    let dir = outbox
        .root
        .as_deref()
        .and_then(|r| store::files_dir(r, &outbox.uid));
    let copied = tokio::task::spawn_blocking(move || {
        if let Some(dir) = dir {
            for (i, file) in payload.files_mut().iter_mut().enumerate() {
                let data = bytes.get(i).and_then(Option::as_deref);
                keep(&dir, file, data);
            }
        }
        payload
    })
    .await;
    let dropped = settle_copies(&live, key, copied.ok());
    // Here and not in the background: sign-out has removed the folder, and it stays removed.
    if let Some(root) = outbox.root.clone() {
        let uid = outbox.uid.clone();
        let _ = tokio::task::spawn_blocking(move || {
            for id in dropped {
                store::remove_copies(&root, &uid, id);
            }
        })
        .await;
    }
    outbox.wake.notify_one();
}

/// Gives the queued item its copied files. Returns the ids whose copies have no message any
/// more: signed out, deleted or cancelled while copying.
fn settle_copies<T: Transport + 'static>(
    live: &Live<T>,
    key: u64,
    copied: Option<Payload>,
) -> Vec<u64> {
    let outbox = &live.outbox;
    let mut inner = outbox.lock();
    inner.preparing.remove(&key);
    let Some(mut payload) = copied else {
        return Vec::new();
    };
    let ids: Vec<u64> = payload.files().iter().map(|f| f.local_id).collect();
    let closed = outbox.writer.is_closed();
    let dropped: Vec<u64> = ids
        .iter()
        .copied()
        .filter(|id| closed || inner.find(*id).is_none())
        .collect();
    for &id in &dropped {
        payload = super::rows::without(&payload, id);
    }
    let item = inner
        .items
        .iter_mut()
        .find(|i| ids.iter().any(|id| i.ids.contains(id)));
    if let Some(item) = item {
        item.payload = payload;
        drop(outbox.save(&inner));
        announce(&inner, &live.events, &live.fence);
    }
    dropped
}

/// What the pump does next.
enum Step {
    Send {
        item: Box<Item>,
        attempt: u64,
        written: Option<JoinHandle<()>>,
    },
    /// Look for the lost message `id` in the newest history of `group`.
    Check {
        group: String,
        id: u64,
    },
    Wait(Option<Instant>),
}

/// A lost answer of a group text that is now due to be looked for.
fn due_check(inner: &mut Inner, now: Instant) -> Option<(String, u64)> {
    let due: Vec<u64> = inner
        .check
        .iter()
        .filter(|(_, at)| **at <= now)
        .map(|(id, _)| *id)
        .collect();
    for id in due {
        inner.check.remove(&id);
        let group = inner
            .find(id)
            .map(|at| &inner.items[at])
            .filter(|i| i.state == Saved::Unconfirmed && !i.encrypted)
            .and_then(|i| map::parse_conv(&ConvId::new(i.conv.as_str())).map(own))
            .filter(|(kind, _)| *kind == ThreadKind::Group);
        if let Some((_, group)) = group {
            return Some((group, id));
        }
    }
    None
}

fn step<T: Transport + 'static>(live: &Live<T>, outbox: &Outbox) -> Step {
    let now = Instant::now();
    let wall = map::now().millis();
    let mut inner = outbox.lock();
    if !inner.online {
        return Step::Wait(None);
    }
    if let Some((group, id)) = due_check(&mut inner, now) {
        return Step::Check { group, id };
    }
    let mut wake = inner.check.values().min().copied();
    let mut sooner = |at: Instant| wake = Some(wake.map_or(at, |w| w.min(at)));

    let max_wait = i64::try_from(outbox.limits.max_wait.as_millis()).unwrap_or(i64::MAX);
    let mut blocked: Vec<String> = Vec::new();
    let mut changed = false;
    let mut picked = None;
    for at in 0..inner.items.len() {
        let item = &inner.items[at];
        let Some(&key) = item.ids.first() else {
            continue;
        };
        let (conv, backlog) = (item.conv.clone(), item.backlog);
        match item.state {
            Saved::Held | Saved::Sending => {
                blocked.push(conv);
                continue;
            }
            Saved::Unconfirmed | Saved::Failed(_) => continue,
            Saved::Waiting => {}
        }
        if blocked.contains(&conv) {
            continue;
        }
        // A clock that went back would make an old message look new.
        let age = wall.saturating_sub(item.waiting_since);
        if backlog && (age > max_wait || age < -CLOCK_SLACK_MS) {
            inner.items[at].state = Saved::Held;
            blocked.push(conv);
            changed = true;
            continue;
        }
        let retry_at = inner.tries.get(&key).map(|t| t.1).filter(|at| *at > now);
        if inner.preparing.contains(&key) || retry_at.is_some() {
            if let Some(at) = retry_at {
                sooner(at);
            }
            blocked.push(conv);
            // What waited keeps its order across chats too. One that waits for its chat's
            // timer does not hold the others up.
            if backlog && !inner.put_off.contains(&key) {
                break;
            }
            continue;
        }
        if backlog {
            if !inner.running.is_empty() {
                break;
            }
            let free = inner.last_backlog.map(|t| t + outbox.limits.gap);
            if let Some(free) = free.filter(|t| *t > now) {
                sooner(free);
                break;
            }
        }
        if item.encrypted && !e2ee::is_e2ee_chat(live, &ConvId::new(conv.as_str())) {
            // Encryption went since it was written: the user decides, never the queue.
            inner.items[at].state = Saved::Failed(WAS_ENCRYPTED.to_owned());
            changed = true;
            continue;
        }
        picked = Some(at);
        break;
    }
    let Some(at) = picked else {
        if changed {
            drop(outbox.save(&inner));
            announce(&inner, &live.events, &live.fence);
        }
        return Step::Wait(wake);
    };
    inner.items[at].state = Saved::Sending;
    let item = inner.items[at].clone();
    if let Some(key) = item.ids.first() {
        inner.put_off.remove(key);
    }
    for id in &item.ids {
        inner.noted.remove(id);
    }
    if item.backlog {
        inner.last_backlog = Some(now);
    }
    inner.sends += 1;
    let attempt = inner.sends;
    if let Some(&key) = item.ids.first() {
        inner.running.insert(key, (attempt, None));
    }
    // On disk as being sent before anything leaves: a kill now is a lost answer, not a resend.
    let written = outbox.save(&inner);
    announce(&inner, &live.events, &live.fence);
    Step::Send {
        item: Box::new(item),
        attempt,
        written,
    }
}

/// Sends the caption of a forward into an encrypted chat whose media has arrived, at once, so that it follows it. It
/// is in the queue before it leaves: what does not arrive stays, and goes alone when sent again.
pub(in crate::real) async fn send_caption<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    text: &str,
) {
    let outbox = live.outbox.clone();
    let now = map::now().millis();
    let mut id = u64::try_from(now).unwrap_or_default();
    let written = {
        let mut inner = outbox.lock();
        while inner.find(id).is_some() {
            id += 1;
        }
        inner.items.push(Item {
            conv: conv.as_str().to_owned(),
            ids: vec![id],
            queued_at: now,
            waiting_since: now,
            encrypted: true,
            backlog: false,
            state: Saved::Sending,
            payload: Payload::Text(text.to_owned()),
        });
        let written = outbox.save(&inner);
        announce(&inner, &live.events, &live.fence);
        written
    };
    if let Some(written) = written {
        let _ = written.await;
    }
    if !outbox.is_written() {
        // As in [`deliver`]: nothing leaves that the disk does not know of.
        outbox.put_off(id, &live.events, &live.fence);
        return;
    }
    let local_id = LocalId(id);
    let sent = send_caption_text(live, conv, local_id, text).await;
    match sent {
        Ok(server_id) => live.emit(ClientEvent::SendAcked {
            conv: conv.clone(),
            local_id,
            server_id,
            ts: map::now(),
        }),
        Err(reason) => {
            live.emit(ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id,
                reason: reason.clone(),
            });
            // Said aloud only when it needs the user: otherwise it goes by itself.
            let inner = outbox.lock();
            let stuck = inner
                .find(id)
                .is_some_and(|at| inner.items[at].state != Saved::Waiting);
            drop(inner);
            if stuck {
                live.emit(ClientEvent::CaptionFailed { reason });
            }
        }
    }
}

async fn send_caption_text<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    local_id: LocalId,
    text: &str,
) -> Result<MsgId, String> {
    if let Some(why) = e2ee::trust::held(live, conv) {
        live.outbox.note_unsent(local_id.0);
        return Err(why.to_owned());
    }
    match map::parse_conv(conv) {
        Some((ThreadKind::User, peer)) => e2ee::send_encrypted(live, peer, local_id, text).await,
        Some((ThreadKind::Group, group)) => {
            let client_id = i64::try_from(local_id.0).unwrap_or(i64::MAX);
            e2ee::group::send_encrypted(live, group, client_id, text).await
        }
        None => Err(zalor_ui::i18n::t("err.no_such_conv").to_owned()),
    }
}

fn own((kind, id): (ThreadKind, &str)) -> (ThreadKind, String) {
    (kind, id.to_owned())
}

/// The queue's sending task, one per sign-in.
pub(in crate::real) fn start<T: Transport + 'static>(live: &Arc<Live<T>>) -> JoinHandle<()> {
    let weak = Arc::downgrade(live);
    let outbox = live.outbox.clone();
    tokio::spawn(async move {
        loop {
            let Some(live) = weak.upgrade() else {
                return;
            };
            match step(&live, &outbox) {
                Step::Send {
                    item,
                    attempt,
                    written,
                } => {
                    tokio::spawn(deliver(live, *item, attempt, written));
                }
                Step::Check { group, id } => {
                    tokio::spawn(check(live, group, id));
                }
                Step::Wait(until) => {
                    drop(live);
                    let woken = outbox.wake.notified();
                    match until {
                        Some(at) => {
                            tokio::select! {
                                () = woken => {}
                                () = tokio::time::sleep_until(at) => {}
                            }
                        }
                        None => woken.await,
                    }
                }
            }
        }
    })
}

/// Sends one item and settles it by what its send reported.
async fn deliver<T: Transport + 'static>(
    live: Arc<Live<T>>,
    item: Item,
    attempt: u64,
    written: Option<JoinHandle<()>>,
) {
    if let Some(written) = written {
        let _ = written.await;
    }
    let outbox = live.outbox.clone();
    if !outbox.is_written() {
        // A kill now would leave the disk saying it was never sent: so it is not.
        let mut inner = outbox.lock();
        if let Some(&key) = item.ids.first()
            && inner.running.remove(&key).is_some()
        {
            outbox.apply(&mut inner, key, super::Outcome::NotSent);
            drop(outbox.save(&inner));
            announce(&inner, &live.events, &live.fence);
        }
        drop(inner);
        outbox.wake.notify_one();
        return;
    }
    // In its own task, so that a send that panics leaves its message unconfirmed, not stuck.
    if let Err(e) = tokio::spawn(send(live.clone(), item)).await {
        log::warn!("a queued send ended badly: {e}");
    }
    let mut inner = outbox.lock();
    // Still this try's mark: not settled already, and not tried again since.
    let Some(key) = inner
        .running
        .iter()
        .find(|(_, (n, _))| *n == attempt)
        .map(|(key, _)| *key)
    else {
        drop(inner);
        outbox.wake.notify_one();
        return;
    };
    let mark = inner.running.remove(&key).and_then(|(_, mark)| mark);
    if inner.find(key).is_none() {
        // All of it arrived.
        drop(inner);
        outbox.wake.notify_one();
        return;
    }
    // Nothing said either way.
    let outcome = mark.unwrap_or(super::Outcome::Lost);
    outbox.apply(&mut inner, key, outcome);
    drop(outbox.save(&inner));
    announce(&inner, &live.events, &live.fence);
    drop(inner);
    outbox.wake.notify_one();
}

/// The files of `files` (copies are relative to `dir`) as the send takes them; `None` when one
/// is gone or changed.
async fn sources(dir: Option<PathBuf>, files: Vec<QueuedFile>) -> Option<Vec<OutgoingItem>> {
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|mut f| {
                // An absolute path (an original too large to copy) stays as it is.
                if let Some(dir) = &dir {
                    f.path = dir.join(&f.path);
                }
                let source = if f.pasted {
                    MediaSource::Bytes {
                        data: std::fs::read(&f.path).ok()?.into(),
                        name: f.name,
                    }
                } else {
                    let meta = std::fs::metadata(&f.path).ok()?;
                    // An original that was not copied must still be what was picked.
                    let same = f.path.is_relative()
                        || dir.as_ref().is_some_and(|d| f.path.starts_with(d))
                        || f.modified.is_none()
                        || f.modified == modified(&meta);
                    ((meta.len() == f.size || f.size == 0) && same)
                        .then_some(MediaSource::Path(f.path))?
                };
                Some(OutgoingItem {
                    local_id: LocalId(f.local_id),
                    source,
                    size: f.size,
                })
            })
            .collect()
    })
    .await
    .ok()
    .flatten()
}

async fn send<T: Transport + 'static>(live: Arc<Live<T>>, item: Item) {
    let conv = ConvId::new(item.conv.as_str());
    let Some(&key) = item.ids.first() else {
        return;
    };
    let local_id = LocalId(key);
    let fail = |reason: &str| {
        for id in &item.ids {
            live.emit(ClientEvent::SendFailed {
                conv: conv.clone(),
                local_id: LocalId(*id),
                reason: reason.to_owned(),
            });
        }
    };
    // The chat may have changed while the message waited.
    if let Some(why) = e2ee::trust::held(&live, &conv) {
        return fail(why);
    }
    if item.encrypted && !e2ee::is_e2ee_chat(&live, &conv) {
        return fail(WAS_ENCRYPTED);
    }
    // What waited may go before the disappearing-message times of this sign-in are read.
    // Without them it waits: a message never goes without the timer its chat may have.
    if item.backlog && !live.vanish.is_known(&conv) {
        crate::real::vanish::load(&live).await;
        if !live.vanish.is_known(&conv) {
            live.outbox.put_off(key, &live.events, &live.fence);
            return;
        }
    }
    let Some((kind, id)) = map::parse_conv(&conv).map(own) else {
        return fail("err.no_such_conv");
    };
    let conv2 = conv.clone();
    let dir = || {
        let root = live.outbox.root.as_deref()?;
        store::files_dir(root, &live.outbox.uid)
    };
    match item.payload.clone() {
        Payload::Text(text) => match kind {
            ThreadKind::Group => {
                e2ee::group::send_text(live.clone(), conv2, id, local_id, text).await;
            }
            ThreadKind::User => {
                e2ee::send_user_text(live.clone(), conv2, id, local_id, text).await;
            }
        },
        Payload::Rich {
            text,
            quote,
            urgency,
        } => {
            composer::send_rich(live.clone(), conv2, local_id, text, quote, urgency).await;
        }
        Payload::Sticker { sticker, source } => {
            composer::send_sticker(live.clone(), conv2, local_id, sticker, source).await;
        }
        Payload::Link { text, link } => {
            link::send(live.clone(), conv2, local_id, text, link).await;
        }
        Payload::Gif(g) => gif::send(live.clone(), conv2, local_id, g).await,
        Payload::ContactCard { contact } => {
            attach::send_contact(live.clone(), conv2, local_id, contact).await;
        }
        Payload::BankCard(card) => attach::send_bank(live.clone(), conv2, local_id, card).await,
        Payload::Photos { files, hd } => match sources(dir(), files).await {
            Some(items) => attach::send_photos(live.clone(), conv2, items, hd).await,
            None => fail(FILE_GONE),
        },
        Payload::Files(files) => match sources(dir(), files).await {
            Some(items) => attach::send_files(live.clone(), conv2, items).await,
            None => fail(FILE_GONE),
        },
        Payload::Videos(files) => match sources(dir(), files).await {
            Some(items) => attach::video::send_videos(live.clone(), conv2, items).await,
            None => fail(FILE_GONE),
        },
        Payload::Voice { file, .. } => match sources(dir(), vec![file]).await {
            Some(mut items) => {
                if let Some(item) = items.pop() {
                    attach::send_voice(live.clone(), conv2, item).await;
                }
            }
            None => fail(FILE_GONE),
        },
    }
}

/// A group's newest history, looked through for a message whose answer was lost.
async fn check<T: Transport + 'static>(live: Arc<Live<T>>, group: String, id: u64) {
    let page = fetch_group_history(&live.api, &live.codec, &group, None, CHECK_PAGE).await;
    let found = match page {
        Ok(page) => page.group_msgs.into_iter().find(|m| {
            m.cli_msg_id.as_u64() == Some(id)
                && zalo_client::compose::is_self(m.uid_from.as_str(), &live.uid)
        }),
        Err(e) => {
            log::info!("cannot check for a sent message: {e}");
            None
        }
    };
    if let Some(found) = found {
        live.emit(ClientEvent::SendAcked {
            conv: map::conv_id(ThreadKind::Group, &group),
            local_id: LocalId(id),
            server_id: MsgId::new(found.msg_id.as_str()),
            ts: map::now(),
        });
    }
}
