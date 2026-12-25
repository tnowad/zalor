//! Reading the message history on this device ([`crate::cache::history`], docs/history.md):
//! pages for scrolling up and jumping, and the synced copy taken into it. The cache writer is
//! what fills it from what arrives.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use zalo_client::Transport;
use zalo_client::sync2::StoredConversation;
use zalo_realtime::ThreadKind;
use zalor_model::search_filter::Filter;
use zalor_model::vanish::VanishEvent;
use zalor_model::{
    ClientEvent, ConvId, HistoryOp, HistoryTarget, IncomingMessage, MsgId, Timestamp, search,
};

use super::history::load_group_history;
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
    with_pauses(live, |history, _| f(history)).await
}

/// [`with`] for a long read: `f` lets others have the files wherever it pauses, and ends with
/// an error when account files were removed meanwhile.
async fn with_pauses<T: Transport + 'static, R: Send + 'static>(
    live: &Live<T>,
    f: impl FnOnce(&History, crate::cache::Pause) -> std::io::Result<R> + Send + 'static,
) -> Option<R> {
    let history = History::open(live.sync_root.as_deref()?, &live.uid)?;
    let (root, uid) = (live.sync_root.clone()?, live.uid.clone());
    let at = root.clone();
    let (done, damaged) = tokio::task::spawn_blocking(move || {
        crate::real::scrub::at_start(&root, &uid);
        // A read can repair a damaged file.
        let files = crate::cache::files(&at);
        let done = files.with_pauses(|pause| f(&history, pause)).0;
        (done, history.take_damaged())
    })
    .await
    .ok()?;
    if damaged {
        live.emit(ClientEvent::Error {
            message: zalor_ui::i18n::t("history.damaged").to_owned(),
        });
    }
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
    let (at_root, uid) = (root.clone(), live.uid.clone());
    let stored = tokio::task::spawn_blocking(move || {
        crate::real::scrub::at_start(&at_root, &uid);
        store.load(group, &id)
    })
    .await
    .ok()
    .and_then(|loaded| {
        loaded
            .inspect_err(|_| log::warn!("cannot read the synced history"))
            .ok()
            .flatten()
    });
    let Some(stored) = stored else {
        return;
    };
    // What reactions, pins and "delete" need to know of a message.
    let synced = stored.to_synced();
    let known: Vec<_> = stored
        .messages
        .iter()
        .map(|m| zalo_client::sync2::to_group_msg(&synced, m, &live.uid))
        .collect();
    live.know(conv, &known);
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
                plain: false,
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
    let files = crate::cache::files(root);
    let folder: Option<PathBuf> = crate::cache::path_for(root, uid);
    let Some(history) = History::open(root, uid) else {
        return Ok(());
    };
    // Signed out meanwhile.
    if folder.is_none_or(|folder| files.signed_out(&folder)) {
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

/// Puts a page into the model, its "Not encrypted" marks before the messages.
pub(in crate::real) fn show<T: Transport + 'static>(live: &Live<T>, conv: ConvId, page: Page) {
    if !page.ttls.is_empty() {
        live.emit(ClientEvent::Vanish(VanishEvent::MessageTtls(page.ttls)));
    }
    if !page.unencrypted.is_empty() {
        live.emit(ClientEvent::Unencrypted {
            msgs: page.unencrypted,
        });
    }
    live.emit(ClientEvent::LocalHistoryLoaded {
        conv,
        messages: page.messages,
        has_older: page.has_older,
    });
}

/// The page before `before` of what a group's window let go of, down to `down_to`; the
/// server is asked when the history here has none of it.
pub(in crate::real) async fn load_trimmed<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    group: String,
    before: MsgId,
    down_to: Timestamp,
    limit: u32,
) {
    let stored = page(&live, &conv, Some(&before), limit)
        .await
        .map(|mut page| {
            page.messages.retain(|m| m.ts >= down_to);
            page
        });
    match stored {
        Some(mut page) if !page.messages.is_empty() => {
            // There is what was here before, and the server may have older still.
            page.has_older = true;
            show(&live, conv, page);
        }
        _ => load_group_history(live, conv, group, Some(before), limit).await,
    }
}

/// A jump to something that is not loaded: everything from it on, then what was found.
pub(in crate::real) async fn load_until<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    target: HistoryTarget,
    before: Option<MsgId>,
) {
    let (at, wanted) = (conv.clone(), target.clone());
    let now = map::now().millis();
    let found = with(&live, move |h| {
        let msg = match wanted {
            HistoryTarget::Message(id) => Some(id),
            HistoryTarget::Since(since) => h.first_since(&at, since.millis(), now)?,
        };
        let Some(msg) = msg else {
            return Ok(None);
        };
        let page = h.until(&at, &msg, before.as_ref(), JUMP_CONTEXT, now)?;
        Ok(page.map(|page| (msg, page)))
    })
    .await
    .flatten();
    let found = found.map(|(msg, mut page)| {
        // The server may have more of a group than this device.
        if matches!(map::parse_conv(&conv), Some((ThreadKind::Group, _))) {
            page.has_older = true;
        }
        if !page.messages.is_empty() {
            show(&live, conv.clone(), page);
        }
        msg
    });
    live.emit(ClientEvent::HistoryLocated {
        conv,
        target,
        found,
    });
}

/// The most matches of one search; the newest are kept.
const MAX_HITS: usize = 2_000;

/// How long a search waits for the user to type on before it reads the disk.
const SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

/// Every stored message of `conv` that matches, as the search bar matches the loaded ones.
pub(in crate::real) async fn search<T: Transport + 'static>(
    live: Arc<Live<T>>,
    conv: ConvId,
    query: String,
    filter: Filter,
    asked: u64,
) {
    tokio::time::sleep(SEARCH_PAUSE).await;
    if live.history_searches.load(Ordering::Relaxed) != asked {
        return;
    }
    let (at, wanted, narrow) = (conv.clone(), query.clone(), filter.clone());
    let now = map::now().millis();
    let hits = with_pauses(&live, move |h, pause| {
        let mut hits = Vec::new();
        h.scan_conv_pausing(&at, now, pause, |_, m, _| {
            if narrow.allows(&m.sender, m.ts)
                && narrow.allows_mentions(&m.body)
                && search::searchable_text(&m.body)
                    .is_some_and(|text| !search::find_matches(&text, &wanted).is_empty())
            {
                hits.push((m.server_id.clone(), m.ts));
            }
        })?;
        hits.sort_by(|a, b| {
            (a.1, a.0.as_str().len(), a.0.as_str()).cmp(&(b.1, b.0.as_str().len(), b.0.as_str()))
        });
        hits.drain(..hits.len().saturating_sub(MAX_HITS));
        Ok(hits)
    })
    .await
    .unwrap_or_default();
    live.emit(ClientEvent::HistorySearched {
        conv,
        query,
        filter,
        hits,
    });
}

/// Messages found in the history, and the ids of those marked "Not encrypted".
pub(in crate::real) type Matches = (Vec<(ConvId, IncomingMessage)>, Vec<MsgId>);

/// The stored messages that match `matches`, newest first, at most `limit`; with the ids of the
/// matches that are marked "Not encrypted".
pub(in crate::real) fn matching(
    history: &History,
    now: i64,
    limit: usize,
    pause: crate::cache::Pause,
    mut matches: impl FnMut(&IncomingMessage) -> bool,
) -> std::io::Result<Matches> {
    let mut found: Vec<(ConvId, IncomingMessage)> = Vec::new();
    let mut unencrypted = Vec::new();
    let mut floor = i64::MIN;
    history.scan_pausing(now, pause, |conv, m, plain| {
        if m.ts.millis() < floor || !matches(m) {
            return;
        }
        if plain {
            unencrypted.push(m.server_id.clone());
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
    Ok((found, unencrypted))
}
