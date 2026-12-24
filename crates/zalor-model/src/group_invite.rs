//! Inviting people (docs/re/group-admin.md §8): why the server refused somebody, the report of
//! an invitation, adding one person to several groups and finding people by phone number.

use crate::domain::Profile;
use crate::ids::{ConvId, UserId};

/// Why somebody was not added to a group: the server's `GROUP_MEMBER_ERROR` codes, as the
/// official client names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteProblem {
    AlreadyMember,
    NotAllowed,
    BlockedByAdmin,
    /// The person does not want to be added to this group again.
    Ignored,
    /// The person is in too many groups.
    TooManyGroups,
    GroupFull,
    /// Waiting for an admin's approval.
    ApprovalSent,
    AlreadyRequested,
    /// The person got an invitation link to confirm.
    LinkSent,
    AlreadyInvited,
    /// The group is too big to add to: the person gets an invitation instead.
    InvitationOnly,
    Restricted,
    Stranger,
    NotInPhonebook,
    LinkOff,
    Other(i64),
}

impl InviteProblem {
    pub fn from_code(code: i64) -> Self {
        match code {
            178 => Self::AlreadyMember,
            166 => Self::NotAllowed,
            175 | 306 => Self::BlockedByAdmin,
            247 | 248 => Self::Ignored,
            173 | 177 => Self::TooManyGroups,
            172 | 183 => Self::GroupFull,
            240 => Self::ApprovalSent,
            252 => Self::AlreadyRequested,
            245 => Self::LinkSent,
            262 | 263 => Self::AlreadyInvited,
            264 => Self::InvitationOnly,
            257 | 259 => Self::Restricted,
            120 | 122 => Self::Stranger,
            244 => Self::NotInPhonebook,
            190 | 246 | 317 => Self::LinkOff,
            other => Self::Other(other),
        }
    }

    /// Whether sending the group's join link would still get the person in.
    pub fn link_helps(self) -> bool {
        matches!(
            self,
            Self::Ignored | Self::Stranger | Self::NotInPhonebook | Self::InvitationOnly
        )
    }
}

/// People refused for one reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub problem: InviteProblem,
    pub users: Vec<UserId>,
}

/// A group that did not take the person, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRefusal {
    pub conv: ConvId,
    pub problem: InviteProblem,
}

/// What [`InviteCommand::ToGroups`] and [`InviteCommand::FindPhones`] ask for.
#[derive(Clone, PartialEq, Eq)]
pub enum InviteCommand {
    /// Add `user` to each of `groups` (`group/invite/multi`).
    ToGroups { user: UserId, groups: Vec<ConvId> },
    /// Find the people behind `phones`.
    FindPhones { phones: Vec<String> },
}

zalo_redact::redacted_debug!(
    enum InviteCommand {
        ToGroups,
        FindPhones,
    }
);

#[derive(Clone, PartialEq, Eq)]
pub enum InviteEvent {
    PhonesFound {
        /// The numbers that were asked for.
        asked: Vec<String>,
        found: Vec<Profile>,
        /// Numbers with nobody behind them (or whose lookup failed).
        missing: Vec<String>,
    },
    AddedToGroups {
        user: UserId,
        added: Vec<ConvId>,
        refused: Vec<GroupRefusal>,
    },
    /// People a new group could not take.
    Refused {
        conv: ConvId,
        refused: Vec<Refusal>,
    },
    Failed {
        reason: String,
    },
}

zalo_redact::redacted_debug!(
    enum InviteEvent {
        PhonesFound,
        AddedToGroups,
        Refused,
        Failed,
    }
);

/// One line of the report: who or what, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportLine {
    Person(UserId, InviteProblem),
    Group(ConvId, InviteProblem),
}

/// What an invitation did not do, shown until dismissed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InviteReport {
    /// The group invited to (`None` for one person and several groups).
    pub conv: Option<ConvId>,
    /// How many invitations worked.
    pub added: usize,
    pub lines: Vec<ReportLine>,
}

impl InviteReport {
    pub fn of_people(conv: ConvId, added: usize, refused: &[Refusal]) -> Self {
        let lines = refused
            .iter()
            .flat_map(|r| {
                r.users
                    .iter()
                    .map(|u| ReportLine::Person(u.clone(), r.problem))
            })
            .collect();
        Self {
            conv: Some(conv),
            added,
            lines,
        }
    }
}

/// The answer of the last phone lookup.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PhoneLookup {
    pub asked: Vec<String>,
    pub found: Vec<UserId>,
    pub missing: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct PhoneLookup {}
);

/// The invitation part of [`crate::State`].
#[derive(Clone, Debug, Default)]
pub struct Invites {
    pub report: Option<InviteReport>,
    pub lookup: Option<PhoneLookup>,
}

/// The phone numbers in `text` (one, or a list split by commas, semicolons or lines). Empty
/// unless every part is a number, so a search by name is never taken for one.
pub fn parse_phones(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split([',', ';', '\n', '\r']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let digits = part.chars().filter(char::is_ascii_digit).count();
        let phone_like = part
            .chars()
            .all(|c| c.is_ascii_digit() || " +-.()".contains(c));
        if !phone_like || !(8..=15).contains(&digits) {
            return Vec::new();
        }
        if !out.iter().any(|p| p == part) {
            out.push(part.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_lists_are_told_from_names() {
        assert_eq!(parse_phones("0912 345 678"), ["0912 345 678"]);
        assert_eq!(
            parse_phones("+84912345678, 0987654321;0912345678\n"),
            ["+84912345678", "0987654321", "0912345678"]
        );
        assert!(parse_phones("An").is_empty());
        assert!(parse_phones("0912345678, An").is_empty());
        assert!(parse_phones("12345").is_empty());
        assert!(parse_phones("").is_empty());
    }

    #[test]
    fn codes_have_reasons() {
        assert_eq!(InviteProblem::from_code(178), InviteProblem::AlreadyMember);
        assert_eq!(InviteProblem::from_code(999), InviteProblem::Other(999));
        assert!(InviteProblem::from_code(120).link_helps());
        assert!(!InviteProblem::from_code(178).link_helps());
    }
}
