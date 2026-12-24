//! `zalor chats`, `history` and `search`: from this device, or from Zalo with `--online`. The
//! JSON documents are versioned (docs/export.md), so that scripts can rely on them.

use std::collections::HashMap;
use std::io::{self, Write as _};

use anyhow::Context as _;
use chrono::{Local as Zone, TimeZone as _};
use serde::Serialize;
use zalo_client::api::{GetGroupRecent, GroupMsg, GroupRecent, JsonString};
use zalo_client::compose::{ChatRow, is_self, unwrap_json_string};
use zalor_export::{Options, Words as _, parse_date, write_json};
use zalor_model::search::{find_matches, searchable_text};
use zalor_model::{ConvId, IncomingMessage, UserId};
use zalor_ui::export_ui::UiWords;

use crate::chat::{Ctx, MAX_HISTORY, online_rows, parse, print_json};
use crate::cli::{ChatsArgs, HistoryArgs, RangeArgs, SearchArgs};
use crate::local::{Chosen, Local, parts};
use crate::table::Table;

const VERSION: u32 = 1;

#[derive(Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the fields of the JSON document"
)]
pub(crate) struct ChatOut {
    /// Empty for the row that stands for all strangers.
    id: String,
    /// `user`, `group`, `self`, `stranger` or `strangers`.
    kind: &'static str,
    name: String,
    unread: u64,
    marked_unread: bool,
    pinned: bool,
    /// In the "Other" tab.
    other_tab: bool,
    hidden: bool,
    last_time_ms: Option<i64>,
    last_time: Option<String>,
    pub(crate) last_message: String,
}

fn rfc3339(ms: i64) -> Option<String> {
    Zone.timestamp_millis_opt(ms)
        .single()
        .map(|t| t.to_rfc3339())
}

fn shown_time(ms: Option<i64>) -> String {
    ms.and_then(|m| Zone.timestamp_millis_opt(m).single())
        .map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M").to_string())
}

/// The words of the CLI are English.
fn words() -> UiWords {
    UiWords(zalor_ui::Lang::En)
}

/// The ends of `--since` / `--until` as times.
pub fn range(args: &RangeArgs) -> anyhow::Result<(Option<i64>, Option<i64>)> {
    let date = |text: &Option<String>, after| {
        text.as_deref()
            .map(|t| {
                parse_date(t, after, None)
                    .with_context(|| format!("{t:?} is not a date (YYYY-MM-DD)"))
            })
            .transpose()
    };
    Ok((date(&args.since, false)?, date(&args.until, true)?))
}

/// Whether the last message of `conv`, of time `ts`, disappears. A message the cache does not
/// hold may, where the chat has disappearing messages on.
fn disappears(s: &zalor_model::Snapshot, conv: &ConvId, ts: zalor_model::Timestamp) -> bool {
    let cached = s
        .messages
        .iter()
        .find(|m| m.conv == *conv)
        .and_then(|c| c.messages.iter().find(|m| m.ts == ts));
    match cached {
        Some(m) => s.vanish.messages.iter().any(|(id, _)| *id == m.server_id),
        None => s.vanish.conversations.iter().any(|(c, _)| c == conv),
    }
}

pub(crate) fn device_chats(local: &Local) -> anyhow::Result<Vec<ChatOut>> {
    let words = words();
    let snapshot = local.snapshot();
    Ok(local
        .chats()?
        .into_iter()
        .map(|known| {
            let (group, id) = parts(&known.conv);
            let cached = snapshot.and_then(|s| s.conversations.iter().find(|c| c.id == known.conv));
            let (last_ms, last) = match cached.and_then(|c| c.last_message.as_ref()) {
                Some(p) => {
                    let shown = if snapshot.is_some_and(|s| disappears(s, &known.conv, p.ts)) {
                        String::new()
                    } else {
                        words.system(&p.text)
                    };
                    (Some(p.ts.millis()), shown)
                }
                None => local
                    .history(&known.conv)
                    .last()
                    .map_or((None, String::new()), |m| {
                        (Some(m.ts.millis()), words.line(&m.body))
                    }),
            };
            ChatOut {
                id: id.to_owned(),
                kind: match cached {
                    Some(c) if c.special == zalor_model::SpecialChat::MyCloud => "self",
                    Some(c) if c.stranger => "stranger",
                    _ if group => "group",
                    _ => "user",
                },
                unread: cached.map_or(0, |c| u64::from(c.unread)),
                marked_unread: cached.is_some_and(|c| c.marked_unread),
                pinned: cached.is_some_and(|c| c.pin_ts.is_some()),
                other_tab: cached.is_some_and(|c| c.tab == zalor_model::ChatTab::Other),
                hidden: local.is_hidden(&known.conv),
                last_time_ms: last_ms,
                last_time: last_ms.and_then(rfc3339),
                last_message: last,
                name: known.name,
            }
        })
        .collect())
}

fn zalo_row(r: &ChatRow) -> ChatOut {
    let last = r.ts.and_then(|t| i64::try_from(t).ok());
    ChatOut {
        id: r.id.clone(),
        kind: if r.send_to_me {
            "self"
        } else if r.id.is_empty() {
            "strangers"
        } else if r.group {
            "group"
        } else if r.stranger {
            "stranger"
        } else {
            "user"
        },
        name: r.name.clone(),
        unread: r.unread.and_then(|n| u64::try_from(n).ok()).unwrap_or(0),
        marked_unread: r.marked_unread,
        pinned: r.pin_ts.is_some(),
        other_tab: r.other_tab,
        hidden: false,
        last_time_ms: last,
        last_time: last.and_then(rfc3339),
        last_message: match () {
            () if r.disappearing => String::new(),
            () if r.from == "me" => format!("You: {}", r.preview),
            () if r.group && !r.from.is_empty() => format!("{}: {}", r.from, r.preview),
            () => r.preview.clone(),
        },
    }
}

fn filtered(rows: Vec<ChatOut>, args: &ChatsArgs) -> Vec<ChatOut> {
    let name = args.name.as_deref().map(str::to_lowercase);
    rows.into_iter()
        .filter(|r| !args.unread || r.unread > 0 || r.marked_unread)
        .filter(|r| !args.groups || r.kind == "group")
        .filter(|r| !args.users || matches!(r.kind, "user" | "self" | "stranger"))
        .filter(|r| {
            name.as_ref()
                .is_none_or(|n| r.name.to_lowercase().contains(n))
        })
        .take(args.limit.unwrap_or(usize::MAX))
        .collect()
}

pub fn chats(args: &ChatsArgs) -> anyhow::Result<()> {
    let (source, rows) = if args.access.online {
        eprintln!("Connecting to Zalo (--online)...");
        let ctx = Ctx::open()?;
        let rows = crate::runtime()?.block_on(online_rows(&ctx, args.expand_strangers))?;
        ("zalo", rows.iter().map(zalo_row).collect())
    } else {
        ("device", device_chats(&Local::open(&args.access)?)?)
    };
    let rows = filtered(rows, args);
    if args.out.json {
        return print_json(&serde_json::json!({
            "format": "zalor-chats",
            "version": VERSION,
            "source": source,
            "chats": rows,
        }));
    }
    let mut t = Table::new(&[
        "TYPE",
        "ID",
        "NAME",
        "UNREAD",
        "PIN",
        "LAST",
        "LAST MESSAGE",
    ]);
    for r in &rows {
        t.row(vec![
            r.kind.into(),
            r.id.clone(),
            r.name.clone(),
            match (r.unread, r.marked_unread) {
                (0, true) => "marked".to_owned(),
                (0, false) => String::new(),
                (n, _) => n.to_string(),
            },
            if r.pinned { "pin" } else { "" }.into(),
            shown_time(r.last_time_ms),
            r.last_message.lines().next().unwrap_or_default().to_owned(),
        ]);
    }
    print!("{}", t.render());
    println!("{} conversation(s), from {source}.", rows.len());
    Ok(())
}

/// The newest page of a group from Zalo (before `--before`), and the senders' names.
fn cloud_page(
    ctx: &Ctx,
    group: &str,
    args: &HistoryArgs,
) -> anyhow::Result<(Vec<IncomingMessage>, HashMap<UserId, String>)> {
    let limit = args.limit.min(MAX_HISTORY);
    let call = match &args.before {
        Some(id) => GetGroupRecent::before(group, id, limit),
        None => GetGroupRecent::newest(group, limit),
    };
    let raw = unwrap_json_string(crate::runtime()?.block_on(ctx.raw(&call))?);
    let page: GroupRecent = parse::<JsonString<GroupRecent>>("getrecentv2", raw)?.into_inner();
    let mut msgs: Vec<GroupMsg> = page.group_msgs;
    msgs.sort_by_key(|m| (m.msg_id.as_u64(), m.ts_ms()));
    let names = msgs
        .iter()
        .filter(|m| !m.d_name.is_empty() && !is_self(m.uid_from.as_str(), &ctx.uid))
        .map(|m| (UserId::new(m.uid_from.to_string()), m.d_name.clone()))
        .collect();
    Ok((lasting(&msgs, &ctx.uid), names))
}

/// `msgs` as messages, without the disappearing ones: what is printed outlives them.
fn lasting(msgs: &[GroupMsg], uid: &str) -> Vec<IncomingMessage> {
    let mut out: Vec<_> = msgs
        .iter()
        .filter(|m| m.ttl <= 0)
        .map(|m| zalor_backend::real::from_group_msg(m, uid))
        .collect();
    zalor_model::fold_live_updates(&mut out);
    out
}

/// The messages `history` shows: in the range, matching, the newest `--limit` of them.
pub fn choose(all: &[IncomingMessage], args: &HistoryArgs) -> anyhow::Result<Vec<IncomingMessage>> {
    let (from, to) = range(&args.range)?;
    let end = match &args.before {
        Some(id) if !args.access.online => all
            .iter()
            .position(|m| m.server_id.as_str() == id)
            .ok_or_else(|| Local::not_found("No message with that id on this device."))?,
        _ => all.len(),
    };
    let words = words();
    let mut chosen: Vec<IncomingMessage> = all[..end]
        .iter()
        .rev()
        .filter(|m| {
            let ts = m.ts.millis();
            from.is_none_or(|f| ts >= f)
                && to.is_none_or(|t| ts < t)
                && args
                    .sender
                    .as_deref()
                    .is_none_or(|s| m.sender.as_str() == s)
                && args.contains.as_deref().is_none_or(|q| {
                    !find_matches(&words.line(&m.body), q).is_empty()
                        || searchable_text(&m.body).is_some_and(|t| !find_matches(&t, q).is_empty())
                })
        })
        .take(args.limit as usize)
        .cloned()
        .collect();
    chosen.reverse();
    Ok(chosen)
}

pub fn history(args: &HistoryArgs) -> anyhow::Result<()> {
    let (group, id) = match (&args.group, &args.user) {
        (Some(g), _) => (true, g.as_str()),
        (None, user) => (false, user.as_deref().unwrap_or_default()),
    };
    let local = Local::open(&args.access)?;
    let chat = local.chat(group, id)?;
    let (all, names) = if args.access.online && group {
        cloud_page(&Ctx::open()?, id, args)?
    } else {
        if args.access.online {
            eprintln!("Zalo has no call for 1-1 history; showing what is on this device.");
        }
        (local.history(&chat.id).to_vec(), HashMap::new())
    };
    if all.is_empty() {
        let hint = if group {
            "`zalor history --online` asks Zalo"
        } else {
            "`zalor sync` copies it from the phone"
        };
        return Err(crate::exit::Failure::err(
            crate::exit::EXIT_OFFLINE,
            format!("No messages of this chat on this device; {hint}."),
        ));
    }
    let chosen = choose(&all, args)?;
    let source = Chosen {
        local: &local,
        messages: &chosen,
        names,
    };
    if args.out.json {
        let options = Options::new(UserId::new(local.uid.as_str()), now_ms());
        let mut out = io::stdout().lock();
        write_json(&source, &words(), &chat, &options, &mut out)?;
        return Ok(out.flush()?);
    }
    let words = words();
    let mut t = Table::new(&["TIME", "MSG ID", "FROM", "MESSAGE"]);
    for m in &chosen {
        let from = if m.sender.as_str() == local.uid {
            "me".to_owned()
        } else {
            zalor_export::Source::name(&source, &m.sender)
                .unwrap_or_else(|| m.sender.as_str().to_owned())
        };
        t.row(vec![
            shown_time(Some(m.ts.millis())),
            m.server_id.as_str().to_owned(),
            from,
            words.line(&m.body),
        ]);
    }
    print!("{}", t.render());
    Ok(())
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Serialize)]
struct Hit {
    chat_id: String,
    group: bool,
    chat: String,
    id: String,
    time_ms: i64,
    time: Option<String>,
    sender_id: String,
    sender: String,
    mine: bool,
    text: String,
}

/// The messages of `local` with the words of the query, newest first.
fn hits(local: &Local, args: &SearchArgs) -> anyhow::Result<Vec<Hit>> {
    let (from, to) = range(&args.range)?;
    let query = args.query.join(" ");
    let chats = match (&args.user, &args.group) {
        (Some(id), _) => vec![local.chat(false, id)?.id],
        (None, Some(id)) => vec![local.chat(true, id)?.id],
        (None, None) => local.chats()?.into_iter().map(|c| c.conv).collect(),
    };
    let mut hits = Vec::new();
    for conv in chats {
        let (group, id) = parts(&conv);
        let name = local.chat_name(&conv);
        for m in local.history(&conv).iter() {
            let ts = m.ts.millis();
            if from.is_some_and(|f| ts < f) || to.is_some_and(|t| ts >= t) {
                continue;
            }
            let Some(text) = searchable_text(&m.body) else {
                continue;
            };
            if find_matches(&text, &query).is_empty() {
                continue;
            }
            hits.push(Hit {
                chat_id: id.to_owned(),
                group,
                chat: name.clone(),
                id: m.server_id.as_str().to_owned(),
                time_ms: ts,
                time: rfc3339(ts),
                sender_id: m.sender.as_str().to_owned(),
                sender: zalor_export::Source::name(local, &m.sender)
                    .unwrap_or_else(|| m.sender.as_str().to_owned()),
                mine: m.sender.as_str() == local.uid,
                text,
            });
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.time_ms));
    hits.truncate(args.limit);
    Ok(hits)
}

pub fn search(args: &SearchArgs) -> anyhow::Result<()> {
    let local = Local::open(&args.access)?;
    let hits = hits(&local, args)?;
    if args.out.json {
        print_json(&serde_json::json!({
            "format": "zalor-search",
            "version": VERSION,
            "hits": hits,
        }))?;
    } else {
        let mut t = Table::new(&["TIME", "CHAT", "FROM", "MESSAGE"]);
        for h in &hits {
            t.row(vec![
                shown_time(Some(h.time_ms)),
                h.chat.clone(),
                if h.mine {
                    "me".into()
                } else {
                    h.sender.clone()
                },
                h.text.lines().next().unwrap_or_default().to_owned(),
            ]);
        }
        print!("{}", t.render());
    }
    if hits.is_empty() {
        return Err(Local::not_found("No message matches."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disappearing_message_from_zalo_is_not_printed() {
        let message = |id: &str, ttl| GroupMsg {
            msg_id: zalo_client::api::NumStr::from(id),
            ttl,
            ..GroupMsg::default()
        };
        let kept = lasting(&[message("1", 0), message("2", 3_600_000)], "9");
        let ids: Vec<_> = kept.iter().map(|m| m.server_id.as_str()).collect();
        assert_eq!(ids, ["1"]);
    }
}
