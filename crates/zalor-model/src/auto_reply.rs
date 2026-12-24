//! Auto reply (Zalo PC "zBusiness Tool", `STR_AR_*`; `/api/autoreply/*`): rules that the server
//! uses to answer incoming messages. The client only lists and edits them.
//!
//! A rule's time of day is in milliseconds since midnight; `start == end` is all day, and an
//! end before the start crosses midnight. Rules repeat daily.

use crate::ids::UserId;

/// The longest reply text the PC accepts (`autoReplies.max_content_len`).
pub const MAX_CONTENT: usize = 2000;
/// The most people an include/exclude rule may name (`autoReplies.max_custom_fr`).
pub const MAX_PEOPLE: usize = 50;
/// One day in milliseconds.
pub const DAY_MS: i64 = 86_400_000;

/// Who a rule answers (`ScopeType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplyScope {
    #[default]
    Everyone,
    Strangers,
    FriendsOnly,
    FriendsExcept,
}

impl ReplyScope {
    pub const ALL: [ReplyScope; 4] = [
        Self::Everyone,
        Self::Strangers,
        Self::FriendsOnly,
        Self::FriendsExcept,
    ];

    pub fn wire(self) -> i64 {
        match self {
            Self::Everyone => 0,
            Self::Strangers => 1,
            Self::FriendsOnly => 2,
            Self::FriendsExcept => 3,
        }
    }

    pub fn from_wire(n: i64) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.wire() == n)
            .unwrap_or_default()
    }

    /// Whether the rule names people.
    pub fn takes_people(self) -> bool {
        matches!(self, Self::FriendsOnly | Self::FriendsExcept)
    }
}

/// One rule. `id` is `None` before the server has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoReplyRule {
    pub id: Option<String>,
    pub enabled: bool,
    pub content: String,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Sent back as received; empty means "every day".
    pub recurrence: Vec<String>,
    pub scope: ReplyScope,
    pub people: Vec<UserId>,
}

impl AutoReplyRule {
    /// Why the rule cannot be saved, if it cannot.
    pub fn problem(&self) -> Option<RuleProblem> {
        let content = self.content.trim();
        if content.is_empty() {
            Some(RuleProblem::EmptyContent)
        } else if content.chars().count() > MAX_CONTENT {
            Some(RuleProblem::TooLong)
        } else if self.scope.takes_people() && self.people.is_empty() {
            Some(RuleProblem::NoPeople)
        } else if self.people.len() > MAX_PEOPLE {
            Some(RuleProblem::TooManyPeople)
        } else {
            None
        }
    }

    pub fn all_day(&self) -> bool {
        self.start_ms == self.end_ms
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleProblem {
    EmptyContent,
    TooLong,
    NoPeople,
    TooManyPeople,
}

/// What the model asks the client to do. Every change is followed by a fresh list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoReplyCommand {
    Load,
    /// Create (`id` is `None`) or update.
    Save(AutoReplyRule),
    Delete(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoReplyEvent {
    Loaded(Vec<AutoReplyRule>),
    LoadFailed(String),
    /// A save or delete was refused; the message is the server's.
    ChangeFailed(String),
}

/// The rules as the dialog shows them.
#[derive(Clone, Debug, Default)]
pub struct AutoReplies {
    rules: Vec<AutoReplyRule>,
    loaded: bool,
    pending: bool,
    error: Option<String>,
}

impl AutoReplies {
    pub fn rules(&self) -> &[AutoReplyRule] {
        &self.rules
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// A request is out.
    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The command to send, marking the request as out. `None` for a rule that cannot be saved.
    pub fn start(&mut self, command: AutoReplyCommand) -> Option<AutoReplyCommand> {
        if let AutoReplyCommand::Save(rule) = &command
            && rule.problem().is_some()
        {
            return None;
        }
        self.pending = true;
        self.error = None;
        Some(command)
    }

    pub fn apply(&mut self, event: AutoReplyEvent) {
        self.pending = false;
        match event {
            AutoReplyEvent::Loaded(rules) => {
                self.rules = rules;
                self.loaded = true;
            }
            AutoReplyEvent::LoadFailed(reason) | AutoReplyEvent::ChangeFailed(reason) => {
                self.error = Some(reason);
            }
        }
    }

    /// Back to the signed-out state.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(content: &str) -> AutoReplyRule {
        AutoReplyRule {
            content: content.into(),
            ..AutoReplyRule::default()
        }
    }

    #[test]
    fn only_complete_rules_are_sent() {
        let mut a = AutoReplies::default();
        assert_eq!(a.start(AutoReplyCommand::Save(rule("  "))), None);
        assert!(!a.pending());
        assert_eq!(
            rule(&"x".repeat(MAX_CONTENT + 1)).problem(),
            Some(RuleProblem::TooLong)
        );
        let mut only = rule("hi");
        only.scope = ReplyScope::FriendsOnly;
        assert_eq!(only.problem(), Some(RuleProblem::NoPeople));
        only.people = vec![UserId::new("1")];
        assert!(a.start(AutoReplyCommand::Save(only)).is_some());
        assert!(a.pending());
    }

    #[test]
    fn a_failure_keeps_the_list() {
        let mut a = AutoReplies::default();
        a.apply(AutoReplyEvent::Loaded(vec![rule("hi")]));
        a.apply(AutoReplyEvent::ChangeFailed("limit".into()));
        assert_eq!(a.rules().len(), 1);
        assert_eq!(a.error(), Some("limit"));
    }

    #[test]
    fn scopes_round_trip() {
        for s in ReplyScope::ALL {
            assert_eq!(ReplyScope::from_wire(s.wire()), s);
        }
        assert_eq!(ReplyScope::from_wire(9), ReplyScope::Everyone);
    }
}
