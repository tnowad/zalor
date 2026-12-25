//! [`State`]'s chat-list arrangement ([`crate::organizer::arrange`]): folders, the archive and
//! snoozes. Nothing here sends a command, and a hidden chat is left out of all of it.

use std::collections::HashSet;

use super::State;
use crate::domain::{Conversation, SpecialChat};
use crate::ids::{ConvId, MsgId, Timestamp};
use crate::organizer::arrange::{
    Archived, Arrangement, ChatKind, FolderRules, MessageSnooze, Woken,
};

/// How long a chat that came back from a snooze is still remembered.
const WOKEN_KEPT: i64 = 7 * 86_400_000;

/// A snooze that has come due.
#[derive(Clone, PartialEq, Eq)]
pub struct DueSnooze {
    pub conv: ConvId,
    /// The message it was about; `None` for a whole chat.
    pub msg: Option<MsgId>,
    pub at: Timestamp,
}

zalo_redact::redacted_debug!(struct DueSnooze { at });

/// Whether a folder with `rules` takes `c`; `labelled` are the chats of its labels.
fn takes(rules: &FolderRules, labelled: &HashSet<&ConvId>, c: &Conversation) -> bool {
    let by_any = !rules.labels.is_empty() || rules.kind != ChatKind::Any;
    let by_rule = by_any
        && (rules.labels.is_empty() || labelled.contains(&c.id))
        && match rules.kind {
            ChatKind::Any => true,
            ChatKind::People => !c.is_group() && c.special == SpecialChat::None,
            ChatKind::Groups => c.is_group(),
        };
    by_rule || rules.chats.contains(&c.id)
}

impl State {
    pub fn arrangement(&self) -> &Arrangement {
        &self.arrangement
    }

    /// Changes the arrangement. Nothing while nobody is signed in.
    pub fn arrange<T>(&mut self, change: impl FnOnce(&mut Arrangement) -> T) -> Option<T> {
        self.account()?;
        let before = self.arrangement.clone();
        let out = change(&mut self.arrangement);
        if self.arrangement != before {
            self.arrangement_changed();
        }
        Some(out)
    }

    fn arrangement_changed(&mut self) {
        self.resort();
        self.mark_changed();
    }

    /// Whether `conv` is out of the list because it was archived.
    pub fn is_archived(&self, conv: &ConvId) -> bool {
        self.arrangement.archived.get(conv).is_some_and(|a| {
            !a.returns
                || self
                    .conversations
                    .get(conv)
                    .is_none_or(|c| c.last_activity <= a.at)
        })
    }

    pub fn is_snoozed(&self, conv: &ConvId) -> bool {
        self.arrangement.snoozed.contains_key(conv)
    }

    /// Archived or snoozed: kept out of the list, its folders and its counts.
    pub fn is_set_aside(&self, conv: &ConvId) -> bool {
        self.is_snoozed(conv) || self.is_archived(conv)
    }

    /// Whether the unread messages of `conv` are counted: on the tabs and folders, the rail,
    /// the tray, the window's title and a phone's widget and badge. A hidden, archived or
    /// snoozed chat is in none of them. A muted one the platform's places leave out on top of
    /// this, as they did before there was an archive.
    pub fn counts_unread(&self, conv: &ConvId) -> bool {
        !self.is_hidden(conv) && !self.is_set_aside(conv)
    }

    /// Archives `conv`, or takes it back. Whether anything changed.
    pub fn set_archived(&mut self, conv: &ConvId, on: bool) -> bool {
        if self.is_hidden(conv) || self.is_archived(conv) == on {
            return false;
        }
        let Some(at) = self.conversations.get(conv).map(|c| c.last_activity) else {
            return false;
        };
        let returns = !self.arrangement.archive_stays;
        self.arrange(|a| {
            if on {
                a.archived.insert(conv.clone(), Archived { at, returns });
                // Archiving is the later word: no snooze brings it back.
                a.snoozed.remove(conv);
                a.woken.remove(conv);
            } else {
                a.archived.remove(conv);
            }
        })
        .is_some()
    }

    /// Whether new messages bring archived chats back; also applies to those archived now.
    pub fn set_archive_stays(&mut self, stays: bool) {
        let returned: Vec<ConvId> = self
            .arrangement
            .archived
            .keys()
            .filter(|c| !self.is_archived(c))
            .cloned()
            .collect();
        self.arrange(|a| {
            for conv in &returned {
                a.archived.remove(conv);
            }
            for entry in a.archived.values_mut() {
                entry.returns = !stays;
            }
            a.archive_stays = stays;
        });
    }

    /// Takes `conv` out of the list until `until`. Whether it was.
    pub fn snooze_chat(&mut self, conv: &ConvId, until: Timestamp) -> bool {
        if self.is_hidden(conv) || !self.conversations.contains_key(conv) {
            return false;
        }
        self.arrange(|a| {
            a.snoozed.insert(conv.clone(), until);
            a.woken.remove(conv);
            a.archived.remove(conv);
        })
        .is_some()
    }

    /// Reminds of the message `msg` of `conv` at `until`; the chat stays where it is.
    pub fn snooze_message(&mut self, conv: &ConvId, msg: &MsgId, until: Timestamp) -> bool {
        if self.is_hidden(conv) || !self.conversations.contains_key(conv) {
            return false;
        }
        self.arrange(|a| {
            a.messages.retain(|m| !(&m.conv == conv && &m.msg == msg));
            a.messages.push(MessageSnooze {
                conv: conv.clone(),
                msg: msg.clone(),
                until,
            });
        })
        .is_some()
    }

    /// Cancels the snoozes of `conv`, of the chat and of its messages.
    pub fn unsnooze(&mut self, conv: &ConvId) {
        self.arrange(|a| {
            a.snoozed.remove(conv);
            a.messages.retain(|m| &m.conv != conv);
        });
    }

    /// The earliest time something of `conv` is snoozed until.
    pub fn snoozed_until(&self, conv: &ConvId) -> Option<Timestamp> {
        let messages = self.arrangement.messages.iter();
        self.arrangement
            .snoozed
            .get(conv)
            .copied()
            .into_iter()
            .chain(messages.filter(|m| &m.conv == conv).map(|m| m.until))
            .min()
    }

    /// The chats with something snoozed, soonest first; hidden ones are not told of.
    pub fn snoozes(&self) -> Vec<(ConvId, Timestamp)> {
        if self.hidden_withheld() {
            return Vec::new();
        }
        let a = &self.arrangement;
        let mut all: Vec<(ConvId, Timestamp)> = a
            .snoozed
            .iter()
            .map(|(c, t)| (c.clone(), *t))
            .chain(a.messages.iter().map(|m| (m.conv.clone(), m.until)))
            .filter(|(c, _)| self.conversations.contains_key(c) && !self.is_hidden(c))
            .collect();
        all.sort_by(|x, y| x.1.cmp(&y.1).then_with(|| x.0.cmp(&y.0)));
        let mut seen = HashSet::new();
        all.retain(|(c, _)| seen.insert(c.clone()));
        all
    }

    /// When the next snooze comes due (in the past when one is overdue). None while it is not
    /// known which chats are hidden.
    pub fn next_snooze(&self) -> Option<Timestamp> {
        if self.account().is_none() || self.hidden_withheld() {
            return None;
        }
        let a = &self.arrangement;
        // One of a chat that is not loaded waits until it is: it must neither be dropped nor
        // keep the reminder thread waking for it.
        let known = |c: &ConvId| self.conversations.contains_key(c);
        a.snoozed
            .iter()
            .filter(|(c, _)| known(c))
            .map(|(_, t)| *t)
            .chain(
                a.messages
                    .iter()
                    .filter(|m| known(&m.conv))
                    .map(|m| m.until),
            )
            .min()
    }

    /// Every snooze that will be told of or is overdue, with its chat.
    pub(super) fn snooze_alarms(&self) -> impl Iterator<Item = (&ConvId, i64)> {
        let a = &self.arrangement;
        let chats = a.snoozed.iter().map(|(c, t)| (c, t.millis()));
        let messages = a.messages.iter().map(|m| (&m.conv, m.until.millis()));
        chats
            .chain(messages)
            .filter(|(c, _)| self.conversations.contains_key(*c))
    }

    /// Brings back what is due by `now` and says what to notify of. A chat hidden since is
    /// brought back silently.
    pub fn take_due_snoozes(&mut self, now: Timestamp) -> Vec<DueSnooze> {
        if self.next_snooze().is_none_or(|at| at > now) {
            return Vec::new();
        }
        let a = &mut self.arrangement;
        let mut due: Vec<DueSnooze> = Vec::new();
        let known = &self.conversations;
        a.snoozed.retain(|conv, until| {
            let keep = *until > now || !known.contains_key(conv);
            if !keep {
                due.push(DueSnooze {
                    conv: conv.clone(),
                    msg: None,
                    at: *until,
                });
            }
            keep
        });
        a.messages.retain(|m| {
            let keep = m.until > now || !known.contains_key(&m.conv);
            if !keep {
                due.push(DueSnooze {
                    conv: m.conv.clone(),
                    msg: Some(m.msg.clone()),
                    at: m.until,
                });
            }
            keep
        });
        due.retain(|d| !self.is_hidden(&d.conv));
        let a = &mut self.arrangement;
        a.woken
            .retain(|_, w| w.at.millis() > now.millis() - WOKEN_KEPT);
        for d in &due {
            a.archived.remove(&d.conv);
            a.woken.insert(
                d.conv.clone(),
                Woken {
                    at: now,
                    msg: d.msg.clone(),
                    seen: false,
                },
            );
        }
        self.arrangement_changed();
        due
    }

    /// The snooze `conv` came back from, while it was not opened since.
    pub fn woken(&self, conv: &ConvId) -> Option<&Woken> {
        self.arrangement.woken.get(conv).filter(|w| !w.seen)
    }

    pub(super) fn see_woken(&mut self, conv: &ConvId) {
        if let Some(w) = self.arrangement.woken.get_mut(conv)
            && !w.seen
        {
            w.seen = true;
            self.mark_changed();
        }
    }

    /// The chats `rules` take, hidden and set-aside ones left out, in list order.
    pub fn matching<'a>(
        &'a self,
        rules: &'a FolderRules,
    ) -> impl Iterator<Item = &'a Conversation> + 'a {
        let labelled = self.labelled(rules);
        self.conversations()
            .filter(move |c| takes(rules, &labelled, c) && self.counts_unread(&c.id))
    }

    /// How many unread chats each folder has, in the order of the folders: what
    /// [`Self::matching`] would give, but looking at the unread chats only, once. The tabs ask
    /// after every change.
    pub fn folder_unread(&self) -> Vec<(u32, usize)> {
        let folders = &self.arrangement.folders;
        let labelled: Vec<_> = folders.iter().map(|f| self.labelled(&f.rules)).collect();
        let mut counts: Vec<(u32, usize)> = folders.iter().map(|f| (f.id, 0)).collect();
        for c in self.conversations.values() {
            if !c.has_unread() || !self.counts_unread(&c.id) {
                continue;
            }
            for (at, folder) in folders.iter().enumerate() {
                counts[at].1 += usize::from(takes(&folder.rules, &labelled[at], c));
            }
        }
        counts
    }

    /// The chats of the labels of `rules`: once, not a search of every label's list for every
    /// chat.
    fn labelled<'a>(&'a self, rules: &FolderRules) -> HashSet<&'a ConvId> {
        self.labels()
            .iter()
            .filter(|l| rules.labels.contains(&l.id))
            .flat_map(|l| &l.conversations)
            .collect()
    }

    /// Whether the newest message of `c` is someone else's: nothing was sent since. Official
    /// Accounts and "My Cloud" are never waited on.
    pub fn their_message_is_last(&self, c: &Conversation) -> bool {
        c.special == SpecialChat::None
            && c.last_message.as_ref().is_some_and(|m| {
                self.account().is_some_and(|a| a.user_id != m.sender)
                    && !m.sender.as_str().is_empty()
            })
    }

    /// Whether something of `conv` is still waiting to be sent, or failed to be.
    pub fn waiting_to_send(&self, conv: &ConvId) -> bool {
        self.send_state(conv).is_some() || self.outbox().iter().any(|e| &e.conv == conv)
    }

    /// Takes the arrangement of a cache, keeping what changed since start-up.
    pub(super) fn restore_arrangement(&mut self, arrangement: Arrangement) {
        self.arrangement.merge_cached(arrangement);
        self.resort();
    }
}

#[cfg(test)]
#[path = "arrange_tests.rs"]
mod tests;
