//! Renewal of avatar URLs that are about to expire, after the Zalo PC app's `avatarLinkRenew`
//! (docs/re/cache-system.md, 3.8).
//!
//! Avatar URLs are signed; the `time` query parameter is the expiry in seconds
//! (`parseAvatarUrl`: `exp_time = Number(searchParams.get("time"))`).
//!
//! | Here | Zalo PC |
//! |---|---|
//! | [`expiry`] reads `time`; no `time` means the URL does not expire | `parseAvatarUrl`; `isExpired`: `!e \|\| e.exp_time <= 0 \|\| now >= exp_time` (the original then renews only with `enabled_renew_by_params`, which zalor does not do) |
//! | [`due`]: renew when [`RENEW_DAYS_BEFORE_EXPIRE`] days or less are left | `renew_days_before_expire: 3` |
//! | at most [`BATCH_SIZE`] users per request | `batch_size: 100` |
//! | the renewed URL replaces the stored one and the UI is told | `fetchAndUpdateProfiles` + `notifyRenewed` (`emitMultipleAvatarsRenewed`) |
//!
//! What zalor stores are the friends of the cached `getfriends` answer
//! ([`zalo_client::list_cache::ListCache::friends`], reused for 36 hours, so a URL can enter the
//! 3-day window while the list is still considered fresh). They are renewed with `getminiprofiles` (the original uses its profile APIs).
//! Not done: the retry bookkeeping (`max_retries: 5`, the 1 s debounce, `zAva-*` stores) and
//! renewing group avatars, whose URLs come with each `getmg-v2`.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::GetMiniProfiles;
use zalor_model::{ClientEvent, Profile, UserId};

use super::Live;

/// `renew_days_before_expire`.
pub const RENEW_DAYS_BEFORE_EXPIRE: u64 = 3;
/// `batch_size`.
pub const BATCH_SIZE: usize = 100;

/// The expiry (seconds since the epoch) in the `time` query parameter of `url`.
pub fn expiry(url: &str) -> Option<u64> {
    let url = url::Url::parse(url).ok()?;
    let (_, time) = url.query_pairs().find(|(k, _)| k == "time")?;
    time.parse::<u64>().ok().filter(|&t| t > 0)
}

/// Whether `url` expires within [`RENEW_DAYS_BEFORE_EXPIRE`] days of `now` (or already did).
pub fn due(url: &str, now_secs: u64) -> bool {
    expiry(url).is_some_and(|t| t <= now_secs + RENEW_DAYS_BEFORE_EXPIRE * 86_400)
}

fn uid_of(item: &Value) -> Option<String> {
    match item.get("userId")? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The users of a cached `getfriends` answer (an array) whose avatar is [`due`], with the name
/// to show them under.
pub fn due_friends(friends: &Value, now_secs: u64) -> Vec<(String, String)> {
    friends
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f.get("avatar")
                .and_then(Value::as_str)
                .is_some_and(|a| due(a, now_secs))
        })
        .filter_map(|f| {
            let name = ["displayName", "zaloName"]
                .iter()
                .find_map(|k| f.get(k).and_then(Value::as_str).filter(|n| !n.is_empty()));
            Some((uid_of(f)?, name.unwrap_or_default().to_owned()))
        })
        .collect()
}

/// Puts the renewed avatars into the cached friend list; returns how many changed.
pub fn apply(friends: &mut Value, renewed: &HashMap<String, String>) -> usize {
    let mut n = 0;
    for f in friends.as_array_mut().into_iter().flatten() {
        let Some(new) = uid_of(f).and_then(|u| renewed.get(&u)) else {
            continue;
        };
        if f.get("avatar").and_then(Value::as_str) != Some(new.as_str()) {
            f["avatar"] = Value::String(new.clone());
            n += 1;
        }
    }
    n
}

/// Renews the cached friends' expiring avatars (after the chat list loaded).
pub fn spawn<T: Transport + 'static>(live: &Arc<Live<T>>) {
    tokio::spawn(renew_friends(Arc::clone(live)));
}

async fn renew_friends<T: Transport + 'static>(live: Arc<Live<T>>) {
    let now_secs = u64::try_from(super::map::now().millis() / 1000).unwrap_or(0);
    let due_users = {
        let cache = live.list_cache();
        cache
            .friends
            .as_ref()
            .map(|f| due_friends(f, now_secs))
            .unwrap_or_default()
    };
    if due_users.is_empty() {
        return;
    }
    log::info!("renewing {} expiring avatar link(s)", due_users.len());
    let names: HashMap<&str, &str> = due_users
        .iter()
        .map(|(u, n)| (u.as_str(), n.as_str()))
        .collect();
    let mut renewed: HashMap<String, String> = HashMap::new();
    for batch in due_users.chunks(BATCH_SIZE) {
        let ids = batch.iter().map(|(u, _)| u.clone()).collect();
        match live
            .api
            .call_api(&GetMiniProfiles::new(ids), &live.codec)
            .await
        {
            Ok(found) => {
                for (uid, mini) in found {
                    if !mini.avatar.is_empty() && !due(&mini.avatar, now_secs) {
                        renewed.insert(uid, mini.avatar);
                    }
                }
            }
            Err(e) => log::warn!("cannot renew avatar links: {e}"),
        }
    }
    if renewed.is_empty() {
        return;
    }
    let changed = {
        let mut cache = live.list_cache();
        cache
            .friends
            .as_mut()
            .map_or(0, |friends| apply(friends, &renewed))
    };
    if changed > 0 {
        live.save_list_cache();
    }
    let profiles: Vec<Profile> = renewed
        .into_iter()
        .map(|(uid, avatar)| Profile {
            display_name: names
                .get(uid.as_str())
                .copied()
                .unwrap_or_default()
                .to_owned(),
            user_id: UserId::new(uid),
            avatar_url: Some(avatar),
        })
        .filter(|p| !p.display_name.is_empty())
        .collect();
    if !profiles.is_empty() {
        live.emit(ClientEvent::ProfilesLoaded(profiles));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DAY: u64 = 86_400;

    #[test]
    fn the_expiry_is_the_time_parameter() {
        assert_eq!(
            expiry("https://s120-ava-talk.zdn.vn/a/b.jpg?key=k&time=1700000000"),
            Some(1_700_000_000)
        );
        assert_eq!(expiry("https://s120-ava-talk.zdn.vn/a/b.jpg"), None);
        assert_eq!(expiry("https://h/a?time=0"), None);
        assert_eq!(expiry("https://h/a?time=soon"), None);
        assert_eq!(expiry("not a url"), None);
    }

    #[test]
    fn urls_are_due_three_days_before_expiry() {
        let u = "https://h/a.jpg?time=1000000";
        assert!(!due(u, 1_000_000 - 3 * DAY - 1));
        assert!(due(u, 1_000_000 - 3 * DAY));
        assert!(due(u, 1_000_001), "already expired");
        assert!(!due("https://h/a.jpg", 1_000_001), "no expiry");
    }

    #[test]
    fn expiring_friends_are_found_and_patched() {
        let mut friends = json!([
            {"userId": "1", "displayName": "An", "avatar": "https://h/1.jpg?time=100"},
            {"userId": 2, "zaloName": "Bình", "avatar": "https://h/2.jpg?time=99999999999"},
            {"userId": "3", "displayName": "Cúc", "avatar": ""},
        ]);
        let now = 100 - 1;
        assert_eq!(
            due_friends(&friends, now),
            [("1".to_owned(), "An".to_owned())]
        );
        let renewed = HashMap::from([("1".to_owned(), "https://h/1.jpg?time=900000".to_owned())]);
        assert_eq!(apply(&mut friends, &renewed), 1);
        assert_eq!(friends[0]["avatar"], "https://h/1.jpg?time=900000");
        assert!(due_friends(&friends, now).is_empty());
        assert_eq!(apply(&mut friends, &renewed), 0, "nothing changed twice");
    }

    #[test]
    fn requests_hold_at_most_a_hundred_users() {
        let users: Vec<u32> = (0..250).collect();
        let sizes: Vec<usize> = users.chunks(BATCH_SIZE).map(<[u32]>::len).collect();
        assert_eq!(sizes, [100, 100, 50]);
    }
}
