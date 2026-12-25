//! Unsent composer text ("drafts"), one per conversation.
//!
//! The original keeps a draft only on this computer: `PreviewDataManager.onChangeDraft(conv,
//! {draftText, draftTime, draftIcon})` (compact-app-pc.js @7137884, called when the open
//! conversation changes or the input empties) and nothing on the server, so the whole feature is
//! local here too. The chat list shows `STR_DRAFT` ("Draft" / "Chưa gửi", the `warning` colour)
//! in place of the time with the draft text as the preview (@13327152, @13327400), and sorts the
//! row by `max(messageTime, draftTime)` (@9647229, @9647981). The draft's time is set when the
//! text first appears and kept while it lasts (`h = c ? h || now : null`, @7137860).
//!
//! Beyond the original (which loses drafts at quit), the drafts are persisted per account by the
//! app ([`crate::Command::SaveDraft`], [`crate::ClientEvent::DraftsLoaded`]), with the reply
//! quote and the mentions, and they are part of the backup.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Command, ConvId, Quote, RichText, State, Timestamp};

/// A picture pasted into a draft and not sent yet. The pixels are not part of the draft's JSON:
/// whoever stores drafts keeps them in a file of their own, named by `hash`.
#[derive(Clone, Serialize, Deserialize)]
pub struct DraftImage {
    pub width: u32,
    pub height: u32,
    /// Names the pixels.
    pub hash: String,
    /// Straight (not premultiplied) RGBA, `width * height * 4` bytes.
    #[serde(skip)]
    pub rgba: Arc<[u8]>,
}

impl DraftImage {
    pub fn new(width: u32, height: u32, rgba: Arc<[u8]>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (width, height, &rgba).hash(&mut h);
        Self {
            width,
            height,
            hash: format!("{:016x}", h.finish()),
            rgba,
        }
    }
}

impl PartialEq for DraftImage {
    fn eq(&self, other: &Self) -> bool {
        (self.width, self.height, &self.hash) == (other.width, other.height, &other.hash)
    }
}

impl Eq for DraftImage {}

zalo_redact::redacted_debug!(struct DraftImage { width, height });

/// One conversation's saved draft.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDraft {
    /// The text with its styles and mentions (UTF-16 offsets, as on the wire).
    pub text: RichText,
    /// The message being replied to.
    pub quote: Option<Quote>,
    /// When the draft started; the chat list sorts by it like a message time.
    pub time: Timestamp,
    /// Pasted pictures, in the order they will be sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<DraftImage>,
    /// A draft that could not be opened while this one was written: kept beside it until the
    /// user takes it over or discards it ([`State::drop_older_draft`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older: Option<Box<StoredDraft>>,
}

zalo_redact::redacted_debug!(struct StoredDraft { time });

impl StoredDraft {
    /// Whether there is text to show in the chat list (a bare quote is kept but not listed, as
    /// the original's `draftText` is empty then).
    pub fn has_text(&self) -> bool {
        !self.text.text.trim().is_empty()
    }

    /// Whether the chat list says there is a draft: text or pictures.
    pub fn is_listed(&self) -> bool {
        self.has_text() || !self.images.is_empty() || self.older.is_some()
    }

    /// Whether there is nothing of its own to send: no text, reply or picture.
    pub fn is_blank(&self) -> bool {
        self.text.text.trim().is_empty() && self.quote.is_none() && self.images.is_empty()
    }

    /// An empty draft that only holds `older`.
    pub fn holding(older: Box<Self>) -> Self {
        Self {
            text: RichText::default(),
            quote: None,
            time: older.time,
            images: Vec::new(),
            older: Some(older),
        }
    }

    /// Puts `old` under this draft, losing neither: a second older one is joined to the first.
    pub fn put_under(&mut self, mut old: Self) {
        if let Some(older) = old.older.take() {
            self.put_under(*older);
        }
        if old.is_blank()
            || (old.text == self.text && old.quote == self.quote && old.images == self.images)
        {
            return;
        }
        let Some(kept) = &mut self.older else {
            self.older = Some(Box::new(old));
            return;
        };
        if kept.text != old.text && !old.text.text.trim().is_empty() {
            // The second text's formatting is dropped: its offsets are of its own text.
            let joined = format!("{}\n{}", kept.text.text, old.text.text);
            joined.trim().clone_into(&mut kept.text.text);
        }
        kept.quote = kept.quote.take().or(old.quote);
        for image in old.images {
            if !kept.images.contains(&image) {
                kept.images.push(image);
            }
        }
    }

    /// The pictures of this draft and of the older one.
    pub fn all_images(&self) -> impl Iterator<Item = &DraftImage> {
        self.images
            .iter()
            .chain(self.older.iter().flat_map(|o| &o.images))
    }
}

/// The drafts of the signed-in account.
#[derive(Clone, Debug, Default)]
pub struct Drafts {
    map: HashMap<ConvId, StoredDraft>,
    /// The stored drafts have been read ([`crate::ClientEvent::DraftsLoaded`]).
    loaded: bool,
}

impl Drafts {
    /// The time that orders `conv` in the chat list: its draft's, if it has listed text.
    pub(crate) fn sort_time(&self, conv: &ConvId) -> Timestamp {
        self.map
            .get(conv)
            .filter(|d| d.is_listed())
            .map_or(Timestamp::default(), |d| d.time)
    }
}

impl State {
    /// `conv`'s saved draft.
    pub fn draft(&self, conv: &ConvId) -> Option<&StoredDraft> {
        self.drafts.map.get(conv)
    }

    /// The draft text the chat list shows for `conv`, if it is listed: empty for a draft of
    /// pictures alone.
    pub fn draft_preview(&self, conv: &ConvId) -> Option<&str> {
        self.draft(conv)
            .filter(|d| d.is_listed())
            .map(|d| match &d.older {
                Some(older) if d.is_blank() => older.text.text.trim(),
                _ => d.text.text.trim(),
            })
    }

    /// Whether the stored drafts have arrived (the composer waits for them before it fills a
    /// conversation's input).
    pub fn drafts_loaded(&self) -> bool {
        self.drafts.loaded
    }

    /// Records the composer's draft for `conv` (`None`, or blank text with no reply, deletes it)
    /// and returns the command that persists it, or nothing when it did not change.
    pub fn save_draft(
        &mut self,
        conv: &ConvId,
        draft: Option<(RichText, Option<Quote>)>,
        now: Timestamp,
    ) -> Option<Command> {
        self.save_draft_with(conv, draft, Vec::new(), now)
    }

    /// [`State::save_draft`] with the pictures pasted into the input.
    pub fn save_draft_with(
        &mut self,
        conv: &ConvId,
        draft: Option<(RichText, Option<Quote>)>,
        images: Vec<DraftImage>,
        now: Timestamp,
    ) -> Option<Command> {
        let new = draft
            .filter(|(text, quote)| {
                !text.text.trim().is_empty() || quote.is_some() || !images.is_empty()
            })
            .map(|(mut text, quote)| {
                text.quote = None;
                let kept = self
                    .drafts
                    .map
                    .get(conv)
                    .filter(|d| d.is_listed())
                    .map(|d| d.time);
                let listed = !text.text.trim().is_empty() || !images.is_empty();
                StoredDraft {
                    time: if listed { kept.unwrap_or(now) } else { now },
                    text,
                    quote,
                    images,
                    older: None,
                }
            });
        // The older draft stays until it is taken over or discarded.
        let older = self.drafts.map.get(conv).and_then(|d| d.older.clone());
        let new = match (new, older) {
            (Some(mut new), older) => {
                new.older = older;
                Some(new)
            }
            (None, older) => older.map(StoredDraft::holding),
        };
        if self.drafts.map.get(conv) == new.as_ref() {
            return None;
        }
        let listed_before = self.draft_preview(conv).is_some();
        match &new {
            Some(d) => {
                self.drafts.map.insert(conv.clone(), d.clone());
            }
            None => {
                self.drafts.map.remove(conv);
            }
        }
        if listed_before || self.draft_preview(conv).is_some() {
            self.reposition(conv);
        }
        Some(Command::SaveDraft {
            conv: conv.clone(),
            draft: new,
        })
    }

    /// Drafts that could not be opened when the others were read: each is offered beside what
    /// was written meanwhile ([`crate::ClientEvent::DraftsRecovered`]).
    pub(crate) fn drafts_recovered(&mut self, list: Vec<(ConvId, StoredDraft)>) {
        for (conv, old) in list {
            recover(&mut self.drafts.map, conv, old);
        }
        self.resort();
    }

    /// Forgets `conv`'s older draft, taken over or not wanted.
    pub fn drop_older_draft(&mut self, conv: &ConvId) -> Option<Command> {
        let draft = self.drafts.map.get_mut(conv)?;
        draft.older.take()?;
        if draft.is_blank() {
            self.drafts.map.remove(conv);
        }
        self.resort();
        Some(Command::DropOlderDraft { conv: conv.clone() })
    }

    /// The drafts read from disk. A draft written in this run is kept over the stored one.
    pub(crate) fn drafts_read(&mut self, list: Vec<(ConvId, StoredDraft)>) {
        for (conv, draft) in list {
            self.drafts.map.entry(conv).or_insert(draft);
        }
        self.drafts.loaded = true;
        self.resort();
    }
}

/// Puts `old`, a draft opened late, beside what `map` has for `key`.
pub fn recover<K: std::hash::Hash + Eq, S: std::hash::BuildHasher>(
    map: &mut HashMap<K, StoredDraft, S>,
    key: K,
    old: StoredDraft,
) {
    if old.is_blank() && old.older.is_none() {
        return;
    }
    map.entry(key)
        .or_insert_with(|| {
            let mut empty = StoredDraft::holding(Box::new(old.clone()));
            empty.older = None;
            empty
        })
        .put_under(old);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MsgId, UserId};

    fn conv(s: &str) -> ConvId {
        ConvId::new(s)
    }

    fn quote() -> Quote {
        Quote {
            msg: MsgId::new("9"),
            cli_msg_id: 1,
            owner: UserId::new("7"),
            ts: Timestamp(5),
            msg_type: 1,
            text: "hi".into(),
            preview: "hi".into(),
            partial: None,
        }
    }

    #[test]
    fn a_draft_keeps_its_start_time_and_blank_text_deletes_it() {
        let mut s = State::new();
        let c = conv("u:1");
        let cmd = s.save_draft(&c, Some((RichText::plain("xin"), None)), Timestamp(100));
        assert!(matches!(
            cmd,
            Some(Command::SaveDraft { draft: Some(_), .. })
        ));
        assert_eq!(s.draft_preview(&c), Some("xin"));
        assert_eq!(s.draft(&c).unwrap().time, Timestamp(100));
        // More typing: same start time.
        s.save_draft(
            &c,
            Some((RichText::plain("xin chào"), None)),
            Timestamp(900),
        );
        assert_eq!(s.draft(&c).unwrap().time, Timestamp(100));
        // The same again: nothing to persist.
        assert!(
            s.save_draft(
                &c,
                Some((RichText::plain("xin chào"), None)),
                Timestamp(950)
            )
            .is_none()
        );
        // Blank text clears it (sending does the same).
        let cmd = s.save_draft(&c, Some((RichText::plain("  \n"), None)), Timestamp(1000));
        assert!(matches!(cmd, Some(Command::SaveDraft { draft: None, .. })));
        assert!(s.draft(&c).is_none() && s.draft_preview(&c).is_none());
        assert!(s.save_draft(&c, None, Timestamp(1100)).is_none());
    }

    #[test]
    fn a_reply_alone_is_kept_but_not_listed() {
        let mut s = State::new();
        let c = conv("g:5");
        s.save_draft(
            &c,
            Some((RichText::plain(""), Some(quote()))),
            Timestamp(10),
        );
        assert!(s.draft(&c).is_some());
        assert_eq!(s.draft_preview(&c), None);
        assert_eq!(s.drafts.sort_time(&c), Timestamp::default());
        s.save_draft(
            &c,
            Some((RichText::plain("ok"), Some(quote()))),
            Timestamp(20),
        );
        assert_eq!(s.draft_preview(&c), Some("ok"));
        assert_eq!(s.drafts.sort_time(&c), Timestamp(20));
    }

    #[test]
    fn stored_drafts_do_not_override_a_newer_one_and_mark_loaded() {
        let mut s = State::new();
        assert!(!s.drafts_loaded());
        let c = conv("u:1");
        s.save_draft(&c, Some((RichText::plain("new"), None)), Timestamp(5));
        let old = StoredDraft {
            text: RichText::plain("old"),
            quote: None,
            time: Timestamp(1),
            images: Vec::new(),
            older: None,
        };
        let other = StoredDraft {
            text: RichText::plain("other"),
            quote: Some(quote()),
            time: Timestamp(2),
            images: Vec::new(),
            older: None,
        };
        s.drafts_read(vec![(c.clone(), old), (conv("u:2"), other)]);
        assert!(s.drafts_loaded());
        assert_eq!(s.draft_preview(&c), Some("new"));
        assert_eq!(s.draft_preview(&conv("u:2")), Some("other"));
    }

    #[test]
    fn a_draft_opened_late_is_offered_and_outlives_typing_and_erasing() {
        let mut s = State::new();
        let c = conv("u:1");
        s.save_draft(&c, Some((RichText::plain("new"), None)), Timestamp(5));
        let old = StoredDraft {
            text: RichText::plain("old"),
            quote: None,
            time: Timestamp(1),
            images: Vec::new(),
            older: None,
        };
        s.drafts_recovered(vec![(c.clone(), old.clone()), (conv("u:2"), old)]);
        let held = |s: &State, c: &ConvId| {
            let older = s.draft(c).unwrap().older.as_ref().unwrap();
            older.text.text.clone()
        };
        assert_eq!(s.draft_preview(&c), Some("new"));
        assert_eq!(held(&s, &c), "old");
        assert_eq!(s.draft_preview(&conv("u:2")), Some("old"));
        s.save_draft(&c, None, Timestamp(6));
        assert_eq!(held(&s, &c), "old");
        s.save_draft(&c, Some((RichText::plain("again"), None)), Timestamp(7));
        assert_eq!(held(&s, &c), "old");
        assert!(s.drop_older_draft(&c).is_some());
        assert!(s.draft(&c).unwrap().older.is_none());
        assert!(s.drop_older_draft(&conv("u:2")).is_some());
        assert!(s.draft(&conv("u:2")).is_none());
    }

    #[test]
    fn a_draft_lifts_its_conversation_in_the_list_like_a_message() {
        use crate::{ClientEvent, Conversation, ConversationKind};
        let mut s = State::new();
        let mut older = Conversation::new(
            conv("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "A",
        );
        older.last_activity = Timestamp(100);
        let mut newer = Conversation::new(
            conv("u:2"),
            ConversationKind::Direct {
                peer: UserId::new("2"),
            },
            "B",
        );
        newer.last_activity = Timestamp(200);
        s.apply(ClientEvent::ConversationsLoaded(vec![older, newer]));
        let ids = |s: &State| {
            s.conversations()
                .map(|c| c.id.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&s), ["u:2", "u:1"]);
        s.save_draft(
            &conv("u:1"),
            Some((RichText::plain("x"), None)),
            Timestamp(300),
        );
        assert_eq!(ids(&s), ["u:1", "u:2"], "sorted by max(message, draft)");
        s.save_draft(&conv("u:1"), None, Timestamp(400));
        assert_eq!(ids(&s), ["u:2", "u:1"]);
    }

    #[test]
    fn a_draft_of_pictures_alone_is_kept_and_listed() {
        let mut s = State::new();
        let c = conv("u:1");
        let image = DraftImage::new(1, 1, vec![1, 2, 3, 255].into());
        let empty = Some((RichText::plain(""), None));
        let cmd = s.save_draft_with(&c, empty.clone(), vec![image.clone()], Timestamp(7));
        assert!(cmd.is_some());
        assert_eq!(s.draft_preview(&c), Some(""));
        assert_eq!(s.drafts.sort_time(&c), Timestamp(7));
        assert!(
            s.save_draft_with(&c, empty.clone(), vec![image], Timestamp(8))
                .is_none()
        );
        assert!(s.save_draft(&c, empty, Timestamp(9)).is_some());
        assert_eq!(s.draft_preview(&c), None);
    }

    #[test]
    fn stored_draft_round_trips_through_json() {
        let d = StoredDraft {
            older: None,
            text: RichText {
                quick_replies: Vec::new(),
                text: "Chào @An".into(),
                styles: vec![crate::TextStyle {
                    start: 0,
                    len: 4,
                    kind: crate::StyleKind::Bold,
                }],
                mentions: vec![crate::Mention {
                    uid: "42".into(),
                    pos: 5,
                    len: 3,
                    kind: crate::MentionKind::User,
                }],
                quote: None,
                urgency: None,
            },
            quote: Some(quote()),
            time: Timestamp(77),
            images: Vec::new(),
        };
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<StoredDraft>(&json).unwrap(), d);
    }

    /// Chats have the same ids under another account, which must not see the drafts typed here.
    #[test]
    fn another_account_starts_without_the_drafts() {
        let account = |id: &str| {
            crate::ClientEvent::LoggedIn(crate::Account {
                user_id: UserId::new(id),
                display_name: id.into(),
                phone: None,
                avatar_url: None,
            })
        };
        let mut s = State::new();
        s.apply(account("a"));
        s.save_draft(
            &conv("u:1"),
            Some((RichText::plain("riêng"), None)),
            Timestamp(1),
        );
        s.apply(account("b"));
        assert_eq!(s.draft(&conv("u:1")), None);
    }
}
