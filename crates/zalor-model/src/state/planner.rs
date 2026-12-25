//! [`State`]'s dated things ([`crate::planner`]) and the agenda over everything with a date:
//! to-do tasks, the account's own reminders, the chats' reminders and poll ends, snoozes and
//! birthdays. Nothing is asked of Zalo to list it, and only a task's changes are sent.

use super::State;
use crate::domain::MessageBody;
use crate::event::Command;
use crate::group_tools::{Reminder, ReminderResponse, ToolEvent};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::planner::civil::{Zone, date_of, day_number, to_local};
use crate::planner::{Alarm, Every, MAX_OWN, Own, Seen, clean_title, ics, is_skipped, skip};
use crate::todo::{TaskDraft, TodoCommand, TodoStatus};

/// What an agenda line stands for.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum AgendaRef {
    Task(String),
    Own(u64),
    /// A chat's reminder.
    Chat {
        conv: ConvId,
        id: String,
    },
    /// A poll that ends.
    Poll {
        conv: ConvId,
        id: String,
    },
    /// A snoozed chat, or message of it.
    Snooze {
        conv: ConvId,
        msg: Option<MsgId>,
    },
    Birthday(UserId),
}

/// One line of the agenda.
#[derive(Clone, PartialEq, Eq)]
pub struct AgendaItem {
    pub what: AgendaRef,
    /// Unix milliseconds.
    pub at: i64,
    pub all_day: bool,
    /// Empty when there is nothing to say (a snoozed chat without its message's words).
    pub title: String,
    pub conv: Option<ConvId>,
    /// The message it is about.
    pub msg: Option<MsgId>,
    pub done: bool,
    pub every: Every,
    /// Its time can be changed here.
    pub movable: bool,
}

zalo_redact::redacted_debug!(struct AgendaItem { at, all_day, done, every, movable });

/// How to take a change on the agenda back.
#[derive(Clone, PartialEq, Eq)]
pub struct AgendaUndo(Vec<Step>);

#[derive(Clone, PartialEq, Eq)]
enum Step {
    /// Put a reminder of the account's own back as it was.
    Own(Box<Own>),
    /// Take away one that was added.
    Added(u64),
    Seen {
        conv: ConvId,
        id: String,
        at: i64,
    },
    Snooze {
        conv: ConvId,
        msg: Option<MsgId>,
        until: Timestamp,
    },
    TaskStatus {
        id: String,
        status: TodoStatus,
    },
    TaskDue {
        id: String,
        due: Option<i64>,
    },
}

/// A reminder whose time has come.
#[derive(Clone, PartialEq, Eq)]
pub struct PlannerDue {
    pub title: String,
    pub conv: Option<ConvId>,
    pub msg: Option<MsgId>,
    pub at: Timestamp,
    /// The account's own, not a chat's: it reaches the user from a muted chat too.
    pub own: bool,
    /// The end of a poll.
    pub poll: bool,
}

zalo_redact::redacted_debug!(struct PlannerDue { at });

/// A chat reminder first looked at may be this old and still be said.
const GRACE: i64 = 5 * 60_000;
/// The server's "due" and the time worked out here are the same one when this close.
const SAME: i64 = 2 * 60_000;
/// Done reminders are kept this long.
const DONE_KEPT: i64 = 90 * 86_400_000;
/// Most times of one repeat listed.
const MAX_TIMES: usize = 62;
/// Most lines the agenda lists, soonest first.
pub const MAX_LINES: usize = 1000;

impl State {
    fn planner(&self) -> &crate::planner::Planner {
        &self.organizer().planner
    }

    fn change_planner<T>(
        &mut self,
        change: impl FnOnce(&mut crate::planner::Planner) -> T,
    ) -> Option<T> {
        let mut out = None;
        self.organize(|o| {
            let before = o.planner.clone();
            out = Some(change(&mut o.planner));
            o.planner != before
        });
        out
    }

    /// Whether something of `conv` may be listed: not of a hidden chat, and of none while it is
    /// not yet known which are hidden.
    fn listable(&self, conv: Option<&ConvId>) -> bool {
        conv.is_none_or(|c| !self.hidden_withheld() && !self.is_hidden(c))
    }

    /// The account's own reminder `id`.
    pub fn own_reminder(&self, id: u64) -> Option<&Own> {
        self.planner().own(id)
    }

    /// Keeps a reminder of the account's own, its times counted from `now`.
    pub fn add_reminder(&mut self, mut own: Own, now: Timestamp) -> Option<u64> {
        own.title = clean_title(&own.title);
        if own.title.is_empty() && own.msg.is_none() {
            return None;
        }
        own.told = now.millis();
        self.change_planner(|p| p.add(own)).flatten()
    }

    /// A reminder of the message `uid` of `conv` at `at`, with its words. Not of a disappearing
    /// message (the words would outlive it) and not of a hidden chat.
    pub fn add_message_reminder(
        &mut self,
        conv: &ConvId,
        uid: u64,
        at: i64,
        offset: i32,
        now: Timestamp,
    ) -> Option<u64> {
        if self.is_hidden(conv) {
            return None;
        }
        let m = self.windows.get(conv)?.by_uid(uid)?;
        if self.message_ttl(m) != 0 || matches!(m.body, MessageBody::Recalled) {
            return None;
        }
        let own = Own {
            title: m.body.preview_text(),
            at,
            offset,
            conv: Some(conv.clone()),
            msg: m.server_id.clone(),
            ..Own::default()
        };
        self.add_reminder(own, now)
    }

    /// Saves the title, time and repeat of a reminder of the account's own.
    pub fn edit_reminder(
        &mut self,
        id: u64,
        title: &str,
        at: i64,
        offset: i32,
        every: Every,
        now: Timestamp,
    ) -> Option<AgendaUndo> {
        let title = clean_title(title);
        let old = self.planner().own(id)?.clone();
        if title.is_empty() {
            return None;
        }
        let mut new = old.clone();
        new.title = title;
        new.every = every;
        if (at, every) != (old.at, old.every) {
            (new.at, new.offset, new.done) = (at, offset, false);
            new.told = now.millis();
            new.skipped.clear();
        }
        self.change_planner(|p| p.restore(new))?;
        Some(AgendaUndo(vec![Step::Own(Box::new(old))]))
    }

    /// Deletes a reminder of the account's own.
    pub fn delete_reminder(&mut self, id: u64) -> Option<AgendaUndo> {
        let old = self.planner().own(id)?.clone();
        self.change_planner(|p| p.own.retain(|o| o.id != id))?;
        Some(AgendaUndo(vec![Step::Own(Box::new(old))]))
    }

    /// Takes in the events of a calendar file; those already here (by their `UID`) are not
    /// added again. How many were added.
    pub fn import_reminders(&mut self, events: Vec<Own>) -> usize {
        self.change_planner(|p| {
            let mut added = 0;
            for own in events {
                let twice = own.uid.is_some() && p.own.iter().any(|o| o.uid == own.uid);
                if !twice && p.add(own).is_some() {
                    added += 1;
                }
            }
            added
        })
        .unwrap_or(0)
    }

    fn seen_of(&self, r: &Reminder) -> Seen {
        let mine = r.my_response != ReminderResponse::Declined
            && (!r.only_me || self.account().is_some_and(|a| a.user_id == r.creator));
        Seen {
            conv: r.conv.clone(),
            id: r.id.clone(),
            poll: false,
            title: clean_title(&format!("{} {}", r.emoji, r.title)),
            at: r.start.millis(),
            repeat: r.repeat,
            mine,
            told: 0,
            skipped: Vec::new(),
        }
    }

    /// Remembers the chats' reminders and poll ends as they are learnt, so that they are listed
    /// and said after a restart too.
    pub(super) fn planner_observe(&mut self, event: &ToolEvent) {
        let poll_seen = |p: &crate::group_tools::Poll| {
            p.deadline.filter(|_| !p.closed).map(|at| Seen {
                conv: p.conv.clone(),
                id: p.id.to_string(),
                poll: true,
                title: clean_title(&p.question),
                at: at.millis(),
                mine: true,
                ..Seen::default()
            })
        };
        // What to put, and what to forget first: (conv, poll, one id or all of the kind).
        let mut put: Vec<Seen> = Vec::new();
        let mut gone: Vec<(ConvId, bool, Option<String>)> = Vec::new();
        match event {
            ToolEvent::Loaded {
                conv,
                polls,
                reminders,
                ..
            } => {
                if let Some(polls) = polls {
                    gone.push((conv.clone(), true, None));
                    put.extend(polls.iter().filter_map(poll_seen));
                }
                if let Some(reminders) = reminders {
                    gone.push((conv.clone(), false, None));
                    put.extend(reminders.iter().map(|r| self.seen_of(r)));
                }
            }
            ToolEvent::ReminderUpdated(r) => put.push(self.seen_of(r)),
            ToolEvent::ReminderRemoved { conv, id } => {
                gone.push((conv.clone(), false, Some(id.clone())));
            }
            ToolEvent::PollUpdated(p) => {
                gone.push((p.conv.clone(), true, Some(p.id.to_string())));
                put.extend(poll_seen(p));
            }
            ToolEvent::PollClosed { conv, poll } => {
                gone.push((conv.clone(), true, Some(poll.to_string())));
            }
            _ => return,
        }
        self.change_planner(|p| {
            // What was said or done for an unchanged one stays.
            for s in &mut put {
                if let Some(old) = p
                    .seen
                    .iter()
                    .find(|o| o.conv == s.conv && o.id == s.id && o.poll == s.poll && o.at == s.at)
                {
                    s.told = old.told;
                    s.skipped.clone_from(&old.skipped);
                }
            }
            for (conv, poll, id) in &gone {
                p.seen.retain(|s| {
                    !(s.conv == *conv && s.poll == *poll && id.as_ref().is_none_or(|i| *i == s.id))
                });
            }
            for s in put {
                p.seen
                    .retain(|o| !(o.conv == s.conv && o.id == s.id && o.poll == s.poll));
                p.seen.push(s);
            }
            if p.seen.len() > MAX_OWN {
                p.seen.sort_by_key(|s| std::cmp::Reverse(s.at));
                p.seen.truncate(MAX_OWN);
            }
        });
    }

    /// Housekeeping with the time now: newly learnt reminders count from here, long-done ones
    /// go, and a recalled message takes its words out of its reminder.
    pub fn planner_stamp(&mut self, now: Timestamp) {
        if self.account().is_none() || self.planner().is_empty() {
            return;
        }
        let now = now.millis();
        let recalled: Vec<u64> = self
            .planner()
            .own
            .iter()
            .filter(|o| !o.title.is_empty())
            .filter(|o| {
                o.conv.as_ref().zip(o.msg.as_ref()).is_some_and(|(c, m)| {
                    let loaded = self.messages(c).and_then(|w| w.by_server_id(m));
                    loaded.is_some_and(|m| matches!(m.body, MessageBody::Recalled))
                        || self.was_recalled(c, m)
                })
            })
            .map(|o| o.id)
            .collect();
        let old = |o: &Own| o.done && o.at < now - DONE_KEPT;
        let due = !recalled.is_empty()
            || self.planner().seen.iter().any(|s| s.told == 0)
            || self.planner().own.iter().any(old);
        if !due {
            return;
        }
        self.change_planner(|p| {
            for s in p.seen.iter_mut().filter(|s| s.told == 0) {
                s.told = now - GRACE;
            }
            p.own.retain(|o| !old(o));
            for o in p.own.iter_mut().filter(|o| recalled.contains(&o.id)) {
                o.title.clear();
            }
        });
    }

    /// The message `msg` of `conv` (with `None`, any of it) was recalled, deleted or is gone:
    /// its words leave the reminders made from it.
    pub(in crate::state) fn planner_scrub(&mut self, conv: &ConvId, msg: Option<&MsgId>) {
        let kept_words = |o: &Own| {
            !o.title.is_empty()
                && o.conv.as_ref() == Some(conv)
                && o.msg.as_ref().is_some_and(|m| msg.is_none_or(|x| x == m))
        };
        if !self.planner().own.iter().any(kept_words) {
            return;
        }
        self.change_planner(|p| {
            for o in p.own.iter_mut().filter(|o| kept_words(o)) {
                o.title.clear();
            }
        });
    }

    /// The account is no longer in `conv`: its reminders and polls are not the account's any
    /// more. Its own reminders stay.
    pub(in crate::state) fn planner_left(&mut self, conv: &ConvId) {
        if self.planner().seen.iter().any(|s| &s.conv == conv) {
            self.change_planner(|p| p.seen.retain(|s| &s.conv != conv));
        }
    }

    /// The groups the account is in, as the service has just listed them: what is cached of
    /// the reminders and polls of any other group goes, also when the cache comes later.
    pub(in crate::state) fn planner_groups(&mut self, groups: Vec<ConvId>) {
        self.groups_listed = Some(groups.into_iter().collect());
        self.planner_prune_groups();
    }

    pub(in crate::state) fn planner_prune_groups(&mut self) {
        let Some(listed) = &self.groups_listed else {
            return;
        };
        let gone = |c: &ConvId| c.as_str().starts_with("g:") && !listed.contains(c);
        let left: Vec<ConvId> = self
            .planner()
            .seen
            .iter()
            .filter(|s| gone(&s.conv))
            .map(|s| s.conv.clone())
            .collect();
        for conv in left {
            self.planner_left(&conv);
        }
    }

    /// Whether something is cached of a group's reminders or polls: worth asking whether the
    /// account is still in it.
    pub(in crate::state) fn planner_has_groups(&self) -> bool {
        let group = |s: &Seen| s.conv.as_str().starts_with("g:");
        self.planner().seen.iter().any(group)
    }

    /// When the next reminder is to be said (in the past when one is overdue).
    pub fn next_planner_reminder(&self, zone: Zone<'_>) -> Option<Timestamp> {
        self.account()?;
        let p = self.planner();
        let waits = |c: Option<&ConvId>| c.is_some() && self.hidden_withheld();
        p.own
            .iter()
            .filter(|o| !waits(o.conv.as_ref()))
            .filter_map(|o| o.pending(zone))
            .chain(
                p.seen
                    .iter()
                    .filter(|s| !waits(Some(&s.conv)))
                    .filter_map(|s| s.pending(zone)),
            )
            .min()
            .map(Timestamp)
    }

    /// The reminders whose time has come, each once: a repeat that was missed several times is
    /// said once.
    pub fn take_planner_reminders(&mut self, now: Timestamp, zone: Zone<'_>) -> Vec<PlannerDue> {
        if self.next_planner_reminder(zone).is_none_or(|at| at > now) {
            return Vec::new();
        }
        let withheld = self.hidden_withheld();
        let now = now.millis();
        self.change_planner(|p| {
            let mut out = Vec::new();
            for o in &mut p.own {
                if withheld && o.conv.is_some() {
                    continue;
                }
                if let Some(at) = o.pending(zone).filter(|at| *at <= now) {
                    o.told = now;
                    out.push(PlannerDue {
                        title: o.title.clone(),
                        conv: o.conv.clone(),
                        msg: o.msg.clone(),
                        at: Timestamp(at),
                        own: true,
                        poll: false,
                    });
                }
            }
            for s in &mut p.seen {
                if let Some(at) = s.pending(zone).filter(|at| *at <= now && !withheld) {
                    s.told = now;
                    out.push(PlannerDue {
                        title: s.title.clone(),
                        conv: Some(s.conv.clone()),
                        msg: None,
                        at: Timestamp(at),
                        own: false,
                        poll: s.poll,
                    });
                }
            }
            out
        })
        .unwrap_or_default()
    }

    /// The service says the reminder `id` of `conv` is due at `at`. Whether it is still to be
    /// said; it counts as said from here.
    pub fn server_reminder_due(&mut self, conv: &ConvId, id: &str, at: Timestamp) -> bool {
        let at = at.millis();
        let found = self
            .planner()
            .seen
            .iter()
            .find(|s| !s.poll && &s.conv == conv && s.id == id)
            .map(|s| (s.told, is_skipped(&s.skipped, at)));
        match found.map(|(told, skipped)| if skipped { i64::MAX } else { told }) {
            Some(told) if told.saturating_add(SAME) >= at => false,
            Some(_) => {
                self.change_planner(|p| {
                    for s in p.seen.iter_mut().filter(|s| &s.conv == conv && s.id == id) {
                        s.told = at + SAME;
                    }
                });
                true
            }
            None => true,
        }
    }

    /// The times at which something of this account is still to be said, soonest first, at
    /// most `most`: for the system's alarms while zalor is not running. Ones that are due and
    /// not yet said stay, as the alarm may not have gone off. `silent`: a chat's notification
    /// is not shown at that time (muted). Nothing of a hidden chat that would tell nothing.
    pub fn upcoming_alarms(
        &self,
        now: Timestamp,
        zone: Zone<'_>,
        most: usize,
        silent: &dyn Fn(&ConvId, i64) -> bool,
    ) -> Vec<Alarm> {
        /// Times to come of one repeat, so that it goes on although zalor is not opened.
        const EACH: usize = 8;
        if self.account().is_none() {
            return Vec::new();
        }
        let now = now.millis();
        let p = self.planner();
        let mut out: Vec<Alarm> = Vec::new();
        for o in p.own.iter().filter(|o| !o.done) {
            let next = |a| o.next_after(a, zone);
            let from = now.max(o.told) + 1;
            let times = o.pending(zone).filter(|at| *at <= now).into_iter();
            let times = times.chain(Self::times(from, i64::MAX, EACH, &o.skipped, next));
            out.extend(times.map(|at| o.alarm(at, zone)));
        }
        let told_in = |conv: &ConvId, at: i64| {
            !self.hidden_withheld() && !self.is_hidden(conv) && !silent(conv, at)
        };
        for s in p.seen.iter().filter(|s| s.mine) {
            let next = |a| s.next_after(a, zone);
            let from = now.max(s.told) + 1;
            let due = s.pending(zone).filter(|at| *at <= now);
            let times = due
                .into_iter()
                .chain(Self::times(from, i64::MAX, EACH, &s.skipped, next));
            let times = times.filter(|at| told_in(&s.conv, *at));
            out.extend(times.map(Alarm::moment));
        }
        let tasks = self.task_alarms(now);
        out.extend(
            tasks
                .filter(|(c, at)| !silent(c, *at))
                .map(|(_, at)| Alarm::moment(at)),
        );
        // A snooze was asked for: it gets past a mute.
        if !self.hidden_withheld() {
            let snoozes = self.snooze_alarms().filter(|(c, _)| !self.is_hidden(c));
            out.extend(snoozes.map(|(_, at)| Alarm::moment(at)));
        }
        out.sort_unstable();
        out.dedup();
        out.truncate(most);
        out
    }

    /// The times in `from..to` of a repeat, at most `most`.
    fn times(
        from: i64,
        to: i64,
        most: usize,
        skipped: &[i64],
        next: impl Fn(i64) -> Option<i64>,
    ) -> impl Iterator<Item = i64> {
        std::iter::successors(next(from - 1), move |at| next(*at))
            .take_while(move |at| *at < to)
            .filter(move |at| !is_skipped(skipped, *at))
            .take(most)
    }

    /// Everything dated between `from` and `to` (Unix milliseconds), soonest first, at most
    /// [`MAX_LINES`]. What is overdue and not done is listed too when the span reaches `now`.
    pub fn agenda(&self, from: i64, to: i64, now: i64, zone: Zone<'_>) -> Vec<AgendaItem> {
        let mut out = self.dated(from, to, now, zone, MAX_TIMES);
        out.truncate(MAX_LINES);
        out
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one kind of dated thing after another"
    )]
    fn dated(&self, from: i64, to: i64, now: i64, zone: Zone<'_>, most: usize) -> Vec<AgendaItem> {
        let Some(me) = self.account().map(|a| a.user_id.clone()) else {
            return Vec::new();
        };
        let current = from <= now && now < to;
        let within =
            |at: i64, done: bool| (at >= from && at < to) || (current && !done && at < now);
        let item = |what, at, title: &str, conv: Option<&ConvId>| AgendaItem {
            what,
            at,
            all_day: false,
            title: title.to_owned(),
            conv: conv.cloned(),
            msg: None,
            done: false,
            every: Every::Once,
            movable: false,
        };
        let mut out = Vec::new();
        for task in self.todo().all() {
            let Some(due) = task.due.filter(|d| *d > 0) else {
                continue;
            };
            let class = task.class(&me, now);
            let mine = class.creator || class.assignee || class.watcher;
            if !mine || !within(due, class.completed) || !self.listable(task.conv.as_ref()) {
                continue;
            }
            let what = AgendaRef::Task(task.id.clone());
            out.push(AgendaItem {
                done: class.completed,
                movable: class.creator,
                msg: task.msg_id.clone().map(MsgId::new),
                ..item(what, due, &task.content, task.conv.as_ref())
            });
        }
        let planner = self.planner();
        for o in &planner.own {
            if !self.listable(o.conv.as_ref()) {
                continue;
            }
            let make = |at, done| AgendaItem {
                done,
                every: o.every,
                movable: true,
                msg: o.msg.clone(),
                ..item(AgendaRef::Own(o.id), at, &o.title, o.conv.as_ref())
            };
            if o.every == Every::Once {
                if within(o.at, o.done) {
                    out.push(make(o.at, o.done));
                }
            } else {
                let next = |after| o.next_after(after, zone);
                let times = Self::times(from, to, most, &o.skipped, next);
                out.extend(times.map(|at| make(at, false)));
            }
        }
        for s in &planner.seen {
            if !self.listable(Some(&s.conv)) {
                continue;
            }
            let what = if s.poll {
                AgendaRef::Poll {
                    conv: s.conv.clone(),
                    id: s.id.clone(),
                }
            } else {
                AgendaRef::Chat {
                    conv: s.conv.clone(),
                    id: s.id.clone(),
                }
            };
            let make = |at| AgendaItem {
                movable: !s.poll,
                ..item(what.clone(), at, &s.title, Some(&s.conv))
            };
            let next = |after| s.next_after(after, zone);
            out.extend(Self::times(from, to, most, &s.skipped, next).map(make));
        }
        if !self.hidden_withheld() {
            let a = self.arrangement();
            let chats = a.snoozed.iter().map(|(c, t)| (c, None, *t));
            let messages = a.messages.iter().map(|m| (&m.conv, Some(&m.msg), m.until));
            for (conv, msg, until) in chats.chain(messages) {
                if self.is_hidden(conv) || !within(until.millis(), false) {
                    continue;
                }
                let words = msg
                    .and_then(|m| self.messages(conv)?.by_server_id(m))
                    .filter(|m| self.message_ttl(m) == 0)
                    .filter(|m| !matches!(m.body, MessageBody::Recalled))
                    .map(|m| m.body.preview_text())
                    .unwrap_or_default();
                let what = AgendaRef::Snooze {
                    conv: conv.clone(),
                    msg: msg.cloned(),
                };
                out.push(AgendaItem {
                    movable: true,
                    msg: msg.cloned(),
                    ..item(what, until.millis(), &words, Some(conv))
                });
            }
        }
        let first = to_local(from, zone).date();
        let days = (to_local(to - 1, zone).day() - day_number(first) + 1).clamp(0, 366);
        let span = u32::try_from(days).unwrap_or(0);
        for entry in self.contacts().upcoming_birthdays(first, span) {
            let conv = crate::direct_conv_id(entry.user);
            if entry.days >= span || !self.listable(Some(&conv)) {
                continue;
            }
            let date = date_of(day_number(first) + i64::from(entry.days));
            let at = ics::morning_of(date, zone);
            let what = AgendaRef::Birthday(entry.user.clone());
            out.push(AgendaItem {
                all_day: true,
                ..item(what, at, self.display_name(entry.user), Some(&conv))
            });
        }
        out.sort_by(|a, b| (a.at, &a.title).cmp(&(b.at, &b.title)));
        out
    }

    /// The calendar file events of everything to come: the account's own reminders, tasks with
    /// a due time, the chats' reminders and, once a year, the birthdays.
    pub fn calendar_events(&self, now: i64, zone: Zone<'_>) -> Vec<ics::Event> {
        const YEAR: i64 = 366 * 86_400_000;
        let mut seen = std::collections::HashSet::new();
        // A repeat is written once, with its rule.
        self.dated(now, now + YEAR, now, zone, 1)
            .into_iter()
            .filter(|i| !i.done && !matches!(i.what, AgendaRef::Snooze { .. }))
            .filter(|i| seen.insert(i.what.clone()))
            .filter_map(|i| self.calendar_event(&i))
            .collect()
    }

    /// One agenda line as a calendar event.
    pub fn calendar_event(&self, item: &AgendaItem) -> Option<ics::Event> {
        let mut except = Vec::new();
        let (uid, at, every) = match &item.what {
            AgendaRef::Own(id) => {
                let own = self.own_reminder(*id)?;
                let at = if own.every == Every::Once {
                    own.at
                } else {
                    except.clone_from(&own.skipped);
                    item.at
                };
                (own.uid.clone()?, at, own.every)
            }
            AgendaRef::Task(id) => (format!("task-{id}"), item.at, Every::Once),
            AgendaRef::Chat { id, .. } => (format!("reminder-{id}"), item.at, Every::Once),
            AgendaRef::Poll { id, .. } => (format!("poll-{id}"), item.at, Every::Once),
            AgendaRef::Birthday(user) => (format!("birthday-{user}"), item.at, Every::Yearly),
            AgendaRef::Snooze { .. } => return None,
        };
        Some(ics::Event {
            uid,
            title: item.title.clone(),
            at,
            all_day: item.all_day,
            every,
            except,
        })
    }

    /// Marks an agenda line's time `at` done: a task is completed (and said so to Zalo), a
    /// reminder is not said again (on this device), a snooze ends.
    pub fn agenda_done(
        &mut self,
        what: &AgendaRef,
        at: i64,
        now: Timestamp,
    ) -> Option<(AgendaUndo, Vec<Command>)> {
        let mut commands = Vec::new();
        let step = match what {
            AgendaRef::Task(id) => {
                let me = self.account()?.user_id.clone();
                let status = self.todo().task(id)?.status_for(&me);
                commands.extend(self.set_task_status(id, TodoStatus::Done, now));
                if commands.is_empty() {
                    return None;
                }
                Step::TaskStatus {
                    id: id.clone(),
                    status,
                }
            }
            AgendaRef::Own(id) => {
                let old = self.planner().own(*id)?.clone();
                self.change_planner(|p| {
                    if let Some(o) = p.own_mut(*id) {
                        if o.every == Every::Once {
                            o.done = true;
                        } else {
                            skip(&mut o.skipped, at);
                        }
                    }
                })?;
                Step::Own(Box::new(old))
            }
            AgendaRef::Chat { conv, id } => self.skip_seen(conv, id, at)?,
            AgendaRef::Snooze { conv, msg } => self.move_snooze(conv, msg.as_ref(), None)?,
            AgendaRef::Poll { .. } | AgendaRef::Birthday(_) => return None,
        };
        Some((AgendaUndo(vec![step]), commands))
    }

    /// Puts the time `at` of an agenda line off to `to`. A task's due time is changed (the
    /// creator's, and sent); a chat's reminder stays as it is for the others, and a reminder of
    /// the account's own takes its place here.
    pub fn agenda_postpone(
        &mut self,
        what: &AgendaRef,
        at: i64,
        to: i64,
        offset: i32,
        now: Timestamp,
    ) -> Option<(AgendaUndo, Vec<Command>)> {
        if to <= now.millis() {
            return None;
        }
        let mut commands = Vec::new();
        let steps = match what {
            AgendaRef::Task(id) => {
                let task = self.todo().task(id)?.clone();
                let draft = TaskDraft {
                    text: task.content.clone(),
                    description: task.description.clone(),
                    assignees: task.assignees.iter().map(|a| a.user.clone()).collect(),
                    watchers: task.watchers.clone(),
                    due: Some(to),
                    schedule: task.schedule.clone(),
                };
                commands.push(self.edit_task(id, draft, now).ok()?);
                vec![Step::TaskDue {
                    id: id.clone(),
                    due: task.due,
                }]
            }
            AgendaRef::Own(id) => {
                let old = self.planner().own(*id)?.clone();
                if old.every == Every::Once {
                    self.change_planner(|p| {
                        if let Some(o) = p.own_mut(*id) {
                            (o.at, o.offset, o.done) = (to, offset, false);
                            o.told = now.millis();
                        }
                    })?;
                    vec![Step::Own(Box::new(old))]
                } else {
                    // This time only: a copy at the new time, the repeat goes on.
                    let once = Own {
                        at: to,
                        offset,
                        every: Every::Once,
                        uid: None,
                        done: false,
                        skipped: Vec::new(),
                        ..old.clone()
                    };
                    let added = self.add_reminder(once, now)?;
                    self.change_planner(|p| {
                        if let Some(o) = p.own_mut(*id) {
                            skip(&mut o.skipped, at);
                        }
                    })?;
                    vec![Step::Own(Box::new(old)), Step::Added(added)]
                }
            }
            AgendaRef::Chat { conv, id } => {
                let title = self
                    .planner()
                    .seen
                    .iter()
                    .find(|s| !s.poll && &s.conv == conv && &s.id == id)?
                    .title
                    .clone();
                let own = Own {
                    title,
                    at: to,
                    offset,
                    conv: Some(conv.clone()),
                    ..Own::default()
                };
                let added = self.add_reminder(own, now)?;
                vec![self.skip_seen(conv, id, at)?, Step::Added(added)]
            }
            AgendaRef::Snooze { conv, msg } => {
                vec![self.move_snooze(conv, msg.as_ref(), Some(Timestamp(to)))?]
            }
            AgendaRef::Poll { .. } | AgendaRef::Birthday(_) => return None,
        };
        Some((AgendaUndo(steps), commands))
    }

    fn skip_seen(&mut self, conv: &ConvId, id: &str, at: i64) -> Option<Step> {
        self.planner()
            .seen
            .iter()
            .find(|s| !s.poll && &s.conv == conv && s.id == id)?;
        self.change_planner(|p| {
            for s in p.seen.iter_mut().filter(|s| &s.conv == conv && s.id == id) {
                skip(&mut s.skipped, at);
            }
        })?;
        Some(Step::Seen {
            conv: conv.clone(),
            id: id.to_owned(),
            at,
        })
    }

    /// Moves (or with `None` ends) a snooze; the step that puts it back.
    fn move_snooze(
        &mut self,
        conv: &ConvId,
        msg: Option<&MsgId>,
        to: Option<Timestamp>,
    ) -> Option<Step> {
        let a = self.arrangement();
        let until = match msg {
            None => *a.snoozed.get(conv)?,
            Some(msg) => {
                a.messages
                    .iter()
                    .find(|m| &m.conv == conv && &m.msg == msg)?
                    .until
            }
        };
        self.set_snooze(conv, msg, to);
        Some(Step::Snooze {
            conv: conv.clone(),
            msg: msg.cloned(),
            until,
        })
    }

    fn set_snooze(&mut self, conv: &ConvId, msg: Option<&MsgId>, to: Option<Timestamp>) {
        match (msg, to) {
            (None, Some(to)) => {
                self.snooze_chat(conv, to);
            }
            (Some(msg), Some(to)) => {
                self.snooze_message(conv, msg, to);
            }
            (None, None) => {
                self.arrange(|a| a.snoozed.remove(conv));
            }
            (Some(msg), None) => {
                self.arrange(|a| a.messages.retain(|m| !(&m.conv == conv && &m.msg == msg)));
            }
        }
    }

    /// Takes a change on the agenda back.
    pub fn agenda_undo(&mut self, undo: AgendaUndo, now: Timestamp) -> Vec<Command> {
        let mut commands = Vec::new();
        for step in undo.0 {
            match step {
                Step::Own(own) => {
                    self.change_planner(|p| p.restore(*own));
                }
                Step::Added(id) => {
                    self.change_planner(|p| p.own.retain(|o| o.id != id));
                }
                Step::Seen { conv, id, at } => {
                    self.change_planner(|p| {
                        for s in p.seen.iter_mut().filter(|s| s.conv == conv && s.id == id) {
                            s.skipped.retain(|x| *x != at);
                        }
                    });
                }
                Step::Snooze { conv, msg, until } => {
                    self.set_snooze(&conv, msg.as_ref(), Some(until));
                }
                Step::TaskStatus { id, status } => {
                    commands.extend(self.set_task_status(&id, status, now));
                }
                // The old time may have passed, which the editor refuses: put back directly.
                Step::TaskDue { id, due } => {
                    if let Some(mut task) = self.todo().task(&id).cloned() {
                        task.due = due;
                        task.updated = now.millis();
                        self.todo.replace_local(task.clone());
                        commands.push(Command::Todo(TodoCommand::Update(Box::new(task))));
                    }
                }
            }
        }
        commands
    }
}

#[cfg(test)]
#[path = "planner_tests.rs"]
mod tests;
