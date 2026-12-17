//! "My Documents" (the zCloud tool's `MY_CLOUD` screen): every photo, video, file and voice
//! message of the My Cloud conversation in one list, with a size per kind, a sort and a view.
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
use crate::state::State;

/// `rCMR` constant `a`: items per page of the list.
pub const PAGE: usize = 60;

/// The four media types the screen groups by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocKind {
    Photo,
    Video,
    File,
    Voice,
}

impl DocKind {
    pub const ALL: [Self; 4] = [Self::Photo, Self::Video, Self::File, Self::Voice];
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
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// The kind a message counts as, `None` for text, stickers, cards and the like. GIFs are not
/// photos in the original (`MSG_PHOTO`, `MSG_PHOTO_2`, `MSG_DOODLE` only).
pub fn kind_of(m: &Message) -> Option<DocKind> {
    let MessageBody::Attachment(a) = &m.body else {
        return None;
    };
    match a.kind {
        AttachmentKind::Image { .. } => Some(DocKind::Photo),
        AttachmentKind::Video { .. } => Some(DocKind::Video),
        AttachmentKind::Voice => Some(DocKind::Voice),
        AttachmentKind::File => Some(DocKind::File),
        AttachmentKind::Gif { .. } => None,
    }
}

fn item_of(m: &Message) -> Option<DocItem> {
    let kind = kind_of(m)?;
    let MessageBody::Attachment(a) = &m.body else {
        return None;
    };
    Some(DocItem {
        uid: m.uid,
        // A message the server does not know yet can be neither deleted nor jumped to.
        server_id: m.server_id.clone()?,
        ts: m.ts,
        kind,
        name: a.name.clone(),
        size: a.size,
        url: a.url.clone(),
        thumb_url: a.preview_url().map(str::to_owned),
        duration_ms: a.duration_ms,
    })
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
}
