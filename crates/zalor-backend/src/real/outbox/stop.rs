//! What stops messages that wait: a chat deleted or left, a person blocked, a quoted message
//! recalled, a cancelled upload, "stop".

use std::sync::Arc;

use zalor_model::{ClientEvent, ConvId, LocalId, MsgId};
use zalor_ui::EventSink;

use super::others::Stop;
use super::{Outbox, QUOTE_RECALLED, announce, hold};
use crate::real::attach::Attachments;
use crate::real::e2ee::trust::STATE_UNKNOWN;
use crate::real::files::Fence;
use crate::real::stores::outbox_store::{Item, Payload, Saved};

impl Outbox {
    /// Nothing more of `conv` is sent by itself: each message of it waits for the user.
    /// Returns what is being sent already (its ids, and whether they are uploads).
    pub(super) fn stop_chat(
        self: &Arc<Self>,
        conv: &ConvId,
        why: &str,
        until: i64,
        attachments: &Attachments,
        events: &EventSink,
        fence: &Fence,
    ) -> (Vec<(u64, bool)>, Vec<LocalId>) {
        let (conv_name, why_name) = (conv.as_str().to_owned(), why.to_owned());
        let note = Stop::Chat {
            conv: conv_name,
            why: why_name,
        };
        self.tell_sender(note, events, fence);
        let mut inner = self.lock();
        let mut frozen = Vec::new();
        let mut sending = Vec::new();
        for at in 0..inner.items.len() {
            let item = &inner.items[at];
            if item.conv != conv.as_str() || item.queued_at > until {
                continue;
            }
            let (key, before) = (item.ids.first().copied(), item.state.clone());
            let item = &mut inner.items[at];
            match item.state {
                Saved::Waiting | Saved::Held | Saved::AskTime(_) => {
                    item.state = Saved::Failed(why.to_owned());
                }
                Saved::Sending => {
                    item.or_else = Some(Saved::Failed(why.to_owned()));
                    let upload = !item.payload.files().is_empty();
                    sending.extend(item.ids.iter().map(|&id| (id, upload)));
                }
                // It would go when the key store opens.
                Saved::Failed(ref reason) if reason == STATE_UNKNOWN => {
                    item.state = Saved::Failed(why.to_owned());
                }
                Saved::Unconfirmed | Saved::Failed(_) => continue,
            }
            if let Some(key) = key {
                inner.freeze(key, before);
                frozen.push(key);
            }
        }
        // All at once and before the queue is let go of: nothing of these starts.
        let uploads = sending.iter().filter(|(_, upload)| *upload);
        let uploads: Vec<_> = uploads.map(|&(id, _)| LocalId(id)).collect();
        let late = attachments.cancel_all(&uploads);
        if !frozen.is_empty() {
            self.take_back_write(&mut inner, Vec::new(), frozen, Vec::new(), events, fence);
            announce(&inner, events, fence);
        }
        (sending, late)
    }

    /// [`Self::stop_chat`], with what is on its way: an upload whose sending request is not
    /// made is stopped, and what may still arrive is said.
    pub(super) fn stop_and_say(
        self: &Arc<Self>,
        conv: &ConvId,
        why: &str,
        until: i64,
        attachments: &Attachments,
        events: &EventSink,
        fence: &Fence,
    ) {
        let (sending, late) = self.stop_chat(conv, why, until, attachments, events, fence);
        for (id, upload) in sending {
            let local_id = LocalId(id);
            // A file whose sending request is not made yet is stopped for certain.
            if !upload || late.contains(&local_id) {
                let event = ClientEvent::OutboxRemoved {
                    local_id,
                    removed: false,
                };
                fence.send(|| crate::real::emit_to(events, event));
            }
        }
    }

    /// The user cancelled an upload that is on its way: kept with it, so that a send tried
    /// again, also after a restart, is cancelled too.
    pub(super) fn note_cancel(self: &Arc<Self>, id: u64, events: &EventSink, fence: &Fence) {
        let mut inner = self.lock();
        let Some(at) = inner.find(id) else {
            return;
        };
        let item = &mut inner.items[at];
        if item.state == Saved::Sending && !item.cancelled.contains(&id) {
            item.cancelled.push(id);
            self.take_back_write(
                &mut inner,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                events,
                fence,
            );
        }
    }

    /// Whether `item`, picked to be sent, was stopped since.
    pub(super) fn is_stopped(&self, item: &Item) -> bool {
        let inner = self.lock();
        let id = item.ids.first().and_then(|&id| inner.find(id));
        id.is_some_and(|at| inner.items[at].or_else.is_some())
    }

    /// `msg` was recalled: a waiting reply to it loses the quote, with its copy of the
    /// recalled words, and waits for the user.
    pub(super) fn recalled(
        self: &Arc<Self>,
        conv: &ConvId,
        msg: &MsgId,
        events: &EventSink,
        fence: &Fence,
    ) {
        let (conv_name, msg_name) = (conv.as_str().to_owned(), msg.to_string());
        let note = Stop::Recalled {
            conv: conv_name,
            msg: msg_name,
        };
        self.tell_sender(note, events, fence);
        let mut inner = self.lock();
        let mut frozen = Vec::new();
        for at in 0..inner.items.len() {
            let item = &mut inner.items[at];
            if item.conv != conv.as_str() {
                continue;
            }
            let (key, before) = (item.ids.first().copied(), item.state.clone());
            if let Payload::Rich { quote, .. } = &mut item.payload
                && quote.as_ref().is_some_and(|q| q.msg == *msg)
            {
                *quote = None;
                if item.state == Saved::Sending {
                    item.or_else = Some(Saved::Failed(QUOTE_RECALLED.to_owned()));
                } else if item.state != Saved::Unconfirmed {
                    item.state = Saved::Failed(QUOTE_RECALLED.to_owned());
                }
                if let Some(key) = key {
                    inner.freeze(key, before);
                    frozen.push(key);
                }
            }
        }
        if !frozen.is_empty() {
            self.take_back_write(&mut inner, Vec::new(), frozen, Vec::new(), events, fence);
            announce(&inner, events, fence);
        }
    }

    /// Holds what would go by itself of what was queued up to `until`.
    pub(super) fn hold_until(self: &Arc<Self>, until: i64, events: &EventSink, fence: &Fence) {
        let mut inner = self.lock();
        let mut held = Vec::new();
        for at in 0..inner.items.len() {
            let item = &mut inner.items[at];
            if item.queued_at > until {
                continue;
            }
            let (key, before, stop) = (
                item.ids.first().copied(),
                item.state.clone(),
                item.or_else.is_some(),
            );
            hold(item);
            if (item.state != before || item.or_else.is_some() != stop)
                && let Some(key) = key
            {
                inner.freeze(key, before);
                held.push(key);
            }
        }
        self.take_back_write(&mut inner, Vec::new(), held, Vec::new(), events, fence);
        announce(&inner, events, fence);
    }
}
