//! What the chat-list load may skip because it already has it: the rules the official PC client
//! applies to its local store, kept as plain data so the desktop app can persist them.
//!
//! Source (`docs/re/cache-system.md`): the PC client keeps groups, friends and profiles in its
//! `SQLite` store and asks the server only when
//! - the group list (`getlg/v4`) was last read more than [`GROUP_LIST_TTL_MS`] ago
//!   (`GroupWorker._isNeedFetchGroupList`, key `key_last_fetch_group`),
//! - a group's list version differs from the version its info was read at
//!   (`GroupWorker.handleDataGroupsVersion`: only changed groups go to `getmg-v2`),
//! - the friend list is older than [`FRIENDS_TTL_MS`] (`time_interval_fetch_fr_list`),
//! - a profile is older than [`PROFILE_TTL_MS`].
//!
//! Realtime events that change a group or the friend list invalidate the matching entry
//! ([`ListCache::invalidate_group`], [`ListCache::invalidate_friends`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{GroupInfo, GroupList};

/// Bumped when the stored shape changes incompatibly; a cache of another version is ignored.
pub const LIST_CACHE_VERSION: u32 = 1;

const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// Group list refresh interval at start-up: PC `GroupWorker._isNeedFetchGroupList` (`6048e5`).
pub const GROUP_LIST_TTL_MS: u64 = 7 * DAY_MS;
/// Friend list refresh interval: PC `time_interval_fetch_fr_list` default (`1296e5`).
pub const FRIENDS_TTL_MS: u64 = 36 * HOUR_MS;
/// Mini profile refresh interval. Deviation: the PC client has no single constant for it
/// (profiles refresh by `phonebook_version`, and by 3 minutes when a search result is opened);
/// this is its `time_interval_verify_fr_list` (`864e5`), the friend-list verify interval.
pub const PROFILE_TTL_MS: u64 = DAY_MS;

/// Group info read longer ago than this is refreshed silently when the group is opened: PC
/// `GroupWorker._checkSilentFetchInfo` (`864e5`).
pub const GROUP_SILENT_REFRESH_MS: u64 = DAY_MS;
/// Interval of the background group version check: PC `group_config.interval_fetch_group_version`
/// (`864e5`), `GroupWorker.startIntervalFetchGroupList`.
pub const GROUP_VERSION_CHECK_MS: u64 = DAY_MS;
/// Member profiles kept at most (a cap the PC client does not have; its store is unbounded).
const MEMBERS_CAP: usize = 20_000;

/// One group member's profile as `social/group/members` returned it, with the version it was read
/// at (the `<version>` of the group's `memVerList` entry `"<uid>_<version>"`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemberEntry {
    pub version: String,
    pub name: String,
    pub avatar: String,
}

zalo_redact::redacted_debug!(
    struct MemberEntry {}
);

/// Splits a `memVerList` entry `"<uid>_<version>"`.
pub fn split_member_entry(entry: &str) -> (&str, &str) {
    entry.split_once('_').unwrap_or((entry, ""))
}

/// One non-friend's mini profile (`getminiprofiles`), as the chat list uses it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MiniEntry {
    pub name: String,
    pub official: bool,
    pub verified: bool,
    /// When it was fetched (ms since the epoch).
    pub fetched_ms: u64,
}

zalo_redact::redacted_debug!(struct MiniEntry { official, verified, fetched_ms });

/// The persisted part of the chat-list load.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListCache {
    pub version: u32,
    /// The groups the account is in, from `getlg/v4`: group id to list version.
    pub group_ids: BTreeMap<String, String>,
    /// When `getlg/v4` was last read (ms since the epoch); 0 forces a read.
    pub groups_listed_ms: u64,
    /// `getmg-v2` entries.
    pub groups: BTreeMap<String, GroupInfo>,
    /// The list version each entry of [`Self::groups`] was fetched at.
    pub groups_at: BTreeMap<String, String>,
    /// The raw `getfriends` answer.
    pub friends: Option<Value>,
    /// When it was fetched; 0 forces a fetch.
    pub friends_fetched_ms: u64,
    pub minis: BTreeMap<String, MiniEntry>,
    /// `<uid>_z_phonebook_version`: the version the server last answered to
    /// `friend/verify` (sent back with the next one).
    pub phonebook_version: i64,
    /// When the friend list was last verified (`last_time_verify_fr_list`); 0: never.
    pub friends_verified_ms: u64,
    /// The last good `pinconvers/list`, `archivedchat/list` and `conv/getUnreadMark` answers
    /// (Index.db has them as tables), shown when the call fails. `hiddenconvers/get-all` is
    /// deliberately not kept: it carries the hidden-chat PIN hash.
    pub pinned: Option<Value>,
    pub archived: Option<Value>,
    pub unread_marks: Option<Value>,
    /// When each entry of [`Self::groups`] was read (the original's `lastUpdate`), ms.
    pub groups_updated_ms: BTreeMap<String, u64>,
    /// Member profiles by uid (`social/group/members`), each at the version it was read at.
    pub members: BTreeMap<String, MemberEntry>,
}

zalo_redact::redacted_debug!(struct ListCache { version, groups_listed_ms, friends_fetched_ms, friends_verified_ms });

fn within(now_ms: u64, then_ms: u64, ttl_ms: u64) -> bool {
    // `Math.abs` in the PC client: a clock set back does not make an entry immortal.
    then_ms != 0 && now_ms.abs_diff(then_ms) < ttl_ms
}

impl ListCache {
    pub fn new() -> Self {
        Self {
            version: LIST_CACHE_VERSION,
            ..Self::default()
        }
    }

    /// `self`, or an empty cache when it is of another version.
    #[must_use]
    pub fn compatible(self) -> Self {
        if self.version == LIST_CACHE_VERSION {
            self
        } else {
            Self::new()
        }
    }

    /// The group list can be taken from the cache.
    pub fn groups_fresh(&self, now_ms: u64) -> bool {
        !self.group_ids.is_empty() && within(now_ms, self.groups_listed_ms, GROUP_LIST_TTL_MS)
    }

    /// The cached friend list can be used.
    pub fn friends_fresh(&self, now_ms: u64) -> bool {
        self.friends.is_some() && within(now_ms, self.friends_fetched_ms, FRIENDS_TTL_MS)
    }

    /// Takes a new `getlg/v4` answer: the membership and versions replace the old ones, and
    /// entries of groups that are gone or changed (version differs) are dropped.
    pub fn apply_group_list(&mut self, list: &GroupList, now_ms: u64) {
        self.group_ids = list
            .grid_ver_map
            .iter()
            .map(|(id, v)| (id.clone(), v.as_str().to_owned()))
            .collect();
        self.groups_listed_ms = now_ms;
        let ids = &self.group_ids;
        self.groups.retain(|id, _| ids.contains_key(id));
        self.groups_at.retain(|id, _| ids.contains_key(id));
        self.groups_updated_ms.retain(|id, _| ids.contains_key(id));
    }

    /// The groups whose info must be fetched: no entry, or one read at another version
    /// (`handleDataGroupsVersion`: `getGroupVersion(id) !== gridVerMap[id]`).
    pub fn groups_to_fetch(&self) -> Vec<String> {
        self.group_ids
            .iter()
            .filter(|(id, v)| !self.groups.contains_key(*id) || self.groups_at.get(*id) != Some(*v))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Stores fetched group info (`getmg-v2`) read at the current list versions.
    pub fn store_groups(&mut self, fetched: BTreeMap<String, GroupInfo>, now_ms: u64) {
        for (id, info) in fetched {
            let Some(version) = self.group_ids.get(&id) else {
                continue;
            };
            self.groups_at.insert(id.clone(), version.clone());
            self.groups_updated_ms.insert(id.clone(), now_ms);
            self.groups.insert(id, info);
        }
    }

    /// Stores one group refetched on its own (`getmg-v2` with version 0 after a realtime event
    /// or a silent refresh). A group the list does not have yet (just joined) is added to it at
    /// the version the answer carries.
    pub fn store_refetched(&mut self, id: &str, info: GroupInfo, now_ms: u64) {
        let version = self
            .group_ids
            .entry(id.to_owned())
            .or_insert_with(|| info.version.as_str().to_owned())
            .clone();
        self.groups_at.insert(id.to_owned(), version);
        self.groups_updated_ms.insert(id.to_owned(), now_ms);
        self.groups.insert(id.to_owned(), info);
    }

    /// The server said the group is gone (`removedsGroup`, `GROUP_NO_EXIST`): forget it.
    pub fn remove_group(&mut self, id: &str) {
        self.group_ids.remove(id);
        self.groups.remove(id);
        self.groups_at.remove(id);
        self.groups_updated_ms.remove(id);
    }

    /// A realtime event changed `group` (members, name, settings): the info read earlier is
    /// stale. The entry stays usable until it is replaced, but no longer counts as read at the
    /// list's version, so [`Self::groups_to_fetch`] names it; the app refetches it at once
    /// (`GroupWorker._handleEventAGroup`).
    pub fn invalidate_group(&mut self, group: &str) {
        self.groups_at.remove(group);
    }

    /// `_checkSilentFetchInfo`: opening the group whose stored info was read more than a day
    /// ago asks for it again. Returns true once per due group: the time is taken as now, so a
    /// second open in the same moment does not ask twice.
    pub fn take_silent_refresh(&mut self, group: &str, now_ms: u64) -> bool {
        let Some(at) = self.groups_updated_ms.get_mut(group) else {
            return false;
        };
        if *at == 0
            || !self.groups.contains_key(group)
            || now_ms.saturating_sub(*at) <= GROUP_SILENT_REFRESH_MS
        {
            return false;
        }
        *at = now_ms;
        true
    }

    /// When the background version check is next due (ms since the epoch):
    /// `startIntervalFetchGroupList` after the last read of the list.
    pub fn next_group_check_ms(&self) -> u64 {
        self.groups_listed_ms.saturating_add(GROUP_VERSION_CHECK_MS)
    }

    /// The `memVerList` entries whose profile is not stored at that version; the others are
    /// served from [`Self::members`].
    pub fn members_to_fetch<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a String>,
    ) -> Vec<String> {
        let mut out: Vec<String> = entries
            .into_iter()
            .filter(|e| {
                let (uid, ver) = split_member_entry(e);
                !uid.is_empty()
                    && self
                        .members
                        .get(uid)
                        .is_none_or(|m| ver.is_empty() || m.version != ver)
            })
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Keeps the profiles `social/group/members` returned for `asked` entries, each at the
    /// version it was asked at.
    pub fn store_members(&mut self, asked: &[String], profiles: BTreeMap<String, MemberEntry>) {
        for (uid, mut entry) in profiles {
            if let Some(e) = asked.iter().find(|e| split_member_entry(e).0 == uid) {
                split_member_entry(e).1.clone_into(&mut entry.version);
            }
            self.members.insert(uid, entry);
        }
        if self.members.len() > MEMBERS_CAP {
            let drop: Vec<String> = self
                .members
                .keys()
                .take(self.members.len() - MEMBERS_CAP)
                .cloned()
                .collect();
            for k in drop {
                self.members.remove(&k);
            }
        }
    }

    /// A realtime friend event arrived: read the friend list again at the next load.
    pub fn invalidate_friends(&mut self) {
        self.friends_fetched_ms = 0;
        self.friends_verified_ms = 0;
    }

    /// The cached friend list is still inside its 36 hours but was last verified more than
    /// [`crate::versions::VERIFY_FRIENDS_INTERVAL_MS`] ago (`time_interval_verify_fr_list`):
    /// ask `friend/verify` for what changed instead of reading the whole list.
    pub fn friends_need_verify(&self, now_ms: u64) -> bool {
        let last = self.friends_verified_ms.max(self.friends_fetched_ms);
        self.friends.is_some()
            && self.friends_fetched_ms != 0
            && now_ms.abs_diff(last) >= crate::versions::VERIFY_FRIENDS_INTERVAL_MS
    }

    /// Whether `uid`'s mini profile is fresh enough not to ask again.
    pub fn mini(&self, uid: &str, now_ms: u64) -> Option<&MiniEntry> {
        self.minis
            .get(uid)
            .filter(|m| within(now_ms, m.fetched_ms, PROFILE_TTL_MS))
    }

    pub fn store_mini(&mut self, uid: &str, entry: MiniEntry) {
        self.minis.insert(uid.to_owned(), entry);
    }

    /// Drops expired mini profiles (they would never be used again).
    pub fn prune(&mut self, now_ms: u64) {
        self.minis
            .retain(|_, m| within(now_ms, m.fetched_ms, PROFILE_TTL_MS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::NumStr;

    fn list(entries: &[(&str, &str)]) -> GroupList {
        GroupList {
            grid_ver_map: entries
                .iter()
                .map(|(id, v)| ((*id).to_owned(), NumStr::from(*v)))
                .collect(),
            ..GroupList::default()
        }
    }

    fn info(name: &str) -> GroupInfo {
        GroupInfo {
            name: name.into(),
            ..GroupInfo::default()
        }
    }

    #[test]
    fn only_new_or_changed_groups_are_fetched() {
        let mut c = ListCache::new();
        c.apply_group_list(&list(&[("g1", "3"), ("g2", "1")]), 10);
        assert_eq!(c.groups_to_fetch(), ["g1", "g2"]);
        c.store_groups(
            [("g1".into(), info("A")), ("g2".into(), info("B"))].into(),
            10,
        );
        assert!(c.groups_to_fetch().is_empty());
        // g1 changed, g2 same, g3 new, and nothing else.
        c.apply_group_list(&list(&[("g1", "4"), ("g2", "1"), ("g3", "1")]), 20);
        assert_eq!(c.groups_to_fetch(), ["g1", "g3"]);
        // A group the account left disappears with its info.
        c.apply_group_list(&list(&[("g2", "1")]), 30);
        assert_eq!(c.groups.keys().collect::<Vec<_>>(), ["g2"]);
    }

    #[test]
    fn a_group_whose_fetch_failed_is_asked_again() {
        let mut c = ListCache::new();
        c.apply_group_list(&list(&[("g1", "3"), ("g2", "1")]), 10);
        c.store_groups([("g1".into(), info("A"))].into(), 10);
        assert_eq!(c.groups_to_fetch(), ["g2"]);
    }

    #[test]
    fn the_group_list_is_fresh_for_seven_days() {
        let mut c = ListCache::new();
        assert!(!c.groups_fresh(1), "nothing cached");
        c.apply_group_list(&list(&[("g1", "3")]), 1_000);
        assert!(c.groups_fresh(1_000 + GROUP_LIST_TTL_MS - 1));
        assert!(!c.groups_fresh(1_000 + GROUP_LIST_TTL_MS));
        // A clock set back a long way does not keep it fresh for ever.
        c.apply_group_list(&list(&[("g1", "3")]), 20 * DAY_MS);
        assert!(!c.groups_fresh(5 * DAY_MS - 1));
        assert!(c.groups_fresh(14 * DAY_MS));
    }

    #[test]
    fn a_group_event_forces_a_list_read_and_drops_the_entry() {
        let mut c = ListCache::new();
        c.apply_group_list(&list(&[("g1", "3"), ("g2", "1")]), 1_000);
        c.store_groups(
            [("g1".into(), info("A")), ("g2".into(), info("B"))].into(),
            1_000,
        );
        c.invalidate_group("g1");
        assert!(c.groups_fresh(1_001), "the list itself stays");
        assert_eq!(c.groups_to_fetch(), ["g1"]);
        c.store_refetched("g1", info("A2"), 2_000);
        assert!(c.groups_to_fetch().is_empty());
        assert_eq!(c.groups["g1"].name, "A2");
        // A group joined since the list was read is added at the version it reports.
        let joined = GroupInfo {
            version: "5".into(),
            ..info("N")
        };
        c.store_refetched("g7", joined, 2_000);
        assert_eq!(c.group_ids["g7"], "5");
        c.remove_group("g7");
        assert!(!c.group_ids.contains_key("g7") && !c.groups.contains_key("g7"));
    }

    #[test]
    fn silent_refresh_after_a_day_once() {
        let mut c = ListCache::new();
        c.apply_group_list(&list(&[("g1", "3")]), 1_000);
        assert!(
            !c.take_silent_refresh("g1", 1_000 + 2 * DAY_MS),
            "no stored info"
        );
        c.store_groups([("g1".into(), info("A"))].into(), 1_000);
        assert!(!c.take_silent_refresh("g1", 1_000 + GROUP_SILENT_REFRESH_MS));
        assert!(c.take_silent_refresh("g1", 1_001 + GROUP_SILENT_REFRESH_MS));
        assert!(
            !c.take_silent_refresh("g1", 1_002 + GROUP_SILENT_REFRESH_MS),
            "once"
        );
        assert_eq!(c.next_group_check_ms(), 1_000 + GROUP_VERSION_CHECK_MS);
    }

    #[test]
    fn members_are_fetched_only_when_their_version_changed() {
        let mut c = ListCache::new();
        let asked = vec!["a_1".to_owned(), "b_1".to_owned()];
        assert_eq!(c.members_to_fetch(&asked), asked);
        let entry = |n: &str| MemberEntry {
            name: n.into(),
            ..MemberEntry::default()
        };
        c.store_members(
            &asked,
            [("a".into(), entry("Ann")), ("b".into(), entry("Bo"))].into(),
        );
        assert_eq!(c.members["a"].version, "1");
        assert!(c.members_to_fetch(&asked).is_empty());
        let now = vec![
            "a_1".to_owned(),
            "b_2".to_owned(),
            "c_1".to_owned(),
            "a_1".to_owned(),
        ];
        assert_eq!(c.members_to_fetch(&now), ["b_2", "c_1"]);
    }

    #[test]
    fn friends_and_minis_expire() {
        let mut c = ListCache::new();
        c.friends = Some(serde_json::json!([]));
        c.friends_fetched_ms = 5;
        assert!(c.friends_fresh(5 + FRIENDS_TTL_MS - 1));
        assert!(!c.friends_fresh(5 + FRIENDS_TTL_MS));
        c.invalidate_friends();
        assert!(!c.friends_fresh(6));
        assert!(
            !c.friends_need_verify(6),
            "an invalidated list is refetched, not verified"
        );
        c.store_mini(
            "u1",
            MiniEntry {
                name: "Ba".into(),
                fetched_ms: 100,
                ..MiniEntry::default()
            },
        );
        assert!(c.mini("u1", 100 + PROFILE_TTL_MS - 1).is_some());
        assert!(c.mini("u1", 100 + PROFILE_TTL_MS).is_none());
        c.prune(100 + PROFILE_TTL_MS);
        assert!(c.minis.is_empty());
    }

    #[test]
    fn a_cache_of_another_version_is_dropped() {
        let mut c = ListCache::new();
        c.groups_listed_ms = 9;
        assert_eq!(c.clone().compatible().groups_listed_ms, 9);
        c.version = LIST_CACHE_VERSION + 1;
        assert_eq!(c.compatible().groups_listed_ms, 0);
    }
}
