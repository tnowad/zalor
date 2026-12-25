//! Contacts: friend requests, the blocked set, birthdays, phone lookup results and the details
//! behind a profile dialog (`docs/re/contacts.md`).
//!
//! The model never reads a clock: callers pass today's [`Date`] and the time of an event in.

mod types;
pub use types::*;

mod tidy;
mod vcard;
pub use tidy::{Imported, QUIET_AFTER_DAYS, phone_key};
pub use vcard::{Card, parse_vcards, write_vcards};

use std::collections::{HashMap, HashSet};

use crate::ids::{ConvId, UserId};

/// The contacts part of the state.
#[derive(Clone, Debug, Default)]
#[allow(clippy::struct_excessive_bools)] // independent loaded marks
pub struct Contacts {
    received: Vec<FriendRequest>,
    sent: Vec<FriendRequest>,
    requests_loaded: bool,
    blocked: Vec<BlockedUser>,
    blocked_loaded: bool,
    blocked_asked: bool,
    /// How often the block list has been read.
    blocked_reads: u64,
    blocked_failed: bool,
    feed_blocked: HashSet<UserId>,
    /// People who are not to see the account's activities once the request to or from them
    /// goes out (the "Allow them to view my activities" box unticked).
    hide_from: HashSet<UserId>,
    birthdays: HashMap<UserId, Birthday>,
    phones: HashMap<UserId, String>,
    /// The friend list; `None` until it has been read. Profiles alone do not say who is one.
    friends: Option<HashSet<UserId>>,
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

    /// Whether the block list could not be read.
    pub fn blocked_failed(&self) -> bool {
        self.blocked_failed
    }

    /// Asks for the block list once: `None` while it is loaded, on its way or failed to.
    pub(crate) fn request_blocked(&mut self) -> Option<ContactsCommand> {
        if self.blocked_loaded || self.blocked_asked || self.blocked_failed {
            return None;
        }
        self.blocked_asked = true;
        Some(ContactsCommand::LoadBlocked)
    }

    pub(crate) fn blocked_reads(&self) -> u64 {
        self.blocked_reads
    }

    /// Asks for the block list again, loaded or not.
    pub(crate) fn reload_blocked(&mut self) -> ContactsCommand {
        self.blocked_asked = true;
        self.blocked_failed = false;
        ContactsCommand::LoadBlocked
    }

    pub(crate) fn retry_blocked(&mut self) {
        self.blocked_failed = false;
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

    /// The friends, once the friend list has been read.
    pub fn friends(&self) -> Option<&HashSet<UserId>> {
        self.friends.as_ref()
    }

    /// The phone number of a friend who shares it.
    pub fn phone(&self, user: &UserId) -> Option<&str> {
        self.phones.get(user).map(String::as_str)
    }

    pub fn birthday(&self, user: &UserId) -> Option<Birthday> {
        self.birthdays.get(user).copied()
    }

    /// Every friend's birthday, in no particular order.
    pub fn birthdays(&self) -> impl Iterator<Item = (&UserId, Birthday)> {
        self.birthdays.iter().map(|(user, b)| (user, *b))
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
                Notice::Info(crate::system_line::encode(
                    &format!("{name} sent you a friend request"),
                    "info.friend_request",
                    &[("name", &name)],
                ))
            }
            ContactsEvent::RequestResolved {
                user,
                resolution,
                request,
            } => {
                self.busy.remove(&user);
                if matches!(resolution, Resolution::Accepted)
                    && let Some(list) = &mut self.friends
                {
                    list.insert(user.clone());
                }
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
                if let Some(list) = &mut self.friends {
                    if friends {
                        list.insert(user.clone());
                    } else {
                        list.remove(&user);
                        self.phones.remove(&user);
                    }
                }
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
                Notice::Error(crate::system_line::plain(&reason))
            }
            ContactsEvent::BlockedLoaded(list) => {
                self.blocked = list;
                self.blocked_loaded = true;
                self.blocked_reads += 1;
                self.blocked_asked = false;
                self.blocked_failed = false;
                Notice::None
            }
            ContactsEvent::BlockedFailed => {
                self.blocked_asked = false;
                self.blocked_failed = true;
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
            ContactsEvent::FriendsLoaded(list) => {
                self.friends = Some(list.iter().map(|(user, _)| user.clone()).collect());
                self.phones = list.into_iter().filter(|(_, p)| !p.is_empty()).collect();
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
                Notice::Error(crate::system_line::plain(&reason))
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
