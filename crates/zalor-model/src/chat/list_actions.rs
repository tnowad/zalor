//! What the chat list can do to a conversation, and what flows between the model and the client
//! for it: pin, mark as unread, move to "Other", hide, delete, and the conversation labels
//! ("Phân loại"). `docs/re/chat-list-actions.md` has the wire side.
//!
//! The intents live on [`crate::State`] (`pin_conversation`, `assign_label`, ...): each changes
//! the model at once and returns a [`crate::Command::List`] carrying a *ticket*. The client
//! answers with [`ListEvent::Settled`] (or [`ListEvent::LabelsSaved`]) for that ticket; an
//! error puts the previous value back and sets the error line.

use std::collections::{HashMap, HashSet};

use crate::domain::{ChatTab, Conversation};
use crate::ids::{ConvId, Timestamp, UserId};
use crate::window::MessageWindow;

/// One conversation label.
///
/// Zalo keeps the labels as one list, each with the conversations it is on; a conversation has
/// at most one label.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Label {
    pub id: i64,
    /// The name the user gave it; empty for a built-in label that has a `text_key`.
    pub text: String,
    /// Names a built-in label (`STR_LABEL_TODO`, ...) the client translates.
    pub text_key: String,
    /// CSS hex colour (`#RRGGBB`).
    pub color: String,
    pub emoji: String,
    /// Sort position.
    pub offset: i64,
    pub create_time: i64,
    pub conversations: Vec<ConvId>,
}

zalo_redact::redacted_debug!(struct Label { id, offset, create_time });

impl Label {
    /// The name to show: the text, or the built-in label's English name.
    pub fn display_name(&self) -> String {
        if !self.text.is_empty() {
            return self.text.clone();
        }
        match self.text_key.as_str() {
            "STR_LABEL_TODO" => "Reply later".to_owned(),
            "" => "Label".to_owned(),
            other => other.trim_start_matches("STR_LABEL_").to_ascii_lowercase(),
        }
    }
}

/// Colours the label editor offers: the first five are the ones a live account's labels use
/// (`zalor labels`), then three of zalor's own. Zalo takes any hex string.
pub const LABEL_COLORS: [&str; 8] = [
    "#D91B1B", "#4BC377", "#FAC000", "#0068FF", "#2AC5BB", "#8E44AD", "#F39C12", "#7F8C8D",
];

/// The newest message of a conversation, which "mark as unread" and "delete" name.
#[derive(Clone, PartialEq, Eq)]
pub struct LastRef {
    pub sender: UserId,
    /// The sender's `cliMsgId` when known, else the server id.
    pub cli_msg_id: String,
    pub global_msg_id: String,
    pub ts: Timestamp,
}

zalo_redact::redacted_debug!(struct LastRef { sender, ts });

/// Something the chat list asks the client to do. `ticket` comes back in the answer.
#[derive(Clone, PartialEq, Eq)]
pub enum ListCommand {
    LoadLabels,
    Pin {
        ticket: u64,
        conv: ConvId,
        pinned: bool,
    },
    MarkUnread {
        ticket: u64,
        conv: ConvId,
        unread: bool,
        last: Option<LastRef>,
    },
    /// Move to "Other" (`archive`) or back to the focused tab.
    Archive {
        ticket: u64,
        conv: ConvId,
        archive: bool,
    },
    Hide {
        ticket: u64,
        conv: ConvId,
        hide: bool,
    },
    /// Delete the conversation for this account (not for the others).
    Delete {
        ticket: u64,
        conv: ConvId,
        last: Option<LastRef>,
    },
    /// Replace the whole label list on the server.
    SaveLabels {
        ticket: u64,
        labels: Vec<Label>,
        version: i64,
    },
    /// Find messages in the synced history on disk (answer: [`ListEvent::StoredHits`]).
    SearchStored {
        /// The words; empty when only filters were given.
        query: String,
        filter: crate::search_filter::Filter,
    },
    /// Mute (`until_ms` is the end, [`MUTE_FOREVER`] for none) or unmute (`None`) on the
    /// account's server-side list. `now_ms` is the start of the mute.
    SetMute {
        conv: ConvId,
        until_ms: Option<i64>,
        now_ms: i64,
    },
    /// Give a friend a nickname; an empty one takes it away.
    SetNickname {
        ticket: u64,
        user: UserId,
        nickname: String,
    },
    /// Set or change the PIN of the hidden chats; `hash` is the MD5 hex of the 4 digits
    /// ([`pin_hash`]).
    SetHiddenPin {
        ticket: u64,
        hash: String,
    },
    /// Report a person or a group (`reason` is [`ReportReason::code`]).
    Report {
        ticket: u64,
        conv: ConvId,
        reason: i64,
        text: String,
    },
    /// Report a person with one of their messages attached (`quoted`: its text or address).
    ReportMessage {
        ticket: u64,
        conv: ConvId,
        msg: crate::ids::MsgId,
        quoted: String,
        reason: i64,
        text: String,
    },
}

zalo_redact::redacted_debug!(
    enum ListCommand {
        LoadLabels,
        Pin,
        MarkUnread,
        Archive,
        Hide,
        Delete,
        SaveLabels,
        SearchStored,
        SetMute,
        SetNickname,
        SetHiddenPin,
        Report,
        ReportMessage,
    }
);

/// `until_ms` of a mute that has no end.
pub const MUTE_FOREVER: i64 = i64::MAX;

/// A mute as the server lists it: the conversation and when it ends ([`MUTE_FOREVER`] for
/// never).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MuteEntry {
    pub conv: ConvId,
    pub until_ms: i64,
}

/// What a mute change from the server means for the settings' mute list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MuteUpdate {
    /// The server's whole list (at sign-in).
    Replace(Vec<MuteEntry>),
    /// Another device muted (`Some(end)`) or unmuted (`None`) one conversation.
    One { conv: ConvId, until_ms: Option<i64> },
}

/// The reasons the official report dialog offers for a person or group (`STATUS_REPORT`), and
/// "Other", which needs a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportReason {
    Sensitive,
    Annoying,
    Scam,
    Other,
}

impl ReportReason {
    pub const ALL: [Self; 4] = [Self::Sensitive, Self::Annoying, Self::Scam, Self::Other];

    /// The `reason` the server takes.
    pub fn code(self) -> i64 {
        match self {
            Self::Other => 0,
            Self::Sensitive => 1,
            Self::Annoying => 2,
            Self::Scam => 3,
        }
    }

    pub fn from_code(code: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.code() == code)
    }

    /// The language key of its label.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Sensitive => "report.sensitive",
            Self::Annoying => "report.annoying",
            Self::Scam => "report.scam",
            Self::Other => "report.other",
        }
    }
}

/// How a report stands.
#[derive(Clone, PartialEq, Eq)]
pub enum ReportState {
    Sending(u64),
    Sent,
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum ReportState {
        Sending,
        Sent,
        Failed,
    }
);

/// What the account knows about the PIN of its hidden chats.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum HiddenPin {
    /// Not asked yet (or the server could not say).
    #[default]
    Unknown,
    /// No PIN is set: hiding a chat starts by making one.
    NotSet,
    /// A PIN is set; this is the server's copy, the MD5 hex of the digits.
    Set(String),
}

zalo_redact::redacted_debug!(
    enum HiddenPin {
        Unknown,
        NotSet,
        Set,
    }
);

/// The MD5 hex of a hidden-chat PIN, as the official client keeps and sends it.
pub fn pin_hash(pin: &str) -> String {
    use md5::{Digest, Md5};
    Md5::digest(pin.as_bytes())
        .iter()
        .fold(String::with_capacity(32), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Whether `pin` is a well-formed hidden-chat PIN: exactly four digits.
pub fn is_valid_pin(pin: &str) -> bool {
    pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit())
}

/// How many conversations each tab may have pinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinLimits {
    pub focused: u32,
    pub other: u32,
}

/// The client's news for the chat list.
#[derive(Clone, PartialEq, Eq)]
pub enum ListEvent {
    /// The account's pin limits (at sign-in).
    PinLimits(PinLimits),
    /// The labels, as the server has them (answer to [`ListCommand::LoadLabels`], or another
    /// device changed them).
    LabelsLoaded { labels: Vec<Label>, version: i64 },
    /// The server took the label list of `ticket`; `version` is the new one.
    LabelsSaved { ticket: u64, version: i64 },
    /// An action finished; an `error` rolls it back.
    Settled { ticket: u64, error: Option<String> },
    /// Conversations pinned or unpinned on another device (`at` orders new pins).
    PinsChanged {
        convs: Vec<ConvId>,
        pinned: bool,
        at: Timestamp,
    },
    /// The conversations now in the "Other" tab; all others of the list are focused.
    ArchivedSet(Vec<ConvId>),
    /// The conversations marked unread by hand; the marks of all others are cleared.
    UnreadMarksSet(Vec<ConvId>),
    /// Conversations hidden or unhidden on another device.
    HiddenChanged {
        hide: Vec<ConvId>,
        unhide: Vec<ConvId>,
    },
    /// The hidden conversations, in full (at sign-in).
    HiddenSet(Vec<ConvId>),
    /// This client has hidden chats and has not said which they are yet: until a set is known
    /// (from this session or the stored one), no chat is shown. Sent right after signing in.
    HiddenPending,
    /// The hidden chats could not be read. Says nothing about which chats are hidden.
    HiddenUnavailable,
    /// Messages of the synced history that match `query`.
    StoredHits {
        query: String,
        hits: Vec<StoredHit>,
        scope: SearchScope,
    },
    /// The account's mutes on the server (at sign-in).
    MutesLoaded(Vec<MuteEntry>),
    /// Another device muted or unmuted one conversation.
    MuteChanged { conv: ConvId, until_ms: Option<i64> },
    /// The nicknames the account gave its friends (the whole set).
    NicknamesLoaded(Vec<(UserId, String)>),
    /// The hidden-chat PIN as the server has it (`None`: no PIN).
    HiddenPin(Option<String>),
    /// The report of `ticket` went through.
    Reported { ticket: u64 },
}

zalo_redact::redacted_debug!(
    enum ListEvent {
        PinLimits,
        LabelsLoaded,
        LabelsSaved,
        Settled,
        PinsChanged,
        ArchivedSet,
        UnreadMarksSet,
        HiddenChanged,
        HiddenSet,
        HiddenPending,
        HiddenUnavailable,
        StoredHits,
        MutesLoaded,
        MuteChanged,
        NicknamesLoaded,
        HiddenPin,
        Reported,
    }
);

/// How much of what is on this device a search looked through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchScope {
    /// The oldest message kept here.
    pub oldest: Option<crate::ids::Timestamp>,
    /// Conversations with messages kept here.
    pub chats: usize,
    /// There may be more matches than were returned.
    pub more: bool,
}

/// A message found in the synced history on disk.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredHit {
    pub conv: ConvId,
    pub message: crate::domain::IncomingMessage,
    /// When it disappears, in milliseconds; 0 for one that stays.
    pub expires: i64,
}

zalo_redact::redacted_debug!(struct StoredHit { conv });

/// What an optimistic change needs to be put back.
#[derive(Clone)]
pub(crate) enum Undo {
    Pin {
        conv: ConvId,
        prev: Option<i64>,
    },
    Unread {
        conv: ConvId,
        unread: u32,
        marked: bool,
        mentioned: bool,
    },
    Tab {
        conv: ConvId,
        prev: ChatTab,
    },
    Hide {
        conv: ConvId,
        was_hidden: bool,
    },
    Delete {
        conv: Box<Conversation>,
        window: Option<Box<MessageWindow>>,
        was_active: bool,
        arranged: Box<crate::organizer::arrange::Arrangement>,
    },
    Labels {
        labels: Vec<Label>,
        version: i64,
    },
    Nickname {
        user: UserId,
        prev: Option<String>,
    },
    HiddenPin,
    Report,
}

zalo_redact::redacted_debug!(
    enum Undo {
        Pin,
        Unread,
        Tab,
        Hide,
        Delete,
        Labels,
        Nickname,
        HiddenPin,
        Report,
    }
);

/// The chat list's side data, kept next to (not inside) each [`Conversation`].
#[derive(Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the hidden set"
)]
pub(crate) struct ListMeta {
    /// What has gone since the start, for results of a search of the history.
    pub unlisted: crate::state::Unlisted,
    /// Groups with an unread message that mentions the account (or everyone).
    pub mentions: HashSet<ConvId>,
    /// Conversations kept out of the list.
    pub hidden: HashSet<ConvId>,
    /// The client has said which chats are hidden since the account signed in.
    pub hidden_known: bool,
    /// [`Self::hidden`] was filled from the stored snapshot, so it can be used until then.
    pub hidden_cached: bool,
    /// Nothing says which chats are hidden: every chat is treated as hidden.
    pub hidden_withheld: bool,
    /// The last attempt to read the hidden chats failed while they were withheld.
    pub hidden_failed: bool,
    /// The user chose to see the chats without that answer, for this session.
    pub hidden_overridden: bool,
    /// A hidden chat something tried to open: its PIN is asked for.
    pub pin_asked: Option<ConvId>,
    /// The hidden chat whose PIN was just given.
    pub pin_passed: Option<ConvId>,
    pub labels: Vec<Label>,
    pub labels_version: i64,
    pub next_ticket: u64,
    pub undo: HashMap<u64, Undo>,
    /// The last synced-history search: its query and what it found.
    pub stored: Option<(String, Vec<StoredHit>, SearchScope)>,
    /// Grows with every answer of a search.
    pub stored_rev: u64,
    /// Mute changes from the server, until the window's settings take them.
    pub mute_inbox: Vec<MuteUpdate>,
    /// Nicknames by friend, and the real names they cover while one is set.
    pub nicknames: HashMap<UserId, String>,
    pub real_names: HashMap<UserId, String>,
    pub hidden_pin: HiddenPin,
    pub pin_limits: Option<PinLimits>,
    pub report: Option<ReportState>,
    /// "X reacted …" rows ([`crate::State::reaction_line`]).
    pub reaction_lines: HashMap<ConvId, crate::state::ReactionLine>,
}

zalo_redact::redacted_debug!(struct ListMeta { labels_version, next_ticket });

#[cfg(test)]
mod tests;
