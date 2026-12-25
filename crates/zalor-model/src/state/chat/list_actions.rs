//! The chat list's actions on [`State`]: pin, mark unread, "Other" tab, hide, delete, labels,
//! the `@` mention marker and the sending / failed state of a row ([`crate::list_actions`]).

use super::State;
use crate::compose::{Mention, MentionKind};
use crate::domain::{ChatTab, DeliveryStatus, MessageBody};
use crate::event::Command;
use crate::ids::{ConvId, Timestamp};
use crate::list_actions::{
    LABEL_COLORS, Label, LastRef, ListCommand, ListEvent, ListMeta, SearchScope, StoredHit, Undo,
};
use crate::search_filter::Filter;

/// How the account's last message in a conversation is doing, for the row's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendState {
    /// Waiting for the server (a clock).
    Sending,
    /// The send failed (a red mark).
    Failed,
}

impl State {
    // ---- read access -------------------------------------------------------------------------

    /// Whether `conv` has an unread message that mentions the account (`@me` or `@All`): the
    /// row's "@" marker. Cleared when the conversation is read.
    pub fn has_mention(&self, conv: &ConvId) -> bool {
        self.list.mentions.contains(conv)
    }

    /// Whether a message of group `conv` sent at or after `since` mentions the account or
    /// everyone, among the loaded messages (the chat list's "Mentions me" filter).
    pub fn mentioned_since(&self, conv: &ConvId, since: Timestamp) -> bool {
        if self.has_mention(conv) {
            return true;
        }
        let Some(me) = self.my_id() else {
            return false;
        };
        let group = self
            .conversations
            .get(conv)
            .is_some_and(crate::domain::Conversation::is_group);
        group
            && self.windows.get(conv).is_some_and(|w| {
                w.iter().any(|m| {
                    m.ts >= since
                        && !m.outgoing
                        && matches!(&m.body, MessageBody::RichText(r) if r.mentions.iter().any(
                            |x| x.kind == MentionKind::All || x.uid == me.as_str()
                        ))
                })
            })
    }

    /// Whether the client has said which chats are hidden since the account signed in.
    pub fn hidden_known(&self) -> bool {
        self.list.hidden_known
    }

    /// Whether every chat is kept from view because nothing says which ones are hidden: no
    /// answer yet and no stored set.
    pub fn hidden_withheld(&self) -> bool {
        self.list.hidden_withheld
    }

    /// Whether the chats are withheld because reading the hidden ones failed.
    pub fn hidden_check_failed(&self) -> bool {
        self.list.hidden_withheld && self.list.hidden_failed
    }

    /// Asks again for the chat list, and with it the hidden chats.
    pub fn retry_hidden(&mut self) -> Option<Command> {
        self.account()?;
        self.list.hidden_failed = false;
        Some(Command::LoadConversations)
    }

    /// Shows the chats although reading the hidden ones failed, until the account signs out.
    /// Hidden chats may then appear; an answer that arrives later still takes effect.
    pub fn show_chats_anyway(&mut self) {
        if self.hidden_check_failed() {
            self.list.hidden_overridden = true;
            self.list.hidden_withheld = false;
            self.mark_changed();
        }
    }

    /// Whether what is hidden is as settled as it gets in this session: the client said, or the
    /// user chose [`Self::show_chats_anyway`].
    pub fn hidden_settled(&self) -> bool {
        self.list.hidden_known || self.list.hidden_overridden
    }

    /// The hidden chat waiting for its PIN before it opens.
    pub fn pin_request(&self) -> Option<&ConvId> {
        self.list.pin_asked.as_ref()
    }

    pub fn cancel_pin_request(&mut self) {
        self.list.pin_asked = None;
    }

    /// Lets `conv` through if it is what the next [`Self::open_conversation`] opens: its PIN was
    /// just given.
    pub fn allow_hidden(&mut self, conv: &ConvId) {
        self.list.pin_passed = Some(conv.clone());
    }

    /// The chat of [`Self::pin_request`] if `pin` is the hidden-chat PIN, which ends the
    /// question. The caller opens it, after [`Self::allow_hidden`].
    pub fn answer_pin_request(&mut self, pin: &str) -> Option<ConvId> {
        if !self.is_hidden_pin(pin) {
            return None;
        }
        self.list.pin_asked.take()
    }

    /// Whether [`Self::open_conversation`] of `conv` would ask for the PIN instead.
    pub fn needs_pin(&self, conv: &ConvId) -> bool {
        !self.list.hidden_withheld
            && self.conversations.contains_key(conv)
            && self.list.hidden.contains(conv)
            && self.active.as_ref() != Some(conv)
    }

    /// Whether opening `conv` needs the PIN first; then it is asked for.
    pub(in crate::state) fn hold_for_pin(&mut self, conv: &ConvId, passed: bool) -> bool {
        let asks = !passed && self.list.hidden.contains(conv) && self.active.as_ref() != Some(conv);
        if asks {
            self.list.pin_asked = Some(conv.clone());
            self.mark_changed();
        } else {
            self.list.pin_asked = None;
        }
        asks
    }

    /// Whether `conv` must not be shown: it is hidden, or [`Self::hidden_withheld`].
    pub fn is_hidden(&self, conv: &ConvId) -> bool {
        self.list.hidden_withheld || self.list.hidden.contains(conv)
    }

    fn withhold_unless_hidden_is_known(&mut self) {
        if !self.hidden_settled() && !self.list.hidden_cached {
            self.list.hidden_withheld = true;
            self.active = None;
        }
    }

    /// The set a snapshot stores; `None` while it is not known.
    pub(in crate::state) fn hidden_snapshot(&self) -> Option<Vec<ConvId>> {
        (self.list.hidden_known || self.list.hidden_cached).then(|| {
            let mut ids: Vec<ConvId> = self.list.hidden.iter().cloned().collect();
            ids.sort();
            ids
        })
    }

    /// Takes the set stored with a snapshot; a snapshot without one withholds the chats.
    pub(in crate::state) fn restore_hidden(&mut self, stored: Option<Vec<ConvId>>) {
        match stored {
            Some(ids) if !self.list.hidden_known => {
                self.list.hidden = ids.into_iter().collect();
                self.list.hidden_cached = true;
                self.list.hidden_withheld = false;
            }
            Some(_) => {}
            None => self.withhold_unless_hidden_is_known(),
        }
    }

    /// The labels, in their sort order.
    pub fn labels(&self) -> &[Label] {
        &self.list.labels
    }

    /// The label on `conv`, if any.
    pub fn label_of(&self, conv: &ConvId) -> Option<&Label> {
        self.list
            .labels
            .iter()
            .find(|l| l.conversations.contains(conv))
    }

    /// Every chat whose label ([`Self::label_of`]) is `id`.
    pub fn chats_labelled(&self, id: i64) -> std::collections::HashSet<&ConvId> {
        let mut earlier = std::collections::HashSet::new();
        for label in &self.list.labels {
            if label.id == id {
                return label
                    .conversations
                    .iter()
                    .filter(|c| !earlier.contains(c))
                    .collect();
            }
            earlier.extend(&label.conversations);
        }
        std::collections::HashSet::new()
    }

    /// `Sending` or `Failed` when the newest message of `conv` is the account's own and has not
    /// been accepted (or was refused).
    pub fn send_state(&self, conv: &ConvId) -> Option<SendState> {
        let last = self.windows.get(conv)?.last()?;
        if !last.outgoing {
            return None;
        }
        match last.status {
            DeliveryStatus::Pending => Some(SendState::Sending),
            DeliveryStatus::Failed { .. } => Some(SendState::Failed),
            _ => None,
        }
    }

    /// The messages the last synced-history search found, with the query that found them.
    pub fn stored_hits(&self) -> Option<(&str, &[StoredHit])> {
        self.list
            .stored
            .as_ref()
            .map(|(q, h, _)| (q.as_str(), &h[..]))
    }

    /// Changes when a search of the history answers.
    pub fn stored_rev(&self) -> u64 {
        self.list.stored_rev
    }

    /// What the last search of the history looked through.
    pub fn search_scope(&self) -> Option<(&str, SearchScope)> {
        self.list.stored.as_ref().map(|(q, _, s)| (q.as_str(), *s))
    }

    /// Asks the client to search the synced history on disk for `query`.
    pub fn search_stored(&self, query: &str, filter: &Filter) -> Option<Command> {
        let query = query.trim();
        ((!query.is_empty() || filter.is_active()) && !self.hidden_withheld()).then(|| {
            let mut filter = filter.clone();
            // Hidden chats are not even read.
            filter.exclude = self.list.hidden.iter().cloned().collect();
            filter.exclude.sort_by(|a, b| a.as_str().cmp(b.as_str()));
            Command::List(ListCommand::SearchStored {
                query: query.to_owned(),
                filter,
            })
        })
    }

    // ---- intents -----------------------------------------------------------------------------

    pub(in crate::state) fn ticket(&mut self, undo: Undo) -> u64 {
        self.list.next_ticket += 1;
        let ticket = self.list.next_ticket;
        self.list.undo.insert(ticket, undo);
        ticket
    }

    fn last_ref(&self, conv: &ConvId) -> Option<LastRef> {
        let m = self
            .windows
            .get(conv)?
            .iter()
            .rev()
            .find(|m| m.server_id.is_some() && !m.body.is_notice())?;
        let server_id = m.server_id.as_ref()?.as_str().to_owned();
        Some(LastRef {
            sender: m.sender.clone(),
            cli_msg_id: m
                .local_id
                .map_or_else(|| server_id.clone(), |l| l.0.to_string()),
            global_msg_id: server_id,
            ts: m.ts,
        })
    }

    /// Pins or unpins `conv`. A pin goes to the top.
    pub fn pin_conversation(
        &mut self,
        conv: &ConvId,
        pinned: bool,
        now: Timestamp,
    ) -> Option<Command> {
        let top = self.pin_top(now);
        let c = self.conversations.get_mut(conv)?;
        if c.is_pinned() == pinned {
            return None;
        }
        let prev = c.pin_ts;
        c.pin_ts = pinned.then_some(top);
        c.rev += 1;
        self.resort();
        self.mark_changed();
        let ticket = self.ticket(Undo::Pin {
            conv: conv.clone(),
            prev,
        });
        Some(Command::List(ListCommand::Pin {
            ticket,
            conv: conv.clone(),
            pinned,
        }))
    }

    /// When pinning `conv` would pass its tab's limit: that limit and the conversations pinned
    /// there now, in list order. `None` when it fits, or the limit is not known.
    pub fn pin_blocked(&self, conv: &ConvId) -> Option<(u32, Vec<ConvId>)> {
        let limits = self.list.pin_limits?;
        let c = self.conversations.get(conv)?;
        if c.is_pinned() {
            return None;
        }
        let limit = match c.tab {
            ChatTab::Focused => limits.focused,
            ChatTab::Other => limits.other,
        };
        let mut pinned: Vec<_> = self
            .conversations
            .values()
            .filter(|p| p.tab == c.tab && p.is_pinned())
            .collect();
        pinned.sort_by_key(|p| std::cmp::Reverse(p.pin_ts));
        (pinned.len() >= limit as usize)
            .then(|| (limit, pinned.into_iter().map(|p| p.id.clone()).collect()))
    }

    /// A pin time above every pin so far.
    fn pin_top(&self, now: Timestamp) -> i64 {
        let top = self
            .conversations
            .values()
            .filter_map(|c| c.pin_ts)
            .max()
            .unwrap_or(0);
        now.millis().max(top + 1)
    }

    /// Marks `conv` unread by hand (a dot) or read.
    pub fn mark_unread(&mut self, conv: &ConvId, unread: bool) -> Option<Command> {
        let last = self.last_ref(conv);
        let c = self.conversations.get_mut(conv)?;
        let undo = Undo::Unread {
            conv: conv.clone(),
            unread: c.unread,
            marked: c.marked_unread,
            mentioned: self.list.mentions.contains(conv),
        };
        if unread {
            if c.marked_unread || c.unread > 0 {
                return None;
            }
            c.marked_unread = true;
        } else {
            if !c.has_unread() {
                return None;
            }
            c.marked_unread = false;
            c.unread = 0;
        }
        c.rev += 1;
        if !unread {
            self.list.mentions.remove(conv);
        }
        self.mark_changed();
        let ticket = self.ticket(undo);
        // Reading what is on screen also needs the read receipt; "mark as read" from the list
        // is the unread mark only (the official client sends removeUnreadMark).
        Some(Command::List(ListCommand::MarkUnread {
            ticket,
            conv: conv.clone(),
            unread,
            last,
        }))
    }

    /// Moves `conv` to the "Other" tab (`archive`) or back to the focused one.
    pub fn archive_conversation(&mut self, conv: &ConvId, archive: bool) -> Option<Command> {
        let tab = if archive {
            ChatTab::Other
        } else {
            ChatTab::Focused
        };
        let c = self.conversations.get_mut(conv)?;
        if c.tab == tab {
            return None;
        }
        let prev = c.tab;
        c.tab = tab;
        c.rev += 1;
        self.mark_changed();
        let ticket = self.ticket(Undo::Tab {
            conv: conv.clone(),
            prev,
        });
        Some(Command::List(ListCommand::Archive {
            ticket,
            conv: conv.clone(),
            archive,
        }))
    }

    /// Hides `conv` from the list (or shows it again).
    pub fn hide_conversation(&mut self, conv: &ConvId, hide: bool) -> Option<Command> {
        if !self.conversations.contains_key(conv) || self.is_hidden(conv) == hide {
            return None;
        }
        let was_hidden = !hide;
        if hide {
            self.list.hidden.insert(conv.clone());
            if self.active.as_ref() == Some(conv) {
                self.active = None;
            }
        } else {
            self.list.hidden.remove(conv);
        }
        self.bump(conv);
        self.mark_changed();
        let ticket = self.ticket(Undo::Hide {
            conv: conv.clone(),
            was_hidden,
        });
        Some(Command::List(ListCommand::Hide {
            ticket,
            conv: conv.clone(),
            hide,
        }))
    }

    /// Deletes `conv` for this account: gone from the list with its messages.
    pub fn delete_conversation(&mut self, conv: &ConvId) -> Option<Command> {
        let last = self.last_ref(conv);
        let c = self.conversations.remove(conv)?;
        self.planned_stop(conv);
        self.drop_stars_of(conv);
        self.list.unlisted.removals += 1;
        let arranged = Box::new(self.arrangement.take(conv));
        let window = self.windows.remove(conv);
        self.order.retain(|id| id != conv);
        self.list.mentions.remove(conv);
        let was_active = self.active.as_ref() == Some(conv);
        if was_active {
            self.active = None;
        }
        self.mark_changed();
        let ticket = self.ticket(Undo::Delete {
            conv: Box::new(c),
            window: window.map(Box::new),
            was_active,
            arranged,
        });
        Some(Command::List(ListCommand::Delete {
            ticket,
            conv: conv.clone(),
            last,
        }))
    }

    /// Takes back a [`Self::delete_conversation`] or a [`Self::mark_unread`] whose command was
    /// not sent; `ticket` is the command's.
    pub fn undo_delete(&mut self, ticket: u64) {
        let Some(mut undo @ (Undo::Delete { .. } | Undo::Unread { .. })) =
            self.list.undo.remove(&ticket)
        else {
            return;
        };
        if let Undo::Unread { conv, unread, .. } = &mut undo {
            // Opened meanwhile, it is read; and what arrived since is unread on top.
            if self.active.as_ref() == Some(conv) {
                return;
            }
            let since = self.conversations.get(conv).map_or(0, |c| c.unread);
            *unread = unread.saturating_add(since);
        }
        self.roll_back(undo);
        self.mark_changed();
    }

    fn bump(&mut self, conv: &ConvId) {
        if let Some(c) = self.conversations.get_mut(conv) {
            c.rev += 1;
        }
    }

    // ---- labels ------------------------------------------------------------------------------

    /// Asks for the labels ([`ListEvent::LabelsLoaded`]).
    pub fn load_labels(&self) -> Command {
        Command::List(ListCommand::LoadLabels)
    }

    /// Edits the label list with `edit`, shows the result and returns the command that saves
    /// it. `None` when `edit` says nothing changed.
    fn edit_labels(&mut self, edit: impl FnOnce(&mut Vec<Label>) -> bool) -> Option<Command> {
        let before = self.list.labels.clone();
        let mut labels = before.clone();
        if !edit(&mut labels) {
            return None;
        }
        let version = self.list.labels_version;
        self.list.labels.clone_from(&labels);
        let ticket = self.ticket(Undo::Labels {
            labels: before,
            version,
        });
        Some(Command::List(ListCommand::SaveLabels {
            ticket,
            labels,
            version,
        }))
    }

    /// Puts `conv` under label `label`, taking it off its current one; `None` takes it off.
    pub fn assign_label(&mut self, conv: &ConvId, label: Option<i64>) -> Option<Command> {
        // A friend can be labelled before there is a chat with them.
        if !self.conversations.contains_key(conv) && !conv.as_str().starts_with("u:") {
            return None;
        }
        self.assign_label_to(std::slice::from_ref(conv), label)
    }

    /// [`Self::assign_label`] for several conversations in one save: the server takes the whole
    /// label list with its version, so one save per conversation would conflict.
    pub fn assign_label_many(&mut self, convs: &[ConvId], label: Option<i64>) -> Option<Command> {
        let known: Vec<ConvId> = convs
            .iter()
            .filter(|c| self.conversations.contains_key(c))
            .cloned()
            .collect();
        self.assign_label_to(&known, label)
    }

    fn assign_label_to(&mut self, convs: &[ConvId], label: Option<i64>) -> Option<Command> {
        let cmd = self.edit_labels(|labels| {
            if label.is_some_and(|id| !labels.iter().any(|l| l.id == id)) {
                return false;
            }
            let mut changed = false;
            for l in labels.iter_mut() {
                let wanted = Some(l.id) == label;
                for conv in convs {
                    let has = l.conversations.contains(conv);
                    if has && !wanted {
                        l.conversations.retain(|c| c != conv);
                        changed = true;
                    } else if wanted && !has {
                        l.conversations.push(conv.clone());
                        changed = true;
                    }
                }
            }
            changed
        });
        for conv in convs {
            self.bump(conv);
        }
        cmd
    }

    /// Creates a label. `None` for an empty name.
    pub fn create_label(&mut self, text: &str, color: &str, now: Timestamp) -> Option<Command> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let color = if color.is_empty() {
            LABEL_COLORS[self.list.labels.len() % LABEL_COLORS.len()]
        } else {
            color
        }
        .to_owned();
        self.edit_labels(|labels| {
            let id = labels
                .iter()
                .map(|l| l.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let offset = labels
                .iter()
                .map(|l| l.offset)
                .max()
                .map_or(0, |o| o.saturating_add(1));
            labels.push(Label {
                id,
                text,
                color,
                offset,
                create_time: now.millis(),
                ..Label::default()
            });
            true
        })
    }

    /// Renames and recolours a label (`None` keeps the field).
    pub fn edit_label(
        &mut self,
        id: i64,
        text: Option<&str>,
        color: Option<&str>,
    ) -> Option<Command> {
        self.edit_labels(|labels| {
            let Some(l) = labels.iter_mut().find(|l| l.id == id) else {
                return false;
            };
            let mut changed = false;
            if let Some(t) = text.map(str::trim)
                && !t.is_empty()
                && l.text != t
            {
                t.clone_into(&mut l.text);
                changed = true;
            }
            if let Some(c) = color
                && !c.is_empty()
                && l.color != c
            {
                c.clone_into(&mut l.color);
                changed = true;
            }
            changed
        })
    }

    /// Deletes a label; its conversations lose it.
    pub fn delete_label(&mut self, id: i64) -> Option<Command> {
        self.edit_labels(|labels| {
            let n = labels.len();
            labels.retain(|l| l.id != id);
            labels.len() != n
        })
    }

    // ---- mentions ----------------------------------------------------------------------------

    /// Notes that an unread message of `conv` mentions the account (called for live incoming
    /// messages of conversations nobody is reading).
    pub(crate) fn note_mention(&mut self, conv: &ConvId, body: &MessageBody) {
        let MessageBody::RichText(rich) = body else {
            return;
        };
        let Some(me) = self.my_id() else {
            return;
        };
        let group = self
            .conversations
            .get(conv)
            .is_some_and(crate::domain::Conversation::is_group);
        let mentioned = |m: &Mention| m.kind == MentionKind::All || m.uid == me.as_str();
        if group && rich.mentions.iter().any(mentioned) {
            self.list.mentions.insert(conv.clone());
        }
    }

    // ---- events ------------------------------------------------------------------------------

    /// The server's hidden set arrived.
    fn set_hidden(&mut self, hidden: std::collections::HashSet<ConvId>) {
        // Found to be hidden while it was open (hidden on another device).
        if self
            .active
            .as_ref()
            .is_some_and(|a| hidden.contains(a) && !self.list.hidden.contains(a))
        {
            self.active = None;
        }
        if self
            .list
            .pin_asked
            .as_ref()
            .is_some_and(|c| !hidden.contains(c))
        {
            self.list.pin_asked = None;
        }
        self.list.hidden = hidden;
        self.list.hidden_known = true;
        self.list.hidden_withheld = false;
        self.list.hidden_failed = false;
    }

    pub(in crate::state) fn apply_list(&mut self, event: ListEvent) {
        match event {
            ListEvent::LabelsLoaded { labels, version } => {
                // A save in flight wins over what the server had before it.
                if !self
                    .list
                    .undo
                    .values()
                    .any(|u| matches!(u, Undo::Labels { .. }))
                {
                    self.list.labels = labels;
                    self.list.labels.sort_by_key(|l| l.offset);
                    self.list.labels_version = version;
                }
            }
            ListEvent::LabelsSaved { ticket, version } => {
                self.list.undo.remove(&ticket);
                self.list.labels_version = version;
            }
            ListEvent::Settled { ticket, error } => {
                let undo = self.list.undo.remove(&ticket);
                if error.is_none()
                    && let Some(Undo::Delete { conv, .. }) = &undo
                {
                    self.planner_scrub(&conv.id, None);
                    self.log_history(crate::state::HistoryOp::DropChat {
                        conv: conv.id.clone(),
                        up_to: conv.last_activity,
                    });
                }
                if let (Some(error), Some(undo)) = (error, undo) {
                    self.row_action_failed(&undo, &error);
                    self.roll_back(undo);
                    self.set_outside_error(error);
                }
            }
            ListEvent::PinLimits(limits) => self.list.pin_limits = Some(limits),
            ListEvent::PinsChanged { convs, pinned, at } => {
                for (i, conv) in convs.iter().enumerate() {
                    let top = self.pin_top(at);
                    if let Some(c) = self.conversations.get_mut(conv) {
                        c.pin_ts = pinned.then_some(top + i64::try_from(i).unwrap_or(0));
                        c.rev += 1;
                    }
                }
                self.resort();
            }
            ListEvent::ArchivedSet(convs) => {
                for c in self.conversations.values_mut() {
                    let tab = if convs.contains(&c.id) {
                        ChatTab::Other
                    } else {
                        ChatTab::Focused
                    };
                    if c.tab != tab {
                        c.tab = tab;
                        c.rev += 1;
                    }
                }
            }
            ListEvent::UnreadMarksSet(convs) => {
                let active = self.active.clone();
                for c in self.conversations.values_mut() {
                    let marked = convs.contains(&c.id) && active.as_ref() != Some(&c.id);
                    if c.marked_unread != marked {
                        c.marked_unread = marked;
                        c.rev += 1;
                    }
                }
            }
            ListEvent::HiddenChanged { hide, unhide } => {
                for conv in unhide {
                    self.list.hidden.remove(&conv);
                    self.bump(&conv);
                }
                for conv in hide {
                    if self.active.as_ref() == Some(&conv) {
                        self.active = None;
                    }
                    self.list.hidden.insert(conv.clone());
                    self.bump(&conv);
                }
            }
            ListEvent::HiddenSet(convs) => self.set_hidden(convs.into_iter().collect()),
            ListEvent::HiddenPending => self.withhold_unless_hidden_is_known(),
            ListEvent::HiddenUnavailable => {
                self.withhold_unless_hidden_is_known();
                self.list.hidden_failed = true;
            }
            ListEvent::StoredHits { query, hits, scope } => {
                let mut hits = hits;
                hits.retain(|h| !self.is_unlisted(&h.conv, &h.message.server_id, h.message.ts));
                self.list.stored = Some((query, hits, scope));
                self.list.stored_rev += 1;
            }
            other => self.apply_row_event(other),
        }
    }

    fn roll_back(&mut self, undo: Undo) {
        match undo {
            Undo::Pin { conv, prev } => {
                if let Some(c) = self.conversations.get_mut(&conv) {
                    c.pin_ts = prev;
                    c.rev += 1;
                }
                self.resort();
            }
            Undo::Unread {
                conv,
                unread,
                marked,
                mentioned,
            } => {
                if let Some(c) = self.conversations.get_mut(&conv) {
                    c.unread = unread;
                    c.marked_unread = marked;
                    c.rev += 1;
                    if mentioned {
                        self.list.mentions.insert(conv);
                    }
                }
            }
            Undo::Tab { conv, prev } => {
                if let Some(c) = self.conversations.get_mut(&conv) {
                    c.tab = prev;
                    c.rev += 1;
                }
            }
            Undo::Hide { conv, was_hidden } => {
                if was_hidden {
                    self.list.hidden.insert(conv.clone());
                } else {
                    self.list.hidden.remove(&conv);
                }
                self.bump(&conv);
            }
            Undo::Delete {
                conv,
                window,
                was_active,
                arranged,
            } => {
                self.arrangement.put_back(*arranged);
                let id = conv.id.clone();
                self.conversations.insert(id.clone(), *conv);
                if let Some(w) = window {
                    self.windows.insert(id.clone(), *w);
                }
                if was_active && self.active.is_none() {
                    self.active = Some(id);
                }
                self.resort();
            }
            Undo::Labels { labels, version } => {
                self.list.labels = labels;
                self.list.labels_version = version;
            }
            Undo::Nickname { user, prev } => self.apply_nickname(&user, prev.as_deref()),
            Undo::HiddenPin | Undo::Report => {}
        }
    }

    pub(in crate::state) fn clear_list_meta(&mut self) {
        self.list = ListMeta::default();
    }
}
