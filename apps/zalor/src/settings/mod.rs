//! Desktop preferences, persisted as JSON in the config dir.
//!
//! A stand-in for `craft-settings` (docs/architecture.md), which is deferred with the rest of
//! craft-libs. Loading never fails: a missing file gives the defaults, and of a damaged one what
//! can be read is kept, the file moved aside to `settings.json.bad` and written again. The app
//! lock is kept apart and fails closed ([`zalor_ui::stored`]). Saves write a temporary file and
//! rename it over the old one.

mod store;

use serde::{Deserialize, Serialize};

#[cfg(test)]
pub use store::save;
pub use store::{AppDirs, SharedSettings, forget_removed, load};

pub(crate) const FILE_NAME: &str = "settings.json";

// Account ids, chosen folders and device names: a log line must not be able to hold them.
zalo_redact::redacted_debug!(
    struct Settings {}
);

/// The user's desktop-integration preferences. Unknown fields are ignored and missing ones take
/// their default, so the file survives version changes in both directions.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent preferences")]
pub struct Settings {
    /// Closing the window hides it to the tray (only while a tray icon is shown).
    pub close_to_tray: bool,
    /// Show desktop notifications for new messages while the window is unfocused or hidden.
    pub notifications: bool,
    /// Put the message text in notifications. Off shows only who wrote.
    pub show_preview: bool,
    /// UI zoom in percent (Ctrl +/-/0 and Settings → General).
    pub ui_zoom_percent: u16,
    /// The chat list's width in points.
    pub chat_list_width: u16,
    /// The chat-list sidebar is collapsed (Ctrl+Shift+B or the rail's toggle).
    pub sidebar_collapsed: bool,
    /// The conversation info panel is open.
    pub info_panel_open: bool,
    /// Light, dark or follow the system. Applied at startup.
    pub theme: zalor_ui::ThemeChoice,
    /// The interface language's code (`en`, `vi`); empty follows the system locale.
    pub language: String,
    /// A short sound with each notification.
    pub notify_sound: bool,
    /// Announce incoming calls.
    pub notify_calls: bool,
    /// A message that mentions the account (or @All) in a muted group still notifies.
    pub notify_muted_mentions: bool,
    /// What still notifies from muted conversations, where the user chose. This and the five
    /// other account preferences below are those of `account`, kept in its own file
    /// ([`zalor_ui::account_prefs`]), not in `settings.json`.
    #[serde(skip)]
    pub mute_exceptions: zalor_ui::ExceptionList,
    /// People whose calls make no ringtone and no notification (conversation ids).
    #[serde(skip)]
    pub muted_callers: std::collections::BTreeSet<String>,
    /// The signed-in account; `None` while nobody is.
    #[serde(skip)]
    pub account: Option<String>,
    /// What [`Self::account`] said is not theirs.
    #[serde(skip)]
    pub unowned_declined: String,
    /// The other accounts' preferences.
    #[serde(skip)]
    pub accounts: std::collections::BTreeMap<String, zalor_ui::AccountPrefs>,
    /// What an earlier version kept without saying whose it is.
    #[serde(skip)]
    pub unowned: Option<zalor_ui::AccountPrefs>,
    /// No notifications during these hours.
    pub dnd: zalor_ui::DoNotDisturb,
    /// No message notifications while the desktop's own Do Not Disturb is on.
    pub follow_system_dnd: bool,
    /// Notify about messages in 1-1 chats, and in groups.
    pub notify_direct: bool,
    pub notify_groups: bool,
    /// With `show_preview`, the message text in 1-1 and in group notifications.
    pub preview_direct: bool,
    pub preview_groups: bool,
    /// Notify about reactions to my messages, and friends' birthdays.
    pub notify_reactions: bool,
    pub notify_birthdays: bool,
    /// Do not disturb until this time (ms since the epoch), set from the tray: one hour, until
    /// tomorrow morning, or `mute::FOREVER` ("Mute all"). 0 is off.
    pub dnd_until_ms: i64,
    /// Start zalor at login (the autostart entry is written by [`crate::startup::autostart`]).
    pub autostart: bool,
    /// ... with the window closed to the tray.
    pub start_minimized: bool,
    /// What pasting copied spreadsheet cells does.
    pub sheet_paste: zalor_ui::SheetPaste,
    /// The tray icon shows the account's online or busy status.
    pub status_on_taskbar: bool,
    /// Contacts and conversations are found by the desktop's search (KDE `KRunner`, GNOME Shell).
    pub desktop_search: bool,
    /// The desktop's search also shows the last message of a chat.
    pub desktop_search_previews: bool,
    /// Pause other media players while a call is connected, and resume them after it.
    pub pause_media_in_calls: bool,
    /// Engage the app lock when the desktop's screen locks (`crate::system::session`).
    pub lock_with_screen: bool,
    /// Lock after this many minutes without use; 0 is off.
    pub lock_after_idle: u16,
    /// The warning before a second account was accepted.
    pub accounts_warned: bool,
    /// Stickers are suggested for the typed text.
    pub sticker_suggest: bool,
    /// Friends' typing indicators are shown.
    pub show_typing: bool,
    /// Double-clicking a message replies to it.
    pub double_click_reply: bool,
    /// `@` offers group members.
    pub suggest_mentions: bool,
    /// Enter sends, HD photos, voice messages in sequence, voice to text.
    pub chat: zalor_ui::ChatPrefs,
    /// The conversation's picture behind its messages.
    pub avatar_background: bool,
    /// Fetch pictures messages link to on other sites without asking.
    pub pictures_from_anywhere: bool,
    /// Accent, message density and the background of every chat.
    pub look: zalor_ui::look::LookPrefs,
    /// Chats with a background of their own.
    #[serde(skip)]
    pub chat_backdrops: zalor_ui::look::ChatBackdrops,
    /// The chosen shortcuts, high contrast and reduced motion.
    pub access: zalor_ui::AccessPrefs,
    /// The screenshot shortcuts.
    pub screenshot_keys: zalor_ui::screenshot_keys::ShotKeys,
    /// Conversations allowed to be translated by Zalo AI.
    #[serde(skip)]
    pub translate_allowed: std::collections::BTreeSet<String>,
    /// Conversations in the quick contacts strip.
    #[serde(skip)]
    pub favorites: std::collections::BTreeSet<String>,
    /// Muted conversations and when each mute ends.
    #[serde(skip)]
    pub mutes: zalor_ui::MuteList,
    /// The mutes were reconciled with the server's list once.
    #[serde(skip)]
    pub mutes_synced: bool,
    /// The "sync recent messages" suggestion is on.
    pub sync_suggest: bool,
    /// Accounts that synced here or closed the suggestion.
    pub sync_handled: std::collections::BTreeSet<String>,
    /// Message notifications are silenced until this time (Unix milliseconds), set by the
    /// "Mute notifications for 1 hour" desktop action. Zero or in the past: not muted.
    pub muted_until_ms: i64,
    /// The main window's normal placement, restored at startup.
    pub window: zalor_ui::WindowState,
    /// Keep the login secrets in the system keyring (Secret Service) instead of the session
    /// file; the file is the fallback when no keyring is available.
    pub store_in_keyring: bool,
    /// The app-lock ("Zalo Lock") passcodes by account id: a salted PBKDF2 hash each, never the
    /// passcode (see `zalor_model::app_lock`). The lockout counter is not stored.
    pub app_lock: zalor_model::app_lock::LockStore,
    /// Where files are saved, auto-download and the extensions that open without asking
    /// (Settings → Data & storage).
    pub files: zalor_model::storage::FilePrefs,
    /// The react button's default icon (empty: a heart).
    pub quick_reaction: String,
    pub react_button: bool,
    /// Sounds per kind, global shortcuts and the check for new versions.
    pub desktop: zalor_ui::desktop_prefs::DesktopPrefs,
    pub emoji: zalor_ui::KeptEmoji,
    pub gallery: zalor_ui::GalleryPrefs,
    /// What else the file holds is written back: what has not moved yet is not lost.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Settings {
    /// Every message preview switch is on: chat names may leave the app for status bars.
    pub fn shows_all_previews(&self) -> bool {
        self.show_preview && self.preview_direct && self.preview_groups
    }

    /// The window's layout preferences.
    pub fn ui_prefs(&self) -> zalor_ui::UiPrefs {
        zalor_ui::UiPrefs {
            zoom: f32::from(self.ui_zoom_percent) / 100.0,
            chat_list_width: f32::from(self.chat_list_width),
            sidebar_collapsed: self.sidebar_collapsed,
            info_open: self.info_panel_open,
        }
        .sanitized()
    }

    /// The preferences the Settings dialog edits.
    pub fn app_prefs(&self) -> zalor_ui::AppPrefs {
        zalor_ui::AppPrefs {
            theme: self.theme,
            language: zalor_ui::Lang::from_code(&self.language),
            notify: zalor_ui::NotifyPrefs {
                enabled: self.notifications,
                sound: self.notify_sound,
                preview: self.show_preview,
                calls: self.notify_calls,
                muted_mentions: self.notify_muted_mentions,
                dnd: self.dnd,
                follow_system_dnd: self.follow_system_dnd,
                direct: self.notify_direct,
                groups: self.notify_groups,
                preview_direct: self.preview_direct,
                preview_groups: self.preview_groups,
                reactions: self.notify_reactions,
                birthdays: self.notify_birthdays,
                // Android only.
                simple_bubble: false,
            },
            close_to_tray: self.close_to_tray,
            autostart: self.autostart,
            start_minimized: self.start_minimized,
            status_on_taskbar: self.status_on_taskbar,
            sheet_paste: self.sheet_paste,
            desktop_search: self.desktop_search,
            desktop_search_previews: self.desktop_search_previews,
            pause_media_in_calls: self.pause_media_in_calls,
            lock_with_screen: self.lock_with_screen,
            lock_after_idle: self.lock_after_idle,
            accounts_warned: self.accounts_warned,
            sticker_suggest: self.sticker_suggest,
            show_typing: self.show_typing,
            double_click_reply: self.double_click_reply,
            suggest_mentions: self.suggest_mentions,
            chat: self.chat,
            avatar_background: self.avatar_background,
            pictures_from_anywhere: self.pictures_from_anywhere,
            look: self.look.clone(),
            chat_backdrops: std::sync::Arc::new(self.chat_backdrops.clone()),
            access: self.access.clone(),
            screenshot_keys: self.screenshot_keys,
            translate_allowed: std::sync::Arc::new(self.translate_allowed.clone()),
            favorites: std::sync::Arc::new(self.favorites.clone()),
            mutes: std::sync::Arc::new(self.mutes.clone()),
            mute_exceptions: std::sync::Arc::new(self.mute_exceptions.clone()),
            muted_callers: std::sync::Arc::new(self.muted_callers.clone()),
            mutes_synced: self.mutes_synced,
            sync_suggest: self.sync_suggest,
            sync_handled: std::sync::Arc::new(self.sync_handled.clone()),
            keyring: self.store_in_keyring,
            login_storage: login_storage(),
            app_lock: std::sync::Arc::new(self.app_lock.clone()),
            files: self.files.clone(),
            quick_reaction: self.quick_reaction.clone(),
            react_button: self.react_button,
            emoji: std::sync::Arc::new(self.emoji.clone()),
            gallery: std::sync::Arc::new(self.gallery.clone()),
            account: self.account.clone(),
            unowned_declined: self.unowned_declined.clone(),
            accounts: std::sync::Arc::new(self.accounts.clone()),
            unowned: self.unowned.clone().map(std::sync::Arc::new),
            desktop: self.desktop,
        }
    }

    /// Takes what the Settings dialog edited.
    pub fn set_app_prefs(&mut self, prefs: &zalor_ui::AppPrefs) {
        self.theme = prefs.theme;
        self.language = prefs
            .language
            .map(|l| l.code().to_owned())
            .unwrap_or_default();
        self.notifications = prefs.notify.enabled;
        self.notify_sound = prefs.notify.sound;
        self.show_preview = prefs.notify.preview;
        self.notify_calls = prefs.notify.calls;
        self.notify_muted_mentions = prefs.notify.muted_mentions;
        self.dnd = prefs.notify.dnd;
        self.follow_system_dnd = prefs.notify.follow_system_dnd;
        self.notify_direct = prefs.notify.direct;
        self.notify_groups = prefs.notify.groups;
        self.preview_direct = prefs.notify.preview_direct;
        self.preview_groups = prefs.notify.preview_groups;
        self.notify_reactions = prefs.notify.reactions;
        self.notify_birthdays = prefs.notify.birthdays;
        self.close_to_tray = prefs.close_to_tray;
        self.autostart = prefs.autostart;
        self.start_minimized = prefs.start_minimized;
        self.status_on_taskbar = prefs.status_on_taskbar;
        self.sheet_paste = prefs.sheet_paste;
        self.desktop_search = prefs.desktop_search;
        self.desktop_search_previews = prefs.desktop_search_previews;
        self.pause_media_in_calls = prefs.pause_media_in_calls;
        self.lock_with_screen = prefs.lock_with_screen;
        self.lock_after_idle = prefs.lock_after_idle;
        self.accounts_warned = prefs.accounts_warned;
        self.app_lock = (*prefs.app_lock).clone();
        self.files = prefs.files.clone();
        self.quick_reaction.clone_from(&prefs.quick_reaction);
        self.react_button = prefs.react_button;
        self.desktop = prefs.desktop;
        self.emoji.clone_from(&prefs.emoji);
        self.gallery = (*prefs.gallery).clone();
        self.sticker_suggest = prefs.sticker_suggest;
        self.show_typing = prefs.show_typing;
        self.double_click_reply = prefs.double_click_reply;
        self.suggest_mentions = prefs.suggest_mentions;
        self.chat = prefs.chat;
        self.avatar_background = prefs.avatar_background;
        self.pictures_from_anywhere = prefs.pictures_from_anywhere;
        self.look = prefs.look.clone();
        self.chat_backdrops.clone_from(&prefs.chat_backdrops);
        self.access.clone_from(&prefs.access);
        self.screenshot_keys = prefs.screenshot_keys;
        self.translate_allowed.clone_from(&prefs.translate_allowed);
        self.favorites.clone_from(&prefs.favorites);
        self.mutes = (*prefs.mutes).clone();
        self.mute_exceptions.clone_from(&prefs.mute_exceptions);
        self.muted_callers.clone_from(&prefs.muted_callers);
        self.mutes_synced = prefs.mutes_synced;
        self.sync_suggest = prefs.sync_suggest;
        self.sync_handled.clone_from(&prefs.sync_handled);
        self.store_in_keyring = prefs.keyring;
        self.account.clone_from(&prefs.account);
        self.unowned_declined.clone_from(&prefs.unowned_declined);
        self.accounts = (*prefs.accounts).clone();
        self.unowned = prefs.unowned.as_deref().cloned();
    }

    /// Takes the window's layout preferences.
    pub fn set_ui_prefs(&mut self, prefs: zalor_ui::UiPrefs) {
        let prefs = prefs.sanitized();
        // Sanitized values are small and positive.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            self.ui_zoom_percent = (prefs.zoom * 100.0).round() as u16;
            self.chat_list_width = prefs.chat_list_width.round() as u16;
        }
        self.sidebar_collapsed = prefs.sidebar_collapsed;
        self.info_panel_open = prefs.info_open;
    }

    /// Whether the timed "mute everything" is running at `now_ms`.
    pub fn paused_at(&self, now_ms: i64) -> bool {
        self.muted_until_ms > now_ms
    }

    /// The "Mute notifications for 1 hour" action: starts the mute, or lifts it when it runs.
    /// Returns whether notifications are muted afterwards.
    pub fn toggle_pause(&mut self, now_ms: i64, duration_ms: i64) -> bool {
        if self.paused_at(now_ms) {
            self.muted_until_ms = 0;
        } else {
            self.muted_until_ms = now_ms.saturating_add(duration_ms);
        }
        self.paused_at(now_ms)
    }

    /// The main window's saved placement, sanitized for use.
    pub fn window_state(&self) -> zalor_ui::WindowState {
        self.window.sanitized()
    }

    /// Stores the main window's placement (sanitized).
    pub fn set_window_state(&mut self, state: zalor_ui::WindowState) {
        self.window = state.sanitized();
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            notifications: true,
            show_preview: true,
            notify_direct: true,
            notify_groups: true,
            preview_direct: true,
            preview_groups: true,
            notify_reactions: true,
            notify_birthdays: true,
            ui_zoom_percent: 100,
            chat_list_width: 345,
            sidebar_collapsed: false,
            info_panel_open: true,
            theme: zalor_ui::ThemeChoice::System,
            language: String::new(),
            notify_sound: true,
            notify_calls: true,
            notify_muted_mentions: true,
            mute_exceptions: zalor_ui::ExceptionList::new(),
            muted_callers: std::collections::BTreeSet::new(),
            dnd: zalor_ui::DoNotDisturb::default(),
            follow_system_dnd: true,
            dnd_until_ms: 0,
            autostart: false,
            start_minimized: false,
            status_on_taskbar: false,
            sheet_paste: zalor_ui::SheetPaste::Ask,
            desktop_search: true,
            desktop_search_previews: false,
            pause_media_in_calls: true,
            lock_with_screen: true,
            lock_after_idle: 0,
            accounts_warned: false,
            sticker_suggest: true,
            show_typing: true,
            double_click_reply: true,
            chat: zalor_ui::ChatPrefs::default(),
            suggest_mentions: true,
            avatar_background: false,
            pictures_from_anywhere: false,
            look: zalor_ui::look::LookPrefs::default(),
            chat_backdrops: std::collections::BTreeMap::new(),
            access: zalor_ui::AccessPrefs::default(),
            screenshot_keys: zalor_ui::screenshot_keys::ShotKeys::default(),
            translate_allowed: std::collections::BTreeSet::new(),
            favorites: std::collections::BTreeSet::new(),
            mutes: zalor_ui::MuteList::default(),
            mutes_synced: false,
            sync_suggest: true,
            sync_handled: std::collections::BTreeSet::new(),
            muted_until_ms: 0,
            window: zalor_ui::WindowState::default(),
            store_in_keyring: true,
            app_lock: zalor_model::app_lock::LockStore::default(),
            files: zalor_model::storage::FilePrefs::default(),
            quick_reaction: String::new(),
            react_button: true,
            emoji: zalor_ui::KeptEmoji::default(),
            gallery: zalor_ui::GalleryPrefs::default(),
            account: None,
            unowned_declined: String::new(),
            accounts: std::collections::BTreeMap::new(),
            unowned: None,
            desktop: zalor_ui::desktop_prefs::DesktopPrefs::default(),
            extra: serde_json::Map::new(),
        }
    }
}

/// Where the login secrets are right now, for the Settings status line.
fn login_storage() -> zalor_ui::LoginStorage {
    use zalo_client::session::{SecretLocation, keyring_failed, login_location};
    match login_location() {
        None => zalor_ui::LoginStorage::None,
        Some(SecretLocation::Keyring) => zalor_ui::LoginStorage::Keyring,
        Some(SecretLocation::File) if keyring_failed() => {
            zalor_ui::LoginStorage::FileKeyringUnavailable
        }
        Some(SecretLocation::File) => zalor_ui::LoginStorage::File,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hour_mute_starts_and_lifts() {
        let mut s = Settings::default();
        assert!(!s.paused_at(1_000));
        assert!(s.toggle_pause(1_000, 3_600_000));
        assert!(s.paused_at(1_000 + 3_599_999));
        assert!(!s.paused_at(1_000 + 3_600_000), "it ends by itself");
        // Toggling while it runs lifts it.
        let mut s = Settings::default();
        s.toggle_pause(0, 10);
        assert!(!s.toggle_pause(5, 10));
        assert!(!s.paused_at(5));
    }

    #[test]
    fn ui_prefs_round_trip_and_are_sanitized() {
        let mut settings = Settings::default();
        assert_eq!(settings.ui_prefs(), zalor_ui::UiPrefs::default());
        settings.set_ui_prefs(zalor_ui::UiPrefs {
            zoom: 1.25,
            chat_list_width: 401.4,
            sidebar_collapsed: true,
            info_open: false,
        });
        assert_eq!(
            (settings.ui_zoom_percent, settings.chat_list_width),
            (125, 401)
        );
        let prefs = settings.ui_prefs();
        assert!(prefs.sidebar_collapsed && !prefs.info_open);
        assert!((prefs.zoom - 1.25).abs() < 1e-6);
        assert!((prefs.chat_list_width - 401.0).abs() < 1e-6);
        // A hand-edited file with silly values still gives a usable window.
        settings.ui_zoom_percent = 9000;
        settings.chat_list_width = 0;
        let prefs = settings.ui_prefs();
        assert!(prefs.zoom <= 3.0 && prefs.chat_list_width >= 260.0);
    }
}
