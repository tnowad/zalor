//! The words read in photos, so that search finds photos by them (`docs/ocr.md`). Off unless the
//! user turns it on; on this device only.
//!
//! An entry lives no longer than its message: every removal the model logs for the message
//! history (recall, "delete for me", expiry, a deleted chat) takes it, sign-out drops the whole
//! list, and turning the setting off erases it. Photos of disappearing messages and of chats
//! with block sharing on are never taken.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{HistoryOp, State};
use crate::domain::{AttachmentKind, MessageBody};
use crate::ids::{ConvId, MsgId, Timestamp, UserId};

/// The most photos kept; the oldest go first.
pub const MAX_PHOTOS: usize = 5_000;
/// The most characters kept of one photo.
const MAX_CHARS: usize = 2_000;

/// What was read in one photo. An empty text remembers that there was none.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoText {
    pub conv: ConvId,
    pub msg: MsgId,
    pub sender: UserId,
    pub ts: Timestamp,
    pub text: String,
    /// Read from a reduced picture: read again when the full one is on the device.
    #[serde(default)]
    pub reduced: bool,
}

zalo_redact::redacted_debug!(
    struct PhotoText {}
);

/// The most removals noted before the list is read. With more, the whole list goes.
pub const MAX_GONE: usize = 10_000;

/// A removal that came before the stored list was read: a chat and a message, or the time up to
/// which the chat went. No words. It is stored until the list is read, so that it holds when
/// the app ends before that.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PhotoGone {
    Message(ConvId, MsgId),
    Chat(ConvId, Timestamp),
}

zalo_redact::redacted_debug!(
    enum PhotoGone {
        Message,
        Chat,
    }
);

#[derive(Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts, not one state"
)]
pub(super) struct PhotoTexts {
    /// The setting; `None` until the app said (nothing is erased before that).
    pub(super) on: Option<bool>,
    entries: HashMap<(ConvId, MsgId), PhotoText>,
    /// The stored list was read: only then is it written over.
    loaded: bool,
    /// The history was deleted: what is still to be read from the disk is not taken.
    forgotten: bool,
    gone: HashSet<PhotoGone>,
    /// `gone` has what is not stored yet.
    unnoted: bool,
    dirty: bool,
    /// The setting is off and the files of every account are still to be removed.
    pub(super) erase: bool,
    /// The answer to [`crate::Command::ReadLocalPhoto`] not taken yet.
    local: Option<LocalPhoto>,
}

/// The address asked for, and what the device has of it.
pub type LocalPhoto = (String, Option<(String, Vec<u8>)>);

impl PhotoTexts {
    fn remove(&mut self, gone: &PhotoGone) {
        let before = self.entries.len();
        match gone {
            PhotoGone::Message(conv, msg) => {
                self.entries.remove(&(conv.clone(), msg.clone()));
            }
            PhotoGone::Chat(conv, up_to) => {
                self.entries.retain(|_, e| e.conv != *conv || e.ts > *up_to);
            }
        }
        self.dirty |= before != self.entries.len();
    }

    fn trim(&mut self) {
        if self.entries.len() <= MAX_PHOTOS {
            return;
        }
        let mut times: Vec<Timestamp> = self.entries.values().map(|e| e.ts).collect();
        times.sort_unstable_by(|a, b| b.cmp(a));
        let oldest_kept = times[MAX_PHOTOS - 1];
        self.entries.retain(|_, e| e.ts >= oldest_kept);
    }

    /// What the history is told to forget is forgotten here too.
    pub(super) fn follow(&mut self, op: &HistoryOp) {
        let gone = match op {
            HistoryOp::Recall { conv, msg } | HistoryOp::Delete { conv, msg } => {
                PhotoGone::Message(conv.clone(), msg.clone())
            }
            HistoryOp::Put { conv, message, .. } if message.body == MessageBody::Recalled => {
                PhotoGone::Message(conv.clone(), message.server_id.clone())
            }
            HistoryOp::DropChat { conv, up_to } => PhotoGone::Chat(conv.clone(), *up_to),
            _ => return,
        };
        self.remove(&gone);
        if !self.loaded {
            self.unnoted |= self.gone.insert(gone);
        }
    }
}

impl State {
    pub fn photo_search_on(&self) -> bool {
        self.photo_texts.on == Some(true)
    }

    /// The setting. Off erases what was read, also from the disk.
    pub fn set_photo_search(&mut self, on: bool) {
        let p = &mut self.photo_texts;
        let before = p.on.replace(on);
        // Turned off, or off at this start: nothing of any account may stay.
        if !on && before != Some(false) {
            p.dirty |= !p.entries.is_empty();
            p.entries.clear();
            p.erase = true;
            self.mark_changed();
        } else if on {
            p.erase = false;
        }
    }

    /// Whether every account's stored list is to be removed now; asked once.
    pub fn take_photo_erase(&mut self) -> bool {
        std::mem::take(&mut self.photo_texts.erase)
    }

    /// Removing did not work: asked again with the next change.
    pub fn photo_erase_failed(&mut self) {
        self.photo_texts.erase = !self.photo_search_on();
    }

    /// The keys of the photos search may show, to be looked at a few at a time.
    pub(crate) fn photo_text_keys(&self) -> Vec<(ConvId, MsgId)> {
        self.photo_texts
            .entries
            .iter()
            .filter(|(_, e)| !e.text.is_empty())
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The photo of `key`, when search may show it now.
    pub(crate) fn photo_text(&self, key: &(ConvId, MsgId)) -> Option<&PhotoText> {
        self.photo_texts
            .entries
            .get(key)
            .filter(|e| !self.is_hidden(&e.conv) && !self.sharing_blocked(&e.conv))
    }

    /// The removals to store, when the list is not read yet and there are new ones.
    pub fn take_photo_gone(&mut self) -> Option<Vec<PhotoGone>> {
        let p = &mut self.photo_texts;
        let due = !p.loaded && p.on != Some(false) && std::mem::take(&mut p.unnoted);
        due.then(|| p.gone.iter().cloned().collect())
    }

    /// Storing the removals did not work: they are taken again with the next change.
    pub fn photo_gone_not_stored(&mut self) {
        self.photo_texts.unnoted = true;
    }

    /// The removals an earlier run stored, before the list is read.
    pub fn restore_photo_gone(&mut self, noted: Vec<PhotoGone>) {
        let p = &mut self.photo_texts;
        if !p.loaded {
            p.gone.extend(noted);
        }
    }

    pub fn photo_texts_loaded(&self) -> bool {
        self.photo_texts.loaded
    }

    /// The stored list, read at sign-in.
    pub fn load_photo_texts(&mut self, stored: Vec<PhotoText>) {
        let p = &mut self.photo_texts;
        // Nothing stored is no news to anyone; neither is what was deleted before it was read.
        if stored.is_empty() || p.forgotten {
            p.loaded = true;
            p.gone.clear();
            return;
        }
        // Turned off since it was written: erased, not read.
        if p.on == Some(false) {
            p.dirty = true;
            p.gone.clear();
            p.loaded = true;
            self.mark_changed();
            return;
        }
        // Too many removals to keep track of: nothing stored is taken.
        if p.gone.len() > MAX_GONE {
            p.gone.clear();
            p.loaded = true;
            p.dirty = true;
            self.mark_changed();
            return;
        }
        for e in stored {
            p.entries
                .entry((e.conv.clone(), e.msg.clone()))
                .or_insert(e);
        }
        p.loaded = true;
        for gone in std::mem::take(&mut p.gone) {
            p.remove(&gone);
        }
        self.mark_changed();
    }

    pub(super) fn local_photo_read(&mut self, asked: String, found: Option<(String, Vec<u8>)>) {
        if self.photo_search_on() && self.account().is_some() {
            self.photo_texts.local = Some((asked, found));
        }
    }

    /// The answer to the last [`crate::Command::ReadLocalPhoto`], once.
    pub fn take_local_photo(&mut self) -> Option<LocalPhoto> {
        self.photo_texts.local.take()
    }

    /// Whether the photo of message `msg` may be read for search and is worth reading: not read
    /// yet, or only from a reduced picture while this one is `full`.
    pub fn wants_photo_text(&self, conv: &ConvId, msg: &MsgId, full: bool) -> bool {
        self.photo_search_on()
            && self
                .photo_texts
                .entries
                .get(&(conv.clone(), msg.clone()))
                .is_none_or(|e| full && e.reduced)
            && self.searchable_photo(conv, msg).is_some()
    }

    /// The sender and time of a message whose photo may be in search.
    fn searchable_photo(&self, conv: &ConvId, msg: &MsgId) -> Option<(UserId, Timestamp)> {
        if self.sharing_blocked(conv) || self.is_hidden(conv) || self.conv_ttl(conv) > 0 {
            return None;
        }
        let m = self.messages(conv)?.by_server_id(msg)?;
        let MessageBody::Attachment(a) = &m.body else {
            return None;
        };
        (matches!(a.kind, AttachmentKind::Image { .. }) && self.message_ttl(m) == 0)
            .then(|| (m.sender.clone(), m.ts))
    }

    /// What was read in the photo of `msg` (empty for none). Dropped when the message may not
    /// be in search by now.
    pub fn add_photo_text(&mut self, conv: &ConvId, msg: &MsgId, text: &str, full: bool) {
        if !self.wants_photo_text(conv, msg, full) {
            return;
        }
        let Some((sender, ts)) = self.searchable_photo(conv, msg) else {
            return;
        };
        let entry = PhotoText {
            conv: conv.clone(),
            msg: msg.clone(),
            sender,
            ts,
            text: text.chars().take(MAX_CHARS).collect(),
            reduced: !full,
        };
        let p = &mut self.photo_texts;
        p.entries.insert((conv.clone(), msg.clone()), entry);
        p.trim();
        p.dirty = true;
        self.mark_changed();
    }

    /// The photos with words that search may show now.
    pub fn photo_texts(&self) -> impl Iterator<Item = &PhotoText> {
        self.photo_texts.entries.values().filter(|e| {
            !e.text.is_empty() && !self.is_hidden(&e.conv) && !self.sharing_blocked(&e.conv)
        })
    }

    /// Forgets every photo's words: the history on this device was deleted.
    pub fn forget_photo_texts(&mut self) {
        // The stored history went: copies of what it held are stale too.
        self.removals.mark += 1;
        let p = &mut self.photo_texts;
        p.entries.clear();
        p.gone.clear();
        // The empty list replaces the stored one, also one not read yet.
        p.forgotten = true;
        p.loaded = true;
        p.dirty = true;
        self.mark_changed();
    }

    /// The list to store, when it changed since the last call. Entries older than
    /// `not_before` (the history's limit) and of chats that block sharing by now go.
    pub fn take_photo_texts(&mut self, not_before: Option<Timestamp>) -> Option<Vec<PhotoText>> {
        let blocked: HashSet<ConvId> = self
            .photo_texts
            .entries
            .keys()
            .filter(|(conv, _)| self.sharing_blocked(conv))
            .map(|(conv, _)| conv.clone())
            .collect();
        let p = &mut self.photo_texts;
        if !p.loaded {
            return None;
        }
        let before = p.entries.len();
        p.entries.retain(|_, e| {
            !blocked.contains(&e.conv) && not_before.is_none_or(|limit| e.ts >= limit)
        });
        let changed = std::mem::take(&mut p.dirty) || before != p.entries.len();
        changed.then(|| p.entries.values().cloned().collect())
    }

    /// Storing did not work: the list is taken again with the next change.
    pub fn photo_texts_not_stored(&mut self) {
        self.photo_texts.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Account, Attachment, ClientEvent, Conversation, ConversationKind, IncomingMessage,
        Reactions,
    };

    fn state() -> (State, ConvId, MsgId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("a");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation {
            id: conv.clone(),
            kind: ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            name: "An".into(),
            avatar_url: None,
            last_message: None,
            last_activity: Timestamp(1_000),
            unread: 0,
            marked_unread: false,
            pin_ts: None,
            tab: crate::ChatTab::default(),
            top_members: Vec::new(),
            stranger: false,
            special: crate::SpecialChat::None,
            rev: 0,
        }]));
        let msg = MsgId::new("10");
        s.apply(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: IncomingMessage {
                server_id: msg.clone(),
                local_id: None,
                sender: UserId::new("a"),
                ts: Timestamp(1_000),
                body: MessageBody::Attachment(Attachment {
                    kind: AttachmentKind::Image {
                        width: 10,
                        height: 10,
                    },
                    name: String::new(),
                    size: 0,
                    url: Some("https://p.zdn.vn/a.jpg".into()),
                    thumb_url: None,
                    full_url: None,
                    duration_ms: 0,
                    album: None,
                    folder: false,
                    urgency: None,
                }),
                reactions: Reactions::default(),
            },
        });
        s.set_photo_search(true);
        s.load_photo_texts(Vec::new());
        (s, conv, msg)
    }

    fn words(s: &State) -> Vec<&str> {
        s.photo_texts().map(|e| e.text.as_str()).collect()
    }

    #[test]
    fn a_photo_is_read_once_and_only_while_on() {
        let (mut s, conv, msg) = state();
        s.set_photo_search(false);
        assert!(!s.wants_photo_text(&conv, &msg, true));
        s.set_photo_search(true);
        s.add_photo_text(&conv, &msg, "hoá đơn", true);
        assert!(!s.wants_photo_text(&conv, &msg, true));
        assert_eq!(words(&s), ["hoá đơn"]);
        assert_eq!(s.take_photo_texts(None).map(|l| l.len()), Some(1));
        assert_eq!(s.take_photo_texts(None), None);
        s.set_photo_search(false);
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()), "erased on disk");
    }

    #[test]
    fn it_goes_with_the_message_the_chat_and_the_account() {
        for op in 0..4 {
            let (mut s, conv, msg) = state();
            s.add_photo_text(&conv, &msg, "x", true);
            match op {
                0 => s.log_history(HistoryOp::Delete {
                    conv: conv.clone(),
                    msg: msg.clone(),
                }),
                1 => s.log_history(HistoryOp::Recall {
                    conv: conv.clone(),
                    msg: msg.clone(),
                }),
                2 => s.log_history(HistoryOp::DropChat {
                    conv: conv.clone(),
                    up_to: Timestamp(2_000),
                }),
                _ => {
                    s.apply(ClientEvent::LoggedOut { reason: None });
                }
            }
            assert!(words(&s).is_empty(), "{op}");
        }
    }

    #[test]
    fn search_finds_a_photo_by_its_words() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "HOÁ ĐƠN tiền điện", true);
        let hits = crate::search::search(&s, "hoa don").messages;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].msg, msg);
        let found = &hits[0].snippet[hits[0].ranges[0].clone()];
        assert_eq!(found, "HOÁ ĐƠN");
        s.log_history(HistoryOp::Delete { conv, msg });
        assert!(crate::search::search(&s, "hoa don").messages.is_empty());
    }

    #[test]
    fn block_sharing_hides_and_drops_it() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "x", true);
        s.apply(ClientEvent::Sharing(
            crate::sharing::SharingEvent::Changed {
                conv: conv.clone(),
                blocked: true,
            },
        ));
        assert!(words(&s).is_empty() && !s.wants_photo_text(&conv, &msg, true));
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()));
    }

    #[test]
    fn off_asks_once_for_every_stored_list_to_go() {
        let mut s = State::new();
        assert!(!s.take_photo_erase(), "not before the setting is known");
        s.set_photo_search(false);
        assert!(s.take_photo_erase(), "off at start");
        s.set_photo_search(false);
        assert!(!s.take_photo_erase(), "told every frame, asked once");
        s.set_photo_search(true);
        s.set_photo_search(false);
        assert!(s.take_photo_erase());
        s.photo_erase_failed();
        s.set_photo_search(true);
        assert!(!s.take_photo_erase(), "on again: nothing is removed");
    }

    #[test]
    fn turned_off_before_the_list_is_read_it_is_erased() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "x", true);
        let stored = s.take_photo_texts(None).unwrap();
        let mut s = State::new();
        s.load_photo_texts(stored.clone());
        assert_eq!(
            s.take_photo_texts(None),
            None,
            "the setting is not known yet"
        );
        let mut s = State::new();
        s.set_photo_search(false);
        s.load_photo_texts(stored);
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()));
    }

    #[test]
    fn words_from_a_reduced_picture_are_read_again_from_the_full_one() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "hoa don", false);
        assert!(!s.wants_photo_text(&conv, &msg, false));
        assert!(s.wants_photo_text(&conv, &msg, true));
        s.add_photo_text(&conv, &msg, "hoá đơn", true);
        assert!(!s.wants_photo_text(&conv, &msg, true));
        assert_eq!(s.photo_texts().next().unwrap().text, "hoá đơn");
    }

    #[test]
    fn deleting_the_history_before_the_stored_list_is_read_still_counts() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "x", true);
        let stored = s.take_photo_texts(None).unwrap();
        let mut s = State::new();
        s.set_photo_search(true);
        s.forget_photo_texts();
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()), "written now");
        s.load_photo_texts(stored);
        assert!(words(&s).is_empty(), "read late");
        assert_eq!(s.take_photo_texts(None), None);
    }

    #[test]
    fn a_removal_noted_by_an_earlier_run_counts_when_the_list_is_read() {
        let (mut s, conv, msg) = state();
        s.add_photo_text(&conv, &msg, "x", true);
        let stored = s.take_photo_texts(None).unwrap();
        // The list is locked: the removal is stored beside it, and the app ends.
        let mut s = State::new();
        s.set_photo_search(true);
        s.log_history(HistoryOp::Delete { conv, msg });
        let noted = s.take_photo_gone().unwrap();
        assert_eq!(s.take_photo_gone(), None, "stored once");
        let mut s = State::new();
        s.set_photo_search(true);
        s.restore_photo_gone(noted);
        s.load_photo_texts(stored);
        assert!(words(&s).is_empty());
        assert_eq!(s.take_photo_gone(), None);
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()));
    }

    #[test]
    fn a_removal_before_the_stored_list_is_read_still_counts() {
        let (s, conv, msg) = state();
        let entry = PhotoText {
            conv: conv.clone(),
            msg: msg.clone(),
            sender: UserId::new("a"),
            ts: Timestamp(1_000),
            text: "x".into(),
            reduced: false,
        };
        drop(s);
        let mut s = State::new();
        s.set_photo_search(true);
        s.log_history(HistoryOp::Delete { conv, msg });
        assert_eq!(
            s.take_photo_texts(None),
            None,
            "not written before it is read"
        );
        s.load_photo_texts(vec![entry]);
        assert!(words(&s).is_empty());
        assert_eq!(s.take_photo_texts(None), Some(Vec::new()));
    }
}
