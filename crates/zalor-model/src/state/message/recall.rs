//! Recall and multi-message actions of the open conversation ([`crate::recall`]): the commands
//! the selection mode's Recall and Forward ask for, with the original's checks first.

use super::State;
use super::msg_actions::forwardable;
use crate::event::Command;
use crate::ids::{ConvId, MsgId};
use crate::recall::{MAX_PER_RECALL, RecallRefusal, recallable, refusal};
use crate::system_line::encode;

impl State {
    /// Whether the account may offer "Recall" for message `uid` of `conv` at `now_ms` (the
    /// original's `canRecall`).
    pub fn can_recall(&self, conv: &ConvId, uid: u64, now_ms: i64) -> bool {
        self.account().is_some()
            && self
                .windows
                .get(conv)
                .and_then(|w| w.by_uid(uid))
                .is_some_and(|m| recallable(m, now_ms))
    }

    /// Whether every one of `uids` can be recalled (`canRecallMulti`; false for none).
    pub fn can_recall_all(&self, conv: &ConvId, uids: &[u64], now_ms: i64) -> bool {
        !uids.is_empty() && uids.iter().all(|u| self.can_recall(conv, *u, now_ms))
    }

    /// The command to recall messages `uids` of `conv` for everyone, or why not. More than
    /// [`MAX_PER_RECALL`] at once is refused like the original does.
    pub fn recall(
        &mut self,
        conv: &ConvId,
        uids: &[u64],
        now_ms: i64,
    ) -> Result<Command, RecallRefusal> {
        if self.account().is_none() || uids.is_empty() {
            return Err(RecallRefusal::Unavailable);
        }
        if uids.len() > MAX_PER_RECALL {
            return Err(RecallRefusal::TooMany);
        }
        let window = self.windows.get(conv).ok_or(RecallRefusal::Unavailable)?;
        let mut msgs: Vec<MsgId> = Vec::new();
        let mut expired = false;
        for uid in uids {
            let m = window.by_uid(*uid).ok_or(RecallRefusal::Unavailable)?;
            match refusal(m, now_ms) {
                Some(RecallRefusal::Expired) => expired = true,
                Some(other) => return Err(other),
                None => {
                    let id = m.server_id.clone().ok_or(RecallRefusal::Unavailable)?;
                    if !msgs.contains(&id) {
                        msgs.push(id);
                    }
                }
            }
        }
        if expired {
            return Err(RecallRefusal::Expired);
        }
        Ok(Command::Recall {
            conv: conv.clone(),
            msgs,
        })
    }

    /// Whether every one of `uids` can be forwarded (the selection bar enables Forward only
    /// then: the original compares the shareable count with the selected count).
    pub fn can_forward_all(&self, conv: &ConvId, uids: &[u64]) -> bool {
        !uids.is_empty()
            && !self.sharing_blocked(conv)
            && self.windows.get(conv).is_some_and(|w| {
                uids.iter().all(|u| {
                    w.by_uid(*u)
                        .is_some_and(|m| m.server_id.is_some() && forwardable(&m.body))
                })
            })
    }

    /// The command to forward messages `uids` of `conv` to `targets`, oldest first (the order
    /// they have in the log), then `note`. `None` when one cannot be forwarded or nobody is
    /// picked.
    pub fn forward_many(
        &mut self,
        conv: &ConvId,
        uids: &[u64],
        targets: &[ConvId],
        note: &str,
    ) -> Option<Command> {
        if !self.can_forward_all(conv, uids) {
            return None;
        }
        let mut picked: Vec<_> = {
            let w = self.windows.get(conv)?;
            uids.iter().filter_map(|u| w.by_uid(*u)).collect()
        };
        picked.sort_by_key(|m| (m.ts, m.uid));
        picked.dedup_by_key(|m| m.uid);
        let msgs: Vec<MsgId> = picked.iter().filter_map(|m| m.server_id.clone()).collect();
        let first = *picked.first().map(|m| &m.uid)?;
        match self.forward(conv, first, targets, note)? {
            Command::Forward {
                conv,
                targets,
                note,
                drop_caption,
                ..
            } => Some(Command::ForwardMany {
                conv,
                msgs,
                targets,
                note,
                drop_caption,
            }),
            _ => None,
        }
    }

    /// Shows `text` in the error banner.
    pub fn show_error(&mut self, text: String) {
        self.set_error(text);
    }

    /// A recall failed on the server: 211 is the original's `STR_ERR_UNDO_211`, anything else
    /// `STR_ERR_UNDO_UNSUCCESS` with the code.
    pub(in crate::state) fn recall_failed(&mut self, code: Option<i64>, reason: &str) {
        let text = match code {
            Some(211) => encode(
                "The current Zalo version of the recipient hasn't supported recalling messages yet",
                "err.recall_old_version",
                &[],
            ),
            Some(code) => encode(
                &format!("Recall of messages failed ({code})"),
                "err.recall_code",
                &[("code", &code.to_string())],
            ),
            None => encode(
                &format!("Recall of messages failed: {reason}"),
                "err.recall",
                &[("e", reason)],
            ),
        };
        self.set_error(text);
    }
}
