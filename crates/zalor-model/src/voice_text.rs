//! The text of a voice message, asked from Zalo AI (PC `STR_VOICE_TO_TEXT_*`).

/// Where the conversion of one voice message is.
#[derive(Clone, PartialEq, Eq)]
pub enum VoiceText {
    Pending,
    Done {
        text: String,
        /// The server cut a long message's text short.
        truncated: bool,
    },
    /// `retry`: asking again may work.
    Failed {
        retry: bool,
    },
}

zalo_redact::redacted_debug!(
    enum VoiceText {
        Pending,
        Done,
        Failed,
    }
);
