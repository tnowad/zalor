//! Group refreshes that run after the chat list is loaded, with the PC client's rules
//! (`docs/re/cache-system.md` section 3.3), on top of [`ListCache`]:
//!
//! - [`check_versions`]: the background version check, `GroupWorker.doFetchGroupList` ->
//!   `handleDataGroupsVersion`: `getlg/v4`, then `getmg-v2` (version 0) for the groups whose
//!   `gridVerMap` version differs from the stored one. Repeated every
//!   [`GROUP_VERSION_CHECK_MS`](crate::list_cache::GROUP_VERSION_CHECK_MS).
//! - [`refetch_group`]: one group again, for a realtime group event (`_handleEventAGroup`'s
//!   fallback `getmg-v2`) and for the silent refresh of a group opened with info older than a
//!   day (`_checkSilentFetchInfo` -> `_handleSilentFetch`).
//! - [`fetch_members`]: member profiles, only the ones whose `memVerList` version is not stored.

use std::collections::BTreeMap;

use crate::api::{
    GetGroupInfo, GetGroupList, GetGroupMembers, GroupInfoResp, GroupList, from_value_lenient,
};
use crate::codec::SessionCodec;
use crate::error::Result;
use crate::http::{ApiClient, Transport};
use crate::list_cache::{ListCache, MemberEntry};

/// `memVerList` entries per `social/group/members` call.
pub const MEMBERS_PER_CALL: usize = 100;

/// What a refresh changed.
#[derive(Default, PartialEq, Eq)]
pub struct Refreshed {
    /// Groups whose info was read again.
    pub fetched: Vec<String>,
    /// Groups that are gone (left the list, or `removedsGroup`).
    pub removed: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct Refreshed {}
);

/// The background version check: reads the group list and fetches only changed groups.
///
/// # Errors
/// The `getlg/v4` call failed; `cache` is unchanged then. A failed `getmg-v2` leaves the
/// groups to the next check.
pub async fn check_versions<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    now_ms: u64,
) -> Result<Refreshed> {
    let raw = client.call_api_raw(&GetGroupList, codec).await?;
    let list: GroupList = from_value_lenient(raw)?;
    let before: Vec<String> = cache.group_ids.keys().cloned().collect();
    cache.apply_group_list(&list, now_ms);
    let removed = before
        .into_iter()
        .filter(|id| !cache.group_ids.contains_key(id))
        .collect();
    let need = cache.groups_to_fetch();
    let mut fetched = Vec::new();
    if !need.is_empty() {
        match client
            .call_api(&GetGroupInfo::all(need.iter()), codec)
            .await
        {
            Ok(info) => {
                fetched = need
                    .into_iter()
                    .filter(|id| info.grid_info_map.contains_key(id))
                    .collect();
                cache.store_groups(info.grid_info_map, now_ms);
            }
            Err(e) => log::warn!("group version check: getmg-v2 failed: {e}"),
        }
    }
    Ok(Refreshed { fetched, removed })
}

/// Reads one group again (`getmg-v2`, version 0) and stores it; a group the answer lists under
/// `removedsGroup`, or does not return, is dropped when the server says it is removed.
///
/// # Errors
/// The call failed; `cache` is unchanged (the entry stays stale).
pub async fn refetch_group<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    group: &str,
    now_ms: u64,
) -> Result<Refreshed> {
    let raw = client
        .call_api_raw(&GetGroupInfo::all([group]), codec)
        .await?;
    let answer: GroupInfoResp = from_value_lenient(raw)?;
    Ok(apply_refetch(cache, group, answer, now_ms))
}

fn apply_refetch(
    cache: &mut ListCache,
    group: &str,
    mut answer: GroupInfoResp,
    now_ms: u64,
) -> Refreshed {
    let mut out = Refreshed::default();
    if let Some(info) = answer.grid_info_map.remove(group) {
        cache.store_refetched(group, info, now_ms);
        out.fetched.push(group.to_owned());
    } else if answer.removeds_group.iter().any(|v| matches_id(v, group)) {
        cache.remove_group(group);
        out.removed.push(group.to_owned());
    }
    out
}

fn matches_id(v: &serde_json::Value, id: &str) -> bool {
    v.as_str().is_some_and(|s| s == id) || v.as_u64().is_some_and(|n| n.to_string() == id)
}

/// Member profiles for `entries` (a group's `memVerList`): the ones stored at that version come
/// from `cache`, the rest from `social/group/members` (in calls of [`MEMBERS_PER_CALL`]) and are
/// stored. Returns uid to profile for every entry that could be resolved. A failed call leaves its
/// members out (and unstored, so they are asked for again).
pub async fn fetch_members<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    entries: &[String],
) -> BTreeMap<String, MemberEntry> {
    for chunk in cache.members_to_fetch(entries).chunks(MEMBERS_PER_CALL) {
        match client
            .call_api(
                &GetGroupMembers {
                    friend_pversion_map: chunk.to_vec(),
                },
                codec,
            )
            .await
        {
            Ok(r) => cache.store_members(chunk, members_of(r.profiles)),
            Err(e) => log::warn!("member profiles: {e}"),
        }
    }
    entries
        .iter()
        .filter_map(|e| {
            let uid = crate::list_cache::split_member_entry(e).0;
            cache.members.get(uid).map(|m| (uid.to_owned(), m.clone()))
        })
        .collect()
}

fn members_of(
    profiles: BTreeMap<String, crate::api::MemberProfile>,
) -> BTreeMap<String, MemberEntry> {
    profiles
        .into_iter()
        .map(|(uid, p)| {
            let name = if p.display_name.is_empty() {
                p.zalo_name
            } else {
                p.display_name
            };
            (
                uid,
                MemberEntry {
                    version: String::new(),
                    name,
                    avatar: p.avatar,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(v: serde_json::Value) -> GroupInfoResp {
        from_value_lenient(v).unwrap()
    }

    #[test]
    fn a_refetched_group_replaces_the_entry_and_a_removed_one_goes() {
        let mut c = ListCache::new();
        let out = apply_refetch(
            &mut c,
            "g1",
            answer(json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "N", "version": "4"}}})),
            9,
        );
        assert_eq!(out.fetched, ["g1"]);
        assert_eq!(c.groups["g1"].name, "N");
        assert_eq!(c.group_ids["g1"], "4");
        let out = apply_refetch(&mut c, "g1", answer(json!({"removedsGroup": ["g1"]})), 10);
        assert_eq!(out.removed, ["g1"]);
        assert!(c.groups.is_empty() && c.group_ids.is_empty());
        // Nothing said about it: left as it is.
        let out = apply_refetch(&mut c, "g2", answer(json!({})), 11);
        assert_eq!(out, Refreshed::default());
    }
}
