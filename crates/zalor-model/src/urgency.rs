//! Messages the sender marked "Important" or "Urgent" (PC `URGENCY_MODE`; the server sends it as
//! `specialMsgType`).

/// How the sender marked a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Urgency {
    Important,
    Urgent,
}

impl Urgency {
    /// `specialMsgType`: 1 important, 2 urgent; anything else (-1 normal, 3 mention) is no mark.
    pub fn from_wire(value: i64) -> Option<Self> {
        match value {
            1 => Some(Self::Important),
            2 => Some(Self::Urgent),
            _ => None,
        }
    }

    /// The tag in front of the one-line preview, in English.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Important => "[Important]",
            Self::Urgent => "[Urgent]",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MessageBody, RichText};

    #[test]
    fn a_marked_text_is_tagged_in_the_preview() {
        assert_eq!(Urgency::from_wire(-1), None);
        let mut r = RichText::plain("call me");
        r.urgency = Urgency::from_wire(2);
        assert_eq!(MessageBody::RichText(r).preview_text(), "[Urgent] call me");
    }
}
