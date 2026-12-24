//! People, requests and lookups, and the events and commands about them.

use crate::ids::{ConvId, Timestamp, UserId};

/// A calendar date (proleptic Gregorian).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    pub const fn new(year: i32, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    /// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
    pub(super) fn ordinal(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// The date `secs` seconds after the epoch falls on (UTC).
    pub fn from_unix_secs(secs: i64) -> Self {
        let z = secs.div_euclid(86_400) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Self {
            year: i32::try_from(year).unwrap_or(0),
            month: u8::try_from(month).unwrap_or(1),
            day: u8::try_from(day).unwrap_or(1),
        }
    }
}

pub(super) fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(super) fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A birthday: day and month, and the year when the friend shares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Birthday {
    pub day: u8,
    pub month: u8,
    pub year: Option<u16>,
}

impl Birthday {
    /// Parses the profile's `sdob` (`dd/mm/yyyy`; a missing or zero year means hidden), or else
    /// the `dob` in seconds since the epoch (0 = unset).
    pub fn parse(sdob: &str, dob_secs: i64) -> Option<Self> {
        let sdob = sdob.trim();
        if !sdob.is_empty() {
            let mut parts = sdob.split(['/', '-', '.']);
            let day: u8 = parts.next()?.trim().parse().ok()?;
            let month: u8 = parts.next()?.trim().parse().ok()?;
            let year = parts
                .next()
                .and_then(|y| y.trim().parse::<u16>().ok())
                .filter(|y| *y > 0);
            return Self::valid(day, month, year);
        }
        if dob_secs > 0 {
            let d = Date::from_unix_secs(dob_secs);
            return Self::valid(d.day, d.month, u16::try_from(d.year).ok());
        }
        None
    }

    pub(super) fn valid(day: u8, month: u8, year: Option<u16>) -> Option<Self> {
        let ok = (1..=12).contains(&month) && (1..=days_in_month(2000, month)).contains(&day);
        ok.then_some(Self { day, month, year })
    }

    /// Whole days from `today` to the next time this birthday falls (0 = today). A 29 February
    /// birthday is kept on 28 February in years without one.
    pub fn days_until(&self, today: Date) -> u32 {
        let on = |year: i32| {
            let day = self.day.min(days_in_month(year, self.month));
            Date::new(year, self.month, day).ordinal()
        };
        let now = today.ordinal();
        let this = on(today.year);
        let target = if this >= now {
            this
        } else {
            on(today.year + 1)
        };
        u32::try_from(target - now).unwrap_or(0)
    }

    /// Days since the last occurrence before `today`: 1 = yesterday (today counts as a year ago).
    pub fn days_since(&self, today: Date) -> u32 {
        let on = |year: i32| {
            let day = self.day.min(days_in_month(year, self.month));
            Date::new(year, self.month, day).ordinal()
        };
        let now = today.ordinal();
        let this = on(today.year);
        let last = if this < now { this } else { on(today.year - 1) };
        u32::try_from(now - last).unwrap_or(0)
    }

    /// The age they turn at the next occurrence, when the year is known.
    pub fn turning(&self, today: Date) -> Option<u32> {
        let year = i32::from(self.year?);
        let day = self.day.min(days_in_month(today.year, self.month));
        let passed = Date::new(today.year, self.month, day) < today;
        let next = today.year + i32::from(passed);
        u32::try_from(next - year).ok().filter(|a| *a > 0)
    }

    /// `dd/mm` or `dd/mm/yyyy`.
    pub fn text(&self) -> String {
        match self.year {
            Some(y) => format!("{:02}/{:02}/{y}", self.day, self.month),
            None => format!("{:02}/{:02}", self.day, self.month),
        }
    }
}

/// Where a friend request came from (the PC's `FRIEND_REQUEST_SRC_*`, sent as `reqsrc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RequestSource {
    Phone,
    Username,
    Group,
    NameCard,
    Chat,
    Suggestion,
    Qr,
}

impl RequestSource {
    /// The `reqsrc` zalor sends.
    pub fn code(self) -> i64 {
        match self {
            Self::Phone => 85,
            Self::Username => 86,
            Self::Group => 31,
            Self::NameCard => 32,
            Self::Chat => 30,
            Self::Suggestion => 90,
            Self::Qr => 47,
        }
    }

    /// The source behind any of the PC's codes; `None` for those the list shows no line for.
    pub fn from_code(code: i64) -> Option<Self> {
        Some(match code {
            40 | 41 | 85 | 91 | 93 | 94 => Self::Phone,
            86 | 92 => Self::Username,
            21 | 31 => Self::Group,
            32 => Self::NameCard,
            30 => Self::Chat,
            90 | 96 => Self::Suggestion,
            47 => Self::Qr,
            _ => return None,
        })
    }
}

/// A friend request, received or sent.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendRequest {
    pub user: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
    /// The greeting.
    pub message: String,
    /// When it was made, if the server said.
    pub at: Option<Timestamp>,
    #[serde(default)]
    pub source: Option<RequestSource>,
}

zalo_redact::redacted_debug!(struct FriendRequest { user, at });

/// A "people you may know" suggestion.
#[derive(Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub user: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
    /// The server's `recommSrc` and `recommType`, sent back when it is dismissed.
    pub src: i64,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct Suggestion { user, src, kind });

/// A person on the block list.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockedUser {
    pub user: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct BlockedUser { user });

/// A group invitation received (the invitation box).
#[derive(Clone, PartialEq, Eq)]
pub struct GroupInvitation {
    /// The bare group id.
    pub group: String,
    pub name: String,
    pub avatar_url: Option<String>,
    /// Who invited the account.
    pub inviter: String,
    pub members: u32,
    /// When the invitation lapses, if the server said.
    pub expires: Option<Timestamp>,
}

zalo_redact::redacted_debug!(struct GroupInvitation { members, expires });

/// How the account relates to a person it looked up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Relation {
    #[default]
    Stranger,
    Friend,
    /// The account sent a request that is still open.
    RequestSent,
    /// They sent one to the account.
    RequestReceived,
}

/// The card of a phone-number lookup, or the head of a profile dialog.
#[derive(Clone, PartialEq, Eq)]
pub struct PersonCard {
    pub user: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
    pub phone: Option<String>,
    pub birthday: Option<Birthday>,
    pub gender: Option<Gender>,
    pub status: String,
}

zalo_redact::redacted_debug!(struct PersonCard { user });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    Male,
    Female,
}

/// Where a phone lookup stands.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Lookup {
    #[default]
    Idle,
    Searching {
        phone: String,
    },
    Found(PersonCard),
    NotFound {
        phone: String,
    },
    Failed {
        phone: String,
        reason: String,
    },
}

zalo_redact::redacted_debug!(
    enum Lookup {
        Idle,
        Searching,
        NotFound,
        Failed,
    },
    nested { Found }
);

/// What an Official Account says about itself (the profile's `oaInfo`); empty when unsaid.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OfficialInfo {
    pub description: String,
    pub category: String,
    pub website: String,
    pub hotline: String,
    pub address: String,
    pub open_time: String,
}

zalo_redact::redacted_debug!(
    struct OfficialInfo {}
);

/// What is known about a person beyond the profile: for the profile dialog.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub card: Option<PersonCard>,
    /// Groups the account and the person share.
    pub mutual_groups: Vec<ConvId>,
    /// `Stranger` until the server says otherwise.
    pub relation: Relation,
    pub loaded: bool,
    /// `Some` for an Official Account.
    pub official: Option<OfficialInfo>,
    /// The profile cover; `None` for Zalo's default one.
    pub cover_url: Option<String>,
    /// The picture at full size.
    pub full_avatar: Option<String>,
    /// Empty when the person has none.
    pub username: String,
}

zalo_redact::redacted_debug!(struct Details { loaded });

/// What came of a request action ([`ContactsEvent::RequestResolved`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// A request received was accepted: they are friends now.
    Accepted,
    /// A request received was declined.
    Declined,
    /// A request sent was taken back.
    Undone,
    /// A request was sent.
    Sent,
}

/// Something about contacts the client reports.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // one event at a time, never stored in bulk
pub enum ContactsEvent {
    /// Both request lists (the whole lists).
    RequestsLoaded {
        received: Vec<FriendRequest>,
        sent: Vec<FriendRequest>,
    },
    /// A request arrived in realtime. Shown as a notice.
    RequestReceived(FriendRequest),
    /// An action on the request with `user` went through (here or on another device).
    RequestResolved {
        user: UserId,
        resolution: Resolution,
        /// For [`Resolution::Sent`]: the request to list under "sent".
        request: Option<FriendRequest>,
    },
    /// They accepted our request, or removed us: the friend list changed. The client reloads
    /// the profiles; the model drops the open sent request.
    FriendshipChanged {
        user: UserId,
        friends: bool,
    },
    /// The server refused a friend request (sending or accepting) with `error_code` `code`
    /// (the PC's `STR_FRIEND_REQUEST_FAIL_*`). 222 and 225 mean the two are friends already.
    RequestFailed {
        user: UserId,
        code: i64,
    },
    /// The friends that are business accounts (the whole set, with every friend list).
    BusinessFriends(Vec<UserId>),
    /// The friends online now (the whole set).
    OnlineFriends(Vec<UserId>),
    /// The picture of the account's own QR code.
    MyQr(String),
    /// Whether the Official Account `user` is blocked.
    OaBlockChanged {
        user: UserId,
        blocked: bool,
    },
    /// The groups the account owns (the whole set, with the chat list).
    OwnedGroups(Vec<ConvId>),
    /// The "people you may know" suggestions (the whole list).
    SuggestionsLoaded(Vec<Suggestion>),
    /// A suggestion was dismissed; it leaves the list.
    SuggestionDismissed {
        user: UserId,
    },
    /// An action on `user` failed: its busy mark goes away and `reason` is shown.
    ActionFailed {
        user: UserId,
        reason: String,
    },
    /// The whole block list.
    BlockedLoaded(Vec<BlockedUser>),
    /// The block list could not be read.
    BlockedFailed,
    /// `user` was blocked or unblocked (here or elsewhere). `user` stays in the list with its
    /// name when known.
    BlockChanged {
        user: UserId,
        blocked: bool,
        who: Option<BlockedUser>,
    },
    /// `user` may (`false`) or may not (`true`) see the account's diary.
    FeedBlockChanged {
        user: UserId,
        blocked: bool,
    },
    /// The friend list (the whole set), each with the phone number Zalo shares, or empty.
    FriendsLoaded(Vec<(UserId, String)>),
    /// Birthdays of friends (the whole set).
    BirthdaysLoaded(Vec<(UserId, Birthday)>),
    /// The answer to a phone lookup; `None` for a number nobody uses.
    LookupDone {
        phone: String,
        card: Option<PersonCard>,
        relation: Relation,
    },
    LookupFailed {
        phone: String,
        reason: String,
    },
    /// What the profile dialog of `user` shows.
    DetailsLoaded {
        user: UserId,
        details: Details,
    },
    /// The people whose request received the account has not looked at yet (after the lists
    /// load): the badge of "Friend requests".
    UnseenRequests(Vec<UserId>),
    /// The group invitations received (the whole list).
    InvitesLoaded(Vec<GroupInvitation>),
    /// An invitation was accepted or declined (here or elsewhere); it leaves the list.
    InviteResolved {
        group: String,
        accepted: bool,
    },
    /// An action on the invitation of `group` failed.
    InviteFailed {
        group: String,
        reason: String,
    },
}

/// Something about contacts the UI asks the client to do.
#[derive(Clone, PartialEq, Eq)]
pub enum ContactsCommand {
    /// Load both request lists, the block list and the friends' birthdays.
    Load,
    LoadBlocked,
    /// Look up `phone` as typed (the client normalises it).
    FindByPhone {
        phone: String,
    },
    /// Ask for the picture of the account's own QR code.
    LoadMyQr,
    /// Block or unblock an Official Account's messages and notifications.
    SetOaBlocked {
        user: UserId,
        blocked: bool,
    },
    /// Look a person up by their Zalo username.
    FindByUsername {
        username: String,
    },
    /// "Not interested" in a suggestion.
    DismissSuggestion {
        user: UserId,
        src: i64,
        kind: i64,
    },
    SendRequest {
        user: UserId,
        message: String,
        source: RequestSource,
        /// Do not let them see the account's activities.
        hide_activities: bool,
    },
    Accept {
        user: UserId,
        /// Do not let them see the account's activities.
        hide_activities: bool,
    },
    Decline {
        user: UserId,
    },
    /// Take back a request the account sent.
    Undo {
        user: UserId,
    },
    /// Block messages and calls.
    Block {
        user: UserId,
    },
    Unblock {
        user: UserId,
    },
    /// Do not let `user` see the account's diary (`true`), or let them again.
    SetFeedBlocked {
        user: UserId,
        blocked: bool,
    },
    /// Load what the profile dialog of `user` shows.
    LoadDetails {
        user: UserId,
    },
    /// Remove a friend.
    Unfriend {
        user: UserId,
    },
    /// The requests of these people were looked at: tell the server (and the other devices).
    MarkRequestsSeen {
        users: Vec<UserId>,
    },
    /// Load the group invitations received.
    LoadInvites,
    AcceptInvite {
        group: String,
    },
    /// Decline an invitation; `block` also blocks invitations from that group.
    DeclineInvite {
        group: String,
        block: bool,
    },
}

zalo_redact::redacted_debug!(
    enum ContactsCommand {
        Load,
        LoadBlocked,
        FindByPhone,
        LoadMyQr,
        SetOaBlocked,
        FindByUsername,
        DismissSuggestion,
        SendRequest,
        Accept,
        Decline,
        Undo,
        Block,
        Unblock,
        SetFeedBlocked,
        LoadDetails,
        Unfriend,
        MarkRequestsSeen,
        LoadInvites,
        AcceptInvite,
        DeclineInvite,
    }
);
