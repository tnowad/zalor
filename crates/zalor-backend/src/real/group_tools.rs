//! Polls, reminders and board notes on the real client (`docs/re/group-tools.md`).
//!
//! | Command | Zalo call |
//! |---|---|
//! | `Load` (group) | `board/list` (polls, notes) + `board/listReminder` + `board/pin/list` (pin flags, shared with the pinned messages: `social::group_pinned_topics`) |
//! | `Load` (1-1) | `board/oneone/list` |
//! | `CreatePoll` | `poll/create`, then `board/pinv2` (type 3) when pinned, as PC does |
//! | `Vote` | `poll/vote` with the whole selection (empty = unvote) |
//! | `AddPollOption` | `poll/option/add` |
//! | `RefreshPoll` | `poll/detail` |
//! | `LockPoll` | `poll/end` |
//! | `SharePoll` | `poll/share` |
//! | `CreateReminder` / `EditReminder` / `RemoveReminder` (group) | `board/topic/createv2` / `updatev2` / `remove` |
//! | `CreateReminder` / `EditReminder` / `RemoveReminder` (1-1) | `board/oneone/create` / `update` / `remove` |
//! | `RespondReminder` | `board/topic/updateEventResponse` |
//! | `LoadReminderResponses` | `board/topic/listResponseEvent` |
//! | `CreateNote` / `EditNote` | `board/topic/createv2` / `updatev2` (type 0, no time) |
//!
//! Realtime: `group.poll` messages refresh their poll (`poll/detail`); the `group` controls
//! `update_board`, `remove_board`, `update_topic`, `remove_topic`, `accept_remind`,
//! `reject_remind` and `remind_topic`, the `oneone` controls `*_reminder11` and the `poll`
//! controls update the board. Reminders that are due fire [`ToolEvent::ReminderDue`] from a
//! local timer (and from the server's `remind_topic` / `remind_reminder11`), once per
//! occurrence.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use serde_json::Value;
use zalo_client::Transport;
use zalo_client::api::group_tools::{
    self as api, AddPollOptions, CreatePoll, CreateTopic, CreateUserReminder, GetPollDetail,
    ListBoard, ListGroupReminders, ListReminderResponses, ListUserReminders, LockPoll,
    NewPollOption, PinTopic, PollDetail, PollSettings, RemoveTopic, RemoveUserReminder,
    RespondReminder, Topic, TopicDraft, UpdateTopic, UpdateUserReminder, UserReminder,
    UserReminderDraft,
};
use zalo_client::api::{ApiCall, NumStr};
use zalo_realtime::{ChatMessage, ControlEvent, ThreadKind};
use zalor_model::group_tools::{
    Note, Poll, PollId, PollOption, Reminder, ReminderDraft, ReminderResponse, Repeat, weekday,
};
use zalor_model::{ClientEvent, ConvId, Timestamp, ToolCommand, ToolEvent, UserId};

use super::{Live, map};

/// How many board items `board/list` is asked for.
const BOARD_PAGE: i64 = 50;
/// How often the reminder timer looks for due reminders.
const TICK: Duration = Duration::from_secs(15);
/// A server push for an occurrence fired locally within this window is not shown again.
const DEDUPE_MS: i64 = 10 * 60 * 1000;

/// Reminders the timer watches, and the occurrences already announced.
#[derive(Default)]
pub(super) struct Tools {
    reminders: Mutex<HashMap<(ConvId, String), Reminder>>,
    fired: Mutex<HashMap<(ConvId, String), i64>>,
}

impl Tools {
    fn watch(&self, r: &Reminder) {
        self.reminders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((r.conv.clone(), r.id.clone()), r.clone());
    }

    fn unwatch(&self, conv: &ConvId, id: &str) {
        self.reminders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(conv.clone(), id.to_owned()));
    }

    fn replace_conv(&self, conv: &ConvId, list: &[Reminder]) {
        let mut map = self
            .reminders
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.retain(|(c, _), _| c != conv);
        for r in list {
            map.insert((conv.clone(), r.id.clone()), r.clone());
        }
    }

    /// Records that the occurrence at `at` was announced; `false` if it already was (within
    /// [`DEDUPE_MS`]).
    fn first_fire(&self, conv: &ConvId, id: &str, at: i64) -> bool {
        let mut fired = self.fired.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (conv.clone(), id.to_owned());
        if fired.get(&key).is_some_and(|t| (t - at).abs() < DEDUPE_MS) {
            return false;
        }
        fired.insert(key, at);
        true
    }

    /// The occurrences in `(from, to]`.
    fn due_between(&self, from: i64, to: i64, utc_offset_s: i32) -> Vec<(Reminder, i64)> {
        let map = self
            .reminders
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.values()
            .filter_map(|r| {
                let at = r.next(Timestamp(from + 1), utc_offset_s)?.millis();
                (at <= to).then(|| (r.clone(), at))
            })
            .collect()
    }
}

/// The local time zone's offset from UTC now, in seconds.
fn utc_offset_s() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

fn due_event(r: &Reminder, at: i64) -> ClientEvent {
    ClientEvent::GroupTools(ToolEvent::ReminderDue {
        conv: r.conv.clone(),
        id: r.id.clone(),
        title: r.title.clone(),
        emoji: r.emoji.clone(),
        at: Timestamp(at),
    })
}

/// Fires due reminders while the session lives (the app is open).
pub(super) fn spawn_timer<T: Transport + 'static>(live: &Arc<Live<T>>) {
    let weak: Weak<Live<T>> = Arc::downgrade(live);
    tokio::spawn(async move {
        let mut last = map::now().millis();
        loop {
            tokio::time::sleep(TICK).await;
            let Some(live) = weak.upgrade() else { break };
            let now = map::now().millis();
            for (r, at) in live.tools.due_between(last, now, utc_offset_s()) {
                if live.tools.first_fire(&r.conv, &r.id, at) {
                    log::info!("reminder due in {}", r.conv);
                    live.emit(due_event(&r, at));
                }
            }
            last = now;
        }
    });
}

fn user(id: &NumStr, me: &str) -> UserId {
    map::sender(id.as_str(), me)
}

fn ts(ms: i64) -> Timestamp {
    Timestamp(ms)
}

fn poll_option(o: &api::PollOption, me: &str) -> PollOption {
    PollOption {
        id: o.option_id,
        content: o.content.clone(),
        votes: u32::try_from(o.votes.max(0)).unwrap_or(u32::MAX),
        voted: o.voted,
        voters: o.voters.iter().map(|v| user(v, me)).collect(),
    }
}

fn poll(p: &PollDetail, conv: &ConvId, me: &str) -> Poll {
    Poll {
        id: p.poll_id,
        conv: conv.clone(),
        creator: user(&p.creator, me),
        question: p.question.clone(),
        options: p.options.iter().map(|o| poll_option(o, me)).collect(),
        multi: p.allow_multi_choices,
        allow_add: p.allow_add_new_option,
        anonymous: p.is_anonymous,
        hide_results: p.is_hide_vote_preview,
        closed: p.closed,
        deadline: (p.expired_time > 0).then(|| ts(p.expired_time)),
        created: ts(p.created_time),
        joined: p.joined || p.options.iter().any(|o| o.voted),
        voter_count: u32::try_from(p.num_vote.max(0)).unwrap_or(u32::MAX),
    }
}

/// The first rule of `repeatRule` or `repeatData`: a list, a JSON list in a string, or one rule.
fn first_rule(extra: &serde_json::Map<String, Value>) -> String {
    fn rule(v: &Value) -> Option<String> {
        match v {
            Value::Array(a) => a.iter().find_map(rule),
            Value::String(s) if s.starts_with("RRULE:") => Some(s.clone()),
            Value::String(s) => serde_json::from_str::<Vec<String>>(s)
                .ok()?
                .into_iter()
                .find(|r| r.starts_with("RRULE:")),
            _ => None,
        }
    }
    ["repeatRule", "repeatData"]
        .iter()
        .find_map(|k| rule(extra.get(*k)?))
        .unwrap_or_default()
}

/// How a reminder repeats, from its number and rule.
fn repeat_of(repeat: i64, start: i64, extra: &serde_json::Map<String, Value>) -> Repeat {
    Repeat::from_rule(
        repeat,
        &first_rule(extra),
        weekday(ts(start), utc_offset_s()),
    )
}

/// `onlyMe` in the topic's params or beside them.
fn only_me(
    params: &serde_json::Map<String, Value>,
    extra: &serde_json::Map<String, Value>,
) -> bool {
    [params, extra].iter().any(|m| {
        m.get("onlyMe")
            .is_some_and(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true))
    })
}

fn group_reminder(t: &Topic, conv: &ConvId, me: &str) -> Reminder {
    let resp = t.response_mem.clone().unwrap_or_default();
    Reminder {
        id: t.id.to_string(),
        conv: conv.clone(),
        creator: user(&t.creator_id, me),
        title: t.title().to_owned(),
        emoji: t.emoji.clone(),
        color: t.color,
        start: ts(t.start_time),
        repeat: repeat_of(t.repeat, t.start_time, &t.extra),
        only_me: only_me(&t.params.extra, &t.extra),
        accepted: u32::try_from(resp.accept_member.max(0)).unwrap_or(0),
        declined: u32::try_from(resp.reject_member.max(0)).unwrap_or(0),
        my_response: ReminderResponse::from_wire(resp.my_resp),
    }
}

fn user_reminder(r: &UserReminder, conv: &ConvId, me: &str) -> Reminder {
    Reminder {
        id: r.reminder_id.to_string(),
        conv: conv.clone(),
        creator: user(&r.creator_uid, me),
        title: r.params.title.clone(),
        emoji: r.emoji.clone(),
        color: r.color,
        start: ts(r.start_time),
        repeat: repeat_of(r.repeat, r.start_time, &r.extra),
        only_me: only_me(&r.params.extra, &r.extra),
        ..Reminder::default()
    }
}

fn note(t: &Topic, conv: &ConvId, me: &str, pinned: bool) -> Note {
    Note {
        id: t.id.to_string(),
        conv: conv.clone(),
        title: t.title().to_owned(),
        creator: user(&t.creator_id, me),
        editor: user(&t.editor_id, me),
        created: ts(t.create_time),
        edited: ts(t.edit_time.max(t.create_time)),
        pinned,
    }
}

fn reminder_draft_topic(d: &ReminderDraft) -> TopicDraft {
    let emoji = if d.emoji.is_empty() { "⏰" } else { &d.emoji };
    TopicDraft::reminder(&d.title, emoji, d.at.millis(), d.repeat.to_wire())
        .with_rule(&d.repeat.rule(), d.only_me)
}

fn user_draft(uid: &str, d: &ReminderDraft) -> UserReminderDraft {
    UserReminderDraft {
        to_uid: uid.to_owned(),
        color: api::REMINDER_COLOR,
        emoji: if d.emoji.is_empty() {
            "⏰".to_owned()
        } else {
            d.emoji.clone()
        },
        start_time: d.at.millis(),
        title: d.title.clone(),
        repeat: d.repeat.to_wire(),
        rule: d.repeat.rule(),
        only_me: d.only_me,
    }
}

impl<T: Transport + 'static> Live<T> {
    fn tool(&self, event: ToolEvent) {
        self.emit(ClientEvent::GroupTools(event));
    }

    fn tool_error(&self, what: &str, e: &zalo_client::Error) {
        log::warn!("{what} failed: {e}");
        self.emit(ClientEvent::Error {
            message: format!("Could not {what}: {e}"),
        });
    }

    async fn call<C: ApiCall>(&self, call: &C) -> zalo_client::Result<C::Response> {
        self.api.call_api(call, &self.codec).await
    }
}

/// Runs one [`ToolCommand`] in its own task.
pub(super) fn command<T: Transport + 'static>(live: Arc<Live<T>>, command: ToolCommand) {
    tokio::spawn(run(live, command));
}

fn not_group<T: Transport + 'static>(live: &Live<T>, what: &str) {
    live.emit(ClientEvent::Error {
        message: format!("{what} are only available in groups."),
    });
}

#[allow(clippy::too_many_lines)] // one arm per command
async fn run<T: Transport + 'static>(live: Arc<Live<T>>, command: ToolCommand) {
    let me = live.uid.clone();
    match command {
        ToolCommand::Load { conv } => load(&live, conv).await,
        ToolCommand::CreatePoll { conv, draft } => {
            let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
                return not_group(&live, "Polls");
            };
            let settings = PollSettings {
                question: draft.question,
                options: draft.options,
                allow_multi_choices: draft.multi,
                allow_add_new_option: draft.allow_add,
                hide_vote_preview: draft.hide_results,
                is_anonymous: draft.anonymous,
                expired_time: draft.deadline.map_or(0, Timestamp::millis),
                pin: draft.pin,
            };
            match live.call(&CreatePoll::new(group, settings)).await {
                Ok(p) if p.poll_id != 0 => {
                    live.tool(ToolEvent::PollUpdated(poll(&p, &conv, &me)));
                    if draft.pin {
                        let pin = PinTopic {
                            group_id: group.to_owned(),
                            topic_id: p.poll_id.to_string(),
                            kind: api::TOPIC_POLL,
                        };
                        if let Err(e) = live.api.call_api_raw(&pin, &live.codec).await {
                            live.tool_error("pin the poll", &e);
                        }
                    }
                }
                Ok(_) => load(&live, conv).await,
                Err(e) => live.tool_error("create the poll", &e),
            }
        }
        ToolCommand::Vote {
            conv,
            poll: id,
            options,
        } => {
            let call = api::VotePoll {
                poll_id: id,
                option_ids: options,
            };
            match live.call(&call).await {
                Ok(r) if !r.options.is_empty() => live.tool(ToolEvent::PollOptions {
                    conv,
                    poll: id,
                    options: r.options.iter().map(|o| poll_option(o, &me)).collect(),
                }),
                Ok(_) => refresh_poll(&live, conv, id).await,
                Err(e) => {
                    live.tool_error("vote", &e);
                    refresh_poll(&live, conv, id).await;
                }
            }
        }
        ToolCommand::AddPollOption {
            conv,
            poll: id,
            text,
            vote,
            keep,
        } => {
            let call = AddPollOptions {
                poll_id: id,
                new_options: vec![NewPollOption {
                    voted: vote,
                    content: text,
                }],
                voted_option_ids: keep,
            };
            match live.call(&call).await {
                Ok(r) if !r.options.is_empty() => live.tool(ToolEvent::PollOptions {
                    conv,
                    poll: id,
                    options: r.options.iter().map(|o| poll_option(o, &me)).collect(),
                }),
                Ok(_) => refresh_poll(&live, conv, id).await,
                Err(e) => live.tool_error("add the option", &e),
            }
        }
        ToolCommand::RefreshPoll { conv, poll: id } => refresh_poll(&live, conv, id).await,
        ToolCommand::LockPoll { conv, poll: id } => {
            match live
                .api
                .call_api_raw(&LockPoll { poll_id: id }, &live.codec)
                .await
            {
                Ok(_) => live.tool(ToolEvent::PollClosed { conv, poll: id }),
                Err(e) => live.tool_error("lock the poll", &e),
            }
        }
        ToolCommand::SharePoll { conv: _, poll: id } => {
            let call = api::SharePoll { poll_id: id };
            // The chat gets the poll's message from the server.
            if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
                live.tool_error("send the poll to the group", &e);
            }
        }
        ToolCommand::CreateReminder { conv, draft } => match map::parse_conv(&conv) {
            Some((ThreadKind::Group, group)) => {
                let call = CreateTopic::new(group, reminder_draft_topic(&draft));
                match live.call(&call).await {
                    Ok(t) if !t.id.is_empty() => {
                        let r = group_reminder(&t, &conv, &me);
                        live.tools.watch(&r);
                        live.tool(ToolEvent::ReminderUpdated(r));
                    }
                    Ok(_) => load(&live, conv).await,
                    Err(e) => live.tool_error("create the reminder", &e),
                }
            }
            Some((ThreadKind::User, uid)) => {
                let call = CreateUserReminder {
                    draft: user_draft(uid, &draft),
                    creator_uid: me.clone(),
                    src: api::SRC_CHAT_BAR,
                };
                match live.call(&call).await {
                    Ok(r) if !r.reminder_id.is_empty() => {
                        let r = user_reminder(&r, &conv, &me);
                        live.tools.watch(&r);
                        live.tool(ToolEvent::ReminderUpdated(r));
                    }
                    Ok(_) => load(&live, conv).await,
                    Err(e) => live.tool_error("create the reminder", &e),
                }
            }
            None => {}
        },
        ToolCommand::EditReminder {
            conv,
            id,
            creator,
            draft,
        } => {
            let result = match map::parse_conv(&conv) {
                Some((ThreadKind::Group, group)) => {
                    let mut topic = reminder_draft_topic(&draft);
                    topic.pin_act = api::PIN_KEEP;
                    let call = UpdateTopic {
                        group_id: group.to_owned(),
                        topic_id: id.clone(),
                        draft: topic,
                    };
                    live.call(&call)
                        .await
                        .map(|t| (!t.id.is_empty()).then(|| group_reminder(&t, &conv, &me)))
                }
                Some((ThreadKind::User, uid)) => {
                    let creator = if creator.as_str() == me {
                        me.clone()
                    } else {
                        creator.to_string()
                    };
                    let call = UpdateUserReminder {
                        reminder_id: id.clone(),
                        creator_uid: creator,
                        draft: user_draft(uid, &draft),
                    };
                    live.call(&call)
                        .await
                        .map(|r| (!r.reminder_id.is_empty()).then(|| user_reminder(&r, &conv, &me)))
                }
                None => return,
            };
            match result {
                Ok(Some(r)) => {
                    live.tools.watch(&r);
                    live.tool(ToolEvent::ReminderUpdated(r));
                }
                Ok(None) => load(&live, conv).await,
                Err(e) => live.tool_error("save the reminder", &e),
            }
        }
        ToolCommand::RemoveReminder { conv, id } => {
            let result = match map::parse_conv(&conv) {
                Some((ThreadKind::Group, group)) => {
                    let call = RemoveTopic {
                        group_id: group.to_owned(),
                        topic_id: id.clone(),
                    };
                    live.api.call_api_raw(&call, &live.codec).await
                }
                Some((ThreadKind::User, uid)) => {
                    let call = RemoveUserReminder {
                        uid: uid.to_owned(),
                        reminder_id: id.clone(),
                    };
                    live.api.call_api_raw(&call, &live.codec).await
                }
                None => return,
            };
            match result {
                Ok(_) => {
                    live.tools.unwatch(&conv, &id);
                    live.tool(ToolEvent::ReminderRemoved { conv, id });
                }
                Err(e) => {
                    live.tool_error("delete the reminder", &e);
                    load(&live, conv).await;
                }
            }
        }
        ToolCommand::RespondReminder { conv, id, accept } => {
            let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
                return;
            };
            let call = RespondReminder {
                group_id: group.to_owned(),
                response: if accept {
                    api::EVENT_ACCEPT
                } else {
                    api::EVENT_REJECT
                },
                event_id: id,
            };
            if let Err(e) = live.api.call_api_raw(&call, &live.codec).await {
                live.tool_error("answer the reminder", &e);
                load(&live, conv).await;
            }
        }
        ToolCommand::LoadReminderResponses { conv, id } => {
            let call = ListReminderResponses {
                event_id: id.clone(),
            };
            match live.call(&call).await {
                Ok(r) => live.tool(ToolEvent::ReminderResponses {
                    conv,
                    id,
                    accepted: r.accept_member.iter().map(|u| user(u, &me)).collect(),
                    declined: r.reject_member.iter().map(|u| user(u, &me)).collect(),
                }),
                Err(e) => log::warn!("listResponseEvent failed: {e}"),
            }
        }
        ToolCommand::CreateNote { conv, text, pin } => {
            let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
                return not_group(&live, "Notes");
            };
            match live
                .call(&CreateTopic::new(group, TopicDraft::note(text, pin)))
                .await
            {
                Ok(t) if !t.id.is_empty() => {
                    live.tool(ToolEvent::NoteUpdated(note(&t, &conv, &me, pin)));
                }
                Ok(_) => load(&live, conv).await,
                Err(e) => live.tool_error("create the note", &e),
            }
        }
        ToolCommand::EditNote {
            conv,
            id,
            text,
            pin,
        } => {
            let Some((ThreadKind::Group, group)) = map::parse_conv(&conv) else {
                return not_group(&live, "Notes");
            };
            let mut draft = TopicDraft::note(text, false);
            draft.pin_act = match pin {
                Some(true) => api::PIN_YES,
                Some(false) => api::PIN_NONE,
                None => api::PIN_KEEP,
            };
            let call = UpdateTopic {
                group_id: group.to_owned(),
                topic_id: id,
                draft,
            };
            match live.call(&call).await {
                Ok(t) if !t.id.is_empty() && pin.is_some() => {
                    live.tool(ToolEvent::NoteUpdated(note(
                        &t,
                        &conv,
                        &me,
                        pin == Some(true),
                    )));
                }
                Ok(_) => load(&live, conv).await,
                Err(e) => live.tool_error("save the note", &e),
            }
        }
    }
}

async fn refresh_poll<T: Transport + 'static>(live: &Arc<Live<T>>, conv: ConvId, id: PollId) {
    match live.call(&GetPollDetail { poll_id: id }).await {
        Ok(p) if p.poll_id != 0 => live.tool(ToolEvent::PollUpdated(poll(&p, &conv, &live.uid))),
        Ok(_) => {}
        Err(e) => log::warn!("poll/detail failed: {e}"),
    }
}

async fn load<T: Transport + 'static>(live: &Arc<Live<T>>, conv: ConvId) {
    let me = live.uid.clone();
    match map::parse_conv(&conv) {
        Some((ThreadKind::Group, group)) => {
            let board = live.call(&ListBoard::first(group, BOARD_PAGE)).await;
            let reminders = match live.call(&ListGroupReminders::new(group)).await {
                Ok(list) => Ok(list.into_inner()),
                Err(e) if api::is_empty_list(&e) => Ok(Vec::new()),
                Err(e) => Err(e),
            };
            // Shared with the pinned messages loading on the same open (one board/pin/list).
            let pins = super::social::group_pinned_topics(live, &conv)
                .await
                .unwrap_or_default();
            let (polls, notes, reason) = match board {
                Ok(list) => {
                    let c = list.contents();
                    let polls = c.polls.iter().map(|p| poll(p, &conv, &me)).collect();
                    let notes = c
                        .notes
                        .iter()
                        .filter(|t| !t.is_reminder())
                        .map(|t| {
                            let pinned = pins.contains(&t.id.to_string());
                            note(t, &conv, &me, pinned)
                        })
                        .collect();
                    (Some(polls), Some(notes), None)
                }
                Err(e) => (None, None, Some(e.to_string())),
            };
            let reminders = match reminders {
                Ok(list) => {
                    let list: Vec<Reminder> = list
                        .iter()
                        .filter(|t| t.is_reminder())
                        .map(|t| group_reminder(t, &conv, &me))
                        .collect();
                    live.tools.replace_conv(&conv, &list);
                    Some(list)
                }
                Err(e) => {
                    log::warn!("listReminder failed: {e}");
                    None
                }
            };
            if let (Some(reason), None) = (&reason, &reminders) {
                live.tool(ToolEvent::LoadFailed {
                    conv,
                    reason: reason.clone(),
                });
                return;
            }
            live.tool(ToolEvent::Loaded {
                conv,
                polls,
                reminders,
                notes,
            });
        }
        Some((ThreadKind::User, uid)) => match live.call(&ListUserReminders::new(uid)).await {
            Ok(list) => {
                let list: Vec<Reminder> =
                    list.iter().map(|r| user_reminder(r, &conv, &me)).collect();
                live.tools.replace_conv(&conv, &list);
                live.tool(ToolEvent::Loaded {
                    conv,
                    polls: None,
                    reminders: Some(list),
                    notes: None,
                });
            }
            Err(e) if api::is_empty_list(&e) => live.tool(ToolEvent::Loaded {
                conv,
                polls: None,
                reminders: Some(Vec::new()),
                notes: None,
            }),
            Err(e) => live.tool(ToolEvent::LoadFailed {
                conv,
                reason: e.to_string(),
            }),
        },
        None => {}
    }
}

// ---- realtime ----------------------------------------------------------------------------------

/// The poll id of a `group.poll` message (`content.params` is a JSON string with `pollId`).
pub(super) fn poll_id_of(m: &ChatMessage) -> Option<PollId> {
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
pub(super) fn on_message<T: Transport + 'static>(live: &Arc<Live<T>>, m: &ChatMessage) {
    if let Some(id) = poll_id_of(m) {
        let conv = map::conv_id(m.thread, &m.thread_id);
        let live = live.clone();
        tokio::spawn(async move { refresh_poll(&live, conv, id).await });
    }
}

/// Whether [`control`] handles `c`.
pub(super) fn handles(c: &ControlEvent) -> bool {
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

fn str_of(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match v.get(*k)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// A topic from a control (`groupTopic` or `topic`), parsed leniently.
fn topic_of(data: &Value) -> Option<Topic> {
    let t = data.get("groupTopic").or_else(|| data.get("topic"))?;
    zalo_client::api::from_value_lenient(t.clone()).ok()
}

/// A `group` / `oneone` / `poll` control (shapes from the PC bundle; unverified).
pub(super) fn control<T: Transport + 'static>(live: &Arc<Live<T>>, c: &ControlEvent) {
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
fn remind<T: Transport + 'static>(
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

fn reload_from<T: Transport + 'static>(live: &Arc<Live<T>>, data: &Value) {
    if let Some(group) = str_of(data, &["groupId", "group_id"]) {
        reload(live, map::conv_id(ThreadKind::Group, &group));
    }
}

fn reload<T: Transport + 'static>(live: &Arc<Live<T>>, conv: ConvId) {
    let live = live.clone();
    tokio::spawn(async move { load(&live, conv).await });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn reminder(id: &str, start: i64, repeat: Repeat) -> Reminder {
        Reminder {
            id: id.into(),
            conv: ConvId::new("g:1"),
            start: Timestamp(start),
            repeat,
            ..Reminder::default()
        }
    }

    #[test]
    fn timer_finds_occurrences_in_the_window() {
        let tools = Tools::default();
        tools.watch(&reminder("once", 1_000, Repeat::None));
        tools.watch(&reminder("daily", 1_000 - 86_400_000, Repeat::Daily));
        tools.watch(&reminder("later", 5_000, Repeat::None));
        let mut due: Vec<_> = tools
            .due_between(500, 2_000, 0)
            .into_iter()
            .map(|(r, at)| (r.id, at))
            .collect();
        due.sort();
        assert_eq!(
            due,
            [("daily".to_owned(), 1_000), ("once".to_owned(), 1_000)]
        );
        assert!(tools.due_between(1_000, 2_000, 0).is_empty());
        let conv = ConvId::new("g:1");
        assert!(tools.first_fire(&conv, "once", 1_000));
        assert!(!tools.first_fire(&conv, "once", 1_500));
        tools.replace_conv(&conv, &[]);
        assert!(tools.due_between(500, 2_000, 0).is_empty());
    }

    #[test]
    fn poll_messages_carry_their_id() {
        let mut m = ChatMessage {
            thread: ThreadKind::Group,
            thread_id: "1".into(),
            msg_id: "2".into(),
            cli_msg_id: String::new(),
            real_msg_id: None,
            action_id: None,
            msg_type: "group.poll".into(),
            uid_from: "3".into(),
            id_to: "1".into(),
            user_id: None,
            display_name: None,
            ts: None,
            status: None,
            ttl: None,
            notify: None,
            is_self: false,
            content: json!({"action": "vote", "params": "{\"pollId\":42,\"question\":\"Q\"}"}),
            property_ext: None,
            params_ext: None,
            raw: Value::Null,
        };
        assert_eq!(poll_id_of(&m), Some(42));
        m.msg_type = "webchat".into();
        assert_eq!(poll_id_of(&m), None);
    }

    #[test]
    fn maps_api_shapes() {
        let me = "100";
        let conv = ConvId::new("g:9");
        let p: PollDetail = zalo_client::api::from_value_lenient(json!({
            "poll_id": 5, "creator": "0", "question": "Q", "expired_time": 0,
            "num_vote": 2, "options": [{"option_id": 1, "content": "A", "votes": 2,
            "voted": true, "voters": ["100", "7"]}]
        }))
        .unwrap();
        let p = poll(&p, &conv, me);
        assert_eq!(p.creator.as_str(), "100");
        assert!(p.joined && p.deadline.is_none());
        assert_eq!(p.results().voters, 2);
        let t: Topic = zalo_client::api::from_value_lenient(json!({
            "id": "8", "startTime": 1_700_000_000_000_i64, "repeat": 3, "emoji": "⏰",
            "params": "{\"title\":\"Họp\"}", "creatorId": "7",
            "responseMem": {"acceptMember": 1, "rejectMember": 0, "myResp": 2}
        }))
        .unwrap();
        let r = group_reminder(&t, &conv, me);
        assert_eq!(r.repeat, Repeat::Monthly);
        assert_eq!(r.my_response, ReminderResponse::Declined);
        assert_eq!(r.title, "Họp");
    }
}
