//! Compositions of several calls that more than one front end needs: the
//! chat list (`zalor chats` and the desktop chat list), a name cache for
//! users and groups (`zalor tail`, the desktop app), and group history pages.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::{
    GetFriends, GetGroupInfo, GetGroupList, GetGroupRecent, GetLastMsgs, GetMiniProfiles,
    GroupInfo, GroupInfoResp, GroupList, GroupMsg, GroupRecent, JsonString, LastMsgs, MiniProfile,
    Profile, from_value_lenient,
};
use crate::codec::SessionCodec;
use crate::error::Result;
use crate::http::{ApiClient, Transport};

fn parse<T: DeserializeOwned>(v: Value) -> Result<T> {
    Ok(from_value_lenient(v)?)
}

/// Whether `uid` is the logged-in account (`"0"` on the wire, or its uid).
pub fn is_self(uid: &str, self_uid: &str) -> bool {
    uid == "0" || uid == self_uid
}

// ---- chat list -------------------------------------------------------------------------------

/// `getlg/v4` then `getmg-v2` for every group: the raw answers and the
/// parsed info map.
pub async fn fetch_groups<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
) -> Result<(Value, Value, BTreeMap<String, GroupInfo>)> {
    let list_raw = client.call_api_raw(&GetGroupList, codec).await?;
    let list: GroupList = parse(list_raw.clone())?;
    if list.grid_ver_map.is_empty() {
        return Ok((list_raw, Value::Null, BTreeMap::new()));
    }
    let info_raw = client
        .call_api_raw(&GetGroupInfo::all(list.grid_ver_map.keys()), codec)
        .await?;
    let info: GroupInfoResp = parse(info_raw.clone())?;
    Ok((list_raw, info_raw, info.grid_info_map))
}

/// Everything the chat list is made of: the raw answers (for `--json`) and
/// their parsed forms.
#[derive(Debug, Clone, Default)]
pub struct ChatList {
    pub group_list: Value,
    pub group_info: Value,
    pub last_msgs: Value,
    pub friend_list: Value,
    pub groups: BTreeMap<String, GroupInfo>,
    pub last: LastMsgs,
    pub friends: Vec<Profile>,
}

impl ChatList {
    /// The rows, newest first ([`merge_chats`]).
    pub fn rows(&self, self_uid: &str) -> Vec<ChatRow> {
        merge_chats(self_uid, &self.groups, &self.friends, &self.last)
    }
}

/// Groups (`getlg/v4` + `getmg-v2`), the last messages of recent threads
/// (`get-last-msgs`) and friends (`getfriends`).
pub async fn fetch_chat_list<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
) -> Result<ChatList> {
    let (group_list, group_info, groups) = fetch_groups(client, codec).await?;
    let last_msgs = client.call_api_raw(&GetLastMsgs::default(), codec).await?;
    let friend_list = client.call_api_raw(&GetFriends::default(), codec).await?;
    Ok(ChatList {
        last: parse(last_msgs.clone())?,
        friends: parse(friend_list.clone())?,
        group_list,
        group_info,
        last_msgs,
        friend_list,
        groups,
    })
}

/// One conversation of the chat list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRow {
    pub group: bool,
    pub id: String,
    pub name: String,
    /// Group avatar (`avt`) or the friend's avatar; empty when unknown.
    pub avatar: String,
    /// `totalMember` for groups.
    pub members: Option<i64>,
    pub ts: Option<u64>,
    pub msg_id: Option<u64>,
    /// Sender of the last message: `"me"`, the sender's name or uid.
    pub from: String,
    /// Sender uid of the last message (the account's own uid for "me").
    pub from_uid: String,
    pub preview: String,
    /// `None` when the server said nothing about this thread.
    pub unread: Option<i64>,
}

/// Merges groups, 1-1 threads and their last messages into rows, newest
/// first; threads without a message follow, by name.
///
/// Unread counts come from the last message's `paramsExt.countUnread`,
/// reset to 0 when a `clearUnreads` entry covers that message.
pub fn merge_chats(
    self_uid: &str,
    groups: &BTreeMap<String, GroupInfo>,
    friends: &[Profile],
    last: &LastMsgs,
) -> Vec<ChatRow> {
    let people: HashMap<&str, &Profile> = friends.iter().map(|p| (p.user_id.as_str(), p)).collect();
    let mut rows: HashMap<(bool, String), ChatRow> = groups
        .iter()
        .map(|(id, g)| {
            let name = if g.name.is_empty() { id } else { &g.name };
            let mut row = empty_row(true, id, name);
            row.avatar.clone_from(&g.avt);
            row.members = Some(g.total_member);
            ((true, id.clone()), row)
        })
        .collect();
    let mut apply = |group: bool, thread: &str, m: &GroupMsg| {
        let row = rows.entry((group, thread.to_owned())).or_insert_with(|| {
            let friend = people.get(thread);
            let mut row = empty_row(group, thread, friend.map_or(thread, |p| p.name()));
            if let Some(p) = friend {
                row.avatar.clone_from(&p.avatar);
            }
            row
        });
        let id = m.msg_id.as_u64();
        if row.msg_id.is_some() && id <= row.msg_id {
            return;
        }
        row.msg_id = id;
        row.ts = m.ts_ms();
        row.preview = m.preview();
        let mine = is_self(m.uid_from.as_str(), self_uid);
        row.from_uid = if mine {
            self_uid.to_owned()
        } else {
            m.uid_from.to_string()
        };
        row.from = if mine {
            "me".into()
        } else if m.d_name.is_empty() {
            m.uid_from.to_string()
        } else {
            m.d_name.clone()
        };
        row.unread = m.count_unread();
    };
    for m in &last.group_msgs {
        apply(true, m.id_to.as_str(), m);
    }
    for m in &last.msgs {
        let thread = if is_self(m.uid_from.as_str(), self_uid) {
            &m.id_to
        } else {
            &m.uid_from
        };
        apply(false, thread.as_str(), m);
    }
    for cu in &last.clear_unreads {
        let key = (cu.is_group != 0, cu.id_to.to_string());
        if let Some(row) = rows.get_mut(&key)
            && let (Some(read), Some(last)) = (cu.last_msg_id.as_u64(), row.msg_id)
            && read >= last
        {
            row.unread = Some(0);
        }
    }
    let mut rows: Vec<ChatRow> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        b.ts.cmp(&a.ts)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    rows
}

fn empty_row(group: bool, id: &str, name: &str) -> ChatRow {
    ChatRow {
        group,
        id: id.to_owned(),
        name: name.to_owned(),
        avatar: String::new(),
        members: None,
        ts: None,
        msg_id: None,
        from: String::new(),
        from_uid: String::new(),
        preview: String::new(),
        unread: None,
    }
}

// ---- group history ---------------------------------------------------------------------------

/// `getrecentv2`'s `data` (a JSON document inside a string) as a value.
pub fn unwrap_json_string(raw: Value) -> Value {
    match raw {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
        other => other,
    }
}

/// How many more pages [`fetch_group_history`] asks for after an empty page that says there is
/// more (the PC client's `cloud.retry_empty`).
pub const EMPTY_PAGE_RETRIES: u32 = 3;

/// The next cursor after an empty `getrecentv2` page, if the PC client would ask again: the page
/// is empty, says `hasMore`, was not filtered (`isFiltered` 1 means the server hides the history,
/// and the PC client stops there too) and moved the cursor (`lastMsgId`).
pub fn retry_cursor<'a>(page: &'a GroupRecent, cursor: Option<&str>) -> Option<&'a str> {
    let next = page.last_msg_id.as_str();
    (page.group_msgs.is_empty()
        && page.has_more != 0
        && page.is_filtered == 0
        && !next.is_empty()
        && next != "0"
        && cursor != Some(next))
    .then_some(next)
}

/// A page of group history: the newest `count` messages, or the `count`
/// before `before`. Messages come back oldest first.
///
/// An empty page that says there is more is followed by the page before its `lastMsgId`, up to
/// [`EMPTY_PAGE_RETRIES`] times, as the PC client does (`getMoreTopFromCloud`).
pub async fn fetch_group_history<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    group: &str,
    before: Option<&str>,
    count: u32,
) -> Result<GroupRecent> {
    let mut cursor = before.map(str::to_owned);
    let mut retries = 0;
    loop {
        let call = match &cursor {
            Some(id) => GetGroupRecent::before(group, id, count),
            None => GetGroupRecent::newest(group, count),
        };
        let raw = unwrap_json_string(client.call_api_raw(&call, codec).await?);
        let mut page = parse::<JsonString<GroupRecent>>(raw)?.into_inner();
        if retries < EMPTY_PAGE_RETRIES
            && let Some(next) = retry_cursor(&page, cursor.as_deref())
        {
            cursor = Some(next.to_owned());
            retries += 1;
            continue;
        }
        page.group_msgs
            .sort_by_key(|m| (m.msg_id.as_u64(), m.ts_ms()));
        return Ok(page);
    }
}

// ---- names -----------------------------------------------------------------------------------

/// User and group names seen so far, with the ids already looked up (found
/// or not) so each is asked for at most once.
#[derive(Debug, Clone, Default)]
pub struct Names {
    users: HashMap<String, String>,
    groups: HashMap<String, String>,
    asked_users: HashSet<String>,
    asked_groups: HashSet<String>,
}

/// Names fetched by [`fetch_names`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchedNames {
    pub users: HashMap<String, String>,
    pub groups: HashMap<String, String>,
}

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
    }

    /// Forgets that lookups failed, so the ids are asked for again.
    pub fn retry_unknown(&mut self) {
        self.asked_users.clear();
        self.asked_groups.clear();
    }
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
    if !users.is_empty() {
        let profiles = client
            .call_api(&GetMiniProfiles::new(users.to_vec()), codec)
            .await?;
        for (uid, p) in &profiles {
            let name = mini_profile_name(p);
            if !name.is_empty() {
                out.users.insert(uid.clone(), name.to_owned());
            }
        }
    }
    if !groups.is_empty() {
        let info = client.call_api(&GetGroupInfo::all(groups), codec).await?;
        for (id, g) in &info.grid_info_map {
            if !g.name.is_empty() {
                out.groups.insert(id.clone(), g.name.clone());
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ClearUnread, NumStr};
    use serde_json::json;

    fn msg(from: &str, to: &str, id: u64, text: &str, unread: i64) -> GroupMsg {
        from_value_lenient(json!({
            "msgId": id.to_string(), "uidFrom": from, "idTo": to, "dName": "Peer",
            "ts": (1_700_000_000_000 + id).to_string(), "content": text,
            "msgType": "webchat", "paramsExt": {"countUnread": unread}
        }))
        .unwrap()
    }

    #[test]
    fn chats_merge_sort_and_unread() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "g1".to_owned(),
            GroupInfo {
                name: "Alpha".into(),
                total_member: 4,
                ..GroupInfo::default()
            },
        );
        groups.insert(
            "g2".to_owned(),
            GroupInfo {
                name: "Beta".into(),
                ..GroupInfo::default()
            },
        );
        groups.insert("g3".to_owned(), GroupInfo::default());
        let friend: Profile =
            from_value_lenient(json!({"userId": "u9", "displayName": "Nine"})).unwrap();
        let last = LastMsgs {
            group_msgs: vec![
                msg("u9", "g1", 10, "old", 1),
                msg("u9", "g1", 12, "new", 3),
                msg("0", "g2", 11, "mine", 0),
            ],
            msgs: vec![msg("u9", "me", 20, "hey", 2), msg("0", "u7", 5, "yo", 0)],
            clear_unreads: vec![ClearUnread {
                id_to: NumStr::from("u9"),
                last_msg_id: NumStr::from(20_u64),
                ..ClearUnread::default()
            }],
            ..LastMsgs::default()
        };
        let rows = merge_chats("me", &groups, &[friend], &last);
        let order: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(order, ["u9", "g1", "g2", "u7", "g3"]);
        assert_eq!(rows[0].name, "Nine");
        assert_eq!(rows[0].unread, Some(0), "cleared by clearUnreads");
        assert_eq!(rows[1].preview, "new");
        assert_eq!(rows[1].unread, Some(3));
        assert_eq!(rows[1].from, "Peer");
        assert_eq!(rows[1].from_uid, "u9");
        assert_eq!(rows[1].members, Some(4));
        assert_eq!(rows[2].from, "me");
        assert_eq!(rows[2].from_uid, "me");
        assert_eq!(rows[3].name, "u7");
        assert!(!rows[3].group);
        assert_eq!(rows[4].name, "g3");
        assert_eq!(rows[4].unread, None);
    }

    #[test]
    fn names_ask_once() {
        let mut n = Names::new();
        n.insert_user("1", "One");
        let (u, g) = n.take_missing(["1", "2", "0", "2"], ["g"]);
        assert_eq!((u, g), (vec!["2".to_owned()], vec!["g".to_owned()]));
        let (u, g) = n.take_missing(["2"], ["g"]);
        assert!(u.is_empty() && g.is_empty());
        n.insert_fetched(&FetchedNames {
            users: HashMap::from([("2".into(), "Two".into())]),
            groups: HashMap::new(),
        });
        assert_eq!(n.user("2"), Some("Two"));
        assert!(!n.insert_user("2", "Two"));
        n.retry_unknown();
        assert_eq!(n.take_missing([], ["g"]).1, vec!["g".to_owned()]);
    }

    /// When an empty `getrecentv2` page is followed (the live response flags).
    #[test]
    fn empty_history_pages_are_followed_like_the_pc_client() {
        let page = |msgs: Vec<GroupMsg>, has_more: i64, is_filtered: i64, last: &str| GroupRecent {
            group_msgs: msgs,
            has_more,
            is_filtered,
            last_msg_id: NumStr::new(last),
            ..GroupRecent::default()
        };
        assert_eq!(retry_cursor(&page(vec![], 1, 0, "40"), None), Some("40"));
        // Filtered is final; so are no-more, a page with messages and a cursor that did not move.
        assert_eq!(retry_cursor(&page(vec![], 1, 1, "40"), None), None);
        assert_eq!(retry_cursor(&page(vec![], 0, 0, "40"), None), None);
        assert_eq!(
            retry_cursor(&page(vec![msg("1", "g", 3, "x", 0)], 1, 0, "40"), None),
            None
        );
        assert_eq!(retry_cursor(&page(vec![], 1, 0, "40"), Some("40")), None);
        assert_eq!(retry_cursor(&page(vec![], 1, 0, "0"), None), None);
    }
}
