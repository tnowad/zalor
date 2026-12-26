//! Takes the send commands into the queue and sends from it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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

use super::copies;
use super::failure_log;
use super::{
    BLOCKED, CHAT_DELETED, CLOCK_SLACK_MS, FILE_GONE, FULL, Inner, Item, Live, MAX_QUEUED, Outbox,
    Saved, WAS_ENCRYPTED, announce, map,
};
use crate::real::attach;
use crate::real::composer::{self, gif, link};
use crate::real::e2ee;
use crate::real::e2ee::trust::STATE_UNKNOWN;
use crate::real::files::Copying;
use crate::real::stores::outbox_store::{self as store, Payload, QueuedFile};
use crate::real::vanish::Time;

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
#[allow(clippy::too_many_lines)] // one arm for each kind of send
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
            AttachCommand::SendVideos {
                conv,
                items,
                cover_ms,
            } => files(conv, items, &|files| Payload::Videos { files, cover_ms }),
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
        Command::Attach(AttachCommand::Cancel { local_id }) => {
            if live.outbox.cancel_waiting(live, local_id) {
                return None;
            }
            live.outbox
                .note_cancel(local_id.0, &live.events, &live.fence);
        }
        // What waits for a chat that is deleted or whose person is blocked stays, unsent; what
        // is already being sent does not stay unsaid.
        Command::List(ListCommand::Delete { ref conv, .. }) => {
            let (events, fence) = (&live.events, &live.fence);
            live.outbox.stop_and_say(
                conv,
                CHAT_DELETED,
                i64::MAX,
                &live.attachments,
                events,
                fence,
            );
        }
        Command::Contacts(ContactsCommand::Block { ref user }) => {
            let conv = map::conv_id(ThreadKind::User, user.as_str());
            let (events, fence) = (&live.events, &live.fence);
            live.outbox
                .stop_and_say(&conv, BLOCKED, i64::MAX, &live.attachments, events, fence);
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
    mut ids: Vec<u64>,
    mut payload: Payload,
    bytes: Bytes,
) {
    if ids.is_empty() {
        return;
    }
    let encrypted = known_encrypted(live, conv);
    let outbox = &live.outbox;
    let mut inner = outbox.lock();
    let mut taken = ids.iter().filter_map(|&id| inner.find(id)).peekable();
    // The same message again (a second click) is queued once.
    if taken.peek().is_some() && taken.all(|at| same_message(&inner.items[at], conv, &payload)) {
        return;
    }
    drop(taken);
    // Another message has one of the ids (the clock went back): a new one, above all of them.
    if ids.iter().any(|&id| inner.find(id).is_some()) {
        let highest = inner.items.iter().flat_map(|i| &i.ids).chain(&ids);
        let mut next = highest.copied().max().unwrap_or_default();
        for (i, id) in ids.iter_mut().enumerate() {
            next += 1;
            let (from, to) = (LocalId(*id), LocalId(next));
            *id = next;
            if let Some(file) = payload.files_mut().get_mut(i) {
                file.local_id = next;
            }
            live.fence.send(|| {
                let conv = conv.clone();
                let event = ClientEvent::LocalIdChanged { conv, from, to };
                super::super::emit_to(&live.events, event);
            });
        }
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
    let Some(&key) = ids.first() else {
        return;
    };
    for &id in &ids {
        live.attachments.forget(LocalId(id));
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
        or_else: None,
        cancelled: Vec::new(),
        chosen: None,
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
        // Noted before the task starts, so that a sign-out from here on waits for it.
        let copying = live.fence.copying();
        tokio::spawn(prepare(live.clone(), key, payload, bytes, copying));
    } else {
        outbox.wake.notify_one();
    }
}

/// Whether what is queued as `item` is this send: its chat and what it says. Files are told by
/// name and size, as their paths change when they are copied.
fn same_message(item: &Item, conv: &ConvId, payload: &Payload) -> bool {
    if item.conv != conv.as_str() {
        return false;
    }
    let (queued, new) = (&item.payload, payload);
    if new.files().is_empty() {
        return serde_json::to_value(queued).ok() == serde_json::to_value(new).ok();
    }
    let files = |p: &Payload| -> Vec<(String, u64)> {
        p.files().iter().map(|f| (f.name.clone(), f.size)).collect()
    };
    files(queued) == files(new)
}

async fn prepare<T: Transport + 'static>(
    live: Arc<Live<T>>,
    key: u64,
    mut payload: Payload,
    bytes: Bytes,
    copying: Copying,
) {
    #[cfg(test)]
    let held = outbox_root_held(&live);
    let outbox = live.outbox.clone();
    let dir = outbox
        .root
        .as_deref()
        .and_then(|r| store::files_dir(r, &outbox.uid));
    let fence = live.fence.clone();
    let copied = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        wait_while(held.as_ref());
        if let Some(dir) = dir {
            // A picture or video that was not attached as a file goes without its location and
            // device details, and no other form of it lies in the queue.
            let clean = matches!(payload, Payload::Photos { .. } | Payload::Videos { .. });
            // Stops for a sign-out, which waits for it. Not for a closing app or another
            // account signing in: a pasted picture is nowhere else.
            for (i, file) in payload.files_mut().iter_mut().enumerate() {
                if fence.is_signed_out() {
                    break;
                }
                let data = bytes.get(i).and_then(Option::as_deref);
                copies::keep(&dir, file, data, clean, &|| fence.is_signed_out());
            }
        }
        payload
    })
    .await;
    let (dropped, saved) = settle_copies(&live, key, copied.ok());
    // On disk before the copy counts as done: the account's next sign-in reads the queue.
    if let Some(saved) = saved {
        let _ = saved.await;
    }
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
    // This task lets go of the queue before the copy counts as done.
    drop((outbox, live));
    drop(copying);
}

/// The file that holds a test's copies back while it is there.
#[cfg(test)]
fn outbox_root_held<T: Transport + 'static>(live: &Live<T>) -> Option<PathBuf> {
    live.outbox.root.as_ref().map(|r| r.join("hold-copy"))
}

#[cfg(test)]
fn wait_while(file: Option<&PathBuf>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while file.is_some_and(|f| f.exists()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Gives the queued item its copied files. Returns the ids whose copies have no message any
/// more: signed out, deleted or cancelled while copying.
fn settle_copies<T: Transport + 'static>(
    live: &Live<T>,
    key: u64,
    copied: Option<Payload>,
) -> (Vec<u64>, Option<JoinHandle<()>>) {
    let outbox = &live.outbox;
    let mut inner = outbox.lock();
    inner.preparing.remove(&key);
    let Some(mut payload) = copied else {
        return (Vec::new(), None);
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
    let mut saved = None;
    if let Some(item) = item {
        item.payload = payload;
        saved = outbox.save(&inner);
        announce(&inner, &live.events, &live.fence);
    }
    (dropped, saved)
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

/// Waits for `conv`'s disappearing time beside the queue: the message `key` stays waiting, so it
/// can be cancelled, its chat deleted or the app closed as before.
fn await_time<T: Transport + 'static>(live: Arc<Live<T>>, key: u64, conv: ConvId) {
    tokio::spawn(async move {
        let lost = live.vanish.lost_at();
        crate::real::vanish::wait(&live, &conv).await;
        let mut inner = live.outbox.lock();
        inner.asking.remove(&key);
        if live.vanish.lost_at() == lost {
            inner.waited.insert(key, lost);
        }
        drop(inner);
        live.outbox.wake.notify_one();
    });
}

#[allow(clippy::too_many_lines)] // one pass over the queue
fn step<T: Transport + 'static>(live: &Arc<Live<T>>, outbox: &Arc<Outbox>) -> Step {
    let now = Instant::now();
    let wall = map::now().millis();
    let mut inner = outbox.lock();
    let again = outbox.try_write_again(&mut inner, &live.events, &live.fence);
    if !inner.online {
        return Step::Wait(again);
    }
    if let Some((group, id)) = due_check(&mut inner, now) {
        return Step::Check { group, id };
    }
    let mut wake = inner.check.values().min().copied();
    let mut sooner = |at: Instant| wake = Some(wake.map_or(at, |w| w.min(at)));

    if let Some(at) = again {
        sooner(at);
    }
    // Another copy may leave a note at any time.
    if !inner.items.is_empty() && outbox.owns_account() {
        sooner(now + super::others::LOOK);
    }
    let max_wait = i64::try_from(outbox.limits.max_wait.as_millis()).unwrap_or(i64::MAX);
    let mut blocked: Vec<String> = Vec::new();
    let mut changed = false;
    let mut picked = None;
    let mut notices = Vec::new();
    for at in 0..inner.items.len() {
        let item = &inner.items[at];
        let Some(&key) = item.ids.first() else {
            continue;
        };
        let (conv, backlog) = (item.conv.clone(), item.backlog);
        if inner.is_leaving(item) {
            // Gone altogether it holds nothing up; a batch losing a file waits a moment.
            if !inner.is_gone(item) {
                blocked.push(conv);
            }
            continue;
        }
        if item.state == Saved::Waiting && outbox.is_reading_blocks(&ConvId::new(&*conv)) {
            blocked.push(conv);
            continue;
        }
        match item.state {
            Saved::Held | Saved::Sending => {
                blocked.push(conv);
                continue;
            }
            // It goes first once the store is free: nothing of its chat passes it.
            Saved::Failed(ref why) if why == STATE_UNKNOWN => {
                blocked.push(conv);
                continue;
            }
            Saved::Unconfirmed | Saved::Failed(_) => continue,
            Saved::AskTime(_) if !blocked.contains(&conv) => {
                let chat = ConvId::new(conv.as_str());
                // It keeps its place in its chat until the question is gone.
                if !live.vanish.is_settled(&chat) {
                    live.vanish.want();
                    blocked.push(conv);
                    continue;
                }
                changed = true;
                if wall.saturating_sub(item.waiting_since) > max_wait {
                    inner.items[at].state = Saved::Held;
                    blocked.push(conv);
                    continue;
                }
                inner.items[at].state = Saved::Waiting;
            }
            Saved::AskTime(_) | Saved::Waiting => {}
        }
        if blocked.contains(&conv) {
            continue;
        }
        let item = &inner.items[at];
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
            // What waited keeps its order across chats too.
            if backlog {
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
            // While the store is not open, that is not known yet.
            let why = if live.e2ee.busy() {
                STATE_UNKNOWN
            } else {
                WAS_ENCRYPTED
            };
            inner.items[at].state = Saved::Failed(why.to_owned());
            changed = true;
            continue;
        }
        // The disappearing time it goes with: the chat's, unless the user chose one.
        if inner.items[at].chosen.is_none() {
            let chat = ConvId::new(conv.as_str());
            let waited = inner.waited.get(&key) == Some(&live.vanish.lost_at());
            let time = if inner.asking.contains(&key) {
                None
            } else {
                let time = crate::real::vanish::poll(live, &chat, waited);
                if time.is_none() {
                    inner.asking.insert(key);
                    await_time(live.clone(), key, chat);
                }
                time
            };
            match time {
                Some((Time::Send, notice)) => notices.extend(notice),
                Some((Time::Ask(ttl_ms), _)) => {
                    inner.items[at].state = Saved::AskTime(ttl_ms);
                    changed = true;
                    blocked.push(conv);
                    continue;
                }
                Some((Time::Wait, _)) | None => {
                    blocked.push(conv);
                    // A few seconds at most: the order across chats is kept over them.
                    if backlog {
                        break;
                    }
                    continue;
                }
            }
        }
        picked = Some(at);
        break;
    }
    let Some(at) = picked else {
        if changed {
            drop(outbox.save(&inner));
            announce(&inner, &live.events, &live.fence);
        }
        drop(inner);
        for notice in notices {
            live.emit(notice);
        }
        return Step::Wait(wake);
    };
    inner.items[at].state = Saved::Sending;
    let item = inner.items[at].clone();
    if let Some(key) = item.ids.first() {
        inner.waited.remove(key);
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
    drop(inner);
    for notice in notices {
        live.emit(notice);
    }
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
            or_else: None,
            cancelled: Vec::new(),
            chosen: None,
            payload: Payload::Text(text.to_owned()),
        });
        let written = outbox.save(&inner);
        announce(&inner, &live.events, &live.fence);
        written
    };
    if let Some(written) = written {
        let _ = written.await;
    }
    #[cfg(test)]
    wait_at_gate(text).await;
    {
        // As in [`deliver`]: nothing leaves that the disk does not know of, and nothing that
        // was stopped while it was written.
        let mut inner = outbox.lock();
        let stopped = inner
            .find(id)
            .is_none_or(|at| inner.items[at].or_else.is_some());
        if !outbox.is_written() || stopped {
            outbox.apply(&mut inner, id, super::Outcome::NotSent);
            drop(outbox.save(&inner));
            announce(&inner, &live.events, &live.fence);
            drop(inner);
            outbox.wake.notify_one();
            return;
        }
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

/// Keeps the caption `text` between its write and the send, for a test to act there.
#[cfg(test)]
pub(in crate::real) static CAPTION_GATE: std::sync::Mutex<
    Vec<(&'static str, tokio::sync::oneshot::Receiver<()>)>,
> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(in crate::real) async fn wait_at_gate(text: &str) {
    let held = {
        let mut gates = CAPTION_GATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = gates.iter().position(|(wanted, _)| *wanted == text);
        at.map(|at| gates.swap_remove(at).1)
    };
    if let Some(held) = held {
        let _ = held.await;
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
    let mut times = live.vanish.changes();
    tokio::spawn(async move {
        loop {
            let Some(live) = weak.upgrade() else {
                return;
            };
            outbox.read_notes(&live.attachments, &live.events, &live.fence);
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
                    let due = async {
                        match until {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        () = outbox.wake.notified() => {}
                        // An error: the sign-in is gone.
                        told = times.changed() => if told.is_err() { return },
                        () = due => {}
                    }
                }
            }
        }
    })
}

/// How long a send that runs as the session expires is waited for.
const EXPIRY_GRACE: Duration = Duration::from_secs(5);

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
    outbox.read_notes(&live.attachments, &live.events, &live.fence);
    if !outbox.is_written() || outbox.is_stopped(&item) {
        // A kill now would leave the disk saying it was never sent, and what the user stopped
        // since it was picked has not left yet: neither is sent.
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
    let upload = !item.payload.files().is_empty();
    let ids = item.ids.clone();
    let mut task = tokio::spawn(send(live.clone(), item));
    let ended = live
        .fence
        .run(async {
            if let Err(e) = (&mut task).await {
                log::warn!("a queued send ended badly: {e}");
            }
        })
        .await;
    // What a send that said nothing may have done.
    let mut unsaid = super::Outcome::Lost;
    if !ended {
        // An expired session turns requests away: what the send hears of that is waited for,
        // so that what certainly never left goes by itself after the next login.
        if !live.fence.is_expired() {
            // Signed out: nothing more of it leaves (the files of a batch still to go).
            #[cfg(test)]
            crate::real::attach::slow_cancel::before_drop(&ids).await;
            task.abort();
            return;
        }
        if tokio::time::timeout(EXPIRY_GRACE, &mut task).await.is_err() {
            task.abort();
            // Gone for certain before what it asked is looked at: it stops only where it
            // next waits.
            let _ = (&mut task).await;
            if upload && !ids.iter().any(|&id| live.attachments.is_out(LocalId(id))) {
                unsaid = super::Outcome::NotSent;
            }
        }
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
    let outcome = mark.unwrap_or(unsaid);
    outbox.apply(&mut inner, key, outcome);
    drop(outbox.save(&inner));
    announce(&inner, &live.events, &live.fence);
    drop(inner);
    outbox.wake.notify_one();
}

/// The files of `files` (copies are relative to `dir`) as the send takes them; `None` when one
/// is gone or changed.
pub(super) async fn sources(
    dir: Option<PathBuf>,
    files: Vec<QueuedFile>,
) -> Option<Vec<OutgoingItem>> {
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|mut f| {
                // An absolute path (an original too large to copy) stays as it is.
                let sealed = match &dir {
                    Some(dir) if f.path.is_relative() => {
                        store::open_copy(dir, f.local_id, &f.path).ok()?
                    }
                    _ => None,
                };
                let source = if let Some(bytes) = sealed {
                    if f.pasted {
                        MediaSource::Bytes {
                            data: bytes.into(),
                            name: f.name,
                        }
                    } else {
                        // Plain for as long as the send takes, under its own name.
                        let folder =
                            store::opened_dir(&dir.as_ref()?.with_extension("files"), f.local_id);
                        let open = folder.join(f.path.file_name()?);
                        zalo_client::session::write_private_with(&open, &bytes, false).ok()?;
                        MediaSource::Path(open)
                    }
                } else {
                    if let Some(dir) = &dir {
                        f.path = dir.join(&f.path);
                    }
                    if f.pasted {
                        MediaSource::Bytes {
                            data: std::fs::read(&f.path).ok()?.into(),
                            name: f.name,
                        }
                    } else {
                        let meta = std::fs::metadata(&f.path).ok()?;
                        // An original that was not copied must still be what was picked.
                        let same = dir.as_ref().is_some_and(|d| f.path.starts_with(d))
                            || f.modified.is_none()
                            || f.modified == copies::modified(&meta);
                        ((meta.len() == f.size || f.size == 0) && same)
                            .then_some(MediaSource::Path(f.path))?
                    }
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
    let (events, ids, of) = (live.clone(), item.ids.clone(), conv.clone());
    let fail = move |reason: &str| {
        for id in &ids {
            events.emit(ClientEvent::SendFailed {
                conv: of.clone(),
                local_id: LocalId(*id),
                reason: reason.to_owned(),
            });
        }
    };
    for file in item.payload.files() {
        let mime = failure_log::mime(&[], &file.name);
        live.outbox.traces.about(file.local_id, mime, file.size);
    }
    // The chat may have changed while the message waited.
    if let Err(why) = live.outbox.may_send(&conv) {
        return fail(why);
    }
    if let Some(why) = e2ee::trust::held(&live, &conv) {
        return fail(why);
    }
    if !e2ee::is_e2ee_chat(&live, &conv) {
        if item.encrypted {
            return fail(if live.e2ee.busy() {
                STATE_UNKNOWN
            } else {
                WAS_ENCRYPTED
            });
        }
        // Whatever kind it is: a kind's own path asks again before its upload and request.
        if let Some(why) = e2ee::trust::plain_refusal(&live, &conv) {
            return fail(why);
        }
    }
    let Some((kind, id)) = map::parse_conv(&conv).map(own) else {
        return fail("err.no_such_conv");
    };
    for &id in &item.cancelled {
        live.attachments.cancel(LocalId(id));
    }
    let chosen = item.chosen;
    let opened = item.ids.clone();
    let send = send_payload(live.clone(), item, id, kind, fail);
    match chosen {
        Some(ttl_ms) => crate::real::vanish::with_time(ttl_ms, send).await,
        None => send.await,
    }
    // What was opened for the send does not stay behind.
    if let Some(root) = live.outbox.root.as_deref()
        && let Some(dir) = store::sealed_files_dir(root, &live.outbox.uid)
    {
        let cleared = tokio::task::spawn_blocking(move || {
            for id in opened {
                drop(std::fs::remove_dir_all(store::opened_dir(&dir, id)));
            }
        });
        drop(cleared.await);
    }
}

async fn send_payload<T: Transport + 'static>(
    live: Arc<Live<T>>,
    item: Item,
    id: String,
    kind: ThreadKind,
    fail: impl Fn(&str),
) {
    let conv2 = ConvId::new(item.conv.as_str());
    let Some(local_id) = item.ids.first().copied().map(LocalId) else {
        return;
    };
    let gone = || {
        for &id in &item.ids {
            live.outbox.traces.stage(id, failure_log::Stage::Read);
        }
        fail(FILE_GONE);
    };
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
            None => gone(),
        },
        Payload::Files(files) => match sources(dir(), files).await {
            Some(items) => attach::send_files(live.clone(), conv2, items).await,
            None => gone(),
        },
        Payload::Videos { files, cover_ms } => match sources(dir(), files).await {
            Some(items) => attach::video::send_videos(live.clone(), conv2, items, cover_ms).await,
            None => gone(),
        },
        Payload::Voice { file, .. } => match sources(dir(), vec![file]).await {
            Some(mut items) => {
                if let Some(item) = items.pop() {
                    attach::send_voice(live.clone(), conv2, item).await;
                }
            }
            None => gone(),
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
