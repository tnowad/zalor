//! Compositions of several calls that more than one front end needs: the
//! chat list (`zalor chats` and the desktop chat list), a name cache for
//! users and groups (`zalor tail`, the desktop app), and group history pages.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::{
    ArchivedChats, GetFriends, GetGroupInfo, GetGroupList, GetGroupRecent, GetLastMsgs,
    GetMiniProfiles, GetUnreadMarks, GroupInfo, GroupInfoResp, GroupList, GroupMsg, GroupRecent,
    HiddenConvs, JsonString, LastMsgs, ListArchived, ListHidden, ListPinned, MiniProfile,
    PinnedConvs, Profile, UnreadMarksResp, VerifyFriends, from_value_lenient,
};
use crate::codec::SessionCodec;
use crate::error::Result;
use crate::http::{ApiClient, Transport};
use crate::list_cache::ListCache;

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

/// A conversation key: `(is_group, id)`, the id without any `g`/`u` prefix.
pub type ConvKey = (bool, String);

/// Per-conversation state from the server that decides where a row goes: pins
/// (`pinconvers/list`), hidden chats (`hiddenconvers/get-all`), the "Other" tab
/// (`archivedchat/list`) and "mark as unread" flags (`conv/getUnreadMark`). Each part is empty
/// when its call failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvState {
    /// Highest first.
    pub pinned: Vec<ConvKey>,
    pub hidden: HashSet<ConvKey>,
    pub other_tab: HashSet<ConvKey>,
    pub marked_unread: HashSet<ConvKey>,
}

/// Everything the chat list is made of: the raw answers (for `--json`) and
/// their parsed forms.
#[derive(Clone, Default)]
pub struct ChatList {
    pub group_list: Value,
    pub group_info: Value,
    pub last_msgs: Value,
    pub friend_list: Value,
    /// `pinconvers/list`, `hiddenconvers/get-all`, `archivedchat/list` and
    /// `conv/getUnreadMark` answers; `Null` when the call failed.
    pub pinned: Value,
    pub hidden: Value,
    pub archived: Value,
    pub unread_marks: Value,
    /// The groups the account is in (`getlg/v4`); a group outside it is "outdate" (left,
    /// removed, disbanded) and has no row.
    pub group_ids: BTreeSet<String>,
    pub groups: BTreeMap<String, GroupInfo>,
    pub last: LastMsgs,
    pub friends: Vec<Profile>,
    pub state: ConvState,
}

zalo_redact::redacted_debug!(
    struct ChatList {}
);

/// Name of the "My Documents" (send to me) row.
pub const MY_DOCUMENTS: &str = "My Documents";

/// What [`ChatList::finish`] needs besides the server answers.
#[derive(Clone, Copy)]
pub struct ListContext<'a> {
    pub self_uid: &'a str,
    /// The session's `send2me_id`: its row is always shown.
    pub send2me_id: Option<&'a str>,
    /// Names (and official-account flags) of users and groups known so far.
    pub names: &'a Names,
}

zalo_redact::redacted_debug!(
    struct ListContext<'a> {}
);

impl ChatList {
    /// The rows with activity in `get-last-msgs`, newest first ([`merge_chats`]). Add the
    /// synced conversations (`sync2::merge_synced_rows`), then call [`ChatList::finish`].
    pub fn rows(&self, self_uid: &str) -> Vec<ChatRow> {
        merge_chats(self_uid, &self.groups, &self.friends, &self.last)
    }

    /// The friends' uids.
    pub fn friend_ids(&self) -> HashSet<&str> {
        self.friends.iter().map(|p| p.user_id.as_str()).collect()
    }

    /// The 1-1 rows with someone who is not a friend (official accounts and strangers among
    /// them): whose mini profiles to look up before [`ChatList::finish`].
    pub fn non_friend_peers(&self, rows: &[ChatRow], send2me_id: Option<&str>) -> Vec<String> {
        let friends = self.friend_ids();
        rows.iter()
            .filter(|r| {
                !r.group && !friends.contains(r.id.as_str()) && Some(r.id.as_str()) != send2me_id
            })
            .map(|r| r.id.clone())
            .collect()
    }

    /// The chat list as the PC client builds it (`ConvList.groupConversation` and
    /// `sortConvItem`, `docs/re/web-api-catalog.md` §4.3):
    ///
    /// - rows come only from conversations with activity (`rows`), plus the "My Documents"
    ///   row, always;
    /// - groups the account is no longer in are dropped; hidden chats are dropped;
    /// - groups and friends only name the rows;
    /// - 1-1 chats with a non-friend, non-official account the account never wrote in are
    ///   marked [`ChatRow::stranger`] (the app shows them behind one row);
    /// - pinned rows come first, highest pin first, then by last activity, newest first.
    pub fn finish(&self, mut rows: Vec<ChatRow>, ctx: &ListContext<'_>) -> Vec<ChatRow> {
        let people: HashMap<&str, &Profile> = self
            .friends
            .iter()
            .map(|p| (p.user_id.as_str(), p))
            .collect();
        if let Some(me) = ctx.send2me_id.filter(|s| !s.is_empty()) {
            if !rows.iter().any(|r| !r.group && r.id == me) {
                rows.push(empty_row(false, me, MY_DOCUMENTS));
            }
            for r in rows.iter_mut().filter(|r| !r.group && r.id == me) {
                r.send_to_me = true;
                MY_DOCUMENTS.clone_into(&mut r.name);
            }
        }
        let before = rows.len();
        rows.retain(|r| !r.group || self.group_ids.contains(&r.id));
        let outdated = before - rows.len();
        rows.retain(|r| !self.state.hidden.contains(&(r.group, r.id.clone())));
        log::debug!(
            "chat list: {} row(s); {outdated} outdated group(s) and {} hidden chat(s) left out",
            rows.len(),
            before - outdated - rows.len()
        );
        let pins: HashMap<&ConvKey, u64> = self
            .state
            .pinned
            .iter()
            .enumerate()
            .map(|(i, k)| (k, (self.state.pinned.len() - i) as u64))
            .collect();
        for r in &mut rows {
            if r.group {
                if let Some(g) = self.groups.get(&r.id) {
                    if !g.name.is_empty() {
                        r.name.clone_from(&g.name);
                    }
                    r.avatar.clone_from(&g.avt);
                    r.members = Some(g.total_member);
                }
            } else if !r.send_to_me {
                if let Some(p) = people.get(r.id.as_str()) {
                    r.name = p.name().to_owned();
                    if !p.avatar.is_empty() {
                        r.avatar.clone_from(&p.avatar);
                    }
                } else if let Some(n) = ctx.names.user(&r.id) {
                    r.name = n.to_owned();
                }
                r.stranger = !people.contains_key(r.id.as_str())
                    && !ctx.names.is_official(&r.id)
                    && !r.responded_by_me;
                if ctx.names.is_official(&r.id) {
                    r.official = Some(ctx.names.is_verified(&r.id));
                }
            }
            if r.group && r.name.is_empty() {
                r.name.clone_from(&r.id);
            }
            if !r.from_uid.is_empty() && !is_self(&r.from_uid, ctx.self_uid) {
                let named = people
                    .get(r.from_uid.as_str())
                    .map(|p| p.name())
                    .or_else(|| ctx.names.user(&r.from_uid));
                if let Some(n) = named {
                    r.from = n.to_owned();
                }
            }
            let key = (r.group, r.id.clone());
            r.pin_ts = pins.get(&key).copied();
            r.other_tab = self.state.other_tab.contains(&key);
            r.marked_unread = self.state.marked_unread.contains(&key);
        }
        sort_rows(&mut rows);
        rows
    }
}

/// Chat-list order: pinned first (highest pin first), then newest activity first, then by name.
pub fn sort_rows(rows: &mut [ChatRow]) {
    rows.sort_by(|a, b| {
        b.pin_ts
            .cmp(&a.pin_ts)
            .then_with(|| b.ts.cmp(&a.ts))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The stranger rows of `rows` folded into one row named `Strangers (n)`, placed by its newest
/// member (for the CLI; the desktop model folds them itself).
pub fn collapse_strangers(rows: Vec<ChatRow>) -> Vec<ChatRow> {
    let (strangers, mut out): (Vec<ChatRow>, Vec<ChatRow>) = rows
        .into_iter()
        .partition(|r| r.stranger && r.pin_ts.is_none());
    if let Some(newest) = strangers.iter().max_by_key(|r| r.ts) {
        let mut row = newest.clone();
        row.id = String::new();
        row.name = format!("Strangers ({})", strangers.len());
        row.preview = format!("{}: {}", newest.name, newest.preview);
        row.from.clear();
        row.unread = strangers
            .iter()
            .filter_map(|r| r.unread)
            .reduce(|a, b| a + b);
        out.push(row);
        sort_rows(&mut out);
    }
    out
}

/// Turns a failed optional call into `Null` (logged): the chat list loads without it.
fn optional(what: &str, r: Result<Value>) -> Value {
    r.unwrap_or_else(|e| {
        log::warn!("chat list: {what} failed, continuing without it: {e}");
        Value::Null
    })
}

/// [`optional`] that keeps the last good answer in `kept` and returns it when the call fails
/// (the PC client reads these lists from its local tables; a failed call does not empty them).
fn optional_kept(what: &str, r: Result<Value>, kept: &mut Option<Value>) -> Value {
    match r {
        Ok(v) => {
            *kept = Some(v.clone());
            v
        }
        Err(e) => match kept {
            Some(v) => {
                log::warn!("chat list: {what} failed, using the stored copy: {e}");
                v.clone()
            }
            None => optional(what, Err(e)),
        },
    }
}

impl ConvState {
    /// Parses the four optional answers (`Null` for a failed call).
    pub fn parse(pinned: &Value, hidden: &Value, archived: &Value, marks: &Value) -> Self {
        let mut s = Self::default();
        if !pinned.is_null() {
            match parse::<PinnedConvs>(pinned.clone()) {
                Ok(p) => s.pinned = p.ids(),
                Err(e) => log::warn!(
                    "chat list: unexpected pinconvers/list shape: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
        }
        if !hidden.is_null() {
            match parse::<HiddenConvs>(hidden.clone()) {
                Ok(h) => {
                    s.hidden = h
                        .threads
                        .iter()
                        .filter(|t| !t.thread_id.is_empty())
                        .map(|t| (t.is_group != 0, t.thread_id.to_string()))
                        .collect();
                }
                Err(e) => log::warn!(
                    "chat list: unexpected hiddenconvers/get-all shape: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
        }
        if !archived.is_null() {
            match parse::<ArchivedChats>(archived.clone()) {
                Ok(a) => {
                    for item in &a.items {
                        if !matches!(item.kind, 0 | 1) {
                            log::debug!(
                                "chat list: archivedchat item of type {} taken as a 1-1 chat",
                                item.kind
                            );
                        }
                        s.other_tab.insert(item.key());
                    }
                }
                Err(e) => log::warn!(
                    "chat list: unexpected archivedchat/list shape: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
        }
        if !marks.is_null() {
            match parse::<UnreadMarksResp>(marks.clone()) {
                Ok(m) => s.marked_unread = m.data.keys().collect(),
                Err(e) => log::warn!(
                    "chat list: unexpected conv/getUnreadMark shape: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
        }
        s
    }
}

/// Groups (`getlg/v4` + `getmg-v2`), the last messages of recent threads
/// (`get-last-msgs`) and friends (`getfriends`), then pins, hidden chats, the "Other" tab and
/// unread marks. Those last four may fail without failing the list.
pub async fn fetch_chat_list<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
) -> Result<ChatList> {
    fetch_chat_list_cached(client, codec, &ListCache::new(), 0)
        .await
        .map(|(list, _)| list)
}

/// [`fetch_chat_list`] that skips what `prior` already has ([`crate::list_cache`]): the group
/// list inside its 7 days, the info of groups whose version did not change, the friend list
/// inside 36 hours. Returns the list and the cache to keep for the next load. `now_ms` is the
/// time (ms since the epoch); with an empty `prior` every call is made, as before.
pub async fn fetch_chat_list_cached<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    prior: &ListCache,
    now_ms: u64,
) -> Result<(ChatList, ListCache)> {
    let mut cache = prior.clone().compatible();
    let mut group_list = Value::Null;
    let mut group_info = Value::Null;
    if !cache.groups_fresh(now_ms) {
        group_list = refresh_group_list(client, codec, &mut cache, now_ms).await?;
    }
    fetch_group_infos(client, codec, &mut cache, &mut group_info, now_ms).await;
    let last_msgs = client.call_api_raw(&GetLastMsgs::default(), codec).await?;
    let last: LastMsgs = parse(last_msgs.clone())?;
    // A group the cached list does not have (joined since): read the list again. A group the
    // account left is listed here too, and costs this one call each time.
    if group_list.is_null()
        && last
            .group_msgs
            .iter()
            .any(|m| !cache.group_ids.contains_key(m.id_to.as_str()))
    {
        group_list = refresh_group_list(client, codec, &mut cache, now_ms).await?;
        fetch_group_infos(client, codec, &mut cache, &mut group_info, now_ms).await;
    }
    let (friend_list, friends) = friends_cached(client, codec, &mut cache, now_ms).await?;
    let pinned = optional_kept(
        "pinconvers/list",
        client.call_api_raw(&ListPinned, codec).await,
        &mut cache.pinned,
    );
    let hidden = optional(
        "hiddenconvers/get-all",
        client.call_api_raw(&ListHidden, codec).await,
    );
    let archived = optional_kept(
        "archivedchat/list",
        client.call_api_raw(&ListArchived::default(), codec).await,
        &mut cache.archived,
    );
    let unread_marks = optional_kept(
        "conv/getUnreadMark",
        client.call_api_raw(&GetUnreadMarks, codec).await,
        &mut cache.unread_marks,
    );
    let chat_list = ChatList {
        last,
        friends,
        state: ConvState::parse(&pinned, &hidden, &archived, &unread_marks),
        group_list,
        group_info,
        last_msgs,
        friend_list,
        pinned,
        hidden,
        archived,
        unread_marks,
        group_ids: cache.group_ids.keys().cloned().collect(),
        groups: cache.groups.clone(),
    };
    Ok((chat_list, cache))
}

/// `getlg/v4`: records the answer in `cache` and returns it raw.
async fn refresh_group_list<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    now_ms: u64,
) -> Result<Value> {
    let raw = client.call_api_raw(&GetGroupList, codec).await?;
    let list: GroupList = parse(raw.clone())?;
    cache.apply_group_list(&list, now_ms);
    Ok(raw)
}

/// `getmg-v2` for the groups that need it. A failure leaves them out, as a failed call does
/// elsewhere in the list; they are asked for again at the next load.
async fn fetch_group_infos<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    raw: &mut Value,
    now_ms: u64,
) {
    let need = cache.groups_to_fetch();
    if need.is_empty() {
        return;
    }
    match client
        .call_api_raw(&GetGroupInfo::all(need.iter()), codec)
        .await
    {
        Ok(answer) => {
            match parse::<GroupInfoResp>(answer.clone()) {
                Ok(info) => cache.store_groups(info.grid_info_map, now_ms),
                Err(e) => log::warn!(
                    "chat list: unexpected getmg-v2 shape: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            }
            *raw = answer;
        }
        Err(e) => log::warn!("chat list: getmg-v2 failed, continuing without it: {e}"),
    }
}

/// The friend list: the cached one while fresh and readable, else `getfriends`. A cached list
/// not verified for 24 hours is first brought up to date with `friend/verify`
/// ([`verify_friends`]); if that fails the cached list is used as it is.
async fn friends_cached<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    now_ms: u64,
) -> Result<(Value, Vec<Profile>)> {
    if cache.friends_fresh(now_ms)
        && let Some(raw) = cache.friends.clone()
        && let Ok(friends) = parse::<Vec<Profile>>(raw.clone())
    {
        if cache.friends_need_verify(now_ms) {
            verify_friends(client, codec, cache, now_ms).await;
            if let Some(raw) = cache.friends.clone()
                && let Ok(friends) = parse::<Vec<Profile>>(raw.clone())
            {
                return Ok((raw, friends));
            }
        }
        return Ok((raw, friends));
    }
    let raw = client.call_api_raw(&GetFriends::default(), codec).await?;
    let friends = parse(raw.clone())?;
    cache.friends = Some(raw.clone());
    cache.friends_fetched_ms = now_ms;
    cache.friends_verified_ms = now_ms;
    Ok((raw, friends))
}

/// `friend/verify` (`VerifyFriendsManager`): sends the stored phonebook version and every
/// friend's `<uid>_<lastUpdateTime>`, merges the changed friends and drops the ones that left.
/// Any failure leaves the cache as it was and the stamp unset, so the next load tries again.
async fn verify_friends<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    cache: &mut ListCache,
    now_ms: u64,
) {
    let Some(stored) = cache.friends.clone() else {
        return;
    };
    let map = crate::versions::friend_pversion_map(&stored, None);
    if map.is_empty() {
        // The PC client's "NO_DATA_FRIEND": nothing to verify.
        return;
    }
    let call = VerifyFriends {
        phonebook_version: cache.phonebook_version,
        friend_pversion_map: map,
    };
    match client.call_api(&call, codec).await {
        Ok(resp) => {
            cache.friends = Some(crate::versions::merge_verified_friends(&stored, &resp));
            cache.friends_verified_ms = now_ms;
            if resp.phonebook_version != 0 {
                cache.phonebook_version = resp.phonebook_version;
            }
        }
        Err(e) => log::warn!("chat list: friend/verify failed, keeping the stored friends: {e}"),
    }
}

/// One conversation of the chat list.
#[allow(clippy::struct_excessive_bools)] // independent flags of one row
#[derive(Clone, PartialEq, Eq)]
pub struct ChatRow {
    pub group: bool,
    pub id: String,
    pub name: String,
    /// Group avatar (`avt`) or the friend's avatar; empty when unknown.
    pub avatar: String,
    /// `totalMember` for groups.
    pub members: Option<i64>,
    /// Last activity (ms): the last message, or the synced conversation's `lastTs`.
    pub ts: Option<u64>,
    pub msg_id: Option<u64>,
    /// Sender of the last message: `"me"`, the sender's name or uid. Empty without a message.
    pub from: String,
    /// Sender uid of the last message (the account's own uid for "me"). Empty without one.
    pub from_uid: String,
    /// The last message ([`GroupMsg::list_preview`]); empty when there is none.
    pub preview: String,
    /// `None` when the server said nothing about this thread.
    pub unread: Option<i64>,
    /// Pin order, higher first; `None` when not pinned.
    pub pin_ts: Option<u64>,
    /// In the "Other" tab (`archivedchat/list`).
    pub other_tab: bool,
    /// Marked unread by hand (`conv/getUnreadMark`).
    pub marked_unread: bool,
    /// The account wrote in this conversation (an own last message, or the phone's
    /// `respondedByMe`).
    pub responded_by_me: bool,
    /// A 1-1 chat with a non-friend, non-official account the account never wrote in.
    pub stranger: bool,
    /// The "My Documents" (send to me) row.
    pub send_to_me: bool,
    /// A 1-1 chat with an Official Account: `Some(verified)`.
    pub official: Option<bool>,
}

zalo_redact::redacted_debug!(struct ChatRow { group, members, ts, msg_id, unread, pin_ts, other_tab, marked_unread, responded_by_me, stranger, send_to_me, official });

impl ChatRow {
    /// Whether the row has a last message to show.
    pub fn has_message(&self) -> bool {
        !self.preview.is_empty() || !self.from_uid.is_empty()
    }
}

/// Merges the last messages of `get-last-msgs` into rows, one per thread with a message,
/// newest first. Groups and friends only name the rows; a group or friend without a message
/// gets no row.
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
    let mut rows: HashMap<(bool, String), ChatRow> = HashMap::new();
    let mut apply = |group: bool, thread: &str, m: &GroupMsg| {
        let row = rows.entry((group, thread.to_owned())).or_insert_with(|| {
            if group {
                let g = groups.get(thread);
                let name = g.map_or(thread, |g| if g.name.is_empty() { thread } else { &g.name });
                let mut row = empty_row(true, thread, name);
                if let Some(g) = g {
                    row.avatar.clone_from(&g.avt);
                    row.members = Some(g.total_member);
                }
                row
            } else {
                let friend = people.get(thread);
                let mut row = empty_row(false, thread, friend.map_or(thread, |p| p.name()));
                if let Some(p) = friend {
                    row.avatar.clone_from(&p.avatar);
                }
                row
            }
        });
        let mine = is_self(m.uid_from.as_str(), self_uid);
        row.responded_by_me |= mine;
        let id = m.msg_id.as_u64();
        if row.msg_id.is_some() && id <= row.msg_id {
            return;
        }
        row.msg_id = id;
        row.ts = m.ts_ms();
        row.preview = m.list_preview(mine);
        row.from_uid = if mine {
            self_uid.to_owned()
        } else {
            m.uid_from.to_string()
        };
        row.from = if mine {
            "me".into()
        } else if let Some(p) = people.get(m.uid_from.as_str()) {
            p.name().to_owned()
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
    sort_rows(&mut rows);
    rows
}

/// A row without a message.
pub fn empty_row(group: bool, id: &str, name: &str) -> ChatRow {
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
        pin_ts: None,
        other_tab: false,
        marked_unread: false,
        responded_by_me: false,
        stranger: false,
        send_to_me: false,
        official: None,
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
        // A group without a message (g3) gets no row.
        assert_eq!(order, ["u9", "g1", "g2", "u7"]);
        assert_eq!(rows[0].name, "Nine");
        assert_eq!(rows[0].unread, Some(0), "cleared by clearUnreads");
        assert!(!rows[0].responded_by_me);
        assert_eq!(rows[1].preview, "new");
        assert_eq!(rows[1].unread, Some(3));
        assert_eq!(rows[1].from, "Nine", "a friend's name wins over dName");
        assert_eq!(rows[1].from_uid, "u9");
        assert_eq!(rows[1].members, Some(4));
        assert_eq!(rows[2].from, "me");
        assert_eq!(rows[2].from_uid, "me");
        assert!(rows[2].responded_by_me);
        assert_eq!(rows[3].name, "u7");
        assert!(!rows[3].group);
    }

    fn chat_list() -> ChatList {
        let mut groups = BTreeMap::new();
        for (id, name) in [("11", "Alpha"), ("22", "Beta"), ("33", "Gamma")] {
            groups.insert(
                id.to_owned(),
                GroupInfo {
                    name: name.into(),
                    ..GroupInfo::default()
                },
            );
        }
        ChatList {
            group_ids: groups.keys().cloned().collect(),
            groups,
            friends: vec![
                from_value_lenient(json!({"userId": "f1", "displayName": "Friend"})).unwrap(),
            ],
            ..ChatList::default()
        }
    }

    fn activity(group: bool, id: &str, ts: u64) -> ChatRow {
        let mut r = empty_row(group, id, id);
        r.ts = Some(ts);
        r.preview = format!("msg {id}");
        r.from_uid = "x".into();
        r
    }

    /// Only active conversations; outdated groups and hidden chats dropped; My Documents always.
    #[test]
    fn finish_keeps_activity_rows_only() {
        let mut list = chat_list();
        list.state = ConvState::parse(
            &json!({"conversations": ["g22", "m1"], "otherTabConvs": [], "version": 1}),
            &json!({"pin": null, "threads": [{"thread_id": "f1", "is_group": 0}]}),
            &json!({"items": [{"id": "11", "type": 1}, {"id": "s1", "type": 0}],
                    "version": 2}),
            &json!({"data": "{\"convsGroup\":[{\"id\":\"11\"}],\"convsUser\":[]}", "status": 0}),
        );
        let rows = vec![
            activity(true, "11", 100),
            activity(true, "22", 50),
            activity(true, "gone", 400),
            activity(false, "f1", 300),
            activity(false, "s1", 200),
        ];
        let names = Names::new();
        let ctx = ListContext {
            self_uid: "me",
            send2me_id: Some("cloud"),
            names: &names,
        };
        let rows = list.finish(rows, &ctx);
        let order: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        // 22 pinned first; the outdated group and the hidden friend chat are gone; My Documents
        // has no activity and comes last.
        assert_eq!(order, ["22", "s1", "11", "cloud"]);
        assert_eq!(rows[0].pin_ts, Some(1));
        assert_eq!(rows[0].name, "Beta");
        assert!(rows[1].other_tab && rows[1].stranger);
        assert!(rows[2].other_tab && rows[2].marked_unread && !rows[2].stranger);
        assert!(rows[3].send_to_me && !rows[3].stranger && !rows[3].has_message());
        assert_eq!(rows[3].name, MY_DOCUMENTS);
    }

    /// Non-friends are strangers unless the account wrote to them or they are official accounts.
    #[test]
    fn strangers_are_classified_and_collapsed() {
        let list = chat_list();
        let mut names = Names::new();
        names.insert_fetched(&FetchedNames {
            users: HashMap::from([("oa".into(), "Shop".into()), ("s2".into(), "Hai".into())]),
            groups: HashMap::new(),
            official: HashSet::from(["oa".to_owned()]),
            verified: HashSet::from(["oa".to_owned()]),
        });
        let mut answered = activity(false, "s3", 250);
        answered.responded_by_me = true;
        let rows = vec![
            activity(false, "f1", 100),
            activity(false, "oa", 200),
            activity(false, "s1", 300),
            activity(false, "s2", 400),
            answered,
        ];
        let ctx = ListContext {
            self_uid: "me",
            send2me_id: None,
            names: &names,
        };
        let rows = list.finish(rows, &ctx);
        let strangers: Vec<&str> = rows
            .iter()
            .filter(|r| r.stranger)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(strangers, ["s2", "s1"]);
        assert_eq!(rows[0].name, "Hai", "named from looked-up profiles");
        let collapsed = collapse_strangers(rows);
        let names: Vec<&str> = collapsed.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Strangers (2)", "s3", "Shop", "Friend"]);
        assert_eq!(collapsed[0].preview, "Hai: msg s2");
        let shop = collapsed.iter().find(|r| r.id == "oa").unwrap();
        assert_eq!(shop.official, Some(true));
    }

    #[test]
    fn verified_official_accounts() {
        // `type` in binary, third digit from the left (`isOAVerifiedByInfo`).
        assert!(oa_verified(0b101));
        assert!(oa_verified(0b111));
        assert!(!oa_verified(0b100));
        assert!(!oa_verified(0b11));
        assert!(!oa_verified(1));
        assert!(!oa_verified(0));
    }

    /// Sort key: pin order, then the last activity.
    #[test]
    fn pinned_rows_sort_first_by_pin_order() {
        let mut list = chat_list();
        list.state.pinned = vec![(false, "f1".into()), (true, "33".into())];
        let rows = vec![
            activity(true, "11", 900),
            activity(true, "33", 10),
            activity(false, "f1", 5),
        ];
        let names = Names::new();
        let ctx = ListContext {
            self_uid: "me",
            send2me_id: None,
            names: &names,
        };
        let order: Vec<String> = list.finish(rows, &ctx).into_iter().map(|r| r.id).collect();
        assert_eq!(order, ["f1", "33", "11"]);
    }

    #[test]
    fn list_previews_use_labels() {
        let m = |kind: &str, content: Value| -> GroupMsg {
            from_value_lenient(json!({"msgType": kind, "content": content})).unwrap()
        };
        assert_eq!(m("webchat", json!("hi\nthere")).list_preview(false), "hi");
        assert_eq!(
            m("chat.photo", json!({"title": "", "href": "https://x"})).list_preview(false),
            "[Image]"
        );
        assert_eq!(
            m("chat.sticker", json!({"id": 1})).list_preview(true),
            "[Sticker]"
        );
        assert_eq!(
            m("share.file", json!({"title": "a.pdf"})).list_preview(false),
            "[File] a.pdf"
        );
        let call = |action: &str| m("chat.recommended", json!({"action": action}));
        assert_eq!(
            call("recommened.misscall").list_preview(false),
            "Missed call"
        );
        assert_eq!(
            call("recommened.calltime").list_preview(true),
            "Outgoing call"
        );
        assert_eq!(
            call("recommened.calltime").list_preview(false),
            "Incoming call"
        );
        assert_eq!(
            m(
                "chat.recommended",
                json!({"action": "recommened.link", "title": "Site"})
            )
            .list_preview(false),
            "[Link] Site"
        );
        assert_eq!(
            m("chat.voice", json!({})).list_preview(false),
            "[Voice message]"
        );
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
            ..FetchedNames::default()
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

    #[test]
    fn a_failed_optional_list_falls_back_to_the_stored_copy() {
        let mut kept = None;
        let fail = || Err(crate::error::Error::Storage("down".into()));
        assert_eq!(optional_kept("x", fail(), &mut kept), Value::Null);
        assert_eq!(optional_kept("x", Ok(json!([1])), &mut kept), json!([1]));
        assert_eq!(kept, Some(json!([1])));
        assert_eq!(optional_kept("x", fail(), &mut kept), json!([1]));
        assert_eq!(kept, Some(json!([1])), "a failure does not empty it");
    }
}
