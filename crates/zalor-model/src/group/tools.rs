//! Group tools: polls (bình chọn), reminders (nhắc hẹn) and board notes (ghi chú).
//!
//! Plain data, the commands the UI sends ([`ToolCommand`], wrapped in
//! [`crate::Command::GroupTools`]), the events the client reports ([`ToolEvent`], wrapped in
//! [`crate::ClientEvent::GroupTools`]) and the per-conversation store [`GroupTools`] that
//! [`crate::State`] keeps. Wire shapes are in `docs/re/group-tools.md`.
//!
//! Polls and notes exist in groups only (Zalo PC offers them only there); reminders exist in
//! groups and 1-1 chats.

mod polls;
pub use polls::*;
mod reminders;
pub use reminders::*;

use std::collections::{HashMap, HashSet};

use crate::event::Command;
use crate::ids::{ConvId, Timestamp, UserId};
/// Longest note or reminder text PC accepts.
pub const TOPIC_MAX_TEXT: usize = 3000;

/// Why a [`PollDraft`] cannot be sent.
#[derive(Clone, PartialEq, Eq)]
pub enum DraftError {
    EmptyQuestion,
    QuestionTooLong,
    TooFewOptions,
    TooManyOptions,
    OptionTooLong,
    DuplicateOption(String),
    PastTime,
    EmptyText,
    TextTooLong,
}

zalo_redact::redacted_debug!(
    enum DraftError {
        EmptyQuestion,
        QuestionTooLong,
        TooFewOptions,
        TooManyOptions,
        OptionTooLong,
        DuplicateOption,
        PastTime,
        EmptyText,
        TextTooLong,
    }
);

impl DraftError {
    pub fn text(&self) -> String {
        match self {
            Self::EmptyQuestion => "Enter a question.".into(),
            Self::QuestionTooLong => format!("The question is longer than {POLL_MAX_QUESTION}."),
            Self::TooFewOptions => format!("Add at least {POLL_MIN_OPTIONS} options."),
            Self::TooManyOptions => format!("At most {POLL_MAX_OPTIONS} options."),
            Self::OptionTooLong => format!("An option is longer than {POLL_MAX_OPTION}."),
            Self::DuplicateOption(o) => format!("\"{o}\" is already an option."),
            Self::PastTime => "Pick a time in the future.".into(),
            Self::EmptyText => "Enter some content.".into(),
            Self::TextTooLong => format!("The content is longer than {TOPIC_MAX_TEXT}."),
        }
    }
}

// ---- notes -------------------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub conv: ConvId,
    pub title: String,
    pub creator: UserId,
    pub editor: UserId,
    pub created: Timestamp,
    pub edited: Timestamp,
    /// Pinned to the top of the chat, as far as zalor knows.
    pub pinned: bool,
}

zalo_redact::redacted_debug!(struct Note { conv, creator, editor, created, edited, pinned });

/// Checks a note's text.
pub fn clean_note(text: &str) -> Result<String, DraftError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(DraftError::EmptyText);
    }
    if text.chars().count() > TOPIC_MAX_TEXT {
        return Err(DraftError::TextTooLong);
    }
    Ok(text.to_owned())
}

// ---- commands and events -----------------------------------------------------------------------

/// What the UI asks for. Sent as [`Command::GroupTools`].
#[derive(Clone, PartialEq, Eq)]
pub enum ToolCommand {
    /// Load the polls, reminders and notes of `conv` (reminders only for 1-1).
    Load {
        conv: ConvId,
    },
    CreatePoll {
        conv: ConvId,
        draft: PollDraft,
    },
    /// Set the account's selection (empty = remove the vote).
    Vote {
        conv: ConvId,
        poll: PollId,
        options: Vec<i64>,
    },
    /// Add an option; `vote` also picks it. `keep` is the current selection.
    AddPollOption {
        conv: ConvId,
        poll: PollId,
        text: String,
        vote: bool,
        keep: Vec<i64>,
    },
    /// Fetch a poll's details (voters).
    RefreshPoll {
        conv: ConvId,
        poll: PollId,
    },
    LockPoll {
        conv: ConvId,
        poll: PollId,
    },
    /// Post the poll into its group's chat again.
    SharePoll {
        conv: ConvId,
        poll: PollId,
    },
    CreateReminder {
        conv: ConvId,
        draft: ReminderDraft,
    },
    EditReminder {
        conv: ConvId,
        id: String,
        creator: UserId,
        draft: ReminderDraft,
    },
    RemoveReminder {
        conv: ConvId,
        id: String,
    },
    /// Join (`accept`) or decline a group reminder.
    RespondReminder {
        conv: ConvId,
        id: String,
        accept: bool,
    },
    /// Who joined and who declined a group reminder.
    LoadReminderResponses {
        conv: ConvId,
        id: String,
    },
    CreateNote {
        conv: ConvId,
        text: String,
        pin: bool,
    },
    /// `pin`: `Some(true)` pin, `Some(false)` unpin, `None` leave as is.
    EditNote {
        conv: ConvId,
        id: String,
        text: String,
        pin: Option<bool>,
    },
}

zalo_redact::redacted_debug!(
    enum ToolCommand {
        SharePoll,
        Load,
        CreatePoll,
        Vote,
        AddPollOption,
        RefreshPoll,
        LockPoll,
        CreateReminder,
        EditReminder,
        RemoveReminder,
        RespondReminder,
        LoadReminderResponses,
        CreateNote,
        EditNote,
    }
);

/// What the client reports. Applied as [`crate::ClientEvent::GroupTools`].
#[derive(Clone, PartialEq, Eq)]
pub enum ToolEvent {
    /// Everything of `conv`, replacing what was there. `None` keeps a kind that was not loaded
    /// (for example polls in a 1-1 chat).
    Loaded {
        conv: ConvId,
        polls: Option<Vec<Poll>>,
        reminders: Option<Vec<Reminder>>,
        notes: Option<Vec<Note>>,
    },
    LoadFailed {
        conv: ConvId,
        reason: String,
    },
    /// A poll was created or changed (whole).
    PollUpdated(Poll),
    /// New option list of a poll (the `vote` / `option/add` answer).
    PollOptions {
        conv: ConvId,
        poll: PollId,
        options: Vec<PollOption>,
    },
    PollClosed {
        conv: ConvId,
        poll: PollId,
    },
    ReminderUpdated(Reminder),
    ReminderRemoved {
        conv: ConvId,
        id: String,
    },
    ReminderResponses {
        conv: ConvId,
        id: String,
        accepted: Vec<UserId>,
        declined: Vec<UserId>,
    },
    NoteUpdated(Note),
    NoteRemoved {
        conv: ConvId,
        id: String,
    },
    /// A reminder is due now (local timer or the server's push).
    ReminderDue {
        conv: ConvId,
        id: String,
        title: String,
        emoji: String,
        at: Timestamp,
    },
}

zalo_redact::redacted_debug!(
    enum ToolEvent {
        Loaded,
        LoadFailed,
        PollOptions,
        PollClosed,
        ReminderRemoved,
        ReminderResponses,
        NoteRemoved,
        ReminderDue,
    },
    nested {
        PollUpdated,
        ReminderUpdated,
        NoteUpdated
    }
);

/// The tools of one conversation.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Board {
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub polls: Vec<Poll>,
    pub reminders: Vec<Reminder>,
    pub notes: Vec<Note>,
    /// Member answers of reminders, by id (accepted, declined).
    pub responses: HashMap<String, (Vec<UserId>, Vec<UserId>)>,
}

zalo_redact::redacted_debug!(struct Board { loaded, loading });

impl Board {
    pub fn poll(&self, id: PollId) -> Option<&Poll> {
        self.polls.iter().find(|p| p.id == id)
    }

    pub fn reminder(&self, id: &str) -> Option<&Reminder> {
        self.reminders.iter().find(|r| r.id == id)
    }

    pub fn note(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    fn sort(&mut self) {
        self.polls
            .sort_by(|a, b| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
        self.reminders.sort_by_key(|r| r.start);
        self.notes.sort_by_key(|n| std::cmp::Reverse(n.edited));
    }
}

/// A due reminder waiting for the user to dismiss its in-app card.
#[derive(Clone, PartialEq, Eq)]
pub struct DueReminder {
    pub conv: ConvId,
    pub id: String,
    pub title: String,
    pub emoji: String,
    pub at: Timestamp,
}

zalo_redact::redacted_debug!(struct DueReminder { conv, at });

/// Polls, reminders and notes by conversation. Part of [`crate::State`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupTools {
    boards: HashMap<ConvId, Board>,
    due: Vec<DueReminder>,
    /// Bumped on every change.
    rev: u64,
}

fn wrap(c: ToolCommand) -> Command {
    Command::GroupTools(c)
}

impl GroupTools {
    pub fn board(&self, conv: &ConvId) -> Option<&Board> {
        self.boards.get(conv)
    }

    /// The poll `id` on whichever loaded board has it (poll ids are server-wide).
    pub fn find_poll(&self, id: PollId) -> Option<&Poll> {
        self.boards.values().find_map(|b| b.poll(id))
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn due(&self) -> &[DueReminder] {
        &self.due
    }

    pub fn dismiss_due(&mut self, index: usize) {
        if index < self.due.len() {
            self.due.remove(index);
            self.rev += 1;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.boards.clear();
        self.due.clear();
        self.rev += 1;
    }

    fn board_mut(&mut self, conv: &ConvId) -> &mut Board {
        self.rev += 1;
        self.boards.entry(conv.clone()).or_default()
    }

    // ---- intents (UI -> client) ------------------------------------------------------------

    /// Loads `conv` unless it is loaded or loading (`force` reloads).
    pub fn load(&mut self, conv: &ConvId, force: bool) -> Option<Command> {
        let board = self.board_mut(conv);
        if board.loading || (board.loaded && !force) {
            return None;
        }
        board.loading = true;
        Some(wrap(ToolCommand::Load { conv: conv.clone() }))
    }

    /// Clicking `option` in a poll: toggles the account's vote, optimistically.
    pub fn vote(
        &mut self,
        me: &UserId,
        conv: &ConvId,
        poll: PollId,
        option: i64,
        now: Timestamp,
    ) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let p = board.polls.iter_mut().find(|p| p.id == poll)?;
        if !p.is_open(now) {
            return None;
        }
        let options = p.toggled(option);
        p.set_selection(me, &options);
        self.rev += 1;
        Some(wrap(ToolCommand::Vote {
            conv: conv.clone(),
            poll,
            options,
        }))
    }

    /// Removes the account's vote.
    pub fn unvote(
        &mut self,
        me: &UserId,
        conv: &ConvId,
        poll: PollId,
        now: Timestamp,
    ) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let p = board.polls.iter_mut().find(|p| p.id == poll)?;
        if !p.is_open(now) || !p.joined {
            return None;
        }
        p.set_selection(me, &[]);
        self.rev += 1;
        Some(wrap(ToolCommand::Vote {
            conv: conv.clone(),
            poll,
            options: Vec::new(),
        }))
    }

    pub fn add_option(
        &self,
        conv: &ConvId,
        poll: PollId,
        text: &str,
        now: Timestamp,
    ) -> Option<Command> {
        let p = self.board(conv)?.poll(poll)?;
        let text = text.trim();
        if text.is_empty()
            || !p.allow_add
            || !p.is_open(now)
            || p.options.iter().any(|o| o.content == text)
        {
            return None;
        }
        // Like PC, a new option is picked right away; a single-choice poll moves the vote to it.
        let keep = if p.multi { p.selection() } else { Vec::new() };
        Some(wrap(ToolCommand::AddPollOption {
            conv: conv.clone(),
            poll,
            text: text.to_owned(),
            vote: true,
            keep,
        }))
    }

    /// Answers a group reminder, optimistically.
    pub fn respond(&mut self, conv: &ConvId, id: &str, accept: bool) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let r = board.reminders.iter_mut().find(|r| r.id == id)?;
        let response = if accept {
            ReminderResponse::Accepted
        } else {
            ReminderResponse::Declined
        };
        if r.my_response == response {
            return None;
        }
        r.respond(response);
        self.rev += 1;
        Some(wrap(ToolCommand::RespondReminder {
            conv: conv.clone(),
            id: id.to_owned(),
            accept,
        }))
    }

    /// Removes a reminder (optimistically).
    pub fn remove_reminder(&mut self, conv: &ConvId, id: &str) -> Option<Command> {
        let board = self.boards.get_mut(conv)?;
        let before = board.reminders.len();
        board.reminders.retain(|r| r.id != id);
        if board.reminders.len() == before {
            return None;
        }
        self.rev += 1;
        Some(wrap(ToolCommand::RemoveReminder {
            conv: conv.clone(),
            id: id.to_owned(),
        }))
    }

    // ---- reducer (client -> model) ---------------------------------------------------------

    #[allow(clippy::too_many_lines, reason = "one arm per event")]
    pub(crate) fn apply(&mut self, event: ToolEvent) {
        match event {
            ToolEvent::Loaded {
                conv,
                polls,
                reminders,
                notes,
            } => {
                let b = self.board_mut(&conv);
                b.loaded = true;
                b.loading = false;
                b.error = None;
                if let Some(p) = polls {
                    b.polls = p;
                }
                if let Some(r) = reminders {
                    b.reminders = r;
                }
                if let Some(n) = notes {
                    b.notes = n;
                }
                b.sort();
            }
            ToolEvent::LoadFailed { conv, reason } => {
                let b = self.board_mut(&conv);
                b.loading = false;
                b.loaded = true;
                b.error = Some(reason);
            }
            ToolEvent::PollUpdated(poll) => {
                let b = self.board_mut(&poll.conv.clone());
                match b.polls.iter_mut().find(|p| p.id == poll.id) {
                    Some(p) => *p = poll,
                    None => b.polls.push(poll),
                }
                b.sort();
            }
            ToolEvent::PollOptions {
                conv,
                poll,
                options,
            } => {
                if let Some(p) = self
                    .board_mut(&conv)
                    .polls
                    .iter_mut()
                    .find(|p| p.id == poll)
                {
                    p.joined = options.iter().any(|o| o.voted);
                    p.options = options;
                    let voters: HashSet<&UserId> =
                        p.options.iter().flat_map(|o| &o.voters).collect();
                    if !voters.is_empty() {
                        p.voter_count = u32::try_from(voters.len()).unwrap_or(u32::MAX);
                    }
                }
            }
            ToolEvent::PollClosed { conv, poll } => {
                if let Some(p) = self
                    .board_mut(&conv)
                    .polls
                    .iter_mut()
                    .find(|p| p.id == poll)
                {
                    p.closed = true;
                }
            }
            ToolEvent::ReminderUpdated(r) => {
                let b = self.board_mut(&r.conv.clone());
                match b.reminders.iter_mut().find(|x| x.id == r.id) {
                    Some(x) => *x = r,
                    None => b.reminders.push(r),
                }
                b.sort();
            }
            ToolEvent::ReminderRemoved { conv, id } => {
                let b = self.board_mut(&conv);
                b.reminders.retain(|r| r.id != id);
                b.responses.remove(&id);
            }
            ToolEvent::ReminderResponses {
                conv,
                id,
                accepted,
                declined,
            } => {
                let b = self.board_mut(&conv);
                if let Some(r) = b.reminders.iter_mut().find(|r| r.id == id) {
                    r.accepted = u32::try_from(accepted.len()).unwrap_or(u32::MAX);
                    r.declined = u32::try_from(declined.len()).unwrap_or(u32::MAX);
                }
                b.responses.insert(id, (accepted, declined));
            }
            ToolEvent::NoteUpdated(n) => {
                let b = self.board_mut(&n.conv.clone());
                match b.notes.iter_mut().find(|x| x.id == n.id) {
                    Some(x) => *x = n,
                    None => b.notes.push(n),
                }
                b.sort();
            }
            ToolEvent::NoteRemoved { conv, id } => {
                self.board_mut(&conv).notes.retain(|n| n.id != id);
            }
            ToolEvent::ReminderDue {
                conv,
                id,
                title,
                emoji,
                at,
            } => {
                if !self.due.iter().any(|d| d.id == id && d.at == at) {
                    self.due.push(DueReminder {
                        conv,
                        id,
                        title,
                        emoji,
                        at,
                    });
                    self.rev += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
