//! The words of the message area's new features, in one place so they are easy to extract for
//! translation (the settings work owns the wording; nothing here is looked up elsewhere).

pub const NEW_MESSAGES: &str = "New messages";
pub const SCROLL_TO_BOTTOM: &str = "Jump to the latest message";

pub const FORWARD: &str = "Forward";
pub const FORWARD_TITLE: &str = "Forward message";
pub const FORWARD_NOTE_HINT: &str = "Add a note (optional)";
pub const FORWARD_SEARCH_HINT: &str = "Search chats";
pub const FORWARD_SEND: &str = "Forward";
pub const NOBODY_FOUND: &str = "Nobody found";

pub const DELETE_FOR_ME: &str = "Delete for me";

pub const SEARCH_HINT: &str = "Search in this conversation";
pub const SEARCH_BUTTON_HINT: &str = "Search in this conversation";
pub const SEARCH_PREVIOUS: &str = "Previous match (older)";
pub const SEARCH_NEXT: &str = "Next match (newer)";
pub const SEARCH_CLOSE: &str = "Close search";
pub const SEARCH_LOADING: &str = "Searching older messages…";
pub const SEARCH_NONE: &str = "No matches";

/// "3 / 12".
pub fn search_position(current: usize, total: usize) -> String {
    format!("{current} / {total}")
}

pub const ADD_MEMBERS_HINT: &str = "Add members";
pub const ADD_MEMBERS_TITLE: &str = "Add members";
pub const ADD_MEMBERS_SEARCH_HINT: &str = "Search friends and recent chats";
pub const ADD_MEMBERS_SEND: &str = "Add";

pub const SEEN_TITLE: &str = "Message receipts";
pub const SEEN_TAB_ALL: &str = "All";
pub const SEEN_TAB_SEEN: &str = "Seen";
pub const SEEN_TAB_RECEIVED: &str = "Received";
pub const SEEN_LOADING_MEMBERS: &str = "Loading the group's members…";
pub const SEEN_EMPTY: &str = "Nobody yet";

pub fn selected(n: usize) -> String {
    format!("{n} selected")
}

pub fn tab_label(name: &str, count: usize) -> String {
    format!("{name} ({count})")
}

pub const VOICE_PLAY: &str = "Play";
pub const VOICE_PAUSE: &str = "Pause";

/// Under a voice message zalor cannot decode: it opens in the system's player instead.
pub fn voice_unsupported(format: &str) -> String {
    format!("{format}: click to open in the system player")
}
