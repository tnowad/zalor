//! [`State`]'s local organizer ([`crate::organizer`]). Nothing here sends a command.

use super::State;
use crate::ids::{ConvId, Timestamp};
use crate::organizer::Organizer;
use crate::starred::{StarredMessage, starrable};

impl State {
    pub fn organizer(&self) -> &Organizer {
        &self.organizer
    }

    /// Changes the organizer; `change` says whether it did. Nothing while nobody is signed in.
    pub fn organize(&mut self, change: impl FnOnce(&mut Organizer) -> bool) -> bool {
        if self.account().is_none() {
            return false;
        }
        let changed = change(&mut self.organizer);
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// Adds the message with row id `uid` of `conv` to the collection `id`. Only what could be
    /// starred, and no disappearing message: the copy would outlive it.
    pub fn collect_message(&mut self, id: u64, conv: &ConvId, uid: u64, now: Timestamp) -> bool {
        let Some(item) = self.collectable(conv, uid, now) else {
            return false;
        };
        self.organize(|o| o.collections.add(id, item))
    }

    /// The copy of a message a collection would keep.
    pub fn collectable(&self, conv: &ConvId, uid: u64, now: Timestamp) -> Option<StarredMessage> {
        let m = self.windows.get(conv)?.by_uid(uid)?;
        let server_id = m.server_id.clone()?;
        let encrypted = self.e2ee(conv).is_some() && !self.unencrypted.contains(&server_id);
        (starrable(m) && self.message_ttl(m) == 0).then(|| StarredMessage {
            encrypted,
            conv: conv.clone(),
            server_id,
            sender: m.sender.clone(),
            outgoing: m.outgoing,
            ts: m.ts,
            body: m.body.clone(),
            starred_at: now,
        })
    }

    /// Every to-do reminder still to come or still worth giving, with the time it is due to be
    /// given (an hour ahead) and the key that says it was: unfinished tasks assigned to or made
    /// by the account that fall due later or fell due in the last day.
    fn task_reminders(&self, now: i64) -> impl Iterator<Item = (String, i64, &crate::Task)> {
        let me = self
            .account()
            .map(|a| &a.user_id)
            .filter(|_| !self.organizer.task_reminders_off);
        me.into_iter().flat_map(move |me| {
            self.todo().all().filter_map(move |t| {
                let at = t.due.filter(|d| *d > 0 && *d >= now - TASK_BEHIND)?;
                let c = t.class(me, now);
                if !(c.assignee || c.creator) || c.completed {
                    return None;
                }
                let key = format!("{}:{at}", t.id);
                (!self.organizer.tasks_reminded.contains(&key)).then_some((key, at - TASK_AHEAD, t))
            })
        })
    }

    /// Every to-do reminder not given yet, overdue ones too: when, and the chat it is told in.
    pub(super) fn task_alarms(&self, now: i64) -> impl Iterator<Item = (ConvId, i64)> {
        self.task_reminders(now).map(|(_, at, t)| {
            let conv = t.conv.clone();
            (
                conv.unwrap_or_else(|| crate::direct_conv_id(&t.creator)),
                at,
            )
        })
    }

    /// When the next to-do reminder is to be given (in the past when one is overdue).
    pub fn next_task_reminder(&self, now: Timestamp) -> Option<Timestamp> {
        self.task_reminders(now.millis())
            .map(|(_, at, _)| at)
            .min()
            .map(Timestamp)
    }

    /// The to-do tasks to remind of now, each once.
    pub fn take_task_reminders(&mut self, now: Timestamp) -> Vec<crate::Task> {
        let now = now.millis();
        let due: Vec<(String, crate::Task)> = self
            .task_reminders(now)
            .filter(|(_, at, _)| *at <= now)
            .map(|(key, _, t)| (key, t.clone()))
            .collect();
        if due.is_empty() {
            return Vec::new();
        }
        // Keys of times long past can never be asked for again.
        self.organizer.tasks_reminded.retain(|key| {
            key.rsplit_once(':')
                .and_then(|(_, at)| at.parse::<i64>().ok())
                .is_some_and(|at| at >= now - TASK_BEHIND)
        });
        self.organizer
            .tasks_reminded
            .extend(due.iter().map(|(key, _)| key.clone()));
        self.mark_changed();
        due.into_iter().map(|(_, task)| task).collect()
    }

    /// Takes the organizer of a cache, keeping what changed since start-up.
    pub(super) fn restore_organizer(&mut self, organizer: Organizer) {
        self.organizer.merge_cached(organizer);
        self.planner_prune_groups();
    }
}

/// How long before it falls due a task is reminded of, and how long after it still is.
const TASK_AHEAD: i64 = 3_600_000;
const TASK_BEHIND: i64 = 86_400_000;

#[cfg(test)]
#[path = "organizer_tests.rs"]
mod tests;
