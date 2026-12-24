//! Polls, reminders and notes: between the wire and the model.

use super::{
    ConvId, Note, NumStr, Poll, PollDetail, PollOption, Reminder, ReminderDraft, ReminderResponse,
    Repeat, Timestamp, Topic, TopicDraft, UserId, UserReminder, UserReminderDraft, Value, api, map,
    utc_offset_s, weekday,
};

pub(super) fn user(id: &NumStr, me: &str) -> UserId {
    map::sender(id.as_str(), me)
}

pub(super) fn ts(ms: i64) -> Timestamp {
    Timestamp(ms)
}

pub(super) fn poll_option(o: &api::PollOption, me: &str) -> PollOption {
    PollOption {
        id: o.option_id,
        content: o.content.clone(),
        votes: u32::try_from(o.votes.max(0)).unwrap_or(u32::MAX),
        voted: o.voted,
        voters: o.voters.iter().map(|v| user(v, me)).collect(),
    }
}

pub(super) fn poll(p: &PollDetail, conv: &ConvId, me: &str) -> Poll {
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
pub(super) fn first_rule(extra: &serde_json::Map<String, Value>) -> String {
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
pub(super) fn repeat_of(repeat: i64, start: i64, extra: &serde_json::Map<String, Value>) -> Repeat {
    Repeat::from_rule(
        repeat,
        &first_rule(extra),
        weekday(ts(start), utc_offset_s()),
    )
}

/// `onlyMe` in the topic's params or beside them.
pub(super) fn only_me(
    params: &serde_json::Map<String, Value>,
    extra: &serde_json::Map<String, Value>,
) -> bool {
    [params, extra].iter().any(|m| {
        m.get("onlyMe")
            .is_some_and(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true))
    })
}

pub(super) fn group_reminder(t: &Topic, conv: &ConvId, me: &str) -> Reminder {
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

pub(super) fn user_reminder(r: &UserReminder, conv: &ConvId, me: &str) -> Reminder {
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

pub(super) fn note(t: &Topic, conv: &ConvId, me: &str, pinned: bool) -> Note {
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

pub(super) fn reminder_draft_topic(d: &ReminderDraft) -> TopicDraft {
    let emoji = if d.emoji.is_empty() { "⏰" } else { &d.emoji };
    TopicDraft::reminder(&d.title, emoji, d.at.millis(), d.repeat.to_wire())
        .with_rule(&d.repeat.rule(), d.only_me)
}

pub(super) fn user_draft(uid: &str, d: &ReminderDraft) -> UserReminderDraft {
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
