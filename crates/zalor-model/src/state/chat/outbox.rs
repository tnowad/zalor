//! [`State`]'s handling of the queue of unsent messages ([`crate::outbox`]).

use super::State;
use crate::domain::{Message, Preview};
use crate::outbox::{OutboxCommand, OutboxEntry, OutboxState, Progress};
use crate::reactions::Reactions;
use crate::system_line::encode;
use crate::{Command, ConvId, LocalId, Quote, RichText};

impl State {
    /// The queued messages, in the order they go.
    pub fn outbox(&self) -> &[OutboxEntry] {
        &self.outbox.entries
    }

    pub fn outbox_entry(&self, local_id: LocalId) -> Option<&OutboxEntry> {
        self.outbox.entries.iter().find(|e| e.has(local_id))
    }

    /// Whether `local_id` is waiting for its turn (rather than on its way).
    pub fn outbox_waiting(&self, local_id: LocalId) -> bool {
        self.outbox_entry(local_id)
            .is_some_and(|e| e.state == OutboxState::Waiting)
    }

    /// Whether a message or a file is on its way now. Its result is heard only while its
    /// account is signed in, so this, and only this, holds up a change of account: what waits
    /// in the queue stays with its account.
    pub fn sending(&self) -> bool {
        let outside = |id: LocalId| self.outbox_entry(id).is_none();
        self.outbox
            .entries
            .iter()
            .any(|e| e.state == OutboxState::Sending)
            || self.uploads.keys().any(|id| outside(*id))
            || self
                .windows
                .values()
                .flat_map(crate::MessageWindow::iter)
                .filter(|m| m.status == crate::DeliveryStatus::Pending)
                .any(|m| m.local_id.is_none_or(outside))
    }

    /// How many messages go by themselves once they can.
    pub fn outbox_queued(&self) -> usize {
        self.outbox_count(OutboxState::is_automatic)
    }

    /// How many need the user: failed, unconfirmed or held.
    pub fn outbox_stuck(&self) -> usize {
        self.outbox_count(|s| !s.is_automatic())
    }

    fn outbox_count(&self, wanted: impl Fn(&OutboxState) -> bool) -> usize {
        self.outbox
            .entries
            .iter()
            .filter(|e| wanted(&e.state))
            .count()
    }

    /// Progress through a queue of two or more, while one of them is on its way.
    pub fn outbox_progress(&self) -> Option<Progress> {
        let sending = self
            .outbox
            .entries
            .iter()
            .any(|e| e.state == OutboxState::Sending);
        let left = self.outbox_queued();
        let of = self.outbox.done + left;
        (sending && of > 1).then(|| Progress {
            at: self.outbox.done + 1,
            of,
        })
    }

    /// The retry waiting for the user's yes ([`Self::retry_send`] of an unconfirmed message).
    pub fn outbox_question(&self) -> Option<&OutboxEntry> {
        self.outbox_entry(self.outbox.ask?)
    }

    /// The user's answer to [`Self::outbox_question`].
    pub fn answer_outbox_question(&mut self, send: bool) -> Option<Command> {
        let local_id = self.outbox.ask.take()?;
        (send && self.outbox_entry(local_id).is_some())
            .then_some(Command::Outbox(OutboxCommand::Retry { local_id }))
    }

    /// Retries a queued message: an unconfirmed one only after [`Self::answer_outbox_question`].
    pub(crate) fn retry_queued(&mut self, local_id: LocalId) -> Option<Command> {
        let entry = self.outbox_entry(local_id)?;
        let id = entry.id()?;
        match entry.state {
            OutboxState::Sending => None,
            OutboxState::Unconfirmed => {
                self.outbox.ask = Some(id);
                None
            }
            _ => Some(Command::Outbox(OutboxCommand::Retry { local_id: id })),
        }
    }

    /// Sends a message that asks for its disappearing time ([`OutboxState::AskTime`]) with
    /// `ttl_ms` (0 for none).
    pub fn send_with_time(&self, local_id: LocalId, ttl_ms: i64) -> Option<Command> {
        let entry = self.outbox_entry(local_id)?;
        matches!(entry.state, OutboxState::AskTime(_)).then_some(Command::Outbox(
            OutboxCommand::SendWithTime {
                local_id: entry.id()?,
                ttl_ms,
            },
        ))
    }

    /// Asks to take a queued message out of the queue and its conversation. It stays in view
    /// until the client answers: nothing is shown as deleted that may still be sent.
    pub fn delete_queued(&self, local_id: LocalId) -> Option<Command> {
        let entry = self.outbox_entry(local_id)?;
        if entry.state == OutboxState::Sending {
            return None;
        }
        let local_id = entry.id()?;
        Some(Command::Outbox(OutboxCommand::Delete { local_id }))
    }

    /// The answer to [`Self::delete_queued`], or word that what was taken back had left.
    pub(crate) fn outbox_removed(&mut self, local_id: LocalId, removed: bool) {
        if removed {
            self.say_if_unconfirmed(local_id);
            self.drop_queued(local_id);
            return;
        }
        // Nothing to say of one that is not there at all (deleted a moment ago).
        let shown = self
            .windows
            .values()
            .any(|w| w.uid_for_local(local_id).is_some());
        if shown || self.outbox_entry(local_id).is_some() {
            self.set_info(encode(
                "It was already being sent, so it may still arrive. Recall it once it has.",
                "outbox.already_sending",
                &[],
            ));
        }
    }

    /// Asks for a queued text back, to edit it. It stays where it is until the client answers
    /// that it left the queue: a message already on its way is not handed out, or it would be
    /// sent twice.
    pub fn edit_queued(&self, local_id: LocalId) -> Option<Command> {
        let entry = self.outbox_entry(local_id)?;
        if entry.editable.is_none() || entry.state == OutboxState::Sending {
            return None;
        }
        let local_id = entry.id()?;
        Some(Command::Outbox(OutboxCommand::Edit { local_id }))
    }

    /// The answer to [`Self::edit_queued`].
    pub(crate) fn outbox_taken(&mut self, local_id: LocalId, taken: bool) {
        if !taken {
            self.set_info(encode(
                "It is already being sent, so it cannot be edited. Recall it once it has arrived.",
                "outbox.edit_too_late",
                &[],
            ));
            return;
        }
        let Some(entry) = self.outbox_entry(local_id) else {
            return;
        };
        let conv = entry.conv.clone();
        if let Some((text, quote)) = entry.editable.as_deref() {
            let taken = (conv, text.clone(), quote.clone());
            self.outbox.taken.push(taken);
        }
        self.say_if_unconfirmed(local_id);
        self.drop_queued(local_id);
    }

    /// What is taken out of the queue while nobody knows whether it was sent is not claimed
    /// to be gone for the others.
    fn say_if_unconfirmed(&mut self, local_id: LocalId) {
        let unconfirmed = self
            .outbox_entry(local_id)
            .is_some_and(|e| e.state == OutboxState::Unconfirmed);
        if unconfirmed {
            self.set_info(encode(
                "It may have arrived all the same. If it has, recall it.",
                "outbox.maybe_arrived",
                &[],
            ));
        }
    }

    /// The text taken out of `conv`'s queue that waits for its input.
    pub fn taken_back(&self, conv: &ConvId) -> Option<(&RichText, Option<&Quote>)> {
        self.outbox
            .taken
            .iter()
            .find(|(c, ..)| c == conv)
            .map(|(_, text, quote)| (text, quote.as_ref()))
    }

    /// The input of `conv` has [`Self::taken_back`]'s text now.
    pub fn taken_back_done(&mut self, conv: &ConvId) {
        if let Some(at) = self.outbox.taken.iter().position(|(c, ..)| c == conv) {
            self.outbox.taken.remove(at);
        }
    }

    /// Sends everything held for having waited too long.
    pub fn send_held(&self) -> Option<Command> {
        self.outbox
            .entries
            .iter()
            .any(|e| e.state == OutboxState::Held)
            .then_some(Command::Outbox(OutboxCommand::SendHeld))
    }

    /// Stops the sending of what waits.
    pub fn hold_queued(&self) -> Option<Command> {
        self.outbox
            .entries
            .iter()
            .any(|e| e.state == OutboxState::Waiting)
            .then_some(Command::Outbox(OutboxCommand::Hold))
    }

    /// Removes the entry of `local_id` and its unsent rows. Its id in the queue.
    fn drop_queued(&mut self, local_id: LocalId) -> Option<LocalId> {
        let at = self.outbox.entries.iter().position(|e| e.has(local_id))?;
        let entry = self.outbox.entries.remove(at);
        let id = entry.id()?;
        for row in &entry.rows {
            self.uploads.remove(&row.local_id);
            self.remove_unsent(&entry.conv, row.local_id);
        }
        self.mark_changed();
        Some(id)
    }

    fn remove_unsent(&mut self, conv: &ConvId, local_id: LocalId) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_local(local_id) else {
            return;
        };
        if window.by_uid(uid).is_none_or(|m| m.server_id.is_some()) {
            return;
        }
        window.remove(uid);
        let newest = window.iter().last().map(|m| Preview {
            sender: m.sender.clone(),
            text: m.body.preview_text(),
            ts: m.ts,
        });
        if let Some(c) = self.conversations.get_mut(conv) {
            c.last_message = newest;
            c.rev += 1;
            // A contact's chat with no line left is not listed.
            if c.last_message.is_none() {
                self.reposition(conv);
            }
        }
    }

    /// The client's queue, whole.
    pub(crate) fn outbox_changed(&mut self, entries: Vec<OutboxEntry>) {
        let gone = self
            .outbox
            .entries
            .iter()
            .filter(|old| old.state.is_automatic())
            .filter(|old| {
                !entries
                    .iter()
                    .any(|new| old.id().is_some_and(|id| new.has(id)))
            })
            .count();
        self.outbox.done += gone;
        // New ids start above what the queue holds, whatever the clock says.
        let ids = entries.iter().flat_map(|e| &e.rows).map(|r| r.local_id.0);
        self.last_local_id = ids.fold(self.last_local_id, u64::max);
        self.outbox.entries = entries;
        if self.outbox_queued() == 0 {
            self.outbox.done = 0;
        }
        if self.outbox.ask.is_some() && self.outbox_question().is_none() {
            self.outbox.ask = None;
        }
        self.show_outbox();
    }

    pub(crate) fn outbox_other_not_told(&mut self) {
        self.set_error(encode(
            "Another zalor on this computer is sending and could not be told to stop. Close it.",
            "outbox.other_not_told",
            &[],
        ));
    }

    pub(crate) fn outbox_not_saved(&mut self) {
        self.set_error(encode(
            "The disk could not be written. zalor tries again, and asks before sending if it is restarted first.",
            "outbox.not_saved",
            &[],
        ));
    }

    /// The queue gave the newest message of `conv` with the id `from` the id `to`.
    pub(crate) fn local_id_changed(&mut self, conv: &ConvId, from: LocalId, to: LocalId) {
        self.last_local_id = self.last_local_id.max(to.0);
        if let Some(window) = self.windows.get_mut(conv) {
            window.rekey_local(from, to);
        }
        if self.uploads.get(&from).is_some_and(|u| u.conv == *conv)
            && let Some(mut upload) = self.uploads.remove(&from)
        {
            upload.local_id = to;
            self.uploads.insert(to, upload);
        }
        if let Some(quote) = self.pending_quotes.remove(&from) {
            self.pending_quotes.insert(to, quote);
        }
        if let Some(sticker) = self.pending_stickers.remove(&from) {
            self.pending_stickers.insert(to, sticker);
        }
        self.mark_changed();
    }

    /// Gives every queued message its row. Run again when conversations arrive.
    pub(crate) fn show_outbox(&mut self) {
        if self.outbox.entries.is_empty() {
            return;
        }
        let Some(me) = self.my_id().cloned() else {
            return;
        };
        for entry in self.outbox.entries.clone() {
            if !self.conversations.contains_key(&entry.conv) {
                continue;
            }
            let status = entry.state.delivery();
            for row in entry.rows {
                let window = self.windows.entry(entry.conv.clone()).or_default();
                if let Some(uid) = window.uid_for_local(row.local_id) {
                    // A row the server already has keeps what the server said.
                    if window
                        .by_uid(uid)
                        .is_some_and(|m| m.server_id.is_none() && m.status != status)
                    {
                        window.update(uid, |m| m.status = status.clone());
                    }
                    continue;
                }
                let message = Message {
                    uid: self.next_uid(),
                    local_id: Some(row.local_id),
                    server_id: None,
                    sender: me.clone(),
                    outgoing: true,
                    ts: entry.queued_at,
                    body: row.body,
                    status: status.clone(),
                    reactions: Reactions::default(),
                    rev: 0,
                };
                self.touch_preview(&entry.conv, &message);
                self.windows
                    .entry(entry.conv.clone())
                    .or_default()
                    .insert(message);
            }
        }
    }
}
