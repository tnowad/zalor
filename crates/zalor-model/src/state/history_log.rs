//! What the model tells the on-device history (docs/history.md): every message as it arrives,
//! and every later change to one. The cache writer takes the list with its look at the model and
//! writes it before any queue cursor passes these messages.

use std::collections::HashSet;

use super::{MAX_GONE, PhotoGone, State};
use crate::domain::{DeliveryStatus, IncomingMessage, Message, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::window::MessageWindow;

/// One change of the stored history, in the order the model applied them.
#[derive(Clone, PartialEq, Eq)]
pub enum HistoryOp {
    /// A message the server has, new or changed. `ttl` is its disappearing time (0 = none).
    Put {
        conv: ConvId,
        message: Box<IncomingMessage>,
        ttl: i64,
        /// It came without encryption into an encrypted chat and is marked so.
        plain: bool,
    },
    /// A reaction was added (`icon`) or the user's reactions taken back (`None`).
    React {
        conv: ConvId,
        msg: MsgId,
        user: UserId,
        icon: Option<String>,
        action: Option<String>,
    },
    Recall {
        conv: ConvId,
        msg: MsgId,
    },
    /// Deleted for this account, or disappeared.
    Delete {
        conv: ConvId,
        msg: MsgId,
    },
    /// A live location ended whose message is not on screen.
    LiveEnd {
        conv: ConvId,
        end: super::LiveEnd,
    },
    /// The conversation was deleted: nothing up to `up_to` is kept.
    DropChat {
        conv: ConvId,
        up_to: Timestamp,
    },
}

zalo_redact::redacted_debug!(
    enum HistoryOp {
        Put,
        React,
        Recall,
        Delete,
        DropChat,
        LiveEnd,
    }
);

#[derive(Clone, Default)]
pub(super) struct HistoryLog {
    /// Set by whoever writes the history: without one nothing is collected.
    keep: bool,
    /// Set while what is already stored goes into the model.
    paused: bool,
    ops: Vec<HistoryOp>,
    /// How many were logged so far.
    logged: u64,
    /// Up to which of them they are on the disk ([`State::history_written`]).
    written: u64,
}

fn put(state: &State, conv: &ConvId, m: &Message) -> Option<HistoryOp> {
    if matches!(
        m.status,
        DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
    ) {
        return None;
    }
    Some(HistoryOp::Put {
        conv: conv.clone(),
        ttl: state.message_ttl(m),
        plain: m
            .server_id
            .as_ref()
            .is_some_and(|id| state.is_unencrypted(id)),
        message: Box::new(IncomingMessage {
            server_id: m.server_id.clone()?,
            local_id: m.local_id,
            sender: m.sender.clone(),
            ts: m.ts,
            body: m.body.clone(),
            reactions: m.reactions.clone(),
        }),
    })
}

#[derive(Clone, Default)]
pub(super) struct Removals {
    list: HashSet<PhotoGone>,
    pub(super) mark: u64,
    overflow: bool,
}

impl Removals {
    /// Another account's ids name other messages: what was removed is forgotten, and copies
    /// are stale all the same.
    fn forget(&mut self) {
        self.list.clear();
        self.overflow = false;
        self.mark += 1;
    }

    fn follow(&mut self, op: &HistoryOp) {
        let gone = match op {
            HistoryOp::Recall { conv, msg } | HistoryOp::Delete { conv, msg } => {
                PhotoGone::Message(conv.clone(), msg.clone())
            }
            HistoryOp::Put { conv, message, .. } if message.body == MessageBody::Recalled => {
                PhotoGone::Message(conv.clone(), message.server_id.clone())
            }
            HistoryOp::DropChat { conv, up_to } => PhotoGone::Chat(conv.clone(), *up_to),
            _ => return,
        };
        // One told twice is one removal.
        if self.overflow || self.list.insert(gone) {
            self.mark += 1;
        }
        if self.list.len() > MAX_GONE {
            self.list.clear();
            self.overflow = true;
        }
    }
}

impl State {
    /// Collect [`HistoryOp`]s from now on.
    pub fn keep_history(&mut self) {
        self.history_log.keep = true;
    }

    pub fn keeps_history(&self) -> bool {
        self.history_log.keep
    }

    /// The changes since the last call, oldest first.
    pub fn take_history_ops(&mut self) -> Vec<HistoryOp> {
        std::mem::take(&mut self.history_log.ops)
    }

    /// Every loaded message, for a history that does not exist yet.
    pub fn history_seed(&mut self) -> Vec<HistoryOp> {
        let windows: &std::collections::HashMap<ConvId, MessageWindow> = &self.windows;
        let ops: Vec<HistoryOp> = windows
            .iter()
            .flat_map(|(conv, w)| w.iter().filter_map(|m| put(self, conv, m)))
            .collect();
        for op in &ops {
            self.note_logged(op);
        }
        ops
    }

    /// The number of the newest change logged: what [`Self::take_history_ops`] and
    /// [`Self::history_seed`] have given reaches to here.
    pub fn history_mark(&self) -> u64 {
        self.history_log.logged
    }

    /// Everything up to `mark` ([`Self::history_mark`]) is in the history on the disk.
    pub fn history_written(&mut self, mark: u64) {
        self.history_log.written = self.history_log.written.max(mark);
    }

    /// What was logged and not written is dropped: it never will be.
    pub fn history_lost(&mut self) {
        for window in self.windows.values_mut() {
            window.lose_unsaved(self.history_log.written);
        }
    }

    pub(super) fn history_saved_to(&self) -> u64 {
        self.history_log.written
    }

    /// Remembers that the row `op` changes is not on the disk yet.
    fn note_logged(&mut self, op: &HistoryOp) {
        self.history_log.logged += 1;
        let (conv, msg) = match op {
            HistoryOp::Put { conv, message, .. } => (conv, &message.server_id),
            HistoryOp::React { conv, msg, .. }
            | HistoryOp::Recall { conv, msg }
            | HistoryOp::Delete { conv, msg } => (conv, msg),
            HistoryOp::LiveEnd { .. } | HistoryOp::DropChat { .. } => return,
        };
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_server(msg)
        {
            window.note_unsaved(self.history_log.logged, uid, self.history_log.written);
        }
    }

    /// Moves on with every removal from the history: a recall, "delete for me", expiry, a
    /// cleared or deleted chat, the local history deleted. A copy of what messages hold, kept
    /// outside the model, is stale when this has moved.
    pub fn removals_mark(&self) -> u64 {
        self.removals.mark
    }

    /// What those removals took, since the process started: what is still to be read from the
    /// stored history may hold it yet. `None` when there were too many to keep.
    pub fn removed(&self) -> Option<&HashSet<PhotoGone>> {
        (!self.removals.overflow).then_some(&self.removals.list)
    }

    pub(crate) fn log_history(&mut self, op: HistoryOp) {
        self.removals.follow(&op);
        // Kept or not: results on screen lose what goes.
        self.unlist(&op);
        // Whether or not a history is kept, and while stored messages go in.
        self.photo_texts.follow(&op);
        self.gallery_follow(&op);
        if self.history_log.keep && !self.history_log.paused {
            self.note_logged(&op);
            self.history_log.ops.push(op);
        }
    }

    /// Logs the loaded message of row `uid` as it is now.
    pub(crate) fn log_message(&mut self, conv: &ConvId, uid: u64) {
        let keep = self.history_log.keep && !self.history_log.paused;
        if !keep && !self.gallery().wanted {
            return;
        }
        let op = self
            .windows
            .get(conv)
            .and_then(|w| w.by_uid(uid))
            .and_then(|m| put(self, conv, m));
        if let Some(op) = op {
            self.log_history(op);
        }
    }

    /// Runs `apply` without logging: what it puts into the model is stored already.
    pub(super) fn without_history<R>(&mut self, apply: impl FnOnce(&mut Self) -> R) -> R {
        let before = std::mem::replace(&mut self.history_log.paused, true);
        let out = apply(self);
        self.history_log.paused = before;
        out
    }

    pub(super) fn history_logged(&self) -> usize {
        self.history_log.ops.len()
    }

    /// What a message that could not be applied logged.
    pub(super) fn drop_history_since(&mut self, logged: usize) {
        self.history_log.ops.truncate(logged);
    }

    pub(super) fn clear_history_log(&mut self) {
        self.removals.forget();
        self.history_log.ops.clear();
    }
}
