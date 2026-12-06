//! `zalor rowstate`: read-only checks of the account-side state behind the chat list's row menu
//! (`docs/re/chat-list-actions.md` §10 to §13): the server's mutes, the hidden-chat PIN status,
//! the nicknames, the group invitations and the contact tab's "seen" mark. Prints counts, key
//! names and value shapes only, never names, ids or the PIN hash. Nothing here changes anything.

use serde_json::Value;
use zalo_client::api::contact_tab::{LastReadContactTab, ListGroupInvites};
use zalo_client::api::contacts::ListRecommendations;
use zalo_client::api::row_actions::{mute_until_ms, nicknames};
use zalo_client::api::{
    AliasList, ApiCall, GetMute, ListAliases, ListHidden, MuteList, from_value_lenient,
};

use crate::chat::Ctx;

fn keys(v: &Value) -> String {
    match v {
        Value::Object(o) => o.keys().cloned().collect::<Vec<_>>().join(","),
        Value::Array(a) => a.first().map(keys).unwrap_or_default(),
        _ => String::new(),
    }
}

/// `str(32)`, `num`, `null`... without the value.
fn kind(v: &Value) -> String {
    match v {
        Value::String(s) => format!("str({})", s.len()),
        Value::Number(_) => "num".into(),
        Value::Bool(_) => "bool".into(),
        Value::Null => "null".into(),
        Value::Array(a) => format!("array({})", a.len()),
        Value::Object(_) => "object".into(),
    }
}

async fn show<C: ApiCall>(ctx: &Ctx, label: &str, call: &C) -> Option<Value> {
    match ctx.client.call_api_raw(call, &ctx.codec).await {
        Ok(v) => Some(v),
        Err(e) => {
            println!("{label}: error {e}");
            None
        }
    }
}

#[allow(clippy::too_many_lines)] // one printed block per call
pub async fn run(ctx: &Ctx) -> anyhow::Result<()> {
    if let Some(v) = show(ctx, "getmute", &GetMute).await {
        let count = |k: &str| v.get(k).and_then(Value::as_array).map_or(0, Vec::len);
        let first = ["chatEntries", "groupChatEntries"]
            .iter()
            .find_map(|k| v.get(*k).and_then(Value::as_array).and_then(|a| a.first()));
        println!(
            "getmute: {} chat(s), {} group(s); top keys [{}]; entry keys [{}]",
            count("chatEntries"),
            count("groupChatEntries"),
            keys(&v),
            first.map(keys).unwrap_or_default()
        );
        // The typed reading the app uses: how many are on now, and for how long.
        match from_value_lenient::<MuteList>(v.clone()) {
            Ok(list) => {
                let now = i64::try_from(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis()),
                )
                .unwrap_or(0);
                let entries: Vec<_> = list
                    .chat_entries
                    .iter()
                    .chain(&list.group_chat_entries)
                    .collect();
                let on: Vec<_> = entries
                    .iter()
                    .filter_map(|e| mute_until_ms(e, now))
                    .collect();
                println!(
                    "getmute typed: {} entries, {} on now ({} without an end), {} ended",
                    entries.len(),
                    on.len(),
                    on.iter().filter(|u| **u == i64::MAX).count(),
                    entries.len() - on.len()
                );
            }
            Err(e) => println!("getmute typed: error {e}"),
        }
        if let Some(e) = first {
            let field = |k: &str| e.get(k).map_or_else(|| "absent".into(), kind);
            println!(
                "getmute entry: id {}, duration {}, startTime {}, systemTime {}, muteMode {}, advanced {}",
                field("id"),
                field("duration"),
                field("startTime"),
                field("systemTime"),
                field("muteMode"),
                field("advanced")
            );
        }
    }
    if let Some(v) = show(ctx, "hiddenconvers/get-all", &ListHidden).await {
        let threads = v.get("threads").and_then(Value::as_array);
        println!(
            "hiddenconvers/get-all: top keys [{}]; pin {}; {} hidden thread(s); thread keys [{}]",
            keys(&v),
            v.get("pin").map_or_else(|| "absent".into(), kind),
            threads.map_or(0, Vec::len),
            threads
                .and_then(|t| t.first())
                .map(keys)
                .unwrap_or_default()
        );
        if let Some(pin) = v.get("pin").and_then(Value::as_str) {
            let hex = pin.len() == 32 && pin.chars().all(|c| c.is_ascii_hexdigit());
            println!("hiddenconvers/get-all: pin is a 32-character hex string: {hex}");
        }
    }
    if let Some(v) = show(ctx, "alias/list/v2", &ListAliases::default()).await {
        let items = v.get("items").and_then(Value::as_array);
        if let Ok(list) = from_value_lenient::<AliasList>(v.clone()) {
            println!(
                "alias/list/v2 typed: {} usable nickname(s)",
                nicknames(&list.items).len()
            );
        }
        println!(
            "alias/list/v2: {} nickname(s); top keys [{}]; item keys [{}]",
            items.map_or(0, Vec::len),
            keys(&v),
            items.and_then(|i| i.first()).map(keys).unwrap_or_default()
        );
    }
    if let Some(v) = show(ctx, "group/inv-box/list", &ListGroupInvites::default()).await {
        let list = v.get("invitations").and_then(Value::as_array);
        println!(
            "group/inv-box/list: {} invitation(s), hasMore {}, total {}; top keys [{}]",
            list.map_or(0, Vec::len),
            v.get("hasMore").map_or_else(|| "absent".into(), kind),
            v.get("total").map_or_else(|| "absent".into(), kind),
            keys(&v)
        );
        if let Some(i) = list.and_then(|l| l.first()) {
            println!(
                "group/inv-box/list entry: keys [{}]; groupInfo keys [{}]; inviterInfo keys [{}]; expiredTs {}",
                keys(i),
                i.get("groupInfo").map(keys).unwrap_or_default(),
                i.get("inviterInfo").map(keys).unwrap_or_default(),
                i.get("expiredTs").map_or_else(|| "absent".into(), kind)
            );
        }
    }
    if let Some(v) = show(ctx, "last-read-contact-tab", &LastReadContactTab).await {
        println!(
            "last-read-contact-tab: keys [{}]; ts {}",
            keys(&v),
            v.get("ts").map_or_else(|| "absent".into(), kind)
        );
    }
    if let Some(v) = show(ctx, "recommendsv2/list", &ListRecommendations).await {
        match from_value_lenient::<zalo_client::api::contacts::Recommendations>(v.clone()) {
            Ok(list) => println!(
                "recommendsv2/list typed: {} request(s) received, {} not seen",
                list.received().len(),
                list.received()
                    .iter()
                    .filter(|d| d.is_seen_friend_req.as_i64().unwrap_or(0) == 0)
                    .count()
            ),
            Err(e) => println!("recommendsv2/list typed: error {e}"),
        }
        let items = v.get("recommItems").and_then(Value::as_array);
        let seen: Vec<String> = items
            .into_iter()
            .flatten()
            .filter(|x| x.pointer("/dataInfo/recommType").and_then(Value::as_i64) == Some(2))
            .filter_map(|x| x.pointer("/dataInfo/isSeenFriendReq"))
            .map(kind)
            .collect();
        println!(
            "recommendsv2/list: isSeenFriendReq of the {} request(s) received: [{}]",
            seen.len(),
            seen.join(",")
        );
        let any = items
            .and_then(|i| i.first())
            .and_then(|x| x.pointer("/dataInfo/isSeenFriendReq"));
        println!(
            "recommendsv2/list: isSeenFriendReq of the first item: {}",
            any.map_or_else(|| "absent".into(), kind)
        );
    }
    Ok(())
}
