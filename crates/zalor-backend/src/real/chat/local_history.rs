//! Reading the message history on this device ([`crate::cache::history`], docs/history.md):
//! pages for scrolling up and jumping, and the synced copy taken into it. The cache writer is
//! what fills it from what arrives.

use std::path::PathBuf;
use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::sync2::StoredConversation;
use zalo_realtime::ThreadKind;
use zalor_model::{ClientEvent, ConvId, HistoryOp, IncomingMessage, MsgId};

use super::{Live, map};
use crate::cache::history::{History, Page};

/// Messages loaded before the one jumped to.
const JUMP_CONTEXT: usize = 25;

/// Runs `f` with the account's history, off the async threads. `None` when there is no data
/// folder or it cannot be read.
pub(in crate::real) async fn with<T: Transport + 'static, R: Send + 'static>(
    live: &Live<T>,
    f: impl FnOnce(&History) -> std::io::Result<R> + Send + 'static,
) -> Option<R> {
    let history = History::open(live.sync_root.as_deref()?, &live.uid)?;
    let done = tokio::task::spawn_blocking(move || {
        // A read can repair a damaged file.
        let _files = crate::cache::files();
        f(&history)
    })
    .await
    .ok()?;
    done.inspect_err(|e| log::warn!("cannot read the message history: {}", e.kind()))
        .ok()
}

/// Copies what the phone sync stored of one conversation into the history, once per sync. What
/// was recalled or deleted here stays so.
pub(in crate::real) async fn take_synced<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    group: bool,
    thread: &str,
) {
    let (Some(root), Some(store)) = (live.sync_root.clone(), live.history_store()) else {
        return;
    };
    let id = thread.to_owned();
    let stored = tokio::task::spawn_blocking(move || store.load(group, &id))
        .await
        .ok()
        .and_then(|loaded| {
            loaded
                .inspect_err(|e| log::warn!("cannot read the synced history: {e}"))
                .ok()
                .flatten()
        });
    let Some(stored) = stored else {
        return;
    };
    let synced_at = stored.synced_at.max(1);
    let at = conv.clone();
    if with(live, move |h| h.synced_at(&at)).await.unwrap_or(0) >= synced_at {
        return;
    }
    let ops = puts(live, conv, &stored);
    let (conv, live) = (conv.clone(), live.clone());
    let uid = live.uid.clone();
    let done = tokio::task::spawn_blocking(move || {
        live.fence
            .write(|| write(&root, &uid, &conv, &ops, synced_at))
    })
    .await;
    if let Ok(Some(Err(e))) = done {
        log::warn!("cannot write the message history: {}", e.kind());
    }
}

fn puts<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    stored: &StoredConversation,
) -> Vec<HistoryOp> {
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let synced = stored.to_synced();
    stored
        .messages
        .iter()
        .filter(|m| !m.vanished(&[], now))
        .map(|m| {
            let g = zalo_client::sync2::to_group_msg(&synced, m, &live.uid);
            HistoryOp::Put {
                conv: conv.clone(),
                message: Box::new(map::incoming(&g, &live.uid)),
                ttl: m.ttl_ms(),
            }
        })
        .collect()
}

fn write(
    root: &std::path::Path,
    uid: &str,
    conv: &ConvId,
    ops: &[HistoryOp],
    synced_at: u64,
) -> std::io::Result<()> {
    let files = crate::cache::files();
    let folder: Option<PathBuf> = crate::cache::path_for(root, uid);
    let Some(history) = History::open(root, uid) else {
        return Ok(());
    };
    // Signed out meanwhile.
    if folder.is_none_or(|folder| files.contains(&folder)) {
        return Ok(());
    }
    history.apply(ops)?;
    history.set_synced_at(conv, synced_at)
}

/// The page before `before`, `None` when there is nothing to read it from.
pub(in crate::real) async fn page<T: Transport + 'static>(
    live: &Live<T>,
    conv: &ConvId,
    before: Option<&MsgId>,
    limit: u32,
) -> Option<Page> {
    let (conv, before) = (conv.clone(), before.cloned());
    let now = map::now().millis();
    with(live, move |h| {
        h.page(&conv, before.as_ref(), limit.max(1) as usize, now)
    })
    .await
}

pub(in crate::real) fn event(conv: ConvId, page: Page) -> ClientEvent {
    ClientEvent::LocalHistoryLoaded {
        conv,
        messages: page.messages,
        has_older: page.has_older,
    }
}

/// A jump to a message that is not loaded: everything from it on. Nothing when it is not stored.
pub(in crate::real) async fn load_until<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    msg: MsgId,
    before: Option<MsgId>,
) {
    let at = conv.clone();
    let now = map::now().millis();
    let found = with(&live, move |h| {
        h.until(&at, &msg, before.as_ref(), JUMP_CONTEXT, now)
    })
    .await
    .flatten();
    let Some(mut page) = found.filter(|p| !p.messages.is_empty()) else {
        return;
    };
    // The server may have more of a group than this device.
    if matches!(map::parse_conv(&conv), Some((ThreadKind::Group, _))) {
        page.has_older = true;
    }
    live.emit(event(conv, page));
}

/// The stored messages that match `matches`, newest first, at most `limit`.
pub(in crate::real) fn matching(
    history: &History,
    now: i64,
    limit: usize,
    mut matches: impl FnMut(&IncomingMessage) -> bool,
) -> std::io::Result<Vec<(ConvId, IncomingMessage)>> {
    let mut found: Vec<(ConvId, IncomingMessage)> = Vec::new();
    let mut floor = i64::MIN;
    history.scan(now, |conv, m| {
        if m.ts.millis() < floor || !matches(m) {
            return;
        }
        found.push((conv.clone(), m.clone()));
        if found.len() >= limit * 2 {
            found.sort_by_key(|(_, m)| std::cmp::Reverse(m.ts));
            found.truncate(limit);
            floor = found.last().map_or(floor, |(_, m)| m.ts.millis());
        }
    })?;
    found.sort_by_key(|(_, m)| std::cmp::Reverse(m.ts));
    found.truncate(limit);
    Ok(found)
}
