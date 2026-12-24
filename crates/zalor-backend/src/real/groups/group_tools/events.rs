//! Polls, reminders and notes arriving as messages and controls.

use super::{
    Arc, ChatMessage, ControlEvent, ConvId, Live, PoisonError, PollId, ThreadKind, Timestamp,
    ToolCommand, ToolEvent, Topic, Transport, UserReminder, Value, api, group_reminder, load, map,
    refresh_poll, run, user_reminder,
};

// ---- realtime ----------------------------------------------------------------------------------

/// The poll id of a `group.poll` message (`content.params` is a JSON string with `pollId`).
pub(in crate::real) fn poll_id_of(m: &ChatMessage) -> Option<PollId> {
    if m.msg_type != "group.poll" {
        return None;
    }
    let params = m.content.get("params")?;
    let params: Value = match params {
        Value::String(s) => serde_json::from_str(s).ok()?,
        v => v.clone(),
    };
    match params.get("pollId")? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// A realtime message: a `group.poll` message refreshes its poll.
pub(in crate::real) fn on_message<T: Transport + 'static>(live: &Arc<Live<T>>, m: &ChatMessage) {
    if let Some(id) = poll_id_of(m) {
        let conv = map::conv_id(m.thread, &m.thread_id);
        let live = live.clone();
        tokio::spawn(async move { refresh_poll(&live, conv, id).await });
    }
}

/// Whether [`control`] handles `c`.
pub(in crate::real) fn handles(c: &ControlEvent) -> bool {
    match c.act_type.as_str() {
        "poll" => true,
        "oneone" => c.act.ends_with("_reminder11"),
        "group" => matches!(
            c.act.as_str(),
            "update_board"
                | "remove_board"
                | "update_topic"
                | "remove_topic"
                | "accept_remind"
                | "reject_remind"
                | "remind_topic"
        ),
        _ => false,
    }
}

pub(super) fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match v.get(*k)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// A topic from a control (`groupTopic` or `topic`), parsed leniently.
pub(super) fn topic_of(data: &Value) -> Option<Topic> {
    let t = data.get("groupTopic").or_else(|| data.get("topic"))?;
    zalo_client::api::from_value_lenient(t.clone()).ok()
}

/// A `group` / `oneone` / `poll` control (shapes from the PC bundle; unverified).
pub(in crate::real) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
    let me = live.uid.clone();
    let d = &c.data;
    match (c.act_type.as_str(), c.act.as_str()) {
        ("group", "update_board" | "update_topic") => {
            let (Some(group), Some(t)) = (str_of(d, &["groupId", "group_id"]), topic_of(d)) else {
                return reload_from(live, d);
            };
            let conv = map::conv_id(ThreadKind::Group, &group);
            if t.is_reminder() {
                let r = group_reminder(&t, &conv, &me);
                live.tools.watch(&r);
                live.tool(ToolEvent::ReminderUpdated(r));
            } else if t.kind == api::TOPIC_TEXT || t.kind == api::TOPIC_LINK {
                // The pin flag is not in the event; reload to keep it right.
                reload(live, conv);
            }
        }
        ("group", "remove_board" | "remove_topic") => {
            let Some(group) = str_of(d, &["groupId", "group_id"]) else {
                return;
            };
            let conv = map::conv_id(ThreadKind::Group, &group);
            match topic_of(d).map(|t| (t.id.to_string(), t.is_reminder())) {
                Some((id, true)) => {
                    live.tools.unwatch(&conv, &id);
                    live.tool(ToolEvent::ReminderRemoved { conv, id });
                }
                Some((id, false)) => live.tool(ToolEvent::NoteRemoved { conv, id }),
                None => reload(live, conv),
            }
        }
        ("group", "accept_remind" | "reject_remind") => {
            let (Some(group), Some(id)) = (
                str_of(d, &["groupId", "group_id"]),
                str_of(d, &["topicId", "eventId"]),
            ) else {
                return;
            };
            let conv = map::conv_id(ThreadKind::Group, &group);
            let live = live.clone();
            tokio::spawn(async move {
                run(live, ToolCommand::LoadReminderResponses { conv, id }).await;
            });
        }
        ("group", "remind_topic") => {
            let (Some(group), Some(id)) = (
                str_of(d, &["group_id", "groupId"]),
                str_of(d, &["topicId", "id"]),
            ) else {
                return;
            };
            let conv = map::conv_id(ThreadKind::Group, &group);
            remind(live, &conv, &id, d, c.ts);
        }
        ("oneone", act) => {
            let Some(peer) = str_of(d, &["toUid", "creatorUid"]).map(|to| {
                // The chat is with whoever is not us.
                if map::sender(&to, &me).as_str() == me {
                    str_of(d, &["creatorUid", "editorUid"]).unwrap_or(to)
                } else {
                    to
                }
            }) else {
                return;
            };
            let conv = map::conv_id(ThreadKind::User, &peer);
            let id = str_of(d, &["reminderId", "id"]).unwrap_or_default();
            match act {
                "remove_reminder11" => {
                    live.tools.unwatch(&conv, &id);
                    live.tool(ToolEvent::ReminderRemoved { conv, id });
                }
                "remind_reminder11" => remind(live, &conv, &id, d, c.ts),
                _ => match zalo_client::api::from_value_lenient::<UserReminder>(d.clone()) {
                    Ok(r) if !r.reminder_id.is_empty() => {
                        let r = user_reminder(&r, &conv, &me);
                        live.tools.watch(&r);
                        live.tool(ToolEvent::ReminderUpdated(r));
                    }
                    _ => reload(live, conv),
                },
            }
        }
        ("poll", _) => {
            let (Some(group), Some(id)) = (
                str_of(d, &["group_id", "groupId"]),
                str_of(d, &["pollId", "poll_id"]).and_then(|s| s.parse::<PollId>().ok()),
            ) else {
                return;
            };
            let conv = map::conv_id(ThreadKind::Group, &group);
            let live = live.clone();
            tokio::spawn(async move { refresh_poll(&live, conv, id).await });
        }
        _ => {}
    }
}

/// The server says a reminder is due: announce it unless the timer already did.
pub(super) fn remind<T: Transport + 'static>(
    live: &Arc<Live<T>>,
    conv: &ConvId,
    id: &str,
    data: &Value,
    ts: Option<i64>,
) {
    let known = live
        .tools
        .reminders
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(conv.clone(), id.to_owned()))
        .cloned();
    let at = ts.unwrap_or_else(|| map::now().millis());
    if !live.tools.first_fire(conv, id, at) {
        return;
    }
    let title = known
        .as_ref()
        .map(|r| r.title.clone())
        .or_else(|| str_of(data, &["msg", "title"]))
        .unwrap_or_default();
    let emoji = known.map(|r| r.emoji).unwrap_or_default();
    live.tool(ToolEvent::ReminderDue {
        conv: conv.clone(),
        id: id.to_owned(),
        title,
        emoji,
        at: Timestamp(at),
    });
}

pub(super) fn reload_from<T: Transport + 'static>(live: &Arc<Live<T>>, data: &Value) {
    if let Some(group) = str_of(data, &["groupId", "group_id"]) {
        reload(live, map::conv_id(ThreadKind::Group, &group));
    }
}

pub(super) fn reload<T: Transport + 'static>(live: &Arc<Live<T>>, conv: ConvId) {
    let live = live.clone();
    tokio::spawn(async move { load(&live, conv).await });
}
