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

use serde_json::Value;

use crate::api::{
    GetGroupInfo, GetGroupList, GetGroupMembers, GroupInfoResp, GroupList, from_value_lenient,
};
use crate::codec::SessionCodec;
use crate::error::Result;
use crate::http::{ApiClient, Transport};
use crate::list_cache::{ListCache, MemberEntry};

/// `memVerList` entries per `social/group/members` call.
pub const MEMBERS_PER_CALL: usize = 100;

/// Groups per `getmg-v2` request (PC `group_config.num_max_group_a_req`).
pub const GROUPS_PER_CALL: usize = 100;

/// `getmg-v2` (version 0) for `ids`, [`GROUPS_PER_CALL`] to a request and one request after
/// another, as PC does; the answers' maps and lists joined.
///
/// # Errors
/// The first request failed. A later failure keeps what was read, and the rest is asked for
/// again at the next load or check.
pub async fn group_infos<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    ids: &[String],
) -> Result<Value> {
    let mut all = Value::Null;
    for part in ids.chunks(GROUPS_PER_CALL) {
        match client.call_api_raw(&GetGroupInfo::all(part), codec).await {
            Ok(answer) => join(&mut all, answer),
            Err(e) if all.is_null() => return Err(e),
            Err(e) => {
                log::warn!("getmg-v2 failed after some groups were read: {e}");
                break;
            }
        }
    }
    Ok(all)
}

fn join(all: &mut Value, more: Value) {
    match (all, more) {
        (Value::Object(all), Value::Object(more)) => {
            for (key, value) in more {
                match all.get_mut(&key) {
                    Some(old) => join(old, value),
                    None => {
                        all.insert(key, value);
                    }
                }
            }
        }
        (Value::Array(all), Value::Array(more)) => all.extend(more),
        (all @ Value::Null, more) => *all = more,
        _ => {}
    }
}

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
        let read = group_infos(client, codec, &need)
            .await
            .and_then(|raw| Ok(from_value_lenient::<GroupInfoResp>(raw)?));
        match read {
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

    /// Source: PC `callApi` of the group fetcher (`compact-app-pc`): `getmg-v2` takes
    /// `group_config.num_max_group_a_req` = 100 groups a request.
    #[tokio::test]
    async fn many_groups_are_asked_for_a_hundred_at_a_time() {
        use crate::api::ApiCall as _;
        use crate::hosts::HostMap;
        use crate::http::ClientInfo;
        use crate::testing::ScriptedTransport;
        let t = ScriptedTransport::new();
        let codec = SessionCodec::from_enk("AAECAwQFBgcICQoLDA0ODw==").unwrap();
        let hosts =
            HostMap::from_login(&json!({"zpw_service_map_v3": {"group": ["https://g.test"]}}));
        let client = ApiClient::new(t, ClientInfo::new("imei", "box"), hosts);
        let url = format!("https://g.test{}", GetGroupInfo::PATH);
        for n in ["1", "2", "3"] {
            let data = json!({"gridInfoMap": {n: {"groupId": n}}, "removedsGroup": [n]});
            let inner = json!({"error_code": 0, "data": data}).to_string();
            let outer = json!({"error_code": 0, "data": codec.cipher().encrypt(&inner)});
            client.transport().push_ok(&url, 200, &outer.to_string());
        }
        let ids: Vec<String> = (0..201).map(|i| i.to_string()).collect();
        let raw = group_infos(&client, &codec, &ids).await.unwrap();
        assert_eq!(client.transport().requests().len(), 3);
        let out = answer(raw);
        assert_eq!(out.grid_info_map.len(), 3);
        assert_eq!(out.removeds_group.len(), 3);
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
