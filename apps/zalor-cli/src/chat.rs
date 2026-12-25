//! Commands over the stored session: `me`, `friends`, `groups`, `chats`
//! and `history` (the ones that change state are in `act.rs`). Each prints a table, or the decrypted response
//! `data` as JSON with `--json`. Session secrets (`zpw_enk`, cookies, imei)
//! are never printed.

pub use crate::cli::OutputArgs;
use anyhow::{Context as _, bail};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zalo_client::api::{
    ApiCall, GetFriends, GetMe, GroupInfo, MeResp, Profile, from_value_lenient,
};
use zalo_client::compose::{
    ChatRow, ListContext, Names, collapse_strangers, fetch_chat_list, fetch_groups, fetch_names,
    is_self,
};
use zalo_client::imei::DeviceId;
use zalo_client::session::default_store;
use zalo_client::sync2::{HistoryStore, merge_synced_rows};
use zalo_client::{ApiClient, CookieJar, ReqwestTransport, Session, SessionCodec};

use crate::table::Table;

/// Most messages `getrecentv2` is asked for (the web uses 50).
pub const MAX_HISTORY: u32 = 50;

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
    println!("{}", for_terminal(&serde_json::to_string_pretty(v)?));
    Ok(())
}

/// `json` with the characters a terminal acts on written as `\u` escapes, so that it means the
/// same and cannot steer the terminal. JSON itself only escapes those below U+0020; the others
/// can only stand inside a string.
fn for_terminal(json: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if crate::table::steers(c) {
            let _ = write!(out, "\\u{:04x}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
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

/// The chat list as Zalo has it now (`chats --online`), hidden chats left out.
pub async fn online_rows(ctx: &Ctx, expand_strangers: bool) -> anyhow::Result<Vec<ChatRow>> {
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
    let send2me = ctx.session.send2me_id.as_deref();
    let mut names = Names::new();
    names.learn_profiles(&list.friends);
    names.learn_groups(&list.groups);
    let mut rows = list.rows(&ctx.uid);
    if let Ok(dir) = zalo_client::session::data_dir() {
        crate::local::unlock(&dir, &ctx.uid);
    }
    let synced = HistoryStore::at_default_path(&ctx.uid)
        .and_then(|s| s.list())
        .map_or_else(
            |e| {
                eprintln!("warning: cannot read the synced history: {e}");
                Vec::new()
            },
            |listed| {
                if listed.unread > 0 {
                    eprintln!("warning: {} synced chats cannot be read", listed.unread);
                }
                listed.conversations
            },
        );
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
    Ok(if expand_strangers {
        rows
    } else {
        collapse_strangers(rows)
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_keeps_its_value_and_no_terminal_control() {
        let value = json!({"name": "a\u{9b}2J\u{202e}b\u{7f}\u{1b}"});
        let text = for_terminal(&value.to_string());
        assert!(
            !text
                .chars()
                .any(|c| c.is_control() || crate::table::steers(c)),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), value);
    }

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
