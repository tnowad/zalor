//! Group call chat lines, handed to the call task so the group can be joined from its banner
//! (`docs/re/calls.md` §10.8).

use std::collections::HashMap;
use std::sync::OnceLock;

use tokio::sync::mpsc::WeakUnboundedSender;
use zalo_call::group_call::GroupCard;
use zalo_call::signal::CallKind;
use zalo_client::api::GroupMsg;

use super::call::{CallInput, GroupInput};

/// The call task, held weakly so that signing out still closes its channel.
pub(in crate::real) type CallTask = OnceLock<WeakUnboundedSender<CallInput>>;

/// A call whose chat line is older than this is not offered.
const MAX_AGE_MS: i64 = 2 * 60 * 60 * 1000;

/// What the call lines among `msgs` of group `group_id` say now: the newest line of each call
/// wins, and old lines say nothing.
pub(in crate::real) fn inputs(
    me: &str,
    group_id: &str,
    msgs: &[GroupMsg],
    now_ms: i64,
) -> Vec<GroupInput> {
    let mut newest = HashMap::new();
    for g in msgs {
        if g.msg_type != "chat.recommended" {
            continue;
        }
        let ts: i64 = g.ts.as_str().parse().unwrap_or(0);
        if now_ms.saturating_sub(ts) > MAX_AGE_MS {
            continue;
        }
        let Some(card) = zalo_client::group_call_card::parse(&g.content) else {
            continue;
        };
        let entry = newest.entry(card.call_id).or_insert((ts, card.clone()));
        if ts >= entry.0 {
            *entry = (ts, card);
        }
    }
    newest
        .into_values()
        .map(|(_, card)| {
            if card.ongoing {
                GroupInput::Card(GroupCard {
                    call_id: card.call_id,
                    host_call: card.host_call,
                    group_id: group_id.to_owned(),
                    group_name: String::new(),
                    kind: if card.video {
                        CallKind::Video
                    } else {
                        CallKind::Voice
                    },
                    me: me.to_owned(),
                    data: card.data,
                })
            } else {
                GroupInput::CardEnded {
                    call_id: card.call_id,
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(ts: i64, kind: i64, call_id: u32) -> GroupMsg {
        serde_json::from_value(json!({
            "msgType": "chat.recommended",
            "ts": ts.to_string(),
            "content": {
                "action": "recommened.groupcall",
                "params": json!({"type": kind, "callId": call_id, "hostId": 9}).to_string(),
            },
        }))
        .unwrap()
    }

    #[test]
    fn the_newest_line_of_a_call_wins_and_old_lines_are_ignored() {
        let now = 10 * MAX_AGE_MS;
        let got = inputs("1", "7", &[line(now - 10, 1, 5), line(now - 20, 0, 5)], now);
        assert!(
            matches!(got[..], [GroupInput::CardEnded { call_id: 5 }]),
            "{got:?}"
        );
        let got = inputs("1", "7", &[line(now - 10, 0, 6)], now);
        assert!(
            matches!(&got[..], [GroupInput::Card(c)] if c.call_id == 6 && c.group_id == "7"),
            "{got:?}"
        );
        assert!(inputs("1", "7", &[line(now - MAX_AGE_MS - 1, 0, 6)], now).is_empty());
    }
}
