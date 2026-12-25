//! The gallery: the photos, videos, files, links and voice messages of every chat that are on
//! this device (the history, plus what is loaded). The backend reads the history once; after
//! that the index follows the same changes the history is told ([`crate::HistoryOp`]), so a
//! recalled, deleted or expired message leaves it at once. What may be shown is decided when it
//! is read ([`crate::State::gallery_shown`]): hidden and unknown chats never are.

mod index;
mod similar;
mod snapshot;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub use index::GalleryIndex;
pub use similar::{Fingerprint, NEAR_BITS, group_similar};
pub use snapshot::GallerySnapshot;

use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::{AttachmentKind, MessageBody};

/// The most items kept; the newest.
pub const MAX_ITEMS: usize = 200_000;
/// The most links one message gives.
const MAX_LINKS: usize = 8;
/// The longest name or address kept, in bytes.
const MAX_TEXT: usize = 2_048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GalleryKind {
    Photo,
    Video,
    File,
    Link,
    Voice,
}

impl GalleryKind {
    pub const ALL: [Self; 5] = [
        Self::Photo,
        Self::Video,
        Self::File,
        Self::Link,
        Self::Voice,
    ];
}

/// One thing shared.
#[derive(Clone, PartialEq, Eq)]
pub struct GalleryItem {
    pub conv: ConvId,
    pub msg: MsgId,
    /// Which of the message's items (a text may hold several links).
    pub part: u8,
    pub sender: UserId,
    pub ts: Timestamp,
    pub kind: GalleryKind,
    /// The file name, the caption or the link's title.
    pub name: String,
    /// The content; a link's address.
    pub url: String,
    /// The small picture.
    pub thumb: Option<String>,
    /// The full-size picture, when not `url`.
    pub full: Option<String>,
    pub size: u64,
    /// The disappearing time in ms (0 = none).
    pub ttl: i64,
}

zalo_redact::redacted_debug!(struct GalleryItem { part, kind, size, ttl });

impl GalleryItem {
    /// Whether its disappearing time is over at `now_ms`.
    pub fn expired(&self, now_ms: i64) -> bool {
        self.ttl > 0 && self.ts.millis().saturating_add(self.ttl) <= now_ms
    }
}

fn cut(text: &str) -> String {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// What a message gives the gallery; nothing for one that shares nothing.
pub fn items_of(
    conv: &ConvId,
    msg: &MsgId,
    sender: &UserId,
    ts: Timestamp,
    body: &MessageBody,
    ttl: i64,
) -> Vec<GalleryItem> {
    let item = |part, kind, name: &str, url: &str| GalleryItem {
        conv: conv.clone(),
        msg: msg.clone(),
        part,
        sender: sender.clone(),
        ts,
        kind,
        name: cut(name),
        url: cut(url),
        thumb: None,
        full: None,
        size: 0,
        ttl,
    };
    let links = |text: &str| -> Vec<GalleryItem> {
        let mut seen = HashSet::new();
        crate::links::find_links(text)
            .into_iter()
            .map(|r| crate::links::link_url(&text[r]))
            .filter(|url| url.len() <= MAX_TEXT && seen.insert(url.clone()))
            .take(MAX_LINKS)
            .zip(0..)
            .map(|(url, part)| item(part, GalleryKind::Link, &url, &url))
            .collect()
    };
    match body {
        MessageBody::Attachment(a) => {
            let kind = match a.kind {
                AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => GalleryKind::Photo,
                AttachmentKind::Video { .. } => GalleryKind::Video,
                AttachmentKind::File => GalleryKind::File,
                AttachmentKind::Voice => GalleryKind::Voice,
            };
            let Some(url) = a.url.as_deref().filter(|u| u.len() <= MAX_TEXT) else {
                return Vec::new();
            };
            let mut it = item(0, kind, a.title(), url);
            it.thumb = a
                .preview_url()
                .filter(|u| u.len() <= MAX_TEXT)
                .map(str::to_owned);
            it.full = a
                .full_url
                .as_deref()
                .filter(|u| u.len() <= MAX_TEXT)
                .map(str::to_owned);
            it.size = a.size;
            vec![it]
        }
        MessageBody::Text(text) => links(text),
        MessageBody::RichText(rich) => links(&rich.text),
        // A sticker pack's card is not a shared link.
        MessageBody::Link(l) if l.sticker_pack.is_none() && !l.url.is_empty() => {
            let name = if l.title.is_empty() { &l.url } else { &l.title };
            let mut it = item(0, GalleryKind::Link, name, &l.url);
            it.thumb.clone_from(&l.thumb_url);
            vec![it]
        }
        _ => Vec::new(),
    }
}

/// The answer to [`GalleryCommand::Check`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub asked: HashSet<(ConvId, MsgId)>,
    pub no_delete: HashSet<(ConvId, MsgId)>,
    pub no_forward: HashSet<(ConvId, MsgId)>,
}

zalo_redact::redacted_debug!(
    struct Checked {}
);

/// What the client answers about the gallery.
#[derive(Clone, PartialEq, Eq)]
pub enum GalleryEvent {
    /// What the history on this device holds. `truncated`: older items were left out.
    Loaded {
        index: Box<GalleryIndex>,
        truncated: bool,
    },
    /// Which of the messages asked about cannot be deleted or forwarded from here.
    Checked(Box<Checked>),
    /// Groups of downloaded pictures that are the same or nearly the same.
    Similar {
        groups: Vec<SimilarGroup>,
        /// How many pictures were looked at.
        looked: usize,
    },
}

zalo_redact::redacted_debug!(
    enum GalleryEvent {
        Loaded,
        Checked,
        Similar,
    }
);

/// What the gallery asks of the client.
#[derive(Clone, PartialEq, Eq)]
pub enum GalleryCommand {
    /// Read the history on this device.
    Load,
    /// Whether these messages can be deleted and forwarded without asking Zalo for them first:
    /// some are only text in the history on this device.
    Check { picks: Vec<(ConvId, Vec<MsgId>)> },
    /// Look for duplicate and similar pictures among the downloaded files.
    FindSimilar,
    /// Forward these messages (per chat, oldest first) to `targets`.
    Forward {
        picks: Vec<(ConvId, Vec<MsgId>)>,
        targets: Vec<ConvId>,
        note: Option<String>,
    },
    /// Delete these messages for this account only.
    DeleteForMe { picks: Vec<(ConvId, Vec<MsgId>)> },
}

zalo_redact::redacted_debug!(
    enum GalleryCommand {
        Load,
        Check,
        FindSimilar,
        Forward,
        DeleteForMe,
    }
);

/// A downloaded picture, with a small copy of it to review it by.
#[derive(Clone, PartialEq, Eq)]
pub struct SimilarPicture {
    /// Names it in a delete job, as in the storage view.
    pub url: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    /// The small copy, RGBA.
    pub preview: Arc<[u8]>,
}

zalo_redact::redacted_debug!(struct SimilarPicture { size, width, height });

/// Pictures that look alike; the first is the best one (the most pixels, then bytes).
#[derive(Clone, PartialEq, Eq)]
pub struct SimilarGroup {
    /// The same file contents.
    pub exact: bool,
    pub pictures: Vec<SimilarPicture>,
}

zalo_redact::redacted_debug!(struct SimilarGroup { exact });

/// The search for similar pictures.
#[derive(Clone, Default)]
enum Search {
    #[default]
    Unasked,
    Running,
    Done(Arc<(Vec<SimilarGroup>, usize)>),
}

/// The index; lives in [`crate::State`].
#[derive(Clone, Default)]
pub struct Gallery {
    index: GalleryIndex,
    /// Recalled or deleted while the app runs: a read of the history must not bring it back.
    gone: HashSet<(ConvId, MsgId)>,
    /// Deleted chats: nothing up to this time is shown or comes back.
    dropped: Arc<HashMap<ConvId, i64>>,
    revision: u64,
    /// The changes that took something away.
    removals: u64,
    /// The gallery was opened: the index follows changes.
    pub(crate) wanted: bool,
    pub(crate) loading: bool,
    pub(crate) truncated: bool,
    similar: Search,
    checked: Option<Arc<Checked>>,
}

impl Gallery {
    /// Changes with every change of the items.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes when something left or was replaced: a list must follow at once, while new
    /// arrivals can wait a moment.
    pub fn removals(&self) -> u64 {
        self.removals
    }

    /// The history is being read.
    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn len(&self) -> usize {
        self.index.sorted.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.sorted.len() == 0
    }

    /// Everything, newest first, hidden chats included: read through
    /// [`crate::State::gallery_shown`].
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Arc<GalleryItem>> {
        let dropped = &self.dropped;
        self.index
            .sorted
            .iter()
            .filter(move |i| !snapshot::dropped(dropped, i))
    }

    /// Whether this item is still here: a list made a while ago may hold one that left.
    pub fn holds(&self, item: &GalleryItem) -> bool {
        !snapshot::dropped(&self.dropped, item)
            && self.index.get(&item.conv, &item.msg, item.part).is_some()
    }

    pub(crate) fn snapshot(&self, shown: HashSet<ConvId>) -> GallerySnapshot {
        GallerySnapshot {
            items: self.index.sorted.clone(),
            dropped: self.dropped.clone(),
            shown,
        }
    }

    /// The last answer about what can be deleted and forwarded.
    pub fn checked(&self) -> Option<&Checked> {
        self.checked.as_deref()
    }

    pub(crate) fn set_checked(&mut self, checked: Checked) {
        self.checked = Some(Arc::new(checked));
    }

    pub(crate) fn forget_checked(&mut self) {
        self.checked = None;
    }

    /// The last search for similar pictures.
    pub fn similar(&self) -> Option<&(Vec<SimilarGroup>, usize)> {
        match &self.similar {
            Search::Done(found) => Some(found),
            _ => None,
        }
    }

    pub fn searching_similar(&self) -> bool {
        matches!(self.similar, Search::Running)
    }

    pub(crate) fn set_similar(&mut self, groups: Vec<SimilarGroup>, looked: usize) {
        self.similar = Search::Done(Arc::new((groups, looked)));
    }

    /// Drops the last answer; a search under way stays one.
    pub fn forget_similar(&mut self) {
        if let Search::Done(_) = self.similar {
            self.similar = Search::Unasked;
        }
    }

    /// False while a search runs already.
    pub(crate) fn start_similar(&mut self) -> bool {
        let start = !self.searching_similar();
        self.similar = Search::Running;
        start
    }

    fn take_out(&mut self, conv: &ConvId, msg: &MsgId) -> bool {
        let taken = self.index.take(conv, msg);
        self.removals += u64::from(taken);
        taken
    }

    /// Takes a message's items in, in place of what it had.
    pub(crate) fn put(&mut self, conv: &ConvId, msg: &MsgId, items: Vec<GalleryItem>) {
        let key = (conv.clone(), msg.clone());
        if self.gone.contains(&key) {
            return;
        }
        let items: Vec<_> = items
            .into_iter()
            .filter(|i| !snapshot::dropped(&self.dropped, i))
            .collect();
        // Unchanged (a reaction, a receipt): nothing to redraw.
        let had = self.index.by_msg.get(&key);
        let same = had.is_some_and(|(_, n)| usize::from(*n) == items.len())
            && items
                .iter()
                .all(|i| self.index.get(conv, msg, i.part).is_some_and(|a| **a == *i));
        if same || (items.is_empty() && had.is_none()) {
            return;
        }
        self.take_out(conv, msg);
        self.index
            .add(key, items.into_iter().map(Arc::new).collect());
        while self.index.sorted.len() > MAX_ITEMS && self.index.drop_oldest() {
            self.truncated = true;
        }
        self.revision += 1;
    }

    /// What the history holds. A message already here (it is loaded, so newer) stays. The
    /// work is in what was here before, not in what comes.
    pub(crate) fn take_loaded(&mut self, index: GalleryIndex, truncated: bool) {
        self.loading = false;
        self.truncated |= truncated;
        let live = std::mem::replace(&mut self.index, index);
        for (conv, msg) in &self.gone {
            self.index.take(conv, msg);
        }
        for ((conv, msg), (_, parts)) in &live.by_msg {
            let items = (0..*parts)
                .filter_map(|part| live.get(conv, msg, part).cloned())
                .collect();
            self.index.take(conv, msg);
            self.index.add((conv.clone(), msg.clone()), items);
        }
        while self.index.sorted.len() > MAX_ITEMS && self.index.drop_oldest() {
            self.truncated = true;
        }
        self.revision += 1;
    }

    /// Recalled, deleted or disappeared.
    pub(crate) fn remove(&mut self, conv: &ConvId, msg: &MsgId) {
        self.gone.insert((conv.clone(), msg.clone()));
        if self.take_out(conv, msg) {
            self.revision += 1;
        }
    }

    /// The chat was deleted up to `up_to`. Nothing is walked: what is older is passed over.
    pub(crate) fn drop_chat(&mut self, conv: &ConvId, up_to: Timestamp) {
        Arc::make_mut(&mut self.dropped).insert(conv.clone(), up_to.millis());
        self.removals += 1;
        self.revision += 1;
    }
}

#[cfg(test)]
mod tests;
