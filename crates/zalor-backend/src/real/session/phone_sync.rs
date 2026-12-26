//! "Sync messages from phone".

use std::path::Path;

use crate::real::*;

/// The model's sync status for a progress event.
pub(in crate::real) fn sync_status_for(event: &SyncEvent) -> (SyncPhase, String) {
    let phase = match event {
        SyncEvent::ApprovalNeeded | SyncEvent::WakeUpSent => SyncPhase::NeedsPhone,
        _ => SyncPhase::Running,
    };
    let text = match event {
        SyncEvent::Requested { .. } => t("sync.waiting").to_owned(),
        other => phrases::sync_event_text(other),
    };
    (phase, text)
}

/// "Sync messages from phone": runs Sync V2 on the live realtime connection, saves the result
/// and hands it to the model.
pub(in crate::real) async fn phone_sync<T: Transport + 'static>(
    live: Arc<Live<T>>,
    realtime: RealtimeHandle,
    mut controls: UnboundedReceiver<Sync2Control>,
    cancel: watch::Receiver<bool>,
    temp_key: Option<String>,
) {
    let Some(root) = live.sync_root.clone() else {
        live.sync_progress(SyncPhase::Failed, t("sync.no_data_dir"));
        return;
    };
    let (path, uid) = (root.join(IDENTITY_FILE), live.uid.clone());
    let fence = live.fence.clone();
    let load = move || {
        fence
            .write(|| SyncIdentity::load_or_create(path, &uid))
            .unwrap_or_else(|| Err(zalo_client::Error::Storage("signed out".to_owned())))
    };
    let mut identity = match blocking(load).await {
        Ok(i) => i,
        Err(e) => {
            // On a phone the key file is sealed, and the error's own words are for the log.
            #[cfg(target_os = "android")]
            let text = {
                log::warn!("the sync key is unavailable: {e}");
                t("sync.key_failed_phone").to_owned()
            };
            #[cfg(not(target_os = "android"))]
            let text = tf("sync.key_failed", &[("error", &e.clone())]);
            live.sync_progress(SyncPhase::Failed, text);
            return;
        }
    };
    let options = SyncOptions {
        device_name: live.device_name.clone(),
        temp_key,
        ..SyncOptions::last_days(SYNC_DAYS, u64::try_from(map::now().millis()).unwrap_or(0))
    };
    let io = LiveSyncIo {
        realtime: &realtime,
        api: &live.api,
        codec: &live.codec,
    };
    let events = live.events.clone();
    // A history deleted while the phone is sending stays deleted.
    let since = crate::real::scrub::history_generation(&root, &live.uid);
    let result = SyncRun {
        io: &io,
        controls: &mut controls,
        identity: &mut identity,
        options: &options,
        cancel: Some(cancel),
    }
    .run(move |event| {
        let (phase, text) = sync_status_for(&event);
        emit_to(
            &events,
            ClientEvent::SyncProgress(SyncStatus { phase, text }),
        );
    })
    .await;
    let result = match result {
        Ok(r) => r,
        Err(sync2::SyncError::Cancelled) => {
            live.sync_progress(SyncPhase::Failed, t("sync.cancelled"));
            return;
        }
        Err(e) => {
            log::warn!("sync from phone failed: {e}");
            live.sync_progress(
                SyncPhase::Failed,
                tf("sync.failed", &[("error", &e.to_string())]),
            );
            return;
        }
    };
    live.sync_progress(SyncPhase::Running, t("sync.saving"));
    let saved = save_synced(&live, &result, since).await;
    if let Err(e) = &saved {
        log::warn!("cannot save the synced history: {e}");
    }
    if crate::real::scrub::history_generation(&root, &live.uid) != since {
        live.sync_progress(SyncPhase::Failed, t("sync.history_deleted"));
        return;
    }
    apply_synced(&live, &result).await;
    live.note_sync_keys(&result.sender_keys);
    live.sync_progress(SyncPhase::Done, done_text(&result, saved));
    // The rows above are bare: the chat list's load gives them pictures and members, and
    // names the senders of their last lines, in its own batches.
    tokio::spawn(load_conversations(live));
}

/// What the line under the sync says when it is over.
fn done_text(result: &SyncResult, saved: Result<(), String>) -> String {
    let mut text = tf(
        "sync.done",
        &[
            ("messages", &result.message_count().to_string()),
            (
                "conversations",
                &(result.conversations.len() - result.unresolved()).to_string(),
            ),
        ],
    );
    if !result.failures.is_empty() {
        let n = result.failures.len().to_string();
        let _ = write!(text, " {}", tf("sync.part_failed", &[("n", &n)]));
    }
    if let Some(why) = &result.incomplete {
        let _ = write!(
            text,
            " {}",
            tf("sync.stopped_early", &[("why", &why.clone())])
        );
    }
    if let Err(e) = saved {
        let _ = write!(text, " {}", tf("sync.not_saved", &[("error", &e)]));
    }
    text
}

/// Writes a sync result to the synced history, unless signed out meanwhile.
pub(in crate::real) async fn save_synced<T: Transport + 'static>(
    live: &Live<T>,
    result: &SyncResult,
    since: u64,
) -> Result<(), String> {
    let store = live.history_store().ok_or("no data directory")?;
    let (result, fence) = (result.clone(), live.fence.clone());
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let (root, uid) = (live.sync_root.clone(), live.uid.clone());
    blocking(move || {
        let done = fence
            .write(|| {
                let _synced = crate::real::scrub::synced();
                let root = root.as_deref();
                save_unless_deleted(&store, root, &uid, since, &result, now)
            })
            .unwrap_or_else(|| Err(zalo_client::Error::Storage("signed out".to_owned())));
        // The phone may still have what was removed here.
        if let Some(root) = root {
            let convs: Vec<_> = result
                .conversations
                .iter()
                .filter_map(|c| {
                    let kind = if c.group {
                        ThreadKind::Group
                    } else {
                        ThreadKind::User
                    };
                    Some(map::conv_id(kind, c.thread_id.as_deref()?))
                })
                .collect();
            crate::real::scrub::removed(&root, &uid, &convs);
        }
        done
    })
    .await
    .map(drop)
}

/// Hands a sync result to the model: new conversations first (named where possible), then each
/// conversation's messages as history.
pub(in crate::real) async fn apply_synced<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    result: &SyncResult,
) {
    let resolved: Vec<_> = result
        .conversations
        .iter()
        .filter_map(|c| c.thread_id.as_deref().map(|id| (c, id)))
        .collect();
    let users: Vec<String> = resolved
        .iter()
        .filter(|(c, _)| !c.group)
        .map(|(_, id)| (*id).to_owned())
        .collect();
    resolve_users(live.clone(), users).await;
    let mut discovered = Vec::new();
    let mut histories = Vec::new();
    for (c, id) in resolved {
        // A 1-1 chat synced without messages is not a chat-list row (the official list only has
        // conversations with a last message).
        if !c.group && c.messages.is_empty() {
            continue;
        }
        let thread = if c.group {
            ThreadKind::Group
        } else {
            ThreadKind::User
        };
        let conv = map::conv_id(thread, id);
        let msgs: Vec<GroupMsg> = c
            .messages
            .iter()
            .map(|m| to_group_msg(c, m, &live.uid))
            .collect();
        live.know(&conv, &msgs);
        let messages: Vec<_> = msgs.iter().map(|g| map::incoming(g, &live.uid)).collect();
        let (kind, name) = {
            let names = live.names();
            if c.group {
                (
                    ConversationKind::Group { member_count: 0 },
                    names.group(id).unwrap_or(id).to_owned(),
                )
            } else {
                (
                    ConversationKind::Direct {
                        peer: UserId::new(id),
                    },
                    names.user(id).unwrap_or(id).to_owned(),
                )
            }
        };
        let mut conversation = Conversation::new(conv.clone(), kind, name);
        conversation.last_activity = Timestamp(i64::try_from(c.last_ts).unwrap_or(0));
        if let Some(last) = messages.last() {
            conversation.last_activity = conversation.last_activity.max(last.ts);
            conversation.last_message = Some(Preview {
                sender: last.sender.clone(),
                text: last.body.preview_text(),
                ts: last.ts,
            });
        }
        discovered.push(conversation);
        if !messages.is_empty() {
            histories.push((conv, messages));
        }
    }
    // Counts only: what the list does not get, by why.
    log::info!(
        "synced: left out {} conversation(s) whose id did not resolve, {} one-to-one without messages",
        result.unresolved(),
        result
            .conversations
            .iter()
            .filter(|c| c.thread_id.is_some() && !c.group && c.messages.is_empty())
            .count()
    );
    log::debug!(
        "synced: {} conversation(s), {} with messages",
        discovered.len(),
        histories.len()
    );
    live.emit(ClientEvent::ConversationsDiscovered(discovered));
    for (conv, messages) in histories {
        live.emit(ClientEvent::HistoryLoaded {
            conv,
            messages,
            has_older: false,
        });
    }
}

/// Saves `result`, unless the history was deleted since `since` was taken. Under
/// [`crate::real::scrub::SYNCED`], which the deletion holds too.
fn save_unless_deleted(
    store: &HistoryStore,
    root: Option<&Path>,
    uid: &str,
    since: u64,
    result: &SyncResult,
    now: u64,
) -> zalo_client::Result<()> {
    if root.is_some_and(|r| crate::real::scrub::history_generation(r, uid) != since) {
        return Ok(());
    }
    store.save(result, now).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sync_that_ran_across_a_deletion_keeps_nothing() {
        let dir = zalo_client::testing::TempDir::new("zalor-sync-deleted");
        let root = dir.path();
        let store = HistoryStore::open(HistoryStore::dir_in(root, "me"));
        let result = SyncResult {
            conversations: vec![zalo_client::sync2::SyncedConversation {
                partition: "oneone/G".into(),
                global_id: "G".into(),
                group: false,
                thread_id: Some("u9".into()),
                last_ts: 1,
                last_msg_id: "0".into(),
                responded_by_me: true,
                messages: Vec::new(),
            }],
            ..SyncResult::default()
        };
        let since = crate::real::scrub::history_generation(root, "me");
        crate::real::scrub::history_deleting(root, "me");
        save_unless_deleted(&store, Some(root), "me", since, &result, 1).unwrap();
        assert!(store.list().unwrap().conversations.is_empty());
        let since = crate::real::scrub::history_generation(root, "me");
        save_unless_deleted(&store, Some(root), "me", since, &result, 1).unwrap();
        assert_eq!(store.list().unwrap().conversations.len(), 1);
    }
}
