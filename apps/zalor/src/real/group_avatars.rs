//! Member avatars for groups without a picture: the official client draws such a group as a
//! composite of its first members (docs/ui-avatars.md §5), so the chat list needs their names
//! and pictures.
//!
//! `getmg-v2` has no members inline (`currentMems` is empty live); `memVerList` names them as
//! `"<uid>_<version>"`. The first few of each group without a picture are looked up in one batch
//! of `social/group/members` calls and handed to the model as [`ClientEvent::GroupTopMembers`].

use std::collections::BTreeMap;
use std::sync::Arc;

use zalo_client::Transport;
use zalo_client::api::{GetGroupMembers, GroupInfo};
use zalor_model::{ClientEvent, TopMember, UserId};

use super::{Live, map};
use zalo_realtime::ThreadKind;

/// Members the official composite shows, counter tile included.
const TILES: usize = 4;
/// `memVerList` entries per `social/group/members` call.
const PER_CALL: usize = 100;

/// Looks the members up in the background; the chat list does not wait for it.
pub(super) fn spawn<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    groups: &BTreeMap<String, GroupInfo>,
) {
    let wanted = wanted(groups, &live.uid);
    if wanted.is_empty() {
        return;
    }
    tokio::spawn(load(live.clone(), wanted));
}

/// Per group without a picture: the `memVerList` entries of the members to show. A group of
/// more than four shows three members and a counter, a smaller one all of them; the creator
/// comes first, and a big group's tiles skip the account itself (the official `topMember` rule).
pub(super) fn wanted(groups: &BTreeMap<String, GroupInfo>, me: &str) -> Vec<(String, Vec<String>)> {
    groups
        .iter()
        .filter(|(_, g)| g.avt.is_empty())
        .filter_map(|(id, g)| {
            let total = usize::try_from(g.total_member).unwrap_or(0);
            let tiles = if total > TILES { TILES - 1 } else { TILES };
            let mut entries: Vec<&String> = g
                .mem_ver_list
                .iter()
                .filter(|e| !uid_of(e).is_empty())
                .collect();
            if let Some(at) = entries
                .iter()
                .position(|e| uid_of(e) == g.creator_id.as_str())
            {
                let creator = entries.remove(at);
                entries.insert(0, creator);
            }
            let skip_me = total > TILES;
            let picked: Vec<String> = entries
                .into_iter()
                .filter(|e| !(skip_me && uid_of(e) == me && uid_of(e) != g.creator_id.as_str()))
                .take(tiles)
                .cloned()
                .collect();
            (!picked.is_empty()).then(|| (id.clone(), picked))
        })
        .collect()
}

fn uid_of(entry: &str) -> &str {
    entry.split('_').next().unwrap_or_default()
}

async fn load<T: Transport + 'static>(live: Arc<Live<T>>, wanted: Vec<(String, Vec<String>)>) {
    let mut entries: Vec<String> = wanted.iter().flat_map(|(_, e)| e.iter().cloned()).collect();
    entries.sort();
    entries.dedup();
    let mut profiles = BTreeMap::new();
    for chunk in entries.chunks(PER_CALL) {
        let call = GetGroupMembers {
            friend_pversion_map: chunk.to_vec(),
        };
        match live.api.call_api(&call, &live.codec).await {
            Ok(r) => profiles.extend(r.profiles),
            Err(e) => log::warn!("member avatars: {e}"),
        }
    }
    let groups = top_members(&wanted, |uid| {
        profiles.get(uid).map(|p| {
            let name = if p.display_name.is_empty() {
                &p.zalo_name
            } else {
                &p.display_name
            };
            (name.clone(), p.avatar.clone())
        })
    });
    log::info!("member avatars: {} group(s)", groups.len());
    if !groups.is_empty() {
        live.emit(ClientEvent::GroupTopMembers(
            groups
                .into_iter()
                .map(|(id, members)| (map::conv_id(ThreadKind::Group, &id), members))
                .collect(),
        ));
    }
}

/// The members of each group, with `lookup(uid)` = (name, avatar url) of the ones found. A
/// member that was not found still gets a tile (a placeholder), so the layout matches.
pub(super) fn top_members(
    wanted: &[(String, Vec<String>)],
    lookup: impl Fn(&str) -> Option<(String, String)>,
) -> Vec<(String, Vec<TopMember>)> {
    wanted
        .iter()
        .map(|(id, entries)| {
            let members = entries
                .iter()
                .map(|e| {
                    let uid = uid_of(e);
                    let (name, avatar) = lookup(uid).unwrap_or_default();
                    TopMember {
                        user_id: UserId::new(uid),
                        name,
                        avatar_url: Some(avatar).filter(|a| !a.is_empty()),
                    }
                })
                .collect();
            (id.clone(), members)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(avt: &str, total: i64, creator: &str, mems: &[&str]) -> GroupInfo {
        GroupInfo {
            avt: avt.into(),
            total_member: total,
            creator_id: serde_json::from_value(serde_json::json!(creator)).unwrap(),
            mem_ver_list: mems.iter().map(|m| format!("{m}_1")).collect(),
            ..GroupInfo::default()
        }
    }

    #[test]
    fn only_groups_without_a_picture_are_looked_up() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "1".to_owned(),
            group("https://x/y.jpg", 3, "a", &["a", "b", "c"]),
        );
        groups.insert("2".to_owned(), group("", 3, "a", &["a", "b", "c"]));
        groups.insert("3".to_owned(), group("", 0, "a", &[]));
        let w = wanted(&groups, "me");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].0, "2");
        assert_eq!(w[0].1, ["a_1", "b_1", "c_1"]);
    }

    #[test]
    fn the_creator_goes_first_and_big_groups_skip_the_account() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "1".to_owned(),
            group("", 9, "c", &["me", "a", "b", "c", "d"]),
        );
        groups.insert("2".to_owned(), group("", 3, "x", &["me", "a", "b"]));
        let w = wanted(&groups, "me");
        assert_eq!(w[0].1, ["c_1", "a_1", "b_1"]);
        // A small group keeps every member, the account included.
        assert_eq!(w[1].1, ["me_1", "a_1", "b_1"]);
    }

    #[test]
    fn four_tiles_for_a_group_of_four_and_three_for_a_larger_one() {
        let mems = ["a", "b", "c", "d", "e", "f"];
        let mut groups = BTreeMap::new();
        groups.insert("4".to_owned(), group("", 4, "z", &mems[..4]));
        groups.insert("6".to_owned(), group("", 6, "z", &mems));
        let w = wanted(&groups, "me");
        assert_eq!(w[0].1.len(), 4);
        assert_eq!(w[1].1.len(), 3);
    }

    #[test]
    fn found_members_carry_their_picture_and_missing_ones_a_placeholder() {
        let w = vec![("2".to_owned(), vec!["a_1".to_owned(), "b_1".to_owned()])];
        let out = top_members(&w, |uid| {
            (uid == "a").then(|| ("Ann".to_owned(), "https://x/a.jpg".to_owned()))
        });
        let members = &out[0].1;
        assert_eq!(members[0].name, "Ann");
        assert_eq!(members[0].avatar_url.as_deref(), Some("https://x/a.jpg"));
        assert_eq!(members[1].user_id, UserId::new("b"));
        assert!(members[1].name.is_empty() && members[1].avatar_url.is_none());
    }
}
