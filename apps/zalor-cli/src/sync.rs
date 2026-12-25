//! `zalor sync`: copy the message history from the phone (Sync V2) and keep it in the local
//! history store, where `zalor history` reads it.
//!
//! The run connects the realtime websocket (taking it over from an open Zalo Web/PC session, as
//! `zalor tail` does), asks the phone with cmd 590, follows its 601 controls, downloads and
//! decrypts the batch files, and closes every request with cmd 591
//! (`zalo_client::sync2`, `docs/re/sync-v2-flow.md`). The phone must be online with Zalo open;
//! it shows a prompt to confirm. No QR code is involved.
//!
//! Set `RUST_LOG=zalo_client=debug` to see each step (commands, statuses, batch indices, sizes;
//! never keys, URLs' queries or message text).

pub use crate::cli::SyncArgs;
use std::time::Duration;

use anyhow::{Context as _, bail};
use chrono::{Local, TimeZone as _};
use tokio::sync::{mpsc, oneshot, watch};
use zalo_client::compose::fetch_names;
use zalo_client::realtime::config_with_file_queues;
use zalo_client::sync2::{
    HistoryStore, LiveSyncIo, SyncEvent, SyncIdentity, SyncOptions, SyncResult, SyncRun,
    batch_error_name, sync_control, temp_key,
};
use zalo_realtime::{EventReceiver, RealtimeClient, RealtimeEvent, RealtimeHandle, TerminalReason};

use crate::account::now_ms;
use crate::chat::Ctx;
use crate::table::Table;

/// How long to wait for the websocket to authenticate.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to listen after connecting for a `transfer_msg` control (login "sync messages").
const SETTLE: Duration = Duration::from_secs(3);

fn fmt_time(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(|m| Local.timestamp_millis_opt(m).single())
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// Whether a progress event is worth a line (batches and downloads are thinned out).
fn worth_printing(event: &SyncEvent) -> bool {
    match event {
        SyncEvent::Batch {
            received,
            total,
            failed,
            ..
        } => {
            *failed
                || *received % 10 == 1
                || total.is_some_and(|t| i64::try_from(*received).is_ok_and(|r| r >= t))
        }
        SyncEvent::Downloading { done, total, .. } => *done == 0 || done == total,
        _ => true,
    }
}

/// Opens the realtime connection and listens briefly for a login `temp_key`.
async fn connect(
    ctx: &Ctx,
    cfg: zalo_realtime::RealtimeConfig,
) -> anyhow::Result<(RealtimeHandle, EventReceiver, Option<String>)> {
    let client = RealtimeClient::connect(cfg).context("starting the realtime client")?;
    let (handle, mut events) = client.into_parts();

    // Connect, and pick up a login `temp_key` if the server pushes one.
    let mut key = None;
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    let mut settle_until = None;
    loop {
        let until = settle_until.unwrap_or(deadline);
        let event = tokio::select! {
            ev = events.recv() => ev,
            () = tokio::time::sleep_until(until) => {
                if settle_until.is_some() {
                    break;
                }
                handle.shutdown();
                bail!("the realtime connection did not come up in {}s", CONNECT_TIMEOUT.as_secs());
            }
        };
        let Some(event) = event else {
            bail!("the realtime client stopped");
        };
        match &event {
            RealtimeEvent::Connected { .. } if settle_until.is_none() => {
                log::debug!("sync: realtime connected");
                settle_until = Some(tokio::time::Instant::now() + SETTLE);
            }
            RealtimeEvent::Terminated(TerminalReason::SessionExpired) => {
                return Err(crate::exit::SessionExpired.into());
            }
            RealtimeEvent::Terminated(reason) => bail!("realtime stopped: {reason:?}"),
            _ => {}
        }
        if let Some(k) = temp_key(
            &event,
            &ctx.device.imei,
            i64::try_from(now_ms()).unwrap_or(i64::MAX),
        ) {
            key = Some(k);
        }
    }
    if key.is_some() {
        eprintln!(
            "A one-time sync key from the login was found; the phone may not need to confirm."
        );
    }

    Ok((handle, events, key))
}

pub async fn run(ctx: &Ctx, args: &SyncArgs) -> anyhow::Result<()> {
    let mut identity =
        SyncIdentity::at_default_path(&ctx.uid).context("loading the sync identity key")?;
    if let Ok(dir) = zalo_client::session::data_dir() {
        crate::local::unlock(&dir, &ctx.uid);
    }
    let store = HistoryStore::at_default_path(&ctx.uid).context("opening the history store")?;
    let mut cfg = config_with_file_queues(&ctx.session, &ctx.device, None)
        .context("building the realtime connection from the stored session")?;
    cfg.session_check = Some(ctx.session_check()?);
    eprintln!(
        "Connecting to Zalo realtime. This takes over the realtime connection of an open Zalo \
         Web/PC session of this account."
    );
    eprintln!(
        "No QR code is needed. Keep the phone online with Zalo open: it will ask you to confirm \
         the sync. Ctrl-C cancels."
    );
    let (handle, mut events, key) = connect(ctx, cfg).await?;

    // Forward the sync controls; dropping `tx` ends the run with "connection closed".
    let (tx, mut controls) = mpsc::unbounded_channel();
    let (stopped_tx, stopped_rx) = oneshot::channel::<Option<TerminalReason>>();
    let forward = tokio::spawn(async move {
        let mut terminal = None;
        while let Some(ev) = events.recv().await {
            if let Some(c) = sync_control(&ev) {
                let _ = tx.send(c);
            } else if let RealtimeEvent::Terminated(reason) = ev {
                terminal = Some(reason);
                break;
            }
        }
        drop(tx);
        let _ = stopped_tx.send(terminal);
    });

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let ctrl_c = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("Cancelling...");
            let _ = cancel_tx.send(true);
        }
    });

    let options = SyncOptions {
        from_ms: if args.all {
            0
        } else {
            SyncOptions::last_days(args.days, now_ms()).from_ms
        },
        messages: !args.conversations_only,
        device_name: if ctx.device.computer_name.is_empty() {
            "zalor".into()
        } else {
            ctx.device.computer_name.clone()
        },
        temp_key: key,
        confirm_timeout: Duration::from_secs(args.confirm_timeout.max(10)),
        batch_timeout: Duration::from_secs(args.batch_timeout.max(5)),
        ..SyncOptions::default()
    };
    let io = LiveSyncIo {
        realtime: &handle,
        api: &ctx.client,
        codec: &ctx.codec,
    };
    let result = SyncRun {
        io: &io,
        controls: &mut controls,
        identity: &mut identity,
        options: &options,
        cancel: Some(cancel_rx),
    }
    .run(|event| {
        if worth_printing(&event) {
            eprintln!("{}", event.describe());
        }
    })
    .await;

    ctrl_c.abort();
    handle.shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(2), stopped_rx).await;
    forward.abort();

    let result = result.context("the sync failed")?;
    let root = zalo_client::session::data_dir().context("finding the data directory")?;
    let (written, added) = keep(&store, &result, &root, &ctx.uid)?;
    print_summary(ctx, &result, &store, written, added).await;
    Ok(())
}

/// Saves what was synced. The phone still has what was removed on this computer, so that is
/// taken out again, as the app does.
fn keep(
    store: &HistoryStore,
    result: &SyncResult,
    root: &std::path::Path,
    uid: &str,
) -> anyhow::Result<(usize, usize)> {
    let counts = store
        .save(result, now_ms())
        .context("saving the synced history")?;
    zalor_backend::real::scrub_restored(root, uid);
    Ok(counts)
}

async fn print_summary(
    ctx: &Ctx,
    result: &SyncResult,
    store: &HistoryStore,
    written: usize,
    added: usize,
) {
    let resolved: Vec<_> = result
        .conversations
        .iter()
        .filter(|c| c.thread_id.is_some())
        .collect();
    let users: Vec<String> = resolved
        .iter()
        .filter(|c| !c.group)
        .filter_map(|c| c.thread_id.clone())
        .collect();
    let groups: Vec<String> = resolved
        .iter()
        .filter(|c| c.group)
        .filter_map(|c| c.thread_id.clone())
        .collect();
    let names = match fetch_names(&ctx.client, &ctx.codec, &users, &groups).await {
        Ok(n) => n,
        Err(e) => {
            eprintln!("warning: could not look up names: {e}");
            zalo_client::compose::FetchedNames::default()
        }
    };
    let mut t = Table::new(&["TYPE", "ID", "NAME", "MESSAGES", "LAST"]);
    for c in &resolved {
        let id = c.thread_id.as_deref().unwrap_or_default();
        let name = if c.group {
            names.groups.get(id)
        } else {
            names.users.get(id)
        };
        t.row(vec![
            if c.group { "group" } else { "user" }.into(),
            id.to_owned(),
            name.cloned().unwrap_or_default(),
            c.messages.len().to_string(),
            fmt_time(c.last_ts),
        ]);
    }
    print!("{}", t.render());
    println!(
        "{} message(s) in {} conversation(s) ({} 1-1, {} group); {added} new, {written} \
         conversation file(s) written to {}.",
        result.message_count(),
        resolved.len(),
        users.len(),
        groups.len(),
        store.dir().display(),
    );
    if result.unresolved() > 0 {
        println!(
            "{} conversation(s) were skipped: Zalo did not resolve their ids.",
            result.unresolved()
        );
    }
    if !result.failures.is_empty() {
        let mut codes: Vec<String> = result
            .failures
            .iter()
            .map(|f| format!("{} ({})", f.code, batch_error_name(f.code)))
            .collect();
        codes.sort();
        codes.dedup();
        println!(
            "{} part(s) failed on the phone: {}.",
            result.failures.len(),
            codes.join(", ")
        );
    }
    if let Some(why) = &result.incomplete {
        println!("The sync stopped early ({why}); what arrived before was saved.");
    }
    println!("Read a chat with `zalor history --user <ID>` or `zalor history --group <ID>`.");
}

#[cfg(test)]
mod keep_tests {
    use zalo_client::sync2::{SyncedConversation, SyncedMessage};
    use zalor_backend::cache::history::History;
    use zalor_model::{ConvId, HistoryOp, MsgId};

    use super::*;

    #[test]
    fn a_sync_does_not_bring_back_what_was_removed_here() {
        let root = tempfile::tempdir().unwrap();
        let history = History::open(root.path(), "100").unwrap();
        history
            .apply(&[HistoryOp::Delete {
                conv: ConvId::new("u:7"),
                msg: MsgId::new("1"),
            }])
            .unwrap();
        let message = |id: &str| SyncedMessage {
            msg_id: id.into(),
            cli_msg_id: id.into(),
            uid_from: Some("7".into()),
            sender_gid: String::new(),
            ts: 1_700_000_000_000,
            msg_type: 1,
            status: 4,
            content: format!("message {id}"),
            meta: None,
        };
        let result = SyncResult {
            conversations: vec![SyncedConversation {
                partition: "oneone/7".into(),
                global_id: "7".into(),
                group: false,
                thread_id: Some("7".into()),
                last_ts: 1_700_000_000_000,
                last_msg_id: "2".into(),
                responded_by_me: false,
                messages: vec![message("1"), message("2")],
            }],
            ..SyncResult::default()
        };
        let store = HistoryStore::open(HistoryStore::dir_in(root.path(), "100"));
        keep(&store, &result, root.path(), "100").unwrap();
        let stored = store.load(false, "7").unwrap().unwrap();
        let ids: Vec<_> = stored.messages.iter().map(|m| m.msg_id.as_str()).collect();
        assert_eq!(ids, ["2"]);
    }
}
