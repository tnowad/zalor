//! Message reactions, as Zalo counts them.
//!
//! In Zalo a user can react to a message many times, with the same icon or different ones; each
//! tap adds one to that user's count for that icon (`{uid: {rType: count}}` in the official
//! client). Taking reactions back removes all of the user's reactions on the message at once.
//! The model keeps, per message, a map icon → user → count ([`Reactions`]).
//!
//! The own reactions are optimistic: [`State::react`] applies them at once and remembers them as
//! pending. The server's echo of an own reaction settles a pending one instead of counting twice;
//! a failure (`ReactionFailed`) rolls it back.

use crate::system_line::encode;
use std::collections::{BTreeMap, VecDeque};

use crate::event::Command;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::state::State;

/// Pending own reactions kept for echoes and rollbacks.
const MAX_PENDING: usize = 200;
/// Applied server reactions remembered per message.
const MAX_APPLIED: usize = 100;
/// Different icons on one message: a sender can make up as many as they like.
const MAX_ICONS: usize = 64;
/// Bursts kept for the log to pick up on its next frame.
const MAX_BURSTS: usize = 32;

/// The reactions on one message: icon (an emoji, or Zalo's icon text when it has no emoji) →
/// user → how many times they reacted with it.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reactions {
    by_icon: BTreeMap<String, BTreeMap<UserId, u32>>,
    /// Each user's latest icon (Zalo's `currentIcon` for the account).
    last: BTreeMap<UserId, String>,
    /// Order in which icons first appeared (ties in the summary keep it).
    seen: Vec<String>,
    /// Ids of the server reactions counted or removed here, newest last: the same one coming
    /// again (the queue is pulled again after a restart) changes nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    applied: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct Reactions {}
);

impl Reactions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.by_icon.is_empty()
    }

    /// Notes the server reaction `action`; `false` when it was already applied.
    pub fn note_applied(&mut self, action: &str) -> bool {
        if self.was_applied(action) {
            return false;
        }
        if self.applied.len() >= MAX_APPLIED {
            self.applied.remove(0);
        }
        self.applied.push(action.to_owned());
        true
    }

    pub fn was_applied(&self, action: &str) -> bool {
        self.applied.iter().any(|a| a == action)
    }

    /// `user` reacted `count` more times with `icon`.
    pub fn add(&mut self, icon: &str, user: &UserId, count: u32) {
        if count == 0 || icon.is_empty() {
            return;
        }
        if !self.seen.iter().any(|s| s == icon) {
            if self.seen.len() >= MAX_ICONS {
                return;
            }
            self.seen.push(icon.to_owned());
        }
        *self
            .by_icon
            .entry(icon.to_owned())
            .or_default()
            .entry(user.clone())
            .or_default() += count;
        self.last.insert(user.clone(), icon.to_owned());
    }

    /// Takes `count` of `user`'s `icon` reactions back (a rollback).
    pub fn subtract(&mut self, icon: &str, user: &UserId, count: u32) {
        if let Some(users) = self.by_icon.get_mut(icon) {
            if let Some(n) = users.get_mut(user) {
                *n = n.saturating_sub(count);
                if *n == 0 {
                    users.remove(user);
                }
            }
            if users.is_empty() {
                self.by_icon.remove(icon);
                self.seen.retain(|s| s != icon);
            }
        }
        if self.last.get(user).is_some_and(|l| l == icon) {
            match self.of_user(user).last() {
                Some(&(icon, _)) => {
                    let icon = icon.to_owned();
                    self.last.insert(user.clone(), icon);
                }
                None => {
                    self.last.remove(user);
                }
            }
        }
    }

    /// Removes every reaction of `user`. Returns what they had, for a rollback.
    pub fn remove_user(&mut self, user: &UserId) -> Vec<(String, u32)> {
        let mine: Vec<(String, u32)> = self
            .of_user(user)
            .into_iter()
            .map(|(i, n)| (i.to_owned(), n))
            .collect();
        for (icon, _) in &mine {
            if let Some(users) = self.by_icon.get_mut(icon) {
                users.remove(user);
                if users.is_empty() {
                    self.by_icon.remove(icon);
                    self.seen.retain(|s| s != icon);
                }
            }
        }
        self.last.remove(user);
        mine
    }

    /// The users who reacted with `icon` and their counts.
    pub fn users(&self, icon: &str) -> impl Iterator<Item = (&UserId, u32)> {
        self.by_icon
            .get(icon)
            .into_iter()
            .flatten()
            .map(|(u, n)| (u, *n))
    }

    /// The icon → users map.
    pub fn by_icon(&self) -> &BTreeMap<String, BTreeMap<UserId, u32>> {
        &self.by_icon
    }

    /// `user`'s icons with their counts, most used first.
    pub fn of_user(&self, user: &UserId) -> Vec<(&str, u32)> {
        let mut out: Vec<(&str, u32)> = self
            .by_icon
            .iter()
            .filter_map(|(icon, users)| users.get(user).map(|n| (icon.as_str(), *n)))
            .collect();
        out.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        out
    }

    /// `user`'s latest icon, if they reacted.
    pub fn last_of(&self, user: &UserId) -> Option<&str> {
        self.last.get(user).map(String::as_str)
    }

    /// Icons with their total counts, most used first (ties: first seen first).
    pub fn summary(&self) -> Vec<(&str, u32)> {
        let mut out: Vec<(&str, u32)> = self
            .seen
            .iter()
            .filter_map(|icon| {
                self.by_icon
                    .get(icon)
                    .map(|users| (icon.as_str(), users.values().sum()))
            })
            .collect();
        out.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        out
    }

    /// Every reaction counted (a user's three taps count three).
    pub fn total(&self) -> u32 {
        self.by_icon.values().flat_map(|u| u.values()).sum()
    }

    /// The people who reacted, with their total counts: most first, ties by user id.
    pub fn people(&self) -> Vec<(&UserId, u32)> {
        let mut totals: BTreeMap<&UserId, u32> = BTreeMap::new();
        for users in self.by_icon.values() {
            for (u, n) in users {
                *totals.entry(u).or_default() += n;
            }
        }
        let mut out: Vec<(&UserId, u32)> = totals.into_iter().collect();
        out.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        out
    }
}

/// An own reaction sent and not yet echoed by the server.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PendingReaction {
    pub(crate) conv: ConvId,
    pub(crate) msg: MsgId,
    /// `None`: the own reactions were removed; `before` holds them for a rollback.
    icon: Option<String>,
    before: Vec<(String, u32)>,
}

zalo_redact::redacted_debug!(struct PendingReaction { conv, msg });

/// A reaction just added to a loaded message, for the log to animate (Zalo PC plays a burst of
/// the icon over the react button).
#[derive(Clone, PartialEq, Eq)]
pub struct ReactionBurst {
    pub conv: ConvId,
    /// The message's row id.
    pub uid: u64,
    pub icon: String,
    pub source: BurstSource,
    /// When it arrived, once [`State::stamp_reaction_bursts`] said; `None` for one not told.
    pub at: Option<Timestamp>,
}

zalo_redact::redacted_debug!(struct ReactionBurst { conv, uid, source });

/// Where a [`ReactionBurst`] came from. The Android app does not animate the account's own
/// reactions made on another device; Zalo PC does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurstSource {
    /// Made here.
    Local,
    /// The account's own, from another device.
    OwnElsewhere,
    /// Somebody else's.
    Other,
}

/// The latest [`ReactionBurst`]s, numbered so a reader takes each once. Not kept on disk:
/// reactions that come with loaded history are never in here.
#[derive(Clone, Default)]
pub(crate) struct ReactionBursts {
    total: u64,
    recent: VecDeque<ReactionBurst>,
}

impl State {
    /// How many reaction bursts there have been.
    pub fn reaction_burst_count(&self) -> u64 {
        self.reaction_bursts.total
    }

    /// The bursts after the first `seen`, oldest first (the newest [`MAX_BURSTS`] of them).
    pub fn reaction_bursts_since(&self, seen: u64) -> impl Iterator<Item = &ReactionBurst> {
        let bursts = &self.reaction_bursts;
        let new = usize::try_from(bursts.total.saturating_sub(seen)).unwrap_or(usize::MAX);
        bursts
            .recent
            .iter()
            .skip(bursts.recent.len().saturating_sub(new))
    }

    /// Tells the bursts not told yet that they arrived `now`: the model reads no clock. One
    /// drawn long after it arrived (the window was hidden) is past and not animated.
    pub fn stamp_reaction_bursts(&mut self, now: Timestamp) {
        for burst in self.reaction_bursts.recent.iter_mut().rev() {
            if burst.at.is_some() {
                break;
            }
            burst.at = Some(now);
        }
    }

    fn note_burst(&mut self, conv: &ConvId, uid: u64, icon: &str, source: BurstSource) {
        let bursts = &mut self.reaction_bursts;
        if bursts.recent.len() >= MAX_BURSTS {
            bursts.recent.pop_front();
        }
        bursts.recent.push_back(ReactionBurst {
            conv: conv.clone(),
            uid,
            icon: icon.to_owned(),
            source,
            at: None,
        });
        bursts.total += 1;
    }
}

impl State {
    /// Reacts to the message `uid` of `conv` with `icon` (one more), or with `None` takes all the
    /// own reactions on it back. Applied at once; the returned command sends it.
    /// `None` when signed out, the message is unknown or not on the server yet, or there is
    /// nothing to take back.
    pub fn react(&mut self, conv: &ConvId, uid: u64, icon: Option<&str>) -> Option<Command> {
        let me = self.account()?.user_id.clone();
        let window = self.windows.get_mut(conv)?;
        let msg = window.by_uid(uid)?.server_id.clone()?;
        if icon.is_none() && window.by_uid(uid)?.reactions.of_user(&me).is_empty() {
            return None;
        }
        let mut before = Vec::new();
        window.update(uid, |m| match icon {
            Some(icon) => m.reactions.add(icon, &me, 1),
            None => before = m.reactions.remove_user(&me),
        });
        if let Some(icon) = icon {
            self.note_burst(conv, uid, icon, BurstSource::Local);
        }
        if self.pending_reactions.len() >= MAX_PENDING {
            self.pending_reactions.remove(0);
        }
        self.pending_reactions.push(PendingReaction {
            conv: conv.clone(),
            msg: msg.clone(),
            icon: icon.map(str::to_owned),
            before,
        });
        Some(Command::React {
            conv: conv.clone(),
            msg,
            emoji: icon.map(str::to_owned),
        })
    }

    /// Whether the server reaction `action` on `msg` is already counted or removed here.
    pub fn reaction_applied(&self, conv: &ConvId, msg: &MsgId, action: &str) -> bool {
        self.messages(conv)
            .and_then(|w| w.by_server_id(msg))
            .is_some_and(|m| m.reactions.was_applied(action))
    }

    /// A reaction from the server (`ReactionChanged`): `Some` adds one, `None` removes all of
    /// `user`'s reactions. An echo of a pending own reaction only settles it.
    pub(crate) fn reaction_changed(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        user: &UserId,
        icon: Option<String>,
        action: Option<&str>,
    ) {
        let icon_seen = icon.clone();
        if let Some(icon) = &icon {
            self.note_trimmed_reaction(conv, msg, user, icon);
        }
        // Noted also for the echo of an own reaction, which only settles the pending one.
        if let Some(action) = action
            && let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_server(msg)
        {
            let mut new = true;
            window.update(uid, |m| new = m.reactions.note_applied(action));
            if !new {
                return;
            }
        }
        self.log_history(crate::HistoryOp::React {
            conv: conv.clone(),
            msg: msg.clone(),
            user: user.clone(),
            icon: icon.clone(),
            action: action.map(str::to_owned),
        });
        if self.my_id() == Some(user)
            && let Some(i) = self
                .pending_reactions
                .iter()
                .position(|p| &p.conv == conv && &p.msg == msg && p.icon == icon)
        {
            self.pending_reactions.remove(i);
            return;
        }
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_server(msg)
        {
            window.update(uid, |m| match icon {
                Some(icon) => m.reactions.add(&icon, user, 1),
                None => {
                    m.reactions.remove_user(user);
                }
            });
            if let Some(icon) = &icon_seen {
                let source = if self.my_id() == Some(user) {
                    BurstSource::OwnElsewhere
                } else {
                    BurstSource::Other
                };
                self.note_burst(conv, uid, icon, source);
            }
        }
        self.note_reaction_line(conv, msg, user, icon_seen.as_deref());
        self.note_notice_reaction(conv, msg, user, icon_seen.as_deref());
    }

    /// A [`Command::React`] failed: the optimistic change is undone and `reason` shown.
    pub(crate) fn reaction_failed(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        icon: Option<&str>,
        reason: &str,
    ) {
        let me = self.my_id().cloned();
        let pending = self
            .pending_reactions
            .iter()
            .rposition(|p| &p.conv == conv && &p.msg == msg && p.icon.as_deref() == icon)
            .map(|i| self.pending_reactions.remove(i));
        if let (Some(me), Some(pending)) = (me, pending)
            && let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_server(msg)
        {
            window.update(uid, |m| match &pending.icon {
                Some(icon) => m.reactions.subtract(icon, &me, 1),
                None => {
                    for (icon, n) in &pending.before {
                        m.reactions.add(icon, &me, *n);
                    }
                }
            });
        }
        self.set_error(encode(
            &format!("Could not react to the message: {reason}"),
            "err.react",
            &[("e", reason)],
        ));
    }
}
