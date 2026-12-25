//! What the model tells the on-device history (docs/history.md): every message as it arrives,
//! and every later change to one. The cache writer takes the list with its look at the model and
//! writes it before any queue cursor passes these messages.

use super::State;
use crate::domain::{DeliveryStatus, IncomingMessage, Message};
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
    pub fn history_seed(&self) -> Vec<HistoryOp> {
        let windows: &std::collections::HashMap<ConvId, MessageWindow> = &self.windows;
        windows
            .iter()
            .flat_map(|(conv, w)| w.iter().filter_map(move |m| put(self, conv, m)))
            .collect()
    }

    pub(crate) fn log_history(&mut self, op: HistoryOp) {
        // Kept or not: results on screen lose what goes.
        self.unlist(&op);
        // Whether or not a history is kept, and while stored messages go in.
        self.photo_texts.follow(&op);
        self.gallery_follow(&op);
        if self.history_log.keep && !self.history_log.paused {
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
        if let Some(op) = &op {
            self.gallery_follow(op);
        }
        if keep {
            self.history_log.ops.extend(op);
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
        self.history_log.ops.clear();
    }
}
