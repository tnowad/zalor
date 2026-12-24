//! The words the real client puts in front of the user itself: group-event system lines and the
//! progress of "sync messages from phone". They are looked up in the language the window shows
//! (`zalor_ui::i18n`), so the notifier thread, the model and the window agree.

use zalo_client::sync2::{RequestKind, SyncDeviceStatus, SyncEvent};
use zalor_ui::i18n::{t, tf};

/// The phone's state, as a phrase key of the sync progress.
fn phone_key(status: SyncDeviceStatus) -> &'static str {
    match status {
        SyncDeviceStatus::Active => "sync.phone_active",
        SyncDeviceStatus::Idle => "sync.phone_idle",
        SyncDeviceStatus::WaitingConfirm => "sync.phone_waiting",
        SyncDeviceStatus::Confirmed => "sync.phone_confirmed",
        SyncDeviceStatus::BypassConfirmed => "sync.phone_bypass",
        SyncDeviceStatus::UserReject => "sync.phone_rejected",
        SyncDeviceStatus::UserCancel => "sync.phone_cancelled",
        SyncDeviceStatus::Busy => "sync.phone_busy",
        SyncDeviceStatus::LowStorage => "sync.phone_storage",
        SyncDeviceStatus::Logout => "sync.phone_logout",
    }
}

/// What could not be done, for [`could_not`]; each has a phrase `err.what.<words_joined>`.
#[cfg(test)]
pub(super) const WHAT: [&str; 24] = [
    "pin the poll",
    "create the poll",
    "vote",
    "add the option",
    "lock the poll",
    "send the poll to the group",
    "create the reminder",
    "save the reminder",
    "delete the reminder",
    "answer the reminder",
    "create the note",
    "save the note",
    "accept the friend request",
    "block this Official Account",
    "block this person",
    "cancel the friend request",
    "change who sees your diary",
    "decline the friend request",
    "decline the invitation",
    "dismiss this suggestion",
    "join the group",
    "remove this friend",
    "send the friend request",
    "unblock this person",
];

/// "Could not {what}: {e}" in the app's language. `what` is the English the log has.
pub(super) fn could_not(what: &str, e: &zalo_client::Error) -> String {
    let key = format!("err.what.{}", what.replace(' ', "_"));
    let words = zalor_ui::i18n::t_dyn(&key);
    let words = if words == key { what } else { words };
    tf("err.could_not", &[("what", words), ("e", &e.to_string())])
}

/// Every key [`sync_event_text`] and the phone-sync task ask for (the tests check each exists in
/// both languages).
#[cfg(test)]
pub(super) const SYNC_KEYS: [&str; 33] = [
    "sync.cleaned",
    "sync.asked_list",
    "sync.asked_messages",
    "sync.phone",
    "sync.phone_active",
    "sync.phone_idle",
    "sync.phone_waiting",
    "sync.phone_confirmed",
    "sync.phone_bypass",
    "sync.phone_rejected",
    "sync.phone_cancelled",
    "sync.phone_busy",
    "sync.phone_storage",
    "sync.phone_logout",
    "sync.approve",
    "sync.wake_up",
    "sync.batch",
    "sync.batch_failed",
    "sync.downloading",
    "sync.listed",
    "sync.messages_progress",
    "sync.resolving",
    "sync.finished",
    "sync.finished_failed",
    "sync.no_data_dir",
    "sync.key_failed",
    "sync.cancelled",
    "sync.failed",
    "sync.saving",
    "sync.done",
    "sync.part_failed",
    "sync.stopped_early",
    "sync.not_saved",
];

/// Why the stored session could not be used. A phone has no keyring to name.
#[cfg(not(target_os = "android"))]
pub(super) const SESSION_UNREADABLE: &str = "session.unreadable";
#[cfg(target_os = "android")]
pub(super) const SESSION_UNREADABLE: &str = "session.unreadable_phone";
#[cfg(not(target_os = "android"))]
pub(super) const SESSION_REJECTED: &str = "session.rejected";
#[cfg(target_os = "android")]
pub(super) const SESSION_REJECTED: &str = "session.rejected_phone";

/// One line for a progress event of the phone sync, in the window's language.
pub(super) fn sync_event_text(event: &SyncEvent) -> String {
    match event {
        SyncEvent::CleanedUp { sessions } => tf("sync.cleaned", &[("n", &sessions.to_string())]),
        SyncEvent::Requested {
            kind: RequestKind::Conversations,
            ..
        } => t("sync.asked_list").to_owned(),
        SyncEvent::Requested {
            kind: RequestKind::Messages,
            index,
            partitions,
        } => tf(
            "sync.asked_messages",
            &[
                ("partitions", &partitions.to_string()),
                ("index", &index.to_string()),
            ],
        ),
        SyncEvent::Phone(status) => tf("sync.phone", &[("status", t(phone_key(*status)))]),
        SyncEvent::ApprovalNeeded => t("sync.approve").to_owned(),
        SyncEvent::WakeUpSent => t("sync.wake_up").to_owned(),
        SyncEvent::Batch {
            idx,
            received,
            total,
            failed,
            ..
        } => {
            let total = total.map_or_else(|| "?".to_owned(), |t| t.to_string());
            let args = [
                ("idx", idx.to_string()),
                ("received", received.to_string()),
                ("total", total),
            ];
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            tf(
                if *failed {
                    "sync.batch_failed"
                } else {
                    "sync.batch"
                },
                &args,
            )
        }
        SyncEvent::Downloading { done, total, .. } => tf(
            "sync.downloading",
            &[("done", &done.to_string()), ("total", &total.to_string())],
        ),
        SyncEvent::ConversationsListed { total } => {
            tf("sync.listed", &[("total", &total.to_string())])
        }
        SyncEvent::MessagesProgress {
            done,
            total,
            messages,
        } => tf(
            "sync.messages_progress",
            &[
                ("done", &done.to_string()),
                ("total", &total.to_string()),
                ("messages", &messages.to_string()),
            ],
        ),
        SyncEvent::ResolvingIds { count } => tf("sync.resolving", &[("n", &count.to_string())]),
        SyncEvent::Finished {
            conversations,
            messages,
            failures,
        } => {
            let args = [
                ("messages", messages.to_string()),
                ("conversations", conversations.to_string()),
                ("failures", failures.to_string()),
            ];
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            tf(
                if *failures > 0 {
                    "sync.finished_failed"
                } else {
                    "sync.finished"
                },
                &args,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use zalor_ui::i18n::{Lang, with_lang};

    use super::*;

    /// Every key exists in both languages (a missing one would show as the key).
    #[test]
    fn every_phrase_is_translated() {
        let keys = SYNC_KEYS
            .iter()
            .chain(zalo_client::content::GROUP_EVENT_KEYS.iter());
        for key in keys {
            for lang in [Lang::En, Lang::Vi] {
                with_lang(lang, || {
                    assert_ne!(tf(key, &[]), *key, "{key} is missing in {lang:?}");
                });
            }
        }
    }

    #[test]
    fn every_failed_act_is_translated() {
        for what in WHAT {
            let key = format!("err.what.{}", what.replace(' ', "_"));
            for lang in [Lang::En, Lang::Vi] {
                with_lang(lang, || {
                    assert_ne!(zalor_ui::i18n::t_dyn(&key), key, "{lang:?}");
                });
            }
        }
    }

    #[test]
    fn progress_lines_follow_the_language() {
        let event = SyncEvent::MessagesProgress {
            done: 2,
            total: 5,
            messages: 40,
        };
        let en = with_lang(Lang::En, || sync_event_text(&event));
        let vi = with_lang(Lang::Vi, || sync_event_text(&event));
        assert!(en.contains("2/5") && en.contains("40"), "{en}");
        assert!(vi.contains("2/5") && vi.contains("40"), "{vi}");
        assert_ne!(en, vi);
        let failed = SyncEvent::Finished {
            conversations: 3,
            messages: 9,
            failures: 1,
        };
        assert!(with_lang(Lang::En, || sync_event_text(&failed)).contains("failed"));
    }

    #[test]
    fn group_events_are_translated_with_the_app_translator() {
        let data = serde_json::json!({
            "sourceId": "1", "groupName": "Nhóm",
            "updateMembers": [{"id": "2", "dName": "Bình"}]
        });
        let names = |uid: &str| (uid == "1").then(|| "An".to_owned());
        let text = |lang| {
            with_lang(lang, || {
                zalo_client::content::group_event_text_with("update", &data, "me", names, &tf)
            })
        };
        let en = text(Lang::En).unwrap_or_default();
        let vi = text(Lang::Vi).unwrap_or_default();
        assert!(
            en.contains("renamed the group") && en.contains("An"),
            "{en}"
        );
        assert!(vi.contains("An") && !vi.contains("renamed"), "{vi}");
    }
}
