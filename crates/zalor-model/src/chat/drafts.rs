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

use serde::{Deserialize, Serialize};

use crate::{Command, ConvId, Quote, RichText, State, Timestamp};

/// One conversation's saved draft.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDraft {
    /// The text with its styles and mentions (UTF-16 offsets, as on the wire).
    pub text: RichText,
    /// The message being replied to.
    pub quote: Option<Quote>,
    /// When the draft started; the chat list sorts by it like a message time.
    pub time: Timestamp,
}

zalo_redact::redacted_debug!(struct StoredDraft { time });

impl StoredDraft {
    /// Whether there is text to show in the chat list (a bare quote is kept but not listed, as
    /// the original's `draftText` is empty then).
    pub fn has_text(&self) -> bool {
        !self.text.text.trim().is_empty()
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
            .filter(|d| d.has_text())
            .map_or(Timestamp::default(), |d| d.time)
    }
}

impl State {
    /// `conv`'s saved draft.
    pub fn draft(&self, conv: &ConvId) -> Option<&StoredDraft> {
        self.drafts.map.get(conv)
    }

    /// The draft text the chat list shows for `conv`, if it has any.
    pub fn draft_preview(&self, conv: &ConvId) -> Option<&str> {
        self.draft(conv)
            .filter(|d| d.has_text())
            .map(|d| d.text.text.as_str())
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
        let new = draft
            .filter(|(text, quote)| !text.text.trim().is_empty() || quote.is_some())
            .map(|(mut text, quote)| {
                text.quote = None;
                let kept = self
                    .drafts
                    .map
                    .get(conv)
                    .filter(|d| d.has_text())
                    .map(|d| d.time);
                let has_text = !text.text.trim().is_empty();
                StoredDraft {
                    time: if has_text { kept.unwrap_or(now) } else { now },
                    text,
                    quote,
                }
            });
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
            self.resort();
        }
        Some(Command::SaveDraft {
            conv: conv.clone(),
            draft: new,
        })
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
        };
        let other = StoredDraft {
            text: RichText::plain("other"),
            quote: Some(quote()),
            time: Timestamp(2),
        };
        s.drafts_read(vec![(c.clone(), old), (conv("u:2"), other)]);
        assert!(s.drafts_loaded());
        assert_eq!(s.draft_preview(&c), Some("new"));
        assert_eq!(s.draft_preview(&conv("u:2")), Some("other"));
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
    fn stored_draft_round_trips_through_json() {
        let d = StoredDraft {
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
