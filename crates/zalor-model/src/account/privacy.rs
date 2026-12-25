//! The privacy settings of Settings, Privacy (Zalo PC: `STR_PRIVACY_*`, module `uWWm`
//! `PrivacySettingsConfig`; read with `/api/setting/me`, written with `/api/setting/update`).
//!
//! A change shows at once and is sent; if the server refuses it, the page goes back to the last
//! value the server confirmed (the PC does the same: `Fa` sets the state, and on error
//! `t(La(e))` restores the stored value).
//!
//! What the settings do is server-side. The PC client has no gate of its own: the server stops
//! sending read marks, last-online times and birthdays (`docs/re/presence.md` 3.1). The only
//! local use is for others' settings (`show_online_status` in `lastOnline`).

use std::collections::HashMap;

/// A privacy setting (`PrivacySettingsConfig` keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PrivacyKey {
    /// `show_online_status`: 0 / 1.
    ShowOnlineStatus,
    /// `view_birthday`: 0 none, 1 day-month-year, 2 day-month.
    ViewBirthday,
    /// `display_seen_status`: 0 / 1.
    DisplaySeenStatus,
    /// `receive_message`: 1 everyone, 2 friends.
    ReceiveMessage,
    /// `accept_stranger_call`: 2 friends, 3 everyone, 4 friends and strangers contacted.
    AcceptStrangerCall,
    /// `add_friend_via_phone`: 0 / 1.
    AddFriendViaPhone,
    /// `add_friend_via_qr`: 0 / 1.
    AddFriendViaQr,
    /// `add_friend_via_group`: 0 / 1.
    AddFriendViaGroup,
    /// `add_friend_via_contact` (Zalo name card): 0 / 1.
    AddFriendViaContact,
    /// `display_on_recommend_friend` ("People you may know"): 0 / 1.
    DisplayOnRecommendFriend,
    /// `archived_chat_status` ("Separate Focused and Other tabs"): 0 / 1.
    ArchivedChatStatus,
}

impl PrivacyKey {
    pub const ALL: [PrivacyKey; 11] = [
        Self::ShowOnlineStatus,
        Self::ViewBirthday,
        Self::DisplaySeenStatus,
        Self::ReceiveMessage,
        Self::AcceptStrangerCall,
        Self::AddFriendViaPhone,
        Self::AddFriendViaQr,
        Self::AddFriendViaGroup,
        Self::AddFriendViaContact,
        Self::DisplayOnRecommendFriend,
        Self::ArchivedChatStatus,
    ];

    /// The name on the wire.
    pub fn wire(self) -> &'static str {
        match self {
            Self::ShowOnlineStatus => "show_online_status",
            Self::ViewBirthday => "view_birthday",
            Self::DisplaySeenStatus => "display_seen_status",
            Self::ReceiveMessage => "receive_message",
            Self::AcceptStrangerCall => "accept_stranger_call",
            Self::AddFriendViaPhone => "add_friend_via_phone",
            Self::AddFriendViaQr => "add_friend_via_qr",
            Self::AddFriendViaGroup => "add_friend_via_group",
            Self::AddFriendViaContact => "add_friend_via_contact",
            Self::DisplayOnRecommendFriend => "display_on_recommend_friend",
            Self::ArchivedChatStatus => "archived_chat_status",
        }
    }

    pub fn from_wire(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.wire() == name)
    }

    /// The values the setting accepts (the PC's dropdown values; switches take 0 and 1).
    pub fn accepts(self, value: i64) -> bool {
        match self {
            Self::ViewBirthday => (0..=2).contains(&value),
            Self::ReceiveMessage => (1..=2).contains(&value),
            Self::AcceptStrangerCall => (2..=4).contains(&value),
            _ => (0..=1).contains(&value),
        }
    }
}

/// What the client tells the model about the settings.
#[derive(Clone, PartialEq, Eq)]
pub enum PrivacyEvent {
    /// The settings as the server has them (keys not in the answer keep their value).
    Loaded(Vec<(PrivacyKey, i64)>),
    /// Loading failed; the page asks again when it is opened next.
    LoadFailed(String),
    /// The server took `key = value` (here or on another device).
    Updated { key: PrivacyKey, value: i64 },
    /// The server refused a change: the page goes back to the confirmed value.
    UpdateFailed { key: PrivacyKey, reason: String },
}

zalo_redact::redacted_debug!(
    enum PrivacyEvent {
        Loaded,
        LoadFailed,
        Updated,
        UpdateFailed,
    }
);

/// What the model asks the client to do.
#[derive(Clone, PartialEq, Eq)]
pub enum PrivacyCommand {
    /// `setting/me`.
    Load,
    /// `setting/update` with `{key: value}`.
    Set { key: PrivacyKey, value: i64 },
}

zalo_redact::redacted_debug!(
    enum PrivacyCommand {
        Load,
        Set,
    }
);

/// The settings as the page shows them.
#[derive(Clone, Default)]
pub struct Privacy {
    /// What the page shows (the confirmed value, or the one being sent).
    shown: HashMap<PrivacyKey, i64>,
    /// What the server confirmed.
    confirmed: HashMap<PrivacyKey, i64>,
    /// The update sent and not answered. One at a time.
    in_flight: Option<PrivacyKey>,
    loaded: bool,
    requested: bool,
    /// The read failed: it is not asked again until the user says so.
    failed: bool,
    /// The last failure, for the page to show.
    error: Option<String>,
}

zalo_redact::redacted_debug!(struct Privacy { loaded, requested });

impl Privacy {
    /// The value to show. Like the PC (`La`: `getSetting(key) || 0`), an unknown value is 0.
    pub fn get(&self, key: PrivacyKey) -> i64 {
        self.shown.get(&key).copied().unwrap_or(0)
    }

    /// The value, or `None` when the server has not said: its default is not known.
    pub fn known(&self, key: PrivacyKey) -> Option<i64> {
        self.shown.get(&key).copied()
    }

    /// Whether the chat list has the "Focused" and "Other" tabs. On until the server says
    /// otherwise, unlike the other switches: a list that loads late must not lose its tabs.
    pub fn separate_tabs(&self) -> bool {
        self.shown.get(&PrivacyKey::ArchivedChatStatus) != Some(&0)
    }

    pub fn flag(&self, key: PrivacyKey) -> bool {
        self.get(key) != 0
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn dismiss_error(&mut self) {
        self.error = None;
    }

    /// Whether a change is waiting for the server's answer; no other can be made until then.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Whether the settings could not be read.
    pub fn load_failed(&self) -> bool {
        self.failed
    }

    /// Lets a failed read be asked again.
    pub fn retry(&mut self) {
        self.failed = false;
        self.error = None;
    }

    /// Asks for the settings once; `None` when they are loaded, being loaded or failed to.
    pub fn request(&mut self) -> Option<PrivacyCommand> {
        if self.loaded || self.requested || self.failed {
            return None;
        }
        self.requested = true;
        Some(PrivacyCommand::Load)
    }

    /// Shows `value` at once and returns the update to send. `None` for a value the setting does
    /// not take, one that is already shown, or while another change waits for its answer.
    pub fn set(&mut self, key: PrivacyKey, value: i64) -> Option<PrivacyCommand> {
        if self.busy() || !key.accepts(value) || self.known(key) == Some(value) {
            return None;
        }
        self.shown.insert(key, value);
        self.in_flight = Some(key);
        self.error = None;
        Some(PrivacyCommand::Set { key, value })
    }

    pub fn apply(&mut self, event: PrivacyEvent) {
        match event {
            PrivacyEvent::Loaded(values) => {
                self.loaded = true;
                self.requested = false;
                self.failed = false;
                for (key, value) in values {
                    self.confirmed.insert(key, value);
                    // A change still being sent keeps its shown value until it is answered.
                    if !self.pending(key) {
                        self.shown.insert(key, value);
                    }
                }
            }
            PrivacyEvent::LoadFailed(reason) => {
                self.requested = false;
                self.failed = true;
                self.error = Some(reason);
            }
            PrivacyEvent::Updated { key, value } => {
                self.confirmed.insert(key, value);
                self.answered(key);
                self.shown.insert(key, value);
            }
            PrivacyEvent::UpdateFailed { key, reason } => {
                self.answered(key);
                match self.confirmed.get(&key) {
                    Some(v) => self.shown.insert(key, *v),
                    None => self.shown.remove(&key),
                };
                self.error = Some(reason);
            }
        }
    }

    fn pending(&self, key: PrivacyKey) -> bool {
        self.in_flight == Some(key)
    }

    fn answered(&mut self, key: PrivacyKey) {
        if self.pending(key) {
            self.in_flight = None;
        }
    }

    /// Back to the signed-out state.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_round_trip() {
        for key in PrivacyKey::ALL {
            assert_eq!(PrivacyKey::from_wire(key.wire()), Some(key));
        }
        assert_eq!(PrivacyKey::from_wire("show_seen"), None);
    }

    #[test]
    fn values_follow_the_dropdowns() {
        assert!(PrivacyKey::ViewBirthday.accepts(2));
        assert!(!PrivacyKey::ViewBirthday.accepts(3));
        assert!(PrivacyKey::ReceiveMessage.accepts(1) && !PrivacyKey::ReceiveMessage.accepts(0));
        assert!(!PrivacyKey::AcceptStrangerCall.accepts(1));
        assert!(PrivacyKey::AcceptStrangerCall.accepts(4));
        assert!(
            PrivacyKey::DisplaySeenStatus.accepts(0) && !PrivacyKey::DisplaySeenStatus.accepts(2)
        );
    }

    #[test]
    fn loads_once_and_shows_zero_for_unknown() {
        let mut p = Privacy::default();
        assert_eq!(p.get(PrivacyKey::ViewBirthday), 0);
        assert_eq!(p.request(), Some(PrivacyCommand::Load));
        assert_eq!(p.request(), None);
        p.apply(PrivacyEvent::Loaded(vec![
            (PrivacyKey::ShowOnlineStatus, 1),
            (PrivacyKey::ViewBirthday, 2),
        ]));
        assert!(p.loaded());
        assert!(p.flag(PrivacyKey::ShowOnlineStatus));
        assert_eq!(p.get(PrivacyKey::ViewBirthday), 2);
        assert_eq!(p.request(), None);
    }

    #[test]
    fn a_change_shows_at_once_and_is_confirmed() {
        let mut p = Privacy::default();
        p.apply(PrivacyEvent::Loaded(vec![(
            PrivacyKey::DisplaySeenStatus,
            1,
        )]));
        let c = p.set(PrivacyKey::DisplaySeenStatus, 0);
        assert_eq!(
            c,
            Some(PrivacyCommand::Set {
                key: PrivacyKey::DisplaySeenStatus,
                value: 0
            })
        );
        assert!(!p.flag(PrivacyKey::DisplaySeenStatus));
        p.apply(PrivacyEvent::Updated {
            key: PrivacyKey::DisplaySeenStatus,
            value: 0,
        });
        assert!(!p.flag(PrivacyKey::DisplaySeenStatus));
        // The same value again sends nothing; an impossible one neither.
        assert_eq!(p.set(PrivacyKey::DisplaySeenStatus, 0), None);
        assert_eq!(p.set(PrivacyKey::ReceiveMessage, 9), None);
    }

    #[test]
    fn a_refused_change_rolls_back() {
        let mut p = Privacy::default();
        p.apply(PrivacyEvent::Loaded(vec![(PrivacyKey::ReceiveMessage, 1)]));
        p.set(PrivacyKey::ReceiveMessage, 2).unwrap();
        assert_eq!(p.get(PrivacyKey::ReceiveMessage), 2);
        p.apply(PrivacyEvent::UpdateFailed {
            key: PrivacyKey::ReceiveMessage,
            reason: "no network".into(),
        });
        assert_eq!(p.get(PrivacyKey::ReceiveMessage), 1);
        assert_eq!(p.error(), Some("no network"));
        p.dismiss_error();
        assert_eq!(p.error(), None);
    }

    #[test]
    fn one_change_at_a_time() {
        let mut p = Privacy::default();
        p.apply(PrivacyEvent::Loaded(vec![
            (PrivacyKey::ViewBirthday, 0),
            (PrivacyKey::DisplaySeenStatus, 1),
        ]));
        p.set(PrivacyKey::ViewBirthday, 1).unwrap();
        assert!(p.busy());
        assert_eq!(p.set(PrivacyKey::DisplaySeenStatus, 0), None);
        assert!(p.flag(PrivacyKey::DisplaySeenStatus));
        p.apply(PrivacyEvent::UpdateFailed {
            key: PrivacyKey::ViewBirthday,
            reason: "x".into(),
        });
        assert!(!p.busy());
        assert_eq!(p.get(PrivacyKey::ViewBirthday), 0);
        assert!(p.set(PrivacyKey::DisplaySeenStatus, 0).is_some());
    }

    #[test]
    fn a_setting_the_server_left_out_is_not_off() {
        let mut p = Privacy::default();
        p.apply(PrivacyEvent::Loaded(Vec::new()));
        assert_eq!(p.known(PrivacyKey::DisplaySeenStatus), None);
        // Turning it off is a change like any other, and a refusal leaves it unknown.
        assert!(p.set(PrivacyKey::DisplaySeenStatus, 0).is_some());
        p.apply(PrivacyEvent::UpdateFailed {
            key: PrivacyKey::DisplaySeenStatus,
            reason: "x".into(),
        });
        assert_eq!(p.known(PrivacyKey::DisplaySeenStatus), None);
    }

    #[test]
    fn a_failed_read_waits_for_the_user() {
        let mut p = Privacy::default();
        p.request().unwrap();
        p.apply(PrivacyEvent::LoadFailed("offline".into()));
        assert!(p.load_failed());
        assert_eq!(p.request(), None);
        p.retry();
        assert_eq!(p.error(), None);
        assert_eq!(p.request(), Some(PrivacyCommand::Load));
    }

    #[test]
    fn a_change_from_another_device_shows() {
        let mut p = Privacy::default();
        p.apply(PrivacyEvent::Loaded(vec![(PrivacyKey::AddFriendViaQr, 1)]));
        p.apply(PrivacyEvent::Updated {
            key: PrivacyKey::AddFriendViaQr,
            value: 0,
        });
        assert!(!p.flag(PrivacyKey::AddFriendViaQr));
    }
}
