//! Managing quick messages (the official quick-message manager, `QM_MANAGER` / `QM_MODIFIER` /
//! `QM_DELETION`): the limits, the keyword clean-up, the checks before saving, and the outcome
//! of a save or delete for the dialogs.
//!
//! The limits are the bundle's `quick_message` config (compact-app-pc.js @8474122):
//! `max_keyword_length` 20, `max_msg_content_size` 2800, `max_creation_quantity` 50 (the server
//! may raise it with `limit_template_create`, which this client does not read),
//! `warning_remain_characters` 10, `max_selected_media_quantity` 1, `max_a_photo_size` 10 MB.
//! Pictures are not supported here: an item that has one keeps it when its text is edited.

use crate::text::fold_char;
use crate::{Command, State};

/// `max_keyword_length`.
pub const MAX_KEYWORD: usize = 20;
/// `max_msg_content_size`.
pub const MAX_CONTENT: usize = 2800;
/// `max_creation_quantity`.
pub const MAX_ITEMS: usize = 50;
/// `warning_remain_characters`: "N characters left" shows from here on.
pub const WARN_REMAINING: usize = 10;

/// Cleans a typed shortcut the way the manager's keyword field does on every change
/// (@17362275): trimmed, Vietnamese tone marks folded away, anything but letters and digits
/// dropped (`/[^\w]|_/g`), cut to [`MAX_KEYWORD`] characters. Case is kept.
pub fn clean_keyword(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter_map(|c| {
            if c.is_ascii() {
                Some(c)
            } else if ('\u{300}'..='\u{36f}').contains(&c) {
                None
            } else {
                let base = fold_char(c)?;
                // An uppercase accented letter keeps its case.
                Some(if c.is_uppercase() {
                    base.to_ascii_uppercase()
                } else {
                    base
                })
            }
        })
        .filter(char::is_ascii_alphanumeric)
        .take(MAX_KEYWORD)
        .collect()
}

/// Characters of the content still free (negative past the limit).
pub fn remaining(content: &str) -> isize {
    let used = isize::try_from(content.chars().count()).unwrap_or(isize::MAX);
    isize::try_from(MAX_CONTENT).unwrap_or(isize::MAX) - used
}

/// What was asked of the quick messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickOp {
    Create,
    Update,
    Delete,
}

/// Why a save or delete did not happen.
#[derive(Clone, PartialEq, Eq)]
pub enum QuickError {
    /// Nothing to save (the dialog keeps its button disabled, so this is a guard).
    Empty,
    /// The account has [`MAX_ITEMS`] already (`STR_QR_MAX_ITEM_CREATION`).
    LimitReached,
    /// Another message has the shortcut (`STR_QR_ERR_DUP_KW`).
    Duplicate,
    /// The server (or the network) refused; the text is the server's own message, if any.
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum QuickError {
        Empty,
        LimitReached,
        Duplicate,
        Failed,
    }
);

/// The result of the last save or delete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickOutcome {
    pub op: QuickOp,
    pub error: Option<QuickError>,
}

/// The manager's bookkeeping in [`State`].
#[derive(Clone, Debug, Default)]
pub struct QuickManage {
    /// A save or delete is on the wire.
    busy: bool,
    outcome: Option<QuickOutcome>,
    /// Counts outcomes, so a dialog can tell a new one from one it has handled.
    seq: u64,
}

impl State {
    /// Whether a quick-message change is waiting for the server.
    pub fn quick_busy(&self) -> bool {
        self.quick.busy
    }

    /// The last change's result with its sequence number (it grows with each outcome): a dialog
    /// acts on a number it has not seen.
    pub fn quick_outcome(&self) -> Option<(u64, &QuickOutcome)> {
        self.quick.outcome.as_ref().map(|o| (self.quick.seq, o))
    }

    /// The result of the last change, once ([`QuickOutcome`]).
    pub fn take_quick_outcome(&mut self) -> Option<QuickOutcome> {
        self.quick.outcome.take()
    }

    /// Saves a quick message: a new one (`id` is `None`) or an edit. The keyword is cleaned
    /// first; failing the manager's checks answers through [`Self::take_quick_outcome`] without
    /// a request.
    pub fn save_quick_message(
        &mut self,
        id: Option<u64>,
        keyword: &str,
        text: &str,
    ) -> Option<Command> {
        self.account()?;
        if self.quick.busy {
            return None;
        }
        let op = if id.is_some() {
            QuickOp::Update
        } else {
            QuickOp::Create
        };
        let keyword = clean_keyword(keyword);
        let list = self.composer().quick_messages().unwrap_or_default();
        let has_media = id.is_some_and(|id| list.iter().any(|m| m.id == id && m.media));
        let error = if keyword.is_empty()
            || (text.trim().is_empty() && !has_media)
            || remaining(text) < 0
        {
            Some(QuickError::Empty)
        } else if id.is_none() && list.len() >= MAX_ITEMS {
            Some(QuickError::LimitReached)
        } else if list
            .iter()
            .any(|m| Some(m.id) != id && m.keyword.eq_ignore_ascii_case(&keyword))
        {
            Some(QuickError::Duplicate)
        } else {
            None
        };
        if let Some(error) = error {
            self.quick.seq += 1;
            self.quick.outcome = Some(QuickOutcome {
                op,
                error: Some(error),
            });
            return None;
        }
        self.quick.busy = true;
        Some(Command::SaveQuickMessage {
            id,
            keyword,
            text: text.trim().to_owned(),
        })
    }

    /// Deletes quick message `id`.
    pub fn delete_quick_message(&mut self, id: u64) -> Option<Command> {
        self.account()?;
        if self.quick.busy {
            return None;
        }
        self.quick.busy = true;
        Some(Command::DeleteQuickMessage { id })
    }

    /// The server's answer to a save or delete.
    pub(crate) fn quick_changed(&mut self, op: QuickOp, error: Option<QuickError>) {
        self.quick.busy = false;
        self.quick.seq += 1;
        self.quick.outcome = Some(QuickOutcome { op, error });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientEvent, QuickMessage, Session};

    #[test]
    fn keywords_are_cleaned_like_the_manager_field() {
        assert_eq!(clean_keyword("  hello "), "hello");
        assert_eq!(
            clean_keyword("xin chào"),
            "xinchao",
            "no spaces, tones folded"
        );
        assert_eq!(clean_keyword("Đà_Nẵng!"), "DaNang");
        assert_eq!(clean_keyword("a-b/c"), "abc");
        assert_eq!(clean_keyword(&"x".repeat(30)).len(), MAX_KEYWORD);
        assert_eq!(clean_keyword("é"), "e", "decomposed marks go too");
        assert_eq!(clean_keyword("e\u{301}"), "e");
        assert_eq!(clean_keyword("  "), "");
    }

    #[test]
    fn content_counter() {
        assert_eq!(remaining(""), 2800);
        assert_eq!(remaining("ạ"), 2799);
        assert_eq!(remaining(&"a".repeat(2801)), -1);
    }

    fn signed_in() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(crate::Account {
            user_id: crate::UserId::new("1"),
            display_name: "Me".into(),
            avatar_url: None,
            phone: None,
        }));
        assert!(matches!(s.session(), Session::SignedIn(_)));
        s.apply(ClientEvent::QuickMessagesLoaded(vec![
            QuickMessage {
                id: 1,
                keyword: "chao".into(),
                text: "Xin chào".into(),
                media: false,
            },
            QuickMessage {
                id: 2,
                keyword: "pic".into(),
                text: String::new(),
                media: true,
            },
        ]));
        s
    }

    #[test]
    fn saving_checks_before_asking() {
        let mut s = signed_in();
        // Empty keyword or content.
        assert!(s.save_quick_message(None, "!!", "x").is_none());
        assert_eq!(
            s.take_quick_outcome().unwrap().error,
            Some(QuickError::Empty)
        );
        assert!(s.save_quick_message(None, "ok", "  ").is_none());
        assert_eq!(
            s.take_quick_outcome().unwrap().error,
            Some(QuickError::Empty)
        );
        // A duplicate shortcut (any case); editing the same item with it is fine.
        assert!(s.save_quick_message(None, "CHAO", "x").is_none());
        assert_eq!(
            s.take_quick_outcome().unwrap().error,
            Some(QuickError::Duplicate)
        );
        let cmd = s.save_quick_message(Some(1), "chao", " Xin chào bạn ");
        assert_eq!(
            cmd,
            Some(Command::SaveQuickMessage {
                id: Some(1),
                keyword: "chao".into(),
                text: "Xin chào bạn".into()
            })
        );
        assert!(s.quick_busy());
        // One change at a time.
        assert!(s.delete_quick_message(2).is_none());
        s.apply(ClientEvent::QuickMessageChanged {
            op: QuickOp::Update,
            error: None,
        });
        assert!(!s.quick_busy());
        assert_eq!(
            s.take_quick_outcome(),
            Some(QuickOutcome {
                op: QuickOp::Update,
                error: None
            })
        );
    }

    #[test]
    fn an_item_with_a_picture_may_have_no_text_and_the_limit_holds() {
        let mut s = signed_in();
        assert!(s.save_quick_message(Some(2), "pic", "").is_some());
        s.apply(ClientEvent::QuickMessageChanged {
            op: QuickOp::Update,
            error: Some(QuickError::Failed("no".into())),
        });
        assert_eq!(
            s.take_quick_outcome().unwrap().error,
            Some(QuickError::Failed("no".into()))
        );
        let many: Vec<QuickMessage> = (0..50)
            .map(|i| QuickMessage {
                id: i + 10,
                keyword: format!("k{i}"),
                text: "t".into(),
                media: false,
            })
            .collect();
        s.apply(ClientEvent::QuickMessagesLoaded(many));
        assert!(s.save_quick_message(None, "new", "t").is_none());
        assert_eq!(
            s.take_quick_outcome().unwrap().error,
            Some(QuickError::LimitReached)
        );
        assert_eq!(
            s.delete_quick_message(10),
            Some(Command::DeleteQuickMessage { id: 10 })
        );
    }
}
