//! Names and profiles of the chats in the list.

use crate::api::{
    GetMiniProfiles, GroupInfo, GroupInfoResp, MiniProfile, Profile, from_value_lenient,
};
use crate::codec::SessionCodec;
use crate::error::Result;
use crate::group_sync::group_infos;
use crate::http::{ApiClient, Transport};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Users per `getminiprofiles` request (PC `avatarLinkRenew.batch_size`).
const USERS_PER_CALL: usize = 100;

// ---- names -----------------------------------------------------------------------------------

/// User and group names seen so far, with the ids already looked up (found
/// or not) so each is asked for at most once.
#[derive(Clone, Default)]
pub struct Names {
    users: HashMap<String, String>,
    groups: HashMap<String, String>,
    asked_users: HashSet<String>,
    asked_groups: HashSet<String>,
    /// Users whose mini profile was asked for ([`Names::take_unprofiled`]).
    profiled: HashSet<String>,
    /// Official accounts (mini profile `type` >= 1).
    official: HashSet<String>,
    /// The verified ones among them ([`oa_verified`]).
    verified: HashSet<String>,
}

zalo_redact::redacted_debug!(
    struct Names {}
);

impl Names {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn user(&self, uid: &str) -> Option<&str> {
        self.users.get(uid).map(String::as_str)
    }

    pub fn group(&self, id: &str) -> Option<&str> {
        self.groups.get(id).map(String::as_str)
    }

    /// Whether `uid` is known to be an official account.
    pub fn is_official(&self, uid: &str) -> bool {
        self.official.contains(uid)
    }

    /// Whether `uid` is known to be a verified official account.
    pub fn is_verified(&self, uid: &str) -> bool {
        self.verified.contains(uid)
    }

    /// The ids among `users` whose mini profile (name and account type) was not asked for
    /// yet, marked as asked. Unlike [`Names::take_missing`] a known name does not count: the
    /// chat list needs the account type of every non-friend. Feed them to [`fetch_names`].
    pub fn take_unprofiled<'a>(&mut self, users: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut out = Vec::new();
        for id in users {
            if !id.is_empty() && id != "0" && self.profiled.insert(id.to_owned()) {
                self.asked_users.insert(id.to_owned());
                out.push(id.to_owned());
            }
        }
        out
    }

    /// Records a mini profile read earlier (the persisted list cache): the name, the account
    /// type, and that the user was already asked for, so the chat list does not ask again.
    pub fn seed_profiled(&mut self, uid: &str, name: &str, official: bool, verified: bool) {
        self.insert_user(uid, name);
        self.asked_users.insert(uid.to_owned());
        self.profiled.insert(uid.to_owned());
        if official {
            self.official.insert(uid.to_owned());
        }
        if verified {
            self.verified.insert(uid.to_owned());
        }
    }

    /// Records a name. Empty names are ignored. Returns whether it was new
    /// or changed.
    pub fn insert_user(&mut self, uid: &str, name: &str) -> bool {
        if uid.is_empty() || name.is_empty() || self.user(uid) == Some(name) {
            return false;
        }
        self.users.insert(uid.to_owned(), name.to_owned());
        true
    }

    pub fn insert_group(&mut self, id: &str, name: &str) -> bool {
        if id.is_empty() || name.is_empty() || self.group(id) == Some(name) {
            return false;
        }
        self.groups.insert(id.to_owned(), name.to_owned());
        true
    }

    pub fn learn_profiles(&mut self, profiles: &[Profile]) {
        for p in profiles {
            self.insert_user(p.user_id.as_str(), p.name());
        }
    }

    pub fn learn_groups(&mut self, groups: &BTreeMap<String, GroupInfo>) {
        for (id, g) in groups {
            self.insert_group(id, &g.name);
        }
    }

    /// The ids among `users` / `groups` with no name that were not asked
    /// for yet, marked as asked. Feed them to [`fetch_names`].
    pub fn take_missing<'a>(
        &mut self,
        users: impl IntoIterator<Item = &'a str>,
        groups: impl IntoIterator<Item = &'a str>,
    ) -> (Vec<String>, Vec<String>) {
        let mut u = Vec::new();
        for id in users {
            if !id.is_empty()
                && id != "0"
                && !self.users.contains_key(id)
                && self.asked_users.insert(id.to_owned())
            {
                u.push(id.to_owned());
            }
        }
        let mut g = Vec::new();
        for id in groups {
            if !id.is_empty()
                && !self.groups.contains_key(id)
                && self.asked_groups.insert(id.to_owned())
            {
                g.push(id.to_owned());
            }
        }
        (u, g)
    }

    /// Records the result of [`fetch_names`].
    pub fn insert_fetched(&mut self, fetched: &FetchedNames) {
        for (id, name) in &fetched.users {
            self.insert_user(id, name);
        }
        for (id, name) in &fetched.groups {
            self.insert_group(id, name);
        }
        self.profiled.extend(fetched.users.keys().cloned());
        self.official.extend(fetched.official.iter().cloned());
        self.verified.extend(fetched.verified.iter().cloned());
    }

    /// Forgets that lookups failed, so the ids are asked for again.
    pub fn retry_unknown(&mut self) {
        self.asked_users.clear();
        self.asked_groups.clear();
        self.profiled.clear();
    }
}

/// Names fetched by [`fetch_names`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct FetchedNames {
    pub users: HashMap<String, String>,
    pub groups: HashMap<String, String>,
    /// The users among those looked up that are official accounts (mini profile `type` >= 1,
    /// the PC client's `isOATypeAsync`).
    pub official: HashSet<String>,
    /// The verified official accounts among them ([`oa_verified`]).
    pub verified: HashSet<String>,
}

zalo_redact::redacted_debug!(
    struct FetchedNames {}
);

/// Whether an official account of profile `type` `kind` is verified: the third binary digit
/// from the left is 1 (the PC client's `isOAVerifiedByInfo`, docs/re/oa-templates.md §4).
pub fn oa_verified(kind: i64) -> bool {
    let bits = format!("{kind:b}");
    kind > 0 && bits.len() >= 3 && bits.as_bytes()[2] == b'1'
}

/// The name of a `getminiprofiles` entry: `displayName` if the server sent
/// one, else `zaloName`.
pub fn mini_profile_name(p: &MiniProfile) -> &str {
    p.extra
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&p.zalo_name)
}

/// Looks up user names (`getminiprofiles`) and group names (`getmg-v2`).
/// Ids the server does not know are left out.
pub async fn fetch_names<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    users: &[String],
    groups: &[String],
) -> Result<FetchedNames> {
    let mut out = FetchedNames::default();
    // A later request that fails must not lose the names already read.
    let mut read = false;
    let mut failed = None;
    for part in users.chunks(USERS_PER_CALL) {
        let profiles = match client
            .call_api(&GetMiniProfiles::new(part.to_vec()), codec)
            .await
        {
            Ok(profiles) => profiles,
            Err(e) => {
                failed = Some(e);
                break;
            }
        };
        read = true;
        for (uid, p) in &profiles {
            if p.kind >= 1 {
                out.official.insert(uid.clone());
                if oa_verified(p.kind) {
                    out.verified.insert(uid.clone());
                }
            }
            let name = mini_profile_name(p);
            if !name.is_empty() {
                out.users.insert(uid.clone(), name.to_owned());
            }
        }
    }
    if !groups.is_empty() {
        match group_infos(client, codec, groups)
            .await
            .and_then(|raw| Ok(from_value_lenient::<GroupInfoResp>(raw)?))
        {
            Ok(info) => {
                read = true;
                for (id, g) in &info.grid_info_map {
                    if !g.name.is_empty() {
                        out.groups.insert(id.clone(), g.name.clone());
                    }
                }
            }
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) if !read => Err(e),
        _ => Ok(out),
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::api::ApiCall as _;
    use crate::hosts::HostMap;
    use crate::http::ClientInfo;
    use crate::testing::ScriptedTransport;
    use serde_json::json;

    /// Source: PC `avatar_link_renew.batch_size` = 100 users to a `getminiprofiles` request
    /// (`compact-app-pc`).
    #[tokio::test]
    async fn many_names_are_asked_for_a_hundred_at_a_time() {
        let codec = SessionCodec::from_enk("AAECAwQFBgcICQoLDA0ODw==").unwrap();
        let hosts =
            HostMap::from_login(&json!({"zpw_service_map_v3": {"profile": ["https://p.test"]}}));
        let client = ApiClient::new(
            ScriptedTransport::new(),
            ClientInfo::new("imei", "box"),
            hosts,
        );
        let url = format!("https://p.test{}", GetMiniProfiles::PATH);
        for _ in 0..3 {
            let inner = json!({"error_code": 0, "data": {}}).to_string();
            let outer = json!({"error_code": 0, "data": codec.cipher().encrypt(&inner)});
            client.transport().push_ok(&url, 200, &outer.to_string());
        }
        let users: Vec<String> = (0..201).map(|i| i.to_string()).collect();
        fetch_names(&client, &codec, &users, &[]).await.unwrap();
        assert_eq!(client.transport().requests().len(), 3);
    }

    #[tokio::test]
    async fn a_later_failure_keeps_the_names_already_read() {
        let codec = SessionCodec::from_enk("AAECAwQFBgcICQoLDA0ODw==").unwrap();
        let hosts =
            HostMap::from_login(&json!({"zpw_service_map_v3": {"profile": ["https://p.test"]}}));
        let client = ApiClient::new(
            ScriptedTransport::new(),
            ClientInfo::new("imei", "box"),
            hosts,
        );
        let url = format!("https://p.test{}", GetMiniProfiles::PATH);
        let data = json!({"0": {"zaloName": "An"}});
        let inner = json!({"error_code": 0, "data": data}).to_string();
        let outer = json!({"error_code": 0, "data": codec.cipher().encrypt(&inner)});
        client.transport().push_ok(&url, 200, &outer.to_string());
        client.transport().push_ok(&url, 500, "");
        let users: Vec<String> = (0..201).map(|i| i.to_string()).collect();
        let names = fetch_names(&client, &codec, &users, &[]).await.unwrap();
        assert_eq!(names.users["0"], "An");
        assert_eq!(client.transport().requests().len(), 2);
        // Nothing read at all is still an error.
        client.transport().push_ok(&url, 500, "");
        assert!(fetch_names(&client, &codec, &users, &[]).await.is_err());
    }
}
