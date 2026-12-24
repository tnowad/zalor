//! Messages deleted on another device ("delete for me" there), from the realtime stream.
//!
//! The official client has no control `act` for it. The delete arrives as a *chat message* of
//! `msgType` `chat.delete` (the same type the phone sync carries as type 33), whose `content` is
//! an array of `{uidTo, uidFrom, destId, globalDelMsgId, clientDelMsgId, type, actionType,
//! msgDelTime}` (PC `preProcessChatMsgs`, the `chat.delete` case of the message reducer, which
//! feeds `_processDeleteMessages`). `docs/re/message-actions.md` §2 has the reading.
//!
//! - `type` 1 or 3: delete the one message `globalDelMsgId` (of the conversation `uidTo`, or the
//!   other end for a person);
//! - `type` 2 or 4: delete the whole conversation up to that message (not mapped: zalor has no
//!   event for a conversation that another device deleted, and the list reloads on the next
//!   sign-in);
//! - `actionType` 1: "delete for everyone" by an admin; the PC keeps a line saying so, which is
//!   zalor's recalled line.

use serde_json::Value;
use zalo_realtime::{ChatMessage, ThreadKind};
use zalor_model::{ClientEvent, ConvId, MsgId};

use super::map;

/// Whether `m` is a delete notice rather than a message to show.
pub(in crate::real) fn is_delete(m: &ChatMessage) -> bool {
    m.msg_type == "chat.delete"
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

/// The model events of `m` for this device, its ids mapped through what `live` knows.
pub(in crate::real) fn events_for<T: zalo_client::Transport + 'static>(
    live: &super::Live<T>,
    m: &ChatMessage,
) -> Vec<ClientEvent> {
    let known = live.known();
    events(m, &live.uid, |conv, global, client| {
        known.local_id(conv, global, client)
    })
}

/// The model events a `chat.delete` message stands for. `local` maps the id another device
/// names (`globalDelMsgId`, `clientDelMsgId`) to the one this device knows: the copies of an E2EE
/// message have a `msgId` per device and share `realMsgId` and `cliMsgId` (PC deletes by
/// `msgId`, then `cliMsgId`).
pub(in crate::real) fn events(
    m: &ChatMessage,
    self_uid: &str,
    local: impl Fn(&ConvId, &str, Option<&str>) -> Option<String>,
) -> Vec<ClientEvent> {
    let content = match &m.content {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let items = match &content {
        Value::Array(items) => items.clone(),
        Value::Object(_) => vec![content.clone()],
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for item in &items {
        let kind = int(item.get("type")).unwrap_or(1);
        if !matches!(kind, 1 | 3) {
            log::debug!("a conversation delete from another device is not applied (type {kind})");
            continue;
        }
        let Some(msg) = text(item.get("globalDelMsgId")).filter(|id| id != "0" && id != "-1")
        else {
            continue;
        };
        let to = text(item.get("uidTo"));
        let from = text(item.get("uidFrom"));
        let conv = match m.thread {
            ThreadKind::Group => to.unwrap_or_else(|| m.thread_id.clone()),
            ThreadKind::User => match (to, from) {
                (Some(to), Some(from)) => {
                    if to == self_uid || to == "0" {
                        from
                    } else {
                        to
                    }
                }
                _ => m.thread_id.clone(),
            },
        };
        let conv = map::conv_id(m.thread, &conv);
        let client = text(item.get("clientDelMsgId"));
        let msg = MsgId::new(local(&conv, &msg, client.as_deref()).unwrap_or(msg));
        out.push(if int(item.get("actionType")) == Some(1) {
            ClientEvent::MessageRecalled { conv, msg }
        } else {
            ClientEvent::MessageDeleted { conv, msg }
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use zalo_realtime::{RealtimeEvent, classify};

    use super::*;

    fn none(_: &ConvId, _: &str, _: Option<&str>) -> Option<String> {
        None
    }

    #[test]
    fn ids_another_device_names_are_mapped_to_this_devices() {
        // An E2EE copy: the other device names the real id; this one knows its own copy.
        let m = message(
            ThreadKind::User,
            "5",
            json!([{"uidTo": "5", "uidFrom": "me", "globalDelMsgId": "900", "clientDelMsgId": "7",
                "type": 1}]),
        );
        let local = |_: &ConvId, global: &str, client: Option<&str>| {
            (global == "900" && client == Some("7")).then(|| "901".to_owned())
        };
        assert_eq!(
            events(&m, "me", local),
            vec![ClientEvent::MessageDeleted {
                conv: map::conv_id(ThreadKind::User, "5"),
                msg: MsgId::new("901"),
            }]
        );
    }

    fn message(thread: ThreadKind, thread_id: &str, content: Value) -> ChatMessage {
        ChatMessage {
            thread,
            thread_id: thread_id.to_owned(),
            msg_id: "9".into(),
            cli_msg_id: "9".into(),
            real_msg_id: None,
            action_id: None,
            msg_type: "chat.delete".into(),
            uid_from: "1".into(),
            id_to: "2".into(),
            user_id: None,
            display_name: None,
            ts: Some(1),
            status: None,
            ttl: None,
            notify: None,
            is_self: false,
            content,
            property_ext: None,
            params_ext: None,
            raw: Value::Null,
        }
    }

    #[test]
    fn a_delete_in_a_group_names_the_group() {
        let m = message(
            ThreadKind::Group,
            "77",
            json!([{"uidTo": "77", "uidFrom": "5", "globalDelMsgId": "123", "clientDelMsgId": "9",
                "type": 1, "actionType": 0}]),
        );
        assert_eq!(
            events(&m, "me", none),
            vec![ClientEvent::MessageDeleted {
                conv: map::conv_id(ThreadKind::Group, "77"),
                msg: MsgId::new("123"),
            }]
        );
    }

    #[test]
    fn a_delete_in_a_chat_names_the_other_end() {
        // Sent to me: the chat is with the sender.
        let to_me = message(
            ThreadKind::User,
            "5",
            json!([{"uidTo": "me", "uidFrom": "5", "globalDelMsgId": 124, "type": 3}]),
        );
        let conv = map::conv_id(ThreadKind::User, "5");
        assert_eq!(
            events(&to_me, "me", none),
            vec![ClientEvent::MessageDeleted {
                conv: conv.clone(),
                msg: MsgId::new("124")
            }]
        );
        // Sent by me: the chat is with the receiver.
        let from_me = message(
            ThreadKind::User,
            "5",
            json!([{"uidTo": "5", "uidFrom": "me", "globalDelMsgId": "125", "type": 1}]),
        );
        assert_eq!(
            events(&from_me, "me", none),
            vec![ClientEvent::MessageDeleted {
                conv,
                msg: MsgId::new("125")
            }]
        );
    }

    #[test]
    fn a_delete_for_everyone_is_a_recall_and_a_json_string_is_read() {
        let m = message(
            ThreadKind::Group,
            "77",
            Value::String(
                json!([{"uidTo": "77", "globalDelMsgId": "9", "type": 1, "actionType": 1}])
                    .to_string(),
            ),
        );
        assert!(matches!(
            events(&m, "me", none).as_slice(),
            [ClientEvent::MessageRecalled { .. }]
        ));
    }

    #[test]
    fn conversation_deletes_and_empty_ids_are_left_alone() {
        let m = message(
            ThreadKind::User,
            "5",
            json!([
                {"uidTo": "5", "globalDelMsgId": "1", "type": 2},
                {"uidTo": "5", "globalDelMsgId": "0", "type": 1},
                {"uidTo": "5", "type": 1}
            ]),
        );
        assert!(events(&m, "me", none).is_empty());
    }

    #[test]
    fn the_wire_message_is_recognised() {
        // A 521 frame body with a `chat.delete` message decodes to a chat message of that type.
        let body = json!({"groupMsgs": [{"msgId": "1", "cliMsgId": "1", "uidFrom": "5",
            "idTo": "77", "msgType": "chat.delete", "ts": "1",
            "content": [{"uidTo": "77", "globalDelMsgId": "42", "type": 1}]}]});
        let events_in = classify(521, 0, body);
        let Some(RealtimeEvent::Message(m)) = events_in.into_iter().next() else {
            panic!("a message event");
        };
        assert!(is_delete(&m));
        assert_eq!(events(&m, "me", none).len(), 1);
    }
}
