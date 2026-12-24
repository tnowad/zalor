//! The filters of the search: by sender, by sent date and, for files, by type.
//!
//! Zalo PC filters its local search the same way: global search `_checkValidMsgWithFilter`
//! (sender equals `message.fromUid`; `sendDttm` within `timeFrom..timeTo`) and
//! `_checkValidFileWithFilter` (title ends with one of `fileExt[type]`), compact-app-pc
//! @13728000; in-chat search passes the same sender and date to its worker
//! (`search_in_conv`, @11785000). A date with only one end uses "now" or the oldest message
//! for the other (`onFilterDate` @13727267), which is what an open end means here.

use crate::compose::MentionKind;
use crate::domain::MessageBody;
use crate::ids::{ConvId, Timestamp, UserId};

/// Who sent it, when, and (for files) what type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub sender: Option<UserId>,
    /// Sent at or after this time.
    pub from: Option<Timestamp>,
    /// Sent at or before this time.
    pub to: Option<Timestamp>,
    pub file_type: Option<FileType>,
    /// Only messages that mention this person (or everyone).
    pub mention: Option<UserId>,
    /// Only messages of this conversation (picked under "Search in").
    pub conv: Option<ConvId>,
}

impl Filter {
    /// Whether any condition is set.
    pub fn is_active(&self) -> bool {
        self.sender.is_some()
            || self.from.is_some()
            || self.to.is_some()
            || self.file_type.is_some()
            || self.mention.is_some()
            || self.conv.is_some()
    }

    /// Whether `body` passes the mention filter.
    pub fn allows_mentions(&self, body: &MessageBody) -> bool {
        self.mention.as_ref().is_none_or(|who| {
            matches!(body, MessageBody::RichText(r) if r.mentions.iter().any(
                |m| m.kind == MentionKind::All || m.uid == who.as_str()
            ))
        })
    }

    /// Whether a message from `sender` sent at `ts` passes the sender and the date (the type
    /// applies to files only, see [`Filter::allows_file`]).
    pub fn allows(&self, sender: &UserId, ts: Timestamp) -> bool {
        self.sender.as_ref().is_none_or(|s| s == sender)
            && self.from.is_none_or(|f| ts >= f)
            && self.to.is_none_or(|t| ts <= t)
    }

    /// Whether a file called `name` passes the type.
    pub fn allows_file(&self, name: &str) -> bool {
        self.file_type.is_none_or(|t| t.matches(name))
    }
}

/// The file types of the original's type dropdown (`fileExt`, @1724016: doc `.doc .docx`,
/// pdf `.pdf`, pp `.ppt pptx`, excel `.xlsx .xls`; labels "PDF", "Word", `PowerPoint`,
/// "Excel" @13728000).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    Pdf,
    Word,
    PowerPoint,
    Excel,
}

impl FileType {
    /// In the dropdown's order.
    pub const ALL: [Self; 4] = [Self::Pdf, Self::Word, Self::PowerPoint, Self::Excel];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Word => "Word",
            Self::PowerPoint => "PowerPoint",
            Self::Excel => "Excel",
        }
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Pdf => &[".pdf"],
            Self::Word => &[".doc", ".docx"],
            Self::PowerPoint => &[".ppt", "pptx"],
            Self::Excel => &[".xlsx", ".xls"],
        }
    }

    /// Whether `name` ends with one of the type's extensions (case-insensitive; the
    /// original compares as written).
    pub fn matches(self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.extensions().iter().any(|e| name.ends_with(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> UserId {
        UserId::new(s)
    }

    #[test]
    fn sender_and_dates_combine_and_open_ends_are_unbounded() {
        let f = Filter {
            sender: Some(u("a")),
            from: Some(Timestamp(100)),
            ..Filter::default()
        };
        assert!(f.allows(&u("a"), Timestamp(100)));
        assert!(f.allows(&u("a"), Timestamp(9_999)));
        assert!(!f.allows(&u("a"), Timestamp(99)));
        assert!(!f.allows(&u("b"), Timestamp(500)));
        let only_to = Filter {
            to: Some(Timestamp(100)),
            ..Filter::default()
        };
        assert!(only_to.allows(&u("x"), Timestamp(0)));
        assert!(!only_to.allows(&u("x"), Timestamp(101)));
        assert!(!Filter::default().is_active());
        assert!(only_to.is_active());
    }

    #[test]
    fn file_types_match_their_extensions_only() {
        assert!(FileType::Pdf.matches("Report.PDF"));
        assert!(!FileType::Pdf.matches("report.pdf.zip"));
        assert!(FileType::Word.matches("a.docx") && FileType::Word.matches("a.doc"));
        assert!(FileType::PowerPoint.matches("deck.pptx") && FileType::PowerPoint.matches("d.ppt"));
        assert!(FileType::Excel.matches("t.xls") && FileType::Excel.matches("t.xlsx"));
        assert!(!FileType::Excel.matches("t.csv"));
        assert!(Filter::default().allows_file("anything"));
    }

    #[test]
    fn a_mention_filter_keeps_messages_naming_them_or_everyone() {
        use crate::compose::{Mention, RichText};
        let naming = |uid: &str, kind| {
            MessageBody::RichText(RichText {
                text: "@x".into(),
                mentions: vec![Mention {
                    uid: uid.into(),
                    pos: 0,
                    len: 2,
                    kind,
                }],
                ..RichText::default()
            })
        };
        let f = Filter {
            mention: Some(u("a")),
            ..Filter::default()
        };
        assert!(f.is_active());
        assert!(f.allows_mentions(&naming("a", MentionKind::User)));
        assert!(f.allows_mentions(&naming(Mention::ALL_UID, MentionKind::All)));
        assert!(!f.allows_mentions(&naming("b", MentionKind::User)));
        assert!(!f.allows_mentions(&MessageBody::Text("a".into())));
    }
}
