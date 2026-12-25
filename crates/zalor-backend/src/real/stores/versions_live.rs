//! The live side of the versioned caches ([`zalo_client::versions`]): what [`Live`] keeps of
//! labels, quick messages, mutes, nicknames and profile request stamps, and the delta profile
//! read of the contact details (`getprofiles/v2` with `phonebook_version` and
//! `friend_pversion_map`, PC `getFriendProfilev2`).

use std::sync::{MutexGuard, PoisonError};

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::chat_actions::Labels;
use zalo_client::api::composer::QuickMessageList;
use zalo_client::api::{
    AliasList, GetProfilesV2, IntOrStr, MuteList, Profile as ApiProfile, ProfilesV2Resp,
};
use zalo_client::versions::{FRESH_PROFILE_REFRESH_THROTTLE_MS, ServerVersions, VersionCache};

use super::map::now_ms;
use super::{Live, versions_store};

/// The stored versioned cache of the account and the server versions of this sign-in.
pub(in crate::real) async fn open(
    root: Option<std::path::PathBuf>,
    session: &zalo_client::Session,
) -> (VersionCache, ServerVersions) {
    let cache = match root {
        Some(root) => {
            let uid = session.uid.clone();
            tokio::task::spawn_blocking(move || versions_store::load(&root, &uid))
                .await
                .unwrap_or_else(|_| VersionCache::new())
        }
        None => VersionCache::new(),
    };
    let server =
        ServerVersions::from_login(session.extra_ver.as_ref(), session.created_at, now_ms());
    (cache, server)
}

impl<T: Transport + 'static> Live<T> {
    pub(in crate::real) fn versions(
        &self,
    ) -> crate::lock_order::Ranked<MutexGuard<'_, VersionCache>> {
        crate::lock_order::ranked(crate::lock_order::Rank::Versions, || {
            self.versions.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// Writes the versioned settings cache in the background.
    pub(in crate::real) fn save_versions(&self) {
        let Some(root) = self.sync_root.clone() else {
            return;
        };
        let (ticket, cache) = {
            let mut v = self.versions();
            v.prune(now_ms());
            (self.versions_writer.ticket(), v.clone())
        };
        let (uid, writer) = (self.uid.clone(), self.versions_writer.clone());
        drop(tokio::task::spawn_blocking(move || {
            writer.run(ticket, || versions_store::save(&root, &uid, &cache));
        }));
    }

    /// The stored labels when the server's `conv_label` version (login `extra_ver`) is not
    /// ahead of them: `convlabel/get` is then not called (the label manager's `getAll`).
    pub(in crate::real) fn labels_to_reuse(&self) -> Option<Labels> {
        let v = self.versions();
        let raw = v.labels_if_current(&self.server_versions)?;
        serde_json::from_value(raw.clone()).ok()
    }

    pub(in crate::real) fn keep_labels(&self, labels: &Labels) {
        self.versions().labels = serde_json::to_value(labels).ok();
        self.save_versions();
    }

    /// The last stored labels, for when the call failed.
    pub(in crate::real) fn stored_labels(&self) -> Option<Labels> {
        serde_json::from_value(self.versions().labels.clone()?).ok()
    }

    pub(in crate::real) fn keep_quick(&self, list: &QuickMessageList) {
        self.versions().quick = serde_json::to_value(list).ok();
        self.save_versions();
    }

    pub(in crate::real) fn stored_quick(&self) -> Option<QuickMessageList> {
        serde_json::from_value(self.versions().quick.clone()?).ok()
    }

    pub(in crate::real) fn keep_mutes(&self, list: &MuteList) {
        self.versions().mutes = Some(list.clone());
        self.save_versions();
    }

    pub(in crate::real) fn stored_mutes(&self) -> Option<MuteList> {
        self.versions().mutes.clone()
    }

    pub(in crate::real) fn keep_aliases(&self, list: &AliasList) {
        self.versions().aliases = Some(list.clone());
        self.save_versions();
    }

    pub(in crate::real) fn stored_aliases(&self) -> Option<AliasList> {
        self.versions().aliases.clone()
    }

    /// The profile of `uid` for the details view, by the PC client's delta rules.
    ///
    /// A friend in the stored list is sent as `"<uid>_<lastUpdateTime>"` with the stored
    /// `phonebook_version`; when the server answers `unchanged_profiles` the stored profile
    /// is used. A stored profile requested less than [`FRESH_PROFILE_REFRESH_THROTTLE_MS`] ago
    /// is not requested at all. Anyone else is asked for in full (`<uid>_0`).
    pub(in crate::real) async fn profile_for_details(
        &self,
        uid: &str,
    ) -> zalo_client::Result<Option<ApiProfile>> {
        let now = now_ms();
        let (stored, phonebook_version) = {
            let cache = self.list_cache();
            let stored = cache
                .friends
                .as_ref()
                .and_then(Value::as_array)
                .and_then(|list| {
                    list.iter()
                        .find(|f| friend_uid(f).as_deref() == Some(uid))
                        .cloned()
                })
                .and_then(|v| serde_json::from_value::<ApiProfile>(v).ok());
            (stored, cache.phonebook_version)
        };
        if let Some(p) = &stored
            && !self
                .versions()
                .profile_due(uid, now, FRESH_PROFILE_REFRESH_THROTTLE_MS)
        {
            return Ok(Some(p.clone()));
        }
        let call = delta_call(uid, stored.as_ref(), phonebook_version);
        let resp = self.api.call_api(&call, &self.codec).await?;
        self.versions().note_profile_requested(uid, now);
        if resp.phonebook_version != 0 {
            self.list_cache().phonebook_version = resp.phonebook_version;
            self.save_list_cache();
        }
        self.save_versions();
        Ok(pick_profile(uid, &resp, stored))
    }
}

fn friend_uid(f: &Value) -> Option<String> {
    match f.get("userId")? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `getprofiles/v2` for one uid: its stored `lastUpdateTime` as the version when it is a
/// friend we hold, else `0` (always send).
fn delta_call(uid: &str, stored: Option<&ApiProfile>, phonebook_version: i64) -> GetProfilesV2 {
    let mut call = GetProfilesV2::for_uids(&[uid]);
    if let Some(p) = stored {
        let at = match &p.last_update_time {
            IntOrStr::Int(n) => u64::try_from(*n).unwrap_or(0),
            IntOrStr::Str(s) => s.trim().parse().unwrap_or(0),
        };
        if at != 0 {
            call.friend_pversion_map = vec![format!("{uid}_{at}")];
            call.phonebook_version = phonebook_version;
        }
    }
    call
}

/// The answer's changed profile, else (unchanged) the stored one.
fn pick_profile(
    uid: &str,
    resp: &ProfilesV2Resp,
    stored: Option<ApiProfile>,
) -> Option<ApiProfile> {
    resp.changed_profiles
        .get(uid)
        .cloned()
        .or(resp.unchanged_profiles.get(uid).and(stored))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn profile(update: IntOrStr) -> ApiProfile {
        ApiProfile {
            last_update_time: update,
            ..ApiProfile::default()
        }
    }

    #[test]
    fn a_stored_friend_is_sent_with_its_version() {
        let call = delta_call("7", Some(&profile(IntOrStr::Int(1234))), 9);
        assert_eq!(call.friend_pversion_map, ["7_1234"]);
        assert_eq!(call.phonebook_version, 9);
        let call = delta_call("7", Some(&profile(IntOrStr::Str("55".into()))), 9);
        assert_eq!(call.friend_pversion_map, ["7_55"]);
    }

    #[test]
    fn a_stranger_or_an_unversioned_friend_is_sent_in_full() {
        for stored in [None, Some(profile(IntOrStr::Int(0)))] {
            let call = delta_call("7", stored.as_ref(), 9);
            assert_eq!(call.friend_pversion_map, ["7_0"]);
            assert_eq!(call.phonebook_version, 0);
        }
    }

    #[test]
    fn unchanged_uses_the_stored_profile_and_changed_the_new_one() {
        let stored = ApiProfile {
            display_name: "cũ".into(),
            ..ApiProfile::default()
        };
        let unchanged: ProfilesV2Resp =
            serde_json::from_value(json!({"unchanged_profiles": {"7": {}}})).unwrap();
        assert_eq!(
            pick_profile("7", &unchanged, Some(stored.clone()))
                .unwrap()
                .display_name,
            "cũ"
        );
        assert!(pick_profile("7", &unchanged, None).is_none());
        let changed: ProfilesV2Resp = serde_json::from_value(
            json!({"changed_profiles": {"7": {"displayName": "mới"}}, "unchanged_profiles": {}}),
        )
        .unwrap();
        assert_eq!(
            pick_profile("7", &changed, Some(stored))
                .unwrap()
                .display_name,
            "mới"
        );
        assert!(pick_profile("8", &changed, None).is_none());
    }
}
