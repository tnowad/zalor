//! The preferences the Settings dialog edits and the app stores in `settings.json`: theme,
//! language, notifications, start-up and per-conversation mutes.
//!
//! The UI holds a copy ([`crate::UiApp`]); the app hands the stored one out through
//! [`crate::DesktopHooks::app_prefs`] and takes changes back through
//! [`crate::DesktopHooks::app_prefs_changed`]. This module has no egui types besides the theme
//! conversion, so the app's notification logic can use the same types.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::account_prefs::AccountPrefs;
use crate::desktop_prefs::DesktopPrefs;
use crate::i18n::Lang;
use crate::mute::MuteList;

/// Light, dark, or follow the operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::System => "settings.theme_system",
            Self::Light => "settings.theme_light",
            Self::Dark => "settings.theme_dark",
        }
    }

    pub fn preference(self) -> egui::ThemePreference {
        self.preference_with(None)
    }

    /// Like [`Self::preference`], but `System` follows `system_dark` (the desktop portal's
    /// colour scheme) when it is known; the windowing system's own report is the fallback.
    pub fn preference_with(self, system_dark: Option<bool>) -> egui::ThemePreference {
        match self {
            Self::System => match system_dark {
                Some(true) => egui::ThemePreference::Dark,
                Some(false) => egui::ThemePreference::Light,
                None => egui::ThemePreference::System,
            },
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// Do-not-disturb hours: no notifications from `start` to `end` (minutes after local midnight).
/// The range may cross midnight (22:00 to 07:00).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoNotDisturb {
    pub enabled: bool,
    pub start_minute: u16,
    pub end_minute: u16,
}

impl Default for DoNotDisturb {
    fn default() -> Self {
        Self {
            enabled: false,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        }
    }
}

impl DoNotDisturb {
    /// Whether `minute` (after local midnight) falls in the quiet hours. Equal start and end
    /// mean no quiet hours at all.
    pub fn active_at(&self, minute: u16) -> bool {
        if !self.enabled || self.start_minute == self.end_minute {
            return false;
        }
        if self.start_minute < self.end_minute {
            (self.start_minute..self.end_minute).contains(&minute)
        } else {
            minute >= self.start_minute || minute < self.end_minute
        }
    }
}

/// `HH:MM` for a minute of the day.
pub fn format_minute(minute: u16) -> String {
    format!("{:02}:{:02}", (minute / 60) % 24, minute % 60)
}

/// Parses `H:MM` or `HH:MM`.
pub fn parse_minute(text: &str) -> Option<u16> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m): (u16, u16) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// What to notify about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct NotifyPrefs {
    /// Desktop notifications for new messages at all.
    pub enabled: bool,
    /// Play a short sound with each notification.
    pub sound: bool,
    /// Put the message text in the notification (off: only who wrote).
    pub preview: bool,
    /// Notify about incoming calls (`STR_VIDEO_CALL_NOTIFY_CONTENT`).
    pub calls: bool,
    /// A message that mentions the account (or everyone) in a muted group still notifies, as in
    /// the official client.
    pub muted_mentions: bool,
    pub dnd: DoNotDisturb,
    /// No message notifications while the desktop's own do-not-disturb is on (calls still ring).
    pub follow_system_dnd: bool,
    /// Notify about messages in 1-1 chats (friend requests always follow [`Self::enabled`] only).
    pub direct: bool,
    /// Notify about messages in groups.
    pub groups: bool,
    /// With [`Self::preview`], put the text of 1-1 messages in the notification.
    pub preview_direct: bool,
    /// With [`Self::preview`], put the text of group messages in the notification.
    pub preview_groups: bool,
    /// "X reacted to your message".
    pub reactions: bool,
    /// Android: show a chat's bubble as the lines of its notification and a reply field,
    /// instead of the chat itself.
    pub simple_bubble: bool,
    /// Friends' birthdays.
    pub birthdays: bool,
}

impl Default for NotifyPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            sound: true,
            direct: true,
            groups: true,
            preview_direct: true,
            preview_groups: true,
            reactions: true,
            birthdays: true,
            simple_bubble: false,
            preview: true,
            calls: true,
            muted_mentions: true,
            dnd: DoNotDisturb::default(),
            follow_system_dnd: true,
        }
    }
}

/// What to paste when copied spreadsheet cells come with a picture of themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetPaste {
    #[default]
    Ask,
    Photo,
    Text,
}

/// Everything the Settings dialog edits besides the layout ([`crate::UiPrefs`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent preferences")]
pub struct AppPrefs {
    pub theme: ThemeChoice,
    /// `None` follows the system locale.
    pub language: Option<Lang>,
    pub notify: NotifyPrefs,
    /// Closing the window hides it to the tray.
    pub close_to_tray: bool,
    /// Start zalor when the user logs in.
    pub autostart: bool,
    /// ... and keep the window hidden (in the tray) until asked.
    pub start_minimized: bool,
    /// Contacts and conversations show up in the desktop's search (KDE `KRunner`, GNOME Shell).
    pub desktop_search: bool,
    /// The desktop's search also shows the last message of a chat.
    pub desktop_search_previews: bool,
    /// Pause other players (and our own voice messages and videos) while a call is connected,
    /// and resume what was paused afterwards.
    pub pause_media_in_calls: bool,
    /// Engage the app lock when the desktop's screen locks (only with a passcode set).
    pub lock_with_screen: bool,
    /// Lock after this many minutes without use; 0 is off.
    pub lock_after_idle: u16,
    /// The user has read what adding a second account means and went on.
    pub accounts_warned: bool,
    /// "Display Excel file contents": what pasting copied spreadsheet cells does.
    pub sheet_paste: SheetPaste,
    /// "Allow my online/busy status to be shown on taskbar" (the tray icon's dot).
    pub status_on_taskbar: bool,
    /// Offer stickers matching the typed text (PC's "Sticker suggestions").
    pub sticker_suggest: bool,
    /// Show that friends are typing (PC's "Typing indicator from your friends").
    pub show_typing: bool,
    /// Double-clicking a message replies to it (PC's `STR_DOUBLE_CLICK_REPLY`).
    pub double_click_reply: bool,
    /// Typing `@` in a group offers its members (PC's "Suggest mentions").
    pub suggest_mentions: bool,
    /// Zalo Android's chat switches.
    pub chat: crate::chat_prefs::ChatPrefs,
    /// The conversation's picture behind its messages (light theme).
    pub avatar_background: bool,
    /// Fetch pictures that messages link to on other sites without asking first.
    pub pictures_from_anywhere: bool,
    /// Accent, message density and what is behind the messages ([`crate::look`]).
    pub look: crate::look::LookPrefs,
    /// The chats with a backdrop of their own; the signed-in account's, like [`Self::mutes`].
    pub chat_backdrops: Arc<crate::look::ChatBackdrops>,
    /// Keys, contrast and motion ([`AccessPrefs`]).
    pub access: AccessPrefs,
    /// The screenshot shortcuts.
    pub screenshot_keys: crate::screenshot_keys::ShotKeys,
    /// Conversations whose messages the user let Zalo AI translate.
    pub translate_allowed: std::sync::Arc<std::collections::BTreeSet<String>>,
    /// Conversations in the quick contacts strip (`crate::favorites`).
    pub favorites: std::sync::Arc<std::collections::BTreeSet<String>>,
    pub mutes: Arc<MuteList>,
    /// What still notifies from muted conversations.
    pub mute_exceptions: Arc<crate::mute::ExceptionList>,
    /// Conversation ids of people whose calls make no ringtone and no notification.
    pub muted_callers: Arc<std::collections::BTreeSet<String>>,
    /// The gallery's choices (`crate::gallery`).
    pub gallery: Arc<crate::gallery::GalleryPrefs>,
    /// The local mutes were reconciled with the server's list once (mutes made before the
    /// server list was read are pushed up at that point).
    pub mutes_synced: bool,
    /// PC's "Sync suggestion": offer to sync from the phone when this computer never has.
    pub sync_suggest: bool,
    /// Accounts that need no suggestion: they synced here, or closed it.
    pub sync_handled: Arc<std::collections::BTreeSet<String>>,
    /// "Keep my sign-in in the system password store".
    pub keyring: bool,
    /// Where the login is stored right now (a status line; the app fills it in).
    pub login_storage: LoginStorage,
    /// The app-lock passcodes (salted hashes), by account id. Edited by the Zalo Lock dialog.
    pub app_lock: Arc<zalor_model::app_lock::LockStore>,
    /// Where files are saved, auto-download and the extensions that open without asking.
    pub files: zalor_model::storage::FilePrefs,
    /// The react button's default icon (empty: a heart).
    pub quick_reaction: String,
    /// The recently used and favourite emoji.
    pub emoji: Arc<crate::emoji_picker::KeptEmoji>,
    /// The react button on a message bubble.
    pub react_button: bool,
    /// Whose `mutes`, `mute_exceptions`, `muted_callers`, `favorites`, `translate_allowed` and
    /// `mutes_synced` above are: the signed-in account. `None`, with all of them empty, while
    /// nobody is signed in ([`Self::switch_account`]).
    pub account: Option<String>,
    /// [`AccountPrefs::unowned_declined`] of [`Self::account`].
    pub unowned_declined: String,
    /// The same for every other account (without [`Self::account`]).
    pub accounts: Arc<BTreeMap<String, AccountPrefs>>,
    /// What an earlier version kept without saying whose it is.
    pub unowned: Option<Arc<AccountPrefs>>,
    /// Sounds per kind, global shortcuts and the check for new versions.
    pub desktop: DesktopPrefs,
}

/// The keyboard shortcuts the user chose and what makes the window easier to see.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccessPrefs {
    pub keys: crate::keymap::Keys,
    /// Stronger text and lines, also when the desktop does not ask for it.
    pub high_contrast: bool,
    /// Nothing moves on its own, also when the desktop does not ask for that.
    pub reduce_motion: bool,
}

/// Where the login secrets are, for the Settings status line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginStorage {
    /// Not signed in (or not known yet).
    #[default]
    None,
    /// In the system keyring.
    Keyring,
    /// In a private file, by choice.
    File,
    /// In a private file because the keyring is not available or locked.
    FileKeyringUnavailable,
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            language: None,
            notify: NotifyPrefs::default(),
            close_to_tray: false,
            autostart: false,
            start_minimized: false,
            pause_media_in_calls: true,
            lock_with_screen: true,
            lock_after_idle: 0,
            accounts_warned: false,
            sticker_suggest: true,
            show_typing: true,
            double_click_reply: true,
            suggest_mentions: true,
            chat: crate::chat_prefs::ChatPrefs::default(),
            avatar_background: false,
            pictures_from_anywhere: false,
            look: crate::look::LookPrefs::default(),
            chat_backdrops: Arc::default(),
            access: AccessPrefs::default(),
            screenshot_keys: crate::screenshot_keys::ShotKeys::default(),
            status_on_taskbar: false,
            sheet_paste: SheetPaste::Ask,
            translate_allowed: std::sync::Arc::default(),
            favorites: std::sync::Arc::default(),
            desktop_search: true,
            desktop_search_previews: false,
            mutes: Arc::default(),
            mute_exceptions: Arc::default(),
            muted_callers: Arc::default(),
            gallery: Arc::default(),
            mutes_synced: false,
            sync_suggest: true,
            sync_handled: Arc::default(),
            keyring: false,
            quick_reaction: String::new(),
            emoji: Arc::default(),
            react_button: true,
            account: None,
            unowned_declined: String::new(),
            accounts: Arc::default(),
            unowned: None,
            login_storage: LoginStorage::default(),
            app_lock: Arc::default(),
            files: zalor_model::storage::FilePrefs::default(),
            desktop: DesktopPrefs::default(),
        }
    }
}

impl AppPrefs {
    /// The preferences of [`Self::account`], as shown.
    fn view(&self) -> AccountPrefs {
        AccountPrefs {
            mutes: (*self.mutes).clone(),
            mute_exceptions: (*self.mute_exceptions).clone(),
            muted_callers: (*self.muted_callers).clone(),
            gallery: (*self.gallery).clone(),
            favorites: (*self.favorites).clone(),
            translate_allowed: (*self.translate_allowed).clone(),
            backdrops: (*self.chat_backdrops).clone(),
            mutes_synced: self.mutes_synced,
            unowned_declined: self.unowned_declined.clone(),
        }
    }

    fn set_view(&mut self, prefs: AccountPrefs) {
        self.mutes = Arc::new(prefs.mutes);
        self.mute_exceptions = Arc::new(prefs.mute_exceptions);
        self.muted_callers = Arc::new(prefs.muted_callers);
        self.gallery = Arc::new(prefs.gallery);
        self.favorites = Arc::new(prefs.favorites);
        self.translate_allowed = Arc::new(prefs.translate_allowed);
        self.chat_backdrops = Arc::new(prefs.backdrops);
        self.mutes_synced = prefs.mutes_synced;
        self.unowned_declined = prefs.unowned_declined;
    }

    /// Puts the account's own preferences away and shows those of `account`, the one signed in
    /// now. Returns whether it was another.
    pub fn switch_account(&mut self, account: Option<&str>) -> bool {
        if self.account.as_deref() == account {
            return false;
        }
        if self.account.is_some() {
            self.accounts = Arc::new(self.all_accounts());
        }
        let next = account.and_then(|uid| Arc::make_mut(&mut self.accounts).remove(uid));
        self.set_view(next.unwrap_or_default());
        self.account = account.map(str::to_owned);
        true
    }

    /// Every account's preferences, the shown one's included.
    pub fn all_accounts(&self) -> BTreeMap<String, AccountPrefs> {
        let mut all = (*self.accounts).clone();
        if let Some(uid) = &self.account {
            all.insert(uid.clone(), self.view());
        }
        all
    }

    /// Drops the preferences of every account but the signed-in one ("Remove other accounts'
    /// data"). Whether a sync was suggested to them goes too; a passcode stays with its login.
    pub fn forget_other_accounts(&mut self) {
        self.accounts = Arc::default();
        let account = self.account.clone();
        Arc::make_mut(&mut self.sync_handled).retain(|uid| Some(uid) == account.as_ref());
    }

    /// Replaces the preferences of `uid` (a restore).
    pub fn put_account(&mut self, uid: &str, prefs: AccountPrefs) {
        if self.account.as_deref() == Some(uid) {
            self.set_view(prefs);
        } else {
            Arc::make_mut(&mut self.accounts).insert(uid.to_owned(), prefs);
        }
    }

    /// Whether quick contacts or call exceptions wait for their owner.
    pub fn claimable(&self) -> bool {
        self.account.is_some() && self.unowned.as_ref().is_some_and(|u| u.claimable())
    }

    /// The user says what waits is the signed-in account's ([`crate::account_prefs::claim`]).
    pub fn claim_unowned(&mut self) {
        if !self.claimable() {
            return;
        }
        let mut view = self.view();
        if let Some(unowned) = &mut self.unowned {
            crate::account_prefs::claim(&mut view, Arc::make_mut(unowned));
        }
        self.set_view(view);
    }

    /// The language to show: the chosen one, else the system's.
    pub fn effective_language(&self) -> Lang {
        self.language.unwrap_or_else(crate::i18n::detect_system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dnd_ranges() {
        let dnd = |start: u16, end: u16| DoNotDisturb {
            enabled: true,
            start_minute: start,
            end_minute: end,
        };
        // Across midnight.
        let night = dnd(22 * 60, 7 * 60);
        assert!(night.active_at(23 * 60));
        assert!(night.active_at(0));
        assert!(night.active_at(6 * 60 + 59));
        assert!(!night.active_at(7 * 60));
        assert!(!night.active_at(12 * 60));
        assert!(night.active_at(22 * 60));
        // Within a day.
        let lunch = dnd(12 * 60, 13 * 60);
        assert!(lunch.active_at(12 * 60 + 30));
        assert!(!lunch.active_at(13 * 60));
        // Disabled and empty ranges.
        assert!(!DoNotDisturb::default().active_at(23 * 60));
        assert!(!dnd(60, 60).active_at(60));
    }

    #[test]
    fn minutes_parse_and_format() {
        assert_eq!(format_minute(22 * 60 + 5), "22:05");
        assert_eq!(parse_minute("7:30"), Some(450));
        assert_eq!(parse_minute(" 07:30 "), Some(450));
        assert_eq!(parse_minute("24:00"), None);
        assert_eq!(parse_minute("12:60"), None);
        assert_eq!(parse_minute("noon"), None);
    }

    #[test]
    fn system_theme_follows_the_portal_when_known() {
        use egui::ThemePreference as P;
        assert_eq!(ThemeChoice::System.preference_with(Some(true)), P::Dark);
        assert_eq!(ThemeChoice::System.preference_with(Some(false)), P::Light);
        assert_eq!(ThemeChoice::System.preference_with(None), P::System);
        assert_eq!(ThemeChoice::Light.preference_with(Some(true)), P::Light);
        assert_eq!(ThemeChoice::Dark.preference_with(Some(false)), P::Dark);
        assert_eq!(ThemeChoice::default(), ThemeChoice::System);
    }

    #[test]
    fn notify_prefs_tolerate_partial_json() {
        let p: NotifyPrefs = serde_json::from_str(r#"{"sound": false}"#).unwrap();
        assert!(!p.sound && p.enabled && p.preview && p.calls);
        let t: ThemeChoice = serde_json::from_str("\"dark\"").unwrap();
        assert_eq!(t, ThemeChoice::Dark);
    }
}
