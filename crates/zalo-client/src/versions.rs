//! Versioned friend, profile and settings data: the rules the official PC client applies so it
//! does not ask the server for what it already has (`docs/re/cache-system.md`, 3.4 and 3.5).
//!
//! Three sources of "is it stale?":
//!
//! - the **server versions** of the login answer, `getLoginInfo` `extra_ver.{phonebook, alias,
//!   friend, block_friend, conv_label}` (CA `Ki`-style handler that copies them into the remote
//!   config object `d.default.*`). A list is fetched when the server version is unknown or
//!   newer than the stored one, or when nothing is stored (`_startFlowFetchPhonebook`,
//!   `_startFlowFetchAlias`, `_listenDataServerInfo` of the blocked-friend worker, the label
//!   manager's `getAll`): see [`needs_fetch`];
//! - **timers**: the 24-hour friend verification ([`VERIFY_FRIENDS_INTERVAL_MS`],
//!   `time_interval_verify_fr_list`) and the profile throttles
//!   ([`TIMEOUT_NEED_REQUEST_PROFILE_FR_MS`], [`FRESH_PROFILE_REFRESH_THROTTLE_MS`]);
//! - **per-item versions**: `getprofiles/v2` and `friend/verify` take one
//!   `"<userId>_<lastUpdateTime>"` per friend ([`friend_pversion_map`]).
//!
//! Where the PC client keeps these in `Index.db` tables (`label`, `quick_message`, `alias`,
//! `friend`, ...) and `localStorage` (`<uid>_lbl_ver`, `<uid>_z_phonebook_version`, ...), zalor
//! keeps one small JSON file per account ([`VersionCache`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{AliasList, MuteList, VerifyFriendsResp};

/// Bumped when the stored shape changes incompatibly; a cache of another version is ignored.
pub const VERSION_CACHE_VERSION: u32 = 1;

/// `TIMEOUT_NEED_REQUEST_PROFILE_FR` (`18e4`, 3 min): a profile requested more recently than
/// this is not requested again when a search result opens.
pub const TIMEOUT_NEED_REQUEST_PROFILE_FR_MS: u64 = 180_000;
/// `fresh_profile_refresh_throttle_ms` (`6e4`, 60 s): "fresh profile" refreshes are throttled.
pub const FRESH_PROFILE_REFRESH_THROTTLE_MS: u64 = 60_000;
/// `time_interval_verify_fr_list` (`864e5`, 24 h): the friend list is verified this often.
pub const VERIFY_FRIENDS_INTERVAL_MS: u64 = 86_400_000;
/// `getprofiles/v2` is chunked at 500 friends (`_getProfileFriends` batches at `length>=500`).
pub const PROFILE_CHUNK: usize = 500;
/// How long the `extra_ver` of a stored session is believed. The PC client reads it from a
/// `getLoginInfo` made at every start; zalor only has the one from the QR login, which is
/// stale as soon as the server's lists change. Past this age the versions count as unknown, so
/// every list is fetched as before. See [`ServerVersions::from_login`].
pub const EXTRA_VER_TRUST_MS: u64 = 600_000;

/// Profile throttle entries older than this are dropped when the cache is saved.
const THROTTLE_KEEP_MS: u64 = 86_400_000;

/// The server's current list versions (`getLoginInfo` `extra_ver`); `None` is unknown (the PC
/// client's `-1`, or a missing key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerVersions {
    pub phonebook: Option<i64>,
    pub alias: Option<i64>,
    pub friend: Option<i64>,
    pub block_friend: Option<i64>,
    pub conv_label: Option<i64>,
}

fn version(v: &Value, key: &str) -> Option<i64> {
    let n = match v.get(key)? {
        Value::Number(n) => n.as_i64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    // `-1` is the PC client's "unknown" (`-1 == l.default.phonebook`).
    (n >= 0).then_some(n)
}

impl ServerVersions {
    /// Reads the `extra_ver` object of a `getLoginInfo` answer.
    pub fn parse(extra_ver: &Value) -> Self {
        Self {
            phonebook: version(extra_ver, "phonebook"),
            alias: version(extra_ver, "alias"),
            friend: version(extra_ver, "friend"),
            block_friend: version(extra_ver, "block_friend"),
            conv_label: version(extra_ver, "conv_label"),
        }
    }

    /// The versions of the stored login, or all-unknown when the login is older than
    /// [`EXTRA_VER_TRUST_MS`] (or kept none). Hook: a `getLoginInfo` refresh at start-up would
    /// make these current for a restored session; its request for a restored (non-QR) session
    /// is not verified, so it is not made.
    pub fn from_login(extra_ver: Option<&Value>, login_ms: u64, now_ms: u64) -> Self {
        match extra_ver {
            Some(v) if now_ms.abs_diff(login_ms) < EXTRA_VER_TRUST_MS => Self::parse(v),
            _ => Self::default(),
        }
    }
}

/// The PC client's rule for a list with a server version: fetch when the server version is
/// unknown, nothing is stored (`stored_version == 0` or `!have_data`), or the server is ahead.
/// A server version *behind* the stored one is an error in the server's config, not a reason
/// to fetch (the PC client logs "ver config < ver local" and keeps its data).
pub fn needs_fetch(server: Option<i64>, stored_version: i64, have_data: bool) -> bool {
    let Some(server) = server else {
        return true;
    };
    stored_version == 0 || !have_data || server > stored_version
}

/// One `"<userId>_<lastUpdateTime>"` per friend of a `getfriends` answer, as
/// `VerifyFriendsManager._callApi` builds them: friends only (`isFr`), with a valid id and a
/// `lastUpdateTime`, never the "send to me" account.
pub fn friend_pversion_map(friends: &Value, send2me_id: Option<&str>) -> Vec<String> {
    let Some(list) = friends.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|f| {
            let uid = match f.get("userId")? {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            if uid.is_empty() || Some(uid.as_str()) == send2me_id {
                return None;
            }
            if f.get("isFr").and_then(Value::as_i64) != Some(1) {
                return None;
            }
            let at = match f.get("lastUpdateTime")? {
                Value::String(s) => s.parse::<u64>().ok()?,
                Value::Number(n) => n.as_u64()?,
                _ => return None,
            };
            (at != 0).then(|| format!("{uid}_{at}"))
        })
        .collect()
}

fn uid_of(v: &Value) -> Option<String> {
    match v.get("userId")? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Applies a `friend/verify` answer to a stored `getfriends` list: changed friends replace
/// (or join) their entries, `nonefriends` leave it. Returns the new list; a stored list that is
/// not an array is returned as is.
pub fn merge_verified_friends(stored: &Value, resp: &VerifyFriendsResp) -> Value {
    let Some(list) = stored.as_array() else {
        return stored.clone();
    };
    let mut out: Vec<Value> = list
        .iter()
        .filter(|f| uid_of(f).is_none_or(|u| !resp.nonefriends.contains_key(&u)))
        .cloned()
        .collect();
    for (uid, profile) in &resp.friends {
        let Ok(mut new) = serde_json::to_value(profile) else {
            continue;
        };
        if new.get("userId").is_none_or(|u| u.as_str() == Some("")) {
            new["userId"] = Value::String(uid.clone());
        }
        match out.iter_mut().find(|f| uid_of(f).as_deref() == Some(uid)) {
            Some(slot) => *slot = new,
            None => out.push(new),
        }
    }
    Value::Array(out)
}

/// The persisted versioned data: the PC client's `label`, `quick_message`, `alias` tables and
/// the profile request stamps (`_lastRequestTime` of `friend`), per account.
///
/// Every answer is stored with the version it came with, so the next start can skip the call
/// when [`needs_fetch`] says the server has nothing newer, and can show the stored copy when
/// the call fails (offline start).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionCache {
    pub version: u32,
    /// `convlabel/get`: `{labelData, version, lastUpdateTime}` (localStorage `<uid>_lbl_ver`
    /// and the `label` table).
    /// Kept raw: the label types are behind the `unverified-api` feature.
    pub labels: Option<Value>,
    /// `quickmessage/list` (the `quick_message` table, `<uid>__QM__lastUpdate`).
    pub quick: Option<Value>,
    /// `getmute`: no server version exists for it; kept for an offline start only.
    pub mutes: Option<MuteList>,
    /// `alias/list/v2` (the `alias` table, `version_alias`).
    pub aliases: Option<AliasList>,
    /// When each profile was last requested (ms): `_lastRequestTime`.
    pub profile_requested_ms: BTreeMap<String, u64>,
}

zalo_redact::redacted_debug!(struct VersionCache { version });

impl VersionCache {
    pub fn new() -> Self {
        Self {
            version: VERSION_CACHE_VERSION,
            ..Self::default()
        }
    }

    /// `self`, or an empty cache when it is of another version.
    #[must_use]
    pub fn compatible(self) -> Self {
        if self.version == VERSION_CACHE_VERSION {
            self
        } else {
            Self::new()
        }
    }

    /// The stored labels when the server has nothing newer
    /// (`conv_label` of `extra_ver` against the stored label version; the label manager also
    /// requires a non-zero `lastUpdateTime`). `None`: fetch `convlabel/get`.
    pub fn labels_if_current(&self, server: &ServerVersions) -> Option<&Value> {
        let l = self.labels.as_ref()?;
        let at = |key: &str| match l.get(key)? {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        let have = at("lastUpdateTime").is_some_and(|t| t != 0);
        (have && !needs_fetch(server.conv_label, at("version").unwrap_or(0), true)).then_some(l)
    }

    /// Whether the profile of `uid` may be requested now: not requested within `throttle_ms`
    /// ([`TIMEOUT_NEED_REQUEST_PROFILE_FR_MS`] for a search result,
    /// [`FRESH_PROFILE_REFRESH_THROTTLE_MS`] for a fresh-profile refresh). A clock set back
    /// does not block it forever (`Math.abs` in the PC client).
    pub fn profile_due(&self, uid: &str, now_ms: u64, throttle_ms: u64) -> bool {
        self.profile_requested_ms
            .get(uid)
            .is_none_or(|&at| at == 0 || now_ms.abs_diff(at) >= throttle_ms)
    }

    pub fn note_profile_requested(&mut self, uid: &str, now_ms: u64) {
        self.profile_requested_ms.insert(uid.to_owned(), now_ms);
    }

    /// Drops request stamps that no throttle can still care about.
    pub fn prune(&mut self, now_ms: u64) {
        self.profile_requested_ms
            .retain(|_, at| now_ms.abs_diff(*at) < THROTTLE_KEEP_MS);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn extra_ver_parse_and_trust() {
        let v = ServerVersions::parse(
            &json!({"phonebook": -1, "alias": "7", "friend": 3, "conv_label": 12, "junk": 1}),
        );
        assert_eq!(v.phonebook, None, "-1 is unknown");
        assert_eq!(v.alias, Some(7), "numeric strings are numbers");
        assert_eq!(v.friend, Some(3));
        assert_eq!(v.block_friend, None);
        assert_eq!(v.conv_label, Some(12));
        let extra = json!({"conv_label": 12});
        assert_eq!(
            ServerVersions::from_login(Some(&extra), 1_000, 1_000 + 5).conv_label,
            Some(12)
        );
        assert_eq!(
            ServerVersions::from_login(Some(&extra), 1_000, 1_000 + EXTRA_VER_TRUST_MS).conv_label,
            None,
            "an old login's versions are not believed"
        );
        assert_eq!(
            ServerVersions::from_login(None, 1_000, 1_000),
            ServerVersions::default()
        );
    }

    #[test]
    fn fetch_rule_is_the_pc_clients() {
        assert!(needs_fetch(None, 5, true), "unknown server version");
        assert!(needs_fetch(Some(5), 0, true), "nothing stored (version 0)");
        assert!(needs_fetch(Some(5), 5, false), "no data");
        assert!(needs_fetch(Some(6), 5, true), "server ahead");
        assert!(!needs_fetch(Some(5), 5, true), "unchanged");
        assert!(!needs_fetch(Some(4), 5, true), "server behind: keep local");
    }

    fn labels(version: i64, at: i64) -> Value {
        json!({"labelData": "[]", "version": version, "lastUpdateTime": at})
    }

    #[test]
    fn labels_are_reused_only_while_the_server_version_is_not_ahead() {
        let mut c = VersionCache::new();
        let at = |v| ServerVersions {
            conv_label: v,
            ..ServerVersions::default()
        };
        assert!(
            c.labels_if_current(&at(Some(3))).is_none(),
            "nothing stored"
        );
        c.labels = Some(labels(3, 1_700_000_000_000));
        assert!(c.labels_if_current(&at(Some(3))).is_some());
        assert!(c.labels_if_current(&at(Some(4))).is_none());
        assert!(c.labels_if_current(&at(None)).is_none());
        c.labels = Some(labels(3, 0));
        assert!(
            c.labels_if_current(&at(Some(3))).is_none(),
            "no lastUpdateTime: not trusted"
        );
    }

    #[test]
    fn profile_throttles() {
        let mut c = VersionCache::new();
        assert!(c.profile_due("1", 1_000_000, TIMEOUT_NEED_REQUEST_PROFILE_FR_MS));
        c.note_profile_requested("1", 1_000_000);
        let t = TIMEOUT_NEED_REQUEST_PROFILE_FR_MS;
        let f = FRESH_PROFILE_REFRESH_THROTTLE_MS;
        assert!(!c.profile_due("1", 1_000_000 + t - 1, t));
        assert!(c.profile_due("1", 1_000_000 + t, t));
        assert!(!c.profile_due("1", 1_000_000 + f - 1, f));
        assert!(c.profile_due("1", 1_000_000 + f, f));
        assert!(!c.profile_due("1", 1_000_000 - 10, f), "a clock set back");
        assert!(c.profile_due("2", 1_000_000, t), "other uid");
        c.prune(1_000_000 + THROTTLE_KEEP_MS + 1);
        assert!(c.profile_requested_ms.is_empty());
    }

    #[test]
    fn pversion_map_lists_friends_with_an_update_time() {
        let friends = json!([
            {"userId": "1", "isFr": 1, "lastUpdateTime": 100},
            {"userId": "2", "isFr": 1, "lastUpdateTime": "200"},
            {"userId": "3", "isFr": 0, "lastUpdateTime": 5},
            {"userId": "4", "isFr": 1},
            {"userId": "cloud", "isFr": 1, "lastUpdateTime": 9},
        ]);
        assert_eq!(
            friend_pversion_map(&friends, Some("cloud")),
            ["1_100", "2_200"]
        );
        assert!(friend_pversion_map(&json!(null), None).is_empty());
    }

    #[test]
    fn verified_friends_replace_add_and_remove() {
        let stored = json!([
            {"userId": "1", "displayName": "old", "lastUpdateTime": 1},
            {"userId": "2", "displayName": "gone"},
            {"userId": "3", "displayName": "same"},
        ]);
        let resp: VerifyFriendsResp = serde_json::from_value(json!({
            "friends": {
                "1": {"userId": "1", "displayName": "new", "lastUpdateTime": 2},
                "9": {"userId": "9", "displayName": "added"},
            },
            "nonefriends": {"2": {"userId": "2"}},
            "phonebook_version": 5,
        }))
        .unwrap();
        let merged = merge_verified_friends(&stored, &resp);
        let names: Vec<_> = merged
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["displayName"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["new", "same", "added"]);
        assert_eq!(merge_verified_friends(&json!(null), &resp), json!(null));
    }

    #[test]
    fn cache_round_trips_with_its_data() {
        let mut c = VersionCache::new();
        c.labels = Some(labels(3, 7));
        c.mutes = Some(MuteList::default());
        c.note_profile_requested("1", 5);
        let text = serde_json::to_string(&c).unwrap();
        let back: VersionCache = serde_json::from_str(&text).unwrap();
        assert_eq!(back, c);
        let mut other = c;
        other.version = 99;
        assert_eq!(other.compatible(), VersionCache::new());
    }
}
