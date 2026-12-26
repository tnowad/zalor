//! What is handed to Android's own apps and services: an event for the calendar.

/// An event to be added to the calendar; the calendar app shows it before anything is saved.
#[derive(Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    pub title: String,
    /// Milliseconds since the epoch.
    pub begin_ms: i64,
    /// An iCalendar rule without `RRULE:`, for one that comes back.
    pub repeat: Option<String>,
}

zalo_redact::redacted_debug!(
    struct CalendarEvent {
        begin_ms,
    }
);
