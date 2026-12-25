//! The settings a move takes along: an allowlist of what is the same on a phone and a computer.
//! Nothing of the app lock, the sign-in, paths of files or how this machine starts is in it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::account_prefs::AccountPrefs;
use crate::app_prefs::{AccessPrefs, AppPrefs, NotifyPrefs, SheetPaste, ThemeChoice};
use crate::chat_prefs::ChatPrefs;
use crate::i18n::Lang;
use crate::look::{Backdrop, LookPrefs};

/// The longest quick reaction taken: it is sent to other people.
const MAX_REACTION_CHARS: usize = 8;
/// The most entries of one list.
const MAX_ENTRIES: usize = 10_000;

/// What replaces this device's settings, once the user says so.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct General {
    theme: ThemeChoice,
    language: Option<String>,
    notify: NotifyPrefs,
    sheet_paste: SheetPaste,
    sticker_suggest: bool,
    show_typing: bool,
    double_click_reply: bool,
    suggest_mentions: bool,
    chat: ChatPrefs,
    avatar_background: bool,
    pictures_from_anywhere: bool,
    look: LookPrefs,
    access: AccessPrefs,
    screenshot_keys: crate::screenshot_keys::ShotKeys,
    quick_reaction: String,
    react_button: bool,
    emoji: crate::emoji_picker::KeptEmoji,
}

impl Default for General {
    fn default() -> Self {
        Self::of(&AppPrefs::default())
    }
}

impl General {
    fn of(p: &AppPrefs) -> Self {
        let mut look = p.look.clone();
        // A picture is a path of this device.
        if matches!(look.backdrop, Backdrop::Picture { .. }) {
            look.backdrop = Backdrop::Default;
        }
        Self {
            theme: p.theme,
            language: p.language.map(|l| l.code().to_owned()),
            notify: p.notify,
            sheet_paste: p.sheet_paste,
            sticker_suggest: p.sticker_suggest,
            show_typing: p.show_typing,
            double_click_reply: p.double_click_reply,
            suggest_mentions: p.suggest_mentions,
            chat: p.chat,
            avatar_background: p.avatar_background,
            pictures_from_anywhere: p.pictures_from_anywhere,
            look,
            access: p.access.clone(),
            screenshot_keys: p.screenshot_keys,
            quick_reaction: p.quick_reaction.clone(),
            react_button: p.react_button,
            emoji: (*p.emoji).clone(),
        }
    }
}

/// The settings and the account's lists as they cross.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Portable {
    general: Option<General>,
    /// Only the lists [`Self::merge_lists`] reads.
    lists: AccountPrefs,
}

impl Portable {
    pub fn of(prefs: &AppPrefs) -> Self {
        let mut backdrops = (*prefs.chat_backdrops).clone();
        backdrops.retain(|_, b| !matches!(b, Backdrop::Picture { .. }));
        Self {
            general: Some(General::of(prefs)),
            lists: AccountPrefs {
                mute_exceptions: (*prefs.mute_exceptions).clone(),
                muted_callers: (*prefs.muted_callers).clone(),
                favorites: (*prefs.favorites).clone(),
                backdrops,
                ..AccountPrefs::default()
            },
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// `None` for what is not this.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }

    /// Adds the account's lists to those here; what is here stays.
    pub fn merge_lists(&self, prefs: &mut AppPrefs) {
        let from = &self.lists;
        let callers = Arc::make_mut(&mut prefs.muted_callers);
        callers.extend(from.muted_callers.iter().take(MAX_ENTRIES).cloned());
        let favorites = Arc::make_mut(&mut prefs.favorites);
        favorites.extend(from.favorites.iter().take(MAX_ENTRIES).cloned());
        let backdrops = Arc::make_mut(&mut prefs.chat_backdrops);
        for (conv, backdrop) in from.backdrops.iter().take(MAX_ENTRIES) {
            if !matches!(backdrop, Backdrop::Picture { .. }) {
                backdrops.entry(conv.clone()).or_insert(backdrop.clone());
            }
        }
        if prefs.mute_exceptions.is_empty() {
            prefs.mute_exceptions = Arc::new(from.mute_exceptions.clone());
        }
    }

    /// Whether [`Self::use_settings`] would change anything.
    pub fn differs(&self, prefs: &AppPrefs) -> bool {
        let mut other = prefs.clone();
        self.use_settings(&mut other);
        other != *prefs
    }

    /// Takes the other device's settings. What shows more of a message, or fetches from
    /// strangers, is only ever switched off by this.
    pub fn use_settings(&self, prefs: &mut AppPrefs) {
        let Some(g) = &self.general else {
            return;
        };
        let kept = prefs.notify;
        prefs.theme = g.theme;
        prefs.language = g.language.as_deref().and_then(Lang::from_code);
        prefs.notify = g.notify;
        prefs.notify.preview &= kept.preview;
        prefs.notify.preview_direct &= kept.preview_direct;
        prefs.notify.preview_groups &= kept.preview_groups;
        prefs.sheet_paste = g.sheet_paste;
        prefs.sticker_suggest = g.sticker_suggest;
        prefs.show_typing = g.show_typing;
        prefs.double_click_reply = g.double_click_reply;
        prefs.suggest_mentions = g.suggest_mentions;
        prefs.chat = g.chat;
        prefs.avatar_background = g.avatar_background;
        prefs.pictures_from_anywhere &= g.pictures_from_anywhere;
        let picture = matches!(prefs.look.backdrop, Backdrop::Picture { .. });
        let backdrop = prefs.look.backdrop.clone();
        prefs.look = g.look.clone();
        if picture || matches!(prefs.look.backdrop, Backdrop::Picture { .. }) {
            prefs.look.backdrop = backdrop;
        }
        prefs.access = g.access.clone();
        prefs.screenshot_keys = g.screenshot_keys;
        if g.quick_reaction.chars().count() <= MAX_REACTION_CHARS {
            prefs.quick_reaction.clone_from(&g.quick_reaction);
        }
        prefs.react_button = g.react_button;
        prefs.emoji = Arc::new(g.emoji.clone());
    }
}

#[cfg(test)]
#[expect(
    clippy::field_reassign_with_default,
    reason = "a long list of fields, one a line"
)]
mod tests {
    use super::*;

    #[test]
    fn a_move_never_loosens_privacy_or_takes_the_lock_or_a_path() {
        let mut there = AppPrefs::default();
        there.theme = ThemeChoice::Dark;
        there.notify.preview = true;
        there.pictures_from_anywhere = true;
        there.look.backdrop = Backdrop::Picture {
            path: "/there/a.png".into(),
            dim: 1,
        };
        there.files.save_dir = Some("/there".into());
        there.autostart = true;
        let sent = Portable::of(&there).to_bytes();
        let text = String::from_utf8(sent.clone()).unwrap();
        assert!(!text.contains("/there") && !text.contains("app_lock"));
        let mut here = AppPrefs::default();
        here.notify.preview = false;
        here.pictures_from_anywhere = false;
        let got = Portable::from_bytes(&sent).unwrap();
        assert!(got.differs(&here));
        got.use_settings(&mut here);
        assert_eq!(here.theme, ThemeChoice::Dark);
        assert!(!here.notify.preview && !here.pictures_from_anywhere && !here.autostart);
        assert_eq!(here.files.save_dir, None);
        assert!(!got.differs(&here));
    }

    #[test]
    fn lists_are_added_to_those_here() {
        let mut there = AppPrefs::default();
        Arc::make_mut(&mut there.favorites).insert("b".into());
        Arc::make_mut(&mut there.chat_backdrops).insert("a".into(), Backdrop::Colour(1));
        let mut here = AppPrefs::default();
        Arc::make_mut(&mut here.favorites).insert("a".into());
        Arc::make_mut(&mut here.chat_backdrops).insert("a".into(), Backdrop::Colour(2));
        Portable::of(&there).merge_lists(&mut here);
        assert_eq!(here.favorites.len(), 2);
        assert_eq!(here.chat_backdrops["a"], Backdrop::Colour(2));
    }
}
