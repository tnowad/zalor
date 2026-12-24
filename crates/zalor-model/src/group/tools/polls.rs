//! Group polls: the poll, its results and the draft of a new one.

use super::DraftError;
use crate::ids::{ConvId, Timestamp, UserId};
use std::collections::HashSet;

/// A poll id (Zalo `poll_id`).
pub type PollId = i64;

/// Limits of PC's poll v3 dialog (`groupPoll` defaults).
pub const POLL_MIN_OPTIONS: usize = 2;
pub const POLL_MAX_OPTIONS: usize = 30;
pub const POLL_MAX_QUESTION: usize = 200;
pub const POLL_MAX_OPTION: usize = 120;

// ---- polls -------------------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PollOption {
    pub id: i64,
    pub content: String,
    pub votes: u32,
    /// The account picked it.
    pub voted: bool,
    /// Who picked it (empty for anonymous polls).
    pub voters: Vec<UserId>,
}

zalo_redact::redacted_debug!(struct PollOption { id, votes, voted });

#[allow(clippy::struct_excessive_bools)] // the poll's independent settings
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Poll {
    pub id: PollId,
    pub conv: ConvId,
    pub creator: UserId,
    pub question: String,
    pub options: Vec<PollOption>,
    pub multi: bool,
    pub allow_add: bool,
    /// Voters hidden (anonymous).
    pub anonymous: bool,
    /// Results hidden until the account voted.
    pub hide_results: bool,
    pub closed: bool,
    pub deadline: Option<Timestamp>,
    pub created: Timestamp,
    /// The account voted.
    pub joined: bool,
    /// People who voted, as the server counts them (`num_vote`).
    pub voter_count: u32,
}

zalo_redact::redacted_debug!(struct Poll { conv, creator, multi, allow_add, anonymous, hide_results, closed, deadline, created, joined, voter_count });

impl Poll {
    /// Who of `members` has not voted. `None` when the voters are not known (anonymous polls,
    /// results still hidden, or a poll listing fewer voters than the server counts).
    pub fn not_voted<'a>(&self, members: &'a [UserId]) -> Option<Vec<&'a UserId>> {
        if self.anonymous || !self.results().visible {
            return None;
        }
        let voted: HashSet<&UserId> = self.options.iter().flat_map(|o| &o.voters).collect();
        if voted.len() < usize::try_from(self.voter_count).unwrap_or(usize::MAX) {
            return None;
        }
        Some(members.iter().filter(|m| !voted.contains(m)).collect())
    }

    /// Open for votes at `now`: not locked and before the deadline.
    pub fn is_open(&self, now: Timestamp) -> bool {
        !self.closed && self.deadline.is_none_or(|d| now < d)
    }

    /// The options the account picked.
    pub fn selection(&self) -> Vec<i64> {
        self.options
            .iter()
            .filter(|o| o.voted)
            .map(|o| o.id)
            .collect()
    }

    /// The selection after clicking `option`: toggles it in a multiple-choice poll; in a single
    /// choice poll it replaces the pick, and clicking the pick again removes the vote.
    pub fn toggled(&self, option: i64) -> Vec<i64> {
        let mut sel = self.selection();
        if let Some(i) = sel.iter().position(|&o| o == option) {
            sel.remove(i);
        } else if self.multi {
            sel.push(option);
        } else {
            sel = vec![option];
        }
        sel
    }

    /// Applies the account's new selection locally (optimistic, until the server answers).
    pub fn set_selection(&mut self, me: &UserId, selection: &[i64]) {
        for o in &mut self.options {
            let now = selection.contains(&o.id);
            if now != o.voted {
                if now {
                    o.votes += 1;
                    if !self.anonymous && !o.voters.contains(me) {
                        o.voters.push(me.clone());
                    }
                } else {
                    o.votes = o.votes.saturating_sub(1);
                    o.voters.retain(|v| v != me);
                }
                o.voted = now;
            }
        }
        let joined = !selection.is_empty();
        if joined != self.joined {
            if joined {
                self.voter_count += 1;
            } else {
                self.voter_count = self.voter_count.saturating_sub(1);
            }
        }
        self.joined = joined;
    }

    /// Distinct voters: from the voter lists when the poll shows them, else the server count
    /// (never fewer than the votes of the most picked option).
    pub fn distinct_voters(&self) -> u32 {
        let max_votes = self.options.iter().map(|o| o.votes).max().unwrap_or(0);
        let listed: HashSet<&UserId> = self.options.iter().flat_map(|o| &o.voters).collect();
        let listed = u32::try_from(listed.len()).unwrap_or(u32::MAX);
        if listed > 0 {
            listed.max(max_votes)
        } else {
            self.voter_count.max(max_votes)
        }
    }

    /// The results as the widget shows them. Bars are each option's votes over the votes of all
    /// options (Zalo PC's option list, `weight = votes / sum of votes`).
    #[allow(clippy::cast_precision_loss)] // vote counts are small
    pub fn results(&self) -> PollResults {
        let voters = self.distinct_voters();
        let total = self
            .options
            .iter()
            .fold(0_u32, |sum, o| sum.saturating_add(o.votes));
        let max = self.options.iter().map(|o| o.votes).max().unwrap_or(0);
        let rows = self
            .options
            .iter()
            .map(|o| OptionResult {
                id: o.id,
                content: o.content.clone(),
                votes: o.votes,
                fraction: if total == 0 {
                    0.0
                } else {
                    o.votes as f32 / total as f32
                },
                voted: o.voted,
                leading: max > 0 && o.votes == max,
            })
            .collect();
        PollResults {
            rows,
            voters,
            votes: total,
            visible: !self.hide_results || self.joined || self.closed,
        }
    }
}

/// One row of [`PollResults`].
#[derive(Clone, PartialEq)]
pub struct OptionResult {
    pub id: i64,
    pub content: String,
    pub votes: u32,
    /// Share of the people who voted, 0..=1 (rows of a multiple-choice poll can add up to more
    /// than 1).
    pub fraction: f32,
    pub voted: bool,
    /// Among the options with the most votes (and at least one).
    pub leading: bool,
}

zalo_redact::redacted_debug!(struct OptionResult { id, votes, voted, leading });

/// What a poll widget shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PollResults {
    pub rows: Vec<OptionResult>,
    /// Distinct people who voted.
    pub voters: u32,
    /// Sum of all option votes.
    pub votes: u32,
    /// Counts and bars may be shown (not hidden until the account votes).
    pub visible: bool,
}

/// A poll to create.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, PartialEq, Eq)]
pub struct PollDraft {
    pub question: String,
    pub options: Vec<String>,
    pub multi: bool,
    pub allow_add: bool,
    pub hide_results: bool,
    pub anonymous: bool,
    pub deadline: Option<Timestamp>,
    pub pin: bool,
}

zalo_redact::redacted_debug!(struct PollDraft { multi, allow_add, hide_results, anonymous, deadline });

impl Default for PollDraft {
    /// PC's starting settings: multiple choice and adding options on, the rest off.
    fn default() -> Self {
        Self {
            question: String::new(),
            options: vec![String::new(); POLL_MIN_OPTIONS],
            multi: true,
            allow_add: true,
            hide_results: false,
            anonymous: false,
            deadline: None,
            pin: false,
        }
    }
}

impl PollDraft {
    /// The draft as it is sent: question trimmed, options trimmed, blank ones dropped. Checks
    /// PC's rules (2..=30 unique options, deadline in the future).
    pub fn cleaned(&self, now: Timestamp) -> Result<Self, DraftError> {
        let question = self.question.trim().to_owned();
        if question.is_empty() {
            return Err(DraftError::EmptyQuestion);
        }
        if question.chars().count() > POLL_MAX_QUESTION {
            return Err(DraftError::QuestionTooLong);
        }
        let mut options: Vec<String> = Vec::new();
        for o in self
            .options
            .iter()
            .map(|o| o.trim())
            .filter(|o| !o.is_empty())
        {
            if o.chars().count() > POLL_MAX_OPTION {
                return Err(DraftError::OptionTooLong);
            }
            if options.iter().any(|x| x == o) {
                return Err(DraftError::DuplicateOption(o.to_owned()));
            }
            options.push(o.to_owned());
        }
        if options.len() < POLL_MIN_OPTIONS {
            return Err(DraftError::TooFewOptions);
        }
        if options.len() > POLL_MAX_OPTIONS {
            return Err(DraftError::TooManyOptions);
        }
        if self.deadline.is_some_and(|d| d <= now) {
            return Err(DraftError::PastTime);
        }
        Ok(Self {
            question,
            options,
            // PC turns "can add options" off while results are hidden.
            allow_add: self.allow_add && !self.hide_results,
            ..self.clone()
        })
    }
}
