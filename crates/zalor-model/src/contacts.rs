//! Contacts: friend requests, the blocked set, birthdays, phone lookup results and the details
//! behind a profile dialog (`docs/re/contacts.md`).
//!
//! The model never reads a clock: callers pass today's [`Date`] and the time of an event in.

use std::collections::{HashMap, HashSet};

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
    fn ordinal(self) -> i64 {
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

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u8) -> u8 {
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

    fn valid(day: u8, month: u8, year: Option<u16>) -> Option<Self> {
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

/// The contacts part of the state.
#[derive(Clone, Debug, Default)]
#[allow(clippy::struct_excessive_bools)] // independent loaded marks
pub struct Contacts {
    received: Vec<FriendRequest>,
    sent: Vec<FriendRequest>,
    requests_loaded: bool,
    blocked: Vec<BlockedUser>,
    blocked_loaded: bool,
    feed_blocked: HashSet<UserId>,
    /// People who are not to see the account's activities once the request to or from them
    /// goes out (the "Allow them to view my activities" box unticked).
    hide_from: HashSet<UserId>,
    birthdays: HashMap<UserId, Birthday>,
    lookup: Lookup,
    lookup_relation: Relation,
    /// The lookup was by username, not by phone number.
    lookup_by_username: bool,
    business: HashSet<UserId>,
    owned_groups: HashSet<ConvId>,
    online: Vec<UserId>,
    my_qr: Option<String>,
    oa_blocked: HashSet<UserId>,
    suggestions: Vec<Suggestion>,
    /// The last friend request the server refused, and its error code.
    request_error: Option<(UserId, i64)>,
    busy: HashSet<UserId>,
    details: HashMap<UserId, Details>,
    /// Empty 1-1 conversations opened from Contacts: kept out of the chat list until they have
    /// a message ([`crate::State::open_direct`]).
    pub(crate) drafts: HashSet<ConvId>,
    /// Requests received that the account has not looked at.
    unseen: HashSet<UserId>,
    invites: Vec<GroupInvitation>,
    invites_loaded: bool,
    /// Invitations being answered, by group id.
    invites_busy: HashSet<String>,
}

/// A friend with a birthday soon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BirthdayEntry<'a> {
    pub user: &'a UserId,
    pub birthday: Birthday,
    /// 0 = today.
    pub days: u32,
}

impl Contacts {
    pub fn received(&self) -> &[FriendRequest] {
        &self.received
    }

    pub fn sent(&self) -> &[FriendRequest] {
        &self.sent
    }

    /// Requests received.
    pub fn received_count(&self) -> usize {
        self.received.len()
    }

    /// The badge of "Friend requests": requests received that were not looked at yet.
    pub fn unseen_count(&self) -> usize {
        self.received
            .iter()
            .filter(|r| self.unseen.contains(&r.user))
            .count()
    }

    pub fn is_unseen(&self, user: &UserId) -> bool {
        self.unseen.contains(user)
    }

    /// The unseen requests, to be marked seen.
    pub fn unseen_users(&self) -> Vec<UserId> {
        let mut v: Vec<UserId> = self
            .received
            .iter()
            .filter(|r| self.unseen.contains(&r.user))
            .map(|r| r.user.clone())
            .collect();
        v.sort();
        v
    }

    pub(crate) fn mark_seen(&mut self) {
        self.unseen.clear();
    }

    pub fn invites(&self) -> &[GroupInvitation] {
        &self.invites
    }

    pub fn invites_loaded(&self) -> bool {
        self.invites_loaded
    }

    /// The badge of "Group invitations".
    pub fn invites_count(&self) -> usize {
        self.invites.len()
    }

    pub fn is_invite_busy(&self, group: &str) -> bool {
        self.invites_busy.contains(group)
    }

    pub(crate) fn begin_invite(&mut self, group: &str) -> bool {
        self.invites_busy.insert(group.to_owned())
    }

    pub fn requests_loaded(&self) -> bool {
        self.requests_loaded
    }

    pub fn blocked(&self) -> &[BlockedUser] {
        &self.blocked
    }

    pub fn blocked_loaded(&self) -> bool {
        self.blocked_loaded
    }

    pub fn is_blocked(&self, user: &UserId) -> bool {
        self.blocked.iter().any(|b| &b.user == user)
    }

    /// Whether the account hides its diary from `user`.
    /// Whether the next request to (or acceptance of) `user` keeps them from the activities.
    pub fn hides_activities_from(&self, user: &UserId) -> bool {
        self.hide_from.contains(user)
    }

    pub fn set_hide_activities_from(&mut self, user: &UserId, hide: bool) {
        if hide {
            self.hide_from.insert(user.clone());
        } else {
            self.hide_from.remove(user);
        }
    }

    pub fn is_feed_blocked(&self, user: &UserId) -> bool {
        self.feed_blocked.contains(user)
    }

    pub fn lookup(&self) -> &Lookup {
        &self.lookup
    }

    /// How the person in [`Self::lookup`] relates to the account.
    pub fn lookup_relation(&self) -> Relation {
        self.lookup_relation
    }

    /// An action on `user` is in flight.
    pub fn is_busy(&self, user: &UserId) -> bool {
        self.busy.contains(user)
    }

    pub fn details(&self, user: &UserId) -> Option<&Details> {
        self.details.get(user)
    }

    pub fn birthday(&self, user: &UserId) -> Option<Birthday> {
        self.birthdays.get(user).copied()
    }

    /// Friends whose birthday is within `within_days` of `today`, soonest first (then by id).
    pub fn upcoming_birthdays(&self, today: Date, within_days: u32) -> Vec<BirthdayEntry<'_>> {
        let mut list: Vec<BirthdayEntry<'_>> = self
            .birthdays
            .iter()
            .map(|(user, b)| BirthdayEntry {
                user,
                birthday: *b,
                days: b.days_until(today),
            })
            .filter(|e| e.days <= within_days)
            .collect();
        list.sort_by(|a, b| a.days.cmp(&b.days).then_with(|| a.user.cmp(b.user)));
        list
    }

    /// Friends whose birthday passed in the last `within_days` days, latest first; `days` is
    /// how long ago.
    pub fn recent_birthdays(&self, today: Date, within_days: u32) -> Vec<BirthdayEntry<'_>> {
        let mut list: Vec<BirthdayEntry<'_>> = self
            .birthdays
            .iter()
            .map(|(user, b)| BirthdayEntry {
                user,
                birthday: *b,
                days: b.days_since(today),
            })
            .filter(|e| e.days <= within_days)
            .collect();
        list.sort_by(|a, b| a.days.cmp(&b.days).then_with(|| a.user.cmp(b.user)));
        list
    }

    pub fn birthdays_today(&self, today: Date) -> Vec<BirthdayEntry<'_>> {
        self.upcoming_birthdays(today, 0)
    }

    /// The error code of the last refused friend request, if it was with `user`.
    pub fn request_error(&self, user: &UserId) -> Option<i64> {
        self.request_error
            .as_ref()
            .filter(|(u, _)| u == user)
            .map(|(_, code)| *code)
    }

    /// The code of the last refused friend request, whoever it was with.
    pub fn last_request_error(&self) -> Option<i64> {
        self.request_error.as_ref().map(|(_, code)| *code)
    }

    /// Where a request to `user` would come from: the search that found them, else the chat.
    pub(crate) fn source_of(&self, user: &UserId) -> RequestSource {
        match &self.lookup {
            Lookup::Found(c) if &c.user == user && self.lookup_by_username => {
                RequestSource::Username
            }
            Lookup::Found(c) if &c.user == user => RequestSource::Phone,
            _ if self.suggestions.iter().any(|s| &s.user == user) => RequestSource::Suggestion,
            _ => RequestSource::Chat,
        }
    }

    // ---- intents -----------------------------------------------------------------------------

    pub fn is_received(&self, user: &UserId) -> bool {
        self.received.iter().any(|r| &r.user == user)
    }

    pub fn is_sent(&self, user: &UserId) -> bool {
        self.sent.iter().any(|r| &r.user == user)
    }

    /// Marks `user` busy; `false` if an action on them is already running.
    pub(crate) fn begin(&mut self, user: &UserId) -> bool {
        self.request_error = None;
        self.busy.insert(user.clone())
    }

    pub(crate) fn set_lookup_by_username(&mut self, by_username: bool) {
        self.lookup_by_username = by_username;
    }

    pub fn is_business(&self, user: &UserId) -> bool {
        self.business.contains(user)
    }

    pub fn owns_group(&self, conv: &ConvId) -> bool {
        self.owned_groups.contains(conv)
    }

    /// The friends online at the last load.
    pub fn online(&self) -> &[UserId] {
        &self.online
    }

    pub fn my_qr(&self) -> Option<&str> {
        self.my_qr.as_deref()
    }

    pub fn is_oa_blocked(&self, user: &UserId) -> bool {
        self.oa_blocked.contains(user)
    }

    pub fn suggestions(&self) -> &[Suggestion] {
        &self.suggestions
    }

    pub(crate) fn begin_lookup(&mut self, phone: &str) {
        self.lookup = Lookup::Searching {
            phone: phone.to_owned(),
        };
        self.lookup_relation = Relation::Stranger;
    }

    pub(crate) fn set_invalid_phone(&mut self, phone: &str) {
        self.lookup = Lookup::Failed {
            phone: phone.to_owned(),
            reason: "Enter a valid phone number.".to_owned(),
        };
    }

    pub(crate) fn mark_details_requested(&mut self, user: &UserId) {
        self.details.entry(user.clone()).or_default();
    }

    pub fn clear_lookup(&mut self) {
        self.lookup = Lookup::Idle;
        self.lookup_relation = Relation::Stranger;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Applies an event; returns a line for the user when there is news.
    #[allow(clippy::too_many_lines)] // one arm per event
    pub(crate) fn apply(&mut self, event: ContactsEvent) -> Notice {
        match event {
            ContactsEvent::RequestsLoaded { received, sent } => {
                self.received = received;
                self.sent = sent;
                self.requests_loaded = true;
                Notice::None
            }
            ContactsEvent::RequestReceived(request) => {
                let user = request.user.clone();
                let name = request.name.clone();
                self.unseen.insert(user.clone());
                self.received.retain(|r| r.user != user);
                self.received.insert(0, request);
                Notice::Info(format!("{name} sent you a friend request"))
            }
            ContactsEvent::RequestResolved {
                user,
                resolution,
                request,
            } => {
                self.busy.remove(&user);
                match resolution {
                    Resolution::Accepted | Resolution::Declined => {
                        self.received.retain(|r| r.user != user);
                    }
                    Resolution::Undone => self.sent.retain(|r| r.user != user),
                    Resolution::Sent => {
                        self.suggestions.retain(|s| s.user != user);
                        if let Some(request) = request {
                            self.sent.retain(|r| r.user != user);
                            self.sent.insert(0, request);
                        }
                        if matches!(&self.lookup, Lookup::Found(c) if c.user == user) {
                            self.lookup_relation = Relation::RequestSent;
                        }
                    }
                }
                if resolution == Resolution::Accepted
                    && matches!(&self.lookup, Lookup::Found(c) if c.user == user)
                {
                    self.lookup_relation = Relation::Friend;
                }
                Notice::None
            }
            ContactsEvent::FriendshipChanged { user, friends } => {
                self.busy.remove(&user);
                if friends {
                    self.sent.retain(|r| r.user != user);
                    self.received.retain(|r| r.user != user);
                }
                if matches!(&self.lookup, Lookup::Found(c) if c.user == user) {
                    self.lookup_relation = if friends {
                        Relation::Friend
                    } else {
                        Relation::Stranger
                    };
                }
                Notice::None
            }
            ContactsEvent::OnlineFriends(list) => {
                self.online = list;
                Notice::None
            }
            ContactsEvent::MyQr(url) => {
                self.my_qr = Some(url);
                Notice::None
            }
            ContactsEvent::OaBlockChanged { user, blocked } => {
                self.busy.remove(&user);
                if blocked {
                    self.oa_blocked.insert(user);
                } else {
                    self.oa_blocked.remove(&user);
                }
                Notice::None
            }
            ContactsEvent::BusinessFriends(list) => {
                self.business = list.into_iter().collect();
                Notice::None
            }
            ContactsEvent::OwnedGroups(list) => {
                self.owned_groups = list.into_iter().collect();
                Notice::None
            }
            ContactsEvent::SuggestionsLoaded(list) => {
                self.suggestions = list;
                Notice::None
            }
            ContactsEvent::SuggestionDismissed { user } => {
                self.busy.remove(&user);
                self.suggestions.retain(|s| s.user != user);
                Notice::None
            }
            ContactsEvent::RequestFailed { user, code } => {
                if code == ALREADY_FRIENDS || code == NOW_FRIENDS {
                    self.apply(ContactsEvent::FriendshipChanged {
                        user: user.clone(),
                        friends: true,
                    });
                }
                self.busy.remove(&user);
                self.request_error = Some((user, code));
                Notice::None
            }
            ContactsEvent::ActionFailed { user, reason } => {
                self.busy.remove(&user);
                Notice::Error(reason)
            }
            ContactsEvent::BlockedLoaded(list) => {
                self.blocked = list;
                self.blocked_loaded = true;
                Notice::None
            }
            ContactsEvent::BlockChanged { user, blocked, who } => {
                self.busy.remove(&user);
                self.blocked.retain(|b| b.user != user);
                if blocked {
                    self.blocked.push(who.unwrap_or_else(|| BlockedUser {
                        name: user.to_string(),
                        user,
                        avatar_url: None,
                    }));
                }
                Notice::None
            }
            ContactsEvent::FeedBlockChanged { user, blocked } => {
                self.busy.remove(&user);
                if blocked {
                    self.feed_blocked.insert(user);
                } else {
                    self.feed_blocked.remove(&user);
                }
                Notice::None
            }
            ContactsEvent::BirthdaysLoaded(list) => {
                self.birthdays = list.into_iter().collect();
                Notice::None
            }
            ContactsEvent::LookupDone {
                phone,
                card,
                relation,
            } => {
                // An answer for a search the user has moved past is dropped.
                if !matches!(&self.lookup, Lookup::Searching { phone: p } if *p == phone) {
                    return Notice::None;
                }
                match card {
                    Some(card) => {
                        self.lookup = Lookup::Found(card);
                        self.lookup_relation = relation;
                    }
                    None => self.lookup = Lookup::NotFound { phone },
                }
                Notice::None
            }
            ContactsEvent::LookupFailed { phone, reason } => {
                if matches!(&self.lookup, Lookup::Searching { phone: p } if *p == phone) {
                    self.lookup = Lookup::Failed { phone, reason };
                }
                Notice::None
            }
            ContactsEvent::DetailsLoaded { user, details } => {
                self.details.insert(user, details);
                Notice::None
            }
            ContactsEvent::UnseenRequests(users) => {
                self.unseen = users.into_iter().collect();
                Notice::None
            }
            ContactsEvent::InvitesLoaded(list) => {
                self.invites = list;
                self.invites_loaded = true;
                Notice::None
            }
            ContactsEvent::InviteResolved { group, .. } => {
                self.invites_busy.remove(&group);
                self.invites.retain(|i| i.group != group);
                Notice::None
            }
            ContactsEvent::InviteFailed { group, reason } => {
                self.invites_busy.remove(&group);
                Notice::Error(reason)
            }
        }
    }
}

/// "Make friend successful since this user sent you a friend invitation."
pub const NOW_FRIENDS: i64 = 222;
/// "This user is currently your friend in Contact list."
pub const ALREADY_FRIENDS: i64 = 225;

/// What `Contacts::apply` wants the user told.
#[derive(Clone, PartialEq, Eq)]
pub enum Notice {
    None,
    Info(String),
    Error(String),
}

zalo_redact::redacted_debug!(
    enum Notice {
        None,
        Info,
        Error,
    }
);

#[cfg(test)]
mod tests;
