//! "Sync messages from phone".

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
    let saved = save_synced(&live, &result).await;
    if let Err(e) = &saved {
        log::warn!("cannot save the synced history: {e}");
    }
    apply_synced(&live, &result).await;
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
    live.note_sync_keys(&result.sender_keys);
    if let Err(e) = saved {
        let _ = write!(text, " {}", tf("sync.not_saved", &[("error", &e)]));
    }
    live.sync_progress(SyncPhase::Done, text);
}

/// Writes a sync result to the synced history, unless signed out meanwhile.
async fn save_synced<T: Transport + 'static>(
    live: &Live<T>,
    result: &SyncResult,
) -> Result<(), String> {
    let store = live.history_store().ok_or("no data directory")?;
    let (result, fence) = (result.clone(), live.fence.clone());
    let now = u64::try_from(map::now().millis()).unwrap_or(0);
    let (root, uid) = (live.sync_root.clone(), live.uid.clone());
    blocking(move || {
        let done = fence
            .write(|| {
                let _synced = crate::real::scrub::SYNCED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                store.save(&result, now)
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
