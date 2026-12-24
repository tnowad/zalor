//! What a message's content parses into.

use super::{action, template};
pub use action::QuickReply;
pub use template::Template;

/// What a message shows.
#[derive(Clone, PartialEq, Eq)]
pub enum Content {
    /// Text, with styled and mentioned ranges.
    Text {
        text: String,
        spans: Vec<Span>,
    },
    Photo(Media),
    Video(Media),
    Gif(Media),
    Voice(Media),
    File(FileInfo),
    Sticker(StickerRef),
    Link(Link),
    Contact(Contact),
    Location(Location),
    Call(CallLog),
    /// A poll was created (`event` `None`), or voted on, changed or closed (`event` the line).
    Poll {
        question: String,
        event: Option<String>,
        /// `params.pollId`, to find the poll on the group board.
        poll_id: Option<i64>,
    },
    Todo(String),
    /// A `chat.todo` line that carries the task (`params.item` with an `id`): `action` is
    /// `todo.create`, `todo.update`, `todo.delete`, `todo.remind` and so on. Read the task with
    /// `api::todo::TodoItem::from_value`.
    Task {
        action: String,
        item: serde_json::Value,
    },
    /// An Official Account list, e-card, widget or other card ([`Template`]).
    Template(Template),
    /// A system line: member and group changes, pins, reminders, ...
    Notice(String),
    Recalled,
    Unsupported {
        msg_type: String,
    },
}

zalo_redact::redacted_debug!(
    enum Content {
        Text,
        Call,
        Poll,
        Todo,
        Task,
        Notice,
        Recalled,
        Unsupported,
    },
    nested {
        Photo,
        Video,
        Gif,
        Voice,
        File,
        Sticker,
        Link,
        Contact,
        Location,
        Template
    }
);

/// A message's content and its reply quote.
#[derive(Clone, PartialEq, Eq)]
pub struct Parsed {
    pub content: Content,
    pub quote: Option<Quote>,
    /// Chips an Official Account offers with the message.
    pub quick_replies: Vec<QuickReply>,
}

zalo_redact::redacted_debug!(
    struct Parsed {}
);

/// A styled or mentioned range of a text, in `char`s (converted from Zalo's UTF-16 units).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub len: usize,
    pub style: SpanStyle,
}

#[derive(Clone, PartialEq, Eq)]
pub enum SpanStyle {
    Bold,
    Italic,
    Underline,
    Strike,
    /// `0xRRGGBB`.
    Color(u32),
    Size(u8),
    /// A mentioned user; `None` for @All.
    Mention(Option<String>),
}

zalo_redact::redacted_debug!(
    enum SpanStyle {
        Bold,
        Italic,
        Underline,
        Strike,
        Color,
        Size,
        Mention,
    }
);

/// A photo, video, GIF or voice message.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Media {
    /// The content (for photos the picture shown inline, as JPEG).
    pub url: String,
    /// The small picture (photo thumbnail, video poster, GIF first frame).
    pub thumb: String,
    /// The full-size picture of a photo.
    pub hd: String,
    pub width: u32,
    pub height: u32,
    /// Milliseconds (videos and voice).
    pub duration_ms: u32,
    pub size: u64,
    /// Caption.
    pub caption: String,
    pub album: Option<AlbumPos>,
}

zalo_redact::redacted_debug!(struct Media { width, height, duration_ms, size });

/// A photo's place in an album.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AlbumPos {
    pub id: String,
    pub index: u32,
    pub total: u32,
}

zalo_redact::redacted_debug!(struct AlbumPos { index, total });

#[derive(Clone, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
    pub ext: String,
    pub url: String,
    pub thumb: String,
    /// A folder sent as a zip (`params.fType` 2).
    pub folder: bool,
}

zalo_redact::redacted_debug!(struct FileInfo { size, folder });

/// A sticker. `url` is the picture to show.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StickerRef {
    pub id: u64,
    pub cat_id: u64,
    pub url: String,
}

zalo_redact::redacted_debug!(struct StickerRef { id, cat_id });

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    pub title: String,
    pub description: String,
    pub thumb: String,
    /// Site name or host.
    pub site: String,
    /// `recommened.stickerset`: the pack the card offers (`params.id`); 0 for a plain link.
    pub sticker_pack: u64,
    /// The words the sender typed with the link; empty where they only title the card.
    pub text: String,
}

zalo_redact::redacted_debug!(struct Link { sticker_pack });

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Contact {
    pub uid: String,
    pub name: String,
    pub avatar: String,
    pub detail: String,
}

zalo_redact::redacted_debug!(
    struct Contact {}
);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Location {
    /// Empty, like `lng`, when what was sent is not a place.
    pub lat: String,
    pub lng: String,
    pub label: String,
    pub address: String,
    /// The preview picture's address as sent: whoever loads it checks the host first.
    pub thumb: String,
    /// `chat.livelocation`, and the updates of one.
    pub live: bool,
    /// Set on a `chat.msg.update`: the global id of the message whose sharing it ends, empty
    /// for an update zalor ignores. Never a message of its own.
    pub update_of: Option<String>,
}

zalo_redact::redacted_debug!(
    struct Location {}
);

/// A call log line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallLog {
    pub video: bool,
    pub missed: bool,
    pub group: bool,
    pub duration_s: u32,
}

/// The message a reply quotes.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Quote {
    pub owner: String,
    pub msg_id: String,
    pub text: String,
    pub thumb: String,
}

zalo_redact::redacted_debug!(
    struct Quote {}
);
