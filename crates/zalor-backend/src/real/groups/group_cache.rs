//! Group refreshes after the chat list is loaded, the PC client's `GroupWorker` rules
//! (docs/re/cache-system.md section 3.3) on the persisted [`ListCache`]:
//!
//! - a realtime `group` event refetches that group at once ([`refetch`]; `_handleEventAGroup`);
//! - opening a group whose stored info is over a day old refreshes it silently
//!   ([`opened`]; `_checkSilentFetchInfo`);
//! - every day the group list versions are compared and only changed groups are read again
//!   ([`start_timer`]; `interval_fetch_group_version`, `startIntervalFetchGroupList`);
//! - member profiles come from the cache unless their `memVerList` version changed ([`members`]).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use zalo_client::Transport;
use zalo_client::api::GroupInfo;
use zalo_client::group_sync;
use zalo_client::list_cache::{ListCache, MemberEntry};
use zalo_realtime::ThreadKind;

use super::map::{self, now_ms};
use super::{Live, group_avatars};
use zalor_model::ClientEvent;

/// Makes sure one version-check timer runs per session.
#[derive(Default)]
pub(in crate::real) struct Timer(AtomicBool);

/// A realtime group event staled `group`: read it again now. Fire and forget.
pub(in crate::real) fn refetch<T: Transport + 'static>(live: &Arc<Live<T>>, group: String) {
    tokio::spawn(refetch_now(live.clone(), group));
}

/// The cached info of `ids`.
fn cached<T: Transport + 'static>(live: &Live<T>, ids: &[String]) -> BTreeMap<String, GroupInfo> {
    let cache = live.list_cache();
    ids.iter()
        .filter_map(|id| cache.groups.get(id).map(|g| (id.clone(), g.clone())))
        .collect()
}

/// Reads one group again and keeps it. A failed call leaves the entry stale, so the next list
/// load asks for it ([`ListCache::invalidate_group`]).
pub(in crate::real) async fn refetch_now<T: Transport + 'static>(
    live: Arc<Live<T>>,
    group: String,
) {
    let mut scratch = ListCache::new();
    let done =
        match group_sync::refetch_group(&live.api, &live.codec, &mut scratch, &group, now_ms())
            .await
        {
            Ok(r) => r,
            Err(e) => {
                log::warn!("cannot refetch group {group}: {e}");
                return;
            }
        };
    // The names before the cache is taken: the name table's lock comes first (`lock_order`).
    for id in &done.fetched {
        if let Some(info) = scratch.groups.get(id) {
            live.names().insert_group(id, &info.name);
        }
    }
    {
        let mut cache = live.list_cache();
        for id in &done.fetched {
            if let Some(info) = scratch.groups.remove(id) {
                cache.store_refetched(id, info, now_ms());
            }
        }
        for id in &done.removed {
            cache.remove_group(id);
        }
    }
    live.save_list_cache();
    // A group without a picture shows its members: the member list may have changed.
    group_avatars::spawn(&live, &cached(&live, &done.fetched));
}

/// A group conversation was opened: refresh its info silently when it is over a day old.
pub(in crate::real) fn opened<T: Transport + 'static>(live: &Arc<Live<T>>, group: &str) {
    if live.list_cache().take_silent_refresh(group, now_ms()) {
        refetch(live, group.to_owned());
    }
}

/// Starts the daily group version check (once per session). The task holds the session weakly
/// and ends with it or at sign-out.
pub(in crate::real) fn start_timer<T: Transport + 'static>(live: &Arc<Live<T>>) {
    if live.group_timer.0.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(live);
    tokio::spawn(async move {
        let mut after_check = false;
        loop {
            let wait = {
                let Some(live) = weak.upgrade() else { return };
                if live.list_writer.is_closed() {
                    return;
                }
                let due = live.list_cache().next_group_check_ms();
                until_check(due, now_ms(), after_check)
            };
            tokio::time::sleep(wait).await;
            let Some(live) = weak.upgrade() else { return };
            if live.list_writer.is_closed() {
                return;
            }
            check_versions(&live).await;
            after_check = true;
        }
    });
}

/// The time to the next check: none when it is overdue at start-up, at least a minute after a
/// check, so a failing one is not retried in a loop.
fn until_check(due_ms: u64, now_ms: u64, after_check: bool) -> Duration {
    let wait = Duration::from_millis(due_ms.saturating_sub(now_ms));
    if after_check {
        wait.max(Duration::from_mins(1))
    } else {
        wait
    }
}

/// The check asked for at start-up, ahead of its day: an overdue one is the timer's, which is
/// about to run it.
pub(in crate::real) async fn check_if_not_due<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let due = live.list_cache().next_group_check_ms();
    if due > now_ms() {
        check_versions(live).await;
    }
}

/// The groups the account is in, as the model is told.
pub(in crate::real) fn listed<'a>(
    ids: impl IntoIterator<Item = &'a String>,
    fresh: bool,
) -> ClientEvent {
    let groups = ids
        .into_iter()
        .map(|id| map::conv_id(ThreadKind::Group, id));
    ClientEvent::GroupsListed {
        groups: groups.collect(),
        fresh,
    }
}

/// The version check: `getlg/v4`, then `getmg-v2` for changed groups only. On a failure the
/// list time is not moved, so the timer retries after a minute.
pub(in crate::real) async fn check_versions<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let mut cache = live.list_cache().clone();
    let asked = std::time::Instant::now();
    let changed =
        match group_sync::check_versions(&live.api, &live.codec, &mut cache, now_ms()).await {
            Ok(r) => r,
            Err(e) => {
                log::warn!("group version check failed: {e}");
                return;
            }
        };
    live.outbox
        .member_of(cache.group_ids.keys().map(String::as_str), asked);
    log::info!(
        "group version check: {} read again, {} gone",
        changed.fetched.len(),
        changed.removed.len()
    );
    {
        // Only the group fields: friends, profiles and members may have moved meanwhile.
        let mut current = live.list_cache();
        current.group_ids = cache.group_ids;
        current.groups_listed_ms = cache.groups_listed_ms;
        current.groups = cache.groups;
        current.groups_at = cache.groups_at;
        current.groups_updated_ms = cache.groups_updated_ms;
    }
    live.save_list_cache();
    let event = listed(live.list_cache().group_ids.keys(), true);
    live.emit(event);
    let groups = cached(live, &changed.fetched);
    live.names().learn_groups(&groups);
    group_avatars::spawn(live, &groups);
}

/// Profiles of the `memVerList` `entries` (`"<uid>_<version>"`): stored ones when the version
/// matches, the rest from `social/group/members`.
pub(in crate::real) async fn members<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    entries: &[String],
) -> BTreeMap<String, MemberEntry> {
    let mut scratch = ListCache::new();
    {
        let cache = live.list_cache();
        for e in entries {
            let uid = zalo_client::list_cache::split_member_entry(e).0;
            if let Some(m) = cache.members.get(uid) {
                scratch.members.insert(uid.to_owned(), m.clone());
            }
        }
    }
    let before = scratch.members.clone();
    let out = group_sync::fetch_members(&live.api, &live.codec, &mut scratch, entries).await;
    let new: BTreeMap<String, MemberEntry> = scratch
        .members
        .into_iter()
        .filter(|(uid, m)| before.get(uid) != Some(m))
        .collect();
    if !new.is_empty() {
        live.list_cache().members.extend(new);
        live.save_list_cache();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_check_waits_for_the_day_but_never_spins() {
        let day = 86_400_000;
        assert_eq!(
            until_check(1_000 + day, 1_000, true),
            Duration::from_millis(day)
        );
        assert_eq!(until_check(5, 1_000, true), Duration::from_mins(1));
        assert_eq!(until_check(5, 1_000, false), Duration::ZERO);
    }
}
