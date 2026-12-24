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
        (starrable(m) && self.message_ttl(m) == 0).then(|| StarredMessage {
            conv: conv.clone(),
            server_id,
            sender: m.sender.clone(),
            outgoing: m.outgoing,
            ts: m.ts,
            body: m.body.clone(),
            starred_at: now,
        })
    }

    /// The to-do tasks to remind of now, each once: unfinished ones assigned to or made by
    /// the account that fall due within the next hour or fell due in the last day.
    pub fn take_task_reminders(&mut self, now: Timestamp) -> Vec<crate::Task> {
        const AHEAD: i64 = 3_600_000;
        const BEHIND: i64 = 86_400_000;
        if self.organizer.task_reminders_off {
            return Vec::new();
        }
        let Some(me) = self.account().map(|a| a.user_id.clone()) else {
            return Vec::new();
        };
        let now = now.millis();
        let due: Vec<(String, crate::Task)> = self
            .todo()
            .all()
            .filter_map(|t| {
                let at = t.due.filter(|d| *d > 0)?;
                let c = t.class(&me, now);
                let mine = c.assignee || c.creator;
                (mine && !c.completed && (now - BEHIND..=now + AHEAD).contains(&at))
                    .then(|| (format!("{}:{at}", t.id), t.clone()))
            })
            .filter(|(key, _)| !self.organizer.tasks_reminded.contains(key))
            .collect();
        if due.is_empty() {
            return Vec::new();
        }
        // Keys of times long past can never be asked for again.
        self.organizer.tasks_reminded.retain(|key| {
            key.rsplit_once(':')
                .and_then(|(_, at)| at.parse::<i64>().ok())
                .is_some_and(|at| at >= now - BEHIND)
        });
        self.organizer
            .tasks_reminded
            .extend(due.iter().map(|(key, _)| key.clone()));
        self.mark_changed();
        due.into_iter().map(|(_, task)| task).collect()
    }

    /// Takes the organizer of a cache; one changed since start-up stays.
    pub(super) fn restore_organizer(&mut self, organizer: Organizer) {
        if self.organizer.is_empty() {
            self.organizer = organizer;
        }
    }
}

#[cfg(test)]
#[path = "organizer_tests.rs"]
mod tests;
