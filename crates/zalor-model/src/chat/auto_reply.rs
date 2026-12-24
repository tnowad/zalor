//! Auto-reply rules: messages the service answers with during a daily time window.
//!
//! What arrived while the account was "busy", for the summary shown afterwards (the PC client's
//! `BUSY_PREVIEW`, its `busyCache`: per chat, what kind of messages and who mentioned).

use crate::domain::{AttachmentKind, MessageBody};
use crate::ids::{ConvId, Timestamp, UserId};
use crate::notices::mention_kind;
use std::collections::BTreeMap;
/// `max_content_len` of the PC client.
pub const MAX_CONTENT: usize = 2000;
/// `max_custom_fr`: the longest friend list of a rule.
pub const MAX_PICKED: usize = 50;

/// Who gets the reply (`ScopeType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplyScope {
    #[default]
    Everyone,
    Strangers,
    Only,
    Except,
}

impl ReplyScope {
    pub const fn wire(self) -> i64 {
        match self {
            Self::Everyone => 0,
            Self::Strangers => 1,
            Self::Only => 2,
            Self::Except => 3,
        }
    }

    pub const fn from_wire(v: i64) -> Self {
        match v {
            1 => Self::Strangers,
            2 => Self::Only,
            3 => Self::Except,
            _ => Self::Everyone,
        }
    }

    /// The rule carries a list of friends.
    pub const fn picks(self) -> bool {
        matches!(self, Self::Only | Self::Except)
    }
}

/// One rule. An empty `id` is a rule not created yet.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ReplyRule {
    pub id: String,
    pub content: String,
    pub enable: bool,
    /// Unix milliseconds: the daily window is their times of day.
    pub start: i64,
    pub end: i64,
    pub recurrence: Vec<String>,
    pub scope: ReplyScope,
    /// Friend ids for [`ReplyScope::Only`] and [`ReplyScope::Except`].
    pub uids: Vec<String>,
}

zalo_redact::redacted_debug!(struct ReplyRule { enable, start, end });

/// Why a rule cannot be saved (`STR_AR_EMPTY_CONTENT` and friends).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleProblem {
    Empty,
    TooLong,
    NobodyPicked,
}

impl ReplyRule {
    pub fn problem(&self) -> Option<RuleProblem> {
        if self.content.trim().is_empty() {
            Some(RuleProblem::Empty)
        } else if self.content.chars().count() > MAX_CONTENT {
            Some(RuleProblem::TooLong)
        } else if self.scope == ReplyScope::Only && self.uids.is_empty() {
            Some(RuleProblem::NobodyPicked)
        } else {
            None
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum AutoReplyCommand {
    Load,
    /// Create (empty id) or update.
    Save(ReplyRule),
    Delete {
        id: String,
    },
}

zalo_redact::redacted_debug!(
    enum AutoReplyCommand {
        Load,
        Delete,
    },
    nested { Save }
);

#[derive(Clone, PartialEq, Eq)]
pub enum AutoReplyEvent {
    /// The whole list, after a load or a change.
    Loaded(Vec<ReplyRule>),
    LoadFailed,
    /// A change was refused; the text is the service's.
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum AutoReplyEvent {
        Loaded,
        LoadFailed,
        Failed,
    }
);

#[derive(Clone, Default)]
pub struct AutoReplies {
    rules: Vec<ReplyRule>,
    loaded: bool,
    busy: bool,
    failed: bool,
    error: Option<String>,
}

zalo_redact::redacted_debug!(struct AutoReplies { loaded, busy, failed });

impl AutoReplies {
    pub fn rules(&self) -> &[ReplyRule] {
        &self.rules
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// A read or a change is on its way.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Why the last change was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Starts `command`; `None` while another is on its way.
    pub(crate) fn begin(&mut self, command: AutoReplyCommand) -> Option<AutoReplyCommand> {
        if self.busy {
            return None;
        }
        self.busy = true;
        self.failed = false;
        self.error = None;
        Some(command)
    }

    pub(crate) fn apply(&mut self, event: AutoReplyEvent) {
        self.busy = false;
        match event {
            AutoReplyEvent::Loaded(rules) => {
                self.rules = rules;
                self.loaded = true;
                self.failed = false;
            }
            AutoReplyEvent::LoadFailed => self.failed = true,
            AutoReplyEvent::Failed(why) => self.error = Some(why),
        }
    }
}

/// One chat's share.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct BusyChat {
    /// Messages that are neither photos nor files.
    pub messages: u32,
    pub photos: u32,
    pub files: u32,
    /// Who mentioned the account or everyone, last.
    pub mentioned_by: Option<UserId>,
    /// The newest of them.
    pub last: Timestamp,
}

zalo_redact::redacted_debug!(struct BusyChat { messages, photos, files, mentioned_by, last });

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BusyStats {
    chats: BTreeMap<ConvId, BusyChat>,
}

impl BusyStats {
    pub fn is_empty(&self) -> bool {
        self.chats.is_empty()
    }

    /// The chats, the newest message first.
    pub fn chats(&self) -> Vec<(&ConvId, &BusyChat)> {
        let mut out: Vec<_> = self.chats.iter().collect();
        out.sort_by(|a, b| b.1.last.cmp(&a.1.last).then_with(|| a.0.cmp(b.0)));
        out
    }

    pub(crate) fn add(
        &mut self,
        conv: &ConvId,
        sender: &UserId,
        me: &UserId,
        ts: Timestamp,
        body: &MessageBody,
    ) {
        let chat = self.chats.entry(conv.clone()).or_default();
        chat.last = chat.last.max(ts);
        match body {
            MessageBody::Attachment(a) if matches!(a.kind, AttachmentKind::Image { .. }) => {
                chat.photos += 1;
            }
            MessageBody::Attachment(a) if a.kind == AttachmentKind::File => chat.files += 1,
            _ => chat.messages += 1,
        }
        if mention_kind(body, me).is_some() {
            chat.mentioned_by = Some(sender.clone());
        }
    }

    pub(crate) fn remove(&mut self, conv: &ConvId) {
        self.chats.remove(conv);
    }

    pub(crate) fn clear(&mut self) {
        self.chats.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_needs_text_and_picked_friends() {
        let mut r = ReplyRule::default();
        assert_eq!(r.problem(), Some(RuleProblem::Empty));
        r.content = "lunch".into();
        r.scope = ReplyScope::Only;
        assert_eq!(r.problem(), Some(RuleProblem::NobodyPicked));
        r.scope = ReplyScope::Except;
        assert_eq!(r.problem(), None);
    }

    #[test]
    fn one_change_at_a_time() {
        let mut a = AutoReplies::default();
        assert!(a.begin(AutoReplyCommand::Load).is_some());
        assert!(a.begin(AutoReplyCommand::Load).is_none());
        a.apply(AutoReplyEvent::Loaded(Vec::new()));
        assert!(a.is_loaded() && !a.is_busy());
    }
}
