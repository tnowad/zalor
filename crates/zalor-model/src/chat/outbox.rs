//! The outbox as the model sees it: the messages that have not reached the server yet.
//!
//! The client keeps the queue (on disk, per account) and decides when each message goes. It
//! tells the model with [`ClientEvent::Outbox`](crate::ClientEvent::Outbox), always the whole
//! queue in sending order; the model shows each as an unsent row of its conversation (also after
//! a restart, when the rows are not there yet) and counts how far a backlog has got. What the
//! user does with a waiting message goes back as [`OutboxCommand`].

use crate::domain::{DeliveryStatus, MessageBody};
use crate::{ConvId, LocalId, Quote, RichText, Timestamp};

/// Why a message that was never confirmed shows as failed (a translation key).
pub const REASON_UNCONFIRMED: &str = "outbox.reason_unconfirmed";
/// Why a message that waited too long shows as failed (a translation key).
pub const REASON_HELD: &str = "outbox.reason_held";
/// Why a message waits for the user to choose its disappearing time (a translation key).
pub const REASON_TIME: &str = "outbox.reason_time";

/// Where a queued message stands.
#[derive(Clone, PartialEq, Eq)]
pub enum OutboxState {
    /// Goes when its turn comes and there is a connection.
    Waiting,
    /// Being sent now.
    Sending,
    /// The request went out and no answer came: it may or may not have arrived. Sent again only
    /// when the user says so.
    Unconfirmed,
    /// Waited so long that the user is asked before it goes.
    Held,
    /// The chat's disappearing time could not be checked and the signs of it disagree: the
    /// user says whether the message goes with this time (ms) or with none.
    AskTime(i64),
    /// Refused; the text is the reason.
    Failed(String),
    /// Taken back, and the disk is being told: it is not sent.
    Deleting,
}

zalo_redact::redacted_debug!(
    enum OutboxState {
        Waiting,
        Sending,
        Unconfirmed,
        Held,
        AskTime,
        Failed,
        Deleting,
    }
);

impl OutboxState {
    /// Whether it goes without the user doing anything.
    pub fn is_automatic(&self) -> bool {
        matches!(self, Self::Waiting | Self::Sending | Self::Deleting)
    }

    pub(crate) fn delivery(&self) -> DeliveryStatus {
        let failed = |reason: &str| DeliveryStatus::Failed {
            reason: reason.to_owned(),
        };
        match self {
            Self::Waiting | Self::Sending | Self::Deleting => DeliveryStatus::Pending,
            Self::Unconfirmed => failed(REASON_UNCONFIRMED),
            Self::Held => failed(REASON_HELD),
            Self::AskTime(_) => failed(REASON_TIME),
            Self::Failed(reason) => failed(reason),
        }
    }
}

/// One message of an entry (an album has several).
#[derive(Clone, PartialEq, Eq)]
pub struct OutboxRow {
    pub local_id: LocalId,
    /// What the row shows.
    pub body: MessageBody,
}

zalo_redact::redacted_debug!(struct OutboxRow { local_id });

/// One queued send: a message, or an album.
#[derive(Clone, PartialEq, Eq)]
pub struct OutboxEntry {
    pub conv: ConvId,
    /// When the user sent it.
    pub queued_at: Timestamp,
    pub state: OutboxState,
    pub rows: Vec<OutboxRow>,
    /// The text and reply it can be turned back into, for "Edit" (text messages).
    pub editable: Option<Box<(RichText, Option<Quote>)>>,
}

zalo_redact::redacted_debug!(struct OutboxEntry { conv, queued_at, state, rows });

impl OutboxEntry {
    /// The id the entry is addressed by.
    pub fn id(&self) -> Option<LocalId> {
        self.rows.first().map(|r| r.local_id)
    }

    pub fn has(&self, local_id: LocalId) -> bool {
        self.rows.iter().any(|r| r.local_id == local_id)
    }
}

/// What the user does with a queued message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxCommand {
    /// Send it again (or now, when it was held).
    Retry { local_id: LocalId },
    /// Send a message that asks ([`OutboxState::AskTime`]) with this disappearing time (ms; 0
    /// for none).
    SendWithTime { local_id: LocalId, ttl_ms: i64 },
    /// Drop it.
    Delete { local_id: LocalId },
    /// Take it out to be written again, unless it is already on its way.
    Edit { local_id: LocalId },
    /// Send everything that is held.
    SendHeld,
    /// Stop: what waits is held until the user says "send". What is on its way still ends.
    Hold,
}

/// The queue of the signed-in account.
#[derive(Clone, Debug, Default)]
pub struct Outbox {
    pub(crate) entries: Vec<OutboxEntry>,
    /// Entries that left the queue since it was last empty.
    pub(crate) done: usize,
    /// A retry that needs the user's yes first.
    pub(crate) ask: Option<LocalId>,
    /// Messages taken out for editing that no input holds yet.
    pub(crate) taken: Vec<(ConvId, RichText, Option<Quote>)>,
}

/// How far the sending of what waited has got: "sending `at` of `of`".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub at: usize,
    pub of: usize,
}

#[cfg(test)]
mod tests;
