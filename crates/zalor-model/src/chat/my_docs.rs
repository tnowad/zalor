//! "My Documents" (the zCloud tool's `MY_CLOUD` screen): every photo, video, file, voice
//! message, link and text of the My Cloud conversation in one list, with a size per kind, a sort and a view.
//!
//! The original (`compact-app-pc.*.js`, offsets from the minified bundle) keeps a local zCloud
//! store and lists it with `CloudService.filterAndSort(sortBy, direction, convId, {offset,
//! limit: 60, type})` @16416398..16420000. zalor has no message store, so the list is built
//! from the messages of the conversation that are loaded; the screen asks for older pages
//! until the history is complete ([`has_older`]). This is the one deviation.
//!
//! | here | original |
//! |---|---|
//! | [`DocKind`] | `chat.photo` (+ `chat.photo2`, `chat.doodle`), `chat.video.msg`, `share.file`, `chat.voice` |
//! | [`DocSort`] | the sort options `U` @16428516 |
//! | [`Usage`] | `usageByConversation[convId].type` summed per kind @16438594 |
//! | [`PAGE`] | `rCMR` constant `a` = 60, items per page |

use crate::domain::{AttachmentKind, Message, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp};
use crate::search_filter::FileType;
use crate::state::State;

/// `rCMR` constant `a`: items per page of the list.
pub const PAGE: usize = 60;

/// Android's per-send limit is not known; this is the message selection's.
pub const MAX_SEND: usize = crate::recall::MAX_SELECTED;

/// What an item is: the four media types the screen groups by, and the texts and links that
/// are kept there too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocKind {
    Photo,
    Video,
    File,
    Voice,
    Text,
    Link,
}

impl DocKind {
    /// The kinds that take space, shown as tiles.
    pub const MEDIA: [Self; 4] = [Self::Photo, Self::Video, Self::File, Self::Voice];
}

/// The type filter (Android's "Filter by file type").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TypeFilter {
    #[default]
    All,
    PhotoVideo,
    Audio,
    Text,
    Link,
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Archive,
}

impl TypeFilter {
    pub const ALL: [Self; 10] = [
        Self::All,
        Self::PhotoVideo,
        Self::Text,
        Self::Link,
        Self::Pdf,
        Self::Document,
        Self::Spreadsheet,
        Self::Presentation,
        Self::Archive,
        Self::Audio,
    ];

    pub fn matches(self, item: &DocItem) -> bool {
        let file = |t: FileType| item.kind == DocKind::File && t.matches(&item.name);
        let ext = |list: &[&str]| {
            item.kind == DocKind::File
                && item
                    .name
                    .rsplit_once('.')
                    .is_some_and(|(_, e)| list.contains(&e.to_ascii_lowercase().as_str()))
        };
        match self {
            Self::All => true,
            Self::PhotoVideo => matches!(item.kind, DocKind::Photo | DocKind::Video),
            Self::Audio => {
                item.kind == DocKind::Voice || ext(&["mp3", "m4a", "aac", "wav", "ogg", "flac"])
            }
            Self::Text => item.kind == DocKind::Text,
            Self::Link => item.kind == DocKind::Link,
            Self::Pdf => file(FileType::Pdf),
            Self::Document => file(FileType::Word) || ext(&["txt", "rtf", "odt", "md"]),
            Self::Spreadsheet => file(FileType::Excel) || ext(&["csv", "ods"]),
            Self::Presentation => file(FileType::PowerPoint) || ext(&["pptx", "odp"]),
            Self::Archive => ext(&["zip", "rar", "7z", "tar", "gz", "xz"]),
        }
    }
}

/// The sort menu, in the order the original lists it (`U` @16428516).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocSort {
    /// "Size descending", the default (`defaultValue`).
    #[default]
    SizeDesc,
    SizeAsc,
    /// "Sent time (newest to oldest)".
    TimeDesc,
    TimeAsc,
}

impl DocSort {
    pub const ALL: [Self; 4] = [Self::SizeDesc, Self::SizeAsc, Self::TimeDesc, Self::TimeAsc];
}

/// `setViewMode`: the list or the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocView {
    #[default]
    List,
    Grid,
}

/// One row of the list.
#[derive(Clone, PartialEq, Eq)]
pub struct DocItem {
    /// The message's row id.
    pub uid: u64,
    /// Needed to delete it and to jump to it.
    pub server_id: MsgId,
    pub ts: Timestamp,
    pub kind: DocKind,
    pub name: String,
    /// Bytes; 0 when the server did not say.
    pub size: u64,
    pub url: Option<String>,
    pub thumb_url: Option<String>,
    pub duration_ms: u32,
}

zalo_redact::redacted_debug!(struct DocItem { uid, server_id, ts, size, duration_ms });

/// Bytes per kind, `r` @16438594.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub photo: u64,
    pub video: u64,
    pub file: u64,
    pub voice: u64,
}

impl Usage {
    pub fn of(&self, kind: DocKind) -> u64 {
        match kind {
            DocKind::Text | DocKind::Link => 0,
            DocKind::Photo => self.photo,
            DocKind::Video => self.video,
            DocKind::File => self.file,
            DocKind::Voice => self.voice,
        }
    }

    pub fn total(&self) -> u64 {
        self.photo + self.video + self.file + self.voice
    }
}

/// The kind a message counts as, `None` for stickers, cards, notices and the like. GIFs are
/// not photos in the original (`MSG_PHOTO`, `MSG_PHOTO_2`, `MSG_DOODLE` only).
pub fn kind_of(m: &Message) -> Option<DocKind> {
    let a = match &m.body {
        MessageBody::Attachment(a) => a,
        MessageBody::Link(_) => return Some(DocKind::Link),
        MessageBody::Text(t) => return Some(text_kind(t)),
        MessageBody::RichText(r) => return Some(text_kind(&r.text)),
        _ => return None,
    };
    match a.kind {
        AttachmentKind::Image { .. } => Some(DocKind::Photo),
        AttachmentKind::Video { .. } => Some(DocKind::Video),
        AttachmentKind::Voice => Some(DocKind::Voice),
        AttachmentKind::File => Some(DocKind::File),
        AttachmentKind::Gif { .. } => None,
    }
}

/// A text with a web address in it counts as a link.
fn text_kind(text: &str) -> DocKind {
    if text
        .split_whitespace()
        .any(|w| w.starts_with("http://") || w.starts_with("https://"))
    {
        DocKind::Link
    } else {
        DocKind::Text
    }
}

fn item_of(m: &Message) -> Option<DocItem> {
    let kind = kind_of(m)?;
    let mut item = DocItem {
        uid: m.uid,
        // A message the server does not know yet can be neither deleted nor jumped to.
        server_id: m.server_id.clone()?,
        ts: m.ts,
        kind,
        name: String::new(),
        size: 0,
        url: None,
        thumb_url: None,
        duration_ms: 0,
    };
    let first_line = |t: &str| t.trim().lines().next().unwrap_or_default().to_owned();
    match &m.body {
        MessageBody::Attachment(a) => {
            item.name.clone_from(&a.name);
            item.size = a.size;
            item.url.clone_from(&a.url);
            item.thumb_url = a.preview_url().map(str::to_owned);
            item.duration_ms = a.duration_ms;
        }
        MessageBody::Link(l) => {
            item.name = if l.title.trim().is_empty() {
                l.url.clone()
            } else {
                l.title.clone()
            };
        }
        MessageBody::Text(t) => item.name = first_line(t),
        MessageBody::RichText(r) => item.name = first_line(&r.text),
        _ => return None,
    }
    Some(item)
}

/// Keeps the items the type filter and the search box let through.
pub fn narrow(items: &mut Vec<DocItem>, filter: TypeFilter, query: &str) {
    let query = query.trim();
    items.retain(|i| {
        filter.matches(i) && (query.is_empty() || crate::text::matches_search(&i.name, query))
    });
}

/// Sorts `items` as the menu says; ties keep the newest first.
pub fn sort_items(items: &mut [DocItem], sort: DocSort) {
    items.sort_by(|a, b| {
        let newest_first = b.ts.cmp(&a.ts).then(b.uid.cmp(&a.uid));
        match sort {
            DocSort::SizeDesc => b.size.cmp(&a.size).then(newest_first),
            DocSort::SizeAsc => a.size.cmp(&b.size).then(newest_first),
            DocSort::TimeDesc => newest_first,
            DocSort::TimeAsc => a.ts.cmp(&b.ts).then(a.uid.cmp(&b.uid)),
        }
    });
}

/// The conversation My Documents lists: the My Cloud chat.
pub fn cloud_conv(state: &State) -> Option<ConvId> {
    state
        .conversations()
        .find(|c| c.special == crate::SpecialChat::MyCloud)
        .map(|c| c.id.clone())
}

/// The documents of the My Cloud conversation, filtered by `kind` (all when `None`) and sorted.
pub fn items(state: &State, kind: Option<DocKind>, sort: DocSort) -> Vec<DocItem> {
    let Some(window) = cloud_conv(state).and_then(|c| state.messages(&c)) else {
        return Vec::new();
    };
    let mut out: Vec<DocItem> = window
        .iter()
        .filter_map(item_of)
        .filter(|i| kind.is_none_or(|k| i.kind == k))
        .collect();
    sort_items(&mut out, sort);
    out
}

/// Bytes per kind over the loaded history.
pub fn usage(state: &State) -> Usage {
    let mut u = Usage::default();
    for i in items(state, None, DocSort::TimeDesc) {
        match i.kind {
            DocKind::Photo => u.photo += i.size,
            DocKind::Video => u.video += i.size,
            DocKind::File => u.file += i.size,
            DocKind::Voice => u.voice += i.size,
            DocKind::Text | DocKind::Link => {}
        }
    }
    u
}

/// How many messages of the conversation are loaded.
pub fn loaded(state: &State) -> usize {
    cloud_conv(state)
        .and_then(|c| state.messages(&c))
        .map_or(0, super::window::MessageWindow::len)
}

/// Whether older history can still be loaded (so the list may be incomplete).
pub fn has_older(state: &State) -> bool {
    cloud_conv(state)
        .and_then(|c| state.messages(&c))
        .is_some_and(super::window::MessageWindow::has_older)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(uid: u64, ts: i64, size: u64, kind: DocKind) -> DocItem {
        DocItem {
            uid,
            server_id: MsgId::new(uid.to_string()),
            ts: Timestamp::from_millis(ts),
            kind,
            name: String::new(),
            size,
            url: None,
            thumb_url: None,
            duration_ms: 0,
        }
    }

    fn uids(items: &[DocItem]) -> Vec<u64> {
        items.iter().map(|i| i.uid).collect()
    }

    #[test]
    fn sorts_by_size_and_time_in_both_directions() {
        let mut v = vec![
            item(1, 10, 5, DocKind::File),
            item(2, 30, 9, DocKind::Photo),
            item(3, 20, 5, DocKind::Video),
        ];
        sort_items(&mut v, DocSort::SizeDesc);
        assert_eq!(uids(&v), [2, 3, 1], "equal sizes: newest first");
        sort_items(&mut v, DocSort::SizeAsc);
        assert_eq!(uids(&v), [3, 1, 2]);
        sort_items(&mut v, DocSort::TimeDesc);
        assert_eq!(uids(&v), [2, 3, 1]);
        sort_items(&mut v, DocSort::TimeAsc);
        assert_eq!(uids(&v), [1, 3, 2]);
    }

    #[test]
    fn usage_totals_per_kind() {
        let u = Usage {
            photo: 1,
            video: 2,
            file: 3,
            voice: 4,
        };
        assert_eq!(u.total(), 10);
        assert_eq!(u.of(DocKind::File), 3);
    }

    fn attach(server: &str, ts: i64, kind: AttachmentKind, size: u64) -> crate::IncomingMessage {
        crate::IncomingMessage {
            server_id: MsgId::new(server),
            local_id: None,
            sender: crate::UserId::new("me"),
            ts: Timestamp::from_millis(ts),
            body: MessageBody::Attachment(crate::domain::Attachment {
                kind,
                name: format!("n{server}"),
                size,
                ..Default::default()
            }),
            reactions: crate::Reactions::default(),
        }
    }

    #[test]
    fn lists_only_the_cloud_chats_media_filtered_and_sorted() {
        let mut s = State::new();
        s.apply(crate::ClientEvent::LoggedIn(crate::Account {
            user_id: crate::UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut cloud = crate::Conversation::new(
            ConvId::new("c"),
            crate::domain::ConversationKind::Direct {
                peer: crate::UserId::new("me"),
            },
            "My Cloud",
        );
        cloud.special = crate::SpecialChat::MyCloud;
        s.apply(crate::ClientEvent::ConversationsLoaded(vec![cloud]));
        let img = AttachmentKind::Image {
            width: 1,
            height: 1,
        };
        for (id, ts, kind, size) in [
            ("1", 10, img, 300),
            ("2", 20, AttachmentKind::File, 900),
            ("3", 30, AttachmentKind::Voice, 50),
            (
                "4",
                40,
                AttachmentKind::Gif {
                    width: 1,
                    height: 1,
                },
                70,
            ),
        ] {
            s.apply(crate::ClientEvent::MessageReceived {
                conv: ConvId::new("c"),
                message: attach(id, ts, kind, size),
            });
        }
        let all = items(&s, None, DocSort::SizeDesc);
        assert_eq!(
            all.iter().map(|i| i.server_id.as_str()).collect::<Vec<_>>(),
            ["2", "1", "3"],
            "the GIF is not a document"
        );
        assert_eq!(items(&s, Some(DocKind::Voice), DocSort::TimeDesc).len(), 1);
        let u = usage(&s);
        assert_eq!((u.photo, u.file, u.voice, u.total()), (300, 900, 50, 1250));
        assert_eq!(loaded(&s), 4);
    }

    #[test]
    fn texts_and_links_are_listed_searched_and_filtered_by_type() {
        let item = |uid, name: &str, kind| {
            let mut i = item(uid, 1, 0, kind);
            name.clone_into(&mut i.name);
            i
        };
        assert_eq!(text_kind("see https://a.test now"), DocKind::Link);
        assert_eq!(text_kind("ghi chú"), DocKind::Text);
        let all = vec![
            item(1, "Ghi chú họp", DocKind::Text),
            item(2, "report.PDF", DocKind::File),
            item(3, "photos.zip", DocKind::File),
            item(4, "", DocKind::Photo),
        ];
        let got = |filter, query: &str| {
            let mut v = all.clone();
            narrow(&mut v, filter, query);
            uids(&v)
        };
        assert_eq!(got(TypeFilter::All, "ghi chu"), [1]);
        assert_eq!(got(TypeFilter::Pdf, ""), [2]);
        assert_eq!(got(TypeFilter::Archive, ""), [3]);
        assert_eq!(got(TypeFilter::PhotoVideo, ""), [4]);
    }

    #[test]
    fn sending_from_my_documents_forwards_the_picks_oldest_first() {
        let mut s = State::new();
        s.apply(crate::ClientEvent::LoggedIn(crate::Account {
            user_id: crate::UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = |id: &str, special| {
            let mut c = crate::Conversation::new(
                ConvId::new(id),
                crate::domain::ConversationKind::Direct {
                    peer: crate::UserId::new(id),
                },
                id,
            );
            c.special = special;
            c
        };
        s.apply(crate::ClientEvent::ConversationsLoaded(vec![
            conv("c", crate::SpecialChat::MyCloud),
            conv("friend", crate::SpecialChat::default()),
        ]));
        for (id, ts) in [("1", 10), ("2", 20)] {
            s.apply(crate::ClientEvent::MessageReceived {
                conv: ConvId::new("c"),
                message: attach(id, ts, AttachmentKind::File, 1),
            });
        }
        let picks = [MsgId::new("2"), MsgId::new("1"), MsgId::new("gone")];
        assert_eq!(
            s.send_from_my_docs(&ConvId::new("friend"), &picks),
            Some(crate::Command::ForwardMany {
                conv: ConvId::new("c"),
                msgs: vec![MsgId::new("1"), MsgId::new("2")],
                targets: vec![ConvId::new("friend")],
                note: None,
                drop_caption: false,
            })
        );
    }
}
