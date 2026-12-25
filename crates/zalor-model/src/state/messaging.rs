//! Messages of a conversation: history, sending, receiving and reconciling.

use super::{HISTORY_PAGE, HistoryOp, MAX_WINDOW_MESSAGES, Rejected, State};
use crate::window::MessageWindow;

/// The most withdrawn messages held until they are taken.
const MAX_WITHDRAWN: usize = 256;
/// Recalls remembered for messages that have not arrived.
const MAX_RECALLED_EARLY: usize = 500;
use crate::account::e2ee::{GROUP_UNREADABLE_TEXT, UNREADABLE_TEXT};
use crate::attach::Upload;
use crate::compose::{Quote, RichText, StickerInfo};
use crate::domain::{DeliveryStatus, IncomingMessage, Message, MessageBody, Preview, Sticker};
use crate::event::Command;
use crate::ids::{ConvId, LocalId, MsgId, Timestamp};
use crate::reactions::Reactions;
use crate::system_line::encode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ingest {
    Duplicate,
    Reconciled,
    NewIncoming,
    NewOutgoing,
}

impl State {
    /// The sender recalled `msg`.
    /// Rewrites a system line (its `rev` moves, so the log lays it out again).
    pub(super) fn notice_updated(&mut self, conv: &ConvId, msg: &MsgId, text: String) {
        self.replace_body(conv, msg, MessageBody::Notice(text), |old| {
            matches!(old, MessageBody::Notice(_))
        });
    }

    /// Only the placeholder is replaced: a recalled or deleted row stays as it is.
    pub(super) fn message_revealed(&mut self, conv: &ConvId, msg: &MsgId, body: MessageBody) {
        self.replace_body(conv, msg, body, |old| {
            matches!(old, MessageBody::Text(t)
                if t == UNREADABLE_TEXT || t == GROUP_UNREADABLE_TEXT)
        });
    }

    /// Gives the message `msg` the body `body` when `replaces` says so of its old one, and the
    /// chat list's preview with it.
    fn replace_body(
        &mut self,
        conv: &ConvId,
        msg: &MsgId,
        body: MessageBody,
        replaces: impl Fn(&MessageBody) -> bool,
    ) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        let updated = window
            .update(uid, |m| {
                if replaces(&m.body) {
                    m.body = body;
                }
            })
            .cloned();
        self.log_message(conv, uid);
        if let Some(m) = updated
            && let Some(c) = self.conversations.get_mut(conv)
            && c.last_message.as_ref().is_some_and(|p| p.ts == m.ts)
        {
            c.last_message = Some(Preview {
                sender: m.sender.clone(),
                text: m.body.preview_text(),
                ts: m.ts,
            });
            c.rev += 1;
        }
    }

    /// The messages recalled, deleted or disappeared since the last call: what was already told
    /// about them (a notification) is to go.
    pub fn take_withdrawn(&mut self) -> Vec<(ConvId, MsgId)> {
        std::mem::take(&mut self.withdrawn)
    }

    pub(in crate::state) fn withdraw(&mut self, conv: &ConvId, msg: &MsgId) {
        // Where nothing takes them, only the latest are of use.
        if self.withdrawn.len() >= MAX_WITHDRAWN {
            self.withdrawn.remove(0);
        }
        self.withdrawn.push((conv.clone(), msg.clone()));
        self.planner_scrub(conv, Some(msg));
    }

    pub(super) fn message_recalled(&mut self, conv: &ConvId, msg: &MsgId) {
        self.withdraw(conv, msg);
        self.log_history(HistoryOp::Recall {
            conv: conv.clone(),
            msg: msg.clone(),
        });
        let found = self
            .windows
            .get_mut(conv)
            .and_then(|w| w.uid_for_server(msg).map(|uid| (w, uid)));
        // The recall can be pushed while the message is still in a backlog being pulled.
        let Some((window, uid)) = found else {
            if !self.was_recalled(conv, msg) {
                if self.recalled_early.len() >= MAX_RECALLED_EARLY {
                    self.recalled_early.pop_front();
                }
                self.recalled_early.push_back((conv.clone(), msg.clone()));
            }
            return;
        };
        let updated = window
            .update(uid, |m| {
                m.body = MessageBody::Recalled;
                m.reactions = Reactions::default();
            })
            .cloned();
        if let Some(m) = updated
            && let Some(c) = self.conversations.get_mut(conv)
            && c.last_message.as_ref().is_some_and(|p| p.ts == m.ts)
        {
            c.last_message = Some(Preview {
                sender: m.sender.clone(),
                text: m.body.preview_text(),
                ts: m.ts,
            });
            c.rev += 1;
        }
    }

    pub(crate) fn was_recalled(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.recalled_early
            .iter()
            .any(|(c, m)| c == conv && m == msg)
    }

    /// Whether a message that is not in the log is nothing new all the same: it was recalled
    /// before it arrived, or it was saved in an earlier run and no longer fits in the cache (the
    /// queue is pulled again after a restart).
    pub fn is_old_news(&self, conv: &ConvId, msg: &MsgId, ts: Timestamp) -> bool {
        self.was_recalled(conv, msg)
            || self.windows.get(conv).is_some_and(|w| {
                w.saved_floor.is_some_and(|floor| ts < floor) || w.forgot(msg).is_some()
            })
    }

    /// Asks for the page before the oldest loaded message, unless one is in flight, there is none,
    /// or no loaded message has a server id to page from. Uses the newest event time as "now"
    /// (see [`Self::request_older_at`]).
    pub fn request_older(&mut self, conv: &ConvId) -> Option<Command> {
        let now = self.clock;
        self.request_older_at(conv, now)
    }

    /// The user left `conv`: its window goes back to the usual size.
    pub(super) fn shrink_window(&mut self, conv: &ConvId) {
        if let Some(window) = self.windows.get_mut(conv) {
            window.extra = 0;
        }
        self.prune_window(conv);
    }

    /// [`Self::request_older`] with the current time, which the cloud segment log's five-minute
    /// polling rule needs ([`crate::segments::SegmentLog::check_scroll_top`]). The log can end
    /// the request without a call: nothing older exists on the server (the window stops
    /// offering older pages), or the cursor is a message learned from polling a moment ago
    /// (nothing is requested now; scrolling up asks again).
    pub fn request_older_at(&mut self, conv: &ConvId, now: Timestamp) -> Option<Command> {
        let window = self.windows.get(conv)?;
        if !window.has_older || window.loading_older {
            return None;
        }
        // Without a server message there is no cursor; `before: None` would load the newest page
        // again rather than an older one.
        let before = window.oldest_server_id().cloned()?;
        // A group's older pages come from the server, but not what was only let go of here:
        // that is on this device. (A 1-1 chat's pages all are.)
        let oldest = window
            .iter()
            .find(|m| m.server_id.as_ref() == Some(&before));
        if let Some(down_to) = window.trimmed_to
            && oldest.is_some_and(|m| m.ts > down_to)
            && self
                .conversations
                .get(conv)
                .is_some_and(crate::Conversation::is_group)
        {
            self.windows.get_mut(conv)?.loading_older = true;
            return Some(Command::LoadTrimmedHistory {
                conv: conv.clone(),
                before,
                down_to,
                limit: HISTORY_PAGE,
            });
        }
        if let Some(id) = crate::segments::numeric_id(&before) {
            let verdict = self.segments.check_scroll_top(conv, id, now);
            if verdict.nothing_older {
                self.windows.get_mut(conv)?.has_older = false;
                return None;
            }
            if verdict.prevent_cloud {
                return None;
            }
        }
        self.windows.get_mut(conv)?.loading_older = true;
        Some(Command::LoadHistory {
            conv: conv.clone(),
            before: Some(before),
            limit: HISTORY_PAGE,
        })
    }

    /// Inserts `text` as a pending outgoing message and returns the command that sends it.
    /// Returns `None` when signed out, the conversation is unknown or the text is blank.
    pub fn send_text(&mut self, conv: &ConvId, text: &str, now: Timestamp) -> Option<Command> {
        if text.trim().is_empty() {
            return None;
        }
        let local_id = self.insert_pending(conv, MessageBody::Text(text.to_owned()), now)?;
        Some(Command::SendText {
            conv: conv.clone(),
            local_id,
            text: text.to_owned(),
        })
    }

    /// Like [`Self::send_text`] for text with styles or mentions and/or a reply quote. Plain text
    /// without a quote becomes [`Command::SendText`].
    pub fn send_rich(
        &mut self,
        conv: &ConvId,
        text: RichText,
        quote: Option<Quote>,
        now: Timestamp,
    ) -> Option<Command> {
        if text.is_plain() && quote.is_none() {
            return self.send_text(conv, &text.text, now);
        }
        if text.text.trim().is_empty() {
            return None;
        }
        let text = text.sanitized();
        // The pending row shows the reply's quote as the server's echo will.
        let shown = RichText {
            quote: quote.as_ref().map(|q| crate::content::ReplyQuote {
                sender: Some(q.owner.clone()),
                msg: Some(q.msg.clone()),
                text: q.preview.clone(),
                thumb_url: None,
            }),
            ..text.clone()
        };
        let body = if shown.is_plain() && shown.quote.is_none() {
            MessageBody::Text(shown.text)
        } else {
            MessageBody::RichText(shown)
        };
        let local_id = self.insert_pending(conv, body, now)?;
        if let Some(quote) = &quote {
            self.pending_quotes.insert(local_id, quote.clone());
        }
        Some(Command::SendRich {
            conv: conv.clone(),
            local_id,
            text,
            quote,
        })
    }

    /// Sends a catalogue sticker (shown right away as a pending sticker message).
    pub fn send_sticker(
        &mut self,
        conv: &ConvId,
        sticker: StickerInfo,
        source: crate::sticker::StickerSource,
        now: Timestamp,
    ) -> Option<Command> {
        let body = MessageBody::Sticker(Sticker {
            id: sticker.id,
            category: sticker.cate_id,
            url: sticker.url.clone(),
        });
        let local_id = self.insert_pending(conv, body, now)?;
        self.composer.used(&sticker);
        self.pending_stickers
            .insert(local_id, (sticker.clone(), source.clone()));
        Some(Command::SendSticker {
            conv: conv.clone(),
            local_id,
            sticker,
            source,
        })
    }

    /// Inserts `body` as a pending outgoing message of `conv`. `None` when signed out or the
    /// conversation is unknown.
    pub(super) fn insert_pending(
        &mut self,
        conv: &ConvId,
        body: MessageBody,
        now: Timestamp,
    ) -> Option<LocalId> {
        if !self.conversations.contains_key(conv) {
            return None;
        }
        let me = self.account()?.user_id.clone();
        let local_id = self.next_local_id(now);
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: Some(local_id),
            server_id: None,
            sender: me,
            outgoing: true,
            ts: now,
            body,
            status: DeliveryStatus::Pending,
            reactions: Reactions::default(),
            rev: 0,
        };
        self.touch_preview(conv, &message);
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        self.count_use(conv, now);
        self.stamp_ttl(conv, uid);
        self.prune_window(conv);
        Some(local_id)
    }

    /// Re-sends a failed message of our own with the same local id.
    pub fn retry_send(&mut self, conv: &ConvId, local_id: LocalId) -> Option<Command> {
        // A queued message is retried by whoever keeps the queue.
        if self.outbox_entry(local_id).is_some() {
            return self.retry_queued(local_id);
        }
        let window = self.windows.get_mut(conv)?;
        let uid = window.uid_for_local(local_id)?;
        let message = window.by_uid(uid)?;
        if !matches!(message.status, DeliveryStatus::Failed { .. }) {
            return None;
        }
        let quote = self.pending_quotes.get(&local_id).cloned();
        let command = match &message.body {
            MessageBody::Text(text) if quote.is_none() => Command::SendText {
                conv: conv.clone(),
                local_id,
                text: text.clone(),
            },
            MessageBody::Text(text) => Command::SendRich {
                conv: conv.clone(),
                local_id,
                text: RichText::plain(text.clone()),
                quote,
            },
            // The shown quote is for display; the send takes the kept wire quote.
            MessageBody::RichText(text) => Command::SendRich {
                conv: conv.clone(),
                local_id,
                text: RichText {
                    quote: None,
                    ..text.clone()
                },
                quote,
            },
            MessageBody::Link(_) => {
                let (text, link) = self.link_previews.sent(local_id)?.clone();
                Command::Link(crate::link_preview::LinkCommand::Send {
                    conv: conv.clone(),
                    local_id,
                    text: Box::new(text),
                    link: Box::new(link),
                })
            }
            MessageBody::Sticker(_) => Command::SendSticker {
                conv: conv.clone(),
                local_id,
                sticker: self.pending_stickers.get(&local_id)?.0.clone(),
                source: self.pending_stickers.get(&local_id)?.1.clone(),
            },
            MessageBody::Attachment(a)
                if matches!(a.kind, crate::domain::AttachmentKind::Gif { .. }) =>
            {
                Command::Gif(crate::gif::GifCommand::Send {
                    conv: conv.clone(),
                    local_id,
                    gif: self.gifs.sent(local_id)?.clone(),
                })
            }
            MessageBody::Attachment(_) | MessageBody::Contact(_) => {
                let command = self.pending_sends.get(&local_id)?.clone();
                // The progress chip of an upload comes back with it.
                if let Some(upload) = Upload::of(conv, &command) {
                    self.uploads.insert(local_id, upload);
                }
                Command::Attach(command)
            }
            _ => return None,
        };
        window.update(uid, |m| m.status = DeliveryStatus::Pending);
        Some(self.retry_marked(conv, command))
    }

    pub(super) fn history_loaded(
        &mut self,
        conv: &ConvId,
        messages: Vec<IncomingMessage>,
        has_older: bool,
    ) {
        let gap = self.take_gap_answer(conv);
        let window = self.windows.entry(conv.clone()).or_default();
        window.requested = true;
        window.loading_older = false;
        let oldest = window.iter().next().map(|m| m.ts);
        let held = window.len();
        // An empty page cannot be paged back from.
        if !(gap && messages.is_empty()) {
            window.has_older = has_older && !messages.is_empty();
        }
        // Messages arrived (for example synced from the phone): an earlier "unavailable" notice no
        // longer applies.
        if !messages.is_empty() && window.notice.take().is_some() {
            window.rev += 1;
        }
        let older = messages
            .iter()
            .filter(|m| oldest.is_some_and(|oldest| m.ts <= oldest))
            .count();
        for message in messages {
            let before = self.before(conv, &message);
            let id = message.server_id.clone();
            let added = self.caught(conv, &before, |s| {
                s.ingest(conv, message, false);
                panic_seam(s.windows.get(conv), &id);
            });
            if added.is_none() {
                self.drop_half_added(conv, &id, &before);
                // Not set aside: the server still has it.
                log::warn!("a message of a history page could not be applied");
                self.note_unshown(conv, &id);
            }
        }
        // What was paged back to stays while the conversation is open: dropping the oldest
        // rows would drop exactly this.
        if self.active.as_ref() == Some(conv)
            && let Some(window) = self.windows.get_mut(conv)
        {
            window.extra += older.min(window.len().saturating_sub(held));
        }
        self.prune_window(conv);
        self.resolve_unread_mark(conv);
    }

    pub(super) fn message_received(
        &mut self,
        conv: ConvId,
        message: IncomingMessage,
    ) -> Vec<Command> {
        let before = self.before(&conv, &message);
        let kept = message.clone();
        let applied = self.caught(&conv, &before, |s| s.apply_received(conv.clone(), message));
        applied.unwrap_or_else(|| {
            self.drop_half_added(&conv, &kept.server_id, &before);
            self.reject(Rejected::Live {
                conv,
                message: Box::new(kept),
            });
            Vec::new()
        })
    }

    fn apply_received(&mut self, conv: ConvId, message: IncomingMessage) -> Vec<Command> {
        let mut follow_ups = Vec::new();
        // An update of a live location is no message: no line, no unread, no placeholder chat.
        if self.live_update(&conv, &message) {
            return follow_ups;
        }
        if let MessageBody::Task(card) = &message.body {
            self.todo_line(&conv, card);
        }
        self.extend_segment(&conv, &message);
        if !self.conversations.contains_key(&conv) {
            self.insert_placeholder(&conv, &message.sender);
            follow_ups.push(Command::LoadConversations);
        }
        let server_id = message.server_id.clone();
        let (sender, ts) = (message.sender.clone(), message.ts);
        let busy = self.user_mode().is_busy().then(|| message.body.clone());
        let ingested = self.ingest(&conv, message, true);
        panic_seam(self.windows.get(&conv), &server_id);
        if ingested == Ingest::NewIncoming
            && let Some(body) = busy
            && let Some(me) = self.my_id().cloned()
            && me != sender
        {
            self.busy.add(&conv, &sender, &me, ts, &body);
        }
        if ingested != Ingest::Duplicate && self.my_id() != Some(&sender) {
            self.message_from(&conv, &sender, ts);
        }
        if ingested == Ingest::NewIncoming && self.reading(&conv) {
            follow_ups.push(Command::MarkRead {
                conv,
                up_to: server_id,
            });
        }
        follow_ups
    }

    pub(super) fn history_unavailable(&mut self, conv: ConvId, reason: String) {
        let gap = self.take_gap_answer(&conv);
        let window = self.windows.entry(conv).or_default();
        window.requested = true;
        window.loading_older = false;
        window.has_older &= gap;
        window.notice = Some(reason);
        window.rev += 1;
    }

    pub(super) fn receipt(&mut self, conv: &ConvId, msg: &MsgId, seen: bool) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        let upgrade = window.by_uid(uid).is_some_and(|m| {
            m.outgoing
                && match m.status {
                    DeliveryStatus::Pending | DeliveryStatus::Sent => true,
                    DeliveryStatus::Delivered => seen,
                    DeliveryStatus::Seen | DeliveryStatus::Failed { .. } => false,
                }
        });
        if upgrade {
            window.update(uid, |m| {
                m.status = if seen {
                    DeliveryStatus::Seen
                } else {
                    DeliveryStatus::Delivered
                };
            });
        }
    }

    pub(super) fn send_failed(&mut self, conv: &ConvId, local_id: LocalId, reason: String) {
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_local(local_id)
            && window
                .by_uid(uid)
                .is_some_and(|m| m.status == DeliveryStatus::Pending)
        {
            window.update(uid, |m| m.status = DeliveryStatus::Failed { reason });
        }
    }

    pub(super) fn caption_failed(&mut self, reason: &str) {
        self.set_error(encode(
            &format!("The caption was not sent: {reason}"),
            "err.forward_caption",
            &[("e", reason)],
        ));
    }

    // ---- internals ---------------------------------------------------------------------------

    /// Caps `conv`'s window to [`MAX_WINDOW_MESSAGES`] by dropping its oldest rows. Call after
    /// rows were appended (a live message, an own send or a history page); the window's
    /// `trim_oldest` keeps `has_older` set because the dropped rows can still be paged from the
    /// server.
    pub(super) fn prune_window(&mut self, conv: &ConvId) {
        if let Some(window) = self.windows.get_mut(conv) {
            window.trim_oldest(MAX_WINDOW_MESSAGES + window.extra);
        }
    }

    /// Adds a server message, deduplicating and reconciling own optimistic sends.
    pub(super) fn ingest(
        &mut self,
        conv: &ConvId,
        mut incoming: IncomingMessage,
        live: bool,
    ) -> Ingest {
        if self.live_update(conv, &incoming) {
            return Ingest::Duplicate;
        }
        self.apply_early_end(conv, &mut incoming);
        // A recall can also come as the message itself, from history: copies of it go.
        if incoming.body == MessageBody::Recalled {
            self.drop_star(conv, &incoming.server_id);
            self.unlist_message(conv, &incoming.server_id);
        }
        let old = live && self.is_old_news(conv, &incoming.server_id, incoming.ts);
        if self.was_recalled(conv, &incoming.server_id) {
            incoming.body = MessageBody::Recalled;
            incoming.reactions = Reactions::default();
        }
        let window = self.windows.entry(conv.clone()).or_default();
        // One let go to save memory is here all the same; read back from history it returns.
        if window.uid_for_server(&incoming.server_id).is_some()
            || (live && window.forgot(&incoming.server_id).is_some())
        {
            return Ingest::Duplicate;
        }
        if let Some(local_id) = incoming.local_id
            && let Some(uid) = window.uid_for_local(local_id)
        {
            let ts = incoming.ts;
            let server_id = incoming.server_id;
            if let Some(m) = window.update(uid, |m| {
                m.server_id.get_or_insert(server_id);
                m.status.settle();
                m.ts = ts;
            }) {
                let m = m.clone();
                self.touch_preview(conv, &m);
            }
            self.log_message(conv, uid);
            return Ingest::Reconciled;
        }
        let outgoing = self.my_id() == Some(&incoming.sender);
        // The server's log of a call the client already wrote a line for when it ended: one
        // line, the client's (it knows more of how the call went), now with the server's id.
        if matches!(incoming.body, MessageBody::Call(_))
            && let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.call_line_near(outgoing, incoming.ts, false)
        {
            let server_id = incoming.server_id;
            window.update(uid, |m| m.server_id = Some(server_id));
            self.log_message(conv, uid);
            return Ingest::Reconciled;
        }
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: incoming.local_id,
            server_id: Some(incoming.server_id),
            sender: incoming.sender,
            outgoing,
            ts: incoming.ts,
            body: incoming.body,
            status: DeliveryStatus::Sent,
            reactions: incoming.reactions,
            rev: 0,
        };
        self.touch_preview(conv, &message);
        let live = live && !old;
        self.note_notice_message(conv, &message, live);
        let unread = live && !outgoing && !self.reading(conv);
        if unread {
            self.note_mention(conv, &message.body);
        }
        if unread && let Some(c) = self.conversations.get_mut(conv) {
            c.unread = c.unread.saturating_add(1);
            c.rev += 1;
        }
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        // Before the window can drop it again.
        self.log_message(conv, uid);
        if live {
            self.prune_window(conv);
        }
        if old {
            Ingest::Duplicate
        } else if outgoing {
            Ingest::NewOutgoing
        } else {
            Ingest::NewIncoming
        }
    }

    /// Applies a server ack to the optimistic copy of an own message.
    pub(super) fn reconcile(
        &mut self,
        conv: &ConvId,
        local_id: LocalId,
        server_id: MsgId,
        ts: Timestamp,
    ) {
        // Kept for a retry, and an accepted message is not retried.
        self.pending_quotes.remove(&local_id);
        self.pending_stickers.remove(&local_id);
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_local(local_id) else {
            return;
        };
        // The realtime echo may have arrived first without our local id and created a second
        // row; the optimistic row wins because the UI already shows it.
        if let Some(dup) = window.uid_for_server(&server_id)
            && dup != uid
        {
            window.remove(dup);
        }
        let updated = window
            .update(uid, |m| {
                m.server_id = Some(server_id);
                m.status.settle();
                m.ts = ts;
            })
            .cloned();
        if let Some(m) = updated {
            self.touch_preview(conv, &m);
        }
        self.log_message(conv, uid);
    }
}

/// Panics, in a test, once the message `id` is in `window` with [`PANIC_SEAM`] as its text.
pub(super) fn panic_seam(window: Option<&MessageWindow>, id: &MsgId) {
    #[cfg(any(test, feature = "panic-seam"))]
    if let Some(m) = window.and_then(|w| w.by_server_id(id))
        && matches!(&m.body, MessageBody::Text(t) if t == crate::PANIC_SEAM)
    {
        panic!("the panic a test asked for");
    }
    #[cfg(not(any(test, feature = "panic-seam")))]
    let _ = (window, id);
}
