//! Commands over the stored session: `me`, `friends`, `groups`, `chats`
//! and `history` (the ones that change state are in `act.rs`). Each prints a table, or the decrypted response
//! `data` as JSON with `--json`. Session secrets (`zpw_enk`, cookies, imei)
//! are never printed.

use anyhow::{Context as _, bail};
use chrono::{Local, TimeZone as _};
use clap::Args;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zalo_client::api::{
    ApiCall, GetFriends, GetGroupRecent, GetMe, GroupInfo, GroupMsg, GroupRecent, JsonString,
    MeResp, Profile, from_value_lenient,
};
use zalo_client::compose::{
    ChatRow, ListContext, Names, collapse_strangers, fetch_chat_list, fetch_groups, fetch_names,
    is_self, retry_cursor, unwrap_json_string,
};
use zalo_client::imei::DeviceId;
use zalo_client::session::default_store;
use zalo_client::sync2::{HistoryStore, merge_synced_rows, to_group_msg};
use zalo_client::{ApiClient, CookieJar, ReqwestTransport, Session, SessionCodec};

use crate::table::Table;

/// The answer to `zalor history --user` when nothing was synced for that user.
pub const ONE_TO_ONE_HISTORY: &str = "Zalo has no HTTP call for 1-1 history; it comes from the \
     phone. Run `zalor sync` (you confirm on the phone), then `zalor history --user <ID>` reads \
     the synced copy.";

/// Most messages `getrecentv2` is asked for (the web uses 50).
pub const MAX_HISTORY: u32 = 50;

#[derive(Args)]
pub struct OutputArgs {
    /// Print the decrypted response data as JSON instead of a table
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ChatsArgs {
    /// Show at most N conversations
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// List chats with strangers (non-friends you never wrote to) one by one instead of as a
    /// single "Strangers (n)" row
    #[arg(long)]
    pub expand_strangers: bool,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct HistoryArgs {
    /// Group id (see `zalor groups`)
    #[arg(
        long,
        value_name = "ID",
        required_unless_present = "user",
        conflicts_with = "user"
    )]
    pub group: Option<String>,
    /// User id: shows the 1-1 history copied from the phone by `zalor sync`
    #[arg(long, value_name = "ID")]
    pub user: Option<String>,
    /// Number of newest messages to show (1-50 from the server; up to 10000 from the synced copy)
    #[arg(long, value_name = "N", default_value_t = MAX_HISTORY,
          value_parser = clap::value_parser!(u32).range(1..=10_000))]
    pub limit: u32,
    /// Fetch the page before this message id (a previous page's `minMsgId`) instead of the
    /// newest one
    #[arg(long, value_name = "MSG_ID")]
    pub before: Option<String>,
    #[command(flatten)]
    pub out: OutputArgs,
}

/// The API client for the stored session.
pub struct Ctx {
    pub client: ApiClient<ReqwestTransport>,
    pub codec: SessionCodec,
    pub uid: String,
    pub session: Session,
    pub device: DeviceId,
}

impl Ctx {
    /// Loads the stored session (blocking: file and keyring).
    pub fn open() -> anyhow::Result<Self> {
        let store = default_store().context("opening the session store")?;
        let Some(session) = store.load().context("loading the session")? else {
            bail!("not logged in; run `zalor login` first");
        };
        // The imei embeds md5(user agent): present the UA it was made for.
        let stored = DeviceId::default_path()
            .ok()
            .and_then(|p| DeviceId::load(&p).ok().flatten());
        let device = DeviceId::for_session(stored, &session);
        let codec = SessionCodec::from_session(&session)
            .context("the stored session key is unusable; run `zalor login` again")?;
        let jar = CookieJar::from_cookies(session.cookies.iter().cloned());
        let transport = ReqwestTransport::new(&device.user_agent, &[], jar)
            .context("building the HTTP client")?;
        Ok(Self {
            client: ApiClient::new(transport, device.client_info(), session.hosts.clone()),
            codec,
            uid: session.uid.clone(),
            session,
            device,
        })
    }

    /// A second HTTP client on the same session, for the realtime client's "is the session still
    /// valid" check after repeated rejections.
    pub fn session_check(&self) -> anyhow::Result<std::sync::Arc<dyn zalo_realtime::SessionCheck>> {
        let jar = CookieJar::from_cookies(self.session.cookies.iter().cloned());
        let transport = ReqwestTransport::new(&self.device.user_agent, &[], jar)
            .context("building the HTTP client")?;
        let api = ApiClient::new(
            transport,
            self.device.client_info(),
            self.session.hosts.clone(),
        );
        Ok(std::sync::Arc::new(
            zalo_client::realtime::ApiSessionCheck::new(api, self.codec.clone()),
        ))
    }

    pub(crate) async fn raw<C: ApiCall>(&self, call: &C) -> anyhow::Result<Value> {
        self.client
            .call_api_raw(call, &self.codec)
            .await
            .map_err(|e| api_error(&e))
            .with_context(|| format!("{} failed", C::PATH))
    }
}

/// A zalo-client error, with a hint when the server rejected the call.
pub fn api_error(e: &zalo_client::Error) -> anyhow::Error {
    if e.is_session_expired() {
        return crate::exit::SessionExpired.into();
    }
    let hint = if e.api_code().is_some() {
        " (if the session expired, run `zalor login` again)"
    } else {
        ""
    };
    anyhow::anyhow!("{e}{hint}")
}

pub(crate) fn parse<T: DeserializeOwned>(what: &str, v: Value) -> anyhow::Result<T> {
    from_value_lenient(v).with_context(|| format!("unexpected {what} response shape"))
}

pub(crate) fn print_json(v: &Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

/// `HH:MM` today, `YYYY-MM-DD HH:MM` otherwise (local time).
fn fmt_time(ms: Option<u64>, short_today: bool) -> String {
    let Some(t) = ms
        .and_then(|m| i64::try_from(m).ok())
        .and_then(|m| Local.timestamp_millis_opt(m).single())
    else {
        return String::new();
    };
    let fmt = if short_today && t.date_naive() == Local::now().date_naive() {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    t.format(fmt).to_string()
}

pub async fn me(ctx: &Ctx, out: &OutputArgs) -> anyhow::Result<()> {
    let raw = ctx.raw(&GetMe::default()).await?;
    if out.json {
        return print_json(&raw);
    }
    let p = parse::<MeResp>("me-v2", raw)?.profile;
    let mut t = Table::new(&["FIELD", "VALUE"]);
    for (k, v) in [
        ("uid", p.user_id.to_string()),
        ("display name", p.display_name.clone()),
        ("zalo name", p.zalo_name.clone()),
        ("username", p.username.clone()),
        ("status", p.status.clone()),
    ] {
        t.row(vec![k.into(), v]);
    }
    print!("{}", t.render());
    Ok(())
}

pub async fn friends(ctx: &Ctx, out: &OutputArgs) -> anyhow::Result<()> {
    let raw = ctx.raw(&GetFriends::default()).await?;
    if out.json {
        return print_json(&raw);
    }
    let mut list: Vec<Profile> = parse("getfriends", raw)?;
    list.sort_by_cached_key(|p| p.name().to_lowercase());
    let mut t = Table::new(&["UID", "NAME", "ZALO NAME"]);
    for p in &list {
        t.row(vec![
            p.user_id.to_string(),
            p.name().to_owned(),
            p.zalo_name.clone(),
        ]);
    }
    print!("{}", t.render());
    println!("{} friend(s)", list.len());
    Ok(())
}

pub async fn groups(ctx: &Ctx, out: &OutputArgs) -> anyhow::Result<()> {
    let (list_raw, info_raw, groups) = fetch_groups(&ctx.client, &ctx.codec)
        .await
        .map_err(|e| api_error(&e))
        .context("listing groups failed")?;
    if out.json {
        return print_json(&json!({"groupList": list_raw, "groupInfo": info_raw}));
    }
    let mut rows: Vec<(&String, &GroupInfo)> = groups.iter().collect();
    rows.sort_by_cached_key(|(_, g)| g.name.to_lowercase());
    let mut t = Table::new(&["GROUP ID", "NAME", "MEMBERS"]);
    for (id, g) in &rows {
        t.row(vec![
            (*id).clone(),
            g.name.clone(),
            g.total_member.to_string(),
        ]);
    }
    print!("{}", t.render());
    println!("{} group(s)", rows.len());
    Ok(())
}

pub async fn chats(ctx: &Ctx, args: &ChatsArgs) -> anyhow::Result<()> {
    let mut list = fetch_chat_list(&ctx.client, &ctx.codec)
        .await
        .map_err(|e| api_error(&e))
        .context("loading the chat list failed")?;
    if !list.hidden_known() {
        eprintln!(
            "warning: could not read which chats are hidden; hidden chats may be listed. Only \
             those the app's chat cache knows of are left out."
        );
        list.state.hidden.extend(cached_hidden(&ctx.uid));
    }
    if args.out.json {
        return print_json(&json!({
            "groupList": list.group_list,
            "groupInfo": list.group_info,
            "lastMsgs": list.last_msgs,
            "friends": list.friend_list,
            "pinned": list.pinned,
            "hidden": list.hidden,
            "archived": list.archived,
            "unreadMarks": list.unread_marks,
        }));
    }
    let send2me = ctx.session.send2me_id.as_deref();
    let mut names = Names::new();
    names.learn_profiles(&list.friends);
    names.learn_groups(&list.groups);
    let mut rows = list.rows(&ctx.uid);
    let synced = HistoryStore::at_default_path(&ctx.uid)
        .and_then(|s| s.list())
        .unwrap_or_else(|e| {
            eprintln!("warning: cannot read the synced history: {e}");
            Vec::new()
        });
    merge_synced_rows(&mut rows, &synced, &ctx.uid, &names);
    // Names and account types of non-friends (strangers and official accounts), and the names
    // of group senders.
    let peers = list.non_friend_peers(&rows, send2me);
    let mut users = names.take_unprofiled(peers.iter().map(String::as_str));
    let senders: Vec<&str> = rows
        .iter()
        .filter(|r| r.group && !is_self(&r.from_uid, &ctx.uid))
        .map(|r| r.from_uid.as_str())
        .collect();
    users.extend(names.take_missing(senders, []).0);
    if !users.is_empty() {
        match fetch_names(&ctx.client, &ctx.codec, &users, &[]).await {
            Ok(found) => names.insert_fetched(&found),
            Err(e) => eprintln!("warning: cannot look up names: {}", api_error(&e)),
        }
    }
    let rows = list.finish(
        rows,
        &ListContext {
            self_uid: &ctx.uid,
            send2me_id: send2me,
            names: &names,
        },
    );
    let mut rows = if args.expand_strangers {
        rows
    } else {
        collapse_strangers(rows)
    };
    let total = rows.len();
    if let Some(n) = args.limit {
        rows.truncate(n);
    }
    print_chat_rows(&rows);
    println!(
        "{} of {total} conversation(s): the ones with a last message (get-last-msgs, realtime, \
         or `zalor sync`; {} synced conversation(s) stored), pinned first.",
        rows.len(),
        synced.len()
    );
    if send2me.is_none() {
        println!(
            "The session has no send2me_id (saved before it was kept); `zalor login` again to \
             get the My Documents row."
        );
    }
    Ok(())
}

/// The hidden chats the app last stored for `uid` (its chat cache); none if there is no cache.
fn cached_hidden(uid: &str) -> Vec<(bool, String)> {
    zalo_client::session::data_dir()
        .ok()
        .and_then(|dir| std::fs::read(dir.join("chat-cache").join(format!("{uid}.json"))).ok())
        .map(|bytes| hidden_in_cache(&bytes))
        .unwrap_or_default()
}

/// The `(is_group, id)` keys of the hidden set in `chat-cache/<uid>.json`: the app's stub, or
/// the whole cache of an earlier version (docs/chat-cache.md) (`g:<id>` and `u:<id>`).
fn hidden_in_cache(bytes: &[u8]) -> Vec<(bool, String)> {
    /// The one field of `zalor_model::Snapshot` that matters here.
    #[derive(serde::Deserialize)]
    struct Cache {
        #[serde(default)]
        hidden: Option<Vec<zalor_model::ConvId>>,
    }
    serde_json::from_slice::<Cache>(bytes)
        .ok()
        .and_then(|s| s.hidden)
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let (kind, id) = c.as_str().split_once(':')?;
            Some((kind == "g", id.to_owned()))
        })
        .collect()
}

/// The `zalor chats` table.
fn print_chat_rows(rows: &[ChatRow]) {
    let mut t = Table::new(&[
        "TYPE",
        "ID",
        "NAME",
        "TAB",
        "PIN",
        "LAST",
        "UNREAD",
        "LAST MESSAGE",
    ]);
    for r in rows {
        let preview = if r.from == "me" {
            format!("You: {}", r.preview)
        } else if r.group && !r.from.is_empty() {
            format!("{}: {}", r.from, r.preview)
        } else {
            r.preview.clone()
        };
        let kind = if r.send_to_me {
            "self"
        } else if r.id.is_empty() {
            "strangers"
        } else if r.group {
            "group"
        } else if r.stranger {
            "stranger"
        } else {
            "user"
        };
        let unread = match (r.unread, r.marked_unread) {
            (Some(n), _) if n > 0 => n.to_string(),
            (_, true) => "marked".to_owned(),
            (n, false) => n.map(|n| n.to_string()).unwrap_or_default(),
        };
        t.row(vec![
            kind.into(),
            r.id.clone(),
            r.name.clone(),
            if r.other_tab { "other" } else { "focused" }.into(),
            if r.pin_ts.is_some() { "pin" } else { "" }.into(),
            fmt_time(r.ts, true),
            unread,
            preview,
        ]);
    }
    print!("{}", t.render());
}

pub async fn history(ctx: &Ctx, args: &HistoryArgs) -> anyhow::Result<()> {
    let Some(group) = &args.group else {
        let user = args.user.as_deref().unwrap_or_default();
        if !print_synced(ctx, false, user, args)? {
            println!("No synced history for user {user}.");
            println!("{ONE_TO_ONE_HISTORY}");
        }
        return Ok(());
    };
    let call = match &args.before {
        Some(id) => GetGroupRecent::before(group, id, args.limit.min(MAX_HISTORY)),
        None => GetGroupRecent::newest(group, args.limit.min(MAX_HISTORY)),
    };
    let raw = ctx.raw(&call).await?;
    // `data` is a JSON document inside a string.
    let raw = unwrap_json_string(raw);
    if args.out.json {
        return print_json(&raw);
    }
    let page: GroupRecent = parse::<JsonString<GroupRecent>>("getrecentv2", raw)?.into_inner();
    let mut msgs = page.group_msgs.clone();
    msgs.sort_by_key(|m| (m.msg_id.as_u64(), m.ts_ms()));
    let skip = msgs.len().saturating_sub(args.limit as usize);
    let msgs = &msgs[skip..];
    if msgs.is_empty() {
        println!(
            "The server returned no messages for group {group} (hasMore {}, isFiltered {}).",
            page.has_more, page.is_filtered
        );
        if print_synced(ctx, true, group, args)? {
            return Ok(());
        }
        if page.is_filtered != 0 {
            println!(
                "isFiltered 1: the server hides this group's history from this account. \
                 `zalor sync` copies it from the phone."
            );
        } else if retry_cursor(&page, args.before.as_deref()).is_some() {
            println!(
                "Older messages may exist: try `--before {}` (the desktop app follows such empty \
                 pages on its own).",
                page.last_msg_id
            );
        }
        return Ok(());
    }
    print_messages(ctx, msgs);
    if page.has_more != 0 {
        println!("(older messages exist; paging back is not implemented yet)");
    }
    Ok(())
}

fn print_messages(ctx: &Ctx, msgs: &[GroupMsg]) {
    let mut t = Table::new(&["TIME", "MSG ID", "FROM", "MESSAGE"]);
    for m in msgs {
        let from = if is_self(m.uid_from.as_str(), &ctx.uid) {
            "me".to_owned()
        } else if m.d_name.is_empty() {
            m.uid_from.to_string()
        } else {
            m.d_name.clone()
        };
        t.row(vec![
            fmt_time(m.ts_ms(), false),
            m.msg_id.to_string(),
            from,
            m.preview(),
        ]);
    }
    print!("{}", t.render());
}

/// Prints the synced copy of a conversation (`zalor sync`). Returns `false` when there is none.
/// `--before` takes a message id of the synced copy and shows what is older.
fn print_synced(ctx: &Ctx, group: bool, id: &str, args: &HistoryArgs) -> anyhow::Result<bool> {
    let store = HistoryStore::at_default_path(&ctx.uid).context("opening the history store")?;
    let Some(stored) = store
        .load(group, id)
        .context("reading the synced history")?
    else {
        return Ok(false);
    };
    let conv = stored.to_synced();
    let mut msgs: Vec<GroupMsg> = stored
        .messages
        .iter()
        .map(|m| to_group_msg(&conv, m, &ctx.uid))
        .collect();
    if let Some(before) = &args.before {
        let cutoff = msgs
            .iter()
            .find(|m| m.msg_id.as_str() == before)
            .and_then(GroupMsg::ts_ms)
            .with_context(|| format!("message {before} is not in the synced copy"))?;
        msgs.retain(|m| m.ts_ms().is_some_and(|t| t < cutoff));
    }
    let skip = msgs.len().saturating_sub(args.limit as usize);
    let shown = &msgs[skip..];
    if args.out.json {
        print_json(&serde_json::to_value(shown)?)?;
        return Ok(true);
    }
    println!(
        "From the copy synced from the phone ({} message(s), last synced {}):",
        stored.messages.len(),
        fmt_time(Some(stored.synced_at), false)
    );
    print_messages(ctx, shown);
    if skip > 0 {
        println!(
            "({skip} older message(s): use `--limit` or `--before {}`)",
            shown
                .first()
                .map(|m| m.msg_id.to_string())
                .unwrap_or_default()
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chat_cache_says_which_chats_are_hidden() {
        let cache = json!({"conversations": [], "hidden": ["u:1", "g:2"]});
        let bytes = serde_json::to_vec(&cache).unwrap();
        assert_eq!(
            hidden_in_cache(&bytes),
            [(false, "1".to_owned()), (true, "2".to_owned())]
        );
        // What the app leaves at that path now: the stub beside the account's cache folder.
        let stub = br#"{"format":"folder","hidden":["g:7"]}"#;
        assert_eq!(hidden_in_cache(stub), [(true, "7".to_owned())]);
        assert!(hidden_in_cache(b"not json").is_empty());
    }
}
