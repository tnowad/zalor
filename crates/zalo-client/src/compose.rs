//! Compositions of several calls that more than one front end needs: the
//! chat list (`zalor chats` and the desktop chat list), a name cache for
//! users and groups (`zalor tail`, the desktop app), and group history pages.

mod names;
pub use names::*;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::{
    ArchivedChats, GetFriends, GetGroupInfo, GetGroupList, GetGroupRecent, GetLastMsgs,
    GetUnreadMarks, GroupInfo, GroupInfoResp, GroupList, GroupMsg, GroupRecent, HiddenConvs,
    JsonString, LastMsgs, ListArchived, ListHidden, ListPinned, PinnedConvs, Profile,
    UnreadMarksResp, VerifyFriends, from_value_lenient,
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

    /// Whether `hiddenconvers/get-all` answered, so [`ChatList::finish`] leaves them all out.
    pub fn hidden_known(&self) -> bool {
        hidden_keys(&self.hidden).is_some()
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

async fn hidden_answer<T: Transport>(client: &ApiClient<T>, codec: &SessionCodec) -> Result<Value> {
    match client.call_api_raw(&ListHidden, codec).await {
        // An answered call without data: the account has nothing hidden.
        Ok(v) if is_empty_data(&v) => Ok(Value::Object(serde_json::Map::new())),
        answer => answer,
    }
}

/// `hiddenconvers/get-all` on its own, as the chat list reads it: the hidden threads (`None`
/// for an answer of an unexpected shape) and the answer itself.
pub async fn fetch_hidden<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
) -> Result<(Option<HashSet<ConvKey>>, Value)> {
    let answer = hidden_answer(client, codec).await?;
    Ok((hidden_keys(&answer), answer))
}

/// Whether an answer's `data` says nothing at all: `null`, `""` or an empty array.
fn is_empty_data(data: &Value) -> bool {
    data.is_null() || data.as_str() == Some("") || data.as_array().is_some_and(Vec::is_empty)
}

/// The threads of a `hiddenconvers/get-all` answer; `None` for a failed call (`Null`) or an
/// answer of an unexpected shape.
fn hidden_keys(hidden: &Value) -> Option<HashSet<ConvKey>> {
    if hidden.is_null() {
        return None;
    }
    match parse::<HiddenConvs>(hidden.clone()) {
        Ok(h) => Some(
            h.threads
                .iter()
                .filter(|t| !t.thread_id.is_empty())
                .map(|t| (t.is_group != 0, t.thread_id.to_string()))
                .collect(),
        ),
        Err(e) => {
            log::warn!(
                "chat list: unexpected hiddenconvers/get-all shape: {}",
                zalo_redact::scrub(&e.to_string())
            );
            None
        }
    }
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
        if let Some(keys) = hidden_keys(hidden) {
            s.hidden = keys;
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
    fetch_chat_list_reporting(client, codec, prior, now_ms, |_, _| {}).await
}

/// [`fetch_chat_list_cached`] that asks for the hidden chats before everything else and hands
/// them to `on_hidden` at once (with the raw answer, which also carries the PIN), also when a
/// later call then fails. `None`: the call failed or its answer could not be read, which is not
/// the same as "nothing is hidden". A rejected session stops here: no later call would pass.
pub async fn fetch_chat_list_reporting<T: Transport>(
    client: &ApiClient<T>,
    codec: &SessionCodec,
    prior: &ListCache,
    now_ms: u64,
    on_hidden: impl FnOnce(Option<&HashSet<ConvKey>>, &Value),
) -> Result<(ChatList, ListCache)> {
    let hidden = match hidden_answer(client, codec).await {
        Err(e) if e.is_session_expired() => {
            on_hidden(None, &Value::Null);
            return Err(e);
        }
        answer => optional("hiddenconvers/get-all", answer),
    };
    on_hidden(hidden_keys(&hidden).as_ref(), &hidden);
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
    /// The last message disappears after a while: a copy of the row should not repeat it.
    pub disappearing: bool,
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
        row.disappearing = m.ttl > 0;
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
        disappearing: false,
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

#[cfg(test)]
mod tests;
